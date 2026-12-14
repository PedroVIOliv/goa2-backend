//! The disk: each game's decision log (`replays/<id>.jsonl`, in Python's format) and
//! `games/<id>.meta.json` with what the log does not have (tokens, names, options).
//!
//! **The log is the save** (`docs/pesquisa/servidor-rust.md`, 5.2): one line per move, appended
//! without `fsync`, like Python. No serialized state. Whoever redoes the game is the engine
//! (`goa2::engine::replay`); here a file is only read and written.
//!
//! Writing opens the file on every line (like Python): an idle game does not hold a
//! file descriptor, so the number of games on disk does not run into the process limit.

use goa2::engine::clock::TimeControl;
use goa2::engine::replay::{Setup, is_decision};
use goa2::engine::session::GameOptions;
use goa2::engine::starting_positions::{SwapRequest, id_hex};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The two disk folders. `None` in the configuration is "log off": nothing is written, neither in
/// memory nor in a file, and the game does not come back after a restart.
#[derive(Clone, Debug)]
pub struct Store {
    /// `GOA2_REPLAY_DIR` (default `data/replays`): `<id>.jsonl`.
    pub replays: PathBuf,
    /// `GOA2_SAVE_DIR` (default `data/games`): `<id>.meta.json`.
    pub games: PathBuf,
}

impl Store {
    pub fn log_path(&self, id: &str) -> PathBuf {
        self.replays.join(format!("{id}.jsonl"))
    }

    pub fn meta_path(&self, id: &str) -> PathBuf {
        self.games.join(format!("{id}.meta.json"))
    }
}

/// Seconds since 1970, like Python's `time.time()`.
pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// The log header, in the order of Python's keys (`ReplayRecorder.record_setup`). The seed
/// goes by type: `serde_json`'s `Value` does not store a 128-bit number.
#[derive(Serialize)]
struct SetupLine<'a> {
    v: u32,
    #[serde(rename = "type")]
    kind: &'a str,
    game_id: &'a str,
    map: &'a str,
    red: &'a [String],
    blue: &'a [String],
    game_type: &'a str,
    cheats: bool,
    seed: u128,
    tie_breaker_team: Option<&'a str>,
    player_names: &'a Map<String, Value>,
    rules_version: u32,
    time_control: Option<Value>,
    engine: String,
    created_at: f64,
    ts: f64,
}

/// The log header's `engine`: the server that wrote it (Python writes the git commit).
pub fn engine_name() -> String {
    format!("goa2-rust-{}", env!("CARGO_PKG_VERSION"))
}

/// The header line of a new game.
pub fn setup_line(
    game_id: &str,
    setup: &Setup,
    player_names: &Map<String, Value>,
    created_at: f64,
) -> Result<String, String> {
    serde_json::to_string(&SetupLine {
        v: 1,
        kind: "setup",
        game_id,
        map: &setup.map,
        red: &setup.red,
        blue: &setup.blue,
        game_type: match setup.game_type {
            goa2::domain::state::GameType::Quick => "QUICK",
            goa2::domain::state::GameType::Long => "LONG",
        },
        cheats: setup.cheats,
        seed: setup.seed,
        tie_breaker_team: setup.tie_breaker.map(|t| match t {
            goa2::domain::board::Team::Red => "RED",
            goa2::domain::board::Team::Blue => "BLUE",
        }),
        player_names,
        rules_version: setup.rules_version,
        time_control: setup.time_control.as_ref().map(TimeControl::to_json),
        engine: engine_name(),
        created_at,
        ts: created_at,
    })
    .map_err(|e| e.to_string())
}

/// Creates the log with the header. Fails if the file already exists: two games do not share a log.
pub fn create_log(path: &Path, header: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(header.as_bytes())?;
    file.write_all(b"\n")
}

/// Appends a line to the log (a single `write`, no `fsync`).
pub fn append_line(path: &Path, line: &str) -> io::Result<()> {
    let mut text = String::with_capacity(line.len() + 1);
    text.push_str(line);
    text.push('\n');
    OpenOptions::new()
        .append(true)
        .open(path)?
        .write_all(text.as_bytes())
}

/// Trims the line that a failed write (full disk) left half-written at the end of the log: without
/// this the next line would stick to it and spoil both. Only runs after a failure.
pub fn trim_partial_line(path: &Path) -> io::Result<()> {
    let bytes = fs::read(path)?;
    let keep = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    if keep < bytes.len() {
        OpenOptions::new()
            .write(true)
            .open(path)?
            .set_len(keep as u64)?;
    }
    Ok(())
}

/// The log read: the header and the decisions (without the clock telemetry).
#[derive(Debug)]
pub struct Log {
    pub setup: Setup,
    /// The header line as it was written: the viewer returns it whole (`setup` of
    /// `GET /replays/{id}`), with the 128-bit seed intact.
    pub header: String,
    pub decisions: Vec<Value>,
    /// Bytes up to the last `\n`: what comes after is a half line (power loss in the middle
    /// of the write).
    pub valid_len: u64,
    pub file_len: u64,
}

/// Reads the log. A last line without `\n` is discarded (`valid_len`); `NUL` or bad JSON in the middle is a
/// damaged log, and the error says which line.
pub fn read_log(path: &Path) -> Result<Log, String> {
    let bytes = fs::read(path).map_err(|e| format!("cannot read the replay log: {e}"))?;
    let file_len = bytes.len() as u64;
    let Some(last) = bytes.iter().rposition(|b| *b == b'\n') else {
        return Err("the replay log has no complete record".into());
    };
    let body = &bytes[..=last];
    if body.contains(&0) {
        return Err("the replay log is damaged (NUL bytes)".into());
    }
    let text = std::str::from_utf8(body).map_err(|_| "the replay log is not valid UTF-8")?;
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    let Some((_, first)) = lines.next() else {
        return Err("the replay log is empty".into());
    };
    let setup = Setup::parse(first).map_err(|e| e.to_string())?;
    let mut decisions = Vec::new();
    for (n, line) in lines {
        let record: Value = serde_json::from_str(line)
            .map_err(|e| format!("replay log line {} is not valid JSON: {e}", n + 1))?;
        if !record.is_object() {
            return Err(format!("replay log line {} is not an object", n + 1));
        }
        if is_decision(&record) {
            decisions.push(record);
        }
    }
    Ok(Log {
        setup,
        header: first.trim().to_string(),
        decisions,
        valid_len: last as u64 + 1,
        file_len,
    })
}

/// Cuts the half line at the end of the log, so the next lines start clean.
pub fn truncate_log(path: &Path, len: u64) -> io::Result<()> {
    OpenOptions::new().write(true).open(path)?.set_len(len)
}

/// `games/<id>.meta.json`: what the log does not have. The tokens stay here (and only here): without them the
/// redone game would have no way to authenticate anyone.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Meta {
    pub version: u32,
    pub game_id: String,
    /// Each hero's id in table order (reds, then blues): the index is the seat.
    pub heroes: Vec<String>,
    /// `token -> hero_id`, in table order.
    pub player_tokens: Map<String, Value>,
    pub spectator_token: String,
    /// `{hero_id: name}`; empty if nobody gave a name.
    pub hero_names: Map<String, Value>,
    pub created_at: f64,
    /// Some player has already joined (marks the first entry).
    pub joined: bool,
    /// The game options that change how it is redone (`GameOptions`).
    pub undo: bool,
    /// The pending starting-position swap requests: screen state that the log does not keep and that
    /// must survive a restart (F11). Absent until someone asks for the first swap, so the
    /// ordinary game's file is the usual one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swaps: Option<SwapMeta>,
    /// The clock state of a timed game (`Clock::to_json`): stays outside the log, which only
    /// keeps the automatic choices, and must survive a restart. Absent in a game
    /// without time, so its file is the usual one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<Value>,
    /// The heroes a bot plays (Python's `bot_specs`: `{hero id: {"kind", "search"}}`).
    /// Absent in a game without a bot, so its file is the usual one.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub bot_specs: Map<String, Value>,
}

/// `Meta::swaps`: the counter of request ids already issued and the requests still pending.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwapMeta {
    pub issued: u64,
    pub requests: Vec<PendingSwap>,
}

/// A pending swap request: the id in hexadecimal (32 digits, as on screen), who asked and who
/// was asked (table indices).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSwap {
    pub id: String,
    pub from: u8,
    pub to: u8,
}

impl SwapMeta {
    /// What the session has now, in disk format; `None` if nobody ever asked for a swap.
    pub fn of(issued: u64, requests: &[SwapRequest]) -> Option<SwapMeta> {
        (issued != 0 || !requests.is_empty()).then(|| SwapMeta {
            issued,
            requests: requests
                .iter()
                .map(|r| PendingSwap {
                    id: id_hex(r.id),
                    from: r.from,
                    to: r.to,
                })
                .collect(),
        })
    }

    /// `of(..) == Some(self)`, without building anything.
    pub fn is(&self, issued: u64, requests: &[SwapRequest]) -> bool {
        self.issued == issued
            && self.requests.len() == requests.len()
            && self
                .requests
                .iter()
                .zip(requests)
                .all(|(a, b)| a.from == b.from && a.to == b.to && a.id == id_hex(b.id))
    }

    /// The requests as the engine stores them; an id that is not hexadecimal becomes a request that does not exist.
    pub fn requests(&self) -> Vec<SwapRequest> {
        self.requests
            .iter()
            .filter_map(|p| {
                Some(SwapRequest {
                    id: u128::from_str_radix(&p.id, 16).ok()?,
                    from: p.from,
                    to: p.to,
                })
            })
            .collect()
    }
}

impl Meta {
    pub fn options(&self) -> GameOptions {
        GameOptions { undo: self.undo }
    }

    /// Writes it whole, swapping the file in one go (a half-written `meta.json` is never left).
    pub fn write(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string(self).map_err(io::Error::other)?;
        let written = File::create(&tmp)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .and_then(|()| fs::rename(&tmp, path));
        if written.is_err() {
            // Full disk or a folder without permission: the half-written temporary file is not left behind.
            let _ = fs::remove_file(&tmp);
        }
        written
    }

    pub fn read(path: &Path) -> Result<Meta, String> {
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }
}

/// The `meta.json`s in the folder, so the registry knows the games after a restart.
pub fn read_metas(dir: &Path) -> Vec<(PathBuf, Result<Meta, String>)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().ends_with(".meta.json"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|p| (p.clone(), Meta::read(&p)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use goa2::domain::state::GameType;

    fn setup() -> Setup {
        Setup {
            map: "forgotten_island".into(),
            red: vec!["Arien".into()],
            blue: vec!["Brogan".into()],
            game_type: GameType::Long,
            cheats: false,
            seed: u128::MAX - 12345,
            tie_breaker: None,
            rules_version: goa2::engine::replay::RULES_VERSION,
            time_control: None,
        }
    }

    #[test]
    fn the_header_has_the_python_keys_and_the_exact_128_bit_seed() {
        let line = setup_line("abc", &setup(), &Map::new(), 1.5).unwrap();
        assert!(line.starts_with(r#"{"v":1,"type":"setup","game_id":"abc","map":"forgotten_island","red":["Arien"],"blue":["Brogan"],"game_type":"LONG","cheats":false,"seed":340282366920938463463374607431768199110,"tie_breaker_team":null,"player_names":{},"rules_version":11,"time_control":null,"engine":"goa2-rust-"#), "{line}");
        assert_eq!(Setup::parse(&line).unwrap(), setup());
    }

    #[test]
    fn a_half_written_last_line_is_dropped_and_a_damaged_middle_is_an_error() {
        let dir = std::env::temp_dir().join(format!("goa2-store-{}", std::process::id()));
        let path = dir.join("x.jsonl");
        let header = setup_line("x", &setup(), &Map::new(), 1.0).unwrap();
        let _ = fs::remove_dir_all(&dir);
        create_log(&path, &header).unwrap();
        append_line(
            &path,
            r#"{"type":"pass","r":1,"t":1,"hero":"hero_arien","ts":2.0}"#,
        )
        .unwrap();
        append_line(&path, r#"{"type":"clock","event":"STARTED","r":1,"t":1}"#).unwrap();
        // A half line, as after a power loss.
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(br#"{"type":"commit","r":1,"t":1,"he"#).unwrap();
        drop(f);
        let log = read_log(&path).unwrap();
        assert_eq!(
            log.decisions.len(),
            1,
            "the clock is not a decision, the broken line does not count"
        );
        assert!(log.valid_len < log.file_len);
        truncate_log(&path, log.valid_len).unwrap();
        append_line(
            &path,
            r#"{"type":"pass","r":1,"t":2,"hero":"hero_brogan","ts":3.0}"#,
        )
        .unwrap();
        assert_eq!(read_log(&path).unwrap().decisions.len(), 2);

        // Two games do not share a log.
        assert!(create_log(&path, &header).is_err());

        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"\x00\x00\x00\n").unwrap();
        drop(f);
        assert!(read_log(&path).unwrap_err().contains("NUL"));
        fs::write(&path, format!("{header}\nthis is not json\n")).unwrap();
        assert!(read_log(&path).unwrap_err().contains("line 2"));
        fs::write(&path, "").unwrap();
        assert!(read_log(&path).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn meta_round_trips_and_replaces_atomically() {
        let dir = std::env::temp_dir().join(format!("goa2-meta-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("g.meta.json");
        let mut meta = Meta {
            version: 1,
            game_id: "g".into(),
            heroes: vec!["hero_arien".into(), "hero_brogan".into()],
            player_tokens: Map::from_iter([
                ("tok1".to_string(), Value::from("hero_arien")),
                ("tok2".to_string(), Value::from("hero_brogan")),
            ]),
            spectator_token: "spec".into(),
            hero_names: Map::new(),
            created_at: 1.0,
            joined: false,
            undo: true,
            swaps: None,
            clock: None,
            bot_specs: Map::new(),
        };
        meta.write(&path).unwrap();
        // Without a swap request the file is the usual one: the key does not even appear.
        assert!(!fs::read_to_string(&path).unwrap().contains("swaps"));
        meta.joined = true;
        let asked = [SwapRequest {
            id: 0x1234_u128 << 100 | 0xabc,
            from: 0,
            to: 1,
        }];
        meta.swaps = SwapMeta::of(3, &asked);
        meta.write(&path).unwrap();
        let back = Meta::read(&path).unwrap();
        assert!(back.joined && back.undo);
        let swaps = back.swaps.as_ref().unwrap();
        assert!(swaps.is(3, &asked) && !swaps.is(2, &asked) && !swaps.is(3, &[]));
        assert_eq!(swaps.requests(), asked);
        assert_eq!(SwapMeta::of(0, &[]), None);
        assert_eq!(back.heroes, meta.heroes);
        assert_eq!(read_metas(&dir).len(), 1);
        assert!(!dir.join("g.meta.json.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
