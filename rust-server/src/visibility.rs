//! O que cada destinatário pode ver além da visão: o pedido de decisão, quem está sendo esperado
//! e os eventos (`goa2/server/visibility.py`).
//!
//! **Parte PROVISÓRIA (fatia F1b).** `awaiting` e `request_for` já são os do Python. `events_for`
//! **não filtra nada ainda**: o filtro de carta escondida (seção 4.2 do desenho) é a fatia F1a, e
//! enquanto ela não chega o evento sai igual para todos. Quem implementar a F1a troca só o corpo
//! de `events_for` e mantém as assinaturas.

use crate::engine::Player;
use crate::state::{Game, State};
use crate::view::Viewer;
use serde_json::{Map, Value};

/// `awaiting_input_hero_ids`: quem o pedido em aberto espera. É público: vai a todos.
pub fn awaiting(game: &Game, st: &State) -> Vec<String> {
    let Some(request) = &st.request else {
        return Vec::new();
    };
    match request.player {
        Player::Hero(h) => vec![game.heroes[h as usize].id.clone()],
        Player::Team(t) => game
            .heroes
            .iter()
            .filter(|h| h.team == t)
            .map(|h| h.id.clone())
            .collect(),
        Player::Simultaneous => {
            let mut ids: Vec<String> = st
                .pending_upgrades
                .iter()
                .map(|(h, _)| game.heroes[*h as usize].id.clone())
                .collect();
            ids.sort();
            ids
        }
    }
}

/// `_can_answer_input`.
fn can_answer(game: &Game, player: Player, viewer: Viewer) -> bool {
    let Viewer::Hero(me) = viewer else {
        return false;
    };
    match player {
        Player::Simultaneous => true,
        Player::Hero(h) => h == me,
        Player::Team(t) => game.heroes[me as usize].team == t,
    }
}

/// `input_request_for_viewer`: o pedido (`request`, o `to_dict()` inteiro de
/// `Session::input_request`) só vai a quem pode responder. No pedido simultâneo (upgrade) cada um
/// recebe só a sua entrada de `players`, e quem não tem upgrade pendente não recebe nada.
pub fn request_for(game: &Game, st: &State, request: &Value, viewer: Viewer) -> Option<Value> {
    let player = st.request.as_ref()?.player;
    if !can_answer(game, player, viewer) {
        return None;
    }
    if player != Player::Simultaneous {
        return Some(request.clone());
    }
    let Viewer::Hero(me) = viewer else {
        return None;
    };
    let mut payload = request.clone();
    let Some(players) = payload.get_mut("players").and_then(Value::as_object_mut) else {
        return Some(payload);
    };
    let mine = players.remove(&game.heroes[me as usize].id)?;
    *players = Map::from_iter([(game.heroes[me as usize].id.clone(), mine)]);
    Some(payload)
}

/// `events_for_viewer`: os eventos sem o que o destinatário não pode ver. PROVISÓRIO: devolve
/// todos, sem filtro (veja o topo do arquivo).
pub fn events_for(_game: &Game, _st: &State, events: &[Value], _viewer: Viewer) -> Vec<Value> {
    events.to_vec()
}
