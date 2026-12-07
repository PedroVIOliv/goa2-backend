//! Os erros que o motor devolve em vez de quebrar: entrada de jogador que ele não consegue
//! interpretar, dado de fora que não pôde ser lido e partida que não pôde ser criada.
//!
//! Defeito do próprio motor (invariante quebrada) e trecho ainda não portado (`not_ported!`)
//! continuam sendo pânico: não são entrada.

use crate::engine::{ReqKind, Sel};
use crate::state::{CardId, EntityId, Phase};
use std::fmt;
use std::path::PathBuf;

/// Entrada de jogador que o motor não consegue interpretar. O estado não muda.
#[derive(Clone, Debug, PartialEq)]
pub enum InputError {
    /// Nenhum passo espera resposta.
    NoPendingRequest,
    /// Resposta de um tipo que este pedido não lê (ex.: casa onde se pede carta).
    WrongKind {
        request: ReqKind,
        answer: Sel,
    },
    /// Resposta do tipo certo que não estava entre as opções. Só sai com a checagem de
    /// `engine::REJECT_ANSWERS_OUTSIDE_THE_OFFER` ligada.
    NotOffered(Sel),
    UnknownEntity(EntityId),
    UnknownCard(CardId),
    UnknownHero(u8),
    /// Carta ou passe fora do planejamento.
    NotPlanning(Phase),
    /// O herói já jogou a carta (ou passou) neste turno.
    AlreadyCommitted(u8),
    CardNotInHand {
        hero: u8,
        card: CardId,
    },
    /// Passar com cartas na mão.
    HandNotEmpty {
        hero: u8,
    },
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InputError::NoPendingRequest => write!(f, "nenhum passo espera resposta"),
            InputError::WrongKind { request, answer } => {
                write!(
                    f,
                    "o pedido {} não lê a resposta {answer:?}",
                    request.name()
                )
            }
            InputError::NotOffered(answer) => {
                write!(f, "a resposta {answer:?} não está entre as opções")
            }
            InputError::UnknownEntity(e) => write!(f, "a entidade {e} não existe"),
            InputError::UnknownCard(c) => write!(f, "a carta {c} não existe"),
            InputError::UnknownHero(h) => write!(f, "o herói {h} não existe"),
            InputError::NotPlanning(phase) => {
                write!(f, "a partida não está no planejamento ({})", phase.name())
            }
            InputError::AlreadyCommitted(h) => write!(f, "o herói {h} já jogou neste turno"),
            InputError::CardNotInHand { hero, card } => {
                write!(f, "a carta {card} não está na mão do herói {hero}")
            }
            InputError::HandNotEmpty { hero } => {
                write!(f, "o herói {hero} não pode passar com cartas na mão")
            }
        }
    }
}

impl std::error::Error for InputError {}

/// Dado de fora (mapa, heróis, tabela de efeitos) que não pôde ser lido.
#[derive(Debug)]
pub enum DataError {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// `name` diz que arquivo ou dado embutido é.
    Json {
        name: String,
        source: serde_json::Error,
    },
    /// O JSON do mapa foi lido, mas o mapa não fecha (zona repetida, casa inválida...).
    Map { map: String, problem: String },
    /// Não há mapa embutido com este nome.
    UnknownMap(String),
}

impl fmt::Display for DataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DataError::Io { path, source } => write!(f, "{}: {source}", path.display()),
            DataError::Json { name, source } => write!(f, "{name}: JSON inválido: {source}"),
            DataError::Map { map, problem } => write!(f, "mapa {map}: {problem}"),
            DataError::UnknownMap(map) => write!(f, "mapa {map}: não existe"),
        }
    }
}

impl std::error::Error for DataError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DataError::Io { source, .. } => Some(source),
            DataError::Json { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// A partida não pôde ser criada com estes dados.
#[derive(Debug)]
pub enum SetupError {
    Data(DataError),
    UnknownHero(String),
    /// Herói de várias peças: ainda não existe no Rust.
    MultiPieceHero(String),
    NoFreeSpawn(String),
    /// O mapa tem este número de faixas; só 1 ou 2 têm configuração de partida.
    Lanes(usize),
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SetupError::Data(e) => e.fmt(f),
            SetupError::UnknownHero(name) => write!(f, "herói {name} não existe"),
            SetupError::MultiPieceHero(name) => {
                write!(f, "{name}: herói de várias peças ainda não existe no Rust")
            }
            SetupError::NoFreeSpawn(name) => write!(f, "sem nascimento livre para {name}"),
            SetupError::Lanes(n) => write!(f, "mapa com {n} faixas: só 1 ou 2"),
        }
    }
}

impl std::error::Error for SetupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            SetupError::Data(e) => Some(e),
            _ => None,
        }
    }
}

impl From<DataError> for SetupError {
    fn from(e: DataError) -> SetupError {
        SetupError::Data(e)
    }
}
