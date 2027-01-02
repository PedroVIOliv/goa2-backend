//! The rules versions (`goa2/domain/rules_version.py`).
//!
//! A game keeps the version it was created under for its whole life (`Game::rules_version`): a log
//! replays under the rules it was played with. Each constant is the first version that has the new
//! behaviour of one rule; a rule keeps its old branch behind `game.rules_since(CONSTANT)`.
//! The live server, the bot and the generation always play `CURRENT`.

/// Fast Travel / Clear may replace a re-performed primary.
pub const REPERFORM_OFFERS_REPLACEMENT: u8 = 1;
/// Attack immunity covers every effect of the attack, from its first choice on (the performed card
/// says whether it is basic, and the effect keeps the flag of the attack that created it).
pub const ATTACK_IMMUNITY_COVERS_WHOLE_ACTION: u8 = 2;
/// Hurry Up! sets an override on the card while it is unresolved (before: it overwrote the printed
/// initiative and a delayed trigger restored it).
pub const HURRY_UP_INITIATIVE_OVERRIDE: u8 = 3;
/// "If the target is (not) defeated" reads the defeat log (before: `block_succeeded`).
pub const TARGET_DEFEAT_LOG: u8 = 4;
/// "Empty" is not an obstacle for the performer (Dodger).
pub const EMPTY_MEANS_NOT_OBSTACLE: u8 = 5;
/// Mines are passable only for units, not for a moved token (Widget's Pyro).
pub const TOKENS_CANNOT_CROSS_MINES: u8 = 6;
/// The turn's effects last through the end-of-turn closing steps (before: they ended first).
pub const THIS_TURN_OUTLASTS_END_OF_TURN: u8 = 7;
/// Rune Sigils' bird offers adjacent units and minions together.
pub const SIGILS_BIRD_SINGLE_TARGET_PROMPT: u8 = 8;
/// Rolling Stone's budget skips spaces that count as obstacles.
pub const ROLLING_STONE_SKIPS_DENIED_SPACES: u8 = 9;
/// A forced move and a hand-built repeat are full actions: the action's passives, items and
/// restrictions apply to them, and a repeat of a repeat is not offered.
pub const SHARED_ACTION_LIFECYCLE: u8 = 10;
/// A token blocks hero respawn; only minions clear it.
pub const TOKENS_BLOCK_HERO_RESPAWN: u8 = 11;
/// A card in its owner's hand starts no effect; end-of-turn discards are no longer "discarded this
/// turn" once the next turn's cards are revealed; a card swapped into the discard was discarded.
pub const CARD_LOCATION_RULES: u8 = 12;
/// A ban on movement actions (Xargatha's petrify) does not stop the fast travel that a card's text grants.
pub const CARD_TEXT_FAST_TRAVEL: u8 = 13;

/// `CURRENT_RULES_VERSION`: what a new game is created under.
pub const CURRENT: u8 = CARD_TEXT_FAST_TRAVEL;
