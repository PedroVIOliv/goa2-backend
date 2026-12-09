"""Joga partidas **inteiras** (do primeiro planejamento ao `GAME_OVER`) por um servidor e grava, por
conexão, cada quadro enviado e recebido (F14, `docs/pesquisa/servidor-rust.md`, seção 8).

Serve ao servidor Python de referência (`fecho_subir_python.py`) e ao Rust: a mesma sonda, com a
mesma semente, tem de dar as mesmas mensagens em cada conexão (`fecho_comparar.py` compara). A
escolha de cada decisão é uma função pura do número da jogada (`mix`), então os dois servidores
recebem a mesma sequência se jogam a mesma partida. Diferente de `gravar_sessao.py`, que espera um
silêncio depois de cada mensagem, aqui cada passo espera **as mensagens que tem de chegar** (a
`ACTION_RESULT` e a `STATE_UPDATE` do autor e uma `STATE_UPDATE` em cada outra conexão), então uma
partida de milhares de decisões não depende da velocidade do servidor; só a votação do rewind e o
`PING` esperam um silêncio.

Uso (o Python da referência tem o `websockets`):
  $REF/.venv/bin/python tools/servidor/fecho_partida.py <porta> <pasta de saída>
      --jogo 'rotulo|mapa|Heroi,Heroi|Heroi,Heroi|LONG|opcoes' [--jogo ...] [--em-serie]

`opcoes` (`chave=valor;chave=valor`, todas opcionais):
  rollback=N   a cada N decisões, no primeiro pedido que oferece `can_rollback`, manda `ROLLBACK`
               e, na resposta seguinte desse jogador, escolhe a **última** opção (o uso real);
  recusa=N     a cada N decisões, num pedido **sem** `can_rollback`, manda um `ROLLBACK` que tem de
               ser recusado (só o autor recebe `ERROR`);
  uncommit=N   a cada N confirmações de carta, desconfirma (`UNCOMMIT_CARD`) e confirma outra;
  rewind=N     depois de N decisões, o rewind por votação (histórico, propostas recusadas, uma
               reprovada, uma cancelada, uma aprovada que volta a partida 3 decisões);
  reconecta=N  depois de N decisões o primeiro jogador abre outro socket com o mesmo token (o velho
               fecha com 4002) e passa a jogar por ele;
  ping=N       depois de N decisões, no planejamento, um `PING` e um `POINTER` (esperam o silêncio);
  esp=K        K espectadores a mais do que o de sempre (um deles sai e outro entra no meio);
  sal=S        a semente da escolha (muda as jogadas, não a partida);
  max=N        para depois de N decisões (padrão 100.000).

Saída em <pasta>/<rótulo>/: `<conexão>.jsonl.gz` (um quadro por linha: `{"t","dir","conn","sig",
"bytes","msg"}`, o formato de `gravar_sessao.py` mais `sig`), `sonda.txt` (o que se compara de texto)
e `jogo.json` (ids, tokens, números). Código de saída 0 se todas as partidas acabaram.
"""

import argparse
import asyncio
import gzip
import json
import os
import time
import urllib.error
import urllib.request

from websockets.asyncio.client import connect
from websockets.exceptions import ConnectionClosed

STEP_TIMEOUT = 180.0  # um passo que não chega ao fim em 3 min é uma partida parada
SETTLE = 0.004  # uma folga depois do último quadro esperado, para um quadro a mais aparecer


def mix(n, salt):
    """Um inteiro de 32 bits que só depende de `n` e `salt` (a escolha das jogadas)."""
    x = (n * 2654435761 + salt * 40503 + 12345) & 0xFFFFFFFF
    x ^= x >> 15
    x = (x * 2246822519) & 0xFFFFFFFF
    x ^= x >> 13
    x = (x * 3266489917) & 0xFFFFFFFF
    return x ^ (x >> 16)


def pick(req, hero_id, i):
    """A opção `i` do pedido (módulo o número de opções: -1 é a última)."""
    t = req["type"]
    if t in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN", "SELECT_NUMBER", "SELECT_CARD", "SELECT_HEX"):
        options = req["valid_options"]
        return options[i % len(options)]
    if t in ("CHOOSE_ACTION", "SELECT_OPTION", "SELECT_CARD_OR_PASS"):
        options = req["options"]
        return options[i % len(options)]["id"]
    if t == "CONFIRM_PASSIVE":
        return req["options"][i % len(req["options"])]
    if t == "CHOOSE_ACTOR":
        return req["player_ids"][i % len(req["player_ids"])]
    if t == "CHOOSE_RESPAWN":
        options = req.get("options") or req.get("valid_hexes")
        return options[i % len(options)]
    if t == "CHOOSE_RESPAWN_HEX":
        return req["valid_hexes"][i % len(req["valid_hexes"])]
    if t == "UPGRADE_PHASE":
        mine = req["players"][hero_id]
        return {"hero_id": hero_id, "card_id": mine["options"][i % len(mine["options"])]["pair"][0]}
    raise ValueError(f"tipo de pedido sem regra: {t}")


def own_hero(view, hero_id):
    for team in view["teams"].values():
        for hero in team["heroes"]:
            if hero["id"] == hero_id:
                return hero
    raise KeyError(hero_id)


def signature(frame_dir, msg=None, code=None):
    """A mesma assinatura de `comparar_sessoes.signature`: direção, tipo e, na resposta, o resultado."""
    if frame_dir == "close":
        return f"close:{code}"
    extra = f":{msg['result_type']}" if msg.get("type") == "ACTION_RESULT" else ""
    return f"{frame_dir}:{msg.get('type')}{extra}"


class Stall(Exception):
    pass


class Conn:
    """Uma conexão: o socket, o arquivo de quadros e o que o `reader` viu."""

    def __init__(self, name, path):
        self.name = name
        self.ws = None
        self.file = gzip.open(path, "wt", compresslevel=1, encoding="utf-8")
        self.su = 0  # `STATE_UPDATE` recebidas
        self.err = 0  # `ERROR` recebidos
        self.last_error = None
        self.cid_su = None  # o `client_action_id` da última `STATE_UPDATE` com ele
        self.latest = None
        self.proposal = None
        self.closed = None
        self.frames = 0
        self.task = None

    def write(self, direction, sig, raw, **extra):
        head = {"t": round(time.time(), 3), "dir": direction, "conn": self.name, "sig": sig, **extra}
        line = json.dumps(head, separators=(",", ":"), ensure_ascii=False)
        if raw is not None:
            line = line[:-1] + ',"msg":' + raw + "}"
        self.file.write(line + "\n")
        self.frames += 1


def parse_spec(text):
    parts = text.split("|")
    if len(parts) not in (5, 6):
        raise SystemExit(f"--jogo '{text}': esperava rotulo|mapa|vermelhos|azuis|tipo[|opcoes]")
    label, map_name, red, blue, game_type = parts[:5]
    opts = {}
    if len(parts) == 6 and parts[5]:
        for item in parts[5].split(";"):
            key, value = item.split("=")
            opts[key] = int(value)
    return {"label": label, "map": map_name, "red": red.split(","), "blue": blue.split(","),
            "type": game_type, "opts": opts}


class Jogo:
    def __init__(self, spec, base, ws_base, folder):
        self.spec, self.base, self.ws_base, self.folder = spec, base, ws_base, folder
        self.opts = spec["opts"]
        self.salt = self.opts.get("sal", 1)
        self.out = []  # linhas de `sonda.txt`
        self.all = []  # toda conexão aberta (para fechar e contar)
        self.heroes = {}  # herói -> a conexão que joga por ele agora
        self.spectators = []
        self.n = 0  # mensagens de jogada enviadas (conta o desfazer e as recusas)
        self.decisions = 0
        self.rollbacks = self.refusals = self.uncommits = self.rewinds = self.reconnects = 0
        self.resolved = 0
        self.rx = {}  # tipo de mensagem -> quantas chegaram, em todas as conexões
        self.last_rx = time.monotonic()
        self.changed = asyncio.Event()
        self.history_lines = []

    def say(self, text):
        self.out.append(text)

    # ---- REST -----------------------------------------------------------------------------

    def http(self, method, path, body=None, headers=None):
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(self.base + path, data=data, method=method)
        if data is not None:
            req.add_header("Content-Type", "application/json")
        for k, v in (headers or {}).items():
            req.add_header(k, v)
        try:
            with urllib.request.urlopen(req) as res:
                return res.status, res.read().decode()
        except urllib.error.HTTPError as e:
            return e.code, e.read().decode()

    def history(self, label, token):
        status, text = self.http("GET", f"/games/{self.game_id}/overrides/history",
                                 headers={"Authorization": f"Bearer {token}"})
        body = json.loads(text)
        self.say(f"histórico {label} -> {status} {json.dumps(body, separators=(',', ':'), ensure_ascii=False)}")
        return body

    # ---- conexões ---------------------------------------------------------------------------

    async def open(self, name, token):
        conn = Conn(name, os.path.join(self.folder, f"{name}.jsonl.gz"))
        conn.ws = await connect(f"{self.ws_base}/games/{self.game_id}/ws?token={token}", max_size=None)
        self.say(f"conectado {name} extensões: {[type(e).__name__ for e in conn.ws.protocol.extensions]}")
        conn.task = asyncio.create_task(self.reader(conn))
        self.all.append(conn)
        return conn

    async def reader(self, c):
        try:
            async for raw in c.ws:
                msg = json.loads(raw)
                kind = msg.get("type")
                c.write("recv", signature("recv", msg), raw, bytes=len(raw))
                self.rx[kind] = self.rx.get(kind, 0) + 1
                if kind in ("OVERRIDE_UPDATED", "OVERRIDE_RESOLVED"):
                    self.rx["OVERRIDE_ANY"] = self.rx.get("OVERRIDE_ANY", 0) + 1
                if kind == "STATE_UPDATE":
                    c.su += 1
                    c.latest = msg
                    if msg.get("client_action_id") is not None:
                        c.cid_su = msg["client_action_id"]
                elif kind == "ERROR":
                    c.err += 1
                    c.last_error = msg.get("detail")
                elif kind == "OVERRIDE_PROPOSED":
                    c.proposal = msg["proposal_id"]
                elif kind == "OVERRIDE_RESOLVED":
                    self.resolved += 1
                self.last_rx = time.monotonic()
                self.changed.set()
            # O laço acaba sem erro quando quem fecha é o cliente (1000): não é um quadro do servidor.
            c.closed = c.ws.close_code or 1000
            self.changed.set()
        except ConnectionClosed as e:
            code = e.rcvd.code if e.rcvd else None
            c.closed = code
            c.write("close", signature("close", code=code), None, code=code, reason=e.rcvd.reason if e.rcvd else None)
            self.changed.set()

    def live(self):
        return [c for c in self.all if c.closed is None]

    async def send(self, c, msg):
        c.write("send", signature("send", msg), json.dumps(msg, ensure_ascii=False))
        await c.ws.send(json.dumps(msg))

    async def wait_for(self, pred, what):
        deadline = time.monotonic() + STEP_TIMEOUT
        while True:
            self.changed.clear()
            if pred():
                return
            left = deadline - time.monotonic()
            if left <= 0:
                raise Stall(what)
            try:
                await asyncio.wait_for(self.changed.wait(), left)
            except TimeoutError:
                raise Stall(what) from None

    async def quiet(self, seconds):
        while time.monotonic() - self.last_rx < seconds:
            await asyncio.sleep(0.02)

    async def act(self, c, msg):
        """Manda uma jogada e espera o que o servidor tem de responder; devolve `True` se recusada."""
        self.n += 1
        msg = {**msg, "client_action_id": f"a{self.n}"}
        cid = msg["client_action_id"]
        base = {x.name: x.su for x in self.live()}
        err0 = c.err
        await self.send(c, msg)
        others = [x for x in self.live() if x is not c]

        def done():
            if c.err > err0:
                return True
            return c.cid_su == cid and all(x.su > base.get(x.name, 0) for x in others)

        await self.wait_for(done, f"{self.spec['label']}: {msg['type']} #{self.n} de {c.name}")
        await asyncio.sleep(SETTLE)
        return c.err > err0

    async def say_quiet(self, c, msg, seconds=0.8):
        """Uma mensagem de votação ou de aviso: a resposta é conferida por silêncio."""
        self.last_rx = time.monotonic()
        await self.send(c, msg)
        await self.quiet(seconds)

    async def say_until(self, c, msg, what, pred):
        """Manda `msg` e espera pelo que o servidor tem de responder (`pred(delta)`, com a contagem de cada
        tipo de mensagem que chegou desde o envio), em vez de um silêncio que um servidor lento ou um cliente
        ocupado estouram: sem isso o `recv` de uma mensagem que o envio anterior causou pode ser gravado
        depois do `send` seguinte (visto na F14, um `OVERRIDE_RESOLVED` do Python)."""
        base = dict(self.rx)
        await self.send(c, msg)
        await self.wait_for(lambda: pred({k: v - base.get(k, 0) for k, v in self.rx.items()}), what)
        self.last_rx = time.monotonic()
        await self.quiet(0.15)

    async def refresh(self):
        """Pede a visão de cada jogador de novo (depois de um rewind os pedidos têm id novo)."""
        for c in self.heroes.values():
            c.latest = None
        for c in self.heroes.values():
            before = c.su
            await self.send(c, {"type": "GET_VIEW"})
            await self.wait_for(lambda c=c, before=before: c.su > before, "GET_VIEW")

    # ---- cenários ---------------------------------------------------------------------------

    async def rewind_scenario(self):
        self.rewinds += 1
        self.say("== rewind por votação ==")
        names = list(self.heroes)
        first, second, *rest = names
        tok = self.tokens
        spectator = self.spectator_token
        before = self.history(f"{self.rewinds}/antes/jogador", tok[first])
        self.history(f"{self.rewinds}/antes/outro jogador", tok[second])
        self.history(f"{self.rewinds}/antes/espectador", spectator)
        total = before["total"]
        target = max(0, total - 3)
        self.say(f"rewind: decisões no log {total} alvo {target}")
        conn = self.heroes
        propose = lambda to: {"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": to}  # noqa: E731
        vote = lambda c, ok: {"type": "VOTE_OVERRIDE", "proposal_id": c.proposal, "approve": ok}  # noqa: E731
        n = len(self.live())
        got = lambda d, k: d.get(k, 0)  # noqa: E731
        await self.say_until(conn[first], propose(total + 1000), "recusa do rewind fora do log", lambda d: got(d, "ERROR") >= 1)
        await self.say_until(self.spectators[0], propose(target), "recusa do espectador", lambda d: got(d, "ERROR") >= 1)
        # Reprovada: contra os votos que faltam para o limiar de reprovação.
        await self.say_until(conn[first], propose(target), "proposta", lambda d: got(d, "OVERRIDE_PROPOSED") >= n)
        for name in [second, *rest[:1]]:
            await self.say_until(conn[name], vote(conn[name], False), "voto contra", lambda d: got(d, "OVERRIDE_ANY") >= n)
        # Cancelada por quem propôs; cancelar de novo e votar na que já fechou dão erro. (Com poucos
        # jogadores a reprovação já fechou a primeira: a proposta nova abre; com muitos, a primeira segue
        # aberta e a nova é recusada.)
        await self.say_until(conn[first], propose(target), "segunda proposta",
                             lambda d: got(d, "OVERRIDE_PROPOSED") >= n or got(d, "ERROR") >= 1)
        stale = conn[second].proposal
        await self.say_until(conn[first], {"type": "CANCEL_OVERRIDE", "proposal_id": stale}, "cancelamento",
                             lambda d: got(d, "OVERRIDE_RESOLVED") >= n)
        await self.say_until(conn[second], {"type": "CANCEL_OVERRIDE", "proposal_id": stale}, "cancelar de novo",
                             lambda d: got(d, "ERROR") >= 1)
        await self.say_until(conn[second], {"type": "VOTE_OVERRIDE", "proposal_id": stale, "approve": True},
                             "votar na fechada", lambda d: got(d, "ERROR") >= 1)
        # Aprovada: o outro propõe, quem não propôs não cancela, e os votos a favor vão até o limiar.
        await self.say_until(conn[second], propose(target), "proposta do outro", lambda d: got(d, "OVERRIDE_PROPOSED") >= n)
        await self.say_until(conn[first], {"type": "CANCEL_OVERRIDE", "proposal_id": conn[first].proposal},
                             "cancelamento de quem não propôs", lambda d: got(d, "ERROR") >= 1)
        seen = self.resolved
        await self.say_until(conn[first], vote(conn[first], True), "voto a favor", lambda d: got(d, "OVERRIDE_ANY") >= n)
        for name in rest[: len(names) // 2 + 1 - 2]:
            await self.say_until(conn[name], vote(conn[name], True), "voto a favor", lambda d: got(d, "OVERRIDE_ANY") >= n)
        # O Python refaz a partida num processo à parte: espera o resultado chegar a todas as conexões.
        await self.wait_for(lambda: self.resolved >= seen + len(self.live()), "rewind aprovado")
        await self.quiet(0.5)
        await self.say_until(conn[second], vote(conn[second], True), "voto na proposta fechada", lambda d: got(d, "ERROR") >= 1)
        after = self.history(f"{self.rewinds}/depois/jogador", tok[first])
        self.history(f"{self.rewinds}/depois/outro jogador", tok[second])
        self.history(f"{self.rewinds}/depois/espectador", spectator)
        self.say(f"rewind: decisões no log depois {after['total']}")
        await self.refresh()

    async def reconnect_scenario(self):
        """O primeiro jogador abre outro socket com o mesmo token: o velho fecha com 4002."""
        self.reconnects += 1
        first = next(iter(self.heroes))
        old = self.heroes[first]
        new = await self.open(f"{first}#{self.reconnects + 1}", self.tokens[first])
        await self.wait_for(lambda: new.su >= 1 and old.closed is not None, "reconexão")
        self.heroes[first] = new
        self.say(f"reconexão: {first} fechado com {old.closed}")
        await self.quiet(0.2)

    async def ping_scenario(self):
        first, second, *_ = list(self.heroes)
        self.say("== PING e POINTER ==")
        # O PING vai a todas as conexões vivas (a do autor também); o POINTER, a todas menos a do autor.
        # Espera cada um chegar em vez de um silêncio: num Python ocupado o PING chegava depois do envio
        # do POINTER seguinte (visto na F14).
        n = len(self.live())
        await self.say_until(self.heroes[first], {"type": "PING", "target": {"kind": "HEX", "hex": {"q": 0, "r": 0, "s": 0}}},
                             "PING em todos", lambda d: d.get("PING", 0) >= n)
        await self.say_until(self.heroes[second], {"type": "POINTER", "x": 1.5, "z": -2},
                             "POINTER nos outros", lambda d: d.get("POINTER", 0) >= n - 1)

    async def spectator_swap(self):
        """Um espectador sai no meio da partida e outro entra e vê o estado de então."""
        gone = self.spectators.pop()
        await gone.ws.close()
        await self.wait_for(lambda: gone.closed is not None, "saída do espectador")
        new = await self.open(f"espectador{len(self.all)}", self.spectator_token)
        await self.wait_for(lambda: new.su >= 1, "entrada do espectador")
        self.spectators.append(new)
        await self.quiet(0.2)

    # ---- a partida --------------------------------------------------------------------------

    async def run(self):
        spec = self.spec
        os.makedirs(self.folder, exist_ok=True)
        status, text = await asyncio.to_thread(
            self.http, "POST", "/games",
            {"map_name": spec["map"], "red_heroes": spec["red"], "blue_heroes": spec["blue"],
             "game_type": spec["type"], "time_control": None, "player_names": {}})
        self.say(f"POST /games -> {status}")
        if status != 201:
            self.say(text)
            raise Stall(f"{spec['label']}: criação recusada ({status}) {text[:200]}")
        created = json.loads(text)
        self.game_id = created["game_id"]
        self.tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
        self.spectator_token = created["spectator_token"]

        for hero, token in self.tokens.items():
            self.heroes[hero] = await self.open(hero, token)
        self.spectators.append(await self.open("spectator", self.spectator_token))
        for k in range(self.opts.get("esp", 0)):
            self.spectators.append(await self.open(f"espectador{k + 2}", self.spectator_token))
        await self.wait_for(lambda: all(c.su >= 1 for c in self.all), "primeira visão")
        await self.quiet(0.3)

        started = time.monotonic()
        try:
            await self.play()
        finally:
            elapsed = time.monotonic() - started
            await self.finish(elapsed)

    def over(self):
        return all(c.latest and (c.latest.get("winner") or c.latest["view"]["phase"] == "GAME_OVER")
                   for c in self.heroes.values())

    async def play(self):
        o = self.opts
        max_decisions = o.get("max", 100000)
        next_rollback = o.get("rollback", 0)
        next_refusal = o.get("recusa", 0)
        commits = 0
        other_choice = set()  # quem acabou de desfazer escolhe outra coisa
        refused_ids = set()
        passed = {}  # herói -> (rodada, turno) em que já passou
        done = {"rewind": False, "reconecta": False, "ping": False, "esp": False}
        stalls = 0
        while self.decisions < max_decisions and not self.over():
            if o.get("rewind") and self.decisions >= o["rewind"] and not done["rewind"]:
                done["rewind"] = True
                await self.rewind_scenario()
                passed.clear()
            if o.get("reconecta") and self.decisions >= o["reconecta"] and not done["reconecta"]:
                done["reconecta"] = True
                await self.reconnect_scenario()
            if o.get("esp") and self.decisions >= 5 and not done["esp"]:
                done["esp"] = True
                await self.spectator_swap()
            if (o.get("ping") and self.decisions >= o["ping"] and not done["ping"]
                    and all(c.latest["view"]["phase"] == "PLANNING" for c in self.heroes.values())):
                done["ping"] = True
                await self.ping_scenario()
            acted = False
            for hero, c in self.heroes.items():
                st = c.latest
                if st is None or st.get("winner"):
                    continue
                req = st.get("input_request")
                if req is not None and req["type"] == "CHOOSE_ACTOR" and hero not in req["player_ids"]:
                    continue  # a pergunta vai ao time inteiro, mas só os empatados respondem
                view = st["view"]
                undo = refusal = False
                msg = None
                if req is not None and next_rollback and self.decisions >= next_rollback and req.get("can_rollback"):
                    msg = {"type": "ROLLBACK"}
                    undo = True
                    self.rollbacks += 1
                    next_rollback = self.decisions + o["rollback"]
                    other_choice.add(hero)
                elif (req is not None and next_refusal and self.decisions >= next_refusal
                      and not req.get("can_rollback") and req["request_id"] not in refused_ids):
                    msg = {"type": "ROLLBACK"}
                    undo = refusal = True
                    self.refusals += 1
                    refused_ids.add(req["request_id"])
                    next_refusal = self.decisions + o["recusa"]
                elif req is not None:
                    i = -1 if hero in other_choice else mix(self.n, self.salt)
                    msg = {"type": "SUBMIT_INPUT", "request_id": req["request_id"], "selection": pick(req, hero, i)}
                    other_choice.discard(hero)
                elif view["phase"] == "PLANNING":
                    me = own_hero(view, hero)
                    if me.get("can_commit_second_card"):
                        # Alternative Timelines (Emmitt): a segunda carta ou terminar o planejamento.
                        if me["hand"] and mix(self.n, self.salt) % 2:
                            msg = {"type": "COMMIT_CARD", "card_id": me["hand"][mix(self.n + 1, self.salt) % len(me["hand"])]["id"]}
                        else:
                            msg = {"type": "FINISH_PLANNING"}
                    elif me["current_turn_card"] is not None:
                        continue
                    elif not me["hand"]:
                        # Sem carta na mão o herói passa (uma vez por turno: a visão não mostra quem já passou, e
                        # o motor às vezes já passou por ele ao abrir o turno: então o `PASS_TURN` é recusado).
                        if passed.get(hero) == (view["round"], view["turn"]):
                            continue
                        passed[hero] = (view["round"], view["turn"])
                        msg = {"type": "PASS_TURN"}
                    else:
                        # Desconfirmar só vale se alguém ainda não confirmou (a última confirmação revela as cartas).
                        faltam = [h for h, hc in self.heroes.items() if h != hero and hc.latest
                                  and own_hero(hc.latest["view"], h)["current_turn_card"] is None]
                        if o.get("uncommit") and commits and commits % o["uncommit"] == 0 and hero not in other_choice and faltam:
                            # Confirma uma carta, desconfirma e confirma outra (o uso real da tela).
                            commits += 1
                            card = me["hand"][mix(self.n, self.salt) % len(me["hand"])]["id"]
                            await self.act(c, {"type": "COMMIT_CARD", "card_id": card})
                            await self.act(c, {"type": "UNCOMMIT_CARD"})
                            self.uncommits += 1
                            st = c.latest
                            me = own_hero(st["view"], hero)
                        commits += 1
                        msg = {"type": "COMMIT_CARD", "card_id": me["hand"][mix(self.n, self.salt) % len(me["hand"])]["id"]}
                else:
                    continue
                refused = await self.act(c, msg)
                if refused and msg["type"] == "PASS_TURN":
                    continue  # o motor já passou o herói sem carta ao abrir o turno: a recusa vale nos dois servidores
                if refused and not refusal:
                    raise Stall(f"{self.spec['label']}: jogada recusada ({msg['type']} de {hero}, decisão "
                                f"{self.decisions}): {c.last_error}")
                if not undo:
                    self.decisions += 1
                acted = True
                break
            if self.over():
                break
            if not acted:
                # Ninguém tem o que fazer: pede a visão de novo antes de desistir (resposta atrasada).
                stalls += 1
                if stalls > 3:
                    raise Stall(f"{self.spec['label']}: ninguém joga e a partida não acabou (decisão {self.decisions})")
                await self.refresh()
            else:
                stalls = 0
        # Depois do fim: a visão final de cada conexão, para a comparação ver o `GAME_OVER` nas duas.
        for c in [*self.heroes.values(), *self.spectators]:
            before = c.su
            await self.send(c, {"type": "GET_VIEW"})
            await self.wait_for(lambda c=c, before=before: c.su > before, "GET_VIEW final")

    async def finish(self, elapsed):
        winner = None
        phase = None
        for c in self.heroes.values():
            if c.latest:
                winner = c.latest.get("winner") or c.latest["view"].get("winner")
                phase = c.latest["view"]["phase"]
        for c in self.all:
            if c.closed is None and c.ws is not None:
                try:
                    await c.ws.close()
                except Exception:  # noqa: BLE001
                    pass
        await asyncio.gather(*[c.task for c in self.all if c.task], return_exceptions=True)
        for c in self.all:
            c.file.close()
        errors = []
        self.say(f"decisões jogadas: {self.decisions}")
        self.say(f"desfazeres pedidos: {self.rollbacks}")
        self.say(f"recusas de desfazer pedidas: {self.refusals}")
        self.say(f"desconfirmações: {self.uncommits}")
        self.say(f"fase final: {phase}")
        self.say(f"vencedor: {json.dumps(winner, sort_keys=True)}")
        self.say(f"erros: {errors}")
        with open(os.path.join(self.folder, "sonda.txt"), "w", encoding="utf-8") as f:
            f.write("\n".join(self.out) + "\n")
        info = {
            "rotulo": self.spec["label"], "game_id": self.game_id, "tokens": self.tokens,
            "spectator": self.spectator_token, "setup": {k: self.spec[k] for k in ("map", "red", "blue", "type")},
            "opcoes": self.opts, "decisoes": self.decisions, "desfazeres": self.rollbacks,
            "recusas": self.refusals, "rewinds": self.rewinds, "conexoes": len(self.all),
            "quadros": sum(c.frames for c in self.all), "fase_final": phase, "vencedor": winner,
            "segundos": round(elapsed, 1),
        }
        with open(os.path.join(self.folder, "jogo.json"), "w", encoding="utf-8") as f:
            json.dump(info, f, ensure_ascii=False, indent=1)
        self.info = info


async def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("port", type=int)
    ap.add_argument("saida")
    ap.add_argument("--jogo", action="append", required=True)
    ap.add_argument("--em-serie", action="store_true", help="uma partida de cada vez (padrão: todas juntas)")
    args = ap.parse_args()
    base = f"http://127.0.0.1:{args.port}"
    ws_base = f"ws://127.0.0.1:{args.port}"
    games = [Jogo(s, base, ws_base, os.path.join(args.saida, s["label"])) for s in map(parse_spec, args.jogo)]
    failures = []

    async def one(game):
        try:
            await game.run()
            print(f"[{game.spec['label']}] {game.info['decisoes']} decisões, {game.info['quadros']} quadros, "
                  f"{game.info['segundos']} s, fim {game.info['fase_final']} {game.info['vencedor']}", flush=True)
            if game.info["fase_final"] != "GAME_OVER":
                failures.append(f"{game.spec['label']}: a partida não chegou ao GAME_OVER")
        except Stall as e:
            failures.append(str(e))
            print(f"[{game.spec['label']}] PAROU: {e}", flush=True)

    if args.em_serie:
        for g in games:
            await one(g)
    else:
        await asyncio.gather(*[one(g) for g in games])
    for f in failures:
        print("FALHA:", f)
    raise SystemExit(1 if failures else 0)


asyncio.run(main())
