//! Re-reads the lock's lines on real positions: replays recorded live games and, at each decision of
//! any hero (a request with a choice, or a planning), runs the live search once on it and writes, per
//! root option, its own statistics and its best line read two ways, with the lock's pick under three
//! readings (the means, the old line, the next step's). Survey for the notebook's "the line is read only when it is the next step of the action"
//! (docs/pesquisa/blunder-notebook.md); the readings are `lock`'s, the tree is the same under all of them.
//!
//! usage: line_survey <model spec> <iterations> <shard>/<shards> <out.jsonl> <replay.jsonl[.gz]>...
//! One worker, `SearchConfig::classic` with the lock, the network as the leaf, as the r1t1 probe.
//! `LINE_ONLY=<file>` (lines `game at`, as the rows say) searches only those decisions. One JSON line
//! per decision searched:
//! `{game, at, round, turn, hero, kind, legal, priors, defense, pass, picks: {flat, any, next}, options}`
//! with, per option, `own`, `any` and `next` as `[visits, total, total_sq]` or null (`any`: the most
//! visited child with `MIN_VISITS`, whatever it is; `next`: the same when the child is the next step of
//! the action in every world).
use goa2::domain::board::Board;
use goa2::engine::phases::planning_open_for_second_card;
use goa2::engine::replay;
use goa2::engine::session::GameOptions;
use goa2::engine::{Player, ReqKind};
use goa2_bot::search::lock::{self, Stat};
use goa2_bot::search::{
    HybridLeaf, Key, PooledNet, SearchBot, SearchBotConfig, SearchConfig, hand_keys, request_keys,
};
use goa2_bot::{Ask, Config, Memos, Thumb};
use goa2_server::model::HybridModel;
use serde_json::{Value, json};
use std::io::{Read, Write};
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

fn triple(s: Option<Stat>) -> Value {
    s.map_or(Value::Null, |s| json!([s.visits, s.total, s.total_sq]))
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let spec = &args[1];
    let iterations: u32 = args[2].parse().unwrap();
    let (shard, shards) = args[3].split_once('/').unwrap();
    let (shard, shards): (usize, usize) = (shard.parse().unwrap(), shards.parse().unwrap());
    let mut out = std::fs::File::create(&args[4]).unwrap();
    let model = Arc::new(HybridModel::load(spec, None).unwrap());
    let heroes = goa2::data::heroes().unwrap();
    // `LINE_ONLY=<file>`: only the decisions listed in it, one `game at` per line (the `game` and `at` of an
    // earlier survey's rows); the others are still counted, so each decision keeps its seed.
    let only: Option<Vec<(String, usize)>> = std::env::var("LINE_ONLY").ok().map(|path| {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .filter_map(|l| {
                let (game, at) = l.split_once(' ')?;
                Some((game.to_string(), at.parse().ok()?))
            })
            .collect()
    });
    let mut counter = 0usize;
    for path in &args[5..] {
        let game_id = std::path::Path::new(path)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .split('.')
            .next()
            .unwrap()
            .to_string();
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
        let decisions: Vec<Value> = records
            .iter()
            .filter(|x| replay::is_decision(x))
            .cloned()
            .collect();
        let order = replay::effective_indices(&decisions, decisions.len()).unwrap();
        for &i in &order {
            let record = &decisions[i];
            let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
            let hero_id = record.get("hero").and_then(Value::as_str);
            let h = hero_id.and_then(|id| r.game.heroes.iter().position(|g| g.id == id));
            let searchable = match (kind, h) {
                ("commit", Some(_)) => true,
                ("input", Some(_)) => r.st.request.as_ref().is_some_and(|q| {
                    q.options.len() > 1 && q.kind != ReqKind::UpgradePhase && !q.forced
                }),
                _ => false,
            };
            if searchable {
                counter += 1;
                let listed = only
                    .as_ref()
                    .is_none_or(|l| l.contains(&(game_id.clone(), i)));
                if counter % shards == shard && listed {
                    let h = h.unwrap() as u8;
                    let game = r.game.clone();
                    let st = &r.st;
                    let memos = Memos::new(&game);
                    let magnitude = (1000 + counter as u64).to_be_bytes();
                    let base = Config {
                        try_upgrades: false,
                        ..Config::production()
                    };
                    let mk =
                        |c: Config| Thumb::for_team_sharing(&game, &magnitude, c, memos.clone());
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
                    let owned = [h];
                    let mut legal = Vec::new();
                    let (defense, label) = if kind == "commit" {
                        let hand = &st.heroes[h as usize].hand;
                        hand_keys(
                            hand,
                            planning_open_for_second_card(&game, st, h),
                            &mut legal,
                        );
                        let _ = bot.decide_plan(&game, st, h);
                        (false, "Plan".to_string())
                    } else {
                        let req = st.request.as_ref().unwrap();
                        request_keys(req, &mut legal);
                        let ask = Ask {
                            request: req,
                            owned: &owned,
                            owner: h,
                        };
                        let _ = bot.decide_answer(&game, st, &ask);
                        (
                            req.kind == ReqKind::SelectCardOrPass,
                            format!(
                                "{:?}{}",
                                req.kind,
                                if matches!(req.player, Player::Hero(_)) {
                                    ""
                                } else {
                                    "(team)"
                                }
                            ),
                        )
                    };
                    let detail = bot.root_detail();
                    let priors = bot.root_priors().to_vec();
                    if !priors.is_empty() && legal.len() > 1 {
                        let mut stats: Vec<Option<Stat>> = vec![None; legal.len()];
                        let mut any: Vec<Option<Stat>> = vec![None; legal.len()];
                        let mut next: Vec<Option<Stat>> = vec![None; legal.len()];
                        for b in &detail {
                            let Some(at) = legal.iter().position(|k| *k == b.key) else {
                                continue;
                            };
                            stats[at] = Some(b.stat);
                            let below: Vec<Stat> = b.below.iter().map(|(_, s)| *s).collect();
                            any[at] = lock::line(below.iter().copied());
                            if b.next_step {
                                next[at] = any[at];
                            }
                        }
                        let pass = legal.iter().position(|k| k.is_pass());
                        let z = goa2_bot::search::PROD_EVIDENCE_Z;
                        let pick = |lines: &[Option<Stat>]| {
                            lock::choose(&stats, lines, &priors, z, defense, pass)
                        };
                        let options: Vec<Value> = legal
                            .iter()
                            .enumerate()
                            .map(|(at, k)| {
                                json!({
                                    "key": match k {
                                        Key::Card(c) => game.cards[*c as usize].id.clone(),
                                        other => format!("{other:?}"),
                                    },
                                    "own": triple(stats[at]),
                                    "any": triple(any[at]),
                                    "next": triple(next[at]),
                                })
                            })
                            .collect();
                        let line = json!({
                            "game": game_id,
                            "at": i,
                            "round": st.round,
                            "turn": st.turn,
                            "hero": game.heroes[h as usize].id,
                            "kind": label,
                            "legal": legal.len(),
                            "priors": priors,
                            "defense": defense,
                            "pass": pass,
                            "picks": {
                                "flat": pick(&[]),
                                "any": pick(&any),
                                "next": pick(&next),
                            },
                            "options": options,
                        });
                        writeln!(out, "{line}").unwrap();
                    }
                }
            }
            replay::apply(&mut r, record).unwrap();
        }
        eprintln!("{game_id} done ({counter} searchable decisions so far)");
    }
}
