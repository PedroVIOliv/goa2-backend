//! O que o frontend e o bot veem além do estado: os eventos e o texto dos pedidos de decisão.
//!
//! Referência: `goa2/domain/events.py` (`GameEvent`), `goa2/domain/input.py` (`InputRequest`,
//! `InputOption`, `selection_value`, `to_dict`).
//!
//! No jogo, um evento e um texto guardam só ids numéricos e texto fixo (`V`, `Prompt`). O texto
//! e o JSON do Python são montados na borda (`event_json`, `request_json`), com o `Game` e o
//! `State` para traduzir os ids. O treino nunca chama a borda.

use crate::data::Action;
use crate::domain::board::{Hex, Team};
use crate::domain::state::{CardId, EntityId, EntityKind, Game, State};
use crate::engine::{Player, ReqKind, Request, Sel};
use serde_json::{Map, Value, json};

/// Um valor que só vira texto ou JSON na borda: um número, ou um id numérico do Rust que o
/// Python escreve como texto.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum V {
    None,
    Bool(bool),
    Int(i32),
    /// Inteiro escrito com sinal no texto (`{n:+d}` do Python): "+0", "-1".
    Signed(i32),
    /// O id de uma unidade ou ficha: "hero_arien", "minion_41".
    Unit(EntityId),
    /// `unit.name`: "Arien", "RED HEAVY Minion".
    UnitName(EntityId),
    /// O id do herói, pelo índice em `Game::heroes`.
    Hero(u8),
    /// O id da carta: "noble_blade".
    Card(CardId),
    /// O nome da carta: "Noble Blade".
    CardName(CardId),
    Team(Team),
    Action(Action),
    /// `CardColor.value`: "RED", "GOLD".
    Color(crate::data::Color),
    Hex(Hex),
    /// O id de um efeito ativo: "eff_e_12".
    Effect(u16),
    /// `TokenType.value`: "tree".
    Token(crate::domain::state::TokenType),
    /// As opções do pedido, como o Python escreve uma lista num texto: "['a', 'b']".
    Offered,
    /// O `metadata` de uma opção do `MinePathChoiceStep` (`mine_count`, `mine_hexes`, `path`): a
    /// `option`-ésima de `rules::mine_paths` de `unit` até `dest` (a busca roda de novo na hora
    /// de escrever; o estado não muda enquanto o pedido espera).
    MinePath {
        unit: EntityId,
        dest: crate::domain::board::TileId,
        range: u8,
        option: u8,
    },
}

impl From<i32> for V {
    fn from(n: i32) -> V {
        V::Int(n)
    }
}

impl From<bool> for V {
    fn from(b: bool) -> V {
        V::Bool(b)
    }
}

impl From<Option<i32>> for V {
    fn from(n: Option<i32>) -> V {
        n.map_or(V::None, V::Int)
    }
}

impl From<Team> for V {
    fn from(t: Team) -> V {
        V::Team(t)
    }
}

impl From<Action> for V {
    fn from(a: Action) -> V {
        V::Action(a)
    }
}

impl From<crate::data::Color> for V {
    fn from(c: crate::data::Color) -> V {
        V::Color(c)
    }
}

impl From<Option<crate::data::Color>> for V {
    fn from(c: Option<crate::data::Color>) -> V {
        c.map_or(V::None, V::Color)
    }
}

impl V {
    /// `str(valor)` do Python.
    fn text(self, game: &Game, st: &State, offered: &[Sel]) -> String {
        match self {
            V::None => "None".into(),
            V::Bool(b) => if b { "True" } else { "False" }.into(),
            V::Int(n) => n.to_string(),
            V::Signed(n) => format!("{n:+}"),
            V::Unit(e) => game.entity_py_id(&st.entities[e as usize]),
            V::UnitName(e) => match st.entities[e as usize].kind {
                EntityKind::Hero(h) | EntityKind::HeroPiece { hero: h } => {
                    game.heroes[h as usize].name.clone()
                }
                EntityKind::Minion { team, kind, .. } => {
                    format!("{} {} Minion", team.name(), kind.name())
                }
                EntityKind::Token(_) => game.entity_py_id(&st.entities[e as usize]),
                EntityKind::Turret => "Turret".into(),
            },
            V::Hero(h) => game.heroes[h as usize].id.clone(),
            V::Card(c) => game.cards[c as usize].id.clone(),
            V::CardName(c) => game.cards[c as usize].name.clone(),
            V::Team(t) => t.name().into(),
            V::Action(a) => a.name().into(),
            V::Color(c) => c.name().into(),
            V::Hex(h) => h.to_string(),
            V::Effect(n) => format!("eff_e_{n}"),
            V::Token(t) => t.name().into(),
            V::MinePath { .. } => "MinePath".into(),
            V::Offered => {
                let ids: Vec<String> = offered
                    .iter()
                    .map(|o| format!("'{}'", option_id(game, st, o)))
                    .collect();
                format!("[{}]", ids.join(", "))
            }
        }
    }

    fn json(self, game: &Game, st: &State, offered: &[Sel]) -> Value {
        match self {
            V::None => Value::Null,
            V::Bool(b) => json!(b),
            V::Int(n) | V::Signed(n) => json!(n),
            V::Hex(h) => hex_json(h),
            V::Offered => offered
                .iter()
                .map(|o| selection_json(game, st, o))
                .collect(),
            V::MinePath {
                unit,
                dest,
                range,
                option,
            } => mine_path_json(game, st, unit, dest, range, option),
            v => json!(v.text(game, st, offered)),
        }
    }
}

/// `{"mine_count", "mine_hexes", "path"}` de uma opção do `MinePathChoiceStep`.
fn mine_path_json(
    game: &Game,
    st: &State,
    unit: EntityId,
    dest: crate::domain::board::TileId,
    range: u8,
    option: u8,
) -> Value {
    let team = st.hero_of(unit).map(|h| game.heroes[h as usize].team);
    let found = match (team, st.pos[unit as usize]) {
        (Some(team), Some(start)) => {
            crate::engine::rules::mine_paths(game, st, start, dest, i32::from(range), team, unit)
        }
        _ => Vec::new(),
    };
    let Some(path) = found.get(option as usize) else {
        return Value::Null;
    };
    let tile_json = |t: crate::domain::board::TileId| hex_json(game.board.tile(t).hex);
    json!({
        "mine_count": path.mines.len(),
        "mine_hexes": path.mines.iter().filter_map(|m| st.pos[*m as usize]).map(tile_json).collect::<Vec<_>>(),
        "path": path.path.iter().copied().map(tile_json).collect::<Vec<_>>(),
    })
}

/// O valor de uma chave de `GameEvent.metadata` ou de `InputRequest.context`.
#[derive(Clone, Debug, PartialEq)]
pub enum Meta {
    V(V),
    /// Texto fixo: o valor de um enum do Python ("kill", "THIS_TURN").
    Str(&'static str),
    List(Vec<V>),
    /// `rune_slots` (RUNES_PLACED): `{"1": "axe", ...}`, a runa de cada vez.
    Runes([crate::data::Rune; 4]),
}

impl From<V> for Meta {
    fn from(v: V) -> Meta {
        Meta::V(v)
    }
}

impl From<i32> for Meta {
    fn from(n: i32) -> Meta {
        Meta::V(V::Int(n))
    }
}

impl From<bool> for Meta {
    fn from(b: bool) -> Meta {
        Meta::V(V::Bool(b))
    }
}

impl From<Option<i32>> for Meta {
    fn from(n: Option<i32>) -> Meta {
        Meta::V(n.into())
    }
}

impl From<Team> for Meta {
    fn from(t: Team) -> Meta {
        Meta::V(V::Team(t))
    }
}

impl From<&'static str> for Meta {
    fn from(s: &'static str) -> Meta {
        Meta::Str(s)
    }
}

impl From<Vec<V>> for Meta {
    fn from(list: Vec<V>) -> Meta {
        Meta::List(list)
    }
}

impl Meta {
    fn json(&self, game: &Game, st: &State, offered: &[Sel]) -> Value {
        match self {
            Meta::V(v) => v.json(game, st, offered),
            Meta::Str(s) => json!(s),
            Meta::List(list) => list.iter().map(|v| v.json(game, st, offered)).collect(),
            Meta::Runes(slots) => slots
                .iter()
                .enumerate()
                .map(|(i, r)| ((i + 1).to_string(), json!(r.name())))
                .collect::<Map<String, Value>>()
                .into(),
        }
    }
}

/// Um texto do Python que só é escrito na borda: o texto fixo, com `{}` onde entra cada valor
/// (os `{...}` de um f-string, na ordem). Não aloca.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Prompt {
    pub text: &'static str,
    pub args: [V; 4],
}

impl Prompt {
    /// Um texto fixo.
    pub const fn new(text: &'static str) -> Prompt {
        Prompt {
            text,
            args: [V::None; 4],
        }
    }

    /// Um f-string: `Prompt::with("Choose action for card {}", &[V::CardName(card)])`.
    pub fn with(text: &'static str, args: &[V]) -> Prompt {
        let mut prompt = Prompt::new(text);
        prompt.args[..args.len()].copy_from_slice(args);
        prompt
    }

    /// O texto como o Python o escreve. `offered` são as opções do pedido (para `V::Offered`).
    pub fn render(&self, game: &Game, st: &State, offered: &[Sel]) -> String {
        let mut parts = self.text.split("{}");
        let mut out = String::from(parts.next().unwrap_or(""));
        for (part, arg) in parts.zip(self.args) {
            out += &arg.text(game, st, offered);
            out += part;
        }
        out
    }
}

impl Default for Prompt {
    fn default() -> Prompt {
        Prompt::new("")
    }
}

impl From<&'static str> for Prompt {
    fn from(text: &'static str) -> Prompt {
        Prompt::new(text)
    }
}

/// Monta o enum `EventType` e o nome de cada tipo no Python.
macro_rules! event_types {
    ($($name:ident = $py:literal,)*) => {
        /// `GameEventType` (`domain/events.py`), todos os tipos.
        #[derive(Copy, Clone, Debug, PartialEq, Eq)]
        pub enum EventType {
            $($name,)*
        }

        impl EventType {
            pub const fn name(self) -> &'static str {
                match self {
                    $(EventType::$name => $py,)*
                }
            }
        }
    };
}

event_types! {
    UnitMoved = "UNIT_MOVED",
    TokenMoved = "TOKEN_MOVED",
    UnitPlaced = "UNIT_PLACED",
    TokenPlaced = "TOKEN_PLACED",
    BoardEntityPlaced = "BOARD_ENTITY_PLACED",
    UnitPushed = "UNIT_PUSHED",
    TokenPushed = "TOKEN_PUSHED",
    UnitsSwapped = "UNITS_SWAPPED",
    CombatResolved = "COMBAT_RESOLVED",
    UnitDefeated = "UNIT_DEFEATED",
    UnitRemoved = "UNIT_REMOVED",
    TokenRemoved = "TOKEN_REMOVED",
    BoardEntityRemoved = "BOARD_ENTITY_REMOVED",
    EffectCreated = "EFFECT_CREATED",
    MarkerPlaced = "MARKER_PLACED",
    MarkerRemoved = "MARKER_REMOVED",
    GoldGained = "GOLD_GAINED",
    GoldLost = "GOLD_LOST",
    ItemGained = "ITEM_GAINED",
    LifeCounterChanged = "LIFE_COUNTER_CHANGED",
    CardRetrieved = "CARD_RETRIEVED",
    CardSelectedForGuess = "CARD_SELECTED_FOR_GUESS",
    GuessedCardRevealed = "GUESSED_CARD_REVEALED",
    CardRevealed = "CARD_REVEALED",
    SpellCast = "SPELL_CAST",
    SpellRemovedFromSpellbook = "SPELL_REMOVED_FROM_SPELLBOOK",
    SpellbookPrepared = "SPELLBOOK_PREPARED",
    WishCastCountChanged = "WISH_CAST_COUNT_CHANGED",
    ResolvedCardsSwapped = "RESOLVED_CARDS_SWAPPED",
    DeckCardSwapped = "DECK_CARD_SWAPPED",
    MinionProtected = "MINION_PROTECTED",
    TurnEnded = "TURN_ENDED",
    GameOver = "GAME_OVER",
    TimerExpired = "TIMER_EXPIRED",
    MineTriggered = "MINE_TRIGGERED",
    HeroLaughed = "HERO_LAUGHED",
    TieBreakerFlipped = "TIE_BREAKER_FLIPPED",
    RunesPlaced = "RUNES_PLACED",
}

/// `GameEvent` (`domain/events.py`), com os campos do Python. Os ids são os do Rust e viram
/// texto em `event_json`.
#[derive(Clone, Debug, PartialEq)]
pub struct GameEvent {
    pub event_type: EventType,
    pub actor_id: Option<EntityId>,
    pub target_id: Option<EntityId>,
    pub from_hex: Option<Hex>,
    pub to_hex: Option<Hex>,
    /// Na ordem em que o Python escreve o dicionário.
    pub metadata: Vec<(&'static str, Meta)>,
}

impl GameEvent {
    pub fn new(event_type: EventType) -> GameEvent {
        GameEvent {
            event_type,
            actor_id: None,
            target_id: None,
            from_hex: None,
            to_hex: None,
            metadata: Vec::new(),
        }
    }

    /// `actor_id`. Aceita `EntityId` ou `Option<EntityId>`.
    pub fn actor(mut self, e: impl Into<Option<EntityId>>) -> GameEvent {
        self.actor_id = e.into();
        self
    }

    /// `target_id`.
    pub fn target(mut self, e: impl Into<Option<EntityId>>) -> GameEvent {
        self.target_id = e.into();
        self
    }

    /// `from_hex`.
    pub fn from(mut self, h: impl Into<Option<Hex>>) -> GameEvent {
        self.from_hex = h.into();
        self
    }

    /// `to_hex`.
    pub fn to(mut self, h: impl Into<Option<Hex>>) -> GameEvent {
        self.to_hex = h.into();
        self
    }

    /// Uma chave de `metadata`.
    pub fn meta(mut self, key: &'static str, value: impl Into<Meta>) -> GameEvent {
        self.metadata.push((key, value.into()));
        self
    }
}

/// Os eventos de uma partida (`State::events`). `list` é a chave liga/desliga: o treino e a
/// busca deixam em `None` (o padrão), e `State::emit` nem monta o evento.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Events {
    /// Saiu algum evento desde que alguém baixou esta marca. É só o que o ensaio (`engine/probe.rs`)
    /// precisa saber.
    pub seen: bool,
    /// Os números do pedido (`Request::context` e `Request::option_info`) são preenchidos: o que
    /// o bot de regra de bolso lê para pontuar uma opção. É a chave própria deles, separada da
    /// coleta de eventos: o jogo ao vivo liga as duas, a regra de bolso só esta. Desligada, o
    /// pedido nasce sem eles e não custa nada.
    pub numbers: bool,
    /// Com alguém coletando (o jogo ao vivo): os eventos, na ordem, até alguém os levar
    /// (`State::take_events`).
    pub list: Option<Vec<GameEvent>>,
}

impl Events {
    /// Coleta ligada: `st.events = Events::on()`. Liga também os números do pedido.
    pub fn on() -> Events {
        Events {
            seen: false,
            numbers: true,
            list: Some(Vec::new()),
        }
    }

    /// Só os números do pedido, sem coletar eventos: `st.events = Events::numbers_only()`.
    pub fn numbers_only() -> Events {
        Events {
            seen: false,
            numbers: true,
            list: None,
        }
    }
}

pub(crate) fn hex_json(h: Hex) -> Value {
    json!({"q": h.q, "r": h.r, "s": h.s()})
}

/// `GameEvent.model_dump()`: o evento como vai no fio, antes do filtro por jogador.
pub fn event_json(game: &Game, st: &State, e: &GameEvent) -> Value {
    let unit = |u: Option<EntityId>| u.map(|u| game.entity_py_id(&st.entities[u as usize]));
    let metadata: Map<String, Value> = e
        .metadata
        .iter()
        .map(|(k, v)| (k.to_string(), v.json(game, st, &[])))
        .collect();
    json!({
        "event_type": e.event_type.name(),
        "actor_id": unit(e.actor_id),
        "target_id": unit(e.target_id),
        "from_hex": e.from_hex.map(hex_json),
        "to_hex": e.to_hex.map(hex_json),
        "metadata": metadata,
    })
}

/// `InputOption.id` de uma opção.
pub fn option_id(game: &Game, st: &State, s: &Sel) -> String {
    match s {
        Sel::Action(a) => a.name().into(),
        Sel::Entity(e) => game.entity_py_id(&st.entities[*e as usize]),
        Sel::Card(c) => game.cards[*c as usize].id.clone(),
        Sel::Hex(h) => format!("hex_{}_{}_{}", h.q, h.r, h.s()),
        Sel::Int(n) => n.to_string(),
        Sel::Choice(c) => c.as_str().into(),
        Sel::Color(c) => c.name().into(),
        Sel::Rune(r) => r.name().into(),
    }
}

/// `selection_value`: o valor que o jogador manda de volta para escolher a opção.
pub fn selection_json(game: &Game, st: &State, s: &Sel) -> Value {
    match s {
        Sel::Hex(h) => hex_json(*h),
        Sel::Int(n) => json!(n),
        s => json!(option_id(game, st, s)),
    }
}

/// `InputOption.text` de uma opção: o que o passo escreveu (`option_info`) ou o padrão.
fn option_text(game: &Game, st: &State, r: &Request, i: usize) -> String {
    match (r.option_info.get(i), &r.options[i]) {
        (Some(info), _) => info.text.render(game, st, &r.options),
        (None, Sel::Hex(h)) => format!("({},{},{})", h.q, h.r, h.s()),
        (None, Sel::Choice(c)) => c.text().into(),
        (None, Sel::Rune(r)) => r.title().into(),
        (None, s) => option_id(game, st, s),
    }
}

/// `InputRequest.player_id`: o id do herói, `team:COR` ou `simultaneous`.
pub fn player_id(game: &Game, p: Player) -> String {
    match p {
        Player::Hero(h) => game.heroes[h as usize].id.clone(),
        Player::Team(t) => format!("team:{}", t.name()),
        Player::Simultaneous => "simultaneous".into(),
    }
}

/// `InputRequest.to_dict()` sem o `request_id` (que é do servidor): o pedido como vai no fio.
pub fn request_json(game: &Game, st: &State, r: &Request) -> Value {
    let mut out = Map::new();
    out.insert("type".into(), json!(r.kind.name()));
    out.insert(
        "prompt".into(),
        json!(r.prompt.render(game, st, &r.options)),
    );
    out.insert("player_id".into(), json!(player_id(game, r.player)));
    if r.can_skip {
        out.insert("can_skip".into(), json!(true));
    }
    if r.can_rollback {
        out.insert("can_rollback".into(), json!(true));
    }
    let n = r.options.len();
    let id = |i: usize| option_id(game, st, &r.options[i]);
    let text = |i: usize| option_text(game, st, r, i);
    let values = || -> Value {
        r.options
            .iter()
            .map(|o| selection_json(game, st, o))
            .collect()
    };
    let ids = || -> Value { (0..n).map(id).collect() };
    match r.kind {
        ReqKind::SelectUnit
        | ReqKind::SelectUnitOrToken
        | ReqKind::SelectNumber
        | ReqKind::SelectCard => {
            out.insert("valid_options".into(), values());
            out.insert("candidates".into(), values());
            let labelled = matches!(r.kind, ReqKind::SelectNumber | ReqKind::SelectCard)
                && (0..n).any(|i| text(i) != id(i));
            if labelled {
                let options: Value = (0..n)
                    .map(|i| json!({"id": id(i), "text": text(i)}))
                    .collect();
                out.insert("options".into(), options);
            }
        }
        ReqKind::SelectHex => {
            out.insert("valid_options".into(), values());
            out.insert("valid_hexes".into(), values());
        }
        ReqKind::ChooseRespawnHex => {
            out.insert("valid_hexes".into(), values());
        }
        // As casas do `CHOOSE_RESPAWN` vêm no contexto (`valid_hexes`).
        ReqKind::ChooseRespawn | ReqKind::ConfirmPassive => {
            out.insert("options".into(), ids());
        }
        ReqKind::ChooseAction | ReqKind::SelectOption | ReqKind::SelectCardOrPass => {
            let options: Value = (0..n)
                .map(|i| {
                    let mut o = Map::new();
                    o.insert("id".into(), json!(id(i)));
                    o.insert("text".into(), json!(text(i)));
                    let metadata = r.option_info.get(i).map(|info| info.metadata);
                    for (k, v) in metadata.iter().flatten().flatten() {
                        o.insert(k.to_string(), v.json(game, st, &r.options));
                    }
                    Value::Object(o)
                })
                .collect();
            out.insert("options".into(), options);
        }
        ReqKind::ChooseActor => {
            out.insert("player_ids".into(), ids());
        }
        ReqKind::UpgradePhase => {
            out.insert("players".into(), upgrade_players(game, st));
        }
    }
    for (k, v) in &r.context {
        if !out.contains_key(*k) {
            out.insert(k.to_string(), v.json(game, st, &r.options));
        }
    }
    Value::Object(out)
}

/// O `players` do `UPGRADE_PHASE` (`ResolveUpgradesStep`): por herói, quantos upgrades faltam e
/// os pares oferecidos, com as cartas inteiras.
fn upgrade_players(game: &Game, st: &State) -> Value {
    let mut players = Map::new();
    for &(h, remaining) in &st.pending_upgrades {
        let options: Value = crate::engine::end_phase::upgrade_options(game, st, h)
            .iter()
            .map(|pair| {
                let def = &game.cards[pair[0] as usize];
                json!({
                    "color": def.color,
                    "tier": def.tier,
                    "pair": pair.map(|c| game.cards[c as usize].id.clone()),
                    "card_details": pair.map(|c| card_json(game, st, c)),
                })
            })
            .collect();
        players.insert(
            game.heroes[h as usize].id.clone(),
            json!({"remaining": remaining, "options": options}),
        );
    }
    Value::Object(players)
}

/// `Card.model_dump(mode="json")`: a carta inteira, como o frontend a recebe. `is_active_base` e
/// `metadata` não são representados no `State` (nenhum herói portado os muda) e saem no padrão.
/// `enraged_active_override` é a conta da Unbound Fury (`rules::has_unbound_fury`): o Python o
/// liga em todas as cartas do herói ao abrir a ultimate, e ele nunca desliga.
pub fn card_json(game: &Game, st: &State, c: CardId) -> Value {
    let def = &game.cards[c as usize];
    let inst = &st.cards[c as usize];
    let print = crate::data::card_print(&def.id);
    let secondary: Map<String, Value> = def
        .secondary_actions
        .iter()
        .map(|(a, v)| (a.name().to_string(), json!(v)))
        .collect();
    let mut card = json!({
        "id": def.id,
        "name": def.name,
        "tier": def.tier,
        "color": def.color,
        "primary_action": def.primary_action.map(Action::name),
        "primary_action_value": def.primary_action_value,
        "secondary_actions": secondary,
        "effect_id": def.effect_id,
        "effect_text": print.and_then(|p| p.effect_text.as_deref()),
        "initiative": def.initiative,
        "state": inst.state,
        "is_facedown": inst.facedown,
        "starts_in_deck": def.starts_in_deck,
        "played_this_round": inst.played_this_round,
        "is_ranged": def.is_ranged,
        "range_value": def.range_value,
        "radius_value": def.radius_value,
        "item": def.item.map(|s| s.name()),
        "passive_uses_this_turn": inst.passive_uses_this_turn,
        "is_active_base": false,
        "enraged_active_override": game
            .card_owner(c)
            .is_some_and(|h| crate::engine::rules::has_unbound_fury(game, st, h)),
        "image_id": print.and_then(|p| p.image_id.as_deref()),
        "metadata": {},
    });
    // `exclude_if=lambda v: v is None`: só aparece com o Hurry Up! em cima da carta.
    if inst.initiative_override != 0 {
        card["initiative_override"] = json!(inst.initiative_override);
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_and_prompts_are_small() {
        // Um `Prompt` vai em todo pedido e em todo `SelectStep`: não pode pesar.
        assert_eq!(size_of::<V>(), 8);
        assert_eq!(size_of::<Prompt>(), 48);
    }
}
