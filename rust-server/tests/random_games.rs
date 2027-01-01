//! Stability: random games to the end, with no panic.
//!
//! It does not check rules (that is for the recorded games, `tests/trace.rs`). It checks that no path
//! of a hero reaches a `not_ported!` or another panic, including the paths the recorded
//! games do not visit: they are 1 versus 1, and an effect on an ally only shows up with 2 on a team.
//!
//! For the hero you are porting: `HEROES=Rowenna,Brogan,Arien cargo test --release --test
//! random_games -- --nocapture` plays only with those (ready or not) and says where it stopped. `SEEDS=200`
//! changes the number of games per table (the default is 40) and `PROMPTS=1` lists the requests that
//! appeared, to see which paths were visited. `MAPS=magma_and_ice,vexing_cliffs` plays
//! only on those maps (the default is all 6).

use goa2::domain::board::{BUILTIN_MAPS, Board};
use goa2::domain::state::{Game, GameType, Phase, State, create_game};
use goa2::engine::phases::{
    commit_card, finish_planning, pass_turn, planning_open_for_second_card,
};
use goa2::engine::{Choice, Sel, process_stack, submit_input};
use std::panic::{AssertUnwindSafe, catch_unwind};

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

/// How many times each request text appeared (the fixed text, before the values go in).
type Seen = std::collections::BTreeMap<&'static str, u32>;

/// Who still has to confirm the card in planning, or who plays two (Emmitt) and can still play the second.
fn next_planning_hero(game: &Game, st: &State) -> Option<u8> {
    (0..st.heroes.len() as u8).find(|h| {
        !st.pending_inputs.iter().any(|(p, _)| p == h)
            || planning_open_for_second_card(game, st, *h)
    })
}

/// A decision: in planning, each missing hero plays a card from the hand (or passes); outside
/// it, one of the request's options (or skip, if the request allows).
fn decide(game: &Game, st: &mut State, rng: &mut Rng, seen: &mut Seen) {
    if st.phase == Phase::Planning {
        let hero = next_planning_hero(game, st).expect("planning with no hero left to play");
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
        let req = st
            .request
            .as_ref()
            .expect("outside planning with no request");
        *seen.entry(req.prompt.text).or_default() += 1;
        let n = req.options.len() + req.can_skip as usize;
        assert!(n > 0, "request with no option: {req:?}");
        let pick = rng.below(n);
        let answer = match req.options.get(pick) {
            Some(option) => *option,
            None => Sel::Choice(Choice::Skip),
        };
        submit_input(st, answer).unwrap();
    }
    process_stack(game, st);
}

/// Plays a game to the end. Returns the number of decisions, or where it stopped.
fn play(map: &str, red: &[&str], blue: &[&str], seed: u64, seen: &mut Seen) -> Result<u32, String> {
    let heroes = goa2::data::heroes().unwrap();
    let board = Board::builtin(map).unwrap();
    let (game, mut st) = create_game(board, &heroes, red, blue, GameType::Quick, seed as u128)
        .map_err(|e| format!("creation: {e}"))?;
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut decisions = 0;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        while st.phase != Phase::GameOver {
            // Generous cap: a quick game has a few hundred decisions.
            assert!(decisions < 50_000, "game with no end");
            decide(&game, &mut st, &mut rng, seen);
            decisions += 1;
        }
    }));
    outcome.map(|()| decisions).map_err(|panic| {
        let msg = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        format!("decision {decisions}: {msg}")
    })
}

#[test]
fn ready_heroes_play_random_games_to_the_end() {
    let all = goa2::data::heroes().unwrap();
    // The test's heroes: those in `HEROES`, or all the ready ones.
    let named = std::env::var("HEROES").ok();
    let pool: Vec<&str> = match &named {
        Some(names) => names.split(',').collect(),
        None => all
            .iter()
            .filter(|h| goa2::effects::hero_is_ready(h).unwrap())
            .map(|h| h.name.as_str())
            .collect(),
    };
    let seeds: u64 = std::env::var("SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(40);
    // Each pair 1 versus 1 and, with a third, each hero with an ally against the other.
    let mut tables: Vec<(Vec<&str>, Vec<&str>)> = Vec::new();
    for a in &pool {
        for b in pool.iter().filter(|b| *b != a) {
            tables.push((vec![a], vec![b]));
            for c in pool.iter().filter(|c| *c != a && *c != b) {
                tables.push((vec![a, c], vec![b]));
            }
        }
    }
    // ponytail: the tables grow with the cube of the ready heroes (33 heroes: 33 thousand). Without `HEROES`,
    // the everyday test plays close to 500 games per map, skipping tables and seeds in a fixed
    // step (each map starts at a different point); if that leaves a hero with no table, draw the
    // tables per hero.
    let maps: Vec<String> = match std::env::var("MAPS") {
        Ok(names) => names.split(',').map(String::from).collect(),
        Err(_) => BUILTIN_MAPS.iter().map(|(id, _)| id.to_string()).collect(),
    };
    let all_games = tables.len() as u64 * seeds;
    let stride = if named.is_some() {
        1
    } else {
        all_games.div_ceil(500).max(1) as usize
    };
    // The games: (map, reds, blues, seed).
    let mut jobs: Vec<(&str, Vec<&str>, Vec<&str>, u64)> = Vec::new();
    for (i, map) in maps.iter().enumerate() {
        let start = (i * stride / maps.len()) as u64;
        for n in (start..all_games).step_by(stride) {
            let (red, blue) = &tables[(n / seeds) as usize];
            jobs.push((map, red.clone(), blue.clone(), n % seeds + 1));
        }
        // Teams of 3, 4 and 5 (the 2-lane maps exist for 4 versus 4 and 5 versus 5; the
        // big teams have more allies and area effects, which 1 versus 1 does not visit): tables
        // drawn from the `pool`, with no repeated hero. `BIG=n` changes how many per size and map (8).
        let big: u64 = std::env::var("BIG")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(8);
        for size in 3..=5usize {
            if pool.len() < size * 2 {
                continue;
            }
            for t in 0..big {
                let mut rng = Rng((i as u64 * 100 + size as u64 * 10 + t + 1)
                    .wrapping_mul(0x9E37_79B9_7F4A_7C15)
                    | 1);
                let mut left = pool.clone();
                let mut team = |rng: &mut Rng| -> Vec<&str> {
                    (0..size)
                        .map(|_| left.swap_remove(rng.below(left.len())))
                        .collect()
                };
                let (red, blue) = (team(&mut rng), team(&mut rng));
                jobs.push((map, red, blue, t + 1));
            }
        }
    }
    std::panic::set_hook(Box::new(|_| {}));
    let (mut games, mut decisions) = (0, 0u64);
    let mut stops = std::collections::BTreeMap::<String, (u32, String)>::new();
    let mut seen = Seen::new();
    for (map, red, blue, seed) in &jobs {
        games += 1;
        match play(map, red, blue, *seed, &mut seen) {
            Ok(n) => decisions += n as u64,
            Err(stop) => {
                // By reason: how many times and the first table where it appeared.
                let reason = stop.split_once(": ").map_or(stop.clone(), |s| s.1.into());
                let first = format!("{map} {red:?} x {blue:?} seed {seed}, {stop}");
                stops.entry(reason).or_insert((0, first)).0 += 1;
            }
        }
    }
    let _ = std::panic::take_hook();
    println!(
        "{games} random games of {pool:?} ({} tables) on {maps:?}, {decisions} decisions",
        tables.len()
    );
    for (reason, (n, first)) in &stops {
        println!("  {n}x {reason}\n     first: {first}");
    }
    // `PROMPTS=1`: the requests that appeared, to see which paths the games visited.
    if std::env::var("PROMPTS").is_ok() {
        for (prompt, n) in &seen {
            println!("{n:8}  {prompt}");
        }
    }
    assert!(games > 0, "no hero to play");
    assert!(stops.is_empty(), "{} stop reasons", stops.len());
}

// ---- Overrides in the middle of the game (final sweep, item 4) ----------------------------------
//
// An override is outside input (`PROPOSE_OVERRIDE`, a replay's log) that changes the state in the middle
// of a resolution: removing the acting hero from the board, placing a token where it does not fit, swapping who
// acts, aborting the action. It is the only way for a player's input to take the engine to a state the
// cards never build. The test plays random games and, from time to time, applies a drawn operation
// by the same path as the game (`apply_override_decision`); then continues the game. An
// operation the engine refuses (`Err`) is the right result; a panic is not.

use goa2::engine::overrides::apply_override_decision;
use goa2::engine::session::{GameOptions, Session};
use serde_json::{Value, json};

/// An override operation drawn from the current state (`data/overrides_schema.json` lists the
/// arguments). `add_effect` is left out: it has its own fixture (`efeitos-completos`).
fn random_override(game: &Game, st: &State, rng: &mut Rng) -> (&'static str, Value) {
    let entity = |rng: &mut Rng| game.entity_py_id(&st.entities[rng.below(st.entities.len())]);
    let hero = |rng: &mut Rng| game.heroes[rng.below(game.heroes.len())].id.clone();
    let hex = |rng: &mut Rng| {
        // Almost always a tile of the map; once in a while one outside it.
        if rng.below(8) == 0 {
            let (q, r) = (rng.below(81) as i64 - 40, rng.below(81) as i64 - 40);
            json!({"q": q, "r": r, "s": -q - r})
        } else {
            let h = game.board.tiles[rng.below(game.board.tiles.len())].hex;
            json!({"q": h.q, "r": h.r, "s": -(h.q as i64) - (h.r as i64)})
        }
    };
    let team = |rng: &mut Rng| if rng.below(2) == 0 { "RED" } else { "BLUE" };
    match rng.below(20) {
        0 | 1 => ("remove_entity", json!({"entity_id": entity(rng)})),
        2 => ("remove_entity", json!({"entity_id": hero(rng)})),
        3 | 4 => (
            "place_entity",
            json!({"entity_id": entity(rng), "hex": hex(rng)}),
        ),
        5 | 6 => (
            "move_entity",
            json!({"entity_id": entity(rng), "hex": hex(rng)}),
        ),
        7 => (
            "set_gold",
            json!({"hero_id": hero(rng), "value": rng.below(30)}),
        ),
        8 => (
            "set_level",
            json!({"hero_id": hero(rng), "value": 1 + rng.below(8)}),
        ),
        9 => (
            "set_life_counters",
            json!({"team": team(rng), "value": rng.below(6)}),
        ),
        10 => {
            let h = rng.below(game.heroes.len());
            let cards = game.heroes[h].deck.clone();
            let card = game.cards[cards.start as usize + rng.below(cards.len())]
                .id
                .clone();
            let zones = ["hand", "discard", "played", "deck"];
            (
                "move_card",
                json!({"hero_id": game.heroes[h].id, "card_id": card, "zone": zones[rng.below(4)],
                       "slot": 1 + rng.below(4)}),
            )
        }
        11 => ("force_actor", json!({"hero_id": hero(rng)})),
        12 => ("skip_input", json!({})),
        14 => {
            let kinds = ["venom", "poison", "bounty"];
            (
                "add_marker",
                json!({"marker_type": kinds[rng.below(3)], "target_id": entity(rng),
                       "value": rng.below(5), "source_id": entity(rng)}),
            )
        }
        15 => {
            let kinds = ["venom", "poison", "bounty"];
            ("remove_marker", json!({"marker_type": kinds[rng.below(3)]}))
        }
        16 => {
            let stats = [
                "ATTACK",
                "DEFENSE",
                "MOVEMENT",
                "INITIATIVE",
                "RANGE",
                "RADIUS",
            ];
            (
                "set_item",
                json!({"hero_id": hero(rng), "stat": stats[rng.below(6)], "value": rng.below(6)}),
            )
        }
        17 => (
            "set_wave_counter",
            json!({"lane_id": format!("lane_{}", 1 + rng.below(5)), "value": rng.below(7)}),
        ),
        18 => ("set_tie_breaker_team", json!({"team": team(rng)})),
        19 => {
            let tiers = ["II", "III"];
            let colors = ["RED", "BLUE", "GREEN"];
            (
                "swap_item_card",
                json!({"hero_id": hero(rng), "color": colors[rng.below(3)], "tier": tiers[rng.below(2)]}),
            )
        }
        _ => match rng.below(2) {
            0 => ("abort_action", json!({})),
            _ => ("end_turn", json!({})),
        },
    }
}

type Applied = std::collections::BTreeMap<&'static str, (u32, u32)>;

/// Plays a game with overrides drawn every ~12 decisions. Returns what stopped the game.
fn play_with_overrides(
    map: &str,
    red: &[&str],
    blue: &[&str],
    seed: u64,
    applied: &mut Applied,
) -> Result<(), String> {
    let heroes = goa2::data::heroes().unwrap();
    let board = Board::builtin(map).unwrap();
    let (mut game, mut st) = create_game(board, &heroes, red, blue, GameType::Quick, seed as u128)
        .map_err(|e| format!("creation: {e}"))?;
    game.cheats_enabled = true;
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut seen = Seen::new();
    let mut decisions = 0u32;
    let mut last = String::from("(none)");
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        while st.phase != Phase::GameOver && decisions < 400 {
            if decisions > 3 && rng.below(12) == 0 {
                let (op, args) = random_override(&game, &st, &mut rng);
                last = format!("{op} {args}");
                let mut session = Session::new(&game, &st, GameOptions { undo: false });
                let entry = applied.entry(op).or_default();
                match apply_override_decision(&mut session, &game, &mut st, op, &args) {
                    Ok(_) => entry.0 += 1,
                    Err(_) => entry.1 += 1,
                }
            }
            if st.phase == Phase::GameOver {
                break;
            }
            // A meaningless override (aborting the action that was about to end, touching what the
            // upgrade request offers) can leave the table with no request, or with a request with no option and no
            // way to skip. It is not a panic: it is the state that `skip_input` and `advance` exist to
            // unstick (`gravar_sessao.py --overrides-em` checks the same operations against
            // Python). The test only counts and stops the game there.
            let stuck = match (&st.request, st.phase) {
                // A `set_level` can close Emmitt's second card without anyone triggering the
                // planning-end check: the player's `planning-done` unsticks.
                (_, Phase::Planning) if next_planning_hero(&game, &st).is_none() => {
                    Some("(stopped: planning with no hero left to play)")
                }
                (_, Phase::Planning) => None,
                (None, _) => Some("(stopped: no request after the override)"),
                (Some(r), _) if r.options.is_empty() && !r.can_skip => {
                    Some("(stopped: request with no option and no way to skip)")
                }
                _ => None,
            };
            if let Some(why) = stuck {
                applied.entry(why).or_default().0 += 1;
                break;
            }
            decide(&game, &mut st, &mut rng, &mut seen);
            decisions += 1;
        }
    }));
    outcome.map_err(|panic| {
        let msg = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        format!("decision {decisions}, after {last}: {msg}")
    })
}

#[test]
fn overrides_in_the_middle_of_a_game_never_panic_the_engine() {
    let all = goa2::data::heroes().unwrap();
    let pool: Vec<&str> = all
        .iter()
        .filter(|h| goa2::effects::hero_is_ready(h).unwrap())
        .map(|h| h.name.as_str())
        .collect();
    let games: u64 = std::env::var("OVERRIDE_GAMES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(150);
    std::panic::set_hook(Box::new(|_| {}));
    let mut applied = Applied::new();
    let mut stops = std::collections::BTreeMap::<String, (u32, String)>::new();
    let maps = [
        "forgotten_island",
        "narrow_passages",
        "vexing_cliffs",
        "magma_and_ice",
    ];
    for n in 0..games {
        let mut rng = Rng(n.wrapping_mul(0x2545_F491_4F6C_DD1D) | 1);
        let a = rng.below(pool.len());
        let mut b = rng.below(pool.len());
        if a == b {
            b = (b + 1) % pool.len();
        }
        let map = maps[rng.below(maps.len())];
        if let Err(stop) = play_with_overrides(map, &[pool[a]], &[pool[b]], n + 1, &mut applied) {
            let reason = stop.split_once(": ").map_or(stop.clone(), |s| s.1.into());
            let first = format!("{map} {} x {} seed {}, {stop}", pool[a], pool[b], n + 1);
            stops.entry(reason).or_insert((0, first)).0 += 1;
        }
    }
    let _ = std::panic::take_hook();
    println!("{games} games with overrides; (accepted, refused) per operation: {applied:?}");
    for (reason, (n, first)) in &stops {
        println!("  {n}x {reason}\n     first: {first}");
    }
    assert!(stops.is_empty(), "{} stop reasons", stops.len());
}
