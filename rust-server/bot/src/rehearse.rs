//! The rule of thumb's rehearsals: play an option on a copy of the state and read what it did.
//!
//! Reference: `heuristic_agent.py` (`_option_trials`, `_play_out`, `_rehearse_defense`,
//! `_rehearsed_defense`, `_upgrade_trial`, `_piece_choice_score`).
//!
//! Python plays the rehearsal in a `GameSession` over `clone_state`, with `stop_before_step` to
//! stop where the action ends (`FinalizeHeroTurnStep`) or where the combat resolves
//! (`ResolveCombatStep`). Here it is `State::clone`, `submit_input` and `process_stack_until`; the events
//! (`UNIT_DEFEATED`) are data that the rehearsal reads (`Events::on`), and no rehearsal writes to the live
//! state: the state arrives by reference. The agent inside the rehearsal is a new
//! `HeuristicAgent(seed=0)`, which here is the same `Thumb` with the configuration swapped and the generator a copy of the
//! freshly seeded generator; `Thumb::depth` says it is a rehearsal (nothing it reads is recorded).

use crate::agent::Answer;
use crate::answer::{Foes, Scene, max_or, minion_advantage, threats_of, unit_id_score};
use crate::driver::{Limits, play};
use crate::style::Style;
use crate::thumb::{Config, Thumb, hero_positions};
use goa2::domain::board::{MinionType, Team, TileId};
use goa2::domain::state::{CardId, EntityId, EntityKind, Game, State};
use goa2::domain::wire::{EventType, Events};
use goa2::effects::compute_card_stats;
use goa2::engine::context::{Key, Val};
use goa2::engine::steps::Step;
use goa2::engine::{
    Choice, Frame, Halt, ReqKind, Sel, process_stack, process_stack_until, submit_input,
};
use goa2::py::PyRandom;

/// `_PLAY_OUT_STEPS`: the action of a rehearsed option rarely asks more than a few questions.
const PLAY_OUT_STEPS: u32 = 30;
// `_TRIAL_ZONE_SCALE` is `Style::trial_zone_scale` (20): a zone closer to the fight (10 position
// points) is worth half a life, more or less an ordinary minion with its coins: a mode that defeats
// something now still beats one that only changes place (Gydion's Magic Missile over Expeditious
// Retreat).

/// `_action_over`: the rehearsal stops where the action ends; the end of the turn (the wave, the next hero) is not
/// what the option did, and it cost most of the time.
fn action_over(_: &State, top: &Frame) -> bool {
    matches!(top.step, Step::FinalizeHeroTurn { .. })
}

/// `_at_combat`.
fn at_combat(_: &State, top: &Frame) -> bool {
    matches!(top.step, Step::ResolveCombat { .. })
}

/// The answer from inside the rehearsal as the engine receives it.
fn selection(answer: Answer) -> Sel {
    match answer {
        Answer::Sel(sel) => sel,
        Answer::Skip => Sel::Choice(Choice::Skip),
        Answer::Upgrade { card, .. } => Sel::Card(card),
    }
}

impl Thumb {
    /// Runs `body` as the agent inside a rehearsal: given configuration, nothing recorded. The
    /// outside configuration comes back, whatever happens inside.
    fn inside<R>(&mut self, config: Config, body: impl FnOnce(&mut Thumb) -> R) -> R {
        let outer = std::mem::replace(&mut self.config, config);
        self.depth += 1;
        let out = body(self);
        self.depth -= 1;
        self.config = outer;
        out
    }

    /// The inside agent's answer to `trial`'s open request.
    fn inner_answer(&mut self, rng: &mut PyRandom, game: &Game, trial: &State) -> Option<Sel> {
        let req = trial.request.as_ref()?;
        self.choose_input(rng, game, trial, req, None)
            .map(selection)
    }

    // --- the options of a rehearsed request --------------------------------------------------------

    /// `_option_trials`: each option played on a copy until the hero's action ends (their choices
    /// from there on by the rule of thumb, which does not rehearse options), scored by what the action did, in the
    /// search's material units: lives, coins, minions defeated (not the ones the wave
    /// push takes off the board, which the material read as a loss: defeating the last enemy minion
    /// was worth less than walking), plus how much closer to the fight the hero got. Rapid Redeployment's "defeat an
    /// adjacent minion" beats "walk and place the Turret"; between two modes
    /// that only prepare something, a tie (05/12).
    pub(crate) fn option_trials(&mut self, sc: &mut Scene<'_>, i: usize) -> f64 {
        if sc.trials.is_none() {
            let scores = self.trials_for(sc);
            sc.trials = Some(scores);
        }
        sc.trials.as_ref().map_or(0.0, |t| t[i])
    }

    fn trials_for(&mut self, sc: &Scene<'_>) -> Vec<f64> {
        let (game, st, req) = (sc.game, sc.st, sc.req);
        let none = vec![0.0; req.options.len()];
        let Some(hero) = sc.player() else {
            return none;
        };
        if matches!(
            st.ctx.some(Key::CurrentActionType),
            Some(Val::Action(goa2::data::Action::Attack))
        ) && matches!(
            crate::answer::asking_step(st),
            Some(Step::ChooseActingPiece { .. })
        ) {
            // An attack is read on the board: with no target, it does nothing of any piece, and rehearsing each
            // one on a copy only costs time.
            self.covered(|c| c.hit("answer:trials:piece_choice"));
            return req
                .options
                .iter()
                .map(|&o| self.piece_choice_score(game, st, o, hero))
                .collect();
        }
        self.covered(|c| c.hit(format!("answer:trials:play_out:{}", req.kind.name())));
        req.options
            .iter()
            .map(|&o| self.play_out(game, st, o, hero))
            .collect()
    }

    /// `_piece_choice_score`: which of Razzle's pieces attacks: the best target it hits (0 with
    /// none). Drawn, 18 of 38 multi-piece attacks went to a piece with nothing to hit
    /// (sweep of 05/12). The other actions are rehearsed on a copy (`option_trials`).
    fn piece_choice_score(&mut self, game: &Game, st: &State, option: Sel, hero: u8) -> f64 {
        let Some(card) = st.heroes[hero as usize].current else {
            return 0.0;
        };
        let primary = goa2::engine::rules::current_primary(game, st, card)
            == Some(goa2::data::Action::Attack);
        let reach = compute_card_stats(game, st, st.hero_entity(hero), card).range;
        let team = game.heroes[hero as usize].team;
        let style = *self.style_of(hero);
        let pairs = self.legal_attack_targets(game, st, hero, card, reach, primary);
        max_or(
            pairs
                .into_iter()
                .filter(|&(source, _)| Sel::Entity(source) == option)
                .map(|(_, target)| unit_id_score(game, st, target, team, &style)),
            0.0,
        )
    }

    /// `_play_out`: the option played on a copy, scored by what the action changed.
    fn play_out(&mut self, game: &Game, st: &State, option: Sel, hero: u8) -> f64 {
        let team = game.heroes[hero as usize].team;
        let style = *self.style_of(hero);
        let threats = threats_of(game, st, hero);
        let enemies = Foes::new(game, st, team, &style, &self.flanks, Some(hero));
        let position_of = |this: &Thumb, spots: &[TileId]| -> Vec<f64> {
            spots
                .iter()
                .map(|&p| {
                    this.position_score(game, st, p, &enemies, &threats, &style)
                        .unwrap_or(0.0)
                })
                .collect()
        };
        let start = max_or(position_of(self, &hero_positions(game, st, hero)), 0.0);

        let config = Config {
            exact_cards: false,
            card_rules: true,
            try_options: false,
            try_upgrades: false,
            ..self.config
        };
        let mut trial = st.clone();
        trial.in_simulation = true;
        trial.events = Events::on();
        let mut rng = self.pristine.clone();
        let mut defeated: Vec<goa2::domain::state::EntityId> = Vec::new();
        let ran = self.inside(config, |this| {
            submit_input(&mut trial, option).ok()?;
            let mut halt = process_stack_until(game, &mut trial, action_over);
            note_defeats(&mut trial, &mut defeated);
            for _ in 0..PLAY_OUT_STEPS {
                if halt != Halt::Asked
                    || trial.current_actor != st.current_actor
                    || (trial.round, trial.turn) != (st.round, st.turn)
                {
                    break;
                }
                let answer = this.inner_answer(&mut rng, game, &trial)?;
                submit_input(&mut trial, answer).ok()?;
                halt = process_stack_until(game, &mut trial, action_over);
                note_defeats(&mut trial, &mut defeated);
            }
            Some(())
        });
        if ran.is_none() {
            return 0.0; // an engine error leaves the option without a score, never brings down
        }
        // Where the hero finished, against the fight as it was: a wave that the action pushed moves the
        // fight, not the hero.
        let end = max_or(
            position_of(self, &hero_positions(game, &trial, hero)),
            start,
        );
        trial_value(&style, game, st, &trial, team, &defeated, end - start)
    }

    // --- the defense -----------------------------------------------------------------------------

    /// `_rehearsed_defense`: whether each defense card with text blocks this attack, played on a
    /// copy until the combat resolution. Cards without text are left out (`None`).
    pub(crate) fn rehearsed_defense(&mut self, sc: &mut Scene<'_>, i: usize) -> Option<bool> {
        if sc.defense.is_none() {
            let (game, st, req) = (sc.game, sc.st, sc.req);
            let mut out = vec![None; req.options.len()];
            if let Some(hero) = sc.player() {
                for (k, option) in req.options.iter().enumerate() {
                    let Sel::Card(card) = *option else { continue };
                    if !crate::answer::hero_has_card(st, hero, card)
                        || !matches!(
                            goa2::engine::rules::current_primary(game, st, card),
                            Some(goa2::data::Action::Defense | goa2::data::Action::DefenseSkill)
                        )
                    {
                        continue;
                    }
                    out[k] = self.rehearse_defense(game, st, *option, card);
                }
            }
            sc.defense = Some(out);
        }
        sc.defense.as_ref().and_then(|d| d[i])
    }

    /// `_rehearse_defense`: plays the defense card on a copy until the combat, resolves only that step
    /// and reads whether the attack was blocked. `None`: it was not possible to play up to there (an engine error, or
    /// too many questions on the way).
    fn rehearse_defense(
        &mut self,
        game: &Game,
        st: &State,
        option: Sel,
        card: CardId,
    ) -> Option<bool> {
        let config = Config {
            live_hints: false,
            exact_cards: false,
            card_rules: true,
            try_options: false,
            try_upgrades: false,
        };
        let recorded = self.depth == 0;
        let mut trial = st.clone();
        trial.in_simulation = true;
        let mut rng = self.pristine.clone();
        let blocks = self.inside(config, |this| {
            submit_input(&mut trial, option).ok()?;
            let mut halt = process_stack_until(game, &mut trial, at_combat);
            let mut arrived = false;
            for _ in 0..PLAY_OUT_STEPS {
                if trial.stack.last().is_some_and(|top| at_combat(&trial, top)) {
                    arrived = true;
                    break;
                }
                let asked = (halt == Halt::Asked)
                    .then_some(trial.request.as_ref())
                    .flatten()?;
                if asked.kind == ReqKind::SelectCardOrPass {
                    return None;
                }
                let answer = this.inner_answer(&mut rng, game, &trial)?;
                submit_input(&mut trial, answer).ok()?;
                halt = process_stack_until(game, &mut trial, at_combat);
            }
            if !arrived {
                return None;
            }
            let mut frame = trial.stack.pop()?;
            frame.step.resolve(&mut frame.base, game, &mut trial);
            Some(trial.ctx.truthy(Key::BlockSucceeded))
        });
        if recorded && let Some(trace) = self.defense_trace.as_mut() {
            trace.push((card, blocks));
        }
        blocks
    }

    // --- o upgrade ----------------------------------------------------------------------------

    /// `_upgrade_trial`: takes `card` on a copy and plays to the end of the next round, every hero by the
    /// rule of thumb with the same seeds for every option: the lives the hero's team came out
    /// ahead by (those lost by the enemy minus its own).
    pub(crate) fn upgrade_trial(&mut self, game: &Game, st: &State, hero: u8, card: CardId) -> f64 {
        let team = game.heroes[hero as usize].team;
        let enemy = team.other();
        let config = Config {
            exact_cards: false,
            card_rules: true,
            try_options: false,
            try_upgrades: false,
            ..self.config
        };
        // Python's heroes are numbered in table order, with the seed equal to the number.
        let mut inner = Thumb::sharing(game, 0, config, self.memos.clone());
        inner.styles.clone_from(&self.styles);
        inner.depth = self.depth + 1;
        let mut trial = st.clone();
        trial.in_simulation = true;
        let ran = submit_input(&mut trial, Sel::Card(card))
            .ok()
            .and_then(|()| {
                process_stack(game, &mut trial);
                play(
                    game,
                    &mut trial,
                    &mut inner,
                    Limits {
                        max_rounds: Some(2),
                        ..Limits::default()
                    },
                    &mut (),
                )
                .ok()
            });
        if ran.is_none() {
            return 0.0; // an engine error leaves the option without a score, never brings down
        }
        let lives = |s: &State, t: goa2::domain::board::Team| i32::from(s.lives[t.index()]);
        f64::from(
            (lives(&trial, team) - lives(st, team)) - (lives(&trial, enemy) - lives(st, enemy)),
        )
    }
}

/// What an option was worth, from the state before it (`st`) and after it (`trial`): the lives
/// the team gained over the enemy's, the coins, the minions defeated (`defeated`, in `st`'s
/// terms), the minion advantage in the battle zones, and `progress` points of position (10 per zone
/// closer to the fight). Nothing here reads anything but its arguments.
fn trial_value(
    style: &Style,
    game: &Game,
    st: &State,
    trial: &State,
    team: Team,
    defeated: &[EntityId],
    progress: f64,
) -> f64 {
    let enemy = team.other();
    let lives = |s: &State, t: Team| i32::from(s.lives[t.index()]);
    let mut score = style.trial_life
        * f64::from(
            (lives(trial, team) - lives(st, team)) - (lives(trial, enemy) - lives(st, enemy)),
        );
    let gold: i32 = game
        .heroes
        .iter()
        .enumerate()
        .map(|(h, g)| {
            let change = i32::from(trial.heroes[h].gold) - i32::from(st.heroes[h].gold);
            if g.team == team { change } else { -change }
        })
        .sum();
    score += style.trial_gold * f64::from(gold);
    for &unit in defeated {
        // The heroes count by lives, above.
        if let EntityKind::Minion {
            team: minion_team,
            kind,
            ..
        } = st.entities[unit as usize].kind
        {
            let value = if kind == MinionType::Heavy { 4.0 } else { 2.0 };
            score += style.trial_minion * value * if minion_team == enemy { 1.0 } else { -1.0 };
        }
    }
    if style.trial_wave != 0.0 {
        score += style.trial_wave
            * f64::from(minion_advantage(game, trial, team) - minion_advantage(game, st, team));
    }
    score + progress / style.trial_zone_scale
}

/// Stores the units defeated since the last time (the `UNIT_DEFEATED` events), in order.
fn note_defeats(trial: &mut State, defeated: &mut Vec<goa2::domain::state::EntityId>) {
    defeated.extend(
        trial
            .take_events()
            .into_iter()
            .filter(|e| e.event_type == EventType::UnitDefeated)
            .filter_map(|e| e.target_id),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use goa2::domain::state::GameType;

    /// `Style::trial_wave`: an option that leaves the team with more minions in the battle zones
    /// than the other (an enemy minion gone) beats one that only earns a few coins, once the wave
    /// counts; without it the coins win.
    #[test]
    fn the_wave_counts_in_the_trial_when_the_style_says_so() {
        let heroes = goa2::data::heroes().expect("heroes");
        let (game, st) = crate::create(
            &heroes,
            "forgotten_island",
            &["Arien"],
            &["Brogan"],
            GameType::Long,
            1,
        )
        .expect("game");
        let team = game.heroes[0].team;
        let mut minion_down = st.clone();
        let enemy_minion = st.minions[team.other().index()][0];
        minion_down.remove(enemy_minion);
        assert_eq!(minion_advantage(&game, &minion_down, team), 1);
        let mut coins = st.clone();
        coins.heroes[0].gold += 4;
        let value =
            |style: &Style, trial: &State| trial_value(style, &game, &st, trial, team, &[], 0.0);

        let plain = Style::default();
        assert!(value(&plain, &coins) > value(&plain, &minion_down));
        assert_eq!(value(&plain, &minion_down), 0.0);
        let pusher = Style {
            trial_wave: 0.5,
            ..Style::default()
        };
        assert!(value(&pusher, &minion_down) > value(&pusher, &coins));
        assert_eq!(value(&pusher, &minion_down), 0.5);
    }
}
