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
use crate::generate::league::Entrant;
use crate::generate::seed::{self, Stream};
use crate::search::{
    BotError, FullRoot, FullSearch, Leaf, MAX_ITERATIONS, SearchBot, SearchBotConfig, SearchConfig,
};
use crate::style::Style;
use crate::thumb::{Config, Memos, Thumb};
use goa2::domain::board::Team;
use goa2::domain::state::{CardId, Game, State};
use goa2::py::PyRandom;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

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
    hybrid_bot_styled(
        game,
        search,
        search_seed,
        env_seed,
        memos,
        Styling::default(),
        leaf,
    )
}

/// The styles of a team's rules of thumb.
#[derive(Copy, Clone, Debug, Default)]
pub struct Styling<'a> {
    /// A style for each hero of the table (`styles[i]` for hero `i`; the heroes past the end of the
    /// slice play the default style), in all three rules of thumb of the team.
    pub styles: &'a [Style],
    /// With a pool, the search imagines each enemy hero with a style drawn from it in every
    /// simulation (`Thumb::imagining`), in the search's rule of thumb and in the leaf that follows
    /// it; the root's prior and the decisions outside the search keep `styles`.
    pub imagine: Option<&'a Arc<[Style]>>,
}

/// A pool of styles and the text each one came from (what `meta.json` names).
#[derive(Clone, Debug)]
pub struct StylePool {
    pub labels: Vec<String>,
    pub styles: Arc<[Style]>,
}

impl StylePool {
    /// `A,B,...`: each item is one style in the league's syntax (a preset, `sampled:K`, `file:PATH`).
    /// `flag` names the option in the error.
    pub fn parse(flag: &str, text: &str) -> Result<StylePool, GenerateError> {
        let labels: Vec<String> = text
            .split(',')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from)
            .collect();
        if labels.is_empty() {
            return Err(GenerateError::Option(format!(
                "{flag} needs at least one style"
            )));
        }
        let styles = labels
            .iter()
            .map(|t| Entrant::pool_style(t))
            .collect::<Result<Arc<[Style]>, _>>()?;
        Ok(StylePool { labels, styles })
    }

    /// The place in the pool of the style that hero `hero` (an index into `Game::heroes`) is dealt in
    /// the game of `world_seed`: a draw from a generator born from the two, so the same game always
    /// deals the same table, in any order and on any thread.
    pub fn deal(&self, world_seed: u64, hero: usize) -> usize {
        const SALT: u128 = 0xDE_A1_57_71_E5;
        let seed = ((u128::from(world_seed) << 8) | (hero as u128 & 0xFF)) ^ (SALT << 64);
        PyRandom::from_int(seed)
            .choice_index(self.styles.len())
            .unwrap_or(0)
    }
}

/// The full search of `--full-share` and `--full-iterations`: that share of the search decisions runs
/// `iterations` simulations without the lock (and is the only one that becomes a policy row).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct FullPlan {
    pub share: f64,
    pub iterations: u32,
}

impl FullPlan {
    /// A share in (0, 1] and simulations from 1 to the tree's cap.
    pub fn new(share: f64, iterations: u32) -> Result<FullPlan, GenerateError> {
        if !(share > 0.0 && share <= 1.0) {
            return Err(GenerateError::Option(
                "--full-share is a share in (0, 1]".into(),
            ));
        }
        if !(1..=MAX_ITERATIONS).contains(&iterations) {
            return Err(GenerateError::Option(format!(
                "--full-iterations takes simulations from 1 to {MAX_ITERATIONS}"
            )));
        }
        Ok(FullPlan { share, iterations })
    }
}

/// What a generation can vary on top of today's. Every part is off by default, and off it costs nothing
/// and changes no byte of what is recorded.
#[derive(Clone, Debug, Default)]
pub struct Variety {
    /// `--styles`: each hero of each game is dealt a style from this pool.
    pub styles: Option<StylePool>,
    /// `--imagine`: in the search, the enemy heroes play styles drawn from this pool in every simulation.
    pub imagine: Option<StylePool>,
    /// `--full-share` and `--full-iterations`: playout cap randomization.
    pub full: Option<FullPlan>,
    /// `--net-prior W`: in every search (the quick ones and the full ones), the root's prior is
    /// `(1 - W) * rule of thumb + W * the policy head of the network that judges the leaves`; W is in
    /// (0, 1]. The search that makes a policy row's target then reads the policy it trains.
    pub net_prior: Option<f64>,
}

/// `--net-prior`'s weight: in (0, 1] (0 is the option off: leave it out).
pub fn check_net_prior(w: f64) -> Result<f64, GenerateError> {
    if w > 0.0 && w <= 1.0 {
        Ok(w)
    } else {
        Err(GenerateError::Option(
            "--net-prior is a weight in (0, 1]".into(),
        ))
    }
}

impl Variety {
    /// Nothing varies: today's generation.
    pub fn is_off(&self) -> bool {
        self.styles.is_none()
            && self.imagine.is_none()
            && self.full.is_none()
            && self.net_prior.is_none()
    }

    /// The search configuration of a team, with what this generation varies in it.
    fn searching(&self, search: SearchConfig) -> SearchConfig {
        search.with_net_prior(self.net_prior.unwrap_or(0.0))
    }

    /// What varies, in one line for the log; empty when nothing does.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(p) = &self.styles {
            parts.push(format!(
                "a style dealt per hero from {}",
                p.labels.join(",")
            ));
        }
        if let Some(p) = &self.imagine {
            parts.push(format!("enemies imagined from {}", p.labels.join(",")));
        }
        if let Some(f) = &self.full {
            parts.push(format!(
                "{} of the search decisions run {} simulations without the lock",
                f.share, f.iterations
            ));
        }
        if let Some(w) = self.net_prior {
            parts.push(format!(
                "the root's prior is the rule of thumb's mixed with the network's policy at weight {w}"
            ));
        }
        parts.join("; ")
    }

    /// For each hero of the table (an index into `Game::heroes`, red first), the place in `styles` of
    /// the style it is dealt in the game of `world_seed`; empty without `--styles`.
    pub fn dealt(&self, world_seed: u64, heroes: usize) -> Vec<usize> {
        self.styles
            .as_ref()
            .map(|pool| (0..heroes).map(|h| pool.deal(world_seed, h)).collect())
            .unwrap_or_default()
    }

    /// What the game's identity gains (`generator_config_id`); `None` when off, so today's ids stay.
    pub fn identity(&self) -> Option<Value> {
        if self.is_off() {
            return None;
        }
        let pool = |p: &StylePool| p.styles.iter().map(Style::to_json).collect::<Vec<_>>();
        let mut identity = json!({
            "styles": self.styles.as_ref().map(|p| json!({"pool": pool(p), "deal": "pyrandom-salted-v1"})),
            "imagine": self.imagine.as_ref().map(pool),
            "full_search": self.full.map(|f| json!({
                "share": f.share,
                "iterations": f.iterations,
                "draw": "sha256-v1",
            })),
        });
        // Only when on: a generation that varies something else keeps the id it had.
        if let (Some(w), Value::Object(map)) = (self.net_prior, &mut identity) {
            map.insert("net_prior".into(), json!(w));
        }
        Some(identity)
    }
}

/// Where the production agent leaves the root of a decision that ran the full search, for whoever records
/// the move to see (as `Notes` does for the upgrade's score). `None` after any other answer.
pub type Roots = Rc<RefCell<Option<FullRoot>>>;

/// `hybrid_bot` with the styles of `styling`.
pub fn hybrid_bot_styled<L: Leaf + Send>(
    game: &Game,
    search: SearchConfig,
    search_seed: &[u8],
    env_seed: &[u8],
    memos: &Memos,
    styling: Styling<'_>,
    leaf: impl FnOnce(Thumb) -> Result<L, GenerateError>,
) -> Result<SearchBot<L>, GenerateError> {
    let styles = styling.styles;
    let policy_cfg = Config {
        try_upgrades: false,
        ..Config::production()
    };
    let thumb =
        |config| Thumb::for_team_sharing(game, env_seed, config, memos.clone()).with_styles(styles);
    let mut policy = thumb(policy_cfg);
    if let Some(pool) = styling.imagine {
        policy = policy.imagining(Arc::clone(pool));
    }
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
    /// Where the full decisions' roots go, if the generation mixes full and quick searches.
    roots: Option<Roots>,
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
        leaf: impl FnMut(Thumb) -> Result<L, GenerateError>,
    ) -> Result<Production<L>, GenerateError> {
        Production::varied(
            game,
            namespace,
            world_seed,
            iterations,
            &Variety::default(),
            notes,
            leaf,
        )
    }

    /// `new` with what `variety` changes: the styles dealt to the heroes, the enemies imagined in the
    /// search and the full search on a share of the decisions. With `Variety::default()` it is `new`.
    pub fn varied(
        game: &Game,
        namespace: &str,
        world_seed: u64,
        iterations: u32,
        variety: &Variety,
        notes: Notes,
        mut leaf: impl FnMut(Thumb) -> Result<L, GenerateError>,
    ) -> Result<Production<L>, GenerateError> {
        let memos = Memos::new(game);
        let table: Vec<Style> = match &variety.styles {
            Some(pool) => variety
                .dealt(world_seed, game.heroes.len())
                .into_iter()
                .map(|at| pool.styles.get(at).copied().unwrap_or_default())
                .collect(),
            None => Vec::new(),
        };
        let styling = Styling {
            styles: &table,
            imagine: variety.imagine.as_ref().map(|p| &p.styles),
        };
        let mut team = |side: Team| {
            let mut bot = hybrid_bot_styled(
                game,
                variety.searching(SearchConfig::production(iterations)),
                &seed::derive(namespace, world_seed, side, Stream::Search),
                &seed::derive(namespace, world_seed, side, Stream::Environment),
                &memos,
                styling,
                &mut leaf,
            )?;
            if let Some(full) = variety.full {
                bot.set_full_search(FullSearch {
                    share: full.share,
                    search: variety
                        .searching(SearchConfig::production(full.iterations).without_lock()),
                })
                .map_err(|e| GenerateError::Search(e.to_string()))?;
            }
            Ok::<_, GenerateError>(bot)
        };
        let red = team(Team::Red)?;
        let blue = team(Team::Blue)?;
        Ok(Production {
            bots: [red, blue],
            notes,
            roots: None,
        })
    }

    /// Leaves the root of each decision that ran the full search in `roots` (and `None` after the others).
    pub fn with_roots(mut self, roots: Roots) -> Production<L> {
        self.roots = Some(roots);
        self
    }

    /// The decisions that could search so far in both teams, and how many ran the full search.
    pub fn full_counts(&self) -> (u64, u64) {
        self.bots
            .iter()
            .map(SearchBot::full_counts)
            .fold((0, 0), |(d, f), (dd, ff)| (d + dd, f + ff))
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
        let plan = self.bots[team].plan(game, st, hero);
        if let Some(roots) = &self.roots {
            *roots.borrow_mut() = self.bots[team].take_full_root();
        }
        plan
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
        if let Some(roots) = &self.roots {
            *roots.borrow_mut() = bot.take_full_root();
        }
        answer
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(text: &str) -> StylePool {
        StylePool::parse("--styles", text).expect("a pool")
    }

    #[test]
    fn a_pool_parses_the_leagues_styles_and_refuses_the_rest() {
        let p = pool("brawler, farmer,pusher,cautious,sampled:3");
        assert_eq!(
            p.labels,
            ["brawler", "farmer", "pusher", "cautious", "sampled:3"]
        );
        assert_eq!(p.styles.len(), 5);
        for bad in [
            "",
            " , ",
            "nobody",
            "mixed",
            "brawler@9",
            "file:/no/such/style.json",
        ] {
            assert!(StylePool::parse("--styles", bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_deal_is_a_function_of_the_game_and_the_hero_and_uses_the_whole_pool() {
        let p = pool("brawler,farmer,pusher,cautious");
        let table = |seed| (0..6).map(|h| p.deal(seed, h)).collect::<Vec<_>>();
        assert_eq!(table(7_000), table(7_000));
        // Asking for one hero alone, or in another order, changes nothing.
        assert_eq!(p.deal(7_000, 4), table(7_000)[4]);
        let mut seen = [0usize; 4];
        for seed in 0..500 {
            for place in table(seed) {
                seen[place] += 1;
            }
        }
        // 3,000 deals over 4 styles: nobody far from 750.
        assert!(seen.iter().all(|&n| (600..900).contains(&n)), "{seen:?}");
        // A one-style pool deals that style.
        assert_eq!(pool("brawler").deal(9, 3), 0);
    }

    #[test]
    fn the_variety_is_off_by_default_and_adds_nothing_to_the_identity() {
        let off = Variety::default();
        assert!(off.is_off());
        assert!(off.identity().is_none());
        assert!(off.dealt(5, 6).is_empty());
        let on = Variety {
            full: Some(FullPlan::new(0.25, 32).expect("a plan")),
            ..Variety::default()
        };
        assert!(!on.is_off());
        assert!(on.identity().is_some());
    }

    #[test]
    fn the_net_prior_changes_the_identity_only_when_on() {
        let full = Variety {
            full: Some(FullPlan::new(0.25, 32).expect("a plan")),
            ..Variety::default()
        };
        // Another option's identity has no `net_prior` key: its id does not move.
        assert!(
            full.identity()
                .is_some_and(|i| i.get("net_prior").is_none())
        );
        let both = Variety {
            net_prior: Some(0.5),
            ..full.clone()
        };
        assert_eq!(both.identity().expect("on")["net_prior"], 0.5);
        assert_ne!(both.identity(), full.identity());
        let only = Variety {
            net_prior: Some(0.5),
            ..Variety::default()
        };
        assert!(!only.is_off());
        assert!(only.summary().contains("0.5"));
        // The weight reaches the search of the team, and 0.5 and 1 are two generators.
        assert_eq!(only.searching(SearchConfig::production(9)).net_prior, 0.5);
        assert_eq!(
            Variety::default()
                .searching(SearchConfig::production(9))
                .net_prior,
            0.0
        );
        let whole = Variety {
            net_prior: Some(1.0),
            ..Variety::default()
        };
        assert_ne!(only.identity(), whole.identity());
        assert!(check_net_prior(0.5).is_ok() && check_net_prior(1.0).is_ok());
        for bad in [0.0, -0.1, 1.01, f64::NAN, f64::INFINITY] {
            assert!(check_net_prior(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_full_plan_needs_a_share_and_simulations_in_range() {
        assert!(FullPlan::new(0.25, 32).is_ok());
        assert!(FullPlan::new(1.0, 1).is_ok());
        for share in [0.0, -0.1, 1.01, f64::NAN, f64::INFINITY] {
            assert!(FullPlan::new(share, 32).is_err(), "{share}");
        }
        for iterations in [0, MAX_ITERATIONS + 1] {
            assert!(FullPlan::new(0.25, iterations).is_err(), "{iterations}");
        }
    }
}
