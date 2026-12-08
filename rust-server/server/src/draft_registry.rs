//! Os rascunhos de draft na memória (`server/draft_registry.py`): quem existe, que token abre que
//! rascunho, e as conexões do WebSocket de cada um. **As regras são de `draft.rs`**; aqui ficam só
//! a posse (tokens, anfitrião, espectador), o teto, a validade e o envio.
//!
//! **Tetos** (o Python não tem nenhum: um rascunho nunca saía da memória):
//! - `GOA2_MAX_DRAFTS` (padrão 64; `0` desliga): no teto, o rascunho mais velho sai para o novo
//!   caber; os tokens dele deixam de valer e os sockets dele fecham com 4004;
//! - `GOA2_DRAFT_TTL_HOURS` (padrão 24; `0` desliga): um rascunho vale 24 h desde a criação. Passou,
//!   é como se não existisse (o acesso o tira na hora; a limpeza periódica tira os que ninguém
//!   mais abriu);
//! - sockets: 1 por token de jogador (o novo derruba o velho, 4002) e `GOA2_MAX_SPECTATORS` para
//!   quem só assiste (os mesmos da partida).
//!
//! **Uma trava só.** O estado inteiro mora atrás de um `Mutex` curto, nunca segurado durante um
//! `await`: cada operação confere, muda, manda as mensagens (`try_send` nas filas de saída, que
//! nunca esperam) e solta. Assim as mensagens de duas mudanças chegam na ordem em que elas
//! aconteceram. Fila de saída cheia é cliente atrasado: o socket fecha com 1013 e a volta recebe o
//! estado inteiro, como na partida.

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

/// De quem é um token: de um jogador (`p1`, `p2`...) ou do espectador do rascunho.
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
    /// `(player_id, token)`; o anfitrião é o `p1`.
    player_tokens: Vec<(String, String)>,
    /// O token da partida criada de cada jogador (só depois do último `claim`).
    player_game_tokens: HashMap<String, String>,
    game_spectator_token: Option<String>,
    conns: Vec<Conn>,
    /// Os `claim` correm um de cada vez: o que cria a partida tem de acabar antes do seguinte, que
    /// então acha o rascunho completo (o `md.lock` do Python).
    claim_gate: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Default)]
struct Inner {
    drafts: HashMap<String, Managed>,
    /// token → (rascunho, de quem).
    tokens: HashMap<String, (String, Who)>,
}

/// Quem fala: o que o token diz (`DraftContext`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub draft_id: String,
    /// Vazio para o espectador.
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

/// O que o `POST /drafts` devolve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Created {
    pub draft_id: String,
    pub player_token: String,
    pub spectator_token: String,
}

/// Por que um rascunho não nasceu.
#[derive(Debug, PartialEq, Eq)]
pub enum CreateFault {
    Draft(DraftError),
    /// Sem aleatório do sistema para os tokens (500).
    Internal(String),
}

/// Por que uma conexão nova não entrou.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ConnectFault {
    /// Token ausente ou desconhecido (4001).
    InvalidToken,
    /// Token de outro rascunho (4003).
    TokenMismatch,
    /// Espectadores demais (1013).
    TooManySpectators,
}

/// O que falta fazer depois que o último `claim` completou os heróis: criar a partida.
#[derive(Clone, Debug)]
pub struct GamePlan {
    pub map_name: String,
    pub red: Vec<String>,
    pub blue: Vec<String>,
    pub game_type: GameType,
    pub cheats: bool,
    pub time_control: Option<TimeControl>,
    pub tie_breaker: Option<Team>,
    /// `(herói, nome do jogador)`, de quem escolheu.
    pub player_names: Vec<(String, String)>,
    /// `(id do jogador no rascunho, herói)`.
    pub claims: Vec<(String, String)>,
}

/// O resultado de um `claim`.
pub enum ClaimStep {
    /// Faltam jogadores: a visão de quem pediu.
    Done(String),
    /// Todos escolheram: o servidor cria a partida e chama `complete`.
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

/// A mensagem de um rascunho para quem é `who`. Com `kind`, é a `STATE_UPDATE` do WebSocket; sem
/// ele, o corpo do REST (`DraftViewResponse`): `draft`, `you`, `game_id`, `game_token`.
fn compose(m: &Managed, draft_text: &str, who: &Who, kind: bool) -> String {
    let (you, game_token) = match who {
        Who::Spectator => (Value::Null, m.game_spectator_token.as_deref()),
        Who::Player(id) => (
            m.draft.player(id).map_or(Value::Null, Player::to_json),
            m.player_game_tokens.get(id).map(String::as_str),
        ),
    };
    format!(
        r#"{{{}"draft":{draft_text},"you":{you},"game_id":{},"game_token":{}}}"#,
        if kind {
            r#""type":"STATE_UPDATE","#
        } else {
            ""
        },
        serde_json::json!(m.draft.game_id),
        serde_json::json!(game_token),
    )
}

fn draft_text(m: &Managed) -> String {
    serde_json::to_string(&m.draft.to_json()).unwrap_or_default()
}

/// `broadcast_draft`: a `STATE_UPDATE` de cada um a todos os sockets do rascunho. A mesma mensagem
/// vai a todos os espectadores. Quem não aguenta (fila cheia ou socket que já saiu) é tirado da
/// lista; sem a fila, a tarefa dele fecha o socket.
fn broadcast(m: &mut Managed) {
    if m.conns.is_empty() {
        return;
    }
    let text = draft_text(m);
    let spectators = Bytes::from(compose(m, &text, &Who::Spectator, true));
    let sends: Vec<Out> = m
        .conns
        .iter()
        .map(|c| match &c.who {
            Who::Spectator => Out::Text(spectators.clone()),
            who => Out::Text(Bytes::from(compose(m, &text, who, true))),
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
        // O que ficou dentro do lock é só um mapa: o pânico de outra tarefa não o estraga.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// O sorteio de uma requisição: `random.Random()` no Python. Com `GOA2_TEST_DRAFT_SEED` é
    /// sempre o mesmo (só para a sonda repetir o que o Python sorteou).
    pub fn rng(&self) -> PyRandom {
        let seed = self.test_seed.unwrap_or_else(|| {
            ids::random_u128().unwrap_or_else(|_| {
                // Sem `/dev/urandom` o sorteio das equipes não é segredo: a hora basta.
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

    /// Tira o rascunho: os tokens deixam de valer e os sockets fecham com 4004.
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

    /// O rascunho vivo (um vencido é tirado na hora e conta como inexistente).
    fn live<'a>(&self, inner: &'a mut Inner, draft_id: &str, now: f64) -> Option<&'a mut Managed> {
        if self.expired(inner.drafts.get(draft_id)?, now) {
            Self::drop_draft(inner, draft_id);
            return None;
        }
        inner.drafts.get_mut(draft_id)
    }

    /// Tira os vencidos. A limpeza periódica chama; devolve quantos saíram.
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

    /// Quantos rascunhos estão na memória.
    pub fn len(&self) -> usize {
        self.lock().drafts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// `POST /drafts`. No teto, o mais velho sai.
    pub fn create(&self, spec: NewDraft, now: f64) -> Result<Created, CreateFault> {
        let token = || ids::uuid4().map(ids::hex).map_err(|e| e.to_string());
        let (host_token, spectator_token) = (
            token().map_err(CreateFault::Internal)?,
            token().map_err(CreateFault::Internal)?,
        );
        let mut inner = self.lock();
        self.purge(&mut inner, now);
        // Os 12 primeiros dígitos de um uuid4; a chance de repetir é desprezível, mas não se
        // sobrescreve rascunho de ninguém.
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
        // O anfitrião é sempre o `p1`.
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
                claim_gate: Arc::new(tokio::sync::Mutex::new(())),
            },
        );
        Ok(Created {
            draft_id,
            player_token: host_token,
            spectator_token,
        })
    }

    /// `registry.resolve_token`: de que rascunho e de quem é o token (`None` se não vale mais).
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

    /// `GET /drafts/{id}`: a visão de quem pergunta.
    pub fn view(&self, id: &Identity, now: f64) -> Result<String, DraftError> {
        let mut inner = self.lock();
        let m = self
            .live(&mut inner, &id.draft_id, now)
            .ok_or_else(|| not_found(&id.draft_id))?;
        Ok(compose(m, &draft_text(m), &id.who(), false))
    }

    /// A `STATE_UPDATE` de quem pergunta (`GET_VIEW` do WebSocket).
    pub fn state_message(&self, id: &Identity, now: f64) -> Result<String, DraftError> {
        let mut inner = self.lock();
        let m = self
            .live(&mut inner, &id.draft_id, now)
            .ok_or_else(|| not_found(&id.draft_id))?;
        Ok(compose(m, &draft_text(m), &id.who(), true))
    }

    /// Uma mudança do rascunho de `id`: roda `change`, e se ela deu certo manda a `STATE_UPDATE` a
    /// todos os sockets e devolve a visão de quem pediu. Se recusou, nada muda nem sai.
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
        Ok(compose(m, &draft_text(m), &id.who(), false))
    }

    /// `POST /drafts/{id}/join`: `(player_id, token)` do jogador novo.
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

    /// A trava que serializa os `claim` do rascunho.
    pub fn claim_gate(
        &self,
        draft_id: &str,
        now: f64,
    ) -> Result<Arc<tokio::sync::Mutex<()>>, DraftError> {
        let mut inner = self.lock();
        self.live(&mut inner, draft_id, now)
            .map(|m| Arc::clone(&m.claim_gate))
            .ok_or_else(|| not_found(draft_id))
    }

    /// `claim_hero` e, se foi o último, o que falta para criar a partida. Só avisa os sockets
    /// quando a partida já existe (`complete`): o Python também manda uma mensagem só, no fim.
    pub fn claim(&self, id: &Identity, hero: &str, now: f64) -> Result<ClaimStep, DraftError> {
        let mut inner = self.lock();
        let m = self
            .live(&mut inner, &id.draft_id, now)
            .ok_or_else(|| not_found(&id.draft_id))?;
        m.draft.claim_hero(&id.player_id, hero)?;
        if !m.draft.is_ready_to_create_game() {
            broadcast(m);
            return Ok(ClaimStep::Done(compose(
                m,
                &draft_text(m),
                &id.who(),
                false,
            )));
        }
        let d = &m.draft;
        let (red, blue) = d.team_hero_lists();
        let claims: Vec<(String, String)> = d
            .players
            .iter()
            .filter_map(|p| Some((p.id.clone(), p.claimed_hero.clone()?)))
            .collect();
        Ok(ClaimStep::Create(Box::new(GamePlan {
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
        })))
    }

    /// A partida existe: o rascunho fica completo, cada jogador recebe o token dela e todos os
    /// sockets são avisados. `player_game_tokens` é `(id do jogador no rascunho, token)`.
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
        Ok(compose(m, &draft_text(m), &id.who(), false))
    }

    /// Um socket novo, já com a primeira `STATE_UPDATE` na fila dele. Um socket novo do mesmo token
    /// de jogador derruba o antigo (4002).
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
            // Vencido ou fora por falta de lugar: já se foi com os tokens dele.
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
        let first = compose(m, &draft_text(m), &who, true);
        // Uma fila nova está vazia: a primeira mensagem sempre cabe.
        let _ = tx.try_send(Out::Text(Bytes::from(first)));
        m.conns.push(Conn {
            id: conn,
            token: token.to_string(),
            who,
            tx,
        });
        Ok(identity)
    }

    /// O socket saiu. Se um mais novo do mesmo token já tomou o lugar, o dele fica.
    pub fn disconnect(&self, draft_id: &str, conn: u64) {
        if let Some(m) = self.lock().drafts.get_mut(draft_id) {
            m.conns.retain(|c| c.id != conn);
        }
    }
}

/// Por que o `join` não entrou.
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
        assert_eq!(reg.len(), 2, "nunca passa do teto");
        assert!(reg.resolve(&a.player_token, 300.0).is_none());
        assert!(reg.resolve(&a.spectator_token, 300.0).is_none());
        assert!(reg.resolve(&b.player_token, 300.0).is_some());
        assert!(reg.resolve(&c.player_token, 300.0).is_some());
        // O socket do que saiu recebe o fechamento 4004.
        assert!(matches!(rx.try_recv(), Ok(Out::Close(4004, _))));
        assert_eq!(reg.lock().tokens.len(), 4, "os tokens do que saiu também");
    }

    #[test]
    fn a_draft_is_valid_for_the_ttl_and_the_sweep_frees_the_expired_ones() {
        let reg = drafts(None, Some(3600));
        let a = reg.create(spec(Mode::SimpleDraft), 1000.0).unwrap();
        let b = reg.create(spec(Mode::SimpleDraft), 2000.0).unwrap();
        assert!(reg.resolve(&a.player_token, 1000.0 + 3599.0).is_some());
        assert!(reg.resolve(&a.player_token, 1000.0 + 3600.0).is_none());
        assert_eq!(reg.len(), 1, "o acesso a um vencido o tira");
        // Ninguém abriu o `b`: só a limpeza o tira.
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
        // O fim do socket velho não tira o novo.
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
            reg.connect("outro", &token, 5, x, 4.0).unwrap_err(),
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
        // A fila de 1 já tem a primeira mensagem: a próxima não cabe.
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
