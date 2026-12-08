//! Proteção de lacaio (Shield de Brogan), que as partidas gravadas ainda não alcançam: parte
//! de uma foto do Python com o efeito ativo e derrota um lacaio aliado no raio.

use goa2::data::CardState;
use goa2::domain::board::{Board, MinionType};
use goa2::domain::state::{EntityKind, GameType, State, create_game};
use goa2::engine::active::{
    ActiveEffect, AffectsFilter, DurationType, EffectScope, EffectType, Shape, create_effect,
};
use goa2::engine::steps::Step;
use goa2::engine::{Choice, Player, ReqKind, Sel, process_stack, submit_input};
use serde_json::Value;
use std::io::{BufRead, BufReader};

#[test]
fn shield_saves_a_friendly_minion_for_a_silver_card() {
    let file = std::fs::File::open("tests/fixtures/traces/arien-brogan.jsonl.gz").unwrap();
    let g: Value = BufReader::new(flate2::read::GzDecoder::new(file))
        .lines()
        .map(|l| serde_json::from_str::<Value>(&l.unwrap()).unwrap())
        .find(|g| g["game"]["seed"] == 2)
        .unwrap();
    let p = g["points"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["effects"][0]["source_card_id"] == "brogan_shield")
        .unwrap();
    let heroes = goa2::data::heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    let (game, _) =
        create_game(board, &heroes, &["Arien"], &["Brogan"], GameType::Long, 2).unwrap();
    let mut st = goa2::engine::snapshot::load(&game, p).unwrap();
    assert_eq!(
        st.active_effects[0].effect_type,
        EffectType::MinionProtection
    );

    let (arien, brogan) = (0u8, 1u8);
    let arien_e = st.hero_entity(arien);
    // Um lacaio corpo a corpo (2 moedas) de Brogan ao lado dele, e só o Bulwark (prata) na mão.
    let minion = *st.minions[game.heroes[brogan as usize].team.index()]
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
    let spot = game.board.neighbors[st.hero_pos(brogan).unwrap() as usize]
        .iter()
        .flatten()
        .copied()
        .find(|t| st.occupant[*t as usize].is_none() && !game.board.tile(*t).terrain)
        .unwrap();
    st.place(minion, spot);
    let bulwark = game.heroes[brogan as usize]
        .deck
        .clone()
        .find(|c| game.cards[*c as usize].effect_id == "bulwark")
        .unwrap();
    for c in std::mem::take(&mut st.heroes[brogan as usize].hand) {
        st.cards[c as usize].state = CardState::Discard;
        st.heroes[brogan as usize].discard.push(c);
    }
    st.heroes[brogan as usize].discard.retain(|c| *c != bulwark);
    st.heroes[brogan as usize].hand = vec![bulwark];
    st.cards[bulwark as usize].state = CardState::Hand;
    st.current_actor = Some(arien_e);
    st.stack.push(Step::defeat(minion, Some(arien_e)).into());
    process_stack(&game, &mut st);
    let req = st.request.clone().unwrap();
    assert_eq!(
        (req.kind, req.player, req.options.clone(), req.can_skip),
        (
            ReqKind::SelectCard,
            Player::Hero(brogan),
            vec![Sel::Card(bulwark)],
            true
        )
    );
    let gold = st.heroes[arien as usize].gold;

    // Recusou: o lacaio sai; Arien ganha as moedas de qualquer jeito.
    let mut skip: State = st.clone();
    submit_input(&mut skip, Sel::Choice(Choice::Skip)).unwrap();
    process_stack(&game, &mut skip);
    assert_eq!(skip.pos[minion as usize], None);
    assert_eq!(skip.heroes[arien as usize].gold, gold + 2);

    // Descartou: o lacaio fica, a carta vai para o descarte.
    submit_input(&mut st, Sel::Card(bulwark)).unwrap();
    process_stack(&game, &mut st);
    assert_eq!(st.pos[minion as usize], Some(spot));
    assert_eq!(st.heroes[arien as usize].gold, gold + 2);
    assert!(st.heroes[brogan as usize].discard.contains(&bulwark));
}

/// Tipo de efeito ativo que nenhuma consulta do Rust lê para na criação ("não portado"), em vez
/// de ser criado e ignorado; os outros são criados.
#[test]
fn effect_type_without_a_query_stops_at_creation() {
    let heroes = goa2::data::heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    let (game, st) =
        create_game(board, &heroes, &["Arien"], &["Brogan"], GameType::Long, 1).unwrap();
    let create = |effect_type: EffectType| {
        let scope = EffectScope {
            shape: Shape::Global,
            range: 0,
            origin: None,
            affects: AffectsFilter::AllUnits,
        };
        let effect = ActiveEffect::new(effect_type, scope, DurationType::ThisTurn);
        let mut st = st.clone();
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            create_effect(&game, &mut st, effect)
        }))
    };
    // A única sem consulta é a ilusão da NebKher (lote 11): criar um efeito dela não é portado.
    let no_query = EffectType::IllusionMinionEquivalence;
    assert!(no_query.has_no_query());
    assert!(create(no_query).is_err(), "{no_query:?} foi criado");
    assert!(create(EffectType::AreaStatModifier).unwrap().is_some());
    // A consulta do EQUILIBRIUM é a da Ignatia (`effects/ignatia.rs`), a do ENRAGED a do Ursafar.
    assert!(create(EffectType::Equilibrium).unwrap().is_some());
    assert!(create(EffectType::Enraged).unwrap().is_some());
}
