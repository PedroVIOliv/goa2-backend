"""A régua do Python para a busca (B8): simulações de 2 rodadas por segundo e milissegundos por decisão.

Joga de novo, pelo caminho da regra de bolso, três partidas do B0 (`gravar_regra_de_bolso.py`: 1v1, 2v2 e
3v3) e, em posições de planejamento amostradas (uma em `PASSO`, no máximo `TETO` por partida),
cronometra **só** a busca de produção (`ISMCTSAgent.choose_planning` com a nota de material, a regra de
bolso jogando por todos, continuação de 2 rodadas, a trava e `skip_settled_roots` como no gerador) com 9,
16 e 32 simulações. O resto da partida fica fora do tempo. O Rust mede as mesmas posições em
`cargo test --release -p goa2-bot --test search search_ruler -- --ignored --nocapture`.

Sem nenhum gancho (nada de contar palavras do sorteio): o tempo é o do gerador de hoje. Só as simulações
são contadas, por um embrulho de uma linha em `engine._simulate`.

  taskset -c 6 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/regua_busca.py \\
      --out regua-busca.json [--passadas 2] [--jogos nome,nome]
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

# As partidas (uma por mesa) e a amostra de posições; o Rust usa as mesmas constantes.
JOGOS = (
    "h-1v1-arien-brogan",
    "h-2v2-min-emmitt-dodger-mortimer",
    "h-3v3-razzle-min-gydion-nebkher-tali-emmitt",
)
SIMULACOES = (9, 16, 32)
PASSO = 2  # uma decisão de planejamento em PASSO (as de índice múltiplo de PASSO)
TETO = 12  # no máximo TETO posições por partida
SEMENTE_DA_BUSCA = 20260909


def agente(iteracoes: int):
    """O `ISMCTSAgent` do gerador hybrid com a nota de material (a construção de
    `gravar_busca.agente_de_material`, sem o gravador por cima)."""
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
    """Quantas simulações a busca rodou (`engine._simulate` é chamada uma vez por simulação)."""

    def __init__(self):
        from automata.search.ismcts import engine

        self.n = 0
        original = engine._simulate

        def simulate(*args, **kwargs):
            self.n += 1
            return original(*args, **kwargs)

        engine._simulate = simulate


class Cronometro:
    """O `decision_observer`: em cada posição amostrada, roda a busca de cada tamanho e cronometra."""

    def __init__(self, agentes, contador):
        self.agentes, self.contador = agentes, contador
        self.visto = 0  # decisões de planejamento vistas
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
                raise RuntimeError("a busca mudou o estado do jogo")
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
    ap.add_argument("--jogos", help="nomes separados por vírgula (padrão: as 3)")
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
