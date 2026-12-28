"""all_random and single_draft: heroes are dealt to players, not drafted by captains."""

import random

import pytest

from goa2.domain.models import TeamColor
from goa2.draft import service
from goa2.draft.errors import HeroUnavailableError, InvalidDraftPhaseError
from goa2.draft.models import DraftStatus

ROSTER = [f"Hero{i:02d}" for i in range(32)]


def _start(mode: str, heroes: list[str] = ROSTER):
    """A 2v3 lobby plus one unassigned player (p6), started in `mode`."""
    st = service.create_draft("d1", "forgotten_island", "LONG", mode, "Alice", now=0.0)
    for name in ("Bob", "Carol", "Dave", "Eve", "Zed"):
        service.join(st, name)
    for i, player in enumerate(st.players[:5]):
        service.set_team(st, player.id, TeamColor.RED if i < 2 else TeamColor.BLUE)
    service.start_draft(st, heroes, random.Random(0))
    return st


def test_all_random_deals_one_distinct_hero_per_seated_player():
    st = _start("all_random")
    dealt = [p.claimed_hero for p in st.players[:5]]
    assert all(dealt) and len(set(dealt)) == 5
    assert st.players[5].claimed_hero is None
    assert service.is_ready_to_create_game(st)


def test_single_draft_deals_three_distinct_heroes_per_seated_player():
    st = _start("single_draft")
    assert st.status is DraftStatus.DRAFTING
    assert set(st.offers) == {"p1", "p2", "p3", "p4", "p5"}
    dealt = [h for hand in st.offers.values() for h in hand]
    assert len(dealt) == len(set(dealt)) == 15


def test_single_draft_picks_come_from_your_own_hand_and_may_change():
    st = _start("single_draft")
    with pytest.raises(HeroUnavailableError):
        service.apply_action(st, "p1", st.offers["p2"][0])
    with pytest.raises(HeroUnavailableError):  # unassigned players were dealt nothing
        service.apply_action(st, "p6", st.offers["p1"][0])

    service.apply_action(st, "p1", st.offers["p1"][0])
    service.apply_action(st, "p1", st.offers["p1"][2])
    assert st.players[0].claimed_hero == st.offers["p1"][2]
    assert not service.is_ready_to_create_game(st)

    for pid in ("p2", "p3", "p4", "p5"):
        service.apply_action(st, pid, st.offers[pid][0])
    assert service.is_ready_to_create_game(st)
    red, blue = service.team_hero_lists(st)
    assert len(red) == 2 and len(blue) == 3


@pytest.mark.parametrize(("mode", "needed"), [("all_random", 5), ("single_draft", 15)])
def test_start_rejects_a_roster_too_small_to_deal(mode, needed):
    with pytest.raises(InvalidDraftPhaseError, match=f"needs {needed}"):
        _start(mode, ROSTER[: needed - 1])
    assert _start(mode, ROSTER[:needed]).status is not DraftStatus.LOBBY
