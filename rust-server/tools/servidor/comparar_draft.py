"""Compares two recordings from `gravar_draft.py`: Python's (reference) and Rust's.

Request by request (REST) and frame by frame **per connection** (WebSocket; the order between
different connections does not count, the one inside each connection has to match). The drawn ids and tokens already
come swapped for labels by the probe; `created_at` comes as `TS`. Only what is in the list of
allowed differences passes (`docs/pesquisa/servidor-rust.md`, section 7): each one is checked on both
sides (Python has to do what the list says it does, and Rust what it says it does), and the
list is printed at the end with the count. Any other difference comes out with the path and the two
values, and the command ends with code 1.

Usage:
  python3 tools/servidor/comparar_draft.py <python.jsonl> <rust.jsonl>
"""

import json
import sys
from collections import Counter

used = Counter()  # how many times each allowed difference was used
seen = Counter()  # what matched, per section (the coverage)
diffs = []

# REST intentional differences: probe mark -> (what Python does, what Rust does).
DIF_REST = {
    "barra-final": (
        lambda e: e["status"] == 200,
        lambda e: e["status"] == 404 and e["resp"] == {"detail": "Not Found"},
    ),
}

CLOSE_SUPERSEDED = ("close", 4002, "Connection superseded by a newer session")
READ_ONLY = (
    "recv",
    {
        "type": "ERROR",
        "detail": 'Draft WS is read-only; mutate via REST. Send {"type": "GET_VIEW"} to refresh.',
    },
)


def differ(where, path, py, rs, note=""):
    diffs.append((where, path, py, rs, note))


def short(value, n=200):
    text = json.dumps(value, ensure_ascii=False)
    return text if len(text) <= n else text[: n - 3] + "..."


def deep(where, path, py, rs):
    """Equal, with the same type and the same key order."""
    if path.endswith(".clock.server_now_ms") and isinstance(py, int) and isinstance(rs, int):
        # The time of each server (as in `comparar_sessoes.py`).
        used["clock.server_now_ms of the created game: each server's time"] += 1
        return
    if isinstance(py, dict) and isinstance(rs, dict):
        if list(py) != list(rs):
            differ(where, path, list(py), list(rs), "keys or key order")
            return
        for key in py:
            deep(where, f"{path}.{key}", py[key], rs[key])
    elif isinstance(py, list) and isinstance(rs, list):
        if len(py) != len(rs):
            differ(where, path, py, rs, "list size")
            return
        for i, (a, b) in enumerate(zip(py, rs)):
            deep(where, f"{path}[{i}]", a, b)
    elif py != rs or type(py) is not type(rs):
        differ(where, path, py, rs)


def load(path):
    with open(path) as f:
        return [json.loads(line) for line in f if line.strip()]


def compare_rest(py_all, rs_all):
    py = [e for e in py_all if e["dir"] == "rest"]
    rs = [e for e in rs_all if e["dir"] == "rest"]
    if len(py) != len(rs):
        differ("rest", "number of requests", len(py), len(rs))
    for i, (a, b) in enumerate(zip(py, rs)):
        where = f"{a['section']} #{i} {a['method']} {a['path']} as {a['as']}"
        head = ("section", "as", "method", "path", "ctype", "req")
        for key in head:
            if a[key] != b[key]:
                differ(where, key, a[key], b[key], "the two sides did not make the same request")
        if a.get("dif") or b.get("dif"):
            tag = a.get("dif")
            ok_py, ok_rs = DIF_REST[tag]
            if ok_py(a) and ok_rs(b):
                used[f"REST {tag}: Python accepts, Rust refuses"] += 1
            else:
                differ(where, "dif " + tag, short(a["resp"]), short(b["resp"]), f"{a['status']} / {b['status']}")
            continue
        seen[a["section"]] += 1
        if a["method"] == "GET" and a["path"] == "/drafts/maps":
            compare_maps(where, a, b)
            continue
        for key in ("status", "resp_ctype"):
            if a[key] != b[key]:
                differ(where, key, a[key], b[key])
        for side in (a, b):
            for item in (side["resp"].get("detail") or []) if isinstance(side["resp"], dict) else []:
                if isinstance(item, dict) and item.get("type") == "json_invalid":
                    # The text of a JSON that cannot be read comes from each side's library (section 7).
                    item["ctx"] = {"error": "<library text>"}
                    if side is a:
                        used["ctx.error of a JSON that is not JSON: the text comes from each side's library"] += 1
        deep(where, "resp", a["resp"], b["resp"])


def compare_maps(where, py, rs):
    """`GET /drafts/maps`: Rust's list is Python's, in the same order."""
    if py["status"] != 200 or rs["status"] != 200:
        differ(where, "status", py["status"], rs["status"])
        return
    if py["resp"] != rs["resp"]:
        differ(where, "resp", py["resp"], rs["resp"], "map list")


def frames(entries):
    """The connections: name -> the list of frames, simplified."""
    out = {}
    for e in entries:
        if e["dir"] in ("rest", "ext"):
            continue
        conn = e["conn"]
        if e["dir"] == "recv":
            frame = ("recv", e["msg"])
        elif e["dir"] == "send":
            frame = ("send", e["msg"])
        elif e["dir"] == "close":
            frame = ("close", e["code"], e["reason"])
        else:
            frame = ("reject", e["status"])
        out.setdefault(conn, []).append(frame)
    return out


def is_state(frame):
    return frame[0] == "recv" and isinstance(frame[1], dict) and frame[1].get("type") == "STATE_UPDATE"


def tail_without_my_close(fr):
    """The frames without the final `close` (the probe's one at the end of the section, which both have)."""
    return fr[:-1] if fr and fr[-1][0] == "close" else fr


def compare_dif_ws(name, py, rs):
    """The `dif-*` connections: what each side has to do (section 7 of the design)."""
    if name in ("dif-sem-token", "dif-token-vazio", "dif-token-ruim", "dif-token-de-outro"):
        close = (
            ("close", 4003, "Token does not match draft")
            if name == "dif-token-de-outro"
            else ("close", 4001, "Invalid token")
        )
        if py == [("reject", 403)] and rs == [close]:
            used[f"WS handshake refused: Python with HTTP 403, Rust with {close[1]}"] += 1
            return
    elif name in ("dif-json-lista", "dif-json-null", "dif-json-texto", "dif-json-numero"):
        # Python lets the connection blow up (it drops with no closing frame, 1006); Rust answers the
        # read-only `ERROR` and the connection goes on.
        if (
            len(py) == 3
            and is_state(py[0])
            and py[2][:2] == ("close", 1006)
            and len(rs) == 4
            and rs[:2] == py[:2]
            and rs[2] == READ_ONLY
            and rs[3][0] == "close"
        ):
            used["WS JSON that is not an object: Python blows up (the connection drops), Rust answers the read-only ERROR"] += 1
            return
    elif name == "dif-nan":
        # Python reads `NaN`; Rust, as real JSON, refuses.
        if (
            len(py) == 4
            and is_state(py[0])
            and is_state(py[2])
            and len(rs) == 4
            and rs[:2] == py[:2]
            and rs[2] == ("recv", {"type": "ERROR", "detail": "Invalid JSON"})
        ):
            used["WS NaN in the JSON: Python reads it, Rust answers Invalid JSON"] += 1
            return
    elif name == "dif-velho":
        # Python leaves the old socket open and mute; Rust closes it with 4002.
        a, b = tail_without_my_close(py), tail_without_my_close(rs)
        if rs and rs[-1] == CLOSE_SUPERSEDED and b == a:
            used["WS same token: Python leaves the old socket open and mute, Rust closes it with 4002"] += 1
            return
    differ(f"ws {name}", "frames", short(py, 400), short(rs, 400), "outside the differences table")


def compare_ws(py_all, rs_all):
    py, rs = frames(py_all), frames(rs_all)
    for name in sorted(py.keys() | rs.keys()):
        if name not in py or name not in rs:
            differ(f"ws {name}", "connection", name in py, name in rs, "on one side only")
            continue
        if name.startswith("dif-") and name != "dif-mesmo-token":
            compare_dif_ws(name, py[name], rs[name])
            continue
        a, b = py[name], rs[name]
        if len(a) != len(b):
            differ(f"ws {name}", "number of frames", len(a), len(b), short(a[-1:]) + " / " + short(b[-1:]))
        for i, (x, y) in enumerate(zip(a, b)):
            where = f"ws {name} frame {i}"
            if x[0] != y[0]:
                differ(where, "type", x[0], y[0])
            else:
                deep(where, "frame", list(x[1:]), list(y[1:]))
        seen[name] += len(a)


def compare_extensions(py_all, rs_all):
    """The extension negotiated on each connection (F9): the probe offers `permessage-deflate` like the
    browser and Rust has to accept where Python accepts. The messages arrive decompressed."""
    # The `dif-*` connections are the ones refused at the handshake: Python answers HTTP 403 (it does not even
    # become a WebSocket, so there is no extension) and Rust accepts the upgrade and closes with 4001/4003/4004.
    ext = lambda entries: [  # noqa: E731
        (e["conn"], e["names"]) for e in entries if e["dir"] == "ext" and not e["conn"].startswith("dif-")
    ]
    a, b = ext(py_all), ext(rs_all)
    if a != b:
        differ("negotiated extensions", "ws", a[:4], b[:4], "Rust has to negotiate what Python negotiates")
    elif a:
        seen[f"extension negotiated on {len(a)} connections: {a[0][1]}"] += len(a)


def main():
    py_all, rs_all = load(sys.argv[1]), load(sys.argv[2])
    compare_rest(py_all, rs_all)
    compare_extensions(py_all, rs_all)
    compare_ws(py_all, rs_all)
    print("Checked (REST requests per section; WebSocket frames per connection):")
    for key, n in seen.items():
        print(f"  {n:5d}  {key}")
    print("\nIntentional differences used (section 7):")
    for key, n in used.items():
        print(f"  {n:5d}  {key}")
    if diffs:
        print(f"\n{len(diffs)} DIFFERENCES OUTSIDE THE LIST:")
        for where, path, a, b, note in diffs[:80]:
            print(f"- {where}\n    {path}: python={short(a)} rust={short(b)} {note}")
        if len(diffs) > 80:
            print(f"... and {len(diffs) - 80} more")
        sys.exit(1)
    print("\n0 differences outside the list.")


main()
