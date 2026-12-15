//! The blunder positions of the live games (`docs/pesquisa/blunder-notebook.md`, type P): a card with
//! an attack, committed with no target and spent as a plain move while the hand held a better card.
//!
//! Each position is a real game's state just before a bot committed its card, rebuilt from the
//! server's replay (the games carry no player names). The tests ask the rule of thumb to score the
//! hand: under `Style::legacy()` (the rule of thumb before the card economy) the wasteful card is
//! one of the favourites; under the default style it is not. The controls check what must not move:
//! an attack with a target still wins, and the cost of keeping a card vanishes on the last turn.
//!
//! The last tests are types R1 (the team piles up on one side in round 1) and J (a stop in the
//! jungle's far corner): the tile requests of the same games, and round 1 played by the rule of
//! thumb on their tables.

use flate2::read::GzDecoder;
use goa2::data::{Action, heroes};
use goa2::domain::board::{Board, Hex, Team, TileId};
use goa2::domain::state::{Game, GameType, State};
use goa2::engine::replay;
use goa2::engine::session::{GameOptions, selection_from_json};
use goa2::engine::{ReqKind, Sel};
use goa2_bot::agent::Move;
use goa2_bot::driver::Observer;
use goa2_bot::flanks::Flanks;
use goa2_bot::search::{Key, Material, SearchBot, SearchBotConfig, SearchConfig};
use goa2_bot::{Ask, Config, Limits, Style, Thumb, play};
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;

/// The four recorded games the notebook read (humans against bots, no player names).
const GAMES: [&str; 4] = [
    "34bff6e70583",
    "9d432a79c6de",
    "41e5a8172cbe",
    "945212ee020c",
];

fn replay_text(name: &str) -> String {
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

/// A planning decision of a recorded game: the state just before the hero committed its card.
struct Planning<'a> {
    game: &'a Game,
    st: &'a State,
    /// The hero's index.
    hero: u8,
    /// The hero's id as in the log (`hero_ursafar`).
    id: &'a str,
    /// The card that was committed (its id).
    chose: &'a str,
}

/// Redoes the game and calls `f` at every `commit`, with the state before it.
fn walk(name: &str, mut f: impl FnMut(&Planning)) {
    walk_records(name, |game, st, record| {
        let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
        let who = record.get("hero").and_then(Value::as_str).unwrap_or("");
        if kind == "commit"
            && let Some(hero) = game.heroes.iter().position(|g| g.id == who)
        {
            f(&Planning {
                game,
                st,
                hero: hero as u8,
                id: who,
                chose: record["card"].as_str().expect("a card"),
            });
        }
    });
}

/// Redoes the game and calls `f` at every decision record, with the state before it.
fn walk_records(name: &str, mut f: impl FnMut(&Game, &State, &Value)) {
    let text = replay_text(name);
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let setup = replay::Setup::parse(lines.next().expect("a setup line")).expect("a setup");
    let records: Vec<Value> = lines
        .map(|l| serde_json::from_str(l).expect("a record"))
        .collect();
    let board = Board::builtin(&setup.map).expect("the map");
    let heroes = heroes().expect("the heroes");
    let seats = replay::BotSeats {
        tracks_reveals: true,
        offer_filter: u16::MAX,
        human_offer_filter: 0,
    };
    let mut r =
        replay::build_tracking(&setup, board, &heroes, GameOptions { undo: true }, 0, seats)
            .expect("the game");
    let decisions: Vec<Value> = records
        .iter()
        .filter(|x| replay::is_decision(x))
        .cloned()
        .collect();
    let order = replay::effective_indices(&decisions, decisions.len()).expect("the rewinds");
    for record in order.iter().map(|&i| &decisions[i]) {
        f(&r.game, &r.st, record);
        replay::apply(&mut r, record).expect("the record applies");
    }
}

type Scores = Vec<(String, f64)>;

impl Planning<'_> {
    /// Each hand card's id and score under `style`, in the hand's order. The live server's
    /// configuration, the one whose scores are the search's prior.
    fn scores(&self, style: Style) -> Scores {
        let mut thumb = Thumb::new(self.game, 7, Config::live()).with_style(style);
        let mut out = Vec::new();
        thumb.score_hand(self.game, self.st, self.hero, &mut out);
        self.st.heroes[self.hero as usize]
            .hand
            .iter()
            .zip(out)
            .map(|(&c, s)| (self.game.cards[c as usize].id.clone(), s))
            .collect()
    }

    /// Where in the game: for the messages and for picking the plays of a list.
    fn at(&self, game: &str) -> String {
        format!(
            "{game} round {} turn {} {}",
            self.st.round, self.st.turn, self.id
        )
    }

    fn is(&self, game: &str, case: &(&str, u16, u8, &str)) -> bool {
        case.0 == game && case.1 == self.st.round && case.2 == self.st.turn && case.3 == self.id
    }
}

fn top(scores: &Scores) -> f64 {
    scores.iter().map(|s| s.1).fold(f64::NEG_INFINITY, f64::max)
}

fn score_of(scores: &Scores, card: &str) -> f64 {
    scores
        .iter()
        .find(|s| s.0 == card)
        .unwrap_or_else(|| panic!("{card} is not in the hand: {scores:?}"))
        .1
}

/// Does the card tie with the best? (The lock sees the scores within 1e-9 of the top as one
/// favourite.)
fn is_favourite(scores: &Scores, card: &str) -> bool {
    score_of(scores, card) >= top(scores) - 1e-9
}

/// The plays of type P with a better card in hand (game, round, turn, hero), in the notebook's
/// order, and whether the rule of thumb itself had the wasteful card among its favourites (the
/// second, Dodger's, was the search overriding the rule of thumb's skill).
const CASES: [(&str, u16, u8, &str, bool); 13] = [
    ("34bff6e70583", 1, 3, "hero_ursafar", true),
    ("34bff6e70583", 2, 2, "hero_dodger", false),
    ("34bff6e70583", 3, 3, "hero_ursafar", true),
    ("34bff6e70583", 5, 2, "hero_dodger", true),
    ("34bff6e70583", 6, 2, "hero_ursafar", true),
    ("34bff6e70583", 6, 4, "hero_dodger", true),
    ("9d432a79c6de", 2, 3, "hero_takahide", true),
    ("41e5a8172cbe", 1, 2, "hero_xargatha", true),
    ("41e5a8172cbe", 2, 2, "hero_xargatha", true),
    ("945212ee020c", 1, 4, "hero_rowenna", true),
    ("945212ee020c", 2, 2, "hero_sabina", true),
    ("945212ee020c", 2, 3, "hero_brogan", true),
    ("945212ee020c", 4, 3, "hero_sabina", true),
];

/// The play of the notebook's list that is no longer a mistake once the hand is read whole: Rowenna
/// on turn 3 with two cards left, the gold Code of Chivalry (Move 1) against the red Fair Share
/// (Move 4), the enemy hero next to her. The red card is the hand's one good defender (defense 6
/// against the gold card's 2) and the walk is a single hex, so the gold card is the one to spend.
const DEFENDER_KEPT: (&str, u16, u8, &str) = ("945212ee020c", 4, 3, "hero_rowenna");

/// The red card that advances: Ursafar's Prey Drive walks three hexes toward the minions at the
/// wave, with the silver Angry Roar in hand (the notebook listed it, Jonathan's ruling says
/// spending a red card to advance is fine).
const RED_ADVANCE: (&str, u16, u8, &str) = ("34bff6e70583", 2, 3, "hero_ursafar");

/// The two plays of the notebook's list that Jonathan ruled fine: the last turn of the round with
/// only the gold and the silver card left (Brogan's gold Onslaught against Bulwark, Rowenna's gold
/// Code of Chivalry against Throw the Gauntlet).
const LAST_TURN_GOLD_AND_SILVER: [(&str, u16, u8, &str); 2] = [
    ("34bff6e70583", 1, 4, "hero_brogan"),
    ("41e5a8172cbe", 1, 4, "hero_rowenna"),
];

/// In each position the wasteful card was a favourite of the old rule of thumb (it scored the same
/// as the skill and as the better mover), and it no longer is.
#[test]
fn the_wasteful_card_of_each_blunder_is_no_longer_a_favourite() {
    let mut seen = 0;
    for game in GAMES {
        walk(game, |p| {
            let Some(&(.., thumb_agreed)) =
                CASES.iter().find(|c| p.is(game, &(c.0, c.1, c.2, c.3)))
            else {
                return;
            };
            seen += 1;
            let (old, new) = (p.scores(Style::legacy()), p.scores(Style::default()));
            if thumb_agreed {
                assert!(
                    is_favourite(&old, p.chose),
                    "{}: {} was not a favourite before: {old:?}",
                    p.at(game),
                    p.chose
                );
            }
            assert!(
                !is_favourite(&new, p.chose),
                "{}: {} is still a favourite: {new:?}",
                p.at(game),
                p.chose
            );
            // By a margin the lock sees, not by a rounding error.
            assert!(
                top(&new) - score_of(&new, p.chose) >= 0.2,
                "{}: {new:?}",
                p.at(game)
            );
        });
    }
    assert_eq!(seen, CASES.len());
}

/// On the last turn with only the gold and the silver card left, spending the gold card on a move
/// is allowed: nothing keeps it for a later turn (with only the keep knobs on, every score is the
/// old one), and the silver card's skill is not pushed out of its reach either (the search
/// decides between them, as before).
#[test]
fn the_gold_card_may_move_on_the_last_turn_with_only_gold_and_silver_left() {
    let keep = Style {
        keep_attack: 3.0,
        keep_gold: 3.0,
        keep_guard: 1.0,
        ..Style::legacy()
    };
    let mut seen = 0;
    for game in GAMES {
        walk(game, |p| {
            if !LAST_TURN_GOLD_AND_SILVER.iter().any(|c| p.is(game, c)) {
                return;
            }
            seen += 1;
            assert_eq!(p.scores(keep), p.scores(Style::legacy()), "{}", p.at(game));
            let new = p.scores(Style::default());
            assert!(
                top(&new) - score_of(&new, p.chose) < 1.0,
                "{}: {new:?}",
                p.at(game)
            );
        });
    }
    assert_eq!(seen, LAST_TURN_GOLD_AND_SILVER.len());
}

/// With an enemy hero next to her, the best defender stays in hand: the red card is not spent
/// before the gold one (without `keep_guard` it would be, by a third of a point).
#[test]
fn the_best_defender_is_kept_before_the_gold_card_when_an_enemy_hero_is_next_to_it() {
    let mut seen = false;
    walk(DEFENDER_KEPT.0, |p| {
        if !p.is(DEFENDER_KEPT.0, &DEFENDER_KEPT) {
            return;
        }
        seen = true;
        let new = p.scores(Style::default());
        assert!(
            score_of(&new, "fair_share") <= score_of(&new, "code_of_chivalry") + 1e-9,
            "{new:?}"
        );
        let unguarded = p.scores(Style {
            keep_guard: 0.0,
            ..Style::default()
        });
        assert!(
            score_of(&unguarded, "fair_share") > score_of(&unguarded, "code_of_chivalry") + 0.3,
            "{unguarded:?}"
        );
    });
    assert!(seen);
}

/// Advancing to the wave with a red card is fine: Prey Drive's three hexes toward the minions
/// are not pushed out of reach of the silver card's skill, and score above the gold card's move.
#[test]
fn a_red_card_may_advance_to_the_wave() {
    let mut seen = false;
    walk(RED_ADVANCE.0, |p| {
        if !p.is(RED_ADVANCE.0, &RED_ADVANCE) {
            return;
        }
        seen = true;
        let new = p.scores(Style::default());
        assert_eq!(p.chose, "prey_drive");
        assert!(top(&new) - score_of(&new, "prey_drive") < 1.0, "{new:?}");
        assert!(
            score_of(&new, "prey_drive") > score_of(&new, "claws_that_catch") + 0.5,
            "{new:?}"
        );
    });
    assert!(seen);
}

/// An attack with a target still wins: wherever a card of the old rule of thumb had an attack to
/// make (a score from the attack's premium up), the best card now is one of those.
#[test]
fn an_attack_with_a_target_still_wins() {
    let mut attacks = 0;
    for game in GAMES {
        walk(game, |p| {
            let (old, new) = (p.scores(Style::legacy()), p.scores(Style::default()));
            if top(&old) < 14.0 {
                return;
            }
            attacks += 1;
            let best = new
                .iter()
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .expect("a hand");
            assert!(
                score_of(&old, &best.0) >= 14.0,
                "{}: the attack was {old:?}, now {new:?}",
                p.at(game)
            );
        });
    }
    assert!(attacks >= 20, "only {attacks} plans with an attack to make");
}

/// The cost of keeping a card is 0 on the last turn of the round and grows with the turns left:
/// with only the two keep knobs on, every card scores as before on turn 4, and the cards that were
/// kept for an attack that has no target now lose all of the knob on turn 1, two thirds on turn 2
/// and a third on turn 3.
#[test]
fn the_cost_of_keeping_a_card_vanishes_on_the_last_turn() {
    let keep = Style {
        keep_attack: 2.0,
        keep_gold: 1.0,
        ..Style::legacy()
    };
    // The most a card loses on each turn, and whether some card lost anything.
    let mut most = [0.0f64; 4];
    for game in GAMES {
        walk(game, |p| {
            let (old, new) = (p.scores(Style::legacy()), p.scores(keep));
            let turn = p.st.turn as usize - 1;
            for (o, n) in old.iter().zip(&new) {
                assert!(n.1 <= o.1, "keeping never raises a score: {o:?} {n:?}");
                most[turn] = most[turn].max(o.1 - n.1);
            }
        });
    }
    assert_eq!(most[3], 0.0, "{most:?}");
    for (turn, left) in [(0, 3.0), (1, 2.0), (2, 1.0)] {
        assert!((most[turn] - left).abs() < 1e-9, "{most:?}");
    }
}

/// With every card-economy knob at 0 the scores are the old rule of thumb's, whatever the flee
/// threshold: in every planning of the four games.
#[test]
fn with_every_knob_at_zero_the_scores_are_the_old_ones() {
    let zero = Style {
        flee_threat: 9.0,
        ..Style::legacy()
    };
    for game in GAMES {
        walk(game, |p| {
            assert_eq!(p.scores(Style::legacy()), p.scores(zero), "{}", p.at(game));
        });
    }
}

// --- Types R1 and J: where a hero goes in round 1 ---------------------------------------------

/// The band and the pocket only decide where a hero goes: no card's score in the four games reads
/// them, so the plans (and the human yardstick's plan row) are what the card economy left.
#[test]
fn the_places_do_not_change_what_a_card_is_worth() {
    let without = Style {
        spread: 0.0,
        pocket: 0.0,
        ..Style::default()
    };
    for game in GAMES {
        walk(game, |p| {
            assert_eq!(
                p.scores(Style::default()),
                p.scores(without),
                "{}",
                p.at(game)
            );
        });
    }
}

/// What the rule of thumb in `style` thinks of each tile of a tile request: `(tile, score)` in the
/// options' order, answering as `hero`.
fn tile_scores(game: &Game, st: &State, hero: u8, style: Style) -> Vec<(TileId, f64)> {
    let req = st.request.as_ref().expect("a request");
    let mut st = st.clone();
    st.events.numbers = true;
    let mut thumb = Thumb::new(game, 7, Config::live()).with_style(style);
    let mut scores = Vec::new();
    let ask = Ask {
        request: req,
        owned: &[hero],
        owner: hero,
    };
    thumb
        .answer_scored(game, &st, &ask, Some(&mut scores))
        .expect("an answer");
    req.options
        .iter()
        .zip(scores)
        .map(|(o, s)| match o {
            Sel::Hex(h) => (game.board.tile_at(*h).expect("a tile"), s.expect("a score")),
            other => panic!("not a tile: {other:?}"),
        })
        .collect()
}

/// The top-scoring tiles (within the lock's 1e-9) of `tile_scores`.
fn favourites(scores: &[(TileId, f64)]) -> Vec<TileId> {
    let top = scores.iter().map(|s| s.1).fold(f64::NEG_INFINITY, f64::max);
    scores
        .iter()
        .filter(|s| s.1 >= top - 1e-9)
        .map(|s| s.0)
        .collect()
}

/// The two stops in the blue jungle's far corner: Garrus (9d432a79c6de) and Xargatha (41e5a8172cbe)
/// fast-travelled to (-2, 4) on round 1, turn 1 (Jonathan: "it does not make any sense").
const POCKET_STOPS: [(&str, &str); 2] = [
    ("9d432a79c6de", "hero_garrus"),
    ("41e5a8172cbe", "hero_xargatha"),
];

/// Garrus' and Xargatha's round 1 fast travel: the old rule of thumb has the pocket (-2, 4) among
/// its favourites, the new one never ends there and picks a tile that touches the battle zone.
#[test]
fn garrus_and_xargatha_no_longer_fast_travel_into_the_pocket() {
    let mut seen = 0;
    for (name, who) in POCKET_STOPS {
        walk_records(name, |game, st, record| {
            let hero = game.heroes.iter().position(|g| g.id == who).unwrap() as u8;
            let hex_request = st
                .request
                .as_ref()
                .is_some_and(|r| r.kind == ReqKind::SelectHex);
            if (st.round, st.turn) != (1, 1)
                || record["hero"] != who
                || record["type"] != "input"
                || !hex_request
            {
                return;
            }
            let flanks = Flanks::new(game);
            let Some(Sel::Hex(chose)) = selection_from_json(game, st, hero, &record["sel"]) else {
                return;
            };
            let chose = game.board.tile_at(chose).expect("a tile");
            assert!(
                flanks.is_pocket(chose),
                "{name}: the game stopped in the pocket"
            );
            seen += 1;
            let old = tile_scores(game, st, hero, Style::legacy());
            assert!(
                favourites(&old).contains(&chose),
                "{name}: the old rule of thumb did not favour the pocket tile"
            );
            let new = tile_scores(game, st, hero, Style::default());
            assert!(
                favourites(&new).iter().all(|&t| !flanks.is_pocket(t)),
                "{name}: the new rule of thumb still favours the pocket"
            );
            // Not a fluke of one tile: no pocket tile is within a point of the best one.
            let top = new.iter().map(|s| s.1).fold(f64::NEG_INFINITY, f64::max);
            assert!(
                new.iter()
                    .filter(|s| flanks.is_pocket(s.0))
                    .all(|s| s.1 < top - 1.0),
                "{name}: {new:?}"
            );
        });
    }
    assert_eq!(seen, POCKET_STOPS.len());
}

/// In the four games, at every tile request of round 1 that offers a pocket tile and a tile of the
/// same zone that is not one, the new rule of thumb's favourite is not a pocket.
#[test]
fn a_pocket_is_never_the_favourite_when_the_zone_has_another_tile() {
    let mut asked = 0;
    for game_name in GAMES {
        walk_records(game_name, |game, st, record| {
            let Some(req) = st.request.as_ref() else {
                return;
            };
            let Some(hero) = record
                .get("hero")
                .and_then(Value::as_str)
                .and_then(|who| game.heroes.iter().position(|g| g.id == who))
            else {
                return;
            };
            if st.round != 1 || req.kind != ReqKind::SelectHex {
                return;
            }
            let flanks = Flanks::new(game);
            let scores = tile_scores(game, st, hero as u8, Style::default());
            let zone = |t: TileId| game.board.tile(t).zone;
            for &(pocket, _) in scores.iter().filter(|s| flanks.is_pocket(s.0)) {
                if scores
                    .iter()
                    .any(|s| zone(s.0) == zone(pocket) && !flanks.is_pocket(s.0))
                {
                    asked += 1;
                    assert!(
                        !favourites(&scores).contains(&pocket),
                        "{game_name}: a pocket is the favourite of {scores:?}"
                    );
                }
            }
        });
    }
    assert!(asked > 0, "no tile request offered a pocket");
}

/// Reads, as a game goes by, the bands each team has set out to after turn 1 of round 1 (its
/// destinations: where each hero went, outside its base).
struct FirstDestinations<'a> {
    flanks: &'a Flanks,
    /// Per team (`Team::index`): the bands, once turn 1 is over.
    set_out: Option<[u32; 2]>,
}

impl Observer for FirstDestinations<'_> {
    fn decision(&mut self, game: &Game, st: &State, _mv: &Move) {
        if self.set_out.is_none() && (st.round, st.turn) == (1, 2) {
            let bands = |team| self.flanks.taken(game, st, team, None).count_ones();
            self.set_out = Some([bands(Team::Red), bands(Team::Blue)]);
        }
    }
}

/// What round 1 played by the rule of thumb in `style` on the table of `game_name` gives, over `seeds`
/// and both teams: the bands the teams set out to on turn 1, the bands of the battle zone they hold at
/// the end of the round, and how many teams that adds up.
fn round_one_bands(game_name: &str, style: Style, seeds: std::ops::Range<u64>) -> [u32; 3] {
    let text = replay_text(game_name);
    let setup = replay::Setup::parse(text.lines().next().expect("a setup line")).expect("a setup");
    let heroes = heroes().expect("the heroes");
    let red: Vec<&str> = setup.red.iter().map(String::as_str).collect();
    let blue: Vec<&str> = setup.blue.iter().map(String::as_str).collect();
    let [mut first, mut end, mut teams] = [0; 3];
    for seed in seeds {
        let (game, mut st) =
            goa2_bot::create(&heroes, &setup.map, &red, &blue, GameType::Long, seed)
                .expect("the game");
        let mut thumb = Thumb::new(&game, seed, Config::live()).with_style(style);
        let limits = Limits {
            max_rounds: Some(1),
            ..Limits::default()
        };
        let flanks = Flanks::new(&game);
        let mut watch = FirstDestinations {
            flanks: &flanks,
            set_out: None,
        };
        play(&game, &mut st, &mut thumb, limits, &mut watch).expect("round 1");
        assert_eq!(st.round, 2);
        let set_out = watch.set_out.expect("turn 1 ended");
        for team in [Team::Red, Team::Blue] {
            first += set_out[team.index()];
            end += flanks.covered(&game, &st, team);
            teams += 1;
        }
    }
    [first, end, teams]
}

/// The four tables of the live games, three heroes a side, played through round 1 by the rule of
/// thumb at every seat. The old one sends a team to one or two sides (Jonathan: "everybody piles up on
/// one side"); the new one gives every hero a side of its own on turn 1, and the teams keep more of
/// the bands to the end of the round (heroes get defeated or hold back, so not all three).
#[test]
fn a_team_of_three_covers_three_bands_in_round_one() {
    let (mut old, mut new) = ([0; 3], [0; 3]);
    for game in GAMES {
        let (a, b) = (
            round_one_bands(game, Style::legacy(), 0..12),
            // The knob on (off by default since 12/12, see `Style::spread`).
            round_one_bands(
                game,
                Style {
                    spread: 2.0,
                    ..Style::default()
                },
                0..12,
            ),
        );
        assert_eq!(a[2], b[2]);
        for i in 0..3 {
            old[i] += a[i];
            new[i] += b[i];
        }
    }
    let mean = |n: [u32; 3], i: usize| f64::from(n[i]) / f64::from(n[2]);
    eprintln!(
        "turn 1: {:.2} bands before, {:.2} after; end of round 1: {:.2} before, {:.2} after ({} teams)",
        mean(old, 0),
        mean(new, 0),
        mean(old, 1),
        mean(new, 1),
        new[2]
    );
    assert!(mean(new, 0) >= 2.8, "{:.2}", mean(new, 0));
    assert!(
        mean(new, 0) >= mean(old, 0) + 0.6,
        "{:.2} {:.2}",
        mean(old, 0),
        mean(new, 0)
    );
    assert!(
        mean(new, 1) >= mean(old, 1) + 0.4,
        "{:.2} {:.2}",
        mean(old, 1),
        mean(new, 1)
    );
}

// --- The card for the round 1 fast travel (game 44c0f0bad03c, 12/12) ------------------------------------

/// The live game of 12/12: on round 1, turn 1 all five bots committed their blue card and then
/// fast travelled or held, so the card's move (blue 3 or 2, green 2) went unused. Jonathan: the green
/// card, which moves least, is the one to spend on a fast travel; the blue usually moves one more and
/// is worth keeping. Sabina, Bain and Brynn had a green card that moves one hex less than the blue one.
const GREEN_BEFORE_BLUE: [(&str, &str, &str); 3] = [
    ("hero_sabina", "troop_movement", "listen_up"),
    ("hero_bain", "close_call", "a_game_of_chance"),
    ("hero_brynn", "bear_trap", "tread_lightly"),
];

#[test]
fn the_green_card_is_spent_on_the_round_one_fast_travel_before_the_blue_one() {
    const LIVE: &str = "44c0f0bad03c";
    let mut seen = 0;
    walk(LIVE, |p| {
        if p.st.round != 1 || p.st.turn != 1 {
            return;
        }
        let Some(&(_, green, blue)) = GREEN_BEFORE_BLUE.iter().find(|c| c.0 == p.id) else {
            return;
        };
        seen += 1;
        assert_eq!(p.chose, blue, "the bot played the blue card");
        // Before the knob (the default of the morning): the blue card is the favourite, by the quarter
        // point its longer move earned.
        let before = p.scores(Style {
            keep_move: 0.0,
            ..Style::default()
        });
        assert!(
            is_favourite(&before, blue) && !is_favourite(&before, green),
            "{}: {before:?}",
            p.at(LIVE)
        );
        // Under the old rule of thumb the two tie.
        let old = p.scores(Style::legacy());
        assert!(
            is_favourite(&old, blue) && is_favourite(&old, green),
            "{}: {old:?}",
            p.at(LIVE)
        );
        // Now the green card is the favourite, by a margin the lock sees, and nothing else leads.
        let new = p.scores(Style::default());
        assert!(is_favourite(&new, green), "{}: {new:?}", p.at(LIVE));
        assert!(
            score_of(&new, green) - score_of(&new, blue) >= 0.25,
            "{}: {new:?}",
            p.at(LIVE)
        );
    });
    assert_eq!(seen, GREEN_BEFORE_BLUE.len());
}

/// Where the green and the blue card move the same (Wuk: 2 and 2) the knob has nothing to say, and the
/// silver cards, which cannot fast travel, never overtake the card that does.
#[test]
fn the_knob_leaves_equal_cards_and_the_silver_ones_alone() {
    let mut seen = 0;
    walk("44c0f0bad03c", |p| {
        if p.st.round != 1 || p.st.turn != 1 || p.id != "hero_wuk" {
            return;
        }
        seen += 1;
        let new = p.scores(Style::default());
        assert_eq!(
            score_of(&new, "toss_away"),
            score_of(&new, "gifts_of_nature"),
            "{new:?}"
        );
        for (card, score) in &new {
            if card != "toss_away" && card != "gifts_of_nature" {
                assert!(
                    *score <= score_of(&new, "toss_away") - 0.2,
                    "{card}: {new:?}"
                );
            }
        }
        // And a card with no fast travel to spend is scored as it was.
        let before = p.scores(Style {
            keep_move: 0.0,
            ..Style::default()
        });
        assert_eq!(
            score_of(&new, "mystic_saplings"),
            score_of(&before, "mystic_saplings")
        );
    });
    assert_eq!(seen, 1);
}

// --- Attacks into a block: the knobs on the decisions of the recorded games ---------------------

/// Every recorded game of the folder, the humans' and the bots', and game a6525d02dc66 (the notebook's
/// "attacks into a block").
const RECORDED: [&str; 13] = [
    "076f224b79f2",
    "206835618227",
    "34bff6e70583",
    "41e5a8172cbe",
    "44c0f0bad03c",
    "4aa7a270ccab",
    "8ea6a1597695",
    "945212ee020c",
    "9d432a79c6de",
    "a6525d02dc66",
    "ab482f6d7775",
    "e0c5bcd33d9f",
    "fd88f5cd1711",
];

/// The block knobs at `weight`, the rest as the legacy rule of thumb.
fn blocks(plan: f64, menu: f64, target: f64) -> Style {
    Style {
        block_plan: plan,
        block_menu: menu,
        block_target: target,
        ..Style::legacy()
    }
}

/// The scores the rule of thumb gives the options of the pending request, when a hero is asked.
fn request_scores(game: &Game, st: &State, style: Style) -> Option<(ReqKind, Vec<f64>)> {
    let req = st.request.as_ref()?;
    let goa2::engine::Player::Hero(hero) = req.player else {
        return None;
    };
    let mut thumb = Thumb::new(game, 7, Config::live()).with_style(style);
    let mut scores = Vec::new();
    let ask = Ask {
        request: req,
        owned: &[hero],
        owner: hero,
    };
    thumb.answer_scored(game, st, &ask, Some(&mut scores))?;
    Some((
        req.kind,
        scores.into_iter().map(|s| s.unwrap_or(0.0)).collect(),
    ))
}

/// What a knob may do to a score: take off at most its weight, never add, and nothing at all while it is
/// 0. Over every planning, every action menu and every pick of a unit in the recorded games, with each
/// knob alone at 3: some score drops (the knob is read where it should be) and none moves any other way.
#[test]
fn a_block_knob_only_takes_points_off_and_no_more_than_its_weight() {
    let weight = 3.0;
    // plan, menu, target: the kinds of request each one may change.
    let knobs: [(&str, Style, &[ReqKind]); 3] = [
        ("plan", blocks(weight, 0.0, 0.0), &[]),
        ("menu", blocks(0.0, weight, 0.0), &[ReqKind::ChooseAction]),
        (
            "target",
            blocks(0.0, 0.0, weight),
            // (and the plain attack's score reads the best target's, a tenth of it)
            &[
                ReqKind::SelectUnit,
                ReqKind::SelectUnitOrToken,
                ReqKind::ChooseAction,
            ],
        ),
    ];
    let mut drops = [0u32; 3];
    let mut compared = [0u32; 3];
    for name in RECORDED {
        walk_records(name, |game, st, record| {
            let is_commit = record.get("type").and_then(Value::as_str) == Some("commit");
            for (k, (label, style, kinds)) in knobs.iter().enumerate() {
                let (old, new) = if is_commit && *label == "plan" {
                    let who = record.get("hero").and_then(Value::as_str).unwrap_or("");
                    let Some(hero) = game.heroes.iter().position(|g| g.id == who) else {
                        continue;
                    };
                    let score = |style: Style| {
                        let mut thumb = Thumb::new(game, 7, Config::live()).with_style(style);
                        let mut out = Vec::new();
                        thumb.score_hand(game, st, hero as u8, &mut out);
                        out
                    };
                    (score(Style::legacy()), score(*style))
                } else if !is_commit && *label != "plan" {
                    let (Some((kind, old)), Some((_, new))) = (
                        request_scores(game, st, Style::legacy()),
                        request_scores(game, st, *style),
                    ) else {
                        continue;
                    };
                    if !kinds.contains(&kind) {
                        assert_eq!(old, new, "{name}: {label} changed a {kind:?}");
                        continue;
                    }
                    (old, new)
                } else {
                    continue;
                };
                assert_eq!(old.len(), new.len());
                for (o, n) in old.iter().zip(&new) {
                    compared[k] += 1;
                    assert!(
                        *n <= *o + 1e-9 && *n >= *o - weight - 1e-9,
                        "{name}: the {label} knob moved {o} to {n}"
                    );
                    drops[k] += u32::from(*n < *o - 1e-9);
                }
            }
        });
    }
    println!("scores compared {compared:?}, lowered {drops:?} (plan, menu, target)");
    for (k, (label, ..)) in knobs.iter().enumerate() {
        assert!(
            compared[k] > 100,
            "{label}: {} scores compared",
            compared[k]
        );
        assert!(drops[k] > 0, "{label}: no score was ever lowered");
    }
}

// --- the lock reads a line only when it is the next step of the action (notebook: "The lock read a
// line that was the next turn's planning") ----------------------------------------------------------

/// The live search (`SearchConfig::classic`, one worker, the material leaf) at hero `hero_id`'s first
/// request of `kind` in `round`, `turn` (with `kind` `None`, at the hero's first planning of that turn):
/// each root option's key, whether the lock may read a line below it, and the keys revealed below it.
fn root_below(
    name: &str,
    round: u16,
    turn: u8,
    hero_id: &str,
    kind: Option<ReqKind>,
) -> Vec<(Key, bool, Vec<Key>)> {
    let mut found = None;
    walk_records(name, |game, st, record| {
        let at = record.get("hero").and_then(Value::as_str) == Some(hero_id)
            && st.round == round
            && st.turn == turn
            && match kind {
                Some(k) => st.request.as_ref().is_some_and(|q| q.kind == k),
                None => record.get("type").and_then(Value::as_str) == Some("commit"),
            };
        if !at || found.is_some() {
            return;
        }
        let hero = game
            .heroes
            .iter()
            .position(|g| g.id == hero_id)
            .expect("the hero") as u8;
        let magnitude = 7u64.to_be_bytes();
        let base = Config {
            try_upgrades: false,
            ..Config::production()
        };
        let thumb = |c: Config| Thumb::for_team(game, &magnitude, c);
        let cfg = SearchBotConfig {
            search: SearchConfig::classic(400, 2),
            seed: magnitude.to_vec(),
            workers: 1,
            timeout: None,
        };
        let mut bot = SearchBot::single(
            cfg,
            thumb(base),
            Some(thumb(Config {
                exact_cards: true,
                ..base
            })),
            thumb(Config {
                try_upgrades: true,
                ..base
            }),
            Material,
        );
        let owned = [hero];
        match st.request.as_ref().filter(|_| kind.is_some()) {
            Some(request) => {
                let ask = Ask {
                    request,
                    owned: &owned,
                    owner: hero,
                };
                bot.decide_answer(game, st, &ask).expect("the search");
            }
            None => {
                bot.decide_plan(game, st, hero).expect("the search");
            }
        }
        found = Some(
            bot.root_detail()
                .into_iter()
                .map(|b| {
                    let below = b.below.iter().map(|(k, _)| *k).collect();
                    (b.key, b.next_step, below)
                })
                .collect(),
        );
    });
    found.expect("the position is in the game")
}

fn hex_key(q: i8, r: i8) -> Key {
    Key::Sel(Sel::Hex(Hex { q, r }))
}

/// Swift, round 6, turn 4 (game 5b3051a7ad94): after (9,-7) the next decision is the next round's
/// planning, a card of her hand, not a step of this action; after the other two hexes it is the fast
/// travel's destination, the very next decision of the same hero. The lock may read a line only below the
/// two.
#[test]
fn the_line_below_a_hex_that_ends_the_turn_is_not_the_next_step() {
    let roots = root_below("5b3051a7ad94", 6, 4, "hero_swift", Some(ReqKind::SelectHex));
    assert_eq!(roots.len(), 3, "three hexes: {roots:?}");
    for (key, next_step, below) in &roots {
        assert!(!below.is_empty(), "{key:?} revealed nothing below");
        if *key == hex_key(9, -7) {
            assert!(!next_step, "(9,-7) reads a line");
            assert!(
                below.iter().all(|k| matches!(k, Key::Card(_))),
                "(9,-7): {below:?}"
            );
        } else {
            assert!(next_step, "{key:?} reads no line");
            assert!(
                below
                    .iter()
                    .all(|k| matches!(k, Key::Sel(Sel::Hex(_)) | Key::Skip)),
                "{key:?}: {below:?}"
            );
        }
    }
}

/// Round 1, turn 1 (game 44c0f0bad03c, Sabina): the fast travel's destinations and the walk's are the next
/// step of the action, so the lock reads the fast travel by its best line (the fix of 12/12).
#[test]
fn the_destinations_of_a_fast_travel_and_a_walk_are_the_next_step() {
    let roots = root_below(
        "44c0f0bad03c",
        1,
        1,
        "hero_sabina",
        Some(ReqKind::ChooseAction),
    );
    for action in [Action::FastTravel, Action::Movement] {
        let (_, next_step, below) = roots
            .iter()
            .find(|(k, ..)| *k == Key::Sel(Sel::Action(action)))
            .unwrap_or_else(|| panic!("{action:?} is not a root option: {roots:?}"));
        assert!(*next_step, "{action:?} reads no line");
        assert!(below.len() > 1, "{action:?} revealed {below:?}");
    }
}

/// A planning root never has a line: whatever follows a card is the others' cards and, in the turn,
/// other heroes' actions.
#[test]
fn a_card_has_no_line() {
    let roots = root_below("5b3051a7ad94", 6, 4, "hero_swift", None);
    assert!(roots.len() > 1);
    assert!(
        roots.iter().all(|(_, next_step, _)| !next_step),
        "{roots:?}"
    );
}
