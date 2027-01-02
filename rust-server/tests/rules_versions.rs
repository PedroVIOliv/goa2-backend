//! The old branches of the rules-version gates 2, 3, 4 and 7 (`domain::rules_version`), tested directly: every
//! site of a gate, and the cases where the old rule left a card changed for the rest of the game.

use goa2::data::{Action, CardState};
use goa2::domain::board::Board;
use goa2::domain::rules_version;
use goa2::domain::state::{CardId, CardInst, EntityId, Game, GameType, State, create_game};
use goa2::engine::active::{
    ActiveEffect, AffectsFilter, DurationType, EffectScope, EffectType, Shape, create_effect,
};
use goa2::engine::context::{Key, Val};
use goa2::engine::filters::{Cand, Filter};
use goa2::engine::process_stack;
use goa2::engine::rules;
use goa2::engine::steps::Step;
use goa2::engine::steps::utility::Comparison;

/// A new game under rules version `version`, the red team's first hero acting.
fn game(red: &[&str], blue: &[&str], version: u8) -> (Game, State) {
    let heroes = goa2::data::heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    let (mut game, mut st) = create_game(board, &heroes, red, blue, GameType::Long, 1).unwrap();
    game.rules_version = version;
    st.current_actor = Some(st.hero_entity(0));
    (game, st)
}

fn run(game: &Game, st: &mut State, steps: Vec<Step>) {
    st.stack.extend(steps.into_iter().rev().map(Into::into));
    process_stack(game, st);
}

fn global() -> EffectScope {
    EffectScope {
        shape: Shape::Global,
        range: 0,
        origin: None,
        affects: AffectsFilter::AllUnits,
    }
}

/// The first card of the hero's hand, in the turn slot and not resolved yet.
fn put_in_turn_slot(st: &mut State, hero: usize) -> CardId {
    let card = st.heroes[hero].hand[0];
    st.heroes[hero].hand.retain(|c| *c != card);
    st.heroes[hero].current = Some(card);
    st.cards[card as usize].set_state(CardState::Unresolved);
    st.cards[card as usize].facedown = false;
    card
}

// ---- gate 2: ATTACK_IMMUNITY_COVERS_WHOLE_ACTION --------------------------------------------------------

/// Gydion's Shield makes him immune to basic attacks. Before version 2 the filter read the flag that the
/// attack sequence writes into the context, so a choice made before that step (nothing written yet) saw a
/// non-basic attack and did not find him immune; from version 2 on it reads the performed card.
#[test]
fn old_attack_immunity_reads_the_flag_that_only_the_attack_sequence_writes() {
    for version in [1, 2] {
        let (g, mut st) = game(&["Brogan"], &["Gydion"], version);
        let (brogan, gydion) = (st.hero_entity(0), st.hero_entity(1));
        let card = put_in_turn_slot(&mut st, 0);
        assert!(
            rules::is_basic(&g, card),
            "the first card of the hand is basic"
        );
        let shield = ActiveEffect {
            source: gydion,
            is_active: true,
            basic_attacks_only: true,
            ..ActiveEffect::new(
                EffectType::AttackImmunity,
                global(),
                DurationType::ThisRound,
            )
        };
        create_effect(&g, &mut st, shield);
        st.current_actor = Some(brogan);
        st.ctx
            .set(Key::CurrentActionType, Val::Action(Action::Attack));
        let passes = |st: &State| {
            Filter::Immunity
                .bind(&g, st)
                .check(&g, st, Cand::Entity(gydion))
        };
        if version >= rules_version::ATTACK_IMMUNITY_COVERS_WHOLE_ACTION {
            assert!(
                !passes(&st),
                "version {version}: immune from the first choice"
            );
        } else {
            assert!(
                passes(&st),
                "version {version}: the flag is not written yet"
            );
            // The attack sequence writes it, and from then on the choice sees the basic attack.
            st.ctx.set(Key::AttackIsBasic, Val::Bool(true));
            assert!(
                !passes(&st),
                "version {version}: once the sequence wrote it"
            );
        }
    }
}

/// An effect created by an attack keeps whether that attack was basic (`origin_attack_is_basic`) from version
/// 2 on, and never before it: the digest and the views do not carry it, only the immunity of whoever the
/// effect would touch does.
#[test]
fn old_effects_do_not_keep_the_flag_of_the_attack_that_created_them() {
    for version in [1, 2] {
        let (g, mut st) = game(&["Brogan"], &["Gydion"], version);
        put_in_turn_slot(&mut st, 0);
        let lingering = ActiveEffect {
            source: st.hero_entity(0),
            is_active: true,
            origin_action_type: Some(Action::Attack),
            ..ActiveEffect::new(
                EffectType::ImmunityEnemyActions,
                global(),
                DurationType::ThisTurn,
            )
        };
        create_effect(&g, &mut st, lingering);
        let kept = st.active_effects[0].origin_attack_is_basic;
        if version >= rules_version::ATTACK_IMMUNITY_COVERS_WHOLE_ACTION {
            assert_eq!(kept, Some(true), "version {version}");
        } else {
            assert_eq!(kept, None, "version {version}");
        }
    }
}

// ---- gates 3 and 7: HURRY_UP_INITIATIVE_OVERRIDE, THIS_TURN_OUTLASTS_END_OF_TURN ------------------------

/// Hanu plays Hurry Up! on Brogan's unresolved card; returns Hanu, the card and its printed initiative.
fn hurry_up(g: &Game, st: &mut State) -> (EntityId, CardId, i32) {
    let (hanu, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let card = put_in_turn_slot(st, 1);
    let printed = i32::from(g.cards[card as usize].initiative);
    assert_ne!(printed, 11);
    st.current_actor = Some(hanu);
    st.ctx.set(Key::HurryTarget, Val::Entity(brogan));
    run(
        g,
        st,
        vec![Step::SetCardInitiative {
            hero_key: Key::HurryTarget,
            value: 11,
        }],
    );
    (hanu, card, printed)
}

/// Before version 3 the printed initiative is overwritten, it survives the card being resolved, and a
/// delayed trigger of the turn (sourced from Hanu) puts the old value back when the turn ends.
#[test]
fn old_hurry_up_overwrites_the_printed_initiative_until_the_turn_ends() {
    for version in [0, 2] {
        let (g, mut st) = game(&["Hanu"], &["Brogan"], version);
        let (hanu, card, printed) = hurry_up(&g, &mut st);
        let initiative = |st: &State| rules::current_initiative(&g, st, card);
        assert_eq!(initiative(&st), 11);
        assert!(st.cards[card as usize].initiative_override >= CardInst::PRINTED);
        // The delayed trigger: THIS_TURN, global, sourced from the actor, with the restoring step.
        assert_eq!(st.active_effects.len(), 1);
        let trigger = &st.active_effects[0];
        assert_eq!(trigger.effect_type, EffectType::DelayedTrigger);
        assert_eq!(trigger.duration, DurationType::ThisTurn);
        assert_eq!((trigger.source, trigger.is_active), (hanu, true));
        assert_eq!(trigger.finishing_steps.len(), 1);

        // Resolving the card does not bring the initiative back (from version 3 it does).
        st.cards[card as usize].set_state(CardState::Resolved);
        assert_eq!(initiative(&st), 11, "version {version}");

        // The end of the turn runs the trigger.
        goa2::engine::phases::end_turn(&g, &mut st);
        process_stack(&g, &mut st);
        assert_eq!(initiative(&st), printed, "version {version}");
        assert_eq!(st.cards[card as usize].initiative_override, 0);
        assert!(st.active_effects.is_empty());
    }
}

/// The trigger is an effect sourced from Hanu: if he is defeated before the turn ends it is cancelled with
/// no steps run, and the card keeps initiative 11 for the rest of the game.
#[test]
fn old_hurry_up_leaves_the_card_changed_when_hanu_is_defeated_first() {
    let (g, mut st) = game(&["Hanu"], &["Brogan"], 2);
    let (hanu, card, printed) = hurry_up(&g, &mut st);
    goa2::engine::active::expire_by_source(&g, &mut st, hanu);
    assert!(st.active_effects.is_empty());
    st.cards[card as usize].set_state(CardState::Resolved);
    goa2::engine::phases::end_turn(&g, &mut st);
    process_stack(&g, &mut st);
    assert_eq!(rules::current_initiative(&g, &st, card), 11);
    // Through a trip to the discard and back to the turn slot, too.
    st.cards[card as usize].set_state(CardState::Discard);
    st.cards[card as usize].set_state(CardState::Unresolved);
    assert_eq!(rules::current_initiative(&g, &st, card), 11);
    assert_ne!(printed, 11);
    // The state JSON shows it as the card's own initiative, with no override beside it.
    let json = goa2::domain::wire::card_json(&g, &st, card);
    assert_eq!(json["initiative"], 11);
    assert!(json.get("initiative_override").is_none());
}

/// A second Hurry Up! on the same card in one turn writes back what the first one left: the old value of
/// the second trigger is 11, and whichever runs last wins.
#[test]
fn old_hurry_up_twice_on_one_card_restores_the_last_trigger_s_value() {
    let (g, mut st) = game(&["Hanu"], &["Brogan"], 2);
    let (_, card, _) = hurry_up(&g, &mut st);
    st.ctx.set(Key::HurryTarget, Val::Entity(st.hero_entity(1)));
    run(
        &g,
        &mut st,
        vec![Step::SetCardInitiative {
            hero_key: Key::HurryTarget,
            value: 11,
        }],
    );
    assert_eq!(st.active_effects.len(), 2);
    goa2::engine::phases::end_turn(&g, &mut st);
    process_stack(&g, &mut st);
    // The triggers run in creation order: the first restores the printed value, the second writes the 11
    // it found.
    assert_eq!(rules::current_initiative(&g, &st, card), 11);
}

/// From version 3 on, nothing of the above: an override that the card's state change erases, and no effect.
#[test]
fn hurry_up_from_version_3_is_an_override_with_no_trigger() {
    let (g, mut st) = game(
        &["Hanu"],
        &["Brogan"],
        rules_version::HURRY_UP_INITIATIVE_OVERRIDE,
    );
    let (_, card, printed) = hurry_up(&g, &mut st);
    assert_eq!(st.cards[card as usize].initiative_override, 11);
    assert!(st.active_effects.is_empty());
    st.cards[card as usize].set_state(CardState::Resolved);
    assert_eq!(rules::current_initiative(&g, &st, card), printed);
}

/// Before version 7 the turn's effects ended before the closing steps ran; from version 7 on they last
/// until the advance. Hanu's Journey line leaves an immunity effect and the swap-back trigger.
#[test]
fn the_turn_s_effects_end_before_the_closing_steps_only_before_version_7() {
    for version in [6, 7] {
        let (g, mut st) = game(&["Hanu"], &["Brogan"], version);
        let (hanu, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let scope = global();
        let immunity = ActiveEffect {
            source: hanu,
            is_active: true,
            ..ActiveEffect::new(
                EffectType::ImmunityEnemyActions,
                scope.clone(),
                DurationType::ThisTurn,
            )
        };
        let trigger = ActiveEffect {
            source: hanu,
            is_active: true,
            finishing_steps: vec![
                Step::SwapUnits {
                    unit_a: goa2::engine::UnitRef::Id(hanu),
                    unit_b: goa2::engine::UnitRef::Id(brogan),
                }
                .into(),
            ],
            ..ActiveEffect::new(EffectType::DelayedTrigger, scope, DurationType::ThisTurn)
        };
        create_effect(&g, &mut st, immunity);
        create_effect(&g, &mut st, trigger);
        let before = (st.pos[hanu as usize], st.pos[brogan as usize]);

        goa2::engine::phases::end_turn(&g, &mut st);
        // The closing steps are on the stack and have not run.
        assert_eq!(st.pos[hanu as usize], before.0);
        if version >= rules_version::THIS_TURN_OUTLASTS_END_OF_TURN {
            assert_eq!(st.active_effects.len(), 2, "version {version}: still there");
        } else {
            assert!(
                st.active_effects.is_empty(),
                "version {version}: already gone"
            );
        }
        process_stack(&g, &mut st);
        assert_eq!(
            (st.pos[hanu as usize], st.pos[brogan as usize]),
            (before.1, before.0),
            "version {version}: the swap ran either way"
        );
        assert!(st.active_effects.is_empty());
        assert_eq!(st.turn, 2);
    }
}

// ---- gate 4: TARGET_DEFEAT_LOG ----------------------------------------------------------------------------

fn steps_of(g: &Game, st: &State, hero: u8, effect_id: &str) -> Vec<Step> {
    let card = g.heroes[hero as usize]
        .deck
        .clone()
        .find(|c| g.cards[*c as usize].effect_id == effect_id)
        .unwrap();
    goa2::effects::get_steps(g, st, hero, card)
        .into_iter()
        .map(|f| f.step)
        .collect()
}

/// Ursafar's Tear: before version 4 the target is the shared `victim_id` and "defeated" is an unblocked attack.
#[test]
fn old_tear_reads_block_succeeded_and_the_shared_victim_key() {
    for version in [3, 4] {
        let (g, mut st) = game(&["Ursafar"], &["Brogan"], version);
        let me = st.hero_entity(0);
        let enraged = ActiveEffect {
            source: me,
            is_active: true,
            ..ActiveEffect::new(
                EffectType::Enraged,
                EffectScope {
                    shape: Shape::Point,
                    range: 0,
                    origin: None,
                    affects: AffectsFilter::SelfOnly,
                },
                DurationType::ThisRound,
            )
        };
        create_effect(&g, &mut st, enraged);
        let steps = steps_of(&g, &st, 0, "tear");
        let Step::AttackSequence(attack) = &steps[0] else {
            panic!("the first step is the attack");
        };
        let defeated_check = steps
            .iter()
            .find(|s| {
                matches!(
                    s,
                    Step::CheckTargetDefeated { .. } | Step::CheckContextCondition { .. }
                )
            })
            .expect("enraged: the defeat check is there");
        if version >= rules_version::TARGET_DEFEAT_LOG {
            assert_eq!(attack.target_output_key, Some(Key::TearVictim));
            assert!(matches!(
                defeated_check,
                Step::CheckTargetDefeated {
                    target_key: Key::TearVictim,
                    by_actor: true,
                    ..
                }
            ));
        } else {
            assert_eq!(attack.target_output_key, None);
            assert!(matches!(
                defeated_check,
                Step::CheckContextCondition {
                    input_key: Key::BlockSucceeded,
                    operator: Comparison::Eq,
                    threshold: 0,
                    ..
                }
            ));
        }
        assert!(
            steps.iter().any(|s| matches!(
                s,
                Step::SpendAdditionalLifeCounter { victim_key, .. }
                    if *victim_key == if version >= 4 { Key::TearVictim } else { Key::VictimId }
            )),
            "version {version}: the extra life comes off whoever the check named"
        );
    }
}

/// Hanu's Fight and Flight: before version 4 the target survived when the attack was blocked.
#[test]
fn old_fight_and_flight_survives_on_a_blocked_attack() {
    for version in [3, 4] {
        let (g, st) = game(&["Hanu"], &["Brogan"], version);
        let steps = steps_of(&g, &st, 0, "fight_and_flight");
        let check = steps
            .iter()
            .find(|s| {
                matches!(
                    s,
                    Step::CheckContextCondition {
                        output_key: Key::FfSurvived,
                        ..
                    }
                )
            })
            .expect("the survived check");
        let Step::CheckContextCondition {
            input_key,
            threshold,
            ..
        } = check
        else {
            unreachable!()
        };
        if version >= rules_version::TARGET_DEFEAT_LOG {
            assert_eq!((*input_key, *threshold), (Key::FfDefeated, 0));
            assert!(
                steps
                    .iter()
                    .any(|s| matches!(s, Step::CheckTargetDefeated { .. }))
            );
        } else {
            assert_eq!((*input_key, *threshold), (Key::BlockSucceeded, 1));
            assert!(
                !steps
                    .iter()
                    .any(|s| matches!(s, Step::CheckTargetDefeated { .. }))
            );
        }
    }
}

/// Tali's Reign of Winter after an Ice Blast: before version 4 it asked "not blocked, and the last minion
/// defeated is the last combat's target"; from version 4 on, the defeat log.
#[test]
fn old_reign_of_winter_reads_the_last_combat_and_the_last_defeated_minion() {
    use goa2::data::Trigger;
    let (g, mut st) = game(&["Tali"], &["Brogan"], 3);
    st.heroes[0].level = 8;
    let reign = g.heroes[0].ultimate.unwrap();
    let ice_blast = g.heroes[0]
        .deck
        .clone()
        .find(|c| g.cards[*c as usize].effect_id == "ice_blast")
        .unwrap();
    let minion: EntityId = st
        .entities
        .iter()
        .position(|e| matches!(e.kind, goa2::domain::state::EntityKind::Minion { .. }))
        .unwrap() as EntityId;
    st.ctx.set(Key::AttackCardId, Val::Card(ice_blast));
    let offered =
        |st: &State| goa2::effects::should_offer_passive(&g, st, 0, reign, Trigger::AfterAttack);

    // Not blocked, the target is the minion defeated last: offered.
    st.ctx.set(Key::BlockSucceeded, Val::Bool(false));
    st.ctx.set(Key::LastCombatTarget, Val::Entity(minion));
    st.ctx.set(Key::LastDefeatedMinionId, Val::Entity(minion));
    assert!(offered(&st));
    // Blocked, or the flag missing (not just false): not offered.
    st.ctx.set(Key::BlockSucceeded, Val::Bool(true));
    assert!(!offered(&st));
    st.ctx.remove(Key::BlockSucceeded);
    assert!(!offered(&st));
    // Not blocked, but the last minion defeated is another one: not offered.
    st.ctx.set(Key::BlockSucceeded, Val::Bool(false));
    st.ctx.remove(Key::LastDefeatedMinionId);
    assert!(!offered(&st));
}

// ---- gate 13: CARD_TEXT_FAST_TRAVEL -----------------------------------------------------------------------

/// The step that the card's text grants, its end-of-turn part included.
fn card_text_travel(g: &Game, st: &State, effect_id: &str) -> Step {
    let mut steps = Vec::new();
    for step in steps_of(g, st, 0, effect_id) {
        if let Step::CreateEffect(create) = &step {
            steps.extend(create.effect.finishing_steps.iter().map(|f| f.step.clone()));
        }
        steps.push(step);
    }
    { steps.into_iter() }
        .find(|s| matches!(s, Step::FastTravelSequence { .. }))
        .unwrap()
}

/// Turn into Statues: "cannot perform movement actions". From version 13 on it does not stop the fast travel of
/// Trailblazer, Shoot and Scoot and Mobile Scout; fast travel in place of a movement stays forbidden, and a card
/// that says "cannot fast travel" stops both.
#[test]
fn a_petrified_hero_fast_travels_by_card_text_only_from_version_13() {
    for (hero, card) in [
        ("Silverarrow", "trailblazer"),
        ("Silverarrow", "shoot_and_scoot"),
        ("Swift", "mobile_scout"),
    ] {
        for (version, ban, travels) in [
            (12, Action::Movement, false),
            (13, Action::Movement, true),
            (13, Action::FastTravel, false),
        ] {
            let (g, mut st) = game(&[hero], &["Xargatha"], version);
            let (me, xargatha) = (st.hero_entity(0), st.hero_entity(1));
            // Within the 4 spaces of the radius and out of the traveller's zone, which stays safe.
            let here = st.pos[me as usize].unwrap();
            let (from, zone) = (g.board.tile(here).hex, g.board.tile(here).zone);
            let near = { g.board.tiles_within(from, 4).unwrap().into_iter() }
                .find(|&t| {
                    let tile = g.board.tile(t);
                    tile.zone != zone && !tile.terrain && st.occupant[t as usize].is_none()
                })
                .unwrap();
            st.place(xargatha, near);
            st.current_actor = Some(xargatha);
            let statues = steps_of(&g, &st, 1, "turn_into_statues");
            run(&g, &mut st, statues);
            let banned = &st.active_effects[0].restrictions;
            assert!(banned.contains(&Action::Movement) && !banned.contains(&Action::FastTravel));
            st.active_effects[0].restrictions = [ban].into();
            st.turn += 1;
            st.current_actor = Some(me);
            assert!(!rules::can_perform_action(
                &g,
                &st,
                me,
                Action::FastTravel,
                None
            ));

            let travel = card_text_travel(&g, &st, card);
            st.stack.push(travel.into());
            process_stack(&g, &mut st);
            let request = st.request.clone();
            assert_eq!(request.is_some(), travels, "{card}, version {version}");
            if let Some(request) = request {
                let to = request.options[0];
                st.stack.last_mut().unwrap().base.pending = Some(to);
                process_stack(&g, &mut st);
                assert_ne!(st.pos[me as usize], Some(here), "{card} travels");
            }
        }
    }
}
