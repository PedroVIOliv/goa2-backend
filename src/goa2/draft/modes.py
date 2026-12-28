from __future__ import annotations

import random

from goa2.domain.models import TeamColor
from goa2.draft.errors import (
    HeroUnavailableError,
    InvalidDraftPhaseError,
    NotActingCaptainError,
)
from goa2.draft.models import DraftActionType, DraftPlayer, DraftState, DraftStatus, DraftStep


def _other(team: TeamColor) -> TeamColor:
    return TeamColor.BLUE if team is TeamColor.RED else TeamColor.RED


def available_heroes(state: DraftState) -> list[str]:
    taken = set(state.bans[TeamColor.RED]) | set(state.bans[TeamColor.BLUE])
    taken |= set(state.picks[TeamColor.RED]) | set(state.picks[TeamColor.BLUE])
    return [h for h in state.hero_pool if h not in taken]


class DraftMode:
    """A draft mode owns the DRAFTING phase: `start` enters it, `apply` advances it.

    The defaults run a captain draft over `hero_pool` and `build_sequence`; a mode
    whose players act for themselves overrides `start` and `apply` instead.
    """

    name: str
    description: str

    def hero_pool(
        self,
        all_heroes: list[str],
        *,
        red_size: int,
        blue_size: int,
        rng: random.Random,
    ) -> list[str]:
        return list(all_heroes)

    def build_sequence(
        self, red_size: int, blue_size: int, first_team: TeamColor
    ) -> list[DraftStep]:
        raise NotImplementedError

    def start(self, state: DraftState, all_heroes: list[str], rng: random.Random) -> None:
        """Leave LOBBY. Teams are validated and `red_size`/`blue_size` are set."""
        state.hero_pool = self.hero_pool(
            all_heroes, red_size=state.red_size, blue_size=state.blue_size, rng=rng
        )
        state.first_team = rng.choice([TeamColor.RED, TeamColor.BLUE])
        state.sequence = self.build_sequence(state.red_size, state.blue_size, state.first_team)
        # Every ban and pick consumes one hero; reject a start the pool can't fill.
        if len(state.hero_pool) < len(state.sequence):
            raise InvalidDraftPhaseError(
                f"Only {len(state.hero_pool)} heroes at ≤{state.max_hero_stars}★, "
                f"but this draft needs {len(state.sequence)} (bans + picks). "
                f"Raise the star cap or use fewer players/bans."
            )
        state.current_index = 0
        state.status = DraftStatus.DRAFTING

    def apply(self, state: DraftState, player: DraftPlayer, hero: str) -> None:
        """One DRAFTING action by `player`; sets CLAIMING once the draft is done."""
        step = state.sequence[state.current_index]
        if not (player.is_captain and player.team is step.team):
            raise NotActingCaptainError(
                f"Only team {step.team.value}'s captain may act on this step"
            )
        if hero not in available_heroes(state):
            raise HeroUnavailableError(f"Hero '{hero}' is not available")
        if step.action is DraftActionType.BAN:
            state.bans[step.team].append(hero)
        else:
            state.picks[step.team].append(hero)
        state.current_index += 1
        if state.current_index >= len(state.sequence):
            state.status = DraftStatus.CLAIMING


class SequentialBanPickMode(DraftMode):
    name = "sequential_ban_pick"
    description = "Ban pair before each pick pair; one captain drafts per team."

    def build_sequence(
        self, red_size: int, blue_size: int, first_team: TeamColor
    ) -> list[DraftStep]:
        second = _other(first_team)
        size = {TeamColor.RED: red_size, TeamColor.BLUE: blue_size}
        counts = {first_team: 0, second: 0}
        steps: list[DraftStep] = []

        for round_index in range(max(red_size, blue_size)):
            ban_order = (first_team, second) if round_index % 2 == 0 else (second, first_team)
            for team in ban_order:
                steps.append(DraftStep(index=len(steps), action=DraftActionType.BAN, team=team))

            pick_order = (first_team, second) if round_index == 0 else (second, first_team)
            for team in pick_order:
                if counts[team] >= size[team]:
                    continue
                steps.append(DraftStep(index=len(steps), action=DraftActionType.PICK, team=team))
                counts[team] += 1

        return steps


class SimpleDraftMode(DraftMode):
    name = "simple_draft"
    description = "No bans; snake picks starting with one pick for the first team."

    def build_sequence(
        self, red_size: int, blue_size: int, first_team: TeamColor
    ) -> list[DraftStep]:
        second = _other(first_team)
        size = {TeamColor.RED: red_size, TeamColor.BLUE: blue_size}
        counts = {first_team: 0, second: 0}
        steps: list[DraftStep] = []
        turn = first_team
        quota = 1

        while counts[first_team] < size[first_team] or counts[second] < size[second]:
            remaining = size[turn] - counts[turn]
            for _ in range(min(quota, remaining)):
                steps.append(DraftStep(index=len(steps), action=DraftActionType.PICK, team=turn))
                counts[turn] += 1
            turn = _other(turn)
            quota = 2

        return steps


_FIRST_SLOT = "A"  # the coin-flip winner

# One round per player: two bans, then two picks. Each entry is (ban order, pick
# order) in coin-flip-relative slots, and an n-vs-n draft uses the first n rounds.
# Hand-authored — the ban order alternates except in the last round, and the pick
# order does not track the ban order, so no formula states this more clearly.
_CHAOS_ROUNDS: list[tuple[str, str]] = [
    ("AB", "AB"),
    ("BA", "BA"),
    ("AB", "BA"),
    ("BA", "AB"),
    ("BA", "BA"),
]

CHAOS_MIN_TEAM_SIZE = 2
CHAOS_MAX_TEAM_SIZE = len(_CHAOS_ROUNDS)

# Every ban and pick consumes one hero (4n of them); the draft ends with four
# heroes that were never banned and never picked.
CHAOS_UNUSED_HEROES = 4


def _chaos_players_per_team(red_size: int, blue_size: int) -> int:
    if red_size != blue_size:
        raise InvalidDraftPhaseError(
            f"Chaos Draft requires equal teams; got {red_size} vs {blue_size}"
        )
    if not CHAOS_MIN_TEAM_SIZE <= red_size <= CHAOS_MAX_TEAM_SIZE:
        raise InvalidDraftPhaseError(
            f"Chaos Draft supports {CHAOS_MIN_TEAM_SIZE}v{CHAOS_MIN_TEAM_SIZE} through "
            f"{CHAOS_MAX_TEAM_SIZE}v{CHAOS_MAX_TEAM_SIZE}; got {red_size}v{blue_size}"
        )
    return red_size


class ChaosDraftMode(DraftMode):
    name = "chaos"
    description = "A random slice of the roster is the whole draft."

    def hero_pool(
        self,
        all_heroes: list[str],
        *,
        red_size: int,
        blue_size: int,
        rng: random.Random,
    ) -> list[str]:
        per_team = _chaos_players_per_team(red_size, blue_size)
        size = 4 * per_team + CHAOS_UNUSED_HEROES
        if len(all_heroes) < size:
            raise InvalidDraftPhaseError(
                f"Chaos Draft needs {size} heroes for {per_team}v{per_team}, "
                f"but only {len(all_heroes)} are available"
            )
        shuffled = list(all_heroes)
        rng.shuffle(shuffled)
        return shuffled[:size]

    def build_sequence(
        self, red_size: int, blue_size: int, first_team: TeamColor
    ) -> list[DraftStep]:
        per_team = _chaos_players_per_team(red_size, blue_size)
        second = _other(first_team)

        def team_for(slot: str) -> TeamColor:
            return first_team if slot == _FIRST_SLOT else second

        steps: list[DraftStep] = []
        for ban_order, pick_order in _CHAOS_ROUNDS[:per_team]:
            for action, order in (
                (DraftActionType.BAN, ban_order),
                (DraftActionType.PICK, pick_order),
            ):
                for slot in order:
                    steps.append(DraftStep(index=len(steps), action=action, team=team_for(slot)))
        return steps


def _deal(
    state: DraftState, all_heroes: list[str], rng: random.Random, per_player: int
) -> list[tuple[DraftPlayer, list[str]]]:
    """Deal `per_player` distinct heroes to every player on a team."""
    players = [p for p in state.players if p.team is not None]
    need = per_player * len(players)
    if len(all_heroes) < need:
        raise InvalidDraftPhaseError(
            f"Only {len(all_heroes)} heroes at ≤{state.max_hero_stars}★, but dealing "
            f"{per_player} to each of {len(players)} players needs {need}. Raise the star cap."
        )
    dealt = rng.sample(all_heroes, need)
    return [(p, dealt[i * per_player : (i + 1) * per_player]) for i, p in enumerate(players)]


class AllRandomMode(DraftMode):
    name = "all_random"
    description = "Every player is dealt one random hero and the game starts at once."

    def start(self, state: DraftState, all_heroes: list[str], rng: random.Random) -> None:
        for player, (hero,) in _deal(state, all_heroes, rng, 1):
            player.claimed_hero = hero
        state.status = DraftStatus.CLAIMING  # nothing left to choose


class SingleDraftMode(DraftMode):
    name = "single_draft"
    description = (
        "Every player is dealt 3 heroes in secret and picks one; "
        "picks are revealed when the game starts."
    )

    def start(self, state: DraftState, all_heroes: list[str], rng: random.Random) -> None:
        state.offers = {p.id: hand for p, hand in _deal(state, all_heroes, rng, 3)}
        state.status = DraftStatus.DRAFTING

    def apply(self, state: DraftState, player: DraftPlayer, hero: str) -> None:
        if hero not in state.offers.get(player.id, []):
            raise HeroUnavailableError(f"Hero '{hero}' was not dealt to you")
        player.claimed_hero = hero  # hidden from the others, so it may still change
        if all(p.claimed_hero for p in state.players if p.id in state.offers):
            state.status = DraftStatus.CLAIMING


DRAFT_MODES: dict[str, DraftMode] = {
    SequentialBanPickMode().name: SequentialBanPickMode(),
    SimpleDraftMode().name: SimpleDraftMode(),
    ChaosDraftMode().name: ChaosDraftMode(),
    AllRandomMode().name: AllRandomMode(),
    SingleDraftMode().name: SingleDraftMode(),
}


def get_mode(name: str) -> DraftMode:
    return DRAFT_MODES[name]
