//! The league: the brawler plays the plain rule of thumb, and a game leaves counters that add up.

use goa2::data::heroes;
use goa2::domain::board::Team;
use goa2::domain::state::GameType;
use goa2::py::PyRandom;
use goa2_bot::behaviour::{Behaviour, Ending, winner_team};
use goa2_bot::generate::league::{
    Bot, Entrant, Setup, Tallies, behaviour_table, play_game, wilson,
};
use goa2_bot::generate::plan::{PRODUCTION_POOL, parse_pool};
use goa2_bot::{Config, Limits, Memos, Style, Thumb, play};
use std::sync::Arc;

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

/// The classic search at 1v1 and a short game (three rounds), so a test can afford a few of them.
fn classic() -> Setup {
    Setup {
        bot: Bot::Classic,
        max_rounds: 3,
        ..setup(1)
    }
}

/// `STYLE[@N][:nolock][:imagine]`: the suffix lands in the entrant's tweaks, the label keeps it, a
/// bad one is an error, and `imagining` swaps the pool only for an entrant that imagines.
#[test]
fn a_search_suffix_changes_the_entrants_search() {
    let plain = entrant("brawler");
    assert!(plain.tweaks.is_default());
    let a = entrant("brawler@64");
    assert_eq!(a.label, "brawler@64");
    assert_eq!(a.tweaks.iterations, Some(64));
    assert!(!a.tweaks.nolock && a.tweaks.imagine.is_none());
    assert_eq!(a.fixed(), Some(&Style::default()));
    let b = entrant("brawler@64:nolock");
    assert_eq!(b.label, "brawler@64:nolock");
    assert_eq!((b.tweaks.iterations, b.tweaks.nolock), (Some(64), true));
    let c = entrant("farmer:imagine:nolock");
    assert_eq!(c.tweaks, entrant("farmer:nolock:imagine").tweaks);
    assert_eq!(c.tweaks.iterations, None);
    assert!(c.tweaks.nolock && c.tweaks.imagine.is_some());
    assert_eq!(c.fixed(), Some(&Style::farmer()));
    assert_eq!(
        entrant("sampled:3@9").style_of(1, 0),
        entrant("sampled:3").style_of(1, 0)
    );
    assert_eq!(entrant("mixed@32:nolock").tweaks.iterations, Some(32));
    for bad in [
        "brawler@0",
        "brawler@4097",
        "brawler@99999999999",
        "brawler@x",
        "brawler@",
        "brawler@-1",
        "brawler:fast",
        "nobody@9",
        "@9",
    ] {
        assert!(Entrant::parse(bad).is_err(), "{bad:?} parsed");
    }
    let pool: Arc<[Style]> = Arc::from(vec![Style::farmer()]);
    assert_eq!(
        c.imagining(&pool).tweaks.imagine.as_deref(),
        Some(&[Style::farmer()][..])
    );
    assert!(plain.imagining(&pool).tweaks.imagine.is_none());
    assert_eq!(
        Entrant::pool_style("pusher").expect("a style"),
        Style::pusher()
    );
    assert!(Entrant::pool_style("mixed").is_err());
    assert!(Entrant::pool_style("brawler@9").is_err());
}

/// `:cut=R`: the continuation's rounds land in the tweaks beside the other words, a bad one is an
/// error, and the leaf right after the tree changes the games of a search.
#[test]
fn the_cut_suffix_sets_the_continuations_rounds() {
    let a = entrant("brawler@32:nolock:cut=0");
    assert_eq!(a.label, "brawler@32:nolock:cut=0");
    assert_eq!(
        (a.tweaks.iterations, a.tweaks.nolock, a.tweaks.cutoff),
        (Some(32), true, Some(0))
    );
    assert_eq!(entrant("brawler:cut=3:imagine").tweaks.cutoff, Some(3));
    assert_eq!(entrant("brawler").tweaks.cutoff, None);
    // Even the rounds every search already plays are a tweak: the entrant says it.
    assert!(!entrant("brawler:cut=2").tweaks.is_default());
    for bad in [
        "brawler:cut=9",
        "brawler:cut=",
        "brawler:cut=-1",
        "brawler:cut=1.5",
        "brawler:cut=x",
        "cut=0",
    ] {
        assert!(Entrant::parse(bad).is_err(), "{bad:?} parsed");
    }
    let s = classic();
    let (cut, usual) = (
        entrant("brawler@32:nolock:cut=0"),
        entrant("brawler@32:nolock"),
    );
    let differs = (50_000..50_004).any(|seed| {
        let a = play_game(&s, seed, &cut, &cut).expect("a game");
        let b = play_game(&s, seed, &usual, &usual).expect("a game");
        format!("{a:?}") != format!("{b:?}")
    });
    assert!(differs, "the leaf right after the tree changed no game");
}

/// The plain rule of thumb has no search to tweak: a suffix is an error, not a silent no-op.
#[test]
fn a_search_suffix_is_an_input_error_for_the_plain_rule_of_thumb() {
    let s = setup(1);
    for (red, blue) in [
        ("brawler@64", "brawler"),
        ("brawler", "brawler:nolock"),
        ("brawler:imagine", "farmer"),
    ] {
        let played = play_game(&s, 50_000, &entrant(red), &entrant(blue));
        assert!(played.is_err(), "{red} against {blue} played");
    }
}

/// With the lock and 9 simulations the move is the rule of thumb's favourite; without it, with 32,
/// the search sometimes plays another. The count is per team, and the table shows the column only
/// when a row searched.
#[test]
fn the_search_counts_how_often_it_leaves_the_rule_of_thumb() {
    let s = classic();
    let (mut locked, mut free) = (Behaviour::default(), Behaviour::default());
    for seed in 50_000..50_004 {
        let g = play_game(&s, seed, &entrant("brawler"), &entrant("brawler@32:nolock"))
            .expect("a game");
        locked.merge(&g.sides[Team::Red.index()]);
        free.merge(&g.sides[Team::Blue.index()]);
    }
    assert!(locked.search_decisions > 0 && free.search_decisions > 0);
    assert_eq!(
        locked.off_thumb, 0,
        "the lock plays the favourite at 9 simulations"
    );
    assert!(
        free.off_thumb > 0,
        "32 simulations without the lock never left the favourite"
    );
    assert!(free.off_thumb <= free.search_decisions);
    let table = behaviour_table(&[("locked".into(), locked), ("free".into(), free)]);
    assert!(table.contains("off thumb"), "{table}");
    assert!(table.contains("0.0%"), "{table}");
    assert!(table.contains("settled without simulation"), "{table}");
    // The plain rule of thumb searches nothing: no column.
    let g = play_game(&setup(1), 50_000, &entrant("brawler"), &entrant("farmer")).expect("a game");
    assert_eq!(g.sides[0].search_decisions, 0);
    let plain = behaviour_table(&[("brawler".into(), g.sides[0])]);
    assert!(!plain.contains("off thumb"), "{plain}");
}

/// The counters add and divide.
#[test]
fn the_off_thumb_share_adds_up() {
    let a = Behaviour {
        search_decisions: 10,
        off_thumb: 3,
        ..Behaviour::default()
    };
    assert_eq!(Behaviour::default().off_thumb_share(), None);
    assert_eq!(a.off_thumb_share(), Some(0.3));
    let mut sum = a;
    sum.merge(&Behaviour {
        search_decisions: 30,
        off_thumb: 5,
        ..Behaviour::default()
    });
    assert_eq!((sum.search_decisions, sum.off_thumb), (40, 8));
    assert!(behaviour_table(&[("x".into(), a)]).contains("30.0%"));
}

/// The enemy heroes of a search that imagines them draw their styles from the pool, in the same
/// order from the same generator; the team's own heroes and the styles outside a simulation stay.
#[test]
fn a_thumb_imagines_only_the_enemies_and_puts_the_styles_back() {
    let (game, _) = goa2_bot::create(
        &heroes().expect("the heroes"),
        "forgotten_island",
        &["Arien", "Tigerclaw"],
        &["Wasp", "Sabina"],
        GameType::Long,
        1,
    )
    .expect("a game");
    let own = [Style::farmer(); 4];
    let pool: Arc<[Style]> = Arc::from(vec![Style::brawler(), Style::pusher()]);
    let thumb = || {
        Thumb::for_team(&game, &[1], Config::production())
            .with_styles(&own)
            .imagining(Arc::clone(&pool))
    };
    assert!(thumb().imagines());
    assert!(!Thumb::for_team(&game, &[1], Config::production()).imagines());
    assert!(
        !Thumb::for_team(&game, &[1], Config::production())
            .imagining(Arc::from(Vec::new()))
            .imagines(),
        "an empty pool imagines nothing"
    );
    let (mut a, mut b) = (thumb(), thumb());
    let (mut ra, mut rb) = (PyRandom::from_int(7), PyRandom::from_int(7));
    let mut seen = [false; 2];
    for _ in 0..20 {
        a.imagine_enemies(&game, Team::Red, &mut ra);
        b.imagine_enemies(&game, Team::Red, &mut rb);
        for (h, hero) in game.heroes.iter().enumerate() {
            let style = *a.style_of(h as u8);
            assert_eq!(style, *b.style_of(h as u8), "same generator, same draw");
            if hero.team == Team::Red {
                assert_eq!(style, own[h], "an ally keeps the team's style");
            } else {
                let at = pool
                    .iter()
                    .position(|p| *p == style)
                    .expect("from the pool");
                seen[at] = true;
            }
        }
        assert_eq!(a.imagined_styles().map(<[Style]>::len), Some(4));
    }
    assert_eq!(seen, [true; 2], "20 draws never used one of the two styles");
    a.restore_styles();
    assert!((0..4).all(|h| *a.style_of(h) == own[h as usize]));
}

/// A search that imagines the enemies plays the same game every time and whatever the threads, and
/// not the game of the search that does not.
#[test]
fn imagining_the_enemies_repeats_and_does_not_depend_on_the_threads() {
    let s = classic();
    let (me, mirror) = (
        entrant("brawler@32:nolock:imagine"),
        entrant("brawler@32:nolock"),
    );
    let seeds = [50_000_u64, 50_001, 50_002, 50_003];
    let play = |red: &Entrant, seed: u64| {
        let g = play_game(&s, seed, red, &mirror).expect("a game");
        (g.winner, g.rounds, g.sides)
    };
    let first: Vec<_> = seeds.iter().map(|&seed| play(&me, seed)).collect();
    let threaded: Vec<_> = std::thread::scope(|scope| {
        let games: Vec<_> = seeds
            .iter()
            .map(|&seed| {
                let (play, me) = (&play, &me);
                scope.spawn(move || play(me, seed))
            })
            .collect();
        games
            .into_iter()
            .map(|g| g.join().expect("a game"))
            .collect()
    });
    assert_eq!(first, threaded);
    let without: Vec<_> = seeds.iter().map(|&seed| play(&mirror, seed)).collect();
    assert_ne!(first, without, "imagining the enemies changed no game");
}
