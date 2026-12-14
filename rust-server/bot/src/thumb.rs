//! The rule of thumb (`HeuristicAgent`): the bot that chooses by fixed scores, without search.
//!
//! Reference: `automata/agents/heuristic_agent.py`. Here is the whole planning
//! (`choose_planning`, `score_card`, `card_actions` and what they call); the answers to requests
//! (`choose_input`, `score_option`) are in `answer.rs` and the rehearsals (options, defense, upgrade) in
//! `rehearse.rs`.
//!
//! The draw is Python's, in the same order: one generator per hero, seeded as production
//! (`game_seed * 16 + index`). Each card in the hand spends one `random()` (2 32-bit
//! words) even when its score decides nothing; the scores do not draw.
//!
//! Where Python recognizes a card's text by class name or by text (`isinstance`, the
//! prompt "Select tokens to clear."), here the engine hands over a type (`Step`, `Key`): the reading of
//! the cards' text is in `text.rs`. Python's three per-effect caches (`_TARGET_RULE_EFFECTS`,
//! `_COPY_EFFECTS`, `_PLAIN_TEXT_EFFECTS`, which grow without a cap) are fixed-size tables, one
//! entry per card, filled at the first question. In Python they are process globals,
//! from which all the agents drink (and `_PLAIN_TEXT_EFFECTS` is not pure: it keeps what the card's first
//! step was the first time, and Crimson Trail's changes with the empty
//! spawn points); here `Memos` is a table shared by the rules of thumb of one game.

use crate::agent::Plan;
use crate::block;
use crate::dodge::{self, DodgeContext};
use crate::flanks::Flanks;
use crate::style::Style;
use goa2::data::{Action, CardDef, Color, Stat};
use goa2::domain::board::{Hex, SpawnKind, Team, TileId};
use goa2::domain::state::{CardId, EntityId, EntityKind, Game, State, TokenType};
use goa2::effects::compute_card_stats;
use goa2::engine::combat::is_immune_to_actor;
use goa2::engine::{rules, topology};
use goa2::py::PyRandom;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// Is the card one of the opening cards that the live game's heroes want in round 1?
pub(crate) fn is_live_opening_card(id: &str) -> bool {
    LIVE_OPENING_CARD_IDS.contains(&id)
}

/// `_CONTACT_DISTANCE`: with no enemy hero at this distance there is no fight to prepare.
const CONTACT_DISTANCE: i32 = 6;
/// `_LIVE_OPENING_CARD_IDS`: what Gydion, Snorri, Ignatia and Silverarrow want in round 1.
const LIVE_OPENING_CARD_IDS: [&str; 4] = [
    "prepare_spells",
    "inscribe_the_runes",
    "equilibrium",
    "trailblazer",
];

/// Where a piece card's piece comes from and where it may be placed (`_PIECE_CARDS`).
#[derive(Copy, Clone, PartialEq, Eq)]
enum Reach {
    /// Any tile within the card's radius.
    Radius,
    /// Next to the hero.
    Adjacent,
    /// Next to the hero, or on a spawn point within the radius.
    AdjacentOrSpawn,
}

/// The piece the card brings: a token of a type, or Trinkets' Turret.
#[derive(Copy, Clone)]
enum Piece {
    Token(TokenType),
    Turret,
}

/// `_PIECE_CARDS`: the cards that bring a hero's pieces.
fn piece_card(id: &str) -> Option<(Piece, Reach)> {
    Some(match id {
        "dragon_bond" => (Piece::Token(TokenType::Pyro), Reach::Radius), // Widget
        "awaken" => (Piece::Token(TokenType::Zombie), Reach::AdjacentOrSpawn), // Mortimer
        "mystic_saplings" => (Piece::Token(TokenType::Tree), Reach::Radius), // Wuk
        "salvage_parts" => (Piece::Turret, Reach::Adjacent),             // Trinkets
        _ => return None,
    })
}

/// How the bot is configured (the `HeuristicAgent`'s `kwargs`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// `live_hints`: the hints of the bot that humans face. Training and the search do not use them.
    pub live_hints: bool,
    /// `exact_cards`: asks the engine's action menu, on a copy, what each card offers.
    pub exact_cards: bool,
    /// `card_rules`: reads the cards' text (targeting rules, Reload!, the skill's first choice).
    pub card_rules: bool,
    /// `try_options` (part 2): rehearses the "choose one" modes and which spell to cast.
    pub try_options: bool,
    /// `try_upgrades` (part 2): chooses each upgrade by playing the next round on a copy.
    pub try_upgrades: bool,
}

impl Config {
    /// The live server's agent (`server/bot_factory.py`): `HeuristicAgent(seed, live_hints=True,
    /// exact_cards=True, try_upgrades=True)`. It asks the engine's action menu what each card
    /// offers, instead of trusting only the quick computations.
    pub fn live() -> Config {
        Config {
            exact_cards: true,
            ..Config::production()
        }
    }

    /// The agent the production generator creates: `HeuristicAgent(seed, live_hints=True,
    /// try_upgrades=True)`; the rest at Python's default.
    pub fn production() -> Config {
        Config {
            live_hints: true,
            exact_cards: false,
            card_rules: true,
            try_options: true,
            try_upgrades: true,
        }
    }
}

/// What an effect's text has already shown, per card (Python's per-effect caches). Each cell
/// keeps "not asked yet", "false" or "true".
///
/// Python keeps these caches in process-global dictionaries: the game's agent, the leaf's, the
/// decision's and the rehearsals' read and write the same ones. That is why `Clone` **shares**
/// the table: the rules of thumb of one game (the two teams, the three of each and the rehearsals)
/// use the same one, and one's answer holds for the others. Atomic cells because the leaf's
/// rule of thumb travels with the search between threads; the access is `Relaxed` (each cell is
/// independent and only grows from "not asked" to an answer).
#[derive(Clone, Debug)]
pub struct Memos(Arc<MemoTables>);

#[derive(Debug)]
struct MemoTables {
    /// `_TARGET_RULE_EFFECTS`: the card has attack targeting rules.
    target_rules: Box<[AtomicU8]>,
    /// `_COPY_EFFECTS`: the card executes another's primary action.
    copies: Box<[AtomicU8]>,
    /// `_PLAIN_TEXT_EFFECTS`: the text opens with a simple attack or an action with no choice.
    plain: Box<[AtomicU8]>,
}

fn cells(n: usize) -> Box<[AtomicU8]> {
    (0..n).map(|_| AtomicU8::new(0)).collect()
}

fn load(cell: &AtomicU8) -> Option<bool> {
    match cell.load(Ordering::Relaxed) {
        0 => None,
        v => Some(v == 2),
    }
}

fn store(cell: &AtomicU8, value: bool) {
    cell.store(1 + u8::from(value), Ordering::Relaxed);
}

impl Memos {
    /// An empty table, one cell per card in the game.
    pub fn new(game: &Game) -> Memos {
        let n = game.cards.len();
        Memos(Arc::new(MemoTables {
            target_rules: cells(n),
            copies: cells(n),
            plain: cells(n),
        }))
    }

    pub(crate) fn target_rules(&self, card: CardId) -> Option<bool> {
        load(&self.0.target_rules[card as usize])
    }

    pub(crate) fn set_target_rules(&self, card: CardId, value: bool) {
        store(&self.0.target_rules[card as usize], value);
    }

    pub(crate) fn copies(&self, card: CardId) -> Option<bool> {
        load(&self.0.copies[card as usize])
    }

    pub(crate) fn set_copies(&self, card: CardId, value: bool) {
        store(&self.0.copies[card as usize], value);
    }

    pub(crate) fn plain(&self, card: CardId) -> Option<bool> {
        load(&self.0.plain[card as usize])
    }

    pub(crate) fn set_plain(&self, card: CardId, value: bool) {
        store(&self.0.plain[card as usize], value);
    }
}

/// `_battle_zone_distances`: the distance, in zones, between each pair of the map's zones (steps through
/// the neighbors). Python keeps a dictionary per (map, battle zones) that grows without a cap;
/// here it is a table per map, of fixed size (zones squared), made once. The battle
/// zones change at each wave and the distance "to the fight" is the smallest value of their row.
#[derive(Clone, Debug)]
pub(crate) struct ZoneTable {
    zones: usize,
    /// `dist[a * zones + b]`; `UNREACHED` when there is no path.
    dist: Box<[u8]>,
}

const UNREACHED: u8 = u8::MAX;

impl ZoneTable {
    fn new(game: &Game) -> ZoneTable {
        let n = game.board.zones.len();
        let mut dist = vec![UNREACHED; n * n].into_boxed_slice();
        let mut frontier: Vec<usize> = Vec::with_capacity(n);
        for from in 0..n {
            dist[from * n + from] = 0;
            frontier.clear();
            frontier.push(from);
            let mut head = 0;
            while let Some(&at) = frontier.get(head) {
                head += 1;
                let next = dist[from * n + at].saturating_add(1);
                for &nb in &game.board.zones[at].neighbors {
                    let nb = nb as usize;
                    if nb < n && dist[from * n + nb] == UNREACHED {
                        dist[from * n + nb] = next;
                        frontier.push(nb);
                    }
                }
            }
        }
        ZoneTable { zones: n, dist }
    }

    /// Zones of distance from zone `zone` to the nearest battle zone; the map's `zones` if
    /// none reaches (`distances.get(zone_id, len(zones))`).
    pub(crate) fn fight_distance(&self, st: &State, zone: u8) -> usize {
        st.battle_zones
            .iter()
            .filter_map(|&b| {
                let d = self.dist[b as usize * self.zones + zone as usize];
                (d != UNREACHED).then_some(d as usize)
            })
            .min()
            .unwrap_or(self.zones)
    }
}

/// What a rule of thumb that imagines its enemies keeps (`Thumb::imagining`).
struct Imagined {
    /// The styles an enemy hero can be given in a simulation. Never empty.
    pool: Arc<[Style]>,
    /// The styles the heroes play outside a simulation: what `restore_styles` puts back.
    own: Vec<Style>,
}

/// The rule of thumb: one generator per hero and the configuration.
pub struct Thumb {
    pub(crate) rngs: Vec<PyRandom>,
    /// Which generator of `rngs` each hero uses: their own (the `--heuristic` rule of thumb, one
    /// agent per hero) or the team's single one (the search's rule of thumb: one `HeuristicAgent` per
    /// team, which answers for all the heroes of the simulation and spends the same generator).
    pub(crate) slots: Vec<u8>,
    pub config: Config,
    /// The style of each hero (same index as `Game::heroes`): the weights the scores use.
    /// `Style::default()` is the rule of thumb as it always was.
    pub(crate) styles: Vec<Style>,
    /// Off (`None`) unless `Thumb::imagining` turned it on: a search then gives every enemy hero
    /// a style drawn from a pool in each simulation instead of the team's own.
    imagined: Option<Imagined>,
    pub(crate) memos: Memos,
    /// `_battle_zone_distances` as a fixed table.
    pub(crate) zones: ZoneTable,
    /// The battle zone's bands and the jungle's pockets (`Style::spread`, `Style::pocket`).
    pub(crate) flanks: Flanks,
    /// The generator of a rehearsal agent (`HeuristicAgent(seed=0)`) as it comes out of `__init__`: each
    /// rehearsal starts from a copy of it.
    pub(crate) pristine: PyRandom,
    /// How many rehearsals are open: with 0, it is the outside decision. Only it is recorded (trace,
    /// coverage), like the check's `G.profundidade == 1`.
    pub(crate) depth: u8,
    /// The scores of the last rehearsed upgrade: (hero, each card offered and the lives ahead).
    pub(crate) upgrade_scores: Option<(u8, Vec<(CardId, f64)>)>,
    /// With the check on (`Thumb::trace_text`), each `text_open` answer in the order in
    /// which Python returned it (those from inside another before the outside one): the recorded `internos`.
    pub(crate) text_trace: Option<Vec<(CardId, Option<bool>)>>,
    /// Likewise for `_rehearse_defense`: the defense card rehearsed and whether it blocked (`None`: it was not
    /// possible to rehearse).
    pub(crate) defense_trace: Option<Vec<(CardId, Option<bool>)>>,
    /// Coverage counters (only for the check): how many times each hero-specific path
    /// was walked.
    pub(crate) coverage: Option<Coverage>,
}

/// How many times each hero-specific path was walked, by path name (the coverage
/// that the guided test checks: see `docs/pesquisa/bot-no-rust.md`, section 3.7). It only exists with the
/// check on: off, nothing is counted or allocated.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Coverage(pub std::collections::BTreeMap<String, u32>);

impl Coverage {
    pub fn hit(&mut self, path: impl Into<String>) {
        self.add(path, 1);
    }

    pub fn add(&mut self, path: impl Into<String>, n: u32) {
        if n > 0 {
            *self.0.entry(path.into()).or_default() += n;
        }
    }

    pub fn merge(&mut self, other: &Coverage) {
        for (path, n) in &other.0 {
            *self.0.entry(path.clone()).or_default() += n;
        }
    }
}

impl Thumb {
    /// One generator per hero of the table, with production's seeds.
    pub fn new(game: &Game, world_seed: u64, config: Config) -> Thumb {
        Thumb::sharing(game, world_seed, config, Memos::new(game))
    }

    /// `new`, drinking from the given text notebooks (`memos`) instead of empty ones: the rule of thumb
    /// of another agent of the same game.
    pub fn sharing(game: &Game, world_seed: u64, config: Config, memos: Memos) -> Thumb {
        Thumb {
            rngs: (0..game.heroes.len())
                .map(|i| PyRandom::from_int(u128::from(world_seed) * 16 + i as u128))
                .collect(),
            slots: (0..game.heroes.len() as u8).collect(),
            config,
            styles: vec![Style::default(); game.heroes.len()],
            imagined: None,
            memos,
            zones: ZoneTable::new(game),
            flanks: Flanks::new(game),
            pristine: PyRandom::from_int(0),
            depth: 0,
            upgrade_scores: None,
            text_trace: None,
            defense_trace: None,
            coverage: None,
        }
    }

    /// The rule of thumb of a whole team: **one** generator, seeded with the team's 256-bit seed
    /// (`magnitude`, the absolute value in bytes, most significant first), which answers
    /// for all the heroes at the table. It is the `HeuristicAgent(environment_seed, ...)` that the hybrid
    /// generation creates per team and hands to the search as environment, continuation and prior.
    pub fn for_team(game: &Game, magnitude: &[u8], config: Config) -> Thumb {
        Thumb::for_team_sharing(game, magnitude, config, Memos::new(game))
    }

    /// `for_team`, drinking from the given text notebooks (see `Thumb::sharing`).
    pub fn for_team_sharing(game: &Game, magnitude: &[u8], config: Config, memos: Memos) -> Thumb {
        let mut thumb = Thumb::sharing(game, 0, config, memos);
        thumb.rngs = vec![PyRandom::from_magnitude_be(magnitude)];
        thumb.slots = vec![0; game.heroes.len()];
        thumb
    }

    /// Restarts a team rule of thumb's generator (`for_team`) from the given seed: what the new
    /// `HeuristicAgent(seed=...)` of each worker of the parallel search does at each decision
    /// (`root_parallel._search_root`). Only the generator goes back to the start; the text notebooks (`memos`)
    /// belong to the process in Python and stay.
    pub fn reseed_team(&mut self, magnitude: &[u8]) {
        self.rngs.truncate(1);
        self.rngs[0] = PyRandom::from_magnitude_be(magnitude);
        self.slots.iter_mut().for_each(|s| *s = 0);
    }

    /// Every hero plays `style`.
    pub fn with_style(mut self, style: Style) -> Thumb {
        self.styles.iter_mut().for_each(|s| *s = style);
        self
    }

    /// Hero `i` plays `styles[i]`; heroes past the end of the slice keep the style they had.
    pub fn with_styles(mut self, styles: &[Style]) -> Thumb {
        for (slot, style) in self.styles.iter_mut().zip(styles) {
            *slot = *style;
        }
        self
    }

    /// Turns on the imagining of the enemies: from now on `imagine_enemies` gives every hero of the
    /// other team a style drawn from `pool`, and `restore_styles` puts back the styles the heroes
    /// have at this call (so call it after `with_styles`). An empty pool turns nothing on.
    pub fn imagining(mut self, pool: Arc<[Style]>) -> Thumb {
        self.imagined = (!pool.is_empty()).then(|| Imagined {
            pool,
            own: self.styles.clone(),
        });
        self
    }

    /// Whether the enemies are imagined (`imagining`).
    pub fn imagines(&self) -> bool {
        self.imagined.is_some()
    }

    /// Gives each hero of the team opposing `team` a style drawn from the pool, one draw each in the
    /// order of `Game::heroes`, from `rng` (the search's own, so the draws are as deterministic as
    /// the search). The other team's heroes keep the style they have. Does nothing when the enemies
    /// are not imagined.
    #[inline]
    pub fn imagine_enemies(&mut self, game: &Game, team: Team, rng: &mut PyRandom) {
        let Some(imagined) = &self.imagined else {
            return;
        };
        for (style, hero) in self.styles.iter_mut().zip(&game.heroes) {
            if hero.team != team {
                *style = rng.choice(&imagined.pool);
            }
        }
    }

    /// The styles the heroes play outside a simulation, back in place. Does nothing when the enemies
    /// are not imagined.
    pub fn restore_styles(&mut self) {
        if let Some(imagined) = &self.imagined {
            self.styles.clone_from(&imagined.own);
        }
    }

    /// Hero `i` plays `styles[i]` from now on (a leaf following the search's imagined enemies);
    /// heroes past the end of the slice keep the style they had.
    pub(crate) fn follow_styles(&mut self, styles: &[Style]) {
        for (slot, style) in self.styles.iter_mut().zip(styles) {
            *slot = *style;
        }
    }

    /// The styles every hero plays right now, if the enemies are imagined (the leaf follows them).
    pub fn imagined_styles(&self) -> Option<&[Style]> {
        self.imagined.is_some().then_some(self.styles.as_slice())
    }

    /// Hero `hero` (an index into `Game::heroes`) plays `style`.
    pub fn set_style(&mut self, hero: u8, style: Style) {
        self.styles[hero as usize] = style;
    }

    /// The style hero `hero` plays.
    pub fn style_of(&self, hero: u8) -> &Style {
        &self.styles[hero as usize]
    }

    /// This rule of thumb's text notebooks (shared: see `Memos`).
    pub fn memos(&self) -> Memos {
        self.memos.clone()
    }

    /// Turns on the recording of `text_open` answers and defense rehearsals (for the check
    /// with Python).
    pub fn trace_text(&mut self, on: bool) {
        self.text_trace = on.then(Vec::new);
        self.defense_trace = on.then(Vec::new);
    }

    /// The defense rehearsals recorded since the last time, in order.
    pub fn take_defense_trace(&mut self) -> Vec<(CardId, Option<bool>)> {
        self.defense_trace
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// The `text_open` answers recorded since the last time, in order.
    pub fn take_text_trace(&mut self) -> Vec<(CardId, Option<bool>)> {
        self.text_trace
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }

    /// Turns on the coverage count.
    pub fn track_coverage(&mut self, on: bool) {
        self.coverage = on.then(Coverage::default);
    }

    pub fn coverage(&self) -> Option<&Coverage> {
        self.coverage.as_ref()
    }

    pub(crate) fn covered(&mut self, hit: impl FnOnce(&mut Coverage)) {
        if self.depth == 0
            && let Some(c) = self.coverage.as_mut()
        {
            hit(c);
        }
    }

    /// Runs `f` with the hero's generator apart from the rest of the agent (a hero's `HeuristicAgent`:
    /// the draw and its computations are separate things, and the computations need the whole agent).
    pub(crate) fn with_rng<R>(
        &mut self,
        hero: u8,
        f: impl FnOnce(&mut Thumb, &mut PyRandom) -> R,
    ) -> R {
        // Takes out the whole list (three words), not the generator: nothing inside `f` draws from it.
        let slot = self.slots[hero as usize] as usize;
        let mut rngs = std::mem::take(&mut self.rngs);
        let out = f(self, &mut rngs[slot]);
        self.rngs = rngs;
        out
    }

    /// 32-bit words that the hero's generator has already spent.
    pub fn words_drawn(&self, hero: u8) -> u64 {
        self.rngs[self.slots[hero as usize] as usize].words_drawn()
    }

    // --- planning ---------------------------------------------------------------------

    /// `choose_planning`: the card with the highest score; a tie decided by a draw. Empty hand, passes.
    pub fn choose_planning(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        self.plan_scored(game, st, hero, None)
    }

    /// `choose_planning`, keeping in `scores` each hand card's score, in the hand's order (the
    /// check compares the scores, not only the card chosen).
    pub fn plan_scored(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        mut scores: Option<&mut Vec<f64>>,
    ) -> Plan {
        let hand = &st.heroes[hero as usize].hand;
        if let Some(out) = scores.as_mut() {
            out.clear();
        }
        // What does not depend on the card: once for the whole hand.
        let sit = Situation::new(self, game, st, hero);
        let mut best: Option<(CardId, f64, f64)> = None;
        for &card in hand {
            let score = self.score_in(game, st, hero, card, &sit);
            if let Some(out) = scores.as_mut() {
                out.push(score);
            }
            // Each card spends its draw, even when the score has already decided (Python's order).
            let tie = self.rngs[self.slots[hero as usize] as usize].random();
            if best.is_none_or(|(_, s, t)| (score, tie) > (s, t)) {
                best = Some((card, score, tie));
            }
        }
        best.map_or(Plan::Pass, |(card, _, _)| Plan::Commit(card))
    }

    /// Each hand card's score in the hand's order, without drawing: what the search uses as prior
    /// (`HeuristicPrior.score`). `out` is cleared first.
    pub fn score_hand(&mut self, game: &Game, st: &State, hero: u8, out: &mut Vec<f64>) {
        out.clear();
        let sit = Situation::new(self, game, st, hero);
        for &card in &st.heroes[hero as usize].hand {
            out.push(self.score_in(game, st, hero, card, &sit));
        }
    }

    /// `score_card`: the score of committing `card`. Does not draw; the caller breaks ties.
    pub fn score_card(&mut self, game: &Game, st: &State, hero: u8, card: CardId) -> f64 {
        let sit = Situation::new(self, game, st, hero);
        self.score_in(game, st, hero, card, &sit)
    }

    /// `score_card` over what the hand's cards share (`Situation`, made once per hand).
    fn score_in(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
        sit: &Situation,
    ) -> f64 {
        let scored = self.actions_in(game, st, hero, card, sit);
        if scored.is_empty() {
            return 0.0;
        }
        let mut best = scored
            .iter()
            .map(|s| s.score)
            .fold(f64::NEG_INFINITY, f64::max);
        if !scored.iter().any(|s| s.primary && s.score == best) {
            // The card's text in general only resolves in a primary action: a tie-break, not a
            // penalty that hides a stronger secondary action.
            best = best.next_down();
        }
        if self.config.live_hints {
            best += self.live_card_hint(game, st, hero, card, &sit.positions, &scored);
        }
        let style = *self.style_of(hero);
        if style.keep_defense != 0.0 {
            best -= style.keep_defense * f64::from(rules::base_stat(game, st, card, Stat::Defense));
        }
        best - sit.keep_cost(&style, &game.cards[card as usize], card, &scored)
    }

    /// `card_actions`: `(score, is primary, action)` of each action the card can do here, as the
    /// score sees them.
    pub fn card_actions(&mut self, game: &Game, st: &State, hero: u8, card: CardId) -> Vec<Scored> {
        let sit = Situation::new(self, game, st, hero);
        self.actions_in(game, st, hero, card, &sit)
    }

    /// `card_actions` over what the hand's cards share (`Situation`, made once per hand).
    fn actions_in(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
        sit: &Situation,
    ) -> Vec<Scored> {
        let team = game.heroes[hero as usize].team;
        let style = *self.style_of(hero);
        let positions = &sit.positions;
        let me = st.hero_entity(hero);
        let stats = compute_card_stats(game, st, me, card);
        let def = &game.cards[card as usize];
        let mut actions: Vec<(Action, i32, bool)> = Vec::new();
        let primary = match def.primary_action {
            Some(Action::DefenseSkill) => Some(Action::Skill),
            other => other,
        };
        if let Some(primary) = primary.filter(|a| *a != Action::Defense) {
            actions.push((primary, stats.primary_value, true));
        }
        for &(action, base) in &def.secondary_actions {
            if action == Action::Defense {
                continue;
            }
            let mut value = i32::from(base);
            if matches!(action, Action::Attack | Action::Movement) {
                let stat = if action == Action::Attack {
                    Stat::Attack
                } else {
                    Stat::Movement
                };
                value = rules::computed_stat_card(game, st, me, stat, value, Some(card));
            }
            actions.push((action, value, false));
        }

        let fast_travels = style.keep_move != 0.0
            && self.will_fast_travel(game, st, hero, card, &actions, positions);
        let mut scored = Vec::new();
        let mut dodge_context = DodgeContext::new(game);
        let offered = self
            .config
            .exact_cards
            .then(|| self.engine_offered_actions(game, st, hero, card))
            .flatten();
        for (mut action, mut value, is_primary) in actions {
            if offered
                .as_ref()
                .is_some_and(|offered| !offered.contains(&action))
            {
                continue;
            }
            let (mut attack_card, mut attack_range) = (card, stats.range);
            // What the card's own text can do here (`None`: not read).
            let mut text_open: Option<bool> = None;
            let mut spells: Vec<CardId> = Vec::new();
            if is_primary
                && self.config.card_rules
                && matches!(action, Action::Attack | Action::Skill)
            {
                text_open = self.text_open(game, st, hero, card, Some(&mut spells));
                if text_open == Some(false) && offered.is_none() {
                    continue; // nothing to do: the menu would not offer it
                }
            }
            // The card with the spell read face up, when it drives the score.
            let mut view: Option<State> = None;
            if action == Action::Skill && is_primary && self.config.card_rules {
                // Reload!: the skill executes another card's primary action; a spell
                // school casts a spell. An attack with a target there counts as that attack (the
                // strongest, in the spells).
                let copied = self.copied_primary_card(game, st, hero, card);
                let (candidates, from_spells): (Vec<CardId>, bool) = match copied {
                    Some(c) => (vec![c], false),
                    None => (spells.clone(), true),
                };
                for other in candidates {
                    // The ready spell is face down in the book; Python reads it face up.
                    let candidate_view = from_spells.then(|| face_up(st, other));
                    let seen = candidate_view.as_ref().unwrap_or(st);
                    if rules::current_primary(game, seen, other) != Some(Action::Attack) {
                        continue;
                    }
                    let other_stats = compute_card_stats(game, seen, me, other);
                    let other_value = other_stats.primary_value;
                    let beats = other_value > if action == Action::Attack { value } else { -1 };
                    if beats
                        && (from_spells
                            || !self
                                .legal_attack_targets(
                                    game,
                                    seen,
                                    hero,
                                    other,
                                    other_stats.range,
                                    true,
                                )
                                .is_empty())
                    {
                        action = Action::Attack;
                        value = other_value;
                        attack_card = other;
                        attack_range = other_stats.range;
                        view = candidate_view;
                    }
                }
            }
            let seen: &State = view.as_ref().unwrap_or(st);
            let mut legal: Vec<(EntityId, EntityId)> = Vec::new();
            if action == Action::Attack {
                if !rules::can_perform_action(game, seen, me, action, Some(attack_card)) {
                    continue;
                }
                legal = self.legal_attack_targets(
                    game,
                    seen,
                    hero,
                    attack_card,
                    attack_range,
                    is_primary,
                );
                // The text may reach a target that the quick computation does not see (a charge or a
                // "you may move" before: Mad Dash, Combat Reflexes); with nobody within reach
                // it is not a real attack.
                if legal.is_empty()
                    && (text_open == Some(false) || (offered.is_none() && text_open != Some(true)))
                {
                    continue;
                }
            } else if offered.is_none()
                && !self.is_card_action_available(game, st, hero, card, action, stats.range)
            {
                continue;
            }
            let mut score = card_action_score(&style, action, value, sit.nearest);
            if action == Action::Movement && fast_travels {
                // The hero will fast travel with this card (the menu prefers it far from the fight),
                // so the move is not walked: its length earns nothing, and the hexes it has over the
                // hand's least-moving card are what spending it costs (that one is worth least later).
                let flat = Style {
                    move_gain: 0.0,
                    ..style
                };
                score = card_action_score(&flat, action, value, sit.nearest)
                    - style.keep_move * f64::from((value - sit.least_move).max(0)) * sit.spare();
            }
            if action == Action::Attack {
                score += attack_bonus(&style, st, &legal);
                let before = (
                    dodge_context.unknown,
                    dodge_context.computed,
                    dodge_context.risky,
                );
                score -= dodge::attack_penalty(
                    game,
                    seen,
                    hero,
                    attack_card,
                    attack_range,
                    &legal,
                    &mut dodge_context,
                );
                if style.block_plan != 0.0 {
                    // An attack that the defender probably blocks is worth less than the premium says.
                    score -= style.block_plan
                        * block::safest_chance(game, seen, value, &legal, &mut dodge_context);
                }
                self.covered(|c| {
                    c.add("dodge:unknown", dodge_context.unknown - before.0);
                    c.add("dodge:computed", dodge_context.computed - before.1);
                    c.add("dodge:risky", dodge_context.risky - before.2);
                    if legal.iter().any(|&(source, _)| source != me) {
                        c.hit("attack_from_piece");
                    }
                });
            }
            if action == Action::Movement {
                if style.minion_walk != 0.0 && minion_to_walk_to(game, st, team, positions) {
                    score += style.minion_walk;
                }
                score += sit.flee_gain(&style, card, value);
            }
            scored.push(Scored {
                score,
                primary: is_primary,
                action,
            });
        }
        scored
    }

    /// `_live_card_hint`: pushes of the bot that humans face. `actions`: what the card does now.
    fn live_card_hint(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
        positions: &[TileId],
        scored: &[Scored],
    ) -> f64 {
        let def = &game.cards[card as usize];
        let mut hint = 0.0;
        if st.round == 1 && LIVE_OPENING_CARD_IDS.contains(&def.id.as_str()) {
            self.covered(|c| c.hit(format!("opening_card:{}", def.id)));
            hint += self.style_of(hero).live_opening;
        }
        if let Some((piece, reach)) = piece_card(&def.id)
            && self.pieces_wanted(game, st, card, piece, reach, positions)
        {
            hint += self.style_of(hero).live_opening;
        }
        if !self.engaged(game, st, hero, positions) {
            if scored.iter().any(|s| s.action == Action::Movement) {
                hint += self.style_of(hero).live_advance;
            }
            if def.primary_action == Some(Action::Attack)
                && !scored.iter().any(|s| s.action == Action::Attack)
            {
                hint -= self.style_of(hero).live_keep_attack;
            }
        }
        hint
    }

    /// Will the hero fast travel if it commits `card` here? The menu's answer far from the fight
    /// (`fast_travel_beats_walking`, without the zones: the plan cannot ask them cheaply): the card
    /// offers the fast travel and the move, a safe zone exists, the hero is not engaged, and the move
    /// is not the card's own primary with a text of its own (that one walks).
    fn will_fast_travel(
        &self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
        actions: &[(Action, i32, bool)],
        positions: &[TileId],
    ) -> bool {
        let has = |wanted: Action| actions.iter().any(|a| a.0 == wanted);
        if !(has(Action::FastTravel) && has(Action::Movement)) {
            return false;
        }
        let def = &game.cards[card as usize];
        if rules::current_primary(game, st, card) == Some(Action::Movement)
            && !def.effect_id.is_empty()
        {
            return false;
        }
        rules::fast_travel_has_safe_zone(game, st, hero) && !self.engaged(game, st, hero, positions)
    }

    /// `_engaged`: close enough to the fight for a skill to be worth more than walking: an enemy
    /// hero at less than the contact distance. Never at the hero's own base while the fight
    /// is not next to it.
    pub(crate) fn engaged(&self, game: &Game, st: &State, hero: u8, positions: &[TileId]) -> bool {
        if idle_in_base(game, st, hero, positions) {
            return false;
        }
        self.enemy_hero_in_reach(game, st, hero, positions)
    }

    fn enemy_hero_in_reach(&self, game: &Game, st: &State, hero: u8, positions: &[TileId]) -> bool {
        let enemy = game.heroes[hero as usize].team.other();
        game.heroes
            .iter()
            .enumerate()
            .filter(|(_, g)| g.team == enemy)
            .flat_map(|(h, _)| hero_positions(game, st, h as u8))
            .any(|theirs| {
                positions.iter().any(|&own| {
                    topology::distance(game, st, hex(game, own), hex(game, theirs), &[])
                        <= CONTACT_DISTANCE
                })
            })
    }

    /// `_is_card_action_available`: the targetless actions to check (attack has its own path).
    fn is_card_action_available(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
        action: Action,
        range: i32,
    ) -> bool {
        let me = st.hero_entity(hero);
        if !rules::can_perform_action(game, st, me, action, Some(card)) {
            return false;
        }
        if action == Action::Attack {
            return !self
                .legal_attack_targets(game, st, hero, card, range, false)
                .is_empty();
        }
        if action != Action::FastTravel {
            return true;
        }
        rules::fast_travel_has_safe_zone(game, st, hero)
    }

    /// `_engine_offered_actions` (only with `exact_cards`): what the engine's action menu would offer
    /// if the hero played the card here, by its rehearsal of each attack and skill. `None` when
    /// it is not possible to ask (hero off the board): the quick computations hold.
    fn engine_offered_actions(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
    ) -> Option<Vec<Action>> {
        use goa2::engine::steps::Step;
        if !st.has_board_presence(game, hero) {
            return None;
        }
        self.covered(|c| c.hit("exact_cards"));
        let mut trial = st.clone();
        trial.heroes[hero as usize].current = Some(card);
        crate::text::as_played(&mut trial, card);
        trial.current_actor = Some(st.hero_entity(hero));
        let frame = Step::ResolveCard { hero }.into();
        let resolved = goa2::engine::probe::resolve_alone(game, &trial, &frame);
        Some(
            resolved
                .offered()
                .iter()
                .filter_map(|o| match o {
                    goa2::engine::Sel::Action(a) => Some(*a),
                    _ => None,
                })
                .collect(),
        )
    }

    // --- attack targets -------------------------------------------------------------------

    /// `_legal_attack_targets`: the legal pairs (attacking piece, target piece) by the public state.
    /// `text`: the card's primary attack, so also the targeting rules of its text
    /// (Snipe: exactly at maximum range, in a straight line).
    pub(crate) fn legal_attack_targets(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
        range: i32,
        text: bool,
    ) -> Vec<(EntityId, EntityId)> {
        let mut legal = self.range_attack_targets(game, st, hero, card, range);
        if !(text && !legal.is_empty() && self.config.card_rules) {
            return legal;
        }
        let Some(rules) = self.attack_target_rules(game, st, hero, card) else {
            return legal;
        };
        self.covered(|c| c.hit(format!("target_rules:{}", game.cards[card as usize].id)));
        // The rules measure from whoever acts, as in the game, and from the empty context.
        let mut probe = st.clone();
        probe.current_actor = Some(st.hero_entity(hero));
        probe.ctx = Default::default();
        legal.retain(|&(_, target)| {
            rules.iter().any(|rule| {
                goa2::engine::filters::Filter::all_pass(
                    rule,
                    game,
                    &probe,
                    goa2::engine::filters::Cand::Entity(target),
                )
            })
        });
        legal
    }

    /// `_range_attack_targets`: the pairs by range and immunity, without reading the card's text.
    pub(crate) fn range_attack_targets(
        &self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
        range: i32,
    ) -> Vec<(EntityId, EntityId)> {
        let team = game.heroes[hero as usize].team;
        let on_board_or =
            |ids: Vec<EntityId>, unit: EntityId| if ids.is_empty() { vec![unit] } else { ids };
        let sources = on_board_or(st.piece_ids(game, hero), st.hero_entity(hero));
        let mut targets: Vec<EntityId> = Vec::new();
        for (h, g) in game.heroes.iter().enumerate() {
            if g.team != team {
                targets.extend(on_board_or(
                    st.piece_ids(game, h as u8),
                    st.hero_entity(h as u8),
                ));
            }
        }
        targets.extend(st.minions[team.other().index()].iter().copied());
        let mut legal = Vec::new();
        for &source in &sources {
            if !rules::can_perform_action(game, st, source, Action::Attack, Some(card)) {
                continue;
            }
            for &target in &targets {
                if validate_target(game, st, source, target, range) {
                    legal.push((source, target));
                }
            }
        }
        legal
    }
}

/// `(score, is primary, action)`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Scored {
    pub score: f64,
    pub primary: bool,
    pub action: Action,
}

/// `_card_action_score`.
fn card_action_score(style: &Style, action: Action, value: i32, nearest_enemy: i32) -> f64 {
    match action {
        Action::Attack => style.attack_premium + f64::from(value),
        Action::Skill => style.skill_score,
        // Far from the fight, walking and a skill are worth the same: which is worth more depends on the hero
        // (Gydion's or Snorri's silver card in round 1), so the search decides. Next to
        // enemies the skill wins.
        Action::Movement => {
            let flat = if nearest_enemy > 2 {
                style.move_far
            } else {
                style.move_near
            };
            // A move is worth walking as far as the hex next to the nearest enemy, at most
            // `MOVE_GAIN_CAP` hexes: each hex it falls short of that costs `move_gain`. (Rewarding
            // the long moves instead made the bot walk past its skills: measured, 15 points lost.)
            let worth_walking = nearest_enemy.saturating_sub(1).clamp(0, MOVE_GAIN_CAP);
            flat - style.move_gain * f64::from((worth_walking - value).max(0))
        }
        other => style.action_priority(other),
    }
}

/// The most hexes of a move that `Style::move_gain` counts as worth walking.
const MOVE_GAIN_CAP: i32 = 4;
/// An enemy hero within this many hexes attacks this round: it walks up and hits, or shoots.
const THREAT_REACH: i32 = 3;
/// A round has this many turns, one card each.
const TURNS: u8 = 4;

/// What the cards of one hand share in a planning decision, computed once for the hand: where the
/// hero stands, how far the enemies are, and what the hand holds for the turns that follow.
struct Situation {
    /// The hero's tiles (`hero_positions`).
    positions: Vec<TileId>,
    /// The distance to the nearest enemy, hero or minion (`INF` with none).
    nearest: i32,
    /// The distance to the nearest enemy hero (`INF` with none).
    nearest_hero: i32,
    /// How many turns after this one the hero still commits a card: the round's turns left, and
    /// no more than the cards the hand has after this one.
    later: u8,
    /// The hand's two best defenders, best first: (card, defense value). Only filled when a knob
    /// reads it.
    guards: [(CardId, i32); 2],
    /// The least move among the hand's cards (the attack cards left out) that offer both a move and
    /// the fast travel: the card that is cheapest to spend on a fast travel (`Style::keep_move`).
    /// Only filled when the knob is on.
    least_move: i32,
}

impl Situation {
    fn new(thumb: &Thumb, game: &Game, st: &State, hero: u8) -> Situation {
        let style = thumb.style_of(hero);
        let positions = hero_positions(game, st, hero);
        let team = game.heroes[hero as usize].team;
        let enemies = enemy_positions(game, st, team);
        let nearest = positions
            .iter()
            .flat_map(|&p| enemies.iter().map(move |&e| (p, e)))
            .map(|(p, e)| topology::distance(game, st, hex(game, p), hex(game, e), &[]))
            .min()
            .unwrap_or(topology::INF);
        // Every enemy hero counts here, immune to the hero or not: they attack all the same.
        let mut nearest_hero = topology::INF;
        if style.keep_guard != 0.0 || style.flee != 0.0 {
            for (h, g) in game.heroes.iter().enumerate() {
                let Some(at) = st.pos[st.hero_entity(h as u8) as usize].filter(|_| g.team != team)
                else {
                    continue;
                };
                for &p in &positions {
                    let d = topology::distance(game, st, hex(game, p), hex(game, at), &[]);
                    nearest_hero = nearest_hero.min(d);
                }
            }
        }
        let hand = &st.heroes[hero as usize].hand;
        let later =
            (TURNS.saturating_sub(st.turn) as usize).min(hand.len().saturating_sub(1)) as u8;
        let mut guards = [(CardId::MAX, 0); 2];
        if style.keep_guard != 0.0 || style.flee != 0.0 {
            for &c in hand {
                let d = rules::base_stat(game, st, c, Stat::Defense);
                if d > guards[0].1 {
                    guards = [(c, d), guards[0]];
                } else if d > guards[1].1 {
                    guards[1] = (c, d);
                }
            }
        }
        let mut least_move = i32::MAX;
        if style.keep_move != 0.0 {
            for &c in hand {
                let def = &game.cards[c as usize];
                if def.primary_action == Some(Action::Attack) {
                    continue; // an attack card is kept for what it hits, not for its move
                }
                let offers = |wanted: Action| def.secondary_actions.iter().find(|a| a.0 == wanted);
                if let (Some(&(_, value)), Some(_)) =
                    (offers(Action::Movement), offers(Action::FastTravel))
                {
                    least_move = least_move.min(i32::from(value));
                }
            }
        }
        Situation {
            positions,
            nearest,
            nearest_hero,
            later,
            guards,
            least_move,
        }
    }

    /// How much of what a card is worth later is still there to keep: the later turns of the round
    /// over the three a round has after its first (1 on turn 1, 0 on the last turn).
    fn spare(&self) -> f64 {
        f64::from(self.later) / f64::from(TURNS - 1)
    }

    /// The best defense the hand keeps if `card` is committed.
    fn guard_without(&self, card: CardId) -> i32 {
        if self.guards[0].0 == card {
            self.guards[1].1
        } else {
            self.guards[0].1
        }
    }

    /// `Style::flee`: what a move of `value` hexes is worth for getting out of an enemy hero's
    /// reach, when what the hand keeps does not defend enough.
    fn flee_gain(&self, style: &Style, card: CardId, value: i32) -> f64 {
        if style.flee == 0.0
            || self.nearest_hero > THREAT_REACH
            || f64::from(self.guard_without(card)) >= style.flee_threat
        {
            return 0.0;
        }
        style.flee * f64::from(value.min(THREAT_REACH + 1 - self.nearest_hero).max(0))
    }

    /// What committing `card` now costs for what it would be worth in a later turn of the round:
    /// an attack card with no target (`Style::keep_attack`, more for the gold card:
    /// `keep_gold`), and the best defender when an enemy hero is close (`Style::keep_guard`). It
    /// shrinks turn by turn and is 0 on the round's last turn.
    fn keep_cost(&self, style: &Style, def: &CardDef, card: CardId, scored: &[Scored]) -> f64 {
        if self.later == 0 {
            return 0.0;
        }
        let spare = self.spare();
        let mut cost = 0.0;
        if def.primary_action == Some(Action::Attack)
            && !scored.iter().any(|s| s.action == Action::Attack)
        {
            cost += style.keep_attack;
            if def.color == Some(Color::Gold) {
                cost += style.keep_gold;
            }
        }
        if style.keep_guard != 0.0 && self.nearest_hero <= THREAT_REACH {
            cost += style.keep_guard * f64::from(self.guards[0].1 - self.guard_without(card));
        }
        cost * spare
    }
}

/// `Style::attack_hero_bonus` and `attack_minion_bonus`: what the attack can hit (the bigger bonus
/// of the kinds it can hit; nothing when no target is known).
fn attack_bonus(style: &Style, st: &State, legal: &[(EntityId, EntityId)]) -> f64 {
    if style.attack_hero_bonus == 0.0 && style.attack_minion_bonus == 0.0 {
        return 0.0;
    }
    let is_minion = |e: EntityId| matches!(st.entities[e as usize].kind, EntityKind::Minion { .. });
    let hero = legal.iter().any(|&(_, t)| !is_minion(t));
    let minion = legal.iter().any(|&(_, t)| is_minion(t));
    match (hero, minion) {
        (true, true) => style.attack_hero_bonus.max(style.attack_minion_bonus),
        (true, false) => style.attack_hero_bonus,
        (false, true) => style.attack_minion_bonus,
        (false, false) => 0.0,
    }
}

/// `Style::minion_walk`: some enemy minion that no enemy hero stands next to is not yet next to
/// the hero (or any of his pieces): a walk has a minion to go to.
fn minion_to_walk_to(game: &Game, st: &State, team: Team, positions: &[TileId]) -> bool {
    let enemy = team.other();
    let heroes: Vec<Hex> = game
        .heroes
        .iter()
        .enumerate()
        .filter(|(_, g)| g.team == enemy)
        .flat_map(|(h, _)| hero_positions(game, st, h as u8))
        .map(|t| hex(game, t))
        .collect();
    st.minions[enemy.index()]
        .iter()
        .filter_map(|&m| st.pos[m as usize])
        .map(|at| hex(game, at))
        .any(|at| {
            !heroes
                .iter()
                .any(|&h| topology::distance(game, st, h, at, &[]) <= 1)
                && positions
                    .iter()
                    .all(|&p| topology::distance(game, st, hex(game, p), at, &[]) >= 2)
        })
}

/// `validate_target(source, target, ATTACK, state, range)`: range and immunity, measured from whoever
/// acts (`State::current_actor`); the target and the origin have to be on the board.
pub fn validate_target(
    game: &Game,
    st: &State,
    source: EntityId,
    target: EntityId,
    range: i32,
) -> bool {
    if is_immune_to_actor(game, st, target, st.current_actor) {
        return false;
    }
    let (Some(from), Some(to)) = (st.pos[source as usize], st.pos[target as usize]) else {
        return false;
    };
    let distance = topology::distance(game, st, hex(game, from), hex(game, to), &[source, target]);
    distance <= range
}

/// The tile as a coordinate.
pub(crate) fn hex(game: &Game, tile: TileId) -> Hex {
    game.board.tile(tile).hex
}

/// `state.get_positions(hero)`: the hero's tiles, or each of their pieces' on the board.
pub fn hero_positions(game: &Game, st: &State, h: u8) -> Vec<TileId> {
    st.piece_ids(game, h)
        .into_iter()
        .filter_map(|p| st.pos[p as usize])
        .collect()
}

/// `_enemy_positions`: where the enemies worth approaching are. An immune unit (a heavy
/// with support, the Death Seeker) is not worth it, since the bots parked next to an immune heavy; the
/// support, an ordinary minion, keeps pulling, and when it falls the heavy is worth it again.
pub(crate) fn enemy_positions(game: &Game, st: &State, team: Team) -> Vec<TileId> {
    enemy_tiles(game, st, team).0
}

/// `enemy_positions`, and how many of the tiles (the first ones) are heroes: the rest are minions.
pub(crate) fn enemy_tiles(game: &Game, st: &State, team: Team) -> (Vec<TileId>, usize) {
    let enemy = team.other();
    let actor = game
        .heroes
        .iter()
        .position(|g| g.team == team)
        .map(|h| st.hero_entity(h as u8));
    let immune =
        |unit: EntityId| actor.is_some_and(|a| is_immune_to_actor(game, st, unit, Some(a)));
    let mut out = Vec::new();
    for (h, g) in game.heroes.iter().enumerate() {
        if g.team == enemy && !immune(st.hero_entity(h as u8)) {
            out.extend(hero_positions(game, st, h as u8));
        }
    }
    let heroes = out.len();
    for &m in st.minions[enemy.index()].iter() {
        if !immune(m)
            && let Some(p) = st.pos[m as usize]
        {
            out.push(p);
        }
    }
    (out, heroes)
}

/// `_idle_in_base`: in one's own base (the zone where the team spawns) and with no fight in a zone next to it.
fn idle_in_base(game: &Game, st: &State, hero: u8, positions: &[TileId]) -> bool {
    let team = game.heroes[hero as usize].team;
    for (zone_id, zone) in game.board.zones.iter().enumerate() {
        let own_spawn = zone.spawn_points.iter().any(|&i| {
            let sp = game.board.spawn_points[i as usize];
            sp.kind == SpawnKind::Hero && sp.team == team
        });
        if !own_spawn {
            continue;
        }
        let zone_id = zone_id as u8;
        if !positions
            .iter()
            .any(|&p| game.board.tile(p).zone == Some(zone_id))
        {
            return false;
        }
        return !st
            .battle_zones
            .iter()
            .any(|f| *f == zone_id || zone.neighbors.contains(f));
    }
    false
}

/// A copy of the state in which the card read is face up (Python reads the ready spell
/// as a face-up copy).
pub(crate) fn face_up(st: &State, card: CardId) -> State {
    let mut view = st.clone();
    view.cards[card as usize].facedown = false;
    view
}

impl Thumb {
    /// `_pieces_wanted`: no piece of the card is in a battle zone and the card can put one there
    /// (radius base; the item bonuses are left out).
    fn pieces_wanted(
        &mut self,
        game: &Game,
        st: &State,
        card: CardId,
        piece: Piece,
        reach: Reach,
        positions: &[TileId],
    ) -> bool {
        let placed: Vec<Option<TileId>> = match piece {
            Piece::Turret => vec![st.turret().and_then(|t| st.pos[t as usize])],
            Piece::Token(kind) => st.token_pool[kind as usize]
                .iter()
                .map(|&t| st.pos[t as usize])
                .collect(),
        };
        let mut fights: Vec<u8> = st.battle_zones.to_vec();
        fights.sort_unstable();
        fights.dedup();
        let in_fight = |tile: TileId| {
            game.board
                .tile(tile)
                .zone
                .is_some_and(|z| fights.contains(&z))
        };
        if placed.iter().flatten().any(|&t| in_fight(t)) {
            return false;
        }
        let radius = i32::from(game.cards[card as usize].radius_value.unwrap_or(0));
        let near = |spot: Hex, r: i32| {
            positions
                .iter()
                .any(|&p| topology::distance(game, st, hex(game, p), spot, &[]) <= r)
        };
        let wanted = fights.iter().any(|&zone_id| {
            let zone = &game.board.zones[zone_id as usize];
            let mut spots: Vec<(Hex, i32)> = zone
                .tiles
                .iter()
                .map(|&t| {
                    (
                        hex(game, t),
                        if reach == Reach::Radius { radius } else { 1 },
                    )
                })
                .collect();
            if reach == Reach::AdjacentOrSpawn {
                spots.extend(
                    zone.spawn_points
                        .iter()
                        .map(|&i| (game.board.spawn_points[i as usize].hex, radius)),
                );
            }
            spots.into_iter().any(|(spot, r)| near(spot, r))
        });
        if wanted {
            self.covered(|c| c.hit(format!("pieces_wanted:{}", game.cards[card as usize].id)));
        }
        wanted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixed lists by id (`_LIVE_OPENING_CARD_IDS`, `_PIECE_CARDS`) name real cards,
    /// and the piece ones are Python's four, with the piece and range from there.
    #[test]
    fn the_fixed_card_lists_name_real_cards() {
        let heroes = goa2::data::heroes().expect("heroes");
        let ids: Vec<&str> = heroes
            .iter()
            .flat_map(|h| {
                h.deck
                    .iter()
                    .chain(&h.spells)
                    .chain(h.ultimate_card.as_ref())
            })
            .map(|c| c.id.as_str())
            .collect();
        for id in LIVE_OPENING_CARD_IDS {
            assert!(ids.contains(&id), "{id} is not a card in the data");
        }
        let pieces = ["dragon_bond", "awaken", "mystic_saplings", "salvage_parts"];
        for id in pieces {
            assert!(ids.contains(&id), "{id} is not a card in the data");
            assert!(piece_card(id).is_some(), "{id}");
        }
        let extra: Vec<&&str> = ids
            .iter()
            .filter(|id| piece_card(id).is_some() && !pieces.contains(*id))
            .collect();
        assert!(extra.is_empty(), "cards outside Python's list: {extra:?}");
        assert!(matches!(
            piece_card("awaken"),
            Some((Piece::Token(TokenType::Zombie), Reach::AdjacentOrSpawn))
        ));
        assert!(matches!(
            piece_card("salvage_parts"),
            Some((Piece::Turret, Reach::Adjacent))
        ));
    }

    /// The text notebooks are process globals in Python (`_PLAIN_TEXT_EFFECTS` and two others):
    /// all the rules of thumb of one game read and write the same ones, and a new game
    /// starts with them empty.
    #[test]
    fn the_text_notebooks_are_one_per_game_shared_by_every_rule_of_thumb() {
        let heroes = goa2::data::heroes().expect("heroes");
        let (game, _) = crate::create(
            &heroes,
            "forgotten_island",
            &["Whisper"],
            &["Brogan"],
            goa2::domain::state::GameType::Long,
            7,
        )
        .expect("game");
        let config = Config::production();
        let policy = Thumb::for_team(&game, &[1], config);
        let leaf = Thumb::for_team_sharing(&game, &[1], config, policy.memos());
        let rehearsal = Thumb::sharing(&game, 0, config, leaf.memos());
        let other_game = Thumb::new(&game, 0, config);
        policy.memos.set_plain(3, true);
        leaf.memos.set_copies(4, false);
        rehearsal.memos.set_target_rules(5, true);
        for thumb in [&policy, &leaf, &rehearsal] {
            assert_eq!(thumb.memos.plain(3), Some(true));
            assert_eq!(thumb.memos.copies(4), Some(false));
            assert_eq!(thumb.memos.target_rules(5), Some(true));
            assert_eq!(thumb.memos.plain(4), None);
        }
        assert_eq!(other_game.memos.plain(3), None);
        assert_eq!(other_game.memos.copies(4), None);
    }
}
