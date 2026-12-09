//! As rotas REST da partida (`routes_games.py`): `GET /games/{id}`, `ready`, `cards`, `uncommit`,
//! `pass`, `planning-done`, `input`, `advance`, `rollback` e `cheats/gold`.
//!
//! Cada uma passa pela **mesma transação** das jogadas do WebSocket (`Live::transact`: o relógio,
//! a corrida contra o prazo, o log, a restauração em recusa ou pânico); aqui só muda o que sai:
//!
//! - a resposta é o JSON do modelo do FastAPI (`ActionResultResponse`, `GameViewResponse`), e o
//!   erro vira o `{"detail": ...}` com o status do Python (409 fase errada, 404 carta ou herói,
//!   403 vez de outro, 400 o resto, que lá é `ValueError`);
//! - o Python **não manda a jogada aos outros** por esta porta: nenhuma `STATE_UPDATE` sai para as
//!   conexões abertas, a não ser quando o relógio aplicou decisões vencidas (`timed_rest_mutation`
//!   as transmite) e no `ready`, que sempre transmite;
//! - as conferências que o REST faz **antes** do motor (quem é espectador, o corpo, o token) são do
//!   tratador HTTP (`rest_game.rs`); as de depois estão na tabela `refusal`.

use super::{
    AssertUnwindSafe, CommandError, Live, Mutation, Outcome, Reply, Seat, Value, catch_unwind,
    error, json, panic_message,
};
use goa2::domain::view::{self, Viewer};
use goa2::domain::visibility;
use goa2::engine::session::{CheatsError, SessionResult};
use serde_json::Map;

/// O que a rota pede à partida. Os campos já passaram pela validação do corpo (422).
#[derive(Debug)]
pub enum RestOp {
    /// `GET /games/{id}`.
    View,
    /// `POST /games/{id}/ready`.
    Ready(bool),
    /// `POST /games/{id}/cards`.
    Commit(String),
    /// `POST /games/{id}/uncommit`.
    Uncommit,
    /// `POST /games/{id}/pass`.
    Pass,
    /// `POST /games/{id}/planning-done`.
    PlanningDone,
    /// `POST /games/{id}/input`.
    Input {
        request_id: String,
        selection: Value,
    },
    /// `POST /games/{id}/advance`.
    Advance,
    /// `POST /games/{id}/rollback`.
    Rollback,
    /// `POST /games/{id}/cheats/gold`.
    CheatGold { hero_id: String, amount: i64 },
}

/// Uma recusa: o status e o `detail`.
#[derive(Debug, PartialEq, Eq)]
pub struct RestFailure {
    pub status: u16,
    pub detail: String,
}

impl RestFailure {
    fn new(status: u16, detail: impl Into<String>) -> RestFailure {
        RestFailure {
            status,
            detail: detail.into(),
        }
    }

    /// O erro de uma falha nossa (pânico dentro da transação): o estado já voltou.
    fn internal() -> RestFailure {
        RestFailure::new(
            500,
            "Internal error while processing the command; the game state was not changed",
        )
    }
}

/// O corpo da resposta (JSON já em texto) ou a recusa.
pub type RestReply = Result<String, RestFailure>;

fn to_text(value: &Value) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "null".into())
}

impl Live {
    pub(super) fn rest(&mut self, seat: Seat, op: RestOp) -> RestReply {
        let viewer = Self::viewer(seat);
        let hero = match seat {
            Seat::Hero(h) => h,
            Seat::Spectator => {
                // O tratador HTTP já recusou o espectador com o texto de cada rota; só a leitura
                // chega aqui.
                return match op {
                    RestOp::View => Ok(self.view_response(viewer, (self.now)())),
                    _ => Err(RestFailure::new(403, "Spectators cannot play")),
                };
            }
        };
        let mutation = match op {
            RestOp::View => return Ok(self.view_response(viewer, (self.now)())),
            RestOp::Ready(ready) => return self.rest_ready(hero, ready),
            RestOp::Commit(card_id) => Mutation::Commit(card_id),
            RestOp::Uncommit => Mutation::Uncommit,
            RestOp::Pass => Mutation::Pass,
            RestOp::PlanningDone => Mutation::FinishPlanning,
            RestOp::Input {
                request_id,
                selection,
            } => Mutation::Submit {
                request_id: Some(request_id),
                selection,
            },
            RestOp::Advance => Mutation::Advance,
            RestOp::Rollback => Mutation::Rollback,
            RestOp::CheatGold { hero_id, amount } => {
                let mut data = Map::new();
                data.insert("hero_id".into(), json!(hero_id));
                data.insert("amount".into(), json!(amount));
                Mutation::CheatsGold(data)
            }
        };
        self.rest_mutate(hero, &mutation, viewer)
    }

    /// Uma jogada de mesa pelo REST: a transação e a resposta do Python.
    fn rest_mutate(&mut self, hero: u8, mutation: &Mutation, viewer: Viewer) -> RestReply {
        match self.transact(hero, mutation) {
            Outcome::LogFull => Err(RestFailure::new(
                400,
                "Game log is full; no more moves are accepted",
            )),
            // `prepare_timed_mutation` levanta antes de a rota começar: nada a transmitir.
            Outcome::Raised(why) => Err(RestFailure::new(400, why)),
            Outcome::TimedOut { events } => {
                self.broadcast_timer_events(&events);
                Err(RestFailure::new(400, "Decision already timed out"))
            }
            Outcome::Accepted { reply, events } => {
                let body = match reply {
                    Reply::Action(mut result) => {
                        // `merge_timer_events`: os avisos do relógio na frente dos da jogada.
                        result.events.splice(0..0, events.iter().cloned());
                        self.action_body(&result, viewer)
                    }
                    Reply::Gold(mut result) => {
                        // O Python não filtra os eventos do `cheats/gold` por quem pergunta, e a
                        // resposta leva `awaiting_input: []`.
                        result.events.splice(0..0, events.iter().cloned());
                        to_text(&json!({
                            "result_type": result.result_type.name(),
                            "current_phase": result.phase.name(),
                            "events": result.events,
                            "input_request": null,
                            "awaiting_input": [],
                            "winner": null,
                        }))
                    }
                    // Só o WebSocket pede troca de posição.
                    Reply::PositionUpdated => return Err(RestFailure::internal()),
                };
                self.broadcast_timer_events(&events);
                Ok(body)
            }
            Outcome::Refused {
                error: refused,
                events,
            } => {
                self.broadcast_timer_events(&events);
                Err(self.refusal(hero, mutation, &refused))
            }
            Outcome::Panicked => Err(RestFailure::internal()),
        }
    }

    /// `timed_rest_mutation`: as decisões que o relógio aplicou ao cobrar o tempo vão a todos, na
    /// partida que ficou (aceita a jogada ou não).
    fn broadcast_timer_events(&mut self, events: &[Value]) {
        if !events.is_empty() {
            self.broadcast_events(events);
        }
    }

    /// `_result_to_response`: o resultado visto por quem jogou.
    fn action_body(&self, result: &SessionResult, viewer: Viewer) -> String {
        let events = visibility::events_for(&self.game, &self.st, &result.events, viewer);
        let request = self
            .session
            .input_request(&self.game, &self.st)
            .and_then(|r| visibility::request_for(&self.game, &self.st, &r, viewer));
        to_text(&json!({
            "result_type": result.result_type.name(),
            "current_phase": result.phase.name(),
            "events": events,
            "input_request": request,
            "awaiting_input": visibility::awaiting(&self.game, &self.st),
            "winner": result.winner,
        }))
    }

    /// `GameViewResponse`: a visão de quem pergunta, o pedido em aberto que é dele, quem é esperado,
    /// o vencedor e os nomes. `at` é a hora do relógio da visão.
    fn view_response(&self, viewer: Viewer, at: i64) -> String {
        let mut view = view::build_live(&self.game, &self.st, viewer, self.session.swap_requests());
        if let Some(fields) = view.as_object_mut() {
            let (time_control, clock) = match &self.timed {
                Some(t) => (t.config_json.clone(), t.clock.public_view(at)),
                None => (Value::Null, Value::Null),
            };
            fields.insert("time_control".into(), time_control);
            fields.insert("clock".into(), clock);
        }
        let request = self
            .session
            .input_request(&self.game, &self.st)
            .and_then(|r| visibility::request_for(&self.game, &self.st, &r, viewer));
        to_text(&json!({
            "view": view,
            "input_request": request,
            "awaiting_input": visibility::awaiting(&self.game, &self.st),
            "winner": self.session.winner(&self.st),
            "hero_names": self.hero_names,
        }))
    }

    /// `POST /games/{id}/ready`: marca o herói (e os bots) como pronto, reconcilia o relógio, responde
    /// com a visão e **transmite** a `STATE_UPDATE` a todos, o autor inclusive.
    fn rest_ready(&mut self, hero: u8, ready: bool) -> RestReply {
        let hero_id = self.game.heroes[hero as usize].id.clone();
        if self.timed.is_none() {
            return Err(RestFailure::new(
                400,
                "This match does not use time controls",
            ));
        }
        let at = (self.now)();
        let before = self.snapshot();
        let ran = catch_unwind(AssertUnwindSafe(|| {
            self.clock_op(|t, _| t.set_player_ready(&hero_id, ready, at))
        }));
        match ran {
            Ok(Some((Ok(_), out))) => {
                // Os eventos do `set_player_ready` não vão na resposta nem na transmissão: o
                // Python os descarta nesta rota.
                let _ = self.absorb(out);
                if ready {
                    let _ = self.auto_ready_bots(at);
                }
                self.finalize_clock();
                let body = self.view_response(Self::viewer(Seat::Hero(hero)), at);
                self.broadcast_events(&[]);
                Ok(body)
            }
            Ok(Some((Err(e), _))) => {
                self.restore(before);
                Err(RestFailure::new(400, e.to_string()))
            }
            Ok(None) => Err(RestFailure::new(
                400,
                "This match does not use time controls",
            )),
            Err(payload) => {
                self.restore(before);
                error(&format!(
                    "partida {}: pânico em ready, estado restaurado: {}",
                    self.id,
                    panic_message(payload.as_ref())
                ));
                Err(RestFailure::internal())
            }
        }
    }

    /// `hero_can_play_two_cards`: a ultimate ativa deixa jogar duas cartas (Emmitt).
    fn plays_two_cards(&self, hero: u8) -> bool {
        self.st.heroes[hero as usize].level >= 8
            && self.game.heroes[hero as usize]
                .ultimate
                .is_some_and(|u| self.game.effect(u).is_some_and(|e| e.plays_two_cards))
    }

    /// O status e o texto de uma recusa do motor, como as rotas do Python os dão: o erro do motor é
    /// o mesmo do WebSocket, e o que muda é como cada rota o levanta.
    fn refusal(&self, hero: u8, mutation: &Mutation, refused: &CommandError) -> RestFailure {
        let text = refused.to_string();
        match refused {
            // `InvalidPhaseError`.
            CommandError::WrongPhase { .. } => RestFailure::new(409, text),
            // `CardNotInHandError`.
            CommandError::CardNotInHand { .. } => RestFailure::new(404, text),
            // O `rollback` do REST tem textos e status próprios para os dois casos.
            CommandError::NotYourTurn { expected, .. }
                if matches!(mutation, Mutation::Rollback) =>
            {
                if expected == "(no active actor)" {
                    RestFailure::new(400, "No active resolution to rollback")
                } else {
                    RestFailure::new(403, "Only the current actor can rollback")
                }
            }
            // `NotYourTurnError`.
            CommandError::NotYourTurn { .. } => RestFailure::new(403, text),
            // A rota confere "já jogou a carta" antes do motor, com o mesmo texto para os três
            // casos; só o herói que passou e pode jogar duas cartas chega ao motor, que o recusa
            // como `ValueError` (400).
            CommandError::AlreadyCommittedTwo { hero_id }
            | CommandError::AlreadyFinishedPlanning { hero_id } => RestFailure::new(
                409,
                format!("{hero_id} has already committed a card this turn"),
            ),
            CommandError::AlreadyCommitted { .. } => {
                RestFailure::new(if self.plays_two_cards(hero) { 400 } else { 409 }, text)
            }
            CommandError::Cheats(CheatsError::Disabled) => RestFailure::new(403, text),
            CommandError::Cheats(CheatsError::UnknownHero(_)) => RestFailure::new(404, text),
            // O resto é `ValueError` no Python (400).
            _ => RestFailure::new(400, text),
        }
    }
}
