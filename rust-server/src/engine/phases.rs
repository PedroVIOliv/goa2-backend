//! The turn phases.
//!
//! Reference: `goa2/engine/phases.py` and the card methods of `goa2/domain/models/unit.py`.

use crate::data::{CardState, Stat};
use crate::domain::rules_version;
use crate::domain::state::{CardId, Game, Phase, State};
use crate::engine::push_steps;
use crate::engine::rules;
use crate::engine::steps::Step;
use crate::engine::steps::phases::hero_turn_steps;
use crate::error::InputError;

/// `hero_can_play_two_cards`: the active ultimate lets you play two cards (Emmitt).
fn can_play_two_cards(game: &Game, st: &State, hero: u8) -> bool {
    st.heroes[hero as usize].level >= 8
        && game.heroes[hero as usize]
            .ultimate
            .is_some_and(|u| game.effect(u).is_some_and(|e| e.plays_two_cards))
}

/// What `commit_card` and `pass_turn` check before touching the state.
fn check_planning(st: &State, hero: u8) -> Result<(), InputError> {
    if st.phase != Phase::Planning {
        return Err(InputError::NotPlanning(st.phase));
    }
    if hero as usize >= st.heroes.len() {
        return Err(InputError::UnknownHero(hero));
    }
    Ok(())
}

/// `Hero.play_card`: the card leaves the hand and stays face up in play, as the turn's card.
fn play_card(st: &mut State, hero: u8, card: CardId, at: usize) {
    let h = &mut st.heroes[hero as usize];
    h.hand.remove(at);
    h.current = Some(card);
    let ci = &mut st.cards[card as usize];
    ci.set_state(CardState::Unresolved);
    ci.facedown = true;
    ci.played_this_round = true;
}

/// `Hero.unplay_card`: the confirmed card goes back to the end of the hand.
fn unplay_card(st: &mut State, hero: u8, card: CardId) {
    st.heroes[hero as usize].hand.push(card);
    let ci = &mut st.cards[card as usize];
    ci.set_state(CardState::Hand);
    ci.facedown = false;
    ci.played_this_round = false;
}

/// `commit_card`: the card leaves the hand and stays face up in play. Python only warns in the log when the
/// phase or the card are not valid; here it is `Err`, with the state unchanged. A two-card hero (Emmitt's
/// ultimate) confirms the second one the same way, until planning closes.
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
        // `play_card` points the turn's card to the last commit; the reveal redoes it.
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

/// `pass_turn`: only with an empty hand.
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

/// `uncommit_card`: the confirmed card goes back to the hand (to its end, like Python's
/// `hand.append`) and the hero leaves `pending_inputs`, without touching the order of the others. Valid until the last
/// hero confirms: that last `commit_card` has already revealed the cards and the phase changed. A
/// two-card hero (Emmitt) returns the second first, and the first only afterwards; any "I'm done"
/// of his is dropped, so he can rethink everything.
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
        // `play_card` pointed the turn's card to the second one: the first becomes the pending one again.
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

/// `finish_planning`: the "I'm done" signal of a two-card hero (Emmitt) who plays only one.
/// Python marks any hero who already confirmed; only whoever plays two cards changes state because of
/// it (`planning_open_for_second_card`).
pub fn finish_planning(game: &Game, st: &mut State, hero: u8) -> Result<(), InputError> {
    check_planning(st, hero)?;
    if !st.pending_inputs.iter().any(|(h, _)| *h == hero) {
        return Err(InputError::FinishBeforeCommit(hero));
    }
    st.heroes[hero as usize].planning_done = true;
    check_phase_transition(game, st);
    Ok(())
}

/// `planning_open_for_second_card`: a two-card hero keeps planning open
/// after the first card, until confirming the second, signaling that he is done or running out of cards.
/// It is also his view's `can_commit_second_card`.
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
    // Whoever plays two cards closes planning explicitly (the second card, the "I'm done"
    // or the empty hand).
    if st
        .pending_inputs
        .iter()
        .any(|(h, _)| planning_open_for_second_card(game, st, *h))
    {
        return;
    }
    start_revelation_phase(game, st);
}

/// `Hero.resolve_current_card`: closes the turn's slot, even if the card has already left.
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
                // The second card (Alternative Timelines) is also revealed, and stays apart until the
                // hero returns one of the two.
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
    // Whoever revealed two cards returns one of them before any hero acts; then
    // `FindNextActor` starts the resolution by initiative.
    let dual: Vec<u8> = st
        .unresolved
        .iter()
        .copied()
        .filter(|h| st.heroes[*h as usize].extra.is_some())
        .collect();
    // "Next turn, after playing cards:" (NebKher's Imbue Doubt family): after returning
    // the second card, before the first actor.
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

/// `initiative_is_reversed`: a live REVERSED_INITIATIVE (Emmitt's Reverse Time, duration on the
/// next turn) makes whoever has the LOWEST initiative act first; it only applies on the turn after the
/// card's and in the same round. Global rule: does not look at immunity. The view uses the same computation.
pub fn initiative_is_reversed(st: &State) -> bool {
    st.active_effects.iter().any(|e| {
        e.effect_type == crate::engine::active::EffectType::ReversedInitiative
            && e.is_active
            && st.round == e.created_at_round
            && i16::from(st.turn) == e.created_at_turn + 1
    })
}

/// `resolve_next_action`: whoever has the highest computed initiative acts; a tie goes to the coin.
pub fn resolve_next_action(game: &Game, st: &mut State) {
    // A hero who still owes an action but no longer has his card (he discarded it from the turn slot, as
    // Mrak's shield card in a defense or a forced discard) has nothing to resolve: his turn passes without
    // acting, as it does for a defeated hero (`combat::defeat`). Python only looks at the heroes with a card, so
    // such a hero stays in the list forever and, as the last one, leaves the stack empty with no request.
    for i in (0..st.unresolved.len()).rev() {
        let h = st.unresolved[i];
        if st.heroes[h as usize].current.is_none() {
            st.unresolved.remove(i);
            resolve_current_card(st, h);
        }
    }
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
    // From highest to lowest, unless Reverse Time inverts the order (the sort is stable).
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

/// `end_turn`. The turn's effects end here. With closing steps, they run before
/// and the advance is left to `AdvanceTurnStep`, which only then removes the turn's effects.
/// Before `THIS_TURN_OUTLASTS_END_OF_TURN` the effects were removed first, so the closing steps ran
/// without them.
pub fn end_turn(game: &Game, st: &mut State) {
    let (finishing, mut lingering) = crate::engine::active::collect_turn_expiry(st);
    if !game.rules_since(rules_version::THIS_TURN_OUTLASTS_END_OF_TURN) {
        crate::engine::active::remove_effects(st, &lingering);
        lingering.clear();
    }
    if finishing.is_empty() {
        advance_turn(game, st, &lingering);
        return;
    }
    let mut steps = crate::engine::active::finishing_frames(finishing);
    steps.push(Step::AdvanceTurn { expire: lingering }.into());
    push_steps(st, steps);
}

/// `AdvanceTurnStep`: removes the turn's effects and moves on to the next turn (or the end of the round).
pub fn advance_turn(game: &Game, st: &mut State, expire: &[u16]) {
    crate::engine::active::remove_effects(st, expire);
    // The turn is over, closing steps included: "discarded this turn" starts over. Cleared here and not at the
    // start of `end_turn`: a card that a closing step makes a hero discard belongs to the turn that is ending
    // (Python clears first, so the discard lands in the next turn's log, even across the round, after every card
    // went back to hand; `docs/defeitos-do-python.md`, section 9).
    if game.tracks_turn_discards && st.heroes.iter().any(|h| !h.turn_discards.is_empty()) {
        for h in st.heroes.iter_mut() {
            h.turn_discards.clear();
        }
    }
    if st.turn < 4 {
        st.turn += 1;
        st.last_turn_positions = st.pos.clone();
        st.phase = Phase::Planning;
        let mut auto_passed = false;
        // In team order (red, blue) and of the heroes in each team.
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
