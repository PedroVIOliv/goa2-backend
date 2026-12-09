"""Records the games that cover a hero's effects: `tests/fixtures/traces/<hero>-cobertura.jsonl.gz`.

The games of `regravar_fixtures.py` (2 per hero, 1 vs 1, random choices) leave card effects
unrun. This script generates many candidate games with the reference's Python,
measures what each one executes (`medir_cobertura.py`, `coverage` field) and greedily chooses
the smallest set that covers the most of the hero's items (hooks, steps and filters of each
card, plus the ultimate turned on; see `cobertura.py`).

The candidates:
- tables: 1 vs 1 and with an ally (2 vs 1, 1 vs 2, 2 vs 2), with the hero in each position;
  companions and opponents only among the ready heroes (`HEROES` in `src/effects/mod.rs`,
  `--companions` swaps the list);
- players (`trace_games.py --agent`): `random` (the `RandomAgent`), `primary` (prefers the card's
  primary action), `close` (and goes near the enemy) and `group` (and goes near the ally);
- game type: quick and long, alternating; seeds `--seed-base`, +1...

The choice: at each step, the candidate with the most new items (tie: the smallest), up to `--max-games`
games or `--max-bytes` compressed (1 MB per hero). What no candidate covered goes into the
final list: that is what goes into the roadmap's "Not covered" section (with the reason).

Usage (from the repo root, plain python3; the reference's Python is called on its own, with
`PYTHONHASHSEED=0`; on the free cpus of the work PC):
  taskset -c 4-7,12-15 nice -n 19 python3 tools/conferencia/gravar_cobertura.py Rowenna
  python3 tools/conferencia/gravar_cobertura.py Misa --formats 60 --seeds-per 4   # more candidates
  python3 tools/conferencia/gravar_cobertura.py Misa --layouts 2v1,1v2,2v2        # allied only
  python3 tools/conferencia/gravar_cobertura.py Misa --dry-run                    # only chooses

Then: `python3 tools/conferencia/cobertura.py Rowenna` and `cargo test --release --test trace`.
When porting a new hero: re-record their fixture (`regravar_fixtures.py --only <name>-brogan`,
so it has `coverage`) and run this script when they only have ready companions.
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
import cobertura  # noqa: E402  (next to this file)

REPO = cobertura.REPO
REF = "/var/www/html/goa2/goa2-backend.wt/ludoroo-ai"  # commit dc95744
LAYOUTS = ((1, 1), (2, 1), (1, 2), (2, 2))  # red and blue players
AGENTS = ("random", "primary", "close", "group")


def formats(hero, others, count, rng, layouts=LAYOUTS):
    """Tables `(red, blue)` with the hero, interleaving the team sizes."""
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
            # Teams of 4 and 5 (the 2-lane maps): drawn, the permutations do not fit in memory.
            for _ in range(count):
                table(rng.sample(others, need))
        rng.shuffle(tables)
        per_layout.append(tables)
    mixed = [t for round_ in itertools.zip_longest(*per_layout) for t in round_ if t]
    return mixed[:count]


def run_group(group, ref, work):
    """Runs the recorder on a table (several seeds); returns the path of the `.jsonl`."""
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
        # The reference's Python can blow up on a table (NebKher with the topology, for example,
        # gives `RecursionError` in `topology.py`): the table is left out and the hunt goes on.
        last = (e.stderr or "").strip().splitlines()[-1:] or ["?"]
        print(f"\ntable {group['id']} skipped (Python failed): {last[0][:160]}", file=sys.stderr, flush=True)
        return None
    return out


def load_candidates(path, hero, group):
    """Each game in the file becomes a candidate (the compressed line stays in memory)."""
    found = []
    with open(path) as f:
        for line in f:
            game = json.loads(line)
            head = game["game"]
            found.append({
                "name": f"{'+'.join(head['red'])} x {'+'.join(head['blue'])} "
                        f"{head['game_type'].lower()} {group['agent']} seed {head['seed']}",
                "decisions": len(game["decisions"]),
                "coverage": game["coverage"],
                "head": head,
                "gz": gzip.compress(line.encode(), 6),
            })
    path.unlink()
    return found


def fill(chosen, cands, max_games, max_bytes):
    """Adds, one by one, the candidate with the most new items (tie: the smallest)."""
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
    """More items covered; with the same amount, fewer bytes."""
    covered = set().union(*(c["hits"] for c in chosen)) if chosen else set()
    return len(covered), -sum(len(c["gz"]) for c in chosen)


def choose(cands, hero, max_games, max_bytes, rounds=400):
    """Greedy, improved by local search: takes out 1 to 3 games and fills in again, `rounds` times.

    With 6 slots, the greedy alone tends to leave 1 or 2 items that a swap would catch. The luck is
    fixed (`Random(0)`): the same input gives the same choice.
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
        # Fills in again without the ones that just left: otherwise it would return the same set.
        pool = [c for c in cands if c not in chosen or c in keep]
        trial = fill(keep, pool, max_games, max_bytes)
        if score(trial) > score(chosen):
            chosen = trial
    covered = set().union(*(c["hits"] for c in chosen)) if chosen else set()
    seen = set()
    chosen.sort(key=lambda c: (-len(c["hits"]), c["name"]))
    for c in chosen:  # the gain of each one, from the one that covers most to the one that covers least
        c["gain"] = len(c["hits"] - seen)
        seen |= c["hits"]
    return chosen, universe, covered


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("hero")
    ap.add_argument("--companions", help="heroes of the other slots, comma-separated "
                    "(the default: the ready ones in src/effects/mod.rs)")
    ap.add_argument("--formats", type=int, default=48, help="quantas mesas (48)")
    ap.add_argument("--layouts", default="1v1,2v1,1v2,2v2",
                    help="team sizes drawn, for example 2v1,2v2 (the default: all)")
    ap.add_argument("--seeds-per", type=int, default=3, help="seeds per table and player (3)")
    ap.add_argument("--seed-base", type=int, default=301)
    ap.add_argument("--map", default="forgotten_island")
    ap.add_argument("--max-games", type=int, default=6)
    ap.add_argument("--max-bytes", type=int, default=1_000_000)
    ap.add_argument("--jobs", type=int, default=len(os.sched_getaffinity(0)))
    ap.add_argument("--ref", default=REF)
    ap.add_argument("--out-dir", type=Path, default=REPO / "tests/fixtures/traces")
    ap.add_argument("--dry-run", action="store_true", help="chooses and shows, without recording")
    ap.add_argument("--salvar-todas", type=Path, metavar="DIR",
                    help="records all the candidates in DIR/<hero>-todas.jsonl.gz, to hunt for "
                         "a divergence: `TRACE_DIR=DIR cargo test --release --test trace`")
    a = ap.parse_args()

    hero = cobertura.Hero(a.hero)
    pool = a.companions.split(",") if a.companions else cobertura.ready_heroes()
    others = [h for h in pool if h != hero.name]
    if not others:
        sys.exit("no ready companions")
    rng = random.Random(hero.name)
    layouts = [tuple(map(int, n.split("v"))) for n in a.layouts.split(",")]
    tables = formats(hero.name, others, a.formats, rng, layouts)
    groups = []
    for n, (red, blue) in enumerate(tables):
        for agent in AGENTS:
            groups.append({"id": f"g{len(groups)}", "red": red, "blue": blue, "agent": agent,
                           "game_type": "QUICK" if n % 2 else "LONG", "map": a.map,
                           "seeds": f"{a.seed_base}-{a.seed_base + a.seeds_per - 1}"})
    print(f"{hero.name}: {len(groups)} tables x {a.seeds_per} seeds, companions {others}, "
          f"{a.jobs} processes", flush=True)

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
            print(f"\r{done}/{len(groups)} tables, {len(cands)} games", end="", flush=True)
    print(f"\n{len(cands)} candidates in {time.perf_counter() - t0:.0f}s"
          + (f" ({skipped} tables skipped)" if skipped else ""))

    cands.sort(key=lambda c: c["name"])  # the choice does not depend on the order of arrival
    if a.salvar_todas:
        a.salvar_todas.mkdir(parents=True, exist_ok=True)
        target = a.salvar_todas / f"{hero.name.lower()}-todas.jsonl.gz"
        with open(target, "wb") as raw, gzip.GzipFile("", "wb", 6, raw, mtime=0) as gz:
            for c in cands:
                gz.write(gzip.decompress(c["gz"]))
        print(f"all the candidates: {target} ({target.stat().st_size} bytes)")
    chosen, universe, covered = choose(cands, hero, a.max_games, a.max_bytes)
    total = len(universe)
    print(f"chosen {len(chosen)} (cover {len(covered)} of {total} items):")
    for c in chosen:
        print(f"  +{c['gain']:3} items  {c['name']}: {c['decisions']} decisions, "
              f"{len(c['gz']) / 1000:.0f} KB")
    outside = sorted(universe - covered)
    best_any = {i for c in cands for i in c["hits"]}
    print(f"no candidate covered {len(universe - best_any)} items; "
          f"{len(best_any - covered)} covered by candidates that the cap left out")

    out = a.out_dir / f"{hero.name.lower()}-cobertura.jsonl.gz"
    if not a.dry_run and chosen:
        out.parent.mkdir(parents=True, exist_ok=True)
        # mtime=0 and no name in the header: the same content always gives the same bytes.
        with open(out, "wb") as raw, gzip.GzipFile("", "wb", 9, raw, mtime=0) as gz:
            for c in chosen:
                gz.write(gzip.decompress(c["gz"]))
        print(f"written: {out} ({out.stat().st_size} bytes)")

    report = cobertura.Report(hero)
    for c in chosen:
        report.add(out.name, {"coverage": c["coverage"]})
    # What was left out, with the universe of all the candidates.
    report.universe |= universe
    print("\nleft out:")
    for effect, kind, what in outside:
        name = hero.cards.get(effect, (effect,))[0]
        reached = "some candidate covered it, the cap cut it" if (effect, kind, what) in best_any \
            else "no candidate covered it"
        print(f"  {name} ({effect}): {kind} {what}  [{reached}]")
    summary = cobertura.summary(report)
    print(f"\n{hero.name}: {summary['completos']} of {summary['efeitos']} effects complete "
          f"in the chosen ones; {summary['itens_rodaram']} of {summary['itens']} items; "
          f"ultimate on: {'yes' if summary['ult'] else 'no'}")


if __name__ == "__main__":
    main()
