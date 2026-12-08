//! A conta do relógio da partida (`goa2/domain/time_control.py`): as configurações, o estado de cada
//! jogador e a aritmética em milissegundos. **Pura**: o instante vem de fora (`now_ms`), nada aqui
//! lê a hora nem dorme. Quem decide quais relógios andam e o que fazer quando o tempo acaba é o
//! coordenador (`timed.rs`, a tradução de `goa2/server/time_control.py`).
//!
//! O relógio **não está no `State`**: é um campo da partida ao vivo do servidor, ao lado dele. O
//! treino não o cria e não paga nada. Como o rewind troca só o `State` e a sessão, o relógio
//! sobrevive a ele (o defeito 2 do Python, `docs/defeitos-do-python.md`).
//!
//! Os `ms` são `i64` (o `int` do Python); os ids de herói são o texto do Python (`hero_arien`),
//! porque o estado do relógio vai inteiro para o disco e para a visão.

use serde_json::{Map, Value, json};

/// `MAX_TIME_CONTROL_SECONDS`: 24 horas.
pub const MAX_SECONDS: i64 = 24 * 60 * 60;

pub mod timed;

/// `TimeControlConfig`: os tempos de uma partida com relógio, em segundos.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeControl {
    pub planning_allowance_seconds: i64,
    pub resolution_allowance_seconds: i64,
    /// Bônus de uso único do primeiro ator primário da resolução de cada turno compartilhado.
    pub initiative_bonus_seconds: i64,
    pub response_grant_seconds: i64,
    pub initial_time_bank_seconds: i64,
    pub time_bank_increment_seconds: i64,
    pub max_time_bank_seconds: i64,
    pub upgrade_allowance_seconds: i64,
    /// Turnos compartilhados seguidos sem decisão humana antes de suspender a partida; 0 desliga.
    pub automatic_turn_limit: i64,
    /// Falso: os relógios só avisam. Ninguém decide por quem estoura, e o excesso se acumula.
    pub enforce_timeouts: bool,
}

/// Um erro de validação no formato do Pydantic (`type`, `loc`, `msg`, `input`, `ctx`). O `loc` é
/// relativo ao objeto (o REST põe `body` e `time_control` na frente).
#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub kind: &'static str,
    pub loc: Vec<String>,
    pub msg: String,
    pub input: Value,
    pub ctx: Option<Value>,
}

impl Issue {
    /// O erro como o FastAPI o devolve, com `prefix` na frente do `loc`. Dois formatos mudam no
    /// corpo de uma requisição (conferido contra o Python): um valor que não é objeto vira
    /// `model_attributes_type` (o campo é validado a partir de atributos), e o `ctx.error` de um
    /// `ValueError` sai como `{}` (o FastAPI serializa a exceção, não o texto dela).
    pub fn to_json(&self, prefix: &[&str]) -> Value {
        let loc: Vec<Value> = prefix
            .iter()
            .map(|p| json!(p))
            .chain(self.loc.iter().map(|p| json!(p)))
            .collect();
        let (kind, msg, ctx) = match self.kind {
            "model_type" => (
                "model_attributes_type",
                "Input should be a valid dictionary or object to extract fields from".to_string(),
                None,
            ),
            "value_error" => ("value_error", self.msg.clone(), Some(json!({"error": {}}))),
            kind => (kind, self.msg.clone(), self.ctx.clone()),
        };
        let mut m = Map::new();
        m.insert("type".into(), json!(kind));
        m.insert("loc".into(), Value::Array(loc));
        m.insert("msg".into(), json!(msg));
        m.insert("input".into(), self.input.clone());
        if let Some(ctx) = ctx {
            m.insert("ctx".into(), ctx);
        }
        Value::Object(m)
    }
}

/// `int` do Pydantic no modo padrão: inteiro, decimal sem parte fracionária, texto numérico
/// (com sinal, ou decimal de fração zero) e `bool`.
fn lax_int(value: &Value) -> Result<i64, (&'static str, &'static str)> {
    const NOT_INT: (&str, &str) = (
        "int_parsing",
        "Input should be a valid integer, unable to parse string as an integer",
    );
    match value {
        Value::Bool(b) => Ok(i64::from(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                return Ok(i);
            }
            if n.as_u64().is_some() {
                // Acima de `i64`: o Python aceita e o teto da faixa recusa depois.
                return Ok(i64::MAX);
            }
            match n.as_f64() {
                Some(f) if f.abs() >= 1.0e19 => Err((
                    "int_parsing_size",
                    "Unable to parse input string as an integer, exceeded maximum size",
                )),
                Some(f) if f.fract() == 0.0 => Ok(f as i64),
                _ => Err((
                    "int_from_float",
                    "Input should be a valid integer, got a number with a fractional part",
                )),
            }
        }
        Value::String(s) => {
            let s = s.trim();
            let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
            if !fraction.bytes().all(|b| b == b'0') {
                return Err(NOT_INT);
            }
            match whole.parse::<i128>() {
                Ok(n) => Ok(i64::try_from(n).unwrap_or(if n < 0 { i64::MIN } else { i64::MAX })),
                Err(_) => Err(NOT_INT),
            }
        }
        _ => Err(("int_type", "Input should be a valid integer")),
    }
}

/// `bool` do Pydantic no modo padrão.
fn lax_bool(value: &Value) -> Result<bool, (&'static str, &'static str)> {
    const UNKNOWN: (&str, &str) = (
        "bool_parsing",
        "Input should be a valid boolean, unable to interpret input",
    );
    match value {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => match n.as_f64() {
            Some(0.0) => Ok(false),
            Some(1.0) => Ok(true),
            _ if n.is_i64() || n.is_u64() => Err(UNKNOWN),
            _ => Err(("bool_type", "Input should be a valid boolean")),
        },
        Value::String(s) => match s.to_lowercase().as_str() {
            "true" | "t" | "yes" | "y" | "on" | "1" => Ok(true),
            "false" | "f" | "no" | "n" | "off" | "0" => Ok(false),
            _ => Err(UNKNOWN),
        },
        _ => Err(("bool_type", "Input should be a valid boolean")),
    }
}

impl TimeControl {
    /// `TimeControlConfig.model_validate`: os campos, os limites e o teto do banco, com os erros
    /// no formato do Pydantic. Campo a mais é ignorado, como no Python.
    pub fn validate(value: &Value) -> Result<TimeControl, Vec<Issue>> {
        let Value::Object(obj) = value else {
            return Err(vec![Issue {
                kind: "model_type",
                loc: Vec::new(),
                msg: "Input should be a valid dictionary or instance of TimeControlConfig".into(),
                input: value.clone(),
                ctx: Some(json!({"class_name": "TimeControlConfig"})),
            }]);
        };
        let mut issues = Vec::new();
        // (campo, obrigatório, padrão, teto)
        const FIELDS: [(&str, bool, i64, i64); 9] = [
            ("planning_allowance_seconds", true, 0, MAX_SECONDS),
            ("resolution_allowance_seconds", true, 0, MAX_SECONDS),
            ("initiative_bonus_seconds", false, 0, MAX_SECONDS),
            ("response_grant_seconds", true, 0, MAX_SECONDS),
            ("initial_time_bank_seconds", true, 0, MAX_SECONDS),
            ("time_bank_increment_seconds", true, 0, MAX_SECONDS),
            ("max_time_bank_seconds", true, 0, MAX_SECONDS),
            ("upgrade_allowance_seconds", true, 0, MAX_SECONDS),
            ("automatic_turn_limit", false, 2, 100),
        ];
        let mut got = [0i64; 9];
        for (i, (name, required, default, max)) in FIELDS.iter().enumerate() {
            let loc = vec![(*name).to_string()];
            match obj.get(*name) {
                None if *required => issues.push(Issue {
                    kind: "missing",
                    loc,
                    msg: "Field required".into(),
                    input: value.clone(),
                    ctx: None,
                }),
                None => got[i] = *default,
                Some(v) => match lax_int(v) {
                    Err((kind, msg)) => issues.push(Issue {
                        kind,
                        loc,
                        msg: msg.into(),
                        input: v.clone(),
                        ctx: None,
                    }),
                    Ok(n) if n < 0 => issues.push(Issue {
                        kind: "greater_than_equal",
                        loc,
                        msg: "Input should be greater than or equal to 0".into(),
                        input: v.clone(),
                        ctx: Some(json!({"ge": 0})),
                    }),
                    Ok(n) if n > *max => issues.push(Issue {
                        kind: "less_than_equal",
                        loc,
                        msg: format!("Input should be less than or equal to {max}"),
                        input: v.clone(),
                        ctx: Some(json!({"le": max})),
                    }),
                    Ok(n) => got[i] = n,
                },
            }
        }
        let mut enforce = true;
        if let Some(v) = obj.get("enforce_timeouts") {
            match lax_bool(v) {
                Ok(b) => enforce = b,
                Err((kind, msg)) => issues.push(Issue {
                    kind,
                    loc: vec!["enforce_timeouts".into()],
                    msg: msg.into(),
                    input: v.clone(),
                    ctx: None,
                }),
            }
        }
        if issues.is_empty() && got[6] < got[4] {
            let why = "max_time_bank_seconds must be greater than or equal to \
                       initial_time_bank_seconds";
            issues.push(Issue {
                kind: "value_error",
                loc: Vec::new(),
                msg: format!("Value error, {why}"),
                input: value.clone(),
                ctx: Some(json!({"error": why})),
            });
        }
        if !issues.is_empty() {
            return Err(issues);
        }
        Ok(TimeControl {
            planning_allowance_seconds: got[0],
            resolution_allowance_seconds: got[1],
            initiative_bonus_seconds: got[2],
            response_grant_seconds: got[3],
            initial_time_bank_seconds: got[4],
            time_bank_increment_seconds: got[5],
            max_time_bank_seconds: got[6],
            upgrade_allowance_seconds: got[7],
            automatic_turn_limit: got[8],
            enforce_timeouts: enforce,
        })
    }

    /// `model_dump(mode="json")`: as chaves na ordem do Python.
    pub fn to_json(&self) -> Value {
        json!({
            "planning_allowance_seconds": self.planning_allowance_seconds,
            "resolution_allowance_seconds": self.resolution_allowance_seconds,
            "initiative_bonus_seconds": self.initiative_bonus_seconds,
            "response_grant_seconds": self.response_grant_seconds,
            "initial_time_bank_seconds": self.initial_time_bank_seconds,
            "time_bank_increment_seconds": self.time_bank_increment_seconds,
            "max_time_bank_seconds": self.max_time_bank_seconds,
            "upgrade_allowance_seconds": self.upgrade_allowance_seconds,
            "automatic_turn_limit": self.automatic_turn_limit,
            "enforce_timeouts": self.enforce_timeouts,
        })
    }

    fn ms(seconds: i64) -> i64 {
        seconds * 1000
    }

    pub fn planning_ms(&self) -> i64 {
        Self::ms(self.planning_allowance_seconds)
    }

    pub fn resolution_ms(&self) -> i64 {
        Self::ms(self.resolution_allowance_seconds)
    }

    pub fn initiative_bonus_ms(&self) -> i64 {
        Self::ms(self.initiative_bonus_seconds)
    }

    pub fn response_grant_ms(&self) -> i64 {
        Self::ms(self.response_grant_seconds)
    }

    pub fn initial_bank_ms(&self) -> i64 {
        Self::ms(self.initial_time_bank_seconds)
    }

    pub fn bank_increment_ms(&self) -> i64 {
        Self::ms(self.time_bank_increment_seconds)
    }

    pub fn max_bank_ms(&self) -> i64 {
        Self::ms(self.max_time_bank_seconds)
    }

    pub fn upgrade_ms(&self) -> i64 {
        Self::ms(self.upgrade_allowance_seconds)
    }
}

/// `ClockStatus`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ClockStatus {
    WaitingForPlayers,
    SuspendedForInactivity,
    Paused,
    Running,
    Finished,
}

impl ClockStatus {
    pub fn name(self) -> &'static str {
        match self {
            ClockStatus::WaitingForPlayers => "WAITING_FOR_PLAYERS",
            ClockStatus::SuspendedForInactivity => "SUSPENDED_FOR_INACTIVITY",
            ClockStatus::Paused => "PAUSED",
            ClockStatus::Running => "RUNNING",
            ClockStatus::Finished => "FINISHED",
        }
    }

    pub fn from_name(name: &str) -> Option<ClockStatus> {
        [
            ClockStatus::WaitingForPlayers,
            ClockStatus::SuspendedForInactivity,
            ClockStatus::Paused,
            ClockStatus::Running,
            ClockStatus::Finished,
        ]
        .into_iter()
        .find(|s| s.name() == name)
    }

    /// A partida ainda espera os jogadores (início, suspensão ou pausa): ninguém joga.
    pub fn is_waiting(self) -> bool {
        matches!(
            self,
            ClockStatus::WaitingForPlayers
                | ClockStatus::SuspendedForInactivity
                | ClockStatus::Paused
        )
    }
}

/// `ClockKind`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ClockKind {
    Planning,
    Resolution,
    Response,
    LevelUp,
}

impl ClockKind {
    pub fn name(self) -> &'static str {
        match self {
            ClockKind::Planning => "PLANNING",
            ClockKind::Resolution => "RESOLUTION",
            ClockKind::Response => "RESPONSE",
            ClockKind::LevelUp => "LEVEL_UP",
        }
    }

    pub fn from_name(name: &str) -> Option<ClockKind> {
        [
            ClockKind::Planning,
            ClockKind::Resolution,
            ClockKind::Response,
            ClockKind::LevelUp,
        ]
        .into_iter()
        .find(|k| k.name() == name)
    }

    /// `_spending_fields`: de onde o tempo sai, na ordem.
    fn spends(self) -> &'static [Pool] {
        match self {
            ClockKind::Planning => &[Pool::Planning, Pool::Bank],
            ClockKind::Resolution => &[Pool::InitiativeBonus, Pool::Resolution, Pool::Bank],
            ClockKind::Response => &[Pool::Response, Pool::Resolution, Pool::Bank],
            ClockKind::LevelUp => &[Pool::Upgrade, Pool::Bank],
        }
    }
}

#[derive(Copy, Clone)]
enum Pool {
    Planning,
    Resolution,
    InitiativeBonus,
    Response,
    Upgrade,
    Bank,
}

/// `PlayerClockState`. Todos os tempos são `>= 0`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayerClock {
    pub planning_allowance_ms: i64,
    pub resolution_allowance_ms: i64,
    pub initiative_bonus_ms: i64,
    pub response_time_ms: i64,
    pub upgrade_allowance_ms: i64,
    pub time_bank_ms: i64,
    /// O que passou depois de todos os bancos secarem, numa partida só de aviso. Aparece como
    /// banco negativo; fica à parte para cada banco manter o piso em zero.
    pub overrun_ms: i64,
    pub planning_complete: bool,
    pub planning_locked_by_timeout: bool,
}

impl PlayerClock {
    fn pool(&mut self, pool: Pool) -> &mut i64 {
        match pool {
            Pool::Planning => &mut self.planning_allowance_ms,
            Pool::Resolution => &mut self.resolution_allowance_ms,
            Pool::InitiativeBonus => &mut self.initiative_bonus_ms,
            Pool::Response => &mut self.response_time_ms,
            Pool::Upgrade => &mut self.upgrade_allowance_ms,
            Pool::Bank => &mut self.time_bank_ms,
        }
    }

    fn pool_value(&self, pool: Pool) -> i64 {
        match pool {
            Pool::Planning => self.planning_allowance_ms,
            Pool::Resolution => self.resolution_allowance_ms,
            Pool::InitiativeBonus => self.initiative_bonus_ms,
            Pool::Response => self.response_time_ms,
            Pool::Upgrade => self.upgrade_allowance_ms,
            Pool::Bank => self.time_bank_ms,
        }
    }

    /// `usable_time_ms`: tudo o que `kind` pode gastar.
    pub fn usable_ms(&self, kind: ClockKind) -> i64 {
        kind.spends().iter().map(|p| self.pool_value(*p)).sum()
    }

    /// `spend_time`: gasta de cada reserva na ordem; o que sobra vai para o excesso se `overrun`.
    pub fn spend(&mut self, kind: ClockKind, elapsed_ms: i64, overrun: bool) {
        let mut remaining = elapsed_ms.max(0);
        for pool in kind.spends() {
            let slot = self.pool(*pool);
            let used = (*slot).min(remaining);
            *slot -= used;
            remaining -= used;
            if remaining == 0 {
                break;
            }
        }
        if remaining > 0 && overrun {
            self.overrun_ms += remaining;
        }
    }

    fn to_json(&self, running: bool) -> Value {
        json!({
            "planning_allowance_ms": self.planning_allowance_ms,
            "resolution_allowance_ms": self.resolution_allowance_ms,
            "initiative_bonus_ms": self.initiative_bonus_ms,
            "response_time_ms": self.response_time_ms,
            "upgrade_allowance_ms": self.upgrade_allowance_ms,
            "time_bank_ms": self.time_bank_ms,
            "overrun_ms": self.overrun_ms,
            "planning_complete": self.planning_complete,
            "planning_locked_by_timeout": self.planning_locked_by_timeout,
            "running": running,
        })
    }
}

/// `GameClockState`.
#[derive(Clone, Debug, PartialEq)]
pub struct Clock {
    pub status: ClockStatus,
    /// Copiado da configuração na criação: o assentamento só recebe o relógio.
    pub enforce_timeouts: bool,
    pub ready_hero_ids: Vec<String>,
    pub turn_round: u32,
    pub turn_number: u32,
    pub initiative_bonus_hero_id: Option<String>,
    pub level_up_round: Option<u32>,
    /// Na ordem da mesa (vermelhos, depois azuis).
    pub players: Vec<(String, PlayerClock)>,
    pub active_kind: Option<ClockKind>,
    /// Quem está gastando tempo agora.
    pub active_hero_ids: Vec<String>,
    /// Quem deve decidir (pode ser mais gente que a que gasta, num pedido de time).
    pub active_decision_hero_ids: Vec<String>,
    pub active_request_id: Option<String>,
    /// Os pedidos que já deram tempo de resposta: um por turno compartilhado, esvazia na virada.
    pub credited_response_request_ids: Vec<String>,
    pub pause_requested_by: Option<String>,
    pub paused_at_ms: Option<i64>,
    pub human_action_seen_this_turn: bool,
    pub consecutive_automatic_turns: u32,
    pub last_settled_at_ms: Option<i64>,
    pub revision: u64,
}

impl Clock {
    /// `create_game_clock`: o relógio de uma partida com tempo, esperando os jogadores.
    pub fn new(
        config: &TimeControl,
        hero_ids: impl IntoIterator<Item = String>,
        round: u32,
        turn: u32,
    ) -> Clock {
        Clock {
            status: ClockStatus::WaitingForPlayers,
            enforce_timeouts: config.enforce_timeouts,
            ready_hero_ids: Vec::new(),
            turn_round: round,
            turn_number: turn,
            initiative_bonus_hero_id: None,
            level_up_round: None,
            players: hero_ids
                .into_iter()
                .map(|id| {
                    (
                        id,
                        PlayerClock {
                            planning_allowance_ms: config.planning_ms(),
                            resolution_allowance_ms: config.resolution_ms(),
                            time_bank_ms: config.initial_bank_ms(),
                            ..PlayerClock::default()
                        },
                    )
                })
                .collect(),
            active_kind: None,
            active_hero_ids: Vec::new(),
            active_decision_hero_ids: Vec::new(),
            active_request_id: None,
            credited_response_request_ids: Vec::new(),
            pause_requested_by: None,
            paused_at_ms: None,
            human_action_seen_this_turn: false,
            consecutive_automatic_turns: 0,
            last_settled_at_ms: None,
            revision: 0,
        }
    }

    pub fn player(&self, hero_id: &str) -> Option<&PlayerClock> {
        self.players
            .iter()
            .find(|(id, _)| id == hero_id)
            .map(|(_, p)| p)
    }

    pub fn player_mut(&mut self, hero_id: &str) -> Option<&mut PlayerClock> {
        self.players
            .iter_mut()
            .find(|(id, _)| id == hero_id)
            .map(|(_, p)| p)
    }

    fn has_player(&self, hero_id: &str) -> bool {
        self.players.iter().any(|(id, _)| id == hero_id)
    }

    fn clear_active(&mut self) {
        self.active_kind = None;
        self.active_hero_ids.clear();
        self.active_decision_hero_ids.clear();
        self.active_request_id = None;
    }

    /// `start_game_clock`.
    pub fn start(&mut self, now_ms: i64) {
        self.status = ClockStatus::Running;
        self.last_settled_at_ms = Some(now_ms);
        self.revision += 1;
    }

    /// `finish_game_clock`.
    pub fn finish(&mut self, now_ms: i64) {
        self.settle(now_ms);
        self.status = ClockStatus::Finished;
        self.clear_active();
        self.last_settled_at_ms = Some(now_ms);
        self.revision += 1;
    }

    /// `begin_shared_turn`: zera as reservas do turno e dá o incremento do banco, uma vez por
    /// turno. `false` se o turno já era o do relógio.
    pub fn begin_shared_turn(
        &mut self,
        config: &TimeControl,
        round: u32,
        turn: u32,
        now_ms: i64,
    ) -> bool {
        self.enter_turn(config, round, turn, now_ms, true)
    }

    /// O mesmo que `begin_shared_turn`, sem o incremento do banco: a mesa volta a um turno que
    /// já jogou (rewind) e joga de novo com as reservas do turno cheias, mas o banco que cada um
    /// gastou continua gasto. Não existe no Python, que perde o relógio no rewind.
    pub fn restart_turn(
        &mut self,
        config: &TimeControl,
        round: u32,
        turn: u32,
        now_ms: i64,
    ) -> bool {
        self.enter_turn(config, round, turn, now_ms, false)
    }

    fn enter_turn(
        &mut self,
        config: &TimeControl,
        round: u32,
        turn: u32,
        now_ms: i64,
        increment: bool,
    ) -> bool {
        if (self.turn_round, self.turn_number) == (round, turn) {
            return false;
        }
        self.settle(now_ms);
        self.turn_round = round;
        self.turn_number = turn;
        self.level_up_round = None;
        self.initiative_bonus_hero_id = None;
        self.credited_response_request_ids.clear();
        self.human_action_seen_this_turn = false;
        for (_, p) in &mut self.players {
            p.planning_allowance_ms = config.planning_ms();
            p.resolution_allowance_ms = config.resolution_ms();
            p.initiative_bonus_ms = 0;
            p.response_time_ms = 0;
            p.upgrade_allowance_ms = 0;
            p.planning_complete = false;
            p.planning_locked_by_timeout = false;
            // Banco negativo é dívida: o incremento a paga antes de encher a reserva.
            let credit = if increment {
                config.bank_increment_ms()
            } else {
                0
            };
            let repaid = p.overrun_ms.min(credit);
            p.overrun_ms -= repaid;
            p.time_bank_ms = config.max_bank_ms().min(p.time_bank_ms + credit - repaid);
        }
        self.clear_active();
        self.last_settled_at_ms = Some(now_ms);
        self.revision += 1;
        true
    }

    /// `grant_initiative_bonus`: o bônus do primeiro ator primário da resolução.
    pub fn grant_initiative_bonus(&mut self, config: &TimeControl, hero_id: &str) -> bool {
        if self.initiative_bonus_hero_id.is_some() {
            return false;
        }
        let Some(player) = self.player_mut(hero_id) else {
            return false;
        };
        player.initiative_bonus_ms = config.initiative_bonus_ms();
        self.initiative_bonus_hero_id = Some(hero_id.to_string());
        self.revision += 1;
        true
    }

    /// `suspend_game_clock_for_inactivity`.
    pub fn suspend_for_inactivity(&mut self, now_ms: i64) {
        self.settle(now_ms);
        self.status = ClockStatus::SuspendedForInactivity;
        self.ready_hero_ids.clear();
        self.clear_active();
        self.last_settled_at_ms = Some(now_ms);
        self.revision += 1;
    }

    /// `pause_game_clock`: a mesa votou pausar; só uma conferência de prontos inteira retoma.
    pub fn pause(&mut self, now_ms: i64, requested_by: &str) {
        self.settle(now_ms);
        self.status = ClockStatus::Paused;
        self.pause_requested_by = Some(requested_by.to_string());
        self.paused_at_ms = Some(now_ms);
        self.ready_hero_ids.clear();
        self.clear_active();
        self.last_settled_at_ms = Some(now_ms);
        self.revision += 1;
    }

    /// `begin_level_up`: um tempo de upgrade por jogador nesta fase.
    pub fn begin_level_up(&mut self, config: &TimeControl, round: u32) -> bool {
        if self.level_up_round == Some(round) {
            return false;
        }
        for (_, p) in &mut self.players {
            p.upgrade_allowance_ms = config.upgrade_ms();
        }
        self.level_up_round = Some(round);
        self.revision += 1;
        true
    }

    /// `grant_response_time`: credita um pedido de verdade uma vez, não uma por visão.
    pub fn grant_response_time(
        &mut self,
        config: &TimeControl,
        request_id: &str,
        hero_ids: &[String],
    ) -> bool {
        if self
            .credited_response_request_ids
            .iter()
            .any(|r| r == request_id)
        {
            return false;
        }
        for hero_id in hero_ids {
            if let Some(p) = self.player_mut(hero_id) {
                p.response_time_ms += config.response_grant_ms();
            }
        }
        self.credited_response_request_ids
            .push(request_id.to_string());
        self.revision += 1;
        true
    }

    /// `activate_clocks`: assenta os alvos de antes e troca pelos novos. `decision`: quem decide, se
    /// diferente de quem gasta (`None` é o mesmo grupo).
    pub fn activate(
        &mut self,
        kind: Option<ClockKind>,
        hero_ids: &[String],
        request_id: Option<&str>,
        now_ms: i64,
        decision: Option<&[String]>,
    ) {
        self.settle(now_ms);
        let next_ids: Vec<String> = hero_ids
            .iter()
            .filter(|h| self.has_player(h))
            .cloned()
            .collect();
        let next_decision: Vec<String> = match decision {
            Some(d) => d.iter().filter(|h| self.has_player(h)).cloned().collect(),
            None => next_ids.clone(),
        };
        let changed = self.active_kind != kind
            || self.active_hero_ids != next_ids
            || self.active_decision_hero_ids != next_decision
            || self.active_request_id.as_deref() != request_id;
        self.active_kind = kind;
        self.active_hero_ids = next_ids;
        self.active_decision_hero_ids = next_decision;
        self.active_request_id = request_id.map(str::to_string);
        self.last_settled_at_ms = Some(now_ms);
        if changed {
            self.revision += 1;
        }
    }

    /// `settle_clock`: cobra de cada relógio ativo o tempo até `now_ms`. Devolve o que passou.
    pub fn settle(&mut self, now_ms: i64) -> i64 {
        let elapsed = self
            .last_settled_at_ms
            .map_or(0, |previous| (now_ms - previous).max(0));
        if elapsed > 0
            && self.status == ClockStatus::Running
            && let Some(kind) = self.active_kind
        {
            let overrun = !self.enforce_timeouts;
            let Clock {
                players,
                active_hero_ids,
                ..
            } = self;
            for hero_id in active_hero_ids.iter() {
                if let Some((_, p)) = players.iter_mut().find(|(id, _)| id == hero_id) {
                    p.spend(kind, elapsed, overrun);
                }
            }
        }
        self.last_settled_at_ms = Some(now_ms);
        elapsed
    }

    /// `exhausted_active_hero_ids`: quem está ativo e já não tem tempo.
    pub fn exhausted_active(&self) -> Vec<String> {
        let Some(kind) = self.active_kind else {
            return Vec::new();
        };
        self.active_hero_ids
            .iter()
            .filter(|h| self.player(h).is_some_and(|p| p.usable_ms(kind) == 0))
            .cloned()
            .collect()
    }

    /// `milliseconds_until_next_exhaustion`: quando o próximo jogador ativo fica sem tempo, ou
    /// `None` se nada age sobre isso (partida só de aviso, parada, ninguém ativo).
    pub fn ms_until_next_exhaustion(&self) -> Option<i64> {
        if !self.enforce_timeouts || self.status != ClockStatus::Running {
            return None;
        }
        let kind = self.active_kind?;
        self.active_hero_ids
            .iter()
            .filter_map(|h| self.player(h))
            .map(|p| p.usable_ms(kind))
            .min()
    }

    /// `public_clock_view`: a foto pública, extrapolada até `now_ms`, sem mexer no estado.
    pub fn public_view(&self, now_ms: i64) -> Value {
        let mut projected = self.clone();
        projected.settle(now_ms);
        let active = projected.active_kind.map(|kind| {
            json!({
                "kind": kind.name(),
                "request_id": projected.active_request_id,
                "hero_ids": projected.active_decision_hero_ids,
                "running_hero_ids": projected.active_hero_ids,
            })
        });
        let pause = (projected.status == ClockStatus::Paused).then(|| {
            json!({
                "requested_by": projected.pause_requested_by,
                "since_ms": projected.paused_at_ms,
            })
        });
        let running_clock =
            projected.status == ClockStatus::Running && projected.active_kind.is_some();
        let players: Map<String, Value> = projected
            .players
            .iter()
            .map(|(id, p)| {
                let running = running_clock && projected.active_hero_ids.iter().any(|a| a == id);
                (id.clone(), p.to_json(running))
            })
            .collect();
        json!({
            "status": projected.status.name(),
            "enforce_timeouts": projected.enforce_timeouts,
            "server_now_ms": now_ms,
            "pause": pause,
            "turn_key": {"round": projected.turn_round, "turn": projected.turn_number},
            "ready_hero_ids": projected.ready_hero_ids,
            "active": active,
            "players": players,
        })
    }

    /// O estado inteiro para o disco (o que um reinício precisa para continuar a conta).
    pub fn to_json(&self) -> Value {
        let players: Map<String, Value> = self
            .players
            .iter()
            .map(|(id, p)| {
                let mut v = p.to_json(false);
                if let Some(o) = v.as_object_mut() {
                    o.remove("running");
                }
                (id.clone(), v)
            })
            .collect();
        json!({
            "status": self.status.name(),
            "enforce_timeouts": self.enforce_timeouts,
            "ready_hero_ids": self.ready_hero_ids,
            "turn_round": self.turn_round,
            "turn_number": self.turn_number,
            "initiative_bonus_hero_id": self.initiative_bonus_hero_id,
            "level_up_round": self.level_up_round,
            "players": players,
            "active_kind": self.active_kind.map(ClockKind::name),
            "active_hero_ids": self.active_hero_ids,
            "active_decision_hero_ids": self.active_decision_hero_ids,
            "active_request_id": self.active_request_id,
            "credited_response_request_ids": self.credited_response_request_ids,
            "pause_requested_by": self.pause_requested_by,
            "paused_at_ms": self.paused_at_ms,
            "human_action_seen_this_turn": self.human_action_seen_this_turn,
            "consecutive_automatic_turns": self.consecutive_automatic_turns,
            "last_settled_at_ms": self.last_settled_at_ms,
            "revision": self.revision,
        })
    }

    /// A volta de `to_json`. `None` se o arquivo não é um relógio (o servidor recria o relógio
    /// do zero e avisa).
    pub fn from_json(value: &Value) -> Option<Clock> {
        let o = value.as_object()?;
        let strings = |key: &str| -> Option<Vec<String>> {
            o.get(key)?
                .as_array()?
                .iter()
                .map(|v| v.as_str().map(str::to_string))
                .collect()
        };
        let int = |v: &Value, key: &str| v.get(key)?.as_i64();
        let opt_string = |key: &str| o.get(key).and_then(Value::as_str).map(str::to_string);
        let mut players = Vec::new();
        for (id, p) in o.get("players")?.as_object()? {
            players.push((
                id.clone(),
                PlayerClock {
                    planning_allowance_ms: int(p, "planning_allowance_ms")?,
                    resolution_allowance_ms: int(p, "resolution_allowance_ms")?,
                    initiative_bonus_ms: int(p, "initiative_bonus_ms")?,
                    response_time_ms: int(p, "response_time_ms")?,
                    upgrade_allowance_ms: int(p, "upgrade_allowance_ms")?,
                    time_bank_ms: int(p, "time_bank_ms")?,
                    overrun_ms: int(p, "overrun_ms")?,
                    planning_complete: p.get("planning_complete")?.as_bool()?,
                    planning_locked_by_timeout: p.get("planning_locked_by_timeout")?.as_bool()?,
                },
            ));
        }
        Some(Clock {
            status: ClockStatus::from_name(o.get("status")?.as_str()?)?,
            enforce_timeouts: o.get("enforce_timeouts")?.as_bool()?,
            ready_hero_ids: strings("ready_hero_ids")?,
            turn_round: u32::try_from(o.get("turn_round")?.as_u64()?).ok()?,
            turn_number: u32::try_from(o.get("turn_number")?.as_u64()?).ok()?,
            initiative_bonus_hero_id: opt_string("initiative_bonus_hero_id"),
            level_up_round: o
                .get("level_up_round")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok()),
            players,
            active_kind: match o.get("active_kind") {
                Some(Value::String(k)) => Some(ClockKind::from_name(k)?),
                _ => None,
            },
            active_hero_ids: strings("active_hero_ids")?,
            active_decision_hero_ids: strings("active_decision_hero_ids")?,
            active_request_id: opt_string("active_request_id"),
            credited_response_request_ids: strings("credited_response_request_ids")?,
            pause_requested_by: opt_string("pause_requested_by"),
            paused_at_ms: o.get("paused_at_ms").and_then(Value::as_i64),
            human_action_seen_this_turn: o.get("human_action_seen_this_turn")?.as_bool()?,
            consecutive_automatic_turns: u32::try_from(
                o.get("consecutive_automatic_turns")?.as_u64()?,
            )
            .ok()?,
            last_settled_at_ms: o.get("last_settled_at_ms").and_then(Value::as_i64),
            revision: o.get("revision")?.as_u64()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> TimeControl {
        TimeControl::validate(&json!({
            "planning_allowance_seconds": 10,
            "resolution_allowance_seconds": 5,
            "response_grant_seconds": 3,
            "initial_time_bank_seconds": 20,
            "time_bank_increment_seconds": 4,
            "max_time_bank_seconds": 30,
            "upgrade_allowance_seconds": 6,
            "initiative_bonus_seconds": 2,
        }))
        .expect("válida")
    }

    fn running() -> Clock {
        let mut clock = Clock::new(&config(), ["a".to_string(), "b".to_string()], 1, 1);
        clock.start(1_000);
        clock
    }

    #[test]
    fn spending_goes_through_the_pools_in_order_and_stops_at_zero() {
        let mut p = PlayerClock {
            planning_allowance_ms: 100,
            time_bank_ms: 50,
            ..PlayerClock::default()
        };
        p.spend(ClockKind::Planning, 120, false);
        assert_eq!((p.planning_allowance_ms, p.time_bank_ms), (0, 30));
        p.spend(ClockKind::Planning, 100, false);
        assert_eq!((p.time_bank_ms, p.overrun_ms), (0, 0));
        // Só de aviso: o que não coube vira excesso.
        p.spend(ClockKind::Planning, 40, true);
        assert_eq!(p.overrun_ms, 40);
        assert_eq!(p.usable_ms(ClockKind::Planning), 0);
    }

    #[test]
    fn settle_charges_only_the_active_heroes_and_only_while_running() {
        let mut c = running();
        c.activate(
            Some(ClockKind::Planning),
            &["a".to_string()],
            None,
            1_000,
            None,
        );
        assert_eq!(c.settle(1_400), 400);
        assert_eq!(c.player("a").map(|p| p.planning_allowance_ms), Some(9_600));
        assert_eq!(c.player("b").map(|p| p.planning_allowance_ms), Some(10_000));
        // O instante andando para trás não cobra nem devolve nada (e reancora, como o Python).
        assert_eq!(c.settle(1_000), 0);
        assert_eq!(c.player("a").map(|p| p.planning_allowance_ms), Some(9_600));
        // Pausado, o tempo passa e ninguém paga.
        c.pause(1_000, "a");
        c.settle(5_000);
        assert_eq!(c.player("a").map(|p| p.planning_allowance_ms), Some(9_600));
    }

    #[test]
    fn a_new_shared_turn_refills_and_repays_the_overrun_before_the_bank() {
        let cfg = config();
        let mut c = running();
        c.players[0].1.overrun_ms = 1_500;
        c.players[0].1.time_bank_ms = 0;
        assert!(c.begin_shared_turn(&cfg, 1, 2, 2_000));
        // Incremento de 4 s: paga 1,5 s de dívida e põe 2,5 s no banco.
        let a = c.player("a").expect("a");
        assert_eq!((a.overrun_ms, a.time_bank_ms), (0, 2_500));
        // O teto do banco vale.
        assert_eq!(c.player("b").map(|p| p.time_bank_ms), Some(24_000));
        c.begin_shared_turn(&cfg, 2, 1, 3_000);
        c.begin_shared_turn(&cfg, 2, 2, 4_000);
        assert_eq!(c.player("b").map(|p| p.time_bank_ms), Some(30_000));
        // Mesmo turno: nada.
        assert!(!c.begin_shared_turn(&cfg, 2, 2, 5_000));
    }

    #[test]
    fn the_exhaustion_deadline_is_the_smallest_usable_time_of_the_active_heroes() {
        let mut c = running();
        c.activate(
            Some(ClockKind::Planning),
            &["a".to_string(), "b".to_string()],
            None,
            1_000,
            None,
        );
        c.settle(1_000 + 25_000);
        // `a` e `b` gastaram 10 s da reserva e 15 s do banco: restam 5 s de banco.
        assert_eq!(c.ms_until_next_exhaustion(), Some(5_000));
        c.settle(1_000 + 30_000);
        assert_eq!(c.exhausted_active(), ["a", "b"]);
        // Partida só de aviso: sem prazo.
        c.enforce_timeouts = false;
        assert_eq!(c.ms_until_next_exhaustion(), None);
    }

    #[test]
    fn the_state_survives_a_round_trip_through_json() {
        let mut c = running();
        c.activate(
            Some(ClockKind::Response),
            &["a".to_string()],
            Some("r1"),
            1_500,
            Some(&["a".to_string(), "b".to_string()]),
        );
        c.grant_response_time(&config(), "r1", &["a".to_string()]);
        c.ready_hero_ids = vec!["a".into()];
        c.players[1].1.planning_locked_by_timeout = true;
        let back = Clock::from_json(&c.to_json()).expect("volta");
        assert_eq!(back, c);
    }

    #[test]
    fn the_config_is_validated_like_pydantic() {
        let full = json!({
            "planning_allowance_seconds": 30, "resolution_allowance_seconds": 20,
            "response_grant_seconds": 10, "initial_time_bank_seconds": 60,
            "time_bank_increment_seconds": 5, "max_time_bank_seconds": 120,
            "upgrade_allowance_seconds": 30,
        });
        let ok = TimeControl::validate(&full).expect("válida");
        assert_eq!(ok.automatic_turn_limit, 2);
        assert!(ok.enforce_timeouts);
        assert_eq!(
            ok.to_json()
                .as_object()
                .map(|o| o.keys().cloned().collect::<Vec<_>>()),
            Some(
                [
                    "planning_allowance_seconds",
                    "resolution_allowance_seconds",
                    "initiative_bonus_seconds",
                    "response_grant_seconds",
                    "initial_time_bank_seconds",
                    "time_bank_increment_seconds",
                    "max_time_bank_seconds",
                    "upgrade_allowance_seconds",
                    "automatic_turn_limit",
                    "enforce_timeouts",
                ]
                .map(String::from)
                .to_vec()
            )
        );
        let kinds = |v: Value| -> Vec<&'static str> {
            TimeControl::validate(&v)
                .err()
                .map(|e| e.iter().map(|i| i.kind).collect())
                .unwrap_or_default()
        };
        let with = |k: &str, v: Value| {
            let mut m = full.clone();
            m[k] = v;
            m
        };
        assert_eq!(kinds(json!("x")), ["model_type"]);
        assert_eq!(kinds(json!({})).len(), 7);
        assert_eq!(
            kinds(with("planning_allowance_seconds", json!("abc"))),
            ["int_parsing"]
        );
        assert_eq!(
            kinds(with("planning_allowance_seconds", json!(1.5))),
            ["int_from_float"]
        );
        assert_eq!(
            kinds(with("planning_allowance_seconds", json!(-1))),
            ["greater_than_equal"]
        );
        assert_eq!(
            kinds(with("planning_allowance_seconds", json!(86401))),
            ["less_than_equal"]
        );
        assert_eq!(
            kinds(with("automatic_turn_limit", json!(101))),
            ["less_than_equal"]
        );
        assert_eq!(
            kinds(with("enforce_timeouts", json!("maybe"))),
            ["bool_parsing"]
        );
        assert_eq!(
            kinds(with("max_time_bank_seconds", json!(10))),
            ["value_error"]
        );
        // Aceitos no modo padrão: decimal inteiro, texto numérico, booleano.
        for v in [json!(2.0), json!("7"), json!(true)] {
            assert!(TimeControl::validate(&with("planning_allowance_seconds", v)).is_ok());
        }
    }
}
