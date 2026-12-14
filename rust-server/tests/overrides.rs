//! The engine's overrides (`engine::overrides`): what Rust's compact model does differently from
//! Python **on purpose** (the list is in the module header), and that a refused operation
//! returns the state as it was.
//!
//! What is equal to Python is checked against fixtures recorded from it in `server/tests/overrides.rs`
//! (the 19 operations, the vote and what each recipient receives).

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{Game, GameType, State, create_game, digest};
use goa2::engine::overrides::{OPS, apply_override_decision, find_op, summarize, validate_args};
use goa2::engine::replay::{ReplayError, Setup, restore};
use goa2::engine::session::{GameOptions, Session};
use serde_json::{Value, json};

fn table() -> (Game, State, Session) {
    let all = heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    let (mut game, mut st) =
        create_game(board, &all, &["Arien"], &["Brogan"], GameType::Long, 7).unwrap();
    game.cheats_enabled = true;
    let session = Session::new(&game, &st, GameOptions { undo: true });
    st.events = goa2::domain::wire::Events::on();
    (game, st, session)
}

/// Applies the operation; on error returns the code and checks that the state did not change.
fn refused(op: &str, args: Value) -> String {
    let (game, mut st, mut session) = table();
    let before = digest(&game, &st);
    let err = apply_override_decision(&mut session, &game, &mut st, op, &args)
        .expect_err("the operation should have been refused");
    assert_eq!(
        digest(&game, &st),
        before,
        "{op}: the state changed on refusal"
    );
    err.code.to_string()
}

#[test]
fn values_the_compact_model_cannot_hold_are_refused_and_change_nothing() {
    // Gold in 16 bits, lives and wave in 8, item and marker in 8 with sign.
    assert_eq!(
        refused("set_gold", json!({"hero_id": "hero_arien", "value": 70000})),
        "invalid_result"
    );
    assert_eq!(
        refused("set_life_counters", json!({"team": "RED", "value": 300})),
        "invalid_result"
    );
    assert_eq!(
        refused(
            "set_wave_counter",
            json!({"lane_id": "lane_1", "value": 300})
        ),
        "invalid_result"
    );
    assert_eq!(
        refused(
            "set_item",
            json!({"hero_id": "hero_arien", "stat": "ATTACK", "value": 200})
        ),
        "invalid_result"
    );
    assert_eq!(
        refused(
            "add_marker",
            json!({"marker_type": "venom", "target_id": "hero_brogan", "value": 500,
                   "source_id": "hero_arien"})
        ),
        "invalid_result"
    );
}

/// An `add_effect` payload with the fields of a plain effect, `extra` laid over them.
fn effect_with(extra: Value) -> Value {
    let mut e = json!({"id": "eff_e_5", "source_id": "hero_arien",
        "effect_type": "area_stat_modifier",
        "scope": {"shape": "global", "affects": "all_units"}, "stat_type": "ATTACK",
        "stat_value": 2, "duration": "THIS_ROUND", "created_at_turn": 1, "created_at_round": 1});
    for (k, v) in extra.as_object().unwrap() {
        e[k] = v.clone();
    }
    json!({"effect": e})
}

/// What production refuses with `invalid_args` (`ActiveEffect.model_validate` fails: the wrong type, a value
/// outside its enum, a tile that does not close the sum, a step Pydantic cannot read). Each case here was
/// also sent to production, in the fixture `free-effects` (`server/tests/overrides.rs`), which answered the
/// same code; the text of Pydantic's message cannot be reproduced and is not compared.
#[test]
fn an_effect_production_refuses_is_refused() {
    let invalid = |extra: Value| refused("add_effect", effect_with(extra));
    for (what, extra) in [
        ("id of another type", json!({"id": 5})),
        ("id null", json!({"id": null})),
        ("source_id of another type", json!({"source_id": 5})),
        ("source_id null", json!({"source_id": null})),
        (
            "effect_type outside the enum",
            json!({"effect_type": "bogus"}),
        ),
        ("duration outside the enum", json!({"duration": "FOREVER"})),
        ("scope that is no object", json!({"scope": "global"})),
        (
            "shape outside the enum",
            json!({"scope": {"shape": "cone"}}),
        ),
        (
            "created_at_turn that is no number",
            json!({"created_at_turn": "x"}),
        ),
        (
            "created_at_turn with a fraction",
            json!({"created_at_turn": 1.5}),
        ),
        (
            "is_active that is no boolean",
            json!({"is_active": "maybe"}),
        ),
        (
            "granted_passive_effect_id of another type",
            json!({"granted_passive_effect_id": 5}),
        ),
        (
            "passive_uses_this_turn that is no number",
            json!({"passive_uses_this_turn": "many"}),
        ),
        (
            "an origin tile that does not close the sum",
            json!({"scope": {"shape": "zone", "origin_hex": {"q": 1, "r": 1, "s": 1}}}),
        ),
        (
            "a step of a type that does not exist",
            json!({"finishing_steps": [{"type": "bogus"}]}),
        ),
        (
            "a step with no type",
            json!({"finishing_steps": [{"x": 1}]}),
        ),
        ("a step that is no object", json!({"finishing_steps": [3]})),
        (
            "finishing_steps that is no list",
            json!({"finishing_steps": "x"}),
        ),
        ("finishing_steps null", json!({"finishing_steps": null})),
        (
            "the step the union leaves out",
            json!({"finishing_steps": [{"type": "generic_step"}]}),
        ),
        (
            "a step missing a field",
            json!({"finishing_steps": [{"type": "restore_card_initiative",
                                        "card_id": "noble_blade"}]}),
        ),
        (
            "a step with a field of another type",
            json!({"finishing_steps": [{"type": "restore_card_initiative", "card_id": 5,
                                        "original_initiative": 3}]}),
        ),
        (
            "a good step and then a bad one",
            json!({"finishing_steps": [
                {"type": "restore_card_initiative", "card_id": "noble_blade",
                 "original_initiative": 3},
                {"type": "bogus"}]}),
        ),
    ] {
        assert_eq!(invalid(extra), "invalid_args", "{what}");
    }
}

/// What production takes and this server does not (yet): the reduced model has no place for it. Not equal
/// to production, on purpose, and listed in `docs/varredura-python.md` (section "(ii) Overrides' add_effect").
#[test]
fn an_effect_the_reduced_model_cannot_hold_is_refused() {
    let invalid = |extra: Value| refused("add_effect", effect_with(extra));
    // A card, a token or a split axis that does not exist, and a step production reads but that is not ported
    // as a JSON step (every step of its union but `restore_card_initiative`), with or without fields.
    assert_eq!(
        invalid(json!({"source_card_id": "nothing"})),
        "invalid_args"
    );
    assert_eq!(invalid(json!({"token_id": "nothing"})), "invalid_args");
    assert_eq!(invalid(json!({"split_axis": "x"})), "invalid_args");
    assert_eq!(
        invalid(json!({"finishing_steps": [{"type": "log_message", "message": "x"}]})),
        "invalid_args"
    );
    assert_eq!(
        invalid(json!({"finishing_steps": [{"type": "gain_coins", "hero_key": "h"}]})),
        "invalid_args"
    );
    // A restored initiative past what a card's byte holds with the printed-value mark.
    assert_eq!(
        invalid(
            json!({"finishing_steps": [{"type": "restore_card_initiative",
                                            "card_id": "noble_blade", "original_initiative": 200}]})
        ),
        "invalid_args"
    );
    // The effect of a hero this server has not ported (Cordelia's Jinx): there are no steps to offer.
    assert_eq!(
        invalid(json!({"source_card_id": "noble_blade", "granted_passive_effect_id": "jinx"})),
        "invalid_args"
    );
}

/// What production takes and this server takes now: an id that is not `eff_e_<number>`, a source, subject,
/// origin, barrier origin or attacker that is no unit of the game (`"system"`), closing steps, a granted
/// passive, and a turn of any size. The decision-by-decision comparison is in the fixtures `free-effects` and
/// `passive-grants` of `server/tests/overrides.rs`; here, the state it leaves.
#[test]
fn an_effect_with_free_ids_foreign_sources_and_closing_steps_is_accepted() {
    use goa2::domain::state::FOREIGN;
    let (game, mut st, mut session) = table();
    let card = "noble_blade";
    let mut add = |st: &mut State, extra: Value| {
        apply_override_decision(&mut session, &game, st, "add_effect", &effect_with(extra))
    };
    // The case of human game 9e0cf3c46356's repair: a free id, `"system"`, a global trigger, closing steps.
    add(
        &mut st,
        json!({"id": "fix_ignatia_init_restore", "source_id": "system",
               "effect_type": "delayed_trigger", "duration": "THIS_TURN", "created_at_turn": 4,
               "created_at_round": 7, "is_active": true,
               "finishing_steps": [{"type": "restore_card_initiative", "card_id": card,
                                    "original_initiative": 7}]}),
    )
    .unwrap();
    add(
        &mut st,
        json!({"id": "eff_e_007", "source_id": "nobody", "subject_id": "system",
               "scope": {"shape": "radius", "range": 2, "origin_id": "nobody"},
               "barrier_origin_id": "nobody", "except_attacker_ids": ["system"],
               "created_at_turn": 1_000_000_000_000_i64,
               "granted_passive_effect_id": "no_such_effect", "passive_uses_this_turn": 2}),
    )
    .unwrap();
    add(&mut st, json!({"id": "", "created_at_turn": -3})).unwrap();
    // `eff_e_<n>` is the engine's own form: the same text twice is a duplicate, however it came.
    add(&mut st, json!({"id": "eff_e_12"})).unwrap();
    assert!(add(&mut st, json!({"id": "eff_e_12"})).is_err());
    assert!(add(&mut st, json!({"id": "fix_ignatia_init_restore"})).is_err());
    let texts: Vec<String> = st.active_effects.iter().map(|e| e.id_text()).collect();
    assert_eq!(
        texts,
        ["fix_ignatia_init_restore", "eff_e_007", "", "eff_e_12"]
    );
    let first = &st.active_effects[0];
    assert_eq!(first.source, FOREIGN);
    assert_eq!(first.finishing_steps.len(), 1);
    assert_eq!(first.created_at_turn, 4);
    let second = &st.active_effects[1];
    assert_eq!((second.source, second.subject), (FOREIGN, Some(FOREIGN)));
    assert_eq!(second.scope.origin, Some(FOREIGN));
    assert_eq!(second.granted_passive(), Some("no_such_effect"));
    assert_eq!(second.passive_uses(), 2);
    assert_eq!(second.created_at_turn, goa2::engine::active::TURN_CLAMP);
    assert_eq!(st.active_effects[2].created_at_turn, -3);
    // `eff_e_12` is the engine's own plain form and carries no text of its own.
    assert!(st.active_effects[3].extra.is_none());
    // Removed by the same text it was added with.
    let mut session = Session::new(&game, &st, GameOptions { undo: true });
    apply_override_decision(
        &mut session,
        &game,
        &mut st,
        "remove_effect",
        &json!({"effect_id": "fix_ignatia_init_restore"}),
    )
    .unwrap();
    assert_eq!(st.active_effects.len(), 3);
    assert!(
        st.active_effects
            .iter()
            .all(|e| e.id_text() != "fix_ignatia_init_restore")
    );
}

/// What Python accepts and Rust does too: the line and zone shape, the origin tile (even
/// off the map), the token and the barrier (the decision-by-decision parity check is in the fixtures of
/// `server/tests/overrides.rs`).
#[test]
fn an_effect_with_the_whole_model_is_accepted() {
    let (game, mut st, mut session) = table();
    let add = |st: &mut State, session: &mut Session, n: u16, extra: Value| {
        let mut e = json!({"id": format!("eff_e_{n}"), "source_id": "hero_arien",
            "effect_type": "area_stat_modifier",
            "scope": {"shape": "global", "affects": "all_units"}, "stat_type": "ATTACK",
            "stat_value": 2, "duration": "THIS_ROUND", "created_at_turn": 1, "created_at_round": 1});
        for (k, v) in extra.as_object().unwrap() {
            e[k] = v.clone();
        }
        apply_override_decision(session, &game, st, "add_effect", &json!({"effect": e}))
    };
    let line = json!({"scope": {"shape": "line", "range": 3, "origin_id": "hero_brogan",
                                "direction": 2, "affects": "all_units"}});
    add(&mut st, &mut session, 10, line).unwrap();
    let off_map = json!({"scope": {"shape": "zone", "origin_hex": {"q": 50, "r": 50, "s": -100}}});
    add(&mut st, &mut session, 11, off_map).unwrap();
    let token = json!({"token_id": "hero_brogan", "duration": "PASSIVE",
                       "barrier_origin_id": "hero_brogan", "split_axis": "q", "split_value": -2,
                       "named_color": "GOLD", "marker_type": "venom"});
    add(&mut st, &mut session, 12, token).unwrap();
    assert_eq!(st.active_effects.len(), 3);
    assert!(st.active_effects[2].token.is_some());
    assert!(st.active_effects[1].origin_hex.is_some());
}

#[test]
fn the_catalogue_has_the_19_operations_and_every_summary_renders() {
    assert_eq!(OPS.len(), 19);
    let args = json!({"hero_id": "hero_arien", "value": 7});
    let op = find_op("set_gold").unwrap();
    assert_eq!(
        summarize(op, &args).as_deref(),
        Some("Set hero_arien gold to 7")
    );
    // A field of the text model is missing: the summary is "{label}: {args}".
    assert_eq!(
        summarize(op, &json!({"hero_id": "hero_arien"})).as_deref(),
        Some("Set gold: {'hero_id': 'hero_arien'}")
    );
    assert!(validate_args(op, &args).is_ok());
    assert!(validate_args(op, &json!({"hero_id": "hero_arien", "value": -1})).is_err());
    assert!(find_op("nao_existe").is_none());
}

#[test]
fn a_logged_override_that_cannot_apply_is_a_damaged_record() {
    let setup = Setup {
        map: "forgotten_island".into(),
        red: vec!["Arien".into()],
        blue: vec!["Brogan".into()],
        game_type: GameType::Quick,
        cheats: false,
        seed: 3,
        tie_breaker: None,
        rules_version: 11,
        time_control: None,
    };
    let all = heroes().unwrap();
    let options = GameOptions { undo: true };
    let board = || Board::builtin("forgotten_island").unwrap();
    // An `ov_patch` the engine refuses (a hero that does not exist): the redo says which record.
    let bad = vec![
        json!({"type": "ov_patch", "r": 1, "t": 1, "hero": "hero_arien",
        "voters": ["hero_arien"], "op": "set_gold",
        "args": {"hero_id": "hero_ninguem", "value": 1}}),
    ];
    let err = restore(&setup, &bad, board(), &all, options).err().unwrap();
    assert!(matches!(err, ReplayError::Record { .. }), "{err}");
    // And a valid one changes the state, the same as the live game did.
    let good = vec![
        json!({"type": "ov_patch", "r": 1, "t": 1, "hero": "hero_arien",
        "voters": ["hero_arien"], "op": "set_gold",
        "args": {"hero_id": "hero_arien", "value": 9}}),
    ];
    let restored = restore(&setup, &good, board(), &all, options).unwrap();
    let hero = restored
        .game
        .heroes
        .iter()
        .position(|h| h.id == "hero_arien")
        .unwrap();
    assert_eq!(restored.st.heroes[hero].gold, 9);
}

#[test]
fn clear_without_an_acting_unit_on_the_board_selects_nothing_instead_of_panicking() {
    use goa2::engine::context::{Key, Val};
    let (game, mut st, _) = table();
    assert!(
        st.has_board_presence(&game, 0),
        "hero 0 should be on the board"
    );
    // An override's `force_actor` or `remove_entity` in the middle of the action leaves whoever acts with no tile.
    st.current_actor = None;
    let result = goa2::engine::steps::cards::clear(0, &game, &mut st);
    assert!(!result.abort && !result.unfinished && result.new_steps.is_empty());
    assert_eq!(st.ctx.get(Key::ClearTargets), Some(&Val::List(Vec::new())));
}
