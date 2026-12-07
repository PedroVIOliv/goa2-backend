//! Ids sorteados: tokens, `game_id` e a semente da partida. O aleatório vem de `/dev/urandom`
//! (Linux e macOS têm o arquivo), sem biblioteca.

use std::fs::File;
use std::io::Read;

/// 128 bits do sistema. Falha ao ler `/dev/urandom` é pânico: sem aleatório não há token seguro,
/// e o pânico cai no `JoinHandle` do pedido, que responde 500 e não derruba o servidor.
pub fn random_u128() -> u128 {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .expect("não consegui ler /dev/urandom");
    u128::from_le_bytes(bytes)
}

/// Um `uuid4().hex` do Python: 32 dígitos hexadecimais com os bits de versão (4) e variante.
pub fn uuid4() -> u128 {
    (random_u128() & !(0xf << 76) | (4 << 76)) & !(0x3 << 62) | (0x2 << 62)
}

pub fn hex(id: u128) -> String {
    format!("{id:032x}")
}
