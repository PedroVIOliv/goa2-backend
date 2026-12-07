//! A visão da partida para um destinatário (`build_view` do Python).
//!
//! **PROVISÓRIO (fatia F1b).** A visão de verdade é a fatia F1a (`docs/pesquisa/servidor-rust.md`,
//! seção 4): 23 chaves, tabuleiro, cartas completas e mascaradas, conferida contra o Python por
//! CRC. Aqui só existe a assinatura combinada, `build(game, st, viewer) -> Value`, com o mínimo
//! para a sonda jogar (fase, rodada, turno, e por herói a mão e a carta do turno). O que o
//! frontend precisa para desenhar a mesa **não está aqui**.
//!
//! Quem implementar a F1a troca o corpo de `build` e mantém `Viewer` e a assinatura.

use crate::state::{CardId, Game, State};
use serde_json::{Map, Value, json};

/// Para quem a visão é montada.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Viewer {
    /// Um jogador (índice em `Game::heroes`).
    Hero(u8),
    Spectator,
    /// O visualizador de administrador (`reveal_all`); nunca sai do jogo ao vivo.
    All,
}

/// O `view` de uma `STATE_UPDATE`. PROVISÓRIO: veja o topo do arquivo.
pub fn build(game: &Game, st: &State, viewer: Viewer) -> Value {
    let card = |c: CardId| -> Value {
        let inst = &st.cards[c as usize];
        json!({"id": game.cards[c as usize].id, "is_facedown": inst.facedown})
    };
    let mut teams = Map::new();
    for team in [crate::board::Team::Red, crate::board::Team::Blue] {
        let heroes: Vec<Value> = game
            .heroes
            .iter()
            .zip(&st.heroes)
            .enumerate()
            .filter(|(_, (g, _))| g.team == team)
            .map(|(i, (g, h))| {
                let own =
                    matches!(viewer, Viewer::Hero(v) if v as usize == i) || viewer == Viewer::All;
                let hand: Vec<Value> = if own {
                    h.hand.iter().map(|c| card(*c)).collect()
                } else {
                    Vec::new()
                };
                let current = h.current.map(|c| {
                    if own || !st.cards[c as usize].facedown {
                        card(c)
                    } else {
                        json!({"is_facedown": true})
                    }
                });
                json!({
                    "id": g.id,
                    "name": g.name,
                    "team": team.name(),
                    "level": h.level,
                    "gold": h.gold,
                    "hand": hand,
                    "hand_size": h.hand.len(),
                    "current_turn_card": current,
                })
            })
            .collect();
        teams.insert(
            team.name().into(),
            json!({"color": team.name(), "heroes": heroes}),
        );
    }
    json!({
        "provisional": true,
        "phase": st.phase.name(),
        "round": st.round,
        "turn": st.turn,
        "teams": teams,
    })
}
