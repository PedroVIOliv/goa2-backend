//! The league with a network per entrant (`brawler@9+armA`, `league --net NAME=FILE`): the suffix.

mod support;

use goa2_bot::Style;
use goa2_bot::generate::league::Entrant;
use goa2_bot::generate::nets::parse_net_option;
use std::path::Path;

fn entrant(text: &str) -> Entrant {
    Entrant::parse(text).expect("a style")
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
