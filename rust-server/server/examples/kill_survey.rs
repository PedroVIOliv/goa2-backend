//! Does the live search undervalue killing a minion in general, or only in the two positions of game
//! a6525d02dc66? At every action menu of the given replays that offers both Attack and Hold, with an
//! enemy minion next to the hero, it draws `sims` worlds and plays the same world twice (Attack, Hold)
//! with the rule of thumb for everyone for two rounds, then scores the leaf with the network, as the
//! search's simulation does. It prints, per position, the difference of the means (Attack minus Hold)
//! over the worlds in which the Attack killed a minion; and the summary over the positions.
//!
//! usage: kill_survey <model spec> <sims> <replay.jsonl[.gz]>...
use goa2::data::Action;
use goa2::domain::board::Board;
use goa2::domain::state::{EntityKind, Game, State};
use goa2::engine::replay;
use goa2::engine::session::GameOptions;
use goa2::engine::{Sel, process_stack, submit_input};
use goa2::py::PyRandom;
use goa2_bot::search::{Decision, HybridLeaf, Leaf, LeafAt, PooledNet};
use goa2_bot::{Config, Limits, MoveLog, Thumb, play};
use goa2_server::model::HybridModel;
use serde_json::Value;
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

/// An enemy minion on a tile next to the hero.
fn minion_next_to(game: &Game, st: &State, h: u8) -> bool {
    let Some(tile) = st.hero_pos(h) else {
        return false;
    };
    let hex = game.board.tile(tile).hex;
    let team = game.heroes[h as usize].team;
    (0..6).any(|d| {
        let n = hex.neighbor(d);
        game.board
            .tile_at(n)
            .and_then(|t| st.occupant[t as usize])
            .is_some_and(|e| {
                matches!(st.entities[e as usize].kind, EntityKind::Minion { team: t, .. } if t != team)
            })
    })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let model = Arc::new(HybridModel::load(&args[1], None).unwrap());
    let sims: u64 = args[2].parse().unwrap();
    let heroes = goa2::data::heroes().unwrap();
    let (mut positions, mut negative, mut clear_negative, mut clear_positive) = (0, 0, 0, 0);
    let mut deltas: Vec<f64> = Vec::new();
    // By where the battle zone stands on the lane, from the red base (0) to the blue one.
    let mut by_redundancy: std::collections::BTreeMap<usize, Vec<f64>> = Default::default();
    let mut by_zone: std::collections::BTreeMap<(usize, usize), Vec<f64>> = Default::default();
    for path in &args[3..] {
        let text = read(path);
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
        for record in order.iter().map(|&i| decisions[i]) {
            let st = &r.st;
            let game = &r.game;
            let menu = st.request.as_ref().filter(|q| {
                format!("{:?}", q.kind) == "ChooseAction"
                    && record.get("type").and_then(Value::as_str) == Some("input")
            });
            if let Some(req) = menu
                && let (Some(a), Some(hold)) = (
                    req.options
                        .iter()
                        .position(|o| *o == Sel::Action(Action::Attack)),
                    req.options
                        .iter()
                        .position(|o| *o == Sel::Action(Action::Hold)),
                )
                && let Some(hero_id) = record.get("hero").and_then(Value::as_str)
                && let Some(h) = game.heroes.iter().position(|g| g.id == hero_id)
                && minion_next_to(game, st, h as u8)
            {
                let h = h as u8;
                let memos = goa2_bot::Memos::new(game);
                let base = Config {
                    try_upgrades: false,
                    ..Config::production()
                };
                let mk = |seed: &[u8]| {
                    Thumb::for_team_sharing(game, seed, base, memos.clone())
                        .with_style(goa2_bot::Style::default())
                };
                let mut leaf =
                    HybridLeaf::new(mk(b"leaf"), PooledNet::new(Arc::clone(model.pool())));
                let (mut sum, mut n, mut kills, mut redundant) = (0.0, 0.0, 0, 0u32);
                let mut sq = 0.0;
                for sim in 0..sims {
                    let mut vals = [0.0f64; 2];
                    let mut killed = false;
                    let mut victim = None;
                    let mut dies_anyway = false;
                    for (k, &which) in [a, hold].iter().enumerate() {
                        let mut rng = PyRandom::from_magnitude_be(&(1000 + sim).to_be_bytes());
                        let mut world = goa2_bot::determinize(game, st, h, &mut rng).unwrap();
                        world.in_simulation = true;
                        world.events = goa2::domain::wire::Events::on();
                        submit_input(&mut world, req.options[which]).unwrap();
                        process_stack(game, &mut world);
                        let mut thumb = mk(&(2000 + sim).to_be_bytes());
                        let mut log = MoveLog::default();
                        let limits = Limits {
                            max_steps: 20_000,
                            max_rounds: Some(2),
                        };
                        if play(game, &mut world, &mut thumb, limits, &mut log).is_err() {
                            continue;
                        }
                        if k == 1 {
                            // Does the minion the Attack killed die in the Hold world as well?
                            dies_anyway = world.take_events().iter().any(|e| {
                                e.event_type == goa2::domain::wire::EventType::UnitDefeated
                                    && e.target_id == victim
                            });
                        }
                        if k == 0 {
                            // A kill of a minion by this hero before his turn ends.
                            for e in world.take_events() {
                                if e.event_type == goa2::domain::wire::EventType::TurnEnded
                                    && e.actor_id == Some(st.heroes[h as usize].entity)
                                {
                                    break;
                                }
                                if e.event_type == goa2::domain::wire::EventType::UnitDefeated
                                    && e.actor_id == Some(st.heroes[h as usize].entity)
                                    && e.target_id.is_some_and(|t| {
                                        matches!(
                                            world.entities[t as usize].kind,
                                            EntityKind::Minion { .. }
                                        )
                                    })
                                {
                                    killed = true;
                                    victim = e.target_id;
                                }
                            }
                        }
                        vals[k] = if world.winner.is_some() {
                            match goa2_bot::winner_of(&world) {
                                Some(goa2_bot::Winner::Team(t))
                                    if t == game.heroes[h as usize].team =>
                                {
                                    1.0
                                }
                                _ => 0.0,
                            }
                        } else {
                            0.5 * (leaf
                                .value(&LeafAt {
                                    game,
                                    st: &world,
                                    perspective: game.heroes[h as usize].team,
                                    root_viewer: h,
                                    owner: h,
                                    decision: Decision::Input,
                                    styles: None,
                                })
                                .unwrap()
                                + 1.0)
                        };
                    }
                    if killed {
                        kills += 1;
                        redundant += u32::from(dies_anyway);
                        let d = vals[0] - vals[1];
                        sum += d;
                        sq += d * d;
                        n += 1.0;
                    }
                }
                if kills as f64 >= 0.9 * sims as f64 && n > 1.0 {
                    let mean = sum / n;
                    let se = ((sq / n - mean * mean) / (n - 1.0)).max(0.0).sqrt();
                    positions += 1;
                    deltas.push(mean);
                    let zone_at = game.board.lanes[0]
                        .zones
                        .iter()
                        .position(|&z| z == st.battle_zones[0])
                        .unwrap_or(99);
                    // From the hero's own side: 0 is its own base, the last its enemy's.
                    let lane_len = game.board.lanes[0].zones.len();
                    let own = if game.heroes[h as usize].team == goa2::domain::board::Team::Red {
                        zone_at
                    } else {
                        lane_len - 1 - zone_at
                    };
                    by_zone.entry((own, lane_len)).or_default().push(mean);
                    by_redundancy
                        .entry(((redundant as f64 / kills as f64 * 4.0).round() as usize).min(4))
                        .or_default()
                        .push(mean);
                    if mean < 0.0 {
                        negative += 1;
                    }
                    if mean < -2.0 * se {
                        clear_negative += 1;
                    }
                    if mean > 2.0 * se {
                        clear_positive += 1;
                    }
                    println!(
                        "{path} R{}T{} {hero_id}: Attack - Hold {mean:+.3} (se {se:.3}, {kills} of {sims} worlds kill a minion, the victim dies anyway in {redundant})",
                        st.round, st.turn
                    );
                }
            }
            replay::apply(&mut r, record).unwrap();
        }
    }
    for (quarter, v) in &by_redundancy {
        let m = v.iter().sum::<f64>() / v.len() as f64;
        println!(
            "REDUNDANT {}% of the worlds (the minion dies anyway in the Hold world): {} positions, mean {m:+.3}, negative {}",
            quarter * 25,
            v.len(),
            v.iter().filter(|x| **x < 0.0).count()
        );
    }
    for ((own, len), v) in &by_zone {
        let m = v.iter().sum::<f64>() / v.len() as f64;
        println!(
            "ZONE {own} of {len} (0 = the hero's own base): {} positions, mean {m:+.3}, negative {}",
            v.len(),
            v.iter().filter(|x| **x < 0.0).count()
        );
    }
    let n = deltas.len() as f64;
    let mean = deltas.iter().sum::<f64>() / n;
    println!(
        "SUMMARY {positions} positions: mean (Attack - Hold) {mean:+.4}; negative {negative}; clearly negative (< -2 se) {clear_negative}; clearly positive (> 2 se) {clear_positive}"
    );
}
