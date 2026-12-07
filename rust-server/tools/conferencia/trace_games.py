"""Gravador de partidas do motor de referência, para a conferência de regras do Rust.

Joga partidas com um jogador aleatório e grava, a cada decisão, o resumo do estado, o que o
motor ofereceu (em ordem canônica, para a ordem interna dos conjuntos do Python não contar)
e o que foi escolhido. O Rust refaz a partida seguindo as mesmas escolhas e tem de chegar às
mesmas ofertas e aos mesmos resumos, decisão a decisão.

Uso (da raiz deste repo, com o Python da referência):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/trace_games.py \
      --red Arien --blue Brogan --seeds 1-20 --out tests/fixtures/traces/arien-brogan.jsonl
"""

import argparse
import json
import random
import time

from automata.harness.game_runner import continue_game
from automata.agents.contracts import PlanningDecision
from automata.runtime.effects import register_all_effects
from goa2.domain.input import selection_value
from goa2.engine.setup import GameSetup

REF_MAPS = "src/goa2/data/maps"


def canon(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":"))


def card_id(c):
    return None if c is None else str(c.id)


def digest(state):
    """Resumo do estado que o Rust tem de reproduzir."""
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


class TraceAgent:
    """Escolhe ao acaso entre as opções em ordem canônica e grava tudo."""

    def __init__(self, seed, log):
        self.rng = random.Random(seed)
        self.log = log

    def choose_planning(self, state, hero):
        hand = sorted(hero.hand, key=lambda c: str(c.id))
        rec = {"kind": "planning", "hero": str(hero.id), "options": [card_id(c) for c in hand],
               "state": digest(state)}
        if not hand:
            rec["answer"] = None
            self.log.append(rec)
            return PlanningDecision.pass_()
        card = self.rng.choice(hand)
        rec["answer"] = card_id(card)
        self.log.append(rec)
        return PlanningDecision.commit(card)

    def choose_input(self, state, request, **_):
        rec = {"kind": "input", "type": request.request_type.value, "player": request.player_id,
               "can_skip": request.can_skip, "state": digest(state)}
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
            if options and not (request.can_skip and self.rng.random() < 0.1):
                answer = self.rng.choice(options)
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


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--red", required=True)
    ap.add_argument("--blue", required=True)
    ap.add_argument("--map", default="forgotten_island")
    ap.add_argument("--game-type", default="LONG")
    ap.add_argument("--seeds", default="1-10")
    ap.add_argument("--max-rounds", type=int, default=None)
    ap.add_argument("--out", required=True)
    a = ap.parse_args()

    import goa2
    ref = goa2.__file__.rsplit("/src/", 1)[0]
    register_all_effects()
    red, blue = a.red.split(","), a.blue.split(",")
    with open(a.out, "w") as f:
        for seed in seeds(a.seeds):
            state = GameSetup.create_game(map_path=f"{ref}/{REF_MAPS}/{a.map}.json", red_heroes=red,
                                          blue_heroes=blue, game_type=a.game_type, seed=seed)
            log = []
            agent = TraceAgent(seed, log)
            agents = {str(h.id): agent for t in state.teams.values() for h in t.heroes}
            head = {"map": a.map, "red": red, "blue": blue, "game_type": a.game_type, "seed": seed,
                    "rules_version": state.rules_version, "initial": digest(state)}
            t0 = time.perf_counter()
            result = continue_game(state, agents, max_rounds=a.max_rounds)
            secs = time.perf_counter() - t0
            f.write(json.dumps({"game": head, "decisions": log,
                                "end": {"winner": result.winner, "reason": result.reason,
                                        "rounds": result.rounds, "final": digest(state)},
                                "seconds": round(secs, 3)}, separators=(",", ":")) + "\n")
            print(f"seed {seed}: {result.reason} {result.winner} r{result.rounds} "
                  f"{len(log)} decisões {secs:.2f}s")


if __name__ == "__main__":
    main()
