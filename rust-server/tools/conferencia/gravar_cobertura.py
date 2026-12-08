"""Grava as partidas que cobrem os efeitos de um herói: `tests/fixtures/traces/<herói>-cobertura.jsonl.gz`.

As partidas de `regravar_fixtures.py` (2 por herói, 1 contra 1, escolhas ao acaso) deixam efeito
de carta sem rodar. Este script gera muitas partidas candidatas com o Python da referência,
mede o que cada uma executa (`medir_cobertura.py`, campo `coverage`) e escolhe, de forma gulosa,
o menor conjunto que cobre o máximo dos itens do herói (ganchos, passos e filtros de cada
carta, mais a ultimate ligada; ver `cobertura.py`).

As candidatas:
- mesas: 1 contra 1 e com aliado (2 contra 1, 1 contra 2, 2 contra 2), com o herói em cada lugar;
  companheiros e adversários só entre os heróis prontos (`HEROES` em `src/effects/mod.rs`,
  `--companions` troca a lista);
- jogadores (`trace_games.py --agent`): `random` (o `RandomAgent`), `primary` (prefere a ação
  principal da carta), `close` (e vai para perto do inimigo) e `group` (e vai para perto do aliado);
- tipo de partida: rápida e longa, em alternância; sementes `--seed-base`, +1...

A escolha: a cada passo, a candidata com mais itens novos (empate: a menor), até `--max-games`
partidas ou `--max-bytes` comprimidos (1 MB por herói). O que nenhuma candidata cobriu sai na
lista final: é isso que vai para a seção "Não coberto" do roteiro (com o motivo).

Uso (da raiz do repo, python3 puro; o Python da referência é chamado sozinho, com
`PYTHONHASHSEED=0`; nas cpus livres do PC de trabalho):
  taskset -c 4-7,12-15 nice -n 19 python3 tools/conferencia/gravar_cobertura.py Rowenna
  python3 tools/conferencia/gravar_cobertura.py Misa --formats 60 --seeds-per 4   # mais candidatas
  python3 tools/conferencia/gravar_cobertura.py Misa --layouts 2v1,1v2,2v2        # só com aliado
  python3 tools/conferencia/gravar_cobertura.py Misa --dry-run                    # só escolhe

Depois: `python3 tools/conferencia/cobertura.py Rowenna` e `cargo test --release --test trace`.
Ao portar um herói novo: regrave a fixture dele (`regravar_fixtures.py --only <nome>-brogan`,
para ela ter `coverage`) e rode este script quando ele só tiver companheiros prontos.
"""

import argparse
import concurrent.futures
import gzip
import itertools
import json
import math
import os
import random
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import cobertura  # noqa: E402  (ao lado deste arquivo)

REPO = cobertura.REPO
REF = "/var/www/html/goa2/goa2-backend.wt/ludoroo-ai"  # commit dc95744
LAYOUTS = ((1, 1), (2, 1), (1, 2), (2, 2))  # jogadores do vermelho e do azul
AGENTS = ("random", "primary", "close", "group")


def formats(hero, others, count, rng, layouts=LAYOUTS):
    """Mesas `(vermelho, azul)` com o herói, intercalando os tamanhos de time."""
    per_layout = []
    for reds, blues in layouts:
        need = reds + blues - 1
        if need > len(others):
            continue
        tables = []

        def table(rest):
            for side, mine, theirs in (("red", reds, blues), ("blue", blues, reds)):
                allies, enemies = list(rest[:mine - 1]), list(rest[mine - 1:])
                for pos in range(mine):
                    team = allies[:pos] + [hero] + allies[pos:]
                    tables.append((team, enemies) if side == "red" else (enemies, team))

        if math.perm(len(others), need) <= 20_000:
            for rest in itertools.permutations(others, need):
                table(rest)
        else:
            # Times de 4 e 5 (os mapas de 2 faixas): sorteio, as permutações não cabem na memória.
            for _ in range(count):
                table(rng.sample(others, need))
        rng.shuffle(tables)
        per_layout.append(tables)
    mixed = [t for round_ in itertools.zip_longest(*per_layout) for t in round_ if t]
    return mixed[:count]


def run_group(group, ref, work):
    """Roda o gravador numa mesa (várias sementes); devolve o caminho do `.jsonl`."""
    out = work / f"{group['id']}.jsonl"
    env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": f"{ref}/src"}
    cmd = [f"{ref}/.venv/bin/python", REPO / "tools/conferencia/trace_games.py",
           "--red", ",".join(group["red"]), "--blue", ",".join(group["blue"]),
           "--game-type", group["game_type"], "--agent", group["agent"],
           "--seeds", group["seeds"], "--map", group["map"], "--out", out]
    try:
        subprocess.run(cmd, env=env, cwd=REPO, check=True, stdout=subprocess.DEVNULL,
                       stderr=subprocess.PIPE, text=True)
    except subprocess.CalledProcessError as e:
        # O Python da referência pode estourar numa mesa (a NebKher com a topologia, por exemplo,
        # dá `RecursionError` no `topology.py`): a mesa fica de fora e a caça segue.
        last = (e.stderr or "").strip().splitlines()[-1:] or ["?"]
        print(f"\nmesa {group['id']} pulada (o Python falhou): {last[0][:160]}", file=sys.stderr, flush=True)
        return None
    return out


def load_candidates(path, hero, group):
    """Cada partida do arquivo vira uma candidata (a linha comprimida fica na memória)."""
    found = []
    with open(path) as f:
        for line in f:
            game = json.loads(line)
            head = game["game"]
            found.append({
                "name": f"{'+'.join(head['red'])} x {'+'.join(head['blue'])} "
                        f"{head['game_type'].lower()} {group['agent']} semente {head['seed']}",
                "decisions": len(game["decisions"]),
                "coverage": game["coverage"],
                "head": head,
                "gz": gzip.compress(line.encode(), 6),
            })
    path.unlink()
    return found


def fill(chosen, cands, max_games, max_bytes):
    """Acrescenta, uma a uma, a candidata com mais itens novos (empate: a menor)."""
    chosen = list(chosen)
    covered = set().union(*(c["hits"] for c in chosen)) if chosen else set()
    size = sum(len(c["gz"]) for c in chosen)
    while len(chosen) < max_games:
        best = max((c for c in cands if c not in chosen and size + len(c["gz"]) <= max_bytes),
                   key=lambda c: (len(c["hits"] - covered), -len(c["gz"])), default=None)
        if best is None or not best["hits"] - covered:
            break
        covered |= best["hits"]
        size += len(best["gz"])
        chosen.append(best)
    return chosen


def score(chosen):
    """Mais itens cobertos; com o mesmo tanto, menos bytes."""
    covered = set().union(*(c["hits"] for c in chosen)) if chosen else set()
    return len(covered), -sum(len(c["gz"]) for c in chosen)


def choose(cands, hero, max_games, max_bytes, rounds=400):
    """Guloso, melhorado por busca local: tira 1 a 3 partidas e preenche de novo, `rounds` vezes.

    Com 6 vagas, o guloso sozinho costuma deixar 1 ou 2 itens que uma troca pegaria. A sorte é
    fixa (`Random(0)`): a mesma entrada dá a mesma escolha.
    """
    universe = set()
    for c in cands:
        possible, hits, _ = cobertura.game_hits(c["coverage"], hero)
        universe |= possible
        c["hits"] = {i for i, n in hits.items() if n > 0}
    for c in cands:
        c["hits"] &= universe
    chosen = fill([], cands, max_games, max_bytes)
    rng = random.Random(0)
    for _ in range(rounds):
        if len(chosen) < 2:
            break
        keep = rng.sample(chosen, len(chosen) - rng.randint(1, min(3, len(chosen))))
        # Preenche de novo sem as que acabaram de sair: senão devolveria o mesmo conjunto.
        pool = [c for c in cands if c not in chosen or c in keep]
        trial = fill(keep, pool, max_games, max_bytes)
        if score(trial) > score(chosen):
            chosen = trial
    covered = set().union(*(c["hits"] for c in chosen)) if chosen else set()
    seen = set()
    chosen.sort(key=lambda c: (-len(c["hits"]), c["name"]))
    for c in chosen:  # o ganho de cada uma, da que mais cobre para a que menos
        c["gain"] = len(c["hits"] - seen)
        seen |= c["hits"]
    return chosen, universe, covered


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("hero")
    ap.add_argument("--companions", help="heróis das outras vagas, separados por vírgula "
                    "(o padrão: os prontos em src/effects/mod.rs)")
    ap.add_argument("--formats", type=int, default=48, help="quantas mesas (48)")
    ap.add_argument("--layouts", default="1v1,2v1,1v2,2v2",
                    help="tamanhos de time sorteados, por exemplo 2v1,2v2 (o padrão: todos)")
    ap.add_argument("--seeds-per", type=int, default=3, help="sementes por mesa e jogador (3)")
    ap.add_argument("--seed-base", type=int, default=301)
    ap.add_argument("--map", default="forgotten_island")
    ap.add_argument("--max-games", type=int, default=6)
    ap.add_argument("--max-bytes", type=int, default=1_000_000)
    ap.add_argument("--jobs", type=int, default=len(os.sched_getaffinity(0)))
    ap.add_argument("--ref", default=REF)
    ap.add_argument("--out-dir", type=Path, default=REPO / "tests/fixtures/traces")
    ap.add_argument("--dry-run", action="store_true", help="escolhe e mostra, sem gravar")
    ap.add_argument("--salvar-todas", type=Path, metavar="DIR",
                    help="grava todas as candidatas em DIR/<herói>-todas.jsonl.gz, para caçar "
                         "divergência: `TRACE_DIR=DIR cargo test --release --test trace`")
    a = ap.parse_args()

    hero = cobertura.Hero(a.hero)
    pool = a.companions.split(",") if a.companions else cobertura.ready_heroes()
    others = [h for h in pool if h != hero.name]
    if not others:
        sys.exit("sem companheiros prontos")
    rng = random.Random(hero.name)
    layouts = [tuple(map(int, n.split("v"))) for n in a.layouts.split(",")]
    tables = formats(hero.name, others, a.formats, rng, layouts)
    groups = []
    for n, (red, blue) in enumerate(tables):
        for agent in AGENTS:
            groups.append({"id": f"g{len(groups)}", "red": red, "blue": blue, "agent": agent,
                           "game_type": "QUICK" if n % 2 else "LONG", "map": a.map,
                           "seeds": f"{a.seed_base}-{a.seed_base + a.seeds_per - 1}"})
    print(f"{hero.name}: {len(groups)} mesas x {a.seeds_per} sementes, companheiros {others}, "
          f"{a.jobs} processos", flush=True)

    t0 = time.perf_counter()
    cands, skipped = [], 0
    with tempfile.TemporaryDirectory(prefix="cobertura-") as tmp, \
            concurrent.futures.ThreadPoolExecutor(a.jobs) as pool_:
        work = Path(tmp)
        futures = {pool_.submit(run_group, g, a.ref, work): g for g in groups}
        for done, future in enumerate(concurrent.futures.as_completed(futures), 1):
            group = futures[future]
            path = future.result()
            if path is None:
                skipped += 1
            else:
                cands += load_candidates(path, hero, group)
            print(f"\r{done}/{len(groups)} mesas, {len(cands)} partidas", end="", flush=True)
    print(f"\n{len(cands)} candidatas em {time.perf_counter() - t0:.0f}s"
          + (f" ({skipped} mesas puladas)" if skipped else ""))

    cands.sort(key=lambda c: c["name"])  # a escolha não depende da ordem de chegada
    if a.salvar_todas:
        a.salvar_todas.mkdir(parents=True, exist_ok=True)
        target = a.salvar_todas / f"{hero.name.lower()}-todas.jsonl.gz"
        with open(target, "wb") as raw, gzip.GzipFile("", "wb", 6, raw, mtime=0) as gz:
            for c in cands:
                gz.write(gzip.decompress(c["gz"]))
        print(f"todas as candidatas: {target} ({target.stat().st_size} bytes)")
    chosen, universe, covered = choose(cands, hero, a.max_games, a.max_bytes)
    total = len(universe)
    print(f"escolhidas {len(chosen)} (cobrem {len(covered)} de {total} itens):")
    for c in chosen:
        print(f"  +{c['gain']:3} itens  {c['name']}: {c['decisions']} decisões, "
              f"{len(c['gz']) / 1000:.0f} KB")
    outside = sorted(universe - covered)
    best_any = {i for c in cands for i in c["hits"]}
    print(f"nenhuma candidata cobriu {len(universe - best_any)} itens; "
          f"{len(best_any - covered)} cobertos por candidatas que o teto deixou de fora")

    out = a.out_dir / f"{hero.name.lower()}-cobertura.jsonl.gz"
    if not a.dry_run and chosen:
        out.parent.mkdir(parents=True, exist_ok=True)
        # mtime=0 e sem nome no cabeçalho: o mesmo conteúdo dá sempre os mesmos bytes.
        with open(out, "wb") as raw, gzip.GzipFile("", "wb", 9, raw, mtime=0) as gz:
            for c in chosen:
                gz.write(gzip.decompress(c["gz"]))
        print(f"gravado: {out} ({out.stat().st_size} bytes)")

    report = cobertura.Report(hero)
    for c in chosen:
        report.add(out.name, {"coverage": c["coverage"]})
    # O que ficou de fora, já com o universo de todas as candidatas.
    report.universe |= universe
    print("\nficou de fora:")
    for effect, kind, what in outside:
        name = hero.cards.get(effect, (effect,))[0]
        reached = "alguma candidata cobriu, o teto cortou" if (effect, kind, what) in best_any \
            else "nenhuma candidata cobriu"
        print(f"  {name} ({effect}): {kind} {what}  [{reached}]")
    summary = cobertura.summary(report)
    print(f"\n{hero.name}: {summary['completos']} de {summary['efeitos']} efeitos completos "
          f"nas escolhidas; {summary['itens_rodaram']} de {summary['itens']} itens; "
          f"ultimate ligada: {'sim' if summary['ult'] else 'não'}")


if __name__ == "__main__":
    main()
