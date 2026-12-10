//! The league (`league`): styles of the rule of thumb playing each other.
//!
//! The gate and the 600-game yardstick (`arena`) measure a network against the rule of thumb
//! itself: a mirror. A bot can be good against that and bad against people. The league puts
//! several *styles* (`Style`: the presets, sampled ones, a different one per hero) at the same
//! table, plays every pair on the same seeds with the seats swapped, and prints who beats whom
//! with a 95% interval, and, next to it, how each style plays (`Behaviour`: whom it hits, how fast
//! it levels, how often it pushes, how games end).
//!
//! The game is the gate's: the seed picks the heroes (`random.Random(seed).sample(pool, 2n)`), the
//! first half are red; a pair plays twice with the same heroes on the same colours and the two
//! styles swapping seats. What a side is depends on `Bot`:
//!
//! - `Thumb`: the plain rule of thumb, one agent for the table, every hero with the style of its
//!   side (a generator per hero, `seed * 16 + hero`, as the production agent);
//! - `Classic`: a search with the material score and the same simulations as the gate's `classic`
//!   opponent, one `SearchBot` per team; its rule of thumb (the favourite, the continuation, the
//!   prior, the upgrade) plays the style;
//! - `Hybrid`: the production search with the network, the same way.
//!
//! In a search the team's rule of thumb also plays the heroes it does not control inside the
//! simulations; it gives every hero its own style, so a style assumes everybody plays like it.
//!
//! **Memory.** The league holds counters (`Tallies`), never the games: each game's result is added
//! to them and dropped. Every thread plays one game at a time.

use crate::agent::{Agent, Answer, Ask, Plan};
use crate::behaviour::{Behaviour, Ending, LEVEL_ROUNDS, Tracker, winner_team};
use crate::driver::{Limits, play};
use crate::generate::GenerateError;
use crate::generate::agent::hybrid_bot_styled;
use crate::net::Net;
use crate::search::{
    HybridLeaf, Leaf, Material, NetValue, SearchBot, SearchBotConfig, SearchConfig,
};
use crate::style::Style;
use crate::tensor::decision::Translator;
use crate::tensor::schema::Schemas;
use crate::thumb::{Config, Memos, Thumb};
use goa2::data::HeroDef;
use goa2::domain::board::Team;
use goa2::domain::state::{Game, GameType, State};
use goa2::py::PyRandom;
use std::fmt::Write;
use std::sync::Arc;

/// What plays a side.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Bot {
    Thumb,
    Classic,
    Hybrid,
}

/// One player of the league: a label and a way of playing.
#[derive(Clone, Debug, PartialEq)]
pub struct Entrant {
    pub label: String,
    /// The style every hero plays in every game; `None` for `mixed`, where every hero draws its
    /// own in every game (`Style::for_hero`).
    fixed: Option<Style>,
    /// One style per hero (an index into `Game::heroes`), for a table dealt seat by seat
    /// (`Entrant::dealt`); empty otherwise. It wins over `fixed`.
    dealt: Vec<Style>,
}

impl Entrant {
    /// `brawler`, `farmer`, `pusher`, `cautious` (the presets), `sampled:K` (a style drawn once
    /// from seed `K`, the same in every game), `file:PATH` (a `{knob: weight}` JSON file, as
    /// `evolve` writes) or `mixed` (each hero draws its own style from the game's seed, in every
    /// game).
    pub fn parse(text: &str) -> Result<Entrant, GenerateError> {
        let fixed = if let Some(style) = Style::preset(text) {
            Some(style)
        } else if text == "mixed" {
            None
        } else if let Some(k) = text.strip_prefix("sampled:") {
            let k: u64 = k.parse().map_err(|_| {
                GenerateError::Option(format!("{text:?}: sampled:K takes a number"))
            })?;
            Some(Style::sampled(&mut PyRandom::from_int(
                u128::from(k) + 0x5A_17_ED,
            )))
        } else if let Some(path) = text.strip_prefix("file:") {
            let bad = |e: String| GenerateError::Option(format!("{text:?}: {e}"));
            let raw = std::fs::read_to_string(path).map_err(|e| bad(e.to_string()))?;
            let json = serde_json::from_str(&raw).map_err(|e| bad(e.to_string()))?;
            Some(Style::from_json(&json).map_err(bad)?)
        } else {
            return Err(GenerateError::Option(format!(
                "{text:?} is not a style: brawler, farmer, pusher, cautious, sampled:K, file:PATH or mixed"
            )));
        };
        Ok(Entrant {
            label: text.to_string(),
            fixed,
            dealt: Vec::new(),
        })
    }

    /// One style for every hero, in every game.
    pub fn of(label: &str, style: Style) -> Entrant {
        Entrant {
            label: label.to_string(),
            fixed: Some(style),
            dealt: Vec::new(),
        }
    }

    /// A style per hero, by index into `Game::heroes` (red first, then blue): one table, both
    /// colours. A hero past the end plays the default.
    pub fn dealt(label: &str, styles: Vec<Style>) -> Entrant {
        Entrant {
            label: label.to_string(),
            fixed: Some(Style::default()),
            dealt: styles,
        }
    }

    /// The style of hero `hero` (an index into `Game::heroes`) in the game of `seed`.
    pub fn style_of(&self, seed: u64, hero: usize) -> Style {
        if let Some(&style) = self.dealt.get(hero) {
            return style;
        }
        self.fixed.unwrap_or_else(|| Style::for_hero(seed, hero))
    }

    /// The fixed style, if it is one.
    pub fn fixed(&self) -> Option<&Style> {
        self.fixed.as_ref()
    }
}

/// What every game of a league has in common.
#[derive(Clone)]
pub struct Setup {
    pub bot: Bot,
    /// Heroes per team.
    pub size: usize,
    pub pool: Vec<String>,
    pub heroes: Vec<HeroDef>,
    pub map: String,
    pub game_type: GameType,
    /// Simulations per decision, for the search bots.
    pub iterations: u32,
    pub max_rounds: u16,
    pub max_steps: u32,
    /// The network and its schemas, for `Bot::Hybrid`.
    pub net: Option<(Arc<Net>, Schemas)>,
}

/// One game's result.
#[derive(Clone, Debug)]
pub struct GameResult {
    pub winner: Option<Team>,
    pub rounds: u16,
    /// What each team did (`Team::index`).
    pub sides: [Behaviour; 2],
}

/// The two search bots of a game, one per team.
pub struct Duel<L: Leaf + Send> {
    bots: [SearchBot<L>; 2],
}

impl<L: Leaf + Send> Duel<L> {
    fn failure(&mut self) -> Option<String> {
        self.bots
            .iter_mut()
            .find_map(|b| b.take_failure())
            .map(|e| e.to_string())
    }
}

impl<L: Leaf + Send> Agent for Duel<L> {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        self.bots[game.heroes[hero as usize].team.index()].plan(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        self.bots[game.heroes[ask.owner as usize].team.index()].answer(game, st, ask)
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// What plays one game, built from a `Setup`: the agent of both teams.
pub enum Player {
    Thumb(Box<Thumb>),
    Classic(Box<Duel<Material>>),
    Hybrid(Box<Duel<HybridLeaf<NetValue>>>),
}

impl Player {
    /// The players of the game of `seed`: `red` and `blue` are the entrants on each colour.
    pub fn new(
        setup: &Setup,
        game: &Game,
        seed: u64,
        red: &Entrant,
        blue: &Entrant,
    ) -> Result<Player, GenerateError> {
        let by_team = |team: Team| if team == Team::Red { red } else { blue };
        let memos = Memos::new(game);
        Ok(match setup.bot {
            Bot::Thumb => {
                let mut thumb = Thumb::sharing(game, seed, Config::production(), memos);
                for (h, g) in game.heroes.iter().enumerate() {
                    thumb.set_style(h as u8, by_team(g.team).style_of(seed, h));
                }
                Player::Thumb(Box::new(thumb))
            }
            Bot::Classic => {
                let seeds = [(seed * 10 + 1).to_be_bytes(), (seed * 10 + 3).to_be_bytes()];
                let bots = [Team::Red, Team::Blue].map(|team| {
                    let styles = team_styles(by_team(team), seed, game.heroes.len());
                    classic_bot(setup, game, &memos, &seeds[team.index()], &styles)
                });
                Player::Classic(Box::new(Duel { bots }))
            }
            Bot::Hybrid => {
                let team = |side: Team| {
                    let styles = team_styles(by_team(side), seed, game.heroes.len());
                    hybrid_team(setup, game, &memos, seed, side, &styles)
                };
                Player::Hybrid(Box::new(Duel {
                    bots: [team(Team::Red)?, team(Team::Blue)?],
                }))
            }
        })
    }

    /// The first error a search bot kept, once.
    pub fn failure(&mut self) -> Option<String> {
        match self {
            Player::Thumb(_) => None,
            Player::Classic(duel) => duel.failure(),
            Player::Hybrid(duel) => duel.failure(),
        }
    }
}

impl Agent for Player {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        match self {
            Player::Thumb(thumb) => thumb.plan(game, st, hero),
            Player::Classic(duel) => duel.plan(game, st, hero),
            Player::Hybrid(duel) => duel.plan(game, st, hero),
        }
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        match self {
            Player::Thumb(thumb) => thumb.answer(game, st, ask),
            Player::Classic(duel) => duel.answer(game, st, ask),
            Player::Hybrid(duel) => duel.answer(game, st, ask),
        }
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// The styles a team's search gives every hero: its own entrant's, hero by hero.
fn team_styles(entrant: &Entrant, seed: u64, heroes: usize) -> Vec<Style> {
    (0..heroes).map(|h| entrant.style_of(seed, h)).collect()
}

/// The classic search of a team: the material score, `SearchConfig::classic` with the simulations,
/// the rule of thumb of `Config::production` playing the style.
fn classic_bot(
    setup: &Setup,
    game: &Game,
    memos: &Memos,
    seed: &[u8; 8],
    styles: &[Style],
) -> SearchBot<Material> {
    let base = Config {
        try_upgrades: false,
        ..Config::production()
    };
    let thumb =
        |config| Thumb::for_team_sharing(game, seed, config, memos.clone()).with_styles(styles);
    let cfg = SearchBotConfig {
        search: SearchConfig::classic(setup.iterations, 2),
        seed: seed.to_vec(),
        workers: 1,
        timeout: None,
    };
    SearchBot::single(
        cfg,
        thumb(base),
        None,
        thumb(Config::production()),
        Material,
    )
}

/// The production search with the network of a team.
fn hybrid_team(
    setup: &Setup,
    game: &Game,
    memos: &Memos,
    seed: u64,
    side: Team,
    styles: &[Style],
) -> Result<SearchBot<HybridLeaf<NetValue>>, GenerateError> {
    let (net, schemas) = setup
        .net
        .as_ref()
        .ok_or_else(|| GenerateError::Option("--bot hybrid needs --model".into()))?;
    let (search, env) = match side {
        Team::Red => (seed * 10 + 1, seed * 10 + 2),
        Team::Blue => (seed * 10 + 3, seed * 10 + 4),
    };
    hybrid_bot_styled(
        game,
        SearchConfig::production(setup.iterations),
        &search.to_be_bytes(),
        &env.to_be_bytes(),
        memos,
        styles,
        |thumb| {
            let value = NetValue::new(Arc::clone(net), Translator::new(schemas)?)?;
            Ok(HybridLeaf::new(thumb, value))
        },
    )
}

/// Plays one game: `red` and `blue` are the entrants on each colour. The heroes come from the
/// seed, as in the gate.
pub fn play_game(
    setup: &Setup,
    seed: u64,
    red: &Entrant,
    blue: &Entrant,
) -> Result<GameResult, GenerateError> {
    let picked = PyRandom::from_int(u128::from(seed))
        .sample(&setup.pool, 2 * setup.size)
        .map_err(|e| GenerateError::Option(format!("drawing the heroes: {e:?}")))?;
    let red_names: Vec<&str> = picked[..setup.size].iter().map(String::as_str).collect();
    let blue_names: Vec<&str> = picked[setup.size..].iter().map(String::as_str).collect();
    play_table(setup, seed, &red_names, &blue_names, red, blue)
}

/// Plays the game of `seed` between the named heroes.
pub fn play_table(
    setup: &Setup,
    seed: u64,
    red_names: &[&str],
    blue_names: &[&str],
    red: &Entrant,
    blue: &Entrant,
) -> Result<GameResult, GenerateError> {
    let (game, mut st) = crate::create(
        &setup.heroes,
        &setup.map,
        red_names,
        blue_names,
        setup.game_type,
        seed,
    )?;
    let mut player = Player::new(setup, &game, seed, red, blue)?;
    let limits = Limits {
        max_steps: setup.max_steps,
        max_rounds: Some(setup.max_rounds),
    };
    let mut tracker = Tracker::new(&game, &st);
    let played = play(&game, &mut st, &mut player, limits, &mut tracker);
    if let Some(e) = player.failure() {
        return Err(GenerateError::Search(e));
    }
    let played = played?;
    tracker.finish_played(&game, &st, &played);
    Ok(GameResult {
        winner: winner_team(&game, played.winner),
        rounds: played.rounds,
        sides: tracker.sides,
    })
}

/// The 95% Wilson interval for `won` out of `total` (as `_wilson` in the Python script).
pub fn wilson(won: usize, total: usize) -> (f64, f64) {
    if total == 0 {
        return (0.0, 1.0);
    }
    let (n, p, z) = (total as f64, won as f64 / total as f64, 1.96_f64);
    let center = p + z * z / (2.0 * n);
    let margin = z * (p * (1.0 - p) / n + z * z / (4.0 * n * n)).sqrt();
    (
        (center - margin) / (1.0 + z * z / n),
        (center + margin) / (1.0 + z * z / n),
    )
}

/// The games of one entrant against another, from the first one's side.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Duelled {
    pub won: u32,
    pub lost: u32,
    pub unfinished: u32,
}

/// Everything the league has seen so far: counters only.
#[derive(Clone, Debug)]
pub struct Tallies {
    pub labels: Vec<String>,
    /// `duels[i * n + j]`: entrant `i` against entrant `j`.
    duels: Vec<Duelled>,
    /// What each entrant did, over every game it played.
    pub behaviour: Vec<Behaviour>,
    pub failed: u32,
}

impl Tallies {
    pub fn new(entrants: &[Entrant]) -> Tallies {
        let n = entrants.len();
        Tallies {
            labels: entrants.iter().map(|e| e.label.clone()).collect(),
            duels: vec![Duelled::default(); n * n],
            behaviour: vec![Behaviour::default(); n],
            failed: 0,
        }
    }

    fn n(&self) -> usize {
        self.labels.len()
    }

    pub fn duel(&self, i: usize, j: usize) -> Duelled {
        self.duels[i * self.n() + j]
    }

    /// Adds a game in which entrant `red` played red and entrant `blue` played blue.
    pub fn add(&mut self, red: usize, blue: usize, game: &GameResult) {
        let n = self.n();
        let (r, b) = match game.winner {
            Some(Team::Red) => ((1, 0, 0), (0, 1, 0)),
            Some(Team::Blue) => ((0, 1, 0), (1, 0, 0)),
            None => ((0, 0, 1), (0, 0, 1)),
        };
        let mut bump = |a: usize, b: usize, (won, lost, unfinished): (u32, u32, u32)| {
            let d = &mut self.duels[a * n + b];
            d.won += won;
            d.lost += lost;
            d.unfinished += unfinished;
        };
        bump(red, blue, r);
        bump(blue, red, b);
        self.behaviour[red].merge(&game.sides[Team::Red.index()]);
        self.behaviour[blue].merge(&game.sides[Team::Blue.index()]);
    }

    /// The matrix of win rates (row against column, 95% Wilson interval, games decided) and the
    /// pooled rate of each entrant against all the others.
    pub fn matrix(&self) -> String {
        let n = self.n();
        let width = self
            .labels
            .iter()
            .map(String::len)
            .max()
            .unwrap_or(0)
            .max(8);
        let mut out = String::new();
        let _ = write!(out, "{:width$}", "row beats col");
        for label in &self.labels {
            let _ = write!(out, "  {label:>14}");
        }
        let _ = writeln!(out, "  {:>14}", "all others");
        for i in 0..n {
            let _ = write!(out, "{:width$}", self.labels[i]);
            let (mut won, mut decided) = (0, 0);
            for j in 0..n {
                if i == j {
                    let _ = write!(out, "  {:>14}", "-");
                    continue;
                }
                let d = self.duel(i, j);
                let total = (d.won + d.lost) as usize;
                won += d.won as usize;
                decided += total;
                let _ = write!(out, "  {:>14}", rate(d.won as usize, total));
            }
            let _ = writeln!(out, "  {:>14}", rate(won, decided));
        }
        let games: u32 = self
            .duels
            .iter()
            .map(|d| d.won + d.lost + d.unfinished)
            .sum::<u32>()
            / 2;
        let unfinished: u32 = self.duels.iter().map(|d| d.unfinished).sum::<u32>() / 2;
        let _ = writeln!(
            out,
            "{games} games ({unfinished} without a winner, {} failed); each cell is the row's win rate, 95% interval, decided games",
            self.failed
        );
        out
    }

    /// How each entrant plays: the behaviour table.
    pub fn behaviour_table(&self) -> String {
        let rows: Vec<(String, Behaviour)> = self
            .labels
            .iter()
            .cloned()
            .zip(self.behaviour.iter().copied())
            .collect();
        behaviour_table(&rows)
    }
}

/// The behaviour table: one row per label. A column a row has no data for prints `-`.
pub fn behaviour_table(rows: &[(String, Behaviour)]) -> String {
    let width = rows.iter().map(|(l, _)| l.len()).max().unwrap_or(0).max(8);
    let mut out = String::new();
    let _ = write!(
        out,
        "{:width$}  {:>6}  {:>7}  {:>6} {:>6} {:>6}  {:>6}  {:>6}",
        "player", "games", "minions", "L3", "L5", "L7", "pushes", "rounds"
    );
    for ending in Ending::ALL {
        let _ = write!(out, "  {:>9}", ending.name());
    }
    let _ = writeln!(out);
    let num = |v: Option<f64>, digits: usize, unit: &str| {
        v.map_or_else(|| "-".to_string(), |v| format!("{v:.digits$}{unit}"))
    };
    for (label, b) in rows {
        let _ = write!(
            out,
            "{label:width$}  {:>6}  {:>7}  {:>6} {:>6} {:>6}  {:>6}  {:>6}",
            b.games,
            num(b.minion_share().map(|s| 100.0 * s), 1, "%"),
            num(b.mean_level(0), 2, ""),
            num(b.mean_level(1), 2, ""),
            num(b.mean_level(2), 2, ""),
            num(b.pushes_per_game(), 2, ""),
            num(b.rounds_per_game(), 1, ""),
        );
        for slot in 0..Ending::ALL.len() {
            if b.games == 0 {
                let _ = write!(out, "  {:>9}", "-");
            } else {
                let _ = write!(
                    out,
                    "  {:>8.1}%",
                    100.0 * f64::from(b.endings[slot]) / f64::from(b.games)
                );
            }
        }
        let _ = writeln!(out);
    }
    let _ = writeln!(
        out,
        "minions: share of the enemy units picked that were minions; L3, L5, L7: mean hero level at the start of rounds {}, {} and {}; pushes: wave pushes made per game; the endings are the share of the games the player played",
        LEVEL_ROUNDS[0], LEVEL_ROUNDS[1], LEVEL_ROUNDS[2]
    );
    out
}

/// `52.1% ±4.9 n=384`-style cell: the rate and the half width of the Wilson interval, as points.
pub fn rate(won: usize, total: usize) -> String {
    if total == 0 {
        return "-".to_string();
    }
    let (low, high) = wilson(won, total);
    format!(
        "{:.1}±{:.1} ({total})",
        100.0 * won as f64 / total as f64,
        50.0 * (high - low)
    )
}
