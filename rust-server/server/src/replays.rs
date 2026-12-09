//! O visualizador de replays: o log de uma partida lido do disco e refeito até uma posição, com a
//! visão onisciente (`goa2/server/routes_replays.py`).
//!
//! **Nunca toca a partida viva.** Lê `replays/<id>.jsonl`, refaz do começo com o motor
//! (`goa2::engine::replay`) numa thread à parte e devolve a visão de `Viewer::All` (`reveal_all`):
//! as mãos e as cartas viradas de todos. Por isso as rotas só existem com `GOA2_REPLAY_API` ou
//! `GOA2_ADMIN_TOKEN` (`config::Admin`), e o link compartilhado, que mostra a mesma visão a quem não
//! é administrador, é um arquivo assado de uma partida **que já acabou** (`shares.rs`).
//!
//! O Python guarda até 8 cursores refeitos em memória; aqui não há cache: refazer custa de 3 a 15
//! microssegundos por decisão, e um `State` guardado é memória que não tem teto por pedido.

use crate::store::{self, Log};
use goa2::data::HeroDef;
use goa2::domain::board::{Board, Team};
use goa2::domain::state::{Game, State};
use goa2::domain::view::{self, Viewer};
use goa2::engine::clock::TimeControl;
use goa2::engine::replay::{self, ReplayError};
use goa2::engine::session::GameOptions;
use serde::de::{MapAccess, Visitor};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use std::fmt;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

/// Um objeto JSON que guarda cada valor como o texto que veio: a ordem das chaves e os números
/// grandes saem exatamente como entraram. Precisa porque a semente da partida tem 128 bits e o
/// `Value` do `serde_json` só guarda números até 64.
#[derive(Debug, Default)]
pub struct RawObject(Vec<(String, Box<RawValue>)>);

impl RawObject {
    pub fn parse(text: &str) -> Result<RawObject, serde_json::Error> {
        serde_json::from_str(text)
    }

    pub fn get(&self, key: &str) -> Option<&RawValue> {
        self.0
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| &**v)
    }

    /// O valor como `Value`, para os campos pequenos (nunca a semente).
    pub fn value(&self, key: &str) -> Option<Value> {
        self.get(key)
            .and_then(|v| serde_json::from_str(v.get()).ok())
    }

    pub fn push(&mut self, key: &str, value: Box<RawValue>) {
        self.0.push((key.to_string(), value));
    }
}

/// O texto JSON de um valor, como `Box<RawValue>`.
pub fn raw<T: Serialize>(value: &T) -> Box<RawValue> {
    serde_json::value::to_raw_value(value).unwrap_or_else(|_| RawValue::NULL.to_owned())
}

impl<'de> Deserialize<'de> for RawObject {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<RawObject, D::Error> {
        struct Items;
        impl<'de> Visitor<'de> for Items {
            type Value = RawObject;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<RawObject, A::Error> {
                let mut items = Vec::new();
                while let Some(entry) = map.next_entry::<String, Box<RawValue>>()? {
                    items.push(entry);
                }
                Ok(RawObject(items))
            }
        }
        deserializer.deserialize_map(Items)
    }
}

impl Serialize for RawObject {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.0.len()))?;
        for (key, value) in &self.0 {
            map.serialize_entry(key, value)?;
        }
        map.end()
    }
}

/// Um id de partida que vira nome de arquivo: o Python recusa `/`, `\` e o que começa com `.`
/// (`_replay_candidate_path`); aqui também o texto vazio e o byte nulo.
pub fn safe_id(id: &str) -> bool {
    !id.is_empty() && !id.contains(['/', '\\', '\0']) && !id.starts_with('.')
}

/// O log inteiro de uma partida: o cabeçalho como foi gravado e as decisões.
pub struct Loaded {
    pub header: RawObject,
    pub log: Log,
}

pub enum LoadError {
    /// Não há arquivo.
    Missing,
    /// O arquivo não se lê (sem cabeçalho, linha que não é JSON...): 422 com o texto.
    Bad(String),
}

pub fn load(path: &Path) -> Result<Loaded, LoadError> {
    if !path.is_file() {
        return Err(LoadError::Missing);
    }
    let log = store::read_log(path).map_err(LoadError::Bad)?;
    let header = RawObject::parse(&log.header).map_err(|e| LoadError::Bad(e.to_string()))?;
    Ok(Loaded { header, log })
}

/// `{index, type, r, t, hero, card, sel}` de uma decisão: o que o visualizador mostra de cada uma.
pub fn decision_summary(index: usize, d: &Value) -> Value {
    let field = |key: &str| d.get(key).cloned().unwrap_or(Value::Null);
    json!({
        "index": index,
        "type": field("type"),
        "r": field("r"),
        "t": field("t"),
        "hero": field("hero"),
        "card": field("card"),
        "sel": field("sel"),
    })
}

/// `GET /replays/{id}`: o cabeçalho e a lista das decisões **cruas** (com os `ov_rewind`).
#[derive(Serialize)]
pub struct Meta<'a> {
    pub setup: &'a RawObject,
    pub decisions: Vec<Value>,
}

pub fn meta(loaded: &Loaded) -> Meta<'_> {
    Meta {
        setup: &loaded.header,
        decisions: loaded
            .log
            .decisions
            .iter()
            .enumerate()
            .map(|(i, d)| decision_summary(i, d))
            .collect(),
    }
}

/// `index_for_round_turn`: quantas decisões aplicar para chegar ao começo da rodada `round` (e do
/// turno `turn`): a posição da primeira decisão nesse momento ou depois dele; passou do fim, o
/// tamanho da lista.
pub fn index_for_round_turn(decisions: &[Value], round: i64, turn: Option<i64>) -> usize {
    let at_or_after = |d: &Value| {
        let r = d.get("r").and_then(Value::as_i64).unwrap_or(0);
        if r != round {
            return r > round;
        }
        match turn {
            None => true,
            Some(turn) => d.get("t").and_then(Value::as_i64).unwrap_or(0) >= turn,
        }
    };
    decisions
        .iter()
        .position(at_or_after)
        .unwrap_or(decisions.len())
}

/// `GET /replays`: uma linha por log, do mais novo para o mais velho. Lê cada arquivo em fluxo (o
/// cabeçalho e a contagem de linhas), sem guardar nenhum inteiro; `cap` limita quantos saem.
pub fn list(dir: &Path, cap: Option<usize>) -> Vec<RawObject> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<(f64, RawObject)> = Vec::new();
    for path in entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jsonl"))
    {
        let Some(entry) = list_entry(&path) else {
            continue;
        };
        // `created_at or 0`: ausente, nulo ou zero valem 0.
        let created = entry
            .value("created_at")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        found.push((created, entry));
    }
    // Estável e decrescente: empate fica na ordem em que a pasta listou, como o `sort(reverse=True)`.
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let take = cap.unwrap_or(found.len());
    found.into_iter().take(take).map(|(_, e)| e).collect()
}

fn list_entry(path: &Path) -> Option<RawObject> {
    let mut lines = BufReader::new(File::open(path).ok()?).lines();
    let header = RawObject::parse(&lines.next()?.ok()?).ok()?;
    if header.value("type").as_ref().and_then(Value::as_str) != Some("setup") {
        return None;
    }
    // `sum(1 for line in fh if line.strip())`: toda linha não vazia depois do cabeçalho, inclusive
    // a telemetria do relógio.
    let mut records = 0usize;
    for line in lines {
        if !line.ok()?.trim().is_empty() {
            records += 1;
        }
    }
    let stem = path.file_stem()?.to_str()?;
    let or = |key: &str, default: Value| {
        header
            .get(key)
            .map_or_else(|| raw(&default), ToOwned::to_owned)
    };
    let mut entry = RawObject::default();
    entry.push("game_id", or("game_id", json!(stem)));
    entry.push("map", or("map", Value::Null));
    entry.push("red", or("red", json!([])));
    entry.push("blue", or("blue", json!([])));
    entry.push("player_names", or("player_names", json!({})));
    entry.push("game_type", or("game_type", Value::Null));
    entry.push("cheats", or("cheats", json!(false)));
    entry.push("seed", or("seed", Value::Null));
    entry.push("engine", or("engine", Value::Null));
    entry.push("created_at", or("created_at", Value::Null));
    entry.push("num_decisions", raw(&records));
    Some(entry)
}

/// `winner_of(state) is not None`: a partida tem vencedor (o herói sozinho ou o time).
pub fn has_winner(st: &State) -> bool {
    st.individual_winner.is_some() || st.winner.is_some()
}

/// O `winner` do corpo de uma posição (`winner_of`): o id do herói que venceu sozinho, senão o time
/// (`RED`/`BLUE`), senão `null`. É o campo do estado, sem olhar a fase.
pub fn winner_value(game: &Game, st: &State) -> Value {
    if let Some(hero) = st.individual_winner {
        return game
            .heroes
            .get(hero as usize)
            .map_or(Value::Null, |h| json!(h.id));
    }
    match st.winner {
        None => Value::Null,
        Some(Team::Red) => json!("RED"),
        Some(Team::Blue) => json!("BLUE"),
    }
}

/// `state_body`: `{view, position, winner}` de uma posição. A visão é a onisciente. O corpo do
/// replay e o do compartilhamento saem desta função, então são iguais para o mesmo índice.
pub fn state_body(
    game: &Game,
    st: &State,
    index: usize,
    total: usize,
    time_control: Option<&TimeControl>,
) -> Value {
    let mut position = Map::with_capacity(4);
    position.insert("decision_index".into(), json!(index));
    position.insert("round".into(), json!(st.round));
    position.insert("turn".into(), json!(st.turn));
    position.insert("total_decisions".into(), json!(total));
    let mut body = Map::with_capacity(3);
    let mut view = view::build(game, st, Viewer::All);
    // `build_session_from_setup`: o replay guarda as regras do relógio para inspeção (`time_control`
    // da visão), mas não o relógio em si (`clock` fica nulo).
    if let (Some(time_control), Some(fields)) = (time_control, view.as_object_mut()) {
        fields.insert("time_control".into(), time_control.to_json());
    }
    body.insert("view".into(), view);
    body.insert("position".into(), Value::Object(position));
    body.insert("winner".into(), winner_value(game, st));
    Value::Object(body)
}

/// A posição pedida: `?decision=N`, `?round=R[&turn=T]` ou o fim da partida.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Decision(i64),
    RoundTurn { round: i64, turn: Option<i64> },
    End,
}

impl Target {
    /// `decision` vence `round`, que vence o fim; o índice fica entre 0 e `total`.
    pub fn index(self, decisions: &[Value]) -> usize {
        let total = decisions.len();
        let wanted = match self {
            Target::Decision(n) => n,
            Target::RoundTurn { round, turn } => {
                index_for_round_turn(decisions, round, turn) as i64
            }
            Target::End => total as i64,
        };
        wanted.clamp(0, total as i64) as usize
    }
}

/// `GET /replays/{id}/state`: refaz a partida até a posição e devolve o corpo. Em erro, o texto do
/// 422 do Python.
pub fn state_at(
    loaded: &Loaded,
    target: Target,
    board: Board,
    heroes: &[HeroDef],
) -> Result<Value, String> {
    let decisions = &loaded.log.decisions;
    let index = target.index(decisions);
    // `replay::rewind(.., to, ..)` é "a partida depois dos primeiros `to` registros crus, com os
    // `ov_rewind` resolvidos": a posição do cursor do Python. A sessão tem o desfazer ligado,
    // como a do Python (`create_rollback_snapshots`), para o `rollback` do log se refazer.
    let replayed = replay::rewind(
        &loaded.log.setup,
        decisions,
        index,
        board,
        heroes,
        GameOptions { undo: true },
    )
    .map_err(|e| reconstruction_failed(index, &e))?;
    Ok(state_body(
        &replayed.game,
        &replayed.st,
        index,
        decisions.len(),
        loaded.log.setup.time_control.as_ref(),
    ))
}

/// O texto do 422 de uma reconstrução que falhou.
pub fn reconstruction_failed(cursor: usize, error: &ReplayError) -> String {
    let at = match error {
        ReplayError::Record {
            index: Some(at), ..
        } => *at,
        _ => cursor,
    };
    format!("Replay reconstruction failed at decision {at}: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_raw_object_keeps_order_and_a_128_bit_seed() {
        let text = r#"{"v":1,"seed":340282366920938463463374607431768199110,"red":["Arien"],"created_at":1765180000.5}"#;
        let object = RawObject::parse(text).unwrap();
        assert_eq!(serde_json::to_string(&object).unwrap(), text);
        assert_eq!(object.value("red").unwrap(), json!(["Arien"]));
        assert_eq!(
            object.get("seed").unwrap().get(),
            "340282366920938463463374607431768199110"
        );
        assert!(object.get("nope").is_none());
    }

    #[test]
    fn round_and_turn_find_the_first_decision_at_or_after() {
        let d = |r: i64, t: i64| json!({"type": "pass", "r": r, "t": t});
        let log = vec![d(1, 1), d(1, 1), d(1, 2), d(2, 1), d(2, 3)];
        assert_eq!(index_for_round_turn(&log, 1, None), 0);
        assert_eq!(index_for_round_turn(&log, 1, Some(2)), 2);
        assert_eq!(index_for_round_turn(&log, 2, None), 3);
        // Um momento que não houve cai na decisão seguinte, não no fim.
        assert_eq!(index_for_round_turn(&log, 2, Some(2)), 4);
        assert_eq!(index_for_round_turn(&log, 3, None), 5);
        assert_eq!(Target::Decision(99).index(&log), 5);
        assert_eq!(Target::Decision(-4).index(&log), 0);
        assert_eq!(Target::End.index(&log), 5);
        assert_eq!(
            Target::RoundTurn {
                round: 2,
                turn: None
            }
            .index(&log),
            3
        );
    }

    #[test]
    fn ids_that_could_leave_the_folder_are_refused() {
        assert!(safe_id("abc123"));
        for bad in ["", ".hidden", "..", "a/b", "a\\b", "a\0b"] {
            assert!(!safe_id(bad), "{bad:?}");
        }
    }
}
