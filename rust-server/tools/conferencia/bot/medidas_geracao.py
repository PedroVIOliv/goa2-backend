"""As medidas da página de status sobre uma pasta de partidas geradas (B10 de `docs/pesquisa/bot-no-rust.md`).

Para cada lado (o gerador do Python e o do Rust), nas **mesmas** partidas (as que as duas pastas
têm, as sementes da `--so-de`), imprime: vitórias do vermelho e do azul, rodadas por partida
(média e mediana), linhas de jogada e de valor por partida, e a fatia firme da página de status
(`runs/scripts/status_page.py::firm_share`: da primeira leva de 64 linhas de jogada de cada
partida, a fração cujo alvo tem favorita de 0,6 ou mais; a média das partidas, como a página faz).

Uso (da raiz do repositório):
  PYTHONHASHSEED=0 CUDA_VISIBLE_DEVICES= PYTHONPATH=<ref>/src \\
    <ref>/.venv/bin/python tools/conferencia/bot/medidas_geracao.py \\
      --pasta <saida> [--so-de <outra saida> [--revisao-de <prefixo>]] [--revisao <prefixo>]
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
    ap.add_argument("--so-de", type=Path, help="só as partidas que esta outra pasta também tem")
    ap.add_argument("--revisao", help="só as partidas gravadas por esta revisão da fonte")
    ap.add_argument("--revisao-de", help="na pasta de --so-de, só as gravadas por esta revisão da fonte")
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
        raise SystemExit("nenhuma partida")
    print(f"{n} partidas {formatos}")
    print(f"  vitórias: vermelho {vermelho} ({vermelho / n:.1%}), azul {azul} ({azul / n:.1%})")
    print(f"  rodadas por partida: média {statistics.mean(rodadas):.2f}, mediana {statistics.median(rodadas)}")
    print(
        f"  linhas por partida: jogada {statistics.mean(jogadas):.1f}, valor {statistics.mean(valores):.1f}"
        f" (total {sum(jogadas)} e {sum(valores)})"
    )
    print(f"  fatia firme (alvo >= 0,6 nas primeiras 64 linhas): {statistics.mean(firmes):.1%} de {len(firmes)} partidas")


if __name__ == "__main__":
    main()
