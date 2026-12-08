//! Passos de movimento e deslocamento. Referência: `goa2/engine/steps/movement.py`.

use crate::data::{Stat, Trigger};
use crate::domain::state::{EntityId, EntityKind, Game, State, TokenType};
use crate::domain::wire::{EventType, GameEvent, Prompt, V};
use crate::engine::active::{self, DisplacementType};
use crate::engine::context::{Key, Val};
use crate::engine::filters::{Cand, Filter};
use crate::engine::rules;
use crate::engine::steps::{SelectStep, Step};
use crate::engine::{Base, Frame, HeroRef, StepResult, UnitRef};
use crate::not_ported;

/// `MoveSequenceStep` (`steps/movement.py`): escolhe o destino e anda. Só para ações de
/// movimento. Os padrões são os do Python (`MoveSequence::new`).
#[derive(Clone, Debug)]
pub struct MoveSequence {
    pub unit: u8,
    pub range: i32,
    /// Soma o valor calculado de movimento (`range_stat_type=MOVEMENT`).
    pub range_stat: bool,
    pub destination_key: Key,
    /// `pass_through_obstacles`.
    pub pass_through: bool,
    pub force_straight_line: bool,
    /// Só destinos a exatamente o alcance.
    pub force_full_distance: bool,
}

impl MoveSequence {
    /// `MoveSequenceStep(unit_id=..., range_val=..., destination_key=...)`.
    pub fn new(unit: u8, range: i32, destination_key: Key) -> MoveSequence {
        MoveSequence {
            unit,
            range,
            range_stat: false,
            destination_key,
            pass_through: false,
            force_straight_line: false,
            force_full_distance: false,
        }
    }

    pub fn resolve(&self, optional: bool, game: &Game, st: &mut State) -> StepResult {
        let destination_key = self.destination_key;
        let actor = st.hero_entity(self.unit);
        let action_range = if self.range_stat {
            rules::computed_stat(game, st, actor, Stat::Movement, self.range)
        } else {
            self.range
        };
        let range = effective_range(game, st, actor, action_range);
        // A aura de movimento (`get_movement_aura`) de uma carta ativa do herói: o movimento
        // atravessa obstáculos.
        let pass_through = self.pass_through
            || rules::active_aura_cards(game, st, self.unit)
                .iter()
                .any(|c| game.effect(*c).is_some_and(|e| e.moves_through_obstacles));
        // MOVEMENT_AURA_ZONE (Trailblazer): medida no começo do movimento, em quem está no
        // escopo e não ignora o efeito por imunidade.
        let pass_through = pass_through
            || (active::has_type(st, active::EffectType::MovementAuraZone)
                && movement_aura_zone_grants_slow(game, st, actor));
        let base = Base {
            optional,
            ..Default::default()
        };
        let mv = Frame {
            base: base.clone(),
            step: Step::MoveUnit(MoveUnit {
                unit: UnitRef::Id(actor),
                destination_key,
                range,
                is_movement_action: true,
                pass_through,
                force_straight_line: self.force_straight_line,
                ..Default::default()
            }),
        };
        if st.ctx.get(destination_key).is_some_and(Val::truthy) {
            return StepResult::then(vec![mv]);
        }
        let mut filters = vec![
            Filter::Obstacle {
                is_obstacle: false,
                exclude: Some(actor),
                exclude_key: None,
            },
            Filter::MovementPath {
                range,
                unit: UnitRef::Id(actor),
                pass_through,
            },
        ];
        if self.force_straight_line {
            filters.push(Filter::InStraightLine {
                origin: Some(actor),
            });
            filters.push(Filter::StraightLinePath {
                origin: Some(actor),
                origin_key: None,
                pass_through,
            });
        }
        if self.force_full_distance {
            filters.push(Filter::range(Some(range), Some(range)));
        }
        StepResult::then(vec![
            Frame {
                base,
                step: Step::Select(Box::new(SelectStep::hex(
                    Prompt::with("Select Movement Destination (Range {})", &[V::Int(range)]),
                    destination_key,
                    filters,
                ))),
            },
            mv,
        ])
    }
}

/// Algum MOVEMENT_AURA_ZONE ativo que dá `grants_pass_through_obstacles` cobre `actor`?
/// A conta fica fora do `resolve` (`#[inline(never)]`): quase nunca há uma aura destas.
#[inline(never)]
fn movement_aura_zone_grants_slow(game: &Game, st: &State, actor: EntityId) -> bool {
    let Some(at) = st.pos[actor as usize] else {
        return false;
    };
    st.active_effects.iter().any(|e| {
        e.effect_type == active::EffectType::MovementAuraZone
            && e.grants_pass_through_obstacles
            && active::is_effect_active(e, st)
            && active::is_in_scope(game, st, e, actor, at)
            && !active::unit_ignores_effect_due_to_immunity(game, st, e, actor)
    })
}

/// `MoveSequenceStep._get_effective_range`: o teto de MOVEMENT_ZONE (é sempre ação de movimento).
fn effective_range(game: &Game, st: &State, unit: EntityId, range: i32) -> i32 {
    let Some(loc) = st.pos[unit as usize] else {
        return range;
    };
    let mut max_range = range;
    for e in &st.active_effects {
        if e.effect_type != crate::engine::active::EffectType::MovementZone
            || !crate::engine::active::is_effect_active(e, st)
        {
            continue;
        }
        if !crate::engine::active::is_in_scope(game, st, e, unit, loc)
            || crate::engine::active::unit_ignores_effect_due_to_immunity(game, st, e, unit)
        {
            continue;
        }
        if let Some(m) = e.max_value {
            max_range = max_range.min(m);
        }
    }
    max_range
}

fn mines_on_board(st: &State) -> bool {
    st.entities.iter().zip(&st.pos).any(|(e, p)| {
        p.is_some()
            && matches!(
                e.kind,
                EntityKind::Token(TokenType::MineBlast | TokenType::MineDud)
            )
    })
}

/// A casa de destino guardada no contexto (o Python guarda `Hex` ou o dicionário dele).
pub(crate) fn ctx_hex(st: &State, k: Key) -> Option<crate::domain::board::Hex> {
    match st.ctx.get(k) {
        Some(Val::Hex(h)) => Some(*h),
        Some(v) if v.truthy() => not_ported!("chave {k} com {v:?} no lugar de casa"),
        _ => None,
    }
}

/// Quem desloca: `current_actor_id`; sem ele o Python passa "system", que não é entidade.
fn displacing_actor(st: &State) -> EntityId {
    st.current_actor
        .unwrap_or_else(|| not_ported!("deslocamento sem quem age (\"system\")"))
}

/// `MoveUnitStep` (`steps/movement.py`). Os padrões são os do Python.
#[derive(Clone, Debug)]
pub struct MoveUnit {
    pub unit: UnitRef,
    pub destination_key: Key,
    /// `target_hex_arg`: tem precedência sobre `destination_key`.
    pub target_hex: Option<crate::domain::board::Hex>,
    pub range: i32,
    pub is_movement_action: bool,
    pub pass_through: bool,
    pub force_straight_line: bool,
    /// `crossed_obstacles_output_key`: guarda a lista das casas por onde passou (sem a de
    /// chegada) que eram obstáculo, quando o movimento é em linha reta; vazia nos outros.
    pub crossed_obstacles_key: Option<Key>,
    /// `success_output_key`: `true` se o movimento aconteceu; a chave é tirada antes de cada
    /// tentativa (também quando o passo é pulado: `Step::on_skip`).
    pub success_key: Option<Key>,
}

impl Default for MoveUnit {
    fn default() -> MoveUnit {
        MoveUnit {
            unit: UnitRef::Actor,
            destination_key: Key::TargetHex,
            target_hex: None,
            range: 1,
            is_movement_action: false,
            pass_through: false,
            force_straight_line: false,
            crossed_obstacles_key: None,
            success_key: None,
        }
    }
}

impl MoveUnit {
    pub fn resolve(&self, base: &Base, game: &Game, st: &mut State) -> StepResult {
        if let Some(k) = self.success_key {
            st.ctx.remove(k);
        }
        let Some(unit) = self.unit.resolve(st) else {
            return StepResult::done();
        };
        let Some(dest) = self
            .target_hex
            .or_else(|| ctx_hex(st, self.destination_key))
        else {
            return StepResult::done();
        };
        let Some(start) = st.pos[unit as usize] else {
            return StepResult::done();
        };
        let Some(end) = game.board.tile_at(dest) else {
            not_ported!("MoveUnitStep para fora do tabuleiro")
        };
        // `can_be_moved` e `can_move`. A distância de MOVEMENT_ZONE é a da topologia; sem
        // topologia, a geométrica (com topologia o caminho já para).
        let actor = st.current_actor.unwrap_or(unit);
        let distance = game.board.tile(start).hex.distance(dest) as i32;
        if !rules::can_be_displaced(game, st, unit, actor, DisplacementType::Move)
            || !rules::can_move(game, st, unit, distance, self.is_movement_action)
        {
            return StepResult::abort_if(!base.optional);
        }
        let mut valid = if start == end {
            self.range >= 0
        } else {
            rules::validate_movement_path(game, st, start, end, self.range, self.pass_through)
        };
        if valid && self.force_straight_line {
            valid = [
                Filter::InStraightLine { origin: Some(unit) },
                Filter::StraightLinePath {
                    origin: Some(unit),
                    origin_key: None,
                    pass_through: self.pass_through,
                },
            ]
            .iter()
            .all(|f| f.bind(game, st).check(game, st, Cand::Tile(end)));
        }
        if !valid {
            return StepResult::done();
        }
        if mines_on_board(st) {
            not_ported!("MoveUnitStep com minas no tabuleiro");
        }
        if let Some(k) = self.crossed_obstacles_key {
            let crossed = if self.force_straight_line {
                let between = game.board.tile(start).hex.line_to(dest).unwrap_or_default();
                let between = &between[..between.len().saturating_sub(1)];
                between
                    .iter()
                    .filter(|h| {
                        game.board
                            .tile_at(**h)
                            .is_some_and(|t| rules::is_obstacle_for_actor(game, st, t, Some(actor)))
                    })
                    .map(|h| Val::Hex(*h))
                    .collect()
            } else {
                Vec::new()
            };
            st.ctx.set(k, Val::List(crossed));
        }
        st.place(unit, end);
        if let Some(k) = self.success_key {
            st.ctx.set(k, Val::Bool(true));
        }
        let (from, range) = (game.board.tile(start).hex, self.range);
        st.emit(|| {
            GameEvent::new(EventType::UnitMoved)
                .actor(unit)
                .from(from)
                .to(dest)
                .meta("range", range)
        });
        StepResult::done()
    }
}

/// `MoveTowardTargetStep` (`steps/movement.py`): puxa a unidade em linha reta para a casa de
/// `target_hex_key` até ficar ao lado dela (a casa mais perto do alvo não é o alvo). Sem linha
/// reta, ou já ao lado, não faz nada. As seleções da carta é que checam o caminho livre.
pub fn move_toward_target(
    target_hex_key: Key,
    unit: UnitRef,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(mover) = unit.resolve(st) else {
        return StepResult::done();
    };
    let (Some(from), Some(target)) = (st.pos[mover as usize], ctx_hex(st, target_hex_key)) else {
        return StepResult::done();
    };
    let origin = game.board.tile(from).hex;
    // Fora de linha reta, `line_to` falha: nada acontece. A linha vai da origem (fora) ao alvo.
    let Some(path) = origin.line_to(target) else {
        return StepResult::done();
    };
    if active::topology_active(st) {
        not_ported!("MoveTowardTargetStep com topologia");
    }
    if path.len() < 2 {
        return StepResult::done();
    }
    let dest = path[path.len() - 2];
    st.ctx.set(Key::TowardDest, Val::Hex(dest));
    StepResult::then(vec![
        MoveUnit {
            unit: UnitRef::Id(mover),
            destination_key: Key::TowardDest,
            range: origin.distance(dest) as i32,
            force_straight_line: true,
            ..Default::default()
        }
        .into(),
    ])
}

/// `PushUnitStep` (`steps/movement.py`), sem `source_hex`.
#[allow(clippy::too_many_arguments)]
pub fn push_unit(
    target_key: Key,
    distance_key: Option<Key>,
    distance: i32,
    collision_key: Option<Key>,
    source_key: Option<Key>,
    ignore_obstacles: bool,
    optional: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(target) = st.ctx.entity(target_key) else {
        return StepResult::done();
    };
    let distance = match distance_key.and_then(|k| st.ctx.some(k)) {
        Some(Val::Int(n)) => *n as i32,
        Some(v) => not_ported!("distância de empurrão {v:?}"),
        None => distance,
    };
    let Some(target_loc) = st.pos[target as usize] else {
        return StepResult::done();
    };
    let source = source_key
        .and_then(|k| st.ctx.entity(k))
        .and_then(|s| st.pos[s as usize]);
    let Some(src) = source.or_else(|| st.current_actor.and_then(|a| st.pos[a as usize])) else {
        return StepResult::done();
    };
    if src == target_loc {
        return StepResult::done();
    }
    if !rules::can_be_displaced(
        game,
        st,
        target,
        displacing_actor(st),
        DisplacementType::Push,
    ) {
        return StepResult::abort_if(!optional);
    }
    let hex = |t: crate::domain::board::TileId| game.board.tile(t).hex;
    let Some(dir) = hex(src).direction_to(hex(target_loc)) else {
        return StepResult::done();
    };
    if mines_on_board(st) {
        not_ported!("PushUnitStep com minas no tabuleiro");
    }
    if active::topology_active(st) {
        not_ported!("PushUnitStep com topologia");
    }
    let blocked = |t| rules::is_obstacle_for_actor(game, st, t, st.current_actor.or(Some(target)));
    // `end`: a última casa livre do caminho, onde a unidade para (com `ignore_obstacles`, os
    // obstáculos do fim do caminho saem dele). `was_stopped_by_obstacle`: parou na borda, num
    // obstáculo, ou voltou de obstáculos no fim.
    let (mut path_end, mut end, mut pushed, mut collision) = (target_loc, target_loc, 0, false);
    for step in 1..=distance {
        let Some(next) = game.board.tile_at(hex(path_end).neighbor(dir)) else {
            collision = true;
            break;
        };
        if !blocked(next) {
            end = next;
            pushed = step;
        } else if !ignore_obstacles {
            collision = true;
            break;
        }
        path_end = next;
    }
    collision |= end != path_end;
    if end != target_loc {
        st.place(target, end);
    }
    if let Some(k) = collision_key {
        st.ctx.set(k, Val::Bool(collision));
    }
    st.ctx.set(Key::PushVictimId, Val::Entity(target));
    let is_token = matches!(st.entities[target as usize].kind, EntityKind::Token(_));
    let mut steps = Vec::new();
    if !is_token {
        steps.push(
            Step::CheckPassiveAbilities {
                trigger: Trigger::AfterPush,
                hero: None,
            }
            .into(),
        );
    }
    let actor = st.current_actor;
    st.emit(|| {
        GameEvent::new(if is_token {
            EventType::TokenPushed
        } else {
            EventType::UnitPushed
        })
        .actor(actor)
        .target(target)
        .from(hex(target_loc))
        .to(hex(end))
        .meta("distance", pushed)
        .meta("collision", collision)
    });
    StepResult::then(steps)
}

/// `ResolvePreActionMovementStep` (`steps/movement.py`): com um PRE_ACTION_MOVEMENT ativo do
/// herói (Focus, Discipline, Mastery da Misa), ele pode mover antes da ação.
pub fn resolve_pre_action_movement(hero: HeroRef, st: &mut State) -> StepResult {
    let Some(unit) = hero.resolve(st).map(|h| st.hero_entity(h)) else {
        return StepResult::done();
    };
    let effect = st.active_effects.iter().find(|e| {
        e.effect_type == active::EffectType::PreActionMovement
            && e.source == unit
            && e.is_active
            && active::is_effect_active(e, st)
    });
    let Some(effect) = effect else {
        return StepResult::done();
    };
    // `effect.max_value or 1`.
    let range = effect.max_value.filter(|m| *m != 0).unwrap_or(1);
    let prompt = if range > 1 {
        "Pre-action movement (up to {} spaces)"
    } else {
        "Pre-action movement (up to {} space)"
    };
    let select = SelectStep::hex(
        Prompt::with(prompt, &[V::Int(range)]),
        Key::PreActionMoveHex,
        vec![
            Filter::Obstacle {
                is_obstacle: false,
                exclude: Some(unit),
                exclude_key: None,
            },
            Filter::MovementPath {
                range,
                unit: UnitRef::Id(unit),
                pass_through: false,
            },
        ],
    );
    let optional = |step: Step| Frame {
        base: Base {
            optional: true,
            ..Default::default()
        },
        step,
    };
    StepResult::then(vec![
        optional(select.into()),
        optional(Step::MoveUnit(MoveUnit {
            unit: UnitRef::Id(unit),
            destination_key: Key::PreActionMoveHex,
            range,
            ..Default::default()
        })),
    ])
}

/// `SwapUnitsStep` (`steps/movement.py`): a segunda unidade vem sempre do contexto.
pub fn swap_units(
    unit_a: UnitRef,
    unit_b_key: Key,
    optional: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let (Some(unit_a), Some(b)) = (unit_a.given(st), st.ctx.entity(unit_b_key)) else {
        return StepResult::done();
    };
    let (Some(loc_a), Some(loc_b)) = (st.pos[unit_a as usize], st.pos[b as usize]) else {
        return StepResult::done();
    };
    let actor = displacing_actor(st);
    if !rules::can_be_displaced(game, st, unit_a, actor, DisplacementType::Swap)
        || !rules::can_be_displaced(game, st, b, actor, DisplacementType::Swap)
    {
        return StepResult::abort_if(!optional);
    }
    st.remove(unit_a);
    st.remove(b);
    st.place(unit_a, loc_b);
    st.place(b, loc_a);
    st.emit(|| {
        GameEvent::new(EventType::UnitsSwapped)
            .actor(unit_a)
            .target(b)
            .from(game.board.tile(loc_a).hex)
            .to(game.board.tile(loc_b).hex)
    });
    StepResult::done()
}

/// `CoDirectionalDragStep`: o destino do parceiro é o dele mais o vetor da âncora. Quem está no
/// caminho da âncora anda primeiro, para abrir passagem. A casa da âncora já foi validada pelo
/// `CoMoverValidHex` da seleção.
pub fn co_directional_drag(
    keys: [Key; 4],
    ignore_path_obstacles: bool,
    anchor_is_token: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let [anchor_key, partner_key, anchor_dest_key, partner_dest_key] = keys;
    let (Some(a), Some(p), Some(dest)) = (
        st.ctx.entity(anchor_key),
        st.ctx.entity(partner_key),
        ctx_hex(st, anchor_dest_key),
    ) else {
        return StepResult::done();
    };
    let (Some(at), Some(pt)) = (st.pos[a as usize], st.pos[p as usize]) else {
        return StepResult::done();
    };
    let (ah, ph) = (game.board.tile(at).hex, game.board.tile(pt).hex);
    let partner_dest = crate::domain::board::Hex::new(
        ph.q.wrapping_add(dest.q.wrapping_sub(ah.q)),
        ph.r.wrapping_add(dest.r.wrapping_sub(ah.r)),
    );
    let range = ah.distance(dest) as i32;
    st.ctx.set(partner_dest_key, Val::Hex(partner_dest));
    let unit_move = |unit: Key, destination_key: Key| -> Frame {
        MoveUnit {
            unit: UnitRef::Key(unit),
            destination_key,
            range,
            pass_through: ignore_path_obstacles,
            force_straight_line: true,
            ..Default::default()
        }
        .into()
    };
    let anchor_move = if anchor_is_token {
        crate::engine::steps::markers::MoveToken {
            pass_through: ignore_path_obstacles,
            force_straight_line: true,
            ..crate::engine::steps::markers::MoveToken::new(anchor_key, anchor_dest_key, range)
        }
        .into()
    } else {
        unit_move(anchor_key, anchor_dest_key)
    };
    let partner_move = unit_move(partner_key, partner_dest_key);
    let partner_first = ah.line_to(dest).is_some_and(|line| line.contains(&ph));
    StepResult::then(if partner_first {
        vec![partner_move, anchor_move]
    } else {
        vec![anchor_move, partner_move]
    })
}

/// `move_restrictions` (`steps/movement.py`): o que o movimento dos `steps` restringe, para uma
/// repetição da ação manter. O dicionário do Python vai como lista de pares [campo, verdadeiro].
pub fn move_restrictions(steps: &[Frame]) -> Val {
    let mut found: Vec<&'static str> = Vec::new();
    for f in steps {
        if let Step::MoveSequence(m) = &f.step {
            for (name, on) in [
                ("force_straight_line", m.force_straight_line),
                ("force_full_distance", m.force_full_distance),
            ] {
                if on && !found.contains(&name) {
                    found.push(name);
                }
            }
        }
    }
    Val::List(
        found
            .into_iter()
            .map(|n| Val::List(vec![Val::Str(n), Val::Bool(true)]))
            .collect(),
    )
}
