"""Compares the text output of `gravar_bots.py` in Python (reference) and in Rust.

Each case of the creation table (`POST /games` with a `bots`) must give the same status and the same
body on both servers. `heuristic` and the classic `ismcts` create the game on both (201). What
Rust does not play yet, Python creates (201) and Rust refuses with 400 and the text "... does not play yet":
- `search.artifact` (search with a learned model, slice B11b): intentional difference, listed;
- `search.leaf_mode: "immediate"` (the leaf's immediate edge, slice B11c): **parity open
  item**, counted apart and stated at the end; exits with code 1 if `--sem-pendencia`.
The rest of the output (what the game played) must be equal line by line; the recorded session (frame by
frame) and the logs are checked by `comparar_sessoes.py` and `cruzar_log.py --iguais`.

Usage:
  python3 tools/servidor/comparar_bots.py <python.txt> <rust.txt> [--sem-pendencia]

Exits with code 1 if anything outside the list differs.
"""

import json
import sys
from collections import Counter

TABLE_START = "== REST: bots at creation =="
UNSUPPORTED = "does not play yet"


def read(path):
    lines = open(path, encoding="utf-8").read().splitlines()
    if TABLE_START in lines:
        cut = lines.index(TABLE_START)
        return lines[:cut], lines[cut + 1 :]
    return lines, []


def parse(line):
    name, body, rest = line.split(" | ", 2)
    status, _, text = rest.partition(" ")
    return name, body, int(status), text


def big_int_only(py_text, rs_text):
    """The body is read as `serde_json::Value`, which does not keep an integer above 64 bits: Python
    (integer of any size) answers the violated limit, Rust `int_parsing_size`, in the same
    field."""
    try:
        py, rs = json.loads(py_text)["detail"], json.loads(rs_text)["detail"]
    except (ValueError, KeyError, TypeError):
        return False
    if len(py) != len(rs):
        return False
    for a, b in zip(py, rs):
        if a == b:
            continue
        if not (
            a["loc"] == b["loc"]
            and b["type"] == "int_parsing_size"
            and a["type"] in ("less_than_equal", "greater_than_equal")
        ):
            return False
    return True


def main():
    py_head, py_table = read(sys.argv[1])
    rs_head, rs_table = read(sys.argv[2])
    diffs = []
    allowed = Counter()
    pending = Counter()
    compared = 0

    # The game's part: what the probe printed before the table, line by line (the `game_id` is the
    # same because the seed is the same).
    if len(py_head) != len(rs_head):
        diffs.append(("game lines", len(py_head), len(rs_head)))
    for a, b in zip(py_head, rs_head):
        compared += 1
        if a != b:
            diffs.append(("game line", a, b))

    if len(py_table) != len(rs_table):
        diffs.append(("table cases", len(py_table), len(rs_table)))
    for a, b in zip(py_table, rs_table):
        compared += 1
        if a == b:
            continue
        pname, pbody, pstatus, ptext = parse(a)
        rname, rbody, rstatus, rtext = parse(b)
        if (pname, pbody) != (rname, rbody):
            diffs.append(("case", a, b))
            continue
        if pstatus == 201 and rstatus == 400 and UNSUPPORTED in rtext:
            if "'artifact'" in rtext:
                allowed["search.artifact (B11b, intentional difference): Python creates, Rust answers 400"] += 1
                continue
            if "'immediate'" in rtext:
                pending["leaf_mode 'immediate' (B11c): Python creates, Rust answers 400"] += 1
                continue
        if pstatus == rstatus == 422 and big_int_only(ptext, rtext):
            allowed["integer beyond 64 bits: Python measures the range (less_than_equal), Rust says int_parsing_size"] += 1
            continue
        diffs.append((pname, f"{pstatus} {ptext[:300]}", f"{rstatus} {rtext[:300]}"))

    print(f"{compared} lines compared ({len(py_table)} creation cases)")
    for name, n in allowed.items():
        print(f"  allowed difference ({n}x): {name}")
    for name, n in pending.items():
        print(f"  PARITY OPEN ITEM ({n}x): {name}")
    for d in diffs:
        print("DIFFERENCE:", *d)
    print("OK" if not diffs else f"{len(diffs)} differences")
    sys.exit(1 if diffs or (pending and "--sem-pendencia" in sys.argv) else 0)


main()
