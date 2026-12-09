"""Probes a game server as a browser would and records the session, frame by frame.

Serves the reference Python server (`subir_python.py`) and the Rust server: the
same probe on both, with the same seed, has to give the same messages
(`docs/pesquisa/servidor-rust.md`, section 7).

Usage (the reference's Python has `websockets`):
  $REF/.venv/bin/python tools/servidor/gravar_sessao.py <port> <output.jsonl> [decisions]
      [--rollback-a-cada N] [--varia] [--silencio S] [--rewind-em N] [--prejogo] [--sala] [--razzle] [--torta] [--torta-tipo T]

`--rollback-a-cada N`: every N decisions, the first time the request of whoever is deciding offers
`can_rollback`, sends `ROLLBACK` instead of answering and, on that player's next answer,
chooses the **last** option (not the first): the real use, undoing to choose something else.
`--varia`: instead of always the first option, an option that moves with the decision number (the same
on both servers), so the game goes through attack and defense, requests to another player (the undo
boundary) and the upgrade phase; and, on requests of whoever decides **without** `can_rollback`, tries a
`ROLLBACK` (which has to be refused) once per request.
`--rewind-em N`: after N decisions, the rewind-by-vote scenario (F5): the history
(`GET /games/{id}/overrides/history`) from the three points of view, proposals refused at the door
(target out of range, spectator), one rejected proposal, one cancelled, a cancellation by someone who did not
propose, and one approved that takes the game back 3 decisions; the history again; and the game goes on.
`--prejogo` (F11): the game becomes Arien and Rowenna against Brogan and Misa, with cheats, and before
the move loop comes the pre-game and planning scenario: moving the starting position (right,
repeated, off the map, invalid `op`), requesting, refusing, cancelling and accepting the swap with the
teammate (and with the enemy, with oneself, without a target), a request that vanishes when the hero confirms the
card, `CHEATS_GOLD` (right, hero that does not exist, zero and negative amount, no amount),
`UNCOMMIT_CARD` and `FINISH_PLANNING` (right and refused), `PASS_TURN` refused and moving after
confirming. The swap request ids go as Python's (the comparator translates them).
`--razzle` (batch B): the game is Razzle against Brogan (the multi-piece hero), with the same script; with `--sala`
the `PING` targets of card and tile (`ping-*`) count for Razzle and for Brogan.
`--sala` (F8): two more spectators besides the first (one of them leaves at decision 5 and a new one enters
in its place; all receive the same messages as the usual spectator) and, at the end, the scenario of
invalid input: a new connection (player or spectator) for each malformed message (text that
is not JSON, missing type, of another type or unknown, fields of the wrong type, malformed `PING`, `POINTER` and
voting, what the spectator cannot send). Each connection is called `sala-<case>` and is
compared frame by frame. The few inputs on which Rust answers differently from Python on
purpose (JSON that is not an object, `type` that is a list or object, `NaN`, nesting above 128
levels, binary frame) stay in `sala-dif-*` connections, and what Rust has to answer is in a table in
`comparar_sessoes.py` (section 7 of the design). `--silencio` applies to the wait after each message.
`--relogio` (F6): the game is born with a short `time_control` (30 s of planning, 3 s of resolution and of
answer, zero bank) and before the move loop comes the clock scenario: the table waits for everyone to be
ready (playing before, spectator `SET_READY`, crooked, repeated, unmarked), the game starts, an approved
`pause` proposal freezes the clock (playing and proposing again are refused) until everyone marks
ready, and the first time someone decides a `CHOOSE_ACTION` with `HOLD` the probe **lets the deadline
expire** (the automatic decision is the only one that does not depend on a draw). With `--rewind-em` the rewind
happens with the clock running: Python loses the clock after it (defect 2) and Rust does not. REST
gains the 422s of invalid `time_control`. The times the clock shows come from each server's wall
clock: the comparator checks them with tolerance.
`--overrides-em N` (F7): after N decisions, the scenario of the `patch`, `unstick` and
`reveal_player` overrides in the middle of the game: proposals refused at the door (operation that does not exist, of
another family, arguments that Pydantic refuses), values (gold, level, wave, tie, lives, items),
pieces on the board (move, remove, put back, occupied tile, off the map), marker, effect, a
card between zones, the four unstick operations with an open request (which gets a new id), revealing
a player's link (the token only to the players), one rejected proposal and one cancelled; the history
(`/overrides/history`) before and after, and the game goes on from there. Combines with `--prejogo`
(4 players, threshold of 3) and with `--rewind-em`.
`--passa` (batch B): before the first move, the first hero has the hand emptied by `move_card`
overrides (card from hand to the discard, one proposal per card) and, with the hand empty, passes the turn
(`PASS_TURN`) in each planning. It is the only way to get the `pass` decision in the log: in the real
game the hand does not empty in planning.
`--torta` (final sweep): the moves go on (and a few more, if the table is in planning, until there is an
open request) and, at the end of the session, with the game's connections closed, a new connection (`torta-*`) for each
malformed answer (`selecoes_tortas.py`: wrong types, text in place of a number, huge indexes and tiles, ids that
do not exist, deeply nested junk, crooked `request_id` and `client_action_id`) followed by a `GET_VIEW`: no
answer may change the state or bring the game down, and the answers have to match Python's (the ones that by
chance are valid, like `0` or `CONFIRM`, walk both servers the same way). The cases on which
Rust answers differently on purpose (message above the 64 KiB cap: closes with 1009) stay in `torta-dif-*`.
`--torta-tipo T1,T2`: with `--torta`, the moves go on until the open request is of one of these types
(`SELECT_HEX`, `SELECT_UNIT`, `SELECT_CARD`, `SELECT_NUMBER`...; at most 400 more decisions), so the malformed
answers land on requests of different shapes.
`--silencio S`: how long the probe waits without receiving anything before the next move (default 0.15 s;
a slow server needs more, and the two probes have to use the same value).

1. REST error formats (route 404, validation 422, 405).
2. Refused WebSocket handshake (invalid token, another game's token, no token): the
   raw HTTP response, which is what really reaches the browser.
3. An Arien x Brogan game with 2 players and 1 spectator, always playing the first
   option (in planning, the first card of the hand); each frame sent and received goes
   to <output.jsonl> (`{"t","dir":"send"|"recv"|"close","conn","msg"}`).
4. Edge cases: GET_VIEW, unknown type, old request_id, ROLLBACK, PING, POINTER,
   text that is not JSON, spectator trying to play.
5. Socket replacement (4002).

The default is 60 decisions; a whole game goes past 2,000.
"""

import argparse
import asyncio
import json
import socket
import sys
import time
import urllib.error
import urllib.request
import zlib

from selecoes_tortas import QUEBRA_O_PYTHON, corpos, pode_andar, selecoes
from websockets.asyncio.client import connect
from websockets.exceptions import ConnectionClosed, InvalidStatus

_args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
_args.add_argument("port", type=int)
_args.add_argument("saida")
_args.add_argument("decisoes", type=int, nargs="?", default=60)
_args.add_argument("--rollback-a-cada", type=int, default=0, metavar="N")
_args.add_argument("--varia", action="store_true")
_args.add_argument("--silencio", type=float, default=0.15, metavar="S")
_args.add_argument("--rewind-em", type=int, default=0, metavar="N")
_args.add_argument("--prejogo", action="store_true")
_args.add_argument("--razzle", action="store_true")
_args.add_argument("--sala", action="store_true")
_args.add_argument("--relogio", action="store_true")
_args.add_argument("--overrides-em", type=int, default=0, metavar="N")
_args.add_argument("--passa", action="store_true")
_args.add_argument("--torta", action="store_true")
_args.add_argument("--torta-tipo", default="")
_opts = _args.parse_args()
PORT = _opts.port
OUT = _opts.saida
MAX_DECISIONS = _opts.decisoes
ROLLBACK_EVERY = _opts.rollback_a_cada
VARIA = _opts.varia
QUIET = _opts.silencio
REWIND_AT = _opts.rewind_em
PREJOGO = _opts.prejogo
RAZZLE = _opts.razzle
SALA = _opts.sala
RELOGIO = _opts.relogio
OVERRIDES_AT = _opts.overrides_em
PASSA = _opts.passa
TORTA = _opts.torta
TORTA_TIPOS = {t for t in _opts.torta_tipo.split(",") if t}  # empty: any open request
# Short on purpose: the deadline expires during the probe. Loose planning (the probe plays fast) and
# short resolution (it is where it lets the time run out).
TIME_CONTROL = (
    {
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
    if RELOGIO
    else None
)
# Two 3 s resolution deadlines in a row (the one of the hero the probe lets expire and the other's) and some slack: with
# less, the probe's return falls at the time of the second deadline and who arrives first (the probe's answer or the deadline)
# changes from one recording to the other, with the second deadline's automatic decision drawn instead of `HOLD`.
EXPIRE_WAIT = 3 + 3 + 2.5
BASE = f"http://127.0.0.1:{PORT}"
WS = f"ws://127.0.0.1:{PORT}"


def http(method, path, body=None, headers=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    for k, v in (headers or {}).items():
        req.add_header(k, v)
    try:
        with urllib.request.urlopen(req) as res:
            return res.status, dict(res.headers), res.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers), e.read().decode()


def raw_handshake(path):
    """The raw HTTP response to an upgrade request (what the browser receives)."""
    s = socket.create_connection(("127.0.0.1", PORT))
    s.sendall(
        (
            f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nUpgrade: websocket\r\n"
            "Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
            "Sec-WebSocket-Version: 13\r\n"
            "Sec-WebSocket-Extensions: permessage-deflate; client_max_window_bits\r\n\r\n"
        ).encode()
    )
    s.settimeout(2)
    buf = b""
    try:
        while b"\r\n\r\n" not in buf:
            chunk = s.recv(4096)
            if not chunk:
                break
            buf += chunk
    except TimeoutError:
        pass
    s.close()
    return buf.decode(errors="replace")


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


NEW = {"map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"]}


def _card(hero, zone, **more):
    return {"kind": "CARD", "hero_id": hero, "zone": zone, **more}


# `PING` targets of card and tile, with the errors of crooked target (`_normalize_ping_target`).
def ping_cases(me, other):
    """The `PING` targets of `me` (the connection's hero) and of `other` (the other team's)."""
    short = lambda h: h[5:]  # noqa: E731
    return [
        (f"current-{short(me)}", _card(me, "CURRENT")),
        (f"current-{short(other)}", _card(other, "CURRENT")),
        (f"extra-{short(me)}", _card(me, "EXTRA")),
        (f"extra-{short(other)}", _card(other, "EXTRA")),
        (f"ultimate-{short(me)}", _card(me, "ULTIMATE")),
        (f"ultimate-{short(other)}", _card(other, "ULTIMATE")),
        *[(f"played-{short(me)}-{i}", _card(me, "PLAYED", index=i)) for i in (0, 1, 2, 3, 99)],
        *[(f"played-{short(other)}-{i}", _card(other, "PLAYED", index=i)) for i in (0, 1, 2, 3)],
        *[(f"discard-{short(me)}-{i}", _card(me, "DISCARD", index=i)) for i in (0, 1, 2, 5, 99)],
        *[(f"discard-{short(other)}-{i}", _card(other, "DISCARD", index=i)) for i in (0, 1, 2, 5)],
        (f"cast-{short(me)}-0", _card(me, "CAST", index=0)),
        (f"cast-{short(me)}-1", _card(me, "CAST", index=1)),
        (f"cast-{short(other)}-0", _card(other, "CAST", index=0)),
        ("indice-negativo", _card(me, "PLAYED", index=-1)),
        ("indice-texto", _card(me, "PLAYED", index="0")),
        ("indice-decimal", _card(me, "PLAYED", index=1.5)),
        ("indice-inteiro-decimal", _card(me, "PLAYED", index=1.0)),
        ("indice-booleano", _card(me, "PLAYED", index=True)),
        ("indice-nulo", _card(me, "PLAYED", index=None)),
        ("indice-ausente", _card(me, "PLAYED")),
        ("indice-enorme", _card(me, "DISCARD", index=10**30)),
        ("indice-nao-conta-no-current", _card(me, "CURRENT", index=-7)),
        ("zona-minuscula", _card(me, "current")),
        ("zona-ausente", {"kind": "CARD", "hero_id": me}),
        ("zona-numero", _card(me, 3)),
        ("zona-nula", _card(me, None)),
        ("zona-desconhecida", _card(me, "HAND")),
        ("heroi-ausente", {"kind": "CARD", "zone": "CURRENT"}),
        ("heroi-vazio", _card("", "CURRENT")),
        ("heroi-numero", _card(5, "CURRENT")),
        ("heroi-nulo", _card(None, "CURRENT")),
        ("heroi-que-nao-existe", _card("hero_nobody", "CURRENT")),
        ("heroi-100-letras", _card("h" * 100, "CURRENT")),
        ("heroi-101-letras", _card("h" * 101, "CURRENT")),
        ("heroi-sem-prefixo", _card("arien", "CURRENT")),
        ("tipo-minusculo", {"kind": "card", "hero_id": me, "zone": "CURRENT"}),
        ("tipo-nulo", {"kind": None}),
        ("tipo-ausente", {"hero_id": me, "zone": "CURRENT"}),
        ("casa-valida", {"kind": "HEX", "hex": {"q": 0, "r": 0, "s": 0}}),
        ("casa-fora-do-mapa", {"kind": "HEX", "hex": {"q": 50, "r": -25, "s": -25}}),
        ("casa-s-errado", {"kind": "HEX", "hex": {"q": 1, "r": 0, "s": 0}}),
        ("casa-sem-s", {"kind": "HEX", "hex": {"q": 0, "r": 0}}),
        ("casa-decimal", {"kind": "HEX", "hex": {"q": 0.0, "r": 0, "s": 0}}),
        ("casa-booleano", {"kind": "HEX", "hex": {"q": False, "r": 0, "s": 0}}),
        ("casa-enorme", {"kind": "HEX", "hex": {"q": 10**30, "r": -(10**30), "s": 0}}),
        ("casa-sem-hex", {"kind": "HEX"}),
        ("casa-hex-lista", {"kind": "HEX", "hex": [0, 0, 0]}),
    ]


async def main():
    print("== REST: error formats ==")
    for method, path, body in [
        ("GET", "/does-not-exist", None),
        ("POST", "/games", {"map_name": 3}),
        ("PUT", "/games", None),
        ("POST", "/games", {"map_name": "does_not_exist", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"]}),
        ("GET", "/games/abc/spectator-token", None),
        ("GET", "/heroes/metadata", None),
        ("GET", "/drafts/maps", None),
        *(
            [
                ("POST", "/games", {**NEW, "time_control": {}}),
                ("POST", "/games", {**NEW, "time_control": {**TIME_CONTROL, "planning_allowance_seconds": -1}}),
                ("POST", "/games", {**NEW, "time_control": {**TIME_CONTROL, "max_time_bank_seconds": 0,
                                                            "initial_time_bank_seconds": 5}}),
                ("POST", "/games", {**NEW, "time_control": {**TIME_CONTROL, "automatic_turn_limit": "x",
                                                            "enforce_timeouts": "maybe"}}),
                ("POST", "/games", {**NEW, "time_control": 7}),
            ]
            if RELOGIO
            else []
        ),
    ]:
        status, headers, text = http(method, path, body)
        keep = {k: v for k, v in headers.items() if k.lower() in ("content-type", "allow", "retry-after", "server")}
        print(method, path, "->", status, keep, text[:4000])

    status, headers, text = http(
        "POST",
        "/games",
        {
            "map_name": "forgotten_island",
            "red_heroes": ["Arien", "Rowenna"] if PREJOGO else ["Razzle" if RAZZLE else "Arien"],
            "blue_heroes": ["Brogan", "Misa"] if PREJOGO else ["Brogan"],
            "cheats_enabled": PREJOGO,
            "game_type": "LONG",
            "time_control": TIME_CONTROL,
            "player_names": {},
        },
    )
    print("POST /games ->", status, text)
    created = json.loads(text)
    game_id = created["game_id"]
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    spectator = created["spectator_token"]

    print("== WebSocket: refused handshakes (raw response) ==")
    for label, path in [
        ("invalid token", f"/games/{game_id}/ws?token=none"),
        ("another game's token", f"/games/other/ws?token={spectator}"),
        ("no token", f"/games/{game_id}/ws"),
    ]:
        print(label, "->", repr(raw_handshake(path)[:200]))
        try:
            async with connect(WS + path) as ws:
                # Rust accepts the handshake and closes with 4001, 4003 or 4004 (decision 3, 07/12/2026).
                print("  connected; waiting for the server to close")
                try:
                    await asyncio.wait_for(ws.recv(), 2)
                    print("  received a message?!")
                except ConnectionClosed as e:
                    close = e.rcvd
                    print("  closed with code", close.code if close else None, repr(close.reason) if close else None)
        except InvalidStatus as e:
            print("  websockets client: HTTP", e.response.status_code)
        except Exception as e:  # noqa: BLE001
            print("  websockets client:", type(e).__name__, e)
    print("handshake accepted ->", repr(raw_handshake(f"/games/{game_id}/ws?token={spectator}")[:400]))

    frames = []
    latest = {}
    proposals = {}  # the last override proposal seen per connection
    resolved = [0]  # how many `OVERRIDE_RESOLVED` arrived (the approved rewind takes a while in Python)
    revealed = []  # `PLAYER_LINK_REVEALED` received: (connection, hero, whether the token is the hero's)
    last_rx = [time.monotonic()]

    async def reader(name, ws):
        try:
            async for raw in ws:
                msg = json.loads(raw)
                frames.append({"t": time.time(), "dir": "recv", "conn": name, "bytes": len(raw), "msg": msg})
                last_rx[0] = time.monotonic()
                if msg.get("type") == "STATE_UPDATE":
                    latest[name] = msg
                elif msg.get("type") == "OVERRIDE_PROPOSED":
                    proposals[name] = msg["proposal_id"]
                elif msg.get("type") == "OVERRIDE_RESOLVED":
                    resolved[0] += 1
                elif msg.get("type") == "PLAYER_LINK_REVEALED":
                    revealed.append((name, msg["hero_id"], msg["token"] == tokens.get(msg["hero_id"])))
        except ConnectionClosed as e:
            frames.append({"t": time.time(), "dir": "close", "conn": name, "code": e.rcvd.code if e.rcvd else None,
                           "reason": e.rcvd.reason if e.rcvd else None})

    async def send(name, ws, msg):
        frames.append({"t": time.time(), "dir": "send", "conn": name, "msg": msg})
        await ws.send(json.dumps(msg))

    async def quiet():
        while time.monotonic() - last_rx[0] < QUIET:
            await asyncio.sleep(0.02)

    def history(label, token):
        status, _, text = http("GET", f"/games/{game_id}/overrides/history",
                               headers={"Authorization": f"Bearer {token}"})
        body = json.loads(text)
        print(f"history {label} -> {status} {json.dumps(body, separators=(',', ':'), ensure_ascii=False)}")
        return body

    async def say(name, msg):
        last_rx[0] = time.monotonic()
        await send(name, conns[name], msg)
        await quiet()

    async def rewind_scenario():
        print("== rewind by vote (F5) ==")
        first, second, *rest = list(tokens)  # with `--prejogo` there are 4 players
        before = history("before/player", tokens[first])
        history("before/other player", tokens[second])
        history("before/spectator", spectator)
        total = before["total"]
        target = max(0, total - 3)
        print("rewind: decisions in the log", total, "target", target)
        propose = lambda to: {"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": to}  # noqa: E731
        # Refused at the door: target out of range and spectator.
        await say(first, propose(total + 1000))
        await say("spectator", propose(target))
        # Rejected: the other player votes against.
        await say(first, propose(target))
        await say(second, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[second], "approve": False})
        for name in rest[:1]:  # 4 voters: the rejection needs two votes against
            await say(name, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[name], "approve": False})
        # Cancelled by whoever proposed; cancelling again and voting on the one that already closed give an error.
        await say(first, propose(target))
        stale = proposals[second]
        await say(first, {"type": "CANCEL_OVERRIDE", "proposal_id": stale})
        await say(second, {"type": "CANCEL_OVERRIDE", "proposal_id": stale})
        await say(second, {"type": "VOTE_OVERRIDE", "proposal_id": stale, "approve": True})
        # Approved: the other player proposes, whoever did not propose cannot cancel, and the first votes in favor.
        await say(second, propose(target))
        await say(first, {"type": "CANCEL_OVERRIDE", "proposal_id": proposals[first]})
        seen = resolved[0]
        await say(first, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[first], "approve": True})
        for name in rest[: len(tokens) // 2 + 1 - 2]:  # 4 voters: the approval needs 3 votes
            await say(name, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[name], "approve": True})
        # Python redoes the game in a separate process: waits for the result to reach all the connections.
        deadline = time.monotonic() + 60
        while resolved[0] < seen + len(tokens) + 1 and time.monotonic() < deadline:
            await asyncio.sleep(0.05)
        await quiet()
        await say(second, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[first], "approve": True})
        after = history("after/player", tokens[first])
        history("after/other player", tokens[second])
        history("after/spectator", spectator)
        print("rewind: decisions in the log after", after["total"])
        # The requests the game has now are new: the loop starts again from them.
        for name in tokens:
            latest.pop(name, None)
        for name in tokens:
            await say(name, {"type": "GET_VIEW"})

    async def empty_hand_scenario():
        """`--passa`: takes the first hero's hand to the discard, card by card, through overrides."""
        print("== passa: empty hand through overrides ==")
        first = next(iter(tokens))
        need = len(tokens) // 2 + 1
        hand = [c["id"] for c in own_hero(latest[first]["view"], first)["hand"]]
        for k, card in enumerate(hand):
            await say(first, {"type": "PROPOSE_OVERRIDE", "client_action_id": f"p{k}", "family": "patch",
                              "op": "move_card",
                              "args": {"hero_id": first, "card_id": card, "zone": "discard"}})
            for name in [n for n in tokens if n != first][: need - 1]:
                await say(name, {"type": "VOTE_OVERRIDE", "proposal_id": proposals.get(name, "none"),
                                 "approve": True})
        for name in tokens:
            latest.pop(name, None)
        for name in tokens:
            await say(name, {"type": "GET_VIEW"})
        print(f"passa: {len(hand)} cards from {first}'s hand went to the discard")

    async def overrides_scenario():
        print("== overrides: patch, unstick e reveal_player (F7) ==")
        first, second, *_ = list(tokens)
        need = len(tokens) // 2 + 1  # the threshold: the proposer counts as the first vote
        before = history("before/player", tokens[first])
        print("overrides: decisions in the log before", before["total"])
        corner = [{"q": -11, "r": -14, "s": 25}, {"q": -11, "r": -13, "s": 24}, {"q": -11, "r": -12, "s": 23}]
        count = [0]

        async def propose(who, **data):
            count[0] += 1
            await say(who, {"type": "PROPOSE_OVERRIDE", "client_action_id": f"o{count[0]}", **data})

        async def agree(who, **data):
            """Proposes and the other voters vote yes up to the threshold."""
            await propose(who, **data)
            voters = [n for n in tokens if n != who][: need - 1]
            for name in voters:
                await say(name, {"type": "VOTE_OVERRIDE", "proposal_id": proposals.get(name, "none"),
                                 "approve": True})

        async def settle():
            """The open request has another id after an override: asks for the view again."""
            for name in tokens:
                latest.pop(name, None)
            for name in tokens:
                await say(name, {"type": "GET_VIEW"})

        async def drop(who):
            """Cancels the proposal the probe left open (or errs, if there is none)."""
            await say(who, {"type": "CANCEL_OVERRIDE", "proposal_id": proposals.get(who, "none")})

        # Refused at the door.
        for data in [
            {"family": "bogus"},
            {"family": "patch"},
            {"family": "patch", "op": "bogus", "args": {}},
            {"family": "patch", "op": "skip_input", "args": {}},
            {"family": "unstick", "op": "set_gold", "args": {}},
            {"family": "patch", "op": "set_gold"},
            {"family": "patch", "op": "set_gold", "args": {"hero_id": first, "value": -1}},
            {"family": "patch", "op": "set_gold", "args": {"hero_id": 5, "value": "abc"}},
            {"family": "patch", "op": "set_level", "args": {"hero_id": first, "value": 9}},
            {"family": "patch", "op": "add_marker", "args": {"marker_type": "foo", "target_id": first}},
            {"family": "reveal_player"},
            {"family": "reveal_player", "args": {"hero_id": "hero_nobody"}},
        ]:
            await propose(first, **data)
        await propose("spectator", family="patch", op="set_gold", args={"hero_id": first, "value": 1})
        # Accepted by Pydantic and cancelled; rejected; cancelled by someone who did not propose.
        await propose(first, family="patch", op="move_entity", args={"entity_id": first, "hex": {"q": 1, "r": 1, "s": 1}})
        await drop(first)
        await propose(first, family="unstick", op="end_turn", args={})
        for name in [n for n in tokens if n != first][: len(tokens) - need + 1]:
            await say(name, {"type": "VOTE_OVERRIDE", "proposal_id": proposals.get(name, "none"), "approve": False})
        await propose(first, family="unstick", op="end_turn", args={})
        await drop(second)
        await drop(first)

        # Values.
        await agree(first, family="patch", op="set_gold", args={"hero_id": second, "value": "12"})
        await agree(first, family="patch", op="set_gold", args={"hero_id": "hero_nobody", "value": 3})
        await agree(first, family="patch", op="set_level", args={"hero_id": first, "value": 3})
        await agree(first, family="patch", op="set_wave_counter", args={"lane_id": "lane_1", "value": 3})
        await agree(first, family="patch", op="set_wave_counter", args={"lane_id": "lane_9", "value": 3})
        await agree(first, family="patch", op="set_tie_breaker_team", args={"team": "BLUE"})
        await agree(first, family="patch", op="set_life_counters", args={"team": "RED", "value": 4})
        await agree(first, family="patch", op="set_item", args={"hero_id": first, "stat": "ATTACK", "value": 2})
        await agree(first, family="patch", op="set_item", args={"hero_id": first, "stat": "ATTACK", "value": 0})
        # Board, marker and effect.
        await agree(first, family="patch", op="move_entity", args={"entity_id": second, "hex": corner[0]})
        await agree(first, family="patch", op="move_entity", args={"entity_id": first, "hex": corner[0]})
        await agree(first, family="patch", op="move_entity", args={"entity_id": first, "hex": {"q": 50, "r": 50, "s": -100}})
        await agree(first, family="patch", op="remove_entity", args={"entity_id": "minion_36"})
        await agree(first, family="patch", op="remove_entity", args={"entity_id": "minion_36"})
        await agree(first, family="patch", op="place_entity", args={"entity_id": "minion_36", "hex": corner[1]})
        await agree(first, family="patch", op="place_entity", args={"entity_id": "nothing", "hex": corner[2]})
        await agree(first, family="patch", op="add_marker",
                    args={"marker_type": "venom", "target_id": second, "value": 1, "source_id": first})
        await agree(first, family="patch", op="remove_marker", args={"marker_type": "venom"})
        effect = {"id": "eff_e_900", "source_id": first, "effect_type": "area_stat_modifier",
                  "scope": {"shape": "global", "affects": "all_units"}, "stat_type": "ATTACK", "stat_value": 2,
                  "duration": "THIS_ROUND", "created_at_turn": 1, "created_at_round": 1}
        await agree(first, family="patch", op="add_effect", args={"effect": effect})
        await agree(first, family="patch", op="add_effect", args={"effect": effect})
        await agree(first, family="patch", op="remove_effect", args={"effect_id": "eff_e_900"})
        # A card from the hand to the discard and back.
        view = latest[first]["view"]
        hand = own_hero(view, first)["hand"]
        if hand:
            card = hand[0]["id"]
            await agree(first, family="patch", op="move_card", args={"hero_id": first, "card_id": card, "zone": "discard"})
            await agree(first, family="patch", op="move_card", args={"hero_id": first, "card_id": card, "zone": "hand"})
        await agree(first, family="patch", op="swap_item_card", args={"hero_id": first, "color": "RED", "tier": "II"})
        await settle()

        # Unstick: with the request open each one redoes the request (new id) or is refused.
        await agree(first, family="unstick", op="skip_input", args={})
        await settle()
        await agree(first, family="unstick", op="abort_action", args={})
        await settle()
        await agree(first, family="unstick", op="force_actor", args={"hero_id": second})
        await agree(first, family="unstick", op="force_actor", args={"hero_id": "hero_nobody"})
        await agree(first, family="unstick", op="end_turn", args={})
        await settle()

        # Revealing the link: the token goes only to the players (the spectator watches the vote).
        for target in (second, first):
            await agree(first, family="reveal_player", args={"hero_id": target})
        print("overrides: links revealed (connection, hero, right token)", sorted(revealed))
        after = history("after/player", tokens[first])
        history("after/other player", tokens[second])
        history("after/spectator", spectator)
        print("overrides: decisions in the log after", after["total"])
        await settle()

    async def prejogo_scenario():
        print("== pre-game and planning (F11) ==")
        arien, rowenna, brogan, misa = "hero_arien", "hero_rowenna", "hero_brogan", "hero_misa"
        count = [0]

        async def tell(name, msg):
            count[0] += 1
            await say(name, {**msg, "client_action_id": f"p{count[0]}"})

        def place(name, **kw):
            return tell(name, {"type": "STARTING_POSITION", **kw})

        def starting(name):
            return latest[name]["view"]["starting_position"]

        def asked(name, i=0):
            return starting(name)["requests"][i]["id"]

        def card(name, i=0):
            return own_hero(latest[name]["view"], name)["hand"][i]["id"]

        def cheat(name, **kw):
            return tell(name, {"type": "CHEATS_GOLD", **kw})

        dest = starting(arien)["destinations"]
        # Moving the starting position: right, the same place, off the map, at the origin, coordinate that
        # does not add up, invalid `op`.
        await place(arien, op="move", destination=dest[0])
        await place(arien, op="move", destination=dest[0])
        await place(arien, op="move", destination={"q": 50, "r": 50, "s": -100})
        await place(arien, op="move", destination={"q": 1, "r": 1, "s": 1})
        await place(arien, op="move")
        await place(arien, op="move", destination=dest[-1])
        await place(arien, op="bogus")
        # Requesting the swap: without a target, with the enemy, with a hero that does not exist, with oneself.
        await place(arien, op="request_swap")
        await place(arien, op="request_swap", target=brogan)
        await place(arien, op="request_swap", target="hero_nobody")
        await place(arien, op="request_swap", target=arien)
        await place(arien, op="request_swap", target=rowenna)
        # Answering: without an id, an id that does not exist, the requester does not answer, refuse, cancel, accept.
        await place(rowenna, op="respond_swap")
        await place(rowenna, op="respond_swap", request_id="0" * 32, accept=True)
        await place(arien, op="respond_swap", request_id=asked(arien), accept=True)
        await place(rowenna, op="respond_swap", request_id=asked(rowenna), accept=False)
        await place(arien, op="request_swap", target=rowenna)
        await place(arien, op="cancel")
        await place(arien, op="request_swap", target=rowenna)
        await place(rowenna, op="respond_swap", request_id=asked(rowenna), accept=True)
        # A request vanishes when the one requested confirms the card; the late answer is refused.
        await place(rowenna, op="request_swap", target=arien)
        stale = asked(arien)
        await tell(rowenna, {"type": "COMMIT_CARD", "card_id": card(rowenna)})
        await place(arien, op="respond_swap", request_id=stale, accept=True)
        await place(rowenna, op="move", destination=starting(misa)["destinations"][0])
        # Blue: Misa changes tile and Brogan swaps with her.
        await place(misa, op="move", destination=starting(misa)["destinations"][-1])
        await place(brogan, op="request_swap", target=misa)
        await place(misa, op="respond_swap", request_id=asked(misa), accept=True)
        # Gold cheat: for oneself, for another, and the refusals.
        await cheat(arien, hero_id=arien, amount=5)
        await cheat(arien, hero_id=brogan, amount=3)
        await cheat(arien, hero_id="hero_nobody", amount=3)
        await cheat(arien, hero_id=arien, amount=0)
        await cheat(arien, hero_id=arien, amount=-2)
        await cheat(arien, amount=2)
        await cheat(brogan, hero_id=misa, amount=1)
        # Unconfirm and finish planning: refused before confirming, right afterwards.
        await tell(arien, {"type": "UNCOMMIT_CARD"})
        await tell(arien, {"type": "FINISH_PLANNING"})
        await tell(arien, {"type": "PASS_TURN"})
        await tell(arien, {"type": "COMMIT_CARD", "card_id": card(arien)})
        await tell(arien, {"type": "FINISH_PLANNING"})
        await tell(arien, {"type": "FINISH_PLANNING"})
        await place(arien, op="move", destination=dest[0])
        await tell(arien, {"type": "UNCOMMIT_CARD"})
        await tell(arien, {"type": "UNCOMMIT_CARD"})
        await tell(arien, {"type": "COMMIT_CARD", "card_id": card(arien, 1)})
        await tell(rowenna, {"type": "UNCOMMIT_CARD"})
        await tell(rowenna, {"type": "COMMIT_CARD", "card_id": card(rowenna, 2)})
        # What is left (the other two confirmations and the rest of the turn) belongs to the move loop.
        for name in tokens:
            latest.pop(name, None)
        for name in tokens:
            await say(name, {"type": "GET_VIEW"})

    async def relogio_scenario():
        print("== clock: ready and start (F6) ==")
        first, second, *_ = list(tokens)
        card = own_hero(latest[first]["view"], first)["hand"][0]["id"]
        print("clock on joining:", json.dumps(latest[first]["view"].get("clock", {}).get("status")))
        # Before everyone is ready the game waits: playing is refused.
        await say(first, {"type": "COMMIT_CARD", "card_id": card, "client_action_id": "r1"})
        await say(first, {"type": "SUBMIT_INPUT", "request_id": "x", "selection": 1, "client_action_id": "r2"})
        await say("spectator", {"type": "SET_READY", "ready": True})
        await say(first, {"type": "SET_READY", "client_action_id": "r3"})
        await say(first, {"type": "SET_READY", "ready": "sim", "client_action_id": "r4"})
        await say(first, {"type": "SET_READY", "ready": 1, "client_action_id": "r5"})
        await say(first, {"type": "SET_READY", "ready": True, "client_action_id": "r6"})
        await say(first, {"type": "SET_READY", "ready": True, "client_action_id": "r7"})
        await say(first, {"type": "SET_READY", "ready": False, "client_action_id": "r8"})
        await say(first, {"type": "SET_READY", "ready": True, "client_action_id": "r9"})
        await say(second, {"type": "SET_READY", "ready": True, "client_action_id": "r10"})
        # With the clock running, marking ready again is a warning with no effect.
        await say(second, {"type": "SET_READY", "ready": True, "client_action_id": "r11"})
        for name in tokens:
            latest.pop(name, None)
        for name in tokens:
            await say(name, {"type": "GET_VIEW"})

    async def pause_scenario():
        print("== clock: pause by consensus (F6) ==")
        first, second, *_ = list(tokens)
        await say(first, {"type": "PROPOSE_OVERRIDE", "family": "pause", "to": 1, "client_action_id": "q1"})
        await say(first, {"type": "PROPOSE_OVERRIDE", "family": "pause", "client_action_id": "q2"})
        await say(second, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[second], "approve": True})
        await asyncio.sleep(0.3)
        await quiet()
        # Paused: a new proposal and a move are refused; only marking ready brings it back.
        await say(first, {"type": "PROPOSE_OVERRIDE", "family": "pause", "client_action_id": "q3"})
        await say(second, {"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 0, "client_action_id": "q4"})
        await say(first, {"type": "ROLLBACK", "client_action_id": "q5"})
        await say(first, {"type": "SET_READY", "ready": True, "client_action_id": "q6"})
        await say(second, {"type": "SET_READY", "ready": True, "client_action_id": "q7"})
        for name in tokens:
            latest.pop(name, None)
        for name in tokens:
            await say(name, {"type": "GET_VIEW"})

    async def sala_scenario():
        print("== room: invalid input (F8) ==")
        arien = next(iter(tokens))
        # (label, who, messages): a new connection for each case; plain text goes as it came, what
        # is an object goes as JSON.
        same = [
            ("json-quebrado", arien, ["this is not json"]),
            ("vazio", arien, [""]),
            ("lixo-no-fim", arien, ['{"type":"GET_VIEW"} junk']),
            ("aninhado-fundo-aberto", arien, ["[" * 60000]),
            ("sem-tipo", arien, [{}]),
            ("tipo-numero", arien, [{"type": 5}]),
            ("tipo-nulo", arien, [{"type": None}]),
            ("tipo-booleano", arien, [{"type": True}]),
            ("tipo-minusculo", arien, [{"type": "get_view"}]),
            ("get-view-extras", arien, [{"type": "GET_VIEW", "client_action_id": "s1", "lixo": [1, 2]}]),
            ("client-action-id-torto", arien, [{"type": "GET_VIEW", "client_action_id": "with space"}]),
            ("commit-sem-carta", arien, [{"type": "COMMIT_CARD"}]),
            ("commit-carta-nula", arien, [{"type": "COMMIT_CARD", "card_id": None}]),
            ("commit-carta-lista", arien, [{"type": "COMMIT_CARD", "card_id": ["x"]}]),
            ("commit-carta-que-nao-existe", arien, [{"type": "COMMIT_CARD", "card_id": "does_not_exist"}]),
            ("submit-sem-pedido", arien, [{"type": "SUBMIT_INPUT"}]),
            ("submit-pedido-numero", arien, [{"type": "SUBMIT_INPUT", "request_id": 5}]),
            ("submit-pedido-velho", arien, [{"type": "SUBMIT_INPUT", "request_id": "old", "selection": 1}]),
            ("uncommit", arien, [{"type": "UNCOMMIT_CARD"}]),
            ("pass-turn", arien, [{"type": "PASS_TURN"}]),
            ("finish-planning", arien, [{"type": "FINISH_PLANNING"}]),
            ("cheats-sem-campos", arien, [{"type": "CHEATS_GOLD"}]),
            ("starting-position-vazio", arien, [{"type": "STARTING_POSITION"}]),
            ("ping-sem-alvo", arien, [{"type": "PING"}]),
            ("ping-alvo-nao-objeto", arien, [{"type": "PING", "target": 5}]),
            ("ping-tipo-ruim", arien, [{"type": "PING", "target": {"kind": "X"}}]),
            ("ping-hex-ruim", arien, [{"type": "PING", "target": {"kind": "HEX", "hex": {"q": "a"}}}]),
            ("ping-carta-ruim", arien, [{"type": "PING", "target": {"kind": "CARD"}}]),
            # Card targets (batch B, item 12): each zone, the crooked indexes and the crooked heroes.
            # The card exists or not depending on the game's state when the room opens, and the two have
            # to say the same.
            *[
                (f"ping-{label}", arien, [{"type": "PING", "target": target}])
                for label, target in ping_cases(arien, next(h for h in tokens if h != arien))
            ],
            ("pointer-x-texto", arien, [{"type": "POINTER", "x": "1", "z": 2}]),
            ("pointer-fora-da-mesa", arien, [{"type": "POINTER", "x": 1000, "z": 0}]),
            ("pointer-sem-nada", arien, [{"type": "POINTER"}]),
            ("pointer-zona-ruim", arien, [{"type": "POINTER", "target_hero_id": "hero_arien", "zone": "nao"}]),
            ("propose-sem-familia", arien, [{"type": "PROPOSE_OVERRIDE"}]),
            ("propose-familia-ruim", arien, [{"type": "PROPOSE_OVERRIDE", "family": "nao", "to": 0}]),
            ("propose-alvo-texto", arien, [{"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": "a"}]),
            ("vote-sem-proposta", arien, [{"type": "VOTE_OVERRIDE", "proposal_id": "x", "approve": True}]),
            ("cancel-sem-proposta", arien, [{"type": "CANCEL_OVERRIDE"}]),
            ("rollback-sem-pedido", arien, [{"type": "ROLLBACK"}]),
            ("duas-mensagens-tortas", arien, ["{", "[", {"type": "GET_VIEW"}]),
            ("espectador-json-quebrado", "spectator", ["this is not json"]),
            ("espectador-get-view", "spectator", [{"type": "GET_VIEW"}]),
            ("espectador-get-view-id", "spectator", [{"type": "GET_VIEW", "client_action_id": "e1"}]),
            ("espectador-sem-tipo", "spectator", [{}]),
            ("espectador-comita", "spectator", [{"type": "COMMIT_CARD", "card_id": "x"}]),
            ("espectador-ping", "spectator", [{"type": "PING"}]),
            ("espectador-pointer", "spectator", [{"type": "POINTER", "x": 1, "z": 1}]),
            ("espectador-propoe", "spectator", [{"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 0}]),
            ("espectador-tipo-numero", "spectator", [{"type": 5}]),
        ]
        # Where Rust answers differently from Python on purpose (section 7 of the design).
        differ = [
            ("dif-nao-objeto-lista", arien, ["[1,2]"]),
            ("dif-nao-objeto-nulo", arien, ["null"]),
            ("dif-nao-objeto-numero", arien, ["5"]),
            ("dif-nao-objeto-texto", arien, ['"oi"']),
            ("dif-espectador-nao-objeto", "spectator", ["[1,2]"]),
            # `type` that cannot be put in a set: Python blows up on the `in` and brings the connection down.
            ("dif-tipo-lista", arien, [{"type": ["a"]}]),
            ("dif-tipo-objeto", arien, [{"type": {"a": 1}}]),
            ("dif-nan", arien, ['{"type":"GET_VIEW","x":NaN}']),
            # Deeper than `serde_json`'s recursion limit (128): Python accepts it.
            ("dif-aninhado-fechado", arien, ['{"type":"GET_VIEW","x":' + "[" * 200 + "]" * 200 + "}"]),
            ("dif-binario", arien, [b'{"type":"GET_VIEW"}']),
        ]
        index = 0
        for label, who, messages in [*same, *differ]:
            index += 1
            name = f"sala-{label}"
            token = spectator if who == "spectator" else tokens[who]
            ws = await connect(f"{WS}/games/{game_id}/ws?token={token}", max_size=None)
            task = asyncio.create_task(reader(name, ws))
            await asyncio.sleep(0.2)
            await quiet()
            for m in messages:
                last_rx[0] = time.monotonic()
                if isinstance(m, bytes):
                    frames.append({"t": time.time(), "dir": "send", "conn": name, "raw": m.decode()})
                    await ws.send(m)
                elif isinstance(m, str):
                    frames.append({"t": time.time(), "dir": "send", "conn": name, "raw": m[:80]})
                    await ws.send(m)
                else:
                    await send(name, ws, m)
                await quiet()
                await asyncio.sleep(0.1)
            # Python brings the connection down in some cases: the `reader` has already recorded the closing.
            try:
                await ws.close()
            except Exception:  # noqa: BLE001
                pass
            await asyncio.gather(task, return_exceptions=True)
            print(f"case {index}: {label}")

    async def torta_scenario():
        print("== malformed answer to an open request (final sweep) ==")
        # Python accepts the malformed answer and asks again (new id, `STATE_UPDATE` to everyone); Rust refuses it
        # and leaves the state as it was. So that the other connections do not see that difference as extra frames, the
        # game's connections close beforehand and only the `torta-*` ones (one per case) stay, the last ones of the session.
        for ws_main in conns.values():
            await ws_main.close()
        await asyncio.sleep(0.3)
        who = req = None
        for hero_id in tokens:
            name = f"torta-vista-{hero_id}"
            ws = await connect(f"{WS}/games/{game_id}/ws?token={tokens[hero_id]}", max_size=None)
            task = asyncio.create_task(reader(name, ws))
            await asyncio.sleep(0.2)
            await quiet()
            seen = (latest.get(name) or {}).get("input_request")
            await ws.close()
            await asyncio.gather(task, return_exceptions=True)
            if seen and (not TORTA_TIPOS or seen["type"] in TORTA_TIPOS):
                who, req = hero_id, seen
                break
        if who is None:
            print("malformed: no open request")
            return
        rid = req["request_id"]
        print("malformed: request", req["type"], "of", who)
        # Each case is (label, function that builds the message with the current `request_id`): after a malformed
        # answer Python has a new id and Rust the same; each new connection receives the current view, and the
        # case's id comes from it.
        sel = [(f"sel-{label}", (lambda r, v=value: {"type": "SUBMIT_INPUT", "request_id": r, "selection": v}))
               for label, value in selecoes(req)]
        quebra = [(f"dif-{n[len('sel-'):]}", b) for n, b in sel if n[len("sel-"):] in QUEBRA_O_PYTHON]
        sel = [c for c in sel if c[0][len("sel-"):] not in QUEBRA_O_PYTHON]
        cases = [c for c in sel if not pode_andar(c[0][len("sel-"):])]
        cases += [(f"corpo-{label}", (lambda r, l=label: dict(corpos(req, r))[l]))
                  for label, _ in corpos(req, rid)]
        # Above Rust's message cap (64 KiB): Python processes it, Rust closes with 1009.
        cases.append(("dif-gigante", lambda r: {"type": "SUBMIT_INPUT", "request_id": r, "selection": "x" * 200_000}))
        # The ones that can be a valid answer (and walk the game) go last.
        cases += [c for c in sel if pode_andar(c[0][len("sel-"):])]
        cases += quebra  # last: Python no longer answers anything after them
        for label, build in cases:
            name = f"torta-{label}"
            ws = await connect(f"{WS}/games/{game_id}/ws?token={tokens[who]}", max_size=None)
            task = asyncio.create_task(reader(name, ws))
            await asyncio.sleep(0.2)
            await quiet()
            now = (latest.get(name) or {}).get("input_request")
            msg = build(now["request_id"] if now else rid)
            last_rx[0] = time.monotonic()
            await send(name, ws, msg)
            await quiet()
            try:
                # The view afterwards: the state from before (Rust) or the new question's (Python).
                last_rx[0] = time.monotonic()
                await send(name, ws, {"type": "GET_VIEW"})
                await quiet()
                await ws.close()
            except Exception:  # noqa: BLE001
                pass  # the server closed beforehand (the `dif-*` connection)
            await asyncio.gather(task, return_exceptions=True)
            print("malformed case:", label)

    conns = {}
    tasks = []
    extra_spectators = ["spectator2", "spectator3"] if SALA else []
    for name, token in [*tokens.items(), ("spectator", spectator), *[(n, spectator) for n in extra_spectators]]:
        ws = await connect(f"{WS}/games/{game_id}/ws?token={token}", max_size=None)
        conns[name] = ws
        print("connected", name, "extensions:", [type(e).__name__ for e in ws.protocol.extensions])
        tasks.append(asyncio.create_task(reader(name, ws)))
    await asyncio.sleep(0.3)
    await quiet()
    if PREJOGO:
        await prejogo_scenario()
    if RELOGIO:
        await relogio_scenario()

    decisions = 0
    n = 0
    rollbacks = 0
    next_rollback = ROLLBACK_EVERY
    other_choice = set()  # whoever just undid chooses something else
    refused_ids = set()  # with --varia: requests on which I already tried a ROLLBACK without `can_rollback`
    rewound = False
    overridden = False
    emptied = False
    paused = expired = False
    def open_request():
        seen = [(latest.get(h) or {}).get("input_request") for h in tokens]
        return any(r and (not TORTA_TIPOS or r["type"] in TORTA_TIPOS) for r in seen)

    # With `--torta` the probe only stops when there is an open request to attack with malformed answers.
    while decisions < MAX_DECISIONS or (TORTA and not open_request() and decisions < MAX_DECISIONS + 400):
        if RELOGIO and decisions >= 4 and not paused:
            paused = True
            await pause_scenario()
        if RELOGIO and decisions >= 8 and not expired:
            # Whoever decides a `CHOOSE_ACTION` with `HOLD` lets the deadline expire: the automatic decision
            # (HOLD) does not depend on a draw, and the two probes wait the same time.
            for hero_id in tokens:
                req = (latest.get(hero_id) or {}).get("input_request")
                if req and req["type"] == "CHOOSE_ACTION" and any(o["id"].upper() == "HOLD" for o in req["options"]):
                    expired = True
                    print(f"clock: {hero_id} lets the deadline expire ({req['type']})")
                    await asyncio.sleep(EXPIRE_WAIT)
                    await quiet()
                    for name in tokens:
                        latest.pop(name, None)
                    for name in tokens:
                        await say(name, {"type": "GET_VIEW"})
                    break
        if REWIND_AT and decisions >= REWIND_AT and not rewound:
            rewound = True
            await rewind_scenario()
        if PASSA and not emptied:
            emptied = True
            await empty_hand_scenario()
        if OVERRIDES_AT and decisions >= OVERRIDES_AT and not overridden:
            overridden = True
            await overrides_scenario()
        if SALA and decisions >= 5 and "spectator3" in conns:
            # A spectator leaves in the middle of the game; another enters right after and sees the state of then.
            await conns.pop("spectator3").close()
            await asyncio.sleep(0.3)
            ws = await connect(f"{WS}/games/{game_id}/ws?token={spectator}", max_size=None)
            conns["spectator4"] = ws
            tasks.append(asyncio.create_task(reader("spectator4", ws)))
            await asyncio.sleep(0.3)
            await quiet()
        acted = False
        for hero_id in tokens:
            st = latest.get(hero_id)
            if st is None or st.get("winner"):
                continue
            req = st.get("input_request")
            view = st["view"]
            n += 1
            undo = False
            refusal = False  # a ROLLBACK that has to be refused: only an `ERROR` arrives, the state stays
            if req is not None and ROLLBACK_EVERY and decisions >= next_rollback and req.get("can_rollback"):
                msg = {"type": "ROLLBACK", "client_action_id": f"a{n}"}
                undo = True
                rollbacks += 1
                next_rollback = decisions + ROLLBACK_EVERY
                other_choice.add(hero_id)
            elif VARIA and req is not None and not req.get("can_rollback") and req["request_id"] not in refused_ids:
                msg = {"type": "ROLLBACK", "client_action_id": f"a{n}"}
                undo = refusal = True
                refused_ids.add(req["request_id"])
            elif req is not None:
                i = -1 if hero_id in other_choice else (decisions * 5 + 3 if VARIA else 0)
                msg = {"type": "SUBMIT_INPUT", "request_id": req["request_id"],
                       "selection": pick(req, hero_id, i), "client_action_id": f"a{n}"}
                other_choice.discard(hero_id)
            elif view["phase"] == "PLANNING":
                me = own_hero(view, hero_id)
                if PASSA and not me["hand"] and me["current_turn_card"] is None and hero_id == next(iter(tokens)):
                    msg = {"type": "PASS_TURN", "client_action_id": f"a{n}"}
                elif me["current_turn_card"] is not None or not me["hand"]:
                    continue
                else:
                    msg = {"type": "COMMIT_CARD", "card_id": me["hand"][0]["id"], "client_action_id": f"a{n}"}
            else:
                continue
            if not refusal:
                latest.pop(hero_id, None)
            last_rx[0] = time.monotonic()
            await send(hero_id, conns[hero_id], msg)
            await quiet()
            decisions += 0 if undo else 1
            acted = True
            break
        if not acted:
            break
    print("decisions played:", decisions)
    print("undos requested:", rollbacks)
    if RELOGIO and not REWIND_AT:
        # The edge cases below take a few seconds: with the clock running, an automatic
        # decision would land in the middle of them, at different times on the two servers. Frozen, no.
        # (With `--rewind-em` Python has already lost the clock: see `docs/defeitos-do-python.md`.)
        print("== clock: pause before the edge cases (F6) ==")
        first, second, *_ = list(tokens)
        await say(first, {"type": "PROPOSE_OVERRIDE", "family": "pause", "client_action_id": "z1"})
        await say(second, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[second], "approve": True})

    # Protocol edge cases, recorded in the same session.
    first = next(iter(tokens))
    for msg in [
        {"type": "GET_VIEW"},
        {"type": "DOES_NOT_EXIST"},
        {"type": "SUBMIT_INPUT", "request_id": "old", "selection": "CONFIRM"},
        {"type": "ROLLBACK"},
        {"type": "PING", "target": {"kind": "HEX", "hex": {"q": 0, "r": 0, "s": 0}}},
        {"type": "POINTER", "x": 1.5, "z": -2},
    ]:
        await send(first, conns[first], msg)
        await asyncio.sleep(0.2)
    await conns[first].send("this is not json")
    frames.append({"t": time.time(), "dir": "send", "conn": first, "raw": "this is not json"})
    await asyncio.sleep(0.2)
    await send("spectator", conns["spectator"], {"type": "PASS_TURN"})
    await asyncio.sleep(0.2)

    print("== socket replacement (4002) ==")
    ws2 = await connect(f"{WS}/games/{game_id}/ws?token={tokens[first]}", max_size=None)
    await asyncio.sleep(0.5)
    closes = [f for f in frames if f["dir"] == "close"]
    print("closes seen:", closes)
    await ws2.close()

    if SALA:
        await sala_scenario()
    if TORTA:
        await torta_scenario()

    for ws in conns.values():
        await ws.close()
    for t in tasks:
        t.cancel()

    with open(OUT, "w") as f:
        for fr in frames:
            f.write(json.dumps(fr, separators=(",", ":"), ensure_ascii=False) + "\n")

    print("== sizes ==")
    by = {}
    for fr in frames:
        if fr["dir"] != "recv":
            continue
        raw = json.dumps(fr["msg"], separators=(",", ":"), ensure_ascii=False).encode()
        key = (fr["conn"] if fr["conn"] == "spectator" else "player", fr["msg"]["type"])
        c = zlib.compressobj(6, zlib.DEFLATED, -15)
        deflated = len(c.compress(raw) + c.flush(zlib.Z_SYNC_FLUSH))
        by.setdefault(key, []).append((fr["bytes"], deflated))
    for key, sizes in sorted(by.items()):
        raws = sorted(s[0] for s in sizes)
        defl = sorted(s[1] for s in sizes)
        print(key, "n", len(sizes), "bytes median", raws[len(raws) // 2], "max", raws[-1],
              "| deflate (isolated message) median", defl[len(defl) // 2], "max", defl[-1])
    types = {}
    # The `torta-*` connections (`--torta`) are checked one by one by the comparator (`check_torta`), outside the sums.
    for fr in frames:
        if fr["dir"] == "recv" and not fr["conn"].startswith("torta-"):
            types[fr["msg"]["type"]] = types.get(fr["msg"]["type"], 0) + 1
    print("types received:", types)
    # The `sala-dif-*` connections are the input ones that Rust answers differently on purpose: the
    # comparator checks them separately.
    errors = [fr["msg"] for fr in frames
              if fr["dir"] == "recv" and fr["msg"]["type"] == "ERROR" and not fr["conn"].startswith(("sala-dif-", "torta-"))]
    print("errors:", errors)


asyncio.run(main())
