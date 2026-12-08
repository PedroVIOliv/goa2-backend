"""Caça partidas do Python que executam linhas de regra escolhidas (as "não conferidas").

A varredura (`docs/varredura-python.md`) lista linhas do `src/goa2/` que nenhuma gravação executou.
Este script joga mesas sorteadas (como a caça de `gravar_cobertura.py`) e diz quais partidas passam
por cada linha pedida, para depois regravar só essas com o `trace_games.py` (com as visões) e
conferir no Rust (`tests/trace.rs`). A medição é do `sys.monitoring` (Python 3.12 ou mais novo):
só as linhas pedidas são acompanhadas e cada uma deixa de ser vigiada ao primeiro acerto, então o
custo é desprezível e a partida joga exatamente igual (nada do motor é alterado).

Uso (da raiz do repo, com o Python da referência; no máximo 4 processos):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src taskset -c 4-7,12-15 nice -n 19 \\
      $REF/.venv/bin/python tools/conferencia/cacar_linhas.py --alvo totem --fixar Tali \\
      --jobs 3 --seed-base 100 --partidas 300 --out $W/totem.jsonl

- `--alvo NOME` (repetível) usa um conjunto de `ALVOS` abaixo; `--linhas arquivo.py:12,15-17`
  acrescenta linhas soltas (o arquivo é relativo a `src/goa2/`).
- `--fixar Tali,Min` põe esses heróis na mesa (um em cada lado se couber, senão do mesmo lado).
  `--mapas`, `--agentes` e `--tipos` limitam o sorteio.
- A saída é uma linha JSON por partida que acertou alguma linha: a mesa, a semente, o jogador e as
  linhas acertadas. Uma partida que acerta tudo que foi pedido encerra a caça (`--tudo`: só quando
  todas as linhas pedidas já foram acertadas por alguma partida).
"""

import argparse
import concurrent.futures
import json
import os
import random
import re
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(Path(__file__).resolve().parent))

# Conjuntos de linhas (relativas a `src/goa2/`) por assunto da varredura.
ALVOS = {
    # 1: o Totem da Tali gasta a ficha no lugar do lacaio; a proteção por descarte recusada.
    "totem": {"engine/steps/combat.py": [828, 829, 831, 832, 835, 837, 838, 841, 844, 902, 903]},
    # 2: o empurrão com mina no caminho e a mina inimiga no meio.
    "empurrao-minas": {"engine/steps/movement.py": [1306, 1307, 1309, 1356, 1357, 1358, 1359,
                                                    1360, 1361, 1362, 1366, 1367, 1368]},
    # 3: a defesa forçada que joga o movimento da carta (o que a regra 12 alcança).
    "defesa-forcada": {"engine/steps/movement.py": [1822, 1831, 1840, 1841, 1842, 1843, 1845,
                                                    1853, 1854]},
    # 4: o aborto com o combate já na pilha.
    "aborto-combate": {"engine/handler.py": [154, 155, 160, 161, 162, 163, 167, 169, 170, 171, 172]},
    # 6: repetir a ação com efeito que impede, e o herói sem posição própria (Razzle).
    "repetir": {"engine/validation_actions.py": [210, 213, 214, 215, 216, 224, 234, 235, 236, 238,
                                                 239, 240, 241, 242, 243, 244, 245, 246, 247, 248,
                                                 254]},
    # 8: respawn com resposta torta, ficha na casa e lacaio sem estoque.
    "respawn": {"engine/steps/combat.py": [1051, 1052, 1072, 1073, 1078, 1079, 1084, 1086, 1087,
                                           1088, 1323, 1334, 1335, 1340, 1341, 1345, 1346, 1365,
                                           1366, 1373, 1374, 1375, 1376]},
}

MAPS = {  # mapa -> maior time (os de duas faixas aceitam 4 e 5)
    "forgotten_island": 3, "narrow_passages": 3, "vexing_cliffs": 3, "vexing_cliffs_v2": 3,
    "magma_and_ice": 5, "across_the_river": 5,
}
AGENTS = ("random", "primary", "close", "group")


def ready_heroes():
    """Os heróis prontos do Rust (sem a Cordelia, que é beta)."""
    text = (REPO / "src/effects/mod.rs").read_text()
    names = re.findall(r'\("(\w+)_effects", &\w+::\w+, true\)', text)
    return [{"nebkher": "NebKher"}.get(n, n.capitalize()) for n in names]


def parse_lines(spec):
    """`engine/x.py:12,15-17` -> ("engine/x.py", [12, 15, 16, 17])."""
    path, _, nums = spec.partition(":")
    out = []
    for part in nums.split(","):
        a, _, b = part.partition("-")
        out.extend(range(int(a), int(b or a) + 1))
    return path, out


def make_table(rng, heroes, pinned, maps, agents, types):
    """Uma mesa sorteada: mapa, times, jogador e tipo de partida."""
    map_name = rng.choice(maps)
    cap = MAPS[map_name]
    while True:
        reds, blues = rng.randint(1, cap), rng.randint(1, cap)
        if len(pinned) <= reds + blues and reds + blues <= len(heroes):
            break
    pick = list(pinned)
    rest = [h for h in heroes if h not in pinned]
    pick += rng.sample(rest, reds + blues - len(pick))
    # Os fixados vão primeiro: ficam espalhados entre os dois times quando há mais de um.
    rng.shuffle(pick[len(pinned):])
    red, blue = pick[:reds], pick[reds:]
    if len(pinned) >= 2 and rng.random() < 0.5:
        red, blue = blue, red
    return {"map": map_name, "red": red, "blue": blue, "game_type": rng.choice(types),
            "agent": rng.choice(agents)}


# ---- o trabalhador (um processo por vez) ------------------------------------------------------

_W = {}


def _init(targets):
    """Liga o monitor de linhas e os ganchos de `trace_games` (uma vez por processo)."""
    import trace_games as tg
    import goa2

    ref = goa2.__file__.rsplit("/src/", 1)[0]
    _W["tg"], _W["ref"] = tg, ref
    _W["live"] = tg.install_hooks()
    mon = sys.monitoring
    tool = 4
    mon.use_tool_id(tool, "cacar_linhas")
    want = {str(Path(ref) / "src/goa2" / p): set(ls) for p, ls in targets.items()}
    hits = set()
    _W["hits"] = hits

    def on_start(code, offset):
        if code.co_filename in want:
            mon.set_local_events(tool, code, mon.events.LINE)
        return mon.DISABLE

    def on_line(code, line):
        if line in want.get(code.co_filename, ()):
            hits.add((code.co_filename, line))
        return mon.DISABLE

    mon.register_callback(tool, mon.events.PY_START, on_start)
    mon.register_callback(tool, mon.events.LINE, on_line)
    mon.set_events(tool, mon.events.PY_START)
    _W["mon"], _W["goa2src"] = mon, str(Path(ref) / "src/goa2") + "/"


def _play(job):
    tg, mon = _W["tg"], _W["mon"]
    hits = _W["hits"]
    hits.clear()
    mon.restart_events()
    t0 = time.perf_counter()
    try:
        record, result = tg.play(_W["live"], _W["ref"], job["map"], job["red"], job["blue"],
                                 job["game_type"], job["seed"], job["agent"], None, None, None)
        reason, rounds = result.reason, result.rounds
    except Exception as exc:  # o Python pode estourar numa mesa (a NebKher, defeito 7)
        reason, rounds = f"erro: {type(exc).__name__}", 0
    got = sorted(f"{f.removeprefix(_W['goa2src'])}:{n}" for f, n in hits)
    return {**job, "hits": got, "reason": reason, "rounds": rounds,
            "secs": round(time.perf_counter() - t0, 1)}


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--alvo", action="append", default=[], choices=sorted(ALVOS))
    ap.add_argument("--linhas", action="append", default=[], help="arquivo.py:12,15-17")
    ap.add_argument("--fixar", default="", help="heróis que ficam na mesa (vírgula)")
    ap.add_argument("--mapas", default="", help="só estes mapas (vírgula)")
    ap.add_argument("--agentes", default="", help="só estes jogadores (vírgula)")
    ap.add_argument("--tipos", default="QUICK,LONG")
    ap.add_argument("--jobs", type=int, default=3)
    ap.add_argument("--seed-base", type=int, default=100)
    ap.add_argument("--partidas", type=int, default=100)
    ap.add_argument("--out", type=Path, required=True)
    a = ap.parse_args()

    targets = {}
    for name in a.alvo:
        for path, lines in ALVOS[name].items():
            targets.setdefault(path, []).extend(lines)
    for spec in a.linhas:
        path, lines = parse_lines(spec)
        targets.setdefault(path, []).extend(lines)
    if not targets:
        sys.exit("nenhuma linha pedida (--alvo ou --linhas)")
    wanted = {f"{p}:{n}" for p, ls in targets.items() for n in ls}

    heroes = ready_heroes()
    pinned = [h for h in a.fixar.split(",") if h]
    maps = [m for m in a.mapas.split(",") if m] or list(MAPS)
    agents = [x for x in a.agentes.split(",") if x] or list(AGENTS)
    types = [t for t in a.tipos.split(",") if t]
    rng = random.Random(a.seed_base)
    jobs = []
    for i in range(a.partidas):
        table = make_table(rng, heroes, pinned, maps, agents, types)
        jobs.append({**table, "seed": a.seed_base + i})

    seen = set()
    with concurrent.futures.ProcessPoolExecutor(
            a.jobs, initializer=_init, initargs=(targets,)) as pool, \
            open(a.out, "a") as f:
        done = 0
        for res in pool.map(_play, jobs):
            done += 1
            if res["hits"]:
                f.write(json.dumps(res, separators=(",", ":")) + "\n")
                f.flush()
                seen.update(res["hits"])
            print(f"[{done}/{len(jobs)}] {res['map']} {','.join(res['red'])} x "
                  f"{','.join(res['blue'])} {res['game_type']} {res['agent']} s{res['seed']} "
                  f"{res['reason']} r{res['rounds']} {res['secs']}s hits={len(res['hits'])}",
                  flush=True)
    print(f"acertadas {len(seen)} de {len(wanted)}; faltam: {sorted(wanted - seen)}")


if __name__ == "__main__":
    main()
