//! Os passos de `steps/phases.py`: o turno do herói em resolução.

use crate::domain::state::{CardId, Game, State};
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

/// `resolve_next_action` empilha isto para um vencedor único.
pub fn hero_turn_steps(game: &Game, st: &State, hero: u8) -> Vec<Frame> {
    turn_steps(game, st, hero, false)
}

/// `FinalizeHeroTurnStep` (`steps/phases.py`).
pub fn finalize_hero_turn(hero: u8, game: &Game, st: &mut State) -> StepResult {
    // `state.acting_piece_id = None`: a peça que agia solta-se com o fim do turno.
    st.set_acting_piece(None);
    let card = st.heroes[hero as usize].current;
    crate::engine::phases::resolve_current_card(st, hero);
    if let Some(c) = card {
        crate::engine::active::activate_effects_by_card(st, c);
    }
    // `effect.passive_uses_this_turn`: só efeito com passiva concedida usa; nenhum portado.
    let h = &st.heroes[hero as usize];
    let mut reset: Vec<CardId> = h.played.iter().flatten().copied().collect();
    reset.extend(game.heroes[hero as usize].ultimate);
    for c in reset {
        st.cards[c as usize].passive_uses_this_turn = 0;
    }
    // O palpite revelado fica na mesa até outro herói acabar um turno: limpar no turno de quem
    // adivinhou tiraria a carta da visão antes de ela sair.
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
