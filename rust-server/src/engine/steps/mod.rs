//! Os passos. Cada variante de `Step` é uma classe `*Step` do Python, com o mesmo nome e os
//! mesmos campos; o comentário de cada uma aponta o arquivo da referência.

use crate::data::{Action, CardState, Color, Stat, Trigger};
use crate::domain::state::{CardId, EntityId, Game, State};
use crate::domain::wire::{EventType, GameEvent, Prompt, V};
use crate::effects;
use crate::engine::context::{Key, Val};
use crate::engine::filters::{Cand, Filter};
use crate::engine::rules;
use crate::engine::steps::movement::{MoveSequence, MoveUnit};
use crate::engine::{
    Base, CardRef, Choice, Frame, HeroRef, OptionInfo, Player, ReqKind, Request, Sel, StepResult,
    UnitRef,
};
use crate::not_ported;

pub mod cards;
pub mod markers;
pub mod movement;
pub mod passives;
pub mod selection;
pub mod utility;

pub use selection::{CardContainer, SelectStep, TargetType};

#[derive(Clone, Debug)]
pub enum Step {
    // steps/selection.py
    ResolveTieBreaker {
        tied: Vec<u8>,
    },
    // steps/cards.py
    ResolveCard {
        hero: u8,
    },
    ResolveCardText {
        card: CardId,
        hero: u8,
    },
    ResolvePreActionDiscard {
        hero: HeroRef,
        abort_on_defeat: bool,
    },
    /// `DiscardCardStep`: a carta e o herói fixos ou vindos do contexto.
    DiscardCard {
        card: CardRef,
        hero: HeroRef,
    },
    // steps/reactions.py
    ConfirmResolution {
        hero: u8,
    },
    // steps/phases.py
    FinalizeHeroTurn {
        hero: u8,
    },
    FindNextActor,
    /// `AdvanceTurnStep`: o fim do turno adiado pelos passos de encerramento.
    AdvanceTurn {
        expire: Vec<u16>,
    },
    // steps/combat.py
    RespawnHero {
        hero: u8,
    },
    ReturnMinionToZone {
        processed: Vec<EntityId>,
    },
    CheckLanePush,
    AttackSequence(Box<crate::engine::combat::AttackSequence>),
    ResolveCombat {
        damage: i32,
        target_key: Key,
    },
    DefeatUnit {
        /// `victim_id`/`victim_key`: sem vítima na chave, nada acontece (não cai em quem age).
        victim: UnitRef,
        killer: Option<EntityId>,
        /// `assist_multiplier`: multiplica as moedas de assistência (o padrão do Python é 1).
        assist_multiplier: u8,
    },
    CheckTargetDefeated {
        target_key: Key,
        output_key: Key,
        by_actor: bool,
    },
    RemoveUnit {
        /// `unit_id`/`unit_key`: sem unidade na chave, nada acontece.
        unit: UnitRef,
    },
    TriggerGameOver {
        winner: crate::domain::board::Team,
        condition: crate::engine::combat::Victory,
    },
    // steps/reactions.py
    ReactionWindow {
        target_key: Key,
    },
    ResolveDefenseText,
    ResolveOnBlockEffect,
    // steps/phases.py (2)
    RestoreActionType,
    // steps/effects.py
    /// `FinishedExpiringEffectStep`: marca o fim dos passos de encerramento de um efeito.
    FinishedExpiringEffect,
    // steps/utility.py
    CountAdjacentEnemies {
        output_key: Key,
        multiplier: i32,
        subtract: i32,
    },
    FlipTieBreakerCoin,
    LogMessage,
    SetContextFlag {
        key: Key,
        value: Val,
    },
    SetActor {
        actor: UnitRef,
        save_key: Option<Key>,
    },
    // steps/effects.py
    CheckPassiveAbilities {
        trigger: Trigger,
        hero: Option<u8>,
    },
    // steps/pieces.py
    ChooseActingPiece {
        hero: u8,
    },
    // steps/selection.py
    Select(Box<SelectStep>),
    // steps/movement.py
    ResolvePreActionMovement {
        hero: HeroRef,
    },
    MoveSequence(MoveSequence),
    MoveUnit(MoveUnit),
    FastTravelSequence {
        unit: u8,
        card: CardId,
    },
    FastTravelUnit {
        unit: EntityId,
        destination_key: Key,
    },
    /// As ações de limpar (`_clear_steps`).
    Clear {
        hero: u8,
    },
    // Passos dos efeitos de carta (`steps/utility.rs`, `steps/movement.rs`, `steps/cards.rs`).
    // steps/utility.py
    RecordHex {
        /// `unit_id`/`unit_key`: sem unidade na chave, nada é guardado.
        unit: UnitRef,
        output_key: Key,
    },
    CheckAdjacency {
        unit_a: EntityId,
        unit_b_key: Key,
        output_key: Key,
    },
    CheckContextCondition {
        input_key: Key,
        operator: crate::engine::steps::utility::Comparison,
        threshold: i64,
        output_key: Key,
    },
    CheckHeroDefeatedThisRound {
        output_key: Key,
    },
    MayRepeatOnce(Box<crate::engine::steps::utility::MayRepeat>),
    Count(Box<utility::CountStep>),
    CollectUnits(Box<utility::CountStep>),
    ForEach(Box<utility::ForEach>),
    CheckUnitType {
        /// `unit_id`/`unit_key`: sem unidade na chave, o resultado é `False`.
        unit: UnitRef,
        expected: crate::engine::filters::UnitKind,
        output_key: Key,
    },
    CheckUnitFilters {
        unit_key: Key,
        filters: Vec<Filter>,
        output_key: Key,
    },
    CheckDistance {
        unit_a: UnitRef,
        unit_b: UnitRef,
        operator: utility::Comparison,
        threshold: i32,
        output_key: Key,
    },
    ComputeHex {
        /// `None`: quem age.
        origin_key: Option<Key>,
        target_key: Key,
        scale: i32,
        output_key: Key,
    },
    AddContextValue {
        key: Key,
        amount: i64,
    },
    CombineBooleanContext {
        key_a: Key,
        key_b: Key,
        output_key: Key,
        /// `operation="AND"`; falso é `"OR"`.
        and: bool,
    },
    RecordTarget {
        input_key: Key,
        output_list_key: Key,
    },
    // steps/selection.py
    MultiSelect(Box<selection::MultiSelect>),
    // steps/movement.py
    PushUnit {
        target_key: Key,
        distance_key: Option<Key>,
        distance: i32,
        /// `collision_output_key`: grava aqui se o empurrão parou num obstáculo ou na borda.
        collision_key: Option<Key>,
        /// `source_key`: de onde parte o empurrão (uma ficha, por exemplo); sem a chave ou sem
        /// valor nela, de quem age.
        source_key: Option<Key>,
        /// `ignore_obstacles`: atravessa obstáculos e para na última casa livre.
        ignore_obstacles: bool,
    },
    SwapUnits {
        /// `unit_a_id`/`unit_a_key`: sem unidade na chave, nada acontece.
        unit_a: UnitRef,
        unit_b_key: Key,
    },
    // steps/cards.py
    ForceDiscard {
        victim_key: Key,
    },
    ForceDiscardOrDefeat {
        victim_key: Key,
    },
    CountCards {
        /// `hero_id`/`hero_key`: sem eles (ou sem valor na chave), quem age.
        hero: UnitRef,
        card_container: CardContainer,
        output_key: Key,
    },
    GainCoins {
        hero_key: Key,
        amount: u8,
    },
    // steps/effects.py
    OfferPassive(crate::engine::steps::passives::OfferPassive),
    MarkPassiveUsed {
        card: CardId,
    },
    // steps/effects.py
    CreateEffect(Box<crate::engine::active::CreateEffectStep>),
    // steps/combat.py
    CheckMinionProtection {
        minion: EntityId,
        killer: Option<EntityId>,
        tried: Vec<u16>,
    },
    // steps/cards.py (sem `retrieve_all_discarded`)
    RetrieveCard {
        card_key: Key,
        /// `hero_key`: de quem é a carta; sem a chave, de quem age.
        hero_key: Option<Key>,
    },
    /// `PerformPrimaryActionStep` (`steps/cards.py`): a ação primária de outra carta, aninhada.
    PerformPrimaryAction {
        card_key: Key,
        /// `hero_id`: sem ele, quem age.
        hero: Option<u8>,
        exclude_target_key: Option<Key>,
    },
    /// `ForceDefenseCardMovementStep` (`steps/movement.py`): quem defendeu (a chave, ou o
    /// `defender_id` do contexto) faz, se puder, a ação de movimento da carta com que defendeu,
    /// em linha reta e a distância toda.
    ForceDefenseCardMovement {
        defender_key: Key,
    },
    /// `RestoreActionContextStep` (`steps/phases.py`).
    RestoreActionContext {
        other_hero_action: bool,
    },
    /// `PlaceMarkerStep` (`steps/markers.py`).
    PlaceMarker {
        marker: crate::domain::state::MarkerType,
        target_key: Key,
        value: i8,
    },
    /// `RemoveMarkerStep` (`steps/markers.py`).
    RemoveMarker {
        marker: crate::domain::state::MarkerType,
    },
    /// `CoDirectionalDragStep` (`steps/movement.py`): a âncora vai à casa escolhida e o parceiro
    /// anda o mesmo vetor. As chaves: âncora, parceiro, destino da âncora, destino do parceiro.
    CoDirectionalDrag {
        keys: [Key; 4],
        ignore_path_obstacles: bool,
        anchor_is_token: bool,
    },
    // Fim da rodada (`src/engine/end_phase.rs`): steps/phases.py, steps/combat.py, steps/selection.py,
    // steps/cards.py, steps/movement.py
    EndPhase,
    MinionBattle,
    ChooseMinionRemoval {
        losing_team: crate::domain::board::Team,
        remaining_to_remove: u8,
        zone: crate::domain::board::ZoneId,
    },
    LanePush {
        lane: u8,
        losing_team: crate::domain::board::Team,
        target_zone: Option<crate::domain::board::ZoneId>,
        skip_wave_counter: bool,
    },
    EndPhaseCleanup,
    ResolveUpgrades,
    RoundReset,
    ResolveDisplacement {
        displacements: Vec<(EntityId, crate::domain::board::Hex)>,
    },
    PlaceUnit {
        unit: UnitRef,
        destination_key: Key,
        target_hex: Option<crate::domain::board::Hex>,
    },
    // steps/markers.py
    PlaceToken(markers::PlaceToken),
    PlaceTokenTrail(markers::PlaceTokenTrail),
    RemoveToken {
        /// `token_id`/`token_key`: sem ficha na chave, nada acontece.
        token: UnitRef,
    },
    MoveToken(markers::MoveToken),
}

impl From<markers::PlaceToken> for Step {
    fn from(p: markers::PlaceToken) -> Step {
        Step::PlaceToken(p)
    }
}

impl From<markers::PlaceTokenTrail> for Step {
    fn from(p: markers::PlaceTokenTrail) -> Step {
        Step::PlaceTokenTrail(p)
    }
}

impl From<markers::MoveToken> for Step {
    fn from(m: markers::MoveToken) -> Step {
        Step::MoveToken(m)
    }
}

impl From<SelectStep> for Step {
    fn from(s: SelectStep) -> Step {
        Step::Select(Box::new(s))
    }
}

impl From<crate::engine::combat::AttackSequence> for Step {
    fn from(a: crate::engine::combat::AttackSequence) -> Step {
        Step::AttackSequence(Box::new(a))
    }
}

impl From<MoveSequence> for Step {
    fn from(m: MoveSequence) -> Step {
        Step::MoveSequence(m)
    }
}

impl From<MoveUnit> for Step {
    fn from(m: MoveUnit) -> Step {
        Step::MoveUnit(m)
    }
}

impl From<crate::engine::steps::utility::MayRepeat> for Step {
    fn from(m: crate::engine::steps::utility::MayRepeat) -> Step {
        Step::MayRepeatOnce(Box::new(m))
    }
}

impl From<crate::engine::active::CreateEffectStep> for Step {
    fn from(c: crate::engine::active::CreateEffectStep) -> Step {
        Step::CreateEffect(Box::new(c))
    }
}

impl From<utility::CountStep> for Step {
    fn from(c: utility::CountStep) -> Step {
        Step::Count(Box::new(c))
    }
}

impl From<utility::ForEach> for Step {
    fn from(f: utility::ForEach) -> Step {
        Step::ForEach(Box::new(f))
    }
}

impl From<selection::MultiSelect> for Step {
    fn from(m: selection::MultiSelect) -> Step {
        Step::MultiSelect(Box::new(m))
    }
}

impl Step {
    /// `DefeatUnitStep(victim_id=..., killer_id=...)`, com os padrões do Python.
    pub fn defeat(victim: EntityId, killer: Option<EntityId>) -> Step {
        Step::DefeatUnit {
            victim: UnitRef::Id(victim),
            killer,
            assist_multiplier: 1,
        }
    }

    /// O que o passo grava quando `active_if` ou `skip_if` o pulam (o `should_skip` do Python):
    /// a contagem 0, a lista vazia, e o `MoveUnit` tira a marca de sucesso. O resto não faz nada.
    pub fn on_skip(&self, st: &mut State) {
        match self {
            Step::Count(c) => st.ctx.set(c.output_key, Val::Int(0)),
            Step::CollectUnits(c) => st.ctx.set(c.output_key, Val::List(Vec::new())),
            Step::MultiSelect(m) => st.ctx.set(m.output_key, Val::List(Vec::new())),
            Step::MoveUnit(m) => {
                if let Some(k) = m.success_key {
                    st.ctx.remove(k);
                }
            }
            _ => {}
        }
    }

    /// Fronteira onde o aborto de uma ação para (`_clear_to_finalize`).
    pub fn is_abort_boundary(&self) -> bool {
        matches!(
            self,
            Step::ConfirmResolution { .. }
                | Step::FinalizeHeroTurn { .. }
                | Step::FinishedExpiringEffect
        )
    }

    pub fn resolve(&mut self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        match self {
            Step::ResolveTieBreaker { tied } => resolve_tie_breaker(tied, base, game, st),
            Step::ResolveCard { hero } => resolve_card(*hero, base, game, st),
            Step::ResolveCardText { card, hero } => resolve_card_text(*card, *hero, game, st),
            Step::ResolvePreActionDiscard {
                hero,
                abort_on_defeat,
            } => {
                let Some(h) = hero.resolve(st) else {
                    return StepResult::done();
                };
                if !st.has_board_presence(h) {
                    return StepResult::abort_if(*abort_on_defeat);
                }
                if crate::engine::active::has_type(
                    st,
                    crate::engine::active::EffectType::PreActionDiscard,
                ) {
                    not_ported!("ResolvePreActionDiscardStep com PRE_ACTION_DISCARD");
                }
                StepResult::done()
            }
            Step::DiscardCard { card, hero } => match (card.resolve(st), hero.resolve(st)) {
                (Some(c), Some(h)) => crate::engine::combat::discard_card(c, h, st),
                _ => StepResult::done(),
            },
            Step::AttackSequence(a) => a.resolve(base, game, st),
            Step::ResolveCombat { damage, target_key } => {
                crate::engine::combat::resolve_combat(*damage, *target_key, game, st)
            }
            Step::DefeatUnit {
                victim,
                killer,
                assist_multiplier,
            } => match victim.given(st) {
                Some(victim) => crate::engine::combat::defeat_unit(
                    victim,
                    *killer,
                    *assist_multiplier,
                    game,
                    st,
                ),
                None => StepResult::done(),
            },
            Step::CheckTargetDefeated {
                target_key,
                output_key,
                by_actor,
            } => utility::check_target_defeated(*target_key, *output_key, *by_actor, st),
            Step::RemoveUnit { unit } => {
                let Some(unit) = unit.given(st) else {
                    return StepResult::done();
                };
                // O evento sai mesmo que a unidade já esteja fora do tabuleiro (sem casa).
                let from = st.pos[unit as usize];
                st.remove(unit);
                st.emit(|| {
                    GameEvent::new(EventType::UnitRemoved)
                        .target(unit)
                        .from(from.map(|t| game.board.tile(t).hex))
                });
                StepResult::done()
            }
            Step::TriggerGameOver { winner, condition } => {
                crate::engine::combat::trigger_game_over(*winner, *condition, st)
            }
            Step::ReactionWindow { target_key } => {
                crate::engine::combat::reaction_window(*target_key, base, game, st)
            }
            Step::ResolveDefenseText => crate::engine::combat::resolve_defense_text(game, st),
            Step::ResolveOnBlockEffect => crate::engine::combat::resolve_on_block(game, st),
            Step::RestoreActionType => {
                if let Some(Val::List(mut stack)) = st.ctx.remove(Key::ActionTypeStack) {
                    if let Some(prev) = stack.pop() {
                        st.ctx.set(Key::CurrentActionType, prev);
                    }
                    st.ctx.set(Key::ActionTypeStack, Val::List(stack));
                }
                StepResult::done()
            }
            Step::SetActor { actor, save_key } => {
                crate::engine::combat::set_actor(*actor, *save_key, st)
            }
            Step::ConfirmResolution { hero } => {
                if st.ctx.get(Key::RollbackFrozen).is_some_and(Val::truthy)
                    || st
                        .ctx
                        .get(Key::RollbackReanchorPending)
                        .is_some_and(Val::truthy)
                {
                    return StepResult::done();
                }
                if base.pending.take() == Some(Sel::Choice(Choice::Confirm)) {
                    return StepResult::done();
                }
                st.ask(Request::new(
                    ReqKind::ChooseAction,
                    Player::Hero(*hero),
                    "Confirm your action.",
                    vec![Sel::Choice(Choice::Confirm)],
                ))
            }
            Step::FinalizeHeroTurn { hero } => finalize_hero_turn(*hero, game, st),
            Step::AdvanceTurn { expire } => {
                crate::engine::phases::advance_turn(game, st, expire);
                StepResult::done()
            }
            Step::FinishedExpiringEffect => StepResult::done(),
            Step::FindNextActor => {
                crate::engine::phases::resolve_next_action(game, st);
                StepResult::done()
            }
            Step::RespawnHero { hero } => {
                crate::engine::end_phase::respawn_hero(*hero, base, game, st)
            }
            Step::ReturnMinionToZone { processed } => {
                crate::engine::end_phase::return_minion_to_zone(processed, base, game, st)
            }
            Step::CheckLanePush => crate::engine::end_phase::check_lane_push(game, st),
            Step::FlipTieBreakerCoin => {
                let team = st.tie_breaker.other();
                st.tie_breaker = team;
                // `coin_face`: a moeda a favor do azul mostra a face azul; do vermelho, a laranja.
                let face = match team {
                    crate::domain::board::Team::Blue => "BLUE",
                    crate::domain::board::Team::Red => "ORANGE",
                };
                st.emit(|| {
                    GameEvent::new(EventType::TieBreakerFlipped)
                        .meta("tie_breaker_team", team)
                        .meta("coin_face", face)
                });
                StepResult::done()
            }
            Step::LogMessage => StepResult::done(),
            Step::SetContextFlag { key, value } => {
                st.ctx.set(*key, value.clone());
                StepResult::done()
            }
            Step::CheckPassiveAbilities { trigger, hero } => {
                check_passive_abilities(*trigger, *hero, game, st)
            }
            Step::ChooseActingPiece { .. } => StepResult::done(), // só heróis de várias peças
            Step::ResolvePreActionMovement { hero } => {
                movement::resolve_pre_action_movement(*hero, st)
            }
            Step::Select(s) => s.resolve(base, game, st),
            Step::MoveSequence(m) => m.resolve(base.optional, game, st),
            Step::MoveUnit(m) => m.resolve(base, game, st),
            Step::FastTravelSequence { unit, .. } => {
                let actor = st.hero_entity(*unit);
                if !rules::can_fast_travel(game, st, actor) {
                    return StepResult::done();
                }
                let unit_step = Frame {
                    base: Base {
                        optional: true,
                        ..Default::default()
                    },
                    step: Step::FastTravelUnit {
                        unit: actor,
                        destination_key: Key::TargetHex,
                    },
                };
                if st.ctx.get(Key::TargetHex).is_some_and(Val::truthy) {
                    return StepResult::then(vec![unit_step]);
                }
                let select = SelectStep::hex(
                    "Select Fast Travel Destination",
                    Key::TargetHex,
                    vec![Filter::FastTravelDestination {
                        unit: Some(actor),
                        require_zone_change: false,
                    }],
                );
                StepResult::then(vec![
                    Frame {
                        base: Base {
                            optional: true,
                            ..Default::default()
                        },
                        step: Step::Select(Box::new(select)),
                    },
                    unit_step,
                ])
            }
            Step::FastTravelUnit {
                unit,
                destination_key,
            } => {
                let Some(Val::Hex(dest)) = st.ctx.get(*destination_key).cloned() else {
                    return StepResult::done();
                };
                let Some(t) = game.board.tile_at(dest) else {
                    return StepResult::done();
                };
                let bound = Filter::FastTravelDestination {
                    unit: Some(*unit),
                    require_zone_change: false,
                }
                .bind(game, st);
                if !bound.check(game, st, Cand::Tile(t)) {
                    return StepResult::abort_if(!base.optional);
                }
                let (unit, from) = (*unit, st.pos[*unit as usize]);
                st.place(unit, t);
                // O frontend anima a viagem rápida pelo UNIT_PLACED.
                st.emit(|| {
                    GameEvent::new(EventType::UnitPlaced)
                        .actor(unit)
                        .from(from.map(|f| game.board.tile(f).hex))
                        .to(dest)
                });
                StepResult::done()
            }
            Step::Clear { hero } => crate::engine::steps::cards::clear(*hero, game, st),
            Step::RecordHex { unit, output_key } => {
                utility::record_hex(*unit, *output_key, game, st)
            }
            Step::CheckAdjacency {
                unit_a,
                unit_b_key,
                output_key,
            } => crate::engine::steps::utility::check_adjacency(
                *unit_a,
                *unit_b_key,
                *output_key,
                game,
                st,
            ),
            Step::CheckContextCondition {
                input_key,
                operator,
                threshold,
                output_key,
            } => crate::engine::steps::utility::check_context_condition(
                *input_key,
                *operator,
                *threshold,
                *output_key,
                st,
            ),
            Step::CheckHeroDefeatedThisRound { output_key } => {
                let v = if st.heroes_defeated_this_round.is_empty() {
                    Val::None
                } else {
                    Val::Bool(true)
                };
                st.ctx.set(*output_key, v);
                StepResult::done()
            }
            Step::MayRepeatOnce(m) => m.resolve(base, game, st),
            Step::Count(c) => c.count(game, st),
            Step::CountAdjacentEnemies {
                output_key,
                multiplier,
                subtract,
            } => utility::count_adjacent_enemies(*output_key, *multiplier, *subtract, game, st),
            Step::CollectUnits(c) => c.collect_units(game, st),
            Step::ForEach(f) => f.resolve(st),
            Step::CheckUnitType {
                unit,
                expected,
                output_key,
            } => utility::check_unit_type(*unit, *expected, *output_key, st),
            Step::CheckUnitFilters {
                unit_key,
                filters,
                output_key,
            } => utility::check_unit_filters(*unit_key, filters, *output_key, game, st),
            Step::CheckDistance {
                unit_a,
                unit_b,
                operator,
                threshold,
                output_key,
            } => utility::check_distance(
                (*unit_a, *unit_b),
                *operator,
                *threshold,
                *output_key,
                game,
                st,
            ),
            Step::ComputeHex {
                origin_key,
                target_key,
                scale,
                output_key,
            } => utility::compute_hex(*origin_key, *target_key, *scale, *output_key, game, st),
            Step::AddContextValue { key, amount } => utility::add_context_value(*key, *amount, st),
            Step::CombineBooleanContext {
                key_a,
                key_b,
                output_key,
                and,
            } => utility::combine_boolean_context((*key_a, *key_b), *output_key, *and, st),
            Step::RecordTarget {
                input_key,
                output_list_key,
            } => utility::record_target(*input_key, *output_list_key, st),
            Step::MultiSelect(m) => m.resolve(base, game, st),
            Step::PushUnit {
                target_key,
                distance_key,
                distance,
                collision_key,
                source_key,
                ignore_obstacles,
            } => crate::engine::steps::movement::push_unit(
                *target_key,
                *distance_key,
                *distance,
                *collision_key,
                *source_key,
                *ignore_obstacles,
                base.optional,
                game,
                st,
            ),
            Step::SwapUnits { unit_a, unit_b_key } => crate::engine::steps::movement::swap_units(
                *unit_a,
                *unit_b_key,
                base.optional,
                game,
                st,
            ),
            Step::ForceDiscard { victim_key } => {
                crate::engine::steps::cards::force_discard(*victim_key, st)
            }
            Step::ForceDiscardOrDefeat { victim_key } => {
                crate::engine::steps::cards::force_discard_or_defeat(*victim_key, st)
            }
            Step::CountCards {
                hero,
                card_container,
                output_key,
            } => cards::count_cards(*hero, *card_container, *output_key, st),
            Step::GainCoins { hero_key, amount } => {
                crate::engine::steps::cards::gain_coins(*hero_key, *amount, st)
            }
            Step::OfferPassive(offer) => offer.resolve(base, game, st),
            Step::MarkPassiveUsed { card } => {
                if let Some(c) = st
                    .actor_hero()
                    .and_then(|h| crate::engine::steps::passives::passive_card(game, st, h, *card))
                {
                    st.cards[c as usize].passive_uses_this_turn += 1;
                }
                StepResult::done()
            }
            Step::CreateEffect(s) => s.resolve(game, st),
            Step::CheckMinionProtection {
                minion,
                killer,
                tried,
            } => crate::engine::combat::check_minion_protection(
                *minion, *killer, tried, base, game, st,
            ),
            Step::RetrieveCard { card_key, hero_key } => retrieve_card(*card_key, *hero_key, st),
            Step::PerformPrimaryAction {
                card_key,
                hero,
                exclude_target_key,
            } => {
                cards::perform_primary_action(*card_key, *hero, *exclude_target_key, base, game, st)
            }
            Step::ForceDefenseCardMovement { defender_key } => {
                cards::force_defense_card_movement(*defender_key, game, st)
            }
            Step::RestoreActionContext { .. } => {
                st.ctx.restore_action_context();
                StepResult::done()
            }
            Step::PlaceMarker {
                marker,
                target_key,
                value,
            } => crate::engine::steps::markers::place_marker(*marker, *target_key, *value, st),
            Step::RemoveMarker { marker } => {
                crate::engine::steps::markers::remove_marker(*marker, st)
            }
            Step::CoDirectionalDrag {
                keys,
                ignore_path_obstacles,
                anchor_is_token,
            } => crate::engine::steps::movement::co_directional_drag(
                *keys,
                *ignore_path_obstacles,
                *anchor_is_token,
                game,
                st,
            ),
            Step::EndPhase => crate::engine::end_phase::end_phase(st),
            Step::MinionBattle => crate::engine::end_phase::minion_battle(game, st),
            Step::ChooseMinionRemoval {
                losing_team,
                remaining_to_remove,
                zone,
            } => crate::engine::end_phase::choose_minion_removal(
                *losing_team,
                *remaining_to_remove,
                *zone,
                base,
                game,
                st,
            ),
            Step::LanePush {
                lane,
                losing_team,
                target_zone,
                skip_wave_counter,
            } => crate::engine::end_phase::lane_push(
                *lane,
                *losing_team,
                *target_zone,
                *skip_wave_counter,
                game,
                st,
            ),
            Step::EndPhaseCleanup => crate::engine::end_phase::end_phase_cleanup(game, st),
            Step::ResolveUpgrades => crate::engine::end_phase::resolve_upgrades(base, game, st),
            Step::RoundReset => crate::engine::end_phase::round_reset(st),
            Step::ResolveDisplacement { displacements } => {
                crate::engine::end_phase::resolve_displacement(displacements, base, game, st)
            }
            Step::PlaceUnit {
                unit,
                destination_key,
                target_hex,
            } => crate::engine::end_phase::place_unit(
                *unit,
                *destination_key,
                *target_hex,
                base,
                game,
                st,
            ),
            Step::PlaceToken(p) => p.resolve(game, st),
            Step::PlaceTokenTrail(p) => p.resolve(st),
            Step::RemoveToken { token } => markers::remove_token(*token, game, st),
            Step::MoveToken(m) => m.resolve(game, st),
        }
    }
}

/// `check_lane_push_trigger`: o time sem lacaios na zona de batalha (com o outro tendo) perde.
pub fn lane_push_loser(game: &Game, st: &State, zone: u8) -> Option<crate::domain::board::Team> {
    let count = |t: usize| {
        st.minions[t]
            .iter()
            .filter(|m| st.pos[**m as usize].is_some_and(|p| game.board.tile(p).zone == Some(zone)))
            .count()
    };
    let (red, blue) = (count(0), count(1));
    if red == 0 && blue > 0 {
        Some(crate::domain::board::Team::Red)
    } else if blue == 0 && red > 0 {
        Some(crate::domain::board::Team::Blue)
    } else {
        None
    }
}

fn turn_steps(st: &State, hero: u8, flip_after: bool) -> Vec<Frame> {
    let mut steps: Vec<Frame> = Vec::new();
    if !st.has_board_presence(hero) {
        steps.push(Step::RespawnHero { hero }.into());
    }
    steps.push(Step::ResolveCard { hero }.into());
    steps.push(Step::ConfirmResolution { hero }.into());
    if flip_after {
        steps.push(Step::FlipTieBreakerCoin.into());
    }
    steps.push(Step::FinalizeHeroTurn { hero }.into());
    steps
}

/// `ResolveTieBreakerStep` (`steps/selection.py`).
fn resolve_tie_breaker(tied: &[u8], base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    if tied.is_empty() {
        return StepResult::done();
    }
    // Times na ordem em que aparecem entre os empatados.
    let mut teams: Vec<(crate::domain::board::Team, Vec<u8>)> = Vec::new();
    for &h in tied {
        let t = game.heroes[h as usize].team;
        match teams.iter_mut().find(|(tt, _)| *tt == t) {
            Some((_, v)) => v.push(h),
            None => teams.push((t, vec![h])),
        }
    }
    let multiple = teams.len() > 1;
    let (target, candidates) = if multiple {
        teams
            .iter()
            .find(|(t, _)| *t == st.tie_breaker)
            .cloned()
            .unwrap_or_else(|| teams[0].clone())
    } else {
        teams[0].clone()
    };
    let mut winner = None;
    let mut flip_after = false;
    if candidates.len() > 1 {
        if let Some(sel) = base.pending.take()
            && let Sel::Entity(e) = sel
            && let Some(&h) = candidates.iter().find(|h| st.hero_entity(**h) == e)
        {
            winner = Some(h);
            flip_after = multiple;
        }
        if winner.is_none() {
            let options = candidates
                .iter()
                .map(|h| Sel::Entity(st.hero_entity(*h)))
                .collect();
            let prompt = Prompt::with(
                "Team {}, choose who acts first between {}.",
                &[V::Team(target), V::Offered],
            );
            return st.ask(
                Request::new(ReqKind::ChooseActor, Player::Team(target), prompt, options)
                    .live(st, |r| r.context("team", target)),
            );
        }
    } else {
        winner = Some(candidates[0]);
        flip_after = multiple;
    }
    let w = winner.unwrap();
    st.unresolved.retain(|h| *h != w);
    st.current_actor = Some(st.hero_entity(w));
    st.resolution_owner = Some(w);
    StepResult::then(turn_steps(st, w, flip_after))
}

/// `resolve_next_action` empilha isto para um vencedor único.
pub fn hero_turn_steps(st: &State, hero: u8) -> Vec<Frame> {
    turn_steps(st, hero, false)
}

/// Uma opção do menu de ação.
#[derive(Copy, Clone)]
struct MenuOption {
    action: Action,
    value: i32,
    primary: bool,
    /// A carta não traz valor e a ação não tem um calculado: o texto mostra "-".
    no_value: bool,
}

impl MenuOption {
    /// O que o Python manda junto: o texto "Primary: ATTACK (4)" e os metadados `type` e `value`.
    fn info(self) -> OptionInfo {
        let text = match (self.primary, self.no_value) {
            (true, false) => "Primary: {} ({})",
            (true, true) => "Primary: {} (-)",
            (false, false) => "Secondary: {} ({})",
            (false, true) => "Secondary: {} (-)",
        };
        OptionInfo::new(Prompt::with(
            text,
            &[V::Action(self.action), V::Int(self.value)],
        ))
        .meta("type", self.action)
        .meta("value", self.value)
    }
}

/// As opções do menu de ação, na ordem do Python: a primária e as secundárias na ordem da carta.
fn action_options(hero: u8, game: &Game, st: &State, card: CardId) -> Vec<MenuOption> {
    let unit = st.hero_entity(hero);
    let available = |a: Action| -> bool {
        if !rules::can_perform_action(game, st, unit, a, Some(card)) {
            return false;
        }
        a != Action::FastTravel || rules::fast_travel_has_safe_zone(game, st, hero)
    };
    // `compute_option`.
    let option = |a: Action, base: Option<i8>, primary: bool| {
        let stat = match a {
            Action::Movement => Some(Stat::Movement),
            Action::Attack => Some(Stat::Attack),
            Action::Defense | Action::DefenseSkill => Some(Stat::Defense),
            _ => None,
        };
        let b = base.unwrap_or(0) as i32;
        let value = match stat {
            Some(s) => rules::computed_stat(game, st, unit, s, b),
            None => b,
        };
        MenuOption {
            action: a,
            value,
            primary,
            no_value: base.is_none() && stat.is_none(),
        }
    };
    let mut options = Vec::new();
    let primary = rules::current_primary(game, st, card);
    match primary {
        Some(a) if a != Action::Defense && a != Action::DefenseSkill => {
            if available(a) {
                options.push(option(
                    a,
                    rules::current_primary_value(game, st, card),
                    true,
                ));
            }
        }
        Some(Action::DefenseSkill) if available(Action::Skill) => {
            options.push(option(
                Action::Skill,
                rules::current_primary_value(game, st, card),
                true,
            ));
        }
        _ => {}
    }
    for &(a, v) in rules::current_secondary(game, st, card) {
        if a != Action::Defense && available(a) {
            options.push(option(a, Some(v), false));
        }
    }
    options
}

/// `ResolveCardStep` (`steps/cards.py`): o menu de ação do turno.
fn resolve_card(hero: u8, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    let Some(card) = st.heroes[hero as usize].current else {
        return StepResult::done();
    };
    if !st.has_board_presence(hero) {
        return StepResult::done();
    }
    st.ctx.set(Key::CurrentCardId, Val::Card(card));
    let mut options = action_options(hero, game, st, card);
    if base.pending.is_none() && st.probe_depth == 0 {
        // Regra: sem ataque ou habilidade cuja primeira escolha obrigatória não tem o que
        // escolher (`goa2.engine.probe`).
        let frame = Frame {
            base: base.clone(),
            step: Step::ResolveCard { hero },
        };
        options.retain(|o| {
            !matches!(o.action, Action::Attack | Action::Skill)
                || crate::engine::probe::choice_does_something(
                    game,
                    st,
                    &frame,
                    Sel::Action(o.action),
                )
        });
    }
    if let Some(Sel::Action(choice)) = base.pending
        && let Some(&MenuOption {
            action: act,
            value: val,
            ..
        }) = options.iter().find(|o| o.action == choice)
    {
        let primary = rules::current_primary(game, st, card);
        let is_primary =
            Some(act) == primary || (primary == Some(Action::DefenseSkill) && act == Action::Skill);
        st.ctx.set(Key::CurrentActionType, Val::Action(act));
        let secondary = |a: Action| {
            rules::current_secondary(game, st, card)
                .iter()
                .find(|(x, _)| *x == a)
                .map(|(_, v)| *v as i32)
        };
        let action_steps: Vec<Frame> = if is_primary {
            vec![Step::ResolveCardText { card, hero }.into()]
        } else {
            match act {
                Action::Movement => vec![
                    MoveSequence {
                        range_stat: true,
                        ..MoveSequence::new(hero, secondary(act).unwrap_or(val), Key::TargetHex)
                    }
                    .into(),
                ],
                Action::FastTravel => {
                    vec![Step::FastTravelSequence { unit: hero, card }.into()]
                }
                Action::Attack => {
                    let mut range = rules::base_stat(game, st, card, Stat::Range);
                    if range == 0 {
                        range = 1;
                    }
                    let mut atk = crate::engine::combat::AttackSequence::new(
                        secondary(act).unwrap_or(val),
                        range,
                    );
                    atk.damage_stat = true;
                    atk.range_stat = true;
                    vec![Step::AttackSequence(Box::new(atk)).into()]
                }
                Action::Clear => vec![Step::Clear { hero }.into()],
                _ => vec![Step::LogMessage.into()],
            }
        };
        let action = CardAction {
            hero,
            card,
            action: act,
            value: val,
            is_primary,
        };
        return StepResult::then(card_action_lifecycle(game, st, action, action_steps));
    }
    let req = Request::new(
        ReqKind::ChooseAction,
        Player::Hero(hero),
        Prompt::with("Choose action for card {}", &[V::CardName(card)]),
        options.iter().map(|o| Sel::Action(o.action)).collect(),
    )
    .live(st, |r| r.info(options.iter().map(|o| o.info())));
    st.ask(req)
}

/// A ação de carta em resolução: quem, com que carta, que ação, o valor dela e se é a primária.
#[derive(Copy, Clone, Debug)]
pub struct CardAction {
    pub hero: u8,
    pub card: CardId,
    pub action: Action,
    pub value: i32,
    pub is_primary: bool,
}

/// `build_card_action_lifecycle` (`steps/cards.py`).
pub fn card_action_lifecycle(
    game: &Game,
    st: &State,
    action: CardAction,
    action_steps: Vec<Frame>,
) -> Vec<Frame> {
    let mut steps = lifecycle_without_piece(game, st, action, action_steps, true);
    steps.insert(0, Step::ChooseActingPiece { hero: action.hero }.into());
    steps
}

/// `build_card_action_lifecycle` sem o `ChooseActingPieceStep` do começo (o movimento forçado do
/// defensor não escolhe peça) e, com `after_resolve_card` falso, sem o `AFTER_RESOLVE_CARD`.
pub fn lifecycle_without_piece(
    game: &Game,
    st: &State,
    action: CardAction,
    action_steps: Vec<Frame>,
    after_resolve_card: bool,
) -> Vec<Frame> {
    let hero = action.hero;
    let mut steps: Vec<Frame> = action_checks_before(Some(action.action));
    if action.is_primary {
        steps.push(
            Step::ResolvePreActionMovement {
                hero: HeroRef::Id(hero),
            }
            .into(),
        );
        steps.push(
            Step::ResolvePreActionDiscard {
                hero: HeroRef::Id(hero),
                abort_on_defeat: true,
            }
            .into(),
        );
    }
    let restrictions = move_restrictions(&action_steps);
    steps.extend(action_steps);
    steps.extend(action_checks_after(game, st, action, restrictions));
    if after_resolve_card {
        steps.push(passive(Trigger::AfterResolveCard));
    }
    steps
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

fn passive(trigger: Trigger) -> Frame {
    Step::CheckPassiveAbilities {
        trigger,
        hero: None,
    }
    .into()
}

fn flag(key: Key, value: Val) -> Frame {
    Step::SetContextFlag { key, value }.into()
}

/// `action_checks_before`.
pub fn action_checks_before(act: Option<Action>) -> Vec<Frame> {
    let mut steps = vec![passive(Trigger::BeforeAction)];
    match act {
        Some(Action::Attack) => steps.push(passive(Trigger::BeforeAttack)),
        Some(Action::Movement) => steps.push(passive(Trigger::BeforeMovement)),
        Some(Action::Skill) => steps.push(passive(Trigger::BeforeSkill)),
        _ => {}
    }
    steps
}

/// `action_checks_after`.
pub fn action_checks_after(
    game: &Game,
    st: &State,
    action: CardAction,
    restrictions: Val,
) -> Vec<Frame> {
    let CardAction {
        hero,
        card,
        action: act,
        value: val,
        is_primary,
    } = action;
    let faceup = !st.cards[card as usize].facedown;
    let mut steps = Vec::new();
    if act == Action::Attack && is_primary && faceup {
        steps.push(flag(Key::AttackEffectId, Val::Card(card)));
        steps.push(flag(Key::AttackCardId, Val::Card(card)));
    }
    match act {
        Action::Attack => steps.push(passive(Trigger::AfterAttack)),
        Action::Movement => steps.push(passive(Trigger::AfterMovement)),
        _ => {}
    }
    let color = if faceup {
        game.cards[card as usize].color
    } else {
        None
    };
    if act == Action::Skill && matches!(color, Some(Color::Gold | Color::Silver)) {
        steps.push(passive(Trigger::AfterBasicSkill));
    }
    if rules::is_basic(game, card)
        && matches!(act, Action::Attack | Action::Movement | Action::Skill)
    {
        steps.push(flag(Key::BasicActionType, Val::Action(act)));
        steps.push(flag(Key::BasicActionValue, Val::Int(val as i64)));
        if act == Action::Attack {
            let mut r = rules::base_stat(game, st, card, Stat::Range);
            if r == 0 {
                r = 1;
            }
            let computed = rules::computed_stat(game, st, st.hero_entity(hero), Stat::Range, r);
            steps.push(flag(Key::BasicActionRange, Val::Int(computed as i64)));
        }
        if is_primary && faceup {
            steps.push(flag(Key::BasicActionEffectId, Val::Card(card)));
        }
        steps.push(flag(Key::BasicActionCardId, Val::Card(card)));
        steps.push(flag(Key::BasicActionMoveRestrictions, restrictions));
        steps.push(passive(Trigger::AfterBasicAction));
    }
    if is_primary {
        steps.push(passive(Trigger::AfterPrimaryAction));
    }
    steps
}

/// `ResolveCardTextStep` (`steps/cards.py`): a ação primária roda o efeito da carta.
fn resolve_card_text(_card: CardId, hero: u8, game: &Game, st: &mut State) -> StepResult {
    let Some(card) = st.heroes[hero as usize].current else {
        return StepResult::done();
    };
    st.ctx.set(Key::CurrentCardId, Val::Card(card));
    if st.cards[card as usize].facedown {
        return StepResult::done();
    }
    if game.effect(card).is_some() {
        return StepResult::then(effects::get_steps(game, st, hero, card));
    }
    not_ported!(
        "ResolveCardTextStep sem efeito registrado ({})",
        game.cards[card as usize].effect_id
    )
}

/// `FinalizeHeroTurnStep` (`steps/phases.py`).
fn finalize_hero_turn(hero: u8, game: &Game, st: &mut State) -> StepResult {
    let card = st.heroes[hero as usize].current;
    crate::engine::phases::resolve_current_card(st, hero);
    if let Some(c) = card {
        crate::engine::active::activate_effects_by_card(st, c);
    }
    // `effect.passive_uses_this_turn`: só efeito com passiva concedida usa; nenhum portado.
    let h = &st.heroes[hero as usize];
    let mut reset: Vec<CardId> = h.played.iter().flatten().copied().collect();
    reset.extend(game.heroes[hero as usize].ultimate);
    for c in reset {
        st.cards[c as usize].passive_uses_this_turn = 0;
    }
    st.ctx.clear();
    st.current_actor = None;
    st.resolution_owner = None;
    let actor = st.hero_entity(hero);
    st.emit(|| GameEvent::new(EventType::TurnEnded).actor(actor));
    StepResult::then(vec![
        Step::ReturnMinionToZone {
            processed: Vec::new(),
        }
        .into(),
        Step::CheckLanePush.into(),
        Step::FindNextActor.into(),
    ])
}

/// `CheckPassiveAbilitiesStep` (`steps/effects.py`).
fn check_passive_abilities(
    trigger: Trigger,
    hero: Option<u8>,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(h) = hero.or_else(|| st.actor_hero()) else {
        return StepResult::done();
    };
    let mut cards: Vec<CardId> = st.heroes[h as usize]
        .played
        .iter()
        .flatten()
        .copied()
        .filter(|c| {
            st.cards[*c as usize].state == CardState::Resolved && !st.cards[*c as usize].facedown
        })
        .collect();
    if st.heroes[h as usize].level >= 8 {
        cards.extend(game.heroes[h as usize].ultimate);
    }
    // 3. Passiva concedida por efeito ativo (`granted_passive_effect_id`): nenhum efeito portado concede.
    let mut offers: Vec<Frame> = Vec::new();
    for c in cards {
        if st.cards[c as usize].facedown {
            continue;
        }
        let Some(info) = game.effect(c) else {
            continue;
        };
        for (i, config) in info.passives.iter().enumerate() {
            if config.trigger != trigger {
                continue;
            }
            if config.uses_per_turn > 0
                && st.cards[c as usize].passive_uses_this_turn as i8 >= config.uses_per_turn
            {
                continue;
            }
            if info.should_offer_passive && !effects::should_offer_passive(game, st, h, c, trigger)
            {
                continue;
            }
            offers.push(
                Step::OfferPassive(crate::engine::steps::passives::OfferPassive {
                    card: c,
                    trigger,
                    is_optional: config.is_optional,
                    config: i as u8,
                    hero,
                })
                .into(),
            );
        }
    }
    StepResult::then(offers)
}

/// `RetrieveCardStep` (`steps/cards.py`): da mesa, do descarte ou do turno de volta à mão. Com
/// `hero_key`, a carta é do herói guardado na chave (sem valor nela, nada acontece).
fn retrieve_card(card_key: Key, hero_key: Option<Key>, st: &mut State) -> StepResult {
    let owner = match hero_key {
        Some(k) => st.ctx.entity(k).and_then(|e| st.hero_of(e)),
        None => st.actor_hero(),
    };
    let Some(h) = owner else {
        return StepResult::done();
    };
    let Some(Val::Card(card)) = st.ctx.some(card_key).cloned() else {
        return StepResult::done();
    };
    let hero = &st.heroes[h as usize];
    if !hero.played.contains(&Some(card))
        && !hero.discard.contains(&card)
        && hero.current != Some(card)
    {
        return StepResult::done();
    }
    st.return_card_to_hand(h, card);
    crate::engine::active::expire_by_card(st, card);
    let actor = st.hero_entity(h);
    st.emit(|| {
        GameEvent::new(EventType::CardRetrieved)
            .actor(actor)
            .meta("card_id", V::Card(card))
            .meta("card_name", V::CardName(card))
    });
    StepResult::done()
}
