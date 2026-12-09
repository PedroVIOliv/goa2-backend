"""Records the pre-game and the planning of the reference engine, for the F11 check.

Covers four WebSocket messages: `UNCOMMIT_CARD`, `FINISH_PLANNING`, `STARTING_POSITION`
(`move`, `request_swap`, `respond_swap`, `cancel`) and `CHEATS_GOLD`, together with the moves that
surround them (`COMMIT_CARD`, `PASS_TURN`, `SUBMIT_INPUT`).

Without bringing up a server: each message goes through the **real handlers** of `goa2/server/ws.py`
(`_handle_uncommit_card`, `_handle_starting_position`...) over a `ManagedGame` built by hand, and what
`ws.py`'s loop does around them is redone with its same functions (the answer to the author with the
filtered events, the `STATE_UPDATE` of the author and of the others, the decision log record). An error
**raised** (wrong turn, wrong phase, `ValueError`) becomes only an `ERROR` to the author; an error
**returned** by the handler (the `CHEATS_GOLD` refusals) still sends the `STATE_UPDATE` to everyone.

Each game is a `.jsonl` file: the first line is the creation (`setup`) and each following line
is a message (`n`, `hero`, `msg`, `raised`, `reply`, `updates`, `digest`, `log`):

- `msg`: what the client sent, with `client_action_id`; the drawn ids go by position: the
  `request_id` of a `SUBMIT_INPUT` as `"CURRENT"` (Rust puts the one of its open request) and that of
  a `respond_swap` as `"REQ:k"` (the `k`-th of the hero's `starting_position.requests`, which
  Rust looks up in its view);
- `reply`: what the author receives first, with the drawn ids swapped for `"ID"`;
- `updates`: per recipient (each hero in the table's order and `spectator`), `[raw CRC, canonical CRC]`
  of the `STATE_UPDATE` (with the drawn ids swapped for `"ID"`), as the server sends it; without `updates` when the error was
  raised. `--full N` records the first N whole `STATE_UPDATE`s in `full`, for the test to
  show the field-by-field difference;
- `digest`: the state summary (the same as the games recorder's, `trace_games.digest`);
- `log`: the records Python wrote to the decision log in this message, without the `ts`.

Usage (from the root of this repo, with the reference's Python):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/servidor/gravar_prejogo.py \\
      --out tests/fixtures/prejogo
  gzip -f tests/fixtures/prejogo/*.jsonl

The games (section 8 of F11 in `docs/pesquisa/servidor-rust.md`):
- `dois-contra-dois`: Arien and Rowenna against Brogan and Misa, with cheats. Moving, requesting and answering
  swap (refuse, cancel, accept), a request that vanishes when the hero confirms, `CHEATS_GOLD` (right
  and refused), unconfirming, finishing planning, the whole first turn, and the second
  planning (positions no longer change, cheating and unconfirming still hold);
- `sem-trapaca`: Arien against Brogan, without cheats: `CHEATS_GOLD` is refused;
- `tres-contra-tres`: a drawn (fixed-seed) walk through the 3 against 3 starting positions, with
  legal and illegal moves, for the throne overflow and each hero's destination list;
- `razzle-na-mesa` (batch B): Razzle and Arien against Brogan and Misa, with cheats: the multi-piece
  hero (the starting position per piece, the confirmed card, the whole first turn).
"""

import argparse
import asyncio
import json
import random
import sys
import tempfile
import zlib
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "conferencia"))
import trace_games as tg  # noqa: E402  (tools/conferencia)
from automata.runtime.effects import register_all_effects
from goa2.engine.session import GameSession
from goa2.engine.setup import GameSetup
from goa2.server import ws
from goa2.server.errors import CardNotInHandError, InvalidPhaseError, NotYourTurnError
from goa2.server.registry import ManagedGame
from goa2.server.replay import ReplayRecorder
from goa2.server.visibility import events_for_viewer
from pydantic_core import to_json

REF_MAPS = "src/goa2/data/maps"
RAISED = (NotYourTurnError, InvalidPhaseError, CardNotInHandError, ValueError)


def crc_pair(message):
    raw = to_json(message)
    return [zlib.crc32(raw), zlib.crc32(tg.canonical_bytes(raw))]


def without_request_id(message):
    """The message without the ids drawn in Python (the request's `request_id` and the `id` of each position
    swap request), which in Rust are others: they stay as `"ID"`, in the same position."""
    if not isinstance(message, dict):
        return message
    message = dict(message)
    if isinstance(message.get("input_request"), dict):
        message["input_request"] = {**message["input_request"], "request_id": "ID"}
    position = (message.get("view") or {}).get("starting_position")
    if position:
        position = {**position, "requests": [{**r, "id": "ID"} for r in position["requests"]]}
        message["view"] = {**message["view"], "starting_position": position}
    return message


def pick(req):
    """The request's first option (the same criterion as `gravar_sessao.py`'s `pick`)."""
    kind = req["type"]
    if kind in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN", "SELECT_NUMBER", "SELECT_CARD", "SELECT_HEX"):
        return req["valid_options"][0]
    if kind in ("CHOOSE_ACTION", "SELECT_OPTION", "SELECT_CARD_OR_PASS"):
        return req["options"][0]["id"]
    if kind == "CONFIRM_PASSIVE":
        return req["options"][0]
    if kind == "CHOOSE_ACTOR":
        return req["player_ids"][0]
    if kind == "CHOOSE_RESPAWN":
        return (req.get("options") or req.get("valid_hexes"))[0]
    if kind == "CHOOSE_RESPAWN_HEX":
        return req["valid_hexes"][0]
    raise ValueError(f"request type with no rule: {kind}")


class Table:
    """A Python game built the way `routes_games.create_game` builds it."""

    def __init__(self, ref, name, map_name, red, blue, game_type, cheats, seed, workdir, full):
        self.name = name
        self.setup = {"map": map_name, "red": red, "blue": blue, "game_type": game_type,
                      "cheats": cheats, "seed": seed}
        state = GameSetup.create_game(f"{ref}/{REF_MAPS}/{map_name}.json", red, blue, cheats,
                                      game_type, seed=seed)
        self.session = GameSession(state)
        self.heroes = [str(h.id) for t in state.teams.values() for h in t.heroes]
        tokens = {f"token_{h}": h for h in self.heroes}
        # Fake sockets: `ws.py` only uses them as a key and to send; here they are only captured.
        self.game = ManagedGame(
            game_id=f"prejogo_{name}", session=self.session, player_tokens=tokens,
            spectator_token="token_spectator",
            hero_to_token={h: t for t, h in tokens.items()})
        self.game.ws_connections = {t: SimpleNamespace() for t in tokens}
        self.game.spectator_ws_connections = {0: SimpleNamespace()}
        self.game.replay_recorder = ReplayRecorder(self.game.game_id, workdir)
        self.recorder = self.game.replay_recorder
        self.recorder.record_setup(map_name=map_name, red_heroes=red, blue_heroes=blue,
                                   game_type=game_type, cheats=cheats, seed=seed,
                                   rules_version=state.rules_version)
        self.steps = []
        self.n = 0
        self.full = full

    @property
    def state(self):
        return self.session.state

    def view_of(self, hero):
        return ws._build_state_update(self.game, hero)["view"]

    def position_view(self, hero):
        return self.view_of(hero)["starting_position"]

    async def say(self, hero, msg):
        """A message from `hero`: the real handler and everything `ws.py` does afterwards."""
        self.n += 1
        n = self.n
        game = self.game
        sent = {**msg, "client_action_id": f"a{n}"}
        stored = dict(sent)
        if sent["type"] == "SUBMIT_INPUT":
            stored["request_id"] = "CURRENT"
        elif sent["type"] == "STARTING_POSITION" and sent.get("op") == "respond_swap":
            # The id of a swap request is drawn: records its position in the hero's list.
            view = self.position_view(hero)
            ids = [r["id"] for r in view["requests"]] if view else []
            if sent.get("request_id") in ids:
                stored["request_id"] = f"REQ:{ids.index(sent['request_id'])}"
        before = len(self.recorder.records)
        raised = False
        try:
            handler = {
                "COMMIT_CARD": lambda: ws._handle_commit_card(game, hero, sent),
                "PASS_TURN": lambda: ws._handle_pass_turn(game, hero),
                "UNCOMMIT_CARD": lambda: ws._handle_uncommit_card(game, hero),
                "FINISH_PLANNING": lambda: ws._handle_finish_planning(game, hero),
                "SUBMIT_INPUT": lambda: ws._handle_submit_input(game, hero, sent),
                "STARTING_POSITION": lambda: ws._handle_starting_position(game, hero, sent),
                "CHEATS_GOLD": lambda: ws._handle_cheats_gold(game, hero, sent),
            }[sent["type"]]
            reply = await handler()
        except RAISED as exc:
            raised = True
            reply = {"type": "ERROR", "detail": str(exc)}
        step = {"n": n, "hero": hero, "msg": stored, "raised": raised}
        state = self.state
        sender = reply
        if reply.get("type") == "ACTION_RESULT":
            sender = {**reply, "events": events_for_viewer(reply.get("events", []), state, hero)}
        if not raised:  # the raised error goes without `client_action_id` (the `except` of `ws.py`'s loop)
            sender = {**sender, "client_action_id": f"a{n}"}
        step["reply"] = json.loads(to_json(without_request_id(sender)))
        if not raised:
            events = reply.get("events") or []
            board = ws._build_board_view(state)
            token = game.hero_to_token[hero]
            updates = [ws._capture_player_update(game, token, events, board_view=board,
                                                 client_action_id=f"a{n}")]
            updates += ws._capture_broadcast(game, events, board_view=board, exclude_token=token)
            by_name = {}
            for tok, _, message in updates:
                name = game.player_tokens.get(tok, "spectator") if tok else "spectator"
                by_name[name] = without_request_id(message)
            order = [*self.heroes, "spectator"]
            step["updates"] = {k: crc_pair(by_name[k]) for k in order}
            if len(self.steps) < self.full:
                step["full"] = {k: json.loads(to_json(by_name[k])) for k in order}
        step["digest"] = tg.digest(state)
        step["log"] = [{k: v for k, v in r.items() if k != "ts"}
                       for r in self.recorder.records[before:]]
        self.steps.append(step)
        return reply, raised

    async def play_until_planning(self, limit=600):
        """Answers everything with the first option until the next planning (or the end)."""
        for _ in range(limit):
            result = self.game.last_result
            request = result.input_request if result else None
            if request is None:
                return
            req = request.to_dict()
            if req["type"] == "UPGRADE_PHASE":
                raise SystemExit("the script does not reach the upgrade")
            who = self.game.current_responder
            if req["type"] == "CHOOSE_ACTOR":
                who = req["player_ids"][0]
            await self.say(who, {"type": "SUBMIT_INPUT", "request_id": req["request_id"],
                                 "selection": pick(req)})

    def write(self, directory):
        path = Path(directory) / f"{self.name}.jsonl"
        with open(path, "w") as f:
            f.write(json.dumps({"setup": self.setup, "heroes": self.heroes},
                               separators=(",", ":")) + "\n")
            for step in self.steps:
                f.write(json.dumps(step, separators=(",", ":"), ensure_ascii=False) + "\n")
        return path


def hand0(table, hero, index=0):
    for team in table.state.teams.values():
        for h in team.heroes:
            if str(h.id) == hero:
                return h.hand[index].id
    raise KeyError(hero)


def swap_id(table, hero):
    requests = table.position_view(hero)["requests"]
    return requests[0]["id"] if requests else "sem-pedido"


async def dois_contra_dois(ref, workdir, full):
    t = Table(ref, "dois-contra-dois", "forgotten_island", ["Arien", "Rowenna"],
              ["Brogan", "Misa"], "LONG", True, 20260701, workdir, full)
    A, R, B, M = "hero_arien", "hero_rowenna", "hero_brogan", "hero_misa"
    sp = lambda hero, **kw: t.say(hero, {"type": "STARTING_POSITION", **kw})  # noqa: E731
    dests = t.position_view(A)["destinations"]
    # Move: the first destination, the same again, off the map, a tile that does not count, bad op.
    await sp(A, op="move", destination=dests[0])
    await sp(A, op="move", destination=dests[0])
    await sp(A, op="move", destination={"q": 50, "r": 50, "s": -100})
    await sp(A, op="move", destination={"q": 0, "r": 0, "s": 0})
    await sp(A, op="move", destination={"q": 1, "r": 1, "s": 1})
    await sp(A, op="move")
    await sp(A, op="move", destination=dests[-1])
    await sp(A, op="bogus")
    await sp(A, op="request_swap")
    # Request swap: with the enemy, with nobody, with oneself.
    await sp(A, op="request_swap", target=B)
    await sp(A, op="request_swap", target="hero_ninguem")
    await sp(A, op="request_swap", target=A)
    await sp(A, op="request_swap", target=R)
    await sp(R, op="respond_swap", request_id=swap_id(t, R))
    await sp(A, op="respond_swap", request_id=swap_id(t, A), accept=True)
    await sp(R, op="respond_swap", request_id="0" * 32, accept=True)
    await sp(R, op="respond_swap", request_id=swap_id(t, R), accept=False)
    # Request again, cancel, request again and accept: the swap goes to the log.
    await sp(A, op="request_swap", target=R)
    await sp(A, op="cancel")
    await sp(A, op="request_swap", target=R)
    await sp(R, op="respond_swap", request_id=swap_id(t, R), accept=True)
    # A request that vanishes when the one requested confirms the card.
    await sp(R, op="request_swap", target=A)
    await t.say(R, {"type": "COMMIT_CARD", "card_id": hand0(t, R)})
    await sp(A, op="respond_swap", request_id="0" * 32, accept=True)
    await sp(R, op="move", destination=t.position_view(M)["destinations"][0])
    # Blue: Misa changes tile, Brogan swaps with her and the swap is accepted.
    await sp(M, op="move", destination=t.position_view(M)["destinations"][-1])
    await sp(B, op="request_swap", target=M)
    await sp(M, op="respond_swap", request_id=swap_id(t, M), accept=True)
    # Gold cheat: for oneself, for another hero, and the refusals returned by the handler.
    cheat = lambda hero, **kw: t.say(hero, {"type": "CHEATS_GOLD", **kw})  # noqa: E731
    await cheat(A, hero_id=A, amount=5)
    await cheat(A, hero_id=B, amount=3)
    await cheat(A, hero_id="hero_ninguem", amount=3)
    await cheat(A, hero_id=A, amount=0)
    await cheat(A, hero_id=A, amount=-2)
    await cheat(A, amount=2)
    await cheat(B, hero_id=M, amount=1)
    # Unconfirm and finish planning.
    unc = lambda hero: t.say(hero, {"type": "UNCOMMIT_CARD"})  # noqa: E731
    fin = lambda hero: t.say(hero, {"type": "FINISH_PLANNING"})  # noqa: E731
    await unc(A)
    await fin(A)
    await t.say(A, {"type": "PASS_TURN"})
    await t.say(A, {"type": "COMMIT_CARD", "card_id": hand0(t, A)})
    await fin(A)
    await fin(A)
    await sp(A, op="move", destination=dests[0])
    await unc(A)
    await unc(A)
    await t.say(A, {"type": "COMMIT_CARD", "card_id": hand0(t, A, 1)})
    await unc(R)
    await t.say(R, {"type": "COMMIT_CARD", "card_id": hand0(t, R, 2)})
    await t.say(A, {"type": "COMMIT_CARD", "card_id": hand0(t, A)})
    await t.say(B, {"type": "COMMIT_CARD", "card_id": hand0(t, B)})
    # The last to confirm reveals the cards: the resolution starts and unconfirming no longer holds.
    await t.say(M, {"type": "COMMIT_CARD", "card_id": hand0(t, M)})
    await unc(A)
    await fin(A)
    await cheat(A, hero_id=A, amount=1)
    await sp(A, op="move", destination=dests[0])
    await t.play_until_planning()
    # The second turn: the positions no longer change; unconfirming and the cheat hold.
    await sp(A, op="move", destination=dests[0])
    await sp(A, op="request_swap", target=R)
    await sp(A, op="cancel")
    await cheat(R, hero_id=B, amount=4)
    await unc(A)
    await fin(B)
    await t.say(A, {"type": "COMMIT_CARD", "card_id": hand0(t, A)})
    await unc(A)
    await t.say(A, {"type": "COMMIT_CARD", "card_id": hand0(t, A, 1)})
    await fin(A)
    return t


async def sem_trapaca(ref, workdir, full):
    t = Table(ref, "sem-trapaca", "forgotten_island", ["Arien"], ["Brogan"], "QUICK", False,
              20260702, workdir, full)
    A, B = "hero_arien", "hero_brogan"
    await t.say(A, {"type": "CHEATS_GOLD", "hero_id": A, "amount": 5})
    await t.say(B, {"type": "STARTING_POSITION", "op": "move",
                    "destination": t.position_view(B)["destinations"][0]})
    await t.say(B, {"type": "STARTING_POSITION", "op": "request_swap", "target": A})
    await t.say(A, {"type": "UNCOMMIT_CARD"})
    await t.say(A, {"type": "COMMIT_CARD", "card_id": hand0(t, A)})
    await t.say(A, {"type": "UNCOMMIT_CARD"})
    await t.say(A, {"type": "COMMIT_CARD", "card_id": hand0(t, A, 1)})
    await t.say(B, {"type": "COMMIT_CARD", "card_id": hand0(t, B)})
    await t.say(A, {"type": "CHEATS_GOLD", "hero_id": A, "amount": 5})
    return t


async def starting_walk(t, rng, steps):
    """A drawn walk through the starting positions: legal and illegal moves, requests, answers
    and swap cancellations."""
    heroes = t.heroes
    for _ in range(steps):
        hero = rng.choice(heroes)
        view = t.position_view(hero)
        if view is None:
            continue
        roll = rng.random()
        mates = view["swap_targets"]
        pending = view["requests"]
        origin = t.state.get_position(t.state.get_piece_ids(hero)[0])
        if roll < 0.3 and view["destinations"]:
            msg = {"op": "move", "destination": rng.choice(view["destinations"])}
        elif roll < 0.5:
            # A tile near the hero, almost always outside the allowed tiles.
            q = origin.q + rng.choice([-2, -1, 0, 1, 2])
            r = origin.r + rng.choice([-2, -1, 0, 1, 2])
            msg = {"op": "move", "destination": {"q": q, "r": r, "s": -q - r}}
        elif roll < 0.7 and mates:
            msg = {"op": "request_swap", "target": rng.choice(mates)}
        elif roll < 0.88 and pending:
            asked = [p for p in pending if p["to"] == hero]
            if not asked:
                msg = {"op": "cancel"}
            else:
                msg = {"op": "respond_swap", "request_id": asked[0]["id"],
                       "accept": rng.random() < 0.8}
        elif roll < 0.93:
            msg = {"op": "request_swap", "target": rng.choice(heroes)}
        else:
            msg = {"op": "cancel"}
        await t.say(hero, {"type": "STARTING_POSITION", **msg})


async def tres_contra_tres(ref, workdir, full):
    # In `vexing_cliffs` each team has 2 hero tiles: with 3 heroes, the third stays on the throne
    # (the overflow), and the swaps and moves depend on which tiles are occupied.
    t = Table(ref, "tres-contra-tres", "vexing_cliffs", ["Arien", "Rowenna", "Garrus"],
              ["Brogan", "Misa", "Whisper"], "LONG", False, 20260703, workdir, full)
    await starting_walk(t, random.Random(7), 110)
    heroes = t.heroes
    for hero in heroes[:2]:
        await t.say(hero, {"type": "COMMIT_CARD", "card_id": hand0(t, hero)})
    await t.say(heroes[0], {"type": "UNCOMMIT_CARD"})
    return t


async def razzle_na_mesa(ref, workdir, full):
    # Razzle is the multi-piece hero (batch 13): the starting position is per piece, and no
    # server test had her at the table. A walk through the positions, cheat, unconfirm, finish
    # planning, the whole first turn and the second planning.
    t = Table(ref, "razzle-na-mesa", "forgotten_island", ["Razzle", "Arien"], ["Brogan", "Misa"],
              "LONG", True, 20260704, workdir, full)
    Z, A, B, M = "hero_razzle", "hero_arien", "hero_brogan", "hero_misa"
    await starting_walk(t, random.Random(11), 80)
    cheat = lambda hero, **kw: t.say(hero, {"type": "CHEATS_GOLD", **kw})  # noqa: E731
    unc = lambda hero: t.say(hero, {"type": "UNCOMMIT_CARD"})  # noqa: E731
    fin = lambda hero: t.say(hero, {"type": "FINISH_PLANNING"})  # noqa: E731
    await cheat(Z, hero_id=Z, amount=4)
    await cheat(Z, hero_id=B, amount=2)
    await t.say(Z, {"type": "COMMIT_CARD", "card_id": hand0(t, Z)})
    await t.say(Z, {"type": "STARTING_POSITION", "op": "request_swap", "target": A})
    await unc(Z)
    await fin(Z)
    await t.say(Z, {"type": "COMMIT_CARD", "card_id": hand0(t, Z, 1)})
    await t.say(A, {"type": "COMMIT_CARD", "card_id": hand0(t, A)})
    await t.say(B, {"type": "COMMIT_CARD", "card_id": hand0(t, B)})
    await t.say(M, {"type": "COMMIT_CARD", "card_id": hand0(t, M)})
    await unc(Z)
    await t.play_until_planning()
    await starting_walk(t, random.Random(12), 6)
    await t.say(Z, {"type": "COMMIT_CARD", "card_id": hand0(t, Z)})
    await unc(Z)
    await cheat(Z, hero_id=Z, amount=1)
    return t


async def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--full", type=int, default=3, metavar="N",
                    help="records the whole `STATE_UPDATE` of the first N messages of each game")
    a = ap.parse_args()
    import goa2
    ref = goa2.__file__.rsplit("/src/", 1)[0]
    register_all_effects()
    a.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as workdir:
        for make in (dois_contra_dois, sem_trapaca, tres_contra_tres, razzle_na_mesa):
            table = await make(ref, workdir, a.full)
            path = table.write(a.out)
            errors = sum(1 for s in table.steps if s["reply"].get("type") == "ERROR")
            print(f"{path.name}: {len(table.steps)} messages, {errors} errors, "
                  f"{len(table.recorder.records) - 1} records in the log")


if __name__ == "__main__":
    asyncio.run(main())
