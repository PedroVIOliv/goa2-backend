//! "Effect without an arm": no ready hero reaches a `not_ported!` in `src/effects/mod.rs`.
//!
//! The seven `not_ported!("effect {id}: <hook>")` of the dispatches in `src/effects/mod.rs` fire
//! when Rust looks for an effect's arm in a hook and does not find it. The project rule is that a
//! ready hero never gets there. This test proves, for each card of each ready hero (deck,
//! spells and ultimate), that the arm exists in **each hook Python defines for the effect**
//! (`tests/fixtures/ganchos.json`, exported from Python by `tools/conferencia/export_ganchos.py`,
//! independent of the `data/effects.json` table the engine reads).
//!
//! How: the test calls the real hook (`effects::get_steps`, `get_defense_steps`,
//! `get_on_block_steps`, `get_passive_steps`, `should_offer_passive`, `on_ultimate_unlocked`,
//! `prevents_action`) in a game created with the hero, inside `catch_unwind`. A panic that is not
//! the dispatch's `not_ported!` ("not ported: effect ...") is from another cause (the arm exists and
//! needed a context the freshly created table does not have) and does not count; the dispatch's is the arm
//! that is missing. For the hooks Python does **not** override (the `CardEffect` default), the test
//! calls the ones Rust dispatches without consulting the table (`get_steps` and `get_passive_steps`):
//! Python's default is an empty list, and Rust must have an arm that returns it.
//!
//! A proof that the test sees the gap: the same call, with Cordelia (beta, with no hero
//! file), must give the dispatch's panic.

use goa2::data::{HeroDef, Trigger};
use goa2::domain::board::Board;
use goa2::domain::state::{CardId, Game, GameType, State, create_game};
use goa2::effects;
use serde_json::Value;
use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};

const GANCHOS: &str = include_str!("fixtures/ganchos.json");

/// The public methods of `CardEffect` the test knows how to check, and how.
const HOOKS: &[&str] = &[
    "build_steps",
    "build_defense_steps",
    "build_on_block_steps",
    "get_passive_steps",
    "should_offer_passive",
    "on_ultimate_unlocked",
    "get_action_prevention_reason",
    // Data the engine reads from the exported table: the test compares the count with the fixture's.
    "get_passive_config",
    "get_passive_configs",
    "get_stat_auras",
    "get_movement_aura",
];

/// Calls `f` and returns the effect-dispatch panic (`not_ported!("effect {id}: ...")`), if any.
fn missing_arm(f: impl FnOnce()) -> Option<String> {
    let panic = catch_unwind(AssertUnwindSafe(f)).err()?;
    let msg = panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default();
    msg.starts_with("not ported: effect ").then_some(msg)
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

/// The cards of the table's hero 0: (card, is a spell).
fn cards_of(game: &Game) -> Vec<(CardId, bool)> {
    let h = &game.heroes[0];
    let mut cards: Vec<(CardId, bool)> = h.deck.clone().map(|c| (c, false)).collect();
    cards.extend(h.spells.clone().map(|c| (c, true)));
    cards.extend(h.ultimate.map(|c| (c, false)));
    cards
}

/// Calls the hooks of the card's effect. Returns the missing arms: (hook, message).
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
    // `get_steps` does not consult the table (Python's default is `[]`): always.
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
        "passives of {}",
        game.cards[card as usize].effect_id
    );
    for trigger in triggers {
        // `get_passive_steps` does not consult the table either.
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
    // Python's engine only calls these names on an effect (`grep` in `goa2/engine`, `domain` and `server`).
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
            "the CardEffect interface gained `{name}`: the test does not know how to check it"
        );
    }

    let heroes = goa2::data::heroes().unwrap();
    // The proof that the test sees the gap: Cordelia (beta) has no hero file.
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
        "the test does not see an arm that is missing: {control:?}"
    );

    // From here on the dispatch panic is what is sought: no noise in the terminal.
    let silent = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));

    let ready: Vec<&HeroDef> = heroes
        .iter()
        .filter(|h| effects::hero_is_ready(h).unwrap())
        .collect();
    assert_eq!(ready.len(), 32, "the ready heroes");
    let mut failures: Vec<String> = Vec::new();
    let (mut effects_seen, mut hooks_checked) = (BTreeSet::new(), 0usize);
    for hero in &ready {
        let (game, mut st) = table(&heroes, &hero.name);
        for (card, is_spell) in cards_of(&game) {
            let id = game.cards[card as usize].effect_id.clone();
            let section = if is_spell { "spells" } else { "effects" };
            // `spell_info`: the spell registry counts first, the cards' is the fallback.
            let entry = fixture[section]
                .get(&id)
                .or_else(|| fixture["effects"].get(&id));
            let Some(entry) = entry else {
                // An ultimate with no registered effect (Brynn's Over the Top) has no steps.
                assert!(
                    game.effect(card).is_none(),
                    "{}: card {id} has an effect in Rust and not in Python",
                    hero.name
                );
                continue;
            };
            let info = game
                .effect(card)
                .unwrap_or_else(|| panic!("{}: card {id} has no effect in Rust", hero.name));
            let public: Vec<&str> = entry["public"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap())
                .collect();
            // A public name the test does not know how to check (a new hook, or a loose method).
            for name in &public {
                if !HOOKS.contains(name) {
                    failures.push(format!(
                        "{}/{id}: Python defines `{name}` and the test does not know how to check it",
                        hero.name
                    ));
                }
            }
            let overridden: BTreeSet<&str> = public.iter().copied().collect();
            // The embedded table the engine reads must say the same as the fixture.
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
                        "{}/{id}: `{hook}` is {} in the engine's table and {} in Python",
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
                    "{}/{id}: auras or `plays_two_cards` differ",
                    hero.name
                ));
            }
            // The eighth `not_ported!` in `src/effects/mod.rs` (`aura_bonus`): a value aura with no
            // fixed bonus whose count filter Rust did not translate stops when someone queries it.
            for aura in &info.stat_auras {
                if aura.flat_bonus.is_none() && aura.count_filters.is_none() {
                    failures.push(format!(
                        "{}/{id}: aura of {:?} with no fixed bonus and no translated count filter",
                        hero.name, aura.stat_type
                    ));
                }
            }
            for (hook, message) in probe(&game, &mut st, card, entry, &overridden) {
                failures.push(format!(
                    "{}/{id}: no arm in `{hook}` ({message})",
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
        "{} failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    // 32 ready heroes: 18 cards (17 in three of them, Brynn's ultimate has no effect) and Gydion's 22
    // spells. The number only checks that the loop did not end up empty.
    assert!(
        effects_seen.len() > 550,
        "effects seen: {}",
        effects_seen.len()
    );
    assert!(hooks_checked > 600, "ganchos vistos: {hooks_checked}");
    eprintln!(
        "{} heroes, {} distinct effects, {} Python hooks checked",
        ready.len(),
        effects_seen.len(),
        hooks_checked
    );
}
