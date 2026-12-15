//! Drawn ids: tokens, `game_id` and the game's seed. The randomness comes from `/dev/urandom`
//! (Linux and macOS have the file), with no library.

use std::collections::hash_map::RandomState;
use std::fs::File;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read};
use std::sync::atomic::{AtomicU64, Ordering};

/// 128 bits from the system. Without `/dev/urandom` there is no secure token: the error rises and game creation
/// answers 500.
pub fn random_u128() -> io::Result<u128> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes))?;
    Ok(u128::from_le_bytes(bytes))
}

/// A Python `secrets.token_urlsafe(32)`: 32 bytes from the system in URL base64, without padding
/// (43 characters). It is a shared replay's link, which is the credential itself.
pub fn urlsafe_token() -> io::Result<String> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut bytes = [0u8; 32];
    File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes))?;
    let mut out = String::with_capacity(43);
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - chunk.len()));
        // 3 bytes give 4 characters; 2 give 3 and 1 gives 2.
        for i in 0..chunk.len() + 1 {
            out.push(char::from(ALPHABET[(n >> (18 - 6 * i) & 63) as usize]));
        }
    }
    Ok(out)
}

fn with_uuid4_bits(n: u128) -> u128 {
    (n & !(0xf << 76) | (4 << 76)) & !(0x3 << 62) | (0x2 << 62)
}

/// A Python `uuid4().hex`: 32 hexadecimal digits with the version (4) and variant bits.
pub fn uuid4() -> io::Result<u128> {
    random_u128().map(with_uuid4_bits)
}

/// An id with no secret (the `ping_id`), which never fails: it serves inside the game task, where an
/// error cannot be a panic. Mixes a counter with the keys drawn by `RandomState`.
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
