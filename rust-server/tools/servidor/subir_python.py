"""Brings up the reference Python server on a test port, to record sessions.

Nothing is written in the reference's tree or in this repo: save, replay, log, reports and
shares go to <output dir>. The replay (`<dir>/replays/<id>.jsonl`) carries in the
first line the game's seed, which the Rust server needs to repeat the session.

Usage (from the root of this repo, with the reference's Python):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src taskset -c 4-7,12-15 nice -n 19 \
      $REF/.venv/bin/python tools/servidor/subir_python.py 18431 /tmp/pyserver

The uvicorn defaults are the same as `goa2/main.py` (no WebSocket option):
permessage-deflate on, ping every 20 s, messages up to 16 MiB.

Draft test hooks (F10), only with the variables; the reference's code is not touched. They serve
so that the `gravar_draft.py` probe repeats in Python what Rust draws with `GOA2_TEST_DRAFT_SEED`
and `GOA2_TEST_SEED`:
- `GOA2_TEST_DRAFT_SEED=<n>`: every `random.Random()` of the draft routes (drawing the teams, the first
  team's coin, the chaos mode cut) is born with the seed `n`;
- `GOA2_TEST_SEED=<n>`: the **first** game created by a `claim` uses the seed `n` (and the
  `game_id` comes from it, as in Rust); the following ones, the usual drawn seed;
- `GOA2_TEST_DRAFT_HEROES=a,b,c`: only these heroes (in Python's registry order) enter the
  draft draw: Rust's ready cast.
"""

import os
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
        "GOA2_CREATE_LIMIT_PER_HOUR": os.environ.get("GOA2_CREATE_LIMIT_PER_HOUR", "1000"),
    }
)

from goa2.server.app import create_app  # noqa: E402  (after the environment variables)


def draft_hooks():
    import random
    import uuid

    from goa2.server import routes_draft

    seed = os.environ.get("GOA2_TEST_DRAFT_SEED")
    if seed:

        class _Random:
            @staticmethod
            def Random():
                return random.Random(int(seed))

        routes_draft.random = _Random
    game_seed = os.environ.get("GOA2_TEST_SEED")
    if game_seed:

        class _Uuid:
            @staticmethod
            def uuid4():
                return uuid.UUID(int=int(game_seed))

        original = routes_draft._maybe_create_game
        used = []

        def pinned(request, md):
            # Only the creation of the first game uses the fixed seed; the draft's id stays drawn.
            if not used:
                routes_draft.uuid = _Uuid
            try:
                original(request, md)
            finally:
                routes_draft.uuid = uuid
                if md.state.game_id:
                    used.append(1)

        routes_draft._maybe_create_game = pinned
    heroes = os.environ.get("GOA2_TEST_DRAFT_HEROES")
    if heroes:
        allowed = set(heroes.split(","))
        real = routes_draft.HeroRegistry

        class _Heroes:
            @staticmethod
            def list_heroes():
                return [h for h in real.list_heroes() if h in allowed]

        routes_draft.HeroRegistry = _Heroes

def unload_hook(app):
    """`GOA2_TEST_UNLOAD=1`: `POST /_test/unload` runs the memory unload of finished games
    (`unload_idle_finished_games`, the real routine) right away, instead of waiting for the idle hour of the
    cleanup loop (`disco.py`, batch D)."""

    @app.post("/_test/unload")
    async def _unload():
        return {"unloaded": await app.state.registry.unload_idle_finished_games(idle_seconds=0)}

    @app.post("/_test/cov")
    async def _cov():
        """Coverage measurement (`varredura`): writes the `coverage` data before the process dies
        by SIGKILL, which does not let `coverage` write on its own. Without `coverage` running, it does nothing."""
        try:
            import coverage
        except ImportError:
            return {"cov": False}
        cov = coverage.Coverage.current()
        if cov is None:
            return {"cov": False}
        cov.stop()
        cov.save()
        cov.start()
        return {"cov": True}


if __name__ == "__main__":
    draft_hooks()
    app = create_app()
    if os.environ.get("GOA2_TEST_UNLOAD"):
        unload_hook(app)
    uvicorn.run(app, host="127.0.0.1", port=PORT, log_level="warning")
