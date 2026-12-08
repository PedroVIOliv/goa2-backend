//! As posições iniciais: mudar a casa de partida, pedir e responder troca de lugar.
//!
//! Referência: `goa2/engine/starting_positions.py`. Em R1T1, enquanto o herói não comprometeu
//! carta, ele pode mudar de casa ou trocar de lugar com um aliado; a visão dele lista as casas e
//! os aliados possíveis (`position_view`), e `apply_position` aplica a mudança, a mesma função do
//! jogo ao vivo e do refazer do log.
//!
//! Os **pedidos de troca pendentes** (`starting_position_requests`) são estado de tela, não decisão
//! de jogo: no Python ficam no `GameState`, aqui ficam na `Session` (fora do `State`, para o treino
//! não pagar nada) e chegam à visão por parâmetro. Só a troca aceita vai para o log
//! (`starting_position` com `swap_with`); o pedido em si não, e por isso não sobrevive a um
//! reinício nem a um rewind (o Python também o perde no rewind, que refaz do log).

use crate::domain::board::{Hex, SpawnKind, Team, ZoneId};
use crate::domain::state::{EntityId, EntityKind, Game, Phase, State};
use crate::domain::wire::hex_json;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fmt;

/// `eligible`: R1T1 em planejamento, o herói sem carta comprometida e com a peça no tabuleiro
/// (`len(get_piece_ids) == 1`: um override pode tirá-la; o herói de várias peças vale com uma só
/// no tabuleiro).
pub(crate) fn eligible(st: &State, hero: u8) -> bool {
    st.phase == Phase::Planning
        && st.round == 1
        && st.turn == 1
        && !st.pending_inputs.iter().any(|(h, _)| *h == hero)
        && start_piece(st, hero).is_some()
}

/// `_piece`: a única peça do herói no tabuleiro (ele mesmo, se tem uma só). O herói de várias
/// peças fica fora do caminho comum: só se olha as peças quando ele não está no tabuleiro.
fn start_piece(st: &State, hero: u8) -> Option<EntityId> {
    let me = st.hero_entity(hero);
    if st.pos[me as usize].is_some() {
        return Some(me);
    }
    single_piece(st, hero)
}

#[cold]
#[inline(never)]
fn single_piece(st: &State, hero: u8) -> Option<EntityId> {
    let mut on_board = (0..st.entities.len() as EntityId).filter(|&e| {
        matches!(st.entities[e as usize].kind, EntityKind::HeroPiece { hero: h } if h == hero)
            && st.pos[e as usize].is_some()
    });
    let first = on_board.next()?;
    on_board.next().is_none().then_some(first)
}

/// `_legal_arrangement`: a organização que sai de pôr cada entidade de `changes` na casa ao lado.
fn legal_arrangement(game: &Game, st: &State, hero: u8, changes: &[(EntityId, Hex)]) -> bool {
    let board = &game.board;
    let team = game.heroes[hero as usize].team;
    let spawns: BTreeSet<Hex> = board
        .spawn_points
        .iter()
        .filter(|sp| sp.kind == SpawnKind::Hero && sp.team == team)
        .map(|sp| sp.hex)
        .collect();
    let throne_zones: Vec<ZoneId> = board
        .lanes
        .iter()
        .filter_map(|lane| match team {
            Team::Red => lane.zones.first(),
            Team::Blue => lane.zones.last(),
        })
        .copied()
        .collect();
    let mut occupied: BTreeSet<Hex> = st
        .pos
        .iter()
        .enumerate()
        .filter(|(e, _)| !changes.iter().any(|(c, _)| *c as usize == *e))
        .filter_map(|(_, p)| p.map(|t| board.tile(t).hex))
        .collect();
    let dests: BTreeSet<Hex> = changes.iter().map(|(_, h)| *h).collect();
    if dests.len() != changes.len() {
        return false;
    }
    for dest in &dests {
        let Some(tile) = board.tile_at(*dest).map(|t| board.tile(t)) else {
            return false;
        };
        if tile.terrain || occupied.contains(dest) {
            return false;
        }
    }
    occupied.extend(dests.iter().copied());
    let free_spawn = spawns.iter().any(|s| !occupied.contains(s));
    for dest in &dests {
        if spawns.contains(dest) {
            continue;
        }
        let zone = board.tile_at(*dest).and_then(|t| board.tile(t).zone);
        let next_to_spawn = spawns
            .iter()
            .any(|s| (0..6).any(|d| s.neighbor(d) == *dest));
        if free_spawn || !zone.is_some_and(|z| throne_zones.contains(&z)) || !next_to_spawn {
            return false;
        }
    }
    // Sair de um nascimento não pode deixar um herói de excesso no trono com o nascimento livre.
    if free_spawn {
        for (h, g) in game.heroes.iter().enumerate() {
            if g.team != team {
                continue;
            }
            // `get_piece_ids`: as peças no tabuleiro (nenhuma, se o herói não está).
            for piece in st.piece_ids(game, h as u8) {
                let at = changes
                    .iter()
                    .find(|(e, _)| *e == piece)
                    .map(|(_, h)| *h)
                    .or_else(|| st.pos[piece as usize].map(|t| board.tile(t).hex));
                if !at.is_some_and(|p| spawns.contains(&p)) {
                    return false;
                }
            }
        }
    }
    true
}

/// `destinations`: as casas para onde o herói pode ir, em ordem de (q, r, s).
fn destinations(game: &Game, st: &State, hero: u8) -> Vec<Hex> {
    let board = &game.board;
    let team = game.heroes[hero as usize].team;
    let Some(piece) = start_piece(st, hero) else {
        return Vec::new();
    };
    let origin = st.pos[piece as usize].map(|t| board.tile(t).hex);
    let mut candidates = BTreeSet::new();
    for sp in &board.spawn_points {
        if sp.kind == SpawnKind::Hero && sp.team == team {
            candidates.insert(sp.hex);
            candidates.extend((0..6).map(|d| sp.hex.neighbor(d)));
        }
    }
    candidates
        .into_iter()
        .filter(|h| Some(*h) != origin && legal_arrangement(game, st, hero, &[(piece, *h)]))
        .collect()
}

/// `_swap_changes` sem levantar erro: a troca de lugar com `target` é possível?
fn can_swap(game: &Game, st: &State, hero: u8, target: u8) -> bool {
    if hero == target
        || game.heroes[hero as usize].team != game.heroes[target as usize].team
        || !eligible(st, hero)
        || !eligible(st, target)
    {
        return false;
    }
    let (Some(mine), Some(theirs)) = (start_piece(st, hero), start_piece(st, target)) else {
        return false;
    };
    let (Some(mine_at), Some(theirs_at)) = (st.pos[mine as usize], st.pos[theirs as usize]) else {
        return false;
    };
    let changes = [
        (mine, game.board.tile(theirs_at).hex),
        (theirs, game.board.tile(mine_at).hex),
    ];
    legal_arrangement(game, st, hero, &changes)
}

/// `position_view`: o que o herói vê das posições iniciais, ou `None` fora da janela. `requests`
/// são os pedidos de troca pendentes da mesa; saem os do herói (de quem pediu ou de quem foi
/// pedido), na ordem em que foram feitos.
pub fn position_view(game: &Game, st: &State, hero: u8, requests: &[SwapRequest]) -> Option<Value> {
    if !eligible(st, hero) {
        return None;
    }
    let team = game.heroes[hero as usize].team;
    let targets: Vec<&str> = game
        .heroes
        .iter()
        .enumerate()
        .filter(|(h, g)| g.team == team && can_swap(game, st, hero, *h as u8))
        .map(|(_, g)| g.id.as_str())
        .collect();
    let destinations: Vec<Value> = destinations(game, st, hero)
        .into_iter()
        .map(hex_json)
        .collect();
    let requests: Vec<Value> = requests
        .iter()
        .filter(|r| r.from == hero || r.to == hero)
        .map(|r| {
            json!({
                "id": id_hex(r.id),
                "from": game.heroes[r.from as usize].id,
                "to": game.heroes[r.to as usize].id,
            })
        })
        .collect();
    Some(json!({
        "destinations": destinations,
        "swap_targets": targets,
        "requests": requests,
    }))
}

/// O id de um pedido como o `uuid4().hex` do Python: 32 dígitos hexadecimais.
pub fn id_hex(id: u128) -> String {
    format!("{id:032x}")
}

/// Um pedido de troca de lugar pendente (`starting_position_requests[id] = {from, to}`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SwapRequest {
    pub id: u128,
    /// Quem pediu.
    pub from: u8,
    /// Quem foi pedido (só ele responde).
    pub to: u8,
}

/// Por que uma mudança de posição foi recusada. `Display` é o texto do Python.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PositionError {
    /// Fora de R1T1, ou o herói já confirmou carta (ou o herói não existe).
    NotEligible,
    /// Trocar com quem não é do mesmo time, ou consigo mesmo.
    NotTeammate,
    /// A troca deixaria o arranjo ilegal.
    InvalidSwap,
    /// Mover para a casa em que já está.
    SameSpace,
    /// A casa não é um nascimento do time nem um transbordo legal no trono.
    InvalidSpace,
    /// O pedido não existe mais, ou não foi feito a este herói.
    NoLongerAvailable,
}

impl fmt::Display for PositionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PositionError::NotEligible => {
                "Starting positions can only change during R1T1 planning with no committed card"
            }
            PositionError::NotTeammate => "Starting positions may only be swapped with a teammate",
            PositionError::InvalidSwap => "Invalid starting-position swap",
            PositionError::SameSpace => "Choose a different starting space",
            PositionError::InvalidSpace => {
                "Invalid starting space: use your team's spawn or legal throne overflow"
            }
            PositionError::NoLongerAvailable => "Starting-position request is no longer available",
        })
    }
}

impl std::error::Error for PositionError {}

/// `_swap_changes`: as duas peças trocam de casa; erro se algum dos dois não pode mudar, se não
/// são do mesmo time ou se o arranjo fica ilegal. A ordem é a do Python: elegibilidade dos dois,
/// depois time, depois arranjo.
fn swap_changes(
    game: &Game,
    st: &State,
    hero: u8,
    target: u8,
) -> Result<[(EntityId, Hex); 2], PositionError> {
    if !eligible(st, hero) || !eligible(st, target) {
        return Err(PositionError::NotEligible);
    }
    if hero == target || game.heroes[hero as usize].team != game.heroes[target as usize].team {
        return Err(PositionError::NotTeammate);
    }
    let (Some(mine), Some(theirs)) = (start_piece(st, hero), start_piece(st, target)) else {
        return Err(PositionError::InvalidSwap);
    };
    let (Some(mine_at), Some(theirs_at)) = (st.pos[mine as usize], st.pos[theirs as usize]) else {
        return Err(PositionError::InvalidSwap);
    };
    let changes = [
        (mine, game.board.tile(theirs_at).hex),
        (theirs, game.board.tile(mine_at).hex),
    ];
    if legal_arrangement(game, st, hero, &changes) {
        Ok(changes)
    } else {
        Err(PositionError::InvalidSwap)
    }
}

/// `apply_position`: uma mudança atômica, validada antes de levantar qualquer peça. É também a
/// que o refazer do log usa (`starting_position`). `swap_with` ganha de `destination`. Não mexe
/// nos pedidos pendentes: quem tem a lista (a `Session`) os limpa depois de uma mudança aceita.
pub fn apply_position(
    game: &Game,
    st: &mut State,
    hero: u8,
    destination: Option<Hex>,
    swap_with: Option<u8>,
) -> Result<(), PositionError> {
    if !eligible(st, hero) {
        return Err(PositionError::NotEligible);
    }
    let changes: Vec<(EntityId, Hex)> = match swap_with {
        Some(target) => swap_changes(game, st, hero, target)?.to_vec(),
        None => {
            let piece = start_piece(st, hero).ok_or(PositionError::NotEligible)?;
            let at = st.pos[piece as usize].map(|t| game.board.tile(t).hex);
            let Some(dest) = destination.filter(|d| Some(*d) != at) else {
                return Err(PositionError::SameSpace);
            };
            let changes = vec![(piece, dest)];
            if !legal_arrangement(game, st, hero, &changes) {
                return Err(PositionError::InvalidSpace);
            }
            changes
        }
    };
    // As casas já foram conferidas (estão no tabuleiro, livres): todas as peças saem e depois
    // todas entram, na ordem das mudanças, como o Python.
    let tiles: Vec<_> = changes
        .iter()
        .map(|(_, h)| game.board.tile_at(*h))
        .collect::<Option<_>>()
        .ok_or(PositionError::InvalidSpace)?;
    for (e, _) in &changes {
        st.remove(*e);
    }
    for ((e, _), t) in changes.iter().zip(tiles) {
        st.place(*e, t);
    }
    // `record_position_snapshot`: depois de mexer nas posições, o turno "começa" de novo.
    st.last_turn_positions = st.pos.clone();
    Ok(())
}

/// `request_swap`: confere a troca e **só então** limpa os pedidos do herói (um por quem pede) e
/// guarda o novo. Em erro nada muda. `target` é `None` para um id que não é herói da mesa (nunca
/// elegível).
pub fn request_swap(
    game: &Game,
    st: &State,
    requests: &mut Vec<SwapRequest>,
    hero: u8,
    target: Option<u8>,
    id: u128,
) -> Result<(), PositionError> {
    let Some(target) = target else {
        return Err(PositionError::NotEligible);
    };
    swap_changes(game, st, hero, target)?;
    clear_requests(requests, hero);
    requests.push(SwapRequest {
        id,
        from: hero,
        to: target,
    });
    Ok(())
}

/// `respond_swap`: devolve quem pediu quando a troca foi aceita (é ele quem vai para o log) ou
/// `None` quando foi recusada. Só o herói pedido responde. Aceitar aplica a troca (que o arranjo
/// pode recusar: o pedido fica) e limpa os pedidos dos dois.
pub fn respond_swap(
    game: &Game,
    st: &mut State,
    requests: &mut Vec<SwapRequest>,
    hero: u8,
    request_id: &str,
    accept: bool,
) -> Result<Option<u8>, PositionError> {
    let Some(at) = requests
        .iter()
        .position(|r| r.to == hero && id_hex(r.id) == request_id)
    else {
        return Err(PositionError::NoLongerAvailable);
    };
    if !accept {
        requests.remove(at);
        return Ok(None);
    }
    let from = requests[at].from;
    apply_position(game, st, from, None, Some(hero))?;
    clear_requests(requests, from);
    clear_requests(requests, hero);
    Ok(Some(from))
}

/// `clear_requests`: some com todo pedido em que o herói pediu ou foi pedido.
pub fn clear_requests(requests: &mut Vec<SwapRequest>, hero: u8) {
    requests.retain(|r| r.from != hero && r.to != hero);
}
