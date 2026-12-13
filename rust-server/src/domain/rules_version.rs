//! The rules versions (`goa2/domain/rules_version.py`, production `0f9f937`).
//!
//! A game keeps the version it was created under for its whole life (`Game::rules_version`): a log
//! replays under the rules it was played with. Each constant is the first version that has the new
//! behaviour of one rule; a rule keeps its old branch behind `game.rules_since(CONSTANT)`.
//! The live server, the bot and the generation always play `CURRENT`.

/// Fast Travel / Clear may replace a re-performed primary.
pub const REPERFORM_OFFERS_REPLACEMENT: u8 = 1;
/// "Empty" is not an obstacle for the performer (Dodger).
pub const EMPTY_MEANS_NOT_OBSTACLE: u8 = 5;
/// Mines are passable only for units, not for a moved token (Widget's Pyro).
pub const TOKENS_CANNOT_CROSS_MINES: u8 = 6;
/// Rune Sigils' bird offers adjacent units and minions together.
pub const SIGILS_BIRD_SINGLE_TARGET_PROMPT: u8 = 8;
/// Rolling Stone's budget skips spaces that count as obstacles.
pub const ROLLING_STONE_SKIPS_DENIED_SPACES: u8 = 9;
/// A token blocks hero respawn; only minions clear it.
pub const TOKENS_BLOCK_HERO_RESPAWN: u8 = 11;

/// `CURRENT_RULES_VERSION`: what a new game is created under.
pub const CURRENT: u8 = TOKENS_BLOCK_HERO_RESPAWN;
