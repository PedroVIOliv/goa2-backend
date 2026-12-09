//! O disco: o log de decisões de cada partida (`replays/<id>.jsonl`, no formato do Python) e o
//! `games/<id>.meta.json` com o que o log não tem (tokens, nomes, opções).
//!
//! **O log é o save** (`docs/pesquisa/servidor-rust.md`, 5.2): uma linha por lance, acrescentada
//! sem `fsync`, como o Python. Nada de estado serializado. Quem refaz a partida é o motor
//! (`goa2::engine::replay`); aqui só se lê e se escreve arquivo.
//!
//! Escreve-se abrindo o arquivo a cada linha (como o Python): uma partida parada não segura
//! descritor de arquivo, então o número de partidas no disco não esbarra no limite do processo.

use goa2::engine::clock::TimeControl;
use goa2::engine::replay::{RULES_VERSION, Setup, is_decision};
use goa2::engine::session::GameOptions;
use goa2::engine::starting_positions::{SwapRequest, id_hex};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// As duas pastas do disco. `None` na configuração é "log desligado": nada é escrito, nem na
/// memória nem em arquivo, e a partida não volta depois de um reinício.
#[derive(Clone, Debug)]
pub struct Store {
    /// `GOA2_REPLAY_DIR` (padrão `data/replays`): `<id>.jsonl`.
    pub replays: PathBuf,
    /// `GOA2_SAVE_DIR` (padrão `data/games`): `<id>.meta.json`.
    pub games: PathBuf,
}

impl Store {
    pub fn log_path(&self, id: &str) -> PathBuf {
        self.replays.join(format!("{id}.jsonl"))
    }

    pub fn meta_path(&self, id: &str) -> PathBuf {
        self.games.join(format!("{id}.meta.json"))
    }
}

/// Segundos desde 1970, como o `time.time()` do Python.
pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// O cabeçalho do log, na ordem das chaves do Python (`ReplayRecorder.record_setup`). A semente
/// vai por tipo: o `Value` do `serde_json` não guarda número de 128 bits.
#[derive(Serialize)]
struct SetupLine<'a> {
    v: u32,
    #[serde(rename = "type")]
    kind: &'a str,
    game_id: &'a str,
    map: &'a str,
    red: &'a [String],
    blue: &'a [String],
    game_type: &'a str,
    cheats: bool,
    seed: u128,
    tie_breaker_team: Option<&'a str>,
    player_names: &'a Map<String, Value>,
    rules_version: u32,
    time_control: Option<Value>,
    engine: String,
    created_at: f64,
    ts: f64,
}

/// O `engine` do cabeçalho do log: o servidor que o gravou (o Python grava o commit do git).
pub fn engine_name() -> String {
    format!("goa2-rust-{}", env!("CARGO_PKG_VERSION"))
}

/// A linha de cabeçalho de uma partida nova.
pub fn setup_line(
    game_id: &str,
    setup: &Setup,
    player_names: &Map<String, Value>,
    created_at: f64,
) -> Result<String, String> {
    serde_json::to_string(&SetupLine {
        v: 1,
        kind: "setup",
        game_id,
        map: &setup.map,
        red: &setup.red,
        blue: &setup.blue,
        game_type: match setup.game_type {
            goa2::domain::state::GameType::Quick => "QUICK",
            goa2::domain::state::GameType::Long => "LONG",
        },
        cheats: setup.cheats,
        seed: setup.seed,
        tie_breaker_team: setup.tie_breaker.map(|t| match t {
            goa2::domain::board::Team::Red => "RED",
            goa2::domain::board::Team::Blue => "BLUE",
        }),
        player_names,
        rules_version: RULES_VERSION,
        time_control: setup.time_control.as_ref().map(TimeControl::to_json),
        engine: engine_name(),
        created_at,
        ts: created_at,
    })
    .map_err(|e| e.to_string())
}

/// Cria o log com o cabeçalho. Falha se o arquivo já existe: dois jogos não dividem um log.
pub fn create_log(path: &Path, header: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(header.as_bytes())?;
    file.write_all(b"\n")
}

/// Acrescenta uma linha ao log (uma só `write`, sem `fsync`).
pub fn append_line(path: &Path, line: &str) -> io::Result<()> {
    let mut text = String::with_capacity(line.len() + 1);
    text.push_str(line);
    text.push('\n');
    OpenOptions::new()
        .append(true)
        .open(path)?
        .write_all(text.as_bytes())
}

/// Apara a linha que uma escrita que falhou (disco cheio) deixou pela metade no fim do log: sem
/// isto a próxima linha se colaria nela e estragaria as duas. Só roda depois de uma falha.
pub fn trim_partial_line(path: &Path) -> io::Result<()> {
    let bytes = fs::read(path)?;
    let keep = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |i| i + 1);
    if keep < bytes.len() {
        OpenOptions::new()
            .write(true)
            .open(path)?
            .set_len(keep as u64)?;
    }
    Ok(())
}

/// O log lido: o cabeçalho e as decisões (sem a telemetria do relógio).
#[derive(Debug)]
pub struct Log {
    pub setup: Setup,
    /// A linha do cabeçalho como foi gravada: o visualizador a devolve inteira (`setup` de
    /// `GET /replays/{id}`), com a semente de 128 bits intacta.
    pub header: String,
    pub decisions: Vec<Value>,
    /// Bytes até o último `\n`: o que vem depois é uma linha pela metade (queda de energia no meio
    /// da escrita).
    pub valid_len: u64,
    pub file_len: u64,
}

/// Lê o log. Uma última linha sem `\n` é descartada (`valid_len`); `NUL` ou JSON ruim no meio é
/// log danificado, e o erro diz qual linha.
pub fn read_log(path: &Path) -> Result<Log, String> {
    let bytes = fs::read(path).map_err(|e| format!("cannot read the replay log: {e}"))?;
    let file_len = bytes.len() as u64;
    let Some(last) = bytes.iter().rposition(|b| *b == b'\n') else {
        return Err("the replay log has no complete record".into());
    };
    let body = &bytes[..=last];
    if body.contains(&0) {
        return Err("the replay log is damaged (NUL bytes)".into());
    }
    let text = std::str::from_utf8(body).map_err(|_| "the replay log is not valid UTF-8")?;
    let mut lines = text
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty());
    let Some((_, first)) = lines.next() else {
        return Err("the replay log is empty".into());
    };
    let setup = Setup::parse(first).map_err(|e| e.to_string())?;
    let mut decisions = Vec::new();
    for (n, line) in lines {
        let record: Value = serde_json::from_str(line)
            .map_err(|e| format!("replay log line {} is not valid JSON: {e}", n + 1))?;
        if !record.is_object() {
            return Err(format!("replay log line {} is not an object", n + 1));
        }
        if is_decision(&record) {
            decisions.push(record);
        }
    }
    Ok(Log {
        setup,
        header: first.trim().to_string(),
        decisions,
        valid_len: last as u64 + 1,
        file_len,
    })
}

/// Corta a linha pela metade do fim do log, para as próximas linhas começarem limpas.
pub fn truncate_log(path: &Path, len: u64) -> io::Result<()> {
    OpenOptions::new().write(true).open(path)?.set_len(len)
}

/// `games/<id>.meta.json`: o que o log não tem. Os tokens ficam aqui (e só aqui): sem eles a
/// partida refeita não teria como autenticar ninguém.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Meta {
    pub version: u32,
    pub game_id: String,
    /// O id de cada herói na ordem da mesa (vermelhos, depois azuis): o índice é o lugar.
    pub heroes: Vec<String>,
    /// `token → hero_id`, na ordem da mesa.
    pub player_tokens: Map<String, Value>,
    pub spectator_token: String,
    /// `{hero_id: nome}`; vazio se ninguém deu nome.
    pub hero_names: Map<String, Value>,
    pub created_at: f64,
    /// Algum jogador já entrou (marca a primeira entrada).
    pub joined: bool,
    /// As opções da partida que mudam como ela se refaz (`GameOptions`).
    pub undo: bool,
    /// Os pedidos de troca de posição inicial pendentes: estado de tela que o log não guarda e que
    /// precisa sobreviver a um reinício (F11). Ausente até alguém pedir a primeira troca, então o
    /// arquivo da partida comum é o de sempre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub swaps: Option<SwapMeta>,
    /// O estado do relógio de uma partida com tempo (`Clock::to_json`): fica fora do log, que só
    /// guarda as escolhas automáticas, e precisa sobreviver a um reinício. Ausente numa partida
    /// sem tempo, então o arquivo dela é o de sempre.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<Value>,
    /// Os heróis que um bot joga (`bot_specs` do Python: `{id do herói: {"kind", "search"}}`).
    /// Ausente numa partida sem bot, então o arquivo dela é o de sempre.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub bot_specs: Map<String, Value>,
}

/// `Meta::swaps`: o contador dos ids de pedido já emitidos e os pedidos ainda pendentes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SwapMeta {
    pub issued: u64,
    pub requests: Vec<PendingSwap>,
}

/// Um pedido de troca pendente: o id em hexadecimal (32 dígitos, como na tela), quem pediu e quem
/// foi pedido (índices da mesa).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSwap {
    pub id: String,
    pub from: u8,
    pub to: u8,
}

impl SwapMeta {
    /// O que a sessão tem agora, em formato de disco; `None` se ninguém nunca pediu troca.
    pub fn of(issued: u64, requests: &[SwapRequest]) -> Option<SwapMeta> {
        (issued != 0 || !requests.is_empty()).then(|| SwapMeta {
            issued,
            requests: requests
                .iter()
                .map(|r| PendingSwap {
                    id: id_hex(r.id),
                    from: r.from,
                    to: r.to,
                })
                .collect(),
        })
    }

    /// `of(..) == Some(self)`, sem montar nada.
    pub fn is(&self, issued: u64, requests: &[SwapRequest]) -> bool {
        self.issued == issued
            && self.requests.len() == requests.len()
            && self
                .requests
                .iter()
                .zip(requests)
                .all(|(a, b)| a.from == b.from && a.to == b.to && a.id == id_hex(b.id))
    }

    /// Os pedidos como o motor os guarda; um id que não é hexadecimal vira pedido que não existe.
    pub fn requests(&self) -> Vec<SwapRequest> {
        self.requests
            .iter()
            .filter_map(|p| {
                Some(SwapRequest {
                    id: u128::from_str_radix(&p.id, 16).ok()?,
                    from: p.from,
                    to: p.to,
                })
            })
            .collect()
    }
}

impl Meta {
    pub fn options(&self) -> GameOptions {
        GameOptions { undo: self.undo }
    }

    /// Grava por inteiro, trocando o arquivo de uma vez (nunca fica um `meta.json` pela metade).
    pub fn write(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string(self).map_err(io::Error::other)?;
        let written = File::create(&tmp)
            .and_then(|mut file| file.write_all(text.as_bytes()))
            .and_then(|()| fs::rename(&tmp, path));
        if written.is_err() {
            // Disco cheio ou pasta sem permissão: o arquivo temporário meio escrito não fica para trás.
            let _ = fs::remove_file(&tmp);
        }
        written
    }

    pub fn read(path: &Path) -> Result<Meta, String> {
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str(&text).map_err(|e| e.to_string())
    }
}

/// Os `meta.json` da pasta, para o registro conhecer as partidas depois de um reinício.
pub fn read_metas(dir: &Path) -> Vec<(PathBuf, Result<Meta, String>)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().ends_with(".meta.json"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .map(|p| (p.clone(), Meta::read(&p)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use goa2::domain::state::GameType;

    fn setup() -> Setup {
        Setup {
            map: "forgotten_island".into(),
            red: vec!["Arien".into()],
            blue: vec!["Brogan".into()],
            game_type: GameType::Long,
            cheats: false,
            seed: u128::MAX - 12345,
            tie_breaker: None,
            rules_version: RULES_VERSION,
            time_control: None,
        }
    }

    #[test]
    fn the_header_has_the_python_keys_and_the_exact_128_bit_seed() {
        let line = setup_line("abc", &setup(), &Map::new(), 1.5).unwrap();
        assert!(line.starts_with(r#"{"v":1,"type":"setup","game_id":"abc","map":"forgotten_island","red":["Arien"],"blue":["Brogan"],"game_type":"LONG","cheats":false,"seed":340282366920938463463374607431768199110,"tie_breaker_team":null,"player_names":{},"rules_version":12,"time_control":null,"engine":"goa2-rust-"#), "{line}");
        assert_eq!(Setup::parse(&line).unwrap(), setup());
    }

    #[test]
    fn a_half_written_last_line_is_dropped_and_a_damaged_middle_is_an_error() {
        let dir = std::env::temp_dir().join(format!("goa2-store-{}", std::process::id()));
        let path = dir.join("x.jsonl");
        let header = setup_line("x", &setup(), &Map::new(), 1.0).unwrap();
        let _ = fs::remove_dir_all(&dir);
        create_log(&path, &header).unwrap();
        append_line(
            &path,
            r#"{"type":"pass","r":1,"t":1,"hero":"hero_arien","ts":2.0}"#,
        )
        .unwrap();
        append_line(&path, r#"{"type":"clock","event":"STARTED","r":1,"t":1}"#).unwrap();
        // Uma linha pela metade, como depois de uma queda de energia.
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(br#"{"type":"commit","r":1,"t":1,"he"#).unwrap();
        drop(f);
        let log = read_log(&path).unwrap();
        assert_eq!(
            log.decisions.len(),
            1,
            "o relógio não é decisão, a linha partida não conta"
        );
        assert!(log.valid_len < log.file_len);
        truncate_log(&path, log.valid_len).unwrap();
        append_line(
            &path,
            r#"{"type":"pass","r":1,"t":2,"hero":"hero_brogan","ts":3.0}"#,
        )
        .unwrap();
        assert_eq!(read_log(&path).unwrap().decisions.len(), 2);

        // Dois jogos não dividem um log.
        assert!(create_log(&path, &header).is_err());

        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"\x00\x00\x00\n").unwrap();
        drop(f);
        assert!(read_log(&path).unwrap_err().contains("NUL"));
        fs::write(&path, format!("{header}\nisto não é json\n")).unwrap();
        assert!(read_log(&path).unwrap_err().contains("line 2"));
        fs::write(&path, "").unwrap();
        assert!(read_log(&path).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn meta_round_trips_and_replaces_atomically() {
        let dir = std::env::temp_dir().join(format!("goa2-meta-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("g.meta.json");
        let mut meta = Meta {
            version: 1,
            game_id: "g".into(),
            heroes: vec!["hero_arien".into(), "hero_brogan".into()],
            player_tokens: Map::from_iter([
                ("tok1".to_string(), Value::from("hero_arien")),
                ("tok2".to_string(), Value::from("hero_brogan")),
            ]),
            spectator_token: "spec".into(),
            hero_names: Map::new(),
            created_at: 1.0,
            joined: false,
            undo: true,
            swaps: None,
            clock: None,
            bot_specs: Map::new(),
        };
        meta.write(&path).unwrap();
        // Sem pedido de troca o arquivo é o de sempre: a chave nem aparece.
        assert!(!fs::read_to_string(&path).unwrap().contains("swaps"));
        meta.joined = true;
        let asked = [SwapRequest {
            id: 0x1234_u128 << 100 | 0xabc,
            from: 0,
            to: 1,
        }];
        meta.swaps = SwapMeta::of(3, &asked);
        meta.write(&path).unwrap();
        let back = Meta::read(&path).unwrap();
        assert!(back.joined && back.undo);
        let swaps = back.swaps.as_ref().unwrap();
        assert!(swaps.is(3, &asked) && !swaps.is(2, &asked) && !swaps.is(3, &[]));
        assert_eq!(swaps.requests(), asked);
        assert_eq!(SwapMeta::of(0, &[]), None);
        assert_eq!(back.heroes, meta.heroes);
        assert_eq!(read_metas(&dir).len(), 1);
        assert!(!dir.join("g.meta.json.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }
}
