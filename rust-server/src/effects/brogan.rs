//! Efeitos de Brogan. Referência: `goa2/scripts/brogan_effects.py`.

use super::{CardStats, active_if, attack, move_unit, optional, select, skip_if};
use crate::combat::Relation;
use crate::data::Action;
use crate::engine::Frame;
use crate::filters::{Filter, UnitKind};
use crate::state::{CardId, EntityId, Game, State};
use crate::steps::{CardContainer, SelectStep, Step, TargetType};

fn enemy() -> Filter {
    Filter::Team { relation: Relation::Enemy }
}

fn empty() -> Filter {
    Filter::Obstacle { is_obstacle: false, exclude: None, exclude_key: None }
}

/// Brutal Jab, Mighty Punch, Savage Kick: "Move até N. Empurre uma unidade inimiga ou ficha
/// adjacente até M casas."
fn move_then_push(me: EntityId, move_range: i32, push: i64) -> Vec<Frame> {
    vec![
        optional(select(SelectStep::hex("selected_hex", vec![Filter::range(None, Some(move_range)), empty()]))),
        optional(move_unit(Some(me), None, "selected_hex", move_range, false)),
        select(SelectStep::new(
            TargetType::UnitOrToken,
            "push_target_id",
            vec![Filter::range(None, Some(1)), Filter::Or(vec![enemy(), Filter::UnitType(UnitKind::Token)])],
        )),
        active_if("push_target_id", select(SelectStep::number("push_distance", (0..=push).collect()))),
        active_if("push_target_id", Step::PushUnit { target_key: "push_target_id", distance_key: Some("push_distance"), distance: 1 }),
    ]
}

/// Mad Dash, Bullrush, Furious Charge: "Antes do ataque: mova 2 a N casas em linha reta até
/// uma casa adjacente a uma unidade inimiga, e ataque essa unidade."
fn charge(me: EntityId, key: crate::engine::Key, max: i32, damage: i32) -> Vec<Frame> {
    vec![
        select(SelectStep::hex(
            key,
            vec![
                Filter::range(Some(2), Some(max)),
                Filter::InStraightLine { origin: Some(me) },
                Filter::ChargeAnchor,
                empty(),
                Filter::StraightLinePath { origin: Some(me) },
            ],
        )),
        move_unit(Some(me), None, key, max, true),
        attack(damage, 1, None, false),
    ]
}

/// Shield Bash e Counterattack: herói inimigo adjacente que jogou carta de ataque neste turno.
fn attacker_select(key: crate::engine::Key) -> Frame {
    optional(select(SelectStep::unit(
        key,
        vec![Filter::UnitType(UnitKind::Hero), enemy(), Filter::range(None, Some(1)), Filter::PlayedCard { action: Action::Attack }],
    )))
}

/// Throwing Axe e Throwing Spear: o modo (1 adjacente, 2 à distância) e o ramo corpo a corpo.
fn throwing_mode(melee_key: crate::engine::Key, damage: i32) -> Vec<Frame> {
    vec![
        select(SelectStep::number("attack_choice", vec![1, 2])),
        Step::CheckContextCondition { input_key: "attack_choice", operator: "==", threshold: 1, output_key: "chose_melee" }.into(),
        Step::CheckContextCondition { input_key: "attack_choice", operator: "==", threshold: 2, output_key: "chose_ranged" }.into(),
        active_if("chose_melee", select(SelectStep::unit(melee_key, vec![Filter::range(None, Some(1)), enemy()]))),
        active_if("chose_melee", attack(damage, 1, Some(melee_key), true)),
        active_if("chose_ranged", optional(select(SelectStep::card("discard_for_range", CardContainer::Hand)))),
    ]
}

/// War Drummer e Master Skald: um herói aliado no alcance ganha moedas.
fn coins(range: i32, died: u8, otherwise: u8) -> Vec<Frame> {
    vec![
        select(SelectStep::unit("coin_target", vec![Filter::UnitType(UnitKind::Hero), Filter::Team { relation: Relation::Friendly }, Filter::range(None, Some(range))])),
        Step::CheckHeroDefeatedThisRound { output_key: "hero_died" }.into(),
        active_if("hero_died", Step::GainCoins { hero_key: "coin_target", amount: died }),
        skip_if("hero_died", Step::GainCoins { hero_key: "coin_target", amount: otherwise }),
    ]
}

pub fn build_steps(id: &str, _game: &Game, st: &State, hero: u8, _card: CardId, stats: CardStats) -> Option<Vec<Frame>> {
    let me = st.hero_entity(hero);
    let damage = stats.primary_value;
    let steps = match id {
        "brutal_jab" => move_then_push(me, 1, 1),
        "mighty_punch" => move_then_push(me, 1, 2),
        "savage_kick" => move_then_push(me, 2, 2),
        "onslaught" => vec![
            select(SelectStep::unit("victim_id", vec![Filter::range(None, Some(1)), enemy()])),
            Step::RecordHex { unit_key: "victim_id", output_key: "victim_hex" }.into(),
            attack(damage, 1, Some("victim_id"), false),
            optional(move_unit(Some(me), None, "victim_hex", 1, false)),
        ],
        "shield_bash" => vec![attacker_select("bash_victim"), Step::ForceDiscard { victim_key: "bash_victim" }.into()],
        "counterattack" => vec![attacker_select("counter_victim"), Step::ForceDiscardOrDefeat { victim_key: "counter_victim" }.into()],
        "mad_dash" => charge(me, "dash_destination", 2, damage),
        "bullrush" => charge(me, "rush_destination", 3, damage),
        "furious_charge" => charge(me, "charge_destination", 4, damage),
        "throwing_axe" => {
            let mut steps = throwing_mode("meelee_victim_id", damage);
            steps.push(active_if("discard_for_range", Step::DiscardCardKey { card_key: "discard_for_range", hero: Some(hero), hero_key: None }));
            steps.push(active_if("discard_for_range", attack(damage, stats.range, None, true)));
            steps
        }
        "throwing_spear" => {
            let mut steps = throwing_mode("melee_victim_id", damage);
            steps.push(active_if("discard_for_range", Step::DiscardCardKey { card_key: "discard_for_range", hero: Some(hero), hero_key: None }));
            steps.push(active_if("chose_ranged", Step::CountCards { hero, output_key: "discard_count" }));
            steps.push(Step::CheckContextCondition { input_key: "discard_count", operator: ">=", threshold: 1, output_key: "has_discard" }.into());
            steps.push(active_if("has_discard", attack(damage, stats.range, None, true)));
            steps
        }
        "war_drummer" => coins(stats.range, 3, 1),
        "master_skald" => coins(stats.range, 4, 2),
        // A ultimate age na batalha de lacaios (`_one_man_army_bonus`); não tem passos.
        "one_man_army" => Vec::new(),
        _ => return None,
    };
    Some(steps)
}

pub fn build_defense_steps(id: &str, _game: &Game, _st: &State, _hero: u8, _card: CardId) -> Option<Vec<Frame>> {
    match id {
        _ => None,
    }
}
