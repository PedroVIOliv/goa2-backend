//! O sorteio do oculto: a busca joga numa cópia do estado em que o que o herói da perspectiva não
//! vê foi sorteado de novo entre as hipóteses que o público sustenta.
//!
//! Reference: `automata/runtime/determinize.py` (`determinize`, `_determinize_hero`,
//! `_apply_loadout_hypothesis`) and `goa2/domain/card_knowledge.py` (the hypotheses, in
//! `knowledge::hypotheses`). The draw spends the same words of CPython's `random.Random`, in the
//! same order (`PyRandom`). **Since B12 (09/12/2026) it does not equal Python's draw any more**
//! where Python's was wrong: see "What the perspective sees stays" below. The Rust is the reference
//! for the bot and the generation; the draw is checked against its own record (`tests/hidden.rs`).
//!
//! **O que é sorteado.** Só no planejamento (a única fase com compromissos escondidos); em
//! qualquer outra é só uma cópia, sem gastar palavra. Para cada herói que não é a perspectiva,
//! colegas inclusive, na ordem da mesa: (1) as cartas que ele confirmou e a perspectiva não vê
//! voltam à mão (`uncommit_card`, a volta do motor); (2) sorteia um baralho entre as hipóteses de
//! upgrade que o nível, os itens e as cartas reveladas em público permitem (a mão, o descarte, as
//! vagas jogadas e o estado de cada carta comum são refeitos); (3) cada carta que ele tinha
//! confirmado é sorteada de novo da mão nova e confirmada (`commit_card`). A confirmação da
//! própria perspectiva sai da lista enquanto os outros recomprometem e volta no fim: sem isso a
//! última confirmação fecharia o planejamento e revelaria as cartas na cópia.
//!
//! **What the perspective sees stays (B12).** The cards a hero has played face up (the played slots)
//! or discarded this round are public, and the hypotheses of `knowledge::hypotheses` only look at the
//! revealed tier II and III cards. Python drew a loadout that contradicted a tier I card on the table
//! (Brogan upgraded green and played `brutal_jab`, blue tier I; the world upgraded blue) and
//! `_apply_loadout_hypothesis` took the card off the table: 833 of 4,879 calls recorded from Python.
//! Now `seen_on_table` lists the ordinary cards of the hero the perspective sees on the table, every
//! rung of the item ladder keeps only the hypotheses that have them in play (`keeps`), and `apply`
//! leaves the discard pile in its order (it is public). Where no hypothesis is contradicted the draw
//! is the same words as before.
//!
//! **Uma regra só de "o que o herói X vê".** A regra é `visibility::card_visible_to`, a mesma que
//! filtra os eventos do servidor; o frontend esconde as mesmas cartas na visão (`view::build`).
//! Aqui ela decide quais confirmações são segredo para a perspectiva. O teste (`tests/hidden.rs`)
//! confere o inverso: o que a perspectiva vê (cada carta com `Some(true)` e a visão do frontend
//! dela) é igual na cópia e no estado verdadeiro.
//!
//! **Quem chama.** Precisa de `Game::tracks_reveals` ligado (`goa2_bot::create` liga) para as
//! cartas reveladas limitarem as hipóteses; sem ele o público parece não ter visto nada e as
//! hipóteses ficam mais largas (o resultado é válido, só menos informado que o do Python). O
//! estado verdadeiro nunca muda (`st` é uma referência compartilhada).

use crate::knowledge::{self, Hypothesis, Items};
use goa2::data::{CardState, Color, Tier};
use goa2::domain::state::{CardId, Game, Phase, State};
use goa2::domain::visibility::card_visible_to;
use goa2::engine::phases::{commit_card, uncommit_card};
use goa2::error::InputError;
use goa2::py::PyRandom;
use std::fmt;

/// Por que o sorteio não saiu. Nenhum dos dois acontece numa partida de verdade: o Python levanta
/// `ValueError` e `IndexError` nos mesmos casos.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// A perspectiva não é um herói da partida.
    UnknownHero(u8),
    /// A mão sorteada ficou vazia com uma carta por confirmar.
    EmptyHand(u8),
    /// O motor recusou voltar ou confirmar uma carta.
    Engine(InputError),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::UnknownHero(h) => write!(f, "perspectiva desconhecida: herói {h}"),
            Error::EmptyHand(h) => write!(f, "o herói {h} ficou sem mão para confirmar a carta"),
            Error::Engine(e) => write!(f, "o motor recusou o sorteio: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<InputError> for Error {
    fn from(e: InputError) -> Error {
        Error::Engine(e)
    }
}

/// `determinize`: uma cópia de `st` em que o que `perspective` não vê foi sorteado de `rng`.
///
/// Fora do planejamento é só a cópia (nenhuma palavra gasta).
pub fn determinize(
    game: &Game,
    st: &State,
    perspective: u8,
    rng: &mut PyRandom,
) -> Result<State, Error> {
    draw(game, st, perspective, rng, 0)
}

/// `determinize` fingindo que as `skipped` primeiras tentativas de achar hipóteses (itens exatos,
/// depois itens com sobra de efeito) não acharam nenhuma. Os dois caminhos de reserva são defesas
/// que um jogo de verdade quase nunca aciona; o teste de regressão (`tests/hidden.rs`) os força
/// para que fiquem cobertos. Não é para uso da busca.
#[doc(hidden)]
pub fn determinize_after_failed_attempts(
    game: &Game,
    st: &State,
    perspective: u8,
    rng: &mut PyRandom,
    skipped: usize,
) -> Result<State, Error> {
    draw(game, st, perspective, rng, skipped)
}

fn draw(
    game: &Game,
    st: &State,
    perspective: u8,
    rng: &mut PyRandom,
    skipped: usize,
) -> Result<State, Error> {
    let mut world = st.clone();
    if world.phase != Phase::Planning {
        return Ok(world);
    }
    if perspective as usize >= game.heroes.len() {
        return Err(Error::UnknownHero(perspective));
    }
    // A vaga da perspectiva fica aberta: re-confirmar a última carta escondida não pode fechar o
    // planejamento na cópia (`pending_inputs.pop` do Python; a volta é no fim da lista).
    let own = world
        .pending_inputs
        .iter()
        .position(|(h, _)| *h == perspective)
        .map(|at| world.pending_inputs.remove(at));
    for hero in 0..game.heroes.len() as u8 {
        if hero != perspective {
            resample_hero(game, &mut world, perspective, hero, rng, skipped)?;
        }
    }
    if let Some(entry) = own {
        world.pending_inputs.push(entry);
    }
    Ok(world)
}

/// `_determinize_hero`: o baralho e as cartas confirmadas de `hero`, sorteados de novo.
fn resample_hero(
    game: &Game,
    st: &mut State,
    perspective: u8,
    hero: u8,
    rng: &mut PyRandom,
    skipped: usize,
) -> Result<(), Error> {
    let first = st
        .pending_inputs
        .iter()
        .find(|(h, _)| *h == hero)
        .and_then(|entry| entry.1);
    let second = st.heroes[hero as usize].pending_second;
    let was_done = st.heroes[hero as usize].planning_done;
    // Só o que a perspectiva não vê é sorteado de novo: no planejamento toda confirmação é segredo.
    let hidden = [first, second]
        .into_iter()
        .flatten()
        .filter(|&c| card_visible_to(game, st, c, Some(perspective)) != Some(true))
        .count();
    // A volta do motor em ordem (a segunda carta antes da primeira): fica tudo coerente.
    for _ in 0..hidden {
        uncommit_card(st, hero)?;
    }

    // What the perspective sees lying on the table is public: every hypothesis has to keep it there
    // (B12). The revealed tier I cards do not limit `knowledge::hypotheses` (a tier I card shown in
    // an earlier round does not say the colour is still at tier I), but a tier I card on the table
    // this round does.
    let seen = seen_on_table(game, st, hero, perspective);
    let fit = |found: Option<Vec<Hypothesis>>| {
        found.map(|mut list| {
            list.retain(|h| seen.iter().all(|&c| keeps(game, h, c)));
            list
        })
    };
    let name = game.heroes[hero as usize].name.as_str();
    let hypotheses = if knowledge::has_standard_loadout(name) {
        // O público (itens e cartas reveladas) limita o baralho; se nada bate, tenta aceitar item
        // vindo de efeito e, por último, só as cartas reveladas.
        let mut found = Some(Vec::new());
        for (rung, items) in [Items::Exactly, Items::AtMost, Items::Any]
            .into_iter()
            .enumerate()
        {
            if found.as_ref().is_some_and(Vec::is_empty) {
                found = if rung < skipped {
                    Some(Vec::new())
                } else {
                    fit(knowledge::hypotheses(game, st, hero, items, true))
                };
            }
        }
        found
    } else {
        // Min, Dodger e Snorri trocam ou derivam cartas: reveladas e itens não dizem o baralho.
        fit(knowledge::hypotheses(game, st, hero, Items::Any, false))
    };
    if let Some(list) = hypotheses
        && !list.is_empty()
    {
        let pick = rng.randbelow(list.len() as u32) as usize;
        apply(game, st, hero, &list[pick]);
    }
    // Estrutura que o público não explica: o baralho fica como está e só as confirmações são
    // sorteadas, da mão que o herói já tem.

    for _ in 0..hidden {
        let hand = &st.heroes[hero as usize].hand;
        if hand.is_empty() {
            return Err(Error::EmptyHand(hero));
        }
        let card = hand[rng.randbelow(hand.len() as u32) as usize];
        commit_card(game, st, hero, card)?;
    }
    if was_done {
        st.heroes[hero as usize].planning_done = true;
    }
    Ok(())
}

/// Red, blue or green, tier I to III: the cards a loadout hypothesis redraws (`apply`).
fn ordinary(game: &Game, c: CardId) -> bool {
    let def = &game.cards[c as usize];
    matches!(def.color, Some(Color::Red | Color::Blue | Color::Green))
        && matches!(def.tier, Tier::I | Tier::Ii | Tier::Iii)
}

/// Does the loadout of `hypothesis` have `c` in play? An upgrade card (tier II or III) is when the
/// hypothesis lists it; a tier I card is while its colour was not upgraded.
fn keeps(game: &Game, hypothesis: &Hypothesis, c: CardId) -> bool {
    let def = &game.cards[c as usize];
    hypothesis.active.contains(&c)
        || (def.tier == Tier::I
            && ordinary(game, c)
            && !hypothesis
                .active
                .iter()
                .any(|&a| game.cards[a as usize].color == def.color))
}

/// The ordinary cards of `hero` that `perspective` sees on the table: the played slots and the
/// discard pile, face up. Cards go back to the hand and the upgrades happen at the end of the round,
/// so in planning these are all from this round and in the loadout that is playing now. (A card in
/// the turn slot or the second slot is face down in planning: it is the confirmation, already back
/// in the hand.)
fn seen_on_table(game: &Game, st: &State, hero: u8, perspective: u8) -> Vec<CardId> {
    let hs = &st.heroes[hero as usize];
    hs.played
        .iter()
        .flatten()
        .chain(&hs.discard)
        .copied()
        .filter(|&c| {
            ordinary(game, c) && card_visible_to(game, st, c, Some(perspective)) == Some(true)
        })
        .collect()
}

/// `_apply_loadout_hypothesis`: refaz as cartas comuns (as três cores, níveis I a III) do herói
/// pelo baralho sorteado, mantendo as especiais e o que já foi jogado ou descartado.
fn apply(game: &Game, st: &mut State, hero: u8, hypothesis: &Hypothesis) {
    let def = |c: CardId| &game.cards[c as usize];
    let ordinary = |c: CardId| ordinary(game, c);
    let tier_number = |c: CardId| match def(c).tier {
        Tier::I => 1u8,
        Tier::Ii => 2,
        _ => 3,
    };
    let color_slot = |c: CardId| match def(c).color {
        Some(Color::Red) => 0,
        Some(Color::Blue) => 1,
        _ => 2,
    };
    let is_active = |c: CardId| keeps(game, hypothesis, c);
    let deck = game.heroes[hero as usize].deck.clone();
    let mut active_tiers = [0u8; 3];
    for c in deck.clone().filter(|&c| ordinary(c) && is_active(c)) {
        active_tiers[color_slot(c)] = tier_number(c);
    }

    let hs = &mut st.heroes[hero as usize];
    // Onde estava cada carta ativa já jogada (a vaga).
    let played_at: Vec<(CardId, usize)> = hs
        .played
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.filter(|&c| is_active(c)).map(|c| (c, i)))
        .collect();

    hs.hand.retain(|&c| !ordinary(c));
    // The discard pile is public and in order (B12): its active cards stay where they are.
    hs.discard.retain(|&c| !ordinary(c) || is_active(c));
    for slot in hs.played.iter_mut() {
        if slot.is_some_and(ordinary) {
            *slot = None;
        }
    }
    if hs.current.is_some_and(ordinary) {
        hs.current = None;
    }
    if hs.extra.is_some_and(ordinary) {
        hs.extra = None;
    }
    for c in deck.filter(|&c| ordinary(c)) {
        let card = &mut st.cards[c as usize];
        card.facedown = false;
        card.played_this_round = false;
        if hypothesis.items.contains(&c) {
            card.set_state(CardState::Item);
        } else if is_active(c) {
            if let Some(&(_, at)) = played_at.iter().find(|(p, _)| *p == c) {
                card.set_state(CardState::Resolved);
                card.played_this_round = true;
                hs.played[at] = Some(c);
            } else if hs.discard.contains(&c) {
                card.set_state(CardState::Discard);
                card.played_this_round = true;
            } else {
                card.set_state(CardState::Hand);
                hs.hand.push(c);
            }
        } else if tier_number(c) < active_tiers[color_slot(c)] {
            card.set_state(CardState::Retired);
        } else {
            card.set_state(CardState::Deck);
        }
    }
}
