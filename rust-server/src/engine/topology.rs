//! Topologia: a conectividade dinâmica do tabuleiro (NebKher, Crack in Reality e Shift Reality).
//! Referência: `goa2/engine/topology.py`.
//!
//! Sem um efeito TOPOLOGY_SPLIT ou TOPOLOGY_ISOLATION todas as casas se enxergam e nada aqui
//! custa mais que a busca na lista de efeitos (`active::topology_active`). Com ele, a consulta
//! é DIRECIONAL: `origin` é quem age e `target` quem sofre; trocar os dois pode mudar a resposta
//! (no isolamento, quem conjurou alcança tudo, mas só a linha alcança quem conjurou).

use crate::domain::board::{Hex, TileId};
use crate::domain::state::{EntityId, Game, State};
use crate::engine::active::{self, ActiveEffect, EffectType};

/// `math.inf`: a distância entre casas desconectadas.
pub const INF: i32 = i32::MAX;

/// A região de uma casa em relação à linha da divisão: -1 abaixo, 0 na linha (a ponte), 1 acima.
fn region(h: Hex, e: &ActiveEffect) -> i8 {
    match e.split_axis {
        Some(axis) => (axis.of(h) - e.split_value).signum(),
        None => 0,
    }
}

/// `_check_split`: o lado de baixo e o de cima não se alcançam; a linha alcança os dois.
fn check_split(origin: Hex, target: Hex, e: &ActiveEffect) -> bool {
    region(origin, e) * region(target, e) >= 0
}

/// `_check_isolation`: a divisão mais a casa de quem conjurou, que só a linha alcança. A
/// restrição é de mão única: quem conjurou ignora o próprio efeito. A casa é a de agora de quem
/// conjurou (a âncora da conjuração só vale sem posição).
fn check_isolation(game: &Game, st: &State, origin: Hex, target: Hex, e: &ActiveEffect) -> bool {
    let isolated = st.pos[e.source as usize]
        .map(|t| game.board.tile(t).hex)
        .or(e.isolated_hex);
    if isolated == Some(origin) {
        return true;
    }
    if !check_split(origin, target, e) {
        return false;
    }
    if isolated == Some(target) {
        return region(origin, e) == 0;
    }
    true
}

/// `are_connected`: `origin` age sobre `target`? `unit_ids` são as unidades da consulta, além das
/// que estão nas duas casas: quem for imune ao dono do efeito o ignora.
#[inline(always)]
pub fn are_connected(
    game: &Game,
    st: &State,
    origin: Hex,
    target: Hex,
    unit_ids: &[EntityId],
) -> bool {
    !active::topology_active(st) || are_connected_slow(game, st, origin, target, unit_ids)
}

/// O caso com topologia de `are_connected`, fora do caminho quente.
#[inline(never)]
fn are_connected_slow(
    game: &Game,
    st: &State,
    origin: Hex,
    target: Hex,
    unit_ids: &[EntityId],
) -> bool {
    let mut ids: Vec<EntityId> = Vec::with_capacity(unit_ids.len() + 2);
    for &u in unit_ids {
        if !ids.contains(&u) {
            ids.push(u);
        }
    }
    for h in [origin, target] {
        if let Some(t) = game.board.tile_at(h)
            && let Some(o) = st.occupant[t as usize]
            && !ids.contains(&o)
        {
            ids.push(o);
        }
    }
    st.active_effects.iter().all(|e| {
        if !matches!(
            e.effect_type,
            EffectType::TopologySplit | EffectType::TopologyIsolation
        ) {
            return true;
        }
        if ids
            .iter()
            .any(|&u| active::unit_ignores_effect_due_to_immunity(game, st, e, u))
        {
            return true;
        }
        match e.effect_type {
            EffectType::TopologySplit => check_split(origin, target, e),
            _ => check_isolation(game, st, origin, target, e),
        }
    })
}

/// `are_connected` sem unidades: a topologia pública que o bot põe na rede
/// (`_public_topology` do projetor do Python tira os ocupantes das casas e passa `unit_ids=()`),
/// então ninguém é imune a nada e a consulta só olha os efeitos de topologia.
pub fn are_connected_neutral(game: &Game, st: &State, origin: Hex, target: Hex) -> bool {
    !active::topology_active(st)
        || st.active_effects.iter().all(|e| match e.effect_type {
            EffectType::TopologySplit => check_split(origin, target, e),
            EffectType::TopologyIsolation => check_isolation(game, st, origin, target, e),
            _ => true,
        })
}

/// `distance`: a distância geométrica se conectadas, senão `INF`.
pub fn distance(game: &Game, st: &State, origin: Hex, target: Hex, unit_ids: &[EntityId]) -> i32 {
    if are_connected(game, st, origin, target, unit_ids) {
        i32::from(origin.distance(target))
    } else {
        INF
    }
}

/// `are_adjacent`: ao lado e conectadas.
pub fn are_adjacent(game: &Game, st: &State, a: Hex, b: Hex, unit_ids: &[EntityId]) -> bool {
    a.distance(b) == 1 && are_connected(game, st, a, b, unit_ids)
}

/// `is_straight_line`: em linha reta e conectadas.
pub fn is_straight_line(
    game: &Game,
    st: &State,
    origin: Hex,
    target: Hex,
    unit_ids: &[EntityId],
) -> bool {
    origin.is_straight_line(target) && are_connected(game, st, origin, target, unit_ids)
}

/// `get_connected_neighbors`: os seis vizinhos geométricos que estão conectados (fora do mapa
/// também: a conta só olha as coordenadas), na ordem das direções.
pub fn connected_neighbors(game: &Game, st: &State, h: Hex, unit_ids: &[EntityId]) -> Vec<Hex> {
    (0..6)
        .map(|d| h.neighbor(d))
        .filter(|n| are_connected(game, st, h, *n, unit_ids))
        .collect()
}

/// Os vizinhos da casa `t` conectados a ela, na ordem das direções: `None` é a borda do mapa
/// (a casa vizinha não existe), que a conexão também testa porque só olha as coordenadas.
pub fn connected_slots(
    game: &Game,
    st: &State,
    t: TileId,
    unit_ids: &[EntityId],
) -> Vec<Option<TileId>> {
    let h = game.board.tile(t).hex;
    (0..6)
        .filter(|&d| are_connected(game, st, h, h.neighbor(d), unit_ids))
        .map(|d| game.board.neighbors[t as usize][d])
        .collect()
}

/// `get_connected_ring`: as casas (do mapa ou não) a exatamente `radius` de `center` que estão
/// conectadas a ele.
pub fn connected_ring(
    game: &Game,
    st: &State,
    center: Hex,
    radius: i8,
    unit_ids: &[EntityId],
) -> Vec<Hex> {
    let mut out = Vec::new();
    for dq in -radius..=radius {
        for dr in (-radius).max(-dq - radius)..=radius.min(-dq + radius) {
            let h = Hex::new(center.q + dq, center.r + dr);
            if h.distance(center) as i8 == radius && are_connected(game, st, center, h, unit_ids) {
                out.push(h);
            }
        }
    }
    out
}

/// Os vizinhos da casa `t` na ordem das direções (`None`: fora do mapa), só os conectados a ela
/// quando há topologia ativa. Sem topologia é a lista do tabuleiro, sem cópia.
pub fn neighbor_slots<'a>(
    game: &'a Game,
    st: &State,
    t: TileId,
) -> std::borrow::Cow<'a, [Option<TileId>]> {
    neighbor_slots_for(game, st, t, &[])
}

/// `neighbor_slots` com as unidades da consulta (quem é imune ao dono do efeito o ignora).
#[inline]
pub fn neighbor_slots_for<'a>(
    game: &'a Game,
    st: &State,
    t: TileId,
    unit_ids: &[EntityId],
) -> std::borrow::Cow<'a, [Option<TileId>]> {
    if active::topology_active(st) {
        std::borrow::Cow::Owned(connected_slots(game, st, t, unit_ids))
    } else {
        std::borrow::Cow::Borrowed(&game.board.neighbors[t as usize])
    }
}
