"""Kills the Rust server in the middle of the game (SIGKILL) and checks that it goes on.

Brings up the real server on a test folder, plays an Arien x Brogan game over WebSocket until
there is an open request, **kills the process** (no warning, closing nothing) and brings up another on the
same folder. Checks, with the same tokens:
  - each player's view and the open request (with the same `request_id`) are identical;
  - an answer to the old request holds, and the log gains a line (the game goes on from where it stopped);
  - after a rewind approved by vote, killing again returns the rewind's state;
  - with `GOA2_MAX_GAMES=1`, the stopped game leaves memory when another is created and comes back, equal,
    on the next access;
  - a pending starting-position swap request (2 x 2, a screen state that the log does not keep)
    survives the death: comes back in both views with the same id, the answer to the earlier id holds, the next
    request has a new id, and whoever already confirmed the card leaves no request behind;
  - with `GOA2_REPLAY=0`, no file is written.

Usage (from the repo root; `websockets` comes from the reference's Python):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  $REF/.venv/bin/python tools/servidor/matar_e_continuar.py target/release/goa2-server 8046 <folder>

Respects the work PC rule: the server comes up with `taskset -c 4-7,12-15 nice -n 19`. Exits with
code 1 if any check fails.
"""

import asyncio
import json
import os
import shutil
import signal
import subprocess
import sys
import time
import urllib.request

from websockets.asyncio.client import connect

BINARY, PORT, DIR = sys.argv[1], int(sys.argv[2]), os.path.abspath(sys.argv[3])
BASE = f"http://127.0.0.1:{PORT}"
WS = f"ws://127.0.0.1:{PORT}"
failures = []


def check(ok, what):
    print(("ok     " if ok else "FAILED ") + what)
    if not ok:
        failures.append(what)


def start(extra=None, directory=DIR):
    env = {
        **os.environ,
        "GOA2_PORT": str(PORT),
        "GOA2_HOST": "127.0.0.1",
        "GOA2_REPLAY_DIR": os.path.join(directory, "replays"),
        "GOA2_SAVE_DIR": os.path.join(directory, "games"),
        **(extra or {}),
    }
    proc = subprocess.Popen(
        ["taskset", "-c", "4-7,12-15", "nice", "-n", "19", BINARY],
        env=env,
        stderr=open(os.path.join(directory, "server.log"), "ab"),
    )
    for _ in range(100):
        try:
            urllib.request.urlopen(BASE + "/heroes").read()
            return proc
        except OSError:
            time.sleep(0.1)
    proc.kill()
    raise RuntimeError("the server did not come up")


def kill(proc):
    """SIGKILL: the process has no chance to close or write anything."""
    proc.send_signal(signal.SIGKILL)
    proc.wait()


def http(method, path, body=None, token=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(req) as res:
            return res.status, json.loads(res.read())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"null")


NEW_GAME = {"map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"],
            "game_type": "LONG"}


class Table:
    """The two players connected, each with the last `STATE_UPDATE` received."""

    def __init__(self, game_id, tokens):
        self.game_id, self.tokens = game_id, tokens
        self.ws, self.latest, self.proposal = {}, {}, {}
        self.tasks = []

    async def open(self):
        for hero, token in self.tokens.items():
            self.ws[hero] = await connect(f"{WS}/games/{self.game_id}/ws?token={token}", max_size=None)
            self.tasks.append(asyncio.create_task(self.read(hero)))
        await asyncio.sleep(0.5)

    async def read(self, hero):
        try:
            async for raw in self.ws[hero]:
                msg = json.loads(raw)
                if msg["type"] == "STATE_UPDATE":
                    self.latest[hero] = msg
                elif msg["type"] == "OVERRIDE_PROPOSED":
                    self.proposal[hero] = msg["proposal_id"]
        except Exception:  # noqa: BLE001  (the connection drops when the server is killed)
            pass

    async def say(self, hero, msg, wait=0.4):
        await self.ws[hero].send(json.dumps(msg))
        await asyncio.sleep(wait)

    async def close(self):
        for t in self.tasks:
            t.cancel()
        for ws in self.ws.values():
            try:
                await ws.close()
            except Exception:  # noqa: BLE001
                pass

    async def fresh(self):
        """Asks for each one's view and returns `{view, input_request, awaiting_input}` per hero."""
        self.latest.clear()
        for hero in self.tokens:
            await self.say(hero, {"type": "GET_VIEW"}, 0.3)
        return {h: {k: m.get(k) for k in ("view", "input_request", "awaiting_input")}
                for h, m in self.latest.items()}

    async def play(self, decisions):
        """Planning (first card) and `decisions` answers (first option)."""
        for hero in self.tokens:
            st = (await self.fresh())[hero]
            me = next(h for t in st["view"]["teams"].values() for h in t["heroes"] if h["id"] == hero)
            await self.say(hero, {"type": "COMMIT_CARD", "card_id": me["hand"][0]["id"]})
        done = 0
        while done < decisions:
            views = await self.fresh()
            hero = next((h for h, s in views.items() if s["input_request"]), None)
            if hero is None:
                break
            req = views[hero]["input_request"]
            options = req.get("options") or req.get("valid_options")
            pick = options[0]["id"] if isinstance(options[0], dict) else options[0]
            await self.say(hero, {"type": "SUBMIT_INPUT", "request_id": req["request_id"], "selection": pick})
            done += 1
        return done


def log_lines(game_id):
    with open(os.path.join(DIR, "replays", f"{game_id}.jsonl"), encoding="utf-8") as f:
        return [json.loads(line) for line in f if line.strip()]


def open_request(views):
    return next((v["input_request"] for v in views.values() if v["input_request"]), None)


async def scenario_kill():
    print("== SIGKILL in the middle of the game ==")
    server = start()
    status, created = http("POST", "/games", NEW_GAME)
    check(status == 201, "game created")
    game_id = created["game_id"]
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    table = Table(game_id, tokens)
    await table.open()
    played = await table.play(3)
    before = await table.fresh()
    request = open_request(before)
    check(played == 3 and request is not None, f"{played} answers played and an open request")
    lines_before = len(log_lines(game_id))
    check(lines_before == 1 + 2 + played, f"the log has {lines_before} lines (header, 2 cards, {played} answers)")
    await table.close()
    kill(server)
    check(server.returncode == -signal.SIGKILL, "server killed with SIGKILL")

    server = start()
    status, again = http("GET", f"/games/{game_id}/spectator-token", token=next(iter(tokens.values())))
    check(status == 200 and again["spectator_token"] == created["spectator_token"], "the tokens hold after coming back")
    table = Table(game_id, tokens)
    await table.open()
    after = await table.fresh()
    check(after == before, "each player's view and the open request are identical")
    check(open_request(after)["request_id"] == request["request_id"], "the open `request_id` is the same")
    # Answers the request from before the death.
    hero = next(h for h, s in after.items() if s["input_request"])
    options = request.get("options") or request.get("valid_options")
    pick = options[0]["id"] if isinstance(options[0], dict) else options[0]
    table.latest.clear()
    await table.say(hero, {"type": "SUBMIT_INPUT", "request_id": request["request_id"], "selection": pick})
    check(len(log_lines(game_id)) == lines_before + 1, "the answer to the old request holds and the log gains a line")

    print("== rewind by vote, then SIGKILL ==")
    first, second = tokens
    total = len(log_lines(game_id)) - 1
    target = max(1, total - 2)
    await table.say(first, {"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": target})
    await table.say(second, {"type": "VOTE_OVERRIDE", "proposal_id": table.proposal[second], "approve": True})
    lines = log_lines(game_id)
    check(lines[-1]["type"] == "ov_rewind" and lines[-1]["to"] == target and len(lines) == total + 2,
          "the rewind was approved and the log only grew (the `ov_rewind` line at the end)")
    rewound = await table.fresh()
    await table.close()
    kill(server)
    server = start()
    table = Table(game_id, tokens)
    await table.open()
    check(await table.fresh() == rewound, "after the rewind and a SIGKILL the game comes back equal")
    await table.close()

    print("== GOA2_MAX_GAMES=1: the stopped one leaves memory and comes back ==")
    kill(server)
    server = start({"GOA2_MAX_GAMES": "1"})
    table = Table(game_id, tokens)
    await table.open()
    snapshot = await table.fresh()
    await table.close()
    await asyncio.sleep(0.3)
    status, other = http("POST", "/games", NEW_GAME)
    check(status == 201, "with the cap full, the stopped game leaves memory and the creation goes through")
    other_tokens = {p["hero_id"]: p["token"] for p in other["player_tokens"]}
    keep = Table(other["game_id"], other_tokens)
    await keep.open()  # the new one has a connection: only the first can leave
    status, _ = http("POST", "/games", NEW_GAME)
    check(status == 503, "with every game connected, the creation gets 503")
    await keep.close()
    await asyncio.sleep(0.3)
    table = Table(game_id, tokens)
    await table.open()
    check(await table.fresh() == snapshot, "the game that left memory comes back from the log, identical")
    await table.close()
    kill(server)


async def scenario_swaps():
    print("== pending swap request, then SIGKILL (2 x 2) ==")
    server = start()
    game = {"map_name": "forgotten_island", "red_heroes": ["Arien", "Rowenna"],
            "blue_heroes": ["Brogan", "Misa"], "game_type": "LONG", "cheats_enabled": True}
    status, created = http("POST", "/games", game)
    check(status == 201, "2 x 2 game created")
    game_id = created["game_id"]
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    arien, rowenna = "hero_arien", "hero_rowenna"

    def requests(table, hero):
        return table.latest[hero]["view"]["starting_position"]["requests"]

    async def swap(table, hero, **kw):
        await table.say(hero, {"type": "STARTING_POSITION", **kw})

    table = Table(game_id, tokens)
    await table.open()
    await swap(table, arien, op="request_swap", target=rowenna)
    await table.say(rowenna, {"type": "GET_VIEW"})
    asked = requests(table, rowenna)
    check(len(asked) == 1, "the request shows up for the one requested")
    check(len(log_lines(game_id)) == 1, "requesting does not go to the log")
    await table.close()
    kill(server)

    server = start()
    table = Table(game_id, tokens)
    await table.open()
    for hero in (arien, rowenna):
        await table.say(hero, {"type": "GET_VIEW"}, 0.3)
    check(requests(table, rowenna) == asked and requests(table, arien) == asked,
          "after the SIGKILL the request comes back in both views, with the same id")
    await swap(table, rowenna, op="respond_swap", request_id=asked[0]["id"], accept=True)
    check(log_lines(game_id)[-1]["type"] == "starting_position", "the answer to the id from before the death holds (the swap enters the log)")
    await swap(table, arien, op="request_swap", target=rowenna)
    await table.say(rowenna, {"type": "GET_VIEW"}, 0.3)
    again = requests(table, rowenna)
    check(len(again) == 1 and again[0]["id"] != asked[0]["id"], "the next request has a new id")
    await table.close()
    kill(server)

    server = start()
    table = Table(game_id, tokens)
    await table.open()
    await table.say(rowenna, {"type": "GET_VIEW"}, 0.3)
    check(requests(table, rowenna) == again, "the second request also comes back")
    me = next(h for t in table.latest[rowenna]["view"]["teams"].values() for h in t["heroes"] if h["id"] == rowenna)
    await table.say(rowenna, {"type": "COMMIT_CARD", "card_id": me["hand"][0]["id"]})
    await table.say(arien, {"type": "GET_VIEW"}, 0.3)
    check(requests(table, arien) == [], "whoever confirms the card erases the request")
    await table.close()
    kill(server)

    server = start()
    table = Table(game_id, tokens)
    await table.open()
    await table.say(arien, {"type": "GET_VIEW"}, 0.3)
    check(requests(table, arien) == [], "and the erased request does not come back after another death")
    await table.close()
    kill(server)


async def scenario_off():
    print("== GOA2_REPLAY=0: nothing on disk ==")
    off = os.path.join(DIR, "off")
    os.makedirs(off, exist_ok=True)
    server = start({"GOA2_REPLAY": "0"}, directory=off)
    status, created = http("POST", "/games", NEW_GAME)
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    table = Table(created["game_id"], tokens)
    await table.open()
    await table.play(2)
    first, second = tokens
    await table.say(first, {"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 1})
    await table.say(second, {"type": "VOTE_OVERRIDE", "proposal_id": table.proposal[second], "approve": True})
    check(not os.path.exists(os.path.join(off, "replays")) and not os.path.exists(os.path.join(off, "games")),
          "no log or meta folder was created")
    status, history = http("GET", f"/games/{created['game_id']}/overrides/history", token=tokens[first])
    check(status == 200 and history == {"total": 0, "decisions": []}, "the history is an empty list")
    await table.close()
    kill(server)
    server = start({"GOA2_REPLAY": "0"}, directory=off)
    status, _ = http("GET", f"/games/{created['game_id']}/spectator-token", token=tokens[first])
    check(status == 401, "without a log the game does not come back after a restart")
    kill(server)


async def main():
    shutil.rmtree(DIR, ignore_errors=True)
    os.makedirs(DIR)
    await scenario_kill()
    await scenario_swaps()
    await scenario_off()
    print("FAILURES:" if failures else "all good", *failures, sep="\n  " if failures else " ")
    sys.exit(1 if failures else 0)


asyncio.run(main())
