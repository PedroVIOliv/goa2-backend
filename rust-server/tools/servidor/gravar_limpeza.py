"""Probe of the server's age-based cleanup (batch C of the sweep): Python decides, Rust checks.

Runs Python's **real** cleanup (`GameRegistry.expire_unjoined_games`, `cleanup_stale_games`,
`unload_idle_finished_games` and `cleanup_old_replays`, with the `GOA2_*_TTL_DAYS` variables) over a
table of games and replays with staged ages (`os.utime`), and records, for each game, what is left:
`registered` (the token still holds), `save` (the game's file) and `replay` (the log). The test
`server/tests/limpeza.rs` redoes each scenario in Rust's `Registry` (`sweep_at`) and checks the same.

The order is Python's clock order: the 5-minute loop (`expire_unjoined_games`) before the 1-hour one
(`cleanup_stale_games`, unload, replays). The `now` is fixed in the recording (`NOW`), and the ages are in
hours relative to it.

Usage (from the repo root; nothing is written outside the given folder):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src taskset -c 4-7,12-15 nice -n 19 \\
      $REF/.venv/bin/python tools/servidor/gravar_limpeza.py /tmp/limpeza tests/fixtures/limpeza.json

With `--loop` the sweep goes through the real `_unjoined_sweep_loop` and `_cleanup_loop` of `app.py` (one pass each, the
`asyncio.sleep` of the loop replaced) instead of calling the routines directly: the recording has to be identical to the
direct one (batch E: it is what proves the loops do nothing but call the routines, in this order).
"""

import asyncio
import json
import os
import shutil
import sys
import time
from pathlib import Path

WORK = Path(sys.argv[1]).resolve()
OUT = Path(sys.argv[2])
LOOP = "--loop" in sys.argv  # run the real background loops of `app.py` instead of calling their routines
H = 3600
D = 24 * H

# Each scenario: name, and what sets it apart. Ages in hours before `now`.
#   joined      a player has already joined (default: yes)
#   decisions   the replay has a move (default: no)
#   created_h   how long ago the game was created
#   save_h      age of the game's file (None: no file)
#   replay_h    age of the log
#   pin         "report" (open report), "resolved" (resolved report), "share" (link)
#   spectator   a spectator is connected
#   finished    the game ended (`GAME_OVER`); `idle_h` is how long since anyone touched it; `connected` a player
#               connected; `override` an open override vote (only the memory unload looks at this)
#   orphan      only the replay, with no game
RUNS = [
    {
        "name": "padrao",
        "env": {},
        "scenarios": [
            {"name": "fresca-aberta", "decisions": True, "created_h": 2, "save_h": 1, "replay_h": 1},
            {"name": "velha-aberta", "decisions": True, "created_h": 7 * 24, "save_h": 6 * 24, "replay_h": 6 * 24},
            {"name": "velha-replay-vencido", "decisions": True, "created_h": 40 * 24, "save_h": 6 * 24, "replay_h": 31 * 24},
            {"name": "velha-replay-vencido-relatorio", "decisions": True, "created_h": 40 * 24, "save_h": 6 * 24, "replay_h": 31 * 24, "pin": "report"},
            {"name": "velha-replay-vencido-link", "decisions": True, "created_h": 40 * 24, "save_h": 6 * 24, "replay_h": 31 * 24, "pin": "share"},
            {"name": "velha-replay-vencido-resolvido", "decisions": True, "created_h": 40 * 24, "save_h": 6 * 24, "replay_h": 31 * 24, "pin": "resolved"},
            {"name": "sem-arquivo", "decisions": True, "created_h": 3, "save_h": None, "replay_h": 1},
            {"name": "nao-aberta-25h", "joined": False, "created_h": 25, "save_h": 25, "replay_h": 25},
            {"name": "nao-aberta-23h", "joined": False, "created_h": 23, "save_h": 23, "replay_h": 23},
            {"name": "nao-aberta-25h-com-jogada", "joined": False, "decisions": True, "created_h": 25, "save_h": 25, "replay_h": 25},
            {"name": "nao-aberta-25h-relatorio", "joined": False, "created_h": 25, "save_h": 25, "replay_h": 25, "pin": "report"},
            {"name": "nao-aberta-25h-link", "joined": False, "created_h": 25, "save_h": 25, "replay_h": 25, "pin": "share"},
            {"name": "nao-aberta-25h-espectador", "joined": False, "created_h": 25, "save_h": 25, "replay_h": 25, "spectator": True},
            {"name": "nao-aberta-6d", "joined": False, "created_h": 6 * 24, "save_h": 6 * 24, "replay_h": 6 * 24},
            {"name": "nao-aberta-6d-link", "joined": False, "created_h": 6 * 24, "save_h": 6 * 24, "replay_h": 6 * 24, "pin": "share"},
            {"name": "aberta-25h", "decisions": True, "created_h": 25, "save_h": 25, "replay_h": 25},
            {"name": "orfao-29d", "orphan": True, "replay_h": 29 * 24},
            {"name": "orfao-31d", "orphan": True, "replay_h": 31 * 24},
            {"name": "orfao-31d-relatorio", "orphan": True, "replay_h": 31 * 24, "pin": "report"},
            {"name": "orfao-31d-link", "orphan": True, "replay_h": 31 * 24, "pin": "share"},
        ],
    },
    {
        # The memory unload of finished games stopped for more than 1 h (`loaded` is what is left in
        # memory; the token holds in all of them, the game comes back from the file on the next access).
        "name": "descarga",
        "env": {},
        "scenarios": [
            {"name": "acabada-parada-2h", "finished": True, "idle_h": 2, "created_h": 3, "save_h": 2, "replay_h": 2},
            {"name": "acabada-parada-30min", "finished": True, "idle_h": 0.5, "created_h": 3, "save_h": 2, "replay_h": 2},
            {"name": "acabada-com-jogador", "finished": True, "idle_h": 2, "connected": True, "created_h": 3, "save_h": 2, "replay_h": 2},
            {"name": "acabada-com-espectador", "finished": True, "idle_h": 2, "spectator": True, "created_h": 3, "save_h": 2, "replay_h": 2},
            {"name": "acabada-com-votacao", "finished": True, "idle_h": 2, "override": True, "created_h": 3, "save_h": 2, "replay_h": 2},
            {"name": "andando-parada-2h", "idle_h": 2, "created_h": 3, "save_h": 2, "replay_h": 2},
        ],
    },
    {
        # The two loose deadlines: the games' TTL above the replays'.
        "name": "partida-dura-mais-que-o-replay",
        "env": {"GOA2_GAME_TTL_DAYS": "60"},
        "scenarios": [
            {"name": "viva-replay-velho", "decisions": True, "created_h": 41 * 24, "save_h": 40 * 24, "replay_h": 40 * 24},
        ],
    },
    {
        # `0` in Python does not turn off: everything that has an age goes past the limit.
        "name": "ttl-zero",
        "env": {"GOA2_GAME_TTL_DAYS": "0"},
        "scenarios": [
            {"name": "fresca", "decisions": True, "created_h": 2, "save_h": 1, "replay_h": 1},
        ],
    },
]


def main():
    shutil.rmtree(WORK, ignore_errors=True)
    results = []
    for run in RUNS:
        results.append(play(run))
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps(results, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    print("recorded", OUT, sum(len(r["scenarios"]) for r in results), "scenarios")


def play(run):
    base = WORK / run["name"]
    dirs = {
        "GOA2_SAVE_DIR": base / "games",
        "GOA2_REPLAY_DIR": base / "replays",
        "GOA2_LOG_DIR": base / "logs",
        "GOA2_BUG_REPORT_DIR": base / "bug_reports",
        "GOA2_SHARE_DIR": base / "shares",
    }
    for key in ("GOA2_GAME_TTL_DAYS", "GOA2_REPLAY_TTL_DAYS"):
        os.environ.pop(key, None)
    for key, path in dirs.items():
        path.mkdir(parents=True, exist_ok=True)
        os.environ[key] = str(path)
    os.environ.update(run["env"])

    from goa2.engine.session import GameSession
    from goa2.engine.setup import GameSetup
    from goa2.server.map_paths import resolve_map_path
    from goa2.server.registry import GameRegistry

    reg = GameRegistry(save_dir=str(dirs["GOA2_SAVE_DIR"]))
    now = time.time()
    tokens = {}
    for n, sc in enumerate(run["scenarios"], start=1):
        game_id = f"{run['name'][:3]}{n:02d}".replace("-", "x") + "0" * 6
        sc["game_id"] = game_id
        replay = dirs["GOA2_REPLAY_DIR"] / f"{game_id}.jsonl"
        if sc.get("orphan"):
            replay.write_text('{"type":"setup"}\n')
            set_age(replay, now, sc["replay_h"])
        else:
            state = GameSetup.create_game(
                resolve_map_path("forgotten_island"), ["Arien"], ["Brogan"], False, "LONG", seed=n
            )
            game = reg.create_game(GameSession(state), ["hero_arien", "hero_brogan"], game_id=game_id)
            game.replay_recorder.record_setup(
                map_name="forgotten_island", red_heroes=["Arien"], blue_heroes=["Brogan"],
                game_type="LONG", cheats=False, seed=n,
            )
            if sc.get("decisions"):
                game.replay_recorder.record_commit("hero_arien", "x", 1, 1)
            game.joined = sc.get("joined", True)
            game.created_at = now - sc["created_h"] * H
            if sc.get("spectator"):
                game.spectator_ws_connections[1] = object()
            if sc.get("connected"):
                game.ws_connections["hero_arien"] = object()
            if sc.get("override"):
                game.pending_override = object()
            if sc.get("finished"):
                from goa2.domain.models import GamePhase

                game.session.state.phase = GamePhase.GAME_OVER
            if "idle_h" in sc:
                game.last_access = time.monotonic() - sc["idle_h"] * H
            reg.save_game(game_id)
            save = dirs["GOA2_SAVE_DIR"] / f"{game_id}.json"
            if sc["save_h"] is None:
                save.unlink()
            else:
                set_age(save, now, sc["save_h"])
            set_age(replay, now, sc["replay_h"])
            tokens[game_id] = next(iter(game.player_tokens))
        pin = sc.get("pin")
        if pin in ("report", "resolved"):
            (dirs["GOA2_BUG_REPORT_DIR"] / f"br_{n:08d}.json").write_text(json.dumps({
                "id": f"br_{n:08d}", "game_id": game_id, "title": "t", "description": "d",
                "reporter_hero": None, "decision_index": 0, "round": 1, "turn": 1,
                "status": "open" if pin == "report" else "resolved", "created_at": 1.0, "resolved_at": None,
            }))
        if pin == "share":
            share = dirs["GOA2_SHARE_DIR"] / f"tok{n:08d}"
            share.mkdir()
            (share / "meta.json").write_text(json.dumps({"token": share.name, "game_id": game_id, "total_decisions": 0}))

    from goa2.server import app
    from goa2.server.replay import cleanup_old_replays

    async def sweep():
        await reg.expire_unjoined_games()  # the 5-minute loop
        reg.cleanup_stale_games(max_age_seconds=app._game_ttl_days() * 86400)  # the 1-hour one
        await reg.unload_idle_finished_games()
        cleanup_old_replays()

    async def sweep_by_the_loops():
        """The same sweep through the **real** `_unjoined_sweep_loop` and `_cleanup_loop` of `app.py`:
        each one's first `asyncio.sleep` returns at once and the second cancels it, so a loop runs one pass."""

        class OnePass:
            def __init__(self):
                self.slept = {}

            async def sleep(self, seconds):
                self.slept[seconds] = self.slept.get(seconds, 0) + 1
                if self.slept[seconds] > 1:
                    raise asyncio.CancelledError

            def __getattr__(self, name):
                return getattr(asyncio, name)

        real = app.asyncio
        app.asyncio = OnePass()
        try:
            for loop in (app._unjoined_sweep_loop, app._cleanup_loop):  # the 5-minute one first
                try:
                    await loop(reg)
                except asyncio.CancelledError:
                    pass
        finally:
            app.asyncio = real

    asyncio.run(sweep_by_the_loops() if LOOP else sweep())
    for sc in run["scenarios"]:
        game_id = sc["game_id"]
        token = tokens.get(game_id)
        sc["expected"] = {
            "registered": token is not None and reg.resolve_token(token) is not None,
            "save": (dirs["GOA2_SAVE_DIR"] / f"{game_id}.json").exists(),
            "replay": (dirs["GOA2_REPLAY_DIR"] / f"{game_id}.jsonl").exists(),
            "loaded": reg.is_loaded(game_id),
        }
    return {"name": run["name"], "env": run["env"], "scenarios": run["scenarios"]}


def set_age(path, now, hours):
    when = now - hours * H
    os.utime(path, (when, when))


if __name__ == "__main__":
    main()
