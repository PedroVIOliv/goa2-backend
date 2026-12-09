//! O sorteio do oculto: a busca joga numa cópia do estado em que o que o herói da perspectiva não
//! vê foi sorteado de novo entre as hipóteses que o público sustenta.
//!
//! Referência: `automata/runtime/determinize.py` (`determinize`, `_determinize_hero`,
//! `_apply_loadout_hypothesis`) e `goa2/domain/card_knowledge.py` (as hipóteses, em
//! `knowledge::hypotheses`). O sorteio gasta as mesmas palavras do `random.Random` do CPython, na
//! mesma ordem (`PyRandom`), então a mesma semente e a mesma posição dão a mesma cópia.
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
/// Fora do planejamento é só a cópia (nenhuma palavra gasta). Sem erro, o gerador gastou as mesmas
/// palavras que `determinize(state, hero, rng)` do Python.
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
/// que um jogo de verdade quase nunca aciona; o teste de conferência (`tests/hidden.rs`) os força
/// no Rust e no Python para provar que sorteiam igual. Não é para uso da busca.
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
                    knowledge::hypotheses(game, st, hero, items, true)
                };
            }
        }
        found
    } else {
        // Min, Dodger e Snorri trocam ou derivam cartas: reveladas e itens não dizem o baralho.
        knowledge::hypotheses(game, st, hero, Items::Any, false)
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

/// `_apply_loadout_hypothesis`: refaz as cartas comuns (as três cores, níveis I a III) do herói
/// pelo baralho sorteado, mantendo as especiais e o que já foi jogado ou descartado.
fn apply(game: &Game, st: &mut State, hero: u8, hypothesis: &Hypothesis) {
    let def = |c: CardId| &game.cards[c as usize];
    let ordinary = |c: CardId| {
        matches!(def(c).color, Some(Color::Red | Color::Blue | Color::Green))
            && matches!(def(c).tier, Tier::I | Tier::Ii | Tier::Iii)
    };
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
    // As cores que subiram de nível; nas outras vale a carta de nível I.
    let mut upgraded = [false; 3];
    for &c in &hypothesis.active {
        upgraded[color_slot(c)] = true;
    }
    let is_active = |c: CardId| {
        hypothesis.active.contains(&c)
            || (def(c).tier == Tier::I && ordinary(c) && !upgraded[color_slot(c)])
    };
    let deck = game.heroes[hero as usize].deck.clone();
    let mut active_tiers = [0u8; 3];
    for c in deck.clone().filter(|&c| ordinary(c) && is_active(c)) {
        active_tiers[color_slot(c)] = tier_number(c);
    }

    let hs = &mut st.heroes[hero as usize];
    // Onde estava cada carta ativa já jogada (a vaga) e quais já foram descartadas.
    let played_at: Vec<(CardId, usize)> = hs
        .played
        .iter()
        .enumerate()
        .filter_map(|(i, c)| c.filter(|&c| is_active(c)).map(|c| (c, i)))
        .collect();
    let discarded: Vec<CardId> = hs
        .discard
        .iter()
        .copied()
        .filter(|&c| is_active(c))
        .collect();

    hs.hand.retain(|&c| !ordinary(c));
    hs.discard.retain(|&c| !ordinary(c));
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
            } else if discarded.contains(&c) {
                card.set_state(CardState::Discard);
                card.played_this_round = true;
                hs.discard.push(c);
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
