//! Hero data, read from `data/heroes.json` (exported from Python by
//! `tools/conferencia/export_heroes.py`) and embedded in the binary. Nothing here changes during
//! the game.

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

    /// `VALID_COLORS` of `ChooseCardColorStep` and `GuessCardColorStep`: the five card colors
    /// that can be named, in alphabetical order (the purple ultimate is left out).
    pub const NAMEABLE: [Color; 5] = [
        Color::Blue,
        Color::Gold,
        Color::Green,
        Color::Red,
        Color::Silver,
    ];

    /// `CardColor(text)`: `None` if the text is not a color.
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

/// `RuneType` (`domain/models/enums.py`), Snorri's runes. The order is the enum's definition order
/// in Python (`for rune in RuneType`), which decides the order of the options.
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

    /// `rune.value.title()`: the option's text.
    pub fn title(self) -> &'static str {
        match self {
            Rune::Axe => "Axe",
            Rune::Bird => "Bird",
            Rune::Anvil => "Anvil",
            Rune::Horn => "Horn",
        }
    }

    /// `RuneType(text)`: `None` if the text is not a rune.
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

/// `PassiveTrigger` (`domain/models/enums.py`): when a passive can trigger.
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
    /// In Python's order (the dictionary keeps the order; HOLD, FAST_TRAVEL and CLEAR come
    /// after the printed ones).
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
    /// Initial state in the definition (the ultimate already starts PASSIVE).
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
    /// `Hero.title`: no hero in the data has one (the `null` shows up in the view).
    #[serde(default)]
    pub title: Option<String>,
    /// `get_hero_difficulty_stars`: the difficulty stars (0 to 5).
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
                .ok_or_else(|| serde::de::Error::custom("action value"))?;
            Ok((a, n as i8))
        })
        .collect()
}

#[derive(Deserialize)]
struct HeroesFile {
    heroes: Vec<HeroDef>,
}

/// What only the frontend uses of a card: the printed text and the image. `spell_rank` belongs only to
/// spells (`SpellCard.spell_rank`).
#[derive(Debug, Default, Deserialize)]
pub struct CardPrint {
    #[serde(default)]
    pub effect_text: Option<String>,
    #[serde(default)]
    pub image_id: Option<String>,
    #[serde(default)]
    pub spell_rank: Option<u8>,
}

/// The text and image of a card of the embedded heroes, by its id. They stay out of `CardDef`
/// and are only read on the first lookup: training never uses them, and inside `CardDef` the
/// 07/12 benchmark dropped 1.5% to 2.5%.
// ponytail: only the cards in `data/heroes.json`; heroes coming from another file
// (`heroes_from_json`) come out without text. If that is needed, the table will come along with them.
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
        // An invalid JSON is already an error in `heroes()`; here the table just stays empty.
        let file: Option<File> = serde_json::from_str(include_str!("../data/heroes.json")).ok();
        let heroes = file.into_iter().flat_map(|f| f.heroes);
        heroes
            .flat_map(|h| h.deck.into_iter().chain(h.spells).chain(h.ultimate_card))
            .map(|c| (c.id, c.print))
            .collect()
    });
    table.get(id)
}

/// The heroes embedded in the binary (`data/heroes.json`).
pub fn heroes() -> Result<Vec<HeroDef>, DataError> {
    heroes_from_json(
        include_str!("../data/heroes.json"),
        "data/heroes.json (embedded)",
    )
}

/// Heroes in the `data/heroes.json` format. `name` says where the text came from, for the error
/// message.
pub fn heroes_from_json(text: &str, name: &str) -> Result<Vec<HeroDef>, DataError> {
    let f: HeroesFile = serde_json::from_str(text).map_err(|source| DataError::Json {
        name: name.to_string(),
        source,
    })?;
    Ok(f.heroes)
}
