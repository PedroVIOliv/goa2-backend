import pytest

from goa2.domain.models import ActionType, Card, CardColor, CardState, CardTier, Hero
from goa2.domain.types import HeroID


@pytest.fixture
def cards():
    return [
        Card(
            id=f"c{i}",
            name=f"Card {i}",
            tier=CardTier.I,
            color=CardColor.RED,
            initiative=10 + i,
            primary_action=ActionType.ATTACK,
            primary_action_value=2,
            effect_id=f"e{i}",
            effect_text="text",
        )
        for i in range(5)
    ]


@pytest.fixture
def hero(cards):
    # Set initial states to HAND for those we will put in hand
    for c in cards[:4]:
        c.state = CardState.HAND
        c.is_facedown = False

    h = Hero(
        id=HeroID("hero_1"),
        name="Test Hero",
        deck=cards,
        hand=[cards[0], cards[1], cards[2], cards[3]],
        discard_pile=[],
        played_cards=[],
    )
    # c2 will be discarded
    h.discard_card(cards[2], from_hand=True)
    # c3 will be current turn card (Unresolved)
    h.play_card(cards[3])
    return h


def test_swap_hand_and_unresolved(hero, cards):
    # c0 (Hand) vs c3 (Unresolved)
    card_hand = cards[0]
    card_unres = cards[3]

    hero.swap_cards(card_hand, card_unres)

    # Verify Locations
    assert card_unres in hero.hand
    assert hero.current_turn_card == card_hand

    # Verify State attributes
    assert card_hand.state == CardState.UNRESOLVED
    assert card_hand.is_facedown

    assert card_unres.state == CardState.HAND
    assert not card_unres.is_facedown


def test_swap_hand_and_resolved(hero, cards):
    # Setup: Resolve c3 first, then swap with c0
    hero.resolve_current_card()
    card_hand = cards[0]
    card_res = cards[3]

    assert card_res in hero.played_cards

    hero.swap_cards(card_hand, card_res)

    # Verify Locations
    assert card_res in hero.hand
    assert card_hand in hero.played_cards

    # Verify State attributes
    assert card_hand.state == CardState.RESOLVED
    assert card_res.state == CardState.HAND


def test_swap_unresolved_and_resolved(hero, cards):
    # Setup: c3 is Unresolved. Let's make c4 Resolved manually.
    card_unres = cards[3]
    card_res = cards[4]

    card_res.state = CardState.RESOLVED
    hero.played_cards.append(card_res)

    hero.swap_cards(card_unres, card_res)

    # Verify Locations
    assert hero.current_turn_card == card_res
    assert card_unres in hero.played_cards

    # Verify States
    assert card_res.state == CardState.UNRESOLVED
    assert card_unres.state == CardState.RESOLVED


def test_swap_hand_and_discard(hero, cards):
    card_hand = cards[0]
    card_disc = cards[2]

    hero.swap_cards(card_hand, card_disc)

    assert card_disc in hero.hand
    assert card_hand in hero.discard_pile

    assert card_disc.state == CardState.HAND
    assert card_hand.state == CardState.DISCARD
    assert not card_hand.is_facedown


def test_swap_within_same_list(hero, cards):
    # c0 and c1 are both in hand
    c0 = cards[0]
    c1 = cards[1]

    # Original order
    assert hero.hand == [c0, c1]

    hero.swap_cards(c0, c1)

    # Order should be swapped
    assert hero.hand == [c1, c0]


def test_swap_invalid_card(hero, cards):
    external_card = Card(
        id="ext",
        name="Ext",
        tier=CardTier.I,
        color=CardColor.RED,
        initiative=1,
        primary_action=ActionType.ATTACK,
        primary_action_value=2,
        effect_id="e",
        effect_text="t",
    )

    with pytest.raises(ValueError, match="not found"):
        hero.swap_cards(cards[0], external_card)


def _place_of(hero, card):
    places = {
        "hand": hero.hand,
        "discard": hero.discard_pile,
        "current": [hero.current_turn_card],
        "played": hero.played_cards,
    }
    return [(name, i) for name, held in places.items() for i, c in enumerate(held) if c is card]


@pytest.mark.parametrize("tucked", [CardState.DECK, CardState.ITEM])
@pytest.mark.parametrize(
    ("index", "place", "state"),
    [
        (1, ("hand", 1), CardState.HAND),
        (2, ("discard", 0), CardState.DISCARD),
        (3, ("current", 0), CardState.UNRESOLVED),
        (0, ("played", 1), CardState.RESOLVED),
    ],
)
def test_swap_with_a_deck_or_item_card(hero, cards, index, place, state, tucked):
    in_play, incoming = cards[index], cards[4]
    incoming.state = tucked
    if state == CardState.RESOLVED:
        hero.hand.remove(in_play)
        hero.played_cards = [None, in_play]
        in_play.state = CardState.RESOLVED
        in_play.played_this_round = True
    status = (in_play.is_facedown, in_play.played_this_round)
    assert _place_of(hero, in_play) == [place]

    hero.swap_cards(in_play, incoming)

    assert _place_of(hero, incoming) == [place]
    assert incoming.state == state
    assert (incoming.is_facedown, incoming.played_this_round) == status
    assert _place_of(hero, in_play) == []
    assert in_play.state == tucked
    assert (in_play.is_facedown, in_play.played_this_round) == (False, False)


def test_swap_refuses_a_card_missing_from_its_zone(hero, cards):
    hero.hand.remove(cards[0])  # still says HAND, but the hand does not hold it
    before = hero.model_dump()

    with pytest.raises(ValueError, match="not found"):
        hero.swap_cards(cards[0], cards[4])
    assert hero.model_dump() == before
