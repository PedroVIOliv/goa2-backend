//! The bots of a live game: **who must play**, **what the bot chooses** and **how the choice
//! leaves the game task and comes back as a command**. It is the part of the integration that does not touch the game
//! (`docs/pesquisa/servidor-rust.md`, section 6); whoever applies the move is `live/bot_side.rs`.
//!
//! The design, in four sentences:
//!
//! 1. The game task looks at the state (`next_owed`) and, if a bot must play, builds a `Job` with
//!    only what the policy needs (`Task`): the hand, or how many options the request has. Nothing points to
//!    the game, so nothing the bot does can reach it.
//! 2. The `Job` runs on a separate thread (`spawn_blocking`), after taking a slot from the cap on
//!    simultaneous decisions of the **process** (`GOA2_BOT_SEARCHES`). A panic in the policy stays in the
//!    thread (`catch_unwind`) and becomes an error in the answer.
//! 3. The answer (`Answer`) comes back through the game's command queue as an ordinary command
//!    (`Cmd::Bot`), behind any other that was already there.
//! 4. The game task checks whether the answer is still valid (`next_owed` again, equal to the one from when
//!    the `Job` left) before applying it; what is not valid is discarded silently.
//!
//! The `random` is the draw of Python's `RandomAgent`, with the same generator (MT19937, seeded like the
//! Python bot factory: SHA-1 of the game id, the hero's index in the id order), in the same
//! order of draws. The choices are those of the `RandomBot` of the `goa2-bot` crate (B7): a single draw,
//! for training and for the server.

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

// ---- The seed -------------------------------------------------------------------------------------

/// SHA-1 (FIPS 180-4), only to derive the bots' seed like Python (`hashlib.sha1`).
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

/// Python's `game_entropy`: the first 8 bytes of the game id's SHA-1, without the highest bit.
pub fn game_entropy(game_id: &str) -> u64 {
    let digest = sha1(game_id.as_bytes());
    let mut head = [0u8; 8];
    head.copy_from_slice(&digest[..8]);
    u64::from_be_bytes(head) & (u64::MAX >> 1)
}

/// A bot hero's generator: `index` is his position among the bot heroes **in the order of the
/// ids** (Python's `sorted(bot_specs.items())`).
pub fn rng_for(game_id: &str, index: usize) -> PyRandom {
    PyRandom::from_int(u128::from(game_entropy(game_id) ^ index as u64))
}

// ---- Who must play ----------------------------------------------------------------------------------

/// Whose move is next. Two equal `Owed` are the same move: a `Job`'s answer is only valid
/// if the current `Owed` is equal to the one from when it left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owed {
    /// PLANNING: the first bot hero, in table order, who has not yet confirmed a card (or has the
    /// second card open); in the current round and turn.
    Plan { hero: u8, round: u16, turn: u8 },
    /// A request for an answer from `hero` (the first bot that can answer), with the open `request_id`.
    Input { hero: u8, request_id: String },
    /// `UPGRADE_PHASE`: everybody answers; `owner` is the first bot with an upgrade to make, and the draw
    /// chooses the hero and the card among the bots that still owe one.
    Upgrade { owner: u8, request_id: String },
}

impl Owed {
    /// The bot hero whose generator draws this move.
    pub fn hero(&self) -> u8 {
        match self {
            Owed::Plan { hero, .. } | Owed::Input { hero, .. } => *hero,
            Owed::Upgrade { owner, .. } => *owner,
        }
    }
}

/// The heroes that can answer the open request, in table order
/// (`_eligible_hero_ids_for_request`). Empty if nobody can.
fn eligible(game: &Game, st: &State, request: &goa2::engine::Request) -> Vec<u8> {
    match request.player {
        Player::Hero(h) => vec![h],
        Player::Team(team) => game
            .heroes
            .iter()
            .enumerate()
            .filter(|(_, g)| g.team == team)
            .map(|(i, _)| i as u8)
            // In an initiative tie only the tied heroes decide who acts first.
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

/// The next move that is a bot's, or `None` if no bot must play now (it is a
/// human's turn, the game ended, or there is no request nor planning). `bots` are the indices of the bot
/// heroes, in table order. It is Python's `inspect_next_owner`: cheap, drawing nothing.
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
        // Team request: a human teammate has preference over any bot on the team.
        if matches!(request.player, Player::Team(_)) && eligible.iter().any(|h| !bots.contains(h)) {
            return None;
        }
        let hero = eligible.iter().copied().find(|h| bots.contains(h))?;
        return Some(Owed::Input { hero, request_id });
    }
    if st.phase != Phase::Planning {
        return None;
    }
    // The first bot hero (in table order) with the second card open (Emmitt) or who has still
    // not confirmed the first (Python's `_planning_owner`).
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

// ---- What the bot chooses --------------------------------------------------------------------------

/// What the policy needs to know to choose: nothing of the game beyond this.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Task {
    /// PLANNING: the cards in hand, in hand order (empty: the hero passes).
    Plan { hand: Vec<CardId> },
    /// A request: how many options it has and whether it can be skipped.
    Input { options: usize, can_skip: bool },
    /// `UPGRADE_PHASE`: per bot hero who still owes an upgrade, the pairs of cards offered.
    Upgrade {
        candidates: Vec<(u8, Vec<[CardId; 2]>)>,
    },
}

/// The choice. The options go by position: whoever applies them translates them into what the client would have sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Card(CardId),
    Pass,
    /// The "I'm done" of the two-card hero (Emmitt) who plays only one.
    Finish,
    /// The position of the chosen option in `Request::options`.
    Option(usize),
    Skip,
    Upgrade {
        hero: u8,
        card: CardId,
    },
}

/// The `Task` of a move, read from the current state. `None` if the state does not have what the move asks for.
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

/// The seed of a hero's fallback agent (`fallback_agent_for_hero`): `game_entropy` xor the first 8
/// bytes of the hero id's SHA-1, without the highest bit.
pub fn fallback_seed(game_id: &str, hero_id: &str) -> u64 {
    let digest = sha1(hero_id.as_bytes());
    let mut head = [0u8; 8];
    head.copy_from_slice(&digest[..8]);
    game_entropy(game_id) ^ (u64::from_be_bytes(head) & (u64::MAX >> 1))
}

/// `owned_hero_ids` of a move: the bot heroes that can answer the open request, in table
/// order (`frozenset(hid for hid in eligible if hid in agents)`; in the upgrade, only those that still
/// owe one). Empty for planning, which has no request.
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

/// A bot's policy: draws (or computes) the choice of a `Task`. Runs outside the game
/// task and may fail with the reason text; the tests swap it for one that panics.
pub type Policy = fn(&mut PyRandom, &Task) -> Result<Choice, String>;

/// `RandomAgent`: the draw is that of `goa2-bot`'s `RandomBot` (`pick_card`, `pick_option` and
/// `pick_upgrade`, the same choices the training bot driver uses); here only the
/// `Task`, which carries the hand and the number of options, is translated for them, and the answer into the `Choice`.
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

// ---- The trip: Job, Answer and the thread --------------------------------------------------------

/// A move to decide outside the game.
pub struct Job {
    /// Which `Job` this is (the answer is only valid for the last one that left).
    pub ticket: u64,
    /// At which lap of the game it left (the rewind swaps it).
    pub epoch: u64,
    pub owed: Owed,
    pub task: Task,
    /// The generator's position among the bot heroes; comes back in the answer.
    pub slot: usize,
    pub rng: Box<PyRandom>,
    pub policy: Policy,
    /// The hero is `heuristic` or `ismcts`: the agent, the game and the state copy. The draw
    /// (`rng`, `policy`) only counts when it is `None`.
    pub play: Option<Play>,
}

/// A `Job`'s answer, which comes back as `Cmd::Bot`.
pub struct Answer {
    pub ticket: u64,
    pub epoch: u64,
    pub owed: Owed,
    pub slot: usize,
    /// The generator back; `None` if the thread was lost (or the hero is not a draw one).
    pub rng: Option<Box<PyRandom>>,
    /// The agent back (`heuristic`, `ismcts`); `None` if the thread was lost.
    pub brain: Option<Box<Brain>>,
    /// The hero's fallback agent, if it was already born.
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

/// The cap on bot decisions at the same time, across the whole process.
pub fn permits(searches: usize) -> Arc<Semaphore> {
    Arc::new(Semaphore::new(searches.max(1)))
}

/// Sends the `Job` out: waits for a slot, decides on a worker thread and returns the result
/// through the game's queue. The task here is small and ends by itself; if the game no longer exists
/// (`back` does not open), the answer is discarded.
pub fn dispatch(permits: Arc<Semaphore>, back: mpsc::WeakSender<Cmd>, mut job: Job) {
    tokio::spawn(async move {
        let (ticket, epoch, owed, slot) = (job.ticket, job.epoch, job.owed.clone(), job.slot);
        // A game that no longer exists does not need the decision.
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
                    // The slot comes back when the decision ends, with or without a panic.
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
        // sha1("abc") = a9993e36 4706816a ...: the first byte has the high bit set.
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
                panic!("no card");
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
        // Skips about 10% of the time.
        assert!((20..120).contains(&skipped), "{skipped} skips of 500");
        assert_eq!(skipped + picked, 500);
        // Without an option, one can only skip; without both it is an error (the bot stops instead of making something up).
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
        // Unable to skip, it always chooses.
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
                panic!("no upgrade");
            };
            let ok = match hero {
                1 => [10, 11, 12, 13].contains(&card),
                3 => [40, 41].contains(&card),
                _ => false,
            };
            assert!(ok, "hero {hero} card {card}");
        }
    }

    /// The same draws as Python: `random.Random(seed)` with the `game_entropy` seed.
    #[test]
    fn the_stream_is_the_python_one() {
        // python3: r = random.Random(0xa9993e364706816a & (2**63-1) ^ 0)
        //          [r.choice([1,2,3,4,5,6,7]) for _ in range(5)]
        let mut rng = rng_for("abc", 0);
        let hand = [1u16, 2, 3, 4, 5, 6, 7];
        let drawn: Vec<u16> = (0..5).map(|_| rng.choice(&hand)).collect();
        assert_eq!(drawn, PYTHON_CHOICES);
    }

    /// CPython 3.11's output for the computation in the test above.
    const PYTHON_CHOICES: [u16; 5] = [7, 3, 4, 7, 3];
}
