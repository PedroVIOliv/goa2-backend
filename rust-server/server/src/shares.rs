//! Shared replays: the link that closes the game (`goa2/server/shares.py`, `share_bake.py`,
//! `share_mint.py`).
//!
//! A share is a token that gives read access to the replay of **one** finished game, without
//! being an administrator. The token is the credential, and does not carry the game id. The game is **baked**
//! once: redone from the log from start to end with the omniscient view, and each position becomes a body
//! `{view, position, winner}`. After that serving a position is reading a file, with no engine.
//!
//! The format on disk is Python's, and the two servers read each other's shares
//! (the links already distributed remain valid):
//!
//! ```text
//! shares/.by-game/<sha256(game_id)>.json   {"game_id","token"}: game -> link
//! shares/<token>/meta.json                 setup, decisions, total, groups
//! shares/<token>/g0000.json.br             positions 0..K, in brotli
//! shares/<token>/g0175.json.br             positions 175.., in brotli
//! ```
//!
//! A group is a whole snapshot (the `keyframe`) plus one RFC 6902 patch per following position:
//! `{"start": 175, "keyframe": {...}, "patches": [[op, ...], ...]}`. Neighboring positions differ by
//! one decision, so the patch is ~1.7 KB against ~120 KB for the snapshot. The group closes when the compressed
//! patches weigh twice the compressed snapshot (or at 512 patches).
//!
//! **Memory.** The bake keeps two positions (the previous and the current, `Value`) and the open group as
//! text; nothing grows with the game's size beyond the group's text (at most 512 patches).

use crate::ids;
use crate::replays::{self, Loaded, raw};
use flate2::write::GzEncoder;
use flate2::{Compress, Compression, FlushCompress};
use goa2::data::HeroDef;
use goa2::domain::board::Board;
use goa2::engine::replay;
use goa2::engine::session::GameOptions;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// The file format: 2 is groups; without the mark (1) it is one gzip file per position, which the older
/// Python shares still have and which is only read.
pub const SHARE_FORMAT: u32 = 2;

/// Quality 9: at 11 each group costs 1.7 s against 47 ms on the Raspberry, for a 15% gain.
const BROTLI_QUALITY: i32 = 9;
/// 1 MiB window (Python uses 4 MiB, the default): a group has a few hundred KB, so the
/// size comes out the same (measured on 1,648 decisions: 356,323 against 356,324 bytes) and the bake's peak drops
/// 6 MB (42 to 36 MB).
const BROTLI_WINDOW: i32 = 20;
const GZIP_FALLBACK_LEVEL: u32 = 6;
/// The group closes when the compressed patches go over twice the compressed snapshot.
const BUDGET_MULTIPLE: u64 = 2;
/// Measure the size every 8 patches, and not every one.
const CHECK_EVERY: usize = 8;
/// Cap on a group, whatever the budget.
const MAX_GROUP: usize = 512;

const GAME_INDEX_DIR: &str = ".by-game";
const GAME_INDEX_READY: &str = ".complete";

/// The characters of a token (`secrets.token_urlsafe`): anything else is a link that does not
/// exist, and never becomes a file path.
pub fn token_ok(token: &str) -> bool {
    !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn share_dir(root: &Path, token: &str) -> Option<PathBuf> {
    token_ok(token).then(|| root.join(token))
}

fn group_name(start: usize) -> String {
    format!("g{start:04}.json.br")
}

/// `{start, count}` of a group in `meta.json`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupRef {
    pub start: usize,
    pub count: usize,
}

fn one() -> u32 {
    1
}

/// The `meta.json`, as Python writes it (the keys in this order).
#[derive(Serialize, Deserialize)]
pub struct Meta {
    pub token: String,
    pub game_id: String,
    pub setup: Box<RawValue>,
    pub decisions: Box<RawValue>,
    #[serde(default)]
    pub total_decisions: usize,
    #[serde(default)]
    pub engine: Option<Box<RawValue>>,
    #[serde(default)]
    pub created_at: Option<f64>,
    #[serde(default = "one")]
    pub format: u32,
    #[serde(default)]
    pub groups: Vec<GroupRef>,
    #[serde(default)]
    pub size_bytes: u64,
}

impl Meta {
    pub fn is_grouped(&self) -> bool {
        self.format >= 2
    }

    /// `group_start_for`: the group that has the position is the last one that starts at or before it. Without a group
    /// list (damaged meta), the first.
    pub fn group_start_for(&self, index: usize) -> usize {
        self.groups
            .iter()
            .take_while(|g| g.start <= index)
            .last()
            .map_or(0, |g| g.start)
    }
}

/// The token's `meta.json`, or `None` if the token does not exist, was revoked or the file cannot be read:
/// unknown, malformed and revoked are the same 404.
pub fn load_meta(root: &Path, token: &str) -> Option<Meta> {
    let path = share_dir(root, token)?.join("meta.json");
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// What `GET /shares` shows for each link (the `meta.json` without the setup or the decisions).
#[derive(Deserialize)]
struct Summary {
    token: String,
    game_id: String,
    #[serde(default)]
    total_decisions: usize,
    #[serde(default)]
    created_at: Option<f64>,
    #[serde(default)]
    engine: Option<Box<RawValue>>,
    #[serde(default)]
    size_bytes: u64,
}

/// `GET /shares`: the live links, from newest to oldest; a directory that cannot be read drops out of the
/// list.
pub fn list(root: &Path) -> Vec<Value> {
    let mut found = Vec::new();
    for summary in summaries(root) {
        found.push((summary.created_at.unwrap_or(0.0), summary));
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found
        .into_iter()
        .map(|(_, s)| {
            // `engine` and `created_at` absent come out `null`, like Python's `m.get(...)`.
            let mut entry = serde_json::Map::new();
            entry.insert("token".into(), json!(s.token));
            entry.insert("game_id".into(), json!(s.game_id));
            entry.insert("total_decisions".into(), json!(s.total_decisions));
            entry.insert("created_at".into(), json!(s.created_at));
            entry.insert(
                "engine".into(),
                s.engine
                    .and_then(|e| serde_json::from_str(e.get()).ok())
                    .unwrap_or(Value::Null),
            );
            entry.insert("size_bytes".into(), json!(s.size_bytes));
            Value::Object(entry)
        })
        .collect()
}

fn summaries(root: &Path) -> Vec<Summary> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| fs::read(e.path().join("meta.json")).ok())
        .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
        .collect()
}

/// `revoke_share`: deletes the link's directory (and the index, if it still points to it).
pub fn revoke(root: &Path, token: &str) -> bool {
    let meta = load_meta(root, token);
    let Some(dir) = share_dir(root, token).filter(|d| d.is_dir()) else {
        return false;
    };
    if fs::remove_dir_all(&dir).is_err() {
        return false;
    }
    if let Some(meta) = meta {
        remove_game_index(root, &meta.game_id, token);
    }
    true
}

// ---- Game -> link index --------------------------------------------------------------------------

fn game_index_path(root: &Path, game_id: &str) -> PathBuf {
    let digest = Sha256::digest(game_id.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    root.join(GAME_INDEX_DIR).join(format!("{hex}.json"))
}

/// Writes a small file in one go (never one half-written).
fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let staged = path.with_file_name(format!(".{name}.{}.tmp", ids::hex(ids::random_u128()?)));
    let result = fs::write(&staged, text).and_then(|()| fs::rename(&staged, path));
    if result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    result
}

fn write_game_index(root: &Path, game_id: &str, token: &str) -> io::Result<()> {
    let text = serde_json::to_string(&json!({"game_id": game_id, "token": token}))
        .map_err(io::Error::other)?;
    write_atomic(&game_index_path(root, game_id), &text)
}

/// Removes the index only if it still names this link (a newer link may have taken its place).
fn remove_game_index(root: &Path, game_id: &str, token: &str) {
    let path = game_index_path(root, game_id);
    let Ok(text) = fs::read_to_string(&path) else {
        return;
    };
    let record: Option<Value> = serde_json::from_str(&text).ok();
    let ours = record.as_ref().is_none_or(|r| {
        r.get("game_id").and_then(Value::as_str) == Some(game_id)
            && r.get("token").and_then(Value::as_str) == Some(token)
    });
    if ours {
        let _ = fs::remove_file(path);
    }
}

/// The index names a link, and the link exists and is this game's.
fn indexed(root: &Path, game_id: &str) -> Option<String> {
    let path = game_index_path(root, game_id);
    let record: Value = serde_json::from_str(&fs::read_to_string(&path).ok()?).ok()?;
    let token = record
        .get("token")
        .and_then(Value::as_str)
        .filter(|_| record.get("game_id").and_then(Value::as_str) == Some(game_id))?;
    match load_meta(root, token) {
        Some(m) if m.game_id == game_id && m.token == token => Some(token.to_string()),
        _ => {
            // Old or damaged index: it goes away, and whoever calls looks again.
            let _ = fs::remove_file(path);
            None
        }
    }
}

/// Indexes the links that have no index yet (those from before the index, or baked by a server that
/// did not write it) and leaves the mark that it finished. A directory that cannot be read leaves the mark out: the
/// next call tries again.
fn index_existing(root: &Path) {
    let ready = root.join(GAME_INDEX_DIR).join(GAME_INDEX_READY);
    if ready.is_file() {
        return;
    }
    let mut seen = std::collections::HashSet::new();
    // The newest first: if a game has two links, the newest counts.
    let mut all = summaries(root);
    all.sort_by(|a, b| {
        b.created_at
            .unwrap_or(0.0)
            .total_cmp(&a.created_at.unwrap_or(0.0))
    });
    let readable = all.len();
    for summary in all {
        if seen.insert(summary.game_id.clone()) {
            let _ = write_game_index(root, &summary.game_id, &summary.token);
        }
    }
    let present = fs::read_dir(root).map_or(0, |entries| {
        entries
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .count()
    });
    if readable >= present {
        let _ = write_atomic(&ready, "1");
    }
}

/// `share_for_game`: the game's live link, if there is one. With the index it is one read; the first missing
/// index does a single sweep and leaves the mark.
pub fn share_for_game(root: &Path, game_id: &str) -> Option<String> {
    if let Some(token) = indexed(root, game_id) {
        return Some(token);
    }
    let had_index = game_index_path(root, game_id).exists();
    if !root.join(GAME_INDEX_DIR).join(GAME_INDEX_READY).is_file() {
        index_existing(root);
        return indexed(root, game_id);
    }
    // An index that existed and pointed to a link that vanished may be an interrupted deletion:
    // sweeps. An ordinary miss after the migration returns without sweeping.
    if !had_index {
        return None;
    }
    let found = summaries(root).into_iter().find(|s| s.game_id == game_id)?;
    let _ = write_game_index(root, game_id, &found.token);
    Some(found.token)
}

// ---- Bake ----------------------------------------------------------------------------------------

/// Why a log did not become a share.
#[derive(Debug, PartialEq)]
pub enum BakeError {
    /// The game has no winner.
    Unfinished,
    /// The log cannot be redone: `at` decisions applied and the reason.
    Drift { at: usize, error: String },
    /// The disk.
    Io(String),
}

impl From<io::Error> for BakeError {
    fn from(e: io::Error) -> BakeError {
        BakeError::Io(e.to_string())
    }
}

/// The patches of one pass, already as text: `[{"op":...},...]`.
struct Ops {
    buf: Vec<u8>,
    any: bool,
}

impl Ops {
    fn new() -> Ops {
        Ops {
            buf: vec![b'['],
            any: false,
        }
    }

    fn op(&mut self, op: &str, path: &str, value: Option<&Value>) {
        if self.any {
            self.buf.push(b',');
        }
        self.any = true;
        self.buf.extend_from_slice(br#"{"op":""#);
        self.buf.extend_from_slice(op.as_bytes());
        self.buf.extend_from_slice(br#"","path":"#);
        // `to_writer` into a `Vec` does not fail; the path text comes out escaped as JSON.
        let _ = serde_json::to_writer(&mut self.buf, path);
        if let Some(value) = value {
            self.buf.extend_from_slice(br#","value":"#);
            let _ = serde_json::to_writer(&mut self.buf, value);
        }
        self.buf.push(b'}');
    }

    fn finish(mut self) -> Vec<u8> {
        self.buf.push(b']');
        self.buf
    }
}

/// The `~` and the `/` of a key in a JSON pointer (RFC 6901).
fn push_key(path: &mut String, key: &str) {
    path.push('/');
    for c in key.chars() {
        match c {
            '~' => path.push_str("~0"),
            '/' => path.push_str("~1"),
            c => path.push(c),
        }
    }
}

/// The RFC 6902 patch that takes `left` to `right`: objects key by key, lists position by position
/// (`remove` at the end, `add` at the end), the rest by `replace`. Only `add`, `remove` and `replace`.
fn diff(left: &Value, right: &Value, path: &mut String, ops: &mut Ops) {
    match (left, right) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, new) in b {
                let at = path.len();
                push_key(path, key);
                match a.get(key) {
                    Some(old) => diff(old, new, path, ops),
                    None => ops.op("add", path, Some(new)),
                }
                path.truncate(at);
            }
            for key in a.keys().filter(|k| !b.contains_key(*k)) {
                let at = path.len();
                push_key(path, key);
                ops.op("remove", path, None);
                path.truncate(at);
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            // Each removal shortens the list: the next one's index is the same.
            let mut shift = 0;
            for i in 0..a.len().max(b.len()) {
                let at = path.len();
                path.push('/');
                path.push_str(&(i - shift).to_string());
                match (a.get(i), b.get(i)) {
                    (Some(old), Some(new)) => diff(old, new, path, ops),
                    (Some(_), None) => {
                        shift += 1;
                        ops.op("remove", path, None);
                    }
                    (None, Some(new)) => ops.op("add", path, Some(new)),
                    (None, None) => {}
                }
                path.truncate(at);
            }
        }
        _ if left == right => {}
        _ => ops.op("replace", path, Some(right)),
    }
}

pub fn make_patch(left: &Value, right: &Value) -> Vec<u8> {
    let mut ops = Ops::new();
    diff(left, right, &mut String::new(), &mut ops);
    ops.finish()
}

/// Measures, without storing anything, how much a text compresses at level 1 (a single stream, with a flush on each
/// measure): it is what Python does with `gzip.compress(.., 1)` to decide where to close the group.
struct Proxy {
    stream: Compress,
}

impl Proxy {
    fn new() -> Proxy {
        Proxy {
            stream: Compress::new(Compression::fast(), false),
        }
    }

    /// Appends `data` to the stream and returns the compressed bytes up to here.
    fn feed(&mut self, mut data: &[u8]) -> u64 {
        let mut out = [0u8; 16 * 1024];
        loop {
            let (in_before, out_before) = (self.stream.total_in(), self.stream.total_out());
            if self
                .stream
                .compress(data, &mut out, FlushCompress::Sync)
                .is_err()
            {
                break;
            }
            let used = (self.stream.total_in() - in_before) as usize;
            data = &data[used..];
            let produced = (self.stream.total_out() - out_before) as usize;
            if data.is_empty() && produced < out.len() {
                break;
            }
        }
        self.stream.total_out()
    }
}

fn brotli_compress(data: &[u8]) -> io::Result<Vec<u8>> {
    let params = brotli::enc::BrotliEncoderParams {
        quality: BROTLI_QUALITY,
        lgwin: BROTLI_WINDOW,
        ..Default::default()
    };
    let mut out = Vec::with_capacity(data.len() / 6 + 64);
    brotli::BrotliCompress(&mut &data[..], &mut out, &params)?;
    Ok(out)
}

/// The open group: the snapshot (as text), the patches (as text) and the budget count.
struct Group {
    start: usize,
    keyframe: Vec<u8>,
    patches: Vec<Vec<u8>>,
    proxy: Proxy,
    keyframe_proxy: u64,
    /// How many patches have already gone through the `proxy`.
    measured: usize,
}

impl Group {
    fn open(start: usize, keyframe: &Value) -> Group {
        let keyframe = serde_json::to_vec(keyframe).unwrap_or_default();
        let mut proxy = Proxy::new();
        let keyframe_proxy = proxy.feed(&keyframe);
        Group {
            start,
            keyframe,
            patches: Vec::new(),
            proxy,
            keyframe_proxy,
            measured: 0,
        }
    }

    /// `over_budget`: the group grew too much after the last patch.
    fn over_budget(&mut self) -> bool {
        if self.patches.len() >= MAX_GROUP {
            return true;
        }
        if !self.patches.len().is_multiple_of(CHECK_EVERY) {
            return false;
        }
        let mut total_out = 0;
        for patch in &self.patches[self.measured..] {
            total_out = self.proxy.feed(patch);
        }
        self.measured = self.patches.len();
        total_out.saturating_sub(self.keyframe_proxy) > BUDGET_MULTIPLE * self.keyframe_proxy
    }

    /// The group's text: `{"start":S,"keyframe":{...},"patches":[[...],...]}`.
    fn text(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(
            self.keyframe.len() + self.patches.iter().map(|p| p.len() + 1).sum::<usize>() + 64,
        );
        out.extend_from_slice(format!(r#"{{"start":{},"keyframe":"#, self.start).as_bytes());
        out.extend_from_slice(&self.keyframe);
        out.extend_from_slice(br#","patches":["#);
        for (i, patch) in self.patches.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            out.extend_from_slice(patch);
        }
        out.extend_from_slice(b"]}");
        out
    }
}

/// Writes the group to the directory and returns `(start, size on disk)`.
fn flush(dir: &Path, group: &Group) -> Result<(GroupRef, u64), BakeError> {
    let packed = brotli_compress(&group.text())?;
    fs::write(dir.join(group_name(group.start)), &packed)?;
    Ok((
        GroupRef {
            start: group.start,
            count: group.patches.len() + 1,
        },
        packed.len() as u64,
    ))
}

/// Redoes the game from start to end (without a view): the winner and whether the log can be redone. It is the 409 gate:
/// a game with no winner does not spend the bake.
fn replays_to_the_end(
    setup: &replay::Setup,
    live: &[&serde_json::Value],
    board: Board,
    heroes: &[HeroDef],
) -> Result<bool, BakeError> {
    let mut game =
        replay::build(setup, board, heroes, GameOptions { undo: true }, 0).map_err(|e| {
            BakeError::Drift {
                at: 0,
                error: e.to_string(),
            }
        })?;
    for (applied, record) in live.iter().enumerate() {
        replay::apply(&mut game, record).map_err(|e| BakeError::Drift {
            at: applied,
            error: e.to_string(),
        })?;
        let _ = game.st.take_events();
    }
    Ok(replays::has_winner(&game.st))
}

/// `bake_replay_share`: redoes the log, bakes each position and publishes the link. The `ov_rewind`s go out first
/// (`effective_indices`): the share's indexes are those of the timeline that counted, and a
/// decision the table voted to undo is never redone.
pub fn bake(
    root: &Path,
    game_id: &str,
    loaded: &Loaded,
    board: Board,
    heroes: &[HeroDef],
) -> Result<String, BakeError> {
    let setup = &loaded.log.setup;
    let all = &loaded.log.decisions;
    let live_indices = replay::effective_indices(all, all.len()).map_err(|e| BakeError::Drift {
        at: 0,
        error: e.to_string(),
    })?;
    let decisions: Vec<&Value> = live_indices.iter().map(|i| &all[*i]).collect();
    let total = decisions.len();

    if !replays_to_the_end(setup, &decisions, board.clone(), heroes)? {
        return Err(BakeError::Unfinished);
    }

    let token = ids::urlsafe_token()?;
    fs::create_dir_all(root)?;
    let staging = root.join(format!(".{token}.baking"));
    fs::create_dir(&staging)?;
    let baked = bake_into(&staging, &decisions, setup, board, heroes, total).and_then(
        |(groups, size_bytes)| {
            publish(
                root, &staging, &token, game_id, loaded, &decisions, groups, size_bytes,
            )
        },
    );
    if baked.is_err() {
        // The transit directory is ours (the name carries the token we just drew).
        let _ = fs::remove_dir_all(&staging);
    }
    baked.map(|()| token)
}

/// All the positions, in order, in groups inside `dir`.
fn bake_into(
    dir: &Path,
    decisions: &[&Value],
    setup: &replay::Setup,
    board: Board,
    heroes: &[HeroDef],
    total: usize,
) -> Result<(Vec<GroupRef>, u64), BakeError> {
    let mut game =
        replay::build(setup, board, heroes, GameOptions { undo: true }, 0).map_err(|e| {
            BakeError::Drift {
                at: 0,
                error: e.to_string(),
            }
        })?;
    let mut groups = Vec::new();
    let mut size_bytes = 0u64;
    let mut previous =
        replays::state_body(&game.game, &game.st, 0, total, setup.time_control.as_ref());
    let mut group = Group::open(0, &previous);
    for index in 1..=total {
        // A single walk forward: no position is redone from the seed.
        replay::apply(&mut game, decisions[index - 1]).map_err(|e| BakeError::Drift {
            at: index - 1,
            error: e.to_string(),
        })?;
        let _ = game.st.take_events();
        let body = replays::state_body(
            &game.game,
            &game.st,
            index,
            total,
            setup.time_control.as_ref(),
        );
        group.patches.push(make_patch(&previous, &body));
        previous = body;
        if group.over_budget() {
            // The patch that blew the budget goes out, and its position opens the next group: no
            // position is left without a group.
            group.patches.pop();
            let (reference, bytes) = flush(dir, &group)?;
            groups.push(reference);
            size_bytes += bytes;
            group = Group::open(index, &previous);
        }
    }
    let (reference, bytes) = flush(dir, &group)?;
    groups.push(reference);
    size_bytes += bytes;
    Ok((groups, size_bytes))
}

#[allow(clippy::too_many_arguments)]
fn publish(
    root: &Path,
    staging: &Path,
    token: &str,
    game_id: &str,
    loaded: &Loaded,
    decisions: &[&Value],
    groups: Vec<GroupRef>,
    size_bytes: u64,
) -> Result<(), BakeError> {
    let summaries: Vec<Value> = decisions
        .iter()
        .enumerate()
        .map(|(i, d)| replays::decision_summary(i, d))
        .collect();
    let setup = raw(&loaded.header);
    let meta = Meta {
        token: token.to_string(),
        game_id: game_id.to_string(),
        setup,
        decisions: raw(&summaries),
        total_decisions: decisions.len(),
        engine: Some(
            loaded
                .header
                .get("engine")
                .map_or_else(|| raw(&Value::Null), ToOwned::to_owned),
        ),
        created_at: Some(crate::store::now_secs()),
        format: SHARE_FORMAT,
        groups,
        size_bytes,
    };
    let text = serde_json::to_string(&meta).map_err(|e| BakeError::Io(e.to_string()))?;
    fs::write(staging.join("meta.json"), text)?;
    // The index goes before the rename, like Python: whoever looks does not find the half-made link
    // (the bake's gate hides this window), and a bake that dies here leaves an old index that the
    // query fixes.
    write_game_index(root, game_id, token)?;
    if let Err(e) = fs::rename(staging, root.join(token)) {
        remove_game_index(root, game_id, token);
        return Err(e.into());
    }
    Ok(())
}

// ---- Serving -------------------------------------------------------------------------------------

/// A group's body and its `Content-Encoding`: whoever accepts brotli receives the baked bytes
/// as they are; the others, a gzip made on the spot (no browser today falls here).
pub fn read_group(
    root: &Path,
    token: &str,
    start: usize,
    accepts_brotli: bool,
) -> Option<(Vec<u8>, &'static str)> {
    let stored = fs::read(share_dir(root, token)?.join(group_name(start))).ok()?;
    if accepts_brotli {
        return Some((stored, "br"));
    }
    let mut plain = Vec::with_capacity(stored.len() * 8);
    brotli::BrotliDecompress(&mut &stored[..], &mut plain).ok()?;
    let mut gz = GzEncoder::new(
        Vec::with_capacity(plain.len() / 6),
        Compression::new(GZIP_FALLBACK_LEVEL),
    );
    gz.write_all(&plain).ok()?;
    Some((gz.finish().ok()?, "gzip"))
}

/// A position of a share from before the groups: its gzip, as it is.
pub fn read_position(root: &Path, token: &str, index: usize) -> Option<Vec<u8>> {
    fs::read(share_dir(root, token)?.join(format!("{index:03}.json.gz"))).ok()
}

// The same patch applier as the integration test (`tests/share.rs`).
#[cfg(test)]
#[path = "../tests/support/patch.rs"]
mod patch;

#[cfg(test)]
mod tests {
    use super::patch::apply_patch;
    use super::*;

    fn patched(left: &Value, right: &Value) -> Value {
        let patch: Vec<Value> = serde_json::from_slice(&make_patch(left, right)).unwrap();
        let mut doc = left.clone();
        apply_patch(&mut doc, &patch);
        doc
    }

    #[test]
    fn a_patch_takes_the_left_document_to_the_right_one() {
        let cases = [
            (
                json!({"a": 1, "b": [1, 2, 3]}),
                json!({"a": 2, "b": [1, 2]}),
            ),
            (json!({"a": [1, 2]}), json!({"a": [1, 2, {"x": null}, 4]})),
            (
                json!({"a": {"b": 1}, "c": 2}),
                json!({"a": {"b": 1, "d": [ ]}}),
            ),
            (
                json!({"a/b": 1, "c~d": {"e": 2}}),
                json!({"a/b": 2, "c~d": {"e": 3}}),
            ),
            (
                json!({"k": [[1, 2], [3]]}),
                json!({"k": [[1], [3, 4, 5], []]}),
            ),
            (json!({"k": 1}), json!({"k": "um", "z": {"y": [1]}})),
            (json!({"k": [1, 2, 3, 4, 5]}), json!({"k": [1]})),
            (json!({"k": 1.0}), json!({"k": 1})),
            (json!({"same": {"x": [1]}}), json!({"same": {"x": [1]}})),
        ];
        for (left, right) in cases {
            assert_eq!(patched(&left, &right), right, "{left} -> {right}");
        }
        assert_eq!(make_patch(&json!({"a": 1}), &json!({"a": 1})), b"[]");
    }

    #[test]
    fn a_patch_escapes_the_keys_in_the_pointer() {
        let patch = make_patch(&json!({"a/b": {"c~d": 1}}), &json!({"a/b": {"c~d": 2}}));
        assert_eq!(
            String::from_utf8(patch).unwrap(),
            r#"[{"op":"replace","path":"/a~1b/c~0d","value":2}]"#
        );
    }

    #[test]
    fn a_group_closes_at_the_cap_and_whatever_it_holds_replays() {
        let mut group = Group::open(10, &json!({"n": 0}));
        for i in 0..MAX_GROUP {
            group
                .patches
                .push(make_patch(&json!({"n": i}), &json!({"n": i + 1})));
        }
        assert!(group.over_budget());
        let text: Value = serde_json::from_slice(&group.text()).unwrap();
        assert_eq!(text["start"], 10);
        assert_eq!(text["keyframe"], json!({"n": 0}));
        assert_eq!(text["patches"].as_array().unwrap().len(), MAX_GROUP);
    }

    #[test]
    fn tokens_that_are_not_urlsafe_never_become_paths() {
        assert!(token_ok("AbC-_123"));
        for bad in ["", "a/b", "..", "a b", "a.b", "é"] {
            assert!(!token_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_game_index_is_found_after_baking_and_forgotten_after_revoking() {
        let dir = std::env::temp_dir().join(format!("goa2-shares-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let meta = |token: &str, game: &str| {
            let d = dir.join(token);
            fs::create_dir_all(&d).unwrap();
            let text = serde_json::to_string(&json!({
                "token": token, "game_id": game, "setup": {}, "decisions": [],
                "total_decisions": 0, "created_at": 1.0, "format": 2, "groups": [], "size_bytes": 0,
            }))
            .unwrap();
            fs::write(d.join("meta.json"), text).unwrap();
        };
        // A link that no index knows (baked by another server): the first query finds it.
        meta("tokenA", "game1");
        assert_eq!(share_for_game(&dir, "game1").as_deref(), Some("tokenA"));
        assert!(dir.join(GAME_INDEX_DIR).join(GAME_INDEX_READY).is_file());
        assert_eq!(share_for_game(&dir, "game2"), None);
        // Revoking deletes the directory and the index.
        assert_eq!(list(&dir).len(), 1);
        assert!(revoke(&dir, "tokenA"));
        assert!(!revoke(&dir, "tokenA"));
        assert!(!revoke(&dir, "../etc"));
        assert_eq!(share_for_game(&dir, "game1"), None);
        assert!(list(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
