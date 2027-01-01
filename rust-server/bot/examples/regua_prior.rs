//! What `net_prior` costs per decision (`gerar --net-prior`, `league`'s `:prior=W`): plays the plan's games
//! with the production agent and no recording, with a clock around the agent's decisions and another around
//! the leaf's `policy` (the network's policy head over the root's moves, once per search root), and prints
//! the time of each per decision.
//!
//! The games with the option on are not the games with it off (the moves differ), so the comparison is per
//! decision, not per game. Run it with `--prior 0` for the base and with `--prior 0.5` for the option.
//!
//! ```text
//! taskset -c 5 nice -n 19 cargo run --release -p goa2-bot --example regua_prior -- \
//!     --model tests/fixtures/rede/h3-b.goa2net --first-seed 2000 --games 6 --prior 0.5
//! ```

use goa2::domain::state::{Game, GameType, State};
use goa2_bot::agent::{Agent, Answer, Ask, Plan};
use goa2_bot::driver::{Limits, play};
use goa2_bot::generate::agent::{Notes, Production, Variety, check_net_prior};
use goa2_bot::generate::plan::{
    PRODUCTION_POOL, PlanOptions, parse_formats, parse_pool, plan_games,
};
use goa2_bot::net::Net;
use goa2_bot::search::{HybridLeaf, Key, Leaf, LeafAt, NetValue, Root, SearchError};
use goa2_bot::tensor::decision::Translator;
use goa2_bot::tensor::schema::Schemas;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

/// The clocks of a game, in accumulated nanoseconds (the leaf has to be `Send`).
#[derive(Default)]
struct Clocks {
    policy: AtomicU64,
    policy_calls: AtomicU64,
    decisions: AtomicU64,
    decision_calls: AtomicU64,
}

fn add(cell: &AtomicU64, calls: &AtomicU64, since: Instant) {
    cell.fetch_add(since.elapsed().as_nanos() as u64, Relaxed);
    calls.fetch_add(1, Relaxed);
}

struct TimedLeaf {
    inner: HybridLeaf<NetValue>,
    clocks: Arc<Clocks>,
}

impl Leaf for TimedLeaf {
    fn value(&mut self, at: &LeafAt<'_>) -> Result<f64, SearchError> {
        self.inner.value(at)
    }

    fn restart(&mut self) {
        self.inner.restart();
    }

    fn policy(
        &mut self,
        game: &Game,
        st: &State,
        root: Root<'_>,
        legal: &[Key],
        out: &mut Vec<f64>,
    ) -> Result<bool, SearchError> {
        let t = Instant::now();
        let result = self.inner.policy(game, st, root, legal, out);
        add(&self.clocks.policy, &self.clocks.policy_calls, t);
        result
    }
}

struct TimedAgent<A: Agent> {
    inner: A,
    clocks: Arc<Clocks>,
}

impl<A: Agent> TimedAgent<A> {
    fn tick(&self, since: Instant) {
        add(&self.clocks.decisions, &self.clocks.decision_calls, since);
    }
}

impl<A: Agent> Agent for TimedAgent<A> {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        let t = Instant::now();
        let plan = self.inner.plan(game, st, hero);
        self.tick(t);
        plan
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let t = Instant::now();
        let answer = self.inner.answer(game, st, ask);
        self.tick(t);
        answer
    }

    fn wants_numbers(&self) -> bool {
        self.inner.wants_numbers()
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut model, mut first, mut games, mut formats) = (
        PathBuf::from("tests/fixtures/rede/h3-b.goa2net"),
        2_000u64,
        6u64,
        "3v3,3v3,2v2".to_string(),
    );
    let (mut iterations, mut prior) = (9u32, 0.0f64);
    while let Some(flag) = args.next() {
        let value = args.next().expect("each option takes a value");
        match flag.as_str() {
            "--model" => model = value.into(),
            "--first-seed" => first = value.parse().expect("number"),
            "--games" => games = value.parse().expect("number"),
            "--formats" => formats = value,
            "--iterations" => iterations = value.parse().expect("number"),
            "--prior" => prior = value.parse().expect("number"),
            other => panic!("unknown option: {other}"),
        }
    }
    let variety = Variety {
        net_prior: (prior > 0.0).then(|| check_net_prior(prior).expect("a weight in (0, 1]")),
        ..Variety::default()
    };
    let net = Arc::new(Net::load(&model).expect("network"));
    let schemas = Schemas::load(model.parent().unwrap_or_else(|| Path::new("."))).expect("schemas");
    let heroes = goa2::data::heroes().expect("heroes");
    let specs = plan_games(&PlanOptions {
        out: std::env::temp_dir().join("goa2-regua-prior-unused"),
        games,
        validation_games: 0,
        first_seed: first,
        formats: parse_formats(&formats).expect("formats"),
        pool: parse_pool(PRODUCTION_POOL),
        namespace: "gen1-npz-v1".into(),
    })
    .expect("plan");

    let (mut cpu, mut decisions, mut decision_time) = (Duration::ZERO, 0u64, Duration::ZERO);
    let (mut policy_calls, mut policy_time) = (0u64, Duration::ZERO);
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
        .expect("game");
        let notes: Notes = Rc::new(RefCell::new(None));
        let inner = Production::varied(
            &game,
            "gen1-npz-v1",
            spec.seed,
            iterations,
            &variety,
            notes,
            |thumb| {
                let value = NetValue::new(Arc::clone(&net), Translator::new(&schemas)?)?;
                Ok(TimedLeaf {
                    inner: HybridLeaf::new(thumb, value),
                    clocks: Arc::clone(&clocks),
                })
            },
        )
        .expect("agent");
        let mut agent = TimedAgent {
            inner,
            clocks: Arc::clone(&clocks),
        };
        let limits = Limits {
            max_rounds: Some(40),
            ..Limits::default()
        };
        let started = Instant::now();
        play(&game, &mut st, &mut agent, limits, &mut ()).expect("the game plays");
        cpu += started.elapsed();
        decisions += clocks.decision_calls.load(Relaxed);
        decision_time += Duration::from_nanos(clocks.decisions.load(Relaxed));
        policy_calls += clocks.policy_calls.load(Relaxed);
        policy_time += Duration::from_nanos(clocks.policy.load(Relaxed));
    }
    let per = |t: Duration, n: u64| t.as_secs_f64() * 1e6 / n.max(1) as f64;
    println!(
        "prior {prior}: {} games, {:.2} s, {decisions} decisions asked of the agent ({:.1} us each, search or not)",
        specs.len(),
        cpu.as_secs_f64(),
        per(decision_time, decisions)
    );
    println!(
        "policy head: {policy_calls} calls ({:.1}% of the decisions), {:.1} us each, {:.2}% of the agent's time",
        100.0 * policy_calls as f64 / decisions.max(1) as f64,
        per(policy_time, policy_calls),
        100.0 * policy_time.as_secs_f64() / decision_time.as_secs_f64().max(1e-9)
    );
}
