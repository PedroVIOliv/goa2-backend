"""Grava as respostas das partidas da régua, para o Rust refazer os mesmos lances.

O jogador é o mesmo `RandomAgent(seed)` de `python_random_games.py`: este script só o
embrulha e anota cada resposta, sem tocar no sorteio. Por isso a partida gravada da
semente N é a mesma partida que a régua do Python mede. A prova: depois de gravar, o script
roda o próprio `python_random_games.main()` e compara, semente a semente, rodadas, passos do
driver, vencedor e o resumo final do estado com os da gravação.

Cada linha do arquivo é uma partida:
  {"seed", "rounds", "steps", "winner", "reason", "final", "decisions": [...]}
onde `final` é o resumo do estado no fim (o `digest` de `tools/conferencia/trace_games.py`)
e `decisions` tem uma entrada por decisão, na ordem:
  ["P", herói, carta ou null, tamanho da mão]   planejamento
  [tipo do pedido, número de opções, resposta]  pedido (a resposta é o `selection_value`)

Uso (da raiz deste repo, nas cpus livres):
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
    """O que a comparação com a régua confere em cada partida."""
    return [r.rounds, r.steps, r.winner, digest(state)]


class RecordingAgent:
    """`RandomAgent` com as respostas anotadas; o sorteio é o dele, sem mudança."""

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
            print(f"semente {seed}: {r.reason} {r.winner} r{r.rounds} {r.steps} passos "
                  f"{len(log)} decisões")
    print(f"total: {rounds} rodadas, {steps} passos do driver, {decisions} decisões")

    # A régua do Python, sem mudança, com `continue_game` espiado para ver cada partida.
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
        sys.exit(f"partidas diferentes das da régua: sementes {diff}")
    print(f"as {len(seen)} partidas gravadas são as da régua (rodadas, passos, vencedor e "
          "resumo final iguais)")


if __name__ == "__main__":
    main()
