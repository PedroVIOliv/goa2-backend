"""A régua do Python para o bot (B0): tempo por partida e por decisão, num núcleo, sem instrumentação.

Joga de novo, pelo caminho de produção (`gen1_selfplay_npz._play`), as mesmas partidas que os
gravadores gravam, mas **sem nenhum gancho**: o tempo é o do gerador de hoje. Para cada partida diz o
número de decisões aplicadas (as `moves` do `meta.json`), os segundos e os milissegundos por decisão, e se
a lista de lances saiu igual à da partida gravada (a prova de que o gravador não muda o jogo).

Rode um processo por núcleo (`taskset -c 4`, `-c 5`...), com `nice -n 19`, e a mesma `--pasta-gravada` do
gravador. O grupo `aleatorio` (B2) joga as partidas do bot aleatório (`gravar_aleatorio.py`), sem o contador
de sorteios, `--passadas` vezes, e dá partidas por segundo; sem `--pasta-gravada` usa `tests/fixtures/bot`.
Os tempos dependem da máquina e do que mais roda nela (a geração de produção ocupa as cpus 0-3 e 8-11): a
tabela é uma ordem de grandeza, não um valor para conferir.

  taskset -c 4 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/regua.py \\
      --grupo regra --pasta-gravada <pasta do gravador> --out regua-4.json [--jogos nome,nome]
  taskset -c 5 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/regua.py \\
      --grupo aleatorio --out regua-aleatorio.json [--passadas 3]
  taskset -c 6 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/regua.py \\
      --grupo planejamento --out regua-planejamento.json [--passadas 3]   # B3a: só o `choose_planning`
  taskset -c 7 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/regua.py \\
      --grupo traducao --out regua-traducao.json [--passadas 3]           # B4: só a tradução da posição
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


def regua_aleatorio(args, ref) -> None:
    """Partidas aleatórias por segundo: as do `gravar_aleatorio.py`, sem o contador de sorteios, e os
    lances comparados com os gravados."""
    import gravar_aleatorio as g

    gravada = args.pasta_gravada or Path(__file__).resolve().parents[3] / "tests" / "fixtures" / "bot"
    linhas, total = [], {"seconds": 0.0, "cpu": 0.0, "games": 0, "decisions": 0, "rounds": 0}
    for passada in range(args.passadas):
        for jogo in g.JOGOS:
            if args.jogos and jogo[0] not in set(args.jogos.split(",")):
                continue
            c0 = time.process_time()
            resultado, moves, _, _, segundos = g.jogar(jogo, contar=False)
            cpu = time.process_time() - c0
            tamanho = len(jogo[2])
            grav = gravada / "train" / f"{jogo[1]:07d}-{tamanho}v{tamanho}-aleatorio" / "meta.json"
            igual = json.loads(grav.read_text())["moves"] == moves
            linhas.append({
                "name": jogo[0], "pass": passada, "decisions": len(moves), "rounds": resultado.rounds,
                "seconds": round(segundos, 3), "cpu_seconds": round(cpu, 3),
                "ms_per_decision": round(1000 * segundos / len(moves), 3), "moves_equal_to_recorded": igual,
            })
            print(json.dumps(linhas[-1]), flush=True)
            total["seconds"] += segundos
            total["cpu"] += cpu
            total["games"] += 1
            total["decisions"] += len(moves)
            total["rounds"] += resultado.rounds
    resumo = {
        "games": total["games"], "games_per_second": round(total["games"] / total["seconds"], 4),
        "rounds_per_second": round(total["rounds"] / total["seconds"], 2),
        "decisions_per_second": round(total["decisions"] / total["seconds"], 1),
        "cpu_share": round(total["cpu"] / total["seconds"], 3),
        "all_moves_equal": all(l["moves_equal_to_recorded"] for l in linhas),
    }
    print(json.dumps(resumo), flush=True)
    args.out.write_text(json.dumps({
        "ref": ref, "machine": platform.machine(), "cpu_affinity": sorted(os.sched_getaffinity(0)),
        "summary": resumo, "games": linhas,
    }, indent=1))


def regua_planejamento(args, ref) -> None:
    """Decisões de planejamento por segundo da regra de bolso (B3a): as partidas da regra de bolso
    pelo caminho de produção, cronometrando só o `choose_planning` das decisões da partida (o resto
    dela fica de fora, e os planejamentos dos ensaios de upgrade e de defesa vão à parte, em
    `inner_*`). Os caches por efeito são esvaziados no começo de cada partida, como no gravador e como o `Thumb` do
    Rust, que começa cada partida com as tabelas vazias."""
    from automata.agents.heuristic_agent import HeuristicAgent
    from automata.scripts.gen1_selfplay_npz import _play
    import gravar_regra_de_bolso as g

    comum.publicar_partida_cortada()
    original, original_input = HeuristicAgent.choose_planning, HeuristicAgent.choose_input
    # `nivel` conta os `choose_input` em andamento: o ensaio de upgrade e o de defesa jogam agentes de
    # dentro dele, e os planejamentos desses agentes (estados de rodadas futuras, em cópias) não são
    # as decisões da partida. Só as de fora (`nivel == 0`) entram na régua; as de dentro vão à parte.
    acumulado = {"segundos": 0.0, "decisoes": 0, "segundos_dentro": 0.0, "decisoes_dentro": 0, "nivel": 0}

    def cronometrado(self, state, hero):
        dentro = acumulado["nivel"] > 0
        t0 = time.perf_counter()
        try:
            return original(self, state, hero)
        finally:
            acumulado["segundos_dentro" if dentro else "segundos"] += time.perf_counter() - t0
            acumulado["decisoes_dentro" if dentro else "decisoes"] += 1

    def entrada(self, state, request, **kw):
        acumulado["nivel"] += 1
        try:
            return original_input(self, state, request, **kw)
        finally:
            acumulado["nivel"] -= 1

    HeuristicAgent.choose_planning, HeuristicAgent.choose_input = cronometrado, entrada
    passadas = []
    try:
        for passada in range(args.passadas):
            for k in ("segundos", "segundos_dentro"):
                acumulado[k] = 0.0
            for k in ("decisoes", "decisoes_dentro"):
                acumulado[k] = 0
            for jogo in g.JOGOS:
                if args.jogos and jogo[0] not in set(args.jogos.split(",")):
                    continue
                comum.limpar_caches_da_regra_de_bolso()
                tmp = Path(tempfile.mkdtemp(prefix="regua-", dir=os.environ.get("TMPDIR")))
                try:
                    _play(g.job_de(jogo, tmp))
                finally:
                    shutil.rmtree(tmp, ignore_errors=True)
            passadas.append({
                "pass": passada, "planning_decisions": acumulado["decisoes"],
                "seconds_in_choose_planning": round(acumulado["segundos"], 4),
                "planning_decisions_per_second": round(acumulado["decisoes"] / acumulado["segundos"], 1),
                "us_per_decision": round(1e6 * acumulado["segundos"] / acumulado["decisoes"], 1),
                "inner_planning_decisions": acumulado["decisoes_dentro"],
                "inner_seconds": round(acumulado["segundos_dentro"], 4),
            })
            print(json.dumps(passadas[-1]), flush=True)
    finally:
        HeuristicAgent.choose_planning, HeuristicAgent.choose_input = original, original_input
    args.out.write_text(json.dumps({
        "ref": ref, "machine": platform.machine(), "cpu_affinity": sorted(os.sched_getaffinity(0)),
        "passes": passadas,
    }, indent=1))


def regua_traducao(args, ref) -> None:
    """Traduções por segundo (B4): as partidas da regra de bolso que levam `.npz`, pelo caminho de produção,
    cronometrando só o que vira linha de treino: da posição ao `DecisionObservation`/`StableValueObservation`
    (`encode_decision`, `encode_stable_value`: a visão do jogador, o grafo) e dele aos tensores
    (`collate_*` e `batch_arrays`). O Rust (`traducao.rs`, `translation_ruler`) cronometra as mesmas
    posições da posição até as tabelas da rede, que é o que a rede lê."""
    from automata.scripts.gen1_selfplay_npz import _play
    from automata.training import native_generation as ng
    from automata.training import native_npz as nn
    import gravar_regra_de_bolso as g

    comum.publicar_partida_cortada()
    acumulado = {k: [0.0, 0] for k in ("encode_decision", "collate_decisions", "encode_stable_value", "collate_stable_values")}
    originais = {
        "encode_decision": (ng, ng.encode_decision),
        "collate_decisions": (nn, nn.collate_decisions),
        "encode_stable_value": (nn, nn.encode_stable_value),
        "collate_stable_values": (nn, nn.collate_stable_values),
    }

    def cronometrar(nome):
        modulo, original = originais[nome]

        def envolvida(*a, **k):
            t0 = time.perf_counter()
            try:
                return original(*a, **k)
            finally:
                acumulado[nome][0] += time.perf_counter() - t0
                acumulado[nome][1] += 1

        setattr(modulo, nome, envolvida)

    for nome in originais:
        cronometrar(nome)
    passadas = []
    try:
        for passada in range(args.passadas):
            for v in acumulado.values():
                v[0], v[1] = 0.0, 0
            for jogo in g.JOGOS:
                if not jogo[5] or (args.jogos and jogo[0] not in set(args.jogos.split(","))):
                    continue
                comum.limpar_caches_da_regra_de_bolso()
                tmp = Path(tempfile.mkdtemp(prefix="regua-", dir=os.environ.get("TMPDIR")))
                try:
                    _play(g.job_de(jogo, tmp))
                finally:
                    shutil.rmtree(tmp, ignore_errors=True)
            linha = {"pass": passada}
            for nome, (segundos, n) in acumulado.items():
                linha[nome] = {"calls": n, "seconds": round(segundos, 4), "ms_per_call": round(1000 * segundos / max(n, 1), 3)}
            for cabeca, partes in (("policy", ("encode_decision", "collate_decisions")), ("value", ("encode_stable_value", "collate_stable_values"))):
                total = sum(acumulado[p][0] for p in partes)
                n = acumulado[partes[0]][1]
                linha[cabeca] = {"rows": n, "seconds": round(total, 4), "rows_per_second": round(n / total, 2), "ms_per_row": round(1000 * total / n, 3)}
            passadas.append(linha)
            print(json.dumps(linha), flush=True)
    finally:
        for nome, (modulo, original) in originais.items():
            setattr(modulo, nome, original)
    args.out.write_text(json.dumps({
        "ref": ref, "machine": platform.machine(), "cpu_affinity": sorted(os.sched_getaffinity(0)),
        "passes": passadas,
    }, indent=1))


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--grupo", choices=("regra", "busca", "aleatorio", "planejamento", "traducao"), required=True)
    ap.add_argument("--pasta-gravada", type=Path, help="a pasta `--out` do gravador (aleatorio: tests/fixtures/bot)")
    ap.add_argument("--passadas", type=int, default=1, help="aleatorio e planejamento: quantas vezes jogar o conjunto")
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--jogos", help="nomes separados por vírgula (padrão: os da pasta gravada)")
    args = ap.parse_args()

    ref = comum.referencia()
    if args.grupo == "aleatorio":
        return regua_aleatorio(args, ref)
    if args.grupo == "planejamento":
        return regua_planejamento(args, ref)
    if args.grupo == "traducao":
        return regua_traducao(args, ref)
    if args.pasta_gravada is None:
        raise SystemExit("--pasta-gravada é obrigatório nos grupos regra e busca")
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
