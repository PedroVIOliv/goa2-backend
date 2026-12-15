//! The dodge risk: how much an attack is worth that the target can escape before it lands.
//!
//! Reference: `HeuristicAgent._attack_dodge_risk_penalty`, `_target_dodge_risk_penalty`,
//! `_public_target_loadouts`, `_card_can_dodge_before_attack` and `_initiative_resolves_before`.
//! The guess rebuilds, from public facts only (`knowledge`), the cards the enemy hero may
//! have and counts how many of them would take it out of reach before the attack resolves.

use crate::knowledge;
use goa2::data::{Action, Stat};
use goa2::domain::board::Team;
use goa2::domain::state::{CardId, EntityId, Game, State};
use goa2::engine::phases::initiative_is_reversed;
use goa2::engine::{rules, topology};

const MIN_PENALTY: f64 = 2.0;
const MAX_PENALTY: f64 = 4.0;

/// `_DodgeScoreContext`: what holds for all the targets of one same scoring. The possible
/// decks of each enemy hero (`None` not yet computed; `Some(None)` no deck that the
/// public supports).
pub struct DodgeContext {
    loadouts: Vec<Option<Option<Vec<Vec<CardId>>>>>,
    /// For the check's coverage: targets with no supported deck, targets with a deck and, of these,
    /// those that ended up with risk.
    pub unknown: u32,
    pub computed: u32,
    pub risky: u32,
}

impl DodgeContext {
    pub fn new(game: &Game) -> DodgeContext {
        DodgeContext {
            loadouts: vec![None; game.heroes.len()],
            unknown: 0,
            computed: 0,
            risky: 0,
        }
    }

    /// The decks the public supports for the enemy hero `h`, worked out once per scoring (`None`:
    /// no deck is supported). The block chance (`block`) reads them too.
    pub(crate) fn loadouts_of(&mut self, game: &Game, st: &State, h: u8) -> Option<&[Vec<CardId>]> {
        self.loadouts[h as usize]
            .get_or_insert_with(|| knowledge::public_loadouts(game, st, h))
            .as_deref()
    }
}

/// `_attack_dodge_risk_penalty`: the risk of the safest target among the legal targets (0 if some
/// has no risk).
pub fn attack_penalty(
    game: &Game,
    st: &State,
    hero: u8,
    attack_card: CardId,
    attack_range: i32,
    legal: &[(EntityId, EntityId)],
    ctx: &mut DodgeContext,
) -> f64 {
    let mut safest = MAX_PENALTY;
    let mut found = false;
    for &(source, target) in legal {
        found = true;
        let penalty = target_penalty(
            game,
            st,
            hero,
            attack_card,
            source,
            target,
            attack_range,
            ctx,
        );
        if penalty == 0.0 {
            return 0.0;
        }
        safest = safest.min(penalty);
    }
    if found { safest } else { 0.0 }
}

/// `_target_dodge_risk_penalty`.
#[allow(clippy::too_many_arguments)] // Python's arguments
fn target_penalty(
    game: &Game,
    st: &State,
    attacker: u8,
    attack_card: CardId,
    source: EntityId,
    target: EntityId,
    attack_range: i32,
    ctx: &mut DodgeContext,
) -> f64 {
    // Only a hero (or a hero's piece) dodges by card.
    if !st.is_hero_unit(target) {
        return 0.0;
    }
    let Some(target_hero) = st.hero_of(target) else {
        return 0.0;
    };
    // The context's fields are taken separately: the decks stay borrowed while counting.
    let DodgeContext {
        loadouts,
        unknown: n_unknown,
        computed: n_computed,
        risky: n_risky,
    } = ctx;
    let Some(loadouts) = loadouts[target_hero as usize]
        .get_or_insert_with(|| knowledge::public_loadouts(game, st, target_hero))
        .as_deref()
    else {
        // With no deck that the public supports: a small uncertainty, not the enemy's hand.
        *n_unknown += 1;
        return MIN_PENALTY;
    };
    *n_computed += 1;
    let attacker_entity = st.hero_entity(attacker);
    let attack_initiative = rules::computed_stat_card(
        game,
        st,
        attacker_entity,
        Stat::Initiative,
        rules::base_stat(game, st, attack_card, Stat::Initiative),
        Some(attack_card),
    );
    let mut largest = 0usize;
    // `risk_by_card_id`: each card is evaluated once per target.
    let mut risk: Vec<(CardId, bool)> = Vec::new();
    for loadout in loadouts {
        let mut risky = 0usize;
        for &candidate in loadout {
            let can = match risk.iter().find(|(c, _)| *c == candidate) {
                Some(&(_, can)) => can,
                None => {
                    let can = can_dodge_before_attack(
                        game,
                        st,
                        attacker,
                        attack_initiative,
                        candidate,
                        source,
                        target,
                        target_hero,
                        attack_range,
                    );
                    risk.push((candidate, can));
                    can
                }
            };
            risky += usize::from(can);
        }
        largest = largest.max(risky);
        if largest >= 3 {
            *n_risky += 1;
            return MAX_PENALTY;
        }
    }
    if largest == 0 {
        return 0.0;
    }
    *n_risky += 1;
    MAX_PENALTY.min(MIN_PENALTY + largest as f64 - 1.0)
}

/// `_card_can_dodge_before_attack`: only the card's movement action, without its text.
#[allow(clippy::too_many_arguments)] // Python's arguments
fn can_dodge_before_attack(
    game: &Game,
    st: &State,
    attacker: u8,
    attack_initiative: i32,
    candidate: CardId,
    source: EntityId,
    target: EntityId,
    target_hero: u8,
    attack_range: i32,
) -> bool {
    let def = &game.cards[candidate as usize];
    let movement_base = if def.primary_action == Some(Action::Movement) {
        i32::from(def.primary_action_value.unwrap_or(0))
    } else if let Some(&(_, v)) = def
        .secondary_actions
        .iter()
        .find(|(a, _)| *a == Action::Movement)
    {
        i32::from(v)
    } else {
        return false;
    };
    // The card from the definition deck: face up and without the swapped initiative.
    let target_entity_hero = st.hero_entity(target_hero);
    let candidate_initiative = rules::computed_stat_card(
        game,
        st,
        target_entity_hero,
        Stat::Initiative,
        i32::from(def.initiative),
        Some(candidate),
    );
    if !initiative_resolves_before(
        game,
        st,
        target_hero,
        candidate_initiative,
        attacker,
        attack_initiative,
    ) {
        return false;
    }
    if !rules::can_perform_action(game, st, target, Action::Movement, Some(candidate)) {
        return false;
    }
    let mut movement = rules::computed_stat_card(
        game,
        st,
        target,
        Stat::Movement,
        movement_base,
        Some(candidate),
    );
    while movement > 0
        && !rules::can_move_with_card(game, st, target, movement, true, Some(candidate))
    {
        movement -= 1;
    }
    if movement <= 0 {
        return false;
    }
    let (Some(start), Some(source_tile)) = (st.position(target), st.position(source)) else {
        return false;
    };
    // `find_reachable_hexes(..., actor_id=target_id)`: the one who walks is the target.
    let mut mover = st.clone();
    mover.current_actor = Some(target);
    let source_hex = game.board.tile(source_tile).hex;
    rules::find_reachable(game, &mover, start, movement, false, None)
        .into_iter()
        .any(|tile| {
            topology::distance(
                game,
                st,
                source_hex,
                game.board.tile(tile).hex,
                &[source, target],
            ) > attack_range
        })
}

/// `_initiative_resolves_before`: who acts first, by initiative (reversed in certain turns)
/// and, on a tie, by the team that won the tie-break.
pub fn initiative_resolves_before(
    game: &Game,
    st: &State,
    first_hero: u8,
    first_initiative: i32,
    second_hero: u8,
    second_initiative: i32,
) -> bool {
    if first_initiative != second_initiative {
        if initiative_is_reversed(st) {
            return first_initiative < second_initiative;
        }
        return first_initiative > second_initiative;
    }
    let team = |h: u8| -> Team { game.heroes[h as usize].team };
    team(first_hero) == st.tie_breaker && team(second_hero) != st.tie_breaker
}
