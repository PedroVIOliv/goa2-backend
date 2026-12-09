"""Sonda das rotas REST das jogadas (`routes_games.py`) e grava cada pedido e resposta.

Serve para o servidor Python de referência (`subir_python.py`) e para o servidor Rust: o mesmo
roteiro nos dois, com a mesma semente (`GOA2_TEST_SEED`), tem de dar as mesmas respostas
(`docs/pesquisa/servidor-rust.md`, seção 7). Compare as duas saídas com `comparar_rest.py`.

Uso (só a biblioteca padrão):
  python3 tools/servidor/gravar_rest.py <porta> <saida.jsonl> [decisoes] [--relogio] [--tipo LONG|QUICK]

O roteiro tem três partes, todas só por REST:
1. **A entrada**: token ausente, inválido e de outra partida, JSON torto, campos do tipo errado, o
   espectador em cada rota, partida que não existe, método que a rota não tem.
2. **As recusas de regra**: carta que não está na mão, repetir, desfazer sem carta, passar com a
   mão cheia, "terminei" sem carta, avançar no planejamento, desfazer a resolução sem ator,
   resposta com `request_id` velho ou de quem não é a vez, trapaça de ouro fora de hora, sem
   permissão, com herói que não existe e com quantia ruim.
3. **A partida**: Arien e Brogan jogando até `decisoes` jogadas (padrão 150), a opção de cada pedido
   variando com o número da jogada, um `ROLLBACK` quando o pedido oferece, `advance` e as recusas
   acima repetidas em momentos diferentes (planejamento, resolução, ataque, defesa).

Na parte 3, nas jogadas 6, 18 e 34, o primeiro pedido em aberto recebe os `request_id` tortos de `selecoes_tortas.py`
(`POST /input` sem, nulo, número, lista, objeto, vazio e de 28 KB): os dois recusam e a visão depois fica igual. No fim
do roteiro (varredura final) o pedido que sobrou em aberto recebe as respostas tortas inteiras (`torta_final`: tipos
errados, texto no lugar de número, índices enormes, `selection` ausente, `client_action_id` torto): o Python as
aceita e pergunta de novo (200, `request_id` novo), o Rust as recusa (400 `Invalid selection`, estado igual); fica
no fim porque os ids sorteados de depois não batem. O `comparar_rest.py` tem as duas diferenças na tabela `ALLOWED`.

`--relogio`: a partida nasce com `time_control` (prazos longos: nada vence durante a sonda) e a
sonda confere o `ready` (o que só vale com relógio), jogar antes de todos estarem prontos, o relógio
andando depois, e o fim da partida (o relógio para). A partida `LONG` não acaba em poucas centenas de
jogadas; para ver o fim use `--tipo QUICK` e um teto alto (a sonda para no `winner`).

Cada linha do arquivo é `{"n", "rotulo", "metodo", "caminho", "status", "corpo"}`. Os ids sorteados
(`request_id`, 32 hexadecimais) viram `<id1>`, `<id2>`... na ordem em que aparecem **na própria
saída**, e o id da partida vira `<partida>`: os dois servidores sorteiam ids diferentes, mas o padrão
tem de bater.
"""

import argparse
import json
import re
import sys
import time
import urllib.error
import urllib.request

from selecoes_tortas import QUEBRA_O_PYTHON, corpos, pode_andar, selecoes

_args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
_args.add_argument("port", type=int)
_args.add_argument("saida")
_args.add_argument("decisoes", type=int, nargs="?", default=150)
_args.add_argument("--relogio", action="store_true")
_args.add_argument("--tipo", choices=["LONG", "QUICK"], default="LONG")
_opts = _args.parse_args()
PORT = _opts.port
MAX_DECISIONS = _opts.decisoes
RELOGIO = _opts.relogio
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
    "game_type": _opts.tipo,
    "time_control": TIME_CONTROL if RELOGIO else None,
    "player_names": {},
}
ID_RE = re.compile(r"\b[0-9a-f]{32}\b")
LONG_ID_RE = re.compile(r"[0-9a-f]{64,}")

out = open(_opts.saida, "w")
seen_ids = {}
counter = 0
GAME = ""


def anon(text):
    """O texto com o id da partida e os ids sorteados trocados por marcas na ordem de aparição."""
    text = text.replace(GAME, "<partida>") if GAME else text

    def swap(m):
        return seen_ids.setdefault(m.group(0), f"<id{len(seen_ids) + 1}>")

    # O `request_id` repetido 900 vezes (`request-id-comprido`) volta inteiro no erro: uma marca só.
    return ID_RE.sub(swap, LONG_ID_RE.sub("<id-longo>", text))


def http(method, path, body=None, token=None, raw=None):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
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


def call(label, method, path, token=None, body=None, raw=None):
    """Um pedido: grava a resposta (com ids anônimos) e devolve `(status, corpo lido)`."""
    global counter
    status, text = http(method, path, body, token, raw)
    counter += 1
    try:
        parsed = json.loads(text)
    except ValueError:
        parsed = {"_texto": text}
    shown = parsed
    if method == "POST" and path == "/games" and status == 201:
        # Os ids e os tokens da criação são sorteados (ou saem da semente, no Rust): só a forma conta.
        shown = {
            "game_id": "<partida>",
            "player_tokens": [{**p, "token": "<token>"} for p in parsed["player_tokens"]],
            "spectator_token": "<token>",
        }
    line = {
        "n": counter,
        "rotulo": label,
        "metodo": method,
        "caminho": path.replace(GAME, "{id}") if GAME else path,
        "status": status,
        "corpo": json.loads(anon(json.dumps(shown, ensure_ascii=False))),
    }
    out.write(json.dumps(line, ensure_ascii=False) + "\n")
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


def torta_final(g, tokens):
    """O que a sonda faz por último: respostas tortas ao pedido que sobrou em aberto (varredura final).

    O Python aceita a `selection` que o motor não lê e pergunta de novo, com `request_id` novo (200); o Rust a
    recusa (400 `Invalid selection`) e deixa o estado. Por isso é o fim do roteiro (os ids sorteados de depois
    não batem), e cada caso lê o pedido de novo (`GET`) para mandar o `request_id` de agora.
    """
    request, token = None, None
    for who, tok in tokens:
        status, body = call(f"torta, vê {who}", "GET", g, token=tok)
        if status == 200 and body.get("input_request"):
            request, token = body["input_request"], tok
            break
    if not request:
        return
    rid = request["request_id"]
    sel = [(label, (lambda r, v=value: {"request_id": r, "selection": v}))
           for label, value in selecoes(request) if label not in QUEBRA_O_PYTHON]
    sel += [(f"corpo {label}", (lambda r, l=label: {k: v for k, v in dict(corpos(request, r))[l].items() if k != "type"}))
            for label in ("sem-selection", "client-action-id-numero", "client-action-id-lista",
                          "client-action-id-comprido")]
    sel.sort(key=lambda c: pode_andar(c[0]))
    for label, build in sel:
        call(f"torta {request['type']} {label}", "POST", g + "/input", token=token, body=build(rid))
        status, body = call(f"torta vê depois de {label}", "GET", g, token=token)
        rid = (body.get("input_request") or {}).get("request_id") or rid


def main():
    global GAME
    # 1. A entrada que não depende de partida.
    status, created = call("cria", "POST", "/games", body=NEW)
    GAME = created["game_id"]
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    spectator = created["spectator_token"]
    a, b = "hero_arien", "hero_brogan"
    ta, tb = tokens[a], tokens[b]
    g = f"/games/{GAME}"

    _, other = call("outra partida", "POST", "/games", body={**NEW, "time_control": None})
    other_token = other["player_tokens"][0]["token"]
    other_id = other["game_id"]

    routes = [
        ("GET", "", None),
        ("POST", "/ready", {"ready": True}),
        ("POST", "/cards", {"card_id": "x"}),
        ("POST", "/uncommit", None),
        ("POST", "/pass", None),
        ("POST", "/planning-done", None),
        ("POST", "/input", {"request_id": "x", "selection": 1}),
        ("POST", "/advance", None),
        ("POST", "/rollback", None),
        ("POST", "/cheats/gold", {"hero_id": a, "amount": 1}),
    ]
    for method, suffix, body in routes:
        name = suffix or "/"
        call(f"sem token {name}", method, g + suffix, body=body)
        call(f"token ruim {name}", method, g + suffix, token="nada", body=body)
        call(f"token de outra partida {name}", method, g + suffix, token=other_token, body=body)
        call(f"espectador {name}", method, g + suffix, token=spectator, body=body)
        call(f"partida que não existe {name}", method, "/games/naoexiste" + suffix, token=ta, body=body)
    call("método errado", "PUT", g, token=ta)
    call("método errado /cards", "GET", g + "/cards", token=ta)
    call("POST na partida", "POST", g, token=ta)

    # 2. Corpo torto (422), antes da regra.
    for label, suffix, raw in [
        ("json torto", "/cards", b"{nao e json"),
        ("corpo vazio", "/cards", b""),
        ("null", "/cards", b"null"),
        ("lista", "/cards", b"[1]"),
        ("texto", "/cards", b'"x"'),
        ("card_id número", "/cards", b'{"card_id": 7}'),
        ("card_id ausente", "/cards", b"{}"),
        ("request_id vazio", "/input", b'{"request_id": "", "selection": 1}'),
        ("request_id número", "/input", b'{"request_id": 3}'),
        ("input sem nada", "/input", b"{}"),
        ("ready texto", "/ready", b'{"ready": "talvez"}'),
        ("ready número 2", "/ready", b'{"ready": 2}'),
        ("ready ausente", "/ready", b"{}"),
        ("gold sem campos", "/cheats/gold", b"{}"),
        ("gold amount texto", "/cheats/gold", b'{"hero_id": "hero_arien", "amount": "muito"}'),
        ("gold amount fração", "/cheats/gold", b'{"hero_id": "hero_arien", "amount": 1.5}'),
        ("gold hero_id número", "/cheats/gold", b'{"hero_id": 3, "amount": 1}'),
        # Varredura final: JSON fundo e corpo grande (o Rust tem teto de recursão e de tamanho; ver `comparar_rest.py`).
        ("json aninhado aberto", "/input", b"[" * 60000),
        ("json aninhado 100", "/input", b'{"request_id": "x", "selection": ' + b"[" * 100 + b"]" * 100 + b"}"),
        ("json aninhado 150", "/input", b'{"request_id": "x", "selection": ' + b"[" * 150 + b"]" * 150 + b"}"),
        ("corpo de 100 KB", "/input", b'{"request_id": "x", "selection": "' + b"y" * 100_000 + b'"}'),
        ("corpo de 3 MB", "/input", b'{"request_id": "x", "selection": "' + b"y" * 3_000_000 + b'"}'),
    ]:
        call(label, "POST", g + suffix, token=ta, raw=raw)
    call("json torto sem token", "POST", g + "/cards", raw=b"{nao e json")

    # 3. Ver a mesa.
    for who, token in [("a", ta), ("b", tb), ("espectador", spectator)]:
        call(f"vê {who}", "GET", g, token=token)

    # 4. Recusas do planejamento, e o ouro de trapaça.
    call("ready sem relógio" if not RELOGIO else "ready", "POST", g + "/ready", token=ta, body={"ready": True})
    if RELOGIO:
        call("ready de b", "POST", g + "/ready", token=tb, body={"ready": True})
        call("ready desmarca", "POST", g + "/ready", token=ta, body={"ready": False})
        call("ready marca de novo", "POST", g + "/ready", token=ta, body={"ready": True})
        call("vê com relógio", "GET", g, token=ta)
    call("carta que não é minha", "POST", g + "/cards", token=ta, body={"card_id": "nao_existe"})
    call("desfazer sem carta", "POST", g + "/uncommit", token=ta)
    call("terminei sem carta", "POST", g + "/planning-done", token=ta)
    call("avançar no planejamento", "POST", g + "/advance", token=ta)
    call("desfazer sem ator", "POST", g + "/rollback", token=ta)
    call("input no planejamento", "POST", g + "/input", token=ta, body={"request_id": "x", "selection": 1})
    call("ouro herói que não existe", "POST", g + "/cheats/gold", token=ta, body={"hero_id": "ninguem", "amount": 5})
    call("ouro zero", "POST", g + "/cheats/gold", token=ta, body={"hero_id": a, "amount": 0})
    call("ouro negativo", "POST", g + "/cheats/gold", token=ta, body={"hero_id": a, "amount": -3})
    call("ouro amount texto numérico", "POST", g + "/cheats/gold", token=ta, body={"hero_id": a, "amount": "4"})
    call("ouro de b para a", "POST", g + "/cheats/gold", token=tb, body={"hero_id": a, "amount": 2})
    _, view = call("vê a depois do ouro", "GET", g, token=ta)
    hand = own_hero(view["view"], a)["hand"]
    call("passar com a mão cheia", "POST", g + "/pass", token=ta)
    card = hand[0]["id"]
    call("jogar carta", "POST", g + "/cards", token=ta, body={"card_id": card})
    call("jogar outra vez", "POST", g + "/cards", token=ta, body={"card_id": hand[1]["id"]})
    call("a vê a carta", "GET", g, token=ta)
    call("b vê a carta de a", "GET", g, token=tb)
    call("espectador vê", "GET", g, token=spectator)
    call("passar depois de jogar", "POST", g + "/pass", token=ta)
    call("desfazer", "POST", g + "/uncommit", token=ta)
    call("desfazer outra vez", "POST", g + "/uncommit", token=ta)
    call("terminei depois de desfazer", "POST", g + "/planning-done", token=ta)
    call("jogar de novo", "POST", g + "/cards", token=ta, body={"card_id": hand[2]["id"]})
    call("terminei com carta", "POST", g + "/planning-done", token=ta)

    # 5. A partida: cada jogador responde pelo REST; recusas e desvios espalhados.
    heroes = [(a, ta), (b, tb)]
    decisions = 0
    probes_done = set()
    i = 0
    while decisions < MAX_DECISIONS:
        i += 1
        moved = False
        for hero, token in heroes:
            status, body = call(f"vê {hero[5:]} ({i})", "GET", g, token=token)
            if body.get("winner"):
                break
            request = body.get("input_request")
            phase = body["view"]["phase"]
            mine = own_hero(body["view"], hero)
            if request:
                # Desvios pontuais antes de responder.
                if request.get("can_rollback") and "rollback" not in probes_done and i > 3:
                    probes_done.add("rollback")
                    other_hero = b if hero == a else a
                    other_token_ = tb if hero == a else ta
                    call(f"rollback de quem não responde ({i})", "POST", g + "/rollback", token=other_token_)
                    call(f"input de quem não é a vez ({i})", "POST", g + "/input", token=other_token_,
                         body={"request_id": request["request_id"], "selection": 1})
                    call(f"input com request_id velho ({i})", "POST", g + "/input", token=token,
                         body={"request_id": "ab" * 16, "selection": pick(request, hero, i)})
                    call(f"ouro na resolução ({i})", "POST", g + "/cheats/gold", token=token,
                         body={"hero_id": hero, "amount": 1})
                    call(f"planejar na resolução ({i})", "POST", g + "/cards", token=token,
                         body={"card_id": hand[0]["id"]})
                    call(f"desfazer na resolução ({i})", "POST", g + "/uncommit", token=token)
                    call(f"passar na resolução ({i})", "POST", g + "/pass", token=token)
                    call(f"terminei na resolução ({i})", "POST", g + "/planning-done", token=token)
                    call(f"rollback do responsável ({i})", "POST", g + "/rollback", token=token)
                    status, body = call(f"vê depois do rollback ({i})", "GET", g, token=token)
                    request = body.get("input_request")
                    if not request:
                        continue
                if i in (6, 18, 34) and f"torta{i}" not in probes_done:
                    # `request_id` torto (varredura final): os dois servidores recusam sem mexer no estado.
                    probes_done.add(f"torta{i}")
                    for label, msg in corpos(request, request["request_id"]):
                        if label == "sem-request-id" or label.startswith("request-id-"):
                            msg.pop("type")
                            call(f"torta corpo {label} ({i})", "POST", g + "/input", token=token, body=msg)
                    status, body = call(f"vê depois das tortas ({i})", "GET", g, token=token)
                    request = body.get("input_request")
                    if not request:
                        continue
                if i in (9, 21, 40) and f"advance{i}" not in probes_done:
                    probes_done.add(f"advance{i}")
                    call(f"avançar com pedido em aberto ({i})", "POST", g + "/advance", token=token)
                    status, body = call(f"vê depois de avançar ({i})", "GET", g, token=token)
                    request = body.get("input_request")
                    if not request:
                        continue
                selection = pick(request, hero, i)
                status, body = call(f"responde {hero[5:]} ({i})", "POST", g + "/input", token=token,
                                    body={"request_id": request["request_id"], "selection": selection})
                if status == 200:
                    decisions += 1
                    moved = True
                if i in (15, 30) and f"dup{i}" not in probes_done:
                    probes_done.add(f"dup{i}")
                    call(f"responde de novo ({i})", "POST", g + "/input", token=token,
                         body={"request_id": request["request_id"], "selection": selection})
            elif phase == "PLANNING":
                if mine["current_turn_card"] is None:
                    if mine["hand"]:
                        call(f"joga {hero[5:]} ({i})", "POST", g + "/cards", token=token,
                             body={"card_id": mine["hand"][i % len(mine["hand"])]["id"]})
                    else:
                        call(f"passa {hero[5:]} ({i})", "POST", g + "/pass", token=token)
                    decisions += 1
                    moved = True
                elif i in (4, 11) and f"unc{i}" not in probes_done:
                    # Pensar de novo: desfazer e jogar outra.
                    probes_done.add(f"unc{i}")
                    call(f"desfaz {hero[5:]} ({i})", "POST", g + "/uncommit", token=token)
                    mine = own_hero(call(f"revê {hero[5:]} ({i})", "GET", g, token=token)[1]["view"], hero)
                    if mine["hand"]:
                        call(f"joga outra {hero[5:]} ({i})", "POST", g + "/cards", token=token,
                             body={"card_id": mine["hand"][-1]["id"]})
                    moved = True
        else:
            if not moved:
                # Ninguém tinha o que fazer: tenta destravar como a interface faria.
                status, _ = call(f"avançar parado ({i})", "POST", g + "/advance", token=ta)
                if status != 200 or i > MAX_DECISIONS * 3:
                    break
            continue
        break  # um `winner`

    for who, token in [("a", ta), ("b", tb), ("espectador", spectator)]:
        call(f"fim, vê {who}", "GET", g, token=token)
    call("fim, jogar depois", "POST", g + "/cards", token=ta, body={"card_id": card})
    call("fim, passar", "POST", g + "/pass", token=ta)
    call("fim, ouro", "POST", g + "/cheats/gold", token=ta, body={"hero_id": a, "amount": 1})
    call("fim, rollback", "POST", g + "/rollback", token=ta)
    call("fim, avançar", "POST", g + "/advance", token=ta)
    torta_final(g, [("a", ta), ("b", tb)])
    out.close()
    print(f"{counter} pedidos gravados em {_opts.saida}")


main()
