//! Measurement of the view sending (F3): time and allocation of each command, end to end in the game's
//! task (`Live::handle`), without a network.
//!
//! Plays a whole game (or `--decisoes N`) as a client: each player has a connection, the
//! choices come from a seeded draw, and at each command it measures the time and the allocations inside
//! `handle`, which includes the engine and the assembly and sending of all the messages. The same seed gives the
//! same game and the same messages, so the same example compiled before and after a
//! change measures the same work: the `hash` at the end (all the bytes sent) must be equal.
//!
//! Usage (from the repo root):
//!   cargo build --release -p goa2-server --example envio
//!   taskset -c 5 target/release/examples/envio [--mesa 1x1|3x3|5x5] [--espectadores N]
//!       [--decisoes N] [--semente N] [--mapa forgotten_island] [--tipo QUICK|LONG]
//!       [--herois A,B,C,...] [--comprimir NIVEL]
//!
//! Without `--herois` the table uses ready-made heroes, cycling through the list from the seed.
//!
//! `--comprimir NIVEL` (F9) also sends each message of each connection through a real WebSocket
//! (`socket::Socket` over a sink that only counts bytes), with `permessage-deflate` at the given level and
//! without a window between messages, as in the server; `0` goes through the same path without compressing. It measures
//! separately the time and allocations of that sending per command (what `handle` costs does not change) and the bytes
//! that would go on the wire. The `hash=` remains that of the text bytes, equal with or without the option.

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, Phase, create_game};
use goa2::domain::wire::Events;
use goa2::engine::session::GameOptions;
use goa2_server::live::{Cmd, Live, Out, Seat};
use goa2_server::socket::{Deflate, Socket};
use serde_json::Map;
use std::alloc::{GlobalAlloc, Layout, System};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::task::{Context, Poll};
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::mpsc;

#[path = "../tests/support/drive.rs"]
mod drive;
use drive::{Rng, next_move};

/// The default allocator with counters: how many allocations, how many bytes requested and the peak of live bytes.
struct Counting;

static ALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        BYTES.fetch_add(layout.size() as u64, Relaxed);
        let live = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(live, Relaxed);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        BYTES.fetch_add(new_size as u64, Relaxed);
        let live = LIVE.fetch_add(new_size, Relaxed) + new_size - layout.size();
        LIVE.fetch_sub(layout.size(), Relaxed);
        PEAK.fetch_max(live, Relaxed);
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

/// 64-bit FNV-1a over everything that goes out: serves as proof that two binaries send the same
/// bytes.
struct Fnv(u64);

impl Fnv {
    fn eat(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    }
}

/// The WebSocket's underlying stream in the benchmark: reads nothing and only counts what it writes.
struct Wire(Arc<AtomicU64>);

impl AsyncWrite for Wire {
    fn poll_write(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.0.fetch_add(buf.len() as u64, Relaxed);
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

impl AsyncRead for Wire {
    fn poll_read(
        self: Pin<&mut Self>,
        _: &mut Context<'_>,
        _: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Poll::Pending
    }
}

/// One WebSocket per connection, for `--comprimir`: the server's `Socket` over the sink.
struct Sockets {
    runtime: tokio::runtime::Runtime,
    sockets: Vec<Socket<Wire>>,
    wire: Arc<AtomicU64>,
    /// What the sending cost since the last reading (summed across the connections).
    cost: Cost,
}

impl Sockets {
    fn new(level: u32, conns: usize) -> Sockets {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .expect("runtime");
        let deflate = Deflate::new(level);
        let wire = Arc::new(AtomicU64::new(0));
        let sockets = (0..conns)
            .map(|_| {
                let extension = (level > 0).then_some(
                    "permessage-deflate; server_no_context_takeover; client_no_context_takeover",
                );
                let ws = yawc::WebSocket::from_stream_with_extensions(
                    Wire(Arc::clone(&wire)),
                    yawc::Role::Server,
                    extension,
                    deflate.options(64 * 1024),
                )
                .expect("the benchmark's WebSocket");
                Socket::new(ws)
            })
            .collect();
        Sockets {
            runtime,
            sockets,
            wire,
            cost: Cost::default(),
        }
    }

    /// Sends `text` through connection `index` and adds up the cost.
    fn send(&mut self, index: usize, text: &bytes::Bytes) {
        let (a0, b0) = (ALLOCS.load(Relaxed), BYTES.load(Relaxed));
        let start = Instant::now();
        let sent = self
            .runtime
            .block_on(self.sockets[index].send_text(text.clone()));
        assert!(sent, "the sink never fails");
        self.cost.nanos += start.elapsed().as_nanos() as u64;
        self.cost.allocs += ALLOCS.load(Relaxed) - a0;
        self.cost.bytes += BYTES.load(Relaxed) - b0;
    }
}

/// What the connections received.
struct Seen {
    hash: Fnv,
    messages: u64,
    bytes: u64,
    errors: u64,
}

impl Seen {
    /// Empties each connection's queue, counting and adding the bytes to the hash (and, with `--comprimir`,
    /// sending each message through the connection's WebSocket).
    fn drain(&mut self, conns: &mut [Seatless], mut sockets: Option<&mut Sockets>) {
        for (index, c) in conns.iter_mut().enumerate() {
            while let Ok(out) = c.rx.try_recv() {
                if let Out::Text(t) = out {
                    if let Some(sockets) = sockets.as_deref_mut() {
                        sockets.send(index, &t);
                    }
                    self.messages += 1;
                    self.bytes += t.len() as u64;
                    if t.starts_with(br#"{"type":"ERROR""#) {
                        self.errors += 1;
                        if self.errors == 1 {
                            eprintln!("first error: {}", String::from_utf8_lossy(&t));
                        }
                    }
                    self.hash.eat(&c.conn.to_le_bytes());
                    self.hash.eat(&t);
                }
            }
        }
    }
}

struct Seatless {
    conn: u64,
    rx: mpsc::Receiver<Out>,
}

/// What one command cost.
#[derive(Default, Clone, Copy)]
struct Cost {
    nanos: u64,
    allocs: u64,
    bytes: u64,
}

fn measure(live: &mut Live, cmd: Cmd) -> Cost {
    let (a0, b0) = (ALLOCS.load(Relaxed), BYTES.load(Relaxed));
    let start = Instant::now();
    live.handle(cmd);
    let nanos = start.elapsed().as_nanos() as u64;
    Cost {
        nanos,
        allocs: ALLOCS.load(Relaxed) - a0,
        bytes: BYTES.load(Relaxed) - b0,
    }
}

fn median(v: &mut [u64]) -> u64 {
    v.sort_unstable();
    v.get(v.len() / 2).copied().unwrap_or(0)
}

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let table = arg(&args, "--mesa").unwrap_or("1x1");
    let per_team: usize = table
        .split('x')
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(1);
    let spectators: usize = arg(&args, "--espectadores")
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    let max_decisions: usize = arg(&args, "--decisoes")
        .and_then(|n| n.parse().ok())
        .unwrap_or(usize::MAX);
    let seed: u64 = arg(&args, "--semente")
        .and_then(|n| n.parse().ok())
        .unwrap_or(1);
    let compress: Option<u32> = arg(&args, "--comprimir").and_then(|n| n.parse().ok());
    let map = arg(&args, "--mapa").unwrap_or("forgotten_island");
    let kind = match arg(&args, "--tipo").unwrap_or("QUICK") {
        "LONG" => GameType::Long,
        _ => GameType::Quick,
    };

    let all = heroes().expect("embedded data");
    let ready: Vec<&str> = all
        .iter()
        .filter(|h| goa2::effects::hero_is_ready(h).unwrap_or(false))
        .map(|h| h.name.as_str())
        .collect();
    let names: Vec<&str> = match arg(&args, "--herois") {
        Some(list) => list.split(',').collect(),
        None => (0..per_team * 2)
            .map(|i| ready[(seed as usize * 5 + i) % ready.len()])
            .collect(),
    };
    let (red, blue) = names.split_at(names.len() / 2);
    let board = Board::builtin(map).expect("embedded map");
    let (game, mut st) = create_game(board, &all, red, blue, kind, u128::from(seed))
        .unwrap_or_else(|e| panic!("creation: {e}"));
    st.events = Events::on();
    let mut live = Live::new(
        "envio".into(),
        game,
        st,
        Map::new(),
        None,
        GameOptions { undo: true },
    );

    // One connection per hero and the spectators' ones. The queue is large: the loop empties it after each
    // command.
    let mut conns: Vec<Seatless> = Vec::new();
    let mut joins = Vec::new();
    let seats = (0..live.game.heroes.len() as u8)
        .map(Seat::Hero)
        .chain((0..spectators).map(|_| Seat::Spectator))
        .collect::<Vec<_>>();
    for (i, seat) in seats.iter().enumerate() {
        let (tx, rx) = mpsc::channel(8192);
        let conn = i as u64 + 1;
        joins.push(measure(
            &mut live,
            Cmd::Join {
                seat: *seat,
                conn,
                tx,
            },
        ));
        conns.push(Seatless { conn, rx });
    }

    let mut seen = Seen {
        hash: Fnv(0xcbf2_9ce4_8422_2325),
        messages: 0,
        bytes: 0,
        errors: 0,
    };
    let mut sockets = compress.map(|level| Sockets::new(level, conns.len()));
    seen.drain(&mut conns, sockets.as_mut());

    let mut send_costs: Vec<Cost> = Vec::new();
    let mut rng = Rng::from_seed(seed);
    let mut costs: Vec<Cost> = Vec::new();
    let baseline_live = LIVE.load(Relaxed);
    while live.st.phase != Phase::GameOver && costs.len() < max_decisions {
        let Some((hero, text)) = next_move(&live, &mut rng) else {
            eprintln!("nobody has anything to do at decision {}", costs.len());
            break;
        };
        let conn = u64::from(hero) + 1;
        if std::env::var("ENVIO_DEBUG").is_ok() {
            eprintln!("{conn} {}", &text[..text.len().min(200)]);
        }
        costs.push(measure(&mut live, Cmd::Text { conn, text }));
        if let Some(sockets) = sockets.as_mut() {
            sockets.cost = Cost::default();
        }
        seen.drain(&mut conns, sockets.as_mut());
        if let Some(sockets) = &sockets {
            send_costs.push(sockets.cost);
        }
        if seen.errors > 20 {
            eprintln!("too many errors, stopping at decision {}", costs.len());
            break;
        }
    }

    let n = costs.len().max(1) as u64;
    let mut nanos: Vec<u64> = costs.iter().map(|c| c.nanos).collect();
    let mut allocs: Vec<u64> = costs.iter().map(|c| c.allocs).collect();
    let mut bytes: Vec<u64> = costs.iter().map(|c| c.bytes).collect();
    let sum = |f: fn(&Cost) -> u64| costs.iter().map(f).sum::<u64>() / n;
    let join_first = joins.first().copied().unwrap_or_default();
    println!(
        "envio table={table} connections={} spectators={spectators} seed={seed} commands={} \
         messages={} bytes_per_message={} errors={}",
        conns.len(),
        costs.len(),
        seen.messages,
        seen.bytes / seen.messages.max(1),
        seen.errors,
    );
    println!(
        "command_us mean={:.1} median={:.1} | alloc mean={} median={} | bytes_alloc mean={} median={}",
        sum(|c| c.nanos) as f64 / 1000.0,
        median(&mut nanos) as f64 / 1000.0,
        sum(|c| c.allocs),
        median(&mut allocs),
        sum(|c| c.bytes),
        median(&mut bytes),
    );
    println!(
        "join_us first={:.1} alloc={} | peak_live_bytes={} live_at_end={}",
        join_first.nanos as f64 / 1000.0,
        join_first.allocs,
        PEAK.load(Relaxed),
        LIVE.load(Relaxed).saturating_sub(baseline_live),
    );
    if let (Some(level), Some(sockets)) = (compress, &sockets) {
        let m = send_costs.len().max(1) as u64;
        let mut send_nanos: Vec<u64> = send_costs.iter().map(|c| c.nanos).collect();
        let mut send_allocs: Vec<u64> = send_costs.iter().map(|c| c.allocs).collect();
        let wire = sockets.wire.load(Relaxed);
        println!(
            "compress level={level} wire_per_message={} ({:.1}% of the text) | send_us mean={:.1} median={:.1} | alloc mean={} median={}",
            wire / seen.messages.max(1),
            wire as f64 * 100.0 / seen.bytes.max(1) as f64,
            send_costs.iter().map(|c| c.nanos).sum::<u64>() as f64 / m as f64 / 1000.0,
            median(&mut send_nanos) as f64 / 1000.0,
            send_costs.iter().map(|c| c.allocs).sum::<u64>() / m,
            median(&mut send_allocs),
        );
    }
    println!("hash={:016x}", seen.hash.0);
}
