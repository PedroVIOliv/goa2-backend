//! "Efeito sem braço": nenhum herói pronto chega a um `not_ported!` de `src/effects/mod.rs`.
//!
//! Os sete `not_ported!("efeito {id}: <gancho>")` dos despachos de `src/effects/mod.rs` disparam
//! quando o Rust procura o braço de um efeito num gancho e não acha. A regra do projeto é que um
//! herói pronto nunca chega lá. Este teste prova, para cada carta de cada herói pronto (baralho,
//! feitiços e ultimate), que o braço existe em **cada gancho que o Python define para o efeito**
//! (`tests/fixtures/ganchos.json`, exportado do Python por `tools/conferencia/export_ganchos.py`,
//! independente da tabela `data/effects.json` que o motor lê).
//!
//! Como: o teste chama o gancho de verdade (`effects::get_steps`, `get_defense_steps`,
//! `get_on_block_steps`, `get_passive_steps`, `should_offer_passive`, `on_ultimate_unlocked`,
//! `prevents_action`) numa partida criada com o herói, dentro de `catch_unwind`. Um pânico que não
//! é o `not_ported!` do despacho ("não portado: efeito ...") é de outro motivo (o braço existe e
//! precisava de um contexto que a mesa recém-criada não tem) e não conta; o do despacho é o braço
//! que falta. Para os ganchos que o Python **não** sobrescreve (o padrão do `CardEffect`), o teste
//! chama os que o Rust despacha sem consultar a tabela (`get_steps` e `get_passive_steps`): o
//! padrão do Python é uma lista vazia, e o Rust tem de ter um braço que a devolve.
//!
//! Uma prova de que o teste enxerga a falta: a mesma chamada, com a Cordelia (beta, sem arquivo
//! de herói), tem de dar o pânico do despacho.

use goa2::data::{HeroDef, Trigger};
use goa2::domain::board::Board;
use goa2::domain::state::{CardId, Game, GameType, State, create_game};
use goa2::effects;
use serde_json::Value;
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};

const GANCHOS: &str = include_str!("fixtures/ganchos.json");

/// Os métodos públicos de `CardEffect` que o teste sabe conferir, e como.
const HOOKS: &[&str] = &[
    "build_steps",
    "build_defense_steps",
    "build_on_block_steps",
    "get_passive_steps",
    "should_offer_passive",
    "on_ultimate_unlocked",
    "get_action_prevention_reason",
    // Dados que o motor lê da tabela exportada: o teste compara a contagem com a do fixture.
    "get_passive_config",
    "get_passive_configs",
    "get_stat_auras",
    "get_movement_aura",
];

/// Chama `f` e devolve o pânico do despacho de efeito (`not_ported!("efeito {id}: ...")`), se houver.
fn missing_arm(f: impl FnOnce()) -> Option<String> {
    let panic = catch_unwind(AssertUnwindSafe(f)).err()?;
    let msg = panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default();
    msg.starts_with("não portado: efeito ").then_some(msg)
}

fn table(heroes: &[HeroDef], hero: &str) -> (Game, State) {
    let opponent = if hero == "Brogan" { "Arien" } else { "Brogan" };
    create_game(
        Board::builtin("forgotten_island").unwrap(),
        heroes,
        &[hero],
        &[opponent],
        GameType::Quick,
        1,
    )
    .unwrap()
}

/// As cartas do herói 0 da mesa: (carta, é feitiço).
fn cards_of(game: &Game) -> Vec<(CardId, bool)> {
    let h = &game.heroes[0];
    let mut cards: Vec<(CardId, bool)> = h.deck.clone().map(|c| (c, false)).collect();
    cards.extend(h.spells.clone().map(|c| (c, true)));
    cards.extend(h.ultimate.map(|c| (c, false)));
    cards
}

/// Chama os ganchos do efeito da carta. Devolve os braços que faltam: (gancho, mensagem).
fn probe(
    game: &Game,
    st: &mut State,
    card: CardId,
    entry: &Value,
    overridden: &BTreeSet<&str>,
) -> Vec<(String, String)> {
    let mut missing = Vec::new();
    let mut note = |hook: &str, m: Option<String>| {
        if let Some(m) = m {
            missing.push((hook.to_string(), m));
        }
    };
    // `get_steps` não consulta a tabela (o padrão do Python é `[]`): sempre.
    note(
        "build_steps",
        missing_arm(|| {
            effects::get_steps(game, st, 0, card);
        }),
    );
    if overridden.contains("build_defense_steps") {
        note(
            "build_defense_steps",
            missing_arm(|| {
                effects::get_defense_steps(game, st, 0, card);
            }),
        );
    }
    if overridden.contains("build_on_block_steps") {
        note(
            "build_on_block_steps",
            missing_arm(|| {
                effects::get_on_block_steps(game, st, 0, card);
            }),
        );
    }
    let triggers: Vec<Trigger> = game
        .effect(card)
        .map(|e| e.passives.iter().map(|p| p.trigger).collect())
        .unwrap_or_default();
    assert_eq!(
        triggers.len() as u64,
        entry["n_passive_configs"].as_u64().unwrap(),
        "passivas de {}",
        game.cards[card as usize].effect_id
    );
    for trigger in triggers {
        // `get_passive_steps` também não consulta a tabela.
        note(
            "get_passive_steps",
            missing_arm(|| {
                effects::get_passive_steps(game, st, 0, card, trigger);
            }),
        );
        if overridden.contains("should_offer_passive") {
            note(
                "should_offer_passive",
                missing_arm(|| {
                    effects::should_offer_passive(game, st, 0, card, trigger);
                }),
            );
        }
    }
    if overridden.contains("on_ultimate_unlocked") {
        note(
            "on_ultimate_unlocked",
            missing_arm(|| effects::on_ultimate_unlocked(game, st, 0, card)),
        );
    }
    if overridden.contains("get_action_prevention_reason") {
        let actor = st.hero_entity(0);
        note(
            "get_action_prevention_reason",
            missing_arm(|| {
                effects::prevents_action(
                    game,
                    st,
                    (0, card),
                    actor,
                    goa2::data::Action::Attack,
                    None,
                );
            }),
        );
    }
    missing
}

#[test]
fn every_hook_the_python_defines_has_an_arm_in_every_ready_hero() {
    let fixture: Value = serde_json::from_str(GANCHOS).unwrap();
    let interface: BTreeSet<&str> = fixture["card_effect_public"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    // O motor do Python só chama estes nomes num efeito (`grep` em `goa2/engine`, `domain` e `server`).
    for name in &interface {
        assert!(
            HOOKS.contains(name)
                || [
                    "get_steps",
                    "get_steps_with_stats",
                    "get_defense_steps",
                    "get_on_block_steps"
                ]
                .contains(name)
                || *name == "plays_two_cards",
            "a interface de CardEffect ganhou `{name}`: o teste não sabe conferir"
        );
    }

    let heroes = goa2::data::heroes().unwrap();
    // A prova de que o teste enxerga a falta: a Cordelia (beta) não tem arquivo de herói.
    let (game, st) = table(&heroes, "Cordelia");
    let first = cards_of(&game)[0].0;
    let control = {
        let silent = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let r = missing_arm(|| {
            effects::get_steps(&game, &st, 0, first);
        });
        std::panic::set_hook(silent);
        r
    };
    assert!(
        control
            .as_deref()
            .is_some_and(|m| m.contains("build_steps")),
        "o teste não enxerga um braço que falta: {control:?}"
    );

    // Daqui para a frente o pânico do despacho é o que se procura: sem barulho no terminal.
    let silent = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));

    let ready: Vec<&HeroDef> = heroes
        .iter()
        .filter(|h| effects::hero_is_ready(h).unwrap())
        .collect();
    assert_eq!(ready.len(), 32, "os heróis prontos");
    let mut failures: Vec<String> = Vec::new();
    let (mut effects_seen, mut hooks_checked) = (BTreeSet::new(), 0usize);
    for hero in &ready {
        let (game, mut st) = table(&heroes, &hero.name);
        for (card, is_spell) in cards_of(&game) {
            let id = game.cards[card as usize].effect_id.clone();
            let section = if is_spell { "spells" } else { "effects" };
            // `spell_info`: o registro dos feitiços vale primeiro, o das cartas é o reserva.
            let entry = fixture[section]
                .get(&id)
                .or_else(|| fixture["effects"].get(&id));
            let Some(entry) = entry else {
                // Uma ultimate sem efeito registrado (a Over the Top da Brynn) não tem passos.
                assert!(
                    game.effect(card).is_none(),
                    "{}: a carta {id} tem efeito no Rust e não no Python",
                    hero.name
                );
                continue;
            };
            let info = game
                .effect(card)
                .unwrap_or_else(|| panic!("{}: a carta {id} não tem efeito no Rust", hero.name));
            let public: Vec<&str> = entry["public"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            // Nome público que o teste não sabe conferir (um gancho novo, ou um método solto).
            for name in &public {
                if !HOOKS.contains(name) {
                    failures.push(format!(
                        "{}/{id}: o Python define `{name}` e o teste não sabe conferir",
                        hero.name
                    ));
                }
            }
            let overridden: BTreeSet<&str> = public.iter().copied().collect();
            // A tabela embutida que o motor lê tem de dizer o mesmo que o fixture.
            let table_says = [
                ("build_defense_steps", info.defense_steps),
                ("build_on_block_steps", info.on_block_steps),
                ("get_action_prevention_reason", info.prevents_action),
                ("should_offer_passive", info.should_offer_passive),
                ("on_ultimate_unlocked", info.on_ultimate_unlocked),
            ];
            for (hook, flag) in table_says {
                if flag != overridden.contains(hook) {
                    failures.push(format!(
                        "{}/{id}: `{hook}` é {} na tabela do motor e {} no Python",
                        hero.name,
                        flag,
                        overridden.contains(hook)
                    ));
                }
            }
            if info.stat_auras.len() as u64 != entry["n_stat_auras"].as_u64().unwrap()
                || info.moves_through_obstacles != entry["has_movement_aura"].as_bool().unwrap()
                || info.plays_two_cards != entry["plays_two_cards"].as_bool().unwrap()
            {
                failures.push(format!(
                    "{}/{id}: auras ou `plays_two_cards` diferem",
                    hero.name
                ));
            }
            // O oitavo `not_ported!` de `src/effects/mod.rs` (`aura_bonus`): uma aura de valor sem
            // bônus fixo cujo filtro de contagem o Rust não traduziu para quando alguém a consulta.
            for aura in &info.stat_auras {
                if aura.flat_bonus.is_none() && aura.count_filters.is_none() {
                    failures.push(format!(
                        "{}/{id}: aura de {:?} sem bônus fixo e sem filtro de contagem traduzido",
                        hero.name, aura.stat_type
                    ));
                }
            }
            for (hook, message) in probe(&game, &mut st, card, entry, &overridden) {
                failures.push(format!(
                    "{}/{id}: sem braço em `{hook}` ({message})",
                    hero.name
                ));
            }
            effects_seen.insert(id);
            hooks_checked += public.len();
        }
    }
    std::panic::set_hook(silent);
    assert!(
        failures.is_empty(),
        "{} falhas:\n{}",
        failures.len(),
        failures.join("\n")
    );
    // 32 heróis prontos: 18 cartas (17 em três deles, a ultimate da Brynn não tem efeito) e os 22
    // feitiços do Gydion. O número só confere que o laço não ficou vazio.
    assert!(
        effects_seen.len() > 550,
        "efeitos vistos: {}",
        effects_seen.len()
    );
    assert!(hooks_checked > 600, "ganchos vistos: {hooks_checked}");
    eprintln!(
        "{} heróis, {} efeitos distintos, {} ganchos do Python conferidos",
        ready.len(),
        effects_seen.len(),
        hooks_checked
    );
}
