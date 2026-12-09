//! As fronteiras estáveis da cabeça de valor (`automata/runtime/value_boundary.py` e
//! `automata/harness/value_boundaries.py`): os dois instantes em que a posição é avaliada, o
//! começo da vez de um herói e o planejamento assentado, e o acompanhamento que as acha na
//! trajetória jogada, sem pausá-la.

use goa2::domain::state::{EntityKind, Game, Phase, State};
use goa2::engine::Frame;
use goa2::engine::steps::Step;

/// Os dois estados assentados em que uma posição pode ser avaliada.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BoundaryKind {
    /// Logo antes de o herói sorteado começar a resolver (o passo de renascer ou de resolver a
    /// carta ainda intacto no topo da pilha).
    ActorReady,
    /// Planejamento assentado: pilha vazia e nenhuma carta confirmada (só passes de mão vazia).
    PlanningReady,
}

/// Uma fronteira: o tipo, a rodada e o turno, e o herói que vai agir (só em `ActorReady`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Boundary {
    pub kind: BoundaryKind,
    pub round: u16,
    pub turn: u8,
    pub actor: Option<u8>,
}

/// `detect_stable_value_boundary`, com o passo do topo da pilha à vista.
pub fn detect(st: &State) -> Option<Boundary> {
    if st.phase == Phase::Resolution && !st.stack.is_empty() {
        let top: &Frame = st.stack.last()?;
        let (Step::RespawnHero { hero } | Step::ResolveCard { hero }) = top.step else {
            return None;
        };
        // O passo que já pediu ou já recebeu a resposta está dentro da resolução do herói.
        if top.base.pending.is_some() || st.request.is_some() {
            return None;
        }
        let is_hero = |e: Option<u16>| {
            e.is_some_and(
                |e| matches!(st.entities[e as usize].kind, EntityKind::Hero(h) if h == hero),
            )
        };
        if !is_hero(st.current_actor) || st.resolution_owner != Some(hero) {
            return None;
        }
        return Some(Boundary {
            kind: BoundaryKind::ActorReady,
            round: st.round,
            turn: st.turn,
            actor: Some(hero),
        });
    }
    if st.phase != Phase::Planning || !st.stack.is_empty() {
        return None;
    }
    if st
        .heroes
        .iter()
        .any(|h| h.pending_second.is_some() || h.planning_done)
    {
        return None;
    }
    for &(hero, card) in &st.pending_inputs {
        if card.is_some() || !st.heroes[hero as usize].hand.is_empty() {
            return None;
        }
    }
    Some(Boundary {
        kind: BoundaryKind::PlanningReady,
        round: st.round,
        turn: st.turn,
        actor: None,
    })
}

/// A origem de uma transição (`StableTransitionAnchor`).
#[derive(Copy, Clone, Debug)]
pub struct Anchor {
    phase: Phase,
    round: u16,
    turn: u8,
    owner: Option<u8>,
}

impl Anchor {
    pub fn capture(st: &State) -> Anchor {
        Anchor {
            phase: st.phase,
            round: st.round,
            turn: st.turn,
            owner: st.resolution_owner,
        }
    }

    /// `transition_reached`: a fronteira além desta origem, se `st` está numa.
    pub fn reached(&self, st: &State) -> Option<Boundary> {
        let boundary = detect(st)?;
        let later = (boundary.round, boundary.turn) > (self.round, self.turn);
        if self.phase == Phase::Planning {
            return (boundary.kind == BoundaryKind::ActorReady || later).then_some(boundary);
        }
        if self.owner.is_some() {
            return match boundary.kind {
                BoundaryKind::ActorReady => {
                    (boundary.actor != self.owner || later).then_some(boundary)
                }
                BoundaryKind::PlanningReady => later.then_some(boundary),
            };
        }
        if boundary.kind == BoundaryKind::ActorReady {
            return Some(boundary);
        }
        (later || st.phase != self.phase).then_some(boundary)
    }
}

/// `StableBoundaryTracker`: quem decidiu desde a fronteira anterior e a origem da próxima. Os
/// `viewers` têm teto: o número de heróis da mesa (cada um entra uma vez).
#[derive(Debug)]
pub struct Tracker {
    anchor: Anchor,
    viewers: Vec<u8>,
}

impl Tracker {
    pub fn new(st: &State) -> Tracker {
        Tracker {
            anchor: Anchor::capture(st),
            viewers: Vec::with_capacity(st.heroes.len()),
        }
    }

    /// `record_viewer`.
    pub fn viewer(&mut self, hero: u8) {
        if !self.viewers.contains(&hero) {
            self.viewers.push(hero);
        }
    }

    /// `observe`: se `st` chegou a uma fronteira, chama `record` com ela e com quem decidiu desde
    /// a anterior, em ordem de id (o `sorted` do Python, por texto), e recomeça. Sem ninguém que
    /// tenha decidido a origem anda, mas nada é gravado.
    pub fn observe<E>(
        &mut self,
        game: &Game,
        st: &State,
        record: impl FnOnce(Boundary, &[u8]) -> Result<(), E>,
    ) -> Result<(), E> {
        let Some(boundary) = self.anchor.reached(st) else {
            return Ok(());
        };
        self.anchor = Anchor::capture(st);
        if self.viewers.is_empty() {
            return Ok(());
        }
        self.viewers
            .sort_unstable_by(|&a, &b| game.heroes[a as usize].id.cmp(&game.heroes[b as usize].id));
        let result = record(boundary, &self.viewers);
        self.viewers.clear();
        result
    }
}
