"""Sonda um servidor do jogo como um navegador faria e grava a sessão, quadro a quadro.

Serve para o servidor Python de referência (`subir_python.py`) e para o servidor Rust: a
mesma sonda nos dois, com a mesma semente, tem de dar as mesmas mensagens
(`docs/pesquisa/servidor-rust.md`, seção 7).

Uso (o Python da referência tem o `websockets`):
  $REF/.venv/bin/python tools/servidor/gravar_sessao.py <porta> <saida.jsonl> [decisoes]
      [--rollback-a-cada N] [--varia] [--silencio S] [--rewind-em N] [--prejogo] [--sala] [--razzle] [--torta] [--torta-tipo T]

`--rollback-a-cada N`: a cada N decisões, na primeira vez que o pedido de quem decide oferece
`can_rollback`, manda `ROLLBACK` no lugar de responder e, na resposta seguinte desse jogador,
escolhe a **última** opção (e não a primeira): é o uso real, desfazer para escolher outra coisa.
`--varia`: em vez de sempre a primeira opção, uma opção que anda com o número da decisão (a mesma
nos dois servidores), para a partida passar por ataque e defesa, pedidos a outro jogador (fronteira
do desfazer) e a fase de upgrade; e, em pedidos de quem decide **sem** `can_rollback`, tenta um
`ROLLBACK` (que tem de ser recusado) uma vez por pedido.
`--rewind-em N`: depois de N decisões, o cenário do rewind por votação (F5): o histórico
(`GET /games/{id}/overrides/history`) dos três pontos de vista, propostas recusadas na entrada
(alvo fora da faixa, espectador), uma proposta reprovada, uma cancelada, um cancelamento de quem não
propôs, e uma aprovada que volta a partida 3 decisões; o histórico de novo; e a partida continua.
`--prejogo` (F11): a partida passa a ser Arien e Rowenna contra Brogan e Misa, com trapaças, e antes
do laço de jogadas vem o cenário do pré-jogo e do planejamento: mover a posição inicial (certo,
repetido, fora do mapa, `op` inválida), pedir, recusar, cancelar e aceitar a troca com o
companheiro (e com o inimigo, consigo mesmo, sem alvo), um pedido que some quando o herói confirma a
carta, `CHEATS_GOLD` (certo, herói que não existe, quantia zero e negativa, sem quantia),
`UNCOMMIT_CARD` e `FINISH_PLANNING` (certos e recusados), `PASS_TURN` recusado e mover depois de
confirmar. Os ids dos pedidos de troca vão como os do Python (o comparador os traduz).
`--razzle` (lote B): a partida é Razzle contra Brogan (o herói de várias peças), com o mesmo roteiro; com `--sala`
os alvos de `PING` de carta e de casa (`ping-*`) valem para a Razzle e para o Brogan.
`--sala` (F8): dois espectadores a mais além do primeiro (um deles sai na decisão 5 e um novo entra
no lugar; todos recebem as mesmas mensagens que o espectador de sempre) e, no fim, o cenário da
entrada inválida: uma conexão nova (de jogador ou de espectador) para cada mensagem torta (texto que
não é JSON, tipo ausente, de outro tipo ou desconhecido, campos do tipo errado, `PING`, `POINTER` e
votação malformados, o que o espectador não pode mandar). Cada conexão se chama `sala-<caso>` e é
comparada quadro a quadro. As poucas entradas em que o Rust responde diferente do Python de
propósito (JSON que não é objeto, `type` que é lista ou objeto, `NaN`, aninhamento acima de 128
níveis, quadro binário) ficam em conexões `sala-dif-*`, e o que o Rust tem de responder está numa tabela em
`comparar_sessoes.py` (seção 7 do desenho). `--silencio` vale para a espera depois de cada mensagem.
`--relogio` (F6): a partida nasce com `time_control` curto (30 s de planejamento, 3 s de resolução e de
resposta, banco zero) e antes do laço de jogadas vem o cenário do relógio: a mesa espera todos ficarem
prontos (jogar antes, `SET_READY` de espectador, torto, repetido, desmarcado), a partida começa, uma
proposta `pause` aprovada congela o relógio (jogar e propor de novo são recusados) até todos marcarem
pronto, e na primeira vez que alguém decide um `CHOOSE_ACTION` com `HOLD` a sonda **deixa o prazo
vencer** (a decisão automática é a única que não depende de sorteio). Com `--rewind-em` o rewind
acontece com o relógio andando: o Python perde o relógio depois dele (defeito 2) e o Rust não. O REST
ganha os 422 de `time_control` inválido. Os tempos que o relógio mostra saem do relógio de parede de
cada servidor: o comparador os confere com tolerância.
`--overrides-em N` (F7): depois de N decisões, o cenário dos overrides `patch`, `unstick` e
`reveal_player` no meio da partida: propostas recusadas na entrada (operação que não existe, de
outra família, argumentos que o Pydantic recusa), valores (ouro, nível, onda, desempate, vidas, itens),
peças no tabuleiro (mover, remover, pôr de volta, casa ocupada, fora do mapa), marcador, efeito, uma
carta entre zonas, as quatro operações de destravar com um pedido em aberto (que ganha id novo), revelar
o link de um jogador (o token só aos jogadores), uma proposta reprovada e uma cancelada; o histórico
(`/overrides/history`) de antes e de depois, e a partida continua dali. Combina com `--prejogo`
(4 jogadores, limiar de 3) e com `--rewind-em`.
`--passa` (lote B): antes da primeira jogada, o primeiro herói tem a mão esvaziada por overrides
`move_card` (carta da mão para o descarte, uma proposta por carta) e, com a mão vazia, passa a vez
(`PASS_TURN`) em cada planejamento. É o único jeito de ter a decisão `pass` no log: no jogo de
verdade a mão não esvazia no planejamento.
`--torta` (varredura final): as jogadas seguem (e mais algumas, se a mesa estiver no planejamento, até haver um
pedido em aberto) e, no fim da sessão, fechadas as conexões da partida, uma conexão nova (`torta-*`) para cada
resposta torta (`selecoes_tortas.py`: tipos errados, texto no lugar de número, índices e casas enormes, ids que
não existem, lixo aninhado fundo, `request_id` e `client_action_id` tortos) seguida de um `GET_VIEW`: nenhuma
resposta pode mudar o estado nem derrubar a partida, e as respostas têm de bater com as do Python (as que por
acaso são válidas, como `0` ou `CONFIRM`, andam nos dois servidores do mesmo jeito). Os casos que
o Rust responde diferente de propósito (mensagem acima do teto de 64 KiB: fecha com 1009) ficam em `torta-dif-*`.
`--torta-tipo T1,T2`: com `--torta`, as jogadas seguem até o pedido em aberto ser de um desses tipos
(`SELECT_HEX`, `SELECT_UNIT`, `SELECT_CARD`, `SELECT_NUMBER`...; no máximo 400 decisões a mais), para as respostas
tortas caírem em pedidos de formas diferentes.
`--silencio S`: quanto a sonda espera sem receber nada antes da próxima jogada (padrão 0,15 s;
um servidor lento precisa de mais, e as duas sondas têm de usar o mesmo valor).

1. Formatos de erro do REST (404 de rota, 422 de validação, 405).
2. Handshake de WebSocket recusado (token inválido, token de outra partida, sem token): a
   resposta HTTP crua, que é o que chega de verdade ao navegador.
3. Uma partida Arien x Brogan com 2 jogadores e 1 espectador, jogando sempre a primeira
   opção (no planejamento, a primeira carta da mão); cada quadro enviado e recebido vai
   para <saida.jsonl> (`{"t","dir":"send"|"recv"|"close","conn","msg"}`).
4. Casos de borda: GET_VIEW, tipo desconhecido, request_id velho, ROLLBACK, PING, POINTER,
   texto que não é JSON, espectador tentando jogar.
5. Substituição de socket (4002).

O padrão são 60 decisões; uma partida inteira passa de 2.000.
"""

import argparse
import asyncio
import json
import socket
import sys
import time
import urllib.error
import urllib.request
import zlib

from selecoes_tortas import QUEBRA_O_PYTHON, corpos, pode_andar, selecoes
from websockets.asyncio.client import connect
from websockets.exceptions import ConnectionClosed, InvalidStatus

_args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
_args.add_argument("port", type=int)
_args.add_argument("saida")
_args.add_argument("decisoes", type=int, nargs="?", default=60)
_args.add_argument("--rollback-a-cada", type=int, default=0, metavar="N")
_args.add_argument("--varia", action="store_true")
_args.add_argument("--silencio", type=float, default=0.15, metavar="S")
_args.add_argument("--rewind-em", type=int, default=0, metavar="N")
_args.add_argument("--prejogo", action="store_true")
_args.add_argument("--razzle", action="store_true")
_args.add_argument("--sala", action="store_true")
_args.add_argument("--relogio", action="store_true")
_args.add_argument("--overrides-em", type=int, default=0, metavar="N")
_args.add_argument("--passa", action="store_true")
_args.add_argument("--torta", action="store_true")
_args.add_argument("--torta-tipo", default="")
_opts = _args.parse_args()
PORT = _opts.port
OUT = _opts.saida
MAX_DECISIONS = _opts.decisoes
ROLLBACK_EVERY = _opts.rollback_a_cada
VARIA = _opts.varia
QUIET = _opts.silencio
REWIND_AT = _opts.rewind_em
PREJOGO = _opts.prejogo
RAZZLE = _opts.razzle
SALA = _opts.sala
RELOGIO = _opts.relogio
OVERRIDES_AT = _opts.overrides_em
PASSA = _opts.passa
TORTA = _opts.torta
TORTA_TIPOS = {t for t in _opts.torta_tipo.split(",") if t}  # vazio: qualquer pedido em aberto
# Curto de propósito: o prazo vence durante a sonda. Planejamento folgado (a sonda joga rápido) e
# resolução curta (é onde ela deixa o tempo acabar).
TIME_CONTROL = (
    {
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
    if RELOGIO
    else None
)
# Dois prazos de resolução de 3 s em seguida (o do herói que a sonda deixa vencer e o do outro) e uma folga: com
# menos, a volta da sonda cai na hora do segundo prazo e quem chega primeiro (a resposta da sonda ou o prazo)
# muda de uma gravação para outra, com a decisão automática do segundo prazo sorteada em vez de `HOLD`.
EXPIRE_WAIT = 3 + 3 + 2.5
BASE = f"http://127.0.0.1:{PORT}"
WS = f"ws://127.0.0.1:{PORT}"


def http(method, path, body=None, headers=None):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    for k, v in (headers or {}).items():
        req.add_header(k, v)
    try:
        with urllib.request.urlopen(req) as res:
            return res.status, dict(res.headers), res.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, dict(e.headers), e.read().decode()


def raw_handshake(path):
    """A resposta HTTP crua a um pedido de upgrade (o que o navegador recebe)."""
    s = socket.create_connection(("127.0.0.1", PORT))
    s.sendall(
        (
            f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nUpgrade: websocket\r\n"
            "Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
            "Sec-WebSocket-Version: 13\r\n"
            "Sec-WebSocket-Extensions: permessage-deflate; client_max_window_bits\r\n\r\n"
        ).encode()
    )
    s.settimeout(2)
    buf = b""
    try:
        while b"\r\n\r\n" not in buf:
            chunk = s.recv(4096)
            if not chunk:
                break
            buf += chunk
    except TimeoutError:
        pass
    s.close()
    return buf.decode(errors="replace")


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


NEW = {"map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"]}


def _card(hero, zone, **more):
    return {"kind": "CARD", "hero_id": hero, "zone": zone, **more}


# Alvos de `PING` de carta e de casa, com os erros de alvo torto (`_normalize_ping_target`).
def ping_cases(me, other):
    """Os alvos de `PING` de `me` (o herói da conexão) e de `other` (o do outro time)."""
    short = lambda h: h[5:]  # noqa: E731
    return [
        (f"current-{short(me)}", _card(me, "CURRENT")),
        (f"current-{short(other)}", _card(other, "CURRENT")),
        (f"extra-{short(me)}", _card(me, "EXTRA")),
        (f"extra-{short(other)}", _card(other, "EXTRA")),
        (f"ultimate-{short(me)}", _card(me, "ULTIMATE")),
        (f"ultimate-{short(other)}", _card(other, "ULTIMATE")),
        *[(f"played-{short(me)}-{i}", _card(me, "PLAYED", index=i)) for i in (0, 1, 2, 3, 99)],
        *[(f"played-{short(other)}-{i}", _card(other, "PLAYED", index=i)) for i in (0, 1, 2, 3)],
        *[(f"discard-{short(me)}-{i}", _card(me, "DISCARD", index=i)) for i in (0, 1, 2, 5, 99)],
        *[(f"discard-{short(other)}-{i}", _card(other, "DISCARD", index=i)) for i in (0, 1, 2, 5)],
        (f"cast-{short(me)}-0", _card(me, "CAST", index=0)),
        (f"cast-{short(me)}-1", _card(me, "CAST", index=1)),
        (f"cast-{short(other)}-0", _card(other, "CAST", index=0)),
        ("indice-negativo", _card(me, "PLAYED", index=-1)),
        ("indice-texto", _card(me, "PLAYED", index="0")),
        ("indice-decimal", _card(me, "PLAYED", index=1.5)),
        ("indice-inteiro-decimal", _card(me, "PLAYED", index=1.0)),
        ("indice-booleano", _card(me, "PLAYED", index=True)),
        ("indice-nulo", _card(me, "PLAYED", index=None)),
        ("indice-ausente", _card(me, "PLAYED")),
        ("indice-enorme", _card(me, "DISCARD", index=10**30)),
        ("indice-nao-conta-no-current", _card(me, "CURRENT", index=-7)),
        ("zona-minuscula", _card(me, "current")),
        ("zona-ausente", {"kind": "CARD", "hero_id": me}),
        ("zona-numero", _card(me, 3)),
        ("zona-nula", _card(me, None)),
        ("zona-desconhecida", _card(me, "HAND")),
        ("heroi-ausente", {"kind": "CARD", "zone": "CURRENT"}),
        ("heroi-vazio", _card("", "CURRENT")),
        ("heroi-numero", _card(5, "CURRENT")),
        ("heroi-nulo", _card(None, "CURRENT")),
        ("heroi-que-nao-existe", _card("hero_ninguem", "CURRENT")),
        ("heroi-100-letras", _card("h" * 100, "CURRENT")),
        ("heroi-101-letras", _card("h" * 101, "CURRENT")),
        ("heroi-sem-prefixo", _card("arien", "CURRENT")),
        ("tipo-minusculo", {"kind": "card", "hero_id": me, "zone": "CURRENT"}),
        ("tipo-nulo", {"kind": None}),
        ("tipo-ausente", {"hero_id": me, "zone": "CURRENT"}),
        ("casa-valida", {"kind": "HEX", "hex": {"q": 0, "r": 0, "s": 0}}),
        ("casa-fora-do-mapa", {"kind": "HEX", "hex": {"q": 50, "r": -25, "s": -25}}),
        ("casa-s-errado", {"kind": "HEX", "hex": {"q": 1, "r": 0, "s": 0}}),
        ("casa-sem-s", {"kind": "HEX", "hex": {"q": 0, "r": 0}}),
        ("casa-decimal", {"kind": "HEX", "hex": {"q": 0.0, "r": 0, "s": 0}}),
        ("casa-booleano", {"kind": "HEX", "hex": {"q": False, "r": 0, "s": 0}}),
        ("casa-enorme", {"kind": "HEX", "hex": {"q": 10**30, "r": -(10**30), "s": 0}}),
        ("casa-sem-hex", {"kind": "HEX"}),
        ("casa-hex-lista", {"kind": "HEX", "hex": [0, 0, 0]}),
    ]


async def main():
    print("== REST: formatos de erro ==")
    for method, path, body in [
        ("GET", "/nao-existe", None),
        ("POST", "/games", {"map_name": 3}),
        ("PUT", "/games", None),
        ("POST", "/games", {"map_name": "nao_existe", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"]}),
        ("GET", "/games/abc/spectator-token", None),
        ("GET", "/heroes/metadata", None),
        ("GET", "/drafts/maps", None),
        *(
            [
                ("POST", "/games", {**NEW, "time_control": {}}),
                ("POST", "/games", {**NEW, "time_control": {**TIME_CONTROL, "planning_allowance_seconds": -1}}),
                ("POST", "/games", {**NEW, "time_control": {**TIME_CONTROL, "max_time_bank_seconds": 0,
                                                            "initial_time_bank_seconds": 5}}),
                ("POST", "/games", {**NEW, "time_control": {**TIME_CONTROL, "automatic_turn_limit": "x",
                                                            "enforce_timeouts": "talvez"}}),
                ("POST", "/games", {**NEW, "time_control": 7}),
            ]
            if RELOGIO
            else []
        ),
    ]:
        status, headers, text = http(method, path, body)
        keep = {k: v for k, v in headers.items() if k.lower() in ("content-type", "allow", "retry-after", "server")}
        print(method, path, "->", status, keep, text[:4000])

    status, headers, text = http(
        "POST",
        "/games",
        {
            "map_name": "forgotten_island",
            "red_heroes": ["Arien", "Rowenna"] if PREJOGO else ["Razzle" if RAZZLE else "Arien"],
            "blue_heroes": ["Brogan", "Misa"] if PREJOGO else ["Brogan"],
            "cheats_enabled": PREJOGO,
            "game_type": "LONG",
            "time_control": TIME_CONTROL,
            "player_names": {},
        },
    )
    print("POST /games ->", status, text)
    created = json.loads(text)
    game_id = created["game_id"]
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    spectator = created["spectator_token"]

    print("== WebSocket: handshakes recusados (resposta crua) ==")
    for label, path in [
        ("token inválido", f"/games/{game_id}/ws?token=nada"),
        ("token de outra partida", f"/games/outra/ws?token={spectator}"),
        ("sem token", f"/games/{game_id}/ws"),
    ]:
        print(label, "->", repr(raw_handshake(path)[:200]))
        try:
            async with connect(WS + path) as ws:
                # O Rust aceita o handshake e fecha com 4001, 4003 ou 4004 (decisão 3, 07/12/2026).
                print("  conectou; esperando o servidor fechar")
                try:
                    await asyncio.wait_for(ws.recv(), 2)
                    print("  recebeu mensagem?!")
                except ConnectionClosed as e:
                    close = e.rcvd
                    print("  fechado com código", close.code if close else None, repr(close.reason) if close else None)
        except InvalidStatus as e:
            print("  cliente websockets: HTTP", e.response.status_code)
        except Exception as e:  # noqa: BLE001
            print("  cliente websockets:", type(e).__name__, e)
    print("handshake aceito ->", repr(raw_handshake(f"/games/{game_id}/ws?token={spectator}")[:400]))

    frames = []
    latest = {}
    proposals = {}  # a última proposta de override vista por conexão
    resolved = [0]  # quantos `OVERRIDE_RESOLVED` chegaram (o rewind aprovado demora no Python)
    revealed = []  # `PLAYER_LINK_REVEALED` recebidos: (conexão, herói, o token é o do herói)
    last_rx = [time.monotonic()]

    async def reader(name, ws):
        try:
            async for raw in ws:
                msg = json.loads(raw)
                frames.append({"t": time.time(), "dir": "recv", "conn": name, "bytes": len(raw), "msg": msg})
                last_rx[0] = time.monotonic()
                if msg.get("type") == "STATE_UPDATE":
                    latest[name] = msg
                elif msg.get("type") == "OVERRIDE_PROPOSED":
                    proposals[name] = msg["proposal_id"]
                elif msg.get("type") == "OVERRIDE_RESOLVED":
                    resolved[0] += 1
                elif msg.get("type") == "PLAYER_LINK_REVEALED":
                    revealed.append((name, msg["hero_id"], msg["token"] == tokens.get(msg["hero_id"])))
        except ConnectionClosed as e:
            frames.append({"t": time.time(), "dir": "close", "conn": name, "code": e.rcvd.code if e.rcvd else None,
                           "reason": e.rcvd.reason if e.rcvd else None})

    async def send(name, ws, msg):
        frames.append({"t": time.time(), "dir": "send", "conn": name, "msg": msg})
        await ws.send(json.dumps(msg))

    async def quiet():
        while time.monotonic() - last_rx[0] < QUIET:
            await asyncio.sleep(0.02)

    def history(label, token):
        status, _, text = http("GET", f"/games/{game_id}/overrides/history",
                               headers={"Authorization": f"Bearer {token}"})
        body = json.loads(text)
        print(f"histórico {label} -> {status} {json.dumps(body, separators=(',', ':'), ensure_ascii=False)}")
        return body

    async def say(name, msg):
        last_rx[0] = time.monotonic()
        await send(name, conns[name], msg)
        await quiet()

    async def rewind_scenario():
        print("== rewind por votação (F5) ==")
        first, second, *rest = list(tokens)  # com `--prejogo` são 4 jogadores
        before = history("antes/jogador", tokens[first])
        history("antes/outro jogador", tokens[second])
        history("antes/espectador", spectator)
        total = before["total"]
        target = max(0, total - 3)
        print("rewind: decisões no log", total, "alvo", target)
        propose = lambda to: {"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": to}  # noqa: E731
        # Recusadas na entrada: alvo fora da faixa e espectador.
        await say(first, propose(total + 1000))
        await say("spectator", propose(target))
        # Reprovada: o outro jogador vota contra.
        await say(first, propose(target))
        await say(second, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[second], "approve": False})
        for name in rest[:1]:  # 4 eleitores: a reprovação precisa de dois votos contra
            await say(name, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[name], "approve": False})
        # Cancelada por quem propôs; cancelar de novo e votar na que já fechou dão erro.
        await say(first, propose(target))
        stale = proposals[second]
        await say(first, {"type": "CANCEL_OVERRIDE", "proposal_id": stale})
        await say(second, {"type": "CANCEL_OVERRIDE", "proposal_id": stale})
        await say(second, {"type": "VOTE_OVERRIDE", "proposal_id": stale, "approve": True})
        # Aprovada: o outro jogador propõe, quem não propôs não cancela, e o primeiro vota a favor.
        await say(second, propose(target))
        await say(first, {"type": "CANCEL_OVERRIDE", "proposal_id": proposals[first]})
        seen = resolved[0]
        await say(first, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[first], "approve": True})
        for name in rest[: len(tokens) // 2 + 1 - 2]:  # 4 eleitores: a aprovação precisa de 3 votos
            await say(name, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[name], "approve": True})
        # O Python refaz a partida num processo à parte: espera o resultado chegar a todas as conexões.
        deadline = time.monotonic() + 60
        while resolved[0] < seen + len(tokens) + 1 and time.monotonic() < deadline:
            await asyncio.sleep(0.05)
        await quiet()
        await say(second, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[first], "approve": True})
        after = history("depois/jogador", tokens[first])
        history("depois/outro jogador", tokens[second])
        history("depois/espectador", spectator)
        print("rewind: decisões no log depois", after["total"])
        # Os pedidos que a partida tem agora são novos: o laço recomeça deles.
        for name in tokens:
            latest.pop(name, None)
        for name in tokens:
            await say(name, {"type": "GET_VIEW"})

    async def empty_hand_scenario():
        """`--passa`: leva a mão do primeiro herói para o descarte, carta a carta, por overrides."""
        print("== passa: mão vazia por overrides ==")
        first = next(iter(tokens))
        need = len(tokens) // 2 + 1
        hand = [c["id"] for c in own_hero(latest[first]["view"], first)["hand"]]
        for k, card in enumerate(hand):
            await say(first, {"type": "PROPOSE_OVERRIDE", "client_action_id": f"p{k}", "family": "patch",
                              "op": "move_card",
                              "args": {"hero_id": first, "card_id": card, "zone": "discard"}})
            for name in [n for n in tokens if n != first][: need - 1]:
                await say(name, {"type": "VOTE_OVERRIDE", "proposal_id": proposals.get(name, "nenhuma"),
                                 "approve": True})
        for name in tokens:
            latest.pop(name, None)
        for name in tokens:
            await say(name, {"type": "GET_VIEW"})
        print(f"passa: {len(hand)} cartas da mão de {first} foram para o descarte")

    async def overrides_scenario():
        print("== overrides: patch, unstick e reveal_player (F7) ==")
        first, second, *_ = list(tokens)
        need = len(tokens) // 2 + 1  # o limiar: o proponente conta o primeiro voto
        before = history("antes/jogador", tokens[first])
        print("overrides: decisões no log antes", before["total"])
        corner = [{"q": -11, "r": -14, "s": 25}, {"q": -11, "r": -13, "s": 24}, {"q": -11, "r": -12, "s": 23}]
        count = [0]

        async def propose(who, **data):
            count[0] += 1
            await say(who, {"type": "PROPOSE_OVERRIDE", "client_action_id": f"o{count[0]}", **data})

        async def agree(who, **data):
            """Propõe e os outros eleitores votam sim até o limiar."""
            await propose(who, **data)
            voters = [n for n in tokens if n != who][: need - 1]
            for name in voters:
                await say(name, {"type": "VOTE_OVERRIDE", "proposal_id": proposals.get(name, "nenhuma"),
                                 "approve": True})

        async def settle():
            """O pedido em aberto tem outro id depois de um override: pede a visão de novo."""
            for name in tokens:
                latest.pop(name, None)
            for name in tokens:
                await say(name, {"type": "GET_VIEW"})

        async def drop(who):
            """Cancela a proposta que a sonda deixou aberta (ou erra, se não há)."""
            await say(who, {"type": "CANCEL_OVERRIDE", "proposal_id": proposals.get(who, "nenhuma")})

        # Recusadas na entrada.
        for data in [
            {"family": "bogus"},
            {"family": "patch"},
            {"family": "patch", "op": "bogus", "args": {}},
            {"family": "patch", "op": "skip_input", "args": {}},
            {"family": "unstick", "op": "set_gold", "args": {}},
            {"family": "patch", "op": "set_gold"},
            {"family": "patch", "op": "set_gold", "args": {"hero_id": first, "value": -1}},
            {"family": "patch", "op": "set_gold", "args": {"hero_id": 5, "value": "abc"}},
            {"family": "patch", "op": "set_level", "args": {"hero_id": first, "value": 9}},
            {"family": "patch", "op": "add_marker", "args": {"marker_type": "foo", "target_id": first}},
            {"family": "reveal_player"},
            {"family": "reveal_player", "args": {"hero_id": "hero_ninguem"}},
        ]:
            await propose(first, **data)
        await propose("spectator", family="patch", op="set_gold", args={"hero_id": first, "value": 1})
        # Aceita pelo Pydantic e cancelada; reprovada; cancelada por quem não propôs.
        await propose(first, family="patch", op="move_entity", args={"entity_id": first, "hex": {"q": 1, "r": 1, "s": 1}})
        await drop(first)
        await propose(first, family="unstick", op="end_turn", args={})
        for name in [n for n in tokens if n != first][: len(tokens) - need + 1]:
            await say(name, {"type": "VOTE_OVERRIDE", "proposal_id": proposals.get(name, "nenhuma"), "approve": False})
        await propose(first, family="unstick", op="end_turn", args={})
        await drop(second)
        await drop(first)

        # Valores.
        await agree(first, family="patch", op="set_gold", args={"hero_id": second, "value": "12"})
        await agree(first, family="patch", op="set_gold", args={"hero_id": "hero_ninguem", "value": 3})
        await agree(first, family="patch", op="set_level", args={"hero_id": first, "value": 3})
        await agree(first, family="patch", op="set_wave_counter", args={"lane_id": "lane_1", "value": 3})
        await agree(first, family="patch", op="set_wave_counter", args={"lane_id": "lane_9", "value": 3})
        await agree(first, family="patch", op="set_tie_breaker_team", args={"team": "BLUE"})
        await agree(first, family="patch", op="set_life_counters", args={"team": "RED", "value": 4})
        await agree(first, family="patch", op="set_item", args={"hero_id": first, "stat": "ATTACK", "value": 2})
        await agree(first, family="patch", op="set_item", args={"hero_id": first, "stat": "ATTACK", "value": 0})
        # Tabuleiro, marcador e efeito.
        await agree(first, family="patch", op="move_entity", args={"entity_id": second, "hex": corner[0]})
        await agree(first, family="patch", op="move_entity", args={"entity_id": first, "hex": corner[0]})
        await agree(first, family="patch", op="move_entity", args={"entity_id": first, "hex": {"q": 50, "r": 50, "s": -100}})
        await agree(first, family="patch", op="remove_entity", args={"entity_id": "minion_36"})
        await agree(first, family="patch", op="remove_entity", args={"entity_id": "minion_36"})
        await agree(first, family="patch", op="place_entity", args={"entity_id": "minion_36", "hex": corner[1]})
        await agree(first, family="patch", op="place_entity", args={"entity_id": "nada", "hex": corner[2]})
        await agree(first, family="patch", op="add_marker",
                    args={"marker_type": "venom", "target_id": second, "value": 1, "source_id": first})
        await agree(first, family="patch", op="remove_marker", args={"marker_type": "venom"})
        effect = {"id": "eff_e_900", "source_id": first, "effect_type": "area_stat_modifier",
                  "scope": {"shape": "global", "affects": "all_units"}, "stat_type": "ATTACK", "stat_value": 2,
                  "duration": "THIS_ROUND", "created_at_turn": 1, "created_at_round": 1}
        await agree(first, family="patch", op="add_effect", args={"effect": effect})
        await agree(first, family="patch", op="add_effect", args={"effect": effect})
        await agree(first, family="patch", op="remove_effect", args={"effect_id": "eff_e_900"})
        # Uma carta da mão para o descarte e de volta.
        view = latest[first]["view"]
        hand = own_hero(view, first)["hand"]
        if hand:
            card = hand[0]["id"]
            await agree(first, family="patch", op="move_card", args={"hero_id": first, "card_id": card, "zone": "discard"})
            await agree(first, family="patch", op="move_card", args={"hero_id": first, "card_id": card, "zone": "hand"})
        await agree(first, family="patch", op="swap_item_card", args={"hero_id": first, "color": "RED", "tier": "II"})
        await settle()

        # Destravar: com o pedido em aberto cada um refaz o pedido (id novo) ou é recusado.
        await agree(first, family="unstick", op="skip_input", args={})
        await settle()
        await agree(first, family="unstick", op="abort_action", args={})
        await settle()
        await agree(first, family="unstick", op="force_actor", args={"hero_id": second})
        await agree(first, family="unstick", op="force_actor", args={"hero_id": "hero_ninguem"})
        await agree(first, family="unstick", op="end_turn", args={})
        await settle()

        # Revelar o link: o token vai só aos jogadores (o espectador assiste à votação).
        for target in (second, first):
            await agree(first, family="reveal_player", args={"hero_id": target})
        print("overrides: links revelados (conexão, herói, token certo)", sorted(revealed))
        after = history("depois/jogador", tokens[first])
        history("depois/outro jogador", tokens[second])
        history("depois/espectador", spectator)
        print("overrides: decisões no log depois", after["total"])
        await settle()

    async def prejogo_scenario():
        print("== pré-jogo e planejamento (F11) ==")
        arien, rowenna, brogan, misa = "hero_arien", "hero_rowenna", "hero_brogan", "hero_misa"
        count = [0]

        async def tell(name, msg):
            count[0] += 1
            await say(name, {**msg, "client_action_id": f"p{count[0]}"})

        def place(name, **kw):
            return tell(name, {"type": "STARTING_POSITION", **kw})

        def starting(name):
            return latest[name]["view"]["starting_position"]

        def asked(name, i=0):
            return starting(name)["requests"][i]["id"]

        def card(name, i=0):
            return own_hero(latest[name]["view"], name)["hand"][i]["id"]

        def cheat(name, **kw):
            return tell(name, {"type": "CHEATS_GOLD", **kw})

        dest = starting(arien)["destinations"]
        # Mover a posição inicial: certo, o mesmo lugar, fora do mapa, na origem, coordenada que
        # não fecha, `op` inválida.
        await place(arien, op="move", destination=dest[0])
        await place(arien, op="move", destination=dest[0])
        await place(arien, op="move", destination={"q": 50, "r": 50, "s": -100})
        await place(arien, op="move", destination={"q": 1, "r": 1, "s": 1})
        await place(arien, op="move")
        await place(arien, op="move", destination=dest[-1])
        await place(arien, op="bogus")
        # Pedir a troca: sem alvo, com o inimigo, com um herói que não existe, consigo mesmo.
        await place(arien, op="request_swap")
        await place(arien, op="request_swap", target=brogan)
        await place(arien, op="request_swap", target="hero_ninguem")
        await place(arien, op="request_swap", target=arien)
        await place(arien, op="request_swap", target=rowenna)
        # Responder: sem id, id que não existe, quem pediu não responde, recusar, cancelar, aceitar.
        await place(rowenna, op="respond_swap")
        await place(rowenna, op="respond_swap", request_id="0" * 32, accept=True)
        await place(arien, op="respond_swap", request_id=asked(arien), accept=True)
        await place(rowenna, op="respond_swap", request_id=asked(rowenna), accept=False)
        await place(arien, op="request_swap", target=rowenna)
        await place(arien, op="cancel")
        await place(arien, op="request_swap", target=rowenna)
        await place(rowenna, op="respond_swap", request_id=asked(rowenna), accept=True)
        # Um pedido some quando quem foi pedido confirma a carta; a resposta tardia é recusada.
        await place(rowenna, op="request_swap", target=arien)
        stale = asked(arien)
        await tell(rowenna, {"type": "COMMIT_CARD", "card_id": card(rowenna)})
        await place(arien, op="respond_swap", request_id=stale, accept=True)
        await place(rowenna, op="move", destination=starting(misa)["destinations"][0])
        # O azul: a Misa muda de casa e o Brogan troca com ela.
        await place(misa, op="move", destination=starting(misa)["destinations"][-1])
        await place(brogan, op="request_swap", target=misa)
        await place(misa, op="respond_swap", request_id=asked(misa), accept=True)
        # Trapaça de ouro: para si, para outro, e as recusas.
        await cheat(arien, hero_id=arien, amount=5)
        await cheat(arien, hero_id=brogan, amount=3)
        await cheat(arien, hero_id="hero_ninguem", amount=3)
        await cheat(arien, hero_id=arien, amount=0)
        await cheat(arien, hero_id=arien, amount=-2)
        await cheat(arien, amount=2)
        await cheat(brogan, hero_id=misa, amount=1)
        # Desconfirmar e terminar o planejamento: recusados antes de confirmar, certos depois.
        await tell(arien, {"type": "UNCOMMIT_CARD"})
        await tell(arien, {"type": "FINISH_PLANNING"})
        await tell(arien, {"type": "PASS_TURN"})
        await tell(arien, {"type": "COMMIT_CARD", "card_id": card(arien)})
        await tell(arien, {"type": "FINISH_PLANNING"})
        await tell(arien, {"type": "FINISH_PLANNING"})
        await place(arien, op="move", destination=dest[0])
        await tell(arien, {"type": "UNCOMMIT_CARD"})
        await tell(arien, {"type": "UNCOMMIT_CARD"})
        await tell(arien, {"type": "COMMIT_CARD", "card_id": card(arien, 1)})
        await tell(rowenna, {"type": "UNCOMMIT_CARD"})
        await tell(rowenna, {"type": "COMMIT_CARD", "card_id": card(rowenna, 2)})
        # O que sobra (as outras duas confirmações e o resto do turno) é do laço de jogadas.
        for name in tokens:
            latest.pop(name, None)
        for name in tokens:
            await say(name, {"type": "GET_VIEW"})

    async def relogio_scenario():
        print("== relógio: prontos e início (F6) ==")
        first, second, *_ = list(tokens)
        card = own_hero(latest[first]["view"], first)["hand"][0]["id"]
        print("relógio ao entrar:", json.dumps(latest[first]["view"].get("clock", {}).get("status")))
        # Antes de todos estarem prontos a partida espera: jogar é recusado.
        await say(first, {"type": "COMMIT_CARD", "card_id": card, "client_action_id": "r1"})
        await say(first, {"type": "SUBMIT_INPUT", "request_id": "x", "selection": 1, "client_action_id": "r2"})
        await say("spectator", {"type": "SET_READY", "ready": True})
        await say(first, {"type": "SET_READY", "client_action_id": "r3"})
        await say(first, {"type": "SET_READY", "ready": "sim", "client_action_id": "r4"})
        await say(first, {"type": "SET_READY", "ready": 1, "client_action_id": "r5"})
        await say(first, {"type": "SET_READY", "ready": True, "client_action_id": "r6"})
        await say(first, {"type": "SET_READY", "ready": True, "client_action_id": "r7"})
        await say(first, {"type": "SET_READY", "ready": False, "client_action_id": "r8"})
        await say(first, {"type": "SET_READY", "ready": True, "client_action_id": "r9"})
        await say(second, {"type": "SET_READY", "ready": True, "client_action_id": "r10"})
        # Com o relógio andando, marcar pronto de novo é um aviso sem efeito.
        await say(second, {"type": "SET_READY", "ready": True, "client_action_id": "r11"})
        for name in tokens:
            latest.pop(name, None)
        for name in tokens:
            await say(name, {"type": "GET_VIEW"})

    async def pause_scenario():
        print("== relógio: pausa por consenso (F6) ==")
        first, second, *_ = list(tokens)
        await say(first, {"type": "PROPOSE_OVERRIDE", "family": "pause", "to": 1, "client_action_id": "q1"})
        await say(first, {"type": "PROPOSE_OVERRIDE", "family": "pause", "client_action_id": "q2"})
        await say(second, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[second], "approve": True})
        await asyncio.sleep(0.3)
        await quiet()
        # Pausada: uma proposta nova e uma jogada são recusadas; só marcar pronto volta.
        await say(first, {"type": "PROPOSE_OVERRIDE", "family": "pause", "client_action_id": "q3"})
        await say(second, {"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 0, "client_action_id": "q4"})
        await say(first, {"type": "ROLLBACK", "client_action_id": "q5"})
        await say(first, {"type": "SET_READY", "ready": True, "client_action_id": "q6"})
        await say(second, {"type": "SET_READY", "ready": True, "client_action_id": "q7"})
        for name in tokens:
            latest.pop(name, None)
        for name in tokens:
            await say(name, {"type": "GET_VIEW"})

    async def sala_scenario():
        print("== sala: entrada inválida (F8) ==")
        arien = next(iter(tokens))
        # (rótulo, quem, mensagens): uma conexão nova para cada caso; texto puro vai como veio, o que
        # é objeto vai como JSON.
        same = [
            ("json-quebrado", arien, ["isto não é json"]),
            ("vazio", arien, [""]),
            ("lixo-no-fim", arien, ['{"type":"GET_VIEW"} lixo']),
            ("aninhado-fundo-aberto", arien, ["[" * 60000]),
            ("sem-tipo", arien, [{}]),
            ("tipo-numero", arien, [{"type": 5}]),
            ("tipo-nulo", arien, [{"type": None}]),
            ("tipo-booleano", arien, [{"type": True}]),
            ("tipo-minusculo", arien, [{"type": "get_view"}]),
            ("get-view-extras", arien, [{"type": "GET_VIEW", "client_action_id": "s1", "lixo": [1, 2]}]),
            ("client-action-id-torto", arien, [{"type": "GET_VIEW", "client_action_id": "com espaço"}]),
            ("commit-sem-carta", arien, [{"type": "COMMIT_CARD"}]),
            ("commit-carta-nula", arien, [{"type": "COMMIT_CARD", "card_id": None}]),
            ("commit-carta-lista", arien, [{"type": "COMMIT_CARD", "card_id": ["x"]}]),
            ("commit-carta-que-nao-existe", arien, [{"type": "COMMIT_CARD", "card_id": "nao_existe"}]),
            ("submit-sem-pedido", arien, [{"type": "SUBMIT_INPUT"}]),
            ("submit-pedido-numero", arien, [{"type": "SUBMIT_INPUT", "request_id": 5}]),
            ("submit-pedido-velho", arien, [{"type": "SUBMIT_INPUT", "request_id": "velho", "selection": 1}]),
            ("uncommit", arien, [{"type": "UNCOMMIT_CARD"}]),
            ("pass-turn", arien, [{"type": "PASS_TURN"}]),
            ("finish-planning", arien, [{"type": "FINISH_PLANNING"}]),
            ("cheats-sem-campos", arien, [{"type": "CHEATS_GOLD"}]),
            ("starting-position-vazio", arien, [{"type": "STARTING_POSITION"}]),
            ("ping-sem-alvo", arien, [{"type": "PING"}]),
            ("ping-alvo-nao-objeto", arien, [{"type": "PING", "target": 5}]),
            ("ping-tipo-ruim", arien, [{"type": "PING", "target": {"kind": "X"}}]),
            ("ping-hex-ruim", arien, [{"type": "PING", "target": {"kind": "HEX", "hex": {"q": "a"}}}]),
            ("ping-carta-ruim", arien, [{"type": "PING", "target": {"kind": "CARD"}}]),
            # Alvos de carta (lote B, item 12): cada zona, os índices tortos e os heróis tortos.
            # A carta existe ou não conforme a partida estiver quando a sala abre, e as duas têm
            # de dizer o mesmo.
            *[
                (f"ping-{label}", arien, [{"type": "PING", "target": target}])
                for label, target in ping_cases(arien, next(h for h in tokens if h != arien))
            ],
            ("pointer-x-texto", arien, [{"type": "POINTER", "x": "1", "z": 2}]),
            ("pointer-fora-da-mesa", arien, [{"type": "POINTER", "x": 1000, "z": 0}]),
            ("pointer-sem-nada", arien, [{"type": "POINTER"}]),
            ("pointer-zona-ruim", arien, [{"type": "POINTER", "target_hero_id": "hero_arien", "zone": "nao"}]),
            ("propose-sem-familia", arien, [{"type": "PROPOSE_OVERRIDE"}]),
            ("propose-familia-ruim", arien, [{"type": "PROPOSE_OVERRIDE", "family": "nao", "to": 0}]),
            ("propose-alvo-texto", arien, [{"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": "a"}]),
            ("vote-sem-proposta", arien, [{"type": "VOTE_OVERRIDE", "proposal_id": "x", "approve": True}]),
            ("cancel-sem-proposta", arien, [{"type": "CANCEL_OVERRIDE"}]),
            ("rollback-sem-pedido", arien, [{"type": "ROLLBACK"}]),
            ("duas-mensagens-tortas", arien, ["{", "[", {"type": "GET_VIEW"}]),
            ("espectador-json-quebrado", "spectator", ["isto não é json"]),
            ("espectador-get-view", "spectator", [{"type": "GET_VIEW"}]),
            ("espectador-get-view-id", "spectator", [{"type": "GET_VIEW", "client_action_id": "e1"}]),
            ("espectador-sem-tipo", "spectator", [{}]),
            ("espectador-comita", "spectator", [{"type": "COMMIT_CARD", "card_id": "x"}]),
            ("espectador-ping", "spectator", [{"type": "PING"}]),
            ("espectador-pointer", "spectator", [{"type": "POINTER", "x": 1, "z": 1}]),
            ("espectador-propoe", "spectator", [{"type": "PROPOSE_OVERRIDE", "family": "rewind", "to": 0}]),
            ("espectador-tipo-numero", "spectator", [{"type": 5}]),
        ]
        # Onde o Rust responde diferente do Python de propósito (seção 7 do desenho).
        differ = [
            ("dif-nao-objeto-lista", arien, ["[1,2]"]),
            ("dif-nao-objeto-nulo", arien, ["null"]),
            ("dif-nao-objeto-numero", arien, ["5"]),
            ("dif-nao-objeto-texto", arien, ['"oi"']),
            ("dif-espectador-nao-objeto", "spectator", ["[1,2]"]),
            # `type` que não se pode pôr num conjunto: o Python estoura no `in` e derruba a conexão.
            ("dif-tipo-lista", arien, [{"type": ["a"]}]),
            ("dif-tipo-objeto", arien, [{"type": {"a": 1}}]),
            ("dif-nan", arien, ['{"type":"GET_VIEW","x":NaN}']),
            # Mais fundo que o limite de recursão do `serde_json` (128): o Python aceita.
            ("dif-aninhado-fechado", arien, ['{"type":"GET_VIEW","x":' + "[" * 200 + "]" * 200 + "}"]),
            ("dif-binario", arien, [b'{"type":"GET_VIEW"}']),
        ]
        index = 0
        for label, who, messages in [*same, *differ]:
            index += 1
            name = f"sala-{label}"
            token = spectator if who == "spectator" else tokens[who]
            ws = await connect(f"{WS}/games/{game_id}/ws?token={token}", max_size=None)
            task = asyncio.create_task(reader(name, ws))
            await asyncio.sleep(0.2)
            await quiet()
            for m in messages:
                last_rx[0] = time.monotonic()
                if isinstance(m, bytes):
                    frames.append({"t": time.time(), "dir": "send", "conn": name, "raw": m.decode()})
                    await ws.send(m)
                elif isinstance(m, str):
                    frames.append({"t": time.time(), "dir": "send", "conn": name, "raw": m[:80]})
                    await ws.send(m)
                else:
                    await send(name, ws, m)
                await quiet()
                await asyncio.sleep(0.1)
            # O Python derruba a conexão em alguns casos: o `reader` já gravou o fechamento.
            try:
                await ws.close()
            except Exception:  # noqa: BLE001
                pass
            await asyncio.gather(task, return_exceptions=True)
            print(f"caso {index}: {label}")

    async def torta_scenario():
        print("== resposta torta a um pedido em aberto (varredura final) ==")
        # O Python aceita a resposta torta e pergunta de novo (id novo, `STATE_UPDATE` a todos); o Rust a recusa
        # e deixa o estado como estava. Para as outras conexões não verem essa diferença como quadros a mais, as
        # conexões da partida se fecham antes e só as `torta-*` (uma por caso) ficam, as últimas da sessão.
        for ws_main in conns.values():
            await ws_main.close()
        await asyncio.sleep(0.3)
        who = req = None
        for hero_id in tokens:
            name = f"torta-vista-{hero_id}"
            ws = await connect(f"{WS}/games/{game_id}/ws?token={tokens[hero_id]}", max_size=None)
            task = asyncio.create_task(reader(name, ws))
            await asyncio.sleep(0.2)
            await quiet()
            seen = (latest.get(name) or {}).get("input_request")
            await ws.close()
            await asyncio.gather(task, return_exceptions=True)
            if seen and (not TORTA_TIPOS or seen["type"] in TORTA_TIPOS):
                who, req = hero_id, seen
                break
        if who is None:
            print("torta: nenhum pedido em aberto")
            return
        rid = req["request_id"]
        print("torta: pedido", req["type"], "de", who)
        # Cada caso é (rótulo, função que monta a mensagem com o `request_id` de agora): depois de uma resposta
        # torta o Python tem um id novo e o Rust o mesmo; cada conexão nova recebe a visão de agora, e é dela
        # que sai o id do caso.
        sel = [(f"sel-{label}", (lambda r, v=value: {"type": "SUBMIT_INPUT", "request_id": r, "selection": v}))
               for label, value in selecoes(req)]
        quebra = [(f"dif-{n[len('sel-'):]}", b) for n, b in sel if n[len("sel-"):] in QUEBRA_O_PYTHON]
        sel = [c for c in sel if c[0][len("sel-"):] not in QUEBRA_O_PYTHON]
        cases = [c for c in sel if not pode_andar(c[0][len("sel-"):])]
        cases += [(f"corpo-{label}", (lambda r, l=label: dict(corpos(req, r))[l]))
                  for label, _ in corpos(req, rid)]
        # Acima do teto de mensagem do Rust (64 KiB): o Python processa, o Rust fecha com 1009.
        cases.append(("dif-gigante", lambda r: {"type": "SUBMIT_INPUT", "request_id": r, "selection": "x" * 200_000}))
        # As que podem ser uma resposta válida (e andar a partida) vão por último.
        cases += [c for c in sel if pode_andar(c[0][len("sel-"):])]
        cases += quebra  # por último: o Python não responde mais a nada depois delas
        for label, build in cases:
            name = f"torta-{label}"
            ws = await connect(f"{WS}/games/{game_id}/ws?token={tokens[who]}", max_size=None)
            task = asyncio.create_task(reader(name, ws))
            await asyncio.sleep(0.2)
            await quiet()
            now = (latest.get(name) or {}).get("input_request")
            msg = build(now["request_id"] if now else rid)
            last_rx[0] = time.monotonic()
            await send(name, ws, msg)
            await quiet()
            try:
                # A visão de depois: o estado de antes (Rust) ou o da pergunta nova (Python).
                last_rx[0] = time.monotonic()
                await send(name, ws, {"type": "GET_VIEW"})
                await quiet()
                await ws.close()
            except Exception:  # noqa: BLE001
                pass  # o servidor fechou antes (a conexão `dif-*`)
            await asyncio.gather(task, return_exceptions=True)
            print("caso torta:", label)

    conns = {}
    tasks = []
    extra_spectators = ["espectador2", "espectador3"] if SALA else []
    for name, token in [*tokens.items(), ("spectator", spectator), *[(n, spectator) for n in extra_spectators]]:
        ws = await connect(f"{WS}/games/{game_id}/ws?token={token}", max_size=None)
        conns[name] = ws
        print("conectado", name, "extensões:", [type(e).__name__ for e in ws.protocol.extensions])
        tasks.append(asyncio.create_task(reader(name, ws)))
    await asyncio.sleep(0.3)
    await quiet()
    if PREJOGO:
        await prejogo_scenario()
    if RELOGIO:
        await relogio_scenario()

    decisions = 0
    n = 0
    rollbacks = 0
    next_rollback = ROLLBACK_EVERY
    other_choice = set()  # quem acabou de desfazer escolhe outra coisa
    refused_ids = set()  # com --varia: pedidos em que já tentei um ROLLBACK sem `can_rollback`
    rewound = False
    overridden = False
    emptied = False
    paused = expired = False
    def open_request():
        seen = [(latest.get(h) or {}).get("input_request") for h in tokens]
        return any(r and (not TORTA_TIPOS or r["type"] in TORTA_TIPOS) for r in seen)

    # Com `--torta` a sonda só pára quando há um pedido em aberto para atacar com respostas tortas.
    while decisions < MAX_DECISIONS or (TORTA and not open_request() and decisions < MAX_DECISIONS + 400):
        if RELOGIO and decisions >= 4 and not paused:
            paused = True
            await pause_scenario()
        if RELOGIO and decisions >= 8 and not expired:
            # Quem decide um `CHOOSE_ACTION` com `HOLD` deixa o prazo vencer: a decisão automática
            # (HOLD) não depende de sorteio, e as duas sondas esperam o mesmo tempo.
            for hero_id in tokens:
                req = (latest.get(hero_id) or {}).get("input_request")
                if req and req["type"] == "CHOOSE_ACTION" and any(o["id"].upper() == "HOLD" for o in req["options"]):
                    expired = True
                    print(f"relógio: {hero_id} deixa o prazo vencer ({req['type']})")
                    await asyncio.sleep(EXPIRE_WAIT)
                    await quiet()
                    for name in tokens:
                        latest.pop(name, None)
                    for name in tokens:
                        await say(name, {"type": "GET_VIEW"})
                    break
        if REWIND_AT and decisions >= REWIND_AT and not rewound:
            rewound = True
            await rewind_scenario()
        if PASSA and not emptied:
            emptied = True
            await empty_hand_scenario()
        if OVERRIDES_AT and decisions >= OVERRIDES_AT and not overridden:
            overridden = True
            await overrides_scenario()
        if SALA and decisions >= 5 and "espectador3" in conns:
            # Um espectador sai no meio da partida; outro entra logo depois e vê o estado de então.
            await conns.pop("espectador3").close()
            await asyncio.sleep(0.3)
            ws = await connect(f"{WS}/games/{game_id}/ws?token={spectator}", max_size=None)
            conns["espectador4"] = ws
            tasks.append(asyncio.create_task(reader("espectador4", ws)))
            await asyncio.sleep(0.3)
            await quiet()
        acted = False
        for hero_id in tokens:
            st = latest.get(hero_id)
            if st is None or st.get("winner"):
                continue
            req = st.get("input_request")
            view = st["view"]
            n += 1
            undo = False
            refusal = False  # um ROLLBACK que tem de ser recusado: só chega `ERROR`, o estado fica
            if req is not None and ROLLBACK_EVERY and decisions >= next_rollback and req.get("can_rollback"):
                msg = {"type": "ROLLBACK", "client_action_id": f"a{n}"}
                undo = True
                rollbacks += 1
                next_rollback = decisions + ROLLBACK_EVERY
                other_choice.add(hero_id)
            elif VARIA and req is not None and not req.get("can_rollback") and req["request_id"] not in refused_ids:
                msg = {"type": "ROLLBACK", "client_action_id": f"a{n}"}
                undo = refusal = True
                refused_ids.add(req["request_id"])
            elif req is not None:
                i = -1 if hero_id in other_choice else (decisions * 5 + 3 if VARIA else 0)
                msg = {"type": "SUBMIT_INPUT", "request_id": req["request_id"],
                       "selection": pick(req, hero_id, i), "client_action_id": f"a{n}"}
                other_choice.discard(hero_id)
            elif view["phase"] == "PLANNING":
                me = own_hero(view, hero_id)
                if PASSA and not me["hand"] and me["current_turn_card"] is None and hero_id == next(iter(tokens)):
                    msg = {"type": "PASS_TURN", "client_action_id": f"a{n}"}
                elif me["current_turn_card"] is not None or not me["hand"]:
                    continue
                else:
                    msg = {"type": "COMMIT_CARD", "card_id": me["hand"][0]["id"], "client_action_id": f"a{n}"}
            else:
                continue
            if not refusal:
                latest.pop(hero_id, None)
            last_rx[0] = time.monotonic()
            await send(hero_id, conns[hero_id], msg)
            await quiet()
            decisions += 0 if undo else 1
            acted = True
            break
        if not acted:
            break
    print("decisões jogadas:", decisions)
    print("desfazeres pedidos:", rollbacks)
    if RELOGIO and not REWIND_AT:
        # Os casos de borda abaixo levam alguns segundos: com o relógio andando, uma decisão
        # automática cairia no meio deles, em horas diferentes nos dois servidores. Congelado, não.
        # (Com `--rewind-em` o Python já perdeu o relógio: ver `docs/defeitos-do-python.md`.)
        print("== relógio: pausa antes dos casos de borda (F6) ==")
        first, second, *_ = list(tokens)
        await say(first, {"type": "PROPOSE_OVERRIDE", "family": "pause", "client_action_id": "z1"})
        await say(second, {"type": "VOTE_OVERRIDE", "proposal_id": proposals[second], "approve": True})

    # Casos de borda do protocolo, gravados na mesma sessão.
    first = next(iter(tokens))
    for msg in [
        {"type": "GET_VIEW"},
        {"type": "NAO_EXISTE"},
        {"type": "SUBMIT_INPUT", "request_id": "velho", "selection": "CONFIRM"},
        {"type": "ROLLBACK"},
        {"type": "PING", "target": {"kind": "HEX", "hex": {"q": 0, "r": 0, "s": 0}}},
        {"type": "POINTER", "x": 1.5, "z": -2},
    ]:
        await send(first, conns[first], msg)
        await asyncio.sleep(0.2)
    await conns[first].send("isto não é json")
    frames.append({"t": time.time(), "dir": "send", "conn": first, "raw": "isto não é json"})
    await asyncio.sleep(0.2)
    await send("spectator", conns["spectator"], {"type": "PASS_TURN"})
    await asyncio.sleep(0.2)

    print("== substituição de socket (4002) ==")
    ws2 = await connect(f"{WS}/games/{game_id}/ws?token={tokens[first]}", max_size=None)
    await asyncio.sleep(0.5)
    closes = [f for f in frames if f["dir"] == "close"]
    print("fechamentos vistos:", closes)
    await ws2.close()

    if SALA:
        await sala_scenario()
    if TORTA:
        await torta_scenario()

    for ws in conns.values():
        await ws.close()
    for t in tasks:
        t.cancel()

    with open(OUT, "w") as f:
        for fr in frames:
            f.write(json.dumps(fr, separators=(",", ":"), ensure_ascii=False) + "\n")

    print("== tamanhos ==")
    by = {}
    for fr in frames:
        if fr["dir"] != "recv":
            continue
        raw = json.dumps(fr["msg"], separators=(",", ":"), ensure_ascii=False).encode()
        key = (fr["conn"] if fr["conn"] == "spectator" else "jogador", fr["msg"]["type"])
        c = zlib.compressobj(6, zlib.DEFLATED, -15)
        deflated = len(c.compress(raw) + c.flush(zlib.Z_SYNC_FLUSH))
        by.setdefault(key, []).append((fr["bytes"], deflated))
    for key, sizes in sorted(by.items()):
        raws = sorted(s[0] for s in sizes)
        defl = sorted(s[1] for s in sizes)
        print(key, "n", len(sizes), "bytes mediana", raws[len(raws) // 2], "máx", raws[-1],
              "| deflate (mensagem isolada) mediana", defl[len(defl) // 2], "máx", defl[-1])
    types = {}
    # As conexões `torta-*` (`--torta`) são conferidas uma a uma pelo comparador (`check_torta`), fora das somas.
    for fr in frames:
        if fr["dir"] == "recv" and not fr["conn"].startswith("torta-"):
            types[fr["msg"]["type"]] = types.get(fr["msg"]["type"], 0) + 1
    print("tipos recebidos:", types)
    # As conexões `sala-dif-*` são as de entrada que o Rust responde diferente de propósito: o
    # comparador as confere à parte.
    errors = [fr["msg"] for fr in frames
              if fr["dir"] == "recv" and fr["msg"]["type"] == "ERROR" and not fr["conn"].startswith(("sala-dif-", "torta-"))]
    print("erros:", errors)


asyncio.run(main())
