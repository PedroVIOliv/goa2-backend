//! The block chance: how likely an enemy hero is to stop an attack, from what the attacker can know.
//!
//! An attack on a hero either defeats it or is blocked: the defender plays a card from its hand whose
//! defense, with the minions around it, reaches the attack. The attacker does not see that hand, but
//! it knows how many cards it holds (`hand.len()`), which cards the hero may have (the public decks of
//! `knowledge`, minus what already went to the table and the discard) and what each of them defends
//! for. With the hand drawn from the possible cards at random, the chance that it holds at least one
//! that blocks is the hypergeometric one, averaged over the decks the public supports.
//!
//! The same numbers read off the real hand give the truth (`can_block`), which the blunder tracker
//! (`behaviour::Strike`) sets against the estimate.

use crate::dodge::DodgeContext;
use crate::knowledge;
use crate::thumb::validate_target;
use goa2::data::{Action, Stat};
use goa2::domain::state::{CardId, EntityId, Game, State};
use goa2::engine::{combat, rules};

/// The defense `card` gives in the hand of the hero standing as `unit`, if it can defend at all (a
/// defense action, primary or secondary). Read off the card's definition, face up: the cards that
/// matter here are in a hand or may be.
pub(crate) fn defense_value(game: &Game, st: &State, unit: EntityId, card: CardId) -> Option<i32> {
    let def = &game.cards[card as usize];
    let defends = matches!(
        def.primary_action,
        Some(Action::Defense | Action::DefenseSkill)
    ) || def
        .secondary_actions
        .iter()
        .any(|(a, _)| *a == Action::Defense);
    defends.then(|| {
        let base = rules::base_stat(game, st, card, Stat::Defense);
        rules::computed_stat_card(game, st, unit, Stat::Defense, base, Some(card))
    })
}

/// What an attack of `attack` needs from a defense card when it lands on `target`: the attack less the
/// modifier of the minions around the target (`ReactionWindow`).
pub(crate) fn defense_needed(game: &Game, st: &State, target: EntityId, attack: i32) -> i32 {
    attack - combat::minion_defense_modifier(game, st, target)
}

/// The truth: does the hand of `defender` hold a card that reaches `needed`?
pub fn can_block(game: &Game, st: &State, defender: u8, needed: i32) -> bool {
    let unit = st.hero_entity(defender);
    st.heroes[defender as usize]
        .hand
        .iter()
        .any(|&c| defense_value(game, st, unit, c).is_some_and(|d| d >= needed))
}

/// The chance that at least one of `hand` cards, drawn without repeats from `pool` cards of which
/// `blockers` block, is a blocker.
fn at_least_one(pool: usize, blockers: usize, hand: usize) -> f64 {
    if blockers == 0 || hand == 0 {
        return 0.0;
    }
    if pool < blockers + hand {
        return 1.0;
    }
    let none: f64 = (0..hand)
        .map(|i| (pool - blockers - i) as f64 / (pool - i) as f64)
        .product();
    1.0 - none
}

/// What the attacker can tell of the chance that `defender` blocks an attack that needs `needed`: the
/// hand's size, the decks the public supports (`loadouts`, `knowledge::public_loadouts`) and what each
/// card defends for. A hero with no cards in hand blocks nothing, whatever the decks. `None`: the
/// decks are not known (a hero the ordinary upgrade does not describe) and the hand is not empty.
pub(crate) fn block_chance(
    game: &Game,
    st: &State,
    defender: u8,
    needed: i32,
    loadouts: Option<&[Vec<CardId>]>,
) -> Option<f64> {
    let hs = &st.heroes[defender as usize];
    let hand = hs.hand.len();
    if hand == 0 {
        return Some(0.0);
    }
    let loadouts = loadouts.filter(|l| !l.is_empty())?;
    let unit = st.hero_entity(defender);
    // The decks share most of their cards: each is read once.
    let mut blocks: Vec<(CardId, bool)> = Vec::new();
    let total: f64 = loadouts
        .iter()
        .map(|loadout| {
            // The card committed this turn is face down in the decks and not in the hand.
            let (mut pool, mut blockers) = (0, 0);
            for &c in loadout.iter().filter(|&&c| Some(c) != hs.current) {
                pool += 1;
                let blocks_it = match blocks.iter().find(|(card, _)| *card == c) {
                    Some(&(_, b)) => b,
                    None => {
                        let b = defense_value(game, st, unit, c).is_some_and(|d| d >= needed);
                        blocks.push((c, b));
                        b
                    }
                };
                blockers += usize::from(blocks_it);
            }
            // A deck that holds fewer cards than the hand (a card the public did not place): the hand
            // is all of it.
            at_least_one(pool.max(hand), blockers, hand)
        })
        .sum();
    Some(total / loadouts.len() as f64)
}

/// How likely an attack of `value` on `target` is to be blocked, for the scores that fold it in
/// (`Style::block_plan`, `block_menu`, `block_target`): 0 for what cannot block (a minion, a token) and
/// where the decks are not known, so that a hero the rule of thumb cannot read keeps the old score.
pub(crate) fn target_chance(
    game: &Game,
    st: &State,
    target: EntityId,
    value: i32,
    ctx: &mut DodgeContext,
) -> f64 {
    if !st.is_hero_unit(target) {
        return 0.0;
    }
    let Some(defender) = st.hero_of(target) else {
        return 0.0;
    };
    let needed = defense_needed(game, st, target, value);
    let loadouts = ctx.loadouts_of(game, st, defender);
    block_chance(game, st, defender, needed, loadouts).unwrap_or(0.0)
}

/// The block chance of the attack's best target for a defender who blocks (the one that blocks
/// least), over the legal `(source, target)` pairs; 0 when some target cannot block or there is none.
pub(crate) fn safest_chance(
    game: &Game,
    st: &State,
    value: i32,
    legal: &[(EntityId, EntityId)],
    ctx: &mut DodgeContext,
) -> f64 {
    // A minion in reach, or a piece that is not a hero, cannot block: nothing to work out.
    if legal.iter().any(|&(_, target)| !st.is_hero_unit(target)) {
        return 0.0;
    }
    let mut safest: Option<f64> = None;
    for &(_, target) in legal {
        let p = target_chance(game, st, target, value, ctx);
        if p == 0.0 {
            return 0.0;
        }
        safest = Some(safest.map_or(p, |s| s.min(p)));
    }
    safest.unwrap_or(0.0)
}

/// What an attack reaches from where its hero stands: how many enemy minions and heroes are in
/// range, and the block chance of the one that blocks least among the heroes (`None`: no hero in
/// range, or none whose decks are known).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Reach {
    pub minions: u8,
    pub heroes: u8,
    pub chance: Option<f64>,
}

/// The targets of an attack of `value` with `range` that `hero`'s unit (the one acting: `State::current_actor`)
/// reaches, and how likely each hero is to block it.
pub fn attack_reach(game: &Game, st: &State, hero: u8, value: i32, range: i32) -> Reach {
    let team = game.heroes[hero as usize].team;
    let source = st.hero_entity(hero);
    let mut reach = Reach {
        minions: 0,
        heroes: 0,
        chance: None,
    };
    let enemies = (0..game.heroes.len() as u8).filter(|&h| game.heroes[h as usize].team != team);
    for h in enemies {
        let pieces = st.piece_ids(game, h);
        let targets = if pieces.is_empty() {
            vec![st.hero_entity(h)]
        } else {
            pieces
        };
        let Some(&target) = targets
            .iter()
            .find(|&&t| validate_target(game, st, source, t, range))
        else {
            continue;
        };
        reach.heroes += 1;
        let needed = defense_needed(game, st, target, value);
        let loadouts = knowledge::public_loadouts(game, st, h);
        if let Some(chance) = block_chance(game, st, h, needed, loadouts.as_deref()) {
            reach.chance = Some(reach.chance.map_or(chance, |c: f64| c.min(chance)));
        }
    }
    reach.minions = st.minions[team.other().index()]
        .iter()
        .filter(|&&m| validate_target(game, st, source, m, range))
        .count() as u8;
    reach
}

#[cfg(test)]
mod tests {
    use super::at_least_one;

    #[test]
    fn the_chance_of_a_blocker_in_the_hand_is_hypergeometric() {
        // No blocker, or no hand: never.
        assert_eq!(at_least_one(5, 0, 3), 0.0);
        assert_eq!(at_least_one(5, 2, 0), 0.0);
        // The hand is the whole pool, or leaves no room for the non-blockers: always.
        assert_eq!(at_least_one(4, 1, 4), 1.0);
        assert_eq!(at_least_one(5, 3, 3), 1.0);
        // One blocker among four cards, a hand of one: a quarter; of two: a half.
        assert!((at_least_one(4, 1, 1) - 0.25).abs() < 1e-12);
        assert!((at_least_one(4, 1, 2) - 0.5).abs() < 1e-12);
        // Two blockers among five, a hand of two: 1 - (3/5)(2/4) = 0.7.
        assert!((at_least_one(5, 2, 2) - 0.7).abs() < 1e-12);
    }
}
