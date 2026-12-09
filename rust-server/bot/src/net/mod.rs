//! A rede do bot, com a conta escrita à mão (B5): as duas cabeças do `Gen1PolicyValueModel`
//! (jogada e valor) sobre os pesos de um arquivo simples, sem nenhuma biblioteca de redes.
//!
//! Desenho em `docs/pesquisa/bot-no-rust.md` (seções 3.4, 4 e 6.2). O Python é o juiz: a conta
//! reproduz `automata/models/shared_encoder/gen1_model.py` e `model.py` (arquivo de pesos escrito
//! por `tools/conferencia/bot/exportar_rede.py`, que recusa uma arquitetura que o Rust não
//! implementa). Cada peça e cada ligação vira um vetor; duas rodadas de mensagens pelas ligações;
//! um resumo (média por tipo de peça mais o contexto); duas cabeças.
//!
//! **Um ponto de entrada só:** a folha da busca chama [`Net::value`] (ou [`Net::policy`]) com a
//! posição já traduzida ([`Position`]) e um [`Scratch`] seu, e recebe a nota. O rascunho guarda
//! todos os buffers entre as chamadas (nada é alocado por avaliação depois da primeira posição do
//! tamanho). É o único lugar que mudaria para lotes numa placa de vídeo.
//!
//! **Mesma matemática, outra ordem de somas** (por isso a conferência é por tolerância, 1e-5):
//! - cada coluna categórica já entra na primeira camada do registro como `embedding × pesos`,
//!   uma tabela `vocabulário × largura` feita ao carregar;
//! - a primeira camada de cada mensagem é linear nas três partes (origem, destino, ligação): a
//!   parte da origem e a do destino se calculam uma vez por peça, e a da ligação uma vez por tipo
//!   (ou por ligação, no tipo que tem colunas);
//! - a segunda camada da mensagem é linear e o destino só soma as mensagens: soma-se o que sai da
//!   primeira camada por destino e aplica-se a segunda camada uma vez por peça (mais a contagem
//!   vezes o viés).
//!
//! Memória: os pesos ficam transpostos (3,4 MB no `h3-b`); o rascunho de uma posição 3×3 tem
//! poucos MB e só cresce até a maior posição vista, que `Position::check` limita.

mod forward;
mod load;

pub use load::Source;

use crate::record::Row;
use std::fmt;

/// Tetos que `Net::check` impõe, somando todos os tipos: uma posição de 3×3 tem uns 1.000
/// registros e 6.000 ligações; o que passa daqui é defeito de quem traduziu. Eles limitam o
/// rascunho (no teto, uns 90 MB; numa posição real, 3 MB).
pub const MAX_RECORDS: usize = 1 << 14;
pub const MAX_EDGES: usize = 1 << 16;
pub const MAX_CANDIDATES: usize = 1 << 12;

/// Erro ao carregar a rede ou ao avaliar uma posição.
#[derive(Debug)]
pub enum NetError {
    Io(std::io::Error),
    /// O arquivo de pesos não é o que este código implementa.
    File(String),
    /// A posição não combina com a rede (larguras, vocabulário, tetos).
    Input(String),
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::File(m) => write!(f, "arquivo de pesos: {m}"),
            Self::Input(m) => write!(f, "posição: {m}"),
        }
    }
}

impl std::error::Error for NetError {}

impl From<std::io::Error> for NetError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

pub(crate) fn file_err<T>(m: impl Into<String>) -> Result<T, NetError> {
    Err(NetError::File(m.into()))
}

pub(crate) fn input_err<T>(m: impl Into<String>) -> Result<T, NetError> {
    Err(NetError::Input(m.into()))
}

/// A forma de um tipo de registro (peça, ligação, candidato ou contexto): o nome, as colunas
/// numéricas (cada uma com a sua marca de válida) e o vocabulário de cada coluna categórica.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KindShape {
    pub name: String,
    pub numeric: usize,
    pub vocab: Vec<usize>,
}

/// Uma camada linear guardada transposta (`entrada × saída`), com viés opcional.
struct Linear {
    wt: Vec<f32>,
    bias: Vec<f32>,
}

/// O `_RecordEncoder` do Python: `[1, numérico, válido, embeddings] → camada → ReLU → camada`, com
/// a primeira camada aberta em colunas (a constante, o numérico, o válido e uma tabela por coluna
/// categórica).
struct Encoder {
    shape: KindShape,
    width: usize,
    base: Vec<f32>,
    w_num: Vec<f32>,
    w_valid: Vec<f32>,
    cat: Vec<Vec<f32>>,
    second: Linear,
}

/// A mensagem de um tipo de ligação: a primeira camada aberta em origem, destino e ligação.
struct Message {
    w_src: Vec<f32>,
    w_dst: Vec<f32>,
    w_edge: Vec<f32>,
    b1: Vec<f32>,
    second: Linear,
}

/// A atualização de um tipo de peça: `valor + ReLU(W·[valor, média das mensagens] + b)`.
struct Update {
    w_val: Vec<f32>,
    w_agg: Vec<f32>,
    bias: Vec<f32>,
}

struct Layer {
    messages: Vec<Message>,
    updates: Vec<Update>,
}

/// A rede carregada: só leitura, pode ser compartilhada entre threads.
pub struct Net {
    token_width: usize,
    state_width: usize,
    candidate_width: usize,
    tokens: Vec<Encoder>,
    edges: Vec<Encoder>,
    candidates: Vec<Encoder>,
    decision: Encoder,
    value_context: Encoder,
    layers: Vec<Layer>,
    state1: Linear,
    state2: Linear,
    /// `policy_head.0` aberta: candidato, alvo, "alvo válido" e estado.
    pol_cand: Vec<f32>,
    pol_target: Vec<f32>,
    pol_valid: Vec<f32>,
    pol_state: Vec<f32>,
    pol_bias: Vec<f32>,
    pol_out: Vec<f32>,
    pol_out_bias: f32,
    val1: Linear,
    val_out: Vec<f32>,
    val_out_bias: f32,
    candidate_numeric: usize,
    candidate_categorical: usize,
    decision_digest: String,
    value_digest: String,
    model_digest: String,
    source: Source,
    /// Só o x86_64 tem um caminho a mais (AVX2) para desligar.
    #[cfg_attr(not(target_arch = "x86_64"), allow(dead_code))]
    portable: bool,
}

impl Net {
    /// Os tipos de peça, na ordem do esquema (o índice que as ligações e os alvos usam).
    pub fn tokens(&self) -> impl Iterator<Item = &KindShape> {
        self.tokens.iter().map(|e| &e.shape)
    }

    /// Os tipos de ligação, na ordem do esquema.
    pub fn relationships(&self) -> impl Iterator<Item = &KindShape> {
        self.edges.iter().map(|e| &e.shape)
    }

    /// Os tipos de candidato, na ordem do esquema (o `kind_indices` do `.npz`).
    pub fn candidate_kinds(&self) -> impl Iterator<Item = &KindShape> {
        self.candidates.iter().map(|e| &e.shape)
    }

    /// O contexto da decisão (cabeça de jogada) e o do valor.
    pub fn decision_context(&self) -> &KindShape {
        &self.decision.shape
    }

    pub fn value_context(&self) -> &KindShape {
        &self.value_context.shape
    }

    /// A largura das colunas numéricas e categóricas da tabela de candidatos (a maior de todos os
    /// tipos; cada tipo lê as primeiras que ele declara).
    pub fn candidate_widths(&self) -> (usize, usize) {
        (self.candidate_numeric, self.candidate_categorical)
    }

    /// Os digests dos dois esquemas de tensores que o modelo foi treinado com (vão no `meta.json`).
    pub fn schema_digests(&self) -> (&str, &str) {
        (&self.decision_digest, &self.value_digest)
    }

    /// O digest do modelo (o do `manifest.json`).
    pub fn model_digest(&self) -> &str {
        &self.model_digest
    }

    /// Com `true`, a conta não usa as instruções AVX2 mesmo que a CPU tenha: é o caminho dos
    /// outros processadores (Mac, Pi), para conferir e medir aqui. O resultado é o mesmo.
    pub fn set_portable(&mut self, portable: bool) {
        self.portable = portable;
    }

    /// Quantos bytes os pesos ocupam na memória (as tabelas de embedding já foram dobradas na
    /// primeira camada, então é um pouco diferente do arquivo).
    pub fn weight_bytes(&self) -> usize {
        let lin = |l: &Linear| l.wt.len() + l.bias.len();
        let enc = |e: &Encoder| {
            e.base.len()
                + e.w_num.len()
                + e.w_valid.len()
                + e.cat.iter().map(Vec::len).sum::<usize>()
                + lin(&e.second)
        };
        let n = self.tokens.iter().map(enc).sum::<usize>()
            + self.edges.iter().map(enc).sum::<usize>()
            + self.candidates.iter().map(enc).sum::<usize>()
            + enc(&self.decision)
            + enc(&self.value_context)
            + self
                .layers
                .iter()
                .map(|l| {
                    l.messages
                        .iter()
                        .map(|m| {
                            m.w_src.len()
                                + m.w_dst.len()
                                + m.w_edge.len()
                                + m.b1.len()
                                + lin(&m.second)
                        })
                        .sum::<usize>()
                        + l.updates
                            .iter()
                            .map(|u| u.w_val.len() + u.w_agg.len() + u.bias.len())
                            .sum::<usize>()
                })
                .sum::<usize>()
            + lin(&self.state1)
            + lin(&self.state2)
            + self.pol_cand.len()
            + self.pol_target.len()
            + self.pol_valid.len()
            + self.pol_state.len()
            + self.pol_bias.len()
            + self.pol_out.len()
            + lin(&self.val1)
            + self.val_out.len()
            + 2;
        n * 4
    }
}

/// Os registros de um tipo: `rows` linhas, em ordem de linha. As larguras vêm da rede
/// (`KindShape::numeric` e o número de colunas categóricas); `numeric` e `valid` têm
/// `rows × largura numérica`, `categorical` tem `rows × colunas categóricas`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Table {
    pub rows: usize,
    pub numeric: Vec<f32>,
    pub valid: Vec<bool>,
    pub categorical: Vec<u32>,
}

impl Table {
    pub fn clear(&mut self) {
        self.rows = 0;
        self.numeric.clear();
        self.valid.clear();
        self.categorical.clear();
    }
}

/// As ligações de um tipo: as colunas de cada uma (se o tipo tem) e os extremos. `source` e
/// `target` são linhas da tabela do tipo de peça `source_kind`/`target_kind` (o índice do
/// esquema). Uma ligação com extremo fora da posição não conta, como no Python.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Edges {
    pub table: Table,
    pub source: Vec<u32>,
    pub target: Vec<u32>,
    pub source_kind: Vec<u8>,
    pub target_kind: Vec<u8>,
}

impl Edges {
    pub fn clear(&mut self) {
        self.table.clear();
        self.source.clear();
        self.target.clear();
        self.source_kind.clear();
        self.target_kind.clear();
    }
}

/// Os candidatos da decisão (cabeça de jogada), na ordem do motor. A tabela tem a largura
/// numérica e categórica **máxima** (`Net::candidate_widths`); `kind` é o índice do tipo e
/// `target` a peça a que o candidato se refere (a primeira referência dele), se houver.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Candidates {
    pub table: Table,
    pub kind: Vec<u8>,
    pub target: Vec<Option<(u8, u32)>>,
}

impl Candidates {
    pub fn clear(&mut self) {
        self.table.clear();
        self.kind.clear();
        self.target.clear();
    }
}

/// Uma posição traduzida, pronta para a rede. Os vetores guardam a capacidade entre as posições:
/// `clear` e preencher de novo não aloca.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Position {
    /// Um por tipo de peça, na ordem de `Net::tokens`.
    pub tokens: Vec<Table>,
    /// Um por tipo de ligação, na ordem de `Net::relationships`.
    pub edges: Vec<Edges>,
    /// Uma linha: o contexto da decisão (para `policy`) ou o do valor (para `value`).
    pub context: Table,
    /// Só para `policy`.
    pub candidates: Candidates,
}

impl Position {
    /// Uma posição vazia com uma tabela para cada tipo da rede.
    pub fn new(net: &Net) -> Self {
        Self {
            tokens: vec![Table::default(); net.tokens.len()],
            edges: vec![Edges::default(); net.edges.len()],
            context: Table::default(),
            candidates: Candidates::default(),
        }
    }

    pub fn clear(&mut self) {
        self.tokens.iter_mut().for_each(Table::clear);
        self.edges.iter_mut().for_each(Edges::clear);
        self.context.clear();
        self.candidates.clear();
    }

    /// Lê uma linha do `.npz` (a saída de `record::split_rows`, sem enchimento) como posição: o
    /// contexto é `d/*` (cabeça de jogada) ou `v/*` (valor), e os candidatos, `c/*`. É a ponte
    /// entre os tensores do treino e a rede, para os testes de conferência.
    pub fn from_row(net: &Net, row: &Row, policy: bool) -> Result<Self, NetError> {
        let get = |k: &str| {
            row.iter()
                .find(|(n, _)| n == k)
                .map(|(_, a)| a)
                .ok_or_else(|| NetError::Input(format!("a linha não tem {k}")))
        };
        let table = |prefix: &str, masked: bool| -> Result<Table, NetError> {
            let rows = get(&format!("{prefix}/mask"))?;
            let bad = |e: crate::npz::NpzError| NetError::Input(format!("{prefix}: {e}"));
            let mask = rows.bools().map_err(bad)?;
            if masked && mask.iter().any(|&m| !m) {
                return input_err(format!("{prefix}: linha com enchimento (use split_rows)"));
            }
            let categorical = get(&format!("{prefix}/categorical"))?
                .i64s()
                .map_err(bad)?
                .iter()
                .map(|&v| u32::try_from(v).unwrap_or(u32::MAX))
                .collect();
            Ok(Table {
                rows: mask.len(),
                numeric: get(&format!("{prefix}/numeric"))?
                    .f32s()
                    .map_err(bad)?
                    .to_vec(),
                valid: get(&format!("{prefix}/numeric_valid"))?
                    .bools()
                    .map_err(bad)?
                    .to_vec(),
                categorical,
            })
        };
        let bad = |e: crate::npz::NpzError| NetError::Input(e.to_string());
        let mut pos = Self::new(net);
        for (k, shape) in net.tokens().enumerate() {
            pos.tokens[k] = table(&format!("t/{}", shape.name), true)?;
        }
        for (k, shape) in net.relationships().enumerate() {
            let prefix = format!("r/{}", shape.name);
            let ints = |name: &str| -> Result<Vec<i64>, NetError> {
                Ok(get(&format!("{prefix}/{name}"))?
                    .i64s()
                    .map_err(bad)?
                    .to_vec())
            };
            let index = |v: Vec<i64>| -> Vec<u32> {
                v.into_iter()
                    .map(|i| u32::try_from(i).unwrap_or(u32::MAX))
                    .collect()
            };
            let kind = |v: Vec<i64>| -> Vec<u8> {
                v.into_iter()
                    .map(|i| u8::try_from(i).unwrap_or(u8::MAX))
                    .collect()
            };
            pos.edges[k] = Edges {
                table: table(&prefix, true)?,
                source: index(ints("source_indices")?),
                target: index(ints("target_indices")?),
                source_kind: kind(ints("source_kind_indices")?),
                target_kind: kind(ints("target_kind_indices")?),
            };
        }
        pos.context = table(if policy { "d" } else { "v" }, true)?;
        if policy {
            let mut c = Candidates {
                table: table("c", true)?,
                ..Candidates::default()
            };
            let ints = |name: &str| -> Result<&[i64], NetError> {
                get(&format!("c/{name}"))?.i64s().map_err(bad)
            };
            let (kinds, idx, tkind) = (
                ints("kind_indices")?,
                ints("target_indices")?,
                ints("target_kind_indices")?,
            );
            let valid = get("c/target_valid")?.bools().map_err(bad)?;
            for i in 0..c.table.rows {
                c.kind.push(u8::try_from(kinds[i]).unwrap_or(u8::MAX));
                c.target.push(if valid[i] {
                    Some((
                        u8::try_from(tkind[i]).unwrap_or(u8::MAX),
                        u32::try_from(idx[i]).unwrap_or(u32::MAX),
                    ))
                } else {
                    None
                });
            }
            pos.candidates = c;
        }
        Ok(pos)
    }
}

pub use forward::Scratch;
