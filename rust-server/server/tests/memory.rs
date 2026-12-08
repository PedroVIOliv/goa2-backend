//! O teto de memória do servidor (F9, seção 2.4 do desenho): o binário de verdade, 8 partidas 4v4 só
//! de bots ao mesmo tempo, cada uma com 8 conexões de arquibancada que pedem `permessage-deflate`
//! como o navegador (então o servidor comprime 8 vezes cada atualização de cada partida), até todas
//! acabarem. No fim lê o pico de memória residente do processo (`VmHWM`, `/proc/<pid>/status`) e
//! falha se passar do teto.
//!
//! O teto é o do orçamento do servidor no Raspberry Pi (60 MB dos 200 MB do processo com os bots,
//! `bot-no-rust.md` 4.4). O teste roda no PC de trabalho (a conta do Pi é a mesma, mas o número
//! medido aqui é do x86_64 e do alocador do Linux; o aarch64 e o macOS não foram medidos). Só no
//! Linux: o `VmHWM` não existe no macOS.
#![cfg(target_os = "linux")]

use goa2::data::heroes;
use serde_json::json;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
#[path = "support/net.rs"]
mod net;
use net::{Ws, http, json_of, ws_path};

const GAMES: usize = 8;
const PER_TEAM: usize = 4;
/// Conexões de arquibancada por partida (o pior caso do desenho: uma por herói de uma mesa 4v4).
const WATCHERS: usize = 8;
/// O teto do servidor no Pi: 60 MB de memória residente no pico.
const CEILING_KB: u64 = 60 * 1024;
const WITHIN: Duration = Duration::from_secs(300);

/// O servidor como processo filho, morto no fim (só o que este teste abriu).
struct Server {
    child: Child,
    dir: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Server {
    fn start() -> (Server, SocketAddr) {
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("porta livre")
            .port();
        let dir = std::env::temp_dir().join(format!("goa2-f9-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let at = |name: &str| dir.join(name);
        let child = Command::new(env!("CARGO_BIN_EXE_goa2-server"))
            .env("GOA2_HOST", "127.0.0.1")
            .env("GOA2_PORT", port.to_string())
            // A régua do Pi: 2 threads de trabalho; as partidas escrevem o log no disco, como no jogo.
            .env("GOA2_WORKER_THREADS", "2")
            .env("GOA2_CREATE_LIMIT_PER_HOUR", "1000")
            .env("GOA2_BOT_PACE_MS", "0")
            .env("GOA2_REPLAY_DIR", at("replays"))
            .env("GOA2_SAVE_DIR", at("games"))
            .env("GOA2_SHARE_DIR", at("shares"))
            .env("GOA2_BUG_REPORT_DIR", at("bug_reports"))
            .env("GOA2_LOG_DIR", at("logs"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("o binário do servidor");
        let server = Server { child, dir };
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let up = Instant::now();
        while TcpStream::connect(addr).is_err() {
            assert!(
                up.elapsed() < Duration::from_secs(10),
                "o servidor não subiu"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        (server, addr)
    }

    /// `(VmHWM, VmRSS)` em KB, do `/proc`.
    fn memory(&self) -> (u64, u64) {
        let status = std::fs::read_to_string(format!("/proc/{}/status", self.child.id()))
            .expect("/proc do servidor");
        let kb = |name: &str| {
            status
                .lines()
                .find_map(|l| l.strip_prefix(name))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
                .unwrap_or_else(|| panic!("{name} não está em /proc/<pid>/status"))
        };
        (kb("VmHWM:"), kb("VmRSS:"))
    }
}

/// O que um espectador viu até o fim da partida: `(mensagens, bytes no fio, bytes de texto)`.
fn watch(addr: SocketAddr, path: String) -> (u64, u64, u64) {
    let (mut ws, head) = Ws::connect_with(
        addr,
        &path,
        Some("permessage-deflate; client_max_window_bits"),
    );
    assert!(head.contains("permessage-deflate"), "{head}");
    ws.0.set_read_timeout(Some(Duration::from_secs(60)))
        .unwrap();
    let (mut messages, mut wire, mut text) = (0, 0, 0);
    let start = Instant::now();
    while start.elapsed() < WITHIN {
        let (frame, on_wire) = ws.recv_raw();
        let body = frame.text();
        messages += 1;
        wire += on_wire as u64;
        text += body.len() as u64;
        if body.contains(r#""phase":"GAME_OVER""#) {
            return (messages, wire, text);
        }
    }
    panic!("a partida não acabou em {WITHIN:?}");
}

#[test]
fn eight_games_at_once_stay_under_the_memory_ceiling() {
    let all = heroes().expect("dados embutidos");
    let ready: Vec<_> = all
        .iter()
        .filter(|h| goa2::effects::hero_is_ready(h).unwrap_or(false))
        .collect();
    assert!(ready.len() >= PER_TEAM * 2);
    let (server, addr) = Server::start();
    let before = server.memory();

    let mut paths = Vec::new();
    for g in 0..GAMES {
        let table: Vec<_> = (0..PER_TEAM * 2)
            .map(|i| ready[(g * 3 + i) % ready.len()])
            .collect();
        let (red, blue) = table.split_at(PER_TEAM);
        let names =
            |side: &[&goa2::data::HeroDef]| side.iter().map(|h| h.name.clone()).collect::<Vec<_>>();
        let bots: serde_json::Map<String, serde_json::Value> = table
            .iter()
            .map(|h| (h.id.clone(), json!({"kind": "random"})))
            .collect();
        let body = json!({
            "map_name": "forgotten_island",
            "red_heroes": names(red),
            "blue_heroes": names(blue),
            "game_type": "QUICK",
            "bots": bots,
        })
        .to_string();
        let (status, text) = http(addr, "POST", "/games", Some(&body), None);
        assert_eq!(status, 201, "{text}");
        let created = json_of(&text);
        paths.push(ws_path(
            created["game_id"].as_str().unwrap(),
            created["spectator_token"].as_str().unwrap(),
        ));
    }

    let started = Instant::now();
    let watchers: Vec<_> = paths
        .iter()
        .flat_map(|p| (0..WATCHERS).map(move |_| p.clone()))
        .map(|path| std::thread::spawn(move || watch(addr, path)))
        .collect();
    let (mut messages, mut wire, mut text) = (0, 0, 0);
    for w in watchers {
        let (m, f, t) = w.join().expect("espectador");
        messages += m;
        wire += f;
        text += t;
    }
    let elapsed = started.elapsed();
    let (peak, resident) = server.memory();
    eprintln!(
        "memoria: {GAMES} partidas {PER_TEAM}x{PER_TEAM} x {WATCHERS} conexoes em {elapsed:.1?} | \
         {messages} mensagens, {} MB de texto em {} MB no fio | \
         VmHWM {:.1} MB, VmRSS {:.1} MB no fim, {:.1} MB antes das partidas | teto {} MB",
        text / 1_000_000,
        wire / 1_000_000,
        peak as f64 / 1024.0,
        resident as f64 / 1024.0,
        before.0 as f64 / 1024.0,
        CEILING_KB / 1024,
    );
    assert!(
        peak <= CEILING_KB,
        "o servidor chegou a {:.1} MB residentes, acima do teto de {} MB",
        peak as f64 / 1024.0,
        CEILING_KB / 1024
    );
}
