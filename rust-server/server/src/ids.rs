//! Ids sorteados: tokens, `game_id` e a semente da partida. O aleatório vem de `/dev/urandom`
//! (Linux e macOS têm o arquivo), sem biblioteca.

use std::collections::hash_map::RandomState;
use std::fs::File;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read};
use std::sync::atomic::{AtomicU64, Ordering};

/// 128 bits do sistema. Sem `/dev/urandom` não há token seguro: o erro sobe e a criação da partida
/// responde 500.
pub fn random_u128() -> io::Result<u128> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes))?;
    Ok(u128::from_le_bytes(bytes))
}

/// Um `secrets.token_urlsafe(32)` do Python: 32 bytes do sistema em base64 de URL, sem preenchimento
/// (43 caracteres). É o link de um replay compartilhado, que é a própria credencial.
pub fn urlsafe_token() -> io::Result<String> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = [0u8; 32];
    File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes))?;
    let mut out = String::with_capacity(43);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
        // 3 bytes dão 4 caracteres; 2 dão 3 e 1 dá 2.
        for i in 0..chunk.len() + 1 {
            out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
        }
    }
    Ok(out)
}

fn with_uuid4_bits(n: u128) -> u128 {
    (n & !(0xf << 76) | (4 << 76)) & !(0x3 << 62) | (0x2 << 62)
}

/// Um `uuid4().hex` do Python: 32 dígitos hexadecimais com os bits de versão (4) e variante.
pub fn uuid4() -> io::Result<u128> {
    random_u128().map(with_uuid4_bits)
}

/// Um id sem segredo (o `ping_id`), que nunca falha: serve dentro da tarefa da partida, onde um
/// erro não pode ser pânico. Mistura um contador com as chaves sorteadas pelo `RandomState`.
pub fn ping_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let half = |salt: u64| {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(n);
        h.write_u64(salt);
        u128::from(h.finish())
    };
    hex(with_uuid4_bits(half(0) << 64 | half(1)))
}

pub fn hex(id: u128) -> String {
    format!("{id:032x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid4_has_version_and_variant_bits() {
        let text = hex(uuid4().expect("urandom"));
        assert_eq!(text.len(), 32);
        assert_eq!(&text[12..13], "4");
        assert!(matches!(&text[16..17], "8" | "9" | "a" | "b"));
        assert_ne!(uuid4().unwrap(), uuid4().unwrap());
    }

    #[test]
    fn url_safe_tokens_have_43_characters_of_the_url_alphabet() {
        let (a, b) = (urlsafe_token().unwrap(), urlsafe_token().unwrap());
        assert_ne!(a, b);
        assert_eq!(a.len(), 43);
        assert!(
            a.bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        );
    }

    #[test]
    fn ping_ids_are_distinct_uuid_shaped_hex() {
        let (a, b) = (ping_id(), ping_id());
        assert_ne!(a, b);
        assert_eq!(a.len(), 32);
        assert_eq!(&a[12..13], "4");
    }
}
