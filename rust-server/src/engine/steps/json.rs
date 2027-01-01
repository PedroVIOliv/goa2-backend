//! The steps an override may put in an effect's `finishing_steps` (`add_effect`), read from JSON.
//!
//! Python validates the list against the whole step union (`step_types.AnyStep`, a union tagged by
//! `type`, with 136 steps) when `ActiveEffect.model_validate` runs. Rust keeps a step as a typed `Step`, and
//! can build one here only for the types listed in `read_step`; every other tag of the union is a step
//! Python takes and this server does not (refused, saying so), and a text that is not a tag of the union
//! is refused as Python refuses it. What the subset has in common: no filters, no nested steps, and
//! cards and units named by their literal id.

use crate::domain::state::{Game, State};
use crate::engine::context::Key;
use crate::engine::overrides::lax_int;
use crate::engine::steps::Step;
use crate::engine::{Base, Frame};
use serde_json::{Map, Value};

/// The tags of Python's step union (`AnyStep`), sorted: what `type` may say.
const PYTHON_STEP_TYPES: [&str; 136] = [
    "add_context_value",
    "advance_turn",
    "apply_after_attack_card_text",
    "ask_confirmation",
    "attack_sequence",
    "cancel_effects",
    "cast_spell",
    "check_adjacency",
    "check_context_condition",
    "check_distance",
    "check_hero_defeated_this_round",
    "check_lane_push",
    "check_minion_protection",
    "check_passive_abilities",
    "check_solo_win",
    "check_target_defeated",
    "check_unit_filters",
    "check_unit_on_board",
    "check_unit_type",
    "check_zone_change",
    "choose_acting_piece",
    "choose_card_color",
    "choose_minion_removal",
    "choose_rune",
    "co_directional_drag",
    "collect_units",
    "combine_boolean_context",
    "compute_distance",
    "compute_hex",
    "confirm_resolution",
    "convert_card_to_item",
    "count",
    "count_adjacent_enemies",
    "count_cards",
    "create_effect",
    "defeat_unit",
    "directional_move_units",
    "discard_card",
    "end_phase",
    "end_phase_cleanup",
    "fast_travel",
    "fast_travel_sequence",
    "fast_travel_unit",
    "finalize_hero_turn",
    "find_next_actor",
    "finished_expiring_effect",
    "flip_tie_breaker_coin",
    "for_each",
    "force_defense_card_movement",
    "force_discard",
    "force_discard_by_color",
    "force_discard_or_defeat",
    "gain_coins",
    "gain_item",
    "guess_card_color",
    "lane_push",
    "laugh",
    "log_message",
    "lose_coins",
    "mark_passive_used",
    "may_repeat_once",
    "mine_path_choice",
    "minion_battle",
    "move_sequence",
    "move_token",
    "move_toward_target",
    "move_unit",
    "multi_select",
    "offer_passive",
    "offer_rock_ultimate",
    "perform_card_action",
    "perform_primary_action",
    "place_marker",
    "place_runes",
    "place_token",
    "place_token_batch",
    "place_token_trail",
    "place_tokens_in_line",
    "place_turret",
    "place_unit",
    "prepare_spellbook",
    "push_unit",
    "razzle_mirrored_push",
    "reaction_window",
    "record_hex",
    "record_target",
    "remove_hero_piece",
    "remove_marker",
    "remove_prepared_spells",
    "remove_token",
    "remove_turret",
    "remove_unit",
    "resolve_card",
    "resolve_card_text",
    "resolve_combat",
    "resolve_defense_text",
    "resolve_displacement",
    "resolve_on_block_effect",
    "resolve_pre_action_discard",
    "resolve_pre_action_movement",
    "resolve_tie_breaker",
    "resolve_turn_start_hex",
    "resolve_upgrades",
    "respawn_hero",
    "respawn_minion",
    "respawn_minion_at_hex",
    "restore_action_context",
    "restore_action_type",
    "restore_card_initiative",
    "restore_spent_life_counter",
    "retrieve_card",
    "retrieve_unresolved_card",
    "return_minion_to_zone",
    "reveal_and_resolve_guess",
    "reveal_hand_card",
    "round_reset",
    "schedule_action_control",
    "schedule_journey_return",
    "select_step",
    "set_acting_piece",
    "set_actor",
    "set_card_initiative",
    "set_context_flag",
    "snapshot_adjacent_heroes",
    "spawn_hero_piece",
    "spend_additional_life_counter",
    "steal_coins",
    "swap_card",
    "swap_item_card",
    "swap_resolved_cards",
    "swap_units",
    "swap_with_deck_card",
    "trigger_game_over",
    "trigger_mine",
    "validate_repeat",
    "wish_sequence",
];

/// `finishing_steps`: every item must be a step of the subset.
pub fn read_steps(game: &Game, st: &State, items: &[Value]) -> Result<Vec<Frame>, String> {
    items
        .iter()
        .enumerate()
        .map(|(i, item)| read_step(game, st, item).map_err(|why| format!("step {i}: {why}")))
        .collect()
}

fn read_step(game: &Game, st: &State, value: &Value) -> Result<Frame, String> {
    let Value::Object(obj) = value else {
        return Err("a step must be an object".into());
    };
    let kind = match obj.get("type") {
        Some(Value::String(kind)) => kind.as_str(),
        _ => "",
    };
    let step = match kind {
        "restore_card_initiative" => restore_card_initiative(game, obj)?,
        known if PYTHON_STEP_TYPES.contains(&known) => {
            return Err(format!(
                "the step type {known:?} is not supported by this server"
            ));
        }
        other => return Err(format!("the step type {other:?} does not exist")),
    };
    Ok(Frame {
        base: base(st, obj)?,
        step,
    })
}

/// The `GameStep` fields every step has. `step_id` and `pending_request_id` are bookkeeping and are
/// not kept; `pending_input` is the answer a step already holds, which a step that has not started
/// does not.
fn base(_st: &State, obj: &Map<String, Value>) -> Result<Base, String> {
    if obj.get("pending_input").is_some_and(|v| !v.is_null()) {
        return Err("pending_input is not supported by this server".into());
    }
    let key = |name: &str| -> Result<Option<Key>, String> {
        match obj.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(text)) if text.is_empty() => Ok(None),
            Some(Value::String(text)) => Key::from_name(text)
                .map(Some)
                .ok_or_else(|| format!("the context key {text:?} is not supported by this server")),
            Some(_) => Err(format!("{name} must be a string")),
        }
    };
    Ok(Base {
        pending: None,
        optional: !lax_bool(obj, "is_mandatory", true)?,
        active_if: key("active_if_key")?,
        skip_if: key("skip_if_key")?,
    })
}

/// A boolean as Pydantic reads it in the default mode.
fn lax_bool(obj: &Map<String, Value>, name: &str, default: bool) -> Result<bool, String> {
    match obj.get(name) {
        None => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::Number(n)) => match n.as_f64() {
            Some(0.0) => Ok(false),
            Some(1.0) => Ok(true),
            _ => Err(format!("{name} must be a boolean")),
        },
        Some(Value::String(text)) => match text.trim().to_ascii_lowercase().as_str() {
            "0" | "off" | "f" | "false" | "n" | "no" => Ok(false),
            "1" | "on" | "t" | "true" | "y" | "yes" => Ok(true),
            _ => Err(format!("{name} must be a boolean")),
        },
        Some(_) => Err(format!("{name} must be a boolean")),
    }
}

fn text<'a>(obj: &'a Map<String, Value>, name: &str) -> Result<&'a str, String> {
    match obj.get(name) {
        Some(Value::String(s)) => Ok(s),
        Some(_) => Err(format!("{name} must be a string")),
        None => Err(format!("{name} is required")),
    }
}

fn int(obj: &Map<String, Value>, name: &str) -> Result<i128, String> {
    match obj.get(name) {
        Some(v) => lax_int(v).map_err(|(_, why)| format!("{name}: {why}")),
        None => Err(format!("{name} is required")),
    }
}

/// `RestoreCardInitiativeStep(card_id, original_initiative)`: a card id the game does not have is a
/// step that does nothing in Python (`get_card_by_id` finds none), so it becomes a step that does
/// nothing here. The initiative is kept in 7 bits next to the printed-value mark.
fn restore_card_initiative(game: &Game, obj: &Map<String, Value>) -> Result<Step, String> {
    let card = text(obj, "card_id")?;
    let original = int(obj, "original_initiative")?;
    let original = u8::try_from(original)
        .ok()
        .filter(|n| *n < crate::domain::state::CardInst::PRINTED)
        .ok_or("original_initiative is out of range on this server")?;
    Ok(match game.card_by_id(card) {
        Some(card) => Step::RestoreCardInitiative { card, original },
        None => Step::LogMessage,
    })
}
