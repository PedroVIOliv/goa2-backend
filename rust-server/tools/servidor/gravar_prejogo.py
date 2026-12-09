"""Grava o pré-jogo e o planejamento do motor de referência, para a conferência da F11.

Cobre quatro mensagens do WebSocket: `UNCOMMIT_CARD`, `FINISH_PLANNING`, `STARTING_POSITION`
(`move`, `request_swap`, `respond_swap`, `cancel`) e `CHEATS_GOLD`, junto com as jogadas que
as cercam (`COMMIT_CARD`, `PASS_TURN`, `SUBMIT_INPUT`).

Sem subir servidor: cada mensagem passa pelos **tratadores de verdade** do `goa2/server/ws.py`
(`_handle_uncommit_card`, `_handle_starting_position`...) sobre um `ManagedGame` montado à mão, e o
que o laço do `ws.py` faz em volta é refeito com as mesmas funções dele (a resposta ao autor com os
eventos filtrados, a `STATE_UPDATE` do autor e dos outros, o registro do log de decisões). Erro
**levantado** (vez errada, fase errada, `ValueError`) vira só um `ERROR` ao autor; erro
**devolvido** pelo tratador (as recusas do `CHEATS_GOLD`) ainda manda a `STATE_UPDATE` a todos.

Cada partida é um arquivo `.jsonl`: a primeira linha é a criação (`setup`) e cada linha seguinte
é uma mensagem (`n`, `hero`, `msg`, `raised`, `reply`, `updates`, `digest`, `log`):

- `msg`: o que o cliente mandou, com `client_action_id`; os ids sorteados vão por posição: o
  `request_id` de um `SUBMIT_INPUT` como `"CURRENT"` (o Rust põe o do pedido em aberto dele) e o de
  um `respond_swap` como `"REQ:k"` (o `k`-ésimo de `starting_position.requests` do herói, que o
  Rust procura na visão dele);
- `reply`: o que o autor recebe primeiro, com os ids sorteados trocados por `"ID"`;
- `updates`: por destinatário (cada herói na ordem da mesa e `spectator`), `[CRC cru, CRC canônico]`
  da `STATE_UPDATE` (com os ids sorteados trocados por `"ID"`), como o servidor a manda; sem `updates` quando o erro foi
  levantado. `--full N` grava as N primeiras `STATE_UPDATE` inteiras em `full`, para o teste
  mostrar a diferença campo a campo;
- `digest`: o resumo do estado (o mesmo do gravador de partidas, `trace_games.digest`);
- `log`: os registros que o Python gravou no log de decisões nesta mensagem, sem o `ts`.

Uso (da raiz deste repo, com o Python da referência):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/servidor/gravar_prejogo.py \\
      --out tests/fixtures/prejogo
  gzip -f tests/fixtures/prejogo/*.jsonl

As partidas (seção 8 da F11 de `docs/pesquisa/servidor-rust.md`):
- `dois-contra-dois`: Arien e Rowenna contra Brogan e Misa, com trapaças. Mover, pedir e responder
  troca (recusar, cancelar, aceitar), pedido que some quando o herói confirma, `CHEATS_GOLD` (certo
  e recusado), desconfirmar, terminar o planejamento, o primeiro turno inteiro, e o segundo
  planejamento (as posições já não mudam, a trapaça e o desconfirmar ainda valem);
- `sem-trapaca`: Arien contra Brogan, sem trapaças: `CHEATS_GOLD` é recusado;
- `tres-contra-tres`: um passeio sorteado (semente fixa) pelas posições iniciais de 3 contra 3, com
  movimentos legais e ilegais, para o transbordo no trono e a lista de destinos de cada herói;
- `razzle-na-mesa` (lote B): Razzle e Arien contra Brogan e Misa, com trapaças: o herói de várias
  peças (a posição inicial por peça, a carta confirmada, o primeiro turno inteiro).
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
    """A mensagem sem os ids sorteados no Python (o `request_id` do pedido e o `id` de cada pedido
    de troca de posição), que no Rust são outros: ficam como `"ID"`, na mesma posição."""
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
    """A primeira opção do pedido (o mesmo critério do `pick` do `gravar_sessao.py`)."""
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
    raise ValueError(f"tipo de pedido sem regra: {kind}")


class Table:
    """Uma partida do Python montada como o `routes_games.create_game` a monta."""

    def __init__(self, ref, name, map_name, red, blue, game_type, cheats, seed, workdir, full):
        self.name = name
        self.setup = {"map": map_name, "red": red, "blue": blue, "game_type": game_type,
                      "cheats": cheats, "seed": seed}
        state = GameSetup.create_game(f"{ref}/{REF_MAPS}/{map_name}.json", red, blue, cheats,
                                      game_type, seed=seed)
        self.session = GameSession(state)
        self.heroes = [str(h.id) for t in state.teams.values() for h in t.heroes]
        tokens = {f"token_{h}": h for h in self.heroes}
        # Sockets de mentira: o `ws.py` só os usa como chave e para enviar; aqui só se capturam.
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
        """Uma mensagem de `hero`: o tratador de verdade e tudo o que o `ws.py` faz depois."""
        self.n += 1
        n = self.n
        game = self.game
        sent = {**msg, "client_action_id": f"a{n}"}
        stored = dict(sent)
        if sent["type"] == "SUBMIT_INPUT":
            stored["request_id"] = "CURRENT"
        elif sent["type"] == "STARTING_POSITION" and sent.get("op") == "respond_swap":
            # O id de um pedido de troca é sorteado: grava a posição dele na lista do herói.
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
        if not raised:  # o erro levantado vai sem `client_action_id` (o `except` do laço do `ws.py`)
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
        """Responde a tudo com a primeira opção até o próximo planejamento (ou o fim)."""
        for _ in range(limit):
            result = self.game.last_result
            request = result.input_request if result else None
            if request is None:
                return
            req = request.to_dict()
            if req["type"] == "UPGRADE_PHASE":
                raise SystemExit("o roteiro não chega ao upgrade")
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
    # Mover: o primeiro destino, o mesmo outra vez, fora do mapa, uma casa que não vale, op ruim.
    await sp(A, op="move", destination=dests[0])
    await sp(A, op="move", destination=dests[0])
    await sp(A, op="move", destination={"q": 50, "r": 50, "s": -100})
    await sp(A, op="move", destination={"q": 0, "r": 0, "s": 0})
    await sp(A, op="move", destination={"q": 1, "r": 1, "s": 1})
    await sp(A, op="move")
    await sp(A, op="move", destination=dests[-1])
    await sp(A, op="bogus")
    await sp(A, op="request_swap")
    # Pedir troca: com o inimigo, com ninguém, consigo mesmo.
    await sp(A, op="request_swap", target=B)
    await sp(A, op="request_swap", target="hero_ninguem")
    await sp(A, op="request_swap", target=A)
    await sp(A, op="request_swap", target=R)
    await sp(R, op="respond_swap", request_id=swap_id(t, R))
    await sp(A, op="respond_swap", request_id=swap_id(t, A), accept=True)
    await sp(R, op="respond_swap", request_id="0" * 32, accept=True)
    await sp(R, op="respond_swap", request_id=swap_id(t, R), accept=False)
    # Pedir de novo, cancelar, pedir de novo e aceitar: a troca vai para o log.
    await sp(A, op="request_swap", target=R)
    await sp(A, op="cancel")
    await sp(A, op="request_swap", target=R)
    await sp(R, op="respond_swap", request_id=swap_id(t, R), accept=True)
    # Um pedido que some quando quem foi pedido confirma a carta.
    await sp(R, op="request_swap", target=A)
    await t.say(R, {"type": "COMMIT_CARD", "card_id": hand0(t, R)})
    await sp(A, op="respond_swap", request_id="0" * 32, accept=True)
    await sp(R, op="move", destination=t.position_view(M)["destinations"][0])
    # O azul: a Misa muda de casa, o Brogan troca com ela e a troca é aceita.
    await sp(M, op="move", destination=t.position_view(M)["destinations"][-1])
    await sp(B, op="request_swap", target=M)
    await sp(M, op="respond_swap", request_id=swap_id(t, M), accept=True)
    # Trapaça de ouro: para si, para outro herói, e as recusas devolvidas pelo tratador.
    cheat = lambda hero, **kw: t.say(hero, {"type": "CHEATS_GOLD", **kw})  # noqa: E731
    await cheat(A, hero_id=A, amount=5)
    await cheat(A, hero_id=B, amount=3)
    await cheat(A, hero_id="hero_ninguem", amount=3)
    await cheat(A, hero_id=A, amount=0)
    await cheat(A, hero_id=A, amount=-2)
    await cheat(A, amount=2)
    await cheat(B, hero_id=M, amount=1)
    # Desconfirmar e terminar o planejamento.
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
    # O último a confirmar revela as cartas: a resolução começa e o desconfirmar não vale mais.
    await t.say(M, {"type": "COMMIT_CARD", "card_id": hand0(t, M)})
    await unc(A)
    await fin(A)
    await cheat(A, hero_id=A, amount=1)
    await sp(A, op="move", destination=dests[0])
    await t.play_until_planning()
    # O segundo turno: as posições não mudam mais; desconfirmar e a trapaça valem.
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
    """Um passeio sorteado pelas posições iniciais: movimentos legais e ilegais, pedidos, respostas
    e cancelamentos de troca."""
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
            # Uma casa perto do herói, quase sempre fora das casas permitidas.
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
    # Em `vexing_cliffs` cada time tem 2 casas de herói: com 3 heróis, o terceiro fica no trono
    # (o transbordo), e as trocas e os movimentos dependem de quais casas estão ocupadas.
    t = Table(ref, "tres-contra-tres", "vexing_cliffs", ["Arien", "Rowenna", "Garrus"],
              ["Brogan", "Misa", "Whisper"], "LONG", False, 20260703, workdir, full)
    await starting_walk(t, random.Random(7), 110)
    heroes = t.heroes
    for hero in heroes[:2]:
        await t.say(hero, {"type": "COMMIT_CARD", "card_id": hand0(t, hero)})
    await t.say(heroes[0], {"type": "UNCOMMIT_CARD"})
    return t


async def razzle_na_mesa(ref, workdir, full):
    # A Razzle é o herói de várias peças (lote 13): a posição inicial é por peça, e nenhum teste do
    # servidor a tinha na mesa. Passeio pelas posições, trapaça, desconfirmar, terminar o
    # planejamento, o primeiro turno inteiro e o segundo planejamento.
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
                    help="grava a `STATE_UPDATE` inteira das N primeiras mensagens de cada partida")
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
            print(f"{path.name}: {len(table.steps)} mensagens, {errors} erros, "
                  f"{len(table.recorder.records) - 1} registros no log")


if __name__ == "__main__":
    asyncio.run(main())
