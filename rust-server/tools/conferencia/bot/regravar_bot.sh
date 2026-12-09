#!/usr/bin/env bash
# Regrava todo o material do bot (B0) em `tests/fixtures/bot/`, com o Python da referência.
#
#   tools/conferencia/bot/regravar_bot.sh <pasta temporária vazia> [<pasta da referência>]
#
# Só CPU, `PYTHONHASHSEED=0`, nas cpus livres (`taskset -c 4-7,12-15 nice -n 19`). Roda os
# gravadores em ordem; a regra de bolso, a busca com a rede, a de material e o bot aleatório correm
# juntos (4 processos). Leva uns 20 minutos. O resultado tem de sair igual ao já versionado
# (`git status` limpo): é a prova de que a gravação é reproduzível. Se a referência andou, o
# commit dela muda em todo arquivo, e o material todo deve ser regravado junto, nunca um arquivo só.
set -euo pipefail

tmp=${1:?pasta temporária vazia}
export REF=${2:-${REF:-/var/www/html/goa2/goa2-backend.wt/ludoroo-ai}}
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
dest=$repo/tests/fixtures/bot

export CUDA_VISIBLE_DEVICES="" PYTHONHASHSEED=0 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=$REF/src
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
# O agente de busca do servidor (B11a) só grava a lista de lances, sem `train/`.
cp "$tmp/agente"/*.jsonl.gz "$dest/"

# O sorteio do oculto (B7) confere os lances das partidas contra os `meta.json` que acabaram de ser
# copiados; os dois modos correm juntos e não deixam nada em `train/`.
"${py[@]}" "$here/gravar_oculto.py" --out "$tmp/oculto-jogos" --modo jogos &
"${py[@]}" "$here/gravar_oculto.py" --out "$tmp/oculto-busca" --modo busca &
wait
cp "$tmp/oculto-jogos"/*.jsonl.gz "$tmp/oculto-busca"/*.jsonl.gz "$dest/"

# A tradução (B4) sai por último entre as de texto: os textos de opção que ela guarda vêm das
# partidas acima, já em `$dest`.
"${py[@]}" "$here/gravar_traducao.py" --saida "$dest/traducao.json.gz"

# A amostra da rede lê os `.npz` que ficaram em `train/`.
mkdir -p "$tmp/todas"
for d in regra rede material; do cp -r "$tmp/$d/train" "$tmp/todas/"; done
"${py[@]}" "$here/gravar_rede.py" --pasta "$tmp/todas" --out "$dest/rede.json"
echo "pronto: $(du -sh "$dest" | cut -f1) em $dest"
