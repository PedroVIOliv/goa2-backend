"""Regrava as partidas gravadas (`tests/fixtures/traces/*.jsonl.gz`) com o `trace_games.py`.

Cada fixture é um arquivo comprimido; as linhas de comando de cada uma ficam em `FIXTURES`
abaixo (as mesmas que estavam no topo do `trace_games.py`). Rode da raiz do repo; não precisa
do Python da referência, que o script chama sozinho (com `PYTHONHASHSEED=0`):

  taskset -c 4-7,12-15 nice -n 19 python3 tools/conferencia/regravar_fixtures.py
  python3 tools/conferencia/regravar_fixtures.py --only arien-brogan --out-dir /tmp/novas

`--only` (repetível) regrava só essas; `--out-dir` escreve em outro lugar (para conferir
antes de trocar as fixtures do repo; as `PENDENTES` vão para `<out-dir>/../traces-pendentes`). `--ref` aponta outra cópia da referência.
"""

import argparse
import gzip
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
REF = "/var/www/html/goa2/goa2-backend.wt/ludoroo-ai"  # commit dc95744


# Fixtures que ficam em `tests/fixtures/traces-pendentes/` (ao lado de `--out-dir`), fora da
# conferência, até o herói ter como ser jogado.
PENDENTES = {"razzle-brogan"}


def setup(map_name, red, blue, game_type="LONG"):
    """Só a criação da partida (sem jogar), sementes 1-4."""
    return ["--map", map_name, "--red", red, "--blue", blue, "--game-type", game_type,
            "--seeds", "1-4", "--max-rounds", "0"]


# nome do arquivo (sem `.jsonl.gz`) -> execuções do `trace_games.py`, gravadas em sequência no
# mesmo arquivo. A ordem dos argumentos não importa; a das execuções, sim.
FIXTURES = {
    "arien-brogan": [["--red", "Arien", "--blue", "Brogan", "--seeds", "1-3"]],
    "arien-brogan-4-13": [["--red", "Arien", "--blue", "Brogan", "--seeds", "4-13"]],
    "brogan-arien-quick": [["--red", "Brogan", "--blue", "Arien", "--game-type", "QUICK",
                            "--seeds", "1-5"]],
    "setups": [
        setup("across_the_river", "Arien,Wasp,Garrus,Bain", "Tigerclaw,Brogan,Silverarrow,Whisper"),
        setup("forgotten_island", "Arien,Wasp,Garrus", "Tigerclaw,Brogan,Silverarrow"),
        setup("magma_and_ice", "Arien,Wasp,Garrus,Bain,Gydion",
              "Tigerclaw,Brogan,Silverarrow,Whisper,Takahide"),
        setup("narrow_passages", "Bain,Whisper", "Min,Misa", "QUICK"),
        setup("vexing_cliffs_v2", "Snorri", "Ursafar", "QUICK"),
    ],
    # Os outros heróis contra o Brogan (forgotten_island, LONG), 2 sementes cada.
    "bain-brogan": [["--red", "Bain", "--blue", "Brogan", "--seeds", "1-2"]],
    "brynn-brogan": [["--red", "Brynn", "--blue", "Brogan", "--seeds", "1-2"]],
    "cordelia-brogan": [["--red", "Cordelia", "--blue", "Brogan", "--seeds", "1-2"]],
    "cutter-brogan": [["--red", "Cutter", "--blue", "Brogan", "--seeds", "1-2"]],
    "dodger-brogan": [["--red", "Dodger", "--blue", "Brogan", "--seeds", "1-2"]],
    "emmitt-brogan": [["--red", "Emmitt", "--blue", "Brogan", "--seeds", "1-2"]],
    "garrus-brogan": [["--red", "Garrus", "--blue", "Brogan", "--seeds", "1-2"]],
    "gydion-brogan": [["--red", "Gydion", "--blue", "Brogan", "--seeds", "1-2"]],
    "hanu-brogan": [["--red", "Hanu", "--blue", "Brogan", "--seeds", "1-2"]],
    "ignatia-brogan": [["--red", "Ignatia", "--blue", "Brogan", "--seeds", "1-2"]],
    "min-brogan": [["--red", "Min", "--blue", "Brogan", "--seeds", "1-2"]],
    "misa-brogan": [["--red", "Misa", "--blue", "Brogan", "--seeds", "1-2"]],
    "mortimer-brogan": [["--red", "Mortimer", "--blue", "Brogan", "--seeds", "1-2"]],
    "mrak-brogan": [["--red", "Mrak", "--blue", "Brogan", "--seeds", "1-2"]],
    "nebkher-brogan": [["--red", "NebKher", "--blue", "Brogan", "--seeds", "1-2"]],
    "rowenna-brogan": [["--red", "Rowenna", "--blue", "Brogan", "--seeds", "1-2"]],
    "sabina-brogan": [["--red", "Sabina", "--blue", "Brogan", "--seeds", "1-2"]],
    "silverarrow-brogan": [["--red", "Silverarrow", "--blue", "Brogan", "--seeds", "1-2"]],
    "snorri-brogan": [["--red", "Snorri", "--blue", "Brogan", "--seeds", "1-2"]],
    "swift-brogan": [["--red", "Swift", "--blue", "Brogan", "--seeds", "1-2"]],
    "takahide-brogan": [["--red", "Takahide", "--blue", "Brogan", "--seeds", "1-2"]],
    "tali-brogan": [["--red", "Tali", "--blue", "Brogan", "--seeds", "1-2"]],
    "tigerclaw-brogan": [["--red", "Tigerclaw", "--blue", "Brogan", "--seeds", "1-2"]],
    "trinkets-brogan": [["--red", "Trinkets", "--blue", "Brogan", "--seeds", "1-2"]],
    "ursafar-brogan": [["--red", "Ursafar", "--blue", "Brogan", "--seeds", "1-2"]],
    "wasp-brogan": [["--red", "Wasp", "--blue", "Brogan", "--seeds", "1-2"]],
    "whisper-brogan": [["--red", "Whisper", "--blue", "Brogan", "--seeds", "1-2"]],
    "widget-brogan": [["--red", "Widget", "--blue", "Brogan", "--seeds", "1-2"]],
    "wuk-brogan": [["--red", "Wuk", "--blue", "Brogan", "--seeds", "1-2"]],
    "xargatha-brogan": [["--red", "Xargatha", "--blue", "Brogan", "--seeds", "1-2"]],
    "razzle-brogan": [["--red", "Razzle", "--blue", "Brogan", "--seeds", "1-2"]],
    # ACRESCENTAR AQUI as fixtures dos heróis novos, uma linha por arquivo, por exemplo:
    # "<heroi>-brogan": [["--red", "<Heroi>", "--blue", "Brogan", "--seeds", "1-2"]],
}


def regravar(name, runs, ref, out_dir):
    env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": f"{ref}/src"}
    script = REPO / "tools/conferencia/trace_games.py"
    final = (out_dir.parent / "traces-pendentes" if name in PENDENTES else out_dir) / f"{name}.jsonl.gz"
    final.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        parts = []
        for i, args in enumerate(runs):
            part = Path(tmp) / f"{i}.jsonl"
            subprocess.run([f"{ref}/.venv/bin/python", script, *args, "--out", part],
                           env=env, cwd=REPO, check=True, stdout=subprocess.DEVNULL)
            parts.append(part)
        # mtime=0 e sem nome no cabeçalho: o mesmo conteúdo dá sempre os mesmos bytes.
        with open(final, "wb") as raw, gzip.GzipFile("", "wb", 9, raw, mtime=0) as gz:
            for part in parts:
                with open(part, "rb") as f:
                    shutil.copyfileobj(f, gz)
    print(f"{name}: {final.stat().st_size} bytes", flush=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--only", action="append", choices=sorted(FIXTURES), help="regrava só esta")
    ap.add_argument("--out-dir", type=Path, default=REPO / "tests/fixtures/traces")
    ap.add_argument("--ref", default=REF)
    a = ap.parse_args()
    a.out_dir.mkdir(parents=True, exist_ok=True)
    for name in a.only or FIXTURES:
        regravar(name, FIXTURES[name], a.ref, a.out_dir)


if __name__ == "__main__":
    sys.exit(main())
