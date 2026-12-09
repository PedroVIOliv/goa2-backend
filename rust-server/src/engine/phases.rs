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

/// `hero_can_play_two_cards`: a ultimate ativa deixa jogar duas cartas (Emmitt).
fn can_play_two_cards(game: &Game, st: &State, hero: u8) -> bool {
    st.heroes[hero as usize].level >= 8
        && game.heroes[hero as usize]
            .ultimate
            .is_some_and(|u| game.effect(u).is_some_and(|e| e.plays_two_cards))
}

/// O que `commit_card` e `pass_turn` conferem antes de mexer no estado.
fn check_planning(st: &State, hero: u8) -> Result<(), InputError> {
    if st.phase != Phase::Planning {
        return Err(InputError::NotPlanning(st.phase));
    }
    if hero as usize >= st.heroes.len() {
        return Err(InputError::UnknownHero(hero));
    }
    Ok(())
}

/// `Hero.play_card`: a carta sai da mão e fica virada na mesa, como a carta da vez.
fn play_card(st: &mut State, hero: u8, card: CardId, at: usize) {
    let h = &mut st.heroes[hero as usize];
    h.hand.remove(at);
    h.current = Some(card);
    let ci = &mut st.cards[card as usize];
    ci.set_state(CardState::Unresolved);
    ci.facedown = true;
    ci.played_this_round = true;
}

/// `Hero.unplay_card`: a carta confirmada volta ao fim da mão.
fn unplay_card(st: &mut State, hero: u8, card: CardId) {
    st.heroes[hero as usize].hand.push(card);
    let ci = &mut st.cards[card as usize];
    ci.set_state(CardState::Hand);
    ci.facedown = false;
    ci.played_this_round = false;
}

/// `commit_card`: a carta sai da mão e fica virada na mesa. O Python só avisa no log quando a
/// fase ou a carta não servem; aqui é `Err`, com o estado igual. Um herói de duas cartas (a
/// ultimate do Emmitt) confirma a segunda do mesmo jeito, até fechar o planejamento.
pub fn commit_card(game: &Game, st: &mut State, hero: u8, card: CardId) -> Result<(), InputError> {
    check_planning(st, hero)?;
    let first = st
        .pending_inputs
        .iter()
        .find(|(h, _)| *h == hero)
        .map(|p| p.1);
    if let Some(first) = first {
        if first.is_none() || !can_play_two_cards(game, st, hero) {
            return Err(InputError::AlreadyCommitted(hero));
        }
        let h = &st.heroes[hero as usize];
        if h.pending_second.is_some() {
            return Err(InputError::AlreadyCommittedTwo(hero));
        }
        if h.planning_done {
            return Err(InputError::AlreadyFinishedPlanning(hero));
        }
        let Some(i) = h.hand.iter().position(|c| *c == card) else {
            return Err(InputError::CardNotInHand { hero, card });
        };
        // `play_card` aponta a carta da vez para o último commit; a revelação a refaz.
        play_card(st, hero, card, i);
        st.heroes[hero as usize].pending_second = Some(card);
        check_phase_transition(game, st);
        return Ok(());
    }
    let Some(i) = st.heroes[hero as usize]
        .hand
        .iter()
        .position(|c| *c == card)
    else {
        return Err(InputError::CardNotInHand { hero, card });
    };
    play_card(st, hero, card, i);
    st.pending_inputs.push((hero, Some(card)));
    check_phase_transition(game, st);
    Ok(())
}

/// `pass_turn`: só com a mão vazia.
pub fn pass_turn(game: &Game, st: &mut State, hero: u8) -> Result<(), InputError> {
    check_planning(st, hero)?;
    if st.pending_inputs.iter().any(|(h, _)| *h == hero) {
        return Err(InputError::AlreadyCommitted(hero));
    }
    if !st.heroes[hero as usize].hand.is_empty() {
        return Err(InputError::HandNotEmpty { hero });
    }
    st.pending_inputs.push((hero, None));
    check_phase_transition(game, st);
    Ok(())
}

/// `uncommit_card`: a carta confirmada volta para a mão (no fim dela, como o `hand.append` do
/// Python) e o herói sai de `pending_inputs`, sem mexer na ordem dos outros. Vale até o último
/// herói confirmar: esse último `commit_card` já revelou as cartas e a fase mudou. Um herói de
/// duas cartas (Emmitt) devolve a segunda primeiro, e a primeira só depois; qualquer "terminei"
/// dele cai, para ele poder repensar tudo.
pub fn uncommit_card(st: &mut State, hero: u8) -> Result<CardId, InputError> {
    check_planning(st, hero)?;
    let Some(at) = st.pending_inputs.iter().position(|(h, _)| *h == hero) else {
        return Err(InputError::NothingCommitted(hero));
    };
    let Some(first) = st.pending_inputs[at].1 else {
        return Err(InputError::PassedNothingToTakeBack(hero));
    };
    let card = if let Some(second) = st.heroes[hero as usize].pending_second.take() {
        unplay_card(st, hero, second);
        // `play_card` apontou a carta da vez para a segunda: a primeira volta a ser a pendente.
        st.heroes[hero as usize].current = Some(first);
        second
    } else {
        st.pending_inputs.remove(at);
        unplay_card(st, hero, first);
        st.heroes[hero as usize].current = None;
        first
    };
    st.heroes[hero as usize].planning_done = false;
    Ok(card)
}

/// `finish_planning`: o sinal de "terminei" de um herói de duas cartas (Emmitt) que joga só uma.
/// O Python marca qualquer herói que já confirmou; só quem joga duas cartas muda de estado por
/// isso (`planning_open_for_second_card`).
pub fn finish_planning(game: &Game, st: &mut State, hero: u8) -> Result<(), InputError> {
    check_planning(st, hero)?;
    if !st.pending_inputs.iter().any(|(h, _)| *h == hero) {
        return Err(InputError::FinishBeforeCommit(hero));
    }
    st.heroes[hero as usize].planning_done = true;
    check_phase_transition(game, st);
    Ok(())
}

/// `planning_open_for_second_card`: um herói de duas cartas segue com o planejamento aberto
/// depois da primeira carta, até confirmar a segunda, sinalizar que terminou ou ficar sem cartas.
/// Também é o `can_commit_second_card` da visão dele.
pub fn planning_open_for_second_card(game: &Game, st: &State, hero: u8) -> bool {
    let confirmed = st
        .pending_inputs
        .iter()
        .any(|(h, c)| *h == hero && c.is_some());
    let h = &st.heroes[hero as usize];
    confirmed
        && can_play_two_cards(game, st, hero)
        && h.pending_second.is_none()
        && !h.planning_done
        && !h.hand.is_empty()
}

fn check_phase_transition(game: &Game, st: &mut State) {
    if st.pending_inputs.len() < st.heroes.len() {
        return;
    }
    // Quem joga duas cartas fecha o planejamento de forma explícita (a segunda carta, o "terminei"
    // ou a mão vazia).
    if st
        .pending_inputs
        .iter()
        .any(|(h, _)| planning_open_for_second_card(game, st, *h))
    {
        return;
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
                st.record_reveal(game, h, c);
                st.heroes[h as usize].current = Some(c);
                // A segunda carta (Alternative Timelines) também é revelada, e fica à parte até o
                // herói devolver uma das duas.
                if let Some(second) = st.heroes[h as usize].pending_second.take() {
                    st.cards[second as usize].facedown = false;
                    st.record_reveal(game, h, second);
                    st.heroes[h as usize].extra = Some(second);
                }
                st.unresolved.push(h);
            }
        }
    }
    if st.heroes.iter().any(|h| h.planning_done) {
        for h in st.heroes.iter_mut() {
            h.planning_done = false;
        }
    }
    start_resolution_phase(game, st);
}

fn start_resolution_phase(game: &Game, st: &mut State) {
    st.phase = Phase::Resolution;
    // Quem revelou duas cartas devolve uma delas antes de qualquer herói agir; depois o
    // `FindNextActor` começa a resolução pela iniciativa.
    let dual: Vec<u8> = st
        .unresolved
        .iter()
        .copied()
        .filter(|h| st.heroes[*h as usize].extra.is_some())
        .collect();
    // "Next turn, after playing cards:" (a família Imbue Doubt da NebKher): depois da devolução
    // da segunda carta, antes do primeiro ator.
    let triggers = if crate::engine::active::has_type(
        st,
        crate::engine::active::EffectType::AfterCardsPlayedTrigger,
    ) {
        crate::engine::active::take_after_cards_played(st)
    } else {
        Vec::new()
    };
    if !dual.is_empty() || !triggers.is_empty() {
        let mut steps: Vec<crate::engine::Frame> = dual
            .into_iter()
            .map(|hero| Step::RetrieveUnresolvedCard { hero }.into())
            .collect();
        steps.extend(triggers);
        steps.push(Step::FindNextActor.into());
        push_steps(st, steps);
        return;
    }
    resolve_next_action(game, st);
}

/// `initiative_is_reversed`: um REVERSED_INITIATIVE vivo (Reverse Time, do Emmitt, duração no
/// turno seguinte) faz agir primeiro quem tem a MENOR iniciativa; só vale no turno seguinte ao da
/// carta e na mesma rodada. Regra global: não olha imunidade. A visão usa a mesma conta.
pub fn initiative_is_reversed(st: &State) -> bool {
    st.active_effects.iter().any(|e| {
        e.effect_type == crate::engine::active::EffectType::ReversedInitiative
            && e.is_active
            && st.round == e.created_at_round
            && st.turn == e.created_at_turn + 1
    })
}

/// `resolve_next_action`: age quem tem a maior iniciativa calculada; empate vai para a moeda.
pub fn resolve_next_action(game: &Game, st: &mut State) {
    if st.unresolved.is_empty() {
        end_turn(game, st);
        return;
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
    // Do maior para o menor, a menos que o Reverse Time inverta a ordem (a ordenação é estável).
    if initiative_is_reversed(st) {
        candidates.sort_by_key(|c| c.1);
    } else {
        candidates.sort_by_key(|c| std::cmp::Reverse(c.1));
    }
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
        let steps = hero_turn_steps(game, st, h);
        push_steps(st, steps);
        return;
    }
    st.stack.push(Step::ResolveTieBreaker { tied }.into());
}

/// `end_turn`. Os efeitos de turno acabam aqui. Com passos de encerramento, eles rodam antes
/// e o avanço fica para o `AdvanceTurnStep`, que só então remove os efeitos do turno.
pub fn end_turn(game: &Game, st: &mut State) {
    // O turno acabou: "descartado neste turno" recomeça (o que os passos de encerramento
    // descartarem vai para o log do turno seguinte).
    if game.tracks_turn_discards && st.heroes.iter().any(|h| !h.turn_discards.is_empty()) {
        for h in st.heroes.iter_mut() {
            h.turn_discards.clear();
        }
    }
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
