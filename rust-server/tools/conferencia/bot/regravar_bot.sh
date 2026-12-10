#!/usr/bin/env bash
# Re-records all the bot's material (B0) in `tests/fixtures/bot/`, with the reference Python.
#
#   tools/conferencia/bot/regravar_bot.sh <empty temporary folder> [<reference folder>]
#
# CPU only, `PYTHONHASHSEED=0`, on the free cpus (`taskset -c 4-7,12-15 nice -n 19`). Runs the
# recorders in order; the rule of thumb, the search with the network, the material one and the random bot run
# together (4 processes). Takes about 20 minutes. The result has to come out equal to what is already versioned
# (clean `git status`): it is the proof that the recording is reproducible. If the reference moved, its
# commit changes in every file, and all the material must be re-recorded together, never a single file.
set -euo pipefail

tmp=${1:?empty temporary folder}
export REF=${2:-${REF:-/var/www/html/goa2/goa2-backend.wt/ludoroo-ai}}
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
dest=$repo/tests/fixtures/bot

# `rules11` comes first on the path: the reference plays rules version 11 (production's), see its
# `sitecustomize.py`.
export CUDA_VISIBLE_DEVICES="" PYTHONHASHSEED=0 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=$here/rules11:$REF/src
py=(taskset -c 4-7,12-15 nice -n 19 "$REF/.venv/bin/python")

mkdir -p "$tmp" "$dest/train"
"${py[@]}" "$here/gravar_sorteios.py" "$dest/sorteios.json"

"${py[@]}" "$here/gravar_regra_de_bolso.py" --out "$tmp/regra" &
"${py[@]}" "$here/gravar_busca.py" --out "$tmp/rede" --folha rede --arquivo busca-rede.jsonl.gz &
"${py[@]}" "$here/gravar_busca.py" --out "$tmp/material" --folha material --arquivo busca-material.jsonl.gz &
"${py[@]}" "$here/gravar_aleatorio.py" --out "$tmp/aleatorio" &
"${py[@]}" "$here/gravar_agente_busca.py" --out "$tmp/agente" &
wait

for d in regra rede material aleatorio; do
  cp "$tmp/$d"/*.jsonl.gz "$dest/"
  cp -r "$tmp/$d/train/." "$dest/train/"
done
# The server's search agent (B11a) only records the list of moves, without `train/`.
cp "$tmp/agente"/*.jsonl.gz "$dest/"

# The hidden-card draw (B7) checks the games' moves against the `meta.json` files that were just
# copied; the two modes run together and leave nothing in `train/`.
"${py[@]}" "$here/gravar_oculto.py" --out "$tmp/oculto-jogos" --modo jogos &
"${py[@]}" "$here/gravar_oculto.py" --out "$tmp/oculto-busca" --modo busca &
wait
cp "$tmp/oculto-jogos"/*.jsonl.gz "$tmp/oculto-busca"/*.jsonl.gz "$dest/"

# The translation (B4) comes last among the text ones: the option texts it keeps come from the
# games above, already in `$dest`.
"${py[@]}" "$here/gravar_traducao.py" --saida "$dest/traducao.json.gz"

# The network sample reads the `.npz` files that stayed in `train/`.
mkdir -p "$tmp/todas"
for d in regra rede material; do cp -r "$tmp/$d/train" "$tmp/todas/"; done
"${py[@]}" "$here/gravar_rede.py" --pasta "$tmp/todas" --out "$dest/rede.json"
echo "done: $(du -sh "$dest" | cut -f1) in $dest"
