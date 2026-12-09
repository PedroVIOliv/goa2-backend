//! O que cada destinatário pode ver além da visão: o pedido de decisão, quem está sendo esperado
//! e os eventos (`goa2/server/visibility.py`).
//!
//! `events_for` filtra o JSON do evento como o Python (`events_for_viewer`): mexe só em
//! `metadata`, onde anula todo texto que seja o id de uma carta escondida do destinatário e, em
//! chaves com "card" ou "spell" no caminho, o nome de uma carta escondida; os `None` que sobram
//! saem das listas dessas chaves. `TOKEN_PLACED` de uma mina virada que o destinatário não pôs
//! anuncia só `token_type: "mine"`. `GUESSED_CARD_REVEALED` e `CARD_REVEALED` são revelações
//! públicas e passam inteiros.

use crate::data::CardState;
use crate::domain::state::{CardId, EntityKind, Game, State};
use crate::domain::view::Viewer;
use crate::engine::Player;
use serde_json::{Map, Value};
use std::cell::OnceCell;
use std::collections::HashSet;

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

/// `_card_visible_to`: `Some(true)` se o destinatário (`me`, `None` no espectador) vê a carta,
/// `Some(false)` se ela é segredo para ele, `None` se a carta não está em lugar nenhum. A ordem
/// dos testes é a de `_card_location`: o baralho do herói é o catálogo e só vale por último.
pub fn card_visible_to(game: &Game, st: &State, c: CardId, me: Option<u8>) -> Option<bool> {
    let owner = game.card_owner(c)?;
    let hs = &st.heroes[owner as usize];
    let hero = &game.heroes[owner as usize];
    let facedown = st.cards[c as usize].facedown;
    let own = me == Some(owner);
    if hs.hand.contains(&c) {
        return Some(own);
    }
    // A carta da vez e a segunda carta (Emmitt, Alternative Timelines) seguem a mesma regra:
    // o dono as vê, os outros só depois de viradas para cima.
    if hs.current == Some(c) || hs.extra == Some(c) {
        return Some(own || !facedown);
    }
    // Virada para baixo fora da mão é anônima até para o dono.
    if hs.played.contains(&Some(c)) || hs.discard.contains(&c) {
        return Some(!facedown);
    }
    if hero.ultimate == Some(c) {
        return Some(own || !facedown);
    }
    if hero.spells.contains(&c) {
        return match st.cards[c as usize].state {
            CardState::Spellbook => Some(own),
            CardState::OutsideSpellbook => Some(!facedown),
            _ => None,
        };
    }
    hero.deck.contains(&c).then_some(own)
}

/// O que o filtro sabe do destinatário: calcula a lista de nomes escondidos só se alguém pedir.
struct Filter<'a> {
    game: &'a Game,
    st: &'a State,
    me: Option<u8>,
    hidden_names: OnceCell<HashSet<&'a str>>,
}

impl<'a> Filter<'a> {
    /// `_hidden_card_names`: o nome de toda carta escondida do destinatário.
    fn hidden_names(&self) -> &HashSet<&'a str> {
        self.hidden_names.get_or_init(|| {
            (0..self.game.cards.len() as CardId)
                .filter(|&c| card_visible_to(self.game, self.st, c, self.me) == Some(false))
                .map(|c| self.game.cards[c as usize].name.as_str())
                .collect()
        })
    }

    /// `_sanitize_card_values`. `card_key`: algum pedaço do caminho da chave tem "card" ou
    /// "spell" (no Python o teste é no caminho inteiro, e os dois textos não têm ponto).
    fn sanitize(&self, value: &Value, card_key: bool) -> Value {
        match value {
            Value::Object(map) => map
                .iter()
                .map(|(k, v)| {
                    let key = card_key || k.contains("card") || k.contains("spell");
                    (k.clone(), self.sanitize(v, key))
                })
                .collect::<Map<_, _>>()
                .into(),
            Value::Array(list) => {
                let items = list.iter().map(|v| self.sanitize(v, card_key));
                if card_key {
                    items.filter(|v| !v.is_null()).collect()
                } else {
                    items.collect()
                }
            }
            Value::String(text) => {
                let hidden = self.game.card_by_id(text).is_some_and(|c| {
                    card_visible_to(self.game, self.st, c, self.me) == Some(false)
                }) || (card_key && self.hidden_names().contains(text.as_str()));
                if hidden { Value::Null } else { value.clone() }
            }
            _ => value.clone(),
        }
    }

    /// `_token_identity_visible` para a ficha de id `id`: só a mina virada esconde quem é, e só de
    /// quem não a pôs. Texto que não é de ficha (ou ficha que não é mina): visível.
    fn token_identity_visible(&self, id: &str) -> bool {
        let found = self.st.token_pool.iter().flatten().find(|&&e| {
            let ent = &self.st.entities[e as usize];
            matches!(ent.kind, EntityKind::Token(t) if t.is_mine())
                && self.game.entity_py_id(ent) == id
        });
        match found {
            Some(&e) => self.me.is_some() && self.st.entities[e as usize].owner == self.me,
            None => true,
        }
    }
}

/// `events_for_viewer`: os eventos sem o que o destinatário não pode ver. O visualizador de
/// administrador (`Viewer::All`) vê tudo.
pub fn events_for(game: &Game, st: &State, events: &[Value], viewer: Viewer) -> Vec<Value> {
    let me = match viewer {
        Viewer::All => return events.to_vec(),
        Viewer::Hero(h) => Some(h),
        Viewer::Spectator => None,
    };
    let filter = Filter {
        game,
        st,
        me,
        hidden_names: OnceCell::new(),
    };
    events
        .iter()
        .map(|event| {
            let kind = event
                .get("event_type")
                .and_then(Value::as_str)
                .unwrap_or("");
            if matches!(kind, "GUESSED_CARD_REVEALED" | "CARD_REVEALED") {
                return event.clone();
            }
            let mut event = event.clone();
            let metadata = filter.sanitize(event.get("metadata").unwrap_or(&Value::Null), false);
            let mut metadata = match metadata {
                Value::Object(m) => m,
                _ => Map::new(),
            };
            if kind == "TOKEN_PLACED"
                && let Some(target) = event.get("target_id").and_then(Value::as_str)
                && !filter.token_identity_visible(target)
            {
                metadata.insert("token_type".into(), Value::String("mine".into()));
            }
            if let Some(slot) = event.as_object_mut() {
                slot.insert("metadata".into(), Value::Object(metadata));
            }
            event
        })
        .collect()
}
