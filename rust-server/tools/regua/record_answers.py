"""Records the answers of the benchmark's games, for Rust to redo the same moves.

The player is the same `RandomAgent(seed)` as in `python_random_games.py`: this script only
wraps it and notes each answer, without touching the draw. That is why the recorded game of
seed N is the same game the Python benchmark measures. The proof: after recording, the script
runs `python_random_games.main()` itself and compares, seed by seed, rounds, driver
steps, winner and the final state summary with those of the recording.

Each line of the file is a game:
  {"seed", "rounds", "steps", "winner", "reason", "final", "decisions": [...]}
where `final` is the state summary at the end (the `digest` of `tools/conferencia/trace_games.py`)
and `decisions` has one entry per decision, in order:
  ["P", hero, card or null, hand size]   planning
  [request type, number of options, answer]  request (the answer is the `selection_value`)

Usage (from the root of this repo, on the free cpus):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src taskset -c 4-7,12-15 nice -n 19 $REF/.venv/bin/python \
      tools/regua/record_answers.py --red Arien --blue Brogan --seeds 1-20 \
      --out tests/fixtures/regua/arien-brogan.jsonl
  gzip -f tests/fixtures/regua/arien-brogan.jsonl
"""

import argparse
import json
import sys
from pathlib import Path

from automata.agents.random_agent import RandomAgent
from automata.harness.game_runner import continue_game
from automata.runtime.effects import register_all_effects
from goa2.engine.setup import GameSetup

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "conferencia"))
from trace_games import digest  # noqa: E402


def fingerprint(state, r):
    """What the comparison with the benchmark checks in each game."""
    return [r.rounds, r.steps, r.winner, digest(state)]


class RecordingAgent:
    """`RandomAgent` with the answers noted; the draw is its own, unchanged."""

    def __init__(self, seed, log):
        self.agent = RandomAgent(seed)
        self.log = log

    def choose_planning(self, state, hero):
        hand = len(hero.hand)
        decision = self.agent.choose_planning(state, hero)
        card = None if decision.card is None else str(decision.card.id)
        self.log.append(["P", str(hero.id), card, hand])
        return decision

    def choose_input(self, state, request, **kw):
        answer = self.agent.choose_input(state, request, **kw)
        self.log.append([request.request_type.value, len(request.options), answer])
        return answer


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--red", required=True)
    ap.add_argument("--blue", required=True)
    ap.add_argument("--map", default="forgotten_island")
    ap.add_argument("--game-type", default="LONG")
    ap.add_argument("--seeds", default="1-20")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    import goa2
    ref = goa2.__file__.rsplit("/src/", 1)[0]
    register_all_effects()
    lo, _, hi = a.seeds.partition("-")
    rounds = steps = decisions = 0
    recorded = []
    with open(a.out, "w") as f:
        for seed in range(int(lo), int(hi or lo) + 1):
            state = GameSetup.create_game(map_path=f"{ref}/src/goa2/data/maps/{a.map}.json",
                                          red_heroes=a.red.split(","),
                                          blue_heroes=a.blue.split(","),
                                          game_type=a.game_type, seed=seed)
            log = []
            agent = RecordingAgent(seed, log)
            agents = {str(h.id): agent for t in state.teams.values() for h in t.heroes}
            r = continue_game(state, agents)
            f.write(json.dumps({"seed": seed, "map": a.map, "red": a.red.split(","),
                                "blue": a.blue.split(","), "game_type": a.game_type,
                                "rounds": r.rounds, "steps": r.steps, "winner": r.winner,
                                "reason": r.reason, "final": digest(state), "decisions": log},
                               separators=(",", ":")) + "\n")
            recorded.append(fingerprint(state, r))
            rounds += r.rounds
            steps += r.steps
            decisions += len(log)
            print(f"seed {seed}: {r.reason} {r.winner} r{r.rounds} {r.steps} steps "
                  f"{len(log)} decisions")
    print(f"total: {rounds} rounds, {steps} driver steps, {decisions} decisions")

    # The Python benchmark, unchanged, with `continue_game` spied on to see each game.
    import python_random_games as regua
    seen = []

    def spy(state, agents):
        r = original(state, agents)
        seen.append(fingerprint(state, r))
        return r

    original, regua.continue_game = regua.continue_game, spy
    sys.argv = ["python_random_games.py", "--red", a.red, "--blue", a.blue, "--map", a.map,
                "--game-type", a.game_type, "--seeds", a.seeds]
    regua.main()
    diff = [s for s, (x, y) in enumerate(zip(recorded, seen), int(lo)) if x != y]
    if diff or len(recorded) != len(seen):
        sys.exit(f"games different from the benchmark's: seeds {diff}")
    print(f"the {len(seen)} recorded games are the benchmark's (rounds, steps, winner and "
          "final summary equal)")


if __name__ == "__main__":
    main()
