"""The Python side of the Rust generator's check (B10 of `docs/pesquisa/bot-no-rust.md`).

Compares two generator output folders, Python's (`gen1_selfplay_npz --hybrid`) and Rust's
(`gerar`), generated with the same seeds, the same model and the same options:

  1. the games both have (`train/<seed>-<n>v<n>/`): the `meta.json` (the same keys, in the
     same order and the same values, **except** `game` and `game_id`, which carry the source revision
     and the configuration digests of each generator), with the list of moves (`moves`, the upgrade
     rehearsal's score included) equal move by move;
  2. the `.npz` files: the same keys in the same order, the same type and the same shape, and the arrays
     **identical** (`array_equal`, bit for bit in the `float32`, the move target included);
  3. where a game differs, the first different move (with the neighborhood) and the first different
     tensor, to say whether it is a tight search tie (B9, proof 3) or something else;
  4. `--treino`: the training reader (`NpzGame`, with the schema digests check) reads the
     Rust games and **a handful of CPU training steps** (`train_gen1_npz.py`) run over
     them in a folder of their own, without touching the Rust folder.

Usage (from the repo root; CPU only, on the free cpus):
  PYTHONHASHSEED=0 CUDA_VISIBLE_DEVICES= PYTHONPATH=<ref>/src \\
    taskset -c <cpus> nice -n 19 <ref>/.venv/bin/python tools/conferencia/bot/conferir_geracao.py \\
      --python <Python output> --rust <Rust output> [--revisao <prefix>] [--treino --tmp <empty folder>]
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
from pathlib import Path

import comum

comum.exigir_ambiente()

IGNORADAS = ("game", "game_id")


def partidas(raiz: Path) -> dict[str, Path]:
    return {
        d.name: d
        for pasta in ("train", "validation")
        if (raiz / pasta).is_dir()
        for d in sorted((raiz / pasta).iterdir())
        if d.is_dir() and not d.name.startswith(".") and (d / "meta.json").exists()
    }


def meta_de(pasta: Path) -> dict:
    return json.loads((pasta / "meta.json").read_text())


def resumir(lance) -> str:
    return json.dumps(lance, ensure_ascii=False)[:200]


def diferenca_de_lances(a: list, b: list) -> str | None:
    quando = next((i for i, (x, y) in enumerate(zip(a, b, strict=False)) if x != y), None)
    if quando is None:
        if len(a) == len(b):
            return None
        quando = min(len(a), len(b))
    vizinhos = range(max(0, quando - 2), quando + 2)
    linhas = [
        f"    lance {i}: Python {resumir(a[i]) if i < len(a) else '-'}"
        f" | Rust {resumir(b[i]) if i < len(b) else '-'}"
        for i in vizinhos
    ]
    return f"first different move: {quando} (Python {len(a)} moves, Rust {len(b)})\n" + "\n".join(linhas)


def diferenca_de_meta(a: dict, b: dict) -> list[str]:
    erros = []
    ka = [k for k in a if k not in IGNORADAS]
    kb = [k for k in b if k not in IGNORADAS]
    if ka != kb:
        erros.append(f"meta.json keys differ: Python {ka} | Rust {kb}")
    for k in ka:
        if k == "moves" or k not in b:
            continue
        if a[k] != b[k]:
            erros.append(f"meta[{k!r}]: Python {a[k]!r} | Rust {b[k]!r}")
    if "moves" in a and "moves" in b:
        if (d := diferenca_de_lances(a["moves"], b["moves"])) is not None:
            erros.append(d)
    return erros


def diferenca_de_arrays(a: Path, b: Path) -> tuple[int, int, list[str]]:
    import numpy as np

    erros, arquivos, tensores = [], 0, 0
    na = sorted(p.name for p in a.glob("*.npz"))
    nb = sorted(p.name for p in b.glob("*.npz"))
    if na != nb:
        erros.append(f"different files: Python {len(na)} | Rust {len(nb)} ({set(na) ^ set(nb)})")
    for nome in sorted(set(na) & set(nb)):
        x, y = np.load(a / nome), np.load(b / nome)
        arquivos += 1
        if list(x.keys()) != list(y.keys()):
            erros.append(f"{nome}: different keys or order")
            continue
        for chave in x.keys():
            u, v = x[chave], y[chave]
            tensores += 1
            if u.dtype != v.dtype or u.shape != v.shape:
                erros.append(f"{nome}/{chave}: {u.dtype}{u.shape} x {v.dtype}{v.shape}")
            elif not np.array_equal(u, v) or (u.dtype.kind == "f" and u.tobytes() != v.tobytes()):
                onde = np.argwhere(u != v)
                erros.append(
                    f"{nome}/{chave}: {len(onde)} elements differ, the first at {onde[0].tolist()}"
                    if len(onde)
                    else f"{nome}/{chave}: different bits"
                )
            if len(erros) >= 4:
                return arquivos, tensores, erros
    return arquivos, tensores, erros


def leitor_do_treino(pasta: Path) -> int:
    from automata.runtime.effects import register_all_effects
    from automata.training.native_npz import NpzGame

    register_all_effects()
    jogo = NpzGame(pasta)
    pedacos = 0
    for cabeca in ("policy_chunks", "value_chunks"):
        for _ in getattr(jogo, cabeca)():
            pedacos += 1
    return pedacos


def passos_de_treino(tmp: Path, rust: Path, passos: int) -> None:
    raiz = tmp / "treino"
    jogos = sorted(partidas(rust).values(), key=lambda p: p.name)
    if len(jogos) < 2:
        raise SystemExit("training needs at least 2 Rust games (one stays for validation)")
    for pasta, grupo in (("train", jogos[1:]), ("validation", jogos[:1])):
        (raiz / pasta).mkdir(parents=True)
        for j in grupo:
            shutil.copytree(j, raiz / pasta / j.name)
    comando = [
        sys.executable, "-m", "automata.scripts.train_gen1_npz",
        "--data", str(raiz), "--out", str(tmp / "modelo"),
        "--steps", str(passos), "--chunks-per-step", "2", "--policy-share", "0.5",
        "--eval-chunks", "2", "--device", "cpu",
    ]
    print("treino:", " ".join(comando), flush=True)
    subprocess.run(comando, env={**os.environ}, check=True, cwd=tmp)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--python", type=Path, required=True, help="output of Python's generator")
    ap.add_argument("--rust", type=Path, required=True, help="output of Rust's generator")
    ap.add_argument(
        "--revisao",
        help="only the Python games recorded by this source revision (prefix of "
        "`game.source_revision`); a production folder mixes revisions",
    )
    ap.add_argument("--treino", action="store_true", help="also the reader and the training steps")
    ap.add_argument("--passos", type=int, default=3)
    ap.add_argument("--tmp", type=Path, help="empty folder for the training")
    args = ap.parse_args()
    comum.referencia()

    py, rs = partidas(args.python), partidas(args.rust)
    comuns = sorted(set(py) & set(rs))
    if args.revisao:
        comuns = [
            n
            for n in comuns
            if meta_de(py[n]).get("game", {}).get("source_revision", "").startswith(args.revisao)
        ]
    print(f"Python {len(py)} games, Rust {len(rs)}, in common {len(comuns)}")
    iguais, diferentes, tensores = 0, [], 0
    for nome in comuns:
        erros = diferenca_de_meta(meta_de(py[nome]), meta_de(rs[nome]))
        _, n, mais = diferenca_de_arrays(py[nome], rs[nome])
        tensores += n
        erros += mais
        if erros:
            diferentes.append(nome)
            print(f"DIFFERS {nome}:")
            for e in erros:
                print("  " + e.replace("\n", "\n  "))
        else:
            iguais += 1
    print(
        f"{iguais} of {len(comuns)} identical games (meta.json except the identity, moves and "
        f"{tensores} tensors bit for bit); differ: {diferentes or 'none'}"
    )
    if args.treino:
        pedacos = sum(leitor_do_treino(d) for d in rs.values())
        print(f"NpzGame read {pedacos} chunks of {len(rs)} Rust games")
        if args.tmp is None:
            raise SystemExit("--treino needs --tmp")
        if args.tmp.exists() and any(args.tmp.iterdir()):
            raise SystemExit(f"{args.tmp} is not empty")
        args.tmp.mkdir(parents=True, exist_ok=True)
        passos_de_treino(args.tmp, args.rust, args.passos)
    if diferentes:
        sys.exit(1)


if __name__ == "__main__":
    main()
