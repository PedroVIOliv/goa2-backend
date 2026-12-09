"""Brings up the reference Python server for the whole-game check (F14).

Like `subir_python.py` (everything in <output dir>, uvicorn defaults), plus a test hook: with
`GOA2_TEST_SEED=<n>` every game created uses the seed `n`, like the Rust server's `GOA2_TEST_SEED`
(which uses the same seed in all games). The first game has the `game_id` of the first 12
digits of the seed, as in Rust; the following ones have a drawn id (two games with the same seed
cannot share the id). The reference's code is not touched: the hook swaps the `uuid` of the `routes_games`
module for one that returns a text whose `int(.., 16)` is the seed and whose `[:12]` cut is the id.

Usage (from the repo root, with the reference's Python; only on the free cpus):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  GOA2_TEST_SEED=12345 PYTHONHASHSEED=0 PYTHONPATH=$REF/src taskset -c 4-7,12-15 nice -n 19 \
      $REF/.venv/bin/python tools/servidor/fecho_subir_python.py 8320 /tmp/py
"""

import os
import secrets
import sys

import uvicorn

PORT = int(sys.argv[1])
OUT = os.path.abspath(sys.argv[2])

os.makedirs(OUT, exist_ok=True)
os.chdir(OUT)
os.environ.update(
    {
        "GOA2_SAVE_DIR": os.path.join(OUT, "games"),
        "GOA2_REPLAY_DIR": os.path.join(OUT, "replays"),
        "GOA2_LOG_DIR": os.path.join(OUT, "logs"),
        "GOA2_BUG_REPORT_DIR": os.path.join(OUT, "bug_reports"),
        "GOA2_SHARE_DIR": os.path.join(OUT, "shares"),
        "GOA2_PREWARM_WORKERS": "0",
        "GOA2_CREATE_LIMIT_PER_HOUR": os.environ.get("GOA2_CREATE_LIMIT_PER_HOUR", "100000"),
    }
)

from goa2.server import routes_games  # noqa: E402  (after the environment variables)
from goa2.server.app import create_app  # noqa: E402


def pin_seed():
    seed = os.environ.get("GOA2_TEST_SEED")
    if not seed:
        return
    seed_hex = f"{int(seed):032x}"
    used = []

    class _Hex(str):
        """The seed in hexadecimal; the `[:12]` cut (the `game_id`) is another one in the following games."""

        game_id = seed_hex[:12]

        def __getitem__(self, key):
            return self.game_id if key == slice(None, 12) else str.__getitem__(self, key)

    class _Uuid:
        hex = None

    class _Module:
        @staticmethod
        def uuid4():
            out = _Uuid()
            hexed = _Hex(seed_hex)
            if used:
                hexed.game_id = secrets.token_hex(6)
            used.append(1)
            out.hex = hexed
            return out

    routes_games.uuid = _Module


if __name__ == "__main__":
    pin_seed()
    uvicorn.run(create_app(), host="127.0.0.1", port=PORT, log_level="warning")
