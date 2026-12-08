//! As fases do turno.
//!
//! Referência: `goa2/engine/phases.py` e os métodos de carta de `goa2/domain/models/unit.py`.

use crate::data::{CardState, Stat};
use crate::domain::state::{CardId, Game, Phase, State};
use crate::engine::push_steps;
use crate::engine::rules;
use crate::engine::steps::Step;
use crate::engine::steps::phases::hero_turn_steps;
use crate::error::InputError;
use crate::not_ported;

/// `hero_can_play_two_cards`: a ultimate ativa deixa jogar duas cartas (Emmitt).
fn can_play_two_cards(game: &Game, st: &State, hero: u8) -> bool {
    st.heroes[hero as usize].level >= 8
        && game.heroes[hero as usize]
            .ultimate
            .is_some_and(|u| game.effect(u).is_some_and(|e| e.plays_two_cards))
}

/// O que `commit_card` e `pass_turn` conferem antes de mexer no estado.
fn check_planning(game: &Game, st: &State, hero: u8) -> Result<(), InputError> {
    if st.phase != Phase::Planning {
        return Err(InputError::NotPlanning(st.phase));
    }
    if hero as usize >= st.heroes.len() {
        return Err(InputError::UnknownHero(hero));
    }
    if st.pending_inputs.iter().any(|(h, _)| *h == hero) {
        if can_play_two_cards(game, st, hero) {
            not_ported!("segunda carta no planejamento (ultimate do Emmitt)");
        }
        return Err(InputError::AlreadyCommitted(hero));
    }
    Ok(())
}

/// `commit_card`: a carta sai da mão e fica virada na mesa. O Python só avisa no log quando a
/// fase ou a carta não servem; aqui é `Err`, com o estado igual.
pub fn commit_card(game: &Game, st: &mut State, hero: u8, card: CardId) -> Result<(), InputError> {
    check_planning(game, st, hero)?;
    let h = &mut st.heroes[hero as usize];
    let Some(i) = h.hand.iter().position(|c| *c == card) else {
        return Err(InputError::CardNotInHand { hero, card });
    };
    h.hand.remove(i);
    h.current = Some(card);
    let ci = &mut st.cards[card as usize];
    ci.set_state(CardState::Unresolved);
    ci.facedown = true;
    ci.played_this_round = true;
    st.pending_inputs.push((hero, Some(card)));
    check_phase_transition(game, st);
    Ok(())
}

/// `pass_turn`: só com a mão vazia.
pub fn pass_turn(game: &Game, st: &mut State, hero: u8) -> Result<(), InputError> {
    check_planning(game, st, hero)?;
    if !st.heroes[hero as usize].hand.is_empty() {
        return Err(InputError::HandNotEmpty { hero });
    }
    st.pending_inputs.push((hero, None));
    check_phase_transition(game, st);
    Ok(())
}

/// `uncommit_card`: a carta confirmada volta para a mão (no fim dela, como o `hand.append` do
/// Python) e o herói sai de `pending_inputs`, sem mexer na ordem dos outros. Vale até o último
/// herói confirmar: esse último `commit_card` já revelou as cartas e a fase mudou.
/// O Python também devolve a carta de um herói de duas cartas na ordem inversa (Emmitt); esse
/// herói não existe no motor (o `commit_card` dele pára em `not_ported!`), então aqui só há a
/// primeira carta.
pub fn uncommit_card(st: &mut State, hero: u8) -> Result<CardId, InputError> {
    if st.phase != Phase::Planning {
        return Err(InputError::NotPlanning(st.phase));
    }
    if hero as usize >= st.heroes.len() {
        return Err(InputError::UnknownHero(hero));
    }
    let Some(at) = st.pending_inputs.iter().position(|(h, _)| *h == hero) else {
        return Err(InputError::NothingCommitted(hero));
    };
    let Some(card) = st.pending_inputs[at].1 else {
        return Err(InputError::PassedNothingToTakeBack(hero));
    };
    st.pending_inputs.remove(at);
    let h = &mut st.heroes[hero as usize];
    h.hand.push(card);
    h.current = None;
    let ci = &mut st.cards[card as usize];
    ci.set_state(CardState::Hand);
    ci.facedown = false;
    ci.played_this_round = false;
    Ok(card)
}

/// `finish_planning`: o sinal de "terminei" de um herói de duas cartas (Emmitt) que joga só uma.
/// Para os outros heróis só confere que já confirmaram: o Python guarda o herói em
/// `planning_done`, que só `planning_open_for_second_card` lê, e ele só responde `true` para quem
/// joga duas cartas. Esse herói não existe no motor, então não há `planning_done` no `State`.
pub fn finish_planning(game: &Game, st: &State, hero: u8) -> Result<(), InputError> {
    if st.phase != Phase::Planning {
        return Err(InputError::NotPlanning(st.phase));
    }
    if hero as usize >= st.heroes.len() {
        return Err(InputError::UnknownHero(hero));
    }
    if !st.pending_inputs.iter().any(|(h, _)| *h == hero) {
        return Err(InputError::FinishBeforeCommit(hero));
    }
    if can_play_two_cards(game, st, hero) {
        not_ported!("terminar o planejamento de um herói de duas cartas (ultimate do Emmitt)");
    }
    Ok(())
}

fn check_phase_transition(game: &Game, st: &mut State) {
    if st.pending_inputs.len() < st.heroes.len() {
        return;
    }
    // `planning_open_for_second_card` depende de a ultimate jogar duas cartas.
    if (0..st.heroes.len() as u8).any(|h| can_play_two_cards(game, st, h)) {
        not_ported!("ultimate que joga duas cartas");
    }
    start_revelation_phase(game, st);
}

/// `Hero.resolve_current_card`: fecha a vaga do turno, mesmo que a carta já tenha saído.
pub fn resolve_current_card(st: &mut State, hero: u8) {
    let turn = st.turn;
    let h = &mut st.heroes[hero as usize];
    while h.played.len() < turn as usize {
        h.played.push(None);
    }
    if let Some(c) = h.current.take() {
        st.cards[c as usize].set_state(CardState::Resolved);
        h.played[turn as usize - 1] = Some(c);
    }
    h.resolved_turn_count = h.resolved_turn_count.max(turn);
}

fn start_revelation_phase(game: &Game, st: &mut State) {
    st.phase = Phase::Revelation;
    st.unresolved.clear();
    for (h, card) in std::mem::take(&mut st.pending_inputs) {
        match card {
            None => resolve_current_card(st, h),
            Some(c) => {
                st.cards[c as usize].facedown = false;
                st.heroes[h as usize].current = Some(c);
                st.unresolved.push(h);
            }
        }
    }
    start_resolution_phase(game, st);
}

fn start_resolution_phase(game: &Game, st: &mut State) {
    st.phase = Phase::Resolution;
    if crate::engine::active::has_type(
        st,
        crate::engine::active::EffectType::AfterCardsPlayedTrigger,
    ) {
        not_ported!("gatilhos AFTER_CARDS_PLAYED na resolução");
    }
    resolve_next_action(game, st);
}

/// `resolve_next_action`: age quem tem a maior iniciativa calculada; empate vai para a moeda.
pub fn resolve_next_action(game: &Game, st: &mut State) {
    if st.unresolved.is_empty() {
        end_turn(game, st);
        return;
    }
    if crate::engine::active::has_type(st, crate::engine::active::EffectType::ReversedInitiative) {
        not_ported!("iniciativa invertida (REVERSED_INITIATIVE)");
    }
    let mut candidates: Vec<(u8, i32)> = st
        .unresolved
        .iter()
        .filter_map(|&h| {
            let card = st.heroes[h as usize].current?;
            let base = rules::base_stat(game, st, card, Stat::Initiative);
            Some((
                h,
                rules::computed_stat(game, st, st.hero_entity(h), Stat::Initiative, base),
            ))
        })
        .collect();
    if candidates.is_empty() {
        return;
    }
    candidates.sort_by_key(|c| std::cmp::Reverse(c.1));
    let highest = candidates[0].1;
    let tied: Vec<u8> = candidates
        .iter()
        .filter(|c| c.1 == highest)
        .map(|c| c.0)
        .collect();
    if tied.len() == 1 {
        let h = tied[0];
        st.current_actor = Some(st.hero_entity(h));
        st.resolution_owner = Some(h);
        st.unresolved.retain(|x| *x != h);
        let steps = hero_turn_steps(st, h);
        push_steps(st, steps);
        return;
    }
    st.stack.push(Step::ResolveTieBreaker { tied }.into());
}

/// `end_turn`. Os efeitos de turno acabam aqui. Com passos de encerramento, eles rodam antes
/// e o avanço fica para o `AdvanceTurnStep`, que só então remove os efeitos do turno.
pub fn end_turn(game: &Game, st: &mut State) {
    let (finishing, lingering) = crate::engine::active::collect_turn_expiry(st);
    if finishing.is_empty() {
        advance_turn(game, st, &lingering);
        return;
    }
    let mut steps = crate::engine::active::finishing_frames(finishing);
    steps.push(Step::AdvanceTurn { expire: lingering }.into());
    push_steps(st, steps);
}

/// `AdvanceTurnStep`: remove os efeitos do turno e passa ao turno seguinte (ou ao fim da rodada).
pub fn advance_turn(game: &Game, st: &mut State, expire: &[u16]) {
    crate::engine::active::remove_effects(st, expire);
    if st.turn < 4 {
        st.turn += 1;
        st.last_turn_positions = st.pos.clone();
        st.phase = Phase::Planning;
        let mut auto_passed = false;
        // Na ordem dos times (vermelho, azul) e dos heróis em cada time.
        for team in [
            crate::domain::board::Team::Red,
            crate::domain::board::Team::Blue,
        ] {
            for h in 0..st.heroes.len() as u8 {
                if game.heroes[h as usize].team == team && st.heroes[h as usize].hand.is_empty() {
                    st.pending_inputs.push((h, None));
                    auto_passed = true;
                }
            }
        }
        if auto_passed {
            check_phase_transition(game, st);
        }
    } else {
        start_end_phase(game, st);
    }
}

/// `start_end_phase`.
pub fn start_end_phase(_game: &Game, st: &mut State) {
    st.phase = Phase::Cleanup;
    push_steps(st, vec![Step::EndPhase.into()]);
}
