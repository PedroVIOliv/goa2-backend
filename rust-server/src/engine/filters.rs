//! Filtros de candidatos das seleções.
//!
//! Referência: `goa2/engine/filters_*.py`. Cada variante de `Filter` é uma classe `*Filter`
//! do Python, com o mesmo nome. `bind` prepara o filtro uma vez por seleção (como o `bind`
//! do Python) e `Bound::check` responde por candidato.

use crate::data::CardState;
use crate::domain::board::{Hex, TileId};
use crate::domain::state::{CardId, EntityId, EntityKind, Game, State};
use crate::engine::UnitRef;
use crate::engine::context::{Key, Val};
use crate::engine::rules;
use crate::engine::steps::CardContainer;
use crate::engine::steps::utility::Comparison;
use crate::not_ported;

/// Um candidato de seleção.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Cand {
    Entity(EntityId),
    Tile(TileId),
    Card(CardId),
    Num(i64),
}

/// `RangeFilter` (`filters_hex.py`): a distância até uma origem. Os padrões são os do Python:
/// sem limites, a partir de quem age.
#[derive(Clone, Debug, Default)]
pub struct RangeFilter {
    pub max: Option<i32>,
    pub min: Option<i32>,
    /// `origin_id`/`origin_key`.
    pub origin: UnitRef,
    pub origin_hex_key: Option<Key>,
    /// `max_range_key`/`min_range_key`: um número do contexto que, se existir, vale no lugar.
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
    /// `StraightLinePathFilter` (`filters_geometry.py`). `pass_through` é o
    /// `pass_through_obstacles`.
    StraightLinePath {
        origin: Option<EntityId>,
        /// `origin_key`: a unidade guardada no contexto (`origin_id` vale mais; sem nenhum, quem
        /// age).
        origin_key: Option<Key>,
        pass_through: bool,
    },
    /// `charge_anchor_filter(state)` (`filters_composite.py`) na versão de regras 12
    /// (`CHARGE_ANCHOR_IS_TARGETABLE`): `CountMatchFilter` de pelo menos uma unidade a até 1
    /// casa do candidato que passe em `TeamFilter(ENEMY)` e `ImmunityFilter` (e
    /// `UnitTypeFilter(HERO)` com `heroes_only`).
    ChargeAnchor { heroes_only: bool },
    /// `PlayedCardFilter` (`filters_cards.py`), só com `action_type`.
    PlayedCard { action: crate::data::Action },
    /// `HasMarkerFilter` (`filters_units.py`): a unidade é a que tem o marcador.
    HasMarker(crate::domain::state::MarkerType),
    /// `CoMoverValidHexFilter` (`filters_geometry.py`): a casa de destino da âncora, com o
    /// parceiro andando o mesmo tanto na mesma direção.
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
    /// `UnitOnSpawnPointFilter` (`filters_units.py`): a unidade está numa casa com ponto de
    /// nascimento (de qualquer tipo).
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
    /// `CountMatchFilter` (`filters_composite.py`): quantas unidades passam nos `sub_filters`
    /// medidos a partir do candidato. O sub-filtro que mede a distância até o candidato é o
    /// `RangeFilter` com `origin_hex_key: Some(Key::CmfOriginHex)` (`Filter::near_candidate`).
    CountMatch {
        sub_filters: Vec<Filter>,
        min_count: u8,
        max_count: Option<u8>,
        include_tokens: bool,
    },
    /// `CardsInContainerFilter` (`filters_cards.py`): heróis com tantas cartas na mão, no
    /// descarte ou jogadas.
    CardsInContainer {
        container: CardContainer,
        min_cards: Option<u8>,
        max_cards: Option<u8>,
        exclude_facedown: bool,
    },
    /// `AdjacencyFilter` (`filters_units.py`): ao lado de uma unidade com todas estas marcas
    /// (`target_tags`). É presença, não mira: o imune conta.
    Adjacency(&'static [Tag]),
    /// `HasUnresolvedCardFilter` (`filters_cards.py`).
    HasUnresolvedCard,
    /// `NotInStraightLineFilter` (`filters_geometry.py`).
    NotInStraightLine { origin: UnitRef },
    /// `RelativeDistanceFilter` (`filters_geometry.py`): a distância da origem ao candidato
    /// comparada (`operator`) com a distância da origem à unidade de `reference_key`.
    RelativeDistance {
        reference_key: Key,
        origin: UnitRef,
        operator: Comparison,
    },
    /// `BetweenHexesFilter` (`filters_geometry.py`): na linha reta entre duas casas do contexto,
    /// sem contar as pontas.
    BetweenHexes { from_hex_key: Key, to_hex_key: Key },
    /// `AdjacentToObstaclesFilter` (`filters_hex.py`): `min_count` ou mais das 6 casas vizinhas
    /// são obstáculos (terreno, unidade, ficha, ou a borda do mapa). A ultimate da Brynn faz todo
    /// herói inimigo passar.
    AdjacentToObstacles { min_count: u8 },
    /// `TokenTypeFilter` (`filters_units.py`): uma ficha deste tipo; `None`, de qualquer tipo.
    TokenType(Option<crate::domain::state::TokenType>),
    /// `MinionTypesFilter` (`filters_units.py`): um lacaio de um destes tipos.
    MinionTypes(&'static [crate::domain::board::MinionType]),
    /// `BattleZoneFilter` (`filters_hex.py`): casa de uma zona de batalha. Com a ultimate do
    /// Dodger (Tide of Darkness), toda casa conta para ele.
    BattleZone,
    /// `SpawnPointTeamFilter` (`filters_hex.py`): casa com nascimento de lacaio do time de quem
    /// age (`friendly`) ou do outro. Com a Tide of Darkness, toda casa sem terreno é nascimento
    /// amigo para o Dodger.
    SpawnPointTeam { friendly: bool },
    /// `HasStraightLineDestinationFilter` (`filters_geometry.py`): a unidade pode andar de
    /// `distance` a `max_distance` casas (sem ele, exatamente `distance`) em alguma linha reta
    /// e pousar numa casa livre.
    HasStraightLineDestination {
        distance: i32,
        max_distance: Option<i32>,
        pass_through: bool,
    },
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum UnitKind {
    Hero,
    Minion,
    Token,
}

/// As marcas do `AdjacencyFilter` (`target_tags`), relativas a quem age.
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

    /// `RangeFilter(max_range=max)`: a até `max` casas de quem age.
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

    /// `ObstacleFilter(is_obstacle=False)`: casa vazia.
    pub fn empty() -> Filter {
        Filter::Obstacle {
            is_obstacle: false,
            exclude: None,
            exclude_key: None,
        }
    }

    /// `RangeFilter(max_range=max, origin_hex_key=CountMatchFilter.ORIGIN_HEX_KEY)`: a até `max`
    /// casas do candidato de um `CountMatchFilter`.
    pub fn near_candidate(max: i32) -> Filter {
        Filter::Range(RangeFilter {
            max: Some(max),
            origin_hex_key: Some(Key::CmfOriginHex),
            ..Default::default()
        })
    }

    /// `CountMatchFilter(sub_filters=[...], min_count=n)`, com os padrões do Python.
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

pub enum Bound {
    Obstacle {
        is_obstacle: bool,
        exclude: Option<EntityId>,
    },
    Team(crate::engine::combat::Relation),
    UnitType(UnitKind),
    Exclude(bool, Vec<Val>),
    Immunity,
    /// (origem, mín., máx.); sem origem, nada passa.
    Range(Option<(Hex, i32, Option<i32>)>),
    Reach(Vec<bool>),
    FastTravel(Option<(EntityId, TileId, u8, Vec<u8>)>, bool),
    Or(Vec<Bound>),
    And(Vec<Bound>),
    /// Filtro sem preparo: o `bind` padrão do Python (`apply` por candidato).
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
        matches!(self, Filter::Range(_))
    }

    pub fn bind(&self, game: &Game, st: &State) -> Bound {
        self.bind_at(game, st, None)
    }

    /// `bind` dentro de um `CountMatchFilter`: `cmf_origin` é a casa do candidato dele, que o
    /// Python publica no contexto em `_cmf_origin_hex` enquanto conta.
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
                if !r.geometric && crate::engine::active::topology_active(st) {
                    not_ported!("RangeFilter com topologia");
                }
                let max_r = ctx_int(st, r.max_key).or(r.max);
                let min_r = ctx_int(st, r.min_key).or(r.min).unwrap_or(i32::MIN);
                // A origem, por prioridade: a casa de `origin_hex_key`; senão a unidade
                // (`origin_id`, `origin_key`, quem age).
                let from_hex = match r.origin_hex_key {
                    Some(Key::CmfOriginHex) => cmf_origin,
                    Some(k) => match st.ctx.get(k) {
                        Some(Val::Hex(h)) => Some(*h),
                        _ => None,
                    },
                    None => None,
                };
                let origin = from_hex.or_else(|| {
                    let unit = r.origin.resolve(st)?;
                    Some(game.board.tile(st.pos[unit as usize]?).hex)
                });
                Bound::Range(origin.map(|h| (h, min_r, max_r)))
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
                    let crate::domain::state::EntityKind::Hero(h) = st.entities[u as usize].kind
                    else {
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
                let d = origin.distance(game.board.tile(target).hex) as i32;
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
                    crate::engine::combat::Relation::SelfOnly => actor == target,
                    crate::engine::combat::Relation::Friendly => at == tt && actor != target,
                    crate::engine::combat::Relation::Enemy => at != tt,
                }
            }
            Bound::UnitType(k) => {
                let Cand::Entity(e) = c else { return false };
                match (k, st.entities[e as usize].kind) {
                    (UnitKind::Hero, crate::domain::state::EntityKind::Hero(_)) => true,
                    (UnitKind::Minion, crate::domain::state::EntityKind::Minion { .. }) => true,
                    (UnitKind::Token, crate::domain::state::EntityKind::Token(_)) => true,
                    (UnitKind::Minion, crate::domain::state::EntityKind::Token(_))
                        if is_illusion(st, e) =>
                    {
                        not_ported!("UnitTypeFilter com ilusão")
                    }
                    _ => false,
                }
            }
            Bound::Exclude(exclude_self, vals) => {
                // Unidade ou casa (o Python compara `Hex` com o valor da chave); carta e
                // número passam.
                let candidate = match c {
                    Cand::Entity(e) => {
                        if *exclude_self && st.current_actor == Some(e) {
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
                // Ficha: só a imune a ações inimigas (`is_immune_to_enemy_actions`) sai, e só
                // para quem é de outro time que o dono. Nenhuma ficha cria ATTACK_IMMUNITY.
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
                    let basic = crate::engine::combat::attack_is_basic(game, st, actor);
                    if crate::engine::active::is_immune_to_attack(st, e, actor, basic) {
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
                if crate::engine::active::topology_active(st) {
                    not_ported!("FastTravelDestinationFilter com topologia");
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

/// Topologia (`engine/topology.py`): sem restrição de topologia, tudo está conectado.
fn topology_guard(st: &State, what: &str) {
    if crate::engine::active::topology_active(st) {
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
        Filter::StraightLinePath {
            origin,
            origin_key,
            pass_through,
        } => {
            let Cand::Tile(t) = c else { return false };
            // `origin_id`, depois `origin_key`, depois quem age; a unidade de origem também é
            // quem o Python passa como ator na checagem de obstáculos.
            let origin = origin
                .or_else(|| origin_key.and_then(|k| st.ctx.entity(k)))
                .or(st.current_actor);
            let Some(o) = origin.and_then(|u| st.pos[u as usize]) else {
                return false;
            };
            let Some(path) = hex(o).line_to(hex(t)) else {
                return false;
            };
            // As casas do meio têm de existir; atravessando obstáculos, é só isso.
            path[..path.len().saturating_sub(1)]
                .iter()
                .all(|h| match game.board.tile_at(*h) {
                    None => false,
                    Some(p) => {
                        *pass_through
                            || !rules::is_obstacle_for_actor(game, st, p, origin)
                            || rules::is_passable_token(st, p)
                    }
                })
        }
        Filter::ChargeAnchor { heroes_only } => {
            let Some(o) = cand_tile(st, c) else {
                return false;
            };
            let team = Filter::Team {
                relation: crate::engine::combat::Relation::Enemy,
            }
            .bind(game, st);
            let immunity = Filter::Immunity.bind(game, st);
            (0..st.entities.len() as EntityId).any(|e| {
                if matches!(
                    st.entities[e as usize].kind,
                    crate::domain::state::EntityKind::Token(_)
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
                (!*heroes_only || st.hero_of(e).is_some())
                    && team.check(game, st, Cand::Entity(e))
                    && immunity.check(game, st, Cand::Entity(e))
            })
        }
        Filter::CoMoverValidHex {
            anchor_key,
            partner_key,
            ignore_path_obstacles,
        } => {
            let Cand::Tile(c) = c else { return false };
            let (Some(a), Some(p)) = (st.ctx.entity(*anchor_key), st.ctx.entity(*partner_key))
            else {
                return false;
            };
            let (Some(at), Some(pt)) = (st.pos[a as usize], st.pos[p as usize]) else {
                return false;
            };
            let hex = |t: TileId| game.board.tile(t).hex;
            let (ah, ph, ch) = (hex(at), hex(pt), hex(c));
            if at == pt || ch == ah || !ah.is_straight_line(ch) {
                return false;
            }
            topology_guard(st, "CoMoverValidHexFilter");
            let pd = Hex::new(
                ph.q.wrapping_add(ch.q.wrapping_sub(ah.q)),
                ph.r.wrapping_add(ch.r.wrapping_sub(ah.r)),
            );
            let actor = st.current_actor;
            // `_landing_ok`: no tabuleiro, sem outro ocupante, não terreno e, vazia, não obstáculo.
            let landing_ok = |t: Option<TileId>| {
                t.is_some_and(|t| match st.occupant[t as usize] {
                    Some(o) if o != a && o != p => false,
                    occupant => {
                        !rules::is_terrain_hex(game, st, t)
                            && (occupant.is_some()
                                || !rules::is_obstacle_for_actor(game, st, t, actor))
                    }
                })
            };
            // `_path_clear`: as casas do caminho (sem a última) livres, contando a casa de onde
            // o outro sai como vazia; mina deixa passar unidade, não ficha.
            let path_clear = |from: Hex, to: Hex, moved: EntityId, other: EntityId| {
                let Some(path) = from.line_to(to) else {
                    return false;
                };
                let moved_is_token = matches!(
                    st.entities[moved as usize].kind,
                    crate::domain::state::EntityKind::Token(_)
                );
                path[..path.len().saturating_sub(1)]
                    .iter()
                    .all(|h| match game.board.tile_at(*h) {
                        None => false,
                        Some(t) => {
                            st.occupant[t as usize] == Some(other)
                                || !rules::is_obstacle_for_actor(game, st, t, actor)
                                || (!moved_is_token && rules::is_passable_token(st, t))
                        }
                    })
            };
            landing_ok(Some(c))
                && landing_ok(game.board.tile_at(pd))
                && (*ignore_path_obstacles
                    || (path_clear(ah, ch, a, p) && path_clear(ph, pd, p, a)))
        }
        Filter::HasMarker(m) => {
            matches!(c, Cand::Entity(e) if st.markers[*m as usize].is_some_and(|x| x.target == e))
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
                rules::can_be_displaced(
                    game,
                    st,
                    e,
                    a,
                    crate::engine::active::DisplacementType::Move,
                )
            })
        }
        Filter::UnitOnSpawnPoint => match c {
            Cand::Entity(e) => {
                st.pos[e as usize].is_some_and(|t| game.board.tile(t).spawn.is_some())
            }
            _ => false,
        },
        Filter::SpawnPoint {
            has_spawn_point,
            minion_only,
        } => match c {
            Cand::Tile(t) => spawn_counts(game, t, *minion_only) == *has_spawn_point,
            _ => false,
        },
        Filter::AdjacentSpawnPoint {
            is_empty,
            must_not_have,
            battle_zone_only,
            minion_only,
        } => {
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            topology_guard(st, "AdjacentSpawnPointFilter");
            let has_adj = game.board.neighbors[t as usize].iter().flatten().any(|n| {
                // "a Zona de Batalha" vale como "uma" em mapa de várias faixas.
                let in_battle = || {
                    actor_has_tide_of_darkness(game, st)
                        || game
                            .board
                            .tile(*n)
                            .zone
                            .is_some_and(|z| st.battle_zones.contains(&z))
                };
                spawn_counts(game, *n, *minion_only)
                    && (!*battle_zone_only || in_battle())
                    && (!*is_empty || !rules::is_obstacle_for_actor(game, st, *n, st.current_actor))
            });
            if *must_not_have { !has_adj } else { has_adj }
        }
        Filter::CountMatch {
            sub_filters,
            min_count,
            max_count,
            include_tokens,
        } => {
            let Some(origin) = cand_tile(st, c) else {
                return false;
            };
            // Os sub-filtros medem a partir da casa do candidato: um preparo por candidato.
            let bound: Vec<Bound> = sub_filters
                .iter()
                .map(|f| f.bind_at(game, st, Some(hex(origin))))
                .collect();
            let count = (0..st.entities.len() as EntityId)
                .filter(|e| st.pos[*e as usize].is_some())
                .filter(|e| {
                    *include_tokens
                        || !matches!(st.entities[*e as usize].kind, EntityKind::Token(_))
                })
                .filter(|e| bound.iter().all(|b| b.check(game, st, Cand::Entity(*e))))
                .count();
            count >= *min_count as usize && max_count.is_none_or(|m| count <= m as usize)
        }
        Filter::CardsInContainer {
            container,
            min_cards,
            max_cards,
            exclude_facedown,
        } => {
            let Cand::Entity(e) = c else { return false };
            let Some(h) = st.hero_of(e) else { return false };
            let hero = &st.heroes[h as usize];
            let cards: Vec<CardId> = match container {
                CardContainer::Hand => hero.hand.clone(),
                CardContainer::Discard => hero.discard.clone(),
                CardContainer::Played => hero.played.iter().flatten().copied().collect(),
                CardContainer::Deck => not_ported!("CardsInContainerFilter do baralho"),
            };
            let count = cards
                .iter()
                .filter(|c| !(*exclude_facedown && st.cards[**c as usize].facedown))
                .count();
            min_cards.is_none_or(|m| count >= m as usize)
                && max_cards.is_none_or(|m| count <= m as usize)
        }
        Filter::Adjacency(tags) => {
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            let Some(actor) = st.current_actor else {
                return false;
            };
            topology_guard(st, "AdjacencyFilter");
            let actor_team = st.team_of(game, actor);
            game.board.neighbors[t as usize].iter().flatten().any(|n| {
                let Some(occupant) = st.occupant[*n as usize] else {
                    return false;
                };
                let team = st.team_of(game, occupant);
                let teams = team.is_some() && actor_team.is_some();
                tags.iter().all(|tag| match tag {
                    Tag::Friendly => teams && team == actor_team && occupant != actor,
                    Tag::Enemy => teams && team != actor_team,
                    Tag::Hero => matches!(st.entities[occupant as usize].kind, EntityKind::Hero(_)),
                    Tag::Minion => matches!(
                        st.entities[occupant as usize].kind,
                        EntityKind::Minion { .. }
                    ),
                })
            })
        }
        Filter::HasUnresolvedCard => {
            let Cand::Entity(e) = c else { return false };
            st.hero_of(e)
                .and_then(|h| st.heroes[h as usize].current)
                .is_some_and(|card| st.cards[card as usize].state == CardState::Unresolved)
        }
        Filter::NotInStraightLine { origin } => {
            let Some(o) = origin.resolve(st).and_then(|u| st.pos[u as usize]) else {
                return false;
            };
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            topology_guard(st, "NotInStraightLineFilter");
            !hex(o).is_straight_line(hex(t))
        }
        Filter::RelativeDistance {
            reference_key,
            origin,
            operator,
        } => {
            let Some(o) = origin.resolve(st).and_then(|u| st.pos[u as usize]) else {
                return false;
            };
            let Some(reference) = ctx_entity(st, *reference_key).and_then(|e| st.pos[e as usize])
            else {
                return false;
            };
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            topology_guard(st, "RelativeDistanceFilter");
            let (new, current) = (hex(o).distance(hex(t)), hex(o).distance(hex(reference)));
            operator.holds(new as i64, current as i64)
        }
        Filter::BetweenHexes {
            from_hex_key,
            to_hex_key,
        } => {
            let ctx_hex = |k: Key| match st.ctx.get(k) {
                Some(Val::Hex(h)) => Some(*h),
                _ => None,
            };
            let (Some(from), Some(to)) = (ctx_hex(*from_hex_key), ctx_hex(*to_hex_key)) else {
                return false;
            };
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            // `line_to` vai até a casa de chegada, que não conta; fora de linha reta, nada passa.
            from != to
                && from
                    .line_to(to)
                    .is_some_and(|path| path[..path.len() - 1].contains(&hex(t)))
        }
        Filter::AdjacentToObstacles { min_count } => {
            let Some(t) = cand_tile(st, c) else {
                return false;
            };
            if let Cand::Entity(e) = c
                && over_the_top_applies(game, st, e)
            {
                return true;
            }
            topology_guard(st, "AdjacentToObstaclesFilter");
            // A casa fora do mapa é a borda, que conta como obstáculo.
            let count = game.board.neighbors[t as usize]
                .iter()
                .filter(|n| {
                    n.is_none_or(|n| rules::is_obstacle_for_actor(game, st, n, st.current_actor))
                })
                .count();
            count >= *min_count as usize
        }
        Filter::TokenType(token_type) => {
            let Cand::Entity(e) = c else { return false };
            match st.entities[e as usize].kind {
                EntityKind::Token(t) => token_type.is_none_or(|want| want == t),
                _ => false,
            }
        }
        Filter::MinionTypes(types) => {
            let Cand::Entity(e) = c else { return false };
            match st.entities[e as usize].kind {
                EntityKind::Minion { kind, .. } => types.contains(&kind),
                // A ilusão conta como lacaio corpo a corpo com ILLUSION_MINION_EQUIVALENCE.
                EntityKind::Token(crate::domain::state::TokenType::Illusion)
                    if types.contains(&crate::domain::board::MinionType::Melee) =>
                {
                    not_ported!("MinionTypesFilter com ilusão")
                }
                _ => false,
            }
        }
        Filter::BattleZone => {
            let Cand::Tile(t) = c else { return false };
            actor_has_tide_of_darkness(game, st)
                || game
                    .board
                    .tile(t)
                    .zone
                    .is_some_and(|z| st.battle_zones.contains(&z))
        }
        Filter::SpawnPointTeam { friendly } => {
            let Cand::Tile(t) = c else { return false };
            let tile = game.board.tile(t);
            if actor_has_tide_of_darkness(game, st) {
                return *friendly && !tile.terrain;
            }
            let Some(sp) = tile.spawn.map(|i| game.board.spawn_points[i as usize]) else {
                return false;
            };
            if !matches!(sp.kind, crate::domain::board::SpawnKind::Minion(_)) {
                return false;
            }
            let Some(team) = st.current_actor.and_then(|a| st.team_of(game, a)) else {
                return false;
            };
            (sp.team == team) == *friendly
        }
        Filter::HasStraightLineDestination {
            distance,
            max_distance,
            pass_through,
        } => {
            let Cand::Entity(e) = c else { return false };
            let Some(origin) = st.pos[e as usize] else {
                return false;
            };
            topology_guard(st, "HasStraightLineDestinationFilter");
            let path_clear = Filter::StraightLinePath {
                origin: Some(e),
                origin_key: None,
                pass_through: *pass_through,
            };
            (0..6).any(|dir| {
                let mut h = hex(origin);
                for step in 1..=max_distance.unwrap_or(*distance) {
                    h = h.neighbor(dir);
                    // Fora do mapa, o resto do raio também não existe.
                    let Some(dest) = game.board.tile_at(h) else {
                        return false;
                    };
                    if step < *distance {
                        continue;
                    }
                    if !apply(&path_clear, game, st, Cand::Tile(dest)) {
                        return false;
                    }
                    if !rules::is_obstacle_for_actor(game, st, dest, st.current_actor) {
                        return true;
                    }
                }
                false
            })
        }
        _ => unreachable!("filtro com preparo próprio"),
    }
}

/// `_has_tide_of_darkness` (`scripts/dodger_effects.py`): o herói tem a ultimate do Dodger no
/// nível 8. Vale "enquanto ele faz uma ação": toda casa conta como zona de batalha e como
/// nascimento de lacaio amigo.
pub fn has_tide_of_darkness(game: &Game, st: &State, hero: u8) -> bool {
    st.heroes[hero as usize].level >= 8
        && game.heroes[hero as usize]
            .ultimate
            .is_some_and(|u| game.cards[u as usize].effect_id == "tide_of_darkness")
}

/// `_count_empty_spawn_points` (`scripts/dodger_effects.py`): os pontos de nascimento vazios (só de
/// lacaio, com `minion_only`) de uma zona de batalha a `radius` do herói. Com a Tide of Darkness
/// toda casa sem obstáculo conta.
pub fn count_empty_spawn_points(
    game: &Game,
    st: &State,
    hero: u8,
    radius: i32,
    minion_only: bool,
) -> i32 {
    let me = st.hero_entity(hero);
    let Some(from) = st.pos[me as usize] else {
        return 0;
    };
    let tide = has_tide_of_darkness(game, st, hero);
    if st.battle_zones.is_empty() && !tide {
        return 0;
    }
    topology_guard(st, "TopologyService.distance");
    let from = game.board.tile(from).hex;
    let mut count = 0;
    for t in 0..game.board.tiles.len() as TileId {
        let tile = game.board.tile(t);
        if !tide
            && (!spawn_counts(game, t, minion_only)
                || !tile.zone.is_some_and(|z| st.battle_zones.contains(&z)))
        {
            continue;
        }
        if tile.terrain
            || st.occupant[t as usize].is_some()
            || tile.hex.distance(from) as i32 > radius
        {
            continue;
        }
        if !rules::is_obstacle_for_actor(game, st, t, Some(me)) {
            count += 1;
        }
    }
    count
}

/// A casa tem ponto de nascimento (só de lacaio, com `minion_only`).
fn spawn_counts(game: &Game, t: TileId, minion_only: bool) -> bool {
    game.board.tile(t).spawn.is_some_and(|i| {
        !minion_only
            || matches!(
                game.board.spawn_points[i as usize].kind,
                crate::domain::board::SpawnKind::Minion(_)
            )
    })
}

/// `_actor_has_tide_of_darkness`: a forma dos filtros, sobre quem age.
fn actor_has_tide_of_darkness(game: &Game, st: &State) -> bool {
    st.current_actor
        .and_then(|a| st.hero_of(a))
        .is_some_and(|h| has_tide_of_darkness(game, st, h))
}

/// `AdjacentToObstaclesFilter._over_the_top_applies`: com a ultimate Over the Top virada para
/// cima (nível 8), quem age trata todo herói inimigo como ao lado de 3 obstáculos.
fn over_the_top_applies(game: &Game, st: &State, target: EntityId) -> bool {
    let Some(h) = st.current_actor.and_then(|a| st.hero_of(a)) else {
        return false;
    };
    if st.heroes[h as usize].level < 8 {
        return false;
    }
    let Some(ult) = game.heroes[h as usize].ultimate else {
        return false;
    };
    if st.cards[ult as usize].facedown || game.cards[ult as usize].effect_id != "over_the_top" {
        return false;
    }
    st.hero_of(target).is_some() && st.team_of(game, target) != st.team_of(game, st.hero_entity(h))
}
