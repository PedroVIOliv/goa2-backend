//! Efeitos de Ignatia. Referência: `goa2/scripts/ignatia_effects.py`.
//!
//! Quase toda carta tem dois textos, o da face azul e o da face laranja da moeda de desempate
//! (`State::tie_breaker`: a moeda a favor do azul mostra a azul). Os passos são montados na hora
//! de jogar a carta, pela face que a moeda mostra. O Equilibrium (`EffectType::Equilibrium`, da
//! carta de mesmo nome, até o fim da rodada) deixa Ignatia escolher a face, e vale também para
//! "repetir". A ultimate (Chaos Incarnate) acrescenta uma repetição que vira a moeda e refaz a
//! ação com outros alvos. Cada execução tem as próprias chaves de contexto: `SLOT_A` na primeira
//! e `SLOT_B` na repetição da ultimate (o `ign_{slot}_...` do Python).

use super::prelude::*;
use crate::domain::state::State;

/// As chaves de um "pode repetir uma vez" dentro de um dos textos (`_repeat_block`).
struct RepeatKeys {
    targets: Key,
    can_repeat: Key,
    target: Key,
    choice: Key,
    is_blue: Key,
    is_orange: Key,
}

/// As chaves de uma execução da carta (`ign_{slot}_...`).
struct SlotKeys {
    /// O primeiro alvo (`ign_{slot}_v1`).
    v1: Key,
    dest: Key,
    bdest: Key,
    odest: Key,
    origin: Key,
    crossed: Key,
    succeeded: Key,
    /// As casas das fichas Magma que a Path escolhe (até 4).
    m: [Key; 4],
    choice: Key,
    is_blue: Key,
    is_orange: Key,
    /// O "repita num herói diferente" da Loosely Aimed Firebolts.
    lf: RepeatKeys,
    /// O "repita num lacaio" da Imminent Eruption.
    ie: RepeatKeys,
}

/// A face da moeda.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum Face {
    Blue,
    Orange,
}

impl Face {
    fn other(self) -> Face {
        match self {
            Face::Blue => Face::Orange,
            Face::Orange => Face::Blue,
        }
    }
}

/// O que cada carta faz nos dois textos. Cartas do mesmo tipo (níveis) dividem a forma.
#[derive(Copy, Clone, Debug)]
enum Kind {
    /// Playing with Fire, Erratic Fireblast: ataque a distância; azul fora da linha reta, laranja
    /// na linha reta.
    Fire,
    /// Loosely Aimed Firebolts: como o `Fire`, e o laranja pode repetir num herói diferente.
    FireRepeat,
    /// Crack of Doom: azul ao lado, laranja no alcance máximo.
    Extreme,
    /// Imminent Eruption: como o `Extreme`, e o azul pode repetir num lacaio.
    ExtremeRepeat,
    /// Chaos Bolt: azul num lacaio ao lado, laranja num herói no alcance.
    ChaosBolt,
    /// Abrupt Combustion, Spontaneous Immolation, Violent Conflagration (`strong`: "ou é
    /// derrotado" e "derrote" no lugar de "remova").
    Combustion { strong: bool },
    /// Searing Heat (2), Scorching Blaze (2 ou 3): move um herói em linha reta.
    MoveLine { max_dist: i32 },
    /// Unstable Portal: troca de lugar com um aliado (azul) ou um inimigo (laranja).
    Swap,
    /// Chaos Gate: a troca, e depois um passo opcional.
    SwapMove,
    /// Path of Ashes (2), Cinders (3), Flames (4): anda em linha reta deixando Magma (azul), ou
    /// coloca Magma no raio (laranja).
    Path { dist: i32 },
}

impl Kind {
    fn of(id: &str) -> Option<Kind> {
        Some(match id {
            "playing_with_fire" | "erratic_fireblast" => Kind::Fire,
            "loosely_aimed_firebolts" => Kind::FireRepeat,
            "crack_of_doom" => Kind::Extreme,
            "imminent_eruption" => Kind::ExtremeRepeat,
            "chaos_bolt" => Kind::ChaosBolt,
            "abrupt_combustion" | "spontaneous_immolation" => Kind::Combustion { strong: false },
            "violent_conflagration" => Kind::Combustion { strong: true },
            "searing_heat" => Kind::MoveLine { max_dist: 2 },
            "scorching_blaze" => Kind::MoveLine { max_dist: 3 },
            "unstable_portal" => Kind::Swap,
            "chaos_gate" => Kind::SwapMove,
            "path_of_ashes" => Kind::Path { dist: 2 },
            "path_of_cinders" => Kind::Path { dist: 3 },
            "path_of_flames" => Kind::Path { dist: 4 },
            _ => return None,
        })
    }

    /// `_first_target_keys`: as chaves onde o texto guarda o alvo, para a repetição da ultimate
    /// não repetir alvo.
    fn first_target_keys(self, k: &SlotKeys) -> Vec<Key> {
        match self {
            Kind::FireRepeat => vec![k.v1, k.lf.target],
            Kind::ExtremeRepeat => vec![k.v1, k.ie.target],
            // Só fichas e casas: nada a excluir.
            Kind::Path { .. } => Vec::new(),
            _ => vec![k.v1],
        }
    }
}

/// O que um texto precisa saber para montar os passos.
struct Build<'a> {
    play: &'a Play<'a>,
    stats: CardStats,
    k: &'static SlotKeys,
    /// As chaves dos alvos da execução anterior (a ultimate exige alvos diferentes).
    exclude: &'a [Key],
}

impl Build<'_> {
    /// `_excl`: "nenhum destes alvos".
    fn excl(&self) -> Option<Filter> {
        (!self.exclude.is_empty()).then(|| Filter::ExcludeIdentity {
            exclude_self: false,
            exclude_keys: self.exclude.to_vec(),
        })
    }

    fn radius(&self) -> i32 {
        self.stats.radius.unwrap_or(0)
    }

    /// `AttackSequenceStep(is_ranged=True, target_output_key=ign_{slot}_v1, ...)`.
    fn ranged_attack(&self, range: i32, filters: impl IntoIterator<Item = Filter>) -> Frame {
        AttackSequence {
            is_ranged: true,
            target_output_key: Some(self.k.v1),
            target_filters: filters.into_iter().chain(self.excl()).collect(),
            ..AttackSequence::new(self.stats.primary_value, range)
        }
        .into()
    }
}

/// A moeda mostra a face azul quando está a favor do azul (`GameState.coin_face`).
fn coin_face(st: &State) -> Face {
    match st.tie_breaker {
        crate::domain::board::Team::Blue => Face::Blue,
        crate::domain::board::Team::Red => Face::Orange,
    }
}

/// `_ultimate_active`: Chaos Incarnate vale no nível 8.
fn ultimate_active(play: &Play) -> bool {
    // A ultimate é a desta carta (`ultimate_card.id`): quem copia a carta (a Mind Grip da NebKher)
    // não ganha a passiva do dono.
    let hero = play.hero as usize;
    play.st.heroes[hero].level >= 8
        && play.game.heroes[hero]
            .ultimate
            .is_some_and(|c| play.game.cards[c as usize].effect_id == "chaos_incarnate")
}

/// `_equilibrium_active`: um Equilibrium que ela criou ainda está em jogo.
fn equilibrium_active(play: &Play) -> bool {
    play.st
        .active_effects
        .iter()
        .any(|e| e.effect_type == EffectType::Equilibrium && e.source == play.me)
}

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

/// "Escolha a face": a escolha azul/laranja e as duas marcas.
fn face_choice(prompt: &'static str, choice: Key, is_blue: Key, is_orange: Key) -> [Frame; 3] {
    [
        SelectStep::number(prompt, choice, &[(1, "Blue"), (2, "Orange")]).into(),
        chose(choice, 1, is_blue),
        chose(choice, 2, is_orange),
    ]
}

/// Os dois textos de um "pode repetir uma vez": os filtros dos alvos, o ataque e o texto da
/// seleção de cada face.
struct Repeat<'a> {
    keys: &'a RepeatKeys,
    prompt: &'static str,
    filters: &'a dyn Fn(Face) -> Vec<Filter>,
    attack: &'a dyn Fn(Face) -> AttackSequence,
    select_prompt: fn(Face) -> &'static str,
}

/// `_repeat_faces`: os textos em que a repetição pode ser resolvida. Com o Equilibrium são os
/// dois ("cada vez que você executa *ou repete*").
fn repeat_faces(play: &Play, granting: Face) -> Vec<Face> {
    if equilibrium_active(play) {
        vec![Face::Blue, Face::Orange]
    } else {
        vec![granting]
    }
}

/// `_repeat_block`: o aviso de que há alvo (o `MayRepeatOnceStep` pergunta antes de saber se a
/// seleção obrigatória tem candidato, e um "sim" sem alvo abortaria a ação) e a repetição.
fn repeat_block(r: Repeat, faces: &[Face]) -> Vec<Frame> {
    let k = r.keys;
    let (gate_filters, template) = if let [face] = faces {
        let target = SelectStep::unit((r.select_prompt)(*face), k.target, (r.filters)(*face));
        let attack = AttackSequence {
            target_id_key: Some(k.target),
            ..(r.attack)(*face)
        };
        ((r.filters)(*face), vec![target.into(), attack.into()])
    } else {
        let gate = vec![Filter::Or(
            faces.iter().map(|f| Filter::And((r.filters)(*f))).collect(),
        )];
        let mut template: Vec<Frame> = face_choice(
            "Equilibrium: apply blue or orange text to the repeat?",
            k.choice,
            k.is_blue,
            k.is_orange,
        )
        .into();
        for &face in faces {
            let flag = if face == Face::Blue {
                k.is_blue
            } else {
                k.is_orange
            };
            template.push(active_if(
                flag,
                SelectStep::unit((r.select_prompt)(face), k.target, (r.filters)(face)),
            ));
            template.push(active_if(
                flag,
                AttackSequence {
                    target_id_key: Some(k.target),
                    ..(r.attack)(face)
                },
            ));
        }
        (gate, template)
    };
    vec![
        CountStep {
            skip_immunity_filter: false,
            ..CountStep::units(gate_filters, k.targets)
        }
        .into(),
        Step::CheckContextCondition {
            input_key: k.targets,
            operator: Comparison::Ge,
            threshold: 1,
            output_key: k.can_repeat,
        }
        .into(),
        active_if(
            k.can_repeat,
            MayRepeat {
                prompt: r.prompt,
                ..MayRepeat::once(template)
            },
        ),
    ]
}

fn in_line() -> Filter {
    Filter::InStraightLine { origin: None }
}

fn not_in_line() -> Filter {
    Filter::NotInStraightLine {
        origin: UnitRef::Actor,
    }
}

/// `_adjacent_to_token_or_minion`: a casa do candidato tem ao lado uma ficha (qualquer) ou um
/// lacaio.
fn adjacent_to_token_or_minion() -> Filter {
    Filter::CountMatch {
        sub_filters: vec![
            Filter::Range(RangeFilter {
                min: Some(1),
                max: Some(1),
                origin_hex_key: Some(Key::CmfOriginHex),
                ..Default::default()
            }),
            Filter::Or(vec![
                Filter::UnitType(UnitKind::Minion),
                Filter::TokenType(None),
            ]),
        ],
        min_count: 1,
        max_count: None,
        include_tokens: true,
    }
}

/// `_adjacent_to_enemy_hero`: o candidato (um lacaio inimigo) está ao lado de um herói inimigo.
fn adjacent_to_enemy_hero() -> Filter {
    Filter::count_match(
        vec![
            Filter::UnitType(UnitKind::Hero),
            Filter::enemy(),
            Filter::Range(RangeFilter {
                min: Some(1),
                max: Some(1),
                origin_hex_key: Some(Key::CmfOriginHex),
                ..Default::default()
            }),
        ],
        1,
    )
}

/// `_move_hero`: move um herói no raio em linha reta, de `min` a `max` casas.
fn move_hero(b: &Build, friendly: bool, max_dist: i32) -> Vec<Frame> {
    let (relation, prompt) = if friendly {
        (Filter::friendly(), "Select a friendly hero in radius")
    } else {
        (Filter::enemy(), "Select a enemy hero in radius")
    };
    let (hero, dest) = (b.k.v1, b.k.dest);
    let mut filters = vec![
        Filter::UnitType(UnitKind::Hero),
        relation,
        Filter::within(b.radius()),
        Filter::HasStraightLineDestination {
            distance: 2,
            max_distance: Some(max_dist),
            pass_through: false,
        },
    ];
    filters.extend(b.excl());
    vec![
        SelectStep::unit(prompt, hero, filters).into(),
        SelectStep::hex(
            "Move it in a straight line",
            dest,
            vec![
                Filter::Range(RangeFilter {
                    min: Some(2),
                    max: Some(max_dist),
                    origin: UnitRef::Key(hero),
                    ..Default::default()
                }),
                Filter::StraightLinePath {
                    origin: None,
                    origin_key: Some(hero),
                    pass_through: false,
                },
                Filter::empty(),
            ],
        )
        .into(),
        MoveUnit {
            unit: UnitRef::Key(hero),
            destination_key: dest,
            range: max_dist,
            force_straight_line: true,
            ..Default::default()
        }
        .into(),
    ]
}

/// `_swap`: troca de lugar com uma unidade aliada ou inimiga no raio.
fn swap(b: &Build, friendly: bool) -> Vec<Frame> {
    let (relation, prompt) = if friendly {
        (Filter::friendly(), "Swap with a friendly unit in radius")
    } else {
        (Filter::enemy(), "Swap with a enemy unit in radius")
    };
    let mut filters = vec![relation, Filter::within(b.radius())];
    filters.extend(b.excl());
    vec![
        SelectStep::unit(prompt, b.k.v1, filters).into(),
        Step::SwapUnits {
            unit_a: UnitRef::Id(b.play.me),
            unit_b: UnitRef::Key(b.k.v1),
        }
        .into(),
    ]
}

/// "Pode mover 1 casa" depois da troca da Chaos Gate: `unit` anda para a casa de `dest`, 1 casa
/// a partir de `from` (sem `from`, de quem age).
fn optional_step_one(prompt: &'static str, dest: Key, from: UnitRef, unit: UnitRef) -> [Frame; 2] {
    [
        optional(SelectStep::hex(
            prompt,
            dest,
            vec![
                Filter::Range(RangeFilter {
                    min: Some(1),
                    max: Some(1),
                    origin: from,
                    ..Default::default()
                }),
                Filter::empty(),
            ],
        )),
        active_if(
            dest,
            MoveUnit {
                unit,
                destination_key: dest,
                range: 1,
                ..Default::default()
            },
        ),
    ]
}

/// "Mova até N em linha reta. Coloque uma ficha Magma em cada casa vazia por onde passou ou de
/// onde saiu."
fn path_blue(b: &Build, dist: i32) -> Vec<Frame> {
    let k = b.k;
    let me = b.play.me;
    let prompt = match dist {
        2 => "Move up to 2 spaces in a straight line",
        3 => "Move up to 3 spaces in a straight line",
        _ => "Move up to 4 spaces in a straight line",
    };
    vec![
        Step::RecordHex {
            unit: UnitRef::Id(me),
            output_key: k.origin,
        }
        .into(),
        optional(SelectStep::hex(
            prompt,
            k.dest,
            vec![
                Filter::range(Some(1), Some(dist)),
                Filter::StraightLinePath {
                    origin: None,
                    origin_key: None,
                    pass_through: false,
                },
                Filter::empty(),
            ],
        )),
        active_if(
            k.dest,
            MoveUnit {
                unit: UnitRef::Id(me),
                destination_key: k.dest,
                range: dist,
                force_straight_line: true,
                crossed_obstacles_key: Some(k.crossed),
                success_key: Some(k.succeeded),
                ..Default::default()
            },
        ),
        active_if(
            k.succeeded,
            PlaceTokenTrail {
                token_type: TokenType::Magma,
                origin_hex_key: k.origin,
                dest_key: k.dest,
                owner_key: None,
                excluded_hexes_key: Some(k.crossed),
            },
        ),
    ]
}

/// "Coloque até N fichas Magma no raio."
fn path_orange(b: &Build, dist: i32) -> Vec<Frame> {
    let mut steps = Vec::new();
    for &key in b.k.m.iter().take(dist as usize) {
        steps.push(optional(SelectStep::hex(
            "You may place a Magma token in radius",
            key,
            vec![Filter::within(b.radius()), Filter::empty()],
        )));
        steps.push(active_if(key, PlaceToken::new(TokenType::Magma, key)));
    }
    steps
}

/// O texto azul da carta.
fn blue(kind: Kind, b: &Build) -> Vec<Frame> {
    let (damage, range) = (b.stats.primary_value, b.stats.range);
    match kind {
        Kind::Fire | Kind::FireRepeat => vec![b.ranged_attack(range, [not_in_line()])],
        Kind::Extreme => vec![b.ranged_attack(1, [])],
        Kind::ExtremeRepeat => {
            let mut steps = vec![b.ranged_attack(1, [])];
            let filters = |face: Face| {
                let line = match face {
                    Face::Blue => Filter::within(1),
                    Face::Orange => Filter::range(Some(range), Some(range)),
                };
                let mut f = vec![Filter::UnitType(UnitKind::Minion), Filter::enemy(), line];
                f.extend(b.excl());
                f
            };
            let attack = |face: Face| {
                let reach = if face == Face::Blue { 1 } else { range };
                AttackSequence {
                    is_ranged: true,
                    ..AttackSequence::new(damage, reach)
                }
            };
            steps.extend(repeat_block(
                Repeat {
                    keys: &b.k.ie,
                    prompt: "Repeat once on a minion? ({}/{} done)",
                    filters: &filters,
                    attack: &attack,
                    select_prompt: |face| match face {
                        Face::Blue => "Target an adjacent minion",
                        Face::Orange => "Target a minion at maximum range",
                    },
                },
                &repeat_faces(b.play, Face::Blue),
            ));
            steps
        }
        Kind::ChaosBolt => vec![b.ranged_attack(1, [Filter::UnitType(UnitKind::Minion)])],
        Kind::Combustion { strong } => {
            let victim = b.k.v1;
            let mut filters = vec![
                Filter::UnitType(UnitKind::Hero),
                Filter::enemy(),
                Filter::within(b.radius()),
                adjacent_to_token_or_minion(),
            ];
            filters.extend(b.excl());
            let resolve = if strong {
                Step::ForceDiscardOrDefeat {
                    victim_key: victim,
                    immunity_source: None,
                }
            } else {
                Step::ForceDiscard {
                    victim_key: victim,
                    immunity_source: None,
                }
            };
            vec![
                SelectStep::unit(
                    "An enemy hero in radius adjacent to a token or minion",
                    victim,
                    filters,
                )
                .into(),
                resolve.into(),
            ]
        }
        Kind::MoveLine { max_dist } => move_hero(b, true, max_dist),
        Kind::Swap => swap(b, true),
        Kind::SwapMove => {
            let mut steps = swap(b, true);
            steps.extend(optional_step_one(
                "You may move that unit 1 space",
                b.k.bdest,
                UnitRef::Key(b.k.v1),
                UnitRef::Key(b.k.v1),
            ));
            steps
        }
        Kind::Path { dist } => path_blue(b, dist),
    }
}

/// O texto laranja da carta.
fn orange(kind: Kind, b: &Build) -> Vec<Frame> {
    let (damage, range) = (b.stats.primary_value, b.stats.range);
    let me = b.play.me;
    match kind {
        Kind::Fire => vec![b.ranged_attack(range, [in_line()])],
        Kind::FireRepeat => {
            let mut steps = vec![b.ranged_attack(range, [in_line()])];
            let first = b.k.v1;
            let exclude = b.exclude;
            let filters = |face: Face| {
                let line = match face {
                    Face::Orange => in_line(),
                    Face::Blue => not_in_line(),
                };
                // `ExcludeIdentityFilter(exclude_keys=[ign_{slot}_v1, *exclude])`: o padrão
                // exclui também quem age.
                let mut exclude_keys = vec![first];
                exclude_keys.extend_from_slice(exclude);
                vec![
                    Filter::UnitType(UnitKind::Hero),
                    Filter::enemy(),
                    Filter::within(range),
                    line,
                    Filter::ExcludeIdentity {
                        exclude_self: true,
                        exclude_keys,
                    },
                ]
            };
            let attack = |_: Face| AttackSequence {
                is_ranged: true,
                ..AttackSequence::new(damage, range)
            };
            steps.extend(repeat_block(
                Repeat {
                    keys: &b.k.lf,
                    prompt: "Repeat once on a different enemy hero? ({}/{} done)",
                    filters: &filters,
                    attack: &attack,
                    select_prompt: |face| match face {
                        Face::Orange => {
                            "Target a different enemy hero in range and in a straight line"
                        }
                        Face::Blue => {
                            "Target a different enemy hero in range, not in a straight line"
                        }
                    },
                },
                &repeat_faces(b.play, Face::Orange),
            ));
            steps
        }
        Kind::Extreme | Kind::ExtremeRepeat => {
            vec![b.ranged_attack(range, [Filter::range(Some(range), Some(range))])]
        }
        Kind::ChaosBolt => vec![b.ranged_attack(range, [Filter::UnitType(UnitKind::Hero)])],
        Kind::Combustion { strong } => {
            let victim = b.k.v1;
            let mut filters = vec![
                Filter::UnitType(UnitKind::Minion),
                Filter::enemy(),
                Filter::within(b.radius()),
                adjacent_to_enemy_hero(),
            ];
            filters.extend(b.excl());
            let resolve = if strong {
                Step::DefeatUnit {
                    victim: UnitRef::Key(victim),
                    killer: Some(me),
                    assist_multiplier: 1,
                }
            } else {
                Step::RemoveUnit {
                    unit: UnitRef::Key(victim),
                }
            };
            vec![
                SelectStep::unit(
                    "An enemy minion in radius adjacent to an enemy hero",
                    victim,
                    filters,
                )
                .into(),
                resolve.into(),
            ]
        }
        Kind::MoveLine { max_dist } => move_hero(b, false, max_dist),
        Kind::Swap => swap(b, false),
        Kind::SwapMove => {
            let mut steps = swap(b, false);
            steps.extend(optional_step_one(
                "You may move 1 space",
                b.k.odest,
                UnitRef::Actor,
                UnitRef::Id(me),
            ));
            steps
        }
        Kind::Path { dist } => path_orange(b, dist),
    }
}

fn branch_for_face(kind: Kind, face: Face, b: &Build) -> Vec<Frame> {
    match face {
        Face::Blue => blue(kind, b),
        Face::Orange => orange(kind, b),
    }
}

/// `_equilibrium_branch`: a escolha da face e os dois textos, cada um só se a face foi a
/// escolhida. O passo que já tem guarda (o movimento opcional da Chaos Gate, guardado pela
/// própria casa) fica como está: a chave dele só existe dentro do próprio texto.
fn equilibrium_branch(kind: Kind, b: &Build) -> Vec<Frame> {
    let k = b.k;
    let gated = |mut frames: Vec<Frame>, flag: Key| {
        for f in &mut frames {
            if f.base.active_if.is_none() {
                f.base.active_if = Some(flag);
            }
        }
        frames
    };
    let mut steps: Vec<Frame> = face_choice(
        "Equilibrium: apply blue or orange text?",
        k.choice,
        k.is_blue,
        k.is_orange,
    )
    .into();
    steps.extend(gated(blue(kind, b), k.is_blue));
    steps.extend(gated(orange(kind, b), k.is_orange));
    steps
}

/// `_maybe_ultimate`: com Chaos Incarnate, "vire a moeda e faça a ação de novo com outros alvos".
/// Sem Equilibrium, a repetição é o texto da outra face (a moeda vira, e a virada é conhecida na
/// hora de montar os passos).
fn maybe_ultimate(kind: Kind, play: &Play, stats: CardStats) -> Vec<Frame> {
    if !ultimate_active(play) {
        return Vec::new();
    }
    let exclude = kind.first_target_keys(&SLOT_A);
    let b = Build {
        play,
        stats,
        k: &SLOT_B,
        exclude: &exclude,
    };
    let repeat = if equilibrium_active(play) {
        equilibrium_branch(kind, &b)
    } else {
        branch_for_face(kind, coin_face(play.st).other(), &b)
    };
    let mut template = vec![Frame::from(Step::FlipTieBreakerCoin)];
    template.extend(repeat);
    vec![
        MayRepeat {
            prompt: "Chaos Incarnate: flip the coin and perform this action again with different targets? ({}/{} done)",
            ..MayRepeat::once(template)
        }
        .into(),
    ]
}

#[derive(Debug)]
pub struct Ignatia;

impl HeroEffects for Ignatia {
    fn steps(&self, id: &str, play: &Play, stats: CardStats) -> Option<Vec<Frame>> {
        if id == "equilibrium" {
            return Some(vec![create_effect_step(
                play.card,
                ActiveEffect::new(
                    EffectType::Equilibrium,
                    EffectScope {
                        shape: Shape::Point,
                        range: 0,
                        origin: None,
                        affects: AffectsFilter::SelfOnly,
                    },
                    DurationType::ThisRound,
                ),
            )]);
        }
        let kind = Kind::of(id)?;
        let b = Build {
            play,
            stats,
            k: &SLOT_A,
            exclude: &[],
        };
        let mut steps = if equilibrium_active(play) {
            equilibrium_branch(kind, &b)
        } else {
            branch_for_face(kind, coin_face(play.st), &b)
        };
        steps.extend(maybe_ultimate(kind, play, stats));
        Some(steps)
    }
}

// As chaves de cada execução, uma tabela por `slot` (geradas do nome do Python:
// `ign_a_lf_target`).
const SLOT_A: SlotKeys = SlotKeys {
    v1: Key::IgnAV1,
    dest: Key::IgnADest,
    bdest: Key::IgnABdest,
    odest: Key::IgnAOdest,
    origin: Key::IgnAOrigin,
    crossed: Key::IgnACrossedObstacles,
    succeeded: Key::IgnAMoveSucceeded,
    m: [Key::IgnAM0, Key::IgnAM1, Key::IgnAM2, Key::IgnAM3],
    choice: Key::IgnAChoice,
    is_blue: Key::IgnAIsBlue,
    is_orange: Key::IgnAIsOrange,
    lf: RepeatKeys {
        targets: Key::IgnALfTargets,
        can_repeat: Key::IgnALfCanRepeat,
        target: Key::IgnALfTarget,
        choice: Key::IgnALfChoice,
        is_blue: Key::IgnALfIsBlue,
        is_orange: Key::IgnALfIsOrange,
    },
    ie: RepeatKeys {
        targets: Key::IgnAIeTargets,
        can_repeat: Key::IgnAIeCanRepeat,
        target: Key::IgnAIeTarget,
        choice: Key::IgnAIeChoice,
        is_blue: Key::IgnAIeIsBlue,
        is_orange: Key::IgnAIeIsOrange,
    },
};

const SLOT_B: SlotKeys = SlotKeys {
    v1: Key::IgnBV1,
    dest: Key::IgnBDest,
    bdest: Key::IgnBBdest,
    odest: Key::IgnBOdest,
    origin: Key::IgnBOrigin,
    crossed: Key::IgnBCrossedObstacles,
    succeeded: Key::IgnBMoveSucceeded,
    m: [Key::IgnBM0, Key::IgnBM1, Key::IgnBM2, Key::IgnBM3],
    choice: Key::IgnBChoice,
    is_blue: Key::IgnBIsBlue,
    is_orange: Key::IgnBIsOrange,
    lf: RepeatKeys {
        targets: Key::IgnBLfTargets,
        can_repeat: Key::IgnBLfCanRepeat,
        target: Key::IgnBLfTarget,
        choice: Key::IgnBLfChoice,
        is_blue: Key::IgnBLfIsBlue,
        is_orange: Key::IgnBLfIsOrange,
    },
    ie: RepeatKeys {
        targets: Key::IgnBIeTargets,
        can_repeat: Key::IgnBIeCanRepeat,
        target: Key::IgnBIeTarget,
        choice: Key::IgnBIeChoice,
        is_blue: Key::IgnBIeIsBlue,
        is_orange: Key::IgnBIeIsOrange,
    },
};
