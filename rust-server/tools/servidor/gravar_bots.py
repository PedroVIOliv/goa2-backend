"""Sonda dos bots (F13): grava, num servidor do jogo, uma partida com bots e a tabela do `bots` na criação.

Serve para o servidor Python de referência (`subir_python.py`) e para o servidor Rust, com a mesma
semente (o `game_id` e a semente dos bots saem do `game_id`): as duas gravações têm de ser iguais, e
os dois logs de decisões também (`cruzar_log.py --iguais`). O que só o Rust faz diferente é a lista
de diferenças conhecidas de `comparar_bots.py` (seção 7 de `docs/pesquisa/servidor-rust.md`).

Uso (o Python da referência tem o `websockets`):
  $REF/.venv/bin/python tools/servidor/gravar_bots.py <porta> <saida.jsonl> [decisoes]
      [--cenario 1x1|2x2|bots] [--silencio S] [--varia] [--rollback-a-cada N] [--sem-tabela]
      [--bot random|heuristic|ismcts] [--iteracoes N] [--prazo S] [--tempo S]
      [--vermelho A,B] [--azul C,D]

`--bot` é o tipo de todo herói de bot (padrão `random`); com `ismcts`, `--iteracoes` e `--prazo`
(`decision_timeout_seconds`, no máximo 15) vão no `search`. `--vermelho` e `--azul` trocam os heróis
do cenário (o humano é sempre o primeiro vermelho; no `bots` ninguém é humano). `--tempo S`: quanto
a partida só de bots pode durar (padrão 60 s ou o número de decisões): o Python com `ismcts` gasta
segundos por decisão, e a partida é cortada aí; os dois logs se comparam até onde o menor chega
(`cruzar_log.py --iguais --prefixo`).

Cenários (a partida criada é sempre a **primeira** do servidor: a semente fixa só vale para ela):
- `1x1` (padrão): o humano é a Arien (vermelho) e o bot aleatório é o Brogan. O humano responde só o
  que é dele; as jogadas do bot chegam como `STATE_UPDATE` (nunca `ACTION_RESULT`). Com o humano na
  mesa o bot espera 0,5 s entre uma jogada e a seguinte: use `--silencio 0.7` ou mais.
- `2x2`: o humano é a Arien e os outros três (Rowenna, Brogan, Misa) são bots: pedidos de time com
  um companheiro humano e um bot (o humano tem a vez), um bot por herói, cada um com o seu gerador.
- `bots`: só bots (a Arien e o Brogan) e um espectador, até alguém ganhar: nenhuma pausa. O Rust joga
  mais depressa do que o espectador conecta (perde as primeiras jogadas), então só o vencedor e o
  log (`cruzar_log.py --iguais`) valem; a sessão quadro a quadro não se compara (`SEM_SESSAO=1`).

`--varia` e `--rollback-a-cada N` são os de `gravar_sessao.py` (a partida passa por ataque, defesa,
upgrade e pelo desfazer: o desfazer congela depois da resposta automática de um bot na resolução).
`--sem-tabela`: não imprime a tabela de criação (que cria partidas a mais, até com bot `ismcts` no
Python, que gasta CPU).

A tabela de criação (REST) vem depois da partida: cada caso é `POST /games` com um `bots` e sai numa
linha `nome status corpo`. Os casos válidos de `heuristic` e `ismcts` criam a partida nos dois (201);
o que o Rust ainda não joga (`artifact`, `leaf_mode: "immediate"`) sai 400 no Rust.
"""

import argparse
import asyncio
import json
import time
import urllib.error
import urllib.request

from websockets.asyncio.client import connect
from websockets.exceptions import ConnectionClosed

_args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
_args.add_argument("port", type=int)
_args.add_argument("saida")
_args.add_argument("decisoes", type=int, nargs="?", default=60)
_args.add_argument("--cenario", choices=["1x1", "2x2", "bots"], default="1x1")
_args.add_argument("--silencio", type=float, default=0.15, metavar="S")
_args.add_argument("--varia", action="store_true")
_args.add_argument("--rollback-a-cada", type=int, default=0, metavar="N")
_args.add_argument("--sem-tabela", action="store_true")
_args.add_argument("--bot", choices=["random", "heuristic", "ismcts"], default="random")
_args.add_argument("--iteracoes", type=int, default=0, metavar="N")
_args.add_argument("--prazo", type=float, default=None, metavar="S")
_args.add_argument("--tempo", type=float, default=None, metavar="S")
_args.add_argument("--vermelho", default=None, metavar="A,B")
_args.add_argument("--azul", default=None, metavar="C,D")
_opts = _args.parse_args()
PORT = _opts.port
OUT = _opts.saida
MAX_DECISIONS = _opts.decisoes
SCENARIO = _opts.cenario
QUIET = _opts.silencio
VARIA = _opts.varia
ROLLBACK_EVERY = _opts.rollback_a_cada
BASE = f"http://127.0.0.1:{PORT}"
WS = f"ws://127.0.0.1:{PORT}"

def bot_spec():
    spec = {"kind": _opts.bot}
    search = {}
    if _opts.iteracoes:
        search["iterations"] = _opts.iteracoes
    if _opts.prazo is not None:
        search["decision_timeout_seconds"] = _opts.prazo
    if search:
        spec["search"] = search
    return spec


RANDOM = bot_spec()
SCENARIOS = {
    "1x1": {
        "red": ["Arien"],
        "blue": ["Brogan"],
        "bots": {"hero_brogan": RANDOM},
        "human": "hero_arien",
    },
    "2x2": {
        "red": ["Arien", "Rowenna"],
        "blue": ["Brogan", "Misa"],
        "bots": {"hero_rowenna": RANDOM, "hero_brogan": RANDOM, "hero_misa": RANDOM},
        "human": "hero_arien",
    },
    "bots": {
        "red": ["Arien"],
        "blue": ["Brogan"],
        "bots": {"hero_arien": RANDOM, "hero_brogan": RANDOM},
        "human": None,
    },
}


def scenario():
    """O cenário escolhido, com os heróis trocados por `--vermelho` e `--azul`: o humano é o primeiro
    vermelho e todo outro herói é bot (no `bots`, todos)."""
    plan = dict(SCENARIOS[SCENARIO])
    if _opts.vermelho or _opts.azul:
        plan["red"] = _opts.vermelho.split(",") if _opts.vermelho else plan["red"]
        plan["blue"] = _opts.azul.split(",") if _opts.azul else plan["blue"]
        ids = [f"hero_{name.lower()}" for name in plan["red"] + plan["blue"]]
        plan["human"] = None if SCENARIO == "bots" else ids[0]
        plan["bots"] = {i: RANDOM for i in ids if i != plan["human"]}
    return plan


def http(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with urllib.request.urlopen(req) as res:
            return res.status, res.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def pick(req, hero_id, i=0):
    """A opção `i` do pedido (módulo o número de opções: 0 é a primeira, -1 a última)."""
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


# ---- A tabela do `bots` na criação --------------------------------------------------------------

BASE_BODY = {"map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"], "game_type": "QUICK"}
ISMCTS_OK_KEY = "hero_brogan"


def bot(**spec):
    return {"bots": {"hero_brogan": spec}}


def search(**kw):
    return bot(kind="ismcts", search=kw)


# `dict` de `search` com a validação do Pydantic em cada campo: os que passam e os que não.
INT_CASES = [
    {"iterations": 10}, {"iterations": "10"}, {"iterations": " 10 "}, {"iterations": "+10"}, {"iterations": "1_0"},
    {"iterations": "10.0"}, {"iterations": "1e1"}, {"iterations": "abc"}, {"iterations": ""},
    {"iterations": True}, {"iterations": False}, {"iterations": []}, {"iterations": {}}, {"iterations": -1},
    {"iterations": 0}, {"iterations": 1000}, {"iterations": 1e30}, {"iterations": 10**32},
    {"iterations": -(10**32)}, {"iterations": 1.0}, {"iterations": "99999999999999999999999"},
    {"iterations": 10.0}, {"iterations": 10.5}, {"iterations": None}, {"iterations": 1001},
    {"decision_timeout_seconds": 5}, {"decision_timeout_seconds": "5.5"}, {"decision_timeout_seconds": "nan"},
    {"decision_timeout_seconds": "inf"}, {"decision_timeout_seconds": " 5 "}, {"decision_timeout_seconds": ""},
    {"decision_timeout_seconds": "1e1"}, {"decision_timeout_seconds": "abc"}, {"decision_timeout_seconds": []},
    {"decision_timeout_seconds": 15}, {"decision_timeout_seconds": 15.5}, {"decision_timeout_seconds": 0.05},
    {"decision_timeout_seconds": 0}, {"decision_timeout_seconds": -1}, {"decision_timeout_seconds": 0.01},
    {"decision_timeout_seconds": "5"}, {"decision_timeout_seconds": None}, {"decision_timeout_seconds": True},
    {"horizon": 3}, {"horizon": "3"}, {"horizon": 3.0}, {"horizon": 3.5}, {"horizon": None}, {"horizon": -1},
    {"horizon": 11},
    {"policy_source": "x"}, {"policy_source": "learned"}, {"policy_source": None}, {"policy_source": 5},
    {"leaf_mode": "x"}, {"leaf_mode": ["a"]}, {"leaf_mode": "immediate"}, {"leaf_mode": "bounded_continuation"},
    {"value_source": "x", "policy_source": "y", "leaf_mode": "z", "horizon": 99, "iterations": 0},
    {"zzz": 1, "aaa": 2, "iterations": 0},
    {"foo": 1},
]
DIGEST = "a" * 64
ARTIFACT_CASES = [
    {"policy_source": "learned", "artifact": {"reference": "a/b", "digest": DIGEST}},
    {"value_source": "learned", "artifact": {"reference": "a/b", "digest": DIGEST}},
    *[
        {"policy_source": "learned", "artifact": {"reference": ref, "digest": DIGEST}}
        for ref in ["../b", "", " a", "/a", "a\\b", "c:/b", "a//b", "a/./b", "a/b/", "a\u0001b", 5]
    ],
    {"policy_source": "learned", "artifact": {"reference": "a", "digest": 5}},
    {"policy_source": "learned", "artifact": {"reference": "a", "digest": DIGEST.upper()}},
    {"policy_source": "learned", "artifact": {"reference": "a", "digest": DIGEST + "\n"}},
    {"policy_source": "learned", "artifact": {"reference": "a", "digest": DIGEST, "x": 1}},
    {"policy_source": "learned", "artifact": None},
    {"artifact": {"reference": "a", "digest": "x"}}, {"artifact": {}}, {"artifact": 5},
    {"artifact": {"reference": "a", "digest": DIGEST}},
]
SPEC_CASES = [
    {"kind": "ismcts", "search": {"iterations": 10}, "extra": 1},
    {"kind": "ismcts", "search": []}, {"kind": "ismcts", "search": "x"}, {"kind": "ismcts", "search": False},
    {"kind": "ismcts", "search": 0},
    {"kind": "random", "search": {"iterations": "x"}}, {"kind": "random", "search": []},
    {"kind": "random", "search": False}, {"kind": "random", "search": 0}, {"kind": "random", "search": {}},
    {"kind": "random", "search": None}, {"kind": "random", "search": 5}, {"kind": "random", "x": 1},
    {"kind": "random", "search": {"iterations": 0}},
    {"kind": "foo", "search": False}, {"kind": "foo", "search": None}, {"kind": "foo", "search": {}},
    {"kind": "foo", "search": 5}, {"kind": "foo"}, {"kind": 3}, {"kind": None},
    {"search": {}}, {"search": 5}, {"kind": ["random"]}, {"kind": "Random"}, {"kind": " random"},
    {"kind": "random"}, {"kind": "heuristic"}, {"kind": "ismcts"}, {"kind": "ismcts", "search": {}},
    {},
]
TABLE = [
    ("sem bots", {}),
    ("bots null", {"bots": None}),
    ("bots vazio", {"bots": {}}),
    ("bots int", {"bots": 5}),
    ("bots lista", {"bots": []}),
    ("bots texto", {"bots": "x"}),
    ("valor int", {"bots": {"hero_arien": 5}}),
    ("valor null", {"bots": {"hero_arien": None}}),
    ("valor lista", {"bots": {"hero_arien": []}}),
    ("herói fora", {"bots": {"hero_zzz": {"kind": "random"}}}),
    ("herói fora 2", {"bots": {"hero_zzz": {"kind": "random"}, "hero_aaa": {"kind": "random"}}}),
    ("herói fora + heuristic", {"bots": {"hero_zzz": {"kind": "heuristic"}}}),
    ("herói fora + ismcts", {"bots": {"hero_brogan": {"kind": "ismcts"}, "hero_zzz": {"kind": "random"}}}),
    ("nome em vez de id", {"bots": {"Brogan": {"kind": "random"}}}),
    ("dois bots", {"bots": {"hero_arien": {"kind": "random"}, "hero_brogan": {"kind": "random"}}}),
    ("mapa ruim + bots", {"map_name": "nope", "bots": {"hero_zzz": {"kind": "random"}}}),
    ("tipo ruim + bots", {"game_type": "X", "bots": {"hero_zzz": {"kind": "random"}}}),
    ("herói ruim + bots", {"red_heroes": ["Nope"], "bots": {"hero_zzz": {"kind": "random"}}}),
    ("422 de outro campo + bots", {"red_heroes": 5, "bots": {"hero_zzz": {"kind": "foo"}}}),
    ("422 de dois campos + bots", {"map_name": 3, "bots": {"hero_brogan": {"kind": "foo"}}}),
]
for index, case in enumerate(SPEC_CASES):
    TABLE.append((f"spec {index}", {"bots": {"hero_brogan": case}}))
for index, case in enumerate(INT_CASES):
    TABLE.append((f"search {index}", search(**case)))
for index, case in enumerate(ARTIFACT_CASES):
    TABLE.append((f"artifact {index}", search(**case)))


def creation_table():
    print("== REST: bots na criação ==")
    for name, extra in TABLE:
        status, text = http("POST", "/games", {**BASE_BODY, **extra})
        if status == 201:
            created = json.loads(text)
            text = "ok " + ",".join(created) + f" jogadores={len(created['player_tokens'])}"
        print(f"{name} | {json.dumps(extra, ensure_ascii=False, separators=(',', ':'))} | {status} {text[:1500]}")


# ---- A partida --------------------------------------------------------------------------------


async def main():
    plan = scenario()
    status, text = http(
        "POST",
        "/games",
        {
            "map_name": "forgotten_island",
            "red_heroes": plan["red"],
            "blue_heroes": plan["blue"],
            "game_type": "LONG",
            "time_control": None,
            "player_names": {},
            "bots": plan["bots"],
        },
    )
    print("POST /games ->", status, "chaves", sorted(json.loads(text)) if status == 201 else text)
    if status != 201:
        raise SystemExit(1)
    created = json.loads(text)
    game_id = created["game_id"]
    print("game_id:", game_id)
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    spectator = created["spectator_token"]
    human = plan["human"]

    frames = []
    latest = {}
    last_rx = [time.monotonic()]

    async def reader(name, ws):
        try:
            async for raw in ws:
                msg = json.loads(raw)
                frames.append({"t": time.time(), "dir": "recv", "conn": name, "bytes": len(raw), "msg": msg})
                last_rx[0] = time.monotonic()
                if msg.get("type") == "STATE_UPDATE":
                    latest[name] = msg
        except ConnectionClosed as e:
            frames.append({"t": time.time(), "dir": "close", "conn": name, "code": e.rcvd.code if e.rcvd else None,
                           "reason": e.rcvd.reason if e.rcvd else None})

    async def quiet():
        while time.monotonic() - last_rx[0] < QUIET:
            await asyncio.sleep(0.02)

    conns = {}
    tasks = []
    names = ([human] if human else []) + ["spectator"]
    for name in names:
        token = spectator if name == "spectator" else tokens[name]
        ws = await connect(f"{WS}/games/{game_id}/ws?token={token}", max_size=None)
        conns[name] = ws
        print("conectado", name, "extensões:", [type(e).__name__ for e in ws.protocol.extensions])
        tasks.append(asyncio.create_task(reader(name, ws)))
    await asyncio.sleep(0.3)
    await quiet()

    decisions = 0
    n = 0
    rollbacks = 0
    next_rollback = ROLLBACK_EVERY
    other_choice = False
    refused_ids = set()
    if human is None:
        # Só bots: espera o fim (ou o teto de tempo) e conta o que o espectador viu.
        limit = time.monotonic() + (_opts.tempo if _opts.tempo else max(60, MAX_DECISIONS))
        while time.monotonic() < limit:
            await asyncio.sleep(0.5)
            st = latest.get("spectator")
            if st and (st.get("winner") or st["view"]["phase"] == "GAME_OVER"):
                break
        await quiet()
        decisions = sum(1 for f in frames if f["dir"] == "recv" and f["msg"].get("type") == "STATE_UPDATE")
    else:
        idle = 0
        while decisions < MAX_DECISIONS:
            st = latest.get(human)
            acted = False
            if st is not None and not st.get("winner"):
                req = st.get("input_request")
                view = st["view"]
                # O número do envio só anda quando algo é enviado: as voltas à toa do laço (esperar o
                # bot) variam de um servidor para o outro e não podem mexer nos `client_action_id`.
                cid = f"a{n + 1}"
                undo = refusal = False
                msg = None
                if req is not None and ROLLBACK_EVERY and decisions >= next_rollback and req.get("can_rollback"):
                    msg = {"type": "ROLLBACK", "client_action_id": cid}
                    undo = True
                    rollbacks += 1
                    next_rollback = decisions + ROLLBACK_EVERY
                    other_choice = True
                elif VARIA and req is not None and not req.get("can_rollback") and req["request_id"] not in refused_ids:
                    msg = {"type": "ROLLBACK", "client_action_id": cid}
                    undo = refusal = True
                    refused_ids.add(req["request_id"])
                elif req is not None:
                    i = -1 if other_choice else (decisions * 5 + 3 if VARIA else 0)
                    msg = {"type": "SUBMIT_INPUT", "request_id": req["request_id"],
                           "selection": pick(req, human, i), "client_action_id": cid}
                    other_choice = False
                elif view["phase"] == "PLANNING":
                    me = own_hero(view, human)
                    if me["current_turn_card"] is None and me["hand"]:
                        msg = {"type": "COMMIT_CARD", "card_id": me["hand"][0]["id"], "client_action_id": cid}
                if msg is not None:
                    n += 1
                    if not refusal:
                        latest.pop(human, None)
                    last_rx[0] = time.monotonic()
                    frames.append({"t": time.time(), "dir": "send", "conn": human, "msg": msg})
                    await conns[human].send(json.dumps(msg))
                    await quiet()
                    decisions += 0 if undo else 1
                    acted = True
            if acted:
                idle = 0
                continue
            # Nada a fazer agora: os bots podem ainda estar jogando (a pausa de 0,5 s entre jogadas).
            idle += 1
            if idle > 4 or (st is not None and st.get("winner")):
                break
            await asyncio.sleep(1.0)
            await quiet()
    # Numa partida só de bots o servidor Rust joga mais depressa do que o espectador conecta: quantos
    # quadros ele pega depende da corrida, então a contagem não é comparável (o log é).
    race = SCENARIO == "bots"
    print("decisões jogadas:", "(não conta: depende da corrida)" if race else decisions)
    print("desfazeres pedidos:", rollbacks)

    # Casos de borda, gravados na mesma sessão.
    if human:
        for msg in [{"type": "GET_VIEW"}, {"type": "ROLLBACK"}]:
            frames.append({"t": time.time(), "dir": "send", "conn": human, "msg": msg})
            await conns[human].send(json.dumps(msg))
            await asyncio.sleep(0.3)
    frames.append({"t": time.time(), "dir": "send", "conn": "spectator", "msg": {"type": "PASS_TURN"}})
    await conns["spectator"].send(json.dumps({"type": "PASS_TURN"}))
    await asyncio.sleep(0.3)
    await quiet()

    for ws in conns.values():
        await ws.close()
    for t in tasks:
        t.cancel()
    with open(OUT, "w") as f:
        for fr in frames:
            f.write(json.dumps(fr, separators=(",", ":"), ensure_ascii=False) + "\n")
    types = {}
    for fr in frames:
        if fr["dir"] == "recv":
            types[fr["msg"]["type"]] = types.get(fr["msg"]["type"], 0) + 1
    print("tipos recebidos:", {k: v for k, v in types.items() if k != "STATE_UPDATE"} if race else types)
    print("erros:", [fr["msg"] for fr in frames if fr["dir"] == "recv" and fr["msg"]["type"] == "ERROR"])
    last = latest.get("spectator") or {}
    print("vencedor:", last.get("winner"))

    if not _opts.sem_tabela:
        creation_table()


asyncio.run(main())
