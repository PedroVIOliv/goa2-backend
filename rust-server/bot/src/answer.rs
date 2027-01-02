//! The rule of thumb, part 2 (B3b): the answers to the engine's requests.
//!
//! Reference: `heuristic_agent.py` (`choose_input`, `score_option`, `_action_score`,
//! `_piece_action_score`, `_basic_attack_score`, `_unit_id_score`, `_hex_score`, `_position_score`,
//! `_defense_score`, `_color_score`, `_clear_score`, `_choose_upgrade` and what they call). The
//! rehearsals (`_play_out`, `_rehearse_defense`, `_upgrade_trial`) are in `rehearse.rs`.
//!
//! Python recognizes the request by text (the prompt "Select tokens to clear.", "Choose which of you
//! performs this action.", "Choose a prepared spell to cast") and the option by metadata (`raw`, `hex`,
//! `type`, `value`, `defense_value`). Here the request is recognized by the step that made it (the top of the
//! stack: `Step::MultiSelect` with `ClearTargets`, `Step::ChooseActingPiece`, `Step::CastSpell`, a number
//! `Step::Select` with labels) and the options are `Sel`, with the request's numbers
//! (`Request::option_info`, `Request::context`) read where Python reads the metadata.
//!
//! Python keeps, per request, the computations the options share (`_enemies_memo`, `_threats_memo`,
//! `_mover_memo`, `_trials_memo`, `_defense_memo`), keyed by the identity of the request and of the state.
//! Here it is a `Scene` per decision: born with the decision and gone with it.
//!
//! The draw is Python's, in order: the exploration's `random()` and the `choice` (only in the rehearsed
//! requests), each option's tie-break `random()` (only in unit, number and
//! color requests, after the option's score) and the upgrade's `choice`.

use crate::agent::{Agent, Answer, Ask, Plan};
use crate::block;
use crate::dodge::DodgeContext;
use crate::flanks::{BANDS, Flanks};
use crate::style::Style;
use crate::thumb::{Thumb, enemy_tiles, hero_positions, hex, validate_target};
use goa2::data::{Action, Color, Stat};
use goa2::domain::board::{Team, TileId};
use goa2::domain::state::{CardId, EntityId, EntityKind, Game, State};
use goa2::domain::wire::{Meta, V};
use goa2::effects::compute_card_stats;
use goa2::engine::context::Key;
use goa2::engine::end_phase::upgrade_options;
use goa2::engine::steps::Step;
use goa2::engine::steps::selection::TargetType;
use goa2::engine::{Choice, Player, ReqKind, Request, Sel, rules, topology};
use goa2::py::PyRandom;

/// `_OPTION_EXPLORATION`: part of the rehearsed requests answered at random (only in `choose_input`; the
/// search's prior stays with the rehearsal's favorite).
const OPTION_EXPLORATION: f64 = 0.25;
/// What hitting an ally is worth as a target: never (a rule, not a style).
const ALLY_TARGET: f64 = -5.0;
const POSITIONAL_ACTION_BASELINE: f64 = 3.5;
const POSITIONAL_GAIN_SCALE: f64 = 10.0;
/// `_POSITIONAL_ACTION_CEILING`: just below the skill (`nextafter(4.0, -inf)`).
fn positional_action_ceiling(style: &Style) -> f64 {
    style.prio_skill.next_down()
}

/// Where the enemies are, for the tile score: `tiles[..heroes]` are the heroes, the rest minions;
/// `wave` is the enemy minions that stand in a battle zone where the team has a minion too, each
/// with 1 over the enemy minions left in that zone (only filled when the style asks for it); `taken`
/// is the bands (a bit each) that the mover's allies have set out to, in round 1 (only filled when
/// the style asks for it).
pub(crate) struct Foes {
    pub(crate) tiles: Vec<TileId>,
    pub(crate) heroes: usize,
    pub(crate) wave: Vec<(TileId, f64)>,
    pub(crate) taken: u8,
}

impl Foes {
    /// `mover`: the hero whose tile is being chosen, whose own place does not count as an ally's.
    pub(crate) fn new(
        game: &Game,
        st: &State,
        team: Team,
        style: &Style,
        flanks: &Flanks,
        mover: Option<u8>,
    ) -> Foes {
        let (tiles, heroes) = enemy_tiles(game, st, team);
        let mut wave = Vec::new();
        if style.wave_position != 0.0 {
            for &at in &tiles[heroes..] {
                if let Some(zone) = game.board.tile(at).zone {
                    let weight = zone_wave_weight(game, st, team, zone);
                    if weight != 0.0 {
                        wave.push((at, weight));
                    }
                }
            }
        }
        let taken = if style.spread != 0.0 && st.round == 1 {
            flanks.taken(game, st, team, mover)
        } else {
            0
        };
        Foes {
            tiles,
            heroes,
            wave,
            taken,
        }
    }
}

/// How much one more enemy minion down is worth in the zone `zone` for the wave: 1 over the enemy
/// minions left there when it is a battle zone and `team` has a minion there too (the last enemy
/// minion down is the push); 0 otherwise.
fn zone_wave_weight(game: &Game, st: &State, team: Team, zone: u8) -> f64 {
    if !st.battle_zones.contains(&zone) {
        return 0.0;
    }
    let count = |t: Team| {
        st.minions[t.index()]
            .iter()
            .filter(|m| st.pos[**m as usize].is_some_and(|p| game.board.tile(p).zone == Some(zone)))
            .count()
    };
    match (count(team), count(team.other())) {
        (0, _) | (_, 0) => 0.0,
        (_, foes) => 1.0 / foes as f64,
    }
}

/// The minions `team` has in the battle zones minus the enemy's: the wave advantage.
pub(crate) fn minion_advantage(game: &Game, st: &State, team: Team) -> i32 {
    let count = |t: Team| {
        st.minions[t.index()]
            .iter()
            .filter(|m| {
                st.pos[**m as usize].is_some_and(|p| {
                    game.board
                        .tile(p)
                        .zone
                        .is_some_and(|z| st.battle_zones.contains(&z))
                })
            })
            .count() as i32
    };
    count(team) - count(team.other())
}

/// An enemy hero who still acts and the attack already shown: (where it is, how far it reaches).
pub(crate) type Threat = (Vec<TileId>, i32);

/// The computations that the options of one same request share.
pub(crate) struct Scene<'a> {
    pub(crate) game: &'a Game,
    pub(crate) st: &'a State,
    pub(crate) req: &'a Request,
    /// `_acting_team`.
    pub(crate) team: Team,
    /// The style of the hero the request is about.
    pub(crate) style: Style,
    /// `_request_enemies`: those of the team the request was last asked for, and for whom (the
    /// mover's own place is not an ally's, see `Foes::new`).
    enemies: Option<((Team, Option<u8>), Foes)>,
    /// `_request_threats`: of the hero spoken of first.
    threats: Option<(u8, Vec<Threat>)>,
    /// `_hex_mover`.
    mover: Option<Option<EntityId>>,
    /// `_option_trials`, in the options' order.
    pub(crate) trials: Option<Vec<f64>>,
    /// `_rehearsed_defense`, in the options' order (`None`: no rehearsal).
    pub(crate) defense: Option<Vec<Option<bool>>>,
}

impl<'a> Scene<'a> {
    pub(crate) fn new(thumb: &Thumb, game: &'a Game, st: &'a State, req: &'a Request) -> Scene<'a> {
        let team = acting_team(game, st, req);
        // The hero the request is about; a team request with no actor takes the team's first hero.
        let hero = acting_hero(st, req)
            .or_else(|| {
                game.heroes
                    .iter()
                    .position(|g| g.team == team)
                    .map(|h| h as u8)
            })
            .unwrap_or(0);
        Scene {
            game,
            st,
            req,
            team,
            style: *thumb.style_of(hero),
            enemies: None,
            threats: None,
            mover: None,
            trials: None,
            defense: None,
        }
    }

    /// The hero the request is addressed to (`state.get_hero(request.player_id)`); a team
    /// or simultaneous request has none.
    pub(crate) fn player(&self) -> Option<u8> {
        match self.req.player {
            Player::Hero(h) => Some(h),
            _ => None,
        }
    }

    /// `_request_enemies(state, request, team)`: stores the computation; `enemies_ref` reads it.
    fn ensure_enemies(&mut self, flanks: &Flanks, team: Team, mover: Option<u8>) {
        if self
            .enemies
            .as_ref()
            .is_none_or(|(k, _)| *k != (team, mover))
        {
            let foes = Foes::new(self.game, self.st, team, &self.style, flanks, mover);
            self.enemies = Some(((team, mover), foes));
        }
    }

    fn enemies_ref(&self) -> &Foes {
        static NONE: Foes = Foes {
            tiles: Vec::new(),
            heroes: 0,
            wave: Vec::new(),
            taken: 0,
        };
        self.enemies.as_ref().map_or(&NONE, |(_, e)| e)
    }

    /// `_request_threats(state, request, hero)`: stores the computation; `threats_ref` reads it.
    fn ensure_threats(&mut self, hero: u8) {
        if self.threats.as_ref().is_none_or(|(h, _)| *h != hero) {
            self.threats = Some((hero, threats_of(self.game, self.st, hero)));
        }
    }

    fn threats_ref(&self) -> &[Threat] {
        self.threats.as_ref().map_or(&[], |(_, t)| t.as_slice())
    }
}

/// The hero who answers the request or, with none, who acts.
fn acting_hero(st: &State, req: &Request) -> Option<u8> {
    match req.player {
        Player::Hero(h) => Some(h),
        _ => None,
    }
    .or_else(|| st.actor_hero())
}

/// `_acting_team`: the team of whoever answers or, with no hero, of whoever acts; red last.
fn acting_team(game: &Game, st: &State, req: &Request) -> Team {
    acting_hero(st, req)
        .map(|h| game.heroes[h as usize].team)
        .unwrap_or(Team::Red)
}

/// The step that made the open request (the top of the stack).
pub(crate) fn asking_step(st: &State) -> Option<&Step> {
    st.stack.last().map(|f| &f.step)
}

/// A labeled "choose one" (Python's `raw`): the number is only the mode's position.
fn labelled_number(st: &State) -> bool {
    matches!(
        asking_step(st),
        Some(Step::Select(s))
            if s.target == TargetType::Number && s.number_options.iter().any(|n| !n.1.is_empty())
    )
}

/// `_names_a_color`: "name a card color" (the game's five colors, no other).
fn names_a_color(req: &Request) -> bool {
    const FIVE: [Color; 5] = [
        Color::Blue,
        Color::Gold,
        Color::Green,
        Color::Red,
        Color::Silver,
    ];
    req.kind == ReqKind::SelectOption
        && req.options.len() == FIVE.len()
        && FIVE.iter().all(|c| req.options.contains(&Sel::Color(*c)))
}

/// A request number (the option `i`'s metadata, under Python's key).
pub(crate) fn option_int(req: &Request, i: usize, key: &str) -> Option<i32> {
    let info = req.option_info.get(i)?;
    info.metadata
        .iter()
        .flatten()
        .find(|(k, _)| *k == key)
        .and_then(|(_, v)| match v {
            V::Int(n) | V::Signed(n) => Some(*n),
            _ => None,
        })
}

/// A key of `request.context` that is an integer.
fn context_int(req: &Request, key: &str) -> Option<i32> {
    req.context
        .iter()
        .find(|(k, _)| *k == key)
        .and_then(|(_, m)| match m {
            Meta::V(V::Int(n)) => Some(*n),
            _ => None,
        })
}

/// `_strict_nonnegative_int`.
fn nonnegative(n: Option<i32>) -> Option<i32> {
    n.filter(|n| *n >= 0)
}

/// `max(values, default=default)`.
pub(crate) fn max_or(values: impl IntoIterator<Item = f64>, default: f64) -> f64 {
    values
        .into_iter()
        .fold(None, |best: Option<f64>, v| {
            Some(best.map_or(v, |b| if v > b { v } else { b }))
        })
        .unwrap_or(default)
}

/// `_unit_id_score`: an enemy is worth 10 (plus 2 in the battle zone), an ally -5; what has no
/// team (a token) is worth 0. A hero and a minion are worth the same: which matters more (a kill, or the
/// minion count that decides the push) is left to the search and to training. With a `Style` they
/// can differ: `hero_target` and `minion_target` replace the 10, and `wave_target` adds to a
/// minion in a battle zone.
pub(crate) fn unit_id_score(
    game: &Game,
    st: &State,
    unit: EntityId,
    team: Team,
    style: &Style,
) -> f64 {
    let Some(unit_team) = st.team_of(game, unit) else {
        return 0.0;
    };
    if unit_team == team {
        return ALLY_TARGET;
    }
    let positions = entity_positions(game, st, unit);
    let in_battle = positions.iter().any(|&p| {
        game.board
            .tile(p)
            .zone
            .is_some_and(|z| st.battle_zones.contains(&z))
    });
    let minion = matches!(st.entities[unit as usize].kind, EntityKind::Minion { .. });
    let base = if minion {
        style.minion_target
    } else {
        style.hero_target
    };
    let mut score = base + if in_battle { style.battle_bonus } else { 0.0 };
    if minion
        && style.wave_target != 0.0
        && let Some(zone) = positions.first().and_then(|&p| game.board.tile(p).zone)
    {
        score += style.wave_target * zone_wave_weight(game, st, team, zone);
    }
    score
}

/// `state.get_positions(id)`: the entity's tile; for the multi-piece hero, that of each piece.
fn entity_positions(game: &Game, st: &State, e: EntityId) -> Vec<TileId> {
    match st.entities[e as usize].kind {
        EntityKind::Hero(h) if !game.heroes[h as usize].pieces.is_empty() => {
            hero_positions(game, st, h)
        }
        _ => st.pos[e as usize].into_iter().collect(),
    }
}

/// `_threats`: the enemy heroes who still act this turn with a revealed attack that the
/// hero's hand does not block: (where they are, how far the attack reaches). Only what is public: the turn's cards
/// are face up once revealed.
pub(crate) fn threats_of(game: &Game, st: &State, hero: u8) -> Vec<Threat> {
    if st.unresolved.is_empty() {
        return Vec::new();
    }
    let team = game.heroes[hero as usize].team;
    let me = st.hero_entity(hero);
    let guard = st.heroes[hero as usize]
        .hand
        .iter()
        .copied()
        .filter(|&c| {
            matches!(
                rules::current_primary(game, st, c),
                Some(Action::Defense | Action::DefenseSkill)
            ) || game.cards[c as usize]
                .secondary_actions
                .iter()
                .any(|(a, _)| *a == Action::Defense)
        })
        .map(|c| {
            let base = rules::base_stat(game, st, c, Stat::Defense);
            rules::computed_stat_card(game, st, me, Stat::Defense, base, Some(c))
        })
        .max()
        .unwrap_or(0);
    let mut out = Vec::new();
    for &h in &st.unresolved {
        if game.heroes[h as usize].team == team {
            continue;
        }
        let Some(card) = st.heroes[h as usize].current else {
            continue;
        };
        if st.cards[card as usize].facedown
            || rules::current_primary(game, st, card) != Some(Action::Attack)
        {
            continue;
        }
        let attack = compute_card_stats(game, st, st.hero_entity(h), card);
        if attack.primary_value > guard {
            out.push((hero_positions(game, st, h), attack.range));
        }
    }
    out
}

impl Thumb {
    /// `_position_score`: how many zones the tile is from where the fight is (the battle zone with the
    /// wave) is worth 10 per zone; within the zone, getting closer to the nearest enemy (up to 1 point);
    /// and the price of ending where an enemy who still acts hits. `None`: the tile is in no
    /// zone. The approach is the bigger of the nearest hero's and the nearest minion's pull, each
    /// with its own weight (the nearest enemy of all when the weights are equal, as it always was);
    /// `wave_position` adds the pull of the minions in the battle zones.
    pub(crate) fn position_score(
        &self,
        game: &Game,
        st: &State,
        destination: TileId,
        foes: &Foes,
        threats: &[Threat],
        style: &Style,
    ) -> Option<f64> {
        let zone = game.board.tile(destination).zone?;
        let from_fight = self.zones.fight_distance(st, zone);
        let zones = game.board.zones.len();
        let at = hex(game, destination);
        let closeness = |tile: TileId| {
            let d = topology::distance(game, st, at, hex(game, tile), &[]);
            f64::max(0.0, 1.0 - f64::from(d) / 10.0)
        };
        let mut approach = 0.0;
        for (weight, tiles) in [
            (style.approach_hero, &foes.tiles[..foes.heroes]),
            (style.approach_minion, &foes.tiles[foes.heroes..]),
        ] {
            // The nearest of a kind pulls the most.
            let pull = tiles
                .iter()
                .map(|&e| closeness(e))
                .fold(None::<f64>, |best, c| Some(best.map_or(c, |b| b.max(c))));
            if let Some(pull) = pull {
                approach = f64::max(approach, weight * pull);
            }
        }
        let wave = foes
            .wave
            .iter()
            .map(|&(tile, share)| style.wave_position * share * closeness(tile))
            .fold(0.0, f64::max);
        let exposed = threats
            .iter()
            .filter(|(positions, reach)| {
                positions
                    .iter()
                    .any(|&p| topology::distance(game, st, hex(game, p), at, &[]) <= *reach)
            })
            .count();
        let mut score = style.zone_step * (zones - from_fight) as f64 + approach;
        if wave != 0.0 {
            score += wave;
        }
        // A band no ally has set out to (once all of them are taken, no tile is worth more).
        if foes.taken != 0
            && foes.taken.count_ones() < u32::from(BANDS)
            && self
                .flanks
                .band(destination)
                .is_some_and(|b| foes.taken >> b & 1 == 0)
        {
            score += style.spread;
        }
        if style.pocket != 0.0 && self.flanks.is_pocket(destination) {
            score -= style.pocket;
        }
        Some(score - style.exposure * exposed as f64)
    }

    /// `_tried`: the choices whose options say nothing on their own (a "choose one" mode with
    /// labels, whose number is only the position; which spell to cast; which piece does the action), rehearsed.
    pub(crate) fn tried(&self, sc: &Scene<'_>) -> bool {
        if !self.config.try_options || sc.req.options.len() < 2 {
            return false;
        }
        match sc.req.kind {
            ReqKind::SelectNumber => labelled_number(sc.st),
            ReqKind::SelectUnit => piece_prompt(sc.st),
            ReqKind::SelectCard => matches!(asking_step(sc.st), Some(Step::CastSpell(_))),
            _ => false,
        }
    }

    /// `choose_input`, with `scores` keeping each option's score (`None` where the decision did not
    /// compute it: the random exploration, the upgrade, the request without options), in the options' order. The
    /// check compares the scores, not only the answer.
    pub(crate) fn choose_input(
        &mut self,
        rng: &mut PyRandom,
        game: &Game,
        st: &State,
        req: &Request,
        mut scores: Option<&mut Vec<Option<f64>>>,
    ) -> Option<Answer> {
        let n = req.options.len();
        if let Some(out) = scores.as_mut() {
            out.clear();
            // Python's upgrade request has no options (the offers go in the context): nothing to
            // score. The engine's lists the cards of all the pairs.
            if req.kind != ReqKind::UpgradePhase {
                out.resize(n, None);
            }
        }
        if req.kind == ReqKind::UpgradePhase {
            return self.choose_upgrade(rng, game, st, None);
        }
        if n == 0 {
            return req.can_skip.then_some(Answer::Skip);
        }
        let mut sc = Scene::new(self, game, st, req);
        if self.tried(&sc) && !piece_prompt(st) && rng.random() < OPTION_EXPLORATION {
            // Stays with the other modes in the games the networks learn from: what a mode
            // prepares (a turret, a token) only shows up later (05/12).
            self.covered(|c| c.hit("answer:exploration"));
            return Some(Answer::Sel(rng.choice(&req.options)));
        }
        // Equal targets (a hero and a minion are worth the same), "choose one" modes and named
        // colors tie-break at random, not by the list's order (the first color, BLUE, was said
        // 270 times out of 270, 06/12).
        let tie_break = matches!(
            req.kind,
            ReqKind::SelectUnit | ReqKind::SelectUnitOrToken | ReqKind::SelectNumber
        ) || names_a_color(req);
        let mut best: Option<(usize, f64, f64)> = None;
        for i in 0..n {
            let score = self.score_option(&mut sc, i);
            if let Some(out) = scores.as_mut() {
                out[i].get_or_insert(score);
            }
            let tie = if tie_break { rng.random() } else { 0.0 };
            if best.is_none_or(|(_, s, t)| (score, tie) > (s, t)) {
                best = Some((i, score, tie));
            }
        }
        let (best, score, _) = best?;
        if req.can_skip && score < 0.0 {
            // Every option hurts (an allied token to clear): picking none is better. Tali
            // cleared Widget's Pyro, game 4aa7a270ccab (05/12).
            self.covered(|c| c.hit(format!("answer:{}:skip_all_hurt", req.kind.name())));
            return Some(Answer::Skip);
        }
        self.covered(|c| c.hit(format!("answer:{}", req.kind.name())));
        Some(Answer::Sel(req.options[best]))
    }

    /// `score_option`: the option `i`'s static score (higher is better). Pure, except for the
    /// rehearsals, which only read the game.
    pub(crate) fn score_option(&mut self, sc: &mut Scene<'_>, i: usize) -> f64 {
        let (game, st, req) = (sc.game, sc.st, sc.req);
        let option = req.options[i];
        match req.kind {
            ReqKind::ChooseAction => self.action_score(sc, i),
            ReqKind::SelectUnit | ReqKind::SelectUnitOrToken => {
                let team = sc.team;
                if matches!(asking_step(st), Some(Step::MultiSelect(m)) if m.output_key == Key::ClearTargets)
                {
                    self.covered(|c| c.hit("answer:unit:clear_targets"));
                    return clear_score(game, st, option, team);
                }
                if self.tried(sc) {
                    self.covered(|c| c.hit(format!("answer:tried:{}", req.kind.name())));
                    return self.option_trials(sc, i);
                }
                let entity = |o: &Sel| match o {
                    Sel::Entity(e) => Some(*e),
                    _ => None,
                };
                if req
                    .options
                    .iter()
                    .all(|o| entity(o).is_some_and(|e| st.team_of(game, e) == Some(team)))
                {
                    // Only allies on the table (who can take a card back, who to swap with):
                    // helping is worth more than skipping, which the -5 below made win (Tali, Snorri,
                    // sweep of 05/12).
                    self.covered(|c| c.hit("answer:unit:allies_only"));
                    return 1.0;
                }
                let mut score =
                    entity(&option).map_or(0.0, |e| unit_id_score(game, st, e, team, &sc.style));
                if sc.style.block_target != 0.0
                    && let Some(e) = entity(&option)
                    && let Some(value) = attack_pick_value(st)
                {
                    // The attack being aimed: a hero that holds a block is worth less.
                    let chance =
                        block::target_chance(game, st, e, value, &mut DodgeContext::new(game));
                    if chance != 0.0 {
                        self.covered(|c| c.hit("answer:attack_target:block"));
                    }
                    score -= sc.style.block_target * chance;
                }
                if score == 0.0
                    && let Some(e) = entity(&option)
                    && !st.entities[e as usize].kind.is_unit()
                    && let Some(hero) = sc.player()
                    && self.pick_closes_the_text(game, st, hero, e)
                {
                    // A token (no team, so 0) that leaves nothing to the rest of the card: the
                    // Phantasmal Warrior removed an Illusion that reaches no hero and did not
                    // attack anyone in 54 of 114 plays (06/12).
                    self.covered(|c| c.hit("answer:unit:token_closes_text"));
                    return -0.5;
                }
                score
            }
            ReqKind::SelectHex | ReqKind::ChooseRespawnHex => self.hex_option_score(sc, option),
            _ => {
                if self.tried(sc) {
                    self.covered(|c| c.hit(format!("answer:tried:{}", req.kind.name())));
                    return self.option_trials(sc, i);
                }
                if names_a_color(req) {
                    self.covered(|c| c.hit("answer:color"));
                    return match option {
                        Sel::Color(c) => color_score(game, st, sc.team, c),
                        _ => 0.0,
                    };
                }
                match req.kind {
                    ReqKind::SelectNumber => match option {
                        // A labeled mode that was not rehearsed: the number is only the position, no
                        // mode is preferred (the tie-break is at random). A quantity (push,
                        // walk, repeat): more tends to be better.
                        Sel::Int(_) if labelled_number(st) => 0.0,
                        Sel::Int(n) => n as f64,
                        _ => 0.0,
                    },
                    ReqKind::SelectCardOrPass => self.defense_score(sc, i),
                    ReqKind::SelectCard => match (option, sc.player()) {
                        // A card back from the discard (taken, or played): no score, skipping
                        // tied with it (Tali, Misa, Brogan, Wuk, Ursafar, Garrus, sweep
                        // of 05/12).
                        (Sel::Card(c), Some(h)) if st.heroes[h as usize].discard.contains(&c) => {
                            self.covered(|cov| cov.hit("answer:card:from_discard"));
                            1.0
                        }
                        _ => 0.0,
                    },
                    // Going back to the board is worth more than waiting a turn outside it.
                    ReqKind::ChooseRespawn => f64::from(option == Sel::Choice(Choice::Respawn)),
                    // The optional part of the card the hero chose to play (a passive, NebKher's
                    // laughter): saying no wastes it. Without a score, the search tied on noise
                    // and NebKher played Diabolical Laughter without laughing (game 8ea6a1597695,
                    // 05/12).
                    ReqKind::ConfirmPassive => f64::from(option == Sel::Choice(Choice::Yes)),
                    // No preference among concrete options.
                    _ => 0.0,
                }
            }
        }
    }

    /// `_hex_mover` and the rest of `score_option`'s tile branch.
    fn hex_option_score(&mut self, sc: &mut Scene<'_>, option: Sel) -> f64 {
        let (game, st, req) = (sc.game, sc.st, sc.req);
        let team = sc.team;
        let mover = *sc.mover.get_or_insert_with(|| hex_mover(game, st));
        let mover_hero = mover.and_then(|m| st.hero_of(m));
        let own = mover_hero.is_some() && mover_hero == sc.player();
        if req.can_skip
            && own
            && st
                .current_actor
                .and_then(|a| st.team_of(game, a))
                .is_some_and(|t| t != team)
        {
            // A move that an enemy's card offers you: it is for them (Rowenna's Throw the Gauntlet
            // pays 2 coins to her); the bots always accepted, ~7 coins per game of hers
            // (sweep of 05/12).
            self.covered(|c| c.hit("answer:hex:foreign_move"));
            return -1.0;
        }
        let Sel::Hex(at) = option else {
            return 0.0;
        };
        let Some(tile) = game.board.tile_at(at) else {
            return 0.0;
        };
        sc.ensure_enemies(&self.flanks, team, mover_hero);
        let threats: &[Threat] = match mover_hero {
            Some(hero) if own => {
                sc.ensure_threats(hero);
                sc.threats_ref()
            }
            _ => &[],
        };
        self.position_score(game, st, tile, sc.enemies_ref(), threats, &sc.style)
            .unwrap_or(0.0)
    }

    /// `_defense_score`: not blocking (passing, or a card below the attack) is a defeat, so
    /// block with the card that covers the attack with the smallest surplus and keep the strongest. A card
    /// that does not block is worse than passing: the hero falls just the same and the card is gone. Keeping
    /// a card for a later turn (fast travel, a second attacker, respawn) is left
    /// to the search.
    fn defense_score(&mut self, sc: &mut Scene<'_>, i: usize) -> f64 {
        let req = sc.req;
        if req.options[i] == Sel::Choice(Choice::Pass) {
            return 0.0;
        }
        let value = option_int(req, i, "defense_value").unwrap_or(0);
        let needed = context_int(req, "defense_needed");
        let blocks = self.rehearsed_defense(sc, i);
        if let Some(blocks) = blocks {
            // A defense with text (Tigerclaw's Dodge blocks a ranged attack, Razzle's Crowd
            // Control gives +2 to a nearby piece): the printed number says little, so it was
            // played on a copy. Read by the number, Tigerclaw passed and died with the block
            // in hand in 48 of 190 deaths, Razzle in 73 of 224 (sweep of 05/12).
            self.covered(|c| c.hit(format!("answer:defense:rehearsed:{blocks}")));
            if !blocks {
                return -1.0;
            }
            let spare = match needed {
                Some(needed) if value >= needed => value - needed,
                _ => 0,
            };
            return 10.0 - 0.5 * f64::from(spare);
        }
        let Some(needed) = needed else {
            return f64::from(value);
        };
        if value < needed {
            return -1.0;
        }
        10.0 - 0.5 * f64::from(value - needed)
    }

    // --- the action menu ---------------------------------------------------------------------

    /// `_action_score`.
    fn action_score(&mut self, sc: &mut Scene<'_>, i: usize) -> f64 {
        let (game, st, req) = (sc.game, sc.st, sc.req);
        let Sel::Action(action) = req.options[i] else {
            return 0.0;
        };
        let fallback = sc.style.action_priority(action);
        let actor = st
            .current_actor
            .or_else(|| sc.player().map(|h| st.hero_entity(h)));
        if action == Action::Skill && self.config.live_hints && st.round == 1 {
            let card = actor
                .and_then(|a| st.hero_of(a))
                .and_then(|h| st.heroes[h as usize].current);
            if card.is_some_and(|c| crate::thumb::is_live_opening_card(&game.cards[c as usize].id))
            {
                self.covered(|c| c.hit("answer:action:live_opening"));
                return fallback + sc.style.live_opening;
            }
        }
        if action == Action::Clear {
            let team = sc.team;
            self.covered(|c| c.hit("answer:action:clear"));
            return match actor {
                Some(a) if enemy_token_in_reach(game, st, a, team) => fallback,
                _ => -1.0,
            };
        }
        if !matches!(
            action,
            Action::Movement | Action::FastTravel | Action::Attack
        ) {
            return fallback;
        }
        let Some(actor) = actor else {
            return fallback;
        };
        let board_actor = st.board_actor(actor);
        let Some(hero) = st.hero_of(actor) else {
            return fallback;
        };
        if st.heroes[hero as usize].current.is_none() {
            return fallback;
        }
        // The multi-piece hero (Razzle) chooses the piece after the action: it is worth what the
        // best piece does with it. Scored by the flat priority, any skill beat leaving
        // the base (05/12).
        let mut pieces = vec![board_actor];
        if !game.heroes[hero as usize].pieces.is_empty() && board_actor == actor {
            pieces = st.piece_ids(game, hero);
        }
        max_or(
            pieces
                .into_iter()
                .map(|piece| self.piece_action_score(sc, i, action, hero, piece)),
            fallback,
        )
    }

    /// `_piece_action_score`.
    fn piece_action_score(
        &mut self,
        sc: &mut Scene<'_>,
        i: usize,
        action: Action,
        hero: u8,
        piece: EntityId,
    ) -> f64 {
        let (game, st, req) = (sc.game, sc.st, sc.req);
        let style = sc.style;
        let fallback = style.action_priority(action);
        let Some(current) = st.position(piece) else {
            return fallback;
        };
        if !st.entities[piece as usize].kind.is_unit() {
            return fallback;
        }
        if action == Action::Attack {
            return self.basic_attack_score(sc, i, hero, piece, fallback);
        }
        let Some(team) = st.team_of(game, piece) else {
            return fallback;
        };
        sc.ensure_threats(hero);
        sc.ensure_enemies(&self.flanks, team, Some(hero));
        let Some(current_score) = self.position_score(
            game,
            st,
            current,
            sc.enemies_ref(),
            sc.threats_ref(),
            &style,
        ) else {
            return fallback;
        };
        let destinations: Vec<TileId> = if action == Action::Movement {
            let Some(movement) = nonnegative(option_int(req, i, "value")) else {
                return fallback;
            };
            if st.current_actor == Some(piece) {
                rules::find_reachable(game, st, current, movement, false, None)
            } else {
                let mut mover = st.clone();
                mover.current_actor = Some(piece);
                rules::find_reachable(game, &mover, current, movement, false, None)
            }
        } else {
            fast_travel_destinations(game, st, piece)
        };
        let legal: Vec<f64> = destinations
            .iter()
            .filter_map(|&d| {
                self.position_score(game, st, d, sc.enemies_ref(), sc.threats_ref(), &style)
            })
            .collect();
        if legal.is_empty() {
            return fallback;
        }
        let gain = max_or(legal, f64::NEG_INFINITY) - current_score;
        let positional = POSITIONAL_ACTION_BASELINE + gain / POSITIONAL_GAIN_SCALE;
        let positions = hero_positions(game, st, hero);
        let mut score =
            if self.config.live_hints && gain > 0.0 && !self.engaged(game, st, hero, &positions) {
                // Far from the fight, a move that brings the hero closer (to the enemy throne or to the nearest
                // enemy) is worth more than a skill.
                style.prio_skill + gain / POSITIONAL_GAIN_SCALE
            } else {
                positional.min(positional_action_ceiling(&style))
            };
        if action == Action::Movement
            && self.config.live_hints
            && self.fast_travel_beats_walking(sc, hero, current, &destinations)
        {
            score -= style.live_fast_travel;
        }
        score
    }

    /// `_fast_travel_beats_walking`: fast travel usually beats walking (Jonathan,
    /// 29/11/2026), unless walking reaches another zone with enemy units or the
    /// card's move does something of its own.
    fn fast_travel_beats_walking(
        &self,
        sc: &Scene<'_>,
        hero: u8,
        current: TileId,
        destinations: &[TileId],
    ) -> bool {
        let enemies = &sc.enemies_ref().tiles;
        let (game, st) = (sc.game, sc.st);
        if !sc.req.options.contains(&Sel::Action(Action::FastTravel)) {
            return false;
        }
        let Some(card) = st.heroes[hero as usize].current else {
            return false;
        };
        if rules::current_primary(game, st, card) == Some(Action::Movement)
            && !game.cards[card as usize].effect_id.is_empty()
        {
            return false;
        }
        let here = game.board.tile(current).zone;
        let zone_of = |t: TileId| game.board.tile(t).zone;
        let enemy_zones: Vec<u8> = enemies
            .iter()
            .filter_map(|&e| zone_of(e))
            .filter(|z| Some(*z) != here)
            .collect();
        !destinations
            .iter()
            .any(|&d| zone_of(d).is_some_and(|z| enemy_zones.contains(&z)))
    }

    /// `_basic_attack_score`.
    fn basic_attack_score(
        &mut self,
        sc: &Scene<'_>,
        i: usize,
        hero: u8,
        source: EntityId,
        fallback: f64,
    ) -> f64 {
        let (game, st, req) = (sc.game, sc.st, sc.req);
        let Some(card) = st.heroes[hero as usize].current else {
            return fallback;
        };
        let Some(attack_value) = nonnegative(option_int(req, i, "value")) else {
            return fallback;
        };
        let def = &game.cards[card as usize];
        let is_primary_attack = rules::current_primary(game, st, card) == Some(Action::Attack);
        let has_card_text = is_primary_attack && !def.effect_id.is_empty();
        if !is_primary_attack
            && !def
                .secondary_actions
                .iter()
                .any(|(a, _)| *a == Action::Attack)
        {
            return fallback;
        }
        let Some(source_team) = st.team_of(game, source) else {
            return fallback;
        };
        let range = compute_card_stats(game, st, st.hero_entity(hero), card).range;
        // The best target, and the chance that it blocks (what the style folds in).
        let nudged = sc.style.block_menu != 0.0 || sc.style.block_target != 0.0;
        let mut ctx = DodgeContext::new(game);
        let mut best: Option<(f64, f64)> = None;
        let mut consider = |target: EntityId, ctx: &mut DodgeContext| {
            let mut s = unit_id_score(game, st, target, source_team, &sc.style);
            let mut p = 0.0;
            if nudged {
                p = block::target_chance(game, st, target, attack_value, ctx);
                s -= sc.style.block_target * p;
            }
            // The same score: the target that blocks less.
            if best.is_none_or(|(b, bp)| s > b || (s == b && p < bp)) {
                best = Some((s, p));
            }
        };
        for (h, g) in game.heroes.iter().enumerate() {
            if g.team == source_team {
                continue;
            }
            let pieces = st.piece_ids(game, h as u8);
            let targets = if pieces.is_empty() {
                vec![st.hero_entity(h as u8)]
            } else {
                pieces
            };
            for target in targets {
                if validate_target(game, st, source, target, range) {
                    consider(target, &mut ctx);
                }
            }
        }
        for &target in st.minions[source_team.other().index()].iter() {
            if validate_target(game, st, source, target, range) {
                consider(target, &mut ctx);
            }
        }
        let Some((best, chance)) = best else {
            // Nothing to hit from here: the attack would end the turn as a hold, unless the
            // text walks first (Combat Reflexes: "Before the attack: you may move 1 space"),
            // read as planning reads it. Without this the card planned as an attack walked, 75
            // of 209 plays.
            if has_card_text && self.text_open(game, st, hero, card, None) == Some(true) {
                self.covered(|c| c.hit("answer:attack:nothing_to_hit_text_open"));
                return fallback;
            }
            self.covered(|c| c.hit("answer:attack:nothing_to_hit"));
            return sc.style.action_priority(Action::Hold);
        };
        if has_card_text {
            self.covered(|c| c.hit("answer:attack:card_text"));
            // The text may do its work blocked or not: it keeps the flat priority, less the chance of
            // the block times the knob.
            return fallback - sc.style.block_menu * chance;
        }
        self.covered(|c| c.hit("answer:attack:plain"));
        fallback + f64::from(attack_value) / 10.0 + best / 10.0 - sc.style.block_menu * chance
    }

    // --- o upgrade ---------------------------------------------------------------------------

    /// `_choose_upgrade`: which color to improve and which card of the pair to take (the other becomes an item). It
    /// used to be always the first card of the attack color, and half of the level II and III cards were never
    /// played: Misa ended up with an attack 3 card (28.5% of her games won; 49.5%
    /// with the strongest), Arien and Ursafar with items that carried them (sweep of 05/12).
    /// With `try_upgrades`, each option plays the next round on a copy and the one that comes out ahead wins
    /// in lives (Jonathan's choice, 05/12); otherwise, and on a tie, it draws among the options.
    ///
    /// `only`: the heroes the agent may upgrade. The server hands the bot the request filtered
    /// to the bot heroes (`_filter_upgrade_request_to_bots`: a human who still owes theirs
    /// is never chosen); the simulation and the generator leave `None` (all are the agent's).
    fn choose_upgrade(
        &mut self,
        rng: &mut PyRandom,
        game: &Game,
        st: &State,
        only: Option<&[u8]>,
    ) -> Option<Answer> {
        for &(hero, remaining) in &st.pending_upgrades {
            if remaining == 0 || only.is_some_and(|only| !only.contains(&hero)) {
                continue;
            }
            let mut choices: Vec<CardId> = upgrade_options(game, st, hero)
                .into_iter()
                .flatten()
                .collect();
            if choices.is_empty() {
                continue;
            }
            self.upgrade_scores = None;
            if self.config.try_upgrades && choices.len() > 1 {
                let scores: Vec<(CardId, f64)> = choices
                    .iter()
                    .map(|&c| (c, self.upgrade_trial(game, st, hero, c)))
                    .collect();
                let best = max_or(scores.iter().map(|s| s.1), f64::NEG_INFINITY);
                choices.retain(|c| scores.iter().any(|(x, s)| x == c && *s == best));
                self.upgrade_scores = Some((hero, scores));
                self.covered(|c| c.hit("answer:upgrade:trial"));
            } else {
                self.covered(|c| c.hit("answer:upgrade:drawn"));
            }
            return Some(Answer::Upgrade {
                hero,
                card: rng.choice(&choices),
            });
        }
        None
    }

    /// The scores of the last rehearsed upgrade (the lives ahead of each card offered), for the
    /// check; `None` after a drawn one.
    pub fn upgrade_scores(&self) -> Option<&(u8, Vec<(CardId, f64)>)> {
        self.upgrade_scores.as_ref()
    }

    /// `choose_input` of a single team's agent (`Thumb::for_team`): the answer to the open request
    /// of whoever it is, drawing from the team's generator. It is what the search calls for the environment (the
    /// other heroes and the `UPGRADE_PHASE` inside a simulation) and for the continuation. `None`:
    /// the request has no answer (or the state lacks the request's numbers).
    pub(crate) fn respond(&mut self, game: &Game, st: &State, req: &Request) -> Option<Answer> {
        if !st.numbers() {
            return None;
        }
        self.with_rng(0, |this, rng| this.choose_input(rng, game, st, req, None))
    }

    /// `HeuristicPrior.score` on a request: the static score of each option, in the options' order, without
    /// drawing anything (the rehearsals only read the game). `out` is cleared first.
    pub(crate) fn score_options(
        &mut self,
        game: &Game,
        st: &State,
        req: &Request,
        out: &mut Vec<f64>,
    ) {
        out.clear();
        let mut sc = Scene::new(self, game, st, req);
        for i in 0..req.options.len() {
            out.push(self.score_option(&mut sc, i));
        }
    }

    /// The answer to the open request, with each option's score in `scores` (the check).
    pub fn answer_scored(
        &mut self,
        game: &Game,
        st: &State,
        ask: &Ask<'_>,
        scores: Option<&mut Vec<Option<f64>>>,
    ) -> Option<Answer> {
        if !st.numbers() {
            // Without the request's numbers the rule of thumb has no way to score: the conductor turns them on
            // (`Agent::wants_numbers`).
            return None;
        }
        if ask.request.kind == ReqKind::UpgradePhase {
            // The upgrade request is seen only by the heroes of `ask.owned` (the bot ones, on the server).
            if let Some(out) = scores {
                out.clear();
            }
            return self.with_rng(ask.owner, |this, rng| {
                this.choose_upgrade(rng, game, st, Some(ask.owned))
            });
        }
        self.with_rng(ask.owner, |this, rng| {
            this.choose_input(rng, game, st, ask.request, scores)
        })
    }
}

impl Agent for Thumb {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        self.choose_planning(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        self.answer_scored(game, st, ask, None)
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// The attack's value when the request picks its target (`AttackSequence`: the context holds the
/// damage, and the reaction window is next on the stack); `None` for any other request, and for an
/// attack that picks its target another way (a text's own selection, an optional attack).
fn attack_pick_value(st: &State) -> Option<i32> {
    let n = st.stack.len();
    let Step::Select(select) = &st.stack.last()?.step else {
        return None;
    };
    if select.prompt.text != "Select Attack Target"
        || !matches!(
            st.stack.get(n.checked_sub(2)?)?.step,
            Step::ReactionWindow { .. }
        )
    {
        return None;
    }
    match st.ctx.get(Key::AttackDamage)? {
        goa2::engine::context::Val::Int(v) => i32::try_from(*v).ok(),
        _ => None,
    }
}

/// `request.prompt == _PIECE_PROMPT`: which piece of the multi-piece hero does the action.
fn piece_prompt(st: &State) -> bool {
    matches!(asking_step(st), Some(Step::ChooseActingPiece { .. }))
}

/// `_color_score`: the enemy heroes who may still have a card of the color: none of theirs
/// shows the color face up among the turn's cards, the round's and the discard, which everyone
/// sees.
fn color_score(game: &Game, st: &State, team: Team, color: Color) -> f64 {
    let mut score = 0.0;
    for (h, g) in game.heroes.iter().enumerate() {
        if g.team == team {
            continue;
        }
        let hs = &st.heroes[h];
        let shown = hs
            .current
            .into_iter()
            .chain(hs.played.iter().flatten().copied())
            .chain(hs.discard.iter().copied());
        let gone = shown
            .filter(|&c| !st.cards[c as usize].facedown)
            .any(|c| game.cards[c as usize].color == Some(color));
        score += f64::from(u8::from(!gone));
    }
    score
}

/// `_token_team`: the team of the hero who placed the token.
fn token_team(game: &Game, st: &State, token: EntityId) -> Option<Team> {
    if !matches!(st.entities[token as usize].kind, EntityKind::Token(_)) {
        return None;
    }
    st.entities[token as usize]
        .owner
        .map(|h| game.heroes[h as usize].team)
}

/// `_clear_score`: clearing an enemy's token helps; an ally's (Widget's Pyro) hurts.
fn clear_score(game: &Game, st: &State, option: Sel, team: Team) -> f64 {
    let Sel::Entity(e) = option else {
        return 0.0;
    };
    match token_team(game, st, e) {
        None => 0.0,
        Some(owner) if owner == team => -5.0,
        Some(_) => 5.0,
    }
}

/// `_enemy_token_in_reach`: a token of an enemy that the clear action reaches: next to the
/// hero.
fn enemy_token_in_reach(game: &Game, st: &State, actor: EntityId, team: Team) -> bool {
    let positions = entity_positions(game, st, actor);
    st.token_pool
        .iter()
        .flatten()
        .copied()
        .filter_map(|t| st.pos[t as usize].map(|at| (t, at)))
        .filter(|&(t, _)| token_team(game, st, t).is_some_and(|owner| owner != team))
        .any(|(_, at)| {
            positions
                .iter()
                .any(|&p| topology::distance(game, st, hex(game, p), hex(game, at), &[]) <= 1)
        })
}

/// `FastTravelDestinationFilter(unit_id=...).destinations(...)`: the tiles that `unit`'s fast travel
/// accepts, from wherever it is.
fn fast_travel_destinations(game: &Game, st: &State, unit: EntityId) -> Vec<TileId> {
    use goa2::engine::filters::{Cand, Filter};
    let bound = Filter::FastTravelDestination {
        unit: Some(unit),
        require_zone_change: false,
        is_movement_action: true,
    }
    .bind(game, st);
    let Some(tiles) = bound.tiles(game) else {
        return Vec::new();
    };
    let mut tiles = tiles.into_owned();
    tiles.sort_unstable();
    tiles.retain(|&t| bound.check(game, st, Cand::Tile(t)));
    tiles
}

/// `_hero_card(hero, id) is not None`: the card is the hero's, resolved, discarded or in hand.
pub(crate) fn hero_has_card(st: &State, hero: u8, card: CardId) -> bool {
    let hs = &st.heroes[hero as usize];
    hs.played
        .iter()
        .flatten()
        .chain(&hs.discard)
        .chain(&hs.hand)
        .any(|&c| c == card)
}

/// `_hex_mover`: the unit that an open tile choice moves or places: the move or
/// place step, under the choice on the stack, that reads its answer (a move or a fast travel:
/// the piece that acts). `None` when the choice moves nobody (a token, Min's mines).
fn hex_mover(game: &Game, st: &State) -> Option<EntityId> {
    let top = st.stack.last()?;
    if let Step::SpawnHeroPiece(p) = &top.step {
        return Some(st.hero_entity(p.hero));
    }
    let key = match &top.step {
        Step::Select(s) => s.output_key,
        Step::MultiSelect(m) => m.output_key,
        _ => return None,
    };
    let _ = game;
    for frame in st.stack.iter().rev().skip(1) {
        let unit = match &frame.step {
            Step::MoveUnit(m) if m.destination_key == key => m.unit.resolve(st),
            Step::PlaceUnit {
                unit,
                destination_key,
                ..
            } if *destination_key == key => unit.resolve(st),
            Step::FastTravelUnit {
                unit,
                destination_key,
                ..
            } if *destination_key == key => Some(*unit),
            Step::MinePathChoice {
                destination_key,
                unit,
                ..
            } if *destination_key == key => Some(*unit),
            Step::MoveSequence(m) if m.destination_key == key => Some(st.hero_entity(m.unit)),
            // Moves a token, not a unit.
            Step::MoveToken(m) if m.destination_key == key => return None,
            _ => continue,
        };
        return unit.or(st.current_actor);
    }
    None
}
