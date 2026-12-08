//! Dados dos heróis, lidos de `data/heroes.json` (exportado do Python por
//! `tools/conferencia/export_heroes.py`) e embutidos no binário. Nada aqui muda durante a
//! partida.

use crate::error::DataError;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Tier {
    I,
    Ii,
    Iii,
    Iv,
    Untiered,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Color {
    Gold,
    Silver,
    Red,
    Blue,
    Green,
    Purple,
}

impl Color {
    /// `CardColor.value`.
    pub fn name(self) -> &'static str {
        match self {
            Color::Gold => "GOLD",
            Color::Silver => "SILVER",
            Color::Red => "RED",
            Color::Blue => "BLUE",
            Color::Green => "GREEN",
            Color::Purple => "PURPLE",
        }
    }

    /// `VALID_COLORS` de `ChooseCardColorStep` e `GuessCardColorStep`: as cinco cores de carta
    /// que se pode nomear, em ordem alfabética (a ultimate roxa fica de fora).
    pub const NAMEABLE: [Color; 5] = [
        Color::Blue,
        Color::Gold,
        Color::Green,
        Color::Red,
        Color::Silver,
    ];

    /// `CardColor(texto)`: `None` se o texto não é uma cor.
    pub fn from_name(text: &str) -> Option<Color> {
        [
            Color::Gold,
            Color::Silver,
            Color::Red,
            Color::Blue,
            Color::Green,
            Color::Purple,
        ]
        .into_iter()
        .find(|c| c.name() == text)
    }
}

/// `RuneType` (`domain/models/enums.py`), as runas do Snorri. A ordem é a da definição do enum
/// no Python (`for rune in RuneType`), que decide a ordem das opções.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Rune {
    Axe,
    Bird,
    Anvil,
    Horn,
}

impl Rune {
    pub const ALL: [Rune; 4] = [Rune::Axe, Rune::Bird, Rune::Anvil, Rune::Horn];

    /// `RuneType.value`.
    pub fn name(self) -> &'static str {
        match self {
            Rune::Axe => "axe",
            Rune::Bird => "bird",
            Rune::Anvil => "anvil",
            Rune::Horn => "horn",
        }
    }

    /// `rune.value.title()`: o texto da opção.
    pub fn title(self) -> &'static str {
        match self {
            Rune::Axe => "Axe",
            Rune::Bird => "Bird",
            Rune::Anvil => "Anvil",
            Rune::Horn => "Horn",
        }
    }

    /// `RuneType(texto)`: `None` se o texto não é uma runa.
    pub fn from_name(text: &str) -> Option<Rune> {
        Rune::ALL.into_iter().find(|r| r.name() == text)
    }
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

/// `PassiveTrigger` (`domain/models/enums.py`): quando uma passiva pode disparar.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    BeforeDefense,
    BeforeAttack,
    BeforeMovement,
    BeforeSkill,
    BeforePrepareSpellbook,
    BeforeAction,
    AfterBasicSkill,
    AfterBasicAction,
    AfterAttack,
    AfterMovement,
    AfterPush,
    AfterPlaceMarker,
    AfterCardDiscard,
    AfterPrimaryAction,
    AfterResolveCard,
    AfterLaugh,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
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

impl CardState {
    /// `CardState.value`.
    pub fn name(self) -> &'static str {
        match self {
            CardState::Hand => "HAND",
            CardState::Deck => "DECK",
            CardState::Discard => "DISCARD",
            CardState::Unresolved => "UNRESOLVED",
            CardState::Resolved => "RESOLVED",
            CardState::Item => "ITEM",
            CardState::Passive => "PASSIVE",
            CardState::Retired => "RETIRED",
            CardState::Spellbook => "SPELLBOOK",
            CardState::OutsideSpellbook => "OUTSIDE_SPELLBOOK",
        }
    }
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
    /// `Hero.title`: nenhum herói dos dados tem (o `null` sai na visão).
    #[serde(default)]
    pub title: Option<String>,
    /// `get_hero_difficulty_stars`: as estrelas de dificuldade (0 a 5).
    #[serde(default)]
    pub difficulty_stars: u8,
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

/// O que só o frontend usa de uma carta: o texto impresso e a imagem. `spell_rank` é só dos
/// feitiços (`SpellCard.spell_rank`).
#[derive(Debug, Default, Deserialize)]
pub struct CardPrint {
    #[serde(default)]
    pub effect_text: Option<String>,
    #[serde(default)]
    pub image_id: Option<String>,
    #[serde(default)]
    pub spell_rank: Option<u8>,
}

/// O texto e a imagem de uma carta dos heróis embutidos, pelo id dela. Ficam fora do `CardDef`
/// e só são lidos na primeira consulta: o treino nunca os usa, e dentro do `CardDef` a régua
/// de 07/12 caía de 1,5% a 2,5%.
// ponytail: só as cartas de `data/heroes.json`; heróis vindos de outro arquivo
// (`heroes_from_json`) saem sem texto. Se isso for preciso, a tabela passa a vir junto deles.
pub fn card_print(id: &str) -> Option<&'static CardPrint> {
    #[derive(Deserialize)]
    struct Card {
        id: String,
        #[serde(flatten)]
        print: CardPrint,
    }
    #[derive(Deserialize)]
    struct Hero {
        deck: Vec<Card>,
        #[serde(default)]
        spells: Vec<Card>,
        ultimate_card: Option<Card>,
    }
    #[derive(Deserialize)]
    struct File {
        heroes: Vec<Hero>,
    }
    static TABLE: OnceLock<HashMap<String, CardPrint>> = OnceLock::new();
    let table = TABLE.get_or_init(|| {
        // Um JSON inválido já é erro em `heroes()`; aqui a tabela só fica vazia.
        let file: Option<File> = serde_json::from_str(include_str!("../data/heroes.json")).ok();
        let heroes = file.into_iter().flat_map(|f| f.heroes);
        heroes
            .flat_map(|h| h.deck.into_iter().chain(h.spells).chain(h.ultimate_card))
            .map(|c| (c.id, c.print))
            .collect()
    });
    table.get(id)
}

/// Os heróis embutidos no binário (`data/heroes.json`).
pub fn heroes() -> Result<Vec<HeroDef>, DataError> {
    heroes_from_json(
        include_str!("../data/heroes.json"),
        "data/heroes.json (embutido)",
    )
}

/// Heróis no formato de `data/heroes.json`. `name` diz de onde o texto veio, para a mensagem
/// de erro.
pub fn heroes_from_json(text: &str, name: &str) -> Result<Vec<HeroDef>, DataError> {
    let f: HeroesFile = serde_json::from_str(text).map_err(|source| DataError::Json {
        name: name.to_string(),
        source,
    })?;
    Ok(f.heroes)
}
