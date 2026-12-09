//! O portão do gerador: o agente de produção contra a regra de bolso pura.
//!
//! Referência: `runs/scripts/d2_vs_heuristic.py` (`D2_MODE=hybrid`, o portão do degrau 2 de
//! `d2b_start.sh`: pelo menos 30 vitórias em 60 partidas) e `gen1_arena.py` (as regras da mesa).
//! Os pares: a semente `primeira + p` joga duas vezes com os mesmos heróis, uma com o agente de
//! busca no vermelho e outra no azul. A mesa é a do gerador de produção: 3 contra 3, o mapa
//! `forgotten_island`, `LONG`, os heróis tirados do conjunto por `random.Random(semente)`.
//!
//! O lado do agente joga com o `SearchBot` hybrid (a regra de bolso sugere e joga a continuação, a
//! rede julga onde ela para), com as sementes do script (`semente * 10 + 1` na busca, `+ 2` na
//! regra de bolso); o outro lado é a regra de bolso pura, uma por herói
//! (`HeuristicAgent(seed * 16 + índice, live_hints=True, try_upgrades=True)`).
//!
//! With `Opponent::Classic` (the pairwise strength ruler) the other side is instead the classic
//! material search of `gen1_arena.py` (the rule of thumb with live hints, no exact root read), one
//! `SearchBot` per team instead of one agent per hero, with the same simulations as the agent.

use crate::agent::{Agent, Answer, Ask, Plan};
use crate::driver::{Limits, Reason, Winner, play};
use crate::generate::agent::hybrid_bot;
use crate::generate::{GenerateError, Shared};
use crate::search::{
    HybridLeaf, Leaf, Material, NetValue, SearchBot, SearchBotConfig, SearchConfig,
};
use crate::tensor::decision::Translator;
use crate::thumb::{Config, Memos, Thumb};
use goa2::domain::board::Team;
use goa2::domain::state::{Game, State};
use goa2::py::PyRandom;
use std::sync::Arc;

/// Qual busca o agente usa.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Variant {
    /// A do gerador de produção (`SearchConfig::production`, com o prior aprendido na raiz).
    Production,
    /// A do `d2_vs_heuristic.py`, que não liga o prior aprendido na raiz (`with_learned_root`).
    Script,
}

/// Who plays the other side of the agent.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Opponent {
    /// The plain rule of thumb (the 30-in-60 gate).
    Thumb,
    /// The classic search with the material score (`SearchConfig::classic`, 2-round horizon) and
    /// the same simulations as the agent: the pairwise strength ruler.
    Classic,
}

/// The other side, built.
enum Other {
    Thumb(Box<Thumb>),
    Classic(Box<SearchBot<Material>>),
}

/// Uma partida do portão: a semente do par e o lado do agente.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Pairing {
    pub seed: u64,
    pub agent_red: bool,
}

/// O resultado de uma partida do portão.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArenaGame {
    pub pairing: Pairing,
    pub heroes: Vec<String>,
    /// `RED` ou `BLUE`; `None` se a partida passou do teto sem vencedor.
    pub winner: Option<&'static str>,
    pub agent_won: Option<bool>,
    pub rounds: u16,
}

/// O agente contra a regra de bolso: cada herói é respondido pelo agente de busca se é do lado
/// dele e pela regra de bolso se não é.
struct Versus<L: Leaf + Send> {
    bot: SearchBot<L>,
    side: Team,
    other: Other,
}

impl<L: Leaf + Send> Agent for Versus<L> {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        if game.heroes[hero as usize].team == self.side {
            self.bot.plan(game, st, hero)
        } else {
            match &mut self.other {
                Other::Thumb(thumb) => thumb.plan(game, st, hero),
                Other::Classic(bot) => bot.plan(game, st, hero),
            }
        }
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        if game.heroes[ask.owner as usize].team == self.side {
            self.bot.answer(game, st, ask)
        } else {
            match &mut self.other {
                Other::Thumb(thumb) => thumb.answer(game, st, ask),
                Other::Classic(bot) => bot.answer(game, st, ask),
            }
        }
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// A partida `pairing` com `size` heróis por time, tirados de `pool`.
pub fn play_pairing(
    shared: &Shared,
    pool: &[String],
    size: usize,
    variant: Variant,
    opponent: Opponent,
    pairing: Pairing,
) -> Result<ArenaGame, GenerateError> {
    let picked = PyRandom::from_int(u128::from(pairing.seed))
        .sample(pool, 2 * size)
        .map_err(|e| GenerateError::Option(format!("sorteio dos heróis: {e:?}")))?;
    let red: Vec<&str> = picked[..size].iter().map(String::as_str).collect();
    let blue: Vec<&str> = picked[size..].iter().map(String::as_str).collect();
    let (game, mut st) = crate::create(
        &shared.heroes,
        &shared.map,
        &red,
        &blue,
        shared.game_type,
        pairing.seed,
    )?;
    let side = if pairing.agent_red {
        Team::Red
    } else {
        Team::Blue
    };
    let search = match variant {
        Variant::Production => SearchConfig::production(shared.iterations),
        Variant::Script => SearchConfig {
            root_puct_c: None,
            root_widening_c: None,
            root_widening_alpha: None,
            ..SearchConfig::production(shared.iterations)
        },
    };
    // Os cadernos de texto são da partida (globais do processo no Python): o time da busca e a
    // regra de bolso do outro lado bebem dos mesmos.
    let memos = Memos::new(&game);
    let bot = hybrid_bot(
        &game,
        search,
        &(pairing.seed * 10 + 1).to_be_bytes(),
        &(pairing.seed * 10 + 2).to_be_bytes(),
        &memos,
        |thumb| {
            let value = NetValue::new(Arc::clone(&shared.net), Translator::new(&shared.schemas)?)?;
            Ok(HybridLeaf::new(thumb, value))
        },
    )?;
    let other = match opponent {
        Opponent::Thumb => Other::Thumb(Box::new(Thumb::sharing(
            &game,
            pairing.seed,
            Config::production(),
            memos,
        ))),
        Opponent::Classic => {
            // Today's bot of `gen1_arena.py` (`exact_root=False`, no root prior of its own): the
            // policy rule of thumb without `try_upgrades`, the upgrade one with it, the material leaf.
            let seed = (pairing.seed * 10 + 3).to_be_bytes();
            let base = Config {
                try_upgrades: false,
                ..Config::production()
            };
            let thumb = |config| Thumb::for_team_sharing(&game, &seed, config, memos.clone());
            let cfg = SearchBotConfig {
                search: SearchConfig::classic(shared.iterations, 2),
                seed: seed.to_vec(),
                workers: 1,
                timeout: None,
            };
            Other::Classic(Box::new(SearchBot::single(
                cfg,
                thumb(base),
                None,
                thumb(Config::production()),
                Material,
            )))
        }
    };
    let mut versus = Versus { bot, side, other };
    let limits = Limits {
        max_steps: shared.max_steps,
        max_rounds: Some(shared.max_rounds),
    };
    let played = play(&game, &mut st, &mut versus, limits, &mut ());
    let classic_failure = match &mut versus.other {
        Other::Classic(bot) => bot.take_failure(),
        Other::Thumb(_) => None,
    };
    if let Some(e) = versus.bot.take_failure().or(classic_failure) {
        return Err(GenerateError::Search(e.to_string()));
    }
    let outcome = played?;
    let winner = match (outcome.reason, outcome.winner) {
        (Reason::GameOver, Some(Winner::Team(t))) => Some(t),
        (Reason::GameOver, Some(Winner::Hero(h))) => Some(game.heroes[h as usize].team),
        (Reason::GameOver, None) => {
            return Err(GenerateError::Game("a partida acabou sem vencedor".into()));
        }
        _ => None,
    };
    Ok(ArenaGame {
        pairing,
        heroes: picked,
        winner: winner.map(Team::name),
        agent_won: winner.map(|w| w == side),
        rounds: outcome.rounds,
    })
}
