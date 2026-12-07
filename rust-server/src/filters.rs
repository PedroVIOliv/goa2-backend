//! Filtros de candidatos das seleções.
//!
//! Referência: `goa2/engine/filters_*.py`. Cada variante de `Filter` é uma classe `*Filter`
//! do Python, com o mesmo nome. `bind` prepara o filtro uma vez por seleção (como o `bind`
//! do Python) e `Bound::check` responde por candidato.

use crate::board::TileId;
use crate::context::{Key, Val};

use crate::engine::UnitRef;
use crate::not_ported;
use crate::rules;
use crate::state::{CardId, EntityId, Game, State};

/// Um candidato de seleção.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Cand {
    Entity(EntityId),
    Tile(TileId),
    Card(CardId),
    Num(i64),
}

#[derive(Clone, Debug)]
pub enum Filter {
    /// `ObstacleFilter` (`filters_hex.py`).
    Obstacle {
        is_obstacle: bool,
        exclude: Option<EntityId>,
        exclude_key: Option<Key>,
    },
    /// `RangeFilter` (`filters_hex.py`); `geometric` = `distance_mode="geometric"`.
    Range {
        max: Option<i32>,
        min: Option<i32>,
        origin: Option<EntityId>,
        origin_key: Option<Key>,
        origin_hex_key: Option<Key>,
        max_key: Option<Key>,
        min_key: Option<Key>,
        geometric: bool,
    },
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
    },
    /// `TeamFilter` (`filters_units.py`).
    Team { relation: crate::combat::Relation },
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
    /// `StraightLinePathFilter` (`filters_geometry.py`).
    StraightLinePath { origin: Option<EntityId> },
    /// `charge_anchor_filter(state)` (`filters_composite.py`) na versão de regras 12
    /// (`CHARGE_ANCHOR_IS_TARGETABLE`): `CountMatchFilter` de pelo menos uma unidade a até 1
    /// casa do candidato que passe em `TeamFilter(ENEMY)` e `ImmunityFilter`.
    ChargeAnchor,
    /// `PlayedCardFilter` (`filters_cards.py`), só com `action_type`.
    PlayedCard { action: crate::data::Action },
    /// `LineBehindTargetFilter` (`filters_geometry.py`).
    LineBehindTarget { target_key: Key, length: i32 },
    /// `AdjacencyToContextFilter` (`filters_units.py`).
    AdjacencyToContext { target_key: Key },
    /// `HasEmptyNeighborFilter` (`filters_hex.py`).
    HasEmptyNeighbor,
    /// `CanBeMovedByActorFilter` (`filters_units.py`).
    CanBeMovedByActor,
    /// `SpawnPointFilter` (`filters_hex.py`), sem `minion_only`.
    SpawnPoint { has_spawn_point: bool },
    /// `AdjacentSpawnPointFilter` (`filters_hex.py`), sem `battle_zone_only` e `minion_only`.
    AdjacentSpawnPoint { is_empty: bool, must_not_have: bool },
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UnitKind {
    Hero,
    Minion,
    Token,
}

impl Filter {
    pub fn range(min: Option<i32>, max: Option<i32>) -> Filter {
        Filter::Range {
            max,
            min,
            origin: None,
            origin_key: None,
            origin_hex_key: None,
            max_key: None,
            min_key: None,
            geometric: false,
        }
    }

    /// `RangeFilter(max_range=max)`: a até `max` casas de quem age.
    pub fn within(max: i32) -> Filter {
        Filter::range(None, Some(max))
    }

    /// `TeamFilter(relation="ENEMY")`.
    pub fn enemy() -> Filter {
        Filter::Team {
            relation: crate::combat::Relation::Enemy,
        }
    }

    /// `TeamFilter(relation="FRIENDLY")`.
    pub fn friendly() -> Filter {
        Filter::Team {
            relation: crate::combat::Relation::Friendly,
        }
    }

    /// `ObstacleFilter(is_obstacle=False)`: casa vazia.
    pub fn empty() -> Filter {
        Filter::Obstacle {
            is_obstacle: false,
            exclude: None,
            exclude_key: None,
        }
    }
}

pub enum Bound {
    Obstacle {
        is_obstacle: bool,
        exclude: Option<EntityId>,
    },
    Team(crate::combat::Relation),
    UnitType(UnitKind),
    Exclude(bool, Vec<Val>),
    Immunity,
    /// (origem, mín., máx.); sem origem, nada passa.
    Range(Option<(TileId, i32, Option<i32>)>),
    Reach(Vec<bool>),
    FastTravel(Option<(EntityId, TileId, u8, Vec<u8>)>, bool),
    Or(Vec<Bound>),
    /// Filtro sem preparo: o `bind` padrão do Python (`apply` por candidato).
    Apply(Filter),
}

fn is_illusion(st: &State, e: EntityId) -> bool {
    matches!(
        st.entities[e as usize].kind,
        crate::state::EntityKind::Token(crate::state::TokenType::Illusion)
    )
}

fn actor_entity(st: &State) -> Option<EntityId> {
    st.current_actor
}

fn ctx_entity(st: &State, k: Key) -> Option<EntityId> {
    match st.ctx.get(k) {
        Some(Val::Entity(e)) => Some(*e),
        Some(v) if v.truthy() => {
            not_ported!("chave de contexto {k} com valor {v:?} no lugar de entidade")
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
        matches!(self, Filter::Range { .. })
    }

    pub fn bind(&self, game: &Game, st: &State) -> Bound {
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
            Filter::Range {
                max,
                min,
                origin,
                origin_key,
                origin_hex_key,
                max_key,
                min_key,
                geometric,
            } => {
                if !*geometric && crate::active::topology_active(st) {
                    not_ported!("RangeFilter com topologia");
                }
                let max_r = ctx_int(st, *max_key).or(*max);
                let min_r = ctx_int(st, *min_key).or(*min).unwrap_or(i32::MIN);
                if origin_hex_key.is_some_and(|k| st.ctx.get(k).is_some()) {
                    not_ported!("RangeFilter com origin_hex_key");
                }
                let uid = origin
                    .or_else(|| origin_key.and_then(|k| ctx_entity(st, k)))
                    .or_else(|| actor_entity(st));
                Bound::Range(
                    uid.and_then(|u| st.pos[u as usize])
                        .map(|t| (t, min_r, max_r)),
                )
            }
            Filter::MovementPath {
                range,
                unit,
                pass_through,
            } => {
                let uid = unit.resolve(st);
                let mut reach = vec![false; game.board.tiles.len()];
                if let Some(start) = uid.and_then(|u| st.pos[u as usize]) {
                    for t in rules::find_reachable(game, st, start, *range, *pass_through, uid) {
                        reach[t as usize] = true;
                    }
                }
                Bound::Reach(reach)
            }
            Filter::FastTravelDestination {
                unit,
                require_zone_change,
            } => {
                let uid = unit.or_else(|| actor_entity(st));
                let origin = uid.and_then(|u| {
                    let crate::state::EntityKind::Hero(h) = st.entities[u as usize].kind else {
                        not_ported!("viagem rápida de quem não é herói");
                    };
                    if !rules::can_fast_travel(game, st, u) {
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
            Filter::Or(fs) => Bound::Or(fs.iter().map(|f| f.bind(game, st)).collect()),
            f => Bound::Apply(f.clone()),
        }
    }
}

impl Bound {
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
            Bound::Range(Some((origin, min, max))) => {
                let target = match c {
                    Cand::Tile(t) => Some(t),
                    Cand::Entity(e) => st.pos[e as usize],
                    _ => None,
                };
                let Some(target) = target else { return false };
                let d = game
                    .board
                    .tile(*origin)
                    .hex
                    .distance(game.board.tile(target).hex) as i32;
                d >= *min && max.is_none_or(|m| d <= m)
            }
            Bound::Team(relation) => {
                let (Some(actor), Cand::Entity(target)) = (actor_entity(st), c) else {
                    return false;
                };
                if is_illusion(st, target) {
                    not_ported!("TeamFilter com ilusão");
                }
                let (Some(at), Some(tt)) = (st.team_of(game, actor), st.team_of(game, target))
                else {
                    return false;
                };
                match relation {
                    crate::combat::Relation::SelfOnly => actor == target,
                    crate::combat::Relation::Friendly => at == tt && actor != target,
                    crate::combat::Relation::Enemy => at != tt,
                }
            }
            Bound::UnitType(k) => {
                let Cand::Entity(e) = c else { return false };
                match (k, st.entities[e as usize].kind) {
                    (UnitKind::Hero, crate::state::EntityKind::Hero(_)) => true,
                    (UnitKind::Minion, crate::state::EntityKind::Minion { .. }) => true,
                    (UnitKind::Token, crate::state::EntityKind::Token(_)) => true,
                    (UnitKind::Minion, crate::state::EntityKind::Token(_))
                        if is_illusion(st, e) =>
                    {
                        not_ported!("UnitTypeFilter com ilusão")
                    }
                    _ => false,
                }
            }
            Bound::Exclude(exclude_self, vals) => {
                let Cand::Entity(e) = c else { return true };
                if *exclude_self && st.current_actor == Some(e) {
                    return false;
                }
                !vals.iter().any(|v| match v {
                    Val::List(l) => l.contains(&Val::Entity(e)),
                    v => *v == Val::Entity(e),
                })
            }
            Bound::Immunity => {
                let Cand::Entity(e) = c else { return false };
                // Ficha: `is_immune_to_enemy_actions` só existe nas do Tali, que não foram portadas;
                // e nenhuma ficha cria ATTACK_IMMUNITY.
                if let crate::state::EntityKind::Token(_) = st.entities[e as usize].kind {
                    return true;
                }
                if crate::combat::is_immune_to_actor(game, st, e, st.current_actor) {
                    return false;
                }
                if st.ctx.some(Key::CurrentActionType)
                    == Some(&Val::Action(crate::data::Action::Attack))
                {
                    let actor = st.current_actor;
                    let basic = crate::combat::attack_is_basic(game, st, actor);
                    if crate::active::is_immune_to_attack(st, e, actor, basic) {
                        return false;
                    }
                }
                true
            }
            Bound::Reach(reach) => matches!(c, Cand::Tile(t) if reach[t as usize]),
            Bound::FastTravel(None, _) => false,
            Bound::FastTravel(Some((u, from, zone, safe)), require_zone_change) => {
                let Cand::Tile(t) = c else { return false };
                let Some(cz) = game.board.tile(t).zone else {
                    return false;
                };
                if !safe.contains(&cz) || (*require_zone_change && cz == *zone) {
                    return false;
                }
                let _ = (u, from);
                if crate::active::topology_active(st) {
                    not_ported!("FastTravelDestinationFilter com topologia");
                }
                if rules::is_obstacle_for_actor(game, st, t, Some(*u)) {
                    return false;
                }
                st.occupant[t as usize].is_none()
            }
            Bound::Or(bs) => bs.iter().any(|b| b.check(game, st, c)),
            Bound::Apply(f) => apply(f, game, st, c),
        }
    }
}

/// Topologia (`engine/topology.py`): sem restrição de topologia, tudo está conectado.
fn topology_guard(st: &State, what: &str) {
    if crate::active::topology_active(st) {
        not_ported!("topologia ({what})");
    }
}

/// A casa do candidato: a própria casa ou onde a unidade está.
fn cand_tile(st: &State, c: Cand) -> Option<TileId> {
    match c {
        Cand::Tile(t) => Some(t),
        Cand::Entity(e) => st.pos[e as usize],
        _ => None,
    }
}

/// `FilterCondition.apply` dos filtros sem preparo.
fn apply(f: &Filter, game: &Game, st: &State, c: Cand) -> bool {
    let hex = |t: TileId| game.board.tile(t).hex;
    match f {
        Filter::InStraightLine { origin } => {
            let Some(o) = origin.or(st.current_actor).and_then(|u| st.pos[u as usize]) else {
                return false;
            };
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            if !hex(o).is_straight_line(hex(t)) {
                return false;
            }
            topology_guard(st, "InStraightLineFilter");
            true
        }
        Filter::StraightLinePath { origin } => {
            let Cand::Tile(t) = c else { return false };
            let Some(o) = origin.or(st.current_actor).and_then(|u| st.pos[u as usize]) else {
                return false;
            };
            let Some(path) = hex(o).line_to(hex(t)) else {
                return false;
            };
            path[..path.len().saturating_sub(1)]
                .iter()
                .all(|h| match game.board.tile_at(*h) {
                    None => false,
                    Some(p) => {
                        !rules::is_obstacle_for_actor(game, st, p, *origin)
                            || rules::is_passable_token(st, p)
                    }
                })
        }
        Filter::ChargeAnchor => {
            let Some(o) = cand_tile(st, c) else {
                return false;
            };
            let team = Filter::Team {
                relation: crate::combat::Relation::Enemy,
            }
            .bind(game, st);
            let immunity = Filter::Immunity.bind(game, st);
            (0..st.entities.len() as EntityId).any(|e| {
                if matches!(
                    st.entities[e as usize].kind,
                    crate::state::EntityKind::Token(_)
                ) {
                    return false;
                }
                let Some(p) = st.pos[e as usize] else {
                    return false;
                };
                if hex(o).distance(hex(p)) > 1 {
                    return false;
                }
                topology_guard(st, "charge_anchor_filter");
                team.check(game, st, Cand::Entity(e)) && immunity.check(game, st, Cand::Entity(e))
            })
        }
        Filter::PlayedCard { action } => {
            let Cand::Entity(e) = c else { return false };
            let Some(h) = st.hero_of(e) else { return false };
            let hero = &st.heroes[h as usize];
            let slot = hero.played.get(st.turn as usize - 1).copied().flatten();
            slot.into_iter()
                .chain(hero.current)
                .any(|card| rules::current_primary(game, st, card) == Some(*action))
        }
        Filter::LineBehindTarget { target_key, length } => {
            let Some(target) = ctx_entity(st, *target_key).and_then(|e| st.pos[e as usize]) else {
                return false;
            };
            let Some(o) = st.current_actor.and_then(|a| st.pos[a as usize]) else {
                return false;
            };
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            let Some(dir) = hex(o).direction_to(hex(target)) else {
                return false;
            };
            if t == target || hex(target).direction_to(hex(t)) != Some(dir) {
                return false;
            }
            topology_guard(st, "LineBehindTargetFilter");
            hex(target).distance(hex(t)) as i32 <= *length
        }
        Filter::AdjacencyToContext { target_key } => {
            let Some(target) = ctx_entity(st, *target_key).and_then(|e| st.pos[e as usize]) else {
                return false;
            };
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            if hex(t).distance(hex(target)) != 1 {
                return false;
            }
            topology_guard(st, "AdjacencyToContextFilter");
            true
        }
        Filter::HasEmptyNeighbor => {
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            topology_guard(st, "HasEmptyNeighborFilter");
            game.board.neighbors[t as usize]
                .iter()
                .flatten()
                .any(|n| !rules::is_obstacle_for_actor(game, st, *n, st.current_actor))
        }
        Filter::CanBeMovedByActor => {
            let Cand::Entity(e) = c else { return false };
            st.current_actor.is_none_or(|a| {
                rules::can_be_displaced(game, st, e, a, crate::active::DisplacementType::Move)
            })
        }
        Filter::SpawnPoint { has_spawn_point } => match c {
            Cand::Tile(t) => game.board.tile(t).spawn.is_some() == *has_spawn_point,
            _ => false,
        },
        Filter::AdjacentSpawnPoint {
            is_empty,
            must_not_have,
        } => {
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            topology_guard(st, "AdjacentSpawnPointFilter");
            let has_adj = game.board.neighbors[t as usize].iter().flatten().any(|n| {
                game.board.tile(*n).spawn.is_some()
                    && (!*is_empty || !rules::is_obstacle_for_actor(game, st, *n, st.current_actor))
            });
            if *must_not_have { !has_adj } else { has_adj }
        }
        _ => unreachable!("filtro com preparo próprio"),
    }
}
