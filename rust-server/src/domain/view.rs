//! The game view for a recipient (Python's `build_view`, `goa2/domain/views.py`).
//!
//! 23 keys, in Python's order. Visibility only depends on whether the card is face up and whether the hero
//! is the recipient, not on team: the owner sees their hand, deck and face-up cards;
//! the others see only `{count}`, the hand as `[]` and the face-up cards with the face masked.
//!
//! Built directly with `json!`, correct before fast (slice F1a); F3 swaps the board and the
//! pieces that are the same for everyone for ready-made templates. Checked against Python by CRC at each
//! decision of the recorded games (`tests/trace.rs`).
//!
//! What the view still does not show, because the engine does not have it: the clock and the time control
//! (`time_control`, `clock`, F6), `board_entities` and `hero_pieces` (multi-piece
//! heroes and turrets), Emmitt's two-phase card (`extra_turn_card`,
//! `can_commit_second_card`), Snorri's runes, Gydion's wish count and
//! `card_reveal` (Cordelia: the beta hero is not ported). They come out with the "nothing" value. Bain's public
//! guess (`card_guess`) and the markers already come from the state.

use crate::data::{Action, CardState, Tier};
use crate::domain::board::{SpawnKind, SpawnPoint, Team};
use crate::domain::state::{CardId, EntityId, EntityKind, Game, Phase, State, TokenType};
use crate::domain::wire::hex_json;
use crate::engine::active::ActiveEffect;
use crate::engine::rules;
use crate::engine::starting_positions::{self, SwapRequest};
use serde_json::{Map, Value, json};

/// A JSON object built directly. `json!` serializes again each value that is not a literal
/// (it deep-copies each `Value` it receives), and the view puts cards, heroes and the board inside
/// other objects: here each value enters through `Value::from`, with no copy.
macro_rules! obj {
    ({ $($key:literal : $value:expr),* $(,)? }) => {{
        let mut map = Map::with_capacity([$($key),*].len());
        $( map.insert($key.into(), Value::from($value)); )*
        Value::Object(map)
    }};
}

/// Who the view is built for.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Viewer {
    /// A player (index into `Game::heroes`).
    Hero(u8),
    Spectator,
    /// The administrator viewer (`reveal_all`); never leaves the live game.
    All,
}

impl Viewer {
    /// The recipient is hero `h` (or sees everything, in `reveal_all`).
    fn owns(self, h: u8) -> bool {
        self == Viewer::All || self == Viewer::Hero(h)
    }
}

/// The two big parts of the view: the board, the same for all recipients, and each hero,
/// which only changes with the recipient being the owner or not (`own`). The server builds both whole
/// (`Full`); the parity check swaps each for a mark and joins the CRC of the parts it already has,
/// instead of building and serializing everything for each recipient (`tests/trace.rs`).
pub trait Pieces {
    fn board(&mut self, game: &Game, st: &State) -> Value;
    fn hero(&mut self, game: &Game, st: &State, h: u8, own: bool) -> Value;
}

/// The parts really built.
pub struct Full;

impl Pieces for Full {
    fn board(&mut self, game: &Game, st: &State) -> Value {
        board(game, st)
    }

    fn hero(&mut self, game: &Game, st: &State, h: u8, own: bool) -> Value {
        hero_view(game, st, h, own)
    }
}

/// The `view` of a `STATE_UPDATE`.
pub fn build(game: &Game, st: &State, viewer: Viewer) -> Value {
    build_with(game, st, viewer, &mut Full)
}

/// The same with the big parts coming from `pieces`.
pub fn build_with(game: &Game, st: &State, viewer: Viewer, pieces: &mut dyn Pieces) -> Value {
    build_requests(game, st, viewer, pieces, &[])
}

/// The live game's view: `requests` are the pending starting-position swap requests
/// (`starting_position.requests`), which live in the `Session` and not in the `State`.
pub fn build_live(game: &Game, st: &State, viewer: Viewer, requests: &[SwapRequest]) -> Value {
    build_requests(game, st, viewer, &mut Full, requests)
}

fn build_requests(
    game: &Game,
    st: &State,
    viewer: Viewer,
    pieces: &mut dyn Pieces,
    requests: &[SwapRequest],
) -> Value {
    let mut view = head_fields(game, st);
    view.insert(
        "unresolved_cards".into(),
        Value::Array(unresolved_cards(game, st, viewer)),
    );
    view.extend(mid_fields(game, st));
    let teams: Map<String, Value> = [Team::Red, Team::Blue]
        .into_iter()
        .map(|t| (t.name().to_string(), team_view(game, st, t, viewer, pieces)))
        .collect();
    view.insert("teams".into(), Value::Object(teams));
    view.insert("board".into(), pieces.board(game, st));
    view.insert("effects".into(), effects(game, st));
    view.insert("markers".into(), markers(game, st));
    view.insert("tokens".into(), tokens(game, st, viewer));
    view.insert("board_entities".into(), board_entities(game, st));
    view.insert("hero_pieces".into(), hero_pieces(game, st));
    view.insert("card_guess".into(), card_guess(game, st));
    view.insert("card_reveal".into(), Value::Null);
    let position = match viewer {
        Viewer::Hero(h) => starting_positions::position_view(game, st, h, requests),
        _ => None,
    };
    view.insert("starting_position".into(), position.unwrap_or(Value::Null));
    view.insert("time_control".into(), Value::Null);
    view.insert("clock".into(), Value::Null);
    Value::Object(view)
}

/// The first five keys of the view, the same for everyone: phase, round, turn, who is acting and the
/// heroes who have not yet resolved.
pub fn head_fields(game: &Game, st: &State) -> Map<String, Value> {
    let actor = st.current_actor.map(|e| game.unit_py_id(st, e));
    let hero_id = |h: &u8| game.heroes[*h as usize].id.as_str();
    let mut view = Map::new();
    view.insert("phase".into(), json!(st.phase.name()));
    view.insert("round".into(), json!(st.round));
    view.insert("turn".into(), json!(st.turn));
    view.insert("current_actor_id".into(), json!(actor));
    view.insert(
        "unresolved_hero_ids".into(),
        json!(st.unresolved.iter().map(hero_id).collect::<Vec<_>>()),
    );
    view
}

/// The keys between `unresolved_cards` and `teams`, the same for everyone: the lanes, the waves, the
/// cheat and the tiebreaker.
pub fn mid_fields(game: &Game, st: &State) -> Map<String, Value> {
    let lanes = &game.board.lanes;
    let zone_id = |z: u8| game.board.zones[z as usize].id.as_str();
    let mut view = Map::new();
    // Old field, for a single lane: with more than one, `null`.
    view.insert(
        "active_zone_id".into(),
        match &st.battle_zones[..] {
            [z] => json!(zone_id(*z)),
            _ => Value::Null,
        },
    );
    view.insert(
        "battle_zones".into(),
        lanes
            .iter()
            .zip(st.battle_zones.iter())
            .map(|(l, z)| (l.id.clone(), json!(zone_id(*z))))
            .collect::<Map<_, _>>()
            .into(),
    );
    view.insert(
        "wave_counters".into(),
        lanes
            .iter()
            .zip(st.waves.iter())
            .map(|(l, w)| (l.id.clone(), json!(w)))
            .collect::<Map<_, _>>()
            .into(),
    );
    view.insert("cheats_enabled".into(), json!(game.cheats_enabled));
    view.insert("tie_breaker_team".into(), json!(st.tie_breaker.name()));
    view
}

/// `_build_hero_pieces_view`: the pieces of the multi-piece hero, on the board or in the supply.
pub fn hero_pieces(game: &Game, st: &State) -> Value {
    let mut out = Map::new();
    for gh in &game.heroes {
        for &p in &gh.pieces {
            out.insert(
                game.entity_py_id(&st.entities[p as usize]),
                obj!({
                    "owner_hero_id": gh.id.as_str(),
                    "team": gh.team.name(),
                    "position": st.pos[p as usize].map_or(Value::Null, |t| hex_json(game.board.tile(t).hex)),
                }),
            );
        }
    }
    Value::Object(out)
}

/// `_build_board_view`: the board, public and the same for everyone.
pub fn board(game: &Game, st: &State) -> Value {
    let b = &game.board;
    let mut tiles = Map::with_capacity(b.tiles.len());
    for &t in &b.py_order {
        let occupant = st.occupant[t as usize].map(|e| game.entity_py_id(&st.entities[e as usize]));
        let (key, tile) = tile_entry(game, t, occupant);
        tiles.insert(key, tile);
    }
    obj!({
        "map": b.map_id.as_str(),
        "tiles": tiles,
        "zones": zones(game),
        "entity_locations": entity_locations(game, st),
    })
}

/// A tile of `board.tiles`: the key (`q_r_s`) and the value, with whoever is on it.
pub(crate) fn tile_entry(
    game: &Game,
    t: crate::domain::board::TileId,
    occupant: Option<String>,
) -> (String, Value) {
    let b = &game.board;
    let tile = b.tile(t);
    let h = tile.hex;
    (
        format!("{}_{}_{}", h.q, h.r, h.s()),
        obj!({
            "hex": hex_json(h),
            "zone_id": tile.zone.map(|z| b.zones[z as usize].id.as_str()),
            "is_terrain": tile.terrain,
            "occupant_id": occupant,
            "spawn_point": tile.spawn.map(|i| spawn_point(&b.spawn_points[i as usize])),
        }),
    )
}

/// `board.zones`: does not change during the game.
pub(crate) fn zones(game: &Game) -> Map<String, Value> {
    let b = &game.board;
    b.zones
        .iter()
        .map(|z| {
            (
                z.id.clone(),
                obj!({
                    "id": z.id.as_str(),
                    "neighbors": z.py_neighbors.iter()
                        .map(|n| b.zones[*n as usize].id.as_str())
                        .collect::<Vec<_>>(),
                    "spawn_points": z.spawn_points.iter()
                        .map(|i| spawn_point(&b.spawn_points[*i as usize]))
                        .collect::<Vec<_>>(),
                }),
            )
        })
        .collect()
}

/// `board.entity_locations`: where each unit is, in the order it entered the board.
pub fn entity_locations(game: &Game, st: &State) -> Map<String, Value> {
    st.board_order()
        .into_iter()
        .map(|e| {
            let at = st.pos[e as usize].map(|t| game.board.tile(t).hex);
            (
                game.entity_py_id(&st.entities[e as usize]),
                at.map_or(Value::Null, hex_json),
            )
        })
        .collect()
}

fn spawn_point(sp: &SpawnPoint) -> Value {
    let (kind, minion) = match sp.kind {
        SpawnKind::Hero => ("HERO", None),
        SpawnKind::Minion(m) => ("MINION", Some(m.name())),
    };
    obj!({
        "location": hex_json(sp.hex),
        "team": sp.team.name(),
        "type": kind,
        "minion_type": minion,
    })
}

/// `_build_team_view`.
fn team_view(
    game: &Game,
    st: &State,
    team: Team,
    viewer: Viewer,
    pieces: &mut dyn Pieces,
) -> Value {
    let heroes: Vec<Value> = game
        .heroes
        .iter()
        .enumerate()
        .filter(|(_, g)| g.team == team)
        .map(|(h, _)| {
            let mut v = pieces.hero(game, st, h as u8, viewer.owns(h as u8));
            // `reveal_all` sees everything but is not a player: no "can play the second card".
            if viewer == Viewer::All
                && let Some(o) = v.as_object_mut()
                && let Some(flag) = o.get_mut("can_commit_second_card")
            {
                *flag = Value::Bool(false);
            }
            v
        })
        .collect();
    let mut view = team_head(game, st, team);
    view.insert("heroes".into(), Value::Array(heroes));
    view.insert("minions".into(), Value::Array(team_minions(game, st, team)));
    Value::Object(view)
}

/// The first three keys of a team, before `heroes`.
pub fn team_head(game: &Game, st: &State, team: Team) -> Map<String, Value> {
    let (_, starting) = crate::domain::state::game_config(
        game.game_type,
        game.heroes.len(),
        game.board.lanes.len(),
    )
    .unwrap_or_default();
    let mut view = Map::new();
    view.insert("color".into(), Value::from(team.name()));
    view.insert("life_counters".into(), Value::from(st.lives[team.index()]));
    view.insert("starting_life_counters".into(), Value::from(starting));
    view
}

/// A team's minions (`minions`).
pub fn team_minions(game: &Game, st: &State, team: Team) -> Vec<Value> {
    st.minions[team.index()]
        .iter()
        .map(|&m| minion_view(game, st, m))
        .collect()
}

/// `_build_minion_view`.
fn minion_view(game: &Game, st: &State, m: EntityId) -> Value {
    let e = &st.entities[m as usize];
    let EntityKind::Minion { team, kind, .. } = e.kind else {
        return Value::Null;
    };
    let heavy = kind == crate::domain::board::MinionType::Heavy;
    obj!({
        "id": game.entity_py_id(e),
        "type": kind.name(),
        "team": team.name(),
        "value": if heavy { 4 } else { 2 },
        "is_heavy": heavy,
    })
}

/// `_build_hero_view`.
pub fn hero_view(game: &Game, st: &State, h: u8, own: bool) -> Value {
    let hs = &st.heroes[h as usize];
    let g = &game.heroes[h as usize];
    // Until the end of the upgrade phase, the others' items are the ones from before it.
    let reveal = if own {
        None
    } else {
        st.upgrade_reveal
            .as_ref()
            .and_then(|r| r.0.iter().find(|(x, _)| *x == h))
    };
    let items = reveal.map_or(&hs.items, |(_, items)| items);
    let items: Map<String, Value> = items
        .iter()
        .map(|(s, v)| (s.name().to_string(), json!(v)))
        .collect();
    let spells = || {
        g.spells
            .clone()
            .filter(|&c| game.cards.get(c as usize).is_some())
    };
    let in_state = |s: CardState| -> Vec<CardId> {
        spells()
            .filter(|&c| st.cards[c as usize].state == s)
            .collect()
    };
    let spellbook = in_state(CardState::Spellbook);
    let cast_spells = in_state(CardState::OutsideSpellbook);
    let hand: Vec<Value> = if own {
        hs.hand
            .iter()
            .map(|&c| card_view(game, st, c, true))
            .collect()
    } else {
        Vec::new()
    };
    let deck: Value = if own {
        g.deck
            .clone()
            .map(|c| card_view(game, st, c, true))
            .collect()
    } else {
        obj!({"count": g.deck.len()})
    };
    let spellbook_view: Value = if g.spells.is_empty() {
        Value::Null
    } else if own {
        spellbook
            .iter()
            .map(|&c| card_view(game, st, c, true))
            .collect()
    } else {
        obj!({"count": spellbook.len()})
    };
    // During two-card planning, the first confirmed card takes the place of the extra one
    // (the turn's card points to the last commit); after the reveal, it is the second card.
    let extra = if st.phase == crate::domain::state::Phase::Planning && hs.pending_second.is_some()
    {
        st.pending_inputs
            .iter()
            .find(|(x, _)| *x == h)
            .and_then(|p| p.1)
    } else {
        hs.extra
    };
    let played: Vec<Value> = hs
        .played
        .iter()
        .map(|c| c.map_or(Value::Null, |c| card_outside_hand(game, st, c, own)))
        .collect();
    let discard: Vec<Value> = hs
        .discard
        .iter()
        .map(|&c| card_outside_hand(game, st, c, true))
        .collect();
    obj!({
        "id": g.id.as_str(),
        "name": g.name.as_str(),
        "title": g.title.as_deref(),
        "team": g.team.name(),
        "level": hs.level,
        "gold": hs.gold,
        "items": items,
        "wish_cast_count": hs.wish_cast_count,
        "rune_slots": hs.rune_slots.map_or_else(Map::new, |slots| {
            slots
                .iter()
                .enumerate()
                .map(|(i, r)| ((i + 1).to_string(), json!(r.name())))
                .collect()
        }),
        "hand": hand,
        "hand_size": hs.hand.len(),
        "deck": deck,
        "spellbook": spellbook_view,
        "cast_spells": cast_spells.iter().map(|&c| card_view(game, st, c, true)).collect::<Vec<_>>(),
        "played_cards": played,
        "current_turn_card": hs.current.map(|c| card_view(game, st, c, own)),
        "extra_turn_card": extra.map(|c| card_view(game, st, c, own)),
        // Only the owner sees it (`build_requests` erases it in `reveal_all`, which is not a player).
        "can_commit_second_card": own
            && crate::engine::phases::planning_open_for_second_card(game, st, h),
        "discard_pile": discard,
        "ultimate_card": g.ultimate.map(|c| card_view(game, st, c, own)),
    })
}

/// `_build_card_view_outside_hand`: in the discard and in already resolved slots, a face-down card
/// is a secret for everyone, the owner included.
fn card_outside_hand(game: &Game, st: &State, c: CardId, own: bool) -> Value {
    card_view(game, st, c, own && !st.cards[c as usize].facedown)
}

/// `_build_card_view`: the whole card (owner or face-up card) or the masked face (another hero's
/// face-up card: no id, name, image, range or radius).
pub fn card_view(game: &Game, st: &State, c: CardId, own: bool) -> Value {
    let def = &game.cards[c as usize];
    let inst = &st.cards[c as usize];
    let active = crate::engine::rules::card_is_active(game, st, c);
    if own || !inst.facedown {
        let print = crate::data::card_print(&def.id);
        let secondary: Map<String, Value> = def
            .secondary_actions
            .iter()
            .map(|(a, v)| (a.name().to_string(), json!(v)))
            .collect();
        let mut card = Map::new();
        card.insert("id".into(), json!(def.id));
        card.insert("name".into(), json!(def.name));
        card.insert(
            "image_id".into(),
            json!(print.and_then(|p| p.image_id.as_deref()).unwrap_or("")),
        );
        card.insert("tier".into(), json!(def.tier));
        card.insert("color".into(), json!(def.color));
        card.insert(
            "primary_action".into(),
            json!(def.primary_action.map(Action::name)),
        );
        card.insert(
            "primary_action_value".into(),
            json!(def.primary_action_value),
        );
        card.insert("secondary_actions".into(), Value::Object(secondary));
        card.insert("effect_id".into(), json!(def.effect_id));
        card.insert(
            "effect_text".into(),
            json!(print.and_then(|p| p.effect_text.as_deref()).unwrap_or("")),
        );
        card.insert(
            "initiative".into(),
            json!(rules::effective_initiative(game, st, c)),
        );
        card.insert("state".into(), json!(inst.state));
        card.insert("is_facedown".into(), json!(inst.facedown));
        card.insert("is_ranged".into(), json!(def.is_ranged));
        card.insert("range_value".into(), json!(def.range_value));
        card.insert("radius_value".into(), json!(def.radius_value));
        card.insert("item".into(), json!(def.item.map(|s| s.name())));
        card.insert("is_active".into(), json!(active));
        if let Some(rank) = print.and_then(|p| p.spell_rank) {
            card.insert("spell_rank".into(), json!(rank));
        }
        Value::Object(card)
    } else {
        // `current_*`: what the face-up card shows. HOLD is never a secret.
        let hold = def
            .secondary_actions
            .iter()
            .any(|(a, _)| *a == Action::Hold);
        obj!({
            "tier": json!(Tier::Untiered),
            "color": Value::Null,
            "primary_action": Value::Null,
            "primary_action_value": Value::Null,
            "secondary_actions": if hold { obj!({"HOLD": 0}) } else { Value::Object(Map::new()) },
            "effect_id": Value::Null,
            "effect_text": "",
            "initiative": 0,
            "state": json!(inst.state),
            "is_facedown": inst.facedown,
            "item": Value::Null,
            "is_active": active,
        })
    }
}

/// `_build_unresolved_cards_view`: in resolution, the cards in the order the heroes act.
pub(crate) fn unresolved_cards(game: &Game, st: &State, viewer: Viewer) -> Vec<Value> {
    if st.phase != Phase::Resolution {
        return Vec::new();
    }
    // Whoever is resolving the card (and not `current_actor`: the defense puts the defender in its place, who
    // is still pending and would appear twice).
    let acting = st.resolution_owner.or_else(|| st.actor_hero());
    let mut heroes = st.unresolved.clone();
    if let Some(a) = acting
        && !heroes.contains(&a)
    {
        heroes.insert(0, a);
    }
    struct Entry {
        hero: u8,
        initiative: i32,
        team: Team,
        card: Value,
    }
    let mut entries: Vec<Entry> = heroes
        .iter()
        .filter_map(|&h| {
            let card = st.heroes[h as usize].current?;
            let base = rules::base_stat(game, st, card, crate::data::Stat::Initiative);
            let initiative = rules::computed_stat(
                game,
                st,
                st.hero_entity(h),
                crate::data::Stat::Initiative,
                base,
            );
            Some(Entry {
                hero: h,
                initiative,
                team: game.heroes[h as usize].team,
                card: card_view(game, st, card, viewer.owns(h)),
            })
        })
        .collect();
    // Highest initiative first (the lowest, with Emmitt's Reverse Time); whoever acts now, first
    // among equals. The sort is stable.
    let sign = if crate::engine::phases::initiative_is_reversed(st) {
        1
    } else {
        -1
    };
    entries.sort_by_key(|e| (sign * e.initiative, acting != Some(e.hero)));
    // Each tie between teams flips the coin after the winner's turn: the following ties go
    // to the other team.
    let mut coin = st.tie_breaker;
    let mut ordered: Vec<Entry> = Vec::with_capacity(entries.len());
    let mut rest = entries.into_iter().peekable();
    while let Some(first) = rest.next() {
        let mut group = vec![first];
        while let Some(next) = rest.next_if(|e| e.initiative == group[0].initiative) {
            group.push(next);
        }
        while !group.is_empty() {
            let mixed = group.iter().any(|e| e.team != group[0].team);
            let pick = if mixed {
                let at = if Some(group[0].hero) == acting {
                    0
                } else {
                    group.iter().position(|e| e.team == coin).unwrap_or(0)
                };
                coin = coin.other();
                at
            } else {
                0
            };
            ordered.push(group.remove(pick));
        }
    }
    ordered
        .into_iter()
        .map(|e| {
            obj!({
                "hero_id": game.heroes[e.hero as usize].id.as_str(),
                "initiative": e.initiative,
                "card": e.card,
            })
        })
        .collect()
}

/// `_build_effects_view`.
pub fn effects(game: &Game, st: &State) -> Value {
    st.active_effects
        .iter()
        .map(|e| effect_view(game, st, e))
        .collect()
}

fn effect_view(game: &Game, st: &State, e: &ActiveEffect) -> Value {
    let unit = |u: EntityId| game.entity_py_id(&st.entities[u as usize]);
    // An origin that names no unit of the game (an override's) shows the text it was given.
    let origin_id = match e.scope.origin {
        Some(crate::domain::state::FOREIGN) => e
            .extra
            .as_deref()
            .and_then(|x| x.origin_text.as_deref())
            .map(Value::from),
        other => other.map(|o| Value::from(unit(o))),
    };
    // Wasp's Static Barrier: the radius is measured from this unit's current position (it moves with her).
    // An origin that names no unit of the game (an override's) shows the text it was given.
    let barrier_origin_id = match e.barrier_origin {
        Some(crate::domain::state::FOREIGN) => e
            .extra
            .as_deref()
            .and_then(|x| x.barrier_origin_text.as_deref())
            .map(Value::from),
        other => other.map(|o| Value::from(unit(o))),
    };
    json!({
        "id": e.id_text(),
        "type": e.effect_type.name(),
        "source_card_id": e.source_card.map(|c| game.cards[c as usize].id.as_str()),
        "duration": e.duration.name(),
        "is_active": e.is_active,
        "scope": {
            "shape": e.scope.shape.name(),
            "range": e.scope.range,
            "origin_id": origin_id,
            "origin": e.origin_hex.map(|h| json!({"q": h.q, "r": h.r, "s": h.s()})),
            "affects": e.scope.affects.name(),
        },
        "stat_type": e.stat_type.map(|s| s.name()),
        "stat_value": e.stat_value,
        "split_axis": e.split_axis.map(|a| a.name()),
        "split_value": e.split_value,
        "named_color": e.named_color.map(|c| c.name()),
        "barrier_radius": e.barrier_radius,
        "barrier_origin_id": barrier_origin_id,
    })
}

/// `_build_markers_view`: one entry per marker type ever placed, in the order of the
/// first placement; returned to the supply, it stays with everything null (`State::marker_order`).
pub fn markers(game: &Game, st: &State) -> Value {
    let id = |e: EntityId| game.entity_py_id(&st.entities[e as usize]);
    st.marker_order
        .iter()
        .map(|t| {
            let entry = match st.markers[t as usize] {
                Some(m) => json!({
                    "target_id": id(m.target),
                    "value": m.value,
                    "source_id": m.source.map(id),
                }),
                None => json!({"target_id": null, "value": 0, "source_id": null}),
            };
            (t.name().to_string(), entry)
        })
        .collect::<Map<_, _>>()
        .into()
}

/// `_build_card_guess_view`: the guess in progress, public. The card only appears after the reveal,
/// with the whole face (like `_build_revealed_card_view`), wherever it is (the target's hand or
/// discard); face up even if it is face down.
pub(crate) fn card_guess(game: &Game, st: &State) -> Value {
    let Some(guess) = &st.card_guess else {
        return Value::Null;
    };
    if guess.attempts.is_empty() {
        return Value::Null;
    }
    let attempts: Vec<Value> = guess
        .attempts
        .iter()
        .map(|a| {
            // `get_hero(victim_id)`: the hand's owner (the target can be the piece of a multi-piece
            // hero).
            let hand_owner = st.hero_of(a.victim);
            let victim = hand_owner.map(|h| &st.heroes[h as usize]);
            let card = a
                .correct
                .filter(|_| {
                    victim.is_some_and(|v| v.hand.contains(&a.card) || v.discard.contains(&a.card))
                })
                .map(|_| {
                    let mut face = card_view(game, st, a.card, true);
                    if let Some(map) = face.as_object_mut() {
                        map.insert("is_facedown".into(), Value::Bool(false));
                    }
                    face
                });
            obj!({
                "attempt": a.attempt,
                "victim_id": game.entity_py_id(&st.entities[a.victim as usize]),
                "card": card.unwrap_or(Value::Null),
                "guessed_color": a.guessed.map(|c| c.name()),
                "actual_color": a.actual.map(|c| c.name()),
                "correct": a.correct,
            })
        })
        .collect();
    obj!({
        "guesser_id": game.heroes[guess.guesser as usize].id.as_str(),
        "attempts": attempts,
    })
}

/// `TokenType.value.replace("_", " ").title()`: "mine_blast" becomes "Mine Blast".
fn token_name(t: TokenType) -> String {
    t.name()
        .split('_')
        .map(|w| {
            let mut c = w.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// `_build_board_entities_view`: Trinkets' Turret, after the first placement (Python
/// registers it at that moment and keeps it, with no tile, when it leaves the board).
pub fn board_entities(game: &Game, st: &State) -> Value {
    let Some(turret) = st.turret() else {
        return json!([]);
    };
    let ent = &st.entities[turret as usize];
    let Some(owner) = ent.owner else {
        return json!([]);
    };
    let hex = st.pos[turret as usize].map(|p| game.board.tile(p).hex);
    Value::Array(vec![obj!({
        "id": game.entity_py_id(ent),
        "name": "Turret",
        "entity_kind": "turret",
        "owner_id": game.heroes[owner as usize].id.as_str(),
        "is_obstacle": true,
        "hex": hex.map_or(Value::Null, hex_json),
    })])
}

/// `_build_tokens_view`: the tokens on the board, by id (in text order); another
/// hero's face-down mine shows up as "mine".
pub fn tokens(game: &Game, st: &State, viewer: Viewer) -> Value {
    let mut placed: Vec<(String, EntityId, TokenType)> = st
        .token_pool
        .iter()
        .flatten()
        .filter(|&&e| st.pos[e as usize].is_some())
        .filter_map(|&e| match st.entities[e as usize].kind {
            EntityKind::Token(t) => Some((game.entity_py_id(&st.entities[e as usize]), e, t)),
            _ => None,
        })
        .collect();
    placed.sort_by(|a, b| a.0.cmp(&b.0));
    placed
        .into_iter()
        .map(|(id, e, t)| {
            let ent = &st.entities[e as usize];
            let owner_is_viewer = matches!(viewer, Viewer::Hero(me) if ent.owner == Some(me));
            let hidden = t.is_mine() && viewer != Viewer::All && !owner_is_viewer;
            let hex = st.pos[e as usize].map(|p| game.board.tile(p).hex);
            obj!({
                "id": id,
                "name": if hidden { "Mine".to_string() } else { token_name(t) },
                "token_type": if hidden { "mine" } else { t.name() },
                "owner_id": ent.owner.map(|h| game.heroes[h as usize].id.as_str()),
                "is_facedown": t.is_mine(),
                "is_passable": t.is_mine(),
                "hex": hex.map_or(Value::Null, hex_json),
            })
        })
        .collect()
}
