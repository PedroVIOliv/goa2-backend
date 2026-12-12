//! `SearchConfig::net_prior` (`league`'s `:prior=W`, `gerar`'s `--net-prior`): the root's prior is the rule of
//! thumb's mixed with the network's policy head, `(1 - w) * rule + w * network`.
//!
//! What is proved: the suffix parses; at every root of a few rounds the mix is the rule's prior at w = 0, the
//! network's own distribution over the legal moves at w = 1 (computed apart, from the translator and the
//! network) and the weighted sum between, always summing to one, with the rule's prior kept apart; a network
//! whose policy head says the opposite of the rule's raises the departures from it; and the option off changes
//! no game, on changes the games.

mod support;

use goa2::data::heroes;
use goa2::domain::state::{Game, GameType, State};
use goa2::engine::{Choice, Sel};
use goa2_bot::generate::GenerateError;
use goa2_bot::generate::league::{Bot, Entrant, GameResult, Setup, play_game};
use goa2_bot::generate::nets::load_all;
use goa2_bot::generate::plan::{PRODUCTION_POOL, parse_pool};
use goa2_bot::net::{Net, Scratch};
use goa2_bot::search::{
    HybridLeaf, Key, Material, NetValue, Query, Root, RootKind, Search, SearchConfig, SearchError,
    hand_keys, request_keys,
};
use goa2_bot::tensor::decision::{Decision, Head, Translator};
use goa2_bot::tensor::schema::Schemas;
use goa2_bot::{Agent, Answer, Ask, Config, Limits, MoveLog, Plan, Thumb, play};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use support::write_negated;

fn rede() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/rede")
}

fn schemas() -> Schemas {
    Schemas::load(&rede()).expect("the schemas")
}

fn entrant(text: &str) -> Entrant {
    Entrant::parse(text).expect("a style")
}

/// `h3` (the fixture network, whose policy imitates the rule of thumb) and `neg` (the same with the policy
/// head's score negated: it prefers what the rule of thumb likes least).
fn nets(test: &str) -> Vec<(String, Arc<Net>)> {
    let neg = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{test}-neg-policy.goa2net"));
    write_negated(&neg, &["policy_head.3.weight", "policy_head.3.bias"]);
    let h3 = rede().join("h3-b.goa2net");
    let loaded = load_all(&[&h3, &neg], &schemas()).expect("the networks");
    ["h3", "neg"]
        .iter()
        .map(|n| n.to_string())
        .zip(loaded)
        .collect()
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

/// What the network's policy head says about a root, computed apart from the search: the translator's
/// candidates in their own order, the keys that the root's moves would have, and the softmax over `legal`.
fn network_over(
    net: &Net,
    schemas: &Schemas,
    game: &Game,
    st: &State,
    root: Root<'_>,
    legal: &[Key],
) -> Vec<f64> {
    let mut translator = Translator::new(schemas).expect("the translator");
    let mut out = translator.blank(Head::Policy);
    let (decision, candidates): (Decision<'_>, Vec<Key>) = match root.kind {
        RootKind::Card { hero } => {
            let hand = &st.heroes[hero as usize].hand;
            let window = goa2::engine::phases::planning_open_for_second_card(game, st, hero);
            let mut keys: Vec<Key> = hand.iter().map(|&c| Key::Card(c)).collect();
            keys.extend(window.then_some(Key::Finish));
            (Decision::Planning { hero }, keys)
        }
        RootKind::Input { .. } => {
            let request = st.request.as_ref().expect("a request");
            let mut keys: Vec<Key> = request
                .options
                .iter()
                .filter(|s| !(request.can_skip && matches!(s, Sel::Choice(Choice::Skip))))
                .map(|&s| Key::of(s))
                .collect();
            keys.extend(request.can_skip.then_some(Key::Skip));
            (
                Decision::Input {
                    owner: root.owner,
                    request,
                },
                keys,
            )
        }
    };
    translator
        .policy(game, st, decision, &mut out)
        .expect("the translation");
    let mut logits = Vec::new();
    net.policy(&out.position, &mut Scratch::new(), &mut logits)
        .expect("the policy");
    assert_eq!(logits.len(), candidates.len(), "one score a candidate");
    let scores: Vec<f64> = legal
        .iter()
        .map(|key| {
            let at = candidates
                .iter()
                .position(|c| c == key)
                .expect("a candidate");
            f64::from(logits[at])
        })
        .collect();
    let top = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let weights: Vec<f64> = scores.iter().map(|s| (s - top).exp()).collect();
    let total: f64 = weights.iter().sum();
    weights.iter().map(|w| w / total).collect()
}

/// What the roots of a game showed: for each one with more than one move, the rule's prior, the mix at
/// w = 0.5 and at w = 1, and whether the network's top move is one of the rule's favourites.
#[derive(Default)]
struct Roots {
    seen: usize,
    agree: usize,
}

/// Plays the rule of thumb and, at every root with more than one move, runs the search at w = 0, 0.5 and 1
/// and checks the priors it leaves.
struct Probe {
    thumb: Thumb,
    net: Arc<Net>,
    schemas: Schemas,
    roots: Roots,
}

impl Probe {
    fn check(&mut self, game: &Game, st: &State, root: Root<'_>, legal: &[Key]) {
        let seed = 7u64.to_be_bytes();
        let base = Config {
            try_upgrades: false,
            ..Config::production()
        };
        let run = |w: f64| {
            let cfg = SearchConfig::production(4).without_lock().with_net_prior(w);
            let mut search = Search::new();
            let mut thumb = Thumb::for_team(game, &seed, base);
            let mut leaf = HybridLeaf::new(
                Thumb::for_team(game, &seed, base),
                NetValue::new(
                    Arc::clone(&self.net),
                    Translator::new(&self.schemas).expect("the translator"),
                )
                .expect("the leaf"),
            );
            let query = Query {
                game,
                st,
                root,
                legal,
                cfg: &cfg,
                seed: &seed,
            };
            search
                .run(&query, &mut thumb, &mut leaf, &mut ())
                .expect("the search");
            (search.priors().to_vec(), search.thumb_priors().to_vec())
        };
        let (rule, rule_again) = run(0.0);
        assert_eq!(rule, rule_again, "off: the prior is the rule's");
        assert_eq!(rule.len(), legal.len());
        let (half, half_rule) = run(0.5);
        let (whole, whole_rule) = run(1.0);
        assert_eq!(half_rule, rule, "the rule's own prior is kept apart");
        assert_eq!(whole_rule, rule);

        let network = network_over(&self.net, &self.schemas, game, st, root, legal);
        for (i, (&w, &n)) in whole.iter().zip(&network).enumerate() {
            assert!((w - n).abs() < 1e-9, "w = 1, move {i}: {w} against {n}");
        }
        for i in 0..legal.len() {
            let want = 0.5 * rule[i] + 0.5 * whole[i];
            assert!((half[i] - want).abs() < 1e-12, "w = 0.5, move {i}");
        }
        for p in [&rule, &half, &whole] {
            assert!((p.iter().sum::<f64>() - 1.0).abs() < 1e-9);
        }
        let top = |p: &[f64]| p.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let favourite = |p: &[f64]| {
            (0..p.len())
                .filter(|&i| p[i] >= top(p) - 1e-9)
                .collect::<Vec<_>>()
        };
        let best = favourite(&network);
        self.roots.seen += 1;
        self.roots.agree += usize::from(best.iter().any(|i| favourite(&rule).contains(i)));
    }
}

impl Agent for Probe {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        let hand = &st.heroes[hero as usize].hand;
        let window = goa2::engine::phases::planning_open_for_second_card(game, st, hero);
        let mut legal = Vec::new();
        hand_keys(hand, window, &mut legal);
        if legal.len() > 1 {
            let owned = [hero];
            let root = Root {
                kind: RootKind::Card { hero },
                owned: &owned,
                owner: hero,
            };
            self.check(game, st, root, &legal);
        }
        self.thumb.plan(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let req = ask.request;
        let mut legal = Vec::new();
        request_keys(req, &mut legal);
        if legal.len() > 1 && req.kind != goa2::engine::ReqKind::UpgradePhase {
            let root = Root {
                kind: RootKind::Input {
                    kind: req.kind,
                    player: req.player,
                },
                owned: ask.owned,
                owner: ask.owner,
            };
            self.check(game, st, root, &legal);
        }
        self.thumb.answer(game, st, ask)
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// Plays `rounds` rounds of the game of `seed` with the rule of thumb and probes every root.
fn probed(net: &Arc<Net>, seed: u64, rounds: u16) -> Roots {
    let (game, mut st) = goa2_bot::create(
        &heroes().expect("the heroes"),
        "forgotten_island",
        &["Arien"],
        &["Brogan"],
        GameType::Long,
        seed,
    )
    .expect("the game");
    let mut probe = Probe {
        thumb: Thumb::for_team(
            &game,
            &seed.to_be_bytes(),
            Config {
                try_upgrades: false,
                ..Config::production()
            },
        ),
        net: Arc::clone(net),
        schemas: schemas(),
        roots: Roots::default(),
    };
    let limits = Limits {
        max_rounds: Some(rounds),
        ..Limits::default()
    };
    play(&game, &mut st, &mut probe, limits, &mut MoveLog::default()).expect("plays");
    probe.roots
}

/// At every root of two rounds, in planning and in requests: w = 0 is the rule's prior, w = 1 is the network's
/// own distribution over the legal moves (taken from the translator and the network apart from the search), and
/// the mix is the weighted sum, always summing to one. The network that imitates the rule of thumb picks one
/// of its favourites at most roots; the one that says the opposite does not.
#[test]
fn the_roots_prior_is_the_rules_mixed_with_the_networks_policy() {
    let nets = nets("mix");
    let (h3, neg) = (&nets[0].1, &nets[1].1);
    let good = probed(h3, 970_031, 2);
    assert!(good.seen >= 20, "few roots: {}", good.seen);
    let bad = probed(neg, 970_031, 2);
    assert_eq!(good.seen, bad.seen);
    let (a, b) = (
        good.agree as f64 / good.seen as f64,
        bad.agree as f64 / bad.seen as f64,
    );
    // The network that learned the rule of thumb's moves agrees with it far more than chance, and its
    // negation far less: the candidates are mapped to the right moves.
    assert!(a > 0.7, "h3 agrees at {a:.2} of {} roots", good.seen);
    assert!(
        b < 0.4,
        "the negated policy agrees at {b:.2} of {} roots",
        bad.seen
    );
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

/// What a game leaves, to compare two games whole.
fn fingerprint(g: &GameResult) -> String {
    format!("{:?} {} {:?}", g.winner, g.rounds, g.sides)
}

fn off_thumb(g: &GameResult) -> (u64, u64) {
    g.sides.iter().fold((0, 0), |(o, d), s| {
        (o + s.off_thumb, d + s.search_decisions)
    })
}

/// Off (`:prior=0`, or none) plays exactly the games it played; on changes them, and with a policy that
/// prefers the rule's worst moves the searches leave the rule's favourites far more often.
#[test]
fn the_option_off_changes_no_game_and_on_changes_them() {
    let nets = nets("games");
    let s = setup(Bot::Hybrid, Some((Arc::clone(&nets[0].1), schemas())));
    let using = |text: &str| entrant(text).using(&nets).expect("found");
    let (plain, zero) = (
        using("brawler@9:nolock+h3"),
        using("brawler@9:nolock:prior=0+h3"),
    );
    let (base, on) = (
        using("brawler@9:nolock+neg"),
        using("brawler@9:nolock:prior=1+neg"),
    );
    let half = using("brawler@9:nolock:prior=0.5+neg");
    let (mut base_off, mut on_off, mut differing) = ((0, 0), (0, 0), 0);
    for seed in [50_000, 50_001, 50_002] {
        let one = play_game(&s, seed, &plain, &plain).expect("a game");
        let two = play_game(&s, seed, &zero, &zero).expect("a game");
        assert_eq!(fingerprint(&one), fingerprint(&two), "seed {seed}: off");
        let b = play_game(&s, seed, &base, &base).expect("a game");
        let o = play_game(&s, seed, &on, &on).expect("a game");
        let h = play_game(&s, seed, &half, &half).expect("a game");
        differing += usize::from(fingerprint(&b) != fingerprint(&o));
        differing += usize::from(fingerprint(&b) != fingerprint(&h));
        let (bo, oo) = (off_thumb(&b), off_thumb(&o));
        base_off = (base_off.0 + bo.0, base_off.1 + bo.1);
        on_off = (on_off.0 + oo.0, on_off.1 + oo.1);
    }
    assert!(differing >= 4, "the option changed {differing} of 6 games");
    let share = |(off, all): (u64, u64)| off as f64 / all.max(1) as f64;
    assert!(
        share(on_off) > share(base_off) + 0.1,
        "off thumb {:.2} with the prior, {:.2} without",
        share(on_off),
        share(base_off)
    );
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
