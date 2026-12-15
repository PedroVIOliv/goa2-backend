//! The draw of the hidden cards (`goa2_bot::determinize`): a regression of the Rust's own draw, and
//! the visibility rule.
//!
//! `tools/conferencia/bot/gravar_oculto.py` replayed the B0 games and, at each call of Python's
//! `determinize`, recorded the hero of the perspective, the generator's seed and starting position,
//! the position after, and what the draw left in every other hero (hand, discard, played slots, turn
//! card, second card, the state of each deck card, the confirmation lists). Here the Rust replays the
//! game move by move and, in the state of each decision, repeats each call with the generator at the
//! same position: it has to draw the same and leave the generator at the same position.
//!
//! **Where the expected values come from.** Until B12 they were Python's, and the Rust matched them
//! call by call. B12 (09/12/2026) fixed a defect that was copied from Python on purpose: the draw
//! took off the table cards the perspective sees (see the visibility rule below). The Rust no
//! longer equals Python there, so `oculto-jogos.jsonl.gz` has the draw (`res`) and the generator's
//! position (`after`) **recorded again from the Rust** on 09/12/2026, at the B12 fix (commit
//! `3e9a412`, `5bef1e5` on `main`, on top of `58e6eeb`); 1,008 of its 4,879 calls changed. The inputs (the games, the
//! seeds, which decision, `force`, `prep`, and `hyp`, the path Python took, which only says which
//! situations the calls cover) are still the ones recorded from Python. Nothing in the code
//! draws "like Python": this is a regression of the Rust against its own record. To record again,
//! after a change that is meant to move the draws:
//! `GOA2_RECORD_DIR=<folder> GOA2_RECORD_NOTE=<when, which commit> cargo test --release -p goa2-bot
//! --test hidden -- --ignored record_again`, then copy the file over the fixture. The second file,
//! `oculto-busca.jsonl.gz` (the 5 material search games, every call the search makes), did not
//! change at B12: the fix moved no draw there, and it equalled Python's.
//!
//! **Production's rules (10/12/2026).** The games were recorded again on rules version 11 (the 2 Arien x Brogan
//! games and the rule-of-thumb ones changed: 4,873 calls in `oculto-jogos`, 1,810 in `oculto-busca`), and both
//! files were recorded again from the Rust with the same recipe: in `oculto-jogos` 1,008 of the 4,873 calls
//! differ from Python's (B12), and in `oculto-busca` 5 (the Arien x Brogan search game, decision 51, where Python's draw
//! took Brogan's `brutal_jab` off the table). The search proofs in `search.rs` and `search_bot.rs` stop
//! comparing that game with Python at that decision for this reason.
//!
//! **The visibility rule (B12).** In every call, whatever the perspective sees lying on the table
//! (the played slots and the discard pile, in order) is the same in the drawn world, and so is the
//! view the frontend builds for it. Python's draw did not guarantee that: the hypotheses only look
//! at the revealed tier II and III cards, so it drew a loadout that contradicts a tier I card played
//! face up (Brogan upgraded green, played `brutal_jab`, and the world upgraded blue) and took the
//! card off the table: **833 of the 4,879 calls** (777 lost a card, 56 reordered the discard pile).
//! After the fix the same 4,879 calls (3,634 with a card on the table) change nothing the perspective
//! sees. `a_tier_one_card_played_face_up_stays_on_the_table` and `the_discard_pile_keeps_its_order`
//! are the two situations by hand; both fail with the old draw.
//!
//! Besides the draw, each call checks what the visibility rule promises: the true state does not
//! change, nothing changes outside what the draw redoes, and the hero of the perspective stays as
//! it was.
//!
//! The other calls the recorder makes are rare in a game: `force` (1 or 2) pretends the first attempts
//! to find hypotheses failed, so the draw falls into the fallbacks (items with an effect's spare,
//! only the revealed cards), and `prep` (a two-card hero who has confirmed the first and said
//! "done" while another still plans: the recorder applies `finish_planning` to a copy and the Rust
//! does the same before drawing).

mod support;

use goa2::data::{CardState, HeroDef, Stat};
use goa2::domain::state::{Game, Phase, State};
use goa2::domain::view::{Viewer, build};
use goa2::engine::phases::finish_planning;
use goa2::py::PyRandom;
use goa2_bot::agent::Move;
use goa2_bot::determinize::determinize_after_failed_attempts;
use goa2_bot::tape::Tape;
use goa2_bot::{Limits, Observer, RandomBot, determinize, play};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::io::Write;
use support::{heroes, lines, recorded, start};

/// What Python records of each hero and of the planning (`estado_do_oculto`), read by Rust.
fn dump(game: &Game, st: &State) -> Value {
    let id = |c: u16| Value::from(game.cards[c as usize].id.clone());
    let opt = |c: Option<u16>| c.map_or(Value::Null, id);
    let mut heroes = Map::new();
    for (i, hero) in game.heroes.iter().enumerate() {
        let hs = &st.heroes[i];
        heroes.insert(
            hero.id.clone(),
            json!({
                "hand": hs.hand.iter().map(|&c| id(c)).collect::<Vec<_>>(),
                "discard": hs.discard.iter().map(|&c| id(c)).collect::<Vec<_>>(),
                "played": hs.played.iter().map(|&c| opt(c)).collect::<Vec<_>>(),
                "current": opt(hs.current),
                "extra": opt(hs.extra),
                "cards": hero.deck.clone().map(|c| {
                    let ci = &st.cards[c as usize];
                    json!([ci.state.name(), ci.facedown, ci.played_this_round])
                }).collect::<Vec<_>>(),
            }),
        );
    }
    let name = |h: u8| game.heroes[h as usize].id.clone();
    let second: BTreeMap<String, Value> = (0..game.heroes.len() as u8)
        .filter_map(|h| {
            st.heroes[h as usize]
                .pending_second
                .map(|c| (name(h), id(c)))
        })
        .collect();
    let mut done: Vec<String> = (0..game.heroes.len() as u8)
        .filter(|&h| st.heroes[h as usize].planning_done)
        .map(name)
        .collect();
    done.sort();
    json!({
        "pending": st.pending_inputs.iter().map(|&(h, c)| json!([name(h), opt(c)])).collect::<Vec<_>>(),
        "second": second,
        "done": done,
        "heroes": heroes,
    })
}

/// The bytes (most to least significant) of an integer written in hexadecimal.
fn seed_bytes(hex: &str) -> Vec<u8> {
    let padded = if hex.len() % 2 == 1 {
        format!("0{hex}")
    } else {
        hex.to_string()
    };
    (0..padded.len() / 2)
        .map(|i| u8::from_str_radix(&padded[2 * i..2 * i + 2], 16).expect("hexadecimal"))
        .collect()
}

/// What the test counted.
#[derive(Default, Debug)]
struct Stats {
    calls: usize,
    planning: usize,
    pending_perspective: usize,
    with_two_cards: usize,
    /// Calls in which the perspective sees a card on the table of another hero (a played slot or the
    /// discard pile): the case the visibility rule is about.
    on_table: usize,
    /// How many times Python found the hypotheses by each path (`E` exact items, `A` items with
    /// an effect's spare, `F` only the revealed ones, `N` a non-standard hero), and how many found
    /// none (`empty`) or the hero does not even follow the ordinary upgrade (`no_structure`).
    paths: BTreeMap<char, usize>,
    empty: usize,
    no_structure: usize,
    /// Calls with some hero who has already closed planning or passed.
    with_done: usize,
    with_pass: usize,
    /// Calls with `force` (fallback paths) and with `prep` (a two-card hero who finished).
    forced: usize,
    prepared: usize,
    games: usize,
}

/// Checks the recorded calls of a game, each in the state of the decision where it was made.
struct Check<'a> {
    name: &'a str,
    calls: BTreeMap<u64, Vec<&'a Value>>,
    n: u64,
    stats: Stats,
    /// Recording: instead of comparing, keep what the Rust drew, by (decision, call in the decision):
    /// the draw of every other hero (`res`, `None` outside planning) and the generator's position.
    record: Option<Drawn>,
}

impl Check<'_> {
    fn one(&mut self, game: &Game, truth: &State, call: &Value, key: (u64, usize)) {
        let at = format!(
            "{} decision {} perspective {}",
            self.name, self.n, call["p"]
        );
        // `prep`: the two-card hero said "I'm done" before the call.
        let prepared;
        let st = match call["prep"].as_str() {
            Some(done) => {
                let mut copy = truth.clone();
                let who = game.heroes.iter().position(|h| h.id == done).expect("prep") as u8;
                finish_planning(game, &mut copy, who)
                    .unwrap_or_else(|e| panic!("{at}: finish_planning: {e}"));
                assert_eq!(
                    copy.phase,
                    Phase::Planning,
                    "{at}: the `terminei` (I'm done) closed the planning"
                );
                self.stats.prepared += 1;
                prepared = copy;
                &prepared
            }
            None => truth,
        };
        let hero = call["p"].as_str().expect("hero");
        let perspective = game
            .heroes
            .iter()
            .position(|h| h.id == hero)
            .unwrap_or_else(|| panic!("{at}: unknown hero")) as u8;
        let mut rng =
            PyRandom::from_magnitude_be(&seed_bytes(call["seed"].as_str().expect("seed")));
        let skip = call["skip"].as_u64().expect("skip");
        for _ in 0..skip {
            rng.getrandbits(32);
        }
        assert_eq!(rng.words_drawn(), skip, "{at}: starting position");

        let before = format!("{st:?}");
        let world = match call["force"].as_u64() {
            Some(skipped) => {
                self.stats.forced += 1;
                determinize_after_failed_attempts(game, st, perspective, &mut rng, skipped as usize)
            }
            None => determinize(game, st, perspective, &mut rng),
        }
        .unwrap_or_else(|e| panic!("{at}: the draw failed: {e}"));
        assert_eq!(format!("{st:?}"), before, "{at}: the true state changed");
        let after = rng.words_drawn();
        match self.record.as_mut() {
            Some(record) => {
                record.insert(key, (None, after));
            }
            None => assert_eq!(
                after,
                call["after"].as_u64().expect("after"),
                "{at}: the generator stopped at another position (32-bit words)"
            ),
        }

        if call["phase"] != "PLANNING" {
            // Outside planning it is just a copy.
            assert_eq!(
                format!("{world:?}"),
                before,
                "{at}: the copy is not equal to the state"
            );
        } else {
            let mine = dump(game, &world);
            let mut mine_others = mine.clone();
            mine_others["heroes"]
                .as_object_mut()
                .expect("heroes")
                .remove(hero);
            match self.record.as_mut() {
                Some(record) => {
                    record.entry(key).or_default().0 = Some(mine_others);
                }
                None => {
                    if mine_others != call["res"] {
                        panic!(
                            "{at}: the draw differs from the recorded one\n{}",
                            describe(&mine_others, &call["res"])
                        );
                    }
                }
            }
            // The perspective hero stays as it was.
            let seen = dump(game, st);
            assert_eq!(
                mine["heroes"][hero], seen["heroes"][hero],
                "{at}: the perspective changed"
            );
            // Nothing outside what Python records changed: with the drawn fields returned to what they were,
            // the copy is the true state, byte for byte of the `Debug`.
            let mut rest = world.clone();
            for h in 0..game.heroes.len() {
                let (mine, theirs) = (&mut rest.heroes[h], &st.heroes[h]);
                mine.hand.clone_from(&theirs.hand);
                mine.discard.clone_from(&theirs.discard);
                mine.played.clone_from(&theirs.played);
                (mine.current, mine.extra) = (theirs.current, theirs.extra);
                (mine.pending_second, mine.planning_done) =
                    (theirs.pending_second, theirs.planning_done);
                for c in game.heroes[h].deck.clone() {
                    rest.cards[c as usize] = st.cards[c as usize];
                }
            }
            rest.pending_inputs.clone_from(&st.pending_inputs);
            assert_eq!(
                format!("{rest:?}"),
                before,
                "{at}: the draw touched what it should not"
            );
            // The visibility rule (B12): whatever the perspective sees lying on the table (the played
            // slots and the discard pile, in order) is the same in the drawn world, and so is the
            // view the frontend builds for the perspective. Python's draw did not guarantee it: the
            // hypothesis only looked at the revealed tier II and III cards, so it could draw a
            // loadout that contradicts a tier I card played face up, and `_apply_loadout_hypothesis`
            // took the card off the table (833 of the 4,879 calls recorded from Python did).
            let table = |s: &State| -> Vec<_> {
                s.heroes
                    .iter()
                    .map(|h| (h.played.clone(), h.discard.clone()))
                    .collect()
            };
            let viewer = Viewer::Hero(perspective);
            let (true_view, drawn_view) = (build(game, st, viewer), build(game, &world, viewer));
            assert!(
                table(st) == table(&world),
                "{at}: the draw took a card the perspective sees off the table or moved it\n{:?}\n{:?}",
                table(st),
                table(&world)
            );
            assert!(
                true_view == drawn_view,
                "{at}: the perspective's view changed with the draw\n{}",
                describe(&drawn_view, &true_view)
            );
            let others = |h: &usize| *h != perspective as usize;
            if (0..game.heroes.len()).filter(others).any(|h| {
                let hs = &st.heroes[h];
                hs.played.iter().any(Option::is_some) || !hs.discard.is_empty()
            }) {
                self.stats.on_table += 1;
            }
            self.stats.planning += 1;
            if call["was_pending"] == true {
                self.stats.pending_perspective += 1;
            }
            if call["res"]["second"]
                .as_object()
                .is_some_and(|m| !m.is_empty())
            {
                self.stats.with_two_cards += 1;
            }
            if call["res"]["done"]
                .as_array()
                .is_some_and(|l| !l.is_empty())
            {
                self.stats.with_done += 1;
            }
            if call["res"]["pending"]
                .as_array()
                .is_some_and(|l| l.iter().any(|e| e[1].is_null()))
            {
                self.stats.with_pass += 1;
            }
            for step in call["hyp"].as_array().into_iter().flatten() {
                let kind = step[1]
                    .as_str()
                    .and_then(|k| k.chars().next())
                    .expect("path");
                *self.stats.paths.entry(kind).or_default() += 1;
                match step[2].as_u64() {
                    None => self.stats.no_structure += 1,
                    Some(0) => self.stats.empty += 1,
                    Some(_) => {}
                }
            }
        }
        self.stats.calls += 1;
    }
}

/// The first difference between two JSONs, with the path.
fn describe(mine: &Value, theirs: &Value) -> String {
    fn walk(path: &str, a: &Value, b: &Value) -> Option<String> {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => {
                for (k, v) in x {
                    match y.get(k) {
                        Some(w) => {
                            if let Some(d) = walk(&format!("{path}/{k}"), v, w) {
                                return Some(d);
                            }
                        }
                        None => return Some(format!("{path}/{k}: only in Rust")),
                    }
                }
                y.keys()
                    .find(|k| !x.contains_key(*k))
                    .map(|k| format!("{path}/{k}: only in Python"))
            }
            (Value::Array(x), Value::Array(y)) if x.len() == y.len() => x
                .iter()
                .zip(y)
                .enumerate()
                .find_map(|(i, (v, w))| walk(&format!("{path}[{i}]"), v, w)),
            _ if a == b => None,
            _ => Some(format!("{path}: Rust {a}, Python {b}")),
        }
    }
    walk("", mine, theirs).unwrap_or_else(|| "(equal)".into())
}

impl Observer for Check<'_> {
    fn decision(&mut self, game: &Game, st: &State, _mv: &Move) {
        if let Some(calls) = self.calls.remove(&self.n) {
            for (i, call) in calls.into_iter().enumerate() {
                self.one(game, st, call, (self.n, i));
            }
        }
        self.n += 1;
    }
}

/// Redoes game `source` (from B0) and checks its recorded calls.
/// What recording keeps of a game: by (decision, call in the decision), the draw and the generator's
/// position.
type Drawn = BTreeMap<(u64, usize), (Option<Value>, u64)>;

fn replay(
    heroes: &[HeroDef],
    source: &Value,
    kind: &str,
    calls: &Value,
    stats: &mut Stats,
    record: bool,
) -> Option<Drawn> {
    let name = source["name"].as_str().expect("name");
    let (game, mut st, seed) = start(heroes, source);
    let mut by_decision: BTreeMap<u64, Vec<&Value>> = BTreeMap::new();
    for call in calls["calls"].as_array().expect("calls") {
        by_decision
            .entry(call["n"].as_u64().expect("n"))
            .or_default()
            .push(call);
    }
    let total: usize = by_decision.values().map(Vec::len).sum();
    let mut check = Check {
        name,
        calls: by_decision,
        n: 0,
        stats: Stats::default(),
        record: record.then(BTreeMap::new),
    };
    let limits = Limits {
        max_rounds: source["max_rounds"].as_u64().map(|r| r as u16),
        ..Limits::default()
    };
    if kind == "aleatorio.jsonl.gz" {
        let mut bot = RandomBot::for_game(&game, seed);
        play(&game, &mut st, &mut bot, limits, &mut check)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    } else {
        let mut tape = Tape::new(
            source["decisions"]
                .as_array()
                .expect("decisions")
                .iter()
                .map(recorded)
                .collect(),
        );
        play(&game, &mut st, &mut tape, limits, &mut check)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(tape.mismatches.is_empty(), "{name}: {:?}", tape.mismatches);
    }
    assert!(
        check.calls.is_empty(),
        "{name}: calls for decisions the game did not have"
    );
    assert_eq!(check.stats.calls, total, "{name}");
    stats.calls += check.stats.calls;
    stats.planning += check.stats.planning;
    stats.pending_perspective += check.stats.pending_perspective;
    stats.with_two_cards += check.stats.with_two_cards;
    stats.on_table += check.stats.on_table;
    stats.empty += check.stats.empty;
    stats.no_structure += check.stats.no_structure;
    stats.with_done += check.stats.with_done;
    stats.with_pass += check.stats.with_pass;
    stats.forced += check.stats.forced;
    stats.prepared += check.stats.prepared;
    for (kind, n) in &check.stats.paths {
        *stats.paths.entry(*kind).or_default() += n;
    }
    stats.games += 1;
    check.record
}

/// Checks a file of calls: each game of it against the fixture it came from. With `out`, it records
/// instead: the lines of a new file, the same calls with the draw and the generator's position of
/// the Rust (`GOA2_RECORD_NOTE` goes in the header).
fn check_file(file: &str, mut out: Option<&mut Vec<Value>>) -> Stats {
    let heroes = heroes();
    let recorded_calls = lines(file);
    assert_eq!(recorded_calls[0]["type"], "header", "{file}");
    let mut sources: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut stats = Stats::default();
    if let Some(out) = out.as_deref_mut() {
        let mut header = recorded_calls[0].clone();
        header["recorded"] = std::env::var("GOA2_RECORD_NOTE").unwrap_or_default().into();
        out.push(header);
    }
    for rec in &recorded_calls[1..] {
        let source = rec["source"].as_str().expect("source").to_string();
        let games = sources
            .entry(source.clone())
            .or_insert_with(|| lines(&source));
        let game = games
            .iter()
            .find(|g| g["name"] == rec["name"])
            .unwrap_or_else(|| panic!("{file}: {} is not in {source}", rec["name"]));
        let drawn = replay(&heroes, game, &source, rec, &mut stats, out.is_some());
        if let (Some(out), Some(drawn)) = (out.as_deref_mut(), drawn) {
            let mut copy = rec.clone();
            let mut next: BTreeMap<u64, usize> = BTreeMap::new();
            for call in copy["calls"].as_array_mut().expect("calls") {
                let n = call["n"].as_u64().expect("n");
                let i = next.entry(n).or_default();
                let (res, after) = drawn[&(n, *i)].clone();
                *i += 1;
                call["after"] = after.into();
                if let Some(res) = res {
                    call["res"] = res;
                }
            }
            out.push(copy);
        }
    }
    stats
}

#[test]
fn the_draws_match_the_recorded_ones_in_the_games() {
    let stats = check_file("oculto-jogos.jsonl.gz", None);
    eprintln!("games: {stats:?}");
    assert_eq!(stats.games, 25);
    assert_eq!(stats.planning, 4873, "the recorded calls");
    assert!(
        stats.pending_perspective > 100,
        "perspective already confirmed"
    );
    assert!(
        stats.with_two_cards > 0,
        "no call with the second card (Emmitt)"
    );
    assert!(stats.with_pass > 0, "no call with a hero who passed");
    assert!(stats.prepared > 0, "no call with the `terminei`");
    for path in ['E', 'A', 'F', 'N'] {
        assert!(
            stats.paths.get(&path).is_some_and(|&n| n > 100),
            "the hypotheses path {path} barely shows up"
        );
    }
    assert!(stats.forced > 1000, "the forced fallback paths");
    assert!(
        stats.on_table > 2000,
        "few calls with a card on the table to protect: {}",
        stats.on_table
    );
}

#[test]
fn the_draws_equal_the_python_ones_in_the_search() {
    let stats = check_file("oculto-busca.jsonl.gz", None);
    eprintln!("search: {stats:?}");
    assert_eq!(stats.games, 5);
    assert_eq!(stats.calls, 1810, "the recorded calls");
    assert_eq!(stats.planning, 690);
}

/// Python's two errors (`ValueError` and nothing to draw outside planning) without spending a word.
#[test]
fn an_unknown_perspective_fails_in_planning_and_outside_it_is_only_a_copy() {
    let (game, mut st, _) = start(
        &heroes(),
        &json!({
            "name": "borda", "world_seed": 970001, "map": "forgotten_island", "game_type": "LONG",
            "red": ["Arien"], "blue": ["Brogan"],
        }),
    );
    assert_eq!(st.phase, Phase::Planning);
    let mut rng = PyRandom::from_int(5);
    assert_eq!(
        determinize(&game, &st, 9, &mut rng).err(),
        Some(goa2_bot::determinize::Error::UnknownHero(9))
    );
    // Outside planning the perspective is not even looked at: it is the copy, without a draw.
    st.phase = Phase::Resolution;
    let world = determinize(&game, &st, 9, &mut rng).expect("copy");
    assert_eq!(format!("{world:?}"), format!("{st:?}"));
    assert_eq!(rng.words_drawn(), 0);
}

/// The situation of the defect (B12): Brogan, level 2, upgraded green (`war_drummer` in the hand,
/// `bolster` an item, `brogan_shield` retired) and has played `brutal_jab`, a tier I blue card, face
/// up in the first slot. The two loadouts the public allows are the green upgrade (the true one) and
/// the blue one (`mighty_punch`, with `shield_bash` as the item): the blue one contradicts the table.
struct Brogan {
    game: Game,
    st: State,
    arien: u8,
    brogan: u8,
    jab: u16,
    war_drummer: u16,
    mighty_punch: u16,
}

fn brogan_with_a_card_on_the_table() -> Brogan {
    let (game, mut st, _) = start(
        &heroes(),
        &json!({
            "name": "brogan", "world_seed": 970002, "map": "forgotten_island", "game_type": "LONG",
            "red": ["Arien"], "blue": ["Brogan"],
        }),
    );
    let at = |name: &str| {
        game.heroes
            .iter()
            .position(|h| h.name == name)
            .expect("hero") as u8
    };
    let (arien, brogan) = (at("Arien"), at("Brogan"));
    let card = |id: &str| {
        game.heroes[brogan as usize]
            .deck
            .clone()
            .find(|&c| game.cards[c as usize].id == id)
            .unwrap_or_else(|| panic!("card {id}"))
    };
    let (jab, shield) = (card("brutal_jab"), card("brogan_shield"));
    let (war_drummer, bolster, mighty_punch) =
        (card("war_drummer"), card("bolster"), card("mighty_punch"));
    let hs = &mut st.heroes[brogan as usize];
    hs.level = 2;
    hs.items = vec![(Stat::Attack, 1)];
    hs.hand.retain(|&c| c != jab && c != shield);
    hs.hand.push(war_drummer);
    hs.played = vec![Some(jab)];
    st.cards[shield as usize].set_state(CardState::Retired);
    st.cards[war_drummer as usize].set_state(CardState::Hand);
    st.cards[bolster as usize].set_state(CardState::Item);
    st.cards[jab as usize].set_state(CardState::Resolved);
    st.cards[jab as usize].played_this_round = true;
    st.turn = 2;
    Brogan {
        game,
        st,
        arien,
        brogan,
        jab,
        war_drummer,
        mighty_punch,
    }
}

/// Fails with the defect (about half of the draws took `brutal_jab` off the table and put
/// `mighty_punch` in the hand) and passes with the fix.
#[test]
fn a_tier_one_card_played_face_up_stays_on_the_table() {
    let b = brogan_with_a_card_on_the_table();
    let mut rng = PyRandom::from_int(11);
    for call in 0..1000 {
        let world = determinize(&b.game, &b.st, b.arien, &mut rng).expect("draw");
        let hs = &world.heroes[b.brogan as usize];
        assert_eq!(
            hs.played,
            vec![Some(b.jab)],
            "call {call}: the table changed"
        );
        assert_eq!(world.cards[b.jab as usize].state, CardState::Resolved);
        assert!(
            hs.hand.contains(&b.war_drummer) && !hs.hand.contains(&b.mighty_punch),
            "call {call}: the green upgrade is the only loadout that keeps brutal_jab"
        );
    }
}

/// The other side of the same situation: with nothing on the table the public still allows both
/// loadouts, and the draw takes both (the filter does not prune what the table does not contradict).
#[test]
fn with_nothing_on_the_table_both_loadouts_are_drawn() {
    let mut b = brogan_with_a_card_on_the_table();
    let hs = &mut b.st.heroes[b.brogan as usize];
    hs.played.clear();
    hs.hand.push(b.jab);
    b.st.cards[b.jab as usize].set_state(CardState::Hand);
    b.st.cards[b.jab as usize].played_this_round = false;
    let mut rng = PyRandom::from_int(11);
    let (mut green, mut blue) = (0, 0);
    for _ in 0..1000 {
        let world = determinize(&b.game, &b.st, b.arien, &mut rng).expect("draw");
        let hand = &world.heroes[b.brogan as usize].hand;
        green += usize::from(hand.contains(&b.war_drummer));
        blue += usize::from(hand.contains(&b.mighty_punch));
    }
    assert_eq!(green + blue, 1000, "one upgrade per draw");
    assert!(green > 350 && blue > 350, "green {green}, blue {blue}");
}

/// The discard pile is public and in order: the draw leaves it as it is.
#[test]
fn the_discard_pile_keeps_its_order() {
    let mut b = brogan_with_a_card_on_the_table();
    let other = b.game.heroes[b.brogan as usize]
        .deck
        .clone()
        .find(|&c| b.game.cards[c as usize].id == "mad_dash")
        .expect("mad_dash");
    // Two tier I cards in the pile, in the opposite order of the deck (`brutal_jab` comes first there).
    let hs = &mut b.st.heroes[b.brogan as usize];
    hs.hand.retain(|&c| c != other);
    hs.discard = vec![other, b.jab];
    hs.played.clear();
    for c in [b.jab, other] {
        b.st.cards[c as usize].set_state(CardState::Discard);
        b.st.cards[c as usize].played_this_round = true;
    }
    let mut rng = PyRandom::from_int(3);
    for _ in 0..200 {
        let world = determinize(&b.game, &b.st, b.arien, &mut rng).expect("draw");
        assert_eq!(world.heroes[b.brogan as usize].discard, vec![other, b.jab]);
    }
}

/// Records the expected values again from the Rust (see the module doc). Needs
/// `GOA2_RECORD_DIR=<folder>` and `GOA2_RECORD_NOTE=<the line for the header: when, which commit>`;
/// writes both files there, and says how many calls differ from the ones in the fixtures.
#[test]
#[ignore = "recorder: writes the fixtures, does not check"]
fn record_again() {
    let dir = std::path::PathBuf::from(std::env::var("GOA2_RECORD_DIR").expect("GOA2_RECORD_DIR"));
    for file in ["oculto-jogos.jsonl.gz", "oculto-busca.jsonl.gz"] {
        let mut out = Vec::new();
        let stats = check_file(file, Some(&mut out));
        let old = lines(file);
        let (mut changed, mut total) = (0, 0);
        for (new, old) in out[1..].iter().zip(&old[1..]) {
            for (new, old) in new["calls"]
                .as_array()
                .expect("calls")
                .iter()
                .zip(old["calls"].as_array().expect("calls"))
            {
                total += 1;
                changed += usize::from(new["res"] != old["res"] || new["after"] != old["after"]);
            }
        }
        eprintln!("{file}: {changed} of {total} calls differ from the fixture; {stats:?}");
        let mut gz = flate2::write::GzEncoder::new(
            std::fs::File::create(dir.join(file)).expect("file"),
            flate2::Compression::default(),
        );
        for line in &out {
            writeln!(gz, "{}", serde_json::to_string(line).expect("json")).expect("write");
        }
        gz.finish().expect("gz");
    }
}

// ---- The benchmark ----------------------------------------------------------------------------------

/// A `/proc/self/status` field in kB (`VmHWM`, `VmRSS`); 0 outside Linux.
fn vm_kb(field: &str) -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines().find_map(|l| {
                l.strip_prefix(field)?
                    .trim_start_matches(':')
                    .trim()
                    .strip_suffix(" kB")?
                    .trim()
                    .parse()
                    .ok()
            })
        })
        .unwrap_or(0)
}

/// The table of a benchmark game: the table's name (`1v1`), the game and the planning states.
type Table = (String, Game, Vec<(State, u8)>);

/// Stores the state of each planning decision, with the hero who decides.
struct Collect(Vec<(State, u8)>);

impl Observer for Collect {
    fn decision(&mut self, _game: &Game, st: &State, mv: &Move) {
        if let Move::Plan { hero, .. } = mv {
            self.0.push((st.clone(), *hero));
        }
    }
}

/// `determinize` calls per second on the planning states of the 16 rule-of-thumb
/// games (what Python measures in `tools/conferencia/bot/regua_oculto.py`), with the generator living the
/// whole pass. It only times the draw; each decision's state is stored beforehand, outside the
/// timing. Run on a single core:
/// `taskset -c 5 nice -n 19 cargo test --release -p goa2-bot --test hidden hidden_ruler -- --ignored --nocapture`.
#[test]
#[ignore = "benchmark: measures, does not check"]
fn hidden_ruler() {
    let heroes = heroes();
    let source = lines("regra-de-bolso.jsonl.gz");
    let mut tables: Vec<Table> = Vec::new();
    for rec in &source[1..] {
        let (game, mut st, _) = start(&heroes, rec);
        let mut tape = Tape::new(
            rec["decisions"]
                .as_array()
                .expect("decisions")
                .iter()
                .map(recorded)
                .collect(),
        );
        let mut collect = Collect(Vec::new());
        let limits = Limits {
            max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
            ..Limits::default()
        };
        play(&game, &mut st, &mut tape, limits, &mut collect).expect("plays");
        let size = |side: &str| rec[side].as_array().expect("team").len();
        tables.push((format!("{}v{}", size("red"), size("blue")), game, collect.0));
    }
    let calls: usize = tables.iter().map(|t| t.2.len()).sum();
    let rss_before = vm_kb("VmRSS");
    let mut rng = PyRandom::from_int(1);
    let mut best: (f64, Vec<(String, usize, f64)>) = (f64::MAX, Vec::new());
    let mut speeds = Vec::new();
    for pass in 0..7 {
        let mut by_table: BTreeMap<&str, (usize, f64)> = BTreeMap::new();
        let start_pass = std::time::Instant::now();
        for (table, game, states) in &tables {
            let t0 = std::time::Instant::now();
            for (st, p) in states {
                std::hint::black_box(determinize(game, st, *p, &mut rng).expect("draw"));
            }
            let e = by_table.entry(table.as_str()).or_default();
            e.0 += states.len();
            e.1 += t0.elapsed().as_secs_f64();
        }
        let secs = start_pass.elapsed().as_secs_f64();
        speeds.push(calls as f64 / secs);
        eprintln!(
            "pass {pass}: {:.0} calls/s ({:.1} µs per call)",
            calls as f64 / secs,
            1e6 * secs / calls as f64
        );
        if secs < best.0 {
            best = (
                secs,
                by_table
                    .iter()
                    .map(|(t, (n, s))| (t.to_string(), *n, 1e6 * s / *n as f64))
                    .collect(),
            );
        }
        if pass == 0 {
            eprintln!(
                "VmRSS after the first pass: {} kB (before {rss_before} kB)",
                vm_kb("VmRSS")
            );
        }
    }
    speeds.sort_by(f64::total_cmp);
    eprintln!(
        "{calls} calls per pass; median {:.0}/s, worst {:.0}/s, best {:.0}/s",
        speeds[speeds.len() / 2],
        speeds[0],
        speeds[speeds.len() - 1]
    );
    for (table, n, us) in &best.1 {
        eprintln!("  {table}: {n} calls, {us:.1} µs per call (best pass)");
    }
    eprintln!(
        "VmRSS no fim {} kB, VmHWM {} kB",
        vm_kb("VmRSS"),
        vm_kb("VmHWM")
    );
}
