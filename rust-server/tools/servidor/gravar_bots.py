"""Bots probe (F13): records, on a game server, a game with bots and the `bots` table at creation.

Serves the reference Python server (`subir_python.py`) and the Rust server, with the same
seed (the `game_id` and the bots' seed come from the `game_id`): the two recordings have to be equal, and
the two decision logs too (`cruzar_log.py --iguais`). What only Rust does differently is the list
of known differences in `comparar_bots.py` (section 7 of `docs/pesquisa/servidor-rust.md`).

Usage (the reference's Python has `websockets`):
  $REF/.venv/bin/python tools/servidor/gravar_bots.py <port> <output.jsonl> [decisions]
      [--cenario 1x1|2x2|bots] [--silencio S] [--varia] [--rollback-a-cada N] [--sem-tabela]
      [--bot random|heuristic|ismcts] [--iteracoes N] [--prazo S] [--tempo S]
      [--vermelho A,B] [--azul C,D]

`--bot` is the type of every bot hero (default `random`); with `ismcts`, `--iteracoes` and `--prazo`
(`decision_timeout_seconds`, at most 15) go in the `search`. `--vermelho` and `--azul` swap the heroes
of the scenario (the human is always the first red; in `bots` nobody is human). `--tempo S`: how long
the bots-only game may last (default 60 s or the number of decisions): Python with `ismcts` spends
seconds per decision, and the game is cut there; the two logs are compared up to where the shorter reaches
(`cruzar_log.py --iguais --prefixo`).

Scenarios (the created game is always the server's **first**: the fixed seed only applies to it):
- `1x1` (default): the human is Arien (red) and the random bot is Brogan. The human answers only
  what is theirs; the bot's moves arrive as `STATE_UPDATE` (never `ACTION_RESULT`). With the human at the
  table the bot waits 0.5 s between one move and the next: use `--silencio 0.7` or more.
- `2x2`: the human is Arien and the other three (Rowenna, Brogan, Misa) are bots: team requests with
  one human teammate and one bot (the human has the turn), one bot per hero, each with its own generator.
- `bots`: bots only (Arien and Brogan) and a spectator, until someone wins: no pause. Rust plays
  faster than the spectator connects (it misses the first moves), so only the winner and the
  log (`cruzar_log.py --iguais`) count; the frame-by-frame session is not compared (`SEM_SESSAO=1`).

`--varia` and `--rollback-a-cada N` are those of `gravar_sessao.py` (the game goes through attack, defense,
upgrade and the undo: the undo freezes after a bot's automatic answer in the resolution).
`--sem-tabela`: does not print the creation table (which creates extra games, even with an `ismcts` bot in
Python, which spends CPU).

The creation table (REST) comes after the game: each case is a `POST /games` with a `bots` and comes out on a
`name status body` line. The valid `heuristic` and `ismcts` cases create the game on both (201);
what Rust does not play yet (`artifact`, `leaf_mode: "immediate"`) comes out 400 on Rust.
"""

import argparse
import asyncio
import json
import time
import urllib.error
import urllib.request

from websockets.asyncio.client import connect
from websockets.exceptions import ConnectionClosed

_args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
_args.add_argument("port", type=int)
_args.add_argument("saida")
_args.add_argument("decisoes", type=int, nargs="?", default=60)
_args.add_argument("--cenario", choices=["1x1", "2x2", "bots"], default="1x1")
_args.add_argument("--silencio", type=float, default=0.15, metavar="S")
_args.add_argument("--varia", action="store_true")
_args.add_argument("--rollback-a-cada", type=int, default=0, metavar="N")
_args.add_argument("--sem-tabela", action="store_true")
_args.add_argument("--bot", choices=["random", "heuristic", "ismcts"], default="random")
_args.add_argument("--iteracoes", type=int, default=0, metavar="N")
_args.add_argument("--prazo", type=float, default=None, metavar="S")
_args.add_argument("--tempo", type=float, default=None, metavar="S")
_args.add_argument("--vermelho", default=None, metavar="A,B")
_args.add_argument("--azul", default=None, metavar="C,D")
_opts = _args.parse_args()
PORT = _opts.port
OUT = _opts.saida
MAX_DECISIONS = _opts.decisoes
SCENARIO = _opts.cenario
QUIET = _opts.silencio
VARIA = _opts.varia
ROLLBACK_EVERY = _opts.rollback_a_cada
BASE = f"http://127.0.0.1:{PORT}"
WS = f"ws://127.0.0.1:{PORT}"

def bot_spec():
    spec = {"kind": _opts.bot}
    search = {}
    if _opts.iteracoes:
        search["iterations"] = _opts.iteracoes
    if _opts.prazo is not None:
        search["decision_timeout_seconds"] = _opts.prazo
    if search:
        spec["search"] = search
    return spec


RANDOM = bot_spec()
SCENARIOS = {
    "1x1": {
        "red": ["Arien"],
        "blue": ["Brogan"],
        "bots": {"hero_brogan": RANDOM},
        "human": "hero_arien",
    },
    "2x2": {
        "red": ["Arien", "Rowenna"],
        "blue": ["Brogan", "Misa"],
        "bots": {"hero_rowenna": RANDOM, "hero_brogan": RANDOM, "hero_misa": RANDOM},
        "human": "hero_arien",
    },
    "bots": {
        "red": ["Arien"],
        "blue": ["Brogan"],
        "bots": {"hero_arien": RANDOM, "hero_brogan": RANDOM},
        "human": None,
    },
}


def scenario():
    """The chosen scenario, with the heroes swapped by `--vermelho` and `--azul`: the human is the first
    red and every other hero is a bot (in `bots`, all of them)."""
    plan = dict(SCENARIOS[SCENARIO])
    if _opts.vermelho or _opts.azul:
        plan["red"] = _opts.vermelho.split(",") if _opts.vermelho else plan["red"]
        plan["blue"] = _opts.azul.split(",") if _opts.azul else plan["blue"]
        ids = [f"hero_{name.lower()}" for name in plan["red"] + plan["blue"]]
        plan["human"] = None if SCENARIO == "bots" else ids[0]
        plan["bots"] = {i: RANDOM for i in ids if i != plan["human"]}
    return plan


def http(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req) as res:
            return res.status, res.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def pick(req, hero_id, i=0):
    """The option `i` of the request (modulo the number of options: 0 is the first, -1 the last)."""
    t = req["type"]
    if t in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN", "SELECT_NUMBER", "SELECT_CARD", "SELECT_HEX"):
        options = req["valid_options"]
        return options[i % len(options)]
    if t in ("CHOOSE_ACTION", "SELECT_OPTION", "SELECT_CARD_OR_PASS"):
        options = req["options"]
        return options[i % len(options)]["id"]
    if t == "CONFIRM_PASSIVE":
        return req["options"][i % len(req["options"])]
    if t == "CHOOSE_ACTOR":
        return req["player_ids"][i % len(req["player_ids"])]
    if t == "CHOOSE_RESPAWN":
        options = req.get("options") or req.get("valid_hexes")
        return options[i % len(options)]
    if t == "CHOOSE_RESPAWN_HEX":
        return req["valid_hexes"][i % len(req["valid_hexes"])]
    if t == "UPGRADE_PHASE":
        mine = req["players"][hero_id]
        return {"hero_id": hero_id, "card_id": mine["options"][i % len(mine["options"])]["pair"][0]}
    raise ValueError(f"request type with no rule: {t}")


def own_hero(view, hero_id):
    for team in view["teams"].values():
        for hero in team["heroes"]:
            if hero["id"] == hero_id:
                return hero
    raise KeyError(hero_id)


# ---- The `bots` table at creation --------------------------------------------------------------

BASE_BODY = {"map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"], "game_type": "QUICK"}
ISMCTS_OK_KEY = "hero_brogan"


def bot(**spec):
    return {"bots": {"hero_brogan": spec}}


def search(**kw):
    return bot(kind="ismcts", search=kw)


# `dict` of `search` with Pydantic's validation on each field: the ones that pass and the ones that do not.
INT_CASES = [
    {"iterations": 10}, {"iterations": "10"}, {"iterations": " 10 "}, {"iterations": "+10"}, {"iterations": "1_0"},
    {"iterations": "10.0"}, {"iterations": "1e1"}, {"iterations": "abc"}, {"iterations": ""},
    {"iterations": True}, {"iterations": False}, {"iterations": []}, {"iterations": {}}, {"iterations": -1},
    {"iterations": 0}, {"iterations": 1000}, {"iterations": 1e30}, {"iterations": 10**32},
    {"iterations": -(10**32)}, {"iterations": 1.0}, {"iterations": "99999999999999999999999"},
    {"iterations": 10.0}, {"iterations": 10.5}, {"iterations": None}, {"iterations": 1001},
    {"decision_timeout_seconds": 5}, {"decision_timeout_seconds": "5.5"}, {"decision_timeout_seconds": "nan"},
    {"decision_timeout_seconds": "inf"}, {"decision_timeout_seconds": " 5 "}, {"decision_timeout_seconds": ""},
    {"decision_timeout_seconds": "1e1"}, {"decision_timeout_seconds": "abc"}, {"decision_timeout_seconds": []},
    {"decision_timeout_seconds": 15}, {"decision_timeout_seconds": 15.5}, {"decision_timeout_seconds": 0.05},
    {"decision_timeout_seconds": 0}, {"decision_timeout_seconds": -1}, {"decision_timeout_seconds": 0.01},
    {"decision_timeout_seconds": "5"}, {"decision_timeout_seconds": None}, {"decision_timeout_seconds": True},
    {"horizon": 3}, {"horizon": "3"}, {"horizon": 3.0}, {"horizon": 3.5}, {"horizon": None}, {"horizon": -1},
    {"horizon": 11},
    {"policy_source": "x"}, {"policy_source": "learned"}, {"policy_source": None}, {"policy_source": 5},
    {"leaf_mode": "x"}, {"leaf_mode": ["a"]}, {"leaf_mode": "immediate"}, {"leaf_mode": "bounded_continuation"},
    {"value_source": "x", "policy_source": "y", "leaf_mode": "z", "horizon": 99, "iterations": 0},
    {"zzz": 1, "aaa": 2, "iterations": 0},
    {"foo": 1},
]
DIGEST = "a" * 64
ARTIFACT_CASES = [
    {"policy_source": "learned", "artifact": {"reference": "a/b", "digest": DIGEST}},
    {"value_source": "learned", "artifact": {"reference": "a/b", "digest": DIGEST}},
    *[
        {"policy_source": "learned", "artifact": {"reference": ref, "digest": DIGEST}}
        for ref in ["../b", "", " a", "/a", "a\\b", "c:/b", "a//b", "a/./b", "a/b/", "a\u0001b", 5]
    ],
    {"policy_source": "learned", "artifact": {"reference": "a", "digest": 5}},
    {"policy_source": "learned", "artifact": {"reference": "a", "digest": DIGEST.upper()}},
    {"policy_source": "learned", "artifact": {"reference": "a", "digest": DIGEST + "\n"}},
    {"policy_source": "learned", "artifact": {"reference": "a", "digest": DIGEST, "x": 1}},
    {"policy_source": "learned", "artifact": None},
    {"artifact": {"reference": "a", "digest": "x"}}, {"artifact": {}}, {"artifact": 5},
    {"artifact": {"reference": "a", "digest": DIGEST}},
]
SPEC_CASES = [
    {"kind": "ismcts", "search": {"iterations": 10}, "extra": 1},
    {"kind": "ismcts", "search": []}, {"kind": "ismcts", "search": "x"}, {"kind": "ismcts", "search": False},
    {"kind": "ismcts", "search": 0},
    {"kind": "random", "search": {"iterations": "x"}}, {"kind": "random", "search": []},
    {"kind": "random", "search": False}, {"kind": "random", "search": 0}, {"kind": "random", "search": {}},
    {"kind": "random", "search": None}, {"kind": "random", "search": 5}, {"kind": "random", "x": 1},
    {"kind": "random", "search": {"iterations": 0}},
    {"kind": "foo", "search": False}, {"kind": "foo", "search": None}, {"kind": "foo", "search": {}},
    {"kind": "foo", "search": 5}, {"kind": "foo"}, {"kind": 3}, {"kind": None},
    {"search": {}}, {"search": 5}, {"kind": ["random"]}, {"kind": "Random"}, {"kind": " random"},
    {"kind": "random"}, {"kind": "heuristic"}, {"kind": "ismcts"}, {"kind": "ismcts", "search": {}},
    {},
]
TABLE = [
    ("no bots", {}),
    ("bots null", {"bots": None}),
    ("bots empty", {"bots": {}}),
    ("bots int", {"bots": 5}),
    ("bots list", {"bots": []}),
    ("bots text", {"bots": "x"}),
    ("value int", {"bots": {"hero_arien": 5}}),
    ("value null", {"bots": {"hero_arien": None}}),
    ("value list", {"bots": {"hero_arien": []}}),
    ("unknown hero", {"bots": {"hero_zzz": {"kind": "random"}}}),
    ("unknown hero 2", {"bots": {"hero_zzz": {"kind": "random"}, "hero_aaa": {"kind": "random"}}}),
    ("unknown hero + heuristic", {"bots": {"hero_zzz": {"kind": "heuristic"}}}),
    ("unknown hero + ismcts", {"bots": {"hero_brogan": {"kind": "ismcts"}, "hero_zzz": {"kind": "random"}}}),
    ("name instead of id", {"bots": {"Brogan": {"kind": "random"}}}),
    ("two bots", {"bots": {"hero_arien": {"kind": "random"}, "hero_brogan": {"kind": "random"}}}),
    ("bad map + bots", {"map_name": "nope", "bots": {"hero_zzz": {"kind": "random"}}}),
    ("bad type + bots", {"game_type": "X", "bots": {"hero_zzz": {"kind": "random"}}}),
    ("bad hero + bots", {"red_heroes": ["Nope"], "bots": {"hero_zzz": {"kind": "random"}}}),
    ("422 from another field + bots", {"red_heroes": 5, "bots": {"hero_zzz": {"kind": "foo"}}}),
    ("422 from two fields + bots", {"map_name": 3, "bots": {"hero_brogan": {"kind": "foo"}}}),
]
for index, case in enumerate(SPEC_CASES):
    TABLE.append((f"spec {index}", {"bots": {"hero_brogan": case}}))
for index, case in enumerate(INT_CASES):
    TABLE.append((f"search {index}", search(**case)))
for index, case in enumerate(ARTIFACT_CASES):
    TABLE.append((f"artifact {index}", search(**case)))


def creation_table():
    print("== REST: bots at creation ==")
    for name, extra in TABLE:
        status, text = http("POST", "/games", {**BASE_BODY, **extra})
        if status == 201:
            created = json.loads(text)
            text = "ok " + ",".join(created) + f" players={len(created['player_tokens'])}"
        print(f"{name} | {json.dumps(extra, ensure_ascii=False, separators=(',', ':'))} | {status} {text[:1500]}")


# ---- The game --------------------------------------------------------------------------------


async def main():
    plan = scenario()
    status, text = http(
        "POST",
        "/games",
        {
            "map_name": "forgotten_island",
            "red_heroes": plan["red"],
            "blue_heroes": plan["blue"],
            "game_type": "LONG",
            "time_control": None,
            "player_names": {},
            "bots": plan["bots"],
        },
    )
    print("POST /games ->", status, "chaves", sorted(json.loads(text)) if status == 201 else text)
    if status != 201:
        raise SystemExit(1)
    created = json.loads(text)
    game_id = created["game_id"]
    print("game_id:", game_id)
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    spectator = created["spectator_token"]
    human = plan["human"]

    frames = []
    latest = {}
    last_rx = [time.monotonic()]

    async def reader(name, ws):
        try:
            async for raw in ws:
                msg = json.loads(raw)
                frames.append({"t": time.time(), "dir": "recv", "conn": name, "bytes": len(raw), "msg": msg})
                last_rx[0] = time.monotonic()
                if msg.get("type") == "STATE_UPDATE":
                    latest[name] = msg
        except ConnectionClosed as e:
            frames.append({"t": time.time(), "dir": "close", "conn": name, "code": e.rcvd.code if e.rcvd else None,
                           "reason": e.rcvd.reason if e.rcvd else None})

    async def quiet():
        while time.monotonic() - last_rx[0] < QUIET:
            await asyncio.sleep(0.02)

    conns = {}
    tasks = []
    names = ([human] if human else []) + ["spectator"]
    for name in names:
        token = spectator if name == "spectator" else tokens[name]
        ws = await connect(f"{WS}/games/{game_id}/ws?token={token}", max_size=None)
        conns[name] = ws
        print("connected", name, "extensions:", [type(e).__name__ for e in ws.protocol.extensions])
        tasks.append(asyncio.create_task(reader(name, ws)))
    await asyncio.sleep(0.3)
    await quiet()

    decisions = 0
    n = 0
    rollbacks = 0
    next_rollback = ROLLBACK_EVERY
    other_choice = False
    refused_ids = set()
    if human is None:
        # Bots only: waits for the end (or the time cap) and counts what the spectator saw.
        limit = time.monotonic() + (_opts.tempo if _opts.tempo else max(60, MAX_DECISIONS))
        while time.monotonic() < limit:
            await asyncio.sleep(0.5)
            st = latest.get("spectator")
            if st and (st.get("winner") or st["view"]["phase"] == "GAME_OVER"):
                break
        await quiet()
        decisions = sum(1 for f in frames if f["dir"] == "recv" and f["msg"].get("type") == "STATE_UPDATE")
    else:
        idle = 0
        while decisions < MAX_DECISIONS:
            st = latest.get(human)
            acted = False
            if st is not None and not st.get("winner"):
                req = st.get("input_request")
                view = st["view"]
                # The send number only moves when something is sent: the loop's idle laps (waiting for the
                # bot) vary from one server to the other and must not touch the `client_action_id`s.
                cid = f"a{n + 1}"
                undo = refusal = False
                msg = None
                if req is not None and ROLLBACK_EVERY and decisions >= next_rollback and req.get("can_rollback"):
                    msg = {"type": "ROLLBACK", "client_action_id": cid}
                    undo = True
                    rollbacks += 1
                    next_rollback = decisions + ROLLBACK_EVERY
                    other_choice = True
                elif VARIA and req is not None and not req.get("can_rollback") and req["request_id"] not in refused_ids:
                    msg = {"type": "ROLLBACK", "client_action_id": cid}
                    undo = refusal = True
                    refused_ids.add(req["request_id"])
                elif req is not None:
                    i = -1 if other_choice else (decisions * 5 + 3 if VARIA else 0)
                    msg = {"type": "SUBMIT_INPUT", "request_id": req["request_id"],
                           "selection": pick(req, human, i), "client_action_id": cid}
                    other_choice = False
                elif view["phase"] == "PLANNING":
                    me = own_hero(view, human)
                    if me["current_turn_card"] is None and me["hand"]:
                        msg = {"type": "COMMIT_CARD", "card_id": me["hand"][0]["id"], "client_action_id": cid}
                if msg is not None:
                    n += 1
                    if not refusal:
                        latest.pop(human, None)
                    last_rx[0] = time.monotonic()
                    frames.append({"t": time.time(), "dir": "send", "conn": human, "msg": msg})
                    await conns[human].send(json.dumps(msg))
                    await quiet()
                    decisions += 0 if undo else 1
                    acted = True
            if acted:
                idle = 0
                continue
            # Nothing to do now: the bots may still be playing (the 0.5 s pause between moves).
            idle += 1
            if idle > 4 or (st is not None and st.get("winner")):
                break
            await asyncio.sleep(1.0)
            await quiet()
    # In a bots-only game the Rust server plays faster than the spectator connects: how many
    # frames it catches depends on the race, so the count is not comparable (the log is).
    race = SCENARIO == "bots"
    print("decisions played:", "(does not count: depends on the race)" if race else decisions)
    print("undos requested:", rollbacks)

    # Edge cases, recorded in the same session.
    if human:
        for msg in [{"type": "GET_VIEW"}, {"type": "ROLLBACK"}]:
            frames.append({"t": time.time(), "dir": "send", "conn": human, "msg": msg})
            await conns[human].send(json.dumps(msg))
            await asyncio.sleep(0.3)
    frames.append({"t": time.time(), "dir": "send", "conn": "spectator", "msg": {"type": "PASS_TURN"}})
    await conns["spectator"].send(json.dumps({"type": "PASS_TURN"}))
    await asyncio.sleep(0.3)
    await quiet()

    for ws in conns.values():
        await ws.close()
    for t in tasks:
        t.cancel()
    with open(OUT, "w") as f:
        for fr in frames:
            f.write(json.dumps(fr, separators=(",", ":"), ensure_ascii=False) + "\n")
    types = {}
    for fr in frames:
        if fr["dir"] == "recv":
            types[fr["msg"]["type"]] = types.get(fr["msg"]["type"], 0) + 1
    print("types received:", {k: v for k, v in types.items() if k != "STATE_UPDATE"} if race else types)
    print("errors:", [fr["msg"] for fr in frames if fr["dir"] == "recv" and fr["msg"]["type"] == "ERROR"])
    last = latest.get("spectator") or {}
    print("winner:", last.get("winner"))

    if not _opts.sem_tabela:
        creation_table()


asyncio.run(main())
