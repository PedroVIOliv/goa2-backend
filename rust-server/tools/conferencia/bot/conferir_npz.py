"""O lado Python da conferência do `.npz` do Rust (B6 de `docs/pesquisa/bot-no-rust.md`).

O Rust regrava (`bot/examples/regravar_npz.rs`) cada partida com `.npz` de `tests/fixtures/bot/train/`
e este script confere, com o Python da referência:
  1. `np.load`: as mesmas chaves, na mesma ordem, com o mesmo tipo e a mesma forma, e os arrays
     **idênticos** (`array_equal`, bit a bit nos `float32`) aos que o Python gravou;
  2. o `meta.json`: as mesmas chaves, na mesma ordem e com os mesmos valores (e, se sair igual, o
     mesmo texto);
  3. o leitor do treino (`NpzGame`, com a conferência dos digests de esquema): lê as partidas
     regravadas e entrega os mesmos lotes, pedaço a pedaço, que as originais;
  4. **um passo de treino** do `train_gen1_npz.py`, em CPU, sobre as partidas regravadas pelo Rust
     (uma delas fica de fora como validação).

Uso (da raiz do repositório; só CPU, nas cpus livres):
  PYTHONHASHSEED=0 CUDA_VISIBLE_DEVICES= PYTHONPATH=<ref>/src \\
    taskset -c 4-7,12-15 nice -n 19 <ref>/.venv/bin/python tools/conferencia/bot/conferir_npz.py \\
      --tmp <pasta temporária vazia> [--sem-treino]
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
        raise SystemExit(f"{original.name}: arquivos diferentes")
    tensores = 0
    for nome in arquivos:
        a, b = np.load(original / nome), np.load(regravado / nome)
        if list(a.keys()) != list(b.keys()):
            raise SystemExit(f"{original.name}/{nome}: chaves ou ordem diferentes")
        for chave in a.keys():
            x, y = a[chave], b[chave]
            if x.dtype != y.dtype or x.shape != y.shape or not np.array_equal(x, y):
                raise SystemExit(f"{original.name}/{nome}/{chave}: array diferente ({x.dtype}{x.shape} x {y.dtype}{y.shape})")
            if x.dtype.kind == "f" and x.tobytes() != y.tobytes():
                raise SystemExit(f"{original.name}/{nome}/{chave}: float32 difere nos bits")
            tensores += 1
    return len(arquivos), tensores


def conferir_meta(original: Path, regravado: Path) -> bool:
    ta, tb = (original / "meta.json").read_text(), (regravado / "meta.json").read_text()
    a, b = json.loads(ta), json.loads(tb)
    if list(a) != list(b) or a != b:
        raise SystemExit(f"{original.name}: meta.json difere")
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
                raise SystemExit(f"{original.name}: alvos ou pesos diferentes")
            for mesa in ("tokens", "relationships"):
                for tipo, ma in getattr(ba if cabeca == "policy_chunks" else ba.graph, mesa).items():
                    other = getattr(bb if cabeca == "policy_chunks" else bb.graph, mesa)[tipo]
                    if not all(torch.equal(getattr(ma, f), getattr(other, f)) for f in vars(ma)):
                        raise SystemExit(f"{original.name}: lote diferente em {mesa}/{tipo}")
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
    print("passo de treino:", " ".join(comando), flush=True)
    subprocess.run(comando, env=env, check=True, cwd=tmp)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--tmp", type=Path, required=True, help="pasta temporária vazia (fica com o regravado)")
    ap.add_argument("--sem-treino", action="store_true")
    args = ap.parse_args()
    if args.tmp.exists() and any(args.tmp.iterdir()):
        raise SystemExit(f"{args.tmp} não está vazia")
    args.tmp.mkdir(parents=True, exist_ok=True)
    comum.referencia()  # fixa GOA2_SOURCE_REVISION para o treino (o worktree da referência é só lido)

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
        f"{len(jogos)} partidas: {fatias} fatias e {tensores} tensores idênticos no np.load; meta.json igual "
        f"({iguais} também byte a byte); NpzGame leu {pedacos} pedaços iguais aos originais"
    )
    if not args.sem_treino:
        passo_de_treino(args.tmp, [regravado / j.name for j in jogos])


if __name__ == "__main__":
    main()
