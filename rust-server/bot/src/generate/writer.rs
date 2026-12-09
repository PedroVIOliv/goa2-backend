//! O que o gerador grava de uma partida: o observador do condutor que vira linhas do `.npz`.
//!
//! Referência: `_PlayedRootRecorder`, `_HeuristicChoiceRecorder` (`native_generation.py`) e
//! `NpzGameRecorder` (`native_npz.py`).
//!
//! - **Linha de jogada**: uma por raiz de busca (as de um candidato só também), a posição vista por
//!   quem decide, o alvo de uma só casa (o lance que o agente jogou: o `played_move` do hybrid,
//!   `float32`) na ordem dos candidatos do tradutor (a mão e o "terminei"; as opções sem o "SKIP"
//!   listado e depois o "SKIP" de `can_skip`; os pares de upgrade achatados). O passe do
//!   planejamento e o pedido sem opção não são raiz.
//! - **Linha de upgrade**: só quando a regra de bolso ensaiou o upgrade (a nota de 5 elementos
//!   vai no lance); o alvo é `softmax(5 * (q - max q))` (`_UPGRADE_TARGET_BETA`), a soma
//!   compensada do `sum` do CPython. Um upgrade sorteado não tem linha: sorteio não é preferência.
//! - **Linha de valor**: uma por herói que decidiu desde a fronteira estável anterior, em cada
//!   fronteira (`Tracker`), com `red` no fim.
//! - **`moves`** do `meta.json`: cada decisão aplicada, e a nota do ensaio no upgrade.
//!
//! A memória é a do gravador: no máximo `2 × CHUNK_ROWS` linhas esperando; os lances são uma
//! entrada pequena por decisão e a partida tem teto de voltas.

use crate::agent::{Answer, Move, Plan};
use crate::driver::{Observer, Outcome, Winner};
use crate::generate::GenerateError;
use crate::generate::agent::{Note, Notes};
use crate::generate::seed::Identity;
use crate::moves::move_json;
use crate::npz::{Array, Data};
use crate::record::{Finish, GameRecorder, Head as Rows};
use crate::tensor::boundary::Tracker;
use crate::tensor::decision::{Decision, Head, Translator};
use crate::tensor::schema::Schemas;
use crate::tensor::translate::Translated;
use goa2::domain::state::{CardId, Game, State};
use goa2::engine::end_phase::upgrade_options;
use goa2::engine::phases::planning_open_for_second_card;
use goa2::engine::{Choice, ReqKind, Request, Sel};
use goa2::py::float_sum;
use serde_json::{Value, json};
use std::path::Path;

/// `_UPGRADE_TARGET_BETA`: com 5 o alvo é a escolha do ensaio, com um traço do resto.
const UPGRADE_BETA: f64 = 5.0;

/// O alvo de uma linha de jogada.
enum Target {
    /// Um candidato só com 1,0.
    Pick(usize),
    /// Uma distribuição sobre os candidatos.
    Soft(Vec<f32>),
}

/// O que sobrou de uma partida gravada.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Published {
    pub policy_rows: usize,
    pub value_rows: usize,
}

/// O observador que grava a partida.
pub struct Writer {
    translator: Translator,
    out: Translated,
    tracker: Tracker,
    recorder: GameRecorder,
    notes: Notes,
    moves: Vec<(Move, Option<Vec<f64>>)>,
    policy_rows: usize,
    value_rows: usize,
    error: Option<GenerateError>,
}

impl Writer {
    /// `meta` são as chaves que vêm antes de `format` (`red`, `blue`, `split`, `world_seed`).
    pub fn new(
        st: &State,
        schemas: &Schemas,
        directory: &Path,
        meta: Vec<(String, Value)>,
        notes: Notes,
    ) -> Result<Writer, GenerateError> {
        let translator = Translator::new(schemas)?;
        let (decision, value) = translator.schema_digests();
        let digests = (decision.to_string(), value.to_string());
        let recorder = GameRecorder::new(directory, meta, digests)?;
        Ok(Writer {
            out: translator.blank(Head::Policy),
            translator,
            tracker: Tracker::new(st),
            recorder,
            notes,
            moves: Vec::new(),
            policy_rows: 0,
            value_rows: 0,
            error: None,
        })
    }

    /// O primeiro erro de gravação, se houve (depois dele o observador não grava mais nada).
    pub fn take_error(&mut self) -> Option<GenerateError> {
        self.error.take()
    }

    /// Quantas linhas estão esperando para virar pedaço (para o teste do teto de memória).
    pub fn pending_rows(&self) -> usize {
        self.recorder.pending_rows()
    }

    /// Fecha a partida: a lista de lances, o vencedor e a pasta publicada. `None` quando a
    /// partida não se publica (não acabou, ou nenhuma linha): a pasta escondida some.
    pub fn finish(
        mut self,
        game: &Game,
        st: &State,
        outcome: &Outcome,
        identity: &Identity,
    ) -> Result<Option<Published>, GenerateError> {
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        let winner = match outcome.winner {
            Some(Winner::Team(team)) => team.name(),
            Some(Winner::Hero(hero)) => game.heroes[hero as usize].team.name(),
            None => return Ok(None),
        };
        if self.policy_rows + self.value_rows == 0 {
            return Ok(None);
        }
        let moves = self
            .moves
            .iter()
            .map(|(mv, q)| {
                let mut json = move_json(game, st, mv);
                if let (Some(q), Value::Array(list)) = (q, &mut json) {
                    list.push(json!(q));
                }
                json
            })
            .collect();
        self.recorder.add_meta("moves", Value::Array(moves));
        let published = Published {
            policy_rows: self.policy_rows,
            value_rows: self.value_rows,
        };
        self.recorder.finish(Finish {
            winner: Some(winner),
            rounds: u32::from(outcome.rounds),
            game: identity.json(),
            trailing: Vec::new(),
        })?;
        Ok(Some(published))
    }

    /// A linha de jogada deste lance, se ele é uma raiz. Devolve a nota do upgrade (a lista `q`) a
    /// pôr no lance.
    fn policy(
        &mut self,
        game: &Game,
        st: &State,
        mv: &Move,
        note: Option<Note>,
    ) -> Result<Option<Vec<f64>>, GenerateError> {
        let (decision, target, expected, q) = match *mv {
            Move::Plan {
                plan: Plan::Pass, ..
            } => return Ok(None),
            Move::Plan { hero, plan } => {
                let hand = &st.heroes[hero as usize].hand;
                let window = planning_open_for_second_card(game, st, hero);
                let pick = match plan {
                    Plan::Commit(card) => hand.iter().position(|&c| c == card),
                    Plan::Finish => window.then_some(hand.len()),
                    Plan::Pass => None,
                };
                let Some(pick) = pick else {
                    return Err(GenerateError::Record(
                        "o lance do planejamento não está entre os candidatos".into(),
                    ));
                };
                (
                    Decision::Planning { hero },
                    Target::Pick(pick),
                    hand.len() + usize::from(window),
                    None,
                )
            }
            Move::Input {
                kind: ReqKind::UpgradePhase,
                answer: Answer::Upgrade { hero, card },
                ..
            } => {
                let Some((cards, q, soft)) = upgrade_target(game, st, hero, card, note)? else {
                    return Ok(None);
                };
                (
                    Decision::Upgrade { hero },
                    Target::Soft(soft),
                    cards,
                    Some(q),
                )
            }
            Move::Input { hero, answer, .. } => {
                let Some(request) = st.request.as_ref().filter(|r| !r.options.is_empty()) else {
                    return Ok(None);
                };
                let (pick, count) = input_pick(request, answer)?;
                (
                    Decision::Input {
                        owner: hero,
                        request,
                    },
                    Target::Pick(pick),
                    count,
                    None,
                )
            }
        };
        self.translator.policy(game, st, decision, &mut self.out)?;
        let rows = self.out.position.candidates.table.rows;
        if rows != expected {
            return Err(GenerateError::Record(format!(
                "o tradutor deu {rows} candidatos, a lista de lances da busca tem {expected}"
            )));
        }
        let probabilities = match target {
            Target::Pick(i) => {
                let mut p = vec![0.0f32; rows];
                p[i] = 1.0;
                p
            }
            Target::Soft(p) => p,
        };
        let mut row = self.translator.to_row(Head::Policy, &self.out)?;
        row.push((
            "policy_targets".into(),
            Array::new(vec![1, rows], Data::F32(probabilities))?,
        ));
        self.recorder.push(Rows::Policy, row)?;
        self.policy_rows += 1;
        Ok(q)
    }

    /// `StableBoundaryTracker.observe`: se a pilha chegou a uma fronteira estável, uma linha de
    /// valor por herói que decidiu desde a anterior.
    fn values(&mut self, game: &Game, st: &State) {
        if self.error.is_some() {
            return;
        }
        let Writer {
            tracker,
            translator,
            out,
            recorder,
            value_rows,
            ..
        } = self;
        let result = tracker.observe(game, st, |boundary, viewers| {
            for &viewer in viewers {
                translator.value(game, st, &boundary, viewer, out)?;
                let mut row = translator.to_row(Head::Value, out)?;
                let red = game.heroes[viewer as usize].team.name() == "RED";
                row.push(("red".into(), Array::new(vec![1], Data::Bool(vec![red]))?));
                recorder.push(Rows::Value, row)?;
                *value_rows += 1;
            }
            recorder.boundary();
            Ok::<(), GenerateError>(())
        });
        if let Err(e) = result {
            self.error = Some(e);
        }
    }
}

/// O candidato escolhido e quantos candidatos o tradutor monta para o pedido: as opções sem o
/// "SKIP" listado quando o pedido deixa pular, e o "SKIP" no fim.
fn input_pick(request: &Request, answer: Answer) -> Result<(usize, usize), GenerateError> {
    let listed_skip = |s: &Sel| request.can_skip && matches!(s, Sel::Choice(Choice::Skip));
    let count =
        request.options.iter().filter(|s| !listed_skip(s)).count() + usize::from(request.can_skip);
    let wanted = match answer {
        Answer::Sel(sel) => sel,
        Answer::Skip => Sel::Choice(Choice::Skip),
        Answer::Upgrade { .. } => {
            return Err(GenerateError::Record(
                "um upgrade respondendo a um pedido de opções".into(),
            ));
        }
    };
    let pick = if request.can_skip && matches!(wanted, Sel::Choice(Choice::Skip)) {
        Some(count - 1)
    } else {
        request
            .options
            .iter()
            .filter(|s| !listed_skip(s))
            .position(|s| *s == wanted)
    };
    match pick {
        Some(pick) => Ok((pick, count)),
        None => Err(GenerateError::Record(
            "a resposta não está entre os candidatos do pedido".into(),
        )),
    }
}

/// `(candidatos, q, alvo)` da linha de um upgrade.
type UpgradeTarget = (usize, Vec<f64>, Vec<f32>);

/// O alvo da linha de um upgrade, ou `None` se o upgrade não vira linha (foi
/// sorteado, ou a nota é de outro herói, ou há menos de 2 candidatos).
fn upgrade_target(
    game: &Game,
    st: &State,
    hero: u8,
    card: CardId,
    note: Option<Note>,
) -> Result<Option<UpgradeTarget>, GenerateError> {
    let Some((scored, scores)) = note else {
        return Ok(None);
    };
    if scored != hero {
        return Ok(None);
    }
    let cards: Vec<CardId> = upgrade_options(game, st, hero)
        .into_iter()
        .flatten()
        .collect();
    if cards.len() < 2 {
        return Ok(None);
    }
    let q: Option<Vec<f64>> = cards
        .iter()
        .map(|c| scores.iter().find(|(x, _)| x == c).map(|s| s.1))
        .collect();
    let q = q
        .filter(|q| q.len() == scores.len() && scores.iter().any(|(x, _)| *x == card))
        .ok_or_else(|| {
            GenerateError::Record(format!(
                "o ensaio do upgrade pontuou {scores:?}, o motor oferece {cards:?}"
            ))
        })?;
    let soft = soft_target(&q);
    Ok(Some((cards.len(), q, soft)))
}

/// `move_value_target(q, 5.0)`: `softmax(beta * q)` com o máximo tirado antes, a soma compensada
/// do `sum` do CPython e o `float32` do alvo.
fn soft_target(q: &[f64]) -> Vec<f32> {
    let top = q.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let weights: Vec<f64> = q.iter().map(|v| (UPGRADE_BETA * (v - top)).exp()).collect();
    let total = float_sum(weights.iter().copied());
    weights.iter().map(|w| (w / total) as f32).collect()
}

impl Observer for Writer {
    const WATCH: bool = true;

    fn decision(&mut self, game: &Game, st: &State, mv: &Move) {
        let note = self.notes.borrow_mut().take();
        if self.error.is_some() {
            return;
        }
        let (Move::Plan { hero, .. } | Move::Input { hero, .. }) = *mv;
        self.tracker.viewer(hero);
        match self.policy(game, st, mv, note) {
            Ok(q) => self.moves.push((*mv, q)),
            Err(e) => self.error = Some(e),
        }
    }

    fn step(&mut self, game: &Game, st: &State) {
        self.values(game, st);
    }

    fn settled(&mut self, game: &Game, st: &State) {
        self.values(game, st);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goa2::engine::Player;

    fn bits(p: &[f32]) -> Vec<u32> {
        p.iter().map(|x| x.to_bits()).collect()
    }

    /// Os bits vêm do `move_value_target` do Python passado a `np.asarray(..., dtype=np.float32)`.
    #[test]
    fn the_upgrade_target_is_the_pythons_softmax_bit_for_bit() {
        assert_eq!(
            bits(&soft_target(&[0.0, 0.0, -2.0, -2.0, 0.0, 0.0])),
            [
                0x3e7f_fe83,
                0x3e7f_fe83,
                0x373e_6ab2,
                0x373e_6ab2,
                0x3e7f_fe83,
                0x3e7f_fe83
            ]
        );
        assert_eq!(
            bits(&soft_target(&[1.0, -1.0, 0.0, 0.0])),
            [0x3f7c_95b1, 0x383b_e177, 0x3bd9_d7f1, 0x3bd9_d7f1]
        );
        assert_eq!(
            bits(&soft_target(&[0.0, 1.0, 0.0])),
            [0x3bd9_da71, 0x3f7c_9896, 0x3bd9_da71]
        );
    }

    fn request(options: Vec<Sel>, can_skip: bool) -> Request {
        let mut r = Request::new(ReqKind::SelectNumber, Player::Hero(0), "x", options);
        r.can_skip = can_skip;
        r
    }

    #[test]
    fn the_pick_skips_the_listed_skip_and_ends_with_the_can_skip_candidate() {
        let r = request(
            vec![Sel::Int(4), Sel::Choice(Choice::Skip), Sel::Int(7)],
            true,
        );
        // Os candidatos: 4, 7, SKIP.
        assert_eq!(input_pick(&r, Answer::Sel(Sel::Int(7))).ok(), Some((1, 3)));
        assert_eq!(input_pick(&r, Answer::Skip).ok(), Some((2, 3)));
        assert_eq!(
            input_pick(&r, Answer::Sel(Sel::Choice(Choice::Skip))).ok(),
            Some((2, 3))
        );
        assert!(input_pick(&r, Answer::Sel(Sel::Int(9))).is_err());
        // Sem `can_skip` a opção "SKIP" listada é um candidato como os outros.
        let r = request(vec![Sel::Int(4), Sel::Choice(Choice::Skip)], false);
        assert_eq!(
            input_pick(&r, Answer::Sel(Sel::Choice(Choice::Skip))).ok(),
            Some((1, 2))
        );
    }
}
