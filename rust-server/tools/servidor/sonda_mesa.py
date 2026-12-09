"""The table's WebSocket and `POST /pass` (batch E of the sweep): Python decides, Rust checks.

The same script on the reference Python server and on Rust, with the same seed, must give the same answers
(`comparar_rest.py` compares the two outputs: one line per step, with what each connection received, in order). The server
comes up here with `GOA2_OVERRIDE_TIMEOUT_SECONDS=2`, so a proposal that nobody votes expires within the probe.

Usage (from the repo root, with the reference's Python, which has `websockets`):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  $REF/.venv/bin/python tools/servidor/sonda_mesa.py python 8610 <folder> <output.jsonl>
  $REF/.venv/bin/python tools/servidor/sonda_mesa.py rust 8611 <folder> <output.jsonl> --semente <Python's>
  python3 tools/servidor/comparar_rest.py <python.jsonl> <rust.jsonl>
With `--cena emmitt` (one game per server, so the seed is of the first): a hero who plays two cards, see `scenario_emmitt`.

What it does, with Arien, Brogan and a spectator connected:
- a `PING` at a card that is on the table (Arien's, after he committed it), at the other team's, two `PING` in a row (the second
  is dropped, `PING_MIN_INTERVAL_SECONDS`), two `POINTER` in a row, `POINTER` hidden and `POINTER` at a hero's zone;
- the `pause` proposal in a game with no clock (refused);
- a proposal that nobody votes on and expires (`_expire_override`), and a vote on it afterwards;
- Brogan's hand taken to the discard by overrides (a vote each) and `POST /pass` for him: the only way to have a hero
  who can pass by REST (`pass_turn`); the same call with a full hand, from the other hero, is refused;
- with only Arien still connected, a proposal is applied at once (the proposer's own yes is the majority);
- at the end, the decision history seen by the three, the rollback, and the replay of the game walked decision by decision.

Each line of the output is `{"n", "rotulo", "metodo", "caminho", "status", "corpo"}`. The drawn ids become `<id1>`...; the
views, a hash of their content. Respects the work PC's rule: the server comes up with `taskset -c 4-7,12-15 nice -n 19`.
"""

import argparse
import asyncio
import hashlib
import json
import os
import re
import shlex
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.request

from websockets.asyncio.client import connect

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
REF = os.environ.get("GOA2_REF", "/var/www/html/goa2/goa2-backend.wt/ludoroo-ai")

_args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
_args.add_argument("servidor", choices=["python", "rust"])
_args.add_argument("port", type=int)
_args.add_argument("pasta")
_args.add_argument("saida")
_args.add_argument("--semente", type=int, default=0)
_args.add_argument("--cena", choices=["mesa", "emmitt"], default="mesa",
                   help="`mesa` (default): Arien and Brogan; `emmitt`: a hero who plays two cards (one game per server: the seed is of the first)")
_args.add_argument("--binario", default=os.path.join(ROOT, "target/release/goa2-server"))
opts = _args.parse_args()

PORT = opts.port
DIR = os.path.abspath(opts.pasta)
BASE = f"http://127.0.0.1:{PORT}"
WS = f"ws://127.0.0.1:{PORT}"
PY = opts.servidor == "python"
ID_RE = re.compile(r"\b(?:[0-9a-f]{32}|[0-9a-f]{12})\b")  # request ids (32) and proposal ids (12)
QUIET = 0.6  # seconds of silence that close a step
out = open(opts.saida, "w")
seen_ids = {}
counter = 0
GAMES = {}
proc = None


def anon(text):
    text = text.replace(DIR, "<dir>")
    for gid, name in GAMES.items():
        text = text.replace(gid, name)

    def swap(m):
        return seen_ids.setdefault(m.group(0), f"<id{len(seen_ids) + 1}>")

    return ID_RE.sub(swap, text)


def start():
    global proc
    os.makedirs(DIR, exist_ok=True)
    log = open(DIR + ".server.log", "ab")
    pin = ["taskset", "-c", "4-7,12-15", "nice", "-n", "19"]
    dirs = {name: os.path.join(DIR, sub) for name, sub in [
        ("GOA2_REPLAY_DIR", "replays"), ("GOA2_SAVE_DIR", "games"), ("GOA2_LOG_DIR", "logs"),
        ("GOA2_BUG_REPORT_DIR", "bug_reports"), ("GOA2_SHARE_DIR", "shares")]}
    env = dict(os.environ)
    env["GOA2_OVERRIDE_TIMEOUT_SECONDS"] = "2"
    env["GOA2_REPLAY_API"] = "1"  # the replay routes open (no admin token) for the walk at the end
    if PY:
        env.update({"PYTHONHASHSEED": "0", "PYTHONPATH": f"{REF}/src"})
        launch = shlex.split(os.environ.get("GOA2_PY_LAUNCH", sys.executable))
        cmd = pin + [*launch, os.path.join(ROOT, "tools/servidor/subir_python.py"), str(PORT), DIR]
        cwd = ROOT
    else:
        env.update({"GOA2_PORT": str(PORT), "GOA2_HOST": "127.0.0.1", "GOA2_CREATE_LIMIT_PER_HOUR": "1000", **dirs})
        if opts.semente:
            env["GOA2_TEST_SEED"] = str(opts.semente)
        cmd = pin + [opts.binario]
        cwd = DIR
    proc = subprocess.Popen(cmd, env=env, cwd=cwd, stdout=log, stderr=log)
    for _ in range(300):
        try:
            urllib.request.urlopen(BASE + "/heroes").read()
            return True
        except OSError:
            if proc.poll() is not None:
                return False
            time.sleep(0.1)
    proc.kill()
    return False


def stop(sig):
    if PY and os.environ.get("GOA2_PY_COV"):  # the coverage measurement records before the process dies
        try:
            http("POST", "/_test/cov")
        except Exception:
            pass
    proc.send_signal(sig)
    try:
        proc.wait(timeout=30)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()


def http(method, path, body=None, token=None, timeout=120):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    if token is not None:
        req.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as res:
            return res.status, res.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def write(label, method, path, status, shown):
    global counter
    counter += 1
    line = {"n": counter, "rotulo": label, "metodo": method, "caminho": anon(path), "status": status,
            "corpo": json.loads(anon(json.dumps(shown, ensure_ascii=False)))}
    out.write(json.dumps(line, ensure_ascii=False) + "\n")
    out.flush()


def call(label, method, path, token=None, body=None, show=None, quiet=False):
    status, text = http(method, path, body, token)
    try:
        parsed = json.loads(text) if text else None
    except ValueError:
        parsed = {"_texto": text[:200]}
    if quiet:
        return status, parsed
    shown = parsed
    if method == "POST" and path == "/games" and status == 201:
        shown = {"game_id": "<game>", "player_tokens": [{**p, "token": "<token>"} for p in parsed["player_tokens"]],
                 "spectator_token": "<token>"}
    if show is not None and status == 200:
        shown = show(parsed)
    write(label, method, path, status, shown)
    return status, parsed


def digest(value):
    """A hash of a view: the content, with the drawn ids in order of appearance."""
    return hashlib.sha1(anon(json.dumps(value, sort_keys=True)).encode()).hexdigest()[:16]


def action_result(body):
    shown = {k: v for k, v in body.items() if k not in ("view", "events", "input_request", "state")}
    return {**shown, "events": [e.get("type") for e in body.get("events", [])], "view": digest(body.get("view")),
            "request": (body.get("input_request") or {}).get("type")}


def short(frame):
    """What a frame says, without the whole view and without the times."""
    kind = frame.get("type")
    if kind in ("STATE_UPDATE", "ACTION_RESULT"):
        return {**{k: v for k, v in frame.items() if k not in ("view", "events", "input_request", "state", "result")},
                "events": [e.get("type") for e in frame.get("events", [])],
                "view": digest(frame.get("view") or frame.get("state")),
                "request": (frame.get("input_request") or {}).get("type")}
    return {k: v for k, v in frame.items() if k not in ("expires_at", "created_at", "ts")}


class Seat:
    def __init__(self, name, ws):
        self.name, self.ws, self.frames = name, ws, []
        self.task = asyncio.create_task(self.read())

    async def read(self):
        try:
            async for raw in self.ws:
                self.frames.append((time.monotonic(), json.loads(raw)))
        except Exception:
            pass


class Table:
    def __init__(self):
        self.seats = {}
        self.last = 0.0
        self.proposal = None  # the open proposal's id, from the `OVERRIDE_PROPOSED`

    async def open(self, name, token):
        ws = await connect(f"{WS}/games/{GAMES_ID[0]}/ws?token={token}", max_size=None)
        self.seats[name] = Seat(name, ws)

    async def quiet(self, minimum=QUIET):
        """Waits until nothing arrives for `minimum` seconds."""
        while True:
            newest = max((f[0] for s in self.seats.values() for f in s.frames), default=0.0)
            if time.monotonic() - max(newest, self.last) >= minimum:
                return
            await asyncio.sleep(0.05)

    async def step(self, label, sends, minimum=QUIET):
        """`sends`: `(seat, message)` in order and without waiting between them. Records what each seat received."""
        for s in self.seats.values():
            s.frames.clear()
        self.last = time.monotonic()
        for name, msg in sends:
            raw = msg if isinstance(msg, str) else json.dumps(msg)
            await self.seats[name].ws.send(raw)
        await self.quiet(minimum)
        received = {n: [short(f) for _, f in s.frames] for n, s in self.seats.items()}
        for s in self.seats.values():
            for _, f in s.frames:
                if f.get("type") == "OVERRIDE_PROPOSED":
                    self.proposal = f["proposal_id"]
        write(label, "WS", "-", 0, received)
        return received

    async def wait(self, seconds):
        await asyncio.sleep(seconds)

    async def close(self):
        for s in self.seats.values():
            await s.ws.close()


GAMES_ID = [""]


def replay_state(body):
    """What matters from `/replays/{id}/state`: the position, the winner and a hash of the whole omniscient view."""
    return {"position": body["position"], "winner": body["winner"], "view": digest(body["view"])}


def replay_meta(body):
    kinds = {}
    for d in body["decisions"]:
        kinds[d["type"]] = kinds.get(d["type"], 0) + 1
    return {"setup": sorted(body["setup"]), "decisions": len(body["decisions"]), "types": kinds}


def own_hero(view, hero_id):
    for team in view["teams"].values():
        for hero in team["heroes"]:
            if hero["id"] == hero_id:
                return hero
    raise KeyError(hero_id)


async def scenario():
    body = {"map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"],
            "cheats_enabled": True, "game_type": "QUICK", "time_control": None, "player_names": {}}
    _, created = call("creates the game", "POST", "/games", body=body)
    game = created["game_id"]
    GAMES[game] = "<game>"
    GAMES_ID[0] = game
    me = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    spectator = created["spectator_token"]
    path = f"/games/{game}"
    table = Table()
    await table.open("arien", me["hero_arien"])
    await table.open("brogan", me["hero_brogan"])
    await table.open("spectator", spectator)
    await table.wait(1.0)  # what the connections announce settles before the first step starts to listen (a loaded machine)
    await table.step("the three connect", [])
    _, view = call("", "GET", path, token=me["hero_arien"], quiet=True)
    card = own_hero(view["view"], "hero_arien")["hand"][0]["id"]

    # Before any card is committed a hero may move his starting space: the log records it (`starting_position`).
    position = view["view"].get("starting_position") or {"destinations": []}
    if position["destinations"]:
        await table.step("Arien moves his starting space", [("arien", {"type": "STARTING_POSITION", "op": "move",
                                                                        "destination": position["destinations"][0]})])
        await table.step("Arien asks for the same space again (refused)", [("arien", {"type": "STARTING_POSITION", "op": "move",
                                                                                      "destination": position["destinations"][0]})])
    ping_hex = {"type": "PING", "target": {"kind": "HEX", "hex": {"q": 0, "r": 0, "s": 0}}}
    ping_card = lambda hero: {"type": "PING", "target": {"kind": "CARD", "hero_id": hero, "zone": "CURRENT"}}  # noqa: E731
    pointer = {"type": "POINTER", "x": 1.5, "z": -2}
    await table.step("Arien commits a card", [("arien", {"type": "COMMIT_CARD", "card_id": card, "client_action_id": "c1"})])
    # A second commit by a hero who already committed (`commit_card`: one card per turn), and a card that is not in his hand.
    second = own_hero(view["view"], "hero_arien")["hand"][1]["id"]
    await table.step("Arien commits a second card (refused)", [("arien", {"type": "COMMIT_CARD", "card_id": second})])
    call("Arien commits a second card through REST (refused)", "POST", path + "/cards", token=me["hero_arien"],
         body={"card_id": second}, show=lambda b: b)
    await table.step("Brogan commits a card that is not in his hand", [("brogan", {"type": "COMMIT_CARD", "card_id": card})])
    # The cards on the table are pinged only in planning; the spacing between two pings is 0.45 s.
    await table.step("PING at Arien's card that is on the table", [("arien", ping_card("hero_arien"))])
    await table.wait(0.5)
    await table.step("PING at the card of the other team that is on the table", [("brogan", ping_card("hero_arien"))])
    await table.wait(0.5)
    await table.step("PING at the other's card that is not on the table", [("arien", ping_card("hero_brogan"))])
    await table.wait(0.5)
    await table.step("two PING in a row: the second is dropped", [("arien", ping_hex), ("arien", ping_hex)])
    await table.wait(0.5)
    await table.step("PING after the interval", [("arien", ping_hex)])
    await table.step("two POINTER in a row: the second is dropped", [("arien", pointer), ("arien", pointer)])
    await table.wait(0.2)
    await table.step("POINTER hidden", [("arien", {"type": "POINTER", "hidden": True})])
    await table.wait(0.2)
    await table.step("POINTER at a hero's zone", [("arien", {"type": "POINTER", "target_hero_id": "hero_brogan", "zone": "COMMIT"})])
    await table.wait(0.2)
    await table.step("POINTER from the spectator", [("spectator", {"type": "POINTER", "hidden": True})])
    await table.step("pause with no clock in the game", [("arien", {"type": "PROPOSE_OVERRIDE", "family": "pause",
                                                                   "client_action_id": "z1"})])

    # A proposal nobody votes on expires (2 s); a vote after that finds nothing.
    await table.step("Arien proposes a change of gold", [("arien", {"type": "PROPOSE_OVERRIDE", "family": "patch", "op": "set_gold",
                                                                   "args": {"hero_id": "hero_arien", "value": 7},
                                                                   "client_action_id": "o1"})])
    stale = table.proposal
    await table.step("nobody votes: the proposal expires", [], minimum=3.2)
    await table.step("a vote on the proposal that expired", [("brogan", {"type": "VOTE_OVERRIDE", "proposal_id": stale,
                                                                        "approve": True})])
    # Brogan's hand goes to the discard, a proposal and a vote each, and he passes through REST.
    call("Brogan cannot pass with the hand full", "POST", path + "/pass", token=me["hero_brogan"])
    call("Arien cannot pass: he already committed his card", "POST", path + "/pass", token=me["hero_arien"])
    _, view = call("", "GET", path, token=me["hero_brogan"], quiet=True)
    hand = [c["id"] for c in own_hero(view["view"], "hero_brogan")["hand"]]
    for k, card in enumerate(hand):
        await table.step(f"Brogan proposes to take card {k + 1} of his hand to the discard", [
            ("brogan", {"type": "PROPOSE_OVERRIDE", "family": "patch", "op": "move_card", "client_action_id": f"m{k}",
                        "args": {"hero_id": "hero_brogan", "card_id": card, "zone": "discard"}})])
        await table.step(f"Arien approves ({k + 1})", [("arien", {"type": "VOTE_OVERRIDE", "proposal_id": table.proposal,
                                                                  "approve": True})])
    call("Brogan passes through REST", "POST", path + "/pass", token=me["hero_brogan"], show=action_result)
    await table.wait(QUIET)
    await table.step("what the connections still hear", [])
    call("Brogan passes again (already passed)", "POST", path + "/pass", token=me["hero_brogan"])
    call("the view of Brogan afterwards", "GET", path, token=me["hero_brogan"],
         show=lambda b: {"phase": b["view"]["phase"], "round": b["view"]["round"], "turn": b["view"]["turn"],
                         "view": digest(b["view"]), "request": (b.get("input_request") or {}).get("type")})
    # With only one player connected the proposer's own yes is the majority: the proposal is applied at once.
    await table.seats["brogan"].ws.close()
    await table.seats["spectator"].ws.close()
    await table.wait(0.3)
    await table.step("Arien alone proposes a change of gold: his vote is the majority", [
        ("arien", {"type": "PROPOSE_OVERRIDE", "family": "patch", "op": "set_gold", "client_action_id": "o9",
                   "args": {"hero_id": "hero_arien", "value": 9}})])
    await table.close()
    # The decision history, as each of the three sees it (the card labels follow what each is entitled to), and the
    # rollback with nothing to undo (`rollback_action`: 400 for the actor, 403 for the other, 403 for the spectator).
    for who, token in (("Arien", me["hero_arien"]), ("Brogan", me["hero_brogan"]), ("the spectator", spectator)):
        call(f"the decision history seen by {who}", "GET", path + "/overrides/history", token=token, show=lambda b: b)
    call("the decision history of a game that does not exist", "GET", "/games/naoexiste/overrides/history", token=me["hero_arien"])
    _, now = call("", "GET", path, token=me["hero_arien"], quiet=True)
    actor = now["view"].get("current_actor_id")
    for who, token in (("Arien", me["hero_arien"]), ("Brogan", me["hero_brogan"]), ("the spectator", spectator)):
        call(f"rollback with nothing to undo by {who} (the actor is {actor})", "POST", path + "/rollback", token=token,
             show=lambda b: b)
    walk_replay(game)
    return game


def walk_replay(game):
    """The log of the game, walked decision by decision: every kind of decision above (a starting space, commits, passes,
    patches, take-backs) goes through `_apply_decision` of the replay, and the omniscient views must agree."""
    call("the replay's metadata", "GET", f"/replays/{game}", show=replay_meta)
    _, meta = call("", "GET", f"/replays/{game}", quiet=True)
    for k in range(len(meta["decisions"]) + 1):
        call(f"replay state at decision {k}", "GET", f"/replays/{game}/state?decision={k}", show=replay_state)


async def scenario_emmitt():
    """A hero who plays two cards (Emmitt at level 8, Alternative Timelines): the second commit, the `PING` at the card that
    is pending as the extra one, the take-back in LIFO order, the refusals and the finish of planning."""
    body = {"map_name": "forgotten_island", "red_heroes": ["Emmitt"], "blue_heroes": ["Brogan"],
            "cheats_enabled": True, "game_type": "QUICK", "time_control": None, "player_names": {}}
    _, created = call("creates the game", "POST", "/games", body=body)
    game = created["game_id"]
    GAMES[game] = "<game>"
    GAMES_ID[0] = game
    me = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    path = f"/games/{game}"
    table = Table()
    await table.open("emmitt", me["hero_emmitt"])
    await table.open("brogan", me["hero_brogan"])
    await table.wait(1.0)
    await table.step("the two connect", [])
    commit = lambda card: ("emmitt", {"type": "COMMIT_CARD", "card_id": card})  # noqa: E731
    _, view = call("", "GET", path, token=me["hero_emmitt"], quiet=True)
    hand = [c["id"] for c in own_hero(view["view"], "hero_emmitt")["hand"]]
    extra = {"type": "PING", "target": {"kind": "CARD", "hero_id": "hero_emmitt", "zone": "EXTRA"}}
    # Level 8 takes the two-card ultimate into play.
    await table.step("Emmitt proposes level 8", [("emmitt", {"type": "PROPOSE_OVERRIDE", "family": "patch", "op": "set_level",
                                                              "args": {"hero_id": "hero_emmitt", "value": 8},
                                                              "client_action_id": "l1"})])
    await table.step("Brogan approves", [("brogan", {"type": "VOTE_OVERRIDE", "proposal_id": table.proposal, "approve": True})])
    await table.step("Emmitt commits the first card", [commit(hand[0])])
    await table.step("PING at the extra card with only one committed (it is not on the table)", [("emmitt", extra)])
    await table.wait(0.5)
    await table.step("Emmitt commits a second card", [commit(hand[1])])
    await table.step("PING at the extra card while the second is pending", [("emmitt", extra)])
    await table.step("Emmitt commits a third card (refused)", [commit(hand[2])])
    await table.step("Emmitt takes back the second card", [("emmitt", {"type": "UNCOMMIT_CARD"})])
    await table.step("Emmitt takes back the first card", [("emmitt", {"type": "UNCOMMIT_CARD"})])
    await table.step("Emmitt takes back with nothing committed (refused)", [("emmitt", {"type": "UNCOMMIT_CARD"})])
    await table.step("Emmitt commits the second card of the hand first", [commit(hand[1])])
    await table.step("and a second one", [commit(hand[2])])
    await table.step("Emmitt finishes planning with both", [("emmitt", {"type": "FINISH_PLANNING"})])
    await table.step("Emmitt finishes planning again (answered like the first time)", [("emmitt", {"type": "FINISH_PLANNING"})])
    _, brogan_view = call("", "GET", path, token=me["hero_brogan"], quiet=True)
    await table.step("Brogan commits and the turn is revealed", [
        ("brogan", {"type": "COMMIT_CARD", "card_id": own_hero(brogan_view["view"], "hero_brogan")["hand"][0]["id"]})])
    call("the view of Emmitt afterwards", "GET", path, token=me["hero_emmitt"],
         show=lambda b: {"phase": b["view"]["phase"], "round": b["view"]["round"], "turn": b["view"]["turn"],
                         "view": digest(b["view"]), "request": (b.get("input_request") or {}).get("type")})
    await table.close()
    walk_replay(game)
    return game


def main():
    if not start():
        print("the server did not come up", file=sys.stderr)
        sys.exit(1)
    game = asyncio.run(scenario() if opts.cena == "mesa" else scenario_emmitt())
    stop(signal.SIGTERM)
    try:
        head = open(os.path.join(DIR, "replays", f"{game}.jsonl")).readline()
        print("seed:", json.loads(head).get("seed"))
    except (OSError, ValueError):
        print("seed: (unreadable log)")
    print(f"{counter} lines recorded in {opts.saida}")


try:
    main()
finally:
    if proc is not None and proc.poll() is None:
        proc.kill()
        proc.wait()
