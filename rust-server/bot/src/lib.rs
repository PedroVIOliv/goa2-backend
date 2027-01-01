//! The Guards of Atlantis II bots on top of the `goa2` engine.
//!
//! Design in `docs/pesquisa/bot-no-rust.md`. This crate depends only on the engine and only sees what the
//! engine leaves public (it is what the design's M4 asks for): no tokio, axum or hyper.
//!
//! - `determinize`: the hidden draw (B7): the copy of the state in which what the perspective does not see
//!   was drawn among the hypotheses the public supports, with Python's draw;
//! - `agent`: what an agent decides (`Plan`, `Answer`, `Move`) and the `trait Agent`;
//! - `driver`: the game loop and the conductor (`play`), with the caps, the observer and the result;
//! - `generate`: the game generator (B10): the production agent (the hybrid search), the seeds, the
//!   plan, the recording, the threads and the resume (the `gerar` binary);
//! - `random`: the random bot, equal to Python's `RandomAgent`;
//! - `tape`: a game recorded by Python played as an agent, checking the options at each decision;
//! - `moves`: the list of moves in `meta.json`'s format;
//! - `net`: the network (B5), the hand-written computation over the weights of a simple file;
//! - `npz`: `.npz` and `.npy` (read and write), the format that training reads;
//! - `record`: the recording of a game (`policy-*.npz`, `value-*.npz`, `meta.json`);
//! - `tensor`: the translation of the position for the network (B4), the tensors that Python's training records;
//! - `search`: the search (B8): single-perspective ISMCTS, the rule of thumb playing for everyone, the
//!   2-round continuation, the leaf (`Leaf`: material, recorded, the network in B9) and the lock;
//! - `thumb`: the rule of thumb (`HeuristicAgent`): planning and the answers to all the
//!   requests. It reads the cards' text (`text`), the dodge risk (`dodge`) and what is known
//!   publicly about the enemy deck (`knowledge`); it decides each request in `answer` (`choose_input`,
//!   `score_option`, the upgrade) and rehearses options, defenses and upgrades on a copy of the state in
//!   `rehearse`.
//! - `flanks`: where a tile stands across the lane (the three bands of the battle zone) and the jungle's
//!   pockets, for the rule of thumb's tile score and the behaviour table.
//! - `style`: the numbers that shape how the rule of thumb plays (`Style`), as data: the presets,
//!   the sampled styles, one per hero.
//! - `block`: the chance that an enemy hero blocks an attack, from what the attacker can know (the
//!   defender's hand size, the decks the public supports), and the targets an attack reaches.
//! - `behaviour`: what the players of a game do, as counters (whom they hit, how fast they level,
//!   how often they push, how games end): the league's behaviour table.
//! - `human`: the human yardstick (`human_benchmark`): recorded games redone, and at each decision a
//!   human made, what a bot would have picked.

pub mod agent;
mod answer;
pub mod behaviour;
pub mod block;
pub mod blunder;
pub mod determinize;
mod dodge;
pub mod driver;
pub mod flanks;
pub mod generate;
pub mod human;
mod knowledge;
pub mod moves;
pub mod net;
pub mod npz;
pub mod random;
pub mod record;
mod rehearse;
pub mod search;
pub mod style;
pub mod tape;
pub mod tensor;
mod text;
pub mod thumb;

pub use agent::{Agent, Answer, Ask, Move, Plan};
pub use determinize::determinize;
pub use driver::{DriveError, Limits, MoveLog, Observer, Outcome, Reason, Winner, play, winner_of};
pub use random::RandomBot;
pub use style::Style;
pub use thumb::{Config, Coverage, Memos, Scored, Thumb};

use goa2::data::HeroDef;
use goa2::domain::board::Board;
use goa2::domain::state::{Game, GameType, State, create_game};
use goa2::error::SetupError;

/// Creates the game from the seed, like the production generator (`GameSetup.create_game`): the embedded
/// map, each team's heroes by name, the type and the world seed.
pub fn create(
    heroes: &[HeroDef],
    map: &str,
    red: &[&str],
    blue: &[&str],
    game_type: GameType,
    world_seed: u64,
) -> Result<(Game, State), SetupError> {
    let board = Board::builtin(map)?;
    let (mut game, mut st) =
        create_game(board, heroes, red, blue, game_type, u128::from(world_seed))?;
    // The bot reads the cards revealed in public (the dodge risk): the game stores them.
    game.tracks_reveals = true;
    // Every seat is a bot here: all of them get the bot-only offer filter (`Game::offer_filter`), and the
    // engine answers by itself the questions that it narrowed to their only option (`State::answer_forced`):
    // they are not decisions, so no agent, no search and no training row ever sees them.
    game.filter_offers_of_all();
    st.answer_forced = true;
    Ok((game, st))
}
