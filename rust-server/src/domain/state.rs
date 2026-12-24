//! The game state and game creation.
//!
//! Reference: `goa2/domain/state.py`, `goa2/engine/setup.py`.
//! `Game` is what does not change after creation (board, cards, heroes); `State` is what
//! changes and is copied by the search.

use crate::data::{CardDef, CardState, HeroDef, Stat, Tier};
use crate::domain::board::{Board, MinionType, SpawnKind, Team, TileId, ZoneId};
use crate::domain::wire::{Events, GameEvent};
use crate::effects::EffectInfo;
use crate::error::SetupError;
use crate::py::PyRandom;
use serde_json::{Value, json};
use std::ops::Range;
use std::sync::Arc;

pub type CardId = u16;

/// A hero's items (`hero.items`, in Python's dictionary order).
pub type Items = Vec<(Stat, i8)>;

/// `upgrade_reveal_snapshot`: (hero, their items from before the upgrade phase).
#[derive(Clone, Debug, Default)]
pub struct UpgradeReveal(pub Vec<(u8, Items)>);
pub type EntityId = u16;

/// A reference to something that is no entity of the game: Python's `"system"` as the source of an
/// effect, or any other text an override hands as `source_id`, `subject_id` or `scope.origin_id`.
/// Only an override builds it. It sits past every index, so the lookups (`position`, `hero_of`,
/// `team_of`, `owner_entity`, `is_hero_unit`) answer "nobody" for it, as Python's `get_entity` does for
/// an unknown id, and nothing reads `entities[FOREIGN]`.
pub const FOREIGN: EntityId = EntityId::MAX;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GameType {
    Quick,
    Long,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Setup,
    Planning,
    Revelation,
    Resolution,
    Cleanup,
    LevelUp,
    GameOver,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Setup => "SETUP",
            Phase::Planning => "PLANNING",
            Phase::Revelation => "REVELATION",
            Phase::Resolution => "RESOLUTION",
            Phase::Cleanup => "CLEANUP",
            Phase::LevelUp => "LEVEL_UP",
            Phase::GameOver => "GAME_OVER",
        }
    }
}

/// In the reference's `TokenType` order: it is the order in which tokens get their numbers.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TokenType {
    SmokeBomb,
    Grenade,
    MineBlast,
    MineDud,
    Zombie,
    Pyro,
    Barrier,
    Ice,
    Totem,
    Tree,
    Rock,
    Magma,
    Glitch,
    Illusion,
    Familiar,
}

pub const TOKEN_SUPPLY: [(TokenType, u8, &str); 15] = [
    (TokenType::SmokeBomb, 1, "smoke_bomb"),
    (TokenType::Grenade, 1, "grenade"),
    (TokenType::MineBlast, 2, "mine_blast"),
    (TokenType::MineDud, 2, "mine_dud"),
    (TokenType::Zombie, 4, "zombie"),
    (TokenType::Pyro, 1, "pyro"),
    (TokenType::Barrier, 3, "barrier"),
    (TokenType::Ice, 3, "ice"),
    (TokenType::Totem, 1, "totem"),
    (TokenType::Tree, 3, "tree"),
    (TokenType::Rock, 3, "rock"),
    (TokenType::Magma, 4, "magma"),
    (TokenType::Glitch, 3, "glitch"),
    (TokenType::Illusion, 3, "illusion"),
    (TokenType::Familiar, 1, "familiar"),
];

impl TokenType {
    /// `TokenType.value`: the id prefix and the text of the events and requests.
    pub fn name(self) -> &'static str {
        TOKEN_SUPPLY[self as usize].2
    }

    /// Mine (`MINE_BLAST` or `MINE_DUD`): the only token that is born face down and that can be
    /// crossed (`Token.is_facedown` and `is_passable`, which no step changes afterwards).
    pub fn is_mine(self) -> bool {
        matches!(self, TokenType::MineBlast | TokenType::MineDud)
    }

    /// `Token.persists_end_of_round` (`GameSetup`): only these tokens stay at the end of the round.
    pub fn persists_end_of_round(self) -> bool {
        matches!(self, TokenType::Zombie | TokenType::Pyro | TokenType::Tree)
    }
}

impl Team {
    pub fn index(self) -> usize {
        self as usize
    }
    /// The opposing team.
    pub fn other(self) -> Team {
        match self {
            Team::Red => Team::Blue,
            Team::Blue => Team::Red,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Team::Red => "RED",
            Team::Blue => "BLUE",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EntityKind {
    /// Index into `Game::heroes`.
    Hero(u8),
    Minion {
        team: Team,
        kind: MinionType,
        lane: u8,
    },
    Token(TokenType),
    /// `Turret` (`domain/models/base.py`): Trinkets' Turret, a single one, which is neither a unit nor a
    /// token and counts as an obstacle. Off the board when removed (Python keeps it
    /// registered); it only exists in games with Trinkets (`Game::has_turret`).
    Turret,
    /// `HeroPiece` (`domain/models/unit.py`): one of the pieces of a multi-piece hero (
    /// Razzle), of hero `hero`. The entity's `num` is the piece number (1 to `piece_supply`) and the
    /// Python id is `<hero>_piece_<num>`. The hero itself (`Hero`) is never on the board; only the
    /// pieces are.
    HeroPiece {
        hero: u8,
    },
}

impl EntityKind {
    /// `get_unit` finds: hero, hero piece and minion (not the token nor the Turret).
    pub fn is_unit(self) -> bool {
        matches!(
            self,
            EntityKind::Hero(_) | EntityKind::HeroPiece { .. } | EntityKind::Minion { .. }
        )
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Entity {
    pub kind: EntityKind,
    /// The N of Python's `prefix_N` id (0 for heroes).
    pub num: u16,
    /// On the board: the position among the keys of Python's `entity_locations` (from 0 up to the
    /// number of entities on the board, with no gaps). Whoever enters goes to the end, whoever just changes
    /// tile stays where it is. Off the board: 0. See `State::board_order`.
    pub rank: u16,
    /// Tokens only: `Token.owner_id`, the hero who placed it last (it stays after the token
    /// leaves the board, as in Python). On the Turret: `Turret.owner_id`, and only after the first
    /// placement (Python registers the Turret at that moment, and the view only lists it from then on).
    pub owner: Option<u8>,
    /// Tokens only: `Token.is_immune_to_enemy_actions`, decided on each placement.
    pub immune: bool,
}

impl Entity {
    pub fn new(kind: EntityKind, num: u16) -> Entity {
        Entity {
            kind,
            num,
            rank: 0,
            owner: None,
            immune: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct GameHero {
    pub id: String,
    pub name: String,
    /// `Hero.title`.
    pub title: Option<String>,
    pub team: Team,
    pub deck: Range<CardId>,
    pub ultimate: Option<CardId>,
    pub spells: Range<CardId>,
    /// The pieces of the multi-piece hero (`piece_supply`), in `piece_id(hero, i)` order.
    /// Empty for the other 31 heroes: the hero is the piece itself.
    pub pieces: Vec<EntityId>,
}

/// What does not change after the game is created.
#[derive(Clone, Debug)]
pub struct Game {
    pub board: Board,
    pub cards: Vec<CardDef>,
    /// Per card: what the effects table says about its effect (`None` with no registered effect).
    pub effects: Vec<Option<&'static EffectInfo>>,
    pub heroes: Vec<GameHero>,
    pub game_type: GameType,
    pub seed: u128,
    /// `Team.starting_life_counters`: each team's lives at the start (Gydion's Energy Drain
    /// returns lives only up to this).
    pub starting_lives: u8,
    /// `cheats_enabled`: the table turns the cheats on at creation (`CHEATS_GOLD`). Only the live game
    /// reads it; training leaves it off.
    pub cheats_enabled: bool,
    /// The rules version the game was created under (`GameState.rules_version`, see
    /// `domain::rules_version`). `create_game` sets the current one; a replay sets the header's.
    pub rules_version: u8,
    /// Some card in the game reads the `turn_discard_log` (Time Capsule, Emmitt's Future Proof): only
    /// then does the turn's discard go to `HeroState::turn_discards`.
    pub tracks_turn_discards: bool,
    /// Someone in the game reads the publicly revealed cards (`public_revealed_cards`): the
    /// rule-of-thumb bot, for the dodge risk. Only then do the reveal, the discard and the guess
    /// write to `HeroState::revealed`: training without a bot and the live game without a bot do not pay for it.
    pub tracks_reveals: bool,
    /// The bot-only offer filter, per seat (bit `h` is hero `h`; off for everyone by default). A seat with
    /// the filter on is offered a narrower list of options than production offers (see
    /// `engine::probe::narrows`); a seat without it gets production's exact question. A game without a bot
    /// leaves it at 0 and pays nothing for it.
    pub offer_filter: u16,
    /// The offer filter's marking only, per seat (the live server's `GOA2_HUMAN_OFFER_FILTER`, for the human
    /// seats; 0 by default): a seat with it is offered production's whole list, and the options the filter
    /// would hide from a bot stay on offer, disabled with a reason (`Request::disabled`, `disabled_options` on
    /// the wire; see `engine::probe::marks`). It is asked every question production asks with every answer a
    /// human could mean (NebKher's laugh keeps its NO), and nothing is forced (`engine::probe::bot_only`).
    /// Inside a rehearsal the seat is filtered as a bot, which is how the verdicts are computed.
    pub human_offer_filter: u16,
    /// With the offer filter on, the turn's menu also drops a skill that changes nothing on any answer the hero
    /// could give (`probe::skill_does_something`). On by default. Off: only a skill with nothing to
    /// choose is dropped, as the fork's filter did; the tests that follow the fork's recorded games
    /// turn it off to keep their parity proof (`bot/tests/support`).
    pub idle_skills_hidden: bool,
    /// Some card in the game has a value aura (`EffectInfo::stat_auras`): without it the calculation of
    /// a stat does not walk the heroes' active cards (only 3 cards in the game have one).
    pub has_stat_auras: bool,
    /// Some card in the game forbids actions (`EffectInfo::prevents_action`, only Cordelia's
    /// ultimate): without it the allowed-action query does not walk the heroes' active cards.
    pub has_action_preventer: bool,
    /// Card id (Python's text) to `CardId`; only event visibility uses it, and only
    /// the first time someone asks (`card_by_id`): training pays nothing.
    card_index: std::sync::OnceLock<std::collections::HashMap<String, CardId>>,
}

#[derive(Copy, Clone, Debug)]
pub struct CardInst {
    pub state: CardState,
    pub facedown: bool,
    pub played_this_round: bool,
    pub passive_uses_this_turn: u8,
    /// `initiative_override` (Hanu's Hurry Up!): the printed initiative in place of the card's
    /// while it is UNRESOLVED; 0 means "none". Leaving the state clears it (`set_state`). With the
    /// `PRINTED` bit it is instead the card's printed initiative overwritten (rules version 2 and
    /// below, see `PRINTED`): it stays through state changes.
    pub initiative_override: u8,
}

impl CardInst {
    /// Marks `initiative_override` as the card's printed `initiative`, as `SetCardInitiativeStep` left it
    /// before `HURRY_UP_INITIATIVE_OVERRIDE`: the value is kept until a delayed trigger writes it back,
    /// and a trigger that never runs (Hanu defeated first) leaves it for the rest of the game.
    pub const PRINTED: u8 = 0x80;

    /// `Card.__setattr__("state", ...)`: any state other than UNRESOLVED erases the
    /// `initiative_override` (not a printed one).
    pub fn set_state(&mut self, state: CardState) {
        if state != CardState::Unresolved && self.initiative_override < Self::PRINTED {
            self.initiative_override = 0;
        }
        self.state = state;
    }
}

pub use crate::engine::active::ActiveEffect;

/// A list shared among the copies of the state and copied only on write. Reading is free (`Deref`);
/// writing (`DerefMut`) rebuilds the block if any copy still shares it (`Arc::make_mut`). It serves
/// what an option's rehearsal almost never writes: copying the state is left without this block.
#[derive(Clone, Debug)]
pub struct CowList<T: Clone>(std::sync::Arc<[T]>);

impl<T: Clone> Default for CowList<T> {
    fn default() -> Self {
        CowList(std::sync::Arc::new([]))
    }
}

impl<T: Clone> From<Vec<T>> for CowList<T> {
    fn from(v: Vec<T>) -> Self {
        CowList(v.into())
    }
}

impl<T: Clone> std::ops::Deref for CowList<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T: Clone> std::ops::DerefMut for CowList<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        std::sync::Arc::make_mut(&mut self.0)
    }
}

impl<'a, T: Clone> IntoIterator for &'a CowList<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HeroState {
    pub entity: EntityId,
    pub hand: Vec<CardId>,
    pub discard: Vec<CardId>,
    pub played: Vec<Option<CardId>>,
    pub current: Option<CardId>,
    pub gold: u16,
    pub level: u8,
    pub items: Vec<(Stat, i8)>,
    pub resolved_turn_count: u8,
    /// `rune_slots` (Snorri): one rune at a time, from 1 to 4. Empty until Inscribe the Runes; Python
    /// only writes it whole (all 4 at once).
    pub rune_slots: Option<[crate::data::Rune; 4]>,
    /// `extra_turn_card`: the second card revealed by a two-card hero (Emmitt, Alternative
    /// Timelines), until he returns one of them to hand at the start of resolution.
    pub extra: Option<CardId>,
    /// `pending_second_cards[hero]`: the second card confirmed in planning.
    pub pending_second: Option<CardId>,
    /// `hero in planning_done`: finished planning with a single card.
    pub planning_done: bool,
    /// `turn_discard_log[hero]`: the cards he discarded this turn (from any source). Only
    /// written with `Game::tracks_turn_discards`: training without Emmitt pays nothing.
    pub turn_discards: Vec<CardId>,
    /// This hero's cards revealed in public so far (Python's `public_revealed_cards`,
    /// without repeats), in the order of the first reveal. Only written with `Game::tracks_reveals`.
    pub revealed: Vec<CardId>,
    /// `wish_cast_count` (Gydion): how many times he cast Wish; on the third the team wins.
    pub wish_cast_count: u8,
}

#[derive(Clone, Debug)]
pub struct State {
    pub phase: Phase,
    pub round: u16,
    pub turn: u8,
    pub tie_breaker: Team,
    pub lives: [u8; 2],
    /// Per lane (index into `Board::lanes`). `waves`, `battle_zones`, `minions` and
    /// `last_turn_positions` almost never change: the state copies (one rehearsal per option) share
    /// the block (`Arc`), and whoever writes (`Arc::make_mut`) is the one who pays for the copy.
    pub waves: std::sync::Arc<[u8]>,
    pub battle_zones: std::sync::Arc<[ZoneId]>,
    pub next_entity_id: u16,
    /// `entities`, `pos` and `occupant` have a fixed size after creation and almost never change
    /// within a decision (only `place` and `remove` write them): the state copies share the block
    /// (`Arc`), and whoever writes (`Arc::make_mut`) is the one who pays for the copy.
    pub entities: std::sync::Arc<[Entity]>,
    /// Per entity.
    pub pos: std::sync::Arc<[Option<TileId>]>,
    /// Per tile.
    pub occupant: std::sync::Arc<[Option<EntityId>]>,
    /// Same index as `Game::heroes`. Also shared among the state copies: an option's rehearsal
    /// almost never writes to a hero.
    pub heroes: CowList<HeroState>,
    /// Per card (`CardId`).
    pub cards: Vec<CardInst>,
    /// Each team's minions, in creation order (the list only grows at game creation).
    pub minions: std::sync::Arc<[Vec<EntityId>; 2]>,
    /// `token_pool`: all the tokens of each type (index into `TOKEN_SUPPLY`), on the board or
    /// off it, in creation order. It does not change after the game is created, so the state copies
    /// (one rehearsal per option) share the same list: there were 16 blocks per copy.
    pub token_pool: std::sync::Arc<[Vec<EntityId>]>,
    /// Where each entity was at the turn change.
    pub last_turn_positions: std::sync::Arc<[Option<TileId>]>,
    pub stack: Vec<crate::engine::Frame>,
    pub ctx: crate::engine::context::Ctx,
    /// The open decision request (the top step waits for the answer).
    pub request: Option<crate::engine::Request>,
    /// Planning, in commitment order: (hero, card or pass).
    pub pending_inputs: Vec<(u8, Option<CardId>)>,
    /// Heroes who have not yet acted in the turn, in reveal order.
    pub unresolved: Vec<u8>,
    /// `current_actor_id`: generally a hero, but the defense puts the defender (even a minion).
    pub current_actor: Option<EntityId>,
    /// `acting_piece_id`: the piece of the multi-piece hero that is acting now (set by
    /// `ChooseActingPieceStep`, released at the end of the hero's turn). It stores the id plus one, so that
    /// `Option` fits in 2 bytes (`State` stays at 552): use `acting_piece` and `set_acting_piece`.
    pub acting: Option<std::num::NonZeroU16>,
    pub resolution_owner: Option<u8>,
    pub active_effects: Vec<ActiveEffect>,
    /// Is there a topology effect (TOPOLOGY_SPLIT or TOPOLOGY_ISOLATION) in `active_effects`? Cache
    /// of `active::topology_active`, which the hot path queries at each neighbor: whoever touches the
    /// effects list updates it (`active::sync_topology`).
    pub topology: bool,
    /// Does some effect in `active_effects` grant a passive (an override's `granted_passive_effect_id`) or
    /// carry a count of its uses? Cache kept by `active::sync_topology`, like `topology`: the passives'
    /// third source and the end-of-turn reset look at the effects only when it is on, and no game without
    /// an override ever turns it on.
    pub passive_grants: bool,
    /// Some hero in the game is multi-piece (Razzle). The other 31 heroes do not pay for
    /// piece support: the hot path checks this byte, which is already in the cache, before looking at
    /// the pieces.
    pub multi_piece: bool,
    /// How many rehearsals the code is inside right now (0 in a real game). In Python it stays outside
    /// the state (`probe._depth`); here the rehearsal's copy carries the value + 1.
    pub probe_depth: u8,
    /// The bot plays this copy forward to guess what a move leads to (a search simulation, a rehearsal of
    /// the rule of thumb) and nobody will play from it: the offer filter then keeps the cheap test of a
    /// skill (it asks for something to choose) and does not run the net-effect one
    /// (`probe::skill_does_something`), which is about a hundred times the calls. Off in the real game
    /// and in everything that stands for it (the root's check, a replay).
    pub in_simulation: bool,
    /// This copy is the net-effect rehearsal's own run (`probe::answer_does_something`), which follows
    /// every answer of every question to the end of the skill and compares the game. A question there
    /// offers what the real one would: the dry run's shortcut of "enough to know that some mode does
    /// something" (a "choose one" cut to its first mode) is off, since the other modes may be the ones that
    /// change the game. A dry run started from inside it (`choice_does_something`) turns it off again.
    pub in_net: bool,
    /// The rehearsals run from here decide a mark that a human seat will see (`probe::marking`), and that
    /// seat must not learn the other heroes' hands from it. A step that reads what cards a hand holds, not
    /// how many (`ForceDiscardByColor`, `ForceDiscardKind`), sets `hidden_read` on the copy while this is
    /// on, and a rehearsal that ends dead on such a copy counts as alive instead (the option stays unmarked).
    /// Off outside `probe::marking`, so a bot's rehearsal never sees it.
    pub marking: bool,
    /// See `marking`: this copy has read the cards of a hand.
    pub hidden_read: bool,
    /// A question that the offer filter narrowed to its only option and that the fork never asked
    /// (`Request::forced`) is answered by the engine itself, on the spot, with that option: the
    /// state a bot searches on, a self-play game, a generated one. The live server leaves it off
    /// (the question stays open and the bot side answers it as a recorded `automatic` input), and so
    /// does a replay (the log holds the answer). Always off for a seat without the filter, which
    /// never gets such a question.
    pub answer_forced: bool,
    pub heroes_defeated_this_round: Vec<u8>,
    /// `markers`: each marker type is a single one, placed on a hero or in the supply (`None`).
    pub markers: [Option<Marker>; 3],
    /// The order in which each marker type was first placed. In Python the
    /// `markers` dictionary gets the entry on first placement and keeps it (with a null
    /// `target_id`) after the marker goes back to the supply: the view lists them all, in that order.
    pub marker_order: MarkerOrder,
    /// `card_guess`: the guess of color in progress (public; stays until another hero finishes a turn).
    pub card_guess: Option<Box<CardGuess>>,
    pub winner: Option<Team>,
    /// `individual_winner_id`: the hero who won alone (Cutter's A Fistful of Coins).
    pub individual_winner: Option<u8>,
    /// `pending_upgrades`: (hero, upgrades still missing), in Python's dictionary order.
    pub pending_upgrades: Vec<(u8, u8)>,
    /// `upgrade_reveal_snapshot`: the items of each hero who leveled up, from before the
    /// upgrade phase, so the others' view does not reveal what he chose. Empty (`None`) outside
    /// the phase; kept in a box so as not to weigh on `State`.
    pub upgrade_reveal: Option<Box<UpgradeReveal>>,
    /// Who collects the events (`GameEvent`). In Python they stay outside the state; here the
    /// game keeps them until someone takes them (`take_events`). Off by default.
    pub events: Events,
}

/// `GameState.card_guess` (`_record_guess_attempt` in `steps/selection.py`): who is guessing and the
/// attempts, in number order. It stays in the state, and not in the context, because the context is
/// cleared at the end of the turn before the view goes out.
#[derive(Clone, Debug, PartialEq)]
pub struct CardGuess {
    pub guesser: u8,
    pub attempts: Vec<GuessAttempt>,
}

/// One guess attempt. `guessed`, `actual` and `correct` only have a value after the reveal.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GuessAttempt {
    pub attempt: u8,
    /// The unit chosen as the target, as Python records the `victim_id`: the piece, when the target is
    /// a multi-piece hero (the hand's owner comes from `hero_of`).
    pub victim: EntityId,
    pub card: CardId,
    pub guessed: Option<crate::data::Color>,
    pub actual: Option<crate::data::Color>,
    pub correct: Option<bool>,
}

/// `State::marker_order`: the marker types ever placed, in the order of the first
/// placement. Each slot takes 2 bits of a byte (0 = empty, otherwise the type plus one): there are only three,
/// and so `State` does not go past 552 bytes.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkerOrder(u8);

impl MarkerOrder {
    const TYPES: [MarkerType; 3] = [MarkerType::Venom, MarkerType::Poison, MarkerType::Bounty];

    /// The types already placed, in order.
    pub fn iter(self) -> impl Iterator<Item = MarkerType> {
        (0..3).map_while(move |slot| match (self.0 >> (2 * slot)) & 3 {
            0 => None,
            kind => Some(Self::TYPES[usize::from(kind) - 1]),
        })
    }

    pub fn contains(self, marker: MarkerType) -> bool {
        self.iter().any(|m| m == marker)
    }

    /// The first placement creates the entry; later ones change nothing.
    pub fn insert(&mut self, marker: MarkerType) {
        let used = self.iter().count();
        if used < 3 && !self.contains(marker) {
            self.0 |= (marker as u8 + 1) << (2 * used);
        }
    }
}

/// `MarkerType` (`domain/models/marker.py`): the index into `State::markers`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MarkerType {
    Venom,
    Poison,
    Bounty,
}

impl MarkerType {
    pub fn name(self) -> &'static str {
        match self {
            MarkerType::Venom => "venom",
            MarkerType::Poison => "poison",
            MarkerType::Bounty => "bounty",
        }
    }

    /// `MARKER_EFFECTS`: Venom and Poison add the marker's value to attack, defense and
    /// initiative; Bounty does not touch any value (it costs one extra life on defeat).
    pub fn affects(self, stat: crate::data::Stat) -> bool {
        use crate::data::Stat;
        self != MarkerType::Bounty
            && matches!(stat, Stat::Attack | Stat::Defense | Stat::Initiative)
    }
}

/// A placed marker (`Marker`): on whom, with what value and who placed it (`None` = "system").
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    pub target: EntityId,
    pub value: i8,
    pub source: Option<EntityId>,
}

impl Game {
    /// `state.rules_version >= version`: the game plays the rule as it is from that version on (the
    /// constants of `domain::rules_version`); below it, the rule's old branch.
    #[inline]
    pub fn rules_since(&self, version: u8) -> bool {
        self.rules_version >= version
    }

    /// Turns the bot-only offer filter on for these seats (hero indices) and off for the others.
    pub fn set_offer_filter(&mut self, seats: impl IntoIterator<Item = u8>) {
        self.offer_filter = seat_mask(seats);
    }

    /// Turns the offer filter's marking only (`human_offer_filter`) on for these seats and off for the others.
    pub fn set_human_offer_filter(&mut self, seats: impl IntoIterator<Item = u8>) {
        self.human_offer_filter = seat_mask(seats);
    }

    /// The offer filter on for every seat (self-play, generation, arena, benchmarks).
    pub fn filter_offers_of_all(&mut self) {
        let seats = self.heroes.len() as u8;
        self.set_offer_filter(0..seats);
    }

    /// Is the bot-only offer filter on for this seat?
    #[inline]
    pub fn offer_filtered(&self, hero: u8) -> bool {
        self.offer_filter.checked_shr(u32::from(hero)).unwrap_or(0) & 1 == 1
    }

    /// Is the offer filter's marking only on for this seat (`human_offer_filter`)?
    #[inline]
    pub fn human_offer_filtered(&self, hero: u8) -> bool {
        self.human_offer_filter
            .checked_shr(u32::from(hero))
            .unwrap_or(0)
            & 1
            == 1
    }

    /// `CardEffectRegistry.get(card.effect_id)`, already resolved at game creation.
    pub fn effect(&self, card: CardId) -> Option<&'static EffectInfo> {
        self.effects[card as usize]
    }

    /// The hero who owns the card (`get_card_owner`): from the deck, the ultimate or a spell.
    pub fn card_owner(&self, card: CardId) -> Option<u8> {
        self.heroes
            .iter()
            .position(|h| {
                h.deck.contains(&card) || h.ultimate == Some(card) || h.spells.contains(&card)
            })
            .map(|h| h as u8)
    }

    /// The card by text id (`Card.id`), or `None` if the text is not a card's.
    pub fn card_by_id(&self, id: &str) -> Option<CardId> {
        self.card_index
            .get_or_init(|| {
                self.cards
                    .iter()
                    .enumerate()
                    .map(|(c, def)| (def.id.clone(), c as CardId))
                    .collect()
            })
            .get(id)
            .copied()
    }

    /// The id text of a unit of the game, or `"system"` for `FOREIGN` (Python's own word for whoever has
    /// no unit; an override's `source_id` of another text shows as this one wherever it is acting).
    pub fn unit_py_id(&self, st: &State, e: EntityId) -> String {
        match st.entities.get(e as usize) {
            Some(entity) => self.entity_py_id(entity),
            None => "system".to_string(),
        }
    }

    pub fn entity_py_id(&self, e: &Entity) -> String {
        match e.kind {
            EntityKind::Hero(h) => self.heroes[h as usize].id.clone(),
            EntityKind::Minion { .. } => format!("minion_{}", e.num),
            EntityKind::Token(TokenType::MineBlast | TokenType::MineDud) => {
                format!("mine_{}", e.num)
            }
            EntityKind::Token(t) => format!("{}_{}", TOKEN_SUPPLY[t as usize].2, e.num),
            EntityKind::Turret => "trinkets_turret".to_string(),
            EntityKind::HeroPiece { hero } => {
                format!("{}_piece_{}", self.heroes[hero as usize].id, e.num)
            }
        }
    }

    /// The game has Trinkets, hence the Turret.
    pub fn has_turret(&self) -> bool {
        self.heroes.iter().any(|h| h.name == "Trinkets")
    }
}

/// (waves per lane, lives): `GameSetup.get_game_config`.
pub(crate) fn game_config(
    game_type: GameType,
    players: usize,
    lanes: usize,
) -> Result<(u8, u8), SetupError> {
    let (table, waves): (&[(usize, u8)], u8) = match (lanes, game_type) {
        (2, _) => (&[(8, 6), (10, 7)], 7),
        (1, GameType::Quick) => (&[(2, 3), (4, 4), (5, 4), (6, 5)], 3),
        (1, GameType::Long) => (&[(2, 6), (4, 6), (5, 6), (6, 8)], 5),
        _ => return Err(SetupError::Lanes(lanes)),
    };
    let lives = table
        .iter()
        .find(|(p, _)| *p >= players)
        .unwrap_or(table.last().unwrap())
        .1;
    Ok((waves, lives))
}

impl State {
    /// Piece `num` (from 1) of hero `hero`.
    fn new_piece(&mut self, hero: u8, num: u8) -> EntityId {
        let e = self.new_entity(EntityKind::HeroPiece { hero });
        Arc::make_mut(&mut self.entities)[e as usize].num = num as u16;
        e
    }

    fn new_entity(&mut self, kind: EntityKind) -> EntityId {
        let num = match kind {
            EntityKind::Hero(_) | EntityKind::Turret | EntityKind::HeroPiece { .. } => 0,
            _ => {
                self.next_entity_id += 1;
                self.next_entity_id - 1
            }
        };
        // Only game creation calls it: the cost of rebuilding the block is paid just once.
        let mut entities = self.entities.to_vec();
        entities.push(Entity::new(kind, num));
        self.entities = entities.into();
        let mut pos = self.pos.to_vec();
        pos.push(None);
        self.pos = pos.into();
        (self.entities.len() - 1) as EntityId
    }

    pub fn hero_entity(&self, h: u8) -> EntityId {
        self.heroes[h as usize].entity
    }

    /// `has_board_presence`: the hero (or a piece of his) is on the board.
    #[inline]
    pub fn has_board_presence(&self, game: &Game, h: u8) -> bool {
        self.pos[self.hero_entity(h) as usize].is_some()
            || (self.multi_piece
                && game.heroes[h as usize]
                    .pieces
                    .iter()
                    .any(|&p| self.pos[p as usize].is_some()))
    }

    /// `get_position(hero_id)`: the hero's tile; the multi-piece hero answers for the acting piece.
    #[inline]
    pub fn hero_pos(&self, h: u8) -> Option<TileId> {
        self.position(self.hero_entity(h))
    }

    /// The tile `e` stands on, its own `pos` entry (no acting-piece redirection, unlike `position`).
    /// Total: `None` for `FOREIGN`.
    #[inline]
    pub fn tile_of(&self, e: EntityId) -> Option<TileId> {
        self.pos.get(e as usize).copied().flatten()
    }

    /// The kind of `e`; `None` for `FOREIGN`.
    #[inline]
    pub fn kind_of(&self, e: EntityId) -> Option<EntityKind> {
        self.entities.get(e as usize).map(|x| x.kind)
    }

    /// `get_position(entity_id)`: the entity's tile. Only the multi-piece hero, who is never on
    /// the board, answers for the acting piece (`acting_piece`), if it is his.
    #[inline]
    pub fn position(&self, e: EntityId) -> Option<TileId> {
        match self.pos.get(e as usize).copied().flatten() {
            Some(t) => Some(t),
            None if self.acting.is_some() && e != FOREIGN => self.acting_position(e),
            None => None,
        }
    }

    #[cold]
    #[inline(never)]
    fn acting_position(&self, e: EntityId) -> Option<TileId> {
        let piece = self.board_actor(e);
        (piece != e).then(|| self.pos[piece as usize]).flatten()
    }

    /// `resolve_board_actor`: the entity that actually acts for `e`. The multi-piece hero, with a
    /// bound piece (`acting_piece`) that is his, acts through the piece; the rest, through themselves.
    #[inline]
    pub fn board_actor(&self, e: EntityId) -> EntityId {
        match self.acting_piece() {
            None => e,
            Some(p) => self.board_actor_of(e, p),
        }
    }

    /// `acting_piece_id`.
    #[inline]
    pub fn acting_piece(&self) -> Option<EntityId> {
        self.acting.map(|p| p.get() - 1)
    }

    pub fn set_acting_piece(&mut self, piece: Option<EntityId>) {
        self.acting = piece.and_then(|p| std::num::NonZeroU16::new(p + 1));
    }

    #[cold]
    #[inline(never)]
    fn board_actor_of(&self, e: EntityId, piece: EntityId) -> EntityId {
        match (
            self.entities[e as usize].kind,
            self.entities[piece as usize].kind,
        ) {
            (EntityKind::Hero(h), EntityKind::HeroPiece { hero }) if h == hero => piece,
            _ => e,
        }
    }

    /// `pieces_in_supply(...)[0]`: the first piece of the multi-piece hero that is off the board
    /// (`None` for single-piece heroes).
    pub fn supply_piece(&self, game: &Game, h: u8) -> Option<EntityId> {
        game.heroes[h as usize]
            .pieces
            .iter()
            .copied()
            .find(|&p| self.pos[p as usize].is_none())
    }

    /// `get_piece_ids`: the hero's pieces that are on the board (a single-piece hero's is himself
    /// ).
    pub fn piece_ids(&self, game: &Game, h: u8) -> Vec<EntityId> {
        let pieces = &game.heroes[h as usize].pieces;
        if pieces.is_empty() {
            let e = self.hero_entity(h);
            return self.pos[e as usize].map(|_| e).into_iter().collect();
        }
        pieces
            .iter()
            .copied()
            .filter(|&p| self.pos[p as usize].is_some())
            .collect()
    }

    /// The entity's hero, if it is a hero; a multi-piece hero's piece belongs to its hero
    /// (`get_hero` resolves the piece id to the owner).
    pub fn hero_of(&self, e: EntityId) -> Option<u8> {
        match self.entities.get(e as usize)?.kind {
            EntityKind::Hero(h) | EntityKind::HeroPiece { hero: h } => Some(h),
            _ => None,
        }
    }

    /// Piece `e` is the one acting (`acting_piece`) and belongs to `actor`, the multi-piece hero: the piece that
    /// acts "is you", not "another hero".
    #[inline]
    pub fn is_acting_piece_of(&self, e: EntityId, actor: EntityId) -> bool {
        self.acting_piece() == Some(e)
            && matches!(
                (self.entities[e as usize].kind, self.entities[actor as usize].kind),
                (EntityKind::HeroPiece { hero }, EntityKind::Hero(h)) if hero == h
            )
    }

    /// `hero_owner_id`: an entity's player identity. A piece counts as its hero; the
    /// rest, as themselves.
    #[inline]
    pub fn owner_entity(&self, e: EntityId) -> EntityId {
        if !self.multi_piece {
            return e;
        }
        match self.entities.get(e as usize).map(|x| x.kind) {
            Some(EntityKind::HeroPiece { hero }) => self.hero_entity(hero),
            _ => e,
        }
    }

    /// `is_hero_unit`: the hero or a piece of his (the hero's presence on the board).
    pub fn is_hero_unit(&self, e: EntityId) -> bool {
        matches!(
            self.entities.get(e as usize).map(|x| x.kind),
            Some(EntityKind::Hero(_) | EntityKind::HeroPiece { .. })
        )
    }

    /// `state.get_hero(current_actor_id)`.
    pub fn actor_hero(&self) -> Option<u8> {
        self.current_actor.and_then(|e| self.hero_of(e))
    }

    /// `get_performing_card`: the card of the nested action in progress, otherwise the card of the hero's turn.
    pub fn performing_card(&self, h: u8) -> Option<CardId> {
        match self.ctx.some(crate::engine::context::Key::PerformingCardId) {
            Some(&crate::engine::context::Val::Card(c)) => Some(c),
            _ => self.heroes[h as usize].current,
        }
    }

    pub fn team_of(&self, game: &Game, e: EntityId) -> Option<Team> {
        match self.entities.get(e as usize)?.kind {
            EntityKind::Hero(h) | EntityKind::HeroPiece { hero: h } => {
                Some(game.heroes[h as usize].team)
            }
            EntityKind::Minion { team, .. } => Some(team),
            EntityKind::Token(_) | EntityKind::Turret => None,
        }
    }

    /// Trinkets' Turret (`TURRET_ID`), if the game has it: on the board or not.
    pub fn turret(&self) -> Option<EntityId> {
        self.entities
            .iter()
            .position(|e| e.kind == EntityKind::Turret)
            .map(|e| e as EntityId)
    }

    /// `Hero.return_card_to_hand`: from the table, the discard or the turn back to hand.
    pub fn return_card_to_hand(&mut self, h: u8, card: CardId) {
        let hero = &mut self.heroes[h as usize];
        assert!(!hero.hand.contains(&card), "card already in hand");
        self.cards[card as usize].set_state(CardState::Hand);
        self.cards[card as usize].facedown = false;
        hero.hand.push(card);
        if let Some(slot) = hero.played.iter_mut().find(|c| **c == Some(card)) {
            *slot = None;
        }
        hero.discard.retain(|c| *c != card);
        if hero.current == Some(card) {
            hero.current = None;
        }
    }

    /// `remove_entity`: leaves the board (stays registered).
    pub fn remove(&mut self, e: EntityId) {
        let Some(t) = self.pos[e as usize] else {
            return;
        };
        Arc::make_mut(&mut self.pos)[e as usize] = None;
        if self.occupant[t as usize] == Some(e) {
            Arc::make_mut(&mut self.occupant)[t as usize] = None;
        }
        // Like `del` on a dictionary: whoever came after moves up one position.
        let entities = Arc::make_mut(&mut self.entities);
        let rank = std::mem::take(&mut entities[e as usize].rank);
        for (other, pos) in entities.iter_mut().zip(self.pos.iter()) {
            if pos.is_some() && other.rank > rank {
                other.rank -= 1;
            }
        }
    }

    /// The entities on the board, in the order of Python's `entity_locations` keys. This is the order
    /// in which units are offered in a choice. The order lives in `Entity::rank`, and not
    /// in a list, so the state does not have one more block to copy on each rehearsal.
    pub fn board_order(&self) -> Vec<EntityId> {
        let mut order = vec![0; self.pos.iter().flatten().count()];
        for (e, pos) in self.pos.iter().enumerate() {
            if pos.is_some() {
                order[self.entities[e].rank as usize] = e as EntityId;
            }
        }
        order
    }

    pub fn place(&mut self, e: EntityId, t: TileId) {
        assert!(
            self.occupant[t as usize].is_none_or(|o| o == e),
            "tile occupied"
        );
        let occupant = Arc::make_mut(&mut self.occupant);
        match self.pos[e as usize] {
            Some(old) => occupant[old as usize] = None,
            None => {
                let rank = self.pos.iter().flatten().count() as u16;
                Arc::make_mut(&mut self.entities)[e as usize].rank = rank;
            }
        }
        occupant[t as usize] = Some(e);
        Arc::make_mut(&mut self.pos)[e as usize] = Some(t);
    }

    /// `record_public_revealed_card(hero, card)`: `h`'s card was revealed in public (turned
    /// face up at the reveal, discarded, shown by a card or revealed by a guess).
    /// Only writes with `Game::tracks_reveals`; the same card does not enter twice.
    #[inline]
    pub fn record_reveal(&mut self, game: &Game, h: u8, card: CardId) {
        if game.tracks_reveals && !self.heroes[h as usize].revealed.contains(&card) {
            self.heroes[h as usize].revealed.push(card);
        }
    }

    /// Emits an event (the `events=[GameEvent(...)]` of a Python `StepResult`). The event is
    /// only built if someone is collecting; the rehearsal only learns that one went out.
    #[inline]
    pub fn emit(&mut self, event: impl FnOnce() -> GameEvent) {
        self.events.seen = true;
        if self.live() {
            self.collect(event);
        }
    }

    /// Out of line and cold: building the event does not fatten the step that emits it.
    #[cold]
    #[inline(never)]
    fn collect(&mut self, event: impl FnOnce() -> GameEvent) {
        if let Some(list) = &mut self.events.list {
            list.push(event());
        }
    }

    /// The game is live: someone collects the events and shows the requests. It is the on/off
    /// switch for what only the live game needs; turn it on with `st.events = Events::on()`.
    #[inline]
    pub fn live(&self) -> bool {
        self.events.list.is_some()
    }

    /// The request numbers (`Request::context`, `Request::option_info`) are filled in. A separate
    /// switch (`Events::numbers`): the live game turns it on together with collection, the bot turns it on alone.
    #[inline]
    pub fn numbers(&self) -> bool {
        self.events.numbers
    }

    /// The events emitted since the last time, in order (a command's `SessionResult.events`).
    /// Empty if nobody is collecting.
    pub fn take_events(&mut self) -> Vec<GameEvent> {
        self.events
            .list
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }
}

/// `GameSetup.create_game` (no clock; cheats stay off, whoever wants them turns on
/// `Game::cheats_enabled` afterwards; the coin comes from the seed).
pub fn create_game(
    board: Board,
    all_heroes: &[HeroDef],
    red: &[&str],
    blue: &[&str],
    game_type: GameType,
    seed: u128,
) -> Result<(Game, State), SetupError> {
    let (waves, lives) = game_config(game_type, red.len() + blue.len(), board.lanes.len())?;
    let battle_zones: Vec<ZoneId> = board
        .lanes
        .iter()
        .enumerate()
        .map(|(i, lane)| {
            board
                .starting_battle_zones
                .iter()
                .find(|(l, _)| *l == i)
                .map(|(_, z)| *z)
                .unwrap_or(lane.zones[lane.zones.len() / 2])
        })
        .collect();

    let mut game = Game {
        board,
        cards: Vec::new(),
        effects: Vec::new(),
        heroes: Vec::new(),
        game_type,
        seed,
        starting_lives: lives,
        cheats_enabled: false,
        rules_version: crate::domain::rules_version::CURRENT,
        tracks_turn_discards: false,
        tracks_reveals: false,
        offer_filter: 0,
        human_offer_filter: 0,
        idle_skills_hidden: true,
        has_stat_auras: false,
        has_action_preventer: false,
        card_index: std::sync::OnceLock::new(),
    };
    let tiles = game.board.tiles.len();
    let mut st = State {
        phase: Phase::Setup,
        round: 1,
        turn: 1,
        tie_breaker: Team::Red,
        lives: [lives; 2],
        waves: vec![waves; game.board.lanes.len()].into(),
        battle_zones: battle_zones.into(),
        next_entity_id: 1,
        entities: std::sync::Arc::new([]),
        pos: std::sync::Arc::new([]),
        occupant: vec![None; tiles].into(),
        heroes: CowList::default(),
        cards: Vec::new(),
        minions: std::sync::Arc::new([Vec::new(), Vec::new()]),
        token_pool: std::sync::Arc::new([]),
        last_turn_positions: std::sync::Arc::new([]),
        stack: Vec::new(),
        ctx: Default::default(),
        request: None,
        pending_inputs: Vec::new(),
        unresolved: Vec::new(),
        current_actor: None,
        acting: None,
        resolution_owner: None,
        active_effects: Vec::new(),
        topology: false,
        passive_grants: false,
        multi_piece: false,
        probe_depth: 0,
        in_simulation: false,
        in_net: false,
        marking: false,
        hidden_read: false,
        answer_forced: false,
        heroes_defeated_this_round: Vec::new(),
        markers: [None; 3],
        marker_order: MarkerOrder::default(),
        card_guess: None,
        winner: None,
        individual_winner: None,
        pending_upgrades: Vec::new(),
        upgrade_reveal: None,
        events: Events::default(),
    };

    // The heroes' entities (entity index = hero index) and, after them, the pieces of
    // those with several (`create_hero_pieces`): they stay registered off the board until placed.
    let mut hero_defs = Vec::new();
    for name in red.iter().chain(blue) {
        let def = all_heroes
            .iter()
            .find(|h| h.name == *name)
            .ok_or_else(|| SetupError::UnknownHero(name.to_string()))?;
        hero_defs.push(def);
    }
    for hi in 0..hero_defs.len() {
        st.new_entity(EntityKind::Hero(hi as u8));
    }
    let mut hero_pieces: Vec<Vec<EntityId>> = Vec::new();
    for (hi, def) in hero_defs.iter().enumerate() {
        hero_pieces.push(
            (1..=def.piece_supply)
                .map(|n| st.new_piece(hi as u8, n))
                .collect(),
        );
    }

    // Heroes: reds and then blues, each on the first free spawn of the team.
    let mut hero_states = Vec::new();
    for (team, names) in [(Team::Red, red), (Team::Blue, blue)] {
        let spawns: Vec<TileId> = game
            .board
            .spawn_points
            .iter()
            .filter(|sp| sp.team == team && sp.kind == SpawnKind::Hero)
            .map(|sp| game.board.tile_at(sp.hex).unwrap())
            .collect();
        for name in names {
            let hi = game.heroes.len();
            let def = hero_defs[hi];
            let add = |c: &CardDef, game: &mut Game, st: &mut State| -> CardId {
                game.cards.push(c.clone());
                st.cards.push(CardInst {
                    state: c.state,
                    facedown: c.is_facedown,
                    played_this_round: false,
                    passive_uses_this_turn: 0,
                    initiative_override: 0,
                });
                (game.cards.len() - 1) as CardId
            };
            let start = game.cards.len() as CardId;
            let mut hand = Vec::new();
            for c in &def.deck {
                let id = add(c, &mut game, &mut st);
                if matches!(c.tier, Tier::I | Tier::Untiered) && !c.starts_in_deck {
                    st.cards[id as usize].set_state(CardState::Hand);
                    st.cards[id as usize].facedown = false;
                    hand.push(id);
                } else {
                    st.cards[id as usize].set_state(CardState::Deck);
                }
            }
            let deck = start..game.cards.len() as CardId;
            let ultimate = def
                .ultimate_card
                .as_ref()
                .map(|c| add(c, &mut game, &mut st));
            let s0 = game.cards.len() as CardId;
            for c in &def.spells {
                add(c, &mut game, &mut st);
            }
            let spells = s0..game.cards.len() as CardId;
            game.heroes.push(GameHero {
                id: def.id.clone(),
                name: def.name.clone(),
                title: def.title.clone(),
                team,
                deck,
                ultimate,
                spells,
                pieces: hero_pieces[hi].clone(),
            });
            let entity = hi as EntityId;
            hero_states.push(HeroState {
                entity,
                hand,
                discard: Vec::new(),
                played: Vec::new(),
                current: None,
                gold: 0,
                level: 1,
                items: Vec::new(),
                resolved_turn_count: 0,
                rune_slots: None,
                extra: None,
                pending_second: None,
                planning_done: false,
                turn_discards: Vec::new(),
                revealed: Vec::new(),
                wish_cast_count: 0,
            });
            let spot = spawns
                .iter()
                .copied()
                .find(|t| st.occupant[*t as usize].is_none())
                .or_else(|| {
                    // 8 to 10 players: free tile next to an occupied spawn, in the fixed order.
                    spawns
                        .iter()
                        .filter(|t| st.occupant[**t as usize].is_some())
                        .find_map(|t| {
                            game.board.neighbors[*t as usize]
                                .iter()
                                .flatten()
                                .copied()
                                .find(|n| {
                                    !game.board.tile(*n).terrain
                                        && st.occupant[*n as usize].is_none()
                                })
                        })
                });
            let spot = spot.ok_or_else(|| SetupError::NoFreeSpawn(name.to_string()))?;
            // The multi-piece hero never occupies the board: piece 1 goes in his place.
            st.place(hero_pieces[hi].first().copied().unwrap_or(entity), spot);
        }
    }
    st.heroes = hero_states.into();
    st.multi_piece = game.heroes.iter().any(|h| !h.pieces.is_empty());

    game.effects = game
        .cards
        .iter()
        .map(|c| crate::effects::info(&c.effect_id))
        .collect::<Result<_, _>>()?;
    // Spells have their own registry (`get_for_card`): the spell's applies before the card's.
    for gh in &game.heroes {
        for c in gh.spells.clone() {
            game.effects[c as usize] =
                crate::effects::spell_info(&game.cards[c as usize].effect_id)?;
        }
    }
    game.tracks_turn_discards = game
        .cards
        .iter()
        .any(|c| matches!(c.effect_id.as_str(), "time_capsule" | "future_proof"));
    game.has_stat_auras = game
        .effects
        .iter()
        .flatten()
        .any(|e| !e.stat_auras.is_empty());
    game.has_action_preventer = game.effects.iter().flatten().any(|e| e.prevents_action);

    // Trinkets' Turret: right after the heroes, off the board until the first placement.
    if game.has_turret() {
        st.new_entity(EntityKind::Turret);
    }

    // Tokens, in type order; the 4 mines get numbers together, with the types shuffled.
    let mut token_pool = vec![Vec::new(); TOKEN_SUPPLY.len()];
    for (ti, (tt, supply, _)) in TOKEN_SUPPLY.iter().enumerate() {
        match tt {
            TokenType::MineDud => {}
            TokenType::MineBlast => {
                let mut types = vec![TokenType::MineBlast; *supply as usize];
                types.extend(std::iter::repeat_n(
                    TokenType::MineDud,
                    TOKEN_SUPPLY[ti + 1].1 as usize,
                ));
                PyRandom::from_text(&format!("goa2:mine-supply:{seed}")).shuffle(&mut types);
                for t in types {
                    let e = st.new_entity(EntityKind::Token(t));
                    token_pool[t as usize].push(e);
                }
            }
            _ => {
                for _ in 0..*supply {
                    let e = st.new_entity(EntityKind::Token(*tt));
                    token_pool[ti].push(e);
                }
            }
        }
    }

    st.token_pool = token_pool.into();

    // Initial minions in each lane's battle zone, in the order of Python's set.
    let mut minions = [Vec::new(), Vec::new()];
    for lane in 0..game.board.lanes.len() {
        let zone = &game.board.zones[st.battle_zones[lane] as usize];
        for &t in &zone.py_order {
            // `Board.get_spawn_point` returns the first spawn in the list at that tile.
            let hex = game.board.tile(t).hex;
            let Some(sp) = game.board.spawn_points.iter().find(|sp| sp.hex == hex) else {
                continue;
            };
            if let SpawnKind::Minion(kind) = sp.kind {
                let e = st.new_entity(EntityKind::Minion {
                    team: sp.team,
                    kind,
                    lane: lane as u8,
                });
                minions[sp.team.index()].push(e);
                st.place(e, t);
            }
        }
    }
    st.minions = std::sync::Arc::new(minions);

    st.tie_breaker = PyRandom::from_int(seed).choice(&[Team::Red, Team::Blue]);
    st.last_turn_positions = st.pos.clone();
    st.phase = Phase::Planning;
    Ok((game, st))
}

/// The state digest the Python recorder writes (`trace_games.py: digest`).
pub fn digest(game: &Game, st: &State) -> Value {
    let card = |c: CardId| game.cards[c as usize].id.clone();
    let sorted = |v: &[CardId]| {
        let mut ids: Vec<String> = v.iter().map(|c| card(*c)).collect();
        ids.sort();
        ids
    };
    let mut heroes = serde_json::Map::new();
    for (gh, h) in game.heroes.iter().zip(&st.heroes) {
        // Python sorts the pairs (`StatType` is text): by name, not by the enum's order.
        let mut items = h.items.clone();
        items.sort_by_key(|(s, _)| s.name());
        let mut hero = json!({
            "hand": sorted(&h.hand),
            "discard": sorted(&h.discard),
            "played": h.played.iter().map(|c| c.map(card)).collect::<Vec<_>>(),
            "current": h.current.map(card),
            "gold": h.gold,
            "level": h.level,
            "items": items.iter().map(|(s, v)| (s.name().to_string(), json!(v))).collect::<serde_json::Map<_, _>>(),
        });
        // Only with runes placed (Snorri): the other heroes' digest does not change.
        if let Some(slots) = h.rune_slots {
            hero["rune_slots"] = json!(slots.map(|r| r.name()));
        }
        // Only the hero with spells (Gydion): the book, the cast ones and the Wish count.
        if !gh.spells.is_empty() {
            let in_state = |s: CardState| {
                let mut ids: Vec<String> = gh
                    .spells
                    .clone()
                    .filter(|&c| st.cards[c as usize].state == s)
                    .map(card)
                    .collect();
                ids.sort();
                ids
            };
            hero["spellbook"] = json!(in_state(CardState::Spellbook));
            hero["cast_spells"] = json!(in_state(CardState::OutsideSpellbook));
            hero["wish_cast_count"] = json!(h.wish_cast_count);
        }
        heroes.insert(gh.id.clone(), hero);
    }
    let mut loc: Vec<(String, i8, i8)> = st
        .entities
        .iter()
        .zip(st.pos.iter())
        .filter_map(|(e, p)| {
            p.map(|t| {
                (
                    game.entity_py_id(e),
                    game.board.tile(t).hex.q,
                    game.board.tile(t).hex.r,
                )
            })
        })
        .collect();
    loc.sort();
    let lanes = &game.board.lanes;
    json!({
        "phase": st.phase.name(),
        "round": st.round,
        "turn": st.turn,
        "loc": loc.iter().map(|(e, q, r)| json!([e, q, r])).collect::<Vec<_>>(),
        "heroes": heroes,
        "lives": {"RED": st.lives[0], "BLUE": st.lives[1]},
        "wave": lanes.iter().zip(st.waves.iter()).map(|(l, w)| (l.id.clone(), json!(w))).collect::<serde_json::Map<_, _>>(),
        "bz": lanes.iter().zip(st.battle_zones.iter())
            .map(|(l, z)| (l.id.clone(), json!(game.board.zones[*z as usize].id))).collect::<serde_json::Map<_, _>>(),
        "tie": st.tie_breaker.name(),
    })
}

/// The bit mask of these seats (bit `h` is hero `h`; a seat past 15 is left out).
fn seat_mask(seats: impl IntoIterator<Item = u8>) -> u16 {
    seats
        .into_iter()
        .filter_map(|h| 1u16.checked_shl(u32::from(h)))
        .fold(0, |mask, bit| mask | bit)
}
