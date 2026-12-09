"""Regrava as partidas gravadas (`tests/fixtures/traces/*.jsonl.gz`) com o `trace_games.py`.

Cada fixture é um arquivo comprimido; as linhas de comando de cada uma ficam em `FIXTURES`
abaixo (as mesmas que estavam no topo do `trace_games.py`). Rode da raiz do repo; não precisa
do Python da referência, que o script chama sozinho (com `PYTHONHASHSEED=0`):

  taskset -c 4-7,12-15 nice -n 19 python3 tools/conferencia/regravar_fixtures.py
  python3 tools/conferencia/regravar_fixtures.py --only arien-brogan --out-dir /tmp/novas
  python3 tools/conferencia/regravar_fixtures.py --only arien-brogan --jobs 8

`--only` (repetível) regrava só essas; `--out-dir` escreve em outro lugar (para conferir
antes de trocar as fixtures do repo; as `PENDENTES` vão para `<out-dir>/../traces-pendentes`). `--ref` aponta outra cópia da referência.
`--jobs N` roda N partidas ao mesmo tempo (cada partida é um processo do gravador; `taskset` na frente
limita as cpus de todos). Toda fixture (menos `setups`) sai com `--views` (a visão por jogador, ver
`trace_games.py`): `--views-full 600`, a visão inteira na primeira partida de cada execução.

Os `<herói>-cobertura` listam, uma por partida, as partidas que o `gravar_cobertura.py` escolheu em
07/12 (lidas das cabeças das fixtures): regravar não refaz a escolha, só joga as mesmas de novo.
"""

import argparse
import concurrent.futures
import gzip
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
REF = "/var/www/html/goa2/goa2-backend.wt/ludoroo-ai"  # commit dc95744


TEMAS_SITUACOES = ("protecao", "movimento", "acao", "ultimatos", "respawn", "razzle")

# Sem `--views`: só criações (não há decisão para conferir) e as fixtures que não vão a lugar nenhum.
SEM_VISAO = {"setups", "empurrao-faixas"} | {f"situacoes-{t}" for t in TEMAS_SITUACOES}
VIEWS_ARGS = ["--views", "--views-full", "600", "--views-full-games", "1"]


# Fixtures que ficam em `tests/fixtures/traces-pendentes/` (ao lado de `--out-dir`), fora da
# conferência, até o herói ter como ser jogado.
PENDENTES: set[str] = set()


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
    # O empurrão de várias faixas (`gravar_empurrao.py`, cenários que o Python arruma no fim da
    # rodada 1; já grava as visões).
    "empurrao-faixas": [["--empurrao"]],
    # Situações raras que o sorteio quase nunca monta (`gravar_situacoes.py`: o Python arruma o
    # estado no começo de um turno e um jogador dirigido faz as escolhas; já grava as visões):
    # o Totem da Tali salvando um lacaio; o empurrão por casas de mina.
    # o Totem da Tali salvando um lacaio, o empurrão por casas de mina, a repetição de ação proibida
    # (Enfeeblement) e a defesa forçada sem poder andar, as passivas de ultimate (nível 8) e o respawn
    # com resposta torta.
    **{f"situacoes-{t}": [["--situacoes", t]] for t in TEMAS_SITUACOES},
    # Uma partida inteira e pequena em cada mapa que não é o forgotten_island (que tem as dos
    # heróis): as casas, as zonas, as faixas e o nascimento de cada mapa, com as visões. As de duas
    # faixas são partidas de caça que acabaram em empurrão (`LANE_PUSH`) logo nas primeiras rodadas.
    "mapa-narrow-passages": [["--map", "narrow_passages", "--red", "Whisper", "--blue",
                              "Silverarrow", "--game-type", "QUICK", "--seeds", "1"]],
    "mapa-vexing-cliffs": [["--map", "vexing_cliffs", "--red", "Cutter", "--blue", "Tigerclaw",
                            "--game-type", "QUICK", "--seeds", "1"]],
    "mapa-vexing-cliffs-v2": [["--map", "vexing_cliffs_v2", "--red", "Tali", "--blue", "Xargatha",
                               "--game-type", "QUICK", "--seeds", "1"]],
    "mapa-magma-and-ice": [["--map", "magma_and_ice", "--red", "Garrus,Mortimer,Trinkets", "--blue",
                            "Snorri,Wuk,Dodger", "--game-type", "QUICK", "--seeds", "901",
                            "--agent", "close"]],
    "mapa-across-the-river": [["--map", "across_the_river", "--red", "Snorri", "--blue", "Mrak",
                               "--game-type", "LONG", "--seeds", "900", "--agent", "close"]],
    "setups": [
        setup("across_the_river", "Arien,Wasp,Garrus,Bain", "Tigerclaw,Brogan,Silverarrow,Whisper"),
        setup("forgotten_island", "Arien,Wasp,Garrus", "Tigerclaw,Brogan,Silverarrow"),
        setup("magma_and_ice", "Arien,Wasp,Garrus,Bain,Gydion",
              "Tigerclaw,Brogan,Silverarrow,Whisper,Takahide"),
        setup("narrow_passages", "Bain,Whisper", "Min,Misa", "QUICK"),
        setup("vexing_cliffs", "Arien,Wuk", "Brogan,Tali", "QUICK"),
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
    # Partidas 2 contra 2 (Arien e Rowenna contra Brogan e Misa): o `{count}` de aliado na visão,
    # os pedidos de time e o `CHOOSE_ACTOR`.
    "arien-rowenna-brogan-misa": [["--red", "Arien,Rowenna", "--blue", "Brogan,Misa",
                                   "--seeds", "1-2"]],
    # As partidas que `gravar_cobertura.py` escolheu (uma execução por partida; ver o topo).
    "arien-cobertura": [
        ['--red', 'Arien', '--blue', 'Brynn,Rowenna', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 589 decisões
        ['--red', 'Arien', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '302', '--agent', 'primary'],  # game_over, 659 decisões
        ['--red', 'Arien', '--blue', 'Misa,Wasp', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 562 decisões
        ['--red', 'Wasp,Sabina', '--blue', 'Arien', '--game-type', 'QUICK', '--seeds', '301', '--agent', 'close'],  # game_over, 262 decisões
    ],
    "brogan-cobertura": [
        ['--red', 'Misa', '--blue', 'Brogan', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 373 decisões
        ['--red', 'Brogan', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 511 decisões
        ['--red', 'Wasp,Brogan', '--blue', 'Misa', '--game-type', 'QUICK', '--seeds', '301', '--agent', 'close'],  # game_over, 510 decisões
    ],
    "brynn-cobertura": [
        ['--red', 'Brynn', '--blue', 'Misa', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 547 decisões
        ['--red', 'Misa', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 519 decisões
        ['--red', 'Brogan', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '301', '--agent', 'primary'],  # game_over, 1433 decisões
        ['--red', 'Wasp', '--blue', 'Sabina,Brynn', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 991 decisões
        ['--red', 'Rowenna,Wasp', '--blue', 'Sabina,Brynn', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # game_over, 418 decisões
        ['--red', 'Brogan', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 446 decisões
    ],
    "misa-cobertura": [
        ['--red', 'Misa', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '302', '--agent', 'primary'],  # game_over, 1008 decisões
        ['--red', 'Misa', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 513 decisões
        ['--red', 'Misa', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 519 decisões
        ['--red', 'Brogan', '--blue', 'Misa', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # game_over, 408 decisões
        ['--red', 'Misa', '--blue', 'Arien,Sabina', '--game-type', 'LONG', '--seeds', '301', '--agent', 'primary'],  # game_over, 727 decisões
    ],
    "rowenna-cobertura": [
        ['--red', 'Brogan,Rowenna', '--blue', 'Sabina,Wasp', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # game_over, 500 decisões
        ['--red', 'Rowenna', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '303', '--agent', 'close'],  # game_over, 276 decisões
        ['--red', 'Brogan', '--blue', 'Rowenna,Misa', '--game-type', 'LONG', '--seeds', '303', '--agent', 'close'],  # game_over, 581 decisões
        ['--red', 'Misa', '--blue', 'Rowenna', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # game_over, 411 decisões
        ['--red', 'Wasp', '--blue', 'Rowenna,Brogan', '--game-type', 'LONG', '--seeds', '302', '--agent', 'primary'],  # game_over, 1664 decisões
    ],
    "sabina-cobertura": [
        ['--red', 'Brynn', '--blue', 'Sabina', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 684 decisões
        ['--red', 'Sabina', '--blue', 'Misa', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 424 decisões
        ['--red', 'Arien', '--blue', 'Sabina', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 361 decisões
        ['--red', 'Sabina', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '302', '--agent', 'primary'],  # game_over, 1039 decisões
        ['--red', 'Rowenna,Brogan', '--blue', 'Arien,Sabina', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # game_over, 454 decisões
        ['--red', 'Sabina,Brogan', '--blue', 'Wasp', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 328 decisões
    ],
    "wasp-cobertura": [
        ['--red', 'Wasp', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 634 decisões
        ['--red', 'Brogan', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 539 decisões
        ['--red', 'Wasp', '--blue', 'Sabina', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 550 decisões
        ['--red', 'Sabina', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # game_over, 464 decisões
        ['--red', 'Rowenna,Brogan', '--blue', 'Wasp,Brynn', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 426 decisões
        ['--red', 'Rowenna,Arien', '--blue', 'Brynn,Wasp', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 280 decisões
    ],
    "takahide-cobertura": [
        ['--red', 'Sabina', '--blue', 'Takahide,Cutter', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 1113 decisões
        ['--red', 'Takahide,Whisper', '--blue', 'Mortimer', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # game_over, 342 decisões
        ['--red', 'Garrus,Takahide', '--blue', 'Silverarrow', '--game-type', 'QUICK', '--seeds', '301', '--agent', 'close'],  # game_over, 464 decisões
        ['--red', 'Swift', '--blue', 'Takahide,Misa', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 623 decisões
        ['--red', 'Sabina,Takahide', '--blue', 'Whisper,Xargatha', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 410 decisões
    ],
    "tigerclaw-cobertura": [
        ['--red', 'Tigerclaw', '--blue', 'Whisper,Rowenna', '--game-type', 'LONG', '--seeds', '304', '--agent', 'group'],  # 823 decisões
        ['--red', 'Mortimer', '--blue', 'Tigerclaw', '--game-type', 'LONG', '--seeds', '305', '--agent', 'group'],  # 803 decisões
        ['--red', 'Silverarrow,Ignatia', '--blue', 'Tigerclaw', '--game-type', 'QUICK', '--seeds', '305', '--agent', 'close'],  # 310 decisões
        ['--red', 'Tigerclaw,Swift', '--blue', 'Cutter', '--game-type', 'QUICK', '--seeds', '301', '--agent', 'close'],  # 487 decisões
        ['--red', 'Tigerclaw,Cutter', '--blue', 'Rowenna', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'group'],  # 501 decisões
    ],
    "bain-cobertura": [
        ['--red', 'Bain', '--blue', 'Cutter,Sabina', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # 684 decisões
        ['--red', 'Brogan,Bain', '--blue', 'Rowenna', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # 319 decisões
        ['--red', 'Bain', '--blue', 'Misa', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # 397 decisões
        ['--red', 'Bain', '--blue', 'Wasp,Takahide', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # 939 decisões
        ['--red', 'Bain', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # 321 decisões
        ['--red', 'Arien,Bain', '--blue', 'Wasp', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # 338 decisões
    ],
    "dodger-cobertura": [
        ['--red', 'Dodger', '--blue', 'Swift', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 495 decisões
        ['--red', 'Dodger', '--blue', 'Garrus', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 483 decisões
        ['--red', 'Dodger', '--blue', 'Brogan', '--game-type', 'LONG', '--seeds', '303', '--agent', 'primary'],  # game_over, 486 decisões
        ['--red', 'Xargatha,Wuk', '--blue', 'Dodger', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'group'],  # game_over, 385 decisões
        ['--red', 'Dodger', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 443 decisões
        ['--red', 'Dodger,Sabina', '--blue', 'Mortimer,Arien', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # game_over, 722 decisões
    ],
    "widget-cobertura": [
        ['--red', 'Whisper', '--blue', 'Widget', '--game-type', 'LONG', '--seeds', '303', '--agent', 'close'],  # game_over, 794 decisões
        ['--red', 'Mortimer', '--blue', 'Widget', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 840 decisões
        ['--red', 'Dodger,Widget', '--blue', 'Xargatha', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'primary'],  # game_over, 1034 decisões
    ],
    "mrak-cobertura": [
        ['--red', 'Mrak', '--blue', 'Wasp,Garrus', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 1100 decisões
        ['--red', 'Mrak', '--blue', 'Takahide,Widget', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 634 decisões
        ['--red', 'Mrak', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '303', '--agent', 'primary'],  # game_over, 1101 decisões
    ],
    "trinkets-cobertura": [
        ['--red', 'Misa', '--blue', 'Trinkets', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 639 decisões
        ['--red', 'Wuk', '--blue', 'Trinkets', '--game-type', 'LONG', '--seeds', '302', '--agent', 'primary'],  # game_over, 1749 decisões
        ['--red', 'Dodger', '--blue', 'Trinkets', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 390 decisões
    ],
    "razzle-cobertura": [
        ['--red', 'Razzle', '--blue', 'NebKher,Min', '--game-type', 'LONG', '--seeds', '303', '--agent', 'primary'],  # 724 decisões
        ['--red', 'Razzle', '--blue', 'Takahide', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # 527 decisões
        ['--red', 'Razzle', '--blue', 'Ignatia,Tigerclaw', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # 910 decisões
        ['--red', 'Razzle', '--blue', 'Takahide', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # 832 decisões
        ['--red', 'Emmitt', '--blue', 'Razzle', '--game-type', 'LONG', '--seeds', '302', '--agent', 'close'],  # 549 decisões
        # Acrescentada à mão (a da caça `--seed-base 1200`): a Whisper (`swift_justice`) força o movimento da carta
        # de defesa da Razzle, e quem anda é a peça atingida, não o herói. O `gravar_cobertura.py` não a escolheria.
        ['--red', 'Cutter,Razzle', '--blue', 'Whisper,Hanu', '--game-type', 'QUICK', '--seeds', '1200', '--agent', 'close'],  # 46 trechos
    ],
    # ACRESCENTAR AQUI as fixtures dos heróis novos, uma linha por arquivo, por exemplo:
    # "<heroi>-brogan": [["--red", "<Heroi>", "--blue", "Brogan", "--seeds", "1-2"]],
}


def run_one(args, ref, part):
    """Uma execução do gravador (uma ou mais sementes) escrevendo em `part`."""
    env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": f"{ref}/src"}
    script = REPO / "tools/conferencia/trace_games.py"
    if args == ["--empurrao"]:
        script, args = REPO / "tools/conferencia/gravar_empurrao.py", []
    elif args[:1] == ["--situacoes"]:
        script, args = REPO / "tools/conferencia/gravar_situacoes.py", ["--tema", args[1]]
    subprocess.run([f"{ref}/.venv/bin/python", script, *args, "--out", part],
                   env=env, cwd=REPO, check=True, stdout=subprocess.DEVNULL)


def regravar(names, ref, out_dir, jobs):
    """Regrava `names`: todas as execuções de todas as fixtures juntas, `jobs` de cada vez."""
    with tempfile.TemporaryDirectory() as tmp, concurrent.futures.ThreadPoolExecutor(jobs) as pool:
        parts = {}
        futures = []
        for name in names:
            views = [] if name in SEM_VISAO else VIEWS_ARGS
            for i, args in enumerate(FIXTURES[name]):
                part = Path(tmp) / f"{name}-{i}.jsonl"
                parts.setdefault(name, []).append(part)
                futures.append(pool.submit(run_one, [*args, *views], ref, part))
        for future in concurrent.futures.as_completed(futures):
            future.result()
        for name in names:
            final = (out_dir.parent / "traces-pendentes" if name in PENDENTES else out_dir) \
                / f"{name}.jsonl.gz"
            final.parent.mkdir(parents=True, exist_ok=True)
            # mtime=0 e sem nome no cabeçalho: o mesmo conteúdo dá sempre os mesmos bytes.
            with open(final, "wb") as raw, gzip.GzipFile("", "wb", 9, raw, mtime=0) as gz:
                for part in parts[name]:
                    with open(part, "rb") as f:
                        shutil.copyfileobj(f, gz)
            print(f"{name}: {final.stat().st_size} bytes", flush=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--only", action="append", choices=sorted(FIXTURES), help="regrava só esta")
    ap.add_argument("--out-dir", type=Path, default=REPO / "tests/fixtures/traces")
    ap.add_argument("--ref", default=REF)
    ap.add_argument("--jobs", type=int, default=1, help="partidas ao mesmo tempo (1)")
    a = ap.parse_args()
    a.out_dir.mkdir(parents=True, exist_ok=True)
    regravar(a.only or list(FIXTURES), a.ref, a.out_dir, a.jobs)


if __name__ == "__main__":
    sys.exit(main())
