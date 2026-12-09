"""Compara as gravações de `fecho_partida.py` do servidor Python e do Rust, quadro a quadro, por conexão (F14).

Usa as regras de `comparar_sessoes.py` sem copiá-las: o arquivo é carregado como texto, sem a chamada
final de `main()`, e o `cmp_frame` dele confere cada par de quadros (a lista de diferenças permitidas,
a tradução dos ids sorteados pelo primeiro aparecimento, o `clock`, os eventos). A diferença daqui é só
o fluxo: uma partida inteira tem de 40 mil a 80 mil quadros de uns 100 KB, que não cabem na memória,
então cada conexão é lida em duas passadas (as assinaturas, depois os pares alinhados) em vez de
carregada inteira. O que `comparar_sessoes.py` confere por texto (`sonda.txt`) é conferido aqui linha a
linha.

Uso:
  python3 tools/servidor/fecho_comparar.py <pasta do Python> <pasta do Rust> [rótulo ...] [--paralelo N]

Cada pasta é a saída de `fecho_partida.py` (uma subpasta por partida). Sem rótulos compara todas as
partidas que existem nas duas. Código de saída 1 com qualquer diferença fora da lista da seção 7.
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
    """As funções de `comparar_sessoes.py` num espaço próprio (o arquivo chama `main()` no fim)."""
    src = open(COMPARADOR, encoding="utf-8").read().rstrip()
    if not src.endswith("\nmain()"):
        raise SystemExit("comparar_sessoes.py mudou: não termina mais em `main()`; ajuste fecho_comparar.py")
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
            differ(conn, os.path.exists(path_py), os.path.exists(path_rs), "conexão só de um lado (Python | Rust)")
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
                    differ(f"{conn} quadros {i1}..{i2} (Python) x {j1}..{j2} (Rust)", sig_a[i1:i2][:12],
                           sig_b[j1:j2][:12], "sequência de mensagens diferente")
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
    allow("ordem entre conexões diferentes: ignorada (cada conexão é comparada à parte)")

    # O texto das duas sondas, linha a linha (extensões negociadas, históricos, números da partida).
    linhas = []
    for d in (dir_py, dir_rs):
        with open(os.path.join(d, "sonda.txt"), encoding="utf-8") as f:
            linhas.append([ln.rstrip("\n") for ln in f])
    if linhas[0] != linhas[1]:
        for k, (x, y) in enumerate(zip(linhas[0], linhas[1])):
            if x != y:
                differ(f"sonda.txt linha {k + 1}", x[:300], y[:300], "texto da sonda")
        if len(linhas[0]) != len(linhas[1]):
            differ("sonda.txt", len(linhas[0]), len(linhas[1]), "número de linhas")
    else:
        ns["exercised"][f"linhas de sonda.txt iguais (extensões, históricos, contagens)"] += len(linhas[0])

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
        print(f"   Python: {py['decisoes']} decisões, {py['quadros']} quadros, {py['segundos']} s, fim {py['fase_final']} "
              f"{py['vencedor']}; desfazeres {py['desfazeres']}, recusas {py['recusas']}, rewinds {py['rewinds']}")
        print(f"   Rust:   {rs['decisoes']} decisões, {rs['quadros']} quadros, {rs['segundos']} s, fim {rs['fase_final']} "
              f"{rs['vencedor']}")
        print(f"   {r['conexoes']} conexões, {r['comparados']} pares de quadros comparados, "
              f"{len(r['diffs'])} diferenças fora da lista")
        for path, a, b, note in r["diffs"][:15]:
            print(f"   - {path}{': ' + note if note else ''}")
            print(f"       python: {short(a)}")
            print(f"       rust:   {short(b)}")
        if len(r["diffs"]) > 15:
            print(f"   ... e mais {len(r['diffs']) - 15}")
        soma_diffs += len(r["diffs"])
        if (py["decisoes"], py["fase_final"], py["vencedor"]) != (rs["decisoes"], rs["fase_final"], rs["vencedor"]):
            soma_diffs += 1
            print("   - o número de decisões, a fase final ou o vencedor não bate")
        for k, v in r["usadas"].items():
            usadas[k] = usadas.get(k, 0) + v
        for k, v in r["exercitado"].items():
            exercitado[k] = exercitado.get(k, 0) + v
    print("\n== diferenças permitidas usadas (lista da seção 7) ==")
    for name, n in sorted(usadas.items()):
        print(f"{n:7d}  {name}")
    print("\n== o que a comparação exercitou ==")
    for name, n in sorted(exercitado.items()):
        print(f"{n:7d}  {name}")
    print(f"\n== diferenças fora da lista: {soma_diffs} ({len(rotulos)} partidas) ==")
    sys.exit(1 if soma_diffs else 0)


if __name__ == "__main__":
    main()
