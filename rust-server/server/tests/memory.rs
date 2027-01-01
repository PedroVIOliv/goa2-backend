//! The server's memory cap (F9, section 2.4 of the design): the real binary, 8 4v4 games of
//! only bots at the same time, each with 8 stands connections that ask for `permessage-deflate`
//! like the browser (so the server compresses each update of each game 8 times), until all
//! end. At the end it reads the process's peak resident memory (`VmHWM`, `/proc/<pid>/status`) and
//! fails if it goes over the cap.
//!
//! The cap is the server's budget on the Raspberry Pi (60 MB of the process's 200 MB with the bots,
//! `bot-no-rust.md` 4.4). The test runs on the work PC (the Pi's computation is the same, but the number
//! measured here is x86_64's and Linux's allocator; aarch64 and macOS were not measured). Linux
//! only: `VmHWM` does not exist on macOS.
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
/// Stands connections per game (the design's worst case: one per hero of a 4v4 table).
const WATCHERS: usize = 8;
/// The server's cap on the Pi: 60 MB of resident memory at the peak.
const CEILING_KB: u64 = 60 * 1024;
const WITHIN: Duration = Duration::from_secs(300);

/// The server as a child process, killed at the end (only what this test opened).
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
            .expect("free port")
            .port();
        let dir = std::env::temp_dir().join(format!("goa2-f9-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let at = |name: &str| dir.join(name);
        let child = Command::new(env!("CARGO_BIN_EXE_goa2-server"))
            .env("GOA2_HOST", "127.0.0.1")
            .env("GOA2_PORT", port.to_string())
            // The Pi's benchmark: 2 worker threads; the games write the log to disk, as in the real game.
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
            .expect("the server binary");
        let server = Server { child, dir };
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let up = Instant::now();
        while TcpStream::connect(addr).is_err() {
            assert!(
                up.elapsed() < Duration::from_secs(10),
                "the server did not start"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        (server, addr)
    }

    /// `(VmHWM, VmRSS)` in KB, from `/proc`.
    fn memory(&self) -> (u64, u64) {
        let status = std::fs::read_to_string(format!("/proc/{}/status", self.child.id()))
            .expect("/proc do servidor");
        let kb = |name: &str| {
            status
                .lines()
                .find_map(|l| l.strip_prefix(name))
                .and_then(|v| v.trim().trim_end_matches("kB").trim().parse().ok())
                .unwrap_or_else(|| panic!("{name} is not in /proc/<pid>/status"))
        };
        (kb("VmHWM:"), kb("VmRSS:"))
    }
}

/// What a spectator saw to the end of the game: `(messages, bytes on the wire, bytes of text)`.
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
    panic!("the game did not end within {WITHIN:?}");
}

#[test]
fn eight_games_at_once_stay_under_the_memory_ceiling() {
    let all = heroes().expect("embedded data");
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
        let (m, f, t) = w.join().expect("spectator");
        messages += m;
        wire += f;
        text += t;
    }
    let elapsed = started.elapsed();
    let (peak, resident) = server.memory();
    eprintln!(
        "memory: {GAMES} games {PER_TEAM}x{PER_TEAM} x {WATCHERS} connections in {elapsed:.1?} | \
         {messages} messages, {} MB of text in {} MB on the wire | \
         VmHWM {:.1} MB, VmRSS {:.1} MB at the end, {:.1} MB before the games | cap {} MB",
        text / 1_000_000,
        wire / 1_000_000,
        peak as f64 / 1024.0,
        resident as f64 / 1024.0,
        before.0 as f64 / 1024.0,
        CEILING_KB / 1024,
    );
    assert!(
        peak <= CEILING_KB,
        "the server reached {:.1} MB resident, above the cap of {} MB",
        peak as f64 / 1024.0,
        CEILING_KB / 1024
    );
}
