"""Régua de velocidade, lado Python: partidas aleatórias por segundo num núcleo.

O jogador aleatório é o da referência (src/automata/agents/random_agent.py), sem gravação.

Uso (da raiz deste repo; núcleo físico livre, com a cpu gêmea 13 vazia):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src taskset -c 5 $REF/.venv/bin/python \
      tools/regua/python_random_games.py --red Arien --blue Brogan --seeds 1-20
"""

import argparse
import time

from automata.agents.random_agent import RandomAgent
from automata.harness.game_runner import continue_game
from automata.runtime.effects import register_all_effects
from goa2.engine.setup import GameSetup


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--red", required=True)
    ap.add_argument("--blue", required=True)
    ap.add_argument("--map", default="forgotten_island")
    ap.add_argument("--game-type", default="LONG")
    ap.add_argument("--seeds", default="1-20")
    a = ap.parse_args()
    import goa2
    ref = goa2.__file__.rsplit("/src/", 1)[0]
    register_all_effects()
    lo, _, hi = a.seeds.partition("-")
    games = rounds = steps = 0
    total = 0.0
    for seed in range(int(lo), int(hi or lo) + 1):
        state = GameSetup.create_game(map_path=f"{ref}/src/goa2/data/maps/{a.map}.json",
                                      red_heroes=a.red.split(","), blue_heroes=a.blue.split(","),
                                      game_type=a.game_type, seed=seed)
        agent = RandomAgent(seed)
        agents = {str(h.id): agent for t in state.teams.values() for h in t.heroes}
        t0 = time.perf_counter()
        r = continue_game(state, agents)
        total += time.perf_counter() - t0
        games += 1
        rounds += r.rounds
        steps += r.steps
    print(f"{games} partidas em {total:.2f} s: {games / total:.3f} partidas/s, "
          f"{rounds / total:.1f} rodadas/s, {steps / total:.0f} passos do driver/s")


if __name__ == "__main__":
    main()
