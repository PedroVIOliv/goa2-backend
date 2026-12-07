"""Sonda um servidor do jogo como um navegador faria e grava a sessão, quadro a quadro.

Serve para o servidor Python de referência (`subir_python.py`) e para o servidor Rust: a
mesma sonda nos dois, com a mesma semente, tem de dar as mesmas mensagens
(`docs/pesquisa/servidor-rust.md`, seção 7).

Uso (o Python da referência tem o `websockets`):
  $REF/.venv/bin/python tools/servidor/gravar_sessao.py <porta> <saida.jsonl> [decisoes]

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

import asyncio
import json
import socket
import sys
import time
import urllib.error
import urllib.request
import zlib

from websockets.asyncio.client import connect
from websockets.exceptions import ConnectionClosed, InvalidStatus

PORT = int(sys.argv[1])
OUT = sys.argv[2]
MAX_DECISIONS = int(sys.argv[3]) if len(sys.argv) > 3 else 60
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


def pick(req, hero_id):
    t = req["type"]
    if t in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN", "SELECT_NUMBER", "SELECT_CARD", "SELECT_HEX"):
        return req["valid_options"][0]
    if t in ("CHOOSE_ACTION", "SELECT_OPTION", "SELECT_CARD_OR_PASS"):
        return req["options"][0]["id"]
    if t == "CONFIRM_PASSIVE":
        return req["options"][0]
    if t == "CHOOSE_ACTOR":
        return req["player_ids"][0]
    if t == "CHOOSE_RESPAWN":
        return (req.get("options") or req.get("valid_hexes"))[0]
    if t == "CHOOSE_RESPAWN_HEX":
        return req["valid_hexes"][0]
    if t == "UPGRADE_PHASE":
        mine = req["players"][hero_id]
        return {"hero_id": hero_id, "card_id": mine["options"][0]["pair"][0]}
    raise ValueError(f"tipo de pedido sem regra: {t}")


def own_hero(view, hero_id):
    for team in view["teams"].values():
        for hero in team["heroes"]:
            if hero["id"] == hero_id:
                return hero
    raise KeyError(hero_id)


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
    ]:
        status, headers, text = http(method, path, body)
        keep = {k: v for k, v in headers.items() if k.lower() in ("content-type", "allow", "retry-after", "server")}
        print(method, path, "->", status, keep, text[:4000])

    status, headers, text = http(
        "POST",
        "/games",
        {
            "map_name": "forgotten_island",
            "red_heroes": ["Arien"],
            "blue_heroes": ["Brogan"],
            "cheats_enabled": False,
            "game_type": "LONG",
            "time_control": None,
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

    async def send(name, ws, msg):
        frames.append({"t": time.time(), "dir": "send", "conn": name, "msg": msg})
        await ws.send(json.dumps(msg))

    async def quiet():
        while time.monotonic() - last_rx[0] < 0.15:
            await asyncio.sleep(0.02)

    conns = {}
    tasks = []
    for name, token in [*tokens.items(), ("spectator", spectator)]:
        ws = await connect(f"{WS}/games/{game_id}/ws?token={token}", max_size=None)
        conns[name] = ws
        print("conectado", name, "extensões:", [type(e).__name__ for e in ws.protocol.extensions])
        tasks.append(asyncio.create_task(reader(name, ws)))
    await asyncio.sleep(0.3)
    await quiet()

    decisions = 0
    n = 0
    while decisions < MAX_DECISIONS:
        acted = False
        for hero_id in tokens:
            st = latest.get(hero_id)
            if st is None or st.get("winner"):
                continue
            req = st.get("input_request")
            view = st["view"]
            n += 1
            if req is not None:
                msg = {"type": "SUBMIT_INPUT", "request_id": req["request_id"], "selection": pick(req, hero_id),
                       "client_action_id": f"a{n}"}
            elif view["phase"] == "PLANNING":
                me = own_hero(view, hero_id)
                if me["current_turn_card"] is not None or not me["hand"]:
                    continue
                msg = {"type": "COMMIT_CARD", "card_id": me["hand"][0]["id"], "client_action_id": f"a{n}"}
            else:
                continue
            latest.pop(hero_id, None)
            last_rx[0] = time.monotonic()
            await send(hero_id, conns[hero_id], msg)
            await quiet()
            decisions += 1
            acted = True
            break
        if not acted:
            break
    print("decisões jogadas:", decisions)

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
    for fr in frames:
        if fr["dir"] == "recv":
            types[fr["msg"]["type"]] = types.get(fr["msg"]["type"], 0) + 1
    print("tipos recebidos:", types)
    errors = [fr["msg"] for fr in frames if fr["dir"] == "recv" and fr["msg"]["type"] == "ERROR"]
    print("erros:", errors)


asyncio.run(main())
