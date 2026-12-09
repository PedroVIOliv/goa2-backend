//! Efeitos de Snorri. Referência: `goa2/scripts/snorri_effects.py`.
//!
//! A mecânica própria são as 4 runas que a Inscribe the Runes põe abaixo das 4 vezes do turno
//! (`HeroState::rune_slots`). Uma runa está ativa enquanto fica abaixo da vez que o turno é
//! (`active_runes`), e a passiva da ultimate (Rune Mastery) acrescenta uma segunda. Toda outra
//! carta do Snorri decide o que faz ao montar os passos, a partir das runas ativas.

use super::prelude::*;
use crate::data::{CardState, Rune};
use crate::domain::state::{CardId, EntityId, Game, State};
use crate::engine::filters::UnitKind;
use crate::engine::steps::runes::ChooseRune;

/// As runas ativas de uma carta: um bit por runa.
#[derive(Copy, Clone)]
struct Active(u8);

impl Active {
    fn has(self, rune: Rune) -> bool {
        self.0 & (1 << rune as u8) != 0
    }
}

/// `active_runes`: a runa abaixo da vez do turno, lida nas runas do DONO da carta (uma carta do
/// Snorri jogada por outro herói enxerga as runas dele, não as de quem joga), mais as que a
/// Rune Mastery guardou no contexto (`snorri_ult_rune_action` e `_defense`).
fn active_runes(play: &Play) -> Active {
    let mut bits = 0u8;
    let owner: Option<u8> = play.game.card_owner(play.card);
    if let Some(slots) = owner.and_then(|h| play.st.heroes[h as usize].rune_slots)
        && let Some(rune) = slot_rune(&slots, play.st.turn)
    {
        bits |= 1 << rune as u8;
    }
    for key in [Key::SnorriUltRuneAction, Key::SnorriUltRuneDefense] {
        if let Some(Val::Rune(rune)) = play.st.ctx.some(key) {
            bits |= 1 << *rune as u8;
        }
    }
    Active(bits)
}

/// `bool(active_runes(state, card, {}))`: só a runa do turno, sem as do contexto.
pub(super) fn turn_rune_active(game: &Game, st: &State, card: CardId) -> bool {
    game.card_owner(card)
        .and_then(|h| st.heroes[h as usize].rune_slots)
        .is_some_and(|slots| slot_rune(&slots, st.turn).is_some())
}

/// `rune_slots.get(state.turn)`: as vezes vão de 1 a 4.
fn slot_rune(slots: &[Rune; 4], turn: u8) -> Option<Rune> {
    (1..=4).contains(&turn).then(|| slots[turn as usize - 1])
}

fn flag(key: Key, value: bool) -> Frame {
    Step::SetContextFlag {
        key,
        value: Val::Bool(value),
    }
    .into()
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

/// `ExcludeIdentityFilter(exclude_self=False, exclude_keys=[key])`.
fn excluding(key: Key) -> Filter {
    Filter::ExcludeIdentity {
        exclude_self: false,
        exclude_keys: vec![key],
    }
}

/// "Imune às ações inimigas neste turno" (a defesa da Oath que bloqueou; a Hidden e a Deep
/// Passage com a runa Anvil).
fn immunity(play: &Play) -> Frame {
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(play.me),
        affects: AffectsFilter::SelfOnly,
    };
    let effect = ActiveEffect {
        is_active: true,
        ..ActiveEffect::new(
            EffectType::ImmunityEnemyActions,
            scope,
            DurationType::ThisTurn,
        )
    };
    create_effect_step(play.card, effect)
}

/// `_optional_move_one_space` e `_optional_move`: "pode mover até N casas" (efeito, não ação de
/// movimento): a escolha opcional da casa e o `MoveUnitStep` que só roda se houve escolha.
fn optional_move(me: EntityId, distance: i32, prompt: Prompt, key: Key) -> Vec<Frame> {
    vec![
        optional(SelectStep::hex(
            prompt,
            key,
            vec![
                Filter::within(distance),
                Filter::MovementPath {
                    range: distance,
                    unit: UnitRef::Id(me),
                    pass_through: false,
                },
                Filter::empty(),
            ],
        )),
        active_if(
            key,
            MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: key,
                range: distance,
                ..Default::default()
            },
        ),
    ]
}

/// Quanto cada runa da Oath bloqueia (`rune_blocks`).
#[derive(Copy, Clone)]
enum Blocks {
    Basic,
    Melee,
    Ranged,
    NonBasic,
}

/// `OathEffect.rune_blocks`, por carta: a Fortitude soma a Bird à Endurance, a Perseverance soma a
/// Anvil à Fortitude (e é a única que escolhe uma runa só).
fn oath_blocks(id: &str) -> Option<&'static [(Rune, Blocks)]> {
    Some(match id {
        "oath_of_endurance" => &[(Rune::Horn, Blocks::Basic), (Rune::Axe, Blocks::Melee)],
        "oath_of_fortitude" => &[
            (Rune::Horn, Blocks::Basic),
            (Rune::Axe, Blocks::Melee),
            (Rune::Bird, Blocks::Ranged),
        ],
        "oath_of_perseverance" => &[
            (Rune::Horn, Blocks::Basic),
            (Rune::Axe, Blocks::Melee),
            (Rune::Bird, Blocks::Ranged),
            (Rune::Anvil, Blocks::NonBasic),
        ],
        _ => return None,
    })
}

/// `OathEffect.build_defense_steps`: a defesa só vale (bloqueio automático) se uma runa ativa que
/// a carta usa bloqueia este ataque. As duas marcas começam do zero, para o ataque nunca herdar
/// o resultado de uma defesa anterior.
fn oath_defense(id: &str, play: &Play) -> Option<Vec<Frame>> {
    let blocks = oath_blocks(id)?;
    let active = active_runes(play);
    let (basic, ranged) = (
        play.st.ctx.truthy(Key::AttackIsBasic),
        play.st.ctx.truthy(Key::AttackIsRanged),
    );
    let blocking = |b: Blocks| match b {
        Blocks::Basic => basic,
        Blocks::Melee => !ranged,
        Blocks::Ranged => ranged,
        Blocks::NonBasic => !basic,
    };
    // Na ordem de `RuneType`.
    let eligible: Vec<(Rune, Blocks)> = Rune::ALL
        .into_iter()
        .filter(|r| active.has(*r))
        .filter_map(|r| blocks.iter().copied().find(|(x, _)| *x == r))
        .collect();
    let matching: Vec<Rune> = eligible
        .iter()
        .filter(|(_, b)| blocking(*b))
        .map(|(r, _)| *r)
        .collect();
    let mut steps = vec![flag(Key::AutoBlock, false), flag(Key::DefenseInvalid, true)];
    if eligible.is_empty() {
        return Some(steps);
    }
    let choose_one = id == "oath_of_perseverance";
    if !choose_one || eligible.len() == 1 {
        if !matching.is_empty() {
            steps.extend([flag(Key::AutoBlock, true), flag(Key::DefenseInvalid, false)]);
        }
        return Some(steps);
    }
    let options = eligible.iter().map(|(r, _)| *r).collect();
    steps.push(
        Step::ChooseRune(Box::new(ChooseRune {
            matching,
            matches_key: Some(Key::SnorriOathRuneMatches),
            ..ChooseRune::new(Key::SnorriOathRune, options, "Choose one active rune")
        }))
        .into(),
    );
    steps.push(active_if(
        Key::SnorriOathRuneMatches,
        flag(Key::AutoBlock, true),
    ));
    steps.push(active_if(
        Key::SnorriOathRuneMatches,
        flag(Key::DefenseInvalid, false),
    ));
    Some(steps)
}

/// `RunicMeleeEffect._sequence`: o movimento antes do ataque (Horn, só Hammer e Battleaxe), o
/// ataque (a segunda perna só acerta lacaio inimigo) e o resgate de uma carta do descarte
/// (Anvil).
fn melee_sequence(
    play: &Play,
    stats: CardStats,
    active: Active,
    pre_move: bool,
    repeat_leg: bool,
) -> Vec<Frame> {
    let mut steps = Vec::new();
    if pre_move && active.has(Rune::Horn) {
        let key = if repeat_leg {
            Key::RunicMeleeRepeatMoveHex
        } else {
            Key::RunicMeleeMoveHex
        };
        steps.extend(optional_move(
            play.me,
            1,
            Prompt::new("You may move 1 space"),
            key,
        ));
    }
    let target_filters = if repeat_leg {
        vec![Filter::UnitType(UnitKind::Minion), Filter::enemy()]
    } else {
        Vec::new()
    };
    steps.push(
        AttackSequence {
            target_filters,
            ..AttackSequence::new(stats.primary_value, 1)
        }
        .into(),
    );
    if active.has(Rune::Anvil) {
        let key = if repeat_leg {
            Key::RunicMeleeRepeatRetrieve
        } else {
            Key::RunicMeleeRetrieve
        };
        steps.push(optional(SelectStep::card(
            "You may retrieve a discarded card",
            key,
            CardContainer::Discard,
        )));
        steps.push(active_if(
            key,
            Step::RetrieveCard {
                card_key: key,
                hero_key: None,
            },
        ));
    }
    steps
}

/// Runic Dagger, Hammer e Battleaxe (`RunicMeleeEffect`). A Battleaxe com a Axe pode repetir o
/// ataque num lacaio inimigo (com a Horn a repetição começa com o movimento opcional e basta
/// haver um lacaio inimigo em qualquer lugar; sem ela, o lacaio tem de estar ao lado).
fn runic_melee(id: &str, play: &Play, stats: CardStats) -> Vec<Frame> {
    let active = active_runes(play);
    let pre_move = id != "runic_dagger";
    let mut steps = melee_sequence(play, stats, active, pre_move, false);
    if id == "runic_battleaxe" && active.has(Rune::Axe) {
        let mut filters = vec![Filter::UnitType(UnitKind::Minion), Filter::enemy()];
        if !active.has(Rune::Horn) {
            filters.push(Filter::within(1));
        }
        steps.push(CountStep::units(filters, Key::RunicBattleaxeRepeatTargets).into());
        steps.push(condition(
            Key::RunicBattleaxeRepeatTargets,
            Comparison::Ge,
            1,
            Key::RunicBattleaxeCanRepeat,
        ));
        steps.push(active_if(
            Key::RunicBattleaxeCanRepeat,
            MayRepeat {
                prompt: "Repeat the attack on an enemy minion? ({}/{} done)",
                ..MayRepeat::once(melee_sequence(play, stats, active, pre_move, true))
            },
        ));
    }
    steps
}

/// Runecaster e Runeblaster (`RunicRangedEffect`): ataque à distância no alcance máximo (a Bird
/// da Runeblaster libera o alcance inteiro), movimento de até 2 casas com a Horn e, com a Axe,
/// o descarte ou derrota de um herói inimigo que estava ao lado do alvo quando ele foi escolhido.
fn runic_ranged(play: &Play, stats: CardStats, bird_allows_full_range: bool) -> Vec<Frame> {
    let active = active_runes(play);
    let full_range = bird_allows_full_range && active.has(Rune::Bird);
    let min = if full_range { None } else { Some(stats.range) };
    let mut steps: Vec<Frame> = vec![
        SelectStep::unit(
            if full_range {
                "Select target in range"
            } else {
                "Select target at maximum range"
            },
            Key::TargetId,
            vec![Filter::enemy(), Filter::range(min, Some(stats.range))],
        )
        .into(),
        Step::SnapshotAdjacentHeroes {
            target_key: Key::TargetId,
            output_key: Key::RcAdjacent,
        }
        .into(),
        AttackSequence {
            is_ranged: true,
            target_id_key: Some(Key::TargetId),
            ..AttackSequence::new(stats.primary_value, stats.range)
        }
        .into(),
    ];
    if active.has(Rune::Horn) {
        steps.extend(optional_move(
            play.me,
            2,
            Prompt::with("You may move up to {} spaces", &[V::Int(2)]),
            Key::RunicRangedMoveHex,
        ));
    }
    if active.has(Rune::Axe) {
        steps.push(optional(SelectStep::unit(
            "Select an enemy hero adjacent to the target",
            Key::RcDiscardVictim,
            vec![Filter::ContextIds {
                ids_key: Key::RcAdjacent,
            }],
        )));
        steps.push(active_if(
            Key::RcDiscardVictim,
            Step::ForceDiscardOrDefeat {
                victim_key: Key::RcDiscardVictim,
                immunity_source: None,
            },
        ));
    }
    steps
}

/// A cor que cada runa faz descartar (Runetrap e Runebomb).
fn rune_color(rune: Rune) -> Option<Color> {
    match rune {
        Rune::Horn => Some(Color::Green),
        Rune::Axe => Some(Color::Silver),
        Rune::Anvil => Some(Color::Blue),
        Rune::Bird => None,
    }
}

/// Runetrap e Runebomb (`RuneDiscardEffect`): um herói inimigo no raio descarta uma carta da
/// cor de cada runa ativa (Runetrap: Horn verde, Axe prata, Anvil azul), ou da cor da runa que
/// o Snorri escolhe entre as ativas (Runebomb, que soma a Bird dourada).
fn rune_discard(play: &Play, stats: CardStats, bomb: bool) -> Vec<Frame> {
    let active = active_runes(play);
    // `_rune_order`.
    let eligible: Vec<(Rune, Color)> = [Rune::Horn, Rune::Axe, Rune::Anvil, Rune::Bird]
        .into_iter()
        .filter(|r| active.has(*r))
        .filter_map(|r| {
            let color = if bomb && r == Rune::Bird {
                Some(Color::Gold)
            } else {
                rune_color(r)
            };
            color.map(|c| (r, c))
        })
        .collect();
    if eligible.is_empty() {
        return Vec::new();
    }
    let target = optional(SelectStep::unit(
        "Select an enemy hero in radius",
        Key::RtVictim,
        vec![
            Filter::UnitType(UnitKind::Hero),
            Filter::enemy(),
            Filter::within(stats.radius.unwrap_or(0)),
        ],
    ));
    let discard = |color: Option<Color>, color_key: Option<Key>| {
        active_if(
            Key::RtVictim,
            Step::ForceDiscardByColor {
                victim_key: Key::RtVictim,
                color,
                color_key,
                output_key: Key::CardToDiscard,
            },
        )
    };
    if bomb {
        return vec![
            Step::ChooseRune(Box::new(ChooseRune {
                colors: eligible.clone(),
                color_key: Some(Key::RbDiscardColor),
                ..ChooseRune::new(
                    Key::RbRune,
                    eligible.iter().map(|(r, _)| *r).collect(),
                    "Choose one active rune",
                )
            }))
            .into(),
            target,
            discard(None, Some(Key::RbDiscardColor)),
        ];
    }
    let mut steps = vec![target];
    steps.extend(eligible.iter().map(|(_, c)| discard(Some(*c), None)));
    steps
}

/// Safe, Hidden e Deep Passage (`PassageEffect`): movimento (a Bird atravessa obstáculos; a Deep
/// Passage com a Horn anda 2 a mais) e, nas duas últimas, imunidade neste turno com a Anvil.
fn passage(id: &str, play: &Play, stats: CardStats) -> Vec<Frame> {
    let active = active_runes(play);
    let horn_bonus = id == "deep_passage" && active.has(Rune::Horn);
    let movement = stats.primary_value + if horn_bonus { 2 } else { 0 };
    let mut steps: Vec<Frame> = vec![
        MoveSequence {
            pass_through: active.has(Rune::Bird),
            ..MoveSequence::new(play.hero, movement, Key::TargetHex)
        }
        .into(),
    ];
    if id != "safe_passage" && active.has(Rune::Anvil) {
        steps.push(immunity(play));
    }
    steps
}

/// Uma escolha de carta do herói amigo `AbHero` (as cartas são dele, e é ele quem responde).
fn ally_card_select(prompt: &'static str, key: Key, container: CardContainer) -> SelectStep {
    SelectStep {
        context_hero: Some(HeroRef::Key(Key::AbHero)),
        override_player: Some(HeroRef::Key(Key::AbHero)),
        ..SelectStep::card(prompt, key, container)
    }
}

/// Ancestral Boon e Grace (`AncestralEffect`): um herói amigo no raio ganha, com a Axe, a troca
/// de uma carta resolvida dele por uma da mão dele; com a Anvil, todo o descarte de volta à mão;
/// e (só a Grace, com a Bird) a troca da carta de item dele por outra de mesmo nível e cor.
fn ancestral(play: &Play, stats: CardStats, grace: bool) -> Vec<Frame> {
    let active = active_runes(play);
    let bird_swap = grace && active.has(Rune::Bird);
    if !(active.has(Rune::Axe) || active.has(Rune::Anvil) || bird_swap) {
        return Vec::new();
    }
    let mut steps: Vec<Frame> = vec![optional(SelectStep::unit(
        "Select a friendly hero in radius",
        Key::AbHero,
        vec![
            Filter::UnitType(UnitKind::Hero),
            Filter::friendly(),
            Filter::within(stats.radius.unwrap_or(0)),
        ],
    ))];
    if active.has(Rune::Axe) {
        steps.push(active_if(
            Key::AbHero,
            optional(SelectStep {
                card_states: [CardState::Resolved].into(),
                ..ally_card_select(
                    "Choose a resolved card to swap",
                    Key::AbResolvedCard,
                    CardContainer::Played,
                )
            }),
        ));
        steps.push(active_if(
            Key::AbResolvedCard,
            optional(ally_card_select(
                "Choose a card from hand to swap",
                Key::AbHandCard,
                CardContainer::Hand,
            )),
        ));
        steps.push(active_if(
            Key::AbHandCard,
            Step::SwapCard {
                target: CardRef::Key(Key::AbHandCard),
                source_key: Some(Key::AbResolvedCard),
                hero_key: Some(Key::AbHero),
            },
        ));
    }
    if active.has(Rune::Anvil) {
        steps.push(active_if(
            Key::AbHero,
            Step::RetrieveAllDiscarded {
                hero_key: Key::AbHero,
            },
        ));
    }
    if bird_swap {
        steps.push(active_if(
            Key::AbHero,
            optional(SelectStep {
                card_states: [CardState::Item].into(),
                selected_card_color_key: Some(Key::AbItemColor),
                selected_card_tier_key: Some(Key::AbItemTier),
                ..ally_card_select(
                    "Choose an item card to replace",
                    Key::AbItemCard,
                    CardContainer::Deck,
                )
            }),
        ));
        steps.push(active_if(
            Key::AbItemCard,
            optional(SelectStep {
                card_color_key: Some(Key::AbItemColor),
                card_tier_key: Some(Key::AbItemTier),
                card_has_item: Some(true),
                exclude_card_states: [CardState::Item].into(),
                ..ally_card_select(
                    "Choose a same-tier, same-color card",
                    Key::AbItemTarget,
                    CardContainer::Deck,
                )
            }),
        ));
        steps.push(active_if(
            Key::AbItemTarget,
            Step::SwapItemCard {
                hero_key: Key::AbHero,
                item_card_key: Key::AbItemCard,
                target_card_key: Key::AbItemTarget,
            },
        ));
    }
    steps
}

/// `RuneSigilsEffect._attack_steps`: o ataque à distância, a pergunta "o alvo é herói?" e, com a
/// Anvil, as 3 moedas por herói atingido.
fn sigils_attack(
    target_key: Key,
    hero_key: Key,
    damage: i32,
    range: i32,
    anvil: bool,
    first: Option<Vec<Filter>>,
) -> Vec<Frame> {
    let (target_output_key, target_filters) = match first {
        Some(filters) => (Some(target_key), filters),
        None => (None, Vec::new()),
    };
    let mut steps: Vec<Frame> = vec![
        AttackSequence {
            is_ranged: true,
            target_id_key: Some(target_key),
            target_output_key,
            target_filters,
            ..AttackSequence::new(damage, range)
        }
        .into(),
        Step::CheckUnitType {
            unit: UnitRef::Key(target_key),
            expected: UnitKind::Hero,
            output_key: hero_key,
        }
        .into(),
    ];
    if anvil {
        steps.push(active_if(
            hero_key,
            Step::GainCoins {
                hero_key: Key::RsActor,
                amount: 3,
            },
        ));
    }
    steps
}

/// Rune Sigils: ataque dourado à distância. A Axe soma 3 de dano, a Bird deixa mirar um lacaio
/// no alcance (junto com a unidade ao lado), a Anvil dá 3 moedas por herói atingido e a Horn
/// permite repetir em outro herói inimigo no alcance.
/// (`rules_version >= SIGILS_BIRD_SINGLE_TARGET_PROMPT` é sempre verdade: a versão é a corrente.)
fn rune_sigils(play: &Play, stats: CardStats) -> Vec<Frame> {
    let active = active_runes(play);
    let damage = stats.primary_value + if active.has(Rune::Axe) { 3 } else { 0 };
    let range = stats.range;
    let anvil = active.has(Rune::Anvil);
    let mut steps: Vec<Frame> = vec![
        Step::SetContextFlag {
            key: Key::RsActor,
            value: Val::Entity(play.me),
        }
        .into(),
    ];
    let target_filters = if active.has(Rune::Bird) {
        vec![Filter::Or(vec![
            Filter::within(1),
            Filter::And(vec![
                Filter::UnitType(UnitKind::Minion),
                Filter::within(range),
            ]),
        ])]
    } else {
        vec![Filter::within(1)]
    };
    steps.extend(sigils_attack(
        Key::RsTarget,
        Key::RsTargetIsHero,
        damage,
        range,
        anvil,
        Some(target_filters),
    ));
    if active.has(Rune::Horn) {
        let other_hero = || {
            vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(range),
                excluding(Key::RsTarget),
            ]
        };
        steps.push(
            CountStep {
                skip_immunity_filter: false,
                ..CountStep::units(other_hero(), Key::RsRepeatTargets)
            }
            .into(),
        );
        steps.push(condition(
            Key::RsRepeatTargets,
            Comparison::Ge,
            1,
            Key::RsCanRepeat,
        ));
        let mut again: Vec<Frame> = vec![
            SelectStep::unit(
                "Select a different enemy hero in range",
                Key::RsRepeatTarget,
                other_hero(),
            )
            .into(),
        ];
        again.extend(sigils_attack(
            Key::RsRepeatTarget,
            Key::RsRepeatTargetIsHero,
            damage,
            range,
            anvil,
            None,
        ));
        steps.push(active_if(
            Key::RsCanRepeat,
            MayRepeat {
                prompt: "Repeat the attack on a different enemy hero? ({}/{} done)",
                ..MayRepeat::once(again)
            },
        ));
    }
    steps
}

#[derive(Debug)]
pub struct Snorri;

impl HeroEffects for Snorri {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        let steps = match id {
            "inscribe_the_runes" => vec![
                Step::PlaceRunes {
                    hero: play.hero,
                    placed: [None; 4],
                }
                .into(),
            ],
            // Passiva (Rune Mastery): não há passos de ação.
            "rune_mastery" => Vec::new(),
            "runic_dagger" | "runic_hammer" | "runic_battleaxe" => runic_melee(id, play, stats),
            "runecaster" => runic_ranged(play, stats, false),
            "runeblaster" => runic_ranged(play, stats, true),
            "runetrap" => rune_discard(play, stats, false),
            "runebomb" => rune_discard(play, stats, true),
            "safe_passage" | "hidden_passage" | "deep_passage" => passage(id, play, stats),
            "ancestral_boon" => ancestral(play, stats, false),
            "ancestral_grace" => ancestral(play, stats, true),
            "rune_sigils" => rune_sigils(play, stats),
            // A Oath só joga como defesa.
            "oath_of_endurance" | "oath_of_fortitude" | "oath_of_perseverance" => Vec::new(),
            _ => return None,
        };
        Some(steps)
    }

    fn defense_steps(&self, id: &str, play: &Play, _stats: CardStats) -> Option<Vec<Frame>> {
        oath_defense(id, play)
    }

    fn on_block_steps(&self, id: &str, play: &Play, _stats: CardStats) -> Option<Vec<Frame>> {
        oath_blocks(id).map(|_| vec![immunity(play)])
    }

    /// Rune Mastery: "uma segunda runa ativa" em cada ação e em cada defesa, entre as postas que
    /// não são a da vez (o gatilho diz se vale para a ação ou para a defesa).
    fn passive_steps(&self, id: &str, play: &Play, trigger: Trigger) -> Option<Vec<Frame>> {
        if id != "rune_mastery" {
            return None;
        }
        let Some(slots) = play.st.heroes[play.hero as usize].rune_slots else {
            return Some(Vec::new());
        };
        let turn_rune = slot_rune(&slots, play.st.turn);
        let options: Vec<Rune> = Rune::ALL
            .into_iter()
            .filter(|r| slots.contains(r) && Some(*r) != turn_rune)
            .collect();
        if options.is_empty() {
            return Some(Vec::new());
        }
        let key = if trigger == Trigger::BeforeDefense {
            Key::SnorriUltRuneDefense
        } else {
            Key::SnorriUltRuneAction
        };
        Some(vec![
            Step::ChooseRune(Box::new(ChooseRune::new(
                key,
                options,
                "Rune Mastery: choose a second active rune",
            )))
            .into(),
        ])
    }

    /// Uma defesa primária também passa pelo gatilho de ação (`BEFORE_ACTION`); a defesa tem o
    /// `BEFORE_DEFENSE` dela, e a Rune Mastery não pode perguntar duas vezes pela mesma defesa.
    fn should_offer_passive(&self, id: &str, play: &Play, trigger: Trigger) -> Option<bool> {
        (id == "rune_mastery").then(|| {
            let defending =
                play.st.ctx.some(Key::CurrentActionType) == Some(&Val::Action(Action::Defense));
            play.st.heroes[play.hero as usize].rune_slots.is_some()
                && !(trigger == Trigger::BeforeAction && defending)
        })
    }
}
