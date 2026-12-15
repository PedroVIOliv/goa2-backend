//! The attacks on heroes and how often the defender blocks them, by situation: the rule of thumb's own
//! games, the recorded games' bots and the humans (`docs/pesquisa/blunder-notebook.md`, "Attacks into a
//! block").
//!
//! Usage (from the repo root):
//!   cargo run --release -p goa2-bot --example strikes -- replays <replay.jsonl[.gz]>...
//!   cargo run --release -p goa2-bot --example strikes -- thumb [--pairs N] [--first-seed S]
//!                                                              [--format 3v3] [--style SPEC] [--threads T]
//!
//! `replays`: each recorded game is redone and every attack that reached a hero's defense is read at the
//! defender's answer (`behaviour::Strike`), with what the attacker could tell of the block (the defender's
//! hand size and the decks the public supports, `block::block_chance`) and what the defender really held.
//! The attackers are told apart as humans (a hero with an input that is not `automatic`) and bots.
//! `thumb`: the same over games the rule of thumb plays at every seat (the league's tables).
//!
//! `VERBOSE=1` prints every attack of the recorded games; `UNEXPLAINED=1` prints, in the rule of thumb's
//! games, every attack that was blocked with no card in the defender's hand that reaches it by its
//! defense number (an automatic block, as Tigerclaw's blue cards, which the estimate cannot see).
//!
//! Per group the tables are: the attacks by the defender's hand size; by the attacker's estimate; by what the
//! card's menu offered besides the attack; and the menus that offered an attack, by what the attack
//! reached and whether it was chosen.

use flate2::read::GzDecoder;
use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, State};
use goa2::engine::replay;
use goa2::engine::session::{GameOptions, selection_from_json};
use goa2::py::PyRandom;
use goa2_bot::behaviour::{AttackMenu, LIKELY_BLOCK, Strike, Tracker};
use goa2_bot::driver::{Limits, play};
use goa2_bot::generate::league::{Bot, Entrant, Player, Setup};
use goa2_bot::generate::plan::{PRODUCTION_POOL, parse_pool};
use serde_json::Value;
use std::io::Read;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// What one group (the humans of the replays, the bots of the replays, the rule of thumb's games) saw.
#[derive(Default)]
struct Group {
    games: u32,
    /// Hero-games: the heroes of the group, summed over the games.
    seats: u32,
    strikes: Vec<Strike>,
    menus: Vec<AttackMenu>,
}

fn read(path: &str) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if path.ends_with(".gz") {
        let mut text = String::new();
        GzDecoder::new(&bytes[..])
            .read_to_string(&mut text)
            .map_err(|e| format!("{path}: {e}"))?;
        Ok(text)
    } else {
        String::from_utf8(bytes).map_err(|e| format!("{path}: {e}"))
    }
}

fn is_automatic(record: &Value) -> bool {
    matches!(record.get("automatic"), Some(Value::Bool(true)))
}

/// One recorded game: the strikes and menus of the humans' heroes and of the others'.
fn redo(text: &str, humans: &mut Group, bots: &mut Group) -> Result<(), String> {
    let heroes = heroes().map_err(|e| e.to_string())?;
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let first = lines.next().ok_or("empty replay")?;
    let setup = replay::Setup::parse(first).map_err(|e| e.to_string())?;
    let records: Vec<Value> = lines
        .map(|l| serde_json::from_str(l).map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    let human_ids: Vec<&str> = records
        .iter()
        .filter(|r| r.get("type").and_then(Value::as_str) == Some("input") && !is_automatic(r))
        .filter_map(|r| r.get("hero")?.as_str())
        .collect();
    let board = Board::builtin(&setup.map).map_err(|e| e.to_string())?;
    let seats = replay::BotSeats {
        tracks_reveals: true,
        offer_filter: u16::MAX,
        human_offer_filter: 0,
    };
    let mut r =
        replay::build_tracking(&setup, board, &heroes, GameOptions { undo: true }, 0, seats)
            .map_err(|e| e.to_string())?;
    let mask: Vec<bool> = r
        .game
        .heroes
        .iter()
        .map(|g| human_ids.contains(&g.id.as_str()))
        .collect();
    let mut tracker = Tracker::new(&r.game, &r.st).with_strikes();
    let decisions: Vec<&Value> = records.iter().filter(|x| replay::is_decision(x)).collect();
    let owned: Vec<Value> = decisions.iter().map(|x| (*x).clone()).collect();
    let order = replay::effective_indices(&owned, owned.len()).map_err(|e| e.to_string())?;
    for record in order.iter().map(|&i| decisions[i]) {
        if record.get("type").and_then(Value::as_str) == Some("input")
            && let Some(id) = record.get("hero").and_then(Value::as_str)
            && let Some(h) = r.game.heroes.iter().position(|g| g.id == id)
            && let (Some(q), Some(sel)) = (r.st.request.as_ref(), record.get("sel"))
            && let Some(sel) = selection_from_json(&r.game, &r.st, h as u8, sel)
        {
            let kind = q.kind;
            tracker.strike_input(&r.game, &r.st, h as u8, kind, sel);
        }
        if replay::apply(&mut r, record).is_err() {
            break;
        }
        tracker.settle(&r.game, &r.st);
    }
    if std::env::var("VERBOSE").is_ok() {
        for s in tracker.strikes.iter().flatten() {
            println!(
                "  strike R{}T{} {} -> {} {:?}",
                s.round,
                s.turn,
                r.game.heroes[s.attacker as usize].id,
                r.game.heroes[s.defender as usize].id,
                s
            );
        }
    }
    humans.games += 1;
    bots.games += 1;
    let human_seats = mask.iter().filter(|&&m| m).count() as u32;
    humans.seats += human_seats;
    bots.seats += mask.len() as u32 - human_seats;
    for s in tracker.strikes.iter().flatten() {
        let group = if mask[s.attacker as usize] {
            &mut *humans
        } else {
            &mut *bots
        };
        group.strikes.push(*s);
    }
    for m in tracker.menus.iter().flatten() {
        let group = if mask[m.hero as usize] {
            &mut *humans
        } else {
            &mut *bots
        };
        group.menus.push(*m);
    }
    Ok(())
}

/// One game of the rule of thumb at every seat: the strikes and menus of all its heroes.
fn play_thumb(
    setup: &Setup,
    seed: u64,
    entrant: &Entrant,
    group: &mut Group,
) -> Result<(), String> {
    let picked = PyRandom::from_int(u128::from(seed))
        .sample(&setup.pool, 2 * setup.size)
        .map_err(|e| format!("drawing the heroes: {e:?}"))?;
    let red: Vec<&str> = picked[..setup.size].iter().map(String::as_str).collect();
    let blue: Vec<&str> = picked[setup.size..].iter().map(String::as_str).collect();
    let (game, mut st): (_, State) = goa2_bot::create(
        &setup.heroes,
        &setup.map,
        &red,
        &blue,
        setup.game_type,
        seed,
    )
    .map_err(|e| e.to_string())?;
    let mut player =
        Player::new(setup, &game, seed, entrant, entrant).map_err(|e| e.to_string())?;
    let limits = Limits {
        max_steps: setup.max_steps,
        max_rounds: Some(setup.max_rounds),
    };
    let mut tracker = Tracker::new(&game, &st).with_strikes();
    play(&game, &mut st, &mut player, limits, &mut tracker).map_err(|e| e.to_string())?;
    tracker.settle(&game, &st);
    if std::env::var("UNEXPLAINED").is_ok() {
        // The blocks no card of the hand explains (the estimate's blind spot): who defended.
        for s in tracker
            .strikes
            .iter()
            .flatten()
            .filter(|s| s.blocked && !s.able)
        {
            println!(
                "unexplained seed {seed} R{}T{} {} -> {}: needed {}, hand {}, used {}",
                s.round,
                s.turn,
                game.heroes[s.attacker as usize].id,
                game.heroes[s.defender as usize].id,
                s.needed,
                s.hand,
                s.used
            );
        }
    }
    group.games += 1;
    group.seats += 2 * setup.size as u32;
    group.strikes.extend(tracker.strikes.into_iter().flatten());
    group.menus.extend(tracker.menus.into_iter().flatten());
    Ok(())
}

fn pct(n: usize, d: usize) -> String {
    if d == 0 {
        "-".into()
    } else {
        format!("{:.1}%", 100.0 * n as f64 / d as f64)
    }
}

fn mean(values: impl Iterator<Item = f64>) -> String {
    let (sum, n) = values.fold((0.0, 0usize), |(s, n), v| (s + v, n + 1));
    if n == 0 {
        "-".into()
    } else {
        format!("{:.0}%", 100.0 * sum / n as f64)
    }
}

fn row(label: &str, strikes: &[&Strike]) {
    let n = strikes.len();
    let blocked = strikes.iter().filter(|s| s.blocked).count();
    let able = strikes.iter().filter(|s| s.able).count();
    println!(
        "  {label:<34} {n:>5}  blocked {:>6}  could block {:>6}  est. chance {:>5}",
        pct(blocked, n),
        pct(able, n),
        mean(strikes.iter().filter_map(|s| s.chance))
    );
}

fn report(name: &str, g: &Group) {
    println!(
        "\n=== {name}: {} games, {} attacks on heroes, {} menus with an attack",
        g.games,
        g.strikes.len(),
        g.menus.len()
    );
    if g.games == 0 {
        return;
    }
    let all: Vec<&Strike> = g.strikes.iter().collect();
    println!(
        "  per hero and game ({} hero-games): {:.2} attacks on heroes, {:.2} on a hero the attacker could expect to block (estimate >= {:.0}%)",
        g.seats,
        all.len() as f64 / f64::from(g.seats.max(1)),
        all.iter().filter(|s| s.likely()).count() as f64 / f64::from(g.seats.max(1)),
        100.0 * LIKELY_BLOCK
    );
    println!(
        "  per hero and game: {:.2} menus that offered an attack",
        g.menus.len() as f64 / f64::from(g.seats.max(1))
    );
    row("all", &all);
    let menu: Vec<&Strike> = all.iter().copied().filter(|s| s.menu && s.basic).collect();
    row("basic attacks chosen from a menu", &menu);
    let text: Vec<&Strike> = all
        .iter()
        .copied()
        .filter(|s| !(s.menu && s.basic))
        .collect();
    row("other attacks (a card's text)", &text);

    println!(" by the defender's hand:");
    for hand in 0..=5u8 {
        let s: Vec<&Strike> = all
            .iter()
            .copied()
            .filter(|s| s.hand == hand || (hand == 5 && s.hand > 5))
            .collect();
        row(
            &format!("{hand}{} cards", if hand == 5 { "+" } else { "" }),
            &s,
        );
    }
    println!(" by the attacker's estimate of the block:");
    let buckets: [(&str, f64, f64); 5] = [
        ("under 25%", 0.0, 0.25),
        ("25% to 50%", 0.25, 0.5),
        ("50% to 70%", 0.5, LIKELY_BLOCK),
        ("70% to 90%", LIKELY_BLOCK, 0.9),
        ("90% or more", 0.9, 2.0),
    ];
    for (label, lo, hi) in buckets {
        let s: Vec<&Strike> = all
            .iter()
            .copied()
            .filter(|s| s.chance.is_some_and(|c| c >= lo && c < hi))
            .collect();
        row(label, &s);
    }
    let unknown: Vec<&Strike> = all.iter().copied().filter(|s| s.chance.is_none()).collect();
    row("decks not known", &unknown);

    println!(" basic attacks from a menu, by what the menu offered besides the attack:");
    for (label, alt) in [
        ("nothing else", 0),
        ("a move", Strike::ALT_MOVE),
        ("a skill", Strike::ALT_SKILL),
        ("a move and a skill", Strike::ALT_MOVE | Strike::ALT_SKILL),
    ] {
        let s: Vec<&Strike> = menu.iter().copied().filter(|s| s.alt == alt).collect();
        row(label, &s);
    }
    let into: Vec<&Strike> = menu
        .iter()
        .copied()
        .filter(|s| s.likely() && s.alt != 0)
        .collect();
    row("likely block and a move or skill offered", &into);

    println!(" menus that offered an attack, by what it reached (chosen / menus):");
    let m = &g.menus;
    let class = |label: &str, f: &dyn Fn(&AttackMenu) -> bool| {
        let sel: Vec<&AttackMenu> = m.iter().filter(|x| f(x)).collect();
        let chose = sel.iter().filter(|x| x.chose).count();
        println!(
            "  {label:<46} {:>5}  chosen {:>6}",
            sel.len(),
            pct(chose, sel.len())
        );
    };
    class("no hero in reach, a minion", &|x| {
        x.reach.heroes == 0 && x.reach.minions > 0
    });
    class("a hero in reach, estimate under 40%", &|x| {
        x.reach.minions == 0 && x.reach.chance.is_some_and(|c| c < 0.4)
    });
    class("a hero in reach, estimate 40% to 70%", &|x| {
        x.reach.minions == 0
            && x.reach
                .chance
                .is_some_and(|c| (0.4..LIKELY_BLOCK).contains(&c))
    });
    class("a hero in reach, estimate 70% or more", &|x| {
        x.reach.minions == 0 && x.reach.chance.is_some_and(|c| c >= LIKELY_BLOCK)
    });
    class("a hero and a minion in reach (any estimate)", &|x| {
        x.reach.minions > 0 && x.reach.heroes > 0
    });
    println!(" the same, with a move or a skill also on the menu:");
    let with_alt = |x: &AttackMenu| x.alt != 0;
    class("a hero in reach, estimate under 40%", &|x| {
        with_alt(x) && x.reach.minions == 0 && x.reach.chance.is_some_and(|c| c < 0.4)
    });
    class("a hero in reach, estimate 40% to 70%", &|x| {
        with_alt(x)
            && x.reach.minions == 0
            && x.reach
                .chance
                .is_some_and(|c| (0.4..LIKELY_BLOCK).contains(&c))
    });
    class("a hero in reach, estimate 70% or more", &|x| {
        with_alt(x) && x.reach.minions == 0 && x.reach.chance.is_some_and(|c| c >= LIKELY_BLOCK)
    });
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mode = args.next().unwrap_or_default();
    match mode.as_str() {
        "replays" => {
            let (mut humans, mut bots) = (Group::default(), Group::default());
            for path in args {
                match read(&path).and_then(|t| redo(&t, &mut humans, &mut bots)) {
                    Ok(()) => {}
                    Err(e) => eprintln!("{path}: {e}"),
                }
            }
            report("humans (the recorded games)", &humans);
            report("bots (the recorded games)", &bots);
        }
        "thumb" => {
            let mut pairs = 100u64;
            let mut first = 50_000u64;
            let mut size = 3usize;
            let mut style = "brawler".to_string();
            let mut threads = 1usize;
            while let Some(arg) = args.next() {
                let value = args.next().unwrap_or_default();
                match arg.as_str() {
                    "--pairs" => pairs = value.parse().unwrap_or(pairs),
                    "--first-seed" => first = value.parse().unwrap_or(first),
                    "--format" => {
                        size = value
                            .split('v')
                            .next()
                            .and_then(|n| n.parse().ok())
                            .unwrap_or(size)
                    }
                    "--style" => style = value,
                    "--threads" => threads = value.parse().unwrap_or(threads),
                    other => panic!("unknown option {other}"),
                }
            }
            let heroes = heroes().expect("heroes");
            let setup = Setup {
                bot: Bot::Thumb,
                size,
                pool: parse_pool(PRODUCTION_POOL),
                heroes,
                map: "forgotten_island".into(),
                game_type: GameType::Long,
                iterations: 9,
                max_rounds: 40,
                max_steps: 50_000,
                net: None,
            };
            let entrant = Entrant::parse(&style).expect("style");
            let next = AtomicU64::new(0);
            let total = Mutex::new(Group::default());
            std::thread::scope(|scope| {
                for _ in 0..threads {
                    scope.spawn(|| {
                        let mut group = Group::default();
                        loop {
                            let i = next.fetch_add(1, Ordering::Relaxed);
                            if i >= pairs {
                                break;
                            }
                            if let Err(e) = play_thumb(&setup, first + i, &entrant, &mut group) {
                                eprintln!("seed {}: {e}", first + i);
                            }
                        }
                        let mut total = total.lock().expect("lock");
                        total.games += group.games;
                        total.seats += group.seats;
                        total.strikes.extend(group.strikes);
                        total.menus.extend(group.menus);
                    });
                }
            });
            let total = total.into_inner().expect("lock");
            report(
                &format!("thumb:{style}, {size}v{size}, seeds {first}.."),
                &total,
            );
        }
        _ => {
            eprintln!(
                "usage: strikes replays FILE... | strikes thumb [--pairs N] [--first-seed S] [--format NvN] [--style SPEC] [--threads T]"
            );
            std::process::exit(2);
        }
    }
}
