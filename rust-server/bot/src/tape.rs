//! Uma partida gravada pelo Python tocada como agente: o modo "guiado" da conferência.
//!
//! O `Tape` responde cada decisão com a gravada e, antes, confere o que o Rust oferece com o que o
//! Python viu: a mão do planejamento, as opções do pedido **na ordem crua** (o `selection_value` de
//! cada uma), se pode pular e, no upgrade, os pares de cartas de cada herói. Diferença vira texto em
//! `mismatches` (o primeiro erro aponta a decisão em que nasce); a partida segue com a resposta
//! gravada, ou para (o condutor acusa decisão ilegal) se ela nem existe no que o Rust oferece.
//! O formato de cada fixture é lido por quem usa (`bot/tests/`): aqui só o que a conferência pede.

use crate::agent::{Agent, Answer, Ask, Plan};
use goa2::domain::state::{Game, State};
use goa2::domain::wire::selection_json;
use goa2::engine::ReqKind;
use goa2::engine::end_phase::upgrade_options;
use serde_json::Value;

/// O que o Python viu numa decisão.
#[derive(Clone, Debug)]
pub enum Seen {
    /// Planejamento: os ids das cartas da mão, na ordem da mão.
    Hand(Vec<String>),
    /// Um pedido comum: o tipo (`CHOOSE_ACTION`...), as opções na ordem crua e se pode pular.
    Options {
        kind: String,
        options: Vec<Value>,
        can_skip: bool,
    },
    /// `UPGRADE_PHASE`: por herói que ainda deve upgrade, na ordem do pedido, os pares de cartas.
    Upgrades(Vec<(String, Vec<[String; 2]>)>),
}

/// Uma decisão gravada.
#[derive(Clone, Debug)]
pub struct Recorded {
    /// O herói que decidiu (`decision.hero_id`).
    pub who: String,
    pub seen: Seen,
    /// A resposta: `["COMMIT", carta]`, `["PASS", null]`..., ou o `selection` do pedido.
    pub answer: Value,
}

/// A fita: as decisões na ordem e o que não bateu.
pub struct Tape {
    decisions: Vec<Recorded>,
    next: usize,
    /// O que o Rust ofereceu de diferente do gravado, uma frase por diferença (no máximo 20).
    pub mismatches: Vec<String>,
}

impl Tape {
    pub fn new(decisions: Vec<Recorded>) -> Tape {
        Tape {
            decisions,
            next: 0,
            mismatches: Vec::new(),
        }
    }

    /// Quantas decisões já foram tocadas.
    pub fn played(&self) -> usize {
        self.next
    }

    /// Quantas a fita tem.
    pub fn len(&self) -> usize {
        self.decisions.len()
    }

    pub fn is_empty(&self) -> bool {
        self.decisions.is_empty()
    }

    fn mismatch(&mut self, what: String) {
        if self.mismatches.len() < 20 {
            self.mismatches
                .push(format!("decisão {}: {what}", self.next));
        }
    }

    fn take(&mut self) -> Option<Recorded> {
        let rec = self.decisions.get(self.next).cloned();
        if rec.is_none() {
            self.mismatch("a fita acabou antes da partida".into());
        }
        rec
    }
}

fn card_ids(game: &Game, cards: &[goa2::domain::state::CardId]) -> Vec<String> {
    cards
        .iter()
        .map(|c| game.cards[*c as usize].id.clone())
        .collect()
}

impl Agent for Tape {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        let Some(rec) = self.take() else {
            return Plan::Pass;
        };
        let id = &game.heroes[hero as usize].id;
        if rec.who != *id {
            self.mismatch(format!("decide {id}, gravado {}", rec.who));
        }
        match &rec.seen {
            Seen::Hand(hand) => {
                let mine = card_ids(game, &st.heroes[hero as usize].hand);
                if mine != *hand {
                    self.mismatch(format!("mão de {id}: Rust {mine:?}, gravado {hand:?}"));
                }
            }
            other => self.mismatch(format!("o Python viu {other:?}, o Rust pede planejamento")),
        }
        self.next += 1;
        let answer = rec.answer.as_array().map(Vec::as_slice).unwrap_or_default();
        let card = answer.get(1).and_then(Value::as_str);
        match (answer.first().and_then(Value::as_str), card) {
            (Some("COMMIT"), Some(c)) => match game.card_by_id(c) {
                Some(c) => Plan::Commit(c),
                None => {
                    self.mismatch(format!("carta {c} desconhecida"));
                    Plan::Pass
                }
            },
            (Some("FINISH"), _) => Plan::Finish,
            _ => Plan::Pass,
        }
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let rec = self.take()?;
        let id = &game.heroes[ask.owner as usize].id;
        if rec.who != *id {
            self.mismatch(format!("decide {id}, gravado {}", rec.who));
        }
        self.next += 1;
        let request = ask.request;
        match &rec.seen {
            Seen::Options {
                kind,
                options,
                can_skip,
            } => {
                if request.kind.name() != kind {
                    self.mismatch(format!("pedido {}, gravado {kind}", request.kind.name()));
                }
                let mine: Vec<Value> = request
                    .options
                    .iter()
                    .map(|o| selection_json(game, st, o))
                    .collect();
                if mine != *options {
                    self.mismatch(format!(
                        "opções de {kind}: Rust {} gravadas {}",
                        short(&mine),
                        short(options)
                    ));
                }
                if request.can_skip != *can_skip {
                    self.mismatch(format!(
                        "pode pular em {kind}: Rust {}, gravado {can_skip}",
                        request.can_skip
                    ));
                }
                match mine.iter().position(|m| *m == rec.answer) {
                    Some(at) => Some(Answer::Sel(request.options[at])),
                    None if rec.answer == "SKIP" && request.can_skip => Some(Answer::Skip),
                    None => None,
                }
            }
            Seen::Upgrades(expected) => {
                if request.kind != ReqKind::UpgradePhase {
                    self.mismatch(format!(
                        "o Python viu upgrade, o Rust pede {}",
                        request.kind.name()
                    ));
                    return None;
                }
                let mine: Vec<(String, Vec<[String; 2]>)> = st
                    .pending_upgrades
                    .iter()
                    .filter(|(_, remaining)| *remaining > 0)
                    .map(|(h, _)| {
                        let pairs = upgrade_options(game, st, *h)
                            .into_iter()
                            .map(|[a, b]| {
                                [
                                    game.cards[a as usize].id.clone(),
                                    game.cards[b as usize].id.clone(),
                                ]
                            })
                            .collect();
                        (game.heroes[*h as usize].id.clone(), pairs)
                    })
                    .collect();
                if mine != *expected {
                    self.mismatch(format!(
                        "ofertas de upgrade: Rust {mine:?}, gravado {expected:?}"
                    ));
                }
                let hero_id = rec.answer.get("hero_id")?.as_str()?;
                let card_id = rec.answer.get("card_id")?.as_str()?;
                let hero = game.heroes.iter().position(|h| h.id == hero_id)? as u8;
                Some(Answer::Upgrade {
                    hero,
                    card: game.card_by_id(card_id)?,
                })
            }
            Seen::Hand(_) => {
                self.mismatch("o Python viu planejamento, o Rust pede um pedido".into());
                None
            }
        }
    }
}

/// O começo de uma lista de valores, para a mensagem não virar um parágrafo.
fn short(values: &[Value]) -> String {
    let head: Vec<String> = values.iter().take(8).map(Value::to_string).collect();
    let more = values.len().saturating_sub(8);
    format!(
        "[{}{}] ({} no total)",
        head.join(", "),
        if more > 0 { ", ..." } else { "" },
        values.len()
    )
}
