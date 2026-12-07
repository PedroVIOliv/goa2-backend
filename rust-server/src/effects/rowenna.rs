//! Efeitos de Rowenna. Referência: `goa2/scripts/rowenna_effects.py`.

use super::prelude::*;
use crate::data::Stat;

/// `_attack_range` e `_attack_is_ranged`: com a ultimate (Fabled Lance, nível 8) todo ataque é
/// à distância, com alcance impresso 2 mais os bônus de alcance; sem ela, corpo a corpo.
fn lance(play: &Play) -> (i32, bool) {
    if play.st.heroes[play.hero as usize].level >= 8 {
        let range = crate::rules::computed_stat(play.game, play.st, play.me, Stat::Range, 2);
        (range, true)
    } else {
        (1, false)
    }
}

/// O ataque de toda carta vermelha: o alcance e o tipo saem da ultimate.
fn attack(play: &Play, damage: i32) -> AttackSequence {
    let (range, is_ranged) = lance(play);
    AttackSequence {
        is_ranged,
        ..AttackSequence::new(damage, range)
    }
}

/// O herói aliado no raio, com mais este filtro.
fn friendly_hero_in_radius(
    prompt: &'static str,
    key: Key,
    radius: Option<i32>,
    more: Option<Filter>,
) -> Frame {
    let mut filters = vec![
        Filter::UnitType(UnitKind::Hero),
        Filter::friendly(),
        Filter::range(None, radius),
    ];
    filters.extend(more);
    optional(SelectStep::unit(prompt, key, filters))
}

/// Token of Gratitude, Fair Share, Paragon of Grace: "Um herói aliado no raio ganha 1 moeda."
fn coin_steps(radius: Option<i32>) -> Vec<Frame> {
    vec![
        friendly_hero_in_radius(
            "Select a friendly hero in radius to gain 1 coin",
            Key::CoinTarget,
            radius,
            None,
        ),
        Step::GainCoins {
            hero_key: Key::CoinTarget,
            amount: 1,
        }
        .into(),
    ]
}

/// Feat of Bravery e Paragon of Valor: "Um herói aliado no raio pode recuperar uma carta
/// descartada." O aliado escolhe a carta.
fn ally_retrieve_steps(prompt: &'static str, radius: Option<i32>) -> Vec<Frame> {
    vec![
        friendly_hero_in_radius(
            prompt,
            Key::RetrieveAlly,
            radius,
            Some(Filter::cards_in(CardContainer::Discard, Some(1), None)),
        ),
        active_if(
            Key::RetrieveAlly,
            SelectStep {
                context_hero: Some(HeroRef::Key(Key::RetrieveAlly)),
                override_player: Some(HeroRef::Key(Key::RetrieveAlly)),
                ..SelectStep::card(
                    "Select a discarded card to retrieve",
                    Key::AllyRetrievedCard,
                    CardContainer::Discard,
                )
            },
        ),
        active_if(
            Key::RetrieveAlly,
            Step::RetrieveCard {
                card_key: Key::AllyRetrievedCard,
                hero_key: Some(Key::RetrieveAlly),
            },
        ),
    ]
}

/// O ataque, o que vem depois dele, e uma repetição em outro alvo com o mesmo depois.
fn attack_then_repeat(
    play: &Play,
    damage: i32,
    after: Vec<Frame>,
    repeat_prompt: &'static str,
) -> (Vec<Frame>, MayRepeat) {
    let mut steps: Vec<Frame> = vec![
        AttackSequence {
            target_output_key: Some(Key::VictimId1),
            ..attack(play, damage)
        }
        .into(),
    ];
    steps.extend(after.iter().cloned());
    let mut again: Vec<Frame> = vec![
        AttackSequence {
            target_output_key: Some(Key::VictimId2),
            target_filters: vec![Filter::ExcludeIdentity {
                exclude_self: true,
                exclude_keys: vec![Key::VictimId1],
            }],
            ..attack(play, damage)
        }
        .into(),
    ];
    again.extend(after);
    let repeat = MayRepeat {
        prompt: repeat_prompt,
        ..MayRepeat::once(again)
    };
    (steps, repeat)
}

/// Stand Guard, Protect the Weak, Defend the Innocent: "Troque de lugar com uma unidade aliada
/// no alcance que esteja ao lado de um herói inimigo, ou que tenha carta no descarte."
fn swap_steps(me: EntityId, range: i32) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Select a friendly unit to swap with",
            Key::SwapTarget,
            vec![
                Filter::friendly(),
                Filter::within(range),
                Filter::Or(vec![
                    Filter::Adjacency(&[Tag::Enemy, Tag::Hero]),
                    Filter::cards_in(CardContainer::Discard, Some(1), None),
                ]),
            ],
        )
        .into(),
        Step::SwapUnits {
            unit_a: UnitRef::Id(me),
            unit_b_key: Key::SwapTarget,
        }
        .into(),
    ]
}

/// Accept Surrender e Glorious Triumph: "Derrote um herói inimigo ao seu lado sem cartas na mão."
fn surrender_steps(me: EntityId, assist_multiplier: u8) -> Vec<Frame> {
    vec![
        SelectStep::unit(
            "Select an enemy hero with no cards in hand to defeat",
            Key::DefeatTarget,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(1),
                Filter::cards_in(CardContainer::Hand, None, Some(0)),
            ],
        )
        .into(),
        Step::DefeatUnit {
            victim: UnitRef::Key(Key::DefeatTarget),
            killer: Some(me),
            assist_multiplier,
        }
        .into(),
    ]
}

fn condition(input_key: Key, operator: Comparison, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator,
        threshold,
        output_key,
    }
    .into()
}

/// Opening Shots e Opening Volley: "Se você e um herói inimigo no raio não têm cartas no
/// descarte, esse herói descarta uma carta, se puder."
fn opening_shot_steps(radius: Option<i32>) -> Vec<Frame> {
    vec![
        Step::CountCards {
            hero: UnitRef::Actor,
            card_container: CardContainer::Discard,
            output_key: Key::ActorDiscardCount,
        }
        .into(),
        condition(
            Key::ActorDiscardCount,
            Comparison::Eq,
            0,
            Key::ActorDiscardEmpty,
        ),
        active_if(
            Key::ActorDiscardEmpty,
            SelectStep::unit(
                "Select an enemy hero with no discarded cards",
                Key::DiscardVictim,
                vec![
                    Filter::UnitType(UnitKind::Hero),
                    Filter::enemy(),
                    Filter::range(None, radius),
                    Filter::cards_in(CardContainer::Discard, None, Some(0)),
                ],
            ),
        ),
        active_if(
            Key::DiscardVictim,
            Step::ForceDiscard {
                victim_key: Key::DiscardVictim,
            },
        ),
    ]
}

/// As chaves e os textos de uma rodada de "escolha um e coloque um lacaio": mudam de carta para
/// carta e, no Grand Melee, de uma rodada para a outra.
struct Placing {
    choice: Key,
    chose_friendly: Key,
    target_hero: Key,
    friendly_minion: Key,
    friendly_dest: Key,
    chose_enemy: Key,
    enemy_minion: Key,
    enemy_dest: Key,
    /// O texto da seleção do lacaio aliado e o da do lacaio inimigo.
    minion_prompts: (&'static str, &'static str),
}

/// "Escolha um: coloque um lacaio aliado do raio ao lado daquele herói inimigo; ou coloque um
/// lacaio inimigo do raio ao seu lado."
fn choose_and_place(p: &Placing, radius: Option<i32>) -> Vec<Frame> {
    let adjacent_enemy_hero = || {
        vec![
            Filter::within(1),
            Filter::enemy(),
            Filter::UnitType(UnitKind::Hero),
        ]
    };
    let minion_in_radius = |team: Filter| {
        vec![
            Filter::UnitType(UnitKind::Minion),
            team,
            Filter::range(None, radius),
        ]
    };
    let place = |unit: Key, destination_key: Key| Step::PlaceUnit {
        unit: UnitRef::Key(unit),
        destination_key,
        target_hex: None,
    };
    vec![
        active_if(
            Key::HasAdjEnemyHero,
            optional(SelectStep::number(
                "Choose one",
                p.choice,
                &[
                    (1, "Place a friendly minion adjacent to enemy hero"),
                    (2, "Place an enemy minion adjacent to you"),
                ],
            )),
        ),
        // Ramo 1: um lacaio aliado ao lado do herói inimigo.
        condition(p.choice, Comparison::Eq, 1, p.chose_friendly),
        active_if(
            p.chose_friendly,
            SelectStep::unit(
                "Select the adjacent enemy hero",
                p.target_hero,
                adjacent_enemy_hero(),
            ),
        ),
        active_if(
            p.chose_friendly,
            SelectStep::unit(
                p.minion_prompts.0,
                p.friendly_minion,
                minion_in_radius(Filter::friendly()),
            ),
        ),
        active_if(
            p.chose_friendly,
            SelectStep::hex(
                "Select a space adjacent to the enemy hero",
                p.friendly_dest,
                vec![
                    Filter::Range(RangeFilter {
                        max: Some(1),
                        origin: UnitRef::Key(p.target_hero),
                        ..Default::default()
                    }),
                    Filter::empty(),
                ],
            ),
        ),
        active_if(p.chose_friendly, place(p.friendly_minion, p.friendly_dest)),
        // Ramo 2: um lacaio inimigo ao seu lado.
        condition(p.choice, Comparison::Eq, 2, p.chose_enemy),
        active_if(
            p.chose_enemy,
            SelectStep::unit(
                p.minion_prompts.1,
                p.enemy_minion,
                minion_in_radius(Filter::enemy()),
            ),
        ),
        active_if(
            p.chose_enemy,
            SelectStep::hex(
                "Select a space adjacent to you",
                p.enemy_dest,
                vec![Filter::within(1), Filter::empty()],
            ),
        ),
        active_if(p.chose_enemy, place(p.enemy_minion, p.enemy_dest)),
    ]
}

/// Close Quarters, Melee, Grand Melee: o movimento e "se você está ao lado de um herói inimigo".
fn move_then_check(hero: u8, range: i32) -> Vec<Frame> {
    vec![
        Step::MoveSequence {
            unit: hero,
            range,
            range_stat: false,
            destination_key: Key::TargetHex,
        }
        .into(),
        CountStep::units(
            vec![
                Filter::within(1),
                Filter::enemy(),
                Filter::UnitType(UnitKind::Hero),
            ],
            Key::AdjEnemyHeroCount,
        )
        .into(),
        condition(
            Key::AdjEnemyHeroCount,
            Comparison::Ge,
            1,
            Key::HasAdjEnemyHero,
        ),
    ]
}

const CLOSE_QUARTERS: Placing = Placing {
    choice: Key::MeleeChoice,
    chose_friendly: Key::ChosePlaceFriendly,
    target_hero: Key::TargetEnemyHero,
    friendly_minion: Key::PlaceMinion1,
    friendly_dest: Key::PlaceDest1,
    chose_enemy: Key::ChosePlaceEnemy,
    enemy_minion: Key::PlaceMinion2,
    enemy_dest: Key::PlaceDest2,
    minion_prompts: (
        "Select a friendly minion in radius to place",
        "Select an enemy minion in radius to place",
    ),
};

const GRAND_MELEE_PROMPTS: (&str, &str) = (
    "Select a friendly minion in radius",
    "Select an enemy minion in radius",
);

/// `_build_choose_and_place(hero, stats, "a")` e `"b"`.
const GRAND_MELEE: [Placing; 2] = [
    Placing {
        choice: Key::MeleeChoiceA,
        chose_friendly: Key::ChoseFriendlyA,
        target_hero: Key::TargetHeroA,
        friendly_minion: Key::PlaceMinA,
        friendly_dest: Key::PlaceDestA,
        chose_enemy: Key::ChoseEnemyA,
        enemy_minion: Key::PlaceEminA,
        enemy_dest: Key::PlaceEdestA,
        minion_prompts: GRAND_MELEE_PROMPTS,
    },
    Placing {
        choice: Key::MeleeChoiceB,
        chose_friendly: Key::ChoseFriendlyB,
        target_hero: Key::TargetHeroB,
        friendly_minion: Key::PlaceMinB,
        friendly_dest: Key::PlaceDestB,
        chose_enemy: Key::ChoseEnemyB,
        enemy_minion: Key::PlaceEminB,
        enemy_dest: Key::PlaceEdestB,
        minion_prompts: GRAND_MELEE_PROMPTS,
    },
];

/// As cartas de Rowenna.
#[derive(Debug)]
pub struct Rowenna;

impl HeroEffects for Rowenna {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let Play { hero, me, .. } = *play;
        let damage = stats.primary_value;
        let steps = match id {
            // `FairShareEffect` herda de `TokenOfGratitudeEffect`.
            "token_of_gratitude" | "fair_share" => {
                let mut steps: Vec<Frame> = vec![attack(play, damage).into()];
                steps.extend(coin_steps(stats.radius));
                steps
            }
            "paragon_of_grace" => {
                let (mut steps, repeat) = attack_then_repeat(
                    play,
                    damage,
                    coin_steps(stats.radius),
                    "May repeat once on a different target? ({}/{} done)",
                );
                steps.push(repeat.into());
                steps
            }
            "feat_of_bravery" => {
                let mut steps: Vec<Frame> = vec![attack(play, damage).into()];
                steps.extend(ally_retrieve_steps(
                    "Select a friendly hero in radius to retrieve a discarded card",
                    stats.radius,
                ));
                steps
            }
            "paragon_of_valor" => {
                let (mut steps, repeat) = attack_then_repeat(
                    play,
                    damage,
                    ally_retrieve_steps(
                        "A friendly hero in radius may retrieve a discarded card",
                        stats.radius,
                    ),
                    "Repeat on a different target? ({}/{} done)",
                );
                // "Se recuperar": a repetição só é oferecida se um aliado foi escolhido.
                steps.push(active_if(Key::RetrieveAlly, repeat));
                steps
            }
            // `ProtectTheWeakEffect` herda de `StandGuardEffect`.
            "stand_guard" | "protect_the_weak" => swap_steps(me, stats.range),
            "defend_the_innocent" => {
                let mut steps = swap_steps(me, stats.range);
                steps.push(optional(SelectStep::card(
                    "You may retrieve a discarded card",
                    Key::RetrievedCard,
                    CardContainer::Discard,
                )));
                steps.push(active_if(
                    Key::RetrievedCard,
                    Step::RetrieveCard {
                        card_key: Key::RetrievedCard,
                        hero_key: None,
                    },
                ));
                steps
            }
            "accept_surrender" => surrender_steps(me, 1),
            // "Seus heróis aliados ganham o triplo das moedas de assistência."
            "glorious_triumph" => surrender_steps(me, 3),
            "opening_shots" => opening_shot_steps(stats.radius),
            "opening_volley" => {
                let mut steps = opening_shot_steps(stats.radius);
                steps.push(
                    MayRepeat {
                        prompt: "May repeat once? ({}/{} done)",
                        ..MayRepeat::once(opening_shot_steps(stats.radius))
                    }
                    .into(),
                );
                steps
            }
            // `MeleeEffect` herda de `CloseQuartersEffect`.
            "close_quarters" | "melee" => {
                let mut steps = move_then_check(hero, damage);
                steps.extend(choose_and_place(&CLOSE_QUARTERS, stats.radius));
                steps
            }
            // "Escolha até duas vezes": duas rodadas opcionais, sem repetição.
            "grand_melee" => {
                let mut steps = move_then_check(hero, damage);
                for round in &GRAND_MELEE {
                    steps.extend(choose_and_place(round, stats.radius));
                }
                steps
            }
            "code_of_chivalry" => {
                let (range, _) = lance(play);
                vec![
                    SelectStep::unit(
                        "Target a unit adjacent to you",
                        Key::VictimId,
                        vec![Filter::within(range), Filter::enemy()],
                    )
                    .into(),
                    Step::CheckUnitType {
                        unit: UnitRef::Key(Key::VictimId),
                        expected: UnitKind::Hero,
                        output_key: Key::TargetIsHero,
                    }
                    .into(),
                    // Antes do ataque: se o alvo é herói, os dois podem recuperar. O alvo primeiro.
                    active_if(
                        Key::TargetIsHero,
                        optional(SelectStep {
                            context_hero: Some(HeroRef::Key(Key::VictimId)),
                            override_player: Some(HeroRef::Key(Key::VictimId)),
                            ..SelectStep::card(
                                "You may retrieve a discarded card",
                                Key::TargetRetrievedCard,
                                CardContainer::Discard,
                            )
                        }),
                    ),
                    active_if(
                        Key::TargetRetrievedCard,
                        Step::RetrieveCard {
                            card_key: Key::TargetRetrievedCard,
                            hero_key: Some(Key::VictimId),
                        },
                    ),
                    active_if(
                        Key::TargetIsHero,
                        optional(SelectStep::card(
                            "You may retrieve a discarded card",
                            Key::ActorRetrievedCard,
                            CardContainer::Discard,
                        )),
                    ),
                    active_if(
                        Key::ActorRetrievedCard,
                        Step::RetrieveCard {
                            card_key: Key::ActorRetrievedCard,
                            hero_key: None,
                        },
                    ),
                    AttackSequence {
                        target_id_key: Some(Key::VictimId),
                        ..attack(play, damage)
                    }
                    .into(),
                ]
            }
            "throw_the_gauntlet" => vec![
                SelectStep::unit(
                    "Select an enemy hero in range",
                    Key::TargetHero,
                    vec![
                        Filter::UnitType(UnitKind::Hero),
                        Filter::enemy(),
                        Filter::within(stats.range),
                    ],
                )
                .into(),
                SelectStep::hex(
                    "Select a space in range adjacent to the enemy hero",
                    Key::GauntletDest,
                    vec![
                        Filter::within(stats.range),
                        Filter::empty(),
                        Filter::AdjacencyToContext {
                            target_key: Key::TargetHero,
                        },
                    ],
                )
                .into(),
                Step::PlaceUnit {
                    unit: UnitRef::Id(me),
                    destination_key: Key::GauntletDest,
                    target_hex: None,
                }
                .into(),
                // O herói inimigo pode mover 1 casa: a escolha é dele.
                optional(SelectStep {
                    override_player: Some(HeroRef::Key(Key::TargetHero)),
                    ..SelectStep::hex(
                        "You may move 1 space (Rowenna gains 2 coins if you do)",
                        Key::EnemyMoveDest,
                        vec![
                            Filter::Range(RangeFilter {
                                max: Some(1),
                                origin: UnitRef::Key(Key::TargetHero),
                                ..Default::default()
                            }),
                            Filter::empty(),
                            Filter::MovementPath {
                                range: 1,
                                unit: UnitRef::Key(Key::TargetHero),
                                pass_through: false,
                            },
                        ],
                    )
                }),
                active_if(
                    Key::EnemyMoveDest,
                    MoveUnit {
                        unit: UnitRef::Key(Key::TargetHero),
                        destination_key: Key::EnemyMoveDest,
                        range: 1,
                        ..Default::default()
                    },
                ),
                // Se ele moveu, Rowenna ganha 2 moedas.
                Step::SetContextFlag {
                    key: Key::RowennaId,
                    value: Val::Entity(me),
                }
                .into(),
                active_if(
                    Key::EnemyMoveDest,
                    Step::GainCoins {
                        hero_key: Key::RowennaId,
                        amount: 2,
                    },
                ),
            ],
            // A ultimate não tem passos: cada ataque consulta `lance`.
            "fabled_lance" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }
}
