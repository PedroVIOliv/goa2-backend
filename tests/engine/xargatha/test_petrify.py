"""
Tests for Xargatha's Petrify effect (Stone Gaze, Petrifying Stare, Turn into Statues).

Card text: "Next turn: Enemy heroes in radius count as both heroes and terrain,
and cannot perform movement actions. (If you move, the radius 'moves' with you.)"
"""

import pytest

# Register the effects
import goa2.scripts.silverarrow_effects
import goa2.scripts.swift_effects
import goa2.scripts.xargatha_effects  # noqa: F401
from goa2.data.heroes.registry import HeroRegistry
from goa2.domain.board import Board, Zone
from goa2.domain.hex import Hex
from goa2.domain.models import (
    ActionType,
    Card,
    CardColor,
    CardTier,
    Hero,
    Team,
    TeamColor,
)
from goa2.domain.models.effect import (
    ActiveEffect,
    AffectsFilter,
    DurationType,
    EffectScope,
    EffectType,
    Shape,
)
from goa2.domain.rules_version import CARD_TEXT_FAST_TRAVEL
from goa2.domain.state import GameState
from goa2.domain.tile import Tile
from goa2.engine.effects import CardEffectRegistry
from goa2.engine.filters import TerrainFilter
from goa2.engine.handler import process_stack, push_steps
from goa2.engine.stats import compute_card_stats
from goa2.engine.steps import FastTravelSequenceStep, ResolveCardStep


def make_stone_gaze_card():
    return Card(
        id="stone_gaze",
        name="Stone Gaze",
        tier=CardTier.I,
        color=CardColor.BLUE,
        initiative=8,
        primary_action=ActionType.SKILL,
        primary_action_value=None,
        is_ranged=False,
        radius_value=2,
        effect_id="stone_gaze",
        effect_text="Next turn: Enemy heroes in radius 2 count as both heroes and terrain, and cannot perform movement actions.",
        is_facedown=False,
    )


def make_petrifying_stare_card():
    return Card(
        id="petrifying_stare",
        name="Petrifying Stare",
        tier=CardTier.II,
        color=CardColor.BLUE,
        initiative=8,
        primary_action=ActionType.SKILL,
        primary_action_value=None,
        is_ranged=False,
        radius_value=3,
        effect_id="petrifying_stare",
        effect_text="Next turn: Enemy heroes in radius 3 count as both heroes and terrain, and cannot perform movement actions.",
        is_facedown=False,
    )


def make_turn_into_statues_card():
    return Card(
        id="turn_into_statues",
        name="Turn into Statues",
        tier=CardTier.III,
        color=CardColor.BLUE,
        initiative=8,
        primary_action=ActionType.SKILL,
        primary_action_value=None,
        is_ranged=False,
        radius_value=4,
        effect_id="turn_into_statues",
        effect_text="Next turn: Enemy heroes in radius 4 count as both heroes and terrain, and cannot perform movement actions.",
        is_facedown=False,
    )


def make_movement_card():
    return Card(
        id="movement_card",
        name="Movement Card",
        tier=CardTier.I,
        color=CardColor.RED,
        initiative=5,
        primary_action=ActionType.MOVEMENT,
        primary_action_value=3,
        secondary_actions={},
        effect_id="movement_card",
        effect_text="Move.",
        is_facedown=False,
    )


def _make_petrify_state() -> GameState:
    """
    Board setup:
       - Red hero at (0, 0, 0)
       - Blue hero at (0, 2, -2) - distance 2 from Red (in Stone Gaze radius)
       - Another Red hero at (0, 5, -5) - distance 5 from Red (out of Stone Gaze radius 2)
    """
    board = Board()
    for q in range(-5, 6):
        for r in range(-5, 6):
            s = -q - r
            if abs(s) <= 5:
                h = Hex(q=q, r=r, s=s)
                board.tiles[h] = Tile(hex=h)

    xargatha = Hero(id="hero_xargatha", name="Xargatha", team=TeamColor.BLUE, deck=[])
    xargatha.hand.append(make_stone_gaze_card())

    enemy_hero_1 = Hero(id="hero_enemy_1", name="Enemy Hero 1", team=TeamColor.RED, deck=[])

    enemy_hero_2 = Hero(id="hero_enemy_2", name="Enemy Hero 2", team=TeamColor.RED, deck=[])

    state = GameState(
        board=board,
        teams={
            TeamColor.RED: Team(
                color=TeamColor.RED, heroes=[enemy_hero_1, enemy_hero_2], minions=[]
            ),
            TeamColor.BLUE: Team(color=TeamColor.BLUE, heroes=[xargatha], minions=[]),
        },
        turn=1,
        round=1,
    )

    state.place_entity("hero_xargatha", Hex(q=0, r=0, s=0))
    state.place_entity("hero_enemy_1", Hex(q=0, r=2, s=-2))
    state.place_entity("hero_enemy_2", Hex(q=0, r=5, s=-5))

    state.current_actor_id = "hero_xargatha"

    return state


def _make_fast_travel_available_for_enemy_1(state: GameState) -> None:
    state.board.zones = {
        "enemy_safe_zone": Zone(
            id="enemy_safe_zone",
            hexes={Hex(q=0, r=2, s=-2), Hex(q=1, r=2, s=-3)},
        )
    }
    state.board.populate_tiles_from_zones()


def _action_option_ids(state: GameState, hero_id: str) -> set[str]:
    push_steps(state, [ResolveCardStep(hero_id=hero_id)])
    request = process_stack(state).input_request
    assert request is not None
    return {option["id"] for option in request["options"]}


def test_is_terrain_hex_basic():
    """Test that is_terrain_hex correctly identifies static terrain."""
    state = _make_petrify_state()

    # Empty hex on board should not be terrain
    empty_hex = Hex(q=1, r=-1, s=0)
    assert empty_hex in state.board.tiles
    assert not state.validator.is_terrain_hex(state, empty_hex)


def test_is_terrain_hex_with_petrify():
    """Test that is_terrain_hex returns True for petrified enemy hero in scope."""
    state = _make_petrify_state()

    effect = ActiveEffect(
        id="petrify_1",
        source_id="hero_xargatha",
        effect_type=EffectType.PETRIFY,
        scope=EffectScope(
            shape=Shape.RADIUS,
            range=2,
            origin_id="hero_xargatha",
            affects=AffectsFilter.ENEMY_HEROES,
        ),
        restrictions=[ActionType.MOVEMENT],
        duration=DurationType.NEXT_TURN,
        created_at_turn=1,
        created_at_round=1,
        is_active=True,
    )
    state.active_effects.append(effect)
    state.turn = 2  # Activate NEXT_TURN effect

    # Enemy hero at distance 2 (in radius) should be terrain
    assert state.validator.is_terrain_hex(state, Hex(q=0, r=2, s=-2))


def test_is_terrain_hex_out_of_scope():
    """Test that is_terrain_hex returns False for hero outside radius."""
    state = _make_petrify_state()

    effect = ActiveEffect(
        id="petrify_1",
        source_id="hero_xargatha",
        effect_type=EffectType.PETRIFY,
        scope=EffectScope(
            shape=Shape.RADIUS,
            range=2,
            origin_id="hero_xargatha",
            affects=AffectsFilter.ENEMY_HEROES,
        ),
        restrictions=[ActionType.MOVEMENT],
        duration=DurationType.NEXT_TURN,
        created_at_turn=1,
        created_at_round=1,
        is_active=True,
    )
    state.active_effects.append(effect)
    state.turn = 2  # Activate NEXT_TURN effect

    # Enemy hero at distance 5 (out of radius 2) should NOT be terrain
    assert not state.validator.is_terrain_hex(state, Hex(q=0, r=5, s=-5))


def test_terrain_filter_respects_petrify():
    """Test that TerrainFilter correctly identifies petrified hexes as terrain."""
    state = _make_petrify_state()

    effect = ActiveEffect(
        id="petrify_1",
        source_id="hero_xargatha",
        effect_type=EffectType.PETRIFY,
        scope=EffectScope(
            shape=Shape.RADIUS,
            range=2,
            origin_id="hero_xargatha",
            affects=AffectsFilter.ENEMY_HEROES,
        ),
        restrictions=[ActionType.MOVEMENT],
        duration=DurationType.NEXT_TURN,
        created_at_turn=1,
        created_at_round=1,
        is_active=True,
    )
    state.active_effects.append(effect)
    state.turn = 2  # Activate NEXT_TURN effect

    filter = TerrainFilter(is_terrain=True)

    # Hex with petrified enemy hero should match terrain filter
    assert filter.apply(Hex(q=0, r=2, s=-2), state, {})

    # Hex with hero outside radius should NOT match
    assert not filter.apply(Hex(q=0, r=5, s=-5), state, {})

    # Empty hex should NOT match
    empty_hex = Hex(q=1, r=-1, s=0)
    assert not filter.apply(empty_hex, state, {})


def test_movement_prevention():
    """Test that petrified hero cannot perform MOVEMENT action."""
    state = _make_petrify_state()

    effect = ActiveEffect(
        id="petrify_1",
        source_id="hero_xargatha",
        effect_type=EffectType.PETRIFY,
        scope=EffectScope(
            shape=Shape.RADIUS,
            range=2,
            origin_id="hero_xargatha",
            affects=AffectsFilter.ENEMY_HEROES,
        ),
        restrictions=[ActionType.MOVEMENT],
        duration=DurationType.NEXT_TURN,
        created_at_turn=1,
        created_at_round=1,
        is_active=True,
    )
    state.active_effects.append(effect)
    state.turn = 2  # Activate NEXT_TURN effect

    result = state.validator.can_perform_action(state, "hero_enemy_1", ActionType.MOVEMENT)
    assert not result.allowed
    assert "action" in result.reason.lower()


def test_fast_travel_prevention():
    """Test that petrified hero cannot perform FAST_TRAVEL action."""
    state = _make_petrify_state()

    effect = ActiveEffect(
        id="petrify_1",
        source_id="hero_xargatha",
        effect_type=EffectType.PETRIFY,
        scope=EffectScope(
            shape=Shape.RADIUS,
            range=2,
            origin_id="hero_xargatha",
            affects=AffectsFilter.ENEMY_HEROES,
        ),
        restrictions=[ActionType.MOVEMENT],
        duration=DurationType.NEXT_TURN,
        created_at_turn=1,
        created_at_round=1,
        is_active=True,
    )
    state.active_effects.append(effect)
    state.turn = 2  # Activate NEXT_TURN effect

    result = state.validator.can_perform_action(state, "hero_enemy_1", ActionType.FAST_TRAVEL)
    assert not result.allowed
    assert "action" in result.reason.lower()


@pytest.mark.parametrize("rules_version", [CARD_TEXT_FAST_TRAVEL, CARD_TEXT_FAST_TRAVEL - 1])
def test_stone_gaze_removes_movement_and_fast_travel_action_choices(rules_version):
    """Stone Gaze blocks both movement-like card actions once active."""
    baseline = _make_petrify_state()
    _make_fast_travel_available_for_enemy_1(baseline)
    baseline.get_hero("hero_enemy_1").current_turn_card = make_movement_card()
    baseline.current_actor_id = "hero_enemy_1"

    baseline_options = _action_option_ids(baseline, "hero_enemy_1")
    assert ActionType.MOVEMENT.name in baseline_options
    assert ActionType.FAST_TRAVEL.name in baseline_options

    state = _make_petrify_state()
    state.rules_version = rules_version
    _make_fast_travel_available_for_enemy_1(state)
    state.current_actor_id = "hero_xargatha"
    xargatha = state.get_hero("hero_xargatha")
    stone_gaze = make_stone_gaze_card()

    stats = compute_card_stats(state, xargatha.id, stone_gaze)
    effect = CardEffectRegistry.get("stone_gaze")
    push_steps(state, effect.build_steps(state, xargatha, stone_gaze, stats))
    assert process_stack(state).input_request is None

    petrify = state.active_effects[-1]
    assert petrify.restrictions == [ActionType.MOVEMENT]

    state.turn = 2
    state.get_hero("hero_enemy_1").current_turn_card = make_movement_card()
    state.current_actor_id = "hero_enemy_1"

    options = _action_option_ids(state, "hero_enemy_1")
    assert ActionType.MOVEMENT.name not in options
    assert ActionType.FAST_TRAVEL.name not in options
    assert ActionType.HOLD.name in options


@pytest.mark.parametrize("rules_version", [CARD_TEXT_FAST_TRAVEL, CARD_TEXT_FAST_TRAVEL - 1])
def test_stone_gaze_blocks_prefilled_fast_travel_sequence(rules_version):
    """A preselected FastTravelSequenceStep cannot bypass Stone Gaze."""
    state = _make_petrify_state()
    state.rules_version = rules_version
    _make_fast_travel_available_for_enemy_1(state)
    start_hex = Hex(q=0, r=2, s=-2)
    destination_hex = Hex(q=1, r=2, s=-3)

    effect = ActiveEffect(
        id="petrify_1",
        source_id="hero_xargatha",
        effect_type=EffectType.PETRIFY,
        scope=EffectScope(
            shape=Shape.RADIUS,
            range=2,
            origin_id="hero_xargatha",
            affects=AffectsFilter.ENEMY_HEROES,
        ),
        restrictions=[ActionType.MOVEMENT],
        duration=DurationType.NEXT_TURN,
        created_at_turn=1,
        created_at_round=1,
        is_active=True,
    )
    state.active_effects.append(effect)
    state.turn = 2
    state.current_actor_id = "hero_enemy_1"
    state.execution_context["target_hex"] = destination_hex

    push_steps(state, [FastTravelSequenceStep(unit_id="hero_enemy_1")])
    assert process_stack(state).input_request is None
    assert state.entity_locations["hero_enemy_1"] == start_hex


# =============================================================================
# Fast travel granted by a card's text is not a movement action (issue #94)
# =============================================================================


def _card_text_travel(state: GameState, hero_name: str, card_id: str) -> FastTravelSequenceStep:
    """The fast travel step the real card builds for hero_enemy_1."""
    card = next(c for c in HeroRegistry.get(hero_name).deck if c.id == card_id)
    hero = state.get_hero("hero_enemy_1")
    steps = CardEffectRegistry.get(card_id).get_steps(state, hero, card)
    steps += [inner for step in steps for inner in getattr(step, "finishing_steps", [])]
    return next(step for step in steps if isinstance(step, FastTravelSequenceStep))


def _petrified_traveller(rules_version: int) -> GameState:
    """hero_enemy_1 under the real Stone Gaze, next to a second safe zone."""
    state = _make_petrify_state()
    here = {Hex(q=0, r=2, s=-2), Hex(q=1, r=2, s=-3)}
    there = {Hex(q=2, r=2, s=-4), Hex(q=3, r=2, s=-5)}
    state.board.zones = {
        "here": Zone(id="here", hexes=here, neighbors=["there"]),
        "there": Zone(id="there", hexes=there, neighbors=["here"]),
    }
    state.board.populate_tiles_from_zones()
    state.rules_version = rules_version

    xargatha = state.get_hero("hero_xargatha")
    stone_gaze = make_stone_gaze_card()
    stats = compute_card_stats(state, xargatha.id, stone_gaze)
    push_steps(
        state,
        CardEffectRegistry.get("stone_gaze").build_steps(state, xargatha, stone_gaze, stats),
    )
    assert process_stack(state).input_request is None
    state.turn = 2
    state.current_actor_id = "hero_enemy_1"
    return state


CARD_TEXT_TRAVELS = [
    ("Silverarrow", "trailblazer"),
    ("Silverarrow", "shoot_and_scoot"),
    ("Swift", "mobile_scout"),
]


@pytest.mark.effect_flow
@pytest.mark.parametrize(("hero_name", "card_id"), CARD_TEXT_TRAVELS)
@pytest.mark.parametrize(
    ("rules_version", "travels"),
    [(CARD_TEXT_FAST_TRAVEL, True), (CARD_TEXT_FAST_TRAVEL - 1, False)],
)
def test_petrified_hero_may_fast_travel_by_card_text(hero_name, card_id, rules_version, travels):
    destination = Hex(q=2, r=2, s=-4)
    state = _petrified_traveller(rules_version)
    push_steps(state, [_card_text_travel(state, hero_name, card_id)])

    request = process_stack(state).input_request

    assert (request is not None) is travels
    if travels:
        state.execution_stack[-1].pending_input = {"selection": destination.model_dump()}
        assert process_stack(state).input_request is None
        assert state.entity_locations["hero_enemy_1"] == destination


@pytest.mark.effect_flow
@pytest.mark.parametrize(("hero_name", "card_id"), CARD_TEXT_TRAVELS)
def test_a_ban_that_names_fast_travel_still_stops_card_text(hero_name, card_id):
    """E.g. Grasping Roots: "cannot fast travel, or move more than 1 space"."""
    state = _petrified_traveller(CARD_TEXT_FAST_TRAVEL)
    state.active_effects[-1].restrictions = [ActionType.FAST_TRAVEL]
    push_steps(state, [_card_text_travel(state, hero_name, card_id)])

    assert process_stack(state).input_request is None
    assert state.entity_locations["hero_enemy_1"] == Hex(q=0, r=2, s=-2)


def test_next_turn_timing():
    """Test that effect is not active on creation turn, but active next turn."""
    state = _make_petrify_state()

    effect = ActiveEffect(
        id="petrify_1",
        source_id="hero_xargatha",
        effect_type=EffectType.PETRIFY,
        scope=EffectScope(
            shape=Shape.RADIUS,
            range=2,
            origin_id="hero_xargatha",
            affects=AffectsFilter.ENEMY_HEROES,
        ),
        restrictions=[ActionType.MOVEMENT],
        duration=DurationType.NEXT_TURN,
        created_at_turn=1,
        created_at_round=1,
        is_active=True,
    )
    state.active_effects.append(effect)

    # On creation turn (turn=1), effect should NOT be active yet
    assert not state.validator.is_terrain_hex(state, Hex(q=0, r=2, s=-2))

    # Next turn (turn=2, same round), effect should be active
    state.turn = 2
    assert state.validator.is_terrain_hex(state, Hex(q=0, r=2, s=-2))


def test_turn_into_statues_integration():
    """Test full Turn into Statues effect via CreateEffectStep."""
    state = _make_petrify_state()
    state.current_actor_id = "hero_xargatha"

    xargatha = state.get_hero("hero_xargatha")
    card = make_turn_into_statues_card()

    stats = compute_card_stats(state, xargatha.id, card)
    effect = CardEffectRegistry.get("turn_into_statues")
    steps = effect.build_steps(state, xargatha, card, stats)
    push_steps(state, steps)
    _ = process_stack(state).input_request

    # Effect should be created but not active yet (NEXT_TURN timing)
    assert len(state.active_effects) == 1
    effect = state.active_effects[0]
    assert effect.effect_type == EffectType.PETRIFY
    assert effect.duration == DurationType.NEXT_TURN

    # Should NOT be terrain yet (same turn)
    assert not state.validator.is_terrain_hex(state, Hex(q=0, r=2, s=-2))

    # Next turn, should be active
    state.turn = 2
    assert state.validator.is_terrain_hex(state, Hex(q=0, r=2, s=-2))
    # Enemy at distance 5 is outside radius 4, should NOT be terrain
    assert not state.validator.is_terrain_hex(state, Hex(q=0, r=5, s=-5))


def test_stone_gaze_moves_with_caster():
    """Test that Stone Gaze radius follows Xargatha when she moves."""
    state = _make_petrify_state()

    effect = ActiveEffect(
        id="petrify_1",
        source_id="hero_xargatha",
        effect_type=EffectType.PETRIFY,
        scope=EffectScope(
            shape=Shape.RADIUS,
            range=2,
            origin_id="hero_xargatha",
            affects=AffectsFilter.ENEMY_HEROES,
        ),
        restrictions=[ActionType.MOVEMENT],
        duration=DurationType.NEXT_TURN,
        created_at_turn=1,
        created_at_round=1,
        is_active=True,
    )
    state.active_effects.append(effect)
    state.turn = 2

    # Enemy hero at distance 2 should be terrain
    assert state.validator.is_terrain_hex(state, Hex(q=0, r=2, s=-2))

    # Move Xargatha closer to enemy_hero_2
    state.entity_locations["hero_xargatha"] = Hex(q=0, r=3, s=-3)

    # Now enemy_hero_2 should be in range (distance 1 from new position)
    assert state.validator.is_terrain_hex(state, Hex(q=0, r=5, s=-5))


def test_friendly_hero_not_petrified():
    """Test that friendly heroes are not affected by PETRIFY."""
    state = _make_petrify_state()

    # Add a friendly hero to Blue team
    friendly_hero = Hero(
        id="hero_friendly",
        name="Friendly Hero",
        team=TeamColor.BLUE,
        deck=[],
    )
    state.teams[TeamColor.BLUE].heroes.append(friendly_hero)
    state.entity_locations["hero_friendly"] = Hex(q=0, r=1, s=-1)

    effect = ActiveEffect(
        id="petrify_1",
        source_id="hero_xargatha",
        effect_type=EffectType.PETRIFY,
        scope=EffectScope(
            shape=Shape.RADIUS,
            range=2,
            origin_id="hero_xargatha",
            affects=AffectsFilter.ENEMY_HEROES,
        ),
        restrictions=[ActionType.MOVEMENT],
        duration=DurationType.NEXT_TURN,
        created_at_turn=1,
        created_at_round=1,
        is_active=True,
    )
    state.active_effects.append(effect)
    state.turn = 2

    # Friendly hero should NOT be terrain
    assert not state.validator.is_terrain_hex(state, Hex(q=0, r=1, s=-1))

    # Enemy hero in range should be terrain
    assert state.validator.is_terrain_hex(state, Hex(q=0, r=2, s=-2))
