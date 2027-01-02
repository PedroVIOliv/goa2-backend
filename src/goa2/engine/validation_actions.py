from __future__ import annotations

from typing import TYPE_CHECKING, Any

from goa2.domain.models import Card
from goa2.domain.models.effect import ActiveEffect, EffectType
from goa2.domain.models.enums import ActionType, CardColor
from goa2.domain.rules_version import CARD_TEXT_FAST_TRAVEL
from goa2.domain.types import HeroID, UnitID
from goa2.engine.validation_types import ValidationContext, ValidationResult

if TYPE_CHECKING:
    from goa2.domain.hex import Hex
    from goa2.domain.state import GameState


# Replacement actions stand in for the whole action they replace, so anything
# preventing that action also prevents its replacement.
_ACTION_PREREQUISITES: dict[ActionType, tuple[ActionType, ...]] = {
    ActionType.FAST_TRAVEL: (ActionType.MOVEMENT,),
    ActionType.CLEAR: (ActionType.ATTACK,),
}


class ActionValidationMixin:
    if TYPE_CHECKING:
        # Provided at runtime by sibling EffectValidationMixin in ValidationService.
        def _is_effect_active(self, effect: ActiveEffect, state: GameState) -> bool: ...
        def _is_in_scope(
            self,
            effect: ActiveEffect,
            target_id: str,
            target_hex: Hex,
            state: GameState,
        ) -> bool: ...
        def _unit_ignores_effect_due_to_immunity(
            self, effect: ActiveEffect, target_id: str, state: GameState
        ) -> bool: ...
        def _actor_blocked_by_effect(
            self, effect: ActiveEffect, actor: Any, target: Any, state: GameState
        ) -> bool: ...

    def can_perform_action(
        self,
        state: GameState,
        actor_id: str,
        action_type: ActionType,
        context: dict[str, Any] | ValidationContext | None = None,
        is_replacement: bool = True,
    ) -> ValidationResult:
        """
        Can actor perform this action type?
        Checks: PREVENT_MOVEMENT, PREVENT_ATTACK, PREVENT_SKILL, etc.

        Fast Travel and Clear usually replace another action, which must be
        allowed too. Pass is_replacement=False when a card's text grants them.
        """
        context = context or {}
        replaced = _ACTION_PREREQUISITES.get(action_type, ()) if is_replacement else ()
        required_action_types = (*replaced, action_type)

        card_obj = context.get("card")

        # Helper to check exceptions
        def matches_exception(exceptions: list[CardColor]) -> bool:
            if not exceptions:
                return False
            # Check context for card
            if card_obj and isinstance(card_obj, Card):
                return card_obj.current_color in exceptions
            return False

        # First restriction effect (if any) that blocks the entity standing at
        # check_hex. Scope + block checks use check_id so a multi-piece hero can
        # be evaluated per-piece (team + self identity resolve through the piece).
        def blocking_effect(check_id: str, check_hex: Hex) -> ActiveEffect | None:
            actor_unit = state.get_unit(UnitID(check_id))
            for required_action_type in required_action_types:
                for effect in state.active_effects:
                    if not self._is_effect_active(effect, state):
                        continue
                    if required_action_type not in effect.restrictions:
                        continue
                    if matches_exception(effect.except_card_colors):
                        continue
                    if not self._is_in_scope(effect, check_id, check_hex, state):
                        continue
                    if self._unit_ignores_effect_due_to_immunity(effect, check_id, state):
                        continue
                    if self._actor_blocked_by_effect(effect, actor_unit, None, state):
                        return effect
            return None

        def card_effect_blocker(check_id: str) -> tuple[str, str] | None:
            """Check always-on card effects which gate action availability.

            Unlike ActiveEffect restrictions, these effects (currently
            Cordelia's ultimate) exist by virtue of an unlocked ultimate or a
            resolved face-up card, so they are discovered through the card
            effect registry rather than ``state.active_effects``.
            """
            from goa2.engine.effects import get_active_aura_effects

            for required_action_type in required_action_types:
                for team in state.teams.values():
                    for source_hero in team.heroes:
                        for source_card, card_effect in get_active_aura_effects(state, source_hero):
                            reason = card_effect.get_action_prevention_reason(
                                state,
                                source_hero,
                                source_card,
                                check_id,
                                required_action_type,
                                card_obj if isinstance(card_obj, Card) else None,
                            )
                            if reason:
                                return reason, str(source_hero.id)
            return None

        def blocking_result(check_id: str, check_hex: Hex) -> ValidationResult | None:
            blocked = blocking_effect(check_id, check_hex)
            if blocked is not None:
                return ValidationResult.deny(
                    reason=f"Action prevented by effect: {blocked.effect_type.value}",
                    effect_ids=[blocked.id],
                    source=blocked.source_id,
                )
            card_block = card_effect_blocker(check_id)
            if card_block is not None:
                reason, source_id = card_block
                return ValidationResult.deny(reason=reason, source=source_id)
            return None

        # Check Active Effects (Zones/Auras) that restrict actions.
        actor_loc = state.get_position(actor_id)
        if actor_loc:
            blocked = blocking_result(actor_id, actor_loc)
            if blocked is not None:
                return blocked
            return ValidationResult.allow()

        # Unbound multi-piece hero: each piece is an independent actor. The hero
        # can perform the action if ANY piece can; deny only if every on-board
        # piece is blocked (the acting piece is chosen later, per-piece).
        hero = state.get_hero(HeroID(actor_id))
        if hero is not None and hero.is_multi_piece:
            last_blocked: ValidationResult | None = None
            has_piece = False
            for pid in state.get_piece_ids(actor_id):
                piece_loc = state.get_position(pid)
                if piece_loc is None:
                    continue
                has_piece = True
                blocked = blocking_result(pid, piece_loc)
                if blocked is None:
                    return ValidationResult.allow()
                last_blocked = blocked
            if has_piece and last_blocked is not None:
                return last_blocked

        return ValidationResult.allow()

    def can_fast_travel(
        self,
        state: GameState,
        unit_id: str,
        context: dict[str, Any] | None = None,
        source_card_id: str | None = None,
        is_movement_action: bool = True,
    ) -> ValidationResult:
        """
        Can unit perform Fast Travel?

        Fast Travel replaces a Movement action, so the unit must be allowed to
        perform both Movement and Fast Travel. The latter remains a distinct
        action restriction for effects that name Fast Travel explicitly.

        Fast Travel granted by a card's text (is_movement_action=False) is not a
        movement action: only an effect that names Fast Travel stops it.
        """
        validation_context = dict(context or {})
        card_id = source_card_id or validation_context.get("current_card_id")
        if "card" not in validation_context and card_id:
            card = state.get_card_by_id(card_id)
            if card is not None:
                validation_context["card"] = card

        return self.can_perform_action(
            state,
            unit_id,
            ActionType.FAST_TRAVEL,
            validation_context,
            is_replacement=is_movement_action or state.rules_version < CARD_TEXT_FAST_TRAVEL,
        )

    def can_repeat_action(
        self,
        state: GameState,
        actor_id: str,
        context: dict[str, Any] | None = None,
    ) -> ValidationResult:
        """
        Can actor repeat an action?
        Checks: PREVENT_ACTION_REPEAT effects, and that the action is not itself a repeat.
        """
        from goa2.engine.steps.phases import REPEATED_ACTION_KEY

        if context and context.get(REPEATED_ACTION_KEY):
            return ValidationResult.deny(reason="A repeated action cannot be repeated")

        # First repeat-prevention effect (if any) blocking the entity at
        # check_hex. Uses check_id so a multi-piece hero can be evaluated
        # per-piece (team + self identity resolve through the piece).
        def blocking_effect(check_id: str, check_hex: Hex) -> ActiveEffect | None:
            actor_unit = state.get_unit(UnitID(check_id))
            for effect in state.active_effects:
                if effect.effect_type != EffectType.REPEAT_PREVENTION:
                    continue
                if not self._is_effect_active(effect, state):
                    continue
                if not self._is_in_scope(effect, check_id, check_hex, state):
                    continue
                if self._unit_ignores_effect_due_to_immunity(effect, check_id, state):
                    continue
                if self._actor_blocked_by_effect(effect, actor_unit, None, state):
                    return effect
            return None

        # Check for repeat prevention via ActiveEffects.
        actor_loc = state.get_position(actor_id)
        if actor_loc:
            blocked = blocking_effect(actor_id, actor_loc)
            if blocked:
                return ValidationResult.deny(
                    reason="Action repeat prevented",
                    effect_ids=[blocked.id],
                    source=blocked.source_id,
                )
            return ValidationResult.allow()

        # Unbound multi-piece hero: each piece is an independent actor. The hero
        # can repeat if ANY piece can; deny only if every on-board piece is
        # blocked (the acting piece is chosen later, per-piece).
        hero = state.get_hero(HeroID(actor_id))
        if hero is not None and hero.is_multi_piece:
            last_blocked: ActiveEffect | None = None
            has_piece = False
            for pid in state.get_piece_ids(actor_id):
                piece_loc = state.get_position(pid)
                if piece_loc is None:
                    continue
                has_piece = True
                blocked = blocking_effect(pid, piece_loc)
                if blocked is None:
                    return ValidationResult.allow()
                last_blocked = blocked
            if has_piece and last_blocked is not None:
                return ValidationResult.deny(
                    reason="Action repeat prevented",
                    effect_ids=[last_blocked.id],
                    source=last_blocked.source_id,
                )

        return ValidationResult.allow()
