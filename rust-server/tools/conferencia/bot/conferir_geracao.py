"""O lado Python da conferência do gerador do Rust (B10 de `docs/pesquisa/bot-no-rust.md`).

Compara duas pastas de saída do gerador, a do Python (`gen1_selfplay_npz --hybrid`) e a do Rust
(`gerar`), geradas com as mesmas sementes, o mesmo modelo e as mesmas opções:

  1. as partidas que as duas têm (`train/<semente>-<n>v<n>/`): o `meta.json` (as mesmas chaves, na
     mesma ordem e os mesmos valores, **menos** `game` e `game_id`, que carregam a revisão da fonte
     e os digests de configuração de cada gerador), com a lista de lances (`moves`, a nota do
     ensaio de cada upgrade inclusive) igual lance a lance;
  2. os `.npz`: as mesmas chaves na mesma ordem, o mesmo tipo e a mesma forma, e os arrays
     **idênticos** (`array_equal`, bit a bit nos `float32`, o alvo da jogada inclusive);
  3. onde uma partida difere, o primeiro lance diferente (com a vizinhança) e o primeiro tensor
     diferente, para dizer se é um empate apertado da busca (B9, prova 3) ou outra coisa;
  4. `--treino`: o leitor do treino (`NpzGame`, com a conferência dos digests de esquema) lê as
     partidas do Rust e **um punhado de passos de treino em CPU** (`train_gen1_npz.py`) roda sobre
     elas numa pasta própria, sem tocar na pasta do Rust.

Uso (da raiz do repositório; só CPU, nas cpus livres):
  PYTHONHASHSEED=0 CUDA_VISIBLE_DEVICES= PYTHONPATH=<ref>/src \\
    taskset -c <cpus> nice -n 19 <ref>/.venv/bin/python tools/conferencia/bot/conferir_geracao.py \\
      --python <saida do Python> --rust <saida do Rust> [--revisao <prefixo>] [--treino --tmp <pasta vazia>]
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
    return f"primeiro lance diferente: {quando} (Python {len(a)} lances, Rust {len(b)})\n" + "\n".join(linhas)


def diferenca_de_meta(a: dict, b: dict) -> list[str]:
    erros = []
    ka = [k for k in a if k not in IGNORADAS]
    kb = [k for k in b if k not in IGNORADAS]
    if ka != kb:
        erros.append(f"chaves do meta.json diferem: Python {ka} | Rust {kb}")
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
        erros.append(f"arquivos diferentes: Python {len(na)} | Rust {len(nb)} ({set(na) ^ set(nb)})")
    for nome in sorted(set(na) & set(nb)):
        x, y = np.load(a / nome), np.load(b / nome)
        arquivos += 1
        if list(x.keys()) != list(y.keys()):
            erros.append(f"{nome}: chaves ou ordem diferentes")
            continue
        for chave in x.keys():
            u, v = x[chave], y[chave]
            tensores += 1
            if u.dtype != v.dtype or u.shape != v.shape:
                erros.append(f"{nome}/{chave}: {u.dtype}{u.shape} x {v.dtype}{v.shape}")
            elif not np.array_equal(u, v) or (u.dtype.kind == "f" and u.tobytes() != v.tobytes()):
                onde = np.argwhere(u != v)
                erros.append(
                    f"{nome}/{chave}: {len(onde)} elementos diferem, o primeiro em {onde[0].tolist()}"
                    if len(onde)
                    else f"{nome}/{chave}: bits diferentes"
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
        raise SystemExit("o treino precisa de pelo menos 2 partidas do Rust (uma fica na validação)")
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
    ap.add_argument("--python", type=Path, required=True, help="saída do gerador do Python")
    ap.add_argument("--rust", type=Path, required=True, help="saída do gerador do Rust")
    ap.add_argument(
        "--revisao",
        help="só as partidas do Python gravadas por esta revisão da fonte (prefixo de "
        "`game.source_revision`); uma pasta de produção mistura revisões",
    )
    ap.add_argument("--treino", action="store_true", help="também o leitor e os passos de treino")
    ap.add_argument("--passos", type=int, default=3)
    ap.add_argument("--tmp", type=Path, help="pasta vazia para o treino")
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
    print(f"Python {len(py)} partidas, Rust {len(rs)}, em comum {len(comuns)}")
    iguais, diferentes, tensores = 0, [], 0
    for nome in comuns:
        erros = diferenca_de_meta(meta_de(py[nome]), meta_de(rs[nome]))
        _, n, mais = diferenca_de_arrays(py[nome], rs[nome])
        tensores += n
        erros += mais
        if erros:
            diferentes.append(nome)
            print(f"DIFERE {nome}:")
            for e in erros:
                print("  " + e.replace("\n", "\n  "))
        else:
            iguais += 1
    print(
        f"{iguais} de {len(comuns)} partidas idênticas (meta.json fora a identidade, lances e "
        f"{tensores} tensores bit a bit); diferem: {diferentes or 'nenhuma'}"
    )
    if args.treino:
        pedacos = sum(leitor_do_treino(d) for d in rs.values())
        print(f"NpzGame leu {pedacos} pedaços de {len(rs)} partidas do Rust")
        if args.tmp is None:
            raise SystemExit("--treino pede --tmp")
        if args.tmp.exists() and any(args.tmp.iterdir()):
            raise SystemExit(f"{args.tmp} não está vazia")
        args.tmp.mkdir(parents=True, exist_ok=True)
        passos_de_treino(args.tmp, args.rust, args.passos)
    if diferentes:
        sys.exit(1)


if __name__ == "__main__":
    main()
