"""Plays **whole** games (from the first planning to `GAME_OVER`) through a server and records, per
connection, each frame sent and received (F14, `docs/pesquisa/servidor-rust.md`, section 8).

Serves the reference Python server (`fecho_subir_python.py`) and Rust: the same probe, with the
same seed, has to give the same messages on each connection (`fecho_comparar.py` compares). The
choice of each decision is a pure function of the move number (`mix`), so the two servers
receive the same sequence if they play the same game. Unlike `gravar_sessao.py`, which waits for a
silence after each message, here each step waits for **the messages that have to arrive** (the
`ACTION_RESULT` and the author's `STATE_UPDATE` and a `STATE_UPDATE` on each other connection), so a
game of thousands of decisions does not depend on the server's speed; only the rewind vote and the
`PING` wait for a silence.

Usage (the reference's Python has `websockets`):
  $REF/.venv/bin/python tools/servidor/fecho_partida.py <port> <output folder>
      --jogo 'label|map|Hero,Hero|Hero,Hero|LONG|options' [--jogo ...] [--em-serie]

`opcoes` (`key=value;key=value`, all optional):
  rollback=N   every N decisions, at the first request that offers `can_rollback`, sends `ROLLBACK`
               and, at that player's next answer, chooses the **last** option (the real use);
  recusa=N     every N decisions, in a request **without** `can_rollback`, sends a `ROLLBACK` that has to
               be refused (only the author receives `ERROR`);
  uncommit=N   every N card confirmations, unconfirms (`UNCOMMIT_CARD`) and confirms another;
  rewind=N     after N decisions, the rewind by vote (history, refused proposals, one
               rejected, one cancelled, one approved that takes the game back 3 decisions);
  reconecta=N  after N decisions the first player opens another socket with the same token (the old one
               closes with 4002) and goes on playing through it;
  ping=N       after N decisions, in planning, a `PING` and a `POINTER` (they wait for the silence);
  esp=K        K more spectators than usual (one of them leaves and another comes in the middle);
  sal=S        the choice's seed (changes the moves, not the game);
  max=N        stops after N decisions (default 100,000).

Output in <folder>/<label>/: `<connection>.jsonl.gz` (one frame per line: `{"t","dir","conn","sig",
"bytes","msg"}`, the format of `gravar_sessao.py` plus `sig`), `sonda.txt` (what is compared as text)
and `jogo.json` (ids, tokens, numbers). Exit code 0 if all the games finished.
"""

import argparse
import asyncio
import gzip
import json
import os
import time
import urllib.error
import urllib.request

from websockets.asyncio.client import connect
from websockets.exceptions import ConnectionClosed

STEP_TIMEOUT = 180.0  # a step that does not reach the end in 3 min is a stalled game
SETTLE = 0.004  # a margin after the last expected frame, for one more frame to show up


def mix(n, salt):
    """A 32-bit integer that only depends on `n` and `salt` (the choice of moves)."""
    x = (n * 2654435761 + salt * 40503 + 12345) & 0xFFFFFFFF
    x ^= x >> 15
    x = (x * 2246822519) & 0xFFFFFFFF
    x ^= x >> 13
    x = (x * 3266489917) & 0xFFFFFFFF
    return x ^ (x >> 16)


def pick(req, hero_id, i):
    """The option `i` of the request (modulo the number of options: -1 is the last)."""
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


def signature(frame_dir, msg=None, code=None):
    """The same signature as `comparar_sessoes.signature`: direction, type and, in the answer, the result."""
    if frame_dir == "close":
        return f"close:{code}"
    extra = f":{msg['result_type']}" if msg.get("type") == "ACTION_RESULT" else ""
    return f"{frame_dir}:{msg.get('type')}{extra}"


class Stall(Exception):
    pass


class Conn:
    """A connection: the socket, the frames file and what the `reader` saw."""

    def __init__(self, name, path):
        self.name = name
        self.ws = None
        self.file = gzip.open(path, "wt", compresslevel=1, encoding="utf-8")
        self.su = 0  # `STATE_UPDATE`s received
        self.err = 0  # `ERROR`s received
        self.last_error = None
        self.cid_su = None  # the `client_action_id` of the last `STATE_UPDATE` with it
        self.latest = None
        self.proposal = None
        self.closed = None
        self.frames = 0
        self.task = None

    def write(self, direction, sig, raw, **extra):
        head = {"t": round(time.time(), 3), "dir": direction, "conn": self.name, "sig": sig, **extra}
        line = json.dumps(head, separators=(",", ":"), ensure_ascii=False)
        if raw is not None:
            line = line[:-1] + ',"msg":' + raw + "}"
        self.file.write(line + "\n")
        self.frames += 1


def parse_spec(text):
    parts = text.split("|")
    if len(parts) not in (5, 6):
        raise SystemExit(f"--jogo '{text}': expected label|map|reds|blues|type[|options]")
    label, map_name, red, blue, game_type = parts[:5]
    opts = {}
    if len(parts) == 6 and parts[5]:
        for item in parts[5].split(";"):
            key, value = item.split("=")
            opts[key] = int(value)
    return {"label": label, "map": map_name, "red": red.split(","), "blue": blue.split(","),
            "type": game_type, "opts": opts}


class Jogo:
    def __init__(self, spec, base, ws_base, folder):
        self.spec, self.base, self.ws_base, self.folder = spec, base, ws_base, folder
        self.opts = spec["opts"]
        self.salt = self.opts.get("sal", 1)
        self.out = []  # lines of `sonda.txt`
        self.all = []  # every open connection (to close and count)
        self.heroes = {}  # hero -> the connection that plays for it now
        self.spectators = []
        self.n = 0  # move messages sent (counts the undo and the refusals)
        self.decisions = 0
        self.rollbacks = self.refusals = self.uncommits = self.rewinds = self.reconnects = 0
        self.resolved = 0
        self.rx = {}  # message type -> how many arrived, on all connections
        self.last_rx = time.monotonic()
        self.changed = asyncio.Event()
        self.history_lines = []

    def say(self, text):
        self.out.append(text)

    # ---- REST -----------------------------------------------------------------------------

    def http(self, method, path, body=None, headers=None):
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(self.base + path, data=data, method=method)
        if data is not None:
            req.add_header("Content-Type", "application/json")
        for k, v in (headers or {}).items():
            req.add_header(k, v)
        try:
            with urllib.request.urlopen(req) as res:
                return res.status, res.read().decode()
        except urllib.error.HTTPError as e:
            return e.code, e.read().decode()

    def history(self, label, token):
        status, text = self.http("GET", f"/games/{self.game_id}/overrides/history",
                                 headers={"Authorization": f"Bearer {token}"})
        body = json.loads(text)
        self.say(f"history {label} -> {status} {json.dumps(body, separators=(',', ':'), ensure_ascii=False)}")
        return body

    # ---- connections ---------------------------------------------------------------------------

    async def open(self, name, token):
        conn = Conn(name, os.path.join(self.folder, f"{name}.jsonl.gz"))
        conn.ws = await connect(f"{self.ws_base}/games/{self.game_id}/ws?token={token}", max_size=None)
        self.say(f"connected {name} extensions: {[type(e).__name__ for e in conn.ws.protocol.extensions]}")
        conn.task = asyncio.create_task(self.reader(conn))
        self.all.append(conn)
        return conn

    async def reader(self, c):
        try:
            async for raw in c.ws:
                msg = json.loads(raw)
                kind = msg.get("type")
                c.write("recv", signature("recv", msg), raw, bytes=len(raw))
                self.rx[kind] = self.rx.get(kind, 0) + 1
                if kind in ("OVERRIDE_UPDATED", "OVERRIDE_RESOLVED"):
                    self.rx["OVERRIDE_ANY"] = self.rx.get("OVERRIDE_ANY", 0) + 1
                if kind == "STATE_UPDATE":
                    c.su += 1
                    c.latest = msg
                    if msg.get("client_action_id") is not None:
                        c.cid_su = msg["client_action_id"]
                elif kind == "ERROR":
                    c.err += 1
                    c.last_error = msg.get("detail")
                elif kind == "OVERRIDE_PROPOSED":
                    c.proposal = msg["proposal_id"]
                elif kind == "OVERRIDE_RESOLVED":
                    self.resolved += 1
                self.last_rx = time.monotonic()
                self.changed.set()
            # The loop ends without error when the client is the one closing (1000): it is not a server frame.
            c.closed = c.ws.close_code or 1000
            self.changed.set()
        except ConnectionClosed as e:
            code = e.rcvd.code if e.rcvd else None
            c.closed = code
            c.write("close", signature("close", code=code), None, code=code, reason=e.rcvd.reason if e.rcvd else None)
            self.changed.set()

    def live(self):
        return [c for c in self.all if c.closed is None]

    async def send(self, c, msg):
        c.write("send", signature("send", msg), json.dumps(msg, ensure_ascii=False))
        await c.ws.send(json.dumps(msg))

    async def wait_for(self, pred, what):
        deadline = time.monotonic() + STEP_TIMEOUT
        while True:
            self.changed.clear()
            if pred():
                return
            left = deadline - time.monotonic()
            if left <= 0:
                raise Stall(what)
            try:
                await asyncio.wait_for(self.changed.wait(), left)
            except TimeoutError:
                raise Stall(what) from None

    async def quiet(self, seconds):
        while time.monotonic() - self.last_rx < seconds:
            await asyncio.sleep(0.02)

    async def act(self, c, msg):
        """Sends a move and waits for what the server has to answer; returns `True` if refused."""
        self.n += 1
        msg = {**msg, "client_action_id": f"a{self.n}"}
        cid = msg["client_action_id"]
        base = {x.name: x.su for x in self.live()}
        err0 = c.err
        await self.send(c, msg)
        others = [x for x in self.live() if x is not c]

        def done():
            if c.err > err0:
                return True
            return c.cid_su == cid and all(x.su > base.get(x.name, 0) for x in others)

        await self.wait_for(done, f"{self.spec['label']}: {msg['type']} #{self.n} of {c.name}")
        await asyncio.sleep(SETTLE)
        return c.err > err0

    async def say_quiet(self, c, msg, seconds=0.8):
        """A vote or notice message: the answer is checked by silence."""
        self.last_rx = time.monotonic()
        await self.send(c, msg)
        await self.quiet(seconds)

    async def say_until(self, c, msg, what, pred):
        """Sends `msg` and waits for what the server has to answer (`pred(delta)`, with the count of each
        message type that arrived since the send), instead of a silence that a slow server or a busy client
        overrun: without this the `recv` of a message that the previous send caused can be recorded
        after the next `send` (seen in F14, a Python `OVERRIDE_RESOLVED`)."""
        base = dict(self.rx)
        await self.send(c, msg)
        await self.wait_for(lambda: pred({k: v - base.get(k, 0) for k, v in self.rx.items()}), what)
        self.last_rx = time.monotonic()
        await self.quiet(0.15)

    async def refresh(self):
        """Asks for each player's view again (after a rewind the requests have a new id)."""
        for c in self.heroes.values():
            c.latest = None
        for c in self.heroes.values():
            before = c.su
            await self.send(c, {"type": "GET_VIEW"})
            await self.wait_for(lambda c=c, before=before: c.su > before, "GET_VIEW")

    # ---- scenarios ---------------------------------------------------------------------------

    async def rewind_scenario(self):
        self.rewinds += 1
        self.say("== rewind by vote ==")
        names = list(self.heroes)
        first, second, *rest = names
        tok = self.tokens
        spectator = self.spectator_token
        before = self.history(f"{self.rewinds}/before/player", tok[first])
        self.history(f"{self.rewinds}/before/other player", tok[second])
        self.history(f"{self.rewinds}/before/spectator", spectator)
        total = before["total"]
        target = max(0, total - 3)
        self.say(f"rewind: decisions in the log {total} target {target}")
        conn = self.heroes
        propose = lambda to: {"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": to}  # noqa: E731
        vote = lambda c, ok: {"type": "VOTE_OVERRIDE", "proposal_id": c.proposal, "approve": ok}  # noqa: E731
        n = len(self.live())
        got = lambda d, k: d.get(k, 0)  # noqa: E731
        await self.say_until(conn[first], propose(total + 1000), "refusal of rewind outside the log", lambda d: got(d, "ERROR") >= 1)
        await self.say_until(self.spectators[0], propose(target), "spectator refusal", lambda d: got(d, "ERROR") >= 1)
        # Rejected: against, with the votes missing for the rejection threshold.
        await self.say_until(conn[first], propose(target), "proposal", lambda d: got(d, "OVERRIDE_PROPOSED") >= n)
        for name in [second, *rest[:1]]:
            await self.say_until(conn[name], vote(conn[name], False), "vote against", lambda d: got(d, "OVERRIDE_ANY") >= n)
        # Cancelled by whoever proposed; cancelling again and voting on the one already closed give errors. (With few
        # players the rejection already closed the first one: the new proposal opens; with many, the first stays
        # open and the new one is refused.)
        await self.say_until(conn[first], propose(target), "second proposal",
                             lambda d: got(d, "OVERRIDE_PROPOSED") >= n or got(d, "ERROR") >= 1)
        stale = conn[second].proposal
        await self.say_until(conn[first], {"type": "CANCEL_OVERRIDE", "proposal_id": stale}, "cancellation",
                             lambda d: got(d, "OVERRIDE_RESOLVED") >= n)
        await self.say_until(conn[second], {"type": "CANCEL_OVERRIDE", "proposal_id": stale}, "cancel again",
                             lambda d: got(d, "ERROR") >= 1)
        await self.say_until(conn[second], {"type": "VOTE_OVERRIDE", "proposal_id": stale, "approve": True},
                             "vote on the closed one", lambda d: got(d, "ERROR") >= 1)
        # Approved: the other proposes, whoever did not propose does not cancel, and the votes in favor go up to the threshold.
        await self.say_until(conn[second], propose(target), "the other's proposal", lambda d: got(d, "OVERRIDE_PROPOSED") >= n)
        await self.say_until(conn[first], {"type": "CANCEL_OVERRIDE", "proposal_id": conn[first].proposal},
                             "cancellation by someone who did not propose", lambda d: got(d, "ERROR") >= 1)
        seen = self.resolved
        await self.say_until(conn[first], vote(conn[first], True), "vote in favor", lambda d: got(d, "OVERRIDE_ANY") >= n)
        for name in rest[: len(names) // 2 + 1 - 2]:
            await self.say_until(conn[name], vote(conn[name], True), "vote in favor", lambda d: got(d, "OVERRIDE_ANY") >= n)
        # Python redoes the game in a separate process: wait for the result to reach all the connections.
        await self.wait_for(lambda: self.resolved >= seen + len(self.live()), "rewind approved")
        await self.quiet(0.5)
        await self.say_until(conn[second], vote(conn[second], True), "vote on the closed proposal", lambda d: got(d, "ERROR") >= 1)
        after = self.history(f"{self.rewinds}/after/player", tok[first])
        self.history(f"{self.rewinds}/after/other player", tok[second])
        self.history(f"{self.rewinds}/after/spectator", spectator)
        self.say(f"rewind: decisions in the log after {after['total']}")
        await self.refresh()

    async def reconnect_scenario(self):
        """The first player opens another socket with the same token: the old one closes with 4002."""
        self.reconnects += 1
        first = next(iter(self.heroes))
        old = self.heroes[first]
        new = await self.open(f"{first}#{self.reconnects + 1}", self.tokens[first])
        await self.wait_for(lambda: new.su >= 1 and old.closed is not None, "reconnection")
        self.heroes[first] = new
        self.say(f"reconnection: {first} closed with {old.closed}")
        await self.quiet(0.2)

    async def ping_scenario(self):
        first, second, *_ = list(self.heroes)
        self.say("== PING e POINTER ==")
        # The PING goes to all the live connections (the author's too); the POINTER, to all but the author's.
        # Waits for each one to arrive instead of a silence: on a busy Python the PING arrived after the send
        # of the next POINTER (seen in F14).
        n = len(self.live())
        await self.say_until(self.heroes[first], {"type": "PING", "target": {"kind": "HEX", "hex": {"q": 0, "r": 0, "s": 0}}},
                             "PING to all", lambda d: d.get("PING", 0) >= n)
        await self.say_until(self.heroes[second], {"type": "POINTER", "x": 1.5, "z": -2},
                             "POINTER on the others", lambda d: d.get("POINTER", 0) >= n - 1)

    async def spectator_swap(self):
        """A spectator leaves in the middle of the game and another comes in and sees the state of that moment."""
        gone = self.spectators.pop()
        await gone.ws.close()
        await self.wait_for(lambda: gone.closed is not None, "spectator leaving")
        new = await self.open(f"espectador{len(self.all)}", self.spectator_token)
        await self.wait_for(lambda: new.su >= 1, "spectator joining")
        self.spectators.append(new)
        await self.quiet(0.2)

    # ---- the game --------------------------------------------------------------------------

    async def run(self):
        spec = self.spec
        os.makedirs(self.folder, exist_ok=True)
        status, text = await asyncio.to_thread(
            self.http, "POST", "/games",
            {"map_name": spec["map"], "red_heroes": spec["red"], "blue_heroes": spec["blue"],
             "game_type": spec["type"], "time_control": None, "player_names": {}})
        self.say(f"POST /games -> {status}")
        if status != 201:
            self.say(text)
            raise Stall(f"{spec['label']}: creation refused ({status}) {text[:200]}")
        created = json.loads(text)
        self.game_id = created["game_id"]
        self.tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
        self.spectator_token = created["spectator_token"]

        for hero, token in self.tokens.items():
            self.heroes[hero] = await self.open(hero, token)
        self.spectators.append(await self.open("spectator", self.spectator_token))
        for k in range(self.opts.get("esp", 0)):
            self.spectators.append(await self.open(f"espectador{k + 2}", self.spectator_token))
        await self.wait_for(lambda: all(c.su >= 1 for c in self.all), "first view")
        await self.quiet(0.3)

        started = time.monotonic()
        try:
            await self.play()
        finally:
            elapsed = time.monotonic() - started
            await self.finish(elapsed)

    def over(self):
        return all(c.latest and (c.latest.get("winner") or c.latest["view"]["phase"] == "GAME_OVER")
                   for c in self.heroes.values())

    async def play(self):
        o = self.opts
        max_decisions = o.get("max", 100000)
        next_rollback = o.get("rollback", 0)
        next_refusal = o.get("recusa", 0)
        commits = 0
        other_choice = set()  # whoever just undid chooses something else
        refused_ids = set()
        passed = {}  # hero -> (round, turn) in which it already passed
        done = {"rewind": False, "reconecta": False, "ping": False, "esp": False}
        stalls = 0
        while self.decisions < max_decisions and not self.over():
            if o.get("rewind") and self.decisions >= o["rewind"] and not done["rewind"]:
                done["rewind"] = True
                await self.rewind_scenario()
                passed.clear()
            if o.get("reconecta") and self.decisions >= o["reconecta"] and not done["reconecta"]:
                done["reconecta"] = True
                await self.reconnect_scenario()
            if o.get("esp") and self.decisions >= 5 and not done["esp"]:
                done["esp"] = True
                await self.spectator_swap()
            if (o.get("ping") and self.decisions >= o["ping"] and not done["ping"]
                    and all(c.latest["view"]["phase"] == "PLANNING" for c in self.heroes.values())):
                done["ping"] = True
                await self.ping_scenario()
            acted = False
            for hero, c in self.heroes.items():
                st = c.latest
                if st is None or st.get("winner"):
                    continue
                req = st.get("input_request")
                if req is not None and req["type"] == "CHOOSE_ACTOR" and hero not in req["player_ids"]:
                    continue  # the question goes to the whole team, but only the tied ones answer
                view = st["view"]
                undo = refusal = False
                msg = None
                if req is not None and next_rollback and self.decisions >= next_rollback and req.get("can_rollback"):
                    msg = {"type": "ROLLBACK"}
                    undo = True
                    self.rollbacks += 1
                    next_rollback = self.decisions + o["rollback"]
                    other_choice.add(hero)
                elif (req is not None and next_refusal and self.decisions >= next_refusal
                      and not req.get("can_rollback") and req["request_id"] not in refused_ids):
                    msg = {"type": "ROLLBACK"}
                    undo = refusal = True
                    self.refusals += 1
                    refused_ids.add(req["request_id"])
                    next_refusal = self.decisions + o["recusa"]
                elif req is not None:
                    i = -1 if hero in other_choice else mix(self.n, self.salt)
                    msg = {"type": "SUBMIT_INPUT", "request_id": req["request_id"], "selection": pick(req, hero, i)}
                    other_choice.discard(hero)
                elif view["phase"] == "PLANNING":
                    me = own_hero(view, hero)
                    if me.get("can_commit_second_card"):
                        # Alternative Timelines (Emmitt): the second card or finish planning.
                        if me["hand"] and mix(self.n, self.salt) % 2:
                            msg = {"type": "COMMIT_CARD", "card_id": me["hand"][mix(self.n + 1, self.salt) % len(me["hand"])]["id"]}
                        else:
                            msg = {"type": "FINISH_PLANNING"}
                    elif me["current_turn_card"] is not None:
                        continue
                    elif not me["hand"]:
                        # With no card in hand the hero passes (once per turn: the view does not show who already passed, and
                        # the engine sometimes already passed for it when opening the turn: then the `PASS_TURN` is refused).
                        if passed.get(hero) == (view["round"], view["turn"]):
                            continue
                        passed[hero] = (view["round"], view["turn"])
                        msg = {"type": "PASS_TURN"}
                    else:
                        # Unconfirming only holds if someone has not confirmed yet (the last confirmation reveals the cards).
                        faltam = [h for h, hc in self.heroes.items() if h != hero and hc.latest
                                  and own_hero(hc.latest["view"], h)["current_turn_card"] is None]
                        if o.get("uncommit") and commits and commits % o["uncommit"] == 0 and hero not in other_choice and faltam:
                            # Confirms a card, unconfirms and confirms another (the screen's real use).
                            commits += 1
                            card = me["hand"][mix(self.n, self.salt) % len(me["hand"])]["id"]
                            await self.act(c, {"type": "COMMIT_CARD", "card_id": card})
                            await self.act(c, {"type": "UNCOMMIT_CARD"})
                            self.uncommits += 1
                            st = c.latest
                            me = own_hero(st["view"], hero)
                        commits += 1
                        msg = {"type": "COMMIT_CARD", "card_id": me["hand"][mix(self.n, self.salt) % len(me["hand"])]["id"]}
                else:
                    continue
                refused = await self.act(c, msg)
                if refused and msg["type"] == "PASS_TURN":
                    continue  # the engine already passed the hero with no card when opening the turn: the refusal holds on both servers
                if refused and not refusal:
                    raise Stall(f"{self.spec['label']}: move refused ({msg['type']} of {hero}, decision "
                                f"{self.decisions}): {c.last_error}")
                if not undo:
                    self.decisions += 1
                acted = True
                break
            if self.over():
                break
            if not acted:
                # Nobody has anything to do: asks for the view again before giving up (late answer).
                stalls += 1
                if stalls > 3:
                    raise Stall(f"{self.spec['label']}: nobody plays and the game did not finish (decision {self.decisions})")
                await self.refresh()
            else:
                stalls = 0
        # After the end: the final view of each connection, for the comparison to see the `GAME_OVER` on both.
        for c in [*self.heroes.values(), *self.spectators]:
            before = c.su
            await self.send(c, {"type": "GET_VIEW"})
            await self.wait_for(lambda c=c, before=before: c.su > before, "GET_VIEW final")

    async def finish(self, elapsed):
        winner = None
        phase = None
        for c in self.heroes.values():
            if c.latest:
                winner = c.latest.get("winner") or c.latest["view"].get("winner")
                phase = c.latest["view"]["phase"]
        for c in self.all:
            if c.closed is None and c.ws is not None:
                try:
                    await c.ws.close()
                except Exception:  # noqa: BLE001
                    pass
        await asyncio.gather(*[c.task for c in self.all if c.task], return_exceptions=True)
        for c in self.all:
            c.file.close()
        errors = []
        self.say(f"decisions played: {self.decisions}")
        self.say(f"undos requested: {self.rollbacks}")
        self.say(f"undo refusals requested: {self.refusals}")
        self.say(f"unconfirmations: {self.uncommits}")
        self.say(f"final phase: {phase}")
        self.say(f"winner: {json.dumps(winner, sort_keys=True)}")
        self.say(f"errors: {errors}")
        with open(os.path.join(self.folder, "sonda.txt"), "w", encoding="utf-8") as f:
            f.write("\n".join(self.out) + "\n")
        info = {
            "rotulo": self.spec["label"], "game_id": self.game_id, "tokens": self.tokens,
            "spectator": self.spectator_token, "setup": {k: self.spec[k] for k in ("map", "red", "blue", "type")},
            "opcoes": self.opts, "decisoes": self.decisions, "desfazeres": self.rollbacks,
            "recusas": self.refusals, "rewinds": self.rewinds, "conexoes": len(self.all),
            "quadros": sum(c.frames for c in self.all), "fase_final": phase, "vencedor": winner,
            "segundos": round(elapsed, 1),
        }
        with open(os.path.join(self.folder, "jogo.json"), "w", encoding="utf-8") as f:
            json.dump(info, f, ensure_ascii=False, indent=1)
        self.info = info


async def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("port", type=int)
    ap.add_argument("saida")
    ap.add_argument("--jogo", action="append", required=True)
    ap.add_argument("--em-serie", action="store_true", help="one game at a time (default: all together)")
    args = ap.parse_args()
    base = f"http://127.0.0.1:{args.port}"
    ws_base = f"ws://127.0.0.1:{args.port}"
    games = [Jogo(s, base, ws_base, os.path.join(args.saida, s["label"])) for s in map(parse_spec, args.jogo)]
    failures = []

    async def one(game):
        try:
            await game.run()
            print(f"[{game.spec['label']}] {game.info['decisoes']} decisions, {game.info['quadros']} frames, "
                  f"{game.info['segundos']} s, end {game.info['fase_final']} {game.info['vencedor']}", flush=True)
            if game.info["fase_final"] != "GAME_OVER":
                failures.append(f"{game.spec['label']}: the game did not reach GAME_OVER")
        except Stall as e:
            failures.append(str(e))
            print(f"[{game.spec['label']}] STOPPED: {e}", flush=True)

    if args.em_serie:
        for g in games:
            await one(g)
    else:
        await asyncio.gather(*[one(g) for g in games])
    for f in failures:
        print("FAILURE:", f)
    raise SystemExit(1 if failures else 0)


asyncio.run(main())
