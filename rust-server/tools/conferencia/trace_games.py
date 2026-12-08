"""Gravador de partidas do motor de referência, para a conferência de regras do Rust.

Joga partidas com um jogador aleatório e grava, a cada decisão, o resumo do estado, o que o
motor ofereceu (em ordem canônica, para a ordem interna dos conjuntos do Python não contar)
e o que foi escolhido. O Rust refaz a partida seguindo as mesmas escolhas e tem de chegar às
mesmas ofertas e aos mesmos resumos, decisão a decisão.

Cada partida leva também os pontos de retomada (`points`): fotos completas do estado em
momentos de pilha vazia (o começo de cada turno e o fim do turno 4), para o Rust conferir
cada trecho da partida sozinho (`snapshot` abaixo, `src/engine/snapshot.rs` no Rust).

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

`token_state` (em cada ponto de retomada): `{id: [dono ou null, is_immune_to_enemy_actions, is_facedown,
is_passable]}` de cada ficha do `token_pool`. Com ele o Rust carrega a foto com ficha no tabuleiro
(`src/engine/snapshot.rs: load_tokens`); sem ele o ponto era pulado.

`--views` grava a visão por jogador (`docs/pesquisa/servidor-rust.md`, seção 4.3). A cada decisão,
`vh: [cru, canônico]`: cada um é a lista de CRC-32, um por destinatário (cada herói na ordem da
mesa e depois o espectador), da mensagem que ele receberia: `{view, input_request (se recebe),
awaiting_input, events (se houve, já filtrados)}`, montada como o servidor a monta
(`goa2/server/ws.py: _build_state_update`), com o relógio num instante fixo e sem `request_id`.
"Cru" é o JSON como vai no fio (`pydantic_core.to_json`); "canônico" é o mesmo com as chaves
ordenadas (`json.dumps(sort_keys=True)`). `--views-full N` grava também, a cada N decisões
(a 0, a N, a 2N...), `vf`: a mensagem inteira de cada destinatário, para o `cargo test` mostrar
a diferença campo a campo sem o Python; `--views-full-games K` limita isso às K primeiras
partidas da execução. `dump_view.py` imprime as visões de uma decisão qualquer.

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
  --map vexing_cliffs --red Arien,Wuk --blue Brogan,Tali --game-type QUICK
  --map vexing_cliffs_v2 --red Snorri --blue Ursafar --game-type QUICK
"""

import argparse
import json
import random
import time
import zlib

import medir_cobertura  # ao lado deste arquivo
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
            if h.rune_slots:
                # Só entra com runas postas (o Snorri): as fixtures dos outros heróis não mudam.
                heroes[str(h.id)]["rune_slots"] = [h.rune_slots[i].value for i in (1, 2, 3, 4)]
            if h.spells:
                # Só o herói com feitiços (o Gydion): o livro, os lançados e a conta do Wish.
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
    """O pedido como o servidor o manda (`to_dict()`), menos o `request_id` do harness."""
    wire = request.to_dict()
    wire.pop("request_id", None)
    return to_jsonable_python(wire)


FIXED_NOW_MS = 1_000_000_000  # o relógio fica num instante fixo: ele não entra na conferência


class Stop(BaseException):
    """Para a partida (de dentro de um agente) sem que o `continue_game` a trate como erro."""


def payloads(state, request, events):
    """A mensagem de cada destinatário, como o servidor a montaria (`ws.py: _build_state_update`).

    Cada herói na ordem da mesa e depois o espectador. `request` é o `InputRequest` em aberto
    (ou `None`); `events`, a lista de eventos (JSON) emitidos desde a decisão anterior.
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
            asked.pop("request_id", None)  # é do harness, não da regra
            msg["input_request"] = asked
        msg["awaiting_input"] = awaiting_input_hero_ids(request, state)
        if events:
            msg["events"] = events_for_viewer(events, state, hero)
        out.append(msg)
    return out


def crc(data):
    return zlib.crc32(data)


def canonical_bytes(data):
    """Os bytes do JSON `data` com as chaves ordenadas em todos os níveis."""
    return json.dumps(json.loads(data), sort_keys=True, separators=(",", ":"),
                      ensure_ascii=False).encode()


def view_record(state, request, events, full):
    """Os campos `vh` (e `vf`, se `full`) de uma decisão."""
    msgs = payloads(state, request, events)
    raw = [to_json(m) for m in msgs]
    rec = {"vh": [[crc(r) for r in raw], [crc(canonical_bytes(r)) for r in raw]]}
    if full:
        rec["vf"] = [json.loads(r) for r in raw]
    return rec


class Views:
    """O que `--views` pede: os CRC a cada decisão e a visão inteira a cada `full_every`."""

    def __init__(self, full_every=0, full=True, stop_at=None):
        self.full_every, self.full, self.stop_at = full_every, full, stop_at
        self.cov = None  # o medidor de cobertura: montar a visão não é jogar, não conta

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


# Campos de `ActiveEffect` que o Rust representa (`src/engine/active.rs`); os de EFFECT_UNMODELED
# com valor diferente do padrão fazem o ponto ser pulado.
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
    # A Turret da Trinkets (registrada na primeira colocação) vai à parte: só o dono.
    turret_ids = {str(e.id) for e in state.misc_entities.values() if isinstance(e, Turret)}
    # As peças do herói de várias peças (Razzle) o Rust cria com o jogo: a foto só diz onde estão.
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
            # `enraged_active_override` não tem campo no Rust: é a conta "o herói tem a Unbound
            # Fury e está no nível 8" (`rules::card_is_active`). Só pula o ponto se o Python
            # discordar da conta.
            ult = h.ultimate_card
            override = h.level >= 8 and ult is not None and ult.id == "unbound_fury"
            for c in all_cards:
                # `is_active_base` (carta "virada" por ter efeito) vem dos efeitos ativos.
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
        # A ordem das entradas de `state.markers` (a visão lista as devolvidas também) e os
        # marcadores colocados: [alvo, valor, quem colocou].
        "marker_order": [t.value for t in state.markers],
        "markers": {t.value: [m.target_id, m.value, m.source_id]
                    for t, m in state.markers.items() if m.is_placed},
        "card_guess": state.card_guess,
    }


# Variante `primary`: chance de escolher a ação principal no menu da carta e de pular o que
# pode ser pulado (o `random` pula 10%).
PRIMARY_BIAS = 0.9
PRIMARY_SKIP = 0.03
CLOSE_BIAS = 0.8
# Com a janela da segunda carta aberta (Emmitt com a ultimate), a chance de encerrar com uma carta só.
FINISH_CHANCE = 0.3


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
        if self.views:
            self.views.add(rec, state, None, len(self.log))
        if not hand:
            rec["answer"] = None
            self.log.append(rec)
            return PlanningDecision.pass_()
        if hero.id in state.pending_inputs:
            # A janela da segunda carta (Alternative Timelines, do Emmitt): o `driver` só volta a
            # perguntar enquanto ela está aberta, e a resposta é a segunda carta ou "FINISH".
            if self.rng.random() < FINISH_CHANCE:
                rec["answer"] = "FINISH"
                self.log.append(rec)
                return PlanningDecision.finish()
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
    """Liga os ganchos que espiam o motor (sem mudá-lo) e devolve o estado compartilhado, `live`."""
    import goa2.engine.phases as phases
    register_all_effects()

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
    return live


def play(live, ref, map_name, red, blue, game_type, seed, agent_name, max_rounds, cov=None,
         views=None):
    """Joga uma partida; devolve o registro dela (o que vai numa linha do arquivo)."""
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
                    help="grava a visão de cada destinatário (vh) a cada decisão")
    ap.add_argument("--views-full", type=int, default=0, metavar="N",
                    help="com --views, grava também a visão inteira (vf) a cada N decisões")
    ap.add_argument("--views-full-games", type=int, default=1, metavar="K",
                    help="com --views-full, só nas K primeiras partidas da execução (1)")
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
                  f"{len(record['decisions'])} decisões {record['seconds']:.2f}s")


if __name__ == "__main__":
    main()
