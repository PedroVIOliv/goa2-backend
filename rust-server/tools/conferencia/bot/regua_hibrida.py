"""Python's benchmark for the production hybrid search (B9): decisions per second with the network.

The same as `regua_busca.py` (the same three B0 games, the same sampled planning positions,
one in `PASSO`, at most `TETO` per game), but with the production leaf of the hybrid
generator (`native_generation._hybrid_agent`): the rule of thumb plays to the next stable boundary and
the network (h3-b, CPU, one thread) gives the score. Only the search is timed. The search is the 9-simulation one with
`skip_settled_roots`, as in the generator.

Besides the time per decision, it splits the leaves' time into three parts (what section 3.7 of the document
calls rule of thumb, translation and network): the whole `HybridLeaf.evaluate`, the translation
(`encode_stable_value` and `collate_stable_values`) and the network (`forward_stable_value`). The rest,
`evaluate` minus the three, is the leaf's rule of thumb (the game up to the stable boundary).

  taskset -c 6 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/regua_hibrida.py \\
      --out regua-hibrida.json [--passadas 2] [--jogos name,name]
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
from regua_busca import JOGOS, PASSO, SEMENTE_DA_BUSCA, TETO, Contador

SIMULACOES = (9,)


def runtime_da_partida(vermelho, azul, mapa):
    """The `Gen1SharedEncoderRuntime` of `native_generation._artifact_runtime`, for these heroes."""
    from automata.models.shared_encoder.gen1_runtime import Gen1SharedEncoderRuntime
    from automata.training.native_gen1 import (
        current_gen1_runtime_requirements,
        load_current_gen1_parent_artifact,
    )

    carregado = load_current_gen1_parent_artifact(
        comum.MODELO, expected_model_digest=comum.digest_do_modelo()
    )
    requisitos = current_gen1_runtime_requirements(
        heroes=(*vermelho, *azul), map_id=mapa, game_type=rb.TIPO
    )
    return Gen1SharedEncoderRuntime(
        model=carregado.model,
        decision_schema=carregado.decision_schema,
        stable_value_schema=carregado.stable_value_schema,
        requirements=requisitos,
        supported_heroes=carregado.manifest.supported_heroes,
        supported_maps=carregado.manifest.supported_maps,
        supported_game_types=carregado.manifest.supported_game_types,
        device="cpu",
    )


def agente(iteracoes: int, runtime):
    """The `ISMCTSAgent` of `native_generation._hybrid_agent`, without the recorder on top."""
    from automata.agents.heuristic_agent import HeuristicAgent
    from automata.agents.ismcts_agent import ISMCTSAgent
    from automata.search.config import PROD_EVIDENCE_Z
    from automata.search.continuation import AgentContinuationPolicy
    from automata.search.contracts import LeafMode
    from automata.search.heuristic import HeuristicPrior
    from automata.search.ismcts.engine import EVIDENCE_MIN_VISITS
    from automata.search.ismcts.strategy import ISMCTSStrategy
    from automata.search.learned import HybridLeaf

    base = comum.config_de_producao("regua-hibrida", rb.RODADAS, hybrid=True, iterations=iteracoes).search_config
    config = replace(base, seed=SEMENTE_DA_BUSCA, leaf_mode=LeafMode.BOUNDED_CONTINUATION, cutoff_limit=2)
    policy = HeuristicAgent(7, live_hints=True)
    prior = HeuristicPrior(policy)
    continuation = AgentContinuationPolicy(policy)
    leaf = HybridLeaf(runtime, HeuristicAgent(7, live_hints=True))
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


class Folhas:
    """Times the leaves: the whole `HybridLeaf.evaluate` and, inside it, the translation
    (`encode_stable_value` plus `collate_stable_values`) and the network (`forward_stable_value`)."""

    def __init__(self):
        from automata.models.shared_encoder import gen1_runtime
        from automata.search import learned

        self.n = 0
        self.evaluate = 0.0
        self.encode = 0.0
        self.collate = 0.0
        self.forward = 0.0
        self._embrulha(learned.HybridLeaf, "evaluate", "evaluate", conta=True)
        self._embrulha(learned, "encode_stable_value", "encode")
        self._embrulha(gen1_runtime, "collate_stable_values", "collate")
        self._forward_patched = False

    def _embrulha(self, alvo, nome, campo, conta=False):
        original = getattr(alvo, nome)

        def embrulho(*a, **k):
            t0 = time.perf_counter()
            try:
                return original(*a, **k)
            finally:
                setattr(self, campo, getattr(self, campo) + time.perf_counter() - t0)
                if conta:
                    self.n += 1

        setattr(alvo, nome, embrulho)

    def patch_model(self, model):
        if not self._forward_patched:
            self._embrulha(type(model), "forward_stable_value", "forward")
            self._forward_patched = True

    def zera(self):
        self.n, self.evaluate, self.encode, self.collate, self.forward = 0, 0.0, 0.0, 0.0, 0.0


class Cronometro:
    """The `decision_observer`: at each sampled position, runs the search and times it."""

    def __init__(self, ag, contador, folhas):
        self.ag, self.contador, self.folhas = ag, contador, folhas
        self.visto = 0
        self.tomadas = 0
        self.linha = {"decisions": 0, "searched": 0, "sims": 0, "seconds": 0.0, "seconds_searched": 0.0,
                      "leaves": 0, "leaf_seconds": 0.0, "encode_seconds": 0.0, "collate_seconds": 0.0,
                      "forward_seconds": 0.0}

    def record_decision(self, state, decision):
        if decision.kind.name != "PLANNING":
            return
        indice, self.visto = self.visto, self.visto + 1
        if indice % PASSO or self.tomadas >= TETO:
            return
        self.tomadas += 1
        hero = state.get_hero(decision.hero_id)
        antes = comum.crc(__import__("trace_games").digest(state))
        sims0 = self.contador.n
        self.folhas.zera()
        t0 = time.perf_counter()
        self.ag.choose_planning(state, hero)
        dt = time.perf_counter() - t0
        if comum.crc(__import__("trace_games").digest(state)) != antes:
            raise RuntimeError("the search changed the game state")
        l = self.linha
        sims = self.contador.n - sims0
        l["decisions"] += 1
        l["seconds"] += dt
        if sims:
            l["searched"] += 1
            l["sims"] += sims
            l["seconds_searched"] += dt
            l["leaves"] += self.folhas.n
            l["leaf_seconds"] += self.folhas.evaluate
            l["encode_seconds"] += self.folhas.encode
            l["collate_seconds"] += self.folhas.collate
            l["forward_seconds"] += self.folhas.forward

    def record_outcome(self, **kw):
        pass


def passada(jogos, contador, folhas) -> dict:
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
        runtime = runtime_da_partida(tuple(vermelho), tuple(azul), mapa)
        folhas.patch_model(runtime.model)
        caminho = Path(ng.__file__).resolve().parents[2] / "goa2" / "data" / "maps" / f"{mapa}.json"
        mesa = f"{len(vermelho)}v{len(azul)}"
        por_mesa[mesa] = {"game": nome, "by_iterations": {}}
        for n in SIMULACOES:
            cron = Cronometro(agente(n, runtime), contador, folhas)
            run_game(list(vermelho), list(azul), jogadores, map_path=str(caminho), game_type=rb.TIPO,
                     seed=semente, max_rounds=rb.RODADAS, decision_observer=cron)
            por_mesa[mesa]["positions"] = cron.tomadas
            por_mesa[mesa]["by_iterations"][n] = cron.linha
        print(json.dumps({mesa: por_mesa[mesa]}), flush=True)
    return por_mesa


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--passadas", type=int, default=2)
    ap.add_argument("--jogos", help="comma-separated names (default: the 3)")
    args = ap.parse_args()

    import torch

    from automata.runtime.effects import register_all_effects

    torch.set_num_threads(1)
    register_all_effects()
    ref = comum.referencia()
    escolhidos = set(args.jogos.split(",")) if args.jogos else set(JOGOS)
    jogos = [j for j in rb.JOGOS if j[0] in escolhidos]
    contador = Contador()
    folhas = Folhas()
    resultados = []
    for _ in range(args.passadas):
        resultados.append(passada(jogos, contador, folhas))
    args.out.write_text(json.dumps({
        "ref": ref, "machine": platform.machine(), "cpu_affinity": sorted(os.sched_getaffinity(0)),
        "step": PASSO, "cap": TETO, "passes": resultados,
    }, indent=1))


if __name__ == "__main__":
    main()
