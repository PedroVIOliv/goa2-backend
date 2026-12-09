//! O agente de produção do gerador (B10): o `_hybrid_agent` de `native_generation.py`.
//!
//! Um `SearchBot` por time (o Python cria um `ISMCTSAgent` por lado e o entrega a todos os heróis
//! do lado), com a configuração de `SearchConfig::production(n)` (busca com o prior da regra de
//! bolso, continuação de 2 rodadas pela regra de bolso, trava de evidência e, com menos de 16
//! simulações, `skip_settled_roots`) e a folha hybrid (`HybridLeaf`: a regra de bolso joga até a
//! fronteira estável e a rede dá a nota). Cada time tem **três** regras de bolso, todas nascidas da
//! mesma semente de ambiente do time e cada uma com o seu gerador, como as três
//! `HeuristicAgent(seed, live_hints=True)` do Python:
//!
//! - a do ambiente, da continuação e do prior (`policy`, sem `try_upgrades`);
//! - a da folha (`HybridLeaf`, a mesma configuração);
//! - a do que se decide sem busca, o upgrade (`decision`, com `try_upgrades`).
//!
//! O erro da busca derruba a partida (no Python a exceção sobe até o laço do gerador): o
//! `SearchBot` guarda a falha e devolve uma jogada que o condutor recusa; quem joga lê
//! `Production::take_failure` e descarta a partida, sem seguir com uma jogada inventada.

use crate::agent::{Agent, Answer, Ask, Plan};
use crate::generate::GenerateError;
use crate::generate::seed::{self, Stream};
use crate::search::{BotError, Leaf, SearchBot, SearchBotConfig, SearchConfig};
use crate::style::Style;
use crate::thumb::{Config, Memos, Thumb};
use goa2::domain::board::Team;
use goa2::domain::state::{CardId, Game, State};
use std::cell::RefCell;
use std::rc::Rc;

/// A nota do último upgrade que a regra de bolso ensaiou: o herói e as vidas à frente de cada carta
/// oferecida (`upgrade_scores`).
pub type Note = (u8, Vec<(CardId, f64)>);

/// Onde o agente deixa a nota do último upgrade para quem grava a jogada ver. Fica `None` depois de
/// qualquer outra resposta (e depois de um upgrade sorteado, que não tem nota).
pub type Notes = Rc<RefCell<Option<Note>>>;

/// O `SearchBot` hybrid de um time: as três regras de bolso, a semente da busca e a folha.
///
/// `search` é a configuração da busca (`SearchConfig::production(n)` no gerador). `leaf` recebe a
/// regra de bolso da folha e devolve a folha (a rede, no gerador). `env_seed` e `search_seed` são
/// inteiros em bytes (o mais significativo primeiro). `memos` são os cadernos de texto da partida,
/// que o Python guarda em globais do processo: as três regras de bolso do time (e as do outro
/// time e dos ensaios) leem e escrevem os mesmos.
pub fn hybrid_bot<L: Leaf + Send>(
    game: &Game,
    search: SearchConfig,
    search_seed: &[u8],
    env_seed: &[u8],
    memos: &Memos,
    leaf: impl FnOnce(Thumb) -> Result<L, GenerateError>,
) -> Result<SearchBot<L>, GenerateError> {
    hybrid_bot_styled(game, search, search_seed, env_seed, memos, &[], leaf)
}

/// `hybrid_bot` with a style for each hero of the table (`styles[i]` for hero `i`; the heroes
/// past the end of the slice play the default style) in all three rules of thumb of the team.
pub fn hybrid_bot_styled<L: Leaf + Send>(
    game: &Game,
    search: SearchConfig,
    search_seed: &[u8],
    env_seed: &[u8],
    memos: &Memos,
    styles: &[Style],
    leaf: impl FnOnce(Thumb) -> Result<L, GenerateError>,
) -> Result<SearchBot<L>, GenerateError> {
    let policy_cfg = Config {
        try_upgrades: false,
        ..Config::production()
    };
    let thumb =
        |config| Thumb::for_team_sharing(game, env_seed, config, memos.clone()).with_styles(styles);
    let policy = thumb(policy_cfg);
    let leaf = leaf(thumb(policy_cfg))?;
    let decision = thumb(Config::production());
    let cfg = SearchBotConfig {
        search,
        seed: search_seed.to_vec(),
        workers: 1,
        timeout: None,
    };
    Ok(SearchBot::single(cfg, policy, None, decision, leaf))
}

/// O agente de uma partida: um `SearchBot` por time, e cada herói é respondido pelo do seu time.
pub struct Production<L: Leaf + Send> {
    bots: [SearchBot<L>; 2],
    notes: Notes,
}

impl<L: Leaf + Send> Production<L> {
    /// Monta os dois times com as sementes derivadas (`derive_native_generation_seed`). `leaf` é
    /// chamada uma vez por time com a regra de bolso da folha.
    pub fn new(
        game: &Game,
        namespace: &str,
        world_seed: u64,
        iterations: u32,
        notes: Notes,
        mut leaf: impl FnMut(Thumb) -> Result<L, GenerateError>,
    ) -> Result<Production<L>, GenerateError> {
        let memos = Memos::new(game);
        let mut team = |side: Team| {
            hybrid_bot(
                game,
                SearchConfig::production(iterations),
                &seed::derive(namespace, world_seed, side, Stream::Search),
                &seed::derive(namespace, world_seed, side, Stream::Environment),
                &memos,
                &mut leaf,
            )
        };
        let red = team(Team::Red)?;
        let blue = team(Team::Blue)?;
        Ok(Production {
            bots: [red, blue],
            notes,
        })
    }

    /// O primeiro erro que um dos times guardou (e de qual time), uma vez.
    pub fn take_failure(&mut self) -> Option<(Team, BotError)> {
        [Team::Red, Team::Blue]
            .into_iter()
            .find_map(|team| Some((team, self.bots[team.index()].take_failure()?)))
    }

    /// Os bytes que os dois times seguram entre as decisões (árvores e espaços de trabalho).
    pub fn bytes(&self) -> usize {
        self.bots.iter().map(SearchBot::bytes).sum()
    }
}

impl<L: Leaf + Send> Agent for Production<L> {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        let team = game.heroes[hero as usize].team.index();
        self.bots[team].plan(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let team = game.heroes[ask.owner as usize].team.index();
        let bot = &mut self.bots[team];
        let answer = bot.answer(game, st, ask);
        // A nota é do upgrade que acabou de sair; qualquer outra resposta a apaga.
        *self.notes.borrow_mut() = match answer {
            Some(Answer::Upgrade { .. }) => bot.upgrade_scores().cloned(),
            _ => None,
        };
        answer
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}
