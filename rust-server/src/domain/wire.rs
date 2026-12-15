//! What the frontend and the bot see besides the state: the events and the text of the decision requests.
//!
//! Reference: `goa2/domain/events.py` (`GameEvent`), `goa2/domain/input.py` (`InputRequest`,
//! `InputOption`, `selection_value`, `to_dict`).
//!
//! In the game, an event and a text hold only numeric ids and fixed text (`V`, `Prompt`). The text
//! and the JSON of Python are built at the edge (`event_json`, `request_json`), with the `Game` and the
//! `State` to translate the ids. Training never calls the edge.

use crate::data::Action;
use crate::domain::board::{Hex, Team};
use crate::domain::state::{CardId, CardInst, EntityId, EntityKind, Game, State};
use crate::engine::{Player, ReqKind, Request, Sel};
use serde_json::{Map, Value, json};

/// A value that only becomes text or JSON at the edge: a number, or a numeric Rust id that
/// Python writes as text.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum V {
    None,
    Bool(bool),
    Int(i32),
    /// Integer written with a sign in the text (Python's `{n:+d}`): "+0", "-1".
    Signed(i32),
    /// The id of a unit or token: "hero_arien", "minion_41".
    Unit(EntityId),
    /// `unit.name`: "Arien", "RED HEAVY Minion".
    UnitName(EntityId),
    /// The hero's id, by index into `Game::heroes`.
    Hero(u8),
    /// The card's id: "noble_blade".
    Card(CardId),
    /// The card's name: "Noble Blade".
    CardName(CardId),
    Team(Team),
    Action(Action),
    /// `CardColor.value`: "RED", "GOLD".
    Color(crate::data::Color),
    Hex(Hex),
    /// The id of an active effect: "eff_e_12".
    Effect(u16),
    /// `TokenType.value`: "tree".
    Token(crate::domain::state::TokenType),
    /// The request's options, as Python writes a list in a text: "['a', 'b']".
    Offered,
    /// The request's options as player-facing names joined by " or ": "Wasp or Emmitt" (a unit's
    /// `display_name`; any other option shows its id).
    OfferedNames,
    /// The `metadata` of an option of `MinePathChoiceStep` (`mine_count`, `mine_hexes`, `path`): the
    /// `option`-th of `rules::mine_paths` from `unit` to `dest` (the search runs again at the time
    /// of writing; the state does not change while the request waits).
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
    /// Python's `str(value)`.
    fn text(self, game: &Game, st: &State, offered: &[Sel]) -> String {
        match self {
            V::None => "None".into(),
            V::Bool(b) => if b { "True" } else { "False" }.into(),
            V::Int(n) => n.to_string(),
            V::Signed(n) => format!("{n:+}"),
            V::Unit(e) => game.unit_py_id(st, e),
            V::UnitName(e) if st.kind_of(e).is_none() => game.unit_py_id(st, e),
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
            // The effect may be gone by the time the event is written: then the number is all there is.
            V::Effect(n) => st
                .active_effects
                .iter()
                .find(|e| e.id == n)
                .map_or_else(|| format!("eff_e_{n}"), |e| e.id_text()),
            V::Token(t) => t.name().into(),
            V::MinePath { .. } => "MinePath".into(),
            V::Offered => {
                let ids: Vec<String> = offered
                    .iter()
                    .map(|o| format!("'{}'", option_id(game, st, o)))
                    .collect();
                format!("[{}]", ids.join(", "))
            }
            V::OfferedNames => {
                let names: Vec<String> = offered
                    .iter()
                    .map(|o| match o {
                        Sel::Entity(e) => V::UnitName(*e).text(game, st, &[]),
                        o => option_id(game, st, o),
                    })
                    .collect();
                names.join(" or ")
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

/// `{"mine_count", "mine_hexes", "path"}` of an option of `MinePathChoiceStep`.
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

/// The value of a key of `GameEvent.metadata` or `InputRequest.context`.
#[derive(Clone, Debug, PartialEq)]
pub enum Meta {
    V(V),
    /// Fixed text: the value of a Python enum ("kill", "THIS_TURN").
    Str(&'static str),
    List(Vec<V>),
    /// `rune_slots` (RUNES_PLACED): `{"1": "axe", ...}`, one rune at a time.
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

/// A Python text that is only written at the edge: the fixed text, with `{}` where each value goes
/// (the `{...}` of an f-string, in order). Does not allocate.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Prompt {
    pub text: &'static str,
    pub args: [V; 4],
}

impl Prompt {
    /// A fixed text.
    pub const fn new(text: &'static str) -> Prompt {
        Prompt {
            text,
            args: [V::None; 4],
        }
    }

    /// An f-string: `Prompt::with("Choose action for card {}", &[V::CardName(card)])`.
    pub fn with(text: &'static str, args: &[V]) -> Prompt {
        let mut prompt = Prompt::new(text);
        prompt.args[..args.len()].copy_from_slice(args);
        prompt
    }

    /// The text as Python writes it. `offered` are the request's options (for `V::Offered`).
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

/// Builds the `EventType` enum and the name of each type in Python.
macro_rules! event_types {
    ($($name:ident = $py:literal,)*) => {
        /// `GameEventType` (`domain/events.py`), all the types.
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

/// `GameEvent` (`domain/events.py`), with Python's fields. The ids are Rust's and become
/// text in `event_json`.
#[derive(Clone, Debug, PartialEq)]
pub struct GameEvent {
    pub event_type: EventType,
    pub actor_id: Option<EntityId>,
    pub target_id: Option<EntityId>,
    pub from_hex: Option<Hex>,
    pub to_hex: Option<Hex>,
    /// In the order Python writes the dictionary.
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

    /// `actor_id`. Accepts `EntityId` or `Option<EntityId>`.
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

    /// A `metadata` key.
    pub fn meta(mut self, key: &'static str, value: impl Into<Meta>) -> GameEvent {
        self.metadata.push((key, value.into()));
        self
    }
}

/// A game's events (`State::events`). `list` is the on/off switch: training and
/// search leave it as `None` (the default), and `State::emit` does not even build the event.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Events {
    /// Some event came out since someone lowered this mark. It is all the rehearsal (`engine/probe.rs`)
    /// needs to know.
    pub seen: bool,
    /// The request numbers (`Request::context` and `Request::option_info`) are filled in: what
    /// the rule-of-thumb bot reads to score an option. It is their own switch, separate from
    /// event collection: the live game turns on both, the rule of thumb only this one. When off, the
    /// request is born without them and costs nothing.
    pub numbers: bool,
    /// With someone collecting (the live game): the events, in order, until someone takes them
    /// (`State::take_events`).
    pub list: Option<Vec<GameEvent>>,
}

impl Events {
    /// Collection on: `st.events = Events::on()`. It also turns on the request numbers.
    pub fn on() -> Events {
        Events {
            seen: false,
            numbers: true,
            list: Some(Vec::new()),
        }
    }

    /// Only the request numbers, without collecting events: `st.events = Events::numbers_only()`.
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

/// `GameEvent.model_dump()`: the event as it goes on the wire, before the per-player filter.
pub fn event_json(game: &Game, st: &State, e: &GameEvent) -> Value {
    let unit = |u: Option<EntityId>| u.map(|u| game.unit_py_id(st, u));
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

/// `InputOption.id` of an option.
pub fn option_id(game: &Game, st: &State, s: &Sel) -> String {
    match s {
        Sel::Action(a) => a.name().into(),
        Sel::Entity(e) => game.unit_py_id(st, *e),
        Sel::Card(c) => game.cards[*c as usize].id.clone(),
        Sel::Hex(h) => format!("hex_{}_{}_{}", h.q, h.r, h.s()),
        Sel::Int(n) => n.to_string(),
        Sel::Choice(c) => c.as_str().into(),
        Sel::Color(c) => c.name().into(),
        Sel::Rune(r) => r.name().into(),
    }
}

/// `selection_value`: the value the player sends back to choose the option.
pub fn selection_json(game: &Game, st: &State, s: &Sel) -> Value {
    match s {
        Sel::Hex(h) => hex_json(*h),
        Sel::Int(n) => json!(n),
        s => json!(option_id(game, st, s)),
    }
}

/// `InputOption.text` of an option: what the step wrote (`option_info`) or the default.
fn option_text(game: &Game, st: &State, r: &Request, i: usize) -> String {
    match (r.option_info.get(i), &r.options[i]) {
        (Some(info), _) => info.text.render(game, st, &r.options),
        (None, Sel::Hex(h)) => format!("({},{},{})", h.q, h.r, h.s()),
        (None, Sel::Choice(c)) => c.text().into(),
        (None, Sel::Rune(r)) => r.title().into(),
        (None, s) => option_id(game, st, s),
    }
}

/// `InputRequest.player_id`: the hero's id, `team:COLOR` or `simultaneous`.
pub fn player_id(game: &Game, p: Player) -> String {
    match p {
        Player::Hero(h) => game.heroes[h as usize].id.clone(),
        Player::Team(t) => format!("team:{}", t.name()),
        Player::Simultaneous => "simultaneous".into(),
    }
}

/// `InputRequest.to_dict()` without the `request_id` (which belongs to the server): the request as it goes on the wire.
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
        // The tiles of `CHOOSE_RESPAWN` come in the context (`valid_hexes`).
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
    // The options that stay on offer but that the offer filter would have hidden from a bot (a human seat
    // with `human_offer_filter`): this server's addition, absent unless something is disabled.
    if !r.disabled.is_empty() {
        let disabled: Value = r
            .disabled
            .iter()
            .map(|d| json!({"value": selection_json(game, st, &d.option), "reason": d.reason.name()}))
            .collect();
        out.insert("disabled_options".into(), disabled);
    }
    for (k, v) in &r.context {
        if !out.contains_key(*k) {
            out.insert(k.to_string(), v.json(game, st, &r.options));
        }
    }
    Value::Object(out)
}

/// The `players` of `UPGRADE_PHASE` (`ResolveUpgradesStep`): per hero, how many upgrades are missing and
/// the offered pairs, with the whole cards.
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

/// `Card.model_dump(mode="json")`: the whole card, as the frontend receives it. `is_active_base` and
/// `metadata` are not represented in the `State` (no ported hero changes them) and come out as the default.
/// `enraged_active_override` is the Unbound Fury computation (`rules::has_unbound_fury`): Python
/// turns it on in all the hero's cards when the ultimate opens, and it never turns off.
pub fn card_json(game: &Game, st: &State, c: CardId) -> Value {
    let def = &game.cards[c as usize];
    let inst = &st.cards[c as usize];
    // Rules version 2 and below overwrite the printed initiative (`CardInst::PRINTED`).
    let printed = inst.initiative_override >= CardInst::PRINTED;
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
        "initiative": if printed { (inst.initiative_override & !CardInst::PRINTED) as i8 } else { def.initiative },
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
    // `exclude_if=lambda v: v is None`: only appears with Hurry Up! on top of the card.
    if inst.initiative_override != 0 && !printed {
        card["initiative_override"] = json!(inst.initiative_override);
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_and_prompts_are_small() {
        // A `Prompt` goes in every request and every `SelectStep`: it cannot be heavy.
        assert_eq!(size_of::<V>(), 8);
        assert_eq!(size_of::<Prompt>(), 48);
    }
}
