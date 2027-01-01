//! The types of the active effects.

use goa2::domain::board::Board;
use goa2::domain::state::{GameType, create_game};
use goa2::engine::active::{
    ActiveEffect, AffectsFilter, DurationType, EffectScope, EffectType, Shape, create_effect,
};

/// Every kind of active effect has a query in Rust (NebKher's illusion was the last to get its
/// own, in batch 11): creating one of any kind does not stop the game.
#[test]
fn effect_types_are_created() {
    let heroes = goa2::data::heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    let (game, st) =
        create_game(board, &heroes, &["Arien"], &["Brogan"], GameType::Long, 1).unwrap();
    let create = |effect_type: EffectType| {
        let scope = EffectScope {
            shape: Shape::Global,
            range: 0,
            origin: None,
            affects: AffectsFilter::AllUnits,
        };
        let effect = ActiveEffect::new(effect_type, scope, DurationType::ThisTurn);
        let mut st = st.clone();
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            create_effect(&game, &mut st, effect)
        }))
    };
    assert!(
        create(EffectType::IllusionMinionEquivalence)
            .unwrap()
            .is_some()
    );
    assert!(create(EffectType::AreaStatModifier).unwrap().is_some());
    // EQUILIBRIUM's query is Ignatia's (`effects/ignatia.rs`), ENRAGED's is Ursafar's.
    assert!(create(EffectType::Equilibrium).unwrap().is_some());
    assert!(create(EffectType::Enraged).unwrap().is_some());
    assert!(create(EffectType::TopologySplit).unwrap().is_some());
}
