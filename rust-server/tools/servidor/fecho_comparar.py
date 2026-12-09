"""Compares the recordings of `fecho_partida.py` from the Python and Rust servers, frame by frame, per connection (F14).

Uses the rules of `comparar_sessoes.py` without copying them: the file is loaded as text, without the final
call to `main()`, and its `cmp_frame` checks each pair of frames (the list of allowed differences,
the translation of drawn ids by first appearance, the `clock`, the events). The difference here is only
the flow: a whole game has 40 thousand to 80 thousand frames of about 100 KB, which do not fit in memory,
so each connection is read in two passes (the signatures, then the aligned pairs) instead of
loaded whole. What `comparar_sessoes.py` checks by text (`sonda.txt`) is checked here line by
line.

Usage:
  python3 tools/servidor/fecho_comparar.py <Python folder> <Rust folder> [label ...] [--paralelo N]

Each folder is the output of `fecho_partida.py` (one subfolder per game). Without labels it compares all the
games that exist on both. Exit code 1 with any difference outside the section 7 list.
"""

import argparse
import gzip
import json
import os
import re
import sys
from concurrent.futures import ProcessPoolExecutor
from difflib import SequenceMatcher

COMPARADOR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "comparar_sessoes.py")
SIG = re.compile(r'"sig":"((?:[^"\\]|\\.)*)"')


def carregar_comparador():
    """The functions of `comparar_sessoes.py` in a namespace of their own (the file calls `main()` at the end)."""
    src = open(COMPARADOR, encoding="utf-8").read().rstrip()
    if not src.endswith("\nmain()"):
        raise SystemExit("comparar_sessoes.py changed: it no longer ends in `main()`; adjust fecho_comparar.py")
    ns = {"__name__": "comparar_sessoes", "__file__": COMPARADOR}
    exec(compile(src[: -len("main()")], COMPARADOR, "exec"), ns)  # noqa: S102
    return ns


def assinaturas(path):
    out = []
    with gzip.open(path, "rt", encoding="utf-8") as f:
        for line in f:
            m = SIG.search(line[:400])
            out.append(json.loads(f'"{m.group(1)}"') if m else "?")
    return out


def quadros(path):
    with gzip.open(path, "rt", encoding="utf-8") as f:
        for line in f:
            yield json.loads(line)


def comparar_jogo(args):
    pasta_py, pasta_rs, rotulo = args
    ns = carregar_comparador()
    differ, allow = ns["differ"], ns["allow"]
    dir_py, dir_rs = os.path.join(pasta_py, rotulo), os.path.join(pasta_rs, rotulo)
    nomes = lambda d: {f[: -len(".jsonl.gz")] for f in os.listdir(d) if f.endswith(".jsonl.gz")}  # noqa: E731
    total = compared = 0
    conns = sorted(nomes(dir_py) | nomes(dir_rs))
    for conn in conns:
        path_py, path_rs = (os.path.join(d, f"{conn}.jsonl.gz") for d in (dir_py, dir_rs))
        if not (os.path.exists(path_py) and os.path.exists(path_rs)):
            differ(conn, os.path.exists(path_py), os.path.exists(path_rs), "connection on one side only (Python | Rust)")
            continue
        sig_a, sig_b = assinaturas(path_py), assinaturas(path_rs)
        total += len(sig_a)
        ns["state"]["rewound"] = False
        if sig_a == sig_b:
            pares = [(i, i) for i in range(len(sig_a))]
        else:
            pares = []
            for tag, i1, i2, j1, j2 in SequenceMatcher(None, sig_a, sig_b, autojunk=False).get_opcodes():
                if tag == "equal":
                    pares += list(zip(range(i1, i2), range(j1, j2)))
                else:
                    differ(f"{conn} frames {i1}..{i2} (Python) x {j1}..{j2} (Rust)", sig_a[i1:i2][:12],
                           sig_b[j1:j2][:12], "different message sequence")
        it_a, it_b = quadros(path_py), quadros(path_rs)
        ia = ib = -1
        fa = fb = None
        family = None
        for i, j in pares:
            while ia < i:
                fa = next(it_a)
                ia += 1
            while ib < j:
                fb = next(it_b)
                ib += 1
            ns["cmp_frame"](f"{conn}#{i}", fa, fb, False, False)
            compared += 1
            msg = fa.get("msg") or {}
            if fa["dir"] == "recv" and msg.get("type") == "OVERRIDE_PROPOSED":
                family = msg.get("family")
            elif fa["dir"] == "recv" and msg.get("type") == "OVERRIDE_RESOLVED" and msg.get("outcome") == "applied":
                ns["state"]["rewound"] = ns["state"]["rewound"] or family == "rewind"
    allow("order between different connections: ignored (each connection is compared on its own)")

    # The text of the two probes, line by line (negotiated extensions, histories, game numbers).
    linhas = []
    for d in (dir_py, dir_rs):
        with open(os.path.join(d, "sonda.txt"), encoding="utf-8") as f:
            linhas.append([ln.rstrip("\n") for ln in f])
    if linhas[0] != linhas[1]:
        for k, (x, y) in enumerate(zip(linhas[0], linhas[1])):
            if x != y:
                differ(f"sonda.txt line {k + 1}", x[:300], y[:300], "probe text")
        if len(linhas[0]) != len(linhas[1]):
            differ("sonda.txt", len(linhas[0]), len(linhas[1]), "number of lines")
    else:
        ns["exercised"]["equal sonda.txt lines (extensions, histories, counts)"] += len(linhas[0])

    info = {}
    for lado, d in (("py", dir_py), ("rs", dir_rs)):
        with open(os.path.join(d, "jogo.json"), encoding="utf-8") as f:
            info[lado] = json.load(f)
    return {
        "rotulo": rotulo, "conexoes": len(conns), "quadros_py": total, "comparados": compared,
        "diffs": ns["diffs"], "usadas": dict(ns["used"]), "exercitado": dict(ns["exercised"]),
        "info": info,
    }


def short(value, n=160):
    text = json.dumps(value, ensure_ascii=False)
    return text if len(text) <= n else text[: n - 3] + "..."


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("pasta_python")
    ap.add_argument("pasta_rust")
    ap.add_argument("rotulos", nargs="*")
    ap.add_argument("--paralelo", type=int, default=2)
    args = ap.parse_args()
    existe = lambda d: {n for n in os.listdir(d) if os.path.isdir(os.path.join(d, n))}  # noqa: E731
    rotulos = args.rotulos or sorted(existe(args.pasta_python) & existe(args.pasta_rust))
    trabalhos = [(args.pasta_python, args.pasta_rust, r) for r in rotulos]
    if args.paralelo > 1 and len(trabalhos) > 1:
        with ProcessPoolExecutor(max_workers=args.paralelo) as pool:
            resultados = list(pool.map(comparar_jogo, trabalhos))
    else:
        resultados = [comparar_jogo(t) for t in trabalhos]

    soma_diffs = 0
    usadas, exercitado = {}, {}
    for r in resultados:
        py, rs = r["info"]["py"], r["info"]["rs"]
        print(f"== {r['rotulo']}: {py['setup']['map']} {len(py['setup']['red'])}x{len(py['setup']['blue'])} "
              f"{py['setup']['type']} ==")
        print(f"   Python: {py['decisoes']} decisions, {py['quadros']} frames, {py['segundos']} s, end {py['fase_final']} "
              f"{py['vencedor']}; undos {py['desfazeres']}, refusals {py['recusas']}, rewinds {py['rewinds']}")
        print(f"   Rust:   {rs['decisoes']} decisions, {rs['quadros']} frames, {rs['segundos']} s, end {rs['fase_final']} "
              f"{rs['vencedor']}")
        print(f"   {r['conexoes']} connections, {r['comparados']} frame pairs compared, "
              f"{len(r['diffs'])} differences outside the list")
        for path, a, b, note in r["diffs"][:15]:
            print(f"   - {path}{': ' + note if note else ''}")
            print(f"       python: {short(a)}")
            print(f"       rust:   {short(b)}")
        if len(r["diffs"]) > 15:
            print(f"   ... and {len(r['diffs']) - 15} more")
        soma_diffs += len(r["diffs"])
        if (py["decisoes"], py["fase_final"], py["vencedor"]) != (rs["decisoes"], rs["fase_final"], rs["vencedor"]):
            soma_diffs += 1
            print("   - the number of decisions, the final phase or the winner does not match")
        for k, v in r["usadas"].items():
            usadas[k] = usadas.get(k, 0) + v
        for k, v in r["exercitado"].items():
            exercitado[k] = exercitado.get(k, 0) + v
    print("\n== allowed differences used (section 7 list) ==")
    for name, n in sorted(usadas.items()):
        print(f"{n:7d}  {name}")
    print("\n== what the comparison exercised ==")
    for name, n in sorted(exercitado.items()):
        print(f"{n:7d}  {name}")
    print(f"\n== differences outside the list: {soma_diffs} ({len(rotulos)} games) ==")
    sys.exit(1 if soma_diffs else 0)


if __name__ == "__main__":
    main()
