//! A configuração do processo, lida das variáveis de ambiente.
//!
//! Os tetos de produto (partidas na memória, espectadores) nascem **desligados**; os que protegem
//! a memória contra um cliente defeituoso (tamanho do quadro, filas, mensagens por segundo)
//! nascem ligados com folga. Todos mudam por variável (decisão 5 do Jonathan, 07/12/2026).

use std::net::SocketAddr;

/// Teto de produto: `None` é desligado.
pub type Cap = Option<usize>;

#[derive(Clone, Debug)]
pub struct Config {
    /// `GOA2_HOST` e `GOA2_PORT` (padrão `0.0.0.0:8000`).
    pub bind: SocketAddr,
    /// `GOA2_MAX_GAMES`: partidas na memória ao mesmo tempo. Desligado. Cheio, a criação recebe
    /// 503 (a fatia F5 troca isto por "a parada há mais tempo sai da memória").
    pub max_games: Cap,
    /// `GOA2_MAX_SPECTATORS`: espectadores por partida. Desligado. Cheio, o WebSocket fecha com
    /// 1013 (tente de novo mais tarde).
    pub max_spectators: Cap,
    /// `GOA2_MAX_MESSAGE_BYTES`: tamanho de uma mensagem recebida. Padrão 64 KiB; acima, 1009.
    pub max_message_bytes: usize,
    /// `GOA2_OUT_QUEUE`: mensagens à espera de envio por conexão. Padrão 8; cheia, a conexão
    /// lenta é fechada (1013) e o frontend reconecta e recebe o estado inteiro.
    pub out_queue: usize,
    /// `GOA2_COMMAND_QUEUE`: comandos à espera na tarefa da partida. Padrão 64; cheia, o autor
    /// recebe `ERROR`.
    pub command_queue: usize,
    /// `GOA2_MAX_MSGS_PER_SEC`: mensagens por conexão por segundo. Padrão 100; `0` desliga. Passou,
    /// o autor recebe `ERROR`; dois segundos seguidos passando, a conexão fecha (1008).
    pub max_msgs_per_sec: u32,
    /// `GOA2_TEST_SEED`: a semente (decimal, até 128 bits) de toda partida criada. **Só para
    /// teste**: serve para a sonda repetir no Rust a partida que gravou no Python.
    pub test_seed: Option<u128>,
    /// `GOA2_UNDO`: o desfazer (`ROLLBACK`) nas partidas criadas. Padrão ligado, como no Python;
    /// `0`, `false` ou `off` desliga: nenhuma foto é guardada e `can_rollback` não aparece.
    pub undo: bool,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            bind: SocketAddr::from(([0, 0, 0, 0], 8000)),
            max_games: None,
            max_spectators: None,
            max_message_bytes: 64 * 1024,
            out_queue: 8,
            command_queue: 64,
            max_msgs_per_sec: 100,
            test_seed: None,
            undo: true,
        }
    }
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn number<T: std::str::FromStr>(name: &str) -> Result<Option<T>, String> {
    match var(name) {
        None => Ok(None),
        Some(v) => v
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| format!("{name}={v:?} não é um número válido")),
    }
}

impl Config {
    /// Lê o ambiente. Valor que não é número é erro (melhor não subir do que subir com outro teto).
    pub fn from_env() -> Result<Config, String> {
        let mut c = Config::default();
        let host = var("GOA2_HOST").unwrap_or_else(|| c.bind.ip().to_string());
        let port = number::<u16>("GOA2_PORT")?.unwrap_or(c.bind.port());
        c.bind = format!("{host}:{port}")
            .parse()
            .map_err(|_| format!("GOA2_HOST={host:?} não é um endereço válido"))?;
        // Teto de produto: ausente ou 0 = desligado.
        let cap = |name: &str| number::<usize>(name).map(|n| n.filter(|n| *n > 0));
        c.max_games = cap("GOA2_MAX_GAMES")?;
        c.max_spectators = cap("GOA2_MAX_SPECTATORS")?;
        // Proteção de memória: precisa de um valor positivo.
        let positive = |name: &str, current: usize| -> Result<usize, String> {
            match number::<usize>(name)? {
                None => Ok(current),
                Some(0) => Err(format!("{name} precisa ser maior que zero")),
                Some(n) => Ok(n),
            }
        };
        c.max_message_bytes = positive("GOA2_MAX_MESSAGE_BYTES", c.max_message_bytes)?;
        c.out_queue = positive("GOA2_OUT_QUEUE", c.out_queue)?;
        c.command_queue = positive("GOA2_COMMAND_QUEUE", c.command_queue)?;
        c.max_msgs_per_sec = number("GOA2_MAX_MSGS_PER_SEC")?.unwrap_or(c.max_msgs_per_sec);
        c.test_seed = number("GOA2_TEST_SEED")?;
        if let Some(v) = var("GOA2_UNDO") {
            c.undo = match v.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "on" => true,
                "0" | "false" | "off" => false,
                _ => return Err(format!("GOA2_UNDO={v:?} deve ser 0 ou 1")),
            };
        }
        Ok(c)
    }
}
