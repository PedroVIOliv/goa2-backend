//! Parity check of rules and contract by the games recorded from Python
//! (`tools/conferencia/trace_games.py`).
//!
//! Each game is redone decision by decision, with the same choices. At each decision it compares:
//! - the rules: the state summary and what was offered (type, who answers, can skip and the
//!   set of options). A difference is a failure;
//! - the contract: the events emitted since the previous decision (complete and in order) and the
//!   whole request as the frontend receives it (text, fields and the options in Python's order). A difference
//!   is a failure when all the heroes of the game are ready (`effects::hero_is_ready`); otherwise
//!   it goes into the report.
//!
//! - the per-player view: when the recorded decision has `vh`, it builds each recipient's message
//!   (each hero and the spectator: `view`, `input_request`, `awaiting_input`, `events`) and compares
//!   the CRC-32 of the bytes. A different canonical (sorted keys) is a failure; a different raw (the order of the
//!   keys) with an equal canonical goes into the report and starts failing when the
//!   parity check matches entirely (`RAW_VIEW_STRICT`). A decision without `vh` does not compare the view. With
//!   `VIEW_DUMP=folder` the test writes Rust's message (`rust-<n>-<recipient>.json`, keys
//!   sorted) of the first decision that differs, for a `diff` against `dump_view.py`.
//!
//! Two known differences are accepted, and only those: the texts and fields of Pedro's pull requests #81 (names
//! in prompts) and #67 (`barrier_radius`, `barrier_origin_id` in the effects) are turned back into production's form on
//! Rust's side before comparing (`tests/common/production.rs`). The recorded data is not touched.
//!
//! A stretch not yet ported ends that game without failing and goes into the report: it is the
//! construction frontier.
//!
//! Besides the replay from the start, each recorded resume point (turn start, end of
//! turn 4) is loaded (`goa2::engine::snapshot`) and redone up to the next point: that way an effect
//! not ported in round 1 does not hide the rest of the game.
//!
//! The games are read through a queue and redone in parallel (one per thread, at most 8): only
//! those in progress stay in memory (~130 MB each; `TRACE_JOBS=n` limits), and the report
//! comes out in file order.

use flate2::Crc;
use goa2::data::{CardState, HeroDef, Stat};
use goa2::domain::board::{Board, Hex};
use goa2::domain::rules_version::CURRENT;
use goa2::domain::state::{CardId, EntityId, Game, GameType, Phase, State, create_game, digest};
use goa2::domain::view::{self, Pieces, Viewer};
use goa2::domain::visibility;
use goa2::domain::wire::{Events, event_json, request_json, selection_json};
use goa2::engine::{Choice, Player, ReqKind, Sel, process_stack, submit_input};
use serde_json::{Map, Value, json};
use std::io::{BufRead, BufReader};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, Once};

/// The two differences from production that the comparison accepts (pull requests #81 and #67).
#[path = "common/production.rs"]
mod production;

/// A different raw CRC (the key order) with an equal canonical is a failure, not just a report.
/// Became `true` when Arien × Brogan matched fully (2026-12-07): the key order is checked.
const RAW_VIEW_STRICT: bool = true;

/// The recorded games, one at a time: (file, game). With `TRACE=rowenna` in the environment, only
/// the files with that text in the name: it is the cycle of whoever ports a hero. `TRACE_DIR=folder` reads
/// another folder (the candidates from `gravar_cobertura.py --salvar-todas`), to hunt for divergence.
fn traces() -> impl Iterator<Item = (String, Value)> {
    let only = std::env::var("TRACE").unwrap_or_default();
    let dir = std::env::var("TRACE_DIR").unwrap_or_else(|_| "tests/fixtures/traces".into());
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().contains(&only))
        .collect();
    paths.sort();
    paths.into_iter().flat_map(|path| {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let file = std::fs::File::open(&path).unwrap();
        BufReader::new(flate2::read::GzDecoder::new(file))
            .lines()
            .map(move |line| (name.clone(), serde_json::from_str(&line.unwrap()).unwrap()))
    })
}

/// The recorded game's table, created under `version` (`None`: the header's `rules_version`, and a header
/// without it is the current one).
fn new_game(heroes: &[HeroDef], head: &Value, version: Option<u8>) -> (Game, State) {
    let names = |k: &str| -> Vec<String> {
        head[k]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().into())
            .collect()
    };
    let (red, blue) = (names("red"), names("blue"));
    let board = Board::builtin(head["map"].as_str().unwrap()).unwrap();
    let game_type = if head["game_type"] == "QUICK" {
        GameType::Quick
    } else {
        GameType::Long
    };
    let (mut game, st) = create_game(
        board,
        heroes,
        &red.iter().map(String::as_str).collect::<Vec<_>>(),
        &blue.iter().map(String::as_str).collect::<Vec<_>>(),
        game_type,
        head["seed"].as_u64().unwrap() as u128,
    )
    .unwrap();
    // The rules version the recorder created the game under (`--rules-version`).
    if let Some(v) = version.or(head["rules_version"].as_u64().map(|v| v as u8)) {
        assert!(v <= CURRENT, "rules version {v} is not played");
        game.rules_version = v;
    }
    (game, st)
}

fn canon(v: &Value) -> String {
    let mut out = Vec::new();
    canon_into(v, &mut out);
    String::from_utf8(out).expect("JSON is UTF-8")
}

/// Same as the recorder's json.dumps(sort_keys=True, separators=(",", ":"), ensure_ascii=False).
fn canon_into(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Object(m) => {
            let mut entries: Vec<(&String, &Value)> = m.iter().collect();
            entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
            out.push(b'{');
            for (i, (k, v)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                serde_json::to_writer(&mut *out, k).expect("write to Vec");
                out.push(b':');
                canon_into(v, out);
            }
            out.push(b'}');
        }
        Value::Array(a) => {
            out.push(b'[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                canon_into(v, out);
            }
            out.push(b']');
        }
        _ => serde_json::to_writer(&mut *out, v).expect("write to Vec"),
    }
}

/// `v` with the keys sorted at every level (to write the `diff` file).
fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut entries: Vec<(&String, &Value)> = m.iter().collect();
            entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(k, v)| (k.clone(), sorted(v)))
                    .collect::<Map<_, _>>(),
            )
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        _ => v.clone(),
    }
}

/// The first place where two JSONs differ (path and the two values), for the message.
fn first_diff(a: &Value, b: &Value, path: &str) -> Option<String> {
    let short = |v: &Value| v.to_string().chars().take(300).collect::<String>();
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                match y.get(k) {
                    None => return Some(format!("{path}/{k}: only in rust: {}", short(v))),
                    Some(w) => {
                        if let Some(d) = first_diff(v, w, &format!("{path}/{k}")) {
                            return Some(d);
                        }
                    }
                }
            }
            y.keys()
                .find(|k| !x.contains_key(*k))
                .map(|k| format!("{path}/{k}: only in python: {}", short(&y[k])))
        }
        (Value::Array(x), Value::Array(y)) => {
            for (i, (v, w)) in x.iter().zip(y).enumerate() {
                if let Some(d) = first_diff(v, w, &format!("{path}[{i}]")) {
                    return Some(d);
                }
            }
            (x.len() != y.len())
                .then(|| format!("{path}: {} items in rust, {} in python", x.len(), y.len()))
        }
        _ if a == b => None,
        _ => Some(format!("{path}: rust {} × python {}", short(a), short(b))),
    }
}

/// A recipient's message, as the server builds it (`view`, the request they can see, who
/// is awaited and the events already filtered); `pieces` says where the board and the heroes come from.
fn message(
    game: &Game,
    st: &State,
    viewer: Viewer,
    request: Option<&Value>,
    events: &[Value],
    pieces: &mut dyn Pieces,
) -> Value {
    let mut m = Map::new();
    m.insert("view".into(), view::build_with(game, st, viewer, pieces));
    if let Some(mine) = request.and_then(|r| visibility::request_for(game, st, r, viewer)) {
        m.insert("input_request".into(), mine);
    }
    m.insert(
        "awaiting_input".into(),
        json!(visibility::awaiting(game, st)),
    );
    if !events.is_empty() {
        m.insert(
            "events".into(),
            Value::Array(visibility::events_for(game, st, events, viewer)),
        );
    }
    let mut message = Value::Object(m);
    production::production_message(&mut message, game, st);
    message
}

/// Runs the stack to the next decision (an open request or planning).
fn advance(game: &Game, st: &mut State) -> Result<(), String> {
    while st.phase != Phase::Planning && st.request.is_none() && st.phase != Phase::GameOver {
        if st.stack.is_empty() {
            return Err("empty stack with no decision".into());
        }
        process_stack(game, st);
    }
    Ok(())
}

fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// The "not ported" panic is the expected end of a stretch: it does not dirty the output.
fn quiet_not_ported() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let msg = info
                .payload()
                .downcast_ref::<String>()
                .map(String::as_str)
                .unwrap_or("");
            if !msg.starts_with("not ported") {
                default(info);
            }
        }));
    });
}

/// A part of the already serialized view: only its CRC matters (raw and canonical), which is joined with those
/// of the other parts through `Crc::combine`.
struct PieceCrc {
    raw: Crc,
    canon: Crc,
}

fn piece_crc(v: &Value) -> PieceCrc {
    let mut raw = Crc::new();
    raw.update(&serde_json::to_vec(v).expect("serialize"));
    let mut bytes = Vec::new();
    canon_into(v, &mut bytes);
    let mut canon = Crc::new();
    canon.update(&bytes);
    PieceCrc { raw, canon }
}

/// What the board depends on besides what does not change: who is on each tile and the order of
/// `entity_locations`.
type BoardKey = (Vec<Option<EntityId>>, Vec<EntityId>);

/// What a hero's view depends on (`view::hero_view`): their state, that of their cards, which
/// have an active effect, the runes and the items from before the upgrade phase.
#[derive(PartialEq)]
struct HeroKey {
    hand: Vec<CardId>,
    discard: Vec<CardId>,
    played: Vec<Option<CardId>>,
    current: Option<CardId>,
    /// The second card (Emmitt): the revealed one, the one confirmed in planning and the first of the pair, and
    /// whether the hero can still play the second.
    extra: (Option<CardId>, Option<CardId>, Option<CardId>, bool, bool),
    gold: u16,
    level: u8,
    items: Vec<(Stat, i8)>,
    runes: Option<[goa2::data::Rune; 4]>,
    wish: u8,
    cards: Vec<(CardState, bool, u8)>,
    active: Vec<bool>,
    reveal: Option<Vec<(Stat, i8)>>,
}

fn hero_key(game: &Game, st: &State, h: u8) -> HeroKey {
    let (hs, g) = (&st.heroes[h as usize], &game.heroes[h as usize]);
    let ids: Vec<CardId> = g
        .deck
        .clone()
        .chain(g.ultimate)
        .chain(g.spells.clone())
        .collect();
    HeroKey {
        hand: hs.hand.clone(),
        discard: hs.discard.clone(),
        played: hs.played.clone(),
        current: hs.current,
        extra: (
            hs.extra,
            hs.pending_second,
            st.pending_inputs
                .iter()
                .find(|(x, _)| *x == h)
                .and_then(|p| p.1),
            st.phase == goa2::domain::state::Phase::Planning,
            goa2::engine::phases::planning_open_for_second_card(game, st, h),
        ),
        gold: hs.gold,
        level: hs.level,
        items: hs.items.clone(),
        runes: hs.rune_slots,
        wish: hs.wish_cast_count,
        cards: ids
            .iter()
            .map(|&c| {
                let inst = &st.cards[c as usize];
                (inst.state, inst.facedown, inst.initiative_override)
            })
            .collect(),
        active: ids
            .iter()
            .map(|&c| st.active_effects.iter().any(|e| e.source_card == Some(c)))
            .collect(),
        reveal: st
            .upgrade_reveal
            .as_ref()
            .and_then(|r| r.0.iter().find(|(x, _)| *x == h))
            .map(|(_, items)| items.clone()),
    }
}

/// The hero as seen by the owner and by whoever is not.
struct HeroPieces {
    key: HeroKey,
    own: PieceCrc,
    other: PieceCrc,
}

/// The text left in place of a part while the message is serialized, as the JSON writes it
/// (the CRC from before and after it is combined with the part's).
const BOARD_MARK: &str = "\u{1}board\u{1}";

fn hero_mark(h: u8, own: bool) -> String {
    format!("\u{1}hero{h}{}\u{1}", u8::from(own))
}

fn mark_json(mark: &str) -> String {
    serde_json::to_string(mark).expect("serialize")
}

/// The parts replaced by marks.
struct Marks;

impl Pieces for Marks {
    fn board(&mut self, _: &Game, _: &State) -> Value {
        Value::String(BOARD_MARK.into())
    }

    fn hero(&mut self, _: &Game, _: &State, h: u8, own: bool) -> Value {
        Value::String(hero_mark(h, own))
    }
}

/// The CRC-32 of `text` with each mark replaced by its CRC chunk.
fn crc_spliced(text: &str, marks: &[(String, &Crc)]) -> u32 {
    let mut at: Vec<(usize, usize, &Crc)> = marks
        .iter()
        .map(|(m, piece)| {
            (
                text.find(m.as_str()).expect("mark in the message"),
                m.len(),
                *piece,
            )
        })
        .collect();
    at.sort_by_key(|a| a.0);
    let mut crc = Crc::new();
    let mut from = 0;
    for (pos, len, piece) in at {
        let mut part = Crc::new();
        part.update(&text.as_bytes()[from..pos]);
        crc.combine(&part);
        crc.combine(piece);
        from = pos + len;
    }
    let mut tail = Crc::new();
    tail.update(&text.as_bytes()[from..]);
    crc.combine(&tail);
    crc.sum()
}

/// `VIEW_DUMP` writes only the first divergence of the process.
static DUMPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The per-player view check of a game. The board and each hero's view are
/// equal for all recipients and almost never change from one decision to the next: the test
/// serializes them once and keeps only the CRC (redone when each one's key changes).
#[derive(Default)]
struct ViewCheck {
    board: Option<(BoardKey, PieceCrc)>,
    heroes: Vec<Option<HeroPieces>>,
    /// Messages compared and, among them, those with a different raw CRC (equal canonical).
    compared: usize,
    raw_differ: usize,
    first_raw: Option<String>,
}

impl ViewCheck {
    /// Brings the board and each hero's view up to date for state `st`.
    fn refresh(&mut self, game: &Game, st: &State) {
        let key = (st.occupant.to_vec(), st.board_order());
        if self.board.as_ref().is_none_or(|(k, _)| *k != key) {
            self.board = Some((key, piece_crc(&view::board(game, st))));
        }
        self.heroes.resize_with(game.heroes.len(), || None);
        for h in 0..game.heroes.len() as u8 {
            let key = hero_key(game, st, h);
            let slot = &mut self.heroes[h as usize];
            if slot.as_ref().is_none_or(|p| p.key != key) {
                *slot = Some(HeroPieces {
                    own: piece_crc(&view::hero_view(game, st, h, true)),
                    other: piece_crc(&view::hero_view(game, st, h, false)),
                    key,
                });
            }
        }
    }
}

/// With `VIEW_DUMP=folder`, writes Rust's message for each recipient at decision `n`:
/// `rust-<n>-<recipient>.json` (sorted keys, for `diff` against `dump_view.py --out`) and
/// `.raw.json` (in the order Rust writes it, against `dump_view.py --raw`). Only the first time
/// in the process: the first divergence, or the decision of `VIEW_DUMP_AT`. Returns whether it wrote.
fn dump_views(
    game: &Game,
    st: &State,
    n: usize,
    viewers: &[Viewer],
    request: Option<&Value>,
    events: &[Value],
) -> bool {
    let Ok(dir) = std::env::var("VIEW_DUMP") else {
        return false;
    };
    if DUMPED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    let dir = std::path::Path::new(&dir);
    let _ = std::fs::create_dir_all(dir);
    for viewer in viewers {
        let msg = message(game, st, *viewer, request, events, &mut view::Full);
        let name = viewer_name(game, *viewer);
        let write = |suffix: &str, v: &Value| {
            let text = serde_json::to_string_pretty(v).expect("serialize") + "\n";
            let _ = std::fs::write(dir.join(format!("rust-{n}-{name}{suffix}.json")), text);
        };
        write("", &sorted(&msg));
        write(".raw", &msg);
    }
    true
}

/// The contract check (events and requests) of a game.
struct Contract {
    /// All the heroes of the game are ready: a difference is a failure.
    strict: bool,
    /// Comparisons that matched and that did not.
    same: usize,
    different: usize,
    /// The first difference, for the report.
    first: Option<String>,
    views: ViewCheck,
}

impl Contract {
    /// Each recipient's view at decision `n` (`d`) against the recorded CRCs (`vh`). The message's
    /// events are the recorded ones: the events check is `events`'s, and that way a replay
    /// that starts at a resume point also compares its first decision.
    fn views(&mut self, game: &Game, st: &State, n: usize, d: &Value) -> Result<(), String> {
        let Some(vh) = d.get("vh") else {
            return Ok(());
        };
        let (Some(want_raw), Some(want_canon)) = (vh[0].as_array(), vh[1].as_array()) else {
            return Err("malformed vh".into());
        };
        let viewers: Vec<Viewer> = (0..game.heroes.len() as u8)
            .map(Viewer::Hero)
            .chain([Viewer::Spectator])
            .collect();
        if want_raw.len() != viewers.len() || want_canon.len() != viewers.len() {
            return Err(format!(
                "vh has {} recipients, the game has {}",
                want_raw.len(),
                viewers.len()
            ));
        }
        let events: &[Value] = d["events"].as_array().map_or(&[], Vec::as_slice);
        let request = st.request.as_ref().map(|r| request_json(game, st, r));
        if std::env::var("VIEW_DUMP_AT").is_ok_and(|at| at == n.to_string()) {
            dump_views(game, st, n, &viewers, request.as_ref(), events);
        }
        self.views.refresh(game, st);
        let check = &mut self.views;
        let board = &check.board.as_ref().expect("just computed").1;
        let mut bad = None;
        for (i, viewer) in viewers.iter().enumerate() {
            let msg = message(game, st, *viewer, request.as_ref(), events, &mut Marks);
            // The parts the message carries: the board and, for each hero, the owner's view or
            // the non-owner's.
            let mut parts: Vec<(String, &PieceCrc)> = vec![(mark_json(BOARD_MARK), board)];
            for (h, pieces) in check.heroes.iter().enumerate() {
                let pieces = pieces.as_ref().expect("just computed");
                let own = *viewer == Viewer::Hero(h as u8);
                let piece = if own { &pieces.own } else { &pieces.other };
                parts.push((mark_json(&hero_mark(h as u8, own)), piece));
            }
            let raw_parts: Vec<(String, &Crc)> =
                parts.iter().map(|(m, p)| (m.clone(), &p.raw)).collect();
            let canon_parts: Vec<(String, &Crc)> =
                parts.iter().map(|(m, p)| (m.clone(), &p.canon)).collect();
            let raw = crc_spliced(&serde_json::to_string(&msg).expect("serialize"), &raw_parts);
            let canon = crc_spliced(&canon(&msg), &canon_parts);
            check.compared += 1;
            if u64::from(canon) != want_canon[i].as_u64().unwrap_or(u64::MAX) {
                bad = Some((i, *viewer));
                break;
            }
            if u64::from(raw) != want_raw[i].as_u64().unwrap_or(u64::MAX) {
                check.raw_differ += 1;
                let what = format!(
                    "decision {n}, {}: same view with the keys in another order (raw CRC)",
                    viewer_name(game, *viewer)
                );
                if RAW_VIEW_STRICT {
                    return Err(what);
                }
                check.first_raw.get_or_insert(what);
            }
        }
        let Some((i, viewer)) = bad else {
            return Ok(());
        };
        // It differed: Rust's whole message, to compare and to write.
        let whole = |v: Viewer| message(game, st, v, request.as_ref(), events, &mut view::Full);
        let name = viewer_name(game, viewer);
        let mut why = format!("recipient {name}: different view (canonical CRC)");
        match d.get("vf").and_then(|f| f.get(i)) {
            Some(want) => {
                let got = whole(viewer);
                why += &format!(
                    "\n  {}",
                    first_diff(&got, want, "").unwrap_or("only the key order".into())
                );
            }
            None => {
                why += "\n  without the whole view recorded at this decision: tools/conferencia/dump_view.py (branch training) \
                        --decision N and VIEW_DUMP=folder show both";
            }
        }
        if dump_views(game, st, n, &viewers, request.as_ref(), events) {
            why += "\n  rust messages written to VIEW_DUMP";
        }
        Err(why)
    }

    fn differs(&mut self, what: String) -> Result<(), String> {
        if self.strict {
            return Err(what);
        }
        self.different += 1;
        self.first.get_or_insert(what);
        Ok(())
    }

    /// The events emitted since the previous comparison against the recorded ones. `whole` false: the
    /// replay started at a resume point, and the events from before it were left out; what
    /// Rust emitted must be the end of the recorded list.
    fn events(
        &mut self,
        game: &Game,
        st: &mut State,
        want: &Value,
        whole: bool,
    ) -> Result<(), String> {
        let got: Vec<Value> = st
            .take_events()
            .iter()
            .map(|e| event_json(game, st, e))
            .collect();
        // A game recorded before the events entered the recorder.
        let Some(want) = want.as_array() else {
            return Ok(());
        };
        if got == *want || (!whole && want.ends_with(&got)) {
            self.same += 1;
            return Ok(());
        }
        self.differs(format!(
            "different events\n  rust:   {}\n  python: {}",
            json!(got),
            json!(want)
        ))
    }

    /// The request as the frontend receives it against the recorded `to_dict()`.
    fn request(&mut self, game: &Game, st: &State, want: &Value) -> Result<(), String> {
        if want.is_null() {
            return Ok(());
        }
        let got = production::production_request_json(game, st, st.request.as_ref().unwrap());
        if got == *want {
            self.same += 1;
            return Ok(());
        }
        self.differs(format!(
            "different request (JSON)\n  rust:   {got}\n  python: {want}"
        ))
    }

    fn summary(&self) -> String {
        let mut line = match &self.first {
            None => format!("same contract in {} comparisons", self.same),
            Some(first) => format!(
                "contract: {} equal, {} different; the first: {}",
                self.same,
                self.different,
                first
                    .replace('\n', " ")
                    .chars()
                    .take(400)
                    .collect::<String>()
            ),
        };
        if self.views.compared > 0 {
            line += &format!("; views: {} messages", self.views.compared);
            if let Some(first) = &self.views.first_raw {
                line += &format!(
                    ", {} with a different raw CRC (the first: {first})",
                    self.views.raw_differ
                );
            }
        }
        line
    }
}

/// The recipient's name in the messages and in the `VIEW_DUMP` files.
fn viewer_name(game: &Game, viewer: Viewer) -> String {
    match viewer {
        Viewer::Hero(h) => game.heroes[h as usize].id.clone(),
        Viewer::Spectator => "spectator".into(),
        Viewer::All => "all".into(),
    }
}

/// Redoes recorded decisions; returns how many agreed and where it stopped. `first` is the number
/// of the first of them in the game (for the messages). `whole`: the replay comes from the start of the
/// game (the first decision's events are whole).
fn replay(
    game: &Game,
    st: &mut State,
    decisions: &[Value],
    first: usize,
    contract: &mut Contract,
    mut whole: bool,
) -> Result<(usize, String), String> {
    // The view: all the decisions of the replay from the start; in the stretches, only the first, which is the one
    // that comes straight from the loaded snapshot (the others go through the engine, already checked in the replay).
    let every_view = whole;
    for (i, d) in decisions.iter().enumerate() {
        // The decision agreed (summary and offers) and was answered; a "not ported" after
        // that still counts it.
        let mut agreed = false;
        let step = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
            advance(game, st)?;
            let got = digest(game, st);
            if got != d["state"] {
                return Err(format!(
                    "different summary\n  rust:   {got}\n  python: {}",
                    d["state"]
                ));
            }
            contract.events(game, st, &d["events"], whole)?;
            whole = true;
            if every_view || i == 0 {
                contract.views(game, st, first + i, d)?;
            }
            if d["kind"] == "planning" {
                if st.phase != Phase::Planning {
                    return Err(format!("python plans, rust is at {:?}", st.phase));
                }
                let hid = d["hero"].as_str().unwrap();
                let h = game.heroes.iter().position(|g| g.id == hid).unwrap() as u8;
                let mut hand: Vec<String> = st.heroes[h as usize]
                    .hand
                    .iter()
                    .map(|c| game.cards[*c as usize].id.clone())
                    .collect();
                hand.sort();
                if json!(hand) != d["options"] {
                    return Err(format!("different hand: {hand:?} × {}", d["options"]));
                }
                agreed = true;
                let before = st.phase;
                match d["answer"].as_str() {
                    None => {
                        goa2::engine::phases::pass_turn(game, st, h).map_err(|e| e.to_string())?
                    }
                    // The "done" of whoever plays two cards (Emmitt with the ultimate).
                    Some("FINISH") => goa2::engine::phases::finish_planning(game, st, h)
                        .map_err(|e| e.to_string())?,
                    Some(cid) => {
                        let c = st.heroes[h as usize]
                            .hand
                            .iter()
                            .copied()
                            .find(|c| game.cards[*c as usize].id == cid)
                            .unwrap();
                        goa2::engine::phases::commit_card(game, st, h, c)
                            .map_err(|e| e.to_string())?;
                    }
                }
                if st.phase != before {
                    process_stack(game, st);
                }
                return Ok(());
            }
            let Some(req) = st.request.clone() else {
                return Err(format!(
                    "python asks for {} and rust has no request",
                    d["type"]
                ));
            };
            let player = match req.player {
                Player::Hero(h) => game.heroes[h as usize].id.clone(),
                Player::Team(t) => format!("team:{}", t.name()),
                Player::Simultaneous => "simultaneous".into(),
            };
            if req.kind == ReqKind::UpgradePhase {
                // The recorder writes [[hero, ordered pairs]]; Rust offers the pairs' cards
                // in sequence, pair by pair.
                let mut by_hero: std::collections::BTreeMap<String, Vec<Vec<String>>> =
                    Default::default();
                for pair in req.options.chunks(2) {
                    let ids = |s: &Sel| match s {
                        Sel::Card(c) => (*c, game.cards[*c as usize].id.clone()),
                        _ => panic!("upgrade option with no card"),
                    };
                    let (c0, id0) = ids(&pair[0]);
                    let mut ids = vec![id0, ids(&pair[1]).1];
                    ids.sort();
                    let h = game.card_owner(c0).unwrap();
                    by_hero
                        .entry(game.heroes[h as usize].id.clone())
                        .or_default()
                        .push(ids);
                }
                let got: Value = by_hero
                    .into_iter()
                    .map(|(h, mut pairs)| {
                        pairs.sort();
                        json!([h, pairs])
                    })
                    .collect();
                if (req.kind.name(), player.as_str(), &got)
                    != (
                        d["type"].as_str().unwrap(),
                        d["player"].as_str().unwrap(),
                        &d["options"],
                    )
                {
                    return Err(format!(
                        "different upgrade request\n  rust:   {player} {got}\n  python: {} {}",
                        d["player"], d["options"]
                    ));
                }
                contract.request(game, st, &d["request"])?;
                let cid = d["answer"]["card_id"]
                    .as_str()
                    .ok_or("upgrade with no answer")?;
                let sel = *req
                    .options
                    .iter()
                    .find(|o| matches!(o, Sel::Card(c) if game.cards[*c as usize].id == cid))
                    .unwrap();
                agreed = true;
                submit_input(st, sel).map_err(|e| e.to_string())?;
                process_stack(game, st);
                return Ok(());
            }
            // The rules: the set of options (in canonical order, as the recorder writes them).
            let mut options: Vec<(String, Sel)> = req
                .options
                .iter()
                .map(|o| (canon(&selection_json(game, st, o)), *o))
                .collect();
            options.sort_by(|a, b| a.0.cmp(&b.0));
            let want: Vec<String> = d["options"].as_array().unwrap().iter().map(canon).collect();
            let got_req = (
                req.kind.name(),
                player.as_str(),
                req.can_skip,
                options.iter().map(|o| o.0.clone()).collect::<Vec<_>>(),
            );
            let want_req = (
                d["type"].as_str().unwrap(),
                d["player"].as_str().unwrap(),
                d["can_skip"].as_bool().unwrap(),
                want,
            );
            if got_req != want_req {
                return Err(format!(
                    "different request\n  rust:   {got_req:?}\n  python: {want_req:?}"
                ));
            }
            // The contract: the whole request, with the text and the options in Python's order.
            contract.request(game, st, &d["request"])?;
            // A malformed answer (`gravar_situacoes.py`): a tile, card, unit or number that the
            // request did not offer. The step refuses it and repeats the request, like Python.
            if d["crooked"] == true {
                // A tile ({q, r, s}), a number, a card or a unit (the id).
                let c = |k: &str| d["answer"][k].as_i64().map(|v| v as i8);
                let sel = match (d["answer"].as_str(), d["answer"].as_i64(), c("q"), c("r")) {
                    (_, Some(n), _, _) => Some(Sel::Int(n)),
                    (Some(id), _, _, _) => game
                        .cards
                        .iter()
                        .position(|card| card.id == id)
                        .map(|i| Sel::Card(i as CardId))
                        .or_else(|| {
                            st.entities
                                .iter()
                                .position(|e| game.entity_py_id(e) == id)
                                .map(|e| Sel::Entity(e as EntityId))
                        })
                        // A text that is not a number (`int("abc")` fails in Python): Rust's engine
                        // has no way to store it (the server refuses it earlier, an intentional difference
                        // in section 7 of the server design); any choice that is not a number
                        // reaches the step, and the outcome is the same: the request repeats.
                        .or_else(|| {
                            (req.kind == ReqKind::SelectNumber).then_some(Sel::Choice(Choice::Skip))
                        }),
                    (None, None, Some(q), Some(r)) => Some(Sel::Hex(Hex::new(q, r))),
                    _ => None,
                };
                let sel =
                    sel.ok_or_else(|| format!("malformed answer with no value: {}", d["answer"]))?;
                agreed = true;
                submit_input(st, sel).map_err(|e| e.to_string())?;
                process_stack(game, st);
                return Ok(());
            }
            let answer = canon(&d["answer"]);
            let sel = match options.iter().find(|o| o.0 == answer) {
                Some(o) => o.1,
                None if d["answer"] == "SKIP" && req.can_skip => Sel::Choice(Choice::Skip),
                None if d["answer"] == "DONE" && req.can_skip => Sel::Choice(Choice::Done),
                None => return Err(format!("answer {answer} outside the options")),
            };
            agreed = true;
            submit_input(st, sel).map_err(|e| e.to_string())?;
            process_stack(game, st);
            Ok(())
        }));
        match step {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(format!("decision {}: {e}", first + i)),
            Err(panic) => {
                let msg = panic_message(panic);
                if msg.starts_with("not ported") {
                    return Ok((i + agreed as usize, msg));
                }
                return Err(format!("decision {}: panic: {msg}", first + i));
            }
        }
    }
    Ok((decisions.len(), "end of game".into()))
}

/// Compares two states in full (the `Debug`), pointing at the first different line.
fn same_state(got: &State, want: &State) -> Result<(), String> {
    let (a, b) = (format!("{got:#?}"), format!("{want:#?}"));
    if a == b {
        return Ok(());
    }
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let i = a
        .iter()
        .zip(&b)
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    let context = |v: &[&str]| v[i.saturating_sub(8)..(i + 3).min(v.len())].join("\n");
    Err(format!(
        "different state at line {i}\n--- rust:\n{}\n--- snapshot:\n{}",
        context(&a),
        context(&b)
    ))
}

fn point_name(p: &Value) -> String {
    match p["point"].as_str().unwrap() {
        "end_phase" => format!("round {} (end of turn 4)", p["round"]),
        _ => format!("round {} turn {}", p["round"], p["turn"]),
    }
}

/// Runs to the end of the game (or to the next point), handling the "not ported".
fn finish(game: &Game, st: &mut State) -> Result<Option<String>, String> {
    match catch_unwind(AssertUnwindSafe(|| {
        if st.phase == Phase::GameOver {
            Ok(())
        } else {
            advance(game, st)
        }
    })) {
        Ok(r) => r.map(|()| None),
        Err(panic) => {
            let msg = panic_message(panic);
            if msg.starts_with("not ported") {
                Ok(Some(msg))
            } else {
                Err(format!("panic: {msg}"))
            }
        }
    }
}

/// Redoes a stretch: from point `p` to the next point (or to the end of the game). On reaching
/// a turn start, where Rust stops by itself, it checks the whole state against the snapshot; on
/// reaching the end of the game, the winner, the final summary and the end events.
fn segment(
    game: &Game,
    p: &Value,
    next: Option<&Value>,
    decisions: &[Value],
    end_of_game: &Value,
    contract: &mut Contract,
) -> Result<String, String> {
    let mut st = match goa2::engine::snapshot::load(game, p) {
        Ok(st) => st,
        Err(why) => return Ok(format!("skipped: {why}")),
    };
    if digest(game, &st) != p["digest"] {
        return Err(format!(
            "snapshot loaded with a different summary\n  rust:   {}\n  python: {}",
            digest(game, &st),
            p["digest"]
        ));
    }
    st.events = Events::on();
    let start = p["decision"].as_u64().unwrap() as usize;
    let end = next.map_or(decisions.len(), |n| {
        n["decision"].as_u64().unwrap() as usize
    });
    if p["point"] == "end_phase"
        && let Err(panic) = catch_unwind(AssertUnwindSafe(|| {
            goa2::engine::phases::start_end_phase(game, &mut st)
        }))
    {
        let msg = panic_message(panic);
        if msg.starts_with("not ported") {
            return Ok(format!("0 of {} decisions; {msg}", end - start));
        }
        return Err(format!("start_end_phase: panic: {msg}"));
    }
    let (n, stop) = replay(
        game,
        &mut st,
        &decisions[start..end],
        start,
        contract,
        false,
    )?;
    // A "not ported" when processing the answer to the stretch's last decision also ends the
    // stretch: the step that panicked has already left the stack and the state is no longer valid.
    if n < end - start || stop.starts_with("not ported") {
        return Ok(format!("{n} of {} decisions; {stop}", end - start));
    }
    // The point set up by the situations recorder (`gravar_situacoes.py`) comes from a Python setup
    // with no decision: the stretch that reaches it has no state to compare.
    if next.is_some_and(|x| x["point"] == "end_phase" || x["arranged"] == true) {
        return Ok(format!("{n} of {n} decisions; reached the next point"));
    }
    if let Some(msg) =
        finish(game, &mut st).map_err(|e| format!("on the way to the next point: {e}"))?
    {
        return Ok(format!(
            "{n} of {n} decisions; {msg} (before the next point)"
        ));
    }
    let Some(next) = next else {
        let winner = match st.individual_winner {
            Some(h) => Some(game.heroes[h as usize].id.as_str()),
            None => st.winner.map(|t| t.name()),
        };
        // A game cut off by `--max-rounds` (the scenarios) or by Python's step cap (a
        // hunt that never ends) stops with no winner: only the final summary counts.
        let capped = matches!(
            end_of_game["reason"].as_str(),
            Some("max_rounds" | "max_steps")
        );
        if (!capped && (st.phase != Phase::GameOver || json!(winner) != end_of_game["winner"]))
            || digest(game, &st) != end_of_game["final"]
        {
            return Err(format!(
                "different end of game\n  rust:   {:?} {winner:?} {}\n  python: {} {}",
                st.phase,
                digest(game, &st),
                end_of_game["winner"],
                end_of_game["final"]
            ));
        }
        contract
            .events(game, &mut st, &end_of_game["events"], n > 0)
            .map_err(|e| format!("at the end of the game: {e}"))?;
        if capped {
            return Ok(format!("{n} of {n} decisions; same game cut-off"));
        }
        return Ok(format!(
            "{n} of {n} decisions; same end of game (winner {})",
            end_of_game["winner"]
        ));
    };
    // The events stay out of the comparison: the snapshot does not have them.
    st.events = Events::default();
    match goa2::engine::snapshot::load(game, next) {
        Ok(want) => same_state(&st, &want).map_err(|e| format!("at the next point: {e}"))?,
        Err(_) if digest(game, &st) != next["digest"] => {
            return Err("at the next point: different summary".into());
        }
        Err(_) => {}
    }
    Ok(format!(
        "{n} of {n} decisions; reached the next point, same state"
    ))
}

#[test]
fn games_follow_the_reference() {
    quiet_not_ported();
    let heroes = goa2::data::heroes().unwrap();
    // Each game in progress takes ~130 MB: 8 at the same time reach ~930 MB. `TRACE_JOBS=n`
    // limits it (1 is one at a time, ~140 MB).
    let workers = std::env::var("TRACE_JOBS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(8)));
    let queue = Mutex::new(traces().enumerate());
    let done = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    // Reading the game happens under the lock; the check, outside it.
                    let next = queue.lock().unwrap().next();
                    let Some((i, (file, g))) = next else { break };
                    let outcome = check_game(&heroes, &file, &g);
                    done.lock().unwrap().push((i, outcome));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by_key(|(i, _)| *i);
    let games = done.len();
    let mut report = Vec::new();
    let mut failures = Vec::new();
    let mut compared = 0;
    for (_, o) in done {
        report.extend(o.report);
        failures.extend(o.failures);
        compared += o.compared;
    }
    report.push(format!(
        "{games} games; same contract (events and requests) in {compared} comparisons of the replay from the start"
    ));
    println!("{}", report.join("\n"));
    assert!(games > 0);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// A `rules-gateNN-*` game is recorded by production under version NN-1 and diverges there from what it plays
/// under version NN (rule NN's old branch against its new one). Redone under NN it must fail: if it
/// still matched, the game would not exercise the gate and the test above would not need the old branch.
#[test]
fn rules_gate_games_need_the_old_branch() {
    quiet_not_ported();
    let heroes = goa2::data::heroes().unwrap();
    let mut seen = 0;
    for (file, g) in traces() {
        let Some(gate) = file
            .strip_prefix("rules-gate")
            .and_then(|rest| rest.get(..2))
            .and_then(|n| n.parse::<u8>().ok())
        else {
            continue;
        };
        seen += 1;
        let recorded = g["game"]["rules_version"].as_u64();
        assert_eq!(
            recorded,
            Some(u64::from(gate) - 1),
            "{file}: a gate {gate} game is recorded under version {}",
            gate - 1
        );
        let under_new_rule = check_game_at(&heroes, &file, &g, Some(gate));
        // `GATE_REPORT=1`: where each game first stops matching under version NN, to cite in the notes.
        if std::env::var("GATE_REPORT").is_ok()
            && let Some(first) = under_new_rule.failures.first()
        {
            eprintln!("{file}: {}", first.lines().next().unwrap_or(""));
        }
        assert!(
            !under_new_rule.failures.is_empty(),
            "{file}: still matches under version {gate}: the game does not exercise the gate"
        );
    }
    if std::env::var("TRACE").is_err() && std::env::var("TRACE_DIR").is_err() {
        assert!(seen >= 10, "{seen} rules-gate games");
    }
}

/// What one game's check leaves for the report.
#[derive(Default)]
struct Outcome {
    report: Vec<String>,
    failures: Vec<String>,
    /// Contract comparisons that matched in the replay from the start.
    compared: usize,
}

/// Redoes a recorded game: the replay from the start and then stretch by stretch.
fn check_game(heroes: &[HeroDef], file: &str, g: &Value) -> Outcome {
    check_game_at(heroes, file, g, None)
}

/// `check_game` with the game created under `version` instead of the one it was recorded under.
fn check_game_at(heroes: &[HeroDef], file: &str, g: &Value, version: Option<u8>) -> Outcome {
    let ready = |name: &Value| {
        let def = heroes.iter().find(|h| h.name == name.as_str().unwrap());
        def.is_some_and(|h| goa2::effects::hero_is_ready(h).unwrap())
    };
    let mut report = Vec::new();
    let mut failures = Vec::new();
    let mut compared = 0;
    // A one-lap `loop`: each early exit from the game is a `break`.
    'game: {
        let head = &g["game"];
        // The table and the player go into the game's name: in a large-scale hunt the seed repeats.
        let names = |side: &str| {
            let list: Vec<&str> = head[side]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            list.join("+")
        };
        let seed = format!(
            "{} ({} x {}, {} {})",
            head["seed"],
            names("red"),
            names("blue"),
            head["game_type"].as_str().unwrap_or("?"),
            head["agent"].as_str().unwrap_or("random"),
        );
        let (game, mut st) = new_game(heroes, head, version);
        // The creation: the summary, and the start snapshot loads into the same state as `create_game`.
        if digest(&game, &st) != head["initial"] {
            failures.push(format!(
                "{file} seed {seed}: creation with a different summary"
            ));
            break 'game;
        }
        let loaded = goa2::engine::snapshot::load(&game, &g["points"][0]).unwrap();
        if let Err(e) = same_state(&loaded, &st) {
            failures.push(format!("{file} seed {seed}: initial snapshot: {e}"));
            break 'game;
        }
        let decisions = g["decisions"].as_array().unwrap();
        if decisions.is_empty() {
            break 'game;
        }
        let players = head["red"].as_array().unwrap().iter();
        let mut contract = Contract {
            strict: players.chain(head["blue"].as_array().unwrap()).all(ready),
            same: 0,
            different: 0,
            first: None,
            views: ViewCheck::default(),
        };
        st.events = Events::on();
        // Scenario (`gravar_empurrao.py`): Python set up the state in the middle of the game, with no
        // decision, so the replay from the start does not hold; only the stretches from the snapshots.
        if head["scenario"].is_null() {
            match replay(&game, &mut st, decisions, 0, &mut contract, true) {
                Ok((n, stop)) => {
                    // A ready hero does not reach a `not_ported!`: stopping before the end is a failure.
                    if contract.strict && stop != "end of game" {
                        failures.push(format!(
                            "{file} seed {seed}: game of ready heroes stopped at {n} of {} decisions: {stop}",
                            decisions.len()
                        ));
                    }
                    let mut line = format!(
                        "{file} seed {seed}: {n} of {} decisions; {stop}",
                        decisions.len()
                    );
                    // The whole game: the events after the last decision.
                    if stop == "end of game" {
                        let end = finish(&game, &mut st).and_then(|stopped| match stopped {
                            Some(msg) => Ok(format!("; {msg}")),
                            None => contract
                                .events(&game, &mut st, &g["end"]["events"], true)
                                .map(|()| String::new()),
                        });
                        match end {
                            Ok(more) => line += &more,
                            Err(e) => failures.push(format!("{file} seed {seed}: at the end: {e}")),
                        }
                    }
                    report.push(format!("{line}; {}", contract.summary()));
                }
                Err(e) => failures.push(format!("{file} seed {seed}: {e}")),
            }
        }
        compared += contract.same;
        // Stretch by stretch, from each resume point.
        let points = g["points"].as_array().unwrap();
        let (mut reached, mut skipped) = (0, 0);
        for (i, p) in points.iter().enumerate() {
            let name = format!("{file} seed {seed} stretch {i}, {}", point_name(p));
            match segment(
                &game,
                p,
                points.get(i + 1),
                decisions,
                &g["end"],
                &mut contract,
            ) {
                Ok(line) => {
                    if contract.strict && line.contains("not ported") {
                        failures.push(format!("{name}: ready heroes reached a not ported: {line}"));
                    }
                    reached += (line.contains("reached the next point")
                        || line.contains("same end of game"))
                        as usize;
                    skipped += line.starts_with("skipped") as usize;
                    report.push(format!("  {name}: {line}"));
                }
                Err(e) => failures.push(format!("{name}: {e}")),
            }
        }
        report.push(format!(
            "{file} seed {seed}: {} stretches, {reached} reached the next point (or the same end), {skipped} skipped; {} view messages compared in the replay and in the stretches",
            points.len(),
            contract.views.compared
        ));
    }
    Outcome {
        report,
        failures,
        compared,
    }
}
