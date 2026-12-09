//! The game's REST routes (`routes_games.py`): `GET /games/{id}`, `ready`, `cards`, `uncommit`,
//! `pass`, `planning-done`, `input`, `advance`, `rollback` and `cheats/gold`.
//!
//! Each one goes through the **same transaction** as the WebSocket moves (`Live::transact`: the clock,
//! the race against the deadline, the log, the restoration on refusal or panic); only what goes out changes here:
//!
//! - the response is the FastAPI model's JSON (`ActionResultResponse`, `GameViewResponse`), and the
//!   error becomes `{"detail": ...}` with Python's status (409 wrong phase, 404 card or hero,
//!   403 another's turn, 400 the rest, which there is `ValueError`);
//! - Python **does not send the move to the others** through this door: no `STATE_UPDATE` goes out to the
//!   open connections, except when the clock applied expired decisions (`timed_rest_mutation`
//!   broadcasts them) and in `ready`, which always broadcasts;
//! - the checks REST does **before** the engine (who is a spectator, the body, the token) belong to the
//!   HTTP handler (`rest_game.rs`); those after are in the `refusal` table.

use super::{
    AssertUnwindSafe, CommandError, Live, Mutation, Outcome, Reply, Seat, Value, catch_unwind,
    error, json, panic_message,
};
use goa2::domain::view::{self, Viewer};
use goa2::domain::visibility;
use goa2::engine::session::{CheatsError, SessionResult};
use serde_json::Map;

/// What the route asks of the game. The fields already passed body validation (422).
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

/// A refusal: the status and the `detail`.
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

    /// The error of a failure of ours (panic inside the transaction): the state already came back.
    fn internal() -> RestFailure {
        RestFailure::new(
            500,
            "Internal error while processing the command; the game state was not changed",
        )
    }
}

/// The response body (JSON already as text) or the refusal.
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
                // The HTTP handler already refused the spectator with each route's text; only the read
                // gets here.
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

    /// A table move over REST: the transaction and Python's response.
    fn rest_mutate(&mut self, hero: u8, mutation: &Mutation, viewer: Viewer) -> RestReply {
        match self.transact(hero, mutation) {
            Outcome::LogFull => Err(RestFailure::new(
                400,
                "Game log is full; no more moves are accepted",
            )),
            // `prepare_timed_mutation` raises before the route starts: nothing to broadcast.
            Outcome::Raised(why) => Err(RestFailure::new(400, why)),
            Outcome::TimedOut { events } => {
                self.broadcast_timer_events(&events);
                Err(RestFailure::new(400, "Decision already timed out"))
            }
            Outcome::Accepted { reply, events } => {
                let body = match reply {
                    Reply::Action(mut result) => {
                        // `merge_timer_events`: the clock's notices ahead of the move's.
                        result.events.splice(0..0, events.iter().cloned());
                        self.action_body(&result, viewer)
                    }
                    Reply::Gold(mut result) => {
                        // Python does not filter the `cheats/gold` events by who asks, and the
                        // response carries `awaiting_input: []`.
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
                    // Only the WebSocket asks for a position swap.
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

    /// `timed_rest_mutation`: the decisions the clock applied when charging the time go to everyone, in the
    /// game that remained (accepts the move or not).
    fn broadcast_timer_events(&mut self, events: &[Value]) {
        if !events.is_empty() {
            self.broadcast_events(events);
        }
    }

    /// `_result_to_response`: the result as seen by whoever played.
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

    /// `GameViewResponse`: the view of whoever asks, the open request that is theirs, who is awaited,
    /// the winner and the names. `at` is the view's clock time.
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

    /// `POST /games/{id}/ready`: marks the hero (and the bots) ready, reconciles the clock, answers
    /// with the view and **broadcasts** the `STATE_UPDATE` to everyone, the author included.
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
                // The `set_player_ready` events go neither in the response nor in the broadcast: Python
                // discards them on this route.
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
                    "game {}: panic in ready, state restored: {}",
                    self.id,
                    panic_message(payload.as_ref())
                ));
                Err(RestFailure::internal())
            }
        }
    }

    /// `hero_can_play_two_cards`: the active ultimate lets you play two cards (Emmitt).
    fn plays_two_cards(&self, hero: u8) -> bool {
        self.st.heroes[hero as usize].level >= 8
            && self.game.heroes[hero as usize]
                .ultimate
                .is_some_and(|u| self.game.effect(u).is_some_and(|e| e.plays_two_cards))
    }

    /// The status and text of an engine refusal, as Python's routes give them: the engine error is
    /// the same as the WebSocket's, and what changes is how each route raises it.
    fn refusal(&self, hero: u8, mutation: &Mutation, refused: &CommandError) -> RestFailure {
        let text = refused.to_string();
        match refused {
            // `InvalidPhaseError`.
            CommandError::WrongPhase { .. } => RestFailure::new(409, text),
            // `CardNotInHandError`.
            CommandError::CardNotInHand { .. } => RestFailure::new(404, text),
            // REST's `rollback` has its own texts and statuses for the two cases.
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
            // The route checks "already played the card" before the engine, with the same text for the three
            // cases; only the hero who passed and can play two cards reaches the engine, which refuses it
            // as `ValueError` (400).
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
            // The rest is `ValueError` in Python (400).
            _ => RestFailure::new(400, text),
        }
    }
}
