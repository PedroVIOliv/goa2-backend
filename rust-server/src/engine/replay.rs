//! Replaying a game from the decision log (`goa2/server/replay.py`).
//!
//! The log is the save: the `setup` header (map, heroes, type, 128-bit seed...) and one line per
//! decision (`commit`, `pass`, `input`, `rollback`, `timer_timeout`, `ov_rewind`...). Since the engine is
//! deterministic from the seed, applying the decisions in order gives back the exact game. The
//! format is Python's: a log recorded by one engine is replayed in the other (`tools/servidor/`).
//!
//! This module neither reads nor writes files and knows no network: it receives the records already read as
//! JSON and returns `Game`, `State` and `Session`. Training does not use it.
//!
//! **The rewind (`ov_rewind`) never cuts the log.** It is a cursor movement: "the game continues from the
//! state after the first `to` decisions". `effective_indices` resolves this (what Python does
//! recursively, here without recursion: a long chain of rewinds does not overflow the stack).
//!
//! **Replaying depends on the rules the game was played under.** The header's `rules_version` (0 to 12,
//! absent is 0) goes into `Game::rules_version`, and each rule that changed keeps its old branch behind
//! it (`domain::rules_version`). A version above the current one is refused with `ReplayError::Rules`,
//! and not replayed with a guess.

use crate::data::HeroDef;
use crate::domain::board::{Board, Hex, Team};
use crate::domain::rules_version;
use crate::domain::state::{Game, GameType, Phase, State, create_game};
use crate::domain::wire::Events;
use crate::effects::hero_is_ready;
use crate::engine::clock::TimeControl;
use crate::engine::overrides;
use crate::engine::session::{CommandError, GameOptions, Session};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt;

/// Python's `CURRENT_RULES_VERSION` (`goa2/domain/rules_version.py`): what a new game is written
/// under, and the newest version a log may carry. A log above it is `ReplayError::Rules`, not replayed
/// with a guess. The fork's own 12 (the charge anchor) is not this one: a log of the fork from 12 goes
/// through `migrate_log` (to 11) first.
pub const RULES_VERSION: u32 = rules_version::CURRENT as u32;

/// Why a log cannot be replayed. The text is what the server records (and, in the rewind, shows to the table).
#[derive(Clone, Debug, PartialEq)]
pub enum ReplayError {
    /// The header is unusable: fields are missing, the seed cannot be read, the map does not exist.
    Setup(String),
    /// The game was recorded with a rules version newer than this server plays (an absent one counts as 0).
    Rules(u32),
    /// Something this server cannot replay yet (clock, `finish_planning`, `patch` overrides...).
    Unsupported(String),
    /// A record that does not apply: a card not in hand, an answer the engine refuses, a hero who
    /// is not at the table. `index` is the record's raw position in the decision list.
    Record {
        index: Option<usize>,
        kind: String,
        message: String,
    },
    /// `ov_rewind` with `to` out of range, or a rewind target outside the log.
    Rewind(String),
}

impl fmt::Display for ReplayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ReplayError::Setup(why) => write!(f, "replay setup is unusable: {why}"),
            ReplayError::Rules(v) => write!(
                f,
                "the game was recorded under rules version {v}, but this server plays up to version \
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

/// The log's `setup` header, only what Rust uses to replay.
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub map: String,
    pub red: Vec<String>,
    pub blue: Vec<String>,
    pub game_type: GameType,
    pub cheats: bool,
    /// 128 bits. `serde_json`'s `Value` does not carry a number above `u64`: the header is read
    /// by type (`Setup::parse`), and written by type (`SetupLine`).
    pub seed: u128,
    /// The tiebreaker coin coming from outside (the draft). Without it, it comes from the seed.
    pub tie_breaker: Option<Team>,
    pub rules_version: u32,
    /// The header's `time_control`: the game has a clock (the clock itself lives in the server and
    /// is not replayed from the log: the log only keeps the choices it made, `timer_timeout`).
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
    /// Reads the header line. Absent: `game_type` ("LONG"), `cheats` (false), `rules_version`
    /// (0, from before versioning), as `build_session_from_setup`.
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

/// A replayed game, ready to continue live.
pub struct Replayed {
    pub game: Game,
    pub st: State,
    pub session: Session,
}

/// `build_session_from_setup`: the game at the start, with no decision. Event collection is
/// **on** (it is the live game: the requests only build the option texts this way). `epoch` is the
/// number of rewinds in the log (it goes into the `request_id`s, see `Session::with_epoch`).
pub fn build(
    setup: &Setup,
    board: Board,
    heroes: &[HeroDef],
    options: GameOptions,
    epoch: u64,
) -> Result<Replayed, ReplayError> {
    build_tracking(setup, board, heroes, options, epoch, BotSeats::default())
}

/// What a game with a bot at the table switches on, per game. A game without a bot leaves both off and
/// costs nothing.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct BotSeats {
    /// `Game::tracks_reveals`: a real bot (`heuristic`, `ismcts`) reads the publicly revealed cards, and
    /// they are only kept from the start of the game (see `HeroState::revealed`).
    pub tracks_reveals: bool,
    /// `Game::offer_filter`: the seats (bit = hero index) whose questions get the bot-only offer filter.
    pub offer_filter: u16,
    /// `Game::human_offer_filter`: the seats that see the filter's dead options marked, not hidden.
    pub human_offer_filter: u16,
}

/// The seats (bit = index at the table) of the heroes whose id `is_hero` accepts. The game is built red team
/// first, each team in the header's order, so the index is the position in `red ++ blue`. A name that is
/// not a hero in `heroes` has no seat.
pub fn seat_mask(setup: &Setup, heroes: &[HeroDef], is_hero: impl Fn(&str) -> bool) -> u16 {
    setup
        .red
        .iter()
        .chain(&setup.blue)
        .enumerate()
        .filter(|(_, name)| {
            heroes
                .iter()
                .find(|h| h.name == **name)
                .is_some_and(|h| is_hero(&h.id))
        })
        .filter_map(|(i, _)| 1u16.checked_shl(i as u32))
        .fold(0, |mask, bit| mask | bit)
}

/// `build`, with the per-game switches of the bots (`BotSeats`).
pub fn build_tracking(
    setup: &Setup,
    board: Board,
    heroes: &[HeroDef],
    options: GameOptions,
    epoch: u64,
    seats: BotSeats,
) -> Result<Replayed, ReplayError> {
    if setup.rules_version > RULES_VERSION {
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
    // Checked above: at most `RULES_VERSION`, so it fits a `u8`.
    game.rules_version = setup.rules_version as u8;
    game.tracks_reveals = seats.tracks_reveals;
    game.offer_filter = seats.offer_filter;
    game.human_offer_filter = seats.human_offer_filter;
    if let Some(team) = setup.tie_breaker {
        st.tie_breaker = team;
    }
    st.events = Events::on();
    let session = Session::new(&game, &st, options).with_epoch(epoch);
    Ok(Replayed { game, st, session })
}

/// A decision the log keeps that takes a position in the list (that of `is_replay_decision`): everything
/// but the header and the clock telemetry.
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

/// `_apply_decision`: applies a record to the game, as the live game did. `ov_rewind` does not
/// go through here (it is a cursor movement: `rebuild`).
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
    // The answer of an `input` (or of a `timer_timeout` of `input`). An automatic choice of the
    // resolution is final: live, the server froze the undo before applying it, and that must
    // be repeated here (the owner's `ConfirmResolutionStep` starts completing itself).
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
    // `timer_timeout`: Python translates the automatic choice into the decision it was
    // (`{**decision, "type": action}`) and applies it like any other.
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
            // The clock's automatic choice is final, and the live undo was frozen before
            // it. The `hero` of a team request with no resolution owner is `team:COLOR`: nobody at the
            // table, and the answer does not depend on a hero (only the upgrade reads the hero, and that one is always
            // a hero's).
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
        // `hero.gold += int(amount)`: the record is trusted (live only 1..=65535 gets in with the
        // cheat on), so it checks neither the cheat nor the phase, and emits no event.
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
        // An override approved by the table: the same path as the live game. `decision["op"]` and
        // `decision.get("args", {})`: without `op` the record is damaged.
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

/// `Hex.model_validate` of a trusted record: `{q, r, s}` integers that fit in the `Hex`.
fn hex_from_record(value: &Value) -> Option<Hex> {
    let coord = |k: &str| value.get(k)?.as_i64().and_then(|v| i8::try_from(v).ok());
    let (q, r) = (coord("q")?, coord("r")?);
    (q.abs() <= 60 && r.abs() <= 60 && coord("s")? == Hex::new(q, r).s()).then(|| Hex::new(q, r))
}

/// `to` of an `ov_rewind`.
fn rewind_target(record: &Value, at: usize) -> Result<usize, ReplayError> {
    record
        .get("to")
        .and_then(Value::as_u64)
        .and_then(|to| usize::try_from(to).ok())
        .ok_or_else(|| ReplayError::Rewind(format!("ov_rewind at {at} has no usable target")))
}

/// `effective_indices`: the raw positions that remain valid after resolving the `ov_rewind`s
/// of the first `upto` decisions. An `ov_rewind` at position `j` with `to = N` swaps the live list
/// for the resolution of the first `N` (and `N <= j`, which guarantees it terminates). The
/// `ov_rewind`s themselves never enter.
pub fn effective_indices(decisions: &[Value], upto: usize) -> Result<Vec<usize>, ReplayError> {
    if upto > decisions.len() {
        return Err(ReplayError::Rewind(format!(
            "rewind target {upto} out of range 0..{}",
            decisions.len()
        )));
    }
    // `(position, target)` of each rewind, in order.
    let mut rewinds: Vec<(usize, usize)> = Vec::new();
    for (i, d) in decisions.iter().enumerate() {
        if kind_of(d) == "ov_rewind" {
            rewinds.push((i, rewind_target(d, i)?));
        }
    }
    let mut end = upto;
    // What comes after the last rewind of each stretch, from the end to the start.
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

/// How many `ov_rewind`s the log has.
pub fn count_rewinds(decisions: &[Value]) -> u64 {
    decisions
        .iter()
        .filter(|d| kind_of(d) == "ov_rewind")
        .count() as u64
}

/// The game after the first `upto` decisions of the log (with the rewinds resolved). `epoch` is the
/// number of rewinds the game **will have** after this one: see `restore` and `rewind`.
fn rebuild(
    setup: &Setup,
    decisions: &[Value],
    (upto, epoch): (usize, u64),
    board: Board,
    heroes: &[HeroDef],
    (options, seats): (GameOptions, BotSeats),
) -> Result<Replayed, ReplayError> {
    let live = effective_indices(decisions, upto)?;
    let mut replayed = build_tracking(setup, board, heroes, options, epoch, seats)?;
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

/// The game as the log left it: the first access after a restart, or after leaving
/// memory. The log's `ov_rewind`s already count in the `request_id`.
pub fn restore(
    setup: &Setup,
    decisions: &[Value],
    board: Board,
    heroes: &[HeroDef],
    options: GameOptions,
) -> Result<Replayed, ReplayError> {
    restore_tracking(
        setup,
        decisions,
        board,
        heroes,
        options,
        BotSeats::default(),
    )
}

/// `restore` with the bots' switches (see `BotSeats`).
pub fn restore_tracking(
    setup: &Setup,
    decisions: &[Value],
    board: Board,
    heroes: &[HeroDef],
    options: GameOptions,
    seats: BotSeats,
) -> Result<Replayed, ReplayError> {
    let epoch = count_rewinds(decisions);
    rebuild(
        setup,
        decisions,
        (decisions.len(), epoch),
        board,
        heroes,
        (options, seats),
    )
}

/// The rewind: the game after the first `to` decisions. The caller appends the `ov_rewind` to the
/// log; that is why the `epoch` already counts the new rewind.
pub fn rewind(
    setup: &Setup,
    decisions: &[Value],
    to: usize,
    board: Board,
    heroes: &[HeroDef],
    options: GameOptions,
) -> Result<Replayed, ReplayError> {
    rewind_tracking(
        setup,
        decisions,
        to,
        board,
        heroes,
        options,
        BotSeats::default(),
    )
}

/// `rewind` with the bots' switches (see `BotSeats`).
pub fn rewind_tracking(
    setup: &Setup,
    decisions: &[Value],
    to: usize,
    board: Board,
    heroes: &[HeroDef],
    options: GameOptions,
    seats: BotSeats,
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
        (to, epoch),
        board,
        heroes,
        (options, seats),
    )
}
