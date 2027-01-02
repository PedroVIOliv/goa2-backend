//! The foundation pieces that no recorded game exercises yet, tested directly. This
//! checks what the code does against a reading of Python, not against Python running: the
//! real parity check comes with the games of the heroes that use each piece.

use goa2::data::{Action, Stat};
use goa2::domain::board::{Board, MinionType, SpawnKind};
use goa2::domain::state::{EntityId, EntityKind, Game, GameType, State, create_game};
use goa2::engine::active::{
    ActiveEffect, AffectsFilter, DurationType, EffectScope, EffectType, Shape, create_effect,
};
use goa2::engine::combat::is_immune_to_actor;
use goa2::engine::context::{Key, Val};
use goa2::engine::filters::{Cand, Filter};
use goa2::engine::rules::{can_perform_action, is_terrain_hex};
use goa2::engine::steps::selection::MultiSelect;
use goa2::engine::steps::utility::{Comparison, CountStep, ForEach};
use goa2::engine::steps::{SelectStep, Step};
use goa2::engine::{Choice, ReqKind, Sel, UnitRef, process_stack, submit_input};

/// A new game with the red team's first hero acting.
fn game(red: &[&str], blue: &[&str]) -> (Game, State) {
    let heroes = goa2::data::heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    let (game, mut st) = create_game(board, &heroes, red, blue, GameType::Long, 1).unwrap();
    st.current_actor = Some(st.hero_entity(0));
    (game, st)
}

/// Puts the unit on an empty tile next to `near`.
fn put_next_to(game: &Game, st: &mut State, unit: EntityId, near: EntityId) {
    let spot = game.board.neighbors[st.pos[near as usize].unwrap() as usize]
        .iter()
        .flatten()
        .copied()
        .find(|t| st.occupant[*t as usize].is_none() && !game.board.tile(*t).terrain)
        .unwrap();
    st.place(unit, spot);
}

fn run(game: &Game, st: &mut State, steps: Vec<Step>) {
    st.stack.extend(steps.into_iter().rev().map(Into::into));
    process_stack(game, st);
}

/// Value and movement auras come from the table exported from Python, with no code in the hero.
#[test]
fn auras_come_from_the_exported_table() {
    // Xargatha, Metamorphosis: +1 movement per adjacent enemy, and crosses obstacles.
    let (g, mut st) = game(&["Xargatha"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let movement = |st: &State| goa2::engine::rules::computed_stat(&g, st, me, Stat::Movement, 3);
    assert_eq!(movement(&st), 3, "the ultimate only applies at level 8");
    st.heroes[0].level = 8;
    let alone = movement(&st);
    put_next_to(&g, &mut st, brogan, me);
    assert_eq!(movement(&st), alone + 1);
    let ultimate = g.heroes[0].ultimate.unwrap();
    assert!(g.effect(ultimate).unwrap().moves_through_obstacles);

    // Trinkets, Unlimited Firepower: +1 range, fixed.
    let (g, mut st) = game(&["Trinkets"], &["Brogan"]);
    let me = st.hero_entity(0);
    st.heroes[0].level = 8;
    assert_eq!(
        goa2::engine::rules::computed_stat(&g, &st, me, Stat::Range, 2),
        3
    );

    // Sabina, Big Sodding Gun: +2 attack, only with a basic attack card in play.
    let (g, mut st) = game(&["Sabina"], &["Brogan"]);
    let me = st.hero_entity(0);
    st.heroes[0].level = 8;
    let attack = |st: &State| goa2::engine::rules::computed_stat(&g, st, me, Stat::Attack, 4);
    assert_eq!(
        attack(&st),
        4,
        "with no card this turn, the aura does not apply"
    );
    let basic = |c: &u16| goa2::engine::rules::is_basic(&g, *c);
    let attacks = |c: &u16| g.cards[*c as usize].primary_action == Some(goa2::data::Action::Attack);
    let hand = st.heroes[0].hand.clone();
    st.heroes[0].current = hand.iter().copied().find(|c| basic(c) && attacks(c));
    assert_eq!(attack(&st), 6);
    st.heroes[0].current = hand.iter().copied().find(|c| !basic(c) && attacks(c));
    assert_eq!(attack(&st), 4, "an attack card that is not basic");
}

/// F10: the active-effect queries that the recorded games do not exercise visibly.
/// (Misa's create the AREA_STAT_MODIFIER, but she is not attacked in the same turn: the parity check
/// passes even with the query ignoring the value.)
#[test]
fn active_effect_queries_without_a_game() {
    let (g, mut st) = game(&["Misa"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let effect = |effect_type: EffectType, stat_type: Option<Stat>| {
        let scope = EffectScope {
            shape: Shape::Point,
            range: 0,
            origin: Some(me),
            affects: AffectsFilter::SelfOnly,
        };
        ActiveEffect {
            source: me,
            stat_type,
            stat_value: 3,
            is_active: true,
            ..ActiveEffect::new(effect_type, scope, DurationType::ThisTurn)
        }
    };
    // AREA_STAT_MODIFIER (Matter of Honor's defense): +3 only for Misa, only this turn.
    let defense =
        |st: &State, unit| goa2::engine::rules::computed_stat(&g, st, unit, Stat::Defense, 3);
    let boost = effect(EffectType::AreaStatModifier, Some(Stat::Defense));
    create_effect(&g, &mut st, boost);
    assert_eq!(defense(&st, me), 6);
    assert_eq!(defense(&st, brogan), 3);
    st.turn += 1;
    assert_eq!(defense(&st, me), 3, "the effect is from this turn");
    st.turn -= 1;

    // DOUBLE_ITEMS: the item bonus of whoever created the effect counts double.
    let attack = |st: &State| goa2::engine::rules::computed_stat(&g, st, me, Stat::Attack, 2);
    st.heroes[0].items.push((Stat::Attack, 1));
    assert_eq!(attack(&st), 3);
    create_effect(&g, &mut st, effect(EffectType::DoubleItems, None));
    assert_eq!(attack(&st), 4);

    // IMMUNITY_ENEMY_ACTIONS: immune to enemy actions, not to their own.
    assert!(!is_immune_to_actor(&g, &st, me, Some(brogan)));
    create_effect(&g, &mut st, effect(EffectType::ImmunityEnemyActions, None));
    assert!(is_immune_to_actor(&g, &st, me, Some(brogan)));
    assert!(!is_immune_to_actor(&g, &st, me, Some(me)));
}

/// `CountMatchFilter` counts the units around the candidate tile: no tile has nine enemies next to it, and the
/// ones with an enemy next to them pass a count of one.
#[test]
fn count_match_counts_the_enemies_next_to_a_tile() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    put_next_to(&g, &mut st, brogan, me);
    let one =
        Filter::count_match(vec![Filter::near_candidate(1), Filter::enemy()], 1).bind(&g, &st);
    assert!((0..g.board.tiles.len() as u16).any(|t| one.check(&g, &st, Cand::Tile(t))));
    let nine = Filter::count_match(vec![Filter::near_candidate(1), Filter::enemy()], 9);
    let nine = nine.bind(&g, &st);
    assert!((0..g.board.tiles.len() as u16).all(|t| !nine.check(&g, &st, Cand::Tile(t))));
}

/// `CountStep`, `CollectUnitsStep` and `ForEachStep`: count, collect and iterate.
#[test]
fn count_collect_and_for_each() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let enemies = || vec![Filter::enemy()];
    run(
        &g,
        &mut st,
        vec![
            CountStep::units(enemies(), Key::DiscardCount).into(),
            CountStep::collect(enemies(), Key::ClearTargets),
            // For each enemy, stores it in a second list: the order must be the same.
            ForEach::new(
                Key::ClearTargets,
                Key::VictimId,
                vec![
                    Step::RecordTarget {
                        input_key: Key::VictimId,
                        output_list_key: Key::DefeatLog,
                    }
                    .into(),
                ],
            )
            .into(),
        ],
    );
    let Some(Val::List(collected)) = st.ctx.get(Key::ClearTargets).cloned() else {
        panic!("no list")
    };
    assert!(collected.len() > 1, "Brogan and his minions");
    // Python's defaults differ: `CountStep` counts the immune and `CollectUnitsStep` removes
    // them. The immune one here is the heavy minion, protected while there is another minion of its own in the zone.
    assert_eq!(
        st.ctx.get(Key::DiscardCount),
        Some(&Val::Int(collected.len() as i64 + 1))
    );
    assert_eq!(st.ctx.get(Key::DefeatLog), Some(&Val::List(collected)));
}

/// `MultiSelectStep`: one request per choice, without repeating whoever was already chosen, and "DONE" closes.
#[test]
fn multi_select_asks_until_done() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let select = MultiSelect::units("Pick ({}/{})", Key::ClearTargets, 3, vec![Filter::enemy()]);
    run(&g, &mut st, vec![select.into()]);
    let first = st.request.clone().unwrap();
    assert_eq!(first.kind, ReqKind::SelectUnit);
    assert!(first.can_skip, "the minimum is 0: it can finish early");
    let pick = first.options[0];
    submit_input(&mut st, pick).unwrap();
    process_stack(&g, &mut st);
    let second = st.request.clone().unwrap();
    assert_eq!(second.options.len(), first.options.len() - 1);
    assert!(!second.options.contains(&pick));
    submit_input(&mut st, Sel::Choice(Choice::Done)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_none());
    let Sel::Entity(picked) = pick else { panic!() };
    assert_eq!(
        st.ctx.get(Key::ClearTargets),
        Some(&Val::List(vec![Val::Entity(picked)]))
    );
}

/// The small context steps: distance, type, sum, combination and the tile behind the target.
#[test]
fn small_context_steps() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    put_next_to(&g, &mut st, brogan, me);
    st.ctx.set(Key::VictimId, Val::Entity(brogan));
    run(
        &g,
        &mut st,
        vec![
            Step::CheckDistance {
                unit_a: UnitRef::Id(me),
                unit_b: UnitRef::Key(Key::VictimId),
                operator: Comparison::Le,
                threshold: 1,
                output_key: Key::CanRepeat,
            },
            Step::CheckUnitType {
                unit: UnitRef::Key(Key::VictimId),
                expected: goa2::engine::filters::UnitKind::Hero,
                output_key: Key::TargetIsHero,
            },
            Step::CombineBooleanContext {
                key_a: Key::CanRepeat,
                key_b: Key::TargetIsHero,
                output_key: Key::HeroDied,
                and: true,
            },
            Step::AddContextValue {
                key: Key::DiscardCount,
                amount: 2,
            },
            Step::AddContextValue {
                key: Key::DiscardCount,
                amount: 3,
            },
            Step::ComputeHex {
                origin_key: None,
                target_key: Key::VictimId,
                scale: 1,
                output_key: Key::TargetHex,
            },
            // With no attack in this key, nobody was defeated.
            Step::CheckTargetDefeated {
                target_key: Key::VictimId1,
                output_key: Key::HasDiscard,
                by_actor: false,
            },
        ],
    );
    assert_eq!(st.ctx.get(Key::CanRepeat), Some(&Val::Bool(true)));
    assert_eq!(st.ctx.get(Key::TargetIsHero), Some(&Val::Bool(true)));
    assert_eq!(st.ctx.get(Key::HeroDied), Some(&Val::Bool(true)));
    assert_eq!(st.ctx.get(Key::DiscardCount), Some(&Val::Int(5)));
    assert_eq!(st.ctx.get(Key::HasDiscard), Some(&Val::Bool(false)));
    // The computed tile is in line with the two, 2 from whoever acts.
    let hex = |e: EntityId| g.board.tile(st.pos[e as usize].unwrap()).hex;
    let Some(Val::Hex(behind)) = st.ctx.get(Key::TargetHex) else {
        panic!("no tile")
    };
    assert_eq!(hex(me).distance(*behind), 2);
    assert_eq!(hex(brogan).distance(*behind), 1);
}

/// Sabina, Big Sodding Gun (level 8): pushing an enemy hero makes them discard or be defeated.
/// Pushing a minion, or an allied hero, does nothing; below level 8, neither.
#[test]
fn big_sodding_gun_punishes_a_pushed_enemy_hero() {
    let push = |level: u8, target: &dyn Fn(&Game, &mut State) -> EntityId| {
        let (g, mut st) = game(&["Sabina"], &["Brogan"]);
        st.heroes[0].level = level;
        let target = target(&g, &mut st);
        st.ctx.set(Key::VictimId, Val::Entity(target));
        run(
            &g,
            &mut st,
            vec![Step::PushUnit {
                target_key: Key::VictimId,
                distance_key: None,
                distance: 1,
                collision_key: None,
                source_key: None,
                ignore_obstacles: false,
            }],
        );
        st.request.map(|r| (r.kind, r.player))
    };
    let enemy_hero = |g: &Game, st: &mut State| {
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        put_next_to(g, st, brogan, me);
        brogan
    };
    let enemy_minion = |g: &Game, st: &mut State| {
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let minion = (0..st.entities.len() as EntityId)
            .find(|e| st.hero_of(*e).is_none() && st.team_of(g, *e) == st.team_of(g, brogan))
            .unwrap();
        put_next_to(g, st, minion, me);
        minion
    };
    let asked = Some((ReqKind::SelectCard, goa2::engine::Player::Hero(1)));
    assert_eq!(push(8, &enemy_hero), asked);
    assert_eq!(
        push(7, &enemy_hero),
        None,
        "the ultimate only applies at level 8"
    );
    assert_eq!(push(8, &enemy_minion), None, "a minion does not count");
}

/// `AdjacentToObstaclesFilter` (Brynn): counts the 6 neighbors that are terrain, unit, token or
/// map edge; the Over the Top ultimate (level 8, face up) makes every enemy hero
/// pass the filter, and the minion only by geography.
#[test]
fn adjacent_to_obstacles_and_over_the_top() {
    let (g, mut st) = game(&["Brynn"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let obstacles = |st: &State, t: u16| {
        g.board.neighbors[t as usize]
            .iter()
            .filter(|n| {
                n.is_none_or(|n| g.board.tile(n).terrain || st.occupant[n as usize].is_some())
            })
            .count()
    };
    let free =
        |st: &State, t: &u16| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain;
    let tiles = 0..g.board.tiles.len() as u16;
    let with = |n: usize| {
        tiles
            .clone()
            .find(|t| free(&st, t) && obstacles(&st, *t) == n)
    };
    let (open, wall, tight) = (with(0).unwrap(), with(2).unwrap(), with(3).unwrap());
    let at_least = |n: u8, st: &State, c: Cand| {
        Filter::AdjacentToObstacles { min_count: n }
            .bind(&g, st)
            .check(&g, st, c)
    };
    let passes = |st: &State, e: EntityId| at_least(3, st, Cand::Entity(e));
    st.place(brogan, open);
    assert!(!passes(&st, brogan));
    st.place(brogan, tight);
    assert!(passes(&st, brogan), "3 obstacles is the minimum");
    st.place(brogan, wall);
    assert!(!passes(&st, brogan), "2 is not enough");
    assert!(at_least(2, &st, Cand::Entity(brogan)));
    // The tile is also a candidate, measured the same way.
    assert!(at_least(3, &st, Cand::Tile(tight)));

    // Over the Top: level 8 and the ultimate face up.
    let ultimate = g.heroes[0].ultimate.unwrap();
    st.place(brogan, open);
    st.heroes[0].level = 8;
    st.cards[ultimate as usize].facedown = true;
    assert!(!passes(&st, brogan), "the ultimate is face down");
    st.cards[ultimate as usize].facedown = false;
    assert!(passes(&st, brogan), "an enemy hero passes anywhere");
    assert!(!passes(&st, me), "the hero itself is not an enemy");
    let minion = (0..st.entities.len() as EntityId)
        .find(|e| st.pos[*e as usize].is_some() && st.hero_of(*e).is_none())
        .unwrap();
    let minion_tile = st.pos[minion as usize].unwrap();
    assert_eq!(passes(&st, minion), obstacles(&st, minion_tile) >= 3);
    st.heroes[0].level = 7;
    assert!(!passes(&st, brogan), "below level 8 it does not apply");
}

/// Wasp, Static Barrier (`STATIC_BARRIER`): an enemy hero outside the radius sees the tiles inside
/// as an obstacle; an enemy hero inside the radius sees those outside. An ally, a minion and an effect from another
/// turn are not affected.
#[test]
fn static_barrier_turns_empty_hexes_into_obstacles_for_enemy_heroes() {
    let (g, mut st) = game(&["Wasp"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let minion = (0..st.entities.len() as EntityId)
        .find(|e| st.hero_of(*e).is_none() && st.team_of(&g, *e) == st.team_of(&g, brogan))
        .unwrap();
    let hex = |t: u16| g.board.tile(t).hex;
    let origin = st.pos[me as usize].unwrap();
    // A free tile `d` tiles from Wasp.
    let free_at = |st: &State, d: u8| {
        (0..g.board.tiles.len() as u16)
            .find(|t| {
                st.occupant[*t as usize].is_none()
                    && !g.board.tile(*t).terrain
                    && hex(*t).distance(hex(origin)) == d
            })
            .unwrap()
    };
    let (near, far) = (free_at(&st, 1), free_at(&st, 5));
    let scope = EffectScope {
        shape: Shape::Global,
        range: 0,
        origin: None,
        affects: AffectsFilter::EnemyHeroes,
    };
    let barrier = ActiveEffect {
        source: me,
        is_active: true,
        barrier_radius: 2,
        barrier_origin: Some(me),
        ..ActiveEffect::new(EffectType::StaticBarrier, scope, DurationType::ThisTurn)
    };
    let obstacle =
        |st: &State, tile, actor| goa2::engine::rules::is_obstacle_for_actor(&g, st, tile, actor);
    // Without the effect, no empty tile is an obstacle.
    st.place(brogan, far);
    assert!(!obstacle(&st, near, Some(brogan)));
    create_effect(&g, &mut st, barrier);
    // Brogan outside the radius: the inside one is an obstacle, the outside one is not.
    assert!(obstacle(&st, near, Some(brogan)));
    assert!(!obstacle(&st, free_at(&st, 4), Some(brogan)));
    // With no actor, whoever acts counts (Wasp, ally of the effect).
    assert!(!obstacle(&st, near, None));
    // Wasp and the minion are not affected.
    assert!(!obstacle(&st, free_at(&st, 3), Some(me)));
    assert!(!obstacle(&st, near, Some(minion)));
    // Brogan inside the radius: the outside one is an obstacle, the inside one is not.
    let inside = free_at(&st, 2);
    st.place(brogan, inside);
    assert!(obstacle(&st, free_at(&st, 4), Some(brogan)));
    assert!(!obstacle(&st, near, Some(brogan)));
    // The effect is from this turn.
    st.turn += 1;
    assert!(!obstacle(&st, free_at(&st, 4), Some(brogan)));
}

/// Wasp, Magnetic Dagger: after the attack, enemy units in the radius cannot be swapped or
/// placed by themselves or by enemy heroes (move and push stay free), this turn.
#[test]
fn magnetic_dagger_blocks_enemy_placement_and_swaps_in_radius() {
    use goa2::engine::active::DisplacementType::{Move, Place, Push, Swap};
    let (g, mut st) = game(&["Wasp"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    put_next_to(&g, &mut st, brogan, me);
    let card = g.heroes[0]
        .deck
        .clone()
        .find(|c| g.cards[*c as usize].effect_id == "magnetic_dagger")
        .unwrap();
    // A resolved card on the table (an effect is not born for a card in the hand; this one is active at once).
    st.heroes[0].hand.retain(|c| *c != card);
    st.heroes[0].played = vec![Some(card)];
    st.cards[card as usize].set_state(goa2::data::CardState::Resolved);
    let radius = goa2::effects::compute_card_stats(&g, &st, me, card)
        .radius
        .unwrap();
    // The last step of the card is the creation of the effect (the attack, before it, asks for a target).
    let steps = goa2::effects::get_steps(&g, &st, 0, card);
    st.stack.push(steps.into_iter().last().unwrap());
    process_stack(&g, &mut st);
    let can = |st: &State, actor, kind| {
        goa2::engine::rules::can_be_displaced(&g, st, brogan, actor, kind)
    };
    assert!(!can(&st, brogan, Place) && !can(&st, brogan, Swap));
    assert!(can(&st, brogan, Move) && can(&st, brogan, Push));
    assert!(
        can(&st, me, Place),
        "whoever created the effect is not blocked"
    );
    // `PlaceUnitStep` with no actor (the end-of-round displacement): whoever acts is the unit itself
    // (`current_actor_id or target_unit_id`), so Brogan is not placed inside the radius.
    let place = |st: &mut State, actor| {
        let spot = free_tile_at(&g, st, brogan, 1);
        st.current_actor = actor;
        run(
            &g,
            st,
            vec![Step::PlaceUnit {
                unit: UnitRef::Id(brogan),
                destination_key: Key::TargetHex,
                target_hex: Some(g.board.tile(spot).hex),
            }],
        );
        st.pos[brogan as usize] == Some(spot)
    };
    assert!(!place(&mut st, None), "the effect applies with no actor");
    assert!(
        place(&mut st, Some(me)),
        "the actor who owns the effect can place"
    );
    st.current_actor = Some(me);
    // Outside the radius, anything goes.
    let hex = |t: u16| g.board.tile(t).hex;
    let outside = (0..g.board.tiles.len() as u16)
        .find(|t| {
            st.occupant[*t as usize].is_none()
                && !g.board.tile(*t).terrain
                && i32::from(hex(*t).distance(hex(st.pos[me as usize].unwrap()))) > radius
        })
        .unwrap();
    st.place(brogan, outside);
    assert!(can(&st, brogan, Place) && can(&st, brogan, Swap));
}

/// Wasp, Stop/Reflect/Deflect Projectiles (`build_defense_steps`, `build_on_block_steps`): against
/// a ranged attack the block is automatic and, on Reflect, the attacker discards a card (on
/// Deflect, the attacker is not a target); against a melee attack the defense is invalid and nothing
/// happens afterwards.
#[test]
fn projectile_cards_block_only_ranged_attacks() {
    // Brogan attacks Wasp, next to him, and she defends with the card; returns what the engine asks for afterwards.
    let defend = |effect: &str, ranged: bool| {
        let (g, mut st) = game(&["Wasp"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        put_next_to(&g, &mut st, brogan, me);
        let card = g.heroes[0]
            .deck
            .clone()
            .find(|c| g.cards[*c as usize].effect_id == effect)
            .unwrap();
        st.heroes[0].hand = vec![card];
        st.cards[card as usize].facedown = false;
        st.current_actor = Some(brogan);
        st.ctx.set(Key::VictimId, Val::Entity(me));
        run(
            &g,
            &mut st,
            vec![Step::AttackSequence(Box::new(
                goa2::engine::combat::AttackSequence {
                    is_ranged: ranged,
                    target_id_key: Some(Key::VictimId),
                    ..goa2::engine::combat::AttackSequence::new(1, 3)
                },
            ))],
        );
        let req = st.request.clone().unwrap();
        assert_eq!(req.kind, ReqKind::SelectCardOrPass);
        submit_input(&mut st, Sel::Card(card)).unwrap();
        process_stack(&g, &mut st);
        let blocked = st.ctx.get(Key::BlockSucceeded).cloned();
        (st.request.clone(), blocked, brogan)
    };
    let me = goa2::engine::Player::Hero(0);
    // Reflect against a ranged attack: blocks and Wasp chooses who discards (optional).
    let (req, blocked, brogan) = defend("reflect_projectiles", true);
    assert_eq!(blocked, Some(Val::Bool(true)));
    let req = req.expect("Reflect asks for the hero who discards");
    assert_eq!((req.kind, req.player), (ReqKind::SelectUnit, me));
    assert_eq!(req.options, vec![Sel::Entity(brogan)]);
    assert!(req.can_skip);
    // Melee: the defense is invalid, the block fails and there is no "if blocked".
    let (req, blocked, _) = defend("reflect_projectiles", false);
    assert_eq!(blocked, Some(Val::Bool(false)));
    assert!(req.is_none_or(|r| r.kind != ReqKind::SelectUnit));
    // Deflect: the attacker is the only enemy hero, so there is nobody to ask.
    let (req, blocked, _) = defend("deflect_projectiles", true);
    assert_eq!(blocked, Some(Val::Bool(true)));
    assert!(req.is_none());
    // Stop Projectiles blocks and nothing else.
    let (req, blocked, _) = defend("stop_projectiles", true);
    assert_eq!(blocked, Some(Val::Bool(true)));
    assert!(req.is_none());
}

/// `PushUnitStep.collision_output_key`: stores whether the push stopped at the edge or at an obstacle.
#[test]
fn push_reports_whether_it_collided() {
    let push = |distance: i32| {
        let (g, mut st) = game(&["Wasp"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        put_next_to(&g, &mut st, brogan, me);
        st.ctx.set(Key::VictimId, Val::Entity(brogan));
        run(
            &g,
            &mut st,
            vec![Step::PushUnit {
                target_key: Key::VictimId,
                distance_key: None,
                distance,
                collision_key: Some(Key::PushCollision),
                source_key: None,
                ignore_obstacles: false,
            }],
        );
        st.ctx.get(Key::PushCollision).cloned()
    };
    assert_eq!(push(0), Some(Val::Bool(false)), "no movement, no collision");
    assert_eq!(push(60), Some(Val::Bool(true)), "the map ends earlier");
}

/// `n` empty tiles near the unit, in board order.
fn empty_hexes(g: &Game, st: &State, near: EntityId, n: usize) -> Vec<goa2::domain::board::Hex> {
    let origin = g.board.tile(st.pos[near as usize].unwrap()).hex;
    let free: Vec<_> = (g.board.py_order.iter().copied())
        .filter(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
        .map(|t| g.board.tile(t).hex)
        .filter(|h| origin.distance(*h) <= 3)
        .take(n)
        .collect();
    assert_eq!(free.len(), n);
    free
}

/// F3, tokens: place (owner, output, exhausted supply), the filter by type, move, remove and the
/// end-of-round cleanup.
#[test]
fn tokens_place_overflow_move_remove_and_clear() {
    use goa2::domain::state::TokenType;
    use goa2::engine::steps::markers::{MoveToken, PlaceToken};
    let (g, mut st) = game(&["Wuk"], &["Brogan"]);
    let me = st.hero_entity(0);
    let hexes = empty_hexes(&g, &st, me, 6);
    let tile = |h| g.board.tile_at(h).unwrap();
    let place = |st: &mut State, token_type, h| {
        st.ctx.set(Key::TargetHex, Val::Hex(h));
        let step = PlaceToken {
            output_key: Some(Key::TargetId),
            ..PlaceToken::new(token_type, Key::TargetHex)
        };
        run(&g, st, vec![step.into()]);
    };
    let trees = st.token_pool[TokenType::Tree as usize].clone();
    assert_eq!(trees.len(), 3);
    for (i, h) in hexes[..3].iter().enumerate() {
        place(&mut st, TokenType::Tree, *h);
        // Tokens come out of the supply in creation order.
        assert_eq!(st.pos[trees[i] as usize], Some(tile(*h)));
        assert_eq!(st.entities[trees[i] as usize].owner, Some(0));
        assert_eq!(st.ctx.get(Key::TargetId), Some(&Val::Entity(trees[i])));
    }
    // Occupied tile: nothing happens.
    place(&mut st, TokenType::Tree, hexes[0]);
    assert!(st.request.is_none());

    // Supply exhausted: the owner chooses which one leaves, and that is the one that goes to the new tile.
    place(&mut st, TokenType::Tree, hexes[3]);
    let request = st.request.clone().unwrap();
    assert_eq!(request.kind, ReqKind::SelectUnitOrToken);
    assert!(!request.can_skip);
    assert_eq!(
        request.prompt.render(&g, &st, &request.options),
        "Select a tree token to remove from the board."
    );
    assert_eq!(request.options.len(), 3);
    submit_input(&mut st, Sel::Entity(trees[1])).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_none());
    assert_eq!(st.pos[trees[1] as usize], Some(tile(hexes[3])));
    assert_eq!(st.occupant[tile(hexes[1]) as usize], None);

    // The filter by type.
    let passes = |f: Filter, e: EntityId| f.bind(&g, &st).check(&g, &st, Cand::Entity(e));
    assert!(passes(Filter::TokenType(Some(TokenType::Tree)), trees[0]));
    assert!(passes(Filter::TokenType(None), trees[0]));
    assert!(!passes(
        Filter::TokenType(Some(TokenType::Zombie)),
        trees[0]
    ));
    assert!(!passes(Filter::TokenType(None), me));

    // Move: up to 1 tile, to an empty tile; an occupied destination or one too far does not move.
    let from = st.pos[trees[0] as usize].unwrap();
    let step_to = g.board.neighbors[from as usize]
        .iter()
        .flatten()
        .copied()
        .find(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
        .unwrap();
    let move_to = |st: &mut State, h, range| {
        st.ctx.set(Key::TargetId, Val::Entity(trees[0]));
        st.ctx.set(Key::TargetHex, Val::Hex(h));
        let step = MoveToken::new(Key::TargetId, Key::TargetHex, range);
        run(&g, st, vec![step.into()]);
    };
    move_to(&mut st, g.board.tile(step_to).hex, 1);
    assert_eq!(st.pos[trees[0] as usize], Some(step_to));
    move_to(&mut st, hexes[3], 9);
    assert_eq!(st.pos[trees[0] as usize], Some(step_to), "tile occupied");
    move_to(&mut st, g.board.tile(step_to).hex, 0);
    assert_eq!(st.pos[trees[0] as usize], Some(step_to), "the same tile");

    // Removing takes the effects attached to the token.
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(trees[0]),
        affects: AffectsFilter::SelfOnly,
    };
    let bound = ActiveEffect {
        source: me,
        is_active: true,
        ..ActiveEffect::new(EffectType::AreaStatModifier, scope, DurationType::Passive)
    };
    create_effect(&g, &mut st, bound);
    assert_eq!(st.active_effects.len(), 1);
    let remove = Step::RemoveToken {
        token: UnitRef::Id(trees[0]),
    };
    run(&g, &mut st, vec![remove]);
    assert_eq!(st.pos[trees[0] as usize], None);
    assert!(st.active_effects.is_empty());

    // End of round: Magma leaves, Tree stays.
    place(&mut st, TokenType::Magma, hexes[4]);
    let magma = st.ctx.entity(Key::TargetId).unwrap();
    assert!(st.pos[magma as usize].is_some());
    run(&g, &mut st, vec![Step::EndPhaseCleanup]);
    assert_eq!(st.pos[magma as usize], None);
    assert!(st.pos[trees[1] as usize].is_some());
    assert!(st.pos[trees[2] as usize].is_some());
}

/// NebKher's Mind Grip copying a card that places a Totem (written with `is_immune_to_enemy_actions`):
/// the Illusion placed in its place does not inherit the immunity, but the one that comes out after discarding the excess
/// does (Python redoes the step already with the type swapped, and it stops counting as swapped).
/// Found by the hunt for Tali in `across_the_river` (the snapshot's `immune` token).
#[test]
fn mind_grip_overflow_illusion_inherits_the_written_immunity() {
    use goa2::domain::state::TokenType;
    use goa2::engine::steps::markers::PlaceToken;
    let (g, mut st) = game(&["NebKher"], &["Brogan"]);
    let me = st.hero_entity(0);
    st.ctx.set(Key::SubstitutionActorId, Val::Entity(me));
    st.ctx.set(Key::TokenTypeOverride, Val::Str("illusion"));
    let hexes = empty_hexes(&g, &st, me, 4);
    let place = |st: &mut State, h| {
        st.ctx.set(Key::TargetHex, Val::Hex(h));
        let step = PlaceToken {
            output_key: Some(Key::TargetId),
            immune: true,
            ..PlaceToken::new(TokenType::Totem, Key::TargetHex)
        };
        run(&g, st, vec![step.into()]);
    };
    let illusions = st.token_pool[TokenType::Illusion as usize].clone();
    assert_eq!(illusions.len(), 3);
    for h in &hexes[..3] {
        place(&mut st, *h);
        let placed = st.ctx.entity(Key::TargetId).unwrap();
        assert!(!st.entities[placed as usize].immune, "swap: ordinary token");
    }
    // Supply exhausted: the owner removes one, and the one that comes in its place comes out immune.
    place(&mut st, hexes[3]);
    submit_input(&mut st, Sel::Entity(illusions[1])).unwrap();
    process_stack(&g, &mut st);
    let tile = g.board.tile_at(hexes[3]).unwrap();
    assert_eq!(st.pos[illusions[1] as usize], Some(tile));
    assert!(st.entities[illusions[1] as usize].immune);
    assert!(!st.entities[illusions[0] as usize].immune);
}

/// MINION_BATTLE_EXCLUSION (Wuk's Claim Dominance): the enemy minion beside him, in the battle
/// zone, does not count in the minion battle. The recorded games create the effect, but never with a
/// minion beside at the time of the battle (the parity check passes with the reduction zeroed).
#[test]
fn minion_battle_exclusion_removes_adjacent_enemy_minions_from_the_count() {
    let (g, mut st) = game(&["Wuk"], &["Brogan"]);
    let me = st.hero_entity(0);
    let zone = st.battle_zones[0];
    run(&g, &mut st, vec![Step::MinionBattle]);
    assert!(st.request.is_none(), "the game starts tied");

    // Wuk goes to an empty tile in the zone beside a blue minion.
    let in_zone = |t: &u16| g.board.tile(*t).zone == Some(zone);
    let (minion, spot) = st.minions[1]
        .iter()
        .filter_map(|m| st.pos[*m as usize].map(|p| (*m, p)))
        .filter(|(_, p)| in_zone(p))
        .find_map(|(m, p)| {
            let free = g.board.neighbors[p as usize]
                .iter()
                .flatten()
                .copied()
                .find(|t| {
                    in_zone(t) && st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain
                })?;
            Some((m, free))
        })
        .unwrap();
    st.place(me, spot);
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(me),
        affects: AffectsFilter::SelfOnly,
    };
    let exclusion = ActiveEffect {
        source: me,
        max_value: Some(2),
        is_active: true,
        ..ActiveEffect::new(
            EffectType::MinionBattleExclusion,
            scope,
            DurationType::Passive,
        )
    };
    create_effect(&g, &mut st, exclusion);
    // Blue minions beside (the cap is 2): each one leaves the blue count.
    let adjacent = g.board.neighbors[spot as usize]
        .iter()
        .flatten()
        .filter(|t| in_zone(t))
        .filter_map(|t| st.occupant[*t as usize])
        .filter(|o| st.minions[1].contains(o))
        .count()
        .min(2);
    assert!(adjacent >= 1 && st.minions[1].contains(&minion));
    run(&g, &mut st, vec![Step::MinionBattle]);
    let request = st.request.clone().expect("blue loses the battle");
    assert_eq!(
        request.prompt.render(&g, &st, &request.options),
        format!("Team BLUE, choose a minion to remove ({adjacent} remaining).")
    );
}

/// DELAYED_TRIGGER at the end of the round (Final Embrace): the finalization steps run before the
/// minion battle, acting as whoever created the effect. The recorded games create the trigger,
/// but never with a minion beside (the mandatory selection with no candidate aborts up to the boundary).
#[test]
fn delayed_trigger_runs_its_finishing_steps_before_the_minion_battle() {
    let (g, mut st) = game(&["Xargatha"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    // An ordinary minion: the heavy one is immune while there is another minion of the team beside it.
    let minion = *st.minions[1]
        .iter()
        .find(|m| {
            matches!(
                st.entities[**m as usize].kind,
                EntityKind::Minion {
                    kind: MinionType::Melee,
                    ..
                }
            )
        })
        .unwrap();
    put_next_to(&g, &mut st, me, minion);
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: None,
        affects: AffectsFilter::AllUnits,
    };
    let trigger = ActiveEffect {
        source: me,
        is_active: true,
        finishing_steps: vec![
            SelectStep::unit(
                "Select enemy melee or ranged minion to defeat (Final Embrace)",
                Key::FinalEmbraceVictim,
                vec![Filter::enemy(), Filter::within(1)],
            )
            .into(),
            Step::DefeatUnit {
                victim: UnitRef::Key(Key::FinalEmbraceVictim),
                killer: Some(me),
                assist_multiplier: 1,
            }
            .into(),
        ],
        ..ActiveEffect::new(EffectType::DelayedTrigger, scope, DurationType::ThisRound)
    };
    create_effect(&g, &mut st, trigger);
    st.current_actor = Some(brogan);
    run(&g, &mut st, vec![Step::EndPhase]);
    let request = st.request.clone().expect("the trigger asks for the victim");
    assert_eq!(
        st.current_actor,
        Some(me),
        "whoever created the effect acts"
    );
    assert!(request.options.contains(&Sel::Entity(minion)));
    assert!(
        st.active_effects.is_empty(),
        "the effect ends before the steps"
    );
    assert!(
        st.stack
            .iter()
            .any(|f| matches!(f.step, Step::MinionBattle)),
        "the battle waits for the steps"
    );
    submit_input(&mut st, Sel::Entity(minion)).unwrap();
    process_stack(&g, &mut st);
    assert_eq!(st.pos[minion as usize], None);
}

/// Turn DELAYED_TRIGGER: with finalization steps, the turn advance waits for them
/// (`AdvanceTurnStep`), and the turn's effects only leave afterwards.
#[test]
fn delayed_trigger_of_the_turn_defers_the_turn_advance() {
    let (g, mut st) = game(&["Xargatha"], &["Brogan"]);
    let me = st.hero_entity(0);
    let scope = || EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: None,
        affects: AffectsFilter::AllUnits,
    };
    let trigger = ActiveEffect {
        source: me,
        is_active: true,
        finishing_steps: vec![
            Step::SetContextFlag {
                key: Key::HasAdjacentEnemy,
                value: Val::Int(1),
            }
            .into(),
        ],
        ..ActiveEffect::new(EffectType::DelayedTrigger, scope(), DurationType::ThisTurn)
    };
    let plain = ActiveEffect {
        source: me,
        is_active: true,
        ..ActiveEffect::new(
            EffectType::PlacementPrevention,
            scope(),
            DurationType::ThisTurn,
        )
    };
    create_effect(&g, &mut st, trigger);
    create_effect(&g, &mut st, plain);
    let turn = st.turn;
    goa2::engine::phases::end_turn(&g, &mut st);
    assert_eq!(st.turn, turn, "the turn waits for the steps");
    assert_eq!(
        st.active_effects.len(),
        2,
        "the turn's effects stay until the advance"
    );
    process_stack(&g, &mut st);
    assert!(st.ctx.truthy(Key::HasAdjacentEnemy));
    assert_eq!(st.turn, turn + 1);
    assert!(st.active_effects.is_empty());
}

/// PETRIFY (Turn into Statues): next turn, the enemy hero in the radius counts as terrain
/// and cannot move, nor travel in place of a move. The recorded games create the effect without consulting the terrain
/// (no ported filter reads `is_terrain_hex`).
#[test]
fn petrify_turns_enemy_heroes_in_radius_into_terrain_that_cannot_move() {
    let (g, mut st) = game(&["Xargatha"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    put_next_to(&g, &mut st, brogan, me);
    let statues = ActiveEffect {
        source: me,
        is_active: true,
        restrictions: [Action::Movement].into(),
        ..ActiveEffect::new(
            EffectType::Petrify,
            EffectScope {
                shape: Shape::Radius,
                range: 2,
                origin: Some(me),
                affects: AffectsFilter::EnemyHeroes,
            },
            DurationType::NextTurn,
        )
    };
    create_effect(&g, &mut st, statues);
    let terrain = |st: &State, e: EntityId| is_terrain_hex(&g, st, st.pos[e as usize].unwrap());
    let moves = |st: &State, e: EntityId, a: Action| can_perform_action(&g, st, e, a, None);
    assert!(!terrain(&st, brogan), "it only applies on the next turn");
    st.turn += 1;
    assert!(terrain(&st, brogan));
    assert!(!terrain(&st, me));
    assert!(!moves(&st, brogan, Action::Movement));
    assert!(!moves(&st, brogan, Action::FastTravel));
    assert!(moves(&st, me, Action::Movement));
    st.turn += 1;
    assert!(!terrain(&st, brogan));
}

/// `CountAdjacentEnemiesStep` (Threatening Slash and family): `max(0, adjacent enemies -
/// subtract) * multiplier`. The recorded games do not change with the bonus zeroed.
#[test]
fn count_adjacent_enemies_scales_and_never_goes_negative() {
    let (g, mut st) = game(&["Xargatha"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let count = |st: &mut State, multiplier, subtract| {
        run(
            &g,
            st,
            vec![Step::CountAdjacentEnemies {
                output_key: Key::AdjAtkBonus,
                multiplier,
                subtract,
            }],
        );
        st.ctx.get(Key::AdjAtkBonus).cloned()
    };
    assert_eq!(count(&mut st, 3, 1), Some(Val::Int(0)), "no enemy adjacent");
    put_next_to(&g, &mut st, brogan, me);
    let minion = st.minions[1][1];
    put_next_to(&g, &mut st, minion, me);
    let friend = st.minions[0][1];
    put_next_to(&g, &mut st, friend, me);
    assert_eq!(
        count(&mut st, 2, 1),
        Some(Val::Int(2)),
        "2 enemies, minus the target, times 2"
    );
    assert_eq!(count(&mut st, 1, 0), Some(Val::Int(2)));
}

/// `minion_only` and `battle_zone_only` of the spawn-point filters (Whisper, Dodger): the
/// hero point does not count as a minion's, and outside the battle zone the neighbor does not count.
#[test]
fn spawn_point_filters_count_only_minion_spawns_and_the_battle_zone() {
    let (g, st) = game(&["Xargatha"], &["Brogan"]);
    let check = |f: Filter, t: u16| f.bind(&g, &st).check(&g, &st, Cand::Tile(t));
    let kind = |t: u16| {
        g.board
            .tile(t)
            .spawn
            .map(|i| g.board.spawn_points[i as usize].kind)
    };
    let tiles = 0..g.board.tiles.len() as u16;
    let hero_spawn = tiles
        .clone()
        .find(|t| kind(*t) == Some(SpawnKind::Hero))
        .unwrap();
    let on = |minion_only| Filter::SpawnPoint {
        has_spawn_point: true,
        minion_only,
    };
    assert!(check(on(false), hero_spawn));
    assert!(!check(on(true), hero_spawn));
    let next_to = |minion_only, battle_zone_only| Filter::AdjacentSpawnPoint {
        is_empty: false,
        must_not_have: false,
        battle_zone_only,
        minion_only,
    };
    // A tile next to a minion point outside the battle zone, and no other.
    let zone_of = |t: u16| g.board.tile(t).zone;
    let outside = tiles
        .clone()
        .find(|t| {
            let spawns: Vec<u16> = g.board.neighbors[*t as usize]
                .iter()
                .flatten()
                .copied()
                .filter(|n| kind(*n).is_some())
                .collect();
            !spawns.is_empty()
                && spawns.iter().all(|n| {
                    matches!(kind(*n), Some(SpawnKind::Minion(_)))
                        && zone_of(*n).is_some_and(|z| !st.battle_zones.contains(&z))
                })
        })
        .unwrap();
    assert!(check(next_to(true, false), outside));
    assert!(!check(next_to(true, true), outside));
}

/// A straight line of `n` free tiles with no terrain on the board: the tiles, from first to last.
fn free_line(g: &Game, st: &State, n: usize) -> Vec<u16> {
    let free = |t: u16| st.occupant[t as usize].is_none() && !g.board.tile(t).terrain;
    (0..g.board.tiles.len() as u16)
        .flat_map(|t0| (0..6).map(move |dir| (t0, dir)))
        .find_map(|(t0, dir)| {
            let mut line = vec![t0];
            while line.len() < n {
                let next = g
                    .board
                    .tile_at(g.board.tile(*line.last()?).hex.neighbor(dir))?;
                line.push(next);
            }
            line.iter().all(|t| free(*t)).then_some(line)
        })
        .unwrap()
}

/// `PushUnitStep(ignore_obstacles=True)` (Blunt Force, Send Flying): goes over the
/// obstacle and stops at the last free tile; without the option, it stops at it.
#[test]
fn push_ignoring_obstacles_lands_on_the_last_free_space() {
    let push = |distance: i32, ignore_obstacles: bool| {
        let (g, mut st) = game(&["Garrus"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let line = free_line(&g, &st, 5);
        st.place(me, line[0]);
        st.place(brogan, line[1]);
        st.place(st.minions[0][0], line[2]);
        st.ctx.set(Key::VictimId, Val::Entity(brogan));
        run(
            &g,
            &mut st,
            vec![Step::PushUnit {
                target_key: Key::VictimId,
                distance_key: None,
                distance,
                collision_key: Some(Key::PushCollision),
                source_key: None,
                ignore_obstacles,
            }],
        );
        let at = line
            .iter()
            .position(|t| st.pos[brogan as usize] == Some(*t));
        (at, st.ctx.get(Key::PushCollision).cloned())
    };
    assert_eq!(push(3, true), (Some(4), Some(Val::Bool(false))));
    assert_eq!(push(3, false), (Some(1), Some(Val::Bool(true))));
    // The path ends at the obstacle: goes back to the last free tile, and counts as a collision.
    assert_eq!(push(1, true), (Some(1), Some(Val::Bool(true))));
}

/// `push_action_context`/`restore_action_context`: the nested action swaps the card's keys and
/// gives back the outer ones, including their absence.
#[test]
fn nested_action_context_is_saved_and_restored() {
    let (_, mut st) = game(&["Garrus"], &["Brogan"]);
    let owner = st.hero_entity(0);
    st.ctx
        .set(Key::CurrentActionType, Val::Action(Action::Skill));
    st.ctx.set(Key::CurrentCardId, Val::Card(3));
    st.ctx.set(Key::RepeatedAction, Val::Bool(true));
    st.ctx.push_action_context(Action::Attack, 7, owner);
    assert_eq!(st.ctx.get(Key::CurrentCardId), Some(&Val::Card(7)));
    assert_eq!(st.ctx.get(Key::PerformingCardId), Some(&Val::Card(7)));
    assert_eq!(
        st.ctx.get(Key::RepeatedAction),
        Some(&Val::Bool(true)),
        "stays"
    );
    st.ctx.remove(Key::RepeatedAction);
    st.ctx.push_action_context(Action::Movement, 9, owner);
    assert_eq!(st.performing_card(0), Some(9));
    st.ctx.restore_action_context();
    assert_eq!(st.performing_card(0), Some(7));
    assert!(
        st.ctx.get(Key::RepeatedAction).is_none(),
        "the absence also comes back"
    );
    st.ctx.restore_action_context();
    let mut back = st.ctx.clone();
    assert_eq!(
        back.remove(Key::CurrentActionType),
        Some(Val::Action(Action::Skill))
    );
    assert_eq!(back.remove(Key::CurrentCardId), Some(Val::Card(3)));
    assert_eq!(back.remove(Key::RepeatedAction), Some(Val::Bool(true)));
    assert!(
        back.is_empty(),
        "no stack and no keys of the nested one: {back:?}"
    );
}

/// Abort inside a nested action (`_clear_to_finalize`): the hero's own stops the whole
/// action and returns the context; another hero's (`other_hero_action`) stops only it, and the
/// outer action continues.
#[test]
fn abort_inside_a_nested_action_unwinds_its_context() {
    let abort = |other_hero_action: bool| {
        let (g, mut st) = game(&["Garrus"], &["Brogan"]);
        st.ctx.set(Key::CurrentCardId, Val::Card(3));
        st.ctx
            .push_action_context(Action::Attack, 7, st.hero_entity(0));
        // Mandatory selection with no candidate at all: aborts.
        let nobody = SelectStep::unit("x", Key::VictimId, vec![Filter::within(0)]);
        run(
            &g,
            &mut st,
            vec![
                Step::Select(Box::new(nobody)),
                Step::RestoreActionContext { other_hero_action },
                Step::SetContextFlag {
                    key: Key::ChoseCharge,
                    value: Val::Bool(true),
                },
                Step::ConfirmResolution { hero: 0 },
            ],
        );
        (
            st.ctx.get(Key::CurrentCardId).cloned(),
            st.ctx.get(Key::ActionContextStack).is_some(),
            st.ctx.truthy(Key::ChoseCharge),
        )
    };
    assert_eq!(abort(false), (Some(Val::Card(3)), false, false));
    assert_eq!(abort(true), (Some(Val::Card(3)), false, true));
}

/// `PerformPrimaryActionStep`: the card's primary action runs with it as the action card (targeting,
/// immunity, basic attack) and goes back to the outer one at the end.
#[test]
fn perform_primary_action_runs_the_card_as_a_nested_action() {
    let (g, mut st) = game(&["Garrus"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    put_next_to(&g, &mut st, brogan, me);
    let angry = (g.heroes[0].deck.clone())
        .find(|c| g.cards[*c as usize].effect_id == "angry_strike")
        .unwrap();
    st.cards[angry as usize].state = goa2::data::CardState::Discard;
    st.heroes[0].discard.push(angry);
    st.ctx.set(Key::CurrentCardId, Val::Card(3));
    st.ctx.set(Key::DiscardedCardId, Val::Card(angry));
    run(
        &g,
        &mut st,
        vec![Step::PerformPrimaryAction {
            card_key: Key::DiscardedCardId,
            hero: Some(0),
            exclude_target_key: None,
        }],
    );
    // Stops at the attack's target, with the nested card in force.
    assert!(st.request.is_some());
    assert_eq!(st.ctx.get(Key::CurrentCardId), Some(&Val::Card(angry)));
    assert_eq!(
        st.ctx.get(Key::CurrentActionType),
        Some(&Val::Action(Action::Attack))
    );
    assert!(
        goa2::engine::combat::attack_is_basic(&g, &st, Some(me)),
        "Angry Strike is gold"
    );
    assert!(matches!(
        st.stack.first().map(|f| &f.step),
        Some(Step::RestoreActionContext {
            other_hero_action: false
        })
    ));
}

/// Markers (F8): one of each type, which changes owner when placed again; Venom and Poison
/// add their value to the attack, defense and initiative of whoever has them; Bounty costs one extra life
/// on defeat; all return to the reserve on the defeat of whoever has them and at the end of the round.
#[test]
fn markers_move_between_heroes_change_stats_and_return_to_supply() {
    use goa2::domain::state::MarkerType;
    let (g, mut st) = game(&["Arien", "Wasp"], &["Brogan", "Wuk"]);
    let (me, brogan, wuk) = (st.hero_entity(0), st.hero_entity(2), st.hero_entity(3));
    let attack = |st: &State, e| goa2::engine::rules::computed_stat(&g, st, e, Stat::Attack, 4);
    let place = |st: &mut State, marker, target, value| {
        st.ctx.set(Key::VictimId, Val::Entity(target));
        run(
            &g,
            st,
            vec![Step::PlaceMarker {
                marker,
                target: UnitRef::Key(Key::VictimId),
                value,
            }],
        );
    };
    place(&mut st, MarkerType::Poison, brogan, -2);
    assert_eq!(attack(&st, brogan), 2);
    assert_eq!(st.ctx.entity(Key::MarkerTargetId), Some(brogan));
    let has = Filter::HasMarker(MarkerType::Poison).bind(&g, &st);
    assert!(has.check(&g, &st, Cand::Entity(brogan)) && !has.check(&g, &st, Cand::Entity(wuk)));
    place(&mut st, MarkerType::Poison, wuk, -1);
    assert_eq!(
        (attack(&st, brogan), attack(&st, wuk)),
        (4, 3),
        "a single marker"
    );
    place(&mut st, MarkerType::Bounty, brogan, 0);
    assert_eq!(
        attack(&st, brogan),
        4,
        "the Bounty does not change the value"
    );
    let lives = st.lives[1];
    run(
        &g,
        &mut st,
        vec![Step::DefeatUnit {
            victim: UnitRef::Id(brogan),
            killer: Some(me),
            assist_multiplier: 1,
        }],
    );
    assert_eq!(
        st.lives[1],
        lives - 2,
        "level 1: 1 life, +1 from the Bounty"
    );
    assert!(st.markers[MarkerType::Bounty as usize].is_none());
    assert!(
        st.markers[MarkerType::Poison as usize].is_some(),
        "Wuk's stays"
    );
    run(
        &g,
        &mut st,
        vec![Step::RemoveMarker {
            marker: MarkerType::Poison,
        }],
    );
    assert_eq!(attack(&st, wuk), 4);
    place(&mut st, MarkerType::Venom, wuk, -1);
    goa2::engine::end_phase::end_phase_cleanup(&g, &mut st);
    assert_eq!(st.markers, [None; 3]);
}

/// Paired displacement (F11, Hanu's This Way! and Widget's Pyro): the anchor's tile is valid if
/// both arrivals and both paths are free; the partner walks the same vector, and walks
/// first when it is in the anchor's path.
#[test]
fn co_directional_drag_moves_both_by_the_same_vector() {
    let (g, mut st) = game(&["Arien", "Wasp"], &["Brogan", "Wuk"]);
    let (me, ally) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 6);
    st.place(me, line[0]);
    st.place(ally, line[1]);
    st.place(st.minions[0][0], line[5]);
    st.ctx.set(Key::VictimId, Val::Entity(me));
    st.ctx.set(Key::PushTarget, Val::Entity(ally));
    let valid = Filter::CoMoverValidHex {
        anchor_key: Key::VictimId,
        partner_key: Key::PushTarget,
        ignore_path_obstacles: false,
    }
    .bind(&g, &st);
    let ok = |t: u16| valid.check(&g, &st, Cand::Tile(t));
    assert!(ok(line[2]) && ok(line[3]));
    assert!(!ok(line[4]), "the partner would land on the minion");
    assert!(!ok(line[0]), "without leaving its place");
    st.ctx
        .set(Key::PushDest, Val::Hex(g.board.tile(line[3]).hex));
    run(
        &g,
        &mut st,
        vec![Step::CoDirectionalDrag {
            keys: [Key::VictimId, Key::PushTarget, Key::PushDest, Key::PullDest],
            ignore_path_obstacles: false,
            anchor_is_token: false,
        }],
    );
    assert_eq!(st.pos[me as usize], Some(line[3]));
    assert_eq!(st.pos[ally as usize], Some(line[4]));
}

/// An abort in a primary defense reaction discards the reaction work and lets the battle
/// resolve (`_clear_to_pending_combat`); with the battle already resolved (no `ResolveCombat` on the
/// stack: the abort is of an action after the attack, like Whisper's forced movement), it follows the
/// ordinary abort path.
#[test]
fn abort_during_a_primary_defense_keeps_only_the_pending_combat() {
    let flag = |key| Step::SetContextFlag {
        key,
        value: Val::Bool(true),
    };
    let abort = || {
        Step::Select(Box::new(SelectStep::unit(
            "Select nobody",
            Key::SjVictimA,
            vec![Filter::within(0)],
        )))
    };
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    st.ctx.set(Key::DefenseCardId, Val::Card(0));
    st.ctx.set(Key::IsPrimaryDefense, Val::Bool(true));
    run(
        &g,
        &mut st,
        vec![
            abort(),
            flag(Key::SjChoseRanged),
            Step::SetActor {
                actor: UnitRef::Key(Key::PreDefenseActor),
                save_key: Some(Key::Discard),
            },
            Step::ResolveCombat {
                damage: 1,
                target_key: Key::SjVictimB,
            },
            flag(Key::SjChoseAdjacent),
        ],
    );
    assert!(
        st.ctx.get(Key::SjChoseRanged).is_none(),
        "the reaction work is dropped"
    );
    assert_eq!(
        st.ctx.get(Key::BlockSucceeded),
        Some(&Val::Bool(false)),
        "the battle resolves"
    );
    assert!(
        st.ctx.truthy(Key::SjChoseAdjacent),
        "and what comes after it goes on"
    );

    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    st.ctx.set(Key::DefenseCardId, Val::Card(0));
    st.ctx.set(Key::IsPrimaryDefense, Val::Bool(true));
    run(&g, &mut st, vec![abort(), flag(Key::SjChoseRanged)]);
    assert!(st.ctx.get(Key::SjChoseRanged).is_none());
}

/// Cutter, A Fistful of Coins (`CheckSoloWinStep`): with 13 coins the hero wins alone. The
/// individual winner is not a team: the event says `winner_type` HERO and the session returns the hero's
/// id.
#[test]
fn solo_win_ends_the_game_for_one_hero() {
    use goa2::domain::state::Phase;
    use goa2::domain::wire::{Events, event_json};
    use goa2::engine::session::{GameOptions, Session};
    let (g, mut st) = game(&["Cutter"], &["Brogan"]);
    st.events = Events::on();
    st.phase = Phase::Resolution;
    let me = st.hero_entity(0);
    st.ctx.set(Key::SelfHero, Val::Entity(me));
    let check = Step::CheckSoloWin {
        hero_key: Key::SelfHero,
        threshold: 13,
    };
    st.heroes[0].gold = 12;
    run(&g, &mut st, vec![check.clone()]);
    assert_eq!(st.phase, Phase::Resolution, "12 coins are not enough");
    assert_eq!(st.individual_winner, None);
    st.heroes[0].gold = 13;
    run(&g, &mut st, vec![check]);
    assert_eq!(st.phase, Phase::GameOver);
    assert_eq!(st.individual_winner, Some(0));
    assert_eq!(st.winner, None, "it is not a team victory");
    let over = st.take_events();
    let json = event_json(&g, &st, over.last().unwrap());
    assert_eq!(json["event_type"], "GAME_OVER");
    assert_eq!(json["metadata"]["winner_type"], "HERO");
    assert_eq!(json["metadata"]["winner"], g.heroes[0].id.as_str());
    assert_eq!(json["metadata"]["condition"], "A_FISTFUL_OF_COINS");
    let session = Session::new(&g, &st, GameOptions::default());
    assert_eq!(session.winner(&st), Some(g.heroes[0].id.as_str()));
}

/// Cutter and Silverarrow: `CheckZoneChangeStep`, `ComputeDistanceStep` and `MoveTowardTargetStep`.
#[test]
fn zone_change_distance_and_move_toward_target() {
    let (g, mut st) = game(&["Cutter"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let hex = |t: u16| g.board.tile(t).hex;
    // Three free tiles: `a` and `c` in the same zone, `b` in another.
    let free: Vec<u16> = (0..g.board.tiles.len() as u16)
        .filter(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
        .collect();
    let a = free[0];
    let zone = |t: u16| g.board.tile(t).zone;
    let b = *free.iter().find(|t| zone(**t) != zone(a)).unwrap();
    let c = *free
        .iter()
        .find(|t| **t != a && zone(**t) == zone(a))
        .unwrap();
    st.place(brogan, a);
    st.ctx.set(Key::PlankVictim, Val::Entity(brogan));
    let record = Step::RecordHex {
        unit: UnitRef::Key(Key::PlankVictim),
        output_key: Key::PlankBefore,
    };
    let check = Step::CheckZoneChange {
        unit_key: Key::PlankVictim,
        before_hex_key: Key::PlankBefore,
        output_key: Key::CrossedZone,
    };
    run(&g, &mut st, vec![record, check.clone()]);
    assert_eq!(st.ctx.get(Key::CrossedZone), Some(&Val::None));
    st.place(brogan, c);
    run(&g, &mut st, vec![check.clone()]);
    assert_eq!(st.ctx.get(Key::CrossedZone), Some(&Val::None), "same zone");
    st.place(brogan, b);
    run(&g, &mut st, vec![check]);
    assert_eq!(
        st.ctx.get(Key::CrossedZone),
        Some(&Val::Bool(true)),
        "different zone"
    );

    // Distance to the stored tile, and to another unit; without the tile, 0.
    let distance = |st: &mut State, hex_key: Option<Key>, other: UnitRef| {
        run(
            &g,
            st,
            vec![Step::ComputeDistance {
                unit: UnitRef::Key(Key::PlankVictim),
                other,
                hex_key,
                output_key: Key::PushDist,
            }],
        );
        st.ctx.get(Key::PushDist).cloned()
    };
    assert_eq!(
        distance(&mut st, Some(Key::PlankBefore), UnitRef::Actor),
        Some(Val::Int(hex(a).distance(hex(b)) as i64))
    );
    st.place(me, c);
    assert_eq!(
        distance(&mut st, None, UnitRef::Id(me)),
        Some(Val::Int(hex(b).distance(hex(c)) as i64))
    );
    assert_eq!(
        distance(&mut st, Some(Key::DragStartHex), UnitRef::Actor),
        Some(Val::Int(0))
    );

    // Walks in a straight line to the tile next to the target.
    let (g, mut st) = game(&["Cutter"], &["Brogan"]);
    let me = st.hero_entity(0);
    let line = free_line(&g, &st, 5);
    st.place(me, line[0]);
    st.ctx
        .set(Key::GrappleTarget, Val::Hex(g.board.tile(line[4]).hex));
    let toward = Step::MoveTowardTarget {
        target_hex_key: Key::GrappleTarget,
        unit: UnitRef::Actor,
    };
    run(&g, &mut st, vec![toward.clone()]);
    assert_eq!(
        st.pos[me as usize],
        Some(line[3]),
        "stops next to the target"
    );
    run(&g, &mut st, vec![toward]);
    assert_eq!(
        st.pos[me as usize],
        Some(line[3]),
        "already adjacent: does not move"
    );
}

/// Swift and Cutter: `AdjacentToTerrainFilter`, `ClearLineOfSightFilter` and
/// `SameDirectionFromOriginFilter`.
#[test]
fn terrain_line_of_sight_and_direction_filters() {
    let (g, mut st) = game(&["Cutter"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let check = |st: &State, f: Filter, c: Cand| f.bind(&g, st).check(&g, st, c);

    // Next to terrain: the map edge counts as terrain.
    for t in 0..g.board.tiles.len() as u16 {
        let expected = g.board.neighbors[t as usize]
            .iter()
            .any(|n| n.is_none_or(|n| g.board.tile(n).terrain));
        let got = check(
            &st,
            Filter::AdjacentToTerrain { is_adjacent: true },
            Cand::Tile(t),
        );
        assert_eq!(got, expected, "tile {t}");
    }

    // Clear line of sight: the unit in the middle blocks.
    let line = free_line(&g, &st, 4);
    st.place(me, line[0]);
    let clear = |st: &State, to: u16| {
        check(
            st,
            Filter::ClearLineOfSight {
                blocked_by_units: true,
                blocked_by_terrain: true,
                blocked_by_obstacles: true,
                origin: UnitRef::Id(me),
            },
            Cand::Tile(to),
        )
    };
    assert!(clear(&st, line[3]));
    st.place(brogan, line[2]);
    assert!(!clear(&st, line[3]), "the hero in the middle blocks");
    assert!(clear(&st, line[1]), "before it the line stays clear");

    // Same direction from the origin: the candidate on the same line as the chosen tile.
    st.ctx
        .set(Key::ChargeOrigin, Val::Hex(g.board.tile(line[0]).hex));
    st.ctx
        .set(Key::ChargeDest, Val::Hex(g.board.tile(line[1]).hex));
    let same = |st: &State, to: u16| {
        check(
            st,
            Filter::SameDirectionFromOrigin {
                origin: UnitRef::Actor,
                origin_hex_key: Some(Key::ChargeOrigin),
                reference_key: Key::ChargeDest,
            },
            Cand::Tile(to),
        )
    };
    assert!(same(&st, line[3]));
    let off = g.board.neighbors[line[0] as usize]
        .iter()
        .flatten()
        .copied()
        .find(|n| *n != line[1])
        .unwrap();
    assert!(!same(&st, off), "another direction");
}

/// Swift (`MINION_DEFEAT_BOUNTY`): the protected hero gains 1 coin per enemy minion defeated
/// in the radius, up to `max_value`.
#[test]
fn minion_defeat_bounty_pays_the_beneficiary_in_radius() {
    // The coins each defeat earns Swift, without and with the effect (the minion already pays its own).
    let gains = |bounty: bool| {
        let (g, mut st) = game(&["Swift"], &["Brogan"]);
        let me = st.hero_entity(0);
        let enemy_minions: Vec<EntityId> = (0..st.entities.len() as EntityId)
            .filter(|e| {
                st.pos[*e as usize].is_some()
                    && matches!(st.entities[*e as usize].kind, EntityKind::Minion { .. })
                    && st.team_of(&g, *e) != st.team_of(&g, me)
            })
            .collect();
        assert!(enemy_minions.len() >= 3);
        if bounty {
            let scope = EffectScope {
                shape: Shape::Radius,
                range: 100,
                origin: Some(me),
                affects: AffectsFilter::AllUnits,
            };
            let effect = ActiveEffect {
                source: me,
                is_active: true,
                max_value: Some(2),
                ..ActiveEffect::new(
                    EffectType::MinionDefeatBounty,
                    scope,
                    DurationType::NextTurn,
                )
            };
            create_effect(&g, &mut st, effect);
            // Applies on the turn after the card's.
            st.turn += 1;
        }
        enemy_minions
            .iter()
            .take(3)
            .map(|m| {
                let before = st.heroes[0].gold;
                run(&g, &mut st, vec![Step::defeat(*m, Some(me))]);
                st.heroes[0].gold - before
            })
            .collect::<Vec<_>>()
    };
    let (plain, with) = (gains(false), gains(true));
    assert_eq!(
        with,
        [plain[0] + 1, plain[1] + 1, plain[2]],
        "1 extra coin on the first two defeats, none after the cap"
    );
}

/// `ChooseCardColorStep` (F6): the key's player names one of the five colors (the ultimate's purple
/// is left out), and the text answer (`"GOLD"`) becomes the color. No batch 6 hero uses the step.
#[test]
fn choose_card_color_asks_the_five_colors_of_the_named_player() {
    use goa2::data::Color;
    use goa2::engine::Player;
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let brogan = st.hero_entity(1);
    st.ctx.set(Key::VictimId, Val::Entity(brogan));
    let ask = |player_key| Step::ChooseCardColor {
        output_key: Key::TkColor,
        player_key,
        prompt: "Name a color",
    };
    run(&g, &mut st, vec![ask(Some(Key::VictimId))]);
    let request = st.request.clone().unwrap();
    assert_eq!(request.kind, ReqKind::SelectOption);
    assert_eq!(request.player, Player::Hero(1));
    let five: Vec<Sel> = Color::NAMEABLE.iter().map(|c| Sel::Color(*c)).collect();
    assert_eq!(request.options, five);
    let gold = goa2::engine::session::selection_from_json(&g, &st, 1, &serde_json::json!("GOLD"));
    assert_eq!(gold, Some(Sel::Color(Color::Gold)));
    submit_input(&mut st, Sel::Color(Color::Gold)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_none());
    assert_eq!(st.ctx.get(Key::TkColor), Some(&Val::Color(Color::Gold)));

    // Without the key, whoever acts answers.
    st.ctx.remove(Key::TkColor);
    run(&g, &mut st, vec![ask(None)]);
    assert_eq!(st.request.as_ref().unwrap().player, Player::Hero(0));
}

/// `StealCoinsStep` (F6): whoever acts takes only what the victim has, the key's number counts in place of the
/// fixed one, and the output key only receives `True` if some coin left.
#[test]
fn steal_coins_takes_only_what_the_victim_has() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let brogan = st.hero_entity(1);
    st.ctx.set(Key::VictimId, Val::Entity(brogan));
    let steal = |amount, amount_key| Step::StealCoins {
        victim_key: Key::VictimId,
        amount,
        amount_key,
        output_key: Some(Key::StoleCoins),
    };
    st.heroes[0].gold = 0;
    st.heroes[1].gold = 1;
    run(&g, &mut st, vec![steal(2, None)]);
    assert_eq!((st.heroes[0].gold, st.heroes[1].gold), (1, 0));
    assert_eq!(st.ctx.get(Key::StoleCoins), Some(&Val::Bool(true)));
    st.ctx.remove(Key::StoleCoins);
    run(&g, &mut st, vec![steal(2, None)]);
    assert!(
        st.ctx.get(Key::StoleCoins).is_none(),
        "no coins, nothing comes out"
    );
    st.heroes[1].gold = 5;
    st.ctx.set(Key::StealAmount, Val::Int(2));
    run(&g, &mut st, vec![steal(1, Some(Key::StealAmount))]);
    assert_eq!((st.heroes[0].gold, st.heroes[1].gold), (3, 3));
}

/// `SwapCardStep` (F6): the two cards swap place, state and face (the key's card with
/// the target); swapping a card with itself, or with one that is not the hero's, does nothing.
#[test]
fn swap_card_exchanges_places_state_and_face() {
    use goa2::data::CardState;
    use goa2::engine::CardRef;
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let (x, y) = (st.heroes[0].hand[0], st.heroes[0].hand[1]);
    let hand_state = st.cards[x as usize].state;
    st.heroes[0].hand.remove(1);
    st.heroes[0].discard = vec![y];
    st.cards[y as usize].state = CardState::Discard;
    st.cards[y as usize].facedown = true;
    st.ctx.set(Key::TkSwapCard, Val::Card(x));
    let swap = |target| Step::SwapCard {
        target,
        source_key: Some(Key::TkSwapCard),
        hero_key: None,
    };
    run(&g, &mut st, vec![swap(CardRef::Id(y))]);
    assert_eq!(st.heroes[0].hand[0], y);
    assert_eq!(st.heroes[0].discard, vec![x]);
    let (cx, cy) = (st.cards[x as usize], st.cards[y as usize]);
    assert_eq!((cx.state, cx.facedown), (CardState::Discard, true));
    assert_eq!((cy.state, cy.facedown), (hand_state, false));
    let before = (st.heroes[0].hand.clone(), st.heroes[0].discard.clone());
    st.ctx.set(Key::TkSwapCard, Val::Card(y));
    run(&g, &mut st, vec![swap(CardRef::Id(y))]);
    let other = g.heroes[1].deck.start;
    run(&g, &mut st, vec![swap(CardRef::Id(other))]);
    let after = (st.heroes[0].hand.clone(), st.heroes[0].discard.clone());
    assert_eq!(before, after);
}

/// `SwapWithDeckCardStep` (F6): the deck card takes the exact place of the card in play, which goes back
/// to the deck. `CountCardsStep` and `CardsInContainerFilter` count the deck as the hero's master list,
/// and `exclude_facedown` removes the face-down ones.
#[test]
fn deck_swap_and_deck_counts() {
    use goa2::data::CardState;
    use goa2::engine::CardRef;
    use goa2::engine::steps::CardContainer;
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let me = st.hero_entity(0);
    let deck = g.heroes[0].deck.clone();
    let master = deck.len();
    let x = st.heroes[0].hand[0];
    let incoming = deck
        .clone()
        .find(|c| st.cards[*c as usize].state == CardState::Deck)
        .unwrap();
    st.ctx.set(Key::DeckSwapCard, Val::Card(incoming));
    run(
        &g,
        &mut st,
        vec![
            Step::SwapWithDeckCard {
                hero: UnitRef::Actor,
                outgoing: CardRef::Id(x),
                incoming_key: Key::DeckSwapCard,
                facedown_if_from_discard_or_resolved: false,
            },
            Step::CountCards {
                hero: UnitRef::Actor,
                card_container: CardContainer::Deck,
                output_key: Key::TkAllyDiscardCount,
            },
        ],
    );
    assert_eq!(st.heroes[0].hand[0], incoming);
    assert_eq!(st.cards[x as usize].state, CardState::Deck);
    assert_eq!(st.cards[incoming as usize].state, CardState::Hand);
    assert_eq!(
        st.ctx.get(Key::TkAllyDiscardCount),
        Some(&Val::Int(master as i64))
    );
    // At the start, part of the deck is already face down (the cards still closed).
    let visible = |st: &State| {
        deck.clone()
            .filter(|c| !st.cards[*c as usize].facedown)
            .count()
    };
    let at_least_visible = Filter::CardsInContainer {
        container: CardContainer::Deck,
        min_cards: Some(visible(&st) as u8),
        max_cards: None,
        exclude_facedown: true,
    };
    assert!(visible(&st) < master);
    assert!(
        at_least_visible
            .bind(&g, &st)
            .check(&g, &st, Cand::Entity(me))
    );
    st.cards[x as usize].facedown = true;
    assert!(
        !at_least_visible
            .bind(&g, &st)
            .check(&g, &st, Cand::Entity(me))
    );
}

/// `ForceDiscardByColorStep` (F6): the victim chooses among the cards of the color (the key's or the fixed one);
/// with no card of that color, the step asks nothing.
#[test]
fn force_discard_by_color_asks_only_for_cards_of_that_color() {
    use goa2::engine::Player;
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let hand = st.heroes[0].hand.clone();
    let color = g.cards[hand[0] as usize].color.unwrap();
    let me = st.hero_entity(0);
    st.ctx.set(Key::VictimId, Val::Entity(me));
    st.ctx.set(Key::TkColor, Val::Color(color));
    let step = || Step::ForceDiscardByColor {
        victim_key: Key::VictimId,
        color: None,
        color_key: Some(Key::TkColor),
        output_key: Key::TkColorCard,
    };
    run(&g, &mut st, vec![step()]);
    let request = st.request.clone().unwrap();
    assert_eq!(request.player, Player::Hero(0));
    let of_color: Vec<Sel> = hand
        .iter()
        .filter(|c| g.cards[**c as usize].color == Some(color))
        .map(|c| Sel::Card(*c))
        .collect();
    assert_eq!(request.options, of_color);
    submit_input(&mut st, of_color[0]).unwrap();
    process_stack(&g, &mut st);
    let Sel::Card(chosen) = of_color[0] else {
        panic!()
    };
    assert!(!st.heroes[0].hand.contains(&chosen) && st.heroes[0].discard.contains(&chosen));
    st.heroes[0]
        .hand
        .retain(|c| g.cards[*c as usize].color != Some(color));
    run(&g, &mut st, vec![step()]);
    assert!(
        st.request.is_none(),
        "no card of the color, nothing to discard"
    );
}

/// `ValidateRepeatStep` (F6): the action's repeat rule, combined with the key's value.
#[test]
fn validate_repeat_combines_the_repeat_rule_with_a_flag() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let validate = |and_with_key| Step::ValidateRepeat {
        and_with_key,
        output_key: Key::WndyCanRepeat,
    };
    run(&g, &mut st, vec![validate(None)]);
    assert_eq!(st.ctx.get(Key::WndyCanRepeat), Some(&Val::Bool(true)));
    run(&g, &mut st, vec![validate(Some(Key::GuessWrong))]);
    assert_eq!(st.ctx.get(Key::WndyCanRepeat), Some(&Val::Bool(false)));
    st.ctx.set(Key::GuessWrong, Val::Bool(true));
    run(&g, &mut st, vec![validate(Some(Key::GuessWrong))]);
    assert_eq!(st.ctx.get(Key::WndyCanRepeat), Some(&Val::Bool(true)));
    // A repeated action does not repeat.
    st.ctx.set(Key::RepeatedAction, Val::Bool(true));
    run(&g, &mut st, vec![validate(Some(Key::GuessWrong))]);
    assert_eq!(st.ctx.get(Key::WndyCanRepeat), Some(&Val::Bool(false)));
}

/// Bain's guess (F6): `GuessCardColorStep` asks whoever acts for the colors that may be in the
/// target's hand, and `RevealAndResolveGuessStep` reveals, stores the result, records the attempt in the
/// public guess and marks the undo boundary (`rollback_reanchor_pending`), as in Python.
#[test]
fn guess_card_color_and_reveal_mark_the_undo_boundary() {
    use goa2::data::Color;
    use goa2::engine::Player;
    use goa2::engine::steps::selection::{GuessCardColor, RevealAndResolveGuess};
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let brogan = st.hero_entity(1);
    let card = st.heroes[1].hand[0];
    let actual = g.cards[card as usize].color.unwrap();
    st.ctx.set(Key::VictimId, Val::Entity(brogan));
    st.ctx.set(Key::ChosenCard, Val::Card(card));
    let guess = || {
        vec![
            Step::GuessCardColor(GuessCardColor {
                output_key: Key::GuessedColor,
                victim_key: Some(Key::VictimId),
                card_key: Some(Key::ChosenCard),
                attempt: 1,
                announced: false,
            }),
            Step::RevealAndResolveGuess(RevealAndResolveGuess {
                card_key: Key::ChosenCard,
                guess_key: Key::GuessedColor,
                victim_key: Key::VictimId,
                correct_key: Key::GuessCorrect,
                wrong_key: Key::GuessWrong,
                attempt: 1,
            }),
        ]
    };
    run(&g, &mut st, guess());
    let request = st.request.clone().unwrap();
    assert_eq!(request.player, Player::Hero(0), "whoever acts guesses");
    assert!(request.options.contains(&Sel::Color(actual)));
    assert!(
        request
            .options
            .iter()
            .all(|o| matches!(o, Sel::Color(c) if *c != Color::Purple)),
        "only nameable card colors"
    );
    // Only the fact that the card was placed for the guess is public; the color is not yet.
    let announced = st.card_guess.as_ref().unwrap();
    assert_eq!(announced.attempts.len(), 1);
    assert_eq!(announced.attempts[0].actual, None);
    assert!(!st.ctx.truthy(Key::RollbackReanchorPending));

    submit_input(&mut st, Sel::Color(actual)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_none());
    assert_eq!(st.ctx.get(Key::GuessCorrect), Some(&Val::Bool(true)));
    assert_eq!(st.ctx.get(Key::GuessWrong), Some(&Val::None));
    assert!(
        st.ctx.truthy(Key::RollbackReanchorPending),
        "the reveal leaks the hand"
    );
    let attempt = st.card_guess.as_ref().unwrap().attempts[0];
    assert_eq!(
        (attempt.guessed, attempt.actual, attempt.correct),
        (Some(actual), Some(actual), Some(true))
    );

    // Wrong: the keys swap, and a new attempt 1 restarts the guess.
    let wrong = Color::NAMEABLE.into_iter().find(|c| *c != actual).unwrap();
    st.ctx.remove(Key::RollbackReanchorPending);
    run(&g, &mut st, guess());
    submit_input(&mut st, Sel::Color(wrong)).unwrap();
    process_stack(&g, &mut st);
    assert_eq!(st.ctx.get(Key::GuessCorrect), Some(&Val::None));
    assert_eq!(st.ctx.get(Key::GuessWrong), Some(&Val::Bool(true)));
    assert!(st.ctx.truthy(Key::RollbackReanchorPending));
    let guess = st.card_guess.as_ref().unwrap();
    assert_eq!(guess.attempts.len(), 1);
    assert_eq!(guess.attempts[0].correct, Some(false));
}

/// Tigerclaw, Cloak and Daggers (`get_passive_steps`): repeating the basic attack of a card with
/// an effect (`blink_strike`) redoes its steps and forbids the last combat's target in the selection and
/// in the attack; without the effect (secondary attack), the ordinary attack carries the same prohibition; the
/// repeated action does not repeat. No recorded game repeats `blink_strike` or
/// `blend_into_shadows` (see "Not covered" in `docs/construcao.md`).
#[test]
fn cloak_and_daggers_repeats_the_basic_attack_without_the_last_target() {
    use goa2::data::Trigger;
    use goa2::engine::Frame;
    let (g, mut st) = game(&["Tigerclaw"], &["Brogan"]);
    st.heroes[0].level = 8;
    let card_of = |id: &str| {
        g.heroes[0]
            .deck
            .clone()
            .find(|c| g.cards[*c as usize].effect_id == id)
            .unwrap()
    };
    let (blink, blend) = (card_of("blink_strike"), card_of("blend_into_shadows"));
    let ultimate = g.heroes[0].ultimate.unwrap();
    let passive = |st: &State| {
        goa2::effects::get_passive_steps(&g, st, 0, ultimate, Trigger::AfterBasicAction)
    };
    let excludes_last_target = |f: &Filter| {
        matches!(f, Filter::ExcludeIdentity { exclude_self: false, exclude_keys }
            if exclude_keys == &[Key::LastCombatTarget])
    };
    let attacks = |steps: &[Frame]| {
        steps
            .iter()
            .filter(|f| matches!(&f.step, Step::AttackSequence(a) if a.target_filters.iter().any(excludes_last_target)))
            .count()
    };

    st.ctx
        .set(Key::BasicActionType, Val::Action(Action::Attack));
    st.ctx.set(Key::BasicActionValue, Val::Int(4));
    st.ctx.set(Key::BasicActionRange, Val::Int(1));
    st.heroes[0].current = Some(blink);
    st.ctx.set(Key::BasicActionEffectId, Val::Card(blink));
    let rebuilt = passive(&st);
    assert!(matches!(rebuilt[0].step, Step::CheckLanePush));
    let selects = rebuilt
        .iter()
        .any(|f| matches!(&f.step, Step::Select(s) if s.filters.iter().any(excludes_last_target)));
    assert!(
        selects,
        "the blink's target selection also excludes the last target"
    );
    assert_eq!(
        attacks(&rebuilt),
        0,
        "the blink's attack already has the target stored"
    );

    st.ctx.remove(Key::BasicActionEffectId);
    let plain = passive(&st);
    assert_eq!(plain.len(), 2);
    assert_eq!(attacks(&plain), 1);

    // Basic skill with an effect (`blend_into_shadows`): its steps, with no new filter.
    st.ctx.set(Key::BasicActionType, Val::Action(Action::Skill));
    st.heroes[0].current = Some(blend);
    st.ctx.set(Key::BasicActionEffectId, Val::Card(blend));
    assert!(passive(&st).len() > 2);

    // An action already repeated does not repeat.
    st.ctx.set(Key::RepeatedAction, Val::Bool(true));
    assert!(passive(&st).is_empty());
}

/// The card of hero `hero` by effect id.
fn card_by_effect(g: &Game, hero: usize, id: &str) -> u16 {
    g.heroes[hero]
        .deck
        .clone()
        .find(|c| g.cards[*c as usize].effect_id == id)
        .unwrap()
}

/// Dodger, Enfeeblement: REPEAT_PREVENTION in scope (enemy heroes in the card's radius) forbids
/// `can_repeat_action`; whoever is outside the radius, and the already repeated action, follow the ordinary rule.
#[test]
fn repeat_prevention_blocks_the_enemy_heroes_in_scope() {
    use goa2::engine::steps::utility::can_repeat_action;
    let (g, mut st) = game(&["Dodger"], &["Brogan"]);
    let (dodger, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 8);
    st.place(dodger, line[0]);
    st.place(brogan, line[1]);
    assert!(can_repeat_action(&g, &st, brogan), "without the effect");
    let card = card_by_effect(&g, 0, "enfeeblement");
    let steps = goa2::effects::get_steps(&g, &st, 0, card);
    run(&g, &mut st, steps.into_iter().map(|f| f.step).collect());
    assert!(
        st.active_effects
            .iter()
            .any(|e| e.effect_type == EffectType::RepeatPrevention)
    );
    assert!(
        !can_repeat_action(&g, &st, brogan),
        "in the effect's radius"
    );
    assert!(
        can_repeat_action(&g, &st, dodger),
        "the effect is against enemies"
    );
    st.remove(brogan);
    st.place(brogan, line[7]);
    assert!(can_repeat_action(&g, &st, brogan), "outside the radius");
    st.remove(brogan);
    st.place(brogan, line[1]);
    st.ctx.set(Key::RepeatedAction, Val::Bool(true));
    assert!(
        !can_repeat_action(&g, &st, dodger),
        "a repeated action does not repeat"
    );
}

/// Dodger, Darkest Ritual: `GainItemStep` adds the bonus to the attribute's item (in the order the
/// attribute entered) and counts in the value calculation.
#[test]
fn gain_item_stacks_by_stat_and_counts_in_the_computed_value() {
    use goa2::domain::wire::{Events, event_json};
    let (g, mut st) = game(&["Dodger"], &["Brogan"]);
    st.events = Events::on();
    let me = st.hero_entity(0);
    st.ctx.set(Key::SelfHero, Val::Entity(me));
    let gain = |stat| Step::GainItem {
        hero_key: Key::SelfHero,
        stat,
        amount: 1,
    };
    run(
        &g,
        &mut st,
        vec![gain(Stat::Attack), gain(Stat::Defense), gain(Stat::Attack)],
    );
    assert_eq!(
        st.heroes[0].items,
        vec![(Stat::Attack, 2), (Stat::Defense, 1)]
    );
    assert_eq!(
        goa2::engine::rules::computed_stat(&g, &st, me, Stat::Attack, 3),
        5
    );
    let events = st.take_events();
    assert_eq!(events.len(), 3);
    let json = event_json(&g, &st, &events[0]);
    assert_eq!(json["event_type"], "ITEM_GAINED");
    assert_eq!(json["metadata"]["stat_type"], "ATTACK");
    assert_eq!(json["metadata"]["amount"], 1);
}

/// `RespawnMinionAtHexStep` with `lane_bound` (Dodger's Necromancy): the tile comes first and the
/// minion comes out of that lane's reserve (with more than one possible type, the step asks which).
/// In the old mode (`unit_key`) the minion is already chosen and only the tile is asked.
#[test]
fn respawn_minion_at_hex_places_the_minion_in_both_modes() {
    use goa2::domain::board::Team;
    use goa2::engine::end_phase::RespawnMinionAtHex;
    let filters = || {
        vec![
            Filter::SpawnPointTeam { friendly: true },
            Filter::BattleZone,
            Filter::empty(),
        ]
    };
    let on_board = |st: &State| {
        st.minions[0]
            .iter()
            .filter(|m| st.pos[**m as usize].is_some())
            .count()
    };
    let (g, mut st) = game(&["Dodger"], &["Brogan"]);
    for m in st.minions[0].clone() {
        if st.pos[m as usize].is_some() {
            st.remove(m);
        }
    }
    assert_eq!(on_board(&st), 0);
    run(
        &g,
        &mut st,
        vec![RespawnMinionAtHex::lane_bound(Team::Red, filters()).into()],
    );
    let request = st.request.clone().expect("asks for the tile");
    assert_eq!(request.kind, ReqKind::SelectHex);
    assert!(!request.options.is_empty());
    let first = request.options[0];
    submit_input(&mut st, first).unwrap();
    process_stack(&g, &mut st);
    // More than one minion type in the lane's reserve: the step asks which.
    if let Some(ask) = st.request.clone() {
        assert_eq!(ask.kind, ReqKind::SelectOption);
        assert!(ask.options.len() > 1);
        submit_input(&mut st, ask.options[0]).unwrap();
        process_stack(&g, &mut st);
    }
    assert!(st.request.is_none());
    assert_eq!(on_board(&st), 1);
    let Sel::Hex(hex) = first else { panic!("tile") };
    let tile = g.board.tile_at(hex).unwrap();
    assert!(st.occupant[tile as usize].is_some_and(|m| st.minions[0].contains(&m)));

    // Old mode: the minion comes from the context.
    let (g, mut st) = game(&["Dodger"], &["Brogan"]);
    let minion = st.minions[0][0];
    st.remove(minion);
    st.ctx.set(Key::VictimId, Val::Entity(minion));
    let legacy = RespawnMinionAtHex {
        team: Team::Red,
        unit_key: Some(Key::VictimId),
        lane_bound: false,
        hex_filters: filters(),
    };
    run(&g, &mut st, vec![legacy.into()]);
    let request = st.request.clone().expect("asks for the tile");
    assert_eq!(request.kind, ReqKind::SelectHex);
    submit_input(&mut st, request.options[0]).unwrap();
    process_stack(&g, &mut st);
    assert!(st.pos[minion as usize].is_some());
}

/// Dodger, Weakness: AREA_STAT_MODIFIER of -4 attack on enemy heroes in the radius, only this
/// turn; and the Shield of Decay defense: +2 only with 2 empty spawn points in the radius (Tide
/// of Darkness, the ultimate, makes every free tile count).
#[test]
fn dodger_area_modifier_and_spawn_point_defense() {
    let (g, mut st) = game(&["Dodger"], &["Brogan"]);
    let (dodger, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 12);
    st.place(dodger, line[0]);
    st.place(brogan, line[1]);
    let weakness = card_by_effect(&g, 0, "weakness");
    let steps = goa2::effects::get_steps(&g, &st, 0, weakness);
    run(&g, &mut st, steps.into_iter().map(|f| f.step).collect());
    let attack =
        |st: &State, unit| goa2::engine::rules::computed_stat(&g, st, unit, Stat::Attack, 5);
    assert_eq!(attack(&st, brogan), 1);
    assert_eq!(attack(&st, dodger), 5);
    st.remove(brogan);
    st.place(brogan, line[11]);
    assert_eq!(attack(&st, brogan), 5, "outside the radius");

    // Shield of Decay: some tiles give the bonus and others do not; with Tide, all the free ones.
    let shield = card_by_effect(&g, 0, "shield_of_decay");
    let bonus = |st: &State| {
        let steps = goa2::effects::get_defense_steps(&g, st, 0, shield);
        match steps.as_slice() {
            [] => 0,
            [f] => match &f.step {
                Step::SetContextFlag {
                    key: Key::DefenseBonus,
                    value: Val::Int(n),
                } => *n,
                other => panic!("unexpected step {other:?}"),
            },
            _ => panic!("more than one step"),
        }
    };
    let free_tiles = |st: &State| -> Vec<u16> {
        (0..g.board.tiles.len() as u16)
            .filter(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
            .collect()
    };
    // With the minions on the board the spawns are occupied: sends all of them to the reserve.
    for m in st.minions.iter().flatten().copied().collect::<Vec<_>>() {
        if st.pos[m as usize].is_some() {
            st.remove(m);
        }
    }
    let mut seen = [false; 2];
    for t in free_tiles(&st) {
        st.remove(dodger);
        st.place(dodger, t);
        match bonus(&st) {
            0 => seen[0] = true,
            2 => seen[1] = true,
            n => panic!("bonus {n}"),
        }
    }
    assert_eq!(
        seen,
        [true, true],
        "there are tiles with and without the 2 empty spawn points in the radius"
    );
    st.heroes[0].level = 8;
    for t in free_tiles(&st) {
        st.remove(dodger);
        st.place(dodger, t);
        assert!(goa2::engine::filters::hex::has_tide_of_darkness(&g, &st, 0));
        assert_eq!(
            bonus(&st),
            2,
            "with Tide of Darkness every free tile counts"
        );
    }
}

/// Widget, Drag Off: Pyro (a token) is the anchor of `CoDirectionalDrag` and the enemy next to
/// it walks the same vector; whoever is in the anchor's path walks first. The destination filter
/// (`CoMoverValidHex`) applies to the token as to the unit.
#[test]
fn co_directional_drag_with_a_token_anchor_moves_the_enemy_with_it() {
    use goa2::engine::steps::markers::PlaceToken;
    let (g, mut st) = game(&["Widget"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 6);
    st.place(me, line[5]);
    st.place(brogan, line[1]);
    st.ctx
        .set(Key::PyroPlaceHex, Val::Hex(g.board.tile(line[0]).hex));
    let place = PlaceToken {
        output_key: Some(Key::DragPyroId),
        ..PlaceToken::new(goa2::domain::state::TokenType::Pyro, Key::PyroPlaceHex)
    };
    run(&g, &mut st, vec![place.into()]);
    let Some(Val::Entity(pyro)) = st.ctx.get(Key::DragPyroId).cloned() else {
        panic!("no Pyro")
    };
    assert_eq!(st.pos[pyro as usize], Some(line[0]));
    st.ctx.set(Key::DragEnemyId, Val::Entity(brogan));
    let valid = Filter::CoMoverValidHex {
        anchor_key: Key::DragPyroId,
        partner_key: Key::DragEnemyId,
        ignore_path_obstacles: false,
    }
    .bind(&g, &st);
    let ok = |t: u16| valid.check(&g, &st, Cand::Tile(t));
    assert!(
        ok(line[2]),
        "the partner walks along, to the free tile afterwards"
    );
    assert!(!ok(line[0]), "without leaving its place");
    st.ctx
        .set(Key::DragPyroDest, Val::Hex(g.board.tile(line[2]).hex));
    run(
        &g,
        &mut st,
        vec![Step::CoDirectionalDrag {
            keys: [
                Key::DragPyroId,
                Key::DragEnemyId,
                Key::DragPyroDest,
                Key::CoDragPartnerDest,
            ],
            ignore_path_obstacles: false,
            anchor_is_token: true,
        }],
    );
    assert_eq!(st.pos[pyro as usize], Some(line[2]), "the token arrived");
    assert_eq!(
        st.pos[brogan as usize],
        Some(line[3]),
        "the enemy walked the same vector"
    );
}

/// `InStraightLineFilter(origin_key=...)` (Widget's breaths): the origin is the context's
/// unit, not whoever acts. `allowed_card_ids` of `SelectStep` (`Filter::CardIn`): only the cards in the
/// list, and no candidate that is not a card.
#[test]
fn in_straight_line_from_a_context_unit_and_the_allowed_cards_filter() {
    let (g, mut st) = game(&["Widget"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 4);
    st.place(me, line[0]);
    st.place(brogan, line[3]);
    // A hero outside the line of whoever acts, but on the line of the unit stored in the context.
    let hex = |t: u16| g.board.tile(t).hex;
    let off_line = (0..g.board.tiles.len() as u16)
        .find(|t| {
            st.occupant[*t as usize].is_none()
                && !g.board.tile(*t).terrain
                && hex(line[0]).is_straight_line(hex(*t)) != hex(line[3]).is_straight_line(hex(*t))
        })
        .unwrap();
    st.ctx.set(Key::PyroBreathId, Val::Entity(brogan));
    let from_key = Filter::InStraightLineFrom {
        origin_key: Key::PyroBreathId,
    }
    .bind(&g, &st);
    let from_actor = Filter::InStraightLine { origin: None }.bind(&g, &st);
    let (a, k) = (
        from_actor.check(&g, &st, Cand::Tile(off_line)),
        from_key.check(&g, &st, Cand::Tile(off_line)),
    );
    assert_ne!(
        a, k,
        "different origins give different answers on that tile"
    );
    assert_eq!(a, hex(line[0]).is_straight_line(hex(off_line)));
    assert_eq!(k, hex(line[3]).is_straight_line(hex(off_line)));
    // With no value in the key, whoever acts.
    st.ctx.remove(Key::PyroBreathId);
    let fallback = Filter::InStraightLineFrom {
        origin_key: Key::PyroBreathId,
    }
    .bind(&g, &st);
    assert_eq!(fallback.check(&g, &st, Cand::Tile(off_line)), a);

    let allowed = Filter::CardIn(vec![3, 5].into()).bind(&g, &st);
    assert!(allowed.check(&g, &st, Cand::Card(3)));
    assert!(!allowed.check(&g, &st, Cand::Card(4)));
    assert!(!allowed.check(&g, &st, Cand::Entity(me)));
}

/// Widget, Dragon Knight (`should_offer_passive`): only offered with a resolved ability card,
/// face up, that the hero can perform (Python's `can_perform_card_primary`).
#[test]
fn dragon_knight_is_offered_only_with_a_performable_faceup_skill_card() {
    use goa2::data::{CardState, Trigger};
    let (g, mut st) = game(&["Widget"], &["Brogan"]);
    st.heroes[0].level = 8;
    let me = st.hero_entity(0);
    let board = free_line(&g, &st, 1);
    st.place(me, board[0]);
    let ultimate = g.heroes[0].ultimate.unwrap();
    let offered = |st: &State| {
        goa2::effects::should_offer_passive(&g, st, 0, ultimate, Trigger::AfterMovement)
    };
    assert!(!offered(&st), "no card played");
    let skill = g.heroes[0]
        .deck
        .clone()
        .find(|c| g.cards[*c as usize].primary_action == Some(Action::Skill))
        .unwrap();
    st.heroes[0].played = vec![Some(skill)];
    st.cards[skill as usize].state = CardState::Resolved;
    st.cards[skill as usize].facedown = false;
    assert!(offered(&st), "ability resolved and face up");
    st.cards[skill as usize].facedown = true;
    assert!(!offered(&st), "face down lost the action");
    // What the passive assembles: the card choice (only those in the list) and the nested action.
    st.cards[skill as usize].facedown = false;
    let steps = goa2::effects::get_passive_steps(&g, &st, 0, ultimate, Trigger::AfterMovement);
    assert!(matches!(&steps[0].step, Step::Select(s)
        if s.filters.iter().any(|f| matches!(f, Filter::CardIn(l) if l.as_ref() == [skill]))));
    assert!(matches!(&steps[1].step, Step::PerformPrimaryAction { .. }));
    // Another trigger assembles nothing.
    assert!(
        goa2::effects::get_passive_steps(&g, &st, 0, ultimate, Trigger::AfterAttack).is_empty()
    );
}

/// Stacks the card's assembled steps (with `optional` and `active_if`) and runs to the first
/// request.
fn run_frames(game: &Game, st: &mut State, frames: Vec<goa2::engine::Frame>) {
    st.stack.extend(frames.into_iter().rev());
    process_stack(game, st);
}

/// Answers each request with the first option and returns the requests' texts, in order.
fn answer_first_each(game: &Game, st: &mut State) -> Vec<String> {
    let mut prompts = Vec::new();
    while let Some(request) = st.request.clone() {
        prompts.push(request.prompt.render(game, st, &request.options));
        submit_input(st, request.options[0]).unwrap();
        process_stack(game, st);
    }
    prompts
}

/// Mrak, Rolling Stone and Strolling Stone: `MaxEmptySpacesInLineFilter` counts only the empty tiles in the
/// middle of the line, on the map; a crossed obstacle, the start and the arrival do not spend the limit.
#[test]
fn max_empty_spaces_in_line_counts_only_the_empty_interior() {
    let (g, mut st) = game(&["Mrak"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 5);
    st.place(me, line[0]);
    let passes = |st: &State, to: u16, max_empty: u8| {
        Filter::MaxEmptySpacesInLine {
            origin: UnitRef::Id(me),
            max_empty,
        }
        .bind(&g, st)
        .check(&g, st, Cand::Tile(to))
    };
    // Two empty tiles in the middle (line[1] and line[2]) up to line[3].
    assert!(!passes(&st, line[3], 1));
    assert!(passes(&st, line[3], 2));
    // The arrival does not count: line[1] has nothing in the middle.
    assert!(passes(&st, line[1], 0));
    // An obstacle in the middle (Brogan) does not spend the limit.
    st.place(brogan, line[1]);
    assert!(passes(&st, line[3], 1));
    assert!(!passes(&st, line[4], 1), "line[2] and line[3] are empty");
    // Out of a straight line, nothing passes.
    let hex = |t: u16| g.board.tile(t).hex;
    let bent = (0..g.board.tiles.len() as u16)
        .find(|t| !hex(line[0]).is_straight_line(hex(*t)))
        .unwrap();
    assert!(!passes(&st, bent, 9));
}

/// Mrak, Stone Grip: `FarthestEmptyAdjacentFilter` lets through only the empty tile next to the target
/// farthest from whoever acts (a tie lets all through); the tiles already chosen in the batch count as
/// occupied and the next farthest becomes valid.
#[test]
fn farthest_empty_adjacent_follows_the_chosen_hexes_of_the_batch() {
    let (g, mut st) = game(&["Mrak"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 4);
    st.place(me, line[0]);
    st.place(brogan, line[2]);
    st.ctx.set(Key::GripHero, Val::Entity(brogan));
    let hex = |t: u16| g.board.tile(t).hex;
    let distance = |t: u16| hex(line[0]).distance(hex(t));
    let empty_neighbors: Vec<u16> = g.board.neighbors[line[2] as usize]
        .iter()
        .flatten()
        .copied()
        .filter(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
        .collect();
    let passing = |st: &State, occupied: &'static [Key]| -> Vec<u16> {
        let f = Filter::FarthestEmptyAdjacent {
            origin: UnitRef::Actor,
            anchor_key: Key::GripHero,
            occupied,
        }
        .bind(&g, st);
        (0..g.board.tiles.len() as u16)
            .filter(|t| f.check(&g, st, Cand::Tile(*t)))
            .collect()
    };
    let farthest = empty_neighbors.iter().map(|t| distance(*t)).max().unwrap();
    let first = passing(&st, &[]);
    assert!(!first.is_empty());
    assert!(first.iter().all(|t| distance(*t) == farthest));
    assert!(first.iter().all(|t| empty_neighbors.contains(t)));
    assert_eq!(
        first.len(),
        empty_neighbors
            .iter()
            .filter(|t| distance(**t) == farthest)
            .count(),
        "the tie passes whole"
    );
    // With the first tile chosen (slot 0), the next farthest passes and it does not.
    st.ctx.set(Key::GripHex0, Val::Hex(hex(first[0])));
    let second = passing(&st, &[Key::GripHex0]);
    assert!(!second.contains(&first[0]));
    let rest: Vec<u16> = empty_neighbors
        .iter()
        .copied()
        .filter(|t| *t != first[0])
        .collect();
    let next = rest.iter().map(|t| distance(*t)).max().unwrap();
    assert!(second.iter().all(|t| distance(*t) == next));
}

/// Mrak, Stone Grip: the batch is 3 Rocks or nothing. With a token on the board, the 3 come out first (the
/// removed token frees the supply) and only then comes the choice of tiles; without 3 empty tiles beside
/// the target, the optional step ends without asking anything.
#[test]
fn place_token_batch_removes_the_supply_first_and_skips_when_it_does_not_fit() {
    use goa2::domain::state::TokenType;
    let setup = || {
        let (g, mut st) = game(&["Mrak"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let line = free_line(&g, &st, 4);
        st.place(me, line[0]);
        st.place(brogan, line[2]);
        (g, st)
    };
    let grip = |g: &Game, st: &State| {
        let card = card_by_effect(g, 0, "stone_grip");
        goa2::effects::get_steps(g, st, 0, card)
    };
    let rocks_on_board = |st: &State| {
        st.token_pool[TokenType::Rock as usize]
            .iter()
            .filter(|t| st.pos[**t as usize].is_some())
            .count()
    };

    // Free supply: target, three tile choices, and the 3 tokens on the board.
    let (g, mut st) = setup();
    let frames = grip(&g, &st);
    run_frames(&g, &mut st, frames);
    let prompts = answer_first_each(&g, &mut st);
    let places: Vec<&String> = prompts
        .iter()
        .filter(|p| p.starts_with("Place rock"))
        .collect();
    assert_eq!(places.len(), 3, "{prompts:?}");
    assert_eq!(rocks_on_board(&st), 3);
    let placed: Vec<u16> = st.token_pool[TokenType::Rock as usize]
        .iter()
        .filter_map(|t| st.pos[*t as usize])
        .collect();
    assert_eq!(placed.len(), 3);

    // The 3 tokens on the board: the owner removes the 3 (the first option each time), and only then
    // chooses the tiles. No token of the batch is offered to leave.
    let (g, mut st) = setup();
    let rocks = st.token_pool[TokenType::Rock as usize].clone();
    let far: Vec<u16> = (0..g.board.tiles.len() as u16)
        .filter(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
        .rev()
        .take(3)
        .collect();
    for (rock, tile) in rocks.iter().zip(&far) {
        st.place(*rock, *tile);
    }
    let frames = grip(&g, &st);
    run_frames(&g, &mut st, frames);
    let prompts = answer_first_each(&g, &mut st);
    let removals = prompts
        .iter()
        .filter(|p| p.starts_with("Select a rock token to remove"))
        .count();
    assert_eq!(removals, 3, "{prompts:?}");
    let first_place = prompts
        .iter()
        .position(|p| p.starts_with("Place rock"))
        .unwrap();
    assert!(
        prompts[..first_place]
            .iter()
            .filter(|p| p.starts_with("Select a rock token to remove"))
            .count()
            == 3
    );
    assert_eq!(rocks_on_board(&st), 3);

    // Without 3 empty tiles next to the target: the batch does not fit, nothing is asked and nothing is placed.
    let (g, mut st) = setup();
    let brogan = st.hero_entity(1);
    let at = st.pos[brogan as usize].unwrap();
    let mut blockers = st
        .minions
        .iter()
        .flatten()
        .copied()
        .collect::<Vec<_>>()
        .into_iter();
    let mut left = 4;
    for n in g.board.neighbors[at as usize].iter().flatten() {
        if left > 0 && st.occupant[*n as usize].is_none() && !g.board.tile(*n).terrain {
            // Any piece counts as an obstacle: a minion from the reserve or a token.
            let piece = blockers.next().unwrap();
            if st.pos[piece as usize].is_some() {
                st.remove(piece);
            }
            st.place(piece, *n);
            left -= 1;
        }
    }
    let empty_around = g.board.neighbors[at as usize]
        .iter()
        .flatten()
        .filter(|n| st.occupant[**n as usize].is_none() && !g.board.tile(**n).terrain)
        .count();
    assert!(empty_around < 3, "setup: only {empty_around} empty tiles");
    let frames = grip(&g, &st);
    run_frames(&g, &mut st, frames);
    let prompts = answer_first_each(&g, &mut st);
    assert!(
        prompts.iter().all(|p| !p.starts_with("Place rock")),
        "{prompts:?}"
    );
    assert_eq!(rocks_on_board(&st), 0);
}

/// Mrak, Fissure: `PlaceTokensInLineStep` places a Rock on each of the first 3 empty tiles
/// of the line, skipping tiles with an obstacle, and stores the list; with no free supply, the owner removes the
/// missing one and the line is recomputed.
#[test]
fn place_tokens_in_line_skips_obstacles_and_takes_the_first_three_empty_spaces() {
    use goa2::domain::state::TokenType;
    use goa2::engine::steps::markers::PlaceTokensInLine;
    let (g, mut st) = game(&["Mrak"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 7);
    let hex = |t: u16| g.board.tile(t).hex;
    st.place(me, line[0]);
    // Brogan beside fixes the direction; an obstacle on the third tile is skipped.
    st.place(brogan, line[3]);
    st.ctx.set(Key::FissureDirRef, Val::Hex(hex(line[1])));
    let step = || PlaceTokensInLine {
        token_type: TokenType::Rock,
        origin: UnitRef::Actor,
        direction_ref_key: Key::FissureDirRef,
        output_key: Some(Key::FissureRockHexes),
    };
    run(&g, &mut st, vec![step().into()]);
    let expected = [line[1], line[2], line[4]];
    for t in expected {
        let occupant = st.occupant[t as usize].expect("token on the tile");
        assert!(matches!(
            st.entities[occupant as usize].kind,
            EntityKind::Token(TokenType::Rock)
        ));
    }
    assert_eq!(
        st.ctx.get(Key::FissureRockHexes),
        Some(&Val::List(
            expected.iter().map(|t| Val::Hex(hex(*t))).collect()
        ))
    );
    assert!(st.occupant[line[5] as usize].is_none());

    // No free supply: the fourth round removes one before placing.
    let (g, mut st) = game(&["Mrak"], &["Brogan"]);
    let me = st.hero_entity(0);
    let line = free_line(&g, &st, 8);
    st.place(me, line[0]);
    let rocks = st.token_pool[TokenType::Rock as usize].clone();
    for (rock, tile) in rocks.iter().zip([line[6], line[7], line[5]]) {
        st.place(*rock, tile);
    }
    let hex = |t: u16| g.board.tile(t).hex;
    st.ctx.set(Key::FissureDirRef, Val::Hex(hex(line[1])));
    run(&g, &mut st, vec![step().into()]);
    let request = st
        .request
        .clone()
        .expect("the owner chooses the token to remove");
    assert!(request.options.len() == 3);
    let prompts = answer_first_each(&g, &mut st);
    assert!(prompts.len() <= 3, "{prompts:?}");
    let on_board = rocks
        .iter()
        .filter(|t| st.pos[**t as usize].is_some())
        .count();
    assert_eq!(on_board, 3, "the 3 tokens on the board after repositioning");
}

/// Mrak, Stone Carapace and Rock Solid (DISCARD_SHIELD): the played card receives the forced discard
/// in place of one from the hand (the choice offers the hand and, afterwards, the shield card) and can also be
/// used in the defense reaction; when it is discarded, the effect goes with it.
#[test]
fn discard_shield_card_takes_the_forced_discard_and_the_defense() {
    use goa2::data::CardState;
    let setup = |with_shield: bool| {
        let (g, mut st) = game(&["Mrak"], &["Brogan"]);
        let me = st.hero_entity(0);
        let line = free_line(&g, &st, 1);
        st.place(me, line[0]);
        let carapace = card_by_effect(&g, 0, "stone_carapace");
        st.heroes[0].hand.retain(|c| *c != carapace);
        st.heroes[0].played = vec![Some(carapace)];
        st.cards[carapace as usize].state = CardState::Resolved;
        st.cards[carapace as usize].facedown = false;
        if with_shield {
            let scope = EffectScope {
                shape: Shape::Point,
                range: 0,
                origin: Some(me),
                affects: AffectsFilter::AllUnits,
            };
            let effect = ActiveEffect {
                source: me,
                source_card: Some(carapace),
                is_active: true,
                ..ActiveEffect::new(EffectType::DiscardShield, scope, DurationType::ThisRound)
            };
            create_effect(&g, &mut st, effect);
        }
        st.ctx.set(Key::VictimId, Val::Entity(me));
        (g, st, carapace)
    };
    let discard = Step::ForceDiscard {
        victim_key: Key::VictimId,
        immunity_source: None,
    };

    // Without the shield, only the hand.
    let (g, mut st, carapace) = setup(false);
    run(&g, &mut st, vec![discard.clone()]);
    let hand: Vec<Sel> = st.heroes[0].hand.iter().map(|c| Sel::Card(*c)).collect();
    assert_eq!(st.request.as_ref().unwrap().options, hand);

    // With the shield, the hand and then the played card; choosing it discards it and ends the effect.
    let (g, mut st, carapace2) = setup(true);
    assert_eq!(carapace, carapace2);
    run(&g, &mut st, vec![discard]);
    let mut with_shield = hand.clone();
    with_shield.push(Sel::Card(carapace));
    assert_eq!(st.request.as_ref().unwrap().options, with_shield);
    submit_input(&mut st, Sel::Card(carapace)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.heroes[0].played[0].is_none());
    assert!(st.heroes[0].discard.contains(&carapace));
    assert!(!goa2::engine::active::has_type(
        &st,
        EffectType::DiscardShield
    ));

    // The defense reaction also offers the shield card (secondary defense), after the hand.
    let (g, mut st, carapace) = setup(true);
    st.ctx.set(Key::AttackDamage, Val::Int(3));
    run(
        &g,
        &mut st,
        vec![Step::ReactionWindow {
            target_key: Key::VictimId,
        }],
    );
    let request = st.request.clone().unwrap();
    assert!(request.options.contains(&Sel::Card(carapace)));
    assert_eq!(request.options.last(), Some(&Sel::Choice(Choice::Pass)));
    let hand_defenders = request
        .options
        .iter()
        .position(|o| *o == Sel::Card(carapace));
    assert_eq!(
        hand_defenders,
        Some(request.options.len() - 2),
        "the shield card comes after the hand cards"
    );
}

/// Mrak's discard shield, as the card steps build it.
fn rock_shield(me: EntityId, card: u16) -> ActiveEffect {
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(me),
        affects: AffectsFilter::AllUnits,
    };
    ActiveEffect {
        source: me,
        source_card: Some(card),
        is_active: true,
        ..ActiveEffect::new(EffectType::DiscardShield, scope, DurationType::ThisRound)
    }
}

/// An effect bound to a card does not start while its card is in the hand: "an effect of a card ends when the card
/// leaves the resolved cards", so one created for a card that is back in hand would live for nothing and, worse, wake
/// up when the card is played again. The turn's card (still resolving), a resolved one and a card in the discard
/// (defense texts, cards performed from the discard and the forced perform of a defense card create their effects
/// there on purpose) carry their effects as before.
#[test]
fn a_card_bound_effect_does_not_start_while_its_card_is_in_the_hand() {
    use goa2::data::CardState;
    use goa2::engine::active::{active_shield_cards, expire_by_card, has_type};
    let (g, mut st) = game(&["Mrak"], &["Brogan"]);
    let me = st.hero_entity(0);
    let rock = card_by_effect(&g, 0, "rock_solid");
    st.cards[rock as usize].set_state(CardState::Hand);
    // Before `CARD_LOCATION_RULES` it did start.
    let mut before = g.clone();
    before.rules_version = 11;
    assert!(create_effect(&before, &mut st.clone(), rock_shield(me, rock)).is_some());
    assert!(create_effect(&g, &mut st, rock_shield(me, rock)).is_none());
    assert!(!has_type(&st, EffectType::DiscardShield));
    for state in [
        CardState::Unresolved,
        CardState::Resolved,
        CardState::Discard,
    ] {
        expire_by_card(&mut st, rock);
        st.cards[rock as usize].set_state(state);
        assert!(
            create_effect(&g, &mut st, rock_shield(me, rock)).is_some(),
            "{state:?}"
        );
        assert!(has_type(&st, EffectType::DiscardShield), "{state:?}");
    }
    // The discard is not a place for a shield card (only the cards on the table are).
    assert!(active_shield_cards(&st, 0).is_empty());
    st.cards[rock as usize].set_state(CardState::Resolved);
    // On the table it is a shield card: in its slot or as the turn's card.
    st.heroes[0].hand.retain(|c| *c != rock);
    st.heroes[0].discard.retain(|c| *c != rock);
    st.heroes[0].current = Some(rock);
    assert_eq!(active_shield_cards(&st, 0), vec![rock]);
    st.heroes[0].current = None;
    st.heroes[0].played = vec![Some(rock)];
    assert_eq!(active_shield_cards(&st, 0), vec![rock]);
}

/// The answers of a scripted game: the first option, except what `pick` chooses.
fn answer_with(
    g: &Game,
    st: &mut State,
    mut pick: impl FnMut(&goa2::engine::Request, &str) -> Option<Sel>,
) {
    for _ in 0..60 {
        let Some(request) = st.request.clone() else {
            return;
        };
        let prompt = request.prompt.render(g, st, &request.options);
        let choice = pick(&request, &prompt).unwrap_or(request.options[0]);
        submit_input(st, choice).unwrap();
        process_stack(g, st);
    }
    panic!("the game keeps asking: {:?}", st.request);
}

/// Whisper's Swift Justice makes Mrak perform the movement of the card he defended with: Rock Solid moves, retrieves
/// itself (or not) and only then creates its shield, so the shield is created for a card that is back in his hand.
/// From `CARD_LOCATION_RULES` on it does not start; before, it did.
#[test]
fn swift_justice_forcing_rock_solid_to_retrieve_itself_leaves_no_shield() {
    use goa2::data::CardState;
    use goa2::domain::state::Phase;
    use goa2::engine::active::{active_shield_cards, has_type};
    let play = |retrieve: bool, version: u8| {
        let (mut g, mut st) = game(&["Whisper"], &["Mrak"]);
        g.rules_version = version;
        let (whisper, mrak) = (st.hero_entity(0), st.hero_entity(1));
        let line = free_line(&g, &st, 8);
        st.place(whisper, line[0]);
        st.place(mrak, line[2]);
        let swift = card_by_effect(&g, 0, "swift_justice");
        st.heroes[0].hand.retain(|c| *c != swift);
        st.heroes[0].current = Some(swift);
        st.cards[swift as usize].set_state(CardState::Unresolved);
        st.cards[swift as usize].facedown = false;
        let rock = card_by_effect(&g, 1, "rock_solid");
        if !st.heroes[1].hand.contains(&rock) {
            st.heroes[1].hand.push(rock);
        }
        st.cards[rock as usize].set_state(CardState::Hand);
        st.cards[rock as usize].facedown = false;
        st.heroes[1].discard.clear();
        st.phase = Phase::Resolution;
        st.turn = 2;
        st.unresolved = vec![0];
        st.stack.push(Step::FindNextActor.into());
        process_stack(&g, &mut st);
        answer_with(&g, &mut st, |request, prompt| {
            if prompt.contains("retrieve") {
                return Some(if retrieve {
                    Sel::Card(rock)
                } else {
                    Sel::Choice(Choice::Skip)
                });
            }
            if request.options.contains(&Sel::Card(rock)) {
                return Some(Sel::Card(rock));
            }
            if request.options.contains(&Sel::Action(Action::Attack)) {
                return Some(Sel::Action(Action::Attack));
            }
            if request.options.contains(&Sel::Entity(mrak)) {
                return Some(Sel::Entity(mrak));
            }
            None
        });
        (g, st, rock)
    };

    let (_, st, rock) = play(true, 12);
    assert!(
        st.heroes[1].hand.contains(&rock),
        "Rock Solid retrieved itself"
    );
    assert!(!has_type(&st, EffectType::DiscardShield));
    assert!(active_shield_cards(&st, 1).is_empty());
    let (_, st, _) = play(true, 11);
    assert!(has_type(&st, EffectType::DiscardShield));

    // Not retrieved (the forum's answer, relayed by Jonathan, 10/12): the card stays in the discard and the shield
    // bound to it does start, and does nothing there: a card in the discard is never offered, only a card on the
    // table is a shield card.
    let (_, st, rock) = play(false, 12);
    assert!(
        st.heroes[1].discard.contains(&rock),
        "it stayed in the discard"
    );
    assert!(has_type(&st, EffectType::DiscardShield));
    assert!(active_shield_cards(&st, 1).is_empty());
}

/// Mrak plays Rock Solid and resolves it with its movement: the shield is born and, with the card resolved, it is
/// offered as a defense and for a forced discard until the end of the round.
#[test]
fn a_rock_solid_resolved_with_its_movement_shields_until_the_end_of_the_round() {
    use goa2::data::CardState;
    use goa2::domain::state::Phase;
    use goa2::engine::active::{active_shield_cards, expire_effects, has_type};
    let (g, mut st) = game(&["Mrak"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 8);
    st.place(me, line[0]);
    st.place(brogan, line[7]);
    let rock = card_by_effect(&g, 0, "rock_solid");
    st.heroes[0].hand.retain(|c| *c != rock);
    st.heroes[0].current = Some(rock);
    st.cards[rock as usize].set_state(CardState::Unresolved);
    st.cards[rock as usize].facedown = false;
    st.phase = Phase::Resolution;
    st.turn = 2;
    st.unresolved = vec![0];
    st.stack.push(Step::FindNextActor.into());
    process_stack(&g, &mut st);
    answer_with(&g, &mut st, |request, prompt| {
        if prompt.contains("retrieve") {
            return Some(Sel::Choice(Choice::Skip));
        }
        request
            .options
            .contains(&Sel::Action(Action::Movement))
            .then_some(Sel::Action(Action::Movement))
    });
    assert!(has_type(&st, EffectType::DiscardShield));
    assert_eq!(st.cards[rock as usize].state, CardState::Resolved);
    assert_eq!(active_shield_cards(&st, 0), vec![rock]);
    // An attack on Mrak: the card is offered as a defense.
    st.current_actor = Some(brogan);
    st.resolution_owner = Some(1);
    st.ctx.set(Key::VictimId, Val::Entity(me));
    st.ctx.set(Key::AttackDamage, Val::Int(3));
    run(
        &g,
        &mut st,
        vec![Step::ReactionWindow {
            target_key: Key::VictimId,
        }],
    );
    let request = st.request.clone().unwrap();
    assert!(request.options.contains(&Sel::Card(rock)));
    // The round ends: the shield goes.
    st.request = None;
    st.stack.clear();
    expire_effects(&mut st, DurationType::ThisRound);
    assert!(!has_type(&st, EffectType::DiscardShield));
    assert!(active_shield_cards(&st, 0).is_empty());
}

/// Mrak's Rock Solid is his revealed turn card and he has not acted yet: with a shield effect active on it (as before
/// `CARD_LOCATION_RULES`, after it took itself back), the defense reaction and a forced discard offer it, as in Python.
#[test]
fn an_unresolved_turn_card_with_a_shield_is_offered_as_one() {
    use goa2::data::CardState;
    use goa2::engine::active::active_shield_cards;
    let (g, mut st) = game(&["Mrak"], &["Brogan"]);
    let me = st.hero_entity(0);
    let line = free_line(&g, &st, 2);
    st.place(me, line[0]);
    st.place(st.hero_entity(1), line[1]);
    let rock = card_by_effect(&g, 0, "rock_solid");
    st.heroes[0].hand.retain(|c| *c != rock);
    st.heroes[0].current = Some(rock);
    st.cards[rock as usize].set_state(CardState::Unresolved);
    st.cards[rock as usize].facedown = false;
    assert!(create_effect(&g, &mut st, rock_shield(me, rock)).is_some());
    st.unresolved = vec![0];
    st.current_actor = Some(st.hero_entity(1));
    st.resolution_owner = Some(1);
    st.ctx.set(Key::VictimId, Val::Entity(me));
    st.ctx.set(Key::AttackDamage, Val::Int(3));
    assert_eq!(active_shield_cards(&st, 0), vec![rock]);
    let mut reaction = st.clone();
    run(
        &g,
        &mut reaction,
        vec![Step::ReactionWindow {
            target_key: Key::VictimId,
        }],
    );
    let request = reaction.request.clone().unwrap();
    assert!(request.options.contains(&Sel::Card(rock)));
    run(
        &g,
        &mut st,
        vec![Step::ForceDiscard {
            victim_key: Key::VictimId,
            immunity_source: None,
        }],
    );
    let request = st.request.clone().unwrap();
    assert!(request.options.contains(&Sel::Card(rock)));
}

/// "Discarded this turn" is emptied when the turn ends, before the closing steps: what they make a
/// hero discard stays through the next planning (after turn 4, through the end of the round too).
/// From `CARD_LOCATION_RULES` on, revealing the next turn's cards empties it again.
#[test]
fn a_closing_step_discard_is_dropped_at_the_next_reveal_only_under_the_new_rules() {
    use goa2::engine::phases::{commit_card, end_turn};
    use goa2::engine::{CardRef, HeroRef};
    for (version, turn) in [(11, 2u8), (11, 4), (12, 2), (12, 4)] {
        let (mut g, mut st) = game(&["Emmitt"], &["Brogan"]);
        g.rules_version = version;
        assert!(g.tracks_turn_discards);
        let me = st.hero_entity(0);
        let card = st.heroes[1].hand[0];
        let scope = EffectScope {
            shape: Shape::Global,
            range: 0,
            origin: None,
            affects: AffectsFilter::AllUnits,
        };
        let closing = ActiveEffect {
            source: me,
            is_active: true,
            finishing_steps: vec![
                Step::DiscardCard {
                    card: CardRef::Id(card),
                    hero: HeroRef::Id(1),
                }
                .into(),
            ],
            ..ActiveEffect::new(EffectType::DelayedTrigger, scope, DurationType::ThisTurn)
        };
        create_effect(&g, &mut st, closing);
        st.turn = turn;
        end_turn(&g, &mut st);
        process_stack(&g, &mut st);
        assert_eq!(st.phase, goa2::domain::state::Phase::Planning);
        assert_eq!(st.heroes[1].turn_discards, vec![card], "turn {turn}");
        for h in 0..2u8 {
            let play = st.heroes[h as usize].hand[0];
            commit_card(&g, &mut st, h, play).unwrap();
        }
        let kept: &[u16] = if version < 12 { &[card] } else { &[] };
        assert_eq!(st.heroes[1].turn_discards, kept, "v{version}, turn {turn}");
    }
}

/// A card that a swap leaves in the discard was discarded this turn, from `CARD_LOCATION_RULES` on.
#[test]
fn a_card_swapped_into_the_discard_was_discarded_this_turn() {
    use goa2::engine::CardRef;
    for version in [11, 12] {
        let (mut g, mut st) = game(&["Emmitt"], &["Brogan"]);
        g.rules_version = version;
        let (held, gone) = (st.heroes[0].hand[0], st.heroes[0].hand[1]);
        st.heroes[0].hand.retain(|c| *c != gone);
        st.heroes[0].discard.push(gone);
        st.cards[gone as usize].set_state(goa2::data::CardState::Discard);
        st.ctx.set(Key::TcCard, Val::Card(held));
        run(
            &g,
            &mut st,
            vec![Step::SwapCard {
                target: CardRef::Id(gone),
                source_key: Some(Key::TcCard),
                hero_key: None,
            }],
        );
        assert_eq!(st.heroes[0].discard, vec![held], "v{version}");
        let logged: &[u16] = if version < 12 { &[] } else { &[held] };
        assert_eq!(st.heroes[0].turn_discards, logged, "v{version}");
    }
}

/// The retrieval takes the card from the turn's slot too, whoever retrieves: Time Capsule takes back a card discarded
/// this turn even when its owner is waiting to act with it, and that hero loses the turn.
#[test]
fn retrieving_takes_a_turn_card_and_its_hero_loses_the_turn() {
    use goa2::data::CardState;
    let retrieve = |st: &mut State, g: &Game, key: Key, hero_key: Option<Key>| {
        run(
            g,
            st,
            vec![Step::RetrieveCard {
                card_key: key,
                hero_key,
            }],
        );
    };

    // Time Capsule: Emmitt resolves, Gydion's revealed card goes back to his hand.
    let (g, mut st) = game(&["Emmitt", "Gydion"], &["Brogan"]);
    let card = st.heroes[1].hand[0];
    st.heroes[1].hand.retain(|c| *c != card);
    st.heroes[1].current = Some(card);
    st.cards[card as usize].set_state(CardState::Unresolved);
    st.cards[card as usize].facedown = false;
    st.phase = goa2::domain::state::Phase::Resolution;
    st.unresolved = vec![1];
    st.current_actor = Some(st.hero_entity(0));
    st.resolution_owner = Some(0);
    st.ctx.set(Key::TcCard, Val::Card(card));
    st.ctx.set(Key::TcHero, Val::Entity(st.hero_entity(1)));
    retrieve(&mut st, &g, Key::TcCard, Some(Key::TcHero));
    assert!(st.heroes[1].hand.contains(&card));
    assert_eq!(st.heroes[1].current, None);
    run(&g, &mut st, vec![Step::FindNextActor]);
    assert_eq!((st.turn, st.unresolved.len()), (2, 0), "the turn ended");
    assert_eq!(
        st.heroes[1].played,
        vec![None],
        "an empty slot for the turn"
    );

    // Peak Precision: Brynn resolves it and retrieves it.
    let setup = || {
        let (g, mut st) = game(&["Brynn"], &["Brogan"]);
        let peak = card_by_effect(&g, 0, "peak_precision");
        st.heroes[0].hand.retain(|c| *c != peak);
        st.heroes[0].current = Some(peak);
        st.cards[peak as usize].set_state(CardState::Unresolved);
        st.cards[peak as usize].facedown = false;
        st.unresolved = vec![];
        st.resolution_owner = Some(0);
        st.ctx.set(Key::PpCard, Val::Card(peak));
        (g, st, peak)
    };
    let (g, mut st, peak) = setup();
    retrieve(&mut st, &g, Key::PpCard, None);
    assert!(st.heroes[0].hand.contains(&peak));
    assert_eq!(st.heroes[0].current, None);
}

/// A hero who has not acted yet and loses the card that was to be resolved has nothing to play: the turn goes on
/// without him (Mrak's shield card discarded before it resolves, Time Capsule taking a turn card). The turn card is
/// taken from the slot by the primitive itself here.
#[test]
fn an_unresolved_hero_who_loses_his_turn_card_does_not_stall_the_turn() {
    use goa2::data::CardState;
    use goa2::domain::state::Phase;
    use goa2::engine::{CardRef, HeroRef};
    let setup = || {
        let (g, mut st) = game(&["Mrak"], &["Brogan"]);
        let me = st.hero_entity(0);
        let line = free_line(&g, &st, 2);
        st.place(me, line[0]);
        st.place(st.hero_entity(1), line[1]);
        let rock = card_by_effect(&g, 0, "rock_solid");
        st.heroes[0].hand.retain(|c| *c != rock);
        st.heroes[0].current = Some(rock);
        st.cards[rock as usize].set_state(CardState::Unresolved);
        st.cards[rock as usize].facedown = false;
        st.phase = Phase::Resolution;
        st.turn = 2;
        st.unresolved = vec![0];
        st.current_actor = Some(st.hero_entity(1));
        st.resolution_owner = Some(1);
        (g, st, rock)
    };
    let take = |rock| Step::DiscardCard {
        card: CardRef::Id(rock),
        hero: HeroRef::Id(0),
    };

    // The only one left: the turn ends.
    let (g, mut st, rock) = setup();
    st.stack.push(Step::FindNextActor.into());
    run(&g, &mut st, vec![take(rock)]);
    assert!(st.heroes[0].current.is_none());
    assert!(st.heroes[0].discard.contains(&rock));
    assert!(st.unresolved.is_empty());
    assert!(st.request.is_none() && st.stack.is_empty());
    assert_eq!(
        (st.phase, st.turn),
        (Phase::Planning, 3),
        "the turn moved on to the next planning"
    );
    assert_eq!(
        st.heroes[0].played,
        vec![None, None],
        "the turn's slot is closed with no card"
    );

    // Another hero still to act: he acts, and Mrak is not left in the list.
    let (g, mut st, rock) = setup();
    let brogan = st.heroes[1].hand[0];
    st.heroes[1].hand.retain(|c| *c != brogan);
    st.heroes[1].current = Some(brogan);
    st.cards[brogan as usize].facedown = false;
    st.unresolved = vec![0, 1];
    st.stack.push(Step::FindNextActor.into());
    run(&g, &mut st, vec![take(rock)]);
    assert_eq!(st.current_actor, Some(st.hero_entity(1)));
    assert!(st.unresolved.is_empty(), "Mrak left the list, Brogan acts");
    assert_eq!(
        st.request.as_ref().map(|r| r.player),
        Some(goa2::engine::Player::Hero(1))
    );
}

/// Mrak, ultimate (Rock and a Hard Place): only from level 8, once per turn, and each enemy hero
/// next to a Rock of the group discards a card (immune ones, no).
#[test]
fn offer_rock_ultimate_asks_once_and_makes_the_adjacent_enemy_discard() {
    use goa2::engine::steps::markers::OfferRockUltimate;
    let setup = || {
        let (g, mut st) = game(&["Mrak"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let line = free_line(&g, &st, 5);
        st.place(me, line[0]);
        st.place(brogan, line[3]);
        // The Rock goes at line[2], next to Brogan.
        st.ctx
            .set(Key::StompVacated, Val::Hex(g.board.tile(line[2]).hex));
        (g, st)
    };
    let offer = || OfferRockUltimate {
        hex_keys: &[Key::StompVacated],
        hexes_key: None,
    };

    // Below level 8, nothing.
    let (g, mut st) = setup();
    run(&g, &mut st, vec![offer().into()]);
    assert!(st.request.is_none());

    // At level 8: asks; "Apply" makes Brogan discard, and a second offer does not ask.
    let (g, mut st) = setup();
    st.heroes[0].level = 8;
    let hand_before = st.heroes[1].hand.len();
    run(&g, &mut st, vec![offer().into(), offer().into()]);
    let request = st.request.clone().expect("the ultimate asks");
    assert_eq!(request.options, vec![Sel::Int(1), Sel::Int(0)]);
    submit_input(&mut st, Sel::Int(1)).unwrap();
    process_stack(&g, &mut st);
    let discard = st.request.clone().expect("Brogan chooses the discard");
    assert_eq!(discard.player, goa2::engine::Player::Hero(1));
    submit_input(&mut st, discard.options[0]).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_none(), "the second offer does not ask");
    assert_eq!(st.heroes[1].hand.len(), hand_before - 1);

    // "Skip" does not spend the offer: the next one asks again.
    let (g, mut st) = setup();
    st.heroes[0].level = 8;
    run(&g, &mut st, vec![offer().into(), offer().into()]);
    submit_input(&mut st, Sel::Int(0)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_some(), "declining does not mark it as used");
}

/// The sizes the benchmark assumes (`docs/construcao.md`): a new variant
/// that is too big fattens every copy of the step stack. A big step goes in a `Box`.
#[test]
fn hot_path_types_keep_their_size() {
    use goa2::engine::Frame;
    assert_eq!(size_of::<Step>(), 32);
    assert_eq!(size_of::<Filter>(), 32);
    assert_eq!(size_of::<Frame>(), 56);
    assert_eq!(size_of::<SelectStep>(), 128);
    // 560 before `Request::disabled` (an empty `Vec`: three words in the open request, no allocation).
    assert_eq!(size_of::<State>(), 584);
    // 128 before the override-only data (free id, granted passive, `except_attackers`) moved into one box.
    assert_eq!(size_of::<ActiveEffect>(), 120);
}

/// A free tile (no terrain or occupant) `distance` tiles from `from`.
fn free_tile_at(game: &Game, st: &State, from: EntityId, distance: u8) -> u16 {
    let origin = game.board.tile(st.pos[from as usize].unwrap()).hex;
    (0..game.board.tiles.len() as u16)
        .find(|t| {
            game.board.tile(*t).hex.distance(origin) == distance
                && !game.board.tile(*t).terrain
                && st.occupant[*t as usize].is_none()
        })
        .unwrap()
}

/// The `board_entities` of the player's view.
fn board_entities(game: &Game, st: &State) -> serde_json::Value {
    goa2::domain::view::build(game, st, goa2::domain::view::Viewer::All)["board_entities"].clone()
}

/// Trinkets, `PlaceTurretStep` and `RemoveTurretStep`: there is only one Turret, an obstacle, that only changes place
/// or leaves; the view lists it after the first placement, and with no tile when it leaves. Occupied by another
/// thing, or off the board when removing, the mandatory step aborts (the optional one does not).
#[test]
fn turret_is_a_single_obstacle_that_moves_and_leaves_the_board() {
    let (g, mut st) = game(&["Trinkets"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let turret = st.turret().expect("Trinkets' game has the Turret");
    assert_eq!(st.pos[turret as usize], None);
    assert_eq!(board_entities(&g, &st), serde_json::json!([]));
    let (a, b) = (free_tile_at(&g, &st, me, 1), free_tile_at(&g, &st, me, 2));
    let place = |hex_key: Key| Step::PlaceTurret {
        hex_key,
        owner: Some(0),
        output_key: Some(Key::SalvageTurretId),
    };
    st.ctx
        .set(Key::SalvageTurretHex, Val::Hex(g.board.tile(a).hex));
    run(&g, &mut st, vec![place(Key::SalvageTurretHex)]);
    assert_eq!(st.pos[turret as usize], Some(a));
    assert_eq!(st.occupant[a as usize], Some(turret));
    assert!(
        goa2::engine::rules::is_obstacle_for_actor(&g, &st, a, Some(me)),
        "the Turret occupies the tile and counts as an obstacle"
    );
    assert_eq!(st.ctx.entity(Key::SalvageTurretId), Some(turret));
    let listed = board_entities(&g, &st);
    assert_eq!(listed[0]["entity_kind"], "turret");
    assert_eq!(listed[0]["owner_id"], g.heroes[0].id.as_str());
    assert_eq!(listed[0]["hex"]["q"], g.board.tile(a).hex.q);

    // Placing again changes place (the earlier one is freed) and the Turret remains just one.
    st.ctx
        .set(Key::SalvageTurretHex, Val::Hex(g.board.tile(b).hex));
    run(&g, &mut st, vec![place(Key::SalvageTurretHex)]);
    assert_eq!(st.pos[turret as usize], Some(b));
    assert_eq!(st.occupant[a as usize], None);
    assert_eq!(board_entities(&g, &st).as_array().unwrap().len(), 1);

    // Another unit's tile: the mandatory step aborts and the Turret stays where it was.
    let onto_brogan = st.pos[brogan as usize].unwrap();
    st.ctx.set(
        Key::SalvageTurretHex,
        Val::Hex(g.board.tile(onto_brogan).hex),
    );
    run(&g, &mut st, vec![place(Key::SalvageTurretHex)]);
    assert_eq!(st.pos[turret as usize], Some(b));

    // Leaves the board: the view keeps it, with no tile. Removing again aborts, with no panic.
    run(&g, &mut st, vec![Step::RemoveTurret { output_key: None }]);
    assert_eq!(st.pos[turret as usize], None);
    assert_eq!(st.occupant[b as usize], None);
    assert_eq!(board_entities(&g, &st)[0]["hex"], serde_json::Value::Null);
    run(&g, &mut st, vec![Step::RemoveTurret { output_key: None }]);
    assert_eq!(st.pos[turret as usize], None);

    // The Turret is neither a unit nor a token: no selection offers it.
    st.ctx
        .set(Key::SalvageTurretHex, Val::Hex(g.board.tile(a).hex));
    run(&g, &mut st, vec![place(Key::SalvageTurretHex)]);
    for target in [
        goa2::engine::steps::TargetType::Unit,
        goa2::engine::steps::TargetType::UnitOrToken,
    ] {
        let offered = goa2::engine::steps::selection::board_candidates(target, &g, &st);
        assert!(!offered.contains(&Cand::Entity(turret)), "{target:?}");
    }
}

/// Trinkets, `ResolvePreActionDiscardStep`: with the Disruptor active on the enemy hero in the Turret's
/// radius, they discard before the primary action and the effect is spent; with no card, only the `Grid`
/// (`discard_or_defeat`) defeats them and the effect stays; outside the radius, nothing.
#[test]
fn pre_action_discard_spends_on_a_discard_and_defeats_only_without_cards() {
    use goa2::engine::HeroRef;
    use goa2::engine::steps::cards::PreActionDiscard;
    let setup = |discard_or_defeat: bool| {
        let (g, mut st) = game(&["Trinkets"], &["Brogan"]);
        let (me, victim) = (st.hero_entity(0), st.hero_entity(1));
        let turret = st.turret().unwrap();
        st.place(turret, free_tile_at(&g, &st, victim, 1));
        let effect = ActiveEffect {
            source: me,
            discard_or_defeat,
            ..ActiveEffect::new(
                EffectType::PreActionDiscard,
                EffectScope {
                    shape: Shape::Radius,
                    range: 2,
                    origin: Some(turret),
                    affects: AffectsFilter::EnemyHeroes,
                },
                DurationType::ThisTurn,
            )
        };
        goa2::engine::active::create_effect(&g, &mut st, effect).unwrap();
        (g, st)
    };
    let step = || Step::ResolvePreActionDiscard(PreActionDiscard::new(HeroRef::Id(1), true));

    // With cards: discards one and the effect goes away (does not fire again).
    let (g, mut st) = setup(false);
    let hand = st.heroes[1].hand.len();
    run(&g, &mut st, vec![step()]);
    assert!(st.request.is_some(), "the hero chooses the card to discard");
    answer_first_each(&g, &mut st);
    assert_eq!(st.heroes[1].hand.len(), hand - 1);
    assert!(
        st.active_effects.is_empty(),
        "the discard spends the effect"
    );
    run(&g, &mut st, vec![step()]);
    assert_eq!(st.heroes[1].hand.len(), hand - 1);

    // With no cards: Jolt and Pulse ("if able") do nothing and the effect stays.
    let (g, mut st) = setup(false);
    st.heroes[1].hand.clear();
    run(&g, &mut st, vec![step()]);
    assert!(st.has_board_presence(&g, 1));
    assert_eq!(st.active_effects.len(), 1);

    // With no cards, Grid defeats the hero and the effect stays (only a discard spends it).
    let (g, mut st) = setup(true);
    st.heroes[1].hand.clear();
    run(&g, &mut st, vec![step()]);
    assert!(!st.has_board_presence(&g, 1), "defeated");
    assert_eq!(st.active_effects.len(), 1);

    // Outside the Turret's radius, nothing happens.
    let (g, mut st) = setup(false);
    let far = free_tile_at(&g, &st, st.turret().unwrap(), 4);
    let victim = st.hero_entity(1);
    st.remove(victim);
    st.place(victim, far);
    let hand = st.heroes[1].hand.len();
    run(&g, &mut st, vec![step()]);
    assert!(st.request.is_none());
    assert_eq!(st.heroes[1].hand.len(), hand);

    // The defender's path (`combat.rs`) finds the hero by the key and, defeated, goes on without aborting
    // the attacker's action.
    let defender_step = |abort_on_defeat: bool| {
        Step::ResolvePreActionDiscard(PreActionDiscard::new(
            HeroRef::Key(Key::DefenderId),
            abort_on_defeat,
        ))
    };
    let (g, mut st) = setup(false);
    let victim = st.hero_entity(1);
    st.ctx.set(Key::DefenderId, Val::Entity(victim));
    let hand = st.heroes[1].hand.len();
    run(&g, &mut st, vec![defender_step(false)]);
    assert!(st.request.is_some(), "the defender discards too");
    answer_first_each(&g, &mut st);
    assert_eq!(st.heroes[1].hand.len(), hand - 1);
    // Defeated: the defender's step ends and the rest goes on; the hero's turn one aborts.
    for (abort_on_defeat, follows) in [(false, true), (true, false)] {
        let (g, mut st) = setup(false);
        let victim = st.hero_entity(1);
        st.ctx.set(Key::DefenderId, Val::Entity(victim));
        st.remove(victim);
        let after = Step::SetContextFlag {
            key: Key::SalvageChoice,
            value: Val::Int(7),
        };
        run(&g, &mut st, vec![defender_step(abort_on_defeat), after]);
        assert_eq!(st.ctx.some(Key::SalvageChoice).is_some(), follows);
    }
}

/// Trinkets, the Barrier's aura: the effect attached to the token (`token`) gives +1 defense to whoever
/// is next to it, does not end by duration or with whoever created it, and goes away when the token goes.
#[test]
fn token_bound_effect_lives_and_dies_with_its_token() {
    use goa2::engine::active::{
        collect_turn_expiry, create_token_effect_step, expire_by_source, expire_effects,
    };
    let (g, mut st) = game(&["Trinkets"], &["Brogan"]);
    let me = st.hero_entity(0);
    let beside = free_tile_at(&g, &st, me, 1);
    st.ctx
        .set(Key::BarrierHex0, Val::Hex(g.board.tile(beside).hex));
    let aura = ActiveEffect::new(
        EffectType::AreaStatModifier,
        EffectScope {
            shape: Shape::Adjacent,
            range: 0,
            origin: None,
            affects: AffectsFilter::SelfAndFriendlyHeroes,
        },
        DurationType::Passive,
    );
    let aura = ActiveEffect {
        stat_type: Some(Stat::Defense),
        stat_value: 1,
        ..aura
    };
    run_frames(
        &g,
        &mut st,
        vec![
            Step::PlaceToken(goa2::engine::steps::markers::PlaceToken {
                output_key: Some(Key::BarrierToken0),
                ..goa2::engine::steps::markers::PlaceToken::new(
                    goa2::domain::state::TokenType::Barrier,
                    Key::BarrierHex0,
                )
            })
            .into(),
            create_token_effect_step(Key::BarrierToken0, aura),
        ],
    );
    let token = st.ctx.entity(Key::BarrierToken0).unwrap();
    assert_eq!(st.active_effects.len(), 1);
    let effect = &st.active_effects[0];
    assert!(effect.token.is_some() && effect.source_card.is_none());
    assert_eq!(effect.token, effect.scope.origin);
    assert_eq!(effect.scope.origin, Some(token));
    let defense =
        |st: &State, unit| goa2::engine::rules::computed_stat(&g, st, unit, Stat::Defense, 3);
    assert_eq!(defense(&st, me), 4, "next to the Barrier: +1 defense");
    st.remove(me);
    st.place(me, free_tile_at(&g, &st, token, 3));
    assert_eq!(defense(&st, me), 3, "far from the Barrier, no bonus");
    st.remove(me);
    st.place(me, free_tile_at(&g, &st, token, 1));
    assert_eq!(defense(&st, me), 4);

    // No duration sweep touches it, nor the defeat of whoever created it.
    assert!(collect_turn_expiry(&st).1.is_empty());
    for duration in [
        DurationType::Passive,
        DurationType::ThisTurn,
        DurationType::ThisRound,
    ] {
        expire_effects(&mut st, duration);
    }
    expire_by_source(&g, &mut st, me);
    assert_eq!(st.active_effects.len(), 1);

    // Leaves with the token.
    run(
        &g,
        &mut st,
        vec![Step::RemoveToken {
            token: UnitRef::Id(token),
        }],
    );
    assert!(st.active_effects.is_empty());
    assert_eq!(defense(&st, me), 3);
}

/// Silverarrow against Trinkets (found in the large-scale hunt): `CountMatchFilter` counts only units
/// (`get_unit`), never the Turret next to the target.
#[test]
fn count_match_ignores_the_turret() {
    let (g, mut st) = game(&["Trinkets"], &["Brogan"]);
    let (trinkets, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let turret = st.turret().unwrap();
    st.current_actor = Some(trinkets);

    // "The target is isolated": no other unit next to it (the `min` 1 removes itself).
    let isolated = Filter::CountMatch {
        sub_filters: vec![Filter::Range(goa2::engine::filters::RangeFilter {
            min: Some(1),
            max: Some(1),
            origin_hex_key: Some(Key::CmfOriginHex),
            ..Default::default()
        })],
        min_count: 0,
        max_count: Some(0),
        include_tokens: false,
    };
    let is_isolated = |st: &State| isolated.bind(&g, st).check(&g, st, Cand::Entity(brogan));
    st.place(turret, free_tile_at(&g, &st, brogan, 1));
    assert!(
        is_isolated(&st),
        "the adjacent Turret does not count as a unit"
    );
    st.remove(trinkets);
    st.place(trinkets, free_tile_at(&g, &st, brogan, 1));
    assert!(!is_isolated(&st), "an adjacent hero counts");
}

/// Ursafar, `CheckUnitOnBoardStep`: `True` with the key's unit on the board; without the key or
/// with the unit already removed, `None` (the key exists with `None`, as in Python).
#[test]
fn check_unit_on_board_tells_a_removed_unit_from_a_present_one() {
    let (g, mut st) = game(&["Ursafar"], &["Brogan"]);
    let brogan = st.hero_entity(1);
    let check = || Step::CheckUnitOnBoard {
        unit_key: Key::VictimId,
        output_key: Key::TargetNotRemoved,
    };
    run(&g, &mut st, vec![check()]);
    assert_eq!(st.ctx.get(Key::TargetNotRemoved), Some(&Val::None));
    st.ctx.set(Key::VictimId, Val::Entity(brogan));
    run(&g, &mut st, vec![check()]);
    assert_eq!(st.ctx.get(Key::TargetNotRemoved), Some(&Val::Bool(true)));
    st.remove(brogan);
    run(&g, &mut st, vec![check()]);
    assert_eq!(st.ctx.get(Key::TargetNotRemoved), Some(&Val::None));
}

/// Ursafar, Tear: `SpendAdditionalLifeCounterStep` takes the life from the victim's team (never below
/// 0) and warns with the target and the reason; with no lives, the team loses (the end event comes out of the step, and
/// `TriggerGameOverStep` repeats the event on closing). With no hero in the key, nothing happens.
#[test]
fn spend_additional_life_counter_takes_a_life_and_can_end_the_game() {
    use goa2::domain::board::Team;
    use goa2::domain::state::Phase;
    use goa2::domain::wire::{Events, event_json};
    let (g, mut st) = game(&["Ursafar"], &["Brogan"]);
    st.events = Events::on();
    st.phase = Phase::Resolution;
    let brogan = st.hero_entity(1);
    let spend = || Step::SpendAdditionalLifeCounter {
        victim_key: Key::TearVictim,
        amount: 1,
    };
    let lives = st.lives[Team::Blue.index()];
    run(&g, &mut st, vec![spend()]);
    assert_eq!(st.lives[Team::Blue.index()], lives, "no hero in the key");
    assert!(st.take_events().is_empty());
    st.ctx.set(Key::TearVictim, Val::Entity(brogan));
    run(&g, &mut st, vec![spend()]);
    assert_eq!(st.lives[Team::Blue.index()], lives - 1);
    let events = st.take_events();
    assert_eq!(events.len(), 1);
    let json = event_json(&g, &st, &events[0]);
    assert_eq!(json["event_type"], "LIFE_COUNTER_CHANGED");
    assert_eq!(json["target_id"], g.heroes[1].id.as_str());
    assert_eq!(json["metadata"]["team"], "BLUE");
    assert_eq!(json["metadata"]["change"], -1);
    assert_eq!(json["metadata"]["remaining"], lives - 1);
    assert_eq!(json["metadata"]["reason"], "additional_life_counter");
    assert_eq!(st.phase, Phase::Resolution);

    st.lives[Team::Blue.index()] = 1;
    run(&g, &mut st, vec![spend()]);
    assert_eq!(st.lives[Team::Blue.index()], 0);
    assert_eq!((st.phase, st.winner), (Phase::GameOver, Some(Team::Red)));
    let events: Vec<_> = st
        .take_events()
        .iter()
        .map(|e| event_json(&g, &st, e))
        .collect();
    let names: Vec<_> = events
        .iter()
        .map(|j| j["event_type"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["LIFE_COUNTER_CHANGED", "GAME_OVER", "GAME_OVER"]);
    assert_eq!(events[1]["metadata"]["reason"], "annihilation");
    assert_eq!(events[1]["metadata"]["winning_team"], "RED");
    assert_eq!(events[2]["metadata"]["condition"], "ANNIHILATION");
}

/// Ursafar, Unbound Fury: every resolved card of the hero counts as active at level 8 (and only theirs),
/// and a card with an active effect always counts (`Card.is_active`).
#[test]
fn unbound_fury_makes_every_resolved_card_active() {
    use goa2::data::CardState;
    use goa2::engine::rules::{card_is_active, has_unbound_fury};
    let (g, mut st) = game(&["Ursafar"], &["Brogan"]);
    let card = st.heroes[0].hand[0];
    let other = st.heroes[1].hand[0];
    st.cards[card as usize].state = CardState::Resolved;
    st.cards[other as usize].state = CardState::Resolved;
    assert!(!has_unbound_fury(&g, &st, 0) && !card_is_active(&g, &st, card));
    st.heroes[0].level = 8;
    assert!(has_unbound_fury(&g, &st, 0));
    assert!(card_is_active(&g, &st, card), "resolved, at level 8");
    assert!(!card_is_active(&g, &st, other), "another hero's card");
    st.cards[card as usize].state = CardState::Hand;
    assert!(!card_is_active(&g, &st, card), "only resolved");
    st.heroes[0].level = 7;
    st.cards[card as usize].state = CardState::Resolved;
    st.heroes[1].level = 8;
    assert!(
        !has_unbound_fury(&g, &st, 1),
        "Brogan's ultimate is not Ursafar's"
    );
    assert!(!card_is_active(&g, &st, card));
    // The upgrade request carries the whole card (`Card.model_dump`): the field follows the count.
    let flag = |st: &State, c| {
        goa2::domain::wire::card_json(&g, st, c)["enraged_active_override"]
            .as_bool()
            .unwrap()
    };
    assert!(!flag(&st, card));
    st.heroes[0].level = 8;
    assert!(flag(&st, card));
    assert!(!flag(&st, other), "another hero's card");
    st.heroes[0].level = 7;
    // Active effect of the card itself.
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: None,
        affects: AffectsFilter::SelfOnly,
    };
    let mut effect = ActiveEffect::new(EffectType::Enraged, scope, DurationType::ThisRound);
    effect.source_card = Some(card);
    effect.is_active = true;
    create_effect(&g, &mut st, effect).unwrap();
    assert!(card_is_active(&g, &st, card));
}

/// The rune answer the player gives to the pending request.
fn answer_rune(g: &Game, st: &mut State, rune: goa2::data::Rune) {
    submit_input(st, Sel::Rune(rune)).unwrap();
    process_stack(g, st);
}

/// `PlaceRunesStep` (Snorri, Inscribe the Runes): 3 questions, the fourth rune is left over and is placed
/// alone; only at the end is the hero's `rune_slots` swapped, and `RUNES_PLACED` comes out with the 4 slots.
#[test]
fn place_runes_asks_three_and_places_the_last_one() {
    use goa2::data::Rune;
    use goa2::domain::wire::{Events, event_json};
    use goa2::engine::Player;
    let (g, mut st) = game(&["Snorri"], &["Brogan"]);
    st.events = Events::on();
    assert_eq!(st.heroes[0].rune_slots, None);
    run(
        &g,
        &mut st,
        vec![Step::PlaceRunes {
            hero: 0,
            placed: [None; 4],
        }],
    );
    let asked = |st: &State| st.request.clone().unwrap();
    let request = asked(&st);
    assert_eq!(request.kind, ReqKind::SelectOption);
    assert_eq!(request.player, Player::Hero(0));
    let all: Vec<Sel> = [Rune::Axe, Rune::Bird, Rune::Anvil, Rune::Horn]
        .map(Sel::Rune)
        .into();
    assert_eq!(request.options, all);
    answer_rune(&g, &mut st, Rune::Anvil);
    assert_eq!(
        asked(&st).options,
        [Rune::Axe, Rune::Bird, Rune::Horn].map(Sel::Rune).to_vec()
    );
    assert_eq!(st.heroes[0].rune_slots, None, "only at the end");
    // The answer's text (the rune's name) becomes the rune.
    let text = serde_json::json!("bird");
    let parsed = goa2::engine::session::selection_from_json(&g, &st, 0, &text);
    assert_eq!(parsed, Some(Sel::Rune(Rune::Bird)));
    answer_rune(&g, &mut st, Rune::Horn);
    assert_eq!(
        asked(&st).options,
        [Rune::Axe, Rune::Bird].map(Sel::Rune).to_vec()
    );
    answer_rune(&g, &mut st, Rune::Axe);
    assert!(st.request.is_none(), "the last rune goes alone");
    let slots = [Rune::Anvil, Rune::Horn, Rune::Axe, Rune::Bird];
    assert_eq!(st.heroes[0].rune_slots, Some(slots));
    let events = st.take_events();
    assert_eq!(events.len(), 1);
    let json = event_json(&g, &st, &events[0]);
    assert_eq!(json["event_type"], "RUNES_PLACED");
    assert_eq!(
        json["metadata"]["rune_slots"],
        serde_json::json!({"1": "anvil", "2": "horn", "3": "axe", "4": "bird"})
    );
}

/// `ChooseRuneStep`: a single option is chosen without asking; with several whoever acts chooses (and a
/// rune that is not an option asks again); `matches_key` is `True` only if the rune meets the
/// condition (otherwise `None`) and `color_key` stores the chosen rune's color.
#[test]
fn choose_rune_asks_the_actor_and_records_matching_and_color() {
    use goa2::data::{Color, Rune};
    use goa2::engine::Player;
    use goa2::engine::steps::runes::ChooseRune;
    let (g, mut st) = game(&["Snorri"], &["Brogan"]);
    let choose = |options: Vec<Rune>| {
        Step::ChooseRune(Box::new(ChooseRune {
            matching: vec![Rune::Axe],
            matches_key: Some(Key::SnorriOathRuneMatches),
            colors: vec![(Rune::Axe, Color::Silver), (Rune::Horn, Color::Green)],
            color_key: Some(Key::RbDiscardColor),
            ..ChooseRune::new(Key::SnorriOathRune, options, "Choose one active rune")
        }))
    };
    run(&g, &mut st, vec![choose(vec![Rune::Horn])]);
    assert!(st.request.is_none(), "a single option");
    assert_eq!(
        st.ctx.get(Key::SnorriOathRune),
        Some(&Val::Rune(Rune::Horn))
    );
    assert_eq!(st.ctx.get(Key::SnorriOathRuneMatches), Some(&Val::None));
    assert_eq!(
        st.ctx.get(Key::RbDiscardColor),
        Some(&Val::Color(Color::Green))
    );

    run(&g, &mut st, vec![choose(vec![Rune::Horn, Rune::Axe])]);
    let request = st.request.clone().unwrap();
    assert_eq!(request.kind, ReqKind::SelectOption);
    assert_eq!(request.player, Player::Hero(0));
    assert_eq!(
        request.options,
        [Rune::Horn, Rune::Axe].map(Sel::Rune).to_vec()
    );
    answer_rune(&g, &mut st, Rune::Anvil);
    assert!(st.request.is_some(), "Anvil is not an option");
    answer_rune(&g, &mut st, Rune::Axe);
    assert!(st.request.is_none());
    assert_eq!(st.ctx.get(Key::SnorriOathRune), Some(&Val::Rune(Rune::Axe)));
    assert_eq!(
        st.ctx.get(Key::SnorriOathRuneMatches),
        Some(&Val::Bool(true))
    );
    assert_eq!(
        st.ctx.get(Key::RbDiscardColor),
        Some(&Val::Color(Color::Silver))
    );
}

/// `SnapshotAdjacentHeroesStep` and `ContextIdsFilter`: the ENEMY heroes next to the target, from the
/// moment the step runs; the filter lets through only whoever is in the stored list.
#[test]
fn snapshot_adjacent_heroes_feeds_the_context_ids_filter() {
    let (g, mut st) = game(&["Snorri"], &["Brogan", "Rowenna"]);
    let (me, brogan, rowenna) = (st.hero_entity(0), st.hero_entity(1), st.hero_entity(2));
    put_next_to(&g, &mut st, me, brogan);
    put_next_to(&g, &mut st, rowenna, brogan);
    st.ctx.set(Key::TargetId, Val::Entity(brogan));
    let snapshot = || Step::SnapshotAdjacentHeroes {
        target_key: Key::TargetId,
        output_key: Key::RcAdjacent,
    };
    run(&g, &mut st, vec![snapshot()]);
    assert_eq!(
        st.ctx.get(Key::RcAdjacent),
        Some(&Val::List(vec![Val::Entity(rowenna)])),
        "the ally and the target itself are left out"
    );
    // Whoever moves away afterwards stays in the list; the choice only offers whoever is in it.
    let far = free_tile_at(&g, &st, brogan, 4);
    st.place(rowenna, far);
    let pick = SelectStep::unit(
        "Select",
        Key::RcDiscardVictim,
        vec![Filter::ContextIds {
            ids_key: Key::RcAdjacent,
        }],
    );
    run(&g, &mut st, vec![Step::Select(Box::new(pick))]);
    let request = st.request.clone().unwrap();
    assert_eq!(request.options, vec![Sel::Entity(rowenna)]);
    // With no target on the board, the list is empty.
    st.request = None;
    st.stack.clear();
    st.ctx.set(Key::TargetId, Val::None);
    run(&g, &mut st, vec![snapshot()]);
    assert_eq!(st.ctx.get(Key::RcAdjacent), Some(&Val::List(Vec::new())));
}

/// `RetrieveAllDiscardedStep` (Ancestral, rune Anvil): the whole discard pile of the key's hero goes back to the
/// hand, one card at a time, with `CARD_RETRIEVED` per card.
#[test]
fn retrieve_all_discarded_returns_the_whole_pile() {
    use goa2::data::CardState;
    use goa2::domain::wire::Events;
    let (g, mut st) = game(&["Snorri"], &["Brogan"]);
    st.events = Events::on();
    let me = st.hero_entity(0);
    let (a, b) = (st.heroes[0].hand[0], st.heroes[0].hand[1]);
    st.heroes[0].hand.drain(0..2);
    st.heroes[0].discard = vec![a, b];
    for c in [a, b] {
        st.cards[c as usize].state = CardState::Discard;
    }
    let before = st.heroes[0].hand.len();
    st.ctx.set(Key::AbHero, Val::Entity(me));
    let all = || Step::RetrieveAllDiscarded {
        hero_key: Key::AbHero,
    };
    run(&g, &mut st, vec![all()]);
    assert!(st.heroes[0].discard.is_empty());
    assert_eq!(st.heroes[0].hand.len(), before + 2);
    assert!(st.heroes[0].hand.contains(&a) && st.heroes[0].hand.contains(&b));
    assert_eq!(st.cards[a as usize].state, CardState::Hand);
    assert_eq!(st.take_events().len(), 2);
    // With no hero in the key, nothing happens.
    st.ctx.set(Key::AbHero, Val::None);
    run(&g, &mut st, vec![all()]);
    assert_eq!(st.heroes[0].hand.len(), before + 2);
}

/// `SwapItemCardStep` (Ancestral Grace, rune Bird): the item card and the new one (same level and color,
/// outside ITEM) swap place; the item passes from one attribute to the other (the old one's entry stays,
/// at zero) and `ITEM_GAINED` comes out for the new one. A swap that does not match does nothing.
#[test]
fn swap_item_card_moves_the_item_and_keeps_the_zero_entry() {
    use goa2::data::CardState;
    use goa2::domain::wire::{Events, event_json};
    let (g, mut st) = game(&["Snorri"], &["Brogan"]);
    st.events = Events::on();
    let me = st.hero_entity(0);
    let card = |id: &str| g.card_by_id(id).unwrap();
    // Red level II: Runecaster (defense item) and Runic Hammer (initiative item);
    // the Runetrap is green level II.
    let (item, target, other_color) = (card("runecaster"), card("runic_hammer"), card("runetrap"));
    for c in [item, target, other_color] {
        st.heroes[0].hand.retain(|x| *x != c);
    }
    st.heroes[0].hand.push(target);
    st.heroes[0].hand.push(other_color);
    st.cards[item as usize].state = CardState::Item;
    st.cards[target as usize].state = CardState::Hand;
    st.cards[other_color as usize].state = CardState::Hand;
    st.heroes[0].items = vec![(Stat::Defense, 1)];
    st.ctx.set(Key::AbHero, Val::Entity(me));
    st.ctx.set(Key::AbItemCard, Val::Card(item));
    let swap = || Step::SwapItemCard {
        hero_key: Key::AbHero,
        item_card_key: Key::AbItemCard,
        target_card_key: Key::AbItemTarget,
    };
    // Different color: nothing happens.
    st.ctx.set(Key::AbItemTarget, Val::Card(other_color));
    run(&g, &mut st, vec![swap()]);
    assert_eq!(st.cards[item as usize].state, CardState::Item);
    assert!(st.take_events().is_empty());

    st.ctx.set(Key::AbItemTarget, Val::Card(target));
    run(&g, &mut st, vec![swap()]);
    assert_eq!(st.cards[target as usize].state, CardState::Item);
    assert_eq!(st.cards[item as usize].state, CardState::Hand);
    assert!(st.heroes[0].hand.contains(&item) && !st.heroes[0].hand.contains(&target));
    assert_eq!(
        st.heroes[0].items,
        vec![(Stat::Defense, 0), (Stat::Initiative, 1)]
    );
    let events = st.take_events();
    assert_eq!(events.len(), 1);
    let json = event_json(&g, &st, &events[0]);
    assert_eq!(json["event_type"], "ITEM_GAINED");
    assert_eq!(json["metadata"]["stat_type"], "INITIATIVE");
    // Repeat: the target is already an item.
    run(&g, &mut st, vec![swap()]);
    assert_eq!(st.heroes[0].items.len(), 2);
    assert!(st.take_events().is_empty());
}

/// A mine of `owner` (hero index) on tile `tile`: the first of the supply of that type.
fn put_mine(st: &mut State, blast: bool, owner: u8, tile: u16) -> EntityId {
    use goa2::domain::state::TokenType;
    let kind = if blast {
        TokenType::MineBlast
    } else {
        TokenType::MineDud
    };
    let mine = st.token_pool[kind as usize]
        .iter()
        .copied()
        .find(|m| st.pos[*m as usize].is_none())
        .unwrap();
    st.place(mine, tile);
    std::sync::Arc::make_mut(&mut st.entities)[mine as usize].owner = Some(owner);
    mine
}

/// `MoveUnitStep` with enemy mines (`steps/movement.py`): on a single path, the mine is fired
/// and leaves the board; with another path available, the actor chooses (`MinePathChoiceStep`) between passing
/// through the mine or detouring; the team's own mine does not fire.
#[test]
fn enemy_mines_trigger_on_the_path_and_the_actor_chooses_between_paths() {
    let walk = |range: i32, mine_owner: u8, pick: Option<i64>| {
        let (g, mut st) = game(&["Wasp"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let line = free_line(&g, &st, 3);
        st.place(me, line[0]);
        st.place(brogan, g.board.py_order[0]);
        let mine = put_mine(&mut st, false, mine_owner, line[1]);
        st.ctx
            .set(Key::TargetHex, Val::Hex(g.board.tile(line[2]).hex));
        run(
            &g,
            &mut st,
            vec![Step::MoveUnit(goa2::engine::steps::movement::MoveUnit {
                range,
                ..Default::default()
            })],
        );
        let asked = st.request.as_ref().map(|r| (r.kind, r.options.len()));
        if let Some(i) = pick {
            submit_input(&mut st, Sel::Int(i)).unwrap();
            process_stack(&g, &mut st);
        }
        let on_board = st.pos[mine as usize].is_some();
        (asked, st.pos[me as usize] == Some(line[2]), on_board)
    };
    // A single path (distance 2 in a straight line): the enemy mine fires and leaves.
    assert_eq!(walk(2, 1, None), (None, true, false));
    // The mine of whoever walks does not fire.
    assert_eq!(walk(2, 0, None), (None, true, true));
    // With room to detour, the actor chooses: one option passes through the mine, the other does not.
    let (asked, ..) = walk(4, 1, None);
    assert_eq!(asked, Some((ReqKind::SelectOption, 2)));
    let outcomes: Vec<bool> = (0..2).map(|i| walk(4, 1, Some(i)).2).collect();
    assert!(outcomes.contains(&true) && outcomes.contains(&false));
}

/// `PushUnitStep` with mines: the pushed hero fires the enemy mines in the middle of the path; those
/// at the end are out of it (the push stops before and counts as a collision).
#[test]
fn push_triggers_mines_in_the_middle_and_stops_before_the_ones_at_the_end() {
    let push = |mine_at: usize| {
        let (g, mut st) = game(&["Wasp"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let line = free_line(&g, &st, 5);
        st.place(me, line[0]);
        st.place(brogan, line[1]);
        let mine = put_mine(&mut st, false, 0, line[mine_at]);
        st.ctx.set(Key::VictimId, Val::Entity(brogan));
        run(
            &g,
            &mut st,
            vec![Step::PushUnit {
                target_key: Key::VictimId,
                distance_key: None,
                distance: 3,
                collision_key: Some(Key::PushCollision),
                source_key: None,
                ignore_obstacles: false,
            }],
        );
        let at = line
            .iter()
            .position(|t| st.pos[brogan as usize] == Some(*t));
        (
            at,
            st.ctx.get(Key::PushCollision).cloned(),
            st.pos[mine as usize].is_none(),
        )
    };
    assert_eq!(push(2), (Some(4), Some(Val::Bool(false)), true));
    assert_eq!(push(4), (Some(3), Some(Val::Bool(true)), false));
}

/// `DirectionalMoveUnitsStep` (Cold Snap, Snowstorm, Blizzard): enemies in the radius walk one tile
/// in the direction, all at once (whoever moves does not block whoever comes behind); whoever cannot move
/// keeps blocking and takes along whoever is in front of them.
#[test]
fn directional_move_units_shifts_the_enemies_together_and_blockers_hold() {
    let shift = |blocker: bool| {
        let (g, mut st) = game(&["Wasp"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        // An enemy minion that is not heavy (the heavy one with support is immune).
        let minion = st.minions[1]
            .iter()
            .copied()
            .find(|m| {
                matches!(
                    st.entities[*m as usize].kind,
                    EntityKind::Minion {
                        kind: MinionType::Melee,
                        ..
                    }
                )
            })
            .unwrap();
        assert_ne!(st.team_of(&g, minion), st.team_of(&g, me));
        let line = free_line(&g, &st, 5);
        let hex = |t: u16| g.board.tile(t).hex;
        let dir = hex(line[1]).direction_to(hex(line[2])).unwrap();
        st.place(me, if blocker { line[3] } else { line[0] });
        st.place(brogan, line[1]);
        st.place(minion, line[2]);
        st.ctx.set(Key::ColdSnapDirection, Val::Int(dir as i64));
        run(
            &g,
            &mut st,
            vec![Step::DirectionalMoveUnits {
                direction_key: Key::ColdSnapDirection,
                radius: 9,
            }],
        );
        let at = |e| line.iter().position(|t| st.pos[e as usize] == Some(*t));
        (at(brogan), at(minion))
    };
    // Both walk one tile in the direction, even with one in front of the other.
    assert_eq!(shift(false), (Some(2), Some(3)));
    // With an ally of whoever acts standing at the destination of the front one, neither walks.
    assert_eq!(shift(true), (Some(1), Some(2)));
}

/// Tali's Totem (`MINION_PROTECTION` with `sacrifice_origin_token`): the allied minion next to
/// it defeated does not leave the board, and the token leaves in its place (with the effect it carries).
#[test]
fn totem_sacrifices_itself_instead_of_the_defeated_minion() {
    use goa2::domain::state::TokenType;
    let (g, mut st) = game(&["Wasp"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 3);
    let (minion, totem) = (
        st.minions[0][0],
        st.token_pool[TokenType::Totem as usize][0],
    );
    st.place(me, line[0]);
    st.place(totem, line[1]);
    st.place(minion, line[2]);
    let protection = ActiveEffect {
        source: me,
        is_active: true,
        token: Some(totem),
        sacrifice_origin_token: true,
        ..ActiveEffect::new(
            EffectType::MinionProtection,
            EffectScope {
                shape: Shape::Adjacent,
                range: 0,
                origin: Some(totem),
                affects: AffectsFilter::FriendlyUnits,
            },
            DurationType::Passive,
        )
    };
    create_effect(&g, &mut st, protection);
    assert_eq!(st.active_effects.len(), 1);
    run(&g, &mut st, vec![Step::defeat(minion, Some(brogan))]);
    assert!(st.pos[minion as usize].is_some(), "the minion stays");
    assert!(st.pos[totem as usize].is_none(), "the Totem leaves");
    assert!(st.active_effects.is_empty(), "and takes the effect");
    // Without the Totem, the defeat applies.
    run(&g, &mut st, vec![Step::defeat(minion, Some(brogan))]);
    assert!(st.pos[minion as usize].is_none());
}

/// Hanu, Journey line: the swapped enemy hero becomes immune to everyone (their allies too) this
/// turn; Hanu does not; and at the end of the turn the swap back happens without looking at immunity.
#[test]
fn hanu_journey_immunizes_the_swapped_hero_and_swaps_back_at_end_of_turn() {
    let (g, mut st) = game(&["Hanu"], &["Brogan"]);
    let (hanu, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let journey = g.card_by_id("unexpected_journey").unwrap();
    // The turn's card, being resolved (an effect is not born for a card that is in the hand).
    st.heroes[0].hand.retain(|c| *c != journey);
    st.heroes[0].current = Some(journey);
    st.cards[journey as usize].set_state(goa2::data::CardState::Unresolved);
    let (hanu_at, brogan_at) = (st.pos[hanu as usize], st.pos[brogan as usize]);
    st.ctx.set(Key::JourneyEnemy, Val::Entity(brogan));
    run(
        &g,
        &mut st,
        vec![
            Step::SwapUnits {
                unit_a: UnitRef::Id(hanu),
                unit_b: UnitRef::Key(Key::JourneyEnemy),
            },
            Step::ScheduleJourneyReturn {
                enemy_key: Key::JourneyEnemy,
                move_after: false,
                card: journey,
            },
        ],
    );
    assert_eq!(
        (st.pos[hanu as usize], st.pos[brogan as usize]),
        (brogan_at, hanu_at)
    );
    // The immune one is whoever was displaced (`subject_id`), not whoever created the effect.
    assert!(is_immune_to_actor(&g, &st, brogan, Some(hanu)));
    assert!(!is_immune_to_actor(&g, &st, hanu, Some(brogan)));
    assert_eq!(st.active_effects.len(), 2);
    assert_eq!(st.active_effects[0].protected_unit(), brogan);
    assert_eq!(st.active_effects[0].source, hanu);

    // End of turn: the swap back runs and the turn's effects leave.
    goa2::engine::phases::end_turn(&g, &mut st);
    process_stack(&g, &mut st);
    assert_eq!(
        (st.pos[hanu as usize], st.pos[brogan as usize]),
        (hanu_at, brogan_at)
    );
    assert!(st.active_effects.is_empty());
}

/// Hanu, Hurry Up!: the printed initiative of the not yet resolved card becomes 11 (items and other
/// bonuses keep adding) until the card changes state; going back to UNRESOLVED does not bring it back.
#[test]
fn hanu_hurry_up_overrides_the_printed_initiative_until_the_card_changes_state() {
    use goa2::data::CardState;
    let (g, mut st) = game(&["Hanu"], &["Brogan"]);
    let (hanu, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let card = st.heroes[1].hand[0];
    st.heroes[1].hand.retain(|c| *c != card);
    st.heroes[1].current = Some(card);
    st.cards[card as usize].set_state(CardState::Unresolved);
    st.cards[card as usize].facedown = false;
    let printed = g.cards[card as usize].initiative as i32;
    let initiative = |st: &State| goa2::engine::rules::current_initiative(&g, st, card);
    assert_eq!(initiative(&st), printed);

    st.current_actor = Some(hanu);
    st.ctx.set(Key::HurryTarget, Val::Entity(brogan));
    let set = || Step::SetCardInitiative {
        hero_key: Key::HurryTarget,
        value: 11,
    };
    run(&g, &mut st, vec![set()]);
    assert_eq!(initiative(&st), 11);

    // Resolving the card erases the override; the state goes back to the printed one.
    st.cards[card as usize].set_state(CardState::Resolved);
    assert_eq!(initiative(&st), printed);
    st.cards[card as usize].set_state(CardState::Unresolved);
    assert_eq!(
        initiative(&st),
        printed,
        "the override does not come back by itself"
    );

    // A card that is not UNRESOLVED does not receive the override.
    st.cards[card as usize].set_state(CardState::Resolved);
    run(&g, &mut st, vec![set()]);
    assert_eq!(st.cards[card as usize].initiative_override, 0);
}

/// Hanu, The Ultimate Trick: with the ultimate (level 8), Hurry Up! creates a CONTROL_NEXT_ACTION and,
/// while the target resolves the marked card, their request goes to Hanu (`controlled_hero_id`).
#[test]
fn hanu_ultimate_remaps_the_requests_of_the_controlled_hero() {
    use goa2::data::CardState;
    let (g, mut st) = game(&["Hanu"], &["Brogan"]);
    let (hanu, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let card = st.heroes[1].hand[0];
    st.heroes[1].hand.retain(|c| *c != card);
    st.heroes[1].current = Some(card);
    st.cards[card as usize].set_state(CardState::Unresolved);
    st.current_actor = Some(hanu);
    st.ctx.set(Key::HurryTarget, Val::Entity(brogan));
    let control = || Step::ScheduleActionControl {
        hero_key: Key::HurryTarget,
    };

    // Without level 8, nothing happens.
    run(&g, &mut st, vec![control()]);
    assert!(st.active_effects.is_empty());
    st.heroes[0].level = 8;
    run(&g, &mut st, vec![control()]);
    assert_eq!(st.active_effects.len(), 1);
    assert_eq!(st.active_effects[0].controlled_card, Some(card));

    // The target asks for something on their own turn: whoever answers is Hanu.
    st.current_actor = Some(brogan);
    st.resolution_owner = Some(1);
    let pick = || Step::Select(Box::new(SelectStep::unit("Pick", Key::VictimId, vec![])));
    run(&g, &mut st, vec![pick()]);
    let request = st.request.clone().expect("open request");
    assert_eq!(request.player, goa2::engine::Player::Hero(0));
    assert_eq!(request.controlled, Some(1));

    // On a turn that is not theirs (the defense that another makes them play), they answer by themselves.
    st.request = None;
    st.stack.clear();
    st.resolution_owner = Some(0);
    run(&g, &mut st, vec![pick()]);
    let request = st.request.clone().expect("open request");
    assert_eq!(request.player, goa2::engine::Player::Hero(1));
    assert_eq!(request.controlled, None);
}

/// Emmitt, Alternative Timelines (level 8): plays two cards per turn. The second is confirmed
/// after the first (their planning stays open until they close it), the undo gives back the
/// second first, and after the reveal they return one of the two to the hand before any hero
/// acts.
#[test]
fn emmitt_ultimate_plans_two_cards_and_retrieves_one_after_the_reveal() {
    use goa2::domain::state::Phase;
    use goa2::engine::phases::{
        commit_card, finish_planning, planning_open_for_second_card, uncommit_card,
    };
    use goa2::error::InputError;
    let (g, mut st) = game(&["Emmitt"], &["Brogan"]);
    let (first, second, third) = (
        st.heroes[0].hand[0],
        st.heroes[0].hand[1],
        st.heroes[0].hand[2],
    );

    // Without the ultimate, the second card is refused.
    commit_card(&g, &mut st, 0, first).unwrap();
    assert!(!planning_open_for_second_card(&g, &st, 0));
    assert_eq!(
        commit_card(&g, &mut st, 0, second),
        Err(InputError::AlreadyCommitted(0))
    );
    uncommit_card(&mut st, 0).unwrap();

    // With it, their planning stays open after the first.
    st.heroes[0].level = 8;
    assert_eq!(
        finish_planning(&g, &mut st, 0),
        Err(InputError::FinishBeforeCommit(0))
    );
    commit_card(&g, &mut st, 0, first).unwrap();
    assert!(planning_open_for_second_card(&g, &st, 0));
    commit_card(&g, &mut st, 0, second).unwrap();
    assert!(!planning_open_for_second_card(&g, &st, 0));
    assert_eq!(
        commit_card(&g, &mut st, 0, third),
        Err(InputError::AlreadyCommittedTwo(0))
    );

    // Undo: the second goes back first, the first becomes the current one again; the "done"
    // falls with the undo.
    assert_eq!(uncommit_card(&mut st, 0), Ok(second));
    assert_eq!(st.heroes[0].current, Some(first));
    assert!(planning_open_for_second_card(&g, &st, 0));
    finish_planning(&g, &mut st, 0).unwrap();
    assert!(!planning_open_for_second_card(&g, &st, 0));
    assert_eq!(
        commit_card(&g, &mut st, 0, second),
        Err(InputError::AlreadyFinishedPlanning(0))
    );
    assert_eq!(uncommit_card(&mut st, 0), Ok(first));
    assert!(!st.heroes[0].planning_done);
    assert!(st.pending_inputs.is_empty());

    // Both again; the last hero to confirm reveals everything.
    commit_card(&g, &mut st, 0, first).unwrap();
    commit_card(&g, &mut st, 0, second).unwrap();
    assert_eq!(st.phase, Phase::Planning);
    let brogan_card = st.heroes[1].hand[0];
    commit_card(&g, &mut st, 1, brogan_card).unwrap();
    process_stack(&g, &mut st);
    assert_eq!(st.phase, Phase::Resolution);
    assert_eq!(st.heroes[0].extra, Some(second));
    let request = st.request.clone().expect("Emmitt returns a card");
    assert_eq!(request.kind, ReqKind::SelectCard);
    assert_eq!(request.player, goa2::engine::Player::Hero(0));
    assert_eq!(request.options, [Sel::Card(first), Sel::Card(second)]);

    // The returned card goes back to the hand and the other stays as the current one.
    submit_input(&mut st, Sel::Card(second)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.heroes[0].hand.contains(&second));
    assert_eq!(st.heroes[0].extra, None);
    assert_eq!(st.heroes[0].current, Some(first));
}

/// Emmitt, Reverse Time: the initiative inversion only applies on the turn after the card's and in the same
/// round.
#[test]
fn emmitt_reverse_time_only_reverses_the_next_turn_of_the_same_round() {
    use goa2::engine::phases::initiative_is_reversed;
    let (g, mut st) = game(&["Emmitt"], &["Brogan"]);
    st.round = 2;
    st.turn = 2;
    let reverse = ActiveEffect {
        is_active: true,
        ..ActiveEffect::new(
            EffectType::ReversedInitiative,
            EffectScope {
                shape: Shape::Global,
                range: 0,
                origin: None,
                affects: AffectsFilter::AllUnits,
            },
            DurationType::NextTurn,
        )
    };
    create_effect(&g, &mut st, reverse);
    assert!(!initiative_is_reversed(&st), "on the card's turn, not yet");
    st.turn = 3;
    assert!(initiative_is_reversed(&st));
    st.turn = 4;
    assert!(!initiative_is_reversed(&st), "lasts only one turn");
    st.turn = 3;
    st.round = 3;
    assert!(
        !initiative_is_reversed(&st),
        "does not carry from one round to the next"
    );
}

/// Emmitt, the turn-change snapshot: `RemainedInPlace` and `HasTurnStartPosition` read
/// `last_turn_positions`, and `ResolveTurnStartHex` only returns the tile if it is free.
#[test]
fn emmitt_turn_start_filters_read_the_snapshot_and_the_hex_must_be_free() {
    let (g, mut st) = game(&["Emmitt"], &["Brogan"]);
    let (emmitt, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let check = |st: &State, f: Filter, e: EntityId| f.bind(&g, st).check(&g, st, Cand::Entity(e));

    // Without a snapshot, nobody has a turn-start tile.
    st.last_turn_positions = std::sync::Arc::new([]);
    assert!(!check(&st, Filter::HasTurnStartPosition, brogan));
    assert!(!check(&st, Filter::RemainedInPlace, brogan));

    st.last_turn_positions = st.pos.clone();
    assert!(check(&st, Filter::HasTurnStartPosition, brogan));
    assert!(check(&st, Filter::RemainedInPlace, brogan));

    // Left the tile (the other hero is the one occupying their tile now): lost "stayed in place", but
    // still has the turn-start tile, which is now occupied.
    let (emmitt_at, brogan_at) = (st.pos[emmitt as usize], st.pos[brogan as usize]);
    st.remove(brogan);
    st.remove(emmitt);
    st.place(brogan, emmitt_at.unwrap());
    st.place(emmitt, brogan_at.unwrap());
    assert!(!check(&st, Filter::RemainedInPlace, brogan));
    assert!(check(&st, Filter::HasTurnStartPosition, brogan));

    // Emmitt's turn-start tile is occupied by Brogan: the step fails (and aborts the action
    // if mandatory); with the tile free, it publishes the tile.
    st.ctx.set(Key::BttfTarget, Val::Entity(emmitt));
    let resolve = || Step::ResolveTurnStartHex {
        unit_key: Key::BttfTarget,
        output_key: Key::BttfTargetHex,
    };
    run(&g, &mut st, vec![resolve()]);
    assert!(st.ctx.get(Key::BttfTargetHex).is_none());
    st.remove(brogan);
    run(&g, &mut st, vec![resolve()]);
    let Some(Val::Hex(h)) = st.ctx.get(Key::BttfTargetHex) else {
        panic!("the free tile should come out");
    };
    assert_eq!(g.board.tile_at(*h), emmitt_at);
}

/// NebKher, the topology: the split separates the two sides and lets the line through; the isolation is
/// one-way (whoever cast reaches everyone, the line reaches whoever cast, the others do not).
#[test]
fn nebkher_topology_split_and_isolation_are_directional() {
    use goa2::domain::board::Hex;
    use goa2::engine::active::Axis;
    use goa2::engine::topology::{INF, are_connected, distance};

    let (g, mut st) = game(&["NebKher"], &["Brogan"]);
    let me = st.hero_entity(0);
    let at = |q, r| Hex { q, r };
    let effect = |effect_type: EffectType, value: i8, isolated: Option<Hex>| {
        let scope = EffectScope {
            shape: Shape::Global,
            range: 0,
            origin: Some(me),
            affects: AffectsFilter::AllUnits,
        };
        ActiveEffect {
            source: me,
            is_active: true,
            split_axis: Some(Axis::Q),
            split_value: value,
            isolated_hex: isolated,
            ..ActiveEffect::new(effect_type, scope, DurationType::ThisTurn)
        }
    };

    // Without an effect, everything is visible.
    assert!(are_connected(&g, &st, at(-3, 0), at(2, 0), &[]));

    // Split by the line q = 0: the two sides do not reach each other (in both directions), the line reaches
    // both, and the distance between sides is Python's infinity.
    create_effect(&g, &mut st, effect(EffectType::TopologySplit, 0, None));
    assert!(!are_connected(&g, &st, at(-3, 0), at(2, 0), &[]));
    assert!(!are_connected(&g, &st, at(2, 0), at(-3, 0), &[]));
    assert!(are_connected(&g, &st, at(-3, 0), at(-1, 4), &[]));
    assert!(are_connected(&g, &st, at(0, 1), at(2, 0), &[]));
    assert!(are_connected(&g, &st, at(-3, 0), at(0, -2), &[]));
    assert_eq!(distance(&g, &st, at(-3, 0), at(2, 0), &[]), INF);
    assert_eq!(distance(&g, &st, at(-3, 0), at(0, 0), &[]), 3);

    // Isolation of whoever is at `home`, with the line right beside them: whoever cast ignores the
    // effect.
    st.active_effects.clear();
    goa2::engine::active::sync_topology(&mut st);
    let home = g.board.tile(st.pos[me as usize].unwrap()).hex;
    let value = home.q + 1;
    create_effect(
        &g,
        &mut st,
        effect(EffectType::TopologyIsolation, value, Some(home)),
    );
    assert!(are_connected(&g, &st, home, at(value + 2, 0), &[]));
    // Nobody reaches whoever cast: neither from the other side nor from the same side as them (the tile is the island)...
    assert!(!are_connected(&g, &st, at(value + 2, 0), home, &[]));
    assert!(!are_connected(&g, &st, at(home.q - 1, home.r), home, &[]));
    // ...only the split line reaches.
    assert!(are_connected(&g, &st, at(value, 0), home, &[]));
    // And the split still holds between the other tiles.
    assert!(!are_connected(
        &g,
        &st,
        at(value + 2, 0),
        at(home.q - 2, 0),
        &[]
    ));
}

/// NebKher, Illusionary Force and Army: while whoever created the effect acts, every Illusion token
/// counts as a friendly melee minion; for another acting, or without the effect, it does not.
#[test]
fn nebkher_illusion_counts_as_a_friendly_minion_only_for_the_effect_owner() {
    use goa2::domain::state::TokenType;
    use goa2::engine::filters::UnitKind;

    let (g, mut st) = game(&["NebKher"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let token = (0..st.entities.len())
        .find(|&e| matches!(st.entities[e].kind, EntityKind::Token(TokenType::Illusion)))
        .unwrap() as EntityId;
    put_next_to(&g, &mut st, token, me);
    let is_friendly_minion = |st: &State| {
        [Filter::UnitType(UnitKind::Minion), Filter::friendly()]
            .into_iter()
            .all(|f| f.bind(&g, st).check(&g, st, Cand::Entity(token)))
    };
    assert!(
        !is_friendly_minion(&st),
        "without the effect it is just a token"
    );

    let scope = EffectScope {
        shape: Shape::Global,
        range: 0,
        origin: Some(me),
        affects: AffectsFilter::AllUnits,
    };
    let illusion = ActiveEffect {
        source: me,
        is_active: true,
        ..ActiveEffect::new(
            EffectType::IllusionMinionEquivalence,
            scope,
            DurationType::ThisRound,
        )
    };
    create_effect(&g, &mut st, illusion);
    assert!(is_friendly_minion(&st), "whoever created the effect acts");
    st.current_actor = Some(brogan);
    assert!(
        !is_friendly_minion(&st),
        "the other hero acts: it is just a token"
    );
}

/// NebKher, Mind Grip: whoever copies the card is `build_steps`'s `hero`, and the ultimate's passive
/// only applies if their ultimate is the card's (`ultimate_card.id`), not any ultimate. The large-scale
/// hunt found Mortimer: NebKher at level 8 copied `crowd_surf` with 5 laps instead of 3.
#[test]
fn copied_card_checks_the_performers_ultimate_by_id() {
    let (g, mut st) = game(&["Mortimer", "Ignatia"], &["NebKher"]);
    for h in 0..3 {
        st.heroes[h].level = 8;
    }
    let steps = |performer: u8, owner: usize, id: &str| {
        let card = card_by_effect(&g, owner, id);
        goa2::effects::get_steps(&g, &st, performer, card).len()
    };
    // Mortimer, Master of Puppets: the owner gets the 5 laps; NebKher (different ultimate) does not.
    assert!(steps(0, 0, "crowd_surf") > steps(2, 0, "crowd_surf"));
    // Ignatia, Chaos Incarnate: the owner gets the repeat; NebKher does not.
    assert!(steps(1, 1, "playing_with_fire") > steps(2, 1, "playing_with_fire"));
}

/// NebKher, the two filters of Phantasmal Sentry and Mind Grip: `AdjacentToToken` only applies with the
/// token within `max_range` of whoever acts, and `HasPreviousSlotCard` only with a card in the previous slot
/// (the mutation that ignores range and the one that counts a slot with no card pass in the fixtures).
#[test]
fn nebkher_token_and_previous_slot_filters() {
    use goa2::domain::state::TokenType;

    let (g, mut st) = game(&["NebKher"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let token = (0..st.entities.len())
        .find(|&e| matches!(st.entities[e].kind, EntityKind::Token(TokenType::Illusion)))
        .unwrap() as EntityId;
    put_next_to(&g, &mut st, token, brogan);
    let check = |st: &State, f: Filter| f.bind(&g, st).check(&g, st, Cand::Entity(brogan));
    let adjacent = |max_range| Filter::AdjacentToToken {
        token_type: TokenType::Illusion,
        max_range,
    };
    // Brogan is far from NebKher: the token beside him only applies with range to spare.
    assert!(!check(&st, adjacent(1)));
    assert!(check(&st, adjacent(100)));
    // With no token beside, it does not apply with any range.
    st.remove(token);
    assert!(!check(&st, adjacent(100)));
    let _ = me;

    // The previous slot is the one of turn `turn - 2` (from zero): with no slot, or with the slot having no card, no.
    let card = st.heroes[1].hand[0];
    st.turn = 1;
    st.heroes[1].played = vec![Some(card)];
    assert!(!check(&st, Filter::HasPreviousSlotCard));
    st.turn = 2;
    assert!(check(&st, Filter::HasPreviousSlotCard));
    st.heroes[1].played = vec![None];
    assert!(!check(&st, Filter::HasPreviousSlotCard));
    st.heroes[1].played = Vec::new();
    assert!(!check(&st, Filter::HasPreviousSlotCard));
}

// ---------------------------------------------------------------------------------------
// Gydion (batch 12): the spellbook and the pieces it brought
// ---------------------------------------------------------------------------------------

/// The spell of hero `hero` with this id.
fn spell(g: &Game, hero: usize, id: &str) -> u16 {
    g.heroes[hero]
        .spells
        .clone()
        .find(|&c| g.cards[c as usize].id == id)
        .unwrap()
}

/// The names of the event types that came out, in order, with each one's JSON.
fn event_log(g: &Game, st: &mut State) -> Vec<serde_json::Value> {
    let events = st.take_events();
    events
        .iter()
        .map(|e| goa2::domain::wire::event_json(g, st, e))
        .collect()
}

/// `PrepareSpellbookStep`: every spell outside the book goes back face down, in id order (the
/// event lists the sorted ids and how many are in the book afterwards), and the effect of a spent spell
/// ends along with it.
#[test]
fn prepare_spellbook_returns_every_spent_spell_facedown_in_id_order() {
    use goa2::data::CardState;
    use goa2::domain::wire::Events;
    let (g, mut st) = game(&["Gydion"], &["Brogan"]);
    st.events = Events::on();
    // All the spells start outside the book, face up.
    for c in g.heroes[0].spells.clone() {
        assert_eq!(st.cards[c as usize].state, CardState::OutsideSpellbook);
        assert!(!st.cards[c as usize].facedown);
    }
    // A spell with an active effect (Shield): going back to the book cancels it.
    let shield = spell(&g, 0, "shield");
    let me = st.hero_entity(0);
    let effect = ActiveEffect {
        source: me,
        source_card: Some(shield),
        is_active: true,
        basic_attacks_only: true,
        ..ActiveEffect::new(
            EffectType::AttackImmunity,
            EffectScope {
                shape: Shape::Global,
                range: 0,
                origin: None,
                affects: AffectsFilter::AllUnits,
            },
            DurationType::ThisRound,
        )
    };
    create_effect(&g, &mut st, effect);
    assert_eq!(st.active_effects.len(), 1);

    run(&g, &mut st, vec![Step::PrepareSpellbook]);
    for c in g.heroes[0].spells.clone() {
        assert_eq!(st.cards[c as usize].state, CardState::Spellbook);
        assert!(st.cards[c as usize].facedown);
    }
    assert!(st.active_effects.is_empty());
    let events = event_log(&g, &mut st);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["event_type"], "SPELLBOOK_PREPARED");
    assert_eq!(events[0]["actor_id"], g.heroes[0].id.as_str());
    let returned: Vec<&str> = events[0]["metadata"]["returned_spell_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let mut sorted = returned.clone();
    sorted.sort_unstable();
    assert_eq!(returned, sorted);
    assert_eq!(returned.len(), 22);
    assert_eq!(events[0]["metadata"]["spellbook_count"], 22);

    // With the book full, repeating returns nothing.
    run(&g, &mut st, vec![Step::PrepareSpellbook]);
    let events = event_log(&g, &mut st);
    assert_eq!(
        events[0]["metadata"]["returned_spell_ids"],
        serde_json::json!([])
    );
}

/// `CastSpellStep`: only the prepared and allowed ones are offered, and the dry run removes the
/// attack spell with no target (Magic Missile with the enemy far away). Once chosen, the spell leaves the book face
/// up, the `SPELL_CAST` event comes out and the spell's action menu opens for the caster.
#[test]
fn cast_spell_offers_only_prepared_allowed_castable_spells() {
    use goa2::data::CardState;
    use goa2::domain::wire::Events;
    let (mut g, mut st) = game(&["Gydion"], &["Brogan"]);
    st.events = Events::on();
    st.phase = goa2::domain::state::Phase::Resolution;
    let allowed = vec![
        spell(&g, 0, "magic_missile"),
        spell(&g, 0, "expeditious_retreat"),
        spell(&g, 0, "shocking_grasp"),
    ];
    let cast = || {
        Step::CastSpell(Box::new(goa2::engine::steps::spells::CastSpell {
            allowed: allowed.clone(),
            caster: 0,
        }))
    };
    // No prepared spell: nothing to choose, and the action does not abort outside the dry run.
    run(&g, &mut st, vec![cast()]);
    assert!(st.request.is_none() && st.stack.is_empty());

    run(&g, &mut st, vec![Step::PrepareSpellbook]);
    st.take_events();
    // Production offers every prepared allowed spell, castable or not; only the offer filter narrows it.
    run(&g, &mut st, vec![cast()]);
    assert_eq!(st.request.clone().expect("asks").options.len(), 3);
    st.request = None;
    st.stack.clear();
    g.set_offer_filter([0]);
    run(&g, &mut st, vec![cast()]);
    let request = st.request.clone().expect("asks for the spell");
    assert_eq!(request.kind, ReqKind::SelectCard);
    assert_eq!(
        request.prompt.render(&g, &st, &request.options),
        "Choose a prepared spell to cast"
    );
    // The two attacks have no target (Brogan is far away): only the movement is offered.
    assert_eq!(
        request.options,
        vec![Sel::Card(spell(&g, 0, "expeditious_retreat"))]
    );

    let retreat = spell(&g, 0, "expeditious_retreat");
    submit_input(&mut st, Sel::Card(retreat)).unwrap();
    process_stack(&g, &mut st);
    assert_eq!(
        st.cards[retreat as usize].state,
        CardState::OutsideSpellbook
    );
    assert!(!st.cards[retreat as usize].facedown);
    let events = event_log(&g, &mut st);
    assert_eq!(events[0]["event_type"], "SPELL_CAST");
    assert_eq!(events[0]["metadata"]["spell_id"], "expeditious_retreat");
    assert_eq!(events[0]["metadata"]["owner_id"], g.heroes[0].id.as_str());
    assert_eq!(events[0]["metadata"]["caster_id"], g.heroes[0].id.as_str());
    // The cast spell's menu: the primary action (the movement), plus the card's ordinary actions.
    let request = st.request.clone().expect("asks for the spell's action");
    assert_eq!(request.kind, ReqKind::ChooseAction);
    assert_eq!(
        request.prompt.render(&g, &st, &request.options),
        "Choose an action to perform on Expeditious Retreat"
    );
    assert_eq!(request.options[0], Sel::Action(Action::Movement));
}

/// `WishSequenceStep`: counts each Wish and only the third gives the victory to the caster's team, after
/// the chosen spell resolves. The sequence is an action abort boundary.
#[test]
fn wish_sequence_counts_each_cast_and_wins_on_the_third() {
    use goa2::domain::board::Team;
    use goa2::domain::state::Phase;
    use goa2::domain::wire::Events;
    let (g, mut st) = game(&["Gydion"], &["Brogan"]);
    st.events = Events::on();
    st.phase = Phase::Resolution;
    let wish = || Step::WishSequence {
        caster: 0,
        started: false,
        required: 3,
        perform_wish_action: false,
    };
    assert!(wish().is_abort_boundary());

    // The first: counts, there is no other prepared spell to choose, and the game goes on.
    run(&g, &mut st, vec![wish()]);
    assert_eq!(st.heroes[0].wish_cast_count, 1);
    assert_eq!((st.phase, st.winner), (Phase::Resolution, None));
    let events = event_log(&g, &mut st);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["event_type"], "WISH_CAST_COUNT_CHANGED");
    assert_eq!(events[0]["metadata"]["count"], 1);
    assert_eq!(events[0]["metadata"]["required"], 3);

    st.heroes[0].wish_cast_count = 2;
    run(&g, &mut st, vec![wish()]);
    assert_eq!(st.heroes[0].wish_cast_count, 3);
    assert_eq!((st.phase, st.winner), (Phase::GameOver, Some(Team::Red)));
    let events = event_log(&g, &mut st);
    let names: Vec<_> = events
        .iter()
        .map(|e| e["event_type"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["WISH_CAST_COUNT_CHANGED", "GAME_OVER"]);
    assert_eq!(events[1]["metadata"]["condition"], "WISH");
    assert_eq!(events[1]["metadata"]["winner"], "RED");
    assert_eq!(events[1]["metadata"]["winner_type"], "TEAM");
}

/// `RemovePreparedSpellsStep` (Find Familiar): removes up to 3 prepared spells, one at a time, and
/// can stop. Removing is not casting.
#[test]
fn remove_prepared_spells_takes_up_to_three_and_can_stop() {
    use goa2::data::CardState;
    use goa2::domain::wire::Events;
    let (g, mut st) = game(&["Gydion"], &["Brogan"]);
    st.events = Events::on();
    run(&g, &mut st, vec![Step::PrepareSpellbook]);
    st.take_events();
    let remove = || Step::RemovePreparedSpells {
        caster: 0,
        max: 3,
        removed: Vec::new(),
    };
    run(&g, &mut st, vec![remove()]);
    let request = st.request.clone().unwrap();
    assert_eq!(
        request.prompt.render(&g, &st, &request.options),
        "Find Familiar: remove up to three other prepared spells (0/3)"
    );
    assert!(request.can_skip);
    assert_eq!(request.options.len(), 22);
    let (first, second) = (spell(&g, 0, "wish"), spell(&g, 0, "polymorph"));
    submit_input(&mut st, Sel::Card(first)).unwrap();
    process_stack(&g, &mut st);
    assert_eq!(st.cards[first as usize].state, CardState::OutsideSpellbook);
    assert!(!st.cards[first as usize].facedown);
    let request = st.request.clone().unwrap();
    assert_eq!(request.options.len(), 21);
    assert!(
        request
            .prompt
            .render(&g, &st, &request.options)
            .ends_with("(1/3)")
    );
    submit_input(&mut st, Sel::Card(second)).unwrap();
    process_stack(&g, &mut st);
    // Stopping at the third question: what was removed stays out of the book, the rest stays.
    submit_input(&mut st, Sel::Choice(Choice::Skip)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_none());
    assert_eq!(
        g.heroes[0]
            .spells
            .clone()
            .filter(|&c| st.cards[c as usize].state == CardState::OutsideSpellbook)
            .count(),
        2
    );
    let events = event_log(&g, &mut st);
    let names: Vec<_> = events
        .iter()
        .map(|e| e["event_type"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["SPELL_REMOVED_FROM_SPELLBOOK"; 2]);
    assert_eq!(events[0]["metadata"]["spell_id"], "wish");
}

/// `RestoreSpentLifeCounterStep` (Energy Drain): gives lives back to the caster's team, never
/// beyond what they had at the start.
#[test]
fn restore_spent_life_counter_stops_at_the_starting_supply() {
    use goa2::domain::board::Team;
    use goa2::domain::wire::Events;
    let (g, mut st) = game(&["Gydion"], &["Brogan"]);
    st.events = Events::on();
    let red = Team::Red.index();
    let start = g.starting_lives;
    assert_eq!(st.lives[red], start);
    let restore = |amount| Step::RestoreSpentLifeCounter { hero: 0, amount };

    // Nothing spent: nothing to give back, and no event.
    run(&g, &mut st, vec![restore(1)]);
    assert_eq!(st.lives[red], start);
    assert!(st.take_events().is_empty());

    st.lives[red] = start - 2;
    run(&g, &mut st, vec![restore(1)]);
    assert_eq!(st.lives[red], start - 1);
    let events = event_log(&g, &mut st);
    assert_eq!(events[0]["event_type"], "LIFE_COUNTER_CHANGED");
    assert_eq!(events[0]["actor_id"], g.heroes[0].id.as_str());
    assert_eq!(events[0]["metadata"]["team"], "RED");
    assert_eq!(events[0]["metadata"]["change"], 1);
    assert_eq!(events[0]["metadata"]["remaining"], start - 1);
    assert_eq!(events[0]["metadata"]["reason"], "life_counter_restored");

    // Asking for more than what is missing gives back only what is missing.
    run(&g, &mut st, vec![restore(5)]);
    assert_eq!(st.lives[red], start);
    let events = event_log(&g, &mut st);
    assert_eq!(events[0]["metadata"]["change"], 1);
}

/// `CanBePlacedByActorFilter` (Banishment): only the displacement prevention that blocks `PLACE`
/// prevents; with no actor the filter lets through.
#[test]
fn can_be_placed_by_actor_follows_the_placement_prevention() {
    let (g, mut st) = game(&["Gydion"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let passes = |st: &State| {
        Filter::CanBePlacedByActor
            .bind(&g, st)
            .check(&g, st, Cand::Entity(brogan))
    };
    assert!(passes(&st));
    let prevention = |blocks: &[goa2::engine::active::DisplacementType]| ActiveEffect {
        source: brogan,
        is_active: true,
        displacement_blocks: blocks.iter().copied().collect(),
        ..ActiveEffect::new(
            EffectType::PlacementPrevention,
            EffectScope {
                shape: Shape::Global,
                range: 0,
                origin: None,
                affects: AffectsFilter::AllUnits,
            },
            DurationType::ThisTurn,
        )
    };
    // Only MOVE blocked: placing is still allowed.
    create_effect(
        &g,
        &mut st,
        prevention(&[goa2::engine::active::DisplacementType::Move]),
    );
    assert!(passes(&st));
    // PLACE blocked against enemy heroes of whoever created the effect: Gydion does not place.
    st.active_effects.clear();
    create_effect(
        &g,
        &mut st,
        prevention(&[goa2::engine::active::DisplacementType::Place]),
    );
    assert!(!passes(&st));
    // With nobody acting, it passes.
    st.current_actor = None;
    assert!(passes(&st));
    st.current_actor = Some(me);
    assert!(!passes(&st));
}

/// `ForceDiscardStep(card_is_basic=...)` (Energy Drain and Cloud Kill): the victim only chooses among
/// the hand cards that pass the restriction; with none, they are safe.
#[test]
fn force_discard_kind_only_offers_the_matching_hand_cards() {
    let (g, mut st) = game(&["Gydion"], &["Brogan"]);
    let brogan = st.hero_entity(1);
    st.ctx.set(Key::CloudKillVictim, Val::Entity(brogan));
    let basic = |c: u16| goa2::engine::rules::is_basic(&g, c);
    let hand = st.heroes[1].hand.clone();
    assert!(hand.iter().any(|&c| basic(c)) && hand.iter().any(|&c| !basic(c)));

    for want_basic in [true, false] {
        run(
            &g,
            &mut st,
            vec![Step::ForceDiscardKind {
                victim_key: Key::CloudKillVictim,
                basic: want_basic,
            }],
        );
        let request = st.request.clone().expect("the victim chooses");
        assert_eq!(request.player, goa2::engine::Player::Hero(1));
        let expected: Vec<Sel> = hand
            .iter()
            .filter(|&&c| basic(c) == want_basic)
            .map(|&c| Sel::Card(c))
            .collect();
        assert_eq!(request.options, expected);
        // Answers and lets the copy go on: the card goes to the discard pile.
        let Sel::Card(chosen) = request.options[0] else {
            unreachable!()
        };
        submit_input(&mut st, request.options[0]).unwrap();
        process_stack(&g, &mut st);
        assert!(st.heroes[1].discard.contains(&chosen));
        st.heroes[1].discard.clear();
        st.heroes[1].hand = hand.clone();
    }

    // With no card that passes: the victim is safe.
    st.heroes[1].hand.retain(|&c| !basic(c));
    run(
        &g,
        &mut st,
        vec![Step::ForceDiscardKind {
            victim_key: Key::CloudKillVictim,
            basic: true,
        }],
    );
    assert!(st.request.is_none());
}

/// The multi-piece hero (Razzle): the game creates the pieces separately, only the first enters the
/// board (at spawn) and the hero is never on it; the hero's position is that of the piece that acts.
#[test]
fn multi_piece_hero_starts_with_one_piece_and_acts_through_the_bound_piece() {
    let (g, mut st) = game(&["Razzle"], &["Brogan"]);
    let razzle = st.hero_entity(0);
    assert_eq!(g.heroes[0].pieces.len(), 4, "piece_supply");
    assert_eq!(
        st.pos[razzle as usize], None,
        "the hero is never on the board"
    );
    let on_board = st.piece_ids(&g, 0);
    assert_eq!(on_board, vec![g.heroes[0].pieces[0]]);
    assert!(st.has_board_presence(&g, 0));
    assert_eq!(
        g.entity_py_id(&st.entities[on_board[0] as usize]),
        "hero_razzle_piece_1"
    );
    // Without a linked piece the hero has no tile; linked, the piece's tile counts (and only the owner's).
    assert_eq!(st.hero_pos(0), None);
    st.set_acting_piece(Some(on_board[0]));
    assert_eq!(st.hero_pos(0), st.pos[on_board[0] as usize]);
    assert_eq!(st.board_actor(razzle), on_board[0]);
    let brogan = st.hero_entity(1);
    assert_eq!(st.board_actor(brogan), brogan);
    assert_eq!(st.hero_pos(1), st.pos[brogan as usize]);
}

/// Defeating any piece defeats the hero: all leave the board.
#[test]
fn defeating_one_piece_removes_every_piece_of_the_hero() {
    let (g, mut st) = game(&["Razzle"], &["Brogan"]);
    let first = g.heroes[0].pieces[0];
    let second = g.heroes[0].pieces[1];
    put_next_to(&g, &mut st, second, first);
    assert_eq!(st.piece_ids(&g, 0).len(), 2);
    let brogan = st.hero_entity(1);
    run(&g, &mut st, vec![Step::defeat(second, Some(brogan))]);
    assert!(st.piece_ids(&g, 0).is_empty());
    assert!(!st.has_board_presence(&g, 0));
}

/// The pieces and the hero are the same player: none is immune to their actions, even with the
/// immunity-against-enemies effect on the piece; the enemy is barred.
#[test]
fn pieces_are_never_immune_to_their_own_hero() {
    let (g, mut st) = game(&["Razzle"], &["Brogan"]);
    let (razzle, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let piece = g.heroes[0].pieces[0];
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(piece),
        affects: AffectsFilter::SelfOnly,
    };
    let effect = ActiveEffect {
        source: brogan,
        subject: Some(piece),
        is_active: true,
        ..ActiveEffect::new(
            EffectType::ImmunityEnemyActions,
            scope,
            DurationType::ThisTurn,
        )
    };
    create_effect(&g, &mut st, effect);
    assert!(is_immune_to_actor(&g, &st, piece, Some(brogan)));
    assert!(!is_immune_to_actor(&g, &st, piece, Some(razzle)));
    assert!(!is_immune_to_actor(&g, &st, piece, Some(piece)));
}

/// Starting positions: the multi-piece hero can only change place with exactly one piece on the
/// board (`len(get_piece_ids) == 1`).
#[test]
fn starting_positions_need_exactly_one_piece_on_the_board() {
    let (g, mut st) = game(&["Razzle"], &["Brogan"]);
    st.phase = goa2::domain::state::Phase::Planning;
    st.round = 1;
    st.turn = 1;
    let view = |st: &State| goa2::engine::starting_positions::position_view(&g, st, 0, &[]);
    let one = view(&st).expect("one piece: can change place");
    assert!(!one["destinations"].as_array().unwrap().is_empty());
    let (first, second) = (g.heroes[0].pieces[0], g.heroes[0].pieces[1]);
    put_next_to(&g, &mut st, second, first);
    assert!(view(&st).is_none(), "two pieces: no change of position");
    st.remove(first);
    st.remove(second);
    assert!(view(&st).is_none(), "no pieces: no change of position");
}

/// Razzle has no tile of her own: Wasp's barrier measures from the piece that acts.
#[test]
fn static_barrier_stops_the_multi_piece_hero_through_the_acting_piece() {
    let (g, mut st) = game(&["Wasp"], &["Razzle"]);
    let (me, razzle) = (st.hero_entity(0), st.hero_entity(1));
    let piece = g.heroes[1].pieces[0];
    let origin = g.board.tile(st.pos[me as usize].unwrap()).hex;
    let free_at = |st: &State, d: u8| {
        (0..g.board.tiles.len() as u16)
            .find(|t| {
                st.occupant[*t as usize].is_none()
                    && !g.board.tile(*t).terrain
                    && g.board.tile(*t).hex.distance(origin) == d
            })
            .unwrap()
    };
    let (near, far) = (free_at(&st, 1), free_at(&st, 5));
    st.place(piece, far);
    let scope = EffectScope {
        shape: Shape::Global,
        range: 0,
        origin: None,
        affects: AffectsFilter::EnemyHeroes,
    };
    let barrier = ActiveEffect {
        source: me,
        is_active: true,
        barrier_radius: 2,
        barrier_origin: Some(me),
        ..ActiveEffect::new(EffectType::StaticBarrier, scope, DurationType::ThisTurn)
    };
    create_effect(&g, &mut st, barrier);
    st.current_actor = Some(razzle);
    st.set_acting_piece(Some(piece));
    let obstacle =
        |st: &State, t| goa2::engine::rules::is_obstacle_for_actor(&g, st, t, Some(razzle));
    assert!(obstacle(&st, near));
    assert!(!obstacle(&st, free_at(&st, 4)));
}

/// An attacker who is Razzle is named as the whole hero, who is on no tile: a forced "discard or
/// be defeated" (Tigerclaw's Riposte) still applies while a piece of hers is on the board.
#[test]
fn discard_or_defeat_reaches_the_multi_piece_attacker() {
    let setup = |cards: bool| {
        let (g, mut st) = game(&["Tigerclaw"], &["Razzle"]);
        let (me, razzle) = (st.hero_entity(0), st.hero_entity(1));
        st.current_actor = Some(razzle);
        st.set_acting_piece(Some(g.heroes[1].pieces[0]));
        if !cards {
            st.heroes[1].hand.clear();
        }
        st.ctx.set(Key::AttackerId, Val::Entity(razzle));
        run(
            &g,
            &mut st,
            vec![Step::ForceDiscardOrDefeat {
                victim_key: Key::AttackerId,
                immunity_source: Some(me),
            }],
        );
        (g, st)
    };
    let (_, st) = setup(true);
    let request = st.request.as_ref().expect("she chooses a card");
    let hand: Vec<Sel> = st.heroes[1].hand.iter().map(|c| Sel::Card(*c)).collect();
    assert_eq!(request.options, hand);

    let (g, st) = setup(false);
    let team = g.heroes[1].team;
    let (_, fresh) = game(&["Tigerclaw"], &["Razzle"]);
    assert!(
        st.lives[team.index()] < fresh.lives[team.index()],
        "with no card she is defeated"
    );
}

/// A minion walking back to its battle zone is the one acting on that walk: Takahide's Blade
/// Helix spaces are obstacles to it, so the walk is counted around them.
#[test]
fn a_returning_minion_counts_its_walk_around_blade_helix() {
    use goa2::domain::wire::{Events, event_json};
    let (g, st) = game(&["Takahide"], &["Brogan"]);
    let takahide = st.hero_entity(0);
    // Not a heavy minion: those can be immune to the effect.
    let minion = *st.minions[g.heroes[1].team.index()]
        .iter()
        .find(|&&m| {
            !matches!(
                st.entities[m as usize].kind,
                goa2::domain::state::EntityKind::Minion {
                    kind: MinionType::Heavy,
                    ..
                }
            )
        })
        .unwrap();
    let zone = st.battle_zones[0];
    let free = |st: &State, t: u16| st.occupant[t as usize].is_none() && !g.board.tile(t).terrain;
    let helix = ActiveEffect {
        source: takahide,
        is_active: true,
        ..ActiveEffect::new(
            EffectType::EmptyHexObstacle,
            EffectScope {
                shape: Shape::Radius,
                range: 2,
                origin: Some(takahide),
                affects: AffectsFilter::EnemyUnits,
            },
            DurationType::ThisTurn,
        )
    };
    // The range of the walk back, with or without the effect in play.
    let walk = |start: u16, stand: u16, effect: Option<ActiveEffect>| {
        let mut st = st.clone();
        st.place(minion, start);
        st.place(takahide, stand);
        if let Some(effect) = effect {
            create_effect(&g, &mut st, effect);
        }
        st.events = Events::on();
        run(
            &g,
            &mut st,
            vec![Step::ReturnMinionToZone {
                processed: Vec::new(),
            }],
        );
        // Tiles tied for nearest: the team chooses the first.
        answer_with(&g, &mut st, |_, _| None);
        st.take_events()
            .iter()
            .map(|e| event_json(&g, &st, e))
            .find(|e| e["event_type"] == "UNIT_MOVED")
            .map(|e| {
                (
                    e["to_hex"].clone(),
                    e["metadata"]["range"].as_i64().unwrap(),
                )
            })
    };
    let tiles = 0..g.board.tiles.len() as u16;
    let longer = tiles
        .clone()
        .filter(|&t| free(&st, t) && g.board.tile(t).zone != Some(zone))
        .flat_map(|start| (0..g.board.tiles.len() as u16).map(move |stand| (start, stand)))
        .filter(|&(start, stand)| {
            let apart = g.board.tile(start).hex.distance(g.board.tile(stand).hex);
            stand != start && apart <= 3 && free(&st, stand)
        })
        .any(|(start, stand)| {
            let plain = walk(start, stand, None);
            let around = walk(start, stand, Some(helix.clone()));
            matches!((plain, around), (Some(a), Some(b)) if a.0 == b.0 && b.1 > a.1)
        });
    assert!(longer, "no walk back was made longer by the obstacles");
}

/// Mortimer's Awaken: a space chosen for one Zombie is not offered for the next. (Python offered it
/// again after a reload; here the chosen spaces stay typed, and a saved game is replayed.)
#[test]
fn a_space_chosen_for_a_zombie_is_not_offered_again() {
    let (g, mut st) = game(&["Mortimer"], &["Brogan"]);
    let awaken = card_by_effect(&g, 0, "awaken");
    st.heroes[0].hand.retain(|c| *c != awaken);
    st.heroes[0].current = Some(awaken);
    let steps = goa2::effects::get_steps(&g, &st, 0, awaken);
    st.stack.extend(steps.into_iter().rev());
    process_stack(&g, &mut st);
    let first = st.request.as_ref().unwrap().options.clone();
    submit_input(&mut st, first[0]).unwrap();
    process_stack(&g, &mut st);
    let second = &st.request.as_ref().unwrap().options;
    assert_eq!(second.len(), first.len() - 1);
    assert!(!second.contains(&first[0]));
}

/// Emmitt's Future Proof radius under an enemy Crack in Reality: whether the crack binds a hero
/// depends on his immunity, and the radius reaches him only across connected spaces. The question
/// ends (Python's did not until #87), with the crack applying: an ally is immune if the radius
/// reaches him with the crack in place, whichever card came first.
#[test]
fn an_immunity_radius_does_not_cross_the_crack_that_its_origin_is_behind() {
    use goa2::engine::active::Axis;
    use goa2::engine::topology::are_connected;
    let (g, mut st) = game(&["Emmitt", "Brynn"], &["NebKher", "Brogan"]);
    let (emmitt, ally) = (st.hero_entity(0), st.hero_entity(1));
    let (nebkher, attacker) = (st.hero_entity(2), st.hero_entity(3));
    let hex = |t: u16| g.board.tile(t).hex;
    for e in [emmitt, ally, nebkher, attacker] {
        st.remove(e);
    }
    // The line: the coordinate `r` of some tile with free tiles on both sides.
    let free = |st: &State, d: i8, line: i8| {
        (0..g.board.tiles.len() as u16)
            .find(|&t| {
                st.occupant[t as usize].is_none()
                    && !g.board.tile(t).terrain
                    && (Axis::R.of(hex(t)) - line).signum() == d
            })
            .unwrap()
    };
    let line = Axis::R.of(hex(g.board.tiles.len() as u16 / 2));
    let effect = |source, effect_type, shape, range, affects| ActiveEffect {
        source,
        is_active: true,
        ..ActiveEffect::new(
            effect_type,
            EffectScope {
                shape,
                range,
                origin: Some(source),
                affects,
            },
            DurationType::ThisTurn,
        )
    };
    let aura = effect(
        emmitt,
        EffectType::ImmunityEnemyActions,
        Shape::Radius,
        99,
        AffectsFilter::FriendlyHeroes,
    );
    let split = ActiveEffect {
        split_axis: Some(Axis::R),
        split_value: line,
        ..effect(
            nebkher,
            EffectType::TopologySplit,
            Shape::Global,
            0,
            AffectsFilter::AllUnits,
        )
    };
    for effect in [ally, attacker] {
        let side = if effect == ally { 1 } else { -1 };
        let at = free(&st, side, line);
        st.place(effect, at);
    }
    // Emmitt on the line, then behind it (the attacker's side).
    for (emmitt_side, immune) in [(0, true), (-1, false)] {
        for order in [[aura.clone(), split.clone()], [split.clone(), aura.clone()]] {
            let mut st = st.clone();
            let at = free(&st, emmitt_side, line);
            st.place(emmitt, at);
            for effect in order {
                create_effect(&g, &mut st, effect).unwrap();
            }
            assert_eq!(is_immune_to_actor(&g, &st, ally, Some(attacker)), immune);
            let (a, b) = (st.pos[ally as usize], st.pos[attacker as usize]);
            assert_eq!(
                are_connected(&g, &st, hex(a.unwrap()), hex(b.unwrap()), &[ally]),
                immune
            );
        }
    }
}
