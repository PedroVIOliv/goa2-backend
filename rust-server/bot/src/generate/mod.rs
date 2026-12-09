//! O gerador de partidas (B10): o `gen1_selfplay_npz.py --hybrid` em Rust.
//!
//! Referência: `automata/scripts/gen1_selfplay_npz.py` (o plano, o laço, a retomada),
//! `automata/training/native_generation.py` (`generate_npz_game`, `_hybrid_agent`,
//! `_PlayedRootRecorder`, `_HeuristicChoiceRecorder`) e `automata/training/native_npz.py` (o que se
//! grava). Desenho em `docs/pesquisa/bot-no-rust.md`, seção 8.
//!
//! - `seed`: as sementes dos times (SHA-256) e a identidade da partida;
//! - `plan`: quais partidas (heróis, formato, semente, pasta) a partir das opções;
//! - `agent`: o agente de produção, um `SearchBot` hybrid por time;
//! - `arena`: o portão do gerador, o agente contra a regra de bolso pura;
//! - `league`: the league (`liga`), styles of the rule of thumb (or searches built on them) playing
//!   each other on the same seeds, with the seats swapped;
//! - `writer`: o observador que grava as linhas de jogada e de valor e a lista de lances;
//! - `game`: uma partida inteira, do `create` à pasta publicada;
//! - `run`: as threads, a retomada e o registro das partidas quebradas.
//!
//! **Memória.** Cada thread toca uma partida por vez, e uma partida segura: os dois times (árvore
//! de no máximo `simulações + 1` nós e espaços reaproveitados, três regras de bolso, uma folha com
//! a rede), o gravador (no máximo `2 × CHUNK_ROWS` linhas esperando, cada uma de até `MAX_ROW_BYTES`)
//! e o estado. Nada guarda o que veio das partidas anteriores e nada cresce com o número de
//! partidas: os pesos da rede são uma cópia só para todas as threads.
//!
//! **Os cadernos de texto.** No Python, o que a regra de bolso aprende lendo o texto de uma carta
//! (`_PLAIN_TEXT_EFFECTS` e dois outros) fica em dicionários globais do processo, que todos os
//! agentes leem e escrevem, e `_PLAIN_TEXT_EFFECTS` não é puro (a Crimson Trail, por exemplo, abre
//! com um passo ou com outro conforme os pontos de nascimento vazios, e a primeira vez vale para
//! sempre). Aqui são de uma partida (`Memos`, uma por partida, dividida pelas seis regras de
//! bolso dos dois times): o resultado de uma semente não depende de qual partida a thread jogou
//! antes nem da retomada. As partidas do Python que dependem do que os trabalhadores jogaram
//! antes (processo de vários jogos) não se refazem; uma partida num processo novo, sim.

pub mod agent;
pub mod arena;
pub mod game;
pub mod league;
pub mod plan;
pub mod run;
pub mod seed;
pub mod writer;

use crate::driver::DriveError;
use crate::net::{Net, NetError};
use crate::npz::NpzError;
use crate::search::{SearchConfig, SearchError};
use crate::tensor::plan::TranslateError;
use crate::tensor::schema::{SchemaError, Schemas};
use goa2::data::HeroDef;
use goa2::domain::state::GameType;
use goa2::error::SetupError;
use serde_json::json;
use std::fmt;
use std::sync::Arc;

/// O que quebra uma partida ou o gerador. O texto é o que vai para `falhas.jsonl`.
#[derive(Debug)]
pub enum GenerateError {
    /// Opção de linha de comando ou plano que não vale.
    Option(String),
    /// A partida, o modelo ou os esquemas não montam.
    Setup(String),
    /// A tradução da posição ou a escrita do `.npz` falhou.
    Record(String),
    /// A busca de um time falhou (a partida é descartada).
    Search(String),
    /// O condutor recusou uma decisão ou o motor recusou a entrada.
    Drive(String),
    /// A partida acabou de um jeito que o gerador não publica sem erro (sem vencedor, pânico).
    Game(String),
    /// O disco.
    Io(String),
}

impl fmt::Display for GenerateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (kind, text) = match self {
            GenerateError::Option(t) => ("opção", t),
            GenerateError::Setup(t) => ("montagem", t),
            GenerateError::Record(t) => ("gravação", t),
            GenerateError::Search(t) => ("busca", t),
            GenerateError::Drive(t) => ("partida", t),
            GenerateError::Game(t) => ("jogo", t),
            GenerateError::Io(t) => ("disco", t),
        };
        write!(f, "{kind}: {text}")
    }
}

impl std::error::Error for GenerateError {}

macro_rules! from_error {
    ($($from:ty => $variant:ident),* $(,)?) => {$(
        impl From<$from> for GenerateError {
            fn from(e: $from) -> GenerateError {
                GenerateError::$variant(e.to_string())
            }
        }
    )*};
}

from_error! {
    NpzError => Record,
    TranslateError => Record,
    SchemaError => Setup,
    NetError => Setup,
    SetupError => Setup,
    SearchError => Search,
    DriveError => Drive,
    std::io::Error => Io,
}

/// O que todas as partidas e threads dividem: o modelo (uma cópia dos pesos), os esquemas, os
/// heróis e a identidade da geração. Só leitura.
pub struct Shared {
    pub net: Arc<Net>,
    pub schemas: Schemas,
    pub heroes: Vec<HeroDef>,
    pub namespace: String,
    /// Simulações por decisão (9 na produção).
    pub iterations: u32,
    pub map: String,
    pub game_type: GameType,
    /// O teto de rodadas da partida (`--max-rounds`, 40 na produção).
    pub max_rounds: u16,
    /// O teto de voltas do laço (`max_steps` de `generate_npz_game`, 50 000).
    pub max_steps: u32,
    pub generation_id: String,
    pub source_revision: String,
    pub dirty_tree_hash: String,
    /// O digest do modelo que julga as folhas (`source_model_digest`).
    pub model_digest: String,
}

impl Shared {
    /// O `search_config_id` desta geração: o SHA-256 do que configura a busca (a configuração, o
    /// modo de folha e a receita das sementes).
    pub fn search_config_id(&self) -> String {
        let c = SearchConfig::production(self.iterations);
        let identity = json!({"search_config": {
            "iterations": c.iterations,
            "uct_c": c.uct_c,
            "puct_c": c.puct_c,
            "root_puct_c": c.root_puct_c,
            "widening_c": c.widening_c,
            "widening_alpha": c.widening_alpha,
            "root_widening_c": c.root_widening_c,
            "root_widening_alpha": c.root_widening_alpha,
            "cutoff_limit": c.cutoff_rounds,
            "cutoff_unit": "ROUND",
            "max_advance_steps": c.max_advance_steps,
            "max_advance_transitions": c.max_advance_transitions,
            "max_forced_decisions": c.max_forced_decisions,
            "use_prior": c.use_prior,
            "evidence_z": c.evidence_z,
            "skip_settled_roots": c.skip_settled_roots,
            "leaf_mode": "BOUNDED_CONTINUATION",
            "seed": {"recipe": seed::SEED_RECIPE, "scope": "per-side SEARCH stream"},
        }});
        seed::sha256_hex(&seed::canonical(&identity))
    }

    /// O `generator_config_id`: o SHA-256 do que descreve o gerador (o modelo, a receita das
    /// sementes, os tetos e o `search_config_id`).
    pub fn generator_config_id(&self) -> String {
        let identity = json!({
            "implementation": "goa2-bot-rust",
            "generator": "HYBRID",
            "teacher": {"kind": "GEN1_PARENT", "source_model_digest": self.model_digest},
            "seed_derivation": seed::SEED_RECIPE,
            "random_stream_namespace": self.namespace,
            "max_steps": self.max_steps,
            "max_rounds": self.max_rounds,
            "search_config_id": self.search_config_id(),
        });
        seed::sha256_hex(&seed::canonical(&identity))
    }
}
