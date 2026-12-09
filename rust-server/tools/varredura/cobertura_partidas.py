"""Runs Python's game recorder under `coverage.py`: the fixtures and a sample of the hunt.

Part 2 of the sweep (`docs/varredura-python.md`). It records no fixture at all: each run of
`trace_games.py` writes to a temporary and what stays is the coverage data (`parallel = True`, one
file per process), which `relatorio_cobertura.py` joins and reads. Nothing is installed in the reference's
`.venv`: the `coverage` that is already there runs as `python -m coverage run`.

Usage (from the repo root; `$W` is the working folder, outside the repo; at most 4 processes, on the free
cpus of the work PC):

  W=/home/jonathan/.claude/jobs/fb16804f/tmp/f15
  taskset -c 4-7,12-15 nice -n 19 python3 tools/varredura/cobertura_partidas.py fixtures --work $W --jobs 3
  taskset -c 4-7,12-15 nice -n 19 python3 tools/varredura/cobertura_partidas.py caca --work $W \\
      --jobs 3 --seed-base 900 --por-mapa 200

- `fixtures`: the same runs as `tools/conferencia/regravar_fixtures.py` (imports `FIXTURES`
  from there, with the views on as in the original), plus `gravar_empurrao.py` and, since version 4,
  the games of every fixture in `tests/fixtures/traces/` that `FIXTURES` does not list (the
  `<hero>-cobertura` ones and the `situacoes-*` ones: the recipe comes from the fixture's own header).
- `caca`: seeded drawn games (`--seed-base`), `--por-mapa` per map, on the 6 maps, with
  the ready heroes (without Cordelia), the 4 players of `--agent`, quick and long game. Tables
  from 1x1 to 3x3 on the one-lane maps and up to 5x5 on the two-lane ones. Without views (like the original hunt).
- Each run done stays in `<work>/feito.txt`; running again resumes from where it stopped.
- Coverage data in `<work>/cov/`; `rc` in `<work>/coveragerc` (created if missing).
"""

import argparse
import concurrent.futures
import importlib.util
import os
import random
import re
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
REF = "/var/www/html/goa2/goa2-backend.wt/ludoroo-ai"  # commit dc95744

MAPS = {  # map -> maximum team size (the two-lane ones accept 4 and 5)
    "forgotten_island": 3, "narrow_passages": 3, "vexing_cliffs": 3, "vexing_cliffs_v2": 3,
    "magma_and_ice": 5, "across_the_river": 5,
}
AGENTS = ("random", "primary", "close", "group")


def load_fixtures():
    spec = importlib.util.spec_from_file_location(
        "regravar_fixtures", REPO / "tools/conferencia/regravar_fixtures.py")
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def ready_heroes():
    """Rust's ready heroes, in the order of `HEROES` (without Cordelia, who is beta)."""
    text = (REPO / "src/effects/mod.rs").read_text()
    names = re.findall(r'\("(\w+)_effects", &\w+::\w+, true\)', text)
    out = []
    for n in names:
        # `NebKher` is the only name that is not just the first letter capitalized.
        out.append({"nebkher": "NebKher"}.get(n, n.capitalize()))
    return out


def jobs_sem_receita(rf):
    """The games of the fixtures in `tests/fixtures/traces/` that `regravar_fixtures.FIXTURES` does not list.

    Today they are the `<hero>-cobertura` ones from batch 3 onwards, which entered the repo without the recipe: the
    command line comes from the header of each game in the file (map, teams, type, seed and player).
    """
    import gzip
    import json
    jobs = []
    for path in sorted((REPO / "tests/fixtures/traces").glob("*.jsonl.gz")):
        name = path.name.removesuffix(".jsonl.gz")
        if name in rf.FIXTURES:
            continue
        with gzip.open(path, "rt") as f:
            for i, line in enumerate(f):
                g = json.loads(line)["game"]
                args = ["--map", g["map"], "--red", ",".join(g["red"]), "--blue", ",".join(g["blue"]),
                        "--game-type", g["game_type"], "--seeds", str(g["seed"])]
                if g.get("agent") and g["agent"] != "random":
                    args += ["--agent", g["agent"]]
                jobs.append((f"fix:{name}:{i}", [*args, *rf.VIEWS_ARGS]))
    return jobs


def jobs_fixtures():
    rf = load_fixtures()
    jobs = []
    for name, runs in rf.FIXTURES.items():
        views = [] if name in rf.SEM_VISAO else rf.VIEWS_ARGS
        for i, args in enumerate(runs):
            jobs.append((f"fix:{name}:{i}", [*args, *views]))
    return jobs + jobs_sem_receita(rf)


def jobs_caca(seed_base, por_mapa, seeds_per=2):
    heroes = ready_heroes()
    rng = random.Random(seed_base)
    jobs = []
    for map_name, cap in MAPS.items():
        games = 0
        while games < por_mapa:
            reds, blues = rng.randint(1, cap), rng.randint(1, cap)
            if reds + blues > len(heroes):
                continue
            pick = rng.sample(heroes, reds + blues)
            agent = AGENTS[len(jobs) % 4]
            game_type = "QUICK" if (len(jobs) // 4) % 2 else "LONG"
            seeds = f"{seed_base}-{seed_base + seeds_per - 1}"
            jobs.append((f"caca:{map_name}:{len(jobs)}", [
                "--map", map_name, "--red", ",".join(pick[:reds]), "--blue", ",".join(pick[reds:]),
                "--game-type", game_type, "--agent", agent, "--seeds", seeds, "--no-coverage"]))
            games += seeds_per
    return jobs


def ensure_rc(work):
    rc = work / "coveragerc"
    if not rc.exists():
        rc.write_text(
            f"[run]\nparallel = True\ndata_file = {work}/cov/.coverage\n"
            f"source = {REF}/src/goa2\nbranch = False\ncore = sysmon\n")
    (work / "cov").mkdir(parents=True, exist_ok=True)
    return rc


def run_one(job, work, rc):
    key, args = job
    script, args = REPO / "tools/conferencia/trace_games.py", list(args)
    if args[:1] == ["--empurrao"]:
        script, args = REPO / "tools/conferencia/gravar_empurrao.py", []
    elif args[:1] == ["--situacoes"]:
        script, args = REPO / "tools/conferencia/gravar_situacoes.py", ["--tema", args[1]]
    env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": f"{REF}/src",
           "PYTHONDONTWRITEBYTECODE": "1"}
    with tempfile.TemporaryDirectory(prefix="game-", dir=work) as tmp:
        out = Path(tmp) / "output.jsonl"
        cmd = [f"{REF}/.venv/bin/python", "-m", "coverage", "run", f"--rcfile={rc}",
               str(script), *args, "--out", str(out)]
        t0 = time.perf_counter()
        proc = subprocess.run(cmd, env=env, cwd=REPO, stdout=subprocess.DEVNULL,
                              stderr=subprocess.PIPE, text=True)
    return key, proc.returncode, time.perf_counter() - t0, (proc.stderr or "").strip()


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("modo", choices=("fixtures", "caca"))
    ap.add_argument("--work", type=Path, required=True)
    ap.add_argument("--jobs", type=int, default=3)
    ap.add_argument("--seed-base", type=int, default=900)
    ap.add_argument("--por-mapa", type=int, default=200)
    a = ap.parse_args()
    work = a.work.resolve()
    rc = ensure_rc(work)
    jobs = jobs_fixtures() if a.modo == "fixtures" else jobs_caca(a.seed_base, a.por_mapa)
    done_file = work / "feito.txt"
    done = set(done_file.read_text().split("\n")) if done_file.exists() else set()
    todo = [j for j in jobs if j[0] not in done]
    print(f"{a.modo}: {len(jobs)} runs, {len(todo)} to do, {a.jobs} in parallel", flush=True)
    lock = threading.Lock()
    failed = 0
    with concurrent.futures.ThreadPoolExecutor(a.jobs) as pool:
        futures = [pool.submit(run_one, j, work, rc) for j in todo]
        for n, fut in enumerate(concurrent.futures.as_completed(futures), 1):
            key, code, secs, err = fut.result()
            with lock:
                if code == 0:
                    with open(done_file, "a") as f:
                        f.write(key + "\n")
                else:
                    # Python may blow up on a table (NebKher with the topology: defect 7).
                    failed += 1
                    last = err.splitlines()[-1][:160] if err else "?"
                    with open(work / "falhou.txt", "a") as f:
                        f.write(f"{key}\t{last}\n")
                print(f"[{n}/{len(todo)}] {key} {'ok' if code == 0 else 'FAILED'} {secs:.0f}s",
                      flush=True)
    print(f"end: {len(todo) - failed} ok, {failed} failed", flush=True)


if __name__ == "__main__":
    sys.exit(main())
