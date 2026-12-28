"""
TopologyService: Dynamic board connectivity aware of reality splits.

This service wraps all distance/connectivity queries to respect active
TopologyConstraint effects (Nebkher's Crack in Reality, etc.).

The core idea is that Nebkher's "Crack in Reality" splits the board into
disconnected regions. Units on opposite sides of the split cannot interact
"as if the other side did not exist."

Regions:
- NEGATIVE: Hexes where axis coordinate < split_value
- ZERO: Hexes where axis coordinate == split_value (the "bridge")
- POSITIVE: Hexes where axis coordinate > split_value

Tier 2 (TOPOLOGY_SPLIT): NEGATIVE <-> POSITIVE blocked, ZERO bridges both
Tier 3 (TOPOLOGY_ISOLATION): Same as Tier 2, plus the caster's own space is
reachable only from ZERO. That last restriction is ONE-WAY: the caster ignores
his own reality shift entirely, so queries originating from his space are always
connected. Note these queries are directional — `origin` is the acting side.

Usage:
    from goa2.engine.topology import get_topology_service

    topo = get_topology_service()
    if topo.distance(origin, target, state) <= range:
        # Target is in range (and connected)

    # Or use the module-level convenience functions:
    from goa2.engine.topology import topology_distance, are_connected

    if topology_distance(origin, target, state) <= range:
        ...
"""

from __future__ import annotations

import math
import threading
from collections.abc import Iterable
from typing import TYPE_CHECKING

from goa2.domain.hex import Hex
from goa2.domain.models.effect import ActiveEffect, EffectType, Shape

if TYPE_CHECKING:
    from goa2.domain.state import GameState

# (effect id, unit id) pairs whose "does this unit ignore the effect?" question
# is being answered on this thread; see TopologyService._ignored_for_units.
_asking = threading.local()


def _ignore_questions() -> set[tuple[str, str]]:
    if not hasattr(_asking, "questions"):
        _asking.questions = set()
    return _asking.questions


class TopologyService:
    """
    Topology-aware distance and connectivity service.

    This service is the authority on whether two hexes can "see" each other
    given active topology constraints (like Nebkher's reality splits).

    All game logic that needs to check distance, adjacency, or connectivity
    should use this service instead of raw Hex.distance() calls.
    """

    # -------------------------------------------------------------------------
    # Primary API - Use these methods in game logic
    # -------------------------------------------------------------------------

    def distance(
        self,
        origin: Hex,
        target: Hex,
        state: GameState,
        unit_ids: Iterable[str] | None = None,
    ) -> int | float:
        """
        Returns topology-aware distance between two hexes.

        Returns:
            int: The geometric distance if hexes are connected
            math.inf: If hexes are in disconnected components (cannot interact)

        Example:
            dist = topo.distance(attacker_hex, target_hex, state)
            if dist <= attack_range:
                # Can attack
        """
        if not self.are_connected(origin, target, state, unit_ids=unit_ids):
            return math.inf
        return origin.distance(target)

    def are_connected(
        self,
        origin: Hex,
        target: Hex,
        state: GameState,
        unit_ids: Iterable[str] | None = None,
    ) -> bool:
        """
        Check if two hexes can interact given active topology constraints.

        This is the core connectivity check. Under a plain split, two hexes are
        connected if:
        1. No topology constraints exist, OR
        2. They are in the same region, OR
        3. At least one is in the ZERO region (bridge)

        NOT symmetric. `origin` is the acting side, `target` the side being
        acted upon, and TOPOLOGY_ISOLATION treats them differently: side units
        cannot reach the caster, but the caster reaches everything. Pass the
        hexes in the direction of the interaction — swapping them can flip the
        answer.

        Returns:
            True if hexes can interact, False if blocked by topology
        """
        query_unit_ids = self._query_unit_ids(origin, target, state, unit_ids)

        for effect in state.active_effects:
            if effect.effect_type == EffectType.TOPOLOGY_SPLIT:
                if self._ignored_for_units(effect, state, query_unit_ids):
                    continue
                if not self._check_split(origin, target, effect):
                    return False
            elif effect.effect_type == EffectType.TOPOLOGY_ISOLATION:
                if self._ignored_for_units(effect, state, query_unit_ids):
                    continue
                if not self._check_isolation(origin, target, effect, state):
                    return False
        return True

    def are_adjacent(
        self, a: Hex, b: Hex, state: GameState, unit_ids: Iterable[str] | None = None
    ) -> bool:
        """
        Game-aware adjacency check: geometric adjacency + connectivity.

        Two hexes are adjacent for game purposes only if:
        1. They are geometrically adjacent (distance == 1), AND
        2. They are connected (not split by topology)

        Returns:
            True if hexes are adjacent and connected
        """
        if a.distance(b) != 1:
            return False
        return self.are_connected(a, b, state, unit_ids=unit_ids)

    def get_connected_neighbors(
        self, hex: Hex, state: GameState, unit_ids: Iterable[str] | None = None
    ) -> list[Hex]:
        """
        Returns geometric neighbors that are connected (not split off).

        Use this when you need to find adjacent hexes that a unit could
        potentially interact with (for auras, adjacency checks, etc.)

        Note: Does NOT check for obstacles or map boundaries.
        Use get_traversable_neighbors() for movement.
        """
        return [n for n in hex.neighbors() if self.are_connected(hex, n, state, unit_ids=unit_ids)]

    def get_connected_ring(
        self,
        center: Hex,
        radius: int,
        state: GameState,
        unit_ids: Iterable[str] | None = None,
    ) -> list[Hex]:
        """
        Returns hexes at exactly `radius` distance that are connected.

        This is the topology-aware version of Hex.ring(). Use this when
        checking for units at a specific range that must be able to interact
        with the center (e.g., minion defense modifiers).

        Args:
            center: The center hex
            radius: The ring radius (1 = adjacent, 2 = two away, etc.)
            state: Game state

        Returns:
            List of hexes at exactly `radius` distance that are connected
        """
        return [
            h
            for h in center.ring(radius)
            if self.are_connected(center, h, state, unit_ids=unit_ids)
        ]

    def get_traversable_neighbors(
        self,
        hex: Hex,
        state: GameState,
        end_hex: Hex | None = None,
        actor_id: str | None = None,
        pass_through_obstacles: bool = False,
        unit_ids: Iterable[str] | None = None,
        movement_origin: Hex | None = None,
        moved_ids: Iterable[str] | None = None,
    ) -> list[Hex]:
        """
        Returns neighbors that can be traversed during movement.

        Combines three checks:
        1. Topology: Must be connected (not split off)
        2. Map bounds: Must be on the game map
        3. Obstacles: Must not be blocked (unless it's the destination
           or pass_through_obstacles is True)
           - Includes STATIC_BARRIER effects if actor_id is provided

        Args:
            hex: The current position
            state: Game state
            end_hex: Optional destination (obstacles are allowed if it's the end)
            actor_id: Optional actor ID for context-aware obstacle checking
            pass_through_obstacles: If True, allow traversing through obstacles
                (but not landing on them — destination check is separate)

        Returns:
            List of hexes that can be moved to from the current position
        """
        result = []
        topology_unit_ids = unit_ids if unit_ids is not None else ([actor_id] if actor_id else None)
        for n in hex.neighbors():
            # ZERO can interact with either side, but cannot bridge an entire
            # movement across a split. Every traversed space must be visible
            # from the movement's starting space, including intermediate hexes.
            if movement_origin is not None and not self.are_connected(
                movement_origin, n, state, unit_ids=topology_unit_ids
            ):
                continue
            # Must be connected (topology check)
            if not self.are_connected(hex, n, state, unit_ids=topology_unit_ids):
                continue

            # Must be on the map
            if not state.board.is_on_map(n):
                continue

            # Skip obstacle check entirely if pass_through_obstacles is enabled
            if not pass_through_obstacles:
                # Check obstacles (unless it's the destination)
                # Use context-aware check if validator available
                is_obs = False
                if state.validator:
                    is_obs = state.validator.is_obstacle_for_actor(state, n, actor_id)
                else:
                    tile = state.board.get_tile(n)
                    is_obs = tile.is_obstacle if tile else True

                if is_obs:
                    if end_hex is not None and n == end_hex:
                        pass  # Allow
                    elif state.validator.is_passable_token(state, n, moved_ids):
                        pass  # Allow traversal through passable tokens
                    else:
                        continue

            result.append(n)
        return result

    def is_straight_line(
        self,
        origin: Hex,
        target: Hex,
        state: GameState,
        unit_ids: Iterable[str] | None = None,
    ) -> bool:
        """
        Check if two hexes form a straight line and are in the same reality.

        Two hexes are considered aligned if:
        1. They share at least one cube coordinate (q, r, or s), AND
        2. They are connected by topology (same reality)

        Args:
            origin: Starting hex
            target: Target hex
            state: Game state for topology check

        Returns:
            True if the hexes are aligned in a straight line and connected
        """
        if not origin.is_straight_line(target):
            return False
        return self.are_connected(origin, target, state, unit_ids=unit_ids)

    def hex_in_scope(
        self,
        origin: Hex,
        target: Hex,
        scope_shape: Shape,
        scope_range: int,
        state: GameState,
        direction: int | None = None,
        unit_ids: Iterable[str] | None = None,
    ) -> bool:
        """
        Consolidated scope check for effects/auras.

        This replaces the duplicate _hex_in_scope() implementations in
        validation.py, stats.py, and steps.py.

        Args:
            origin: The origin hex of the effect
            target: The hex being checked
            scope_shape: The shape of the effect (POINT, RADIUS, etc.)
            scope_range: The range of the effect
            state: Game state
            direction: Direction index for LINE shapes (0-5)

        Returns:
            True if target is within scope of origin, respecting topology
        """
        if scope_shape == Shape.GLOBAL:
            # "Global" means "everywhere connected to source"
            # This is the key change: Global no longer means entire map
            return self.are_connected(origin, target, state, unit_ids=unit_ids)

        if scope_shape == Shape.POINT:
            return origin == target

        if scope_shape == Shape.ADJACENT:
            return self.are_adjacent(origin, target, state, unit_ids=unit_ids)

        if scope_shape == Shape.RADIUS:
            dist = self.distance(origin, target, state, unit_ids=unit_ids)
            return dist <= scope_range

        if scope_shape == Shape.LINE:
            if not self.is_straight_line(origin, target, state, unit_ids=unit_ids):
                return False
            dist = self.distance(origin, target, state, unit_ids=unit_ids)
            return dist <= scope_range

        if scope_shape == Shape.ZONE:
            # Zone checks are unaffected by topology
            # If they're in the same zone, they're in the same zone
            origin_zone = state.board.get_zone_for_hex(origin)
            target_zone = state.board.get_zone_for_hex(target)
            return origin_zone == target_zone and origin_zone is not None

        return False

    # -------------------------------------------------------------------------
    # Internal Helpers
    # -------------------------------------------------------------------------

    def _query_unit_ids(
        self,
        origin: Hex,
        target: Hex,
        state: GameState,
        unit_ids: Iterable[str] | None,
    ) -> tuple[str, ...]:
        ids: list[str] = [str(uid) for uid in unit_ids or [] if uid]
        for hex_pos in (origin, target):
            tile = state.board.get_tile(hex_pos)
            if tile and tile.occupant_id:
                ids.append(str(tile.occupant_id))
        return tuple(dict.fromkeys(ids))

    def _ignored_for_units(
        self,
        effect: ActiveEffect,
        state: GameState,
        unit_ids: Iterable[str],
    ) -> bool:
        if not unit_ids:
            return False

        from goa2.engine.rules import unit_ignores_effect_due_to_immunity

        # Immunity can itself depend on connectivity (an aura's reach, a line of
        # sight), which asks this question again for the same unit. Answer the
        # nested question with "the effect applies": the unit ignores the effect
        # only if its immunity holds with the effect in place.
        asking = _ignore_questions()
        for uid in unit_ids:
            question = (str(effect.id), str(uid))
            if question in asking:
                continue
            asking.add(question)
            try:
                if unit_ignores_effect_due_to_immunity(effect, uid, state):
                    return True
            finally:
                asking.discard(question)
        return False

    def _get_region(self, hex: Hex, effect: ActiveEffect) -> str:
        """
        Determines which region a hex belongs to based on the split axis.

        Returns:
            "NEGATIVE": axis coordinate < split_value
            "ZERO": axis coordinate == split_value (the bridge)
            "POSITIVE": axis coordinate > split_value
        """
        axis = effect.split_axis
        if not axis or axis not in ("q", "r", "s"):
            return "ZERO"

        value = getattr(hex, axis)
        split_value = effect.split_value

        if value < split_value:
            return "NEGATIVE"
        elif value > split_value:
            return "POSITIVE"
        else:
            return "ZERO"

    def _check_split(self, origin: Hex, target: Hex, effect: ActiveEffect) -> bool:
        """
        Tier 2 (Crack in Reality): NEGATIVE <-> POSITIVE blocked, ZERO is bridge.

        The split creates three regions:
        - NEGATIVE can interact with NEGATIVE and ZERO
        - POSITIVE can interact with POSITIVE and ZERO
        - ZERO can interact with everyone (it's the bridge)
        - NEGATIVE cannot interact with POSITIVE directly

        Returns:
            True if connected (can interact), False if blocked
        """
        origin_region = self._get_region(origin, effect)
        target_region = self._get_region(target, effect)

        # Block NEGATIVE <-> POSITIVE direct interaction
        if origin_region == "POSITIVE" and target_region == "NEGATIVE":
            return False
        return not (origin_region == "NEGATIVE" and target_region == "POSITIVE")

    def _check_isolation(
        self, origin: Hex, target: Hex, effect: ActiveEffect, state: GameState
    ) -> bool:
        """
        Tier 3 (Shift Reality): Same as split + the caster's hex only
        reachable from ZERO.

        This adds an additional rule: the caster's hex can only be
        interacted with from the ZERO region. Units on either side cannot
        target or reach the caster directly.

        The restriction is strictly one-way. The caster is not affected by his
        own ability: for his movement, targeting, placement and radius queries
        the split does not exist at all, so an interaction *originating* from
        the caster's hex is always connected.

        The isolation is bound to the UNIT, not the cast-time hex: the
        source's live board position takes precedence, with the stored
        ``isolated_hex`` as fallback when the source has no position
        (defeated / synthetic effects).

        Returns:
            True if connected (can interact), False if blocked
        """
        isolated = state.get_position(str(effect.source_id)) or effect.isolated_hex

        # The caster ignores his own reality shift entirely.
        if isolated and origin == isolated:
            return True

        # Everyone else is bound by the base split rules ...
        if not self._check_split(origin, target, effect):
            return False

        # ... and can only reach the caster from the ZERO region.
        if isolated and target == isolated:
            return self._get_region(origin, effect) == "ZERO"

        return True


# -----------------------------------------------------------------------------
# Singleton and Module-Level Convenience Functions
# -----------------------------------------------------------------------------

_topology_service: TopologyService | None = None


def get_topology_service() -> TopologyService:
    """
    Get the global TopologyService instance.

    The service is stateless, so a singleton is fine.
    """
    global _topology_service
    if _topology_service is None:
        _topology_service = TopologyService()
    return _topology_service


# Convenience functions for common operations
# These allow `from goa2.engine.topology import topology_distance` usage


def topology_distance(
    origin: Hex,
    target: Hex,
    state: GameState,
    unit_ids: Iterable[str] | None = None,
) -> int | float:
    """Module-level convenience for TopologyService.distance()."""
    return get_topology_service().distance(origin, target, state, unit_ids=unit_ids)


def are_connected(
    origin: Hex,
    target: Hex,
    state: GameState,
    unit_ids: Iterable[str] | None = None,
) -> bool:
    """Module-level convenience for TopologyService.are_connected()."""
    return get_topology_service().are_connected(origin, target, state, unit_ids=unit_ids)


def are_adjacent(a: Hex, b: Hex, state: GameState, unit_ids: Iterable[str] | None = None) -> bool:
    """Module-level convenience for TopologyService.are_adjacent()."""
    return get_topology_service().are_adjacent(a, b, state, unit_ids=unit_ids)


def get_connected_neighbors(
    hex: Hex, state: GameState, unit_ids: Iterable[str] | None = None
) -> list[Hex]:
    """Module-level convenience for TopologyService.get_connected_neighbors()."""
    return get_topology_service().get_connected_neighbors(hex, state, unit_ids=unit_ids)


def get_traversable_neighbors(
    hex: Hex,
    state: GameState,
    end_hex: Hex | None = None,
    actor_id: str | None = None,
    pass_through_obstacles: bool = False,
    unit_ids: Iterable[str] | None = None,
) -> list[Hex]:
    """Module-level convenience for TopologyService.get_traversable_neighbors()."""
    return get_topology_service().get_traversable_neighbors(
        hex, state, end_hex, actor_id, pass_through_obstacles, unit_ids=unit_ids
    )


def get_connected_ring(
    center: Hex,
    radius: int,
    state: GameState,
    unit_ids: Iterable[str] | None = None,
) -> list[Hex]:
    """Module-level convenience for TopologyService.get_connected_ring()."""
    return get_topology_service().get_connected_ring(center, radius, state, unit_ids=unit_ids)


def is_straight_line(
    origin: Hex,
    target: Hex,
    state: GameState,
    unit_ids: Iterable[str] | None = None,
) -> bool:
    """Module-level convenience for TopologyService.is_straight_line()."""
    return get_topology_service().is_straight_line(origin, target, state, unit_ids=unit_ids)


def hex_in_scope(
    origin: Hex,
    target: Hex,
    scope_shape: Shape,
    scope_range: int,
    state: GameState,
    direction: int | None = None,
    unit_ids: Iterable[str] | None = None,
) -> bool:
    """Module-level convenience for TopologyService.hex_in_scope()."""
    return get_topology_service().hex_in_scope(
        origin, target, scope_shape, scope_range, state, direction, unit_ids=unit_ids
    )
