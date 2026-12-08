//! Efeitos de Takahide. Referência: `goa2/scripts/takahide_effects.py`.

use super::prelude::*;
use crate::data::CardState;
use crate::domain::state::{CardId, Game, State};
use crate::domain::wire::{EventType, GameEvent};

/// `_ally_discard_gate`: "um herói aliado no alcance pode descartar uma carta; se ele tem uma
/// carta no descarte, ..." É como toda carta de apoio começa. Quem age escolhe o aliado
/// (obrigatório); o jogador do aliado decide descartar (opcional). A chave `TkHasDiscard` sai do
/// descarte do aliado depois dessa escolha.
fn ally_discard_gate(distance: i32, attack_cards_only: bool) -> Vec<Frame> {
    let prompt = if attack_cards_only {
        "You may discard an attack card"
    } else {
        "You may discard a card"
    };
    let discard = SelectStep {
        context_hero: Some(HeroRef::Key(Key::TkAlly)),
        override_player: Some(HeroRef::Key(Key::TkAlly)),
        card_action_types: if attack_cards_only {
            Some(&[Action::Attack])
        } else {
            None
        },
        ..SelectStep::card(prompt, Key::TkAllyDiscard, CardContainer::Hand)
    };
    vec![
        SelectStep::unit(
            "Choose a friendly hero",
            Key::TkAlly,
            vec![
                Filter::friendly(),
                Filter::UnitType(UnitKind::Hero),
                Filter::within(distance),
            ],
        )
        .into(),
        active_if(Key::TkAlly, optional(discard)),
        active_if(
            Key::TkAllyDiscard,
            Step::DiscardCard {
                card: CardRef::Key(Key::TkAllyDiscard),
                hero: HeroRef::Key(Key::TkAlly),
            },
        ),
        active_if(
            Key::TkAlly,
            Step::CountCards {
                hero: UnitRef::Key(Key::TkAlly),
                card_container: CardContainer::Discard,
                output_key: Key::TkAllyDiscardCount,
            },
        ),
        Step::CheckContextCondition {
            input_key: Key::TkAllyDiscardCount,
            operator: Comparison::Ge,
            threshold: 1,
            output_key: Key::TkHasDiscard,
        }
        .into(),
    ]
}

/// `_optional_move`: "pode andar até N casas" como efeito (não é ação de movimento). Quem anda
/// escolhe o destino (`player`, se não for quem age).
fn optional_move(
    distance: i32,
    unit: UnitRef,
    (output_key, prompt): (Key, &'static str),
    ignore_obstacles: bool,
    (player, active): (Option<HeroRef>, Key),
) -> Vec<Frame> {
    let select = SelectStep {
        override_player: player,
        ..SelectStep::hex(
            prompt,
            output_key,
            vec![
                Filter::Range(RangeFilter {
                    max: Some(distance),
                    origin: unit,
                    ..Default::default()
                }),
                Filter::MovementPath {
                    range: distance,
                    unit,
                    pass_through: ignore_obstacles,
                },
                Filter::empty(),
            ],
        )
    };
    vec![
        active_if(active, optional(select)),
        active_if(
            output_key,
            MoveUnit {
                unit,
                destination_key: output_key,
                range: distance,
                pass_through: ignore_obstacles,
                ..Default::default()
            },
        ),
    ]
}

/// `SupportMoveEffect`: Come to Aid, Bring the Relief e Commit Reserves.
fn support_move(
    play: &Play,
    stats: CardStats,
    distance: i32,
    ignore_obstacles: bool,
) -> Vec<Frame> {
    let prompt = match distance {
        3 => "You may move up to 3 spaces",
        _ => "You may move up to 4 spaces",
    };
    let mut steps = ally_discard_gate(stats.range, false);
    steps.extend(optional_move(
        distance,
        UnitRef::Id(play.me),
        (Key::TkSelfMove, prompt),
        ignore_obstacles,
        (None, Key::TkHasDiscard),
    ));
    steps
}

/// `SupportEconomyEffect`: Pledge of Allegiance e Loyal Retainer. A recuperação lê o descarte do
/// próprio Takahide e pode pegar uma carta virada.
fn support_economy(play: &Play, stats: CardStats, coins: u8) -> Vec<Frame> {
    let mut steps = ally_discard_gate(stats.range, false);
    let retrieve = SelectStep {
        include_facedown: true,
        ..SelectStep::card(
            "You may retrieve a discarded card",
            Key::TkRetrieve,
            CardContainer::Discard,
        )
    };
    steps.extend([
        Step::SetContextFlag {
            key: Key::TkSelf,
            value: Val::Entity(play.me),
        }
        .into(),
        active_if(
            Key::TkHasDiscard,
            Step::GainCoins {
                hero_key: Key::TkSelf,
                amount: coins,
            },
        ),
        active_if(
            Key::TkHasDiscard,
            Step::GainCoins {
                hero_key: Key::TkAlly,
                amount: coins,
            },
        ),
        active_if(Key::TkHasDiscard, optional(retrieve)),
        active_if(
            Key::TkRetrieve,
            Step::RetrieveCard {
                card_key: Key::TkRetrieve,
                hero_key: None,
            },
        ),
    ]);
    steps
}

/// `SupportRepositionEffect`: Calculated Risk e Tactical Gambit. "Carta de ataque" é a de ação
/// primária Ataque.
fn support_reposition(stats: CardStats, ignore_obstacles: bool) -> Vec<Frame> {
    let mut steps = ally_discard_gate(stats.radius.unwrap_or(0), true);
    steps.extend(optional_move(
        2,
        UnitRef::Key(Key::TkAlly),
        (Key::TkAllyMove, "You may move up to 2 spaces"),
        ignore_obstacles,
        (Some(HeroRef::Key(Key::TkAlly)), Key::TkHasDiscard),
    ));
    steps
}

/// `DiscardPunishEffect`: Proven Warrior, Chosen Champion (uma vítima) e The Right Hand (até
/// duas). Quem age escolhe a cor (pelo descarte de um aliado) e as vítimas às cegas; "se puder"
/// é o `ForceDiscardByColorStep`.
fn discard_punish(stats: CardStats, max_victims: usize) -> Vec<Frame> {
    let radius = stats.radius.unwrap_or(0);
    let mut steps: Vec<Frame> = vec![
        SelectStep::unit(
            "Choose a friendly hero whose discard you read",
            Key::TkDiscardOwner,
            vec![
                Filter::friendly(),
                Filter::UnitType(UnitKind::Hero),
                Filter::within(radius),
                // Herói sem nada legível no descarte é escolha morta: o passo seguinte, que é
                // obrigatório, abortaria a ação.
                Filter::CardsInContainer {
                    container: CardContainer::Discard,
                    min_cards: Some(1),
                    max_cards: None,
                    exclude_facedown: true,
                },
            ],
        )
        .into(),
        SelectStep {
            selected_card_color_key: Some(Key::TkColor),
            context_hero: Some(HeroRef::Key(Key::TkDiscardOwner)),
            ..SelectStep::card(
                "Choose a card in their discard",
                Key::TkColorCard,
                CardContainer::Discard,
            )
        }
        .into(),
    ];
    let victims = [
        (Key::TkVictim1, Key::TkVictim1Discard),
        (Key::TkVictim2, Key::TkVictim2Discard),
    ];
    for (i, (victim, discard)) in victims.iter().copied().enumerate().take(max_victims) {
        let previous: Vec<Key> = victims[..i].iter().map(|(v, _)| *v).collect();
        let select = optional(SelectStep::unit(
            "Choose an enemy hero to discard a matching card",
            victim,
            vec![
                Filter::enemy(),
                Filter::UnitType(UnitKind::Hero),
                Filter::within(radius),
                Filter::ExcludeIdentity {
                    exclude_self: true,
                    exclude_keys: previous.clone(),
                },
            ],
        ));
        // Recusar uma vítima encerra a escolha: pular a primeira é escolher zero.
        steps.push(match previous.last() {
            Some(prev) => active_if(*prev, select),
            None => select,
        });
        steps.push(active_if(
            victim,
            Step::ForceDiscardByColor {
                victim_key: victim,
                color: None,
                color_key: Some(Key::TkColor),
                output_key: discard,
            },
        ));
    }
    steps
}

/// `UnresolvedSwapEffect`: Set an Example, Lead from the Front e Hold My Saké (que também lê o
/// descarte). O complemento roda qualquer que seja o resultado do ataque, mas não quando a
/// escolha obrigatória aborta a ação.
fn unresolved_swap(stats: CardStats, allow_discard_source: bool) -> Vec<Frame> {
    const HAND: &[CardContainer] = &[CardContainer::Hand];
    const HAND_AND_DISCARD: &[CardContainer] = &[CardContainer::Hand, CardContainer::Discard];
    let swap = SelectStep {
        card_containers: if allow_discard_source {
            HAND_AND_DISCARD
        } else {
            HAND
        },
        context_hero: Some(HeroRef::Key(Key::TkSwapHero)),
        override_player: Some(HeroRef::Key(Key::TkSwapHero)),
        ..SelectStep::card(
            "Swap your unresolved card with…",
            Key::TkSwapCard,
            CardContainer::Hand,
        )
    };
    vec![
        AttackSequence::new(stats.primary_value, 1).into(),
        optional(SelectStep::unit(
            "A friendly hero may swap their unresolved card",
            Key::TkSwapHero,
            vec![
                Filter::friendly(),
                Filter::UnitType(UnitKind::Hero),
                Filter::within(stats.radius.unwrap_or(0)),
                Filter::HasUnresolvedCard,
            ],
        )),
        active_if(Key::TkSwapHero, optional(swap)),
        active_if(
            Key::TkSwapCard,
            Step::SwapCard {
                target: CardRef::Key(Key::TkSwapCard),
                source_key: None,
                hero_key: Some(Key::TkSwapHero),
            },
        ),
    ]
}

/// `SpatialDenialEffect`: Spinning Blade (adjacente) e Blade Helix (o raio da carta). Neste turno
/// as casas vazias do raio são obstáculo para as unidades inimigas.
fn spatial_denial(play: &Play, stats: CardStats, use_card_radius: bool) -> Vec<Frame> {
    let radius = if use_card_radius {
        stats.radius.unwrap_or(0)
    } else {
        1
    };
    let scope = EffectScope {
        shape: Shape::Radius,
        range: radius,
        origin: Some(play.me),
        affects: AffectsFilter::EnemyUnits,
    };
    vec![
        AttackSequence::new(stats.primary_value, 1).into(),
        create_effect_step(
            play.card,
            ActiveEffect::new(EffectType::EmptyHexObstacle, scope, DurationType::ThisTurn),
        ),
    ]
}

/// `_deck_golds`: as cartas douradas do herói que estão no baralho (a lista mestra: estar nele é
/// uma questão de estado).
fn deck_golds<'a>(game: &'a Game, st: &'a State, hero: u8) -> impl Iterator<Item = CardId> + 'a {
    game.heroes[hero as usize].deck.clone().filter(move |c| {
        game.cards[*c as usize].color == Some(Color::Gold)
            && st.cards[*c as usize].state == CardState::Deck
    })
}

/// `_gold_swap_steps`: "troque esta carta por outra carta dourada do seu baralho". Montado na
/// hora de resolver: sem douradas no baralho (depois da ultimate) o texto não faz nada.
fn gold_swap_steps(play: &Play, outgoing: CardId, facedown_rider: bool) -> Vec<Frame> {
    if deck_golds(play.game, play.st, play.hero).next().is_none() {
        return Vec::new();
    }
    vec![
        SelectStep {
            card_colors: vec![Color::Gold],
            card_states: Some(&[CardState::Deck]),
            ..SelectStep::card(
                "Choose a gold card in your deck",
                Key::DeckSwapCard,
                CardContainer::Deck,
            )
        }
        .into(),
        Step::SwapWithDeckCard {
            hero: UnitRef::Id(play.me),
            outgoing: CardRef::Id(outgoing),
            incoming_key: Key::DeckSwapCard,
            facedown_if_from_discard_or_resolved: facedown_rider,
        }
        .into(),
    ]
}

/// `ReadyForWarEffect.on_ultimate_unlocked`: a prateada volta ao baralho e as douradas do baralho
/// vêm para a mão. O baralho é a lista mestra, então só mudam o estado e o lugar da carta.
fn ready_for_war(game: &Game, st: &mut State, hero: u8) {
    let Some(silver) = game.heroes[hero as usize]
        .deck
        .clone()
        .find(|c| game.cards[*c as usize].color == Some(Color::Silver))
    else {
        return;
    };
    if st.cards[silver as usize].state == CardState::Deck {
        return;
    }
    let hs = &mut st.heroes[hero as usize];
    hs.hand.retain(|c| *c != silver);
    hs.discard.retain(|c| *c != silver);
    for slot in hs.played.iter_mut().filter(|c| **c == Some(silver)) {
        *slot = None;
    }
    if hs.current == Some(silver) {
        hs.current = None;
    }
    let inst = &mut st.cards[silver as usize];
    inst.state = CardState::Deck;
    inst.facedown = false;
    inst.played_this_round = false;
    let actor = st.hero_entity(hero);
    st.emit(|| {
        GameEvent::new(EventType::DeckCardSwapped)
            .actor(actor)
            .meta("outgoing_card_id", V::Card(silver))
            .meta("incoming_card_id", V::None)
            .meta("source", "ready_for_war")
    });
    let golds: Vec<CardId> = deck_golds(game, st, hero).collect();
    for gold in golds {
        st.return_card_to_hand(hero, gold);
        st.emit(|| {
            GameEvent::new(EventType::CardRetrieved)
                .actor(actor)
                .meta("card_id", V::Card(gold))
                .meta("source", "ready_for_war")
        });
    }
}

/// As cartas de Takahide.
#[derive(Debug)]
pub struct Takahide;

impl HeroEffects for Takahide {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let steps = match id {
            "come_to_aid" => support_move(play, stats, 3, false),
            "bring_the_relief" => support_move(play, stats, 4, false),
            "commit_reserves" => support_move(play, stats, 4, true),
            "pledge_of_allegiance" => support_economy(play, stats, 1),
            "loyal_retainer" => support_economy(play, stats, 2),
            "calculated_risk" => support_reposition(stats, false),
            "tactical_gambit" => support_reposition(stats, true),
            "proven_warrior" | "chosen_champion" => discard_punish(stats, 1),
            "the_right_hand" => discard_punish(stats, 2),
            "set_an_example" | "lead_from_the_front" => unresolved_swap(stats, false),
            "hold_my_sake" => unresolved_swap(stats, true),
            "spinning_blade" => spatial_denial(play, stats, false),
            "blade_helix" => spatial_denial(play, stats, true),
            // O movimento é a própria ação primária; a troca vem depois e é obrigatória (andar 0
            // casas também troca).
            "float_like_a_butterfly" => {
                let mut steps: Vec<Frame> =
                    vec![MoveSequence::new(play.hero, stats.primary_value, Key::TargetHex).into()];
                steps.extend(gold_swap_steps(play, play.card, false));
                steps
            }
            // "No alcance máximo" é exatamente o alcance efetivo.
            "sting_like_a_bee" => {
                let mut steps: Vec<Frame> = vec![
                    SelectStep::unit(
                        Prompt::with(
                            "Target a unit at maximum range ({})",
                            &[V::Int(stats.range)],
                        ),
                        Key::TargetId,
                        vec![
                            Filter::enemy(),
                            Filter::range(Some(stats.range), Some(stats.range)),
                        ],
                    )
                    .into(),
                    AttackSequence {
                        is_ranged: true,
                        target_id_key: Some(Key::TargetId),
                        ..AttackSequence::new(stats.primary_value, stats.range)
                    }
                    .into(),
                ];
                steps.extend(gold_swap_steps(play, play.card, false));
                steps
            }
            "strike_like_a_tiger" => {
                let mut steps: Vec<Frame> =
                    vec![AttackSequence::new(stats.primary_value, 1).into()];
                steps.extend(gold_swap_steps(play, play.card, false));
                steps
            }
            // A dourada de fora do baralho é achada sem perguntar (antes da ultimate há só uma);
            // depois dela o Bushido mora no baralho e nunca é jogado.
            "bushido" => {
                let outgoing = play.game.heroes[play.hero as usize].deck.clone().find(|c| {
                    play.game.cards[*c as usize].color == Some(Color::Gold)
                        && play.st.cards[*c as usize].state != CardState::Deck
                });
                match outgoing {
                    Some(card) => gold_swap_steps(play, card, true),
                    None => Vec::new(),
                }
            }
            // Passiva de uma vez só: tudo acontece ao abrir (`on_ultimate_unlocked`).
            "ready_for_war" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    fn on_ultimate_unlocked(&self, id: &str, game: &Game, st: &mut State, hero: u8) -> bool {
        if id != "ready_for_war" {
            return false;
        }
        ready_for_war(game, st, hero);
        true
    }
}
