//! Redoing the game from the log (`engine::replay`): what the server stores and what restart and
//! rewind redo.
//!
//! Plays games through the session exactly like the server (each accepted move becomes a record, with the
//! round and turn from **before**), redoes the log and checks: the state (the Python recorder's summary)
//! and the open request, **with the same `request_id`**, at several points. It does not check against
//! Python: that is for the crossed log (`tools/servidor/`).

use goa2::data::{HeroDef, heroes};
use goa2::domain::board::Board;
use goa2::domain::state::{Game, GameType, Phase, State, digest};
use goa2::domain::wire::selection_json;
use goa2::engine::replay::{
    BotSeats, ReplayError, Replayed, Setup, build, build_tracking, count_rewinds,
    effective_indices, restore, restore_tracking, rewind, rewind_tracking, seat_mask,
};
use goa2::engine::session::GameOptions;
use goa2::engine::{Player, ReqKind, Sel};
use serde_json::{Value, json};

fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn setup(red: &[&str], blue: &[&str], seed: u128) -> Setup {
    Setup {
        map: "forgotten_island".into(),
        red: red.iter().map(|s| s.to_string()).collect(),
        blue: blue.iter().map(|s| s.to_string()).collect(),
        game_type: GameType::Quick,
        cheats: false,
        seed,
        tie_breaker: None,
        rules_version: 11,
        time_control: None,
    }
}

fn board() -> Board {
    Board::builtin("forgotten_island").unwrap()
}

const OPTIONS: GameOptions = GameOptions { undo: true };

/// Who answers and what they answer, for the request's `pick` option (the same calculation as `rollback.rs`).
fn answer(game: &Game, st: &State, pick: usize) -> (u8, Value) {
    let request = st.request.as_ref().unwrap();
    let option = request.options.get(pick).copied();
    let selection = match option {
        Some(Sel::Card(c)) if request.kind == ReqKind::UpgradePhase => {
            let owner = game.card_owner(c).unwrap();
            json!({"hero_id": game.heroes[owner as usize].id, "card_id": game.cards[c as usize].id})
        }
        Some(o) => selection_json(game, st, &o),
        None => json!("SKIP"),
    };
    let hero = match (request.player, option) {
        (Player::Hero(h), _) => h,
        (_, Some(Sel::Entity(e))) if st.hero_of(e).is_some() => st.hero_of(e).unwrap(),
        (_, Some(Sel::Card(c))) => game.card_owner(c).unwrap_or(0),
        (Player::Team(t), _) => game.heroes.iter().position(|h| h.team == t).unwrap() as u8,
        _ => 0,
    };
    (hero, selection)
}

/// What is checked of a game: the state and the open request (with the `request_id`).
fn look(r: &Replayed) -> (Value, Option<Value>) {
    (
        digest(&r.game, &r.st),
        r.session.input_request(&r.game, &r.st),
    )
}

/// A live game that writes the log like the server.
struct Table {
    rep: Replayed,
    records: Vec<Value>,
    /// The state and the open request after each decision `k` (0 is the start).
    seen: Vec<(Value, Option<Value>)>,
    salt: u64,
}

impl Table {
    fn new(setup: &Setup, heroes: &[HeroDef], salt: u64) -> Table {
        let rep = build(setup, board(), heroes, OPTIONS, 0).unwrap();
        let seen = vec![look(&rep)];
        Table {
            rep,
            records: Vec::new(),
            seen,
            salt,
        }
    }

    /// Continues a redone game: the log and the state go on from where they are.
    fn resume(rep: Replayed, records: Vec<Value>, salt: u64) -> Table {
        let seen = vec![look(&rep)];
        Table {
            rep,
            records,
            seen,
            salt,
        }
    }

    fn push(&mut self, kind: &str, hero: u8, round: u16, turn: u8, extra: Value) {
        let mut record = json!({
            "type": kind, "r": round, "t": turn,
            "hero": self.rep.game.heroes[hero as usize].id,
        });
        if let (Some(map), Value::Object(more)) = (record.as_object_mut(), extra) {
            map.extend(more);
        }
        self.records.push(record);
        self.seen.push(look(&self.rep));
    }

    /// One decision. `false` with the game over.
    fn step(&mut self) -> bool {
        if self.rep.st.phase == Phase::GameOver {
            return false;
        }
        let (round, turn) = (self.rep.st.round, self.rep.st.turn);
        let n = self.records.len() as u64;
        let Replayed { game, st, session } = &mut self.rep;
        if st.phase == Phase::Planning {
            let hero = (0..st.heroes.len() as u8)
                .find(|h| !st.pending_inputs.iter().any(|(p, _)| p == h))
                .unwrap();
            let hand: Vec<String> = st.heroes[hero as usize]
                .hand
                .iter()
                .map(|c| game.cards[*c as usize].id.clone())
                .collect();
            if hand.is_empty() {
                session.pass_turn(game, st, hero).unwrap();
                self.push("pass", hero, round, turn, json!({}));
            } else {
                let at = fnv(&format!("{hand:?}{round}{turn}{}", self.salt)) as usize % hand.len();
                session.commit_card(game, st, hero, &hand[at]).unwrap();
                let card = hand[at].clone();
                self.push("commit", hero, round, turn, json!({"card": card}));
            }
            return true;
        }
        let request = st.request.as_ref().unwrap();
        let (can_rollback, player) = (request.can_rollback, request.player);
        let count = request.options.len() + usize::from(request.can_skip);
        // From time to time it undoes, and from time to time a resolution choice becomes automatic
        // (as the clock and the bots do): the log must repeat both things.
        if can_rollback && n % 5 == 3 {
            let Player::Hero(hero) = player else {
                panic!("the undo belongs to the turn's owner");
            };
            session.rollback(game, st, hero).unwrap();
            self.push("rollback", hero, round, turn, json!({}));
            return true;
        }
        let automatic = st.phase == Phase::Resolution && n % 11 == 4;
        let request_json = session.input_request(game, st).unwrap();
        let key = format!("{}{round}{turn}{}", request_json["prompt"], self.salt);
        let (hero, selection) = answer(game, st, fnv(&key) as usize % count);
        if automatic {
            session.freeze_rollback(st);
        }
        let id = request_json["request_id"].as_str().unwrap();
        session
            .submit(game, st, hero, id, &selection)
            .unwrap_or_else(|e| panic!("answer refused ({e}): {selection}"));
        let extra = if automatic {
            json!({"sel": selection, "automatic": true})
        } else {
            json!({"sel": selection})
        };
        self.push("input", hero, round, turn, extra);
        true
    }

    fn play(&mut self, steps: usize) {
        for _ in 0..steps {
            if !self.step() {
                break;
            }
        }
    }
}

fn catalog() -> Vec<HeroDef> {
    heroes().unwrap()
}

/// Redoes the log (whole or a piece of it) like the first access after a restart.
fn restored(setup: &Setup, records: &[Value], catalog: &[HeroDef]) -> Replayed {
    restore(setup, records, board(), catalog, OPTIONS)
        .unwrap_or_else(|e| panic!("log that cannot be redone: {e}"))
}

#[test]
fn a_128_bit_seed_survives_the_header() {
    // More than `u64` and more than `Value`'s `f64`: only reading by type gives the exact number.
    let seed: u128 = (1 << 127) + 0x1234_5678_9abc_def0_1357_9bdf_0246_8ace;
    let line = format!(
        r#"{{"v":1,"type":"setup","game_id":"x","map":"forgotten_island","red":["Arien"],"blue":["Brogan"],"game_type":"LONG","cheats":false,"seed":{seed},"tie_breaker_team":null,"player_names":{{}},"rules_version":11,"time_control":null,"engine":"t","created_at":1.5,"ts":1.5}}"#
    );
    let parsed = Setup::parse(&line).unwrap();
    assert_eq!(parsed.seed, seed);
    assert_eq!(parsed.game_type, GameType::Long);
    assert_eq!(parsed.rules_version, 11);
    assert!(parsed.time_control.is_none());
    // What the server writes is read back the same (the writing is the server's; here, the number's
    // `to_string`, which is what Python writes).
    assert_eq!(seed.to_string().parse::<u128>().unwrap(), seed);
}

#[test]
fn headers_that_are_unusable_say_why() {
    let base = |extra: &str| {
        format!(
            r#"{{"type":"setup","map":"forgotten_island","red":["Arien"],"blue":["Brogan"],"seed":7{extra}}}"#
        )
    };
    // Without `rules_version` it is a game from before versioning (version 0).
    let old = Setup::parse(&base("")).unwrap();
    assert_eq!(old.rules_version, 0);
    // Replayed under its own version: the game carries it for the rules to read.
    assert_eq!(
        build(&old, board(), &catalog(), OPTIONS, 0)
            .unwrap()
            .game
            .rules_version,
        0
    );
    let current = goa2::engine::replay::RULES_VERSION;
    for version in 0..=current {
        let line = base(&format!(r#","rules_version":{version}"#));
        let replayed = build(
            &Setup::parse(&line).unwrap(),
            board(),
            &catalog(),
            OPTIONS,
            0,
        );
        assert_eq!(u32::from(replayed.unwrap().game.rules_version), version);
    }
    // A version above the current one: refused, with the version in the text.
    let next = current + 1;
    let newer = Setup::parse(&base(&format!(r#","rules_version":{next}"#))).unwrap();
    let r = build(&newer, board(), &catalog(), OPTIONS, 0)
        .err()
        .unwrap();
    assert_eq!(r, ReplayError::Rules(next));
    assert!(r.to_string().contains(&format!("rules version {next}")));
    // A new game is created under the current version.
    let (game, _) = goa2::domain::state::create_game(
        board(),
        &catalog(),
        &["Arien"],
        &["Brogan"],
        GameType::Quick,
        7,
    )
    .unwrap();
    assert_eq!(u32::from(game.rules_version), current);
    // Clock: a header with a valid `time_control` is redone (the clock lives on the server); one
    // that does not validate is an unusable header.
    let timed = Setup::parse(&base(
        r#","rules_version":11,"time_control":{"planning_allowance_seconds":30,"resolution_allowance_seconds":20,"response_grant_seconds":10,"initial_time_bank_seconds":60,"time_bank_increment_seconds":5,"max_time_bank_seconds":120,"upgrade_allowance_seconds":30}"#,
    ))
    .unwrap();
    assert!(timed.time_control.is_some());
    assert!(build(&timed, board(), &catalog(), OPTIONS, 0).is_ok());
    assert!(matches!(
        Setup::parse(&base(r#","rules_version":11,"time_control":{"x":1}"#)),
        Err(ReplayError::Setup(_))
    ));
    // It is not a header, and a seed as text.
    assert!(Setup::parse(r#"{"type":"commit"}"#).is_err());
    assert!(Setup::parse(&base("").replace("7", "\"abc\"")).is_err());
    assert!(Setup::parse("this is not json").is_err());
    // A hero the server does not play.
    let mut unknown = Setup::parse(&base(r#","rules_version":11"#)).unwrap();
    unknown.red = vec!["Cordelia".into()];
    assert!(matches!(
        build(&unknown, board(), &catalog(), OPTIONS, 0),
        Err(ReplayError::Unsupported(_))
    ));
}

#[test]
fn rewinds_move_the_cursor_and_never_cut_the_log() {
    let rec = |kind: &str| json!({"type": kind, "r": 1, "t": 1, "hero": "hero_arien"});
    let rw = |to: usize| json!({"type": "ov_rewind", "to": to, "hero": "hero_arien"});
    // 0 1 2 3 [4: goes back to 2] 5 6 [7: goes back to 5] 8
    let log: Vec<Value> = vec![
        rec("commit"),
        rec("input"),
        rec("input"),
        rec("input"),
        rw(2),
        rec("input"),
        rec("input"),
        rw(5),
        rec("input"),
    ];
    // Before any rewind: everything counts.
    assert_eq!(effective_indices(&log, 4).unwrap(), [0, 1, 2, 3]);
    // After the first (`to = 2`: before record 2): 2 and 3 are left behind.
    assert_eq!(effective_indices(&log, 7).unwrap(), [0, 1, 5, 6]);
    // The second goes back before record 5, which is the first after the first rewind: only
    // what held there remains (`[0, 1]`), and it continues at 8.
    assert_eq!(effective_indices(&log, 9).unwrap(), [0, 1, 8]);
    // Target inside the already redone stretch.
    assert_eq!(effective_indices(&log, 6).unwrap(), [0, 1, 5]);
    assert_eq!(effective_indices(&log, 0).unwrap(), Vec::<usize>::new());
    assert_eq!(count_rewinds(&log), 2);
    // Out of the log, and a rewind that points forward (never happens, and infinite recursion in Python).
    assert!(effective_indices(&log, 10).is_err());
    let forward = vec![rec("commit"), rw(5)];
    assert!(effective_indices(&forward, 2).is_err());
}

#[test]
fn a_long_chain_of_rewinds_does_not_overflow_the_stack() {
    let mut log: Vec<Value> = vec![json!({"type": "input"})];
    for _ in 0..60_000 {
        // Each rewind goes back to the start of the log: the dependency chain is the size of the log.
        let to = log.len();
        log.push(json!({"type": "ov_rewind", "to": to}));
    }
    assert_eq!(effective_indices(&log, log.len()).unwrap(), [0]);
}

#[test]
fn a_restart_gives_back_the_same_game_and_the_same_open_request() {
    let catalog = catalog();
    for (red, blue) in [
        (&["Arien"][..], &["Brogan"][..]),
        (&["Rowenna"], &["Misa"]),
        (&["Arien", "Rowenna"], &["Brogan", "Misa"]),
    ] {
        for seed in 1..=3u128 {
            let setup = setup(red, blue, seed);
            let mut table = Table::new(&setup, &catalog, seed as u64);
            let mut checked = 0;
            while table.step() {
                let k = table.records.len();
                // Each decision up to 40 and then one in every 53: the log cut at `k` records
                // must give the game of `k` decisions, with the same request and the same id.
                if k <= 40 || k.is_multiple_of(53) {
                    let back = restored(&setup, &table.records[..k], &catalog);
                    assert_eq!(
                        look(&back),
                        table.seen[k],
                        "{red:?} x {blue:?} seed {seed}, {k}"
                    );
                    checked += 1;
                }
            }
            assert!(checked > 40);
            assert!(table.records.iter().any(|r| r["type"] == "rollback"));
            assert!(table.records.iter().any(|r| r["automatic"] == true));
            let back = restored(&setup, &table.records, &catalog);
            assert_eq!(look(&back), *table.seen.last().unwrap());
            assert_eq!(back.st.phase, Phase::GameOver);
        }
    }
}

#[test]
fn rewinding_goes_back_to_the_moment_before_a_decision_and_the_game_goes_on() {
    let catalog = catalog();
    let setup = setup(&["Arien"], &["Brogan"], 11);
    let mut table = Table::new(&setup, &catalog, 1);
    table.play(240);
    let total = table.records.len();
    assert!(total > 200);

    // For each target `to`: the game of `to` decisions, equal to the one seen there.
    for to in [0, 1, 7, 100, total - 1, total] {
        let back = rewind(&setup, &table.records, to, board(), &catalog, OPTIONS).unwrap();
        assert_eq!(digest(&back.game, &back.st), table.seen[to].0, "to={to}");
    }
    assert!(
        rewind(
            &setup,
            &table.records,
            total + 1,
            board(),
            &catalog,
            OPTIONS
        )
        .is_err()
    );

    // A real rewind: goes back to 100, adds the `ov_rewind`, plays differently and redoes everything.
    let back = rewind(&setup, &table.records, 100, board(), &catalog, OPTIONS).unwrap();
    // The request after the rewind does not repeat any earlier id: new ids, as in Python.
    let before = &table.seen[100].1;
    let after = look(&back).1;
    assert_eq!(
        before.as_ref().map(|r| r.get("prompt").cloned()),
        after.as_ref().map(|r| r.get("prompt").cloned()),
        "the same request"
    );
    if let (Some(a), Some(b)) = (before, &after) {
        assert_ne!(a["request_id"], b["request_id"], "new id after the rewind");
    }
    let mut records = table.records.clone();
    records.push(json!({"type": "ov_rewind", "r": 1, "t": 1, "hero": "hero_arien", "to": 100}));
    let mut next = Table::resume(back, records, 99);
    next.play(150);
    assert!(next.records.len() > total + 100);

    // The whole log, with the rewind in the middle: the same state and the same request as live.
    let restart = restored(&setup, &next.records, &catalog);
    assert_eq!(look(&restart), *next.seen.last().unwrap());

    // A second rewind, into the stretch that had already been undone.
    // Record `total` is the `ov_rewind`; `total + 5` is the game of 100 old decisions plus 4 of the
    // new stretch, and is the one seen after 4 decisions of `next`.
    let again = rewind(&setup, &next.records, total + 5, board(), &catalog, OPTIONS).unwrap();
    let live = effective_indices(&next.records, total + 5).unwrap();
    assert_eq!(live.len(), 100 + 4);
    assert_eq!(digest(&again.game, &again.st), next.seen[4].0);
}

#[test]
fn a_log_that_cannot_be_replayed_is_reported_with_the_decision() {
    let catalog = catalog();
    let setup = setup(&["Arien"], &["Brogan"], 5);
    let mut table = Table::new(&setup, &catalog, 1);
    table.play(30);
    let mut bad = table.records.clone();
    // A card that is not in the hand: what happens when the rules change.
    let at = bad.iter().position(|r| r["type"] == "commit").unwrap();
    bad[at]["card"] = json!("carta_que_nao_existe");
    let err = restore(&setup, &bad, board(), &catalog, OPTIONS)
        .err()
        .unwrap();
    assert!(
        matches!(&err, ReplayError::Record { index: Some(i), .. } if *i == at),
        "{err}"
    );
    assert!(err.to_string().contains(&format!("decision {at}")), "{err}");
    // An override with no `op` (redone, F7) and a type nobody knows are records the engine
    // refuses, not a type that is yet to be ported.
    for (kind, unsupported) in [("ov_unstick", false), ("ov_patch", false), ("xyz", false)] {
        let mut log = table.records.clone();
        log.push(json!({"type": kind, "hero": "hero_arien"}));
        let err = restore(&setup, &log, board(), &catalog, OPTIONS)
            .err()
            .unwrap();
        assert_eq!(
            matches!(err, ReplayError::Unsupported(_)),
            unsupported,
            "{err}"
        );
    }
    // `finish_planning` and `uncommit` are redone (F11): outside planning they are records the
    // engine refuses, like any other.
    for kind in ["finish_planning", "uncommit"] {
        let mut log = table.records.clone();
        log.push(json!({"type": kind, "hero": "hero_arien"}));
        let err = restore(&setup, &log, board(), &catalog, OPTIONS)
            .err()
            .unwrap();
        assert!(
            matches!(&err, ReplayError::Record { kind: k, .. } if k == kind),
            "{err}"
        );
    }
}

/// The frontend answers a number request with the option's `id`, which is text ("3"); the bot and the
/// Rust log, with the number. Both forms lead to the same game.
#[test]
fn numbers_answered_as_text_replay_the_same() {
    let catalog = catalog();
    let mut as_text = 0;
    for (seed, red, blue) in [
        (11, ["Dodger", "Mrak"], ["Hanu", "Rowenna"]),
        (12, ["Cutter", "Trinkets"], ["Razzle", "Min"]),
        // (Emmitt is left out: the `Table` does not play his second planning card.)
        (13, ["Cutter", "Mortimer"], ["Ignatia", "Dodger"]),
    ] {
        let setup = setup(&red, &blue, seed);
        let mut table = Table::new(&setup, &catalog, seed as u64);
        table.play(3000);
        let mut log = table.records.clone();
        for record in &mut log {
            if let Some(n) = record.get("sel").and_then(Value::as_i64) {
                record["sel"] = json!(n.to_string());
                as_text += 1;
            }
        }
        let replayed = restored(&setup, &log, &catalog);
        assert_eq!(look(&replayed), *table.seen.last().unwrap(), "seed {seed}");
    }
    assert!(as_text > 0, "no game asked for a number");
}

/// A bot upgrade decided by another bot: Python records in `hero` who decided
/// (`decision.hero_id`) and the card comes by `sel.hero_id`. The log must redo the same.
#[test]
fn an_upgrade_logged_by_another_hero_replays() {
    let catalog = catalog();
    let setup = setup(&["Arien", "Wasp"], &["Brogan", "Garrus"], 7);
    let mut table = Table::new(&setup, &catalog, 3);
    let mut upgrade = None;
    for _ in 0..5000 {
        let asked = table
            .rep
            .st
            .request
            .as_ref()
            .is_some_and(|r| r.kind == ReqKind::UpgradePhase);
        let before = table.records.len();
        if !table.step() {
            break;
        }
        if asked && upgrade.is_none() && table.records.len() > before {
            upgrade = Some(before);
        }
        if upgrade.is_some_and(|i| table.records.len() > i + 20) {
            break;
        }
    }
    let i = upgrade.expect("the game did not reach an upgrade");
    let owner = table.records[i]["sel"]["hero_id"]
        .as_str()
        .unwrap()
        .to_string();
    let decider = table
        .rep
        .game
        .heroes
        .iter()
        .find(|h| h.id != owner)
        .unwrap()
        .id
        .clone();
    table.records[i]["hero"] = json!(decider);
    let replayed = restored(&setup, &table.records, &catalog);
    assert_eq!(look(&replayed), *table.seen.last().unwrap());
}

/// The bot-only offer filter is per seat, off by default, and the seats are read from the header the way
/// the game is built (red team first, each in the header's order).
#[test]
fn the_offer_filter_seats_follow_the_table_order() {
    let catalog = catalog();
    let setup = setup(&["Arien", "Rowenna"], &["Brogan", "Misa"], 5);
    let ids = |names: &[&str]| -> Vec<String> {
        names
            .iter()
            .map(|n| catalog.iter().find(|h| h.name == *n).unwrap().id.clone())
            .collect()
    };
    let bots = ids(&["Misa", "Arien"]);
    let mask = seat_mask(&setup, &catalog, |id| bots.iter().any(|b| b == id));
    assert_eq!(mask, 0b1001, "Arien is seat 0 and Misa seat 3");
    assert_eq!(seat_mask(&setup, &catalog, |_| false), 0);
    assert_eq!(seat_mask(&setup, &catalog, |_| true), 0b1111);
    // The game is built in that order, so the bit is the index in `game.heroes`.
    let r = build_tracking(
        &setup,
        board(),
        &catalog,
        OPTIONS,
        0,
        BotSeats {
            tracks_reveals: false,
            offer_filter: mask,
            human_offer_filter: 0,
        },
    )
    .unwrap();
    for (i, hero) in r.game.heroes.iter().enumerate() {
        assert_eq!(
            r.game.offer_filtered(i as u8),
            bots.contains(&hero.id),
            "seat {i} ({})",
            hero.id
        );
    }
    // No bot at the table: nothing is on, whoever built the game.
    let plain = build(&setup, board(), &catalog, OPTIONS, 0).unwrap();
    assert_eq!(plain.game.offer_filter, 0);
    assert!((0..4).all(|i| !plain.game.offer_filtered(i)));
}

/// A rewind and a restart keep the filter on the same seats: the question that is open afterwards is the
/// one the bot is owed.
#[test]
fn restart_and_rewind_keep_the_offer_filter() {
    let catalog = catalog();
    let setup = setup(&["Arien"], &["Brogan"], 11);
    let mut table = Table::new(&setup, &catalog, 1);
    for _ in 0..40 {
        if !table.step() {
            break;
        }
    }
    let seats = BotSeats {
        tracks_reveals: true,
        offer_filter: 0b10,
        human_offer_filter: 0,
    };
    let restored =
        restore_tracking(&setup, &table.records, board(), &catalog, OPTIONS, seats).unwrap();
    assert!(restored.game.offer_filtered(1) && !restored.game.offer_filtered(0));
    assert!(restored.game.tracks_reveals);
    let to = table.records.len() / 2;
    let rewound = rewind_tracking(
        &setup,
        &table.records,
        to,
        board(),
        &catalog,
        OPTIONS,
        seats,
    )
    .unwrap();
    assert!(rewound.game.offer_filtered(1) && !rewound.game.offer_filtered(0));
    // The default entry points leave it off.
    let plain = restore(&setup, &table.records, board(), &catalog, OPTIONS).unwrap();
    assert_eq!(plain.game.offer_filter, 0);
    let plain = rewind(&setup, &table.records, to, board(), &catalog, OPTIONS).unwrap();
    assert_eq!(plain.game.offer_filter, 0);
}
