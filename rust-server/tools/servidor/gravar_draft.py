"""Sonda o draft de um servidor do jogo como o navegador o usaria e grava o que viu (F10).

Serve para o servidor Python de referência (`subir_python.py`) e para o servidor Rust: a mesma
sonda nos dois, com as mesmas sementes, tem de dar as mesmas respostas, os mesmos erros e as
mesmas mensagens do WebSocket (`docs/pesquisa/servidor-rust.md`, seção 7). Quem compara é
`comparar_draft.py`.

Uso (o Python da referência tem o `websockets`). Os dois servidores sobem com as mesmas sementes
e o mesmo elenco (`GOA2_TEST_DRAFT_SEED`, `GOA2_TEST_SEED`, `GOA2_TEST_DRAFT_HEROES`: o Python
lê da própria `subir_python.py`; o Rust, do ambiente) e com um limite de criação folgado:
  $REF/.venv/bin/python tools/servidor/gravar_draft.py <porta> <saida.jsonl> [--silencio S]

O que a sonda faz, na ordem (cada trecho é uma seção que o comparador nomeia):

1. `criar`: o `POST /drafts` com cada defeito possível (JSON torto, sem `Content-Type` de JSON,
   corpo que não é objeto, campo ausente, de tipo errado, nome em branco, `time_control` inválido,
   `game_type`, modo, estrelas e mapa errados, todos juntos para a ordem das conferências, o caos
   sem o elenco inteiro) e os mapas e os modos;
2. `saguao`: um saguão de seis jogadores: ver sem credencial, com credencial torta, de outro
   rascunho, como espectador; entrar com nome em branco, comprido e com acento, o sétimo recusado;
   times (certo, inválido, espectador), capitão (o anfitrião, o convidado, quem não existe, quem
   saiu do time), sortear os times, mudar cada configuração (e cada defeito dela, na ordem das
   conferências), e todas as recusas do `start` (não é o anfitrião, total que não é de partida,
   time vazio, times desequilibrados, caos com times diferentes, estrelas demais cortadas, o que
   fica no saguão depois de um `start` recusado); o `start`; e tudo o que deixa de valer depois;
3. `partida-*`: um draft de cada modo, de ponta a ponta, com dois ou três sockets abertos (o
   anfitrião, um convidado, o espectador) e cada mensagem que chega: as recusas de ação (espectador,
   time e capitão errados, herói fora do elenco, já banido, já escolhido), as ações, as recusas de
   `claim` (espectador, herói que não é do time, herói de outro jogador), os `claim` e, no último, a
   criação da partida. Na primeira (a partida de semente fixa) a sonda ainda entra na partida
   criada pelo WebSocket da partida, de jogador e de espectador, e grava a primeira mensagem;
4. `ws`: o WebSocket do draft: os handshakes recusados, `GET_VIEW`, texto que não é JSON, tipos
   desconhecidos, e as entradas em que o Rust responde diferente do Python de propósito (conexões
   `dif-*`, tabela em `comparar_draft.py`).

Cada quadro vai para <saida.jsonl>, uma linha por quadro:
- `{"dir": "rest", ...}`: o pedido (`as` quem, método, caminho, corpo, `Content-Type`) e a resposta
  (status, `Content-Type`, corpo);
- `{"dir": "recv"|"send"|"close"|"reject", "conn": nome, ...}`: o WebSocket.
Os ids e os tokens sorteados saem trocados por rótulos (`D1`, `D1:p2`, `D1:spec`, `G1`...) no
fim, pela ordem em que a sonda os conheceu; `created_at` vira `TS`.
"""

import argparse
import asyncio
import json
import re
import urllib.error
import urllib.request

from websockets.asyncio.client import connect
from websockets.exceptions import ConnectionClosed, InvalidStatus

_args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
_args.add_argument("port", type=int)
_args.add_argument("saida")
_args.add_argument("--silencio", type=float, default=0.12, metavar="S")
_opts = _args.parse_args()
PORT = _opts.port
OUT = _opts.saida
QUIET = _opts.silencio
BASE = f"http://127.0.0.1:{PORT}"
WS = f"ws://127.0.0.1:{PORT}"

# Duas faixas: o Rust recusa o mapa no draft (jogável só com uma), o Python aceita.
MULTI_LANE_MAP = "across_the_river"
TIME_CONTROL = {
    "planning_allowance_seconds": 30,
    "resolution_allowance_seconds": 3,
    "initiative_bonus_seconds": 0,
    "response_grant_seconds": 3,
    "initial_time_bank_seconds": 0,
    "time_bank_increment_seconds": 0,
    "max_time_bank_seconds": 0,
    "upgrade_allowance_seconds": 30,
    "automatic_turn_limit": 0,
    "enforce_timeouts": True,
}

LOG = []  # os quadros, na ordem em que chegaram
LABELS = {}  # valor sorteado -> rótulo
SECTION = ["início"]
conns = {}  # nome -> a conexão aberta


class Lobby:
    """Um rascunho: o número, o id e o token de cada um (`p1`, `p2`..., `spec`)."""

    count = 0
    extra = 0

    def __init__(self, response, only_python=False):
        """`only_python`: o rascunho que só o Python cria (o mapa de várias faixas); tem rótulo à
        parte (`X1`) para não deslocar a numeração dos outros."""
        if only_python:
            Lobby.extra += 1
            self.n = f"X{Lobby.extra}"
        else:
            Lobby.count += 1
            self.n = Lobby.count
        self.id = response["draft_id"]
        self.tok = {"p1": response["player_token"], "spec": response["spectator_token"]}
        learn(self.id, f"D{self.n}")
        learn(self.tok["p1"], f"D{self.n}:p1")
        learn(self.tok["spec"], f"D{self.n}:spec")

    def add(self, player_id, token):
        self.tok[player_id] = token
        learn(token, f"D{self.n}:{player_id}")


def learn(value, label):
    if value and value not in LABELS:
        LABELS[value] = label


def http(method, path, body=None, raw=None, ctype="application/json", token=None, header=None):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if data is not None and ctype:
        req.add_header("Content-Type", ctype)
    if header is not None:
        req.add_header("Authorization", header)
    elif token is not None:
        req.add_header("Authorization", "Bearer " + token)
    try:
        with urllib.request.urlopen(req) as res:
            return res.status, res.headers.get("content-type"), res.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type"), e.read().decode()


def parse(text):
    try:
        return json.loads(text)
    except ValueError:
        return text


async def call(lobby, who, method, sub, body=None, raw=None, ctype="application/json", dif=None):
    """Um pedido REST. `who`: `p1`, `p2`..., `spec`, `none` (sem credencial), `bad` (token que não
    existe), `basic` (esquema errado) ou `other` (o anfitrião de outro rascunho, `lobby.other`)."""
    path = (f"/drafts/{lobby.id}" if lobby else "/drafts") + sub
    token = header = None
    if who == "bad":
        token = "zzz"
    elif who == "basic":
        header = "Basic abc"
    elif who == "other":
        token = lobby.other.tok["p1"]
    elif who != "none":
        token = lobby.tok[who]
    status, ctype_back, text = await asyncio.to_thread(
        http, method, path, body, raw, ctype, token, header
    )
    resp = parse(text)
    entry = {
        "dir": "rest",
        "section": SECTION[0],
        "as": who,
        "method": method,
        "path": path,
        "ctype": ctype if (body is not None or raw is not None) else None,
        "req": body if raw is None else raw.decode(errors="replace"),
        "status": status,
        "resp_ctype": ctype_back,
        "resp": resp,
    }
    if dif:
        entry["dif"] = dif
    LOG.append(entry)
    await settle()
    return status, resp


async def create(body=None, **kw):
    """`POST /drafts`; guarda o rascunho se ele nasceu."""
    status, resp = await call(None, "none", "POST", "", body, **kw)
    return Lobby(resp, only_python="dif" in kw) if status == 201 else None


async def join(lobby, name):
    status, resp = await call(lobby, "none", "POST", "/join", {"display_name": name})
    if status == 200:
        lobby.add(resp["player_id"], resp["player_token"])
    return resp


# ---- WebSocket ----


async def reader(name, socket):
    try:
        async for message in socket:
            LOG.append({"dir": "recv", "conn": name, "section": SECTION[0], "msg": parse(message)})
    except ConnectionClosed:
        pass
    close = socket.close_code
    LOG.append(
        {
            "dir": "close",
            "conn": name,
            "section": SECTION[0],
            "code": close,
            "reason": socket.close_reason,
        }
    )


async def open_ws(name, url_path, token, query=True):
    """Abre um socket. O handshake recusado (HTTP) vira `reject`; o resto, as mensagens e o `close`."""
    url = f"{WS}{url_path}" + (f"?token={token}" if query else "")
    try:
        socket = await connect(url, max_size=None)
    except InvalidStatus as e:
        LOG.append({"dir": "reject", "conn": name, "section": SECTION[0], "status": e.response.status_code})
        await settle()
        return None
    conns[name] = (socket, asyncio.create_task(reader(name, socket)))
    await settle()
    return socket


async def draft_ws(name, lobby, who, **kw):
    if who == "bad":
        token = "zzz"
    elif who == "empty":
        token = ""
    elif who == "other":
        token = lobby.other.tok["p1"]
    else:
        token = lobby.tok[who]
    return await open_ws(name, f"/drafts/{lobby.id}/ws", token, **kw)


async def send(name, text):
    socket, _ = conns[name]
    LOG.append({"dir": "send", "conn": name, "section": SECTION[0], "msg": text})
    try:
        await socket.send(text)
    except ConnectionClosed:
        pass
    await settle()


async def close_ws(name):
    socket, task = conns.pop(name)
    await socket.close()
    await asyncio.wait_for(task, 5)


async def settle():
    """Espera as mensagens assentarem: nada novo por `QUIET` segundos."""
    last = -1
    while last != len(LOG):
        last = len(LOG)
        await asyncio.sleep(QUIET)


# ---- A conversa de cada seção ----


async def section_criar():
    SECTION[0] = "criar"
    await call(None, "none", "GET", "/modes")
    await call(None, "none", "GET", "/maps")
    base = {"host_name": "Ana"}
    bad = [
        ("JSON torto", {"raw": b"{"}),
        ("JSON torto sem Content-Type", {"raw": b"{", "ctype": None}),
        ("objeto sem Content-Type de JSON", {"raw": b'{"host_name":"Ana"}', "ctype": "text/plain"}),
        ("sem corpo", {}),
        ("lista", {"body": []}),
        ("texto", {"body": "Ana"}),
        ("número", {"body": 7}),
        ("null", {"raw": b"null"}),
        ("objeto vazio", {"body": {}}),
        ("nome que não é texto", {"body": {"host_name": 5}}),
        ("nome em branco", {"body": {"host_name": "   "}}),
        ("nome vazio", {"body": {"host_name": ""}}),
        ("mapa que não é texto", {"body": {**base, "map_name": 3}}),
        ("estrelas texto", {"body": {**base, "max_hero_stars": "abc"}}),
        ("estrelas fracionárias", {"body": {**base, "max_hero_stars": 2.5}}),
        ("estrelas enormes", {"body": {**base, "max_hero_stars": 1e30}}),
        ("estrelas nulas", {"body": {**base, "max_hero_stars": None}}),
        ("cheats que não é bool", {"body": {**base, "cheats_enabled": "maybe"}}),
        ("cheats lista", {"body": {**base, "cheats_enabled": []}}),
        ("tipo de partida que não é texto", {"body": {**base, "game_type": 1}}),
        ("time_control não é objeto", {"body": {**base, "time_control": 5}}),
        ("time_control negativo", {"body": {**base, "time_control": {**TIME_CONTROL, "planning_allowance_seconds": -1}}}),
        ("time_control campo extra", {"body": {**base, "time_control": {**TIME_CONTROL, "x": 1}}}),
        ("time_control vazio", {"body": {**base, "time_control": {}}}),
        ("tudo errado de uma vez (422 antes dos 400)", {"body": {"host_name": " ", "game_type": 1, "max_hero_stars": "x"}}),
        ("tipo de partida", {"body": {**base, "game_type": "MEDIUM"}}),
        ("tipo de partida em minúsculas", {"body": {**base, "game_type": "long"}}),
        ("modo", {"body": {**base, "draft_mode": "random"}}),
        ("estrelas 0", {"body": {**base, "max_hero_stars": 0}}),
        ("estrelas 5", {"body": {**base, "max_hero_stars": 5}}),
        ("mapa", {"body": {**base, "map_name": "nope"}}),
        ("a ordem: tipo, modo, estrelas, mapa", {"body": {**base, "game_type": "X", "draft_mode": "x", "max_hero_stars": 9, "map_name": "nope"}}),
        ("a ordem: modo, estrelas, mapa", {"body": {**base, "draft_mode": "x", "max_hero_stars": 9, "map_name": "nope"}}),
        ("a ordem: estrelas, mapa", {"body": {**base, "max_hero_stars": 9, "map_name": "nope"}}),
        ("caos sem o elenco inteiro", {"body": {**base, "draft_mode": "chaos", "max_hero_stars": 3}}),
        ("caos com mapa que não existe (o mapa vem antes)", {"body": {**base, "draft_mode": "chaos", "max_hero_stars": 3, "map_name": "nope"}}),
    ]
    for _label, kw in bad:
        await create(**kw)
    # Os que passam, com os valores que o Pydantic aceita (texto numérico, 1/0, `yes`).
    accepted = [
        {"body": {**base, "max_hero_stars": "3"}},
        {"body": {**base, "max_hero_stars": 2.0}},
        {"body": {**base, "max_hero_stars": True}},
        {"body": {**base, "cheats_enabled": "yes"}},
        {"body": {**base, "cheats_enabled": 1}},
        {"body": {**base, "time_control": TIME_CONTROL}},
        {"body": {**base, "time_control": None}},
        {"body": {**base, "extra": "ignorado"}},
        {"body": {"host_name": "  " + "x" * 30 + "  "}},
        {"body": {"host_name": "Ana", "game_type": "QUICK", "map_name": "narrow_passages"}},
        {"body": {"host_name": "Ana", "draft_mode": "chaos", "max_hero_stars": 4}},
    ]
    for kw in accepted:
        await create(**kw)
    # O mapa de várias faixas: o Python o aceita; o Rust o recusa já aqui (diferença de propósito).
    await create({**base, "map_name": MULTI_LANE_MAP}, dif="mapa-multifaixa")
    # E o mesmo mapa pelo `PATCH`, num rascunho só para isso (no Python o mapa muda).
    spare = await create(base)
    await call(spare, "p1", "PATCH", "/settings", {"map_name": MULTI_LANE_MAP}, dif="mapa-multifaixa")


async def section_saguao():
    SECTION[0] = "saguão"
    lobby = await create({"host_name": "Ana", "draft_mode": "simple_draft"})
    other = await create({"host_name": "Zeca"})
    lobby.other = other
    ws_host = await draft_ws("saguao-host", lobby, "p1")
    ws_spec = await draft_ws("saguao-spec", lobby, "spec")
    assert ws_host and ws_spec
    for who in ("p1", "spec", "none", "bad", "basic", "other"):
        await call(lobby, who, "GET", "")
    # Barra no fim: o Python redireciona (307) e o `urllib` segue; o Rust não redireciona.
    await call(lobby, "p1", "GET", "/", dif="barra-final")
    await call(lobby, "p1", "GET", "/team")
    await call(lobby, "p1", "DELETE", "")
    # Entrar.
    await join(lobby, "Bia")
    for name in (" ", "", "x" * 30, "Cris", "Dani", "  Édu  ", "Fê"):
        await join(lobby, name)
    await call(lobby, "none", "POST", "/join", raw=b"{")
    await call(lobby, "none", "POST", "/join", raw=b'{"display_name": "x"}', ctype="text/plain")
    await call(lobby, "none", "POST", "/join")
    await call(lobby, "none", "POST", "/join", {})
    await call(lobby, "none", "POST", "/join", {"display_name": 5})
    ghost = Lobby.__new__(Lobby)
    ghost.id = "nope"
    ghost.tok = {}
    await call(ghost, "none", "POST", "/join", {"display_name": "Gus"})
    await call(ghost, "none", "POST", "/join", raw=b"{")
    await call(ghost, "bad", "GET", "")
    # Times.
    for who, body in (
        ("spec", {"team": "RED"}),
        ("p1", {"team": "GREEN"}),
        ("p1", {"team": "red"}),
        ("p1", {"team": 5}),
        ("p1", {}),
        ("p1", None),
    ):
        await call(lobby, who, "POST", "/team", body)
    await call(lobby, "none", "POST", "/team", raw=b"{")
    await call(lobby, "bad", "POST", "/team", raw=b"{")
    await call(lobby, "other", "POST", "/team", raw=b"{")
    await call(lobby, "other", "POST", "/team")
    await call(lobby, "p1", "POST", "/team", raw=b"{")
    await call(lobby, "p1", "POST", "/team", raw=b'{"team":"RED"}', ctype="text/plain")
    for pid, team in (("p1", "RED"), ("p2", "BLUE"), ("p3", "RED"), ("p4", "BLUE"), ("p5", "RED"), ("p6", "BLUE")):
        await call(lobby, pid, "POST", "/team", {"team": team})
    await call(lobby, "p3", "POST", "/team", {"team": "RED"})
    # Sair do time e entrar de novo.
    await call(lobby, "spec", "POST", "/leave-team")
    await call(lobby, "p6", "POST", "/leave-team")
    await call(lobby, "p6", "POST", "/leave-team")
    await call(lobby, "p6", "POST", "/captain", {"player_id": "p6"})
    await call(lobby, "p1", "POST", "/captain", {"player_id": "p6"})
    await call(lobby, "p6", "POST", "/team", {"team": "BLUE"})
    # Capitão.
    await call(lobby, "p2", "POST", "/captain", {"player_id": "p4"})
    await call(lobby, "spec", "POST", "/captain", {"player_id": "p1"})
    await call(lobby, "p1", "POST", "/captain", {"player_id": "p9"})
    await call(lobby, "p1", "POST", "/captain", {"player_id": 3})
    await call(lobby, "p1", "POST", "/captain", {})
    await call(lobby, "p1", "POST", "/captain", {"player_id": "p4"})
    await call(lobby, "p1", "POST", "/captain", {"player_id": "p3"})
    # Sortear os times.
    await call(lobby, "p2", "POST", "/randomize-teams")
    await call(lobby, "spec", "POST", "/randomize-teams")
    await call(lobby, "none", "POST", "/randomize-teams")
    await call(lobby, "p1", "POST", "/randomize-teams")
    await call(lobby, "p1", "POST", "/randomize-teams")
    # Configurações.
    settings = [
        ("p2", {"game_type": "QUICK"}),
        ("p2", {"game_type": "X"}),
        ("spec", {"game_type": "QUICK"}),
        ("p1", {}),
        ("p1", {"game_type": "QUICK"}),
        ("p1", {"game_type": "X"}),
        ("p1", {"game_type": None}),
        ("p1", {"draft_mode": "nope"}),
        ("p1", {"max_hero_stars": 0}),
        ("p1", {"max_hero_stars": 5}),
        ("p1", {"max_hero_stars": "3"}),
        ("p1", {"map_name": "nope"}),
        ("p1", {"map_name": None}),
        ("p1", {"map_name": "narrow_passages"}),
        ("p1", {"map_name": "forgotten_island", "cheats_enabled": True}),
        ("p1", {"cheats_enabled": "maybe"}),
        ("p1", {"game_type": "X", "draft_mode": "nope", "max_hero_stars": 9, "map_name": "nope"}),
        ("p1", {"draft_mode": "nope", "max_hero_stars": 9, "map_name": "nope"}),
        ("p1", {"max_hero_stars": 9, "map_name": "nope"}),
        ("p1", {"time_control": TIME_CONTROL}),
        ("p1", {"time_control": {**TIME_CONTROL, "planning_allowance_seconds": -5}}),
        ("p1", {"time_control": 7}),
        ("p1", {"time_control": None}),
        ("p1", {"draft_mode": "chaos", "max_hero_stars": 3}),
        ("p1", {"max_hero_stars": 3}),
        ("p1", {"draft_mode": "chaos"}),
        ("p1", {"draft_mode": "sequential_ban_pick", "max_hero_stars": 4, "game_type": "LONG"}),
        ("p1", {"draft_mode": "chaos", "max_hero_stars": 4}),
        ("p1", {"draft_mode": "simple_draft", "unknown": 1}),
    ]
    for who, body in settings:
        await call(lobby, who, "PATCH", "/settings", body)
    await call(lobby, "p1", "PATCH", "/settings", raw=b"{")
    await call(lobby, "none", "PATCH", "/settings", raw=b"{")
    await call(lobby, "p1", "PATCH", "/settings")
    await call(lobby, "p1", "PATCH", "/settings", [])
    # Recusas do `start`, uma a uma.
    await call(lobby, "p2", "POST", "/start")
    await call(lobby, "spec", "POST", "/start")
    await call(lobby, "none", "POST", "/start")
    await call(lobby, "p1", "POST", "/team", {"team": "RED"})  # (o sorteio pode ter posto o anfitrião no azul)
    for pid in ("p6", "p5", "p4", "p3", "p2"):
        await call(lobby, pid, "POST", "/leave-team")
    await call(lobby, "p1", "POST", "/start")  # 1 jogador: não é tamanho de partida
    await call(lobby, "p2", "POST", "/team", {"team": "RED"})
    await call(lobby, "p3", "POST", "/team", {"team": "RED"})
    await call(lobby, "p1", "POST", "/start")  # 3 jogadores
    await call(lobby, "p4", "POST", "/team", {"team": "RED"})
    await call(lobby, "p1", "POST", "/start")  # 4 no vermelho: o azul sem ninguém
    await call(lobby, "p1", "GET", "")
    await call(lobby, "p5", "POST", "/team", {"team": "BLUE"})
    await call(lobby, "p1", "POST", "/start")  # 4 contra 1: desequilibrado
    await call(lobby, "p1", "GET", "")  # o que o `start` recusado deixou no saguão
    await call(lobby, "p4", "POST", "/team", {"team": "BLUE"})  # 3 contra 2
    await call(lobby, "p1", "PATCH", "/settings", {"draft_mode": "chaos"})
    await call(lobby, "p1", "POST", "/start")  # caos com 3 contra 2
    await call(lobby, "p1", "GET", "")
    await call(lobby, "p6", "POST", "/team", {"team": "BLUE"})  # 3 contra 3
    await call(lobby, "p1", "PATCH", "/settings", {"draft_mode": "sequential_ban_pick", "max_hero_stars": 1})
    await call(lobby, "p1", "POST", "/start")  # poucos heróis de uma estrela
    await call(lobby, "p1", "GET", "")
    await call(lobby, "p1", "PATCH", "/settings", {"max_hero_stars": 4})
    # O saguão está cheio: o sétimo não entra.
    await join(lobby, "Gus")
    await call(lobby, "p1", "POST", "/start")
    # Depois do `start`, nada do saguão vale.
    await join(lobby, "Tarde")
    for who, sub, body in (
        ("p1", "/team", {"team": "BLUE"}),
        ("p1", "/leave-team", None),
        ("p1", "/randomize-teams", None),
        ("p1", "/captain", {"player_id": "p3"}),
        ("p1", "/start", None),
        ("p1", "/claim", {"hero": "Arien"}),
    ):
        await call(lobby, who, "POST", sub, body)
    await call(lobby, "p1", "PATCH", "/settings", {"game_type": "QUICK"})
    await call(lobby, "p2", "GET", "")
    await call(lobby, "spec", "GET", "")
    for name in ("saguao-host", "saguao-spec"):
        await close_ws(name)


async def play(label, mode, red, blue, game_type="LONG", cheats=False, tc=None, stars=4, first=False, sort_teams=False):
    """Um draft de ponta a ponta no modo `mode`, `red` contra `blue` (o primeiro jogador é o
    anfitrião). Com `sort_teams`, o anfitrião sorteia os times em vez de os escolher."""
    SECTION[0] = f"partida-{label}"
    lobby = await create(
        {
            "host_name": "Ana",
            "draft_mode": mode,
            "game_type": game_type,
            "cheats_enabled": cheats,
            "max_hero_stars": stars,
            "time_control": tc,
        }
    )
    lobby.other = await create({"host_name": "Zeca"})
    names = ["Ana", "Bia", "Cris", "Dani", "Edu", "Fê"][: red + blue]
    await draft_ws(f"{label}-p1", lobby, "p1")
    await draft_ws(f"{label}-spec", lobby, "spec")
    for i, name in enumerate(names[1:], start=2):
        await join(lobby, name)
        if i == 2:
            await draft_ws(f"{label}-p2", lobby, "p2")
    pids = [f"p{i}" for i in range(1, len(names) + 1)]
    if sort_teams:
        await call(lobby, "p1", "POST", "/randomize-teams")
    else:
        for i, pid in enumerate(pids):
            await call(lobby, pid, "POST", "/team", {"team": "RED" if i < red else "BLUE"})
    status, view = await call(lobby, "p1", "POST", "/start")
    assert status == 200, view
    draft = view["draft"]
    players = draft["players"]
    captain = {t: next(p["id"] for p in players if p["team"] == t and p["is_captain"]) for t in ("RED", "BLUE")}

    def available(d):
        used = set(d["bans"]["RED"] + d["bans"]["BLUE"] + d["picks"]["RED"] + d["picks"]["BLUE"])
        return [h for h in d["hero_pool"] if h not in used]

    step_no = 0
    while draft["status"] == "DRAFTING":
        step = draft["sequence"][draft["current_index"]]
        team, other_team = step["team"], "BLUE" if step["team"] == "RED" else "RED"
        hero = available(draft)[0]
        if step_no == 0:
            # Todas as recusas de uma ação.
            await call(lobby, "spec", "POST", "/action", {"hero": hero})
            await call(lobby, "none", "POST", "/action", {"hero": hero})
            await call(lobby, captain[other_team], "POST", "/action", {"hero": hero})
            mate = next((p["id"] for p in players if p["team"] == team and not p["is_captain"]), None)
            if mate:
                await call(lobby, mate, "POST", "/action", {"hero": hero})
            await call(lobby, captain[team], "POST", "/action", {"hero": "Nobody"})
            await call(lobby, captain[team], "POST", "/action", {"hero": 5})
            await call(lobby, captain[team], "POST", "/action", {})
            await call(lobby, captain[team], "POST", "/action", raw=b"{")
            await call(lobby, captain[team], "POST", "/claim", {"hero": hero})
        if step_no == 2 and draft["bans"]["RED"] + draft["bans"]["BLUE"] + draft["picks"]["RED"] + draft["picks"]["BLUE"]:
            gone = (draft["bans"]["RED"] + draft["bans"]["BLUE"] + draft["picks"]["RED"] + draft["picks"]["BLUE"])[0]
            await call(lobby, captain[team], "POST", "/action", {"hero": gone})
        status, view = await call(lobby, captain[team], "POST", "/action", {"hero": hero})
        assert status == 200, view
        draft = view["draft"]
        step_no += 1
        if step_no == 3:
            await call(lobby, "p1", "GET", "")
    assert draft["status"] == "CLAIMING", draft["status"]
    # Quem pega qual herói: o k-ésimo jogador do time, o k-ésimo escolhido.
    mine = {}
    for team in ("RED", "BLUE"):
        team_players = [p["id"] for p in players if p["team"] == team]
        for pid, hero in zip(team_players, draft["picks"][team]):
            mine[pid] = hero
    first_pid = pids[0]
    foreign = next(h for pid, h in mine.items() if pid != first_pid and h not in draft["picks"][next(p["team"] for p in players if p["id"] == first_pid)])
    await call(lobby, "spec", "POST", "/claim", {"hero": mine[first_pid]})
    await call(lobby, "none", "POST", "/claim", {"hero": mine[first_pid]})
    await call(lobby, first_pid, "POST", "/claim", {"hero": foreign})
    await call(lobby, first_pid, "POST", "/claim", {"hero": "Nobody"})
    await call(lobby, first_pid, "POST", "/claim", {"hero": 5})
    await call(lobby, first_pid, "POST", "/action", {"hero": mine[first_pid]})
    await call(lobby, first_pid, "POST", "/start")
    for k, pid in enumerate(pids):
        if k == 1:
            # Um herói que já é de outro jogador do mesmo time.
            same_team = [q for q in pids if q != pid and next(p["team"] for p in players if p["id"] == q) == next(p["team"] for p in players if p["id"] == pid)]
            if same_team and mine[same_team[0]] != mine[pid]:
                await call(lobby, pid, "POST", "/claim", {"hero": mine[same_team[0]]})
        status, view = await call(lobby, pid, "POST", "/claim", {"hero": mine[pid]})
        assert status == 200, view
        if k == 0:
            await call(lobby, pid, "POST", "/claim", {"hero": mine[pid]})  # de novo
            await call(lobby, "spec", "GET", "")
    draft = view["draft"]
    assert draft["status"] == "COMPLETE", draft["status"]
    learn(view["game_id"], f"G{lobby.n}")
    learn(view["game_token"], f"G{lobby.n}:{pids[-1]}")
    # O que cada um vê com a partida criada.
    game_tokens = {}
    for pid in pids:
        status, v = await call(lobby, pid, "GET", "")
        learn(v["game_token"], f"G{lobby.n}:{pid}")
        game_tokens[pid] = v["game_token"]
    status, v = await call(lobby, "spec", "GET", "")
    learn(v["game_token"], f"G{lobby.n}:spec")
    if first:
        # A partida criada pelo último `claim`: a primeira mensagem de um jogador e do espectador.
        await open_ws(f"{label}-jogo-p1", f"/games/{v['game_id']}/ws", game_tokens["p1"])
        await open_ws(f"{label}-jogo-spec", f"/games/{v['game_id']}/ws", v["game_token"])
        for name in (f"{label}-jogo-p1", f"{label}-jogo-spec"):
            await close_ws(name)
    # Depois de completo: nada mais aceita mudança.
    await join(lobby, "Tarde")
    for who, sub, body in (
        ("p1", "/team", {"team": "BLUE"}),
        ("p1", "/start", None),
        ("p1", "/action", {"hero": mine["p1"]}),
        ("p1", "/claim", {"hero": mine["p1"]}),
        ("p1", "/randomize-teams", None),
        ("p1", "/captain", {"player_id": "p1"}),
    ):
        await call(lobby, who, "POST", sub, body)
    await call(lobby, "p1", "PATCH", "/settings", {"game_type": "QUICK"})
    for name in [n for n in conns if n.startswith(f"{label}-")]:
        await close_ws(name)


async def section_ws():
    SECTION[0] = "ws"
    lobby = await create({"host_name": "Ana", "draft_mode": "simple_draft"})
    lobby.other = await create({"host_name": "Zeca"})
    await join(lobby, "Bia")
    await join(lobby, "Cris")
    # Os handshakes que o Python recusa com HTTP 403 e o Rust fecha com 4001/4003 (decisão 3).
    await draft_ws("dif-sem-token", lobby, "empty", query=False)
    await draft_ws("dif-token-vazio", lobby, "empty")
    await draft_ws("dif-token-ruim", lobby, "bad")
    await draft_ws("dif-token-de-outro", lobby, "other")
    # Os certos.
    await draft_ws("ws-host", lobby, "p1")
    await draft_ws("ws-p2", lobby, "p2")
    await draft_ws("ws-spec", lobby, "spec")
    await draft_ws("ws-spec2", lobby, "spec")
    for text in (
        '{"type": "GET_VIEW"}',
        '{"type":"GET_VIEW","extra":1}',
        "nope",
        "",
        "{",
        '{"type": "OTHER"}',
        '{"type": 5}',
        '{"type": ["GET_VIEW"]}',
        '{"type": null}',
        "{}",
        '{"type": "get_view"}',
        '{"type": "CLAIM", "hero": "Arien"}',
    ):
        await send("ws-host", text)
    await send("ws-spec", '{"type": "GET_VIEW"}')
    # Entradas que o Rust trata diferente de propósito: o Python as deixa estourar no servidor
    # (`data.get` num valor que não é objeto) ou lê o `NaN` que o JSON não tem; cada uma na sua conexão.
    for name, text in (
        ("dif-json-lista", "[]"),
        ("dif-json-null", "null"),
        ("dif-json-texto", '"GET_VIEW"'),
        ("dif-json-numero", "7"),
        ("dif-nan", '{"type": "GET_VIEW", "x": NaN}'),
    ):
        await draft_ws(name, lobby, "spec")
        await send(name, text)
        await close_ws(name)
    # Mudanças pelo REST chegam a todos, cada um do seu ponto de vista.
    await call(lobby, "p1", "POST", "/team", {"team": "RED"})
    await call(lobby, "p2", "POST", "/team", {"team": "BLUE"})
    await call(lobby, "p1", "PATCH", "/settings", {"game_type": "QUICK"})
    # Um socket novo do mesmo token de jogador: o Python deixa o velho aberto e mudo; o Rust o
    # fecha (4002), como na partida.
    await draft_ws("dif-velho", lobby, "p3")
    await draft_ws("dif-mesmo-token", lobby, "p3")
    await call(lobby, "p3", "POST", "/team", {"team": "RED"})
    await call(lobby, "p3", "POST", "/leave-team")
    await call(lobby, "p3", "POST", "/team", {"team": "BLUE"})
    await call(lobby, "p3", "POST", "/leave-team")
    await call(lobby, "p1", "POST", "/start")
    status, view = await call(lobby, "p1", "GET", "")
    draft = view["draft"]
    step = draft["sequence"][0]
    captain = next(p["id"] for p in draft["players"] if p["team"] == step["team"] and p["is_captain"])
    await call(lobby, captain, "POST", "/action", {"hero": draft["hero_pool"][0]})
    for name in list(conns):
        await close_ws(name)
    # Fechou: o rascunho continua, e uma conexão nova recebe o estado de agora.
    await draft_ws("ws-depois", lobby, "p1")
    await close_ws("ws-depois")


async def main():
    await section_criar()
    await section_saguao()
    # Os modos, com tamanhos e jeitos diferentes de formar os times.
    await play("sbp-2x2", "sequential_ban_pick", 2, 2, game_type="LONG", cheats=True, tc=TIME_CONTROL, first=True)
    await play("sbp-1x1", "sequential_ban_pick", 1, 1, game_type="QUICK")
    await play("sbp-3x2", "sequential_ban_pick", 3, 2, sort_teams=True)
    await play("simple-3x2", "simple_draft", 3, 2, game_type="QUICK", sort_teams=True)
    await play("simple-3x3", "simple_draft", 3, 3, stars=2)
    await play("simple-1x1", "simple_draft", 1, 1)
    await play("caos-2x2", "chaos", 2, 2)
    await play("caos-3x3", "chaos", 3, 3, sort_teams=True, game_type="QUICK")
    await section_ws()


def scrub(text):
    for value in sorted(LABELS, key=len, reverse=True):
        text = text.replace(value, LABELS[value])
    return re.sub(r'"created_at": ?[0-9.eE+-]+', '"created_at": "TS"', text)


asyncio.run(main())
with open(OUT, "w") as out:
    for entry in LOG:
        out.write(scrub(json.dumps(entry, ensure_ascii=False)) + "\n")
print(f"{len(LOG)} quadros em {OUT}")
