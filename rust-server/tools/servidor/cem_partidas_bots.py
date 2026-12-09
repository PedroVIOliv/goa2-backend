"""Plays N consecutive bots-only games to the end, each with an open WebSocket spectator.

It is F13's done criterion: 100 games in a row, without error, on one-lane and two-lane maps,
at tables from 1x1 to 5x5, with random ready heroes. Each game: `POST /games` with `bots` for
all the heroes, a spectator reads the `STATE_UPDATE`s until the `GAME_OVER` phase. It fails (and the command
exits with code 1) if the creation is refused for a reason other than a table size the map does not take, if an
`ERROR` arrives, if the socket closes before the end or if the game exceeds the time.

Usage (the reference's Python has `websockets`):
  $REF/.venv/bin/python tools/servidor/cem_partidas_bots.py <port> [--partidas 100] [--semente 1]
      [--tempo 600] [--mesas 1,2,3,4,5] [--bot random|heuristic|ismcts] [--iteracoes N] [--prazo S]
      [--simultaneas K] [--tipo QUICK|LONG] [--mapa NAME]

`--tipo` and `--mapa` fix the type and the map (default: drawn). The hybrid leaf (`GOA2_HYBRID_VALUE_MODEL`,
B11b) only evaluates `LONG` on `forgotten_island`: `--tipo LONG --mapa forgotten_island`.

`--mesas`: the team sizes drawn (default 1 to 5). A table that the map does not take (400 at
creation) is drawn again and stays in the `recusadas` count.

`--bot` is the type of all bots (default `random`); with `ismcts`, `--iteracoes` and `--prazo`
(`decision_timeout_seconds`) go in the `search`. `--simultaneas K` plays the games K at a time, all together
(B11a's memory proof: 8 `ismcts` games at the same time).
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

args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
args.add_argument("port", type=int)
args.add_argument("--partidas", type=int, default=100)
args.add_argument("--semente", type=int, default=1)
args.add_argument("--tempo", type=float, default=600.0)
args.add_argument("--mesas", default="1,2,3,4,5")
args.add_argument("--bot", choices=["random", "heuristic", "ismcts"], default="random")
args.add_argument("--iteracoes", type=int, default=0)
args.add_argument("--prazo", type=float, default=None)
args.add_argument("--simultaneas", type=int, default=1)
args.add_argument("--tipo", choices=["QUICK", "LONG"], default=None)
args.add_argument("--mapa", default=None)
opts = args.parse_args()
BASE = f"http://127.0.0.1:{opts.port}"
WS = f"ws://127.0.0.1:{opts.port}"
rng = random.Random(opts.semente)
SIZES = [int(x) for x in opts.mesas.split(",")]
TWO_LANES = {"across_the_river", "magma_and_ice"}


def bot_spec():
    spec = {"kind": opts.bot}
    search = {}
    if opts.iteracoes:
        search["iterations"] = opts.iteracoes
    if opts.prazo is not None:
        search["decision_timeout_seconds"] = opts.prazo
    if search:
        spec["search"] = search
    return spec


def http(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req) as res:
            return res.status, json.load(res)
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read().decode() or "null")


def hero_id(name):
    return "hero_" + name.lower().replace(" ", "_")


async def one(index, maps, names):
    refused = 0
    while True:
        size = rng.choice(SIZES)
        map_name = opts.mapa or rng.choice(maps)
        picked = rng.sample(names, 2 * size)
        red, blue = picked[:size], picked[size:]
        status, created = http(
            "POST",
            "/games",
            {
                "map_name": map_name,
                "red_heroes": red,
                "blue_heroes": blue,
                "game_type": opts.tipo or rng.choice(["QUICK", "LONG"]),
                "bots": {hero_id(n): bot_spec() for n in picked},
            },
        )
        if status == 201:
            break
        if status == 400 and refused < 20:
            refused += 1
            continue
        return {"ok": False, "why": f"creation refused: {status} {created}", "map": map_name, "size": size}
    game_id = created["game_id"]
    started = time.monotonic()
    updates = 0
    async with connect(f"{WS}/games/{game_id}/ws?token={created['spectator_token']}", max_size=None) as ws:
        try:
            while True:
                left = opts.tempo - (time.monotonic() - started)
                if left <= 0:
                    return {"ok": False, "why": f"exceeded {opts.tempo:.0f} s ({updates} updates)",
                            "map": map_name, "size": size, "game_id": game_id}
                msg = json.loads(await asyncio.wait_for(ws.recv(), left))
                if msg["type"] == "ERROR":
                    return {"ok": False, "why": f"ERROR: {msg}", "map": map_name, "size": size, "game_id": game_id}
                if msg["type"] == "STATE_UPDATE":
                    updates += 1
                    if msg["view"]["phase"] == "GAME_OVER":
                        break
        except ConnectionClosed as e:
            return {"ok": False, "why": f"socket closed ({e.rcvd.code if e.rcvd else None})", "map": map_name,
                    "size": size, "game_id": game_id}
        except TimeoutError:
            return {"ok": False, "why": f"exceeded {opts.tempo:.0f} s ({updates} updates)",
                    "map": map_name, "size": size, "game_id": game_id}
    return {
        "ok": True, "map": map_name, "size": size, "game_id": game_id, "updates": updates,
        "seconds": time.monotonic() - started, "refused": refused,
        "winner": msg.get("winner") or msg["view"].get("winner"),
    }


async def main():
    _, names = http("GET", "/heroes")
    _, maps = http("GET", "/drafts/maps")
    print(f"{len(names)} ready heroes, {len(maps)} maps: {maps}")
    results = []
    failed = False
    for start in range(1, opts.partidas + 1, opts.simultaneas):
        batch = range(start, min(start + opts.simultaneas, opts.partidas + 1))
        batch_results = await asyncio.gather(*[one(i, maps, names) for i in batch])
        for i, r in zip(batch, batch_results):
            results.append(r)
            lanes = 2 if r["map"] in TWO_LANES else 1
            if r["ok"]:
                print(f"{i:3} ok  {r['map']:20} {r['size']}x{r['size']} lanes={lanes} {r['updates']:5} updates "
                      f"{r['seconds']:6.1f} s recusadas={r['refused']}", flush=True)
            else:
                print(f"{i:3} ERROR {r['map']:20} {r['size']}x{r['size']} lanes={lanes} {r['why']}", flush=True)
                failed = True
        if failed:
            break
    done = [r for r in results if r["ok"]]
    print(f"== {len(done)} of {opts.partidas} games finished without error ==")
    for lanes, label in ((1, "one lane"), (2, "two lanes")):
        mine = [r for r in done if (r["map"] in TWO_LANES) == (lanes == 2)]
        by_size = {s: sum(1 for r in mine if r["size"] == s) for s in sorted(SIZES)}
        print(f"{label}: {len(mine)} games, per table {by_size}")
    if done:
        secs = sorted(r["seconds"] for r in done)
        ups = sorted(r["updates"] for r in done)
        print(f"time per game: min {secs[0]:.1f} s, median {secs[len(secs) // 2]:.1f} s, max {secs[-1]:.1f} s")
        print(f"updates per game: min {ups[0]}, median {ups[len(ups) // 2]}, max {ups[-1]}")
        print("winners:", {w: sum(1 for r in done if r["winner"] == w) for w in {r["winner"] for r in done}})
    raise SystemExit(0 if len(done) == opts.partidas else 1)


asyncio.run(main())
