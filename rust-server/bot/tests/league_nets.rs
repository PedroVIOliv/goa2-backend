//! The league with a network per entrant (`brawler@9+armA`, `league --net NAME=FILE`): the suffix, the
//! errors, and that each team searches with its own network.

mod support;

use goa2::data::heroes;
use goa2::domain::state::GameType;
use goa2_bot::Style;
use goa2_bot::generate::GenerateError;
use goa2_bot::generate::league::{Bot, Entrant, GameResult, Setup, Tallies, play_game};
use goa2_bot::generate::nets::{load_all, parse_net_option};
use goa2_bot::generate::plan::{PRODUCTION_POOL, parse_pool};
use goa2_bot::human::parse_spec;
use goa2_bot::net::Net;
use goa2_bot::tensor::schema::Schemas;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn rede() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures/rede")
}

fn schemas() -> Schemas {
    Schemas::load(&rede()).expect("the schemas")
}

fn entrant(text: &str) -> Entrant {
    Entrant::parse(text).expect("a style")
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

/// The fixture network with the value head's output negated (weights and bias), written to `path`: the
/// same schemas and shapes, and a leaf that scores every position the other way round.
fn write_negated(path: &Path) {
    support::write_negated(path, &["value_head.3.weight", "value_head.3.bias"]);
}

/// The networks `h3` and `same` (both the fixture file) and `neg` (the negated one), loaded the way the
/// league loads them: once per file.
fn three_nets(test: &str) -> Vec<(String, Arc<Net>)> {
    let neg = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{test}-neg.goa2net"));
    write_negated(&neg);
    let h3 = rede().join("h3-b.goa2net");
    let loaded = load_all(&[&h3, &h3, &neg], &schemas()).expect("the networks");
    ["h3", "same", "neg"]
        .iter()
        .map(|n| n.to_string())
        .zip(loaded)
        .collect()
}

/// What a game leaves, to compare two games whole.
fn fingerprint(g: &GameResult) -> String {
    format!("{:?} {} {:?}", g.winner, g.rounds, g.sides)
}

/// `STYLE[@N][:nolock][:imagine][+NET]`: the name lands in the tweaks, the label keeps the whole text, the
/// other suffixes combine with it, and what is not a name stays in the style.
#[test]
fn a_net_suffix_names_the_entrants_network() {
    let a = entrant("brawler@9+armA");
    assert_eq!(a.label, "brawler@9+armA");
    assert_eq!(a.tweaks.iterations, Some(9));
    assert_eq!(a.tweaks.net.as_ref().map(|n| n.name.as_str()), Some("armA"));
    assert!(a.tweaks.net.as_ref().is_some_and(|n| n.net().is_none()));
    assert!(!a.tweaks.is_default(), "a network is a search tweak");
    assert_eq!(a.fixed(), Some(&Style::default()));
    let all = entrant("farmer@64:nolock:imagine+arm-B_2");
    assert_eq!(all.tweaks.iterations, Some(64));
    assert!(all.tweaks.nolock && all.tweaks.imagine.is_some());
    assert_eq!(
        all.tweaks.net.as_ref().map(|n| n.name.as_str()),
        Some("arm-B_2")
    );
    assert_eq!(all.fixed(), Some(&Style::farmer()));
    assert_eq!(entrant("mixed+x").fixed(), None);
    assert_eq!(
        entrant("sampled:3+x").style_of(1, 0),
        entrant("sampled:3").style_of(1, 0)
    );
    assert!(entrant("brawler").tweaks.net.is_none());
    // A file name with a `+` that is not followed by a name stays in the style.
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("a+b.json");
    std::fs::write(&path, Style::cautious().to_json().to_string()).expect("written");
    let read = entrant(&format!("file:{}", path.display()));
    assert_eq!(read.fixed(), Some(&Style::cautious()));
    assert!(read.tweaks.net.is_none());
    for bad in [
        "brawler+",
        "+armA",
        "brawler+a b",
        "brawler+arm:A",
        "brawler+armA:nolock",
        "brawler+armA@9",
        "brawler+a+b",
        "nobody+armA",
    ] {
        assert!(Entrant::parse(bad).is_err(), "{bad:?} parsed");
    }
    for (value, ok) in [
        ("armA=a.goa2net", true),
        ("a-b_1=/tmp/x", true),
        ("armA", false),
        ("=file", false),
        ("armA=", false),
        ("arm A=file", false),
        ("a:b=file", false),
        ("a+b=file", false),
    ] {
        assert_eq!(parse_net_option(value).is_ok(), ok, "{value:?}");
    }
}

/// Every error an entrant's network can meet is a `Result`: a name nobody gave, a file that is not
/// there or not a network, schemas the network was not trained with, a network in a search that has none.
#[test]
fn a_bad_network_is_an_input_error() {
    let nets = three_nets("errors");
    let known = &nets[..1];
    let error = entrant("brawler@9+armC")
        .using(known)
        .expect_err("armC is not there");
    let text = error.to_string();
    assert!(text.contains("armC") && text.contains("h3"), "{text}");
    assert!(entrant("brawler@9+armC").using(&[]).is_err());
    // An entrant with no `+NET` is left alone, whatever the list holds.
    let plain = entrant("brawler@9");
    assert_eq!(plain.clone().using(&[]).expect("plain"), plain);
    assert_eq!(plain.clone().using(known).expect("plain"), plain);
    // Found: it holds the very `Arc` of the list.
    let found = entrant("brawler+h3").using(&nets).expect("found");
    let held = found
        .tweaks
        .net
        .as_ref()
        .and_then(|n| n.net())
        .expect("a network");
    assert!(Arc::ptr_eq(held, &nets[0].1));
    // The same file under two names is one network in memory.
    assert!(Arc::ptr_eq(&nets[0].1, &nets[1].1));
    assert!(!Arc::ptr_eq(&nets[0].1, &nets[2].1));

    let h3 = rede().join("h3-b.goa2net");
    let schemas = schemas();
    let text = load_all(&[&h3, Path::new("/nonexistent/x.goa2net")], &schemas)
        .err()
        .expect("a missing file")
        .to_string();
    assert!(text.contains("/nonexistent/x.goa2net"), "{text}");
    let garbage = Path::new(env!("CARGO_TARGET_TMPDIR")).join("errors-garbage.goa2net");
    std::fs::write(&garbage, b"not a network").expect("written");
    let text = load_all(&[&garbage], &schemas)
        .err()
        .expect("not a network")
        .to_string();
    assert!(text.contains("errors-garbage.goa2net"), "{text}");
    // Schemas that are not the ones the network was trained with: the digest says so, and it is an
    // input error, for either of the two.
    let mut other = schemas.clone();
    other.value.digest = "not-the-digest".into();
    let error = load_all(&[&h3], &other).err().expect("other schemas");
    assert!(
        matches!(error, GenerateError::Option(_)),
        "an input error: {error}"
    );
    assert!(error.to_string().contains("schemas"), "{error}");
    let mut other = schemas.clone();
    other.decision.digest = "another".into();
    assert!(load_all(&[&h3, &h3], &other).is_err());

    // A network where there is no search to evaluate with is an error too, not a silent no-op.
    let unfound = entrant("brawler+h3");
    for bot in [Bot::Thumb, Bot::Classic] {
        let s = setup(bot, None);
        assert!(play_game(&s, 50_000, &unfound, &entrant("farmer")).is_err());
    }
    // The human yardstick has one network, `--model`: no suffix there.
    let s = setup(Bot::Hybrid, Some((Arc::clone(&nets[0].1), schemas)));
    assert!(parse_spec("hybrid:brawler@9+h3", &s).is_err());
    assert!(parse_spec("hybrid:brawler@9", &s).is_ok());
    // And a hybrid search whose network was never looked up.
    let text = play_game(&s, 50_000, &unfound, &entrant("farmer"))
        .expect_err("never found")
        .to_string();
    assert!(text.contains("h3") && text.contains("not loaded"), "{text}");
}

/// Two entrants that name the same file play exactly like `--model` does: the same games on the same
/// seeds, with every other option (`@N`, `:nolock`, `:imagine`) on top. The suffix only picks a network.
#[test]
fn entrants_with_one_file_play_like_one_model() {
    let nets = three_nets("same");
    let s = setup(Bot::Hybrid, Some((Arc::clone(&nets[0].1), schemas())));
    for (plain, named, seeds) in [
        ("brawler", "brawler+h3", &[50_000_u64, 50_001][..]),
        ("farmer@9:nolock", "farmer@9:nolock+same", &[50_001][..]),
        (
            "brawler@9:nolock:imagine",
            "brawler@9:nolock:imagine+h3",
            &[50_000][..],
        ),
    ] {
        let (plain, named) = (entrant(plain), entrant(named).using(&nets).expect("found"));
        for &seed in seeds {
            let one = play_game(&s, seed, &plain, &plain).expect("a game");
            let two = play_game(&s, seed, &named, &named).expect("a game");
            let mixed = play_game(&s, seed, &named, &plain).expect("a game");
            assert_eq!(fingerprint(&one), fingerprint(&two), "{}", named.label);
            assert_eq!(fingerprint(&one), fingerprint(&mixed), "{}", named.label);
        }
    }
    // The two names are two entrants of the league and the labels keep the suffixes.
    let table = Tallies::new(&[entrant("brawler@9+h3"), entrant("brawler@9+same")]);
    assert_eq!(table.labels, ["brawler@9+h3", "brawler@9+same"]);
}

/// Another network is another leaf, and each team searches with its own. The negated network scores
/// every leaf the other way round, so a search that really evaluates with it plays other games.
#[test]
fn another_network_changes_the_games() {
    let nets = three_nets("other");
    let s = setup(Bot::Hybrid, Some((Arc::clone(&nets[0].1), schemas())));
    let (h3, neg) = (
        entrant("brawler@9:nolock+h3").using(&nets).expect("found"),
        entrant("brawler@9:nolock+neg").using(&nets).expect("found"),
    );
    let games = |red: &Entrant, blue: &Entrant| -> String {
        [50_000_u64, 50_001, 50_002, 50_003]
            .iter()
            .map(|&seed| fingerprint(&play_game(&s, seed, red, blue).expect("a game")))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let (hh, hn, nh, nn) = (
        games(&h3, &h3),
        games(&h3, &neg),
        games(&neg, &h3),
        games(&neg, &neg),
    );
    assert_ne!(hh, hn, "the blue team ignored its network");
    assert_ne!(hh, nh, "the red team ignored its network");
    assert_ne!(nn, hn, "the red team searched with the blue team's network");
    assert_ne!(nn, nh, "the blue team searched with the red team's network");
    // The default network (`--model`) is `h3`: an entrant without a suffix plays like `+h3`.
    assert_eq!(
        games(&entrant("brawler@9:nolock"), &neg),
        hn,
        "no suffix is --model"
    );
}
