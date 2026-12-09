//! The generator's production agent (B10): `_hybrid_agent` from `native_generation.py`.
//!
//! One `SearchBot` per team (Python creates one `ISMCTSAgent` per side and hands it to all the heroes
//! of the side), with the configuration of `SearchConfig::production(n)` (search with the rule of
//! thumb's prior, a 2-round continuation by the rule of thumb, evidence lock and, with fewer than 16
//! simulations, `skip_settled_roots`) and the hybrid leaf (`HybridLeaf`: the rule of thumb plays up to the
//! stable boundary and the network gives the score). Each team has **three** rules of thumb, all born from the
//! team's same environment seed and each with its own generator, like the three
//! `HeuristicAgent(seed, live_hints=True)` of Python:
//!
//! - the environment's, the continuation's and the prior's (`policy`, without `try_upgrades`);
//! - the leaf's (`HybridLeaf`, the same configuration);
//! - the one for what is decided without search, the upgrade (`decision`, with `try_upgrades`).
//!
//! The search's error brings the game down (in Python the exception goes up to the generator's loop): the
//! `SearchBot` keeps the failure and returns a move that the conductor refuses; whoever plays reads
//! `Production::take_failure` and discards the game, without going on with an invented move.

use crate::agent::{Agent, Answer, Ask, Plan};
use crate::generate::GenerateError;
use crate::generate::seed::{self, Stream};
use crate::search::{BotError, Leaf, SearchBot, SearchBotConfig, SearchConfig};
use crate::style::Style;
use crate::thumb::{Config, Memos, Thumb};
use goa2::domain::board::Team;
use goa2::domain::state::{CardId, Game, State};
use std::cell::RefCell;
use std::rc::Rc;

/// The score of the last upgrade that the rule of thumb rehearsed: the hero and the lives ahead of each card
/// offered (`upgrade_scores`).
pub type Note = (u8, Vec<(CardId, f64)>);

/// Where the agent leaves the score of the last upgrade for whoever records the move to see. It stays `None` after
/// any other answer (and after a drawn upgrade, which has no score).
pub type Notes = Rc<RefCell<Option<Note>>>;

/// A team's hybrid `SearchBot`: the three rules of thumb, the search seed and the leaf.
///
/// `search` is the search configuration (`SearchConfig::production(n)` in the generator). `leaf` receives the
/// leaf's rule of thumb and returns the leaf (the network, in the generator). `env_seed` and `search_seed` are
/// integers in bytes (most significant first). `memos` are the game's text notebooks,
/// which Python keeps in process globals: the team's three rules of thumb (and those of the other
/// team and of the rehearsals) read and write the same ones.
pub fn hybrid_bot<L: Leaf + Send>(
    game: &Game,
    search: SearchConfig,
    search_seed: &[u8],
    env_seed: &[u8],
    memos: &Memos,
    leaf: impl FnOnce(Thumb) -> Result<L, GenerateError>,
) -> Result<SearchBot<L>, GenerateError> {
    hybrid_bot_styled(game, search, search_seed, env_seed, memos, &[], leaf)
}

/// `hybrid_bot` with a style for each hero of the table (`styles[i]` for hero `i`; the heroes
/// past the end of the slice play the default style) in all three rules of thumb of the team.
pub fn hybrid_bot_styled<L: Leaf + Send>(
    game: &Game,
    search: SearchConfig,
    search_seed: &[u8],
    env_seed: &[u8],
    memos: &Memos,
    styles: &[Style],
    leaf: impl FnOnce(Thumb) -> Result<L, GenerateError>,
) -> Result<SearchBot<L>, GenerateError> {
    let policy_cfg = Config {
        try_upgrades: false,
        ..Config::production()
    };
    let thumb =
        |config| Thumb::for_team_sharing(game, env_seed, config, memos.clone()).with_styles(styles);
    let policy = thumb(policy_cfg);
    let leaf = leaf(thumb(policy_cfg))?;
    let decision = thumb(Config::production());
    let cfg = SearchBotConfig {
        search,
        seed: search_seed.to_vec(),
        workers: 1,
        timeout: None,
    };
    Ok(SearchBot::single(cfg, policy, None, decision, leaf))
}

/// A game's agent: one `SearchBot` per team, and each hero is answered by their team's.
pub struct Production<L: Leaf + Send> {
    bots: [SearchBot<L>; 2],
    notes: Notes,
}

impl<L: Leaf + Send> Production<L> {
    /// Builds the two teams with the derived seeds (`derive_native_generation_seed`). `leaf` is
    /// called once per team with the leaf's rule of thumb.
    pub fn new(
        game: &Game,
        namespace: &str,
        world_seed: u64,
        iterations: u32,
        notes: Notes,
        mut leaf: impl FnMut(Thumb) -> Result<L, GenerateError>,
    ) -> Result<Production<L>, GenerateError> {
        let memos = Memos::new(game);
        let mut team = |side: Team| {
            hybrid_bot(
                game,
                SearchConfig::production(iterations),
                &seed::derive(namespace, world_seed, side, Stream::Search),
                &seed::derive(namespace, world_seed, side, Stream::Environment),
                &memos,
                &mut leaf,
            )
        };
        let red = team(Team::Red)?;
        let blue = team(Team::Blue)?;
        Ok(Production {
            bots: [red, blue],
            notes,
        })
    }

    /// The first error that one of the teams stored (and from which team), once.
    pub fn take_failure(&mut self) -> Option<(Team, BotError)> {
        [Team::Red, Team::Blue]
            .into_iter()
            .find_map(|team| Some((team, self.bots[team.index()].take_failure()?)))
    }

    /// The bytes the two teams hold between decisions (trees and workspaces).
    pub fn bytes(&self) -> usize {
        self.bots.iter().map(SearchBot::bytes).sum()
    }
}

impl<L: Leaf + Send> Agent for Production<L> {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        let team = game.heroes[hero as usize].team.index();
        self.bots[team].plan(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let team = game.heroes[ask.owner as usize].team.index();
        let bot = &mut self.bots[team];
        let answer = bot.answer(game, st, ask);
        // The score is of the upgrade that just came out; any other answer erases it.
        *self.notes.borrow_mut() = match answer {
            Some(Answer::Upgrade { .. }) => bot.upgrade_scores().cloned(),
            _ => None,
        };
        answer
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}
