//! A gravação de uma partida para o treino (B6): `policy-NNNNN.npz`, `value-NNNNN.npz` e `meta.json`.
//!
//! Referência: `NpzGameRecorder` em `automata/training/native_npz.py` e o `meta.json` do gerador
//! de produção (`gen1_selfplay_npz.py`, `native_generation.py`). O treino (`train_gen1_npz.py`)
//! lê só os tensores e, do `meta.json`, `format`, os dois digests de esquema, `winner` e as
//! contagens de linhas e pedaços.
//!
//! Uma linha é a lista de tensores de uma posição, com a primeira dimensão 1 (`[1, R, ...]`; os
//! de uma dimensão só, `[1]`), na ordem das chaves do gerador do Python. O gravador junta até
//! `CHUNK_ROWS` (64) linhas por tipo, completa até o maior `R` de cada chave (-1 nos campos de
//! índice, 0 no resto) e grava o pedaço. **Memória:** no máximo `2 × CHUNK_ROWS` linhas de até
//! `MAX_ROW_BYTES` ficam na memória, e cada pedaço sai chave a chave (o pico a mais é um tensor
//! empilhado, uns poucos MB); a pasta só aparece (renomeada) com a partida terminada.

use crate::npz::{Array, Data, NpzError, ZipWriter, read_npz};
use serde::Serialize;
use serde_json::{Map, Value};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

/// Linhas por pedaço. Não mude: cada pedaço pesa igual num passo de treino.
pub const CHUNK_ROWS: usize = 64;
/// O teto de uma linha na memória (uma posição de 3×3 tem uns 230 KB). Acima disso é defeito de
/// quem traduziu a posição, e a gravação recusa em vez de crescer.
pub const MAX_ROW_BYTES: usize = 1 << 20;
/// O `format` do `meta.json`.
pub const FORMAT: &str = "goa2-gen1-npz-v1";

/// Os campos que guardam índices: o enchimento deles é -1 (`_INDEX_FIELDS` do Python).
const INDEX_FIELDS: [&str; 7] = [
    "references",
    "reference_kind_indices",
    "source_indices",
    "target_indices",
    "source_kind_indices",
    "target_kind_indices",
    "kind_indices",
];

/// Uma linha: os tensores de uma posição, na ordem das chaves.
pub type Row = Vec<(String, Array)>;

/// Qual das duas cabeças a linha alimenta.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Head {
    /// `policy-NNNNN.npz`: uma linha por decisão, com o alvo `policy_targets`.
    Policy,
    /// `value-NNNNN.npz`: uma linha por fronteira estável e por espectador, com `red`.
    Value,
}

impl Head {
    fn name(self) -> &'static str {
        match self {
            Head::Policy => "policy",
            Head::Value => "value",
        }
    }
}

/// O fim da partida, como o `record_outcome` do Python o recebe.
#[derive(Clone, Debug)]
pub struct Finish<'a> {
    /// `"RED"` ou `"BLUE"`. O gerador só publica partida com vencedor (`None` é de quem grava
    /// partida cortada, como o material do B0).
    pub winner: Option<&'a str>,
    pub rounds: u32,
    /// A identidade da partida (`game`, com `game_id` dentro): texto próprio do gerador Rust.
    pub game: Value,
    /// Chaves que vão depois das contagens e dos digests (o `partial` do material do B0).
    pub trailing: Vec<(String, Value)>,
}

/// Grava uma partida. Em qualquer saída sem `finish` a pasta escondida é apagada.
pub struct GameRecorder {
    target: PathBuf,
    pending: PathBuf,
    meta: Vec<(String, Value)>,
    digests: (String, String),
    rows: [Vec<Row>; 2],
    counts: [usize; 2],
    chunks: [usize; 2],
    boundaries: usize,
    done: bool,
}

impl GameRecorder {
    /// `directory` não pode existir. `meta` são as chaves que vêm antes de `format` (`red`, `blue`,
    /// `split`, `world_seed`, `agent`, `moves`...), na ordem; `digests` são os dos dois esquemas
    /// (`decision_schema_digest`, `value_schema_digest`, que o arquivo da rede traz).
    pub fn new(
        directory: &Path,
        meta: Vec<(String, Value)>,
        digests: (String, String),
    ) -> Result<Self, NpzError> {
        if directory.exists() {
            return Err(NpzError::Format(format!(
                "a partida já existe: {}",
                directory.display()
            )));
        }
        let (Some(parent), Some(name)) = (directory.parent(), directory.file_name()) else {
            return Err(NpzError::Format("pasta sem nome".into()));
        };
        fs::create_dir_all(parent)?;
        let mut pending = None;
        for n in 0..1000 {
            let candidate = parent.join(format!(
                ".{}.{}-{n}",
                name.to_string_lossy(),
                std::process::id()
            ));
            match fs::create_dir(&candidate) {
                Ok(()) => {
                    pending = Some(candidate);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        let Some(pending) = pending else {
            return Err(NpzError::Format(
                "sem nome livre para a pasta escondida".into(),
            ));
        };
        Ok(Self {
            target: directory.to_path_buf(),
            pending,
            meta,
            digests,
            rows: [
                Vec::with_capacity(CHUNK_ROWS),
                Vec::with_capacity(CHUNK_ROWS),
            ],
            counts: [0; 2],
            chunks: [0; 2],
            boundaries: 0,
            done: false,
        })
    }

    /// Mais uma chave do `meta.json` (antes de `format`), como o `add_meta` do Python.
    pub fn add_meta(&mut self, key: &str, value: Value) {
        match self.meta.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => self.meta.push((key.to_string(), value)),
        }
    }

    /// Uma fronteira estável (o `boundaries` do `meta.json`); as linhas dela entram por `push`.
    pub fn boundary(&mut self) {
        self.boundaries += 1;
    }

    /// Guarda uma linha; ao chegar a 64, grava o pedaço.
    pub fn push(&mut self, head: Head, row: Row) -> Result<(), NpzError> {
        let mut bytes = 0;
        for (key, array) in &row {
            if array.has_non_finite() {
                return Err(NpzError::Format(format!(
                    "tensor {key} com valor não finito ({})",
                    head.name()
                )));
            }
            bytes += array.bytes();
        }
        if bytes > MAX_ROW_BYTES {
            return Err(NpzError::Format(format!(
                "linha de {bytes} bytes passa do teto de {MAX_ROW_BYTES}"
            )));
        }
        let h = head as usize;
        self.rows[h].push(row);
        self.counts[h] += 1;
        if self.rows[h].len() >= CHUNK_ROWS {
            self.flush(head)?;
        }
        Ok(())
    }

    /// O que está esperando para virar pedaço (para o teste do teto de memória).
    pub fn pending_rows(&self) -> usize {
        self.rows[0].len() + self.rows[1].len()
    }

    /// Grava o que falta, escreve o `meta.json` e publica a pasta (renomeia a escondida).
    pub fn finish(mut self, fin: Finish<'_>) -> Result<(), NpzError> {
        self.flush(Head::Policy)?;
        self.flush(Head::Value)?;
        let mut meta = Map::new();
        for (k, v) in &self.meta {
            meta.insert(k.clone(), v.clone());
        }
        let game_id = fin.game.get("game_id").cloned().unwrap_or(Value::Null);
        for (k, v) in [
            ("format", Value::from(FORMAT)),
            ("game_id", game_id),
            ("game", fin.game),
            ("winner", fin.winner.map_or(Value::Null, Value::from)),
            ("rounds", Value::from(fin.rounds)),
            ("policy_rows", Value::from(self.counts[0])),
            ("value_rows", Value::from(self.counts[1])),
            ("policy_chunks", Value::from(self.chunks[0])),
            ("value_chunks", Value::from(self.chunks[1])),
            ("boundaries", Value::from(self.boundaries)),
            (
                "decision_schema_digest",
                Value::from(self.digests.0.as_str()),
            ),
            ("value_schema_digest", Value::from(self.digests.1.as_str())),
        ] {
            meta.insert(k.to_string(), v);
        }
        for (k, v) in fin.trailing {
            meta.insert(k, v);
        }
        // `json.dumps(meta, indent=1)` do Python: um espaço por nível.
        let mut text = Vec::new();
        let mut ser = serde_json::Serializer::with_formatter(
            &mut text,
            serde_json::ser::PrettyFormatter::with_indent(b" "),
        );
        Value::Object(meta)
            .serialize(&mut ser)
            .map_err(|e| NpzError::Format(e.to_string()))?;
        fs::write(self.pending.join("meta.json"), text)?;
        fs::rename(&self.pending, &self.target)?;
        self.done = true;
        Ok(())
    }

    fn flush(&mut self, head: Head) -> Result<(), NpzError> {
        let h = head as usize;
        if self.rows[h].is_empty() {
            return Ok(());
        }
        let path = self
            .pending
            .join(format!("{}-{:05}.npz", head.name(), self.chunks[h]));
        let mut zip = ZipWriter::new(BufWriter::new(File::create(path)?));
        let rows = &self.rows[h];
        for position in 0..rows[0].len() {
            let key = &rows[0][position].0;
            let stacked = stack(key, rows, position)?;
            zip.add(&format!("{key}.npy"), &stacked.to_npy())?;
        }
        zip.finish()?.flush()?;
        self.chunks[h] += 1;
        self.rows[h].clear();
        Ok(())
    }
}

impl Drop for GameRecorder {
    fn drop(&mut self) {
        if !self.done {
            // Só a pasta escondida que este gravador criou.
            let _ = fs::remove_dir_all(&self.pending);
        }
    }
}

/// `stack_rows` do Python para uma chave: as linhas empilhadas na primeira dimensão, a segunda
/// completada até a maior (-1 nos campos de índice, 0 no resto); as de uma dimensão só, juntadas.
fn stack(key: &str, rows: &[Row], position: usize) -> Result<Array, NpzError> {
    let mut parts = Vec::with_capacity(rows.len());
    for row in rows {
        match row.get(position) {
            Some((k, array)) if k == key => parts.push(array),
            _ => {
                return Err(NpzError::Format(format!(
                    "as linhas do pedaço não têm as mesmas chaves ({key})"
                )));
            }
        }
    }
    let first = &parts[0].shape;
    let same_kind =
        |a: &Array| std::mem::discriminant(&a.data) == std::mem::discriminant(&parts[0].data);
    if parts
        .iter()
        .any(|a| a.shape.len() != first.len() || !same_kind(a))
    {
        return Err(NpzError::Format(format!(
            "{key}: as linhas diferem no tipo ou no número de dimensões"
        )));
    }
    if first.len() <= 1 {
        let total: usize = parts.iter().map(|a| a.len()).sum();
        let data = match &parts[0].data {
            Data::F32(_) => Data::F32(collect(&parts, total, |d| match d {
                Data::F32(v) => Some(v),
                _ => None,
            })),
            Data::I64(_) => Data::I64(collect(&parts, total, |d| match d {
                Data::I64(v) => Some(v),
                _ => None,
            })),
            Data::Bool(_) => Data::Bool(collect(&parts, total, |d| match d {
                Data::Bool(v) => Some(v),
                _ => None,
            })),
        };
        return Array::new(vec![total], data);
    }
    let rest = &first[2..];
    if parts.iter().any(|a| &a.shape[2..] != rest) {
        return Err(NpzError::Format(format!(
            "{key}: as linhas diferem nas últimas dimensões"
        )));
    }
    let size = parts.iter().map(|a| a.shape[1]).max().unwrap_or(0);
    let batch: usize = parts.iter().map(|a| a.shape[0]).sum();
    let inner: usize = rest.iter().product();
    let index = INDEX_FIELDS.contains(&key.rsplit('/').next().unwrap_or(key));
    let shape = [vec![batch, size], rest.to_vec()].concat();
    let data = match &parts[0].data {
        Data::F32(_) => Data::F32(pad(
            &parts,
            batch * size * inner,
            size * inner,
            0.0,
            |d| match d {
                Data::F32(v) => Some(v),
                _ => None,
            },
        )),
        Data::I64(_) => Data::I64(pad(
            &parts,
            batch * size * inner,
            size * inner,
            if index { -1 } else { 0 },
            |d| match d {
                Data::I64(v) => Some(v),
                _ => None,
            },
        )),
        Data::Bool(_) => Data::Bool(pad(
            &parts,
            batch * size * inner,
            size * inner,
            false,
            |d| match d {
                Data::Bool(v) => Some(v),
                _ => None,
            },
        )),
    };
    Array::new(shape, data)
}

fn collect<T: Copy>(parts: &[&Array], total: usize, get: fn(&Data) -> Option<&Vec<T>>) -> Vec<T> {
    let mut out = Vec::with_capacity(total);
    for p in parts {
        out.extend_from_slice(get(&p.data).map_or(&[][..], |v| v));
    }
    out
}

/// Copia cada linha para o seu lugar numa grade de `stride` elementos por item, enchendo o resto.
fn pad<T: Copy>(
    parts: &[&Array],
    total: usize,
    stride: usize,
    fill: T,
    get: fn(&Data) -> Option<&Vec<T>>,
) -> Vec<T> {
    let mut out = vec![fill; total];
    let mut at = 0;
    for p in parts {
        let src: &[T] = get(&p.data).map_or(&[][..], |v| v);
        let d0 = p.shape[0];
        let per_item = src.len().checked_div(d0).unwrap_or(0);
        for j in 0..d0 {
            out[(at + j) * stride..][..per_item].copy_from_slice(&src[j * per_item..][..per_item]);
        }
        at += d0;
    }
    out
}

/// O inverso do empilhamento, para ler um pedaço linha a linha: corta cada tensor na primeira
/// dimensão e tira o enchimento da segunda pela máscara da linha (`<grupo>/mask`; `policy_targets`
/// usa `c/mask`; `red` é de uma dimensão e vai inteiro). A máscara é um prefixo (o enchimento só
/// vem no fim).
pub fn split_rows(arrays: &[(String, Array)]) -> Result<Vec<Row>, NpzError> {
    let find = |k: &str| arrays.iter().find(|(name, _)| name == k).map(|(_, a)| a);
    let Some(n) = arrays.first().and_then(|(_, a)| a.shape.first().copied()) else {
        return Ok(Vec::new());
    };
    let mut rows: Vec<Row> = (0..n).map(|_| Vec::with_capacity(arrays.len())).collect();
    for (key, array) in arrays {
        if array.shape.first() != Some(&n) {
            return Err(NpzError::Format(format!(
                "{key}: primeira dimensão diferente das outras"
            )));
        }
        let group = if key == "policy_targets" {
            Some("c".to_string())
        } else {
            key.rsplit_once('/').map(|(g, _)| g.to_string())
        };
        let mask = match (&group, array.shape.len()) {
            (Some(g), d) if d >= 2 => find(&format!("{g}/mask")),
            _ => None,
        };
        let per_item: usize = array.shape.iter().skip(1).product();
        let rest: usize = array.shape.iter().skip(2).product();
        for (i, row) in rows.iter_mut().enumerate() {
            let size = match (mask, array.shape.len()) {
                (Some(m), _) => m.bools()?[i * array.shape[1]..][..array.shape[1]]
                    .iter()
                    .filter(|&&b| b)
                    .count(),
                (None, d) if d >= 2 => array.shape[1],
                _ => 0,
            };
            let (shape, lo, len) = if array.shape.len() >= 2 {
                let shape = [vec![1, size], array.shape[2..].to_vec()].concat();
                (shape, i * per_item, size * rest)
            } else {
                (vec![1], i, 1)
            };
            let data = match &array.data {
                Data::F32(v) => Data::F32(v[lo..lo + len].to_vec()),
                Data::I64(v) => Data::I64(v[lo..lo + len].to_vec()),
                Data::Bool(v) => Data::Bool(v[lo..lo + len].to_vec()),
            };
            row.push((key.clone(), Array::new(shape, data)?));
        }
    }
    Ok(rows)
}

/// Lê uma partida gravada (pelo Python ou por este gravador) e a grava de novo com o
/// `GameRecorder`: as linhas voltam sem o enchimento, os pedaços de 64 e o enchimento são refeitos
/// e o `meta.json` sai com as mesmas chaves, na mesma ordem. É a ida e volta que o teste e o
/// `examples/regravar_npz.rs` conferem. Devolve o número de linhas. Para os decimais do
/// `meta.json` não perderem 1 ULP, quem chama compila o `serde_json` com `float_roundtrip` (o
/// teste e o exemplo compilam, pelas `dev-dependencies`).
pub fn rewrite_game(src: &Path, dst: &Path) -> Result<usize, NpzError> {
    let bad = |m: &str| NpzError::Format(format!("{}: {m}", src.display()));
    let meta: Value = serde_json::from_str(&fs::read_to_string(src.join("meta.json"))?)
        .map_err(|e| bad(&e.to_string()))?;
    let object = meta
        .as_object()
        .ok_or_else(|| bad("meta.json não é um objeto"))?;
    let text = |k: &str| {
        object
            .get(k)
            .and_then(Value::as_str)
            .ok_or_else(|| bad(&format!("sem {k}")))
    };
    let count = |k: &str| {
        object
            .get(k)
            .and_then(Value::as_u64)
            .ok_or_else(|| bad(&format!("sem {k}")))
    };
    let position = |k: &str| {
        object
            .keys()
            .position(|x| x == k)
            .ok_or_else(|| bad(&format!("sem {k}")))
    };
    let take = |from: usize, to: usize| -> Vec<(String, Value)> {
        object
            .iter()
            .skip(from)
            .take(to.saturating_sub(from))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    };
    let digests = (
        text("decision_schema_digest")?.to_string(),
        text("value_schema_digest")?.to_string(),
    );
    let mut rec = GameRecorder::new(dst, take(0, position("format")?), digests)?;
    for _ in 0..count("boundaries")? {
        rec.boundary();
    }
    let mut rows = 0;
    for (head, prefix) in [(Head::Policy, "policy"), (Head::Value, "value")] {
        for i in 0..count(&format!("{prefix}_chunks"))? {
            let bytes = fs::read(src.join(format!("{prefix}-{i:05}.npz")))?;
            for row in split_rows(&read_npz(&bytes)?)? {
                rec.push(head, row)?;
                rows += 1;
            }
        }
    }
    rec.finish(Finish {
        winner: object.get("winner").and_then(Value::as_str),
        rounds: u32::try_from(count("rounds")?).map_err(|_| bad("rounds"))?,
        game: object.get("game").cloned().unwrap_or(Value::Null),
        trailing: take(position("value_schema_digest")? + 1, object.len()),
    })?;
    Ok(rows)
}
