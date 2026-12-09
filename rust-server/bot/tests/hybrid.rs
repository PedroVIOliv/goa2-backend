//! A folha hybrid em produção (B9): a memória medida de verdade e a régua.
//!
//! **Memória** (`the_hybrid_leaf_memory_is_capped_and_does_not_grow`): um alocador que conta os
//! bytes vivos, o pico e as alocações mede a busca de produção (9 simulações, a folha hybrid com a
//! rede do Rust) nas mesas 1x1, 2x2, 3x3 (as posições das partidas gravadas) e 5x5 (uma partida
//! jogada pela regra de bolso, que nenhuma gravação cobre). A segunda passada pelas mesmas posições
//! não pode segurar nem um byte a mais que a primeira. O teste fica sozinho neste arquivo: o
//! contador é do processo.
//!
//! **Régua** (`hybrid_ruler`, `--ignored`): decisões por segundo da busca de produção com a rede e
//! o tempo de cada folha repartido em regra de bolso, tradução e rede (seção 3.7 do desenho).
//! O Python mede as mesmas posições em `tools/conferencia/bot/regua_hibrida.py`.

mod support;

use goa2::domain::state::{Game, GameType, State};
use goa2_bot::agent::Move;
use goa2_bot::net::{MAX_EDGES, MAX_RECORDS, Net, Position, Scratch, Table as NetTable};
use goa2_bot::search::{
    HybridLeaf, Leaf, NetValue, Query, Root, RootKind, Search, SearchConfig, SearchError,
    StableValue, hand_keys,
};
use goa2_bot::tape::Tape;
use goa2_bot::tensor::boundary::Boundary;
use goa2_bot::tensor::decision::{Head, Translator};
use goa2_bot::tensor::schema::Schemas;
use goa2_bot::tensor::translate::Translated;
use goa2_bot::{Agent, Answer, Ask, Config, Limits, Observer, Plan, Thumb, play};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;
use support::{fixtures, heroes, lines, recorded, start};

/// Conta os bytes vivos, o pico desde a última leitura e quantas alocações já houve.
struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static CALLS: AtomicUsize = AtomicUsize::new(0);
/// O contador de alocação é do processo inteiro: um teste que aloca enquanto outro mede
/// estraga a medida. Os testes deste arquivo rodam um por vez.
static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn grew(by: usize) {
    let now = LIVE.fetch_add(by, Relaxed) + by;
    PEAK.fetch_max(now, Relaxed);
}

// SAFETY: só repassa ao alocador do sistema e conta.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        grew(layout.size());
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        CALLS.fetch_add(1, Relaxed);
        if new_size >= layout.size() {
            grew(new_size - layout.size());
        } else {
            LIVE.fetch_sub(layout.size() - new_size, Relaxed);
        }
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

/// O `Tape` que liga os números do pedido (a regra de bolso do time os lê nas posições guardadas).
struct Numbered(Tape);

impl Agent for Numbered {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        self.0.plan(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        self.0.answer(game, st, ask)
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// Guarda o estado de cada decisão de planejamento, com o herói que decide.
struct Positions(Vec<(State, u8)>);

impl Observer for Positions {
    fn decision(&mut self, _game: &Game, st: &State, mv: &Move) {
        if let Move::Plan { hero, .. } = mv {
            self.0.push((st.clone(), *hero));
        }
    }
}

/// Uma mesa: a partida e as posições de planejamento amostradas dela.
struct Table {
    name: String,
    game: Game,
    positions: Vec<(State, u8)>,
}

/// As posições de uma partida gravada pelo Python, a cada `step`, no máximo `cap`.
fn recorded_table(name: &str, step: usize, cap: usize) -> Table {
    let heroes = heroes();
    let source = lines("regra-de-bolso.jsonl.gz");
    let rec = source[1..]
        .iter()
        .find(|g| g["name"] == name)
        .unwrap_or_else(|| panic!("a partida {name}"));
    let (game, mut st, _) = start(&heroes, rec);
    let mut tape = Numbered(Tape::new(
        rec["decisions"]
            .as_array()
            .expect("decisões")
            .iter()
            .map(recorded)
            .collect(),
    ));
    let mut all = Positions(Vec::new());
    let limits = Limits {
        max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
        ..Limits::default()
    };
    play(&game, &mut st, &mut tape, limits, &mut all).expect("joga");
    let size = rec["red"].as_array().expect("time").len();
    Table {
        name: format!("{size}x{size}"),
        game,
        positions: all.0.into_iter().step_by(step).take(cap).collect(),
    }
}

/// Uma mesa 5x5 jogada pela regra de bolso de produção em `rounds` rodadas (as gravações só vão
/// até 3x3).
fn big_table(step: usize, cap: usize, rounds: u16) -> Table {
    let heroes = heroes();
    let red = ["Razzle", "Min", "Gydion", "NebKher", "Tali"];
    let blue = ["Emmitt", "Dodger", "Mortimer", "Arien", "Brogan"];
    let (game, mut st) = goa2_bot::create(
        &heroes,
        "forgotten_island",
        &red,
        &blue,
        GameType::Quick,
        20_260_909,
    )
    .expect("a mesa 5x5");
    let mut thumb = Thumb::new(&game, 20_260_909, Config::production());
    let mut all = Positions(Vec::new());
    let limits = Limits {
        max_rounds: Some(rounds),
        ..Limits::default()
    };
    play(&game, &mut st, &mut thumb, limits, &mut all).expect("joga");
    Table {
        name: "5x5".into(),
        game,
        positions: all.0.into_iter().step_by(step).take(cap).collect(),
    }
}

/// Os pesos de produção da rede (h3-b), carregados uma vez.
fn weights() -> Arc<Net> {
    Arc::new(Net::load(&fixtures().join("../rede/h3-b.goa2net")).expect("rede"))
}

fn translator() -> Translator {
    let schemas = Schemas::load(&fixtures().join("../rede")).expect("esquemas");
    Translator::new(&schemas).expect("tradutor")
}

fn team_thumb(game: &Game) -> Thumb {
    Thumb::for_team(
        game,
        &[9; 32],
        Config {
            try_upgrades: false,
            ..Config::production()
        },
    )
}

/// Busca uma posição de planejamento com a configuração de produção; devolve as simulações feitas.
fn search_position(
    search: &mut Search,
    thumb: &mut Thumb,
    leaf: &mut dyn Leaf,
    table: &Table,
    at: &(State, u8),
    cfg: &SearchConfig,
) -> u32 {
    let (st, hero) = at;
    let mut legal = Vec::new();
    hand_keys(
        &st.heroes[*hero as usize].hand,
        goa2::engine::phases::planning_open_for_second_card(&table.game, st, *hero),
        &mut legal,
    );
    let owned = [*hero];
    let query = Query {
        game: &table.game,
        st,
        root: Root {
            kind: RootKind::Card { hero: *hero },
            owned: &owned,
            owner: *hero,
        },
        legal: &legal,
        cfg,
        seed: &[5; 32],
    };
    search
        .run(&query, thumb, leaf, &mut ())
        .expect("a busca")
        .simulations
}

/// Conta as chamadas da folha, o tempo e as alocações dela.
struct Counted<'a, L: Leaf> {
    inner: &'a mut L,
    calls: u32,
    seconds: f64,
    allocations: usize,
}

impl<'a, L: Leaf> Counted<'a, L> {
    fn new(inner: &'a mut L) -> Self {
        Counted {
            inner,
            calls: 0,
            seconds: 0.0,
            allocations: 0,
        }
    }
}

impl<L: Leaf> Leaf for Counted<'_, L> {
    fn value(&mut self, at: &goa2_bot::search::LeafAt<'_>) -> Result<f64, SearchError> {
        let before = CALLS.load(Relaxed);
        let t0 = Instant::now();
        let out = self.inner.value(at);
        self.seconds += t0.elapsed().as_secs_f64();
        self.allocations += CALLS.load(Relaxed) - before;
        self.calls += 1;
        out
    }
}

/// Conta as chamadas do avaliador de valor (a tradução e a rede) e as alocações delas.
struct Allocs<V> {
    inner: V,
    calls: u32,
    allocations: usize,
}

impl<V: StableValue> StableValue for Allocs<V> {
    fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
    ) -> Result<f64, SearchError> {
        let before = CALLS.load(Relaxed);
        let out = self.inner.value(game, st, boundary, viewer);
        self.allocations += CALLS.load(Relaxed) - before;
        self.calls += 1;
        out
    }
}

/// O mesmo que `NetValue`, mas reparte o tempo em tradução e rede e guarda o tamanho de cada
/// posição (registros e ligações) com o que um rascunho novo precisa para ela.
struct Timed {
    net: Arc<Net>,
    translator: Translator,
    out: Translated,
    scratch: Scratch,
    translation: f64,
    forward: f64,
    calls: u32,
    /// (registros, ligações, bytes do rascunho de uma rede nova nesta posição), de tantas em tantas.
    sizes: Vec<(usize, usize, usize)>,
    every: u32,
    /// A maior posição vista (registros mais ligações), se `keep` está ligado.
    largest: Position,
    keep: bool,
}

impl Timed {
    fn new(net: Arc<Net>, every: u32) -> Timed {
        let translator = translator();
        let out = translator.blank(Head::Value);
        Timed {
            net,
            translator,
            out,
            scratch: Scratch::new(),
            translation: 0.0,
            forward: 0.0,
            calls: 0,
            sizes: Vec::new(),
            every,
            largest: Position::default(),
            keep: false,
        }
    }
}

impl StableValue for Timed {
    fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
    ) -> Result<f64, SearchError> {
        let t0 = Instant::now();
        self.translator
            .value(game, st, boundary, viewer, &mut self.out)
            .map_err(|e| SearchError::Value(e.to_string()))?;
        let t1 = Instant::now();
        let value = self
            .net
            .value(&self.out.position, &mut self.scratch)
            .map_err(|e| SearchError::Value(e.to_string()))?;
        let t2 = Instant::now();
        self.translation += (t1 - t0).as_secs_f64();
        self.forward += (t2 - t1).as_secs_f64();
        if self.every > 0 && self.calls.is_multiple_of(self.every) {
            let mut fresh = Scratch::new();
            self.net
                .value(&self.out.position, &mut fresh)
                .map_err(|e| SearchError::Value(e.to_string()))?;
            let records = self.out.position.tokens.iter().map(|t| t.rows).sum();
            let edges = self.out.position.edges.iter().map(|e| e.table.rows).sum();
            self.sizes.push((records, edges, fresh.bytes()));
        }
        if self.keep {
            let size = |p: &Position| {
                p.tokens.iter().map(|t| t.rows).sum::<usize>()
                    + p.edges.iter().map(|e| e.table.rows).sum::<usize>()
            };
            if size(&self.out.position) > size(&self.largest) {
                self.largest = self.out.position.clone();
            }
        }
        self.calls += 1;
        Ok(f64::from(value))
    }
}

/// O que uma passada pelas posições de uma mesa mediu.
#[derive(Default, Debug, Clone, Copy)]
struct Pass {
    searched: u32,
    leaves: u32,
    /// O maior pico acima do que estava vivo antes da decisão.
    max_peak: usize,
    /// Os bytes vivos no fim da passada, menos os do começo (o que a folha e a busca seguram).
    held: isize,
    /// Alocações da passada inteira (a busca, a regra de bolso e a folha).
    allocations: usize,
    /// Alocações dentro das folhas (a cópia do estado, a regra de bolso da folha e o valor).
    leaf_allocations: usize,
    /// As alocações do valor (a tradução e a rede), dentro das folhas.
    value_allocations: usize,
}

fn pass(
    table: &Table,
    search: &mut Search,
    search_thumb: &mut Thumb,
    leaf: &mut HybridLeaf<Allocs<NetValue>>,
    cfg: &SearchConfig,
) -> Pass {
    let mut out = Pass::default();
    let value_before = leaf.value_source().allocations;
    let before = LIVE.load(Relaxed) as isize;
    let calls = CALLS.load(Relaxed);
    for at in &table.positions {
        let live = LIVE.load(Relaxed);
        PEAK.store(live, Relaxed);
        let mut counted = Counted::new(&mut *leaf);
        if search_position(search, search_thumb, &mut counted, table, at, cfg) > 0 {
            out.searched += 1;
        }
        out.leaves += counted.calls;
        out.leaf_allocations += counted.allocations;
        out.max_peak = out.max_peak.max(PEAK.load(Relaxed).saturating_sub(live));
    }
    out.allocations = CALLS.load(Relaxed) - calls;
    out.value_allocations = leaf.value_source().allocations - value_before;
    out.held = LIVE.load(Relaxed) as isize - before;
    out
}

#[test]
fn the_hybrid_leaf_memory_is_capped_and_does_not_grow() {
    let _serial = serial();
    let net = weights();
    let tables = [
        recorded_table("h-1v1-arien-brogan", 1, 24),
        recorded_table("h-2v2-min-emmitt-dodger-mortimer", 2, 24),
        recorded_table("h-3v3-razzle-min-gydion-nebkher-tali-emmitt", 2, 24),
        big_table(3, 24, 2),
    ];
    let cfg = SearchConfig::production(9);
    assert!(cfg.skip_settled_roots);
    for table in &tables {
        // O que a folha e a busca seguram: tudo o que nasce depois daqui e fica vivo.
        let base = LIVE.load(Relaxed);
        let mut search = Search::new();
        let mut search_thumb = team_thumb(&table.game);
        let value = NetValue::new(Arc::clone(&net), translator()).expect("esquemas");
        let mut leaf = HybridLeaf::new(
            team_thumb(&table.game),
            Allocs {
                inner: value,
                calls: 0,
                allocations: 0,
            },
        );
        let fixed = LIVE.load(Relaxed) - base;
        // As passadas não são iguais (o gerador do time e o da folha seguem de onde pararam), mas
        // nada pode crescer sem teto: o rascunho da rede sobe até a maior posição vista e daí não
        // passa, e o que a busca e a folha seguram é o mesmo.
        let passes: Vec<Pass> = (0..6)
            .map(|_| pass(table, &mut search, &mut search_thumb, &mut leaf, &cfg))
            .collect();
        let (first, last) = (passes[0], passes[5]);
        let total = LIVE.load(Relaxed) - base;
        let net_scratch = leaf.value_source().inner.scratch_bytes();
        eprintln!(
            "{}: {} posições, {} buscadas, {} folhas na 1ª passada; fixo {} KiB (tradutor e folha), \
             vivo depois de 6 passadas {} KiB (rascunho da rede {} KiB, busca {} KiB, folha {} KiB); \
             pico por decisão {} KiB; crescimento por passada {:?} B; na 6ª passada, alocações por \
             folha {:.0} (as da tradução e da rede, {:.2})",
            table.name,
            table.positions.len(),
            first.searched,
            first.leaves,
            fixed / 1024,
            total / 1024,
            net_scratch / 1024,
            search.bytes() / 1024,
            leaf.bytes() / 1024,
            passes.iter().map(|p| p.max_peak).max().unwrap_or(0) / 1024,
            passes.iter().map(|p| p.held).collect::<Vec<_>>(),
            last.leaf_allocations as f64 / f64::from(last.leaves.max(1)),
            last.value_allocations as f64 / f64::from(last.leaves.max(1)),
        );
        assert!(first.leaves > 0, "{}: nenhuma folha pedida", table.name);
        // Nada cresce: a última passada não deixa quase nada vivo a mais.
        assert!(
            last.held.unsigned_abs() < 64 * 1024,
            "{}: {} bytes vivos a mais na última passada",
            table.name,
            last.held
        );
        drop((search, search_thumb, leaf));

        // O tamanho das posições e o que a rede reserva para cada uma (para o teto de entrada).
        let mut timed = HybridLeaf::new(team_thumb(&table.game), Timed::new(Arc::clone(&net), 4));
        let mut search = Search::new();
        let mut search_thumb = team_thumb(&table.game);
        for at in &table.positions {
            search_position(&mut search, &mut search_thumb, &mut timed, table, at, &cfg);
        }
        let sizes = &timed.value_source().sizes;
        let biggest = sizes.iter().copied().max_by_key(|s| s.2).expect("tamanhos");
        eprintln!(
            "{}: {} posições medidas; maior: {} registros e {} ligações pedem {} KiB de rascunho",
            table.name,
            sizes.len(),
            biggest.0,
            biggest.1,
            biggest.2 / 1024
        );
    }
}

/// A posição repetida `k` vezes lado a lado: as peças de cada tipo copiadas `k` vezes e cada ligação
/// com os extremos deslocados para a cópia dela. É uma posição válida `k` vezes maior, e dá o
/// tamanho do rascunho da rede para além do que as partidas gravadas alcançam.
fn tile(p: &Position, k: usize) -> Position {
    let repeat = |t: &NetTable| NetTable {
        rows: t.rows * k,
        numeric: t.numeric.repeat(k),
        valid: t.valid.repeat(k),
        categorical: t.categorical.repeat(k),
    };
    let mut out = p.clone();
    for (o, t) in out.tokens.iter_mut().zip(&p.tokens) {
        *o = repeat(t);
    }
    for (o, e) in out.edges.iter_mut().zip(&p.edges) {
        o.table = repeat(&e.table);
        o.source.clear();
        o.target.clear();
        o.source_kind.clear();
        o.target_kind.clear();
        for copy in 0..k {
            for i in 0..e.source.len() {
                let shift = |kind: u8| (copy * p.tokens[kind as usize].rows) as u32;
                o.source.push(e.source[i] + shift(e.source_kind[i]));
                o.target.push(e.target[i] + shift(e.target_kind[i]));
                o.source_kind.push(e.source_kind[i]);
                o.target_kind.push(e.target_kind[i]);
            }
        }
    }
    out
}

/// O teto de entrada que a folha propõe para o Pi (a seção 4.4 do desenho): 2.048 registros e 12.288
/// ligações, três vezes a maior posição 5x5 vista. O motor da rede aceita até `MAX_RECORDS` e
/// `MAX_EDGES`; este teto é só da folha.
const LEAF_RECORDS: usize = 2048;
const LEAF_EDGES: usize = 12_288;

/// O rascunho da rede cresce com a posição e para no teto de entrada da folha: a maior posição
/// 5x5 repetida 1, 2, 4, 8 vezes e até o teto da própria rede dá o tamanho do rascunho em cada
/// ponto, e a folha com o teto proposto recusa o que passa dele.
#[test]
fn the_net_scratch_follows_the_input_size_and_the_leaf_ceiling_refuses_the_rest() {
    let _serial = serial();
    let net = weights();
    let table = big_table(3, 24, 2);
    let cfg = SearchConfig::production(9);
    let mut search = Search::new();
    let mut search_thumb = team_thumb(&table.game);
    let mut timed = Timed::new(Arc::clone(&net), 0);
    timed.keep = true;
    let mut leaf = HybridLeaf::new(team_thumb(&table.game), timed);
    for at in &table.positions {
        search_position(&mut search, &mut search_thumb, &mut leaf, &table, at, &cfg);
    }
    let largest = leaf.value_source().largest.clone();
    let records: usize = largest.tokens.iter().map(|t| t.rows).sum();
    let edges: usize = largest.edges.iter().map(|e| e.table.rows).sum();
    assert!(records > 0 && edges > 0);
    let max_k = (MAX_RECORDS / records).min(MAX_EDGES / edges);
    let mut at_ceiling = 0;
    for k in [1, 2, 3, 4, 8, max_k] {
        let big = tile(&largest, k);
        let mut scratch = Scratch::new();
        let t0 = Instant::now();
        let value = net.value(&big, &mut scratch).expect("a rede");
        let ms = 1e3 * t0.elapsed().as_secs_f64();
        let (r, e) = (records * k, edges * k);
        eprintln!(
            "{k:>2} x a maior 5x5: {r:>6} registros, {e:>6} ligações: rascunho {:>6} KiB, \
             {ms:.1} ms (nota {value:.3})",
            scratch.bytes() / 1024
        );
        if r <= LEAF_RECORDS && e <= LEAF_EDGES {
            at_ceiling = at_ceiling.max(scratch.bytes());
        }
    }
    // Tudo o que cabe no teto da folha cabe em poucos MiB de rascunho por thread.
    assert!(
        at_ceiling < 8 << 20,
        "{} bytes de rascunho dentro do teto",
        at_ceiling
    );
    assert!(records * 2 < LEAF_RECORDS && edges * 2 < LEAF_EDGES);
}

/// A folha com o teto proposto aceita as posições das mesas e devolve erro, em vez de avaliar, na
/// que passa dele.
#[test]
fn a_position_over_the_leaf_ceiling_is_refused_not_evaluated() {
    let _serial = serial();
    let net = weights();
    let table = big_table(3, 6, 2);
    let value = NetValue::new(Arc::clone(&net), translator())
        .expect("esquemas")
        .with_ceiling(LEAF_RECORDS, LEAF_EDGES);
    let mut leaf = HybridLeaf::new(team_thumb(&table.game), value);
    let cfg = SearchConfig::production(9);
    let mut search = Search::new();
    let mut search_thumb = team_thumb(&table.game);
    for at in &table.positions {
        search_position(&mut search, &mut search_thumb, &mut leaf, &table, at, &cfg);
    }
    // O teto de 1 registro recusa tudo: a primeira folha volta com erro.
    let value = NetValue::new(net, translator())
        .expect("esquemas")
        .with_ceiling(1, 1);
    let mut leaf = HybridLeaf::new(team_thumb(&table.game), value);
    let (mut refused, mut simulated) = (0, 0);
    for (st, hero) in &table.positions {
        let mut legal = Vec::new();
        hand_keys(
            &st.heroes[*hero as usize].hand,
            goa2::engine::phases::planning_open_for_second_card(&table.game, st, *hero),
            &mut legal,
        );
        let owned = [*hero];
        let query = Query {
            game: &table.game,
            st,
            root: Root {
                kind: RootKind::Card { hero: *hero },
                owned: &owned,
                owner: *hero,
            },
            legal: &legal,
            cfg: &cfg,
            seed: &[5; 32],
        };
        match Search::new().run(&query, &mut team_thumb(&table.game), &mut leaf, &mut ()) {
            Ok(out) => simulated += usize::from(out.simulations > 0),
            Err(SearchError::Value(m)) if m.contains("over the leaf ceiling") => refused += 1,
            Err(e) => panic!("{e:?}"),
        }
    }
    // As decisões que a produção simula pedem a folha, e a folha recusa todas.
    assert!(refused > 0, "nenhuma folha foi recusada");
    assert_eq!(simulated, 0);
}

/// A régua: decisões por segundo da busca de produção com a rede (9 simulações, `skip_settled_roots`)
/// nas mesmas posições do Python (`tools/conferencia/bot/regua_hibrida.py`: as mesmas três partidas,
/// uma posição de planejamento em duas, no máximo 12 por partida) e o tempo de cada folha repartido.
/// Rode num núcleo só:
/// `taskset -c 5 nice -n 19 cargo test --release -p goa2-bot --test hybrid hybrid_ruler -- --ignored --nocapture`.
#[test]
#[ignore = "régua: mede, não confere"]
fn hybrid_ruler() {
    const PASSES: usize = 5;
    let net = weights();
    let tables = [
        recorded_table("h-1v1-arien-brogan", 2, 12),
        recorded_table("h-2v2-min-emmitt-dodger-mortimer", 2, 12),
        recorded_table("h-3v3-razzle-min-gydion-nebkher-tali-emmitt", 2, 12),
    ];
    let cfg = SearchConfig::production(9);
    for table in &tables {
        // (segundos, simulações, buscadas, folhas, segundos nas folhas, tradução, rede)
        let mut runs: Vec<(f64, u32, u32, u32, f64, f64, f64)> = Vec::new();
        // Uma busca, uma regra de bolso e uma folha por mesa, como num processo que joga a mesa
        // inteira: a primeira passada aquece os caches e os rascunhos e não conta.
        let mut search = Search::new();
        let mut search_thumb = team_thumb(&table.game);
        let mut leaf = HybridLeaf::new(team_thumb(&table.game), Timed::new(Arc::clone(&net), 0));
        for round in 0..=PASSES {
            let (translation0, forward0) = {
                let v = leaf.value_source();
                (v.translation, v.forward)
            };
            let (mut secs, mut sims, mut searched, mut leaves, mut leaf_secs) =
                (0.0, 0u32, 0u32, 0u32, 0.0);
            for at in &table.positions {
                let mut counted = Counted::new(&mut leaf);
                let t0 = Instant::now();
                let n = search_position(
                    &mut search,
                    &mut search_thumb,
                    &mut counted,
                    table,
                    at,
                    &cfg,
                );
                secs += t0.elapsed().as_secs_f64();
                leaves += counted.calls;
                leaf_secs += counted.seconds;
                if n > 0 {
                    sims += n;
                    searched += 1;
                }
            }
            let value = leaf.value_source();
            if round > 0 {
                runs.push((
                    secs,
                    sims,
                    searched,
                    leaves,
                    leaf_secs,
                    value.translation - translation0,
                    value.forward - forward0,
                ));
            }
        }
        runs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (secs, sims, searched, leaves, leaf_secs, translation, forward) = runs[0];
        let positions = table.positions.len() as f64;
        let thumb_secs = leaf_secs - translation - forward;
        let per_leaf = |s: f64| 1e6 * s / f64::from(leaves.max(1));
        eprintln!(
            "{}: {} posições, {searched} buscadas, {sims} simulações, {leaves} folhas; melhor \
             passada {secs:.3} s ({:.1} decisões/s, {:.2} ms por decisão, {:.1} simulações/s), \
             mediana {:.3} s",
            table.name,
            table.positions.len(),
            positions / secs,
            1e3 * secs / positions,
            f64::from(sims) / secs,
            runs[runs.len() / 2].0,
        );
        eprintln!(
            "  folhas: {:.1}% do tempo; por folha {:.0} us: regra de bolso e cópia {:.0} us, \
             tradução {:.0} us, rede {:.0} us; o resto da busca {:.0} us por folha",
            100.0 * leaf_secs / secs,
            per_leaf(leaf_secs),
            per_leaf(thumb_secs),
            per_leaf(translation),
            per_leaf(forward),
            per_leaf(secs - leaf_secs),
        );
    }
}
