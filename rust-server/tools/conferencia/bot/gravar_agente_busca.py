"""Records games of the server's `ismcts` (`agent_for_spec`) for the B11a check.

B8 checked the search with the generator's configuration (`_hybrid_agent`). The server builds another
agent: `ISMCTSAgent` with `ISMCTSStrategy`, three rules of thumb (`HeuristicAgent(seed,
live_hints=True)` for the environment, the root's prior with `exact_cards=True` and the `decision_policy` with
`try_upgrades=True`), the material leaf, the lock with z = 3 and **without** `skip_settled_roots`. Here the
agent is built **by the server's factory** (`goa2.server.bot_factory.agent_for_spec`, without
editing anything) and plays the game through `run_game` with **a single agent for all the heroes** (Rust
checks with a single `SearchBot`); the list of moves (`moves`, the `meta.json` format) comes out through the
same `_HeuristicChoiceRecorder` as the generator's. The search is by simulations only: the decision deadline is
absurd (1,000,000 s), because Python returns what it has already simulated when the deadline passes and, on a
loaded machine, the result would depend on the clock (the server refuses more than 15 s, but the factory does not
check, and `SearchSettings.model_construct` passes the deadline without validation). The games with 1 worker are the
`ISMCTSStrategy` (one search per decision); those with 2 are the `RootParallelStrategy`
(`GOA2_SEARCH_WORKERS=2`, Python's process reserve, with the sum of the workers in the order of
submission). The process reserve is born in the first game with more than one worker, and all
those with more than one use the same number.

Records `agente-busca.jsonl.gz`: one record per game (table, agent seed, simulations,
horizon, rounds and the moves). `bot/tests/search_bot.rs` plays the same game from the
seed and the list has to come out equal, move by move.

Usage (from the root of this repo):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  CUDA_VISIBLE_DEVICES="" PYTHONHASHSEED=0 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=$REF/src \\
      taskset -c 4-7,12-15 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/gravar_agente_busca.py \\
      --out <temporary folder> [--jogos name,name]
"""

import argparse
import gzip
import json
import os
import time
from pathlib import Path

import comum

comum.exigir_ambiente()

SEMENTE_BASE = 990000  # below 1,000,000 (the training range), far from the other recordings

FI = "forgotten_island"
# (name, world seed, red, blue, simulations, horizon, rounds, workers). The agent seed is the
# world's plus 500: the server uses `sha1(game_id) ^ index`, but what is checked is the search, which
# only sees the seed. 16 simulations let the lock act (8 visits per option); horizon 0 is the leaf
# right away (Python's `leaf_mode` "immediate" does the same without the "immediate edge", which does not come
# to Rust); the 2v2 has the two-card hero (Emmitt).
JOGOS = [
    ("s-1v1-arien-brogan-n9", SEMENTE_BASE + 1, ["Arien"], ["Brogan"], 9, 2, 2, 1),
    ("s-1v1-razzle-nebkher-n16", SEMENTE_BASE + 2, ["Razzle"], ["NebKher"], 16, 2, 1, 1),
    ("s-1v1-gydion-tali-h0-n9", SEMENTE_BASE + 3, ["Gydion"], ["Tali"], 9, 0, 2, 1),
    ("s-2v2-min-emmitt-dodger-mortimer-n9", SEMENTE_BASE + 4, ["Min", "Emmitt"], ["Dodger", "Mortimer"], 9, 2, 1, 1),
    # With 2 workers each one searches the request's simulations: the budget is per worker.
    ("s-1v1-arien-brogan-n9-w2", SEMENTE_BASE + 1, ["Arien"], ["Brogan"], 9, 2, 2, 2),
    ("s-1v1-razzle-nebkher-n16-w2", SEMENTE_BASE + 2, ["Razzle"], ["NebKher"], 16, 2, 1, 2),
]


class Recorder:
    """The `NpzGameRecorder` that the `_HeuristicChoiceRecorder` expects, with only what it uses (`add_meta`)."""

    def __init__(self):
        self.meta = {}

    def add_meta(self, **kw):
        self.meta.update(kw)

    def record_policy_probabilities(self, observation, probabilities):
        """The upgrade's policy row (the `.npz` does not matter here; the rehearsal scores stay in the
        move, as the fourth element)."""


def jogar(jogo):
    from goa2.server.bot_factory import agent_for_spec
    from goa2.server.bot_models import BotSpec, SearchSettings
    from automata.harness.game_runner import run_game
    from automata.training import native_generation as ng

    nome, semente, vermelho, azul, simulacoes, horizonte, rodadas, _ = jogo
    heroes = [*ng._hero_ids(tuple(vermelho)), *ng._hero_ids(tuple(azul))]
    spec = BotSpec(
        kind="ismcts",
        search=SearchSettings.model_construct(
            iterations=simulacoes, decision_timeout_seconds=1_000_000.0, horizon=horizonte
        ),
    )
    agente = agent_for_spec(spec, seed=semente + 500)
    agentes = {h: agente for h in heroes}
    caminho = Path(ng.__file__).resolve().parents[2] / "goa2" / "data" / "maps" / f"{FI}.json"
    rec = Recorder()
    inicio = time.perf_counter()
    resultado = run_game(
        list(vermelho), list(azul), agentes, map_path=str(caminho), game_type="LONG", seed=semente,
        max_rounds=rodadas, decision_observer=ng._HeuristicChoiceRecorder(rec, agentes, picks=False),
    )
    return resultado, rec.meta["moves"], time.perf_counter() - inicio


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True, help="temporary folder")
    ap.add_argument("--jogos", help="comma-separated names (default: all)")
    ap.add_argument("--arquivo", default="agente-busca.jsonl.gz")
    args = ap.parse_args()
    if os.environ.get("GOA2_SEARCH_WORKERS"):
        raise SystemExit("remove GOA2_SEARCH_WORKERS from the environment: the number comes from each game")

    ref = comum.referencia()
    escolhidos = set(args.jogos.split(",")) if args.jogos else None
    jogos = [j for j in JOGOS if escolhidos is None or j[0] in escolhidos]
    paralelo = False
    args.out.mkdir(parents=True, exist_ok=True)
    cabecalho = {"type": "header", "tool": "gravar_agente_busca.py", "ref": ref,
                 "agent": {"kind": "ismcts", "factory": "goa2.server.bot_factory.agent_for_spec",
                           "seed": "semente do mundo + 500", "one_agent_for_all_heroes": True}}
    with gzip.GzipFile(args.out / args.arquivo, "wb", compresslevel=9, mtime=0) as f:
        f.write((json.dumps(cabecalho, separators=(",", ":")) + "\n").encode())
        for jogo in jogos:
            nome, semente, vermelho, azul, simulacoes, horizonte, rodadas, trabalhadores = jogo
            os.environ["GOA2_SEARCH_WORKERS"] = str(trabalhadores)
            if trabalhadores > 1 and not paralelo:
                # Like the server on startup: the processes are born before the first decision (each one
                # takes seconds to import the engine, and that cannot eat into its deadline).
                from automata.search.ismcts.root_parallel import prewarm_search_pool

                prewarm_search_pool()
                paralelo = True
            resultado, moves, segundos = jogar(jogo)
            print(f"{nome}: {len(moves)} moves, {resultado.rounds} rounds, {resultado.reason}, "
                  f"{segundos:.1f} s", flush=True)
            registro = {
                "type": "game", "name": nome, "world_seed": semente, "map": FI, "game_type": "LONG",
                "red": vermelho, "blue": azul, "agent_seed": semente + 500, "iterations": simulacoes,
                "horizon": horizonte, "workers": trabalhadores, "max_rounds": rodadas, "reason": resultado.reason,
                "rounds": resultado.rounds, "turns": resultado.turns, "decisions": len(moves),
                "moves": moves,
            }
            f.write((json.dumps(registro, separators=(",", ":")) + "\n").encode())
    if paralelo:
        from automata.search.ismcts.root_parallel import shutdown_search_pool

        shutdown_search_pool()


if __name__ == "__main__":
    main()
