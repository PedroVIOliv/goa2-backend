//! The per-player view as chunks of bytes (F3): what the server sends on each `STATE_UPDATE`,
//! with the **same bytes** as `serde_json::to_string(&view::build_live(..))`, without building and
//! serializing the whole `Value` tree for each recipient.
//!
//! The board (`board.tiles` and `board.zones`, 80% of the bytes) is the same for everyone and almost never
//! changes; each hero has only two forms (the owner's and the others') and only changes when its state
//! changes. So:
//!
//! - the **board template** is made once per map (the text of `board` with `null` in each
//!   `occupant_id`, and where each `null` sits); building a state's board is copying the template and
//!   filling in the holes for whoever is on a tile;
//! - the **built board** is kept as long as `st.occupant` and the board order
//!   (`st.board_order()`, which decides `entity_locations`) do not change;
//! - each **hero** is kept in both forms, under the key of everything its view reads
//!   (`hero_key`): when the key changes, both forms are rebuilt at the time of use;
//! - the rest of the view (phase, effects, markers, tokens...) is small and is built **once per
//!   send**, not once per recipient; only what depends on who is looking (`unresolved_cards`,
//!   `tokens`, `starting_position`) goes out per recipient.
//!
//! A recipient's message is the concatenation of the chunks (`ViewParts::write`).
//!
//! **Where it lives.** The `ViewCache` belongs to the server, per game (`Live`), and not to the `State`: training
//! never creates it and pays nothing, not even a byte. With no recipient at all it keeps nothing
//! (`clear`). Cap: the built board (~70 KB), each hero's two forms (~7 KB each) and one
//! template per embedded map, shared among the games (`MOLDS`, at most 8, 70 KB each).
//!
//! **The trap.** A kept chunk is only valid if its key covers everything the corresponding
//! `Value` reads from the state. If `view::hero_view` starts reading something new, `hero_key` must
//! read the same, or the view goes stale with no error at all; `tests/view_bytes.rs` checks the bytes
//! against `view::build_live` at each decision of random games.

use crate::domain::board::Team;
use crate::domain::state::{CardId, EntityId, Game, Phase, State};
use crate::domain::view::{self, Viewer};
use crate::engine::phases::planning_open_for_second_card;
use crate::engine::rules::card_is_active;
use crate::engine::starting_positions::{self, SwapRequest};
use serde::Serialize;
use serde_json::{Map, Value};
use std::io;
use std::sync::{Arc, Mutex, PoisonError};

/// `serde_json::to_writer` on top of a `String`: what serde writes is always valid text
/// (each piece comes from a `str`), so the UTF-8 check of each write only costs the
/// piece.
struct Text<'a>(&'a mut String);

impl io::Write for Text<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let text =
            std::str::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        self.0.push_str(text);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Appends the JSON of `value` (compact, like `serde_json::to_string`) to the end of `out`, without
/// an intermediate text. A `Value` does not fail to become text (the keys are always text).
pub fn json_into<T: Serialize + ?Sized>(out: &mut String, value: &T) {
    let _ = serde_json::to_writer(Text(out), value);
}

/// The JSON of an id text (`"minion_3"`): with no quotes or backslashes to escape, it is just the text between
/// quotes; any other goes through serde.
fn push_id(out: &mut String, id: &str) {
    if id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        out.push('"');
        out.push_str(id);
        out.push('"');
    } else {
        json_into(out, id);
    }
}

// ---- The board template -----------------------------------------------------------------------

/// A map's board, ready to receive whoever is on each tile.
struct Mold {
    /// `{"map":…,"tiles":{…},"zones":{…},"entity_locations":`: the board up to the positions, with
    /// `null` in every `occupant_id`.
    prefix: String,
    /// Where each tile's `occupant_id` `null` starts, in `Board::py_order` order.
    holes: Vec<u32>,
    zones: usize,
}

const HOLE_KEY: &str = "\"occupant_id\":null";
const LOCATIONS_TAIL: &str = "null}";

impl Mold {
    fn build(game: &Game) -> Option<Mold> {
        let b = &game.board;
        let mut tiles = Map::with_capacity(b.tiles.len());
        for &t in &b.py_order {
            let (key, tile) = view::tile_entry(game, t, None);
            tiles.insert(key, tile);
        }
        let mut board = Map::with_capacity(4);
        board.insert("map".into(), Value::from(b.map_id.as_str()));
        board.insert("tiles".into(), Value::Object(tiles));
        board.insert("zones".into(), Value::Object(view::zones(game)));
        board.insert("entity_locations".into(), Value::Null);
        let mut prefix = serde_json::to_string(&Value::Object(board)).ok()?;
        prefix.truncate(prefix.strip_suffix(LOCATIONS_TAIL)?.len());
        let holes: Vec<u32> = prefix
            .match_indices(HOLE_KEY)
            .map(|(at, _)| u32::try_from(at + HOLE_KEY.len() - 4).ok())
            .collect::<Option<_>>()?;
        (holes.len() == b.py_order.len()).then_some(Mold {
            prefix,
            holes,
            zones: b.zones.len(),
        })
    }

    /// The template is for this board (the same map name with the same size).
    fn fits(&self, game: &Game) -> bool {
        self.holes.len() == game.board.py_order.len() && self.zones == game.board.zones.len()
    }

    /// `board` of state `st`: the template with the holes filled in and each unit's positions.
    fn assemble(&self, game: &Game, st: &State, out: &mut String) {
        let mut at = 0;
        for (k, &t) in game.board.py_order.iter().enumerate() {
            let Some(e) = st.occupant[t as usize] else {
                continue;
            };
            let hole = self.holes[k] as usize;
            out.push_str(&self.prefix[at..hole]);
            push_id(out, &game.entity_py_id(&st.entities[e as usize]));
            at = hole + "null".len();
        }
        out.push_str(&self.prefix[at..]);
        json_into(out, &view::entity_locations(game, st));
        out.push('}');
    }
}

/// The templates of the embedded maps, one per map, shared among the games. The cap is the number of
/// embedded maps (6); a board from elsewhere (the tests) has the template only for its own game.
static MOLDS: Mutex<Vec<(String, Arc<Mold>)>> = Mutex::new(Vec::new());
const MAX_MOLDS: usize = 8;

fn mold_for(game: &Game) -> Option<Arc<Mold>> {
    let id = &game.board.map_id;
    let mut molds = MOLDS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, mold)) = molds.iter().find(|(k, _)| k == id)
        && mold.fits(game)
    {
        return Some(Arc::clone(mold));
    }
    let mold = Arc::new(Mold::build(game)?);
    if molds.len() < MAX_MOLDS && !molds.iter().any(|(k, _)| k == id) {
        molds.push((id.clone(), Arc::clone(&mold)));
    }
    Some(mold)
}

// ---- Each hero's key ---------------------------------------------------------------------------

fn opt(c: Option<CardId>) -> u32 {
    c.map_or(0, |c| u32::from(c) + 1)
}

fn push_items(key: &mut Vec<u32>, items: &[(crate::data::Stat, i8)]) {
    key.push(items.len() as u32);
    for (stat, value) in items {
        key.push(*stat as u32);
        key.push(i32::from(*value) as u32);
    }
}

/// What a card shows and what changes: the state, whether it is face up, the swapped initiative and whether it has
/// an active effect (`view::card_view`).
fn push_card(key: &mut Vec<u32>, game: &Game, st: &State, c: CardId) {
    let Some(inst) = st.cards.get(c as usize) else {
        return;
    };
    let active = game.cards.get(c as usize).is_some() && card_is_active(game, st, c);
    key.push(
        (inst.state as u32)
            | (u32::from(inst.facedown) << 4)
            | (u32::from(active) << 5)
            | (u32::from(inst.initiative_override) << 8),
    );
}

/// Everything `view::hero_view` reads from the state, as numbers: two states with the same key give the
/// same hero view, for the owner and for whoever is not. The hero's cards (the deck, the
/// ultimate, the spells) always enter; those in hand, in the discard, played, in the turn slot or
/// in the second slot enter by id and again by what they show.
fn hero_key(game: &Game, st: &State, h: u8, key: &mut Vec<u32>) {
    let hs = &st.heroes[h as usize];
    let g = &game.heroes[h as usize];
    let pending = st.pending_inputs.iter().find(|(x, _)| *x == h);
    key.clear();
    key.extend([
        u32::from(hs.level),
        u32::from(hs.gold),
        u32::from(hs.wish_cast_count),
        u32::from(st.phase == Phase::Planning),
        u32::from(planning_open_for_second_card(game, st, h)),
        u32::from(pending.is_some()),
        opt(pending.and_then(|p| p.1)),
        opt(hs.current),
        opt(hs.extra),
        opt(hs.pending_second),
    ]);
    match hs.rune_slots {
        Some(runes) => {
            key.push(1);
            key.extend(runes.iter().map(|&r| r as u32));
        }
        None => key.push(0),
    }
    push_items(key, &hs.items);
    match st
        .upgrade_reveal
        .as_ref()
        .and_then(|r| r.0.iter().find(|(x, _)| *x == h))
    {
        Some((_, items)) => {
            key.push(1);
            push_items(key, items);
        }
        None => key.push(0),
    }
    key.push(hs.hand.len() as u32);
    key.extend(hs.hand.iter().map(|&c| u32::from(c)));
    key.push(hs.discard.len() as u32);
    key.extend(hs.discard.iter().map(|&c| u32::from(c)));
    key.push(hs.played.len() as u32);
    key.extend(hs.played.iter().map(|&c| opt(c)));
    for c in g.deck.clone().chain(g.ultimate).chain(g.spells.clone()) {
        push_card(key, game, st, c);
    }
    let shown = hs
        .hand
        .iter()
        .chain(&hs.discard)
        .copied()
        .chain(hs.played.iter().flatten().copied())
        .chain(hs.current)
        .chain(hs.extra)
        .chain(hs.pending_second)
        .chain(pending.and_then(|p| p.1));
    for c in shown {
        push_card(key, game, st, c);
    }
}

// ---- What the game keeps ----------------------------------------------------------------------

/// The built board and what it depends on.
struct BoardSlot {
    occupant: Arc<[Option<EntityId>]>,
    order: Vec<EntityId>,
    text: Arc<str>,
}

/// A hero in both forms, with the key of the state they came from.
#[derive(Default)]
struct HeroSlot {
    key: Vec<u32>,
    own: Option<Arc<str>>,
    other: Option<Arc<str>>,
}

/// A game's kept chunks (see the start of the file). It starts empty and costs nothing
/// until the first send.
#[derive(Default)]
pub struct ViewCache {
    mold: Option<Arc<Mold>>,
    board: Option<BoardSlot>,
    heroes: Vec<HeroSlot>,
    scratch: Vec<u32>,
}

impl ViewCache {
    pub fn new() -> ViewCache {
        ViewCache::default()
    }

    /// Drops everything it keeps (the game was left with nobody, or was rebuilt).
    pub fn clear(&mut self) {
        *self = ViewCache::default();
    }

    /// The board of `st`, built only if `st.occupant` or the board order changed.
    fn board_text(&mut self, game: &Game, st: &State) -> Arc<str> {
        let order = st.board_order();
        if let Some(slot) = &self.board
            && slot.occupant == st.occupant
            && slot.order == order
        {
            return Arc::clone(&slot.text);
        }
        if self.mold.as_ref().is_none_or(|m| !m.fits(game)) {
            self.mold = mold_for(game);
        }
        let mut out = String::new();
        match &self.mold {
            Some(mold) => {
                out.reserve(mold.prefix.len() + 2048);
                mold.assemble(game, st, &mut out);
            }
            None => json_into(&mut out, &view::board(game, st)),
        }
        let text: Arc<str> = Arc::from(out);
        self.board = Some(BoardSlot {
            occupant: Arc::clone(&st.occupant),
            order,
            text: Arc::clone(&text),
        });
        text
    }

    /// Brings each hero's key up to date: what changed loses both kept forms.
    fn refresh_heroes(&mut self, game: &Game, st: &State) {
        self.heroes
            .resize_with(game.heroes.len(), HeroSlot::default);
        for h in 0..game.heroes.len() {
            hero_key(game, st, h as u8, &mut self.scratch);
            let slot = &mut self.heroes[h];
            if slot.key != self.scratch {
                std::mem::swap(&mut slot.key, &mut self.scratch);
                slot.own = None;
                slot.other = None;
            }
        }
    }

    /// Hero `h` as the owner (`own`) or the others see it, built only if it is not already kept.
    fn hero_text(&mut self, game: &Game, st: &State, h: u8, own: bool) -> Arc<str> {
        let slot = &mut self.heroes[h as usize];
        let version = if own { &mut slot.own } else { &mut slot.other };
        if let Some(text) = version {
            return Arc::clone(text);
        }
        let mut out = String::new();
        json_into(&mut out, &view::hero_view(game, st, h, own));
        let text: Arc<str> = Arc::from(out);
        *version = Some(Arc::clone(&text));
        text
    }

    /// The chunks of a send of state `st` to the recipients `wanted`: everything that is the same for
    /// everyone, built once, and the kept board and heroes (rebuilt if they changed).
    /// `time_control` and `clock` live outside the `State` and come from the server.
    pub fn parts(
        &mut self,
        game: &Game,
        st: &State,
        wanted: &[Viewer],
        time_control: &Value,
        clock: &Value,
    ) -> ViewParts {
        self.refresh_heroes(game, st);
        let board = self.board_text(game, st);
        let mut own = Vec::with_capacity(game.heroes.len());
        let mut other = Vec::with_capacity(game.heroes.len());
        for h in 0..game.heroes.len() as u8 {
            let is_me = |v: &Viewer| *v == Viewer::Hero(h);
            own.push(
                wanted
                    .iter()
                    .any(is_me)
                    .then(|| self.hero_text(game, st, h, true)),
            );
            other.push(
                wanted
                    .iter()
                    .any(|v| !is_me(v))
                    .then(|| self.hero_text(game, st, h, false)),
            );
        }
        ViewParts::new(game, st, board, own, other, time_control, clock)
    }
}

// ---- The chunks of a send ---------------------------------------------------------------------

/// An object without the closing key, to keep writing into it: `{"a":1}` becomes `{"a":1`.
fn open_object(map: Map<String, Value>) -> String {
    let mut text = String::new();
    json_into(&mut text, &Value::Object(map));
    text.pop();
    text
}

/// The view of a send: the texts that are the same for everyone, ready, and the kept ones. `write` builds
/// each recipient's.
pub struct ViewParts {
    /// `{"phase":…,"unresolved_hero_ids":[…],"unresolved_cards":` (the value goes per recipient).
    head: String,
    /// `,"active_zone_id":…,"tie_breaker_team":"…","teams":{"RED":`.
    mid: String,
    /// Per team: `{"color":…,"starting_life_counters":…,"heroes":[` and `],"minions":[…]}`, and which
    /// heroes (indices) go between the two.
    teams: [TeamParts; 2],
    /// `},"board":` (the kept board goes after).
    board: Arc<str>,
    /// `,"effects":…,"markers":…,"tokens":` (the tokens go per recipient).
    after_board: String,
    /// `,"board_entities":…,"hero_pieces":…,"card_guess":…,"card_reveal":null,"starting_position":`
    /// (the starting position goes per recipient).
    after_tokens: String,
    /// `,"time_control":…,"clock":…}`.
    tail: String,
    /// Each hero as the owner sees it and as the others see it, only what some recipient asked for.
    own: Vec<Option<Arc<str>>>,
    other: Vec<Option<Arc<str>>>,
    /// What the server put at the end, for `Viewer::All` (which is never a recipient).
    time_control: Value,
    clock: Value,
}

struct TeamParts {
    head: String,
    heroes: Vec<u8>,
    tail: String,
}

impl ViewParts {
    fn new(
        game: &Game,
        st: &State,
        board: Arc<str>,
        own: Vec<Option<Arc<str>>>,
        other: Vec<Option<Arc<str>>>,
        time_control: &Value,
        clock: &Value,
    ) -> ViewParts {
        let mut head = open_object(view::head_fields(game, st));
        head.push_str(",\"unresolved_cards\":");

        let mut mid = open_object(view::mid_fields(game, st));
        mid.replace_range(0..1, ",");
        mid.push_str(",\"teams\":{\"");
        mid.push_str(Team::Red.name());
        mid.push_str("\":");

        let team = |team: Team| {
            let mut head = open_object(view::team_head(game, st, team));
            head.push_str(",\"heroes\":[");
            let mut tail = String::from("],\"minions\":");
            json_into(&mut tail, &view::team_minions(game, st, team));
            tail.push('}');
            TeamParts {
                head,
                heroes: (0..game.heroes.len() as u8)
                    .filter(|&h| game.heroes[h as usize].team == team)
                    .collect(),
                tail,
            }
        };

        let mut after_board = String::from(",\"effects\":");
        json_into(&mut after_board, &view::effects(game, st));
        after_board.push_str(",\"markers\":");
        json_into(&mut after_board, &view::markers(game, st));
        after_board.push_str(",\"tokens\":");

        let mut after_tokens = String::from(",\"board_entities\":");
        json_into(&mut after_tokens, &view::board_entities(game, st));
        after_tokens.push_str(",\"hero_pieces\":");
        json_into(&mut after_tokens, &view::hero_pieces(game, st));
        after_tokens.push_str(",\"card_guess\":");
        json_into(&mut after_tokens, &view::card_guess(game, st));
        after_tokens.push_str(",\"card_reveal\":null,\"starting_position\":");

        let mut tail = String::from(",\"time_control\":");
        json_into(&mut tail, time_control);
        tail.push_str(",\"clock\":");
        json_into(&mut tail, clock);
        tail.push('}');

        ViewParts {
            head,
            mid,
            teams: [team(Team::Red), team(Team::Blue)],
            board,
            after_board,
            after_tokens,
            tail,
            own,
            other,
            time_control: time_control.clone(),
            clock: clock.clone(),
        }
    }

    /// How many bytes a recipient's view has, roughly (to reserve the text).
    pub fn size_hint(&self) -> usize {
        let heroes = self
            .other
            .iter()
            .chain(&self.own)
            .flatten()
            .map(|t| t.len())
            .sum::<usize>()
            / 2;
        self.head.len()
            + self.mid.len()
            + self.after_board.len()
            + self.after_tokens.len()
            + self.tail.len()
            + self.board.len()
            + heroes
            + 4096
    }

    /// Appends the view of recipient `viewer` to `out`: the same text as
    /// `serde_json::to_string(&view::build_live(game, st, viewer, requests))` (with the server's
    /// `time_control` and `clock`). `game` and `st` are those of the send.
    pub fn write(
        &self,
        game: &Game,
        st: &State,
        viewer: Viewer,
        requests: &[SwapRequest],
        out: &mut String,
    ) {
        if viewer == Viewer::All {
            // Never a recipient: through the `Value` path, only with the server's end.
            let mut view = view::build_live(game, st, viewer, requests);
            if let Some(fields) = view.as_object_mut() {
                fields.insert("time_control".into(), self.time_control.clone());
                fields.insert("clock".into(), self.clock.clone());
            }
            json_into(out, &view);
            return;
        }
        out.push_str(&self.head);
        let unresolved = view::unresolved_cards(game, st, viewer);
        json_into(out, &unresolved);
        out.push_str(&self.mid);
        for (i, team) in self.teams.iter().enumerate() {
            if i > 0 {
                out.push_str(",\"");
                out.push_str(Team::Blue.name());
                out.push_str("\":");
            }
            out.push_str(&team.head);
            for (n, &h) in team.heroes.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                self.hero(game, st, viewer, h, out);
            }
            out.push_str(&team.tail);
        }
        out.push_str("},\"board\":");
        out.push_str(&self.board);
        out.push_str(&self.after_board);
        json_into(out, &view::tokens(game, st, viewer));
        out.push_str(&self.after_tokens);
        let position = match viewer {
            Viewer::Hero(h) => starting_positions::position_view(game, st, h, requests),
            _ => None,
        };
        json_into(out, &position);
        out.push_str(&self.tail);
    }

    /// Hero `h` for `viewer`: the kept one, or built on the spot if nobody asked for it (a recipient
    /// that `parts` did not see).
    fn hero(&self, game: &Game, st: &State, viewer: Viewer, h: u8, out: &mut String) {
        let own = viewer == Viewer::Hero(h);
        let kept = if own { &self.own } else { &self.other };
        match kept.get(h as usize).and_then(Option::as_ref) {
            Some(text) => out.push_str(text),
            None => json_into(out, &view::hero_view(game, st, h, own)),
        }
    }
}
