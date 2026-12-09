//! Os efeitos de carta.
//!
//! Referência: `goa2/engine/effects.py` (`CardEffect`, `CardEffectRegistry`) e
//! `goa2/scripts/*_effects.py`. Cada herói tem um arquivo aqui, com os mesmos ids de efeito do
//! Python, e entra na lista `HEROES`.
//!
//! O que cada efeito implementa (ganchos, passivas, auras) vem de `data/effects.json`
//! (`tools/conferencia/export_effects.py`), embutido no binário: gancho que o Python não
//! implementa dá o padrão no Rust; gancho implementado e ainda não portado para com "não
//! portado".

use crate::data::{Action, HeroDef, Stat, Trigger};
use crate::domain::state::{CardId, EntityId, Game, State};
use crate::engine::Frame;
use crate::engine::context::Key;
use crate::engine::filters::Filter;
use crate::engine::steps::SelectStep;
use crate::error::DataError;
use crate::not_ported;
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::OnceLock;

mod arien;
mod bain;
mod brogan;
mod brynn;
mod cutter;
mod dodger;
mod emmitt;
mod garrus;
mod gydion;
mod hanu;
mod ignatia;
mod min;
mod misa;
mod mortimer;
mod mrak;
mod nebkher;
mod razzle;
mod rowenna;
mod sabina;
mod silverarrow;
mod snorri;
mod swift;
mod takahide;
mod tali;
mod tigerclaw;
mod trinkets;
mod ursafar;
mod wasp;
mod whisper;
mod widget;
mod wuk;
mod xargatha;

/// O que um arquivo de herói usa para escrever cartas: `use super::prelude::*;`.
// É o vocabulário inteiro das cartas: nem todo nome é usado pelos heróis já portados.
#[allow(unused_imports)]
pub(crate) mod prelude {
    pub(crate) use super::{CardStats, HeroEffects, Play, active_if, optional, skip_if};
    pub(crate) use crate::data::{Action, Color, Trigger};
    pub(crate) use crate::domain::board::MinionType;
    pub(crate) use crate::domain::state::{EntityId, TokenType};
    pub(crate) use crate::domain::wire::{Prompt, V};
    pub(crate) use crate::engine::active::{
        ActiveEffect, AffectsFilter, CreateEffectStep, DisplacementType, DurationType, EffectScope,
        EffectType, EnumSet, Shape, create_effect_step,
    };
    pub(crate) use crate::engine::combat::{AttackSequence, Relation};
    pub(crate) use crate::engine::context::{Key, Val};
    pub(crate) use crate::engine::filters::{Filter, RangeFilter, Tag, UnitKind};
    pub(crate) use crate::engine::steps::markers::{MoveToken, PlaceToken, PlaceTokenTrail};
    pub(crate) use crate::engine::steps::movement::{MoveSequence, MoveUnit};
    pub(crate) use crate::engine::steps::selection::MultiSelect;
    pub(crate) use crate::engine::steps::utility::{Comparison, CountStep, ForEach, MayRepeat};
    pub(crate) use crate::engine::steps::{CardContainer, SelectStep, Step, TargetType};
    pub(crate) use crate::engine::{CardRef, Frame, HeroRef, UnitRef};
}

/// Os heróis portados: o módulo do Python (`goa2/scripts/<módulo>.py`), o arquivo Rust que o
/// traduz e se a conferência dele está completa. Só com a conferência completa o herói pode ser
/// oferecido para jogar (`hero_is_ready`).
static HEROES: &[(&str, &dyn HeroEffects, bool)] = &[
    ("arien_effects", &arien::Arien, true),
    ("bain_effects", &bain::Bain, true),
    ("brogan_effects", &brogan::Brogan, true),
    ("brynn_effects", &brynn::Brynn, true),
    ("cutter_effects", &cutter::Cutter, true),
    ("dodger_effects", &dodger::Dodger, true),
    ("emmitt_effects", &emmitt::Emmitt, true),
    ("garrus_effects", &garrus::Garrus, true),
    ("gydion_effects", &gydion::Gydion, true),
    ("hanu_effects", &hanu::Hanu, true),
    ("ignatia_effects", &ignatia::Ignatia, true),
    ("min_effects", &min::Min, true),
    ("misa_effects", &misa::Misa, true),
    ("mortimer_effects", &mortimer::Mortimer, true),
    ("mrak_effects", &mrak::Mrak, true),
    ("nebkher_effects", &nebkher::Nebkher, true),
    ("razzle_effects", &razzle::Razzle, true),
    ("rowenna_effects", &rowenna::Rowenna, true),
    ("sabina_effects", &sabina::Sabina, true),
    ("silverarrow_effects", &silverarrow::Silverarrow, true),
    ("snorri_effects", &snorri::Snorri, true),
    ("swift_effects", &swift::Swift, true),
    ("takahide_effects", &takahide::Takahide, true),
    ("tali_effects", &tali::Tali, true),
    ("tigerclaw_effects", &tigerclaw::Tigerclaw, true),
    ("trinkets_effects", &trinkets::Trinkets, true),
    ("ursafar_effects", &ursafar::Ursafar, true),
    ("wasp_effects", &wasp::Wasp, true),
    ("whisper_effects", &whisper::Whisper, true),
    ("widget_effects", &widget::Widget, true),
    ("wuk_effects", &wuk::Wuk, true),
    ("xargatha_effects", &xargatha::Xargatha, true),
];

/// O que uma carta recebe para montar os passos: os argumentos de `build_steps` do Python.
#[derive(Copy, Clone)]
pub struct Play<'a> {
    pub game: &'a Game,
    pub st: &'a State,
    /// Quem joga a carta: o índice em `Game::heroes` e a entidade no tabuleiro.
    pub hero: u8,
    pub me: EntityId,
    pub card: CardId,
}

/// As cartas de um herói: os ganchos de `CardEffect` que os efeitos dele sobrescrevem. Cada
/// função recebe o id do efeito e devolve `None` se o herói não tem (ou ainda não portou) o
/// efeito.
pub trait HeroEffects: std::fmt::Debug + Sync {
    /// `build_steps`: os passos da ação primária.
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>>;

    /// `build_defense_steps`: os passos da carta usada como defesa primária.
    fn defense_steps(&self, _id: &str, _play: &Play, _stats: CardStats) -> Option<Vec<Frame>> {
        None
    }

    /// `build_on_block_steps`: os passos depois de um bloqueio que deu certo ("se bloquear").
    /// Rodam com quem defendeu como ator.
    fn on_block_steps(&self, _id: &str, _play: &Play, _stats: CardStats) -> Option<Vec<Frame>> {
        None
    }

    /// `get_passive_steps`: os passos da passiva, no gatilho dado.
    fn passive_steps(&self, _id: &str, _play: &Play, _trigger: Trigger) -> Option<Vec<Frame>> {
        None
    }

    /// `should_offer_passive`: a passiva vale agora? O gatilho dispara para todos; o efeito diz
    /// se este caso é o dele (o contexto está em `play.st.ctx`).
    fn should_offer_passive(&self, _id: &str, _play: &Play, _trigger: Trigger) -> Option<bool> {
        None
    }

    /// `on_ultimate_unlocked` (fora da interface de `CardEffect`): o que a ultimate faz ao abrir
    /// no nível 8. Muda o estado e emite os eventos; `false` se o herói não tem o efeito.
    fn on_ultimate_unlocked(&self, _id: &str, _game: &Game, _st: &mut State, _hero: u8) -> bool {
        false
    }

    /// `get_action_prevention_reason`: este efeito, ativo como aura do herói de `source`,
    /// proíbe `actor` de fazer `action` com a carta `action_card`? (O Python devolve o motivo;
    /// aqui basta se proíbe.)
    fn prevents_action(
        &self,
        _id: &str,
        _source: &Play,
        _actor: EntityId,
        _action: Action,
        _action_card: Option<CardId>,
    ) -> Option<bool> {
        None
    }
}

/// `StatAura` (`engine/effects.py`): um bônus de valor que vale enquanto a carta está ativa
/// (resolvida e virada para cima, ou a ultimate no nível 8). Vem inteira dos dados exportados.
#[derive(Debug, Deserialize)]
pub struct StatAura {
    pub stat_type: Stat,
    /// O bônus fixo; sem ele, `multiplier` por unidade que passa nos `count_filters`.
    pub flat_bonus: Option<i32>,
    pub multiplier: i32,
    /// Os filtros de contagem, medidos a partir de quem tem a aura. `None`: algum filtro dos
    /// dados ainda não tem tradução aqui (a aura para com "não portado" ao ser consultada).
    #[serde(deserialize_with = "aura_filters")]
    pub count_filters: Option<Vec<AuraFilter>>,
    /// Só quando a carta da ação é básica.
    pub basic_only: bool,
    /// Só quando a ação primária da carta da ação é esta.
    pub action_type_only: Option<Action>,
}

/// Um `count_filter` de aura. Só os dois que os dados têm hoje (a ultimate da Xargatha).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AuraFilter {
    /// `TeamFilter(relation=...)`, em relação a quem tem a aura.
    Team(crate::engine::combat::Relation),
    /// `RangeFilter(min_range=..., max_range=...)`, a partir de quem tem a aura.
    Range { min: i32, max: Option<i32> },
}

/// Lê os `count_filters` do JSON exportado (`FilterCondition.model_dump()`).
fn aura_filters<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<AuraFilter>>, D::Error> {
    let raw: Vec<serde_json::Value> = Deserialize::deserialize(d)?;
    let one = |f: &serde_json::Value| match f["type"].as_str()? {
        "team_filter" => Some(AuraFilter::Team(match f["relation"].as_str()? {
            "ENEMY" => crate::engine::combat::Relation::Enemy,
            "FRIENDLY" => crate::engine::combat::Relation::Friendly,
            "SELF" => crate::engine::combat::Relation::SelfOnly,
            _ => return None,
        })),
        // Só a forma simples: a partir de quem age, sem chaves de contexto.
        "range_filter"
            if [
                "origin_id",
                "origin_key",
                "origin_hex_key",
                "max_range_key",
                "min_range_key",
            ]
            .iter()
            .all(|k| f[k].is_null()) =>
        {
            Some(AuraFilter::Range {
                min: f["min_range"].as_i64().unwrap_or(0) as i32,
                max: f["max_range"].as_i64().map(|m| m as i32),
            })
        }
        _ => None,
    };
    Ok(raw.iter().map(one).collect())
}

/// `PassiveConfig` (`engine/effects.py`).
#[derive(Clone, Debug, Deserialize)]
pub struct PassiveConfig {
    pub trigger: Trigger,
    pub uses_per_turn: i8,
    pub is_optional: bool,
    pub prompt: String,
}

/// O que a tabela exportada do Python diz de um efeito.
#[derive(Debug, Deserialize)]
#[serde(from = "RawEffect")]
pub struct EffectInfo {
    /// O efeito sobrescreve `build_defense_steps` (senão a defesa primária roda `build_steps`).
    pub defense_steps: bool,
    /// Sobrescreve `build_on_block_steps`.
    pub on_block_steps: bool,
    /// Sobrescreve `get_action_prevention_reason` (só a ultimate da Cordelia).
    pub prevents_action: bool,
    /// Sobrescreve `should_offer_passive`.
    pub should_offer_passive: bool,
    /// Tem `on_ultimate_unlocked` (fora da interface de `CardEffect`).
    pub on_ultimate_unlocked: bool,
    pub plays_two_cards: bool,
    pub passives: Vec<PassiveConfig>,
    /// `get_stat_auras`.
    pub stat_auras: Vec<StatAura>,
    /// `get_movement_aura().pass_through_obstacles`: o movimento de quem tem a carta ativa
    /// atravessa obstáculos.
    pub moves_through_obstacles: bool,
    /// As cartas do herói dono do efeito, se ele já tem arquivo no Rust.
    hero: Option<&'static dyn HeroEffects>,
    /// A conferência do herói está completa.
    ready: bool,
}

/// Um efeito como está em `data/effects.json`.
#[derive(Deserialize)]
struct RawEffect {
    module: String,
    overrides: Vec<String>,
    #[serde(default)]
    other_methods: Vec<String>,
    plays_two_cards: bool,
    passive_configs: Vec<PassiveConfig>,
    stat_auras: Vec<StatAura>,
    movement_aura: Option<RawMovementAura>,
}

/// `MovementAura` (`engine/effects.py`).
#[derive(Deserialize)]
struct RawMovementAura {
    pass_through_obstacles: bool,
}

impl From<RawEffect> for EffectInfo {
    fn from(raw: RawEffect) -> EffectInfo {
        let overrides = |hook: &str| raw.overrides.iter().any(|h| h == hook);
        let ported = HEROES.iter().find(|(module, ..)| *module == raw.module);
        EffectInfo {
            defense_steps: overrides("build_defense_steps"),
            on_block_steps: overrides("build_on_block_steps"),
            prevents_action: overrides("get_action_prevention_reason"),
            should_offer_passive: overrides("should_offer_passive"),
            on_ultimate_unlocked: raw
                .other_methods
                .iter()
                .any(|m| m == "on_ultimate_unlocked"),
            plays_two_cards: raw.plays_two_cards,
            stat_auras: raw.stat_auras,
            moves_through_obstacles: raw.movement_aura.is_some_and(|a| a.pass_through_obstacles),
            hero: ported.map(|(_, hero, _)| *hero),
            ready: ported.is_some_and(|(.., ready)| *ready),
            passives: raw.passive_configs,
        }
    }
}

#[derive(Deserialize)]
struct EffectsFile {
    effects: HashMap<String, EffectInfo>,
    /// `CardEffectRegistry._spell_effects`: os feitiços do Gydion, à parte porque o id de um
    /// feitiço pode repetir o de uma carta comum (`shield`).
    spells: HashMap<String, EffectInfo>,
}

/// A tabela de efeitos, lida uma vez do JSON embutido.
fn table() -> Result<&'static EffectsFile, DataError> {
    static TABLE: OnceLock<EffectsFile> = OnceLock::new();
    if let Some(table) = TABLE.get() {
        return Ok(table);
    }
    let parsed =
        serde_json::from_str(include_str!("../../data/effects.json")).map_err(|source| {
            DataError::Json {
                name: "data/effects.json (embutido)".into(),
                source,
            }
        })?;
    Ok(TABLE.get_or_init(|| parsed))
}

/// `CardEffectRegistry.get`: `None` se o id não tem efeito registrado. A partida guarda a
/// resposta por carta (`Game::effect`), então o jogo não procura por texto.
pub fn info(effect_id: &str) -> Result<Option<&'static EffectInfo>, DataError> {
    Ok(table()?.effects.get(effect_id))
}

/// `CardEffectRegistry.get` de uma carta de feitiço (`SpellCard`): o registro dos feitiços vale
/// primeiro e o das cartas comuns é o reserva (`get_for_card`).
pub fn spell_info(effect_id: &str) -> Result<Option<&'static EffectInfo>, DataError> {
    let table = table()?;
    Ok(table
        .spells
        .get(effect_id)
        .or_else(|| table.effects.get(effect_id)))
}

/// O herói pode ser oferecido para jogar: todas as cartas dele têm efeito num arquivo Rust com
/// a conferência completa. Nenhum caminho de um herói assim chega a um `not_ported!`.
pub fn hero_is_ready(hero: &HeroDef) -> Result<bool, DataError> {
    let table = table()?;
    let ready = |c: &crate::data::CardDef| table.effects.get(&c.effect_id).is_some_and(|e| e.ready);
    let spell_ready = |c: &crate::data::CardDef| {
        table
            .spells
            .get(&c.effect_id)
            .or_else(|| table.effects.get(&c.effect_id))
            .is_some_and(|e| e.ready)
    };
    // Uma ultimate sem efeito registrado (a Over the Top da Brynn) não tem passos: quem a lê é
    // outra peça (um filtro), e essa peça é do herói que a porta.
    let ultimate = |c: &crate::data::CardDef| !table.effects.contains_key(&c.effect_id) || ready(c);
    Ok(hero.deck.iter().all(ready)
        && hero.spells.iter().all(spell_ready)
        && hero.ultimate_card.as_ref().is_none_or(ultimate))
}

/// As auras de valor de uma carta ativa (`get_computed_stat`, item 3): o que elas somam a
/// `stat` para `unit`, a peça do herói `hero` que tem a carta. Só 3 efeitos têm aura.
pub fn stat_auras(
    game: &Game,
    st: &State,
    unit: EntityId,
    hero: u8,
    card: CardId,
    stat: Stat,
    performing: Option<CardId>,
) -> i32 {
    let Some(info) = game.effect(card) else {
        return 0;
    };
    info.stat_auras
        .iter()
        .filter(|a| a.stat_type == stat)
        .map(|a| aura_bonus(game, st, unit, hero, a, performing))
        .sum()
}

fn aura_bonus(
    game: &Game,
    st: &State,
    unit: EntityId,
    hero: u8,
    aura: &StatAura,
    performing: Option<CardId>,
) -> i32 {
    if aura.basic_only || aura.action_type_only.is_some() {
        // `card_for_stats`: a `performing_card` explícita, senão a carta da ação em curso (numa
        // ação aninhada, a do contexto).
        let Some(card) = performing.or_else(|| st.performing_card(hero)) else {
            return 0;
        };
        if aura.basic_only && !crate::engine::rules::is_basic(game, card) {
            return 0;
        }
        // `card.primary_action`, a impressa: não depende de a carta estar virada.
        if aura.action_type_only.is_some()
            && game.cards[card as usize].primary_action != aura.action_type_only
        {
            return 0;
        }
    }
    if let Some(flat) = aura.flat_bonus {
        return flat;
    }
    let Some(filters) = &aura.count_filters else {
        not_ported!("aura de valor com filtro de contagem sem tradução")
    };
    let Some(origin) = st.pos[unit as usize] else {
        return 0;
    };
    // `_matching_unit_ids`: tudo o que está no tabuleiro e passa nos filtros, com quem tem a
    // aura no lugar de quem age.
    let team = st.team_of(game, unit);
    let hex = |t: crate::domain::board::TileId| game.board.tile(t).hex;
    let matches = |e: EntityId, at: crate::domain::board::TileId| {
        filters.iter().all(|f| match *f {
            AuraFilter::Team(relation) => {
                // A ilusão conta como lacaio do time da equivalência, com a unidade da aura
                // no lugar de quem age.
                let theirs = st.team_of(game, e).or_else(|| {
                    matches!(
                        st.entities[e as usize].kind,
                        crate::domain::state::EntityKind::Token(
                            crate::domain::state::TokenType::Illusion
                        )
                    )
                    .then(|| crate::engine::active::illusion_minion_team_for(game, st, Some(unit)))
                    .flatten()
                });
                match (team, theirs) {
                    (Some(mine), Some(theirs)) => match relation {
                        crate::engine::combat::Relation::SelfOnly => e == unit,
                        crate::engine::combat::Relation::Friendly => mine == theirs && e != unit,
                        crate::engine::combat::Relation::Enemy => mine != theirs,
                    },
                    _ => false,
                }
            }
            AuraFilter::Range { min, max } => {
                let d = hex(origin).distance(hex(at)) as i32;
                d >= min
                    && max.is_none_or(|m| d <= m)
                    && crate::engine::topology::are_connected(
                        game,
                        st,
                        hex(origin),
                        hex(at),
                        &[unit, e],
                    )
            }
        })
    };
    let count = (0..st.entities.len() as EntityId)
        .filter(|e| st.pos[*e as usize].is_some_and(|at| matches(*e, at)))
        .count();
    count as i32 * aura.multiplier
}

/// `CardStats` (`engine/stats.py`): os valores da ação primária com os bônus aplicados.
#[derive(Copy, Clone, Debug)]
pub struct CardStats {
    pub primary_value: i32,
    pub range: i32,
    pub radius: Option<i32>,
}

/// `compute_card_stats` (`engine/stats.py`).
pub fn compute_card_stats(
    game: &Game,
    st: &State,
    unit: crate::domain::state::EntityId,
    card: CardId,
) -> CardStats {
    let def = &game.cards[card as usize];
    let base = crate::engine::rules::current_primary_value(game, st, card).unwrap_or(0) as i32;
    let stat = |s: Stat, v: i32| {
        crate::engine::rules::computed_stat_card(game, st, unit, s, v, Some(card))
    };
    let primary_value = match crate::engine::rules::current_primary(game, st, card) {
        Some(Action::Attack) => stat(Stat::Attack, base),
        Some(Action::Movement) => stat(Stat::Movement, base),
        Some(Action::Defense | Action::DefenseSkill) => stat(Stat::Defense, base),
        _ => 0,
    };
    let range = match (def.is_ranged, def.range_value) {
        (true, Some(r)) => stat(Stat::Range, r as i32),
        _ => 1,
    };
    let radius = def.radius_value.map(|r| stat(Stat::Radius, r as i32));
    CardStats {
        primary_value,
        range,
        radius,
    }
}

fn play<'a>(game: &'a Game, st: &'a State, hero: u8, card: CardId) -> (&'a str, Play<'a>) {
    let play = Play {
        game,
        st,
        hero,
        me: st.hero_entity(hero),
        card,
    };
    (game.cards[card as usize].effect_id.as_str(), play)
}

fn hero_effects(game: &Game, card: CardId) -> Option<&'static dyn HeroEffects> {
    game.effect(card).and_then(|e| e.hero)
}

/// `CardEffect.get_steps`: os passos da ação primária da carta.
pub fn get_steps(game: &Game, st: &State, hero: u8, card: CardId) -> Vec<Frame> {
    let (id, play) = play(game, st, hero, card);
    let stats = compute_card_stats(game, st, play.me, card);
    hero_effects(game, card)
        .and_then(|h| h.steps(id, &play, stats))
        .unwrap_or_else(|| not_ported!("efeito {id}: build_steps"))
}

/// `get_steps` sem o pânico: `None` se a carta não tem efeito registrado ou o efeito ainda não
/// está portado (o `CardEffectRegistry.get_for_card(card)` vazio do Python). É o que o bot lê
/// para saber o que o texto da carta faz; um herói pronto (`hero_is_ready`) nunca dá `None` aqui
/// por falta de porte.
pub fn try_get_steps(game: &Game, st: &State, hero: u8, card: CardId) -> Option<Vec<Frame>> {
    let (id, play) = play(game, st, hero, card);
    let stats = compute_card_stats(game, st, play.me, card);
    hero_effects(game, card).and_then(|h| h.steps(id, &play, stats))
}

/// `is_enraged(state, hero)` (`ursafar_effects.py`): o herói tem a Unbound Fury em jogo ou um
/// efeito ENRAGED vivo dele.
pub fn is_enraged(game: &Game, st: &State, hero: u8) -> bool {
    ursafar::is_enraged_hero(game, st, hero)
}

/// `bool(active_runes(state, card, {}))` (`snorri_effects.py`): a runa do turno, lida nas runas do
/// dono da carta, está acesa. Sem o contexto: não conta as que a Rune Mastery guarda nele.
pub fn turn_rune_active(game: &Game, st: &State, card: CardId) -> bool {
    snorri::turn_rune_active(game, st, card)
}

/// Os `finishing_steps` do DELAYED_TRIGGER que a carta cria; `None` se o herói não tem a carta
/// portada ou ela não cria um (a foto do ponto de retomada não traz os passos).
pub fn finishing_steps_of(
    game: &Game,
    st: &State,
    hero: u8,
    card: CardId,
    effect_type: crate::engine::active::EffectType,
) -> Option<Vec<Frame>> {
    let (id, play) = play(game, st, hero, card);
    let stats = compute_card_stats(game, st, play.me, card);
    hero_effects(game, card)?
        .steps(id, &play, stats)?
        .into_iter()
        .find_map(|f| match f.step {
            crate::engine::steps::Step::CreateEffect(c) if c.effect.effect_type == effect_type => {
                Some(c.effect.finishing_steps)
            }
            _ => None,
        })
}

/// `_defense_stats_unit_id`: a peça atingida (`defender_id`) quando é do herói que defende (o de
/// várias peças defende com a peça que levou o ataque); senão o próprio herói.
fn defense_stats_unit(st: &State, hero: u8) -> EntityId {
    match st.ctx.entity(Key::DefenderId) {
        Some(d) if st.hero_of(d) == Some(hero) => d,
        _ => st.hero_entity(hero),
    }
}

/// `CardEffect.get_defense_steps`. Os valores são os de quem defende (`_defense_stats_unit_id`:
/// a peça atingida, que para herói de uma peça é ele mesmo).
pub fn get_defense_steps(game: &Game, st: &State, hero: u8, card: CardId) -> Vec<Frame> {
    let (id, play) = play(game, st, hero, card);
    let stats = compute_card_stats(game, st, defense_stats_unit(st, hero), card);
    hero_effects(game, card)
        .and_then(|h| h.defense_steps(id, &play, stats))
        .unwrap_or_else(|| not_ported!("efeito {id}: build_defense_steps"))
}

/// `CardEffect.get_on_block_steps`.
pub fn get_on_block_steps(game: &Game, st: &State, hero: u8, card: CardId) -> Vec<Frame> {
    let (id, play) = play(game, st, hero, card);
    let stats = compute_card_stats(game, st, defense_stats_unit(st, hero), card);
    hero_effects(game, card)
        .and_then(|h| h.on_block_steps(id, &play, stats))
        .unwrap_or_else(|| not_ported!("efeito {id}: build_on_block_steps"))
}

/// `CardEffect.should_offer_passive`, para o efeito que o sobrescreve.
pub fn should_offer_passive(
    game: &Game,
    st: &State,
    hero: u8,
    card: CardId,
    trigger: Trigger,
) -> bool {
    let (id, play) = play(game, st, hero, card);
    hero_effects(game, card)
        .and_then(|h| h.should_offer_passive(id, &play, trigger))
        .unwrap_or_else(|| not_ported!("efeito {id}: should_offer_passive"))
}

/// `on_ultimate_unlocked` da ultimate `card` do herói `hero`, que o nível 8 acabou de abrir.
pub fn on_ultimate_unlocked(game: &Game, st: &mut State, hero: u8, card: CardId) {
    let id = game.cards[card as usize].effect_id.as_str();
    let handled =
        hero_effects(game, card).is_some_and(|h| h.on_ultimate_unlocked(id, game, st, hero));
    if !handled {
        not_ported!("efeito {id}: on_ultimate_unlocked");
    }
}

/// `CardEffect.get_passive_steps`.
pub fn get_passive_steps(
    game: &Game,
    st: &State,
    hero: u8,
    card: CardId,
    trigger: Trigger,
) -> Vec<Frame> {
    let (id, play) = play(game, st, hero, card);
    hero_effects(game, card)
        .and_then(|h| h.passive_steps(id, &play, trigger))
        .unwrap_or_else(|| not_ported!("efeito {id}: get_passive_steps"))
}

// Atalhos para escrever as listas de passos dos efeitos na forma do Python.

/// `is_mandatory=False`.
pub(crate) fn optional(f: impl Into<Frame>) -> Frame {
    let mut f = f.into();
    f.base.optional = true;
    f
}

/// `active_if_key=...`.
pub(crate) fn active_if(key: Key, f: impl Into<Frame>) -> Frame {
    let mut f = f.into();
    f.base.active_if = Some(key);
    f
}

/// `_optional_self_move_1` do Hanu, e o fim do Safe Travels: "você pode andar 1 casa" (um passo de
/// efeito, não uma ação de movimento), respeitando obstáculos e o caminho de 1 casa.
pub(crate) fn optional_move_one(unit: EntityId, dest_key: Key) -> [Frame; 2] {
    [
        optional(SelectStep::hex(
            "You may move 1 space",
            dest_key,
            vec![
                Filter::MovementPath {
                    range: 1,
                    unit: crate::engine::UnitRef::Id(unit),
                    pass_through: false,
                },
                Filter::empty(),
            ],
        )),
        active_if(
            dest_key,
            crate::engine::steps::movement::MoveUnit {
                unit: crate::engine::UnitRef::Id(unit),
                destination_key: dest_key,
                ..Default::default()
            },
        ),
    ]
}

/// `skip_if_key=...`.
pub(crate) fn skip_if(key: Key, f: impl Into<Frame>) -> Frame {
    let mut f = f.into();
    f.base.skip_if = Some(key);
    f
}

/// `get_action_prevention_reason`: a carta `card`, ativa como aura do herói `source`, proíbe
/// `actor` de fazer `action` com `action_card`? Só a ultimate da Cordelia sobrescreve.
pub fn prevents_action(
    game: &Game,
    st: &State,
    (source, card): (u8, CardId),
    actor: EntityId,
    action: Action,
    action_card: Option<CardId>,
) -> bool {
    if !game.effect(card).is_some_and(|e| e.prevents_action) {
        return false;
    }
    let (id, play) = play(game, st, source, card);
    hero_effects(game, card)
        .and_then(|h| h.prevents_action(id, &play, actor, action, action_card))
        .unwrap_or_else(|| not_ported!("efeito {id}: get_action_prevention_reason"))
}
