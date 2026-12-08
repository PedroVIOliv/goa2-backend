//! Estabilidade: partidas aleatórias até o fim, sem pânico.
//!
//! Não confere regra (isso é das partidas gravadas, `tests/trace.rs`). Confere que nenhum caminho
//! de um herói chega a um `not_ported!` nem a outro pânico, inclusive os caminhos que as partidas
//! gravadas não visitam: elas são 1 contra 1, e efeito em aliado só aparece com 2 num time.
//!
//! Para o herói que você está portando: `HEROES=Rowenna,Brogan,Arien cargo test --release --test
//! random_games -- --nocapture` joga só com esses (prontos ou não) e diz onde parou. `SEEDS=200`
//! muda o número de partidas por mesa (o padrão é 40) e `PROMPTS=1` lista os pedidos que
//! apareceram, para ver que caminhos foram visitados.

use goa2::domain::board::Board;
use goa2::domain::state::{Game, GameType, Phase, State, create_game};
use goa2::engine::phases::{
    commit_card, finish_planning, pass_turn, planning_open_for_second_card,
};
use goa2::engine::{Choice, Sel, process_stack, submit_input};
use std::panic::{AssertUnwindSafe, catch_unwind};

/// xorshift64*: basta para escolher opções; sem dependência.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
}

/// Quantas vezes cada texto de pedido apareceu (o texto fixo, antes de entrarem os valores).
type Seen = std::collections::BTreeMap<&'static str, u32>;

/// Uma decisão: no planejamento, cada herói que falta joga uma carta da mão (ou passa); fora
/// dele, uma das opções do pedido (ou pular, se o pedido deixa).
fn decide(game: &Game, st: &mut State, rng: &mut Rng, seen: &mut Seen) {
    if st.phase == Phase::Planning {
        // Quem falta confirmar a carta, ou quem joga duas (Emmitt) e ainda pode a segunda.
        let hero = (0..st.heroes.len() as u8)
            .find(|h| {
                !st.pending_inputs.iter().any(|(p, _)| p == h)
                    || planning_open_for_second_card(game, st, *h)
            })
            .expect("planejamento sem herói por jogar");
        let hand = st.heroes[hero as usize].hand.clone();
        let second = st.pending_inputs.iter().any(|(p, _)| *p == hero);
        if second && rng.below(3) == 0 {
            finish_planning(game, st, hero).unwrap();
        } else if hand.is_empty() {
            pass_turn(game, st, hero).unwrap();
        } else {
            commit_card(game, st, hero, hand[rng.below(hand.len())]).unwrap();
        }
        if st.phase == Phase::Planning {
            return;
        }
    } else {
        let req = st
            .request
            .as_ref()
            .expect("fora do planejamento sem pedido");
        *seen.entry(req.prompt.text).or_default() += 1;
        let n = req.options.len() + req.can_skip as usize;
        assert!(n > 0, "pedido sem opção: {req:?}");
        let pick = rng.below(n);
        let answer = match req.options.get(pick) {
            Some(option) => *option,
            None => Sel::Choice(Choice::Skip),
        };
        submit_input(st, answer).unwrap();
    }
    process_stack(game, st);
}

/// Joga uma partida até o fim. Devolve o número de decisões, ou onde parou.
fn play(red: &[&str], blue: &[&str], seed: u64, seen: &mut Seen) -> Result<u32, String> {
    let heroes = goa2::data::heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    let (game, mut st) = create_game(board, &heroes, red, blue, GameType::Quick, seed as u128)
        .map_err(|e| format!("criação: {e}"))?;
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut decisions = 0;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        while st.phase != Phase::GameOver {
            // Teto generoso: uma partida rápida tem poucas centenas de decisões.
            assert!(decisions < 50_000, "partida sem fim");
            decide(&game, &mut st, &mut rng, seen);
            decisions += 1;
        }
    }));
    outcome.map(|()| decisions).map_err(|panic| {
        let msg = panic
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        format!("decisão {decisions}: {msg}")
    })
}

#[test]
fn ready_heroes_play_random_games_to_the_end() {
    let all = goa2::data::heroes().unwrap();
    // Os heróis do teste: os de `HEROES`, ou todos os prontos.
    let named = std::env::var("HEROES").ok();
    let pool: Vec<&str> = match &named {
        Some(names) => names.split(',').collect(),
        None => all
            .iter()
            .filter(|h| goa2::effects::hero_is_ready(h).unwrap())
            .map(|h| h.name.as_str())
            .collect(),
    };
    let seeds: u64 = std::env::var("SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(40);
    // Cada par em 1 contra 1 e, com um terceiro, cada herói com um aliado contra o outro.
    let mut tables: Vec<(Vec<&str>, Vec<&str>)> = Vec::new();
    for a in &pool {
        for b in pool.iter().filter(|b| *b != a) {
            tables.push((vec![a], vec![b]));
            for c in pool.iter().filter(|c| *c != a && *c != b) {
                tables.push((vec![a, c], vec![b]));
            }
        }
    }
    // ponytail: as mesas crescem com o cubo dos heróis prontos (33 heróis: 33 mil). Sem `HEROES`,
    // o teste de todo dia joga perto de 1.500 partidas, pulando mesas e sementes em passo fixo;
    // se isso deixar herói sem mesa, sortear as mesas por herói.
    let all_games = tables.len() as u64 * seeds;
    let stride = if named.is_some() {
        1
    } else {
        all_games.div_ceil(1500).max(1) as usize
    };
    let picked = (0..all_games).step_by(stride);
    std::panic::set_hook(Box::new(|_| {}));
    let (mut games, mut decisions) = (0, 0u64);
    let mut stops = std::collections::BTreeMap::<String, (u32, String)>::new();
    let mut seen = Seen::new();
    for n in picked {
        let (red, blue) = &tables[(n / seeds) as usize];
        let seed = n % seeds + 1;
        games += 1;
        match play(red, blue, seed, &mut seen) {
            Ok(n) => decisions += n as u64,
            Err(stop) => {
                // Por motivo: quantas vezes e a primeira mesa em que apareceu.
                let reason = stop.split_once(": ").map_or(stop.clone(), |s| s.1.into());
                let first = format!("{red:?} x {blue:?} semente {seed}, {stop}");
                stops.entry(reason).or_insert((0, first)).0 += 1;
            }
        }
    }
    let _ = std::panic::take_hook();
    println!(
        "{games} partidas aleatórias de {pool:?} ({} mesas), {decisions} decisões",
        tables.len()
    );
    for (reason, (n, first)) in &stops {
        println!("  {n}x {reason}\n     primeira: {first}");
    }
    // `PROMPTS=1`: os pedidos que apareceram, para ver que caminhos as partidas visitaram.
    if std::env::var("PROMPTS").is_ok() {
        for (prompt, n) in &seen {
            println!("{n:8}  {prompt}");
        }
    }
    assert!(games > 0, "nenhum herói para jogar");
    assert!(stops.is_empty(), "{} motivos de parada", stops.len());
}
