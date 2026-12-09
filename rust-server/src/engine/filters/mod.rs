//! Filtros de candidatos das seleções.
//!
//! Referência: `goa2/engine/filters_*.py`. Cada variante de `Filter` é uma classe `*Filter`
//! do Python, com o mesmo nome. `bind` prepara o filtro uma vez por seleção (como o `bind`
//! do Python) e `Bound::check` responde por candidato.
//!
//! O `apply` dos filtros sem preparo fica um arquivo por arquivo do Python: `hex`, `units`,
//! `geometry`, `cards` e `composite`. Aqui ficam a variante, o preparo e o teste por candidato
//! (`filters_base.py`).

use crate::domain::board::{Hex, TileId};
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

/// Um candidato de seleção.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Cand {
    Entity(EntityId),
    Tile(TileId),
    Card(CardId),
    Num(i64),
}

impl Cand {
    /// A unidade, se o candidato for uma.
    pub fn entity(self) -> Option<EntityId> {
        match self {
            Cand::Entity(e) => Some(e),
            _ => None,
        }
    }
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
    /// `InStraightLineFilter(origin_key=...)`: a origem é a unidade guardada no contexto (sem
    /// valor nela, quem age).
    InStraightLineFrom { origin_key: Key },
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
    /// `allowed_card_ids` do `SelectStep`: só estas cartas passam (outro candidato nunca).
    CardIn(Box<[CardId]>),
    /// `HasMarkerFilter` (`filters_units.py`): a unidade é a que tem o marcador.
    HasMarker(crate::domain::state::MarkerType),
    /// `HeroPieceFilter` (`filters_units.py`): uma peça do herói que age (menos a que age, com
    /// `exclude_acting`).
    HeroPiece { exclude_acting: bool },
    /// `CanRepeatFilter` (`filters_units.py`): a unidade pode repetir a ação (`can_repeat_action`).
    CanRepeat,
    /// `ContextIdsFilter` (`filters_units.py`): só as unidades da lista guardada no contexto
    /// (a foto de `SnapshotAdjacentHeroesStep`); sem lista, nenhuma passa.
    ContextIds { ids_key: Key },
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
    /// `CanBePlacedByActorFilter` (`filters_units.py`, Gydion): a prevenção de deslocamento não
    /// impede quem age de colocar o candidato em outro lugar.
    CanBePlacedByActor,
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
    /// `AdjacentToTokenFilter` (`filters_units.py`, NebKher): o candidato está ao lado de uma
    /// ficha do tipo que está a até `max_range` de quem age.
    AdjacentToToken {
        token_type: crate::domain::state::TokenType,
        max_range: i32,
    },
    /// `HasPreviousSlotCardFilter` (`filters_cards.py`, NebKher): o herói tem carta na vaga do
    /// turno anterior.
    HasPreviousSlotCard,
    /// `HasResolvedCardFilter` (`filters_cards.py`): o herói já resolveu uma carta neste turno.
    HasResolvedCard,
    /// `HasTurnStartPositionFilter` (`filters_units.py`): a unidade estava no tabuleiro na virada
    /// do turno.
    HasTurnStartPosition,
    /// `RemainedInPlaceFilter` (`filters_units.py`): a unidade está na casa em que estava na virada
    /// do turno.
    RemainedInPlace,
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
    /// `AdjacentToTerrainFilter` (`filters_hex.py`): o candidato (casa ou unidade) tem ou não
    /// (`is_adjacent`) terreno ao lado; a borda do mapa conta como terreno.
    AdjacentToTerrain { is_adjacent: bool },
    /// `TerrainFilter` (`filters_hex.py`): a casa é (ou não, `is_terrain=false`) terreno, contando
    /// o PETRIFY; candidato que não é casa passa só com `is_terrain`.
    Terrain { is_terrain: bool },
    /// `SpaceBehindEmptyFilter` (`filters_geometry.py`): a casa logo atrás do candidato, vista da
    /// origem (`origin_id`, `origin_key`, quem age), existe e não é obstáculo para a origem.
    SpaceBehindEmpty { origin: UnitRef },
    /// `ClearLineOfSightFilter` (`filters_geometry.py`): em linha reta da origem (`origin_id`,
    /// `origin_key`, quem age) e sem nada bloqueando as casas do meio.
    ClearLineOfSight {
        blocked_by_units: bool,
        blocked_by_terrain: bool,
        blocked_by_obstacles: bool,
        origin: UnitRef,
    },
    /// `SameDirectionFromOriginFilter` (`filters_geometry.py`): o candidato está, a partir da
    /// origem, na mesma direção (uma das 6) da casa de `reference_key`. A origem é a casa de
    /// `origin_hex_key` ou a unidade de `origin`.
    SameDirectionFromOrigin {
        origin: UnitRef,
        origin_hex_key: Option<Key>,
        reference_key: Key,
    },
    /// `FarthestEmptyAdjacentFilter` (`filters_geometry.py`): só as casas vazias ao lado da
    /// unidade de `anchor_key` que ficam mais longe da origem (`origin_id`, `origin_key`, quem
    /// age); empate passa todo. `occupied` são as chaves das casas já escolhidas do lote, que
    /// contam como ocupadas.
    FarthestEmptyAdjacent {
        origin: UnitRef,
        anchor_key: Key,
        occupied: &'static [Key],
    },
    /// `MaxEmptySpacesInLineFilter` (`filters_geometry.py`): a linha reta da origem até a casa
    /// atravessa no máximo `max_empty` casas vazias no meio (obstáculo para quem anda não conta).
    MaxEmptySpacesInLine { origin: UnitRef, max_empty: u8 },
    /// `HexBatchCompletableFilter` (`filters_hex.py`) de um lote de fichas: a casa só passa na
    /// vaga `slot` se as vagas que faltam ainda têm como ser preenchidas.
    BatchCompletable {
        batch: &'static markers::TokenBatch,
        slot: u8,
    },
    /// `TokenRemovalCompletableFilter` (`filters_hex.py`): a ficha só pode sair para liberar o
    /// estoque de um lote se, depois dela e das `remaining - 1` remoções que faltam, o lote ainda
    /// cabe.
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

/// O que o `Bound::Range` guarda: origem, mínimo, máximo, a unidade de origem (para a topologia) e se
/// a distância é a geométrica (sem topologia).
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
    /// Sem origem, nada passa.
    Range(Option<RangeBound>),
    /// As casas alcançáveis (sem repetição).
    Reach(Vec<TileId>),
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

    /// `all(f.apply(candidate, state, ctx) for f in filters)`: o candidato passa por todos os
    /// filtros, medidos de quem age (`State::current_actor`) e lidos do contexto de `st`. É a
    /// pergunta "esta unidade é um alvo válido destes filtros" fora de um `SelectStep`: o que um
    /// ataque faz com `target_filters`, ou a regra de mira de uma carta.
    pub fn all_pass(filters: &[Filter], game: &Game, st: &State, candidate: Cand) -> bool {
        filters
            .iter()
            .all(|f| f.bind(game, st).check(game, st, candidate))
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
                // A unidade de origem entra na consulta da topologia (só quando a origem é a
                // unidade, não a casa de `origin_hex_key`).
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
            } => {
                let uid = unit.or_else(|| actor_entity(st));
                let origin = uid.and_then(|u| {
                    let (crate::domain::state::EntityKind::Hero(h)
                    | crate::domain::state::EntityKind::HeroPiece { hero: h }) =
                        st.entities[u as usize].kind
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
    /// As casas que este filtro deixa passar, fora de ordem, quando as lista sem varrer o mapa
    /// (uma casa fora da lista não passa). `None`: o filtro não sabe, ou a lista não seria menor
    /// que varrer. Só vale para a seleção de casa (candidatos `Cand::Tile`).
    pub fn tiles(&self, game: &Game) -> Option<std::borrow::Cow<'_, [TileId]>> {
        use std::borrow::Cow;
        match self {
            // Emprestada: a lista do alcance é lida, e só a ordenação (mapa de mais de 1024 casas)
            // a copia.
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
                // Sem topologia tudo está conectado; `distance_mode="geometric"` não pergunta.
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
                // A ilusão conta como lacaio do time da equivalência enquanto o dono do efeito age.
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
                // Unidade ou casa (o Python compara `Hex` com o valor da chave); carta e
                // número passam.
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
                // Viagem rápida também respeita a topologia (a unidade entra na consulta).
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
        Filter::ChargeAnchor { .. } | Filter::CountMatch { .. } => composite::apply(f, game, st, c),
        _ => unreachable!("filtro com preparo próprio"),
    }
}
