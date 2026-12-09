//! Imitações exatas de comportamentos do CPython de que o motor de referência depende.
//!
//! - a ordem em que um `set` é percorrido (os lacaios iniciais são numerados nela);
//! - o gerador `random.Random` (Mersenne Twister), usado só na criação da partida.

/// `hash(str)` do CPython 3.14 com `PYTHONHASHSEED=0` (a conferência roda assim): SipHash-1-3 com
/// a chave zerada. Só serve a ids de texto curtos; a ordem de um `set` de ids das minas depende
/// disto (`find_reachable_with_mines`).
pub fn str_hash(s: &str) -> i64 {
    fn round(v: &mut [u64; 4]) {
        v[0] = v[0].wrapping_add(v[1]);
        v[1] = v[1].rotate_left(13);
        v[1] ^= v[0];
        v[0] = v[0].rotate_left(32);
        v[2] = v[2].wrapping_add(v[3]);
        v[3] = v[3].rotate_left(16);
        v[3] ^= v[2];
        v[0] = v[0].wrapping_add(v[3]);
        v[3] = v[3].rotate_left(21);
        v[3] ^= v[0];
        v[2] = v[2].wrapping_add(v[1]);
        v[1] = v[1].rotate_left(17);
        v[1] ^= v[2];
        v[2] = v[2].rotate_left(32);
    }
    let bytes = s.as_bytes();
    let mut v = [
        0x736f6d6570736575,
        0x646f72616e646f6d,
        0x6c7967656e657261,
        0x7465646279746573,
    ];
    let (chunks, rest) = bytes.as_chunks::<8>();
    for chunk in chunks {
        let m = u64::from_le_bytes(*chunk);
        v[3] ^= m;
        round(&mut v);
        v[0] ^= m;
    }
    let mut last = (bytes.len() as u64) << 56;
    for (i, b) in rest.iter().enumerate() {
        last |= u64::from(*b) << (8 * i);
    }
    v[3] ^= last;
    round(&mut v);
    v[0] ^= last;
    v[2] ^= 0xff;
    for _ in 0..3 {
        round(&mut v);
    }
    let h = (v[0] ^ v[1] ^ v[2] ^ v[3]) as i64;
    if h == -1 { -2 } else { h }
}

/// `hash(n)` de um inteiro pequeno no CPython: o próprio valor, exceto -1, que vira -2.
fn int_hash(n: i64) -> u64 {
    (if n == -1 { -2 } else { n }) as u64
}

/// `hash((q, r, s))` no CPython 3.8+ (xxHash), que é o `Hex.__hash__` da referência.
pub fn hex_hash(q: i8, r: i8, s: i8) -> i64 {
    const P1: u64 = 11400714785074694791;
    const P2: u64 = 14029467366897019727;
    const P5: u64 = 2870177450012600261;
    let mut acc = P5;
    for lane in [q, r, s].map(|x| int_hash(x as i64)) {
        acc = acc.wrapping_add(lane.wrapping_mul(P2));
        acc = acc.rotate_left(31);
        acc = acc.wrapping_mul(P1);
    }
    acc = acc.wrapping_add(3 ^ (P5 ^ 3527539));
    if acc == u64::MAX {
        1546275796
    } else {
        acc as i64
    }
}

const LINEAR_PROBES: usize = 9;
const PERTURB_SHIFT: u32 = 5;

/// Um `set` do CPython sem remoções, só no que decide a ordem em que ele é percorrido
/// (`setobject.c`: `set_add_entry`, `set_table_resize`, `set_insert_clean`, `set_merge`).
/// A tabela guarda (hash, chave); `fill` e `used` são iguais porque nada sai do conjunto.
#[derive(Clone)]
pub struct PySet<T> {
    table: Vec<Option<(i64, T)>>,
    used: usize,
}

impl<T: Copy + PartialEq> Default for PySet<T> {
    fn default() -> PySet<T> {
        PySet::new()
    }
}

impl<T: Copy + PartialEq> PySet<T> {
    pub fn new() -> PySet<T> {
        PySet {
            table: vec![None; 8],
            used: 0,
        }
    }

    fn mask(&self) -> usize {
        self.table.len() - 1
    }

    /// `set.add`.
    pub fn add(&mut self, hash: i64, key: T) {
        let mask = self.mask();
        let mut i = hash as u64 as usize & mask;
        let mut perturb = hash as u64;
        'probe: loop {
            let probes = if i + LINEAR_PROBES <= mask {
                LINEAR_PROBES
            } else {
                0
            };
            for slot in &mut self.table[i..=i + probes] {
                match *slot {
                    None => {
                        *slot = Some((hash, key));
                        self.used += 1;
                        break 'probe;
                    }
                    Some((h, k)) if h == hash && k == key => return,
                    _ => {}
                }
            }
            perturb >>= PERTURB_SHIFT;
            i = (i
                .wrapping_mul(5)
                .wrapping_add(1)
                .wrapping_add(perturb as usize))
                & mask;
        }
        if self.used * 5 >= mask * 3 {
            self.resize(if self.used > 50000 {
                self.used * 2
            } else {
                self.used * 4
            });
        }
    }

    /// `set_table_resize`: a menor potência de 2 (a partir de 8) acima de `minused`; as entradas
    /// vão para a tabela nova na ordem da antiga.
    fn resize(&mut self, minused: usize) {
        let mut size = 8;
        while size <= minused {
            size <<= 1;
        }
        let old = std::mem::replace(&mut self.table, vec![None; size]);
        for (h, k) in old.into_iter().flatten() {
            insert_clean(&mut self.table, h, k);
        }
    }

    /// `set.update(other)` com `other` um `set` (`set_merge`).
    fn merge(&mut self, other: &PySet<T>) {
        if other.used == 0 {
            return;
        }
        if (self.used + other.used) * 5 >= self.mask() * 3 {
            self.resize((self.used + other.used) * 2);
        }
        if self.used == 0 && self.mask() == other.mask() {
            self.table.clone_from(&other.table);
            self.used = other.used;
        } else if self.used == 0 {
            for &(h, k) in other.table.iter().flatten() {
                insert_clean(&mut self.table, h, k);
            }
            self.used = other.used;
        } else {
            for &(h, k) in other.table.iter().flatten() {
                self.add(h, k);
            }
        }
    }

    /// As chaves na ordem em que o `for` do Python as percorre.
    pub fn order(&self) -> Vec<T> {
        self.table.iter().flatten().map(|(_, k)| *k).collect()
    }
}

/// Ordem em que o CPython percorre um `set` montado com `add` nesta ordem de inserção,
/// sem remoções.
pub fn set_order<T: Copy + PartialEq>(inserted: &[(i64, T)]) -> Vec<T> {
    let mut set = PySet::new();
    for &(hash, key) in inserted {
        set.add(hash, key);
    }
    set.order()
}

/// Ordem em que o CPython percorre `a | b`, com `a` e `b` montados com `add` nas ordens dadas
/// (`set_or`: uma cópia de `a`, que recebe `b` por `update`).
pub fn union_order<T: Copy + PartialEq>(a: &[(i64, T)], b: &[(i64, T)]) -> Vec<T> {
    let (mut first, mut second) = (PySet::new(), PySet::new());
    for &(hash, key) in a {
        first.add(hash, key);
    }
    for &(hash, key) in b {
        second.add(hash, key);
    }
    let mut result = PySet::new(); // `set_copy`: um conjunto novo que recebe `a` por `update`
    result.merge(&first);
    result.merge(&second);
    result.order()
}

fn insert_clean<T: Copy>(table: &mut [Option<(i64, T)>], hash: i64, key: T) {
    let mask = table.len() - 1;
    let mut perturb = hash as u64;
    let mut i = hash as u64 as usize & mask;
    loop {
        let probes = if i + LINEAR_PROBES <= mask {
            LINEAR_PROBES
        } else {
            0
        };
        if let Some(slot) = table[i..=i + probes].iter_mut().find(|s| s.is_none()) {
            *slot = Some((hash, key));
            return;
        }
        perturb >>= PERTURB_SHIFT;
        i = (i
            .wrapping_mul(5)
            .wrapping_add(1)
            .wrapping_add(perturb as usize))
            & mask;
    }
}

/// Erro de um sorteio que o CPython recusa (`ValueError` ou `IndexError`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PyRandomError {
    /// `randrange`/`randint` sem nenhum valor possível.
    EmptyRange,
    /// `randrange` com passo zero.
    ZeroStep,
    /// `choice`/`choices` numa população vazia.
    EmptySequence,
    /// `sample` com k negativo ou maior que a população.
    SampleSize,
    /// `choices` com número de pesos diferente do da população.
    WeightCount,
    /// `choices` com soma de pesos zero, negativa ou não finita.
    WeightTotal,
    /// A conta passou de `i128` (o CPython não tem teto; aqui o teto é este).
    Overflow,
}

/// `random.Random` do CPython: Mersenne Twister MT19937, com os métodos que o bot usa.
///
/// Cada método gasta as mesmas palavras de 32 bits, na mesma ordem, que o do CPython 3.14;
/// `words_drawn` conta as gastas desde a semeadura (a conferência compara a posição, não só o valor).
#[derive(Clone)]
pub struct PyRandom {
    mt: [u32; 624],
    index: usize,
    /// Quantas vezes o bloco de 624 palavras foi regenerado (a posição sai disto e de `index`, sem
    /// custo nenhum por sorteio).
    blocks: u64,
}

/// Divisão com piso, como o `//` do Python (a de Rust trunca para zero).
fn floor_div(a: i128, b: i128) -> i128 {
    let q = a / b;
    if a % b != 0 && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

impl PyRandom {
    /// `random.Random(n)` com um inteiro de até 128 bits (use `from_magnitude_be` para maiores).
    /// Inteiro negativo: o CPython usa o valor absoluto.
    pub fn from_int(seed: u128) -> PyRandom {
        PyRandom::from_magnitude_be(&seed.to_be_bytes())
    }

    /// `random.Random(n)` com um inteiro de qualquer tamanho (a semente de 256 bits que o gerador
    /// de produção deriva por SHA-256, por exemplo): `magnitude` é o valor absoluto de `n` em
    /// bytes, o mais significativo primeiro.
    pub fn from_magnitude_be(magnitude: &[u8]) -> PyRandom {
        PyRandom::from_key(&key_from_be_bytes(magnitude))
    }

    /// `random.Random(b)` com `bytes` (versão 2): os bytes seguidos do SHA-512 deles, lidos como
    /// um inteiro grande.
    pub fn from_bytes(b: &[u8]) -> PyRandom {
        let mut all = b.to_vec();
        all.extend_from_slice(&sha512(b));
        PyRandom::from_magnitude_be(&all)
    }

    /// `random.Random(s)` com um texto (versão 2): como `from_bytes` sobre o UTF-8 do texto.
    pub fn from_text(s: &str) -> PyRandom {
        PyRandom::from_bytes(s.as_bytes())
    }

    fn from_key(key: &[u32]) -> PyRandom {
        let mut mt = [0u32; 624];
        mt[0] = 19650218;
        for i in 1..624 {
            mt[i] = 1812433253u32
                .wrapping_mul(mt[i - 1] ^ (mt[i - 1] >> 30))
                .wrapping_add(i as u32);
        }
        let (mut i, mut j) = (1usize, 0usize);
        for _ in 0..624.max(key.len()) {
            mt[i] = (mt[i] ^ (mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_mul(1664525))
                .wrapping_add(key[j])
                .wrapping_add(j as u32);
            i += 1;
            j += 1;
            if i >= 624 {
                mt[0] = mt[623];
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
        }
        for _ in 0..623 {
            mt[i] = (mt[i] ^ (mt[i - 1] ^ (mt[i - 1] >> 30)).wrapping_mul(1566083941))
                .wrapping_sub(i as u32);
            i += 1;
            if i >= 624 {
                mt[0] = mt[623];
                i = 1;
            }
        }
        mt[0] = 0x8000_0000;
        PyRandom {
            mt,
            index: 624,
            blocks: 0,
        }
    }

    /// Palavras de 32 bits que o gerador já entregou desde a semeadura.
    pub fn words_drawn(&self) -> u64 {
        if self.blocks == 0 {
            0
        } else {
            (self.blocks - 1) * 624 + self.index as u64
        }
    }

    fn next_u32(&mut self) -> u32 {
        if self.index >= 624 {
            for k in 0..624 {
                let y = (self.mt[k] & 0x8000_0000) | (self.mt[(k + 1) % 624] & 0x7fff_ffff);
                self.mt[k] =
                    self.mt[(k + 397) % 624] ^ (y >> 1) ^ if y & 1 == 1 { 0x9908_b0df } else { 0 };
            }
            self.index = 0;
            self.blocks += 1;
        }
        let mut y = self.mt[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^ (y >> 18)
    }

    /// `getrandbits(k)` para k ≤ 32 (k = 0 não gasta palavra e dá 0).
    fn bits32(&mut self, k: u32) -> u32 {
        if k == 0 {
            0
        } else {
            self.next_u32() >> (32 - k)
        }
    }

    /// `getrandbits(k)` para k ≤ 128.
    fn bits128(&mut self, k: u32) -> u128 {
        if k <= 32 {
            return self.bits32(k) as u128;
        }
        let (mut out, mut left, mut shift) = (0u128, k, 0);
        while left > 0 {
            let mut r = self.next_u32();
            if left < 32 {
                r >>= 32 - left;
            }
            out |= (r as u128) << shift;
            shift += 32;
            left = left.saturating_sub(32);
        }
        out
    }

    /// `getrandbits(k)` de qualquer tamanho: o inteiro em palavras de 32 bits, da menos para a
    /// mais significativa (a última, parcial, já deslocada como no CPython).
    pub fn getrandbits(&mut self, k: u32) -> Vec<u32> {
        let mut out = Vec::with_capacity((k as usize).div_ceil(32));
        let mut left = k;
        while left > 0 {
            let mut r = self.next_u32();
            if left < 32 {
                r >>= 32 - left;
            }
            out.push(r);
            left = left.saturating_sub(32);
        }
        out
    }

    /// `getrandbits(k)` como inteiro, para k ≤ 128 (`None` acima disso).
    pub fn getrandbits_u128(&mut self, k: u32) -> Option<u128> {
        (k <= 128).then(|| self.bits128(k))
    }

    /// `_randbelow(n)`: sorteia k = bits de n e repete até cair abaixo de n. Com n = 0 o CPython
    /// não termina; aqui dá 0 sem gastar palavra.
    pub fn randbelow(&mut self, n: u32) -> u32 {
        let k = 32 - n.leading_zeros();
        if n == 0 {
            return 0;
        }
        loop {
            let r = self.bits32(k);
            if r < n {
                return r;
            }
        }
    }

    /// `_randbelow(n)` para n até 2^128 - 1 (com n = 0, 0 sem gastar palavra).
    pub fn randbelow_u128(&mut self, n: u128) -> u128 {
        if n == 0 {
            return 0;
        }
        let k = 128 - n.leading_zeros();
        loop {
            let r = self.bits128(k);
            if r < n {
                return r;
            }
        }
    }

    /// `choice(seq)`. Quem chama garante `seq` não vazia (use `choice_index` se não garante).
    pub fn choice<T: Copy>(&mut self, seq: &[T]) -> T {
        seq[self.randbelow(seq.len() as u32) as usize]
    }

    /// O índice de `choice(seq)` para uma sequência de `len` elementos (`IndexError` se vazia).
    pub fn choice_index(&mut self, len: usize) -> Result<usize, PyRandomError> {
        if len == 0 {
            return Err(PyRandomError::EmptySequence);
        }
        Ok(self.randbelow_u128(len as u128) as usize)
    }

    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = self.randbelow(i as u32 + 1) as usize;
            v.swap(i, j);
        }
    }

    /// `random()`: 53 bits.
    pub fn random(&mut self) -> f64 {
        let a = (self.next_u32() >> 5) as f64;
        let b = (self.next_u32() >> 6) as f64;
        (a * 67108864.0 + b) * (1.0 / 9007199254740992.0)
    }

    /// `randrange(stop)`.
    pub fn randrange_to(&mut self, stop: i128) -> Result<i128, PyRandomError> {
        if stop > 0 {
            Ok(self.randbelow_u128(stop as u128) as i128)
        } else {
            Err(PyRandomError::EmptyRange)
        }
    }

    /// `randrange(start, stop, step)`.
    pub fn randrange(
        &mut self,
        start: i128,
        stop: i128,
        step: i128,
    ) -> Result<i128, PyRandomError> {
        let overflow = PyRandomError::Overflow;
        let width = stop.checked_sub(start).ok_or(overflow)?;
        if step == 1 {
            if width > 0 {
                let r = self.randbelow_u128(width as u128) as i128;
                return start.checked_add(r).ok_or(overflow);
            }
            return Err(PyRandomError::EmptyRange);
        }
        let n = match step {
            0 => return Err(PyRandomError::ZeroStep),
            s if s > 0 => floor_div(width.checked_add(s - 1).ok_or(overflow)?, s),
            s => floor_div(width.checked_add(s + 1).ok_or(overflow)?, s),
        };
        if n <= 0 {
            return Err(PyRandomError::EmptyRange);
        }
        let r = self.randbelow_u128(n as u128) as i128;
        start
            .checked_add(step.checked_mul(r).ok_or(overflow)?)
            .ok_or(overflow)
    }

    /// `randint(a, b)`: os dois extremos entram.
    pub fn randint(&mut self, a: i128, b: i128) -> Result<i128, PyRandomError> {
        self.randrange(a, b.checked_add(1).ok_or(PyRandomError::Overflow)?, 1)
    }

    /// `uniform(a, b)`.
    pub fn uniform(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.random()
    }

    /// `randbytes(n)`.
    pub fn randbytes(&mut self, n: usize) -> Result<Vec<u8>, PyRandomError> {
        let bits = u32::try_from(n)
            .ok()
            .and_then(|n| n.checked_mul(8))
            .ok_or(PyRandomError::Overflow)?;
        let mut out: Vec<u8> = self
            .getrandbits(bits)
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        out.truncate(n);
        Ok(out)
    }

    /// `sample(population, k)`: k elementos distintos (por posição), na ordem sorteada.
    pub fn sample<T: Clone>(
        &mut self,
        population: &[T],
        k: usize,
    ) -> Result<Vec<T>, PyRandomError> {
        let n = population.len();
        if k > n {
            return Err(PyRandomError::SampleSize);
        }
        // O CPython troca de método quando uma lista de n é maior que um conjunto de k:
        // setsize = 21 + 4^ceil(log4(3k)) para k > 5 (a menor potência de 4 que cobre 3k).
        let mut setsize: u128 = 21;
        if k > 5 {
            let mut power: u128 = 1;
            while power < 3 * k as u128 {
                power *= 4;
            }
            setsize += power;
        }
        let mut result = Vec::with_capacity(k);
        if n as u128 <= setsize {
            let mut pool = population.to_vec();
            for i in 0..k {
                let j = self.randbelow_u128((n - i) as u128) as usize;
                result.push(pool[j].clone());
                pool[j] = pool[n - i - 1].clone();
            }
        } else {
            let mut selected = vec![false; n];
            for _ in 0..k {
                let mut j = self.randbelow_u128(n as u128) as usize;
                while selected[j] {
                    j = self.randbelow_u128(n as u128) as usize;
                }
                selected[j] = true;
                result.push(population[j].clone());
            }
        }
        Ok(result)
    }

    /// `choices(population, weights, k=k)`: k sorteios com reposição, uniformes (`weights = None`)
    /// ou pelos pesos.
    pub fn choices<T: Clone>(
        &mut self,
        population: &[T],
        weights: Option<&[f64]>,
        k: usize,
    ) -> Result<Vec<T>, PyRandomError> {
        let n = population.len();
        let mut out = Vec::with_capacity(k);
        let Some(weights) = weights else {
            for _ in 0..k {
                let i = (self.random() * n as f64).floor() as usize;
                out.push(
                    population
                        .get(i)
                        .ok_or(PyRandomError::EmptySequence)?
                        .clone(),
                );
            }
            return Ok(out);
        };
        if weights.len() != n {
            return Err(PyRandomError::WeightCount);
        }
        let mut cumulative = Vec::with_capacity(n);
        let mut sum = 0.0f64;
        for (i, w) in weights.iter().enumerate() {
            sum = if i == 0 { *w } else { sum + w };
            cumulative.push(sum);
        }
        let total = *cumulative.last().ok_or(PyRandomError::EmptySequence)? + 0.0;
        if total <= 0.0 || !total.is_finite() {
            return Err(PyRandomError::WeightTotal);
        }
        for _ in 0..k {
            let x = self.random() * total;
            // bisect_right(cumulative, x, 0, n - 1)
            let (mut lo, mut hi) = (0, n - 1);
            while lo < hi {
                let mid = (lo + hi) / 2;
                if x < cumulative[mid] {
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            out.push(population[lo].clone());
        }
        Ok(out)
    }
}

/// O inteiro `bytes` (big-endian) como chave do `init_by_array`: palavras de 32 bits, da menos
/// para a mais significativa, sem palavras zero sobrando no topo (mínimo uma).
fn key_from_be_bytes(bytes: &[u8]) -> Vec<u32> {
    let mut key: Vec<u32> = bytes
        .rchunks(4)
        .map(|c| c.iter().fold(0u32, |acc, b| (acc << 8) | *b as u32))
        .collect();
    while key.len() > 1 && key.last() == Some(&0) {
        key.pop();
    }
    if key.is_empty() {
        key.push(0);
    }
    key
}

/// SHA-512 (FIPS 180-4), só para semear `random.Random` com texto.
fn sha512(data: &[u8]) -> [u8; 64] {
    const K: [u64; 80] = [
        0x428a2f98d728ae22,
        0x7137449123ef65cd,
        0xb5c0fbcfec4d3b2f,
        0xe9b5dba58189dbbc,
        0x3956c25bf348b538,
        0x59f111f1b605d019,
        0x923f82a4af194f9b,
        0xab1c5ed5da6d8118,
        0xd807aa98a3030242,
        0x12835b0145706fbe,
        0x243185be4ee4b28c,
        0x550c7dc3d5ffb4e2,
        0x72be5d74f27b896f,
        0x80deb1fe3b1696b1,
        0x9bdc06a725c71235,
        0xc19bf174cf692694,
        0xe49b69c19ef14ad2,
        0xefbe4786384f25e3,
        0x0fc19dc68b8cd5b5,
        0x240ca1cc77ac9c65,
        0x2de92c6f592b0275,
        0x4a7484aa6ea6e483,
        0x5cb0a9dcbd41fbd4,
        0x76f988da831153b5,
        0x983e5152ee66dfab,
        0xa831c66d2db43210,
        0xb00327c898fb213f,
        0xbf597fc7beef0ee4,
        0xc6e00bf33da88fc2,
        0xd5a79147930aa725,
        0x06ca6351e003826f,
        0x142929670a0e6e70,
        0x27b70a8546d22ffc,
        0x2e1b21385c26c926,
        0x4d2c6dfc5ac42aed,
        0x53380d139d95b3df,
        0x650a73548baf63de,
        0x766a0abb3c77b2a8,
        0x81c2c92e47edaee6,
        0x92722c851482353b,
        0xa2bfe8a14cf10364,
        0xa81a664bbc423001,
        0xc24b8b70d0f89791,
        0xc76c51a30654be30,
        0xd192e819d6ef5218,
        0xd69906245565a910,
        0xf40e35855771202a,
        0x106aa07032bbd1b8,
        0x19a4c116b8d2d0c8,
        0x1e376c085141ab53,
        0x2748774cdf8eeb99,
        0x34b0bcb5e19b48a8,
        0x391c0cb3c5c95a63,
        0x4ed8aa4ae3418acb,
        0x5b9cca4f7763e373,
        0x682e6ff3d6b2b8a3,
        0x748f82ee5defb2fc,
        0x78a5636f43172f60,
        0x84c87814a1f0ab72,
        0x8cc702081a6439ec,
        0x90befffa23631e28,
        0xa4506cebde82bde9,
        0xbef9a3f7b2c67915,
        0xc67178f2e372532b,
        0xca273eceea26619c,
        0xd186b8c721c0c207,
        0xeada7dd6cde0eb1e,
        0xf57d4f7fee6ed178,
        0x06f067aa72176fba,
        0x0a637dc5a2c898a6,
        0x113f9804bef90dae,
        0x1b710b35131c471b,
        0x28db77f523047d84,
        0x32caab7b40c72493,
        0x3c9ebe0a15c9bebc,
        0x431d67c49c100d4c,
        0x4cc5d4becb3e42b6,
        0x597f299cfc657e2a,
        0x5fcb6fab3ad6faec,
        0x6c44198c4a475817,
    ];
    let mut h: [u64; 8] = [
        0x6a09e667f3bcc908,
        0xbb67ae8584caa73b,
        0x3c6ef372fe94f82b,
        0xa54ff53a5f1d36f1,
        0x510e527fade682d1,
        0x9b05688c2b3e6c1f,
        0x1f83d9abfb41bd6b,
        0x5be0cd19137e2179,
    ];
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 128 != 112 {
        msg.push(0);
    }
    msg.extend_from_slice(&((data.len() as u128) * 8).to_be_bytes());
    for block in msg.chunks(128) {
        let mut w = [0u64; 80];
        for t in 0..16 {
            w[t] = u64::from_be_bytes(block[t * 8..t * 8 + 8].try_into().unwrap());
        }
        for t in 16..80 {
            let s0 = w[t - 15].rotate_right(1) ^ w[t - 15].rotate_right(8) ^ (w[t - 15] >> 7);
            let s1 = w[t - 2].rotate_right(19) ^ w[t - 2].rotate_right(61) ^ (w[t - 2] >> 6);
            w[t] = w[t - 16]
                .wrapping_add(s0)
                .wrapping_add(w[t - 7])
                .wrapping_add(s1);
        }
        let mut v = h;
        for t in 0..80 {
            let s1 = v[4].rotate_right(14) ^ v[4].rotate_right(18) ^ v[4].rotate_right(41);
            let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
            let t1 = v[7]
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[t])
                .wrapping_add(w[t]);
            let s0 = v[0].rotate_right(28) ^ v[0].rotate_right(34) ^ v[0].rotate_right(39);
            let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
            let t2 = s0.wrapping_add(maj);
            v = [
                t1.wrapping_add(t2),
                v[0],
                v[1],
                v[2],
                v[3].wrapping_add(t1),
                v[4],
                v[5],
                v[6],
            ];
        }
        for i in 0..8 {
            h[i] = h[i].wrapping_add(v[i]);
        }
    }
    let mut out = [0u8; 64];
    for i in 0..8 {
        out[i * 8..i * 8 + 8].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

/// `sum()` de floats do CPython 3.12 em diante: a soma compensada de Neumaier, que dá um último
/// bit diferente da soma ingênua da esquerda para a direita (`sum([0.1] * 10)` é exatamente `1.0`).
/// O bot usa `sum` onde normaliza notas (`_normalize_weights`) e pesa riscos.
pub fn float_sum(values: impl IntoIterator<Item = f64>) -> f64 {
    let (mut total, mut compensation) = (0.0f64, 0.0f64);
    for x in values {
        let t = total + x;
        compensation += if total.abs() >= x.abs() {
            (total - t) + x
        } else {
            (x - t) + total
        };
        total = t;
    }
    // Sem perder o sinal de um resultado negativo, nem trocar um estouro por NaN.
    if compensation != 0.0 && compensation.is_finite() {
        total += compensation;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    // Valores do `sum` do CPython 3.14.
    #[test]
    fn float_sum_is_compensated_like_cpython() {
        assert_eq!(float_sum([0.1; 10]), 1.0);
        assert_eq!(float_sum([1e100, 1.0, -1e100]), 1.0);
        assert_eq!(float_sum([]), 0.0);
        assert_eq!(float_sum([0.1, 0.2, 0.3]), 0.6);
    }

    // `hash(str)` com PYTHONHASHSEED=0, lido do CPython 3.14.
    #[test]
    fn str_hash_matches_cpython_with_seed_zero() {
        assert_eq!(str_hash("mine_1"), -2299353883016060811);
        assert_eq!(str_hash("mine_2"), 5983425770405209398);
        assert_eq!(str_hash("mine_17"), -2695825858721253966);
        assert_eq!(str_hash("mine_40"), -2314409044300731549);
        assert_eq!(str_hash("hero_arien"), -8510292273803004414);
    }

    // Valores conferidos no CPython 3.14 (ver tools/conferencia/py_values.py).
    #[test]
    fn matches_cpython() {
        let v: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string("tests/fixtures/py_values.json").unwrap(),
        )
        .unwrap();
        for case in v["hex_hash"].as_array().unwrap() {
            let c: Vec<i64> = case
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_i64().unwrap())
                .collect();
            assert_eq!(
                hex_hash(c[0] as i8, c[1] as i8, c[2] as i8),
                c[3],
                "hash {c:?}"
            );
        }
        assert_eq!(
            hex::encode(sha512(b"abc")),
            v["sha512_abc"].as_str().unwrap()
        );
        for case in v["int_seeds"].as_array().unwrap() {
            let seed: u128 = case["seed"].as_str().unwrap().parse().unwrap();
            let mut r = PyRandom::from_int(seed);
            let got: Vec<u32> = (0..5).map(|_| r.randbelow(1000)).collect();
            let want: Vec<u32> = case["randbelow_1000"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_u64().unwrap() as u32)
                .collect();
            assert_eq!(got, want, "seed {seed}");
            assert_eq!(
                (r.random() * 9007199254740992.0) as u64,
                case["random_after53"].as_u64().unwrap(),
                "seed {seed}"
            );
        }
        for case in v["str_seeds"].as_array().unwrap() {
            let mut r = PyRandom::from_text(case["seed"].as_str().unwrap());
            let mut xs: Vec<u32> = (0..20).collect();
            r.shuffle(&mut xs);
            let want: Vec<u32> = case["shuffle20"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x.as_u64().unwrap() as u32)
                .collect();
            assert_eq!(xs, want, "seed {}", case["seed"]);
        }
    }

    fn unhex(s: &str) -> Vec<u8> {
        let s = if s.len() % 2 == 1 {
            format!("0{s}")
        } else {
            s.to_string()
        };
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    fn unhex_f64(s: &str) -> f64 {
        f64::from_bits(u64::from_str_radix(s, 16).unwrap())
    }

    /// Os bits de `getrandbits` (palavras da menos para a mais significativa) em hexa, como o
    /// `format(n, "x")` do Python.
    fn limbs_hex(limbs: &[u32]) -> String {
        let s: String = limbs.iter().rev().map(|w| format!("{w:08x}")).collect();
        let t = s.trim_start_matches('0');
        if t.is_empty() { "0" } else { t }.to_string()
    }

    fn big(s: &serde_json::Value) -> i128 {
        s.as_str().unwrap().parse().unwrap()
    }

    fn ok_or_err<T: ToString>(r: Result<T, PyRandomError>) -> String {
        r.map_or("err".to_string(), |v| v.to_string())
    }

    // Sequências misturadas de chamadas, geradas no CPython 3.14 por
    // tools/conferencia/bot/gravar_sorteios.py: mesmo valor e mesma posição (palavras de 32 bits
    // gastas) depois de cada chamada, para sementes inteiras de 1 a 256 bits, texto e bytes.
    #[test]
    fn matches_cpython_bot() {
        let v: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string("tests/fixtures/bot/sorteios.json").unwrap(),
        )
        .unwrap();
        let mut calls = 0;
        for case in v["cases"].as_array().unwrap() {
            let seed = &case["seed"];
            let mut r = if let Some(h) = seed.get("int") {
                PyRandom::from_magnitude_be(&unhex(h.as_str().unwrap()))
            } else if let Some(t) = seed.get("text") {
                PyRandom::from_text(t.as_str().unwrap())
            } else {
                PyRandom::from_bytes(&unhex(seed["bytes"].as_str().unwrap()))
            };
            let outs = case["out"].as_array().unwrap();
            let words = case["words"].as_array().unwrap();
            for (i, op) in case["ops"].as_array().unwrap().iter().enumerate() {
                let want = &outs[i];
                let name = op[0].as_str().unwrap();
                let at = format!("semente {seed}, chamada {i} ({op})");
                let got: serde_json::Value = match name {
                    "random" => format!("{:016x}", r.random().to_bits()).into(),
                    "getrandbits" => {
                        let k = op[1].as_u64().unwrap() as u32;
                        // O caminho de inteiro (k ≤ 128) anda junto com o de palavras.
                        let mut twin = r.clone();
                        let limbs = r.getrandbits(k);
                        if let Some(n) = twin.getrandbits_u128(k) {
                            assert_eq!(format!("{n:x}"), limbs_hex(&limbs), "{at}");
                            assert_eq!(twin.words_drawn(), r.words_drawn(), "{at}");
                        }
                        limbs_hex(&limbs).into()
                    }
                    "randbelow" => {
                        let n: u128 = op[1].as_str().unwrap().parse().unwrap();
                        r.randbelow_u128(n).to_string().into()
                    }
                    "randrange" => {
                        let (a, step) = (big(&op[1]), big(&op[3]));
                        let res = match op[2].as_str() {
                            None => r.randrange_to(a),
                            Some(b) => r.randrange(a, b.parse().unwrap(), step),
                        };
                        ok_or_err(res).into()
                    }
                    "randint" => ok_or_err(r.randint(big(&op[1]), big(&op[2]))).into(),
                    "choice" => r
                        .choice_index(op[1].as_u64().unwrap() as usize)
                        .unwrap()
                        .into(),
                    "shuffle" => {
                        let mut xs: Vec<u64> = (0..op[1].as_u64().unwrap()).collect();
                        r.shuffle(&mut xs);
                        xs.into()
                    }
                    "sample" => {
                        let pop: Vec<u64> = (0..op[1].as_u64().unwrap()).collect();
                        r.sample(&pop, op[2].as_u64().unwrap() as usize)
                            .unwrap()
                            .into()
                    }
                    "choices_uniform" => {
                        let pop: Vec<u64> = (0..op[1].as_u64().unwrap()).collect();
                        r.choices(&pop, None, op[2].as_u64().unwrap() as usize)
                            .unwrap()
                            .into()
                    }
                    "choices" => {
                        let w: Vec<f64> = op[1]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|x| unhex_f64(x.as_str().unwrap()))
                            .collect();
                        let pop: Vec<u64> = (0..w.len() as u64).collect();
                        match r.choices(&pop, Some(&w), op[2].as_u64().unwrap() as usize) {
                            Ok(xs) => xs.into(),
                            Err(_) => "err".into(),
                        }
                    }
                    "uniform" => {
                        let (a, b) = (
                            unhex_f64(op[1].as_str().unwrap()),
                            unhex_f64(op[2].as_str().unwrap()),
                        );
                        format!("{:016x}", r.uniform(a, b).to_bits()).into()
                    }
                    "randbytes" => {
                        let bytes = r.randbytes(op[1].as_u64().unwrap() as usize).unwrap();
                        bytes
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect::<String>()
                            .into()
                    }
                    other => panic!("operação desconhecida {other}"),
                };
                assert_eq!(&got, want, "{at}");
                assert_eq!(r.words_drawn(), words[i].as_u64().unwrap(), "posição, {at}");
                calls += 1;
            }
        }
        assert!(calls > 9000, "a tabela encolheu: {calls} chamadas");
        // Os erros não gastam palavra: `choices` com pesos zerados, `randrange` vazio, passo zero.
        let mut r = PyRandom::from_int(1);
        assert_eq!(r.randrange(5, 5, 1), Err(PyRandomError::EmptyRange));
        assert_eq!(r.randrange(0, 5, 0), Err(PyRandomError::ZeroStep));
        assert_eq!(r.randrange_to(0), Err(PyRandomError::EmptyRange));
        assert_eq!(r.choice_index(0), Err(PyRandomError::EmptySequence));
        assert_eq!(r.sample(&[1, 2], 3), Err(PyRandomError::SampleSize));
        assert_eq!(
            r.choices(&[1, 2], Some(&[0.0, 0.0]), 1),
            Err(PyRandomError::WeightTotal)
        );
        assert_eq!(
            r.choices(&[1, 2], Some(&[1.0]), 1),
            Err(PyRandomError::WeightCount)
        );
        assert_eq!(r.words_drawn(), 0);
    }

    // A posição conta também o que passa de uma regeneração do bloco (624 palavras).
    #[test]
    fn words_drawn_counts_across_blocks() {
        let mut r = PyRandom::from_int(7);
        assert_eq!(r.words_drawn(), 0);
        for i in 1..=1500u64 {
            r.getrandbits(32);
            assert_eq!(r.words_drawn(), i);
        }
        r.random();
        assert_eq!(r.words_drawn(), 1502);
        assert_eq!(r.getrandbits(0), Vec::<u32>::new());
        assert_eq!(r.words_drawn(), 1502);
    }

    mod hex {
        pub fn encode(b: [u8; 64]) -> String {
            b.iter().map(|x| format!("{x:02x}")).collect()
        }
    }
}
