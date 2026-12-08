"""Confere as rotas de replay, compartilhamento e relatório de bug do servidor Rust contra o Python.

Os dois servidores sobem com `GOA2_REPLAY_API=1` (`subir_python.py` já deixa os diretórios no
lugar; o Rust usa as variáveis `GOA2_REPLAY_DIR`, `GOA2_SHARE_DIR`, `GOA2_BUG_REPORT_DIR`). O mesmo
log de uma partida acabada (`<dir>/replays/<id>.jsonl`) tem de estar nos dois: aí cada rota de
administração devolve o mesmo conteúdo. Depois, com as partidas vivas de cada servidor
(`jogar_ate_o_fim.py`), confere o link do jogador e os relatórios de bug (status e corpo, sem os
campos que mudam de partida para partida).

Uso (o Python da referência tem o `brotli`):
  $REF/.venv/bin/python tools/servidor/comparar_replays.py --py 8031 --rs 8032 \
      --replay <id da partida acabada> --parcial <id de uma sem vencedor> \
      --vivas-py vivas-py.jsonl --vivas-rs vivas-rs.jsonl [--passo 7]

Com `--so-estado` só as rotas `/replays` rodam (um log sem vencedor, como o das sondas com
`--rollback-a-cada` e `--rewind-em`, que traz `rollback` e `ov_rewind`).

Cada arquivo de `--vivas-*` tem duas linhas de `jogar_ate_o_fim.py`: a partida acabada e a parada
cedo (sem vencedor).

O conteúdo é comparado depois de descomprimir (gzip ou brotli) e de aplicar os patches até a
posição: os bytes dos grupos podem diferir entre os dois (outro compressor), o conteúdo não.
Sai com 1 se alguma conferência diferir.
"""

import argparse
import gzip
import json
import sys
import urllib.error
import urllib.request

import brotli

p = argparse.ArgumentParser()
p.add_argument("--py", type=int, required=True)
p.add_argument("--rs", type=int, required=True)
p.add_argument("--replay", required=True)
p.add_argument("--parcial", default="")
p.add_argument("--vivas-py", default="")
p.add_argument("--vivas-rs", default="")
p.add_argument("--passo", type=int, default=7)
p.add_argument("--so-estado", action="store_true", help="só /replays e /replays/{id}/state (log sem vencedor, com rollback e ov_rewind)")
opts = p.parse_args()
PORTS = {"py": opts.py, "rs": opts.rs}
failures = []


def call(side, method, path, body=None, headers=None):
    data = body.encode() if isinstance(body, str) else body
    req = urllib.request.Request(f"http://127.0.0.1:{PORTS[side]}{path}", data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    for k, v in (headers or {}).items():
        req.add_header(k, v)
    try:
        with urllib.request.urlopen(req) as res:
            return res.status, {k.lower(): v for k, v in res.headers.items()}, res.read()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()


def body_json(raw):
    return json.loads(raw) if raw else None


def check(label, a, b):
    if a == b:
        print("ok  ", label)
        return True
    failures.append(label)
    print("DIFF", label)
    print("   py:", json.dumps(a, ensure_ascii=False)[:600])
    print("   rs:", json.dumps(b, ensure_ascii=False)[:600])
    return False


def both(method, path, body=None, headers=None):
    return call("py", method, path, body, headers), call("rs", method, path, body, headers)


def same(label, method, path, body=None, headers=None, only=None):
    """O mesmo pedido nos dois: status e corpo (ou só as chaves de `only`)."""
    (sp, _, bp), (sr, _, br) = both(method, path, body, headers)
    jp, jr = body_json(bp), body_json(br)
    if only and isinstance(jp, dict) and isinstance(jr, dict):
        jp = {k: jp.get(k) for k in only}
        jr = {k: jr.get(k) for k in only}
    return check(label, (sp, jp), (sr, jr)), jp, jr


def apply_patch(doc, ops):
    def walk(path):
        keys = [] if path == "" else [t.replace("~1", "/").replace("~0", "~") for t in path[1:].split("/")]
        node = doc
        for k in keys[:-1]:
            node = node[int(k)] if isinstance(node, list) else node[k]
        return node, (keys[-1] if keys else None)

    def put(path, value, replace):
        nonlocal doc
        node, k = walk(path)
        if k is None:
            doc = value
        elif isinstance(node, list):
            i = len(node) if k == "-" else int(k)
            if replace:
                node[i] = value
            else:
                node.insert(i, value)
        else:
            node[k] = value

    def take(path):
        node, k = walk(path)
        return node.pop(int(k)) if isinstance(node, list) else node.pop(k)

    for op in ops:
        kind = op["op"]
        if kind in ("add", "replace"):
            put(op["path"], op["value"], kind == "replace")
        elif kind == "remove":
            take(op["path"])
        elif kind == "move":
            put(op["path"], take(op["from"]), False)
        elif kind == "copy":
            node, k = walk(op["from"])
            put(op["path"], json.loads(json.dumps(node[int(k)] if isinstance(node, list) else node[k])), False)
        else:
            raise ValueError(kind)
    return doc


def decode_group(headers, raw):
    enc = headers.get("content-encoding")
    text = brotli.decompress(raw) if enc == "br" else gzip.decompress(raw) if enc == "gzip" else raw
    return json.loads(text)


def shared_position(side, token, index, accept):
    status, headers, raw = call(side, "GET", f"/shared/{token}/state?decision={index}", headers={"Accept-Encoding": accept})
    if status != 200:
        return status, None, headers
    group = decode_group(headers, raw)
    start = group["start"]
    doc = group["keyframe"]
    for ops in group["patches"][: index - start]:
        doc = apply_patch(doc, ops)
    return status, doc, headers


def replays_section():
    rid = opts.replay
    print(f"== replays: {rid} ==")
    (_, _, lp), (_, _, lr) = both("GET", "/replays")
    row = lambda raw: next((r for r in json.loads(raw) if r["game_id"] == rid), None)  # noqa: E731
    rp, rr = row(lp), row(lr)
    check("GET /replays: chaves da linha", sorted(rp or []), sorted(rr or []))
    drop = {"mtime", "created_at", "size_bytes", "modified_at"}
    check(
        "GET /replays: linha (sem as horas e o tamanho)",
        {k: v for k, v in (rp or {}).items() if k not in drop},
        {k: v for k, v in (rr or {}).items() if k not in drop},
    )
    ok, meta, _ = same("GET /replays/{id}", "GET", f"/replays/{rid}")
    total = len(meta["decisions"]) if ok else 0
    positions = sorted({*range(0, total + 1, opts.passo), total})
    for n in positions:
        same(f"GET /replays/{{id}}/state?decision={n}", "GET", f"/replays/{rid}/state?decision={n}")
    same("state sem posição (o fim)", "GET", f"/replays/{rid}/state")
    same("state decision=-5 (preso)", "GET", f"/replays/{rid}/state?decision=-5")
    same("state decision=999999 (preso)", "GET", f"/replays/{rid}/state?decision=999999")
    same("state round=2&turn=2", "GET", f"/replays/{rid}/state?round=2&turn=2")
    same("state round=3", "GET", f"/replays/{rid}/state?round=3")
    same("state decision=abc (422)", "GET", f"/replays/{rid}/state?decision=abc")
    same("state turn=x (422)", "GET", f"/replays/{rid}/state?round=2&turn=x")
    same("GET /replays/nao-existe", "GET", "/replays/nao-existe")
    same("GET /replays/nao-existe/state", "GET", "/replays/nao-existe/state")
    same("POST /replays/nao-existe/share", "POST", "/replays/nao-existe/share")
    same("GET /shared/nada", "GET", "/shared/nada")
    same("GET /shared/nada/state", "GET", "/shared/nada/state")
    same("DELETE /shares/nada", "DELETE", "/shares/nada")
    if opts.parcial:
        same("POST /replays/{parcial}/share (409)", "POST", f"/replays/{opts.parcial}/share")
        same("GET /replays/{parcial}/state", "GET", f"/replays/{opts.parcial}/state")
    return rid, total, positions


def shares_section(rid, total, positions):
    print("== compartilhamento ==")
    made = {}
    for side in ("py", "rs"):
        status, _, raw = call(side, "POST", f"/replays/{rid}/share")
        made[side] = (status, body_json(raw))
    check("POST /replays/{id}/share: status e chaves", (made["py"][0], sorted(made["py"][1])), (made["rs"][0], sorted(made["rs"][1])))
    tokens = {s: made[s][1]["token"] for s in made}
    for side in made:
        check(f"  url de {side}", made[side][1]["url"], f"/shared/{tokens[side]}")
        check(f"  token de {side} tem 43 caracteres", len(tokens[side]), 43)
    again = {s: body_json(call(s, "POST", f"/replays/{rid}/share")[2])["token"] for s in made}
    check("POST de novo devolve o mesmo link (idempotente)", [again[s] == tokens[s] for s in again], [True, True])
    ok, meta_py, meta_rs = None, None, None
    (sp, _, bp), (sr, _, br) = call("py", "GET", f"/shared/{tokens['py']}"), call("rs", "GET", f"/shared/{tokens['rs']}")
    check("GET /shared/{token}: status e conteúdo", (sp, json.loads(bp)), (sr, json.loads(br)))
    # Semente de 128 bits: o texto cru tem de trazer a semente inteira.
    seed = json.loads(bp)["setup"].get("seed")
    check("  semente no texto cru", str(seed) in br.decode(), True)
    for accept in ("br", "gzip"):
        for n in positions:
            sp, dp, hp = shared_position("py", tokens["py"], n, accept)
            sr, dr, hr = shared_position("rs", tokens["rs"], n, accept)
            check(f"/shared/state?decision={n} [{accept}]: conteúdo", (sp, dp), (sr, dr))
            if n in (0, total):
                keep = ("content-encoding", "vary", "cache-control", "x-replay-position")
                check(f"  cabeçalhos em {n} [{accept}]", {k: hp.get(k) for k in keep}, {k: hr.get(k) for k in keep})
    # O conteúdo compartilhado é o do visualizador de administrador.
    direct = body_json(call("rs", "GET", f"/replays/{rid}/state?decision={total}")[2])
    _, doc, _ = shared_position("rs", tokens["rs"], total, "br")
    check("compartilhado no fim == /replays/state no fim (Rust)", doc, direct)
    same_pos = lambda s: shared_position(s, tokens[s], 0, "br")[2]  # noqa: E731
    hp, hr = same_pos("py"), same_pos("rs")
    check("  x-replay-group-start em 0", hp.get("x-replay-group-start"), hr.get("x-replay-group-start"))
    # Por rodada e turno e sem posição.
    for q in ("round=2&turn=1", "round=3", ""):
        label = f"/shared/state?{q}"
        for accept in ("gzip",):
            rp = call("py", "GET", f"/shared/{tokens['py']}/state?{q}", headers={"Accept-Encoding": accept})
            rr = call("rs", "GET", f"/shared/{tokens['rs']}/state?{q}", headers={"Accept-Encoding": accept})
            check(label + ": posição", rp[1].get("x-replay-position"), rr[1].get("x-replay-position"))
    # A lista de links e a revogação.
    (_, _, lp), (_, _, lr) = both("GET", "/shares")
    pick_row = lambda raw, side: next(r for r in json.loads(raw) if r["token"] == tokens[side])  # noqa: E731
    rp, rr = pick_row(lp, "py"), pick_row(lr, "rs")
    check("GET /shares: chaves", sorted(rp), sorted(rr))
    drop = {"token", "created_at", "size_bytes", "groups"}
    check("GET /shares: linha", {k: v for k, v in rp.items() if k not in drop}, {k: v for k, v in rr.items() if k not in drop})
    for side in ("py", "rs"):
        status, _, raw = call(side, "DELETE", f"/shares/{tokens[side]}")
        check(f"DELETE /shares/{{token}} em {side}", (status, raw), (204, b""))
        check(f"  link some em {side}", call(side, "GET", f"/shared/{tokens[side]}")[0], 404)


def live_section():
    if not (opts.vivas_py and opts.vivas_rs):
        return
    print("== partidas vivas: link do jogador e relatórios de bug ==")
    games = {}
    for side, path in (("py", opts.vivas_py), ("rs", opts.vivas_rs)):
        with open(path) as f:
            games[side] = [json.loads(line) for line in f if line.strip()]
    done = {s: games[s][0] for s in games}
    early = {s: games[s][1] for s in games if len(games[s]) > 1}

    def bearer(token):
        return {"Authorization": f"Bearer {token}"}

    first = lambda g: next(iter(g["tokens"].values()))  # noqa: E731
    shape = lambda b: {"keys": sorted(b), "url_ok": b.get("url") == f"/shared/{b.get('token')}"} if isinstance(b, dict) and "token" in b else b  # noqa: E731
    out = {}
    for side in ("py", "rs"):
        g = done[side]
        status, _, raw = call(side, "POST", f"/games/{g['game_id']}/share", headers=bearer(first(g)))
        out[side] = (status, shape(body_json(raw)))
    check("POST /games/{id}/share (partida acabada, jogador)", out["py"], out["rs"])
    for side in ("py", "rs"):
        g = done[side]
        status, _, raw = call(side, "POST", f"/games/{g['game_id']}/share", headers=bearer(g["spectator"]))
        out[side] = (status, body_json(raw))
    check("POST /games/{id}/share (espectador)", out["py"], out["rs"])
    for side in ("py", "rs"):
        g = done[side]
        status, _, raw = call(side, "POST", "/games/ffffffffffff/share", headers=bearer(first(g)))
        out[side] = (status, body_json(raw))
    check("POST /games/outra/share (token de outra partida)", out["py"], out["rs"])
    for side in ("py", "rs"):
        g = done[side]
        status, _, raw = call(side, "POST", f"/games/{g['game_id']}/share")
        out[side] = (status, body_json(raw))
    check("POST /games/{id}/share (sem token)", out["py"], out["rs"])
    if early:
        for side in ("py", "rs"):
            g = early[side]
            status, _, raw = call(side, "POST", f"/games/{g['game_id']}/share", headers=bearer(first(g)))
            out[side] = (status, body_json(raw))
        check("POST /games/{id}/share (sem vencedor, 409)", out["py"], out["rs"])

    # Relatórios de bug na partida parada cedo (a mesma posição nos dois: mesma contagem de decisões).
    src = early or done

    def report(side, body, token=None, raw_body=None):
        g = src[side]
        t = g["tokens"][next(iter(g["tokens"]))] if token is None else token
        status, _, raw = call(side, "POST", f"/games/{g['game_id']}/bug-reports", raw_body if raw_body is not None else json.dumps(body), bearer(t) if t else None)
        return status, body_json(raw)

    def norm(resp):
        status, b = resp
        if status == 201:
            b = {k: v for k, v in b.items() if k not in ("id", "game_id", "created_at")}
            b["id_ok"] = True
        return status, b

    def pair(label, body=None, token=None, raw_body=None, keep=None):
        a, b = norm(report("py", body, token, raw_body)), norm(report("rs", body, token, raw_body))
        if keep:
            a, b = (a[0], {k: a[1].get(k) for k in keep}), (b[0], {k: b[1].get(k) for k in keep})
        check(label, a, b)
        return a, b

    pair("bug-report: título e descrição aparados", {"title": "  Carta sumiu  ", "description": " na rodada 1 "})
    pair("bug-report: só o título", {"title": "x"})
    pair("bug-report: título vazio (422)", {"title": "   "})
    pair("bug-report: sem título (422)", {"description": "x"})
    pair("bug-report: título comprido (422)", {"title": "t" * 121})
    pair("bug-report: descrição comprida (422)", {"title": "t", "description": "d" * 4001})
    pair("bug-report: JSON ruim (422)", raw_body="{nao")
    pair("bug-report: título não é texto (422)", {"title": 3})
    pair("bug-report: sem token (401)", {"title": "x"}, token="")
    pair("bug-report: espectador", {"title": "visto de fora"}, token=src["py"]["spectator"] if src["py"]["spectator"] == src["rs"]["spectator"] else None)

    # A triagem.
    (_, _, lp), (_, _, lr) = both("GET", "/bug-reports")
    lp, lr = json.loads(lp), json.loads(lr)
    mine_p = [r for r in lp if r["game_id"] == src["py"]["game_id"]]
    mine_r = [r for r in lr if r["game_id"] == src["rs"]["game_id"]]
    check("GET /bug-reports: quantos desta partida", len(mine_p), len(mine_r))
    strip = lambda r: {k: v for k, v in r.items() if k not in ("id", "game_id", "created_at", "resolved_at")}  # noqa: E731
    check("GET /bug-reports: do mais novo ao mais velho", [strip(r) for r in mine_p], [strip(r) for r in mine_r])
    check("GET /bug-reports: chaves", sorted(mine_p[0]), sorted(mine_r[0]))
    ids = {"py": mine_p[0]["id"], "rs": mine_r[0]["id"]}
    for label, body in [
        ("PATCH resolved", {"status": "resolved"}),
        ("PATCH open", {"status": "open"}),
        ("PATCH inválido", {"status": "fechado"}),
        ("PATCH sem status", {}),
        ("PATCH lista", [1]),
    ]:
        out = {}
        for side in ("py", "rs"):
            status, _, raw = call(side, "PATCH", f"/bug-reports/{ids[side]}", json.dumps(body))
            b = body_json(raw)
            if status == 200:
                b = {k: v for k, v in b.items() if k not in ("id", "game_id", "created_at", "resolved_at")}
            out[side] = (status, b)
        check(label, out["py"], out["rs"])
    out = {}
    for side in ("py", "rs"):
        status, _, raw = call(side, "PATCH", "/bug-reports/br_nao", json.dumps({"status": "open"}))
        out[side] = (status, body_json(raw))
    check("PATCH de relatório que não existe", out["py"], out["rs"])
    for side in ("py", "rs"):
        status, _, raw = call(side, "DELETE", f"/bug-reports/{ids[side]}")
        out[side] = (status, raw)
    check("DELETE /bug-reports/{id}", out["py"], out["rs"])
    for side in ("py", "rs"):
        status, _, raw = call(side, "DELETE", f"/bug-reports/{ids[side]}")
        out[side] = (status, body_json(raw) and {"detail": body_json(raw)["detail"].replace(ids[side], "ID")})
    check("DELETE de novo (404)", out["py"], out["rs"])
    # Limite por partida: 10 e depois 429.
    last = None
    for n in range(12):
        a, b = norm(report("py", {"title": f"r{n}"})), norm(report("rs", {"title": f"r{n}"}))
        if a[0] != 201 or b[0] != 201:
            last = (a, b)
            break
    check("limite por partida (429 e texto)", last[0] if last else None, last[1] if last else None)


rid, total, positions = replays_section()
if not opts.so_estado:
    shares_section(rid, total, positions)
    live_section()
print()
print("DIFERENÇAS:" if failures else "tudo igual", len(failures) or "")
for f in failures:
    print(" -", f)
sys.exit(1 if failures else 0)
