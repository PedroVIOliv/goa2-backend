//! O registro de partidas: quem existe, que token abre que partida, e a criação.
//!
//! Só memória (a fatia F5 acrescenta o log e a volta depois de reinício). O `Mutex` é curto e
//! nunca fica preso durante um `await`: serve só para achar a fila de comandos de uma partida.

use crate::config::Config;
use crate::ids;
use crate::live::{self, Cmd, Live, Seat};
use goa2::data::{HeroDef, heroes};
use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game};
use goa2::domain::wire::Events;
use goa2::effects::hero_is_ready;
use goa2::engine::session::GameOptions;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::mpsc;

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

/// Mapas com mais de uma faixa só dão para jogar quando o empurrão de onda de várias faixas
/// (`CheckLanePushStep`) for portado: antes disso a partida pararia num `not_ported!` no fim da
/// primeira rodada. Troque para `true` quando entrar.
pub const MULTI_LANE_MAPS_PLAYABLE: bool = false;

/// O que o `POST /games` pede, já validado quanto ao formato.
pub struct NewGame {
    pub map_name: String,
    pub red: Vec<String>,
    pub blue: Vec<String>,
    pub game_type: GameType,
    /// `{nome do herói: nome do jogador}`, como veio.
    pub player_names: Vec<(String, String)>,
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

#[derive(Clone)]
struct Entry {
    commands: mpsc::Sender<Cmd>,
    spectator_token: String,
}

#[derive(Default)]
struct Inner {
    games: HashMap<String, Entry>,
    /// token → (partida, lugar).
    tokens: HashMap<String, (String, Seat)>,
}

pub struct Registry {
    pub config: Config,
    heroes: Vec<HeroDef>,
    /// Nomes dos heróis prontos, na ordem do arquivo de dados. Só os da tabela de dificuldade, que
    /// são os heróis de verdade: `Knight` e `Rogue` (peças de teste dos dados) não são oferecidos.
    ready: Vec<String>,
    boards: Vec<(String, Board)>,
    inner: Mutex<Inner>,
    next_conn: AtomicU64,
}

fn text_pt(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl Registry {
    /// Lê os heróis e os mapas embutidos uma vez. Falha só se os dados embutidos estiverem ruins.
    pub fn new(config: Config) -> Result<Arc<Registry>, String> {
        let heroes = heroes().map_err(text_pt)?;
        let ready = heroes
            .iter()
            .filter(|h| HERO_STARS.iter().any(|(name, _)| *name == h.name))
            .filter(|h| hero_is_ready(h).unwrap_or(false))
            .map(|h| h.name.clone())
            .collect();
        let mut boards = Vec::new();
        for (name, _) in goa2::domain::board::BUILTIN_MAPS {
            boards.push((name.to_string(), Board::builtin(name).map_err(text_pt)?));
        }
        boards.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(Arc::new(Registry {
            config,
            heroes,
            ready,
            boards,
            inner: Mutex::new(Inner::default()),
            next_conn: AtomicU64::new(1),
        }))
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

    /// `GET /drafts/maps`: os mapas jogáveis, em ordem alfabética.
    pub fn map_names(&self) -> Vec<&str> {
        self.boards
            .iter()
            .filter(|(_, b)| MULTI_LANE_MAPS_PLAYABLE || b.lanes.len() == 1)
            .map(|(n, _)| n.as_str())
            .collect()
    }

    /// O mapa existe (jogável ou não): `POST /games` responde 404 se não.
    pub fn has_map(&self, name: &str) -> bool {
        self.boards.iter().any(|(n, _)| n == name)
    }

    /// O número da próxima conexão.
    pub fn next_conn_id(&self) -> u64 {
        self.next_conn.fetch_add(1, Ordering::Relaxed)
    }

    /// `registry.resolve_token`: de que partida e lugar é o token.
    pub fn resolve_token(&self, token: &str) -> Option<(String, Seat)> {
        self.lock().tokens.get(token).cloned()
    }

    /// A fila de comandos de uma partida.
    pub fn game(&self, game_id: &str) -> Option<mpsc::Sender<Cmd>> {
        self.lock().games.get(game_id).map(|e| e.commands.clone())
    }

    /// O token de espectador da partida.
    pub fn spectator_token(&self, game_id: &str) -> Option<String> {
        self.lock()
            .games
            .get(game_id)
            .map(|e| e.spectator_token.clone())
    }

    fn remove(&self, game_id: &str) {
        let mut inner = self.lock();
        inner.games.remove(game_id);
        inner.tokens.retain(|_, (g, _)| g != game_id);
    }

    /// `POST /games`: cria a partida e põe a tarefa dela no ar. Tem de rodar dentro de um runtime
    /// do tokio.
    pub fn create(self: &Arc<Self>, new: NewGame) -> Result<Created, CreateError> {
        let board = self
            .boards
            .iter()
            .find(|(n, _)| *n == new.map_name)
            .map(|(_, b)| b.clone())
            .ok_or_else(|| CreateError::UnknownMap(new.map_name.clone()))?;
        if board.lanes.len() > 1 && !MULTI_LANE_MAPS_PLAYABLE {
            return Err(CreateError::Invalid(format!(
                "Map '{}' is not playable on this server yet",
                new.map_name
            )));
        }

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
        let (game, mut st) = create_game(board, &self.heroes, &red, &blue, new.game_type, seed)
            .map_err(|e| CreateError::Invalid(e.to_string()))?;
        st.events = Events::on();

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

        let (tx, rx) = mpsc::channel(self.config.command_queue);
        let mut inner = self.lock();
        if self
            .config
            .max_games
            .is_some_and(|max| inner.games.len() >= max)
        {
            return Err(CreateError::Full);
        }
        // O `game_id` são os 12 primeiros dígitos da semente, como no Python; com semente de
        // teste (a mesma em toda partida) sai sorteado.
        let mut game_id = ids::hex(seed)[..12].to_string();
        while self.config.test_seed.is_some() && inner.games.contains_key(&game_id) {
            game_id = ids::hex(ids::uuid4().map_err(CreateError::internal)?)[..12].to_string();
        }
        if inner.games.contains_key(&game_id) {
            return Err(CreateError::Invalid("game id already in use".into()));
        }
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
                commands: tx,
                spectator_token: spectator_token.clone(),
            },
        );
        drop(inner);

        let live = Live::new(
            game_id.clone(),
            game,
            st,
            hero_names,
            self.config.max_spectators,
            GameOptions {
                undo: self.config.undo,
            },
        );
        // Se a tarefa da partida morrer por um pânico fora da transação do comando, a partida sai
        // do registro e as conexões fecham; as outras partidas nem ficam sabendo.
        let registry = Arc::clone(self);
        let id = game_id.clone();
        tokio::spawn(async move {
            if let Err(e) = tokio::spawn(live::run(live, rx)).await {
                live::log(&format!("a tarefa da partida {id} caiu: {e}"));
            }
            registry.remove(&id);
        });
        Ok(Created {
            game_id,
            player_tokens,
            spectator_token,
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
            player_names: vec![("Arien".into(), "  Maria da Silva Sauro Pereira  ".into())],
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
    fn maps_are_sorted_and_single_lane_only() {
        let reg = Registry::new(Config::default()).expect("registro");
        let maps = reg.map_names();
        assert!(maps.windows(2).all(|w| w[0] < w[1]));
        assert!(maps.contains(&"forgotten_island"));
        assert!(
            !maps.contains(&"across_the_river"),
            "mapa de várias faixas ainda não joga"
        );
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
            reg.create(bad_map).err(),
            Some(CreateError::UnknownMap("nao_existe".into()))
        );
        assert!(matches!(
            reg.create(new_game("Arien", "Arien")),
            Err(CreateError::Invalid(m)) if m.contains("ID Collision")
        ));
        // Herói que existe no Python mas ainda não no Rust.
        assert!(matches!(
            reg.create(new_game("Arien", "Emmitt")),
            Err(CreateError::Invalid(m)) if m.contains("not playable")
        ));
        let created = reg.create(new_game("Arien", "Brogan")).expect("cria");
        assert_eq!(created.player_tokens.len(), 2);
        assert_eq!(
            reg.resolve_token(&created.spectator_token),
            Some((created.game_id.clone(), Seat::Spectator))
        );
        assert_eq!(
            reg.create(new_game("Arien", "Brogan")).err(),
            Some(CreateError::Full)
        );
    }
}
