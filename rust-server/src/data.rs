//! Dados dos heróis, lidos de `data/heroes.json` (exportado do Python por
//! `tools/conferencia/export_heroes.py`). Nada aqui muda durante a partida.

use crate::error::DataError;
use serde::Deserialize;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Tier {
    I,
    Ii,
    Iii,
    Iv,
    Untiered,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Color {
    Gold,
    Silver,
    Red,
    Blue,
    Green,
    Purple,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Action {
    Movement,
    Attack,
    Skill,
    Defense,
    DefenseSkill,
    Hold,
    Clear,
    FastTravel,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Action::Movement => "MOVEMENT",
            Action::Attack => "ATTACK",
            Action::Skill => "SKILL",
            Action::Defense => "DEFENSE",
            Action::DefenseSkill => "DEFENSE_SKILL",
            Action::Hold => "HOLD",
            Action::Clear => "CLEAR",
            Action::FastTravel => "FAST_TRAVEL",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Stat {
    Attack,
    Defense,
    Movement,
    Initiative,
    Range,
    Radius,
}

impl Stat {
    pub fn name(self) -> &'static str {
        match self {
            Stat::Attack => "ATTACK",
            Stat::Defense => "DEFENSE",
            Stat::Movement => "MOVEMENT",
            Stat::Initiative => "INITIATIVE",
            Stat::Range => "RANGE",
            Stat::Radius => "RADIUS",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CardState {
    Hand,
    Deck,
    Discard,
    Unresolved,
    Resolved,
    Item,
    Passive,
    Retired,
    Spellbook,
    OutsideSpellbook,
}

#[derive(Clone, Debug, Deserialize)]
pub struct CardDef {
    pub id: String,
    pub name: String,
    pub tier: Tier,
    pub color: Option<Color>,
    pub initiative: i8,
    pub primary_action: Option<Action>,
    pub primary_action_value: Option<i8>,
    /// Na ordem do Python (o dicionário guarda a ordem; HOLD, FAST_TRAVEL e CLEAR entram
    /// depois das impressas).
    #[serde(deserialize_with = "ordered_actions")]
    pub secondary_actions: Vec<(Action, i8)>,
    pub effect_id: String,
    #[serde(default)]
    pub is_ranged: bool,
    pub range_value: Option<i8>,
    pub radius_value: Option<i8>,
    pub item: Option<Stat>,
    #[serde(default)]
    pub starts_in_deck: bool,
    /// Estado inicial na definição (a ultimate já vem PASSIVE).
    pub state: CardState,
    pub is_facedown: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HeroDef {
    pub id: String,
    pub name: String,
    pub deck: Vec<CardDef>,
    #[serde(default)]
    pub spells: Vec<CardDef>,
    pub ultimate_card: Option<CardDef>,
    #[serde(default)]
    pub piece_supply: u8,
}

fn ordered_actions<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<(Action, i8)>, D::Error> {
    let m = serde_json::Map::<String, serde_json::Value>::deserialize(d)?;
    m.into_iter()
        .map(|(k, v)| {
            let a: Action = serde_json::from_value(serde_json::Value::String(k))
                .map_err(serde::de::Error::custom)?;
            let n = v
                .as_i64()
                .ok_or_else(|| serde::de::Error::custom("valor de ação"))?;
            Ok((a, n as i8))
        })
        .collect()
}

#[derive(Deserialize)]
struct HeroesFile {
    heroes: Vec<HeroDef>,
}

/// Os heróis de um arquivo no formato de `data/heroes.json`.
pub fn load_heroes(path: &std::path::Path) -> Result<Vec<HeroDef>, DataError> {
    let text = std::fs::read_to_string(path).map_err(|source| DataError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    heroes_from_json(&text, &path.display().to_string())
}

/// `name` diz de onde o texto veio, para a mensagem de erro.
pub fn heroes_from_json(text: &str, name: &str) -> Result<Vec<HeroDef>, DataError> {
    let f: HeroesFile = serde_json::from_str(text).map_err(|source| DataError::Json {
        name: name.to_string(),
        source,
    })?;
    Ok(f.heroes)
}
