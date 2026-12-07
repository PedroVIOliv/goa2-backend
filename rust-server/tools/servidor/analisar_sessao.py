"""Lê uma sessão gravada por `gravar_sessao.py` e imprime o que interessa ao servidor.

Ordem das mensagens depois de cada envio, chaves de cada tipo de mensagem (na ordem do fio),
tamanhos da visão, pedidos e eventos vistos, o que muda entre duas visões seguidas, os casos
de borda, e onde há número não inteiro ou texto fora do ASCII (para a paridade byte a byte).

Uso: python3 tools/servidor/analisar_sessao.py <sessao.jsonl>
"""

import json
import sys

frames = [json.loads(line) for line in open(sys.argv[1])]
print("quadros:", len(frames))

# 1. Ordem das mensagens depois de cada envio.
print("\n== ordem depois de cada mutação (10 primeiras) ==")
i = 0
shown = 0
while i < len(frames) and shown < 10:
    fr = frames[i]
    if fr["dir"] == "send":
        j = i + 1
        seq = []
        while j < len(frames) and frames[j]["dir"] != "send":
            if frames[j]["dir"] == "recv":
                m = frames[j]["msg"]
                extra = ""
                if "client_action_id" in m:
                    extra += " cid"
                if m["type"] == "STATE_UPDATE":
                    extra += f" ev={len(m['events'])}" if "events" in m else " sem-events"
                    extra += " ir" if "input_request" in m else ""
                if m["type"] == "ACTION_RESULT":
                    extra += f" {m['result_type']} ev={len(m['events'])}"
                seq.append(f"{frames[j]['conn']}:{m['type']}{extra}")
            j += 1
        print(fr["conn"], fr["msg"].get("type") if "msg" in fr else "RAW", "->", seq)
        shown += 1
    i += 1

# 2. Chaves, na ordem, de cada tipo de mensagem.
print("\n== chaves por tipo de mensagem (na ordem do fio; variantes) ==")
shapes = {}
for fr in frames:
    if fr["dir"] != "recv":
        continue
    m = fr["msg"]
    shapes.setdefault(m["type"], set()).add(tuple(m.keys()))
for t, variants in shapes.items():
    for v in sorted(variants):
        print(t, list(v))

first = next(fr["msg"] for fr in frames if fr["dir"] == "recv" and fr["msg"]["type"] == "STATE_UPDATE")
view = first["view"]
print("\n== visão: chaves ==")
print(list(view.keys()))
sizes = {k: len(json.dumps(v, separators=(",", ":"))) for k, v in view.items()}
print("bytes por chave:", sizes)
print("board:", {k: len(json.dumps(v, separators=(",", ":"))) for k, v in view["board"].items()})
print("tiles:", len(view["board"]["tiles"]), "exemplo:", json.dumps(next(iter(view["board"]["tiles"].items()))))
hero = view["teams"]["RED"]["heroes"][0]
print("herói (dono):", {k: len(json.dumps(v, separators=(",", ":"))) for k, v in hero.items()})

# 3. Pedidos: tipos, prompts e formatos vistos.
print("\n== pedidos vistos ==")
seen = {}
for fr in frames:
    if fr["dir"] != "recv":
        continue
    req = fr["msg"].get("input_request")
    if req:
        key = (req["type"], req["prompt"])
        seen.setdefault(key, req)
for (t, prompt), req in seen.items():
    print(t, "|", prompt, "|", list(req.keys()), "|", json.dumps(req, ensure_ascii=False)[:260])

# 4. Eventos vistos.
print("\n== eventos vistos (por tipo, 1 exemplo) ==")
evs = {}
for fr in frames:
    if fr["dir"] == "recv":
        for ev in fr["msg"].get("events") or []:
            evs.setdefault(ev["event_type"], ev)
for t, ev in evs.items():
    print(t, json.dumps(ev))

# 5. O que muda entre duas STATE_UPDATE seguidas do mesmo jogador.
print("\n== diferença entre visões seguidas do mesmo jogador (chaves de topo que mudaram) ==")
prev = {}
changed = {}
n = 0
for fr in frames:
    if fr["dir"] != "recv" or fr["msg"]["type"] != "STATE_UPDATE":
        continue
    v = fr["msg"]["view"]
    p = prev.get(fr["conn"])
    if p is not None:
        n += 1
        for k in v:
            if v[k] != p.get(k):
                changed[k] = changed.get(k, 0) + 1
        if v["board"] != p["board"]:
            for k in v["board"]:
                if v["board"][k] != p["board"][k]:
                    changed["board." + k] = changed.get("board." + k, 0) + 1
    prev[fr["conn"]] = v
print("pares:", n, changed)

# 6. Casos de borda.
print("\n== casos de borda (últimos envios) ==")
tail = [fr for fr in frames if fr["dir"] in ("send", "close")][-9:]
t0 = tail[0]["t"]
for fr in frames:
    if fr["t"] < t0:
        continue
    if fr["dir"] == "recv":
        m = fr["msg"]
        brief = {k: (v if k != "view" else "...") for k, v in m.items()}
        print("   <-", fr["conn"], json.dumps(brief, ensure_ascii=False)[:300])
    elif fr["dir"] == "send":
        print("->", fr["conn"], json.dumps(fr.get("msg", fr.get("raw")), ensure_ascii=False))
    else:
        print("xx", fr["conn"], fr["code"], fr["reason"])

# 7. Números não inteiros e texto fora do ASCII: onde o JSON do Rust pode sair diferente.
print("\n== números não inteiros (por tipo de mensagem e chave) e textos fora do ASCII ==")
floats = {}
non_ascii = 0


def walk(v, where):
    global non_ascii
    if isinstance(v, float):
        floats[where] = floats.get(where, 0) + 1
    elif isinstance(v, str):
        non_ascii += not v.isascii()
    elif isinstance(v, dict):
        for k, x in v.items():
            walk(x, (where[0], k))
    elif isinstance(v, list):
        for x in v:
            walk(x, where)


for fr in frames:
    if fr["dir"] == "recv":
        walk(fr["msg"], (fr["msg"]["type"], ""))
print("floats:", floats, "| textos fora do ASCII:", non_ascii)
