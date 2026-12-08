"""Mata o servidor Rust no meio da partida (SIGKILL) e confere que ela continua.

Sobe o servidor de verdade numa pasta de teste, joga uma partida Arien x Brogan por WebSocket até
haver um pedido em aberto, **mata o processo** (sem aviso, sem fechar nada) e sobe outro sobre a
mesma pasta. Confere, com os mesmos tokens:
  - a visão de cada jogador e o pedido em aberto (com o mesmo `request_id`) são idênticos;
  - uma resposta ao pedido antigo vale, e o log ganha uma linha (a partida continua de onde parou);
  - depois de um rewind aprovado por votação, matar de novo devolve o estado do rewind;
  - com `GOA2_MAX_GAMES=1`, a partida parada sai da memória quando outra é criada e volta, igual,
    no próximo acesso;
  - um pedido de troca de posição inicial pendente (2 x 2, estado de tela que o log não guarda)
    sobrevive à morte: volta nas duas visões com o mesmo id, a resposta ao id de antes vale, o pedido
    seguinte tem id novo, e quem já confirmou a carta não deixa pedido para trás;
  - com `GOA2_REPLAY=0`, nenhum arquivo é escrito.

Uso (da raiz do repo; `websockets` vem do Python da referência):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  $REF/.venv/bin/python tools/servidor/matar_e_continuar.py target/release/goa2-server 8046 <pasta>

Respeita a regra do PC de trabalho: o servidor sobe com `taskset -c 4-7,12-15 nice -n 19`. Sai com
código 1 se qualquer conferência falhar.
"""

import asyncio
import json
import os
import shutil
import signal
import subprocess
import sys
import time
import urllib.request

from websockets.asyncio.client import connect

BINARY, PORT, DIR = sys.argv[1], int(sys.argv[2]), os.path.abspath(sys.argv[3])
BASE = f"http://127.0.0.1:{PORT}"
WS = f"ws://127.0.0.1:{PORT}"
failures = []


def check(ok, what):
    print(("ok     " if ok else "FALHOU ") + what)
    if not ok:
        failures.append(what)


def start(extra=None, directory=DIR):
    env = {
        **os.environ,
        "GOA2_PORT": str(PORT),
        "GOA2_HOST": "127.0.0.1",
        "GOA2_REPLAY_DIR": os.path.join(directory, "replays"),
        "GOA2_SAVE_DIR": os.path.join(directory, "games"),
        **(extra or {}),
    }
    proc = subprocess.Popen(
        ["taskset", "-c", "4-7,12-15", "nice", "-n", "19", BINARY],
        env=env,
        stderr=open(os.path.join(directory, "server.log"), "ab"),
    )
    for _ in range(100):
        try:
            urllib.request.urlopen(BASE + "/heroes").read()
            return proc
        except OSError:
            time.sleep(0.1)
    proc.kill()
    raise RuntimeError("o servidor não subiu")


def kill(proc):
    """SIGKILL: o processo não tem chance de fechar nem gravar nada."""
    proc.send_signal(signal.SIGKILL)
    proc.wait()


def http(method, path, body=None, token=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(req) as res:
            return res.status, json.loads(res.read())
    except urllib.error.HTTPError as e:
        return e.code, json.loads(e.read() or b"null")


NEW_GAME = {"map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"],
            "game_type": "LONG"}


class Table:
    """Os dois jogadores ligados, cada um com a última `STATE_UPDATE` recebida."""

    def __init__(self, game_id, tokens):
        self.game_id, self.tokens = game_id, tokens
        self.ws, self.latest, self.proposal = {}, {}, {}
        self.tasks = []

    async def open(self):
        for hero, token in self.tokens.items():
            self.ws[hero] = await connect(f"{WS}/games/{self.game_id}/ws?token={token}", max_size=None)
            self.tasks.append(asyncio.create_task(self.read(hero)))
        await asyncio.sleep(0.5)

    async def read(self, hero):
        try:
            async for raw in self.ws[hero]:
                msg = json.loads(raw)
                if msg["type"] == "STATE_UPDATE":
                    self.latest[hero] = msg
                elif msg["type"] == "OVERRIDE_PROPOSED":
                    self.proposal[hero] = msg["proposal_id"]
        except Exception:  # noqa: BLE001  (a conexão cai quando o servidor é morto)
            pass

    async def say(self, hero, msg, wait=0.4):
        await self.ws[hero].send(json.dumps(msg))
        await asyncio.sleep(wait)

    async def close(self):
        for t in self.tasks:
            t.cancel()
        for ws in self.ws.values():
            try:
                await ws.close()
            except Exception:  # noqa: BLE001
                pass

    async def fresh(self):
        """Pede a visão de cada um e devolve `{view, input_request, awaiting_input}` por herói."""
        self.latest.clear()
        for hero in self.tokens:
            await self.say(hero, {"type": "GET_VIEW"}, 0.3)
        return {h: {k: m.get(k) for k in ("view", "input_request", "awaiting_input")}
                for h, m in self.latest.items()}

    async def play(self, decisions):
        """O planejamento (primeira carta) e `decisions` respostas (primeira opção)."""
        for hero in self.tokens:
            st = (await self.fresh())[hero]
            me = next(h for t in st["view"]["teams"].values() for h in t["heroes"] if h["id"] == hero)
            await self.say(hero, {"type": "COMMIT_CARD", "card_id": me["hand"][0]["id"]})
        done = 0
        while done < decisions:
            views = await self.fresh()
            hero = next((h for h, s in views.items() if s["input_request"]), None)
            if hero is None:
                break
            req = views[hero]["input_request"]
            options = req.get("options") or req.get("valid_options")
            pick = options[0]["id"] if isinstance(options[0], dict) else options[0]
            await self.say(hero, {"type": "SUBMIT_INPUT", "request_id": req["request_id"], "selection": pick})
            done += 1
        return done


def log_lines(game_id):
    with open(os.path.join(DIR, "replays", f"{game_id}.jsonl"), encoding="utf-8") as f:
        return [json.loads(line) for line in f if line.strip()]


def open_request(views):
    return next((v["input_request"] for v in views.values() if v["input_request"]), None)


async def scenario_kill():
    print("== SIGKILL no meio da partida ==")
    server = start()
    status, created = http("POST", "/games", NEW_GAME)
    check(status == 201, "partida criada")
    game_id = created["game_id"]
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    table = Table(game_id, tokens)
    await table.open()
    played = await table.play(3)
    before = await table.fresh()
    request = open_request(before)
    check(played == 3 and request is not None, f"{played} respostas jogadas e um pedido em aberto")
    lines_before = len(log_lines(game_id))
    check(lines_before == 1 + 2 + played, f"o log tem {lines_before} linhas (cabeçalho, 2 cartas, {played} respostas)")
    await table.close()
    kill(server)
    check(server.returncode == -signal.SIGKILL, "servidor morto com SIGKILL")

    server = start()
    status, again = http("GET", f"/games/{game_id}/spectator-token", token=next(iter(tokens.values())))
    check(status == 200 and again["spectator_token"] == created["spectator_token"], "os tokens valem depois da volta")
    table = Table(game_id, tokens)
    await table.open()
    after = await table.fresh()
    check(after == before, "a visão de cada jogador e o pedido em aberto são idênticos")
    check(open_request(after)["request_id"] == request["request_id"], "o `request_id` aberto é o mesmo")
    # Responde ao pedido de antes da morte.
    hero = next(h for h, s in after.items() if s["input_request"])
    options = request.get("options") or request.get("valid_options")
    pick = options[0]["id"] if isinstance(options[0], dict) else options[0]
    table.latest.clear()
    await table.say(hero, {"type": "SUBMIT_INPUT", "request_id": request["request_id"], "selection": pick})
    check(len(log_lines(game_id)) == lines_before + 1, "a resposta ao pedido antigo vale e o log ganha uma linha")

    print("== rewind por votação, depois SIGKILL ==")
    first, second = tokens
    total = len(log_lines(game_id)) - 1
    target = max(1, total - 2)
    await table.say(first, {"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": target})
    await table.say(second, {"type": "VOTE_OVERRIDE", "proposal_id": table.proposal[second], "approve": True})
    lines = log_lines(game_id)
    check(lines[-1]["type"] == "ov_rewind" and lines[-1]["to"] == target and len(lines) == total + 2,
          "o rewind foi aprovado e o log só cresceu (a linha `ov_rewind` no fim)")
    rewound = await table.fresh()
    await table.close()
    kill(server)
    server = start()
    table = Table(game_id, tokens)
    await table.open()
    check(await table.fresh() == rewound, "depois do rewind e de um SIGKILL a partida volta igual")
    await table.close()

    print("== GOA2_MAX_GAMES=1: a parada sai da memória e volta ==")
    kill(server)
    server = start({"GOA2_MAX_GAMES": "1"})
    table = Table(game_id, tokens)
    await table.open()
    snapshot = await table.fresh()
    await table.close()
    await asyncio.sleep(0.3)
    status, other = http("POST", "/games", NEW_GAME)
    check(status == 201, "com o teto cheio, a partida parada sai da memória e a criação passa")
    other_tokens = {p["hero_id"]: p["token"] for p in other["player_tokens"]}
    keep = Table(other["game_id"], other_tokens)
    await keep.open()  # a nova tem conexão: só a primeira pode sair
    status, _ = http("POST", "/games", NEW_GAME)
    check(status == 503, "com todas as partidas conectadas, a criação recebe 503")
    await keep.close()
    await asyncio.sleep(0.3)
    table = Table(game_id, tokens)
    await table.open()
    check(await table.fresh() == snapshot, "a partida que saiu da memória volta do log, idêntica")
    await table.close()
    kill(server)


async def scenario_swaps():
    print("== pedido de troca pendente, depois SIGKILL (2 x 2) ==")
    server = start()
    game = {"map_name": "forgotten_island", "red_heroes": ["Arien", "Rowenna"],
            "blue_heroes": ["Brogan", "Misa"], "game_type": "LONG", "cheats_enabled": True}
    status, created = http("POST", "/games", game)
    check(status == 201, "partida 2 x 2 criada")
    game_id = created["game_id"]
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    arien, rowenna = "hero_arien", "hero_rowenna"

    def requests(table, hero):
        return table.latest[hero]["view"]["starting_position"]["requests"]

    async def swap(table, hero, **kw):
        await table.say(hero, {"type": "STARTING_POSITION", **kw})

    table = Table(game_id, tokens)
    await table.open()
    await swap(table, arien, op="request_swap", target=rowenna)
    await table.say(rowenna, {"type": "GET_VIEW"})
    asked = requests(table, rowenna)
    check(len(asked) == 1, "o pedido aparece para quem foi pedido")
    check(len(log_lines(game_id)) == 1, "pedir não vai para o log")
    await table.close()
    kill(server)

    server = start()
    table = Table(game_id, tokens)
    await table.open()
    for hero in (arien, rowenna):
        await table.say(hero, {"type": "GET_VIEW"}, 0.3)
    check(requests(table, rowenna) == asked and requests(table, arien) == asked,
          "depois do SIGKILL o pedido volta nas duas visões, com o mesmo id")
    await swap(table, rowenna, op="respond_swap", request_id=asked[0]["id"], accept=True)
    check(log_lines(game_id)[-1]["type"] == "starting_position", "a resposta ao id de antes da morte vale (a troca entra no log)")
    await swap(table, arien, op="request_swap", target=rowenna)
    await table.say(rowenna, {"type": "GET_VIEW"}, 0.3)
    again = requests(table, rowenna)
    check(len(again) == 1 and again[0]["id"] != asked[0]["id"], "o pedido seguinte tem id novo")
    await table.close()
    kill(server)

    server = start()
    table = Table(game_id, tokens)
    await table.open()
    await table.say(rowenna, {"type": "GET_VIEW"}, 0.3)
    check(requests(table, rowenna) == again, "o segundo pedido também volta")
    me = next(h for t in table.latest[rowenna]["view"]["teams"].values() for h in t["heroes"] if h["id"] == rowenna)
    await table.say(rowenna, {"type": "COMMIT_CARD", "card_id": me["hand"][0]["id"]})
    await table.say(arien, {"type": "GET_VIEW"}, 0.3)
    check(requests(table, arien) == [], "quem confirma a carta apaga o pedido")
    await table.close()
    kill(server)

    server = start()
    table = Table(game_id, tokens)
    await table.open()
    await table.say(arien, {"type": "GET_VIEW"}, 0.3)
    check(requests(table, arien) == [], "e o pedido apagado não volta depois de outra morte")
    await table.close()
    kill(server)


async def scenario_off():
    print("== GOA2_REPLAY=0: nada em disco ==")
    off = os.path.join(DIR, "off")
    os.makedirs(off, exist_ok=True)
    server = start({"GOA2_REPLAY": "0"}, directory=off)
    status, created = http("POST", "/games", NEW_GAME)
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    table = Table(created["game_id"], tokens)
    await table.open()
    await table.play(2)
    first, second = tokens
    await table.say(first, {"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 1})
    await table.say(second, {"type": "VOTE_OVERRIDE", "proposal_id": table.proposal[second], "approve": True})
    check(not os.path.exists(os.path.join(off, "replays")) and not os.path.exists(os.path.join(off, "games")),
          "nenhuma pasta de log nem de meta foi criada")
    status, history = http("GET", f"/games/{created['game_id']}/overrides/history", token=tokens[first])
    check(status == 200 and history == {"total": 0, "decisions": []}, "o histórico é uma lista vazia")
    await table.close()
    kill(server)
    server = start({"GOA2_REPLAY": "0"}, directory=off)
    status, _ = http("GET", f"/games/{created['game_id']}/spectator-token", token=tokens[first])
    check(status == 401, "sem log a partida não volta depois de um reinício")
    kill(server)


async def main():
    shutil.rmtree(DIR, ignore_errors=True)
    os.makedirs(DIR)
    await scenario_kill()
    await scenario_swaps()
    await scenario_off()
    print("FALHAS:" if failures else "tudo certo", *failures, sep="\n  " if failures else " ")
    sys.exit(1 if failures else 0)


asyncio.run(main())
