//! Efeitos de Dodger. Referência: `goa2/scripts/dodger_effects.py`.
//!
//! Quase tudo conta os nascimentos vazios de uma zona de batalha no raio (`count_empty_spawn_points`
//! e `adjacent_to_empty_spawn_in_battle_zone`, de `filters/hex.rs`, onde mora também a ultimate
//! Tide of Darkness: com ela toda casa conta). As cartas que dependem disso decidem ao montar os
//! passos, como no Python. Os ataques escolhem o modo ("ataque ao lado" ou "herói com descarte") e
//! `necromancy`/`necromastery` renascem um lacaio (`RespawnMinionAtHex`, modo `lane_bound`).

use super::prelude::*;
use crate::data::Stat;
use crate::engine::end_phase::RespawnMinionAtHex;
use crate::engine::filters::hex::{
    adjacent_to_empty_spawn_in_battle_zone, count_empty_spawn_points,
};

fn check(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Eq,
        threshold,
        output_key,
    }
    .into()
}

/// `CardsInContainerFilter(container=DISCARD, min_cards=1)`.
fn has_discard() -> Filter {
    Filter::cards_in(CardContainer::Discard, Some(1), None)
}

/// `ExcludeIdentityFilter(exclude_self=False, exclude_keys=[key])`.
fn excluding(key: Key) -> Filter {
    Filter::ExcludeIdentity {
        exclude_self: false,
        exclude_keys: vec![key],
    }
}

/// `AttackSequenceStep(damage=..., range_val=..., is_ranged=True)`: o ataque de Dodger é sempre
/// marcado como à distância, também o que vale para quem está ao lado.
fn attack(damage: i32, range: i32) -> AttackSequence {
    AttackSequence {
        is_ranged: true,
        ..AttackSequence::new(damage, range)
    }
}

/// O ataque a um herói no alcance com carta no descarte.
fn discard_hero_attack(stats: CardStats) -> AttackSequence {
    AttackSequence {
        target_filters: vec![Filter::UnitType(UnitKind::Hero), has_discard()],
        ..attack(stats.primary_value, stats.range)
    }
}

/// `AREA_STAT_MODIFIER` "neste turno, heróis inimigos no raio": `stat_value` de ataque, com a
/// carta de origem e o raio da carta.
fn area_effect(
    play: &Play,
    stats: CardStats,
    effect_type: EffectType,
    stat: Option<(Stat, i32)>,
) -> Frame {
    let scope = EffectScope {
        shape: Shape::Radius,
        range: stats.radius.unwrap_or(0),
        origin: Some(play.me),
        affects: AffectsFilter::EnemyHeroes,
    };
    let effect = ActiveEffect {
        stat_type: stat.map(|(s, _)| s),
        stat_value: stat.map_or(0, |(_, v)| v),
        is_active: true,
        ..ActiveEffect::new(effect_type, scope, DurationType::ThisTurn)
    };
    create_effect_step(play.card, effect)
}

/// `_has_ultimate`: o herói chegou ao nível 8.
fn level_8(play: &Play) -> bool {
    play.st.heroes[play.hero as usize].level >= 8
}

/// `_count_empty_spawn_points(...) >= 2` com o raio da carta.
fn two_empty_spawn_points(play: &Play, stats: CardStats) -> bool {
    count_empty_spawn_points(
        play.game,
        play.st,
        play.hero,
        stats.radius.unwrap_or(0),
        false,
    ) >= 2
}

fn set_self(play: &Play) -> Frame {
    Step::SetContextFlag {
        key: Key::SelfHero,
        value: Val::Entity(play.me),
    }
    .into()
}

/// Shield of Decay, Vampiric Shield, Aegis of Doom: `bonus` de defesa com 2 nascimentos vazios no
/// raio, na zona de batalha.
fn spawn_point_defense(play: &Play, stats: CardStats, bonus: i64) -> Vec<Frame> {
    if two_empty_spawn_points(play, stats) {
        vec![
            Step::SetContextFlag {
                key: Key::DefenseBonus,
                value: Val::Int(bonus),
            }
            .into(),
        ]
    } else {
        Vec::new()
    }
}

/// Dark Ritual, Darker Ritual: com 2 nascimentos vazios no raio, `coins` moedas.
fn ritual(play: &Play, stats: CardStats, coins: u8) -> Vec<Frame> {
    if !two_empty_spawn_points(play, stats) {
        return Vec::new();
    }
    vec![
        set_self(play),
        Step::GainCoins {
            hero_key: Key::SelfHero,
            amount: coins,
        }
        .into(),
    ]
}

/// Death Trap: um herói inimigo no raio ao lado de um nascimento vazio da zona de batalha
/// descarta uma carta. Os alvos válidos saem na montagem; os outros heróis inimigos entram na
/// lista de exclusão do filtro.
fn death_trap(play: &Play, stats: CardStats) -> Vec<Frame> {
    let radius = stats.radius.unwrap_or(0);
    let (game, st) = (play.game, play.st);
    if st.battle_zones.is_empty() {
        return Vec::new();
    }
    let Some(from) = st.pos[play.me as usize] else {
        return Vec::new();
    };
    let my_team = game.heroes[play.hero as usize].team;
    let from_hex = game.board.tile(from).hex;
    let (mut valid, mut excluded) = (false, Vec::new());
    for (h, hero) in game.heroes.iter().enumerate() {
        if hero.team == my_team {
            continue;
        }
        // `get_piece_ids`: cada peça no tabuleiro conta (o herói de várias peças dá uma por peça).
        for entity in st.piece_ids(game, h as u8) {
            let Some(at) = st.pos[entity as usize] else {
                continue;
            };
            let near =
                crate::engine::topology::distance(game, st, from_hex, game.board.tile(at).hex, &[])
                    <= radius;
            if near && adjacent_to_empty_spawn_in_battle_zone(game, st, at, play.hero) {
                valid = true;
            } else {
                excluded.push(Val::Entity(entity));
            }
        }
    }
    if !valid {
        return Vec::new();
    }
    let mut steps = Vec::new();
    if !excluded.is_empty() {
        steps.push(
            Step::SetContextFlag {
                key: Key::DeathTrapExclude,
                value: Val::List(excluded),
            }
            .into(),
        );
    }
    steps.push(
        SelectStep::unit(
            "Select an enemy hero to discard a card (Death Trap)",
            Key::DeathTrapVictim,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(radius),
                excluding(Key::DeathTrapExclude),
            ],
        )
        .into(),
    );
    steps.push(
        Step::ForceDiscard {
            victim_key: Key::DeathTrapVictim,
            immunity_source: None,
        }
        .into(),
    );
    steps
}

/// Littlefinger of Death, Finger of Death: escolhe entre atacar uma unidade ao lado ou um herói
/// no alcance com carta no descarte.
fn finger_of_death(stats: CardStats) -> Vec<Frame> {
    vec![
        SelectStep::number(
            "Choose attack mode",
            Key::FodChoice,
            &[(1, "Attack Adjacent Unit"), (2, "Attack Hero with Discard")],
        )
        .into(),
        check(Key::FodChoice, 1, Key::ChoseMelee),
        check(Key::FodChoice, 2, Key::ChoseRanged),
        active_if(Key::ChoseMelee, attack(stats.primary_value, 1)),
        active_if(Key::ChoseRanged, discard_hero_attack(stats)),
    ]
}

/// Middlefinger of Death: um dos dois ataques primeiro e, se quiser, o outro noutro alvo.
fn middlefinger_of_death(stats: CardStats) -> Vec<Frame> {
    let damage = stats.primary_value;
    vec![
        SelectStep::number(
            "Choose which attack first",
            Key::MfodChoice,
            &[
                (1, "Attack Adjacent Unit First"),
                (2, "Attack Hero with Discard First"),
            ],
        )
        .into(),
        check(Key::MfodChoice, 1, Key::ChoseMeleeFirst),
        check(Key::MfodChoice, 2, Key::ChoseRangedFirst),
        // Caminho A: o ataque ao lado primeiro.
        active_if(Key::ChoseMeleeFirst, attack(damage, 1)),
        active_if(
            Key::ChoseMeleeFirst,
            optional(SelectStep::unit(
                "Optionally target a hero in range with discard (Middlefinger of Death)",
                Key::MfodSecondVictim,
                vec![
                    Filter::UnitType(UnitKind::Hero),
                    Filter::enemy(),
                    Filter::within(stats.range),
                    has_discard(),
                    excluding(Key::VictimId),
                ],
            )),
        ),
        active_if(
            Key::MfodSecondVictim,
            AttackSequence {
                target_id_key: Some(Key::MfodSecondVictim),
                ..attack(damage, stats.range)
            },
        ),
        // Caminho B: o herói com descarte primeiro.
        active_if(Key::ChoseRangedFirst, discard_hero_attack(stats)),
        active_if(
            Key::ChoseRangedFirst,
            optional(SelectStep::unit(
                "Optionally target an adjacent unit (Middlefinger of Death)",
                Key::MfodRangedFirstSecondVictim,
                vec![Filter::within(1), Filter::enemy(), excluding(Key::VictimId)],
            )),
        ),
        active_if(
            Key::MfodRangedFirstSecondVictim,
            AttackSequence {
                target_id_key: Some(Key::MfodRangedFirstSecondVictim),
                ..attack(damage, 1)
            },
        ),
    ]
}

/// Dread Razor: ataca uma unidade ao lado; ao lado de um nascimento vazio da zona de batalha,
/// pode atacar uma unidade no alcance.
fn dread_razor(play: &Play, stats: CardStats) -> Vec<Frame> {
    let (game, st) = (play.game, play.st);
    let can_ranged = !st.battle_zones.is_empty()
        && st.pos[play.me as usize]
            .is_some_and(|at| adjacent_to_empty_spawn_in_battle_zone(game, st, at, play.hero));
    let damage = stats.primary_value;
    if !can_ranged {
        return vec![attack(damage, 1).into()];
    }
    vec![
        SelectStep::number(
            "Choose attack mode",
            Key::RazorChoice,
            &[(1, "Attack Adjacent Unit"), (2, "Attack Unit in Range")],
        )
        .into(),
        check(Key::RazorChoice, 1, Key::ChoseMelee),
        check(Key::RazorChoice, 2, Key::ChoseRanged),
        active_if(Key::ChoseMelee, attack(damage, 1)),
        active_if(Key::ChoseRanged, attack(damage, stats.range)),
    ]
}

/// A casa de destino do lacaio que a caveira move: a 1 casa dele, livre e não ao lado de Dodger.
fn skull_destination(prompt: &'static str, dest: Key, minion: Key) -> SelectStep {
    SelectStep::hex(
        prompt,
        dest,
        vec![
            Filter::Range(RangeFilter {
                max: Some(1),
                origin: UnitRef::Key(minion),
                ..Default::default()
            }),
            Filter::empty(),
            Filter::range(Some(2), Some(99)),
        ],
    )
}

fn skull_move(minion: Key, dest: Key) -> Step {
    Step::MoveUnit(MoveUnit {
        unit: UnitRef::Key(minion),
        destination_key: dest,
        range: 1,
        ..Default::default()
    })
}

/// Burning Skull: depois do ataque, move até 1 lacaio ao lado 1 casa, para uma casa fora do
/// alcance de quem a joga.
fn burning_skull(stats: CardStats) -> Vec<Frame> {
    vec![
        attack(stats.primary_value, stats.range).into(),
        optional(SelectStep::unit(
            "Select a minion adjacent to you to move",
            Key::SkullMinion,
            vec![
                Filter::within(1),
                Filter::UnitType(UnitKind::Minion),
                Filter::HasEmptyNeighbor,
            ],
        )),
        active_if(
            Key::SkullMinion,
            skull_destination(
                "Select destination (not adjacent to you)",
                Key::SkullDest,
                Key::SkullMinion,
            ),
        ),
        active_if(Key::SkullDest, skull_move(Key::SkullMinion, Key::SkullDest)),
    ]
}

/// Blazing Skull: como a Burning Skull, com até 2 lacaios.
fn blazing_skull(stats: CardStats) -> Vec<Frame> {
    vec![
        attack(stats.primary_value, stats.range).into(),
        optional(MultiSelect::units(
            "Select up to 2 minions adjacent to you to move ({}/{})",
            Key::SkullMinions,
            2,
            vec![Filter::within(1), Filter::UnitType(UnitKind::Minion)],
        )),
        ForEach::new(
            Key::SkullMinions,
            Key::CurrentSkullMinion,
            vec![
                Step::SetContextFlag {
                    key: Key::SkullDest,
                    value: Val::None,
                }
                .into(),
                optional(skull_destination(
                    "Select destination (not adjacent to you)",
                    Key::SkullDest,
                    Key::CurrentSkullMinion,
                )),
                active_if(
                    Key::SkullDest,
                    skull_move(Key::CurrentSkullMinion, Key::SkullDest),
                ),
            ],
        )
        .into(),
    ]
}

/// Necromancy, Necromastery: renasce um lacaio do time num nascimento amigo vazio da zona de
/// batalha, a até `max_range` casas. Sem lacaio na reserva, nada.
fn respawn(play: &Play, max_range: i32) -> Vec<Frame> {
    let team = play.game.heroes[play.hero as usize].team;
    let st = play.st;
    if !st.minions[team.index()]
        .iter()
        .any(|&m| st.pos[m as usize].is_none())
    {
        return Vec::new();
    }
    vec![
        RespawnMinionAtHex::lane_bound(
            team,
            vec![
                Filter::SpawnPointTeam { friendly: true },
                Filter::BattleZone,
                Filter::empty(),
                Filter::within(max_range),
            ],
        )
        .into(),
    ]
}

#[derive(Debug)]
pub struct Dodger;

impl HeroEffects for Dodger {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let steps = match id {
            "weakness" => vec![area_effect(
                play,
                stats,
                EffectType::AreaStatModifier,
                Some((Stat::Attack, -4)),
            )],
            // As três defesas só têm o gancho de defesa; a ultimate é passiva (as outras cartas a
            // leem ao montar os passos e os filtros de casa, `has_tide_of_darkness`).
            "shield_of_decay" | "vampiric_shield" | "aegis_of_doom" | "tide_of_darkness" => {
                Vec::new()
            }
            "dark_ritual" => ritual(play, stats, 1),
            "darker_ritual" => ritual(play, stats, 2),
            "death_trap" => death_trap(play, stats),
            "littlefinger_of_death" | "finger_of_death" => finger_of_death(stats),
            "middlefinger_of_death" => middlefinger_of_death(stats),
            "dread_razor" => dread_razor(play, stats),
            "burning_skull" => burning_skull(stats),
            "blazing_skull" => blazing_skull(stats),
            "enfeeblement" => vec![
                area_effect(
                    play,
                    stats,
                    EffectType::AreaStatModifier,
                    Some((Stat::Attack, -6)),
                ),
                area_effect(play, stats, EffectType::RepeatPrevention, None),
            ],
            "necromancy" => respawn(play, 1),
            "necromastery" => respawn(play, stats.radius.unwrap_or(0)),
            "darkest_ritual" => {
                // As duas cláusulas leem o herói em `self`: ele entra sempre, também sem moedas.
                let mut steps = vec![set_self(play)];
                if two_empty_spawn_points(play, stats) {
                    steps.push(
                        Step::GainCoins {
                            hero_key: Key::SelfHero,
                            amount: 2,
                        }
                        .into(),
                    );
                }
                if level_8(play) {
                    steps.push(
                        Step::GainItem {
                            hero_key: Key::SelfHero,
                            stat: Stat::Attack,
                            amount: 1,
                        }
                        .into(),
                    );
                }
                steps
            }
            _ => return None,
        };
        Some(steps)
    }

    fn defense_steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        match id {
            "shield_of_decay" | "vampiric_shield" => Some(spawn_point_defense(play, stats, 2)),
            "aegis_of_doom" => Some(spawn_point_defense(play, stats, 4)),
            _ => None,
        }
    }
}
