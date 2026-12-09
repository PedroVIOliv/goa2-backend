"""Reads a session recorded by `gravar_sessao.py` and prints what matters to the server.

Order of messages after each send, keys of each message type (in wire order),
view sizes, requests and events seen, what changes between two consecutive views, the edge
cases, and where there is a non-integer number or non-ASCII text (for byte-for-byte parity).

Usage: python3 tools/servidor/analisar_sessao.py <session.jsonl>
"""

import json
import sys

frames = [json.loads(line) for line in open(sys.argv[1])]
print("frames:", len(frames))

# 1. Order of messages after each send.
print("\n== order after each mutation (first 10) ==")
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
                    extra += f" ev={len(m['events'])}" if "events" in m else " no-events"
                    extra += " ir" if "input_request" in m else ""
                if m["type"] == "ACTION_RESULT":
                    extra += f" {m['result_type']} ev={len(m['events'])}"
                seq.append(f"{frames[j]['conn']}:{m['type']}{extra}")
            j += 1
        print(fr["conn"], fr["msg"].get("type") if "msg" in fr else "RAW", "->", seq)
        shown += 1
    i += 1

# 2. Keys, in order, of each message type.
print("\n== keys per message type (in wire order; variants) ==")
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
print("\n== view: keys ==")
print(list(view.keys()))
sizes = {k: len(json.dumps(v, separators=(",", ":"))) for k, v in view.items()}
print("bytes per key:", sizes)
print("board:", {k: len(json.dumps(v, separators=(",", ":"))) for k, v in view["board"].items()})
print("tiles:", len(view["board"]["tiles"]), "example:", json.dumps(next(iter(view["board"]["tiles"].items()))))
hero = view["teams"]["RED"]["heroes"][0]
print("hero (owner):", {k: len(json.dumps(v, separators=(",", ":"))) for k, v in hero.items()})

# 3. Requests: types, prompts and formats seen.
print("\n== requests seen ==")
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

# 4. Events seen.
print("\n== events seen (by type, 1 example) ==")
evs = {}
for fr in frames:
    if fr["dir"] == "recv":
        for ev in fr["msg"].get("events") or []:
            evs.setdefault(ev["event_type"], ev)
for t, ev in evs.items():
    print(t, json.dumps(ev))

# 5. What changes between two consecutive STATE_UPDATEs of the same player.
print("\n== difference between consecutive views of the same player (top-level keys that changed) ==")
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

# 6. Edge cases.
print("\n== edge cases (last sends) ==")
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

# 7. Non-integer numbers and non-ASCII text: where Rust's JSON can come out different.
print("\n== non-integer numbers (per message type and key) and non-ASCII texts ==")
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
print("floats:", floats, "| non-ASCII texts:", non_ascii)
