//! O registro de partidas: quem existe, que token abre que partida, e a criação.
//!
//! **Quem sabe de cada partida é o disco** (`games/<id>.meta.json` + `replays/<id>.jsonl`, F5). Na
//! memória fica um índice (id, tokens, token de espectador) de todas as partidas conhecidas e,
//! para as que estão **carregadas**, a fila de comandos da tarefa. Partida descarregada (o teto
//! `GOA2_MAX_GAMES`, ou o processo recomeçou) é refeita do log no primeiro acesso.
//!
//! Três estados por partida (`Slot`): `Live` (tarefa no ar), `Unloaded` (só no disco) e `Broken`
//! (o log não se refaz: regra que mudou, arquivo danificado; a partida fica marcada com o motivo e
//! as outras seguem). Subir e descer de partida passa pela porta `admission`, um mutex assíncrono:
//! duas voltas da mesma partida não correm juntas, e a saída da memória não corre com a volta.
//! O `Mutex` do índice é curto e nunca fica preso durante um `await`.

use crate::bot_spec::{BotKind, BotSpec};
use crate::bots;
use crate::config::Config;
use crate::draft_registry::Drafts;
use crate::ids;
use crate::live::{self, BotSide, Cmd, GameLog, GamePosition, Live, Seat, Stats};
use crate::rate_limit::Limiter;
use crate::store::{self, Meta};
use crate::textlog::TextLog;
use goa2::data::{HeroDef, heroes};
use goa2::domain::board::{Board, Team};
use goa2::domain::state::{Game, GameType, create_game};
use goa2::domain::wire::Events;
use goa2::effects::hero_is_ready;
use goa2::engine::clock::{Clock, TimeControl};
use goa2::engine::replay::{self, RULES_VERSION, Setup};
use goa2::engine::session::{GameOptions, Session, py_repr};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

/// A tabela de dificuldade do Python (`HERO_DIFFICULTY_STARS`), na ordem dela: é a ordem de
/// `GET /heroes/metadata`. Um herói que não está aqui sai com 0 estrelas, no fim.
pub const HERO_STARS: [(&str, u8); 33] = [
    ("Arien", 1),
    ("Xargatha", 1),
    ("Wasp", 1),
    ("Brogan", 1),
    ("Tigerclaw", 1),
    ("Sabina", 1),
    ("Dodger", 1),
    ("Bain", 2),
    ("Whisper", 2),
    ("Rowenna", 2),
    ("Ursafar", 2),
    ("Min", 2),
    ("Misa", 2),
    ("Garrus", 2),
    ("Silverarrow", 2),
    ("Cordelia", 2),
    ("Mortimer", 3),
    ("Widget", 3),
    ("Trinkets", 3),
    ("Tali", 3),
    ("Brynn", 3),
    ("Cutter", 3),
    ("Hanu", 3),
    ("Mrak", 3),
    ("Swift", 3),
    ("Wuk", 3),
    ("Emmitt", 4),
    ("Gydion", 4),
    ("Ignatia", 4),
    ("NebKher", 4),
    ("Razzle", 4),
    ("Snorri", 4),
    ("Takahide", 4),
];

/// O que o `POST /games` pede, já validado quanto ao formato.
pub struct NewGame {
    pub map_name: String,
    pub red: Vec<String>,
    pub blue: Vec<String>,
    pub game_type: GameType,
    /// `cheats_enabled`: liga `CHEATS_GOLD` na partida.
    pub cheats_enabled: bool,
    /// `{nome do herói: nome do jogador}`, como veio.
    pub player_names: Vec<(String, String)>,
    /// O controle de tempo da partida (`time_control` do `POST /games`); `None` é sem relógio.
    pub time_control: Option<TimeControl>,
    /// Os heróis de bot (`bots` do `POST /games`): `(id do herói, declaração)`. Vazio é a partida
    /// de sempre, sem bot nenhum.
    pub bots: Vec<(String, BotSpec)>,
}

pub struct Created {
    pub game_id: String,
    /// `(hero_id, token)`, vermelhos e depois azuis.
    pub player_tokens: Vec<(String, String)>,
    pub spectator_token: String,
}

/// Por que a criação falhou (o texto vai no `detail`).
#[derive(Debug, PartialEq)]
pub enum CreateError {
    /// Mapa que não existe (404).
    UnknownMap(String),
    /// Formato certo, mas inválido ou ainda não atendido (400).
    Invalid(String),
    /// Teto de partidas na memória (503).
    Full,
    /// Falha do servidor, como não ter aleatório do sistema (500).
    Internal(String),
}

impl CreateError {
    fn internal(e: impl std::fmt::Display) -> CreateError {
        CreateError::Internal(e.to_string())
    }
}

/// Por que uma partida não está disponível.
#[derive(Debug, PartialEq)]
pub enum GameError {
    /// Não existe (nem no disco).
    NotFound,
    /// Existe, mas o log não se refaz (o texto diz por quê). Fica assim até o servidor reiniciar.
    Unrecoverable(String),
    /// Teto de partidas na memória e nenhuma pode sair agora: tente de novo.
    Busy,
}

/// Por que o histórico não saiu.
#[derive(Debug, PartialEq)]
pub enum HistoryError {
    Game(GameError),
    /// O log não se lê (arquivo danificado).
    Log(String),
}

/// Onde a partida está.
enum Slot {
    /// Com tarefa. `generation` distingue esta subida das outras da mesma partida: o aviso de queda
    /// de uma tarefa velha não desfaz a tarefa nova.
    Live {
        commands: mpsc::Sender<Cmd>,
        stats: Arc<Stats>,
        generation: u64,
    },
    /// Só no disco.
    Unloaded,
    /// O log não se refaz.
    Broken(String),
}

struct Entry {
    spectator_token: String,
    slot: Slot,
}

#[derive(Default)]
struct Inner {
    games: HashMap<String, Entry>,
    /// token → (partida, lugar). Vale também para as partidas descarregadas.
    tokens: HashMap<String, (String, Seat)>,
    next_generation: u64,
}

/// Quanto esperar a tarefa de uma partida aceitar sair da memória.
const EVICT_WAIT: Duration = Duration::from_secs(2);
/// Quantas partidas tentar tirar da memória por vez, da parada há mais tempo para a mais recente.
const EVICT_TRIES: usize = 4;

/// Um id de partida que serve de nome de arquivo (nunca sai de fora do disco).
fn plausible_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

pub struct Registry {
    pub config: Config,
    heroes: Arc<Vec<HeroDef>>,
    /// Nomes dos heróis prontos, na ordem do arquivo de dados. Só os da tabela de dificuldade, que
    /// são os heróis de verdade: `Knight` e `Rogue` (peças de teste dos dados) não são oferecidos.
    ready: Vec<String>,
    boards: Vec<(String, Board)>,
    inner: Mutex<Inner>,
    /// A porta de subir e descer partidas (ver o topo do arquivo).
    admission: tokio::sync::Mutex<()>,
    next_conn: AtomicU64,
    /// Os trabalhos pesados do replay (`GOA2_REPLAY_JOBS`): refazer uma partida para a visão
    /// onisciente, assar um compartilhamento, os relatórios. Cada um roda numa thread à parte, e
    /// só estes permits podem estar ocupados ao mesmo tempo: a memória e a cpu deles têm teto.
    jobs: Arc<tokio::sync::Semaphore>,
    /// As decisões de `random` e `heuristic` que podem ser calculadas ao mesmo tempo no processo todo
    /// (o número de cpus, no mínimo `GOA2_BOT_SEARCHES`); as outras esperam a vez.
    bot_permits: Arc<tokio::sync::Semaphore>,
    /// As buscas do `ismcts` ao mesmo tempo no processo todo (`GOA2_BOT_SEARCHES`, o
    /// `PROD_SEARCH_CONCURRENCY` do Python): quem espera mais que `bot_queue_timeout` cai para a
    /// regra de bolso.
    search_permits: Arc<tokio::sync::Semaphore>,
    /// O modelo da folha hybrid (`GOA2_HYBRID_VALUE_MODEL`), carregado uma vez por processo: os
    /// pesos são só leitura e as threads de busca de todas as partidas os dividem (`crate::model`).
    hybrid: Option<Arc<crate::model::HybridModel>>,
    /// Assar um compartilhamento é um por vez no processo, e quem espera acha o link pronto.
    pub bake_gate: tokio::sync::Mutex<()>,
    /// O limite de criação por IP (`POST /games`; o `POST /drafts` usa o mesmo).
    pub creation: Limiter,
    /// Os rascunhos de draft (F10): na memória, com teto e validade; só o último `claim` toca nas
    /// partidas (`create_with`).
    pub drafts: Drafts,
    /// O nível do deflate do WebSocket e a reserva de estados dele (F9), uma para o processo todo.
    pub deflate: crate::socket::Deflate,
    /// Quantas partidas terminadas tiveram o log refeito, e quantas delas não conferiram (F6 do
    /// `docs/varredura-python.md`, item 6). Só contadores: o veredito vai para o log do processo.
    pub verified: AtomicU64,
    pub unverified: AtomicU64,
}

fn text_pt(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl Registry {
    /// Lê os heróis e os mapas embutidos uma vez. Falha só se os dados embutidos estiverem ruins.
    pub fn new(config: Config) -> Result<Arc<Registry>, String> {
        // A rede, se a variável a pede: com o artefato ausente ou errado o servidor não sobe.
        let hybrid = match config.hybrid_model.as_deref() {
            None => None,
            Some(spec) => Some(Arc::new(
                crate::model::HybridModel::load(spec, config.hybrid_ceiling)
                    .map_err(|why| format!("GOA2_HYBRID_VALUE_MODEL não carregou: {why}"))?,
            )),
        };
        let heroes = heroes().map_err(|e| format!("dados embutidos inválidos: {}", text_pt(e)))?;
        let ready = heroes
            .iter()
            .filter(|h| HERO_STARS.iter().any(|(name, _)| *name == h.name))
            .filter(|h| hero_is_ready(h).unwrap_or(false))
            .map(|h| h.name.clone())
            .collect();
        let mut boards = Vec::new();
        for (name, _) in goa2::domain::board::BUILTIN_MAPS {
            boards.push((
                name.to_string(),
                Board::builtin(name)
                    .map_err(|e| format!("dados embutidos inválidos: {}", text_pt(e)))?,
            ));
        }
        boards.sort_by(|a, b| a.0.cmp(&b.0));
        let inner = Self::scan_disk(&config);
        let jobs = Arc::new(tokio::sync::Semaphore::new(config.replay_jobs.max(1)));
        let cpus = std::thread::available_parallelism().map_or(1, usize::from);
        let bot_permits = bots::permits(config.bot_searches.max(cpus));
        let search_permits = bots::permits(config.bot_searches);
        let create_limit = config.create_limit_per_hour;
        let drafts = Drafts::new(&config);
        let deflate = crate::socket::Deflate::new(config.ws_deflate_level);
        Ok(Arc::new(Registry {
            config,
            heroes: Arc::new(heroes),
            ready,
            boards,
            inner: Mutex::new(inner),
            admission: tokio::sync::Mutex::new(()),
            next_conn: AtomicU64::new(1),
            jobs,
            bot_permits,
            search_permits,
            hybrid,
            bake_gate: tokio::sync::Mutex::new(()),
            creation: Limiter::new(create_limit),
            drafts,
            deflate,
            verified: AtomicU64::new(0),
            unverified: AtomicU64::new(0),
        }))
    }

    /// O índice das partidas que estão no disco (tokens e token de espectador), todas descarregadas.
    /// O log só é lido quando alguém acessa a partida. `meta.json` que não se lê é avisado e
    /// pulado: nunca apagado.
    fn scan_disk(config: &Config) -> Inner {
        let mut inner = Inner::default();
        let Some(disk) = &config.store else {
            return inner;
        };
        for (path, meta) in store::read_metas(&disk.games) {
            let meta = match meta {
                Ok(m) => m,
                Err(e) => {
                    live::log(&format!("ignorando {}: {e}", path.display()));
                    continue;
                }
            };
            let id = meta.game_id.clone();
            let named =
                path.file_name().and_then(|n| n.to_str()) == Some(&format!("{id}.meta.json"));
            if !plausible_id(&id) || !named || !disk.log_path(&id).is_file() {
                live::log(&format!(
                    "ignorando {}: o id não confere ou falta o log da partida",
                    path.display()
                ));
                continue;
            }
            let mut seats = Vec::new();
            for (token, hero) in &meta.player_tokens {
                let seat = hero
                    .as_str()
                    .and_then(|h| meta.heroes.iter().position(|id| id == h))
                    .and_then(|i| u8::try_from(i).ok());
                match seat {
                    Some(i) => seats.push((token.clone(), Seat::Hero(i))),
                    None => {
                        live::log(&format!(
                            "ignorando {}: token de herói que não existe",
                            path.display()
                        ));
                        seats.clear();
                        break;
                    }
                }
            }
            if seats.is_empty() {
                continue;
            }
            for (token, seat) in seats {
                inner.tokens.insert(token, (id.clone(), seat));
            }
            inner
                .tokens
                .insert(meta.spectator_token.clone(), (id.clone(), Seat::Spectator));
            inner.games.insert(
                id,
                Entry {
                    spectator_token: meta.spectator_token,
                    slot: Slot::Unloaded,
                },
            );
        }
        inner
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // O que ficou dentro do lock é só um mapa: o pânico de outra tarefa não o estraga.
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// `GET /heroes`: os heróis prontos, na ordem dos dados. Herói beta (`is_playtest`) não está
    /// no plano, então `include_playtest` não muda a lista.
    pub fn hero_names(&self) -> &[String] {
        &self.ready
    }

    /// Os heróis que o draft sorteia (`routes_draft.py`, `start_draft`): os prontos com 1 a
    /// `max_stars` estrelas, na ordem do registro. Herói fora da tabela (0 estrelas) nunca entra.
    pub fn draft_heroes(&self, max_stars: u8) -> Vec<String> {
        self.ready
            .iter()
            .filter(|name| {
                let stars = HERO_STARS
                    .iter()
                    .find(|(n, _)| n == name)
                    .map_or(0, |(_, s)| *s);
                (1..=max_stars).contains(&stars)
            })
            .cloned()
            .collect()
    }

    /// `GET /heroes/metadata`: `(nome, estrelas)` na ordem da tabela de dificuldade.
    pub fn hero_metadata(&self) -> Vec<(&str, u8)> {
        let ready: HashSet<&str> = self.ready.iter().map(String::as_str).collect();
        let mut listed: Vec<(&str, u8)> = HERO_STARS
            .iter()
            .copied()
            .filter(|(name, _)| ready.contains(name))
            .collect();
        // Pronto mas fora da tabela: no fim, com 0 estrelas, como o `get_hero_difficulty_stars`.
        listed.extend(
            self.ready
                .iter()
                .map(String::as_str)
                .filter(|n| !HERO_STARS.iter().any(|(s, _)| s == n))
                .map(|n| (n, 0)),
        );
        listed
    }

    /// `GET /drafts/maps`: os mapas, em ordem alfabética (os 6 do Python, de uma e de duas faixas).
    pub fn map_names(&self) -> Vec<&str> {
        self.boards.iter().map(|(n, _)| n.as_str()).collect()
    }

    /// O mapa existe: `POST /games` responde 404 se não.
    pub fn has_map(&self, name: &str) -> bool {
        self.boards.iter().any(|(n, _)| n == name)
    }

    /// Os heróis dos dados embutidos (o visualizador de replays refaz partidas com eles).
    pub fn heroes(&self) -> &[HeroDef] {
        &self.heroes
    }

    /// Uma cópia do tabuleiro de um mapa embutido.
    pub fn board(&self, name: &str) -> Option<Board> {
        self.boards
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, b)| b.clone())
    }

    /// Roda um trabalho pesado de replay fora das tarefas do runtime e de qualquer partida, com um
    /// dos `GOA2_REPLAY_JOBS` permits (ver `blocking`).
    pub async fn heavy<T, F>(&self, work: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let _permit = Arc::clone(&self.jobs)
            .acquire_owned()
            .await
            .map_err(|e| e.to_string())?;
        Registry::blocking(work).await
    }

    /// Numa thread à parte (`spawn_blocking`) e dentro de `catch_unwind`: um pânico vira `Err` com
    /// a mensagem, e o servidor e as partidas seguem. Quem chama limita quantos correm juntos
    /// (`heavy` com os permits; o bake com `bake_gate`).
    pub async fn blocking<T, F>(work: F) -> Result<T, String>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        match tokio::task::spawn_blocking(move || catch_unwind(AssertUnwindSafe(work))).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(payload)) => Err(live::panic_message(payload.as_ref())),
            Err(e) => Err(e.to_string()),
        }
    }

    /// O número da próxima conexão.
    pub fn next_conn_id(&self) -> u64 {
        self.next_conn.fetch_add(1, Ordering::Relaxed)
    }

    /// `registry.resolve_token`: de que partida e lugar é o token.
    pub fn resolve_token(&self, token: &str) -> Option<(String, Seat)> {
        self.lock().tokens.get(token).cloned()
    }

    /// A fila de comandos de uma partida; se ela está só no disco, refaz do log primeiro (e, no
    /// teto de partidas, tira outra da memória).
    pub async fn game(self: &Arc<Self>, game_id: &str) -> Result<mpsc::Sender<Cmd>, GameError> {
        if let Some(answer) = self.resident(game_id) {
            return answer;
        }
        let _gate = self.admission.lock().await;
        // Quem passou antes pode ter subido a partida.
        if let Some(answer) = self.resident(game_id) {
            return answer;
        }
        self.load(game_id).await
    }

    /// A resposta sem esperar nada, ou `None` se a partida precisa subir. Uma fila fechada é de
    /// uma tarefa que está saindo da memória: conta como descarregada.
    fn resident(&self, game_id: &str) -> Option<Result<mpsc::Sender<Cmd>, GameError>> {
        match self.lock().games.get(game_id).map(|e| &e.slot) {
            None => Some(Err(GameError::NotFound)),
            Some(Slot::Live { commands, .. }) if !commands.is_closed() => {
                Some(Ok(commands.clone()))
            }
            Some(Slot::Broken(why)) => Some(Err(GameError::Unrecoverable(why.clone()))),
            Some(Slot::Live { .. } | Slot::Unloaded) => None,
        }
    }

    /// O token de espectador da partida.
    pub fn spectator_token(&self, game_id: &str) -> Option<String> {
        self.lock()
            .games
            .get(game_id)
            .map(|e| e.spectator_token.clone())
    }

    /// `GET /games/{id}/overrides/history`: o log lido pela tarefa da partida, com os rótulos do
    /// ponto de vista de `seat`.
    pub async fn history(
        self: &Arc<Self>,
        game_id: &str,
        seat: Seat,
    ) -> Result<Value, HistoryError> {
        for _ in 0..3 {
            let commands = self.game(game_id).await.map_err(HistoryError::Game)?;
            let (reply, answer) = oneshot::channel();
            if commands.send(Cmd::History { seat, reply }).await.is_err() {
                continue;
            }
            return match answer.await {
                Ok(Ok(body)) => Ok(body),
                Ok(Err(why)) => Err(HistoryError::Log(why)),
                Err(_) => continue,
            };
        }
        Err(HistoryError::Game(GameError::Busy))
    }

    /// Onde a partida está agora e quem pergunta (`POST /games/{id}/bug-reports`); a partida sobe
    /// do log se estava só no disco.
    pub async fn position(
        self: &Arc<Self>,
        game_id: &str,
        seat: Seat,
    ) -> Result<GamePosition, GameError> {
        for _ in 0..3 {
            let commands = self.game(game_id).await?;
            let (reply, answer) = oneshot::channel();
            if commands.send(Cmd::Position { seat, reply }).await.is_err() {
                continue;
            }
            if let Ok(position) = answer.await {
                return Ok(position);
            }
        }
        Err(GameError::Busy)
    }

    /// O gancho que uma partida chama quando acaba (`verify_replay_in_background`): refaz o log
    /// numa thread de replay e escreve o veredito no log do processo. `None` com
    /// `GOA2_VERIFY_REPLAYS=0` e fora de um runtime (os testes que conduzem a partida à mão).
    pub fn verifier(self: &Arc<Self>) -> Option<crate::verify::Hook> {
        if !self.config.verify_replays || self.config.store.is_none() {
            return None;
        }
        let registry = Arc::downgrade(self);
        Some(Arc::new(move |game_id: &str, path: PathBuf| {
            let (Some(registry), Ok(runtime)) =
                (registry.upgrade(), tokio::runtime::Handle::try_current())
            else {
                return;
            };
            let game_id = game_id.to_string();
            runtime.spawn(async move { registry.verify(game_id, path).await });
        }))
    }

    /// `verify_replay_in_background`: o log refeito por inteiro, o veredito no log do processo.
    pub async fn verify(self: Arc<Self>, game_id: String, path: PathBuf) {
        let reg = Arc::clone(&self);
        let ran = self
            .heavy(move || crate::verify::verify_log(&path, |name| reg.board(name), &reg.heroes))
            .await;
        match ran {
            Ok(verdict) => {
                let (failed, line) = verdict.line(&game_id);
                if failed {
                    self.unverified.fetch_add(1, Ordering::Relaxed);
                    live::error(&line);
                } else {
                    live::info(&line);
                }
                self.verified.fetch_add(1, Ordering::Relaxed);
            }
            Err(why) => {
                self.unverified.fetch_add(1, Ordering::Relaxed);
                self.verified.fetch_add(1, Ordering::Relaxed);
                live::error(&format!(
                    "Replay verification errored for game {game_id}: {why}"
                ));
            }
        }
    }

    /// A tarefa caiu por pânico fora da transação de um comando. Com log, a partida volta do disco
    /// no próximo acesso; sem log, não há de onde voltar e ela sai do registro.
    fn crashed(&self, game_id: &str, generation: u64) {
        let mut inner = self.lock();
        let mine = matches!(
            inner.games.get(game_id).map(|e| &e.slot),
            Some(Slot::Live { generation: g, .. }) if *g == generation
        );
        if !mine {
            return;
        }
        if self.config.store.is_some() {
            if let Some(entry) = inner.games.get_mut(game_id) {
                entry.slot = Slot::Unloaded;
            }
        } else {
            inner.games.remove(game_id);
            inner.tokens.retain(|_, (g, _)| g != game_id);
        }
    }

    /// Sobe a tarefa de uma partida pronta e a põe no índice.
    fn spawn_game(self: &Arc<Self>, mut live: Live) -> mpsc::Sender<Cmd> {
        let (tx, rx) = mpsc::channel(self.config.command_queue);
        live = live.with_verify(self.verifier());
        if live.has_bots() {
            // Os bots respondem pela fila da partida, sem segurá-la aberta; o primeiro comando
            // manda marcar "pronto" e ver se algum deve jogar.
            live.bind_bots(tx.downgrade());
            let _ = tx.try_send(Cmd::Poke);
        }
        let id = live.id.clone();
        let stats = live.stats();
        let generation = {
            let mut inner = self.lock();
            inner.next_generation += 1;
            let generation = inner.next_generation;
            if let Some(entry) = inner.games.get_mut(&id) {
                entry.slot = Slot::Live {
                    commands: tx.clone(),
                    stats,
                    generation,
                };
            }
            generation
        };
        // Se a tarefa da partida morrer por um pânico fora da transação do comando, só ela cai: as
        // conexões fecham e as outras partidas nem ficam sabendo.
        let registry = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(e) = tokio::spawn(live::run(live, rx)).await {
                live::error(&format!("a tarefa da partida {id} caiu: {e}"));
                registry.crashed(&id, generation);
            }
        });
        tx
    }

    /// Refaz a partida do disco e sobe a tarefa. Chamada com a porta `admission` na mão.
    async fn load(self: &Arc<Self>, game_id: &str) -> Result<mpsc::Sender<Cmd>, GameError> {
        if self.config.store.is_none() {
            return Err(GameError::NotFound);
        }
        self.make_room().await?;
        let me = Arc::clone(self);
        let id = game_id.to_string();
        // Refazer é CPU e disco: fora das tarefas do runtime. Pânico no meio não passa daqui.
        let built = tokio::task::spawn_blocking(move || {
            catch_unwind(AssertUnwindSafe(|| me.build_live(&id)))
        })
        .await;
        let outcome = match built {
            Ok(Ok(result)) => result,
            Ok(Err(payload)) => Err(format!(
                "internal error while rebuilding the game: {}",
                live::panic_message(payload.as_ref())
            )),
            Err(e) => Err(format!("internal error while rebuilding the game: {e}")),
        };
        match outcome {
            Ok(live) => Ok(self.spawn_game(live)),
            Err(why) => {
                live::error(&format!("partida {game_id} não volta do log: {why}"));
                if let Some(entry) = self.lock().games.get_mut(game_id) {
                    entry.slot = Slot::Broken(why.clone());
                }
                Err(GameError::Unrecoverable(why))
            }
        }
    }

    /// Os bots da partida: as declarações, as vagas do processo e os trabalhadores da busca.
    fn bot_side(&self, game: &Game, game_id: &str, bots: &[(u8, BotSpec)]) -> BotSide {
        BotSide::with_specs(
            game,
            game_id,
            bots,
            self.config.bot_pace,
            Arc::clone(&self.bot_permits),
        )
        .with_search(
            Arc::clone(&self.search_permits),
            self.config.bot_queue_timeout,
            self.config.search_workers,
        )
        .with_model(self.hybrid.clone())
    }

    /// A parte pesada da volta: lê `meta.json` e o log, corta uma linha pela metade no fim e refaz
    /// o jogo decisão por decisão (`goa2::engine::replay`).
    fn build_live(&self, game_id: &str) -> Result<Live, String> {
        let disk = self.config.store.as_ref().ok_or("the replay log is off")?;
        let meta = Meta::read(&disk.meta_path(game_id))
            .map_err(|e| format!("cannot read the game metadata: {e}"))?;
        let path = disk.log_path(game_id);
        let log = store::read_log(&path)?;
        if log.valid_len < log.file_len {
            // Uma queda no meio da escrita: a linha pela metade sai, e a partida volta ao último
            // lance inteiro.
            store::truncate_log(&path, log.valid_len)
                .map_err(|e| format!("cannot trim the replay log: {e}"))?;
            live::log(&format!(
                "partida {game_id}: linha pela metade no fim do log descartada ({} bytes)",
                log.file_len - log.valid_len
            ));
        }
        let board = self
            .boards
            .iter()
            .find(|(n, _)| *n == log.setup.map)
            .map(|(_, b)| b.clone())
            .ok_or_else(|| format!("map '{}' does not exist on this server", log.setup.map))?;
        // Os bots voltam como foram declarados; o gerador de cada um recomeça da semente.
        let declared: Vec<(String, BotSpec)> = meta
            .bot_specs
            .iter()
            .filter_map(|(hero, spec)| Some((hero.clone(), BotSpec::from_json(spec)?)))
            .filter(|(_, spec)| spec.unsupported().is_none())
            .collect();
        let tracks_reveals = declared.iter().any(|(_, s)| s.kind != BotKind::Random);
        let mut replayed = replay::restore_tracking(
            &log.setup,
            &log.decisions,
            board,
            &self.heroes,
            meta.options(),
            tracks_reveals,
        )
        .map_err(|e| e.to_string())?;
        // Os pedidos de troca de posição pendentes não estão no log: voltam do `meta.json`.
        if let Some(swaps) = &meta.swaps {
            replayed
                .session
                .restore_swaps(&replayed.st, swaps.issued, swaps.requests());
        }
        let ids: Vec<&String> = replayed.game.heroes.iter().map(|h| &h.id).collect();
        if ids.len() != meta.heroes.len() || ids.iter().zip(&meta.heroes).any(|(a, b)| *a != b) {
            return Err("the heroes in the game metadata do not match the replay log".into());
        }
        let bots: Vec<(u8, BotSpec)> = replayed
            .game
            .heroes
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let spec = declared.iter().find(|(id, _)| *id == h.id)?;
                Some((i as u8, spec.1.clone()))
            })
            .collect();
        let bot_side = (!bots.is_empty()).then(|| self.bot_side(&replayed.game, game_id, &bots));
        let decisions = log.decisions.len();
        let hero_names = meta.hero_names.clone();
        let tokens: Vec<(String, String)> = meta
            .player_tokens
            .iter()
            .filter_map(|(token, hero)| Some((hero.as_str()?.to_string(), token.clone())))
            .collect();
        let saved_clock = meta.clock.as_ref().and_then(Clock::from_json);
        let time_control = log.setup.time_control.clone();
        let gamelog = GameLog::new(
            disk,
            meta,
            log.setup,
            Arc::clone(&self.heroes),
            decisions,
            self.config.max_log_records,
        );
        let mut live = Live::resumed(
            game_id.to_string(),
            replayed.game,
            replayed.st,
            replayed.session,
            hero_names,
            self.config.max_spectators,
        )
        .with_log(gamelog)
        .with_player_tokens(tokens)
        .with_override_timeout(self.config.override_timeout);
        if let Some(side) = bot_side {
            live = live.with_bots(side);
        }
        if let Some(config) = time_control {
            if saved_clock.is_none() {
                live::log(&format!(
                    "partida {game_id}: o relógio não estava no disco; recomeça esperando os jogadores"
                ));
            }
            live = live.with_clock(config, saved_clock);
            // O tempo parado (servidor fora do ar, partida fora da memória) não é cobrado.
            live.resume_clock();
        }
        if let Some(text) = &self.config.text_log {
            live = live.with_text_log(TextLog::open(text, game_id));
        }
        Ok(live)
    }

    /// Há lugar para mais uma partida na memória? No teto, a parada há mais tempo e sem conexão sai
    /// (precisa de log: sem ele não teria como voltar). Chamada com a porta `admission` na mão.
    async fn make_room(&self) -> Result<(), GameError> {
        let Some(max) = self.config.max_games else {
            return Ok(());
        };
        loop {
            // (id, fila, geração, parada há quanto tempo); `None` se há conexão aberta.
            let resident: Vec<(String, mpsc::Sender<Cmd>, u64, Option<Duration>)> = {
                let inner = self.lock();
                inner
                    .games
                    .iter()
                    .filter_map(|(id, e)| match &e.slot {
                        Slot::Live {
                            commands,
                            stats,
                            generation,
                        } if !commands.is_closed() => {
                            let idle = (stats.connections() == 0).then(|| stats.idle());
                            Some((id.clone(), commands.clone(), *generation, idle))
                        }
                        _ => None,
                    })
                    .collect()
            };
            if resident.len() < max {
                return Ok(());
            }
            if self.config.store.is_none() {
                return Err(GameError::Busy);
            }
            // Só as sem conexão, a parada há mais tempo primeiro.
            let mut idle: Vec<_> = resident
                .into_iter()
                .filter_map(|(id, commands, generation, idle)| {
                    idle.map(|idle| (id, commands, generation, idle))
                })
                .collect();
            idle.sort_by_key(|a| std::cmp::Reverse(a.3));
            let mut freed = false;
            for (id, commands, generation, _) in idle.into_iter().take(EVICT_TRIES) {
                if self.evict(&id, &commands, generation).await {
                    freed = true;
                    break;
                }
            }
            if !freed {
                return Err(GameError::Busy);
            }
        }
    }

    /// Pede à tarefa para sair da memória. `true` se saiu (a partida passa a descarregada).
    async fn evict(&self, game_id: &str, commands: &mpsc::Sender<Cmd>, generation: u64) -> bool {
        let (reply, answer) = oneshot::channel();
        match commands.try_send(Cmd::Evict(reply)) {
            Ok(()) => {}
            // A fila está cheia: a partida está ocupada, não é a candidata.
            Err(mpsc::error::TrySendError::Full(_)) => return false,
            // A tarefa já saiu.
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
        let gone = match tokio::time::timeout(EVICT_WAIT, answer).await {
            Ok(Ok(accepted)) => accepted,
            Ok(Err(_)) => commands.is_closed(),
            Err(_) => false,
        };
        if gone {
            let mut inner = self.lock();
            if let Some(entry) = inner.games.get_mut(game_id)
                && matches!(&entry.slot, Slot::Live { generation: g, .. } if *g == generation)
            {
                entry.slot = Slot::Unloaded;
            }
        }
        gone
    }

    /// `POST /games`: cria a partida e põe a tarefa dela no ar. Tem de rodar dentro de um runtime
    /// do tokio.
    pub async fn create(self: &Arc<Self>, new: NewGame) -> Result<Created, CreateError> {
        self.create_with(new, None).await
    }

    /// `create`, com a moeda do desempate já decidida por fora (o time que ganhou o sorteio do
    /// draft: `tie_breaker_team` do Python). Sem ela, a moeda sai da semente.
    pub async fn create_with(
        self: &Arc<Self>,
        new: NewGame,
        tie_breaker: Option<Team>,
    ) -> Result<Created, CreateError> {
        let board = self
            .boards
            .iter()
            .find(|(n, _)| *n == new.map_name)
            .map(|(_, b)| b.clone())
            .ok_or_else(|| CreateError::UnknownMap(new.map_name.clone()))?;

        // Herói por herói, vermelhos e depois azuis, como o `create_game` do Python.
        let mut seen: HashSet<&str> = HashSet::new();
        for name in new.red.iter().chain(&new.blue) {
            let def = self
                .heroes
                .iter()
                .find(|h| h.name == *name)
                .ok_or_else(|| {
                    CreateError::Invalid(format!("Hero '{name}' not found in registry."))
                })?;
            if !seen.insert(def.id.as_str()) {
                return Err(CreateError::Invalid(format!(
                    "ID Collision: Entity with ID {} already exists!",
                    def.id
                )));
            }
            if !self.ready.contains(name) {
                return Err(CreateError::Invalid(format!(
                    "Hero '{name}' is not playable on this server yet"
                )));
            }
        }

        let seed = match self.config.test_seed {
            Some(seed) => seed,
            None => ids::uuid4().map_err(CreateError::internal)?,
        };
        let red: Vec<&str> = new.red.iter().map(String::as_str).collect();
        let blue: Vec<&str> = new.blue.iter().map(String::as_str).collect();
        let (mut game, mut st) = create_game(board, &self.heroes, &red, &blue, new.game_type, seed)
            .map_err(|e| CreateError::Invalid(e.to_string()))?;
        game.cheats_enabled = new.cheats_enabled;
        if let Some(team) = tie_breaker {
            st.tie_breaker = team;
        }
        st.events = Events::on();

        // `bots`: o herói tem de estar na mesa (o texto e a ordem são os do `create_game` do
        // Python, depois do `GameSetup.create_game`), e o tipo tem de ser um que este servidor joga.
        let bot_specs: BTreeMap<String, BotSpec> = new.bots.iter().cloned().collect();
        let unknown: Vec<String> = bot_specs
            .keys()
            .filter(|id| !game.heroes.iter().any(|h| h.id == **id))
            .map(|id| py_repr(id))
            .collect();
        if !unknown.is_empty() {
            return Err(CreateError::Invalid(format!(
                "bot_specs references hero(s) not in the game roster: [{}]",
                unknown.join(", ")
            )));
        }
        if let Some((id, what, spec)) = bot_specs
            .iter()
            .find_map(|(id, s)| s.unsupported().map(|what| (id, what, s)))
        {
            return Err(CreateError::Invalid(format!(
                "Bot kind '{}' (hero '{id}') asks for {what}, which this server does not play yet",
                spec.kind.name()
            )));
        }
        let bots: Vec<(u8, BotSpec)> = game
            .heroes
            .iter()
            .enumerate()
            .filter_map(|(i, h)| Some((i as u8, bot_specs.get(&h.id)?.clone())))
            .collect();
        // O bot de verdade lê as cartas reveladas em público: a partida as guarda desde o começo.
        game.tracks_reveals = bots.iter().any(|(_, s)| s.kind != BotKind::Random);

        // `{nome do herói: nome do jogador}` para `{hero_id: nome}`: nome de herói que não está na
        // partida é descartado, e nome comprido é cortado em 20 caracteres.
        let mut hero_names = Map::new();
        for (hero_name, display) in &new.player_names {
            let Some(g) = game.heroes.iter().find(|g| g.name == *hero_name) else {
                continue;
            };
            let cleaned: String = display.trim().chars().take(20).collect();
            if !cleaned.is_empty() {
                hero_names.insert(g.id.clone(), Value::String(cleaned));
            }
        }

        let mut player_tokens = Vec::with_capacity(game.heroes.len());
        for h in &game.heroes {
            let token = ids::uuid4().map_err(CreateError::internal)?;
            player_tokens.push((h.id.clone(), ids::hex(token)));
        }
        let spectator_token = ids::hex(ids::uuid4().map_err(CreateError::internal)?);

        // Uma criação por vez passa daqui (a mesma porta da volta de uma partida).
        let _gate = self.admission.lock().await;
        self.make_room().await.map_err(|_| CreateError::Full)?;
        // O `game_id` são os 12 primeiros dígitos da semente, como no Python; com semente de
        // teste (a mesma em toda partida) sai sorteado.
        let taken = |id: &str| {
            self.lock().games.contains_key(id)
                || self
                    .config
                    .store
                    .as_ref()
                    .is_some_and(|d| d.log_path(id).exists())
        };
        let mut game_id = ids::hex(seed)[..12].to_string();
        while self.config.test_seed.is_some() && taken(&game_id) {
            game_id = ids::hex(ids::uuid4().map_err(CreateError::internal)?)[..12].to_string();
        }
        if taken(&game_id) {
            return Err(CreateError::Invalid("game id already in use".into()));
        }

        let options = GameOptions {
            undo: self.config.undo,
        };
        let gamelog = match &self.config.store {
            None => None,
            Some(disk) => {
                let setup = Setup {
                    map: new.map_name.clone(),
                    red: new.red.clone(),
                    blue: new.blue.clone(),
                    game_type: new.game_type,
                    cheats: new.cheats_enabled,
                    seed,
                    // A moeda do draft; sem draft ela sai da semente e o cabeçalho leva `null` (como o Python).
                    tie_breaker,
                    rules_version: RULES_VERSION,
                    time_control: new.time_control.clone(),
                };
                let created_at = store::now_secs();
                let meta = Meta {
                    version: 1,
                    game_id: game_id.clone(),
                    heroes: game.heroes.iter().map(|h| h.id.clone()).collect(),
                    player_tokens: player_tokens
                        .iter()
                        .map(|(hero, token)| (token.clone(), Value::String(hero.clone())))
                        .collect(),
                    spectator_token: spectator_token.clone(),
                    hero_names: hero_names.clone(),
                    created_at,
                    joined: false,
                    undo: options.undo,
                    swaps: None,
                    clock: None,
                    bot_specs: bot_specs
                        .iter()
                        .map(|(id, spec)| (id.clone(), spec.to_json()))
                        .collect(),
                };
                let header = store::setup_line(&game_id, &setup, &hero_names, created_at)
                    .map_err(CreateError::internal)?;
                // O log primeiro: sem ele `meta.json` aponta para nada. Disco cheio ou pasta sem
                // permissão não impedem a partida (o save do Python falha em silêncio e a criação
                // responde 201): ela nasce só na memória, e o cabeçalho e o `meta.json` esperam a
                // primeira gravação que der certo (`GameLog::unwritten`).
                match store::create_log(&disk.log_path(&game_id), &header)
                    .and_then(|()| meta.write(&disk.meta_path(&game_id)))
                {
                    Ok(()) => Some(GameLog::new(
                        disk,
                        meta,
                        setup,
                        Arc::clone(&self.heroes),
                        0,
                        self.config.max_log_records,
                    )),
                    Err(e) => {
                        let _ = std::fs::remove_file(disk.log_path(&game_id));
                        crate::live::error(&format!(
                            "partida {game_id}: não consegui gravar no disco: {e}; a partida segue só na memória até o disco voltar"
                        ));
                        Some(GameLog::unwritten(
                            disk,
                            meta,
                            setup,
                            Arc::clone(&self.heroes),
                            self.config.max_log_records,
                            header,
                        ))
                    }
                }
            }
        };

        {
            let mut inner = self.lock();
            for (i, (_, token)) in player_tokens.iter().enumerate() {
                inner
                    .tokens
                    .insert(token.clone(), (game_id.clone(), Seat::Hero(i as u8)));
            }
            inner
                .tokens
                .insert(spectator_token.clone(), (game_id.clone(), Seat::Spectator));
            inner.games.insert(
                game_id.clone(),
                Entry {
                    spectator_token: spectator_token.clone(),
                    slot: Slot::Unloaded,
                },
            );
        }

        let session = Session::new(&game, &st, options);
        let bot_side = (!bots.is_empty()).then(|| self.bot_side(&game, &game_id, &bots));
        let mut live = Live::resumed(
            game_id.clone(),
            game,
            st,
            session,
            hero_names,
            self.config.max_spectators,
        )
        .with_player_tokens(
            player_tokens
                .iter()
                .map(|(hero, token)| (hero.clone(), token.clone()))
                .collect(),
        )
        .with_override_timeout(self.config.override_timeout);
        if let Some(gamelog) = gamelog {
            live = live.with_log(gamelog);
        }
        if let Some(side) = bot_side {
            live = live.with_bots(side);
        }
        if let Some(config) = new.time_control {
            live = live.with_clock(config, None);
        }
        if let Some(text) = &self.config.text_log {
            let mut log = TextLog::open(text, &game_id);
            log.game_created(&new.red, &new.blue, &new.map_name);
            log.flush();
            live = live.with_text_log(log);
        }
        self.spawn_game(live);
        Ok(Created {
            game_id,
            player_tokens,
            spectator_token,
        })
    }
}

/// Quanto uma partida que ninguém abriu espera antes de ser apagada (`UNJOINED_GAME_TTL_SECONDS`).
pub const UNJOINED_TTL: Duration = Duration::from_secs(24 * 3600);
/// De quanto em quanto a limpeza roda (no Python: 5 min para as não abertas, 1 h para o resto).
pub const SWEEP_EVERY: Duration = Duration::from_secs(300);

/// O que uma limpeza fez.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Swept {
    /// Partidas sem jogada há mais que `GOA2_GAME_TTL_DAYS`: os tokens deixaram de valer e o
    /// `meta.json` foi apagado (o log fica como replay).
    pub stale: usize,
    /// Partidas que nenhum jogador abriu em 24 h: `meta.json` e log apagados (o log fica se há
    /// relatório de bug aberto ou link compartilhado).
    pub unjoined: usize,
    /// Logs de replay sem escrita há mais que `GOA2_REPLAY_TTL_DAYS`.
    pub replays: usize,
    /// Partidas terminadas e paradas há uma hora que saíram da memória (voltam do log).
    pub unloaded: usize,
}

/// Segundos desde 1970 de um instante de arquivo.
fn secs_of(time: std::time::SystemTime) -> f64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn mtime(path: &std::path::Path) -> Option<f64> {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .map(secs_of)
}

/// O que a limpeza vê de uma partida do índice.
struct Seen {
    id: String,
    connections: usize,
    finished: bool,
    idle: Duration,
    /// A fila e a geração, só das carregadas (para pedir a saída da memória).
    live: Option<(mpsc::Sender<Cmd>, u64)>,
}

impl Registry {
    /// A limpeza do disco, no relógio de parede. Ver `sweep_at`.
    pub async fn sweep(self: &Arc<Self>) -> Swept {
        self.sweep_at(store::now_secs()).await
    }

    /// A limpeza (`cleanup_stale_games`, `expire_unjoined_games`, `unload_idle_finished_games` e
    /// `cleanup_old_replays` do Python), com a hora dada em segundos desde 1970:
    ///
    /// 1. partida sem jogada (a hora do arquivo do log e do `meta.json`) há mais que
    ///    `game_ttl`: sai do índice e perde o `meta.json`; entrar, assistir e reconectar não contam;
    /// 2. partida que nenhum jogador abriu em 24 h, sem conexão e sem nenhuma jogada: sai do índice
    ///    e perde o `meta.json` e o log (o log fica se está preso por relatório aberto ou link);
    /// 3. log de replay sem escrita há mais que `replay_ttl`, de partida que já não existe e que não
    ///    está presa por relatório aberto ou link;
    /// 4. partida terminada e parada há uma hora: sai da memória (o log a traz de volta).
    ///
    /// Tudo o que mexe em arquivo roda fora das tarefas do runtime. Sem log (`store: None`) não há o
    /// que limpar.
    pub async fn sweep_at(self: &Arc<Self>, now: f64) -> Swept {
        let Some(disk) = self.config.store.clone() else {
            return Swept::default();
        };
        // A mesma porta de subir e descer partidas: nenhuma volta corre junto com a limpeza.
        let _gate = self.admission.lock().await;
        let seen: Vec<Seen> = self
            .lock()
            .games
            .iter()
            .map(|(id, entry)| match &entry.slot {
                Slot::Live {
                    commands,
                    stats,
                    generation,
                } => Seen {
                    id: id.clone(),
                    connections: stats.connections(),
                    finished: stats.finished(),
                    idle: stats.idle(),
                    live: (!commands.is_closed()).then(|| (commands.clone(), *generation)),
                },
                _ => Seen {
                    id: id.clone(),
                    connections: 0,
                    finished: false,
                    idle: Duration::ZERO,
                    live: None,
                },
            })
            .collect();

        let (game_ttl, replay_ttl) = (self.config.game_ttl, self.config.replay_ttl);
        let pinned = self.pinned_games();
        let ids: Vec<(String, usize, bool)> = seen
            .iter()
            .map(|s| (s.id.clone(), s.connections, s.finished))
            .collect();
        let disk_for_scan = disk.clone();
        let scanned = Registry::blocking(move || {
            let mut stale = Vec::new();
            let mut unjoined = Vec::new();
            for (id, connections, finished) in ids {
                let meta_path = disk_for_scan.meta_path(&id);
                let log_path = disk_for_scan.log_path(&id);
                let last = match (mtime(&meta_path), mtime(&log_path)) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    _ => None,
                };
                // O laço de 5 minutos do Python (a partida que ninguém abriu) roda antes do de 1 hora
                // (a idade): a que é as duas coisas sai como não aberta, e o log vai junto.
                if let Ok(meta) = Meta::read(&meta_path)
                    && !meta.joined
                    && connections == 0
                    && !finished
                    && meta.created_at <= now - UNJOINED_TTL.as_secs_f64()
                    // Uma jogada no log prova que alguém jogou: aí a partida não é "não aberta".
                    && store::read_log(&log_path).is_ok_and(|log| log.decisions.is_empty())
                {
                    unjoined.push(id);
                    continue;
                }
                // Sem arquivo é sem jogo (o Python também larga a partida sem save).
                if last.is_none_or(|t| game_ttl.is_some_and(|ttl| now - t > ttl.as_secs_f64())) {
                    stale.push(id);
                }
            }
            (stale, unjoined)
        })
        .await;
        let (stale, unjoined) = match scanned {
            Ok(found) => found,
            Err(why) => {
                live::error(&format!("limpeza: não consegui varrer o disco: {why}"));
                return Swept::default();
            }
        };

        // Primeiro o índice (os tokens deixam de valer), depois os arquivos.
        let gone: HashSet<String> = stale.iter().chain(&unjoined).cloned().collect();
        if !gone.is_empty() {
            let mut inner = self.lock();
            inner.games.retain(|id, _| !gone.contains(id));
            inner.tokens.retain(|_, (game, _)| !gone.contains(game));
        }
        let remaining: HashSet<String> = self.lock().games.keys().cloned().collect();
        let (stale_n, unjoined_n) = (stale.len(), unjoined.len());
        let text_log = self.config.text_log.clone();
        let deleted = Registry::blocking(move || {
            // O log de texto sai junto com a partida (o Python o apaga no reinício, como órfão).
            for id in stale.iter().chain(&unjoined) {
                if let Some(text) = &text_log {
                    text.delete(id);
                }
            }
            for id in &stale {
                if let Err(e) = std::fs::remove_file(disk.meta_path(id))
                    && e.kind() != std::io::ErrorKind::NotFound
                {
                    live::log(&format!("limpeza: {id}: não apaguei o meta.json: {e}"));
                }
            }
            for id in &unjoined {
                let _ = std::fs::remove_file(disk.meta_path(id));
                if !pinned.contains(id) {
                    let _ = std::fs::remove_file(disk.log_path(id));
                }
            }
            // Replays vencidos: por hora de escrita, fora os de partidas que ainda existem e os
            // presos por relatório aberto ou link.
            let mut replays = 0;
            if let Some(ttl) = replay_ttl
                && let Ok(entries) = std::fs::read_dir(&disk.replays)
            {
                for entry in entries.filter_map(Result::ok) {
                    let path = entry.path();
                    let Some(id) = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .and_then(|n| n.strip_suffix(".jsonl"))
                    else {
                        continue;
                    };
                    if pinned.contains(id) || remaining.contains(id) {
                        continue;
                    }
                    if mtime(&path).is_some_and(|t| now - t > ttl.as_secs_f64())
                        && std::fs::remove_file(&path).is_ok()
                    {
                        replays += 1;
                    }
                }
            }
            replays
        })
        .await
        .unwrap_or_else(|why| {
            live::error(&format!("limpeza: não consegui apagar os arquivos: {why}"));
            0
        });

        // As terminadas e paradas saem da memória.
        let mut unloaded = 0;
        for seen in seen {
            if gone.contains(&seen.id)
                || !seen.finished
                || seen.connections > 0
                || seen.idle < self.config.finished_idle
            {
                continue;
            }
            if let Some((commands, generation)) = &seen.live
                && self.evict(&seen.id, commands, *generation).await
            {
                unloaded += 1;
            }
        }
        let swept = Swept {
            stale: stale_n,
            unjoined: unjoined_n,
            replays: deleted,
            unloaded,
        };
        if swept != Swept::default() {
            live::info(&format!("limpeza: {swept:?}"));
        }
        swept
    }

    /// As partidas presas: com relatório de bug aberto ou link compartilhado (`open_report_game_ids`
    /// e `shared_game_ids` do Python). O log delas não é apagado.
    fn pinned_games(&self) -> HashSet<String> {
        let mut pinned = HashSet::new();
        if let Some(dir) = &self.config.bug_report_dir {
            pinned.extend(
                crate::bugs::list(dir, None)
                    .into_iter()
                    .filter(|r| r.status == "open")
                    .map(|r| r.game_id),
            );
        }
        if let Some(root) = &self.config.share_dir {
            pinned.extend(
                crate::shares::list(root)
                    .iter()
                    .filter_map(|s| s["game_id"].as_str().map(str::to_string)),
            );
        }
        pinned
    }

    /// A limpeza periódica, numa tarefa só. Um pânico numa rodada não derruba a seguinte.
    pub fn spawn_sweeper(self: &Arc<Self>, every: Duration) -> tokio::task::JoinHandle<()> {
        let registry = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                let round = Arc::clone(&registry);
                // Os rascunhos vencidos saem da memória (a conta é curta e não toca o disco).
                registry.drafts.sweep(store::now_secs());
                if let Err(e) = tokio::spawn(async move { round.sweep().await }).await {
                    live::error(&format!("limpeza: a rodada caiu: {e}"));
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_game(red: &str, blue: &str) -> NewGame {
        NewGame {
            map_name: "forgotten_island".into(),
            red: vec![red.into()],
            blue: vec![blue.into()],
            game_type: GameType::Long,
            cheats_enabled: false,
            player_names: vec![("Arien".into(), "  Maria da Silva Sauro Pereira  ".into())],
            time_control: None,
            bots: Vec::new(),
        }
    }

    #[test]
    fn star_table_names_match_the_hero_data() {
        let all = heroes().expect("dados embutidos");
        for (name, stars) in HERO_STARS {
            assert!(
                all.iter().any(|h| h.name == name),
                "{name} não está nos dados"
            );
            assert!((1..=4).contains(&stars));
        }
        let outside: Vec<&str> = all
            .iter()
            .map(|h| h.name.as_str())
            .filter(|n| !HERO_STARS.iter().any(|(s, _)| s == n))
            .collect();
        assert_eq!(
            outside,
            ["Knight", "Rogue"],
            "herói novo precisa de linha na tabela"
        );
    }

    #[test]
    fn metadata_lists_only_ready_heroes_in_table_order() {
        let reg = Registry::new(Config::default()).expect("registro");
        let meta = reg.hero_metadata();
        assert_eq!(meta.len(), reg.hero_names().len());
        let order: Vec<usize> = meta
            .iter()
            .map(|(n, _)| HERO_STARS.iter().position(|(s, _)| s == n).unwrap())
            .collect();
        assert!(
            order.windows(2).all(|w| w[0] < w[1]),
            "fora da ordem da tabela: {meta:?}"
        );
        assert!(meta.iter().all(|(n, _)| *n != "Cordelia"));
    }

    #[test]
    fn maps_are_sorted_and_include_the_two_lane_ones() {
        let reg = Registry::new(Config::default()).expect("registro");
        let maps = reg.map_names();
        assert!(maps.windows(2).all(|w| w[0] < w[1]));
        // A lista do Python: os `.json` do diretório de mapas, em ordem.
        assert_eq!(
            maps,
            [
                "across_the_river",
                "forgotten_island",
                "magma_and_ice",
                "narrow_passages",
                "vexing_cliffs",
                "vexing_cliffs_v2"
            ]
        );
    }

    /// A limpeza solta da memória a partida terminada e parada (e só ela): a que ainda tem conexão,
    /// a que não terminou e a que está parada há menos que o limite ficam.
    #[tokio::test]
    async fn the_sweep_unloads_only_finished_games_with_nobody_connected() {
        let config = Config {
            store: Some(crate::store::Store {
                replays: std::env::temp_dir().join(format!("goa2-sweep-r-{}", std::process::id())),
                games: std::env::temp_dir().join(format!("goa2-sweep-g-{}", std::process::id())),
            }),
            finished_idle: Duration::ZERO,
            test_seed: Some(3),
            ..Config::default()
        };
        let dirs = config.store.clone().expect("store");
        let reg = Registry::new(config).expect("registro");
        let mut ids = Vec::new();
        for _ in 0..3 {
            ids.push(
                reg.create(new_game("Arien", "Brogan"))
                    .await
                    .expect("cria")
                    .game_id,
            );
        }
        let stats = |id: &str| match &reg.lock().games[id].slot {
            Slot::Live { stats, .. } => Arc::clone(stats),
            _ => panic!("a partida devia estar na memória"),
        };
        // Terminada e sem conexão; terminada com uma conexão; sem terminar.
        stats(&ids[0]).touch(0, true);
        stats(&ids[1]).touch(1, true);
        stats(&ids[2]).touch(0, false);
        assert_eq!(reg.sweep().await.unloaded, 1);
        let slots: Vec<bool> = ids
            .iter()
            .map(|id| matches!(reg.lock().games[id].slot, Slot::Unloaded))
            .collect();
        assert_eq!(slots, [true, false, false]);
        // Quem foi solto volta do log no próximo acesso.
        assert!(reg.game(&ids[0]).await.is_ok());
        // Com o limite padrão (1 h), uma partida recém-terminada fica.
        let slow = Registry::new(Config {
            store: Some(dirs.clone()),
            ..Config::default()
        })
        .expect("registro");
        let id = slow
            .create(new_game("Arien", "Brogan"))
            .await
            .expect("cria")
            .game_id;
        if let Slot::Live { stats, .. } = &slow.lock().games[&id].slot {
            stats.touch(0, true);
        }
        assert_eq!(slow.sweep().await.unloaded, 0);
        let _ = std::fs::remove_dir_all(&dirs.replays);
        let _ = std::fs::remove_dir_all(&dirs.games);
    }

    #[tokio::test]
    async fn creation_validates_and_respects_the_game_ceiling() {
        let config = Config {
            max_games: Some(1),
            test_seed: Some(7),
            ..Config::default()
        };
        let reg = Registry::new(config).expect("registro");
        let bad_map = NewGame {
            map_name: "nao_existe".into(),
            ..new_game("Arien", "Brogan")
        };
        assert_eq!(
            reg.create(bad_map).await.err(),
            Some(CreateError::UnknownMap("nao_existe".into()))
        );
        assert!(matches!(
            reg.create(new_game("Arien", "Arien")).await,
            Err(CreateError::Invalid(m)) if m.contains("ID Collision")
        ));
        // Herói beta: existe no Python mas não é portado até sair oficialmente.
        assert!(matches!(
            reg.create(new_game("Arien", "Cordelia")).await,
            Err(CreateError::Invalid(m)) if m.contains("not playable")
        ));
        let created = reg.create(new_game("Arien", "Brogan")).await.expect("cria");
        assert_eq!(created.player_tokens.len(), 2);
        assert_eq!(
            reg.resolve_token(&created.spectator_token),
            Some((created.game_id.clone(), Seat::Spectator))
        );
        assert_eq!(
            reg.create(new_game("Arien", "Brogan")).await.err(),
            Some(CreateError::Full)
        );
    }

    /// Os mapas de duas faixas existem para 4 contra 4 e 5 contra 5: a criação os aceita.
    #[tokio::test]
    async fn two_lane_maps_take_four_and_five_heroes_a_side() {
        let reg = Registry::new(Config::default()).expect("registro");
        let team = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let big = |map: &str, red: &[&str], blue: &[&str]| NewGame {
            map_name: map.into(),
            red: team(red),
            blue: team(blue),
            ..new_game("Arien", "Brogan")
        };
        let five = reg
            .create(big(
                "magma_and_ice",
                &["Arien", "Wuk", "Tali", "Dodger", "Swift"],
                &["Brogan", "Mortimer", "Hanu", "Ignatia", "Emmitt"],
            ))
            .await
            .expect("5 contra 5 no Magma and Ice");
        assert_eq!(five.player_tokens.len(), 10);
        let four = reg
            .create(big(
                "across_the_river",
                &["Rowenna", "Misa", "Garrus", "Bain"],
                &["Tigerclaw", "Silverarrow", "Snorri", "Ursafar"],
            ))
            .await
            .expect("4 contra 4 no Across the River");
        assert_eq!(four.player_tokens.len(), 8);
    }
}
