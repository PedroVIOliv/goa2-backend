//! The league: the brawler plays the plain rule of thumb, and a game leaves counters that add up.

use goa2::data::heroes;
use goa2::domain::board::Team;
use goa2::domain::state::GameType;
use goa2::py::PyRandom;
use goa2_bot::behaviour::{Ending, winner_team};
use goa2_bot::generate::league::{Bot, Entrant, Setup, Tallies, play_game, wilson};
use goa2_bot::generate::plan::{PRODUCTION_POOL, parse_pool};
use goa2_bot::{Config, Limits, Memos, Style, Thumb, play};

fn setup(size: usize) -> Setup {
    Setup {
        bot: Bot::Thumb,
        size,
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

fn entrant(text: &str) -> Entrant {
    Entrant::parse(text).expect("a style")
}

/// The league's brawler against itself is the game the gate plays against the plain rule of thumb:
/// the same winner and the same number of rounds, seed by seed.
#[test]
fn the_brawler_plays_the_plain_rule_of_thumb() {
    let s = setup(2);
    let brawler = entrant("brawler");
    for seed in [50_000_u64, 50_001, 50_002] {
        let got = play_game(&s, seed, &brawler, &brawler).expect("a game");
        let picked = PyRandom::from_int(u128::from(seed))
            .sample(&s.pool, 4)
            .expect("the heroes");
        let red: Vec<&str> = picked[..2].iter().map(String::as_str).collect();
        let blue: Vec<&str> = picked[2..].iter().map(String::as_str).collect();
        let (game, mut st) =
            goa2_bot::create(&s.heroes, &s.map, &red, &blue, s.game_type, seed).expect("a game");
        let mut thumb = Thumb::sharing(&game, seed, Config::production(), Memos::new(&game));
        let limits = Limits {
            max_steps: s.max_steps,
            max_rounds: Some(s.max_rounds),
        };
        let plain = play(&game, &mut st, &mut thumb, limits, &mut ()).expect("a game");
        assert_eq!(got.rounds, plain.rounds, "seed {seed}");
        assert_eq!(got.winner, winner_team(&game, plain.winner), "seed {seed}");
    }
}

/// A different style plays a different game (the farmer is not the brawler), and the same seed
/// and styles always play the same one.
#[test]
fn the_styles_play_different_games_and_each_game_repeats() {
    let s = setup(2);
    let (brawler, farmer) = (entrant("brawler"), entrant("farmer"));
    let mut differ = 0;
    for seed in 60_000..60_006 {
        let a = play_game(&s, seed, &farmer, &brawler).expect("a game");
        let again = play_game(&s, seed, &farmer, &brawler).expect("a game");
        assert_eq!((a.winner, a.rounds), (again.winner, again.rounds));
        assert_eq!(a.sides, again.sides);
        let mirror = play_game(&s, seed, &brawler, &brawler).expect("a game");
        differ += usize::from(a.sides != mirror.sides);
    }
    assert!(
        differ > 0,
        "six games, and the farmer never played differently"
    );
}

/// What a game leaves adds up: each side saw one game, one ending, the same rounds, and at most
/// one of them won.
#[test]
fn a_game_leaves_counters_that_add_up() {
    let s = setup(2);
    for seed in 70_000..70_004 {
        let game = play_game(&s, seed, &entrant("pusher"), &entrant("cautious")).expect("a game");
        let [red, blue] = game.sides;
        assert_eq!((red.games, blue.games), (1, 1));
        assert_eq!(red.rounds, blue.rounds);
        assert_eq!(u64::from(game.rounds), red.rounds);
        assert_eq!(red.endings.iter().sum::<u32>(), 1);
        assert_eq!(red.endings, blue.endings);
        assert_eq!(red.won + blue.won, u32::from(game.winner.is_some()));
        assert_eq!(game.winner == Some(Team::Red), red.won == 1);
        // A game that ended by lives was not a push to the end.
        let ending = Ending::ALL[red.endings.iter().position(|&n| n == 1).expect("an ending")];
        assert_ne!(ending, Ending::Unfinished, "seed {seed}");
    }
}

#[test]
fn the_entrants_parse_and_a_sampled_one_is_one_fixed_style() {
    assert!(Entrant::parse("nobody").is_err());
    assert!(Entrant::parse("sampled:x").is_err());
    let a = entrant("sampled:3");
    assert_eq!(
        a.style_of(1, 0),
        a.style_of(99, 4),
        "one style for every game and hero"
    );
    assert_ne!(a.style_of(1, 0), entrant("sampled:4").style_of(1, 0));
    let mixed = entrant("mixed");
    assert_eq!(mixed.style_of(7, 1), Style::for_hero(7, 1));
    assert_ne!(mixed.style_of(7, 1), mixed.style_of(7, 2));
    assert_eq!(entrant("brawler").style_of(7, 1), Style::default());
}

#[test]
fn the_tallies_count_both_sides_of_a_game() {
    let s = setup(2);
    let entrants = [entrant("brawler"), entrant("farmer")];
    let mut t = Tallies::new(&entrants);
    let game = play_game(&s, 80_000, &entrants[0], &entrants[1]).expect("a game");
    t.add(0, 1, &game);
    let (a, b) = (t.duel(0, 1), t.duel(1, 0));
    assert_eq!((a.won, a.lost, a.unfinished), (b.lost, b.won, b.unfinished));
    assert_eq!(a.won + a.lost + a.unfinished, 1);
    assert_eq!(t.behaviour[0].games, 1);
    assert!(t.matrix().contains("brawler"));
    assert!(t.behaviour_table().contains("farmer"));
}

#[test]
fn the_interval_is_the_wilson_one() {
    let (low, high) = wilson(50, 100);
    assert!((low - 0.4038).abs() < 1e-3 && (high - 0.5962).abs() < 1e-3);
    assert_eq!(wilson(0, 0), (0.0, 1.0));
}

/// A table dealt one style per hero plays each hero with its own; dealt one style everywhere, it
/// is the same game as that style on both colours.
#[test]
fn a_dealt_table_plays_each_hero_with_its_style() {
    let farmer = Style::farmer();
    let table = Entrant::dealt("t", vec![Style::default(), farmer]);
    assert_eq!(table.style_of(7, 0), Style::default());
    assert_eq!(table.style_of(7, 1), farmer);
    assert_eq!(table.style_of(7, 5), Style::default());
    let everywhere = Entrant::dealt("t", vec![farmer; 4]);
    let s = setup(2);
    let a = play_game(&s, 50_001, &everywhere, &everywhere).expect("a game");
    let b = play_game(&s, 50_001, &entrant("farmer"), &entrant("farmer")).expect("a game");
    assert_eq!((a.winner, a.rounds), (b.winner, b.rounds));
}

/// `file:PATH` reads a style written by `Style::to_json`; a missing file is an error.
#[test]
fn a_style_file_is_an_entrant() {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("cautious-style.json");
    std::fs::write(&path, Style::cautious().to_json().to_string()).expect("written");
    let read = entrant(&format!("file:{}", path.display()));
    assert_eq!(read.fixed(), Some(&Style::cautious()));
    assert!(Entrant::parse("file:/nonexistent/style.json").is_err());
}
