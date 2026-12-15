//! Gydion's spellbook steps. Reference: `goa2/engine/steps/spells.py` and
//! `RestoreSpentLifeCounterStep` (`steps/combat.py`).
//!
//! Only one hero in the game has spells (the book's owner, `Game::spellbook_owner`); the caster may
//! be another (NebKher's Mind Grip copies a Gydion card). A spell is in the book
//! (`SPELLBOOK`, face down, only the owner sees it) or outside it (`OUTSIDE_SPELLBOOK`, face
//! up, spent). Everything here is rare and lives off the hot path.

use crate::data::{Action, CardState};
use crate::domain::state::{CardId, Game, State};
use crate::domain::wire::{EventType, GameEvent, Meta, Prompt, V};
use crate::engine::combat::{Victory, Winner};
use crate::engine::context::{Key, Val};
use crate::engine::steps::Step;
use crate::engine::steps::cards::{CardSource, PerformCardAction};
use crate::engine::{
    Base, Choice, Disabled, DisabledReason, Frame, OptionInfo, Player, ReqKind, Request, Sel,
    StepResult, probe,
};

impl Game {
    /// `get_spellbook_owner`: the hero in the game who has spells, if any.
    pub fn spellbook_owner(&self) -> Option<u8> {
        self.heroes
            .iter()
            .position(|h| !h.spells.is_empty())
            .map(|h| h as u8)
    }
}

/// `hero.spellbook`: the prepared spells (in the book), in the order of the hero's cards.
pub fn prepared(game: &Game, st: &State, owner: u8) -> Vec<CardId> {
    game.heroes[owner as usize]
        .spells
        .clone()
        .filter(|&c| st.cards[c as usize].state == CardState::Spellbook)
        .collect()
}

/// `PerformCardActionStep(card_key="cast_spell_id", card_owner_key="spell_owner_id",
/// hero_id=caster, suppress_after_resolve_card=True)`: the cast spell's action.
fn perform_cast_spell(caster: u8) -> Frame {
    Step::PerformCardAction(Box::new(PerformCardAction {
        card: CardSource::Key(Key::CastSpellId),
        card_owner_key: Key::SpellOwnerId,
        performer: caster,
        token_type_override: None,
        skip_markers: false,
        suppress_after_resolve_card: true,
    }))
    .into()
}

/// `_revealed_spell_options`: whoever chooses sees the prepared spells even if they are not theirs
/// (NebKher copying a Gydion card that casts or removes spells). The text is the name.
fn spell_request(
    caster: u8,
    prompt: Prompt,
    eligible: &[CardId],
    can_skip: bool,
    disabled: Vec<Disabled>,
    st: &mut State,
) -> StepResult {
    let request = Request::new(
        ReqKind::SelectCard,
        Player::Hero(caster),
        prompt,
        eligible.iter().map(|&c| Sel::Card(c)).collect(),
    )
    .skippable(can_skip)
    .disabled(disabled)
    .live(st, |r| {
        r.info(eligible.iter().map(|&c| {
            // `_revealed_spell_options`: the prepared spell is shown to whoever chooses, even
            // when it is not theirs; the mark warns that the reveal is on purpose (the bot's
            // translator only accepts a hidden card with it). It does not go to the frontend: the `SELECT_CARD`
            // only carries the ids.
            OptionInfo::new(Prompt::with("{}", &[V::CardName(c)]))
                .meta("revealed_to_chooser", V::Bool(true))
        }))
    });
    st.ask(request)
}

/// `_spell_does_more`: casting a spell just to hold or clear wastes it.
fn spell_does_more(request: &Request) -> bool {
    request.kind != ReqKind::ChooseAction
        || request
            .options
            .iter()
            .any(|o| !matches!(o, Sel::Action(Action::Hold | Action::Clear)))
}

/// `CastSpellStep`: spends a prepared spell of the allowed ones and does its action.
#[derive(Clone, Debug)]
pub struct CastSpell {
    /// `allowed_spell_ids`, as cards of the book's owner.
    pub allowed: Vec<CardId>,
    /// `caster_id`: who casts and chooses.
    pub caster: u8,
}

impl CastSpell {
    pub fn resolve(&self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        let Some(owner) = game.spellbook_owner() else {
            return StepResult::done();
        };
        let mut eligible: Vec<CardId> = prepared(game, st, owner)
            .into_iter()
            .filter(|c| self.allowed.contains(c))
            .collect();
        if eligible.is_empty() {
            // No allowed spell prepared (Gydion's first round): nothing to choose,
            // so the rehearsal does not offer the action. Only the narrow offer.
            return StepResult::abort_if(st.probe_depth > 0);
        }
        let pending = base.pending.take();
        let mut disabled = Vec::new();
        if pending.is_none() && st.probe_depth <= 1 && probe::narrows(game, st, self.caster) {
            // Offer filter: a spell whose first mandatory choice has nothing to choose (an attack with
            // no target) is not offered (`goa2.engine.probe`). With none castable, a rehearsal says the
            // action cannot be done, and a real question keeps production's full list. A human seat
            // (`probe::marks`) keeps the whole list and sees those spells disabled.
            let frame = Frame {
                base: base.clone(),
                step: Step::CastSpell(Box::new(self.clone())),
            };
            let castable = |st: &State| -> Vec<CardId> {
                eligible
                    .iter()
                    .copied()
                    .filter(|&c| {
                        probe::choice_does_something_asking(
                            game,
                            st,
                            &frame,
                            Sel::Card(c),
                            None,
                            Some(spell_does_more),
                        )
                    })
                    .collect()
            };
            if probe::marks(game, st, self.caster) {
                let castable = probe::marking(st, castable);
                let dead = eligible
                    .iter()
                    .filter(|c| !castable.contains(c))
                    .map(|&c| Disabled {
                        option: Sel::Card(c),
                        reason: DisabledReason::NoValidTarget,
                    })
                    .collect();
                disabled = probe::marks_of(eligible.len(), dead);
            } else {
                let castable = castable(st);
                if castable.is_empty() && st.probe_depth > 0 {
                    return StepResult::abort();
                }
                if !castable.is_empty() {
                    eligible = castable;
                }
            }
        }
        let selected = match pending {
            Some(Sel::Card(c)) if eligible.contains(&c) => c,
            _ => {
                return spell_request(
                    self.caster,
                    Prompt::new("Choose a prepared spell to cast"),
                    &eligible,
                    false,
                    disabled,
                    st,
                );
            }
        };
        let inst = &mut st.cards[selected as usize];
        inst.set_state(CardState::OutsideSpellbook);
        inst.facedown = false;
        let owner_entity = st.hero_entity(owner);
        st.ctx.set(Key::SpellOwnerId, Val::Entity(owner_entity));
        st.ctx.set(Key::CastSpellId, Val::Card(selected));
        let performed: Frame = if game.cards[selected as usize].id == "wish" {
            Step::WishSequence {
                caster: self.caster,
                started: false,
                required: 3,
                perform_wish_action: true,
            }
            .into()
        } else {
            perform_cast_spell(self.caster)
        };
        let caster_entity = st.hero_entity(self.caster);
        let caster = self.caster;
        st.emit(|| {
            GameEvent::new(EventType::SpellCast)
                .actor(caster_entity)
                .meta("spell_id", V::Card(selected))
                .meta("owner_id", V::Hero(owner))
                .meta("caster_id", V::Hero(caster))
        });
        StepResult::then(vec![performed])
    }
}

/// `WishSequenceStep`: counts the cast Wish, resolves another prepared spell and only then checks the
/// victory (the third Wish). It is an action abort boundary (`Step::is_abort_boundary`): the chosen
/// spell resolves (or fails) before the check, and a mandatory failure inside it ends the
/// nested spell, not this check.
pub fn wish_sequence(
    caster: u8,
    started: &mut bool,
    required: u8,
    perform_wish_action: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let me = st.hero_entity(caster);
    if !*started {
        *started = true;
        let count = {
            let hero = &mut st.heroes[caster as usize];
            hero.wish_cast_count = hero.wish_cast_count.saturating_add(1);
            hero.wish_cast_count
        };
        let nested: Frame = if perform_wish_action {
            st.ctx.set(Key::WishCastCountedCaster, Val::Entity(me));
            perform_cast_spell(caster)
        } else {
            let allowed = game
                .spellbook_owner()
                .map(|owner| {
                    prepared(game, st, owner)
                        .into_iter()
                        .filter(|&c| game.cards[c as usize].id != "wish")
                        .collect()
                })
                .unwrap_or_default();
            Step::CastSpell(Box::new(CastSpell { allowed, caster })).into()
        };
        st.emit(|| {
            GameEvent::new(EventType::WishCastCountChanged)
                .actor(me)
                .meta("count", i32::from(count))
                .meta("required", i32::from(required))
        });
        return StepResult {
            unfinished: true,
            new_steps: vec![nested],
            ..Default::default()
        };
    }
    if matches!(st.ctx.get(Key::WishCastCountedCaster), Some(Val::Entity(e)) if *e == me) {
        st.ctx.remove(Key::WishCastCountedCaster);
    }
    if st.heroes[caster as usize].wish_cast_count >= required {
        return StepResult::then(vec![
            Step::TriggerGameOver {
                winner: Winner::Team(game.heroes[caster as usize].team),
                condition: Victory::Wish,
            }
            .into(),
        ]);
    }
    StepResult::done()
}

/// `PrepareSpellbookStep`: every spent spell goes back, face down, to the owner's book, and its
/// effects end.
pub fn prepare_spellbook(game: &Game, st: &mut State) -> StepResult {
    let Some(owner) = game.spellbook_owner() else {
        return StepResult::done();
    };
    let mut returned: Vec<CardId> = game.heroes[owner as usize]
        .spells
        .clone()
        .filter(|&c| st.cards[c as usize].state == CardState::OutsideSpellbook)
        .collect();
    returned.sort_by(|&a, &b| game.cards[a as usize].id.cmp(&game.cards[b as usize].id));
    for &c in &returned {
        crate::engine::active::expire_by_card(st, c);
        let inst = &mut st.cards[c as usize];
        inst.set_state(CardState::Spellbook);
        inst.facedown = true;
    }
    let owner_entity = st.hero_entity(owner);
    let actor = st.current_actor.unwrap_or(owner_entity);
    let in_book = prepared(game, st, owner).len() as i32;
    st.emit(|| {
        GameEvent::new(EventType::SpellbookPrepared)
            .actor(actor)
            .meta(
                "returned_spell_ids",
                Meta::List(returned.iter().map(|&c| V::Card(c)).collect()),
            )
            .meta("spellbook_count", in_book)
    });
    StepResult::done()
}

/// `RemovePreparedSpellsStep` (Find Familiar): reveals and removes up to `max` prepared spells from the
/// book, one by one (may stop). Removing is not casting: it does not do the action and does not emit `SPELL_CAST`.
pub fn remove_prepared_spells(
    caster: u8,
    max: u8,
    removed: &mut Vec<CardId>,
    base: &mut Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(owner) = game.spellbook_owner() else {
        return StepResult::done();
    };
    if removed.len() >= usize::from(max) {
        return StepResult::done();
    }
    let mut eligible: Vec<CardId> = prepared(game, st, owner)
        .into_iter()
        .filter(|c| !removed.contains(c))
        .collect();
    if eligible.is_empty() {
        return StepResult::done();
    }
    let prompt = |removed: &[CardId]| {
        Prompt::with(
            "Find Familiar: remove up to three other prepared spells ({}/{})",
            &[V::Int(removed.len() as i32), V::Int(i32::from(max))],
        )
    };
    if let Some(answer) = base.pending.take() {
        if answer == Sel::Choice(Choice::Skip) {
            return StepResult::done();
        }
        let selected = match answer {
            Sel::Card(c) if eligible.contains(&c) => c,
            _ => return spell_request(caster, prompt(removed), &eligible, true, Vec::new(), st),
        };
        let inst = &mut st.cards[selected as usize];
        inst.set_state(CardState::OutsideSpellbook);
        inst.facedown = false;
        removed.push(selected);
        let caster_entity = st.hero_entity(caster);
        st.emit(|| {
            GameEvent::new(EventType::SpellRemovedFromSpellbook)
                .actor(caster_entity)
                .meta("spell_id", V::Card(selected))
                .meta("owner_id", V::Hero(owner))
                .meta("caster_id", V::Hero(caster))
        });
        if removed.len() >= usize::from(max) {
            return StepResult::done();
        }
        eligible = prepared(game, st, owner);
        if eligible.is_empty() {
            return StepResult::done();
        }
    }
    spell_request(caster, prompt(removed), &eligible, true, Vec::new(), st)
}
