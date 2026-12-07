"""Regrava as partidas gravadas (`tests/fixtures/traces/*.jsonl.gz`) com o `trace_games.py`.

Cada fixture é um arquivo comprimido; as linhas de comando de cada uma ficam em `FIXTURES`
abaixo (as mesmas que estavam no topo do `trace_games.py`). Rode da raiz do repo; não precisa
do Python da referência, que o script chama sozinho (com `PYTHONHASHSEED=0`):

  taskset -c 4-7,12-15 nice -n 19 python3 tools/conferencia/regravar_fixtures.py
  python3 tools/conferencia/regravar_fixtures.py --only arien-brogan --out-dir /tmp/novas

`--only` (repetível) regrava só essas; `--out-dir` escreve em outro lugar (para conferir
antes de trocar as fixtures do repo). `--ref` aponta outra cópia da referência.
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
    # ACRESCENTAR AQUI as fixtures dos heróis novos, uma linha por arquivo, por exemplo:
    # "<heroi>-brogan": [["--red", "<Heroi>", "--blue", "Brogan", "--seeds", "1-3"]],
}


def regravar(name, runs, ref, out_dir):
    env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": f"{ref}/src"}
    script = REPO / "tools/conferencia/trace_games.py"
    final = out_dir / f"{name}.jsonl.gz"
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
