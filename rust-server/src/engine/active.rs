//! Active effects: the model, creation, expiration and the queries that only depend on the
//! effect's fields.
//!
//! Reference: `goa2/domain/models/effect.py`, `goa2/engine/effect_manager.py`,
//! `goa2/engine/steps/effects.py` (`CreateEffectStep`), `goa2/engine/stats.py`
//! (`_is_effect_active`, scope), `goa2/engine/validation_effects.py`, `goa2/engine/rules.py`
//! (immunity) and `goa2/engine/topology.py` (`hex_in_scope`).
//!
//! Python fields that no ported effect uses yet (token_id,
//! subject_id, origin_hex, direction, barrier, topology, granted passive...) come in with
//! whoever needs them. The types that depend on them stop with "not ported" where they are queried.

use crate::data::{Action, CardState, Color, Stat};
use crate::domain::board::{MinionType, TileId};
use crate::domain::state::{CardId, EntityId, EntityKind, FOREIGN, Game, State};
use crate::domain::wire::{EventType, GameEvent, V};
use crate::engine::context::{Key, Val};
use crate::engine::{Frame, StepResult};
use crate::not_ported;
use serde::Deserialize;

/// A small set from an enum without fields: Python's short lists (restrictions, colors,
/// minion types...). No query reads the order, only `contains` and `is_empty`; in a `u16` the
/// effect gets smaller and copying it does not allocate.
#[derive(Copy, Clone)]
pub struct EnumSet<T>(u16, std::marker::PhantomData<T>);

/// An enum without fields that fits in an `EnumSet` (fewer than 16 variants).
pub trait SetMember: Copy {
    fn bit(self) -> u16;
}

macro_rules! set_member {
    ($($t:ty),*) => {$(
        impl SetMember for $t {
            fn bit(self) -> u16 {
                1 << self as u16
            }
        }
    )*};
}
set_member!(Action, CardState, Color, DisplacementType, MinionType);

impl<T: SetMember> EnumSet<T> {
    pub fn contains(&self, t: &T) -> bool {
        self.0 & t.bit() != 0
    }

    pub fn is_empty(&self) -> bool {
        self.0 == 0
    }
}

impl<T> Default for EnumSet<T> {
    fn default() -> EnumSet<T> {
        EnumSet(0, std::marker::PhantomData)
    }
}

impl<T: SetMember> FromIterator<T> for EnumSet<T> {
    fn from_iter<I: IntoIterator<Item = T>>(items: I) -> EnumSet<T> {
        EnumSet(
            items.into_iter().fold(0, |bits, t| bits | t.bit()),
            std::marker::PhantomData,
        )
    }
}

impl<T: SetMember, const N: usize> From<[T; N]> for EnumSet<T> {
    fn from(items: [T; N]) -> EnumSet<T> {
        items.into_iter().collect()
    }
}

impl<T> std::fmt::Debug for EnumSet<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "EnumSet({:#b})", self.0)
    }
}

/// `DurationType`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DurationType {
    ThisTurn,
    NextTurn,
    ThisRound,
    Passive,
}

impl DurationType {
    /// The enum's value in Python.
    pub fn name(self) -> &'static str {
        match self {
            DurationType::ThisTurn => "THIS_TURN",
            DurationType::NextTurn => "NEXT_TURN",
            DurationType::ThisRound => "THIS_ROUND",
            DurationType::Passive => "PASSIVE",
        }
    }
}

/// `EffectType`, in Python's order.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectType {
    PlacementPrevention,
    MovementZone,
    TargetPrevention,
    LosBlocker,
    AreaStatModifier,
    BasicActionStatBonus,
    AttackImmunity,
    TopologySplit,
    TopologyIsolation,
    StaticBarrier,
    EmptyHexObstacle,
    Petrify,
    DelayedTrigger,
    IllusionMinionEquivalence,
    AfterCardsPlayedTrigger,
    MinionDefeatBounty,
    MinionProtection,
    MinionBattleExclusion,
    RepeatPrevention,
    ReversedInitiative,
    ImmunityEnemyActions,
    Enraged,
    DoubleItems,
    PreActionMovement,
    MovementAuraZone,
    PreActionDiscard,
    DiscardShield,
    ControlNextAction,
    Equilibrium,
}

impl EffectType {
    /// The enum's value in Python.
    pub fn name(self) -> &'static str {
        match self {
            EffectType::PlacementPrevention => "placement_prevention",
            EffectType::MovementZone => "movement_zone",
            EffectType::TargetPrevention => "target_prevention",
            EffectType::LosBlocker => "los_blocker",
            EffectType::AreaStatModifier => "area_stat_modifier",
            EffectType::BasicActionStatBonus => "basic_action_stat_bonus",
            EffectType::AttackImmunity => "attack_immunity",
            EffectType::TopologySplit => "topology_split",
            EffectType::TopologyIsolation => "topology_isolation",
            EffectType::StaticBarrier => "static_barrier",
            EffectType::EmptyHexObstacle => "empty_hex_obstacle",
            EffectType::Petrify => "petrify",
            EffectType::DelayedTrigger => "delayed_trigger",
            EffectType::IllusionMinionEquivalence => "illusion_minion_equivalence",
            EffectType::AfterCardsPlayedTrigger => "after_cards_played_trigger",
            EffectType::MinionDefeatBounty => "minion_defeat_bounty",
            EffectType::MinionProtection => "minion_protection",
            EffectType::MinionBattleExclusion => "minion_battle_exclusion",
            EffectType::RepeatPrevention => "repeat_prevention",
            EffectType::ReversedInitiative => "reversed_initiative",
            EffectType::ImmunityEnemyActions => "immunity_enemy_actions",
            EffectType::Enraged => "enraged",
            EffectType::DoubleItems => "double_items",
            EffectType::PreActionMovement => "pre_action_movement",
            EffectType::MovementAuraZone => "movement_aura_zone",
            EffectType::PreActionDiscard => "pre_action_discard",
            EffectType::DiscardShield => "discard_shield",
            EffectType::ControlNextAction => "control_next_action",
            EffectType::Equilibrium => "equilibrium",
        }
    }
}

/// `AffectsFilter` (`SELF` becomes `SelfOnly`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AffectsFilter {
    #[serde(rename = "self")]
    SelfOnly,
    FriendlyUnits,
    FriendlyHeroes,
    SelfAndFriendlyHeroes,
    EnemyUnits,
    EnemyHeroes,
    AllUnits,
    AllHeroes,
    AllMinions,
}

impl AffectsFilter {
    /// The enum's value in Python.
    pub fn name(self) -> &'static str {
        match self {
            AffectsFilter::SelfOnly => "self",
            AffectsFilter::FriendlyUnits => "friendly_units",
            AffectsFilter::FriendlyHeroes => "friendly_heroes",
            AffectsFilter::SelfAndFriendlyHeroes => "self_and_friendly_heroes",
            AffectsFilter::EnemyUnits => "enemy_units",
            AffectsFilter::EnemyHeroes => "enemy_heroes",
            AffectsFilter::AllUnits => "all_units",
            AffectsFilter::AllHeroes => "all_heroes",
            AffectsFilter::AllMinions => "all_minions",
        }
    }
}

/// `Shape`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Point,
    Radius,
    Adjacent,
    Line,
    Zone,
    Global,
}

impl Shape {
    /// The enum's value in Python.
    pub fn name(self) -> &'static str {
        match self {
            Shape::Point => "point",
            Shape::Radius => "radius",
            Shape::Adjacent => "adjacent",
            Shape::Line => "line",
            Shape::Zone => "zone",
            Shape::Global => "global",
        }
    }
}

/// `DisplacementType` (`domain/models/enums.py`).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DisplacementType {
    Move,
    Push,
    Swap,
    Place,
}

/// `split_axis` (NebKher, Crack in Reality): the cube coordinate that defines the split line.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Axis {
    Q,
    R,
    S,
}

impl Axis {
    /// The wire value ("q", "r" or "s").
    pub fn name(self) -> &'static str {
        match self {
            Axis::Q => "q",
            Axis::R => "r",
            Axis::S => "s",
        }
    }

    /// The tile's coordinate on this axis.
    pub fn of(self, h: crate::domain::board::Hex) -> i8 {
        match self {
            Axis::Q => h.q,
            Axis::R => h.r,
            Axis::S => h.s(),
        }
    }
}

/// `EffectScope` (without `origin_hex` and `direction`).
#[derive(Clone, Debug)]
pub struct EffectScope {
    pub shape: Shape,
    pub range: i32,
    /// `origin_id`; `None` measures from whoever created it.
    pub origin: Option<EntityId>,
    pub affects: AffectsFilter,
}

/// `created_at_turn` is clamped to +/-`TURN_CLAMP`: a turn is 1 to 4, so an effect born at turn 5000 and
/// one born at turn 1000 never match a turn, and the `+ 1` cannot overflow.
pub const TURN_CLAMP: i16 = 1000;

/// An internal effect id from here up belongs to an effect an override named with a text that is not
/// `eff_e_<n>` (`EffectExtra::name`); the engine's own counter never gets this far.
pub const NAMED_EFFECT_BASE: u16 = 0x8000;

/// What an effect carries only when an override put it there, or when it is rare enough that
/// the effect should not pay for it in every copy (`ActiveEffect::extra`). Python keeps all of this
/// as plain model fields; the strings never reach the engine's rules, only the views and the log.
#[derive(Clone, Debug, Default)]
pub struct EffectExtra {
    /// `except_attacker_ids` (Expert Duelist): the attackers that get through the immunity.
    pub except_attackers: Vec<EntityId>,
    /// `id`, when it is not `eff_e_<id>`: the override gave it a free text (`fix_ignatia_init_restore`)
    /// and `ActiveEffect::id` is a number from `NAMED_EFFECT_BASE` up that only stands for it.
    pub name: Option<Box<str>>,
    /// `scope.origin_id`, when it names no unit of the game: the effect measures from nowhere (the
    /// view shows the text back).
    pub origin_text: Option<Box<str>>,
    /// `barrier_origin_id`, when it names no unit of the game (the view shows the text back).
    pub barrier_origin_text: Option<Box<str>>,
    /// `granted_passive_effect_id`: the card effect whose passive the effect's creator is offered.
    pub granted_passive: Option<Box<str>>,
    /// `passive_uses_this_turn`: how many times that passive was used this turn.
    pub passive_uses: i32,
}

/// `ActiveEffect`. The `id` is the N of `eff_e_N` (comes from `next_entity_id`, as in Python).
#[derive(Clone, Debug)]
pub struct ActiveEffect {
    pub id: u16,
    /// `source_id`: whoever was acting at creation. Python's `"system"`, or any text that is no unit of
    /// the game, is `FOREIGN` (an override can build it; the engine never does).
    pub source: EntityId,
    pub source_card: Option<CardId>,
    pub effect_type: EffectType,
    pub scope: EffectScope,
    pub restrictions: EnumSet<Action>,
    pub displacement_blocks: EnumSet<DisplacementType>,
    pub except_card_colors: EnumSet<Color>,
    /// What almost no effect has: `except_attacker_ids` (Expert Duelist) and what only an override
    /// writes (see `EffectExtra`). One pointer, so the `ActiveEffect` stays within 128 bytes
    /// (`hot_path_types_keep_their_size`) and a game with no override never allocates it.
    pub extra: Option<Box<EffectExtra>>,
    pub basic_attacks_only: bool,
    pub non_basic_attacks_only: bool,
    pub stat_type: Option<Stat>,
    pub stat_value: i32,
    pub apply_stat_value_only_if_result_at_least: Option<i8>,
    pub max_value: Option<i16>,
    pub limit_actions_only: bool,
    pub duration: DurationType,
    /// Python's int, clamped to `TURN_CLAMP`: the turn is 1 to 4, so every value beyond is the same effect.
    pub created_at_turn: i16,
    pub created_at_round: u16,
    pub is_active: bool,
    pub blocks_enemy_actors: bool,
    pub blocks_friendly_actors: bool,
    pub blocks_self: bool,
    pub origin_action_type: Option<Action>,
    pub origin_attack_is_basic: Option<bool>,
    pub allowed_discard_colors: EnumSet<Color>,
    pub protected_minion_types: EnumSet<MinionType>,
    /// `barrier_radius` (STATIC_BARRIER, Wasp): the radius that separates inside from outside.
    pub barrier_radius: i16,
    /// `barrier_origin_id`: where the radius is measured from (without it, whoever created the effect).
    pub barrier_origin: Option<EntityId>,
    /// `finishing_steps` (DELAYED_TRIGGER): run when the effect ends by duration, never
    /// when it ends earlier (card leaves play, owner defeated).
    pub finishing_steps: Vec<Frame>,
    /// `grants_pass_through_obstacles` (MOVEMENT_AURA_ZONE, Trailblazer): whoever is in scope when
    /// starting a movement action passes through obstacles.
    pub grants_pass_through_obstacles: bool,
    /// `discard_or_defeat` (PRE_ACTION_DISCARD, Disruptor): with no card to discard, the hero is
    /// defeated.
    pub discard_or_defeat: bool,
    /// `token_id` (`_is_token_bound` is `token_id is not None`): the effect belongs to the token (the aura of
    /// Trinkets' Barrier; on cards it is the same as `scope.origin`, in an override it may be another).
    /// It outlives whoever created it, has no card that leaves play, no duration sweep
    /// touches it and it only ends when the token leaves the board.
    pub token: Option<EntityId>,
    /// `scope.origin_hex`: a fixed tile that rules the scope in place of the position of `scope.origin`
    /// (only an override creates it). It lives here and not in `EffectScope` so the 60 cards that build a
    /// scope do not need it.
    pub origin_hex: Option<crate::domain::board::Hex>,
    /// `sacrifice_origin_token` (MINION_PROTECTION, Tali's Totem): the protection spends the origin
    /// token instead of a card, and comes before those that discard a card.
    pub sacrifice_origin_token: bool,
    /// `subject_id`: the unit the effect refers to when it is not whoever created it (the hero
    /// displaced in Hanu's Journey line, immune because of it). Read it through `protected_unit`.
    pub subject: Option<EntityId>,
    /// `controlled_card_id` (CONTROL_NEXT_ACTION, Hanu's ultimate): the unresolved card whose
    /// resolution he controls; if the card changes, the control disappears.
    pub controlled_card: Option<CardId>,
    /// `split_axis` and `split_value` (TOPOLOGY_SPLIT and TOPOLOGY_ISOLATION, NebKher): the line of
    /// tiles where the coordinate equals `split_value`, fixed since the casting.
    pub split_axis: Option<Axis>,
    pub split_value: i8,
    /// `isolated_hex`: the fallback anchor of TOPOLOGY_ISOLATION (the position of whoever created it
    /// rules, see `topology::check_isolation`).
    pub isolated_hex: Option<crate::domain::board::Hex>,
    /// `named_color`: the color the player named (Imbue Doubt family), public while the
    /// effect waits.
    pub named_color: Option<Color>,
}

impl ActiveEffect {
    /// Python's defaults. `id`, `source` and `created_at_*` are filled in at creation.
    pub fn new(
        effect_type: EffectType,
        scope: EffectScope,
        duration: DurationType,
    ) -> ActiveEffect {
        ActiveEffect {
            id: 0,
            source: 0,
            source_card: None,
            effect_type,
            scope,
            restrictions: EnumSet::default(),
            displacement_blocks: EnumSet::default(),
            except_card_colors: EnumSet::default(),
            extra: None,
            basic_attacks_only: false,
            non_basic_attacks_only: false,
            stat_type: None,
            stat_value: 0,
            apply_stat_value_only_if_result_at_least: None,
            max_value: None,
            limit_actions_only: false,
            duration,
            created_at_turn: 0,
            created_at_round: 0,
            is_active: false,
            blocks_enemy_actors: true,
            blocks_friendly_actors: false,
            blocks_self: false,
            origin_action_type: None,
            origin_attack_is_basic: None,
            allowed_discard_colors: EnumSet::default(),
            protected_minion_types: EnumSet::default(),
            barrier_radius: 0,
            barrier_origin: None,
            finishing_steps: Vec::new(),
            grants_pass_through_obstacles: false,
            discard_or_defeat: false,
            token: None,
            origin_hex: None,
            sacrifice_origin_token: false,
            subject: None,
            controlled_card: None,
            split_axis: None,
            split_value: 0,
            isolated_hex: None,
            named_color: None,
        }
    }

    /// `protected_unit_id`: the `subject_id` (only Hanu uses it); without it, whoever created it.
    pub fn protected_unit(&self) -> EntityId {
        self.subject.unwrap_or(self.source)
    }

    /// `except_attacker_ids`.
    pub fn except_attackers(&self) -> &[EntityId] {
        self.extra.as_deref().map_or(&[], |x| &x.except_attackers)
    }

    pub fn extra_mut(&mut self) -> &mut EffectExtra {
        self.extra.get_or_insert_with(Default::default)
    }

    /// `id`, the text the players and the log see.
    pub fn id_text(&self) -> String {
        match self.extra.as_deref().and_then(|x| x.name.as_deref()) {
            Some(name) => name.to_string(),
            None => format!("eff_e_{}", self.id),
        }
    }

    /// `granted_passive_effect_id`: the card effect whose passive the effect's creator is offered.
    /// Python's empty text counts as none.
    pub fn granted_passive(&self) -> Option<&str> {
        self.extra
            .as_deref()
            .and_then(|x| x.granted_passive.as_deref())
            .filter(|g| !g.is_empty())
    }

    /// `passive_uses_this_turn`.
    pub fn passive_uses(&self) -> i32 {
        self.extra.as_deref().map_or(0, |x| x.passive_uses)
    }
}

pub fn has_type(st: &State, t: EffectType) -> bool {
    st.active_effects.iter().any(|e| e.effect_type == t)
}

/// `get_active_shield_cards`: the resolved cards (on the table) of the hero that carry an active
/// DISCARD_SHIELD of his (Mrak's Stone Carapace and Rock Solid). They can be discarded this round as if
/// they were in hand: to absorb a forced discard from hand or to do the defense. The turn's card, still
/// waiting to resolve, is never one (Rust only: Python also looks at it, and Mrak who has not acted yet could
/// lose the card he was about to play; `docs/defeitos-do-python.md`, section 9).
pub fn active_shield_cards(st: &State, hero: u8) -> Vec<CardId> {
    let me = st.hero_entity(hero);
    let shields: Vec<CardId> = st
        .active_effects
        .iter()
        .filter(|e| e.effect_type == EffectType::DiscardShield && e.source == me && e.is_active)
        .filter_map(|e| e.source_card)
        .collect();
    let mut cards = Vec::with_capacity(shields.len());
    if shields.is_empty() {
        return cards;
    }
    let h = &st.heroes[hero as usize];
    for card in h.played.iter().flatten() {
        if shields.contains(card)
            && !cards.contains(card)
            && st.cards[*card as usize].state == CardState::Resolved
        {
            cards.push(*card);
        }
    }
    cards
}

/// `rules.illusion_minion_team`: the team for which the illusions count as friendly melee
/// minions, while `actor` acts (only applies with the hero who created the effect acting, which also
/// holds for whoever copies the card: the effect belongs to whoever played it). `None` without that effect active.
pub fn illusion_minion_team_for(
    game: &Game,
    st: &State,
    actor: Option<EntityId>,
) -> Option<crate::domain::board::Team> {
    let actor = actor?;
    st.active_effects
        .iter()
        .find(|e| {
            e.effect_type == EffectType::IllusionMinionEquivalence
                && e.is_active
                && e.source == actor
                && st.team_of(game, e.source).is_some()
        })
        .and_then(|e| st.team_of(game, e.source))
}

/// `illusion_minion_team` of whoever acts now.
pub fn illusion_minion_team(game: &Game, st: &State) -> Option<crate::domain::board::Team> {
    illusion_minion_team_for(game, st, st.current_actor)
}

/// `rules.is_equivalent_illusion`: is `e` an illusion token that counts as a friendly minion now?
pub fn is_equivalent_illusion(game: &Game, st: &State, e: EntityId) -> bool {
    matches!(
        st.entities[e as usize].kind,
        EntityKind::Token(crate::domain::state::TokenType::Illusion)
    ) && illusion_minion_team(game, st).is_some()
}

/// Is there a topology restriction (Nebkher)? Without it, every tile is connected to every tile.
#[inline(always)]
pub fn topology_active(st: &State) -> bool {
    st.topology
}

/// Rebuilds the `topology_active` cache after touching `active_effects`.
pub fn sync_topology(st: &mut State) {
    st.topology = st.active_effects.iter().any(|e| {
        matches!(
            e.effect_type,
            EffectType::TopologySplit | EffectType::TopologyIsolation
        )
    });
    st.passive_grants = st.active_effects.iter().any(|e| {
        e.extra
            .as_deref()
            .is_some_and(|x| x.granted_passive.is_some() || x.passive_uses != 0)
    });
}

/// `_is_effect_active` (`stats.py`; the one in `validation_effects.py` is the same).
pub fn is_effect_active(e: &ActiveEffect, st: &State) -> bool {
    if e.duration == DurationType::Passive {
        return true;
    }
    if e.source_card.is_some() && !e.is_active {
        return false;
    }
    match e.duration {
        DurationType::ThisTurn => {
            i16::from(st.turn) == e.created_at_turn && st.round == e.created_at_round
        }
        DurationType::NextTurn => {
            st.round == e.created_at_round && i16::from(st.turn) == e.created_at_turn + 1
        }
        DurationType::ThisRound => st.round == e.created_at_round,
        DurationType::Passive => true,
    }
}

/// `_hex_in_scope` with `TopologyService.hex_in_scope`: `unit` is who is tested (enters the connection
/// query, where an immune one ignores the split). The origin is `scope.origin_hex` (only an override
/// sets it, and it may be a tile outside the map), otherwise the position of `scope.origin_id` or of whoever created it.
fn hex_in_scope(game: &Game, st: &State, e: &ActiveEffect, target: TileId, unit: EntityId) -> bool {
    let hex = |t: TileId| game.board.tile(t).hex;
    let origin = e
        .origin_hex
        .or_else(|| st.tile_of(e.scope.origin.unwrap_or(e.source)).map(hex));
    if origin.is_none() && e.scope.shape != Shape::Global {
        return false;
    }
    let target_hex = hex(target);
    // Global "is everything connected to the origin"; without an origin, the tile itself.
    let origin_hex = origin.unwrap_or(target_hex);
    let ids = [unit];
    match e.scope.shape {
        Shape::Global => {
            crate::engine::topology::are_connected(game, st, origin_hex, target_hex, &ids)
        }
        Shape::Point => origin_hex == target_hex,
        Shape::Adjacent => {
            origin_hex.distance(target_hex) == 1
                && crate::engine::topology::are_connected(game, st, origin_hex, target_hex, &ids)
        }
        Shape::Radius => {
            crate::engine::topology::distance(game, st, origin_hex, target_hex, &ids)
                <= e.scope.range
        }
        Shape::Line => {
            crate::engine::topology::is_straight_line(game, st, origin_hex, target_hex, &ids)
                && crate::engine::topology::distance(game, st, origin_hex, target_hex, &ids)
                    <= e.scope.range
        }
        // `get_zone_for_hex`: an origin outside the map has no zone.
        Shape::Zone => {
            let zone = game
                .board
                .tile_at(origin_hex)
                .and_then(|t| game.board.tile(t).zone);
            zone.is_some() && zone == game.board.tile(target).zone
        }
    }
}

/// `is_hero_unit`: the hero or a piece of his.
fn is_hero(st: &State, e: EntityId) -> bool {
    st.is_hero_unit(e)
}

fn is_minion(st: &State, e: EntityId) -> bool {
    matches!(st.entities[e as usize].kind, EntityKind::Minion { .. })
}

/// `stats._matches_affects_filter`. Missing teams (tokens) compare as Python's `None`.
fn stats_matches_affects(game: &Game, st: &State, e: &ActiveEffect, target: EntityId) -> bool {
    let affects = e.scope.affects;
    if affects == AffectsFilter::AllUnits {
        return true;
    }
    // `if not source or not target: return False`: an override's source that is no unit.
    if e.source == FOREIGN {
        return false;
    }
    let (source_team, target_team) = (st.team_of(game, e.source), st.team_of(game, target));
    let hero = is_hero(st, target);
    // Player identity: the multi-piece hero and its pieces are the same "you".
    let is_self = st.owner_entity(target) == st.owner_entity(e.source);
    match affects {
        AffectsFilter::SelfOnly => is_self,
        AffectsFilter::FriendlyUnits => source_team == target_team,
        AffectsFilter::FriendlyHeroes => source_team == target_team && hero && !is_self,
        AffectsFilter::SelfAndFriendlyHeroes => source_team == target_team && hero,
        AffectsFilter::EnemyUnits => source_team != target_team,
        AffectsFilter::EnemyHeroes => source_team != target_team && hero,
        AffectsFilter::AllHeroes => hero,
        AffectsFilter::AllMinions => is_minion(st, target),
        AffectsFilter::AllUnits => true,
    }
}

/// `EffectValidationMixin._matches_affects_filter`: unlike the one in `stats.py`, FRIENDLY_UNITS
/// does not include whoever created it and, without the team of one of the two, only ALL_UNITS passes.
fn validator_matches_affects(game: &Game, st: &State, e: &ActiveEffect, target: EntityId) -> bool {
    let affects = e.scope.affects;
    if affects == AffectsFilter::AllUnits {
        return true;
    }
    let (Some(source_team), Some(target_team)) =
        (st.team_of(game, e.source), st.team_of(game, target))
    else {
        return false;
    };
    let same = source_team == target_team;
    let is_self = st.owner_entity(target) == st.owner_entity(e.source);
    let hero = is_hero(st, target);
    match affects {
        AffectsFilter::SelfOnly => is_self,
        AffectsFilter::EnemyUnits => !same,
        AffectsFilter::FriendlyUnits => same && !is_self,
        AffectsFilter::EnemyHeroes => !same && hero,
        AffectsFilter::FriendlyHeroes => same && !is_self && hero,
        AffectsFilter::SelfAndFriendlyHeroes => same && hero,
        AffectsFilter::AllHeroes => hero,
        AffectsFilter::AllMinions => is_minion(st, target),
        AffectsFilter::AllUnits => true,
    }
}

/// `stats.is_unit_in_effect_scope`.
pub fn is_unit_in_effect_scope(game: &Game, st: &State, e: &ActiveEffect, unit: EntityId) -> bool {
    let Some(t) = st.pos[unit as usize] else {
        return false;
    };
    stats_matches_affects(game, st, e, unit) && hex_in_scope(game, st, e, t, unit)
}

/// `EffectValidationMixin._is_in_scope`.
pub fn is_in_scope(
    game: &Game,
    st: &State,
    e: &ActiveEffect,
    target: EntityId,
    target_tile: TileId,
) -> bool {
    validator_matches_affects(game, st, e, target) && hex_in_scope(game, st, e, target_tile, target)
}

/// `rules.unit_ignores_effect_due_to_immunity`: an immune unit does not suffer another's action. No
/// ported token has an owner, so each piece's controller is itself.
pub fn unit_ignores_effect_due_to_immunity(
    game: &Game,
    st: &State,
    e: &ActiveEffect,
    unit: EntityId,
) -> bool {
    if matches!(st.entities[unit as usize].kind, EntityKind::Token(_)) || e.source == unit {
        return false;
    }
    if let Some(basic) = e.origin_attack_is_basic
        && is_immune_to_attack(st, unit, Some(e.source), basic)
    {
        return true;
    }
    crate::engine::combat::is_immune_to_actor(game, st, unit, Some(e.source))
}

/// `can_be_targeted` (`validation_targeting.py`), the LOS_BLOCKER part (Min's Smoke Bomb
/// token): is there any vision blocker, from a token between `actor` and `target` on the same straight line
/// (its tile strictly in the middle), that applies against `actor`? Only called with a LOS_BLOCKER in
/// play; the query stays off the hot path.
#[inline(never)]
pub fn line_of_sight_blocked(game: &Game, st: &State, actor: EntityId, target: EntityId) -> bool {
    let (Some(a), Some(t)) = (st.position(actor), st.position(target)) else {
        return false;
    };
    let (a, t) = (game.board.tile(a).hex, game.board.tile(t).hex);
    st.active_effects.iter().any(|e| {
        if e.effect_type != EffectType::LosBlocker || !is_effect_active(e, st) {
            return false;
        }
        let Some(origin) = st.tile_of(e.scope.origin.unwrap_or(e.source)) else {
            return false;
        };
        let b = game.board.tile(origin).hex;
        // `Hex.is_on_segment(a, t, exclusive=True)`.
        a.is_straight_line(t)
            && a.distance(b) + b.distance(t) == a.distance(t)
            && b != a
            && b != t
            && !unit_ignores_effect_due_to_immunity(game, st, e, actor)
            && actor_blocked_by_effect(game, st, e, Some(actor))
    })
}

/// `can_be_targeted` (`validation_targeting.py`): `actor` and `target` are on the board (the
/// multi-piece hero, through the acting piece) and no token blocks vision between them.
pub fn can_be_targeted(game: &Game, st: &State, actor: EntityId, target: EntityId) -> bool {
    st.position(actor).is_some()
        && st.position(target).is_some()
        && !(has_type(st, EffectType::LosBlocker) && line_of_sight_blocked(game, st, actor, target))
}

/// `rules.is_immune_to_attack`: do the target's ATTACK_IMMUNITY effects cover this attacker's attack?
pub fn is_immune_to_attack(
    st: &State,
    target: EntityId,
    attacker: Option<EntityId>,
    is_basic: bool,
) -> bool {
    st.active_effects.iter().any(|e| {
        e.effect_type == EffectType::AttackImmunity
            && e.is_active
            && is_effect_active(e, st)
            && e.source == target
            && !(e.basic_attacks_only && !is_basic)
            && !(e.non_basic_attacks_only && is_basic)
            && !attacker.is_some_and(|a| e.except_attackers().contains(&a))
    })
}

/// `_actor_blocked_by_effect`.
pub fn actor_blocked_by_effect(
    game: &Game,
    st: &State,
    e: &ActiveEffect,
    actor: Option<EntityId>,
) -> bool {
    let Some(actor) = actor else { return false };
    let (Some(actor_team), Some(source_team)) =
        (st.team_of(game, actor), st.team_of(game, e.source))
    else {
        return false;
    };
    let enemy = actor_team != source_team;
    let is_self = actor == e.source;
    if e.blocks_self && is_self {
        return true;
    }
    if e.blocks_enemy_actors && enemy {
        return true;
    }
    e.blocks_friendly_actors && !enemy && !is_self
}

// ---------------------------------------------------------------------------------------
// EffectManager
// ---------------------------------------------------------------------------------------

/// `EffectManager.create_effect`. Returns `None` if the card already has this instance (the
/// one-instance-per-card rule: repeating neither duplicates nor renews) or if the card is in the hand (not in play:
/// the effect does not start; Rust only, `docs/defeitos-do-python.md` section 9).
pub fn create_effect(game: &Game, st: &mut State, mut e: ActiveEffect) -> Option<u16> {
    // `resolve_board_actor` only changes the origin of a multi-piece hero; STATIC_BARRIER is not created.
    if let Some(card) = e.source_card {
        // A card in the hand is not in play: its effects ended when it got there (`expire_by_card`), so one
        // created now would outlive its card and wake up the next time the card is played (Rock Solid
        // retrieving itself before creating its shield, with Swift Justice making Mrak perform it). A card in
        // the discard is not refused: defense texts, cards performed from the discard and forced performs of
        // the defense card create their effects there on purpose (`docs/defeitos-do-python.md`, section 9).
        if st.cards[card as usize].state == CardState::Hand {
            return None;
        }
        // `_find_existing_instance`: same card, same type, same `affects`, active or not.
        if st.active_effects.iter().any(|x| {
            x.source_card == Some(card)
                && x.effect_type == e.effect_type
                && x.scope.affects == e.scope.affects
        }) {
            return None;
        }
        // Dormant only while the card waits to resolve (FinalizeHeroTurnStep active).
        if st.cards[card as usize].state != CardState::Unresolved {
            e.is_active = true;
        }
    }
    // Before `ATTACK_IMMUNITY_COVERS_WHOLE_ACTION` the effect did not keep the attack's flag.
    if e.origin_action_type == Some(Action::Attack)
        && game.rules_since(crate::domain::rules_version::ATTACK_IMMUNITY_COVERS_WHOLE_ACTION)
    {
        e.origin_attack_is_basic = Some(crate::engine::combat::attack_is_basic(
            game,
            st,
            st.current_actor,
        ));
    }
    e.id = st.next_entity_id;
    st.next_entity_id += 1;
    e.created_at_turn = i16::from(st.turn);
    e.created_at_round = st.round;
    let id = e.id;
    st.active_effects.push(e);
    sync_topology(st);
    // `card.is_active = True`: not modeled (only Ursafar's card selection reads it).
    Some(id)
}

/// `EffectManager.expire_by_card`: the card left play (premature end, no finishing_steps).
pub fn expire_by_card(st: &mut State, card: CardId) {
    st.active_effects.retain(|e| e.source_card != Some(card));
    sync_topology(st);
}

/// The `finishing_steps` of effects that end by duration, with whoever created them. The
/// AFTER_CARDS_PLAYED trigger only fires at the start of resolution; ending here loses the window.
pub type Finishing = Vec<(EntityId, Vec<Frame>)>;

fn finishing_of<'a>(expiring: impl Iterator<Item = &'a ActiveEffect>) -> Finishing {
    expiring
        .filter(|e| {
            !e.finishing_steps.is_empty() && e.effect_type != EffectType::AfterCardsPlayedTrigger
        })
        .map(|e| (e.source, e.finishing_steps.clone()))
        .collect()
}

/// The closing steps on the stack: each effect acts as whoever created it and ends in a
/// `FinishedExpiringEffectStep`, where the abort of one of its actions stops.
pub fn finishing_frames(finishing: Finishing) -> Vec<Frame> {
    let mut frames = Vec::new();
    for (source, steps) in finishing {
        frames.push(
            crate::engine::steps::Step::SetActor {
                actor: crate::engine::UnitRef::Id(source),
                save_key: None,
            }
            .into(),
        );
        frames.extend(steps);
        frames.push(crate::engine::steps::Step::FinishedExpiringEffect.into());
    }
    frames
}

/// `_collect_after_cards_played_steps` (`phases.py`): removes all the AFTER_CARDS_PLAYED triggers and
/// returns the steps of those that win now (scheduled in the previous turn of the same round). Each one
/// runs as whoever scheduled it; what crosses the round disappears without firing.
pub fn take_after_cards_played(st: &mut State) -> Vec<Frame> {
    let mut triggers: Vec<ActiveEffect> = Vec::new();
    let mut i = 0;
    while i < st.active_effects.len() {
        if st.active_effects[i].effect_type == EffectType::AfterCardsPlayedTrigger {
            triggers.push(st.active_effects.remove(i));
        } else {
            i += 1;
        }
    }
    // `card.is_active` (`_update_card_active_status`): not modeled, see `create_effect`.
    let (round, turn) = (st.round, st.turn);
    let mut frames = Vec::new();
    for e in triggers {
        let due = round == e.created_at_round && i16::from(turn) == e.created_at_turn + 1;
        if !due || e.finishing_steps.is_empty() {
            continue;
        }
        frames.extend(finishing_frames(vec![(e.source, e.finishing_steps)]));
    }
    frames
}

/// `EffectManager.collect_turn_expiry`: the closing steps and the ids of the effects that
/// end with this turn, without removing them. An effect attached to a token has no duration.
pub fn collect_turn_expiry(st: &State) -> (Finishing, Vec<u16>) {
    let expiring = || {
        st.active_effects.iter().filter(|e| {
            e.token.is_none()
                && match e.duration {
                    DurationType::ThisTurn => true,
                    DurationType::NextTurn => {
                        st.round != e.created_at_round || i16::from(st.turn) > e.created_at_turn
                    }
                    _ => false,
                }
        })
    };
    (finishing_of(expiring()), expiring().map(|e| e.id).collect())
}

/// `EffectManager.remove_effects`.
pub fn remove_effects(st: &mut State, ids: &[u16]) {
    st.active_effects.retain(|e| !ids.contains(&e.id));
    sync_topology(st);
}

/// `EffectManager.expire_effects`: removes the effects of this duration (end of the round: THIS_ROUND)
/// and returns their closing steps.
pub fn expire_effects(st: &mut State, duration: DurationType) -> Finishing {
    let expiring = |e: &&ActiveEffect| e.duration == duration && e.token.is_none();
    let finishing = finishing_of(st.active_effects.iter().filter(expiring));
    st.active_effects
        .retain(|e| e.duration != duration || e.token.is_some());
    finishing
}

/// `EffectManager.expire_by_source`: defeated, his effects end. A card's effect follows
/// the card's owner; without a card, whoever created it.
pub fn expire_by_source(game: &Game, st: &mut State, source: EntityId) {
    let expiring = |e: &ActiveEffect| match e.source_card.and_then(|c| game.card_owner(c)) {
        _ if e.token.is_some() => false,
        Some(owner) => st.hero_entity(owner) == source,
        None => e.source == source,
    };
    let mut keep = st
        .active_effects
        .iter()
        .map(|e| !expiring(e))
        .collect::<Vec<_>>()
        .into_iter();
    st.active_effects.retain(|_| keep.next().unwrap());
    sync_topology(st);
}

/// `EffectManager.activate_effects_by_card`.
pub fn activate_effects_by_card(st: &mut State, card: CardId) {
    for e in st
        .active_effects
        .iter_mut()
        .filter(|e| e.source_card == Some(card))
    {
        e.is_active = true;
    }
}

/// `EffectManager.cleanup_stale_effects` (end of the round).
pub fn cleanup_stale_effects(st: &mut State) {
    st.active_effects
        .retain(|e| e.source_card.is_none() || e.duration == DurationType::Passive || e.is_active);
}

// ---------------------------------------------------------------------------------------
// CreateEffectStep
// ---------------------------------------------------------------------------------------

/// `CreateEffectStep` (`steps/effects.py`). The step's fields have the names of the effect's,
/// so the step keeps the effect as a model; `source_card` already comes from the card that built the
/// steps (`bind_effect_cards`).
#[derive(Clone, Debug)]
pub struct CreateEffectStep {
    pub effect: ActiveEffect,
    /// `except_attacker_key`: context key with the attacker that is left out.
    pub except_attacker_key: Option<Key>,
    /// `origin_id_key`: the context key with the unit or token that becomes `scope.origin_id`.
    pub origin_key: Option<Key>,
    /// `is_token_effect`: the effect belongs to the origin token, and not to a card (see
    /// `ActiveEffect::token`).
    pub token_effect: bool,
    /// `named_color_key`: the key with the color the player named; becomes the effect's `named_color` and
    /// goes into the closing steps that ask for the color (`resolve_steps`).
    pub named_color_key: Option<Key>,
}

/// A card's step (`get_steps`/`get_defense_steps` stamp the card).
pub fn create_effect_step(card: CardId, mut effect: ActiveEffect) -> Frame {
    effect.source_card = Some(card);
    crate::engine::steps::Step::CreateEffect(Box::new(CreateEffectStep {
        effect,
        except_attacker_key: None,
        origin_key: None,
        token_effect: false,
        named_color_key: None,
    }))
    .into()
}

/// Writes the named color into the closing steps that expect it (what the effect creation does
/// with the context's color), to redo the steps of a snapshot.
pub fn resolve_named_color(steps: &mut [Frame], named: Color) {
    for f in steps {
        if let crate::engine::steps::Step::ForceDiscardByColor {
            color: color @ None,
            ..
        } = &mut f.step
        {
            *color = Some(named);
        }
    }
}

/// `CreateEffectStep(is_token_effect=True, origin_id_key=token_key)`: a token's effect
/// (no card), which lasts until the token leaves the board.
pub fn create_token_effect_step(token_key: Key, effect: ActiveEffect) -> Frame {
    crate::engine::steps::Step::CreateEffect(Box::new(CreateEffectStep {
        effect,
        except_attacker_key: None,
        origin_key: Some(token_key),
        token_effect: true,
        named_color_key: None,
    }))
    .into()
}

impl CreateEffectStep {
    pub fn resolve(&self, game: &Game, st: &mut State) -> StepResult {
        let Some(source) = st.current_actor else {
            not_ported!("CreateEffectStep with no actor (source_id \"system\")")
        };
        // A copied action that swaps the token type (Mind Grip) never places the token this
        // effect is attached to: without a referent, the effect is not born.
        if self.token_effect
            && st.ctx.truthy(Key::TokenTypeOverride)
            && crate::engine::steps::markers::substitution_applies(st)
        {
            return StepResult::done();
        }
        let mut e = self.effect.clone();
        e.source = source;
        if !self.token_effect
            && e.source_card.is_none()
            && let Some(Val::Card(c)) = st.ctx.some(Key::CurrentCardId)
        {
            e.source_card = Some(*c);
        }
        // `origin_id_key`: with no value in the context, the origin stays the model's.
        if let Some(origin) = self.origin_key.and_then(|k| st.ctx.entity(k)) {
            e.scope.origin = Some(origin);
        }
        e.token = if self.token_effect {
            e.scope.origin
        } else {
            None
        };
        if e.origin_action_type.is_none()
            && let Some(Val::Action(a)) = st.ctx.some(Key::CurrentActionType)
        {
            e.origin_action_type = Some(*a);
        }
        if let Some(a) = self.except_attacker_key.and_then(|k| st.ctx.entity(k))
            && !e.except_attackers().contains(&a)
        {
            e.extra_mut().except_attackers.push(a);
        }
        // The named color: public in the effect and written into the closing steps (the context does not
        // survive until the trigger).
        if let Some(Val::Color(c)) = self.named_color_key.and_then(|k| st.ctx.some(k)) {
            e.named_color = Some(*c);
        }
        // `resolve_steps`: the closing step that has `color_key` and has no color gets the one the
        // context holds now.
        for f in &mut e.finishing_steps {
            if let crate::engine::steps::Step::ForceDiscardByColor {
                color: color @ None,
                color_key: Some(k),
                ..
            } = &mut f.step
                && let Some(Val::Color(c)) = st.ctx.some(*k)
            {
                *color = Some(*c);
            }
        }
        let (effect_type, duration) = (e.effect_type, e.duration);
        let (axis, value, named) = (e.split_axis, e.split_value, e.named_color);
        if create_effect(game, st, e).is_some() {
            st.emit(|| {
                let mut ev = GameEvent::new(EventType::EffectCreated)
                    .actor(source)
                    .meta("effect_type", effect_type.name())
                    .meta("duration", duration.name());
                // The split's drawing and the named color, for the frontend.
                if let Some(a) = axis {
                    ev = ev
                        .meta("split_axis", a.name())
                        .meta("split_value", i32::from(value));
                }
                if let Some(c) = named {
                    ev = ev.meta("named_color", c.name());
                }
                ev
            });
        }
        StepResult::done()
    }
}

// ---------------------------------------------------------------------------------------
// Hanu (`steps/effects.py`)
// ---------------------------------------------------------------------------------------

/// `ScheduleJourneyReturnStep`: the swapped enemy hero becomes immune to everyone this turn (even to
/// his allies: `blocks_friendly_actors`) and the swap back, with no regard to range or immunity,
/// is scheduled for the end of the turn (and, with Safe Travels, after it Hanu may move 1 space).
/// The two ids go as literals in the closing steps: the turn's context has already been cleaned.
#[inline(never)]
pub fn schedule_journey_return(
    enemy_key: Key,
    move_after: bool,
    card: CardId,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let (Some(actor), Some(enemy)) = (st.current_actor, st.ctx.entity(enemy_key)) else {
        return StepResult::done();
    };
    let global = || EffectScope {
        shape: Shape::Global,
        range: 0,
        origin: None,
        affects: AffectsFilter::AllUnits,
    };
    let before = st.active_effects.len();
    let immunity = ActiveEffect {
        source: actor,
        subject: Some(enemy),
        source_card: Some(card),
        is_active: true,
        blocks_friendly_actors: true,
        ..ActiveEffect::new(
            EffectType::ImmunityEnemyActions,
            global(),
            DurationType::ThisTurn,
        )
    };
    create_effect(game, st, immunity);
    let mut finishing: Vec<Frame> = vec![
        crate::engine::steps::Step::SwapUnits {
            unit_a: crate::engine::UnitRef::Id(actor),
            unit_b: crate::engine::UnitRef::Id(enemy),
        }
        .into(),
    ];
    if move_after {
        finishing.extend(crate::effects::optional_move_one(
            actor,
            Key::JourneyMoveDest,
        ));
    }
    let delayed = ActiveEffect {
        source: actor,
        source_card: Some(card),
        is_active: true,
        finishing_steps: finishing,
        ..ActiveEffect::new(EffectType::DelayedTrigger, global(), DurationType::ThisTurn)
    };
    create_effect(game, st, delayed);
    if st.active_effects.len() != before {
        st.emit(|| {
            GameEvent::new(EventType::EffectCreated)
                .actor(actor)
                .target(enemy)
                .meta("effect_type", EffectType::ImmunityEnemyActions.name())
        });
    }
    StepResult::done()
}

/// `ScheduleActionControlStep`: with the ultimate open (level 8), the target of Hurry Up! becomes
/// controlled: while it resolves the current turn's card, whoever answers for it is whoever was acting
/// (`action_controller`).
#[inline(never)]
pub fn schedule_action_control(hero_key: Key, game: &Game, st: &mut State) -> StepResult {
    let Some(actor) = st.current_actor else {
        return StepResult::done();
    };
    let Some(me) = st.hero_of(actor) else {
        return StepResult::done();
    };
    if st.heroes[me as usize].level < 8 || game.heroes[me as usize].ultimate.is_none() {
        return StepResult::done();
    }
    let Some(target) = st.ctx.entity(hero_key) else {
        return StepResult::done();
    };
    let Some(card) = st
        .hero_of(target)
        .and_then(|h| st.heroes[h as usize].current)
    else {
        return StepResult::done();
    };
    if st.cards[card as usize].state != CardState::Unresolved {
        return StepResult::done();
    }
    let control = ActiveEffect {
        source: actor,
        is_active: true,
        controlled_card: Some(card),
        ..ActiveEffect::new(
            EffectType::ControlNextAction,
            EffectScope {
                shape: Shape::Point,
                range: 0,
                origin: Some(target),
                affects: AffectsFilter::AllUnits,
            },
            DurationType::ThisRound,
        )
    };
    create_effect(game, st, control);
    st.emit(|| {
        GameEvent::new(EventType::EffectCreated)
            .actor(actor)
            .target(target)
            .meta("effect", "action_control")
            .meta("controller_id", V::Unit(actor))
            .meta("card_id", V::Card(card))
    });
    StepResult::done()
}
