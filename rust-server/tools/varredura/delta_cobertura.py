"""Coverage delta (part 2 of the sweep, from version 5): takes from the previous measurement the lines
that the new recordings executed, without redoing the 212 fixture runs and the hunt.

The whole measurement (`relatorio_cobertura.py`) needs the `coverage.py` data of all the recordings; the
delta only needs that of the new ones (the override games and batch C's cleanup probe), which is joined in the
`.coverage` with `coverage combine`. For each class 1 function of the previous JSON, the lines that are left
are the ones the previous measurement did not execute minus the ones the new data executed, and the count of
real lines (apart from the defense) is the usual one (`FileMap.defensive`, `FileMap.legacy`).

Usage (from the repo root, with the reference's Python, which has `coverage`):

  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/varredura/delta_cobertura.py \\
      --base $W/v4/cobertura.json --data $W/covnew/.coverage --rc $W/coveragerc-novo \\
      --out $W/v5/delta.md --json $W/v5/cobertura.json

To chain (version 6 from 5), `--de 5 --para 6`: starts from the `lines_v5`/`real_v5` of version 5's JSON
and writes `lines_v6`/`real_v6` (without `--de`, it starts from `lines`/`real`, as in version 5).
"""

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import relatorio_cobertura as rc  # noqa: E402


def parse_ranges(text):
    lines = set()
    for part in filter(None, text.split(",")):
        a, _, b = part.partition("-")
        lines.update(range(int(a), int(b or a) + 1))
    return lines


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--base", required=True, type=Path)
    ap.add_argument("--data", required=True, type=Path)
    ap.add_argument("--rc", required=True, type=Path)
    ap.add_argument("--out", type=Path)
    ap.add_argument("--json", type=Path)
    ap.add_argument("--de", type=int, default=4, help="the starting JSON's version (4: `lines`/`real`)")
    ap.add_argument("--para", type=int, default=5)
    a = ap.parse_args()
    lk, rk = ("lines", "real") if a.de == 4 else (f"lines_v{a.de}", f"real_v{a.de}")

    import coverage

    cov = coverage.Coverage(data_file=str(a.data), config_file=str(a.rc))
    cov.load()
    data = cov.get_data()
    base = json.loads(a.base.read_text())
    for f in base["funcs"]:  # the verdicts in `julgamentos.py` may have changed since the measurement
        f["class"], f["why"] = rc.classify(f)
    maps = {}
    before = after = 0
    changed, left = [], []
    for f in base["funcs"]:
        if f.get("class") != "1" or not f["missing"] or not f.get(rk):
            continue
        path = rc.SRC / f["file"]
        executed = set(data.lines(str(path)) or [])
        miss = parse_ranges(f[lk])
        now = miss - executed
        fm = maps.setdefault(f["file"], rc.FileMap(path))
        guard = sum(fm.defensive(n) or n in fm.legacy for n in now)
        real = len(now) - guard
        before += f[rk]
        after += real
        entry = {"file": f["file"], "func": f["func"], "before": f[rk], "after": real,
                 "lines": rc.ranges(now)}
        (changed if real != f[rk] else left).append(entry)
        f[f"lines_v{a.para}"], f[f"real_v{a.para}"] = entry["lines"], real
    out = [f"Class 1: {before} real lines in {sum(1 for f in base['funcs'] if f.get('class') == '1' and f.get(rk))} "
           f"functions (version {a.de}) -> {after} in {sum(1 for e in changed + left if e['after'])} (version {a.para}).", ""]
    out.append("| Function | Before | After | Remaining lines |")
    out.append("| --- | ---: | ---: | --- |")
    for e in sorted(changed, key=lambda e: (e["before"] - e["after"]), reverse=True):
        out.append(f"| `{e['file'].removeprefix('goa2/')}::{e['func']}` | {e['before']} | {e['after']} | {e['lines'] or '-'} |")
    text = "\n".join(out) + "\n"
    if a.out:
        a.out.parent.mkdir(parents=True, exist_ok=True)
        a.out.write_text(text)
    if a.json:
        a.json.parent.mkdir(parents=True, exist_ok=True)
        a.json.write_text(json.dumps(base))
    print(text)


if __name__ == "__main__":
    main()
