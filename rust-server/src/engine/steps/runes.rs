//! Snorri's rune steps. Reference: `PlaceRunesStep` (`engine/steps/markers.py`) and
//! `ChooseRuneStep` (`engine/steps/selection.py`).

use crate::data::{Color, Rune};
use crate::domain::state::State;
use crate::domain::wire::{EventType, GameEvent, Meta, Prompt, V};
use crate::engine::context::{Key, Val};
use crate::engine::{Base, Player, ReqKind, Request, Sel, StepResult};

/// `PlaceRunesStep` (Inscribe the Runes): one rune at a time, for up to 3 questions
/// in a row (the fourth is left over and placed by itself). Only when all 4 are placed is the hero's `rune_slots`
/// swapped, whole, and `RUNES_PLACED` comes out. The progress lives in `placed` (a step field,
/// as in Python), in the order they were chosen: the first is turn 1.
///
/// An answer that is not a rune, or a rune already placed, asks again.
pub fn place_runes(
    hero: u8,
    placed: &mut [Option<Rune>; 4],
    base: &mut Base,
    st: &mut State,
) -> StepResult {
    let count = |p: &[Option<Rune>; 4]| p.iter().flatten().count();
    if let Some(Sel::Rune(r)) = base.pending.take()
        && !placed.contains(&Some(r))
    {
        placed[count(placed)] = Some(r);
    }
    let remaining: Vec<Rune> = Rune::ALL
        .into_iter()
        .filter(|r| !placed.contains(&Some(*r)))
        .collect();
    if let [last] = remaining[..] {
        placed[count(placed)] = Some(last);
    }
    if let [Some(a), Some(b), Some(c), Some(d)] = *placed {
        let slots = [a, b, c, d];
        st.heroes[hero as usize].rune_slots = Some(slots);
        let entity = st.hero_entity(hero);
        st.emit(|| {
            GameEvent::new(EventType::RunesPlaced)
                .actor(entity)
                .meta("rune_slots", Meta::Runes(slots))
        });
        return StepResult::done();
    }
    let slot = count(placed) as i32 + 1;
    st.ask(Request::new(
        ReqKind::SelectOption,
        Player::Hero(hero),
        Prompt::with("Place a rune below turn slot {}", &[V::Int(slot)]),
        remaining.into_iter().map(Sel::Rune).collect(),
    ))
}

/// `ChooseRuneStep`: whoever acts chooses a rune among those given (with a single one, it is chosen without
/// asking). `matching` says whether the chosen one meets the action's condition (Oath of Perseverance:
/// `matches_key` is `True` or `None`); `colors` stores in `color_key` the chosen rune's color
/// (Runebomb: the color the victim discards).
#[derive(Clone, Debug)]
pub struct ChooseRune {
    pub output_key: Key,
    pub options: Vec<Rune>,
    pub prompt: &'static str,
    pub matching: Vec<Rune>,
    pub matches_key: Option<Key>,
    pub colors: Vec<(Rune, Color)>,
    pub color_key: Option<Key>,
}

impl ChooseRune {
    /// `ChooseRuneStep(output_key, options, prompt)`, with no condition nor color.
    pub fn new(output_key: Key, options: Vec<Rune>, prompt: &'static str) -> ChooseRune {
        ChooseRune {
            output_key,
            options,
            prompt,
            matching: Vec::new(),
            matches_key: None,
            colors: Vec::new(),
            color_key: None,
        }
    }

    fn select(&self, rune: Rune, st: &mut State) {
        st.ctx.set(self.output_key, Val::Rune(rune));
        if let Some(key) = self.matches_key {
            let matches = self.matching.contains(&rune);
            st.ctx
                .set(key, if matches { Val::Bool(true) } else { Val::None });
        }
        if let Some(key) = self.color_key
            && let Some((_, color)) = self.colors.iter().find(|(r, _)| *r == rune)
        {
            st.ctx.set(key, Val::Color(*color));
        }
    }

    pub fn resolve(&self, base: &mut Base, st: &mut State) -> StepResult {
        if let Some(Sel::Rune(r)) = base.pending.take()
            && self.options.contains(&r)
        {
            self.select(r, st);
            return StepResult::done();
        }
        if let [only] = self.options[..] {
            self.select(only, st);
            return StepResult::done();
        }
        let Some(player) = st.actor_hero() else {
            return StepResult::done();
        };
        st.ask(Request::new(
            ReqKind::SelectOption,
            Player::Hero(player),
            Prompt::new(self.prompt),
            self.options.iter().copied().map(Sel::Rune).collect(),
        ))
    }
}
