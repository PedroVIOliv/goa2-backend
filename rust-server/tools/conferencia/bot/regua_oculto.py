"""A régua do Python para o sorteio do oculto (B7): chamadas do `determinize` por segundo.

Joga de novo, pelo caminho de produção da regra de bolso, as 16 partidas do B0 (`gravar_regra_de_bolso.py`)
e, em cada decisão de planejamento, cronometra **só** a chamada `determinize(estado, herói que decide,
rng)` (o que a busca faz uma vez por simulação); o resto da partida fica fora do tempo. O gerador é um
`random.Random` que vive a passada inteira, como o da busca vive a decisão. O Rust mede as mesmas
chamadas, nos mesmos estados, em `cargo test --release -p goa2-bot --test hidden hidden_ruler -- --ignored`.

Uma passada leva uns 3 minutos (a regra de bolso joga as partidas); as chamadas são a menor parte.

  taskset -c 6 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/regua_oculto.py \\
      --out regua-oculto.json [--passadas 2] [--jogos nome,nome]
"""

import argparse
import json
import os
import platform
import random
import time
from pathlib import Path

import comum

comum.exigir_ambiente()

import gravar_regra_de_bolso as rb


class Cronometro:
    """O `decision_observer` que cronometra o `determinize` em cada planejamento."""

    def __init__(self, determinize, rng):
        self.determinize, self.rng = determinize, rng
        self.segundos, self.chamadas = 0.0, 0

    def record_decision(self, state, decision):
        if decision.kind.name == "PLANNING":
            t0 = time.perf_counter()
            self.determinize(state, str(decision.hero_id), self.rng)
            self.segundos += time.perf_counter() - t0
            self.chamadas += 1

    def record_outcome(self, **kw):
        pass


def passada(determinize, rng, jogos) -> list[dict]:
    from automata.agents.heuristic_agent import HeuristicAgent
    from automata.harness.game_runner import run_game
    from automata.training import native_generation as ng

    linhas = []
    for jogo in jogos:
        nome, semente, vermelho, azul, mapa, _ = jogo
        rodadas = rb.RODADAS_COMPLETA if nome.endswith("-completa") else rb.RODADAS
        comum.limpar_caches_da_regra_de_bolso()
        heroes = [*ng._hero_ids(tuple(vermelho)), *ng._hero_ids(tuple(azul))]
        agentes = {h: HeuristicAgent(seed=semente * 16 + i, live_hints=True, try_upgrades=True)
                   for i, h in enumerate(heroes)}
        caminho = Path(ng.__file__).resolve().parents[2] / "goa2" / "data" / "maps" / f"{mapa}.json"
        cron = Cronometro(determinize, rng)
        run_game(list(vermelho), list(azul), agentes, map_path=str(caminho), game_type=rb.TIPO,
                 seed=semente, max_rounds=rodadas, decision_observer=cron)
        linhas.append({"name": nome, "table": f"{len(vermelho)}v{len(azul)}", "calls": cron.chamadas,
                       "seconds": cron.segundos})
        print(json.dumps(linhas[-1]), flush=True)
    return linhas


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--passadas", type=int, default=2)
    ap.add_argument("--jogos", help="nomes separados por vírgula (padrão: as 16)")
    args = ap.parse_args()

    ref = comum.referencia()
    from automata.runtime.determinize import determinize

    escolhidos = set(args.jogos.split(",")) if args.jogos else None
    jogos = [j for j in rb.JOGOS if escolhidos is None or j[0] in escolhidos]
    resultados = []
    for p in range(args.passadas):
        linhas = passada(determinize, random.Random(1), jogos)
        calls = sum(l["calls"] for l in linhas)
        seconds = sum(l["seconds"] for l in linhas)
        por_mesa = {}
        for l in linhas:
            m = por_mesa.setdefault(l["table"], {"calls": 0, "seconds": 0.0})
            m["calls"] += l["calls"]
            m["seconds"] += l["seconds"]
        resumo = {"pass": p, "calls": calls, "seconds": round(seconds, 3),
                  "calls_per_second": round(calls / seconds, 1),
                  "us_per_call": round(1e6 * seconds / calls, 1),
                  "by_table": {t: {"calls": m["calls"], "us_per_call": round(1e6 * m["seconds"] / m["calls"], 1)}
                               for t, m in sorted(por_mesa.items())}}
        print(json.dumps(resumo), flush=True)
        resultados.append({"summary": resumo, "games": linhas})
    args.out.write_text(json.dumps({
        "ref": ref, "machine": platform.machine(), "cpu_affinity": sorted(os.sched_getaffinity(0)),
        "passes": resultados,
    }, indent=1))


if __name__ == "__main__":
    main()
