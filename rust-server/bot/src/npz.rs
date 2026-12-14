//! `.npz` and `.npy`: the format that `np.savez_compressed` writes and training reads (B6).
//!
//! An `.npz` is a zip in which each tensor is a `<key>.npy` file compressed with deflate. Here
//! only the three types the generator writes are kept (`float32`, `int64`, `bool`), in row (C) order,
//! and the 32-bit zip (each chunk is about 200 KB). The writer reproduces what numpy does: the
//! same `.npy` byte for byte (version 1.0, header padded to 64 bytes), date 1980-01-01 in the
//! zip, the keys in the order received. Only the deflate bytes may differ (another compressor).
//!
//! Reference: `numpy/lib/_format_impl.py` and `automata/training/native_npz.py`.

use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::{Compression, Crc};
use std::fmt;
use std::io::{self, Read, Write};

/// Read or write error: from I/O, or from a file that is not what the generator writes.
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

/// A tensor's elements, in row order.
#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    F32(Vec<f32>),
    I64(Vec<i64>),
    Bool(Vec<bool>),
}

/// A tensor: shape and elements.
#[derive(Clone, Debug, PartialEq)]
pub struct Array {
    pub shape: Vec<usize>,
    pub data: Data,
}

impl Array {
    /// Checks that the shape and the number of elements match.
    pub fn new(shape: Vec<usize>, data: Data) -> Result<Array, NpzError> {
        let n: usize = shape.iter().product();
        let len = data.len();
        if n != len {
            return bad(format!("shape {shape:?} needs {n} elements, got {len}"));
        }
        Ok(Array { shape, data })
    }

    /// The number of elements.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn is_empty(&self) -> bool {
        self.data.len() == 0
    }

    /// The size in bytes of the elements (without the `.npy` header).
    pub fn bytes(&self) -> usize {
        self.data.len() * self.data.item_size()
    }

    pub fn f32s(&self) -> Result<&[f32], NpzError> {
        match &self.data {
            Data::F32(v) => Ok(v),
            _ => bad("expected float32"),
        }
    }

    pub fn i64s(&self) -> Result<&[i64], NpzError> {
        match &self.data {
            Data::I64(v) => Ok(v),
            _ => bad("expected int64"),
        }
    }

    pub fn bools(&self) -> Result<&[bool], NpzError> {
        match &self.data {
            Data::Bool(v) => Ok(v),
            _ => bad("expected bool"),
        }
    }

    /// `true` if it is floating point with some value that is not finite.
    pub fn has_non_finite(&self) -> bool {
        matches!(&self.data, Data::F32(v) if v.iter().any(|x| !x.is_finite()))
    }

    /// The bytes of a `.npy` (version 1.0), as numpy writes it.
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
        // `_wrap_header`: the header (with the final `\n`) ends at a multiple of 64 bytes.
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

    /// Reads a `.npy` (versions 1.0 to 3.0, only `<f4`, `<i8` and `|b1`, in row order).
    pub fn from_npy(bytes: &[u8]) -> Result<Array, NpzError> {
        if bytes.len() < 10 || &bytes[..6] != b"\x93NUMPY" {
            return bad("not an .npy");
        }
        let (hstart, hlen) = match bytes[6] {
            1 => (10, usize::from(u16::from_le_bytes([bytes[8], bytes[9]]))),
            2 | 3 if bytes.len() >= 12 => (
                12,
                u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize,
            ),
            v => return bad(format!("unknown .npy version {v}")),
        };
        let body = hstart + hlen;
        let Some(header) = bytes
            .get(hstart..body)
            .and_then(|h| std::str::from_utf8(h).ok())
        else {
            return bad("truncated .npy header");
        };
        let descr = quoted_after(header, "'descr':")?;
        if !header.contains("'fortran_order': False") {
            return bad("only row order (fortran_order: False)");
        }
        let shape = shape_of(header)?;
        let n: usize = shape.iter().product();
        let raw = &bytes[body..];
        let want = |size: usize| {
            if raw.len() == n * size {
                Ok(())
            } else {
                bad(format!(
                    "{} bytes of data, shape {shape:?} needs {}",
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
            other => return bad(format!("type {other:?} not supported")),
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

/// The text between single quotes after `key` in the `.npy` header.
fn quoted_after<'a>(header: &'a str, key: &str) -> Result<&'a str, NpzError> {
    let Some(at) = header.find(key) else {
        return bad(format!("header without {key}"));
    };
    let rest = &header[at + key.len()..];
    let Some(open) = rest.find('\'') else {
        return bad("malformed .npy header");
    };
    let rest = &rest[open + 1..];
    match rest.find('\'') {
        Some(close) => Ok(&rest[..close]),
        None => bad("malformed .npy header"),
    }
}

fn shape_of(header: &str) -> Result<Vec<usize>, NpzError> {
    let Some(at) = header.find("'shape':") else {
        return bad("header without 'shape'");
    };
    let rest = &header[at..];
    let (Some(open), Some(close)) = (rest.find('('), rest.find(')')) else {
        return bad("malformed 'shape'");
    };
    rest[open + 1..close]
        .split(',')
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(|d| {
            d.parse::<usize>()
                .map_err(|_| NpzError::Format(format!("invalid dimension {d:?}")))
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// zip

const LOCAL: u32 = 0x0403_4b50;
const CENTRAL: u32 = 0x0201_4b50;
const END: u32 = 0x0605_4b50;
/// 1980-01-01 00:00:00, the date numpy puts on every file (reproducible).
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

/// The files of a zip (only deflate or stored, no zip64), in the central directory's order,
/// already decompressed and with the CRC checked.
pub fn read_zip(bytes: &[u8]) -> Result<Vec<(String, Vec<u8>)>, NpzError> {
    // The final record sits in the last 22 bytes (plus the comment, which numpy does not write).
    let floor = bytes.len().saturating_sub(22 + 65_535);
    let Some(end) = (floor..=bytes.len().saturating_sub(22))
        .rev()
        .find(|&i| u32_at(bytes, i).is_ok_and(|s| s == END))
    else {
        return bad("zip without an end record");
    };
    let count = usize::from(u16_at(bytes, end + 10)?);
    let mut at = u32_at(bytes, end + 16)? as usize;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        if u32_at(bytes, at)? != CENTRAL {
            return bad("malformed central directory");
        }
        let method = u16_at(bytes, at + 10)?;
        let (crc, csize, usize_, offset) = (
            u32_at(bytes, at + 16)?,
            u32_at(bytes, at + 20)?,
            u32_at(bytes, at + 24)?,
            u32_at(bytes, at + 42)?,
        );
        if [csize, usize_, offset].contains(&u32::MAX) {
            return bad("zip64 not supported");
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
            return bad("invalid file name in the zip");
        };
        at += 46 + nlen + xlen + clen;

        let local = offset as usize;
        if u32_at(bytes, local)? != LOCAL {
            return bad(format!("{name}: malformed local header"));
        }
        let start = local
            + 30
            + usize::from(u16_at(bytes, local + 26)?)
            + usize::from(u16_at(bytes, local + 28)?);
        let Some(packed) = bytes.get(start..start + csize as usize) else {
            return bad(format!("{name}: truncated data"));
        };
        let mut raw = Vec::with_capacity(usize_ as usize);
        match method {
            0 => raw.extend_from_slice(packed),
            8 => {
                DeflateDecoder::new(packed)
                    .take(u64::from(usize_) + 1)
                    .read_to_end(&mut raw)?;
            }
            m => return bad(format!("{name}: compression method {m} not supported")),
        }
        let mut sum = Crc::new();
        sum.update(&raw);
        if raw.len() != usize_ as usize || sum.sum() != crc {
            return bad(format!("{name}: size or CRC do not match"));
        }
        out.push((name.to_string(), raw));
    }
    Ok(out)
}

/// An `.npz`: the keys (without the `.npy`) and the tensors, in the file's order.
pub fn read_npz(bytes: &[u8]) -> Result<Vec<(String, Array)>, NpzError> {
    read_zip(bytes)?
        .into_iter()
        .map(|(name, raw)| {
            let Some(key) = name.strip_suffix(".npy") else {
                return bad(format!("{name}: expected an .npy"));
            };
            Ok((
                key.to_string(),
                Array::from_npy(&raw).map_err(|e| NpzError::Format(format!("{key}: {e}")))?,
            ))
        })
        .collect()
}

/// Writes a zip file by file, deflate at zlib's default level (6), keeping nothing besides
/// the central directory (a small record per file).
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

    /// Compresses `raw` and writes it as the file `name`.
    pub fn add(&mut self, name: &str, raw: &[u8]) -> Result<(), NpzError> {
        let too_big =
            |what: &str| NpzError::Format(format!("{name}: {what} exceeds 4 GiB (zip64)"));
        let size = u32::try_from(raw.len()).map_err(|_| too_big("the file"))?;
        let offset = u32::try_from(self.pos).map_err(|_| too_big("o zip"))?;
        let nlen =
            u16::try_from(name.len()).map_err(|_| NpzError::Format("name too long".into()))?;
        let mut crc = Crc::new();
        crc.update(raw);
        self.packed.clear();
        let mut enc = DeflateEncoder::new(std::mem::take(&mut self.packed), Compression::new(6));
        enc.write_all(raw)?;
        self.packed = enc.finish()?;
        let csize = u32::try_from(self.packed.len()).map_err(|_| too_big("the compressed file"))?;

        let mut head = Vec::with_capacity(30 + name.len());
        head.extend_from_slice(&LOCAL.to_le_bytes());
        head.extend_from_slice(&20u16.to_le_bytes()); // version needed
        head.extend_from_slice(&0u16.to_le_bytes()); // flags
        head.extend_from_slice(&8u16.to_le_bytes()); // deflate
        head.extend_from_slice(&0u16.to_le_bytes()); // time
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

    /// Writes the central directory and returns the destination.
    pub fn finish(mut self) -> Result<W, NpzError> {
        let count = u16::try_from(self.files.len())
            .map_err(|_| NpzError::Format("too many files (zip64)".into()))?;
        let start = u32::try_from(self.pos)
            .map_err(|_| NpzError::Format("the zip exceeds 4 GiB (zip64)".into()))?;
        let mut dir = Vec::new();
        for f in &self.files {
            dir.extend_from_slice(&CENTRAL.to_le_bytes());
            dir.extend_from_slice(&0x0314u16.to_le_bytes()); // created on Unix, version 2.0
            dir.extend_from_slice(&20u16.to_le_bytes());
            dir.extend_from_slice(&0u16.to_le_bytes());
            dir.extend_from_slice(&8u16.to_le_bytes());
            dir.extend_from_slice(&0u16.to_le_bytes());
            dir.extend_from_slice(&DOS_DATE.to_le_bytes());
            dir.extend_from_slice(&f.crc.to_le_bytes());
            dir.extend_from_slice(&f.csize.to_le_bytes());
            dir.extend_from_slice(&f.size.to_le_bytes());
            dir.extend_from_slice(&(f.name.len() as u16).to_le_bytes());
            dir.extend_from_slice(&[0; 8]); // extra, comment, disk, internal attributes
            dir.extend_from_slice(&0u32.to_le_bytes()); // external attributes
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
        dir.extend_from_slice(&0u16.to_le_bytes()); // comment
        self.out.write_all(&dir)?;
        self.out.flush()?;
        Ok(self.out)
    }
}

/// Writes a whole `.npz` (the keys in the order received, each with the `.npy` suffix).
pub fn write_npz<W: Write>(out: W, arrays: &[(String, Array)]) -> Result<W, NpzError> {
    let mut zip = ZipWriter::new(out);
    for (key, array) in arrays {
        zip.add(&format!("{key}.npy"), &array.to_npy())?;
    }
    zip.finish()
}
