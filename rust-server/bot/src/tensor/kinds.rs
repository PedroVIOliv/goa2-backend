//! Os tipos de peça e de ligação do grafo e as casas de cada um (o que o tradutor sabe dizer).
//!
//! Os nomes e a ordem vêm do esquema do modelo; aqui só o que o tradutor entende. O esquema pode
//! trazer menos colunas que o tradutor sabe (o `Plan` liga só as que ele pede), nunca mais.

use super::plan::{MAX_SLOTS, Plan, slots};
use super::schema::{Record, SchemaError};

/// Os tipos de peça do grafo.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TokenKind {
    Global,
    Team,
    Hero,
    Tile,
    Zone,
    Lane,
    Unit,
    Card,
    Effect,
    Marker,
    Token,
    Entity,
}

impl TokenKind {
    pub const COUNT: usize = 12;
    pub const ALL: [TokenKind; Self::COUNT] = [
        TokenKind::Global,
        TokenKind::Team,
        TokenKind::Hero,
        TokenKind::Tile,
        TokenKind::Zone,
        TokenKind::Lane,
        TokenKind::Unit,
        TokenKind::Card,
        TokenKind::Effect,
        TokenKind::Marker,
        TokenKind::Token,
        TokenKind::Entity,
    ];

    pub fn name(self) -> &'static str {
        match self {
            TokenKind::Global => "GLOBAL",
            TokenKind::Team => "TEAM",
            TokenKind::Hero => "HERO",
            TokenKind::Tile => "TILE",
            TokenKind::Zone => "ZONE",
            TokenKind::Lane => "LANE",
            TokenKind::Unit => "UNIT",
            TokenKind::Card => "CARD",
            TokenKind::Effect => "EFFECT",
            TokenKind::Marker => "MARKER",
            TokenKind::Token => "TOKEN",
            TokenKind::Entity => "ENTITY",
        }
    }

    pub fn from_name(name: &str) -> Option<TokenKind> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    /// A posição do nome entre os nomes em ordem alfabética (a ordem das peças no grafo do Python,
    /// que ordena por `(tipo, referência)`): CARD, EFFECT, ENTITY, GLOBAL, HERO, LANE, MARKER, TEAM,
    /// TILE, TOKEN, UNIT, ZONE.
    pub fn text_rank(self) -> u8 {
        match self {
            TokenKind::Card => 0,
            TokenKind::Effect => 1,
            TokenKind::Entity => 2,
            TokenKind::Global => 3,
            TokenKind::Hero => 4,
            TokenKind::Lane => 5,
            TokenKind::Marker => 6,
            TokenKind::Team => 7,
            TokenKind::Tile => 8,
            TokenKind::Token => 9,
            TokenKind::Unit => 10,
            TokenKind::Zone => 11,
        }
    }

    fn names(self) -> &'static [&'static str] {
        match self {
            TokenKind::Global => Global::NAMES,
            TokenKind::Team => Team::NAMES,
            TokenKind::Hero => Hero::NAMES,
            TokenKind::Tile => Tile::NAMES,
            TokenKind::Zone => Zone::NAMES,
            TokenKind::Lane => Lane::NAMES,
            TokenKind::Unit => Unit::NAMES,
            TokenKind::Card => Card::NAMES,
            TokenKind::Effect => Effect::NAMES,
            TokenKind::Marker => Marker::NAMES,
            TokenKind::Token => Token::NAMES,
            TokenKind::Entity => Entity::NAMES,
        }
    }
}

/// Os tipos de ligação do grafo.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EdgeKind {
    HexAdjacent,
    InLane,
    InZone,
    Owns,
    PositionedAt,
    TileInZone,
    ZoneAdjacent,
    ZoneInLane,
    UnitToUnit,
}

impl EdgeKind {
    pub const COUNT: usize = 9;
    pub const ALL: [EdgeKind; Self::COUNT] = [
        EdgeKind::HexAdjacent,
        EdgeKind::InLane,
        EdgeKind::InZone,
        EdgeKind::Owns,
        EdgeKind::PositionedAt,
        EdgeKind::TileInZone,
        EdgeKind::ZoneAdjacent,
        EdgeKind::ZoneInLane,
        EdgeKind::UnitToUnit,
    ];

    pub fn name(self) -> &'static str {
        match self {
            EdgeKind::HexAdjacent => "HEX_ADJACENT",
            EdgeKind::InLane => "IN_LANE",
            EdgeKind::InZone => "IN_ZONE",
            EdgeKind::Owns => "OWNS",
            EdgeKind::PositionedAt => "POSITIONED_AT",
            EdgeKind::TileInZone => "TILE_IN_ZONE",
            EdgeKind::ZoneAdjacent => "ZONE_ADJACENT",
            EdgeKind::ZoneInLane => "ZONE_IN_LANE",
            EdgeKind::UnitToUnit => "UNIT_TO_UNIT",
        }
    }

    pub fn from_name(name: &str) -> Option<EdgeKind> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    fn names(self) -> &'static [&'static str] {
        match self {
            EdgeKind::UnitToUnit => UnitToUnit::NAMES,
            _ => &[],
        }
    }
}

slots!(Global [
    Round = "round", Turn = "turn", TeamCount = "team_count", HeroCount = "hero_count",
    LaneCount = "lane_count", PlayableTileCount = "playable_tile_count", MapId = "map_id",
    GameType = "game_type", Phase = "phase", TieBreakerTeam = "tie_breaker_team",
    TieBreakerRelation = "tie_breaker_relation",
]);
slots!(Team [
    LifeCounters = "life_counters", HeroCount = "hero_count", AliveHeroCount = "alive_hero_count",
    PhysicalPieceCount = "physical_piece_count", MinionCount = "minion_count",
    TotalLevel = "total_level", TotalGold = "total_gold", MeanLevel = "mean_level",
    MeanGold = "mean_gold", Relation = "relation",
]);
slots!(Hero [
    Level = "level", Gold = "gold", Items = "items", WishCastCount = "wish_cast_count",
    RuneSlots = "rune_slots", IsCurrentActor = "is_current_actor",
    IsDecisionOwner = "is_decision_owner", IsActingPiece = "is_acting_piece", Name = "name",
    Relation = "relation", RuneTurn1 = "rune_turn_1", RuneTurn2 = "rune_turn_2",
    RuneTurn3 = "rune_turn_3", RuneTurn4 = "rune_turn_4", ActiveRune = "active_rune",
    TeamRef = "team_ref",
]);
slots!(Tile [
    Q = "q", R = "r", S = "s", IsTerrain = "is_terrain", HasOccupant = "has_occupant",
    SpawnTeam = "spawn_team", SpawnType = "spawn_type",
]);
slots!(Zone [
    NeighborCount = "neighbor_count", SpawnPointCount = "spawn_point_count",
    IsBattleZone = "is_battle_zone",
]);
slots!(Lane [
    ZoneCount = "zone_count", BattleZoneIndex = "battle_zone_index",
    SignedBattleZoneAdvantage = "signed_battle_zone_advantage", WaveCounter = "wave_counter",
    BattleZoneRef = "battle_zone_ref",
]);
slots!(Unit [
    IsCurrentActor = "is_current_actor", IsDecisionOwner = "is_decision_owner",
    IsActingPiece = "is_acting_piece", IsPositioned = "is_positioned", Value = "value",
    IsHeavy = "is_heavy", UnitType = "unit_type", Relation = "relation",
    MinionType = "minion_type", OwnerRef = "owner_ref", TileRef = "tile_ref",
    ZoneRef = "zone_ref", LaneRef = "lane_ref",
]);
slots!(Card [
    Count = "count", PrimaryActionValue = "primary_action_value",
    SecondaryAttack = "secondary_attack", SecondaryDefense = "secondary_defense",
    SecondaryMovement = "secondary_movement", Initiative = "initiative",
    IsFacedown = "is_facedown", IsRanged = "is_ranged", RangeValue = "range_value",
    RadiusValue = "radius_value", IsActive = "is_active", SpellRank = "spell_rank",
    Area = "area", Visibility = "visibility", Tier = "tier", Color = "color",
    PrimaryAction = "primary_action", EffectId = "effect_id", State = "state", Item = "item",
    OwnerRef = "owner_ref",
]);
slots!(Effect [
    IsActive = "is_active", StatValue = "stat_value", SplitValue = "split_value",
    ScopeRange = "scope_range", EffectType = "effect_type", Duration = "duration",
    StatType = "stat_type", SplitAxis = "split_axis", NamedColor = "named_color",
    ScopeShape = "scope_shape", ScopeAffects = "scope_affects",
]);
slots!(Marker [
    Value = "value", MarkerType = "marker_type", TargetRef = "target_ref",
    SourceRef = "source_ref",
]);
slots!(Token [
    IsFacedown = "is_facedown", IsPassable = "is_passable", TokenType = "token_type",
    OwnerRef = "owner_ref", TileRef = "tile_ref",
]);
slots!(Entity [
    IsObstacle = "is_obstacle", EntityKind = "entity_kind", OwnerRef = "owner_ref",
    TileRef = "tile_ref",
]);
slots!(UnitToUnit [
    DeltaQ = "delta_q", DeltaR = "delta_r", DeltaS = "delta_s", HexDistance = "hex_distance",
    PathDistance = "path_distance", PathExists = "path_exists", IsAdjacent = "is_adjacent",
    TopologyIsAdjacent = "topology_is_adjacent", IsStraightLine = "is_straight_line",
    HasLineOfSight = "has_line_of_sight", SameZone = "same_zone", SameLane = "same_lane",
    LaneProgressDelta = "lane_progress_delta", Reachable = "reachable", Threatens = "threatens",
    Supports = "supports", PathDistanceValid = "path_distance_valid",
    HasLineOfSightValid = "has_line_of_sight_valid", ReachableValid = "reachable_valid",
    ThreatensValid = "threatens_valid", SupportsValid = "supports_valid", Relation = "relation",
]);

const _: () = {
    // Nenhum tipo passa do número de casas de um vetor de valores.
    assert!(Hero::NAMES.len() <= MAX_SLOTS);
    assert!(Card::NAMES.len() <= MAX_SLOTS);
    assert!(UnitToUnit::NAMES.len() <= MAX_SLOTS);
};

/// Os planos de um conjunto de registros do esquema (as peças ou as ligações), em ordem do esquema.
pub struct Kinds<K: Copy> {
    pub records: Vec<Record>,
    pub plans: Vec<Plan>,
    pub kinds: Vec<K>,
    pub hashers: Vec<Vec<super::hash::HashCache>>,
}

impl Kinds<TokenKind> {
    pub fn tokens(records: &[Record]) -> Result<Self, SchemaError> {
        Self::new(
            records,
            "peça",
            TokenKind::from_name,
            TokenKind::COUNT,
            |k| (k.names(), k as usize),
        )
    }

    /// O índice, no esquema, de cada tipo.
    pub fn index(&self) -> [u8; TokenKind::COUNT] {
        let mut out = [0u8; TokenKind::COUNT];
        for (i, k) in self.kinds.iter().enumerate() {
            out[*k as usize] = i as u8;
        }
        out
    }
}

impl Kinds<EdgeKind> {
    pub fn edges(records: &[Record]) -> Result<Self, SchemaError> {
        Self::new(
            records,
            "ligação",
            EdgeKind::from_name,
            EdgeKind::COUNT,
            |k| (k.names(), k as usize),
        )
    }

    pub fn index(&self) -> [u8; EdgeKind::COUNT] {
        let mut out = [0u8; EdgeKind::COUNT];
        for (i, k) in self.kinds.iter().enumerate() {
            out[*k as usize] = i as u8;
        }
        out
    }
}

impl<K: Copy> Kinds<K> {
    pub(super) fn new(
        records: &[Record],
        what: &str,
        by_name: impl Fn(&str) -> Option<K>,
        count: usize,
        info: impl Fn(K) -> (&'static [&'static str], usize),
    ) -> Result<Self, SchemaError> {
        let mut plans = Vec::new();
        let mut kinds = Vec::new();
        let mut seen = vec![false; count];
        for record in records {
            let Some(kind) = by_name(&record.kind) else {
                return Err(SchemaError(format!(
                    "{what} {} que o tradutor não conhece",
                    record.kind
                )));
            };
            let (names, id) = info(kind);
            if std::mem::replace(&mut seen[id], true) {
                return Err(SchemaError(format!("{what} {} repetido", record.kind)));
            }
            plans.push(Plan::new(record, names)?);
            kinds.push(kind);
        }
        if let Some(missing) = seen.iter().position(|s| !s) {
            return Err(SchemaError(format!(
                "falta um tipo de {what} (número {missing})"
            )));
        }
        Ok(Kinds {
            hashers: records
                .iter()
                .map(|r| r.hashed.iter().map(|_| Default::default()).collect())
                .collect(),
            records: records.to_vec(),
            plans,
            kinds,
        })
    }
}

impl<K: Copy> Kinds<K> {
    /// Escreve uma linha do tipo `idx` (a posição no esquema).
    pub fn push(
        &mut self,
        idx: usize,
        values: &[super::plan::V<'_>; MAX_SLOTS],
        scratch: &mut super::hash::Scratch,
        tmp: &mut Vec<f32>,
        sink: &mut super::plan::Sink<'_>,
    ) -> Result<(), super::plan::TranslateError> {
        self.plans[idx].push(
            &self.records[idx],
            values,
            &mut self.hashers[idx],
            scratch,
            tmp,
            sink,
        )
    }
}
