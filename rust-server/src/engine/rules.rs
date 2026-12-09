//! Regras soltas que passos e menus consultam.
//!
//! Referência: `goa2/engine/stats.py` (valores calculados), `goa2/engine/validation_actions.py`
//! (pode fazer a ação?), `goa2/engine/rules.py` (zonas seguras da viagem rápida),
//! `goa2/domain/models/card.py` (valores da carta).

use crate::data::{Action, CardState, Color, Stat, Tier};
use crate::domain::board::TileId;
use crate::domain::state::{CardId, EntityId, EntityKind, Game, MarkerType, State};
use crate::effects;
use crate::engine::active::{self, DisplacementType, EffectType};
use crate::engine::context::{Key, Val};

const MARKER_TYPES: [MarkerType; 3] = [MarkerType::Venom, MarkerType::Poison, MarkerType::Bounty];

/// `Card.current_*`: virada para baixo, a carta não mostra nada.
pub fn current_primary(game: &Game, st: &State, c: CardId) -> Option<Action> {
    if st.cards[c as usize].facedown {
        None
    } else {
        game.cards[c as usize].primary_action
    }
}

pub fn current_primary_value(game: &Game, st: &State, c: CardId) -> Option<i8> {
    if st.cards[c as usize].facedown {
        None
    } else {
        game.cards[c as usize].primary_action_value
    }
}

/// `Card.current_secondary_actions`: virada para baixo, a carta só segura (HOLD).
pub fn current_secondary<'a>(game: &'a Game, st: &State, c: CardId) -> &'a [(Action, i8)] {
    const HOLD: &[(Action, i8)] = &[(Action::Hold, 0)];
    let def = &game.cards[c as usize];
    if !st.cards[c as usize].facedown {
        return &def.secondary_actions;
    }
    if def
        .secondary_actions
        .iter()
        .any(|(a, _)| *a == Action::Hold)
    {
        HOLD
    } else {
        &[]
    }
}

/// `Card.effective_initiative`: o `initiative_override` de uma carta NÃO RESOLVIDA (Hurry Up!),
/// senão a impressa.
pub fn effective_initiative(game: &Game, st: &State, c: CardId) -> i32 {
    match st.cards[c as usize].initiative_override {
        0 => game.cards[c as usize].initiative as i32,
        o => o as i32,
    }
}

pub fn current_initiative(game: &Game, st: &State, c: CardId) -> i32 {
    if st.cards[c as usize].facedown {
        0
    } else {
        effective_initiative(game, st, c)
    }
}

pub fn is_basic(game: &Game, c: CardId) -> bool {
    game.cards[c as usize].tier == Tier::Untiered
}

/// `Card.get_base_stat_value`.
pub fn base_stat(game: &Game, st: &State, c: CardId, stat: Stat) -> i32 {
    let def = &game.cards[c as usize];
    let action = match stat {
        Stat::Initiative => return current_initiative(game, st, c),
        Stat::Range => return def.range_value.unwrap_or(0) as i32,
        Stat::Radius => return def.radius_value.unwrap_or(0) as i32,
        Stat::Movement => Action::Movement,
        Stat::Attack => Action::Attack,
        Stat::Defense => Action::Defense,
    };
    let primary = current_primary(game, st, c);
    if primary == Some(action) || (stat == Stat::Defense && primary == Some(Action::DefenseSkill)) {
        return current_primary_value(game, st, c).unwrap_or(0) as i32;
    }
    current_secondary(game, st, c)
        .iter()
        .find(|(a, _)| *a == action)
        .map_or(0, |(_, v)| *v as i32)
}

/// `get_active_aura_effects`: a ultimate (nível 8+) e as cartas resolvidas viradas para cima.
pub fn active_aura_cards<'a>(
    game: &'a Game,
    st: &'a State,
    h: u8,
) -> impl Iterator<Item = CardId> + 'a {
    let hero = &st.heroes[h as usize];
    let ultimate = game.heroes[h as usize]
        .ultimate
        .filter(|&u| hero.level >= 8 && !st.cards[u as usize].facedown);
    let resolved = hero.played.iter().flatten().copied().filter(|&c| {
        let ci = st.cards[c as usize];
        ci.state == CardState::Resolved && !ci.facedown
    });
    ultimate.into_iter().chain(resolved)
}

/// `_has_ultimate` (`ursafar_effects.py`): a Unbound Fury está em jogo? É a ultimate do herói
/// (a carta, não "qualquer ultimate": a Mind Grip da NebKher joga carta do Ursafar com ela de
/// `hero`) e ele chegou ao nível 8.
pub fn has_unbound_fury(game: &Game, st: &State, hero: u8) -> bool {
    st.heroes[hero as usize].level >= 8
        && game.heroes[hero as usize]
            .ultimate
            .is_some_and(|u| game.cards[u as usize].id == "unbound_fury")
}

/// `Card.is_active`: a carta tem efeito ativo (o `EffectManager` liga a marca ao criar e a
/// desliga quando o último efeito dela sai), ou `enraged_active_override` (a ultimate do Ursafar,
/// ligado em todas as cartas do herói ao abrir no nível 8, nunca desligado: por isso é a conta
/// de `has_unbound_fury` sobre o dono da carta) e a carta está resolvida.
pub fn card_is_active(game: &Game, st: &State, c: CardId) -> bool {
    st.active_effects.iter().any(|e| e.source_card == Some(c))
        || (st.cards[c as usize].state == CardState::Resolved
            && game
                .card_owner(c)
                .is_some_and(|h| has_unbound_fury(game, st, h)))
}

/// `get_computed_stat`: base + itens + efeitos ativos + auras + marcadores.
#[inline]
pub fn computed_stat(game: &Game, st: &State, unit: EntityId, stat: Stat, base: i32) -> i32 {
    computed_stat_card(game, st, unit, stat, base, None)
}

/// `get_computed_stat(..., performing_card=card)`: o valor de uma carta que o chamador já sabe
/// qual é (`compute_card_stats`, a defesa escolhida). Sem ela (`None`), a carta da ação é a de
/// `State::performing_card`. Só as auras e o BASIC_ACTION_STAT_BONUS leem a carta.
pub fn computed_stat_card(
    game: &Game,
    st: &State,
    unit: EntityId,
    stat: Stat,
    base: i32,
    card: Option<CardId>,
) -> i32 {
    match st.entities[unit as usize].kind {
        EntityKind::Hero(h) if !st.multi_piece || game.heroes[h as usize].pieces.is_empty() => {
            stat_total(game, st, unit, Some(h), &[unit], stat, base, card)
        }
        EntityKind::Minion { .. } => stat_total(game, st, unit, None, &[unit], stat, base, card),
        EntityKind::Token(_) | EntityKind::Turret => base,
        EntityKind::Hero(_) | EntityKind::HeroPiece { .. } => {
            computed_stat_multi(game, st, unit, stat, base, card)
        }
    }
}

/// `get_computed_stat` do herói de várias peças e das peças dele. A iniciativa vem da carta do
/// turno, então a de uma peça é a do dono; o resto é da peça que age, quando há uma ligada. Sem
/// peça ligada, os efeitos de área contam se alguma peça está no escopo (a iniciativa é uma
/// soma do dono: cada efeito entra uma vez).
#[cold]
#[inline(never)]
fn computed_stat_multi(
    game: &Game,
    st: &State,
    unit: EntityId,
    stat: Stat,
    base: i32,
    card: Option<CardId>,
) -> i32 {
    let (h, owner) = match st.entities[unit as usize].kind {
        EntityKind::HeroPiece { hero } => (hero, st.hero_entity(hero)),
        EntityKind::Hero(h) => (h, unit),
        _ => return base,
    };
    if unit != owner {
        if stat == Stat::Initiative {
            return computed_stat_card(game, st, owner, stat, base, card);
        }
        return stat_total(game, st, unit, Some(h), &[unit], stat, base, card);
    }
    if stat != Stat::Initiative {
        let board = st.board_actor(unit);
        if board != unit {
            return computed_stat_card(game, st, board, stat, base, card);
        }
    }
    let pieces = st.piece_ids(game, h);
    if pieces.is_empty() {
        stat_total(game, st, unit, Some(h), &[unit], stat, base, card)
    } else {
        stat_total(game, st, unit, Some(h), &pieces, stat, base, card)
    }
}

/// O corpo de `get_computed_stat`. `scope` são as unidades que o escopo dos efeitos de área
/// consulta (uma só, fora o herói de várias peças sem peça ligada); `card`, o `performing_card`.
#[inline]
#[allow(clippy::too_many_arguments)] // ponto único do caminho quente; um struct custaria a cópia
fn stat_total(
    game: &Game,
    st: &State,
    unit: EntityId,
    hero: Option<u8>,
    scope: &[EntityId],
    stat: Stat,
    base: i32,
    card: Option<CardId>,
) -> i32 {
    let mut total = base;
    // 1. Itens (DOUBLE_ITEMS dobra).
    if let Some(h) = hero {
        let mut item_bonus = st.heroes[h as usize]
            .items
            .iter()
            .filter(|(s, _)| *s == stat)
            .map(|(_, v)| *v as i32)
            .sum::<i32>();
        if item_bonus > 0
            && st.active_effects.iter().any(|e| {
                e.effect_type == EffectType::DoubleItems
                    && e.source == st.owner_entity(unit)
                    && active::is_effect_active(e, st)
            })
        {
            item_bonus *= 2;
        }
        total += item_bonus;
    }
    // 2. AREA_STAT_MODIFIER.
    let mut conditional: Vec<(i32, i32)> = Vec::new();
    for e in &st.active_effects {
        if e.effect_type != EffectType::AreaStatModifier
            || e.stat_type != Some(stat)
            || !active::is_effect_active(e, st)
        {
            continue;
        }
        if !scope.iter().any(|&u| {
            !active::unit_ignores_effect_due_to_immunity(game, st, e, u)
                && active::is_unit_in_effect_scope(game, st, e, u)
        }) {
            continue;
        }
        match e.apply_stat_value_only_if_result_at_least {
            None => total += e.stat_value,
            Some(min) => conditional.push((e.stat_value, i32::from(min))),
        }
    }
    if let Some(h) = hero {
        // 2b. Bônus uniforme nas ações básicas (a família Broom da Cordelia, ou um override).
        if active::has_type(st, EffectType::BasicActionStatBonus) {
            total += basic_action_bonus(game, st, h, scope, stat, card);
        }
        // 3. Auras de carta (só 3 cartas do jogo as têm: sem elas na mesa, nem percorre).
        if game.has_stat_auras {
            for c in active_aura_cards(game, st, h) {
                total += effects::stat_auras(game, st, unit, h, c, stat, card);
            }
        }
        // 4. Marcadores no herói (em qualquer peça dele).
        for (i, m) in st.markers.iter().enumerate() {
            if let Some(m) = m
                && MARKER_TYPES[i].affects(stat)
                && st.hero_of(m.target) == Some(h)
            {
                total += m.value as i32;
            }
        }
    }
    for (value, min) in conditional {
        if total + value >= min {
            total += value;
        }
    }
    total
}

/// `get_computed_stat`, item 2b: os efeitos BASIC_ACTION_STAT_BONUS somam o `stat_value` a uma
/// ação básica (carta sem nível) de movimento, iniciativa, ataque ou defesa, para quem está no
/// escopo (sem a conta de imunidade). `card` é o `performing_card` e, sem ele, a carta da ação.
#[cold]
#[inline(never)]
fn basic_action_bonus(
    game: &Game,
    st: &State,
    hero: u8,
    scope: &[EntityId],
    stat: Stat,
    card: Option<CardId>,
) -> i32 {
    let Some(card) = card.or_else(|| st.performing_card(hero)) else {
        return 0;
    };
    if !is_basic(game, card)
        || !matches!(
            stat,
            Stat::Movement | Stat::Initiative | Stat::Attack | Stat::Defense
        )
    {
        return 0;
    }
    st.active_effects
        .iter()
        .filter(|e| {
            e.effect_type == EffectType::BasicActionStatBonus && active::is_effect_active(e, st)
        })
        .filter(|e| {
            scope
                .iter()
                .any(|&u| active::is_unit_in_effect_scope(game, st, e, u))
        })
        .map(|e| e.stat_value)
        .sum()
}

/// `ValidationService.can_perform_action` (`validation_actions.py`). `card` é o
/// `context["card"]`, de onde sai a cor das exceções ("exceto em cartas de ouro").
pub fn can_perform_action(
    game: &Game,
    st: &State,
    actor: EntityId,
    action: Action,
    card: Option<CardId>,
) -> bool {
    // A ação que substitui outra também é proibida pelo que proíbe a outra.
    let required: &[Action] = match action {
        Action::FastTravel => &[Action::Movement, Action::FastTravel],
        Action::Clear => &[Action::Attack, Action::Clear],
        _ => std::slice::from_ref(&action),
    };
    let color = card.and_then(|c| {
        if st.cards[c as usize].facedown {
            None
        } else {
            game.cards[c as usize].color
        }
    });
    let matches_exception =
        |colors: &active::EnumSet<Color>| color.is_some_and(|c| colors.contains(&c));
    // Fora do tabuleiro (e sem peças), nada proíbe; o herói de várias peças sem peça ligada vale
    // por qualquer uma delas.
    let Some(loc) = st.position(actor) else {
        return unbound_pieces_can_perform(game, st, actor, required, &matches_exception, card);
    };
    !action_blocked_at(game, st, actor, loc, required, &matches_exception, card)
}

/// `blocking_result(check_id, check_hex)` de `can_perform_action`: algum efeito ativo, ou carta
/// ativa de algum herói, proíbe a ação a `check` parado em `loc`.
#[inline]
fn action_blocked_at<F: Fn(&active::EnumSet<Color>) -> bool + ?Sized>(
    game: &Game,
    st: &State,
    check: EntityId,
    loc: TileId,
    required: &[Action],
    matches_exception: &F,
    card: Option<CardId>,
) -> bool {
    for &req in required {
        for e in &st.active_effects {
            if !active::is_effect_active(e, st)
                || !e.restrictions.contains(&req)
                || matches_exception(&e.except_card_colors)
            {
                continue;
            }
            if !active::is_in_scope(game, st, e, check, loc)
                || active::unit_ignores_effect_due_to_immunity(game, st, e, check)
            {
                continue;
            }
            if active::actor_blocked_by_effect(game, st, e, Some(check)) {
                return true;
            }
        }
    }
    // `card_effect_blocker`: carta ativa de algum herói que proíbe a ação. Só a ultimate da
    // Cordelia o faz: sem ela na mesa, nem percorre as cartas.
    if game.has_action_preventer {
        for h in 0..st.heroes.len() as u8 {
            for c in active_aura_cards(game, st, h) {
                if required
                    .iter()
                    .any(|&req| effects::prevents_action(game, st, (h, c), check, req, card))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// O herói de várias peças sem peça ligada: cada peça é um ator independente. Pode fazer a
/// ação se alguma peça no tabuleiro pode; só não pode se todas estão barradas. Quem não é
/// esse herói, fora do tabuleiro, nunca é barrado.
#[cold]
#[inline(never)]
fn unbound_pieces_can_perform(
    game: &Game,
    st: &State,
    actor: EntityId,
    required: &[Action],
    matches_exception: &dyn Fn(&active::EnumSet<Color>) -> bool,
    card: Option<CardId>,
) -> bool {
    let EntityKind::Hero(h) = st.entities[actor as usize].kind else {
        return true;
    };
    if !st.multi_piece {
        return true;
    }
    let mut blocked_any = false;
    for p in st.piece_ids(game, h) {
        let Some(at) = st.pos[p as usize] else {
            continue;
        };
        if !action_blocked_at(game, st, p, at, required, matches_exception, card) {
            return true;
        }
        blocked_any = true;
    }
    !blocked_any
}

/// `get_safe_zones_for_fast_travel`: a zona de partida e as vizinhas sem inimigos (fichas não
/// são inimigas); nenhuma se a de partida tiver inimigo.
pub fn safe_zones_for_fast_travel(
    game: &Game,
    st: &State,
    team: crate::domain::board::Team,
    zone: u8,
) -> Vec<u8> {
    // Uma passada pelas unidades marca as zonas com inimigo (um conjunto de 256 bits, um por
    // `ZoneId`), em vez de uma passada por zona perguntada.
    let mut enemy_zones = [0u64; 4];
    for (p, e) in st.pos.iter().zip(st.entities.iter()) {
        let enemy = match e.kind {
            EntityKind::Hero(o) | EntityKind::HeroPiece { hero: o } => {
                game.heroes[o as usize].team != team
            }
            EntityKind::Minion { team: mt, .. } => mt != team,
            EntityKind::Token(_) | EntityKind::Turret => false,
        };
        if let Some(z) = p.filter(|_| enemy).and_then(|p| game.board.tile(p).zone) {
            enemy_zones[(z >> 6) as usize] |= 1 << (z & 63);
        }
    }
    let has_enemy = |z: u8| enemy_zones[(z >> 6) as usize] >> (z & 63) & 1 == 1;
    if has_enemy(zone) {
        return Vec::new();
    }
    std::iter::once(zone)
        .chain(game.board.zones[zone as usize].neighbors.iter().copied())
        .filter(|z| !has_enemy(*z))
        .collect()
}

/// `_fast_travel_has_safe_zone` (`steps/cards.py`).
pub fn fast_travel_has_safe_zone(game: &Game, st: &State, h: u8) -> bool {
    if st.multi_piece && !game.heroes[h as usize].pieces.is_empty() {
        return pieces_have_safe_zone(game, st, h);
    }
    let Some(t) = st.hero_pos(h) else {
        return false;
    };
    let Some(zone) = game.board.tile(t).zone else {
        return false;
    };
    // A zona de partida é sempre uma das seguras, quando não tem inimigo; sem ela, nenhuma é.
    let team = game.heroes[h as usize].team;
    !st.pos.iter().zip(st.entities.iter()).any(|(p, e)| {
        let enemy = match e.kind {
            EntityKind::Hero(o) | EntityKind::HeroPiece { hero: o } => {
                game.heroes[o as usize].team != team
            }
            EntityKind::Minion { team: mt, .. } => mt != team,
            EntityKind::Token(_) | EntityKind::Turret => false,
        };
        enemy && p.is_some_and(|p| game.board.tile(p).zone == Some(zone))
    })
}

/// `_fast_travel_has_safe_zone` do herói de várias peças: alguma peça no tabuleiro está numa zona
/// com alguma zona segura (`get_positions` junta as zonas de todas as peças).
#[cold]
#[inline(never)]
fn pieces_have_safe_zone(game: &Game, st: &State, h: u8) -> bool {
    let team = game.heroes[h as usize].team;
    st.piece_ids(game, h)
        .into_iter()
        .filter_map(|p| st.pos[p as usize])
        .filter_map(|t| game.board.tile(t).zone)
        .any(|zone| !safe_zones_for_fast_travel(game, st, team, zone).is_empty())
}

/// `ValidationService.can_fast_travel`. Os chamadores portados não carimbam `source_card_id`,
/// então a carta é a do contexto (`current_card_id`).
pub fn can_fast_travel(game: &Game, st: &State, unit: EntityId) -> bool {
    let card = match st.ctx.some(Key::CurrentCardId) {
        Some(Val::Card(c)) => Some(*c),
        _ => None,
    };
    can_perform_action(game, st, unit, Action::FastTravel, card)
}

/// `ValidationService.can_move` (`validation_movement.py`): proibição da ação de movimento e
/// teto de MOVEMENT_ZONE.
pub fn can_move(
    game: &Game,
    st: &State,
    unit: EntityId,
    distance: i32,
    is_movement_action: bool,
) -> bool {
    // O contexto de execução não tem "card".
    can_move_with_card(game, st, unit, distance, is_movement_action, None)
}

/// `can_move(..., context={"card": card})`: a mesma conta, com a carta que dá a cor das
/// exceções de "não pode fazer movimento".
pub fn can_move_with_card(
    game: &Game,
    st: &State,
    unit: EntityId,
    distance: i32,
    is_movement_action: bool,
    card: Option<CardId>,
) -> bool {
    if is_movement_action && !can_perform_action(game, st, unit, Action::Movement, card) {
        return false;
    }
    let Some(loc) = st.pos[unit as usize] else {
        return false;
    };
    let mut max_allowed = i32::MAX;
    for e in &st.active_effects {
        if e.effect_type != EffectType::MovementZone || !active::is_effect_active(e, st) {
            continue;
        }
        if !active::is_in_scope(game, st, e, unit, loc)
            || active::unit_ignores_effect_due_to_immunity(game, st, e, unit)
        {
            continue;
        }
        if e.limit_actions_only && !is_movement_action {
            continue;
        }
        if let Some(m) = e.max_value.map(i32::from).filter(|m| *m < max_allowed) {
            max_allowed = m;
        }
    }
    distance <= max_allowed
}

/// `can_be_moved`/`can_be_pushed`/`can_be_swapped` e o fim de `can_be_placed`
/// (`validation_displacement.py`, `_check_displacement_prevention`): PLACEMENT_PREVENTION
/// impede `actor` de deslocar `unit`. A casa de destino de `can_be_placed` (existe e está
/// vazia) fica com quem chama.
pub fn can_be_displaced(
    game: &Game,
    st: &State,
    unit: EntityId,
    actor: EntityId,
    kind: DisplacementType,
) -> bool {
    let Some(loc) = st.pos[unit as usize] else {
        return true;
    };
    !st.active_effects.iter().any(|e| {
        e.effect_type == EffectType::PlacementPrevention
            && active::is_effect_active(e, st)
            && active::is_in_scope(game, st, e, unit, loc)
            && !active::unit_ignores_effect_due_to_immunity(game, st, e, unit)
            && e.displacement_blocks.contains(&kind)
            && active::actor_blocked_by_effect(game, st, e, Some(actor))
    })
}

/// `is_terrain_hex`: terreno do tabuleiro, ou a casa de uma unidade petrificada (PETRIFY). No
/// Python só `TerrainFilter`, `AdjacentToTerrainFilter`, `ClearLineOfSightFilter` e a casa de
/// pouso do movimento em grupo leem assim; quem portar um deles lê o terreno por aqui.
pub fn is_terrain_hex(game: &Game, st: &State, t: crate::domain::board::TileId) -> bool {
    if game.board.tile(t).terrain {
        return true;
    }
    let Some(occupant) = st.occupant[t as usize] else {
        return false;
    };
    st.active_effects.iter().any(|e| {
        e.effect_type == EffectType::Petrify
            && active::is_effect_active(e, st)
            && !active::unit_ignores_effect_due_to_immunity(game, st, e, occupant)
            && active::is_in_scope(game, st, e, occupant, t)
    })
}

/// `is_obstacle_for_actor`: terreno ou casa ocupada; casa vazia só vira obstáculo por
/// STATIC_BARRIER (Wasp) ou EMPTY_HEX_OBSTACLE (Takahide). Sem `actor`, vale quem age.
pub fn is_obstacle_for_actor(
    game: &Game,
    st: &State,
    t: crate::domain::board::TileId,
    actor: Option<EntityId>,
) -> bool {
    if game.board.tile(t).terrain || st.occupant[t as usize].is_some() {
        return true;
    }
    // Só estes dois efeitos fazem uma casa vazia ser obstáculo; sem eles a resposta é não.
    if !st.active_effects.iter().any(|e| {
        matches!(
            e.effect_type,
            EffectType::StaticBarrier | EffectType::EmptyHexObstacle
        )
    }) {
        return false;
    }
    let Some(actor) = actor.or(st.current_actor) else {
        return false;
    };
    // O EMPTY_HEX_OBSTACLE vale contra qualquer unidade inimiga (herói e lacaio).
    if is_denied_empty_hex(game, st, t, actor) {
        return true;
    }
    // A barreira só vale contra herói que age.
    if st.hero_of(actor).is_none() {
        return false;
    }
    static_barrier_blocks(game, st, t, actor)
}

/// `_is_denied_empty_hex`: a casa vazia está a até `range` da posição atual de quem criou o
/// EMPTY_HEX_OBSTACLE (Takahide) e quem age é do time contrário. A distância é a de cubo.
fn is_denied_empty_hex(
    game: &Game,
    st: &State,
    t: crate::domain::board::TileId,
    actor: EntityId,
) -> bool {
    let Some(actor_team) = st.team_of(game, actor) else {
        return false;
    };
    st.active_effects
        .iter()
        .filter(|e| {
            e.effect_type == EffectType::EmptyHexObstacle && active::is_effect_active(e, st)
        })
        .any(|e| {
            match st.team_of(game, e.source) {
                Some(source_team) if source_team != actor_team => {}
                _ => return false,
            }
            if active::unit_ignores_effect_due_to_immunity(game, st, e, actor) {
                return false;
            }
            let Some(origin) = st.pos[e.scope.origin.unwrap_or(e.source) as usize] else {
                return false;
            };
            crate::engine::topology::distance(
                game,
                st,
                game.board.tile(origin).hex,
                game.board.tile(t).hex,
                &[],
            ) <= e.scope.range
        })
}

/// O trecho de STATIC_BARRIER de `is_obstacle_for_actor`: herói inimigo fora do raio vê as
/// casas de dentro como obstáculo; herói inimigo dentro do raio vê as de fora.
fn static_barrier_blocks(
    game: &Game,
    st: &State,
    t: crate::domain::board::TileId,
    actor: EntityId,
) -> bool {
    st.active_effects
        .iter()
        .filter(|e| e.effect_type == EffectType::StaticBarrier && active::is_effect_active(e, st))
        .any(|e| {
            let (Some(actor_team), Some(source_team)) =
                (st.team_of(game, actor), st.team_of(game, e.source))
            else {
                return false;
            };
            if actor_team == source_team
                || active::unit_ignores_effect_due_to_immunity(game, st, e, actor)
            {
                return false;
            }
            let origin = e.barrier_origin.unwrap_or(e.source);
            let (Some(origin_t), Some(actor_t)) = (st.pos[origin as usize], st.pos[actor as usize])
            else {
                return false;
            };
            // A distância da topologia: infinita entre realidades separadas (fora do raio).
            let dist = |a: crate::domain::board::TileId, b: crate::domain::board::TileId| {
                crate::engine::topology::distance(
                    game,
                    st,
                    game.board.tile(a).hex,
                    game.board.tile(b).hex,
                    &[],
                )
            };
            let inside = |d: i32| d <= i32::from(e.barrier_radius);
            inside(dist(origin_t, actor_t)) != inside(dist(origin_t, t))
        })
}

/// `is_passable_token`: uma mina deixa passar (sem pousar).
pub fn is_passable_token(st: &State, t: crate::domain::board::TileId) -> bool {
    matches!(
        st.occupant[t as usize].map(|e| st.entities[e as usize].kind),
        Some(EntityKind::Token(
            crate::domain::state::TokenType::MineBlast | crate::domain::state::TokenType::MineDud,
        ))
    )
}

/// `is_passable_token(state, hex, moved_ids)` com a peça movida: a mina deixa passar unidades,
/// não uma ficha movida (`TOKENS_CANNOT_CROSS_MINES`, o Pyro do Widget).
pub fn is_passable_token_for(
    st: &State,
    t: crate::domain::board::TileId,
    moved: Option<EntityId>,
) -> bool {
    is_passable_token(st, t)
        && !moved.is_some_and(|m| matches!(st.entities[m as usize].kind, EntityKind::Token(_)))
}

/// `find_reachable_hexes` (BFS; casas de obstáculo atravessáveis só por mina).
pub fn find_reachable(
    game: &Game,
    st: &State,
    start: crate::domain::board::TileId,
    max_steps: i32,
    pass_through: bool,
    moved: Option<EntityId>,
) -> Vec<crate::domain::board::TileId> {
    let actor = st.current_actor;
    // Com topologia, `get_traversable_neighbors`: conectada à casa de agora e à de partida, para
    // quem anda (`topology_unit_ids`, ou quem age).
    let topo = active::topology_active(st);
    let ids = moved.or(actor);
    let ids = ids.as_slice();
    let start_hex = game.board.tile(start).hex;
    if max_steps <= 0 {
        return vec![start];
    }
    let n = game.board.tiles.len();
    // O disco de raio `max_steps` (no máximo o mapa) dimensiona a lista e a fila de uma vez: elas
    // cresciam aos poucos, uma realocação por vez. Os visitados são bits na pilha (os mapas têm
    // até 806 casas); só um mapa de mais de 1024 casas usa o heap.
    let ring = (max_steps as usize).min(n);
    let cap = (3 * ring * (ring + 1) + 1).min(n);
    let mut reachable = Vec::with_capacity(cap);
    reachable.push(start);
    let mut stack_words = [0u64; 16];
    let mut heap_words;
    let visited: &mut [u64] = if n <= 1024 {
        &mut stack_words
    } else {
        heap_words = vec![0u64; n.div_ceil(64)];
        &mut heap_words
    };
    visited[start as usize >> 6] |= 1 << (start as usize & 63);
    let mut queue: Vec<(crate::domain::board::TileId, i32)> = Vec::with_capacity(cap);
    queue.push((start, 0));
    let mut head = 0;
    while let Some(&(cur, dist)) = queue.get(head) {
        head += 1;
        if dist >= max_steps {
            continue;
        }
        for nb in crate::engine::topology::neighbor_slots_for(game, st, cur, ids)
            .iter()
            .flatten()
            .copied()
        {
            let (word, bit) = (nb as usize >> 6, 1u64 << (nb as usize & 63));
            if visited[word] & bit != 0 {
                continue;
            }
            if topo
                && !crate::engine::topology::are_connected(
                    game,
                    st,
                    start_hex,
                    game.board.tile(nb).hex,
                    ids,
                )
            {
                continue;
            }
            let obstacle = !pass_through && is_obstacle_for_actor(game, st, nb, actor);
            if obstacle {
                // `get_traversable_neighbors` já descarta obstáculo que não é mina.
                visited[word] |= bit;
                if is_passable_token_for(st, nb, moved) {
                    queue.push((nb, dist + 1));
                }
                continue;
            }
            reachable.push(nb);
            visited[word] |= bit;
            queue.push((nb, dist + 1));
        }
    }
    reachable
}

/// Há uma mina inimiga de `team` no tabuleiro (`has_enemy_mines` de `MoveUnitStep`)? Mina sem
/// dono conta como de ninguém (o Python exige `owner_id`).
pub fn enemy_mine_on_board(game: &Game, st: &State, team: crate::domain::board::Team) -> bool {
    use crate::domain::state::TokenType;
    [TokenType::MineBlast, TokenType::MineDud]
        .into_iter()
        .flat_map(|t| st.token_pool[t as usize].iter().copied())
        .any(|m| st.pos[m as usize].is_some() && mine_is_enemy(game, st, m, team, false))
}

/// A mina é inimiga de `team`? Sem dono, `none_is_enemy` (o `find_reachable_with_mines` conta a
/// mina sem dono como inimiga; as outras consultas a ignoram).
pub fn mine_is_enemy(
    game: &Game,
    st: &State,
    mine: EntityId,
    team: crate::domain::board::Team,
    none_is_enemy: bool,
) -> bool {
    match st.entities[mine as usize].owner {
        Some(h) => game.heroes[h as usize].team != team,
        None => none_is_enemy,
    }
}

/// `MinePathOption`: um caminho até a casa e as minas inimigas que ele dispara. `mines` na ordem
/// em que o `for` do Python percorre o `set` (hash do id de texto, `PYTHONHASHSEED=0`).
#[derive(Clone, Debug)]
pub struct MinePath {
    pub mines: Vec<EntityId>,
    pub path: Vec<crate::domain::board::TileId>,
}

/// `find_reachable_with_mines` (`rules.py`), só o que chega a `dest`: uma busca em largura sobre
/// (casa, minas já atravessadas), que guarda um caminho por conjunto de minas, na ordem em que a
/// busca os encontra. `moving_team`: o time de quem anda (a mina dele não dispara).
#[inline(never)]
pub fn mine_paths(
    game: &Game,
    st: &State,
    start: crate::domain::board::TileId,
    dest: crate::domain::board::TileId,
    max_steps: i32,
    moving_team: crate::domain::board::Team,
    unit: EntityId,
) -> Vec<MinePath> {
    use crate::domain::state::TokenType;
    if max_steps <= 0 {
        return Vec::new();
    }
    let actor = st.current_actor;
    // Cada mina no tabuleiro é um bit do conjunto de minas.
    let placed: Vec<EntityId> = [TokenType::MineBlast, TokenType::MineDud]
        .into_iter()
        .flat_map(|t| st.token_pool[t as usize].iter().copied())
        .filter(|m| st.pos[*m as usize].is_some())
        .collect();
    struct Node {
        tile: crate::domain::board::TileId,
        dist: i32,
        mask: u32,
        parent: usize,
        /// A mina que este passo acrescentou ao conjunto (primeira vez).
        added: Option<EntityId>,
    }
    let mut nodes = vec![Node {
        tile: start,
        dist: 0,
        mask: 0,
        parent: usize::MAX,
        added: None,
    }];
    let mut visited: Vec<(crate::domain::board::TileId, u32)> = vec![(start, 0)];
    let mut queue = std::collections::VecDeque::from([0usize]);
    let mut found: Vec<(u32, usize)> = Vec::new();
    while let Some(i) = queue.pop_front() {
        let (tile, dist, mask) = (nodes[i].tile, nodes[i].dist, nodes[i].mask);
        if tile == dest
            && tile != start
            && !is_passable_token(st, tile)
            && !found.iter().any(|(m, _)| *m == mask)
        {
            found.push((mask, i));
        }
        if dist >= max_steps {
            continue;
        }
        for nb in crate::engine::topology::neighbor_slots_for(game, st, tile, &[unit])
            .iter()
            .flatten()
            .copied()
        {
            let passable = is_passable_token(st, nb);
            if is_obstacle_for_actor(game, st, nb, actor) && !passable {
                continue;
            }
            let (mut new_mask, mut added) = (mask, None);
            if passable && let Some(mine) = st.occupant[nb as usize] {
                let enemy = mine_is_enemy(game, st, mine, moving_team, true);
                if enemy && let Some(bit) = placed.iter().position(|m| *m == mine) {
                    if mask & (1 << bit) == 0 {
                        added = Some(mine);
                    }
                    new_mask |= 1 << bit;
                }
            }
            if visited.contains(&(nb, new_mask)) {
                continue;
            }
            visited.push((nb, new_mask));
            nodes.push(Node {
                tile: nb,
                dist: dist + 1,
                mask: new_mask,
                parent: i,
                added,
            });
            queue.push_back(nodes.len() - 1);
        }
    }
    found
        .into_iter()
        .map(|(_, leaf)| {
            let (mut path, mut inserted) = (Vec::new(), Vec::new());
            let mut at = leaf;
            while at != usize::MAX {
                path.push(nodes[at].tile);
                inserted.extend(nodes[at].added);
                at = nodes[at].parent;
            }
            path.reverse();
            inserted.reverse();
            let mut set = crate::py::PySet::new();
            for m in inserted {
                let id = game.entity_py_id(&st.entities[m as usize]);
                set.add(crate::py::str_hash(&id), m);
            }
            MinePath {
                mines: set.order(),
                path,
            }
        })
        .collect()
}

/// `validate_movement_path`: existe caminho de até `max_steps` passos até `end`. `moved` é a ficha
/// que anda (ela atravessa fichas atravessáveis) e `topo_unit` a unidade da consulta de topologia.
#[allow(clippy::too_many_arguments)]
pub fn validate_movement_path(
    game: &Game,
    st: &State,
    start: crate::domain::board::TileId,
    end: crate::domain::board::TileId,
    max_steps: i32,
    pass_through: bool,
    moved: Option<EntityId>,
    topo_unit: Option<EntityId>,
) -> bool {
    let actor = st.current_actor;
    // Com topologia, `get_traversable_neighbors`: conectada à casa de agora e à de partida, para
    // quem anda (`topology_unit_ids`, ou quem age).
    let topo = active::topology_active(st);
    let ids = topo_unit.or(actor);
    let ids = ids.as_slice();
    let start_hex = game.board.tile(start).hex;
    if max_steps <= 0 || start == end || is_obstacle_for_actor(game, st, end, actor) {
        return false;
    }
    let mut visited = vec![false; game.board.tiles.len()];
    visited[start as usize] = true;
    let mut queue = std::collections::VecDeque::from([(start, 0)]);
    while let Some((cur, dist)) = queue.pop_front() {
        if cur == end {
            return true;
        }
        if dist >= max_steps {
            continue;
        }
        for nb in crate::engine::topology::neighbor_slots_for(game, st, cur, ids)
            .iter()
            .flatten()
            .copied()
        {
            if visited[nb as usize] {
                continue;
            }
            if topo
                && !crate::engine::topology::are_connected(
                    game,
                    st,
                    start_hex,
                    game.board.tile(nb).hex,
                    ids,
                )
            {
                continue;
            }
            if !pass_through
                && nb != end
                && is_obstacle_for_actor(game, st, nb, actor)
                && !is_passable_token_for(st, nb, moved)
            {
                continue;
            }
            visited[nb as usize] = true;
            queue.push_back((nb, dist + 1));
        }
    }
    false
}
