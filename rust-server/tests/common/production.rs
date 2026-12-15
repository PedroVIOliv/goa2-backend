//! The two places where Rust knowingly differs from production (`0f9f937`, rules version 11), and
//! nothing else.
//!
//! Pedro's pull requests #81 and #67 (his `goa2-backend`) are not merged, so the games recorded from
//! production do not have them:
//!
//! - **#81, names instead of ids in player prompts.** Eleven prompt templates (`PROMPTS`) name a unit
//!   ("Wasp", "RED HEAVY Minion") where production wrote its id ("hero_wasp", "minion_3"), and the
//!   tie-break lists "Wasp or Emmitt" where production wrote the list `['hero_wasp', 'hero_emmitt']`.
//! - **#67, the Static Barrier's radius and center.** Every effect in the view carries `barrier_radius`
//!   and `barrier_origin_id` after `named_color`.
//!
//! The recorded data is never edited. Rust's side is turned back into production's form *before* the
//! comparison, so everything else still has to match bit for bit:
//!
//! - `production_prompt` renders the **same structured prompt** the way production wrote it: the template
//!   is swapped for production's and each unit's name becomes its id. Only the templates in `PROMPTS` change;
//!   any other prompt renders as Rust renders it.
//! - `strip_barrier_fields` removes exactly the two new keys from every effect of a view and fails if
//!   an effect lacks them (the view must always carry them).
//!
//! When production gets the two changes the fixtures are re-recorded and this file goes away with its callers.
#![allow(dead_code)]

use goa2::domain::state::{Game, State};
use goa2::domain::wire::{Prompt, V, request_json};
use goa2::engine::Request;
use serde_json::Value;

/// (Rust's template, production's template) of each prompt #81 changed: the arguments that are units
/// become ids again (`V::UnitName` to `V::Unit`, `V::OfferedNames` to `V::Offered`).
pub const PROMPTS: [(&str, &str); 11] = [
    // `ResolveTieBreakerStep`.
    (
        "Team {}, choose who acts first: {}.",
        "Team {}, choose who acts first between {}.",
    ),
    // `ReactionWindowStep`, with and without the combat numbers.
    (
        "{}, select a Defense card. Attack: {}, Defense needed: {} (minion mod: {})",
        "Player {}, select a Defense card. Attack: {}, Defense needed: {} (minion mod: {})",
    ),
    (
        "{}, select a Defense card.",
        "Player {}, select a Defense card.",
    ),
    // The discard prompts of `cards.py`.
    (
        "{}, select a card to discard.",
        "{}, select a card to discard.",
    ),
    (
        "{}, select a card to discard (or be Defeated).",
        "{}, select a card to discard (or be Defeated).",
    ),
    (
        "{}, select a {} card to discard.",
        "{}, select a {} card to discard.",
    ),
    // The minion prompts: protect, respawn, return to the Battle Zone.
    (
        "Discard a card to protect {}?",
        "Discard a card to protect {}?",
    ),
    ("Select space to respawn {}.", "Select space to respawn {}."),
    (
        "Team {}, choose destination for {} to return to Battle Zone.",
        "Team {}, choose destination for {} to return to Battle Zone.",
    ),
    // The hero respawn prompts.
    (
        "Select spawn location for {}",
        "Select spawn location for {}",
    ),
    (
        "{} is defeated. Respawn at an empty spawn point?",
        "Hero {} is defeated. Respawn at an empty spawn point?",
    ),
];

/// The prompt as production wrote it, when #81 changed it; `None` for every other prompt.
fn production_form(prompt: &Prompt) -> Option<Prompt> {
    let (_, old) = PROMPTS.iter().find(|(new, _)| *new == prompt.text)?;
    let mut out = *prompt;
    out.text = old;
    for arg in &mut out.args {
        *arg = match *arg {
            V::UnitName(e) => V::Unit(e),
            V::OfferedNames => V::Offered,
            other => other,
        };
    }
    Some(out)
}

/// The request's text as production wrote it.
pub fn production_prompt(game: &Game, st: &State, request: &Request) -> String {
    production_form(&request.prompt)
        .unwrap_or(request.prompt)
        .render(game, st, &request.options)
}

/// `request_json` with the prompt as production wrote it.
pub fn production_request_json(game: &Game, st: &State, request: &Request) -> Value {
    let mut json = request_json(game, st, request);
    json["prompt"] = production_prompt(game, st, request).into();
    json
}

/// Removes `barrier_radius` and `barrier_origin_id` from every effect of `view` (`view["effects"]`).
/// Panics if an effect lacks one of them: the view carries both on every effect.
pub fn strip_barrier_fields(view: &mut Value) {
    let Some(effects) = view.get_mut("effects").and_then(Value::as_array_mut) else {
        return;
    };
    for effect in effects {
        let effect = effect.as_object_mut().expect("an effect is an object");
        for key in ["barrier_radius", "barrier_origin_id"] {
            assert!(
                effect.remove(key).is_some(),
                "the effect view lacks `{key}`: {effect:?}"
            );
        }
    }
}

/// A message to a client with the effects of its `view` in production's form (#67 only).
pub fn production_fields(message: &mut Value) {
    if let Some(view) = message.get_mut("view") {
        strip_barrier_fields(view);
    }
}

/// A message to a client (`STATE_UPDATE`, `ACTION_RESULT`) in production's form: the effects without the two
/// barrier fields and the open request's prompt as production wrote it. `st` is the state the message was built
/// from; a prompt that is not `st`'s open request's (as Rust renders it) is left alone, so a message from some other
/// moment keeps failing the comparison instead of being excused.
pub fn production_message(message: &mut Value, game: &Game, st: &State) {
    production_fields(message);
    let Some(request) = st.request.as_ref() else {
        return;
    };
    let Some(prompt) = message
        .get_mut("input_request")
        .and_then(|r| r.get_mut("prompt"))
    else {
        return;
    };
    if prompt.as_str() == Some(request.prompt.render(game, st, &request.options).as_str()) {
        *prompt = production_prompt(game, st, request).into();
    }
}
