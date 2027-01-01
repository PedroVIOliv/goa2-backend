//! The drafts in memory (`server/draft_registry.py`): which exist, which token opens which
//! draft, and each one's WebSocket connections. **The rules are in `draft.rs`**; here stay only
//! ownership (tokens, host, spectator), the cap, validity and sending.
//!
//! **Caps** (Python has none: a draft never left memory):
//! - `GOA2_MAX_DRAFTS` (default 64; `0` turns off): at the cap, the oldest draft leaves so the new one
//!   fits; its tokens stop being valid and its sockets close with 4004;
//! - `GOA2_DRAFT_TTL_HOURS` (default 24; `0` turns off): a draft is valid for 24 h since creation. Once past,
//!   it is as if it did not exist (access removes it on the spot; the periodic cleanup removes those nobody
//!   has opened since);
//! - sockets: 1 per player token (the new one drops the old, 4002) and `GOA2_MAX_SPECTATORS` for
//!   those who only watch (the same as the game's).
//!
//! **A single lock.** The whole state lives behind a short `Mutex`, never held across an
//! `await`: each operation checks, changes, sends the messages (`try_send` on the outgoing queues, which
//! never wait) and releases. This way the messages of two changes arrive in the order they
//! happened. A full outgoing queue is a lagging client: the socket closes with 1013 and the return receives the
//! whole state, as in the game.

use crate::config::{Cap, Config};
use crate::draft::{Draft, DraftError, Fault, NewDraft, Player, Status};
use crate::ids;
use crate::live::Out;
use bytes::Bytes;
use goa2::domain::board::Team;
use goa2::domain::state::GameType;
use goa2::engine::clock::TimeControl;
use goa2::py::PyRandom;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::mpsc;

/// Whose a token is: a player's (`p1`, `p2`...) or the draft's spectator.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Who {
    Player(String),
    Spectator,
}

struct Conn {
    id: u64,
    token: String,
    who: Who,
    tx: mpsc::Sender<Out>,
}

/// `ManagedDraft`.
struct Managed {
    draft: Draft,
    host_token: String,
    spectator_token: String,
    /// `(player_id, token)`; the host is `p1`.
    player_tokens: Vec<(String, String)>,
    /// The token of each player's created game (only after the game is created).
    player_game_tokens: HashMap<String, String>,
    game_spectator_token: Option<String>,
    conns: Vec<Conn>,
    /// The changes that may create the game (`start`, `action`, `claim`) run one at a time: the one that
    /// creates it must finish before the next, which then finds the draft complete (Python's `md.lock`).
    gate: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Default)]
struct Inner {
    drafts: HashMap<String, Managed>,
    /// token -> (draft, whose).
    tokens: HashMap<String, (String, Who)>,
}

/// Who speaks: what the token says (`DraftContext`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub draft_id: String,
    /// Empty for the spectator.
    pub player_id: String,
    pub spectator: bool,
    pub host: bool,
}

impl Identity {
    fn who(&self) -> Who {
        if self.spectator {
            Who::Spectator
        } else {
            Who::Player(self.player_id.clone())
        }
    }
}

/// What `POST /drafts` returns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Created {
    pub draft_id: String,
    pub player_token: String,
    pub spectator_token: String,
}

/// Why a draft was not born.
#[derive(Debug, PartialEq, Eq)]
pub enum CreateFault {
    Draft(DraftError),
    /// No system randomness for the tokens (500).
    Internal(String),
}

/// Why a new connection did not get in.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ConnectFault {
    /// Missing or unknown token (4001).
    InvalidToken,
    /// Token of another draft (4003).
    TokenMismatch,
    /// Too many spectators (1013).
    TooManySpectators,
}

/// What is left to do after a change completed the heroes: create the game.
#[derive(Clone, Debug)]
pub struct GamePlan {
    pub map_name: String,
    pub red: Vec<String>,
    pub blue: Vec<String>,
    pub game_type: GameType,
    pub cheats: bool,
    pub time_control: Option<TimeControl>,
    pub tie_breaker: Option<Team>,
    /// `(hero, player name)`, of whoever chose.
    pub player_names: Vec<(String, String)>,
    /// `(player id in the draft, hero)`.
    pub claims: Vec<(String, String)>,
    /// A dealt mode has no `claim` to send again if the game is not created (the server is full): the
    /// draft as it was before the last change, to `restore`.
    pub undo: Option<Box<Draft>>,
}

/// The result of a change that may complete the heroes.
pub enum Advance {
    /// Heroes are missing: the view of whoever asked.
    Done(String),
    /// Everybody has a hero: the server creates the game and calls `complete`.
    Create(Box<GamePlan>),
}

pub struct Drafts {
    inner: Mutex<Inner>,
    max_drafts: Cap,
    ttl: Option<Duration>,
    max_spectators: Cap,
    test_seed: Option<u128>,
}

fn not_found(draft_id: &str) -> DraftError {
    DraftError::new(Fault::NotFound, format!("Draft '{draft_id}' not found"))
}

/// A draft's message for whoever `who` is (`draft_view_payload`). With `kind`, it is the WebSocket's
/// `STATE_UPDATE`; without it, the REST body (`DraftViewResponse`): `draft`, `you`, `game_id`,
/// `game_token`.
fn compose(m: &Managed, who: &Who, kind: bool) -> String {
    let (me, you, game_token) = match who {
        Who::Spectator => (None, Value::Null, m.game_spectator_token.as_deref()),
        Who::Player(id) => (
            Some(id.as_str()),
            m.draft.player(id).map_or(Value::Null, Player::to_json),
            m.player_game_tokens.get(id).map(String::as_str),
        ),
    };
    format!(
        r#"{{{}"draft":{},"you":{you},"game_id":{},"game_token":{}}}"#,
        if kind {
            r#""type":"STATE_UPDATE","#
        } else {
            ""
        },
        m.draft.view_json(me),
        serde_json::json!(m.draft.game_id),
        serde_json::json!(game_token),
    )
}

/// `broadcast_draft`: each one's `STATE_UPDATE` to all the draft's sockets. The same message
/// goes to all the spectators. Whoever cannot keep up (full queue or a socket that already left) is removed from the
/// list; without the queue, its task closes the socket.
fn broadcast(m: &mut Managed) {
    if m.conns.is_empty() {
        return;
    }
    let spectators = Bytes::from(compose(m, &Who::Spectator, true));
    let sends: Vec<Out> = m
        .conns
        .iter()
        .map(|c| match &c.who {
            Who::Spectator => Out::Text(spectators.clone()),
            who => Out::Text(Bytes::from(compose(m, who, true))),
        })
        .collect();
    let mut sends = sends.into_iter();
    m.conns
        .retain(|c| sends.next().is_some_and(|out| c.tx.try_send(out).is_ok()));
}

impl Drafts {
    pub fn new(config: &Config) -> Drafts {
        Drafts {
            inner: Mutex::new(Inner::default()),
            max_drafts: config.max_drafts,
            ttl: config.draft_ttl,
            max_spectators: config.max_spectators,
            test_seed: config.test_draft_seed,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // What stayed inside the lock is only a map: another task's panic does not spoil it.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A request's draw: `random.Random()` in Python. With `GOA2_TEST_DRAFT_SEED` it is
    /// always the same (only so the probe can repeat what Python drew).
    pub fn rng(&self) -> PyRandom {
        let seed = self.test_seed.unwrap_or_else(|| {
            ids::random_u128().unwrap_or_else(|_| {
                // Without `/dev/urandom` the teams' draw is not a secret: the time is enough.
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos())
            })
        });
        PyRandom::from_int(seed)
    }

    fn expired(&self, m: &Managed, now: f64) -> bool {
        self.ttl
            .is_some_and(|ttl| now - m.draft.created_at >= ttl.as_secs_f64())
    }

    /// Removes the draft: the tokens stop being valid and the sockets close with 4004.
    fn drop_draft(inner: &mut Inner, draft_id: &str) {
        let Some(m) = inner.drafts.remove(draft_id) else {
            return;
        };
        inner.tokens.remove(&m.host_token);
        inner.tokens.remove(&m.spectator_token);
        for (_, token) in &m.player_tokens {
            inner.tokens.remove(token);
        }
        for c in &m.conns {
            let _ = c.tx.try_send(Out::Close(4004, "Draft not found"));
        }
    }

    /// The live draft (an expired one is removed on the spot and counts as nonexistent).
    fn live<'a>(&self, inner: &'a mut Inner, draft_id: &str, now: f64) -> Option<&'a mut Managed> {
        if self.expired(inner.drafts.get(draft_id)?, now) {
            Self::drop_draft(inner, draft_id);
            return None;
        }
        inner.drafts.get_mut(draft_id)
    }

    /// Removes the expired. The periodic cleanup calls it; returns how many left.
    pub fn sweep(&self, now: f64) -> usize {
        let mut inner = self.lock();
        self.purge(&mut inner, now)
    }

    fn purge(&self, inner: &mut Inner, now: f64) -> usize {
        let old: Vec<String> = inner
            .drafts
            .iter()
            .filter(|(_, m)| self.expired(m, now))
            .map(|(id, _)| id.clone())
            .collect();
        for id in &old {
            Self::drop_draft(inner, id);
        }
        old.len()
    }

    /// How many drafts are in memory.
    pub fn len(&self) -> usize {
        self.lock().drafts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// `POST /drafts`. At the cap, the oldest leaves.
    pub fn create(&self, spec: NewDraft, now: f64) -> Result<Created, CreateFault> {
        let token = || ids::uuid4().map(ids::hex).map_err(|e| e.to_string());
        let (host_token, spectator_token) = (
            token().map_err(CreateFault::Internal)?,
            token().map_err(CreateFault::Internal)?,
        );
        let mut inner = self.lock();
        self.purge(&mut inner, now);
        // The first 12 digits of a uuid4; the chance of a repeat is negligible, but nobody's
        // draft is overwritten.
        let mut draft_id = String::new();
        for _ in 0..8 {
            let id = ids::hex(ids::uuid4().map_err(|e| CreateFault::Internal(e.to_string()))?);
            if !inner.drafts.contains_key(&id[..12]) {
                draft_id = id[..12].to_string();
                break;
            }
        }
        if draft_id.is_empty() {
            return Err(CreateFault::Internal("no free draft id".into()));
        }
        let draft = Draft::new(draft_id.clone(), now, spec).map_err(CreateFault::Draft)?;
        if let Some(max) = self.max_drafts {
            while inner.drafts.len() >= max {
                let oldest = inner
                    .drafts
                    .iter()
                    .min_by(|a, b| a.1.draft.created_at.total_cmp(&b.1.draft.created_at))
                    .map(|(id, _)| id.clone());
                match oldest {
                    Some(id) => Self::drop_draft(&mut inner, &id),
                    None => break,
                }
            }
        }
        // The host is always `p1`.
        inner.tokens.insert(
            host_token.clone(),
            (draft_id.clone(), Who::Player("p1".into())),
        );
        inner
            .tokens
            .insert(spectator_token.clone(), (draft_id.clone(), Who::Spectator));
        inner.drafts.insert(
            draft_id.clone(),
            Managed {
                draft,
                host_token: host_token.clone(),
                spectator_token: spectator_token.clone(),
                player_tokens: vec![("p1".into(), host_token.clone())],
                player_game_tokens: HashMap::new(),
                game_spectator_token: None,
                conns: Vec::new(),
                gate: Arc::new(tokio::sync::Mutex::new(())),
            },
        );
        Ok(Created {
            draft_id,
            player_token: host_token,
            spectator_token,
        })
    }

    /// `registry.resolve_token`: which draft and whose the token is (`None` if it is no longer valid).
    pub fn resolve(&self, token: &str, now: f64) -> Option<Identity> {
        let mut inner = self.lock();
        let (draft_id, who) = inner.tokens.get(token)?.clone();
        let m = self.live(&mut inner, &draft_id, now)?;
        Some(Identity {
            host: m.host_token == token,
            player_id: match &who {
                Who::Player(id) => id.clone(),
                Who::Spectator => String::new(),
            },
            spectator: who == Who::Spectator,
            draft_id,
        })
    }

    /// `GET /drafts/{id}`: the view of whoever asks.
    pub fn view(&self, id: &Identity, now: f64) -> Result<String, DraftError> {
        let mut inner = self.lock();
        let m = self
            .live(&mut inner, &id.draft_id, now)
            .ok_or_else(|| not_found(&id.draft_id))?;
        Ok(compose(m, &id.who(), false))
    }

    /// The `STATE_UPDATE` of whoever asks (the WebSocket's `GET_VIEW`).
    pub fn state_message(&self, id: &Identity, now: f64) -> Result<String, DraftError> {
        let mut inner = self.lock();
        let m = self
            .live(&mut inner, &id.draft_id, now)
            .ok_or_else(|| not_found(&id.draft_id))?;
        Ok(compose(m, &id.who(), true))
    }

    /// A change to draft `id`: runs `change`, and if it succeeded sends the `STATE_UPDATE` to
    /// all the sockets and returns the view of whoever asked. If it refused, nothing changes or goes out.
    pub fn act(
        &self,
        id: &Identity,
        now: f64,
        change: impl FnOnce(&mut Draft) -> Result<(), DraftError>,
    ) -> Result<String, DraftError> {
        let mut inner = self.lock();
        let m = self
            .live(&mut inner, &id.draft_id, now)
            .ok_or_else(|| not_found(&id.draft_id))?;
        change(&mut m.draft)?;
        broadcast(m);
        Ok(compose(m, &id.who(), false))
    }

    /// `POST /drafts/{id}/join`: `(player_id, token)` of the new player.
    pub fn join(
        &self,
        draft_id: &str,
        display_name: String,
        now: f64,
    ) -> Result<(String, String), JoinFault> {
        let token = ids::uuid4()
            .map(ids::hex)
            .map_err(|e| JoinFault::Internal(e.to_string()))?;
        let mut inner = self.lock();
        let m = self
            .live(&mut inner, draft_id, now)
            .ok_or_else(|| JoinFault::Draft(not_found(draft_id)))?;
        let player_id = m
            .draft
            .join(display_name)
            .map_err(JoinFault::Draft)?
            .id
            .clone();
        m.player_tokens.push((player_id.clone(), token.clone()));
        broadcast(m);
        inner.tokens.insert(
            token.clone(),
            (draft_id.to_string(), Who::Player(player_id.clone())),
        );
        Ok((player_id, token))
    }

    /// The lock that serializes the draft's changes that may create the game.
    pub fn gate(
        &self,
        draft_id: &str,
        now: f64,
    ) -> Result<Arc<tokio::sync::Mutex<()>>, DraftError> {
        let mut inner = self.lock();
        self.live(&mut inner, draft_id, now)
            .map(|m| Arc::clone(&m.gate))
            .ok_or_else(|| not_found(draft_id))
    }

    /// `act` for a change that may leave every player with a hero, then what is left to create the game
    /// (`_maybe_create_game`). In that case the sockets are only warned when the game already exists
    /// (`complete`): Python also sends a single message, at the end.
    pub fn advance(
        &self,
        id: &Identity,
        now: f64,
        change: impl FnOnce(&mut Draft) -> Result<(), DraftError>,
    ) -> Result<Advance, DraftError> {
        let mut inner = self.lock();
        let m = self
            .live(&mut inner, &id.draft_id, now)
            .ok_or_else(|| not_found(&id.draft_id))?;
        let undo = m.draft.mode.is_dealt().then(|| Box::new(m.draft.clone()));
        change(&mut m.draft)?;
        if !m.draft.is_ready_to_create_game() {
            broadcast(m);
            return Ok(Advance::Done(compose(m, &id.who(), false)));
        }
        let d = &m.draft;
        let (red, blue) = d.team_hero_lists();
        let claims: Vec<(String, String)> = d
            .players
            .iter()
            .filter_map(|p| Some((p.id.clone(), p.claimed_hero.clone()?)))
            .collect();
        Ok(Advance::Create(Box::new(GamePlan {
            map_name: d.map_name.clone(),
            red,
            blue,
            game_type: d.game_type,
            cheats: d.cheats,
            time_control: d.time_control.clone(),
            tie_breaker: d.first_team,
            player_names: d
                .players
                .iter()
                .filter_map(|p| Some((p.claimed_hero.clone()?, p.display_name.clone())))
                .collect(),
            claims,
            undo,
        })))
    }

    /// The game of an `advance` was not created: the draft goes back to what it was (nobody was told).
    pub fn restore(&self, draft_id: &str, draft: Draft) {
        if let Some(m) = self.lock().drafts.get_mut(draft_id) {
            m.draft = draft;
        }
    }

    /// The game exists: the draft is complete, each player receives its token and all the
    /// sockets are warned. `player_game_tokens` is `(player id in the draft, token)`.
    pub fn complete(
        &self,
        id: &Identity,
        game_id: &str,
        game_spectator_token: &str,
        player_game_tokens: Vec<(String, String)>,
        now: f64,
    ) -> Result<String, DraftError> {
        let mut inner = self.lock();
        let m = self
            .live(&mut inner, &id.draft_id, now)
            .ok_or_else(|| not_found(&id.draft_id))?;
        m.player_game_tokens = player_game_tokens.into_iter().collect();
        m.game_spectator_token = Some(game_spectator_token.to_string());
        m.draft.game_id = Some(game_id.to_string());
        m.draft.status = Status::Complete;
        broadcast(m);
        Ok(compose(m, &id.who(), false))
    }

    /// A new socket, already with the first `STATE_UPDATE` in its queue. A new socket of the same player
    /// token drops the old one (4002).
    pub fn connect(
        &self,
        draft_id: &str,
        token: &str,
        conn: u64,
        tx: mpsc::Sender<Out>,
        now: f64,
    ) -> Result<Identity, ConnectFault> {
        let mut inner = self.lock();
        let Some((owner, who)) = inner.tokens.get(token).cloned() else {
            return Err(ConnectFault::InvalidToken);
        };
        if owner != draft_id {
            return Err(ConnectFault::TokenMismatch);
        }
        let max_spectators = self.max_spectators;
        let m = self
            .live(&mut inner, draft_id, now)
            // Expired or out for lack of room: already gone with its tokens.
            .ok_or(ConnectFault::InvalidToken)?;
        match &who {
            Who::Player(_) => m.conns.retain(|c| {
                let same = c.token == token;
                if same {
                    let _ =
                        c.tx.try_send(Out::Close(4002, "Connection superseded by a newer session"));
                }
                !same
            }),
            Who::Spectator => {
                let watching = m.conns.iter().filter(|c| c.who == Who::Spectator).count();
                if max_spectators.is_some_and(|max| watching >= max) {
                    return Err(ConnectFault::TooManySpectators);
                }
            }
        }
        let identity = Identity {
            draft_id: draft_id.to_string(),
            player_id: match &who {
                Who::Player(id) => id.clone(),
                Who::Spectator => String::new(),
            },
            spectator: who == Who::Spectator,
            host: m.host_token == token,
        };
        let first = compose(m, &who, true);
        // A new queue is empty: the first message always fits.
        let _ = tx.try_send(Out::Text(Bytes::from(first)));
        m.conns.push(Conn {
            id: conn,
            token: token.to_string(),
            who,
            tx,
        });
        Ok(identity)
    }

    /// The socket left. If a newer one of the same token already took the place, that one stays.
    pub fn disconnect(&self, draft_id: &str, conn: u64) {
        if let Some(m) = self.lock().drafts.get_mut(draft_id) {
            m.conns.retain(|c| c.id != conn);
        }
    }
}

/// Why the `join` did not get in.
#[derive(Debug, PartialEq, Eq)]
pub enum JoinFault {
    Draft(DraftError),
    Internal(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::draft::Mode;

    fn spec(mode: Mode) -> NewDraft {
        NewDraft {
            host_name: "Ana".into(),
            map_name: "forgotten_island".into(),
            game_type: GameType::Long,
            mode,
            cheats: false,
            max_hero_stars: 4,
            time_control: None,
        }
    }

    fn drafts(max: Cap, ttl_secs: Option<u64>) -> Drafts {
        Drafts::new(&Config {
            max_drafts: max,
            draft_ttl: ttl_secs.map(Duration::from_secs),
            ..Config::default()
        })
    }

    #[test]
    fn at_the_ceiling_the_oldest_draft_leaves_and_its_tokens_stop_working() {
        let reg = drafts(Some(2), None);
        let a = reg.create(spec(Mode::SimpleDraft), 100.0).unwrap();
        let b = reg.create(spec(Mode::SimpleDraft), 200.0).unwrap();
        let (tx, mut rx) = mpsc::channel(8);
        reg.connect(&a.draft_id, &a.player_token, 1, tx, 250.0)
            .unwrap();
        assert!(matches!(rx.try_recv(), Ok(Out::Text(_))));
        assert_eq!(reg.len(), 2);
        let c = reg.create(spec(Mode::Chaos), 300.0).unwrap();
        assert_eq!(reg.len(), 2, "never goes past the cap");
        assert!(reg.resolve(&a.player_token, 300.0).is_none());
        assert!(reg.resolve(&a.spectator_token, 300.0).is_none());
        assert!(reg.resolve(&b.player_token, 300.0).is_some());
        assert!(reg.resolve(&c.player_token, 300.0).is_some());
        // The socket of the one who left receives the close 4004.
        assert!(matches!(rx.try_recv(), Ok(Out::Close(4004, _))));
        assert_eq!(
            reg.lock().tokens.len(),
            4,
            "the tokens of the one that left too"
        );
    }

    #[test]
    fn a_draft_is_valid_for_the_ttl_and_the_sweep_frees_the_expired_ones() {
        let reg = drafts(None, Some(3600));
        let a = reg.create(spec(Mode::SimpleDraft), 1000.0).unwrap();
        let b = reg.create(spec(Mode::SimpleDraft), 2000.0).unwrap();
        assert!(reg.resolve(&a.player_token, 1000.0 + 3599.0).is_some());
        assert!(reg.resolve(&a.player_token, 1000.0 + 3600.0).is_none());
        assert_eq!(reg.len(), 1, "access to an expired one removes it");
        // Nobody opened `b`: only the cleanup removes it.
        assert_eq!(reg.sweep(2000.0 + 3600.0), 1);
        assert!(reg.is_empty());
        assert!(reg.lock().tokens.is_empty());
        let gone = Identity {
            draft_id: b.draft_id.clone(),
            player_id: "p1".into(),
            spectator: false,
            host: true,
        };
        assert_eq!(
            reg.view(&gone, 2000.0).unwrap_err().message,
            format!("Draft '{}' not found", b.draft_id)
        );
    }

    #[test]
    fn with_both_ceilings_off_nothing_is_dropped() {
        let reg = drafts(None, None);
        for i in 0..100 {
            reg.create(spec(Mode::SimpleDraft), f64::from(i)).unwrap();
        }
        assert_eq!(reg.sweep(1.0e12), 0);
        assert_eq!(reg.len(), 100);
    }

    #[test]
    fn a_new_socket_of_the_same_token_replaces_the_old_one_and_spectators_have_a_ceiling() {
        let reg = Drafts::new(&Config {
            max_spectators: Some(1),
            ..Config::default()
        });
        let c = reg.create(spec(Mode::SimpleDraft), 1.0).unwrap();
        let (old_tx, mut old) = mpsc::channel(8);
        let (new_tx, mut new) = mpsc::channel(8);
        reg.connect(&c.draft_id, &c.player_token, 1, old_tx, 2.0)
            .unwrap();
        reg.connect(&c.draft_id, &c.player_token, 2, new_tx, 2.0)
            .unwrap();
        assert!(matches!(old.try_recv(), Ok(Out::Text(_))));
        assert!(matches!(old.try_recv(), Ok(Out::Close(4002, _))));
        assert!(matches!(new.try_recv(), Ok(Out::Text(_))));
        // The end of the old socket does not remove the new one.
        reg.disconnect(&c.draft_id, 1);
        let (_, token) = reg.join(&c.draft_id, "Bia".into(), 3.0).unwrap();
        assert!(
            matches!(new.try_recv(), Ok(Out::Text(t)) if String::from_utf8_lossy(&t).contains("Bia"))
        );
        let (s1, _r1) = mpsc::channel(8);
        let (s2, _r2) = mpsc::channel(8);
        assert!(
            reg.connect(&c.draft_id, &c.spectator_token, 3, s1, 4.0)
                .is_ok()
        );
        assert_eq!(
            reg.connect(&c.draft_id, &c.spectator_token, 4, s2, 4.0)
                .unwrap_err(),
            ConnectFault::TooManySpectators
        );
        let (x, _rx) = mpsc::channel(8);
        assert_eq!(
            reg.connect(&c.draft_id, "zzz", 5, x.clone(), 4.0)
                .unwrap_err(),
            ConnectFault::InvalidToken
        );
        assert_eq!(
            reg.connect("other", &token, 5, x, 4.0).unwrap_err(),
            ConnectFault::TokenMismatch
        );
    }

    #[test]
    fn a_slow_socket_is_dropped_from_the_list_and_the_others_keep_receiving() {
        let reg = drafts(None, None);
        let c = reg.create(spec(Mode::SimpleDraft), 1.0).unwrap();
        let host = reg.resolve(&c.player_token, 1.0).unwrap();
        let (slow_tx, mut slow) = mpsc::channel(1);
        let (fast_tx, mut fast) = mpsc::channel(8);
        reg.connect(&c.draft_id, &c.player_token, 1, slow_tx, 1.0)
            .unwrap();
        reg.connect(&c.draft_id, &c.spectator_token, 2, fast_tx, 1.0)
            .unwrap();
        // The queue of 1 already has the first message: the next does not fit.
        reg.act(&host, 1.0, |d| d.set_team("p1", Team::Red))
            .unwrap();
        assert!(matches!(slow.try_recv(), Ok(Out::Text(_))));
        assert!(matches!(
            slow.try_recv(),
            Err(mpsc::error::TryRecvError::Disconnected)
        ));
        assert!(matches!(fast.try_recv(), Ok(Out::Text(_))));
        assert!(matches!(fast.try_recv(), Ok(Out::Text(_))));
        reg.act(&host, 1.0, |d| d.leave_team("p1")).unwrap();
        assert!(matches!(fast.try_recv(), Ok(Out::Text(_))));
    }

    #[test]
    fn a_refused_change_sends_nothing_and_a_view_has_the_fields_of_the_python_model() {
        let reg = drafts(None, None);
        let c = reg.create(spec(Mode::SimpleDraft), 1.0).unwrap();
        let host = reg.resolve(&c.player_token, 1.0).unwrap();
        let (tx, mut rx) = mpsc::channel(8);
        reg.connect(&c.draft_id, &c.player_token, 1, tx, 1.0)
            .unwrap();
        let first = match rx.try_recv() {
            Ok(Out::Text(t)) => String::from_utf8(t.to_vec()).unwrap(),
            other => panic!("{other:?}"),
        };
        assert!(first.starts_with(r#"{"type":"STATE_UPDATE","draft":{"draft_id":""#));
        assert!(first.ends_with(r#""you":{"id":"p1","display_name":"Ana","team":null,"is_host":true,"is_captain":false,"claimed_hero":null},"game_id":null,"game_token":null}"#));
        let refused = reg.act(&host, 1.0, |d| d.set_captain("p1")).unwrap_err();
        assert_eq!(refused.message, "Player must be on a team to be captain");
        assert!(rx.try_recv().is_err());
        let rest = reg.view(&host, 1.0).unwrap();
        assert!(rest.starts_with(r#"{"draft":{"#), "{rest}");
        let spectator = reg.resolve(&c.spectator_token, 1.0).unwrap();
        assert!(reg.view(&spectator, 1.0).unwrap().contains(r#""you":null"#));
    }
}
