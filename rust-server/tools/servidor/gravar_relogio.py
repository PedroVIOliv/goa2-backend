"""Records the game clock of the reference engine, for the F6 check.

Without bringing up a server and **without waiting real time**: the time is a variable (`time.time_ns` is
swapped for it), and each step says at which instant it happens. The messages go through the
**real handlers** of `goa2/server/ws.py` over a `ManagedGame` built by hand, with what the
`ws.py` loop does around them redone with its same functions (`prepare_timed_mutation`,
`client_decision_timed_out`, the merge of the `TIMER_EXPIRED`, `finalize_timed_mutation`, the raised
error that still warns everyone of the `TIMER_EXPIRED`). The deadline that the `_deadline_worker` waits for is
recorded (`due`, the instant in ms) and the `deadline` step runs its body at the scheduled time.

The clock's random choices (planning card with no hand chosen, an option of a request without
`HOLD`/`SKIP`/`PASS`, the Level Up upgrade) come from a **scripted** draw (the walker's seed),
and each one is recorded (`choices`: `[index, size]`), for Rust to repeat the same
choice. Python's drawn ids (`request_id`) become `"ID"` on both sides.

Each game is a `.jsonl` file: the first line is the creation (`setup`, with the `time_control`) and
each following line is a step (`n`, `at`, `kind`, `hero`, `msg`, `raised`, `reply`, `updates`,
`digest`, `log`, `due`, `choices`, `clock`):

- `kind`: `say` (a message from `hero` at `at`) or `deadline` (the single deadline expired at `at`);
- `updates`: per recipient (each hero in the table's order and `spectator`), `[raw CRC, canonical CRC]`
  of the `STATE_UPDATE`, with the **whole view**, including `time_control` and `clock` (the time is the
  recorded one, so the clock comes out byte-for-byte equal). `--full N` records the first N whole;
- `due`: the instant (ms) at which the single deadline that the step left armed expires, or `null`;
- `clock`: the clock's `status` and the active `kind` after the step (for the coverage summary);
- the rest as in `gravar_prejogo.py`.

Usage (from the root of this repo, with the reference's Python):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/servidor/gravar_relogio.py \\
      --out tests/fixtures/relogio
  gzip -f tests/fixtures/relogio/*.jsonl

The games:
- `um-contra-um`: Arien against Brogan, short clock, deadlines expiring and legal and illegal moves;
- `dois-contra-dois`: four heroes, suspension for inactivity after 1 automatic turn,
  team requests and gold cheat;
- `so-aviso`: a clock that only warns (`enforce_timeouts` false): nobody decides for anybody;
- `emmitt-contra-brogan`: Emmitt at level 8 (ultimate on: two cards per turn) against
  Brogan, deadline expired on the first and on the second card, `FINISH_PLANNING` and `UNCOMMIT_CARD`;
- `tempo-zero`: zeroed allocations, the whole game falls into chained automatic decisions.
"""

import argparse
import asyncio
import json
import random
import sys
import tempfile
import time
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "conferencia"))
import gravar_prejogo as gp  # noqa: E402
import trace_games as tg  # noqa: E402
from automata.runtime.effects import register_all_effects  # noqa: E402
from goa2.domain.time_control import (  # noqa: E402
    ClockStatus,
    TimeControlConfig,
    milliseconds_until_next_exhaustion,
)
from goa2.engine.session import GameSession  # noqa: E402
from goa2.engine.setup import GameSetup  # noqa: E402
from goa2.server import time_control as tc  # noqa: E402
from goa2.server import ws  # noqa: E402
from goa2.server.registry import ManagedGame  # noqa: E402
from goa2.server.replay import ReplayRecorder  # noqa: E402
from goa2.server.visibility import events_for_viewer  # noqa: E402
from pydantic_core import to_json  # noqa: E402

FAKE = [0]  # the time, in ms
time.time_ns = lambda: FAKE[0] * 1_000_000  # noqa: E731


class Scripted:
    """The scripted `random.SystemRandom`: draws by the walker's seed and records."""

    def __init__(self, source, sink):
        self.source = source
        self.sink = sink

    def choice(self, seq):
        i = self.source.randrange(len(seq))
        self.sink.append([i, len(seq)])
        return seq[i]


def blank(message):
    """The pre-game's `without_request_id`, plus the clock's ids: the `request_id` of the
    `TIMER_EXPIRED` and the active request's one in the view."""
    message = gp.without_request_id(message)
    if not isinstance(message, dict):
        return message
    message = dict(message)
    if isinstance(message.get("events"), list):
        message["events"] = [blank_event(e) for e in message["events"]]
    view = message.get("view")
    if isinstance(view, dict) and isinstance(view.get("clock"), dict):
        clock = dict(view["clock"])
        if isinstance(clock.get("active"), dict) and clock["active"].get("request_id"):
            clock["active"] = {**clock["active"], "request_id": "ID"}
        message["view"] = {**view, "clock": clock}
    return message


def blank_event(event):
    meta = event.get("metadata") if isinstance(event, dict) else None
    if isinstance(meta, dict) and meta.get("request_id"):
        return {**event, "metadata": {**meta, "request_id": "ID"}}
    return event


def blank_records(records):
    out = []
    for r in records:
        if r.get("request_id"):
            r = {**r, "request_id": "ID"}
        out.append(r)
    return out


class Rig:
    def __init__(self, ref, name, red, blue, game_type, cheats, seed, config, workdir, full,
                 levels=None):
        self.name = name
        self.config = config
        self.setup = {"map": "forgotten_island", "red": red, "blue": blue,
                      "game_type": game_type, "cheats": cheats, "seed": seed,
                      "time_control": config}
        state = GameSetup.create_game(
            f"{ref}/{gp.REF_MAPS}/forgotten_island.json", red, blue, cheats, game_type,
            seed=seed, time_control=TimeControlConfig(**config))
        if levels:
            # The level enters on both sides the same way: the fixture records it in `setup.levels` and the
            # Rust test puts it in `HeroState::level` right after creating the game.
            self.setup["levels"] = levels
            for team in state.teams.values():
                for hero in team.heroes:
                    if str(hero.id) in levels:
                        hero.level = levels[str(hero.id)]
        self.session = GameSession(state)
        self.heroes = [str(h.id) for t in state.teams.values() for h in t.heroes]
        tokens = {f"token_{h}": h for h in self.heroes}
        self.game = ManagedGame(
            game_id=f"relogio_{name}", session=self.session, player_tokens=tokens,
            spectator_token="token_spectator",
            hero_to_token={h: t for t, h in tokens.items()})
        self.game.ws_connections = {t: SimpleNamespace() for t in tokens}
        self.game.spectator_ws_connections = {0: SimpleNamespace()}
        self.game.replay_recorder = ReplayRecorder(self.game.game_id, workdir)
        self.recorder = self.game.replay_recorder
        self.recorder.record_setup(
            map_name="forgotten_island", red_heroes=red, blue_heroes=blue,
            game_type=game_type, cheats=cheats, seed=seed,
            time_control=state.time_control, rules_version=state.rules_version)
        self.registry = SimpleNamespace(save_game=lambda game_id: None)
        self.steps = []
        self.n = 0
        self.full = full
        self.due = None  # when the armed deadline expires (ms), or None
        self.choices = []
        self.walker = random.Random(seed)
        # The single deadline: instead of a task that sleeps, it stores how long it would wait.
        tc.schedule_deadline = self.schedule
        random.SystemRandom = lambda: Scripted(self.walker, self.choices)

    def schedule(self, game, registry):
        clock = game.session.state.clock
        delay = None if clock is None else milliseconds_until_next_exhaustion(clock)
        self.due = None if delay is None else FAKE[0] + delay

    @property
    def state(self):
        return self.session.state

    def updates_for(self, events, author=None, client_action_id=None):
        """The sends to each recipient, as `ws.py` captures them."""
        game = self.game
        board = ws._build_board_view(self.state)
        updates, token = [], None
        if author is not None:
            token = game.hero_to_token[author]
            updates.append(ws._capture_player_update(
                game, token, events, board_view=board, client_action_id=client_action_id))
        updates += ws._capture_broadcast(game, events, board_view=board, exclude_token=token)
        by_name = {}
        for tok, _, message in updates:
            name = game.player_tokens.get(tok, "spectator") if tok else "spectator"
            by_name[name] = blank(message)
        order = [*self.heroes, "spectator"]
        out = {"updates": {k: gp.crc_pair(by_name[k]) for k in order}}
        if len(self.steps) < self.full:
            out["full"] = {k: json.loads(to_json(by_name[k])) for k in order}
        return out

    def finish_step(self, step, before):
        state = self.state
        clock = state.clock
        step["digest"] = tg.digest(state)
        step["log"] = blank_records([{k: v for k, v in r.items() if k != "ts"}
                                     for r in self.recorder.records[before:]])
        step["due"] = self.due
        step["choices"] = list(self.choices)
        step["clock"] = {"status": clock.status.value,
                         "kind": clock.active_kind.value if clock.active_kind else None}
        self.choices.clear()
        self.steps.append(step)
        return step

    async def say(self, hero, msg, at):
        FAKE[0] = at
        self.n += 1
        n = self.n
        game = self.game
        sent = {**msg, "client_action_id": f"a{n}"}
        stored = dict(sent)
        if sent["type"] == "SUBMIT_INPUT" and sent.get("request_id") == "CURRENT":
            sent["request_id"] = game.last_result.input_request.id
        elif sent["type"] == "SUBMIT_INPUT":
            stored["request_id"] = sent["request_id"]
        before = len(self.recorder.records)
        msg_type = sent["type"]
        timer_events, raised, lost = [], False, False
        step = {"n": n, "at": at, "kind": "say", "hero": hero, "msg": stored}
        handlers = {
            "COMMIT_CARD": lambda: ws._handle_commit_card(game, hero, sent),
            "PASS_TURN": lambda: ws._handle_pass_turn(game, hero),
            "UNCOMMIT_CARD": lambda: ws._handle_uncommit_card(game, hero),
            "FINISH_PLANNING": lambda: ws._handle_finish_planning(game, hero),
            "SUBMIT_INPUT": lambda: ws._handle_submit_input(game, hero, sent),
            "CHEATS_GOLD": lambda: ws._handle_cheats_gold(game, hero, sent),
            "SET_READY": lambda: ws._handle_set_ready(game, hero, sent),
        }
        try:
            if msg_type != "SET_READY":
                timer_events = tc.prepare_timed_mutation(game, registry=self.registry)
            request_id = str(sent.get("request_id", "")) if msg_type == "SUBMIT_INPUT" else None
            lost = msg_type in {"SUBMIT_INPUT", "COMMIT_CARD", "UNCOMMIT_CARD", "PASS_TURN",
                                "FINISH_PLANNING"} and tc.client_decision_timed_out(
                timer_events, hero_id=hero, request_id=request_id)
            try:
                if lost:
                    reply = {"type": "ERROR", "detail": "Decision already timed out"}
                else:
                    reply = await handlers[msg_type]()
            except BaseException:
                tc.finalize_timed_mutation(game, self.registry)
                raise
            timer_dicts = [e.model_dump() for e in timer_events]
            if timer_dicts and reply.get("type") == "ACTION_RESULT":
                reply = {**reply, "events": [*timer_dicts, *reply.get("events", [])]}
            if not lost:
                tc.finalize_timed_mutation(game, self.registry)
            sender = reply
            if reply.get("type") == "ACTION_RESULT":
                sender = {**reply, "events": events_for_viewer(
                    reply.get("events", []), self.state, hero)}
            sender = {**sender, "client_action_id": f"a{n}"}
            broadcast_events = reply.get("events") or timer_dicts
            step["reply"] = json.loads(to_json(blank(sender)))
            step.update(self.updates_for(broadcast_events, hero, f"a{n}"))
        except gp.RAISED as exc:
            raised = True
            step["reply"] = {"type": "ERROR", "detail": str(exc)}
            if timer_events:
                step.update(self.updates_for([e.model_dump() for e in timer_events]))
        step["raised"] = raised
        return self.finish_step(step, before)

    async def deadline(self, at):
        FAKE[0] = at
        self.n += 1
        before = len(self.recorder.records)
        game = self.game
        emitted = tc.apply_due_timeouts(game, tc.now_ms())
        game.session.state.clock.last_settled_at_ms = tc.now_ms()
        step = {"n": self.n, "at": at, "kind": "deadline", "raised": False}
        step.update(self.updates_for([e.model_dump() for e in emitted] if emitted else None))
        step["timer_events"] = len(emitted)
        tc.schedule_deadline(game, self.registry)
        return self.finish_step(step, before)

    def write(self, directory):
        path = Path(directory) / f"{self.name}.jsonl"
        with open(path, "w") as f:
            f.write(json.dumps({"setup": self.setup, "heroes": self.heroes},
                               separators=(",", ":")) + "\n")
            for step in self.steps:
                f.write(json.dumps(step, separators=(",", ":"), ensure_ascii=False) + "\n")
        return path


def upgrade_selection(request, state, walker):
    """A legal upgrade for a hero with a pending upgrade."""
    heroes = [str(h) for h in state.pending_upgrades]
    hero = heroes[walker.randrange(len(heroes))]
    options = request.context["players"][hero]["options"]
    pairs = [c for o in options for c in o["pair"]]
    return hero, {"hero_id": hero, "card_id": pairs[walker.randrange(len(pairs))]}


def planning_pending(state):
    """Heroes that have not yet closed planning (including the two-card one, with the second
    open)."""
    from goa2.domain.models.enums import GamePhase
    from goa2.engine.phases import planning_open_for_second_card

    if state.phase != GamePhase.PLANNING:
        return []
    done = {str(h) for h in state.pending_inputs}
    return [str(h.id) for t in state.teams.values() for h in t.heroes
            if (str(h.id) not in done and h.hand)
            or planning_open_for_second_card(state, h.id)]


async def walk(rig, steps, idle=()):
    """A walker with a seed: waits for the deadline, plays, errs, asks for ready. In the `idle` steps
    nobody plays (only the deadline expires and there are messages out of place): that is what suspends the game for
    inactivity when `automatic_turn_limit` is greater than zero."""
    from goa2.domain.models.enums import GamePhase

    walker = rig.walker
    t = 1000
    game, state = rig.game, rig.state
    covered = {}
    for index in range(steps):
        state = rig.state
        if state.phase == GamePhase.GAME_OVER and state.clock.status == ClockStatus.FINISHED:
            break
        clock = state.clock
        t_before = t
        if clock.status != ClockStatus.RUNNING:
            # Waiting, suspended or paused: a move is refused and then everyone marks ready.
            if walker.random() < 0.4:
                hero = rig.heroes[walker.randrange(len(rig.heroes))]
                t += walker.randint(10, 400)
                await rig.say(hero, {"type": "COMMIT_CARD", "card_id": "nenhuma"}, t)
            if walker.random() < 0.15:
                hero = rig.heroes[0]
                t += 50
                await rig.say(hero, {"type": "SET_READY", "ready": "yes"}, t)
            for hero in rig.heroes:
                if hero in clock.ready_hero_ids and walker.random() < 0.8:
                    continue
                t += walker.randint(20, 600)
                await rig.say(hero, {"type": "SET_READY", "ready": True}, t)
                if walker.random() < 0.15:
                    t += 30
                    await rig.say(hero, {"type": "SET_READY", "ready": False}, t)
            continue

        roll = walker.random()
        armed = None if rig.due is None else max(0, rig.due - t)
        if index in idle:
            roll = 0.0 if walker.random() < 0.9 else 0.95
        if roll < 0.28 and armed is not None:
            t += armed + walker.choice([0, 0, 0, 1, 250])
            step = await rig.deadline(t)
            # After an automatic card, planning cannot be undone.
            locked = [h for h, p in rig.state.clock.players.items() if p.planning_locked_by_timeout]
            if locked and rig.state.phase == GamePhase.PLANNING and walker.random() < 0.7:
                t += walker.randint(5, 200)
                await rig.say(locked[walker.randrange(len(locked))],
                              {"type": "UNCOMMIT_CARD"}, t)
        elif roll < 0.9:
            # A legal move: the planning owner or the open request's.
            dt = walker.randint(40, 2600)
            if armed is not None and walker.random() < 0.8:
                dt = min(dt, max(1, armed - 1))
            t += dt
            request = game.last_result.input_request if game.last_result else None
            pending = planning_pending(state)
            if state.phase == GamePhase.PLANNING and pending:
                hero = pending[walker.randrange(len(pending))]
                hand = next(h for team in state.teams.values() for h in team.heroes
                            if str(h.id) == hero).hand
                second_open = hero in {str(h) for h in state.pending_inputs}
                if second_open:
                    # The first card is already confirmed (two-card hero): finish,
                    # unconfirm or confirm the second.
                    roll = walker.random()
                    if roll < 0.4 or not hand:
                        step = await rig.say(hero, {"type": "FINISH_PLANNING"}, t)
                    elif roll < 0.55:
                        step = await rig.say(hero, {"type": "UNCOMMIT_CARD"}, t)
                    else:
                        card = hand[walker.randrange(len(hand))].id
                        step = await rig.say(hero, {"type": "COMMIT_CARD", "card_id": card}, t)
                elif walker.random() < 0.15 and len(pending) > 0:
                    step = await rig.say(hero, {"type": "UNCOMMIT_CARD"}, t)
                else:
                    card = hand[walker.randrange(len(hand))].id
                    step = await rig.say(hero, {"type": "COMMIT_CARD", "card_id": card}, t)
            elif request is not None:
                req = request.to_dict()
                if req["type"] == "UPGRADE_PHASE":
                    hero, selection = upgrade_selection(request, state, walker)
                    step = await rig.say(hero, {"type": "SUBMIT_INPUT",
                                                "request_id": "CURRENT",
                                                "selection": selection}, t)
                else:
                    who = game.current_responder
                    if req["type"] == "CHOOSE_ACTOR":
                        who = req["player_ids"][0]
                    elif who.startswith("team:"):
                        # A team request: any hero of the team answers.
                        mates = [str(h.id) for team in state.teams.values()
                                 for h in team.heroes if h.team.value == who[5:]]
                        who = mates[walker.randrange(len(mates))]
                    options = request_options(req, walker)
                    step = await rig.say(who, {"type": "SUBMIT_INPUT", "request_id": "CURRENT",
                                               "selection": options}, t)
            else:
                # Nothing to decide (planning closed, phase changing): a useless unconfirmation.
                hero = rig.heroes[walker.randrange(len(rig.heroes))]
                step = await rig.say(hero, {"type": "UNCOMMIT_CARD"}, t)
        else:
            # A message out of place.
            t += walker.randint(5, 300)
            hero = rig.heroes[walker.randrange(len(rig.heroes))]
            msg = walker.choice([
                {"type": "SET_READY", "ready": True},
                {"type": "FINISH_PLANNING"},
                {"type": "PASS_TURN"},
                {"type": "UNCOMMIT_CARD"},
                {"type": "SUBMIT_INPUT", "request_id": "0" * 32, "selection": "x"},
                {"type": "CHEATS_GOLD", "hero_id": hero, "amount": 1},
                {"type": "SET_READY"},
            ])
            step = await rig.say(hero, msg, t)
        assert t >= t_before
        last = rig.steps[-1]
        key = (last["clock"]["status"], last["clock"]["kind"])
        covered[key] = covered.get(key, 0) + 1
    return covered


def request_options(req, walker):
    """A legal choice of the request (the same criterion as `gravar_prejogo.pick`, but drawn)."""
    kind = req["type"]
    if kind in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN", "SELECT_NUMBER", "SELECT_CARD", "SELECT_HEX"):
        opts = req["valid_options"]
    elif kind in ("CHOOSE_ACTION", "SELECT_OPTION", "SELECT_CARD_OR_PASS"):
        opts = [o["id"] for o in req["options"]]
    elif kind == "CONFIRM_PASSIVE":
        opts = req["options"]
    elif kind == "CHOOSE_ACTOR":
        opts = req["player_ids"]
    elif kind == "CHOOSE_RESPAWN":
        opts = req.get("options") or req.get("valid_hexes")
    elif kind == "CHOOSE_RESPAWN_HEX":
        opts = req["valid_hexes"]
    else:
        raise ValueError(f"request type with no rule: {kind}")
    return opts[walker.randrange(len(opts))]


SCENARIOS = {
    "um-contra-um": dict(
        red=["Arien"], blue=["Brogan"], game_type="QUICK", cheats=False, seed=20261201, steps=420,
        config=dict(planning_allowance_seconds=6, resolution_allowance_seconds=8,
                    initiative_bonus_seconds=2, response_grant_seconds=4,
                    initial_time_bank_seconds=8, time_bank_increment_seconds=3,
                    max_time_bank_seconds=20, upgrade_allowance_seconds=10,
                    automatic_turn_limit=0, enforce_timeouts=True)),
    "dois-contra-dois": dict(
        red=["Arien", "Rowenna"], blue=["Brogan", "Misa"], game_type="LONG", cheats=True,
        seed=20261202, steps=560, idle=range(150, 230),
        config=dict(planning_allowance_seconds=5, resolution_allowance_seconds=6,
                    initiative_bonus_seconds=1, response_grant_seconds=3,
                    initial_time_bank_seconds=4, time_bank_increment_seconds=2,
                    max_time_bank_seconds=9, upgrade_allowance_seconds=6,
                    automatic_turn_limit=1, enforce_timeouts=True)),
    "so-aviso": dict(
        red=["Arien"], blue=["Brogan"], game_type="QUICK", cheats=False, seed=20261203, steps=300,
        config=dict(planning_allowance_seconds=3, resolution_allowance_seconds=3,
                    initiative_bonus_seconds=1, response_grant_seconds=2,
                    initial_time_bank_seconds=2, time_bank_increment_seconds=1,
                    max_time_bank_seconds=5, upgrade_allowance_seconds=3,
                    automatic_turn_limit=2, enforce_timeouts=False)),
    "emmitt-contra-brogan": dict(
        red=["Emmitt"], blue=["Brogan"], game_type="QUICK", cheats=False, seed=20261205,
        steps=420, levels={"hero_emmitt": 8},
        config=dict(planning_allowance_seconds=6, resolution_allowance_seconds=8,
                    initiative_bonus_seconds=2, response_grant_seconds=4,
                    initial_time_bank_seconds=8, time_bank_increment_seconds=3,
                    max_time_bank_seconds=20, upgrade_allowance_seconds=10,
                    automatic_turn_limit=0, enforce_timeouts=True)),
    "tempo-zero": dict(
        red=["Arien", "Rowenna"], blue=["Brogan", "Misa"], game_type="QUICK", cheats=False,
        seed=20261204, steps=360,
        config=dict(planning_allowance_seconds=0, resolution_allowance_seconds=0,
                    initiative_bonus_seconds=0, response_grant_seconds=0,
                    initial_time_bank_seconds=0, time_bank_increment_seconds=0,
                    max_time_bank_seconds=0, upgrade_allowance_seconds=0,
                    automatic_turn_limit=0, enforce_timeouts=True)),
}


async def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--full", type=int, default=0)
    ap.add_argument("--only")
    args = ap.parse_args()
    ref = str(Path(gp.__file__).resolve().parents[0])  # only for the map path below
    import goa2

    ref = str(Path(goa2.__file__).resolve().parents[2])
    register_all_effects()
    Path(args.out).mkdir(parents=True, exist_ok=True)
    for name, sc in SCENARIOS.items():
        if args.only and name != args.only:
            continue
        with tempfile.TemporaryDirectory() as workdir:
            rig = Rig(ref, name, sc["red"], sc["blue"], sc["game_type"], sc["cheats"],
                      sc["seed"], sc["config"], workdir, args.full, sc.get("levels"))
            covered = await walk(rig, sc["steps"], sc.get("idle", ()))
            path = rig.write(args.out)
        kinds = {}
        for step in rig.steps:
            for r in step["log"]:
                if r["type"] == "timer_timeout":
                    key = r["action"]
                    kinds[key] = kinds.get(key, 0) + 1
        print(f"{name}: {len(rig.steps)} steps, {path}")
        print("  clock (status, kind):", dict(sorted(covered.items(), key=str)))
        print("  automatic decisions:", kinds)


if __name__ == "__main__":
    asyncio.run(main())
