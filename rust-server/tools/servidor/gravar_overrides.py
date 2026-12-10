"""Records the reference engine's overrides, for the F7 check.

Covers `PROPOSE_OVERRIDE`, `VOTE_OVERRIDE` and `CANCEL_OVERRIDE` of the `patch`, `unstick` and
`reveal_player` families (the 19 operations of `goa2/engine/overrides.py`), with the moves around them.

Without bringing up a server, like `gravar_prejogo.py`: each message goes through the **real handler**
(`ws._handle_override_message`, which returns the messages per recipient) over a `ManagedGame`
built by hand, and the ordinary moves go through the usual handlers.

Each game is a `.jsonl` file: the first line is the creation (`setup`, `heroes`, `hero_names`)
and each following line is a step (`n`, `kind`, `hero`, `msg`, `digest`, `log`):

- `kind: "ws"`: an ordinary move (only the state summary and the log are checked; the answers
  already have their own fixtures);
- `kind: "ov"`: an override message. `recv` brings, per recipient (each hero and `spectator`),
  the list of what they received, in order: `{"crc": [raw, canonical]}` for a `STATE_UPDATE` (with the
  drawn ids swapped for `"ID"`) and `{"msg": ...}` for the others (with `proposal_id` and
  `expires_at` swapped for `"ID"` and `"T"`). `error: true` when Python raised `ValueError`
  (becomes an `ERROR` to the author only);
- `msg`: what the client sent; the open proposal's `proposal_id` goes as `"OPEN"` and the
  `request_id` of a `SUBMIT_INPUT` as `"CURRENT"` (Rust puts its own);
- `digest`: the state summary (`trace_games.digest`);
- `log`: the records Python wrote to the decision log in this step, without the `ts`.

Usage (from the root of this repo, with the reference's Python):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/servidor/gravar_overrides.py \\
      --out tests/fixtures/overrides
  gzip -f tests/fixtures/overrides/*.jsonl

The games:
- `valores-e-tabuleiro`: Arien against Brogan, in planning: refusals in the proposal (Pydantic
  text), values, pieces on the board, markers, effects, the operations that only exist in the
  middle of the resolution refused, revealing a player and the voting paths (no, cancel, vote
  out of time);
- `fluxo-e-cartas`: the same duel until the resolution: unstick (`skip_input`, `abort_action`,
  `force_actor`, `end_turn`), redoing the request with the piece moved, cards between zones, game end
  by lives (in planning and in resolution) and the resurrected game;
- `itens`: two rounds with cheat gold until the upgrade; item card swap, items and
  effect with a source card;
- `pecas-razzle`: Razzle against Brogan: the id of the multi-piece hero counts for the single piece on the
  board, and with none or more than one the operation is refused (`ambiguous_entity`);
- `votacao-2x2`: two against two connected: the threshold of 3, votes, refusal by impossibility,
  cancelling and the spectator who only watches;
- `efeitos-completos`: the `add_effect` with the whole `ActiveEffect` (token, line and zone
  scope, origin tile, split and topology isolation, barrier, named color) and the
  BASIC_ACTION_STAT_BONUS, with the round played on top so the effects weigh in the computations;
- `efeitos-piso` (batch D): the `apply_stat_value_only_if_result_at_least` floor of a value effect
  (`get_computed_stat`), which only Cordelia (beta hero) uses;
- `melhoria-sem-opcoes`: the `UPGRADE_PHASE` with every pending hero holding only level III cards
  (built with `move_card`): the request comes out with no option and the answer repeats it;
- `aborto-combate`, `repeticao-razzle-*`, `necromancia-refeita` (batch C): `force_actor`,
  `place_entity` and `move_entity` build states that ordinary play does not reach (aborting the action with
  the combat already on the stack, the multi-piece hero's action repetition, the lane respawn redone);
- `torta-machado-corpo-a-corpo`, `torta-machado-a-distancia`, `torta-movimento` (batch C): the battery
  of malformed answers (`selecoes_tortas.py`) to a `SELECT_NUMBER`, `SELECT_UNIT`, `SELECT_CARD` and
  `SELECT_HEX` (steps `kind: "torta"`; Rust refuses what Python accepts and asks again).
"""

import argparse
import asyncio
import json
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace

import gravar_prejogo as gp  # noqa: E402  (the same folder)
from selecoes_tortas import QUEBRA_O_PYTHON, pode_andar, selecoes  # noqa: E402
from automata.runtime.effects import register_all_effects
from goa2.server import ws
from pydantic_core import to_json

tg = gp.tg


def aceita(req, value):
    """Whether the Python step (`SelectStep.resolve`) would take `value` as a valid choice of the request:
    the `SKIP`, the number that `int()` understands, the tile that `Hex` understands and, in the other types, the
    offered option (compared like Python's `in`, which equates `True` with `1` and `2.0` with `2`)."""
    from goa2.domain.hex import Hex
    from goa2.domain.input import parse_hex_selection

    options = req.get("valid_options") or []
    if value == "SKIP":
        return True
    try:
        if req["type"] == "SELECT_NUMBER":
            return value is not None and int(value) in options
        if req["type"] == "SELECT_HEX":
            parsed = parse_hex_selection(value)
            return parsed is not None and parsed in [Hex(**o) for o in options]
        return value in options
    except (TypeError, ValueError):
        return False


def canonica(req, value):
    """The offered choice that the Python step understands by `value` (what it keeps in the context)."""
    from goa2.domain.hex import Hex
    from goa2.domain.input import parse_hex_selection

    options = req.get("valid_options") or []
    if value == "SKIP":
        return "SKIP"
    if req["type"] == "SELECT_NUMBER":
        return int(value)
    if req["type"] == "SELECT_HEX":
        return next(o for o in options if Hex(**o) == parse_hex_selection(value))
    return options[options.index(value)]


class OvTable(gp.Table):
    """The pre-game `Table` with the override messages."""

    def __init__(self, *args, hero_names=None, **kw):
        super().__init__(*args, **kw)
        self.registry = SimpleNamespace(save_game=lambda gid: None)
        self.hero_names = hero_names or {}
        self.game.hero_names = dict(self.hero_names)
        self.full_left = self.full

    watch_next = False

    async def say(self, hero, msg):
        """An ordinary move: only the state summary and the log matter here."""
        reply, raised = await super().say(hero, msg)
        step = self.steps[-1]
        for key in ("reply", "updates", "full"):
            step.pop(key, None)
        step["kind"] = "ws"
        if self.watch_next:
            # The request that Python left open (type, text and option ids): the test checks
            # that Rust asks for the same, for what the digest does not show (an action offered or not).
            result = self.game.last_result
            request = result.input_request.to_dict() if result and result.input_request else None
            step["next"] = request and [request["type"], request.get("prompt"),
                                        [o["id"] if isinstance(o, dict) else o
                                         for o in request.get("options", [])]]
        return reply, raised

    async def play_round(self, limit=800, stop_at_upgrade=False, choose=None):
        """Answers everything with the first option (in the upgrade, the first pair) until the next
        planning or the end; with `stop_at_upgrade`, stops in front of the upgrade request."""
        for _ in range(limit):
            result = self.game.last_result
            request = result.input_request if result else None
            if request is None:
                return
            req = request.to_dict()
            if req["type"] == "UPGRADE_PHASE":
                if stop_at_upgrade:
                    return
                hero = str(next(iter(self.state.pending_upgrades)))
                pair = request.context["players"][hero]["options"][0]["pair"]
                await self.say(hero, {"type": "SUBMIT_INPUT", "request_id": req["request_id"],
                                      "selection": {"hero_id": hero, "card_id": pair[0]}})
                continue
            who = self.game.current_responder
            if req["type"] == "CHOOSE_ACTOR":
                who = req["player_ids"][0]
            if who.startswith("team:"):  # team request: any hero of theirs answers
                who = next(str(h.id) for c, tm in self.state.teams.items()
                           if c.value == who[5:] for h in tm.heroes)
            selection = gp.pick(req)
            if choose is not None and (picked := choose(req)) is not None:
                selection = picked
            await self.say(who, {"type": "SUBMIT_INPUT", "request_id": req["request_id"],
                                 "selection": selection})

    async def play_until(self, stop, *, defend=None, choose=None, limit=60):
        """Answers with the first option until `stop(request)` is true (and returns it), until the next
        planning or the end (returns `None`). `defend`: the card that `SELECT_CARD_OR_PASS` plays,
        when it is among the options. `choose(request)`: the answer to a request, or `None` for the
        first option."""
        for _ in range(limit):
            result = self.game.last_result
            request = result.input_request if result else None
            if request is None:
                return None
            req = request.to_dict()
            if stop(req):
                return req
            who = self.game.current_responder
            if req["type"] == "CHOOSE_ACTOR":
                who = req["player_ids"][0]
            if who.startswith("team:"):  # team request: any hero of theirs answers
                who = next(str(h.id) for c, tm in self.state.teams.items()
                           if c.value == who[5:] for h in tm.heroes)
            selection = gp.pick(req)
            if req["type"] == "SELECT_CARD_OR_PASS" and defend in [o["id"] for o in req["options"]]:
                selection = defend
            elif choose is not None and (picked := choose(req)) is not None:
                selection = picked
            await self.say(who, {"type": "SUBMIT_INPUT", "request_id": req["request_id"],
                                 "selection": selection})
        raise SystemExit(f"{self.name}: the script did not reach the request")

    async def torta(self, hero, tipo, *, walker=0):
        """The battery of malformed answers (`selecoes_tortas.selecoes`) to the open request, which has to
        be of the `tipo`. Each answer is a step `kind: "torta"` with what Python answered. The ones that
        Python's step would accept as a choice (`aceita`: the number that `int()` understands, the tile
        that `Hex` understands, an offered option, the `SKIP`) would walk the game and change the request: only
        the one with index `walker` among them is sent, last, and the game goes on from there. Rust
        refuses the malformed answer that Python accepts and asks again (intentional difference,
        `docs/pesquisa/servidor-rust.md`, section 7): the test checks that the state does not move and that the
        other outputs match."""
        req = self.game.last_result.input_request.to_dict()
        assert req["type"] == tipo, (req["type"], tipo)
        cases = [(label, value) for label, value in selecoes(req) if label not in QUEBRA_O_PYTHON]
        walking = [c for c in cases if aceita(req, c[1])]
        sent = [c for c in cases if c not in walking] + walking[walker:walker + 1]
        for label, value in sent:
            now = self.game.last_result.input_request.to_dict()
            step = await self._say_torta(hero, label, {
                "type": "SUBMIT_INPUT", "request_id": now["request_id"], "selection": value})
            step["asked"] = [req["type"], req.get("prompt")]
            if step["outcome"].get("next") != step["asked"]:
                # The answer walked the step: Rust refuses it, and the test sends in its place the choice
                # that Python understood, so the two games go on together.
                step["resync"] = canonica(req, value)
                print(f"  malformed {tipo} {label} walked: {step['outcome']} (choice {step['resync']!r})")
        print(f"  ({len(walking)} accepted: {[w[0] for w in walking]})")
        return len(sent)

    async def _say_torta(self, hero, label, msg):
        await gp.Table.say(self, hero, msg)
        step = self.steps[-1]
        reply = step.pop("reply")
        for key in ("updates", "full"):
            step.pop(key, None)
        step["kind"] = "torta"
        step["label"] = label
        if reply["type"] == "ERROR":
            step["outcome"] = {"type": "ERROR", "detail": reply["detail"]}
        else:
            # The request that is left: the same (asked again) or another (the answer walked the step).
            asked = reply.get("input_request") or {}
            step["outcome"] = {"type": reply["type"], "result_type": reply.get("result_type"),
                               "next": [asked.get("type"), asked.get("prompt")]}
        return step

    async def answer(self, hero, selection):
        """A right answer to the open request."""
        request = self.game.last_result.input_request.to_dict()
        await self.say(hero, {"type": "SUBMIT_INPUT", "request_id": request["request_id"],
                              "selection": selection})

    def norm(self, message):
        if message["type"] == "STATE_UPDATE":
            blank = gp.without_request_id(message)
            item = {"crc": gp.crc_pair(blank)}
            if self.full_left > 0:
                item["full"] = json.loads(to_json(blank))
            return item
        out = json.loads(to_json(message))
        if "proposal_id" in out:
            out["proposal_id"] = "ID"
        if "expires_at" in out:
            out["expires_at"] = "T"
        return {"msg": out}

    async def ov(self, hero, kind, **data):
        """An override message from `hero`, through the real handler."""
        self.n += 1
        n = self.n
        msg = {"type": kind, **data}
        sent = dict(data)
        if sent.get("proposal_id") == "OPEN":
            pending = self.game.pending_override
            sent["proposal_id"] = pending.id if pending is not None else "sem-proposta"
        before = len(self.recorder.records)
        error = None
        out = []
        try:
            out = await ws._handle_override_message(self.game, self.registry, hero, kind, sent)
        except ValueError as exc:
            error = str(exc)
        recv = {}
        if error is not None:
            recv[hero] = [{"msg": {"type": "ERROR", "detail": error}}]
        else:
            for tok, _, message in out:
                name = self.game.player_tokens.get(tok, "spectator") if tok else "spectator"
                recv.setdefault(name, []).append(self.norm(message))
            if any("full" in i for items in recv.values() for i in items):
                self.full_left -= 1
        step = {"n": n, "kind": "ov", "hero": hero, "msg": msg, "error": error is not None,
                "recv": recv, "digest": tg.digest(self.state),
                "log": [{k: v for k, v in r.items() if k != "ts"}
                        for r in self.recorder.records[before:]]}
        self.steps.append(step)
        return out, error

    async def propose_and_approve(self, who, other, family, op=None, args=None):
        """`who`'s proposal and `other`'s "yes" vote (with 2 connected, the threshold is 2)."""
        data = {"family": family}
        if op is not None:
            data["op"] = op
        if args is not None:
            data["args"] = args
        await self.ov(who, "PROPOSE_OVERRIDE", **data)
        if self.game.pending_override is not None:
            await self.ov(other, "VOTE_OVERRIDE", proposal_id="OPEN", approve=True)

    def close(self):
        task = self.game.override_expiry_task
        if task is not None:
            task.cancel()
            self.game.override_expiry_task = None

    def write(self, directory):
        path = Path(directory) / f"{self.name}.jsonl"
        with open(path, "w") as f:
            f.write(json.dumps({"setup": self.setup, "heroes": self.heroes,
                                "hero_names": self.hero_names},
                               separators=(",", ":")) + "\n")
            for step in self.steps:
                f.write(json.dumps(step, separators=(",", ":"), ensure_ascii=False) + "\n")
        return path


def free_hexes(t):
    """Map tiles with nobody on them, in a fixed order."""
    taken = {(h.q, h.r) for h in t.state.entity_locations.values()}
    tiles = sorted(t.state.board.tiles, key=lambda h: (h.q, h.r))
    return [{"q": h.q, "r": h.r, "s": h.s} for h in tiles if (h.q, h.r) not in taken]


def where(t, entity):
    h = t.state.entity_locations[entity]
    return {"q": h.q, "r": h.r, "s": h.s}


def hero_of(t, hero):
    for team in t.state.teams.values():
        for h in team.heroes:
            if str(h.id) == hero:
                return h
    raise KeyError(hero)


def effect_payload(effect_id, source, **extra):
    """A minimal `ActiveEffect` (attack bonus for everyone), as the client would send it."""
    return {"id": effect_id, "source_id": source, "effect_type": "area_stat_modifier",
            "scope": {"shape": "global", "affects": "all_units"}, "stat_type": "ATTACK",
            "stat_value": 2, "duration": "THIS_ROUND", "created_at_turn": 1,
            "created_at_round": 1, **extra}


async def commit_all(t, order):
    for hero in order:
        await t.say(hero, {"type": "COMMIT_CARD", "card_id": gp.hand0(t, hero)})


async def valores_e_tabuleiro(ref, workdir, full):
    A, B = "hero_arien", "hero_brogan"
    names = {B: "Brogão"}
    t = OvTable(ref, "valores-e-tabuleiro", "forgotten_island", ["Arien"], ["Brogan"], "LONG",
                True, 20261201, workdir, full, hero_names=names)
    ap = lambda family, op=None, args=None: t.propose_and_approve(A, B, family, op, args)  # noqa: E731

    async def P(**kw):
        """A proposal that Pydantic accepts stays open: the author cancels it."""
        await t.ov(A, "PROPOSE_OVERRIDE", **kw)
        if t.game.pending_override is not None:
            await t.ov(A, "CANCEL_OVERRIDE", proposal_id="OPEN")

    hx = free_hexes(t)
    minions = [str(e) for e in t.state.entity_locations if str(e).startswith("minion_")]

    # Refusals in the proposal: the text comes from the operation and from Pydantic.
    await P(family="bogus")
    await P(family="patch")
    await P(family="patch", op="bogus", args={})
    await P(family="patch", op="skip_input", args={})
    await P(family="unstick", op="set_gold", args={})
    await P(family="patch", op="set_gold")
    await P(family="patch", op="set_gold", args={"hero_id": A, "value": -1})
    await P(family="patch", op="set_gold", args={"hero_id": 5, "value": "abc"})
    await P(family="patch", op="set_gold", args=[1, 2])
    await P(family="patch", op="set_gold", args="texto")
    await P(family="patch", op="set_gold", args={"hero_id": A, "value": 1.5})
    await P(family="patch", op="set_gold", args={"hero_id": A, "value": None})
    await P(family="patch", op="set_gold", args={"hero_id": A, "value": [3]})
    await P(family="patch", op="set_level", args={"hero_id": A, "value": 9})
    await P(family="patch", op="set_level", args={"hero_id": A, "value": 0})
    await P(family="patch", op="move_entity", args={"entity_id": A, "hex": {"q": 1, "r": 1, "s": 1}})
    await P(family="patch", op="move_entity", args={"entity_id": A, "hex": {"q": 1}})
    await P(family="patch", op="move_entity", args={"entity_id": A})
    await P(family="patch", op="move_card", args={"hero_id": A, "card_id": "spell_break",
                                                    "zone": "x", "slot": 9})
    await P(family="patch", op="move_card", args={"hero_id": A, "card_id": "spell_break",
                                                    "zone": "played", "slot": 0})
    await P(family="patch", op="swap_item_card", args={"hero_id": A, "color": "YELLOW", "tier": "II"})
    await P(family="patch", op="swap_item_card", args={"hero_id": A, "color": "GOLD", "tier": "II"})
    await P(family="patch", op="swap_item_card", args={"hero_id": A, "color": "RED", "tier": "I"})
    await P(family="patch", op="add_marker", args={"marker_type": "foo", "target_id": A})
    await P(family="patch", op="set_tie_breaker_team", args={"team": "GREEN"})
    await P(family="patch", op="remove_effect", args={})
    await P(family="patch", op="set_life_counters", args={"team": "RED", "value": -3})
    await P(family="patch", op="set_item", args={"hero_id": A, "stat": "LUCK", "value": 1})
    await P(family="patch", op="set_wave_counter", args={"lane_id": "lane_1", "value": True})
    await P(family="unstick", op="force_actor", args={})
    # Arguments that Pydantic accepts: text with a number, number with a point, extra key.
    await ap("patch", "set_gold", {"hero_id": B, "value": "12", "extra": 1})
    await ap("patch", "set_gold", {"hero_id": A, "value": 7.0})
    await ap("patch", "set_gold", {"hero_id": A, "value": True})
    await ap("patch", "set_gold", {"hero_id": "hero_ninguem", "value": 7})
    await ap("patch", "set_gold", {"hero_id": A, "value": 7})

    # Values.
    await ap("patch", "set_level", {"hero_id": A, "value": 3})
    await ap("patch", "set_level", {"hero_id": B, "value": 2.0})
    await ap("patch", "set_level", {"hero_id": "hero_ninguem", "value": 2})
    await ap("patch", "set_wave_counter", {"lane_id": "lane_1", "value": 3})
    await ap("patch", "set_wave_counter", {"lane_id": "lane_9", "value": 3})
    await ap("patch", "set_tie_breaker_team", {"team": "BLUE"})
    await ap("patch", "set_life_counters", {"team": "RED", "value": 3})
    await ap("patch", "set_life_counters", {"team": "BLUE", "value": 4})
    await ap("patch", "set_item", {"hero_id": A, "stat": "ATTACK", "value": 2})
    await ap("patch", "set_item", {"hero_id": A, "stat": "RANGE", "value": 1})
    await ap("patch", "set_item", {"hero_id": A, "stat": "ATTACK", "value": 0})
    await ap("patch", "set_item", {"hero_id": "hero_ninguem", "stat": "RANGE", "value": 1})

    # Board.
    await ap("patch", "move_entity", {"entity_id": A, "hex": hx[0]})
    await ap("patch", "move_entity", {"entity_id": A, "hex": hx[1]})
    await ap("patch", "move_entity", {"entity_id": A, "hex": where(t, B)})
    await ap("patch", "move_entity", {"entity_id": A, "hex": {"q": 50, "r": 50, "s": -100}})
    await ap("patch", "move_entity", {"entity_id": "hero_ninguem", "hex": hx[2]})
    await ap("patch", "move_entity", {"entity_id": minions[0], "hex": hx[2]})
    await ap("patch", "remove_entity", {"entity_id": minions[1]})
    await ap("patch", "remove_entity", {"entity_id": minions[1]})
    await ap("patch", "remove_entity", {"entity_id": "nada"})
    await ap("patch", "move_entity", {"entity_id": minions[1], "hex": hx[3]})
    await ap("patch", "place_entity", {"entity_id": minions[1], "hex": hx[3]})
    await ap("patch", "place_entity", {"entity_id": minions[2], "hex": where(t, minions[3])})
    await ap("patch", "place_entity", {"entity_id": "nada", "hex": hx[4]})
    await ap("patch", "remove_entity", {"entity_id": A})
    await ap("patch", "move_entity", {"entity_id": A, "hex": hx[4]})
    await ap("patch", "place_entity", {"entity_id": A, "hex": hx[4]})
    await ap("patch", "place_entity", {"entity_id": B, "hex": hx[5]})

    # Markers.
    await ap("patch", "add_marker", {"marker_type": "venom", "target_id": B, "value": 2,
                                     "source_id": A})
    await ap("patch", "add_marker", {"marker_type": "venom", "target_id": A, "value": 1,
                                     "source_id": B})
    await ap("patch", "add_marker", {"marker_type": "poison", "target_id": minions[0],
                                     "source_id": A})
    await ap("patch", "add_marker", {"marker_type": "bounty", "target_id": B, "value": 3,
                                     "source_id": A})
    await ap("patch", "add_marker", {"marker_type": "bounty", "target_id": "nada",
                                     "source_id": A})
    await ap("patch", "remove_marker", {"marker_type": "venom"})
    await ap("patch", "remove_marker", {"marker_type": "venom"})
    await ap("patch", "remove_marker", {"marker_type": "bounty"})

    # Effects.
    await ap("patch", "add_effect", {"effect": effect_payload("eff_e_77", A)})
    await ap("patch", "add_effect", {"effect": effect_payload("eff_e_77", A)})
    await ap("patch", "add_effect", {"effect": effect_payload("eff_e_78", B, duration="THIS_TURN",
                                                              stat_type="DEFENSE", stat_value=-1)})
    await ap("patch", "remove_effect", {"effect_id": "eff_e_77"})
    await ap("patch", "remove_effect", {"effect_id": "eff_e_77"})

    # What only makes sense in the resolution.
    await ap("unstick", "skip_input", {})
    await ap("unstick", "end_turn", {})
    await ap("unstick", "force_actor", {"hero_id": B})
    await ap("unstick", "force_actor", {"hero_id": "hero_ninguem"})

    # Revealing a player: the link goes only to the players.
    await P(family="reveal_player")
    await P(family="reveal_player", args={"hero_id": "hero_ninguem"})
    await t.ov(A, "PROPOSE_OVERRIDE", family="reveal_player", args={"hero_id": B})
    await t.ov(B, "VOTE_OVERRIDE", proposal_id="OPEN", approve=True)
    await t.ov(B, "PROPOSE_OVERRIDE", family="reveal_player", args={"hero_id": A})
    await t.ov(A, "VOTE_OVERRIDE", proposal_id="OPEN", approve=True)

    # The voting: no, cancel, vote out of time, two proposals.
    raw = lambda **kw: t.ov(A, "PROPOSE_OVERRIDE", **kw)  # noqa: E731
    await t.ov(B, "VOTE_OVERRIDE", proposal_id="OPEN", approve=True)
    await raw(family="patch", op="set_gold", args={"hero_id": A, "value": 9})
    await raw(family="patch", op="set_gold", args={"hero_id": A, "value": 8})
    await t.ov(B, "VOTE_OVERRIDE", proposal_id="outra", approve=True)
    await t.ov(B, "CANCEL_OVERRIDE", proposal_id="OPEN")
    await t.ov(B, "VOTE_OVERRIDE", proposal_id="OPEN", approve=False)
    await raw(family="unstick", op="end_turn", args={})
    await t.ov(A, "CANCEL_OVERRIDE", proposal_id="OPEN")
    await raw(family="unstick", op="end_turn", args={})
    await t.ov(B, "VOTE_OVERRIDE", proposal_id="OPEN", approve=False)
    await t.ov(A, "CANCEL_OVERRIDE", proposal_id="OPEN")
    t.close()
    return t


async def fluxo_e_cartas(ref, workdir, full):
    A, B = "hero_arien", "hero_brogan"
    t = OvTable(ref, "fluxo-e-cartas", "forgotten_island", ["Arien"], ["Brogan"], "LONG",
                True, 20261202, workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(A, B, family, op, args)  # noqa: E731
    hx = free_hexes(t)

    # Planning: the resolution starts when both confirm.
    await t.say(A, {"type": "COMMIT_CARD", "card_id": gp.hand0(t, A)})
    await ap("unstick", "skip_input", {})
    await ap("unstick", "abort_action", {})
    await commit_all(t, [B])
    # The open request: touching the table redoes it (the old `request_id` stops holding).
    await ap("patch", "set_gold", {"hero_id": A, "value": 4})
    await ap("patch", "move_entity", {"entity_id": B, "hex": hx[0]})
    await ap("unstick", "force_actor", {"hero_id": B})
    await ap("unstick", "force_actor", {"hero_id": A})
    await ap("unstick", "skip_input", {})
    await ap("unstick", "abort_action", {})
    await ap("unstick", "end_turn", {})
    await t.play_until_planning()

    # The second turn: the first has already been played (`resolved_turn_count` = 1).
    hand = [c.id for c in hero_of(t, A).hand]
    deck = [c.id for c in hero_of(t, A).deck if c.state.value == "DECK"]
    played = [c.id for c in hero_of(t, A).played_cards if c is not None]
    mv = lambda card, zone, **kw: ap("patch", "move_card",  # noqa: E731
                                     {"hero_id": A, "card_id": card, "zone": zone, **kw})
    await mv(hand[0], "discard")
    await mv(hand[0], "hand")
    await mv(hand[1], "deck")
    await mv(hand[1], "hand")
    await mv(hand[2], "played")
    await mv(hand[3], "played", slot=1)
    await mv(hand[3], "played", slot=2)
    await mv(hand[3], "played", slot=1)
    await mv(played[0], "hand")
    await mv(played[0], "played", slot=1)
    await mv(played[0], "played")
    await mv(hand[2], "hand", slot=1)
    await mv(deck[0], "hand")
    await mv(deck[1], "discard")
    await mv(deck[0], "deck")
    await mv("carta_que_nao_existe", "hand")
    await ap("patch", "move_card", {"hero_id": "hero_ninguem", "card_id": hand[0], "zone": "hand"})
    # The card confirmed this turn (`current`) also leaves its place.
    await t.say(A, {"type": "COMMIT_CARD", "card_id": hand[0]})
    await mv(hand[0], "discard")
    await t.say(A, {"type": "COMMIT_CARD", "card_id": hand[0]})

    # Game end by lives, in planning: resolved on the spot; then the game resurrects.
    await ap("patch", "set_life_counters", {"team": "RED", "value": 0})
    await ap("patch", "set_gold", {"hero_id": A, "value": 3})
    await ap("patch", "set_life_counters", {"team": "RED", "value": 0})
    await ap("patch", "set_life_counters", {"team": "BLUE", "value": 2})
    await ap("patch", "set_life_counters", {"team": "RED", "value": 2})
    await ap("unstick", "end_turn", {})
    await t.play_until_planning()

    # Game end in the resolution: the rebuilt stack processes the `TriggerGameOverStep`; then the
    # game comes back (with an actor on turn and with the table looking for the next).
    await commit_all(t, [A, B])
    await ap("patch", "set_life_counters", {"team": "BLUE", "value": 0})
    await ap("patch", "set_life_counters", {"team": "BLUE", "value": 1})
    await ap("patch", "set_life_counters", {"team": "RED", "value": 0})
    await ap("unstick", "force_actor", {"hero_id": B})
    await ap("patch", "set_life_counters", {"team": "RED", "value": 5})
    await t.play_until_planning()
    return t


async def itens(ref, workdir, full):
    A, B = "hero_arien", "hero_brogan"
    t = OvTable(ref, "itens", "forgotten_island", ["Arien"], ["Brogan"], "LONG", True, 20261203,
                workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(A, B, family, op, args)  # noqa: E731
    # Cheat gold for both; a whole round until the upgrade (each hero's first pair).
    for hero in (A, B):
        await t.say(hero, {"type": "CHEATS_GOLD", "hero_id": hero, "amount": 20})
    for _ in range(4):
        await commit_all(t, [A, B])
        await t.play_round()
    items = [(c.color.value, c.tier.value, c.id) for c in hero_of(t, A).deck
             if c.state.value == "ITEM"]
    assert items, "the round did not reach an upgrade"
    color, tier, item_id = items[0]
    sw = lambda hero, c, ti: ap("patch", "swap_item_card",  # noqa: E731
                                {"hero_id": hero, "color": c, "tier": ti})
    await sw(A, color, tier)
    await sw(A, color, tier)
    await sw(A, color, "III")
    await sw(A, "GREEN" if color != "GREEN" else "RED", tier)
    await sw("hero_ninguem", color, tier)
    # The sister in hand, in the discard and the item card that does not leave its place.
    sibling = next(c.id for c in hero_of(t, A).deck
                   if c.color.value == color and c.tier.value == tier and c.state.value != "ITEM")
    await ap("patch", "move_card", {"hero_id": A, "card_id": item_id, "zone": "hand"})
    await ap("patch", "move_card", {"hero_id": A, "card_id": sibling, "zone": "hand"})
    await sw(A, color, tier)
    await ap("patch", "move_card", {"hero_id": A, "card_id": sibling, "zone": "discard"})
    await sw(A, color, tier)
    await ap("patch", "move_card", {"hero_id": A, "card_id": sibling, "zone": "deck"})
    await sw(A, color, tier)
    # The items (each attribute's counter) and an effect that is born from a card.
    for stat, value in (("ATTACK", 3), ("DEFENSE", 1), ("INITIATIVE", 2), ("MOVEMENT", 0),
                        ("RANGE", 2), ("RADIUS", 1)):
        await ap("patch", "set_item", {"hero_id": A, "stat": stat, "value": value})
    card = hero_of(t, A).hand[0].id
    await ap("patch", "add_effect", {"effect": effect_payload("eff_e_90", A, source_card_id=card)})
    await ap("patch", "remove_effect", {"effect_id": "eff_e_90"})
    await ap("patch", "add_effect", {"effect": effect_payload("eff_e_91", B, source_card_id=card)})
    await ap("patch", "add_effect", {"effect": effect_payload("eff_e_92", B, subject_id=A,
                                                              duration="PASSIVE")})
    await commit_all(t, [A, B])
    await t.play_round()
    t.close()
    return t


async def pecas_razzle(ref, workdir, full):
    """Razzle (several pieces): the hero's id counts for the piece only when there is one on the board."""
    R, B = "hero_razzle", "hero_brogan"
    P1, P2 = "hero_razzle_piece_1", "hero_razzle_piece_2"
    t = OvTable(ref, "pecas-razzle", "forgotten_island", ["Razzle"], ["Brogan"], "LONG", True,
                20261205, workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(R, B, family, op, args)  # noqa: E731
    hx = free_hexes(t)
    home = where(t, P1)
    # One piece on the board: the hero's id counts for it, and so does the piece's id.
    await ap("patch", "move_entity", {"entity_id": R, "hex": hx[0]})
    await ap("patch", "move_entity", {"entity_id": P1, "hex": hx[1]})
    await ap("patch", "move_entity", {"entity_id": R, "hex": where(t, B)})
    await ap("patch", "move_entity", {"entity_id": P2, "hex": hx[2]})
    # The second piece comes in: with two, the hero's id is ambiguous (in the three operations).
    await ap("patch", "place_entity", {"entity_id": P2, "hex": hx[2]})
    await ap("patch", "move_entity", {"entity_id": R, "hex": hx[3]})
    await ap("patch", "remove_entity", {"entity_id": R})
    await ap("patch", "place_entity", {"entity_id": R, "hex": hx[3]})
    await ap("patch", "move_entity", {"entity_id": P2, "hex": hx[3]})
    await ap("patch", "place_entity", {"entity_id": "hero_razzle_piece_3", "hex": hx[4]})
    await ap("patch", "place_entity", {"entity_id": "hero_razzle_piece_9", "hex": hx[5]})
    # Back to one piece: the hero's id counts for the one left.
    await ap("patch", "remove_entity", {"entity_id": P1})
    await ap("patch", "move_entity", {"entity_id": R, "hex": hx[4]})
    await ap("patch", "remove_entity", {"entity_id": "hero_razzle_piece_3"})
    await ap("patch", "remove_entity", {"entity_id": R})
    # No piece: ambiguous ("no pieces on board"), and the piece off the board does not move.
    await ap("patch", "move_entity", {"entity_id": R, "hex": hx[5]})
    await ap("patch", "remove_entity", {"entity_id": R})
    await ap("patch", "move_entity", {"entity_id": P1, "hex": hx[5]})
    await ap("patch", "place_entity", {"entity_id": R, "hex": hx[5]})
    # The piece goes back to its origin place and the round is played with it.
    await ap("patch", "place_entity", {"entity_id": P1, "hex": home})
    await commit_all(t, [R, B])
    await t.play_round()
    t.close()
    return t


async def votacao_2x2(ref, workdir, full):
    A, R, B, M = "hero_arien", "hero_rowenna", "hero_brogan", "hero_misa"
    names = {A: "Arien da Silva", M: ""}
    t = OvTable(ref, "votacao-2x2", "forgotten_island", ["Arien", "Rowenna"], ["Brogan", "Misa"],
                "LONG", True, 20261204, workdir, full, hero_names=names)
    prop = lambda who, **kw: t.ov(who, "PROPOSE_OVERRIDE", **kw)  # noqa: E731
    vote = lambda who, yes: t.ov(who, "VOTE_OVERRIDE", proposal_id="OPEN", approve=yes)  # noqa: E731
    gold = lambda v: {"family": "patch", "op": "set_gold", "args": {"hero_id": A, "value": v}}  # noqa: E731
    # The threshold is 3 of 4: one more "yes" is not enough; the vote changes; the third "yes" applies.
    await prop(A, **gold(1))
    await vote(R, True)
    await vote(R, False)
    await vote(R, True)
    await vote(B, True)
    await vote(M, True)
    # Three "no"s make the threshold impossible: refused before everyone votes.
    await prop(B, **gold(2))
    await vote(M, False)
    await vote(A, False)
    await vote(R, False)
    # The proposer cancels; no one else can.
    await prop(R, **gold(3))
    await t.ov(A, "CANCEL_OVERRIDE", proposal_id="OPEN")
    await t.ov(R, "CANCEL_OVERRIDE", proposal_id="OPEN")
    await t.ov(R, "CANCEL_OVERRIDE", proposal_id="OPEN")
    # A flow operation that wins and a board effect refused at the moment of applying.
    await prop(M, family="patch", op="move_entity",
               args={"entity_id": A, "hex": where(t, B)})
    await vote(A, True)
    await vote(B, True)
    await prop(M, family="unstick", op="force_actor", args={"hero_id": R})
    await vote(B, True)
    await vote(R, True)
    # Revealing the link: the player's name (or the hero's) in the summary, the token only to the players.
    for target in (A, M, R):
        await prop(B, family="reveal_player", args={"hero_id": target})
        await vote(M, True)
        await vote(A, True)
    await prop(B, family="reveal_player", args={"hero_id": "hero_ninguem"})
    await prop(B, family="reveal_player", args={"hero_id": R})
    await vote(M, False)
    await vote(A, False)
    await vote(R, False)
    t.close()
    return t


async def efeitos_completos(ref, workdir, full):
    """The `add_effect` with the whole model: Python accepts everything that the `ActiveEffect` has."""
    A, B = "hero_arien", "hero_brogan"
    t = OvTable(ref, "efeitos-completos", "forgotten_island", ["Arien"], ["Brogan"], "LONG",
                True, 20261206, workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(A, B, family, op, args)  # noqa: E731
    hx = free_hexes(t)
    # The token comes from the reserve; the id comes from the global entity counter (`totem_18` on this map).
    totem = str(next(k for ty, ks in t.state.token_pool.items() if ty.value == "totem"
                     for k in ks).id)
    add = lambda eid, source, **kw: ap("patch", "add_effect",  # noqa: E731
                                       {"effect": effect_payload(f"eff_e_{eid}", source, **kw)})

    def scope(shape, **kw):
        return {"scope": {"shape": shape, "affects": "all_units", **kw}}

    # Scopes: line (direction only informational), zone, fixed tile and tile outside the map.
    await add(100, A, **scope("line", range=4, origin_id=A, direction=1))
    await add(101, B, **scope("line", range=3, origin_id=B), stat_type="DEFENSE", stat_value=1)
    await add(102, A, **scope("zone", origin_id=A), stat_type="DEFENSE", stat_value=2)
    await add(103, A, **scope("radius", range=2, origin_hex=hx[0]), stat_type="MOVEMENT",
              stat_value=1)
    await add(104, A, **scope("zone", origin_hex={"q": 50, "r": 50, "s": -100}))
    await add(105, B, **scope("point", origin_hex=where(t, A)), stat_type="INITIATIVE",
              stat_value=3)
    await add(106, A, **scope("adjacent", origin_id=B, origin_hex=where(t, B)))
    # BASIC_ACTION_STAT_BONUS: the same value on all basic actions of whoever is in the scope.
    for eid, stat, value, sc in ((110, "ATTACK", 2, scope("global")),
                                 (111, "MOVEMENT", 1, scope("radius", range=3, origin_id=A)),
                                 (112, "DEFENSE", -1, scope("adjacent", origin_id=B))):
        await add(eid, A, effect_type="basic_action_stat_bonus", stat_type=stat,
                  stat_value=value, **sc)
    # Tied to a token: it survives the duration and leaves with it. The token comes from the reserve.
    await ap("patch", "place_entity", {"entity_id": totem, "hex": hx[1]})
    await add(120, A, token_id=totem, duration="PASSIVE",
              **scope("adjacent", origin_id=totem), stat_type="DEFENSE", stat_value=1)
    await add(122, A, token_id=totem, effect_type="minion_protection",
              duration="THIS_ROUND", sacrifice_origin_token=True,
              protected_minion_types=["MELEE"], **scope("adjacent", origin_id=totem))
    # Topology, Wasp's barrier and named color.
    await add(130, A, effect_type="static_barrier", barrier_radius=2, barrier_origin_id=B,
              **scope("radius", range=3, origin_id=A))
    await add(132, A, effect_type="topology_split", split_axis="q", split_value=0,
              **scope("global", origin_id=A))
    await add(133, A, effect_type="topology_isolation", split_axis="r", split_value=1,
              isolated_hex=where(t, A), **scope("global", origin_id=A))
    await add(135, B, named_color="GOLD", marker_type="venom", **scope("global"))
    await add(136, B, named_color="PURPLE", **scope("global"))
    # Left out of here, because Rust refuses them (Pydantic's text does not reproduce, and the reduced
    # model does not keep): `finishing_steps`, `granted_passive_effect_id`, an id that is not a
    # unit's and a `split_axis` outside q, r and s.
    await ap("patch", "remove_effect", {"effect_id": "eff_e_120"})
    # The effects weigh in the round's computations: requests, values and movements change.
    await commit_all(t, [A, B])
    await t.play_round()
    await ap("patch", "remove_entity", {"entity_id": totem})
    await commit_all(t, [A, B])
    await t.play_round()
    t.close()
    return t


async def efeitos_piso(ref, workdir, full):
    """The `apply_stat_value_only_if_result_at_least` floor of a value effect (`get_computed_stat`):
    only Cordelia (beta hero) uses it, and the override's `add_effect` builds it. The bonus applies if the value already
    summed with it reaches the floor, and the next one checks the previous one's result; what does not reach is
    refused without touching the value. Movement and initiative, with the round played on top: the tile
    requests (the range) and the order of turns weigh the value."""
    A, B = "hero_arien", "hero_brogan"
    t = OvTable(ref, "efeitos-piso", "forgotten_island", ["Arien"], ["Brogan"], "LONG",
                True, 20261208, workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(A, B, family, op, args)  # noqa: E731
    add = lambda eid, source, **kw: ap("patch", "add_effect",  # noqa: E731
                                       {"effect": effect_payload(f"eff_e_{eid}", source, **kw)})
    for eid, stat, value, floor in ((150, "MOVEMENT", 2, -50), (151, "MOVEMENT", -1, 99),
                                    (152, "MOVEMENT", 1, 4), (153, "INITIATIVE", 3, -50),
                                    (154, "INITIATIVE", -2, 20), (155, "INITIATIVE", -3, 1)):
        await add(eid, A, stat_type=stat, stat_value=value,
                  apply_stat_value_only_if_result_at_least=floor)
    t.watch_next = True
    for hero in (A, B):  # a card with movement: the tile request shows the range already summed
        card = next(str(c.id) for c in sorted(hero_of(t, hero).hand, key=lambda c: str(c.id))
                    if "MOVEMENT" in {a.name for a in c.secondary_actions}
                    or c.primary_action.name == "MOVEMENT")
        await t.say(hero, {"type": "COMMIT_CARD", "card_id": card})
    await t.play_round(choose=lambda req: "MOVEMENT" if req["type"] == "CHOOSE_ACTION"
                       and any(o["id"] == "MOVEMENT" for o in req["options"]) else None)
    t.close()
    return t


async def melhoria_sem_opcoes(ref, workdir, full):
    """`ResolveUpgradesStep` with a pending hero and only level III cards in hand: the request comes out with no
    option at all and any answer makes it come out again (only an override builds the case)."""
    A, B = "hero_arien", "hero_brogan"
    t = OvTable(ref, "melhoria-sem-opcoes", "forgotten_island", ["Arien"], ["Brogan"], "LONG",
                True, 20261207, workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(A, B, family, op, args)  # noqa: E731
    for hero in (A, B):
        await t.say(hero, {"type": "CHEATS_GOLD", "hero_id": hero, "amount": 20})
    for _ in range(4):
        await commit_all(t, [A, B])
        await t.play_round(stop_at_upgrade=True)
    assert t.state.pending_upgrades, "the round did not reach the upgrade"
    # Each color of the hand (level I) goes to the discard and the level III one from the deck comes in its place.
    for hero in (A, B):
        h = hero_of(t, hero)
        for color in ("RED", "BLUE", "GREEN"):
            old = next(c.id for c in h.hand if c.color.value == color)
            new = next(c.id for c in h.deck if c.color.value == color and c.tier.value == "III"
                       and c.state.value == "DECK")
            await ap("patch", "move_card", {"hero_id": hero, "card_id": old, "zone": "discard"})
            await ap("patch", "move_card", {"hero_id": hero, "card_id": new, "zone": "hand"})
    # No option: the request comes out the same, and the answer (of a hand card, of whoever should not or
    # meaningless) makes it come out again.
    new = next(c.id for c in hero_of(t, A).hand if c.tier.value == "III")

    async def answer(hero, selection):
        request = t.game.last_result.input_request.to_dict()
        await t.say(hero, {"type": "SUBMIT_INPUT", "request_id": request["request_id"],
                           "selection": selection})

    await answer(A, {"hero_id": A, "card_id": new})
    await answer(A, {"hero_id": A, "card_id": "carta_que_nao_existe"})
    await answer(B, None)
    # An override redoes the request (back with options when a level I card comes back).
    old = next(c.id for c in hero_of(t, A).deck if c.color.value == "RED" and c.tier.value == "I")
    await ap("patch", "move_card", {"hero_id": A, "card_id": old, "zone": "hand"})
    t.close()
    return t


def hex_dict(h):
    return {"q": h.q, "r": h.r, "s": h.s}


def free_neighbors(t, entity):
    """Free neighboring tiles (without terrain or occupant) of a board entity."""
    board = t.state.board
    at = t.state.entity_locations[entity]
    return [h for h in board.get_neighbors(at)
            if board.tiles[h].occupant_id is None and not board.tiles[h].is_terrain]


async def aborto_combate(ref, workdir, full):
    """`_clear_to_pending_combat`: Min defends with Poof (primary defense), the card's mandatory step
    (choosing the Smoke Bomb) already has the token in sight, and an override takes Min out of range
    with the request open. Redone, the step finds no candidate and aborts the action with the combat on the stack:
    the engine discards the reaction work and lets the combat resolve with the chosen defense."""
    B, M = "hero_brogan", "hero_min"
    t = OvTable(ref, "aborto-combate", "forgotten_island", ["Brogan"], ["Min"], "LONG", True,
                20261301, workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(B, M, family, op, args)  # noqa: E731
    hx = free_hexes(t)
    spots = free_neighbors(t, M)
    # The only Smoke Bomb next to Min, and Brogan on the other side, within the attack's range.
    await ap("patch", "place_entity", {"entity_id": "smoke_bomb_1", "hex": hex_dict(spots[0])})
    await ap("patch", "move_entity", {"entity_id": B, "hex": hex_dict(spots[1])})
    await t.say(B, {"type": "COMMIT_CARD", "card_id": "onslaught"})
    await t.say(M, {"type": "COMMIT_CARD", "card_id": "trip_mine"})
    stop = lambda r: r["type"] == "SELECT_UNIT_OR_TOKEN" and r["player_id"] == M  # noqa: E731
    assert await t.play_until(stop, defend="poof"), "the defense did not ask for the bomb"
    at = t.state.entity_locations[M]
    far = next(h for h in hx if abs(h["q"] - at.q) + abs(h["r"] - at.r) >= 8)
    await ap("patch", "move_entity", {"entity_id": M, "hex": far})
    await t.play_until(lambda r: False)
    t.close()
    return t


async def _repeticao_razzle(ref, workdir, full, name, case):
    """`can_repeat_action` of the multi-piece hero with no piece linked (each piece is an independent actor:
    it only denies the repetition if all the pieces on the board are barred). The result only shows up where
    the engine uses it without probing the target: Bain plays We're Not Done Yet! (tier III, put in hand by
    override) and, on the color guess, an override swaps who acts for Razzle. With the guess wrong, the
    `ValidateRepeatStep` asks Razzle: allowed, the table asks "Choose consolation"; denied,
    Bain gets the 2 coins without a question. Cases: `negada` (a REPEAT_PREVENTION covers the three
    pieces), `livre` (covers only the first: the second lets it repeat) and `sem-pecas` (no piece on the
    board: nothing to bar). Votes with three of the four."""
    X, Z, B, A = "hero_bain", "hero_razzle", "hero_brogan", "hero_arien"
    card = "were_not_done_yet"
    pieces = [f"hero_razzle_piece_{i}" for i in (1, 2, 3)]
    t = OvTable(ref, name, "forgotten_island", ["Bain", "Razzle"], ["Brogan", "Arien"], "LONG",
                True, 20261302, workdir, full)

    async def ap(family, op=None, args=None):
        data = {"family": family}
        if op is not None:
            data["op"] = op
        if args is not None:
            data["args"] = args
        await t.ov(X, "PROPOSE_OVERRIDE", **data)
        for voter in (B, A):
            if t.game.pending_override is not None:
                await t.ov(voter, "VOTE_OVERRIDE", proposal_id="OPEN", approve=True)

    def wrong_color(req):
        """An offered color that is not the one of the card the enemy chose."""
        ctx = t.state.execution_context
        victim = t.state.get_hero(ctx["guess_victim"])
        actual = next(c.color.value for c in victim.hand if c.id == ctx["chosen_card"])
        return next(o["id"] for o in req["options"] if o["id"] != actual)

    def choose(req):
        if req["type"] == "CHOOSE_ACTION":
            ids = [o["id"] for o in req["options"]]
            wanted = ("SKILL", "CONFIRM") if req["player_id"] == X else ("HOLD", "CONFIRM")
            return next((i for i in wanted if i in ids), None)
        if req["prompt"] == "Guess the card's color":
            return wrong_color(req)
        if req["prompt"] == "Choose consolation":
            return 2  # the coins: what matters is that the request appeared
        return None

    stop = lambda r: r["prompt"] == "Guess the card's color"  # noqa: E731
    spots = free_neighbors(t, pieces[0])
    await ap("patch", "place_entity", {"entity_id": pieces[1], "hex": hex_dict(spots[0])})
    await ap("patch", "place_entity", {"entity_id": pieces[2], "hex": hex_dict(spots[1])})
    around = free_neighbors(t, X)
    await ap("patch", "move_entity", {"entity_id": B, "hex": hex_dict(around[0])})
    await ap("patch", "move_entity", {"entity_id": A, "hex": hex_dict(around[1])})
    await ap("patch", "move_card", {"hero_id": X, "card_id": card, "zone": "hand"})
    await t.say(X, {"type": "COMMIT_CARD", "card_id": card})
    for hero in (Z, B, A):
        await t.say(hero, {"type": "COMMIT_CARD", "card_id": gp.hand0(t, hero)})
    assert await t.play_until(stop, choose=choose), "Bain did not reach the guess"
    state = t.state
    if case == "sem-pecas":
        for piece in pieces:
            await ap("patch", "remove_entity", {"entity_id": piece})
    else:
        # Bain is the origin: the effect bars the allies (Razzle's pieces) and not her.
        scope = {"shape": "global", "affects": "friendly_units"}
        if case == "livre":
            scope = {"shape": "radius", "range": 0, "affects": "friendly_units",
                     "origin_hex": hex_dict(state.entity_locations[pieces[0]])}
        effect = {"id": "eff_e_901", "source_id": X, "effect_type": "repeat_prevention",
                  "scope": scope, "blocks_enemy_actors": False, "blocks_friendly_actors": True,
                  "duration": "THIS_TURN", "created_at_turn": state.turn,
                  "created_at_round": state.round}
        await ap("patch", "add_effect", {"effect": effect})
    await ap("unstick", "force_actor", {"hero_id": Z})
    asked = []

    def watch(req):
        asked.append(req["prompt"])
        return choose(req)

    await t.play_until(lambda r: False, choose=watch)
    t.close()
    wants = case != "negada"
    assert ("Choose consolation" in asked) == wants, (case, asked)
    return t


async def repeticao_razzle_negada(ref, workdir, full):
    return await _repeticao_razzle(ref, workdir, full, "repeticao-razzle-negada", "negada")


async def repeticao_razzle_livre(ref, workdir, full):
    return await _repeticao_razzle(ref, workdir, full, "repeticao-razzle-livre", "livre")


async def repeticao_razzle_sem_pecas(ref, workdir, full):
    return await _repeticao_razzle(ref, workdir, full, "repeticao-razzle-sem-pecas", "sem-pecas")


async def necromancia_refeita(ref, workdir, full):
    """`RespawnMinionAtHexStep` by lane (`_resolve_lane_bound`): Dodger plays Necromancy next to
    an empty spawn point tile, with two minions of different types in limbo, and answers the
    tile; the next request chooses the minion. An override with that request open redoes it (with the tile
    already stored, and with two candidates the step asks for the minion again); another, which returns one of the
    minions to the board, leaves a single candidate, and the step forgets the tile and offers them again."""
    D, B = "hero_dodger", "hero_brogan"
    t = OvTable(ref, "necromancia-refeita", "forgotten_island", ["Dodger"], ["Brogan"], "LONG",
                True, 20261303, workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(D, B, family, op, args)  # noqa: E731
    state = t.state
    team = next(c for c, tm in state.teams.items() if any(str(h.id) == D for h in tm.heroes))
    zone = {h for z in state.battle_zone_ids() for h in state.board.zones[z].hexes}
    spawns = {sp.location for sp in state.board.spawn_points
              if sp.is_minion_spawn and sp.team == team and sp.location in zone}
    minions = [m for m in state.teams[team].minions if state.entity_locations.get(m.id) in spawns]
    first = next(m for m in minions if free_neighbors(t, str(m.id)))
    other = next(m for m in minions if m.type != first.type)
    beside = free_neighbors(t, str(first.id))[0]
    # The two go to limbo (the first leaves the spawn point empty, next to Dodger).
    await ap("patch", "remove_entity", {"entity_id": str(first.id)})
    await ap("patch", "remove_entity", {"entity_id": str(other.id)})
    await ap("patch", "move_entity", {"entity_id": D, "hex": hex_dict(beside)})
    await ap("patch", "move_card", {"hero_id": D, "card_id": "necromancy", "zone": "hand"})
    await t.say(D, {"type": "COMMIT_CARD", "card_id": "necromancy"})
    await t.say(B, {"type": "COMMIT_CARD", "card_id": gp.hand0(t, B)})

    def choose(req):
        if req["type"] == "CHOOSE_ACTION":
            ids = [o["id"] for o in req["options"]]
            return next((i for i in ("SKILL", "CONFIRM", "HOLD") if i in ids), None)
        return None

    stop = lambda r: r["type"] == "SELECT_OPTION" and "minion" in r["prompt"]  # noqa: E731
    assert await t.play_until(stop, choose=choose), "the step did not ask for the minion"
    await ap("patch", "set_gold", {"hero_id": D, "value": 3})
    free = free_neighbors(t, B)[0]
    await ap("patch", "place_entity", {"entity_id": str(other.id), "hex": hex_dict(free)})
    await t.play_until(lambda r: False, choose=choose)
    t.close()
    return t


async def _torta(ref, workdir, full, name, card, plan, walker=0, wanted=("ATTACK", "MOVEMENT")):
    """Malformed answers to each kind of selection request, in a staged game: Brogan (red, next to
    Arien) plays a card of his put in hand by override, and `plan(t)` answers up to each
    request and runs the battery. The types: `SELECT_NUMBER` (the Throwing Axe's mode),
    `SELECT_UNIT` (the adjacent target), `SELECT_CARD` (the ranged attack's discard) and
    `SELECT_HEX` (the movement's destination). `wanted`: the actions Brogan picks, in order (production's
    menu offers the attack on every card that has one, so a movement card has to ask for the movement)."""
    B, A = "hero_brogan", "hero_arien"
    t = OvTable(ref, name, "forgotten_island", ["Brogan"], ["Arien"], "LONG", True, 20261320,
                workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(B, A, family, op, args)  # noqa: E731
    await ap("patch", "move_card", {"hero_id": B, "card_id": card, "zone": "hand"})
    await ap("patch", "move_entity", {"entity_id": B, "hex": hex_dict(free_neighbors(t, A)[0])})
    await t.say(B, {"type": "COMMIT_CARD", "card_id": card})
    await t.say(A, {"type": "COMMIT_CARD", "card_id": gp.hand0(t, A)})

    def choose(req):
        if req["type"] == "CHOOSE_ACTION":
            ids = [o["id"] for o in req["options"]]
            picks = wanted if req["player_id"] == B else ("HOLD", "CONFIRM")
            return next((i for i in picks if i in ids), None)
        return None

    async def until(tipo, prompt):
        stop = lambda r: r["type"] == tipo and prompt in r["prompt"]  # noqa: E731
        req = await t.play_until(stop, choose=choose)
        assert req, f"{name}: the script did not reach {tipo} {prompt!r}"
        return req

    await plan(t, until, B, walker)
    await t.play_until(lambda r: False, choose=choose)
    t.close()
    return t


async def torta_machado_corpo_a_corpo(ref, workdir, full):
    """`SELECT_NUMBER` (the attack mode) and `SELECT_UNIT` (the adjacent target)."""
    async def plan(t, until, B, walker):
        await until("SELECT_NUMBER", "attack mode")
        assert await t.torta(B, "SELECT_NUMBER", walker=walker) > 20
        await until("SELECT_UNIT", "adjacent unit")
        assert await t.torta(B, "SELECT_UNIT") > 20
    return await _torta(ref, workdir, full, "torta-machado-corpo-a-corpo", "throwing_axe", plan)


async def torta_machado_a_distancia(ref, workdir, full):
    """`SELECT_CARD` (the ranged attack's optional discard)."""
    async def plan(t, until, B, walker):
        await until("SELECT_NUMBER", "attack mode")
        await t.answer(B, 2)
        await until("SELECT_CARD", "discard")
        assert await t.torta(B, "SELECT_CARD") > 20
    return await _torta(ref, workdir, full, "torta-machado-a-distancia", "throwing_axe", plan)


async def torta_movimento(ref, workdir, full):
    """`SELECT_HEX` (the movement destination)."""
    async def plan(t, until, B, walker):
        await until("SELECT_HEX", "")
        assert await t.torta(B, "SELECT_HEX") > 20
    return await _torta(ref, workdir, full, "torta-movimento", "mad_dash", plan, wanted=("MOVEMENT",))


async def efeitos_filtros(ref, workdir, full):
    """The relational filter (`affects`) of an effect in every form: `stats._matches_affects_filter`
    (the value bonuses, with allied and enemy source) and `validation_effects._matches_affects_filter`
    (a global per-turn `target_prevention`, which takes the target out of the attack). Each variant counts for a
    round of moves (first option), with minions in the way."""
    A, B = "hero_arien", "hero_brogan"
    t = OvTable(ref, "efeitos-filtros", "forgotten_island", ["Arien"], ["Brogan"], "LONG",
                True, 20261330, workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(A, B, family, op, args)  # noqa: E731
    t.watch_next = True

    def attack(req):
        if req["type"] == "CHOOSE_ACTION":
            ids = [o["id"] for o in req["options"]]
            return "ATTACK" if "ATTACK" in ids else None
        return None

    variants = ("all_units", "self", "friendly_units", "friendly_heroes", "self_and_friendly_heroes",
                "enemy_units", "enemy_heroes", "all_heroes", "all_minions")
    stats = ("ATTACK", "DEFENSE", "MOVEMENT", "INITIATIVE")
    # The two heroes side by side (the attack action is only offered with a target), and the request left
    # after each move checked (`next`): it is what shows the filter that took the target out.
    await ap("patch", "move_entity", {"entity_id": B, "hex": hex_dict(free_neighbors(t, A)[0])})
    # Value bonus of each filter, with the source on one side and the other, always active.
    for i, affects in enumerate(variants):
        await ap("patch", "add_effect", {"effect": effect_payload(
            f"eff_e_{200 + i}", (A, B)[i % 2], duration="PASSIVE", stat_type=stats[i % 4],
            stat_value=1, scope={"shape": "global", "affects": affects})})
    # A minion next to each hero, so the minions' targets and values enter the computations.
    for hero in (A, B):
        mine = next(str(m.id) for c, tm in t.state.teams.items() for m in tm.minions
                    if m.team != hero_of(t, hero).team
                    and t.state.entity_locations.get(m.id) is not None)
        spot = free_neighbors(t, hero)[0]
        await ap("patch", "move_entity", {"entity_id": mine, "hex": hex_dict(spot)})
    for i, affects in enumerate(variants):
        eid = f"eff_e_{300 + i}"
        await ap("patch", "add_effect", {"effect": effect_payload(
            eid, (B, A)[i % 2], effect_type="target_prevention", duration="PASSIVE",
            restrictions=["ATTACK"], stat_type=None, stat_value=0,
            scope={"shape": "global", "affects": affects})})
        # The two side by side and an attack card in each one's hand, for the action to be offered
        # (or taken out by the filter) in every variant.
        await ap("patch", "move_entity", {"entity_id": B, "hex": hex_dict(free_neighbors(t, A)[0])})
        for hero in (A, B):
            h = hero_of(t, hero)
            card = next((c for c in [*h.hand, *h.discard_pile, *h.played_cards, *h.deck] if c is not None
                         and c.primary_action.value == "ATTACK"), h.hand[0])
            if card not in h.hand:
                await ap("patch", "move_card", {"hero_id": hero, "card_id": card.id, "zone": "hand"})
            await t.say(hero, {"type": "COMMIT_CARD", "card_id": card.id})
        await t.play_round(choose=attack)
        await ap("patch", "remove_effect", {"effect_id": eid})
    t.close()
    return t


async def _torta_numero(ref, workdir, full, name, walker):
    """`SELECT_NUMBER` with another answer that Python's `int()` accepts at the end of the battery: the decimal
    `1.5`, the integer written as a decimal `2.0` and the text with spaces `" 1 "`."""
    async def plan(t, until, B, walker):
        await until("SELECT_NUMBER", "attack mode")
        assert await t.torta(B, "SELECT_NUMBER", walker=walker) > 20
    return await _torta(ref, workdir, full, name, "throwing_axe", plan, walker)


async def torta_numero_decimal(ref, workdir, full):
    return await _torta_numero(ref, workdir, full, "torta-numero-decimal", 1)


async def torta_numero_decimal_inteiro(ref, workdir, full):
    return await _torta_numero(ref, workdir, full, "torta-numero-decimal-inteiro", 2)


async def torta_numero_texto_com_espacos(ref, workdir, full):
    return await _torta_numero(ref, workdir, full, "torta-numero-texto-com-espacos", 5)


async def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--out", required=True, type=Path)
    ap.add_argument("--full", type=int, default=0, metavar="N",
                    help="records the whole `STATE_UPDATE` of the first N override steps")
    ap.add_argument("--only", help="only this game")
    a = ap.parse_args()
    import goa2
    ref = goa2.__file__.rsplit("/src/", 1)[0]
    register_all_effects()
    a.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as workdir:
        for make in (valores_e_tabuleiro, fluxo_e_cartas, itens, pecas_razzle, votacao_2x2,
                     efeitos_completos, efeitos_piso, melhoria_sem_opcoes, aborto_combate,
                     repeticao_razzle_negada, repeticao_razzle_livre,
                     repeticao_razzle_sem_pecas, necromancia_refeita,
                     torta_machado_corpo_a_corpo, torta_machado_a_distancia, torta_movimento,
                     torta_numero_decimal, torta_numero_decimal_inteiro,
                     torta_numero_texto_com_espacos, efeitos_filtros):
            name = make.__name__.replace("_", "-")
            if a.only and a.only != name:
                continue
            table = await make(ref, workdir, a.full)
            path = table.write(a.out)
            errors = sum(1 for s in table.steps if s.get("error"))
            print(f"{path.name}: {len(table.steps)} steps, {errors} errors, "
                  f"{len(table.recorder.records) - 1} records in the log")


if __name__ == "__main__":
    asyncio.run(main())
