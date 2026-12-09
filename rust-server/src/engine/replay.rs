//! Refazer uma partida a partir do log de decisões (`goa2/server/replay.py`).
//!
//! O log é o save: o cabeçalho `setup` (mapa, heróis, tipo, semente de 128 bits...) e uma linha por
//! decisão (`commit`, `pass`, `input`, `rollback`, `timer_timeout`, `ov_rewind`...). Como o motor é
//! determinístico a partir da semente, aplicar as decisões na ordem devolve a partida exata. O
//! formato é o do Python: um log gravado por um motor se refaz no outro (`tools/servidor/`).
//!
//! Este módulo não lê nem escreve arquivo e não conhece rede: recebe os registros já lidos como
//! JSON e devolve `Game`, `State` e `Session`. O treino não o usa.
//!
//! **O rewind (`ov_rewind`) nunca corta o log.** É um movimento de cursor: "a partida continua do
//! estado depois das primeiras `to` decisões". `effective_indices` resolve isso (o que o Python faz
//! recursivamente, aqui sem recursão: uma cadeia longa de rewinds não estoura a pilha).
//!
//! **Refazer depende de as regras não terem mudado** desde que a partida foi jogada (ticket
//! `.scratch/motor-rust/issues/09`). Um log de outra versão de regras é recusado com
//! `ReplayError::Rules`, e não refeito com um palpite.

use crate::data::HeroDef;
use crate::domain::board::{Board, Hex, Team};
use crate::domain::state::{Game, GameType, Phase, State, create_game};
use crate::domain::wire::Events;
use crate::effects::hero_is_ready;
use crate::engine::clock::TimeControl;
use crate::engine::overrides;
use crate::engine::session::{CommandError, GameOptions, Session};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt;

/// `CURRENT_RULES_VERSION` da referência (`goa2/domain/rules_version.py`): a única versão que o
/// Rust joga. O cabeçalho do log a leva, e um log de outra versão não se refaz igual.
pub const RULES_VERSION: u32 = 12;

/// Por que um log não se refaz. O texto é o que o servidor registra (e, no rewind, mostra à mesa).
#[derive(Clone, Debug, PartialEq)]
pub enum ReplayError {
    /// O cabeçalho não serve: faltam campos, a semente não se lê, o mapa não existe.
    Setup(String),
    /// A partida foi gravada com outra versão de regras (a ausente conta como 0).
    Rules(u32),
    /// Algo que este servidor ainda não refaz (relógio, `finish_planning`, overrides `patch`...).
    Unsupported(String),
    /// Um registro que não se aplica: carta fora da mão, resposta que o motor recusa, herói que
    /// não está na mesa. `index` é a posição crua do registro na lista de decisões.
    Record {
        index: Option<usize>,
        kind: String,
        message: String,
    },
    /// `ov_rewind` com `to` fora da faixa, ou alvo de rewind fora do log.
    Rewind(String),
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReplayError::Setup(why) => write!(f, "replay setup is unusable: {why}"),
            ReplayError::Rules(v) => write!(
                f,
                "the game was recorded under rules version {v}, but this server plays version \
                 {RULES_VERSION}"
            ),
            ReplayError::Unsupported(what) => {
                write!(f, "this server cannot replay yet: {what}")
            }
            ReplayError::Record {
                index: Some(i),
                kind,
                message,
            } => write!(f, "decision {i} ({kind}) does not replay: {message}"),
            ReplayError::Record {
                index: None,
                kind,
                message,
            } => write!(f, "decision ({kind}) does not replay: {message}"),
            ReplayError::Rewind(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for ReplayError {}

/// O cabeçalho `setup` do log, só o que o Rust usa para refazer.
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub map: String,
    pub red: Vec<String>,
    pub blue: Vec<String>,
    pub game_type: GameType,
    pub cheats: bool,
    /// 128 bits. O `Value` do `serde_json` não carrega número acima de `u64`: o cabeçalho é lido
    /// por tipo (`Setup::parse`), e escrito por tipo (`SetupLine`).
    pub seed: u128,
    /// A moeda do desempate vinda de fora (o draft). Sem ela, sai da semente.
    pub tie_breaker: Option<Team>,
    pub rules_version: u32,
    /// `time_control` do cabeçalho: a partida tem relógio (o relógio em si mora no servidor e
    /// não se refaz do log: o log só guarda as escolhas que ele tomou, `timer_timeout`).
    pub time_control: Option<TimeControl>,
}

#[derive(Deserialize)]
struct RawSetup {
    #[serde(rename = "type")]
    kind: String,
    map: String,
    red: Vec<String>,
    blue: Vec<String>,
    #[serde(default)]
    game_type: Option<String>,
    #[serde(default)]
    cheats: bool,
    seed: u128,
    #[serde(default)]
    tie_breaker_team: Option<String>,
    #[serde(default)]
    rules_version: Option<u32>,
    #[serde(default)]
    time_control: Option<Value>,
}

impl Setup {
    /// Lê a linha de cabeçalho. Ausentes: `game_type` ("LONG"), `cheats` (falso), `rules_version`
    /// (0, de antes do versionamento), como `build_session_from_setup`.
    pub fn parse(line: &str) -> Result<Setup, ReplayError> {
        let raw: RawSetup =
            serde_json::from_str(line).map_err(|e| ReplayError::Setup(e.to_string()))?;
        if raw.kind != "setup" {
            return Err(ReplayError::Setup(format!(
                "first record is {:?}, not \"setup\"",
                raw.kind
            )));
        }
        let game_type = match raw.game_type.as_deref().unwrap_or("LONG") {
            "QUICK" => GameType::Quick,
            "LONG" => GameType::Long,
            other => return Err(ReplayError::Setup(format!("game_type {other:?}"))),
        };
        let tie_breaker = match raw.tie_breaker_team.as_deref() {
            None => None,
            Some("RED") => Some(Team::Red),
            Some("BLUE") => Some(Team::Blue),
            Some(other) => {
                return Err(ReplayError::Setup(format!("tie_breaker_team {other:?}")));
            }
        };
        Ok(Setup {
            map: raw.map,
            red: raw.red,
            blue: raw.blue,
            game_type,
            cheats: raw.cheats,
            seed: raw.seed,
            tie_breaker,
            rules_version: raw.rules_version.unwrap_or(0),
            time_control: match raw.time_control {
                None | Some(Value::Null) => None,
                Some(v) => Some(TimeControl::validate(&v).map_err(|issues| {
                    let why = issues
                        .first()
                        .map_or_else(String::new, |i| format!(": {}", i.msg));
                    ReplayError::Setup(format!("time_control is not valid{why}"))
                })?),
            },
        })
    }
}

/// Uma partida refeita, pronta para continuar ao vivo.
pub struct Replayed {
    pub game: Game,
    pub st: State,
    pub session: Session,
}

/// `build_session_from_setup`: a partida no começo, sem nenhuma decisão. A coleta de eventos fica
/// **ligada** (é o jogo ao vivo: os pedidos só montam os textos das opções assim). `epoch` é o
/// número de rewinds do log (entra nos `request_id`, ver `Session::with_epoch`).
pub fn build(
    setup: &Setup,
    board: Board,
    heroes: &[HeroDef],
    options: GameOptions,
    epoch: u64,
) -> Result<Replayed, ReplayError> {
    build_tracking(setup, board, heroes, options, epoch, false)
}

/// `build`, com `Game::tracks_reveals` como o chamador quer: a partida que tem bot de verdade
/// (`heuristic`, `ismcts`) lê as cartas reveladas em público, e elas só se guardam de o começo da
/// partida (ver `HeroState::revealed`). Sem bot de verdade fica desligado e não custa nada.
pub fn build_tracking(
    setup: &Setup,
    board: Board,
    heroes: &[HeroDef],
    options: GameOptions,
    epoch: u64,
    tracks_reveals: bool,
) -> Result<Replayed, ReplayError> {
    if setup.rules_version != RULES_VERSION {
        return Err(ReplayError::Rules(setup.rules_version));
    }
    for name in setup.red.iter().chain(&setup.blue) {
        let ready = heroes
            .iter()
            .find(|h| h.name == *name)
            .is_some_and(|h| hero_is_ready(h).unwrap_or(false));
        if !ready {
            return Err(ReplayError::Unsupported(format!(
                "hero '{name}' is not playable on this server"
            )));
        }
    }
    let red: Vec<&str> = setup.red.iter().map(String::as_str).collect();
    let blue: Vec<&str> = setup.blue.iter().map(String::as_str).collect();
    let (mut game, mut st) = create_game(board, heroes, &red, &blue, setup.game_type, setup.seed)
        .map_err(|e| ReplayError::Setup(e.to_string()))?;
    game.cheats_enabled = setup.cheats;
    game.tracks_reveals = tracks_reveals;
    if let Some(team) = setup.tie_breaker {
        st.tie_breaker = team;
    }
    st.events = Events::on();
    let session = Session::new(&game, &st, options).with_epoch(epoch);
    Ok(Replayed { game, st, session })
}

/// Decisão que o log guarda e que ocupa uma posição na lista (a de `is_replay_decision`): tudo
/// menos o cabeçalho e a telemetria do relógio.
pub fn is_decision(record: &Value) -> bool {
    !matches!(
        record.get("type").and_then(Value::as_str),
        Some("setup" | "clock" | "clock_turn")
    )
}

fn kind_of(record: &Value) -> &str {
    record.get("type").and_then(Value::as_str).unwrap_or("?")
}

fn record_error(kind: &str, message: impl Into<String>) -> ReplayError {
    ReplayError::Record {
        index: None,
        kind: kind.to_string(),
        message: message.into(),
    }
}

fn command_error(kind: &str, e: CommandError) -> ReplayError {
    record_error(kind, e.to_string())
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(Value::Bool(true)) => true,
    }
}

/// `_apply_decision`: aplica um registro à partida, como o jogo ao vivo fez. `ov_rewind` não
/// passa por aqui (é movimento de cursor: `rebuild`).
pub fn apply(r: &mut Replayed, record: &Value) -> Result<(), ReplayError> {
    let kind = kind_of(record);
    let Replayed { game, st, session } = r;
    let hero_id = record.get("hero").and_then(Value::as_str);
    let hero = |kind: &str| -> Result<u8, ReplayError> {
        let id = hero_id.ok_or_else(|| record_error(kind, "no hero"))?;
        game.heroes
            .iter()
            .position(|h| h.id == id)
            .map(|h| h as u8)
            .ok_or_else(|| record_error(kind, format!("hero {id} not found")))
    };
    // A resposta de um `input` (ou de um `timer_timeout` de `input`). Uma escolha automática da
    // resolução é final: ao vivo o servidor congelou o desfazer antes de aplicá-la, e isso tem de
    // se repetir aqui (o `ConfirmResolutionStep` do dono passa a se completar sozinho).
    let input =
        |kind: &str, freeze: bool, game: &Game, st: &mut State, session: &mut Session, hero: u8| {
            if freeze && st.phase == Phase::Resolution {
                session.freeze_rollback(st);
            }
            let selection = record.get("sel").unwrap_or(&Value::Null);
            session
                .advance(game, st, hero, selection)
                .map(drop)
                .map_err(|e| command_error(kind, e))
        };
    // `timer_timeout`: o Python traduz a escolha automática para a decisão que ela foi
    // (`{**decision, "type": action}`) e a aplica como qualquer outra.
    let action = record.get("action").and_then(Value::as_str);
    let effective = match (kind, action) {
        ("timer_timeout", Some(action)) => action,
        _ => kind,
    };
    match effective {
        "commit" => {
            let card = record
                .get("card")
                .and_then(Value::as_str)
                .ok_or_else(|| record_error(kind, "no card"))?;
            let h = hero(kind)?;
            session
                .commit_card(game, st, h, card)
                .map(drop)
                .map_err(|e| command_error(kind, e))
        }
        "pass" => {
            let h = hero(kind)?;
            session
                .pass_turn(game, st, h)
                .map(drop)
                .map_err(|e| command_error(kind, e))
        }
        "input" => {
            // A escolha automática do relógio é final, e o desfazer ao vivo foi congelado antes
            // dela. O `hero` de um pedido de time sem dono de resolução é `team:COR`: ninguém na
            // mesa, e a resposta não depende de herói (só o upgrade lê o herói, e esse é sempre
            // de um herói).
            let automatic = kind == "timer_timeout" || truthy(record.get("automatic"));
            let h = if kind == "timer_timeout" {
                hero(kind).or_else(|e| {
                    if hero_id.is_some_and(|id| id.starts_with("team:")) {
                        Ok(0)
                    } else {
                        Err(e)
                    }
                })?
            } else {
                hero(kind)?
            };
            input(kind, automatic, game, st, session, h)
        }
        "rollback" => {
            let h = hero(kind)?;
            session
                .rollback(game, st, h)
                .map(drop)
                .map_err(|e| command_error(kind, e))
        }
        "ov_rewind" => Err(ReplayError::Rewind(
            "ov_rewind must be handled by the replay driver".into(),
        )),
        "uncommit" => {
            let h = hero(kind)?;
            session
                .uncommit_card(game, st, h)
                .map(drop)
                .map_err(|e| command_error(kind, e))
        }
        "finish_planning" => {
            let h = hero(kind)?;
            session
                .finish_planning(game, st, h)
                .map(drop)
                .map_err(|e| command_error(kind, e))
        }
        "starting_position" => {
            let h = hero(kind)?;
            let sel = record.get("sel").unwrap_or(&Value::Null);
            let destination = match sel.get("destination") {
                None | Some(Value::Null) => None,
                Some(d) => Some(
                    hex_from_record(d)
                        .ok_or_else(|| record_error(kind, "destination is not a hex"))?,
                ),
            };
            let swap_with = match sel.get("swap_with") {
                None | Some(Value::Null) => None,
                Some(Value::String(id)) => Some(
                    game.heroes
                        .iter()
                        .position(|g| g.id == *id)
                        .map(|g| g as u8)
                        .ok_or_else(|| record_error(kind, format!("hero {id} not found")))?,
                ),
                Some(_) => return Err(record_error(kind, "swap_with is not a hero id")),
            };
            session
                .replay_position(game, st, h, destination, swap_with)
                .map_err(|e| command_error(kind, e))
        }
        // `hero.gold += int(amount)`: o registro é de confiança (ao vivo só entra 1..=65535 com a
        // trapaça ligada), então não confere a trapaça nem a fase, e não emite evento.
        "cheat_gold" => {
            let h = hero(kind)?;
            let amount = record
                .get("amount")
                .and_then(Value::as_i64)
                .and_then(|n| u16::try_from(n).ok())
                .ok_or_else(|| record_error(kind, "amount is not an integer from 0 to 65535"))?;
            let gold = &mut st.heroes[h as usize].gold;
            *gold = gold.saturating_add(amount);
            Ok(())
        }
        // Um override aprovado pela mesa: o mesmo caminho do jogo ao vivo. `decision["op"]` e
        // `decision.get("args", {})`: sem `op` o registro está danificado.
        "ov_patch" | "ov_unstick" => {
            let name = record
                .get("op")
                .and_then(Value::as_str)
                .ok_or_else(|| record_error(kind, "no op"))?;
            let args = record.get("args").cloned().unwrap_or_else(|| json!({}));
            overrides::apply_override_decision(session, game, st, name, &args)
                .map(drop)
                .map_err(|e| record_error(kind, e.to_string()))
        }
        other => Err(record_error(other, "unknown decision type")),
    }
}

/// `Hex.model_validate` de um registro de confiança: `{q, r, s}` inteiros que cabem no `Hex`.
fn hex_from_record(value: &Value) -> Option<Hex> {
    let coord = |k: &str| value.get(k)?.as_i64().and_then(|v| i8::try_from(v).ok());
    let (q, r) = (coord("q")?, coord("r")?);
    (q.abs() <= 60 && r.abs() <= 60 && coord("s")? == Hex::new(q, r).s()).then(|| Hex::new(q, r))
}

/// `to` de um `ov_rewind`.
fn rewind_target(record: &Value, at: usize) -> Result<usize, ReplayError> {
    record
        .get("to")
        .and_then(Value::as_u64)
        .and_then(|to| usize::try_from(to).ok())
        .ok_or_else(|| ReplayError::Rewind(format!("ov_rewind at {at} has no usable target")))
}

/// `effective_indices`: as posições cruas que continuam valendo depois de resolver os `ov_rewind`
/// das primeiras `upto` decisões. Um `ov_rewind` na posição `j` com `to = N` troca a lista viva
/// pela resolução das primeiras `N` (e `N <= j`, o que garante que termina). Os próprios
/// `ov_rewind` nunca entram.
pub fn effective_indices(decisions: &[Value], upto: usize) -> Result<Vec<usize>, ReplayError> {
    if upto > decisions.len() {
        return Err(ReplayError::Rewind(format!(
            "rewind target {upto} out of range 0..{}",
            decisions.len()
        )));
    }
    // `(posição, alvo)` de cada rewind, em ordem.
    let mut rewinds: Vec<(usize, usize)> = Vec::new();
    for (i, d) in decisions.iter().enumerate() {
        if kind_of(d) == "ov_rewind" {
            rewinds.push((i, rewind_target(d, i)?));
        }
    }
    let mut end = upto;
    // O que vem depois do último rewind de cada trecho, do fim para o começo.
    let mut tails: Vec<(usize, usize)> = Vec::new();
    loop {
        let before = rewinds.partition_point(|(i, _)| *i < end);
        let Some(&(at, to)) = before.checked_sub(1).and_then(|k| rewinds.get(k)) else {
            break;
        };
        if to > at {
            return Err(ReplayError::Rewind(format!(
                "ov_rewind at {at} targets {to}, which is not before it"
            )));
        }
        tails.push((at + 1, end));
        end = to;
    }
    let mut live: Vec<usize> = (0..end).collect();
    for (from, to) in tails.into_iter().rev() {
        live.extend(from..to);
    }
    Ok(live)
}

/// Quantos `ov_rewind` o log tem.
pub fn count_rewinds(decisions: &[Value]) -> u64 {
    decisions
        .iter()
        .filter(|d| kind_of(d) == "ov_rewind")
        .count() as u64
}

/// A partida depois das primeiras `upto` decisões do log (com os rewinds resolvidos). `epoch` é o
/// número de rewinds que a partida **terá** depois deste: ver `restore` e `rewind`.
fn rebuild(
    setup: &Setup,
    decisions: &[Value],
    upto: usize,
    epoch: u64,
    board: Board,
    heroes: &[HeroDef],
    options: GameOptions,
    tracks_reveals: bool,
) -> Result<Replayed, ReplayError> {
    let live = effective_indices(decisions, upto)?;
    let mut replayed = build_tracking(setup, board, heroes, options, epoch, tracks_reveals)?;
    for i in live {
        apply(&mut replayed, &decisions[i]).map_err(|e| match e {
            ReplayError::Record {
                index: None,
                kind,
                message,
            } => ReplayError::Record {
                index: Some(i),
                kind,
                message,
            },
            other => other,
        })?;
    }
    Ok(replayed)
}

/// A partida como o log a deixou: o primeiro acesso depois de um reinício, ou depois de sair da
/// memória. Os `ov_rewind` do log já contam no `request_id`.
pub fn restore(
    setup: &Setup,
    decisions: &[Value],
    board: Board,
    heroes: &[HeroDef],
    options: GameOptions,
) -> Result<Replayed, ReplayError> {
    restore_tracking(setup, decisions, board, heroes, options, false)
}

/// `restore` com `Game::tracks_reveals` (ver `build_tracking`).
pub fn restore_tracking(
    setup: &Setup,
    decisions: &[Value],
    board: Board,
    heroes: &[HeroDef],
    options: GameOptions,
    tracks_reveals: bool,
) -> Result<Replayed, ReplayError> {
    let epoch = count_rewinds(decisions);
    rebuild(
        setup,
        decisions,
        decisions.len(),
        epoch,
        board,
        heroes,
        options,
        tracks_reveals,
    )
}

/// O rewind: a partida depois das primeiras `to` decisões. Quem chama acrescenta o `ov_rewind` ao
/// log; por isso o `epoch` já conta o rewind novo.
pub fn rewind(
    setup: &Setup,
    decisions: &[Value],
    to: usize,
    board: Board,
    heroes: &[HeroDef],
    options: GameOptions,
) -> Result<Replayed, ReplayError> {
    rewind_tracking(setup, decisions, to, board, heroes, options, false)
}

/// `rewind` com `Game::tracks_reveals` (ver `build_tracking`).
pub fn rewind_tracking(
    setup: &Setup,
    decisions: &[Value],
    to: usize,
    board: Board,
    heroes: &[HeroDef],
    options: GameOptions,
    tracks_reveals: bool,
) -> Result<Replayed, ReplayError> {
    if to > decisions.len() {
        return Err(ReplayError::Rewind(format!(
            "Rewind target {to} out of range 0..{}",
            decisions.len()
        )));
    }
    let epoch = count_rewinds(decisions) + 1;
    rebuild(
        setup,
        decisions,
        to,
        epoch,
        board,
        heroes,
        options,
        tracks_reveals,
    )
}
