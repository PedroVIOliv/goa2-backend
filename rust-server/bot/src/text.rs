//! The reading of the cards' text: what the card does here, without playing it.
//!
//! Reference: `heuristic_agent.py` (`_text_open`, `_walk_text`, `_opens_plainly`,
//! `_attack_target_rules`, `_copied_primary_card`, `_skill_changes_nothing`, `_enemies_may_open`,
//! `_castable_spells`, `_step_attack_targets`, `_range_bound`, `_card_steps`, `_hero_card`).
//!
//! A card's text is the list of steps that the engine builds for it (`effects::try_get_steps`).
//! The bot walks it over a copy of the state, with a separate context: the steps that only write
//! to the context run, the choices run on a copy (`probe::resolve_alone`) and, with what they offered,
//! the text goes on through each option. Where Python recognizes a step by class (`isinstance`), here
//! it is the `Step` variant; whatever is none of the ones read counts as "does something".

use crate::thumb::{Thumb, face_up, hero_positions, hex};
use goa2::data::{Action, CardState};
use goa2::domain::state::{CardId, EntityId, Game, State};
use goa2::effects::{self, compute_card_stats};
use goa2::engine::context::{Ctx, Key, Val};
use goa2::engine::filters::{Cand, Filter};
use goa2::engine::probe::resolve_alone;
use goa2::engine::steps::selection::TargetType;
use goa2::engine::steps::{Step, spells};
use goa2::engine::topology;
use goa2::engine::{Frame, Sel, UnitRef, rules};

/// `_PICK_LOOKAHEAD`: how many steps after the choice are read (the rest of a card is a handful,
/// and then come the turn's).
const PICK_LOOKAHEAD: usize = 15;

/// The Python exception that `_text_open` swallows (`int(inf)` on a distance with no path): the whole
/// reading becomes "not read".
struct Raised;

type Walk = Result<bool, Raised>;

/// `_ENEMY_CONDITION_SKILLS`: the skill that depends on enemy heroes, who act before the hero
/// and may turn on the condition by their turn. The value is the part of the condition that is the hero's own.
#[derive(Copy, Clone)]
enum Own {
    /// No part of its own: open.
    Always,
    /// `_enraged`.
    Enraged,
    /// `_rune_active`.
    Rune,
}

fn enemy_condition_skill(id: &str) -> Option<Own> {
    Some(match id {
        "death_seeker" | "death_trap" | "dark_ritual" | "darker_ritual" | "darkest_ritual"
        | "necromancy" | "necromastery" | "make_a_stand" | "hold_ground" | "battle_ready"
        | "close_support" | "covering_fire" | "decoy" | "true_grit" | "die_hard"
        | "devoted_followers" | "time_capsule" => Own::Always,
        "sniff_out" | "eyes_on_the_prey" | "apex_predator" => Own::Enraged,
        "runetrap" | "runebomb" => Own::Rune,
        _ => return None,
    })
}

/// `_range_bound`: the smallest fixed `max_range` of the range filters, counted from whoever acts.
fn range_bound(filters: &[Filter]) -> Option<i32> {
    filters
        .iter()
        .filter_map(|f| match f {
            Filter::Range(r)
                if r.max_key.is_none()
                    && r.origin == UnitRef::Actor
                    && r.origin_hex_key.is_none() =>
            {
                r.max
            }
            _ => None,
        })
        .min()
}

/// `_opens_plainly`: the text opens with an attack without extra targeting rules (the range computation
/// says it all) or with an action that is not a choice (always open).
fn opens_plainly(frame: &Frame) -> bool {
    if frame.base.active_if.is_some() || frame.base.skip_if.is_some() {
        return false;
    }
    match &frame.step {
        Step::AttackSequence(a) => a.target_id_key.is_none() && a.target_filters.is_empty(),
        // A count only feeds a condition (Blend Into Shadows: terrain next to you).
        Step::Select(_)
        | Step::MultiSelect(_)
        | Step::CastSpell(_)
        | Step::PerformPrimaryAction { .. }
        | Step::SetContextFlag { .. }
        | Step::CheckContextCondition { .. }
        | Step::Count(_) => false,
        _ => true,
    }
}

/// The text's first step as Python sees it. The engine builds the radius of Glitch's tokens from
/// Unstable Timeline in a separate step (`UtRadius`), which Python embeds in the filters of the next
/// step; that bookkeeping step does not count as the start of the text.
fn first_step(steps: &[Frame]) -> Option<&Frame> {
    steps.iter().find(|f| {
        !matches!(
            f.step,
            Step::SetContextFlag {
                key: Key::UtRadius,
                ..
            }
        )
    })
}

/// `card.current_effect_id is not None`: face down, the card does not show the effect.
fn has_effect_id(game: &Game, st: &State, card: CardId) -> bool {
    !st.cards[card as usize].facedown && !game.cards[card as usize].effect_id.is_empty()
}

impl Thumb {
    /// `_card_steps`: the steps of the card's text, or `None` (no effect registered, or a text
    /// that is not ported yet).
    pub(crate) fn card_steps(
        &self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
    ) -> Option<Vec<Frame>> {
        game.effect(card)?;
        effects::try_get_steps(game, st, hero, card)
    }

    /// `_attack_target_rules`: the targeting filters of each attack in the card's text: the attack's
    /// own extras (Snipe: at maximum range and in a straight line) or those of the first choice, when
    /// it chooses the target (Blink Strike: an adjacent enemy with an empty tile behind). The target is legal
    /// if it passes those of some attack. `None`: nothing to add to the range computation.
    pub(crate) fn attack_target_rules(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
    ) -> Option<Vec<Vec<Filter>>> {
        if !has_effect_id(game, st, card) || self.memos.target_rules(card) == Some(false) {
            return None;
        }
        let steps = self.card_steps(game, st, hero, card)?;
        let first = steps.first().map(|f| &f.step);
        let mut rules: Vec<Vec<Filter>> = Vec::new();
        for frame in &steps {
            let Step::AttackSequence(a) = &frame.step else {
                continue;
            };
            match (a.target_id_key, first) {
                (None, _) => rules.push(a.target_filters.clone()),
                (Some(key), Some(Step::Select(s)))
                    if s.target == TargetType::Unit && s.output_key == key =>
                {
                    rules.push(s.filters.clone());
                }
                // Chosen another way: the range computation holds.
                _ => rules.push(Vec::new()),
            }
        }
        let has_rules = !rules.is_empty() && rules.iter().all(|r| !r.is_empty());
        self.memos.set_target_rules(card, has_rules);
        has_rules.then_some(rules)
    }

    /// `_text_open`: does the card's text have something to do here? It is the rehearsal of the engine's menu
    /// (`goa2.engine.probe`) read on the live position, without copying the game: the text is walked to the
    /// first decision (open) or to a mandatory choice with nothing to choose (closed); each
    /// mode of a "choose one" is walked separately (open if any is), a spell school
    /// is open if some ready spell is, and an attack after "you may move" needs
    /// a target within the move's reach. A step that changes the game counts as open. `spells_out`
    /// receives the castable spells. `None`: the text could not be built, or adds nothing
    /// to the quick computation (opens with a simple attack or an action).
    pub(crate) fn text_open(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
        spells_out: Option<&mut Vec<CardId>>,
    ) -> Option<bool> {
        let out = self.text_open_untraced(game, st, hero, card, spells_out);
        // Only the outside decision is recorded: the reading inside a rehearsal does not enter the trace.
        if self.depth == 0
            && let Some(trace) = self.text_trace.as_mut()
        {
            trace.push((card, out));
        }
        out
    }

    fn text_open_untraced(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
        mut spells_out: Option<&mut Vec<CardId>>,
    ) -> Option<bool> {
        let primary = rules::current_primary(game, st, card);
        let skill = matches!(primary, Some(Action::Skill | Action::DefenseSkill));
        if !has_effect_id(game, st, card) || (self.memos.plain(card) == Some(true) && !skill) {
            return None;
        }
        let steps = self.card_steps(game, st, hero, card)?;
        if let Some(first) = first_step(&steps) {
            let plain = opens_plainly(first);
            self.memos.set_plain(card, plain);
            if plain {
                return if skill && self.skill_changes_nothing(game, st, hero, card, &steps) {
                    Some(false)
                } else {
                    None
                };
            }
        }
        // The choices measure from whoever acts, as in the game, and from the empty context.
        let me = st.hero_entity(hero);
        let mut work = st.clone();
        as_played(&mut work, card);
        work.current_actor = Some(me);
        work.ctx = Ctx::default();
        if let Some(action) = primary {
            // As the engine puts it: the target choices already apply the attack immunity.
            let action = if action == Action::DefenseSkill {
                Action::Skill
            } else {
                action
            };
            work.ctx.push_action_context(action, card, me);
        }
        self.walk_text(
            game,
            hero,
            card,
            &steps,
            0,
            &mut work,
            &mut spells_out,
            None,
        )
        .ok()
    }

    /// `_walk_text`. `reach`: went through a "you may move", which walks up to this distance.
    #[allow(clippy::too_many_arguments)] // Python's arguments
    fn walk_text(
        &mut self,
        game: &Game,
        hero: u8,
        card: CardId,
        steps: &[Frame],
        start: usize,
        work: &mut State,
        spells_out: &mut Option<&mut Vec<CardId>>,
        mut reach: Option<i32>,
    ) -> Walk {
        for (i, frame) in steps.iter().enumerate().skip(start) {
            if frame.should_skip(&work.ctx) {
                continue;
            }
            match &frame.step {
                // They only write to the context.
                Step::SetContextFlag { .. }
                | Step::CheckContextCondition { .. }
                | Step::Count(_) => {
                    work.ctx = resolve_alone(game, work, frame).state.ctx;
                    continue;
                }
                Step::AttackSequence(a) => {
                    if a.target_id_key.is_some() {
                        return Ok(true); // the target came from an earlier choice
                    }
                    return Ok(!self
                        .step_attack_targets(game, work, hero, card, a, reach.unwrap_or(0))
                        .is_empty());
                }
                _ => {}
            }
            if reach.is_some() {
                return Ok(true); // after the move comes something that is not an attack
            }
            if let Step::Select(s) = &frame.step {
                let labelled = s.number_options.iter().any(|n| !n.1.is_empty());
                if s.target == TargetType::Number && labelled && !s.number_options.is_empty() {
                    self.covered(|c| {
                        c.hit(format!("numbered_modes:{}", game.cards[card as usize].id))
                    });
                    for &(n, _) in s.number_options.iter() {
                        let mut branch = work.clone();
                        branch.ctx.set(s.output_key, Val::Int(n));
                        if self.walk_text(
                            game,
                            hero,
                            card,
                            steps,
                            i + 1,
                            &mut branch,
                            spells_out,
                            None,
                        )? {
                            return Ok(true);
                        }
                    }
                    return Ok(false);
                }
                if s.target == TargetType::Hex
                    && frame.base.optional
                    && let Some(bound) = range_bound(&s.filters)
                {
                    // "You may move": it never closes the text; it only matters how far it reaches
                    // (bounded by the range rule, without listing the board).
                    reach = Some(bound);
                    continue;
                }
            }
            if matches!(frame.step, Step::Select(_) | Step::MultiSelect(_)) {
                let tried = resolve_alone(game, work, frame);
                if tried.result.abort {
                    return Ok(false);
                }
                let options: Vec<Sel> = tried.offered().to_vec();
                let asked = tried.result.asked && !options.is_empty();
                // What the step wrote to the context holds for the following ones.
                work.ctx = tried.state.ctx;
                if !asked {
                    continue; // nothing to choose and optional, or chosen alone
                }
                if let Step::Select(s) = &frame.step {
                    if matches!(s.target, TargetType::Unit | TargetType::UnitOrToken) {
                        // Goes on with each choice: what comes after may need it (Phantasmal
                        // Warrior: an Illusion in range, then a tile next to an enemy
                        // hero that it reaches).
                        for option in options {
                            let Sel::Entity(e) = option else { continue };
                            let mut branch = work.clone();
                            branch.ctx.set(s.output_key, Val::Entity(e));
                            if self.walk_text(
                                game,
                                hero,
                                card,
                                steps,
                                i + 1,
                                &mut branch,
                                spells_out,
                                reach,
                            )? {
                                return Ok(true);
                            }
                        }
                        return Ok(false);
                    }
                    if s.target != TargetType::Hex {
                        return Ok(true);
                    }
                } else {
                    return Ok(true);
                }
                // A tile choice: the reach of what comes after is up to the farthest tile.
                let mut farthest = 0;
                for p in hero_positions(game, work, hero) {
                    for option in &options {
                        let Sel::Hex(h) = option else { continue };
                        let d = topology::distance(game, work, hex(game, p), *h, &[]);
                        if d == topology::INF {
                            return Err(Raised); // `int(inf)`
                        }
                        farthest = farthest.max(d);
                    }
                }
                reach = Some(farthest);
                continue;
            }
            match &frame.step {
                Step::CastSpell(c) => {
                    let castable = self.castable_spells(game, work, hero, &c.allowed);
                    if let Some(out) = spells_out.as_mut() {
                        out.extend(castable.iter().copied());
                    }
                    self.covered(|c| c.hit("castable_spells"));
                    return Ok(!castable.is_empty());
                }
                Step::PerformPrimaryAction { card_key, .. } => {
                    let Some(performed) = hero_card(work, hero, work.ctx.get(*card_key)) else {
                        continue; // no card to execute: does nothing
                    };
                    self.covered(|c| {
                        c.hit(format!("perform_primary:{}", game.cards[card as usize].id))
                    });
                    let action = rules::current_primary(game, work, performed);
                    if action == Some(Action::Attack) {
                        // With no target, only the Clear in its place (when there is something to clear).
                        let me = work.hero_entity(hero);
                        let range = compute_card_stats(game, work, me, performed).range;
                        let targets =
                            self.legal_attack_targets(game, work, hero, performed, range, true);
                        return Ok(!targets.is_empty()
                            || goa2::engine::steps::cards::replacement_action(
                                game,
                                work,
                                hero,
                                performed,
                                Action::Attack,
                            )
                            .is_some());
                    }
                    if action != Some(Action::Skill) {
                        return Ok(true);
                    }
                    let work_ref: &State = work;
                    return Ok(self.text_open(game, work_ref, hero, performed, None) != Some(false));
                }
                _ => {}
            }
            // In an attack the attack is the point: keeps reading up to it.
            if rules::current_primary(game, work, card) == Some(Action::Attack) {
                continue;
            }
            return Ok(true); // a skill that changes the game does something
        }
        // Read to the end: a skill in which every step came out off ("if you are next
        // to terrain", "if enraged") does nothing here. Tigerclaw's Blend Into Shadows far
        // from terrain was played as a skill in 141 of 310 times.
        if reach.is_some()
            || !matches!(
                rules::current_primary(game, work, card),
                Some(Action::Skill | Action::DefenseSkill)
            )
        {
            return Ok(true);
        }
        Ok(self.enemies_may_open(game, work, hero, card))
    }

    /// `_pick_closes_the_text`, at action time: does choosing `picked` leave the rest of the card with nothing to
    /// do (a mandatory step with nothing to choose)? Read over copies of the steps waiting
    /// under the one that asks, as planning reads the whole text (`walk_text`). An engine
    /// error keeps the simple score: it never brings down.
    pub(crate) fn pick_closes_the_text(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        picked: EntityId,
    ) -> bool {
        let Some((top, below)) = st.stack.split_last() else {
            return false;
        };
        let key = match &top.step {
            Step::Select(s) => s.output_key,
            Step::MultiSelect(m) => m.output_key,
            _ => return false,
        };
        let Some(card) = st.performing_card(hero) else {
            return false;
        };
        let rest: Vec<Frame> = below.iter().rev().take(PICK_LOOKAHEAD).cloned().collect();
        let mut work = st.clone();
        work.ctx.set(key, Val::Entity(picked));
        matches!(
            self.walk_text(game, hero, card, &rest, 0, &mut work, &mut None, None),
            Ok(false)
        )
    }

    /// `_step_attack_targets`: the targets of an attack in the text, from where the hero is or, after
    /// a move of up to `reach`, more or less within its reach (then the attack's extra rules,
    /// which measure from the hero, are not read).
    fn step_attack_targets(
        &self,
        game: &Game,
        work: &State,
        hero: u8,
        card: CardId,
        step: &goa2::engine::combat::AttackSequence,
        reach: i32,
    ) -> Vec<(EntityId, EntityId)> {
        let mut legal = self.range_attack_targets(game, work, hero, card, step.range + reach);
        if reach != 0 || step.target_filters.is_empty() {
            return legal;
        }
        legal.retain(|&(_, target)| {
            Filter::all_pass(&step.target_filters, game, work, Cand::Entity(target))
        });
        legal
    }

    /// `_castable_spells`: the prepared spells that a school card can cast and that have
    /// something to do here (the engine does not offer the spell whose first choice is empty).
    fn castable_spells(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        allowed: &[CardId],
    ) -> Vec<CardId> {
        let Some(owner) = game.spellbook_owner() else {
            return Vec::new();
        };
        let prepared: Vec<CardId> = spells::prepared(game, st, owner)
            .into_iter()
            .filter(|c| allowed.contains(c))
            .collect();
        let mut out = Vec::new();
        for spell in prepared {
            // Ready in the book, the spell is face down; cast, it is read face up.
            let view = face_up(st, spell);
            if game.cards[spell as usize].id == "wish"
                || self.text_open(game, &view, hero, spell, None) != Some(false)
            {
                out.push(spell);
            }
        }
        out
    }

    /// `_copied_primary_card`: the resolved card whose primary action this text executes (Reload!).
    pub(crate) fn copied_primary_card(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
    ) -> Option<CardId> {
        if !has_effect_id(game, st, card) || self.memos.copies(card) == Some(false) {
            return None;
        }
        let steps = self.card_steps(game, st, hero, card)?;
        let mut flags: Vec<(Key, &Val)> = Vec::new();
        let mut copies: Vec<Key> = Vec::new();
        for frame in &steps {
            match &frame.step {
                Step::SetContextFlag { key, value } => {
                    match flags.iter_mut().find(|(k, _)| k == key) {
                        Some(slot) => slot.1 = value,
                        None => flags.push((*key, value)),
                    }
                }
                Step::PerformPrimaryAction { card_key, .. } => copies.push(*card_key),
                _ => {}
            }
        }
        self.memos.set_copies(card, !copies.is_empty());
        let copied = copies.iter().find_map(|k| {
            let (_, value) = flags.iter().find(|(key, _)| key == k)?;
            match value {
                Val::Card(c) => Some(*c),
                _ => None,
            }
        })?;
        self.covered(|c| c.hit(format!("copied_primary:{}", game.cards[card as usize].id)));
        let hs = &st.heroes[hero as usize];
        hs.played
            .iter()
            .flatten()
            .chain(hs.discard.iter())
            .copied()
            .find(|&c| c == copied)
    }

    /// `_skill_changes_nothing`: a skill text of only automatic steps, none of which
    /// changes the game here, tried one by one on a copy (Razzle's Crowd Control with a single piece does
    /// not remove anyone). Any choice, attack, condition, request or expansion counts as doing
    /// something.
    fn skill_changes_nothing(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
        steps: &[Frame],
    ) -> bool {
        for frame in steps {
            if matches!(frame.step, Step::AttackSequence(_)) || !opens_plainly(frame) {
                return false;
            }
            let mut trial = st.clone();
            as_played(&mut trial, card);
            trial.current_actor = Some(st.hero_entity(hero));
            trial.ctx = Ctx::default();
            let tried = resolve_alone(game, &trial, frame);
            let r = &tried.result;
            if r.asked || !r.new_steps.is_empty() || r.abort {
                return false;
            }
            if game_fields_differ(&tried.state, st) {
                return false;
            }
        }
        self.covered(|c| c.hit("skill_changes_nothing"));
        true
    }

    /// `_enemies_may_open`: a skill whose condition depends on enemy heroes may open up to the
    /// hero's turn, so the reading of now does not close it.
    fn enemies_may_open(&mut self, game: &Game, st: &State, hero: u8, card: CardId) -> bool {
        match enemy_condition_skill(&game.cards[card as usize].id) {
            None => false,
            Some(Own::Always) => {
                self.covered(|c| {
                    c.hit(format!(
                        "enemies_may_open:always:{}",
                        game.cards[card as usize].id
                    ))
                });
                true
            }
            Some(Own::Enraged) => {
                let open = effects::is_enraged(game, st, hero);
                self.covered(|c| {
                    c.hit(format!(
                        "enemies_may_open:enraged:{}:{open}",
                        game.cards[card as usize].id
                    ))
                });
                open
            }
            Some(Own::Rune) => {
                let open = effects::turn_rune_active(game, st, card);
                self.covered(|c| {
                    c.hit(format!(
                        "enemies_may_open:rune:{}:{open}",
                        game.cards[card as usize].id
                    ))
                });
                open
            }
        }
    }
}

/// `_hero_card`: the hero's card, resolved, discarded or in hand, with this id.
fn hero_card(st: &State, hero: u8, id: Option<&Val>) -> Option<CardId> {
    let Some(&Val::Card(c)) = id else {
        return None;
    };
    let hs = &st.heroes[hero as usize];
    hs.played
        .iter()
        .flatten()
        .chain(hs.discard.iter())
        .chain(hs.hand.iter())
        .any(|&x| x == c)
        .then_some(c)
}

/// The reading of a card's text is "what happens if it is played": on the copy, the card is the turn's card
/// (`Unresolved`), not in the hand. An effect bound to a card in the hand does not start
/// (`engine::active::create_effect`), and the reading has to see the effect that playing the card creates.
pub(crate) fn as_played(trial: &mut State, card: CardId) {
    trial.cards[card as usize].set_state(CardState::Unresolved);
}

/// What a skill step may change (`_GAME_FIELDS`): where the units are, the effects,
/// the markers, the tokens and the teams. Comparing the rest (stack, context, request) is just
/// bookkeeping.
fn game_fields_differ(after: &State, before: &State) -> bool {
    after.pos != before.pos
        || after.markers != before.markers
        || after.minions != before.minions
        || after.heroes[..] != before.heroes[..]
        || after.active_effects.len() != before.active_effects.len()
        || (!after.active_effects.is_empty()
            && format!("{:?}", after.active_effects) != format!("{:?}", before.active_effects))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Python's `_ENEMY_CONDITION_SKILLS` (`heuristic_agent.py`), transcribed separately: the
    /// fixed lists by id are what the recorded games only partly cover (the check sees 9 of the 22).
    const EXPECTED: [(&str, u8); 22] = [
        ("death_seeker", 0),
        ("death_trap", 0),
        ("dark_ritual", 0),
        ("darker_ritual", 0),
        ("darkest_ritual", 0),
        ("necromancy", 0),
        ("necromastery", 0),
        ("make_a_stand", 0),
        ("hold_ground", 0),
        ("battle_ready", 0),
        ("close_support", 0),
        ("covering_fire", 0),
        ("decoy", 0),
        ("true_grit", 0),
        ("die_hard", 0),
        ("devoted_followers", 0),
        ("time_capsule", 0),
        ("sniff_out", 1),
        ("eyes_on_the_prey", 1),
        ("apex_predator", 1),
        ("runetrap", 2),
        ("runebomb", 2),
    ];

    #[test]
    fn the_enemy_condition_skills_are_the_pythons_and_name_real_cards() {
        let heroes = goa2::data::heroes().expect("heroes");
        let mut ids: Vec<&str> = Vec::new();
        for h in &heroes {
            let cards = h
                .deck
                .iter()
                .chain(&h.spells)
                .chain(h.ultimate_card.as_ref());
            ids.extend(cards.map(|c| c.id.as_str()));
        }
        for (id, kind) in EXPECTED {
            assert!(ids.contains(&id), "{id} is not a card in the data");
            let got = match enemy_condition_skill(id) {
                Some(Own::Always) => 0,
                Some(Own::Enraged) => 1,
                Some(Own::Rune) => 2,
                None => panic!("{id} is missing from the list"),
            };
            assert_eq!(got, kind, "{id}");
        }
        // No card more than Python's.
        let extra: Vec<&&str> = ids
            .iter()
            .filter(|id| enemy_condition_skill(id).is_some())
            .filter(|id| !EXPECTED.iter().any(|(e, _)| e == *id))
            .collect();
        assert!(extra.is_empty(), "cards outside Python's list: {extra:?}");
    }
}
