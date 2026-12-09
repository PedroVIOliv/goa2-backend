//! O que um agente decide e o que ele recebe para decidir.
//!
//! Referência: `automata/agents/contracts.py` (`Agent`, `PlanningDecision`) e `automata/runtime/driver.py`
//! (`BotDecision`). O agente do Python é um objeto por herói ou por time, com o gerador de sorteio
//! dentro; aqui um `Agent` responde por todos os heróis da partida (o `hero` vem no pedido), e
//! quem quer um gerador por herói guarda um por herói (`RandomBot`).

use goa2::domain::state::{CardId, Game, State};
use goa2::engine::{Request, Sel};

/// `PlanningDecision`: o que o herói faz no planejamento.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Confirmar uma carta da mão (a primeira, ou a segunda do herói de duas cartas).
    Commit(CardId),
    /// O "terminei" do herói de duas cartas (Emmitt) que joga só uma.
    Finish,
    /// Passar o turno: só com a mão vazia.
    Pass,
}

/// A resposta a um pedido: o `selection` que o cliente mandaria.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Answer {
    /// Uma das opções do pedido (o `selection_value` dela).
    Sel(Sel),
    /// "SKIP", onde o pedido deixa pular.
    Skip,
    /// `UPGRADE_PHASE`: a carta que o herói leva para a mão (a outra do par vira item). O pedido
    /// não tem opções no Python; as ofertas são os pares de `end_phase::upgrade_options`.
    Upgrade { hero: u8, card: CardId },
}

/// Uma decisão aplicada, na ordem em que a partida a viu: o `moves` do `meta.json` do gerador.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Move {
    Plan {
        hero: u8,
        plan: Plan,
    },
    /// `hero` é quem decidiu (o `decision.hero_id` do Python): num pedido de time ou no upgrade, o
    /// primeiro herói que pode responder.
    Input {
        hero: u8,
        kind: goa2::engine::ReqKind,
        answer: Answer,
    },
}

/// O que o condutor entrega com o pedido: de quem é a decisão e quem mais responderia por ela.
#[derive(Copy, Clone, Debug)]
pub struct Ask<'a> {
    /// `State::request`, o pedido em aberto.
    pub request: &'a Request,
    /// `owned_hero_ids`: os heróis que podem responder (num pedido de herói, só ele; num de time,
    /// o time; no upgrade, quem ainda deve um), na ordem da mesa.
    pub owned: &'a [u8],
    /// `decision_owner_hero_id`: o primeiro de `owned`.
    pub owner: u8,
}

/// Quem decide pelos heróis da partida (`Agent` do Python, com o mapa herói → agente dentro).
///
/// O condutor nunca olha dentro do agente: só pergunta. O estado vem sempre por empréstimo, e quem
/// precisa ensaiar jogadas copia (`State: Clone`).
pub trait Agent {
    /// `choose_planning`: a decisão de `hero` no planejamento (o condutor já sabe que ele deve uma).
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan;

    /// `choose_input`: a resposta ao pedido em aberto. `None` é "não sei responder": no upgrade
    /// o condutor tenta de novo depois de avançar a pilha; nos outros pedidos é erro.
    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer>;

    /// O agente pontua opções pelos números do pedido (`Request::option_info` e `context`: o valor
    /// de cada ação, a defesa que cada carta dá), que o motor só preenche com `State::numbers`
    /// ligado. O condutor liga no começo da partida de quem pede. O padrão é não pedir: o treino
    /// aleatório não paga por eles.
    fn wants_numbers(&self) -> bool {
        false
    }
}
