"""EffectManager for creating and expiring effects."""

from __future__ import annotations

from typing import TYPE_CHECKING

from goa2.domain.models.effect import (
    ActiveEffect,
    DurationType,
    EffectScope,
    EffectType,
    Shape,
)
from goa2.domain.models.enums import ActionType, CardState
from goa2.domain.rules_version import ATTACK_IMMUNITY_COVERS_WHOLE_ACTION, CARD_LOCATION_RULES

if TYPE_CHECKING:
    from goa2.domain.state import GameState


class EffectManager:
    """
    Manages effect lifecycle: creation, expiration, querying.
    Works alongside ValidationService.
    """

    @staticmethod
    def award_minion_defeat_bounties(state: GameState, minion_id: str) -> list:
        """Pay out MINION_DEFEAT_BOUNTY effects (Swift's Mark for Death / Hunting
        Season) when an enemy minion in radius is defeated.

        Any player's defeat counts. The radius is measured from the
        beneficiary's *current* hex (it moves with them), and each effect pays at
        most ``max_value`` coins total (decremented per payout). Returns the
        GameEvents for coins granted.
        """
        from goa2.domain.events import GameEvent, GameEventType
        from goa2.domain.types import BoardEntityID, HeroID, UnitID
        from goa2.engine.stats import _is_effect_active
        from goa2.engine.topology import topology_distance

        events: list = []
        minion = state.get_unit(UnitID(minion_id))
        minion_hex = state.entity_locations.get(BoardEntityID(minion_id))
        if minion is None or minion_hex is None:
            return events

        for effect in state.active_effects:
            if effect.effect_type != EffectType.MINION_DEFEAT_BOUNTY:
                continue
            if not _is_effect_active(effect, state):
                continue
            if (effect.max_value or 0) <= 0:
                continue
            beneficiary = state.get_hero(HeroID(effect.protected_unit_id))
            if beneficiary is None:
                continue
            # Only enemy minions of the beneficiary count.
            if getattr(minion, "team", None) == beneficiary.team:
                continue
            bene_hex = state.get_position(effect.protected_unit_id)
            if bene_hex is None:
                continue
            if topology_distance(bene_hex, minion_hex, state) > (effect.scope.range or 0):
                continue

            beneficiary.gold += 1
            effect.max_value = (effect.max_value or 0) - 1
            events.append(
                GameEvent(
                    event_type=GameEventType.GOLD_GAINED,
                    actor_id=effect.protected_unit_id,
                    target_id=minion_id,
                    metadata={"amount": 1, "reason": "minion_defeat_bounty"},
                )
            )
        return events

    @staticmethod
    def create_effect(
        state: GameState,
        source_id: str,
        effect_type: EffectType,
        scope: EffectScope,
        duration: DurationType = DurationType.THIS_TURN,
        source_card_id: str | None = None,
        except_card_colors: list | None = None,
        except_attacker_ids: list[str] | None = None,
        is_active: bool = False,
        origin_action_type: ActionType | None = None,
        **kwargs,
    ) -> ActiveEffect | None:
        """Create and register a new spatial effect.

        Positional origins bind to the physical board entity: a multi-piece
        hero's implicit (or self-referencing) origin resolves to the acting
        piece, because the owner hero ID has no board position once its turn
        ends and the effect would silently lose its anchor.

        Card-bound effects are deduplicated: see ``_find_existing_instance``.
        """
        if scope.shape != Shape.GLOBAL and scope.origin_hex is None:
            origin_id = scope.origin_id or source_id
            board_origin = state.resolve_board_actor(str(origin_id))
            if board_origin != str(origin_id):
                scope = scope.model_copy(update={"origin_id": board_origin})

        if effect_type == EffectType.STATIC_BARRIER:
            barrier_origin = kwargs.get("barrier_origin_id") or source_id
            board_barrier_origin = state.resolve_board_actor(str(barrier_origin))
            if board_barrier_origin != str(barrier_origin):
                kwargs["barrier_origin_id"] = board_barrier_origin

        existing = EffectManager._find_existing_instance(state, source_card_id, effect_type, scope)
        if existing is not None:
            return existing

        card = state.get_card_by_id(source_card_id) if source_card_id else None
        # A card can retrieve itself before the rest of its text creates an effect.
        if (
            card is not None
            and card.state == CardState.HAND
            and state.rules_version >= CARD_LOCATION_RULES
        ):
            return None

        # Dormancy models "played, but not yet resolved": FinalizeHeroTurnStep
        # activates a card's effects when it resolves. That hook only ever fires
        # for a hero's current turn card, so an effect bound to a card that is
        # not awaiting resolution — one re-performed after resolving, or an
        # enemy's card driven by Mind Grip — would stay dormant forever.
        if card is not None and card.state != CardState.UNRESOLVED:
            is_active = True

        if (
            origin_action_type == ActionType.ATTACK
            and state.rules_version >= ATTACK_IMMUNITY_COVERS_WHOLE_ACTION
        ):
            from goa2.engine.rules import attack_is_basic

            actor_id = str(state.current_actor_id) if state.current_actor_id else None
            kwargs["origin_attack_is_basic"] = attack_is_basic(state, actor_id)

        effect = ActiveEffect(
            id=f"eff_{state.create_entity_id('e')}",
            source_id=source_id,
            source_card_id=source_card_id,
            effect_type=effect_type,
            scope=scope,
            duration=duration,
            created_at_turn=state.turn,
            created_at_round=state.round,
            except_card_colors=except_card_colors or [],
            except_attacker_ids=except_attacker_ids or [],
            is_active=is_active,
            origin_action_type=origin_action_type,
            **kwargs,
        )
        state.add_effect(effect)
        if card is not None:
            card.is_active = True
        return effect

    @staticmethod
    def _find_existing_instance(
        state: GameState,
        source_card_id: str | None,
        effect_type: EffectType,
        scope: EffectScope,
    ) -> ActiveEffect | None:
        """The live instance of this effect on its physical card.

        Game rule: only one instance of an active effect per card can be
        active, and performing an already-active card effect does not duplicate
        it. Identity ignores performer and runtime origin/range, both of which
        can change under Mind Grip. ``scope.affects`` remains in the key because
        Bulwark legitimately creates separate SELF and FRIENDLY_UNITS rows.

        The match ignores ``is_active`` so a present-but-deactivated row still
        blocks a duplicate, and callers must treat a hit as a pure no-op: no
        payload or charge refresh, no new timestamps, and no ``card.is_active``
        write, since a card deliberately turned facedown must not be
        reactivated by a repeat.

        Effects with no card (token-bound effects, engine-internal delayed
        triggers) are never deduplicated — their lifecycle is the token's or
        the schedule's, not a card's.
        """
        if not source_card_id:
            return None
        return next(
            (
                effect
                for effect in state.active_effects
                if effect.source_card_id == source_card_id
                and effect.effect_type == effect_type
                and effect.scope.affects == scope.affects
            ),
            None,
        )

    @staticmethod
    def _is_token_bound(effect: ActiveEffect) -> bool:
        """Whether this effect's lifecycle belongs entirely to a token.

        Tali's Ice and Totem, Min's Smoke bomb and Trinkets' turret aura are
        projected by a physical token, not by their placer or by the card that
        placed them. The token stays on the board when its hero is defeated or
        the card leaves play, so the effect must stay with it — the only thing
        that ends it is ``_remove_token_from_board``.

        Legacy rows created before ``token_id`` existed are recognised by their
        anchor: no card, and a scope origin naming a token entity.
        """
        return effect.token_id is not None

    @staticmethod
    def _update_card_active_status(state: GameState, card_id: str):
        """
        Set card.is_active based on whether any effects reference it.
        """
        has_active_effect = any(e.source_card_id == card_id for e in state.active_effects)
        card = state.get_card_by_id(card_id)
        if card:
            card.is_active = has_active_effect

    @staticmethod
    def expire_by_card(state: GameState, card_id: str):
        """Remove all effects linked to a specific card (premature removal).

        Intentionally does NOT collect or run ``finishing_steps``: those fire
        only when an effect ends *naturally* via its duration (see
        ``expire_active_turn_effects`` / ``expire_effects``). An effect cut short
        — card leaves play, source defeated — must not trigger its end-of-turn /
        end-of-round payload. (Per game rules: e.g. if Min is defeated the
        Death Grenade does not explode.)
        """
        state.active_effects = [e for e in state.active_effects if e.source_card_id != card_id]
        card = state.get_card_by_id(card_id)
        if card:
            card.is_active = False

    @staticmethod
    def expire_active_turn_effects(
        state: GameState,
    ) -> list[tuple[str, list]]:
        """Expire THIS_TURN and active NEXT_TURN effects.

        NEXT_TURN effects are active on created_at_turn + 1 (same round only).
        Returns [(source_id, finishing_steps)] for expired effects that carry
        finishing steps.
        """
        finishing, expiring_ids = EffectManager.collect_turn_expiry(state)
        EffectManager.remove_effects(state, expiring_ids)
        return finishing

    @staticmethod
    def collect_turn_expiry(
        state: GameState,
    ) -> tuple[list[tuple[str, list]], list[str]]:
        """The finishing steps and ids of the effects that end with this turn,
        without removing them."""

        def is_expiring_this_turn(e: ActiveEffect) -> bool:
            if EffectManager._is_token_bound(e):
                return False
            if e.duration == DurationType.THIS_TURN:
                return True
            if e.duration == DurationType.NEXT_TURN:
                if state.round != e.created_at_round:
                    return True  # Cross-round NEXT_TURN effects always expire
                return state.turn >= e.created_at_turn + 1
            return False

        expiring = [e for e in state.active_effects if is_expiring_this_turn(e)]
        # AFTER_CARDS_PLAYED_TRIGGER payloads fire only at their dedicated
        # firing point (start_resolution_phase); expiring here means the
        # window was missed (round boundary etc.) → fizzle silently.
        finishing: list[tuple[str, list]] = [
            (e.source_id, e.finishing_steps)
            for e in expiring
            if e.finishing_steps and e.effect_type != EffectType.AFTER_CARDS_PLAYED_TRIGGER
        ]
        return finishing, [e.id for e in expiring]

    @staticmethod
    def remove_effects(state: GameState, effect_ids: list[str]) -> None:
        """Remove effects by id (natural expiry; finishing steps are the caller's)."""
        ids = set(effect_ids)
        removed = [e for e in state.active_effects if e.id in ids]
        state.active_effects = [e for e in state.active_effects if e.id not in ids]
        for card_id in {e.source_card_id for e in removed if e.source_card_id}:
            EffectManager._update_card_active_status(state, card_id)

    @staticmethod
    def expire_effects(state: GameState, duration: DurationType) -> list[tuple[str, list]]:
        """Remove all effects matching duration type.

        Returns [(source_id, finishing_steps)] for expired effects that carry
        finishing steps (used by DELAYED_TRIGGER effects). Token-bound effects
        have no duration lifecycle — they end with their token.
        """
        expiring = [
            e
            for e in state.active_effects
            if e.duration == duration and not EffectManager._is_token_bound(e)
        ]
        finishing: list[tuple[str, list]] = [
            (e.source_id, e.finishing_steps)
            for e in expiring
            if e.finishing_steps and e.effect_type != EffectType.AFTER_CARDS_PLAYED_TRIGGER
        ]
        affected_card_ids = {e.source_card_id for e in expiring if e.source_card_id}
        expiring_ids = {e.id for e in expiring}
        state.active_effects = [e for e in state.active_effects if e.id not in expiring_ids]
        for card_id in affected_card_ids:
            EffectManager._update_card_active_status(state, card_id)
        return finishing

    @staticmethod
    def expire_by_source(state: GameState, source_id: str):
        """Cancel effects when a hero is defeated (premature removal).

        Intentionally does NOT collect or run ``finishing_steps``. Finishing
        steps are an effect's *natural* end-of-turn/round payload and only fire
        when the effect expires on schedule (``expire_active_turn_effects`` /
        ``expire_effects``). When the source ends prematurely (defeated), the
        payload must not run — per game rules a delayed trigger whose owner is
        gone simply fizzles (e.g. Min's Death Grenade does not explode). Any
        physical leftovers (tokens) are reclaimed by the normal round-end sweep.

        A card-bound effect ends with the physical card's owner, regardless of
        who performed its action. ``source_id`` still names the performer for
        effect semantics; defeating that performer does not cancel an effect on
        another hero's card. Cardless effects continue to end with their source.

        Token-bound effects are exempt: the token outlives its placer, so its
        effect does too (see ``_is_token_bound``).
        """

        def is_expiring(effect: ActiveEffect) -> bool:
            if EffectManager._is_token_bound(effect):
                return False
            if effect.source_card_id:
                owner = state.get_card_owner(effect.source_card_id)
                if owner is not None:
                    return str(owner.id) == str(source_id)
            return effect.source_id == source_id

        affected_card_ids = {
            e.source_card_id for e in state.active_effects if is_expiring(e) and e.source_card_id
        }
        state.active_effects = [e for e in state.active_effects if not is_expiring(e)]
        for card_id in affected_card_ids:
            EffectManager._update_card_active_status(state, card_id)

    # -------------------------------------------------------------------------
    # Activation / Deactivation
    # -------------------------------------------------------------------------

    @staticmethod
    def activate_effects_by_card(state: GameState, card_id: str):
        """
        Activate all effects linked to a specific card.
        Called when a card becomes RESOLVED (after hero's turn completes).
        """
        for effect in state.active_effects:
            if effect.source_card_id == card_id:
                effect.is_active = True

    @staticmethod
    def deactivate_effects_by_card(state: GameState, card_id: str):
        """
        Deactivate all effects linked to a specific card.
        Called when a card leaves played state or is turned facedown.
        """
        for effect in state.active_effects:
            if effect.source_card_id == card_id:
                effect.is_active = False

    @staticmethod
    def activate_effect_by_id(state: GameState, effect_id: str):
        """Explicitly activate a specific effect by ID (for card abilities that reactivate)."""
        for effect in state.active_effects:
            if effect.id == effect_id:
                effect.is_active = True
                return

    @staticmethod
    def deactivate_effect_by_id(state: GameState, effect_id: str):
        """Explicitly deactivate a specific effect by ID."""
        for effect in state.active_effects:
            if effect.id == effect_id:
                effect.is_active = False
                return

    @staticmethod
    def expire_effect_by_id(state: GameState, effect_id: str):
        """Remove a single effect by ID and refresh its card's active status.

        Use this (instead of ``deactivate_effect_by_id``) when an effect is
        permanently *consumed* — e.g. a one-shot disruptor that fires once and
        is spent. ``deactivate_effect_by_id`` only flips ``effect.is_active`` and
        leaves the effect in ``active_effects``; because a card's ``is_active``
        flag tracks effect *existence* (see ``_update_card_active_status``), the
        owning card would stay marked active (tapped) even though its effect is
        done. Removing the effect outright untaps a card whose only effect was
        this one, and suppresses re-triggering regardless of card linkage.
        """
        card_ids = {
            e.source_card_id for e in state.active_effects if e.id == effect_id and e.source_card_id
        }
        state.active_effects = [e for e in state.active_effects if e.id != effect_id]
        for card_id in card_ids:
            EffectManager._update_card_active_status(state, card_id)

    @staticmethod
    def cleanup_stale_effects(state: GameState):
        """
        Remove effects that are no longer active and have expired.
        Called at round end for memory cleanup.

        Effects are removed if:
        - They have a source card AND is_active is False (card left play/went facedown)
        - AND they're not PASSIVE (PASSIVE effects persist)
        """

        def is_effect_valid(effect: ActiveEffect) -> bool:
            # Effects without card link are always valid (cleaned by duration)
            if effect.source_card_id is None:
                return True
            # PASSIVE effects are always valid
            if effect.duration == DurationType.PASSIVE:
                return True
            # Card-based effects are valid if still active
            return effect.is_active

        state.active_effects = [e for e in state.active_effects if is_effect_valid(e)]
