//! Pedro's pull requests #81 ("Use names instead of raw ids in player prompts") and #67 ("Expose
//! Static Barrier radius and center in effect views"), ported.
//!
//! Production (`0f9f937`) has neither, so these tests pin the new texts and fields exactly, and each
//! prompt family also pins the text production wrote for the same question
//! (`production::production_prompt`, which the parity checks use to compare with the recorded games).
//! Only the text changes: the request type, who answers and the options are the same.

use goa2::data::{Action, Stat};
use goa2::domain::board::{Board, MinionType};
use goa2::domain::state::{EntityId, EntityKind, Game, GameType, State, create_game};
use goa2::domain::view;
use goa2::domain::wire::request_json;
use goa2::engine::active::{
    ActiveEffect, AffectsFilter, DurationType, EffectScope, EffectType, Shape, create_effect,
};
use goa2::engine::context::{Key, Val};
use goa2::engine::end_phase::RespawnMinionAtHex;
use goa2::engine::steps::Step;
use goa2::engine::{Choice, ReqKind, Sel, process_stack, submit_input};
use serde_json::{Value, json};

#[path = "common/production.rs"]
mod production;

/// A new game with the red team's first hero acting.
fn game(red: &[&str], blue: &[&str]) -> (Game, State) {
    let heroes = goa2::data::heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    let (game, mut st) = create_game(board, &heroes, red, blue, GameType::Long, 1).unwrap();
    st.current_actor = Some(st.hero_entity(0));
    (game, st)
}

fn run(game: &Game, st: &mut State, steps: Vec<Step>) {
    st.stack.extend(steps.into_iter().rev().map(Into::into));
    process_stack(game, st);
}

/// The open request's text, as the frontend receives it.
fn prompt(g: &Game, st: &State) -> String {
    let request = st.request.as_ref().expect("a request is open");
    request_json(g, st, request)["prompt"]
        .as_str()
        .unwrap()
        .to_string()
}

/// The open request's text as production wrote it.
fn production_prompt(g: &Game, st: &State) -> String {
    production::production_prompt(g, st, st.request.as_ref().expect("a request is open"))
}

/// The first minion of `team` of the kind, and its id as production wrote it in the prompts.
fn minion_of(g: &Game, st: &State, team: usize, kind: MinionType) -> (EntityId, String) {
    let m = *st.minions[team]
        .iter()
        .find(|m| matches!(st.entities[**m as usize].kind, EntityKind::Minion { kind: k, .. } if k == kind))
        .expect("a minion of the kind");
    (m, g.entity_py_id(&st.entities[m as usize]))
}

/// Pedro's test, `test_tie_breakers.py`: two heroes of one team tied at the same initiative.
#[test]
fn the_tie_break_names_the_tied_heroes() {
    let (g, mut st) = game(&["Wasp", "Emmitt"], &["Brogan", "Arien"]);
    run(
        &g,
        &mut st,
        vec![Step::ResolveTieBreaker { tied: vec![0, 1] }],
    );
    let request = st.request.clone().unwrap();
    assert_eq!(request.kind, ReqKind::ChooseActor);
    assert_eq!(
        prompt(&g, &st),
        "Team RED, choose who acts first: Wasp or Emmitt."
    );
    assert_eq!(
        production_prompt(&g, &st),
        "Team RED, choose who acts first between ['hero_wasp', 'hero_emmitt']."
    );
    // The options are still the ids.
    assert_eq!(
        request_json(&g, &st, &request)["player_ids"],
        json!(["hero_wasp", "hero_emmitt"])
    );

    // Three heroes of the team: joined by " or ", in the order of the options.
    let (g, mut st) = game(&["Wasp", "Emmitt", "Arien"], &["Brogan"]);
    run(
        &g,
        &mut st,
        vec![Step::ResolveTieBreaker {
            tied: vec![0, 1, 2],
        }],
    );
    assert_eq!(
        prompt(&g, &st),
        "Team RED, choose who acts first: Wasp or Emmitt or Arien."
    );
}

#[test]
fn the_defense_prompt_names_the_defender() {
    let (g, mut st) = game(&["Wasp"], &["Brogan"]);
    let (wasp, brogan) = (st.hero_entity(0), st.hero_entity(1));
    st.current_actor = Some(brogan);
    st.resolution_owner = Some(1);
    st.ctx.set(Key::VictimId, Val::Entity(wasp));
    let step = || {
        vec![Step::ReactionWindow {
            target_key: Key::VictimId,
        }]
    };

    let mut plain = st.clone();
    run(&g, &mut plain, step());
    assert_eq!(
        plain.request.as_ref().unwrap().kind,
        ReqKind::SelectCardOrPass
    );
    assert_eq!(prompt(&g, &plain), "Wasp, select a Defense card.");
    assert_eq!(
        production_prompt(&g, &plain),
        "Player hero_wasp, select a Defense card."
    );

    // With the combat numbers.
    st.ctx.set(Key::AttackDamage, Val::Int(3));
    run(&g, &mut st, step());
    assert_eq!(
        prompt(&g, &st),
        "Wasp, select a Defense card. Attack: 3, Defense needed: 3 (minion mod: +0)"
    );
    assert_eq!(
        production_prompt(&g, &st),
        "Player hero_wasp, select a Defense card. Attack: 3, Defense needed: 3 (minion mod: +0)"
    );
}

#[test]
fn the_discard_prompts_name_the_victim() {
    let (g, st) = game(&["Wasp"], &["Brogan"]);
    let wasp = st.hero_entity(0);
    let color = st.heroes[0]
        .hand
        .iter()
        .find_map(|c| g.cards[*c as usize].color)
        .unwrap();
    let ask = |step: Step, victim: EntityId| {
        let mut st = st.clone();
        st.ctx.set(Key::VictimId, Val::Entity(victim));
        run(&g, &mut st, vec![step]);
        assert_eq!(st.request.as_ref().unwrap().kind, ReqKind::SelectCard);
        (prompt(&g, &st), production_prompt(&g, &st))
    };
    let force = || Step::ForceDiscard {
        victim_key: Key::VictimId,
        immunity_source: None,
    };
    let or_defeat = || Step::ForceDiscardOrDefeat {
        victim_key: Key::VictimId,
        immunity_source: None,
    };
    let by_color = || Step::ForceDiscardByColor {
        victim_key: Key::VictimId,
        color: Some(color),
        color_key: None,
        output_key: Key::CardToDiscard,
    };
    let (new, old) = ask(force(), wasp);
    assert_eq!(new, "Wasp, select a card to discard.");
    assert_eq!(old, "hero_wasp, select a card to discard.");
    let (new, old) = ask(or_defeat(), wasp);
    assert_eq!(new, "Wasp, select a card to discard (or be Defeated).");
    assert_eq!(old, "hero_wasp, select a card to discard (or be Defeated).");
    let (new, old) = ask(by_color(), wasp);
    assert_eq!(
        new,
        format!("Wasp, select a {} card to discard.", color.name())
    );
    assert_eq!(
        old,
        format!("hero_wasp, select a {} card to discard.", color.name())
    );
}

/// A multi-piece hero's piece is the victim (the id Python received is the piece's): the name is the hero's.
#[test]
fn the_discard_prompt_of_a_piece_names_its_hero() {
    let (g, mut st) = game(&["Wasp"], &["Razzle"]);
    let piece = g.heroes[1].pieces[0];
    st.ctx.set(Key::VictimId, Val::Entity(piece));
    run(
        &g,
        &mut st,
        vec![Step::ForceDiscard {
            victim_key: Key::VictimId,
            immunity_source: None,
        }],
    );
    assert_eq!(prompt(&g, &st), "Razzle, select a card to discard.");
    assert_eq!(
        production_prompt(&g, &st),
        format!(
            "{}, select a card to discard.",
            g.entity_py_id(&st.entities[piece as usize])
        )
    );
}

#[test]
fn the_hero_respawn_prompts_name_the_hero() {
    let (g, mut st) = game(&["Wasp"], &["Brogan"]);
    st.remove(st.hero_entity(0));
    run(&g, &mut st, vec![Step::RespawnHero { hero: 0 }]);
    assert_eq!(st.request.as_ref().unwrap().kind, ReqKind::ChooseRespawn);
    assert_eq!(
        prompt(&g, &st),
        "Wasp is defeated. Respawn at an empty spawn point?"
    );
    assert_eq!(
        production_prompt(&g, &st),
        "Hero hero_wasp is defeated. Respawn at an empty spawn point?"
    );

    submit_input(&mut st, Sel::Choice(Choice::Respawn)).unwrap();
    process_stack(&g, &mut st);
    assert_eq!(st.request.as_ref().unwrap().kind, ReqKind::ChooseRespawnHex);
    assert_eq!(prompt(&g, &st), "Select spawn location for Wasp");
    assert_eq!(
        production_prompt(&g, &st),
        "Select spawn location for hero_wasp"
    );
}

/// Brogan's Shield: a minion that would be defeated is saved by discarding a card of the color.
#[test]
fn the_protect_prompt_names_the_minion() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let (arien, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let blue = g.heroes[1].team.index();
    let (minion, id) = minion_of(&g, &st, blue, MinionType::Heavy);
    let neighbor = g.board.neighbors[st.pos[brogan as usize].unwrap() as usize]
        .iter()
        .flatten()
        .copied()
        .find(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
        .unwrap();
    st.remove(minion);
    st.place(minion, neighbor);
    let color = st.heroes[1]
        .hand
        .iter()
        .find_map(|c| g.cards[*c as usize].color)
        .unwrap();
    let scope = EffectScope {
        shape: Shape::Radius,
        range: 3,
        origin: Some(brogan),
        affects: AffectsFilter::FriendlyUnits,
    };
    let shield = ActiveEffect {
        source: brogan,
        allowed_discard_colors: [color].into(),
        is_active: true,
        ..ActiveEffect::new(EffectType::MinionProtection, scope, DurationType::ThisRound)
    };
    create_effect(&g, &mut st, shield).unwrap();
    st.current_actor = Some(arien);
    run(&g, &mut st, vec![Step::defeat(minion, Some(arien))]);
    assert_eq!(st.request.as_ref().unwrap().kind, ReqKind::SelectCard);
    assert_eq!(
        prompt(&g, &st),
        "Discard a card to protect BLUE HEAVY Minion?"
    );
    assert_eq!(
        production_prompt(&g, &st),
        format!("Discard a card to protect {id}?")
    );
}

/// `RespawnMinionAtHexStep` with a minion chosen before (`unit_key`): only the tile is asked.
#[test]
fn the_minion_respawn_prompt_names_the_minion() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let red = g.heroes[0].team;
    let (minion, id) = minion_of(&g, &st, red.index(), MinionType::Melee);
    st.remove(minion);
    st.ctx.set(Key::VictimId, Val::Entity(minion));
    let respawn = RespawnMinionAtHex {
        team: red,
        unit_key: Some(Key::VictimId),
        lane_bound: false,
        hex_filters: Vec::new(),
    };
    run(
        &g,
        &mut st,
        vec![Step::RespawnMinionAtHex(Box::new(respawn))],
    );
    assert_eq!(st.request.as_ref().unwrap().kind, ReqKind::SelectHex);
    assert_eq!(prompt(&g, &st), "Select space to respawn RED MELEE Minion.");
    assert_eq!(
        production_prompt(&g, &st),
        format!("Select space to respawn {id}.")
    );
}

/// A minion outside its lane's battle zone goes back; with more than one nearest tile, its team chooses.
#[test]
fn the_return_prompt_names_the_minion() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let red = g.heroes[0].team;
    let (minion, id) = minion_of(&g, &st, red.index(), MinionType::Melee);
    let EntityKind::Minion { lane, .. } = st.entities[minion as usize].kind else {
        unreachable!()
    };
    let home = st.battle_zones[lane as usize];
    st.remove(minion);
    // Free tiles out of the battle zone, until one leaves the minion more than one nearest tile to go back to.
    let outside: Vec<u16> = (0..g.board.tiles.len() as u16)
        .filter(|t| {
            st.occupant[*t as usize].is_none()
                && !g.board.tile(*t).terrain
                && g.board.tile(*t).zone != Some(home)
        })
        .collect();
    let asked = outside.into_iter().find_map(|t| {
        let mut probe = st.clone();
        probe.place(minion, t);
        run(
            &g,
            &mut probe,
            vec![Step::ReturnMinionToZone { processed: vec![] }],
        );
        probe.request.is_some().then_some(probe)
    });
    let st = asked.expect("some tile leaves the team a choice of destination");
    assert_eq!(st.request.as_ref().unwrap().kind, ReqKind::SelectHex);
    assert_eq!(
        prompt(&g, &st),
        "Team RED, choose destination for RED MELEE Minion to return to Battle Zone."
    );
    assert_eq!(
        production_prompt(&g, &st),
        format!("Team RED, choose destination for {id} to return to Battle Zone.")
    );
}

/// The effect views of `st`.
fn effects(g: &Game, st: &State) -> Vec<Value> {
    view::effects(g, st).as_array().unwrap().clone()
}

/// Wasp plays Static Barrier: the view carries the radius (with her items) and the unit the radius is
/// measured from, which stays her id when she moves. Every other effect has 0 and null.
#[test]
fn the_effect_view_carries_the_static_barrier_radius_and_center() {
    use goa2::data::CardState;
    use goa2::domain::state::Phase;
    let play = |radius_item: i8| {
        let (g, mut st) = game(&["Wasp"], &["Brogan"]);
        let card = g.heroes[0]
            .deck
            .clone()
            .find(|c| g.cards[*c as usize].effect_id == "static_barrier")
            .unwrap();
        st.heroes[0].hand.retain(|c| *c != card);
        st.heroes[0].current = Some(card);
        st.cards[card as usize].set_state(CardState::Unresolved);
        st.cards[card as usize].facedown = false;
        st.heroes[0].items.push((Stat::Radius, radius_item));
        st.phase = Phase::Resolution;
        st.turn = 2;
        st.unresolved = vec![0];
        st.stack.push(Step::FindNextActor.into());
        process_stack(&g, &mut st);
        for _ in 0..20 {
            let Some(request) = st.request.clone() else {
                break;
            };
            // The barrier lasts the turn: the confirmation comes before it ends.
            if request.options == [Sel::Choice(Choice::Confirm)] {
                break;
            }
            let skill = request.options.contains(&Sel::Action(Action::Skill));
            submit_input(
                &mut st,
                if skill {
                    Sel::Action(Action::Skill)
                } else {
                    request.options[0]
                },
            )
            .unwrap();
            process_stack(&g, &mut st);
        }
        (g, st)
    };
    let (g, st) = play(0);
    let base = effects(&g, &st)
        .iter()
        .find(|e| e["type"] == "static_barrier")
        .expect("the barrier is in the view")["barrier_radius"]
        .as_i64()
        .unwrap();
    assert!(base > 0, "the card has a radius");

    // An item that adds to the radius: the view shows the radius the barrier has.
    let (g, mut st) = play(2);
    let barrier = effects(&g, &st)
        .into_iter()
        .find(|e| e["type"] == "static_barrier")
        .unwrap();
    assert_eq!(barrier["barrier_radius"], base + 2);
    assert_eq!(barrier["barrier_origin_id"], "hero_wasp");

    // It follows Wasp: she moves, the center is still her.
    let wasp = st.hero_entity(0);
    let elsewhere = (0..g.board.tiles.len() as u16)
        .find(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
        .unwrap();
    st.remove(wasp);
    st.place(wasp, elsewhere);
    let moved = effects(&g, &st)
        .into_iter()
        .find(|e| e["type"] == "static_barrier")
        .unwrap();
    assert_eq!(moved["barrier_origin_id"], "hero_wasp");

    // Any other effect: zero and null, and the new keys come after `named_color`.
    let scope = EffectScope {
        shape: Shape::Global,
        range: 0,
        origin: None,
        affects: AffectsFilter::AllUnits,
    };
    let other = ActiveEffect {
        source: wasp,
        is_active: true,
        ..ActiveEffect::new(EffectType::AreaStatModifier, scope, DurationType::ThisTurn)
    };
    create_effect(&g, &mut st, other).unwrap();
    let all = effects(&g, &st);
    let others: Vec<&Value> = all
        .iter()
        .filter(|e| e["type"] != "static_barrier")
        .collect();
    assert!(!others.is_empty());
    for e in others {
        assert_eq!(e["barrier_radius"], 0, "{e}");
        assert_eq!(e["barrier_origin_id"], Value::Null, "{e}");
        let keys: Vec<&String> = e.as_object().unwrap().keys().collect();
        assert_eq!(
            keys[keys.len() - 3..],
            ["named_color", "barrier_radius", "barrier_origin_id"]
        );
    }
}

/// An override can give an effect a barrier origin that is no unit of the game: the view shows the text back,
/// as the scope's origin does.
#[test]
fn a_barrier_origin_that_is_no_unit_shows_its_text() {
    let (g, mut st) = game(&["Wasp"], &["Brogan"]);
    let scope = EffectScope {
        shape: Shape::Global,
        range: 0,
        origin: None,
        affects: AffectsFilter::EnemyHeroes,
    };
    let mut barrier = ActiveEffect {
        source: st.hero_entity(0),
        is_active: true,
        barrier_radius: 2,
        barrier_origin: Some(goa2::domain::state::FOREIGN),
        ..ActiveEffect::new(EffectType::StaticBarrier, scope, DurationType::ThisTurn)
    };
    barrier.extra_mut().barrier_origin_text = Some("nothing".into());
    create_effect(&g, &mut st, barrier).unwrap();
    let barrier = effects(&g, &st).pop().unwrap();
    assert_eq!(barrier["barrier_radius"], 2);
    assert_eq!(barrier["barrier_origin_id"], "nothing");
}

/// The production form is what the recorded games hold: the two fields are gone, nothing else.
#[test]
fn the_production_form_only_drops_the_two_barrier_fields() {
    let (g, mut st) = game(&["Wasp"], &["Brogan"]);
    let scope = EffectScope {
        shape: Shape::Global,
        range: 0,
        origin: None,
        affects: AffectsFilter::AllUnits,
    };
    let effect = ActiveEffect {
        source: st.hero_entity(0),
        is_active: true,
        ..ActiveEffect::new(EffectType::AreaStatModifier, scope, DurationType::ThisTurn)
    };
    create_effect(&g, &mut st, effect).unwrap();
    let whole = json!({"effects": view::effects(&g, &st)});
    let mut stripped = whole.clone();
    production::strip_barrier_fields(&mut stripped);
    let mut expected = whole;
    for e in expected["effects"].as_array_mut().unwrap() {
        let e = e.as_object_mut().unwrap();
        assert_eq!(e.remove("barrier_radius"), Some(json!(0)));
        assert_eq!(e.remove("barrier_origin_id"), Some(Value::Null));
    }
    assert_eq!(stripped, expected);
    assert_eq!(stripped["effects"][0].as_object().unwrap().len(), 11);
}

/// The two new keys must be there: a view without them is not excused.
#[test]
#[should_panic(expected = "lacks `barrier_radius`")]
fn the_production_form_refuses_an_effect_without_the_new_fields() {
    let mut view = json!({"effects": [{"id": "eff_e_1"}]});
    production::strip_barrier_fields(&mut view);
}
