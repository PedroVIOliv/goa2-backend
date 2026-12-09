//! O laço da partida e o condutor: quem decide, aplica a resposta, vai até o fim.
//!
//! Referência: `automata/harness/game_runner.py` (`continue_game`) e `automata/runtime/driver.py`
//! (`inspect_next_decision`, `apply_decision`). É o caminho da geração de produção, sem a sessão do
//! jogo ao vivo (nada de foto de desfazer, relógio ou log) e sem os ids que o Python reescreve a
//! cada lance (`_stabilize_runtime_ids`): o motor Rust não sorteia id.
//!
//! A partida é só de bots: todo herói tem agente. O condutor pergunta ao `Agent` a decisão do
//! próximo herói que deve uma, confere que o motor a aceitaria (o `IllegalBotDecisionError` do
//! Python), aplica e segue. Quando ninguém deve decisão e a fase não é o planejamento, avança a
//! pilha (o `session.advance()` sem resposta).

use crate::agent::{Agent, Answer, Ask, Move, Plan};
use goa2::domain::board::Team;
use goa2::domain::state::{Game, Phase, State};
use goa2::engine::phases::{
    commit_card, finish_planning, pass_turn, planning_open_for_second_card,
};
use goa2::engine::{
    Choice, Player, ReqKind, Request, Sel, process_stack, process_stack_until, submit_input,
};
use goa2::error::InputError;
use std::fmt;

/// Os tetos de uma partida (`max_steps` e `max_rounds` de `run_game`).
#[derive(Copy, Clone, Debug)]
pub struct Limits {
    /// Voltas do laço (decisões mais avanços sem decisão). O padrão do Python é 20.000.
    pub max_steps: u32,
    /// Rodadas a jogar a partir da rodada em que a partida está; `None` joga até o fim.
    pub max_rounds: Option<u16>,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_steps: 20_000,
            max_rounds: None,
        }
    }
}

/// Quem ganhou (`RunResult.winner`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Winner {
    Team(Team),
    /// `individual_winner_id`: o herói (índice em `Game::heroes`) que venceu sozinho.
    Hero(u8),
}

/// Por que a partida parou (`RunResult.reason`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    GameOver,
    MaxRounds,
    MaxSteps,
}

/// `RunResult`: o fim da partida. `winner` só existe com `GameOver`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub reason: Reason,
    pub winner: Option<Winner>,
    pub rounds: u16,
    pub turns: u8,
    pub steps: u32,
}

/// O que o condutor devolve em vez de quebrar.
#[derive(Clone, Debug, PartialEq)]
pub enum DriveError {
    /// O agente decidiu algo que o motor recusaria (`IllegalBotDecisionError` do Python).
    Illegal { hero: u8, why: &'static str },
    /// O motor recusou a entrada.
    Engine(InputError),
    /// No planejamento ninguém deve decisão, mas a partida não anda (o `RuntimeError` do Python).
    Stuck,
}

impl fmt::Display for DriveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DriveError::Illegal { hero, why } => {
                write!(f, "decisão ilegal do herói {hero}: {why}")
            }
            DriveError::Engine(e) => write!(f, "o motor recusou a entrada: {e}"),
            DriveError::Stuck => f.write_str("planejamento sem decisão de bot"),
        }
    }
}

impl std::error::Error for DriveError {}

impl From<InputError> for DriveError {
    fn from(e: InputError) -> DriveError {
        DriveError::Engine(e)
    }
}

/// Quem quer ver cada decisão antes de ela ser aplicada (`DecisionObserver.record_decision`): o
/// estado ainda é o da decisão. Desligado, o observador é `()` e some na compilação.
///
/// Quem também quer ver a trajetória por dentro (o acompanhante das fronteiras de valor do B4,
/// `StableBoundaryTracker`) liga `WATCH`: aí o condutor roda a pilha com a parada antes de cada
/// passo, só para avisar `step` (nunca para de fato), e avisa `settled` depois de cada avanço e de
/// cada decisão aplicada. Com `WATCH` desligado (o padrão) o condutor é o de sempre e não paga nada.
pub trait Observer {
    const WATCH: bool = false;

    fn decision(&mut self, _game: &Game, _st: &State, _mv: &Move) {}

    /// Antes de cada passo da pilha (o `stop_before_step` do Python, que aqui não para).
    fn step(&mut self, _game: &Game, _st: &State) {}

    /// Depois de cada avanço da pilha e de cada decisão aplicada.
    fn settled(&mut self, _game: &Game, _st: &State) {}
}

impl Observer for () {}

/// Guarda as decisões na ordem: o `moves` do `meta.json`. Cresce uma entrada por volta do laço, e
/// o laço tem teto (`Limits::max_steps`).
#[derive(Default, Debug)]
pub struct MoveLog(pub Vec<Move>);

impl Observer for MoveLog {
    fn decision(&mut self, _game: &Game, _st: &State, mv: &Move) {
        self.0.push(*mv);
    }
}

/// O vencedor de uma partida acabada (`GameSession._determine_winner`): o herói que venceu
/// sozinho, o time que o motor marcou, ou o time que ficou com vidas.
pub fn winner_of(st: &State) -> Option<Winner> {
    if st.phase != Phase::GameOver {
        return None;
    }
    if let Some(hero) = st.individual_winner {
        return Some(Winner::Hero(hero));
    }
    if let Some(team) = st.winner {
        return Some(Winner::Team(team));
    }
    match st.lives {
        [0, _] => Some(Winner::Team(Team::Blue)),
        [_, 0] => Some(Winner::Team(Team::Red)),
        _ => None,
    }
}

/// Os heróis que podem responder ao pedido em aberto, na ordem da mesa
/// (`_eligible_hero_ids_for_request`), em `out`. No upgrade, só quem ainda deve um.
fn eligible(game: &Game, st: &State, request: &Request, out: &mut Vec<u8>) {
    out.clear();
    match request.player {
        Player::Hero(h) => out.push(h),
        Player::Team(team) => out.extend(
            game.heroes
                .iter()
                .enumerate()
                .filter(|(_, g)| g.team == team)
                .map(|(i, _)| i as u8)
                // Num empate de iniciativa só os heróis empatados decidem quem age primeiro.
                .filter(|h| {
                    request.kind != ReqKind::ChooseActor
                        || request
                            .options
                            .iter()
                            .any(|o| matches!(o, Sel::Entity(e) if st.hero_of(*e) == Some(*h)))
                }),
        ),
        Player::Simultaneous => out.extend(
            st.pending_upgrades
                .iter()
                .filter(|(_, remaining)| *remaining > 0)
                .map(|(h, _)| *h),
        ),
    }
}

/// `_inspect_planning`: o primeiro herói, na ordem da mesa, que deve uma carta (ou a segunda, ou o
/// "terminei"), com a decisão do agente conferida.
fn planning_decision<A: Agent + ?Sized>(
    game: &Game,
    st: &State,
    agent: &mut A,
) -> Result<Option<Move>, DriveError> {
    for hero in 0..st.heroes.len() as u8 {
        let hand = &st.heroes[hero as usize].hand;
        let illegal = |why| DriveError::Illegal { hero, why };
        if planning_open_for_second_card(game, st, hero) {
            let plan = agent.plan(game, st, hero);
            match plan {
                Plan::Pass => return Err(illegal("cannot pass during second-card planning")),
                Plan::Commit(card) if !hand.contains(&card) => {
                    return Err(illegal("card not in hand"));
                }
                _ => return Ok(Some(Move::Plan { hero, plan })),
            }
        }
        if st.pending_inputs.iter().any(|(h, _)| *h == hero) {
            continue;
        }
        let plan = agent.plan(game, st, hero);
        match plan {
            Plan::Finish => return Err(illegal("cannot finish before first card")),
            Plan::Pass if !hand.is_empty() => {
                return Err(illegal("cannot pass with cards in hand"));
            }
            Plan::Commit(card) if !hand.contains(&card) => {
                return Err(illegal("card not in hand"));
            }
            _ => return Ok(Some(Move::Plan { hero, plan })),
        }
    }
    Ok(None)
}

/// `_inspect_input_request`: quem responde ao pedido em aberto e o que responde, conferido.
/// `None` quando ninguém pode responder ou o agente se abstém no upgrade.
fn input_decision<A: Agent + ?Sized>(
    game: &Game,
    st: &State,
    agent: &mut A,
    request: &Request,
    owned: &mut Vec<u8>,
) -> Result<Option<Move>, DriveError> {
    eligible(game, st, request, owned);
    let Some(&owner) = owned.first() else {
        return Ok(None);
    };
    let ask = Ask {
        request,
        owned,
        owner,
    };
    let kind = request.kind;
    let illegal = |why| DriveError::Illegal { hero: owner, why };
    let answer = match agent.answer(game, st, &ask) {
        // O upgrade se abstém com `None` (nada a oferecer agora); o resto é erro.
        None if kind == ReqKind::UpgradePhase => return Ok(None),
        None => return Err(illegal("no answer")),
        Some(answer) => answer,
    };
    match answer {
        // `_validate_input_selection` isenta o upgrade (o motor confere a oferta ao aplicar).
        Answer::Upgrade { .. } if kind != ReqKind::UpgradePhase => {
            return Err(illegal("an upgrade answers only an upgrade request"));
        }
        Answer::Upgrade { .. } => {}
        Answer::Sel(sel) if !request.options.contains(&sel) => {
            return Err(illegal("answer not among the options"));
        }
        Answer::Skip if !request.can_skip => return Err(illegal("cannot skip this request")),
        Answer::Sel(_) | Answer::Skip => {}
    }
    Ok(Some(Move::Input {
        hero: owner,
        kind,
        answer,
    }))
}

/// `process_stack`, com o aviso `step` antes de cada passo se o observador o quer.
fn advance<O: Observer>(game: &Game, st: &mut State, observer: &mut O) {
    if O::WATCH {
        process_stack_until(game, st, |st, _| {
            observer.step(game, st);
            false
        });
    } else {
        process_stack(game, st);
    }
}

/// `apply_decision`: entrega a decisão ao motor e avança a pilha até o próximo pedido.
fn apply<O: Observer>(
    game: &Game,
    st: &mut State,
    mv: &Move,
    observer: &mut O,
) -> Result<(), DriveError> {
    match *mv {
        Move::Plan { hero, plan } => {
            match plan {
                Plan::Commit(card) => commit_card(game, st, hero, card)?,
                Plan::Finish => finish_planning(game, st, hero)?,
                Plan::Pass => pass_turn(game, st, hero)?,
            }
            // `_check_after_planning`: só roda a pilha quando a fase mudou (o último a decidir).
            if st.phase != Phase::Planning {
                advance(game, st, observer);
            }
        }
        Move::Input { answer, .. } => {
            let sel = match answer {
                Answer::Sel(sel) => sel,
                Answer::Skip => Sel::Choice(Choice::Skip),
                Answer::Upgrade { card, .. } => Sel::Card(card),
            };
            submit_input(st, sel)?;
            advance(game, st, observer);
        }
    }
    Ok(())
}

/// `continue_game`: joga `st` no lugar até o fim da partida ou até um dos tetos.
///
/// Cada volta do laço vê se a partida acabou, se o teto de rodadas chegou, pergunta a `agent` a
/// próxima decisão, mostra a `observer`, aplica. Sem decisão fora do planejamento, só avança a
/// pilha. O condutor não aloca por volta (a lista de heróis que respondem é reaproveitada; o que
/// aloca é o motor e o que o agente e o observador quiserem guardar).
pub fn play<A: Agent + ?Sized, O: Observer>(
    game: &Game,
    st: &mut State,
    agent: &mut A,
    limits: Limits,
    observer: &mut O,
) -> Result<Outcome, DriveError> {
    let round_limit = limits.max_rounds.map(|m| st.round.saturating_add(m));
    if agent.wants_numbers() {
        st.events.numbers = true;
    }
    let mut owned: Vec<u8> = Vec::with_capacity(game.heroes.len());
    let mut steps = 0u32;
    let finish = |st: &State, reason: Reason, steps: u32| Outcome {
        reason,
        winner: if reason == Reason::GameOver {
            winner_of(st)
        } else {
            None
        },
        rounds: st.round,
        turns: st.turn,
        steps,
    };
    while steps < limits.max_steps {
        steps += 1;
        if st.phase == Phase::GameOver {
            return Ok(finish(st, Reason::GameOver, steps));
        }
        if round_limit.is_some_and(|limit| st.round >= limit) {
            return Ok(finish(st, Reason::MaxRounds, steps));
        }
        // Com um pedido em aberto só ele conta; sem pedido, só o planejamento tem o que decidir.
        let decision = if let Some(request) = st.request.as_ref() {
            input_decision(game, st, agent, request, &mut owned)?
        } else if st.phase == Phase::Planning {
            planning_decision(game, st, agent)?
        } else {
            None
        };
        match decision {
            Some(mv) => {
                observer.decision(game, st, &mv);
                apply(game, st, &mv, observer)?;
                if O::WATCH {
                    observer.settled(game, st);
                }
            }
            None if st.phase == Phase::Planning => return Err(DriveError::Stuck),
            // Ninguém deve nada: empurra a pilha (`session.advance()` sem resposta).
            None => {
                advance(game, st, observer);
                if O::WATCH {
                    observer.settled(game, st);
                }
            }
        }
        if st.phase == Phase::GameOver {
            return Ok(finish(st, Reason::GameOver, steps));
        }
    }
    Ok(finish(st, Reason::MaxSteps, steps))
}
