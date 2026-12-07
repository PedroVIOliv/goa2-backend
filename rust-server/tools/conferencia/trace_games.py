"""Gravador de partidas do motor de referência, para a conferência de regras do Rust.

Joga partidas com um jogador aleatório e grava, a cada decisão, o resumo do estado, o que o
motor ofereceu (em ordem canônica, para a ordem interna dos conjuntos do Python não contar)
e o que foi escolhido. O Rust refaz a partida seguindo as mesmas escolhas e tem de chegar às
mesmas ofertas e aos mesmos resumos, decisão a decisão.

Cada partida leva também os pontos de retomada (`points`): fotos completas do estado em
momentos de pilha vazia (o começo de cada turno e o fim do turno 4), para o Rust conferir
cada trecho da partida sozinho (`snapshot` abaixo, `src/snapshot.rs` no Rust).

O que o frontend recebe (`docs/pesquisa/contrato-frontend.md`, seções 5 e 6) também é gravado:

- `events` (em toda decisão, e em `end`): os `GameEvent` que o motor emitiu desde a decisão
  anterior ter sido aplicada até esta ser pedida, completos e na ordem em que saíram. Entram
  os de passos que abortaram e os que saem junto com o pedido. `end.events` são os que
  vieram depois da última decisão (o fim da partida). Origem: `process_stack`
  (`goa2/engine/handler.py`) junta `StepResult.events` de cada passo, inclusive dos
  abortados; `GameSession._build_result` (`goa2/engine/session.py`) os põe em
  `SessionResult.events`; o servidor (`goa2/server/ws.py`, `routes_games.py`) os manda com
  `ev.model_dump()`. O gravador espia `_build_result` (ver `main`), então o que fica aqui é
  o `SessionResult.events` de cada comando, antes de `events_for_viewer` (o filtro de
  informação oculta por jogador). Formato: `model_dump(mode="json")`, o mesmo do fio.
- `request` (nas decisões `input`): `InputRequest.to_dict()`, o que o servidor manda ao
  jogador (`input_request_for_viewer`, antes de limitar o `UPGRADE_PHASE` ao jogador), com o
  `prompt`. Sem `request_id`: é do harness (`harness-request-N`), não da regra. `can_rollback`
  nunca aparece: o harness cria a sessão sem fotos de desfazer (`create_rollback_snapshots=
  False`), e o servidor ao vivo liga a marca nos pedidos do dono do turno. As `options`
  canônicas ao lado continuam como sempre foram.

Cada partida leva ainda `coverage`: o que o Python executou nela (ganchos e passos de cada
efeito de carta, classes de passo e de filtro; ver `medir_cobertura.py`), para
`cobertura.py` e `gravar_cobertura.py`. O Rust não lê esse campo. `--no-coverage` o desliga.

`--agent primary` joga com a variante que prefere a ação principal da carta (90% das vezes) e
quase nunca pula o que pode ser pulado. `--agent close` faz o mesmo e, ao escolher uma casa, vai
(80% das vezes) para a mais perto de um herói inimigo; `--agent group`, para a mais perto de um
aliado (sem aliado, de um inimigo). Juntar os heróis é o que faz rodar os efeitos que dependem de
herói ao lado ou no raio. O padrão (`random`) é o `RandomAgent` de sempre.

Uso (da raiz deste repo, com o Python da referência; `regravar_fixtures.py` roda todos):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/trace_games.py \
      --red Arien --blue Brogan --seeds 1-3 --out tests/fixtures/traces/arien-brogan.jsonl
  gzip -f tests/fixtures/traces/arien-brogan.jsonl

`setups.jsonl.gz` são só criações (`--max-rounds 0`, sementes 1-4), concatenadas na ordem:
  --map across_the_river --red Arien,Wasp,Garrus,Bain --blue Tigerclaw,Brogan,Silverarrow,Whisper
  --map forgotten_island --red Arien,Wasp,Garrus --blue Tigerclaw,Brogan,Silverarrow
  --map magma_and_ice --red Arien,Wasp,Garrus,Bain,Gydion
                      --blue Tigerclaw,Brogan,Silverarrow,Whisper,Takahide
  --map narrow_passages --red Bain,Whisper --blue Min,Misa --game-type QUICK
  --map vexing_cliffs_v2 --red Snorri --blue Ursafar --game-type QUICK
"""

import argparse
import json
import random
import time

import medir_cobertura  # ao lado deste arquivo
from automata.harness.game_runner import continue_game
from automata.agents.contracts import PlanningDecision
from automata.runtime.effects import register_all_effects
from goa2.domain.input import selection_value
from goa2.engine.session import GameSession
from goa2.engine.setup import GameSetup
from pydantic_core import to_jsonable_python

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


def hex_list(h):
    return [h.q, h.r]


def wire_request(request):
    """O pedido como o servidor o manda (`to_dict()`), menos o `request_id` do harness."""
    wire = request.to_dict()
    wire.pop("request_id", None)
    return to_jsonable_python(wire)


# Campos de `ActiveEffect` que o Rust representa (`src/active.rs`); os de EFFECT_UNMODELED
# com valor diferente do padrão fazem o ponto ser pulado.
EFFECT_FIELDS = {
    "id", "source_id", "source_card_id", "effect_type", "scope", "restrictions",
    "displacement_blocks", "except_card_colors", "except_attacker_ids", "basic_attacks_only",
    "non_basic_attacks_only", "stat_type", "stat_value", "apply_stat_value_only_if_result_at_least",
    "max_value", "limit_actions_only", "duration", "created_at_turn", "created_at_round",
    "is_active", "blocks_enemy_actors", "blocks_friendly_actors", "blocks_self",
    "origin_action_type", "origin_attack_is_basic", "allowed_discard_colors",
    "protected_minion_types",
}
EFFECT_UNMODELED = (
    "token_id", "subject_id", "granted_passive_effect_id", "passive_uses_this_turn", "marker_type",
    "split_axis", "split_value", "isolated_hex", "named_color", "barrier_radius",
    "barrier_origin_id", "sacrifice_origin_token", "discard_or_defeat", "finishing_steps",
    "grants_pass_through_obstacles", "controlled_card_id",
)


def snapshot(state, point, decision):
    """Foto completa do estado num ponto de pilha vazia: o Rust retoma a partida dali.

    `decision` é o índice da próxima decisão gravada. O que o `State` do Rust ainda não
    representa vai em `unsupported`, e o Rust pula o ponto em vez de adivinhar.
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
    unsupported += [f"marcador {m.type.value}" for m in state.markers.values() if m.is_placed]
    for name in ("pending_second_cards", "planning_done", "pending_upgrades", "acting_piece_id"):
        if getattr(state, name):
            unsupported.append(name)
    tokens = {t.value: [str(k.id) for k in ks] for t, ks in state.token_pool.items()}
    token_ids = {i for ks in tokens.values() for i in ks}
    unsupported += [f"entidade {e}" for e in state.misc_entities if str(e) not in token_ids]
    unsupported += [f"ficha no tabuleiro {e}" for e in state.entity_locations if str(e) in token_ids]
    heroes, cards = {}, {}
    for team in state.teams.values():
        for h in team.heroes:
            for name in ("extra_turn_card", "rune_slots", "wish_cast_count", "markers"):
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
            }
            all_cards = [*h.deck, *([h.ultimate_card] if h.ultimate_card else []), *h.spells]
            for c in all_cards:
                # `is_active_base` (carta "virada" por ter efeito) não é representado: só a
                # seleção de carta do Ursafar o lê.
                if c.initiative_override is not None or c.enraged_active_override or c.metadata:
                    unsupported.append(f"carta {c.id}: estado de efeito")
                cards[str(c.id)] = [c.state.value, c.is_facedown, c.played_this_round,
                                    c.passive_uses_this_turn]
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
    }


# Variante `primary`: chance de escolher a ação principal no menu da carta e de pular o que
# pode ser pulado (o `random` pula 10%).
PRIMARY_BIAS = 0.9
PRIMARY_SKIP = 0.03
CLOSE_BIAS = 0.8


def hex_distance(option, hex_):
    """Distância em casas entre uma opção (`{"q", "r", "s"}`) e uma casa do estado (`Hex`)."""
    dq, dr = option["q"] - hex_.q, option["r"] - hex_.r
    return (abs(dq) + abs(dr) + abs(dq + dr)) // 2


class TraceAgent:
    """Escolhe ao acaso entre as opções em ordem canônica e grava tudo.

    Com `primary`, prefere a ação principal da carta (`CHOOSE_ACTION`, opção "Primary: ...").
    Com `approach` ("enemy" ou "ally"), além disso, escolhe a casa mais perto de um herói
    inimigo ou aliado.
    """

    def __init__(self, seed, log, points, events, primary=False, approach=None):
        self.primary = primary or approach is not None
        self.approach = approach
        self.skip_chance = PRIMARY_SKIP if self.primary else 0.1
        self.rng = random.Random(seed)
        self.log = log
        self.points = points
        self.events = events

    def take_events(self):
        """Eventos emitidos desde a decisão anterior (o gancho de `main` os junta aqui)."""
        taken, self.events[:] = list(self.events), []
        return taken

    def choose_planning(self, state, hero):
        # Ponto de retomada: a primeira decisão de planejamento de cada turno (quem ficou sem
        # carta já pode ter passado).
        last = self.points[-1]
        if (state.round, state.turn) != (last["round"], last["turn"]):
            point = "round_start" if state.turn == 1 else "turn_start"
            self.points.append(snapshot(state, point, len(self.log)))
        hand = sorted(hero.hand, key=lambda c: str(c.id))
        rec = {"kind": "planning", "hero": str(hero.id), "options": [card_id(c) for c in hand],
               "state": digest(state), "events": self.take_events()}
        if not hand:
            rec["answer"] = None
            self.log.append(rec)
            return PlanningDecision.pass_()
        card = self.rng.choice(hand)
        rec["answer"] = card_id(card)
        self.log.append(rec)
        return PlanningDecision.commit(card)

    def closest_hex(self, state, me, options, fallback):
        """Com chance `CLOSE_BIAS`, uma das casas mais perto do herói de que se aproxima."""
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
    ap.add_argument("--out", required=True)
    a = ap.parse_args()

    import goa2
    import goa2.engine.phases as phases
    ref = goa2.__file__.rsplit("/src/", 1)[0]
    register_all_effects()
    cov = None if a.no_coverage else medir_cobertura.install()
    red, blue = a.red.split(","), a.blue.split(",")

    # Ponto de retomada no fim do turno 4: `start_end_phase` roda com a pilha vazia (o
    # FindNextActorStep já saiu), os efeitos do turno já expiraram e o EndPhaseStep ainda
    # não entrou. O Rust carrega a foto e chama o seu `start_end_phase`.
    live = {}
    original_start_end_phase = phases.start_end_phase

    def start_end_phase(state):
        if state is live.get("state"):
            live["points"].append(snapshot(state, "end_phase", len(live["log"])))
        original_start_end_phase(state)

    phases.start_end_phase = start_end_phase

    # Eventos: espia o `SessionResult.events` de cada comando da sessão (ver o topo do arquivo).
    # Só lê o resultado e o devolve igual; o motor e as decisões não mudam.
    original_build_result = GameSession._build_result

    def build_result(self, *args, **kwargs):
        result = original_build_result(self, *args, **kwargs)
        if self.state is live.get("state"):
            live["events"].extend(ev.model_dump(mode="json") for ev in result.events)
        return result

    GameSession._build_result = build_result

    with open(a.out, "w") as f:
        for seed in seeds(a.seeds):
            state = GameSetup.create_game(map_path=f"{ref}/{REF_MAPS}/{a.map}.json", red_heroes=red,
                                          blue_heroes=blue, game_type=a.game_type, seed=seed)
            log = []
            points = [snapshot(state, "round_start", 0)]
            events = []
            live.update(state=state, log=log, points=points, events=events)
            agent = TraceAgent(seed, log, points, events, primary=a.agent == "primary",
                               approach={"close": "enemy", "group": "ally"}.get(a.agent))
            if cov:
                cov.start(state)
            agents = {str(h.id): agent for t in state.teams.values() for h in t.heroes}
            head = {"map": a.map, "red": red, "blue": blue, "game_type": a.game_type, "seed": seed,
                    "rules_version": state.rules_version, "initial": digest(state)}
            if a.agent != "random":
                head["agent"] = a.agent
            t0 = time.perf_counter()
            result = continue_game(state, agents, max_rounds=a.max_rounds)
            secs = time.perf_counter() - t0
            record = {"game": head, "decisions": log, "points": points,
                      "end": {"winner": result.winner, "reason": result.reason,
                              "rounds": result.rounds, "final": digest(state),
                              "events": agent.take_events()},
                      "seconds": round(secs, 3)}
            if cov:
                record["coverage"] = {
                    **cov.export(),
                    "levels": {str(h.id): h.level for t in state.teams.values()
                               for h in t.heroes},
                }
                cov.start(None)
            f.write(json.dumps(record, separators=(",", ":")) + "\n")
            print(f"seed {seed}: {result.reason} {result.winner} r{result.rounds} "
                  f"{len(log)} decisões {secs:.2f}s")


if __name__ == "__main__":
    main()
