//! Efeitos de Wuk. Referência: `goa2/scripts/wuk_effects.py`.
//!
//! As fichas Tree ficam no fim da rodada (`TokenType::persists_end_of_round`) e são só 3: a
//! quarta faz o Wuk tirar uma do tabuleiro (`PlaceToken`). A ultimate (March of Nature) é a
//! passiva `AfterResolveCard`, abaixo.

use super::prelude::*;

/// `CheckContextConditionStep(input_key=..., operator="==", threshold=..., output_key=...)`.
fn chose(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Eq,
        threshold,
        output_key,
    }
    .into()
}

/// Uma ficha Tree a até `max` casas.
fn tree_within(max: i32) -> Vec<Filter> {
    vec![
        Filter::UnitType(UnitKind::Token),
        Filter::TokenType(Some(TokenType::Tree)),
        Filter::within(max),
    ]
}

fn select_tree(prompt: &'static str, output_key: Key, max: i32) -> SelectStep {
    SelectStep::new(
        TargetType::UnitOrToken,
        prompt,
        output_key,
        tree_within(max),
    )
}

/// Toss Away, Mighty Throw, Monstrous Throw: "Coloque uma ficha, ou uma unidade inimiga, ao seu
/// lado numa casa no alcance."
fn throw_steps(range: i32) -> Vec<Frame> {
    vec![
        SelectStep::new(
            TargetType::UnitOrToken,
            "Select a token or adjacent enemy unit to throw",
            Key::ThrowTarget,
            vec![
                Filter::within(1),
                Filter::Or(vec![Filter::UnitType(UnitKind::Token), Filter::enemy()]),
            ],
        )
        .into(),
        SelectStep::hex(
            "Select a space in range",
            Key::ThrowDest,
            vec![Filter::within(range), Filter::empty()],
        )
        .into(),
        Step::PlaceUnit {
            unit: UnitRef::Key(Key::ThrowTarget),
            destination_key: Key::ThrowDest,
            target_hex: None,
        }
        .into(),
    ]
}

/// Into the Canopy, Treetop Ride: "Escolha um: troque de lugar com uma ficha Tree no raio; ou
/// troque uma unidade aliada no raio com uma ficha Tree no raio."
fn canopy_choice_steps(me: EntityId, radius: i32) -> Vec<Frame> {
    let tree = |key: Key, gate: Key| {
        active_if(
            gate,
            select_tree("Select a Tree token in radius", key, radius),
        )
    };
    vec![
        SelectStep::number(
            "Choose one",
            Key::CanopyChoice,
            &[
                (1, "Swap with a Tree token"),
                (2, "Swap a friendly unit with a Tree token"),
            ],
        )
        .into(),
        chose(Key::CanopyChoice, 1, Key::CanopySelf),
        tree(Key::CanopyTreeSelf, Key::CanopySelf),
        active_if(
            Key::CanopyTreeSelf,
            Step::SwapUnits {
                unit_a: UnitRef::Id(me),
                unit_b: UnitRef::Key(Key::CanopyTreeSelf),
            },
        ),
        chose(Key::CanopyChoice, 2, Key::CanopyAlly),
        active_if(
            Key::CanopyAlly,
            SelectStep::unit(
                "Select a friendly unit in radius",
                Key::CanopyAllyUnit,
                vec![Filter::friendly(), Filter::within(radius)],
            ),
        ),
        tree(Key::CanopyTreeAlly, Key::CanopyAlly),
        active_if(
            Key::CanopyTreeAlly,
            Step::SwapUnits {
                unit_a: UnitRef::Key(Key::CanopyAllyUnit),
                unit_b: UnitRef::Key(Key::CanopyTreeAlly),
            },
        ),
    ]
}

/// Claim Dominance, Assert Dominance: "Nesta rodada, até N lacaios inimigos ao seu lado não
/// contam na batalha de lacaios." A duração é PASSIVE e não THIS_ROUND porque os efeitos da
/// rodada expiram antes da batalha; preso à carta, o efeito sai quando ela volta para a mão.
fn dominance_steps(play: &Play, cap: i32) -> Vec<Frame> {
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(play.me),
        affects: AffectsFilter::AllUnits, // o padrão do `EffectScope` (a visão mostra)
    };
    let effect = ActiveEffect {
        max_value: Some(cap as i16),
        is_active: true,
        ..ActiveEffect::new(
            EffectType::MinionBattleExclusion,
            scope,
            DurationType::Passive,
        )
    };
    vec![create_effect_step(play.card, effect)]
}

/// `_remove_tree_cost`: tirar uma ficha Tree no raio é o custo (sem ficha, a ação aborta).
fn remove_tree_cost(radius: i32) -> Vec<Frame> {
    vec![
        select_tree("Remove a Tree token in radius", Key::RetrieveTree, radius).into(),
        Step::RemoveToken {
            token: UnitRef::Key(Key::RetrieveTree),
        }
        .into(),
    ]
}

fn gated(gate: Option<Key>, f: impl Into<Frame>) -> Frame {
    match gate {
        Some(key) => active_if(key, f),
        None => f.into(),
    }
}

/// `_self_retrieve_steps`: o Wuk pode recuperar uma carta descartada.
fn self_retrieve_steps(gate: Option<Key>) -> Vec<Frame> {
    vec![
        gated(
            gate,
            optional(SelectStep::card(
                "You may retrieve a discarded card",
                Key::SelfRetrieveCard,
                CardContainer::Discard,
            )),
        ),
        active_if(
            Key::SelfRetrieveCard,
            Step::RetrieveCard {
                card_key: Key::SelfRetrieveCard,
                hero_key: None,
            },
        ),
    ]
}

/// `_friendly_retrieve_steps`: um herói aliado no raio recupera uma carta descartada (ele
/// escolhe qual).
fn friendly_retrieve_steps(radius: i32, gate: Option<Key>) -> Vec<Frame> {
    let ally = Some(HeroRef::Key(Key::FriendlyRetrieveAlly));
    vec![
        gated(
            gate,
            optional(SelectStep::unit(
                "Select a friendly hero in radius with a discarded card",
                Key::FriendlyRetrieveAlly,
                vec![
                    Filter::UnitType(UnitKind::Hero),
                    Filter::friendly(),
                    Filter::within(radius),
                    Filter::cards_in(CardContainer::Discard, Some(1), None),
                ],
            )),
        ),
        active_if(
            Key::FriendlyRetrieveAlly,
            SelectStep {
                context_hero: ally,
                override_player: ally,
                ..SelectStep::card(
                    "Select a card to retrieve",
                    Key::FriendlyRetrieveCard,
                    CardContainer::Discard,
                )
            },
        ),
        active_if(
            Key::FriendlyRetrieveCard,
            Step::RetrieveCard {
                card_key: Key::FriendlyRetrieveCard,
                hero_key: Some(Key::FriendlyRetrieveAlly),
            },
        ),
    ]
}

/// "Mire um herói ao seu lado."
fn adjacent_hero_select(output_key: Key, exclude: Option<Key>) -> SelectStep {
    let mut filters = vec![
        Filter::UnitType(UnitKind::Hero),
        Filter::enemy(),
        Filter::within(1),
    ];
    filters.extend(exclude.map(excluding));
    SelectStep::unit("Target an adjacent enemy hero", output_key, filters)
}

/// "Mire uma unidade no alcance ao lado de uma ficha Tree."
fn near_tree_select(output_key: Key, range: i32, exclude: Option<Key>) -> SelectStep {
    let mut filters = vec![
        Filter::enemy(),
        Filter::within(range),
        Filter::CountMatch {
            sub_filters: vec![
                Filter::TokenType(Some(TokenType::Tree)),
                Filter::near_candidate(1),
            ],
            min_count: 1,
            max_count: None,
            include_tokens: true,
        },
    ];
    filters.extend(exclude.map(excluding));
    SelectStep::unit(
        "Target a unit in range adjacent to a Tree token",
        output_key,
        filters,
    )
}

/// `ExcludeIdentityFilter(exclude_keys=[key])`.
fn excluding(key: Key) -> Filter {
    Filter::ExcludeIdentity {
        exclude_self: true,
        exclude_keys: vec![key],
    }
}

/// `_nw_attack`: o ataque à distância no alvo já escolhido (sem alvo, não acontece).
fn attack(target_key: Key, damage: i32, range: i32) -> Frame {
    active_if(
        target_key,
        AttackSequence {
            is_ranged: true,
            target_id_key: Some(target_key),
            ..AttackSequence::new(damage, range)
        },
    )
}

/// Nature's Protector, Nature's Guardian: "Escolha um: mire um herói ao seu lado; ou mire uma
/// unidade no alcance ao lado de uma ficha Tree."
fn nature_weapon_choose_one(damage: i32, range: i32) -> Vec<Frame> {
    vec![
        SelectStep::number(
            "Choose one",
            Key::NwChoice,
            &[
                (1, "Adjacent enemy hero"),
                (2, "Unit in range adjacent to a Tree token"),
            ],
        )
        .into(),
        chose(Key::NwChoice, 1, Key::NwMode1),
        chose(Key::NwChoice, 2, Key::NwMode2),
        active_if(Key::NwMode1, adjacent_hero_select(Key::NwTarget1, None)),
        attack(Key::NwTarget1, damage, 1),
        active_if(Key::NwMode2, near_tree_select(Key::NwTarget2, range, None)),
        attack(Key::NwTarget2, damage, range),
    ]
}

/// Nature's Champion: "Escolha um, ou os dois, em alvos diferentes", em qualquer ordem. O
/// jogador escolhe qual resolve primeiro; cada ataque é opcional.
fn natures_champion(damage: i32, range: i32) -> Vec<Frame> {
    let (hero_first, tree_first) = (Key::ChampHeroFirst, Key::ChampTreeFirst);
    vec![
        SelectStep::number(
            "Choose which attack to resolve first",
            Key::ChampOrder,
            &[
                (1, "Adjacent enemy hero first"),
                (2, "Unit in range adjacent to a Tree token first"),
            ],
        )
        .into(),
        chose(Key::ChampOrder, 1, hero_first),
        chose(Key::ChampOrder, 2, tree_first),
        active_if(
            hero_first,
            optional(adjacent_hero_select(Key::ChampH1, None)),
        ),
        attack(Key::ChampH1, damage, 1),
        active_if(
            hero_first,
            optional(near_tree_select(Key::ChampH2, range, Some(Key::ChampH1))),
        ),
        attack(Key::ChampH2, damage, range),
        active_if(
            tree_first,
            optional(near_tree_select(Key::ChampT2, range, None)),
        ),
        attack(Key::ChampT2, damage, range),
        active_if(
            tree_first,
            optional(adjacent_hero_select(Key::ChampT1, Some(Key::ChampT2))),
        ),
        attack(Key::ChampT1, damage, 1),
    ]
}

/// "Coloque uma ficha Tree no raio" (opcional): a escolha da casa e a ficha.
fn place_tree(hex_key: Key, radius: i32, gate: Option<Key>) -> [Frame; 2] {
    [
        gated(
            gate,
            optional(SelectStep::hex(
                "Place a Tree token in radius",
                hex_key,
                vec![Filter::within(radius), Filter::empty()],
            )),
        ),
        active_if(hex_key, PlaceToken::new(TokenType::Tree, hex_key)),
    ]
}

/// Tree Slam: "Escolha um: mire um lacaio ao seu lado; ou tire uma ficha Tree ao seu lado e
/// mire uma unidade no alcance."
fn tree_slam(damage: i32, range: i32) -> Vec<Frame> {
    vec![
        SelectStep::number(
            "Choose one",
            Key::SlamChoice,
            &[
                (1, "Target an adjacent minion"),
                (
                    2,
                    "Remove an adjacent Tree token, then target a unit in range",
                ),
            ],
        )
        .into(),
        chose(Key::SlamChoice, 1, Key::SlamMode1),
        active_if(
            Key::SlamMode1,
            SelectStep::unit(
                "Target an adjacent enemy minion",
                Key::SlamMinion,
                vec![
                    Filter::UnitType(UnitKind::Minion),
                    Filter::enemy(),
                    Filter::within(1),
                ],
            ),
        ),
        attack(Key::SlamMinion, damage, 1),
        chose(Key::SlamChoice, 2, Key::SlamMode2),
        active_if(
            Key::SlamMode2,
            select_tree("Remove an adjacent Tree token", Key::SlamTree, 1),
        ),
        active_if(
            Key::SlamTree,
            Step::RemoveToken {
                token: UnitRef::Key(Key::SlamTree),
            },
        ),
        active_if(
            Key::SlamMode2,
            SelectStep::unit(
                "Target a unit in range",
                Key::SlamTarget,
                vec![Filter::enemy(), Filter::within(range)],
            ),
        ),
        attack(Key::SlamTarget, damage, range),
    ]
}

/// Trample, Angry Stampede: "Se você andar em linha reta: pode ignorar obstáculos; cada herói
/// inimigo por quem passou descarta uma carta, ou é derrotado; derrote até N lacaios por quem
/// passou." O jogador escolhe antes entre o movimento comum e o atropelo em linha reta.
fn trample_steps(play: &Play, range: i32, minion_keys: &[Key]) -> Vec<Frame> {
    let Play { hero, me, .. } = *play;
    let crossed = || Filter::BetweenHexes {
        from_hex_key: Key::MoveOrigin,
        to_hex_key: Key::MoveDest,
    };
    let mut steps = vec![
        Step::RecordHex {
            unit: UnitRef::Id(me),
            output_key: Key::MoveOrigin,
        }
        .into(),
        SelectStep::number(
            "Choose how to move",
            Key::TrampleMode,
            &[(1, "Normal movement"), (2, "Straight-line Trample")],
        )
        .into(),
        chose(Key::TrampleMode, 1, Key::ChoseNormalMovement),
        chose(Key::TrampleMode, 2, Key::ChoseTrample),
        active_if(
            Key::ChoseNormalMovement,
            MoveSequence::new(hero, range, Key::MoveDest),
        ),
        active_if(
            Key::ChoseTrample,
            MoveSequence {
                pass_through: true,
                force_straight_line: true,
                ..MoveSequence::new(hero, range, Key::MoveDest)
            },
        ),
        // Todos os heróis inimigos atravessados, sem escolha (os imunes ficam de fora).
        active_if(
            Key::ChoseTrample,
            CountStep::collect(
                vec![crossed(), Filter::enemy(), Filter::UnitType(UnitKind::Hero)],
                Key::TrampleHeroes,
            ),
        ),
        ForEach::new(
            Key::TrampleHeroes,
            Key::TrampleHero,
            vec![
                Step::ForceDiscardOrDefeat {
                    victim_key: Key::TrampleHero,
                    immunity_source: None,
                }
                .into(),
            ],
        )
        .into(),
    ];
    // Os lacaios, um por escolha: derrotar um pode tirar a imunidade do pesado ao lado.
    for (i, &minion_key) in minion_keys.iter().enumerate() {
        steps.push(active_if(
            Key::ChoseTrample,
            optional(SelectStep::unit(
                "Defeat an enemy minion you moved through",
                minion_key,
                vec![
                    crossed(),
                    Filter::enemy(),
                    Filter::UnitType(UnitKind::Minion),
                    Filter::ExcludeIdentity {
                        exclude_self: true,
                        exclude_keys: minion_keys[..i].to_vec(),
                    },
                ],
            )),
        ));
        steps.push(active_if(
            minion_key,
            Step::DefeatUnit {
                victim: UnitRef::Key(minion_key),
                killer: Some(me),
                assist_multiplier: 1,
            },
        ));
    }
    steps
}

#[derive(Debug)]
pub struct Wuk;

impl HeroEffects for Wuk {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let radius = stats.radius.unwrap_or(0);
        let (damage, range) = (stats.primary_value, stats.range);
        let steps = match id {
            // `MightyThrowEffect` herda de `TossAwayEffect`.
            "toss_away" | "mighty_throw" => throw_steps(range),
            "monstrous_throw" => {
                let mut steps = throw_steps(range);
                steps.push(MayRepeat::once(throw_steps(range)).into());
                steps
            }
            "into_the_canopy" => canopy_choice_steps(play.me, radius),
            "treetop_ride" => vec![
                MayRepeat {
                    prompt: "Resolve a Canopy swap? ({}/{} done)",
                    ..MayRepeat::times(2, canopy_choice_steps(play.me, radius))
                }
                .into(),
            ],
            "claim_dominance" => dominance_steps(play, 1),
            "assert_dominance" => dominance_steps(play, 2),
            "gifts_of_nature" => {
                let mut steps = remove_tree_cost(radius);
                steps.extend(self_retrieve_steps(None));
                steps
            }
            "tree_of_plenty" => {
                let mut steps = remove_tree_cost(radius);
                steps.push(
                    SelectStep::number(
                        "Choose one",
                        Key::RetrieveChoice,
                        &[(1, "You retrieve"), (2, "A friendly hero retrieves")],
                    )
                    .into(),
                );
                steps.push(chose(Key::RetrieveChoice, 1, Key::RetrieveSelf));
                steps.push(chose(Key::RetrieveChoice, 2, Key::RetrieveFriendly));
                steps.extend(self_retrieve_steps(Some(Key::RetrieveSelf)));
                steps.extend(friendly_retrieve_steps(radius, Some(Key::RetrieveFriendly)));
                steps
            }
            "abundance" => {
                let mut steps = remove_tree_cost(radius);
                steps.extend(self_retrieve_steps(None));
                steps.extend(friendly_retrieve_steps(radius, None));
                steps
            }
            // As duas herdam de `_NatureWeaponEffect`.
            "natures_protector" | "natures_guardian" => nature_weapon_choose_one(damage, range),
            "natures_champion" => natures_champion(damage, range),
            "mystic_saplings" => {
                let keys = [Key::SaplingHex0, Key::SaplingHex1, Key::SaplingHex2];
                (0..3)
                    .flat_map(|i| place_tree(keys[i], radius, i.checked_sub(1).map(|p| keys[p])))
                    .collect()
            }
            "tree_slam" => tree_slam(damage, range),
            "trample" => trample_steps(play, damage, &[Key::TrampleMinion0]),
            "angry_stampede" => {
                trample_steps(play, damage, &[Key::TrampleMinion0, Key::TrampleMinion1])
            }
            // A ultimate é passiva e não sobrescreve `build_steps` (o padrão do Python é a lista
            // vazia); ninguém a joga como ação primária.
            "march_of_nature" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    /// March of Nature: "Cada vez que resolver uma carta, você pode colocar uma ficha Tree no
    /// raio."
    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "march_of_nature" {
            return None;
        }
        if trigger != Trigger::AfterResolveCard {
            return Some(Vec::new());
        }
        let radius = play.game.cards[play.card as usize]
            .radius_value
            .unwrap_or(0) as i32;
        Some(place_tree(Key::MarchTreeHex, radius, None).into())
    }
}
