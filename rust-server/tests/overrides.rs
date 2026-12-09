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

#[test]
fn an_effect_the_reduced_model_cannot_hold_is_refused() {
    let effect = |extra: Value| {
        let mut e = json!({"id": "eff_e_5", "source_id": "hero_arien",
            "effect_type": "area_stat_modifier",
            "scope": {"shape": "global", "affects": "all_units"}, "stat_type": "ATTACK",
            "stat_value": 2, "duration": "THIS_ROUND", "created_at_turn": 1, "created_at_round": 1});
        for (k, v) in extra.as_object().unwrap() {
            e[k] = v.clone();
        }
        json!({"effect": e})
    };
    // An id that is not `eff_e_<number>`, a card or piece that does not exist, a shape the
    // model does not have.
    assert_eq!(
        refused("add_effect", effect(json!({"id": "my-effect"}))),
        "invalid_args"
    );
    assert_eq!(
        refused("add_effect", effect(json!({"source_card_id": "nothing"}))),
        "invalid_args"
    );
    assert_eq!(
        refused("add_effect", effect(json!({"source_id": "nothing"}))),
        "invalid_args"
    );
    assert_eq!(
        refused("add_effect", effect(json!({"finishing_steps": [{"x": 1}]}))),
        "invalid_args"
    );
    assert_eq!(
        refused(
            "add_effect",
            effect(json!({"granted_passive_effect_id": "x"}))
        ),
        "invalid_args"
    );
    // The token and the barrier's origin must be units of the game; the tile must close the sum;
    // the axis of the split is q, r or s.
    assert_eq!(
        refused("add_effect", effect(json!({"token_id": "nothing"}))),
        "invalid_args"
    );
    assert_eq!(
        refused(
            "add_effect",
            effect(json!({"barrier_origin_id": "nothing"}))
        ),
        "invalid_args"
    );
    assert_eq!(
        refused(
            "add_effect",
            effect(json!({"scope": {"shape": "zone", "origin_hex": {"q": 1, "r": 1, "s": 1}}}))
        ),
        "invalid_args"
    );
    assert_eq!(
        refused("add_effect", effect(json!({"split_axis": "x"}))),
        "invalid_args"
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
        rules_version: 12,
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
