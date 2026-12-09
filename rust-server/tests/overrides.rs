//! Os overrides do motor (`engine::overrides`): o que o modelo compacto do Rust faz de diferente do
//! Python **de propósito** (a lista está no cabeçalho do módulo), e que uma operação recusada
//! devolve o estado como estava.
//!
//! O que é igual ao Python é conferido contra fixtures gravadas dele em `server/tests/overrides.rs`
//! (as 19 operações, a votação e o que cada destinatário recebe).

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

/// Aplica a operação; em erro devolve o código e confere que o estado não mudou.
fn refused(op: &str, args: Value) -> String {
    let (game, mut st, mut session) = table();
    let before = digest(&game, &st);
    let err = apply_override_decision(&mut session, &game, &mut st, op, &args)
        .expect_err("a operação devia ser recusada");
    assert_eq!(digest(&game, &st), before, "{op}: o estado mudou na recusa");
    err.code.to_string()
}

#[test]
fn values_the_compact_model_cannot_hold_are_refused_and_change_nothing() {
    // Ouro em 16 bits, vidas e onda em 8, item e marcador em 8 com sinal.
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
    // Um id que não é `eff_e_<número>`, uma carta ou uma peça que não existem, uma forma que o
    // modelo não tem.
    assert_eq!(
        refused("add_effect", effect(json!({"id": "meu-efeito"}))),
        "invalid_args"
    );
    assert_eq!(
        refused("add_effect", effect(json!({"source_card_id": "nada"}))),
        "invalid_args"
    );
    assert_eq!(
        refused("add_effect", effect(json!({"source_id": "nada"}))),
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
    // A ficha e a origem da barreira têm de ser unidades do jogo; a casa tem de fechar a soma;
    // o eixo da divisão é q, r ou s.
    assert_eq!(
        refused("add_effect", effect(json!({"token_id": "nada"}))),
        "invalid_args"
    );
    assert_eq!(
        refused("add_effect", effect(json!({"barrier_origin_id": "nada"}))),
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

/// O que o Python aceita e o Rust também: a forma de linha e de zona, a casa de origem (mesmo
/// fora do mapa), a ficha e a barreira (a conferência decisão a decisão está nas fixtures de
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
    // Faltou um campo do modelo de texto: o resumo é "{rótulo}: {args}".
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
    // Um `ov_patch` que o motor recusa (herói que não existe): o refazer diz qual registro.
    let bad = vec![
        json!({"type": "ov_patch", "r": 1, "t": 1, "hero": "hero_arien",
        "voters": ["hero_arien"], "op": "set_gold",
        "args": {"hero_id": "hero_ninguem", "value": 1}}),
    ];
    let err = restore(&setup, &bad, board(), &all, options).err().unwrap();
    assert!(matches!(err, ReplayError::Record { .. }), "{err}");
    // E um que vale muda o estado, igual ao que o jogo ao vivo fez.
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
        "o herói 0 devia estar no tabuleiro"
    );
    // Um `force_actor` ou `remove_entity` de override no meio da ação deixa quem age sem casa.
    st.current_actor = None;
    let result = goa2::engine::steps::cards::clear(0, &game, &mut st);
    assert!(!result.abort && !result.unfinished && result.new_steps.is_empty());
    assert_eq!(st.ctx.get(Key::ClearTargets), Some(&Val::List(Vec::new())));
}
