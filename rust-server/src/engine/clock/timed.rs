//! O coordenador do relógio (`goa2/server/time_control.py`): quais relógios andam em cada fase e
//! pedido, a conferência de prontos, a suspensão por inatividade e a escolha automática de quem
//! estoura o tempo. Puro como `clock.rs`: o instante (`at`) e o sorteio (`pick`) vêm de fora; nada
//! aqui lê a hora, dorme ou escreve em disco.
//!
//! O coordenador mexe no `State` e na `Session` (a escolha automática é um lance de verdade) e no
//! `Clock`, e **devolve** o que o servidor deve mandar e gravar (`Emitted`): os eventos na ordem
//! em que o Python os emite, as linhas do log de decisões (sem o `ts`) e os resultados dos lances
//! automáticos (o servidor guarda o último e o escreve no log de texto).

use super::{Clock, ClockKind, ClockStatus, TimeControl};
use crate::data::Action;
use crate::domain::state::{Game, Phase, State};
use crate::domain::wire::{player_id, selection_json};
use crate::engine::end_phase::upgrade_options;
use crate::engine::phases::planning_open_for_second_card;
use crate::engine::session::{CommandError, Session, SessionResult, py_repr};
use crate::engine::{Choice, Player, ReqKind, Request, Sel};
use serde_json::{Map, Value, json};
use std::fmt;

/// O teto de voltas do laço de prazos vencidos (`range(100)` do Python).
const MAX_ROUNDS: usize = 100;

/// Por que uma operação do relógio foi recusada. `Display` é o texto do `ValueError` do Python
/// (o `ERROR` que o autor recebe).
#[derive(Clone, Debug, PartialEq)]
pub enum ClockError {
    UnknownPlayer(String),
    AlreadyRunning,
    Paused,
    Suspended,
    Waiting,
    NotRunning,
    /// Algo que não deveria acontecer (a escolha automática não achou lance, o laço estourou).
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

/// O que as operações do coordenador produziram, na ordem do Python.
#[derive(Debug, Default)]
pub struct Emitted {
    /// `TIMER_EXPIRED` e os eventos dos lances automáticos, na ordem. É o que vai na frente dos
    /// eventos do resultado do comando (`merge_timer_events`) ou sozinho (`_deadline_worker`).
    pub events: Vec<Value>,
    /// As linhas do log de decisões (`timer_timeout`, `clock`, `clock_turn`), sem o `ts`.
    pub records: Vec<Value>,
    /// O resultado de cada lance automático, com a rodada e o turno **depois** dele (é com eles que
    /// o Python escreve a linha de fase no log de texto): vão ao log de texto, na ordem.
    pub results: Vec<(SessionResult, u16, u8)>,
}

/// A partida e o relógio, emprestados pelo tempo de uma operação.
pub struct Timed<'a> {
    pub game: &'a Game,
    pub st: &'a mut State,
    pub session: &'a mut Session,
    pub clock: &'a mut Clock,
    pub config: &'a TimeControl,
    /// Há uma proposta de override aberta: nenhum relógio anda enquanto a mesa decide.
    pub override_pending: bool,
    pub out: &'a mut Emitted,
}

/// O texto de `Player` para o `hero` de um registro e para a comparação de pedidos.
fn is_team(player: Player) -> bool {
    matches!(player, Player::Team(_))
}

impl Timed<'_> {
    fn round_turn(&self) -> (u16, u8) {
        (self.st.round, self.st.turn)
    }

    /// `_team_hero_ids`: os heróis do time de um pedido de time, na ordem da mesa.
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

    /// `_record_clock_event`: a linha `clock` do log (telemetria, não decisão).
    fn record_clock_event(&mut self, event: &str) {
        self.out.records.push(json!({
            "type": "clock",
            "event": event,
            "r": self.clock.turn_round,
            "t": self.clock.turn_number,
        }));
    }

    /// `_record_shared_turn_bank`: o banco de cada jogador na virada do turno compartilhado.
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

    /// `hid in state.pending_inputs`: o herói confirmou carta ou passou.
    fn committed(&self, hero: u8) -> bool {
        self.st.pending_inputs.iter().any(|(h, _)| *h == hero)
    }

    /// `_planning_complete`: confirmou e não tem a segunda carta em aberto (ultimate do Emmitt).
    fn planning_complete(&self, hero: u8) -> bool {
        self.committed(hero) && !planning_open_for_second_card(self.game, self.st, hero)
    }

    /// `set_player_ready`: atualiza a conferência de prontos e começa (ou retoma) quando todos
    /// estão prontos. `Ok(true)` quando o relógio andou.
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
            // A suspensão acontece depois de o motor entrar no turno seguinte e antes de as
            // reservas novas existirem: a conferência completa abre essa fronteira uma vez.
            self.clock.consecutive_automatic_turns = 0;
            let (round, turn) = self.round_turn();
            if self
                .clock
                .begin_shared_turn(self.config, u32::from(round), u32::from(turn), at)
            {
                self.record_shared_turn_bank();
            }
        } else if !unpausing {
            // Uma pausa por consenso pode ser concedida no meio do turno: retomar dela não abre
            // turno (devolveria o tempo já gasto e daria um segundo incremento de banco).
            self.record_shared_turn_bank();
        }
        self.reconcile(at);
        Ok(true)
    }

    /// `reconcile_game_clock`: põe os relógios pessoais a andar conforme a fase e o pedido em
    /// aberto.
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
            // A negociação de override (120 s) não é obra de quem joga: nenhum relógio pessoal
            // anda enquanto a proposta está aberta. Diferença de propósito do `rollback()`, que
            // nunca devolve tempo.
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
            if self.clock.enforce_timeouts
                && self.config.automatic_turn_limit > 0
                && i64::from(self.clock.consecutive_automatic_turns)
                    >= self.config.automatic_turn_limit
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
            // Um pedido de time esgotado continua ativo, para o coordenador aplicar já a única
            // escolha de todos.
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
            // Só quem é chamado no próprio turno pode pegar o bônus de uso único. Os pedidos da
            // virada do turno (fim de efeitos que expiram) correm sem dono de resolução e não o
            // consomem.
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

    /// `_timer_event`: o `TIMER_EXPIRED` como o `GameEvent.model_dump()` do Python.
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

    /// `_record_timeout`: a linha `timer_timeout` do log (é a decisão: o refazer não roda
    /// relógio).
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

    /// `_store_result`: guarda o resultado de um lance automático e os eventos dele.
    fn store(&mut self, result: SessionResult) {
        self.out.events.extend(result.events.iter().cloned());
        let (round, turn) = self.round_turn();
        self.out.results.push((result, round, turn));
    }

    /// `_apply_planning_timeout`: a carta sorteada da mão, ou o passe quando ela está vazia.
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
                // Com a segunda carta em aberto, o Python fecha o planejamento na sequência e
                // fica só com o resultado do fechamento.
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

    /// `_timeout_selection`: HOLD no pedido de ação, senão pular, senão a opção de passar, senão
    /// uma opção sorteada.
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

    /// `_apply_input_timeout`: a escolha automática de um pedido da resolução (ou de resposta).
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
        // Uma escolha automática da resolução é final: reaproveita o sinal de congelar do motor,
        // para os passos encadeados não oferecerem um desfazer que reabriria (ou sortearia de
        // novo) uma decisão que o tempo já tomou.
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

    /// `_upgrade_card_ids`: as cartas que o herói pode escolher no upgrade, na ordem dos pares.
    fn upgrade_card_ids(&self, hero: u8) -> Vec<String> {
        upgrade_options(self.game, self.st, hero)
            .iter()
            .flatten()
            .map(|c| self.game.cards[*c as usize].id.clone())
            .collect()
    }

    /// `_apply_level_up_timeout`: um tempo cobre todos os upgrades obrigatórios da fase; ao
    /// acabar, o resto das escolhas do jogador sai de uma vez.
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

    /// `apply_due_timeouts`: cobra o tempo até `at` e aplica cada decisão vencida. Só-aviso
    /// (`enforce_timeouts` falso) apenas cobra.
    pub fn apply_due_timeouts(
        &mut self,
        at: i64,
        pick: &mut dyn FnMut(usize) -> usize,
    ) -> Result<(), ClockError> {
        if self.clock.status != ClockStatus::Running {
            return Ok(());
        }
        if !self.clock.enforce_timeouts {
            // O relógio só de aviso cobra o tempo e para aí: o excesso é a saída toda. Também
            // não arma prazo; quem chega aqui são os caminhos que mexem na partida.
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
                // Cede a vez quando o dono do pedido muda. Uma partida de tempo zero agenda o
                // alvo seguinte com atraso 0 em vez de monopolizar uma reconciliação.
                return Ok(());
            }
        }
        Err(ClockError::Internal(
            "Timer timeout processing exceeded its safety limit".into(),
        ))
    }

    /// `prepare_timed_mutation`: cobra o tempo antes de aceitar um comando do cliente. Parada
    /// (início, suspensão, pausa) recusa o comando.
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

    /// `pause_game_for_consensus`: congela a partida depois de a mesa votar a pausa.
    pub fn pause_for_consensus(&mut self, hero_id: &str, at: i64) -> Result<(), ClockError> {
        if self.clock.status != ClockStatus::Running {
            return Err(ClockError::NotRunning);
        }
        self.clock.pause(at, hero_id);
        self.record_clock_event("PAUSED");
        Ok(())
    }

    /// `resume_timers`, de uma partida: depois de um reinício o tempo parado não é cobrado (o
    /// relógio é reancorado em `at`) e o relógio é reconciliado com o que o log refez.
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
            // O id de um pedido é correlação de transporte, e o do pedido refeito pode ser
            // outro: guarda a janela de resposta já concedida em vez de creditá-la de novo.
            self.clock.credited_response_request_ids.push(id);
        }
        self.clock.last_settled_at_ms = Some(at);
        self.reconcile(at);
    }

    /// O relógio depois de um rewind aprovado. O Python recria o relógio nesse ponto e o
    /// perde (defeito 2 de `docs/defeitos-do-python.md`); aqui ele continua o mesmo, com o
    /// que cada jogador já gastou. O que o rewind muda é o turno em que a mesa está: se a chave
    /// do turno do relógio não é a do estado refeito, o relógio entra no turno refeito com as
    /// reservas do turno cheias (a mesa vai jogá-lo de novo), **sem** novo incremento do banco
    /// e sem contar o turno como automático. Uma partida terminada que o rewind reabriu volta a
    /// andar.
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
        // Foi a mesa quem decidiu voltar: ninguém está ausente.
        self.clock.consecutive_automatic_turns = 0;
        self.clock.human_action_seen_this_turn = true;
        self.reconcile(at);
    }
}

/// `stop_clock_for_accepted_decision`: para os relógios ativos no recebimento de uma decisão
/// aceita, enquanto o servidor trabalha. A fase e o pedido que sobram são reconciliados no fim,
/// então o tempo de máquina nunca é cobrado de quem não podia pegar a vez. `at` só vale se o
/// relógio ainda não foi assentado.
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

/// `mark_human_action`: uma decisão de jogador aceita, não automática, neste turno.
pub fn mark_human_action(clock: &mut Clock) {
    if clock.status == ClockStatus::Running && !clock.human_action_seen_this_turn {
        clock.human_action_seen_this_turn = true;
        clock.revision += 1;
    }
}

/// `client_decision_timed_out`: a decisão deste cliente perdeu a corrida contra o prazo? Os
/// `events` são os `TIMER_EXPIRED` aplicados antes dela.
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
