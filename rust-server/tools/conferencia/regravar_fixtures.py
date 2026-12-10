"""Re-records the recorded games (`tests/fixtures/traces/*.jsonl.gz`) with `trace_games.py`.

Each fixture is a compressed file; the command lines of each one are in `FIXTURES`
below (the same ones that were at the top of `trace_games.py`). Run from the repo root.

The rules reference is production (rules version 11), but the recorders also need the fork's bot code and a
few seams in `goa2` that production lacks, so `--ref` is a hybrid tree built once by
`build_production_tree.py` (production's rules plus the seams), with the fork's `automata` and interpreter:

  python3 tools/conferencia/build_production_tree.py <production tree> <fork tree> /tmp/tree11
  taskset -c 4-7,12-15 nice -n 19 python3 tools/conferencia/regravar_fixtures.py --ref /tmp/tree11 \
      --bot-src <fork tree>/src --python <fork tree>/.venv/bin/python --jobs 8
  python3 tools/conferencia/regravar_fixtures.py --ref /tmp/tree11 --bot-src <fork tree>/src \
      --python <fork tree>/.venv/bin/python --only arien-brogan --out-dir /tmp/novas

The server fixtures (`tools/servidor/gravar_relogio.py`, `gravar_overrides.py`, `gravar_prejogo.py`) are
recorded the same way, with `PYTHONPATH=/tmp/tree11/src:<fork tree>/src` and the fork's interpreter
(`necromancia-refeita` is not recorded: production lacks the lane-respawn fix `b38f921` that it tests,
so its fixture, recorded on the fork, stays). The bot's fixtures (`tests/fixtures/bot/`) are the exception:
`tools/conferencia/bot/regravar_bot.sh` plays the fork's own engine at rules version 11 (the fork's narrowed
menus, production's rules), which is what the Rust bot plays with the offer filter on.

`--only` (repeatable) re-records only those; `--out-dir` writes somewhere else (to check
before swapping the repo's fixtures; the `PENDENTES` go to `<out-dir>/../traces-pendentes`).
`--jobs N` runs N games at the same time (each game is a recorder process; `taskset` in front
limits everyone's cpus). Every fixture (except `setups`) comes out with `--views` (the per-player view, see
`trace_games.py`): `--views-full 600`, the whole view in the first game of each run.

The `<hero>-cobertura` fixtures list, one per game, the games that `gravar_cobertura.py` chose on
2026-12-07 (read from the fixtures' heads): re-recording does not redo the choice, it only plays the same ones again.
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
# The fork (commit dc95744) as the default only plays the fork's v12 rules: pass the hybrid tree as `--ref`.
REF = "/var/www/html/goa2/goa2-backend.wt/ludoroo-ai"


TEMAS_SITUACOES = ("protecao", "movimento", "acao", "ultimatos", "respawn", "razzle")

# Without `--views`: only creations (there is no decision to check) and the fixtures that go nowhere.
SEM_VISAO = {"setups", "empurrao-faixas"} | {f"situacoes-{t}" for t in TEMAS_SITUACOES}
VIEWS_ARGS = ["--views", "--views-full", "600", "--views-full-games", "1"]


# Fixtures that stay in `tests/fixtures/traces-pendentes/` (next to `--out-dir`), outside the
# parity check, until the hero can be played.
PENDENTES: set[str] = set()


def setup(map_name, red, blue, game_type="LONG"):
    """Only the game's creation (without playing), seeds 1-4."""
    return ["--map", map_name, "--red", red, "--blue", blue, "--game-type", game_type,
            "--seeds", "1-4", "--max-rounds", "0"]


# file name (without `.jsonl.gz`) -> runs of `trace_games.py`, recorded in sequence in the
# same file. The order of the arguments does not matter; that of the runs does.
FIXTURES = {
    "arien-brogan": [["--red", "Arien", "--blue", "Brogan", "--seeds", "1-3"]],
    "arien-brogan-4-13": [["--red", "Arien", "--blue", "Brogan", "--seeds", "4-13"]],
    "brogan-arien-quick": [["--red", "Brogan", "--blue", "Arien", "--game-type", "QUICK",
                            "--seeds", "1-5"]],
    # The multi-lane push (`gravar_empurrao.py`, scenarios that Python stages at the end of
    # round 1; it already records the views).
    "empurrao-faixas": [["--empurrao"]],
    # Rare situations that the draw almost never assembles (`gravar_situacoes.py`: Python stages the
    # state at the start of a turn and a directed player makes the choices; it already records the views):
    # Tali's Totem saving a minion; the push through mine tiles.
    # Tali's Totem saving a minion, the push through mine tiles, the repetition of a forbidden action
    # (Enfeeblement) and the forced defense that cannot move, the ultimate passives (level 8) and the respawn
    # with a malformed answer.
    **{f"situacoes-{t}": [["--situacoes", t]] for t in TEMAS_SITUACOES},
    # A whole small game on each map that is not forgotten_island (which has the heroes' ones): the tiles, the zones, the
    # lanes and the spawn points of each map, with the views. The two-lane ones
    # are hunt games that ended in a push (`LANE_PUSH`) in the first rounds.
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
    # The other heroes against Brogan (forgotten_island, LONG), 2 seeds each.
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
    # 2 vs 2 games (Arien and Rowenna against Brogan and Misa): the ally `{count}` in the view,
    # the team requests and the `CHOOSE_ACTOR`.
    "arien-rowenna-brogan-misa": [["--red", "Arien,Rowenna", "--blue", "Brogan,Misa",
                                   "--seeds", "1-2"]],
    # The games that `gravar_cobertura.py` chose (one run per game; see the top).
    "arien-cobertura": [
        ['--red', 'Arien', '--blue', 'Brynn,Rowenna', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 589 decisions
        ['--red', 'Arien', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '302', '--agent', 'primary'],  # game_over, 659 decisions
        ['--red', 'Arien', '--blue', 'Misa,Wasp', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 562 decisions
        ['--red', 'Wasp,Sabina', '--blue', 'Arien', '--game-type', 'QUICK', '--seeds', '301', '--agent', 'close'],  # game_over, 262 decisions
    ],
    "brogan-cobertura": [
        ['--red', 'Misa', '--blue', 'Brogan', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 373 decisions
        ['--red', 'Brogan', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 511 decisions
        ['--red', 'Wasp,Brogan', '--blue', 'Misa', '--game-type', 'QUICK', '--seeds', '301', '--agent', 'close'],  # game_over, 510 decisions
    ],
    "brynn-cobertura": [
        ['--red', 'Brynn', '--blue', 'Misa', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 547 decisions
        ['--red', 'Misa', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 519 decisions
        ['--red', 'Brogan', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '301', '--agent', 'primary'],  # game_over, 1433 decisions
        ['--red', 'Wasp', '--blue', 'Sabina,Brynn', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 991 decisions
        ['--red', 'Rowenna,Wasp', '--blue', 'Sabina,Brynn', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # game_over, 418 decisions
        ['--red', 'Brogan', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 446 decisions
    ],
    "misa-cobertura": [
        ['--red', 'Misa', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '302', '--agent', 'primary'],  # game_over, 1008 decisions
        ['--red', 'Misa', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 513 decisions
        ['--red', 'Misa', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 519 decisions
        ['--red', 'Brogan', '--blue', 'Misa', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # game_over, 408 decisions
        ['--red', 'Misa', '--blue', 'Arien,Sabina', '--game-type', 'LONG', '--seeds', '301', '--agent', 'primary'],  # game_over, 727 decisions
    ],
    "rowenna-cobertura": [
        ['--red', 'Brogan,Rowenna', '--blue', 'Sabina,Wasp', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # game_over, 500 decisions
        ['--red', 'Rowenna', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '303', '--agent', 'close'],  # game_over, 276 decisions
        ['--red', 'Brogan', '--blue', 'Rowenna,Misa', '--game-type', 'LONG', '--seeds', '303', '--agent', 'close'],  # game_over, 581 decisions
        ['--red', 'Misa', '--blue', 'Rowenna', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # game_over, 411 decisions
        ['--red', 'Wasp', '--blue', 'Rowenna,Brogan', '--game-type', 'LONG', '--seeds', '302', '--agent', 'primary'],  # game_over, 1664 decisions
    ],
    "sabina-cobertura": [
        ['--red', 'Brynn', '--blue', 'Sabina', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 684 decisions
        ['--red', 'Sabina', '--blue', 'Misa', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 424 decisions
        ['--red', 'Arien', '--blue', 'Sabina', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 361 decisions
        ['--red', 'Sabina', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '302', '--agent', 'primary'],  # game_over, 1039 decisions
        ['--red', 'Rowenna,Brogan', '--blue', 'Arien,Sabina', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # game_over, 454 decisions
        ['--red', 'Sabina,Brogan', '--blue', 'Wasp', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 328 decisions
    ],
    "wasp-cobertura": [
        ['--red', 'Wasp', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 634 decisions
        ['--red', 'Brogan', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 539 decisions
        ['--red', 'Wasp', '--blue', 'Sabina', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 550 decisions
        ['--red', 'Sabina', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # game_over, 464 decisions
        ['--red', 'Rowenna,Brogan', '--blue', 'Wasp,Brynn', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 426 decisions
        ['--red', 'Rowenna,Arien', '--blue', 'Brynn,Wasp', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 280 decisions
    ],
    "takahide-cobertura": [
        ['--red', 'Sabina', '--blue', 'Takahide,Cutter', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 1113 decisions
        ['--red', 'Takahide,Whisper', '--blue', 'Mortimer', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # game_over, 342 decisions
        ['--red', 'Garrus,Takahide', '--blue', 'Silverarrow', '--game-type', 'QUICK', '--seeds', '301', '--agent', 'close'],  # game_over, 464 decisions
        ['--red', 'Swift', '--blue', 'Takahide,Misa', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 623 decisions
        ['--red', 'Sabina,Takahide', '--blue', 'Whisper,Xargatha', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 410 decisions
    ],
    "tigerclaw-cobertura": [
        ['--red', 'Tigerclaw', '--blue', 'Whisper,Rowenna', '--game-type', 'LONG', '--seeds', '304', '--agent', 'group'],  # 823 decisions
        ['--red', 'Mortimer', '--blue', 'Tigerclaw', '--game-type', 'LONG', '--seeds', '305', '--agent', 'group'],  # 803 decisions
        ['--red', 'Silverarrow,Ignatia', '--blue', 'Tigerclaw', '--game-type', 'QUICK', '--seeds', '305', '--agent', 'close'],  # 310 decisions
        ['--red', 'Tigerclaw,Swift', '--blue', 'Cutter', '--game-type', 'QUICK', '--seeds', '301', '--agent', 'close'],  # 487 decisions
        ['--red', 'Tigerclaw,Cutter', '--blue', 'Rowenna', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'group'],  # 501 decisions
    ],
    "bain-cobertura": [
        ['--red', 'Bain', '--blue', 'Cutter,Sabina', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # 684 decisions
        ['--red', 'Brogan,Bain', '--blue', 'Rowenna', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # 319 decisions
        ['--red', 'Bain', '--blue', 'Misa', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # 397 decisions
        ['--red', 'Bain', '--blue', 'Wasp,Takahide', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # 939 decisions
        ['--red', 'Bain', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # 321 decisions
        ['--red', 'Arien,Bain', '--blue', 'Wasp', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # 338 decisions
    ],
    "dodger-cobertura": [
        ['--red', 'Dodger', '--blue', 'Swift', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 495 decisions
        ['--red', 'Dodger', '--blue', 'Garrus', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 483 decisions
        ['--red', 'Dodger', '--blue', 'Brogan', '--game-type', 'LONG', '--seeds', '303', '--agent', 'primary'],  # game_over, 486 decisions
        ['--red', 'Xargatha,Wuk', '--blue', 'Dodger', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'group'],  # game_over, 385 decisions
        ['--red', 'Dodger', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 443 decisions
        ['--red', 'Dodger,Sabina', '--blue', 'Mortimer,Arien', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # game_over, 722 decisions
    ],
    "widget-cobertura": [
        ['--red', 'Whisper', '--blue', 'Widget', '--game-type', 'LONG', '--seeds', '303', '--agent', 'close'],  # game_over, 794 decisions
        ['--red', 'Mortimer', '--blue', 'Widget', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 840 decisions
        ['--red', 'Dodger,Widget', '--blue', 'Xargatha', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'primary'],  # game_over, 1034 decisions
    ],
    "mrak-cobertura": [
        ['--red', 'Mrak', '--blue', 'Wasp,Garrus', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 1100 decisions
        ['--red', 'Mrak', '--blue', 'Takahide,Widget', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 634 decisions
        ['--red', 'Mrak', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '303', '--agent', 'primary'],  # game_over, 1101 decisions
    ],
    "trinkets-cobertura": [
        ['--red', 'Misa', '--blue', 'Trinkets', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 639 decisions
        ['--red', 'Wuk', '--blue', 'Trinkets', '--game-type', 'LONG', '--seeds', '302', '--agent', 'primary'],  # game_over, 1749 decisions
        ['--red', 'Dodger', '--blue', 'Trinkets', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 390 decisions
    ],
    "razzle-cobertura": [
        ['--red', 'Razzle', '--blue', 'NebKher,Min', '--game-type', 'LONG', '--seeds', '303', '--agent', 'primary'],  # 724 decisions
        ['--red', 'Razzle', '--blue', 'Takahide', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # 527 decisions
        ['--red', 'Razzle', '--blue', 'Ignatia,Tigerclaw', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # 910 decisions
        ['--red', 'Razzle', '--blue', 'Takahide', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # 832 decisions
        ['--red', 'Emmitt', '--blue', 'Razzle', '--game-type', 'LONG', '--seeds', '302', '--agent', 'close'],  # 549 decisions
        # Added by hand (from the hunt with `--seed-base 1200`): Whisper (`swift_justice`) forces the movement of Razzle's
        # defense card, and the one that moves is the hit piece, not the hero. `gravar_cobertura.py` would not choose it.
        ['--red', 'Cutter,Razzle', '--blue', 'Whisper,Hanu', '--game-type', 'QUICK', '--seeds', '1200', '--agent', 'close'],  # 46 stretches
    ],
    # The other heroes' coverage games (read from the fixtures' heads on 2026-12-09, when the fixtures were
    # re-recorded on production's rules): the same tables, seeds and players, played again.
    "cutter-cobertura": [
        ['--red', 'Cutter', '--blue', 'Wuk', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 919 decisions
        ['--red', 'Cutter', '--blue', 'Ignatia', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 626 decisions
        ['--red', 'Cutter', '--blue', 'Swift', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 586 decisions
    ],
    "emmitt-cobertura": [
        ['--red', 'Emmitt', '--blue', 'Ursafar,Misa', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 1137 decisions
        ['--red', 'Emmitt', '--blue', 'Ursafar,Misa', '--game-type', 'LONG', '--seeds', '302', '--agent', 'close'],  # game_over, 699 decisions
        ['--red', 'Misa', '--blue', 'Mrak,Emmitt', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # game_over, 947 decisions
        ['--red', 'Emmitt', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # game_over, 586 decisions
    ],
    "garrus-cobertura": [
        ['--red', 'Brogan', '--blue', 'Garrus', '--game-type', 'LONG', '--seeds', '301', '--agent', 'primary'],  # game_over, 963 decisions
        ['--red', 'Brogan', '--blue', 'Garrus', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 698 decisions
        ['--red', 'Wasp,Arien', '--blue', 'Garrus', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'group'],  # game_over, 401 decisions
        ['--red', 'Wasp,Arien', '--blue', 'Garrus', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 342 decisions
        ['--red', 'Brynn,Misa', '--blue', 'Garrus', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # game_over, 384 decisions
    ],
    "gydion-cobertura": [
        ['--red', 'Mrak', '--blue', 'Gydion', '--game-type', 'LONG', '--seeds', '302', '--agent', 'close'],  # game_over, 682 decisions
        ['--red', 'Gydion', '--blue', 'Takahide,Silverarrow', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 657 decisions
        ['--red', 'Cutter', '--blue', 'Brynn,Gydion', '--game-type', 'LONG', '--seeds', '302', '--agent', 'close'],  # game_over, 685 decisions
        ['--red', 'Gydion', '--blue', 'Rowenna', '--game-type', 'LONG', '--seeds', '302', '--agent', 'close'],  # game_over, 489 decisions
        ['--red', 'Sabina,Gydion', '--blue', 'Xargatha', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # game_over, 395 decisions
        ['--red', 'Garrus', '--blue', 'Gydion', '--game-type', 'LONG', '--seeds', '900', '--agent', 'primary'],  # game_over, 1068 decisions
    ],
    "hanu-cobertura": [
        ['--red', 'Hanu', '--blue', 'Bain', '--game-type', 'LONG', '--seeds', '302', '--agent', 'close'],  # game_over, 508 decisions
        ['--red', 'Silverarrow', '--blue', 'Brogan,Hanu', '--game-type', 'LONG', '--seeds', '303', '--agent', 'close'],  # game_over, 350 decisions
        ['--red', 'Takahide,Hanu', '--blue', 'Whisper', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'primary'],  # game_over, 1240 decisions
        ['--red', 'Swift', '--blue', 'Hanu,Bain', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # game_over, 475 decisions
    ],
    "ignatia-cobertura": [
        ['--red', 'Sabina', '--blue', 'Ignatia,Brogan', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # game_over, 917 decisions
        ['--red', 'Sabina', '--blue', 'Brogan,Ignatia', '--game-type', 'LONG', '--seeds', '302', '--agent', 'close'],  # game_over, 693 decisions
        ['--red', 'Ignatia', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 587 decisions
        ['--red', 'Sabina', '--blue', 'Brogan,Ignatia', '--game-type', 'LONG', '--seeds', '303', '--agent', 'close'],  # game_over, 529 decisions
        ['--red', 'Brogan', '--blue', 'Ignatia,Wasp', '--game-type', 'LONG', '--seeds', '302', '--agent', 'random'],  # game_over, 2351 decisions
        ['--red', 'Ignatia', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 344 decisions
    ],
    "min-cobertura": [
        ['--red', 'Min', '--blue', 'Garrus', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 695 decisions
        ['--red', 'Snorri', '--blue', 'Min', '--game-type', 'LONG', '--seeds', '302', '--agent', 'close'],  # game_over, 505 decisions
        ['--red', 'Min', '--blue', 'Ursafar,Arien', '--game-type', 'LONG', '--seeds', '301', '--agent', 'random'],  # game_over, 1623 decisions
        ['--red', 'Brynn,Min', '--blue', 'Silverarrow', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'group'],  # game_over, 534 decisions
        ['--red', 'Min,Ignatia', '--blue', 'Takahide', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 336 decisions
    ],
    "mortimer-cobertura": [
        ['--red', 'Mortimer', '--blue', 'Arien,Garrus', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 1115 decisions
        ['--red', 'Mortimer', '--blue', 'Arien', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 635 decisions
        ['--red', 'Mortimer', '--blue', 'Wuk', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 1094 decisions
        ['--red', 'Brynn', '--blue', 'Mortimer', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 629 decisions
        ['--red', 'Arien', '--blue', 'Misa,Mortimer', '--game-type', 'LONG', '--seeds', '302', '--agent', 'primary'],  # game_over, 1461 decisions
        ['--red', 'Garrus,Arien', '--blue', 'Mortimer', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 547 decisions
    ],
    "nebkher-cobertura": [
        ['--red', 'Emmitt', '--blue', 'NebKher', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 689 decisions
        ['--red', 'NebKher', '--blue', 'Widget', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 684 decisions
        ['--red', 'NebKher', '--blue', 'Brynn,Trinkets', '--game-type', 'LONG', '--seeds', '303', '--agent', 'close'],  # game_over, 891 decisions
    ],
    "silverarrow-cobertura": [
        ['--red', 'Ignatia', '--blue', 'Silverarrow', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 354 decisions
        ['--red', 'Mortimer,Xargatha', '--blue', 'Silverarrow', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'group'],  # game_over, 1235 decisions
        ['--red', 'Brogan', '--blue', 'Silverarrow,Garrus', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 1081 decisions
        ['--red', 'Arien,Xargatha', '--blue', 'Silverarrow', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'group'],  # game_over, 267 decisions
    ],
    "snorri-cobertura": [
        ['--red', 'Arien', '--blue', 'Garrus,Snorri', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 1009 decisions
        ['--red', 'Garrus', '--blue', 'Snorri', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 724 decisions
        ['--red', 'Snorri', '--blue', 'Misa,Brynn', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 733 decisions
        ['--red', 'Snorri', '--blue', 'Cutter', '--game-type', 'LONG', '--seeds', '302', '--agent', 'close'],  # game_over, 571 decisions
        ['--red', 'Rowenna,Brynn', '--blue', 'Snorri', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'group'],  # game_over, 411 decisions
        ['--red', 'Snorri', '--blue', 'Silverarrow', '--game-type', 'LONG', '--seeds', '303', '--agent', 'random'],  # game_over, 1983 decisions
        ['--red', 'Misa,Snorri', '--blue', 'Ignatia,Ursafar', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 547 decisions
        ['--red', 'Whisper', '--blue', 'Snorri', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 482 decisions
        ['--red', 'Rowenna,Dodger', '--blue', 'Snorri', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'group'],  # game_over, 319 decisions
    ],
    "swift-cobertura": [
        ['--red', 'Garrus', '--blue', 'Swift', '--game-type', 'LONG', '--seeds', '302', '--agent', 'random'],  # game_over, 975 decisions
        ['--red', 'Swift', '--blue', 'Misa', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 549 decisions
        ['--red', 'Swift,Whisper', '--blue', 'Misa', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'primary'],  # game_over, 478 decisions
    ],
    "tali-cobertura": [
        ['--red', 'Swift', '--blue', 'Tali,Snorri', '--game-type', 'LONG', '--seeds', '303', '--agent', 'close'],  # game_over, 597 decisions
        ['--red', 'Tali', '--blue', 'Wasp', '--game-type', 'LONG', '--seeds', '302', '--agent', 'primary'],  # game_over, 1443 decisions
        ['--red', 'Swift', '--blue', 'Tali', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 521 decisions
        ['--red', 'Xargatha,Tali', '--blue', 'Arien', '--game-type', 'QUICK', '--seeds', '301', '--agent', 'group'],  # game_over, 740 decisions
        ['--red', 'Ignatia', '--blue', 'Min,Tali', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 806 decisions
        ['--red', 'Brogan,Sabina', '--blue', 'Tali,Snorri', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'close'],  # game_over, 486 decisions
    ],
    "ursafar-cobertura": [
        ['--red', 'Ursafar', '--blue', 'Dodger', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 517 decisions
        ['--red', 'Ursafar', '--blue', 'Mrak', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 515 decisions
        ['--red', 'Ignatia,Brynn', '--blue', 'Ursafar', '--game-type', 'QUICK', '--seeds', '301', '--agent', 'close'],  # game_over, 283 decisions
        ['--red', 'Silverarrow,Cutter', '--blue', 'Ursafar', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'group'],  # game_over, 616 decisions
        ['--red', 'Wasp', '--blue', 'Garrus,Ursafar', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 943 decisions
        ['--red', 'Ignatia,Brynn', '--blue', 'Ursafar', '--game-type', 'QUICK', '--seeds', '301', '--agent', 'group'],  # game_over, 399 decisions
    ],
    "whisper-cobertura": [
        ['--red', 'Brogan', '--blue', 'Whisper', '--game-type', 'LONG', '--seeds', '302', '--agent', 'close'],  # game_over, 469 decisions
        ['--red', 'Whisper', '--blue', 'Wuk', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 829 decisions
        ['--red', 'Whisper', '--blue', 'Arien,Wasp', '--game-type', 'LONG', '--seeds', '302', '--agent', 'close'],  # game_over, 398 decisions
        ['--red', 'Xargatha', '--blue', 'Whisper', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 417 decisions
        ['--red', 'Ignatia', '--blue', 'Whisper', '--game-type', 'LONG', '--seeds', '301', '--agent', 'primary'],  # game_over, 823 decisions
        ['--red', 'Mortimer', '--blue', 'Whisper,Misa', '--game-type', 'LONG', '--seeds', '303', '--agent', 'close'],  # game_over, 575 decisions
    ],
    "wuk-cobertura": [
        ['--red', 'Wuk', '--blue', 'Misa', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 811 decisions
        ['--red', 'Arien', '--blue', 'Garrus,Wuk', '--game-type', 'LONG', '--seeds', '303', '--agent', 'close'],  # game_over, 616 decisions
        ['--red', 'Wuk', '--blue', 'Misa', '--game-type', 'LONG', '--seeds', '302', '--agent', 'close'],  # game_over, 431 decisions
        ['--red', 'Rowenna', '--blue', 'Wuk,Brogan', '--game-type', 'LONG', '--seeds', '302', '--agent', 'group'],  # game_over, 905 decisions
        ['--red', 'Garrus,Arien', '--blue', 'Wuk', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'group'],  # game_over, 637 decisions
        ['--red', 'Wuk,Rowenna', '--blue', 'Wasp', '--game-type', 'QUICK', '--seeds', '302', '--agent', 'primary'],  # game_over, 438 decisions
    ],
    "xargatha-cobertura": [
        ['--red', 'Xargatha', '--blue', 'Brynn', '--game-type', 'LONG', '--seeds', '301', '--agent', 'group'],  # game_over, 788 decisions
        ['--red', 'Brynn', '--blue', 'Xargatha', '--game-type', 'LONG', '--seeds', '301', '--agent', 'close'],  # game_over, 337 decisions
        ['--red', 'Xargatha', '--blue', 'Garrus', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 435 decisions
        ['--red', 'Rowenna,Brynn', '--blue', 'Xargatha,Arien', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 348 decisions
        ['--red', 'Xargatha,Wuk', '--blue', 'Arien', '--game-type', 'QUICK', '--seeds', '303', '--agent', 'close'],  # game_over, 414 decisions
        ['--red', 'Brogan', '--blue', 'Xargatha', '--game-type', 'LONG', '--seeds', '303', '--agent', 'group'],  # game_over, 357 decisions
    ],
    # ADD HERE the fixtures of the new heroes, one line per file, for example:
    # "<hero>-brogan": [["--red", "<Hero>", "--blue", "Brogan", "--seeds", "1-2"]],
}


def run_one(args, ref, part, bot_src=None, python=None):
    """A run of the recorder (one or more seeds) writing to `part`. `bot_src` is a second source
    directory after the reference's (the fork's `automata`, with production's rules tree)."""
    path = f"{ref}/src" + (f":{bot_src}" if bot_src else "")
    env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": path,
           "PYTHONDONTWRITEBYTECODE": "1"}
    script = REPO / "tools/conferencia/trace_games.py"
    if args == ["--empurrao"]:
        script, args = REPO / "tools/conferencia/gravar_empurrao.py", []
    elif args[:1] == ["--situacoes"]:
        script, args = REPO / "tools/conferencia/gravar_situacoes.py", ["--tema", args[1]]
    subprocess.run([python or f"{ref}/.venv/bin/python", script, *args, "--out", part],
                   env=env, cwd=REPO, check=True, stdout=subprocess.DEVNULL)


def regravar(names, ref, out_dir, jobs, bot_src=None, python=None):
    """Re-records `names`: all the runs of all the fixtures together, `jobs` at a time."""
    with tempfile.TemporaryDirectory() as tmp, concurrent.futures.ThreadPoolExecutor(jobs) as pool:
        parts = {}
        futures = []
        for name in names:
            views = [] if name in SEM_VISAO else VIEWS_ARGS
            for i, args in enumerate(FIXTURES[name]):
                part = Path(tmp) / f"{name}-{i}.jsonl"
                parts.setdefault(name, []).append(part)
                futures.append(pool.submit(run_one, [*args, *views], ref, part, bot_src, python))
        for future in concurrent.futures.as_completed(futures):
            future.result()
        for name in names:
            final = (out_dir.parent / "traces-pendentes" if name in PENDENTES else out_dir) \
                / f"{name}.jsonl.gz"
            final.parent.mkdir(parents=True, exist_ok=True)
            # mtime=0 and no name in the header: the same content always gives the same bytes.
            with open(final, "wb") as raw, gzip.GzipFile("", "wb", 9, raw, mtime=0) as gz:
                for part in parts[name]:
                    with open(part, "rb") as f:
                        shutil.copyfileobj(f, gz)
            print(f"{name}: {final.stat().st_size} bytes", flush=True)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--only", action="append", choices=sorted(FIXTURES), help="re-records only this one")
    ap.add_argument("--out-dir", type=Path, default=REPO / "tests/fixtures/traces")
    ap.add_argument("--ref", default=REF)
    ap.add_argument("--bot-src", help="a second source directory on the path (the fork's `automata`)")
    ap.add_argument("--python", help="the interpreter (default: the reference's `.venv`)")
    ap.add_argument("--jobs", type=int, default=1, help="games at the same time (1)")
    a = ap.parse_args()
    a.out_dir.mkdir(parents=True, exist_ok=True)
    regravar(a.only or list(FIXTURES), a.ref, a.out_dir, a.jobs, a.bot_src, a.python)


if __name__ == "__main__":
    sys.exit(main())
