//! Medição do envio da visão (F3): tempo e alocação de cada comando, ponta a ponta na tarefa da
//! partida (`Live::handle`), sem rede.
//!
//! Joga uma partida inteira (ou `--decisoes N`) como um cliente: cada jogador tem uma conexão, as
//! escolhas saem de um sorteio com semente, e a cada comando mede o tempo e as alocações dentro de
//! `handle`, que inclui o motor e a montagem e o envio de todas as mensagens. A mesma semente dá a
//! mesma partida e as mesmas mensagens, então o mesmo exemplo compilado antes e depois de uma
//! mudança mede o mesmo trabalho: o `hash` no fim (todos os bytes enviados) tem de ser igual.
//!
//! Uso (da raiz do repo):
//!   cargo build --release -p goa2-server --example envio
//!   taskset -c 5 target/release/examples/envio [--mesa 1x1|3x3|5x5] [--espectadores N]
//!       [--decisoes N] [--semente N] [--mapa forgotten_island] [--tipo QUICK|LONG]
//!       [--herois A,B,C,...] [--comprimir NIVEL]
//!
//! Sem `--herois` a mesa usa heróis prontos, rodando pela lista a partir da semente.
//!
//! `--comprimir NIVEL` (F9) manda também cada mensagem de cada conexão por um WebSocket de verdade
//! (`socket::Socket` sobre um ralo que só conta bytes), com `permessage-deflate` no nível dado e
//! sem janela entre mensagens, como no servidor; `0` passa pelo mesmo caminho sem comprimir. Mede à
//! parte o tempo e as alocações desse envio por comando (o que o `handle` custa não muda) e os bytes
//! que iriam ao fio. O `hash=` continua sendo o dos bytes de texto, igual com ou sem a opção.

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

/// O alocador padrão com contas: quantas alocações, quantos bytes pedidos e o pico de bytes vivos.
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

/// FNV-1a de 64 bits sobre tudo o que sai: serve de prova de que dois binários mandam os mesmos
/// bytes.
struct Fnv(u64);

impl Fnv {
    fn eat(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u64::from(b)).wrapping_mul(0x100_0000_01b3);
        }
    }
}

/// O fluxo de baixo do WebSocket da régua: não lê nada e só conta o que escreve.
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

/// Um WebSocket por conexão, para `--comprimir`: o `Socket` do servidor sobre o ralo.
struct Sockets {
    runtime: tokio::runtime::Runtime,
    sockets: Vec<Socket<Wire>>,
    wire: Arc<AtomicU64>,
    /// O que o envio custou desde a última leitura (somado entre as conexões).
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
                .expect("WebSocket da régua");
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

    /// Manda `text` pela conexão `index` e soma o custo.
    fn send(&mut self, index: usize, text: &bytes::Bytes) {
        let (a0, b0) = (ALLOCS.load(Relaxed), BYTES.load(Relaxed));
        let start = Instant::now();
        let sent = self
            .runtime
            .block_on(self.sockets[index].send_text(text.clone()));
        assert!(sent, "o ralo nunca falha");
        self.cost.nanos += start.elapsed().as_nanos() as u64;
        self.cost.allocs += ALLOCS.load(Relaxed) - a0;
        self.cost.bytes += BYTES.load(Relaxed) - b0;
    }
}

/// O que as conexões receberam.
struct Seen {
    hash: Fnv,
    messages: u64,
    bytes: u64,
    errors: u64,
}

impl Seen {
    /// Esvazia a fila de cada conexão, contando e juntando os bytes ao hash (e, com `--comprimir`,
    /// mandando cada mensagem pelo WebSocket da conexão).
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
                            eprintln!("primeiro erro: {}", String::from_utf8_lossy(&t));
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

/// O que um comando custou.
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

    let all = heroes().expect("dados embutidos");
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
    let board = Board::builtin(map).expect("mapa embutido");
    let (game, mut st) = create_game(board, &all, red, blue, kind, u128::from(seed))
        .unwrap_or_else(|e| panic!("criação: {e}"));
    st.events = Events::on();
    let mut live = Live::new(
        "envio".into(),
        game,
        st,
        Map::new(),
        None,
        GameOptions { undo: true },
    );

    // Uma conexão por herói e as da arquibancada. A fila é grande: o laço esvazia depois de cada
    // comando.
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
            eprintln!("ninguém tem o que fazer na decisão {}", costs.len());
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
            eprintln!("erros demais, parando na decisão {}", costs.len());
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
        "envio mesa={table} conexoes={} espectadores={spectators} semente={seed} comandos={} \
         mensagens={} bytes_por_mensagem={} erros={}",
        conns.len(),
        costs.len(),
        seen.messages,
        seen.bytes / seen.messages.max(1),
        seen.errors,
    );
    println!(
        "comando_us media={:.1} mediana={:.1} | aloc media={} mediana={} | bytes_aloc media={} mediana={}",
        sum(|c| c.nanos) as f64 / 1000.0,
        median(&mut nanos) as f64 / 1000.0,
        sum(|c| c.allocs),
        median(&mut allocs),
        sum(|c| c.bytes),
        median(&mut bytes),
    );
    println!(
        "entrada_us primeira={:.1} aloc={} | pico_vivo_bytes={} vivo_no_fim={}",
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
            "comprimir nivel={level} fio_por_mensagem={} ({:.1}% do texto) | envio_us media={:.1} mediana={:.1} | aloc media={} mediana={}",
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
