//! Efeitos do Emmitt. Referência: `goa2/scripts/emmitt_effects.py`.
//!
//! Os ataques que defendem com iniciativa (`defense_uses_initiative`), a inversão de iniciativa do
//! Reverse Time, as fichas Glitch (lotes de colocação com espaçamento mínimo e limpeza no fim do
//! turno), as cartas que olham o que o herói resolveu ou onde as unidades estavam na virada do
//! turno, e o Time Capsule, que devolve o descarte do turno. A ultimate (duas cartas por turno)
//! mora em `phases.rs`: o efeito dela não tem passos.

use super::prelude::*;
use crate::engine::active::AffectsFilter;
use crate::engine::steps::markers::{OptIn, PlaceTokenBatch, SlotRule, TokenBatch};
use crate::engine::steps::utility::CountStep;

/// `GLITCH_SPACING`: a distância mínima (geométrica) entre duas fichas do mesmo lote.
const GLITCH_SPACING: i32 = 3;

/// Quantas cartas de um time cabem no Time Capsule: o maior jogo tem 10 heróis, 5 por time.
const MAX_ELIGIBLE: usize = 5;

/// `_glitch_slot_filters`/`PlaceTokenBatchStep`: o lote de Glitch de cada carta. O raio fica no
/// contexto (`radius_key`), porque os itens o mudam.
macro_rules! glitch_batch {
    ($radius:expr, $placed:expr, $opt_in:expr, [$($hex:expr),+]) => {
        TokenBatch {
            token_type: TokenType::Glitch,
            hex_keys: &[$($hex),+],
            rule: SlotRule::Spaced {
                radius_key: $radius,
                gap: GLITCH_SPACING,
            },
            opt_in: $opt_in,
            placed_flag: Some($placed),
        }
    };
}

/// "Posso colocar 3 fichas?" do Flashback (o "se você fizer" do texto).
const fn flashback_opt_in(prompt: &'static str) -> Option<OptIn> {
    Some(OptIn {
        prompt,
        choice: Key::GlitchOptin,
        go: Key::GlitchGo,
    })
}

static FLASHBACK: TokenBatch = glitch_batch!(
    Key::GlitchRadius,
    Key::GlitchPlaced,
    flashback_opt_in("Place 3 Glitch tokens in radius?"),
    [Key::GlitchHex0, Key::GlitchHex1, Key::GlitchHex2]
);
static DEJA_VU: TokenBatch = glitch_batch!(
    Key::GlitchRadius,
    Key::GlitchPlaced,
    flashback_opt_in("Place 2 Glitch tokens in radius?"),
    [Key::GlitchHex0, Key::GlitchHex1]
);
static UNSTABLE_ATTACK: TokenBatch = glitch_batch!(
    Key::UtRadius,
    Key::UtPlaced,
    None,
    [Key::UtHex0, Key::UtHex1]
);
static UNSTABLE_DEFENSE: TokenBatch = glitch_batch!(
    Key::UtRadius,
    Key::UtPlaced,
    None,
    [Key::UtHex0, Key::UtHex1, Key::UtHex2]
);

fn check(input_key: Key, threshold: i64, output_key: Key) -> Frame {
    Step::CheckContextCondition {
        input_key,
        operator: Comparison::Eq,
        threshold,
        output_key,
    }
    .into()
}

fn set_flag(key: Key, value: Val) -> Frame {
    Step::SetContextFlag { key, value }.into()
}

/// `HeroRef::Key(key)`: o herói guardado na chave responde.
fn answered_by(key: Key) -> Option<HeroRef> {
    Some(HeroRef::Key(key))
}

/// `_InitiativeAsDefenseAttack`: ataque ao lado em que quem defende usa a iniciativa no lugar da
/// defesa (`range_val=1` fixo).
fn initiative_attack(stats: CardStats) -> Vec<Frame> {
    vec![
        AttackSequence {
            defense_uses_initiative: true,
            ..AttackSequence::new(stats.primary_value, 1)
        }
        .into(),
    ]
}

/// `ReverseTimeEffect`: ataque ao lado e, depois dele, a inversão de iniciativa do turno seguinte.
fn reverse_time(play: &Play, stats: CardStats) -> Vec<Frame> {
    let effect = ActiveEffect {
        is_active: true,
        ..ActiveEffect::new(
            EffectType::ReversedInitiative,
            EffectScope {
                shape: Shape::Global,
                range: 0,
                origin: None,
                affects: AffectsFilter::AllUnits,
            },
            DurationType::NextTurn,
        )
    };
    vec![
        AttackSequence::new(stats.primary_value, 1).into(),
        create_effect_step(play.card, effect),
    ]
}

/// `TimeCapsuleEffect._build_retrieval_steps`: quem pode (o Emmitt sempre, os aliados no raio) e
/// tem descarte neste turno escolhe, tudo ou nada, devolver o descarte do turno. A lista de quem
/// pode e as cartas de cada um saem na hora de montar, como no Python; o Emmitt decide primeiro.
fn retrieval(play: &Play, stats: CardStats, only_if: Option<Key>) -> Vec<Frame> {
    let (game, st) = (play.game, play.st);
    let radius = stats.radius.unwrap_or(0);
    let my_team = game.heroes[play.hero as usize].team;
    let my_pos = st.pos[play.me as usize];
    let mut eligible: Vec<u8> = Vec::new();
    for (h, hero) in game.heroes.iter().enumerate() {
        let h = h as u8;
        if hero.team != my_team || st.heroes[h as usize].turn_discards.is_empty() {
            continue;
        }
        if h == play.hero {
            eligible.push(h);
            continue;
        }
        let (Some(me), true) = (my_pos, radius > 0) else {
            continue;
        };
        // `any(... for piece_id in get_piece_ids(hid))`: basta uma peça no raio.
        let me_hex = game.board.tile(me).hex;
        if st.piece_ids(game, h).into_iter().any(|p| {
            st.pos[p as usize].is_some_and(|at| {
                crate::engine::topology::distance(game, st, me_hex, game.board.tile(at).hex, &[])
                    <= radius
            })
        }) {
            eligible.push(h);
        }
    }
    // "Você" decide primeiro; a ordenação é estável, os aliados seguem a ordem do time.
    eligible.sort_by_key(|h| *h != play.hero);
    eligible.truncate(MAX_ELIGIBLE);
    let gate = |f: Frame| match only_if {
        Some(key) => active_if(key, f),
        None => f,
    };
    let mut steps: Vec<Frame> = Vec::new();
    for h in eligible {
        let cards: Vec<Val> = st.heroes[h as usize]
            .turn_discards
            .iter()
            .map(|c| Val::Card(*c))
            .collect();
        steps.push(gate(set_flag(Key::TcHero, Val::Entity(st.hero_entity(h)))));
        steps.push(gate(set_flag(Key::TcCards, Val::List(cards))));
        steps.push(gate(
            SelectStep {
                override_player: answered_by(Key::TcHero),
                ..SelectStep::number(
                    "Time Capsule: retrieve all cards you discarded this turn?",
                    Key::TcChoice,
                    &[(1, "Retrieve all"), (0, "Decline")],
                )
            }
            .into(),
        ));
        steps.push(gate(check(Key::TcChoice, 1, Key::TcYes)));
        steps.push(active_if(
            Key::TcYes,
            ForEach::new(
                Key::TcCards,
                Key::TcCard,
                vec![
                    Step::RetrieveCard {
                        card_key: Key::TcCard,
                        hero_key: Some(Key::TcHero),
                    }
                    .into(),
                ],
            ),
        ));
    }
    steps
}

/// `FutureProofEffect`: "escolha um": o Time Capsule, ou a imunidade de um raio móvel (o Emmitt
/// fica de fora) pelo resto do turno.
fn future_proof(play: &Play, stats: CardStats) -> Vec<Frame> {
    let mut steps: Vec<Frame> = vec![
        SelectStep::number(
            "Future Proof: choose one",
            Key::FpChoice,
            &[
                (
                    1,
                    "Retrieve cards discarded this turn (you + allies in radius)",
                ),
                (
                    2,
                    "This turn: friendly heroes in radius are immune to enemy actions",
                ),
            ],
        )
        .into(),
        check(Key::FpChoice, 1, Key::FpRetrieve),
        check(Key::FpChoice, 2, Key::FpImmunity),
    ];
    steps.extend(retrieval(play, stats, Some(Key::FpRetrieve)));
    let effect = ActiveEffect {
        is_active: true,
        ..ActiveEffect::new(
            EffectType::ImmunityEnemyActions,
            EffectScope {
                shape: Shape::Radius,
                range: stats.radius.unwrap_or(0),
                origin: Some(play.me),
                affects: AffectsFilter::FriendlyHeroes,
            },
            DurationType::ThisTurn,
        )
    };
    steps.push(active_if(
        Key::FpImmunity,
        create_effect_step(play.card, effect),
    ));
    steps
}

/// `_glitch_cleanup_step`: "no fim do turno, tire todas as fichas Glitch": um relógio de
/// `THIS_TURN` cujos passos finais varrem as fichas do tabuleiro.
fn glitch_cleanup(play: &Play) -> Frame {
    let effect = ActiveEffect {
        is_active: true,
        finishing_steps: vec![
            Step::CollectUnits(Box::new(CountStep {
                target: TargetType::UnitOrToken,
                filters: vec![
                    Filter::UnitType(UnitKind::Token),
                    Filter::TokenType(Some(TokenType::Glitch)),
                ],
                output_key: Key::GlitchCleanupIds,
                skip_immunity_filter: false,
                skip_self_filter: true,
            }))
            .into(),
            ForEach::new(
                Key::GlitchCleanupIds,
                Key::GlitchCleanupId,
                vec![
                    Step::RemoveToken {
                        token: UnitRef::Key(Key::GlitchCleanupId),
                    }
                    .into(),
                ],
            )
            .into(),
        ],
        ..ActiveEffect::new(
            EffectType::DelayedTrigger,
            EffectScope {
                shape: Shape::Global,
                range: 0,
                origin: None,
                affects: AffectsFilter::AllUnits,
            },
            DurationType::ThisTurn,
        )
    };
    create_effect_step(play.card, effect)
}

/// `FlashbackEffect`/`DejaVuEffect`: ataque ao lado; depois, se você quiser, as fichas no raio, e
/// com elas na mesa um herói inimigo no raio (até um) troca com a ficha que ELE escolher.
fn flashback(play: &Play, stats: CardStats, batch: &'static TokenBatch) -> Vec<Frame> {
    let radius = stats.radius.unwrap_or(0);
    vec![
        AttackSequence::new(stats.primary_value, 1).into(),
        set_flag(Key::GlitchRadius, Val::Int(i64::from(radius))),
        optional(PlaceTokenBatch { batch }),
        active_if(
            Key::GlitchPlaced,
            optional(SelectStep::unit(
                "Up to 1 enemy hero in radius swaps with a Glitch token",
                Key::GlitchVictim,
                vec![
                    Filter::UnitType(UnitKind::Hero),
                    Filter::enemy(),
                    Filter::within(radius),
                ],
            )),
        ),
        active_if(
            Key::GlitchVictim,
            SelectStep {
                skip_self_filter: true,
                override_player: answered_by(Key::GlitchVictim),
                ..SelectStep::new(
                    TargetType::UnitOrToken,
                    "Choose the Glitch token to swap with",
                    Key::GlitchSwapToken,
                    vec![
                        Filter::UnitType(UnitKind::Token),
                        Filter::TokenType(Some(TokenType::Glitch)),
                    ],
                )
            },
        ),
        active_if(
            Key::GlitchSwapToken,
            Step::SwapUnits {
                unit_a: UnitRef::Key(Key::GlitchVictim),
                unit_b: UnitRef::Key(Key::GlitchSwapToken),
            },
        ),
        glitch_cleanup(play),
    ]
}

/// `UnstableTimelineEffect._timeline_steps`: as fichas, um herói inimigo (o Emmitt escolhe qual)
/// que escolhe uma delas, e o Emmitt troca de lugar com a ficha escolhida.
fn unstable_timeline(play: &Play, stats: CardStats, batch: &'static TokenBatch) -> Vec<Frame> {
    vec![
        set_flag(
            Key::UtRadius,
            Val::Int(i64::from(stats.radius.unwrap_or(0))),
        ),
        PlaceTokenBatch { batch }.into(),
        SelectStep {
            skip_immunity_filter: true,
            ..SelectStep::unit(
                "Choose the enemy hero who will pick a Glitch token",
                Key::UtChooser,
                vec![Filter::UnitType(UnitKind::Hero), Filter::enemy()],
            )
        }
        .into(),
        active_if(
            Key::UtChooser,
            SelectStep {
                override_player: answered_by(Key::UtChooser),
                ..SelectStep::new(
                    TargetType::UnitOrToken,
                    "Choose one of the Glitch tokens",
                    Key::UtToken,
                    vec![
                        Filter::UnitType(UnitKind::Token),
                        Filter::TokenType(Some(TokenType::Glitch)),
                    ],
                )
            },
        ),
        active_if(
            Key::UtToken,
            Step::SwapUnits {
                unit_a: UnitRef::Id(play.me),
                unit_b: UnitRef::Key(Key::UtToken),
            },
        ),
        glitch_cleanup(play),
    ]
}

/// `TimeSnareEffect`: um herói inimigo no alcance que já resolveu uma carta neste turno descarta
/// uma carta, se puder (Time Bomb: ou é derrotado).
fn discard_resolved_enemy(stats: CardStats, or_defeat: bool) -> Vec<Frame> {
    let victim_key = Key::TimeVictim;
    let discard = if or_defeat {
        Step::ForceDiscardOrDefeat {
            victim_key,
            immunity_source: None,
        }
    } else {
        Step::ForceDiscard {
            victim_key,
            immunity_source: None,
        }
    };
    vec![
        SelectStep::unit(
            "Select an enemy hero who has already resolved a card this turn",
            victim_key,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(stats.range),
                Filter::HasResolvedCard,
            ],
        )
        .into(),
        discard.into(),
    ]
}

/// `_StraightLineShoveMixin`: "mova um herói inimigo no alcance, que ficou no mesmo lugar desde o
/// turno passado, 2 casas em linha reta". `gate` liga os passos (a escolha do Back to the Future).
fn straight_line_shove(stats: CardStats, gate: Option<Key>) -> Vec<Frame> {
    let steps: Vec<Frame> = vec![
        SelectStep::unit(
            "Select an enemy hero who remained in the same space since the last turn",
            Key::ShoveVictim,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(stats.range),
                Filter::RemainedInPlace,
                Filter::CanBeMovedByActor,
                Filter::HasStraightLineDestination {
                    distance: 2,
                    max_distance: None,
                    pass_through: false,
                },
            ],
        )
        .into(),
        SelectStep::hex(
            "Move them 2 spaces in a straight line",
            Key::ShoveDest,
            vec![
                Filter::Range(RangeFilter {
                    min: Some(2),
                    max: Some(2),
                    origin: UnitRef::Key(Key::ShoveVictim),
                    ..Default::default()
                }),
                Filter::StraightLinePath {
                    origin: None,
                    origin_key: Some(Key::ShoveVictim),
                    pass_through: false,
                },
                Filter::empty(),
            ],
        )
        .into(),
        MoveUnit {
            unit: UnitRef::Key(Key::ShoveVictim),
            destination_key: Key::ShoveDest,
            range: 2,
            force_straight_line: true,
            ..Default::default()
        }
        .into(),
    ];
    match gate {
        Some(key) => steps.into_iter().map(|f| active_if(key, f)).collect(),
        None => steps,
    }
}

/// `BackToTheFutureEffect`: "escolha um": devolver uma unidade no alcance à casa em que ela
/// estava na virada do turno, ou o empurrão do Fast Forward.
fn back_to_the_future(stats: CardStats) -> Vec<Frame> {
    let mut steps: Vec<Frame> = vec![
        SelectStep::number(
            "Choose one",
            Key::BttfChoice,
            &[
                (
                    1,
                    "Place a unit in range into the space where it was at the start of this turn",
                ),
                (
                    2,
                    "Move an enemy hero in range, who remained in the same space, 2 spaces in a straight line",
                ),
            ],
        )
        .into(),
        check(Key::BttfChoice, 1, Key::BttfRecall),
        check(Key::BttfChoice, 2, Key::BttfShove),
        active_if(
            Key::BttfRecall,
            SelectStep::unit(
                "Place a unit into the space where it was at the start of this turn",
                Key::BttfTarget,
                vec![
                    Filter::within(stats.range),
                    Filter::ExcludeIdentity {
                        exclude_self: true,
                        exclude_keys: Vec::new(),
                    },
                    Filter::HasTurnStartPosition,
                ],
            ),
        ),
        active_if(
            Key::BttfRecall,
            Step::ResolveTurnStartHex {
                unit_key: Key::BttfTarget,
                output_key: Key::BttfTargetHex,
            },
        ),
        active_if(
            Key::BttfRecall,
            Step::PlaceUnit {
                unit: UnitRef::Key(Key::BttfTarget),
                destination_key: Key::BttfTargetHex,
                target_hex: None,
            },
        ),
    ];
    steps.extend(straight_line_shove(stats, Some(Key::BttfShove)));
    steps
}

/// `TimeLoopEffect._swap_position_steps`: trocar de lugar com um herói inimigo no alcance que já
/// resolveu uma carta neste turno.
fn swap_position(play: &Play, stats: CardStats, gate: Option<Key>) -> Vec<Frame> {
    let steps: Vec<Frame> = vec![
        SelectStep::unit(
            "Swap with an enemy hero who has already resolved a card this turn",
            Key::TimeLoopTarget,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(stats.range),
                Filter::HasResolvedCard,
            ],
        )
        .into(),
        Step::SwapUnits {
            unit_a: UnitRef::Id(play.me),
            unit_b: UnitRef::Key(Key::TimeLoopTarget),
        }
        .into(),
    ];
    match gate {
        Some(key) => steps.into_iter().map(|f| active_if(key, f)).collect(),
        None => steps,
    }
}

/// `TimeWarpEffect`: "escolha um": a troca de lugar do Time Loop, ou um herói inimigo no alcance
/// troca a carta que ainda não resolveu por uma das que já resolveu (ele escolhe qual).
fn time_warp(play: &Play, stats: CardStats) -> Vec<Frame> {
    let mut steps: Vec<Frame> = vec![
        SelectStep::number(
            "Time Warp: choose one",
            Key::TimeWarpChoice,
            &[
                (
                    1,
                    "Swap positions with an enemy hero who has already resolved a card",
                ),
                (
                    2,
                    "An enemy hero swaps their unresolved card with a resolved card",
                ),
            ],
        )
        .into(),
        check(Key::TimeWarpChoice, 1, Key::TimeWarpPositions),
        check(Key::TimeWarpChoice, 2, Key::TimeWarpCards),
    ];
    steps.extend(swap_position(play, stats, Some(Key::TimeWarpPositions)));
    steps.push(active_if(
        Key::TimeWarpCards,
        SelectStep::unit(
            "Select an enemy hero to swap their unresolved card",
            Key::TimeWarpVictim,
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(stats.range),
                Filter::HasUnresolvedCard,
                Filter::cards_in(CardContainer::Played, Some(1), None),
            ],
        ),
    ));
    steps.push(active_if(
        Key::TimeWarpCards,
        SelectStep {
            context_hero: answered_by(Key::TimeWarpVictim),
            override_player: answered_by(Key::TimeWarpVictim),
            ..SelectStep::card(
                "Time Warp: choose one of your resolved cards to swap in",
                Key::TimeWarpSwapCard,
                CardContainer::Played,
            )
        },
    ));
    steps.push(active_if(
        Key::TimeWarpCards,
        Step::SwapCard {
            target: CardRef::Key(Key::TimeWarpSwapCard),
            source_key: None,
            hero_key: Some(Key::TimeWarpVictim),
        },
    ));
    steps
}

#[derive(Debug)]
pub struct Emmitt;

impl HeroEffects for Emmitt {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let steps = match id {
            "temporal_punch" | "temporal_slam" | "temporal_judgment" => initiative_attack(stats),
            "time_capsule" => retrieval(play, stats, None),
            "future_proof" => future_proof(play, stats),
            "reverse_time" => reverse_time(play, stats),
            "flashback" => flashback(play, stats, &FLASHBACK),
            "deja_vu" => flashback(play, stats, &DEJA_VU),
            "unstable_timeline" => unstable_timeline(play, stats, &UNSTABLE_ATTACK),
            "time_snare" | "time_trap" => discard_resolved_enemy(stats, false),
            "time_bomb" => discard_resolved_enemy(stats, true),
            "time_walk" | "fast_forward" => straight_line_shove(stats, None),
            "back_to_the_future" => back_to_the_future(stats),
            "time_loop" => swap_position(play, stats, None),
            "time_warp" => time_warp(play, stats),
            // A ultimate é passiva: as duas cartas por turno moram em `phases.rs`.
            "alternative_timelines" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    fn defense_steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        match id {
            "unstable_timeline" => Some(unstable_timeline(play, stats, &UNSTABLE_DEFENSE)),
            _ => None,
        }
    }
}
