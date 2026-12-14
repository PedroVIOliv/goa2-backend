//! The random bot: Python's `RandomAgent`, with the same generator and the same order of draws.
//!
//! Reference: `automata/agents/random_agent.py`. One generator per hero, seeded as production
//! seeds the agents (`HeuristicAgent(seed=game_seed * 16 + index)`: the index is the hero's
//! position at the table). Each draw spends the same 32-bit words as CPython's
//! (`goa2::py::PyRandom`), so the list of moves comes out equal to Python's from the seed alone.

use crate::agent::{Agent, Answer, Ask, Plan};
use goa2::domain::state::{CardId, Game, State};
use goa2::engine::ReqKind;
use goa2::engine::end_phase::upgrade_options;
use goa2::py::PyRandom;

/// The random agents of a table: `rngs[h]` is hero `h`'s generator.
pub struct RandomBot {
    rngs: Vec<PyRandom>,
}

impl RandomBot {
    /// One generator per hero, each seeded as `random.Random(seed)`.
    pub fn new(seeds: impl IntoIterator<Item = u128>) -> RandomBot {
        RandomBot {
            rngs: seeds.into_iter().map(PyRandom::from_int).collect(),
        }
    }

    /// The seed that production gives hero `index` of a game with seed `world_seed`.
    pub fn production_seed(world_seed: u64, index: usize) -> u128 {
        u128::from(world_seed) * 16 + index as u128
    }

    /// A bot for each hero of the table, with production's seeds.
    pub fn for_game(game: &Game, world_seed: u64) -> RandomBot {
        RandomBot::new((0..game.heroes.len()).map(|i| RandomBot::production_seed(world_seed, i)))
    }

    /// 32-bit words that hero's generator has already spent.
    pub fn words_drawn(&self, hero: u8) -> u64 {
        self.rngs[hero as usize].words_drawn()
    }
}

/// The `RandomAgent`'s choice in an ordinary request.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    /// The position of the drawn option in `Request::options`.
    Option(usize),
    /// Skip the request.
    Skip,
}

/// `choose_planning`: a card drawn from the hand; an empty hand, passes (without drawing).
///
/// The three choices (`pick_card`, `pick_option` and `pick_upgrade`) are the `RandomAgent`'s draw
/// over what the bot needs to see, without the game: the `RandomBot` uses them inside the conductor and the
/// live server (`server/src/bots.rs`), which decides on a separate thread with only the hand and the number
/// of options, uses the same ones. There is a single draw, so both spend the same words of the generator.
pub fn pick_card(rng: &mut PyRandom, hand: &[CardId]) -> Plan {
    if hand.is_empty() {
        Plan::Pass
    } else {
        Plan::Commit(rng.choice(hand))
    }
}

/// `choose_input` in an ordinary request: a drawn option; where the request allows skipping, 1 time in 10 it skips
/// (the `random()` draw only happens if there is an option and skipping is possible). With no option, it skips if it can;
/// `None` when there is no option and it cannot skip.
pub fn pick_option(rng: &mut PyRandom, options: usize, can_skip: bool) -> Option<Pick> {
    if options > 0 && !(can_skip && rng.random() < 0.1) {
        return Some(Pick::Option(rng.randbelow(options as u32) as usize));
    }
    can_skip.then_some(Pick::Skip)
}

/// `choose_input` in the `UPGRADE_PHASE`: draws, in this order, the hero among those who still owe an
/// upgrade, the pair and the card of the pair (`candidates`: per hero, the pairs offered, without empties).
/// `None` if nobody owes anything.
pub fn pick_upgrade(
    rng: &mut PyRandom,
    candidates: &[(u8, Vec<[CardId; 2]>)],
) -> Option<(u8, CardId)> {
    if candidates.is_empty() {
        return None;
    }
    let (hero, pairs) = &candidates[rng.randbelow(candidates.len() as u32) as usize];
    let pair = pairs[rng.randbelow(pairs.len() as u32) as usize];
    Some((*hero, pair[rng.randbelow(2) as usize]))
}

impl Agent for RandomBot {
    fn plan(&mut self, _game: &Game, st: &State, hero: u8) -> Plan {
        pick_card(
            &mut self.rngs[hero as usize],
            &st.heroes[hero as usize].hand,
        )
    }

    /// In the upgrade the hero, the pair and the card of the pair; in the other requests `pick_option`.
    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let rng = &mut self.rngs[ask.owner as usize];
        if ask.request.kind == ReqKind::UpgradePhase {
            let candidates: Vec<(u8, Vec<[CardId; 2]>)> = ask
                .owned
                .iter()
                .map(|&h| (h, upgrade_options(game, st, h)))
                .filter(|(_, pairs)| !pairs.is_empty())
                .collect();
            return pick_upgrade(rng, &candidates)
                .map(|(hero, card)| Answer::Upgrade { hero, card });
        }
        let options = &ask.request.options;
        match pick_option(rng, options.len(), ask.request.can_skip)? {
            Pick::Option(i) => Some(Answer::Sel(options[i])),
            Pick::Skip => Some(Answer::Skip),
        }
    }
}
