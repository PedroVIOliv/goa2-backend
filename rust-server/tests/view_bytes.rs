//! The view in chunks of bytes (`view_bytes`, F3) gives the **same bytes** as
//! `serde_json::to_string(&view::build_live(..))` for every recipient, at each decision of
//! random games.
//!
//! Games to the end in 1 versus 1, 2 versus 2 and 3 versus 3, with the tables F3 asks for (Razzle,
//! NebKher, Gydion and Emmitt, on 1-lane and 2-lane maps), plus a round through the ready heroes and
//! through the 6 maps, and a cut-short 5 versus 5. At each decision, for each hero and for the spectator
//! (and the `reveal_all`):
//!
//! - the cache that sees **all** the decisions;
//! - a cache that only sees **one in three** (an old chunk the key does not catch shows up in the
//!   decisions it skipped);
//! - a cache that receives only one recipient and writes for the others (the hero nobody
//!   asked for is built on the spot).
//!
//! `VIEW_GAMES=60` changes the number of games of the round through the heroes (the default is 12) and
//! `HEROES=Arien,Brogan` limits the heroes of that round.

use goa2::data::HeroDef;
use goa2::domain::board::{BUILTIN_MAPS, Board};
use goa2::domain::state::{Game, GameType, Phase, State, create_game};
use goa2::domain::view::{self, Viewer};
use goa2::domain::view_bytes::{ViewCache, json_into};
use goa2::domain::wire::Events;
use goa2::engine::phases::{
    commit_card, finish_planning, pass_turn, planning_open_for_second_card,
};
use goa2::engine::{Choice, Sel, process_stack, submit_input};
use serde_json::{Value, json};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;

/// xorshift64*: enough to pick options; no dependency.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
}

/// A random decision (the same as `tests/leak.rs`).
fn decide(game: &Game, st: &mut State, rng: &mut Rng) {
    if st.phase == Phase::Planning {
        let hero = (0..st.heroes.len() as u8)
            .find(|h| {
                !st.pending_inputs.iter().any(|(p, _)| p == h)
                    || planning_open_for_second_card(game, st, *h)
            })
            .expect("planning with no hero left to play");
        let hand = st.heroes[hero as usize].hand.clone();
        let second = st.pending_inputs.iter().any(|(p, _)| *p == hero);
        if second && rng.below(3) == 0 {
            finish_planning(game, st, hero).unwrap();
        } else if hand.is_empty() {
            pass_turn(game, st, hero).unwrap();
        } else {
            commit_card(game, st, hero, hand[rng.below(hand.len())]).unwrap();
        }
        if st.phase == Phase::Planning {
            return;
        }
    } else {
        let req = st.request.as_ref().expect("no request");
        let n = req.options.len() + req.can_skip as usize;
        assert!(n > 0, "request with no option: {req:?}");
        let answer = match req.options.get(rng.below(n)) {
            Some(option) => *option,
            None => Sel::Choice(Choice::Skip),
        };
        submit_input(st, answer).unwrap();
    }
    process_stack(game, st);
}

/// What the earlier path would send: the view built as a `Value`, with the server's end.
fn reference(
    game: &Game,
    st: &State,
    viewer: Viewer,
    time_control: &Value,
    clock: &Value,
) -> String {
    let mut view = view::build_live(game, st, viewer, &[]);
    let fields = view.as_object_mut().expect("the view is an object");
    fields.insert("time_control".into(), time_control.clone());
    fields.insert("clock".into(), clock.clone());
    serde_json::to_string(&view).expect("serialize")
}

fn first_difference(got: &str, want: &str) -> String {
    let at = got
        .bytes()
        .zip(want.bytes())
        .position(|(a, b)| a != b)
        .unwrap_or(got.len().min(want.len()));
    let around = |s: &str| {
        let from = at.saturating_sub(60);
        let to = (at + 60).min(s.len());
        s.get(from..to).unwrap_or("?").to_string()
    };
    format!(
        "{} bytes versus {}, the first difference at {at}:\n  chunks: …{}…\n  before: …{}…",
        got.len(),
        want.len(),
        around(got),
        around(want)
    )
}

/// A game's recipients: each hero and the spectator.
fn viewers(game: &Game) -> Vec<Viewer> {
    (0..game.heroes.len() as u8)
        .map(Viewer::Hero)
        .chain([Viewer::Spectator])
        .collect()
}

/// Checks one decision. `all` and `sparse` are the caches; `sparse` only updates every three.
struct Checker {
    all: ViewCache,
    sparse: ViewCache,
    one: ViewCache,
    compared: usize,
}

impl Checker {
    fn new() -> Checker {
        Checker {
            all: ViewCache::new(),
            sparse: ViewCache::new(),
            one: ViewCache::new(),
            compared: 0,
        }
    }

    fn check(&mut self, game: &Game, st: &State, n: usize, rng: &mut Rng) -> Result<(), String> {
        let wanted = viewers(game);
        let (tc, clock) = (
            json!({"base": n, "text": "ação"}),
            json!({"now": n as u64 * 7}),
        );
        // `reveal_all` is never a recipient and its path is the `Value` one: once in a while.
        let mut all_viewers = wanted.clone();
        if n.is_multiple_of(4) {
            all_viewers.push(Viewer::All);
        }
        let sparse_now = n.is_multiple_of(3);
        let parts = self.all.parts(game, st, &wanted, &tc, &clock);
        let sparse = sparse_now.then(|| self.sparse.parts(game, st, &wanted, &tc, &clock));
        // Only one recipient asked for; the others come from what the cache did not prepare.
        let only = wanted[rng.below(wanted.len())];
        let one = self.one.parts(game, st, &[only], &tc, &clock);
        for viewer in all_viewers {
            let want = reference(game, st, viewer, &tc, &clock);
            for (name, parts) in [
                ("all", Some(&parts)),
                ("sparse", sparse.as_ref()),
                ("um", Some(&one)),
            ] {
                let Some(parts) = parts else { continue };
                let mut got = String::with_capacity(parts.size_hint());
                parts.write(game, st, viewer, &[], &mut got);
                self.compared += 1;
                if got != want {
                    return Err(format!(
                        "decision {n}, {viewer:?}, cache {name}: {}",
                        first_difference(&got, &want)
                    ));
                }
            }
        }
        Ok(())
    }
}

/// Plays a random game checking every decision; returns (decisions, comparisons).
fn play(
    heroes: &[HeroDef],
    map: &str,
    red: &[&str],
    blue: &[&str],
    seed: u64,
    max_decisions: usize,
) -> Result<(usize, usize), String> {
    let board = Board::builtin(map).map_err(|e| format!("map: {e}"))?;
    let (game, mut st) = create_game(board, heroes, red, blue, GameType::Quick, u128::from(seed))
        .map_err(|e| format!("creation: {e}"))?;
    st.events = Events::on();
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut checker = Checker::new();
    let mut decisions = 0;
    let mut failure = None;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // The initial state too.
        if let Err(why) = checker.check(&game, &st, 0, &mut rng) {
            failure = Some(why);
            return;
        }
        while st.phase != Phase::GameOver && decisions < max_decisions {
            decide(&game, &mut st, &mut rng);
            decisions += 1;
            if let Err(why) = checker.check(&game, &st, decisions, &mut rng) {
                failure = Some(why);
                break;
            }
        }
    }));
    if let Some(why) = failure {
        return Err(why);
    }
    outcome
        .map(|()| (decisions, checker.compared))
        .map_err(|_| format!("panic at decision {decisions}"))
}

struct Table {
    map: &'static str,
    red: Vec<String>,
    blue: Vec<String>,
    max: usize,
}

fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|n| (*n).to_string()).collect()
}

fn run(tables: Vec<Table>, heroes: &[HeroDef], first_seed: u64) -> (usize, usize) {
    std::panic::set_hook(Box::new(|_| {}));
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let next = Mutex::new(0usize);
    let done = Mutex::new((0usize, 0usize, Vec::<String>::new()));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = {
                        let mut n = next.lock().unwrap();
                        *n += 1;
                        *n - 1
                    };
                    let Some(t) = tables.get(i) else { break };
                    let seed = first_seed + i as u64;
                    let (red, blue): (Vec<&str>, Vec<&str>) = (
                        t.red.iter().map(String::as_str).collect(),
                        t.blue.iter().map(String::as_str).collect(),
                    );
                    let result = play(heroes, t.map, &red, &blue, seed, t.max);
                    let mut done = done.lock().unwrap();
                    match result {
                        Ok((decisions, compared)) => {
                            done.0 += decisions;
                            done.1 += compared;
                        }
                        Err(why) => done.2.push(format!(
                            "{} {:?} versus {:?}, seed {seed}: {why}",
                            t.map, t.red, t.blue
                        )),
                    }
                }
            });
        }
    });
    let _ = std::panic::take_hook();
    let (decisions, compared, failures) = done.into_inner().unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    (decisions, compared)
}

/// The F3 tables: the heroes that touch the most parts of the view (multi-piece Razzle, NebKher and
/// her spells, Gydion and the Wish, two-card Emmitt), with 1-lane and 2-lane maps.
fn named_tables() -> Vec<Table> {
    let t = |map, red: &[&str], blue: &[&str], max| Table {
        map,
        red: names(red),
        blue: names(blue),
        max,
    };
    vec![
        t("forgotten_island", &["Razzle"], &["Arien"], usize::MAX),
        t("narrow_passages", &["Emmitt"], &["Gydion"], usize::MAX),
        t("across_the_river", &["NebKher"], &["Razzle"], usize::MAX),
        t("magma_and_ice", &["Gydion"], &["Emmitt"], usize::MAX),
        t(
            "forgotten_island",
            &["NebKher", "Arien"],
            &["Brogan", "Gydion"],
            900,
        ),
        t(
            "across_the_river",
            &["Razzle", "Emmitt"],
            &["NebKher", "Brogan"],
            900,
        ),
        t(
            "magma_and_ice",
            &["Gydion", "Arien"],
            &["Emmitt", "NebKher"],
            900,
        ),
        t(
            "vexing_cliffs",
            &["Razzle", "NebKher"],
            &["Gydion", "Emmitt"],
            900,
        ),
        t(
            "across_the_river",
            &["Razzle", "Emmitt", "Gydion"],
            &["NebKher", "Arien", "Brogan"],
            700,
        ),
        t(
            "magma_and_ice",
            &["Emmitt", "Gydion", "NebKher", "Arien", "Brogan"],
            &["Razzle", "Rowenna", "Misa", "Bain", "Cutter"],
            200,
        ),
    ]
}

#[test]
fn the_pieces_give_the_same_bytes_as_the_value_view_in_every_decision() {
    let heroes = goa2::data::heroes().unwrap();
    let (decisions, compared) = run(named_tables(), &heroes, 100);
    println!("F3 tables: {decisions} decisions, {compared} equal views");
}

#[test]
fn the_pieces_hold_for_every_ready_hero_on_every_map() {
    let all = goa2::data::heroes().unwrap();
    let pool: Vec<&str> = match std::env::var("HEROES") {
        Ok(names) => names.split(',').map(|n| &*Box::leak(n.into())).collect(),
        Err(_) => all
            .iter()
            .filter(|h| goa2::effects::hero_is_ready(h).unwrap())
            .map(|h| h.name.as_str())
            .collect(),
    };
    assert!(pool.len() >= 4, "too many missing heroes: {pool:?}");
    let games: usize = std::env::var("VIEW_GAMES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(12);
    let tables: Vec<Table> = (0..games)
        .map(|i| {
            let pick = |k: usize| pool[(i * 3 + k * 7 + i / pool.len()) % pool.len()];
            let (a, b, c, d) = (pick(0), pick(1), pick(2), pick(3));
            let distinct = |xs: &[&str]| {
                xs.iter()
                    .all(|x| xs.iter().filter(|y| *y == x).count() == 1)
            };
            let map = BUILTIN_MAPS[i % BUILTIN_MAPS.len()].0;
            if i % 2 == 1 && distinct(&[a, b, c, d]) {
                Table {
                    map,
                    red: names(&[a, c]),
                    blue: names(&[b, d]),
                    max: usize::MAX,
                }
            } else if distinct(&[a, b]) {
                Table {
                    map,
                    red: names(&[a]),
                    blue: names(&[b]),
                    max: usize::MAX,
                }
            } else {
                Table {
                    map,
                    red: names(&[a]),
                    blue: names(&[pool[(i + 1) % pool.len()]]),
                    max: usize::MAX,
                }
            }
        })
        .collect();
    let (decisions, compared) = run(tables, &all, 1_000);
    println!("{games} games: {decisions} decisions, {compared} equal views");
}

/// A spectator view through the cache, from a new cache.
fn spectator_text(game: &Game, st: &State) -> String {
    let mut cache = ViewCache::new();
    let (tc, clock) = (Value::Null, Value::Null);
    let mut got = String::new();
    cache
        .parts(game, st, &[Viewer::Spectator], &tc, &clock)
        .write(game, st, Viewer::Spectator, &[], &mut got);
    got
}

#[test]
fn every_builtin_map_has_its_own_mold_and_a_board_with_a_known_name_but_another_shape_does_not_borrow_one()
 {
    let heroes = goa2::data::heroes().unwrap();
    let make = |board: Board| {
        create_game(board, &heroes, &["Arien"], &["Brogan"], GameType::Quick, 1).unwrap()
    };
    let (tc, clock) = (Value::Null, Value::Null);
    for (map, _) in BUILTIN_MAPS {
        let (game, st) = make(Board::builtin(map).unwrap());
        assert_eq!(
            spectator_text(&game, &st),
            reference(&game, &st, Viewer::Spectator, &tc, &clock),
            "{map}"
        );
    }
    // The template is per map name and checked by size: the cliffs map with the island's name
    // does not get the island's template.
    let (_, cliffs) = BUILTIN_MAPS
        .iter()
        .find(|(name, _)| *name == "vexing_cliffs")
        .unwrap();
    let (game, st) = make(Board::from_json(cliffs, "forgotten_island").unwrap());
    assert_eq!(
        spectator_text(&game, &st),
        reference(&game, &st, Viewer::Spectator, &tc, &clock)
    );
    // And the text `json_into` writes is `to_string`'s.
    let value = json!({"a": ["é", "\u{1}", 1.5, null, {"b": "\"x\"\n"}]});
    let mut text = String::new();
    json_into(&mut text, &value);
    assert_eq!(text, serde_json::to_string(&value).unwrap());
}
