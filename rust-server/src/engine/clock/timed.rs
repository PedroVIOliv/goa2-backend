//! The clock coordinator (`goa2/server/time_control.py`): which clocks run in each phase and
//! request, the ready check, suspension for inactivity and the automatic choice of who
//! runs out of time. Pure like `clock.rs`: the instant (`at`) and the draw (`pick`) come from outside; nothing
//! here reads the time, sleeps or writes to disk.
//!
//! The coordinator touches the `State` and the `Session` (the automatic choice is a real move) and the
//! `Clock`, and **returns** what the server must send and record (`Emitted`): the events in the order
//! Python emits them, the decision log lines (without the `ts`) and the results of the automatic
//! moves (the server keeps the last one and writes it to the text log).

use super::{Clock, ClockKind, ClockStatus, DEFAULT_AUTOMATIC_TURN_LIMIT, TimeControl};
use crate::data::Action;
use crate::domain::state::{Game, Phase, State};
use crate::domain::wire::{player_id, selection_json};
use crate::engine::end_phase::upgrade_options;
use crate::engine::phases::planning_open_for_second_card;
use crate::engine::session::{CommandError, Session, SessionResult, py_repr};
use crate::engine::{Choice, Player, ReqKind, Request, Sel};
use serde_json::{Map, Value, json};
use std::fmt;

/// The cap on passes of the expired-deadlines loop (Python's `range(100)`).
const MAX_ROUNDS: usize = 100;

/// Why a clock operation was refused. `Display` is the text of Python's `ValueError`
/// (the `ERROR` the author receives).
#[derive(Clone, Debug, PartialEq)]
pub enum ClockError {
    UnknownPlayer(String),
    AlreadyRunning,
    Paused,
    Suspended,
    Waiting,
    NotRunning,
    /// Something that should not happen (the automatic choice found no move, the loop overflowed).
    Internal(String),
}

impl fmt::Display for ClockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ClockError::UnknownPlayer(id) => write!(f, "Unknown clock player {}", py_repr(id)),
            ClockError::AlreadyRunning => write!(f, "The timed match is already running"),
            ClockError::Paused => {
                write!(f, "Match is paused; every player must ready up to resume")
            }
            ClockError::Suspended => write!(
                f,
                "Match suspended for inactivity; every player must ready again"
            ),
            ClockError::Waiting => write!(
                f,
                "Waiting for every player to be ready before starting the timed match"
            ),
            ClockError::NotRunning => write!(f, "Only a running timed match can be paused"),
            ClockError::Internal(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for ClockError {}

impl From<CommandError> for ClockError {
    fn from(e: CommandError) -> ClockError {
        ClockError::Internal(e.to_string())
    }
}

/// What the coordinator's operations produced, in Python's order.
#[derive(Debug, Default)]
pub struct Emitted {
    /// `TIMER_EXPIRED` and the events of the automatic moves, in order. It is what goes in front of the
    /// command result's events (`merge_timer_events`) or alone (`_deadline_worker`).
    pub events: Vec<Value>,
    /// The decision log lines (`timer_timeout`, `clock`, `clock_turn`), without the `ts`.
    pub records: Vec<Value>,
    /// The result of each automatic move, with the round and the turn **after** it (they are what
    /// Python writes the phase line in the text log with): they go to the text log, in order.
    pub results: Vec<(SessionResult, u16, u8)>,
}

/// The game and the clock, lent for the duration of an operation.
pub struct Timed<'a> {
    pub game: &'a Game,
    pub st: &'a mut State,
    pub session: &'a mut Session,
    pub clock: &'a mut Clock,
    pub config: &'a TimeControl,
    /// There is an open override proposal: no clock runs while the table decides.
    pub override_pending: bool,
    pub out: &'a mut Emitted,
}

/// The `Player` text for a record's `hero` and for comparing requests.
fn is_team(player: Player) -> bool {
    matches!(player, Player::Team(_))
}

impl Timed<'_> {
    fn round_turn(&self) -> (u16, u8) {
        (self.st.round, self.st.turn)
    }

    /// `_team_hero_ids`: the heroes of a team request's team, in table order.
    fn team_hero_ids(&self, player: Player) -> Vec<String> {
        let Player::Team(t) = player else {
            return Vec::new();
        };
        self.game
            .heroes
            .iter()
            .filter(|h| h.team == t)
            .map(|h| h.id.clone())
            .collect()
    }

    fn hero_index(&self, hero_id: &str) -> Option<u8> {
        self.game
            .heroes
            .iter()
            .position(|h| h.id == hero_id)
            .map(|h| h as u8)
    }

    /// `_record_clock_event`: the log's `clock` line (telemetry, not a decision).
    fn record_clock_event(&mut self, event: &str) {
        self.out.records.push(json!({
            "type": "clock",
            "event": event,
            "r": self.clock.turn_round,
            "t": self.clock.turn_number,
        }));
    }

    /// `_record_shared_turn_bank`: each player's bank at the shared turn change.
    fn record_shared_turn_bank(&mut self) {
        let bank: Map<String, Value> = self
            .clock
            .players
            .iter()
            .map(|(id, p)| (id.clone(), json!(p.time_bank_ms)))
            .collect();
        self.out.records.push(json!({
            "type": "clock_turn",
            "r": self.clock.turn_round,
            "t": self.clock.turn_number,
            "bank": bank,
        }));
    }

    /// `hid in state.pending_inputs`: the hero confirmed a card or passed.
    fn committed(&self, hero: u8) -> bool {
        self.st.pending_inputs.iter().any(|(h, _)| *h == hero)
    }

    /// `_planning_complete`: confirmed and has no second card open (Emmitt's ultimate).
    fn planning_complete(&self, hero: u8) -> bool {
        self.committed(hero) && !planning_open_for_second_card(self.game, self.st, hero)
    }

    /// `set_player_ready`: updates the ready check and starts (or resumes) when everyone
    /// is ready. `Ok(true)` when the clock moved.
    pub fn set_player_ready(
        &mut self,
        hero_id: &str,
        ready: bool,
        at: i64,
    ) -> Result<bool, ClockError> {
        if self.clock.player(hero_id).is_none() {
            return Err(ClockError::UnknownPlayer(hero_id.to_string()));
        }
        if !self.clock.status.is_waiting() {
            return Err(ClockError::AlreadyRunning);
        }
        let resuming = self.clock.status == ClockStatus::SuspendedForInactivity;
        let unpausing = self.clock.status == ClockStatus::Paused;

        let mut ready_ids: Vec<String> = self.clock.ready_hero_ids.clone();
        if ready {
            if !ready_ids.iter().any(|r| r == hero_id) {
                ready_ids.push(hero_id.to_string());
            }
        } else {
            ready_ids.retain(|r| r != hero_id);
        }
        self.clock.ready_hero_ids = self
            .clock
            .players
            .iter()
            .map(|(id, _)| id)
            .filter(|id| ready_ids.contains(id))
            .cloned()
            .collect();
        self.clock.revision += 1;

        if self.clock.ready_hero_ids.len() != self.clock.players.len() {
            return Ok(false);
        }
        self.clock.start(at);
        self.clock.pause_requested_by = None;
        self.clock.paused_at_ms = None;
        self.record_clock_event(if resuming || unpausing {
            "RESUMED"
        } else {
            "STARTED"
        });
        if resuming {
            // The suspension happens after the engine enters the next turn and before the
            // new reserves exist: the full check opens that boundary once.
            self.clock.consecutive_automatic_turns = 0;
            let (round, turn) = self.round_turn();
            if self
                .clock
                .begin_shared_turn(self.config, u32::from(round), u32::from(turn), at)
            {
                self.record_shared_turn_bank();
            }
        } else if !unpausing {
            // A consensus pause can be granted in the middle of the turn: resuming from it does not open a
            // turn (it would give back the time already spent and give a second bank increment).
            self.record_shared_turn_bank();
        }
        self.reconcile(at);
        Ok(true)
    }

    /// `reconcile_game_clock`: sets the personal clocks running according to the phase and the open
    /// request.
    pub fn reconcile(&mut self, at: i64) {
        use ClockStatus::*;
        match self.clock.status {
            WaitingForPlayers | SuspendedForInactivity | Paused => {
                self.clock.activate(None, &[], None, at, None);
                return;
            }
            Finished => return,
            Running => {}
        }
        if self.st.phase == Phase::GameOver {
            self.clock.finish(at);
            self.record_clock_event("FINISHED");
            return;
        }
        if self.override_pending {
            // The override negotiation (120 s) is not the work of whoever plays: no personal clock
            // runs while the proposal is open. An intentional difference from `rollback()`, which
            // never gives time back.
            self.clock.activate(None, &[], None, at, None);
            return;
        }
        let (round, turn) = self.round_turn();
        let (round, turn) = (u32::from(round), u32::from(turn));
        if (self.clock.turn_round, self.clock.turn_number) != (round, turn) {
            let completed_automatically = !self.clock.human_action_seen_this_turn;
            self.clock.consecutive_automatic_turns = if completed_automatically {
                self.clock.consecutive_automatic_turns + 1
            } else {
                0
            };
            let limit = match self.config.automatic_turn_limit {
                0 => DEFAULT_AUTOMATIC_TURN_LIMIT,
                n => n,
            };
            if self.clock.enforce_timeouts
                && i64::from(self.clock.consecutive_automatic_turns) >= limit
            {
                self.clock.suspend_for_inactivity(at);
                self.record_clock_event("SUSPENDED");
                return;
            }
        }
        if self.clock.begin_shared_turn(self.config, round, turn, at) {
            self.record_shared_turn_bank();
        }

        if self.st.phase == Phase::Planning {
            let mut active: Vec<String> = Vec::new();
            for index in 0..self.clock.players.len() {
                let hero_id = self.clock.players[index].0.clone();
                let complete = self
                    .hero_index(&hero_id)
                    .is_some_and(|h| self.planning_complete(h));
                let player = &mut self.clock.players[index].1;
                player.planning_complete = complete;
                if !complete && !player.planning_locked_by_timeout {
                    active.push(hero_id);
                }
            }
            self.clock
                .activate(Some(ClockKind::Planning), &active, None, at, None);
            return;
        }

        let request_id = self.session.request_id();
        let request = self.st.request.clone();
        if self.st.phase == Phase::LevelUp {
            self.clock.begin_level_up(self.config, round);
            let pending: Vec<String> = self
                .st
                .pending_upgrades
                .iter()
                .map(|(h, _)| self.game.heroes[*h as usize].id.clone())
                .filter(|id| self.clock.player(id).is_some())
                .collect();
            self.clock.activate(
                Some(ClockKind::LevelUp),
                &pending,
                request_id.as_deref().filter(|_| request.is_some()),
                at,
                None,
            );
            return;
        }

        let (Phase::Resolution, Some(request), Some(request_id)) =
            (self.st.phase, request, request_id)
        else {
            self.clock.activate(None, &[], None, at, None);
            return;
        };

        if is_team(request.player) {
            let eligible = self.team_hero_ids(request.player);
            self.clock
                .grant_response_time(self.config, &request_id, &eligible);
            let running: Vec<String> = eligible
                .iter()
                .filter(|id| {
                    self.clock
                        .player(id)
                        .is_some_and(|p| p.usable_ms(ClockKind::Response) > 0)
                })
                .cloned()
                .collect();
            // An exhausted team request stays active, so the coordinator applies right away the only
            // choice of everyone.
            let active = if running.is_empty() {
                &eligible
            } else {
                &running
            };
            self.clock.activate(
                Some(ClockKind::Response),
                active,
                Some(&request_id),
                at,
                Some(&eligible),
            );
            return;
        }

        let target = match request.player {
            Player::Hero(h) => self.game.heroes[h as usize].id.clone(),
            _ => player_id(self.game, request.player),
        };
        if self.clock.player(&target).is_none() {
            self.clock.activate(None, &[], Some(&request_id), at, None);
            return;
        }
        let owner = self
            .st
            .resolution_owner
            .map(|h| self.game.heroes[h as usize].id.as_str());
        let is_response = owner.is_some_and(|o| o != target);
        let kind = if is_response {
            ClockKind::Response
        } else {
            ClockKind::Resolution
        };
        if is_response {
            self.clock
                .grant_response_time(self.config, &request_id, std::slice::from_ref(&target));
        } else if owner == Some(target.as_str()) {
            // Only whoever is called on their own turn can take the one-time bonus. The requests at the
            // turn change (end of expiring effects) run with no resolution owner and do not
            // consume it.
            self.clock.grant_initiative_bonus(self.config, &target);
        }
        self.clock.activate(
            Some(kind),
            std::slice::from_ref(&target),
            Some(&request_id),
            at,
            None,
        );
    }

    /// `_timer_event`: `TIMER_EXPIRED` as Python's `GameEvent.model_dump()`.
    #[allow(clippy::too_many_arguments)]
    fn timer_event(
        hero_id: &str,
        kind: ClockKind,
        action: &str,
        request_id: Option<&str>,
        selection: Option<&Value>,
        card_id: Option<&str>,
        team: Option<(&str, &[String])>,
    ) -> Value {
        let mut metadata = Map::new();
        metadata.insert("clock_kind".into(), json!(kind.name()));
        metadata.insert("automatic_action".into(), json!(action));
        if let Some(id) = request_id {
            metadata.insert("request_id".into(), json!(id));
        }
        if let Some(sel) = selection {
            metadata.insert("selection".into(), sel.clone());
        }
        if let Some(id) = card_id {
            metadata.insert("card_id".into(), json!(id));
        }
        if let Some((team_id, eligible)) = team {
            metadata.insert("team".into(), json!(team_id));
            metadata.insert("eligible_hero_ids".into(), json!(eligible));
        }
        json!({
            "event_type": "TIMER_EXPIRED",
            "actor_id": hero_id,
            "target_id": null,
            "from_hex": null,
            "to_hex": null,
            "metadata": metadata,
        })
    }

    /// `_record_timeout`: the log's `timer_timeout` line (it is the decision: the redo does not run a
    /// clock).
    #[allow(clippy::too_many_arguments)]
    fn record_timeout(
        &mut self,
        action: &str,
        hero_id: &str,
        card_id: Option<&str>,
        selection: Option<&Value>,
        request_id: Option<&str>,
        team: Option<(&str, &[String])>,
    ) {
        let (round, turn) = self.round_turn();
        let mut record = Map::new();
        record.insert("type".into(), json!("timer_timeout"));
        record.insert("action".into(), json!(action));
        record.insert("r".into(), json!(round));
        record.insert("t".into(), json!(turn));
        record.insert("hero".into(), json!(hero_id));
        if let Some(card) = card_id {
            record.insert("card".into(), json!(card));
        }
        if action == "input" {
            record.insert("sel".into(), selection.cloned().unwrap_or(Value::Null));
        }
        if let Some(id) = request_id {
            record.insert("request_id".into(), json!(id));
        }
        if let Some((team_id, eligible)) = team {
            record.insert("team".into(), json!(team_id));
            record.insert("eligible_heroes".into(), json!(eligible));
        }
        self.out.records.push(Value::Object(record));
    }

    /// `_store_result`: keeps the result of an automatic move and its events.
    fn store(&mut self, result: SessionResult) {
        self.out.events.extend(result.events.iter().cloned());
        let (round, turn) = self.round_turn();
        self.out.results.push((result, round, turn));
    }

    /// `_apply_planning_timeout`: the card drawn from the hand, or the pass when it is empty.
    fn apply_planning_timeout(
        &mut self,
        hero_id: &str,
        pick: &mut dyn FnMut(usize) -> usize,
    ) -> Result<(), ClockError> {
        let Some(hero) = self.hero_index(hero_id) else {
            return Err(ClockError::Internal(format!(
                "Timed hero {} not found",
                py_repr(hero_id)
            )));
        };
        if let Some(player) = self.clock.player_mut(hero_id) {
            player.planning_locked_by_timeout = true;
        }
        let result = if self.committed(hero) {
            let action = "finish_planning";
            self.record_timeout(action, hero_id, None, None, None, None);
            self.out.events.push(Self::timer_event(
                hero_id,
                ClockKind::Planning,
                action,
                None,
                None,
                None,
                None,
            ));
            self.session.finish_planning(self.game, self.st, hero)?
        } else {
            let hand = &self.st.heroes[hero as usize].hand;
            if hand.is_empty() {
                let action = "pass";
                self.record_timeout(action, hero_id, None, None, None, None);
                self.out.events.push(Self::timer_event(
                    hero_id,
                    ClockKind::Planning,
                    action,
                    None,
                    None,
                    None,
                    None,
                ));
                self.session.pass_turn(self.game, self.st, hero)?
            } else {
                let card = hand[pick(hand.len()).min(hand.len() - 1)];
                let card_id = self.game.cards[card as usize].id.clone();
                let action = "commit";
                self.record_timeout(action, hero_id, Some(&card_id), None, None, None);
                self.out.events.push(Self::timer_event(
                    hero_id,
                    ClockKind::Planning,
                    action,
                    None,
                    None,
                    Some(&card_id),
                    None,
                ));
                let committed = self
                    .session
                    .commit_card(self.game, self.st, hero, &card_id)?;
                // With the second card open, Python closes the planning right after and
                // keeps only the closing's result.
                if self.st.phase == Phase::Planning
                    && planning_open_for_second_card(self.game, self.st, hero)
                {
                    self.record_timeout("finish_planning", hero_id, None, None, None, None);
                    self.session.finish_planning(self.game, self.st, hero)?
                } else {
                    committed
                }
            }
        };
        self.store(result);
        Ok(())
    }

    /// `_timeout_selection`: HOLD on the action request, otherwise skip, otherwise the pass option, otherwise
    /// a random option.
    fn timeout_selection(
        &self,
        request: &Request,
        request_id: &str,
        pick: &mut dyn FnMut(usize) -> usize,
    ) -> Result<Value, ClockError> {
        if request.kind == ReqKind::ChooseAction
            && let Some(hold) = request
                .options
                .iter()
                .find(|o| matches!(o, Sel::Action(Action::Hold)))
        {
            return Ok(selection_json(self.game, self.st, hold));
        }
        if request.can_skip {
            return Ok(json!("SKIP"));
        }
        if let Some(pass) = request
            .options
            .iter()
            .find(|o| matches!(o, Sel::Choice(Choice::Pass)))
        {
            return Ok(selection_json(self.game, self.st, pass));
        }
        if request.options.is_empty() {
            return Err(ClockError::Internal(format!(
                "Timed request {request_id} has no legal timeout fallback"
            )));
        }
        let n = request.options.len();
        Ok(selection_json(
            self.game,
            self.st,
            &request.options[pick(n).min(n - 1)],
        ))
    }

    /// `_apply_input_timeout`: the automatic choice of a resolution request (or a response).
    fn apply_input_timeout(
        &mut self,
        request: &Request,
        request_id: &str,
        kind: ClockKind,
        actor_id: &str,
        pick: &mut dyn FnMut(usize) -> usize,
    ) -> Result<(), ClockError> {
        let selection = self.timeout_selection(request, request_id, pick)?;
        let team_id = match request.player {
            Player::Team(_) => Some(player_id(self.game, request.player)),
            _ => None,
        };
        let eligible = if team_id.is_some() {
            self.team_hero_ids(request.player)
        } else {
            Vec::new()
        };
        let team = team_id.as_deref().map(|id| (id, eligible.as_slice()));
        self.record_timeout(
            "input",
            actor_id,
            None,
            Some(&selection),
            Some(request_id),
            team,
        );
        self.out.events.push(Self::timer_event(
            actor_id,
            kind,
            "input",
            Some(request_id),
            Some(&selection),
            None,
            team,
        ));
        // An automatic choice in the resolution is final: it reuses the engine's freeze signal,
        // so chained steps do not offer an undo that would reopen (or redraw)
        // a decision that time has already made.
        self.session.freeze_rollback(self.st);
        let hero = match request.player {
            Player::Hero(h) => h,
            _ => self
                .hero_index(actor_id)
                .or(self.st.resolution_owner)
                .unwrap_or(0),
        };
        let result = self.session.advance(self.game, self.st, hero, &selection)?;
        self.store(result);
        Ok(())
    }

    /// `_upgrade_card_ids`: the cards the hero can choose in the upgrade, in pair order.
    fn upgrade_card_ids(&self, hero: u8) -> Vec<String> {
        upgrade_options(self.game, self.st, hero)
            .iter()
            .flatten()
            .map(|c| self.game.cards[*c as usize].id.clone())
            .collect()
    }

    /// `_apply_level_up_timeout`: one time covers all the mandatory upgrades of the phase; when it
    /// runs out, the rest of the player's choices come out at once.
    fn apply_level_up_timeout(
        &mut self,
        hero_id: &str,
        pick: &mut dyn FnMut(usize) -> usize,
    ) -> Result<(), ClockError> {
        let Some(hero) = self.hero_index(hero_id) else {
            return Err(ClockError::Internal(format!(
                "Timed hero {} not found",
                py_repr(hero_id)
            )));
        };
        for _ in 0..MAX_ROUNDS {
            if !self.st.pending_upgrades.iter().any(|(h, _)| *h == hero) {
                return Ok(());
            }
            let Some(request_id) = self.st.request.as_ref().and(self.session.request_id()) else {
                return Err(ClockError::Internal(
                    "Level Up timeout has no pending upgrade request".into(),
                ));
            };
            let legal = self.upgrade_card_ids(hero);
            if legal.is_empty() {
                return Err(ClockError::Internal(format!(
                    "Level Up timeout has no legal upgrade for {hero_id}"
                )));
            }
            let card = legal[pick(legal.len()).min(legal.len() - 1)].clone();
            let selection = json!({"hero_id": hero_id, "card_id": card});
            self.record_timeout("input", hero_id, None, Some(&selection), None, None);
            self.out.events.push(Self::timer_event(
                hero_id,
                ClockKind::LevelUp,
                "input",
                Some(&request_id),
                Some(&selection),
                None,
                None,
            ));
            let result = self.session.advance(self.game, self.st, hero, &selection)?;
            self.store(result);
        }
        Err(ClockError::Internal(
            "Level Up timeout processing exceeded its safety limit".into(),
        ))
    }

    /// `apply_due_timeouts`: charges the time up to `at` and applies each expired decision. Warning-only
    /// (`enforce_timeouts` false) just charges.
    pub fn apply_due_timeouts(
        &mut self,
        at: i64,
        pick: &mut dyn FnMut(usize) -> usize,
    ) -> Result<(), ClockError> {
        if self.clock.status != ClockStatus::Running {
            return Ok(());
        }
        if !self.clock.enforce_timeouts {
            // The warning-only clock charges the time and stops there: the excess is the whole output. It also
            // does not arm a deadline; whoever gets here are the paths that touch the game.
            self.clock.settle(at);
            return Ok(());
        }
        for _ in 0..MAX_ROUNDS {
            self.clock.settle(at);
            let kind = self.clock.active_kind;
            let exhausted = self.clock.exhausted_active();
            let Some(kind) = kind.filter(|_| !exhausted.is_empty()) else {
                return Ok(());
            };

            if kind == ClockKind::Planning {
                for hero_id in &exhausted {
                    if self.st.phase != Phase::Planning {
                        break;
                    }
                    self.apply_planning_timeout(hero_id, pick)?;
                    self.reconcile(at);
                }
                if self.clock.active_kind != Some(ClockKind::Planning) {
                    return Ok(());
                }
                continue;
            }

            if kind == ClockKind::LevelUp {
                for hero_id in &exhausted {
                    let pending = self
                        .hero_index(hero_id)
                        .is_some_and(|h| self.st.pending_upgrades.iter().any(|(x, _)| *x == h));
                    if pending {
                        self.apply_level_up_timeout(hero_id, pick)?;
                        self.reconcile(at);
                    }
                }
                if self.clock.active_kind != Some(ClockKind::LevelUp) {
                    return Ok(());
                }
                continue;
            }

            let request_id = self.session.request_id();
            let request = self.st.request.clone();
            let (Some(request), Some(request_id)) = (request, request_id) else {
                self.reconcile(at);
                continue;
            };
            if self.clock.active_request_id.as_deref() != Some(request_id.as_str()) {
                self.reconcile(at);
                continue;
            }

            let actor_id = if kind == ClockKind::Response && is_team(request.player) {
                let eligible = self.team_hero_ids(request.player);
                let all_exhausted = eligible.iter().all(|id| {
                    self.clock
                        .player(id)
                        .is_none_or(|p| p.usable_ms(ClockKind::Response) == 0)
                });
                if !all_exhausted {
                    self.reconcile(at);
                    return Ok(());
                }
                match self.st.resolution_owner {
                    Some(h) => self.game.heroes[h as usize].id.clone(),
                    None => player_id(self.game, request.player),
                }
            } else {
                player_id(self.game, request.player)
            };

            self.apply_input_timeout(&request, &request_id, kind, &actor_id, pick)?;
            self.reconcile(at);
            let next = self.st.request.as_ref().map(|r| r.player);
            if self.st.phase != Phase::Resolution || next != Some(request.player) {
                // Yields the turn when the request's owner changes. A zero-time game schedules the
                // next target with delay 0 instead of monopolizing a reconciliation.
                return Ok(());
            }
        }
        Err(ClockError::Internal(
            "Timer timeout processing exceeded its safety limit".into(),
        ))
    }

    /// `prepare_timed_mutation`: charges the time before accepting a client command. Stopped
    /// (start, suspension, pause) refuses the command.
    pub fn prepare_timed_mutation(
        &mut self,
        at: i64,
        pick: &mut dyn FnMut(usize) -> usize,
    ) -> Result<(), ClockError> {
        match self.clock.status {
            ClockStatus::Paused => return Err(ClockError::Paused),
            ClockStatus::SuspendedForInactivity => return Err(ClockError::Suspended),
            ClockStatus::WaitingForPlayers => return Err(ClockError::Waiting),
            _ => {}
        }
        self.apply_due_timeouts(at, pick)?;
        self.reconcile(at);
        Ok(())
    }

    /// `pause_game_for_consensus`: freezes the game after the table votes the pause.
    pub fn pause_for_consensus(&mut self, hero_id: &str, at: i64) -> Result<(), ClockError> {
        if self.clock.status != ClockStatus::Running {
            return Err(ClockError::NotRunning);
        }
        self.clock.pause(at, hero_id);
        self.record_clock_event("PAUSED");
        Ok(())
    }

    /// `resume_timers`, of a game: after a restart the stopped time is not charged (the
    /// clock is re-anchored at `at`) and the clock is reconciled with what the log redid.
    pub fn resume_after_restart(&mut self, at: i64) {
        let request_id = self.session.request_id();
        if let Some(id) = request_id
            && self.st.request.is_some()
            && self.clock.active_kind == Some(ClockKind::Response)
            && self
                .clock
                .active_request_id
                .as_deref()
                .is_some_and(|a| a != id)
            && !self.clock.credited_response_request_ids.contains(&id)
        {
            // A request's id is transport correlation, and that of the redone request may be
            // another: it keeps the response window already granted instead of crediting it again.
            self.clock.credited_response_request_ids.push(id);
        }
        self.clock.last_settled_at_ms = Some(at);
        self.reconcile(at);
    }

    /// The clock after an approved rewind. Python recreates the clock at that point and
    /// loses it (defect 2 of `docs/defeitos-do-python.md`); here it stays the same, with
    /// what each player already spent. What the rewind changes is the turn the table is on: if the key
    /// of the clock's turn is not that of the redone state, the clock enters the redone turn with the
    /// turn's reserves full (the table will play it again), **without** a new bank increment
    /// and without counting the turn as automatic. A finished game that the rewind reopened starts
    /// running again.
    pub fn after_rewind(&mut self, at: i64) {
        let (round, turn) = self.round_turn();
        let (round, turn) = (u32::from(round), u32::from(turn));
        self.clock.settle(at);
        if self.clock.status == ClockStatus::Finished && self.st.phase != Phase::GameOver {
            self.clock.status = ClockStatus::Running;
            self.clock.revision += 1;
        }
        if (self.clock.turn_round, self.clock.turn_number) != (round, turn) {
            self.clock.restart_turn(self.config, round, turn, at);
        }
        // It was the table that decided to go back: nobody is absent.
        self.clock.consecutive_automatic_turns = 0;
        self.clock.human_action_seen_this_turn = true;
        self.reconcile(at);
    }
}

/// `stop_clock_for_accepted_decision`: stops the active clocks on receipt of an accepted
/// decision, while the server works. The remaining phase and request are reconciled at the end,
/// so machine time is never charged to whoever could not take the turn. `at` only counts if the
/// clock has not yet been settled.
pub fn stop_clock_for_accepted_decision(
    clock: &mut Clock,
    hero_id: &str,
    request_id: Option<&str>,
    completes_planning: bool,
    at: i64,
) {
    if clock.status != ClockStatus::Running {
        return;
    }
    let Some(kind) = clock.active_kind else {
        return;
    };
    let timestamp = clock.last_settled_at_ms.unwrap_or(at);
    if kind == ClockKind::Planning {
        if !completes_planning {
            return;
        }
    } else {
        if request_id.is_none() || request_id != clock.active_request_id.as_deref() {
            return;
        }
        if !clock.active_decision_hero_ids.iter().any(|h| h == hero_id) {
            return;
        }
    }
    let active_request = clock.active_request_id.clone();
    let decision = clock.active_decision_hero_ids.clone();
    clock.activate(
        Some(kind),
        &[],
        active_request.as_deref(),
        timestamp,
        Some(&decision),
    );
}

/// `mark_human_action`: an accepted player decision, not automatic, in this turn.
pub fn mark_human_action(clock: &mut Clock) {
    if clock.status == ClockStatus::Running && !clock.human_action_seen_this_turn {
        clock.human_action_seen_this_turn = true;
        clock.revision += 1;
    }
}

/// `client_decision_timed_out`: did this client's decision lose the race against the deadline? The
/// `events` are the `TIMER_EXPIRED` applied before it.
pub fn client_decision_timed_out(
    events: &[Value],
    hero_id: &str,
    request_id: Option<&str>,
) -> bool {
    events.iter().any(|event| {
        if event.get("event_type").and_then(Value::as_str) != Some("TIMER_EXPIRED") {
            return false;
        }
        let metadata = event.get("metadata");
        let timed_request = metadata
            .and_then(|m| m.get("request_id"))
            .and_then(Value::as_str);
        if let Some(id) = request_id
            && timed_request == Some(id)
        {
            return true;
        }
        request_id.is_none()
            && event.get("actor_id").and_then(Value::as_str) == Some(hero_id)
            && metadata
                .and_then(|m| m.get("clock_kind"))
                .and_then(Value::as_str)
                == Some(ClockKind::Planning.name())
    })
}
