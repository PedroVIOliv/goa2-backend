"""The Python side of the check of Rust's `.npz` (B6 of `docs/pesquisa/bot-no-rust.md`).

Rust re-records (`bot/examples/regravar_npz.rs`) each game with an `.npz` of `tests/fixtures/bot/train/`
and this script checks, with the reference Python:
  1. `np.load`: the same keys, in the same order, with the same type and the same shape, and the arrays
     **identical** (`array_equal`, bit for bit in the `float32`) to those Python recorded;
  2. the `meta.json`: the same keys, in the same order and with the same values (and, if it comes out equal, the
     same text);
  3. the training reader (`NpzGame`, with the schema digests check): reads the re-recorded
     games and hands over the same batches, chunk by chunk, as the originals;
  4. **one training step** of `train_gen1_npz.py`, on CPU, over the games re-recorded by Rust
     (one of them stays out as validation).

Usage (from the repo root; CPU only, on the free cpus):
  PYTHONHASHSEED=0 CUDA_VISIBLE_DEVICES= PYTHONPATH=<ref>/src \\
    taskset -c 4-7,12-15 nice -n 19 <ref>/.venv/bin/python tools/conferencia/bot/conferir_npz.py \\
      --tmp <empty temporary folder> [--sem-treino]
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

RAIZ = Path(__file__).resolve().parents[3]
MATERIAL = RAIZ / "tests" / "fixtures" / "bot" / "train"


def partidas() -> list[Path]:
    return sorted(d for d in MATERIAL.iterdir() if list(d.glob("*.npz")))


def regravar(destino: Path, jogos: list[Path]) -> None:
    env = {**os.environ, "PATH": f"{Path.home()}/.cargo/bin:{os.environ['PATH']}"}
    subprocess.run(
        ["cargo", "run", "--release", "-q", "-p", "goa2-bot", "--example", "regravar_npz", "--",
         str(destino), *map(str, jogos)],
        cwd=RAIZ, env=env, check=True,
    )


def conferir_arrays(original: Path, regravado: Path) -> tuple[int, int]:
    import numpy as np

    arquivos = sorted(p.name for p in original.glob("*.npz"))
    if arquivos != sorted(p.name for p in regravado.glob("*.npz")):
        raise SystemExit(f"{original.name}: different files")
    tensores = 0
    for nome in arquivos:
        a, b = np.load(original / nome), np.load(regravado / nome)
        if list(a.keys()) != list(b.keys()):
            raise SystemExit(f"{original.name}/{nome}: different keys or order")
        for chave in a.keys():
            x, y = a[chave], b[chave]
            if x.dtype != y.dtype or x.shape != y.shape or not np.array_equal(x, y):
                raise SystemExit(f"{original.name}/{nome}/{chave}: different array ({x.dtype}{x.shape} x {y.dtype}{y.shape})")
            if x.dtype.kind == "f" and x.tobytes() != y.tobytes():
                raise SystemExit(f"{original.name}/{nome}/{chave}: float32 differs in the bits")
            tensores += 1
    return len(arquivos), tensores


def conferir_meta(original: Path, regravado: Path) -> bool:
    ta, tb = (original / "meta.json").read_text(), (regravado / "meta.json").read_text()
    a, b = json.loads(ta), json.loads(tb)
    if list(a) != list(b) or a != b:
        raise SystemExit(f"{original.name}: meta.json differs")
    return ta == tb


def conferir_leitor(original: Path, regravado: Path) -> int:
    import torch

    from automata.runtime.effects import register_all_effects
    from automata.training.native_npz import NpzGame

    register_all_effects()
    pedacos = 0
    ja, jb = NpzGame(original), NpzGame(regravado)
    for cabeca in ("policy_chunks", "value_chunks"):
        for (ba, ta, wa), (bb, tb, wb) in zip(getattr(ja, cabeca)(), getattr(jb, cabeca)(), strict=True):
            if not (torch.equal(ta, tb) and torch.equal(wa, wb)):
                raise SystemExit(f"{original.name}: different targets or weights")
            for mesa in ("tokens", "relationships"):
                for tipo, ma in getattr(ba if cabeca == "policy_chunks" else ba.graph, mesa).items():
                    other = getattr(bb if cabeca == "policy_chunks" else bb.graph, mesa)[tipo]
                    if not all(torch.equal(getattr(ma, f), getattr(other, f)) for f in vars(ma)):
                        raise SystemExit(f"{original.name}: different batch at {mesa}/{tipo}")
            pedacos += 1
    return pedacos


def passo_de_treino(tmp: Path, jogos: list[Path]) -> None:
    raiz = tmp / "treino"
    for pasta, grupo in (("train", jogos[1:]), ("validation", jogos[:1])):
        (raiz / pasta).mkdir(parents=True)
        for j in grupo:
            shutil.copytree(j, raiz / pasta / j.name)
    env = {**os.environ, "GOA2_SOURCE_REVISION": os.environ["GOA2_SOURCE_REVISION"]}
    comando = [
        sys.executable, "-m", "automata.scripts.train_gen1_npz",
        "--data", str(raiz), "--out", str(tmp / "modelo"),
        "--steps", "1", "--chunks-per-step", "2", "--policy-share", "0.5", "--eval-chunks", "2",
        "--device", "cpu",
    ]
    print("training step:", " ".join(comando), flush=True)
    subprocess.run(comando, env=env, check=True, cwd=tmp)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--tmp", type=Path, required=True, help="empty temporary folder (keeps the re-recorded output)")
    ap.add_argument("--sem-treino", action="store_true")
    args = ap.parse_args()
    if args.tmp.exists() and any(args.tmp.iterdir()):
        raise SystemExit(f"{args.tmp} is not empty")
    args.tmp.mkdir(parents=True, exist_ok=True)
    comum.referencia()  # sets GOA2_SOURCE_REVISION for the training (the reference worktree is only read)

    jogos = partidas()
    regravado = args.tmp / "regravado"
    regravar(regravado, jogos)

    fatias = tensores = pedacos = iguais = 0
    for original in jogos:
        novo = regravado / original.name
        f, t = conferir_arrays(original, novo)
        fatias, tensores = fatias + f, tensores + t
        iguais += conferir_meta(original, novo)
        pedacos += conferir_leitor(original, novo)
    print(
        f"{len(jogos)} games: {fatias} slices and {tensores} identical tensors in np.load; meta.json equal "
        f"({iguais} also byte for byte); NpzGame read {pedacos} chunks equal to the originals"
    )
    if not args.sem_treino:
        passo_de_treino(args.tmp, [regravado / j.name for j in jogos])


if __name__ == "__main__":
    main()
