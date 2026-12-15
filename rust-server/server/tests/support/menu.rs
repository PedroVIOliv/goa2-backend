//! A bot's menu in a recorded live game, and what the server's own brain plays there: the h3-b network
//! laid out as the server expects it, the replay redone to the request, `Brain::build_in` with two workers
//! (`SearchConfig::classic`, the lock, as live). Shared by the fixed-position tests of the blunder notebook
//! (`r1t1.rs`, `next_step_line.rs`).
//!
//! `Reading` is the one measurement switch: how the lock reads the lines below the options. The server's
//! is `NextStep`.

// Each test file uses its own part of the module.
#![allow(dead_code)]

use flate2::read::GzDecoder;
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
use std::sync::atomic::{AtomicUsize, Ordering};

/// The production h3-b model's digest (the fixture manifest's).
const DIGEST: &str = "e4ddfcb5d856d1d6e83911408033921d6f7c01dc71a6a5971aacfc0b87a86d37";

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/fixtures")
}

/// The h3-b artifact in a folder of its own (the manifest, the schemas, and the converted weights
/// beside it), deleted at the end by exact name. Each `Model` has its own folder (the process id and a
/// counter): the tests of a file run in parallel, and one test's `Drop` must not delete the model
/// another test is still loading.
pub struct Model(PathBuf);

impl Model {
    pub fn new() -> Model {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("goa2-menu-{}-{n}", std::process::id()));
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

    pub fn load(&self) -> Arc<HybridModel> {
        let spec = format!("{}:{DIGEST}", self.0.join("h3-b-model").display());
        Arc::new(HybridModel::load(&spec, None).expect("the h3-b model loads"))
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// How the lock reads the lines below the options.
#[derive(Copy, Clone, Debug)]
pub enum Reading {
    /// The server's: the best line, when it is the next step of the same action.
    NextStep,
    /// As 12/12/2026: the best line, whatever it is.
    Any,
    /// As before: the options' means.
    Flat,
}

/// A bot's request in a recorded game: the game, the state, the hero and what was answered then.
pub struct Menu {
    pub game: Game,
    pub st: State,
    pub hero: u8,
    pub recorded: Value,
}

/// Redoes the recorded game `id` up to the first decision of `hero_id` that `wanted` accepts (it sees the
/// state before the record, and the record). `undo` is the replay's rewind option: the games that used
/// the rewind need it.
pub fn menu(id: &str, undo: bool, hero_id: &str, wanted: impl Fn(&State, &Value) -> bool) -> Menu {
    let path = fixtures().join("replays").join(format!("{id}.jsonl.gz"));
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
        human_offer_filter: 0,
    };
    let mut r: Replayed =
        replay::build_tracking(&setup, board, &heroes, GameOptions { undo }, 0, seats)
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
        if record.get("hero").and_then(Value::as_str) == Some(hero_id) && wanted(&r.st, record) {
            return Menu {
                game: r.game.clone(),
                st: r.st.clone(),
                hero,
                recorded: record["sel"].clone(),
            };
        }
        replay::apply(&mut r, record).expect("the record applies");
    }
    panic!("{id}: {hero_id} has no such decision");
}

impl Menu {
    pub fn request(&self) -> &Request {
        self.st.request.as_ref().expect("the menu")
    }

    /// What the live brain plays here: `seed` is the bot's seed, `style` the rule of thumb's, `reading`
    /// how the lock reads the lines (the server's: `Reading::NextStep`).
    pub fn plays(
        &self,
        model: &Arc<HybridModel>,
        seed: u64,
        iterations: u32,
        style: Style,
        reading: Reading,
    ) -> Sel {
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
        if let Brain::Search(bot) = &mut brain {
            match reading {
                Reading::NextStep => {}
                Reading::Any => bot.with_any_line(),
                Reading::Flat => bot.without_lines(),
            }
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
            Ok(Choice::Option(i)) => self.request().options[i],
            other => panic!("the brain did not pick an option: {other:?}"),
        }
    }
}
