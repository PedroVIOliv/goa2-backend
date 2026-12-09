//! A configuração do processo, lida das variáveis de ambiente.
//!
//! Os tetos de produto (partidas na memória, espectadores) nascem **desligados**; os que protegem
//! a memória contra um cliente defeituoso (tamanho do quadro, filas, mensagens por segundo)
//! nascem ligados com folga. Todos mudam por variável (decisão 5 do Jonathan, 07/12/2026).

use crate::cors::Cors;
use crate::logging::Level;
use crate::store::Store;
use crate::textlog::{self, TextLogConfig};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Teto de produto: `None` é desligado.
pub type Cap = Option<usize>;

/// Quem pode usar as rotas de administração (`/replays`, `/shares`, `/bug-reports`), que mostram
/// as mãos e as cartas viradas de todos (`server/admin.py`). Sem nenhuma das duas variáveis as
/// rotas nem existem (404), e a visão onisciente fica fora de alcance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Admin {
    /// As rotas não são registradas (o padrão).
    Off,
    /// `GOA2_REPLAY_API` ligada (desenvolvimento): sem autenticação.
    Open,
    /// `GOA2_ADMIN_TOKEN`: `Authorization: Bearer <token>` em todo pedido.
    Token(String),
}

#[derive(Clone, Debug)]
pub struct Config {
    /// `GOA2_HOST` e `GOA2_PORT` (padrão `0.0.0.0:8000`).
    pub bind: SocketAddr,
    /// `GOA2_MAX_GAMES`: partidas na memória ao mesmo tempo. Desligado. Cheio, a partida parada há
    /// mais tempo e sem conexão sai da memória e volta do log no próximo acesso; se nenhuma pode
    /// sair (todas com conexão, ou sem log), a criação recebe 503 e a volta de uma partida, 1013.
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
    /// O disco: o log de decisões e o `meta.json` de cada partida. `None` é o log desligado
    /// (`GOA2_REPLAY=0`): nada vai para arquivo nem para a memória, e não há rewind, histórico nem
    /// volta depois de um reinício. O padrão do **processo** é ligado (`from_env`); o `Default`
    /// desta estrutura é desligado, para os testes não escreverem na pasta de trabalho.
    pub store: Option<Store>,
    /// `GOA2_MAX_LOG_RECORDS`: registros de decisão por partida (padrão 50 mil, ~5 MB; 0 desliga).
    /// Cheio, a partida para de aceitar jogadas (o que já está no log continua se refazendo).
    pub max_log_records: Cap,
    /// `GOA2_OVERRIDE_TIMEOUT_SECONDS`: o prazo de uma proposta de rewind. Padrão 120 s.
    pub override_timeout: Duration,
    /// `GOA2_REPLAY_API` e `GOA2_ADMIN_TOKEN` (ver `Admin`).
    pub admin: Admin,
    /// `GOA2_SHARE_DIR` (padrão `data/shares`): os replays compartilhados já assados. `None` (o
    /// `Default` da estrutura, para os testes não escreverem na pasta de trabalho) desliga o
    /// compartilhamento: nenhum link nasce e todo `/shared/...` é 404.
    pub share_dir: Option<PathBuf>,
    /// `GOA2_BUG_REPORT_DIR` (padrão `data/bug_reports`): um arquivo por relatório. `None` desliga
    /// o envio (`POST .../bug-reports` responde 503).
    pub bug_report_dir: Option<PathBuf>,
    /// `GOA2_MAX_BUG_REPORTS`: relatórios no disco, no servidor todo (padrão 5.000, ~4 MB; `0`
    /// desliga o teto). Cheio, o envio recebe 429. O Python só limita 10 por partida.
    pub max_bug_reports: Cap,
    /// `GOA2_MAX_BUG_REPORT_BYTES`: tamanho do corpo de um relatório (padrão 64 KiB, que cobre o
    /// título de 120 e a descrição de 4.000 caracteres até escritos como `\uXXXX`); acima, 413.
    pub max_bug_report_bytes: usize,
    /// `GOA2_REPLAY_JOBS`: quantos trabalhos pesados de replay correm juntos (refazer uma partida
    /// para a visão onisciente, assar um compartilhamento, os relatórios). Padrão 2; cada um é uma
    /// thread à parte com um `State` e uma visão na memória, fora da tarefa de qualquer partida.
    pub replay_jobs: usize,
    /// `GOA2_MAX_REPLAY_LIST`: quantos replays `GET /replays` lista, os mais novos (padrão
    /// 10.000; `0` desliga). O Python lista todos.
    pub max_replay_list: Cap,
    /// `GOA2_CREATE_LIMIT_PER_HOUR`: partidas criadas por IP por hora (padrão 5, como o Python;
    /// zero ou negativo também dá 5, porque o Python não tem como desligar). Passou, `POST /games`
    /// recebe 429 com `Retry-After`.
    pub create_limit_per_hour: usize,
    /// `FORWARDED_ALLOW_IPS` (o nome e o padrão do uvicorn: `127.0.0.1`; `*` confia em todos): de
    /// quem o `X-Forwarded-For` vale para achar o IP do cliente do limite de criação.
    pub forwarded_allow_ips: Vec<String>,
    /// `GOA2_GAME_TTL_DAYS` (padrão 5, como o Python; `0` desliga): uma partida sem nenhuma jogada
    /// há tanto tempo sai do servidor (os tokens deixam de valer). Entrar, assistir e reconectar não
    /// contam. O log fica como replay até o `replay_ttl`.
    pub game_ttl: Option<Duration>,
    /// `GOA2_REPLAY_TTL_DAYS` (padrão 30, como o Python; `0` desliga): um replay sem escrita há
    /// tanto tempo é apagado, a não ser que a partida ainda exista, tenha relatório de bug aberto ou
    /// link compartilhado.
    pub replay_ttl: Option<Duration>,
    /// `GOA2_MAX_DRAFTS`: rascunhos de draft na memória (desligado por padrão, como no Python, que
    /// nunca tira nenhum: decisão 5; o Pi liga o dele, sugestão 64). No teto o mais velho sai para
    /// o novo caber.
    pub max_drafts: Cap,
    /// `GOA2_DRAFT_TTL_HOURS`: quanto vale um rascunho desde a criação (desligado por padrão,
    /// decisão 5; sugestão para o Pi: 24). Passou, é como se não existisse.
    pub draft_ttl: Option<Duration>,
    /// `GOA2_TEST_DRAFT_SEED`: a semente (decimal, até 128 bits) de todo sorteio do draft (sortear
    /// os times, a moeda do primeiro time, os heróis do modo caos). **Só para teste**: a sonda
    /// repete no Rust o que o Python sorteou com a mesma semente.
    pub test_draft_seed: Option<u128>,
    /// O log de texto de cada partida (`logs/games/<id>.log`, como o Python). `None` é desligado
    /// (`GOA2_TEXT_LOG=0`). O processo nasce com ele ligado (`from_env`); o `Default` da estrutura
    /// é desligado, para os testes não escreverem na pasta de trabalho.
    pub text_log: Option<TextLogConfig>,
    /// Quanto uma partida terminada, sem conexão, fica parada na memória antes de sair dela
    /// (`FINISHED_GAME_IDLE_SECONDS` do Python: 1 h). Sem variável de ambiente: só os testes mexem.
    pub finished_idle: Duration,
    /// `GOA2_BOT_PACE_MS` (padrão 500, o `BOT_ACTION_PACING_SECONDS` do Python): a pausa entre duas
    /// jogadas de bot numa mesa com humano, para a tela acompanhar. Mesa só de bots não espera.
    /// `0` desliga a pausa (os testes).
    pub bot_pace: Duration,
    /// `GOA2_BOT_SEARCHES` (padrão 2, o `PROD_SEARCH_CONCURRENCY` do Python): quantas decisões de
    /// bot são calculadas ao mesmo tempo no processo todo. As outras esperam a vez.
    pub bot_searches: usize,
    /// `GOA2_SEARCH_WORKERS` (padrão 1, `search_workers()` do Python): quantas threads buscam cada
    /// decisão do `ismcts`. Acima de `goa2_bot::search::MAX_WORKERS` fica no teto. Zero ou
    /// negativo vira 1, como o `max(1, int(...))` do Python.
    pub search_workers: usize,
    /// `GOA2_HYBRID_VALUE_MODEL` (`caminho:digest`, o mesmo valor do servidor do Python): o `ismcts`
    /// sem `artifact` avalia as folhas com a rede (B11b, `crate::model`). `None`: folha de material.
    pub hybrid_model: Option<String>,
    /// `GOA2_HYBRID_MAX_RECORDS` e `GOA2_HYBRID_MAX_EDGES` (padrão 2048 e 12288, a proposta do B9
    /// para o Pi: uns 5,5 MiB de rascunho por thread de busca): a posição da folha hybrid acima
    /// do teto não é avaliada e a decisão cai para a regra de bolso (`fallback=error`). O Python
    /// não tem teto (diferença de propósito). `0` nas duas: o teto da própria rede (16384 e 65536).
    pub hybrid_ceiling: Option<(usize, usize)>,
    /// Quanto uma decisão do `ismcts` espera uma vaga das `bot_searches` antes de cair para a regra
    /// de bolso (`PROD_QUEUE_TIMEOUT_SECONDS`: 1 s). Sem variável de ambiente: só os testes mexem.
    pub bot_queue_timeout: Duration,
    /// `GOA2_WS_DEFLATE_LEVEL` (padrão 2): o nível do deflate das mensagens do WebSocket, de 1 (o
    /// mais rápido) a 9; `0` não aceita a compressão (o servidor responde sem a extensão). O
    /// uvicorn usa o nível 6; o 2 custa 1/3 do tempo e 18% a mais de bytes (seção 4.1 do desenho).
    pub ws_deflate_level: u32,
    /// `GOA2_CORS_ORIGINS` e `GOA2_CORS_ORIGIN_REGEX`: o CORS do Starlette (`cors.rs`). `None`
    /// (o padrão, como no Python) é desligado: nenhum cabeçalho CORS e nenhum preflight.
    pub cors: Option<Arc<Cors>>,
    /// `GOA2_LOG_LEVEL` (padrão `INFO`, como o Python): quais linhas do processo saem no `stderr`.
    pub log_level: Level,
    /// `GOA2_VERIFY_REPLAYS` (padrão ligado; só o texto `0` desliga, como no Python): no fim da
    /// partida o servidor refaz o log do começo e avisa no log do processo se não confere.
    pub verify_replays: bool,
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
            store: None,
            max_log_records: Some(50_000),
            override_timeout: crate::live::OVERRIDE_TIMEOUT,
            admin: Admin::Off,
            text_log: None,
            share_dir: None,
            bug_report_dir: None,
            max_bug_reports: Some(5_000),
            max_bug_report_bytes: 64 * 1024,
            replay_jobs: 2,
            max_replay_list: Some(10_000),
            create_limit_per_hour: crate::rate_limit::DEFAULT_PER_HOUR,
            forwarded_allow_ips: vec!["127.0.0.1".into()],
            game_ttl: Some(Duration::from_secs(5 * 86_400)),
            replay_ttl: Some(Duration::from_secs(30 * 86_400)),
            finished_idle: Duration::from_secs(3600),
            max_drafts: None,
            draft_ttl: None,
            test_draft_seed: None,
            bot_pace: Duration::from_millis(500),
            bot_searches: 2,
            search_workers: 1,
            hybrid_model: None,
            hybrid_ceiling: Some(crate::model::DEFAULT_CEILING),
            bot_queue_timeout: Duration::from_secs(1),
            ws_deflate_level: 2,
            cors: None,
            log_level: Level::Info,
            verify_replays: true,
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

/// Uma chave liga/desliga que o Python lê como `("1", "true", "yes", "on")`; vazia é desligada, e o
/// que não se reconhece também (`GOA2_REPLAY_API=banana` não abre a visão onisciente).
fn flag(name: &str) -> bool {
    var(name).is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

/// As variáveis do Python que ligam um modelo da busca que este servidor não porta: aqui não têm
/// efeito (`GOA2_HYBRID_VALUE_MODEL` é lida, B11b; o modelo compacto e a busca com `search.artifact`
/// são diferenças de propósito, `docs/pesquisa/servidor-rust.md` seção 7).
pub const LEARNED_SEARCH_ENV: [&str; 2] = ["GOA2_COMPACT_VALUE_MODEL", "GOA2_MODEL_ARTIFACT_ROOT"];

/// As de `LEARNED_SEARCH_ENV` que estão definidas (e não vazias) neste processo.
pub fn learned_search_env_set() -> Vec<&'static str> {
    LEARNED_SEARCH_ENV
        .into_iter()
        .filter(|name| var(name).is_some())
        .collect()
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
        c.max_log_records = match number::<usize>("GOA2_MAX_LOG_RECORDS")? {
            None => c.max_log_records,
            Some(0) => None,
            Some(n) => Some(n),
        };
        if let Some(secs) = number::<u64>("GOA2_OVERRIDE_TIMEOUT_SECONDS")? {
            if secs == 0 {
                return Err("GOA2_OVERRIDE_TIMEOUT_SECONDS precisa ser maior que zero".into());
            }
            c.override_timeout = Duration::from_secs(secs);
        }
        c.admin = match (flag("GOA2_REPLAY_API"), var("GOA2_ADMIN_TOKEN")) {
            (true, _) => Admin::Open,
            (false, Some(token)) => Admin::Token(token.trim().to_string()),
            (false, None) => Admin::Off,
        };
        c.share_dir = Some(PathBuf::from(
            var("GOA2_SHARE_DIR").unwrap_or_else(|| "data/shares".into()),
        ));
        c.bug_report_dir = Some(PathBuf::from(
            var("GOA2_BUG_REPORT_DIR").unwrap_or_else(|| "data/bug_reports".into()),
        ));
        c.max_bug_reports = match number::<usize>("GOA2_MAX_BUG_REPORTS")? {
            None => c.max_bug_reports,
            Some(0) => None,
            Some(n) => Some(n),
        };
        c.max_bug_report_bytes = positive("GOA2_MAX_BUG_REPORT_BYTES", c.max_bug_report_bytes)?;
        c.replay_jobs = positive("GOA2_REPLAY_JOBS", c.replay_jobs)?;
        c.bot_searches = positive("GOA2_BOT_SEARCHES", c.bot_searches)?;
        if let Some(n) = number::<i64>("GOA2_SEARCH_WORKERS")? {
            // `max(1, int(...))`; o teto (`MAX_WORKERS`) é o do `SearchBot`.
            c.search_workers = usize::try_from(n.max(1)).unwrap_or(1);
        }
        c.hybrid_model = var("GOA2_HYBRID_VALUE_MODEL");
        let records = number::<usize>("GOA2_HYBRID_MAX_RECORDS")?;
        let edges = number::<usize>("GOA2_HYBRID_MAX_EDGES")?;
        if records.is_some() || edges.is_some() {
            let (default_records, default_edges) = crate::model::DEFAULT_CEILING;
            let pair = (
                records.unwrap_or(default_records),
                edges.unwrap_or(default_edges),
            );
            // `0` nas duas desliga o teto do servidor (fica o da rede); só uma em `0` é engano.
            c.hybrid_ceiling = match pair {
                (0, 0) => None,
                (0, _) | (_, 0) => {
                    return Err(
                        "GOA2_HYBRID_MAX_RECORDS e GOA2_HYBRID_MAX_EDGES: use as duas em 0 ou nenhuma"
                            .into(),
                    );
                }
                pair => Some(pair),
            };
        }
        if let Some(level) = number::<u32>("GOA2_WS_DEFLATE_LEVEL")? {
            if level > 9 {
                return Err(format!(
                    "GOA2_WS_DEFLATE_LEVEL={level} precisa estar entre 0 e 9"
                ));
            }
            c.ws_deflate_level = level;
        }
        c.verify_replays = std::env::var("GOA2_VERIFY_REPLAYS").map_or(true, |v| v != "0");
        if let Some(level) = var("GOA2_LOG_LEVEL") {
            c.log_level = Level::parse(&level)?;
        }
        c.cors = Cors::from_vars(
            &var("GOA2_CORS_ORIGINS").unwrap_or_default(),
            &var("GOA2_CORS_ORIGIN_REGEX").unwrap_or_default(),
        )?
        .map(Arc::new);
        if let Some(ms) = number::<u64>("GOA2_BOT_PACE_MS")? {
            c.bot_pace = Duration::from_millis(ms);
        }
        c.max_replay_list = match number::<usize>("GOA2_MAX_REPLAY_LIST")? {
            None => c.max_replay_list,
            Some(0) => None,
            Some(n) => Some(n),
        };
        // Como o Python: o que não é positivo cai no padrão.
        if let Some(n) = number::<i64>("GOA2_CREATE_LIMIT_PER_HOUR")?
            && let Ok(n) = usize::try_from(n)
            && n > 0
        {
            c.create_limit_per_hour = n;
        }
        if let Some(list) = var("FORWARDED_ALLOW_IPS") {
            c.forwarded_allow_ips = list
                .split(',')
                .map(|h| h.trim().to_string())
                .filter(|h| !h.is_empty())
                .collect();
        }
        let days = |name: &str, current: Option<Duration>| -> Result<Option<Duration>, String> {
            Ok(match number::<u64>(name)? {
                None => current,
                Some(0) => None,
                Some(d) => Some(Duration::from_secs(d.saturating_mul(86_400))),
            })
        };
        c.max_drafts = match number::<usize>("GOA2_MAX_DRAFTS")? {
            None => c.max_drafts,
            Some(0) => None,
            Some(n) => Some(n),
        };
        c.draft_ttl = match number::<u64>("GOA2_DRAFT_TTL_HOURS")? {
            None => c.draft_ttl,
            Some(0) => None,
            Some(h) => Some(Duration::from_secs(h.saturating_mul(3600))),
        };
        c.test_draft_seed = number("GOA2_TEST_DRAFT_SEED")?;
        c.game_ttl = days("GOA2_GAME_TTL_DAYS", c.game_ttl)?;
        c.replay_ttl = days("GOA2_REPLAY_TTL_DAYS", c.replay_ttl)?;
        // O log nasce ligado, como o resto do que o Python já tem (decisão 7).
        let replay = match var("GOA2_REPLAY") {
            None => true,
            Some(v) => match v.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "on" => true,
                "0" | "false" | "off" => false,
                _ => return Err(format!("GOA2_REPLAY={v:?} deve ser 0 ou 1")),
            },
        };
        if replay {
            c.store = Some(Store {
                replays: PathBuf::from(
                    var("GOA2_REPLAY_DIR").unwrap_or_else(|| "data/replays".into()),
                ),
                games: PathBuf::from(var("GOA2_SAVE_DIR").unwrap_or_else(|| "data/games".into())),
            });
        }
        // O log de texto nasce ligado, como o do Python, mas com teto de 1 MiB por partida.
        let text = match var("GOA2_TEXT_LOG") {
            None => true,
            Some(v) => match v.trim().to_ascii_lowercase().as_str() {
                "1" | "true" | "on" => true,
                "0" | "false" | "off" => false,
                _ => return Err(format!("GOA2_TEXT_LOG={v:?} deve ser 0 ou 1")),
            },
        };
        if text {
            c.text_log = Some(TextLogConfig {
                dir: PathBuf::from(var("GOA2_LOG_DIR").unwrap_or_else(|| "logs/games".into())),
                max_bytes: match number::<u64>("GOA2_TEXT_LOG_MAX_BYTES")? {
                    None => Some(textlog::DEFAULT_MAX_BYTES),
                    Some(0) => None,
                    Some(n) => Some(n),
                },
            });
        }
        Ok(c)
    }

    /// As pastas de partidas, de replays e de logs de texto que existem têm de se deixar ler: sem
    /// isso o servidor subiria vazio, como se as partidas tivessem sumido. O Python também não sobe
    /// quando a de logs não se lê (`_cleanup_orphaned_logs`). A que ainda não existe nasce na
    /// primeira gravação, e a só de leitura sobe (as gravações esperam o disco, como no Python).
    pub fn check_dirs(&self) -> Result<(), String> {
        let dirs = self
            .store
            .iter()
            .flat_map(|s| [&s.games, &s.replays])
            .chain(self.text_log.iter().map(|t| &t.dir));
        for dir in dirs {
            if let Err(e) = std::fs::read_dir(dir)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                return Err(format!("não consigo ler a pasta {}: {e}", dir.display()));
            }
        }
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn an_unreadable_folder_stops_the_server_and_a_missing_or_read_only_one_does_not() {
        let root = std::env::temp_dir().join(format!("goa2-check-dirs-{}", std::process::id()));
        let logs = root.join("logs");
        std::fs::create_dir_all(&logs).unwrap();
        let config = Config {
            store: Some(Store {
                replays: root.join("data/replays"),
                games: root.join("data/games"),
            }),
            text_log: Some(TextLogConfig {
                dir: logs.clone(),
                max_bytes: None,
            }),
            ..Config::default()
        };
        assert_eq!(config.check_dirs(), Ok(()), "a de dados ainda não existe");
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o555)).unwrap();
        assert_eq!(config.check_dirs(), Ok(()), "só leitura sobe");
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o000)).unwrap();
        let refused = config.check_dirs();
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        let message = refused.unwrap_err();
        assert!(message.contains(&logs.display().to_string()), "{message}");
    }
}
