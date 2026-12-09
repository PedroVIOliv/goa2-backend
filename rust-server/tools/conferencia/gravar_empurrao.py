"""Records the multi-lane wave push scenarios (`CheckLanePushStep._resolve_multi_lane`).

In a random game the throne case (a lane one step from the base), the tie on the
last wave or two pushes at the same time almost never happen. Here Python plays round 1 normally and, at the
entry of the end of the round (the same as `start_end_phase`, before the resume point's snapshot),
sets up the lanes in a chosen way: each one's battle zone, how many waves are left and which
team was left without minions. Then it lets the reference engine resolve the end of the round (minion
battle, push, spawn, level-up) and one more round, and records like the other
games (`trace_games.py`, with `--views`).

The file carries `scenario` in the head of each game. The test (`tests/trace.rs`) skips the replay
from the start of those games (the scenario changes the state in the middle, without a decision) and only checks the
stretches from the snapshots: the staged end of the round → the next point, with the whole state, the
requests, the events and the views.

Usage (from the repo root, with the reference's Python; `regravar_fixtures.py` calls it):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/gravar_empurrao.py \\
      --out tests/fixtures/traces/empurrao-faixas.jsonl
  gzip -9 -n -f tests/fixtures/traces/empurrao-faixas.jsonl
"""

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import trace_games as tg  # noqa: E402  (next to this file)

# `lane`: (position of the battle zone in the lane, where -1 is the blue base, waves, team left without
# minions in the zone). Position 1 is the red beach (one step from the red throne), -2 the blue one.
# Each scenario talks about both lanes; the one not cited stays as it was (middle zone, 7 waves).
SCENARIOS = {
    "dois-empurroes": {1: (2, 7, "RED"), 2: (2, 7, "BLUE")},
    "um-empurrao": {1: (2, 7, "RED")},
    "trono-vermelho": {1: (1, 7, "RED")},
    "trono-azul": {2: (-2, 7, "BLUE")},
    "tronos-opostos": {1: (1, 7, "RED"), 2: (-2, 7, "BLUE")},
    "tronos-do-mesmo-time": {1: (1, 7, "RED"), 2: (1, 7, "RED")},
    "ultima-onda-decide": {1: (2, 1, "RED")},
    "ultima-onda-empata": {1: (2, 1, "RED"), 2: (-2, 7, None)},
    "ultima-onda-empata-com-heroi-no-nascimento": {1: (2, 1, "RED"), 2: (-2, 7, None),
                                                    "hero_on_spawn": 1},
    "onda-zerada-decide": {1: (2, 3, "RED"), 2: (2, 0, None)},
    "onda-zerada-empata": {1: (2, 3, "RED"), 2: (-2, 0, None)},
    "duas-ultimas-ondas": {1: (2, 1, "RED"), 2: (2, 7, "BLUE")},
    "dois-empurroes-com-heroi-no-nascimento": {1: (2, 7, "RED"), 2: (2, 7, "BLUE"),
                                                "hero_on_spawn": 2},
}


def arrange(state, spec):
    """Puts the lanes as the scenario asks."""
    from goa2.domain.models import TeamColor
    from goa2.engine.steps.combat import _respawn_minions_at_spawn_points, _wipe_minions_in_zone

    for lane_no, (idx, waves, loser) in ((k, v) for k, v in spec.items() if k != "hero_on_spawn"):
        lane_id = f"lane_{lane_no}"
        lane = state.board.lanes[lane_id]
        zone_id = lane[idx]
        _wipe_minions_in_zone(state, state.battle_zones[lane_id])
        state.battle_zones[lane_id] = zone_id
        _respawn_minions_at_spawn_points(state, lane_id, zone_id)
        state.wave_counters[lane_id] = waves
        if loser:
            team = TeamColor[loser]
            zone = state.board.zones[zone_id]
            for minion in state.teams[team].minions:
                if state.unit_locations.get(minion.id) in zone.hexes:
                    state.remove_unit(minion.id)
    lane_no = spec.get("hero_on_spawn")
    if lane_no:
        # A hero standing on a minion spawn point of the battle zone: the spawn point is blocked
        # and the minion becomes a pending displacement (`ResolveDisplacementStep`).
        zone = state.board.zones[state.battle_zones[f"lane_{lane_no}"]]
        spawn = next(sp for sp in zone.spawn_points if sp.is_minion_spawn)
        tile = state.board.get_tile(spawn.location)
        if tile and tile.occupant_id:
            state.remove_unit(tile.occupant_id)
        hero = next(h for t in state.teams.values() for h in t.heroes if h.team == spawn.team)
        state.move_unit(hero.id, spawn.location)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    import goa2.engine.phases as phases
    import goa2

    ref = goa2.__file__.rsplit("/src/", 1)[0]
    live = tg.install_hooks()
    installed = phases.start_end_phase
    current = {}

    def start_end_phase(state):
        # Only in round 1 and only once per game: the point's snapshot already comes out with the scenario.
        if state is live.get("state") and current.get("spec") and state.round == 1:
            arrange(state, current.pop("spec"))
        installed(state)

    phases.start_end_phase = start_end_phase
    maps = [("magma_and_ice", ["Arien"], ["Brogan"]),
            ("across_the_river", ["Arien", "Wuk"], ["Brogan", "Tali"])]
    with open(a.out, "w") as f:
        for map_name, red, blue in maps:
            for seed, (name, spec) in enumerate(SCENARIOS.items(), 1):
                current["spec"] = spec
                views = tg.Views(0, full=False)
                record, result = tg.play(live, ref, map_name, red, blue, "LONG", seed, "random",
                                         2, None, views)
                record["game"]["scenario"] = name
                f.write(json.dumps(record, separators=(",", ":")) + "\n")
                print(f"{map_name} {name}: {result.reason} {result.winner} r{result.rounds} "
                      f"{len(record['decisions'])} decisions", flush=True)


if __name__ == "__main__":
    main()
