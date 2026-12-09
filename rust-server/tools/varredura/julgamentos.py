"""Verdicts of the sweep: what `inventario.py` does not decide on its own.

The script looks for each Python name in Rust; what it does not find falls here. A verdict counts per
module (`MODULOS`), per symbol (`SIMBOLOS`, key `module::Class.method` or `module::function`) or
per `Enum` value (`VALORES_ENUM`). Without a verdict, a symbol with no pair and referenced becomes **b**
(still to port) and one with no reference at all in `src/` becomes **d** (dead). Each verdict carries the
reason, so the next sweep does not repeat the conversation.

Classes: a ported, b still to port, c left out on purpose, d dead code in Python.
"""

import re

BETA_MODULES = {"cordelia"}
BETA_REASON = "beta (`is_playtest`): Cordelia only comes in when it is officially released"

IA = "AI, covered in `docs/pesquisa/bot-no-rust.md`"
TESTE_PY = "Python test hero (outside the hero registry; only `tests/` creates it)"
FERRAMENTA = "development tool (not part of the game)"

# module (path relative to src/, as ast reads it) -> (class, reason). Holds for every symbol of the
# module that Rust does not have.
MODULOS = {
    "goa2/data/heroes/cordelia.py": ("c", BETA_REASON),
    "goa2/scripts/cordelia_effects.py": ("c", BETA_REASON),
    "goa2/scripts/playtest.py": ("c", FERRAMENTA + ": test games in the terminal"),
    "goa2/scripts/replay.py": ("c", FERRAMENTA + ": redoes a log in the terminal"),
    "goa2/scripts/demo_step_engine.py": ("c", FERRAMENTA + ": demonstration"),
    "goa2/scripts/check_card_items.py": ("c", FERRAMENTA + ": checks the card data"),
    "goa2/scripts/migrate_shares.py": ("c", FERRAMENTA + ": migrates links from old Python versions"),
    "goa2/domain/card_knowledge.py": ("c", IA + ": the draw of the hidden hand (`determinize`)"),
    "goa2/data/heroes/knight.py": ("c", TESTE_PY),
    "goa2/data/heroes/rogue.py": ("c", TESTE_PY),
    "goa2/scripts/rogue_effects.py": ("c", TESTE_PY),
    "goa2/server/bots.py": ("c", IA + " (the `random` one is already in `server/src/bots.rs`)"),
    "goa2/server/bot_factory.py": ("c", IA),
    "goa2/server/bounded_compute.py": ("c", IA + ": the bot's search processes"),
    "goa2/server/workers.py": ("c", IA + ": warm-up of the search processes"),
}

# The Python server (`goa2/server/`) was redesigned in Rust (`docs/pesquisa/servidor-rust.md`, section
# 2.1): the names change, and the check is the probe (section 7). Here, the owner of each module; what Rust
# does not have comes out separately, in `SIMBOLOS`.
DONOS_SERVIDOR = {
    "admin.py": "`server/src/rest_replay.rs`, `config.rs`",
    "app.py": "`server/src/main.rs`, `lib.rs`, `registry.rs` (the periodic cleanup)",
    "bot_models.py": "`server/src/bot_spec.rs`",
    "bug_reports.py": "`server/src/bugs.rs`",
    "draft_registry.py": "`server/src/draft_registry.rs`",
    "draft_ws.py": "`server/src/draft_ws.rs`",
    "errors.py": "`server/src/rest.rs` (the text of each error is Python's)",
    "game_logger.py": "`server/src/textlog.rs`",
    "map_paths.py": "`src/domain/board.rs` (the 6 maps are embedded in the binary)",
    "models.py": "`server/src/rest.rs`, `rest_draft.rs`, `bot_spec.rs` (structs `serde`)",
    "overrides.py": "`server/src/overrides.rs`",
    "player_names.py": "`server/src/registry.rs`",
    "rate_limit.py": "`server/src/rate_limit.rs`",
    "registry.py": "`server/src/registry.rs`, `store.rs`",
    "replay.py": "`server/src/store.rs`, `replays.rs`, `src/engine/replay.rs`",
    "routes_bug_reports.py": "`server/src/rest_bugs.rs`",
    "routes_draft.py": "`server/src/rest_draft.rs`",
    "routes_heroes.py": "`server/src/rest.rs`",
    "routes_overrides.py": "`server/src/rest.rs`, `history.rs`",
    "routes_replays.py": "`server/src/rest_replay.rs`, `replays.rs`",
    "routes_shares.py": "`server/src/rest_replay.rs`",
    "share_bake.py": "`server/src/shares.rs`",
    "share_mint.py": "`server/src/shares.rs`",
    "shares.py": "`server/src/shares.rs`",
    "time_control.py": "`server/src/live.rs`, `timed.rs`, `src/engine/clock.rs`",
    "ws.py": "`server/src/ws.rs`, `live.rs`, `src/engine/session.rs`",
    "result_logging.py": "`server/src/live.rs`",
}

SIMBOLOS = {
    "goa2/server/auth.py::PlayerContext": ("c", "FastAPI dependency injection (Rust reads the token in the handler)"),
    "goa2/server/auth.py::get_registry": ("c", "FastAPI dependency injection"),
    "goa2/server/game_logger.py::GameLogger._save_json": (
        "c", "the `<id>.json` event list is not ported (`servidor-rust.md` 2.4)"),
    "goa2/server/bug_reports.py::_normalize_decision_index": (
        "a", "`server/src/bugs.rs` (`normalize`, `translate_legacy_index`), consertos-b"),
    "goa2/server/shares.py::_ensure_legacy_shares_indexed": ("c", "migration of links from old Python versions"),
    "goa2/server/shares.py::migrate_share_to_groups": ("c", "migration of links from old Python versions"),
    "goa2/server/replay.py::verify_replay": (
        "a", "`server/src/verify.rs` (`verify_log`) and `Registry::verify` (consertos-b: on by default, `GOA2_VERIFY_REPLAYS=0` turns it off)"),
    "goa2/server/replay.py::verify_replay_in_background": ("a", "same as `verify_replay` (`Registry::verify` runs the check on a separate thread)"),
    "goa2/server/replay.py::_engine_revision": ("a", "`server/src/verify.rs` (`engine_changed`): the log header's `engine` field"),
    **{f"goa2/server/routes_games.py::{n}": ("a", "`server/src/rest_game.rs` (consertos-b: the 10 REST move routes)") for n in (
        "_result_to_response", "set_ready", "get_game_view", "commit_card", "uncommit_card", "pass_turn",
        "planning_done", "submit_input", "advance", "rollback_action", "give_gold_cheat")},
    "goa2/server/routes_games.py::create_game": ("a", "`rest::create_game` (`server/src/rest.rs`)"),
    "goa2/server/routes_games.py::get_spectator_token": ("a", "`rest::spectator_token` (`server/src/rest.rs`)"),
    "goa2/server/routes_games.py::create_player_share": ("a", "`rest_replay::create_player_share`"),
    "goa2/server/routes_games.py::_map_path": ("a", "the 6 built-in maps (`Board::builtin`)"),
    "goa2/server/time_control.py::timed_rest_mutation": ("a", "`server/src/live/rest_side.rs` (consertos-b: the clock of the REST move routes)"),
    "goa2/domain/input.py::InputResponse.from_legacy": ("d", "no caller"),
    "goa2/domain/models/unit.py::Hero.return_card_to_deck": ("d", "no caller (Takahide cites the name only in a comment)"),
    "goa2/domain/state.py::GameState.awaiting_input_type": ("d", "no caller"),
    "goa2/engine/effect_manager.py::EffectManager.deactivate_effects_by_card": ("d", "no caller (comment only)"),
    "goa2/engine/effect_manager.py::EffectManager.activate_effect_by_id": ("d", "no caller (comment only)"),
    "goa2/engine/effect_manager.py::EffectManager.deactivate_effect_by_id": ("d", "no caller (comment only)"),
    "goa2/engine/effect_manager.py::EffectManager.expire_active_turn_effects": (
        "c", "legacy: only with `rules_version` below 7 (`THIS_TURN_OUTLASTS_END_OF_TURN`)"),
    "goa2/engine/filters_units.py::is_attack_immune_to_actor": ("c", IA + " (only `automata/` calls it)"),
    "goa2/engine/session.py::GameSession.reapply_rollback_flag": (
        "c", "reapplies the undo after reloading the Python JSON save; Rust redoes it from the log"),
    "goa2/engine/steps/cards.py::RestoreCardInitiativeStep": ("c", "legacy: only with `rules_version` below 3"),
    "goa2/engine/steps/cards.py::RestoreCardInitiativeStep.resolve": ("c", "legacy: only with `rules_version` below 3"),
    "goa2/engine/steps/cards.py::LoseCoinsStep": ("c", BETA_REASON),
    "goa2/engine/steps/cards.py::LoseCoinsStep.resolve": ("c", BETA_REASON),
    "goa2/engine/steps/cards.py::RevealHandCardStep": ("c", BETA_REASON),
    "goa2/engine/steps/cards.py::RevealHandCardStep.resolve": ("c", BETA_REASON),
    "goa2/engine/steps/combat.py::RespawnMinionStep": ("d", "nobody builds the step (the game uses `RespawnMinionAtHexStep`)"),
    "goa2/engine/steps/combat.py::RespawnMinionStep.resolve": ("d", "nobody builds the step"),
    "goa2/engine/steps/selection.py::AskConfirmationStep": ("d", "only a Python test builds the step"),
    "goa2/engine/steps/selection.py::AskConfirmationStep.resolve": ("d", "only a Python test builds the step"),
    **{f"goa2/engine/steps/effects.py::CancelEffectsStep{suf}": ("d", "only the docstring example builds the step")
       for suf in ("", ".resolve", "._get_effect_origin", "._get_scope_origin", "._get_zone_for_hex")},
    "goa2/domain/models/marker.py::MarkerStatEffect": ("a", "the marker's effect on the value, in `rules::computed_stat` (executed in the recordings)"),
    "goa2/domain/models/spawn.py::SpawnType": ("a", "`SpawnKind` (`src/domain/board.rs`); the types table already checks it"),
    "goa2/domain/state.py::PublicRevealedCard": ("a", "what `view::build_with` exposes of `card_reveal`; checked by the view's CRC"),
    "goa2/engine/handler.py::StackResult": ("a", "`process_stack` returns the state and the open request, without a struct"),
    "goa2/engine/persistence.py::save_game": (
        "c", "JSON save of the whole state; Rust keeps the decision log (`servidor-rust.md` 5.2)"),
    "goa2/engine/persistence.py::load_game": ("c", "same as `save_game`"),
    "goa2/engine/persistence.py::load_game_payload": ("c", "same as `save_game`"),
    "goa2/engine/persistence.py::is_finished_payload": ("c", "same as `save_game`"),
    "goa2/engine/persistence.py::delete_game_save": ("c", "same as `save_game`"),
}

VALIDACAO = "Pydantic validation of when the model is built; Rust reads `data/heroes.json`, already validated"

# (regex over "module::symbol", class, reason): holds for what has no entry of its own above.
PADROES = [
    (r"^goa2/domain/models/(card|spell|spawn)\.py::\w+\.(validate_|ensure_|default_effect_id)", "c", VALIDACAO),
    (r"^goa2/domain/time_control\.py::\w+\.validate_", "a", "validated in `POST /games` (`server/src/rest.rs`, Pydantic's 422)"),
    (r"^goa2/domain/state\.py::GameState\.(unify_|validator|_migrate_|rebuild_occupancy_cache)", "c",
     "reconstruction of the state saved in JSON (Python's save); Rust redoes it from the log"),
    (r"^goa2/domain/models/enums\.py::(StepType|FilterType)$", "a", "`Step` (`src/engine/steps/mod.rs`) and `Filter` (`src/engine/filters/mod.rs`): the closed types table checks value by value"),
    (r"^goa2/domain/models/enums\.py::(TeamColor|GamePhase)$", "a", "`Color`/`Team` (`src/data.rs`) e `Phase` (`src/domain/state.rs`)"),
    (r"^goa2/domain/models/base\.py::", "a", "`Entity`/`EntityKind` (`src/domain/state.rs`)"),
    (r"^goa2/domain/factory\.py::", "a", "inline creation in `create_game` and in the piece steps (`src/domain/state.rs`)"),
    (r"^goa2/domain/board\.py::Board\.get_", "a", "`Board::tile`/`neighbors` (`src/domain/board.rs`)"),
    (r"^goa2/engine/step_types\.py::", "c", "discriminated union to (de)serialize steps in the JSON save; Rust does not serialize the stack"),
    (r"^goa2/engine/filters_base\.py::(_any_filter_adapter|revalidate_|dump_filter)", "c", "(de)serialization of filters for the JSON save"),
    (r"^goa2/engine/effects\.py::(register_|CardEffectRegistry\.register|_nested_steps)", "c", "registration of effects by decorator; Rust uses `HEROES` and `data/effects.json`"),
    (r"^goa2/engine/validation_types\.py::", "a", "`rules::*` returns the reason as text where Python uses `ValidationResult`"),
    (r"^goa2/bootstrap\.py::", "c", "imports the effect modules; Rust has the heroes compiled in"),
    (r"^goa2/draft/modes\.py::", "a", "`server/src/draft.rs` (`DraftMode`: the three modes)"),
    (r"^goa2/draft/models\.py::_empty", "a", "`server/src/draft.rs`"),
]

# (enum, member) -> short reason for the report
def _enum(enum, membros, motivo):
    return {(enum, m): motivo for m in membros.split()}


VALORES_ENUM = {
    **_enum("InputRequestType", "ACTION_CHOICE MOVEMENT_HEX DEFENSE_CARD TIE_BREAKER SELECT_ALLY "
            "FAST_TRAVEL_DESTINATION SELECT_ENEMY UPGRADE_CHOICE",
            "d: no game step emits it; only the AI (`automata`) and `scripts/playtest.py` cite it"),
    **_enum("InputRequestType", "NONE", "d: returned by `GameState.awaiting_input_type` without a request; "
            "never goes to the client"),
    **_enum("StepType", "GENERIC CREATE_MODIFIER DRAW_CARD",
            "d: value with no step class in Python"),
    **_enum("StepType", "RESPAWN_MINION", "d: the class exists, nobody builds it (the game uses `RESPAWN_MINION_AT_HEX`)"),
    **_enum("StepType", "ASK_CONFIRMATION", "d: only a Python test (`tests/engine/test_rollback.py`) builds it"),
    **_enum("StepType", "CANCEL_EFFECTS", "d: only the docstring example builds it"),
    **_enum("StepType", "LOSE_COINS REVEAL_HAND_CARD", "c: only Cordelia (beta) builds them"),
    **_enum("StepType", "RESTORE_CARD_INITIATIVE",
            "c: legacy path (`rules_version` below `HURRY_UP_INITIATIVE_OVERRIDE`); Rust only plays the 12"),
    **_enum("ResolutionStep", "NONE ACTING WAITING_FOR_INPUT", "d: enum that no code reads"),
    **_enum("CardKnowledgeStatus", "EXACT INFERRED UNAVAILABLE INCONSISTENT",
            "c: the AI's card knowledge (`heuristic_agent`), owned in `bot-no-rust.md`"),
}


def valor_enum(enum, member):
    return VALORES_ENUM.get((enum, member), "")


def classe_modulo(rel):
    if rel in MODULOS:
        return MODULOS[rel]
    if rel.startswith("goa2/data/heroes/") and rel.split("/")[-1] not in ("__init__.py", "registry.py"):
        return ("a", "hero data: exported to `data/heroes.json` (`tools/conferencia/export_heroes.py`)")
    if rel == "goa2/data/heroes/registry.py":
        return ("a", "`src/data.rs` (`data::heroes()`) e `src/effects/mod.rs` (`hero_is_ready`)")
    m = re.fullmatch(r"goa2/scripts/(\w+)_effects\.py", rel)
    if m:
        return ("a", f"hero helper: ported in `src/effects/{m.group(1)}.rs` (the ids are in the effects table)")
    m = re.fullmatch(r"goa2/server/(\w+\.py)", rel)
    if m and m.group(1) in DONOS_SERVIDOR:
        return ("a", "ported under another name in " + DONOS_SERVIDOR[m.group(1)])
    return None


def classificar(rel, full, kind, found, dead, mod_class, size):
    """(class, reason) of a symbol."""
    v = SIMBOLOS.get(f"{rel}::{full}")
    if v:
        return v
    if found:
        return ("a", "")
    if mod_class:
        return mod_class
    for pat, cls, why in PADROES:
        if re.search(pat, f"{rel}::{full}"):
            return (cls, why)
    if dead:
        return ("d", "no reference in `src/`")
    return ("b", "")


# ---------------------------------------------------------------- coverage (relatorio_cobertura.py)

# "module::function" -> (class, reason or how to reach it). Class 1: reachable rule never exercised;
# 2 beta; 3 defense or dead; 4 tool or AI. The key is the path as `ast` sees it
# (`goa2/engine/steps/cards.py::ResolveCardStep.resolve`).
NAO_COBERTO = {
    **{f"goa2/{k}": ("3", "no caller (it only appears in a comment)") for k in (
        "domain/models/unit.py::Hero.return_card_to_deck", "domain/state.py::GameState.awaiting_input_type",
        "domain/input.py::InputResponse.from_legacy", "engine/effect_manager.py::EffectManager.deactivate_effects_by_card",
        "engine/effect_manager.py::EffectManager.activate_effect_by_id",
        "engine/effect_manager.py::EffectManager.deactivate_effect_by_id")},
    "goa2/engine/effect_manager.py::EffectManager.expire_active_turn_effects": (
        "3", "legacy: only with `rules_version` below 7 (`THIS_TURN_OUTLASTS_END_OF_TURN`)"),
    "goa2/engine/steps/combat.py::RespawnMinionAtHexStep._resolve_legacy": (
        "3", "legacy: nobody builds the step without `lane_bound=True` (Dodger and Gydion use the lane mode)"),
    "goa2/engine/steps/combat.py::RespawnMinionStep.resolve": (
        "3", "the class is never built (the game uses `RespawnMinionAtHexStep`)"),
    "goa2/engine/steps/cards.py::ResolveCardTextStep.resolve": (
        "3", "the branch is the card without a registered effect; all 618 in the game have one (Rust aborts in a `not_ported!`, which no card reaches)"),
    "goa2/engine/steps/cards.py::LoseCoinsStep.resolve": ("2", BETA_REASON),
    "goa2/engine/steps/cards.py::RevealHandCardStep.resolve": ("2", BETA_REASON),
    "goa2/engine/steps/selection.py::AskConfirmationStep.resolve": (
        "3", "only a Python test builds the step"),
    "goa2/engine/steps/cards.py::RestoreCardInitiativeStep.resolve": (
        "3", "legacy: only with `rules_version` below 3 (`HURRY_UP_INITIATIVE_OVERRIDE`)"),
    "goa2/engine/validation_actions.py::ActionValidationMixin.can_repeat_action": (
        "3", "checked in version 5 (`repeticao-razzle-negada`, `-livre` and `-sem-pecas`: Bain plays We're Not Done Yet! and an override swaps "
             "who acts for Razzle on the guess; with a wrong guess, the question \"Choose consolation\" only appears if some piece can repeat; "
             "mutating the pieces' arm, in both directions, brings the tests down); the effect that prevents the repetition (213-224) was checked "
             "in `situacoes-acao`. Line 241 remains (guard)"),
    "goa2/engine/steps/combat.py::CheckMinionProtectionStep.resolve": (
        "3", "guard: Tali's Totem saving the minion was checked in `situacoes-protecao`; what remains is a vanished minion, a hero without a token and a token "
             "that is not a token or is off the board (788, 825, 830, 833, 839)"),
    "goa2/engine/steps/movement.py::ForceDefenseCardMovementStep._build_primary_movement_steps": (
        "3", "unreachable in version 12: only the legacy path (`rules_version` below `SHARED_ACTION_LIFECYCLE`) builds the forced defense's primary movement; "
             "the `defesa-forcada-impedida` of `situacoes-acao` checked the rest"),
    "goa2/domain/hex.py::Hex._round": (
        "3", "dead code: no caller in `goa2/` or in `automata/` (only the definition); Rust does not have the fractional hex rounding"),
    "goa2/domain/time_control.py::finish_game_clock": (
        "1", "for the game clock at the end of the game. To reach it: a game with a clock that ends by `GAME_OVER` "
             "(the `--relogio` probe stopped earlier)"),
    "goa2/engine/session.py::GameSession.reapply_rollback_flag": (
        "1", "reapplies the undo after reloading the game from the save; server restart path"),
}

# Verdict per function of the final round (F15): each class 1 function that appeared in the table was read line by line.
# Three verdicts, all with the reason in the note: `ALC` (class 1) is a reachable rule that no recording exercised;
# `GUARDA` (class 3) is a defensive exit (empty return, `raise`, `except`, log, malformed environment variable, unreadable
# file); `V12` (class 3) is a path that version 12 of the rules does not reach (old save format, legacy,
# interface with no caller). What stayed in class 1 without an entry here falls into the patterns below, which say how to reach it.
ALC = "reachable, no proof: "
GUARDA = "guard: "
V12 = "unreachable in version 12: "
RIG = "redone by the clock rig (`gravar_relogio.py`, with a fake clock; checked by `server/tests/clock.rs`): "


def _veredito(classe, nota, *chaves):
    for k in chaves:
        NAO_COBERTO.setdefault(f"goa2/{k}", (classe, nota))


_V12_MIGRACAO = V12 + "migration of the old save format (a single `lane`), which the `model_validator(before)` applies; the game creates the state already in `lanes`"
_V12_UMA_FAIXA = V12 + "property of the old format's single lane (raises `RuntimeError` with more than one lane); the rules use `battle_zones`/`wave_counters` per `lane_id`"
_V12_SERIAL = V12 + "Pydantic serialization and revalidation of the filter (save and model validation); Rust keeps the filter as an enum, with no JSON round trip"
_V12_VALIDACAO = V12 + VALIDACAO
_V12_SEM_CHAMADOR = V12 + "no exercised caller: the filters and steps use `get_topology_service()` directly"

_veredito("3", _V12_MIGRACAO, "domain/board.py::Board._migrate_legacy_lane", "domain/state.py::GameState._migrate_legacy_lane_fields")
_veredito("3", _V12_UMA_FAIXA, "domain/board.py::Board.lane", "domain/state.py::GameState.active_zone_id", "domain/state.py::GameState.wave_counter")
_veredito("3", _V12_SERIAL, "engine/filters_base.py::_any_filter_adapter", "engine/filters_base.py::dump_filter_grid",
          "engine/filters_base.py::revalidate_filter", "engine/filters_composite.py::AndFilter._serialize_filters",
          "engine/filters_hex.py::HexBatchCompletableFilter._serialize_slot_filters",
          "engine/filters_hex.py::TokenRemovalCompletableFilter._serialize_slot_filters",
          "engine/steps/markers.py::PlaceTokenBatchStep._serialize_slot_filters")
_veredito("3", _V12_VALIDACAO, "domain/models/card.py::Card.validate_tier_color_match", "domain/models/spell.py::SpellCard.default_effect_id_to_card_id")
_veredito("3", _V12_SEM_CHAMADOR, "engine/topology.py::are_adjacent", "engine/topology.py::get_traversable_neighbors", "engine/topology.py::is_straight_line")
_veredito("3", V12 + "step marked as obsolete in the code itself; fast travel uses `FastTravelSequenceStep`", "engine/steps/movement.py::FastTravelStep.resolve")
_veredito("3", V12 + "only `TargetType.HEX`, which none of the 14 `MultiSelectStep` builds in the cards uses (Rust's `not_ported!`, verdict in `NAO_PORTADO`)",
          "engine/steps/selection.py::MultiSelectStep._get_candidates")
_veredito("3", V12 + "card without a registered effect: all 618 cards in the game have one (same case as `ResolveCardTextStep`)", "engine/steps/cards.py::build_card_action_steps")
_veredito("3", V12 + "branch of a custom map (loose obstacle in the JSON, `battle_zones` of an unknown lane): none of the game's 6 maps uses it", "engine/map_loader.py::load_map")
NAO_COBERTO.update({
    "goa2/scripts/gydion_effects.py::WishEffect.build_steps": ("1", ALC + "the Wish ultimate (builds `WishSequenceStep`); staged Gydion game at the last level"),
    "goa2/scripts/takahide_effects.py::ReadyForWarEffect.on_ultimate_unlocked": (
        "3", V12 + "the end of the round returns the cards before the hero levels up, so Silver is never in the discard nor in the play (679-692)"),
    "goa2/scripts/tali_effects.py::ReignOfWinterEffect.should_offer_passive": (
        "3", V12 + "651 is a guard and 663-676 only run with `rules_version` below `TARGET_DEFEAT_LOG`"),
    "goa2/domain/views.py::_build_card_reveal_view": ("2", BETA_REASON + " (only Cordelia's `RevealHandCardStep` fills `card_reveal`)"),
    "goa2/engine/steps/phases.py::FinalizeHeroTurnStep.resolve": ("1", ALC + "zeroes the card's `passive_uses_this_turn` and that of the effect that granted the passive (116, 122); line 131 is the beta's (`card_reveal`)"),
})

_GUARDAS = {
    "domain/hex.py::Hex.direction_to": "`except ValueError` for a tile that is not in a straight line returns `None`",
    "domain/hex.py::Hex.ring": "ring of radius 0 or negative (no card range asks for it)",
    "domain/input.py::parse_hex_selection": "a selection that is already a `Hex` or does not convert returns the input or `None`",
    "domain/models/unit.py::Hero.resolve_current_card": "without a card for the turn it returns; a turn numbered zero raises",
    "engine/effect_manager.py::EffectManager.award_minion_defeat_bounties": "without a killer, without a hero or without the bonus card: `return`/`continue`",
    "engine/effects.py::CardEffectRegistry._register": "duplicate effect registration raises `ValueError` on module load",
    "engine/overrides.py::summarize_op": "label with no argument that matches the text: returns the raw label",
    "engine/map_logic.py::get_push_target_zone_id": "lane with no target zone returns `(None, False)`",
    "engine/filters_geometry.py::LineBehindTargetFilter.apply": "missing target, tile or line returns `False`; the input as `Hex` instead of an id is the same computation",
    "engine/filters_geometry.py::StraightLinePathFilter.apply": "missing origin, destination or line returns `False`",
    "engine/filters_geometry.py::BetweenHexesFilter.apply": "missing endpoint or off the line returns `False`",
    "engine/filters_geometry.py::BetweenHexesFilter._resolve_hex": "an id that does not resolve returns `None`",
    "engine/filters_geometry.py::CoMoverValidHexFilter._path_clear": "a tile off the line returns `False`",
    "engine/filters_hex.py::HexBatchCompletableFilter._chosen_hexes": "a choice in a dict or missing returns an empty list",
    "engine/filters_hex.py::MovementPathFilter._get_reachable": "without whoever moves on the board returns an empty set",
    "engine/handler.py::_clear_after_abort": "stack with no action step to restore: `return`",
    "engine/steps/base.py::isolate_steps": "an empty list of steps returns the empty map",
    "engine/steps/combat.py::AttackSequenceStep.resolve": "with no possible target the step ends; it only aborts if mandatory",
    "engine/steps/combat.py::_respawn_minions_at_spawn_points": "empty pending list and a tile with no spawn point: `return`/`continue`",
    "engine/steps/markers.py::PlaceRunesStep.resolve": "an invalid choice or no rune available ends the step",
    "engine/steps/markers.py::PlaceTokenBatchStep.resolve": "with no candidate or a batch with no legal tile it ends (aborts if mandatory)",
    "engine/steps/movement.py::MoveTowardTargetStep.resolve": "with no target, no path or a `ValueError` from the path the step ends",
    "engine/steps/movement.py::ResolveTurnStartHexStep.resolve": "a unit without a turn-start position fails the step",
    "engine/steps/phases.py::restore_action_context": "empty context stack: `return`",
    "engine/steps/pieces.py::SetActingPieceStep.resolve": "a nonexistent or unchosen piece ends (aborts if mandatory)",
    "engine/steps/utility.py::AddContextValueStep.resolve": "a missing key starts from zero and the step ends",
    "engine/steps/utility.py::CheckContextConditionStep.resolve": "a missing key is worth zero and the step ends",
    "engine/validation_displacement.py::DisplacementValidationMixin.can_be_placed": "entity or tile off the board: `deny`",
    "engine/validation_displacement.py::DisplacementValidationMixin.can_be_moved": "a missing entity denies and with no restrictive effect it allows (early exits)",
    "engine/validation_displacement.py::DisplacementValidationMixin.can_be_pushed": "a missing entity denies and with no restrictive effect it allows (early exits)",
    "engine/validation_displacement.py::DisplacementValidationMixin.can_be_swapped": "a missing entity denies and with no restrictive effect it allows (early exits)",
    "engine/validation_targeting.py::TargetingValidationMixin.can_be_targeted": "a missing actor or target, or one off the board, denies; `continue` for an effect that does not match",
    "server/app.py::_game_ttl_days": "a malformed `GOA2_GAME_TTL_DAYS` variable falls back to the default",
    "server/replay.py::_replay_ttl_days": "a malformed `GOA2_REPLAY_TTL_DAYS` variable falls back to the default",
    "server/rate_limit.py::create_limit_per_hour": "a malformed limit variable falls back to the default",
    "server/overrides.py::override_proposal_timeout_seconds": "a malformed deadline variable falls back to 120 s",
    "server/app.py::lifespan": "cancel the warm-up (`warmup`) on server shutdown",
    "server/replay.py::_engine_revision": "failing to read the git revision returns `unknown`",
    "server/replay.py::_read_log_records": "an unreadable or empty log returns `None`/an empty list",
    "server/replay.py::ReplayRecorder._append": "a disk error when writing the log is recorded and the game goes on",
    "server/bug_reports.py::_count_replay_decisions": "an unreadable log or a malformed line: `None`/`continue`",
    "server/bug_reports.py::list_reports": "a malformed report on disk is skipped",
    "server/bug_reports.py::load_report": "a malformed report on disk returns `None`",
    "server/game_logger.py::GameLogger._save_json": "a disk error when writing the log JSON is recorded",
    "server/draft_ws.py::_send_json": "a socket that dropped returns `False`",
    "server/shares.py::_load_meta_from": "a missing or malformed meta on disk returns `None`",
    "server/shares.py::_remove_game_index": "a missing or malformed index on disk",
    "server/shares.py::group_path": "a group missing on disk returns `None`",
    "server/shares.py::bake_share": "half cleanup of the share when the `bake` fails in the middle",
    "server/shares.py::share_for_game.indexed": "a malformed index, or one pointing to a vanished share, is deleted and redone",
    "server/share_bake.py::bake_replay_share": "a failure of the `bake` process returns the error dictionary",
    "server/routes_shares.py::get_shared_state": "a share with a missing position on disk answers 500",
    "server/routes_replays.py::list_replays": "a malformed log in the directory is skipped",
    "server/ws.py::_send_captured_broadcast": "a socket that dropped at send time is removed from the room",
    "server/draft_ws.py::broadcast_draft": "a socket that dropped at send time is removed from the draft",
    "server/time_control.py::_deadline_worker": "a removed game or one with no deadline: `return`; the deadline's error is recorded",
    "server/time_control.py::_timeout_selection": "a request with no legal deadline option raises `ValueError` (the explicit `pass` counts first)",
}
for _k, _n in _GUARDAS.items():
    _veredito("3", GUARDA + _n, _k)

_ALC_LINHAS = {
    "domain/board.py::Board.get_zone_for_hex": "the zone of a tile that is in a zone (`return z.id`); a staged game that queries the zone of a battle hex",
    "domain/input.py::InputOption.from_value": "an option built from a hex in a dict or from a value that is not text (the steps' options already arrive ready)",
    "domain/input.py::InputRequest.get": "`request.get(key, default)`, dictionary-style access to the request",
    "domain/input.py::InputRequest.to_dict": "`valid_hexes` and `options` of the request in the legacy form",
    "domain/input.py::selection_value": "an answer that is already a `Hex` comes back as `{q, r, s}`",
    "domain/models/card.py::Card.current_tier": "tier with no upgraded card (`return self.tier`)",
    "domain/models/card.py::Card.current_effect_text": "text with no upgraded card (`return self.effect_text`)",
    "domain/models/card.py::Card.get_base_stat_value": "base value of `RADIUS` and of the card's movement and attack actions",
    "domain/models/marker.py::Marker.get_stat_effects": "marker with a fixed-value effect (`fixed_value`)",
    "domain/models/unit.py::Hero.discard_card": "discarding the turn's card (`current_turn_card = None`)",
    "domain/models/unit.py::Hero.retrieve_cards": "picking up the turn's card that is still played",
    "domain/models/unit.py::Hero.swap_cards": "swap with a card that is in the turn card's or the extra's slot",
    "domain/models/unit.py::Hero.swap_cards.get_loc": "locating the card in the discard and outside any pile",
    "domain/state.py::GameState._set_tile_occupant": "occupant written on the tile",
    "domain/state.py::GameState.get_card_by_id": "finding the ultimate by id",
    "domain/state.py::GameState.get_performing_card": "finding the card in play by the context's `card_id`",
    "domain/state.py::GameState.unify_card_references": "revalidation of the state after an override: `extra_turn_card` and `pending_second_cards`",
    "draft/service.py::_ensure_captains": "duplicate captain on the same team after a player leaves",
    "engine/effect_manager.py::EffectManager.create_effect": "effect with a board origin (`origin_id`) and with a barrier (`barrier_origin_id`)",
    "engine/effects.py::_defense_stats_unit_id": "who defends in a defense card played by another (`return defender.id`)",
    "engine/filters_cards.py::CardsInContainerFilter.apply": "`DECK` container of the card filter",
    "engine/filters_composite.py::CountMatchFilter.apply": "restores the context's origin tile after the nested count",
    "engine/filters_geometry.py::NotInStraightLineFilter.apply": "origin coming from the context's `origin_key` instead of the actor",
    "engine/filters_geometry.py::SameDirectionFromOriginFilter.apply": "origin coming from the context's `origin_key` instead of the actor",
    "engine/filters_geometry.py::MaxEmptySpacesInLineFilter.apply": "origin through `origin_key`, line that passes through an obstacle tile (`is_obstacle`)",
    "engine/filters_geometry.py::SpaceBehindEmptyFilter.apply": "origin through `origin_key` or through the actor",
    "engine/filters_geometry.py::RelativeDistanceFilter.apply": "origin coming from the context's `origin_key` instead of the actor",
    "engine/filters_geometry.py::ClearLineOfSightFilter.apply": "origin coming from the context's `origin_key` instead of the actor",
    "engine/filters_geometry.py::FarthestEmptyAdjacentFilter.apply": "origin through `origin_key` or through the actor",
    "engine/filters_hex.py::ObstacleFilter.apply": "candidate that is not a tile (`return self.is_obstacle`)",
    "engine/filters_hex.py::TerrainFilter.apply": "candidate that is not a tile (`return self.is_terrain`)",
    "engine/filters_hex.py::AdjacentToTerrainFilter.apply": "tile next to terrain and a candidate in another form",
    "engine/filters_hex.py::AdjacentToObstaclesFilter.apply": "candidate as a `Hex` and a neighbor that is an obstacle",
    "engine/filters_hex.py::RangeFilter._resolve": "range with no explicit minimum or maximum",
    "engine/filters_hex.py::AdjacentSpawnPointFilter.apply": "candidate as an entity id and a neighbor with a spawn point",
    "engine/filters_hex.py::SpawnPointTeamFilter.apply": "the other team's spawn point (`return not is_same_team`)",
    "engine/filters_hex.py::HasEmptyNeighborFilter.apply": "candidate as a `Hex` instead of an id",
    "engine/filters_units.py::AdjacentToTokenFilter.apply": "candidate as a `Hex` instead of an id",
    "engine/handler.py::_clear_to_pending_combat": "checked in version 5 (`aborto-combate`: Min defends with Poof and an override takes her out of range with the Smoke Bomb request open; the engine discards the reaction work and the combat resolves); line 163 remains (the `SetActorStep` of `_pre_defense_actor` right after the combat, which only appears with a defender from another team acting)",
    "engine/hero_pieces.py::create_hero_pieces": "a piece that already exists is reused (game reloaded from a save)",
    "engine/overrides.py::_apply_add_effect": "invalid effect payload in the `add_effect` override (`invalid_args`); Rust returns the same code (`server/tests/overrides.rs`)",
    "engine/overrides.py::_apply_end_turn": "override `end_turn`: resets the context and pushes `FindNextActorStep`",
    "engine/overrides.py::_apply_move_card": "moving a card to the empty played slot (`played_cards.append(None)`)",
    "engine/overrides.py::_detach_card": "taking the card out of the turn's extra card slot",
    "engine/overrides.py::apply_override_decision": "override arguments rejected by Pydantic validation (`invalid_args`)",
    "engine/phases.py::uncommit_card": "undoing the card out of phase, of a missing hero or the second pending card (152-157)",
    "engine/rules.py::_controller_id": "token controller by the owner (`owner_id`)",
    "engine/rules.py::can_perform_card_primary": "skill-only card (`ActionType.SKILL`)",
    "engine/rules.py::find_reachable_hexes": "range with no free neighbors and an obstacle in the way",
    "engine/rules.py::find_reachable_with_mines": "range with an enemy mine in the way (`is_enemy_mine`)",
    "engine/session.py::GameSession.rollback": "undo with no snapshot raises `ValueError` (REST 400, WS `ERROR`)",
    "engine/setup.py::_normalize_game_type": "`game_type` outside QUICK/LONG raises `ValueError`; Rust checks it in `POST /games`",
    "engine/setup.py::GameSetup.create_game": "seed derived from the id when no `seed` comes (146, 155) and a map with no lane (160)",
    "engine/stats.py::_matches_affects_filter": "checked in version 5 (`efeitos-filtros`: the nine `affects`, allied and enemy source, with the request left open by each move checked); 102 (vanished source or target) and 141 (unknown filter) remain: guards",
    "engine/stats.py::get_computed_stat": "checked in version 6 (`efeitos-piso`: the `apply_stat_value_only_if_result_at_least` floor, accepted and refused, in movement and initiative); 262 remains (the basic action bonus, only from the `is_basic` card: Cordelia's Broom family, beta) and the guards 169, 229, 279 and 286",
    "engine/steps/cards.py::DiscardCardStep.resolve": "discarding the turn's card (`discard_source = current_turn`)",
    "engine/steps/cards.py::DiscardCardStep.resolve._find": "finding the card in the turn's slot",
    "engine/steps/cards.py::PerformCardActionStep.resolve": "card from another slot with no effect, restricted action and the same offer repeated (2160-2164)",
    "engine/steps/cards.py::PerformPrimaryActionStep.resolve": "card with a skill primary action (`ActionType.SKILL`)",
    "engine/steps/cards.py::ResolveCardStep.resolve": "defense card played in place of the action (909-911)",
    "engine/steps/cards.py::ResolveCardStep.resolve.compute_option": "defense option (`StatType.DEFENSE`)",
    "engine/steps/cards.py::ResolvePreActionDiscardStep.resolve": "Disruptor with no card to discard defeats the hero; `abort_on_defeat`",
    "engine/steps/cards.py::RetrieveUnresolvedCardStep.resolve": "invalid choice of the card to retrieve asks again",
    "engine/steps/cards.py::SetCardInitiativeStep._overwrite_until_end_of_turn": "initiative rewritten until the end of the turn (effect with a duration)",
    "engine/steps/cards.py::SwapCardStep.resolve.find_card": "finding the turn's card by id",
    "engine/steps/cards.py::SwapItemCardStep.resolve": "item that swaps with a card from the discard (`discard_pile[index] = item_card`)",
    "engine/steps/cards.py::SwapWithDeckCardStep.resolve": "card that leaves coming from the context; cards outside the deck or the game",
    "engine/steps/cards.py::_clear_steps": "clear with no one acting on the board (Rust writes the empty list, fixed in F15; `tests/overrides.rs`)",
    "engine/steps/combat.py::RespawnMinionAtHexStep._resolve_lane_bound": "checked in version 5 (`necromancia-refeita`: Dodger's Necromancy tile and minion, the step redone by an override with the tile stored and its forgetting when a single candidate remains). 1365-1366 remain (a minion that is not in limbo: Python spends the respawn, Rust refuses the answer before the engine, `Invalid selection`, an intentional difference from section 7 of the server design) and the guards 1323, 1334-1335 and 1345-1346",
    "engine/steps/combat.py::ReturnMinionToZoneStep.resolve": "with no legal destination and an invalid hex it asks again",
    "engine/steps/combat.py::_token_on_hex": "token on the spawn tile",
    "engine/steps/effects.py::CreateEffectStep.resolve.resolve_steps": "steps nested inside the effect's steps (168-169)",
    "engine/steps/effects.py::MarkPassiveUsedStep.resolve": "passive granted by another card's effect (`provider_effect`)",
    "engine/steps/effects.py::OfferPassiveStep.resolve": "passive granted by another card's effect (`provider_effect`)",
    "engine/steps/markers.py::PlaceTokenStep.resolve": "a tile with a token already placed reuses the token (`output_key`)",
    "engine/steps/markers.py::PlaceTokensInLineStep.resolve": "origin from `origin_key` or from the actor",
    "engine/steps/markers.py::RemoveTurretStep.resolve": "`output_key` output with the Turret removed",
    "engine/steps/movement.py::MinePathChoiceStep.resolve": "with no mine on the path and a malformed choice it asks again",
    "engine/steps/movement.py::MoveUnitStep.resolve": "movement blocked by validation (`move_validation`), with an abort if mandatory",
    "engine/steps/movement.py::PlaceUnitStep.resolve": "who is placed coming from the actor",
    "engine/steps/movement.py::ResolveDisplacementStep.resolve": "tile chosen in the displacement and no room in the zone (1680-1764)",
    "engine/steps/phases.py::EndPhaseCleanupStep._retrieve_cards": "the turn's card still played at the end of the round expires its effects (215)",
    "engine/steps/pieces.py::ChooseActingPieceStep.resolve": "invalid choice of the piece (Razzle) asks again",
    "engine/steps/pieces.py::RazzleMirroredPushStep._preview_push": "checked in version 6 (`situacoes-razzle`: the mine in the middle of the path and the mine at the end, which the push releases); 415 remains (`are_connected` false: only a topology effect splitting the push line) and the guards 402, 406 (target with no tile, direction that is not a neighbor's) and 413 (the end of the map: the outline of the 6 maps is terrain, never a free tile)",
    "engine/steps/pieces.py::RemoveHeroPieceStep.resolve": "Razzle with a single piece and an invalid removal (512, 541-542)",
    "engine/steps/pieces.py::SpawnHeroPieceStep.resolve": "invalid spawn tile for the piece asks again",
    "engine/steps/reactions.py::ReactionWindowStep.resolve": "reaction window with no eligible card and an invalid answer",
    "engine/steps/selection.py::ChooseCardColorStep.resolve": "invalid color asks again",
    "engine/steps/selection.py::ChooseRuneStep.resolve": "count of chosen runes in `matches_output_key`",
    "engine/steps/selection.py::GuessCardColorStep._valid_colors": "colors with no per-hand filter (`list(VALID_COLORS)`)",
    "engine/steps/selection.py::MultiSelectStep.resolve": "selection filled in beforehand, invalid answer and mandatory abort",
    "engine/steps/selection.py::ResolveTieBreakerStep.resolve": "tie with a single team represented and an unknown winner",
    "engine/steps/selection.py::SelectStep.resolve": "checked in version 5 (`torta-machado-*` and `torta-movimento`: the battery of malformed answers to `SELECT_NUMBER`, `SELECT_UNIT`, `SELECT_CARD` and `SELECT_HEX`; Python accepts `true`, `1.5` and `\"1\"` as the number 1 and Rust refuses, an intentional difference). 155 and 158 remain (conditional step skipped) and 349 (card chosen on its own, `auto_select_if_one` with a card target)",
    "engine/steps/spells.py::CastSpellStep.resolve": "spell choice request (99)",
    "engine/steps/spells.py::RemovePreparedSpellsStep.resolve": "choice request of the spells to remove (304) and end with events (324)",
    "engine/steps/spells.py::WishSequenceStep.resolve": "the Wish sequence (grimoire owner and allowed spells)",
    "engine/validation_effects.py::EffectValidationMixin._get_origin_hex": "origin of the effect's scope (`scope.origin_hex`)",
    "engine/validation_effects.py::EffectValidationMixin._get_zone_for_hex": "zone of the tile of a zone-scope effect",
    "engine/validation_effects.py::EffectValidationMixin._matches_affects_filter": "checked in version 5 (`efeitos-filtros`: a global `target_prevention` per `affects` variant, with the attack action offered or not checked at each move); 145 (vanished source or target) and 182 (unknown filter) remain: guards",
    "engine/validation_movement.py::MovementValidationMixin.can_move": "denied action and an effect that prevents the movement (84)",
    "engine/validation_terrain.py::TerrainValidationMixin.is_passable_token": "passable `token_pool` token (`token.is_passable`)",
    "scripts/dodger_effects.py::_is_empty_for": "empty tile for Dodger (`not tile.is_occupied and not tile.is_terrain`)",
    "scripts/ignatia_effects.py::_FireAttackEffect._first_target_keys": "key of the variant's first target (`ign_{slot}_v1`)",
    "scripts/ignatia_effects.py::_RangeExtremeAttackEffect._first_target_keys": "key of the variant's first target (`ign_{slot}_v1`)",
    "scripts/min_effects.py::_smoke_bomb_swap_defense_steps": "Smoke Bomb swapped for a defense marks `defense_invalid`",
    "scripts/snorri_effects.py::RuneSigilsEffect.build_steps": "extra Rune Sigils step (829)",
    "scripts/tigerclaw_effects.py::EvadeEffect.build_defense_steps": "defense marked `defense_invalid`",
    "scripts/tigerclaw_effects.py::SidestepEffect.build_defense_steps": "defense marked `defense_invalid`",
    "scripts/wasp_effects.py::ReflectProjectilesEffect.build_defense_steps": "defense marked `defense_invalid`",
    "server/routes_bug_reports.py::delete_bug_report": "nonexistent report (`deleted=False`)",
    "server/routes_bug_reports.py::update_bug_report": "nonexistent report (`report=None`)",
    "server/routes_games.py::pass_turn": "`PASS` with an expired clock (388) and the happy path of `pass` through REST (400-408)",
    "server/routes_games.py::rollback_action": "undo with no snapshot answers 400",
    "server/routes_overrides.py::_decision_label": "decision labels `pass`, hidden card and read failure",
    "server/routes_replays.py::_get_cursor": "cursor reused when the log only grew (111-116) and cache eviction (123)",
    "server/routes_replays.py::_game_lock": "eviction from the lock cache (90)",
    "server/routes_replays.py::get_replay_meta": "log with no `setup` header answers 422",
    "server/routes_replays.py::get_replay_state": "invalid log answers 422/error (223-226)",
    "server/share_mint.py::_mint_replay_share": "failure of the `bake` (422) and of the process pool (500)",
    "server/shares.py::revoke_share": "a nonexistent share returns `False` (404)",
    "server/shares.py::share_for_game": "index of the existing share that fails to write (566-571)",
    "server/time_control.py::_apply_planning_timeout": "planning deadline exhausted: the hero passes the turn (386-389)",
    "server/time_control.py::apply_due_timeouts": "expired deadline of another game (508), reconciliation and safety cap (555)",
    "server/time_control.py::resume_timers": "request with response credit already given (815)",
    "server/visibility.py::events_for_viewer": "event that passes whole to the spectator (242-243)",
    "server/visibility.py::input_request_for_viewer": "a request with nothing to hide comes back as it is (52)",
    "server/ws.py::_capture_broadcast": "the player whose turn it is goes first (297) and `client_action_id` in the message (313)",
    "server/ws.py::_handle_override_message": "pausing with no clock, pausing a stopped game and applying the proposal (857-875)",
}
for _k, _n in _ALC_LINHAS.items():
    _veredito("1", ALC + _n, _k)

_veredito("3", V12 + "114 and 117 none of the 3 callers (`MoveUnitStep`, the token step and the minion respawn) leads to the exit: each one separates the `start == end` beforehand and the range comes from a tile already chosen in a `SelectStep` (with range 0 there is no tile); "
          "124-125, 155 and 160-174 only run without `state` (the `topology` is null): the 3 callers pass `state`, and every `GameState` has a `validator`. Read, not proved by a game",
          "engine/rules.py::validate_movement_path")
_veredito("3", V12 + "197-200 only with a token as the one acting (the game only puts a hero, piece or minion in `current_actor_id` and `source_id`; Rust refuses the override's `add_effect` with a source token, an intentional difference from `efeitos-completos`); "
          "202-203 only with an id that is not an entity but is a hero, and every hero is an entity",
          "engine/rules.py::_entity_team")
_veredito("3", V12 + "the six builds in the game (Takahide, Garrus, Rowenna, Brogan) count only the discard (`CardContainerType.DISCARD`); the hand, the deck and the plays (1479-1489) and the guards (1464-1465, 1474-1475, 1491) no card builds",
          "engine/steps/cards.py::CountCardsStep.resolve")
_veredito("3", GUARDA + "checked in version 6 (`situacoes-razzle`: Magic Trick with the enemy next to it and a mine behind it, a push of 1 tile and of 2, the malformed answer to `SELECT_UNIT` and to `SELECT_NUMBER` as a number and as text; "
          "the Rust mutation that accepts the target the request did not offer, the one that does not release the mine at the end and the one that treats it as a wall bring the test down). 249 remains (`should_skip`: the step carries no `active_if_key`), 254 (the piece acting off the board: "
          "the defeated hero does not play), 273 and 277 (the target is chosen and distance 0 is always legal)",
          "engine/steps/pieces.py::RazzleMirroredPushStep.resolve")
_veredito("3", V12 + "legacy (`rules_version` below `SHARED_ACTION_LIFECYCLE`): the forced defense's primary movement and the hero and card guard (1822-1883)",
          "engine/steps/movement.py::ForceDefenseCardMovementStep.resolve")
_veredito("3", V12 + "1034 and 1084-1088 are legacy (before version 11 the token did not block the tile and was cleared on respawn); 1051-1052 (no empty tile) and 1072-1073 (tile that does not build a `Hex`) are guards; the rest was checked in `situacoes-respawn`",
          "engine/steps/combat.py::RespawnHeroStep.resolve")
_veredito("3", GUARDA + "250-252 (the `else` without a `validator`, which never happens) and 255 (obstacle tile that is the destination); the rest was checked by the `efeitos-completos` fixture",
          "engine/topology.py::TopologyService.get_traversable_neighbors")
_veredito("3", GUARDA + "only guard or legacy (item 5 of \"Unchecked rule\"); the rest was checked in `situacoes-ultimatos`",
          "scripts/min_effects.py::FlurryOfBlowsEffect.get_passive_steps", "scripts/snorri_effects.py::_find_card_owner",
          "scripts/tigerclaw_effects.py::CloakAndDaggersEffect.get_passive_steps")
_veredito("3", V12 + "legacy: nobody builds the step without `lane_bound=True`, and the old branch only runs with it off",
          "engine/steps/combat.py::RespawnMinionAtHexStep.resolve")
# Batch E (version 7): five engine functions proved unreachable in version 12 by reading the only builders.
_veredito("3", V12 + "the life-counter fallback (429-437) only runs when `GAME_OVER` has no recorded winner, and `GAME_OVER` is only set by "
          "`TriggerGameOverStep` (`combat.py:2300`), which demands exactly one winner (team or hero) and records it in `state.winner` / "
          "`individual_winner_id` in the same step; the one patch that leaves `GAME_OVER` (`set_life_counters`) also clears both",
          "engine/session.py::GameSession._determine_winner")
_veredito("3", V12 + "the only builder (`MoveUnitStep`, `movement.py:227`) always passes `unit_id=target_unit_id`, already checked as not empty "
          "(80-82), so the `unit_key` and `current_actor_id` branches (647-651) never run",
          "engine/steps/movement.py::MinePathChoiceStep._get_moving_unit_id")
_veredito("3", V12 + "the only builder (Silverarrow's Lead Astray family, `silverarrow_effects.py:420`) passes `unit_key` and `hex_key`, and the hex "
          "comes from `RecordHexStep`, which stores a dictionary (`model_dump()`): the `Hex` instance (322-323) and the `other_unit_*` "
          "branch (325-329) never run; the exits with 0 are defense",
          "engine/steps/utility.py::ComputeDistanceStep.resolve")
_veredito("3", V12 + "the only builder (Min's red card, `min_effects.py:466`) looks for a red card of Min herself, and none of Min's "
          "`AttackSequenceStep` (211, 252, 310, 367, 400, 461) sets `target_id_key` or `target_output_key`, so the propagation of the "
          "defender (1071-1076) never runs",
          "engine/steps/utility.py::ApplyAfterAttackCardTextStep.resolve")
_veredito("3", V12 + "the two builders (Trinkets' Salvage and Redeploy, `trinkets_effects.py:565` and `677`) put the step right after a mandatory "
          "`SelectStep` of the same key with `ObstacleFilter(is_obstacle=False)` (every occupied tile is excluded: `Tile.is_obstacle` is "
          "`is_terrain or is_occupied`) and carry `active_if_key` equal to `hex_key`; so an empty key (800), an occupied tile (807-808) and a "
          "step skipped inside `resolve` (796, `process_stack` already skips it) never happen, and both builders pass `owner_id` (812, 814)",
          "engine/steps/markers.py::PlaceTurretStep.resolve")

# Batch E (version 7), the server: dead code, race-only lines and the lines of the clock loop that the rig redoes.
_veredito("3", V12 + "no caller outside Python's own tests (the live routes and the background loops send through `_capture_broadcast` "
          "and `_send_captured_broadcast`)", "server/ws.py::broadcast")
_veredito("3", V12 + "no caller (a draft is never removed from the registry; the cleanup only knows games)",
          "server/draft_registry.py::DraftRegistry.remove")
_veredito("3", V12 + "103-105: `resolve_token` only answers with a draft that is in the registry and `registry.get` runs right after it with "
          "no `await` in between, so the draft cannot have gone", "server/draft_ws.py::draft_ws")
_veredito("3", V12 + "114-115: the `PlayerDep` that runs before the route already answers 403 for a game that is not in the registry "
          "(recorded in `sonda_mesa.py`: `/games/naoexiste/overrides/history` gives 403 on both servers); 118 was recorded "
          "(`disco.py --roteiro permissao`: the game whose log could not be created answers an empty history on both)",
          "server/routes_overrides.py::get_override_history")
_veredito("3", V12 + "format 1 shares (one file per position) only exist in links written by old Python versions; the share that is baked "
          "today is always in groups (`position_path` is already in this class)", "server/shares.py::_position_name")
_veredito("3", RIG + "1116 (the decision that lost the race to the deadline answers `Decision already timed out`: the rig has 234 of them), "
          "1154 (the automatic events of the deadline go into the `ACTION_RESULT`), 1260 and 1266 (the same events broadcast when the "
          "message is refused). 1201-1202 is a guard: the sender's own socket is in `ws_connections`, so the `else` of the fan-out "
          "never runs", "server/ws.py::game_ws")

_veredito("3", V12 + "62 and 86 (`except ValueError` of `Hero.play_card`): the card was just checked to be in the hand "
          "(53-58 and 74-80), and `play_card` only raises for a card that is not in it or an ultimate, which never sits in the hand; the "
          "other missing lines are the out-of-phase, absent hero and already-committed refusals, which the transports answer first "
          "(`InvalidPhaseError` and `CardNotInHandError` in `ws.py`) or the second commit that the table probe recorded (refused, WS and REST)",
          "engine/phases.py::commit_card")
_veredito("3", V12 + "454: `hero_id` comes from the token that the game minted for one of its heroes, and no override removes a hero from the game",
          "server/ws.py::_handle_commit_card")

# Batch E, the first of the small functions: parameters that no builder in the game ever fills (the builders were all read).
_veredito("3", V12 + "the only builders (Gydion's Wish and spells: `gydion_effects.py` 155, 172, 601, 871 and the nested one in `spells.py`) "
          "always pass `caster_id`, so the `caster_key` branch and the fallback to the actor never run",
          "engine/steps/spells.py::CastSpellStep._caster_id", "engine/steps/spells.py::RemovePreparedSpellsStep._caster_id")
_veredito("3", V12 + "the only builder (`gydion_effects.py` 718) passes `hero_id`, so `hero_key` and the actor never run",
          "engine/steps/combat.py::RestoreSpentLifeCounterStep.resolve")
_veredito("3", V12 + "the only builder (Takahide, `takahide_effects.py` 569) passes `hero_id`",
          "engine/steps/cards.py::SwapWithDeckCardStep._resolve_hero")
_veredito("3", V12 + "the two builders (Razzle) pass `hero_id`, none passes `origin_key`",
          "engine/steps/pieces.py::SpawnHeroPieceStep._origin_hex")
_veredito("3", V12 + "the three builders (Arien, Sabina twice) pass `unit_a_id`, none `unit_a_key`",
          "engine/steps/utility.py::CheckAdjacencyStep.resolve")
_veredito("3", V12 + "no builder passes `killer_key`: the credit of the kill comes from `killer_id` or from the actor",
          "engine/steps/cards.py::ForceDiscardOrDefeatStep.resolve")
_veredito("3", V12 + "both builders (`MoveUnitStep`, the push) pass `mine_ids` and `victim_id` as literals, so the context keys "
          "(`mine_ids_key`, `victim_key`, kept for old callers) never run", "engine/steps/movement.py::TriggerMineStep.resolve")
_veredito("3", V12 + "the seven builders ask for `expected_type=HERO`: `MINION` and an unknown type never run",
          "engine/steps/utility.py::CheckUnitTypeStep.resolve")
_veredito("3", V12 + "the four builders (Ursafar, Wasp) use `operation=AND`: `OR` and an unknown operation never run",
          "engine/steps/utility.py::CombineBooleanContextStep.resolve")

_veredito("4", "tool: only `scripts/replay.py` (and the clock telemetry for analysis) uses it; no route calls it",
          "server/replay.py::replay_game", "server/replay.py::load_clock_telemetry")
_veredito("4", "Python's internal diagnostic (reopens the log at the end of the game and only writes to the error log); no effect on any route's answer",
          "server/replay.py::verify_replay", "server/replay.py::verify_replay_in_background",
          "server/replay.py::verify_replay_in_background._run")

# (regex over "module::function", class, reason or how to reach it): holds for what has no entry of its own above.
RESTART = ("restart with a finished or won game and save reuse, which the restart probe (`reiniciar.py`, already measured) "
           "does not reach without waiting for the deadline; the age-based cleanup itself was checked in version 5 (`gravar_limpeza.py` and `server/tests/limpeza.rs`)")
PADROES_COBERTURA = [
    (r"^goa2/engine/steps/effects\.py::CancelEffectsStep", "3", "only the docstring example builds the step"),
    (r"^goa2/engine/steps/cards\.py::RestoreCardInitiativeStep", "3", "legacy: only with `rules_version` below 3"),
    (r"^goa2/server/routes_games\.py::", "1",
     "REST move route (`gravar_rest.py` calls all of them; what remains is a rare error branch). To reach it: call the route in the branch's state"),
    (r"^goa2/server/time_control\.py::timed_rest_mutation", "1", "clock in the REST move routes (same as `routes_games.py`)"),
    (r"^goa2/server/(registry|app)\.py::", "1",
     RESTART + ". To reach it: `reiniciar.py` with `GOA2_GAME_TTL_DAYS` and the idle time small, the finished game left stopped and the restart after the deadline"),
    (r"^goa2/engine/persistence\.py::", "1",
     "JSON save of the state, from Python (Rust keeps the log, `servidor-rust.md` 5.2). " + RESTART),
    (r"^goa2/server/replay\.py::(ReplayRecorder\.restore_from_save|cleanup_old_replays|_replay_ttl_days)", "1", RESTART),
    (r"^goa2/server/game_logger\.py::(delete_game_logs|GameLogger\.close)", "1", RESTART),
    (r"^goa2/server/(shares|bug_reports)\.py::(_ensure_legacy_shares_indexed|migrate_share_to_groups|"
     r"_normalize_decision_index|position_path)", "3", "migration of data recorded by an old Python version"),
    (r"^goa2/server/replay\.py::_apply_decision", "1",
     "the log decisions that the probe does not record (`timer_timeout`, `ov_patch`, `ov_unstick`, `ov_rewind`) when the log is redone by the replay. "
     "To reach it: open `/replays/{id}/state` of a game with those decisions"),
    (r"^goa2/server/ws\.py::_normalize_ping_target", "1",
     "malformed `POINTER` target (hex off the board, hidden unit). To reach it: room probe with a malformed `POINTER`"),
    (r"^goa2/server/ws\.py::", "1",
     "out-of-order or malformed client message, or override expiry. To reach it: room probe (`sala-dif-*`) with the case"),
    (r"^goa2/server/time_control\.py::", "1",
     "clock resume and deadline (`resume_timers`, planning deadline). To reach it: pause and resume the game with a clock through the override"),
    (r"^goa2/server/", "1",
     "server branch that the probes do not reach (disk error, TTL, another game's token). To reach it: directed error probe"),
    (r"^goa2/draft/", "1", "draft branch that the probe does not reach"),
    (r"^goa2/scripts/", "1",
     "card branch that no game of 1,200 + the fixtures exercised. To reach it: `tools/conferencia/gravar_cobertura.py <Hero>` "
     "with more candidates, or a staged game"),
    (r"^goa2/engine/(steps|filters)", "1",
     "step or filter branch that no game exercised (usually a rare target or input). To reach it: a staged game of the card that builds it"),
    (r"^goa2/(engine|domain)/", "1", "rule branch that no game exercised. To reach it: a staged game"),
]

# The generic class 1 pattern is also a verdict, "reachable, no proof", with the way to reach it.
PADROES_COBERTURA = [(pat, cls, why if cls != "1" or why.startswith(ALC) else ALC + why) for pat, cls, why in PADROES_COBERTURA]

IA_MODULOS = {"goa2/domain/card_knowledge.py"}


def classe_cobertura_modulo(rel):
    v = MODULOS.get(rel)
    if v:
        return ("2" if v[1] == BETA_REASON else "4", v[1])
    if rel in IA_MODULOS:
        return ("4", IA)
    return None


# ---------------------------------------------------------------- not_ported! (inventario.py, `naoportado`)

# (start of the `not_ported!` message, who validates beforehand or how to get there). The message is the
# code's, without the quotes. The seven `effect {id}: <hook>` in `effects/mod.rs` are the "effect with no
# arm" branch, proved by `tests/effect_arms.rs` (no ready hero gets there); the eighth (the value
# aura) goes here. The project rule holds: what is reached through outside input (WebSocket,
# REST, override, replay log) becomes a `Result` or a Python answer, not a panic; the rest is
# a program invariant, and the server isolates the game anyway (`catch_unwind`).
NAO_PORTADO = [
    ("effect {id}: ", "effect with no arm: `tests/effect_arms.rs` calls each hook of each card of the 32 ready heroes and "
                      "fails if any lands here; the beta hero does not count (`hero_is_ready`, which `POST /games`, the draft and the replay check)"),
    ("value aura with a count filter with no translation", "hero data: the same test checks that every aura of the 32 ready "
                                                         "heroes has a fixed bonus or a translated filter"),
    ("Trinkets card without Trinkets in the game", "invariant: only Trinkets' hand has these cards, and the Turret is born with "
                                                   "her (`State::turret`); no effect passes a card from one hero to another"),
    ("CreateEffectStep with no actor", "invariant: only a hero card builds the step, with the hero as the actor; the override's `force_actor` "
                                  "only accepts a hero (the overrides fuzz did not get here in 8,000 games)"),
    ("attack bonus with", "invariant: the bonus keys only receive an integer or a boolean from the steps; the context never comes from outside"),
    ("ResolveDisplacementStep of a non-minion", "invariant: the displaced list at the end of the round only has minions"),
    ("RespawnMinionAtHexStep of a non-hero", "invariant: a hero card step (Dodger, Gydion), with the hero as the actor"),
    ("context key {k} with value", "invariant: the entity keys only receive `Val::Entity`; the answer of whoever plays "
                                        "goes first through the `SelectStep` validation (`REJECT_ANSWERS_OUTSIDE_THE_OFFER`)"),
    ("fast travel of a non-hero", "invariant: the filter is only built by hero cards (Fast Travel, Clear) with the hero as the actor"),
    ("clear with no one acting on the board", "REACHED by an override (`force_actor`, `remove_entity` in the middle of Clear): fixed in version 4, "
                                          "writes the empty list like Python (without an origin, the `RangeFilter` finds no token) and the fuzz of "
                                          "overrides (`tests/random_games.rs`) and `tests/overrides.rs` cover"),
    ("ResolveCardTextStep with no registered effect", "embedded data: the cards of the ready heroes have an effect (checked by "
                                                    "`tests/effect_arms.rs`); only Brynn's ultimate does not have one, and it is never played"),
    ("PlaceTokenStep to outside the board", "invariant: the tile comes from board candidates (`SelectStep` revalidates the answer against them)"),
    ("token of a non-hero", "invariant: the token's owner is the hero who acts"),
    ("MoveTokenStep to outside the board", "invariant: the tile comes from board candidates (`SelectStep` revalidates the answer against them)"),
    ("PlaceMarkerStep with no one acting", "invariant: only a hero card builds the step, with the hero as the actor"),
    ("PlaceTurretStep without Trinkets in the game", "invariant: only Trinkets' card builds the step, and the Turret is born with her"),
    ("key {k} with {v:?} where a tile was expected", "invariant: the tile keys only receive `Val::Hex` from the selection steps"),
    ("displacement with no one acting", "invariant: the displacement comes from a hero card, with the hero as the actor"),
    ("MoveUnitStep to outside the board", "invariant: the tile comes from board candidates (`SelectStep` revalidates the answer against them)"),
    ("MinePathChoiceStep with no actor", "invariant: the mine path is the choice of a hero who moves"),
    ("push distance", "invariant: the distance keys only receive an integer from the steps"),
    ("SelectStep with no hero acting", "invariant: every `SelectStep` is from a hero card; `force_actor` only accepts a hero"),
    ("MultiSelectStep of {:?}", "Python also handles `HEX` (the board tiles), but the 14 `MultiSelectStep` builds of the cards "
                                "only use unit or unit-or-token; a card step, nothing from outside builds it"),
    ("MultiSelectStep of a non-hero", "invariant: a hero card step, with the hero as the actor"),
    ("MayRepeatOnceStep of a non-hero", "invariant: a hero card step, with the hero as the actor"),
]


def veredito_nao_portado(msg):
    """The verdict of the `not_ported!` with message `msg` (with the code's quotes and escapes)."""
    text = msg.strip('"').replace('\\"', '"')
    for start, why in NAO_PORTADO:
        if text.startswith(start):
            return why
    return ""
