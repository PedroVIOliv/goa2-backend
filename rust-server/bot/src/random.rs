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

impl Agent for RandomBot {
    /// Uma carta da mão sorteada; mão vazia, passa (sem sortear).
    fn plan(&mut self, _game: &Game, st: &State, hero: u8) -> Plan {
        let hand = &st.heroes[hero as usize].hand;
        if hand.is_empty() {
            Plan::Pass
        } else {
            Plan::Commit(self.rngs[hero as usize].choice(hand))
        }
    }

    /// Uma opção sorteada; onde o pedido deixa pular, 1 vez em 10 pula (o sorteio de `random()`
    /// só acontece se há opção e se pode pular). Sem opção, pula se pode. No upgrade sorteia, nessa
    /// ordem, o herói entre os que ainda devem um, o par e a carta do par.
    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let rng = &mut self.rngs[ask.owner as usize];
        if ask.request.kind == ReqKind::UpgradePhase {
            let candidates: Vec<(u8, Vec<[CardId; 2]>)> = ask
                .owned
                .iter()
                .map(|&h| (h, upgrade_options(game, st, h)))
                .filter(|(_, pairs)| !pairs.is_empty())
                .collect();
            if candidates.is_empty() {
                return None;
            }
            let (hero, pairs) = &candidates[rng.randbelow(candidates.len() as u32) as usize];
            let pair = pairs[rng.randbelow(pairs.len() as u32) as usize];
            return Some(Answer::Upgrade {
                hero: *hero,
                card: pair[rng.randbelow(2) as usize],
            });
        }
        let options = &ask.request.options;
        if !options.is_empty() && !(ask.request.can_skip && rng.random() < 0.1) {
            return Some(Answer::Sel(
                options[rng.randbelow(options.len() as u32) as usize],
            ));
        }
        ask.request.can_skip.then_some(Answer::Skip)
    }
}
