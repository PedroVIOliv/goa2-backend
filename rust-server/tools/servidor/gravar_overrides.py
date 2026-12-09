"""Grava os overrides do motor de referência, para a conferência da F7.

Cobre `PROPOSE_OVERRIDE`, `VOTE_OVERRIDE` e `CANCEL_OVERRIDE` das famílias `patch`, `unstick` e
`reveal_player` (as 19 operações do `goa2/engine/overrides.py`), com as jogadas que as cercam.

Sem subir servidor, como o `gravar_prejogo.py`: cada mensagem passa pelo **tratador de verdade**
(`ws._handle_override_message`, que devolve as mensagens por destinatário) sobre um `ManagedGame`
montado à mão, e as jogadas comuns passam pelos tratadores de sempre.

Cada partida é um arquivo `.jsonl`: a primeira linha é a criação (`setup`, `heroes`, `hero_names`)
e cada linha seguinte é um passo (`n`, `kind`, `hero`, `msg`, `digest`, `log`):

- `kind: "ws"`: uma jogada comum (só o resumo do estado e o log são conferidos; as respostas já
  têm fixtures próprias);
- `kind: "ov"`: uma mensagem de override. `recv` traz, por destinatário (cada herói e `spectator`),
  a lista do que ele recebeu, em ordem: `{"crc": [cru, canônico]}` para uma `STATE_UPDATE` (com os
  ids sorteados trocados por `"ID"`) e `{"msg": ...}` para as demais (com `proposal_id` e
  `expires_at` trocados por `"ID"` e `"T"`). `error: true` quando o Python levantou `ValueError`
  (vira um `ERROR` só ao autor);
- `msg`: o que o cliente mandou; o `proposal_id` da proposta em aberto vai como `"OPEN"` e o
  `request_id` de um `SUBMIT_INPUT` como `"CURRENT"` (o Rust põe os dele);
- `digest`: o resumo do estado (`trace_games.digest`);
- `log`: os registros que o Python gravou no log de decisões neste passo, sem o `ts`.

Uso (da raiz deste repo, com o Python da referência):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/servidor/gravar_overrides.py \\
      --out tests/fixtures/overrides
  gzip -f tests/fixtures/overrides/*.jsonl

As partidas:
- `valores-e-tabuleiro`: Arien contra Brogan, no planejamento: recusas na proposta (texto do
  Pydantic), valores, peças no tabuleiro, marcadores, efeitos, as operações que só existem no
  meio da resolução recusadas, revelar um jogador e os caminhos da votação (não, cancelar, voto
  fora de hora);
- `fluxo-e-cartas`: o mesmo duelo até a resolução: destravar (`skip_input`, `abort_action`,
  `force_actor`, `end_turn`), refazer o pedido com a peça movida, cartas entre zonas, fim de jogo
  por vidas (no planejamento e na resolução) e a partida ressuscitada;
- `itens`: duas rodadas com ouro de trapaça até a melhoria; troca de carta de item, itens e
  efeito com carta de origem;
- `pecas-razzle`: Razzle contra Brogan: o id do herói de várias peças vale pela única peça no
  tabuleiro, e com nenhuma ou mais de uma a operação é recusada (`ambiguous_entity`);
- `votacao-2x2`: dois contra dois conectados: o limiar de 3, votos, recusa por impossibilidade,
  cancelar e o espectador que só assiste;
- `efeitos-completos`: o `add_effect` com o `ActiveEffect` inteiro (ficha, escopo de linha e de
  zona, casa de origem, divisão e isolamento da topologia, barreira, cor nomeada) e o
  BASIC_ACTION_STAT_BONUS, com a rodada jogada por cima para os efeitos pesarem nas contas;
- `efeitos-piso` (lote D): o piso `apply_stat_value_only_if_result_at_least` de um efeito de valor
  (`get_computed_stat`), que só a Cordelia (herói beta) usa;
- `melhoria-sem-opcoes`: o `UPGRADE_PHASE` com todo herói pendente só com cartas de nível III
  (montado com `move_card`): o pedido sai sem opção e a resposta o repete;
- `aborto-combate`, `repeticao-razzle-*`, `necromancia-refeita` (lote C): o `force_actor`, o
  `place_entity` e o `move_entity` montam estados que o jogo comum não alcança (abortar a ação com
  o combate já na pilha, a repetição de ação do herói de várias peças, o respawn por faixa refeito);
- `torta-machado-corpo-a-corpo`, `torta-machado-a-distancia`, `torta-movimento` (lote C): a bateria
  de respostas tortas (`selecoes_tortas.py`) a um `SELECT_NUMBER`, `SELECT_UNIT`, `SELECT_CARD` e
  `SELECT_HEX` (passos `kind: "torta"`; o Rust recusa o que o Python aceita e pergunta de novo).
"""

import argparse
import asyncio
import json
import sys
import tempfile
from pathlib import Path
from types import SimpleNamespace

import gravar_prejogo as gp  # noqa: E402  (a mesma pasta)
from selecoes_tortas import QUEBRA_O_PYTHON, pode_andar, selecoes  # noqa: E402
from automata.runtime.effects import register_all_effects
from goa2.server import ws
from pydantic_core import to_json

tg = gp.tg


def aceita(req, value):
    """Se o passo do Python (`SelectStep.resolve`) tomaria `value` como uma escolha válida do pedido:
    o `SKIP`, o número que o `int()` entende, a casa que o `Hex` entende e, nos outros tipos, a
    opção oferecida (comparada como o `in` do Python, que iguala `True` a `1` e `2.0` a `2`)."""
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
    """A escolha oferecida que o passo do Python entende por `value` (o que ele guarda no contexto)."""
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
    """O `Table` do pré-jogo com as mensagens de override."""

    def __init__(self, *args, hero_names=None, **kw):
        super().__init__(*args, **kw)
        self.registry = SimpleNamespace(save_game=lambda gid: None)
        self.hero_names = hero_names or {}
        self.game.hero_names = dict(self.hero_names)
        self.full_left = self.full

    watch_next = False

    async def say(self, hero, msg):
        """Uma jogada comum: só o resumo do estado e o log importam aqui."""
        reply, raised = await super().say(hero, msg)
        step = self.steps[-1]
        for key in ("reply", "updates", "full"):
            step.pop(key, None)
        step["kind"] = "ws"
        if self.watch_next:
            # O pedido que o Python deixou em aberto (tipo, texto e ids das opções): o teste confere
            # que o Rust pede o mesmo, para o que o digest não mostra (uma ação oferecida ou não).
            result = self.game.last_result
            request = result.input_request.to_dict() if result and result.input_request else None
            step["next"] = request and [request["type"], request.get("prompt"),
                                        [o["id"] if isinstance(o, dict) else o
                                         for o in request.get("options", [])]]
        return reply, raised

    async def play_round(self, limit=800, stop_at_upgrade=False, choose=None):
        """Responde a tudo com a primeira opção (na melhoria, o primeiro par) até o próximo
        planejamento ou o fim; com `stop_at_upgrade`, para diante do pedido de melhoria."""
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
            if who.startswith("team:"):  # pedido do time: qualquer herói dele responde
                who = next(str(h.id) for c, tm in self.state.teams.items()
                           if c.value == who[5:] for h in tm.heroes)
            selection = gp.pick(req)
            if choose is not None and (picked := choose(req)) is not None:
                selection = picked
            await self.say(who, {"type": "SUBMIT_INPUT", "request_id": req["request_id"],
                                 "selection": selection})

    async def play_until(self, stop, *, defend=None, choose=None, limit=60):
        """Responde com a primeira opção até `stop(pedido)` ser verdade (e o devolve), até o próximo
        planejamento ou o fim (devolve `None`). `defend`: a carta que `SELECT_CARD_OR_PASS` joga,
        quando está entre as opções. `choose(pedido)`: a resposta de um pedido, ou `None` para a
        primeira opção."""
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
            if who.startswith("team:"):  # pedido do time: qualquer herói dele responde
                who = next(str(h.id) for c, tm in self.state.teams.items()
                           if c.value == who[5:] for h in tm.heroes)
            selection = gp.pick(req)
            if req["type"] == "SELECT_CARD_OR_PASS" and defend in [o["id"] for o in req["options"]]:
                selection = defend
            elif choose is not None and (picked := choose(req)) is not None:
                selection = picked
            await self.say(who, {"type": "SUBMIT_INPUT", "request_id": req["request_id"],
                                 "selection": selection})
        raise SystemExit(f"{self.name}: o roteiro não chegou ao pedido")

    async def torta(self, hero, tipo, *, walker=0):
        """A bateria de respostas tortas (`selecoes_tortas.selecoes`) ao pedido em aberto, que tem de
        ser do `tipo`. Cada resposta é um passo `kind: "torta"` com o que o Python respondeu. As que
        o passo do Python aceitaria como escolha (`aceita`: o número que o `int()` entende, a casa
        que o `Hex` entende, uma opção oferecida, o `SKIP`) andariam o jogo e mudariam o pedido: só
        a de índice `walker` entre elas é mandada, por último, e a partida segue dali. O Rust
        recusa a resposta torta que o Python aceita e pergunta de novo (diferença de propósito,
        `docs/pesquisa/servidor-rust.md`, seção 7): o teste confere que o estado não mexe e que as
        demais saídas batem."""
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
                # A resposta andou o passo: o Rust a recusa, e o teste manda no lugar dela a escolha
                # que o Python entendeu, para as duas partidas seguirem juntas.
                step["resync"] = canonica(req, value)
                print(f"  torta {tipo} {label} andou: {step['outcome']} (escolha {step['resync']!r})")
        print(f"  ({len(walking)} aceitas: {[w[0] for w in walking]})")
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
            # O pedido que sobra: o mesmo (perguntou de novo) ou outro (a resposta andou o passo).
            asked = reply.get("input_request") or {}
            step["outcome"] = {"type": reply["type"], "result_type": reply.get("result_type"),
                               "next": [asked.get("type"), asked.get("prompt")]}
        return step

    async def answer(self, hero, selection):
        """Uma resposta certa ao pedido em aberto."""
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
        """Uma mensagem de override de `hero`, pelo tratador de verdade."""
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
        """A proposta de `who` e o voto "sim" de `other` (com 2 conectados, o limiar é 2)."""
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
    """Casas do mapa sem ninguém, em ordem fixa."""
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
    """Um `ActiveEffect` mínimo (bônus de ataque para todos), como o cliente o mandaria."""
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
        """Uma proposta que o Pydantic aceita fica aberta: o autor a cancela."""
        await t.ov(A, "PROPOSE_OVERRIDE", **kw)
        if t.game.pending_override is not None:
            await t.ov(A, "CANCEL_OVERRIDE", proposal_id="OPEN")

    hx = free_hexes(t)
    minions = [str(e) for e in t.state.entity_locations if str(e).startswith("minion_")]

    # Recusas na proposta: o texto vem da operação e do Pydantic.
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
    # Argumentos que o Pydantic aceita: texto com número, número com ponto, chave a mais.
    await ap("patch", "set_gold", {"hero_id": B, "value": "12", "extra": 1})
    await ap("patch", "set_gold", {"hero_id": A, "value": 7.0})
    await ap("patch", "set_gold", {"hero_id": A, "value": True})
    await ap("patch", "set_gold", {"hero_id": "hero_ninguem", "value": 7})
    await ap("patch", "set_gold", {"hero_id": A, "value": 7})

    # Valores.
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

    # Tabuleiro.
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

    # Marcadores.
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

    # Efeitos.
    await ap("patch", "add_effect", {"effect": effect_payload("eff_e_77", A)})
    await ap("patch", "add_effect", {"effect": effect_payload("eff_e_77", A)})
    await ap("patch", "add_effect", {"effect": effect_payload("eff_e_78", B, duration="THIS_TURN",
                                                              stat_type="DEFENSE", stat_value=-1)})
    await ap("patch", "remove_effect", {"effect_id": "eff_e_77"})
    await ap("patch", "remove_effect", {"effect_id": "eff_e_77"})

    # O que só faz sentido na resolução.
    await ap("unstick", "skip_input", {})
    await ap("unstick", "end_turn", {})
    await ap("unstick", "force_actor", {"hero_id": B})
    await ap("unstick", "force_actor", {"hero_id": "hero_ninguem"})

    # Revelar um jogador: o link vai só aos jogadores.
    await P(family="reveal_player")
    await P(family="reveal_player", args={"hero_id": "hero_ninguem"})
    await t.ov(A, "PROPOSE_OVERRIDE", family="reveal_player", args={"hero_id": B})
    await t.ov(B, "VOTE_OVERRIDE", proposal_id="OPEN", approve=True)
    await t.ov(B, "PROPOSE_OVERRIDE", family="reveal_player", args={"hero_id": A})
    await t.ov(A, "VOTE_OVERRIDE", proposal_id="OPEN", approve=True)

    # A votação: não, cancelar, voto fora de hora, duas propostas.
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

    # O planejamento: a resolução começa quando os dois confirmam.
    await t.say(A, {"type": "COMMIT_CARD", "card_id": gp.hand0(t, A)})
    await ap("unstick", "skip_input", {})
    await ap("unstick", "abort_action", {})
    await commit_all(t, [B])
    # O pedido em aberto: mexer na mesa o refaz (o `request_id` antigo deixa de valer).
    await ap("patch", "set_gold", {"hero_id": A, "value": 4})
    await ap("patch", "move_entity", {"entity_id": B, "hex": hx[0]})
    await ap("unstick", "force_actor", {"hero_id": B})
    await ap("unstick", "force_actor", {"hero_id": A})
    await ap("unstick", "skip_input", {})
    await ap("unstick", "abort_action", {})
    await ap("unstick", "end_turn", {})
    await t.play_until_planning()

    # O segundo turno: o primeiro já foi jogado (`resolved_turn_count` = 1).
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
    # A carta confirmada neste turno (`current`) também sai do lugar.
    await t.say(A, {"type": "COMMIT_CARD", "card_id": hand[0]})
    await mv(hand[0], "discard")
    await t.say(A, {"type": "COMMIT_CARD", "card_id": hand[0]})

    # Fim de jogo por vidas, no planejamento: resolvido na hora; depois a partida ressuscita.
    await ap("patch", "set_life_counters", {"team": "RED", "value": 0})
    await ap("patch", "set_gold", {"hero_id": A, "value": 3})
    await ap("patch", "set_life_counters", {"team": "RED", "value": 0})
    await ap("patch", "set_life_counters", {"team": "BLUE", "value": 2})
    await ap("patch", "set_life_counters", {"team": "RED", "value": 2})
    await ap("unstick", "end_turn", {})
    await t.play_until_planning()

    # Fim de jogo na resolução: a pilha refeita processa o `TriggerGameOverStep`; depois a
    # partida volta (com um ator em turno e com a mesa a procurar o próximo).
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
    # Ouro de trapaça nos dois; uma rodada inteira até a melhoria (o primeiro par de cada herói).
    for hero in (A, B):
        await t.say(hero, {"type": "CHEATS_GOLD", "hero_id": hero, "amount": 20})
    for _ in range(4):
        await commit_all(t, [A, B])
        await t.play_round()
    items = [(c.color.value, c.tier.value, c.id) for c in hero_of(t, A).deck
             if c.state.value == "ITEM"]
    assert items, "a rodada não chegou a uma melhoria"
    color, tier, item_id = items[0]
    sw = lambda hero, c, ti: ap("patch", "swap_item_card",  # noqa: E731
                                {"hero_id": hero, "color": c, "tier": ti})
    await sw(A, color, tier)
    await sw(A, color, tier)
    await sw(A, color, "III")
    await sw(A, "GREEN" if color != "GREEN" else "RED", tier)
    await sw("hero_ninguem", color, tier)
    # A irmã na mão, no descarte e a carta de item que não sai do lugar.
    sibling = next(c.id for c in hero_of(t, A).deck
                   if c.color.value == color and c.tier.value == tier and c.state.value != "ITEM")
    await ap("patch", "move_card", {"hero_id": A, "card_id": item_id, "zone": "hand"})
    await ap("patch", "move_card", {"hero_id": A, "card_id": sibling, "zone": "hand"})
    await sw(A, color, tier)
    await ap("patch", "move_card", {"hero_id": A, "card_id": sibling, "zone": "discard"})
    await sw(A, color, tier)
    await ap("patch", "move_card", {"hero_id": A, "card_id": sibling, "zone": "deck"})
    await sw(A, color, tier)
    # Os itens (o contador de cada atributo) e um efeito que nasce de uma carta.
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
    """A Razzle (várias peças): o id do herói vale pela peça só quando há uma no tabuleiro."""
    R, B = "hero_razzle", "hero_brogan"
    P1, P2 = "hero_razzle_piece_1", "hero_razzle_piece_2"
    t = OvTable(ref, "pecas-razzle", "forgotten_island", ["Razzle"], ["Brogan"], "LONG", True,
                20261205, workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(R, B, family, op, args)  # noqa: E731
    hx = free_hexes(t)
    home = where(t, P1)
    # Uma peça no tabuleiro: o id do herói vale por ela, e o id da peça também.
    await ap("patch", "move_entity", {"entity_id": R, "hex": hx[0]})
    await ap("patch", "move_entity", {"entity_id": P1, "hex": hx[1]})
    await ap("patch", "move_entity", {"entity_id": R, "hex": where(t, B)})
    await ap("patch", "move_entity", {"entity_id": P2, "hex": hx[2]})
    # A segunda peça entra: com duas, o id do herói é ambíguo (nas três operações).
    await ap("patch", "place_entity", {"entity_id": P2, "hex": hx[2]})
    await ap("patch", "move_entity", {"entity_id": R, "hex": hx[3]})
    await ap("patch", "remove_entity", {"entity_id": R})
    await ap("patch", "place_entity", {"entity_id": R, "hex": hx[3]})
    await ap("patch", "move_entity", {"entity_id": P2, "hex": hx[3]})
    await ap("patch", "place_entity", {"entity_id": "hero_razzle_piece_3", "hex": hx[4]})
    await ap("patch", "place_entity", {"entity_id": "hero_razzle_piece_9", "hex": hx[5]})
    # De volta a uma peça: o id do herói vale pela que sobrou.
    await ap("patch", "remove_entity", {"entity_id": P1})
    await ap("patch", "move_entity", {"entity_id": R, "hex": hx[4]})
    await ap("patch", "remove_entity", {"entity_id": "hero_razzle_piece_3"})
    await ap("patch", "remove_entity", {"entity_id": R})
    # Nenhuma peça: ambíguo ("no pieces on board"), e a peça fora do tabuleiro não se move.
    await ap("patch", "move_entity", {"entity_id": R, "hex": hx[5]})
    await ap("patch", "remove_entity", {"entity_id": R})
    await ap("patch", "move_entity", {"entity_id": P1, "hex": hx[5]})
    await ap("patch", "place_entity", {"entity_id": R, "hex": hx[5]})
    # A peça volta ao lugar de origem e a rodada se joga com ela.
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
    # O limiar é 3 de 4: um "sim" a mais não basta; o voto muda; o terceiro "sim" aplica.
    await prop(A, **gold(1))
    await vote(R, True)
    await vote(R, False)
    await vote(R, True)
    await vote(B, True)
    await vote(M, True)
    # Três "não" tornam o limiar impossível: recusada antes de todos votarem.
    await prop(B, **gold(2))
    await vote(M, False)
    await vote(A, False)
    await vote(R, False)
    # O proponente cancela; ninguém mais pode.
    await prop(R, **gold(3))
    await t.ov(A, "CANCEL_OVERRIDE", proposal_id="OPEN")
    await t.ov(R, "CANCEL_OVERRIDE", proposal_id="OPEN")
    await t.ov(R, "CANCEL_OVERRIDE", proposal_id="OPEN")
    # Uma operação de fluxo que vence e um efeito do tabuleiro recusado na hora de aplicar.
    await prop(M, family="patch", op="move_entity",
               args={"entity_id": A, "hex": where(t, B)})
    await vote(A, True)
    await vote(B, True)
    await prop(M, family="unstick", op="force_actor", args={"hero_id": R})
    await vote(B, True)
    await vote(R, True)
    # Revelar o link: o nome do jogador (ou o do herói) no resumo, o token só aos jogadores.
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
    """O `add_effect` com o modelo inteiro: o Python aceita tudo o que o `ActiveEffect` tem."""
    A, B = "hero_arien", "hero_brogan"
    t = OvTable(ref, "efeitos-completos", "forgotten_island", ["Arien"], ["Brogan"], "LONG",
                True, 20261206, workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(A, B, family, op, args)  # noqa: E731
    hx = free_hexes(t)
    # A ficha vem da reserva; o id sai do contador global de entidades (`totem_18` neste mapa).
    totem = str(next(k for ty, ks in t.state.token_pool.items() if ty.value == "totem"
                     for k in ks).id)
    add = lambda eid, source, **kw: ap("patch", "add_effect",  # noqa: E731
                                       {"effect": effect_payload(f"eff_e_{eid}", source, **kw)})

    def scope(shape, **kw):
        return {"scope": {"shape": shape, "affects": "all_units", **kw}}

    # Escopos: linha (direção só informada), zona, casa fixa e casa fora do mapa.
    await add(100, A, **scope("line", range=4, origin_id=A, direction=1))
    await add(101, B, **scope("line", range=3, origin_id=B), stat_type="DEFENSE", stat_value=1)
    await add(102, A, **scope("zone", origin_id=A), stat_type="DEFENSE", stat_value=2)
    await add(103, A, **scope("radius", range=2, origin_hex=hx[0]), stat_type="MOVEMENT",
              stat_value=1)
    await add(104, A, **scope("zone", origin_hex={"q": 50, "r": 50, "s": -100}))
    await add(105, B, **scope("point", origin_hex=where(t, A)), stat_type="INITIATIVE",
              stat_value=3)
    await add(106, A, **scope("adjacent", origin_id=B, origin_hex=where(t, B)))
    # BASIC_ACTION_STAT_BONUS: o mesmo valor em todas as ações básicas de quem está no escopo.
    for eid, stat, value, sc in ((110, "ATTACK", 2, scope("global")),
                                 (111, "MOVEMENT", 1, scope("radius", range=3, origin_id=A)),
                                 (112, "DEFENSE", -1, scope("adjacent", origin_id=B))):
        await add(eid, A, effect_type="basic_action_stat_bonus", stat_type=stat,
                  stat_value=value, **sc)
    # Preso a uma ficha: sobrevive à duração e sai com ela. A ficha vem da reserva.
    await ap("patch", "place_entity", {"entity_id": totem, "hex": hx[1]})
    await add(120, A, token_id=totem, duration="PASSIVE",
              **scope("adjacent", origin_id=totem), stat_type="DEFENSE", stat_value=1)
    await add(122, A, token_id=totem, effect_type="minion_protection",
              duration="THIS_ROUND", sacrifice_origin_token=True,
              protected_minion_types=["MELEE"], **scope("adjacent", origin_id=totem))
    # Topologia, barreira da Wasp e cor nomeada.
    await add(130, A, effect_type="static_barrier", barrier_radius=2, barrier_origin_id=B,
              **scope("radius", range=3, origin_id=A))
    await add(132, A, effect_type="topology_split", split_axis="q", split_value=0,
              **scope("global", origin_id=A))
    await add(133, A, effect_type="topology_isolation", split_axis="r", split_value=1,
              isolated_hex=where(t, A), **scope("global", origin_id=A))
    await add(135, B, named_color="GOLD", marker_type="venom", **scope("global"))
    await add(136, B, named_color="PURPLE", **scope("global"))
    # Fora daqui, por serem recusados pelo Rust (o texto do Pydantic não se reproduz, e o modelo
    # reduzido não guarda): `finishing_steps`, `granted_passive_effect_id`, um id que não é de
    # unidade e um `split_axis` fora de q, r e s.
    await ap("patch", "remove_effect", {"effect_id": "eff_e_120"})
    # Os efeitos pesam nas contas da rodada: pedidos, valores e movimentos mudam.
    await commit_all(t, [A, B])
    await t.play_round()
    await ap("patch", "remove_entity", {"entity_id": totem})
    await commit_all(t, [A, B])
    await t.play_round()
    t.close()
    return t


async def efeitos_piso(ref, workdir, full):
    """O piso `apply_stat_value_only_if_result_at_least` de um efeito de valor (`get_computed_stat`):
    só a Cordelia (herói beta) o usa, e o `add_effect` do override o monta. O bônus vale se o valor já
    somado com ele chega ao piso, e o seguinte confere o resultado do anterior; o que não chega é
    recusado sem mexer no valor. Movimento e iniciativa, com a rodada jogada por cima: os pedidos de
    casa (o alcance) e a ordem dos turnos pesam o valor."""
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
    for hero in (A, B):  # uma carta com movimento: o pedido de casa mostra o alcance já somado
        card = next(str(c.id) for c in sorted(hero_of(t, hero).hand, key=lambda c: str(c.id))
                    if "MOVEMENT" in {a.name for a in c.secondary_actions}
                    or c.primary_action.name == "MOVEMENT")
        await t.say(hero, {"type": "COMMIT_CARD", "card_id": card})
    await t.play_round(choose=lambda req: "MOVEMENT" if req["type"] == "CHOOSE_ACTION"
                       and any(o["id"] == "MOVEMENT" for o in req["options"]) else None)
    t.close()
    return t


async def melhoria_sem_opcoes(ref, workdir, full):
    """`ResolveUpgradesStep` com herói pendente e só cartas de nível III na mão: o pedido sai sem
    opção alguma e qualquer resposta o faz sair de novo (só um override monta o caso)."""
    A, B = "hero_arien", "hero_brogan"
    t = OvTable(ref, "melhoria-sem-opcoes", "forgotten_island", ["Arien"], ["Brogan"], "LONG",
                True, 20261207, workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(A, B, family, op, args)  # noqa: E731
    for hero in (A, B):
        await t.say(hero, {"type": "CHEATS_GOLD", "hero_id": hero, "amount": 20})
    for _ in range(4):
        await commit_all(t, [A, B])
        await t.play_round(stop_at_upgrade=True)
    assert t.state.pending_upgrades, "a rodada não chegou à melhoria"
    # Cada cor da mão (nível I) vai ao descarte e a de nível III do baralho entra no lugar.
    for hero in (A, B):
        h = hero_of(t, hero)
        for color in ("RED", "BLUE", "GREEN"):
            old = next(c.id for c in h.hand if c.color.value == color)
            new = next(c.id for c in h.deck if c.color.value == color and c.tier.value == "III"
                       and c.state.value == "DECK")
            await ap("patch", "move_card", {"hero_id": hero, "card_id": old, "zone": "discard"})
            await ap("patch", "move_card", {"hero_id": hero, "card_id": new, "zone": "hand"})
    # Sem opção: o pedido sai igual, e a resposta (de carta da mão, de quem não deve ou sem
    # sentido) o faz sair de novo.
    new = next(c.id for c in hero_of(t, A).hand if c.tier.value == "III")

    async def answer(hero, selection):
        request = t.game.last_result.input_request.to_dict()
        await t.say(hero, {"type": "SUBMIT_INPUT", "request_id": request["request_id"],
                           "selection": selection})

    await answer(A, {"hero_id": A, "card_id": new})
    await answer(A, {"hero_id": A, "card_id": "carta_que_nao_existe"})
    await answer(B, None)
    # Um override refaz o pedido (de volta com opções quando uma carta de nível I volta).
    old = next(c.id for c in hero_of(t, A).deck if c.color.value == "RED" and c.tier.value == "I")
    await ap("patch", "move_card", {"hero_id": A, "card_id": old, "zone": "hand"})
    t.close()
    return t


def hex_dict(h):
    return {"q": h.q, "r": h.r, "s": h.s}


def free_neighbors(t, entity):
    """Casas vizinhas livres (sem terreno nem ocupante) de uma entidade no tabuleiro."""
    board = t.state.board
    at = t.state.entity_locations[entity]
    return [h for h in board.get_neighbors(at)
            if board.tiles[h].occupant_id is None and not board.tiles[h].is_terrain]


async def aborto_combate(ref, workdir, full):
    """`_clear_to_pending_combat`: a Min defende com a Poof (defesa primária), o passo obrigatório da
    carta (escolher a Bomba de Fumaça) já tem a ficha à vista, e um override tira a Min do alcance
    com o pedido aberto. Refeito, o passo não acha candidato e aborta a ação com o combate na pilha:
    o motor descarta o trabalho de reação e deixa o combate resolver com a defesa escolhida."""
    B, M = "hero_brogan", "hero_min"
    t = OvTable(ref, "aborto-combate", "forgotten_island", ["Brogan"], ["Min"], "LONG", True,
                20261301, workdir, full)
    ap = lambda family, op=None, args=None: t.propose_and_approve(B, M, family, op, args)  # noqa: E731
    hx = free_hexes(t)
    spots = free_neighbors(t, M)
    # A única Bomba de Fumaça ao lado da Min, e o Brogan do outro lado, ao alcance do ataque.
    await ap("patch", "place_entity", {"entity_id": "smoke_bomb_1", "hex": hex_dict(spots[0])})
    await ap("patch", "move_entity", {"entity_id": B, "hex": hex_dict(spots[1])})
    await t.say(B, {"type": "COMMIT_CARD", "card_id": "onslaught"})
    await t.say(M, {"type": "COMMIT_CARD", "card_id": "trip_mine"})
    stop = lambda r: r["type"] == "SELECT_UNIT_OR_TOKEN" and r["player_id"] == M  # noqa: E731
    assert await t.play_until(stop, defend="poof"), "a defesa não pediu a bomba"
    at = t.state.entity_locations[M]
    far = next(h for h in hx if abs(h["q"] - at.q) + abs(h["r"] - at.r) >= 8)
    await ap("patch", "move_entity", {"entity_id": M, "hex": far})
    await t.play_until(lambda r: False)
    t.close()
    return t


async def _repeticao_razzle(ref, workdir, full, name, case):
    """`can_repeat_action` do herói de várias peças sem peça ligada (cada peça é um ator independente:
    só nega a repetição se todas as peças no tabuleiro estão barradas). O resultado só aparece onde
    o motor o usa sem sondar o alvo: a Bain joga a We're Not Done Yet! (tier III, posta na mão por
    override) e, no palpite de cor, um override troca quem age pela Razzle. Errado o palpite, o
    `ValidateRepeatStep` pergunta à Razzle: permitido, a mesa pergunta "Choose consolation"; negado,
    a Bain ganha as 2 moedas sem pergunta. Casos: `negada` (um REPEAT_PREVENTION cobre as três
    peças), `livre` (cobre só a primeira: a segunda deixa repetir) e `sem-pecas` (nenhuma peça no
    tabuleiro: nada a barrar). Vota com três dos quatro."""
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
        """Uma cor oferecida que não é a da carta que o inimigo escolheu."""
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
            return 2  # as moedas: o que importa é o pedido ter aparecido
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
    assert await t.play_until(stop, choose=choose), "a Bain não chegou ao palpite"
    state = t.state
    if case == "sem-pecas":
        for piece in pieces:
            await ap("patch", "remove_entity", {"entity_id": piece})
    else:
        # A Bain é a origem: o efeito barra as aliadas (as peças da Razzle) e não a ela.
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
    """`RespawnMinionAtHexStep` por faixa (`_resolve_lane_bound`): o Dodger joga a Necromancy ao lado
    de uma casa de nascimento vazia, com dois lacaios de tipos diferentes no limbo, e responde à
    casa; o pedido seguinte escolhe o lacaio. Um override com esse pedido aberto o refaz (com a casa
    já guardada, e dois candidatos o passo pergunta o lacaio de novo); outro, que devolve um dos
    lacaios ao tabuleiro, deixa um candidato só, e o passo esquece a casa e volta a oferecê-las."""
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
    # Os dois saem para o limbo (o primeiro deixa a casa de nascimento vazia, ao lado do Dodger).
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
    assert await t.play_until(stop, choose=choose), "o passo não pediu o lacaio"
    await ap("patch", "set_gold", {"hero_id": D, "value": 3})
    free = free_neighbors(t, B)[0]
    await ap("patch", "place_entity", {"entity_id": str(other.id), "hex": hex_dict(free)})
    await t.play_until(lambda r: False, choose=choose)
    t.close()
    return t


async def _torta(ref, workdir, full, name, card, plan, walker=0):
    """Respostas tortas a cada tipo de pedido de seleção, em partida armada: o Brogan (vermelho, ao
    lado da Arien) joga uma carta dele posta na mão por override, e `plan(t)` responde até cada
    pedido e roda a bateria. Os tipos: `SELECT_NUMBER` (o modo do Machado de Arremesso),
    `SELECT_UNIT` (o alvo adjacente), `SELECT_CARD` (o descarte do ataque à distância) e
    `SELECT_HEX` (o destino do movimento)."""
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
            wanted = ("ATTACK", "MOVEMENT") if req["player_id"] == B else ("HOLD", "CONFIRM")
            return next((i for i in wanted if i in ids), None)
        return None

    async def until(tipo, prompt):
        stop = lambda r: r["type"] == tipo and prompt in r["prompt"]  # noqa: E731
        req = await t.play_until(stop, choose=choose)
        assert req, f"{name}: o roteiro não chegou a {tipo} {prompt!r}"
        return req

    await plan(t, until, B, walker)
    await t.play_until(lambda r: False, choose=choose)
    t.close()
    return t


async def torta_machado_corpo_a_corpo(ref, workdir, full):
    """`SELECT_NUMBER` (o modo do ataque) e `SELECT_UNIT` (o alvo adjacente)."""
    async def plan(t, until, B, walker):
        await until("SELECT_NUMBER", "attack mode")
        assert await t.torta(B, "SELECT_NUMBER", walker=walker) > 20
        await until("SELECT_UNIT", "adjacent unit")
        assert await t.torta(B, "SELECT_UNIT") > 20
    return await _torta(ref, workdir, full, "torta-machado-corpo-a-corpo", "throwing_axe", plan)


async def torta_machado_a_distancia(ref, workdir, full):
    """`SELECT_CARD` (o descarte opcional do ataque à distância)."""
    async def plan(t, until, B, walker):
        await until("SELECT_NUMBER", "attack mode")
        await t.answer(B, 2)
        await until("SELECT_CARD", "discard")
        assert await t.torta(B, "SELECT_CARD") > 20
    return await _torta(ref, workdir, full, "torta-machado-a-distancia", "throwing_axe", plan)


async def torta_movimento(ref, workdir, full):
    """`SELECT_HEX` (o destino do movimento)."""
    async def plan(t, until, B, walker):
        await until("SELECT_HEX", "")
        assert await t.torta(B, "SELECT_HEX") > 20
    return await _torta(ref, workdir, full, "torta-movimento", "mad_dash", plan)


async def efeitos_filtros(ref, workdir, full):
    """O filtro relacional (`affects`) de um efeito em todas as formas: `stats._matches_affects_filter`
    (os bônus de valor, com fonte aliada e inimiga) e `validation_effects._matches_affects_filter`
    (um `target_prevention` global por turno, que tira o alvo do ataque). Cada variante vale por uma
    rodada de jogadas (primeira opção), com lacaios no caminho."""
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
    # Os dois heróis lado a lado (a ação de ataque só é oferecida com alvo), e o pedido que resta
    # depois de cada jogada conferido (`next`): é o que mostra o filtro que tirou o alvo.
    await ap("patch", "move_entity", {"entity_id": B, "hex": hex_dict(free_neighbors(t, A)[0])})
    # Bônus de valor de cada filtro, com a fonte de um lado e do outro, sempre ativos.
    for i, affects in enumerate(variants):
        await ap("patch", "add_effect", {"effect": effect_payload(
            f"eff_e_{200 + i}", (A, B)[i % 2], duration="PASSIVE", stat_type=stats[i % 4],
            stat_value=1, scope={"shape": "global", "affects": affects})})
    # Um lacaio ao lado de cada herói, para os alvos e os valores dos lacaios entrarem nas contas.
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
        # Os dois lado a lado e uma carta de ataque na mão de cada um, para a ação ser oferecida
        # (ou tirada pelo filtro) em toda variante.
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
    """`SELECT_NUMBER` com outra resposta que o `int()` do Python aceita no fim da bateria: o decimal
    `1.5`, o inteiro escrito como decimal `2.0` e o texto com espaços `" 1 "`."""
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
                    help="grava a `STATE_UPDATE` inteira dos N primeiros passos de override")
    ap.add_argument("--only", help="só esta partida")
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
            print(f"{path.name}: {len(table.steps)} passos, {errors} erros, "
                  f"{len(table.recorder.records) - 1} registros no log")


if __name__ == "__main__":
    asyncio.run(main())
