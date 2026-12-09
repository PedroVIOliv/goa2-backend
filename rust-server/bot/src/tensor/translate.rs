//! The position's graph (Python's `project_snapshot` + `encode_snapshot`): from the player's view to the
//! piece and edge tables, in the order and with the numbers that Python records.
//!
//! The view comes from the engine (`goa2::domain::view`, the same one the server sends to the frontend); the
//! board, which does not change in the game, comes from the per-map cache (`map.rs`). Each piece is a vector of
//! values (`V`) that the schema's plan (`plan.rs`) reads; the row order is that of the reference's text
//! (`unit:hero_x`, `card:owner:area:id`...), the edges' that of the origin and the destination.

use super::canon::canonical;
use super::hash::Scratch;
use super::kinds::{
    Card as CardSlot, EdgeKind, Effect as EffectSlot, Entity as EntitySlot, Global as GlobalSlot,
    Hero as HeroSlot, Kinds, Lane as LaneSlot, Marker as MarkerSlot, Team as TeamSlot,
    Token as TokenSlot, TokenKind, Unit as UnitSlot, UnitToUnit as UnitToUnitSlot,
    Zone as ZoneSlot,
};
use super::map::MapCache;
use super::plan::{MAX_SLOTS, Sink, TranslateError, V, blank, fail};
use super::schema::{FxMap, Record, SchemaError};
use crate::net::Position;
use goa2::domain::board::{Board, Hex, Team};
use goa2::domain::state::{Game, GameType, State};
use goa2::domain::view;
use goa2::engine::topology::are_connected_neutral;
use serde_json::{Map, Value};
use std::fmt::Write;
use std::ops::Range;

static NULL: Value = Value::Null;

/// The plans of a graph schema: the pieces and the edges.
pub struct GraphPlans {
    pub tokens: Kinds<TokenKind>,
    pub token_index: [u8; TokenKind::COUNT],
    pub edges: Kinds<EdgeKind>,
    pub edge_index: [u8; EdgeKind::COUNT],
}

impl GraphPlans {
    pub fn new(tokens: &[Record], relationships: &[Record]) -> Result<GraphPlans, SchemaError> {
        let tokens = Kinds::tokens(tokens)?;
        let edges = Kinds::edges(relationships)?;
        Ok(GraphPlans {
            token_index: tokens.index(),
            edge_index: edges.index(),
            tokens,
            edges,
        })
    }
}

/// The references of a table (the row in the pointed-to type's table and the type index), in row
/// order, one per reference column.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RefTable {
    pub index: Vec<i64>,
    pub kind: Vec<i64>,
}

impl RefTable {
    pub fn clear(&mut self) {
        self.index.clear();
        self.kind.clear();
    }
}

/// A translated position: what the network reads (`Position`) and the references, which the network does not use but the
/// `.npz` keeps.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Translated {
    pub position: Position,
    pub token_refs: Vec<RefTable>,
    pub edge_refs: Vec<RefTable>,
    pub context_refs: RefTable,
    pub candidate_refs: RefTable,
}

impl Translated {
    pub fn new(tokens: usize, edges: usize) -> Translated {
        Translated {
            position: Position {
                tokens: vec![Default::default(); tokens],
                edges: vec![Default::default(); edges],
                ..Position::default()
            },
            token_refs: vec![RefTable::default(); tokens],
            edge_refs: vec![RefTable::default(); edges],
            ..Translated::default()
        }
    }

    pub fn clear(&mut self) {
        self.position.clear();
        self.token_refs.iter_mut().for_each(RefTable::clear);
        self.edge_refs.iter_mut().for_each(RefTable::clear);
        self.context_refs.clear();
        self.candidate_refs.clear();
    }
}

/// The parts of the view that the graph reads, assembled by the engine's functions.
pub struct Snap {
    pub head: Map<String, Value>,
    pub mid: Map<String, Value>,
    /// In name order (`BLUE`, `RED`), as Python walks `teams`.
    pub teams: Vec<TeamSnap>,
    pub effects: Value,
    pub markers: Value,
    pub tokens: Value,
    pub entities: Value,
    pub pieces: Value,
    pub locations: Map<String, Value>,
}

pub struct TeamSnap {
    pub name: &'static str,
    pub head: Map<String, Value>,
    pub heroes: Vec<Value>,
    pub minions: Vec<Value>,
}

impl Snap {
    /// The view for hero `viewer` (`build_view(for_hero_id=...)`, without the board).
    pub fn new(game: &Game, st: &State, viewer: u8) -> Snap {
        let teams = [Team::Blue, Team::Red]
            .into_iter()
            .map(|team| TeamSnap {
                name: team.name(),
                head: view::team_head(game, st, team),
                heroes: game
                    .heroes
                    .iter()
                    .enumerate()
                    .filter(|(_, g)| g.team == team)
                    .map(|(h, _)| view::hero_view(game, st, h as u8, h as u8 == viewer))
                    .collect(),
                minions: view::team_minions(game, st, team),
            })
            .collect();
        Snap {
            head: view::head_fields(game, st),
            mid: view::mid_fields(game, st),
            teams,
            effects: view::effects(game, st),
            markers: view::markers(game, st),
            tokens: view::tokens(game, st, view::Viewer::Hero(viewer)),
            entities: view::board_entities(game, st),
            pieces: view::hero_pieces(game, st),
            locations: view::entity_locations(game, st),
        }
    }
}

/// What `project_snapshot` and the decision encoder add to the view.
pub struct Ctx<'a> {
    pub game: &'a Game,
    pub st: &'a State,
    pub snap: &'a Snap,
    pub perspective: &'static str,
    pub private_hero: &'a str,
    /// `automata_context.resolution_owner_id`.
    pub resolution_owner: Option<&'a str>,
    /// `automata_context.acting_piece_id`.
    pub acting_piece: Option<&'a str>,
}

/// What the decision encoder looks for in the graph: cards, units and tokens by id.
#[derive(Default)]
pub struct Lookup<'a> {
    pub cards: FxMap<&'a str, (u8, u32)>,
    pub units: FxMap<&'a str, (u8, u32)>,
    pub entities: FxMap<&'a str, (u8, u32)>,
    pub heroes: FxMap<&'a str, u32>,
    /// The first card of the decider's hand, in the pieces' order (the `hidden_hand_ref`).
    pub owner_hand: Option<u32>,
    pub hero_kind: u8,
    pub card_kind: u8,
    pub tile_kind: u8,
}

fn get<'v>(v: &'v Value, key: &str) -> &'v Value {
    v.get(key).unwrap_or(&NULL)
}

/// Python's `features.get(name)`: the value as the schema reads it.
pub(crate) fn as_v(x: &Value) -> V<'_> {
    match x {
        Value::Null => V::Missing,
        Value::Bool(b) => V::Bool(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => V::Int(i),
            None => n.as_f64().map_or(V::Missing, V::Float),
        },
        Value::String(s) => V::Str(s),
        Value::Array(a) => V::Count(a.len()),
        Value::Object(o) => V::Count(o.len()),
    }
}

pub(crate) fn hex_of(x: &Value) -> Option<Hex> {
    let q = i8::try_from(x.get("q")?.as_i64()?).ok()?;
    let r = i8::try_from(x.get("r")?.as_i64()?).ok()?;
    Some(Hex::new(q, r))
}

fn side(team: &str, perspective: &str) -> &'static str {
    if team == perspective { "OWN" } else { "ENEMY" }
}

fn relation(team: Option<&str>, perspective: &str, private_hero: &str, id: &str) -> &'static str {
    match team {
        Some(t) if t == perspective && id == private_hero => "SELF",
        Some(t) if t == perspective => "ALLY",
        _ => "ENEMY",
    }
}

fn rune_text(x: &Value) -> V<'static> {
    match x.as_str() {
        None | Some("") => V::Missing,
        Some("axe") => V::Str("AXE"),
        Some("bird") => V::Str("BIRD"),
        Some("anvil") => V::Str("ANVIL"),
        Some("horn") => V::Str("HORN"),
        Some(_) => V::Str("?"),
    }
}

pub(super) fn push_token(
    plans: &mut GraphPlans,
    out: &mut Translated,
    kind: TokenKind,
    values: &[V<'_>; MAX_SLOTS],
    scratch: &mut Scratch,
    tmp: &mut Vec<f32>,
) -> Result<(), TranslateError> {
    let k = plans.token_index[kind as usize] as usize;
    let table = &mut out.position.tokens[k];
    let refs = &mut out.token_refs[k];
    let mut sink = Sink {
        numeric: &mut table.numeric,
        valid: &mut table.valid,
        categorical: &mut table.categorical,
        ref_index: &mut refs.index,
        ref_kind: &mut refs.kind,
    };
    plans.tokens.push(k, values, scratch, tmp, &mut sink)?;
    table.rows += 1;
    Ok(())
}

/// An edge between two pieces: (type, row) of the origin and the destination.
pub(super) type Link = (TokenKind, u32, TokenKind, u32);

pub(super) fn sort_links(links: &mut [Link]) {
    links.sort_unstable_by_key(|&(sk, sr, tk, tr)| (sk.text_rank(), sr, tk.text_rank(), tr));
}

pub(super) fn push_links(plans: &GraphPlans, out: &mut Translated, kind: EdgeKind, links: &[Link]) {
    let k = plans.edge_index[kind as usize] as usize;
    let edges = &mut out.position.edges[k];
    edges.table.rows += links.len();
    for &(sk, sr, tk, tr) in links {
        edges.source.push(sr);
        edges.target.push(tr);
        edges.source_kind.push(plans.token_index[sk as usize]);
        edges.target_kind.push(plans.token_index[tk as usize]);
    }
}

struct HeroRec<'a> {
    id: &'a str,
    team: usize,
    v: &'a Value,
}

struct UnitRec<'a> {
    id: &'a str,
    unit_type: &'static str,
    team: Option<&'a str>,
    /// The owner: the hero (row) or the team (row).
    owner: (TokenKind, u32),
    role_id: &'a str,
    hex: Option<Hex>,
    minion: Option<&'a Value>,
}

/// A graph card before becoming a row.
pub struct CardRec<'a> {
    pub owner: &'a str,
    pub area: &'static str,
    pub visibility: &'static str,
    /// The card's canonical JSON, in the working text (empty in the identified ones: the numbering only reads it
    /// in the faceless cards).
    canonical: Range<u32>,
    pub count: i64,
    pub card: Option<&'a Value>,
    pub owner_row: u32,
    /// Python's `local_ref`, in the working text.
    reference: Range<u32>,
}

impl CardRec<'_> {
    /// The card's `local_ref`, read from the working text that `card_refs` filled in.
    pub fn reference<'t>(&self, text: &'t str) -> &'t str {
        &text[self.reference.start as usize..self.reference.end as usize]
    }
}

fn slice<'t>(text: &'t str, r: &Range<u32>) -> &'t str {
    &text[r.start as usize..r.end as usize]
}

const CARD_AREAS: [&str; 9] = [
    "hand",
    "deck",
    "spellbook",
    "cast_spells",
    "played_cards",
    "current_turn_card",
    "extra_turn_card",
    "discard_pile",
    "ultimate_card",
];

/// A hero's cards as Python's `_cards` sees them, in the order in which Python adds them
/// (`owner`, `area`, `visibility`, canonical JSON, count) and already with each one's reference
/// (`card:owner:area:id`, or `card:anonymous_back:owner:area:N` and `card:count_only:...`).
/// `text` is the working text, emptied here and reused at each call: it keeps the canonical JSON
/// of the faceless cards and the references.
pub fn card_refs<'a>(
    heroes: &[(&'a str, u32, &'a Value)],
    text: &mut String,
) -> Result<Vec<CardRec<'a>>, TranslateError> {
    text.clear();
    let mut records: Vec<CardRec<'a>> = Vec::with_capacity(heroes.len() * 12);
    for &(owner, owner_row, hero) in heroes {
        for area in CARD_AREAS {
            let raw = hero.get(area).unwrap_or(&NULL);
            let mut add = |visibility: &'static str, card: Option<&'a Value>, count: i64| {
                let start = text.len() as u32;
                if visibility != "IDENTIFIED" {
                    canonical(card.unwrap_or(&NULL), text);
                }
                records.push(CardRec {
                    owner,
                    area,
                    visibility,
                    canonical: start..text.len() as u32,
                    count,
                    card,
                    owner_row,
                    reference: 0..0,
                });
            };
            match raw {
                Value::Object(map) if map.len() == 1 && map.contains_key("count") => {
                    let n = map["count"].as_i64().ok_or_else(|| {
                        TranslateError(format!("{owner}.{area}: count that is not an integer"))
                    })?;
                    add("COUNT_ONLY", None, n);
                }
                Value::Array(items) => {
                    for card in items.iter().filter(|c| c.is_object()) {
                        let vis = if card.get("id").is_some() {
                            "IDENTIFIED"
                        } else {
                            "ANONYMOUS_BACK"
                        };
                        add(vis, Some(card), 1);
                    }
                }
                Value::Object(_) => {
                    let vis = if raw.get("id").is_some() {
                        "IDENTIFIED"
                    } else {
                        "ANONYMOUS_BACK"
                    };
                    add(vis, Some(raw), 1);
                }
                _ => {}
            }
        }
    }
    records.sort_by(|a, b| {
        (a.owner, a.area, a.visibility)
            .cmp(&(b.owner, b.area, b.visibility))
            .then_with(|| slice(text, &a.canonical).cmp(slice(text, &b.canonical)))
            .then_with(|| a.count.cmp(&b.count))
    });
    // Sorted, the cards of one same (owner, area, visibility) stay together: the order number
    // of the faceless ones is the position within the group.
    let mut group: (&str, &str, &str) = ("", "", "");
    let mut ordinal = 0usize;
    for rec in &mut records {
        let key = (rec.owner, rec.area, rec.visibility);
        if key != group {
            group = key;
            ordinal = 0;
        }
        let start = text.len() as u32;
        if rec.visibility == "IDENTIFIED" {
            let id = rec.card.and_then(|c| c.get("id"));
            let _ = match id.and_then(Value::as_str) {
                Some(id) => write!(text, "card:{}:{}:{id}", rec.owner, rec.area),
                None => write!(
                    text,
                    "card:{}:{}:{}",
                    rec.owner,
                    rec.area,
                    id.map(Value::to_string).unwrap_or_default()
                ),
            };
        } else {
            let face = if rec.visibility == "COUNT_ONLY" {
                "count_only"
            } else {
                "anonymous_back"
            };
            let _ = write!(text, "card:{face}:{}:{}:{ordinal}", rec.owner, rec.area);
            ordinal += 1;
        }
        rec.reference = start..text.len() as u32;
    }
    records.sort_by(|a, b| slice(text, &a.reference).cmp(slice(text, &b.reference)));
    Ok(records)
}

fn int_of(x: &Value) -> i64 {
    x.as_i64().unwrap_or(0)
}

/// Builds the graph tables for view `cx` (the policy and the value use the same path).
pub fn build_graph<'a>(
    plans: &mut GraphPlans,
    map: &MapCache,
    scratch: &mut Scratch,
    tmp: &mut Vec<f32>,
    cx: &Ctx<'a>,
    out: &mut Translated,
) -> Result<Lookup<'a>, TranslateError> {
    let game = cx.game;
    let board: &Board = &game.board;
    let snap = cx.snap;
    let perspective = cx.perspective;
    let tix = plans.token_index;
    let current_actor = snap.head.get("current_actor_id").and_then(Value::as_str);
    let phase = snap.head.get("phase").and_then(Value::as_str);
    let battle_zones = snap.mid.get("battle_zones").and_then(Value::as_object);
    let waves = snap.mid.get("wave_counters").and_then(Value::as_object);
    let pieces: Vec<(&str, &Value)> = {
        let mut v: Vec<_> = snap
            .pieces
            .as_object()
            .map(|o| o.iter().map(|(k, v)| (k.as_str(), v)).collect())
            .unwrap_or_default();
        v.sort_unstable_by_key(|p| p.0);
        v
    };
    let located = |id: &str| snap.locations.get(id).filter(|v| !v.is_null());
    let mut lookup = Lookup {
        hero_kind: tix[TokenKind::Hero as usize],
        card_kind: tix[TokenKind::Card as usize],
        tile_kind: tix[TokenKind::Tile as usize],
        ..Lookup::default()
    };
    let mut v;

    // ---- GLOBAL
    let hero_total: usize = snap.teams.iter().map(|t| t.heroes.len()).sum();
    v = blank();
    v[GlobalSlot::Round as usize] = as_v(snap.head.get("round").unwrap_or(&NULL));
    v[GlobalSlot::Turn as usize] = as_v(snap.head.get("turn").unwrap_or(&NULL));
    v[GlobalSlot::TeamCount as usize] = V::Int(snap.teams.len() as i64);
    v[GlobalSlot::HeroCount as usize] = V::Int(hero_total as i64);
    v[GlobalSlot::LaneCount as usize] = V::Int(board.lanes.len() as i64);
    v[GlobalSlot::PlayableTileCount as usize] = V::Int(map.playable as i64);
    v[GlobalSlot::MapId as usize] = V::Str(&board.map_id);
    v[GlobalSlot::GameType as usize] = V::Str(match game.game_type {
        GameType::Quick => "QUICK",
        GameType::Long => "LONG",
    });
    v[GlobalSlot::Phase as usize] = phase.map_or(V::Missing, V::Str);
    let tie = snap.mid.get("tie_breaker_team").and_then(Value::as_str);
    v[GlobalSlot::TieBreakerTeam as usize] = tie.map_or(V::Missing, V::Str);
    v[GlobalSlot::TieBreakerRelation as usize] =
        tie.map_or(V::Missing, |t| V::Str(side(t, perspective)));
    push_token(plans, out, TokenKind::Global, &v, scratch, tmp)?;

    // ---- TEAM (BLUE, RED)
    let team_idx = tix[TokenKind::Team as usize];
    for team in &snap.teams {
        let levels: Vec<i64> = team
            .heroes
            .iter()
            .map(|h| int_of(get(h, "level")))
            .collect();
        let golds: Vec<i64> = team.heroes.iter().map(|h| int_of(get(h, "gold"))).collect();
        let hero_ids: Vec<&str> = team
            .heroes
            .iter()
            .filter_map(|h| h.get("id").and_then(Value::as_str))
            .collect();
        let owned = |id: &str| {
            pieces
                .iter()
                .filter(|(_, p)| get(p, "owner_hero_id").as_str() == Some(id))
                .count()
        };
        let positioned = |id: &str| {
            pieces.iter().any(|(_, p)| {
                get(p, "owner_hero_id").as_str() == Some(id) && !get(p, "position").is_null()
            })
        };
        let piece_count: usize = hero_ids.iter().map(|id| owned(id)).sum();
        let physical = piece_count + hero_ids.iter().filter(|id| owned(id) == 0).count();
        let alive = hero_ids
            .iter()
            .filter(|id| located(id).is_some() || positioned(id))
            .count();
        v = blank();
        v[TeamSlot::LifeCounters as usize] = as_v(team.head.get("life_counters").unwrap_or(&NULL));
        v[TeamSlot::HeroCount as usize] = V::Int(team.heroes.len() as i64);
        v[TeamSlot::AliveHeroCount as usize] = V::Int(alive as i64);
        v[TeamSlot::PhysicalPieceCount as usize] = V::Int(physical as i64);
        v[TeamSlot::MinionCount as usize] = V::Int(team.minions.len() as i64);
        v[TeamSlot::TotalLevel as usize] = V::Int(levels.iter().sum());
        v[TeamSlot::TotalGold as usize] = V::Int(golds.iter().sum());
        let mean = |xs: &[i64]| {
            if xs.is_empty() {
                0.0
            } else {
                xs.iter().sum::<i64>() as f64 / xs.len() as f64
            }
        };
        v[TeamSlot::MeanLevel as usize] = V::Float(mean(&levels));
        v[TeamSlot::MeanGold as usize] = V::Float(mean(&golds));
        v[TeamSlot::Relation as usize] = V::Str(side(team.name, perspective));
        push_token(plans, out, TokenKind::Team, &v, scratch, tmp)?;
    }

    // ---- HERO (por id)
    let mut hero_recs: Vec<HeroRec<'_>> = Vec::with_capacity(hero_total);
    for (ti, team) in snap.teams.iter().enumerate() {
        for h in &team.heroes {
            let Some(id) = h.get("id").and_then(Value::as_str) else {
                return fail("hero without an id in the view");
            };
            hero_recs.push(HeroRec { id, team: ti, v: h });
        }
    }
    hero_recs.sort_unstable_by_key(|h| h.id);
    for (row, h) in hero_recs.iter().enumerate() {
        lookup.heroes.insert(h.id, row as u32);
        let team = &snap.teams[h.team];
        let slots = get(h.v, "rune_slots");
        let rune = |n: u8| {
            // The keys `"1"`..`"9"` without allocating; a larger turn (there is none) falls into the text computation.
            const KEYS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
            let found = match KEYS.get(usize::from(n)) {
                Some(key) => slots.get(*key),
                None => slots.get(n.to_string()),
            };
            rune_text(found.unwrap_or(&NULL))
        };
        v = blank();
        v[HeroSlot::Level as usize] = as_v(get(h.v, "level"));
        v[HeroSlot::Gold as usize] = as_v(get(h.v, "gold"));
        v[HeroSlot::Items as usize] = as_v(get(h.v, "items"));
        v[HeroSlot::WishCastCount as usize] = as_v(get(h.v, "wish_cast_count"));
        v[HeroSlot::RuneSlots as usize] = as_v(slots);
        v[HeroSlot::IsCurrentActor as usize] = V::Bool(current_actor == Some(h.id));
        v[HeroSlot::IsDecisionOwner as usize] = V::Bool(cx.resolution_owner == Some(h.id));
        v[HeroSlot::IsActingPiece as usize] = V::Bool(cx.acting_piece == Some(h.id));
        v[HeroSlot::Name as usize] = as_v(get(h.v, "name"));
        v[HeroSlot::Relation as usize] = V::Str(relation(
            Some(team.name),
            perspective,
            cx.private_hero,
            h.id,
        ));
        v[HeroSlot::RuneTurn1 as usize] = rune(1);
        v[HeroSlot::RuneTurn2 as usize] = rune(2);
        v[HeroSlot::RuneTurn3 as usize] = rune(3);
        v[HeroSlot::RuneTurn4 as usize] = rune(4);
        v[HeroSlot::ActiveRune as usize] = snap
            .head
            .get("turn")
            .and_then(Value::as_i64)
            .map_or(V::Missing, |t| rune(t as u8));
        v[HeroSlot::TeamRef as usize] = V::Ref(team_idx, h.team as u32);
        push_token(plans, out, TokenKind::Hero, &v, scratch, tmp)?;
    }
    let hero_ref = |id: &str| {
        lookup
            .heroes
            .get(id)
            .map(|&r| V::Ref(tix[TokenKind::Hero as usize], r))
    };

    // ---- TILE (ready rows; only the occupancy changes)
    {
        let k = tix[TokenKind::Tile as usize] as usize;
        let rows = &map.tile_rows;
        let table = &mut out.position.tokens[k];
        table.numeric.extend_from_slice(&rows.numeric);
        table.valid.extend_from_slice(&rows.valid);
        table.categorical.extend_from_slice(&rows.categorical);
        table.rows = map.tile_order.len();
        if let Some(col) = rows.occupant_column {
            for (t, occupant) in cx.st.occupant.iter().enumerate() {
                if occupant.is_some() {
                    let row = map.tile_row[t] as usize;
                    table.numeric[row * rows.numeric_width + col] = 1.0;
                }
            }
        }
        // The tiles have no references; the reference columns, if the schema asked for them, would be missing.
        if plans.tokens.plans[k].reference_width() != 0 {
            return fail("TILE with reference columns: the translator does not assemble");
        }
    }

    // ---- ZONE
    for &z in &map.zone_order {
        let zone = &board.zones[z as usize];
        v = blank();
        v[ZoneSlot::NeighborCount as usize] = V::Int(zone.py_neighbors.len() as i64);
        v[ZoneSlot::SpawnPointCount as usize] = V::Int(zone.spawn_points.len() as i64);
        let battle =
            battle_zones.is_some_and(|m| m.values().any(|b| b.as_str() == Some(zone.id.as_str())));
        v[ZoneSlot::IsBattleZone as usize] = V::Bool(battle);
        push_token(plans, out, TokenKind::Zone, &v, scratch, tmp)?;
    }

    // ---- LANE
    for &l in &map.lane_order {
        let lane = &board.lanes[l];
        let battle = battle_zones
            .and_then(|m| m.get(&lane.id))
            .and_then(Value::as_str);
        let zone_ids: Vec<&str> = lane
            .zones
            .iter()
            .map(|&z| board.zones[z as usize].id.as_str())
            .collect();
        let index = battle.and_then(|b| zone_ids.iter().position(|z| *z == b));
        let mut advantage = index.map_or(0.0, |i| i as f64 - (zone_ids.len() as f64 - 1.0) / 2.0);
        if perspective == "BLUE" {
            advantage = -advantage;
        }
        v = blank();
        v[LaneSlot::ZoneCount as usize] = V::Int(zone_ids.len() as i64);
        v[LaneSlot::BattleZoneIndex as usize] = V::Int(index.map_or(-1, |i| i as i64));
        v[LaneSlot::SignedBattleZoneAdvantage as usize] = V::Float(advantage);
        v[LaneSlot::WaveCounter as usize] =
            waves.and_then(|m| m.get(&lane.id)).map_or(V::Missing, as_v);
        let battle_zone = battle
            .and_then(|b| board.zone_index(b))
            .map(|z| V::Ref(tix[TokenKind::Zone as usize], map.zone_row[z as usize]));
        v[LaneSlot::BattleZoneRef as usize] = battle_zone.unwrap_or(V::Missing);
        push_token(plans, out, TokenKind::Lane, &v, scratch, tmp)?;
    }

    // ---- UNIT (by id): heroes, minions and pieces
    let piece_owners: Vec<&str> = pieces
        .iter()
        .filter_map(|(_, p)| get(p, "owner_hero_id").as_str())
        .collect();
    let mut units: Vec<UnitRec<'_>> = Vec::new();
    for h in &hero_recs {
        if piece_owners.contains(&h.id) && located(h.id).is_none() {
            continue;
        }
        let row = lookup.heroes[h.id];
        units.push(UnitRec {
            id: h.id,
            unit_type: "HERO",
            team: Some(snap.teams[h.team].name),
            owner: (TokenKind::Hero, row),
            role_id: h.id,
            hex: located(h.id).and_then(hex_of),
            minion: None,
        });
    }
    for (ti, team) in snap.teams.iter().enumerate() {
        for m in &team.minions {
            let Some(id) = m.get("id").and_then(Value::as_str) else {
                return fail("minion without an id in the view");
            };
            units.push(UnitRec {
                id,
                unit_type: "MINION",
                team: Some(team.name),
                owner: (TokenKind::Team, ti as u32),
                role_id: id,
                hex: located(id).and_then(hex_of),
                minion: Some(m),
            });
        }
    }
    for &(id, p) in &pieces {
        let Some(owner) = get(p, "owner_hero_id").as_str() else {
            return fail("piece without an owner in the view");
        };
        let Some(&row) = lookup.heroes.get(owner) else {
            return fail("hero piece that the view does not bring");
        };
        units.push(UnitRec {
            id,
            unit_type: "HERO_PIECE",
            team: get(p, "team").as_str(),
            owner: (TokenKind::Hero, row),
            role_id: owner,
            hex: hex_of(get(p, "position")),
            minion: None,
        });
    }
    units.sort_by(|a, b| a.id.cmp(b.id));
    let mut unit_zone: Vec<Option<u32>> = Vec::with_capacity(units.len());
    let mut unit_lane: Vec<Option<u32>> = Vec::with_capacity(units.len());
    let mut unit_tile: Vec<Option<u32>> = Vec::with_capacity(units.len());
    let unit_idx = tix[TokenKind::Unit as usize];
    let mut unit_rows: FxMap<&str, u32> = FxMap::default();
    for (row, u) in units.iter().enumerate() {
        let tile = u.hex.and_then(|h| map.tile_at(board, h));
        let zone = tile.and_then(|(t, _)| board.tile(t).zone);
        let zone_row = zone.map(|z| map.zone_row[z as usize]);
        let lane_row = zone.and_then(|z| map.zone_lane[z as usize]);
        unit_tile.push(tile.map(|(_, r)| r));
        unit_zone.push(zone_row);
        unit_lane.push(lane_row);
        unit_rows.insert(u.id, row as u32);
        lookup.units.insert(u.id, (unit_idx, row as u32));
        v = blank();
        v[UnitSlot::IsCurrentActor as usize] = V::Bool(current_actor == Some(u.role_id));
        v[UnitSlot::IsDecisionOwner as usize] = V::Bool(cx.resolution_owner == Some(u.role_id));
        v[UnitSlot::IsActingPiece as usize] = V::Bool(cx.acting_piece == Some(u.id));
        v[UnitSlot::IsPositioned as usize] = V::Bool(u.hex.is_some());
        v[UnitSlot::Value as usize] = u.minion.map_or(V::Missing, |m| as_v(get(m, "value")));
        v[UnitSlot::IsHeavy as usize] = u.minion.map_or(V::Missing, |m| as_v(get(m, "is_heavy")));
        v[UnitSlot::UnitType as usize] = V::Str(u.unit_type);
        v[UnitSlot::Relation as usize] =
            V::Str(relation(u.team, perspective, cx.private_hero, u.role_id));
        v[UnitSlot::MinionType as usize] = u.minion.map_or(V::Missing, |m| as_v(get(m, "type")));
        v[UnitSlot::OwnerRef as usize] = V::Ref(tix[u.owner.0 as usize], u.owner.1);
        v[UnitSlot::TileRef as usize] = tile.map_or(V::Missing, |(_, r)| {
            V::Ref(tix[TokenKind::Tile as usize], r)
        });
        v[UnitSlot::ZoneRef as usize] =
            zone_row.map_or(V::Missing, |r| V::Ref(tix[TokenKind::Zone as usize], r));
        v[UnitSlot::LaneRef as usize] =
            lane_row.map_or(V::Missing, |r| V::Ref(tix[TokenKind::Lane as usize], r));
        push_token(plans, out, TokenKind::Unit, &v, scratch, tmp)?;
    }
    for h in &hero_recs {
        // A hero with no piece of their own in the units list answers for the HERO piece, if there is one.
        if !unit_rows.contains_key(h.id) {
            lookup
                .units
                .entry(h.id)
                .or_insert((tix[TokenKind::Hero as usize], lookup.heroes[h.id]));
        }
    }

    // ---- CARD
    let card_idx = tix[TokenKind::Card as usize];
    let hero_cards: Vec<(&str, u32, &Value)> = hero_recs
        .iter()
        .enumerate()
        .map(|(row, h)| (h.id, row as u32, h.v))
        .collect();
    let cards = card_refs(&hero_cards, &mut scratch.text)?;
    for (row, rec) in cards.iter().enumerate() {
        let card = rec.card.unwrap_or(&NULL);
        let secondary = get(card, "secondary_actions");
        let id = card.get("id").and_then(Value::as_str);
        if let Some(id) = id {
            // The last one wins, in the pieces' order.
            lookup.cards.insert(id, (card_idx, row as u32));
        }
        if lookup.owner_hand.is_none() && rec.owner == cx.private_hero && rec.area == "hand" {
            lookup.owner_hand = Some(row as u32);
        }
        v = blank();
        v[CardSlot::Count as usize] = V::Int(rec.count);
        v[CardSlot::PrimaryActionValue as usize] = as_v(get(card, "primary_action_value"));
        v[CardSlot::SecondaryAttack as usize] = as_v(get(secondary, "ATTACK"));
        v[CardSlot::SecondaryDefense as usize] = as_v(get(secondary, "DEFENSE"));
        v[CardSlot::SecondaryMovement as usize] = as_v(get(secondary, "MOVEMENT"));
        v[CardSlot::Initiative as usize] = as_v(get(card, "initiative"));
        v[CardSlot::IsFacedown as usize] = as_v(get(card, "is_facedown"));
        v[CardSlot::IsRanged as usize] = as_v(get(card, "is_ranged"));
        v[CardSlot::RangeValue as usize] = as_v(get(card, "range_value"));
        v[CardSlot::RadiusValue as usize] = as_v(get(card, "radius_value"));
        v[CardSlot::IsActive as usize] = as_v(get(card, "is_active"));
        v[CardSlot::SpellRank as usize] = as_v(get(card, "spell_rank"));
        v[CardSlot::Area as usize] = V::Str(rec.area);
        v[CardSlot::Visibility as usize] = V::Str(rec.visibility);
        v[CardSlot::Tier as usize] = as_v(get(card, "tier"));
        v[CardSlot::Color as usize] = as_v(get(card, "color"));
        v[CardSlot::PrimaryAction as usize] = as_v(get(card, "primary_action"));
        v[CardSlot::EffectId as usize] = as_v(get(card, "effect_id"));
        v[CardSlot::State as usize] = as_v(get(card, "state"));
        v[CardSlot::Item as usize] = as_v(get(card, "item"));
        v[CardSlot::OwnerRef as usize] = V::Ref(tix[TokenKind::Hero as usize], rec.owner_row);
        push_token(plans, out, TokenKind::Card, &v, scratch, tmp)?;
    }

    // ---- EFFECT (por id)
    let mut effects: Vec<&Value> = snap
        .effects
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    effects.sort_by_key(|e| get(e, "id").as_str().unwrap_or(""));
    for e in effects {
        let scope = get(e, "scope");
        v = blank();
        v[EffectSlot::IsActive as usize] = as_v(get(e, "is_active"));
        v[EffectSlot::StatValue as usize] = as_v(get(e, "stat_value"));
        v[EffectSlot::SplitValue as usize] = as_v(get(e, "split_value"));
        v[EffectSlot::ScopeRange as usize] = as_v(get(scope, "range"));
        v[EffectSlot::EffectType as usize] = as_v(get(e, "type"));
        v[EffectSlot::Duration as usize] = as_v(get(e, "duration"));
        v[EffectSlot::StatType as usize] = as_v(get(e, "stat_type"));
        v[EffectSlot::SplitAxis as usize] = as_v(get(e, "split_axis"));
        v[EffectSlot::NamedColor as usize] = as_v(get(e, "named_color"));
        v[EffectSlot::ScopeShape as usize] = as_v(get(scope, "shape"));
        v[EffectSlot::ScopeAffects as usize] = as_v(get(scope, "affects"));
        push_token(plans, out, TokenKind::Effect, &v, scratch, tmp)?;
    }

    // ---- MARKER (per type)
    let mut markers: Vec<(&str, &Value)> = snap
        .markers
        .as_object()
        .map(|o| o.iter().map(|(k, v)| (k.as_str(), v)).collect())
        .unwrap_or_default();
    markers.sort_unstable_by_key(|m| m.0);
    for (kind, m) in markers {
        let target = get(m, "target_id").as_str();
        let target_ref = target.and_then(|t| {
            unit_rows
                .get(t)
                .map(|&r| V::Ref(unit_idx, r))
                .or_else(|| hero_ref(t))
        });
        v = blank();
        v[MarkerSlot::Value as usize] = as_v(get(m, "value"));
        v[MarkerSlot::MarkerType as usize] = V::Str(kind);
        v[MarkerSlot::TargetRef as usize] = target_ref.unwrap_or(V::Missing);
        v[MarkerSlot::SourceRef as usize] = get(m, "source_id")
            .as_str()
            .and_then(hero_ref)
            .unwrap_or(V::Missing);
        push_token(plans, out, TokenKind::Marker, &v, scratch, tmp)?;
    }

    // ---- TOKEN e ENTITY (por id)
    let token_idx = tix[TokenKind::Token as usize];
    let entity_idx = tix[TokenKind::Entity as usize];
    let mut tokens: Vec<&Value> = snap
        .tokens
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    tokens.sort_by_key(|t| get(t, "id").as_str().unwrap_or(""));
    for (row, t) in tokens.iter().enumerate() {
        let tile = hex_of(get(t, "hex")).and_then(|h| map.tile_at(board, h));
        let Some((_, tile_row)) = tile else {
            return fail("token without a tile on the board");
        };
        if let Some(id) = get(t, "id").as_str() {
            lookup.entities.insert(id, (token_idx, row as u32));
        }
        v = blank();
        v[TokenSlot::IsFacedown as usize] = as_v(get(t, "is_facedown"));
        v[TokenSlot::IsPassable as usize] = as_v(get(t, "is_passable"));
        v[TokenSlot::TokenType as usize] = as_v(get(t, "token_type"));
        v[TokenSlot::OwnerRef as usize] = get(t, "owner_id")
            .as_str()
            .and_then(hero_ref)
            .unwrap_or(V::Missing);
        v[TokenSlot::TileRef as usize] = V::Ref(tix[TokenKind::Tile as usize], tile_row);
        push_token(plans, out, TokenKind::Token, &v, scratch, tmp)?;
    }
    let mut entities: Vec<&Value> = snap
        .entities
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    entities.sort_by_key(|e| get(e, "id").as_str().unwrap_or(""));
    for (row, e) in entities.iter().enumerate() {
        let tile = hex_of(get(e, "hex")).and_then(|h| map.tile_at(board, h));
        if let Some(id) = get(e, "id").as_str() {
            lookup.entities.insert(id, (entity_idx, row as u32));
        }
        v = blank();
        v[EntitySlot::IsObstacle as usize] = as_v(get(e, "is_obstacle"));
        v[EntitySlot::EntityKind as usize] = as_v(get(e, "entity_kind"));
        v[EntitySlot::OwnerRef as usize] = get(e, "owner_id")
            .as_str()
            .and_then(hero_ref)
            .unwrap_or(V::Missing);
        v[EntitySlot::TileRef as usize] = tile.map_or(V::Missing, |(_, r)| {
            V::Ref(tix[TokenKind::Tile as usize], r)
        });
        push_token(plans, out, TokenKind::Entity, &v, scratch, tmp)?;
    }

    // ---- edges
    let mut owns: Vec<Link> = Vec::new();
    for h in &hero_recs {
        owns.push((
            TokenKind::Team,
            h.team as u32,
            TokenKind::Hero,
            lookup.heroes[h.id],
        ));
    }
    for (row, u) in units.iter().enumerate() {
        owns.push((u.owner.0, u.owner.1, TokenKind::Unit, row as u32));
    }
    for (row, c) in cards.iter().enumerate() {
        owns.push((TokenKind::Hero, c.owner_row, TokenKind::Card, row as u32));
    }
    sort_links(&mut owns);
    push_links(plans, out, EdgeKind::Owns, &owns);
    let (mut at, mut in_zone, mut in_lane): (Vec<Link>, Vec<Link>, Vec<Link>) =
        (Vec::new(), Vec::new(), Vec::new());
    for row in 0..units.len() {
        let r = row as u32;
        if let Some(t) = unit_tile[row] {
            at.push((TokenKind::Unit, r, TokenKind::Tile, t));
        }
        if let Some(z) = unit_zone[row] {
            in_zone.push((TokenKind::Unit, r, TokenKind::Zone, z));
        }
        if let Some(l) = unit_lane[row] {
            in_lane.push((TokenKind::Unit, r, TokenKind::Lane, l));
        }
    }
    // They already come out in unit order (the rows grow), with a single destination per unit.
    push_links(plans, out, EdgeKind::PositionedAt, &at);
    push_links(plans, out, EdgeKind::InZone, &in_zone);
    push_links(plans, out, EdgeKind::InLane, &in_lane);
    // The board's, ready per map.
    for kind in EdgeKind::ALL {
        if let Some((list, from, to)) = kind.board_list(map) {
            let k = plans.edge_index[kind as usize] as usize;
            let edges = &mut out.position.edges[k];
            edges.table.rows += list.source.len();
            edges.source.extend_from_slice(&list.source);
            edges.target.extend_from_slice(&list.target);
            let (fk, tk) = (tix[from as usize], tix[to as usize]);
            edges
                .source_kind
                .extend(std::iter::repeat_n(fk, list.source.len()));
            edges
                .target_kind
                .extend(std::iter::repeat_n(tk, list.source.len()));
        }
    }
    let pairs: Vec<PairUnit> = units
        .iter()
        .enumerate()
        .map(|(row, u)| PairUnit {
            hex: u.hex,
            zone: unit_zone[row],
            lane: unit_lane[row],
            relation: relation(u.team, cx.perspective, cx.private_hero, u.role_id),
        })
        .collect();
    unit_to_unit(plans, map, scratch, tmp, cx.game, cx.st, &pairs, out)?;
    Ok(lookup)
}

/// What the unit-unit edge reads of a unit: where it is, the zone and the lane (rows) and its
/// relation to whoever sees.
#[derive(Copy, Clone)]
pub(super) struct PairUnit {
    pub hex: Option<Hex>,
    pub zone: Option<u32>,
    pub lane: Option<u32>,
    pub relation: &'static str,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn unit_to_unit(
    plans: &mut GraphPlans,
    map: &MapCache,
    scratch: &mut Scratch,
    tmp: &mut Vec<f32>,
    game: &Game,
    st: &State,
    units: &[PairUnit],
    out: &mut Translated,
) -> Result<(), TranslateError> {
    let board = &game.board;
    let k = plans.edge_index[EdgeKind::UnitToUnit as usize] as usize;
    let unit_idx = plans.token_index[TokenKind::Unit as usize];
    for (si, a) in units.iter().enumerate() {
        let Some(ah) = a.hex else { continue };
        for (ti, b) in units.iter().enumerate() {
            let Some(bh) = b.hex else { continue };
            let delta = (
                i64::from(bh.q) - i64::from(ah.q),
                i64::from(bh.r) - i64::from(ah.r),
                i64::from(bh.s()) - i64::from(ah.s()),
            );
            let distance = delta.0.abs().max(delta.1.abs()).max(delta.2.abs());
            let straight = ah.is_straight_line(bh);
            // The connection (the topology) only enters in the neighborhood and in the straight line: the computation costs, so it is only
            // done where someone reads it.
            let connected = (distance == 1 || straight) && are_connected_neutral(game, st, ah, bh);
            let same_zone = a.zone.is_some() && a.zone == b.zone;
            let same_lane = a.lane.is_some() && a.lane == b.lane;
            let mut progress = 0.0f64;
            if same_lane && let (Some(sz), Some(tz), Some(lane)) = (a.zone, b.zone, a.lane) {
                let zones = &board.lanes[map.lane_order[lane as usize]].zones;
                let at = |row: u32| zones.iter().position(|&z| map.zone_row[z as usize] == row);
                if let (Some(s), Some(t)) = (at(sz), at(tz)) {
                    progress =
                        (t as f64 - s as f64) / (zones.len().saturating_sub(1).max(1)) as f64;
                }
            }
            let mut v = blank();
            v[UnitToUnitSlot::DeltaQ as usize] = V::Int(delta.0);
            v[UnitToUnitSlot::DeltaR as usize] = V::Int(delta.1);
            v[UnitToUnitSlot::DeltaS as usize] = V::Int(delta.2);
            v[UnitToUnitSlot::HexDistance as usize] = V::Int(distance);
            v[UnitToUnitSlot::PathDistance as usize] = V::Float(-1.0);
            v[UnitToUnitSlot::PathExists as usize] = V::Bool(false);
            v[UnitToUnitSlot::IsAdjacent as usize] = V::Bool(distance == 1);
            v[UnitToUnitSlot::TopologyIsAdjacent as usize] = V::Bool(distance == 1 && connected);
            v[UnitToUnitSlot::IsStraightLine as usize] = V::Bool(straight && connected);
            v[UnitToUnitSlot::HasLineOfSight as usize] = V::Bool(false);
            v[UnitToUnitSlot::SameZone as usize] = V::Bool(same_zone);
            v[UnitToUnitSlot::SameLane as usize] = V::Bool(same_lane);
            v[UnitToUnitSlot::LaneProgressDelta as usize] = V::Float(progress);
            for slot in [
                UnitToUnitSlot::Reachable,
                UnitToUnitSlot::Threatens,
                UnitToUnitSlot::Supports,
                UnitToUnitSlot::PathDistanceValid,
                UnitToUnitSlot::HasLineOfSightValid,
                UnitToUnitSlot::ReachableValid,
                UnitToUnitSlot::ThreatensValid,
                UnitToUnitSlot::SupportsValid,
            ] {
                v[slot as usize] = V::Bool(false);
            }
            v[UnitToUnitSlot::Relation as usize] = V::Str(b.relation);
            let edges = &mut out.position.edges[k];
            let refs = &mut out.edge_refs[k];
            let mut sink = Sink {
                numeric: &mut edges.table.numeric,
                valid: &mut edges.table.valid,
                categorical: &mut edges.table.categorical,
                ref_index: &mut refs.index,
                ref_kind: &mut refs.kind,
            };
            plans.edges.push(k, &v, scratch, tmp, &mut sink)?;
            edges.table.rows += 1;
            edges.source.push(si as u32);
            edges.target.push(ti as u32);
            edges.source_kind.push(unit_idx);
            edges.target_kind.push(unit_idx);
        }
    }
    Ok(())
}
