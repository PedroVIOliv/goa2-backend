//! What the search's simulation does after an option of one request, option by option: the world is drawn
//! (`determinize`), the option is applied, the rule of thumb plays everyone for two rounds (the search's
//! continuation) and the hybrid leaf scores the stable position it reaches. For each option it prints the
//! mean score and the means of what the leaf's position holds (lives, waves, the battle zone, minions on
//! the board per team, gold, levels), and with `TRACE=<option index>` the events of one simulation.
//! Diagnosis of the minion kill valued under a Hold (docs/pesquisa/blunder-notebook.md).
//!
//! usage: death_probe <replay.jsonl[.gz]> <hero_id> <round> <turn> <model spec> [simulations (200)]
//!                    [kind#n (ChooseAction#0)]
//! Environment: `STYLE` (JSON of knobs, as in `r1t1_probe`), `ROUNDS` (the continuation's rounds, 2),
//! `STATE=1` prints the position of the request, `TRACE=i` prints the events of simulation 0 after
//! option `i`, `AGG=1` adds up the events per kind (the turn labels past the first turn are approximate),
//! `NOLEAF=1` skips the network (the position is still summed up), `ONLY=0,2` runs those options only,
//! `PLAYOUT=1` plays the rule of thumb to the end of the game and prints the win rate, `REAL=1` turns
//! `in_simulation` off, `MAGIC="q,r;q,r"` removes the unit on each hex before the option, `SYMM=1` also
//! scores the leaf from an enemy hero's view (the two should add up to about 1), `POKE=zone:<i>,wave:<n>`
//! changes the battle zone or the wave counter the network sees.
use goa2::domain::board::{Board, MinionType};
use goa2::domain::state::{EntityKind, Game, State};
use goa2::engine::replay;
use goa2::engine::session::GameOptions;
use goa2::engine::{process_stack, submit_input};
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

/// What a position holds, seen from team `us`.
#[derive(Default, Clone, Debug)]
struct Sum {
    n: f64,
    value: f64,
    round: f64,
    lives: [f64; 2],
    wave: f64,
    zone: f64,
    mz: [f64; 2],
    minions: [f64; 2],
    gold: [f64; 2],
    levels: [f64; 2],
    dead_heroes: [f64; 2],
}

type Agg = std::collections::BTreeMap<String, (f64, f64)>;

/// One event as a key: its type, whose team did it, to what, and the reason; with the amount if it has one.
fn bucket(game: &Game, st: &State, e: &goa2::domain::wire::GameEvent, turn: &str, into: &mut Agg) {
    let who = |x: Option<u16>| -> String {
        x.map_or("-".into(), |id| match st.entities[id as usize].kind {
            EntityKind::Hero(h) => game.heroes[h as usize].id.clone(),
            EntityKind::Minion { team, kind, .. } => format!("{kind:?}:{team:?}"),
            other => format!("{:?}", std::mem::discriminant(&other)),
        })
    };
    let mut reason = String::new();
    let mut amount = 1.0;
    for (k, v) in &e.metadata {
        if *k == "reason" || *k == "outcome" || *k == "team" {
            reason += &format!(" {v:?}");
        }
        if (*k == "amount" || *k == "change")
            && let goa2::domain::wire::Meta::V(goa2::domain::wire::V::Int(n)) = v
        {
            amount = f64::from(*n);
        }
    }
    let key = format!(
        "{turn} {:?} {} -> {}{}",
        e.event_type,
        who(e.actor_id),
        who(e.target_id),
        reason
    );
    let slot = into.entry(key).or_default();
    slot.0 += 1.0;
    slot.1 += amount;
}

fn zone_name(game: &Game, st: &State, lane: usize) -> String {
    game.board.zones[st.battle_zones[lane] as usize].id.clone()
}

fn describe(game: &Game, st: &State, us: usize) -> String {
    let mut out = format!(
        "lane {:?}\nround {} turn {} phase {:?} lives {:?} waves {:?} battle zone {:?}\n",
        game.board.lanes[0]
            .zones
            .iter()
            .map(|&z| game.board.zones[z as usize].id.clone())
            .collect::<Vec<_>>(),
        st.round,
        st.turn,
        st.phase,
        st.lives,
        st.waves,
        (0..st.battle_zones.len())
            .map(|l| zone_name(game, st, l))
            .collect::<Vec<_>>()
    );
    for (i, g) in game.heroes.iter().enumerate() {
        let h = &st.heroes[i];
        let at = st.hero_pos(i as u8).map(|t| {
            let tile = game.board.tile(t);
            let zone = tile.zone.map(|z| game.board.zones[z as usize].id.clone());
            format!("({},{}) {:?}", tile.hex.q, tile.hex.r, zone)
        });
        out += &format!(
            "  {} {:?} lvl {} gold {} at {:?} current {:?} played {:?} hand {:?}\n",
            g.id,
            g.team,
            h.level,
            h.gold,
            at,
            h.current.map(|c| game.cards[c as usize].id.as_str()),
            h.played
                .iter()
                .map(|c| c.map(|c| game.cards[c as usize].id.as_str()))
                .collect::<Vec<_>>(),
            h.hand
                .iter()
                .map(|&c| game.cards[c as usize].id.as_str())
                .collect::<Vec<_>>()
        );
    }
    let zone = st.battle_zones[0];
    for (team, list) in st.minions.iter().enumerate() {
        let mut here = Vec::new();
        let mut off = 0;
        for &m in list {
            let EntityKind::Minion { kind, lane, .. } = st.entities[m as usize].kind else {
                continue;
            };
            match st.pos[m as usize] {
                Some(t) => {
                    let tile = game.board.tile(t);
                    let z = tile.zone;
                    here.push(format!(
                        "{}{}({},{}){}",
                        if kind == MinionType::Heavy { "H" } else { "m" },
                        lane,
                        tile.hex.q,
                        tile.hex.r,
                        if z == Some(zone) { "*" } else { "" }
                    ));
                }
                None => off += 1,
            }
        }
        out += &format!(
            "  minions of team {} ({}): on board {:?}, off board {}\n",
            team,
            if team == us { "ours" } else { "theirs" },
            here,
            off
        );
    }
    out
}

fn tally(game: &Game, st: &State, us: usize, value: f64, into: &mut Sum) {
    into.n += 1.0;
    into.value += value;
    into.round += f64::from(st.round);
    for t in 0..2 {
        let side = if t == 0 { us } else { 1 - us };
        into.lives[t] += f64::from(st.lives[side]);
        for (i, g) in game.heroes.iter().enumerate() {
            if g.team.index() == side {
                into.gold[t] += f64::from(st.heroes[i].gold);
                into.levels[t] += f64::from(st.heroes[i].level);
                if st.hero_pos(i as u8).is_none() {
                    into.dead_heroes[t] += 1.0;
                }
            }
        }
        for &m in &st.minions[side] {
            if st.pos[m as usize].is_none() {
                continue;
            }
            let w = if matches!(
                st.entities[m as usize].kind,
                EntityKind::Minion {
                    kind: MinionType::Heavy,
                    ..
                }
            ) {
                2.0
            } else {
                1.0
            };
            into.minions[t] += w;
            if game
                .board
                .tile(st.pos[m as usize].unwrap())
                .zone
                .is_some_and(|z| z == st.battle_zones[0])
            {
                into.mz[t] += w;
            }
        }
    }
    into.wave += f64::from(st.waves[0]);
    // The battle zone's place on the lane: 0 at the red throne, the last zone at the blue one.
    let lane = &game.board.lanes[0].zones;
    into.zone += lane
        .iter()
        .position(|&z| z == st.battle_zones[0])
        .map_or(-1.0, |p| p as f64);
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (path, hero_id) = (&args[1], args[2].as_str());
    let (round, turn): (u16, u8) = (args[3].parse().unwrap(), args[4].parse().unwrap());
    let spec = &args[5];
    let sims: u64 = args.get(6).map_or(200, |s| s.parse().unwrap());
    let kind_text = args.get(7).map_or("ChooseAction", String::as_str);
    let (kind_name, nth) = kind_text
        .split_once('#')
        .map_or((kind_text, 0usize), |(k, n)| (k, n.parse().unwrap()));
    let rounds: u16 = std::env::var("ROUNDS").map_or(2, |s| s.parse().unwrap());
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
            && record.get("type").and_then(Value::as_str) == Some("input")
            && st
                .request
                .as_ref()
                .is_some_and(|q| format!("{:?}", q.kind) == kind_name);
        if here && seen < nth {
            seen += 1;
        } else if here {
            let request = st.request.as_ref().unwrap();
            let game = r.game.clone();
            let us = game.heroes[h as usize].team.index();
            println!("options {:?} | recorded {record}", request.options);
            if std::env::var("STATE").is_ok() {
                print!("{}", describe(&game, st, us));
            }
            let model = Arc::new(HybridModel::load(spec, None).unwrap());
            let memos = goa2_bot::Memos::new(&game);
            let base = Config {
                try_upgrades: false,
                ..Config::production()
            };
            let mk = |seed: &[u8]| {
                Thumb::for_team_sharing(&game, seed, base, memos.clone()).with_style(style)
            };
            let mut leaf = HybridLeaf::new(mk(b"leaf"), PooledNet::new(Arc::clone(model.pool())));
            let trace: Option<usize> = std::env::var("TRACE").ok().map(|s| s.parse().unwrap());
            let only: Option<Vec<usize>> = std::env::var("ONLY")
                .ok()
                .map(|s| s.split(',').map(|x| x.parse().unwrap()).collect());
            let playout = std::env::var("PLAYOUT").is_ok();
            for (oi, option) in request.options.iter().enumerate() {
                if only.as_ref().is_some_and(|o| !o.contains(&oi)) {
                    continue;
                }
                let mut symm = 0.0;
                let mut wins = 0.0;
                let mut games_len = 0.0;
                let mut sum = Sum::default();
                let mut agg = Agg::new();
                let aggregate = std::env::var("AGG").is_ok();
                for sim in 0..sims {
                    let mut rng = PyRandom::from_magnitude_be(&(1000 + sim).to_be_bytes());
                    let mut world = goa2_bot::determinize(&game, st, h, &mut rng).unwrap();
                    world.in_simulation = std::env::var("REAL").is_err();
                    let tracing = trace == Some(oi) && sim == 0;
                    if tracing || aggregate {
                        world.events = goa2::domain::wire::Events::on();
                    }
                    // MAGIC=q,r;q,r: the unit on each hex vanishes before the option (a minion that dies for
                    // free: no kill, no coins, nobody spends a card on it).
                    if let Ok(list) = std::env::var("MAGIC") {
                        for hex in list.split(';') {
                            let (q, r) = hex.split_once(',').unwrap();
                            let hex = goa2::domain::board::Hex {
                                q: q.parse().unwrap(),
                                r: r.parse().unwrap(),
                            };
                            let tile = game.board.tile_at(hex).unwrap();
                            if let Some(e) = world.occupant[tile as usize] {
                                world.remove(e);
                            }
                        }
                    }
                    submit_input(&mut world, *option).unwrap();
                    process_stack(&game, &mut world);
                    let mut thumb = mk(&(2000 + sim).to_be_bytes());
                    let mut log = MoveLog::default();
                    let limits = Limits {
                        max_steps: 20_000,
                        max_rounds: if playout { None } else { Some(rounds) },
                    };
                    let outcome = play(&game, &mut world, &mut thumb, limits, &mut log).unwrap();
                    if aggregate {
                        // The turn of an event, counted by the TurnEnded events (one per hero per turn).
                        let (mut r, mut t, mut ended) = (round, turn, 0);
                        for e in world.take_events() {
                            bucket(&game, &world, &e, &format!("R{r}T{t}"), &mut agg);
                            if e.event_type == goa2::domain::wire::EventType::TurnEnded {
                                ended += 1;
                                if ended % game.heroes.len() == 0 {
                                    t += 1;
                                    if t > 4 {
                                        t = 1;
                                        r += 1;
                                    }
                                }
                            }
                        }
                    }
                    if tracing {
                        for e in world.take_events() {
                            let name = |x: Option<u16>| {
                                x.map(|id| match world.entities[id as usize].kind {
                                    EntityKind::Hero(h) => game.heroes[h as usize].id.clone(),
                                    EntityKind::Minion { team, kind, .. } => {
                                        format!("{team:?}-{kind:?}-minion#{id}")
                                    }
                                    other => format!("{other:?}#{id}"),
                                })
                            };
                            println!(
                                "   event {:?} actor {:?} target {:?} {:?}",
                                e.event_type,
                                name(e.actor_id),
                                name(e.target_id),
                                e.metadata
                            );
                        }
                        println!("   outcome {outcome:?}");
                        print!("{}", describe(&game, &world, us));
                    }
                    if playout {
                        let won = match goa2_bot::winner_of(&world) {
                            Some(goa2_bot::Winner::Team(t)) => t.index() == us,
                            _ => false,
                        };
                        wins += if won { 1.0 } else { 0.0 };
                        games_len += f64::from(world.round);
                    }
                    // POKE=zone:<index on the lane>,wave:<n>: the network sees the lane token changed (and
                    // nothing else), to read what it makes of the front and of the wave counter.
                    if let Ok(poke) = std::env::var("POKE") {
                        for part in poke.split(',') {
                            match part.split_once(':') {
                                Some(("zone", i)) => {
                                    let z = game.board.lanes[0].zones[i.parse::<usize>().unwrap()];
                                    std::sync::Arc::make_mut(&mut world.battle_zones)[0] = z;
                                }
                                Some(("wave", n)) => {
                                    std::sync::Arc::make_mut(&mut world.waves)[0] =
                                        n.parse().unwrap();
                                }
                                _ => panic!("POKE: zone:<i> or wave:<n>"),
                            }
                        }
                    }
                    let value =
                        if playout || std::env::var("NOLEAF").is_ok() || world.winner.is_some() {
                            0.0
                        } else {
                            leaf.value(&LeafAt {
                                game: &game,
                                st: &world,
                                perspective: game.heroes[h as usize].team,
                                root_viewer: h,
                                owner: h,
                                decision: Decision::Input,
                                styles: None,
                            })
                            .unwrap()
                        };
                    if std::env::var("SYMM").is_ok() && !playout && world.winner.is_none() {
                        // The same position seen by an enemy hero: the two values should add to about 1.
                        let other = game
                            .heroes
                            .iter()
                            .position(|g| g.team != game.heroes[h as usize].team)
                            .unwrap() as u8;
                        let v2 = leaf
                            .value(&LeafAt {
                                game: &game,
                                st: &world,
                                perspective: game.heroes[other as usize].team,
                                root_viewer: other,
                                owner: other,
                                decision: Decision::Input,
                                styles: None,
                            })
                            .unwrap();
                        symm += 0.5 * (value + 1.0) + 0.5 * (v2 + 1.0);
                    }
                    tally(&game, &world, us, 0.5 * (value + 1.0), &mut sum);
                }
                let n = sum.n;
                if std::env::var("SYMM").is_ok() {
                    println!(
                        "SYMM {:?}: mean of V(us) + V(them) over the same positions {:.4}",
                        option,
                        symm / n
                    );
                }
                if playout {
                    println!(
                        "PLAYOUT {:?}: our team wins {:.4} of {} thumb games to the end (mean last round {:.2})",
                        option,
                        wins / n,
                        n,
                        games_len / n
                    );
                    continue;
                }
                if aggregate {
                    for (k, (count, amount)) in &agg {
                        println!(
                            "AGG {oi} {k} | per sim {:.3} amount {:.3}",
                            count / n,
                            amount / n
                        );
                    }
                }
                println!(
                    "{:?}: mean {:.4} | round {:.2} | lives us {:.2} them {:.2} | wave {:.2} zone idx {:.2} | battle-zone minions us {:.2} them {:.2} | minions on board us {:.2} them {:.2} | gold us {:.2} them {:.2} | levels us {:.2} them {:.2} | heroes off board us {:.2} them {:.2}",
                    option,
                    sum.value / n,
                    sum.round / n,
                    sum.lives[0] / n,
                    sum.lives[1] / n,
                    sum.wave / n,
                    sum.zone / n,
                    sum.mz[0] / n,
                    sum.mz[1] / n,
                    sum.minions[0] / n,
                    sum.minions[1] / n,
                    sum.gold[0] / n,
                    sum.gold[1] / n,
                    sum.levels[0] / n,
                    sum.levels[1] / n,
                    sum.dead_heroes[0] / n,
                    sum.dead_heroes[1] / n,
                );
            }
            return;
        }
        replay::apply(&mut r, record).unwrap();
    }
    println!("decision not found");
}
