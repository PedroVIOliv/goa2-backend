//! Ataque, defesa e derrota.
//!
//! Referência: `goa2/engine/steps/combat.py`, `goa2/engine/steps/reactions.py`,
//! `goa2/engine/stats.py` (`calculate_minion_defense_modifier`), `goa2/engine/rules.py`
//! (imunidade, `attack_is_basic`).

use crate::active::EffectType;
use crate::board::{MinionType, Team, TileId};
use crate::data::{Action, CardState, Stat};
use crate::effects;
use crate::engine::{Base, Frame, Key, Player, ReqKind, Request, Sel, StepResult, Val};
use crate::filters::Filter;
use crate::not_ported;
use crate::rules;
use crate::state::{CardId, EntityId, EntityKind, Game, Phase, State};
use crate::steps::{SelectStep, Step};

pub const DEFEAT_LOG_KEY: Key = "defeat_log";
pub const DEFEAT_MARKS_KEY: Key = "defeat_marks";

/// `AttackSequenceStep`: escolhe o alvo, abre a reação e resolve o combate.
#[derive(Clone, Debug)]
pub struct AttackSequence {
    pub damage: i32,
    pub range: i32,
    pub is_ranged: bool,
    pub target_id_key: Option<Key>,
    pub target_output_key: Option<Key>,
    pub target_filters: Vec<Filter>,
    pub damage_stat: bool,
    pub range_stat: bool,
    pub defense_uses_initiative: bool,
}

impl AttackSequence {
    pub fn new(damage: i32, range: i32) -> AttackSequence {
        AttackSequence {
            damage,
            range,
            is_ranged: false,
            target_id_key: None,
            target_output_key: None,
            target_filters: Vec::new(),
            damage_stat: false,
            range_stat: false,
            defense_uses_initiative: false,
        }
    }

    pub fn resolve(&self, base: &Base, game: &Game, st: &mut State) -> StepResult {
        let (key, select_target) = if let Some(k) = self.target_id_key.filter(|k| st.ctx.truthy(k)) {
            (k, false)
        } else if let Some(k) = self.target_output_key {
            (k, true)
        } else if self.target_id_key.is_some() {
            return StepResult { abort: !base.optional, ..Default::default() };
        } else {
            ("victim_id", true)
        };
        let log_len = match st.ctx.get(DEFEAT_LOG_KEY) {
            Some(Val::List(l)) => l.len(),
            _ => 0,
        };
        let mut marks = match st.ctx.remove(DEFEAT_MARKS_KEY) {
            Some(Val::List(m)) => m,
            _ => Vec::new(),
        };
        marks.retain(|m| !matches!(m, Val::List(p) if p[0] == Val::Str(key)));
        marks.push(Val::List(vec![Val::Str(key), Val::Int(log_len as i64)]));
        st.ctx.set(DEFEAT_MARKS_KEY, Val::List(marks));

        let actor = st.current_actor;
        let (mut damage, mut range) = (self.damage, self.range);
        if let Some(a) = actor {
            if self.damage_stat {
                damage = rules::computed_stat(game, st, a, Stat::Attack, self.damage);
            }
            if self.range_stat {
                range = rules::computed_stat(game, st, a, Stat::Range, self.range);
            }
        }
        st.ctx.set("attack_is_ranged", Val::Bool(self.is_ranged));
        st.ctx.set("attacker_id", actor.map_or(Val::None, Val::Entity));
        st.ctx.set("attack_damage", Val::Int(damage as i64));
        st.ctx.set("defense_uses_initiative", Val::Bool(self.defense_uses_initiative));
        let basic = attack_is_basic(game, st, actor);
        st.ctx.set("attack_is_basic", Val::Bool(basic));

        let mut steps: Vec<Frame> = Vec::new();
        if select_target {
            let mut filters = vec![Filter::range(Some(0), Some(range)), Filter::Team { relation: Relation::Enemy }];
            filters.extend(self.target_filters.iter().cloned());
            let select = SelectStep::unit(key, filters);
            steps.push(Frame { base: Base { optional: base.optional, ..Default::default() }, step: Step::Select(Box::new(select)) });
            if base.optional {
                let mut again = self.clone();
                again.target_id_key = Some(key);
                again.target_output_key = None;
                steps.push(Frame { base: Base { optional: true, active_if: Some(key), ..Default::default() }, step: Step::AttackSequence(Box::new(again)) });
                return StepResult::then(steps);
            }
        }
        let primary_def = |s: Step| Frame { base: Base { active_if: Some("is_primary_defense"), ..Default::default() }, step: s };
        steps.extend([
            Step::ReactionWindow { target_key: key }.into(),
            Step::SetActor { actor_key: Some("defender_id"), actor: None, save_key: "_pre_pam_actor" }.into(),
            Step::CheckPassiveAbilities { trigger: "before_action", hero: None }.into(),
            primary_def(Step::ResolvePreActionMovement { hero: None, hero_key: Some("defender_id") }),
            primary_def(Step::ResolvePreActionDiscard { hero: None, hero_key: Some("defender_id"), abort_on_defeat: false }),
            Step::SetActor { actor_key: Some("_pre_pam_actor"), actor: None, save_key: "_discard_pam" }.into(),
            Step::ResolveDefenseText.into(),
            Step::ResolveCombat { damage, target_key: key }.into(),
            Step::ResolveOnBlockEffect.into(),
            Step::RestoreActionType.into(),
        ]);
        StepResult::then(steps)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Relation {
    Friendly,
    Enemy,
    SelfOnly,
}

/// `rules.attack_is_basic` (regras atuais: a carta é básica).
pub fn attack_is_basic(game: &Game, st: &State, attacker: Option<EntityId>) -> bool {
    let Some(h) = attacker.and_then(|a| st.hero_of(a)) else { return false };
    if st.ctx.some("performing_card_id").is_some() {
        not_ported!("attack_is_basic com performing_card_id");
    }
    st.heroes[h as usize].current.is_some_and(|c| rules::is_basic(game, c))
}

/// `is_immune_to_actor`: o lacaio pesado é imune enquanto outro lacaio do time e da faixa
/// estiver na zona de batalha; IMMUNITY_ENEMY_ACTIONS protege o resto.
pub fn is_immune_to_actor(game: &Game, st: &State, target: EntityId, actor: Option<EntityId>) -> bool {
    if actor == Some(target) {
        return false;
    }
    if let EntityKind::Minion { team, kind: MinionType::Heavy, lane } = st.entities[target as usize].kind {
        let zone = st.battle_zones[lane as usize];
        let protected = st.minions[team.index()].iter().any(|m| {
            *m != target
                && matches!(st.entities[*m as usize].kind, EntityKind::Minion { lane: l, .. } if l == lane)
                && st.pos[*m as usize].is_some_and(|p| game.board.tile(p).zone == Some(zone))
        });
        if protected {
            return true;
        }
    }
    // IMMUNITY_ENEMY_ACTIONS: contra inimigos (ou aliados também, com blocks_friendly_actors).
    // Em raio vale para quem estiver no escopo agora; sem raio, para a unidade protegida.
    let Some(a) = actor else { return false };
    let (Some(target_team), Some(actor_team)) = (st.team_of(game, target), st.team_of(game, a)) else { return false };
    let enemy = target_team != actor_team;
    st.active_effects.iter().any(|e| {
        e.effect_type == EffectType::ImmunityEnemyActions
            && e.is_active
            && (enemy || e.blocks_friendly_actors)
            && if e.scope.shape == crate::active::Shape::Radius {
                st.pos[target as usize].is_some_and(|t| crate::active::is_in_scope(game, st, e, target, t))
            } else {
                e.protected_unit() == target
            }
    })
}

/// `calculate_minion_defense_modifier`: +1 por lacaio aliado de perto (corpo a corpo ou
/// pesado) adjacente, -1 por inimigo adjacente, -1 por lacaio inimigo à distância a 2 casas.
pub fn minion_defense_modifier(game: &Game, st: &State, target: EntityId) -> i32 {
    let Some(t) = st.pos[target as usize] else { return 0 };
    let Some(team) = st.team_of(game, target) else { return 0 };
    if st.entities.iter().zip(&st.pos).any(|(e, p)| p.is_some() && matches!(e.kind, EntityKind::Token(crate::state::TokenType::Illusion))) {
        not_ported!("modificador de defesa com ilusão no tabuleiro");
    }
    if crate::active::topology_active(st) {
        not_ported!("modificador de defesa com topologia");
    }
    let center = game.board.tile(t).hex;
    let mut total = 0;
    for (i, e) in st.entities.iter().enumerate() {
        let EntityKind::Minion { team: mt, kind, .. } = e.kind else { continue };
        let Some(p) = st.pos[i] else { continue };
        match center.distance(game.board.tile(p).hex) {
            1 if mt == team && matches!(kind, MinionType::Melee | MinionType::Heavy) => total += 1,
            1 if mt != team => total -= 1,
            2 if mt != team && kind == MinionType::Ranged => total -= 1,
            _ => {}
        }
    }
    total
}

const PER_DEFENSE_KEYS: [Key; 5] = ["auto_block", "defense_invalid", "defense_bonus", "ignore_minion_defense", "snorri_ult_rune_defense"];

fn no_defense(st: &mut State, target: EntityId) {
    st.ctx.set("defense_value", Val::None);
    st.ctx.set("defense_card_id", Val::None);
    st.ctx.set("defense_card_color", Val::None);
    st.ctx.set("defender_id", Val::Entity(target));
    st.ctx.set("is_primary_defense", Val::Bool(false));
}

/// `ReactionWindowStep`: o alvo herói escolhe uma carta de defesa ou passa.
pub fn reaction_window(target_key: Key, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    for k in PER_DEFENSE_KEYS {
        st.ctx.remove(k);
    }
    let Some(target) = st.ctx.entity(target_key) else { return StepResult::done() };
    let Some(h) = st.hero_of(target) else {
        no_defense(st, target);
        return StepResult::done();
    };
    let block_primary = st.ctx.truthy("block_primary_defense");
    let valid: Vec<CardId> = st.heroes[h as usize]
        .hand
        .iter()
        .copied()
        .filter(|c| {
            let primary_def = matches!(rules::current_primary(game, st, *c), Some(Action::Defense | Action::DefenseSkill));
            let secondary_def = rules::current_secondary(game, st, *c).iter().any(|(a, _)| *a == Action::Defense);
            !(block_primary && primary_def && !secondary_def) && (primary_def || secondary_def)
        })
        .collect();
    if crate::active::has_type(st, EffectType::DiscardShield) {
        not_ported!("cartas-escudo (DISCARD_SHIELD) na reação");
    }
    let block_stat = if st.ctx.truthy("defense_uses_initiative") { Stat::Initiative } else { Stat::Defense };
    if let Some(sel) = base.pending.clone() {
        match sel {
            Sel::Tag("PASS") => {
                no_defense(st, target);
                return StepResult::done();
            }
            Sel::Card(c) if valid.contains(&c) => {
                let base_def = rules::base_stat(game, st, c, block_stat);
                let total = rules::computed_stat(game, st, target, block_stat, base_def);
                let primary = !block_primary && matches!(rules::current_primary(game, st, c), Some(Action::Defense | Action::DefenseSkill));
                st.ctx.set("defense_value", Val::Int(total as i64));
                st.ctx.set("defense_card_id", Val::Card(c));
                st.ctx.set("defense_card_color", Val::Card(c));
                st.ctx.set("defender_id", Val::Entity(target));
                st.ctx.set("is_primary_defense", Val::Bool(primary));
                let mut stack = match st.ctx.remove("action_type_stack") {
                    Some(Val::List(l)) => l,
                    _ => Vec::new(),
                };
                if let Some(cur) = st.ctx.some("current_action_type").cloned() {
                    stack.push(cur);
                }
                st.ctx.set("action_type_stack", Val::List(stack));
                st.ctx.set("current_action_type", Val::Action(Action::Defense));
                return StepResult::then(vec![
                    Step::DiscardCard { card: c, hero: h }.into(),
                    Step::CheckPassiveAbilities { trigger: "before_defense", hero: Some(h) }.into(),
                ]);
            }
            _ => base.pending = None,
        }
    }
    let modifier = minion_defense_modifier(game, st, target);
    st.ctx.set("minion_defense_modifier", Val::Int(modifier as i64));
    let mut options: Vec<Sel> = valid.iter().map(|c| Sel::Card(*c)).collect();
    options.push(Sel::Tag("PASS"));
    StepResult::ask(Request::new(ReqKind::SelectCardOrPass, Player::Hero(h), options))
}

/// `SetActorStep`.
pub fn set_actor(actor_key: Option<Key>, actor: Option<EntityId>, save_key: Key, st: &mut State) -> StepResult {
    let saved = st.current_actor.map_or(Val::None, Val::Entity);
    st.ctx.set(save_key, saved);
    let new = match actor_key {
        Some(k) => st.ctx.entity(k),
        None => actor,
    };
    if let Some(e) = new {
        st.current_actor = Some(e);
    }
    StepResult::done()
}

fn find_defense_card(st: &State, h: u8, c: CardId) -> bool {
    let hero = &st.heroes[h as usize];
    hero.hand.contains(&c) || hero.discard.contains(&c)
}

/// `ResolveDefenseTextStep`: a defesa primária roda o texto da carta.
pub fn resolve_defense_text(game: &Game, st: &mut State) -> StepResult {
    let card = match st.ctx.some("defense_card_id") {
        Some(Val::Card(c)) => *c,
        _ => return StepResult::done(),
    };
    let Some(defender) = st.ctx.entity("defender_id") else { return StepResult::done() };
    if !st.ctx.truthy("is_primary_defense") {
        return StepResult::done();
    }
    let Some(h) = st.hero_of(defender) else { return StepResult::done() };
    if !st.has_board_presence(h) || !find_defense_card(st, h, card) || st.cards[card as usize].facedown {
        return StepResult::done();
    }
    let effect_id = &game.cards[card as usize].effect_id;
    let Some(info) = effects::info(effect_id) else { return StepResult::done() };
    let steps = if info.overrides("build_defense_steps") {
        effects::get_defense_steps(game, st, h, card)
    } else {
        effects::get_steps(game, st, h, card)
    };
    if steps.is_empty() {
        return StepResult::done();
    }
    let mut wrapped = vec![Step::SetActor { actor_key: Some("defender_id"), actor: None, save_key: "_pre_defense_actor" }.into()];
    wrapped.extend(steps);
    wrapped.push(Step::SetActor { actor_key: Some("_pre_defense_actor"), actor: None, save_key: "_discard" }.into());
    StepResult::then(wrapped)
}

/// `ResolveOnBlockEffectStep`.
pub fn resolve_on_block(game: &Game, st: &mut State) -> StepResult {
    if !st.ctx.truthy("block_succeeded") || !st.ctx.truthy("is_primary_defense") {
        return StepResult::done();
    }
    let card = match st.ctx.some("defense_card_id") {
        Some(Val::Card(c)) => *c,
        _ => return StepResult::done(),
    };
    let Some(h) = st.ctx.entity("defender_id").and_then(|d| st.hero_of(d)) else { return StepResult::done() };
    if !find_defense_card(st, h, card) || st.cards[card as usize].facedown {
        return StepResult::done();
    }
    if effects::info(&game.cards[card as usize].effect_id).is_some_and(|e| e.overrides("build_on_block_steps")) {
        not_ported!("efeito ao bloquear ({})", game.cards[card as usize].effect_id);
    }
    StepResult::done()
}

/// `ResolveCombatStep`: defesa + bônus + modificador dos lacaios contra o ataque.
pub fn resolve_combat(damage: i32, target_key: Key, game: &Game, st: &mut State) -> StepResult {
    let Some(target) = st.ctx.entity(target_key) else {
        st.ctx.set("block_succeeded", Val::Bool(false));
        return StepResult::done();
    };
    if st.pos[target as usize].is_none() {
        st.ctx.set("block_succeeded", Val::Bool(false));
        return StepResult::done();
    }
    st.ctx.set("last_combat_target", Val::Entity(target));
    let killer = st.current_actor;
    let defeat = |st: &mut State| {
        st.ctx.set("block_succeeded", Val::Bool(false));
        StepResult { new_steps: vec![Step::DefeatUnit { victim: target, killer }.into()], event: true, ..Default::default() }
    };
    if st.ctx.truthy("defense_invalid") {
        return defeat(st);
    }
    if st.ctx.truthy("auto_block") {
        st.ctx.set("block_succeeded", Val::Bool(true));
        return StepResult { event: true, ..Default::default() };
    }
    let modifier = if st.ctx.truthy("ignore_minion_defense") {
        0
    } else {
        match st.ctx.some("minion_defense_modifier") {
            Some(v) => v.int().unwrap() as i32,
            None => minion_defense_modifier(game, st, target),
        }
    };
    let Some(defense) = st.ctx.some("defense_value").and_then(Val::int) else { return defeat(st) };
    let bonus = if st.ctx.truthy("defense_uses_initiative") { 0 } else { st.ctx.some("defense_bonus").and_then(Val::int).unwrap_or(0) };
    if defense + bonus + modifier as i64 >= damage as i64 {
        st.ctx.set("block_succeeded", Val::Bool(true));
        return StepResult { event: true, ..Default::default() };
    }
    defeat(st)
}

/// `DefeatUnitStep`: moedas, vidas e a peça sai do tabuleiro.
pub fn defeat_unit(victim: EntityId, killer: Option<EntityId>, game: &Game, st: &mut State) -> StepResult {
    // Lacaio protegido: CheckMinionProtectionStep decide o resultado (moedas, remoção).
    if matches!(st.entities[victim as usize].kind, EntityKind::Minion { .. }) && has_minion_protection(game, st, victim) {
        return StepResult::then(vec![Step::CheckMinionProtection { minion: victim, killer, tried: Vec::new() }.into()]);
    }
    record_defeat(st, victim, killer);
    crate::active::expire_by_source(game, st, victim);
    let remove = vec![Step::RemoveUnit { unit: victim }.into()];
    let killer_hero = killer.and_then(|k| st.hero_of(k));
    match st.entities[victim as usize].kind {
        EntityKind::Hero(h) => {
            crate::phases::resolve_current_card(st, h);
            st.unresolved.retain(|x| *x != h);
            if !st.heroes_defeated_this_round.contains(&h) {
                st.heroes_defeated_this_round.push(h);
            }
            let level = st.heroes[h as usize].level;
            let (kill_gold, assist_gold, penalty) = match level {
                1..=3 => (level, 1, 1),
                4..=6 => (level, 2, 2),
                7 | 8 => (level, 3, 3),
                _ => (level, 1, 1),
            };
            if let Some(k) = killer_hero {
                st.heroes[k as usize].gold += kill_gold;
            }
            if let Some(kt) = killer.and_then(|k| st.team_of(game, k)) {
                for ally in 0..st.heroes.len() as u8 {
                    if game.heroes[ally as usize].team == kt && Some(st.hero_entity(ally)) != killer {
                        st.heroes[ally as usize].gold += assist_gold;
                    }
                }
            }
            let team = game.heroes[h as usize].team;
            let lives = &mut st.lives[team.index()];
            *lives = lives.saturating_sub(penalty);
            if *lives == 0 {
                let winner = if team == Team::Red { Team::Blue } else { Team::Red };
                let mut steps = remove;
                steps.push(Step::TriggerGameOver { winner }.into());
                return StepResult { new_steps: steps, event: true, ..Default::default() };
            }
        }
        EntityKind::Minion { kind, .. } => {
            st.ctx.set("last_defeated_minion_id", Val::Entity(victim));
            if let Some(k) = killer_hero {
                st.heroes[k as usize].gold += minion_value(kind);
            }
            if crate::active::has_type(st, EffectType::MinionDefeatBounty) {
                not_ported!("recompensa por lacaio (MINION_DEFEAT_BOUNTY)");
            }
        }
        EntityKind::Token(_) => panic!("derrota de ficha"),
    }
    StepResult { new_steps: remove, event: true, ..Default::default() }
}

/// `TriggerGameOverStep`.
pub fn trigger_game_over(winner: Team, st: &mut State) -> StepResult {
    st.winner = Some(winner);
    st.phase = Phase::GameOver;
    st.stack.clear();
    StepResult { event: true, ..Default::default() }
}

/// `DiscardCardStep` (da mão; da mesa se não estiver na mão).
pub fn discard_card(card: CardId, h: u8, st: &mut State) -> StepResult {
    let hero = &mut st.heroes[h as usize];
    if let Some(i) = hero.hand.iter().position(|c| *c == card) {
        hero.hand.remove(i);
        st.ctx.set("discard_source", Val::Str("HAND"));
    } else if hero.current == Some(card) {
        hero.current = None;
        st.ctx.set("discard_source", Val::Str("current_turn"));
    } else if let Some(slot) = hero.played.iter_mut().find(|c| **c == Some(card)) {
        *slot = None;
        st.ctx.set("discard_source", Val::Str("PLAYED"));
    } else {
        return StepResult::done();
    }
    hero.discard.push(card);
    st.cards[card as usize].state = CardState::Discard;
    st.cards[card as usize].facedown = false;
    crate::active::expire_by_card(st, card);
    st.ctx.set("discarded_card_id", Val::Card(card));
    st.ctx.set("discarded_card_owner_id", Val::Entity(st.hero_entity(h)));
    StepResult::then(vec![Step::CheckPassiveAbilities { trigger: "after_card_discard", hero: Some(h) }.into()])
}

/// `find_nearest_empty_hexes` (`engine/map_logic.py`): as casas vazias da zona mais perto de
/// `start` (busca em largura), passando só por casas livres (`respect_obstacles`) ou por todas.
fn nearest_empty_in_zone(game: &Game, st: &State, start: TileId, zone: u8, respect_obstacles: bool, actor: EntityId) -> Vec<TileId> {
    // `destination_allowed`: andar (`can_be_moved`, `can_move`) ou ser colocado (`can_be_placed`).
    if crate::active::topology_active(st) || crate::active::has_type(st, EffectType::PlacementPrevention) || crate::active::has_type(st, EffectType::MovementZone) {
        not_ported!("ReturnMinionToZoneStep com efeitos de deslocamento ou topologia");
    }
    let zone_tiles = &game.board.zones[zone as usize].py_order;
    let mut visited = vec![false; game.board.tiles.len()];
    visited[start as usize] = true;
    let mut queue = std::collections::VecDeque::from([(start, 0)]);
    let (mut found, mut candidates) = (None, Vec::new());
    while let Some((cur, d)) = queue.pop_front() {
        if found.is_some_and(|f| d > f) {
            break;
        }
        // `destination_allowed` (andar ou ser colocado): sem efeitos, sempre.
        if d > 0 && zone_tiles.contains(&cur) && !game.board.tile(cur).terrain && st.occupant[cur as usize].is_none() {
            candidates.push(cur);
            found = Some(d);
        }
        if found.is_none() {
            for nb in game.board.neighbors[cur as usize].iter().flatten().copied() {
                if respect_obstacles && rules::is_obstacle_for_actor(game, st, nb, Some(actor)) && !rules::is_passable_token(st, nb) {
                    continue;
                }
                if !visited[nb as usize] {
                    visited[nb as usize] = true;
                    queue.push_back((nb, d + 1));
                }
            }
        }
    }
    candidates
}

/// `ReturnMinionToZoneStep` (`steps/combat.py`): um lacaio fora da zona de batalha da faixa volta
/// para a casa vazia mais perto dentro dela; com mais de uma, o time dele escolhe.
pub fn return_minion_to_zone(processed: &[EntityId], base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    let mut outside: Vec<(EntityId, Team)> = Vec::new();
    for m in st.minions.iter().flatten().copied() {
        let EntityKind::Minion { team, lane, .. } = st.entities[m as usize].kind else { unreachable!() };
        let zone = &game.board.zones[st.battle_zones[lane as usize] as usize];
        if !processed.contains(&m) && st.pos[m as usize].is_some_and(|p| !zone.py_order.contains(&p)) {
            outside.push((m, team));
        }
    }
    if outside.is_empty() {
        return StepResult::done();
    }
    let favored = st.tie_breaker;
    outside.sort_by_key(|(m, t)| (*t != favored, game.entity_py_id(&st.entities[*m as usize])));
    let (m, team) = outside[0];
    let mut continuation: Vec<Frame> = Vec::new();
    if outside.len() > 1 {
        let mut next = processed.to_vec();
        next.push(m);
        continuation.push(Step::ReturnMinionToZoneNext { processed: next }.into());
    }
    let Some(loc) = st.pos[m as usize] else { return StepResult::then(continuation) };
    let EntityKind::Minion { lane, .. } = st.entities[m as usize].kind else { unreachable!() };
    let zone = st.battle_zones[lane as usize];
    let mut candidates = nearest_empty_in_zone(game, st, loc, zone, true, m);
    let fallback = candidates.is_empty();
    if fallback {
        candidates = nearest_empty_in_zone(game, st, loc, zone, false, m);
    }
    if candidates.is_empty() {
        return StepResult::then(continuation);
    }
    // `_return_step`: colocar (sem caminho) ou andar com o menor alcance que chega lá.
    let return_step = |st: &State, target: TileId| -> Frame {
        let hex = game.board.tile(target).hex;
        let step = if fallback {
            Step::PlaceUnit { unit: m, destination_key: "target_hex", target_hex_arg: Some(hex) }
        } else {
            // ponytail: um BFS por alcance, como o Python; trocar pela distância do BFS se pesar.
            let n = game.board.tiles.len() as i32;
            let range = (1..=n).find(|d| rules::validate_movement_path(game, st, loc, target, *d, false)).unwrap_or(n);
            let mv = crate::card_steps::MoveUnitStep {
                unit: Some(m),
                unit_key: None,
                destination_key: "target_hex",
                target_hex_arg: Some(hex),
                range,
                force_straight_line: false,
            };
            Step::MoveUnitFull(Box::new(mv))
        };
        Frame { base: Base { optional: true, ..Default::default() }, step }
    };
    let chosen = match base.pending.take() {
        Some(Sel::Hex(h)) => game.board.tile_at(h).filter(|t| candidates.contains(t)),
        _ => None,
    };
    if let Some(t) = chosen.or_else(|| (candidates.len() == 1).then(|| candidates[0])) {
        let mut steps = vec![return_step(st, t)];
        steps.extend(continuation);
        return StepResult::then(steps);
    }
    let options = candidates.iter().map(|t| Sel::Hex(game.board.tile(*t).hex)).collect();
    StepResult::ask(Request::new(ReqKind::SelectHex, Player::Team(team), options))
}

/// `record_defeat`: cada derrota de verdade do turno, em ordem, como [vítima, quem derrotou].
fn record_defeat(st: &mut State, victim: EntityId, killer: Option<EntityId>) {
    let mut log = match st.ctx.remove(DEFEAT_LOG_KEY) {
        Some(Val::List(l)) => l,
        _ => Vec::new(),
    };
    log.push(Val::List(vec![Val::Entity(victim), killer.map_or(Val::None, Val::Entity)]));
    st.ctx.set(DEFEAT_LOG_KEY, Val::List(log));
}

/// `Minion.value`: as moedas da derrota.
fn minion_value(kind: MinionType) -> u8 {
    if kind == MinionType::Heavy { 4 } else { 2 }
}

/// Os MINION_PROTECTION ativos que cobrem o lacaio, na ordem da lista (sem imunidade).
fn minion_protections<'a>(game: &'a Game, st: &'a State, minion: EntityId) -> impl Iterator<Item = &'a crate::active::ActiveEffect> {
    let EntityKind::Minion { kind, .. } = st.entities[minion as usize].kind else { unreachable!() };
    st.active_effects.iter().filter(move |e| {
        e.effect_type == EffectType::MinionProtection
            && crate::active::is_effect_active(e, st)
            && crate::active::is_unit_in_effect_scope(game, st, e, minion)
            && (e.protected_minion_types.is_empty() || e.protected_minion_types.contains(&kind))
    })
}

/// `DefeatUnitStep._has_minion_protection`.
fn has_minion_protection(game: &Game, st: &State, minion: EntityId) -> bool {
    minion_protections(game, st, minion).next().is_some()
}

/// `CheckMinionProtectionStep._defeat_events`: a derrota conta (moedas e registro) mesmo
/// quando o descarte salva o lacaio.
fn minion_defeat(st: &mut State, minion: EntityId, killer: Option<EntityId>) {
    st.ctx.set("last_defeated_minion_id", Val::Entity(minion));
    record_defeat(st, minion, killer);
    let EntityKind::Minion { kind, .. } = st.entities[minion as usize].kind else { unreachable!() };
    if let Some(k) = killer.and_then(|k| st.hero_of(k)) {
        st.heroes[k as usize].gold += minion_value(kind);
    }
}

/// `CheckMinionProtectionStep` (`steps/combat.py`): quem protege pode descartar uma carta da
/// cor pedida para o lacaio não sair do tabuleiro. Sem totem (Tali): `sacrifice_origin_token`
/// não existe, então a ordem dos candidatos é a da lista.
pub fn check_minion_protection(minion: EntityId, killer: Option<EntityId>, tried: &[u16], base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    let try_next = |id: u16| {
        let mut tried = tried.to_vec();
        tried.push(id);
        StepResult::then(vec![Step::CheckMinionProtection { minion, killer, tried }.into()])
    };
    let protection = minion_protections(game, st, minion).find(|e| !tried.contains(&e.id)).cloned();
    let Some(protection) = protection else {
        minion_defeat(st, minion, killer);
        if crate::active::has_type(st, EffectType::MinionDefeatBounty) {
            not_ported!("recompensa por lacaio (MINION_DEFEAT_BOUNTY)");
        }
        return StepResult { new_steps: vec![Step::RemoveUnit { unit: minion }.into()], event: true, ..Default::default() };
    };
    let Some(protector) = st.hero_of(protection.source) else { return try_next(protection.id) };
    let qualifying: Vec<CardId> = st.heroes[protector as usize]
        .hand
        .iter()
        .copied()
        .filter(|c| game.cards[*c as usize].color.is_some_and(|col| protection.allowed_discard_colors.contains(&col)))
        .collect();
    if qualifying.is_empty() {
        return try_next(protection.id);
    }
    let Some(sel) = base.pending.take() else {
        let mut req = Request::new(ReqKind::SelectCard, Player::Hero(protector), qualifying.iter().map(|c| Sel::Card(*c)).collect());
        req.can_skip = true;
        return StepResult::ask(req);
    };
    match sel {
        Sel::Card(c) if qualifying.contains(&c) => {
            minion_defeat(st, minion, killer);
            StepResult { new_steps: vec![Step::DiscardCard { card: c, hero: protector }.into()], event: true, ..Default::default() }
        }
        _ => try_next(protection.id),
    }
}
