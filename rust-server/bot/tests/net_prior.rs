//! `SearchConfig::net_prior` (`league`'s `:prior=W`, `gerar`'s `--net-prior`): the root's prior is the rule of
//! thumb's mixed with the network's policy head, `(1 - w) * rule + w * network`. Here: the suffix parses, and the
//! option is refused where there is no network or no policy head.

mod support;

use goa2::data::heroes;
use goa2::domain::state::GameType;
use goa2_bot::generate::GenerateError;
use goa2_bot::generate::league::{Bot, Entrant, Setup, play_game};
use goa2_bot::generate::plan::{PRODUCTION_POOL, parse_pool};
use goa2_bot::net::Net;
use goa2_bot::search::{
    Material, Query, Root, RootKind, Search, SearchConfig, SearchError, hand_keys,
};
use goa2_bot::tensor::schema::Schemas;
use goa2_bot::{Config, Thumb};
use std::sync::Arc;

fn entrant(text: &str) -> Entrant {
    Entrant::parse(text).expect("a style")
}

#[test]
fn the_prior_suffix_parses_beside_the_others() {
    let a = entrant("brawler@32:nolock:prior=0.5+armB");
    assert_eq!(a.label, "brawler@32:nolock:prior=0.5+armB");
    assert_eq!(a.tweaks.iterations, Some(32));
    assert!(a.tweaks.nolock);
    assert_eq!(a.tweaks.net_prior, Some(0.5));
    assert_eq!(a.tweaks.net.as_ref().map(|n| n.name.as_str()), Some("armB"));
    assert!(!a.tweaks.is_default());
    // In any order among the `:` words, with or without the others.
    assert_eq!(entrant("brawler:prior=1").tweaks.net_prior, Some(1.0));
    let mixed = entrant("farmer@9:prior=.25:imagine:nolock");
    assert_eq!(mixed.tweaks.net_prior, Some(0.25));
    assert!(mixed.tweaks.imagine.is_some() && mixed.tweaks.nolock);
    assert_eq!(
        entrant("brawler:imagine:prior=0.1").tweaks.net_prior,
        Some(0.1)
    );
    // Zero is the option off: the entrant is the plain one.
    assert_eq!(entrant("brawler:prior=0").tweaks.net_prior, None);
    assert!(entrant("brawler:prior=0.0").tweaks.is_default());
    assert!(entrant("brawler").tweaks.net_prior.is_none());
    for bad in [
        "brawler:prior=1.5",
        "brawler:prior=2",
        "brawler:prior=",
        "brawler:prior=-0.1",
        "brawler:prior=abc",
        "brawler:prior=0.5.5",
        "brawler:prior=1e-1",
        "brawler:prior=0.5+",
        "brawler:prior=0.5+arm:A",
        "brawler+armB:prior=0.5",
        "prior=0.5",
    ] {
        assert!(Entrant::parse(bad).is_err(), "{bad:?} parsed");
    }
}

/// 1v1 and three rounds, so a test can afford a few games.
fn setup(bot: Bot, net: Option<(Arc<Net>, Schemas)>) -> Setup {
    Setup {
        bot,
        size: 1,
        pool: parse_pool(PRODUCTION_POOL),
        heroes: heroes().expect("the heroes"),
        map: "forgotten_island".into(),
        game_type: GameType::Long,
        iterations: 9,
        max_rounds: 3,
        max_steps: 50_000,
        net,
    }
}

/// A search with a leaf that has no policy head refuses a `net_prior`, instead of ignoring it.
#[test]
fn a_leaf_without_a_policy_head_refuses_the_option() {
    let (game, mut st) = goa2_bot::create(
        &heroes().expect("the heroes"),
        "forgotten_island",
        &["Arien"],
        &["Brogan"],
        GameType::Long,
        970_031,
    )
    .expect("the game");
    // What the conductor does for an agent that scores the requests by their numbers.
    st.events.numbers = true;
    let hand = &st.heroes[0].hand;
    let mut legal = Vec::new();
    hand_keys(hand, false, &mut legal);
    let owned = [0u8];
    let seed = 1u64.to_be_bytes();
    let base = Config {
        try_upgrades: false,
        ..Config::production()
    };
    for (w, ok) in [(0.0, true), (0.5, false), (1.5, false), (f64::NAN, false)] {
        let cfg = SearchConfig::classic(4, 2).with_net_prior(w);
        let query = Query {
            game: &game,
            st: &st,
            root: Root {
                kind: RootKind::Card { hero: 0 },
                owned: &owned,
                owner: 0,
            },
            legal: &legal,
            cfg: &cfg,
            seed: &seed,
        };
        let out = Search::new().run(
            &query,
            &mut Thumb::for_team(&game, &seed, base),
            &mut Material,
            &mut (),
        );
        assert_eq!(out.is_ok(), ok, "w = {w}: {out:?}");
        if !ok {
            assert!(matches!(out, Err(SearchError::Config(_))), "{out:?}");
        }
    }
}

/// The option is for the hybrid search: the plain rule of thumb and the material search have no network.
#[test]
fn the_prior_is_an_input_error_without_a_hybrid_search() {
    for bot in [Bot::Thumb, Bot::Classic] {
        let s = setup(bot, None);
        let error = play_game(
            &s,
            50_000,
            &entrant("brawler:prior=0.5"),
            &entrant("farmer"),
        )
        .expect_err("no network there");
        assert!(matches!(error, GenerateError::Option(_)), "{error}");
        assert!(error.to_string().contains("prior"), "{error}");
        // Off is no tweak: it plays.
        assert!(play_game(&s, 50_000, &entrant("brawler:prior=0"), &entrant("farmer")).is_ok());
    }
}
