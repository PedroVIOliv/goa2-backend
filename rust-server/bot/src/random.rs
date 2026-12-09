//! O bot aleatório: o `RandomAgent` do Python, com o mesmo gerador e a mesma ordem de sorteios.
//!
//! Referência: `automata/agents/random_agent.py`. Um gerador por herói, semeado como a produção
//! semeia os agentes (`HeuristicAgent(seed=semente_da_partida * 16 + índice)`: o índice é a posição
//! do herói na mesa). Cada sorteio gasta as mesmas palavras de 32 bits que o do CPython
//! (`goa2::py::PyRandom`), então a lista de lances sai igual à do Python a partir só da semente.

use crate::agent::{Agent, Answer, Ask, Plan};
use goa2::domain::state::{CardId, Game, State};
use goa2::engine::ReqKind;
use goa2::engine::end_phase::upgrade_options;
use goa2::py::PyRandom;

/// Os agentes aleatórios de uma mesa: `rngs[h]` é o gerador do herói `h`.
pub struct RandomBot {
    rngs: Vec<PyRandom>,
}

impl RandomBot {
    /// Um gerador por herói, cada um semeado como `random.Random(seed)`.
    pub fn new(seeds: impl IntoIterator<Item = u128>) -> RandomBot {
        RandomBot {
            rngs: seeds.into_iter().map(PyRandom::from_int).collect(),
        }
    }

    /// A semente que a produção dá ao herói `index` de uma partida de semente `world_seed`.
    pub fn production_seed(world_seed: u64, index: usize) -> u128 {
        u128::from(world_seed) * 16 + index as u128
    }

    /// Um bot para cada herói da mesa, com as sementes da produção.
    pub fn for_game(game: &Game, world_seed: u64) -> RandomBot {
        RandomBot::new((0..game.heroes.len()).map(|i| RandomBot::production_seed(world_seed, i)))
    }

    /// Palavras de 32 bits que o gerador do herói já gastou.
    pub fn words_drawn(&self, hero: u8) -> u64 {
        self.rngs[hero as usize].words_drawn()
    }
}

/// A escolha do `RandomAgent` num pedido comum.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Pick {
    /// A posição da opção sorteada em `Request::options`.
    Option(usize),
    /// Pular o pedido.
    Skip,
}

/// `choose_planning`: uma carta da mão sorteada; mão vazia, passa (sem sortear).
///
/// As três escolhas (`pick_card`, `pick_option` e `pick_upgrade`) são o sorteio do `RandomAgent`
/// sobre o que o bot precisa ver, sem a partida: o `RandomBot` as usa dentro do condutor e o
/// servidor ao vivo (`server/src/bots.rs`), que decide numa thread à parte só com a mão e o número
/// de opções, usa as mesmas. Há um sorteio só, então os dois gastam as mesmas palavras do gerador.
pub fn pick_card(rng: &mut PyRandom, hand: &[CardId]) -> Plan {
    if hand.is_empty() {
        Plan::Pass
    } else {
        Plan::Commit(rng.choice(hand))
    }
}

/// `choose_input` num pedido comum: uma opção sorteada; onde o pedido deixa pular, 1 vez em 10 pula
/// (o sorteio de `random()` só acontece se há opção e se pode pular). Sem opção, pula se pode;
/// `None` quando não há opção e não se pode pular.
pub fn pick_option(rng: &mut PyRandom, options: usize, can_skip: bool) -> Option<Pick> {
    if options > 0 && !(can_skip && rng.random() < 0.1) {
        return Some(Pick::Option(rng.randbelow(options as u32) as usize));
    }
    can_skip.then_some(Pick::Skip)
}

/// `choose_input` no `UPGRADE_PHASE`: sorteia, nessa ordem, o herói entre os que ainda devem um
/// upgrade, o par e a carta do par (`candidates`: por herói, os pares oferecidos, sem vazios).
/// `None` se ninguém deve nada.
pub fn pick_upgrade(
    rng: &mut PyRandom,
    candidates: &[(u8, Vec<[CardId; 2]>)],
) -> Option<(u8, CardId)> {
    if candidates.is_empty() {
        return None;
    }
    let (hero, pairs) = &candidates[rng.randbelow(candidates.len() as u32) as usize];
    let pair = pairs[rng.randbelow(pairs.len() as u32) as usize];
    Some((*hero, pair[rng.randbelow(2) as usize]))
}

impl Agent for RandomBot {
    fn plan(&mut self, _game: &Game, st: &State, hero: u8) -> Plan {
        pick_card(
            &mut self.rngs[hero as usize],
            &st.heroes[hero as usize].hand,
        )
    }

    /// No upgrade o herói, o par e a carta do par; nos outros pedidos `pick_option`.
    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let rng = &mut self.rngs[ask.owner as usize];
        if ask.request.kind == ReqKind::UpgradePhase {
            let candidates: Vec<(u8, Vec<[CardId; 2]>)> = ask
                .owned
                .iter()
                .map(|&h| (h, upgrade_options(game, st, h)))
                .filter(|(_, pairs)| !pairs.is_empty())
                .collect();
            return pick_upgrade(rng, &candidates)
                .map(|(hero, card)| Answer::Upgrade { hero, card });
        }
        let options = &ask.request.options;
        match pick_option(rng, options.len(), ask.request.can_skip)? {
            Pick::Option(i) => Some(Answer::Sel(options[i])),
            Pick::Skip => Some(Answer::Skip),
        }
    }
}
