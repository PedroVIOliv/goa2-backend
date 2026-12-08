//! As posições iniciais: a parte que a visão mostra (`position_view` do Python).
//!
//! Referência: `goa2/engine/starting_positions.py`. Em R1T1, enquanto o herói não comprometeu
//! carta, ele pode mudar de casa ou trocar de lugar com um aliado; a visão dele lista as casas e
//! os aliados possíveis. Aqui só existe o que a visão lê (`position_view`, `eligible`,
//! `destinations`, a checagem de arranjo legal). Aplicar a mudança, pedir e responder troca
//! (`apply_position`, `request_swap`, `respond_swap`) é a fatia F11, que também traz os pedidos de
//! troca pendentes: eles são estado do servidor e não existem no `State`, então `requests` sai
//! sempre vazio.

use crate::domain::board::{Hex, SpawnKind, Team, ZoneId};
use crate::domain::state::{EntityId, Game, Phase, State};
use crate::domain::wire::hex_json;
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// `eligible`: R1T1 em planejamento, o herói sem carta comprometida. Os heróis de uma peça só
/// (os de várias peças não existem no motor ainda).
fn eligible(st: &State, hero: u8) -> bool {
    st.phase == Phase::Planning
        && st.round == 1
        && st.turn == 1
        && !st.pending_inputs.iter().any(|(h, _)| *h == hero)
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
            let piece = st.hero_entity(h as u8);
            let at = changes
                .iter()
                .find(|(e, _)| *e == piece)
                .map(|(_, h)| *h)
                .or_else(|| st.hero_pos(h as u8).map(|t| board.tile(t).hex));
            if !at.is_some_and(|p| spawns.contains(&p)) {
                return false;
            }
        }
    }
    true
}

/// `destinations`: as casas para onde o herói pode ir, em ordem de (q, r, s).
fn destinations(game: &Game, st: &State, hero: u8) -> Vec<Hex> {
    let board = &game.board;
    let team = game.heroes[hero as usize].team;
    let piece = st.hero_entity(hero);
    let origin = st.hero_pos(hero).map(|t| board.tile(t).hex);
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
    let (Some(mine), Some(theirs)) = (st.hero_pos(hero), st.hero_pos(target)) else {
        return false;
    };
    let changes = [
        (st.hero_entity(hero), game.board.tile(theirs).hex),
        (st.hero_entity(target), game.board.tile(mine).hex),
    ];
    legal_arrangement(game, st, hero, &changes)
}

/// `position_view`: o que o herói vê das posições iniciais, ou `None` fora da janela.
pub fn position_view(game: &Game, st: &State, hero: u8) -> Option<Value> {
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
    Some(json!({
        "destinations": destinations,
        "swap_targets": targets,
        "requests": [],
    }))
}
