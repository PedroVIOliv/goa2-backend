//! Round 1, turn 1 on the live server's search (docs/pesquisa/blunder-notebook.md, "The search valued
//! the fast travel by its average destination"): game 44c0f0bad03c, 3v3 on `forgotten_island`, five bots
//! of `ismcts`, three of which chose HOLD on their action menu and stayed in base.
//!
//! Each test redoes the replay to a bot's `ChooseAction` and asks the server's own brain
//! (`Brain::build_in`, two workers, the h3-b network as the leaf) what it plays there. The search is
//! `SearchConfig::classic` with the lock, as live; `SearchBot::without_lines` is the one measurement
//! switch, to show the position still reproduces the old play.

use flate2::read::GzDecoder;
use goa2::data::Action;
use goa2::domain::board::Board;
use goa2::domain::state::{Game, State};
use goa2::engine::replay::{self, Replayed};
use goa2::engine::session::GameOptions;
use goa2::engine::{Request, Sel};
use goa2_bot::{Memos, Style};
use goa2_server::bot_spec::{BotKind, Search};
use goa2_server::bots::{Choice, Owed};
use goa2_server::brain::{BotEnv, Brain, Ctx};
use goa2_server::model::{HybridModel, weights_file};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The production h3-b model's digest (the fixture manifest's).
const DIGEST: &str = "e4ddfcb5d856d1d6e83911408033921d6f7c01dc71a6a5971aacfc0b87a86d37";
const GAME: &str = "44c0f0bad03c";

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures")
}

/// The h3-b artifact in a folder of its own (the manifest, the schemas, and the converted weights
/// beside it), deleted at the end by exact name.
struct Model(PathBuf);

impl Model {
    fn new() -> Model {
        let dir = std::env::temp_dir().join(format!("goa2-r1t1-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let model = dir.join("h3-b-model");
        std::fs::create_dir_all(&model).expect("temporary folder");
        let rede = fixtures().join("rede");
        for name in [
            "manifest.json",
            "decision_schema.json",
            "stable_value_schema.json",
        ] {
            std::fs::copy(rede.join(name), model.join(name)).expect("fixture copy");
        }
        std::fs::copy(rede.join("h3-b.goa2net"), weights_file(&model)).expect("converted weights");
        Model(dir)
    }

    fn load(&self) -> Arc<HybridModel> {
        let spec = format!("{}:{DIGEST}", self.0.join("h3-b-model").display());
        Arc::new(HybridModel::load(&spec, None).expect("the h3-b model loads"))
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A bot's `ChooseAction` of round 1, turn 1 in the recorded game: the game, the state, the request
/// and what the bot answered then.
struct Menu {
    game: Game,
    st: State,
    hero: u8,
    recorded: Value,
}

fn menu(hero_id: &str) -> Menu {
    let path = fixtures().join("replays").join(format!("{GAME}.jsonl.gz"));
    let mut text = String::new();
    GzDecoder::new(std::fs::File::open(&path).expect("the replay"))
        .read_to_string(&mut text)
        .expect("a gzip file");
    let heroes = goa2::data::heroes().expect("the heroes");
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let setup = replay::Setup::parse(lines.next().expect("a setup line")).expect("a setup");
    let records: Vec<Value> = lines
        .map(|l| serde_json::from_str(l).expect("a record"))
        .collect();
    let board = Board::builtin(&setup.map).expect("the map");
    let seats = replay::BotSeats {
        tracks_reveals: true,
        offer_filter: u16::MAX,
    };
    let mut r: Replayed = replay::build_tracking(
        &setup,
        board,
        &heroes,
        GameOptions { undo: false },
        0,
        seats,
    )
    .expect("the game");
    let decisions: Vec<Value> = records
        .iter()
        .filter(|x| replay::is_decision(x))
        .cloned()
        .collect();
    let order = replay::effective_indices(&decisions, decisions.len()).expect("the rewinds");
    let hero = r
        .game
        .heroes
        .iter()
        .position(|g| g.id == hero_id)
        .expect("the hero") as u8;
    for record in order.iter().map(|&i| &decisions[i]) {
        let asks_action = r.st.round == 1
            && r.st.turn == 1
            && record.get("hero").and_then(Value::as_str) == Some(hero_id)
            && record.get("type").and_then(Value::as_str) == Some("input")
            && r.st
                .request
                .as_ref()
                .is_some_and(|q| format!("{:?}", q.kind) == "ChooseAction");
        if asks_action {
            return Menu {
                game: r.game.clone(),
                st: r.st.clone(),
                hero,
                recorded: record["sel"].clone(),
            };
        }
        replay::apply(&mut r, record).expect("the record applies");
    }
    panic!("{hero_id} has no action menu on round 1, turn 1");
}

impl Menu {
    fn request(&self) -> &Request {
        self.st.request.as_ref().expect("the menu")
    }

    /// What the live brain plays here: `seed` is the bot's seed, `style` the rule of thumb's, `lines`
    /// whether the lock reads the options' best lines (the live server: yes).
    fn plays(
        &self,
        model: &Arc<HybridModel>,
        seed: u64,
        iterations: u32,
        style: Style,
        lines: bool,
    ) -> Action {
        let game = Arc::new(self.game.clone());
        let memos = Memos::new(&game);
        let search = Search {
            iterations,
            timeout_seconds: 60.0,
            ..Search::default()
        };
        let env = BotEnv {
            workers: 2,
            hybrid: Some(Arc::clone(model)),
            style,
        };
        let mut brain = Brain::build_in(&game, BotKind::Ismcts, &search, seed, &env, &memos)
            .expect("an ismcts brain");
        if !lines && let Brain::Search(bot) = &mut brain {
            bot.without_lines();
        }
        let ctx = Ctx {
            game: Arc::clone(&game),
            memos,
            st: Arc::new(self.st.clone()),
            owed: Owed::Input {
                hero: self.hero,
                request_id: String::new(),
            },
            owned: vec![self.hero],
        };
        match brain.decide(&ctx) {
            Ok(Choice::Option(i)) => match self.request().options[i] {
                Sel::Action(a) => a,
                other => panic!("an action menu offered {other:?}"),
            },
            other => panic!("the brain did not pick an option: {other:?}"),
        }
    }
}

/// Where the notebook's three holds were: Sabina's menu, and Rowenna's and Bain's after it.
const MENUS: [&str; 3] = ["hero_sabina", "hero_rowenna", "hero_bain"];

#[test]
fn the_recorded_menus_offer_a_move_a_hold_and_a_fast_travel() {
    for hero in MENUS {
        let menu = menu(hero);
        assert_eq!(
            menu.request().options,
            [
                Sel::Action(Action::Movement),
                Sel::Action(Action::Hold),
                Sel::Action(Action::FastTravel)
            ],
            "{hero}"
        );
        assert_eq!(menu.recorded, "HOLD", "{hero} held in the recorded game");
    }
}

/// Simulations per worker: the live game's 800 (`R1T1_ITERATIONS` to try another). The best line
/// needs some destination of the fast travel with `MIN_VISITS` visits, and at 200 the fifty-odd
/// destinations get about five each: Sabina's menu still holds at some seeds there.
fn iterations() -> u32 {
    std::env::var("R1T1_ITERATIONS").map_or(800, |s| s.parse().expect("a number"))
}

const SEEDS: u64 = 2;

/// What the live game played: the style with the band knob on (`spread` was on then; it is off by
/// default since 12/12 and the fix has to hold either way).
fn live_game_style() -> Style {
    Style {
        spread: 2.0,
        ..Style::default()
    }
}

/// What the brain plays on each of the three menus, over `SEEDS` seeds: `(hero, seed, action)`.
fn plays_over_seeds(style: Style, lines: bool) -> Vec<(&'static str, u64, Action)> {
    let model = Model::new();
    let loaded = model.load();
    let mut out = Vec::new();
    for hero in MENUS {
        let menu = menu(hero);
        for seed in 0..SEEDS {
            let action = menu.plays(&loaded, 1000 + seed, iterations(), style, lines);
            out.push((hero, seed, action));
        }
    }
    out
}

/// The fix: on the three menus where the bots held in base, the live search (the lock reading each
/// option's best line) fast travels with every seed, with the style of the game and the default one.
#[test]
fn the_live_search_fast_travels_where_the_bots_held() {
    for style in [live_game_style(), Style::default()] {
        for (hero, seed, action) in plays_over_seeds(style, true) {
            assert_eq!(action, Action::FastTravel, "{hero}, seed {seed}, {style:?}");
        }
    }
}

/// The cause, still there with the old reading (each option worth its mean over everything explored
/// below it): the same search on the same positions with the line off leaves the fast travel for the
/// Hold, or the Movement, at some seed of some menu. Without it the test above would pass for nothing.
#[test]
fn read_by_the_means_the_search_leaves_the_fast_travel_on_these_menus() {
    let left: Vec<_> = plays_over_seeds(live_game_style(), false)
        .into_iter()
        .filter(|p| p.2 != Action::FastTravel)
        .collect();
    assert!(
        !left.is_empty(),
        "the old reading fast travelled every time"
    );
    eprintln!("left the fast travel: {left:?}");
}
