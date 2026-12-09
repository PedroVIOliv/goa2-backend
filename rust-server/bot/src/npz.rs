//! `.npz` e `.npy`: o formato que o `np.savez_compressed` grava e o treino lê (B6).
//!
//! Um `.npz` é um zip em que cada tensor é um arquivo `<chave>.npy` comprimido com deflate. Aqui
//! ficam só os três tipos que o gerador grava (`float32`, `int64`, `bool`), em ordem de linha (C),
//! e o zip de 32 bits (cada pedaço tem uns 200 KB). O escritor reproduz o que o numpy faz: o
//! mesmo `.npy` byte a byte (versão 1.0, cabeçalho preenchido até 64 bytes), data 1980-01-01 no
//! zip, as chaves na ordem recebida. Só os bytes do deflate podem diferir (outro compressor).
//!
//! Referência: `numpy/lib/_format_impl.py` e `automata/training/native_npz.py`.

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use std::fmt;
use std::io::{self, Read, Write};

/// Erro de leitura ou escrita: de E/S, ou de um arquivo que não é o que o gerador grava.
#[derive(Debug)]
pub enum NpzError {
    Io(io::Error),
    Format(String),
}

impl fmt::Display for NpzError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "{e}"),
            Self::Format(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for NpzError {}

impl From<io::Error> for NpzError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn bad<T>(msg: impl Into<String>) -> Result<T, NpzError> {
    Err(NpzError::Format(msg.into()))
}

/// Os elementos de um tensor, em ordem de linha.
#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    F32(Vec<f32>),
    I64(Vec<i64>),
    Bool(Vec<bool>),
}

/// Um tensor: forma e elementos.
#[derive(Clone, Debug, PartialEq)]
pub struct Array {
    pub shape: Vec<usize>,
    pub data: Data,
}

impl Array {
    /// Confere que a forma e o número de elementos combinam.
    pub fn new(shape: Vec<usize>, data: Data) -> Result<Array, NpzError> {
        let n: usize = shape.iter().product();
        let len = data.len();
        if n != len {
            return bad(format!("forma {shape:?} pede {n} elementos, vieram {len}"));
        }
        Ok(Array { shape, data })
    }

    /// O número de elementos.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.len() == 0
    }

    /// O tamanho em bytes dos elementos (sem o cabeçalho do `.npy`).
    pub fn bytes(&self) -> usize {
        self.data.len() * self.data.item_size()
    }

    pub fn f32s(&self) -> Result<&[f32], NpzError> {
        match &self.data {
            Data::F32(v) => Ok(v),
            _ => bad("esperava float32"),
        }
    }

    pub fn i64s(&self) -> Result<&[i64], NpzError> {
        match &self.data {
            Data::I64(v) => Ok(v),
            _ => bad("esperava int64"),
        }
    }

    pub fn bools(&self) -> Result<&[bool], NpzError> {
        match &self.data {
            Data::Bool(v) => Ok(v),
            _ => bad("esperava bool"),
        }
    }

    /// `true` se for ponto flutuante com algum valor que não é finito.
    pub fn has_non_finite(&self) -> bool {
        matches!(&self.data, Data::F32(v) if v.iter().any(|x| !x.is_finite()))
    }

    /// Os bytes de um `.npy` (versão 1.0), como o numpy grava.
    pub fn to_npy(&self) -> Vec<u8> {
        let shape = match self.shape.as_slice() {
            [] => "()".to_string(),
            [n] => format!("({n},)"),
            dims => format!(
                "({})",
                dims.iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        };
        let header = format!(
            "{{'descr': '{}', 'fortran_order': False, 'shape': {shape}, }}",
            self.data.descr()
        );
        // `_wrap_header`: o cabeçalho (com o `\n` final) termina num múltiplo de 64 bytes.
        let hlen = header.len() + 1;
        let pad = 64 - ((10 + hlen) % 64);
        let mut out = Vec::with_capacity(10 + hlen + pad + self.bytes());
        out.extend_from_slice(b"\x93NUMPY\x01\x00");
        out.extend_from_slice(&((hlen + pad) as u16).to_le_bytes());
        out.extend_from_slice(header.as_bytes());
        out.resize(out.len() + pad, b' ');
        out.push(b'\n');
        match &self.data {
            Data::F32(v) => v
                .iter()
                .for_each(|x| out.extend_from_slice(&x.to_le_bytes())),
            Data::I64(v) => v
                .iter()
                .for_each(|x| out.extend_from_slice(&x.to_le_bytes())),
            Data::Bool(v) => out.extend(v.iter().map(|&b| u8::from(b))),
        }
        out
    }

    /// Lê um `.npy` (versões 1.0 a 3.0, só `<f4`, `<i8` e `|b1`, em ordem de linha).
    pub fn from_npy(bytes: &[u8]) -> Result<Array, NpzError> {
        if bytes.len() < 10 || &bytes[..6] != b"\x93NUMPY" {
            return bad("não é um .npy");
        }
        let (hstart, hlen) = match bytes[6] {
            1 => (10, usize::from(u16::from_le_bytes([bytes[8], bytes[9]]))),
            2 | 3 if bytes.len() >= 12 => (
                12,
                u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize,
            ),
            v => return bad(format!(".npy versão {v} desconhecida")),
        };
        let body = hstart + hlen;
        let Some(header) = bytes
            .get(hstart..body)
            .and_then(|h| std::str::from_utf8(h).ok())
        else {
            return bad("cabeçalho do .npy truncado");
        };
        let descr = quoted_after(header, "'descr':")?;
        if !header.contains("'fortran_order': False") {
            return bad("só ordem de linha (fortran_order: False)");
        }
        let shape = shape_of(header)?;
        let n: usize = shape.iter().product();
        let raw = &bytes[body..];
        let want = |size: usize| {
            if raw.len() == n * size {
                Ok(())
            } else {
                bad(format!(
                    "{} bytes de dados, a forma {shape:?} pede {}",
                    raw.len(),
                    n * size
                ))
            }
        };
        let data = match descr {
            "<f4" => {
                want(4)?;
                Data::F32(
                    raw.as_chunks::<4>()
                        .0
                        .iter()
                        .map(|c| f32::from_le_bytes(*c))
                        .collect(),
                )
            }
            "<i8" => {
                want(8)?;
                Data::I64(
                    raw.as_chunks::<8>()
                        .0
                        .iter()
                        .map(|c| i64::from_le_bytes(*c))
                        .collect(),
                )
            }
            "|b1" => {
                want(1)?;
                Data::Bool(raw.iter().map(|&b| b != 0).collect())
            }
            other => return bad(format!("tipo {other:?} não suportado")),
        };
        Ok(Array { shape, data })
    }
}

impl Data {
    pub fn len(&self) -> usize {
        match self {
            Self::F32(v) => v.len(),
            Self::I64(v) => v.len(),
            Self::Bool(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn item_size(&self) -> usize {
        match self {
            Self::F32(_) => 4,
            Self::I64(_) => 8,
            Self::Bool(_) => 1,
        }
    }

    fn descr(&self) -> &'static str {
        match self {
            Self::F32(_) => "<f4",
            Self::I64(_) => "<i8",
            Self::Bool(_) => "|b1",
        }
    }
}

/// O texto entre aspas simples depois de `key` no cabeçalho do `.npy`.
fn quoted_after<'a>(header: &'a str, key: &str) -> Result<&'a str, NpzError> {
    let Some(at) = header.find(key) else {
        return bad(format!("cabeçalho sem {key}"));
    };
    let rest = &header[at + key.len()..];
    let Some(open) = rest.find('\'') else {
        return bad("cabeçalho do .npy malformado");
    };
    let rest = &rest[open + 1..];
    match rest.find('\'') {
        Some(close) => Ok(&rest[..close]),
        None => bad("cabeçalho do .npy malformado"),
    }
}

fn shape_of(header: &str) -> Result<Vec<usize>, NpzError> {
    let Some(at) = header.find("'shape':") else {
        return bad("cabeçalho sem 'shape'");
    };
    let rest = &header[at..];
    let (Some(open), Some(close)) = (rest.find('('), rest.find(')')) else {
        return bad("'shape' malformado");
    };
    rest[open + 1..close]
        .split(',')
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(|d| {
            d.parse::<usize>()
                .map_err(|_| NpzError::Format(format!("dimensão {d:?} inválida")))
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// zip

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
/// 1980-01-01 00:00:00, a data que o numpy põe em todo arquivo (reprodutível).
const DOS_DATE: u16 = 0x0021;

fn u16_at(b: &[u8], at: usize) -> Result<u16, NpzError> {
    match b.get(at..at + 2) {
        Some(s) => Ok(u16::from_le_bytes([s[0], s[1]])),
        None => bad("zip truncado"),
    }
}

fn u32_at(b: &[u8], at: usize) -> Result<u32, NpzError> {
    match b.get(at..at + 4) {
        Some(s) => Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]])),
        None => bad("zip truncado"),
    }
}

/// Os arquivos de um zip (só deflate ou armazenado, sem zip64), na ordem do diretório central,
/// já descomprimidos e com o CRC conferido.
pub fn read_zip(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, NpzError> {
    // O registro final fica nos últimos 22 bytes (mais o comentário, que o numpy não escreve).
    let floor = bytes.len().saturating_sub(22 + 65_535);
    let Some(end) = (floor..=bytes.len().saturating_sub(22))
        .rev()
        .find(|&i| u32_at(bytes, i).is_ok_and(|s| s == END))
    else {
        return bad("zip sem registro final");
    };
    let count = usize::from(u16_at(bytes, end + 10)?);
    let mut at = u32_at(bytes, end + 16)? as usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if u32_at(bytes, at)? != CENTRAL {
            return bad("diretório central malformado");
        }
        let method = u16_at(bytes, at + 10)?;
        let (crc, csize, usize_, offset) = (
            u32_at(bytes, at + 16)?,
            u32_at(bytes, at + 20)?,
            u32_at(bytes, at + 24)?,
            u32_at(bytes, at + 42)?,
        );
        if [csize, usize_, offset].contains(&u32::MAX) {
            return bad("zip64 não suportado");
        }
        let (nlen, xlen, clen) = (
            usize::from(u16_at(bytes, at + 28)?),
            usize::from(u16_at(bytes, at + 30)?),
            usize::from(u16_at(bytes, at + 32)?),
        );
        let Some(name) = bytes
            .get(at + 46..at + 46 + nlen)
            .and_then(|n| std::str::from_utf8(n).ok())
        else {
            return bad("nome de arquivo inválido no zip");
        };
        at += 46 + nlen + xlen + clen;

        let local = offset as usize;
        if u32_at(bytes, local)? != LOCAL {
            return bad(format!("{name}: cabeçalho local malformado"));
        }
        let start = local
            + 30
            + usize::from(u16_at(bytes, local + 26)?)
            + usize::from(u16_at(bytes, local + 28)?);
        let Some(packed) = bytes.get(start..start + csize as usize) else {
            return bad(format!("{name}: dados truncados"));
        };
        let mut raw = Vec::with_capacity(usize_ as usize);
        match method {
            0 => raw.extend_from_slice(packed),
            8 => {
                DeflateDecoder::new(packed)
                    .take(u64::from(usize_) + 1)
                    .read_to_end(&mut raw)?;
            }
            m => return bad(format!("{name}: método de compressão {m} não suportado")),
        }
        let mut sum = Crc::new();
        sum.update(&raw);
        if raw.len() != usize_ as usize || sum.sum() != crc {
            return bad(format!("{name}: tamanho ou CRC não conferem"));
        }
        out.push((name.to_string(), raw));
    }
    Ok(out)
}

/// Um `.npz`: as chaves (sem o `.npy`) e os tensores, na ordem do arquivo.
pub fn read_npz(bytes: &[u8]) -> Result<Vec<(String, Array)>, NpzError> {
    read_zip(bytes)?
        .into_iter()
        .map(|(name, raw)| {
            let Some(key) = name.strip_suffix(".npy") else {
                return bad(format!("{name}: esperava um .npy"));
            };
            Ok((
                key.to_string(),
                Array::from_npy(&raw).map_err(|e| NpzError::Format(format!("{key}: {e}")))?,
            ))
        })
        .collect()
}

/// Escreve um zip arquivo a arquivo, deflate no nível padrão do zlib (6), sem guardar nada além
/// do diretório central (um registro pequeno por arquivo).
pub struct ZipWriter<W: Write> {
    out: W,
    pos: u64,
    files: Vec<Done>,
    packed: Vec<u8>,
}

struct Done {
    name: String,
    crc: u32,
    csize: u32,
    size: u32,
    offset: u32,
}

impl<W: Write> ZipWriter<W> {
    pub fn new(out: W) -> Self {
        Self {
            out,
            pos: 0,
            files: Vec::new(),
            packed: Vec::new(),
        }
    }

    /// Comprime `raw` e grava como o arquivo `name`.
    pub fn add(&mut self, name: &str, raw: &[u8]) -> Result<(), NpzError> {
        let too_big =
            |what: &str| NpzError::Format(format!("{name}: {what} passa de 4 GiB (zip64)"));
        let size = u32::try_from(raw.len()).map_err(|_| too_big("o arquivo"))?;
        let offset = u32::try_from(self.pos).map_err(|_| too_big("o zip"))?;
        let nlen =
            u16::try_from(name.len()).map_err(|_| NpzError::Format("nome longo demais".into()))?;
        let mut crc = Crc::new();
        crc.update(raw);
        self.packed.clear();
        let mut enc = DeflateEncoder::new(std::mem::take(&mut self.packed), Compression::new(6));
        enc.write_all(raw)?;
        self.packed = enc.finish()?;
        let csize =
            u32::try_from(self.packed.len()).map_err(|_| too_big("o arquivo comprimido"))?;

        let mut head = Vec::with_capacity(30 + name.len());
        head.extend_from_slice(&LOCAL.to_le_bytes());
        head.extend_from_slice(&20u16.to_le_bytes()); // versão necessária
        head.extend_from_slice(&0u16.to_le_bytes()); // flags
        head.extend_from_slice(&8u16.to_le_bytes()); // deflate
        head.extend_from_slice(&0u16.to_le_bytes()); // hora
        head.extend_from_slice(&DOS_DATE.to_le_bytes());
        head.extend_from_slice(&crc.sum().to_le_bytes());
        head.extend_from_slice(&csize.to_le_bytes());
        head.extend_from_slice(&size.to_le_bytes());
        head.extend_from_slice(&nlen.to_le_bytes());
        head.extend_from_slice(&0u16.to_le_bytes()); // extra
        head.extend_from_slice(name.as_bytes());
        self.out.write_all(&head)?;
        self.out.write_all(&self.packed)?;
        self.pos += (head.len() + self.packed.len()) as u64;
        self.files.push(Done {
            name: name.to_string(),
            crc: crc.sum(),
            csize,
            size,
            offset,
        });
        Ok(())
    }

    /// Grava o diretório central e devolve o destino.
    pub fn finish(mut self) -> Result<W, NpzError> {
        let count = u16::try_from(self.files.len())
            .map_err(|_| NpzError::Format("arquivos demais (zip64)".into()))?;
        let start = u32::try_from(self.pos)
            .map_err(|_| NpzError::Format("o zip passa de 4 GiB (zip64)".into()))?;
        let mut dir = Vec::new();
        for f in &self.files {
            dir.extend_from_slice(&CENTRAL.to_le_bytes());
            dir.extend_from_slice(&0x0314u16.to_le_bytes()); // criado no Unix, versão 2.0
            dir.extend_from_slice(&20u16.to_le_bytes());
            dir.extend_from_slice(&0u16.to_le_bytes());
            dir.extend_from_slice(&8u16.to_le_bytes());
            dir.extend_from_slice(&0u16.to_le_bytes());
            dir.extend_from_slice(&DOS_DATE.to_le_bytes());
            dir.extend_from_slice(&f.crc.to_le_bytes());
            dir.extend_from_slice(&f.csize.to_le_bytes());
            dir.extend_from_slice(&f.size.to_le_bytes());
            dir.extend_from_slice(&(f.name.len() as u16).to_le_bytes());
            dir.extend_from_slice(&[0; 8]); // extra, comentário, disco, atributos internos
            dir.extend_from_slice(&0u32.to_le_bytes()); // atributos externos
            dir.extend_from_slice(&f.offset.to_le_bytes());
            dir.extend_from_slice(f.name.as_bytes());
        }
        let size = dir.len() as u32;
        dir.extend_from_slice(&END.to_le_bytes());
        dir.extend_from_slice(&[0; 4]); // discos
        dir.extend_from_slice(&count.to_le_bytes());
        dir.extend_from_slice(&count.to_le_bytes());
        dir.extend_from_slice(&size.to_le_bytes());
        dir.extend_from_slice(&start.to_le_bytes());
        dir.extend_from_slice(&0u16.to_le_bytes()); // comentário
        self.out.write_all(&dir)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// Grava um `.npz` inteiro (as chaves na ordem recebida, cada uma com o sufixo `.npy`).
pub fn write_npz<W: Write>(out: W, arrays: &[(String, Array)]) -> Result<W, NpzError> {
    let mut zip = ZipWriter::new(out);
    for (key, array) in arrays {
        zip.add(&format!("{key}.npy"), &array.to_npy())?;
    }
    zip.finish()
}
