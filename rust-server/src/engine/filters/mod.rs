//! Candidate filters for selections.
//!
//! Reference: `goa2/engine/filters_*.py`. Each `Filter` variant is a Python `*Filter` class,
//! with the same name. `bind` prepares the filter once per selection (like Python's
//! `bind`) and `Bound::check` answers per candidate.
//!
//! The `apply` of filters without binding stays one file per Python file: `hex`, `units`,
//! `geometry`, `cards` and `composite`. Here live the variant, the binding and the per-candidate test
//! (`filters_base.py`).

use crate::domain::board::{Hex, TileId};
use crate::domain::rules_version;
use crate::domain::state::{CardId, EntityId, Game, State};
use crate::engine::UnitRef;
use crate::engine::context::{Key, Val};
use crate::engine::rules;
use crate::engine::steps::CardContainer;
use crate::engine::steps::markers;
use crate::engine::steps::utility::Comparison;
use crate::not_ported;

pub mod cards;
pub mod composite;
pub mod geometry;
pub mod gydion;
pub mod hex;
pub mod nebkher;
pub mod razzle;
pub mod turn;
pub mod units;

/// A selection candidate.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Cand {
    Entity(EntityId),
    Tile(TileId),
    Card(CardId),
    Num(i64),
}

impl Cand {
    /// The unit, if the candidate is one.
    pub fn entity(self) -> Option<EntityId> {
        match self {
            Cand::Entity(e) => Some(e),
            _ => None,
        }
    }
}

/// `RangeFilter` (`filters_hex.py`): the distance to an origin. The defaults are Python's:
/// no limits, from whoever acts.
#[derive(Clone, Debug, Default)]
pub struct RangeFilter {
    pub max: Option<i32>,
    pub min: Option<i32>,
    /// `origin_id`/`origin_key`.
    pub origin: UnitRef,
    pub origin_hex_key: Option<Key>,
    /// `max_range_key`/`min_range_key`: a number from the context that, if it exists, applies instead.
    pub max_key: Option<Key>,
    pub min_key: Option<Key>,
    /// `distance_mode="geometric"`.
    pub geometric: bool,
}

#[derive(Clone, Debug)]
pub enum Filter {
    /// `ObstacleFilter` (`filters_hex.py`).
    Obstacle {
        is_obstacle: bool,
        exclude: Option<EntityId>,
        exclude_key: Option<Key>,
    },
    /// `RangeFilter` (`filters_hex.py`).
    Range(RangeFilter),
    /// `MovementPathFilter` (`filters_hex.py`).
    MovementPath {
        range: i32,
        unit: UnitRef,
        pass_through: bool,
    },
    /// `FastTravelDestinationFilter` (`filters_hex.py`).
    FastTravelDestination {
        unit: Option<EntityId>,
        require_zone_change: bool,
        is_movement_action: bool,
    },
    /// `TeamFilter` (`filters_units.py`).
    Team {
        relation: crate::engine::combat::Relation,
    },
    /// `UnitTypeFilter` (`filters_units.py`).
    UnitType(UnitKind),
    /// `ExcludeIdentityFilter` (`filters_units.py`).
    ExcludeIdentity {
        exclude_self: bool,
        exclude_keys: Vec<Key>,
    },
    /// `ImmunityFilter` (`filters_units.py`).
    Immunity,
    /// `OrFilter` (`filters_composite.py`).
    Or(Vec<Filter>),
    /// `InStraightLineFilter` (`filters_geometry.py`).
    InStraightLine { origin: Option<EntityId> },
    /// `InStraightLineFilter(origin_key=...)`: the origin is the unit stored in the context (with no
    /// value in it, whoever acts).
    InStraightLineFrom { origin_key: Key },
    /// `StraightLinePathFilter` (`filters_geometry.py`). `pass_through` is the
    /// `pass_through_obstacles`.
    StraightLinePath {
        origin: Option<EntityId>,
        /// `origin_key`: the unit stored in the context (`origin_id` takes precedence; with neither, whoever
        /// acts).
        origin_key: Option<Key>,
        pass_through: bool,
    },
    /// `PlayedCardFilter` (`filters_cards.py`), only with `action_type`.
    PlayedCard { action: crate::data::Action },
    /// `allowed_card_ids` of the `SelectStep`: only these cards pass (another candidate never).
    CardIn(Box<[CardId]>),
    /// `HasMarkerFilter` (`filters_units.py`): the unit is the one that has the marker.
    HasMarker(crate::domain::state::MarkerType),
    /// `HeroPieceFilter` (`filters_units.py`): a piece of the acting hero (except the one acting, with
    /// `exclude_acting`).
    HeroPiece { exclude_acting: bool },
    /// `CanRepeatFilter` (`filters_units.py`): the unit can repeat the action (`can_repeat_action`).
    CanRepeat,
    /// `ContextIdsFilter` (`filters_units.py`): only the units of the list stored in the context
    /// (the snapshot of `SnapshotAdjacentHeroesStep`); with no list, none passes.
    ContextIds { ids_key: Key },
    /// `CoMoverValidHexFilter` (`filters_geometry.py`): the anchor's destination tile, with the
    /// partner moving the same amount in the same direction.
    CoMoverValidHex {
        anchor_key: Key,
        partner_key: Key,
        ignore_path_obstacles: bool,
    },
    /// `LineBehindTargetFilter` (`filters_geometry.py`).
    LineBehindTarget { target_key: Key, length: i32 },
    /// `AdjacencyToContextFilter` (`filters_units.py`).
    AdjacencyToContext { target_key: Key },
    /// `HasEmptyNeighborFilter` (`filters_hex.py`).
    HasEmptyNeighbor,
    /// `CanBeMovedByActorFilter` (`filters_units.py`).
    CanBeMovedByActor,
    /// `CanBePlacedByActorFilter` (`filters_units.py`, Gydion): the displacement prevention does not
    /// stop whoever acts from placing the candidate elsewhere.
    CanBePlacedByActor,
    /// `UnitOnSpawnPointFilter` (`filters_units.py`): the unit is on a tile with a spawn
    /// point (of any type).
    UnitOnSpawnPoint,
    /// `SpawnPointFilter` (`filters_hex.py`).
    SpawnPoint {
        has_spawn_point: bool,
        minion_only: bool,
    },
    /// `AdjacentSpawnPointFilter` (`filters_hex.py`).
    AdjacentSpawnPoint {
        is_empty: bool,
        must_not_have: bool,
        battle_zone_only: bool,
        minion_only: bool,
    },
    /// `AndFilter` (`filters_composite.py`).
    And(Vec<Filter>),
    /// `CountMatchFilter` (`filters_composite.py`): how many units pass the `sub_filters`
    /// measured from the candidate. The sub-filter that measures the distance to the candidate is the
    /// `RangeFilter` with `origin_hex_key: Some(Key::CmfOriginHex)` (`Filter::near_candidate`).
    CountMatch {
        sub_filters: Vec<Filter>,
        min_count: u8,
        max_count: Option<u8>,
        include_tokens: bool,
    },
    /// `CardsInContainerFilter` (`filters_cards.py`): heroes with so many cards in hand, in the
    /// discard or played.
    CardsInContainer {
        container: CardContainer,
        min_cards: Option<u8>,
        max_cards: Option<u8>,
        exclude_facedown: bool,
    },
    /// `AdjacencyFilter` (`filters_units.py`): next to a unit with all these tags
    /// (`target_tags`). It is presence, not aim: the immune one counts.
    Adjacency(&'static [Tag]),
    /// `HasUnresolvedCardFilter` (`filters_cards.py`).
    HasUnresolvedCard,
    /// `AdjacentToTokenFilter` (`filters_units.py`, NebKher): the candidate is next to a
    /// token of the type that is within `max_range` of whoever acts.
    AdjacentToToken {
        token_type: crate::domain::state::TokenType,
        max_range: i32,
    },
    /// `HasPreviousSlotCardFilter` (`filters_cards.py`, NebKher): the hero has a card in the
    /// previous turn's slot.
    HasPreviousSlotCard,
    /// `HasResolvedCardFilter` (`filters_cards.py`): the hero has already resolved a card this turn.
    HasResolvedCard,
    /// `HasTurnStartPositionFilter` (`filters_units.py`): the unit was on the board at the turn
    /// change.
    HasTurnStartPosition,
    /// `RemainedInPlaceFilter` (`filters_units.py`): the unit is on the tile it was on at the turn
    /// change.
    RemainedInPlace,
    /// `NotInStraightLineFilter` (`filters_geometry.py`).
    NotInStraightLine { origin: UnitRef },
    /// `RelativeDistanceFilter` (`filters_geometry.py`): the distance from the origin to the candidate
    /// compared (`operator`) with the distance from the origin to the unit of `reference_key`.
    RelativeDistance {
        reference_key: Key,
        origin: UnitRef,
        operator: Comparison,
    },
    /// `BetweenHexesFilter` (`filters_geometry.py`): on the straight line between two tiles of the context,
    /// not counting the ends.
    BetweenHexes { from_hex_key: Key, to_hex_key: Key },
    /// `AdjacentToObstaclesFilter` (`filters_hex.py`): `min_count` or more of the 6 neighboring tiles
    /// are obstacles (terrain, unit, token, or the map's edge). Brynn's ultimate makes every
    /// enemy hero pass.
    AdjacentToObstacles { min_count: u8 },
    /// `TokenTypeFilter` (`filters_units.py`): a token of this type; `None`, of any type.
    TokenType(Option<crate::domain::state::TokenType>),
    /// `MinionTypesFilter` (`filters_units.py`): a minion of one of these types.
    MinionTypes(&'static [crate::domain::board::MinionType]),
    /// `BattleZoneFilter` (`filters_hex.py`): a tile of a battle zone. With Dodger's
    /// ultimate (Tide of Darkness), every tile counts for him.
    BattleZone,
    /// `SpawnPointTeamFilter` (`filters_hex.py`): a tile with a minion spawn point of the team of whoever
    /// acts (`friendly`) or of the other. With Tide of Darkness, every tile without terrain is a
    /// friendly spawn point for Dodger.
    SpawnPointTeam { friendly: bool },
    /// `HasStraightLineDestinationFilter` (`filters_geometry.py`): the unit can move from
    /// `distance` to `max_distance` tiles (without it, exactly `distance`) along some straight line
    /// and land on a free tile.
    HasStraightLineDestination {
        distance: i32,
        max_distance: Option<i32>,
        pass_through: bool,
    },
    /// `AdjacentToTerrainFilter` (`filters_hex.py`): the candidate (tile or unit) has or does not have
    /// (`is_adjacent`) terrain next to it; the map's edge counts as terrain.
    AdjacentToTerrain { is_adjacent: bool },
    /// `TerrainFilter` (`filters_hex.py`): the tile is (or is not, `is_terrain=false`) terrain, counting
    /// PETRIFY; a candidate that is not a tile passes only with `is_terrain`.
    Terrain { is_terrain: bool },
    /// `SpaceBehindEmptyFilter` (`filters_geometry.py`): the tile right behind the candidate, seen from the
    /// origin (`origin_id`, `origin_key`, whoever acts), exists and is not an obstacle for the origin.
    SpaceBehindEmpty { origin: UnitRef },
    /// `ClearLineOfSightFilter` (`filters_geometry.py`): in a straight line from the origin (`origin_id`,
    /// `origin_key`, whoever acts) and with nothing blocking the tiles in between.
    ClearLineOfSight {
        blocked_by_units: bool,
        blocked_by_terrain: bool,
        blocked_by_obstacles: bool,
        origin: UnitRef,
    },
    /// `SameDirectionFromOriginFilter` (`filters_geometry.py`): the candidate is, from the
    /// origin, in the same direction (one of the 6) as the tile of `reference_key`. The origin is the tile of
    /// `origin_hex_key` or the unit of `origin`.
    SameDirectionFromOrigin {
        origin: UnitRef,
        origin_hex_key: Option<Key>,
        reference_key: Key,
    },
    /// `FarthestEmptyAdjacentFilter` (`filters_geometry.py`): only the empty tiles next to the
    /// unit of `anchor_key` that are farthest from the origin (`origin_id`, `origin_key`, whoever
    /// acts); a tie passes all. `occupied` are the keys of the tiles already chosen in the batch, which
    /// count as occupied.
    FarthestEmptyAdjacent {
        origin: UnitRef,
        anchor_key: Key,
        occupied: &'static [Key],
    },
    /// `MaxEmptySpacesInLineFilter` (`filters_geometry.py`): the straight line from the origin to the tile
    /// crosses at most `max_empty` empty tiles in between (an obstacle for whoever moves does not count).
    MaxEmptySpacesInLine { origin: UnitRef, max_empty: u8 },
    /// `HexBatchCompletableFilter` (`filters_hex.py`) of a token batch: the tile only passes in the
    /// slot `slot` if the missing slots can still be filled.
    BatchCompletable {
        batch: &'static markers::TokenBatch,
        slot: u8,
    },
    /// `TokenRemovalCompletableFilter` (`filters_hex.py`): the token can only leave to free the
    /// supply of a batch if, after it and the `remaining - 1` removals still missing, the batch
    /// still fits.
    RemovalCompletable {
        batch: &'static markers::TokenBatch,
        remaining: u8,
    },
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UnitKind {
    Hero,
    Minion,
    Token,
}

/// The `AdjacencyFilter` tags (`target_tags`), relative to whoever acts.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Tag {
    Friendly,
    Enemy,
    Hero,
    Minion,
}

impl Filter {
    pub fn range(min: Option<i32>, max: Option<i32>) -> Filter {
        Filter::Range(RangeFilter {
            max,
            min,
            ..Default::default()
        })
    }

    /// `RangeFilter(max_range=max)`: within `max` tiles of whoever acts.
    pub fn within(max: i32) -> Filter {
        Filter::range(None, Some(max))
    }

    /// `TeamFilter(relation="ENEMY")`.
    pub fn enemy() -> Filter {
        Filter::Team {
            relation: crate::engine::combat::Relation::Enemy,
        }
    }

    /// `TeamFilter(relation="FRIENDLY")`.
    pub fn friendly() -> Filter {
        Filter::Team {
            relation: crate::engine::combat::Relation::Friendly,
        }
    }

    /// `ObstacleFilter(is_obstacle=False)`: an empty tile.
    pub fn empty() -> Filter {
        Filter::Obstacle {
            is_obstacle: false,
            exclude: None,
            exclude_key: None,
        }
    }

    /// `RangeFilter(max_range=max, origin_hex_key=CountMatchFilter.ORIGIN_HEX_KEY)`: within `max`
    /// tiles of a `CountMatchFilter`'s candidate.
    pub fn near_candidate(max: i32) -> Filter {
        Filter::Range(RangeFilter {
            max: Some(max),
            origin_hex_key: Some(Key::CmfOriginHex),
            ..Default::default()
        })
    }

    /// `CountMatchFilter(sub_filters=[...], min_count=n)`, with Python's defaults.
    pub fn count_match(sub_filters: Vec<Filter>, min_count: u8) -> Filter {
        Filter::CountMatch {
            sub_filters,
            min_count,
            max_count: None,
            include_tokens: false,
        }
    }

    /// `CardsInContainerFilter(container=..., min_cards=..., max_cards=...)`.
    pub fn cards_in(
        container: CardContainer,
        min_cards: Option<u8>,
        max_cards: Option<u8>,
    ) -> Filter {
        Filter::CardsInContainer {
            container,
            min_cards,
            max_cards,
            exclude_facedown: false,
        }
    }
}

/// What `Bound::Range` keeps: origin, minimum, maximum, the origin unit (for topology) and whether
/// the distance is the geometric one (without topology).
type RangeBound = (Hex, i32, Option<i32>, Option<EntityId>, bool);

pub enum Bound {
    Obstacle {
        is_obstacle: bool,
        exclude: Option<EntityId>,
    },
    Team(crate::engine::combat::Relation),
    UnitType(UnitKind),
    Exclude(bool, Vec<Val>),
    Immunity,
    /// With no origin, nothing passes.
    Range(Option<RangeBound>),
    /// The reachable tiles (without repeats).
    Reach(Vec<TileId>),
    FastTravel(Option<(EntityId, TileId, u8, Vec<u8>)>, bool),
    Or(Vec<Bound>),
    And(Vec<Bound>),
    /// Filter without binding: Python's default `bind` (`apply` per candidate).
    Apply(Filter),
}

fn is_illusion(st: &State, e: EntityId) -> bool {
    matches!(
        st.entities[e as usize].kind,
        crate::domain::state::EntityKind::Token(crate::domain::state::TokenType::Illusion)
    )
}

fn actor_entity(st: &State) -> Option<EntityId> {
    st.current_actor
}

fn ctx_entity(st: &State, k: Key) -> Option<EntityId> {
    match st.ctx.get(k) {
        Some(Val::Entity(e)) => Some(*e),
        Some(v) if v.truthy() => {
            not_ported!("context key {k} with value {v:?} where an entity was expected")
        }
        _ => None,
    }
}

fn ctx_int(st: &State, k: Option<Key>) -> Option<i32> {
    match k.and_then(|k| st.ctx.get(k)) {
        Some(Val::Int(n)) => Some(*n as i32),
        _ => None,
    }
}

impl Filter {
    pub fn is_range(&self) -> bool {
        matches!(self, Filter::Range(_))
    }

    pub fn bind(&self, game: &Game, st: &State) -> Bound {
        self.bind_at(game, st, None)
    }

    /// `all(f.apply(candidate, state, ctx) for f in filters)`: the candidate passes all the
    /// filters, measured from whoever acts (`State::current_actor`) and read from `st`'s context. It is the
    /// question "is this unit a valid target of these filters" outside a `SelectStep`: what an
    /// attack does with `target_filters`, or a card's aiming rule.
    pub fn all_pass(filters: &[Filter], game: &Game, st: &State, candidate: Cand) -> bool {
        filters
            .iter()
            .all(|f| f.bind(game, st).check(game, st, candidate))
    }

    /// `bind` inside a `CountMatchFilter`: `cmf_origin` is its candidate's tile, which
    /// Python publishes in the context at `_cmf_origin_hex` while counting.
    fn bind_at(&self, game: &Game, st: &State, cmf_origin: Option<Hex>) -> Bound {
        match self {
            Filter::Obstacle {
                is_obstacle,
                exclude,
                exclude_key,
            } => {
                let exclude = exclude.or_else(|| exclude_key.and_then(|k| ctx_entity(st, k)));
                Bound::Obstacle {
                    is_obstacle: *is_obstacle,
                    exclude,
                }
            }
            Filter::Range(r) => {
                let max_r = ctx_int(st, r.max_key).or(r.max);
                let min_r = ctx_int(st, r.min_key).or(r.min).unwrap_or(i32::MIN);
                // The origin, by priority: the tile of `origin_hex_key`; otherwise the unit
                // (`origin_id`, `origin_key`, whoever acts).
                let from_hex = match r.origin_hex_key {
                    Some(Key::CmfOriginHex) => cmf_origin,
                    Some(k) => match st.ctx.get(k) {
                        Some(Val::Hex(h)) => Some(*h),
                        _ => None,
                    },
                    None => None,
                };
                // The origin unit enters the topology query (only when the origin is the
                // unit, not the tile of `origin_hex_key`).
                let mut origin_unit = None;
                let origin = from_hex.or_else(|| {
                    let unit = r.origin.resolve(st)?;
                    let at = game.board.tile(st.position(unit)?).hex;
                    origin_unit = Some(unit);
                    Some(at)
                });
                Bound::Range(origin.map(|h| (h, min_r, max_r, origin_unit, r.geometric)))
            }
            Filter::MovementPath {
                range,
                unit,
                pass_through,
            } => {
                let uid = unit.resolve(st);
                let reach = match uid.and_then(|u| st.position(u)) {
                    Some(start) => {
                        rules::find_reachable(game, st, start, *range, *pass_through, uid)
                    }
                    None => Vec::new(),
                };
                Bound::Reach(reach)
            }
            Filter::FastTravelDestination {
                unit,
                require_zone_change,
                is_movement_action,
            } => {
                let uid = unit.or_else(|| actor_entity(st));
                let origin = uid.and_then(|u| {
                    let (crate::domain::state::EntityKind::Hero(h)
                    | crate::domain::state::EntityKind::HeroPiece { hero: h }) =
                        st.entities[u as usize].kind
                    else {
                        not_ported!("fast travel of a non-hero");
                    };
                    if !rules::can_fast_travel(game, st, u, *is_movement_action) {
                        return None;
                    }
                    let t = st.pos[u as usize]?;
                    let zone = game.board.tile(t).zone?;
                    let safe = rules::safe_zones_for_fast_travel(
                        game,
                        st,
                        game.heroes[h as usize].team,
                        zone,
                    );
                    (!safe.is_empty()).then_some((u, t, zone, safe))
                });
                Bound::FastTravel(origin, *require_zone_change)
            }
            Filter::Team { relation } => Bound::Team(*relation),
            Filter::UnitType(k) => Bound::UnitType(*k),
            Filter::ExcludeIdentity {
                exclude_self,
                exclude_keys,
            } => Bound::Exclude(
                *exclude_self,
                exclude_keys
                    .iter()
                    .filter_map(|k| st.ctx.some(*k).cloned())
                    .collect(),
            ),
            Filter::Immunity => Bound::Immunity,
            Filter::Or(fs) => {
                Bound::Or(fs.iter().map(|f| f.bind_at(game, st, cmf_origin)).collect())
            }
            Filter::And(fs) => {
                Bound::And(fs.iter().map(|f| f.bind_at(game, st, cmf_origin)).collect())
            }
            f => Bound::Apply(f.clone()),
        }
    }
}

impl Bound {
    /// The tiles this filter lets through, unordered, when it lists them without sweeping the map
    /// (a tile outside the list does not pass). `None`: the filter does not know, or the list would not be smaller
    /// than sweeping. Only applies to tile selection (`Cand::Tile` candidates).
    pub fn tiles(&self, game: &Game) -> Option<std::borrow::Cow<'_, [TileId]>> {
        use std::borrow::Cow;
        match self {
            // Borrowed: the range list is read, and only the sorting (a map of more than 1024 tiles)
            // copies it.
            Bound::Reach(reach) => Some(Cow::Borrowed(reach)),
            Bound::FastTravel(Some((_, _, _, safe)), _) => Some(Cow::Owned(
                safe.iter()
                    .flat_map(|&z| game.board.zones[z as usize].tiles.iter().copied())
                    .collect(),
            )),
            Bound::FastTravel(None, _) | Bound::Range(None) => Some(Cow::Borrowed(&[])),
            Bound::Range(Some((origin, _, Some(max), _, _))) => {
                game.board.tiles_within(*origin, *max).map(Cow::Owned)
            }
            _ => None,
        }
    }

    pub fn check(&self, game: &Game, st: &State, c: Cand) -> bool {
        match self {
            Bound::Obstacle {
                is_obstacle,
                exclude,
            } => match c {
                Cand::Tile(t) => {
                    let is_obs = rules::is_obstacle_for_actor(game, st, t, actor_entity(st));
                    if exclude.is_some() && st.occupant[t as usize] == *exclude {
                        return true;
                    }
                    is_obs == *is_obstacle
                }
                _ => *is_obstacle,
            },
            Bound::Range(None) => false,
            Bound::Range(Some((origin, min, max, origin_unit, geometric))) => {
                let target = match c {
                    Cand::Tile(t) => Some(t),
                    Cand::Entity(e) => st.pos[e as usize],
                    _ => None,
                };
                let Some(target) = target else { return false };
                let to = game.board.tile(target).hex;
                let d = origin.distance(to) as i32;
                if d < *min || max.is_some_and(|m| d > m) {
                    return false;
                }
                // Without topology everything is connected; `distance_mode="geometric"` does not ask.
                if *geometric || !crate::engine::active::topology_active(st) {
                    return true;
                }
                let mut ids = [0; 2];
                let mut n = 0;
                for u in [*origin_unit, c.entity()].into_iter().flatten() {
                    ids[n] = u;
                    n += 1;
                }
                crate::engine::topology::are_connected(game, st, *origin, to, &ids[..n])
            }
            Bound::Team(relation) => {
                let (Some(actor), Cand::Entity(target)) = (actor_entity(st), c) else {
                    return false;
                };
                // The illusion counts as a minion of the equivalence's team while the effect's owner acts.
                let target_team = st.team_of(game, target).or_else(|| {
                    is_illusion(st, target)
                        .then(|| crate::engine::active::illusion_minion_team(game, st))
                        .flatten()
                });
                let (Some(at), Some(tt)) = (st.team_of(game, actor), target_team) else {
                    return false;
                };
                match relation {
                    crate::engine::combat::Relation::SelfOnly => actor == target,
                    crate::engine::combat::Relation::Friendly => {
                        at == tt && actor != target && !st.is_acting_piece_of(target, actor)
                    }
                    crate::engine::combat::Relation::Enemy => at != tt,
                }
            }
            Bound::UnitType(k) => {
                let Cand::Entity(e) = c else { return false };
                match (k, st.entities[e as usize].kind) {
                    (
                        UnitKind::Hero,
                        crate::domain::state::EntityKind::Hero(_)
                        | crate::domain::state::EntityKind::HeroPiece { .. },
                    ) => true,
                    (UnitKind::Minion, crate::domain::state::EntityKind::Minion { .. }) => true,
                    (UnitKind::Token, crate::domain::state::EntityKind::Token(_)) => true,
                    (UnitKind::Minion, crate::domain::state::EntityKind::Token(_)) => {
                        crate::engine::active::is_equivalent_illusion(game, st, e)
                    }
                    _ => false,
                }
            }
            Bound::Exclude(exclude_self, vals) => {
                // Unit or tile (Python compares `Hex` with the key's value); card and
                // number pass.
                let candidate = match c {
                    Cand::Entity(e) => {
                        if *exclude_self
                            && (st.current_actor == Some(e)
                                || st
                                    .current_actor
                                    .is_some_and(|a| st.is_acting_piece_of(e, a)))
                        {
                            return false;
                        }
                        Val::Entity(e)
                    }
                    Cand::Tile(t) => Val::Hex(game.board.tile(t).hex),
                    _ => return true,
                };
                !vals.iter().any(|v| match v {
                    Val::List(l) => l.contains(&candidate),
                    v => *v == candidate,
                })
            }
            Bound::Immunity => {
                let Cand::Entity(e) = c else { return false };
                // Token: only the one immune to enemy actions (`is_immune_to_enemy_actions`) leaves, and only
                // for whoever is on a team other than the owner. No token creates ATTACK_IMMUNITY.
                let entity = st.entities[e as usize];
                if let crate::domain::state::EntityKind::Token(_) = entity.kind {
                    let actor_team = st.current_actor.and_then(|a| st.team_of(game, a));
                    let owner_team = entity.owner.map(|h| game.heroes[h as usize].team);
                    return !(entity.immune
                        && actor_team.is_some()
                        && owner_team.is_some()
                        && actor_team != owner_team);
                }
                if crate::engine::combat::is_immune_to_actor(game, st, e, st.current_actor) {
                    return false;
                }
                if st.ctx.some(Key::CurrentActionType)
                    == Some(&Val::Action(crate::data::Action::Attack))
                {
                    let actor = st.current_actor;
                    // Before `ATTACK_IMMUNITY_COVERS_WHOLE_ACTION` only the flag that the attack
                    // sequence writes counted, so a choice made before that step saw a non-basic attack.
                    let basic =
                        if game.rules_since(rules_version::ATTACK_IMMUNITY_COVERS_WHOLE_ACTION) {
                            crate::engine::combat::attack_is_basic(game, st, actor)
                        } else {
                            st.ctx.truthy(Key::AttackIsBasic)
                        };
                    if crate::engine::active::is_immune_to_attack(st, e, actor, basic) {
                        return false;
                    }
                }
                true
            }
            Bound::Reach(reach) => matches!(c, Cand::Tile(t) if reach.contains(&t)),
            Bound::FastTravel(None, _) => false,
            Bound::FastTravel(Some((u, from, zone, safe)), require_zone_change) => {
                let Cand::Tile(t) = c else { return false };
                let Some(cz) = game.board.tile(t).zone else {
                    return false;
                };
                if !safe.contains(&cz) || (*require_zone_change && cz == *zone) {
                    return false;
                }
                // Fast travel also respects topology (the unit enters the query).
                let from_hex = game.board.tile(*from).hex;
                if !crate::engine::topology::are_connected(
                    game,
                    st,
                    from_hex,
                    game.board.tile(t).hex,
                    &[*u],
                ) {
                    return false;
                }
                if rules::is_obstacle_for_actor(game, st, t, Some(*u)) {
                    return false;
                }
                st.occupant[t as usize].is_none()
            }
            Bound::Or(bs) => bs.iter().any(|b| b.check(game, st, c)),
            Bound::And(bs) => bs.iter().all(|b| b.check(game, st, c)),
            Bound::Apply(f) => apply(f, game, st, c),
        }
    }
}

/// The candidate's tile: the tile itself or where the unit is.
fn cand_tile(st: &State, c: Cand) -> Option<TileId> {
    match c {
        Cand::Tile(t) => Some(t),
        Cand::Entity(e) => st.pos[e as usize],
        _ => None,
    }
}

/// `FilterCondition.apply` of the filters without binding.
fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    match f {
        Filter::HasEmptyNeighbor
        | Filter::SpawnPoint { .. }
        | Filter::AdjacentSpawnPoint { .. }
        | Filter::AdjacentToObstacles { .. }
        | Filter::AdjacentToTerrain { .. }
        | Filter::Terrain { .. }
        | Filter::BattleZone
        | Filter::SpawnPointTeam { .. }
        | Filter::BatchCompletable { .. }
        | Filter::RemovalCompletable { .. } => hex::apply(f, game, st, c),
        Filter::HasMarker(..)
        | Filter::ContextIds { .. }
        | Filter::AdjacencyToContext { .. }
        | Filter::CanBeMovedByActor
        | Filter::UnitOnSpawnPoint
        | Filter::Adjacency(..)
        | Filter::TokenType(..)
        | Filter::MinionTypes(..) => units::apply(f, game, st, c),
        Filter::InStraightLine { .. }
        | Filter::InStraightLineFrom { .. }
        | Filter::StraightLinePath { .. }
        | Filter::CoMoverValidHex { .. }
        | Filter::LineBehindTarget { .. }
        | Filter::NotInStraightLine { .. }
        | Filter::RelativeDistance { .. }
        | Filter::BetweenHexes { .. }
        | Filter::HasStraightLineDestination { .. }
        | Filter::ClearLineOfSight { .. }
        | Filter::SpaceBehindEmpty { .. }
        | Filter::SameDirectionFromOrigin { .. }
        | Filter::FarthestEmptyAdjacent { .. }
        | Filter::MaxEmptySpacesInLine { .. } => geometry::apply(f, game, st, c),
        Filter::PlayedCard { .. }
        | Filter::CardIn(..)
        | Filter::CardsInContainer { .. }
        | Filter::HasUnresolvedCard => cards::apply(f, game, st, c),
        Filter::HasResolvedCard | Filter::HasTurnStartPosition | Filter::RemainedInPlace => {
            turn::apply(f, game, st, c)
        }
        Filter::AdjacentToToken { .. } | Filter::HasPreviousSlotCard => {
            nebkher::apply(f, game, st, c)
        }
        Filter::CanBePlacedByActor => gydion::apply(f, game, st, c),
        Filter::HeroPiece { .. } | Filter::CanRepeat => razzle::apply(f, game, st, c),
        Filter::CountMatch { .. } => composite::apply(f, game, st, c),
        _ => unreachable!("filter with its own setup"),
    }
}
