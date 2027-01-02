//! Card steps: the action menu and the action cycle, forced discard, coins, clearing. Reference:
//! `goa2/engine/steps/cards.py`.

use crate::data::{Action, CardState, Color, Stat, Trigger};
use crate::domain::rules_version;
use crate::domain::state::{CardId, CardInst, EntityId, EntityKind, Game, HeroState, Phase, State};
use crate::domain::wire::{EventType, GameEvent, Prompt, V};
use crate::effects;
use crate::engine::active;
use crate::engine::combat;
use crate::engine::context::{Key, Val};
use crate::engine::filters::{Filter, UnitKind};
use crate::engine::rules;
use crate::engine::steps::movement::{MoveSequence, move_restrictions};
use crate::engine::steps::selection::MultiSelect;
use crate::engine::steps::utility::ForEach;
use crate::engine::steps::{CardContainer, SelectStep, Step, TargetType};
use crate::engine::{
    Base, CardRef, Disabled, DisabledReason, Frame, HeroRef, OptionInfo, Player, ReqKind, Request,
    Sel, StepResult, UnitRef,
};
use crate::not_ported;

fn card_select(prompt: Prompt, output_key: Key) -> SelectStep {
    SelectStep::card(prompt, output_key, CardContainer::Hand)
}

/// `CountCardsStep` (`steps/cards.py`): how many cards the hero has in the requested place. Whoever is not a
/// hero counts 0. The deck is the hero's master list (all of his cards, wherever they are),
/// as in Python.
pub fn count_cards(
    hero: UnitRef,
    card_container: CardContainer,
    output_key: Key,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let count = hero.resolve(st).and_then(|e| st.hero_of(e)).map_or(0, |h| {
        let hero = &st.heroes[h as usize];
        match card_container {
            CardContainer::Hand => hero.hand.len(),
            CardContainer::Discard => hero.discard.len(),
            CardContainer::Played => hero.played.iter().flatten().count(),
            CardContainer::Deck => game.heroes[h as usize].deck.len(),
        }
    });
    st.ctx.set(output_key, Val::Int(count as i64));
    StepResult::done()
}

/// `ForceDiscardStep` (`steps/cards.py`) without `card_is_basic`. With `immunity_source`, the victim
/// immune to its actions does not discard.
pub fn force_discard(
    victim_key: Key,
    immunity_source: Option<EntityId>,
    game: &Game,
    st: &mut State,
) -> StepResult {
    force_discard_of(victim_key, immunity_source, None, game, st)
}

/// `ForceDiscardStep(card_is_basic=...)` (Gydion's Energy Drain and Cloud Kill): only the hand that
/// passes the restriction counts; with no such card, the victim is safe.
#[inline(never)]
pub fn force_discard_kind(victim_key: Key, basic: bool, game: &Game, st: &mut State) -> StepResult {
    force_discard_of(victim_key, None, Some(basic), game, st)
}

fn force_discard_of(
    victim_key: Key,
    immunity_source: Option<EntityId>,
    card_is_basic: Option<bool>,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(victim_e) = st.ctx.entity(victim_key) else {
        return StepResult::done();
    };
    let Some(victim) = st.hero_of(victim_e) else {
        return StepResult::done();
    };
    // Python asks for the immunity of the Hero it got from the ID, piece or not.
    let owner = st.hero_entity(victim);
    if immunity_source.is_some() && combat::is_immune_to_actor(game, st, owner, immunity_source) {
        return StepResult::done();
    }
    if card_is_basic.is_some() {
        // What the victim holds, not how many cards: a human seat's mark must not tell it.
        crate::engine::probe::reads_hidden_hand(st);
    }
    let hand = &st.heroes[victim as usize].hand;
    if card_is_basic.map_or(hand.is_empty(), |basic| {
        !hand.iter().any(|&c| rules::is_basic(game, c) == basic)
    }) {
        return StepResult::done();
    }
    // Mrak's shield card (DISCARD_SHIELD) receives the discard in place of one from the hand: the
    // choice offers the hand and, after it, the shield cards in play.
    let shield = !active::active_shield_cards(st, victim).is_empty();
    // The text names the entity Python received: the piece, if the target is a multi-piece hero (it carries
    // its hero's name).
    let prompt = Prompt::with("{}, select a card to discard.", &[V::UnitName(victim_e)]);
    let select = SelectStep {
        context_hero: Some(HeroRef::Id(victim)),
        override_player: Some(HeroRef::Id(victim)),
        card_then: shield.then_some(CardContainer::Played),
        restrict_played_to_shields: shield,
        card_is_basic,
        ..card_select(prompt, Key::CardToDiscard)
    };
    StepResult::then(vec![
        Step::Select(Box::new(select)).into(),
        Step::DiscardCard {
            card: CardRef::Key(Key::CardToDiscard),
            hero: HeroRef::Id(victim),
        }
        .into(),
    ])
}

/// `ForceDiscardOrDefeatStep` (`steps/cards.py`) without `killer_id`.
pub fn force_discard_or_defeat(
    victim_key: Key,
    immunity_source: Option<EntityId>,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(victim_e) = st.ctx.entity(victim_key) else {
        return StepResult::done();
    };
    let Some(victim) = st.hero_of(victim_e) else {
        return StepResult::done();
    };
    let owner = st.hero_entity(victim);
    if immunity_source.is_some() && combat::is_immune_to_actor(game, st, owner, immunity_source) {
        return StepResult::done();
    }
    // Off the board: nothing to do. The multi-piece hero named as a whole (an attacker who is
    // Razzle) has no tile of his own and counts while any piece of his is on the board.
    let on_board = st.pos[victim_e as usize].is_some()
        || (victim_e == owner && st.has_board_presence(game, victim));
    if !on_board {
        return StepResult::done();
    }
    if st.heroes[victim as usize].hand.is_empty() {
        return StepResult::then(vec![Step::defeat(victim_e, st.current_actor).into()]);
    }
    let prompt = Prompt::with(
        "{}, select a card to discard (or be Defeated).",
        &[V::UnitName(victim_e)],
    );
    let select = SelectStep {
        context_hero: Some(HeroRef::Key(victim_key)),
        override_player: Some(HeroRef::Key(victim_key)),
        ..card_select(prompt, Key::CardToDiscard)
    };
    StepResult::then(vec![
        Step::Select(Box::new(select)).into(),
        Step::DiscardCard {
            card: CardRef::Key(Key::CardToDiscard),
            hero: HeroRef::Key(victim_key),
        }
        .into(),
    ])
}

/// `ForceDiscardByColorStep` (`steps/cards.py`): the victim chooses and discards a card from the hand of the
/// requested color; with no card of that color (or no color), nothing happens. The color is `color` or the one stored
/// in `color_key`.
pub fn force_discard_by_color(
    victim_key: Key,
    color: Option<Color>,
    color_key: Option<Key>,
    output_key: Key,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(victim_e) = st.ctx.entity(victim_key) else {
        return StepResult::done();
    };
    let Some(victim) = st.hero_of(victim_e) else {
        return StepResult::done();
    };
    let color = color.or_else(|| match color_key.and_then(|k| st.ctx.some(k)) {
        Some(Val::Color(c)) => Some(*c),
        _ => None,
    });
    let Some(color) = color else {
        return StepResult::done();
    };
    // What the victim holds, not how many cards: a human seat's mark must not tell it.
    crate::engine::probe::reads_hidden_hand(st);
    let has_color = st.heroes[victim as usize]
        .hand
        .iter()
        .any(|c| game.cards[*c as usize].color == Some(color));
    if !has_color {
        return StepResult::done();
    }
    let prompt = Prompt::with(
        "{}, select a {} card to discard.",
        &[V::UnitName(victim_e), V::Color(color)],
    );
    let select = SelectStep {
        context_hero: Some(HeroRef::Key(victim_key)),
        override_player: Some(HeroRef::Key(victim_key)),
        card_colors: [color].into(),
        ..card_select(prompt, output_key)
    };
    StepResult::then(vec![
        Step::Select(Box::new(select)).into(),
        Step::DiscardCard {
            card: CardRef::Key(output_key),
            hero: HeroRef::Key(victim_key),
        }
        .into(),
    ])
}

/// Where a card is: the hand, the discard, the turn's card or a resolved slot of the hero.
#[derive(Copy, Clone)]
enum Spot {
    Hand(usize),
    Discard(usize),
    Current,
    Played(usize),
}

impl Spot {
    /// The search of `Hero.swap_cards` and of `SwapWithDeckCardStep._install_in_place`, in the same
    /// order: hand, discard, turn's card, slots.
    fn of(hs: &HeroState, card: CardId) -> Option<Spot> {
        if let Some(i) = hs.hand.iter().position(|c| *c == card) {
            return Some(Spot::Hand(i));
        }
        if let Some(i) = hs.discard.iter().position(|c| *c == card) {
            return Some(Spot::Discard(i));
        }
        if hs.current == Some(card) {
            return Some(Spot::Current);
        }
        hs.played
            .iter()
            .position(|c| *c == Some(card))
            .map(Spot::Played)
    }

    fn put(self, hs: &mut HeroState, card: CardId) {
        match self {
            Spot::Hand(i) => hs.hand[i] = card,
            Spot::Discard(i) => hs.discard[i] = card,
            Spot::Current => hs.current = Some(card),
            Spot::Played(i) => hs.played[i] = Some(card),
        }
    }
}

/// `_log_swapped_into_discard`: a card that a swap leaves in the discard was discarded this turn.
fn log_swapped_into_discard(game: &Game, st: &mut State, hero: u8, cards: &[CardId]) {
    if !game.tracks_turn_discards || !game.rules_since(rules_version::CARD_LOCATION_RULES) {
        return;
    }
    for &card in cards {
        if st.cards[card as usize].state == CardState::Discard {
            st.heroes[hero as usize].turn_discards.push(card);
        }
    }
}

/// `SwapCardStep` (`steps/cards.py`): `Hero.swap_cards` (the cards swap places, and state,
/// face and played mark) and the effects of both end, without the closing steps.
pub fn swap_card(
    target: CardRef,
    source_key: Option<Key>,
    hero_key: Option<Key>,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let hero_e = hero_key.and_then(|k| st.ctx.entity(k)).or(st.current_actor);
    let Some(h) = hero_e.and_then(|e| st.hero_of(e)) else {
        return StepResult::done();
    };
    let Some(target) = target.resolve(st) else {
        return StepResult::done();
    };
    let hs = &st.heroes[h as usize];
    let owned = |c: CardId| Spot::of(hs, c).is_some();
    let source = match source_key {
        None => hs.current,
        Some(k) => match st.ctx.some(k) {
            Some(Val::Card(c)) => Some(*c).filter(|c| owned(*c)),
            _ => None,
        },
    };
    let Some(source) = source else {
        return StepResult::done();
    };
    if source == target {
        return StepResult::done();
    }
    let (Some(a), Some(b)) = (Spot::of(hs, source), Spot::of(hs, target)) else {
        return StepResult::done();
    };
    let hs = &mut st.heroes[h as usize];
    a.put(hs, target);
    b.put(hs, source);
    let (ci, cj) = (st.cards[source as usize], st.cards[target as usize]);
    for (card, from) in [(source, cj), (target, ci)] {
        let inst = &mut st.cards[card as usize];
        inst.set_state(from.state);
        inst.facedown = from.facedown;
        inst.played_this_round = from.played_this_round;
    }
    log_swapped_into_discard(game, st, h, &[source, target]);
    active::expire_by_card(st, source);
    active::expire_by_card(st, target);
    StepResult::done()
}

/// `SwapWithDeckCardStep` (`steps/cards.py`): the deck card takes the exact place of the card in
/// play (hand, discard, turn's card or resolved slot), with its state, face and
/// played mark; the card in play goes back to the deck, face up. With `facedown_rider` (the
/// Bushido), the new card stays face down if it falls in the discard or in a resolved slot.
pub fn swap_with_deck_card(
    hero: UnitRef,
    outgoing: CardRef,
    incoming_key: Key,
    facedown_rider: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(h) = hero.resolve(st).and_then(|e| st.hero_of(e)) else {
        return StepResult::done();
    };
    let (Some(outgoing), Some(Val::Card(incoming))) =
        (outgoing.resolve(st), st.ctx.some(incoming_key).cloned())
    else {
        return StepResult::done();
    };
    if outgoing == incoming {
        return StepResult::done();
    }
    let deck = &game.heroes[h as usize].deck;
    if !deck.contains(&incoming)
        || st.cards[incoming as usize].state != CardState::Deck
        || !deck.contains(&outgoing)
    {
        return StepResult::done();
    }
    let hs = &mut st.heroes[h as usize];
    let Some(spot) = Spot::of(hs, outgoing) else {
        return StepResult::done();
    };
    spot.put(hs, incoming);
    let from = st.cards[outgoing as usize];
    let facedown =
        from.facedown || (facedown_rider && matches!(spot, Spot::Discard(_) | Spot::Played(_)));
    let inst = &mut st.cards[incoming as usize];
    inst.set_state(from.state);
    inst.facedown = facedown;
    inst.played_this_round = from.played_this_round;
    let inst = &mut st.cards[outgoing as usize];
    inst.set_state(CardState::Deck);
    inst.facedown = false;
    inst.played_this_round = false;
    log_swapped_into_discard(game, st, h, &[incoming]);
    active::expire_by_card(st, outgoing);
    active::expire_by_card(st, incoming);
    let (actor, state) = (st.hero_entity(h), from.state);
    st.emit(|| {
        GameEvent::new(EventType::DeckCardSwapped)
            .actor(actor)
            .meta("outgoing_card_id", V::Card(outgoing))
            .meta("incoming_card_id", V::Card(incoming))
            .meta("incoming_card_state", state.name())
            .meta("incoming_is_facedown", facedown)
    });
    StepResult::done()
}

/// `StealCoinsStep` (`steps/cards.py`): the actor takes up to `amount` coins (the number of
/// `amount_key`, if it has a value) from the hero of the key.
pub fn steal_coins(
    victim_key: Key,
    amount: u8,
    amount_key: Option<Key>,
    output_key: Option<Key>,
    st: &mut State,
) -> StepResult {
    let Some(victim_e) = st.ctx.entity(victim_key) else {
        return StepResult::done();
    };
    let Some(victim) = st.hero_of(victim_e) else {
        return StepResult::done();
    };
    let Some(actor_e) = st.current_actor else {
        return StepResult::done();
    };
    let Some(actor) = st.hero_of(actor_e) else {
        return StepResult::done();
    };
    let requested = match amount_key.and_then(|k| st.ctx.get(k)) {
        Some(Val::Int(n)) => *n,
        _ => i64::from(amount),
    };
    let stolen = requested.min(i64::from(st.heroes[victim as usize].gold));
    if stolen <= 0 {
        return StepResult::done();
    }
    let stolen = stolen as u16;
    st.heroes[victim as usize].gold -= stolen;
    let gold = &mut st.heroes[actor as usize].gold;
    *gold = gold.saturating_add(stolen);
    if let Some(k) = output_key {
        st.ctx.set(k, Val::Bool(true));
    }
    st.emit(|| {
        GameEvent::new(EventType::GoldGained)
            .actor(actor_e)
            .target(victim_e)
            .meta("amount", i32::from(stolen))
            .meta("reason", "steal")
    });
    StepResult::done()
}

/// `GainCoinsStep` (`steps/cards.py`) with a fixed value.
pub fn gain_coins(hero_key: Key, amount: u8, st: &mut State) -> StepResult {
    let Some((actor, h)) = st
        .ctx
        .entity(hero_key)
        .and_then(|e| st.hero_of(e).map(|h| (e, h)))
    else {
        return StepResult::done();
    };
    let gold = &mut st.heroes[h as usize].gold;
    *gold = gold.saturating_add(u16::from(amount));
    st.emit(|| {
        GameEvent::new(EventType::GoldGained)
            .actor(actor)
            .meta("amount", amount as i32)
            .meta("reason", "effect")
    });
    StepResult::done()
}

/// `GainItemStep` (`steps/cards.py`): `hero.items[stat] += amount` (the dictionary keeps the order in
/// which each item came in) and the `ITEM_GAINED` event.
pub fn gain_item(hero_key: Key, stat: Stat, amount: i8, st: &mut State) -> StepResult {
    let Some((actor, h)) = st
        .ctx
        .entity(hero_key)
        .and_then(|e| st.hero_of(e).map(|h| (e, h)))
    else {
        return StepResult::done();
    };
    let items = &mut st.heroes[h as usize].items;
    match items.iter_mut().find(|(s, _)| *s == stat) {
        Some(slot) => slot.1 += amount,
        None => items.push((stat, amount)),
    }
    st.emit(|| {
        GameEvent::new(EventType::ItemGained)
            .actor(actor)
            .meta("stat_type", stat.name())
            .meta("amount", i32::from(amount))
    });
    StepResult::done()
}

/// `SetCardInitiativeStep` (`steps/cards.py`): the turn's card of the hero of the key, not yet
/// resolved, gets `value` as printed initiative (the other initiative changes keep adding). From
/// `HURRY_UP_INITIATIVE_OVERRIDE` on it lasts until the card changes state; before it the printed
/// value is overwritten until a delayed trigger of the turn writes it back.
#[inline(never)]
pub fn set_card_initiative(hero_key: Key, value: u8, game: &Game, st: &mut State) -> StepResult {
    let Some(target) = st.ctx.entity(hero_key) else {
        return StepResult::done();
    };
    let Some(h) = st.hero_of(target) else {
        return StepResult::done();
    };
    let Some(card) = st.heroes[h as usize].current else {
        return StepResult::done();
    };
    if st.cards[card as usize].state != CardState::Unresolved {
        return StepResult::done();
    }
    if game.rules_since(rules_version::HURRY_UP_INITIATIVE_OVERRIDE) {
        st.cards[card as usize].initiative_override = value;
    } else {
        overwrite_until_end_of_turn(card, value, game, st);
    }
    let actor = st.current_actor;
    st.emit(|| {
        GameEvent::new(EventType::EffectCreated)
            .actor(actor)
            .target(target)
            .meta("effect", "initiative_override")
            .meta("card_id", V::Card(card))
            .meta("value", i32::from(value))
    });
    StepResult::done()
}

/// `SetCardInitiativeStep._overwrite_until_end_of_turn`: the printed initiative becomes `value` and a
/// THIS_TURN delayed trigger, sourced from whoever acts, writes the old one back when the turn ends. Like
/// any effect sourced from the actor it is cancelled, without its steps, if that hero is defeated first:
/// then the card keeps the new initiative for the rest of the game.
#[cold]
#[inline(never)]
fn overwrite_until_end_of_turn(card: CardId, value: u8, game: &Game, st: &mut State) {
    let original = rules::effective_initiative(game, st, card) as u8;
    st.cards[card as usize].initiative_override = CardInst::PRINTED | value;
    // Python's source is "system" with nobody acting, which no Hurry Up! reaches (a card's step).
    let Some(actor) = st.current_actor else {
        return;
    };
    let delayed = active::ActiveEffect {
        source: actor,
        is_active: true,
        finishing_steps: vec![Step::RestoreCardInitiative { card, original }.into()],
        ..active::ActiveEffect::new(
            active::EffectType::DelayedTrigger,
            active::EffectScope {
                shape: active::Shape::Global,
                range: 0,
                origin: None,
                affects: active::AffectsFilter::AllUnits,
            },
            active::DurationType::ThisTurn,
        )
    };
    active::create_effect(game, st, delayed);
}

/// `RestoreCardInitiativeStep`: writes the printed initiative back (what it was when Hurry Up! came).
#[cold]
#[inline(never)]
pub fn restore_card_initiative(
    card: CardId,
    original: u8,
    game: &Game,
    st: &mut State,
) -> StepResult {
    st.cards[card as usize].initiative_override =
        if i16::from(original) == i16::from(game.cards[card as usize].initiative) {
            0
        } else {
            CardInst::PRINTED | original
        };
    StepResult::done()
}

/// `CheckSoloWinStep` (`steps/cards.py`): with `threshold` coins or more, the hero of the key (with no
/// value in it, whoever acts) wins alone.
pub fn check_solo_win(hero_key: Key, threshold: u16, st: &State) -> StepResult {
    let hero = st
        .ctx
        .entity(hero_key)
        .or(st.current_actor)
        .and_then(|e| st.hero_of(e));
    match hero {
        Some(h) if st.heroes[h as usize].gold >= threshold => StepResult::then(vec![
            Step::TriggerGameOver {
                winner: crate::engine::combat::Winner::Hero(h),
                condition: crate::engine::combat::Victory::AFistfulOfCoins,
            }
            .into(),
        ]),
        _ => StepResult::done(),
    }
}

/// `_clear_steps` (`steps/cards.py`): `MultiSelectStep` of the tokens within 1 tile and
/// `ForEachStep` of `RemoveTokenStep`.
pub fn clear(hero: u8, game: &Game, st: &mut State) -> StepResult {
    if !st.has_board_presence(game, hero) {
        return StepResult::done();
    }
    // With the actor not on the board (an override's `force_actor` or `remove_entity` in the middle of the
    // action), Python's `RangeFilter` has no origin and no token is within 1 tile: the
    // `MultiSelectStep` (minimum 0, no candidates) records the empty list and ends.
    let Some(o) = st.current_actor.and_then(|a| st.position(a)) else {
        st.ctx.set(Key::ClearTargets, Val::List(Vec::new()));
        return StepResult::done();
    };
    let near_token = st.entities.iter().zip(st.pos.iter()).any(|(e, p)| {
        matches!(e.kind, EntityKind::Token(_))
            && p.is_some_and(|p| game.board.tile(p).hex.distance(game.board.tile(o).hex) <= 1)
    });
    // With no token next to you, the two steps only record the empty list: the shortcut saves pushing them.
    if !near_token {
        st.ctx.set(Key::ClearTargets, Val::List(Vec::new()));
        return StepResult::done();
    }
    let remove = Step::RemoveToken {
        token: UnitRef::Key(Key::TargetId),
    };
    StepResult::then(vec![
        clear_select().into(),
        ForEach::new(Key::ClearTargets, Key::TargetId, vec![remove.into()]).into(),
    ])
}

/// `_clear_selection` (`steps/cards.py`).
fn clear_select() -> MultiSelect {
    MultiSelect {
        target: TargetType::UnitOrToken,
        ..MultiSelect::units(
            "Select tokens to clear. ({}/{})",
            Key::ClearTargets,
            6,
            vec![
                Filter::UnitType(UnitKind::Token),
                Filter::within(1),
                Filter::Immunity,
            ],
        )
    }
}

/// `PerformPrimaryActionStep` (`steps/cards.py`): the primary action of another card of the hero, as a
/// nested action. The card counts for aiming, immunity and effects until `RestoreActionContext`.
pub fn perform_primary_action(
    card_key: Key,
    hero: Option<u8>,
    exclude_target_key: Option<Key>,
    base: &mut Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(&Val::Card(card)) = st.ctx.some(card_key) else {
        return StepResult::done();
    };
    let Some(h) = hero.or_else(|| st.actor_hero()) else {
        return StepResult::done();
    };
    let gh = &game.heroes[h as usize];
    let on_hero = (gh.deck.contains(&card) || gh.spells.contains(&card))
        && !matches!(
            st.cards[card as usize].state,
            CardState::Item | CardState::Passive | CardState::Retired
        );
    // Face down, the card has no effect (`current_effect_id`) nor primary action.
    let primary = rules::current_primary(game, st, card);
    let (Some(primary), true, Some(_)) = (primary, on_hero, game.effect(card)) else {
        return StepResult::done();
    };
    let action = if primary == Action::DefenseSkill {
        Action::Skill
    } else {
        primary
    };
    let unit = st.hero_entity(h);
    if !rules::can_perform_action(game, st, unit, action, Some(card)) {
        return StepResult::done();
    }
    if let Some(replacement) = replacement_action(game, st, h, card, action) {
        match base.pending.take() {
            Some(Sel::Action(a)) if a == replacement => {
                st.ctx.push_action_context(replacement, card, unit);
                let step = match replacement {
                    Action::FastTravel => Step::FastTravelSequence {
                        unit: h,
                        require_zone_change: false,
                        is_movement_action: true,
                    },
                    _ => Step::Clear { hero: h },
                };
                return StepResult::then(vec![step.into(), restore_action_context()]);
            }
            Some(Sel::Action(a)) if a == action => {}
            _ => {
                let mut options = vec![action, replacement];
                let mut disabled = Vec::new();
                if action == Action::Attack
                    && st.probe_depth == 0
                    && crate::engine::probe::narrows(game, st, h)
                {
                    // Offer filter: no attack without a target to choose (`goa2.engine.probe`).
                    let frame = Frame {
                        base: base.clone(),
                        step: Step::PerformPrimaryAction {
                            card_key,
                            hero,
                            exclude_target_key,
                        },
                    };
                    let does = |st: &State| {
                        crate::engine::probe::choice_does_something(
                            game,
                            st,
                            &frame,
                            Sel::Action(action),
                        )
                    };
                    let marks = crate::engine::probe::marks(game, st, h);
                    let does = if marks {
                        crate::engine::probe::marking(st, does)
                    } else {
                        does(st)
                    };
                    if !does && marks {
                        // A human seat keeps the attack on offer, disabled; the replacement stays enabled.
                        disabled.push(Disabled {
                            option: Sel::Action(action),
                            reason: DisabledReason::NoValidTarget,
                        });
                    } else if !does {
                        options.remove(0);
                    }
                }
                let info = |a: Action| {
                    let text = if a == action {
                        "Primary: {}"
                    } else {
                        "Replacement: {}"
                    };
                    OptionInfo::new(Prompt::with(text, &[V::Action(a)])).meta("type", a)
                };
                let req = Request::new(
                    ReqKind::ChooseAction,
                    Player::Hero(h),
                    Prompt::with("Choose an action to perform on {}", &[V::CardName(card)]),
                    options.iter().map(|a| Sel::Action(*a)).collect(),
                )
                .disabled(disabled)
                .live(st, |r| r.info(options.iter().map(|a| info(*a))));
                return st.ask(req);
            }
        }
    }
    st.ctx.push_action_context(action, card, unit);
    // The values come out after swapping the context: the aura card is the nested one, like Python's
    // `performing_card=card`.
    let mut steps = crate::effects::get_steps(game, st, h, card);
    if let Some(key) = exclude_target_key {
        inject_exclusion(&mut steps, key);
    }
    steps.push(restore_action_context());
    StepResult::then(steps)
}

/// `ForceDefenseCardMovementStep` (`steps/movement.py`). From `SHARED_ACTION_LIFECYCLE` the forced move is a
/// full action of the card (`_build_action_with_lifecycle`); before, the bare movement steps.
pub fn force_defense_card_movement(defender_key: Key, game: &Game, st: &mut State) -> StepResult {
    let Some(&Val::Card(card)) = st.ctx.some(Key::DefenseCardId) else {
        return StepResult::done();
    };
    let defender = [defender_key, Key::DefenderId]
        .into_iter()
        .find_map(|k| st.ctx.get(k).filter(|v| v.truthy()).and_then(Val::entity));
    let Some((raw, h)) = defender.and_then(|d| Some((d, st.hero_of(d)?))) else {
        return StepResult::done();
    };
    let me = st.hero_entity(h);
    // The card may be in the discard or still played.
    let hs = &st.heroes[h as usize];
    if !hs.discard.contains(&card) && !hs.played.iter().flatten().any(|c| *c == card) {
        return StepResult::done();
    }
    // The defender "does" the movement action (if able): what forbids movement applies against the
    // defense card.
    // `str(defender_id)`: the defender's raw id (the piece, in the multi-piece hero) is who moves and
    // who the prohibitions text checks; the owner of the card and the hand comes from `get_hero`.
    if !rules::can_perform_action(game, st, raw, Action::Movement, Some(card)) {
        return StepResult::done();
    }
    // Face down, the card lost its actions (`current_*`).
    let primary = rules::current_primary(game, st, card) == Some(Action::Movement);
    let secondary = rules::current_secondary(game, st, card)
        .iter()
        .find(|(a, _)| *a == Action::Movement)
        .map(|&(_, v)| v as i32);
    if !primary && secondary.is_none() {
        return StepResult::done();
    }
    st.ctx.push_action_context(Action::Movement, card, me);
    if !game.rules_since(rules_version::SHARED_ACTION_LIFECYCLE) {
        let movement =
            forced_movement_before_lifecycle(game, st, (h, raw, me), card, primary, secondary);
        return StepResult::then(swap_actor_around(raw, movement));
    }
    let (value, mut action_steps) = if primary {
        let stats = crate::effects::compute_card_stats(game, st, raw, card);
        let steps = if game.effect(card).is_some() {
            crate::effects::get_steps(game, st, h, card)
        } else {
            let step = MoveSequence {
                piece: (raw != me).then_some(raw),
                ..MoveSequence::new(h, stats.primary_value, Key::TargetHex)
            };
            vec![step.into()]
        };
        (stats.primary_value, steps)
    } else {
        let base = secondary.unwrap_or(0);
        let value = rules::computed_stat(game, st, raw, Stat::Movement, base);
        let step = MoveSequence {
            range_stat: true,
            piece: (raw != me).then_some(raw),
            ..MoveSequence::new(h, base, Key::TargetHex)
        };
        (value, vec![step.into()])
    };
    for f in &mut action_steps {
        if let Step::MoveSequence(m) = &mut f.step {
            if !primary {
                m.destination_key = Key::SjForcedDest;
            }
            m.force_straight_line = true;
            m.force_full_distance = true;
            f.base.optional = false;
        }
    }
    let action = CardAction {
        hero: h,
        card,
        action: Action::Movement,
        value,
        is_primary: primary,
    };
    let lifecycle = lifecycle_without_piece(game, st, action, action_steps, false);
    StepResult::then(swap_actor_around(raw, lifecycle))
}

/// The defender acts while moving; another hero's `RestoreActionContext` holds the abort (his incapacity
/// does not stop the attacker's text).
fn swap_actor_around(raw: EntityId, movement: Vec<Frame>) -> Vec<Frame> {
    let mut steps: Vec<Frame> = vec![
        Step::SetActor {
            actor: UnitRef::Id(raw),
            save_key: Some(Key::SjSavedActor),
        }
        .into(),
    ];
    steps.extend(movement);
    steps.push(
        Step::RestoreActionContext {
            other_hero_action: true,
        }
        .into(),
    );
    steps.push(
        Step::SetActor {
            actor: UnitRef::Key(Key::SjSavedActor),
            save_key: Some(Key::SjSavedActorUnused),
        }
        .into(),
    );
    steps
}

/// The forced movement before `SHARED_ACTION_LIFECYCLE` (`_build_primary_movement_steps` and the
/// secondary's `MoveSequenceStep`): the card's own steps, or the one move, with no action cycle around them,
/// so no passive, no pre-action step and (secondary) no item bonus on the distance.
/// `who` is the defender's hero, the piece (`defender_id`) and the hero's own unit.
#[cold]
#[inline(never)]
fn forced_movement_before_lifecycle(
    game: &Game,
    st: &State,
    who: (u8, EntityId, EntityId),
    card: CardId,
    primary: bool,
    secondary: Option<i32>,
) -> Vec<Frame> {
    let (h, raw, me) = who;
    if primary {
        // `_build_primary_movement_steps`: the card's text with the straight line and the full distance
        // injected into its top-level moves; with no effect, nothing.
        let mut steps = if game.effect(card).is_some() {
            crate::effects::get_steps(game, st, h, card)
        } else {
            Vec::new()
        };
        for f in &mut steps {
            if let Step::MoveSequence(m) = &mut f.step {
                m.force_straight_line = true;
                m.force_full_distance = true;
                f.base.optional = false;
            }
        }
        return steps;
    }
    let step = MoveSequence {
        piece: (raw != me).then_some(raw),
        force_straight_line: true,
        force_full_distance: true,
        ..MoveSequence::new(h, secondary.unwrap_or(0), Key::SjForcedDest)
    };
    vec![step.into()]
}

fn restore_action_context() -> Frame {
    Step::RestoreActionContext {
        other_hero_action: false,
    }
    .into()
}

/// `_replacement_action`: fast travel in place of movement, clear in place of attack, only
/// when they would do something. Before `REPERFORM_OFFERS_REPLACEMENT` a re-performed primary
/// offered no replacement.
pub fn replacement_action(
    game: &Game,
    st: &State,
    h: u8,
    card: CardId,
    action: Action,
) -> Option<Action> {
    if !game.rules_since(rules_version::REPERFORM_OFFERS_REPLACEMENT) {
        return None;
    }
    let replacement = match action {
        Action::Movement => Action::FastTravel,
        Action::Attack => Action::Clear,
        _ => return None,
    };
    if !rules::can_perform_action(game, st, st.hero_entity(h), replacement, Some(card)) {
        return None;
    }
    let available = match replacement {
        Action::FastTravel => rules::fast_travel_has_safe_zone(game, st, h),
        _ => st
            .current_actor
            .is_some_and(|a| !clear_select().candidates(game, st, a).is_empty()),
    };
    available.then_some(replacement)
}

/// `_inject_exclusion_filter`: removes from the nested action's unit choices whatever is in the key.
fn inject_exclusion(steps: &mut [Frame], key: Key) {
    let exclusion = || Filter::ExcludeIdentity {
        exclude_self: false,
        exclude_keys: vec![key],
    };
    for f in steps {
        match &mut f.step {
            Step::Select(s) if matches!(s.target, TargetType::Unit | TargetType::UnitOrToken) => {
                s.filters.push(exclusion())
            }
            Step::MultiSelect(m)
                if matches!(m.target, TargetType::Unit | TargetType::UnitOrToken) =>
            {
                m.filters.push(exclusion())
            }
            Step::AttackSequence(a) => a.target_filters.push(exclusion()),
            Step::MayRepeatOnce(m) => inject_exclusion(&mut m.steps_template, key),
            Step::ForEach(e) => inject_exclusion(&mut e.steps_template, key),
            Step::CreateEffect(c) => inject_exclusion(&mut c.effect.finishing_steps, key),
            Step::PerformPrimaryAction {
                exclude_target_key: inner @ None,
                ..
            } => *inner = Some(key),
            _ => {}
        }
    }
}

/// An option of the action menu.
#[derive(Copy, Clone)]
struct MenuOption {
    action: Action,
    value: i32,
    primary: bool,
    /// The card carries no value and the action has no computed one: the text shows "-".
    no_value: bool,
}

impl MenuOption {
    /// What Python sends along: the text "Primary: ATTACK (4)" and the `type` and `value` metadata.
    fn info(self) -> OptionInfo {
        let text = match (self.primary, self.no_value) {
            (true, false) => "Primary: {} ({})",
            (true, true) => "Primary: {} (-)",
            (false, false) => "Secondary: {} ({})",
            (false, true) => "Secondary: {} (-)",
        };
        OptionInfo::new(Prompt::with(
            text,
            &[V::Action(self.action), V::Int(self.value)],
        ))
        .meta("type", self.action)
        .meta("value", self.value)
    }
}

/// The action menu's options, in Python's order: the primary and the secondaries in the card's order.
/// With `only`, only those of one action: whoever already received the answer only looks for the chosen one, and the whole
/// menu (which consults `can_perform_action` and each option's attribute) cost almost the same
/// again.
fn action_options(
    hero: u8,
    game: &Game,
    st: &State,
    card: CardId,
    only: Option<Action>,
    fast_travel_needs_a_safe_zone: bool,
) -> Vec<MenuOption> {
    let unit = st.hero_entity(hero);
    let available = |a: Action| -> bool {
        if only.is_some_and(|only| a != only) {
            return false;
        }
        if !rules::can_perform_action(game, st, unit, a, Some(card)) {
            return false;
        }
        a != Action::FastTravel
            || !fast_travel_needs_a_safe_zone
            || rules::fast_travel_has_safe_zone(game, st, hero)
    };
    // `compute_option`.
    let option = |a: Action, base: Option<i8>, primary: bool| {
        let stat = match a {
            Action::Movement => Some(Stat::Movement),
            Action::Attack => Some(Stat::Attack),
            Action::Defense | Action::DefenseSkill => Some(Stat::Defense),
            _ => None,
        };
        let b = base.unwrap_or(0) as i32;
        let value = match stat {
            Some(s) => rules::computed_stat(game, st, unit, s, b),
            None => b,
        };
        MenuOption {
            action: a,
            value,
            primary,
            no_value: base.is_none() && stat.is_none(),
        }
    };
    let mut options = Vec::new();
    let primary = rules::current_primary(game, st, card);
    match primary {
        Some(a) if a != Action::Defense && a != Action::DefenseSkill => {
            if available(a) {
                options.push(option(
                    a,
                    rules::current_primary_value(game, st, card),
                    true,
                ));
            }
        }
        Some(Action::DefenseSkill) if available(Action::Skill) => {
            options.push(option(
                Action::Skill,
                rules::current_primary_value(game, st, card),
                true,
            ));
        }
        _ => {}
    }
    for &(a, v) in rules::current_secondary(game, st, card) {
        if a != Action::Defense && available(a) {
            options.push(option(a, Some(v), false));
        }
    }
    options
}

/// The steps of a secondary action of `card` done by `hero` (the same translation as the turn's action
/// menu and `PerformCardActionStep`): movement, fast travel, attack, clear or nothing.
fn secondary_steps(
    hero: u8,
    game: &Game,
    st: &State,
    card: CardId,
    act: Action,
    val: i32,
) -> Vec<Frame> {
    let secondary = |a: Action| {
        rules::current_secondary(game, st, card)
            .iter()
            .find(|(x, _)| *x == a)
            .map(|(_, v)| *v as i32)
    };
    match act {
        Action::Movement => vec![
            MoveSequence {
                range_stat: true,
                ..MoveSequence::new(hero, secondary(act).unwrap_or(val), Key::TargetHex)
            }
            .into(),
        ],
        Action::FastTravel => {
            vec![
                Step::FastTravelSequence {
                    unit: hero,
                    require_zone_change: false,
                    is_movement_action: true,
                }
                .into(),
            ]
        }
        Action::Attack => {
            let mut range = rules::base_stat(game, st, card, Stat::Range);
            if range == 0 {
                range = 1;
            }
            let mut atk =
                crate::engine::combat::AttackSequence::new(secondary(act).unwrap_or(val), range);
            atk.damage_stat = true;
            atk.range_stat = true;
            vec![Step::AttackSequence(Box::new(atk)).into()]
        }
        Action::Clear => vec![Step::Clear { hero }.into()],
        _ => vec![Step::LogMessage.into()],
    }
}

/// Where `PerformCardActionStep` gets the card from.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CardSource {
    /// `previous_slot=True`: the card in the owner's previous turn slot (NebKher's Mind Grip).
    PreviousSlot,
    /// `card_key`: the card stored in the context, one from the deck or from the owner's spells (Gydion's
    /// cast spell).
    Key(Key),
}

/// `PerformCardActionStep` (`steps/cards.py`, NebKher's Mind Grip and Gydion's spells): does
/// an action of a card that is not the turn's card of whoever acts, as the copier: the card's action menu
/// without the defense, the card's values with the copier as the actor. `token_type_override` and
/// `skip_markers` apply to the copier and to everything the action builds, until
/// `RestoreActionContext`.
#[derive(Clone, Debug)]
pub struct PerformCardAction {
    pub card: CardSource,
    /// `card_owner_key`: the key with the hero who owns the card.
    pub card_owner_key: Key,
    /// `hero_id`: who copies the action.
    pub performer: u8,
    pub token_type_override: Option<crate::domain::state::TokenType>,
    pub skip_markers: bool,
    /// `suppress_after_resolve_card`: without the `AFTER_RESOLVE_CARD` passive at the end (a spell does not
    /// resolve a card).
    pub suppress_after_resolve_card: bool,
}

impl PerformCardAction {
    pub fn resolve(&self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        let performer = self.performer;
        let me = st.hero_entity(performer);
        let owner = st
            .ctx
            .entity(self.card_owner_key)
            .and_then(|e| st.hero_of(e))
            .unwrap_or(performer);
        let card = match self.card {
            // `card_in_turn_slot(turn - 1)`: the slot is `turn - 2` (zero-based), and with no card in it, nothing.
            CardSource::PreviousSlot => (st.turn as usize).checked_sub(2).and_then(|slot| {
                st.heroes[owner as usize]
                    .played
                    .get(slot)
                    .copied()
                    .flatten()
            }),
            // The context's card, if it belongs to the owner (the deck and the spells; the ultimate does not count).
            CardSource::Key(key) => match st.ctx.some(key) {
                Some(&Val::Card(c))
                    if game.heroes[owner as usize].deck.contains(&c)
                        || game.heroes[owner as usize].spells.contains(&c) =>
                {
                    Some(c)
                }
                _ => None,
            },
        };
        let Some(card) = card else {
            return StepResult::done();
        };
        let chosen = match base.pending {
            Some(Sel::Action(a)) => Some(a),
            _ => None,
        };
        let narrowed = crate::engine::probe::narrows(game, st, performer);
        // A human seat keeps production's whole menu and sees what the filter would hide disabled.
        let marks = narrowed && crate::engine::probe::marks(game, st, performer);
        let mut disabled = Vec::new();
        // Production offers every action that can be performed; the fast travel with nowhere safe to go is
        // left out only for a seat with the offer filter on (the normal menu of the turn leaves it out for all).
        // An answer is accepted whatever the offer was: only a question being asked is narrowed.
        let mut options = action_options(
            performer,
            game,
            st,
            card,
            chosen,
            narrowed && !marks && chosen.is_none(),
        );
        if base.pending.is_none() && st.probe_depth <= 2 && narrowed {
            // Offer filter: no attack or skill whose first mandatory choice has nothing to
            // choose (`goa2.engine.probe`).
            let frame = Frame {
                base: base.clone(),
                step: Step::PerformCardAction(Box::new(self.clone())),
            };
            if marks {
                let mut dead = dead_actions(game, st, &frame, &options, performer);
                if options.iter().any(|o| o.action == Action::FastTravel)
                    && !rules::fast_travel_has_safe_zone(game, st, performer)
                {
                    dead.push(Disabled {
                        option: Sel::Action(Action::FastTravel),
                        reason: DisabledReason::NoSafeDestination,
                    });
                }
                disabled = crate::engine::probe::marks_of(options.len(), dead);
            } else {
                let offered: Vec<MenuOption> = options
                    .iter()
                    .copied()
                    .filter(|o| {
                        !matches!(o.action, Action::Attack | Action::Skill)
                            || does_something(game, st, &frame, o.action, performer)
                    })
                    .collect();
                // With nothing left, a rehearsal says the action cannot be done; a real question
                // falls back to production's full menu.
                if !options.is_empty() && offered.is_empty() && st.probe_depth > 0 {
                    return StepResult::abort();
                }
                if !offered.is_empty() {
                    options = offered;
                }
            }
        }
        if let Some(Sel::Action(choice)) = base.pending
            && let Some(&MenuOption {
                action: act,
                value: val,
                ..
            }) = options.iter().find(|o| o.action == choice)
        {
            let primary = rules::current_primary(game, st, card);
            let is_primary = Some(act) == primary
                || (primary == Some(Action::DefenseSkill) && act == Action::Skill);
            st.ctx.push_action_context(act, card, st.hero_entity(owner));
            if self.token_type_override.is_some() || self.skip_markers {
                st.ctx.set(Key::SubstitutionActorId, Val::Entity(me));
                st.ctx.set(
                    Key::TokenTypeOverride,
                    self.token_type_override
                        .map_or(Val::None, |t| Val::Str(t.name())),
                );
                st.ctx.set(Key::SkipMarkers, Val::Bool(self.skip_markers));
            }
            let action_steps = if is_primary {
                st.ctx.set(Key::ReperformingCardId, Val::Card(card));
                if game.effect(card).is_some() {
                    effects::get_steps(game, st, performer, card)
                } else {
                    // With no registered effect: the primitives.
                    let stats = effects::compute_card_stats(game, st, me, card);
                    match act {
                        Action::Attack => vec![
                            crate::engine::combat::AttackSequence::new(
                                stats.primary_value,
                                if stats.range == 0 { 1 } else { stats.range },
                            )
                            .into(),
                        ],
                        Action::Movement => vec![
                            MoveSequence::new(performer, stats.primary_value, Key::TargetHex)
                                .into(),
                        ],
                        _ => Vec::new(),
                    }
                }
            } else {
                secondary_steps(performer, game, st, card, act, val)
            };
            let mut steps = card_action_lifecycle_with(
                game,
                st,
                CardAction {
                    hero: performer,
                    card,
                    action: act,
                    value: val,
                    is_primary,
                },
                action_steps,
                !self.suppress_after_resolve_card,
            );
            steps.push(restore_action_context());
            return StepResult::then(steps);
        }
        if chosen.is_some() {
            // Answer outside the menu: the request goes out again, with the whole menu.
            options = action_options(performer, game, st, card, None, narrowed && !marks);
        }
        let req = Request::new(
            ReqKind::ChooseAction,
            Player::Hero(performer),
            Prompt::with("Choose an action to perform on {}", &[V::CardName(card)]),
            options.iter().map(|o| Sel::Action(o.action)).collect(),
        )
        .disabled(disabled)
        .live(st, |r| r.info(options.iter().map(|o| o.info())));
        st.ask(req)
    }
}

/// `SwapResolvedCardsStep` (`steps/cards.py`): two RESOLVED cards of the same hero swap
/// slots, without ending their active effects (they follow the card, not the slot). Without both
/// resolved in the slots, nothing happens.
pub fn swap_resolved_cards(
    hero_key: Key,
    card_a_key: Key,
    card_b_key: Key,
    st: &mut State,
) -> StepResult {
    let Some((victim, h)) = st
        .ctx
        .entity(hero_key)
        .and_then(|e| st.hero_of(e).map(|h| (e, h)))
    else {
        return StepResult::done();
    };
    let (Some(&Val::Card(a)), Some(&Val::Card(b))) =
        (st.ctx.some(card_a_key), st.ctx.some(card_b_key))
    else {
        return StepResult::done();
    };
    if a == b {
        return StepResult::done();
    }
    let slot = |c: CardId| {
        st.heroes[h as usize]
            .played
            .iter()
            .position(|x| *x == Some(c))
            .filter(|_| st.cards[c as usize].state == CardState::Resolved)
    };
    let (Some(ia), Some(ib)) = (slot(a), slot(b)) else {
        return StepResult::done();
    };
    st.heroes[h as usize].played.swap(ia, ib);
    let (ca, cb) = (st.cards[a as usize], st.cards[b as usize]);
    for (card, from) in [(a, cb), (b, ca)] {
        let inst = &mut st.cards[card as usize];
        inst.set_state(from.state);
        inst.facedown = from.facedown;
        inst.played_this_round = from.played_this_round;
    }
    let actor = st.current_actor;
    st.emit(|| {
        GameEvent::new(EventType::ResolvedCardsSwapped)
            .actor(actor)
            .target(victim)
            .meta("card_a_id", V::Card(a))
            .meta("card_b_id", V::Card(b))
    });
    StepResult::done()
}

/// The offer filter's test of an attack or a skill of the menu, for a seat that has it on. An attack
/// does something if it has something to choose. A skill of a real question, in the resolution (not in a
/// rehearsal, and not at planning, where a condition may still open by the hero's turn), has to change
/// the game on some path of the hero's own answers (`probe::skill_does_something`): asking for a target
/// is not enough when pulling the unit that is already adjacent moves nothing.
fn does_something(game: &Game, st: &State, frame: &Frame, action: Action, hero: u8) -> bool {
    use crate::engine::probe;
    if net_tests(game, st, action) {
        probe::skill_does_something(game, st, frame, Sel::Action(action), hero)
    } else {
        probe::choice_does_something(game, st, frame, Sel::Action(action))
    }
}

/// Is `action` tested by the net-effect rehearsal (`does_something`) and not by the cheap one?
fn net_tests(game: &Game, st: &State, action: Action) -> bool {
    action == Action::Skill
        && game.idle_skills_hidden
        && !st.in_simulation
        && st.probe_depth == 0
        && st.phase == Phase::Resolution
}

/// The attacks and skills of `options` that the filter would hide from a bot, each with its reason, for a
/// seat that is only shown them disabled (`probe::marks`). An attack or a skill with nothing to choose has
/// no valid target; a skill that chooses and then changes nothing has no effect (told apart by the
/// cheap rehearsal, which only runs for a skill the net-effect one just called idle).
fn dead_actions(
    game: &Game,
    st: &mut State,
    frame: &Frame,
    options: &[MenuOption],
    hero: u8,
) -> Vec<Disabled> {
    use crate::engine::probe;
    probe::marking(st, |st| {
        options
            .iter()
            .filter(|o| matches!(o.action, Action::Attack | Action::Skill))
            .filter(|o| !does_something(game, st, frame, o.action, hero))
            .map(|o| {
                let nothing_to_choose = !net_tests(game, st, o.action)
                    || !probe::choice_does_something(game, st, frame, Sel::Action(o.action));
                Disabled {
                    option: Sel::Action(o.action),
                    reason: if nothing_to_choose {
                        DisabledReason::NoValidTarget
                    } else {
                        DisabledReason::NoEffect
                    },
                }
            })
            .collect()
    })
}

/// `ResolveCardStep` (`steps/cards.py`): the turn's action menu.
pub fn resolve_card(hero: u8, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    let Some(card) = st.heroes[hero as usize].current else {
        return StepResult::done();
    };
    if !st.has_board_presence(game, hero) {
        return StepResult::done();
    }
    st.ctx.set(Key::CurrentCardId, Val::Card(card));
    let chosen = match base.pending {
        Some(Sel::Action(a)) => Some(a),
        _ => None,
    };
    let mut options = action_options(hero, game, st, card, chosen, true);
    let mut disabled = Vec::new();
    if base.pending.is_none()
        && st.probe_depth == 0
        && crate::engine::probe::narrows(game, st, hero)
    {
        // Offer filter: no attack or skill whose first mandatory choice has nothing to
        // choose (`goa2.engine.probe`).
        let frame = Frame {
            base: base.clone(),
            step: Step::ResolveCard { hero },
        };
        if crate::engine::probe::marks(game, st, hero) {
            // A human seat keeps the whole menu and sees those options disabled.
            let dead = dead_actions(game, st, &frame, &options, hero);
            disabled = crate::engine::probe::marks_of(options.len(), dead);
        } else {
            options.retain(|o| {
                !matches!(o.action, Action::Attack | Action::Skill)
                    || does_something(game, st, &frame, o.action, hero)
            });
        }
    }
    if let Some(Sel::Action(choice)) = base.pending
        && let Some(&MenuOption {
            action: act,
            value: val,
            ..
        }) = options.iter().find(|o| o.action == choice)
    {
        let primary = rules::current_primary(game, st, card);
        let is_primary =
            Some(act) == primary || (primary == Some(Action::DefenseSkill) && act == Action::Skill);
        st.ctx.set(Key::CurrentActionType, Val::Action(act));
        let action_steps: Vec<Frame> = if is_primary {
            vec![Step::ResolveCardText { card, hero }.into()]
        } else {
            secondary_steps(hero, game, st, card, act, val)
        };
        let action = CardAction {
            hero,
            card,
            action: act,
            value: val,
            is_primary,
        };
        return StepResult::then(card_action_lifecycle(game, st, action, action_steps));
    }
    if chosen.is_some() {
        // Answer outside the menu: the request goes out again, with the whole menu.
        options = action_options(hero, game, st, card, None, true);
    }
    let req = Request::new(
        ReqKind::ChooseAction,
        Player::Hero(hero),
        Prompt::with("Choose action for card {}", &[V::CardName(card)]),
        options.iter().map(|o| Sel::Action(o.action)).collect(),
    )
    .disabled(disabled)
    .live(st, |r| r.info(options.iter().map(|o| o.info())));
    st.ask(req)
}

/// The card action being resolved: who, with which card, which action, its value and whether it is the primary.
#[derive(Copy, Clone, Debug)]
pub struct CardAction {
    pub hero: u8,
    pub card: CardId,
    pub action: Action,
    pub value: i32,
    pub is_primary: bool,
}

/// `build_card_action_lifecycle` (`steps/cards.py`).
pub fn card_action_lifecycle(
    game: &Game,
    st: &State,
    action: CardAction,
    action_steps: Vec<Frame>,
) -> Vec<Frame> {
    card_action_lifecycle_with(game, st, action, action_steps, true)
}

/// `build_card_action_lifecycle(after_resolve_card=...)`: with `false`, without the
/// `AFTER_RESOLVE_CARD` passive at the end.
pub fn card_action_lifecycle_with(
    game: &Game,
    st: &State,
    action: CardAction,
    action_steps: Vec<Frame>,
    after_resolve_card: bool,
) -> Vec<Frame> {
    let mut steps = Vec::with_capacity(lifecycle_len(game, action, action_steps.len(), true));
    steps.push(Step::ChooseActingPiece { hero: action.hero }.into());
    lifecycle_into(
        &mut steps,
        game,
        st,
        action,
        action_steps,
        after_resolve_card,
    );
    steps
}

/// `build_card_action_lifecycle` without the `ChooseActingPieceStep` at the start (the defender's forced
/// movement does not choose a piece) and, with `after_resolve_card` false, without the `AFTER_RESOLVE_CARD`.
pub fn lifecycle_without_piece(
    game: &Game,
    st: &State,
    action: CardAction,
    action_steps: Vec<Frame>,
    after_resolve_card: bool,
) -> Vec<Frame> {
    let mut steps = Vec::with_capacity(lifecycle_len(game, action, action_steps.len(), false));
    lifecycle_into(
        &mut steps,
        game,
        st,
        action,
        action_steps,
        after_resolve_card,
    );
    steps
}

/// How many steps an action's cycle takes, at most, so the `Vec` is born the right size: the
/// list used to be built in three pieces (before, after and the total) that grew little by little, and each
/// growth was an allocation. It only sizes: getting it wrong costs a reallocation, never the result.
fn lifecycle_len(game: &Game, action: CardAction, action_steps: usize, piece: bool) -> usize {
    let act = action.action;
    let basic = rules::is_basic(game, action.card)
        && matches!(act, Action::Attack | Action::Movement | Action::Skill);
    usize::from(piece)
        + 3 // `action_checks_before`: BeforeAction and that of the movement
        + if action.is_primary { 3 } else { 0 } // action and discard before, AfterPrimaryAction
        + action_steps
        + 4 // `action_checks_after` without being basic: the attack's two marks, the action's and the skill's
        + if basic { 7 } else { 0 }
        + 1 // AfterResolveCard
}

/// The core of the cycle (`lifecycle_without_piece`), written into the `steps` that the caller sized.
fn lifecycle_into(
    steps: &mut Vec<Frame>,
    game: &Game,
    st: &State,
    action: CardAction,
    action_steps: Vec<Frame>,
    after_resolve_card: bool,
) {
    let hero = action.hero;
    action_checks_before_into(steps, Some(action.action));
    if action.is_primary {
        steps.push(
            Step::ResolvePreActionMovement {
                hero: HeroRef::Id(hero),
            }
            .into(),
        );
        steps.push(
            Step::ResolvePreActionDiscard(PreActionDiscard::new(HeroRef::Id(hero), true)).into(),
        );
    }
    let restrictions = move_restrictions(&action_steps);
    steps.extend(action_steps);
    action_checks_after_into(steps, game, st, action, restrictions);
    if after_resolve_card {
        steps.push(passive(Trigger::AfterResolveCard));
    }
}

fn passive(trigger: Trigger) -> Frame {
    Step::CheckPassiveAbilities {
        trigger,
        hero: None,
    }
    .into()
}

fn flag(key: Key, value: Val) -> Frame {
    Step::SetContextFlag { key, value }.into()
}

/// `action_checks_before`.
pub fn action_checks_before(act: Option<Action>) -> Vec<Frame> {
    let mut steps = Vec::with_capacity(2);
    action_checks_before_into(&mut steps, act);
    steps
}

fn action_checks_before_into(steps: &mut Vec<Frame>, act: Option<Action>) {
    steps.push(passive(Trigger::BeforeAction));
    match act {
        Some(Action::Attack) => steps.push(passive(Trigger::BeforeAttack)),
        Some(Action::Movement) => steps.push(passive(Trigger::BeforeMovement)),
        Some(Action::Skill) => steps.push(passive(Trigger::BeforeSkill)),
        _ => {}
    }
}

/// `action_checks_after`.
pub fn action_checks_after(
    game: &Game,
    st: &State,
    action: CardAction,
    restrictions: Val,
) -> Vec<Frame> {
    let mut steps = Vec::with_capacity(12);
    action_checks_after_into(&mut steps, game, st, action, restrictions);
    steps
}

fn action_checks_after_into(
    steps: &mut Vec<Frame>,
    game: &Game,
    st: &State,
    action: CardAction,
    restrictions: Val,
) {
    let CardAction {
        hero,
        card,
        action: act,
        value: val,
        is_primary,
    } = action;
    let faceup = !st.cards[card as usize].facedown;
    if act == Action::Attack && is_primary && faceup {
        steps.push(flag(Key::AttackEffectId, Val::Card(card)));
        steps.push(flag(Key::AttackCardId, Val::Card(card)));
    }
    match act {
        Action::Attack => steps.push(passive(Trigger::AfterAttack)),
        Action::Movement => steps.push(passive(Trigger::AfterMovement)),
        _ => {}
    }
    let color = if faceup {
        game.cards[card as usize].color
    } else {
        None
    };
    if act == Action::Skill && matches!(color, Some(Color::Gold | Color::Silver)) {
        steps.push(passive(Trigger::AfterBasicSkill));
    }
    if rules::is_basic(game, card)
        && matches!(act, Action::Attack | Action::Movement | Action::Skill)
    {
        steps.push(flag(Key::BasicActionType, Val::Action(act)));
        steps.push(flag(Key::BasicActionValue, Val::Int(val as i64)));
        if act == Action::Attack {
            let mut r = rules::base_stat(game, st, card, Stat::Range);
            if r == 0 {
                r = 1;
            }
            let computed = rules::computed_stat(game, st, st.hero_entity(hero), Stat::Range, r);
            steps.push(flag(Key::BasicActionRange, Val::Int(computed as i64)));
        }
        if is_primary && faceup {
            steps.push(flag(Key::BasicActionEffectId, Val::Card(card)));
        }
        steps.push(flag(Key::BasicActionCardId, Val::Card(card)));
        steps.push(flag(Key::BasicActionMoveRestrictions, restrictions));
        steps.push(passive(Trigger::AfterBasicAction));
    }
    if is_primary {
        steps.push(passive(Trigger::AfterPrimaryAction));
    }
}

/// `ResolveCardTextStep` (`steps/cards.py`): the primary action runs the card's effect.
pub fn resolve_card_text(_card: CardId, hero: u8, game: &Game, st: &mut State) -> StepResult {
    let Some(card) = st.heroes[hero as usize].current else {
        return StepResult::done();
    };
    st.ctx.set(Key::CurrentCardId, Val::Card(card));
    if st.cards[card as usize].facedown {
        return StepResult::done();
    }
    if game.effect(card).is_some() {
        return StepResult::then(effects::get_steps(game, st, hero, card));
    }
    not_ported!(
        "ResolveCardTextStep with no registered effect ({})",
        game.cards[card as usize].effect_id
    )
}

/// `RetrieveUnresolvedCardStep` (`steps/cards.py`, Emmitt, Alternative Timelines): after
/// revealing the two cards the hero returns one of them to hand, and the other stays as the turn's card.
/// Runs at the start of the resolution, before any hero acts. An answer outside the two cards
/// asks again.
#[inline(never)]
pub fn retrieve_unresolved_card(
    hero: u8,
    base: &mut Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let (Some(first), Some(second)) = (
        st.heroes[hero as usize].current,
        st.heroes[hero as usize].extra,
    ) else {
        return StepResult::done();
    };
    if let Some(Sel::Card(chosen)) = base.pending.take()
        && (chosen == first || chosen == second)
    {
        let kept = if chosen == first { second } else { first };
        st.heroes[hero as usize].extra = None;
        st.return_card_to_hand(hero, chosen);
        // `return_card_to_hand` erases the turn's card when it is the returned one: the one that stays is the turn's.
        st.heroes[hero as usize].current = Some(kept);
        let actor = st.hero_entity(hero);
        st.emit(|| {
            GameEvent::new(EventType::CardRetrieved)
                .actor(actor)
                .meta("card_id", V::Card(chosen))
                .meta("card_name", V::CardName(chosen))
                .meta("kept_card_id", V::Card(kept))
                .meta("source", "alternative_timelines")
        });
        return StepResult::done();
    }
    let option = |c: CardId| {
        OptionInfo::new(Prompt::with(
            "{} (initiative {})",
            &[
                V::CardName(c),
                V::Int(rules::effective_initiative(game, st, c)),
            ],
        ))
    };
    let req = Request::new(
        ReqKind::SelectCard,
        Player::Hero(hero),
        "Alternative Timelines: retrieve one of your unresolved cards.",
        vec![Sel::Card(first), Sel::Card(second)],
    )
    .live(st, |r| r.info([first, second].into_iter().map(option)));
    st.ask(req)
}

/// `RetrieveCardStep` (`steps/cards.py`): from play, the discard or the turn back to hand. With
/// `hero_key`, the card belongs to the hero stored in the key (with no value in it, nothing happens).
pub fn retrieve_card(card_key: Key, hero_key: Option<Key>, st: &mut State) -> StepResult {
    // The event's `actor_id` is the id as it came (the piece, in the multi-piece hero).
    let who = match hero_key {
        Some(k) => st.ctx.entity(k),
        None => st.current_actor,
    };
    let Some((actor, h)) = who.and_then(|e| st.hero_of(e).map(|h| (e, h))) else {
        return StepResult::done();
    };
    let Some(Val::Card(card)) = st.ctx.some(card_key).cloned() else {
        return StepResult::done();
    };
    let hero = &st.heroes[h as usize];
    // The turn's card counts too, whoever retrieves: Brynn's "retrieve this card", and a card discarded
    // this turn that is now waiting to be acted with (Time Capsule): that hero loses the turn.
    let turn_card = hero.current == Some(card);
    if !hero.played.contains(&Some(card)) && !hero.discard.contains(&card) && !turn_card {
        return StepResult::done();
    }
    st.return_card_to_hand(h, card);
    crate::engine::active::expire_by_card(st, card);
    st.emit(|| {
        GameEvent::new(EventType::CardRetrieved)
            .actor(actor)
            .meta("card_id", V::Card(card))
            .meta("card_name", V::CardName(card))
    });
    StepResult::done()
}

/// `RetrieveCardStep(retrieve_all_discarded=True)`: the whole discard of the hero of the key goes back to
/// hand (each card removes its active effect), and each one has its own `CARD_RETRIEVED`.
pub fn retrieve_all_discarded(hero_key: Key, st: &mut State) -> StepResult {
    let Some((actor, h)) = st
        .ctx
        .entity(hero_key)
        .and_then(|e| st.hero_of(e).map(|h| (e, h)))
    else {
        return StepResult::done();
    };
    let cards = st.heroes[h as usize].discard.clone();
    for card in cards {
        st.return_card_to_hand(h, card);
        crate::engine::active::expire_by_card(st, card);
        st.emit(|| {
            GameEvent::new(EventType::CardRetrieved)
                .actor(actor)
                .meta("card_id", V::Card(card))
                .meta("card_name", V::CardName(card))
        });
    }
    StepResult::done()
}

/// `SwapItemCardStep` (`steps/cards.py`): the item card (`item_card_key`, in ITEM state) and the
/// card `target_card_key` (with an item attribute, outside ITEM, of the same level and color)
/// swap places: the item card takes the other's slot (hand, discard, turn's card or played
/// slot) with its state, facing and "played this round"; and the other becomes the item. The hero's
/// items pass from one attribute to the other (`-1` on the item card's, `+1` on the new one's) and
/// `ITEM_GAINED` comes out for the new attribute. Without a hero, cards, or if something does not check out, nothing happens.
pub fn swap_item_card(
    hero_key: Key,
    item_card_key: Key,
    target_card_key: Key,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(h) = st.ctx.entity(hero_key).and_then(|e| st.hero_of(e)) else {
        return StepResult::done();
    };
    let card = |k: Key| match st.ctx.some(k) {
        Some(Val::Card(c)) => Some(*c),
        _ => None,
    };
    let (Some(item_card), Some(target)) = (card(item_card_key), card(target_card_key)) else {
        return StepResult::done();
    };
    let equipped = st.cards[item_card as usize].state == CardState::Item;
    swap_item_cards(h, item_card, target, game, st);
    // Logged here and not below: a swap made by vote (`by_vote`) discards nothing.
    if equipped {
        log_swapped_into_discard(game, st, h, &[item_card]);
    }
    StepResult::done()
}

/// The core of `SwapItemCardStep` with the cards already chosen (the `swap_item_card` override
/// chooses them without going through the context). If something does not check out, nothing happens.
pub fn swap_item_cards(h: u8, item_card: CardId, target: CardId, game: &Game, st: &mut State) {
    if item_card == target {
        return;
    }
    let (item_def, target_def) = (
        &game.cards[item_card as usize],
        &game.cards[target as usize],
    );
    let (Some(item_stat), Some(target_stat)) = (item_def.item, target_def.item) else {
        return;
    };
    let owned = |c: CardId| game.card_owner(c) == Some(h);
    if !owned(item_card)
        || !owned(target)
        || st.cards[item_card as usize].state != CardState::Item
        || st.cards[target as usize].state == CardState::Item
        || item_def.tier != target_def.tier
        || item_def.color != target_def.color
    {
        return;
    }
    let original = st.cards[target as usize];
    match Spot::of(&st.heroes[h as usize], target) {
        Some(spot) => spot.put(&mut st.heroes[h as usize], item_card),
        None if original.state != CardState::Deck => return,
        None => {}
    }
    st.cards[item_card as usize].set_state(original.state);
    st.cards[item_card as usize].facedown = original.facedown;
    st.cards[item_card as usize].played_this_round = original.played_this_round;
    let swapped = &mut st.cards[target as usize];
    swapped.set_state(CardState::Item);
    swapped.facedown = false;
    swapped.played_this_round = false;
    // `hero.items[stat] = hero.items.get(stat, 0) + delta`: the entry stays, even at zero.
    let hero = &mut st.heroes[h as usize];
    for (stat, delta) in [(item_stat, -1), (target_stat, 1)] {
        match hero.items.iter_mut().find(|(s, _)| *s == stat) {
            Some((_, n)) => *n += delta,
            None => hero.items.push((stat, delta)),
        }
    }
    let actor = st.hero_entity(h);
    st.emit(|| {
        GameEvent::new(EventType::ItemGained)
            .actor(actor)
            .meta("stat_type", target_stat.name())
            .meta("amount", 1)
            .meta("source_card_id", V::Card(target))
    });
}

/// `ConvertCardToItemStep` (`steps/cards.py`): the card from the deck of `hero` stored in
/// `card_key` becomes a permanent item (`hero.items[stat] += 1`, the card in `ITEM`) and the
/// `ITEM_GAINED` event. With no card in the key, a card of another hero or with no item attribute, nothing happens.
pub fn convert_card_to_item(card_key: Key, hero: u8, st: &mut State, game: &Game) -> StepResult {
    let Some(Val::Card(card)) = st.ctx.some(card_key).cloned() else {
        return StepResult::done();
    };
    if !game.heroes[hero as usize].deck.contains(&card) {
        return StepResult::done();
    }
    let Some(stat) = game.cards[card as usize].item else {
        return StepResult::done();
    };
    let items = &mut st.heroes[hero as usize].items;
    match items.iter_mut().find(|(s, _)| *s == stat) {
        Some(slot) => slot.1 += 1,
        None => items.push((stat, 1)),
    }
    st.cards[card as usize].set_state(CardState::Item);
    let actor = st.hero_entity(hero);
    st.emit(|| {
        GameEvent::new(EventType::ItemGained)
            .actor(actor)
            .meta("stat_type", stat.name())
            .meta("amount", 1)
            .meta("source_card_id", V::Card(card))
    });
    StepResult::done()
}

/// `ApplyAfterAttackCardTextStep` (`steps/utility.py`): looks for the first red card of
/// `hero` face up in play and, if there is none, in the discard (the search is on the spot, to find the
/// card that a defense effect discarded during the attack); redoes its steps and returns the
/// ones that come after the first attack. If that attack has a target key, the context's defender
/// goes into it.
pub fn apply_after_attack_card_text(hero: u8, game: &Game, st: &mut State) -> StepResult {
    let h = &st.heroes[hero as usize];
    let red = |c: &CardId| {
        !st.cards[*c as usize].facedown && game.cards[*c as usize].color == Some(Color::Red)
    };
    let found = h
        .played
        .iter()
        .flatten()
        .find(|c| red(c))
        .or_else(|| h.discard.iter().find(|c| red(c)))
        .copied();
    let Some(card) = found else {
        return StepResult::done();
    };
    if game.effect(card).is_none() {
        return StepResult::done();
    }
    let rebuilt = effects::get_steps(game, st, hero, card);
    for step in rebuilt.iter().map(|f| &f.step) {
        let Step::AttackSequence(a) = step else {
            continue;
        };
        let keys = [a.target_id_key, a.target_output_key];
        if keys.iter().all(Option::is_none) {
            continue;
        }
        if let Some(defender) = st.ctx.entity(Key::DefenderId) {
            for key in keys.into_iter().flatten() {
                st.ctx.set(key, Val::Entity(defender));
            }
        }
        break;
    }
    let after = rebuilt
        .into_iter()
        .skip_while(|f| !matches!(f.step, Step::AttackSequence(_)))
        .skip(1)
        .collect::<Vec<_>>();
    StepResult::then(after)
}

/// `ResolvePreActionDiscardStep` (`steps/cards.py`): with an active PRE_ACTION_DISCARD that reaches
/// the hero about to do a primary action (Trinkets' Disruptor family), one effect at a
/// time, rereading the state between one and the next:
/// - with a card in hand: the effect is spent (leaves the state, which turns its card face down) and the hero
///   discards;
/// - with no card and with `discard_or_defeat`: the hero is defeated (the effect stays; only a discard spends);
/// - otherwise ("if able"): nothing happens and the effect stays.
///
/// If the hero left the board in the middle (defeated by a Disruptor), the rest of the action aborts,
/// except on the defender (`abort_on_defeat` false: aborting would cancel the attacker's turn).
#[derive(Clone, Debug)]
pub struct PreActionDiscard {
    pub hero: HeroRef,
    pub abort_on_defeat: bool,
    /// `processed_effect_ids`: the effects that already acted in this step. Only allocated on the first (an inline
    /// `Vec` would fatten the `Step` from 32 to 40 bytes; a `Box` per step would cost an
    /// allocation in every primary action).
    pub processed: Option<Box<Vec<u16>>>,
}

impl PreActionDiscard {
    pub fn new(hero: HeroRef, abort_on_defeat: bool) -> PreActionDiscard {
        PreActionDiscard {
            hero,
            abort_on_defeat,
            processed: None,
        }
    }

    pub fn resolve(&mut self, game: &Game, st: &mut State) -> StepResult {
        let Some(h) = self.hero.resolve(st) else {
            return StepResult::done();
        };
        if !st.has_board_presence(game, h) {
            return StepResult::abort_if(self.abort_on_defeat);
        }
        let unit = st.hero_entity(h);
        // `resolve_board_actor`: the multi-piece hero enters the range through the acting piece.
        let board_actor = st.board_actor(unit);
        let hand_empty = st.heroes[h as usize].hand.is_empty();
        for i in 0..st.active_effects.len() {
            let e = &st.active_effects[i];
            if e.effect_type != active::EffectType::PreActionDiscard
                || self.processed.as_ref().is_some_and(|p| p.contains(&e.id))
                || !active::is_effect_active(e, st)
                || !active::is_unit_in_effect_scope(game, st, e, board_actor)
                || active::unit_ignores_effect_due_to_immunity(game, st, e, board_actor)
            {
                continue;
            }
            let (id, source, defeat) = (e.id, e.source, e.discard_or_defeat);
            self.processed.get_or_insert_with(Default::default).push(id);
            if !hand_empty {
                // `EffectManager.expire_effect_by_id`: the card only stays face up while an effect exists.
                st.active_effects.retain(|x| x.id != id);
                crate::engine::active::sync_topology(st);
                st.ctx.set(Key::PreActionDiscardVictim, Val::Entity(unit));
                return StepResult {
                    unfinished: true,
                    new_steps: vec![
                        Step::ForceDiscard {
                            victim_key: Key::PreActionDiscardVictim,
                            immunity_source: None,
                        }
                        .into(),
                    ],
                    ..Default::default()
                };
            }
            if defeat {
                // The defeat is of whoever created the Disruptor, not of whoever acts (the victim itself).
                return StepResult {
                    unfinished: true,
                    new_steps: vec![Step::defeat(unit, Some(source)).into()],
                    ..Default::default()
                };
            }
        }
        StepResult::done()
    }
}
