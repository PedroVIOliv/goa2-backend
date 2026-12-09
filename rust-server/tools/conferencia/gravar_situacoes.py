"""Records rare situations that the draw almost never assembles, staged and played by the reference engine.

The sweep (`docs/varredura-python.md`, "Unchecked rule") lists rule lines that no
drawn game ever executed: Tali's Totem saving a minion, the push through a
mine tile, the action that aborts with the combat already on the stack, the repetition of an action with an effect that prevents it,
the respawn with a malformed answer. Here Python plays the game normally until the start of a turn,
stages the state (pieces, tokens, hand, effects, through the same path as the real steps) **before the
resume point's snapshot** and lets a directed player (`Cenario.answer`) make the choices that
lead to the line; the others choose at random as in `trace_games.py`.

As in `gravar_empurrao.py`, the file carries `scenario` in the head of each game: the test
(`tests/trace.rs`) skips the replay from the start and checks the stretches from the snapshots (whole
state, requests, events and per-player views, decision by decision).

`--medir` counts, with `sys.monitoring`, whether the lines the scenario wants were executed (the same
monitor as `cacar_linhas.py`); without it, it only records. A situation that misses comes out with a warning.

Usage (from the repo root, with the reference's Python; `regravar_fixtures.py` calls it):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/gravar_situacoes.py \\
      --tema protecao --out tests/fixtures/traces/situacoes-protecao.jsonl
  gzip -9 -n -f tests/fixtures/traces/situacoes-protecao.jsonl
"""

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import trace_games as tg  # noqa: E402  (next to this file)

canon = tg.canon


# ---- the directed player ---------------------------------------------------------------------------


class Forced:
    """The agent's `rng`, with the scenario's choice in front: `pick` applies once and is erased."""

    def __init__(self, rng):
        self.rng, self.pick = rng, None

    def random(self):
        # `PRIMARY_SKIP`/`skip_chance`: a forced choice never skips, unless it is SKIP.
        if self.pick is None:
            return self.rng.random()
        return 0.0 if self.pick == "SKIP" else 1.0

    def choice(self, seq):
        pick, self.pick = self.pick, None
        if pick is not None:
            for item in seq:
                key = str(item.id) if hasattr(item, "id") else item
                if key == pick or canon(key) == canon(pick):
                    return item
        return self.rng.choice(seq)


class Crooked:
    """An answer that the scenario wants to give outside the offered options."""

    def __init__(self, value):
        kind = CrookedStr if isinstance(value, str) else CrookedInt if isinstance(value, int) else CrookedValue
        self.value = kind(value)


class CrookedValue(dict):
    """The value of the malformed answer: the `automata` validator (which only accepts the options) lets it pass."""


class CrookedStr(str):
    """The same, for the answer that is a text (a card id)."""


class CrookedInt(int):
    """The same, for the answer that is a number (a push distance)."""


def _let_crooked_pass():
    import automata.runtime.driver as driver
    check = driver._validate_input_selection

    def validate(request, selection, hero_id):
        if not isinstance(selection, (CrookedValue, CrookedStr, CrookedInt)):
            check(request, selection, hero_id)

    driver._validate_input_selection = validate


class DirectedAgent(tg.TraceAgent):
    """The `TraceAgent` with a scenario: stages the state before the snapshot and directs the choices."""

    scenario = None

    def __init__(self, *args, **kw):
        super().__init__(*args, **kw)
        self.rng = Forced(self.rng)

    def choose_planning(self, state, hero):
        last = self.points[-1]
        arranged = False
        if (state.round, state.turn) != (last["round"], last["turn"]):
            # The first planning request of the turn: the snapshot comes out right after the staging.
            arranged = self.scenario.arrange(state)
        self.rng.pick = self.scenario.plan(state, hero)
        decision = super().choose_planning(state, hero)
        if arranged:
            # The stretch that reaches this point is not compared with it: the staging is not a decision.
            self.points[-1]["arranged"] = True
        return decision

    def choose_input(self, state, request, **kw):
        pick = self.scenario.answer(state, request)
        if isinstance(pick, Crooked):
            # The malformed answer (outside the options): the step refuses it and repeats the request. The record
            # carries `crooked` for the test to hand to Rust without looking at the options.
            answer = super().choose_input(state, request, **kw)  # only to record the request
            rec = self.log[-1]
            rec["answer"], rec["crooked"] = pick.value.__class__.__mro__[1](pick.value), True
            return pick.value
        self.rng.pick = pick
        return super().choose_input(state, request, **kw)


tg.TraceAgent = DirectedAgent


# ---- staging helpers ------------------------------------------------------------------------


def hero_ids(state):
    return {str(h.id): h for t in state.teams.values() for h in t.heroes}


def team_of(state, hero_id):
    return next(c for c, t in state.teams.items() if any(str(h.id) == hero_id for h in t.heroes))


def hex_dict(h):
    return {"q": h.q, "r": h.r, "s": h.s}


def free_neighbors(state, center, *, exclude=()):
    """Neighboring tiles of `center` on the map, free, without terrain or a spawn point."""
    out = []
    for h in state.board.get_neighbors(center):
        tile = state.board.tiles.get(h)
        if (tile and not tile.is_terrain and tile.occupant_id is None and h not in exclude
                and state.board.get_spawn_point(h) is None):
            out.append(h)
    return out


def free_hex(state, h):
    tile = state.board.tiles.get(h)
    return bool(tile and not tile.is_terrain and tile.occupant_id is None
                and state.board.get_spawn_point(h) is None)


def zone_hexes(state):
    return {h for z in state.battle_zone_ids() for h in state.board.zones[z].hexes}


def free_line(state, n, *, in_zone=False):
    """A free tile and the `n` free tiles in a row in one direction from it. With `in_zone`, all
    in the battle zone (a minion outside it comes back through the respawn)."""
    from goa2.domain.hex import Hex
    zone = zone_hexes(state)

    def ok(h):
        return free_hex(state, h) and (not in_zone or h in zone)

    for h0 in sorted(state.board.tiles, key=lambda h: (h.q, h.r)):
        if not ok(h0):
            continue
        for dq, dr in _DIRS:
            line = [Hex(q=h0.q + dq * k, r=h0.r + dr * k, s=-(h0.q + dq * k) - (h0.r + dr * k))
                    for k in range(1, n + 1)]
            if all(ok(x) for x in line):
                return h0, line
    raise RuntimeError("no free line")


def melee_minion(state, team):
    """A melee minion of the team, on the board and with at least two free tiles next to it."""
    from goa2.domain.models.enums import MinionType
    for m in state.teams[team].minions:
        loc = state.entity_locations.get(m.id)
        if loc is not None and m.type == MinionType.MELEE and len(free_neighbors(state, loc)) >= 2:
            return m, loc
    raise RuntimeError("no melee minion with room")


def run_step(state, step, context, actor):
    """Runs a real step outside the stack, with `actor` as the one acting (and returns it to `None`)."""
    state.current_actor_id = actor
    try:
        return step.resolve(state, context)
    finally:
        state.current_actor_id = None


def opts(request):
    return [tg.selection_value(o) for o in request.options]


def card_with(state, hero_id, pred):
    h = hero_ids(state)[hero_id]
    cards = sorted(h.hand, key=lambda c: str(c.id))
    return next((str(c.id) for c in cards if pred(c)), None)


def to_hand(state, hero_id, card_id):
    """Puts the card in the hero's hand (from wherever it is), as the override's `move_card` does."""
    h = hero_ids(state)[hero_id]
    if any(c.id == card_id for c in h.hand):
        return
    card = next(c for c in h.deck if c.id == card_id)
    if card in h.discard_pile:
        h.discard_pile.remove(card)
    if card in h.played_cards:
        h.played_cards[h.played_cards.index(card)] = None  # the turns' positions do not move
    if h.current_turn_card is card:
        h.current_turn_card = None
    from goa2.domain.models.enums import CardState
    card.state = CardState.HAND
    h.hand.append(card)


class Cenario:
    """A situation: where and when to stage (`turn`), and the choices that drive it."""

    name = ""
    turn = 2  # the turn (of round 1) whose snapshot already comes out staged
    table = {}
    lines = {}  # file -> lines the situation wants to execute

    def __init__(self):
        self.done = False

    def arrange(self, state):
        """Stages the state (once); returns whether it staged."""
        if self.done or (state.round, state.turn) != (1, self.turn):
            return False
        self.done = True
        self.setup(state)
        return True

    def setup(self, state):
        raise NotImplementedError

    def plan(self, state, hero):
        return None

    def answer(self, state, request):
        return None


# ---- the situations -----------------------------------------------------------------------------------


class TotemSalvaLacaio(Cenario):
    """Tali's Totem next to an allied minion; the enemy next to it attacks the minion."""

    name = "totem-salva-lacaio"
    table = {"map": "forgotten_island", "red": ["Tali"], "blue": ["Brogan"], "game_type": "LONG",
             "seed": 2101}
    lines = {"engine/steps/combat.py": [828, 829, 831, 832, 835, 837, 838, 841, 844, 902, 903]}

    def setup(self, state):
        from goa2.domain.models.enums import MinionType
        from goa2.domain.models.token import TokenType
        from goa2.engine.steps.effects import CreateEffectStep
        from goa2.engine.steps.markers import PlaceTokenStep
        from goa2.domain.models.effect import (AffectsFilter, DurationType, EffectScope,
                                               EffectType, Shape)
        tali, brogan = "hero_tali", "hero_brogan"
        team = team_of(state, tali)
        minion, at = melee_minion(state, team)
        spots = free_neighbors(state, at)
        totem_at, brogan_at = spots[0], spots[1]
        state.move_unit(brogan, brogan_at)
        ctx = {"tali_totem_hex": hex_dict(totem_at)}
        run_step(state, PlaceTokenStep(token_type=TokenType.TOTEM, hex_key="tali_totem_hex",
                                       output_key="tali_totem_token"), ctx, tali)
        run_step(state, CreateEffectStep(
            effect_type=EffectType.MINION_PROTECTION,
            scope=EffectScope(shape=Shape.ADJACENT, origin_id="",
                              affects=AffectsFilter.FRIENDLY_UNITS),
            origin_id_key="tali_totem_token", is_token_effect=True,
            duration=DurationType.PASSIVE, protected_minion_types=[MinionType.MELEE],
            sacrifice_origin_token=True, active_if_key="tali_totem_token"), ctx, tali)
        # The effect is born dormant; the card turns it on when it finishes resolving (it already finished).
        state.active_effects[-1].is_active = True
        self.minion = str(minion.id)

    def plan(self, state, hero):
        # The simple attack (`mad_dash` moves before attacking and leaves the minion's side).
        return "onslaught" if str(hero.id) == "hero_brogan" and state.turn == self.turn else None

    def answer(self, state, request):
        if request.player_id != "hero_brogan":
            return None
        options = opts(request)
        t = request.request_type.value
        if t == "CHOOSE_ACTION":
            return next((v for o, v in zip(request.options, options)
                         if o.text.startswith("Primary")), None)
        if t in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN") and self.minion in options:
            return self.minion
        return None


class EmpurraoComMinas(Cenario):
    """Min pushes the enemy 3 tiles along a line with a mine in the middle and a mine at the end."""

    name = "empurrao-com-minas"
    table = {"map": "forgotten_island", "red": ["Min"], "blue": ["Brogan"], "game_type": "LONG",
             "seed": 2102}
    lines = {"engine/steps/movement.py": [1306, 1307, 1309, 1356, 1357, 1358, 1359, 1360, 1361,
                                          1362, 1366, 1367, 1368]}

    def setup(self, state):
        from goa2.domain.models.token import TokenType
        from goa2.engine.steps.markers import PlaceTokenStep
        min_, brogan = "hero_min", "hero_brogan"
        to_hand(state, min_, "crane_stance")
        # h0 = Min; line[0] = the enemy; line[1] and line[3] get a mine; line[2] free
        h0, line = free_line(state, 4)
        state.move_unit(min_, h0)
        state.move_unit(brogan, line[0])
        for slot, kind in ((line[1], TokenType.MINE_BLAST), (line[3], TokenType.MINE_DUD)):
            ctx = {"mine_hex": hex_dict(slot)}
            run_step(state, PlaceTokenStep(token_type=kind, hex_key="mine_hex"), ctx, min_)

    def plan(self, state, hero):
        if state.turn != self.turn:
            return None
        if str(hero.id) == "hero_min":
            return "crane_stance"
        # Brogan acts after Min (initiative 9) and has to survive the attack.
        return min(hero.hand, key=lambda c: c.initiative).id

    def answer(self, state, request):
        options = opts(request)
        if request.player_id == "hero_brogan":
            if request.request_type.value == "SELECT_CARD_OR_PASS":
                best = max((o for o in request.options if o.id != "PASS"),
                           key=lambda o: o.metadata.get("defense_value", 0), default=None)
                return best.id if best else None
            return None
        if request.player_id != "hero_min":
            return None
        t = request.request_type.value
        if t == "CHOOSE_ACTION":
            return next((v for o, v in zip(request.options, options)
                         if o.text.startswith("Primary")), None)
        if t == "SELECT_NUMBER" and 3 in options:
            return 3
        return None


class DefesaForcada(Cenario):
    """Whisper's Swift Justice, in mode 1 (ranged attack on a hero with an empty discard, which
    forces the movement of the defense card) or in mode 2 (adjacent attack, and the forced step is skipped).
    With `sem_movimento` the defender is under an effect that prevents them from moving: the defense does not move."""

    table = {"map": "forgotten_island", "game_type": "LONG", "red": ["Whisper"]}

    def __init__(self, name, defender, card, seed, modo, sem_movimento, lines):
        super().__init__()
        self.name, self.card, self.modo, self.sem_movimento = name, card, modo, sem_movimento
        self.hero_id = f"hero_{defender.lower()}"
        self.table = {**self.table, "blue": [defender], "seed": seed}
        self.lines = {"engine/steps/movement.py": lines}

    def setup(self, state):
        from goa2.domain.models.effect import (AffectsFilter, DurationType, EffectScope,
                                               EffectType, Shape)
        from goa2.domain.models.enums import ActionType
        from goa2.engine.steps.effects import CreateEffectStep
        d = hero_ids(state)[self.hero_id]
        for c in list(d.discard_pile):
            to_hand(state, self.hero_id, c.id)
        to_hand(state, "hero_whisper", "swift_justice")
        to_hand(state, self.hero_id, self.card)
        h0, line = free_line(state, 2)
        state.move_unit("hero_whisper", h0)
        state.move_unit(self.hero_id, line[0] if self.modo == 2 else line[1])
        if self.sem_movimento:
            run_step(state, CreateEffectStep(
                effect_type=EffectType.TARGET_PREVENTION,
                scope=EffectScope(shape=Shape.RADIUS, range=10, origin_id="hero_whisper",
                                  affects=AffectsFilter.ENEMY_HEROES),
                duration=DurationType.THIS_TURN, restrictions=[ActionType.MOVEMENT],
                is_active=True), {}, "hero_whisper")

    def plan(self, state, hero):
        if state.turn != self.turn:
            return None
        if str(hero.id) == "hero_whisper":
            return "swift_justice"
        # The defender plays another card: the defense one stays in hand.
        return next((c.id for c in sorted(hero.hand, key=lambda c: c.id) if c.id != self.card), None)

    def answer(self, state, request):
        options = opts(request)
        t = request.request_type.value
        if request.player_id == "hero_whisper":
            if t == "CHOOSE_ACTION":
                return next((v for o, v in zip(request.options, options)
                             if o.text.startswith("Primary")), None)
            if t == "SELECT_NUMBER" and self.modo in options:
                return self.modo
            return None
        if request.player_id == self.hero_id and t == "SELECT_CARD_OR_PASS" and self.card in options:
            return self.card
        return None


class RepeticaoProibida(Cenario):
    """Dodger (Enfeeblement: enemy heroes in the radius do not repeat actions) plays before Arien, who
    swaps places with an adjacent enemy minion and would be entitled to repeat (Ebb and Flow)."""

    name = "repeticao-proibida"
    table = {"map": "forgotten_island", "red": ["Dodger"], "blue": ["Arien"], "game_type": "LONG",
             "seed": 2105}
    lines = {"engine/validation_actions.py": [213, 214, 215, 216, 224, 225, 226, 227, 228, 229]}

    def setup(self, state):
        dodger, arien = "hero_dodger", "hero_arien"
        to_hand(state, dodger, "enfeeblement")
        to_hand(state, arien, "ebb_and_flow")
        h0, line = free_line(state, 2, in_zone=True)
        # Dodger next to Arien, and a Dodger minion next to Arien on the other side.
        minion = next(m for m in state.teams[team_of(state, dodger)].minions
                      if state.entity_locations.get(m.id) is not None)
        state.move_unit(dodger, h0)
        state.move_unit(arien, line[0])
        state.move_unit(str(minion.id), line[1])
        self.minion = str(minion.id)

    def plan(self, state, hero):
        if state.turn != self.turn:
            return None
        return "enfeeblement" if str(hero.id) == "hero_dodger" else "ebb_and_flow"

    def answer(self, state, request):
        options = opts(request)
        t = request.request_type.value
        if request.player_id == "hero_arien" and t in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN"):
            return self.minion if self.minion in options else None
        if t == "CHOOSE_ACTION":
            return next((v for o, v in zip(request.options, options)
                         if o.text.startswith("Primary")), None)
        return None


class ProtecaoPorDescarte(Cenario):
    """Brogan (discard minion-protection effect, like his cards') stands next to a team
    minion; Min attacks the minion. On turn 2 Brogan refuses to discard (SKIP); on turn 3,
    `crooked` answers with a card the request did not offer, and the step treats it as a refusal."""

    name = "protecao-por-descarte"
    table = {"map": "forgotten_island", "red": ["Min"], "blue": ["Brogan"], "game_type": "LONG",
             "seed": 2111}
    lines = {"engine/steps/combat.py": [902, 903, 910, 911]}

    def setup(self, state):
        from goa2.domain.models.effect import (AffectsFilter, DurationType, EffectScope,
                                               EffectType, Shape)
        from goa2.domain.models.enums import CardColor, MinionType
        from goa2.engine.steps.effects import CreateEffectStep
        to_hand(state, "hero_min", "crane_stance")
        h0, line = free_line(state, 2, in_zone=True)
        state.move_unit("hero_min", h0)
        # Two team minions next to Min (one per attack turn); Brogan behind the first.
        zone = zone_hexes(state)
        spots = [line[0]] + [x for x in free_neighbors(state, h0, exclude=(line[0], line[1]))
                             if x in zone]
        minions = [m for m in state.teams[team_of(state, "hero_brogan")].minions
                   if state.entity_locations.get(m.id) is not None and m.type == MinionType.MELEE]
        self.minions = []
        for m, at in zip(minions, spots[:2]):
            state.move_unit(str(m.id), at)
            self.minions.append(str(m.id))
        state.move_unit("hero_brogan", line[1])
        run_step(state, CreateEffectStep(
            effect_type=EffectType.MINION_PROTECTION, duration=DurationType.THIS_ROUND,
            scope=EffectScope(shape=Shape.RADIUS, range=2, origin_id="hero_brogan",
                              affects=AffectsFilter.FRIENDLY_UNITS),
            allowed_discard_colors=[CardColor.GOLD, CardColor.SILVER], is_active=True),
            {}, "hero_brogan")

    def plan(self, state, hero):
        if str(hero.id) == "hero_min" and state.turn in (self.turn, self.turn + 1):
            return ("fast_as_lightning", "crane_stance")[state.turn - self.turn]
        if str(hero.id) == "hero_brogan" and state.turn in (self.turn, self.turn + 1):
            # Keeps the gold and silver cards in hand: plays the lowest-initiative one that is not one of them.
            from goa2.domain.models.enums import CardColor
            rest = [c for c in hero.hand if c.color not in (CardColor.GOLD, CardColor.SILVER)]
            return min(rest or hero.hand, key=lambda c: c.initiative).id
        return None

    def answer(self, state, request):
        options = opts(request)
        t = request.request_type.value
        if request.player_id == "hero_brogan" and t == "SELECT_CARD":
            if state.turn == self.turn + 1:
                # A card of his that the request did not offer (the gold/silver defense one does not count).
                return Crooked("mad_dash")
            return "SKIP"
        if request.player_id == "hero_min":
            if t == "CHOOSE_ACTION":
                return next((v for o, v in zip(request.options, options)
                             if o.text.startswith("Primary")), None)
            if t in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN"):
                return next((m for m in self.minions if m in options), None)
        return None


class NecromanciaTorta(Cenario):
    """Dodger plays Necromancy next to a team minion spawn point tile and there is a minion
    off the board. The tile request first gets a malformed answer (a tile that does not
    pass the filters): the step refuses and asks again."""

    name = "necromancia-torta"
    table = {"map": "forgotten_island", "red": ["Dodger"], "blue": ["Brogan"], "game_type": "LONG",
             "seed": 2112}
    lines = {"engine/steps/combat.py": [1339, 1340, 1341, 1342]}

    def setup(self, state):
        to_hand(state, "hero_dodger", "necromancy")
        team = team_of(state, "hero_dodger")
        zone = zone_hexes(state)
        # A team minion on its own spawn point leaves the board (goes to the lane's limbo); the tile
        # stays empty and Dodger goes next to it.
        spawns = {sp.location for sp in state.board.spawn_points
                  if sp.is_minion_spawn and sp.team == team and sp.location in zone}
        minion = next(m for m in state.teams[team].minions
                      if state.entity_locations.get(m.id) in spawns
                      and free_neighbors(state, state.entity_locations[m.id]))
        spot = state.entity_locations[minion.id]
        state.remove_unit(str(minion.id))
        state.move_unit("hero_dodger", free_neighbors(state, spot)[0])
        self.asked = False

    def plan(self, state, hero):
        if state.turn == self.turn and str(hero.id) == "hero_dodger":
            return "necromancy"
        return None

    def answer(self, state, request):
        if request.player_id != "hero_dodger":
            return None
        options = opts(request)
        t = request.request_type.value
        if t == "CHOOSE_ACTION":
            return next((v for o, v in zip(request.options, options)
                         if o.text.startswith("Primary")), None)
        if t == "SELECT_HEX" and not self.asked:
            self.asked = True
            bad = next(h for h in state.board.tiles
                       if hex_dict(h) not in options and free_hex(state, h))
            return Crooked(hex_dict(bad))
        return None


class Ultimato(Cenario):
    """The hero already at level 8 (the ultimate passive on), stuck to Brogan and one of his minions; plays
    the given cards, one per turn from the staged turn, and accepts the passives that are offered."""

    def __init__(self, name, hero, seed, plays, lines, *, blue=False):
        super().__init__()
        self.name, self.hero, self.plays, self.blue = name, hero, plays, blue
        self.hero_id = f"hero_{hero.lower()}"
        # `blue`: the hero is on the blue team and Brogan attacks (the hero defends with a card from hand).
        self.table = {"map": "forgotten_island", "game_type": "LONG",
                      "red": ["Brogan"] if blue else [hero],
                      "blue": [hero] if blue else ["Brogan"], "seed": seed}
        self.lines = lines

    def setup(self, state):
        me = hero_ids(state)[self.hero_id]
        me.level = 8
        for card in self.plays:
            to_hand(state, self.hero_id, card)
        h0, line = free_line(state, 2, in_zone=True)
        state.move_unit(self.hero_id, h0)
        # Brogan adjacent, with the tile behind free (Blink Strike); his minion on the other side.
        state.move_unit("hero_brogan", line[0])
        zone = zone_hexes(state)
        beside = next(x for x in free_neighbors(state, h0, exclude=(line[0], line[1])) if x in zone)
        minion = next(m for m in state.teams[team_of(state, "hero_brogan")].minions
                      if state.entity_locations.get(m.id) is not None)
        state.move_unit(str(minion.id), beside)
        self.minion = str(minion.id)

    def plan(self, state, hero):
        i = state.turn - self.turn
        if str(hero.id) == self.hero_id and 0 <= i < len(self.plays):
            return self.plays[i]
        if str(hero.id) == "hero_brogan":
            if self.blue:  # attacks first (high initiative) with an attack card
                return card_with(state, "hero_brogan",
                                 lambda c: c.primary_action and c.primary_action.value == "ATTACK")
            return min(hero.hand, key=lambda c: c.initiative).id
        return None

    def answer(self, state, request):
        options = opts(request)
        t = request.request_type.value
        if self.blue and request.player_id == "hero_brogan":
            if t == "CHOOSE_ACTION":
                return next((v for o, v in zip(request.options, options)
                             if o.text.startswith("Primary")), None)
            if t in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN") and self.hero_id in options:
                return self.hero_id
            return None
        if request.player_id != self.hero_id:
            return None
        if self.blue and t == "SELECT_CARD_OR_PASS":
            return next((o for o in options if o != "PASS"), None)
        if t == "CHOOSE_ACTION":
            return next((v for o, v in zip(request.options, options)
                         if o.text.startswith("Primary")), None)
        if t == "CONFIRM_PASSIVE" or "YES" in options:
            return "YES"
        return None


class RazzleEspelhado(Cenario):
    """Razzle's Magic Trick (`RazzleMirroredPushStep`) with the enemy adjacent and a mine on the tile
    behind it: the preview of the 1-tile push ends on top of the mine (and drops it), the 2-tile one crosses the mine.
    The malformed answers: a unit that the request did not offer (the piece itself), a number outside the
    options and a text that is not a number. The map's edge (413) is not reachable: the outline of all the
    maps is terrain, never a free tile."""

    lines = {"engine/steps/pieces.py": [267, 284, 285, 425, 426, 431]}

    def __init__(self, name, seed, distance):
        super().__init__()
        self.name, self.distance = name, distance  # the distance that counts: 1 ends on the mine, 2 crosses it
        self.table = {"map": "forgotten_island", "red": ["Razzle"], "blue": ["Brogan"],
                      "game_type": "LONG", "seed": seed}

    def setup(self, state):
        from goa2.domain.hex import Hex
        from goa2.domain.models.token import TokenType
        from goa2.engine.steps.markers import PlaceTokenStep
        razzle, brogan = "hero_razzle", "hero_brogan"
        to_hand(state, razzle, "magic_trick")
        # The piece that is on the board (Razzle starts with only one; the hero's id is not a piece).
        piece = next(str(e) for e in state.entity_locations if str(e).startswith("hero_razzle_piece_"))
        self.piece = piece

        def at(h0, d, k):
            return Hex(q=h0.q + d[0] * k, r=h0.r + d[1] * k, s=-(h0.q + d[0] * k) - (h0.r + d[1] * k))

        # h0 = the piece; b = the enemy; c = the mine; d free afterwards; two free tiles behind h0.
        for h0 in sorted(state.board.tiles, key=lambda h: (h.q, h.r)):
            for d in _DIRS:
                if all(free_hex(state, at(h0, d, k)) for k in range(-2, 4)):
                    break
            else:
                continue
            break
        else:
            raise RuntimeError("no free line of six tiles")
        line = [at(h0, d, 1), at(h0, d, 2)]
        state.move_unit(piece, h0)
        state.move_unit(brogan, line[0])
        ctx = {"mine_hex": hex_dict(line[1])}
        run_step(state, PlaceTokenStep(token_type=TokenType.MINE_BLAST, hex_key="mine_hex"), ctx, razzle)
        self.asked = 0

    def plan(self, state, hero):
        if state.turn != self.turn:
            return None
        if str(hero.id) == "hero_razzle":
            return "magic_trick"
        return min(hero.hand, key=lambda c: c.initiative).id

    def answer(self, state, request):
        if state.turn != self.turn or request.player_id != "hero_razzle":
            return None
        options = opts(request)
        t = request.request_type.value
        if t == "CHOOSE_ACTION":
            return next((v for o, v in zip(request.options, options)
                         if o.text.startswith("Primary")), None)
        if t == "SELECT_UNIT" and self.asked == 0:
            self.asked = 1
            return Crooked(self.piece)  # the piece itself: the request does not offer it
        if t == "SELECT_NUMBER" and self.asked in (1, 2):
            self.asked += 1
            return Crooked(9 if self.asked == 2 else "abc")  # outside the options; and not a number
        if t == "SELECT_NUMBER" and self.distance in options:
            return self.distance
        return None


def ultimato(*args, **kw):
    return lambda: Ultimato(*args, **kw)


class RespawnTorto(Cenario):
    """The blue team's hero is off the board (defeated), with a token on each spawn tile,
    and the respawn gets a malformed answer: a tile that was not offered. The step refuses
    and repeats the request; the second answer counts. (Clearing the token from the chosen tile only exists before
    `rules_version` 11: afterwards, the token is an obstacle and the tile is not even offered.)"""

    name = "respawn-torto"
    table = {"map": "forgotten_island", "red": ["Brogan"], "blue": ["Arien"], "game_type": "LONG",
             "seed": 2110}
    lines = {"engine/steps/combat.py": [1040, 1041, 1042, 1043, 1044, 1045, 1046, 1047, 1048,
                                         1057, 1058, 1059, 1060]}

    def setup(self, state):
        from goa2.engine.steps.markers import PlaceTokenStep
        arien = "hero_arien"
        team = team_of(state, arien)
        state.remove_unit(arien)
        spawns = [sp.location for sp in state.board.spawn_points
                  if sp.is_hero_spawn and sp.team == team]
        # A token on each spawn tile: none will do (the token is an obstacle, `rules_version`
        # 11 onwards) and the step offers the nearest empty tiles (`find_nearest_empty_hexes`). The
        # stock has few tokens of each type: it uses one type after the other.
        kinds = [k for k, toks in state.token_pool.items() for t in toks
                 if state.entity_locations.get(t.id) is None]
        for h, kind in zip(spawns, kinds):
            ctx = {"token_hex": hex_dict(h)}
            run_step(state, PlaceTokenStep(token_type=kind, hex_key="token_hex"), ctx, "hero_brogan")
        self.spawns = spawns
        self.asked = False

    def plan(self, state, hero):
        return None

    def answer(self, state, request):
        if request.player_id != "hero_arien":
            return None
        options = opts(request)
        t = request.request_type.value
        if t == "CHOOSE_RESPAWN":
            return "RESPAWN"
        if t == "CHOOSE_RESPAWN_HEX":
            if not self.asked:
                self.asked = True
                # A board tile that was not offered.
                bad = next(h for h in state.board.tiles
                           if hex_dict(h) not in options and free_hex(state, h))
                return Crooked(hex_dict(bad))
            # The second answer counts: any offered tile (all carry a token).
            return options[0]
        return None


# The six directions of Python's `Hex` (`HexDirection`: NE, E, SE, SW, W, NW) in (dq, dr).
_DIRS = [(1, -1), (1, 0), (0, 1), (-1, 1), (-1, 0), (0, -1)]

def defesa_forcada(name, defender, card, seed, modo, sem_movimento, lines):
    return lambda: DefesaForcada(name, defender, card, seed, modo, sem_movimento, lines)


# Forced defense that Python only executes through a rare path: 1853-1854 (the defender cannot
# move). Line 1822 (`should_skip`) the stack loop already skips before calling the step: not reachable.
TEMAS = {
    "protecao": [TotemSalvaLacaio, ProtecaoPorDescarte],
    "movimento": [EmpurraoComMinas],
    "ultimatos": [
        ultimato("ultimato-tigerclaw", "Tigerclaw", 2106, ["blink_strike", "blend_into_shadows"],
                 {"scripts/tigerclaw_effects.py": list(range(1043, 1112))}),
        ultimato("ultimato-snorri", "Snorri", 2109, ["inscribe_the_runes", "rune_sigils"],
                 {"scripts/snorri_effects.py": list(range(67, 87))}, blue=True),
        ultimato("ultimato-min", "Min", 2108, ["fast_as_lightning"],
                 {"scripts/min_effects.py": list(range(855, 925))}),
    ],
    "respawn": [RespawnTorto, NecromanciaTorta],
    "razzle": [lambda: RazzleEspelhado("razzle-espelhado-1", 2111, 1),
               lambda: RazzleEspelhado("razzle-espelhado-2", 2112, 2)],
    "acao": [
        RepeticaoProibida,
        defesa_forcada("defesa-forcada-impedida", "Brogan", "mad_dash", 2104, 1, True,
                       [1853, 1854]),
    ],
}


# ---- the recording -------------------------------------------------------------------------------------


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--tema", required=True, choices=sorted(TEMAS))
    ap.add_argument("--out", required=True)
    ap.add_argument("--medir", action="store_true", help="says which of the requested lines were executed")
    ap.add_argument("--so", help="only this situation")
    a = ap.parse_args()
    import goa2

    _let_crooked_pass()
    ref = goa2.__file__.rsplit("/src/", 1)[0]
    scenarios = [make() for make in TEMAS[a.tema] if True]
    scenarios = [sc for sc in scenarios if not a.so or sc.name == a.so]
    monitor = None
    if a.medir:
        import cacar_linhas as cl
        targets = {}
        for c in scenarios:
            for path, lines in c.lines.items():
                targets.setdefault(path, []).extend(lines)
        cl._init(targets)
        live, monitor = cl._W["live"], cl._W["mon"]
    else:
        live = tg.install_hooks()
    with open(a.out, "w") as f:
        for sc in scenarios:
            DirectedAgent.scenario = sc
            if monitor:
                cl._W["hits"].clear()
                monitor.restart_events()
            t = sc.table
            views = tg.Views(0, full=False)
            record, result = tg.play(live, ref, t["map"], t["red"], t["blue"], t["game_type"],
                                     t["seed"], "random", 2, None, views)
            record["game"]["scenario"] = sc.name
            f.write(json.dumps(record, separators=(",", ":")) + "\n")
            msg = (f"{sc.name}: {result.reason} r{result.rounds} "
                   f"{len(record['decisions'])} decisions")
            if monitor:
                got = {f"{p.removeprefix(cl._W['goa2src'])}:{n}" for p, n in cl._W["hits"]}
                want = {f"{p}:{n}" for p, ls in sc.lines.items() for n in ls}
                msg += f"; lines {len(got & want)} of {len(want)}"
                if len(want) > 12:  # an interval: shows what was executed
                    msg += f", executed {sorted(int(x.rsplit(':', 1)[1]) for x in got & want)}"
                elif want - got:
                    msg += f", missing {sorted(want - got)}"
            print(msg, flush=True)


if __name__ == "__main__":
    main()
