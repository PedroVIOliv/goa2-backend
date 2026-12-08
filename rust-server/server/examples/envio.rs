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
//!       [--herois A,B,C,...]
//!
//! Sem `--herois` a mesa usa heróis prontos, rodando pela lista a partir da semente.

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, Phase, create_game};
use goa2::domain::wire::Events;
use goa2::engine::phases::planning_open_for_second_card;
use goa2::engine::session::GameOptions;
use goa2_server::live::{Cmd, Live, Out, Seat};
use serde_json::{Map, Value, json};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicU64, AtomicUsize};
use std::time::Instant;
use tokio::sync::mpsc;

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

/// xorshift64*.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
}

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

/// O que as conexões receberam.
struct Seen {
    hash: Fnv,
    messages: u64,
    bytes: u64,
    errors: u64,
}

impl Seen {
    /// Esvazia a fila de cada conexão, contando e juntando os bytes ao hash.
    fn drain(&mut self, conns: &mut [Seatless]) {
        for c in conns {
            while let Ok(out) = c.rx.try_recv() {
                if let Out::Text(t) = out {
                    self.messages += 1;
                    self.bytes += t.len() as u64;
                    if t.starts_with(r#"{"type":"ERROR""#) {
                        self.errors += 1;
                        if self.errors == 1 {
                            eprintln!("primeiro erro: {t}");
                        }
                    }
                    self.hash.eat(&c.conn.to_le_bytes());
                    self.hash.eat(t.as_bytes());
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

/// Uma opção sorteada do pedido, como `tools/servidor/jogar_ate_o_fim.py`.
fn pick(req: &Value, hero_id: &str, rng: &mut Rng) -> Option<Value> {
    let one = |v: &Value, rng: &mut Rng| -> Option<Value> {
        let a = v.as_array()?;
        (!a.is_empty()).then(|| a[rng.below(a.len())].clone())
    };
    Some(match req["type"].as_str()? {
        "SELECT_UNIT" | "SELECT_UNIT_OR_TOKEN" | "SELECT_NUMBER" | "SELECT_CARD" | "SELECT_HEX" => {
            one(&req["valid_options"], rng)?
        }
        "CHOOSE_ACTION" | "SELECT_OPTION" | "SELECT_CARD_OR_PASS" => {
            one(&req["options"], rng)?["id"].clone()
        }
        "CONFIRM_PASSIVE" => one(&req["options"], rng)?,
        "CHOOSE_ACTOR" => one(&req["player_ids"], rng)?,
        "CHOOSE_RESPAWN" => one(
            if req["options"].is_array() {
                &req["options"]
            } else {
                &req["valid_hexes"]
            },
            rng,
        )?,
        "CHOOSE_RESPAWN_HEX" => one(&req["valid_hexes"], rng)?,
        "UPGRADE_PHASE" => json!({
            "hero_id": hero_id,
            "card_id": one(&req["players"][hero_id]["options"], rng)?["pair"][0].clone(),
        }),
        _ => return None,
    })
}

/// Quem joga agora e a mensagem: `(índice do herói, texto)`. `None` se ninguém tem o que fazer.
fn next_move(live: &Live, rng: &mut Rng) -> Option<(u8, String)> {
    let (game, st) = (&live.game, &live.st);
    if st.phase == Phase::Planning {
        let hero = (0..st.heroes.len() as u8).find(|h| {
            !st.pending_inputs.iter().any(|(p, _)| p == h)
                || planning_open_for_second_card(game, st, *h)
        })?;
        let hand = &st.heroes[hero as usize].hand;
        let second = st.pending_inputs.iter().any(|(p, _)| *p == hero);
        let msg = if second && rng.below(3) == 0 {
            json!({"type": "FINISH_PLANNING"})
        } else if hand.is_empty() {
            json!({"type": "PASS_TURN"})
        } else {
            let card = &game.cards[hand[rng.below(hand.len())] as usize].id;
            json!({"type": "COMMIT_CARD", "card_id": card})
        };
        return Some((hero, msg.to_string()));
    }
    let req = live.session.input_request(game, st)?;
    let player = req["player_id"].as_str()?;
    let hero_of = |id: &str| game.heroes.iter().position(|g| g.id == id).map(|h| h as u8);
    let hero = match player {
        // O empate de iniciativa: responde um dos heróis empatados.
        _ if req["type"] == "CHOOSE_ACTOR" => {
            let ids = req["player_ids"].as_array()?;
            hero_of(ids.get(rng.below(ids.len()))?.as_str()?)?
        }
        "simultaneous" => {
            let pending = req["players"].as_object()?;
            pending.keys().find_map(|id| hero_of(id))?
        }
        team if team.starts_with("team:") => game
            .heroes
            .iter()
            .position(|g| g.team.name() == &team[5..])
            .map(|h| h as u8)?,
        id => hero_of(id)?,
    };
    let selection = pick(&req, &game.heroes[hero as usize].id, rng)?;
    Some((
        hero,
        json!({
            "type": "SUBMIT_INPUT",
            "request_id": req["request_id"],
            "selection": selection,
        })
        .to_string(),
    ))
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
    seen.drain(&mut conns);

    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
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
        seen.drain(&mut conns);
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
    println!("hash={:016x}", seen.hash.0);
}
