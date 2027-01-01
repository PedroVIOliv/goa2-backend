//! Replays a live game to one hero's request and shows what the live search holds at the root: per
//! action the visits and the mean, and under it the moves revealed below (the destinations of a fast
//! travel), with the lock's pick. Diagnosis of the round 1, turn 1 hold (docs/pesquisa/blunder-notebook.md).
//!
//! usage: r1t1_probe <replay.jsonl[.gz]> <hero_id> <round> <turn> <model spec> [iterations (1600)]
//!                   [seeds (8)] [kind#n (ChooseAction#0)]
//! `kind#n` is the request kind to stop at, and which of the hero's requests of that kind in the turn.
//! Environment: `STYLE` is a JSON of knobs over the default style (`{"spread":2}` was the live game's),
//! `FLAT` reads the options by their means as before 12/12 (`SearchBot::without_lines`), `ANY` reads the best
//! line whatever it is, as on 12/12 (`SearchBot::with_any_line`; the server's reads only the next step of the
//! action: a branch's `line` says whether the lock may read it), `ROLL` plays the
//! rule of thumb alone to the end of round 1 after each option and prints where the heroes end.
//! One worker (the live server's brain has two): the numbers are the search's, not the server's.
use goa2::domain::board::Board;
use goa2::engine::replay;
use goa2::engine::session::GameOptions;
use goa2_bot::search::{HybridLeaf, Key, PooledNet, SearchBot, SearchBotConfig, SearchConfig};
use goa2_bot::{Ask, Config, Memos, Thumb};
use goa2_server::model::HybridModel;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use std::sync::Arc;

fn read(path: &str) -> String {
    let bytes = std::fs::read(path).unwrap();
    if path.ends_with(".gz") {
        let mut text = String::new();
        flate2::read::GzDecoder::new(&bytes[..])
            .read_to_string(&mut text)
            .unwrap();
        text
    } else {
        String::from_utf8(bytes).unwrap()
    }
}

type Below = BTreeMap<String, (u64, f64)>;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (path, hero_id) = (&args[1], args[2].as_str());
    let (round, turn): (u16, u8) = (args[3].parse().unwrap(), args[4].parse().unwrap());
    let spec = &args[5];
    let iterations: u32 = args.get(6).map_or(1600, |s| s.parse().unwrap());
    let seeds: u64 = args.get(7).map_or(8, |s| s.parse().unwrap());
    let kind_text = args.get(8).map_or("ChooseAction", String::as_str);
    let (kind_name, nth) = kind_text
        .split_once('#')
        .map_or((kind_text, 0usize), |(k, n)| (k, n.parse().unwrap()));
    // STYLE='{"spread": 2}' changes knobs of the default style, for the rule of thumb everywhere.
    let style = match std::env::var("STYLE") {
        Ok(json) => goa2_bot::Style::from_json(&serde_json::from_str(&json).unwrap()).unwrap(),
        Err(_) => goa2_bot::Style::default(),
    };
    let text = read(path);
    let heroes = goa2::data::heroes().unwrap();
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let setup = replay::Setup::parse(lines.next().unwrap()).unwrap();
    let records: Vec<Value> = lines.map(|l| serde_json::from_str(l).unwrap()).collect();
    let board = Board::builtin(&setup.map).unwrap();
    let seats = replay::BotSeats {
        tracks_reveals: true,
        offer_filter: u16::MAX,
        human_offer_filter: 0,
    };
    let mut r =
        replay::build_tracking(&setup, board, &heroes, GameOptions { undo: true }, 0, seats)
            .unwrap();
    let decisions: Vec<&Value> = records.iter().filter(|x| replay::is_decision(x)).collect();
    let owned: Vec<Value> = decisions.iter().map(|x| (*x).clone()).collect();
    let order = replay::effective_indices(&owned, owned.len()).unwrap();
    let h = r.game.heroes.iter().position(|g| g.id == hero_id).unwrap() as u8;
    let mut seen = 0usize;
    for record in order.iter().map(|&i| decisions[i]) {
        let st = &r.st;
        let here = st.round == round
            && st.turn == turn
            && record.get("hero").and_then(Value::as_str) == Some(hero_id)
            && if kind_name == "Plan" {
                record.get("type").and_then(Value::as_str) == Some("commit")
            } else {
                record.get("type").and_then(Value::as_str) == Some("input")
                    && st
                        .request
                        .as_ref()
                        .is_some_and(|q| format!("{:?}", q.kind) == kind_name)
            };
        if here && seen < nth {
            seen += 1;
        } else if here {
            let req = st.request.as_ref().filter(|_| kind_name != "Plan");
            println!("options {:?} | recorded {record}", req.map(|q| &q.options));
            let game = r.game.clone();
            if std::env::var("ROLL").is_ok() {
                // The rule of thumb alone, for every seat, from each option to the end of round 1: where
                // the heroes stand (band of the battle zone, or the zone) and what they did.
                let flanks = goa2_bot::flanks::Flanks::new(&game);
                for option in req.unwrap().options.iter() {
                    let mut stands: BTreeMap<String, u32> = BTreeMap::new();
                    for seed in 0..20u64 {
                        let mut s2 = st.clone();
                        goa2::engine::submit_input(&mut s2, *option).unwrap();
                        goa2::engine::process_stack(&game, &mut s2);
                        let mut thumb = Thumb::for_team_sharing(
                            &game,
                            &(2000 + seed).to_be_bytes(),
                            Config::production(),
                            Memos::new(&game),
                        )
                        .with_style(style);
                        let mut log = goa2_bot::MoveLog::default();
                        let limits = goa2_bot::Limits {
                            max_steps: 20_000,
                            max_rounds: Some(1),
                        };
                        goa2_bot::play(&game, &mut s2, &mut thumb, limits, &mut log).unwrap();
                        for (hi, g) in game.heroes.iter().enumerate() {
                            if g.team != game.heroes[h as usize].team {
                                continue;
                            }
                            let tiles = goa2_bot::thumb::hero_positions(&game, &s2, hi as u8);
                            let label = tiles.first().map_or("off".to_string(), |&t| {
                                format!(
                                    "zone{:?}/band{:?}",
                                    game.board.tile(t).zone,
                                    flanks.band(t)
                                )
                            });
                            *stands.entry(format!("{} {label}", g.id)).or_default() += 1;
                        }
                    }
                    println!("after {option:?}: {stands:?}");
                }
                return;
            }
            let model = Arc::new(HybridModel::load(spec, None).unwrap());
            let memos = Memos::new(&game);
            let mut tally: BTreeMap<String, u32> = BTreeMap::new();
            let mut sum: BTreeMap<String, (u64, f64, Below)> = BTreeMap::new();
            for seed in 0..seeds {
                let magnitude = (1000 + seed).to_be_bytes();
                let base = Config {
                    try_upgrades: false,
                    ..Config::production()
                };
                let mk = |c: Config| {
                    Thumb::for_team_sharing(&game, &magnitude, c, memos.clone()).with_style(style)
                };
                let leaf = HybridLeaf::new(mk(base), PooledNet::new(Arc::clone(model.pool())));
                let cfg = SearchBotConfig {
                    search: SearchConfig::classic(iterations, 2),
                    seed: magnitude.to_vec(),
                    workers: 1,
                    timeout: None,
                };
                let mut bot = SearchBot::single(
                    cfg,
                    mk(base),
                    Some(mk(Config {
                        exact_cards: true,
                        ..base
                    })),
                    mk(Config {
                        try_upgrades: true,
                        ..base
                    }),
                    leaf,
                );
                if std::env::var("FLAT").is_ok() {
                    bot.without_lines();
                } else if std::env::var("ANY").is_ok() {
                    bot.with_any_line();
                }
                let owned = [h];
                let answer = match req {
                    Some(request) => {
                        let ask = Ask {
                            request,
                            owned: &owned,
                            owner: h,
                        };
                        format!("{:?}", bot.decide_answer(&game, st, &ask).unwrap())
                    }
                    None => format!("{:?}", bot.decide_plan(&game, st, h).unwrap()),
                };
                *tally.entry(answer.clone()).or_insert(0) += 1;
                let mut line = format!("seed {seed}: {answer} |");
                for b in bot.root_detail() {
                    let most = b.below.iter().max_by_key(|(_, s)| s.visits);
                    let best = b
                        .below
                        .iter()
                        .filter(|(_, s)| s.visits >= 8)
                        .map(|(_, s)| s.q())
                        .fold(f64::NEG_INFINITY, f64::max);
                    line += &format!(
                        " {}: n{} q{:.3} (most-visited below {:.3}, best below {:.3}, {} below, line {})",
                        match b.key {
                            Key::Card(c) => game.cards[c as usize].id.clone(),
                            other => format!("{other:?}"),
                        },
                        b.stat.visits,
                        b.stat.q(),
                        most.map_or(f64::NAN, |(_, s)| s.q()),
                        best,
                        b.below.len(),
                        if b.next_step { "next step" } else { "detour" }
                    );
                }
                println!("{line} | priors {:.3?}", bot.root_priors());
                for b in bot.root_detail() {
                    let name = match b.key {
                        Key::Sel(s) => format!("{s:?}"),
                        Key::Card(c) => game.cards[c as usize].id.clone(),
                        other => format!("{other:?}"),
                    };
                    let e = sum.entry(name).or_default();
                    e.0 += u64::from(b.stat.visits);
                    e.1 += b.stat.total;
                    for (k, s) in &b.below {
                        let d = e.2.entry(format!("{k:?}")).or_default();
                        d.0 += u64::from(s.visits);
                        d.1 += s.total;
                    }
                }
            }
            println!("picks over {seeds} seeds at {iterations} simulations: {tally:?}");
            for (name, (visits, total, below)) in &sum {
                println!(
                    "  {name}: visits {visits} mean {:.4}",
                    total / *visits as f64
                );
                let mean = |v: &(u64, f64)| v.1 / v.0 as f64;
                let mut rows: Vec<_> = below.iter().collect();
                rows.sort_by(|a, b| mean(b.1).total_cmp(&mean(a.1)));
                if !rows.is_empty() {
                    let fmt = |r: &(&String, &(u64, f64))| {
                        format!("{} v{} m{:.3}", r.0, r.1.0, mean(r.1))
                    };
                    let top: Vec<String> = rows.iter().take(3).map(fmt).collect();
                    let low: Vec<String> = rows.iter().rev().take(2).map(fmt).collect();
                    println!(
                        "     below: {} moves, best mean {:.3}; top {top:?}; worst {low:?}",
                        rows.len(),
                        mean(rows[0].1)
                    );
                }
            }
            return;
        }
        replay::apply(&mut r, record).unwrap();
    }
    println!("decision not found");
}
