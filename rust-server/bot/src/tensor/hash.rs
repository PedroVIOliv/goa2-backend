//! O hash de texto das colunas `hashed` (`TensorFeatureSchema._hashed_string` do Python): um
//! texto vira um vetor de `dimension` posições com os n-gramas de caracteres, cada um por um
//! BLAKE2b de 16 bytes sobre o JSON canônico `[espaço, [[tipo, símbolo], ...]]`.
//!
//! Receita (versão 1 do esquema): os símbolos são `START`, um por caractere Unicode e `END`; para
//! cada tamanho `n` de `min_n` a `max_n` e cada janela de `n` símbolos, o índice sai dos 8 primeiros
//! bytes do digest (big-endian) módulo `dimension` e o sinal do bit de baixa ordem do 9º byte; o
//! vetor é dividido pela norma L2 em `f64` e vira `f32`.
//!
//! Sem alocação por texto conhecido: o resultado vai para um cache limitado (`MAX_CACHED`); texto
//! novo usa os buffers de `Scratch`, que ficam entre as chamadas.

use super::blake2b::blake2b;
use super::schema::{FxMap, HashedCol, SchemaError, schema_err};

/// Quantos textos distintos um cache guarda (os ids de ação e de opção do jogo são umas centenas;
/// passou disso, o texto é calculado de novo a cada vez, sem crescer).
pub const MAX_CACHED: usize = 4096;

/// Os buffers do cálculo: o JSON de cada símbolo e a carga de cada janela.
#[derive(Default)]
pub struct Scratch {
    symbols: Vec<u8>,
    ends: Vec<usize>,
    payload: Vec<u8>,
    counts: Vec<i32>,
    /// O texto de trabalho da numeração das cartas (`card_refs`): reaproveitado a cada tradução.
    pub(super) text: String,
}

/// Um cache de vetores por texto, para uma coluna.
#[derive(Default)]
pub struct HashCache {
    map: FxMap<Box<str>, Box<[f32]>>,
}

impl HashCache {
    /// O vetor do texto: do cache, ou calculado agora (e guardado enquanto houver lugar).
    pub fn vector<'a>(
        &'a mut self,
        col: &HashedCol,
        text: &str,
        scratch: &mut Scratch,
        tmp: &'a mut Vec<f32>,
    ) -> Result<&'a [f32], SchemaError> {
        if self.map.contains_key(text) {
            return Ok(&self.map[text]);
        }
        tmp.clear();
        tmp.resize(col.dimension, 0.0);
        hash_text(col, text, scratch, tmp)?;
        if self.map.len() < MAX_CACHED {
            let slot = self
                .map
                .entry(text.into())
                .or_insert_with(|| tmp.as_slice().into());
            Ok(slot)
        } else {
            Ok(tmp)
        }
    }
}

fn push_symbol(buf: &mut Vec<u8>, kind: &str, text: &str) {
    buf.extend_from_slice(b"[\"");
    buf.extend_from_slice(kind.as_bytes());
    buf.extend_from_slice(b"\",\"");
    for c in text.chars() {
        match c {
            '"' => buf.extend_from_slice(b"\\\""),
            '\\' => buf.extend_from_slice(b"\\\\"),
            '\n' => buf.extend_from_slice(b"\\n"),
            '\r' => buf.extend_from_slice(b"\\r"),
            '\t' => buf.extend_from_slice(b"\\t"),
            '\u{8}' => buf.extend_from_slice(b"\\b"),
            '\u{c}' => buf.extend_from_slice(b"\\f"),
            c if (c as u32) < 0x20 => {
                buf.extend_from_slice(format!("\\u{:04x}", c as u32).as_bytes());
            }
            c => {
                let mut utf8 = [0u8; 4];
                buf.extend_from_slice(c.encode_utf8(&mut utf8).as_bytes());
            }
        }
    }
    buf.extend_from_slice(b"\"],");
}

/// O vetor (normalizado) de `text` para a coluna `col`, em `out` (`col.dimension` posições).
pub fn hash_text(
    col: &HashedCol,
    text: &str,
    scratch: &mut Scratch,
    out: &mut [f32],
) -> Result<(), SchemaError> {
    if text.is_empty() {
        return schema_err(format!("{}: texto vazio não tem hash", col.source));
    }
    debug_assert_eq!(out.len(), col.dimension);
    let Scratch {
        symbols,
        ends,
        payload,
        counts,
        text: _,
    } = scratch;
    symbols.clear();
    ends.clear();
    ends.push(0);
    push_symbol(symbols, "BOUNDARY", "START");
    ends.push(symbols.len());
    let mut char_buf = [0u8; 4];
    for c in text.chars() {
        push_symbol(symbols, "CHARACTER", c.encode_utf8(&mut char_buf));
        ends.push(symbols.len());
    }
    push_symbol(symbols, "BOUNDARY", "END");
    ends.push(symbols.len());
    let total = ends.len() - 1;
    counts.clear();
    counts.resize(col.dimension, 0);
    let namespace = col.namespace.name();
    for size in col.min_n..=col.max_n {
        if size > total {
            break;
        }
        for start in 0..=(total - size) {
            payload.clear();
            payload.extend_from_slice(b"[\"");
            payload.extend_from_slice(namespace.as_bytes());
            payload.extend_from_slice(b"\",[");
            // O último símbolo da janela perde a vírgula de depois.
            payload.extend_from_slice(&symbols[ends[start]..ends[start + size] - 1]);
            payload.extend_from_slice(b"]]");
            let digest = blake2b(payload, 16);
            let mut head = [0u8; 8];
            head.copy_from_slice(&digest[..8]);
            let index = (u64::from_be_bytes(head) % col.dimension as u64) as usize;
            counts[index] += if digest[8] & 1 == 1 { 1 } else { -1 };
        }
    }
    let norm = counts
        .iter()
        .map(|&c| f64::from(c) * f64::from(c))
        .sum::<f64>()
        .sqrt();
    if norm == 0.0 {
        return schema_err(format!("{}: o texto gerou um vetor vazio", col.source));
    }
    for (slot, &c) in out.iter_mut().zip(counts.iter()) {
        *slot = (f64::from(c) / norm) as f32;
    }
    Ok(())
}
