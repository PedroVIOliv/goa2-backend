//! Ataque, defesa e derrota.
//!
//! Referência: `goa2/engine/steps/combat.py`, `goa2/engine/steps/reactions.py`,
//! `goa2/engine/stats.py` (`calculate_minion_defense_modifier`), `goa2/engine/rules.py`
//! (imunidade, `attack_is_basic`).

use crate::data::{Action, CardState, Stat, Trigger};
use crate::domain::board::{MinionType, Team};
use crate::domain::state::{CardId, EntityId, EntityKind, Game, MarkerType, Phase, State};
use crate::domain::wire::{EventType, GameEvent, Prompt, V};
use crate::effects;
use crate::engine::active::EffectType;
use crate::engine::context::{Key, Val};
use crate::engine::filters::Filter;
use crate::engine::rules;
use crate::engine::steps::{SelectStep, Step};
use crate::engine::{
    Base, CardRef, Choice, Frame, HeroRef, OptionInfo, Player, ReqKind, Request, Sel, StepResult,
    UnitRef,
};
use crate::not_ported;

/// `AttackSequenceStep`: escolhe o alvo, abre a reação e resolve o combate.
#[derive(Clone, Debug)]
pub struct AttackSequence {
    pub damage: i32,
    pub range: i32,
    pub is_ranged: bool,
    pub target_id_key: Option<Key>,
    pub target_output_key: Option<Key>,
    pub target_filters: Vec<Filter>,
    /// `damage_bonus_key`/`range_bonus_key`: um número do contexto (0 se não há) somado ao dano
    /// e ao alcance.
    pub damage_bonus_key: Option<Key>,
    pub range_bonus_key: Option<Key>,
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
            damage_bonus_key: None,
            range_bonus_key: None,
            damage_stat: false,
            range_stat: false,
            defense_uses_initiative: false,
        }
    }

    pub fn resolve(&self, base: &Base, game: &Game, st: &mut State) -> StepResult {
        let (key, select_target) = if let Some(k) = self.target_id_key.filter(|k| st.ctx.truthy(*k))
        {
            (k, false)
        } else if let Some(k) = self.target_output_key {
            (k, true)
        } else if self.target_id_key.is_some() {
            return StepResult::abort_if(!base.optional);
        } else {
            (Key::VictimId, true)
        };
        let log_len = match st.ctx.get(Key::DefeatLog) {
            Some(Val::List(l)) => l.len(),
            _ => 0,
        };
        let mut marks = match st.ctx.remove(Key::DefeatMarks) {
            Some(Val::List(m)) => m,
            _ => Vec::new(),
        };
        marks.retain(|m| !matches!(m, Val::List(p) if p[0] == Val::Key(key)));
        marks.push(Val::List(vec![Val::Key(key), Val::Int(log_len as i64)]));
        st.ctx.set(Key::DefeatMarks, Val::List(marks));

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
        // `int(context.get(key, 0))`.
        let bonus = |k: Option<Key>| {
            k.and_then(|k| st.ctx.get(k)).map_or(0, |v| match v {
                Val::Int(n) => *n as i32,
                Val::Bool(b) => *b as i32,
                v => not_ported!("bônus de ataque com {v:?}"),
            })
        };
        let (damage, range) = (
            damage + bonus(self.damage_bonus_key),
            range + bonus(self.range_bonus_key),
        );
        st.ctx.set(Key::AttackIsRanged, Val::Bool(self.is_ranged));
        st.ctx
            .set(Key::AttackerId, actor.map_or(Val::None, Val::Entity));
        st.ctx.set(Key::AttackDamage, Val::Int(damage as i64));
        st.ctx.set(
            Key::DefenseUsesInitiative,
            Val::Bool(self.defense_uses_initiative),
        );
        let basic = attack_is_basic(game, st, actor);
        st.ctx.set(Key::AttackIsBasic, Val::Bool(basic));

        let mut steps: Vec<Frame> = Vec::new();
        if select_target {
            let mut filters = vec![
                Filter::range(Some(0), Some(range)),
                Filter::Team {
                    relation: Relation::Enemy,
                },
            ];
            filters.extend(self.target_filters.iter().cloned());
            let select = SelectStep::unit("Select Attack Target", key, filters);
            steps.push(Frame {
                base: Base {
                    optional: base.optional,
                    ..Default::default()
                },
                step: Step::Select(Box::new(select)),
            });
            if base.optional {
                let mut again = self.clone();
                again.target_id_key = Some(key);
                again.target_output_key = None;
                steps.push(Frame {
                    base: Base {
                        optional: true,
                        active_if: Some(key),
                        ..Default::default()
                    },
                    step: Step::AttackSequence(Box::new(again)),
                });
                return StepResult::then(steps);
            }
        }
        let primary_def = |s: Step| Frame {
            base: Base {
                active_if: Some(Key::IsPrimaryDefense),
                ..Default::default()
            },
            step: s,
        };
        steps.extend([
            Step::ReactionWindow { target_key: key }.into(),
            Step::SetActor {
                actor: UnitRef::Key(Key::DefenderId),
                save_key: Some(Key::PrePamActor),
            }
            .into(),
            Step::CheckPassiveAbilities {
                trigger: Trigger::BeforeAction,
                hero: None,
            }
            .into(),
            primary_def(Step::ResolvePreActionMovement {
                hero: HeroRef::Key(Key::DefenderId),
            }),
            primary_def(Step::ResolvePreActionDiscard(
                crate::engine::steps::cards::PreActionDiscard::new(
                    HeroRef::Key(Key::DefenderId),
                    false,
                ),
            )),
            Step::SetActor {
                actor: UnitRef::Key(Key::PrePamActor),
                save_key: Some(Key::DiscardPam),
            }
            .into(),
            Step::ResolveDefenseText.into(),
            Step::ResolveCombat {
                damage,
                target_key: key,
            }
            .into(),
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

/// `SnapshotAdjacentHeroesStep` (`steps/combat.py`), relação `ENEMY`: os heróis no tabuleiro de
/// outro time que o de quem age, ao lado da casa onde o alvo está agora, e não imunes a quem
/// age. A lista fica guardada (mesmo que o ataque derrote ou desloque o alvo): vale a
/// vizinhança de quando a ação escolheu o alvo. Sem alvo no tabuleiro ou sem time de quem age,
/// a lista é vazia.
pub fn snapshot_adjacent_heroes(
    target_key: Key,
    output_key: Key,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let target_tile = match st.ctx.some(target_key) {
        Some(Val::Entity(e)) => st.pos[*e as usize],
        _ => None,
    };
    let actor_team = st.current_actor.and_then(|a| st.team_of(game, a));
    let (Some(target_tile), Some(actor_team)) = (target_tile, actor_team) else {
        st.ctx.set(output_key, Val::List(Vec::new()));
        return StepResult::done();
    };
    let target_hex = game.board.tile(target_tile).hex;
    let immunity = crate::engine::filters::Filter::Immunity.bind(game, st);
    let mut heroes = Vec::new();
    for e in 0..st.entities.len() as EntityId {
        // `is_hero_unit`: o herói ou uma peça dele.
        let (EntityKind::Hero(h) | EntityKind::HeroPiece { hero: h }, Some(tile)) =
            (st.entities[e as usize].kind, st.pos[e as usize])
        else {
            continue;
        };
        // `are_adjacent`: ao lado e na mesma realidade.
        if game.heroes[h as usize].team == actor_team
            || game.board.tile(tile).hex.distance(target_hex) != 1
            || !crate::engine::topology::are_connected(
                game,
                st,
                target_hex,
                game.board.tile(tile).hex,
                &[],
            )
        {
            continue;
        }
        if immunity.check(game, st, crate::engine::filters::Cand::Entity(e)) {
            heroes.push(Val::Entity(e));
        }
    }
    st.ctx.set(output_key, Val::List(heroes));
    StepResult::done()
}

/// `rules.attack_is_basic` (regras atuais: a carta é básica).
pub fn attack_is_basic(game: &Game, st: &State, attacker: Option<EntityId>) -> bool {
    let Some(h) = attacker.and_then(|a| st.hero_of(a)) else {
        return false;
    };
    st.performing_card(h)
        .is_some_and(|c| rules::is_basic(game, c))
}

/// `is_immune_to_actor`: o lacaio pesado é imune enquanto outro lacaio do time e da faixa
/// estiver na zona de batalha; IMMUNITY_ENEMY_ACTIONS protege o resto.
pub fn is_immune_to_actor(
    game: &Game,
    st: &State,
    target: EntityId,
    actor: Option<EntityId>,
) -> bool {
    if actor == Some(target) {
        return false;
    }
    // `_controller_id`: o herói de várias peças e as peças dele são o mesmo jogador.
    if st.multi_piece
        && let EntityKind::HeroPiece { hero } = st.entities[target as usize].kind
        && actor.and_then(|a| st.hero_of(a)) == Some(hero)
    {
        return false;
    }
    if let EntityKind::Minion {
        team,
        kind: MinionType::Heavy,
        lane,
    } = st.entities[target as usize].kind
    {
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
    let (Some(target_team), Some(actor_team)) = (st.team_of(game, target), st.team_of(game, a))
    else {
        return false;
    };
    let enemy = target_team != actor_team;
    st.active_effects.iter().any(|e| {
        e.effect_type == EffectType::ImmunityEnemyActions
            && e.is_active
            && (enemy || e.blocks_friendly_actors)
            && if e.scope.shape == crate::engine::active::Shape::Radius {
                st.pos[target as usize].is_some_and(|t| {
                    // Medir o raio passa pela topologia, que pergunta se o alvo é imune ao dono do
                    // efeito de topologia, que mede o raio de novo: com os dois efeitos em jogo a
                    // pergunta se repete sem fim (o Python estoura a pilha com `RecursionError`).
                    // Dentro da própria medida, a mesma aura para o mesmo alvo não vale.
                    let key = (std::ptr::from_ref(e) as usize, target);
                    AuraProbe::enter(key).is_some_and(|_probe| {
                        crate::engine::active::is_in_scope(game, st, e, target, t)
                    })
                })
            } else {
                e.protected_unit() == target
            }
    })
}

thread_local! {
    /// As auras de raio que estão sendo medidas para um alvo agora, nesta thread (a medida de uma
    /// aura é uma pilha de chamadas dentro de uma só partida, então não há o que misturar).
    static AURA_PROBES: std::cell::RefCell<Vec<(usize, EntityId)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Marca que a aura `key.0` está sendo medida para o alvo `key.1`; sai da lista ao ser largada.
struct AuraProbe((usize, EntityId));

impl AuraProbe {
    /// `None` se essa mesma medida já está em curso mais acima na pilha.
    fn enter(key: (usize, EntityId)) -> Option<AuraProbe> {
        AURA_PROBES.with(|probes| {
            let mut probes = probes.borrow_mut();
            if probes.contains(&key) {
                return None;
            }
            probes.push(key);
            Some(AuraProbe(key))
        })
    }
}

impl Drop for AuraProbe {
    fn drop(&mut self) {
        AURA_PROBES.with(|probes| {
            let mut probes = probes.borrow_mut();
            if let Some(i) = probes.iter().rposition(|k| *k == self.0) {
                probes.swap_remove(i);
            }
        });
    }
}

/// `calculate_minion_defense_modifier`: +1 por lacaio aliado de perto (corpo a corpo ou
/// pesado) adjacente, -1 por inimigo adjacente, -1 por lacaio inimigo à distância a 2 casas.
pub fn minion_defense_modifier(game: &Game, st: &State, target: EntityId) -> i32 {
    let Some(t) = st.pos[target as usize] else {
        return 0;
    };
    let Some(team) = st.team_of(game, target) else {
        return 0;
    };
    // Com topologia ou com a equivalência das ilusões, a conta é outra (anéis conectados e as
    // ilusões como lacaios corpo a corpo).
    let equivalence = crate::engine::active::illusion_minion_team(game, st);
    if equivalence.is_some() || crate::engine::active::topology_active(st) {
        return minion_defense_modifier_connected(game, st, target, team, equivalence);
    }
    let center = game.board.tile(t).hex;
    let mut total = 0;
    for (i, e) in st.entities.iter().enumerate() {
        let EntityKind::Minion { team: mt, kind, .. } = e.kind else {
            continue;
        };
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

/// `calculate_minion_defense_modifier` com topologia (`get_connected_ring`) e as ilusões da
/// equivalência: uma ilusão no anel 1 vale +1 para o time dela e -1 contra o outro.
#[inline(never)]
fn minion_defense_modifier_connected(
    game: &Game,
    st: &State,
    target: EntityId,
    team: Team,
    equivalence: Option<Team>,
) -> i32 {
    let Some(t) = st.pos[target as usize] else {
        return 0;
    };
    let center = game.board.tile(t).hex;
    let at = |h: crate::domain::board::Hex| {
        game.board
            .tile_at(h)
            .and_then(|tile| st.occupant[tile as usize])
    };
    let mut total = 0;
    for h in crate::engine::topology::connected_ring(game, st, center, 1, &[]) {
        match at(h).map(|o| st.entities[o as usize].kind) {
            Some(EntityKind::Minion { team: mt, kind, .. }) => {
                if mt == team {
                    total += i32::from(matches!(kind, MinionType::Melee | MinionType::Heavy));
                } else {
                    total -= 1;
                }
            }
            Some(EntityKind::Token(crate::domain::state::TokenType::Illusion)) => {
                if let Some(eq) = equivalence {
                    total += if eq == team { 1 } else { -1 };
                }
            }
            _ => {}
        }
    }
    for h in crate::engine::topology::connected_ring(game, st, center, 2, &[]) {
        if let Some(EntityKind::Minion { team: mt, kind, .. }) =
            at(h).map(|o| st.entities[o as usize].kind)
            && mt != team
            && kind == MinionType::Ranged
        {
            total -= 1;
        }
    }
    total
}

const PER_DEFENSE_KEYS: [Key; 5] = [
    Key::AutoBlock,
    Key::DefenseInvalid,
    Key::DefenseBonus,
    Key::IgnoreMinionDefense,
    Key::SnorriUltRuneDefense,
];

fn no_defense(st: &mut State, target: EntityId) {
    st.ctx.set(Key::DefenseValue, Val::None);
    st.ctx.set(Key::DefenseCardId, Val::None);
    st.ctx.set(Key::DefenseCardColor, Val::None);
    st.ctx.set(Key::DefenderId, Val::Entity(target));
    st.ctx.set(Key::IsPrimaryDefense, Val::Bool(false));
}

/// `ReactionWindowStep`: o alvo herói escolhe uma carta de defesa ou passa.
pub fn reaction_window(
    target_key: Key,
    base: &mut Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    for k in PER_DEFENSE_KEYS {
        st.ctx.remove(k);
    }
    let Some(target) = st.ctx.entity(target_key) else {
        return StepResult::done();
    };
    let Some(h) = st.hero_of(target) else {
        no_defense(st, target);
        return StepResult::done();
    };
    let block_primary = st.ctx.truthy(Key::BlockPrimaryDefense);
    // As cartas da mão com defesa e, depois delas, as cartas-escudo da mesa (DISCARD_SHIELD, do
    // Mrak) com defesa, como se estivessem na mão.
    let can_defend = |c: &CardId| {
        let primary_def = matches!(
            rules::current_primary(game, st, *c),
            Some(Action::Defense | Action::DefenseSkill)
        );
        let secondary_def = rules::current_secondary(game, st, *c)
            .iter()
            .any(|(a, _)| *a == Action::Defense);
        !(block_primary && primary_def && !secondary_def) && (primary_def || secondary_def)
    };
    let mut valid: Vec<CardId> = st.heroes[h as usize]
        .hand
        .iter()
        .copied()
        .filter(&can_defend)
        .collect();
    for c in crate::engine::active::active_shield_cards(st, h) {
        if can_defend(&c) && !valid.contains(&c) {
            valid.push(c);
        }
    }
    let block_stat = if st.ctx.truthy(Key::DefenseUsesInitiative) {
        Stat::Initiative
    } else {
        Stat::Defense
    };
    if let Some(sel) = base.pending {
        match sel {
            Sel::Choice(Choice::Pass) => {
                no_defense(st, target);
                return StepResult::done();
            }
            Sel::Card(c) if valid.contains(&c) => {
                let base_def = rules::base_stat(game, st, c, block_stat);
                let total =
                    rules::computed_stat_card(game, st, target, block_stat, base_def, Some(c));
                let primary = !block_primary
                    && matches!(
                        rules::current_primary(game, st, c),
                        Some(Action::Defense | Action::DefenseSkill)
                    );
                st.ctx.set(Key::DefenseValue, Val::Int(total as i64));
                st.ctx.set(Key::DefenseCardId, Val::Card(c));
                // `selected_card.color.value`: a cor da carta (sem cor, `None`).
                st.ctx.set(
                    Key::DefenseCardColor,
                    game.cards[c as usize].color.map_or(Val::None, Val::Color),
                );
                st.ctx.set(Key::DefenderId, Val::Entity(target));
                st.ctx.set(Key::IsPrimaryDefense, Val::Bool(primary));
                let mut stack = match st.ctx.remove(Key::ActionTypeStack) {
                    Some(Val::List(l)) => l,
                    _ => Vec::new(),
                };
                if let Some(cur) = st.ctx.some(Key::CurrentActionType).cloned() {
                    stack.push(cur);
                }
                st.ctx.set(Key::ActionTypeStack, Val::List(stack));
                st.ctx
                    .set(Key::CurrentActionType, Val::Action(Action::Defense));
                return StepResult::then(vec![
                    Step::DiscardCard {
                        card: CardRef::Id(c),
                        hero: HeroRef::Id(h),
                    }
                    .into(),
                    Step::CheckPassiveAbilities {
                        trigger: Trigger::BeforeDefense,
                        hero: Some(h),
                    }
                    .into(),
                ]);
            }
            _ => base.pending = None,
        }
    }
    let modifier = minion_defense_modifier(game, st, target);
    st.ctx
        .set(Key::MinionDefenseModifier, Val::Int(modifier as i64));
    let attack_value = st
        .ctx
        .some(Key::AttackDamage)
        .and_then(Val::int)
        .map(|a| a as i32);
    let defense_needed = attack_value.map(|a| a - modifier);
    let prompt = match (attack_value, defense_needed) {
        (Some(attack), Some(needed)) => Prompt::with(
            "Player {}, select a Defense card. Attack: {}, Defense needed: {} (minion mod: {})",
            &[
                V::Hero(h),
                V::Int(attack),
                V::Int(needed),
                V::Signed(modifier),
            ],
        ),
        _ => Prompt::with("Player {}, select a Defense card.", &[V::Hero(h)]),
    };
    // Cada carta com a defesa que ela dá (com e sem os bônus), e PASS no fim.
    let label = if block_stat == Stat::Initiative {
        "{} (Init: {})"
    } else {
        "{} (Def: {})"
    };
    let mut options: Vec<Sel> = valid.iter().map(|c| Sel::Card(*c)).collect();
    options.push(Sel::Choice(Choice::Pass));
    let card_info = |&c: &CardId| {
        let base_def = rules::base_stat(game, st, c, block_stat);
        let total = rules::computed_stat_card(game, st, target, block_stat, base_def, Some(c));
        OptionInfo::new(Prompt::with(label, &[V::CardName(c), V::Int(total)]))
            .meta("defense_value", total)
            .meta("base_defense", base_def)
    };
    let req =
        Request::new(ReqKind::SelectCardOrPass, Player::Hero(h), prompt, options).live(st, |r| {
            r.info(valid.iter().map(card_info).chain([OptionInfo::new("PASS")]))
                .context("attack_value", attack_value)
                .context("minion_modifier", modifier)
                .context("defense_needed", defense_needed)
        });
    st.ask(req)
}

/// `SetActorStep`: guarda quem agia em `save_key` e passa a vez a `actor` (sem ele, nada muda).
/// `save_key: None` é o padrão do Python (`saved_actor_id`), que nenhum passo lê: não guarda.
pub fn set_actor(actor: UnitRef, save_key: Option<Key>, st: &mut State) -> StepResult {
    if let Some(key) = save_key {
        let saved = st.current_actor.map_or(Val::None, Val::Entity);
        st.ctx.set(key, saved);
    }
    if let Some(e) = actor.resolve(st) {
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
    let card = match st.ctx.some(Key::DefenseCardId) {
        Some(Val::Card(c)) => *c,
        _ => return StepResult::done(),
    };
    let Some(defender) = st.ctx.entity(Key::DefenderId) else {
        return StepResult::done();
    };
    if !st.ctx.truthy(Key::IsPrimaryDefense) {
        return StepResult::done();
    }
    let Some(h) = st.hero_of(defender) else {
        return StepResult::done();
    };
    if !st.has_board_presence(game, h)
        || !find_defense_card(st, h, card)
        || st.cards[card as usize].facedown
    {
        return StepResult::done();
    }
    let Some(info) = game.effect(card) else {
        return StepResult::done();
    };
    let steps = if info.defense_steps {
        effects::get_defense_steps(game, st, h, card)
    } else {
        effects::get_steps(game, st, h, card)
    };
    if steps.is_empty() {
        return StepResult::done();
    }
    let mut wrapped = vec![
        Step::SetActor {
            actor: UnitRef::Key(Key::DefenderId),
            save_key: Some(Key::PreDefenseActor),
        }
        .into(),
    ];
    wrapped.extend(steps);
    wrapped.push(
        Step::SetActor {
            actor: UnitRef::Key(Key::PreDefenseActor),
            save_key: Some(Key::Discard),
        }
        .into(),
    );
    StepResult::then(wrapped)
}

/// `ResolveOnBlockEffectStep`.
pub fn resolve_on_block(game: &Game, st: &mut State) -> StepResult {
    if !st.ctx.truthy(Key::BlockSucceeded) || !st.ctx.truthy(Key::IsPrimaryDefense) {
        return StepResult::done();
    }
    let card = match st.ctx.some(Key::DefenseCardId) {
        Some(Val::Card(c)) => *c,
        _ => return StepResult::done(),
    };
    let Some(h) = st.ctx.entity(Key::DefenderId).and_then(|d| st.hero_of(d)) else {
        return StepResult::done();
    };
    if !find_defense_card(st, h, card) || st.cards[card as usize].facedown {
        return StepResult::done();
    }
    if !game.effect(card).is_some_and(|e| e.on_block_steps) {
        return StepResult::done();
    }
    let steps = effects::get_on_block_steps(game, st, h, card);
    if steps.is_empty() {
        return StepResult::done();
    }
    // Quem defendeu é o ator enquanto os passos rodam.
    let mut wrapped = vec![
        Step::SetActor {
            actor: UnitRef::Key(Key::DefenderId),
            save_key: Some(Key::PreOnblockActor),
        }
        .into(),
    ];
    wrapped.extend(steps);
    wrapped.push(
        Step::SetActor {
            actor: UnitRef::Key(Key::PreOnblockActor),
            save_key: Some(Key::Discard),
        }
        .into(),
    );
    StepResult::then(wrapped)
}

/// `ResolveCombatStep`: defesa + bônus + modificador dos lacaios contra o ataque.
pub fn resolve_combat(damage: i32, target_key: Key, game: &Game, st: &mut State) -> StepResult {
    let Some(target) = st.ctx.entity(target_key) else {
        st.ctx.set(Key::BlockSucceeded, Val::Bool(false));
        return StepResult::done();
    };
    if st.pos[target as usize].is_none() {
        st.ctx.set(Key::BlockSucceeded, Val::Bool(false));
        return StepResult::done();
    }
    st.ctx.set(Key::LastCombatTarget, Val::Entity(target));
    let killer = st.current_actor;
    // `_combat_event`: sem carta de defesa, a defesa sai `None` e o modificador 0.
    let event = |st: &mut State, outcome: &'static str, defense: Option<i32>, modifier: i32| {
        st.emit(|| {
            GameEvent::new(EventType::CombatResolved)
                .actor(killer)
                .target(target)
                .meta("attack_value", damage)
                .meta("defense_value", defense)
                .meta("modifier_value", modifier)
                .meta("outcome", outcome)
        });
    };
    let defeat = |st: &mut State, defense: Option<i32>, modifier: i32| {
        st.ctx.set(Key::BlockSucceeded, Val::Bool(false));
        event(st, "DEFEATED", defense, modifier);
        StepResult::then(vec![Step::defeat(target, killer).into()])
    };
    if st.ctx.truthy(Key::DefenseInvalid) {
        return defeat(st, None, 0);
    }
    if st.ctx.truthy(Key::AutoBlock) {
        st.ctx.set(Key::BlockSucceeded, Val::Bool(true));
        event(st, "BLOCKED", None, 0);
        return StepResult::done();
    }
    let modifier = if st.ctx.truthy(Key::IgnoreMinionDefense) {
        0
    } else {
        match st.ctx.some(Key::MinionDefenseModifier) {
            Some(v) => v.int().unwrap() as i32,
            None => minion_defense_modifier(game, st, target),
        }
    };
    let Some(defense) = st.ctx.some(Key::DefenseValue).and_then(Val::int) else {
        return defeat(st, None, 0);
    };
    let bonus = if st.ctx.truthy(Key::DefenseUsesInitiative) {
        0
    } else {
        st.ctx
            .some(Key::DefenseBonus)
            .and_then(Val::int)
            .unwrap_or(0)
    };
    if defense + bonus + modifier as i64 >= damage as i64 {
        st.ctx.set(Key::BlockSucceeded, Val::Bool(true));
        event(st, "BLOCKED", Some(defense as i32), modifier);
        return StepResult::done();
    }
    defeat(st, Some(defense as i32), modifier)
}

/// `DefeatUnitStep`: moedas, vidas e a peça sai do tabuleiro. `assist_multiplier` multiplica as
/// moedas de assistência dos aliados de quem derrotou.
pub fn defeat_unit(
    victim: EntityId,
    killer: Option<EntityId>,
    assist_multiplier: u8,
    game: &Game,
    st: &mut State,
) -> StepResult {
    // Herói de várias peças: derrotar qualquer peça derrota o herói e tira todas as peças.
    let mut pieces: Vec<EntityId> = Vec::new();
    let mut victim = victim;
    if st.multi_piece
        && (matches!(
            st.entities[victim as usize].kind,
            EntityKind::HeroPiece { .. }
        ) || matches!(st.entities[victim as usize].kind, EntityKind::Hero(h) if !game.heroes[h as usize].pieces.is_empty()))
    {
        match multi_piece_victim(game, st, victim) {
            Some((owner, on_board)) => {
                victim = owner;
                pieces = on_board;
            }
            None => return StepResult::done(),
        }
    }
    // Lacaio protegido: CheckMinionProtectionStep decide o resultado (moedas, remoção).
    if matches!(st.entities[victim as usize].kind, EntityKind::Minion { .. })
        && has_minion_protection(game, st, victim)
    {
        return StepResult::then(vec![
            Step::CheckMinionProtection {
                minion: victim,
                killer,
                tried: Vec::new(),
            }
            .into(),
        ]);
    }
    record_defeat(st, victim, killer);
    for &p in &pieces {
        record_defeat(st, p, killer);
    }
    st.emit(|| {
        GameEvent::new(EventType::UnitDefeated)
            .actor(killer)
            .target(victim)
    });
    // O Bounty conta antes de os marcadores do derrotado voltarem à reserva. Os que ele colocou
    // ficam com quem os tem.
    let victim_hero = st.hero_of(victim);
    let mut has_bounty = false;
    for i in 0..st.markers.len() {
        if victim_hero.is_some()
            && st.markers[i].is_some_and(|m| st.hero_of(m.target) == victim_hero)
        {
            has_bounty |= i == MarkerType::Bounty as usize;
            st.markers[i] = None;
        }
    }
    crate::engine::active::expire_by_source(game, st, victim);
    let remove: Vec<Frame> = if pieces.is_empty() {
        vec![
            Step::RemoveUnit {
                unit: UnitRef::Id(victim),
            }
            .into(),
        ]
    } else {
        pieces
            .iter()
            .map(|&p| {
                Step::RemoveUnit {
                    unit: UnitRef::Id(p),
                }
                .into()
            })
            .collect()
    };
    // Só o herói ganha ouro (a peça não tem `gold`).
    let killer_hero = killer.and_then(|k| match st.entities[k as usize].kind {
        EntityKind::Hero(h) => Some(h),
        _ => None,
    });
    let gold_gained = |st: &mut State, hero: u8, amount: u8, reason: &'static str| {
        let gold = &mut st.heroes[hero as usize].gold;
        *gold = gold.saturating_add(u16::from(amount));
        let actor = st.hero_entity(hero);
        st.emit(|| {
            GameEvent::new(EventType::GoldGained)
                .actor(actor)
                .meta("amount", amount as i32)
                .meta("reason", reason)
        });
    };
    match st.entities[victim as usize].kind {
        EntityKind::Hero(h) | EntityKind::HeroPiece { hero: h } => {
            crate::engine::phases::resolve_current_card(st, h);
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
            let penalty = penalty + has_bounty as u8;
            if let Some(k) = killer_hero {
                gold_gained(st, k, kill_gold, "kill");
            }
            if let Some(kt) = killer.and_then(|k| st.team_of(game, k)) {
                for ally in 0..st.heroes.len() as u8 {
                    if game.heroes[ally as usize].team == kt && Some(st.hero_entity(ally)) != killer
                    {
                        gold_gained(st, ally, assist_gold * assist_multiplier, "assist");
                    }
                }
            }
            let team = game.heroes[h as usize].team;
            let remaining = st.lives[team.index()].saturating_sub(penalty);
            st.lives[team.index()] = remaining;
            st.emit(|| {
                GameEvent::new(EventType::LifeCounterChanged)
                    .meta("team", team)
                    .meta("change", -(penalty as i32))
                    .meta("remaining", remaining as i32)
            });
            if remaining == 0 {
                let mut steps = remove;
                steps.push(
                    Step::TriggerGameOver {
                        winner: Winner::Team(team.other()),
                        condition: Victory::Annihilation,
                    }
                    .into(),
                );
                return StepResult::then(steps);
            }
        }
        EntityKind::Minion { kind, .. } => {
            st.ctx.set(Key::LastDefeatedMinionId, Val::Entity(victim));
            if let Some(k) = killer_hero {
                gold_gained(st, k, minion_value(kind), "minion_kill");
            }
            award_minion_defeat_bounties(game, st, victim);
        }
        // Nenhuma seleção oferece ficha nem Turret como vítima.
        EntityKind::Token(_) | EntityKind::Turret => panic!("derrota de ficha"),
    }
    StepResult::then(remove)
}

/// A derrota de uma peça (ou do herói de várias peças): o herói dono e as peças dele no
/// tabuleiro, que saem todas. `None`: derrota velha (a peça, ou o herói sem nenhuma, já está
/// fora do tabuleiro) e nada acontece.
#[cold]
#[inline(never)]
fn multi_piece_victim(
    game: &Game,
    st: &State,
    victim: EntityId,
) -> Option<(EntityId, Vec<EntityId>)> {
    let (hero, is_piece) = match st.entities[victim as usize].kind {
        EntityKind::HeroPiece { hero } => (hero, true),
        EntityKind::Hero(h) => (h, false),
        _ => return None,
    };
    if is_piece && st.pos[victim as usize].is_none() {
        return None;
    }
    let owner = st.hero_entity(hero);
    if !is_piece {
        // O herói em si como vítima (não uma peça): sai só ele, que nem está no tabuleiro.
        return st
            .has_board_presence(game, hero)
            .then(|| (owner, Vec::new()));
    }
    Some((owner, st.piece_ids(game, hero)))
}

/// `SpendAdditionalLifeCounterStep`: a vítima (um herói) gasta mais `amount` vidas do time dela
/// (a Tear do Ursafar). Sem herói na chave ou no jogo, nada acontece; sem vidas, o time perde:
/// o evento de fim sai aqui e o `TriggerGameOverStep` encerra a partida.
pub fn spend_additional_life_counter(
    victim_key: Key,
    amount: u8,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(victim) = st.ctx.entity(victim_key) else {
        return StepResult::done();
    };
    let Some(hero) = st.hero_of(victim) else {
        return StepResult::done();
    };
    let team = game.heroes[hero as usize].team;
    let remaining = st.lives[team.index()].saturating_sub(amount);
    st.lives[team.index()] = remaining;
    st.emit(|| {
        GameEvent::new(EventType::LifeCounterChanged)
            .target(victim)
            .meta("team", team)
            .meta("change", -(amount as i32))
            .meta("remaining", remaining as i32)
            .meta("reason", "additional_life_counter")
    });
    if remaining > 0 {
        return StepResult::done();
    }
    let winner = team.other();
    st.emit(|| {
        GameEvent::new(EventType::GameOver)
            .meta("reason", "annihilation")
            .meta("winning_team", winner)
    });
    StepResult::then(vec![
        Step::TriggerGameOver {
            winner: Winner::Team(winner),
            condition: Victory::Annihilation,
        }
        .into(),
    ])
}

/// `RestoreSpentLifeCounterStep` (Energy Drain, do Gydion): o time do herói recupera até `amount`
/// vidas, sem passar das que tinha no começo da partida.
#[inline(never)]
pub fn restore_spent_life_counter(hero: u8, amount: u8, game: &Game, st: &mut State) -> StepResult {
    let team = game.heroes[hero as usize].team;
    let missing = i32::from(game.starting_lives) - i32::from(st.lives[team.index()]);
    let restored = i32::from(amount).min(missing);
    if restored <= 0 {
        return StepResult::done();
    }
    let remaining = st.lives[team.index()].saturating_add(restored as u8);
    st.lives[team.index()] = remaining;
    let actor = st.hero_entity(hero);
    st.emit(|| {
        GameEvent::new(EventType::LifeCounterChanged)
            .actor(actor)
            .meta("team", team)
            .meta("change", restored)
            .meta("remaining", i32::from(remaining))
            .meta("reason", "life_counter_restored")
    });
    StepResult::done()
}

/// A `condition` do `TriggerGameOverStep`: como a partida acabou.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Victory {
    /// Um time ficou sem vidas.
    Annihilation,
    /// A onda chegou ao trono.
    LanePush,
    /// A última onda foi empurrada.
    LastPush,
    /// O Cutter chegou a 13 moedas com a A Fistful of Coins.
    AFistfulOfCoins,
    /// A mesa zerou as vidas de um time por override (`set_life_counters`).
    OverrideLifeCounters,
    /// O Gydion lançou o terceiro Wish.
    Wish,
}

impl Victory {
    pub fn name(self) -> &'static str {
        match self {
            Victory::Annihilation => "ANNIHILATION",
            Victory::LanePush => "LANE_PUSH",
            Victory::LastPush => "LAST_PUSH",
            Victory::AFistfulOfCoins => "A_FISTFUL_OF_COINS",
            Victory::OverrideLifeCounters => "override_life_counters",
            Victory::Wish => "WISH",
        }
    }
}

/// Quem venceu (`winner` ou `individual_winner_id` do `TriggerGameOverStep`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Winner {
    Team(Team),
    /// Um herói sozinho: o índice em `Game::heroes`.
    Hero(u8),
}

/// `TriggerGameOverStep`: para a partida e esvazia a pilha.
pub fn trigger_game_over(winner: Winner, condition: Victory, st: &mut State) -> StepResult {
    match winner {
        Winner::Team(team) => st.winner = Some(team),
        Winner::Hero(hero) => st.individual_winner = Some(hero),
    }
    st.phase = Phase::GameOver;
    st.stack.clear();
    st.emit(|| {
        let event = GameEvent::new(EventType::GameOver);
        match winner {
            Winner::Team(team) => event.meta("winner", team).meta("winner_type", "TEAM"),
            Winner::Hero(hero) => event
                .meta("winner", V::Hero(hero))
                .meta("winner_type", "HERO"),
        }
        .meta("condition", condition.name())
    });
    StepResult::done()
}

/// `DiscardCardStep` (da mão; da mesa se não estiver na mão).
pub fn discard_card(card: CardId, h: u8, game: &Game, st: &mut State) -> StepResult {
    let hero = &mut st.heroes[h as usize];
    if let Some(i) = hero.hand.iter().position(|c| *c == card) {
        hero.hand.remove(i);
        st.ctx.set(Key::DiscardSource, Val::Str("HAND"));
    } else if hero.current == Some(card) {
        hero.current = None;
        st.ctx.set(Key::DiscardSource, Val::Str("current_turn"));
    } else if let Some(slot) = hero.played.iter_mut().find(|c| **c == Some(card)) {
        *slot = None;
        // Carta jogada que ainda não resolveu conta como a do turno (a Battle Fury só vale
        // para carta resolvida).
        let resolved = st.cards[card as usize].state == CardState::Resolved;
        st.ctx.set(
            Key::DiscardSource,
            Val::Str(if resolved { "PLAYED" } else { "current_turn" }),
        );
    } else {
        return StepResult::done();
    }
    hero.discard.push(card);
    if game.tracks_turn_discards {
        // `turn_discard_log`: lido pelas cartas que devolvem "tudo que foi descartado neste turno".
        hero.turn_discards.push(card);
    }
    st.cards[card as usize].set_state(CardState::Discard);
    st.cards[card as usize].facedown = false;
    // O descarte é público, mesmo o de uma carta que estava virada para baixo.
    st.record_reveal(game, h, card);
    crate::engine::active::expire_by_card(st, card);
    st.ctx.set(Key::DiscardedCardId, Val::Card(card));
    st.ctx
        .set(Key::DiscardedCardOwnerId, Val::Entity(st.hero_entity(h)));
    StepResult::then(vec![
        Step::CheckPassiveAbilities {
            trigger: Trigger::AfterCardDiscard,
            hero: Some(h),
        }
        .into(),
    ])
}

/// `record_defeat`: cada derrota de verdade do turno, em ordem, como [vítima, quem derrotou].
fn record_defeat(st: &mut State, victim: EntityId, killer: Option<EntityId>) {
    let mut log = match st.ctx.remove(Key::DefeatLog) {
        Some(Val::List(l)) => l,
        _ => Vec::new(),
    };
    log.push(Val::List(vec![
        Val::Entity(victim),
        killer.map_or(Val::None, Val::Entity),
    ]));
    st.ctx.set(Key::DefeatLog, Val::List(log));
}

/// `Minion.value`: as moedas da derrota.
fn minion_value(kind: MinionType) -> u8 {
    if kind == MinionType::Heavy { 4 } else { 2 }
}

/// Os MINION_PROTECTION ativos que cobrem o lacaio, na ordem da lista (sem imunidade).
fn minion_protections<'a>(
    game: &'a Game,
    st: &'a State,
    minion: EntityId,
) -> impl Iterator<Item = &'a crate::engine::active::ActiveEffect> {
    let EntityKind::Minion { kind, .. } = st.entities[minion as usize].kind else {
        unreachable!()
    };
    st.active_effects.iter().filter(move |e| {
        e.effect_type == EffectType::MinionProtection
            && crate::engine::active::is_effect_active(e, st)
            && crate::engine::active::is_unit_in_effect_scope(game, st, e, minion)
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
    st.ctx.set(Key::LastDefeatedMinionId, Val::Entity(minion));
    record_defeat(st, minion, killer);
    st.emit(|| {
        GameEvent::new(EventType::UnitDefeated)
            .actor(killer)
            .target(minion)
    });
    let EntityKind::Minion { kind, .. } = st.entities[minion as usize].kind else {
        unreachable!()
    };
    if let Some(k) = killer.and_then(|k| st.hero_of(k)) {
        let reward = minion_value(kind);
        let gold = &mut st.heroes[k as usize].gold;
        *gold = gold.saturating_add(u16::from(reward));
        st.emit(|| {
            GameEvent::new(EventType::GoldGained)
                .actor(killer)
                .meta("amount", reward as i32)
                .meta("reason", "minion_kill")
        });
    }
}

/// `EffectManager.award_minion_defeat_bounties`: sem nenhum MINION_DEFEAT_BOUNTY no jogo (quase
/// sempre) não há o que pagar, e a conta fica fora do caminho quente.
fn award_minion_defeat_bounties(game: &Game, st: &mut State, minion: EntityId) {
    if crate::engine::active::has_type(st, EffectType::MinionDefeatBounty) {
        award_minion_defeat_bounties_slow(game, st, minion);
    }
}

/// `EffectManager.award_minion_defeat_bounties` (Mark for Death, Hunting Season): cada efeito
/// MINION_DEFEAT_BOUNTY ativo paga 1 moeda a quem o criou quando um lacaio inimigo dele, ainda
/// no tabuleiro, é derrotado no raio. Vale a derrota de qualquer jogador; o raio sai da casa
/// atual de quem tem o efeito e cada efeito paga no máximo `max_value` vezes.
#[inline(never)]
fn award_minion_defeat_bounties_slow(game: &Game, st: &mut State, minion: EntityId) {
    let Some(minion_tile) = st.pos[minion as usize] else {
        return;
    };
    for i in 0..st.active_effects.len() {
        let e = &st.active_effects[i];
        if e.effect_type != EffectType::MinionDefeatBounty
            || !crate::engine::active::is_effect_active(e, st)
            || e.max_value.unwrap_or(0) <= 0
        {
            continue;
        }
        let beneficiary = e.protected_unit();
        let (Some(hero), Some(bene_tile)) = (st.hero_of(beneficiary), st.pos[beneficiary as usize])
        else {
            continue;
        };
        // Só o lacaio inimigo de quem tem o efeito conta.
        if st.team_of(game, minion) == st.team_of(game, beneficiary) {
            continue;
        }
        let distance = crate::engine::topology::distance(
            game,
            st,
            game.board.tile(bene_tile).hex,
            game.board.tile(minion_tile).hex,
            &[],
        );
        if distance > e.scope.range {
            continue;
        }
        let gold = &mut st.heroes[hero as usize].gold;
        *gold = gold.saturating_add(1);
        st.active_effects[i].max_value = e.max_value.map(|m| m - 1);
        st.emit(|| {
            GameEvent::new(EventType::GoldGained)
                .actor(beneficiary)
                .target(minion)
                .meta("amount", 1)
                .meta("reason", "minion_defeat_bounty")
        });
    }
}

/// O ramo `sacrifice_origin_token` do `CheckMinionProtectionStep`: a ficha de origem (o Totem)
/// sai do tabuleiro e o lacaio não é derrotado (sem moedas, sem registro de derrota). `None`
/// se a origem não é uma ficha no tabuleiro: a próxima proteção tenta.
#[inline(never)]
fn sacrifice_totem(
    protection: &crate::engine::active::ActiveEffect,
    protector: u8,
    minion: EntityId,
    game: &Game,
    st: &mut State,
) -> Option<StepResult> {
    let token = protection.scope.origin?;
    if !matches!(st.entities[token as usize].kind, EntityKind::Token(_)) {
        return None;
    }
    let (from, removed) = crate::engine::steps::markers::remove_token_from_board(st, token)?;
    let actor = st.hero_entity(protector);
    st.emit(|| {
        GameEvent::new(EventType::TokenRemoved)
            .actor(actor)
            .target(token)
            .from(game.board.tile(from).hex)
            .meta("effects_removed", removed)
    });
    let effect = protection.id;
    st.emit(|| {
        GameEvent::new(EventType::MinionProtected)
            .actor(actor)
            .target(minion)
            .meta("sacrificed_token_id", V::Unit(token))
            .meta("effect_id", V::Effect(effect))
    });
    Some(StepResult::done())
}

/// `CheckMinionProtectionStep` (`steps/combat.py`): quem protege pode descartar uma carta da
/// cor pedida para o lacaio não sair do tabuleiro; o Totem (Tali) gasta a ficha em vez da carta.
pub fn check_minion_protection(
    minion: EntityId,
    killer: Option<EntityId>,
    tried: &[u16],
    base: &mut Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let try_next = |id: u16| {
        let mut tried = tried.to_vec();
        tried.push(id);
        StepResult::then(vec![
            Step::CheckMinionProtection {
                minion,
                killer,
                tried,
            }
            .into(),
        ])
    };
    // O sacrifício do Totem substitui a derrota antes de qualquer proteção que descarta carta
    // (`candidates.sort(key=lambda e: not e.sacrifice_origin_token)`, estável).
    let protection = {
        let mut untried = minion_protections(game, st, minion).filter(|e| !tried.contains(&e.id));
        match untried.next() {
            Some(f) if !f.sacrifice_origin_token => untried
                .find(|e| e.sacrifice_origin_token)
                .or(Some(f))
                .cloned(),
            other => other.cloned(),
        }
    };
    let Some(protection) = protection else {
        minion_defeat(st, minion, killer);
        award_minion_defeat_bounties(game, st, minion);
        return StepResult::then(vec![
            Step::RemoveUnit {
                unit: UnitRef::Id(minion),
            }
            .into(),
        ]);
    };
    let Some(protector) = st.hero_of(protection.source) else {
        return try_next(protection.id);
    };
    if protection.sacrifice_origin_token {
        return sacrifice_totem(&protection, protector, minion, game, st)
            .unwrap_or_else(|| try_next(protection.id));
    }
    let qualifying: Vec<CardId> = st.heroes[protector as usize]
        .hand
        .iter()
        .copied()
        .filter(|c| {
            game.cards[*c as usize]
                .color
                .is_some_and(|col| protection.allowed_discard_colors.contains(&col))
        })
        .collect();
    if qualifying.is_empty() {
        return try_next(protection.id);
    }
    let Some(sel) = base.pending.take() else {
        // O texto de cada opção é o nome da carta.
        let name = |c: &CardId| OptionInfo::new(Prompt::with("{}", &[V::CardName(*c)]));
        let req = Request::new(
            ReqKind::SelectCard,
            Player::Hero(protector),
            Prompt::with("Discard a card to protect {}?", &[V::Unit(minion)]),
            qualifying.iter().map(|c| Sel::Card(*c)).collect(),
        )
        .skippable(true)
        .live(st, |r| r.info(qualifying.iter().map(name)));
        return st.ask(req);
    };
    match sel {
        Sel::Card(c) if qualifying.contains(&c) => {
            minion_defeat(st, minion, killer);
            let source = protection.source;
            st.emit(|| {
                GameEvent::new(EventType::MinionProtected)
                    .actor(source)
                    .target(minion)
                    .meta("discarded_card_id", V::Card(c))
                    .meta("effect_id", V::Effect(protection.id))
            });
            StepResult::then(vec![
                Step::DiscardCard {
                    card: CardRef::Id(c),
                    hero: HeroRef::Id(protector),
                }
                .into(),
            ])
        }
        _ => try_next(protection.id),
    }
}
