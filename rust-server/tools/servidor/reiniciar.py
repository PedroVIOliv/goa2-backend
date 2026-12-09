"""Reinicia o servidor no meio da partida e grava o que cada jogador vê antes e depois (lote B, item 9).

Serve para o servidor Python de referência e para o Rust: a mesma sonda nos dois, com a mesma
semente, tem de dar as mesmas visões. O servidor é subido e morto por aqui (a pasta de dados é a
mesma entre os reinícios), e tudo vai pelo REST, que o Python e o Rust atendem pela mesma transação
dos comandos de WebSocket.

Uso (da raiz do repo, com o Python da referência):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  python3 tools/servidor/reiniciar.py python 8280 <pasta> <saida.jsonl> [--relogio]
  python3 tools/servidor/reiniciar.py rust 8281 <pasta> <saida.jsonl> --semente <a do Python>
      [--binario target/release/goa2-server]
  python3 tools/servidor/comparar_rest.py <python.jsonl> <rust.jsonl>

A semente do Python sai da primeira linha de `<pasta>/replays/<id>.jsonl` (o script a imprime no
fim); o Rust a recebe por `GOA2_TEST_SEED`.

O roteiro (cada marca `reinício` é uma morte e uma subida na mesma pasta):
 1. a mesa em planejamento com uma carta confirmada e a outra não: SIGKILL; as três visões;
 2. a outra confirma; a resolução anda até um pedido em aberto: SIGKILL; as três visões; se o pedido
    ficou com o mesmo `request_id` (o Rust o guarda, o Python o refaz: é a diferença que o
    comparador aceita, e `matar_e_continuar.py` confere que o Rust aceita o id de antes); mais
    jogadas;
 3. num pedido que oferece `can_rollback`: SIGKILL; `POST /rollback` de quem responde; as visões;
 4. a parada educada (SIGTERM) no meio de um pedido; as visões e mais jogadas;
 5. o fim do roteiro: as visões e o log (a cópia do `<id>.jsonl`, sem a hora e o motor, fica ao
    lado da saída, `<saida>.log`).

Com `--relogio` a partida nasce com `time_control` de prazos longos (nada vence durante a sonda) e
a visão leva o relógio. O servidor fica morto `--morto` segundos (5 com `--relogio`, mais que a
tolerância do comparador): o relógio retoma de onde parou, sem contar o tempo morto, nos dois
servidores. Os instantes absolutos (`server_now_ms`) andam esse tempo e a subida de cada servidor, e
o comparador os ancora de novo a cada reinício.

Respeita a regra do PC de trabalho: o servidor sobe com `taskset -c 4-7,12-15 nice -n 19`.
"""

import argparse
import json
import os
import re
import shlex
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
REF = os.environ.get("GOA2_REF", "/var/www/html/goa2/goa2-backend.wt/ludoroo-ai")

_args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
_args.add_argument("servidor", choices=["python", "rust"])
_args.add_argument("port", type=int)
_args.add_argument("pasta")
_args.add_argument("saida")
_args.add_argument("--semente", type=int, default=0)
_args.add_argument("--binario", default=os.path.join(ROOT, "target/release/goa2-server"))
_args.add_argument("--relogio", action="store_true")
_args.add_argument(
    "--morto",
    type=float,
    default=None,
    help="segundos com o servidor parado entre a morte e a subida (padrão: 5 com --relogio, senão 0)",
)
opts = _args.parse_args()
if opts.morto is None:
    opts.morto = 5.0 if opts.relogio else 0.0
PORT = opts.port
DIR = os.path.abspath(opts.pasta)
BASE = f"http://127.0.0.1:{PORT}"

TIME_CONTROL = {
    "planning_allowance_seconds": 600,
    "resolution_allowance_seconds": 600,
    "initiative_bonus_seconds": 0,
    "response_grant_seconds": 600,
    "initial_time_bank_seconds": 0,
    "time_bank_increment_seconds": 0,
    "max_time_bank_seconds": 0,
    "upgrade_allowance_seconds": 600,
    "automatic_turn_limit": 0,
    "enforce_timeouts": True,
}
NEW = {
    "map_name": "forgotten_island",
    "red_heroes": ["Arien"],
    "blue_heroes": ["Brogan"],
    "cheats_enabled": True,
    "game_type": "LONG",
    "time_control": TIME_CONTROL if opts.relogio else None,
    "player_names": {},
}
ID_RE = re.compile(r"\b[0-9a-f]{32}\b")

out = open(opts.saida, "w")
seen_ids = {}
counter = 0
GAME = ""
restarts = 0
proc = None


def anon(text):
    """O texto com o id da partida e os ids sorteados trocados por marcas na ordem de aparição.
    Depois do primeiro reinício o Python refaz os ids dos pedidos: só a forma conta (`<id>`)."""
    text = text.replace(GAME, "<partida>") if GAME else text
    if restarts:
        return ID_RE.sub("<id>", text)

    def swap(m):
        return seen_ids.setdefault(m.group(0), f"<id{len(seen_ids) + 1}>")

    return ID_RE.sub(swap, text)


def start():
    global proc
    os.makedirs(DIR, exist_ok=True)
    log = open(os.path.join(DIR, "server.log"), "ab")
    pin = ["taskset", "-c", "4-7,12-15", "nice", "-n", "19"]
    if opts.servidor == "python":
        env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": f"{REF}/src"}
        # `GOA2_PY_LAUNCH`: o comando que sobe o Python (a varredura roda o servidor sob o `coverage`).
        launch = shlex.split(os.environ.get("GOA2_PY_LAUNCH", f"{REF}/.venv/bin/python"))
        cmd = pin + [*launch, os.path.join(ROOT, "tools/servidor/subir_python.py"), str(PORT), DIR]
        cwd = ROOT
    else:
        env = {
            **os.environ,
            "GOA2_PORT": str(PORT),
            "GOA2_HOST": "127.0.0.1",
            "GOA2_CREATE_LIMIT_PER_HOUR": "1000",
            "GOA2_REPLAY_DIR": os.path.join(DIR, "replays"),
            "GOA2_SAVE_DIR": os.path.join(DIR, "games"),
            "GOA2_LOG_DIR": os.path.join(DIR, "logs"),
            "GOA2_BUG_REPORT_DIR": os.path.join(DIR, "bug_reports"),
            "GOA2_SHARE_DIR": os.path.join(DIR, "shares"),
        }
        if opts.semente:
            env["GOA2_TEST_SEED"] = str(opts.semente)
        cmd = pin + [opts.binario]
        cwd = DIR
    proc = subprocess.Popen(cmd, env=env, cwd=cwd, stdout=log, stderr=log)
    for _ in range(300):
        try:
            urllib.request.urlopen(BASE + "/heroes").read()
            return
        except OSError:
            time.sleep(0.1)
    proc.kill()
    raise RuntimeError("o servidor não subiu")


def stop(sig):
    """Mata o processo inteiro (o `taskset` e o `nice` entram por `exec`, então é um só)."""
    proc.send_signal(sig)
    try:
        proc.wait(timeout=30)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()


def restart(label, sig):
    global restarts
    stop(sig)
    # O tempo morto não conta no relógio da partida (o prazo continua de onde parou): com tempo
    # morto maior que a tolerância do comparador, um servidor que o contasse seria pego.
    time.sleep(opts.morto)
    start()
    restarts += 1
    call(f"{label}: o servidor voltou", "GET", "/heroes")


def http(method, path, body=None, token=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    if token is not None:
        req.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(req) as res:
            return res.status, res.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def call(label, method, path, token=None, body=None, show=None):
    """Um pedido: grava a resposta (com ids anônimos) e devolve `(status, corpo lido)`."""
    global counter
    status, text = http(method, path, body, token)
    counter += 1
    try:
        parsed = json.loads(text)
    except ValueError:
        parsed = {"_texto": text}
    shown = parsed
    if method == "POST" and path == "/games" and status == 201:
        # Os ids e os tokens da criação saem da semente no Rust e do sorteio no Python: só a forma conta.
        shown = {
            "game_id": "<partida>",
            "player_tokens": [{**p, "token": "<token>"} for p in parsed["player_tokens"]],
            "spectator_token": "<token>",
        }
    if method == "GET" and path == "/heroes":
        # A lista do Rust é a do Python sem os heróis que ainda não porta; aqui só importa que subiu.
        shown = {"heroes": len(parsed) > 0}
    if show is not None:
        shown = show(parsed)
    line = {
        "n": counter,
        "rotulo": label,
        "metodo": method,
        "caminho": path.replace(GAME, "{id}") if GAME else path,
        "status": status,
        "corpo": json.loads(anon(json.dumps(shown, ensure_ascii=False))),
    }
    out.write(json.dumps(line, ensure_ascii=False) + "\n")
    out.flush()
    return status, parsed


def pick(req, hero_id, i=0):
    """A opção `i` do pedido (módulo o número de opções)."""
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


def log_text():
    """O log da partida sem o que muda de uma subida para outra (hora, motor)."""
    path = os.path.join(DIR, "replays", f"{GAME}.jsonl")
    lines = []
    with open(path) as f:
        for raw in f:
            rec = json.loads(raw)
            for key in ("ts", "created_at", "engine"):
                rec.pop(key, None)
            lines.append(json.dumps(rec, sort_keys=True))
    return "\n".join(lines) + "\n"


def main():
    global GAME
    start()
    _, created = call("cria", "POST", "/games", body=NEW)
    GAME = created["game_id"]
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    spectator = created["spectator_token"]
    a, b = "hero_arien", "hero_brogan"
    ta, tb = tokens[a], tokens[b]
    g = f"/games/{GAME}"
    me = {a: ta, b: tb}
    # Quem responde a cada pedido pode mudar: vale o `input_request` que o próprio jogador vê.

    def views(tag):
        out_ = {}
        for who, token in [("a", ta), ("b", tb), ("espectador", spectator)]:
            _, out_[who] = call(f"vê {who} ({tag})", "GET", g, token=token)
        return out_

    def play_one(i):
        """Uma decisão de quem pode (primeiro `a`, depois `b`). Devolve o que ela fez."""
        for hero in (a, b):
            _, body = call(f"vê {hero[5:]} para jogar ({i})", "GET", g, token=me[hero])
            if body.get("winner"):
                return "fim"
            request = body.get("input_request")
            mine = own_hero(body["view"], hero)
            if request:
                selection = pick(request, hero, i)
                status, _ = call(f"responde {hero[5:]} ({i})", "POST", g + "/input", token=me[hero],
                                 body={"request_id": request["request_id"], "selection": selection})
                if status == 200:
                    return "respondeu"
            elif body["view"]["phase"] == "PLANNING" and mine["current_turn_card"] is None:
                if mine["hand"]:
                    call(f"joga {hero[5:]} ({i})", "POST", g + "/cards", token=me[hero],
                         body={"card_id": mine["hand"][i % len(mine["hand"])]["id"]})
                else:
                    call(f"passa {hero[5:]} ({i})", "POST", g + "/pass", token=me[hero])
                return "planejou"
        return "parado"

    def open_request(tag):
        for hero in (a, b):
            _, body = call(f"vê {hero[5:]} ({tag})", "GET", g, token=me[hero])
            if body.get("input_request"):
                return hero, body["input_request"]
        return None, None

    if opts.relogio:
        call("a pronto", "POST", g + "/ready", token=ta, body={"ready": True})
        call("b pronto", "POST", g + "/ready", token=tb, body={"ready": True})

    # 1. Planejamento pela metade.
    _, view = call("vê a", "GET", g, token=ta)
    hand = own_hero(view["view"], a)["hand"]
    call("a joga uma carta", "POST", g + "/cards", token=ta, body={"card_id": hand[0]["id"]})
    views("antes do reinício 1")
    restart("reinício 1 (SIGKILL no planejamento)", signal.SIGKILL)
    views("depois do reinício 1")
    _, view = call("vê b", "GET", g, token=tb)
    hand_b = own_hero(view["view"], b)["hand"]
    call("b joga uma carta", "POST", g + "/cards", token=tb, body={"card_id": hand_b[1]["id"]})
    call("a desfaz", "POST", g + "/uncommit", token=ta)
    call("a joga outra carta", "POST", g + "/cards", token=ta, body={"card_id": hand[2]["id"]})

    # 2. A resolução até um pedido em aberto, e a morte com ele aberto.
    i = 0
    while i < 14:
        i += 1
        if play_one(i) == "fim":
            break
    hero, request = open_request("pedido em aberto")
    old_id = request["request_id"] if request else None
    views("antes do reinício 2")
    restart("reinício 2 (SIGKILL com pedido em aberto)", signal.SIGKILL)
    after = views("depois do reinício 2")
    if hero is not None:
        now = after["a" if hero == a else "b"].get("input_request")
        call("o pedido ainda é o mesmo?", "GET", "/heroes",
             show=lambda _: {"mesmo_request_id": bool(now) and now["request_id"] == old_id})
    for _ in range(6):
        i += 1
        if play_one(i) == "fim":
            break

    # 3. O desfazer depois da morte.
    for _ in range(40):
        i += 1
        hero, request = open_request("procura can_rollback")
        if request and request.get("can_rollback"):
            break
        if play_one(i) == "fim":
            break
    else:
        request = None
    views("antes do reinício 3")
    restart("reinício 3 (SIGKILL com desfazer)", signal.SIGKILL)
    views("depois do reinício 3")
    if request and request.get("can_rollback"):
        call("rollback depois do reinício", "POST", g + "/rollback", token=me[hero])
        views("depois do rollback")
        for _ in range(4):
            i += 1
            if play_one(i) == "fim":
                break

    # 4. A parada educada.
    views("antes do reinício 4")
    restart("reinício 4 (SIGTERM)", signal.SIGTERM)
    views("depois do reinício 4")
    for _ in range(10):
        i += 1
        if play_one(i) == "fim":
            break

    # 5. O fim do roteiro: as visões e o log.
    views("no fim")
    stop(signal.SIGTERM)
    with open(opts.saida + ".log", "w") as f:
        f.write(log_text())
    seed_line = open(os.path.join(DIR, "replays", f"{GAME}.jsonl")).readline()
    print("semente:", json.loads(seed_line).get("seed"))
    print(f"{counter} pedidos gravados em {opts.saida}")


try:
    main()
finally:
    if proc is not None and proc.poll() is None:
        proc.kill()
        proc.wait()
