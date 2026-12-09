"""A régua do Python para o bot (B0): tempo por partida e por decisão, num núcleo, sem instrumentação.

Joga de novo, pelo caminho de produção (`gen1_selfplay_npz._play`), as mesmas partidas que os
gravadores gravam, mas **sem nenhum gancho**: o tempo é o do gerador de hoje. Para cada partida diz o
número de decisões aplicadas (as `moves` do `meta.json`), os segundos e os milissegundos por decisão, e se
a lista de lances saiu igual à da partida gravada (a prova de que o gravador não muda o jogo).

Rode um processo por núcleo (`taskset -c 4`, `-c 5`...), com `nice -n 19`, e a mesma `--pasta-gravada` do
gravador. Os tempos dependem da máquina e do que mais roda nela (a geração de produção ocupa as cpus
0-3 e 8-11): a tabela é uma ordem de grandeza, não um valor para conferir.

  taskset -c 4 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/regua.py \\
      --grupo regra --pasta-gravada <pasta do gravador> --out regua-4.json [--jogos nome,nome]
"""

import argparse
import gzip
import json
import os
import platform
import shutil
import tempfile
import time
from pathlib import Path

import comum

comum.exigir_ambiente()


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--grupo", choices=("regra", "busca"), required=True)
    ap.add_argument("--pasta-gravada", type=Path, required=True, help="a pasta `--out` do gravador")
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--jogos", help="nomes separados por vírgula (padrão: os da pasta gravada)")
    args = ap.parse_args()

    ref = comum.referencia()
    from automata.scripts.gen1_selfplay_npz import _play
    from automata.training import native_generation as ng

    comum.publicar_partida_cortada()  # o mesmo recorder do gravador (publica a partida cortada)
    if args.grupo == "regra":
        import gravar_regra_de_bolso as g

        jogos = [(j[0], j, "regra") for j in g.JOGOS]
    else:
        import gravar_busca as g

        jogos = [(j[0], j, j[6]) for j in g.JOGOS]
    # Sem `--jogos`: as partidas que o gravador gravou nesta pasta (a da rede e a de material ficam em
    # pastas separadas).
    arquivo = "regra-de-bolso.jsonl.gz" if args.grupo == "regra" else "busca.jsonl.gz"
    if args.jogos:
        escolhidos = set(args.jogos.split(","))
    else:
        with gzip.open(args.pasta_gravada / arquivo, "rt") as f:
            escolhidos = {r["name"] for r in map(json.loads, f) if r["type"] != "header"}
    producao = ng._hybrid_agent
    material = g.agente_de_material() if args.grupo == "busca" else None

    linhas = []
    for nome, jogo, modo in jogos:
        if escolhidos is not None and nome not in escolhidos:
            continue
        if material is not None:
            ng._hybrid_agent = material if modo == "material" else producao
        tmp = Path(tempfile.mkdtemp(prefix="regua-", dir=os.environ.get("TMPDIR")))
        try:
            job = g.job_de(jogo, tmp)
            # a CPU de verdade: relógio de parede e de processo
            p0, c0 = time.perf_counter(), time.process_time()
            _play(job)
            segundos, cpu = time.perf_counter() - p0, time.process_time() - c0
            novo = json.loads((job[2] / "meta.json").read_text())["moves"]
            gravada = args.pasta_gravada / "train" / job[2].name / "meta.json"
            igual = json.loads(gravada.read_text())["moves"] == novo
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
        decisoes = len(novo)
        linhas.append({
            "name": nome, "group": args.grupo, "leaf": modo, "decisions": decisoes,
            "seconds": round(segundos, 2), "cpu_seconds": round(cpu, 2),
            "ms_per_decision": round(1000 * segundos / decisoes, 1),
            "moves_equal_to_recorded": igual,
        })
        print(json.dumps(linhas[-1]), flush=True)

    args.out.write_text(json.dumps({
        "ref": ref, "machine": platform.machine(), "cpu_affinity": sorted(os.sched_getaffinity(0)),
        "games": linhas,
    }, indent=1))


if __name__ == "__main__":
    main()
