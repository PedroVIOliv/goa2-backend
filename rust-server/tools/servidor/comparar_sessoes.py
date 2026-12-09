"""Compares two sessions recorded by `gravar_sessao.py`: Python's (reference) and Rust's.

Frame by frame, **per connection** (the order between different connections does not count; the one inside each
connection has to match). Only what is in the list of allowed differences passes
(`docs/pesquisa/servidor-rust.md`, section 7); the list is printed at the end, with the count of how many
times each one was used. Any other difference comes out with the path and the two values, and the
command ends with code 1.

Uso:
  python3 tools/servidor/comparar_sessoes.py <python.jsonl> <rust.jsonl> [--sem-visao]
      [--sem-desfazer] [--sondas <python.txt> <rust.txt>]

`--sem-visao`: while the per-player view has not reached Rust (slice F1a), ignores the content of
`view` and what the visibility filter would erase for whoever is not the mover (the values
inside the events' `metadata` that arrive through `STATE_UPDATE` without `client_action_id`). Everything else
has to match: message types and order, the `request_id` pattern, `ACTION_RESULT`, requests to
whoever decides, errors and the events of whoever played.

`--sem-desfazer`: ignores the `can_rollback` key of the requests (serves a server with undo
turned off). Without it, `can_rollback` is compared like any key (presence and position), and the
answer to `ROLLBACK` too.

`--sondas`: also compares the text output of the two probes (REST errors, lists, handshakes).

Game with a clock (`gravar_sessao.py --relogio`, F6): the view's `clock` is checked field by field
(state, who is active, ready, pause, each player's marks); only the times come from each server's
wall clock and hold with tolerance (`CLOCK_TOLERANCE_MS`). After an approved rewind
Python is left without a clock (defect 2 of `docs/defeitos-do-python.md`) and Rust keeps it: that is the allowed
difference "clock after the rewind".
"""

import argparse
import json
import re
import sys
from collections import Counter
from difflib import SequenceMatcher

# Drawn ids: the comparator translates by first appearance, so the pattern has to match.
ID_KEYS = ("request_id", "ping_id", "proposal_id", "token")
# Times.
TIME_KEYS = ("expires_at", "ts", "created_at")
# How much two wall clocks (Python's and Rust's) can disagree on a game clock
# time, in ms: the probe expects the same on each, but each server answers at its own time.
CLOCK_TOLERANCE_MS = 1500

used = Counter()  # how many times each allowed difference was used
exercised = Counter()  # what the comparison saw and matched (it is not a difference: it shows the coverage)
diffs = []  # differences outside the list
translate = {k: ({}, {}) for k in ID_KEYS}  # key -> (python->rust, rust->python)


state = {"rewound": False}  # an approved rewind has already happened on this connection


def allow(name):
    used[name] += 1


def differ(path, a, b, note=""):
    diffs.append((path, a, b, note))


def short(value, n=160):
    text = json.dumps(value, ensure_ascii=False)
    return text if len(text) <= n else text[: n - 3] + "..."


def check_id(path, key, a, b):
    """`a` from Python and `b` from Rust are the same drawn id, by first appearance."""
    py_to_rs, rs_to_py = translate[key]
    if a not in py_to_rs and b not in rs_to_py:
        py_to_rs[a] = b
        rs_to_py[b] = a
        allow(f"{key}: drawn id (translated by first appearance)")
    elif py_to_rs.get(a) == b and rs_to_py.get(b) == a:
        pass
    else:
        differ(path, a, b, f"{key}: the id pattern does not match (already seen as {py_to_rs.get(a)!r})")


def erased(py, rs):
    """What Python's visibility filter erases: `py` is `None` and `rs` has the value."""
    return py is None and rs is not None


def cmp_metadata(path, py, rs):
    """`metadata` of an event seen by someone who did not play: values erased by the filter count."""
    if isinstance(py, dict) and isinstance(rs, dict):
        for k in py.keys() | rs.keys():
            if k not in py or k not in rs:
                differ(f"{path}.{k}", py.get(k, "<absent>"), rs.get(k, "<absent>"), "key on one side only")
            elif k == "token_type" and py[k] == "mine":
                allow("metadata: the filter shows the flipped token as mine")
            else:
                cmp_metadata(f"{path}.{k}", py[k], rs[k])
    elif isinstance(py, list) and isinstance(rs, list):
        if len(py) == len(rs):
            for i, (x, y) in enumerate(zip(py, rs)):
                cmp_metadata(f"{path}[{i}]", x, y)
        elif len(py) < len(rs):
            # The filter compacts card or spell lists: Python's is Rust's without some items.
            it = iter(rs)
            if all(any(cmp_silent(x, y) for y in it) for x in py):
                allow("metadata: card list compacted by the filter")
            else:
                differ(path, py, rs, "different list")
        else:
            differ(path, py, rs, "longer list in Python")
    elif erased(py, rs):
        allow("metadata: value erased (null) by the visibility filter")
    elif py != rs:
        differ(path, py, rs)


def cmp_silent(py, rs):
    if py is None:
        return True
    if isinstance(py, dict) and isinstance(rs, dict):
        return py.keys() == rs.keys() and all(cmp_silent(py[k], rs[k]) for k in py)
    if isinstance(py, list) and isinstance(rs, list):
        return len(py) == len(rs) and all(cmp_silent(x, y) for x, y in zip(py, rs))
    return py == rs


def cmp_clock(path, py, rs):
    """The view's `clock`: everything equal, except the times (tolerance) and the drawn ids."""
    if py is None and rs is None:
        return
    if py is None and isinstance(rs, dict) and state["rewound"]:
        allow("clock after the rewind: Python loses the clock (defect 2), Rust keeps it")
        return
    if not (isinstance(py, dict) and isinstance(rs, dict)):
        differ(path, short(py, 80), short(rs, 80), "clock on one side only")
        return
    exercised["view clocks compared (state, active, ready, pause, players)"] += 1
    if list(py) != list(rs):
        differ(path, list(py), list(rs), "clock keys")
    for k in py:
        if k not in rs:
            continue
        sub, a, b = f"{path}.{k}", py[k], rs[k]
        if k == "server_now_ms":
            allow("clock.server_now_ms: server time")
        elif k == "pause":
            if (a is None) != (b is None) or (a and a.get("requested_by") != b.get("requested_by")):
                differ(sub, a, b)
            elif a:
                allow("clock.pause.since_ms: server time")
        elif k == "active" and isinstance(a, dict) and isinstance(b, dict):
            for key in a.keys() | b.keys():
                if key == "request_id":
                    if isinstance(a.get(key), str) and isinstance(b.get(key), str):
                        check_id(f"{sub}.{key}", "request_id", a[key], b[key])
                    elif a.get(key) != b.get(key):
                        differ(f"{sub}.{key}", a.get(key), b.get(key))
                elif a.get(key) != b.get(key):
                    differ(f"{sub}.{key}", a.get(key), b.get(key))
        elif k == "players" and isinstance(a, dict) and isinstance(b, dict):
            if list(a) != list(b):
                differ(sub, list(a), list(b), "clock players")
            for hero in a.keys() & b.keys():
                for key in a[hero].keys() | b[hero].keys():
                    x, y = a[hero].get(key), b[hero].get(key)
                    if key.endswith("_ms") and isinstance(x, int) and isinstance(y, int):
                        if abs(x - y) > CLOCK_TOLERANCE_MS:
                            differ(f"{sub}.{hero}.{key}", x, y, f"more than {CLOCK_TOLERANCE_MS} ms of difference")
                        else:
                            allow(f"clock: players' times within {CLOCK_TOLERANCE_MS} ms (wall clock)")
                    elif x != y:
                        differ(f"{sub}.{hero}.{key}", x, y)
        elif a != b:
            differ(sub, a, b)


def cmp_value(path, py, rs, ctx):
    if isinstance(py, dict) and isinstance(rs, dict):
        if ctx["sem_desfazer"] and ("can_rollback" in py or "can_rollback" in rs):
            allow("can_rollback: ignored (--sem-desfazer)")
            py = {k: v for k, v in py.items() if k != "can_rollback"}
            rs = {k: v for k, v in rs.items() if k != "can_rollback"}
        elif "can_rollback" in py and "type" in py and "prompt" in py:
            exercised["requests with can_rollback compared (key and position)"] += 1
        if list(py.keys()) != list(rs.keys()):
            if set(py) == set(rs):
                differ(path, list(py), list(rs), "same keys, different order")
            else:
                differ(path, sorted(set(py) - set(rs)), sorted(set(rs) - set(py)), "keys on one side only (Python | Rust)")
        for k in py:
            if k not in rs:
                continue
            sub = f"{path}.{k}"
            if k == "clock" and sub.endswith(".view.clock"):
                cmp_clock(sub, py[k], rs[k])
            elif k in TIME_KEYS:
                allow(f"{k}: tempo")
            elif k in ID_KEYS and isinstance(py[k], str) and isinstance(rs[k], str):
                check_id(sub, k, py[k], rs[k])
            elif k == "id" and ".starting_position.requests[" in path and isinstance(py[k], str):
                # The position swap request: the same `request_id` namespace the client
                # returns in `respond_swap`.
                check_id(sub, "request_id", py[k], rs[k])
            elif k == "view" and ctx["sem_visao"] and ctx["top"]:
                if isinstance(py[k], dict) and isinstance(rs[k], dict):
                    allow("view: content ignored (--sem-visao, F1a)")
                else:
                    differ(sub, short(py[k], 40), short(rs[k], 40), "view has to be an object on both")
            elif k == "events" and ctx["tolerant_events"] and ctx["top"]:
                cmp_events(sub, py[k], rs[k])
            else:
                cmp_value(sub, py[k], rs[k], {**ctx, "top": False})
    elif isinstance(py, list) and isinstance(rs, list):
        if len(py) != len(rs):
            differ(path, f"{len(py)} items", f"{len(rs)} items", "lists of different sizes")
        for i, (x, y) in enumerate(zip(py, rs)):
            cmp_value(f"{path}[{i}]", x, y, {**ctx, "top": False})
    elif type(py) is not type(rs) and not (isinstance(py, (int, float)) and isinstance(rs, (int, float))):
        differ(path, py, rs, "different types")
    elif (
        path.endswith(".ERROR.detail")
        and isinstance(py, str)
        and isinstance(rs, str)
        and py.startswith("1 validation error for InputResponse")
        and rs == "request_id must be a string"
    ):
        # F8: the text of Pydantic's `ValidationError` for a `request_id` that is not text.
        allow("SUBMIT_INPUT: text of Pydantic's ValidationError for a request_id that is not text")
    elif (
        path.endswith(".ERROR.detail")
        and isinstance(py, str)
        and isinstance(rs, str)
        and py.startswith("1 validation error for Hex")
        and rs.startswith("Invalid destination")
    ):
        # F11: the text of Pydantic's `ValidationError` for a `destination` that is not a hex.
        allow("STARTING_POSITION: text of Pydantic's ValidationError for a destination that is not a hex")
    elif path.endswith(".ERROR.detail") and isinstance(py, str) and isinstance(rs, str) and ping_diff(path, py, rs):
        pass
    elif py != rs:
        # A text with drawn ids inside (the `ERROR` for an old `request_id` cites the open
        # request): equal if the rest matches and each id is the same, by first appearance.
        a, b = HEX32.findall(py) if isinstance(py, str) else [], HEX32.findall(rs) if isinstance(rs, str) else []
        if a and len(a) == len(b) and HEX32.sub("<id>", py) == HEX32.sub("<id>", rs):
            for x, y in zip(a, b):
                check_id(path, "request_id", x, y)
        else:
            differ(path, py, rs)


# Batch B, `PING` of a card and of a tile: where the error text differs on purpose (section 7). The status is the same
# (`ERROR`, the connection goes on); the text changes, and only in these cases: Pydantic's `ValidationError` for a hex
# whose sum is not zero, and the integer beyond 64 bits (Python reads it as `int`; `serde_json`, without
# arbitrary precision, reads it as a fractional number, like `1e30`).
PING_DIFFS = (
    ("ping-casa-s-errado", "1 validation error for Hex", "PING hex is not on the board",
     "PING: text of Pydantic's ValidationError for a hex whose sum is not zero"),
    ("ping-casa-enorme", "PING hex is not on the board", "PING hex coordinates must be integers",
     "PING: integer coordinate beyond 64 bits (Rust reads it as a fractional number)"),
    ("ping-indice-enorme", "PING card target is not currently on the table",
     "PING card target zone requires a non-negative index",
     "PING: integer index beyond 64 bits (Rust reads it as a fractional number)"),
)


def ping_diff(path, py, rs):
    """Records and returns `True` if `py` and `rs` are one of the `PING` text differences in the list."""
    for label, py_text, rs_text, note in PING_DIFFS:
        if label in path and py.startswith(py_text) and rs == rs_text:
            allow(note)
            return True
    return False


def cmp_events(path, py, rs):
    """Events received by someone who did not play: everything equal, except what the filter erases in `metadata`."""
    if not (isinstance(py, list) and isinstance(rs, list)) or len(py) != len(rs):
        differ(path, short(py, 60), short(rs, 60), "different event list")
        return
    for i, (x, y) in enumerate(zip(py, rs)):
        if not (isinstance(x, dict) and isinstance(y, dict)) or list(x) != list(y):
            differ(f"{path}[{i}]", short(x, 80), short(y, 80), "event with different keys")
            continue
        for k in x:
            if k == "metadata":
                cmp_metadata(f"{path}[{i}].metadata", x[k], y[k])
            else:
                cmp_value(f"{path}[{i}].{k}", x[k], y[k], {**NO_CTX})


def signature(fr):
    if fr["dir"] == "close":
        return f"close:{fr.get('code')}"
    if "raw" in fr:
        return f"{fr['dir']}:RAW"
    m = fr["msg"]
    extra = f":{m['result_type']}" if m.get("type") == "ACTION_RESULT" else ""
    kind = m.get("type")
    # The room probe sends a `type` that is not text (number, list, object): the signature only shows the text.
    return f"{fr['dir']}:{kind if isinstance(kind, str) or kind is None else 'RAW'}{extra}"


NO_CTX = {"sem_visao": False, "sem_desfazer": False, "tolerant_events": False, "top": False}


def cmp_frame(where, py, rs, sem_visao, sem_desfazer):
    if py["dir"] == "close":
        if (py.get("code"), py.get("reason")) != (rs.get("code"), rs.get("reason")):
            differ(where, (py.get("code"), py.get("reason")), (rs.get("code"), rs.get("reason")), "close")
        return
    if "raw" in py or "raw" in rs:
        if py.get("raw") != rs.get("raw"):
            differ(where, py.get("raw"), rs.get("raw"), "text sent")
        return
    msg_py, msg_rs = py["msg"], rs["msg"]
    if py["dir"] == "send" and msg_py.get("type") == "ROLLBACK":
        exercised["ROLLBACKs sent"] += 1
    # Whoever played receives their own whole events (`client_action_id`); the others, what the
    # filter lets through. The `ACTION_RESULT` is always the author's.
    mine = msg_py.get("type") == "ACTION_RESULT" or "client_action_id" in msg_py
    ctx = {
        "sem_visao": sem_visao,
        "sem_desfazer": sem_desfazer,
        "tolerant_events": sem_visao and msg_py.get("type") == "STATE_UPDATE" and not mine,
        "top": True,
    }
    cmp_value(f"{where}.{msg_py.get('type')}", msg_py, msg_rs, ctx)


# F8, `gravar_sessao.py --sala`: where Rust answers differently from Python **on purpose** (section 7 of the
# design). Each `sala-dif-*` connection is not compared frame by frame: what Rust has to answer
# is here, and what Python did is recorded in the count of the differences used.
SALA_DIF = {
    "sala-dif-nao-objeto-lista": ("ERROR", "Message must be a JSON object"),
    "sala-dif-nao-objeto-nulo": ("ERROR", "Message must be a JSON object"),
    "sala-dif-nao-objeto-numero": ("ERROR", "Message must be a JSON object"),
    "sala-dif-nao-objeto-texto": ("ERROR", "Message must be a JSON object"),
    "sala-dif-espectador-nao-objeto": ("ERROR", "Message must be a JSON object"),
    # Python accepts `NaN` (outside JSON) and a text nested beyond 128 levels; Rust refuses them
    # like any text that is not JSON.
    "sala-dif-tipo-lista": ("ERROR", "Unknown message type: ['a']"),
    "sala-dif-tipo-objeto": ("ERROR", "Unknown message type: {'a': 1}"),
    "sala-dif-nan": ("ERROR", "Invalid JSON"),
    "sala-dif-aninhado-fechado": ("ERROR", "Invalid JSON"),
    # Binary frame with valid JSON: Rust reads it as text, Python drops the connection.
    "sala-dif-binario": ("STATE_UPDATE", None),
}


def check_sala_dif(conn, py, rs):
    kind, detail = SALA_DIF[conn]
    got = [(f["msg"].get("type"), f["msg"].get("detail")) for f in rs if f["dir"] == "recv"]
    if got[1:] != [(kind, detail)]:
        differ(conn, f"{kind}: {detail}", got[1:], "Rust should answer this to the invalid input")
        return
    what = " ".join(signature(f) for f in py[1:]) or "nothing"
    allow(f"invalid input (F8) {conn[len('sala-dif-'):]}: Rust answers {kind}; Python: {what}")


# Final sweep, `gravar_sessao.py --torta`, the answers that Rust treats differently on purpose:
# (1) the message above Rust's cap (`GOA2_MAX_MESSAGE_BYTES`, 64 KiB) closes the connection with 1009; Python (cap of
# 16 MiB) processes it like any malformed answer; (2) `dif-upgrade-carta-lista`: the `card_id` that is not text in the
# `UPGRADE_PHASE` drops Python's connection (`TypeError` in `process_stack`, defect 8) and leaves the game with no step
# to receive an answer; Rust asks again.
TORTA_DIF = {"torta-dif-gigante", "torta-dif-upgrade-carta-lista"}


def check_torta_dif(conn, py, rs):
    what = " ".join(signature(f) for f in py[1:]) or "nothing"
    if conn == "torta-dif-gigante":
        closes = [f for f in rs if f["dir"] == "close"]
        if not closes or closes[-1].get("code") != 1009:
            differ(conn, 1009, [f["dir"] for f in rs], "Rust should close with 1009 a message above the cap")
            return
        allow(f"message above the cap (final sweep): Rust closes with 1009; Python: {what}")
        return
    got = torta_outcome(rs)
    if got != [("ACTION_RESULT", "INPUT_NEEDED"), ("STATE_UPDATE", "UPGRADE_PHASE")]:
        differ(conn, "ACTION_RESULT INPUT_NEEDED + STATE_UPDATE UPGRADE_PHASE", got, "Rust should ask again")
        return
    allow("`card_id` that is not text in the UPGRADE_PHASE (Python defect 8): Python drops the connection and stalls the "
          f"game; Rust asks again. Python: {what}")


LONG_HEX = re.compile(r"[0-9a-f]{32,}")  # the drawn `request_id`, and the `corpo-request-id-comprido` (repeated)


def torta_outcome(frames):
    """What the server did with the malformed message (the connection's first send), without the drawn ids."""
    sent, out = False, []
    for f in frames:
        if f["dir"] == "send":
            if sent:
                break
            sent = True
        elif sent and f["dir"] == "close":
            out.append(("close", f.get("code")))
        elif sent:
            m = f["msg"]
            if m.get("type") == "ERROR":
                detail = LONG_HEX.sub("<id>", m.get("detail", ""))
                if detail.startswith(("1 validation error for InputResponse", "request_id must be a string")):
                    detail = "request_id that is not text"  # the Pydantic text x Rust's (already allowed)
                out.append(("ERROR", detail))
            elif m.get("type") == "ACTION_RESULT":
                out.append(("ACTION_RESULT", m.get("result_type")))
            elif m.get("type") == "STATE_UPDATE":
                out.append(("STATE_UPDATE", (m.get("input_request") or {}).get("type")))
    return out


def check_torta(conn, py, rs):
    """A malformed answer to an open request (`gravar_sessao.py --torta`).

    The table of outputs, not the frames: after the first accepted answer Python has a new `request_id` and
    Rust the old one, so the following connections are not compared by id pattern. It holds: (1) equal on both;
    (2) the intentional difference of the `SUBMIT_INPUT` that the engine does not read (below); (3) when Rust refuses, the view from
    `GET_VIEW` afterwards is the one from before (the state did not move); (4) Rust answers the `GET_VIEW` (the game stays up).
    """
    po, ro = torta_outcome(py), torta_outcome(rs)
    label = conn[len("torta-"):]
    recv = [f["msg"] for f in rs if f["dir"] == "recv"]
    if ro and ro[0][0] == "ERROR":
        views = [m for m in recv if m.get("type") == "STATE_UPDATE"]
        if len(views) < 2 or views[0] != views[-1]:
            differ(conn, "view before == view after", [m.get("type") for m in recv],
                   "Rust refused and the state should stay the same")
    if not [m for m in recv if m.get("type") == "STATE_UPDATE"][-1:]:
        differ(conn, "STATE_UPDATE to the GET_VIEW", [m.get("type") for m in recv], "Rust should have stayed up")
    if po == ro:
        allow(f"malformed answer (final sweep): the same on both ({'; '.join(f'{a} {b}' for a, b in ro) or 'nothing'})")
    elif po[:1] == [("ACTION_RESULT", "INPUT_NEEDED")] and ro == [("ERROR", "Invalid selection")]:
        allow("malformed answer that the engine does not read (final sweep): Python accepts and asks again (new id, "
              "`STATE_UPDATE` to everyone); Rust refuses with ERROR \"Invalid selection\" and the state stays")
    else:
        differ(conn, po, ro, f"malformed answer `{label}`: different outputs")


def load(path):
    by_conn = {}
    for line in open(path, encoding="utf-8"):
        fr = json.loads(line)
        by_conn.setdefault(fr["conn"], []).append(fr)
    return by_conn


def compare_sessions(py_path, rs_path, sem_visao, sem_desfazer):
    py, rs = load(py_path), load(rs_path)
    total = 0
    for conn in sorted(py.keys() | rs.keys()):
        a, b = py.get(conn, []), rs.get(conn, [])
        total += len(a)
        state["rewound"] = False
        family = None
        if conn in SALA_DIF:
            check_sala_dif(conn, a, b)
            continue
        if conn in TORTA_DIF:
            check_torta_dif(conn, a, b)
            continue
        if conn.startswith("torta-") and not conn.startswith("torta-vista-"):
            check_torta(conn, a, b)
            continue
        sig_a, sig_b = [signature(f) for f in a], [signature(f) for f in b]
        if sig_a == sig_b:
            pairs = list(zip(range(len(a)), range(len(b))))
        else:
            pairs = []
            for tag, i1, i2, j1, j2 in SequenceMatcher(None, sig_a, sig_b, autojunk=False).get_opcodes():
                if tag == "equal":
                    pairs += list(zip(range(i1, i2), range(j1, j2)))
                else:
                    differ(f"{conn} frames {i1}..{i2} (Python) x {j1}..{j2} (Rust)", sig_a[i1:i2], sig_b[j1:j2],
                           "different message sequence")
        for i, j in pairs:
            cmp_frame(f"{conn}#{i}", a[i], b[j], sem_visao, sem_desfazer)
            msg = a[i].get("msg") or {}
            if a[i]["dir"] == "recv" and msg.get("type") == "OVERRIDE_PROPOSED":
                family = msg.get("family")
            elif a[i]["dir"] == "recv" and msg.get("type") == "OVERRIDE_RESOLVED" and msg.get("outcome") == "applied":
                state["rewound"] = state["rewound"] or family == "rewind"
    allow("order between different connections: ignored (each connection is compared on its own)")
    return len(py), total


HEX32 = re.compile(r"\b[0-9a-f]{32}\b")
# The text of a destination that is not a hex: Pydantic's (Python) and Rust's (already allowed in the frames).
BAD_DESTINATION = re.compile(r"'detail': '(?:1 validation error for Hex.*?|Invalid destination: [^']*)'\}")
BAD_REQUEST_ID = re.compile(r"'detail': '(?:1 validation error for InputResponse.*?|request_id must be a string)'\}")


def probe_sections(path):
    """Probe lines (`gravar_sessao.py`), per section, without what changes from one run to another."""
    sections, current = {}, None
    for line in open(path, encoding="utf-8"):
        line = line.rstrip("\n")
        if line.startswith("== "):
            current = line
            sections[current] = []
        elif current:
            sections[current].append(line)
    return sections


DETAIL = re.compile(r"'detail': '(.*?)'\}")


def same_but_ping_texts(la, lb):
    """The `errors:` lines of the probe only differ in the `PING` texts of `PING_DIFFS` (item by item, in order).

    The frames were already checked one by one, with the connection's label (`cmp_value`); here the label does not exist,
    so the pair of texts counts. What remains of the line, outside the `detail`s, has to be equal.
    """
    if len(la) != len(lb):
        return False
    for x, y in zip(la, lb):
        if DETAIL.sub("<d>", x) != DETAIL.sub("<d>", y):
            return False
        for a, b in zip(DETAIL.findall(x), DETAIL.findall(y)):
            # `norm` already swapped Pydantic's text for a hex with the marker (`BAD_DESTINATION`).
            a = "1 validation error for Hex" if a == "<destination that is not hex>" else a
            if a != b and not any(a.startswith(p) and b == r for _, p, r, _ in PING_DIFFS):
                return False
    return True


def compare_probes(py_path, rs_path):
    py, rs = probe_sections(py_path), probe_sections(rs_path)

    # The negotiated extension (F9): the probe's library offers `permessage-deflate` like the browser, and
    # Rust has to accept on every connection, like Python. The probe reads the messages already
    # decompressed; what the server answered in the header is in section 7 of the design.
    connected = lambda path: [  # noqa: E731
        ln.rstrip("\n") for ln in open(path, encoding="utf-8") if ln.startswith("connected ")
    ]
    ea, eb = connected(py_path), connected(rs_path)
    if ea != eb:
        differ("probe negotiated extensions", ea, eb, "Rust has to negotiate what Python negotiates")
    elif ea:
        exercised[f"extension negotiated on {len(ea)} connections: {ea[0].split('extensions:')[1].strip()}"] += len(ea)
    key = lambda s, n: next((k for k in s if k.startswith(n)), None)  # noqa: E731

    # REST: the same status and the same body, without the `server` header and without the tokens.
    def rest(lines):
        out = []
        for line in lines:
            line = line.replace("'server': 'uvicorn', ", "").replace(", 'server': 'uvicorn'", "")
            line = re.sub(r" \{[^}]*\} ", " ", line, count=1)  # headers: only the status and the body count
            out.append(re.sub(r'"game_id":"[0-9a-f]{12}"', '"game_id":"<id>"', HEX32.sub("<token>", line)))
        return out

    ka, kb = key(py, "== REST"), key(rs, "== REST")
    ra, rb = rest(py[ka]), rest(rs[kb])
    if len(ra) != len(rb):
        differ("probe REST", len(ra), len(rb), "number of lines")
    for i, (x, y) in enumerate(zip(ra, rb)):
        if x == y:
            continue
        if " /heroes/metadata -> 200" in x or " /drafts/maps -> 200" in x:
            # Heroes and maps not yet ported stay out of the lists: Rust's is Python's
            # without some items, in the same order.
            body_a, body_b = json.loads(x.split(" ", 5)[-1]), json.loads(y.split(" ", 5)[-1])
            it = iter(body_a)
            if all(item in it for item in body_b):
                allow("hero and map lists: only what the engine already ports")
                continue
        differ(f"probe REST line {i + 1}", x[:200], y[:200])
    allow("HTTP headers `date` and `server`, `msg` text of the 422, `game_id` and tokens: outside the comparison")

    # Refused handshakes: in Python, HTTP 403; in Rust, it accepts and closes with 4001, 4003 or 4004.
    # The probe uses a spectator token in the game "other": the token exists, but belongs to another game.
    expected = {"invalid token": 4001, "another game's token": 4003, "no token": 4001}
    lines = rs[key(rs, "== WebSocket")]
    for label, code in expected.items():
        start = next((i for i, ln in enumerate(lines) if ln.startswith(label)), None)
        got = None
        if start is not None:
            got = next((ln for ln in lines[start + 1 : start + 4] if "closed with code" in ln), None)
        if got and f"code {code} " in got:
            allow("invalid link: Python refuses with HTTP 403, Rust accepts and closes with 4001/4003/4004 (decision 3)")
        else:
            differ(f"probe handshake '{label}'", "HTTP 403", got, f"Rust should close with {code}")

    # Socket replacement: the same 4002 close (without the instant).
    sa, sb = key(py, "== socket replacement"), key(rs, "== socket replacement")
    strip = lambda ls: [re.sub(r"'t': [0-9.]+, ", "", ln) for ln in ls]  # noqa: E731
    if strip(py[sa]) != strip(rs[sb]):
        differ("probe 4002", py[sa], rs[sb])

    # The decision history (`--rewind-em`): without ids or times, it has to be identical.
    hist = lambda s: [ln for k in s for ln in s[k] if ln.startswith("history ")]  # noqa: E731
    ha, hb = hist(py), hist(rs)
    if len(ha) != len(hb):
        differ("probe history", len(ha), len(hb), "number of histories")
    for x, y in zip(ha, hb):
        if x == y:
            exercised["equal decision histories (labels, indexes, superseded)"] += 1
        else:
            differ(f"probe {x.split(' -> ')[0]}", x[:300], y[:300])
    for n in ("rewind: decisions in the log", "rewind: decisions in the log after"):
        la = [ln for k in py for ln in py[k] if ln.startswith(n)]
        lb = [ln for k in rs for ln in rs[k] if ln.startswith(n)]
        if la != lb:
            differ(f"probe '{n}'", la, lb)

    # `--relogio`: what the probe did with the clock (who let the deadline expire) has to be equal.
    clock_lines = lambda s: [ln for k in s for ln in s[k] if ln.startswith("clock")]  # noqa: E731
    ca, cb = clock_lines(py), clock_lines(rs)
    if ca != cb:
        differ("probe clock", ca, cb)
    elif ca:
        exercised["equal clock probe lines"] += len(ca)

    # Errors received by the probe and how many decisions were played.
    for n in ("decisions played", "undos requested"):
        la = [ln for k in py for ln in py[k] if ln.startswith(n)]
        lb = [ln for k in rs for ln in rs[k] if ln.startswith(n)]
        if la != lb:
            differ(f"probe '{n}'", la, lb)
    for name in ("errors:",):
        # The drawn ids that the text cites were already checked in the frames (`cmp_value`).
        norm = lambda ln: BAD_REQUEST_ID.sub(  # noqa: E731
            "'detail': '<request_id that is not text>'}",
            BAD_DESTINATION.sub("'detail': '<destination that is not hex>'}", HEX32.sub("<id>", ln)),
        )
        la = [norm(ln) for k in py for ln in py[k] if ln.startswith(name)]
        lb = [norm(ln) for k in rs for ln in rs[k] if ln.startswith(name)]
        if la != lb and not same_but_ping_texts(la, lb):
            differ(f"probe '{name}'", la, lb)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("python_jsonl")
    ap.add_argument("rust_jsonl")
    ap.add_argument("--sem-visao", action="store_true")
    ap.add_argument("--sem-desfazer", action="store_true")
    ap.add_argument("--sondas", nargs=2, metavar=("PYTHON_TXT", "RUST_TXT"))
    args = ap.parse_args()

    conns, frames = compare_sessions(args.python_jsonl, args.rust_jsonl, args.sem_visao, args.sem_desfazer)
    print(f"connections: {conns}; Python frames: {frames}")
    if args.sondas:
        compare_probes(*args.sondas)

    print("\n== allowed differences used (section 7 list) ==")
    for name, n in sorted(used.items()):
        print(f"{n:6d}  {name}")
    print("        on purpose, outside what the probe exercises: a slow client is disconnected; memory caps;")
    print("        compression parameters in the handshake response (no window between messages) and the")
    print("        deflate level (section 7, F9): the probe checks that the extension is negotiated and reads the messages decompressed")
    print("\n== what the comparison exercised ==")
    for name, n in sorted(exercised.items()):
        print(f"{n:6d}  {name}")

    print(f"\n== differences outside the list: {len(diffs)} ==")
    for path, a, b, note in diffs[:40]:
        print(f"- {path}{': ' + note if note else ''}")
        print(f"    python: {short(a)}")
        print(f"    rust:   {short(b)}")
    if len(diffs) > 40:
        print(f"... and {len(diffs) - 40} more")
    sys.exit(1 if diffs else 0)


main()
