"""Plays a whole game (two players, seeded random choices) until there is a winner.

Serves any game server (reference Python or Rust): creates the game, connects the two
players over WebSocket and answers each request until the view carries `winner`. Writes on one line the
JSON `{"game_id", "tokens": {hero_id: token}, "spectator", "decisions"}`, which is what the replay
and sharing probes (`comparar_replays.py`) need.

Usage (the reference's Python has `websockets`):
  $REF/.venv/bin/python tools/servidor/jogar_ate_o_fim.py <port> [--semente N] [--tipo QUICK|LONG]
      [--max N] [--herois Arien,Brogan] [--parar-em N]

`--parar-em N`: stops after N decisions, with the game still without a winner (for the sharing
409).
"""

import argparse
import asyncio
import json
import random
import time
import urllib.error
import urllib.request

from websockets.asyncio.client import connect
from websockets.exceptions import ConnectionClosed

args = argparse.ArgumentParser()
args.add_argument("port", type=int)
args.add_argument("--semente", type=int, default=1)
args.add_argument("--tipo", default="QUICK")
args.add_argument("--max", type=int, default=20000)
args.add_argument("--herois", default="Arien,Brogan")
args.add_argument("--parar-em", type=int, default=0)
opts = args.parse_args()
BASE = f"http://127.0.0.1:{opts.port}"
WS = f"ws://127.0.0.1:{opts.port}"
rng = random.Random(opts.semente)


def create():
    red, blue = opts.herois.split(",")
    body = json.dumps(
        {
            "map_name": "forgotten_island",
            "red_heroes": [red],
            "blue_heroes": [blue],
            "game_type": opts.tipo,
            "time_control": None,
            "player_names": {},
        }
    ).encode()
    req = urllib.request.Request(BASE + "/games", data=body, method="POST")
    req.add_header("Content-Type", "application/json")
    with urllib.request.urlopen(req) as res:
        return json.load(res)


def pick(req, hero_id):
    """A drawn option of the request (the same type map as `gravar_sessao.py`)."""
    t = req["type"]
    one = lambda options: options[rng.randrange(len(options))]  # noqa: E731
    if t in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN", "SELECT_NUMBER", "SELECT_CARD", "SELECT_HEX"):
        return one(req["valid_options"])
    if t in ("CHOOSE_ACTION", "SELECT_OPTION", "SELECT_CARD_OR_PASS"):
        return one(req["options"])["id"]
    if t == "CONFIRM_PASSIVE":
        return one(req["options"])
    if t == "CHOOSE_ACTOR":
        return one(req["player_ids"])
    if t == "CHOOSE_RESPAWN":
        return one(req.get("options") or req.get("valid_hexes"))
    if t == "CHOOSE_RESPAWN_HEX":
        return one(req["valid_hexes"])
    if t == "UPGRADE_PHASE":
        return {"hero_id": hero_id, "card_id": one(req["players"][hero_id]["options"])["pair"][0]}
    raise ValueError(f"request type with no rule: {t}")


def own_hero(view, hero_id):
    for team in view["teams"].values():
        for hero in team["heroes"]:
            if hero["id"] == hero_id:
                return hero
    raise KeyError(hero_id)


async def main():
    created = create()
    game_id = created["game_id"]
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    latest, conns, tasks = {}, {}, []
    last_rx = [time.monotonic()]

    async def reader(name, ws):
        try:
            async for raw in ws:
                msg = json.loads(raw)
                last_rx[0] = time.monotonic()
                if msg.get("type") == "STATE_UPDATE":
                    latest[name] = msg
        except ConnectionClosed:
            pass

    for name, token in tokens.items():
        ws = await connect(f"{WS}/games/{game_id}/ws?token={token}", max_size=None)
        conns[name] = ws
        tasks.append(asyncio.create_task(reader(name, ws)))

    async def quiet():
        while time.monotonic() - last_rx[0] < 0.03:
            await asyncio.sleep(0.005)

    await asyncio.sleep(0.3)
    await quiet()
    decisions, over, stalls = 0, False, 0
    while decisions < opts.max and not (opts.parar_em and decisions >= opts.parar_em):
        acted = False
        for hero_id in tokens:
            st = latest.get(hero_id)
            if st is None:
                continue
            if st.get("winner") or st["view"]["phase"] == "GAME_OVER":
                over = True
                break
            req = st.get("input_request")
            if req is not None:
                msg = {"type": "SUBMIT_INPUT", "request_id": req["request_id"], "selection": pick(req, hero_id)}
            elif st["view"]["phase"] == "PLANNING":
                me = own_hero(st["view"], hero_id)
                if me["current_turn_card"] is not None:
                    continue
                msg = (
                    {"type": "COMMIT_CARD", "card_id": rng.choice(me["hand"])["id"]}
                    if me["hand"]
                    else {"type": "PASS_TURN"}
                )
            else:
                continue
            latest.pop(hero_id, None)
            last_rx[0] = time.monotonic()
            await conns[hero_id].send(json.dumps(msg))
            # Waits for the new view from whoever played; a server under load takes longer than the silence.
            deadline = time.monotonic() + 5
            while hero_id not in latest and time.monotonic() < deadline:
                await asyncio.sleep(0.005)
            await quiet()
            decisions += 1
            acted = True
            break
        if over:
            break
        if not acted:
            # Nobody has anything to do: asks for the view again before giving up (late answer).
            stalls += 1
            if stalls > 3:
                break
            for ws in conns.values():
                await ws.send(json.dumps({"type": "GET_VIEW"}))
            await asyncio.sleep(0.3)
            await quiet()
        else:
            stalls = 0
    for ws in conns.values():
        await ws.close()
    for t in tasks:
        t.cancel()
    print(
        json.dumps(
            {
                "game_id": game_id,
                "tokens": tokens,
                "spectator": created["spectator_token"],
                "decisions": decisions,
                "over": over,
            }
        )
    )


asyncio.run(main())
