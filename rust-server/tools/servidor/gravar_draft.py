"""Probes the draft of a game server as the browser would use it and records what it saw (F10).

Serves the reference Python server (`subir_python.py`) and the Rust server: the same
probe on both, with the same seeds, has to give the same answers, the same errors and the
same WebSocket messages (`docs/pesquisa/servidor-rust.md`, section 7). `comparar_draft.py`
does the comparing.

Usage (the reference's Python has `websockets`). The two servers come up with the same seeds
and the same cast (`GOA2_TEST_DRAFT_SEED`, `GOA2_TEST_SEED`, `GOA2_TEST_DRAFT_HEROES`: Python
reads them in `subir_python.py` itself; Rust, from the environment) and with a generous creation limit:
  $REF/.venv/bin/python tools/servidor/gravar_draft.py <port> <output.jsonl> [--silencio S]

What the probe does, in order (each stretch is a section that the comparator names):

1. `create`: the `POST /drafts` with every possible defect (crooked JSON, without a JSON `Content-Type`,
   a body that is not an object, missing field, wrong type, blank name, invalid `time_control`,
   wrong `game_type`, mode, stars and map, all together for the order of the checks, the chaos
   without the whole cast) and the maps and the modes;
2. `lobby`: a six-player lobby: viewing with no credential, with a crooked credential, from another
   draft, as a spectator; joining with a blank, long and accented name, the seventh refused;
   teams (right, invalid, spectator), captain (the host, the guest, who does not exist, who
   left the team), shuffling the teams, changing each setting (and each defect of it, in the order of the
   checks), and all the refusals of `start` (not the host, total that is not a game size,
   empty team, unbalanced teams, chaos with different teams, too many stars cut, what
   stays in the lobby after a refused `start`); the `start`; and everything that stops being valid afterwards;
3. `game-*`: a draft of each mode, end to end, with two or three open sockets (the
   host, a guest, the spectator) and each message that arrives: the action refusals (spectator,
   wrong team and captain, hero outside the cast, already banned, already chosen), the actions, the refusals of
   `claim` (spectator, hero that is not the team's, another player's hero), the `claim`s and, in the last, the
   creation of the game. In the first (the fixed-seed game) the probe also enters the game
   created by the game's WebSocket, as player and as spectator, and records the first message;
4. `ws`: the draft's WebSocket: the refused handshakes, `GET_VIEW`, text that is not JSON, unknown
   types, and the inputs where Rust answers differently from Python on purpose (connections
   `dif-*`, table in `comparar_draft.py`).

Each frame goes to <output.jsonl>, one line per frame:
- `{"dir": "rest", ...}`: the request (`as` who, method, path, body, `Content-Type`) and the response
  (status, `Content-Type`, body);
- `{"dir": "recv"|"send"|"close"|"reject", "conn": name, ...}`: the WebSocket.
The drawn ids and tokens come out swapped for labels (`D1`, `D1:p2`, `D1:spec`, `G1`...) at the
end, in the order the probe got to know them; `created_at` becomes `TS`.
"""

import argparse
import asyncio
import json
import re
import urllib.error
import urllib.request

from websockets.asyncio.client import connect
from websockets.exceptions import ConnectionClosed, InvalidStatus

_args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
_args.add_argument("port", type=int)
_args.add_argument("saida")
_args.add_argument("--silencio", type=float, default=0.12, metavar="S")
_opts = _args.parse_args()
PORT = _opts.port
OUT = _opts.saida
QUIET = _opts.silencio
BASE = f"http://127.0.0.1:{PORT}"
WS = f"ws://127.0.0.1:{PORT}"

# Two lanes: both servers accept the map in the draft (since the multi-lane push).
MULTI_LANE_MAP = "across_the_river"
TIME_CONTROL = {
    "planning_allowance_seconds": 30,
    "resolution_allowance_seconds": 3,
    "initiative_bonus_seconds": 0,
    "response_grant_seconds": 3,
    "initial_time_bank_seconds": 0,
    "time_bank_increment_seconds": 0,
    "max_time_bank_seconds": 0,
    "upgrade_allowance_seconds": 30,
    "automatic_turn_limit": 0,
    "enforce_timeouts": True,
}

LOG = []  # the frames, in the order they arrived
LABELS = {}  # drawn value -> label
SECTION = ["start"]
conns = {}  # name -> the open connection


class Lobby:
    """A draft: the number, the id and the token of each one (`p1`, `p2`..., `spec`)."""

    count = 0

    def __init__(self, response):
        Lobby.count += 1
        self.n = Lobby.count
        self.id = response["draft_id"]
        self.tok = {"p1": response["player_token"], "spec": response["spectator_token"]}
        learn(self.id, f"D{self.n}")
        learn(self.tok["p1"], f"D{self.n}:p1")
        learn(self.tok["spec"], f"D{self.n}:spec")

    def add(self, player_id, token):
        self.tok[player_id] = token
        learn(token, f"D{self.n}:{player_id}")


def learn(value, label):
    if value and value not in LABELS:
        LABELS[value] = label


def http(method, path, body=None, raw=None, ctype="application/json", token=None, header=None):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if data is not None and ctype:
        req.add_header("Content-Type", ctype)
    if header is not None:
        req.add_header("Authorization", header)
    elif token is not None:
        req.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(req) as res:
            return res.status, res.headers.get("content-type"), res.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type"), e.read().decode()


def parse(text):
    try:
        return json.loads(text)
    except ValueError:
        return text


async def call(lobby, who, method, sub, body=None, raw=None, ctype="application/json", dif=None):
    """A REST request. `who`: `p1`, `p2`..., `spec`, `none` (no credential), `bad` (a token that does
    not exist), `basic` (wrong scheme) or `other` (another draft's host, `lobby.other`)."""
    path = (f"/drafts/{lobby.id}" if lobby else "/drafts") + sub
    token = header = None
    if who == "bad":
        token = "zzz"
    elif who == "basic":
        header = "Basic abc"
    elif who == "other":
        token = lobby.other.tok["p1"]
    elif who != "none":
        token = lobby.tok[who]
    status, ctype_back, text = await asyncio.to_thread(
        http, method, path, body, raw, ctype, token, header
    )
    resp = parse(text)
    entry = {
        "dir": "rest",
        "section": SECTION[0],
        "as": who,
        "method": method,
        "path": path,
        "ctype": ctype if (body is not None or raw is not None) else None,
        "req": body if raw is None else raw.decode(errors="replace"),
        "status": status,
        "resp_ctype": ctype_back,
        "resp": resp,
    }
    if dif:
        entry["dif"] = dif
    LOG.append(entry)
    await settle()
    return status, resp


async def create(body=None, **kw):
    """`POST /drafts`; keeps the draft if it was created."""
    status, resp = await call(None, "none", "POST", "", body, **kw)
    return Lobby(resp) if status == 201 else None


async def join(lobby, name):
    status, resp = await call(lobby, "none", "POST", "/join", {"display_name": name})
    if status == 200:
        lobby.add(resp["player_id"], resp["player_token"])
    return resp


# ---- WebSocket ----


async def reader(name, socket):
    try:
        async for message in socket:
            LOG.append({"dir": "recv", "conn": name, "section": SECTION[0], "msg": parse(message)})
    except ConnectionClosed:
        pass
    close = socket.close_code
    LOG.append(
        {
            "dir": "close",
            "conn": name,
            "section": SECTION[0],
            "code": close,
            "reason": socket.close_reason,
        }
    )


async def open_ws(name, url_path, token, query=True):
    """Opens a socket. The refused handshake (HTTP) becomes `reject`; the rest, the messages and the `close`."""
    url = f"{WS}{url_path}" + (f"?token={token}" if query else "")
    try:
        socket = await connect(url, max_size=None)
    except InvalidStatus as e:
        LOG.append({"dir": "reject", "conn": name, "section": SECTION[0], "status": e.response.status_code})
        await settle()
        return None
    LOG.append(
        {
            "dir": "ext",
            "conn": name,
            "section": SECTION[0],
            "names": [type(e).__name__ for e in socket.protocol.extensions],
        }
    )
    conns[name] = (socket, asyncio.create_task(reader(name, socket)))
    await settle()
    return socket


async def draft_ws(name, lobby, who, **kw):
    if who == "bad":
        token = "zzz"
    elif who == "empty":
        token = ""
    elif who == "other":
        token = lobby.other.tok["p1"]
    else:
        token = lobby.tok[who]
    return await open_ws(name, f"/drafts/{lobby.id}/ws", token, **kw)


async def send(name, text):
    socket, _ = conns[name]
    LOG.append({"dir": "send", "conn": name, "section": SECTION[0], "msg": text})
    try:
        await socket.send(text)
    except ConnectionClosed:
        pass
    await settle()


async def close_ws(name):
    socket, task = conns.pop(name)
    await socket.close()
    await asyncio.wait_for(task, 5)


async def settle():
    """Waits for the messages to settle: nothing new for `QUIET` seconds."""
    last = -1
    while last != len(LOG):
        last = len(LOG)
        await asyncio.sleep(QUIET)


# ---- The conversation of each section ----


async def section_criar():
    SECTION[0] = "create"
    await call(None, "none", "GET", "/modes")
    await call(None, "none", "GET", "/maps")
    base = {"host_name": "Ana"}
    bad = [
        ("malformed JSON", {"raw": b"{"}),
        ("malformed JSON without Content-Type", {"raw": b"{", "ctype": None}),
        ("object without a JSON Content-Type", {"raw": b'{"host_name":"Ana"}', "ctype": "text/plain"}),
        ("no body", {}),
        ("list", {"body": []}),
        ("text", {"body": "Ana"}),
        ("number", {"body": 7}),
        ("null", {"raw": b"null"}),
        ("empty object", {"body": {}}),
        ("name that is not text", {"body": {"host_name": 5}}),
        ("blank name", {"body": {"host_name": "   "}}),
        ("empty name", {"body": {"host_name": ""}}),
        ("map that is not text", {"body": {**base, "map_name": 3}}),
        ("stars as text", {"body": {**base, "max_hero_stars": "abc"}}),
        ("fractional stars", {"body": {**base, "max_hero_stars": 2.5}}),
        ("huge stars", {"body": {**base, "max_hero_stars": 1e30}}),
        ("null stars", {"body": {**base, "max_hero_stars": None}}),
        ("cheats that is not a bool", {"body": {**base, "cheats_enabled": "maybe"}}),
        ("cheats list", {"body": {**base, "cheats_enabled": []}}),
        ("game type that is not text", {"body": {**base, "game_type": 1}}),
        ("time_control is not an object", {"body": {**base, "time_control": 5}}),
        ("negative time_control", {"body": {**base, "time_control": {**TIME_CONTROL, "planning_allowance_seconds": -1}}}),
        ("time_control extra field", {"body": {**base, "time_control": {**TIME_CONTROL, "x": 1}}}),
        ("empty time_control", {"body": {**base, "time_control": {}}}),
        ("everything wrong at once (422 before the 400s)", {"body": {"host_name": " ", "game_type": 1, "max_hero_stars": "x"}}),
        ("game type", {"body": {**base, "game_type": "MEDIUM"}}),
        ("game type in lowercase", {"body": {**base, "game_type": "long"}}),
        ("mode", {"body": {**base, "draft_mode": "random"}}),
        ("stars 0", {"body": {**base, "max_hero_stars": 0}}),
        ("stars 5", {"body": {**base, "max_hero_stars": 5}}),
        ("map", {"body": {**base, "map_name": "nope"}}),
        ("the order: type, mode, stars, map", {"body": {**base, "game_type": "X", "draft_mode": "x", "max_hero_stars": 9, "map_name": "nope"}}),
        ("the order: mode, stars, map", {"body": {**base, "draft_mode": "x", "max_hero_stars": 9, "map_name": "nope"}}),
        ("the order: stars, map", {"body": {**base, "max_hero_stars": 9, "map_name": "nope"}}),
        ("chaos without the whole cast", {"body": {**base, "draft_mode": "chaos", "max_hero_stars": 3}}),
        ("chaos with a map that does not exist (the map comes first)", {"body": {**base, "draft_mode": "chaos", "max_hero_stars": 3, "map_name": "nope"}}),
    ]
    for _label, kw in bad:
        await create(**kw)
    # The ones that pass, with the values Pydantic accepts (numeric text, 1/0, `yes`).
    accepted = [
        {"body": {**base, "max_hero_stars": "3"}},
        {"body": {**base, "max_hero_stars": 2.0}},
        {"body": {**base, "max_hero_stars": True}},
        {"body": {**base, "cheats_enabled": "yes"}},
        {"body": {**base, "cheats_enabled": 1}},
        {"body": {**base, "time_control": TIME_CONTROL}},
        {"body": {**base, "time_control": None}},
        {"body": {**base, "extra": "ignored"}},
        {"body": {"host_name": "  " + "x" * 30 + "  "}},
        {"body": {"host_name": "Ana", "game_type": "QUICK", "map_name": "narrow_passages"}},
        {"body": {"host_name": "Ana", "draft_mode": "chaos", "max_hero_stars": 4}},
    ]
    for kw in accepted:
        await create(**kw)
    # The multi-lane map, at creation and through the `PATCH` (in a draft just for that).
    await create({**base, "map_name": MULTI_LANE_MAP})
    spare = await create(base)
    await call(spare, "p1", "PATCH", "/settings", {"map_name": MULTI_LANE_MAP})


async def section_saguao():
    SECTION[0] = "lobby"
    lobby = await create({"host_name": "Ana", "draft_mode": "simple_draft"})
    other = await create({"host_name": "Zeca"})
    lobby.other = other
    ws_host = await draft_ws("saguao-host", lobby, "p1")
    ws_spec = await draft_ws("saguao-spec", lobby, "spec")
    assert ws_host and ws_spec
    for who in ("p1", "spec", "none", "bad", "basic", "other"):
        await call(lobby, who, "GET", "")
    # Trailing slash: Python redirects (307) and `urllib` follows; Rust does not redirect.
    await call(lobby, "p1", "GET", "/", dif="barra-final")
    await call(lobby, "p1", "GET", "/team")
    await call(lobby, "p1", "DELETE", "")
    # Joining.
    await join(lobby, "Bia")
    for name in (" ", "", "x" * 30, "Cris", "Dani", "  Édu  ", "Fê"):
        await join(lobby, name)
    await call(lobby, "none", "POST", "/join", raw=b"{")
    await call(lobby, "none", "POST", "/join", raw=b'{"display_name": "x"}', ctype="text/plain")
    await call(lobby, "none", "POST", "/join")
    await call(lobby, "none", "POST", "/join", {})
    await call(lobby, "none", "POST", "/join", {"display_name": 5})
    ghost = Lobby.__new__(Lobby)
    ghost.id = "nope"
    ghost.tok = {}
    await call(ghost, "none", "POST", "/join", {"display_name": "Gus"})
    await call(ghost, "none", "POST", "/join", raw=b"{")
    await call(ghost, "bad", "GET", "")
    # Teams.
    for who, body in (
        ("spec", {"team": "RED"}),
        ("p1", {"team": "GREEN"}),
        ("p1", {"team": "red"}),
        ("p1", {"team": 5}),
        ("p1", {}),
        ("p1", None),
    ):
        await call(lobby, who, "POST", "/team", body)
    await call(lobby, "none", "POST", "/team", raw=b"{")
    await call(lobby, "bad", "POST", "/team", raw=b"{")
    await call(lobby, "other", "POST", "/team", raw=b"{")
    await call(lobby, "other", "POST", "/team")
    await call(lobby, "p1", "POST", "/team", raw=b"{")
    await call(lobby, "p1", "POST", "/team", raw=b'{"team":"RED"}', ctype="text/plain")
    for pid, team in (("p1", "RED"), ("p2", "BLUE"), ("p3", "RED"), ("p4", "BLUE"), ("p5", "RED"), ("p6", "BLUE")):
        await call(lobby, pid, "POST", "/team", {"team": team})
    await call(lobby, "p3", "POST", "/team", {"team": "RED"})
    # Leaving the team and joining again.
    await call(lobby, "spec", "POST", "/leave-team")
    await call(lobby, "p6", "POST", "/leave-team")
    await call(lobby, "p6", "POST", "/leave-team")
    await call(lobby, "p6", "POST", "/captain", {"player_id": "p6"})
    await call(lobby, "p1", "POST", "/captain", {"player_id": "p6"})
    await call(lobby, "p6", "POST", "/team", {"team": "BLUE"})
    # Captain.
    await call(lobby, "p2", "POST", "/captain", {"player_id": "p4"})
    await call(lobby, "spec", "POST", "/captain", {"player_id": "p1"})
    await call(lobby, "p1", "POST", "/captain", {"player_id": "p9"})
    await call(lobby, "p1", "POST", "/captain", {"player_id": 3})
    await call(lobby, "p1", "POST", "/captain", {})
    await call(lobby, "p1", "POST", "/captain", {"player_id": "p4"})
    await call(lobby, "p1", "POST", "/captain", {"player_id": "p3"})
    # Shuffling the teams.
    await call(lobby, "p2", "POST", "/randomize-teams")
    await call(lobby, "spec", "POST", "/randomize-teams")
    await call(lobby, "none", "POST", "/randomize-teams")
    await call(lobby, "p1", "POST", "/randomize-teams")
    await call(lobby, "p1", "POST", "/randomize-teams")
    # Settings.
    settings = [
        ("p2", {"game_type": "QUICK"}),
        ("p2", {"game_type": "X"}),
        ("spec", {"game_type": "QUICK"}),
        ("p1", {}),
        ("p1", {"game_type": "QUICK"}),
        ("p1", {"game_type": "X"}),
        ("p1", {"game_type": None}),
        ("p1", {"draft_mode": "nope"}),
        ("p1", {"max_hero_stars": 0}),
        ("p1", {"max_hero_stars": 5}),
        ("p1", {"max_hero_stars": "3"}),
        ("p1", {"map_name": "nope"}),
        ("p1", {"map_name": None}),
        ("p1", {"map_name": "narrow_passages"}),
        ("p1", {"map_name": "forgotten_island", "cheats_enabled": True}),
        ("p1", {"cheats_enabled": "maybe"}),
        ("p1", {"game_type": "X", "draft_mode": "nope", "max_hero_stars": 9, "map_name": "nope"}),
        ("p1", {"draft_mode": "nope", "max_hero_stars": 9, "map_name": "nope"}),
        ("p1", {"max_hero_stars": 9, "map_name": "nope"}),
        ("p1", {"time_control": TIME_CONTROL}),
        ("p1", {"time_control": {**TIME_CONTROL, "planning_allowance_seconds": -5}}),
        ("p1", {"time_control": 7}),
        ("p1", {"time_control": None}),
        ("p1", {"draft_mode": "chaos", "max_hero_stars": 3}),
        ("p1", {"max_hero_stars": 3}),
        ("p1", {"draft_mode": "chaos"}),
        ("p1", {"draft_mode": "sequential_ban_pick", "max_hero_stars": 4, "game_type": "LONG"}),
        ("p1", {"draft_mode": "chaos", "max_hero_stars": 4}),
        ("p1", {"draft_mode": "simple_draft", "unknown": 1}),
    ]
    for who, body in settings:
        await call(lobby, who, "PATCH", "/settings", body)
    await call(lobby, "p1", "PATCH", "/settings", raw=b"{")
    await call(lobby, "none", "PATCH", "/settings", raw=b"{")
    await call(lobby, "p1", "PATCH", "/settings")
    await call(lobby, "p1", "PATCH", "/settings", [])
    # The refusals of `start`, one by one.
    await call(lobby, "p2", "POST", "/start")
    await call(lobby, "spec", "POST", "/start")
    await call(lobby, "none", "POST", "/start")
    await call(lobby, "p1", "POST", "/team", {"team": "RED"})  # (the shuffle may have put the host on blue)
    for pid in ("p6", "p5", "p4", "p3", "p2"):
        await call(lobby, pid, "POST", "/leave-team")
    await call(lobby, "p1", "POST", "/start")  # 1 player: not a game size
    await call(lobby, "p2", "POST", "/team", {"team": "RED"})
    await call(lobby, "p3", "POST", "/team", {"team": "RED"})
    await call(lobby, "p1", "POST", "/start")  # 3 players
    await call(lobby, "p4", "POST", "/team", {"team": "RED"})
    await call(lobby, "p1", "POST", "/start")  # 4 on red: blue with nobody
    await call(lobby, "p1", "GET", "")
    await call(lobby, "p5", "POST", "/team", {"team": "BLUE"})
    await call(lobby, "p1", "POST", "/start")  # 4 against 1: unbalanced
    await call(lobby, "p1", "GET", "")  # what the refused `start` left in the lobby
    await call(lobby, "p4", "POST", "/team", {"team": "BLUE"})  # 3 against 2
    await call(lobby, "p1", "PATCH", "/settings", {"draft_mode": "chaos"})
    await call(lobby, "p1", "POST", "/start")  # chaos with 3 against 2
    await call(lobby, "p1", "GET", "")
    await call(lobby, "p6", "POST", "/team", {"team": "BLUE"})  # 3 against 3
    await call(lobby, "p1", "PATCH", "/settings", {"draft_mode": "sequential_ban_pick", "max_hero_stars": 1})
    await call(lobby, "p1", "POST", "/start")  # few one-star heroes
    await call(lobby, "p1", "GET", "")
    await call(lobby, "p1", "PATCH", "/settings", {"max_hero_stars": 4})
    # The lobby is full: the seventh does not get in.
    await join(lobby, "Gus")
    await call(lobby, "p1", "POST", "/start")
    # After `start`, nothing in the lobby holds.
    await join(lobby, "Late")
    for who, sub, body in (
        ("p1", "/team", {"team": "BLUE"}),
        ("p1", "/leave-team", None),
        ("p1", "/randomize-teams", None),
        ("p1", "/captain", {"player_id": "p3"}),
        ("p1", "/start", None),
        ("p1", "/claim", {"hero": "Arien"}),
    ):
        await call(lobby, who, "POST", sub, body)
    await call(lobby, "p1", "PATCH", "/settings", {"game_type": "QUICK"})
    await call(lobby, "p2", "GET", "")
    await call(lobby, "spec", "GET", "")
    for name in ("saguao-host", "saguao-spec"):
        await close_ws(name)


async def play(label, mode, red, blue, game_type="LONG", cheats=False, tc=None, stars=4, first=False, sort_teams=False):
    """A draft end to end in mode `mode`, `red` against `blue` (the first player is the
    host). With `sort_teams`, the host shuffles the teams instead of choosing them."""
    SECTION[0] = f"game-{label}"
    lobby = await create(
        {
            "host_name": "Ana",
            "draft_mode": mode,
            "game_type": game_type,
            "cheats_enabled": cheats,
            "max_hero_stars": stars,
            "time_control": tc,
        }
    )
    lobby.other = await create({"host_name": "Zeca"})
    names = ["Ana", "Bia", "Cris", "Dani", "Edu", "Fê"][: red + blue]
    await draft_ws(f"{label}-p1", lobby, "p1")
    await draft_ws(f"{label}-spec", lobby, "spec")
    for i, name in enumerate(names[1:], start=2):
        await join(lobby, name)
        if i == 2:
            await draft_ws(f"{label}-p2", lobby, "p2")
    pids = [f"p{i}" for i in range(1, len(names) + 1)]
    if sort_teams:
        await call(lobby, "p1", "POST", "/randomize-teams")
    else:
        for i, pid in enumerate(pids):
            await call(lobby, pid, "POST", "/team", {"team": "RED" if i < red else "BLUE"})
    status, view = await call(lobby, "p1", "POST", "/start")
    assert status == 200, view
    draft = view["draft"]
    players = draft["players"]
    captain = {t: next(p["id"] for p in players if p["team"] == t and p["is_captain"]) for t in ("RED", "BLUE")}

    def available(d):
        used = set(d["bans"]["RED"] + d["bans"]["BLUE"] + d["picks"]["RED"] + d["picks"]["BLUE"])
        return [h for h in d["hero_pool"] if h not in used]

    step_no = 0
    while draft["status"] == "DRAFTING":
        step = draft["sequence"][draft["current_index"]]
        team, other_team = step["team"], "BLUE" if step["team"] == "RED" else "RED"
        hero = available(draft)[0]
        if step_no == 0:
            # All the refusals of an action.
            await call(lobby, "spec", "POST", "/action", {"hero": hero})
            await call(lobby, "none", "POST", "/action", {"hero": hero})
            await call(lobby, captain[other_team], "POST", "/action", {"hero": hero})
            mate = next((p["id"] for p in players if p["team"] == team and not p["is_captain"]), None)
            if mate:
                await call(lobby, mate, "POST", "/action", {"hero": hero})
            await call(lobby, captain[team], "POST", "/action", {"hero": "Nobody"})
            await call(lobby, captain[team], "POST", "/action", {"hero": 5})
            await call(lobby, captain[team], "POST", "/action", {})
            await call(lobby, captain[team], "POST", "/action", raw=b"{")
            await call(lobby, captain[team], "POST", "/claim", {"hero": hero})
        if step_no == 2 and draft["bans"]["RED"] + draft["bans"]["BLUE"] + draft["picks"]["RED"] + draft["picks"]["BLUE"]:
            gone = (draft["bans"]["RED"] + draft["bans"]["BLUE"] + draft["picks"]["RED"] + draft["picks"]["BLUE"])[0]
            await call(lobby, captain[team], "POST", "/action", {"hero": gone})
        status, view = await call(lobby, captain[team], "POST", "/action", {"hero": hero})
        assert status == 200, view
        draft = view["draft"]
        step_no += 1
        if step_no == 3:
            await call(lobby, "p1", "GET", "")
    assert draft["status"] == "CLAIMING", draft["status"]
    # Who takes which hero: the k-th player of the team, the k-th chosen.
    mine = {}
    for team in ("RED", "BLUE"):
        team_players = [p["id"] for p in players if p["team"] == team]
        for pid, hero in zip(team_players, draft["picks"][team]):
            mine[pid] = hero
    first_pid = pids[0]
    foreign = next(h for pid, h in mine.items() if pid != first_pid and h not in draft["picks"][next(p["team"] for p in players if p["id"] == first_pid)])
    await call(lobby, "spec", "POST", "/claim", {"hero": mine[first_pid]})
    await call(lobby, "none", "POST", "/claim", {"hero": mine[first_pid]})
    await call(lobby, first_pid, "POST", "/claim", {"hero": foreign})
    await call(lobby, first_pid, "POST", "/claim", {"hero": "Nobody"})
    await call(lobby, first_pid, "POST", "/claim", {"hero": 5})
    await call(lobby, first_pid, "POST", "/action", {"hero": mine[first_pid]})
    await call(lobby, first_pid, "POST", "/start")
    for k, pid in enumerate(pids):
        if k == 1:
            # A hero that already belongs to another player on the same team.
            same_team = [q for q in pids if q != pid and next(p["team"] for p in players if p["id"] == q) == next(p["team"] for p in players if p["id"] == pid)]
            if same_team and mine[same_team[0]] != mine[pid]:
                await call(lobby, pid, "POST", "/claim", {"hero": mine[same_team[0]]})
        status, view = await call(lobby, pid, "POST", "/claim", {"hero": mine[pid]})
        assert status == 200, view
        if k == 0:
            await call(lobby, pid, "POST", "/claim", {"hero": mine[pid]})  # again
            await call(lobby, "spec", "GET", "")
    draft = view["draft"]
    assert draft["status"] == "COMPLETE", draft["status"]
    learn(view["game_id"], f"G{lobby.n}")
    learn(view["game_token"], f"G{lobby.n}:{pids[-1]}")
    # What each one sees with the game created.
    game_tokens = {}
    for pid in pids:
        status, v = await call(lobby, pid, "GET", "")
        learn(v["game_token"], f"G{lobby.n}:{pid}")
        game_tokens[pid] = v["game_token"]
    status, v = await call(lobby, "spec", "GET", "")
    learn(v["game_token"], f"G{lobby.n}:spec")
    if first:
        # The game created by the last `claim`: the first message of a player and of the spectator.
        await open_ws(f"{label}-jogo-p1", f"/games/{v['game_id']}/ws", game_tokens["p1"])
        await open_ws(f"{label}-jogo-spec", f"/games/{v['game_id']}/ws", v["game_token"])
        for name in (f"{label}-jogo-p1", f"{label}-jogo-spec"):
            await close_ws(name)
    # After it is complete: nothing accepts changes anymore.
    await join(lobby, "Late")
    for who, sub, body in (
        ("p1", "/team", {"team": "BLUE"}),
        ("p1", "/start", None),
        ("p1", "/action", {"hero": mine["p1"]}),
        ("p1", "/claim", {"hero": mine["p1"]}),
        ("p1", "/randomize-teams", None),
        ("p1", "/captain", {"player_id": "p1"}),
    ):
        await call(lobby, who, "POST", sub, body)
    await call(lobby, "p1", "PATCH", "/settings", {"game_type": "QUICK"})
    for name in [n for n in conns if n.startswith(f"{label}-")]:
        await close_ws(name)


async def section_ws():
    SECTION[0] = "ws"
    lobby = await create({"host_name": "Ana", "draft_mode": "simple_draft"})
    lobby.other = await create({"host_name": "Zeca"})
    await join(lobby, "Bia")
    await join(lobby, "Cris")
    # The handshakes that Python refuses with HTTP 403 and Rust closes with 4001/4003 (decision 3).
    await draft_ws("dif-sem-token", lobby, "empty", query=False)
    await draft_ws("dif-token-vazio", lobby, "empty")
    await draft_ws("dif-token-ruim", lobby, "bad")
    await draft_ws("dif-token-de-outro", lobby, "other")
    # The right ones.
    await draft_ws("ws-host", lobby, "p1")
    await draft_ws("ws-p2", lobby, "p2")
    await draft_ws("ws-spec", lobby, "spec")
    await draft_ws("ws-spec2", lobby, "spec")
    for text in (
        '{"type": "GET_VIEW"}',
        '{"type":"GET_VIEW","extra":1}',
        "nope",
        "",
        "{",
        '{"type": "OTHER"}',
        '{"type": 5}',
        '{"type": ["GET_VIEW"]}',
        '{"type": null}',
        "{}",
        '{"type": "get_view"}',
        '{"type": "CLAIM", "hero": "Arien"}',
    ):
        await send("ws-host", text)
    await send("ws-spec", '{"type": "GET_VIEW"}')
    # Inputs that Rust treats differently on purpose: Python lets them blow up in the server
    # (`data.get` on a value that is not an object) or reads the `NaN` that JSON does not have; each on its own connection.
    for name, text in (
        ("dif-json-lista", "[]"),
        ("dif-json-null", "null"),
        ("dif-json-texto", '"GET_VIEW"'),
        ("dif-json-numero", "7"),
        ("dif-nan", '{"type": "GET_VIEW", "x": NaN}'),
    ):
        await draft_ws(name, lobby, "spec")
        await send(name, text)
        await close_ws(name)
    # REST changes reach everyone, each from their own point of view.
    await call(lobby, "p1", "POST", "/team", {"team": "RED"})
    await call(lobby, "p2", "POST", "/team", {"team": "BLUE"})
    await call(lobby, "p1", "PATCH", "/settings", {"game_type": "QUICK"})
    # A new socket with the same player token: Python leaves the old one open and mute; Rust
    # closes it (4002), as in the game.
    await draft_ws("dif-velho", lobby, "p3")
    await draft_ws("dif-mesmo-token", lobby, "p3")
    await call(lobby, "p3", "POST", "/team", {"team": "RED"})
    await call(lobby, "p3", "POST", "/leave-team")
    await call(lobby, "p3", "POST", "/team", {"team": "BLUE"})
    await call(lobby, "p3", "POST", "/leave-team")
    await call(lobby, "p1", "POST", "/start")
    status, view = await call(lobby, "p1", "GET", "")
    draft = view["draft"]
    step = draft["sequence"][0]
    captain = next(p["id"] for p in draft["players"] if p["team"] == step["team"] and p["is_captain"])
    await call(lobby, captain, "POST", "/action", {"hero": draft["hero_pool"][0]})
    for name in list(conns):
        await close_ws(name)
    # Closed: the draft goes on, and a new connection receives the state of now.
    await draft_ws("ws-depois", lobby, "p1")
    await close_ws("ws-depois")


async def main():
    await section_criar()
    await section_saguao()
    # The modes, with different sizes and ways of forming the teams.
    await play("sbp-2x2", "sequential_ban_pick", 2, 2, game_type="LONG", cheats=True, tc=TIME_CONTROL, first=True)
    await play("sbp-1x1", "sequential_ban_pick", 1, 1, game_type="QUICK")
    await play("sbp-3x2", "sequential_ban_pick", 3, 2, sort_teams=True)
    await play("simple-3x2", "simple_draft", 3, 2, game_type="QUICK", sort_teams=True)
    await play("simple-3x3", "simple_draft", 3, 3, stars=2)
    await play("simple-1x1", "simple_draft", 1, 1)
    await play("caos-2x2", "chaos", 2, 2)
    await play("caos-3x3", "chaos", 3, 3, sort_teams=True, game_type="QUICK")
    await section_ws()


def scrub(text):
    for value in sorted(LABELS, key=len, reverse=True):
        text = text.replace(value, LABELS[value])
    return re.sub(r'"created_at": ?[0-9.eE+-]+', '"created_at": "TS"', text)


asyncio.run(main())
with open(OUT, "w") as out:
    for entry in LOG:
        out.write(scrub(json.dumps(entry, ensure_ascii=False)) + "\n")
print(f"{len(LOG)} frames in {OUT}")
