"""Delta da cobertura (parte 2 da varredura, a partir da versão 5): tira da medição anterior as linhas
que as gravações novas executaram, sem refazer as 212 execuções de fixtures e a caça.

A medição inteira (`relatorio_cobertura.py`) precisa do dado do `coverage.py` de todas as gravações; o
delta só precisa do das novas (as partidas de override e a sonda de limpeza do lote C), que se junta no
`.coverage` com `coverage combine`. Para cada função da classe 1 do JSON anterior, as linhas que sobram
são as que a medição anterior não executou menos as que o dado novo executou, e a conta de linhas
reais (fora a defesa) é a de sempre (`FileMap.defensive`, `FileMap.legacy`).

Uso (da raiz do repo, com o Python da referência, que tem o `coverage`):

  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/varredura/delta_cobertura.py \\
      --base $W/v4/cobertura.json --data $W/covnew/.coverage --rc $W/coveragerc-novo \\
      --out $W/v5/delta.md --json $W/v5/cobertura.json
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
    a = ap.parse_args()

    import coverage

    cov = coverage.Coverage(data_file=str(a.data), config_file=str(a.rc))
    cov.load()
    data = cov.get_data()
    base = json.loads(a.base.read_text())
    maps = {}
    before = after = 0
    changed, left = [], []
    for f in base["funcs"]:
        if f.get("class") != "1" or not f["missing"]:
            continue
        path = rc.SRC / f["file"]
        executed = set(data.lines(str(path)) or [])
        miss = parse_ranges(f["lines"])
        now = miss - executed
        fm = maps.setdefault(f["file"], rc.FileMap(path))
        guard = sum(fm.defensive(n) or n in fm.legacy for n in now)
        real = len(now) - guard
        before += f["real"]
        after += real
        entry = {"file": f["file"], "func": f["func"], "before": f["real"], "after": real,
                 "lines": rc.ranges(now)}
        (changed if real != f["real"] else left).append(entry)
        f["lines_v5"], f["real_v5"] = entry["lines"], real
    out = [f"Classe 1: {before} linhas reais em {sum(1 for f in base['funcs'] if f.get('class') == '1' and f['real'])} "
           f"funções (versão 4) -> {after} em {sum(1 for e in changed + left if e['after'])} (versão 5).", ""]
    out.append("| Função | Antes | Depois | Linhas que sobram |")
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
