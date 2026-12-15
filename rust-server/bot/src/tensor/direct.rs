//! The value head's graph read directly from the `State`, without building the JSON view.
//!
//! `translate::build_graph` reads the player's view (`goa2::domain::view`, the same one the server sends
//! to the frontend) as a `serde_json::Value`: each position cost about 2,000 allocations and more than half
//! the time was building and walking the JSON. The hybrid leaf translates one position per leaf, so
//! here each field comes straight from the `State`, with the same numbers, the same row order and the
//! same visibility rules as the view (another hero's turned card without a face, deck and hand of the
//! others only as a count, hidden mine token...). The scratches (`Direct`) stay between
//! calls: after the first, a translation does not allocate.
//!
//! `build_graph` remains the **reference** (the policy uses it, and the check compares what
//! comes out of here with what comes out of there at every boundary of every recorded game, besides the
//! Python tensors). Any change in the view or in the graph holds in both.

use super::hash::Scratch;
use super::kinds::{
    Card as CardSlot, EdgeKind, Effect as EffectSlot, Entity as EntitySlot, Global as GlobalSlot,
    Hero as HeroSlot, Lane as LaneSlot, Marker as MarkerSlot, Team as TeamSlot, Token as TokenSlot,
    TokenKind, Unit as UnitSlot, Zone as ZoneSlot,
};
use super::map::MapCache;
use super::plan::{TranslateError, V, blank, fail};
use super::translate::{
    GraphPlans, Link, PairUnit, Translated, push_links, push_token, sort_links, unit_to_unit,
};
use goa2::data::{Action, Color, Rune, Tier, card_print};
use goa2::domain::board::{MinionType, Team, TileId};
use goa2::domain::state::{
    CardId, EntityId, EntityKind, Game, GameType, MarkerType, Phase, State, TOKEN_SUPPLY,
};
use std::fmt::Write;
use std::ops::Range;

/// The translation's scratches, reused between calls.
#[derive(Default)]
pub struct Direct {
    /// The text ids (the row order is the text's) and the cards' references.
    text: String,
    /// The heroes in id order, and each hero's row (by index in `Game::heroes`).
    heroes: Vec<u8>,
    hero_row: Vec<u32>,
    units: Vec<UnitRow>,
    cards: Vec<CardRow>,
    effects: Vec<(Range<u32>, u32)>,
    tokens: Vec<(Range<u32>, EntityId)>,
    markers: Vec<MarkerType>,
    owns: Vec<Link>,
    at: Vec<Link>,
    in_zone: Vec<Link>,
    in_lane: Vec<Link>,
    pairs: Vec<PairUnit>,
}

impl Direct {
    /// The bytes the scratches hold (the reserved capacity).
    pub fn bytes(&self) -> usize {
        use std::mem::size_of;
        self.text.capacity()
            + self.heroes.capacity()
            + self.hero_row.capacity() * size_of::<u32>()
            + self.units.capacity() * size_of::<UnitRow>()
            + self.cards.capacity() * size_of::<CardRow>()
            + self.effects.capacity() * size_of::<(Range<u32>, u32)>()
            + self.tokens.capacity() * size_of::<(Range<u32>, EntityId)>()
            + self.markers.capacity() * size_of::<MarkerType>()
            + (self.owns.capacity()
                + self.at.capacity()
                + self.in_zone.capacity()
                + self.in_lane.capacity())
                * size_of::<Link>()
            + self.pairs.capacity() * size_of::<PairUnit>()
    }
}

/// A graph unit (hero, minion or hero piece), before becoming a row.
struct UnitRow {
    entity: EntityId,
    id: Range<u32>,
    unit_type: &'static str,
    team: Team,
    /// The hero that gives the unit's name for "who acts" and "SELF": the hero and their pieces; the
    /// minion has none.
    role: Option<u8>,
    /// The owner: the hero (row) or the team (row).
    owner: (TokenKind, u32),
    tile: Option<TileId>,
    minion: Option<MinionType>,
}

/// A graph card before becoming a row.
struct CardRow {
    owner: u8,
    owner_row: u32,
    area: &'static str,
    visibility: &'static str,
    /// The faceless card's canonical JSON, in the working text (empty in the identified ones).
    canonical: Range<u32>,
    count: i64,
    card: Option<CardFace>,
    reference: Range<u32>,
}

/// What is seen of a card: the whole of it or the face of another hero's turned card.
#[derive(Copy, Clone)]
struct CardFace {
    card: CardId,
    masked: bool,
}

fn slice<'t>(text: &'t str, r: &Range<u32>) -> &'t str {
    &text[r.start as usize..r.end as usize]
}

/// Writes `args` into the working text and returns where it ended up.
fn put(text: &mut String, args: std::fmt::Arguments<'_>) -> Range<u32> {
    let start = text.len() as u32;
    let _ = text.write_fmt(args);
    start..text.len() as u32
}

fn side(team: Team, perspective: Team) -> &'static str {
    if team == perspective { "OWN" } else { "ENEMY" }
}

fn relation(team: Team, perspective: Team, private: u8, role: Option<u8>) -> &'static str {
    if team != perspective {
        "ENEMY"
    } else if role == Some(private) {
        "SELF"
    } else {
        "ALLY"
    }
}

/// The team's row in the view's `teams` order (BLUE, RED).
fn team_row(team: Team) -> u32 {
    u32::from(team != Team::Blue)
}

fn tier_name(tier: Tier) -> &'static str {
    match tier {
        Tier::I => "I",
        Tier::Ii => "II",
        Tier::Iii => "III",
        Tier::Iv => "IV",
        Tier::Untiered => "UNTIERED",
    }
}

fn rune_text(rune: Option<&Rune>) -> V<'static> {
    match rune {
        None => V::Missing,
        Some(Rune::Axe) => V::Str("AXE"),
        Some(Rune::Bird) => V::Str("BIRD"),
        Some(Rune::Anvil) => V::Str("ANVIL"),
        Some(Rune::Horn) => V::Str("HORN"),
    }
}

fn opt_int(x: Option<i8>) -> V<'static> {
    x.map_or(V::Missing, |n| V::Int(i64::from(n)))
}

/// The canonical JSON of a turned card's face (`card_view` without a face), with the keys in order:
/// only the order matters (the numbering of the faceless cards follows the text).
fn masked_canonical(text: &mut String, active: bool, hold: bool, state: &str) -> Range<u32> {
    put(
        text,
        format_args!(
            "{{\"color\":null,\"effect_id\":null,\"effect_text\":\"\",\"initiative\":0,\"is_active\":{active},\"is_facedown\":true,\"item\":null,\"primary_action\":null,\"primary_action_value\":null,\"secondary_actions\":{},\"state\":\"{state}\",\"tier\":\"UNTIERED\"}}",
            if hold { "{\"HOLD\":0}" } else { "{}" }
        ),
    )
}

/// What the view puts in each card area of a hero, in the order of the areas (`CARD_AREAS`). Calls
/// `add(area, card, count)`: with the card, it (whole or faceless); without, only the count.
fn hero_areas(
    game: &Game,
    st: &State,
    h: u8,
    own: bool,
    mut add: impl FnMut(&'static str, Option<CardFace>, i64),
) {
    let hs = &st.heroes[h as usize];
    let g = &game.heroes[h as usize];
    let facedown = |c: CardId| st.cards[c as usize].facedown;
    // `card_view(c, own)`: whole for the owner or a face-up card.
    let seen = |c: CardId, own: bool| CardFace {
        card: c,
        masked: !(own || !facedown(c)),
    };
    // `card_outside_hand`: a face-down card is a secret to everyone, the owner too.
    let outside = |c: CardId| CardFace {
        card: c,
        masked: facedown(c),
    };
    let full = |c: CardId| CardFace {
        card: c,
        masked: false,
    };
    let in_state = |s: goa2::data::CardState| {
        g.spells.clone().filter(move |&c| {
            game.cards.get(c as usize).is_some() && st.cards[c as usize].state == s
        })
    };
    // hand
    if own {
        for &c in &hs.hand {
            add("hand", Some(full(c)), 1);
        }
    }
    // deck
    if own {
        for c in g.deck.clone() {
            add("deck", Some(full(c)), 1);
        }
    } else {
        add("deck", None, g.deck.len() as i64);
    }
    // spellbook
    if !g.spells.is_empty() {
        if own {
            for c in in_state(goa2::data::CardState::Spellbook) {
                add("spellbook", Some(full(c)), 1);
            }
        } else {
            let n = in_state(goa2::data::CardState::Spellbook).count();
            add("spellbook", None, n as i64);
        }
    }
    // cast_spells
    for c in in_state(goa2::data::CardState::OutsideSpellbook) {
        add("cast_spells", Some(full(c)), 1);
    }
    // played_cards
    for c in hs.played.iter().flatten() {
        add("played_cards", Some(outside(*c)), 1);
    }
    // current_turn_card
    if let Some(c) = hs.current {
        add("current_turn_card", Some(seen(c, own)), 1);
    }
    // extra_turn_card: during two-card planning, the first one confirmed takes the place.
    let extra = if st.phase == Phase::Planning && hs.pending_second.is_some() {
        st.pending_inputs
            .iter()
            .find(|(x, _)| *x == h)
            .and_then(|p| p.1)
    } else {
        hs.extra
    };
    if let Some(c) = extra {
        add("extra_turn_card", Some(seen(c, own)), 1);
    }
    // discard_pile
    for &c in &hs.discard {
        add("discard_pile", Some(outside(c)), 1);
    }
    // ultimate_card
    if let Some(c) = g.ultimate {
        add("ultimate_card", Some(seen(c, own)), 1);
    }
}

/// Builds the value head's graph tables for `viewer`, with `actor` in place of the engine's historical
/// actor (the boundary rules): what `Snap::new` + `build_graph` do through the view.
#[allow(clippy::too_many_arguments)]
pub fn build_value_graph(
    w: &mut Direct,
    plans: &mut GraphPlans,
    map: &MapCache,
    scratch: &mut Scratch,
    tmp: &mut Vec<f32>,
    game: &Game,
    st: &State,
    viewer: u8,
    actor: Option<u8>,
    out: &mut Translated,
) -> Result<(), TranslateError> {
    let board = &game.board;
    let tix = plans.token_index;
    let perspective = game.heroes[viewer as usize].team;
    // `acting_piece`: only counts with an actor (the value view puts `resolution_owner` along).
    let acting: Option<EntityId> = if actor.is_some() {
        st.acting_piece()
    } else {
        None
    };
    let mut v;
    w.text.clear();
    let hero_total = game.heroes.len();

    // ---- GLOBAL
    v = blank();
    v[GlobalSlot::Round as usize] = V::Int(i64::from(st.round));
    v[GlobalSlot::Turn as usize] = V::Int(i64::from(st.turn));
    v[GlobalSlot::TeamCount as usize] = V::Int(2);
    v[GlobalSlot::HeroCount as usize] = V::Int(hero_total as i64);
    v[GlobalSlot::LaneCount as usize] = V::Int(board.lanes.len() as i64);
    v[GlobalSlot::PlayableTileCount as usize] = V::Int(map.playable as i64);
    v[GlobalSlot::MapId as usize] = V::Str(&board.map_id);
    v[GlobalSlot::GameType as usize] = V::Str(match game.game_type {
        GameType::Quick => "QUICK",
        GameType::Long => "LONG",
    });
    v[GlobalSlot::Phase as usize] = V::Str(st.phase.name());
    v[GlobalSlot::TieBreakerTeam as usize] = V::Str(st.tie_breaker.name());
    v[GlobalSlot::TieBreakerRelation as usize] = V::Str(side(st.tie_breaker, perspective));
    push_token(plans, out, TokenKind::Global, &v, scratch, tmp)?;

    // ---- TEAM (BLUE, RED)
    let team_idx = tix[TokenKind::Team as usize];
    for team in [Team::Blue, Team::Red] {
        let (mut count, mut level_sum, mut gold_sum) = (0usize, 0i64, 0i64);
        let (mut pieces, mut piece_less, mut alive) = (0usize, 0usize, 0usize);
        for (h, g) in game.heroes.iter().enumerate() {
            if g.team != team {
                continue;
            }
            let hs = &st.heroes[h];
            count += 1;
            level_sum += i64::from(hs.level);
            gold_sum += i64::from(hs.gold);
            pieces += g.pieces.len();
            piece_less += usize::from(g.pieces.is_empty());
            let located = st.pos[hs.entity as usize].is_some();
            let positioned = g.pieces.iter().any(|&p| st.pos[p as usize].is_some());
            alive += usize::from(located || positioned);
        }
        let mean = |sum: i64| {
            if count == 0 {
                0.0
            } else {
                sum as f64 / count as f64
            }
        };
        v = blank();
        v[TeamSlot::LifeCounters as usize] = V::Int(i64::from(st.lives[team.index()]));
        v[TeamSlot::HeroCount as usize] = V::Int(count as i64);
        v[TeamSlot::AliveHeroCount as usize] = V::Int(alive as i64);
        v[TeamSlot::PhysicalPieceCount as usize] = V::Int((pieces + piece_less) as i64);
        v[TeamSlot::MinionCount as usize] = V::Int(st.minions[team.index()].len() as i64);
        v[TeamSlot::TotalLevel as usize] = V::Int(level_sum);
        v[TeamSlot::TotalGold as usize] = V::Int(gold_sum);
        v[TeamSlot::MeanLevel as usize] = V::Float(mean(level_sum));
        v[TeamSlot::MeanGold as usize] = V::Float(mean(gold_sum));
        v[TeamSlot::Relation as usize] = V::Str(side(team, perspective));
        push_token(plans, out, TokenKind::Team, &v, scratch, tmp)?;
    }

    // ---- HERO (por id)
    w.heroes.clear();
    w.heroes.extend(0..hero_total as u8);
    w.heroes
        .sort_unstable_by(|&a, &b| game.heroes[a as usize].id.cmp(&game.heroes[b as usize].id));
    w.hero_row.clear();
    w.hero_row.resize(hero_total, 0);
    for (row, &h) in w.heroes.iter().enumerate() {
        w.hero_row[h as usize] = row as u32;
    }
    for &h in &w.heroes {
        let hs = &st.heroes[h as usize];
        let g = &game.heroes[h as usize];
        let own = h == viewer;
        // Until the end of the upgrade phase, the others' items are those from before it.
        let reveal = if own {
            None
        } else {
            st.upgrade_reveal
                .as_ref()
                .and_then(|r| r.0.iter().find(|(x, _)| *x == h))
        };
        let items = reveal.map_or(hs.items.len(), |(_, items)| items.len());
        let rune = |n: u8| {
            if (1..=4).contains(&n) {
                rune_text(
                    hs.rune_slots
                        .as_ref()
                        .map(|slots| &slots[usize::from(n) - 1]),
                )
            } else {
                V::Missing
            }
        };
        v = blank();
        v[HeroSlot::Level as usize] = V::Int(i64::from(hs.level));
        v[HeroSlot::Gold as usize] = V::Int(i64::from(hs.gold));
        v[HeroSlot::Items as usize] = V::Count(items);
        v[HeroSlot::WishCastCount as usize] = V::Int(i64::from(hs.wish_cast_count));
        v[HeroSlot::RuneSlots as usize] = V::Count(if hs.rune_slots.is_some() { 4 } else { 0 });
        v[HeroSlot::IsCurrentActor as usize] = V::Bool(actor == Some(h));
        v[HeroSlot::IsDecisionOwner as usize] = V::Bool(actor == Some(h));
        v[HeroSlot::IsActingPiece as usize] = V::Bool(acting == Some(hs.entity));
        v[HeroSlot::Name as usize] = V::Str(&g.name);
        v[HeroSlot::Relation as usize] = V::Str(relation(g.team, perspective, viewer, Some(h)));
        v[HeroSlot::RuneTurn1 as usize] = rune(1);
        v[HeroSlot::RuneTurn2 as usize] = rune(2);
        v[HeroSlot::RuneTurn3 as usize] = rune(3);
        v[HeroSlot::RuneTurn4 as usize] = rune(4);
        v[HeroSlot::ActiveRune as usize] = rune(st.turn);
        v[HeroSlot::TeamRef as usize] = V::Ref(team_idx, team_row(g.team));
        push_token(plans, out, TokenKind::Hero, &v, scratch, tmp)?;
    }
    let hero_kind = tix[TokenKind::Hero as usize];
    let hero_ref = |h: u8| V::Ref(hero_kind, w.hero_row[h as usize]);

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
            for (t, occupant) in st.occupant.iter().enumerate() {
                if occupant.is_some() {
                    let row = map.tile_row[t] as usize;
                    table.numeric[row * rows.numeric_width + col] = 1.0;
                }
            }
        }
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
        v[ZoneSlot::IsBattleZone as usize] = V::Bool(st.battle_zones.contains(&z));
        push_token(plans, out, TokenKind::Zone, &v, scratch, tmp)?;
    }

    // ---- LANE
    for &l in &map.lane_order {
        let lane = &board.lanes[l];
        let battle = st.battle_zones.get(l).copied();
        let index = battle.and_then(|b| lane.zones.iter().position(|&z| z == b));
        let mut advantage = index.map_or(0.0, |i| i as f64 - (lane.zones.len() as f64 - 1.0) / 2.0);
        if perspective == Team::Blue {
            advantage = -advantage;
        }
        v = blank();
        v[LaneSlot::ZoneCount as usize] = V::Int(lane.zones.len() as i64);
        v[LaneSlot::BattleZoneIndex as usize] = V::Int(index.map_or(-1, |i| i as i64));
        v[LaneSlot::SignedBattleZoneAdvantage as usize] = V::Float(advantage);
        v[LaneSlot::WaveCounter as usize] = st
            .waves
            .get(l)
            .map_or(V::Missing, |&n| V::Int(i64::from(n)));
        v[LaneSlot::BattleZoneRef as usize] = battle.map_or(V::Missing, |z| {
            V::Ref(tix[TokenKind::Zone as usize], map.zone_row[z as usize])
        });
        push_token(plans, out, TokenKind::Lane, &v, scratch, tmp)?;
    }

    // ---- UNIT (by id): heroes, minions and pieces
    w.units.clear();
    for &h in &w.heroes {
        let g = &game.heroes[h as usize];
        let entity = st.heroes[h as usize].entity;
        let tile = st.pos[entity as usize];
        // A multi-piece hero off the board answers for the pieces.
        if !g.pieces.is_empty() && tile.is_none() {
            continue;
        }
        w.units.push(UnitRow {
            entity,
            id: put(&mut w.text, format_args!("{}", g.id)),
            unit_type: "HERO",
            team: g.team,
            role: Some(h),
            owner: (TokenKind::Hero, w.hero_row[h as usize]),
            tile,
            minion: None,
        });
    }
    for team in [Team::Blue, Team::Red] {
        for &m in &st.minions[team.index()] {
            let e = &st.entities[m as usize];
            let EntityKind::Minion { kind, .. } = e.kind else {
                return fail("minion without an id in the view");
            };
            w.units.push(UnitRow {
                entity: m,
                id: put(&mut w.text, format_args!("minion_{}", e.num)),
                unit_type: "MINION",
                team,
                role: None,
                owner: (TokenKind::Team, team_row(team)),
                tile: st.pos[m as usize],
                minion: Some(kind),
            });
        }
    }
    for (h, g) in game.heroes.iter().enumerate() {
        for &p in &g.pieces {
            let e = &st.entities[p as usize];
            w.units.push(UnitRow {
                entity: p,
                id: put(&mut w.text, format_args!("{}_piece_{}", g.id, e.num)),
                unit_type: "HERO_PIECE",
                team: g.team,
                role: Some(h as u8),
                owner: (TokenKind::Hero, w.hero_row[h]),
                tile: st.pos[p as usize],
                minion: None,
            });
        }
    }
    {
        let text = w.text.as_str();
        w.units
            .sort_by(|a, b| slice(text, &a.id).cmp(slice(text, &b.id)));
    }
    w.pairs.clear();
    w.at.clear();
    w.in_zone.clear();
    w.in_lane.clear();
    let unit_idx = tix[TokenKind::Unit as usize];
    for (row, u) in w.units.iter().enumerate() {
        let tile = u.tile.map(|t| (t, map.tile_row[t as usize]));
        let zone = tile.and_then(|(t, _)| board.tile(t).zone);
        let zone_row = zone.map(|z| map.zone_row[z as usize]);
        let lane_row = zone.and_then(|z| map.zone_lane[z as usize]);
        let r = row as u32;
        if let Some((_, tr)) = tile {
            w.at.push((TokenKind::Unit, r, TokenKind::Tile, tr));
        }
        if let Some(z) = zone_row {
            w.in_zone.push((TokenKind::Unit, r, TokenKind::Zone, z));
        }
        if let Some(l) = lane_row {
            w.in_lane.push((TokenKind::Unit, r, TokenKind::Lane, l));
        }
        let rel = relation(u.team, perspective, viewer, u.role);
        w.pairs.push(PairUnit {
            hex: u.tile.map(|t| board.tile(t).hex),
            zone: zone_row,
            lane: lane_row,
            relation: rel,
        });
        let heavy = u.minion == Some(MinionType::Heavy);
        v = blank();
        v[UnitSlot::IsCurrentActor as usize] = V::Bool(u.role.is_some() && actor == u.role);
        v[UnitSlot::IsDecisionOwner as usize] = V::Bool(u.role.is_some() && actor == u.role);
        v[UnitSlot::IsActingPiece as usize] = V::Bool(acting == Some(u.entity));
        v[UnitSlot::IsPositioned as usize] = V::Bool(u.tile.is_some());
        if let Some(kind) = u.minion {
            v[UnitSlot::Value as usize] = V::Int(if heavy { 4 } else { 2 });
            v[UnitSlot::IsHeavy as usize] = V::Bool(heavy);
            v[UnitSlot::MinionType as usize] = V::Str(kind.name());
        }
        v[UnitSlot::UnitType as usize] = V::Str(u.unit_type);
        v[UnitSlot::Relation as usize] = V::Str(rel);
        v[UnitSlot::OwnerRef as usize] = V::Ref(tix[u.owner.0 as usize], u.owner.1);
        v[UnitSlot::TileRef as usize] = tile.map_or(V::Missing, |(_, tr)| {
            V::Ref(tix[TokenKind::Tile as usize], tr)
        });
        v[UnitSlot::ZoneRef as usize] =
            zone_row.map_or(V::Missing, |zr| V::Ref(tix[TokenKind::Zone as usize], zr));
        v[UnitSlot::LaneRef as usize] =
            lane_row.map_or(V::Missing, |lr| V::Ref(tix[TokenKind::Lane as usize], lr));
        push_token(plans, out, TokenKind::Unit, &v, scratch, tmp)?;
    }

    // ---- CARD
    w.cards.clear();
    for &h in &w.heroes {
        let owner_row = w.hero_row[h as usize];
        let (cards, text) = (&mut w.cards, &mut w.text);
        hero_areas(game, st, h, h == viewer, |area, face, count| {
            let (visibility, canonical) = match face {
                Some(f) if !f.masked => ("IDENTIFIED", 0..0),
                Some(f) => {
                    let inst = &st.cards[f.card as usize];
                    let hold = game.cards[f.card as usize]
                        .secondary_actions
                        .iter()
                        .any(|(a, _)| *a == Action::Hold);
                    let active = goa2::engine::rules::card_is_active(game, st, f.card);
                    (
                        "ANONYMOUS_BACK",
                        masked_canonical(text, active, hold, inst.state.name()),
                    )
                }
                None => {
                    let start = text.len() as u32;
                    text.push_str("null");
                    ("COUNT_ONLY", start..text.len() as u32)
                }
            };
            cards.push(CardRow {
                owner: h,
                owner_row,
                area,
                visibility,
                canonical,
                count,
                card: face,
                reference: 0..0,
            });
        });
    }
    {
        let (cards, text) = (&mut w.cards, &mut w.text);
        let owner_id = |c: &CardRow| game.heroes[c.owner as usize].id.as_str();
        cards.sort_by(|a, b| {
            (owner_id(a), a.area, a.visibility)
                .cmp(&(owner_id(b), b.area, b.visibility))
                .then_with(|| slice(text, &a.canonical).cmp(slice(text, &b.canonical)))
                .then_with(|| a.count.cmp(&b.count))
        });
        // Sorted, the cards of one same (owner, area, visibility) stay together: the order
        // number of the faceless ones is the position within the group.
        let mut group: (u8, &str, &str) = (u8::MAX, "", "");
        let mut ordinal = 0usize;
        for rec in cards.iter_mut() {
            let key = (rec.owner, rec.area, rec.visibility);
            if key != group {
                group = key;
                ordinal = 0;
            }
            let owner = game.heroes[rec.owner as usize].id.as_str();
            rec.reference = match (rec.visibility, rec.card) {
                ("IDENTIFIED", Some(f)) => put(
                    text,
                    format_args!(
                        "card:{owner}:{}:{}",
                        rec.area, game.cards[f.card as usize].id
                    ),
                ),
                (vis, _) => {
                    let face = if vis == "COUNT_ONLY" {
                        "count_only"
                    } else {
                        "anonymous_back"
                    };
                    let r = put(
                        text,
                        format_args!("card:{face}:{owner}:{}:{ordinal}", rec.area),
                    );
                    ordinal += 1;
                    r
                }
            };
        }
        let text = text.as_str();
        cards.sort_by(|a, b| slice(text, &a.reference).cmp(slice(text, &b.reference)));
    }
    for rec in &w.cards {
        let (def, inst) = match rec.card {
            Some(f) => (
                Some(&game.cards[f.card as usize]),
                Some(&st.cards[f.card as usize]),
            ),
            None => (None, None),
        };
        v = blank();
        v[CardSlot::Count as usize] = V::Int(rec.count);
        v[CardSlot::Area as usize] = V::Str(rec.area);
        v[CardSlot::Visibility as usize] = V::Str(rec.visibility);
        v[CardSlot::OwnerRef as usize] = V::Ref(hero_kind, rec.owner_row);
        if let (Some(f), Some(def), Some(inst)) = (rec.card, def, inst) {
            v[CardSlot::IsFacedown as usize] = V::Bool(inst.facedown);
            v[CardSlot::IsActive as usize] =
                V::Bool(goa2::engine::rules::card_is_active(game, st, f.card));
            v[CardSlot::State as usize] = V::Str(inst.state.name());
            if f.masked {
                v[CardSlot::Initiative as usize] = V::Int(0);
                v[CardSlot::Tier as usize] = V::Str(tier_name(Tier::Untiered));
            } else {
                let secondary = |action: Action| {
                    def.secondary_actions
                        .iter()
                        .rev()
                        .find(|(a, _)| *a == action)
                        .map_or(V::Missing, |(_, n)| V::Int(i64::from(*n)))
                };
                v[CardSlot::PrimaryActionValue as usize] = opt_int(def.primary_action_value);
                v[CardSlot::SecondaryAttack as usize] = secondary(Action::Attack);
                v[CardSlot::SecondaryDefense as usize] = secondary(Action::Defense);
                v[CardSlot::SecondaryMovement as usize] = secondary(Action::Movement);
                v[CardSlot::Initiative as usize] = V::Int(i64::from(
                    goa2::engine::rules::effective_initiative(game, st, f.card),
                ));
                v[CardSlot::IsRanged as usize] = V::Bool(def.is_ranged);
                v[CardSlot::RangeValue as usize] = opt_int(def.range_value);
                v[CardSlot::RadiusValue as usize] = opt_int(def.radius_value);
                // Only spells have a rank (`SpellCard.spell_rank`).
                if game.heroes[rec.owner as usize].spells.contains(&f.card)
                    && let Some(rank) = card_print(&def.id).and_then(|p| p.spell_rank)
                {
                    v[CardSlot::SpellRank as usize] = V::Int(i64::from(rank));
                }
                v[CardSlot::Tier as usize] = V::Str(tier_name(def.tier));
                v[CardSlot::Color as usize] =
                    def.color.map_or(V::Missing, |c: Color| V::Str(c.name()));
                v[CardSlot::PrimaryAction as usize] =
                    def.primary_action.map_or(V::Missing, |a| V::Str(a.name()));
                v[CardSlot::EffectId as usize] = V::Str(&def.effect_id);
                v[CardSlot::Item as usize] = def.item.map_or(V::Missing, |s| V::Str(s.name()));
            }
        }
        push_token(plans, out, TokenKind::Card, &v, scratch, tmp)?;
    }

    // ---- EFFECT (por id)
    w.effects.clear();
    for (i, e) in st.active_effects.iter().enumerate() {
        w.effects
            .push((put(&mut w.text, format_args!("eff_e_{}", e.id)), i as u32));
    }
    {
        let text = w.text.as_str();
        w.effects
            .sort_by(|a, b| slice(text, &a.0).cmp(slice(text, &b.0)));
    }
    for &(_, i) in &w.effects {
        let e = &st.active_effects[i as usize];
        v = blank();
        v[EffectSlot::IsActive as usize] = V::Bool(e.is_active);
        v[EffectSlot::StatValue as usize] = V::Int(i64::from(e.stat_value));
        v[EffectSlot::SplitValue as usize] = V::Int(i64::from(e.split_value));
        v[EffectSlot::ScopeRange as usize] = V::Int(i64::from(e.scope.range));
        v[EffectSlot::EffectType as usize] = V::Str(e.effect_type.name());
        v[EffectSlot::Duration as usize] = V::Str(e.duration.name());
        v[EffectSlot::StatType as usize] = e.stat_type.map_or(V::Missing, |s| V::Str(s.name()));
        v[EffectSlot::SplitAxis as usize] = e.split_axis.map_or(V::Missing, |a| V::Str(a.name()));
        v[EffectSlot::NamedColor as usize] = e.named_color.map_or(V::Missing, |c| V::Str(c.name()));
        v[EffectSlot::ScopeShape as usize] = V::Str(e.scope.shape.name());
        v[EffectSlot::ScopeAffects as usize] = V::Str(e.scope.affects.name());
        push_token(plans, out, TokenKind::Effect, &v, scratch, tmp)?;
    }

    // ---- MARKER (per type)
    w.markers.clear();
    w.markers.extend(st.marker_order.iter());
    w.markers.sort_unstable_by_key(|t| t.name());
    let unit_row_of = |e: EntityId| w.units.iter().position(|u| u.entity == e);
    let hero_of_entity = |e: EntityId| match st.entities[e as usize].kind {
        EntityKind::Hero(h) => Some(h),
        _ => None,
    };
    for &kind in &w.markers {
        let (value, target, source) = match st.markers[kind as usize] {
            Some(m) => (i64::from(m.value), Some(m.target), m.source),
            None => (0, None, None),
        };
        let target_ref = target.and_then(|t| {
            unit_row_of(t)
                .map(|r| V::Ref(unit_idx, r as u32))
                .or_else(|| hero_of_entity(t).map(hero_ref))
        });
        v = blank();
        v[MarkerSlot::Value as usize] = V::Int(value);
        v[MarkerSlot::MarkerType as usize] = V::Str(kind.name());
        v[MarkerSlot::TargetRef as usize] = target_ref.unwrap_or(V::Missing);
        v[MarkerSlot::SourceRef as usize] =
            source.and_then(hero_of_entity).map_or(V::Missing, hero_ref);
        push_token(plans, out, TokenKind::Marker, &v, scratch, tmp)?;
    }

    // ---- TOKEN (por id) e ENTITY
    let tile_kind = tix[TokenKind::Tile as usize];
    w.tokens.clear();
    for &e in st.token_pool.iter().flatten() {
        if st.pos[e as usize].is_none() {
            continue;
        }
        let ent = &st.entities[e as usize];
        let EntityKind::Token(t) = ent.kind else {
            continue;
        };
        let range = match t {
            goa2::domain::state::TokenType::MineBlast | goa2::domain::state::TokenType::MineDud => {
                put(&mut w.text, format_args!("mine_{}", ent.num))
            }
            _ => put(
                &mut w.text,
                format_args!("{}_{}", TOKEN_SUPPLY[t as usize].2, ent.num),
            ),
        };
        w.tokens.push((range, e));
    }
    {
        let text = w.text.as_str();
        w.tokens
            .sort_by(|a, b| slice(text, &a.0).cmp(slice(text, &b.0)));
    }
    for &(_, e) in &w.tokens {
        let ent = &st.entities[e as usize];
        let EntityKind::Token(t) = ent.kind else {
            continue;
        };
        let Some(tile) = st.pos[e as usize] else {
            return fail("token without a tile on the board");
        };
        let hidden = t.is_mine() && ent.owner != Some(viewer);
        v = blank();
        v[TokenSlot::IsFacedown as usize] = V::Bool(t.is_mine());
        v[TokenSlot::IsPassable as usize] = V::Bool(t.is_mine());
        v[TokenSlot::TokenType as usize] = V::Str(if hidden { "mine" } else { t.name() });
        v[TokenSlot::OwnerRef as usize] = ent.owner.map_or(V::Missing, hero_ref);
        v[TokenSlot::TileRef as usize] = V::Ref(tile_kind, map.tile_row[tile as usize]);
        push_token(plans, out, TokenKind::Token, &v, scratch, tmp)?;
    }
    // Trinkets' Turret, after the first placement.
    if let Some(turret) = st.turret()
        && let Some(owner) = st.entities[turret as usize].owner
    {
        v = blank();
        v[EntitySlot::IsObstacle as usize] = V::Bool(true);
        v[EntitySlot::EntityKind as usize] = V::Str("turret");
        v[EntitySlot::OwnerRef as usize] = hero_ref(owner);
        v[EntitySlot::TileRef as usize] = st.pos[turret as usize]
            .map_or(V::Missing, |t| V::Ref(tile_kind, map.tile_row[t as usize]));
        push_token(plans, out, TokenKind::Entity, &v, scratch, tmp)?;
    }

    // ---- edges
    w.owns.clear();
    for &h in &w.heroes {
        w.owns.push((
            TokenKind::Team,
            team_row(game.heroes[h as usize].team),
            TokenKind::Hero,
            w.hero_row[h as usize],
        ));
    }
    for (row, u) in w.units.iter().enumerate() {
        w.owns
            .push((u.owner.0, u.owner.1, TokenKind::Unit, row as u32));
    }
    for (row, c) in w.cards.iter().enumerate() {
        w.owns
            .push((TokenKind::Hero, c.owner_row, TokenKind::Card, row as u32));
    }
    sort_links(&mut w.owns);
    push_links(plans, out, EdgeKind::Owns, &w.owns);
    // They already come out in unit order (the rows grow), with a single destination per unit.
    push_links(plans, out, EdgeKind::PositionedAt, &w.at);
    push_links(plans, out, EdgeKind::InZone, &w.in_zone);
    push_links(plans, out, EdgeKind::InLane, &w.in_lane);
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
    unit_to_unit(plans, map, scratch, tmp, game, st, &w.pairs, out)
}
