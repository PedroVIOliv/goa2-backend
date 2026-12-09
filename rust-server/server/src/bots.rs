//! Os bots de uma partida ao vivo: **quem deve jogar**, **o que o bot escolhe** e **como a escolha
//! sai da tarefa da partida e volta como comando**. É a parte do encaixe que não toca na partida
//! (`docs/pesquisa/servidor-rust.md`, seção 6); quem aplica a jogada é `live/bot_side.rs`.
//!
//! O desenho, em quatro frases:
//!
//! 1. A tarefa da partida olha o estado (`next_owed`) e, se um bot deve jogar, monta uma `Job` com
//!    só o que a política precisa (`Task`): a mão, ou quantas opções o pedido tem. Nada aponta para
//!    a partida, então nada do que o bot faz pode alcançá-la.
//! 2. A `Job` roda numa thread à parte (`spawn_blocking`), depois de pegar uma vaga do teto de
//!    decisões simultâneas do **processo** (`GOA2_BOT_SEARCHES`). Um pânico da política fica na
//!    thread (`catch_unwind`) e vira um erro na resposta.
//! 3. A resposta (`Answer`) volta pela fila de comandos da partida como um comando comum
//!    (`Cmd::Bot`), atrás de qualquer outro que já estivesse lá.
//! 4. A tarefa da partida confere se a resposta ainda vale (`next_owed` de novo, igual ao de quando
//!    a `Job` saiu) antes de aplicá-la; o que não vale é descartado em silêncio.
//!
//! O `random` é o sorteio do `RandomAgent` do Python, com o mesmo gerador (MT19937, semeado como a
//! fábrica de bots do Python: SHA-1 do id da partida, o índice do herói na ordem dos ids), na mesma
//! ordem de sorteios. As escolhas são as do `RandomBot` do crate `goa2-bot` (B7): um sorteio só,
//! para o treino e para o servidor.

use crate::bounded::{self, Play};
use crate::brain::Brain;
use crate::live::{Cmd, panic_message};
use goa2::domain::state::{CardId, Game, Phase, State};
use goa2::engine::phases::planning_open_for_second_card;
use goa2::engine::session::Session;
use goa2::engine::{Player, ReqKind, Sel};
use goa2::py::PyRandom;
use goa2_bot::random::{self, Pick};
use goa2_bot::{Plan, Thumb};
use std::fmt;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use tokio::sync::{Semaphore, mpsc};

// ---- A semente --------------------------------------------------------------------------------

/// SHA-1 (FIPS 180-4), só para derivar a semente dos bots como o Python (`hashlib.sha1`).
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [
        0x6745_2301,
        0xefcd_ab89,
        0x98ba_dcfe,
        0x1032_5476,
        0xc3d2_e1f0,
    ];
    let mut message = data.to_vec();
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 80];
        for (i, word) in block.as_chunks::<4>().0.iter().enumerate() {
            w[i] = u32::from_be_bytes(*word);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5a82_7999),
                20..=39 => (b ^ c ^ d, 0x6ed9_eba1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8f1b_bcdc),
                _ => (b ^ c ^ d, 0xca62_c1d6),
            };
            let t = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (slot, v) in h.iter_mut().zip([a, b, c, d, e]) {
            *slot = slot.wrapping_add(v);
        }
    }
    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// `game_entropy` do Python: os 8 primeiros bytes do SHA-1 do id da partida, sem o bit mais alto.
pub fn game_entropy(game_id: &str) -> u64 {
    let digest = sha1(game_id.as_bytes());
    let mut head = [0u8; 8];
    head.copy_from_slice(&digest[..8]);
    u64::from_be_bytes(head) & (u64::MAX >> 1)
}

/// O gerador de um herói de bot: `index` é a posição dele entre os heróis de bot **na ordem dos
/// ids** (o `sorted(bot_specs.items())` do Python).
pub fn rng_for(game_id: &str, index: usize) -> PyRandom {
    PyRandom::from_int(u128::from(game_entropy(game_id) ^ index as u64))
}

// ---- Quem deve jogar ----------------------------------------------------------------------------

/// De quem é o próximo lance. Dois `Owed` iguais são o mesmo lance: a resposta de uma `Job` só vale
/// se o `Owed` de agora é igual ao de quando ela saiu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owed {
    /// PLANNING: o primeiro herói de bot, na ordem da mesa, que ainda não confirmou carta (ou tem a
    /// segunda carta em aberto); na rodada e no turno de agora.
    Plan { hero: u8, round: u16, turn: u8 },
    /// Um pedido de resposta a `hero` (o primeiro bot que pode responder), com o `request_id` aberto.
    Input { hero: u8, request_id: String },
    /// `UPGRADE_PHASE`: todos respondem; `owner` é o primeiro bot com upgrade a fazer, e o sorteio
    /// escolhe o herói e a carta entre os bots que ainda devem um.
    Upgrade { owner: u8, request_id: String },
}

impl Owed {
    /// O herói de bot cujo gerador sorteia este lance.
    pub fn hero(&self) -> u8 {
        match self {
            Owed::Plan { hero, .. } | Owed::Input { hero, .. } => *hero,
            Owed::Upgrade { owner, .. } => *owner,
        }
    }
}

/// Os heróis que podem responder ao pedido em aberto, na ordem da mesa
/// (`_eligible_hero_ids_for_request`). Vazio se ninguém.
fn eligible(game: &Game, st: &State, request: &goa2::engine::Request) -> Vec<u8> {
    match request.player {
        Player::Hero(h) => vec![h],
        Player::Team(team) => game
            .heroes
            .iter()
            .enumerate()
            .filter(|(_, g)| g.team == team)
            .map(|(i, _)| i as u8)
            // Num empate de iniciativa só os heróis empatados decidem quem age primeiro.
            .filter(|h| {
                request.kind != ReqKind::ChooseActor
                    || request
                        .options
                        .iter()
                        .any(|o| matches!(o, Sel::Entity(e) if st.hero_of(*e) == Some(*h)))
            })
            .collect(),
        Player::Simultaneous => st
            .pending_upgrades
            .iter()
            .filter(|(_, remaining)| *remaining > 0)
            .map(|(h, _)| *h)
            .collect(),
    }
}

/// O próximo lance que é de um bot, ou `None` se ninguém de bot deve jogar agora (a vez é de um
/// humano, a partida acabou, ou não há pedido nem planejamento). `bots` são os índices dos heróis
/// de bot, na ordem da mesa. É o `inspect_next_owner` do Python: barato, sem sortear nada.
pub fn next_owed(game: &Game, st: &State, session: &Session, bots: &[u8]) -> Option<Owed> {
    if st.phase == Phase::GameOver {
        return None;
    }
    if let Some(request) = &st.request {
        let request_id = session.request_id()?;
        let eligible = eligible(game, st, request);
        if request.kind == ReqKind::UpgradePhase {
            let owner = eligible.iter().copied().find(|h| bots.contains(h))?;
            return Some(Owed::Upgrade { owner, request_id });
        }
        // Pedido de time: um companheiro humano tem a preferência sobre qualquer bot do time.
        if matches!(request.player, Player::Team(_)) && eligible.iter().any(|h| !bots.contains(h)) {
            return None;
        }
        let hero = eligible.iter().copied().find(|h| bots.contains(h))?;
        return Some(Owed::Input { hero, request_id });
    }
    if st.phase != Phase::Planning {
        return None;
    }
    // O primeiro herói de bot (na ordem da mesa) com a segunda carta em aberto (Emmitt) ou que ainda
    // não confirmou a primeira (`_planning_owner` do Python).
    let hero = bots.iter().copied().find(|h| {
        planning_open_for_second_card(game, st, *h)
            || !st.pending_inputs.iter().any(|(p, _)| p == h)
    })?;
    Some(Owed::Plan {
        hero,
        round: st.round,
        turn: st.turn,
    })
}

// ---- O que o bot escolhe --------------------------------------------------------------------------

/// O que a política precisa saber para escolher: nada da partida além disto.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Task {
    /// PLANNING: as cartas da mão, na ordem da mão (vazia: o herói passa).
    Plan { hand: Vec<CardId> },
    /// Um pedido: quantas opções tem e se pode pular.
    Input { options: usize, can_skip: bool },
    /// `UPGRADE_PHASE`: por herói de bot que ainda deve um upgrade, os pares de cartas oferecidos.
    Upgrade {
        candidates: Vec<(u8, Vec<[CardId; 2]>)>,
    },
}

/// A escolha. As opções vão por posição: quem aplica as traduz para o que o cliente mandaria.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Card(CardId),
    Pass,
    /// O "terminei" do herói de duas cartas (Emmitt) que joga só uma.
    Finish,
    /// A posição da opção escolhida em `Request::options`.
    Option(usize),
    Skip,
    Upgrade {
        hero: u8,
        card: CardId,
    },
}

/// A `Task` de um lance, lida do estado de agora. `None` se o estado não tem o que o lance pede.
pub fn task_for(game: &Game, st: &State, owed: &Owed, bots: &[u8]) -> Option<Task> {
    match owed {
        Owed::Plan { hero, .. } => Some(Task::Plan {
            hand: st.heroes[*hero as usize].hand.to_vec(),
        }),
        Owed::Input { .. } => {
            let request = st.request.as_ref()?;
            Some(Task::Input {
                options: request.options.len(),
                can_skip: request.can_skip,
            })
        }
        Owed::Upgrade { .. } => {
            let candidates: Vec<(u8, Vec<[CardId; 2]>)> = st
                .pending_upgrades
                .iter()
                .filter(|(h, remaining)| *remaining > 0 && bots.contains(h))
                .map(|(h, _)| (*h, goa2::engine::end_phase::upgrade_options(game, st, *h)))
                .filter(|(_, groups)| !groups.is_empty())
                .collect();
            (!candidates.is_empty()).then_some(Task::Upgrade { candidates })
        }
    }
}

/// A semente do agente de reserva de um herói (`fallback_agent_for_hero`): `game_entropy` xor os 8
/// primeiros bytes do SHA-1 do id do herói, sem o bit mais alto.
pub fn fallback_seed(game_id: &str, hero_id: &str) -> u64 {
    let digest = sha1(hero_id.as_bytes());
    let mut head = [0u8; 8];
    head.copy_from_slice(&digest[..8]);
    game_entropy(game_id) ^ (u64::from_be_bytes(head) & (u64::MAX >> 1))
}

/// `owned_hero_ids` de um lance: os heróis de bot que podem responder ao pedido em aberto, na ordem
/// da mesa (`frozenset(hid for hid in eligible if hid in agents)`; no upgrade, só os que ainda
/// devem um). Vazio para o planejamento, que não tem pedido.
pub fn owned_for(game: &Game, st: &State, owed: &Owed, bots: &[u8]) -> Vec<u8> {
    match owed {
        Owed::Plan { .. } => Vec::new(),
        Owed::Input { .. } | Owed::Upgrade { .. } => st
            .request
            .as_ref()
            .map(|r| {
                eligible(game, st, r)
                    .into_iter()
                    .filter(|h| bots.contains(h))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

/// A política de um bot: sorteia (ou calcula) a escolha de uma `Task`. Roda fora da tarefa da
/// partida e pode falhar com o texto do motivo; os testes trocam por uma que entra em pânico.
pub type Policy = fn(&mut PyRandom, &Task) -> Result<Choice, String>;

/// `RandomAgent`: o sorteio é o do `RandomBot` do `goa2-bot` (`pick_card`, `pick_option` e
/// `pick_upgrade`, as mesmas escolhas que o condutor dos bots do treino usa); aqui só se traduz a
/// `Task`, que leva a mão e o número de opções, para elas e a resposta para a `Choice`.
pub fn random(rng: &mut PyRandom, task: &Task) -> Result<Choice, String> {
    match task {
        Task::Plan { hand } => Ok(match random::pick_card(rng, hand) {
            Plan::Commit(card) => Choice::Card(card),
            Plan::Pass | Plan::Finish => Choice::Pass,
        }),
        Task::Input { options, can_skip } => match random::pick_option(rng, *options, *can_skip) {
            Some(Pick::Option(i)) => Ok(Choice::Option(i)),
            Some(Pick::Skip) => Ok(Choice::Skip),
            None => Err("the request has no option and cannot be skipped".into()),
        },
        Task::Upgrade { candidates } => match random::pick_upgrade(rng, candidates) {
            Some((hero, card)) => Ok(Choice::Upgrade { hero, card }),
            None => Err("no hero owes an upgrade".into()),
        },
    }
}

// ---- A viagem: Job, Answer e a thread ------------------------------------------------------------

/// Um lance para decidir fora da partida.
pub struct Job {
    /// Qual `Job` é esta (a resposta só vale para a última que saiu).
    pub ticket: u64,
    /// Em que volta da partida ela saiu (o rewind a troca).
    pub epoch: u64,
    pub owed: Owed,
    pub task: Task,
    /// A posição do gerador entre os heróis de bot; volta na resposta.
    pub slot: usize,
    pub rng: Box<PyRandom>,
    pub policy: Policy,
    /// O herói é de `heuristic` ou `ismcts`: o agente, a partida e a cópia do estado. O sorteio
    /// (`rng`, `policy`) só vale quando é `None`.
    pub play: Option<Play>,
}

/// A resposta de uma `Job`, que volta como `Cmd::Bot`.
pub struct Answer {
    pub ticket: u64,
    pub epoch: u64,
    pub owed: Owed,
    pub slot: usize,
    /// O gerador de volta; `None` se a thread se perdeu (ou o herói não é de sorteio).
    pub rng: Option<Box<PyRandom>>,
    /// O agente de volta (`heuristic`, `ismcts`); `None` se a thread se perdeu.
    pub brain: Option<Box<Brain>>,
    /// O agente de reserva do herói, se já nasceu.
    pub fallback: Option<Box<Thumb>>,
    pub outcome: Result<Choice, String>,
}

impl fmt::Debug for Answer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Answer")
            .field("ticket", &self.ticket)
            .field("epoch", &self.epoch)
            .field("owed", &self.owed)
            .field("outcome", &self.outcome)
            .finish_non_exhaustive()
    }
}

/// O teto de decisões de bot ao mesmo tempo, no processo todo.
pub fn permits(searches: usize) -> Arc<Semaphore> {
    Arc::new(Semaphore::new(searches.max(1)))
}

/// Manda a `Job` para fora: espera uma vaga, decide numa thread de trabalho e devolve o resultado
/// pela fila da partida. A tarefa aqui é pequena e acaba sozinha; se a partida já não existe
/// (`back` não abre), a resposta é descartada.
pub fn dispatch(permits: Arc<Semaphore>, back: mpsc::WeakSender<Cmd>, mut job: Job) {
    tokio::spawn(async move {
        let (ticket, epoch, owed, slot) = (job.ticket, job.epoch, job.owed.clone(), job.slot);
        // Uma partida que já não existe não precisa da decisão.
        if back.upgrade().is_none() {
            return;
        }
        if let Some(play) = job.play.take() {
            let finished = if play.bounds.is_some() {
                bounded::run_bounded(permits, play).await
            } else {
                bounded::run_plain(permits, play).await
            };
            if let Some(tx) = back.upgrade() {
                let _ = tx
                    .send(Cmd::Bot(Answer {
                        ticket,
                        epoch,
                        owed,
                        slot,
                        rng: None,
                        brain: finished.brain,
                        fallback: finished.fallback,
                        outcome: finished.outcome,
                    }))
                    .await;
            }
            return;
        }
        let (rng, outcome) = match permits.acquire_owned().await {
            Err(_) => (None, Err("the bot limit was closed".to_string())),
            Ok(permit) => {
                let joined = tokio::task::spawn_blocking(move || {
                    // A vaga volta quando a decisão acaba, com ou sem pânico.
                    let _permit = permit;
                    let Job {
                        mut rng,
                        policy,
                        task,
                        ..
                    } = job;
                    let decided = catch_unwind(AssertUnwindSafe(|| policy(&mut rng, &task)));
                    (rng, decided)
                })
                .await;
                match joined {
                    Ok((rng, Ok(outcome))) => (Some(rng), outcome),
                    Ok((rng, Err(payload))) => (
                        Some(rng),
                        Err(format!(
                            "the bot panicked: {}",
                            panic_message(payload.as_ref())
                        )),
                    ),
                    Err(e) => (None, Err(format!("the bot thread failed: {e}"))),
                }
            }
        };
        if let Some(tx) = back.upgrade() {
            let _ = tx
                .send(Cmd::Bot(Answer {
                    ticket,
                    epoch,
                    owed,
                    slot,
                    rng,
                    brain: None,
                    fallback: None,
                    outcome,
                }))
                .await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha1_matches_the_standard_vectors() {
        assert_eq!(hex(&sha1(b"")), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(
            hex(&sha1(b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        let long = b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq";
        assert_eq!(hex(&sha1(long)), "84983e441c3bd26ebaae4aa1f95129e5e54670f1");
    }

    #[test]
    fn game_entropy_drops_the_top_bit() {
        // sha1("abc") = a9993e36 4706816a ...: o primeiro byte tem o bit alto ligado.
        assert_eq!(game_entropy("abc"), 0xa999_3e36_4706_816a & (u64::MAX >> 1));
    }

    #[test]
    fn random_plan_passes_with_an_empty_hand_and_never_leaves_the_hand() {
        let mut rng = rng_for("g", 0);
        assert_eq!(
            random(&mut rng, &Task::Plan { hand: vec![] }),
            Ok(Choice::Pass)
        );
        for _ in 0..50 {
            let Ok(Choice::Card(c)) = random(
                &mut rng,
                &Task::Plan {
                    hand: vec![4, 9, 11],
                },
            ) else {
                panic!("sem carta");
            };
            assert!([4, 9, 11].contains(&c));
        }
    }

    #[test]
    fn random_input_stays_inside_the_offered_options() {
        let mut rng = rng_for("g", 1);
        let (mut skipped, mut picked) = (0, 0);
        for _ in 0..500 {
            match random(
                &mut rng,
                &Task::Input {
                    options: 3,
                    can_skip: true,
                },
            ) {
                Ok(Choice::Option(i)) => {
                    assert!(i < 3);
                    picked += 1;
                }
                Ok(Choice::Skip) => skipped += 1,
                other => panic!("{other:?}"),
            }
        }
        // Pula em ~10% das vezes.
        assert!((20..120).contains(&skipped), "{skipped} pulos de 500");
        assert_eq!(skipped + picked, 500);
        // Sem opção, só se pode pular; sem as duas coisas é erro (o bot para em vez de inventar).
        assert_eq!(
            random(
                &mut rng,
                &Task::Input {
                    options: 0,
                    can_skip: true
                }
            ),
            Ok(Choice::Skip)
        );
        assert!(
            random(
                &mut rng,
                &Task::Input {
                    options: 0,
                    can_skip: false
                }
            )
            .is_err()
        );
        // Sem poder pular, sempre escolhe.
        for _ in 0..50 {
            assert!(matches!(
                random(
                    &mut rng,
                    &Task::Input {
                        options: 2,
                        can_skip: false
                    }
                ),
                Ok(Choice::Option(0 | 1))
            ));
        }
    }

    #[test]
    fn random_upgrade_picks_a_card_of_an_offered_pair() {
        let mut rng = rng_for("g", 2);
        let task = Task::Upgrade {
            candidates: vec![(1, vec![[10, 11], [12, 13]]), (3, vec![[40, 41]])],
        };
        for _ in 0..100 {
            let Ok(Choice::Upgrade { hero, card }) = random(&mut rng, &task) else {
                panic!("sem upgrade");
            };
            let ok = match hero {
                1 => [10, 11, 12, 13].contains(&card),
                3 => [40, 41].contains(&card),
                _ => false,
            };
            assert!(ok, "herói {hero} carta {card}");
        }
    }

    /// Os mesmos sorteios do Python: `random.Random(seed)` com a semente de `game_entropy`.
    #[test]
    fn the_stream_is_the_python_one() {
        // python3: r = random.Random(0xa9993e364706816a & (2**63-1) ^ 0)
        //          [r.choice([1,2,3,4,5,6,7]) for _ in range(5)]
        let mut rng = rng_for("abc", 0);
        let hand = [1u16, 2, 3, 4, 5, 6, 7];
        let drawn: Vec<u16> = (0..5).map(|_| rng.choice(&hand)).collect();
        assert_eq!(drawn, PYTHON_CHOICES);
    }

    /// Saída do CPython 3.11 para a conta do teste acima.
    const PYTHON_CHOICES: [u16; 5] = [7, 3, 4, 7, 3];
}
