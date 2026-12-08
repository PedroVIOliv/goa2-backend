//! Efeitos ativos: o modelo, a criação, a expiração e as consultas que só dependem dos
//! campos do efeito.
//!
//! Referência: `goa2/domain/models/effect.py`, `goa2/engine/effect_manager.py`,
//! `goa2/engine/steps/effects.py` (`CreateEffectStep`), `goa2/engine/stats.py`
//! (`_is_effect_active`, escopo), `goa2/engine/validation_effects.py`, `goa2/engine/rules.py`
//! (imunidade) e `goa2/engine/topology.py` (`hex_in_scope`).
//!
//! Campos do Python que nenhum efeito portado usa ainda (token_id,
//! subject_id, origin_hex, direction, barreira, topologia, passiva concedida...) entram com
//! quem precisar. Os tipos que dependem deles param com "não portado" onde são consultados.

use crate::data::{Action, CardState, Color, Stat};
use crate::domain::board::{MinionType, TileId};
use crate::domain::state::{CardId, EntityId, EntityKind, Game, State};
use crate::domain::wire::{EventType, GameEvent, V};
use crate::engine::context::{Key, Val};
use crate::engine::{Frame, StepResult};
use crate::not_ported;
use serde::Deserialize;

/// Um conjunto pequeno de um enum sem campos: as listas curtas do Python (restrições, cores,
/// tipos de lacaio...). Nenhuma consulta lê a ordem, só `contains` e `is_empty`; num `u16` o
/// efeito fica menor e copiá-lo não aloca.
#[derive(Copy, Clone)]
pub struct EnumSet<T>(u16, std::marker::PhantomData<T>);

/// Um enum sem campos que cabe num `EnumSet` (menos de 16 variantes).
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
    /// O valor do enum no Python.
    pub fn name(self) -> &'static str {
        match self {
            DurationType::ThisTurn => "THIS_TURN",
            DurationType::NextTurn => "NEXT_TURN",
            DurationType::ThisRound => "THIS_ROUND",
            DurationType::Passive => "PASSIVE",
        }
    }
}

/// `EffectType`, na ordem do Python.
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
    /// O valor do enum no Python.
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

/// `AffectsFilter` (`SELF` vira `SelfOnly`).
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
    /// O valor do enum no Python.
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
    /// O valor do enum no Python.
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

/// `split_axis` (NebKher, Crack in Reality): a coordenada cúbica que define a linha da divisão.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Axis {
    Q,
    R,
    S,
}

impl Axis {
    /// O valor do fio ("q", "r" ou "s").
    pub fn name(self) -> &'static str {
        match self {
            Axis::Q => "q",
            Axis::R => "r",
            Axis::S => "s",
        }
    }

    /// A coordenada da casa neste eixo.
    pub fn of(self, h: crate::domain::board::Hex) -> i8 {
        match self {
            Axis::Q => h.q,
            Axis::R => h.r,
            Axis::S => h.s(),
        }
    }
}

/// `EffectScope` (sem `origin_hex` e `direction`).
#[derive(Clone, Debug)]
pub struct EffectScope {
    pub shape: Shape,
    pub range: i32,
    /// `origin_id`; `None` mede a partir de quem criou.
    pub origin: Option<EntityId>,
    pub affects: AffectsFilter,
}

/// `ActiveEffect`. O `id` é o N de `eff_e_N` (sai de `next_entity_id`, como no Python).
#[derive(Clone, Debug)]
pub struct ActiveEffect {
    pub id: u16,
    /// `source_id`: quem agia ao criar (o Python usa "system" sem ator; não portado).
    pub source: EntityId,
    pub source_card: Option<CardId>,
    pub effect_type: EffectType,
    pub scope: EffectScope,
    pub restrictions: EnumSet<Action>,
    pub displacement_blocks: EnumSet<DisplacementType>,
    pub except_card_colors: EnumSet<Color>,
    /// `except_attacker_ids`: quase sempre vazio, então um `Box<[_]>` (16 bytes) e não um `Vec`
    /// (24): o `ActiveEffect` não passa de 128 bytes (`hot_path_types_keep_their_size`).
    pub except_attackers: Box<[EntityId]>,
    pub basic_attacks_only: bool,
    pub non_basic_attacks_only: bool,
    pub stat_type: Option<Stat>,
    pub stat_value: i32,
    pub apply_stat_value_only_if_result_at_least: Option<i8>,
    pub max_value: Option<i16>,
    pub limit_actions_only: bool,
    pub duration: DurationType,
    pub created_at_turn: u8,
    pub created_at_round: u16,
    pub is_active: bool,
    pub blocks_enemy_actors: bool,
    pub blocks_friendly_actors: bool,
    pub blocks_self: bool,
    pub origin_action_type: Option<Action>,
    pub origin_attack_is_basic: Option<bool>,
    pub allowed_discard_colors: EnumSet<Color>,
    pub protected_minion_types: EnumSet<MinionType>,
    /// `barrier_radius` (STATIC_BARRIER, Wasp): o raio que separa dentro de fora.
    pub barrier_radius: i16,
    /// `barrier_origin_id`: de onde o raio é medido (sem ele, quem criou o efeito).
    pub barrier_origin: Option<EntityId>,
    /// `finishing_steps` (DELAYED_TRIGGER): rodam quando o efeito acaba pela duração, nunca
    /// quando acaba antes (carta sai de jogo, dono derrotado).
    pub finishing_steps: Vec<Frame>,
    /// `grants_pass_through_obstacles` (MOVEMENT_AURA_ZONE, Trailblazer): quem está no escopo ao
    /// começar uma ação de movimento atravessa obstáculos.
    pub grants_pass_through_obstacles: bool,
    /// `discard_or_defeat` (PRE_ACTION_DISCARD, Disruptor): sem carta para descartar, o herói é
    /// derrotado.
    pub discard_or_defeat: bool,
    /// `token_id` (`_is_token_bound` é `token_id is not None`): o efeito é da ficha (o aura da
    /// Barrier da Trinkets; nas cartas é a mesma de `scope.origin`, num override pode ser outra).
    /// Sobrevive a quem o criou, não tem carta que saia de jogo, nenhuma varredura por duração o
    /// toca e só acaba quando a ficha sai do tabuleiro.
    pub token: Option<EntityId>,
    /// `scope.origin_hex`: casa fixa que manda no escopo no lugar da posição de `scope.origin`
    /// (só um override cria). Fica aqui e não em `EffectScope` para as 60 cartas que montam um
    /// escopo não precisarem dele.
    pub origin_hex: Option<crate::domain::board::Hex>,
    /// `sacrifice_origin_token` (MINION_PROTECTION, o Totem da Tali): a proteção gasta a ficha
    /// de origem em vez de uma carta, e vem antes das que descartam carta.
    pub sacrifice_origin_token: bool,
    /// `subject_id`: a unidade a que o efeito se refere quando não é quem o criou (o herói
    /// deslocado na linha Journey do Hanu, imune por causa dele). Leia por `protected_unit`.
    pub subject: Option<EntityId>,
    /// `controlled_card_id` (CONTROL_NEXT_ACTION, ultimate do Hanu): a carta não resolvida cuja
    /// resolução ele controla; se a carta mudar, o controle some.
    pub controlled_card: Option<CardId>,
    /// `split_axis` e `split_value` (TOPOLOGY_SPLIT e TOPOLOGY_ISOLATION, NebKher): a linha de
    /// casas em que a coordenada vale `split_value`, fixa desde a conjuração.
    pub split_axis: Option<Axis>,
    pub split_value: i8,
    /// `isolated_hex`: a âncora de reserva do TOPOLOGY_ISOLATION (a posição de quem criou
    /// manda, ver `topology::check_isolation`).
    pub isolated_hex: Option<crate::domain::board::Hex>,
    /// `named_color`: a cor que o jogador nomeou (família Imbue Doubt), pública enquanto o
    /// efeito espera.
    pub named_color: Option<Color>,
}

impl ActiveEffect {
    /// Os padrões do Python. `id`, `source` e `created_at_*` são preenchidos na criação.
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
            except_attackers: Box::default(),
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

    /// `protected_unit_id`: o `subject_id` (só o Hanu o usa); sem ele, quem criou.
    pub fn protected_unit(&self) -> EntityId {
        self.subject.unwrap_or(self.source)
    }
}

pub fn has_type(st: &State, t: EffectType) -> bool {
    st.active_effects.iter().any(|e| e.effect_type == t)
}

/// `get_active_shield_cards`: as cartas jogadas (da mesa, depois a da vez) do herói que carregam
/// um DISCARD_SHIELD ativo dele (Stone Carapace e Rock Solid, do Mrak). Elas podem ser descartadas
/// nesta rodada como se estivessem na mão: para absorver um descarte forçado da mão ou para fazer
/// a defesa.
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
    for card in h.played.iter().flatten().chain(&h.current) {
        if shields.contains(card) && !cards.contains(card) {
            cards.push(*card);
        }
    }
    cards
}

/// `rules.illusion_minion_team`: o time para o qual as ilusões contam como lacaios corpo a corpo
/// amigos, enquanto `actor` age (só vale com o herói que criou o efeito agindo, o que também
/// vale para quem copia a carta: o efeito é de quem a jogou). `None` sem esse efeito ativo.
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

/// `illusion_minion_team` de quem age agora.
pub fn illusion_minion_team(game: &Game, st: &State) -> Option<crate::domain::board::Team> {
    illusion_minion_team_for(game, st, st.current_actor)
}

/// `rules.is_equivalent_illusion`: `e` é uma ficha de ilusão que conta como lacaio amigo agora?
pub fn is_equivalent_illusion(game: &Game, st: &State, e: EntityId) -> bool {
    matches!(
        st.entities[e as usize].kind,
        EntityKind::Token(crate::domain::state::TokenType::Illusion)
    ) && illusion_minion_team(game, st).is_some()
}

/// Há restrição de topologia (Nebkher)? Sem ela, toda casa está conectada a toda casa.
#[inline(always)]
pub fn topology_active(st: &State) -> bool {
    st.topology
}

/// Refaz o cache de `topology_active` depois de mexer em `active_effects`.
pub fn sync_topology(st: &mut State) {
    st.topology = st.active_effects.iter().any(|e| {
        matches!(
            e.effect_type,
            EffectType::TopologySplit | EffectType::TopologyIsolation
        )
    });
}

/// `_is_effect_active` (`stats.py`; o de `validation_effects.py` é igual).
pub fn is_effect_active(e: &ActiveEffect, st: &State) -> bool {
    if e.duration == DurationType::Passive {
        return true;
    }
    if e.source_card.is_some() && !e.is_active {
        return false;
    }
    match e.duration {
        DurationType::ThisTurn => st.turn == e.created_at_turn && st.round == e.created_at_round,
        DurationType::NextTurn => {
            st.round == e.created_at_round && st.turn == e.created_at_turn + 1
        }
        DurationType::ThisRound => st.round == e.created_at_round,
        DurationType::Passive => true,
    }
}

/// `_hex_in_scope` com `TopologyService.hex_in_scope`: `unit` é quem se testa (entra na consulta
/// de conexão, onde um imune ignora a divisão). A origem é `scope.origin_hex` (só um override a
/// põe, e pode ser uma casa fora do mapa), senão a posição de `scope.origin_id` ou de quem criou.
fn hex_in_scope(game: &Game, st: &State, e: &ActiveEffect, target: TileId, unit: EntityId) -> bool {
    let hex = |t: TileId| game.board.tile(t).hex;
    let origin = e
        .origin_hex
        .or_else(|| st.pos[e.scope.origin.unwrap_or(e.source) as usize].map(hex));
    if origin.is_none() && e.scope.shape != Shape::Global {
        return false;
    }
    let target_hex = hex(target);
    // Global "é tudo o que está conectado à origem"; sem origem, a própria casa.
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
        // `get_zone_for_hex`: uma origem fora do mapa não tem zona.
        Shape::Zone => {
            let zone = game
                .board
                .tile_at(origin_hex)
                .and_then(|t| game.board.tile(t).zone);
            zone.is_some() && zone == game.board.tile(target).zone
        }
    }
}

/// `is_hero_unit`: o herói ou uma peça dele.
fn is_hero(st: &State, e: EntityId) -> bool {
    st.is_hero_unit(e)
}

fn is_minion(st: &State, e: EntityId) -> bool {
    matches!(st.entities[e as usize].kind, EntityKind::Minion { .. })
}

/// `stats._matches_affects_filter`. Times ausentes (fichas) comparam como `None` do Python.
fn stats_matches_affects(game: &Game, st: &State, e: &ActiveEffect, target: EntityId) -> bool {
    let affects = e.scope.affects;
    if affects == AffectsFilter::AllUnits {
        return true;
    }
    let (source_team, target_team) = (st.team_of(game, e.source), st.team_of(game, target));
    let hero = is_hero(st, target);
    // A identidade de jogador: o herói de várias peças e as peças dele são o mesmo "você".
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

/// `EffectValidationMixin._matches_affects_filter`: diferente do de `stats.py`, FRIENDLY_UNITS
/// não inclui quem criou e, sem time de um dos dois, só ALL_UNITS passa.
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

/// `rules.unit_ignores_effect_due_to_immunity`: um imune não sofre a ação de outro. Nenhuma
/// ficha portada tem dono, então o controlador de cada peça é ela mesma.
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

/// `can_be_targeted` (`validation_targeting.py`), a parte do LOS_BLOCKER (a ficha Smoke Bomb da
/// Min): algum bloqueador de visão, de uma ficha entre `actor` e `target` na mesma linha reta
/// (a casa dela estritamente no meio), que vale contra `actor`? Só se chama com um LOS_BLOCKER em
/// jogo; a consulta fica fora do caminho quente.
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
        let Some(origin) = st.pos[e.scope.origin.unwrap_or(e.source) as usize] else {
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

/// `can_be_targeted` (`validation_targeting.py`): `actor` e `target` estão no tabuleiro (o herói
/// de várias peças, pela peça que age) e nenhuma ficha bloqueia a visão entre eles.
pub fn can_be_targeted(game: &Game, st: &State, actor: EntityId, target: EntityId) -> bool {
    st.position(actor).is_some()
        && st.position(target).is_some()
        && !(has_type(st, EffectType::LosBlocker) && line_of_sight_blocked(game, st, actor, target))
}

/// `rules.is_immune_to_attack`: os ATTACK_IMMUNITY do alvo cobrem o ataque deste atacante?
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
            && !attacker.is_some_and(|a| e.except_attackers.contains(&a))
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

/// `EffectManager.create_effect`. Devolve `None` se a carta já tem esta instância (regra de
/// uma instância por carta: repetir não duplica nem renova).
pub fn create_effect(game: &Game, st: &mut State, mut e: ActiveEffect) -> Option<u16> {
    // `resolve_board_actor` só muda a origem de herói de várias peças; STATIC_BARRIER não é criado.
    if let Some(card) = e.source_card {
        // `_find_existing_instance`: mesma carta, mesmo tipo, mesmo `affects`, ativo ou não.
        if st.active_effects.iter().any(|x| {
            x.source_card == Some(card)
                && x.effect_type == e.effect_type
                && x.scope.affects == e.scope.affects
        }) {
            return None;
        }
        // Dormente só enquanto a carta espera resolver (FinalizeHeroTurnStep ativa).
        if st.cards[card as usize].state != CardState::Unresolved {
            e.is_active = true;
        }
    }
    if e.origin_action_type == Some(Action::Attack) {
        e.origin_attack_is_basic = Some(crate::engine::combat::attack_is_basic(
            game,
            st,
            st.current_actor,
        ));
    }
    e.id = st.next_entity_id;
    st.next_entity_id += 1;
    e.created_at_turn = st.turn;
    e.created_at_round = st.round;
    let id = e.id;
    st.active_effects.push(e);
    sync_topology(st);
    // `card.is_active = True`: não modelado (só a seleção de carta do Ursafar lê).
    Some(id)
}

/// `EffectManager.expire_by_card`: a carta saiu de jogo (fim prematuro, sem finishing_steps).
pub fn expire_by_card(st: &mut State, card: CardId) {
    st.active_effects.retain(|e| e.source_card != Some(card));
    sync_topology(st);
}

/// Os `finishing_steps` dos efeitos que acabam pela duração, com quem os criou. O gatilho
/// AFTER_CARDS_PLAYED só dispara no começo da resolução; acabar aqui é perder a janela.
pub type Finishing = Vec<(EntityId, Vec<Frame>)>;

fn finishing_of<'a>(expiring: impl Iterator<Item = &'a ActiveEffect>) -> Finishing {
    expiring
        .filter(|e| {
            !e.finishing_steps.is_empty() && e.effect_type != EffectType::AfterCardsPlayedTrigger
        })
        .map(|e| (e.source, e.finishing_steps.clone()))
        .collect()
}

/// Os passos de encerramento na pilha: cada efeito age como quem o criou e termina num
/// `FinishedExpiringEffectStep`, onde o aborto de uma ação dele para.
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

/// `_collect_after_cards_played_steps` (`phases.py`): tira todos os gatilhos AFTER_CARDS_PLAYED e
/// devolve os passos dos que vencem agora (agendados no turno anterior da mesma rodada). Cada um
/// roda como quem o agendou; o que cruza a rodada some sem disparar.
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
    // `card.is_active` (`_update_card_active_status`): não modelado, ver `create_effect`.
    let (round, turn) = (st.round, st.turn);
    let mut frames = Vec::new();
    for e in triggers {
        let due = round == e.created_at_round && turn == e.created_at_turn + 1;
        if !due || e.finishing_steps.is_empty() {
            continue;
        }
        frames.extend(finishing_frames(vec![(e.source, e.finishing_steps)]));
    }
    frames
}

/// `EffectManager.collect_turn_expiry`: os passos de encerramento e os ids dos efeitos que
/// acabam com este turno, sem removê-los. O efeito preso a ficha não tem duração.
pub fn collect_turn_expiry(st: &State) -> (Finishing, Vec<u16>) {
    let expiring = || {
        st.active_effects.iter().filter(|e| {
            e.token.is_none()
                && match e.duration {
                    DurationType::ThisTurn => true,
                    DurationType::NextTurn => {
                        st.round != e.created_at_round || st.turn > e.created_at_turn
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

/// `EffectManager.expire_effects`: remove os efeitos desta duração (fim da rodada: THIS_ROUND)
/// e devolve os passos de encerramento deles.
pub fn expire_effects(st: &mut State, duration: DurationType) -> Finishing {
    let expiring = |e: &&ActiveEffect| e.duration == duration && e.token.is_none();
    let finishing = finishing_of(st.active_effects.iter().filter(expiring));
    st.active_effects
        .retain(|e| e.duration != duration || e.token.is_some());
    finishing
}

/// `EffectManager.expire_by_source`: derrotado, os efeitos dele acabam. Efeito de carta segue
/// o dono da carta; sem carta, quem criou.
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

/// `EffectManager.cleanup_stale_effects` (fim da rodada).
pub fn cleanup_stale_effects(st: &mut State) {
    st.active_effects
        .retain(|e| e.source_card.is_none() || e.duration == DurationType::Passive || e.is_active);
}

// ---------------------------------------------------------------------------------------
// CreateEffectStep
// ---------------------------------------------------------------------------------------

/// `CreateEffectStep` (`steps/effects.py`). Os campos do passo têm os nomes dos do efeito,
/// então o passo guarda o efeito como modelo; `source_card` já vem da carta que montou os
/// passos (`bind_effect_cards`).
#[derive(Clone, Debug)]
pub struct CreateEffectStep {
    pub effect: ActiveEffect,
    /// `except_attacker_key`: chave do contexto com o atacante que fica de fora.
    pub except_attacker_key: Option<Key>,
    /// `origin_id_key`: a chave do contexto com a unidade ou ficha que vira `scope.origin_id`.
    pub origin_key: Option<Key>,
    /// `is_token_effect`: o efeito é da ficha da origem, e não de uma carta (ver
    /// `ActiveEffect::token`).
    pub token_effect: bool,
    /// `named_color_key`: a chave com a cor que o jogador nomeou; vira `named_color` do efeito e
    /// entra nos passos de encerramento que pedem a cor (`resolve_steps`).
    pub named_color_key: Option<Key>,
}

/// O passo de uma carta (`get_steps`/`get_defense_steps` carimbam a carta).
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

/// Escreve a cor nomeada nos passos de encerramento que a esperam (o que a criação do efeito faz
/// com a cor do contexto), para refazer os passos de uma foto.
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

/// `CreateEffectStep(is_token_effect=True, origin_id_key=token_key)`: o efeito de uma ficha
/// (sem carta), que dura até a ficha sair do tabuleiro.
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
            not_ported!("CreateEffectStep sem ator (source_id \"system\")")
        };
        // Uma ação copiada que troca o tipo da ficha (Mind Grip) nunca põe a ficha a que este
        // efeito está preso: sem referente, o efeito não nasce.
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
        // `origin_id_key`: sem valor no contexto, a origem fica a do modelo.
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
            && !e.except_attackers.contains(&a)
        {
            e.except_attackers = e.except_attackers.iter().copied().chain([a]).collect();
        }
        // A cor nomeada: pública no efeito e escrita nos passos de encerramento (o contexto não
        // sobrevive até o gatilho).
        if let Some(Val::Color(c)) = self.named_color_key.and_then(|k| st.ctx.some(k)) {
            e.named_color = Some(*c);
        }
        // `resolve_steps`: o passo de encerramento que tem `color_key` e não tem cor leva a que o
        // contexto guarda agora.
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
                // O desenho da divisão e a cor nomeada, para o frontend.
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

/// `ScheduleJourneyReturnStep`: o herói inimigo trocado fica imune a todos neste turno (até aos
/// aliados dele: `blocks_friendly_actors`) e a troca de volta, sem olhar alcance nem imunidade,
/// fica agendada para o fim do turno (e, no Safe Travels, depois dela o Hanu pode andar 1 casa).
/// Os dois ids vão como literais nos passos de encerramento: o contexto do turno já foi limpo.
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

/// `ScheduleActionControlStep`: com a ultimate aberta (nível 8), o alvo do Hurry Up! passa a ser
/// controlado: enquanto ele resolve a carta da vez de agora, quem responde por ele é quem agia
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
