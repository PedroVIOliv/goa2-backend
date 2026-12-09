//! Um cliente que joga uma partida inteira por `Live::handle`, sem rede: quem joga agora e a
//! mensagem que mandaria, com as escolhas sorteadas por uma semente (como
//! `tools/servidor/jogar_ate_o_fim.py`). Incluído com `#[path]` por `tests/send.rs` e por
//! `examples/envio.rs`.
#![allow(dead_code)]

use goa2::domain::state::Phase;
use goa2::engine::phases::planning_open_for_second_card;
use goa2_server::live::Live;
use serde_json::{Value, json};

/// xorshift64*.
pub struct Rng(pub u64);

impl Rng {
    pub fn from_seed(seed: u64) -> Rng {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
}

/// Uma opção sorteada do pedido.
fn pick(req: &Value, hero_id: &str, rng: &mut Rng) -> Option<Value> {
    let one = |v: &Value, rng: &mut Rng| -> Option<Value> {
        let a = v.as_array()?;
        (!a.is_empty()).then(|| a[rng.below(a.len())].clone())
    };
    Some(match req["type"].as_str()? {
        "SELECT_UNIT" | "SELECT_UNIT_OR_TOKEN" | "SELECT_CARD" | "SELECT_HEX" => {
            one(&req["valid_options"], rng)?
        }
        // O frontend responde com o `id` da opção, que é texto (`OptionPicker.tsx`, `PickerDock.tsx`):
        // `"2"` e não `2`. O motor aceita os dois; o sorteador joga como o frontend.
        "SELECT_NUMBER" => match one(&req["valid_options"], rng)? {
            Value::Number(n) => Value::String(n.to_string()),
            other => other,
        },
        "CHOOSE_ACTION" | "SELECT_OPTION" | "SELECT_CARD_OR_PASS" => {
            one(&req["options"], rng)?["id"].clone()
        }
        "CONFIRM_PASSIVE" => one(&req["options"], rng)?,
        "CHOOSE_ACTOR" => one(&req["player_ids"], rng)?,
        "CHOOSE_RESPAWN" => one(
            if req["options"].is_array() {
                &req["options"]
            } else {
                &req["valid_hexes"]
            },
            rng,
        )?,
        "CHOOSE_RESPAWN_HEX" => one(&req["valid_hexes"], rng)?,
        "UPGRADE_PHASE" => json!({
            "hero_id": hero_id,
            "card_id": one(&req["players"][hero_id]["options"], rng)?["pair"][0].clone(),
        }),
        _ => return None,
    })
}

/// Quem joga agora e a mensagem: `(índice do herói, texto)`. `None` se ninguém tem o que fazer.
pub fn next_move(live: &Live, rng: &mut Rng) -> Option<(u8, String)> {
    let (game, st) = (&live.game, &live.st);
    if st.phase == Phase::Planning {
        let hero = (0..st.heroes.len() as u8).find(|h| {
            !st.pending_inputs.iter().any(|(p, _)| p == h)
                || planning_open_for_second_card(game, st, *h)
        })?;
        let hand = &st.heroes[hero as usize].hand;
        let second = st.pending_inputs.iter().any(|(p, _)| *p == hero);
        let msg = if second && rng.below(3) == 0 {
            json!({"type": "FINISH_PLANNING"})
        } else if hand.is_empty() {
            json!({"type": "PASS_TURN"})
        } else {
            let card = &game.cards[hand[rng.below(hand.len())] as usize].id;
            json!({"type": "COMMIT_CARD", "card_id": card})
        };
        return Some((hero, msg.to_string()));
    }
    let req = live.session.input_request(game, st)?;
    let player = req["player_id"].as_str()?;
    let hero_of = |id: &str| game.heroes.iter().position(|g| g.id == id).map(|h| h as u8);
    let hero = match player {
        // O empate de iniciativa: responde um dos heróis empatados.
        _ if req["type"] == "CHOOSE_ACTOR" => {
            let ids = req["player_ids"].as_array()?;
            hero_of(ids.get(rng.below(ids.len()))?.as_str()?)?
        }
        "simultaneous" => {
            let pending = req["players"].as_object()?;
            pending.keys().find_map(|id| hero_of(id))?
        }
        team if team.starts_with("team:") => game
            .heroes
            .iter()
            .position(|g| g.team.name() == &team[5..])
            .map(|h| h as u8)?,
        id => hero_of(id)?,
    };
    let selection = pick(&req, &game.heroes[hero as usize].id, rng)?;
    Some((
        hero,
        json!({
            "type": "SUBMIT_INPUT",
            "request_id": req["request_id"],
            "selection": selection,
        })
        .to_string(),
    ))
}
