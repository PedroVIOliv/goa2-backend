//! A régua do gerador (B10): para onde vai o tempo de uma partida de geração, num núcleo.
//!
//! Joga as partidas do plano (as mesmas sementes, o mesmo agente e a mesma gravação do `gerar`) com
//! relógios nas junções que o código deixa ver, e imprime a divisão:
//!
//! - **rede**: a conta da cabeça de valor (`Net::value`);
//! - **tradução para a rede**: `Translator::value` (o grafo da posição da folha);
//! - **regra de bolso da folha**: a folha hybrid menos a rede e a tradução (a regra de bolso joga
//!   até a fronteira estável);
//! - **upgrade**: as respostas do `UPGRADE_PHASE` (a regra de bolso ensaia o upgrade jogando a
//!   rodada seguinte numa cópia);
//! - **busca e continuação**: o resto das decisões (sorteio do oculto, árvore, a continuação de 2
//!   rodadas, que é regra de bolso e motor juntos);
//! - **gravação**: o que o observador faz (as linhas de jogada e de valor e o `.npz`);
//! - **motor e condutor**: o resto da partida.
//!
//! Receita (da raiz do repositório; num núcleo livre):
//!
//! ```text
//! taskset -c 5 nice -n 19 cargo run --release -p goa2-bot --example regua_geracao -- \
//!     --model tests/fixtures/rede/h3-b.goa2net --first-seed 400000 --games 12 --formats 3v3,3v3,2v2
//! ```

use goa2::domain::state::{Game, GameType, State};
use goa2_bot::agent::{Agent, Answer, Ask, Move, Plan};
use goa2_bot::driver::{Limits, Observer, play};
use goa2_bot::generate::agent::{Notes, Production};
use goa2_bot::generate::plan::{
    PRODUCTION_POOL, PlanOptions, parse_formats, parse_pool, plan_games,
};
use goa2_bot::generate::seed::Identity;
use goa2_bot::generate::writer::Writer;
use goa2_bot::net::{Net, Scratch};
use goa2_bot::search::{HybridLeaf, Leaf, LeafAt, SearchError, StableValue};
use goa2_bot::tensor::boundary::Boundary;
use goa2_bot::tensor::decision::{Head, Translator};
use goa2_bot::tensor::schema::Schemas;
use goa2_bot::tensor::translate::Translated;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

/// Os relógios, em nanossegundos acumulados.
#[derive(Default)]
struct Clocks {
    forward: AtomicU64,
    translate: AtomicU64,
    leaf: AtomicU64,
    leaf_calls: AtomicU64,
    decisions: AtomicU64,
    decision_calls: AtomicU64,
    upgrade: AtomicU64,
    observer: AtomicU64,
    policy_rows: AtomicU64,
    deflate: AtomicU64,
}

fn add(cell: &AtomicU64, since: Instant) {
    cell.fetch_add(since.elapsed().as_nanos() as u64, Relaxed);
}

struct TimedValue {
    net: Arc<Net>,
    translator: Translator,
    out: Translated,
    scratch: Scratch,
    clocks: Arc<Clocks>,
}

impl StableValue for TimedValue {
    fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
    ) -> Result<f64, SearchError> {
        let t = Instant::now();
        self.translator
            .value(game, st, boundary, viewer, &mut self.out)
            .map_err(|e| SearchError::Value(e.to_string()))?;
        add(&self.clocks.translate, t);
        let t = Instant::now();
        let v = self
            .net
            .value(&self.out.position, &mut self.scratch)
            .map_err(|e| SearchError::Value(e.to_string()))?;
        add(&self.clocks.forward, t);
        Ok(f64::from(v))
    }
}

struct TimedLeaf {
    inner: HybridLeaf<TimedValue>,
    clocks: Arc<Clocks>,
}

impl Leaf for TimedLeaf {
    fn value(&mut self, at: &LeafAt<'_>) -> Result<f64, SearchError> {
        let t = Instant::now();
        let v = self.inner.value(at);
        add(&self.clocks.leaf, t);
        self.clocks.leaf_calls.fetch_add(1, Relaxed);
        v
    }
}

struct TimedAgent<A: Agent> {
    inner: A,
    clocks: Arc<Clocks>,
}

impl<A: Agent> Agent for TimedAgent<A> {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        let t = Instant::now();
        let plan = self.inner.plan(game, st, hero);
        add(&self.clocks.decisions, t);
        self.clocks.decision_calls.fetch_add(1, Relaxed);
        plan
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let t = Instant::now();
        let answer = self.inner.answer(game, st, ask);
        let clock = if matches!(answer, Some(Answer::Upgrade { .. })) {
            &self.clocks.upgrade
        } else {
            self.clocks.decision_calls.fetch_add(1, Relaxed);
            &self.clocks.decisions
        };
        add(clock, t);
        answer
    }

    fn wants_numbers(&self) -> bool {
        self.inner.wants_numbers()
    }
}

struct TimedObserver {
    inner: Writer,
    clocks: Arc<Clocks>,
}

impl Observer for TimedObserver {
    const WATCH: bool = true;

    fn decision(&mut self, game: &Game, st: &State, mv: &Move) {
        let t = Instant::now();
        self.inner.decision(game, st, mv);
        add(&self.clocks.observer, t);
        add(&self.clocks.policy_rows, t);
    }

    fn step(&mut self, game: &Game, st: &State) {
        let t = Instant::now();
        self.inner.step(game, st);
        add(&self.clocks.observer, t);
    }

    fn settled(&mut self, game: &Game, st: &State) {
        let t = Instant::now();
        self.inner.settled(game, st);
        add(&self.clocks.observer, t);
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut model, mut first, mut games, mut formats) = (
        PathBuf::from("tests/fixtures/rede/h3-b.goa2net"),
        400_000u64,
        12u64,
        "3v3,3v3,2v2".to_string(),
    );
    let mut iterations = 9u32;
    while let Some(flag) = args.next() {
        let value = args.next().expect("cada opção pede um valor");
        match flag.as_str() {
            "--model" => model = value.into(),
            "--first-seed" => first = value.parse().expect("número"),
            "--games" => games = value.parse().expect("número"),
            "--formats" => formats = value,
            "--iterations" => iterations = value.parse().expect("número"),
            other => panic!("opção desconhecida: {other}"),
        }
    }
    let net = Arc::new(Net::load(&model).expect("rede"));
    let schemas =
        Schemas::load(model.parent().unwrap_or_else(|| Path::new("."))).expect("esquemas");
    let heroes = goa2::data::heroes().expect("heróis");
    let scratch = std::env::temp_dir().join(format!("goa2-regua-geracao-{}", std::process::id()));
    let specs = plan_games(&PlanOptions {
        out: scratch.clone(),
        games,
        validation_games: 0,
        first_seed: first,
        formats: parse_formats(&formats).expect("formatos"),
        pool: parse_pool(PRODUCTION_POOL),
        namespace: "gen1-npz-v1".into(),
    })
    .expect("plano");

    println!(
        "partidas  formato   rodadas  linhas(j/v)   total s   rede  trad.  folha  upgr.  busca  grav.  motor"
    );
    let mut grand = [0.0f64; 10];
    let mut by_format: std::collections::BTreeMap<usize, (u32, f64)> = Default::default();
    for spec in &specs {
        let clocks = Arc::new(Clocks::default());
        let (game, mut st) = goa2_bot::create(
            &heroes,
            "forgotten_island",
            &spec.red.iter().map(String::as_str).collect::<Vec<_>>(),
            &spec.blue.iter().map(String::as_str).collect::<Vec<_>>(),
            GameType::Long,
            spec.seed,
        )
        .expect("partida");
        let notes: Notes = Rc::new(RefCell::new(None));
        let inner = Production::new(
            &game,
            "gen1-npz-v1",
            spec.seed,
            iterations,
            Rc::clone(&notes),
            |thumb| {
                Ok(TimedLeaf {
                    inner: HybridLeaf::new(
                        thumb,
                        TimedValue {
                            net: Arc::clone(&net),
                            translator: Translator::new(&schemas).expect("tradutor"),
                            out: Translator::new(&schemas)
                                .expect("tradutor")
                                .blank(Head::Value),
                            scratch: Scratch::new(),
                            clocks: Arc::clone(&clocks),
                        },
                    ),
                    clocks: Arc::clone(&clocks),
                })
            },
        )
        .expect("agente");
        let mut agent = TimedAgent {
            inner,
            clocks: Arc::clone(&clocks),
        };
        let writer = Writer::new(&st, &schemas, &spec.dir, Vec::new(), notes).expect("gravador");
        let mut observer = TimedObserver {
            inner: writer,
            clocks: Arc::clone(&clocks),
        };
        let started = Instant::now();
        let outcome = play(&game, &mut st, &mut agent, Limits::default(), &mut observer)
            .expect("a partida joga");
        let total = started.elapsed();
        let identity = Identity {
            world_seed: spec.seed,
            map_id: "forgotten_island".into(),
            game_type: "LONG".into(),
            red: spec.red.clone(),
            blue: spec.blue.clone(),
            generation_id: "regua".into(),
            source_revision: "regua".into(),
            dirty_tree_hash: "regua".into(),
            source_model_digest: net.source().model_digest.clone(),
            search_config_id: String::new(),
            generator_config_id: String::new(),
        };
        // A gravação final (o `finish` comprime o último pedaço e escreve o `meta.json`) conta
        // como gravação.
        let t = Instant::now();
        let published = observer
            .inner
            .finish(&game, &st, &outcome, &identity)
            .expect("fecha")
            .map_or((0, 0), |p| (p.policy_rows, p.value_rows));
        let total = total + t.elapsed();
        add(&clocks.observer, t);
        // O custo do deflate (nível 6), medido à parte: relê os pedaços gravados e comprime de novo.
        if let Ok(files) = std::fs::read_dir(&spec.dir) {
            for file in files.flatten() {
                let Ok(bytes) = std::fs::read(file.path()) else {
                    continue;
                };
                let Ok(arrays) = goa2_bot::npz::read_npz(&bytes) else {
                    continue;
                };
                let t = Instant::now();
                let mut zip = goa2_bot::npz::ZipWriter::new(Vec::new());
                for (key, array) in &arrays {
                    zip.add(&format!("{key}.npy"), &array.to_npy())
                        .expect("comprime");
                }
                let _ = zip.finish().expect("fecha");
                add(&clocks.deflate, t);
            }
        }
        let _ = std::fs::remove_dir_all(&spec.dir);
        let s = |c: &AtomicU64| c.load(Relaxed) as f64 / 1e9;
        let (forward, translate) = (s(&clocks.forward), s(&clocks.translate));
        let leaf = s(&clocks.leaf) - forward - translate;
        let upgrade = s(&clocks.upgrade);
        let search = s(&clocks.decisions) - s(&clocks.leaf) - 0.0;
        let record = s(&clocks.observer);
        let engine = total.as_secs_f64() - s(&clocks.decisions) - upgrade - record;
        let row = [
            total.as_secs_f64(),
            forward,
            translate,
            leaf,
            upgrade,
            search,
            record,
            engine,
        ];
        let row = [
            row[0],
            row[1],
            row[2],
            row[3],
            row[4],
            row[5],
            row[6],
            row[7],
            s(&clocks.policy_rows),
            s(&clocks.deflate),
        ];
        for (g, v) in grand.iter_mut().zip(row) {
            *g += v;
        }
        let entry = by_format.entry(spec.size).or_default();
        entry.0 += 1;
        entry.1 += total.as_secs_f64();
        println!(
            "{:>8}  {}v{}  {:>9}  {:>5}/{:<5}  {:>8.2}  {:>5.2}  {:>5.2}  {:>5.2}  {:>5.2}  {:>5.2}  {:>5.2}  {:>5.2}",
            spec.seed,
            spec.size,
            spec.size,
            outcome.rounds,
            published.0,
            published.1,
            row[0],
            row[1],
            row[2],
            row[3],
            row[4],
            row[5],
            row[6],
            row[7],
        );
    }
    let total = grand[0];
    println!("\nsoma de {} partidas: {total:.1} s", specs.len());
    for (name, v) in [
        ("rede (Net::value)", grand[1]),
        ("tradução para a rede (Translator::value)", grand[2]),
        ("regra de bolso da folha (até a fronteira)", grand[3]),
        ("upgrade (ensaio da regra de bolso)", grand[4]),
        ("busca e continuação (sorteio, árvore, 2 rodadas)", grand[5]),
        ("gravação (linhas e .npz)", grand[6]),
        ("  dela, linhas de jogada (traduz + monta)", grand[8]),
        ("  dela, deflate nível 6 (medido à parte)", grand[9]),
        ("motor e condutor", grand[7]),
    ] {
        println!("  {name:<52} {v:>8.1} s  {:>5.1}%", 100.0 * v / total);
    }
    for (size, (n, secs)) in by_format {
        println!(
            "{size}v{size}: {n} partidas, {:.2} s por partida, {:.0} partidas por hora num núcleo",
            secs / f64::from(n),
            3600.0 * f64::from(n) / secs
        );
    }
    let _ = std::fs::remove_dir_all(&scratch);
}
