"""The status page's measures over a folder of generated games (B10 of `docs/pesquisa/bot-no-rust.md`).

For each side (Python's generator and Rust's), on the **same** games (those both folders
have, the seeds of `--so-de`), it prints: red and blue wins, rounds per game
(mean and median), move and value rows per game, and the status page's firm share
(`runs/scripts/status_page.py::firm_share`: of the first batch of 64 move rows of each
game, the fraction whose target has a favorite of 0.6 or more; the mean over the games, as the page does).

Usage (from the root of the repository):
  PYTHONHASHSEED=0 CUDA_VISIBLE_DEVICES= PYTHONPATH=<ref>/src \\
    <ref>/.venv/bin/python tools/conferencia/bot/medidas_geracao.py \\
      --pasta <output> [--so-de <another output> [--revisao-de <prefix>]] [--revisao <prefix>]
"""

import argparse
import json
import statistics
from pathlib import Path

import comum

comum.exigir_ambiente()


def partidas(raiz: Path) -> dict[str, Path]:
    return {
        d.name: d
        for pasta in ("train", "validation")
        if (raiz / pasta).is_dir()
        for d in sorted((raiz / pasta).iterdir())
        if d.is_dir() and not d.name.startswith(".") and (d / "meta.json").exists()
    }


def firme(pasta: Path) -> float | None:
    import numpy as np

    try:
        t = np.load(pasta / "policy-00000.npz")["policy_targets"]
    except (OSError, KeyError, ValueError):
        return None
    t = t[t.sum(1) > 0]
    return float((t.max(1) >= 0.6).mean()) if len(t) else None


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--pasta", type=Path, required=True)
    ap.add_argument("--so-de", type=Path, help="only the games that this other folder also has")
    ap.add_argument("--revisao", help="only the games recorded by this source revision")
    ap.add_argument("--revisao-de", help="in the --so-de folder, only those recorded by this source revision")
    args = ap.parse_args()
    jogos = partidas(args.pasta)
    if args.so_de:
        outras = partidas(args.so_de)
        if args.revisao_de:
            outras = {
                n: p
                for n, p in outras.items()
                if json.loads((p / "meta.json").read_text())
                .get("game", {})
                .get("source_revision", "")
                .startswith(args.revisao_de)
            }
        jogos = {n: p for n, p in jogos.items() if n in outras}
    vermelho = azul = 0
    rodadas, jogadas, valores, firmes, formatos = [], [], [], [], {}
    for nome, pasta in jogos.items():
        meta = json.loads((pasta / "meta.json").read_text())
        if args.revisao and not meta.get("game", {}).get("source_revision", "").startswith(args.revisao):
            continue
        vermelho += meta["winner"] == "RED"
        azul += meta["winner"] == "BLUE"
        rodadas.append(meta["rounds"])
        jogadas.append(meta["policy_rows"])
        valores.append(meta["value_rows"])
        formatos[nome[-3:]] = formatos.get(nome[-3:], 0) + 1
        if (f := firme(pasta)) is not None:
            firmes.append(f)
    n = len(rodadas)
    if not n:
        raise SystemExit("no games")
    print(f"{n} games {formatos}")
    print(f"  wins: red {vermelho} ({vermelho / n:.1%}), blue {azul} ({azul / n:.1%})")
    print(f"  rounds per game: mean {statistics.mean(rodadas):.2f}, median {statistics.median(rodadas)}")
    print(
        f"  rows per game: move {statistics.mean(jogadas):.1f}, value {statistics.mean(valores):.1f}"
        f" (total {sum(jogadas)} e {sum(valores)})"
    )
    print(f"  firm share (target >= 0.6 in the first 64 rows): {statistics.mean(firmes):.1%} of {len(firmes)} games")


if __name__ == "__main__":
    main()
