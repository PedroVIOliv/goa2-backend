//! The steps of `steps/phases.py`: the hero's turn in resolution.

use crate::domain::state::{Game, State};
use crate::domain::wire::{EventType, GameEvent};
use crate::engine::steps::Step;
use crate::engine::{Frame, StepResult};

pub fn turn_steps(game: &Game, st: &State, hero: u8, flip_after: bool) -> Vec<Frame> {
    let mut steps: Vec<Frame> = Vec::new();
    if !st.has_board_presence(game, hero) {
        steps.push(Step::RespawnHero { hero }.into());
    }
    steps.push(Step::ResolveCard { hero }.into());
    steps.push(Step::ConfirmResolution { hero }.into());
    if flip_after {
        steps.push(Step::FlipTieBreakerCoin.into());
    }
    steps.push(Step::FinalizeHeroTurn { hero }.into());
    steps
}

/// `resolve_next_action` pushes this for a single winner.
pub fn hero_turn_steps(game: &Game, st: &State, hero: u8) -> Vec<Frame> {
    turn_steps(game, st, hero, false)
}

/// `FinalizeHeroTurnStep` (`steps/phases.py`).
pub fn finalize_hero_turn(hero: u8, game: &Game, st: &mut State) -> StepResult {
    // `state.acting_piece_id = None`: the piece that was acting is released with the end of the turn.
    st.set_acting_piece(None);
    let card = st.heroes[hero as usize].current;
    crate::engine::phases::resolve_current_card(st, hero);
    if let Some(c) = card {
        crate::engine::active::activate_effects_by_card(st, c);
    }
    // `effect.passive_uses_this_turn`: only an override's effect with a granted passive has any.
    if st.passive_grants {
        let me = st.hero_entity(hero);
        for e in st.active_effects.iter_mut().filter(|e| e.source == me) {
            if let Some(x) = e.extra.as_deref_mut() {
                x.passive_uses = x.passive_uses.min(0);
            }
        }
    }
    let h = &st.heroes[hero as usize];
    for c in h
        .played
        .iter()
        .flatten()
        .copied()
        .chain(game.heroes[hero as usize].ultimate)
    {
        st.cards[c as usize].passive_uses_this_turn = 0;
    }
    // The revealed guess stays in play until another hero ends a turn: clearing it on the turn of whoever
    // guessed would remove the card from the view before it went out.
    if st.card_guess.as_ref().is_some_and(|g| g.guesser != hero) {
        st.card_guess = None;
    }
    st.ctx.clear();
    st.current_actor = None;
    st.resolution_owner = None;
    let actor = st.hero_entity(hero);
    st.emit(|| GameEvent::new(EventType::TurnEnded).actor(actor));
    StepResult::then(vec![
        Step::ReturnMinionToZone {
            processed: Vec::new(),
        }
        .into(),
        Step::CheckLanePush.into(),
        Step::FindNextActor.into(),
    ])
}
