//! A generator game, from `create` to the published folder (`generate_npz_game`).

use crate::driver::{Limits, Reason, play};
use crate::generate::agent::{Notes, Production};
use crate::generate::plan::GameSpec;
use crate::generate::seed::Identity;
use crate::generate::writer::{Published, Writer};
use crate::generate::{GenerateError, Shared};
use crate::search::{HybridLeaf, NetValue};
use crate::tensor::decision::Translator;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;

/// What a game gave.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Played {
    /// The folder is published.
    Published {
        published: Published,
        winner: &'static str,
        rounds: u16,
        decisions: u32,
    },
    /// The game ended without a publishable winner (went past the round or loop cap): nothing was
    /// recorded, as in Python.
    Cut { reason: &'static str, rounds: u16 },
}

/// The game's identity (`_game_identity`).
pub fn identity(shared: &Shared, spec: &GameSpec) -> Identity {
    Identity {
        world_seed: spec.seed,
        map_id: shared.map.clone(),
        game_type: match shared.game_type {
            goa2::domain::state::GameType::Quick => "QUICK",
            goa2::domain::state::GameType::Long => "LONG",
        }
        .into(),
        red: spec.red.clone(),
        blue: spec.blue.clone(),
        generation_id: shared.generation_id.clone(),
        source_revision: shared.source_revision.clone(),
        dirty_tree_hash: shared.dirty_tree_hash.clone(),
        source_model_digest: shared.model_digest.clone(),
        search_config_id: shared.search_config_id(),
        generator_config_id: shared.generator_config_id(),
    }
}

/// Plays and records the game `spec`. An error (from the search, the conductor, the recording) discards the game:
/// the hidden folder goes away and nothing is published.
pub fn play_game(shared: &Shared, spec: &GameSpec) -> Result<Played, GenerateError> {
    let red: Vec<&str> = spec.red.iter().map(String::as_str).collect();
    let blue: Vec<&str> = spec.blue.iter().map(String::as_str).collect();
    let (game, mut st) = crate::create(
        &shared.heroes,
        &shared.map,
        &red,
        &blue,
        shared.game_type,
        spec.seed,
    )?;
    let notes: Notes = Rc::new(RefCell::new(None));
    let mut agent = Production::new(
        &game,
        &shared.namespace,
        spec.seed,
        shared.iterations,
        Rc::clone(&notes),
        |thumb| {
            let translator = Translator::new(&shared.schemas)?;
            let value = NetValue::new(std::sync::Arc::clone(&shared.net), translator)?;
            Ok(HybridLeaf::new(thumb, value))
        },
    )?;
    let meta: Vec<(String, Value)> = vec![
        ("red".into(), json!(spec.red)),
        ("blue".into(), json!(spec.blue)),
        ("split".into(), json!(spec.purpose.split())),
        ("world_seed".into(), json!(spec.seed)),
    ];
    let mut writer = Writer::new(&st, &shared.schemas, &spec.dir, meta, notes)?;
    let limits = Limits {
        max_steps: shared.max_steps,
        max_rounds: Some(shared.max_rounds),
    };
    let played = play(&game, &mut st, &mut agent, limits, &mut writer);
    // The cause comes before the symptom: the search that failed leaves a move that the conductor refuses.
    if let Some((team, e)) = agent.take_failure() {
        return Err(GenerateError::Search(format!("{}: {e}", team.name())));
    }
    if let Some(e) = writer.take_error() {
        return Err(e);
    }
    let outcome = played?;
    match outcome.reason {
        Reason::GameOver => {}
        Reason::MaxRounds => {
            return Ok(Played::Cut {
                reason: "max_rounds",
                rounds: outcome.rounds,
            });
        }
        Reason::MaxSteps => {
            return Ok(Played::Cut {
                reason: "max_steps",
                rounds: outcome.rounds,
            });
        }
    }
    if outcome.winner.is_none() {
        return Err(GenerateError::Game(
            "terminal outcome is missing a winner; no engine draw rule exists".into(),
        ));
    }
    let decisions = outcome.steps;
    match writer.finish(&game, &st, &outcome, &identity(shared, spec))? {
        Some(published) => Ok(Played::Published {
            published,
            winner: match outcome.winner {
                Some(crate::driver::Winner::Team(t)) => t.name(),
                Some(crate::driver::Winner::Hero(h)) => game.heroes[h as usize].team.name(),
                None => "",
            },
            rounds: outcome.rounds,
            decisions,
        }),
        None => Ok(Played::Cut {
            reason: "no_rows",
            rounds: outcome.rounds,
        }),
    }
}
