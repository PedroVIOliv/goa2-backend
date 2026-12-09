"""Recorder of games from the reference engine, for Rust's rule parity check.

Plays games with a random player and records, at each decision, the state summary, what the
engine offered (in canonical order, so that the internal order of Python's sets does not count)
and what was chosen. Rust redoes the game following the same choices and has to arrive at the
same offers and the same summaries, decision by decision.

Each game also carries the resume points (`points`): full snapshots of the state at
empty-stack moments (the start of each turn and the end of turn 4), so Rust can check
each stretch of the game alone (`snapshot` below, `src/engine/snapshot.rs` in Rust).

What the frontend receives (`docs/pesquisa/contrato-frontend.md`, sections 5 and 6) is also recorded:

- `events` (at every decision, and in `end`): the `GameEvent`s the engine emitted since the previous
  decision was applied until this one was requested, complete and in the order they came out. They include
  those of steps that aborted and those that come out along with the request. `end.events` are those that
  came after the last decision (the end of the game). Origin: `process_stack`
  (`goa2/engine/handler.py`) gathers the `StepResult.events` of each step, including those of
  aborted ones; `GameSession._build_result` (`goa2/engine/session.py`) puts them in
  `SessionResult.events`; the server (`goa2/server/ws.py`, `routes_games.py`) sends them with
  `ev.model_dump()`. The recorder spies on `_build_result` (see `main`), so what stays here is
  the `SessionResult.events` of each command, before `events_for_viewer` (the per-player
  hidden-information filter). Format: `model_dump(mode="json")`, the same as on the wire.
- `request` (in `input` decisions): `InputRequest.to_dict()`, what the server sends to the
  player (`input_request_for_viewer`, before limiting `UPGRADE_PHASE` to the player), with the
  `prompt`. Without `request_id`: it is the harness's (`harness-request-N`), not the rule's. `can_rollback`
  never appears: the harness creates the session without undo snapshots (`create_rollback_snapshots=
  False`), and the live server turns the mark on in the requests of the turn's owner. The canonical
  `options` alongside remain as they always were.

`token_state` (at each resume point): `{id: [owner or null, is_immune_to_enemy_actions, is_facedown,
is_passable]}` of each token in the `token_pool`. With it Rust loads the snapshot with a token on the board
(`src/engine/snapshot.rs: load_tokens`); without it the point was skipped.

`--views` records the per-player view (`docs/pesquisa/servidor-rust.md`, section 4.3). At each decision,
`vh: [raw, canonical]`: each is the list of CRC-32s, one per recipient (each hero in the
table's order and then the spectator), of the message it would receive: `{view, input_request (if it receives),
awaiting_input, events (if any, already filtered)}`, built as the server builds it
(`goa2/server/ws.py: _build_state_update`), with the clock at a fixed instant and without `request_id`.
"Raw" is the JSON as it goes on the wire (`pydantic_core.to_json`); "canonical" is the same with the keys
sorted (`json.dumps(sort_keys=True)`). `--views-full N` also records, every N decisions
(at 0, N, 2N...), `vf`: the whole message of each recipient, so `cargo test` shows
the field-by-field difference without Python; `--views-full-games K` limits that to the K first
games of the run. `dump_view.py` prints the views of any decision.

Each game also carries `coverage`: what Python executed in it (hooks and steps of each
card effect, step and filter classes; see `medir_cobertura.py`), for
`cobertura.py` and `gravar_cobertura.py`. Rust does not read this field. `--no-coverage` turns it off.

`--agent primary` plays with the variant that prefers the card's primary action (90% of the time) and
almost never skips what can be skipped. `--agent close` does the same and, when choosing a tile, goes
(80% of the time) to the nearest to an enemy hero; `--agent group`, to the nearest to an
ally (without an ally, to an enemy). Bringing the heroes together is what makes the effects that depend on
an adjacent hero or on the radius run. The default (`random`) is the usual `RandomAgent`.

Usage (from the root of this repo, with the reference's Python; `regravar_fixtures.py` runs them all):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/trace_games.py \
      --red Arien --blue Brogan --seeds 1-3 --out tests/fixtures/traces/arien-brogan.jsonl
  gzip -f tests/fixtures/traces/arien-brogan.jsonl

`setups.jsonl.gz` are creations only (`--max-rounds 0`, seeds 1-4), concatenated in order:
  --map across_the_river --red Arien,Wasp,Garrus,Bain --blue Tigerclaw,Brogan,Silverarrow,Whisper
  --map forgotten_island --red Arien,Wasp,Garrus --blue Tigerclaw,Brogan,Silverarrow
  --map magma_and_ice --red Arien,Wasp,Garrus,Bain,Gydion
                      --blue Tigerclaw,Brogan,Silverarrow,Whisper,Takahide
  --map narrow_passages --red Bain,Whisper --blue Min,Misa --game-type QUICK
  --map vexing_cliffs --red Arien,Wuk --blue Brogan,Tali --game-type QUICK
  --map vexing_cliffs_v2 --red Snorri --blue Ursafar --game-type QUICK
"""

import argparse
import json
import random
import time
import zlib

import medir_cobertura  # next to this file
from automata.harness.game_runner import continue_game
from automata.agents.contracts import PlanningDecision
from automata.runtime.effects import register_all_effects
from goa2.domain.input import selection_value
from goa2.domain.models.base import Turret
from goa2.domain.models.unit import HeroPiece
from goa2.engine.session import GameSession
from goa2.engine.setup import GameSetup
from pydantic_core import to_json, to_jsonable_python

REF_MAPS = "src/goa2/data/maps"


def canon(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":"))


def card_id(c):
    return None if c is None else str(c.id)


def digest(state):
    """Summary of the state that Rust has to reproduce."""
    heroes = {}
    for team in state.teams.values():
        for h in team.heroes:
            heroes[str(h.id)] = {
                "hand": sorted(card_id(c) for c in h.hand),
                "discard": sorted(card_id(c) for c in h.discard_pile),
                "played": [card_id(c) for c in h.played_cards],
                "current": card_id(h.current_turn_card),
                "gold": h.gold,
                "level": h.level,
                "items": {k.value: v for k, v in sorted(h.items.items())},
            }
            if h.rune_slots:
                # Only enters with runes placed (Snorri): the other heroes' fixtures do not change.
                heroes[str(h.id)]["rune_slots"] = [h.rune_slots[i].value for i in (1, 2, 3, 4)]
            if h.spells:
                # Only the hero with spells (Gydion): the book, the cast ones and the Wish count.
                heroes[str(h.id)]["spellbook"] = sorted(c.id for c in h.spellbook)
                heroes[str(h.id)]["cast_spells"] = sorted(c.id for c in h.cast_spells)
                heroes[str(h.id)]["wish_cast_count"] = h.wish_cast_count
    return {
        "phase": state.phase.value,
        "round": state.round,
        "turn": state.turn,
        "loc": sorted([str(e), h.q, h.r] for e, h in state.entity_locations.items()),
        "heroes": heroes,
        "lives": {c.value: t.life_counters for c, t in state.teams.items()},
        "wave": dict(state.wave_counters),
        "bz": dict(state.battle_zones),
        "tie": state.tie_breaker_team.value,
    }


def hex_list(h):
    return [h.q, h.r]


def wire_request(request):
    """The request as the server sends it (`to_dict()`), minus the harness's `request_id`."""
    wire = request.to_dict()
    wire.pop("request_id", None)
    return to_jsonable_python(wire)


FIXED_NOW_MS = 1_000_000_000  # the clock stays at a fixed instant: it does not enter the parity check


class Stop(BaseException):
    """Stops the game (from inside an agent) without `continue_game` treating it as an error."""


def payloads(state, request, events):
    """Each recipient's message, as the server would build it (`ws.py: _build_state_update`).

    Each hero in the table's order and then the spectator. `request` is the open `InputRequest`
    (or `None`); `events`, the list of events (JSON) emitted since the previous decision.
    """
    from goa2.domain.types import HeroID
    from goa2.domain.views import _build_board_view, build_view
    from goa2.server.visibility import (awaiting_input_hero_ids, events_for_viewer,
                                        input_request_for_viewer)
    board = _build_board_view(state)
    heroes = [str(h.id) for t in state.teams.values() for h in t.heroes]
    out = []
    for hero in [*heroes, None]:
        msg = {"view": build_view(state, HeroID(hero) if hero else None, now_ms=FIXED_NOW_MS,
                                  prebuilt_board_view=board)}
        asked = input_request_for_viewer(request, state, hero)
        if asked:
            asked.pop("request_id", None)  # it is the harness's, not the rule's
            msg["input_request"] = asked
        msg["awaiting_input"] = awaiting_input_hero_ids(request, state)
        if events:
            msg["events"] = events_for_viewer(events, state, hero)
        out.append(msg)
    return out


def crc(data):
    return zlib.crc32(data)


def canonical_bytes(data):
    """The bytes of the JSON `data` with the keys sorted at every level."""
    return json.dumps(json.loads(data), sort_keys=True, separators=(",", ":"),
                      ensure_ascii=False).encode()


def view_record(state, request, events, full):
    """The `vh` fields (and `vf`, if `full`) of a decision."""
    msgs = payloads(state, request, events)
    raw = [to_json(m) for m in msgs]
    rec = {"vh": [[crc(r) for r in raw], [crc(canonical_bytes(r)) for r in raw]]}
    if full:
        rec["vf"] = [json.loads(r) for r in raw]
    return rec


class Views:
    """What `--views` asks for: the CRCs at each decision and the whole view at each `full_every`."""

    def __init__(self, full_every=0, full=True, stop_at=None):
        self.full_every, self.full, self.stop_at = full_every, full, stop_at
        self.cov = None  # the coverage meter: building the view is not playing, it does not count

    def add(self, rec, state, request, index):
        full = self.full and self.full_every > 0 and index % self.full_every == 0
        live = self.cov and self.cov.live_state
        if self.cov:
            self.cov.live_state = None
        try:
            rec.update(view_record(state, request, rec["events"], full))
        finally:
            if self.cov:
                self.cov.live_state = live
        if self.stop_at is not None and index == self.stop_at:
            raise Stop(payloads(state, request, rec["events"]))


# Fields of `ActiveEffect` that Rust represents (`src/engine/active.rs`); those of EFFECT_UNMODELED
# with a value different from the default make the point be skipped.
EFFECT_FIELDS = {
    "id", "source_id", "source_card_id", "effect_type", "scope", "restrictions",
    "displacement_blocks", "except_card_colors", "except_attacker_ids", "basic_attacks_only",
    "non_basic_attacks_only", "stat_type", "stat_value", "apply_stat_value_only_if_result_at_least",
    "max_value", "limit_actions_only", "duration", "created_at_turn", "created_at_round",
    "is_active", "blocks_enemy_actors", "blocks_friendly_actors", "blocks_self",
    "origin_action_type", "origin_attack_is_basic", "allowed_discard_colors",
    "protected_minion_types", "grants_pass_through_obstacles", "token_id", "discard_or_defeat",
    "sacrifice_origin_token", "subject_id", "controlled_card_id",
    "split_axis", "split_value", "isolated_hex", "named_color",
}
EFFECT_UNMODELED = (
    "granted_passive_effect_id", "passive_uses_this_turn", "marker_type",
    "barrier_radius", "barrier_origin_id", "finishing_steps",
)


def snapshot(state, point, decision):
    """Full snapshot of the state at an empty-stack point: Rust resumes the game from there.

    `decision` is the index of the next recorded decision. What Rust's `State` does not yet
    represent goes in `unsupported`, and Rust skips the point instead of guessing.
    """
    unsupported = []
    if state.execution_stack or state.input_stack:
        unsupported.append("pilha de passos não vazia")
    if state.execution_context:
        unsupported.append("contexto: " + ",".join(sorted(state.execution_context)))
    effects = []
    for e in state.active_effects:
        extra = [n for n in EFFECT_UNMODELED if getattr(e, n)]
        if e.scope.origin_hex is not None or e.scope.direction is not None:
            extra.append("scope")
        if e.source_id == "system":
            extra.append("source_id system")
        if extra:
            unsupported.append(f"efeito ativo {e.effect_type.value}: {','.join(extra)}")
        effects.append(e.model_dump(mode="json", include=EFFECT_FIELDS))
    unsupported += [
        f"marcador {m.type.value}: source_id system"
        for m in state.markers.values()
        if m.is_placed and m.source_id == "system"
    ]
    for name in ("pending_second_cards", "planning_done", "turn_discard_log", "pending_upgrades",
                 "acting_piece_id"):
        if getattr(state, name):
            unsupported.append(name)
    tokens = {t.value: [str(k.id) for k in ks] for t, ks in state.token_pool.items()}
    token_ids = {i for ks in tokens.values() for i in ks}
    # Trinkets' Turret (registered at the first placement) goes apart: only the owner.
    turret_ids = {str(e.id) for e in state.misc_entities.values() if isinstance(e, Turret)}
    # The pieces of the multi-piece hero (Razzle) Rust creates with the game: the snapshot only says where they are.
    piece_ids = {str(e.id) for e in state.misc_entities.values() if isinstance(e, HeroPiece)}
    unsupported += [
        f"entidade {e}"
        for e in state.misc_entities
        if str(e) not in token_ids | turret_ids | piece_ids
    ]
    heroes, cards = {}, {}
    for team in state.teams.values():
        for h in team.heroes:
            if h.rune_slots and sorted(h.rune_slots) != [1, 2, 3, 4]:
                unsupported.append(f"{h.id}.rune_slots")
            for name in ("extra_turn_card", "markers"):
                if getattr(h, name):
                    unsupported.append(f"{h.id}.{name}")
            heroes[str(h.id)] = {
                "hand": [card_id(c) for c in h.hand],
                "discard": [card_id(c) for c in h.discard_pile],
                "played": [card_id(c) for c in h.played_cards],
                "current": card_id(h.current_turn_card),
                "gold": h.gold,
                "level": h.level,
                "items": [[k.value, v] for k, v in h.items.items()],
                "resolved_turn_count": h.resolved_turn_count,
                "wish_cast_count": h.wish_cast_count,
                "rune_slots": (
                    [h.rune_slots[i].value for i in (1, 2, 3, 4)] if h.rune_slots else None
                ),
            }
            all_cards = [*h.deck, *([h.ultimate_card] if h.ultimate_card else []), *h.spells]
            # `enraged_active_override` has no field in Rust: it is the computation "the hero has Unbound
            # Fury and is at level 8" (`rules::card_is_active`). It only skips the point if Python
            # disagrees with the computation.
            ult = h.ultimate_card
            override = h.level >= 8 and ult is not None and ult.id == "unbound_fury"
            for c in all_cards:
                # `is_active_base` ("flipped" card because it has an effect) comes from the active effects.
                if c.enraged_active_override != override or c.metadata:
                    unsupported.append(f"carta {c.id}: estado de efeito")
                cards[str(c.id)] = [c.state.value, c.is_facedown, c.played_this_round,
                                    c.passive_uses_this_turn, c.initiative_override or 0]
    return {
        "point": point,
        "decision": decision,
        "unsupported": unsupported,
        "digest": digest(state),
        "phase": state.phase.value,
        "round": state.round,
        "turn": state.turn,
        "tie": state.tie_breaker_team.value,
        "lives": {c.value: t.life_counters for c, t in state.teams.items()},
        "wave": dict(state.wave_counters),
        "bz": dict(state.battle_zones),
        "next_entity_id": state.next_entity_id,
        "minions": {c.value: [[str(m.id), m.type.value, m.lane_id] for m in t.minions]
                    for c, t in state.teams.items()},
        "tokens": tokens,
        "turret": {str(e.id): e.owner_id for e in state.misc_entities.values()
                   if isinstance(e, Turret)},
        "token_state": {str(k.id): [k.owner_id and str(k.owner_id), k.is_immune_to_enemy_actions,
                                    k.is_facedown, k.is_passable]
                        for ks in state.token_pool.values() for k in ks},
        "loc": {str(e): hex_list(h) for e, h in state.entity_locations.items()},
        "last_loc": {str(e): hex_list(h) for e, h in state.last_turn_positions.items()},
        "heroes": heroes,
        "cards": cards,
        "pending_inputs": [[str(h), card_id(c)] for h, c in state.pending_inputs.items()],
        "unresolved": [str(h) for h in state.unresolved_hero_ids],
        "current_actor": state.current_actor_id and str(state.current_actor_id),
        "resolution_owner": state.resolution_owner_id and str(state.resolution_owner_id),
        "defeated_this_round": [str(h) for h in state.heroes_defeated_this_round],
        "winner": state.winner and state.winner.value,
        "effects": effects,
        # The order of the entries of `state.markers` (the view lists the returned ones too) and the
        # placed markers: [target, value, who placed it].
        "marker_order": [t.value for t in state.markers],
        "markers": {t.value: [m.target_id, m.value, m.source_id]
                    for t, m in state.markers.items() if m.is_placed},
        "card_guess": state.card_guess,
    }


# `primary` variant: chance of choosing the primary action in the card menu and of skipping what
# can be skipped (`random` skips 10%).
PRIMARY_BIAS = 0.9
PRIMARY_SKIP = 0.03
CLOSE_BIAS = 0.8
# With the second card's window open (Emmitt with the ultimate), the chance of ending with a single card.
FINISH_CHANCE = 0.3


def hex_distance(option, hex_):
    """Distance in tiles between an option (`{"q", "r", "s"}`) and a state tile (`Hex`)."""
    dq, dr = option["q"] - hex_.q, option["r"] - hex_.r
    return (abs(dq) + abs(dr) + abs(dq + dr)) // 2


class TraceAgent:
    """Chooses at random among the options in canonical order and records everything.

    With `primary`, prefers the card's primary action (`CHOOSE_ACTION`, option "Primary: ...").
    With `approach` ("enemy" or "ally"), in addition, chooses the tile nearest to an enemy
    or allied hero.
    """

    def __init__(self, seed, log, points, events, primary=False, approach=None, views=None):
        self.views = views
        self.primary = primary or approach is not None
        self.approach = approach
        self.skip_chance = PRIMARY_SKIP if self.primary else 0.1
        self.rng = random.Random(seed)
        self.log = log
        self.points = points
        self.events = events

    def take_events(self):
        """Events emitted since the previous decision (`main`'s hook gathers them here)."""
        taken, self.events[:] = list(self.events), []
        return taken

    def choose_planning(self, state, hero):
        # Resume point: the first planning decision of each turn (whoever is left without a
        # card may have already passed).
        last = self.points[-1]
        if (state.round, state.turn) != (last["round"], last["turn"]):
            point = "round_start" if state.turn == 1 else "turn_start"
            self.points.append(snapshot(state, point, len(self.log)))
        hand = sorted(hero.hand, key=lambda c: str(c.id))
        rec = {"kind": "planning", "hero": str(hero.id), "options": [card_id(c) for c in hand],
               "state": digest(state), "events": self.take_events()}
        if self.views:
            self.views.add(rec, state, None, len(self.log))
        if not hand:
            rec["answer"] = None
            self.log.append(rec)
            return PlanningDecision.pass_()
        if hero.id in state.pending_inputs:
            # The second card's window (Alternative Timelines, Emmitt's): the `driver` only goes back to
            # asking while it is open, and the answer is the second card or "FINISH".
            if self.rng.random() < FINISH_CHANCE:
                rec["answer"] = "FINISH"
                self.log.append(rec)
                return PlanningDecision.finish()
        card = self.rng.choice(hand)
        rec["answer"] = card_id(card)
        self.log.append(rec)
        return PlanningDecision.commit(card)

    def closest_hex(self, state, me, options, fallback):
        """With chance `CLOSE_BIAS`, one of the tiles nearest to the hero it approaches."""
        spots = {str(e): h for e, h in state.entity_locations.items()}
        mine = next((color for color, t in state.teams.items()
                     if any(str(h.id) == me for h in t.heroes)), None)
        heroes = [(color == mine, spots[str(h.id)]) for color, t in state.teams.items()
                  for h in t.heroes if str(h.id) != me and str(h.id) in spots]
        others = [spot for ally, spot in heroes if ally == (self.approach == "ally")]
        others = others or [spot for _, spot in heroes]
        if not others or self.rng.random() >= CLOSE_BIAS:
            return fallback
        near = {canon(o): min(hex_distance(o, h) for h in others) for o in options}
        best = min(near.values())
        return self.rng.choice([o for o in options if near[canon(o)] == best])

    def choose_input(self, state, request, **_):
        rec = {"kind": "input", "type": request.request_type.value, "player": request.player_id,
               "can_skip": request.can_skip, "state": digest(state),
               "events": self.take_events(), "request": wire_request(request)}
        if self.views:
            self.views.add(rec, state, request, len(self.log))
        if request.request_type.value == "UPGRADE_PHASE":
            players = request.context.get("players", {})
            cands = sorted((hid, info) for hid, info in players.items()
                           if info.get("remaining", 0) > 0 and info.get("options"))
            rec["options"] = [
                [hid, sorted(sorted(g.get("pair") or [d["id"] for d in g.get("card_details", [])])
                             for g in info["options"])]
                for hid, info in cands
            ]
            answer = None
            if cands:
                hid, info = self.rng.choice(cands)
                pairs = sorted(sorted(g.get("pair") or [d["id"] for d in g.get("card_details", [])])
                               for g in info["options"])
                answer = {"hero_id": hid, "card_id": self.rng.choice(self.rng.choice(pairs))}
        else:
            options = sorted((selection_value(o) for o in request.options), key=canon)
            rec["options"] = options
            principal = [selection_value(o) for o in request.options
                         if o.text.startswith("Primary")]
            if (self.primary and request.request_type.value == "CHOOSE_ACTION" and principal
                    and self.rng.random() < PRIMARY_BIAS):
                answer = principal[0]
            elif options and not (request.can_skip and self.rng.random() < self.skip_chance):
                answer = self.rng.choice(options)
                if self.approach and request.request_type.value == "SELECT_HEX":
                    answer = self.closest_hex(state, request.player_id, options, answer)
            elif request.can_skip:
                answer = "SKIP"
            else:
                answer = None
        rec["answer"] = answer
        self.log.append(rec)
        return answer


def seeds(spec):
    a, _, b = spec.partition("-")
    return range(int(a), int(b or a) + 1)


def install_hooks():
    """Turns on the hooks that spy on the engine (without changing it) and returns the shared state, `live`."""
    import goa2.engine.phases as phases
    register_all_effects()

    # Resume point at the end of turn 4: `start_end_phase` runs with an empty stack (the
    # FindNextActorStep already left), the turn's effects have already expired and the EndPhaseStep has
    # not entered yet. Rust loads the snapshot and calls its `start_end_phase`.
    live = {}
    original_start_end_phase = phases.start_end_phase

    def start_end_phase(state):
        if state is live.get("state"):
            live["points"].append(snapshot(state, "end_phase", len(live["log"])))
        original_start_end_phase(state)

    phases.start_end_phase = start_end_phase

    # Events: spies on each session command's `SessionResult.events` (see the top of the file).
    # It only reads the result and returns it unchanged; the engine and the decisions do not change.
    original_build_result = GameSession._build_result

    def build_result(self, *args, **kwargs):
        result = original_build_result(self, *args, **kwargs)
        if self.state is live.get("state"):
            live["events"].extend(ev.model_dump(mode="json") for ev in result.events)
        return result

    GameSession._build_result = build_result
    return live


def play(live, ref, map_name, red, blue, game_type, seed, agent_name, max_rounds, cov=None,
         views=None):
    """Plays a game; returns its record (what goes in a line of the file)."""
    state = GameSetup.create_game(map_path=f"{ref}/{REF_MAPS}/{map_name}.json", red_heroes=red,
                                  blue_heroes=blue, game_type=game_type, seed=seed)
    log = []
    points = [snapshot(state, "round_start", 0)]
    events = []
    live.update(state=state, log=log, points=points, events=events)
    agent = TraceAgent(seed, log, points, events, primary=agent_name == "primary",
                       approach={"close": "enemy", "group": "ally"}.get(agent_name), views=views)
    if cov:
        cov.start(state)
        if views:
            views.cov = cov
    agents = {str(h.id): agent for t in state.teams.values() for h in t.heroes}
    head = {"map": map_name, "red": red, "blue": blue, "game_type": game_type, "seed": seed,
            "rules_version": state.rules_version, "initial": digest(state)}
    if agent_name != "random":
        head["agent"] = agent_name
    t0 = time.perf_counter()
    result = continue_game(state, agents, max_rounds=max_rounds)
    secs = time.perf_counter() - t0
    record = {"game": head, "decisions": log, "points": points,
              "end": {"winner": result.winner, "reason": result.reason,
                      "rounds": result.rounds, "final": digest(state),
                      "events": agent.take_events()},
              "seconds": round(secs, 3)}
    if cov:
        record["coverage"] = {
            **cov.export(),
            "levels": {str(h.id): h.level for t in state.teams.values() for h in t.heroes},
        }
        cov.start(None)
    return record, result


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--red", required=True)
    ap.add_argument("--blue", required=True)
    ap.add_argument("--map", default="forgotten_island")
    ap.add_argument("--game-type", default="LONG")
    ap.add_argument("--seeds", default="1-10")
    ap.add_argument("--max-rounds", type=int, default=None)
    ap.add_argument("--agent", choices=("random", "primary", "close", "group"),
                    default="random")
    ap.add_argument("--no-coverage", action="store_true")
    ap.add_argument("--views", action="store_true",
                    help="records each recipient's view (vh) at every decision")
    ap.add_argument("--views-full", type=int, default=0, metavar="N",
                    help="with --views, also records the whole view (vf) every N decisions")
    ap.add_argument("--views-full-games", type=int, default=1, metavar="K",
                    help="with --views-full, only in the first K games of the run (1)")
    ap.add_argument("--out", required=True)
    a = ap.parse_args()

    import goa2
    ref = goa2.__file__.rsplit("/src/", 1)[0]
    live = install_hooks()
    cov = None if a.no_coverage else medir_cobertura.install()
    red, blue = a.red.split(","), a.blue.split(",")

    with open(a.out, "w") as f:
        for n, seed in enumerate(seeds(a.seeds)):
            views = Views(a.views_full, full=n < a.views_full_games) if a.views else None
            record, result = play(live, ref, a.map, red, blue, a.game_type, seed, a.agent,
                                  a.max_rounds, cov, views)
            f.write(json.dumps(record, separators=(",", ":")) + "\n")
            print(f"seed {seed}: {result.reason} {result.winner} r{result.rounds} "
                  f"{len(record['decisions'])} decisions {record['seconds']:.2f}s")


if __name__ == "__main__":
    main()
