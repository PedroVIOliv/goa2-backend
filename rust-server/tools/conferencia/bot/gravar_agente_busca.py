"""Grava partidas do `ismcts` do servidor (`agent_for_spec`) para a conferência do B11a.

O B8 conferiu a busca com a configuração do gerador (`_hybrid_agent`). O servidor monta outro
agente: `ISMCTSAgent` com `ISMCTSStrategy`, três regras de bolso (`HeuristicAgent(seed,
live_hints=True)` de ambiente, o prior da raiz com `exact_cards=True` e a `decision_policy` com
`try_upgrades=True`), a folha de material, a trava com z = 3 e **sem** `skip_settled_roots`. Aqui o
agente é construído **pela fábrica do servidor** (`goa2.server.bot_factory.agent_for_spec`, sem
editar nada) e joga a partida pelo `run_game` com **um agente só por todos os heróis** (o Rust
confere com um `SearchBot` só); a lista de lances (`moves`, o formato do `meta.json`) sai pelo
mesmo `_HeuristicChoiceRecorder` do gerador. A busca é só por simulações: o prazo da decisão é
absurdo (1.000.000 s), porque o Python devolve o que já simulou quando o prazo passa e, numa máquina
carregada, o resultado dependeria do relógio (o servidor recusa mais de 15 s, mas a fábrica não
confere, e `SearchSettings.model_construct` passa o prazo sem a validação). Os jogos com 1 trabalhador são a
`ISMCTSStrategy` (uma busca por decisão); os de 2 são a `RootParallelStrategy`
(`GOA2_SEARCH_WORKERS=2`, a reserva de processos do Python, com a soma dos trabalhadores na ordem do
envio). A reserva de processos nasce na primeira partida com mais de um trabalhador, e todas as
com mais de um usam o mesmo número.

Grava `agente-busca.jsonl.gz`: um registro por partida (mesa, semente do agente, simulações,
horizonte, rodadas e os lances). `bot/tests/search_bot.rs` joga a mesma partida a partir da
semente e a lista tem de sair igual, lance a lance.

Uso (da raiz deste repo):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  CUDA_VISIBLE_DEVICES="" PYTHONHASHSEED=0 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=$REF/src \\
      taskset -c 4-7,12-15 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/gravar_agente_busca.py \\
      --out <pasta temporária> [--jogos nome,nome]
"""

import argparse
import gzip
import json
import os
import time
from pathlib import Path

import comum

comum.exigir_ambiente()

SEMENTE_BASE = 990000  # abaixo de 1.000.000 (o intervalo de treino), longe das outras gravações

FI = "forgotten_island"
# (nome, semente do mundo, vermelho, azul, simulações, horizonte, rodadas, trabalhadores). A semente do agente é a
# do mundo mais 500: o servidor usa `sha1(game_id) ^ índice`, mas o que se confere é a busca, que
# só vê a semente. 16 simulações deixam a trava agir (8 visitas por opção); horizonte 0 é a folha
# na hora (o `leaf_mode` "immediate" do Python faz o mesmo sem a "aresta imediata", que não vem
# para o Rust); o 2v2 tem o herói de duas cartas (Emmitt).
JOGOS = [
    ("s-1v1-arien-brogan-n9", SEMENTE_BASE + 1, ["Arien"], ["Brogan"], 9, 2, 2, 1),
    ("s-1v1-razzle-nebkher-n16", SEMENTE_BASE + 2, ["Razzle"], ["NebKher"], 16, 2, 1, 1),
    ("s-1v1-gydion-tali-h0-n9", SEMENTE_BASE + 3, ["Gydion"], ["Tali"], 9, 0, 2, 1),
    ("s-2v2-min-emmitt-dodger-mortimer-n9", SEMENTE_BASE + 4, ["Min", "Emmitt"], ["Dodger", "Mortimer"], 9, 2, 1, 1),
    # Com 2 trabalhadores cada um busca as simulações do pedido: o orçamento é por trabalhador.
    ("s-1v1-arien-brogan-n9-w2", SEMENTE_BASE + 1, ["Arien"], ["Brogan"], 9, 2, 2, 2),
    ("s-1v1-razzle-nebkher-n16-w2", SEMENTE_BASE + 2, ["Razzle"], ["NebKher"], 16, 2, 1, 2),
]


class Recorder:
    """O `NpzGameRecorder` que o `_HeuristicChoiceRecorder` espera, só com o que ele usa (`add_meta`)."""

    def __init__(self):
        self.meta = {}

    def add_meta(self, **kw):
        self.meta.update(kw)

    def record_policy_probabilities(self, observation, probabilities):
        """A linha de política do upgrade (o `.npz` não interessa aqui; as notas do ensaio ficam no
        lance, como quarto elemento)."""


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
    ap.add_argument("--out", type=Path, required=True, help="pasta temporária")
    ap.add_argument("--jogos", help="nomes separados por vírgula (padrão: todos)")
    ap.add_argument("--arquivo", default="agente-busca.jsonl.gz")
    args = ap.parse_args()
    if os.environ.get("GOA2_SEARCH_WORKERS"):
        raise SystemExit("tire GOA2_SEARCH_WORKERS do ambiente: o número vem de cada jogo")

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
                # Como o servidor ao subir: os processos nascem antes da primeira decisão (cada um
                # leva segundos para importar o motor, e isso não pode comer o prazo dela).
                from automata.search.ismcts.root_parallel import prewarm_search_pool

                prewarm_search_pool()
                paralelo = True
            resultado, moves, segundos = jogar(jogo)
            print(f"{nome}: {len(moves)} lances, {resultado.rounds} rodadas, {resultado.reason}, "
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
