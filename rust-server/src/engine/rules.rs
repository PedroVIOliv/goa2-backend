//! Loose rules that steps and menus consult.
//!
//! Reference: `goa2/engine/stats.py` (computed values), `goa2/engine/validation_actions.py`
//! (can it do the action?), `goa2/engine/rules.py` (fast travel safe zones),
//! `goa2/domain/models/card.py` (card values).

use crate::data::{Action, CardState, Color, Stat, Tier};
use crate::domain::board::TileId;
use crate::domain::state::{CardId, CardInst, EntityId, EntityKind, Game, MarkerType, State};
use crate::effects;
use crate::engine::active::{self, DisplacementType, EffectType};
use crate::engine::context::{Key, Val};

const MARKER_TYPES: [MarkerType; 3] = [MarkerType::Venom, MarkerType::Poison, MarkerType::Bounty];

/// `Card.current_*`: face down, the card shows nothing.
pub fn current_primary(game: &Game, st: &State, c: CardId) -> Option<Action> {
    if st.cards[c as usize].facedown {
        None
    } else {
        game.cards[c as usize].primary_action
    }
}

pub fn current_primary_value(game: &Game, st: &State, c: CardId) -> Option<i8> {
    if st.cards[c as usize].facedown {
        None
    } else {
        game.cards[c as usize].primary_action_value
    }
}

/// `Card.current_secondary_actions`: face down, the card only holds (HOLD).
pub fn current_secondary<'a>(game: &'a Game, st: &State, c: CardId) -> &'a [(Action, i8)] {
    const HOLD: &[(Action, i8)] = &[(Action::Hold, 0)];
    let def = &game.cards[c as usize];
    if !st.cards[c as usize].facedown {
        return &def.secondary_actions;
    }
    if def
        .secondary_actions
        .iter()
        .any(|(a, _)| *a == Action::Hold)
    {
        HOLD
    } else {
        &[]
    }
}

/// `Card.effective_initiative`: the `initiative_override` of an UNRESOLVED card (Hurry Up!),
/// otherwise the printed one (`CardInst::PRINTED` marks the overwritten printed value of rules
/// version 2 and below, which this reads too).
pub fn effective_initiative(game: &Game, st: &State, c: CardId) -> i32 {
    match st.cards[c as usize].initiative_override {
        0 => game.cards[c as usize].initiative as i32,
        o => (o & !CardInst::PRINTED) as i32,
    }
}

pub fn current_initiative(game: &Game, st: &State, c: CardId) -> i32 {
    if st.cards[c as usize].facedown {
        0
    } else {
        effective_initiative(game, st, c)
    }
}

pub fn is_basic(game: &Game, c: CardId) -> bool {
    game.cards[c as usize].tier == Tier::Untiered
}

/// `Card.get_base_stat_value`.
pub fn base_stat(game: &Game, st: &State, c: CardId, stat: Stat) -> i32 {
    let def = &game.cards[c as usize];
    let action = match stat {
        Stat::Initiative => return current_initiative(game, st, c),
        Stat::Range => return def.range_value.unwrap_or(0) as i32,
        Stat::Radius => return def.radius_value.unwrap_or(0) as i32,
        Stat::Movement => Action::Movement,
        Stat::Attack => Action::Attack,
        Stat::Defense => Action::Defense,
    };
    let primary = current_primary(game, st, c);
    if primary == Some(action) || (stat == Stat::Defense && primary == Some(Action::DefenseSkill)) {
        return current_primary_value(game, st, c).unwrap_or(0) as i32;
    }
    current_secondary(game, st, c)
        .iter()
        .find(|(a, _)| *a == action)
        .map_or(0, |(_, v)| *v as i32)
}

/// `get_active_aura_effects`: the ultimate (level 8+) and the resolved face-up cards.
pub fn active_aura_cards<'a>(
    game: &'a Game,
    st: &'a State,
    h: u8,
) -> impl Iterator<Item = CardId> + 'a {
    let hero = &st.heroes[h as usize];
    let ultimate = game.heroes[h as usize]
        .ultimate
        .filter(|&u| hero.level >= 8 && !st.cards[u as usize].facedown);
    let resolved = hero.played.iter().flatten().copied().filter(|&c| {
        let ci = st.cards[c as usize];
        ci.state == CardState::Resolved && !ci.facedown
    });
    ultimate.into_iter().chain(resolved)
}

/// `_has_ultimate` (`ursafar_effects.py`): is Unbound Fury in play? It is the hero's ultimate
/// (the card, not "any ultimate": NebKher's Mind Grip plays an Ursafar card with it from
/// `hero`) and he reached level 8.
pub fn has_unbound_fury(game: &Game, st: &State, hero: u8) -> bool {
    st.heroes[hero as usize].level >= 8
        && game.heroes[hero as usize]
            .ultimate
            .is_some_and(|u| game.cards[u as usize].id == "unbound_fury")
}

/// `Card.is_active`: the card has an active effect (the `EffectManager` turns the mark on at creation and
/// turns it off when its last effect leaves), or `enraged_active_override` (Ursafar's ultimate,
/// turned on in all the hero's cards when it opens at level 8, never turned off: that is why it is the
/// `has_unbound_fury` computation on the card's owner) and the card is resolved.
pub fn card_is_active(game: &Game, st: &State, c: CardId) -> bool {
    st.active_effects.iter().any(|e| e.source_card == Some(c))
        || (st.cards[c as usize].state == CardState::Resolved
            && game
                .card_owner(c)
                .is_some_and(|h| has_unbound_fury(game, st, h)))
}

/// `get_computed_stat`: base + items + active effects + auras + markers.
#[inline]
pub fn computed_stat(game: &Game, st: &State, unit: EntityId, stat: Stat, base: i32) -> i32 {
    computed_stat_card(game, st, unit, stat, base, None)
}

/// `get_computed_stat(..., performing_card=card)`: the value of a card the caller already knows
/// which it is (`compute_card_stats`, the chosen defense). Without it (`None`), the action's card is that of
/// `State::performing_card`. Only the auras and BASIC_ACTION_STAT_BONUS read the card.
pub fn computed_stat_card(
    game: &Game,
    st: &State,
    unit: EntityId,
    stat: Stat,
    base: i32,
    card: Option<CardId>,
) -> i32 {
    match st.entities[unit as usize].kind {
        EntityKind::Hero(h) if !st.multi_piece || game.heroes[h as usize].pieces.is_empty() => {
            stat_total(game, st, unit, Some(h), &[unit], stat, base, card)
        }
        EntityKind::Minion { .. } => stat_total(game, st, unit, None, &[unit], stat, base, card),
        EntityKind::Token(_) | EntityKind::Turret => base,
        EntityKind::Hero(_) | EntityKind::HeroPiece { .. } => {
            computed_stat_multi(game, st, unit, stat, base, card)
        }
    }
}

/// `get_computed_stat` of the multi-piece hero and its pieces. Initiative comes from the turn's
/// card, so a piece's is the owner's; the rest is the acting piece's, when one is bound. Without a
/// bound piece, area effects count if some piece is in scope (initiative is a
/// sum of the owner's: each effect enters once).
#[cold]
#[inline(never)]
fn computed_stat_multi(
    game: &Game,
    st: &State,
    unit: EntityId,
    stat: Stat,
    base: i32,
    card: Option<CardId>,
) -> i32 {
    let (h, owner) = match st.entities[unit as usize].kind {
        EntityKind::HeroPiece { hero } => (hero, st.hero_entity(hero)),
        EntityKind::Hero(h) => (h, unit),
        _ => return base,
    };
    if unit != owner {
        if stat == Stat::Initiative {
            return computed_stat_card(game, st, owner, stat, base, card);
        }
        return stat_total(game, st, unit, Some(h), &[unit], stat, base, card);
    }
    if stat != Stat::Initiative {
        let board = st.board_actor(unit);
        if board != unit {
            return computed_stat_card(game, st, board, stat, base, card);
        }
    }
    let pieces = st.piece_ids(game, h);
    if pieces.is_empty() {
        stat_total(game, st, unit, Some(h), &[unit], stat, base, card)
    } else {
        stat_total(game, st, unit, Some(h), &pieces, stat, base, card)
    }
}

/// The body of `get_computed_stat`. `scope` are the units that the area effects' scope
/// queries (a single one, except the multi-piece hero with no bound piece); `card`, the `performing_card`.
#[inline]
#[allow(clippy::too_many_arguments)] // single point of the hot path; a struct would cost the copy
fn stat_total(
    game: &Game,
    st: &State,
    unit: EntityId,
    hero: Option<u8>,
    scope: &[EntityId],
    stat: Stat,
    base: i32,
    card: Option<CardId>,
) -> i32 {
    let mut total = base;
    // 1. Items (DOUBLE_ITEMS doubles).
    if let Some(h) = hero {
        let mut item_bonus = st.heroes[h as usize]
            .items
            .iter()
            .filter(|(s, _)| *s == stat)
            .map(|(_, v)| *v as i32)
            .sum::<i32>();
        if item_bonus > 0
            && st.active_effects.iter().any(|e| {
                e.effect_type == EffectType::DoubleItems
                    && e.source == st.owner_entity(unit)
                    && active::is_effect_active(e, st)
            })
        {
            item_bonus *= 2;
        }
        total += item_bonus;
    }
    // 2. AREA_STAT_MODIFIER.
    let mut conditional: Vec<(i32, i32)> = Vec::new();
    for e in &st.active_effects {
        if e.effect_type != EffectType::AreaStatModifier
            || e.stat_type != Some(stat)
            || !active::is_effect_active(e, st)
        {
            continue;
        }
        if !scope.iter().any(|&u| {
            !active::unit_ignores_effect_due_to_immunity(game, st, e, u)
                && active::is_unit_in_effect_scope(game, st, e, u)
        }) {
            continue;
        }
        match e.apply_stat_value_only_if_result_at_least {
            None => total += e.stat_value,
            Some(min) => conditional.push((e.stat_value, i32::from(min))),
        }
    }
    if let Some(h) = hero {
        // 2b. Uniform bonus on basic actions (Cordelia's Broom family, or an override).
        if active::has_type(st, EffectType::BasicActionStatBonus) {
            total += basic_action_bonus(game, st, h, scope, stat, card);
        }
        // 3. Card auras (only 3 cards in the game have them: without them in play, it does not even walk).
        if game.has_stat_auras {
            for c in active_aura_cards(game, st, h) {
                total += effects::stat_auras(game, st, unit, h, c, stat, card);
            }
        }
        // 4. Markers on the hero (on any piece of his).
        for (i, m) in st.markers.iter().enumerate() {
            if let Some(m) = m
                && MARKER_TYPES[i].affects(stat)
                && st.hero_of(m.target) == Some(h)
            {
                total += m.value as i32;
            }
        }
    }
    for (value, min) in conditional {
        if total + value >= min {
            total += value;
        }
    }
    total
}

/// `get_computed_stat`, item 2b: the BASIC_ACTION_STAT_BONUS effects add the `stat_value` to a
/// basic action (card with no level) of movement, initiative, attack or defense, for whoever is in
/// scope (without the immunity computation). `card` is the `performing_card` and, without it, the action's card.
#[cold]
#[inline(never)]
fn basic_action_bonus(
    game: &Game,
    st: &State,
    hero: u8,
    scope: &[EntityId],
    stat: Stat,
    card: Option<CardId>,
) -> i32 {
    let Some(card) = card.or_else(|| st.performing_card(hero)) else {
        return 0;
    };
    if !is_basic(game, card)
        || !matches!(
            stat,
            Stat::Movement | Stat::Initiative | Stat::Attack | Stat::Defense
        )
    {
        return 0;
    }
    st.active_effects
        .iter()
        .filter(|e| {
            e.effect_type == EffectType::BasicActionStatBonus && active::is_effect_active(e, st)
        })
        .filter(|e| {
            scope
                .iter()
                .any(|&u| active::is_unit_in_effect_scope(game, st, e, u))
        })
        .map(|e| e.stat_value)
        .sum()
}

/// `ValidationService.can_perform_action` (`validation_actions.py`). `card` is
/// `context["card"]`, where the color of the exceptions comes from ("except on gold cards").
pub fn can_perform_action(
    game: &Game,
    st: &State,
    actor: EntityId,
    action: Action,
    card: Option<CardId>,
) -> bool {
    // The action that replaces another is also forbidden by what forbids the other.
    let required: &[Action] = match action {
        Action::FastTravel => &[Action::Movement, Action::FastTravel],
        Action::Clear => &[Action::Attack, Action::Clear],
        _ => std::slice::from_ref(&action),
    };
    can_perform_all(game, st, actor, required, card)
}

/// `can_perform_action` with the actions that must be allowed already listed.
fn can_perform_all(
    game: &Game,
    st: &State,
    actor: EntityId,
    required: &[Action],
    card: Option<CardId>,
) -> bool {
    let color = card.and_then(|c| {
        if st.cards[c as usize].facedown {
            None
        } else {
            game.cards[c as usize].color
        }
    });
    let matches_exception =
        |colors: &active::EnumSet<Color>| color.is_some_and(|c| colors.contains(&c));
    // Off the board (and with no pieces), nothing forbids; the multi-piece hero with no bound piece counts
    // for any of them.
    let Some(loc) = st.position(actor) else {
        return unbound_pieces_can_perform(game, st, actor, required, &matches_exception, card);
    };
    !action_blocked_at(game, st, actor, loc, required, &matches_exception, card)
}

/// `blocking_result(check_id, check_hex)` of `can_perform_action`: some active effect, or active card
/// of some hero, forbids the action to `check` standing at `loc`.
#[inline]
fn action_blocked_at<F: Fn(&active::EnumSet<Color>) -> bool + ?Sized>(
    game: &Game,
    st: &State,
    check: EntityId,
    loc: TileId,
    required: &[Action],
    matches_exception: &F,
    card: Option<CardId>,
) -> bool {
    for &req in required {
        for e in &st.active_effects {
            if !active::is_effect_active(e, st)
                || !e.restrictions.contains(&req)
                || matches_exception(&e.except_card_colors)
            {
                continue;
            }
            if !active::is_in_scope(game, st, e, check, loc)
                || active::unit_ignores_effect_due_to_immunity(game, st, e, check)
            {
                continue;
            }
            if active::actor_blocked_by_effect(game, st, e, Some(check)) {
                return true;
            }
        }
    }
    // `card_effect_blocker`: an active card of some hero that forbids the action. Only Cordelia's
    // ultimate does: without it in play, it does not even walk the cards.
    if game.has_action_preventer {
        for h in 0..st.heroes.len() as u8 {
            for c in active_aura_cards(game, st, h) {
                if required
                    .iter()
                    .any(|&req| effects::prevents_action(game, st, (h, c), check, req, card))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// The multi-piece hero with no bound piece: each piece is an independent actor. It can do the
/// action if some piece on the board can; it only cannot if all are barred. Whoever is not
/// that hero, off the board, is never barred.
#[cold]
#[inline(never)]
fn unbound_pieces_can_perform(
    game: &Game,
    st: &State,
    actor: EntityId,
    required: &[Action],
    matches_exception: &dyn Fn(&active::EnumSet<Color>) -> bool,
    card: Option<CardId>,
) -> bool {
    let Some(EntityKind::Hero(h)) = st.kind_of(actor) else {
        return true;
    };
    if !st.multi_piece {
        return true;
    }
    let mut blocked_any = false;
    for p in st.piece_ids(game, h) {
        let Some(at) = st.pos[p as usize] else {
            continue;
        };
        if !action_blocked_at(game, st, p, at, required, matches_exception, card) {
            return true;
        }
        blocked_any = true;
    }
    !blocked_any
}

/// `get_safe_zones_for_fast_travel`: the starting zone and the neighbors without enemies (tokens are not
/// enemies); none if the starting one has an enemy.
pub fn safe_zones_for_fast_travel(
    game: &Game,
    st: &State,
    team: crate::domain::board::Team,
    zone: u8,
) -> Vec<u8> {
    // One pass over the units marks the zones with an enemy (a set of 256 bits, one per
    // `ZoneId`), instead of one pass per zone asked about.
    let mut enemy_zones = [0u64; 4];
    for (p, e) in st.pos.iter().zip(st.entities.iter()) {
        let enemy = match e.kind {
            EntityKind::Hero(o) | EntityKind::HeroPiece { hero: o } => {
                game.heroes[o as usize].team != team
            }
            EntityKind::Minion { team: mt, .. } => mt != team,
            EntityKind::Token(_) | EntityKind::Turret => false,
        };
        if let Some(z) = p.filter(|_| enemy).and_then(|p| game.board.tile(p).zone) {
            enemy_zones[(z >> 6) as usize] |= 1 << (z & 63);
        }
    }
    let has_enemy = |z: u8| enemy_zones[(z >> 6) as usize] >> (z & 63) & 1 == 1;
    if has_enemy(zone) {
        return Vec::new();
    }
    std::iter::once(zone)
        .chain(game.board.zones[zone as usize].neighbors.iter().copied())
        .filter(|z| !has_enemy(*z))
        .collect()
}

/// `_fast_travel_has_safe_zone` (`steps/cards.py`).
pub fn fast_travel_has_safe_zone(game: &Game, st: &State, h: u8) -> bool {
    if st.multi_piece && !game.heroes[h as usize].pieces.is_empty() {
        return pieces_have_safe_zone(game, st, h);
    }
    let Some(t) = st.hero_pos(h) else {
        return false;
    };
    let Some(zone) = game.board.tile(t).zone else {
        return false;
    };
    // The starting zone is always one of the safe ones, when it has no enemy; without it, none is.
    let team = game.heroes[h as usize].team;
    !st.pos.iter().zip(st.entities.iter()).any(|(p, e)| {
        let enemy = match e.kind {
            EntityKind::Hero(o) | EntityKind::HeroPiece { hero: o } => {
                game.heroes[o as usize].team != team
            }
            EntityKind::Minion { team: mt, .. } => mt != team,
            EntityKind::Token(_) | EntityKind::Turret => false,
        };
        enemy && p.is_some_and(|p| game.board.tile(p).zone == Some(zone))
    })
}

/// `_fast_travel_has_safe_zone` of the multi-piece hero: some piece on the board is in a zone
/// with some safe zone (`get_positions` gathers the zones of all the pieces).
#[cold]
#[inline(never)]
fn pieces_have_safe_zone(game: &Game, st: &State, h: u8) -> bool {
    let team = game.heroes[h as usize].team;
    st.piece_ids(game, h)
        .into_iter()
        .filter_map(|p| st.pos[p as usize])
        .filter_map(|t| game.board.tile(t).zone)
        .any(|zone| !safe_zones_for_fast_travel(game, st, team, zone).is_empty())
}

/// `ValidationService.can_fast_travel`. The ported callers do not stamp `source_card_id`,
/// so the card is the one from the context (`current_card_id`).
///
/// A fast travel in place of a movement needs both allowed. One granted by a card's text
/// (`is_movement_action` false) is not a movement action: only what names fast travel stops it.
pub fn can_fast_travel(game: &Game, st: &State, unit: EntityId, is_movement_action: bool) -> bool {
    let card = match st.ctx.some(Key::CurrentCardId) {
        Some(Val::Card(c)) => Some(*c),
        _ => None,
    };
    if is_movement_action || !game.rules_since(crate::domain::rules_version::CARD_TEXT_FAST_TRAVEL)
    {
        return can_perform_action(game, st, unit, Action::FastTravel, card);
    }
    can_perform_all(game, st, unit, &[Action::FastTravel], card)
}

/// `ValidationService.can_move` (`validation_movement.py`): prohibition of the movement action and
/// cap of MOVEMENT_ZONE.
pub fn can_move(
    game: &Game,
    st: &State,
    unit: EntityId,
    distance: i32,
    is_movement_action: bool,
) -> bool {
    // The execution context has no "card".
    can_move_with_card(game, st, unit, distance, is_movement_action, None)
}

/// `can_move(..., context={"card": card})`: the same computation, with the card that gives the color of the
/// "cannot do movement" exceptions.
pub fn can_move_with_card(
    game: &Game,
    st: &State,
    unit: EntityId,
    distance: i32,
    is_movement_action: bool,
    card: Option<CardId>,
) -> bool {
    if is_movement_action && !can_perform_action(game, st, unit, Action::Movement, card) {
        return false;
    }
    let Some(loc) = st.pos[unit as usize] else {
        return false;
    };
    let mut max_allowed = i32::MAX;
    for e in &st.active_effects {
        if e.effect_type != EffectType::MovementZone || !active::is_effect_active(e, st) {
            continue;
        }
        if !active::is_in_scope(game, st, e, unit, loc)
            || active::unit_ignores_effect_due_to_immunity(game, st, e, unit)
        {
            continue;
        }
        if e.limit_actions_only && !is_movement_action {
            continue;
        }
        if let Some(m) = e.max_value.map(i32::from).filter(|m| *m < max_allowed) {
            max_allowed = m;
        }
    }
    distance <= max_allowed
}

/// `can_be_moved`/`can_be_pushed`/`can_be_swapped` and the end of `can_be_placed`
/// (`validation_displacement.py`, `_check_displacement_prevention`): PLACEMENT_PREVENTION
/// stops `actor` from displacing `unit`. The destination tile of `can_be_placed` (exists and is
/// empty) is left to the caller.
pub fn can_be_displaced(
    game: &Game,
    st: &State,
    unit: EntityId,
    actor: EntityId,
    kind: DisplacementType,
) -> bool {
    let Some(loc) = st.pos[unit as usize] else {
        return true;
    };
    !st.active_effects.iter().any(|e| {
        e.effect_type == EffectType::PlacementPrevention
            && active::is_effect_active(e, st)
            && active::is_in_scope(game, st, e, unit, loc)
            && !active::unit_ignores_effect_due_to_immunity(game, st, e, unit)
            && e.displacement_blocks.contains(&kind)
            && active::actor_blocked_by_effect(game, st, e, Some(actor))
    })
}

/// `is_terrain_hex`: board terrain, or the tile of a petrified unit (PETRIFY). In
/// Python only `TerrainFilter`, `AdjacentToTerrainFilter`, `ClearLineOfSightFilter` and the
/// landing tile of group movement read it this way; whoever ports one of them reads the terrain through here.
pub fn is_terrain_hex(game: &Game, st: &State, t: crate::domain::board::TileId) -> bool {
    if game.board.tile(t).terrain {
        return true;
    }
    let Some(occupant) = st.occupant[t as usize] else {
        return false;
    };
    st.active_effects.iter().any(|e| {
        e.effect_type == EffectType::Petrify
            && active::is_effect_active(e, st)
            && !active::unit_ignores_effect_due_to_immunity(game, st, e, occupant)
            && active::is_in_scope(game, st, e, occupant, t)
    })
}

/// `is_obstacle_for_actor`: terrain or occupied tile; an empty tile only becomes an obstacle through
/// STATIC_BARRIER (Wasp) or EMPTY_HEX_OBSTACLE (Takahide). With no `actor`, whoever acts counts.
pub fn is_obstacle_for_actor(
    game: &Game,
    st: &State,
    t: crate::domain::board::TileId,
    actor: Option<EntityId>,
) -> bool {
    if game.board.tile(t).terrain || st.occupant[t as usize].is_some() {
        return true;
    }
    // Only these two effects make an empty tile an obstacle; without them the answer is no.
    if !st.active_effects.iter().any(|e| {
        matches!(
            e.effect_type,
            EffectType::StaticBarrier | EffectType::EmptyHexObstacle
        )
    }) {
        return false;
    }
    let Some(actor) = actor.or(st.current_actor) else {
        return false;
    };
    // EMPTY_HEX_OBSTACLE applies against any enemy unit (hero and minion).
    if is_denied_empty_hex(game, st, t, actor) {
        return true;
    }
    // The barrier only applies against a hero who acts.
    if st.hero_of(actor).is_none() {
        return false;
    }
    static_barrier_blocks(game, st, t, actor)
}

/// `_is_denied_empty_hex`: the empty tile is within `range` of the current position of whoever created the
/// EMPTY_HEX_OBSTACLE (Takahide) and whoever acts is on the opposing team. The distance is the cube one.
fn is_denied_empty_hex(
    game: &Game,
    st: &State,
    t: crate::domain::board::TileId,
    actor: EntityId,
) -> bool {
    let Some(actor_team) = st.team_of(game, actor) else {
        return false;
    };
    st.active_effects
        .iter()
        .filter(|e| {
            e.effect_type == EffectType::EmptyHexObstacle && active::is_effect_active(e, st)
        })
        .any(|e| {
            match st.team_of(game, e.source) {
                Some(source_team) if source_team != actor_team => {}
                _ => return false,
            }
            if active::unit_ignores_effect_due_to_immunity(game, st, e, actor) {
                return false;
            }
            let Some(origin) = st.tile_of(e.scope.origin.unwrap_or(e.source)) else {
                return false;
            };
            crate::engine::topology::distance(
                game,
                st,
                game.board.tile(origin).hex,
                game.board.tile(t).hex,
                &[],
            ) <= e.scope.range
        })
}

/// The STATIC_BARRIER part of `is_obstacle_for_actor`: an enemy hero outside the radius sees the
/// tiles inside as obstacles; an enemy hero inside the radius sees those outside.
fn static_barrier_blocks(
    game: &Game,
    st: &State,
    t: crate::domain::board::TileId,
    actor: EntityId,
) -> bool {
    st.active_effects
        .iter()
        .filter(|e| e.effect_type == EffectType::StaticBarrier && active::is_effect_active(e, st))
        .any(|e| {
            let (Some(actor_team), Some(source_team)) =
                (st.team_of(game, actor), st.team_of(game, e.source))
            else {
                return false;
            };
            if actor_team == source_team
                || active::unit_ignores_effect_due_to_immunity(game, st, e, actor)
            {
                return false;
            }
            let origin = e.barrier_origin.unwrap_or(e.source);
            // `get_position`: the multi-piece hero has no tile of its own, the acting piece answers.
            let (Some(origin_t), Some(actor_t)) = (st.position(origin), st.position(actor)) else {
                return false;
            };
            // The topology distance: infinite between separate realities (outside the radius).
            let dist = |a: crate::domain::board::TileId, b: crate::domain::board::TileId| {
                crate::engine::topology::distance(
                    game,
                    st,
                    game.board.tile(a).hex,
                    game.board.tile(b).hex,
                    &[],
                )
            };
            let inside = |d: i32| d <= i32::from(e.barrier_radius);
            inside(dist(origin_t, actor_t)) != inside(dist(origin_t, t))
        })
}

/// `is_passable_token`: a mine lets you through (without landing).
pub fn is_passable_token(st: &State, t: crate::domain::board::TileId) -> bool {
    matches!(
        st.occupant[t as usize].map(|e| st.entities[e as usize].kind),
        Some(EntityKind::Token(
            crate::domain::state::TokenType::MineBlast | crate::domain::state::TokenType::MineDud,
        ))
    )
}

/// `is_passable_token(state, hex, moved_ids)` with the moved piece: the mine lets units through,
/// not a moved token (`TOKENS_CANNOT_CROSS_MINES`, Widget's Pyro). Before that version a moved
/// token crossed a mine like a unit.
pub fn is_passable_token_for(
    game: &Game,
    st: &State,
    t: crate::domain::board::TileId,
    moved: Option<EntityId>,
) -> bool {
    is_passable_token(st, t)
        && !(game.rules_since(crate::domain::rules_version::TOKENS_CANNOT_CROSS_MINES)
            && moved.is_some_and(|m| matches!(st.entities[m as usize].kind, EntityKind::Token(_))))
}

/// `find_reachable_hexes` (BFS; obstacle tiles crossable only by a mine).
pub fn find_reachable(
    game: &Game,
    st: &State,
    start: crate::domain::board::TileId,
    max_steps: i32,
    pass_through: bool,
    moved: Option<EntityId>,
) -> Vec<crate::domain::board::TileId> {
    let actor = st.current_actor;
    // With topology, `get_traversable_neighbors`: connected to the current tile and to the starting one, for
    // whoever moves (`topology_unit_ids`, or whoever acts).
    let topo = active::topology_active(st);
    let ids = moved.or(actor);
    let ids = ids.as_slice();
    let start_hex = game.board.tile(start).hex;
    if max_steps <= 0 {
        return vec![start];
    }
    let n = game.board.tiles.len();
    // The disk of radius `max_steps` (at most the map) sizes the list and the queue at once: they
    // used to grow little by little, one reallocation at a time. The visited ones are bits on the stack (maps have
    // up to 806 tiles); only a map of more than 1024 tiles uses the heap.
    let ring = (max_steps as usize).min(n);
    let cap = (3 * ring * (ring + 1) + 1).min(n);
    let mut reachable = Vec::with_capacity(cap);
    reachable.push(start);
    let mut stack_words = [0u64; 16];
    let mut heap_words;
    let visited: &mut [u64] = if n <= 1024 {
        &mut stack_words
    } else {
        heap_words = vec![0u64; n.div_ceil(64)];
        &mut heap_words
    };
    visited[start as usize >> 6] |= 1 << (start as usize & 63);
    let mut queue: Vec<(crate::domain::board::TileId, i32)> = Vec::with_capacity(cap);
    queue.push((start, 0));
    let mut head = 0;
    while let Some(&(cur, dist)) = queue.get(head) {
        head += 1;
        if dist >= max_steps {
            continue;
        }
        for nb in crate::engine::topology::neighbor_slots_for(game, st, cur, ids)
            .iter()
            .flatten()
            .copied()
        {
            let (word, bit) = (nb as usize >> 6, 1u64 << (nb as usize & 63));
            if visited[word] & bit != 0 {
                continue;
            }
            if topo
                && !crate::engine::topology::are_connected(
                    game,
                    st,
                    start_hex,
                    game.board.tile(nb).hex,
                    ids,
                )
            {
                continue;
            }
            let obstacle = !pass_through && is_obstacle_for_actor(game, st, nb, actor);
            if obstacle {
                // `get_traversable_neighbors` already discards an obstacle that is not a mine.
                visited[word] |= bit;
                if is_passable_token_for(game, st, nb, moved) {
                    queue.push((nb, dist + 1));
                }
                continue;
            }
            reachable.push(nb);
            visited[word] |= bit;
            queue.push((nb, dist + 1));
        }
    }
    reachable
}

/// Is there an enemy mine of `team` on the board (`has_enemy_mines` of `MoveUnitStep`)? A mine without an
/// owner counts as nobody's (Python requires `owner_id`).
pub fn enemy_mine_on_board(game: &Game, st: &State, team: crate::domain::board::Team) -> bool {
    use crate::domain::state::TokenType;
    [TokenType::MineBlast, TokenType::MineDud]
        .into_iter()
        .flat_map(|t| st.token_pool[t as usize].iter().copied())
        .any(|m| st.pos[m as usize].is_some() && mine_is_enemy(game, st, m, team, false))
}

/// Is the mine an enemy of `team`? Without an owner, `none_is_enemy` (`find_reachable_with_mines` counts the
/// mine without an owner as an enemy; the other queries ignore it).
pub fn mine_is_enemy(
    game: &Game,
    st: &State,
    mine: EntityId,
    team: crate::domain::board::Team,
    none_is_enemy: bool,
) -> bool {
    match st.entities[mine as usize].owner {
        Some(h) => game.heroes[h as usize].team != team,
        None => none_is_enemy,
    }
}

/// `MinePathOption`: a path to the tile and the enemy mines it triggers. `mines` in the order
/// in which Python's `for` walks the `set` (hash of the text id, `PYTHONHASHSEED=0`).
#[derive(Clone, Debug)]
pub struct MinePath {
    pub mines: Vec<EntityId>,
    pub path: Vec<crate::domain::board::TileId>,
}

/// `find_reachable_with_mines` (`rules.py`), only what reaches `dest`: a breadth-first search over
/// (tile, mines already crossed), which keeps one path per set of mines, in the order the
/// search finds them. `moving_team`: the team of whoever moves (its own mine does not trigger).
#[inline(never)]
pub fn mine_paths(
    game: &Game,
    st: &State,
    start: crate::domain::board::TileId,
    dest: crate::domain::board::TileId,
    max_steps: i32,
    moving_team: crate::domain::board::Team,
    unit: EntityId,
) -> Vec<MinePath> {
    use crate::domain::state::TokenType;
    if max_steps <= 0 {
        return Vec::new();
    }
    let actor = st.current_actor;
    // Each mine on the board is a bit of the mine set.
    let placed: Vec<EntityId> = [TokenType::MineBlast, TokenType::MineDud]
        .into_iter()
        .flat_map(|t| st.token_pool[t as usize].iter().copied())
        .filter(|m| st.pos[*m as usize].is_some())
        .collect();
    struct Node {
        tile: crate::domain::board::TileId,
        dist: i32,
        mask: u32,
        parent: usize,
        /// The mine this step added to the set (first time).
        added: Option<EntityId>,
    }
    let mut nodes = vec![Node {
        tile: start,
        dist: 0,
        mask: 0,
        parent: usize::MAX,
        added: None,
    }];
    let mut visited: Vec<(crate::domain::board::TileId, u32)> = vec![(start, 0)];
    let mut queue = std::collections::VecDeque::from([0usize]);
    let mut found: Vec<(u32, usize)> = Vec::new();
    while let Some(i) = queue.pop_front() {
        let (tile, dist, mask) = (nodes[i].tile, nodes[i].dist, nodes[i].mask);
        if tile == dest
            && tile != start
            && !is_passable_token(st, tile)
            && !found.iter().any(|(m, _)| *m == mask)
        {
            found.push((mask, i));
        }
        if dist >= max_steps {
            continue;
        }
        for nb in crate::engine::topology::neighbor_slots_for(game, st, tile, &[unit])
            .iter()
            .flatten()
            .copied()
        {
            let passable = is_passable_token(st, nb);
            if is_obstacle_for_actor(game, st, nb, actor) && !passable {
                continue;
            }
            let (mut new_mask, mut added) = (mask, None);
            if passable && let Some(mine) = st.occupant[nb as usize] {
                let enemy = mine_is_enemy(game, st, mine, moving_team, true);
                if enemy && let Some(bit) = placed.iter().position(|m| *m == mine) {
                    if mask & (1 << bit) == 0 {
                        added = Some(mine);
                    }
                    new_mask |= 1 << bit;
                }
            }
            if visited.contains(&(nb, new_mask)) {
                continue;
            }
            visited.push((nb, new_mask));
            nodes.push(Node {
                tile: nb,
                dist: dist + 1,
                mask: new_mask,
                parent: i,
                added,
            });
            queue.push_back(nodes.len() - 1);
        }
    }
    found
        .into_iter()
        .map(|(_, leaf)| {
            let (mut path, mut inserted) = (Vec::new(), Vec::new());
            let mut at = leaf;
            while at != usize::MAX {
                path.push(nodes[at].tile);
                inserted.extend(nodes[at].added);
                at = nodes[at].parent;
            }
            path.reverse();
            inserted.reverse();
            let mut set = crate::py::PySet::new();
            for m in inserted {
                let id = game.entity_py_id(&st.entities[m as usize]);
                set.add(crate::py::str_hash(&id), m);
            }
            MinePath {
                mines: set.order(),
                path,
            }
        })
        .collect()
}

/// `validate_movement_path`: a path of up to `max_steps` steps to `end` exists. `moved` is the token
/// that moves (it crosses crossable tokens), `topo_unit` the unit of the topology query and `actor`
/// whose obstacles block the way (`None`: whoever acts).
#[allow(clippy::too_many_arguments)]
pub fn validate_movement_path(
    game: &Game,
    st: &State,
    start: crate::domain::board::TileId,
    end: crate::domain::board::TileId,
    max_steps: i32,
    pass_through: bool,
    moved: Option<EntityId>,
    topo_unit: Option<EntityId>,
    actor: Option<EntityId>,
) -> bool {
    let actor = actor.or(st.current_actor);
    // With topology, `get_traversable_neighbors`: connected to the current tile and to the starting one, for
    // whoever moves (`topology_unit_ids`, or whoever acts).
    let topo = active::topology_active(st);
    let ids = topo_unit.or(actor);
    let ids = ids.as_slice();
    let start_hex = game.board.tile(start).hex;
    if max_steps <= 0 || start == end || is_obstacle_for_actor(game, st, end, actor) {
        return false;
    }
    // As in `find_reachable`: the visited ones are bits on the stack (maps have up to 806 tiles; only one
    // of more than 1024 uses the heap) and the queue is a list read by an index, with the room for the
    // first rings at once. They were a `Vec<bool>` of the whole map (zeroed) and a `VecDeque` that grew
    // little by little, on every move of every unit.
    let n = game.board.tiles.len();
    let mut stack_words = [0u64; 16];
    let mut heap_words;
    let visited: &mut [u64] = if n <= 1024 {
        &mut stack_words
    } else {
        heap_words = vec![0u64; n.div_ceil(64)];
        &mut heap_words
    };
    visited[start as usize >> 6] |= 1 << (start as usize & 63);
    let ring = (max_steps as usize).min(n);
    let mut queue: Vec<(crate::domain::board::TileId, i32)> =
        Vec::with_capacity((3 * ring * (ring + 1) + 1).min(n).min(64));
    queue.push((start, 0));
    let mut head = 0;
    while let Some(&(cur, dist)) = queue.get(head) {
        head += 1;
        if cur == end {
            return true;
        }
        if dist >= max_steps {
            continue;
        }
        for nb in crate::engine::topology::neighbor_slots_for(game, st, cur, ids)
            .iter()
            .flatten()
            .copied()
        {
            let (word, bit) = (nb as usize >> 6, 1u64 << (nb as usize & 63));
            if visited[word] & bit != 0 {
                continue;
            }
            if topo
                && !crate::engine::topology::are_connected(
                    game,
                    st,
                    start_hex,
                    game.board.tile(nb).hex,
                    ids,
                )
            {
                continue;
            }
            if !pass_through
                && nb != end
                && is_obstacle_for_actor(game, st, nb, actor)
                && !is_passable_token_for(game, st, nb, moved)
            {
                continue;
            }
            visited[word] |= bit;
            queue.push((nb, dist + 1));
        }
    }
    false
}
