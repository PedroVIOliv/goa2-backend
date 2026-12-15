//! The human yardstick: recorded games are redone, every human decision is asked of the bots.

use flate2::read::GzDecoder;
use goa2::data::heroes;
use goa2::domain::state::GameType;
use goa2_bot::generate::league::{Bot, Setup};
use goa2_bot::generate::plan::{PRODUCTION_POOL, parse_pool};
use goa2_bot::human::{Kind, Report, Spec, parse_spec, replay_game};
use std::io::Read;
use std::path::PathBuf;

/// Recorded games that the engine redoes to the end (rewinds, rollbacks and uncommits included).
const REPLAYS: [&str; 8] = [
    "076f224b79f2",
    "4aa7a270ccab",
    "8ea6a1597695",
    "ab482f6d7775",
    "e0c5bcd33d9f",
    "fd88f5cd1711",
    // Three humans on one team against three bots (09/12).
    "945212ee020c",
    // One human and two bots against three bots, every bot at 800 simulations (11/12).
    "206835618227",
];

fn replay(name: &str) -> String {
    let path: PathBuf = [
        env!("CARGO_MANIFEST_DIR"),
        "..",
        "tests",
        "fixtures",
        "replays",
        &format!("{name}.jsonl.gz"),
    ]
    .iter()
    .collect();
    let file = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut text = String::new();
    GzDecoder::new(file)
        .read_to_string(&mut text)
        .expect("a gzip file");
    text
}

fn template() -> Setup {
    Setup {
        bot: Bot::Thumb,
        size: 3,
        pool: parse_pool(PRODUCTION_POOL),
        heroes: heroes().expect("the heroes"),
        map: "forgotten_island".into(),
        game_type: GameType::Long,
        iterations: 9,
        max_rounds: 40,
        max_steps: 50_000,
        net: None,
    }
}

fn specs(list: &[&str]) -> Vec<Spec> {
    list.iter()
        .map(|t| parse_spec(t, &template()).expect("a bot"))
        .collect()
}

fn run(names: &[&str], bots: &[&str]) -> Report {
    let specs = specs(bots);
    let mut report = Report::new(&specs);
    let heroes = heroes().expect("the heroes");
    for name in names {
        replay_game(&mut report, &replay(name), &specs, &heroes)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    report
}

/// All eight recorded games are redone to the end, every human record becomes a choice the engine
/// offered, and the counters add up.
#[test]
fn the_recorded_games_are_redone_and_every_human_decision_is_asked() {
    let report = run(&REPLAYS, &["thumb:brawler", "thumb:farmer"]);
    assert_eq!(report.games, 8);
    assert_eq!((report.unreadable, report.stopped), (0, 0));
    for k in Kind::ALL {
        let n = report.decisions[k as usize];
        for same in &report.same {
            assert!(same[k as usize] <= n, "{}", k.name());
        }
        assert!(report.chance[k as usize] <= f64::from(n) + 1e-9);
    }
    // At least one human hero a game: a plan every turn, and choices of every kind but the rare
    // ones.
    assert!(report.decisions[Kind::Plan as usize] >= 8 * 15);
    assert!(report.decisions[Kind::Action as usize] > 0);
    assert!(report.decisions[Kind::Target as usize] > 0);
    assert!(report.decisions[Kind::Zone as usize] > 0);
    // A tile row counts the zone row's decisions too, and the zone is as easy to hit or easier.
    assert_eq!(
        report.decisions[Kind::Zone as usize],
        report.decisions[Kind::Tile as usize]
    );
    assert!(report.chance[Kind::Zone as usize] >= report.chance[Kind::Tile as usize]);
    // The human's row: their picks, and the games of their team.
    assert!(report.human.enemy_minions + report.human.enemy_heroes > 0);
    assert_eq!(report.human.games, 8);
    assert!(report.stops.is_empty());
    assert!(report.agreement_table().contains("target"));
}

/// The yardstick is a function of the replay: the same games asked twice count the same, and a
/// bot's answer does not depend on which bots were asked before it.
#[test]
fn the_counters_repeat_and_do_not_depend_on_the_other_bots() {
    let names = ["e0c5bcd33d9f", "076f224b79f2"];
    let both = run(&names, &["thumb:brawler", "thumb:cautious"]);
    let alone = run(&names, &["thumb:cautious"]);
    assert_eq!(both.decisions, alone.decisions);
    assert_eq!(both.same[1], alone.same[0]);
    let again = run(&names, &["thumb:brawler", "thumb:cautious"]);
    assert_eq!(both.same, again.same);
}

/// A game that does not replay to the end is counted, explained, and does not stop the others. The
/// game that stops is a recorded one with an answer that no request takes (a made-up id in its first
/// `input`), so it stops at that record.
#[test]
fn a_game_that_stops_is_counted_and_explained() {
    let mut lines: Vec<String> = replay(REPLAYS[1]).lines().map(String::from).collect();
    let at = lines
        .iter()
        .position(|l| l.contains("\"type\":\"input\""))
        .expect("an input record");
    let mut record: serde_json::Value = serde_json::from_str(&lines[at]).expect("a record");
    record["sel"] = serde_json::json!("not_an_option");
    lines[at] = record.to_string();
    let broken = lines.join("\n");

    let specs = specs(&["thumb:brawler"]);
    let mut report = Report::new(&specs);
    let heroes = heroes().expect("the heroes");
    replay_game(&mut report, &broken, &specs, &heroes).expect("a stop is not an error");
    replay_game(&mut report, &replay(REPLAYS[0]), &specs, &heroes).expect("a whole game");
    assert_eq!(report.games, 2);
    assert_eq!(report.stopped, 1);
    assert_eq!(report.stops.len(), 1);
    assert!(report.decisions[Kind::Plan as usize] > 0);
}

/// A rule of thumb agrees with a human more than picking at random does, where the options are
/// many: the card committed in planning, the action and the zone of the tile. (Not the target: a
/// human picks a hero or a minion on purpose, and the rule of thumb scores them the same.)
#[test]
fn the_rule_of_thumb_beats_chance_on_plans_actions_and_zones() {
    let report = run(&REPLAYS, &["thumb:brawler"]);
    for kind in [Kind::Plan, Kind::Action, Kind::Zone] {
        let k = kind as usize;
        let n = f64::from(report.decisions[k]);
        let agreement = f64::from(report.same[0][k]) / n;
        let chance = report.chance[k] / n;
        assert!(
            agreement > chance,
            "{}: {agreement:.3} against chance {chance:.3}",
            kind.name()
        );
    }
}

/// The attacks that reached a hero's defense are counted for the humans' heroes and the bots' of the
/// recorded games, and the counts agree: the blocked are among the attacks, the likely among them
/// too, and an attack the attacker could expect to be blocked is blocked far more often than not (the
/// estimate is read off the public decks and the hand's size, and the engine is the judge).
#[test]
fn the_attacks_on_heroes_are_counted_and_the_blocks_add_up() {
    let report = run(&REPLAYS, &["thumb:brawler"]);
    for (who, b) in [("humans", &report.human), ("bots", &report.others)] {
        assert!(b.hero_blocked <= b.hero_attacks, "{who}");
        assert!(b.likely_attacks <= b.hero_attacks, "{who}");
        assert!(b.likely_blocked <= b.likely_attacks, "{who}");
        assert!(b.chance_n <= b.hero_attacks, "{who}");
    }
    let bots = &report.others;
    assert!(bots.hero_attacks >= 20, "{}", bots.hero_attacks);
    assert!(
        bots.likely_attacks >= 5 && bots.likely_blocked * 10 >= bots.likely_attacks * 8,
        "{} likely attacks, {} blocked",
        bots.likely_attacks,
        bots.likely_blocked
    );
    assert!(report.human.hero_attacks > 0);
}
