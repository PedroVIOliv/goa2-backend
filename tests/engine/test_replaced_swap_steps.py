"""Saved games may hold the swap steps that SwapCardStep replaced."""

import pytest
from pydantic import TypeAdapter

from goa2.engine.step_types import AnyStep
from goa2.engine.steps import SwapCardStep


@pytest.mark.parametrize(
    ("saved", "expected"),
    [
        (
            {
                "type": "swap_with_deck_card",
                "hero_id": "hero_takahide",
                "hero_key": None,
                "outgoing_card_id": "float",
                "outgoing_card_key": None,
                "incoming_card_key": "deck_swap_card",
                "facedown_if_from_discard_or_resolved": True,
            },
            {
                "hero_id": "hero_takahide",
                "source_id": "float",
                "target_card_key": "deck_swap_card",
                "cancel_effects": True,
                "facedown_if_from_discard_or_resolved": True,
            },
        ),
        (
            {
                "type": "swap_resolved_cards",
                "hero_id": None,
                "hero_key": "victim",
                "card_a_key": "a",
                "card_b_key": "b",
                "active_if_key": "b",
            },
            {
                "context_hero_id_key": "victim",
                "source_card_key": "a",
                "target_card_key": "b",
                "cancel_effects": False,
                "active_if_key": "b",
            },
        ),
        (
            {
                "type": "swap_item_card",
                "hero_key": "ab_hero",
                "item_card_key": "ab_item_card",
                "target_card_key": "ab_item_target",
                "by_vote": False,
            },
            {
                "context_hero_id_key": "ab_hero",
                "source_card_key": "ab_item_card",
                "target_card_key": "ab_item_target",
                "cancel_effects": False,
                "by_vote": False,
            },
        ),
    ],
)
def test_a_replaced_swap_step_loads_as_swap_card(saved, expected):
    adapter = TypeAdapter(AnyStep)

    step = adapter.validate_python({**saved, "step_id": "s1"})

    assert step == SwapCardStep(step_id="s1", **expected)
    assert adapter.validate_python(adapter.dump_python(step, mode="json")) == step
