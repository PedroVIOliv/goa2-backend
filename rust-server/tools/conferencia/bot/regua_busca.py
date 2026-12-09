"""Python's benchmark for the search (B8): simulations of 2 rounds per second and milliseconds per decision.

Plays again, through the rule-of-thumb path, three B0 games (`gravar_regra_de_bolso.py`: 1v1, 2v2 and
3v3) and, at sampled planning positions (one in `PASSO`, at most `TETO` per game),
times **only** the production search (`ISMCTSAgent.choose_planning` with the material score, the rule of
thumb playing for everyone, 2-round continuation, the lock and `skip_settled_roots` as in the generator) with 9,
16 and 32 simulations. The rest of the game stays out of the timing. Rust measures the same positions in
`cargo test --release -p goa2-bot --test search search_ruler -- --ignored --nocapture`.

With no hook at all (no counting of draw words): the time is that of today's generator. Only the simulations
are counted, by a one-line wrapper on `engine._simulate`.

  taskset -c 6 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/regua_busca.py \\
      --out regua-busca.json [--passadas 2] [--jogos name,name]
"""

import argparse
import json
import os
import platform
import time
from dataclasses import replace
from pathlib import Path

import comum

comum.exigir_ambiente()

import gravar_regra_de_bolso as rb

# The games (one per table) and the position sample; Rust uses the same constants.
JOGOS = (
    "h-1v1-arien-brogan",
    "h-2v2-min-emmitt-dodger-mortimer",
    "h-3v3-razzle-min-gydion-nebkher-tali-emmitt",
)
SIMULACOES = (9, 16, 32)
PASSO = 2  # one planning decision in PASSO (those with an index that is a multiple of PASSO)
TETO = 12  # at most TETO positions per game
SEMENTE_DA_BUSCA = 20260909


def agente(iteracoes: int):
    """The `ISMCTSAgent` of the hybrid generator with the material score (the construction of
    `gravar_busca.agente_de_material`, without the recorder on top)."""
    from automata.agents.heuristic_agent import HeuristicAgent
    from automata.agents.ismcts_agent import ISMCTSAgent
    from automata.search.config import PROD_EVIDENCE_Z
    from automata.search.continuation import AgentContinuationPolicy
    from automata.search.contracts import LeafMode
    from automata.search.heuristic import HeuristicLeafEvaluator, HeuristicPrior
    from automata.search.ismcts.engine import EVIDENCE_MIN_VISITS
    from automata.search.ismcts.strategy import ISMCTSStrategy

    base = comum.config_de_producao("regua-busca", rb.RODADAS, hybrid=True, iterations=iteracoes).search_config
    config = replace(base, seed=SEMENTE_DA_BUSCA, leaf_mode=LeafMode.BOUNDED_CONTINUATION, cutoff_limit=2)
    policy = HeuristicAgent(7, live_hints=True)
    prior = HeuristicPrior(policy)
    continuation = AgentContinuationPolicy(policy)
    leaf = HeuristicLeafEvaluator()
    strategy = ISMCTSStrategy(
        environment_policy=policy,
        config=config,
        prior=prior,
        leaf_evaluator=leaf,
        continuation_policy=continuation,
        evidence_z=PROD_EVIDENCE_Z,
        skip_settled_roots=config.iterations < 2 * EVIDENCE_MIN_VISITS,
    )
    return ISMCTSAgent(
        config,
        environment_policy=policy,
        continuation_policy=continuation,
        leaf_evaluator=leaf,
        prior=prior,
        strategy=strategy,
        decision_policy=HeuristicAgent(7, live_hints=True, try_upgrades=True),
    )


class Contador:
    """How many simulations the search ran (`engine._simulate` is called once per simulation)."""

    def __init__(self):
        from automata.search.ismcts import engine

        self.n = 0
        original = engine._simulate

        def simulate(*args, **kwargs):
            self.n += 1
            return original(*args, **kwargs)

        engine._simulate = simulate


class Cronometro:
    """The `decision_observer`: at each sampled position, runs the search of each size and times it."""

    def __init__(self, agentes, contador):
        self.agentes, self.contador = agentes, contador
        self.visto = 0  # planning decisions seen
        self.tomadas = 0
        self.linhas = {n: {"decisions": 0, "searched": 0, "sims": 0, "seconds": 0.0, "seconds_searched": 0.0}
                       for n in self.agentes}

    def record_decision(self, state, decision):
        if decision.kind.name != "PLANNING":
            return
        indice, self.visto = self.visto, self.visto + 1
        if indice % PASSO or self.tomadas >= TETO:
            return
        self.tomadas += 1
        hero = state.get_hero(decision.hero_id)
        for n, ag in self.agentes.items():
            antes = comum.crc(__import__("trace_games").digest(state))
            sims0 = self.contador.n
            t0 = time.perf_counter()
            ag.choose_planning(state, hero)
            dt = time.perf_counter() - t0
            if comum.crc(__import__("trace_games").digest(state)) != antes:
                raise RuntimeError("the search changed the game state")
            l = self.linhas[n]
            sims = self.contador.n - sims0
            l["decisions"] += 1
            l["seconds"] += dt
            if sims:
                l["searched"] += 1
                l["sims"] += sims
                l["seconds_searched"] += dt

    def record_outcome(self, **kw):
        pass


def passada(jogos, agentes, contador) -> dict:
    from automata.agents.heuristic_agent import HeuristicAgent
    from automata.harness.game_runner import run_game
    from automata.training import native_generation as ng

    por_mesa = {}
    for jogo in jogos:
        nome, semente, vermelho, azul, mapa, _ = jogo
        comum.limpar_caches_da_regra_de_bolso()
        heroes = [*ng._hero_ids(tuple(vermelho)), *ng._hero_ids(tuple(azul))]
        jogadores = {h: HeuristicAgent(seed=semente * 16 + i, live_hints=True, try_upgrades=True)
                     for i, h in enumerate(heroes)}
        caminho = Path(ng.__file__).resolve().parents[2] / "goa2" / "data" / "maps" / f"{mapa}.json"
        cron = Cronometro(agentes, contador)
        run_game(list(vermelho), list(azul), jogadores, map_path=str(caminho), game_type=rb.TIPO,
                 seed=semente, max_rounds=rb.RODADAS, decision_observer=cron)
        mesa = f"{len(vermelho)}v{len(azul)}"
        por_mesa[mesa] = {"game": nome, "positions": cron.tomadas, "by_iterations": cron.linhas}
        print(json.dumps({mesa: por_mesa[mesa]}), flush=True)
    return por_mesa


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--passadas", type=int, default=2)
    ap.add_argument("--jogos", help="comma-separated names (default: the 3)")
    args = ap.parse_args()

    ref = comum.referencia()
    escolhidos = set(args.jogos.split(",")) if args.jogos else set(JOGOS)
    jogos = [j for j in rb.JOGOS if j[0] in escolhidos]
    contador = Contador()
    agentes = {n: agente(n) for n in SIMULACOES}
    resultados = []
    for p in range(args.passadas):
        resultados.append(passada(jogos, agentes, contador))
    args.out.write_text(json.dumps({
        "ref": ref, "machine": platform.machine(), "cpu_affinity": sorted(os.sched_getaffinity(0)),
        "step": PASSO, "cap": TETO, "passes": resultados,
    }, indent=1))


if __name__ == "__main__":
    main()
