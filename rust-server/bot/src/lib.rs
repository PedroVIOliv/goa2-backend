//! Os bots do Guards of Atlantis II sobre o motor `goa2`.
//!
//! Desenho em `docs/pesquisa/bot-no-rust.md`. Este crate depende só do motor e só enxerga o que o
//! motor deixa público (é o que o M4 do desenho pede): sem tokio, axum nem hyper.
//!
//! - `determinize`: o sorteio do oculto (B7): a cópia do estado em que o que a perspectiva não vê
//!   foi sorteado entre as hipóteses que o público sustenta, com o sorteio do Python;
//! - `agent`: o que um agente decide (`Plan`, `Answer`, `Move`) e o `trait Agent`;
//! - `driver`: o laço da partida e o condutor (`play`), com os tetos, o observador e o resultado;
//! - `generate`: o gerador de partidas (B10): o agente de produção (a busca hybrid), as sementes, o
//!   plano, a gravação, as threads e a retomada (o binário `gerar`);
//! - `random`: o bot aleatório, igual ao `RandomAgent` do Python;
//! - `tape`: uma partida gravada pelo Python tocada como agente, conferindo as opções a cada decisão;
//! - `moves`: a lista de lances no formato do `meta.json`;
//! - `net`: a rede (B5), a conta à mão sobre os pesos de um arquivo simples;
//! - `npz`: `.npz` e `.npy` (leitura e escrita), o formato que o treino lê;
//! - `record`: a gravação de uma partida (`policy-*.npz`, `value-*.npz`, `meta.json`);
//! - `tensor`: a tradução da posição para a rede (B4), os tensores que o treino do Python grava;
//! - `search`: a busca (B8): ISMCTS de uma perspectiva, a regra de bolso jogando por todos, a
//!   continuação de 2 rodadas, a folha (`Leaf`: material, gravada, a rede no B9) e a trava;
//! - `thumb`: a regra de bolso (`HeuristicAgent`): o planejamento e as respostas a todos os
//!   pedidos. Lê o texto das cartas (`text`), o risco de esquiva (`dodge`) e o que se sabe em
//!   público do baralho inimigo (`knowledge`); decide cada pedido em `answer` (`choose_input`,
//!   `score_option`, o upgrade) e ensaia opções, defesas e upgrades numa cópia do estado em
//!   `rehearse`.
//! - `style`: the numbers that shape how the rule of thumb plays (`Style`), as data: the presets,
//!   the sampled styles, one per hero.
//! - `behaviour`: what the players of a game do, as counters (whom they hit, how fast they level,
//!   how often they push, how games end): the league's behaviour table.

pub mod agent;
mod answer;
pub mod behaviour;
pub mod determinize;
mod dodge;
pub mod driver;
pub mod generate;
mod knowledge;
pub mod moves;
pub mod net;
pub mod npz;
pub mod random;
pub mod record;
mod rehearse;
pub mod search;
pub mod style;
pub mod tape;
pub mod tensor;
mod text;
pub mod thumb;

pub use agent::{Agent, Answer, Ask, Move, Plan};
pub use determinize::determinize;
pub use driver::{DriveError, Limits, MoveLog, Observer, Outcome, Reason, Winner, play, winner_of};
pub use random::RandomBot;
pub use style::Style;
pub use thumb::{Config, Coverage, Memos, Scored, Thumb};

use goa2::data::HeroDef;
use goa2::domain::board::Board;
use goa2::domain::state::{Game, GameType, State, create_game};
use goa2::error::SetupError;

/// Cria a partida pela semente, como o gerador de produção (`GameSetup.create_game`): o mapa
/// embutido, os heróis de cada time pelo nome, o tipo e a semente do mundo.
pub fn create(
    heroes: &[HeroDef],
    map: &str,
    red: &[&str],
    blue: &[&str],
    game_type: GameType,
    world_seed: u64,
) -> Result<(Game, State), SetupError> {
    let board = Board::builtin(map)?;
    let (mut game, st) = create_game(board, heroes, red, blue, game_type, u128::from(world_seed))?;
    // O bot lê as cartas reveladas em público (o risco de esquiva): a partida as guarda.
    game.tracks_reveals = true;
    Ok((game, st))
}
