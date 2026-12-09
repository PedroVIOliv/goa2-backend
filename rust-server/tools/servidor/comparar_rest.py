"""Compares two recordings from `gravar_rest.py` (Python's and Rust's), request by request.

Usage:
  python3 tools/servidor/comparar_rest.py <python.jsonl> <rust.jsonl> [--tolerancia-ms N]

Each request has to give the same status and the same body. The intentional differences (section 7 of
`docs/pesquisa/servidor-rust.md`) are in the `ALLOWED` table: each entry says what Rust answers
in place of what Python answers, and is counted. Any other difference is listed and the exit is 1.

The clock times (`remaining_ms` and relatives) come from each server's wall clock: they hold
within the tolerance of `CLOCK_TOLERANCE_MS`. The two recordings are made one after the other, so the
absolute instants (`server_now_ms`, `deadline_ms`...) come out with the offset between them: the first
pair gives the offset, and the rest holds with it discounted.
"""

import json
import re
import sys
from collections import Counter

CLOCK_TOLERANCE_MS = 3000
# A whole game (`gravar_rest.py --tipo QUICK`) lasts minutes, and Python is much slower than
# Rust: the time spent on each move, and with it each player's clock, drifts apart. For
# this script, `--tolerancia-ms` widens the tolerance; the clock's shape (state, active, ready,
# pause) stays exact.
if "--tolerancia-ms" in sys.argv:
    i = sys.argv.index("--tolerancia-ms")
    CLOCK_TOLERANCE_MS = int(sys.argv[i + 1])
    del sys.argv[i : i + 2]
max_clock_gap = [0]
TIME_KEYS = re.compile(r"(_ms|_at|_seconds)$")
EPOCH_MS = 10**12  # above this, the number is an instant (ms since 1970), not a duration
offset = [None]

# (difference label, function that looks at Python's and Rust's request and says whether it applies)
ALLOWED = []


def allowed(name):
    def wrap(fn):
        ALLOWED.append((name, fn))
        return fn

    return wrap


def without_request_ids(value):
    """The body without the `request_id`s: Python's after a malformed answer is another one, Rust's the same."""
    if isinstance(value, dict):
        return {k: without_request_ids(v) for k, v in value.items() if k != "request_id"}
    if isinstance(value, list):
        return [without_request_ids(v) for v in value]
    return value


@allowed("game and replay folders with no permission, the logs one fine (Jonathan's decision, 2026-12-09): "
         "Python comes up empty and the games vanish (401 `Invalid token`, the creation goes on); Rust does not come up and says which "
         "folder cannot be read. With the logs one also without permission neither comes up")
def sem_permissao_nas_partidas(a, b):
    corpo = b["corpo"] or {}
    return ("games+replays without permission" in a["rotulo"] or "with the folders without permission" in a["rotulo"]) and (
        corpo.get("subiu") is False or corpo.get("_erro") == "URLError")


@allowed("malformed answer that the engine does not read (final sweep): Python accepts and asks again (200, "
         "new `request_id`); Rust refuses with 400 `Invalid selection` and the state stays")
def torta_nao_lida(a, b):
    return (a["rotulo"].startswith("malformed ") and a["metodo"] == "POST" and a["status"] == 200
            and (a["corpo"] or {}).get("result_type") == "INPUT_NEEDED"
            and b["status"] == 400 and b["corpo"] == {"detail": "Invalid selection"})


@allowed("view after a malformed answer (final sweep): the same on both, except the `request_id` (Python "
         "has the new one, Rust the previous one)")
def torta_visao_depois(a, b):
    if not (a["rotulo"].startswith("malformed sees after ") and a["status"] == b["status"]):
        return False
    leafs = []  # with the tolerance of the clock times, as in the rest
    deep(without_request_ids(a["corpo"]), without_request_ids(b["corpo"]), "corpo", leafs)
    return not leafs


@allowed("JSON nested beyond 128 levels (final sweep): Python reads it (and answers by the content or points to the "
         "position of the end); Rust refuses with 422 `json_invalid` \"recursion limit exceeded\" (`serde_json`'s cap, "
         "as `sala-dif-aninhado-*` on the WebSocket)")
def json_aninhado(a, b):
    detail = (b["corpo"] or {}).get("detail")
    error = detail[0].get("ctx", {}).get("error", "") if isinstance(detail, list) and detail else ""
    return a["rotulo"].startswith("nested json") and b["status"] == 422 and error.startswith("recursion limit exceeded")


@allowed("REST body above 2 MiB (final sweep, axum's default cap): Rust answers 413, Python reads it")
def corpo_grande(a, b):
    return a["rotulo"].startswith("3 MB body") and b["status"] == 413


@allowed("log that the server did not write (batch E, `sonda_admin.py`, `ruim-*`): both refuse and fail at the same decision, "
         "with another text. Rust says `decision N (kind) does not replay: ...` and `replay setup is unusable: ...`, and answers "
         "422 to the state of a log with no usable header, where Python answers 400 (and writes the log's path in the text)")
def log_estragado(a, b):
    if not (a["rotulo"].startswith("ruim-") and b["status"] == 422 and a["status"] in (400, 422)):
        return False
    da, db = (a["corpo"] or {}).get("detail"), (b["corpo"] or {}).get("detail")
    if not (isinstance(da, str) and isinstance(db, str)):
        return False
    if da.startswith("Replay reconstruction failed at decision"):
        return da.split(":")[0] == db.split(":")[0]  # the same decision
    return da.startswith("Replay file has no setup header") and db.startswith("replay setup is unusable")


@allowed("restart with the disk still full (batch E, `disco.py --roteiro cheio --reiniciar-cheio`): Python goes back to the "
         "last whole save (the moves the full disk refused are lost with it) and Rust to the last move its log kept, so the game "
         "comes back at the same point or further along in Rust, never behind")
def reinicio_com_disco_cheio(a, b):
    if not (a["rotulo"].startswith("game `a` after the restart with the disk full") and a["status"] == b["status"] == 200):
        return False
    where = lambda r: (r["corpo"]["rodada"], r["corpo"]["turno"])  # noqa: E731
    return where(b) >= where(a)


@allowed("finished game out of memory whose save was ruined (batch E, `disco.py --roteiro acabada --arruina-descarregada`): "
         "Python forgets the game at the failed load (the WebSocket is refused with 403, and from then on the token is "
         "unknown: 401 `Invalid token`); Rust marks it `Broken` with the reason until the server restarts (WebSocket: `ERROR` "
         "and close 1011; REST: 500 with the reason), as for any log that cannot be rebuilt (`servidor-rust.md`, 5.3)")
def save_arruinado_descarregada(a, b):
    ruined = ("websocket of the game with the ruined save", "player asks for the game with the ruined save",
              "the same player asks again", "the spectator asks")
    if a["rotulo"] not in ruined:
        return False
    if a["rotulo"].startswith("websocket"):
        return a["corpo"].get("handshake") == "403" and b["corpo"].get("handshake") == "101"
    return (a["status"] == 401 and a["corpo"] == {"detail": "Invalid token"} and b["status"] == 500
            and "could not be restored from its log" in (b["corpo"] or {}).get("detail", ""))


# Leaves that differ on purpose: (name, path function).
LEAVES = [
    (
        "json_invalid: the text of `ctx.error` comes from each side's JSON library (the position, `loc`, matches)",
        lambda path: path.endswith(".ctx.error") and ".detail[" in path,
    ),
    (
        "restart: the open request's `request_id` survives in Rust; Python redoes it (`reiniciar.py`)",
        lambda path: path == "corpo.mesmo_request_id",
    ),
]
leaf_used = Counter()


def load(path):
    with open(path) as f:
        return [json.loads(line) for line in f]


def short(value, n=240):
    text = json.dumps(value, ensure_ascii=False)
    return text if len(text) <= n else text[: n - 3] + "..."


def deep(py, rs, path, out):
    """Adds to `out` each leaf in which the two sides disagree (times with tolerance)."""
    if isinstance(py, dict) and isinstance(rs, dict):
        for key in list(py) + [k for k in rs if k not in py]:
            if key not in py:
                out.append((f"{path}.{key}", "<ausente>", rs[key]))
            elif key not in rs:
                out.append((f"{path}.{key}", py[key], "<ausente>"))
            else:
                deep(py[key], rs[key], f"{path}.{key}", out)
        # The key order is also part of the answer.
        shared = [k for k in py if k in rs]
        if shared != [k for k in rs if k in py]:
            out.append((f"{path} (key order)", list(py), list(rs)))
    elif isinstance(py, list) and isinstance(rs, list):
        if len(py) != len(rs):
            out.append((f"{path} (size)", len(py), len(rs)))
        for i, (x, y) in enumerate(zip(py, rs)):
            deep(x, y, f"{path}[{i}]", out)
    elif py != rs:
        leaf = path.rsplit(".", 1)[-1]
        both_numbers = all(isinstance(v, (int, float)) and not isinstance(v, bool) for v in (py, rs))
        if both_numbers and TIME_KEYS.search(leaf):
            if py > EPOCH_MS and rs > EPOCH_MS:
                if offset[0] is None:
                    offset[0] = rs - py
                py += offset[0]
            if abs(py - rs) <= CLOCK_TOLERANCE_MS:
                max_clock_gap[0] = max(max_clock_gap[0], abs(py - rs))
                return
        for name, fits in LEAVES:
            if fits(path):
                leaf_used[name] += 1
                return
        out.append((path, py, rs))


def main():
    py, rs = load(sys.argv[1]), load(sys.argv[2])
    used = Counter()
    diffs = []
    if len(py) != len(rs):
        diffs.append(("<file>", f"{len(py)} requests", f"{len(rs)} requests"))
    boot = None
    for a, b in zip(py, rs):
        head = f"#{a['n']} {a['rotulo']} [{a['metodo']} {a['caminho']}]"
        # Each server's start-up takes a while (Python imports the world, Rust does not): the absolute
        # instant after a restart is anchored again; the durations (`*_allowance_ms`) are not.
        m = re.search(r"after restart (\d+)", a["rotulo"])
        if m and m.group(1) != boot:
            boot = m.group(1)
            offset[0] = None
        if (a["rotulo"], a["metodo"], a["caminho"]) != (b["rotulo"], b["metodo"], b["caminho"]):
            diffs.append((head, "the script got out of step", f"{b['rotulo']}"))
            break
        if a["status"] != b["status"]:
            hit = next((n for n, fn in ALLOWED if fn(a, b)), None)
            if hit:
                used[hit] += 1
            else:
                diffs.append((f"{head} status", a["status"], b["status"]))
                diffs.append((f"{head} corpo", short(a["corpo"]), short(b["corpo"])))
            continue
        leafs = []
        deep(a["corpo"], b["corpo"], "corpo", leafs)
        if leafs:
            hit = next((n for n, fn in ALLOWED if fn(a, b)), None)
            if hit:
                used[hit] += 1
                continue
            for path, x, y in leafs[:8]:
                diffs.append((f"{head} {path}", short(x), short(y)))
            if len(leafs) > 8:
                diffs.append((head, f"... and {len(leafs) - 8} more leaves", ""))
    total = len(py)
    print(f"{total} requests compared; {len(diffs)} differences outside the list")
    print(f"  largest distance between two accepted clock times: {max_clock_gap[0]} ms (cap {CLOCK_TOLERANCE_MS} ms)")
    used.update(leaf_used)
    for name, n in sorted(used.items()):
        print(f"  allowed x{n}: {name}")
    for path, x, y in diffs[:60]:
        print(f"DIFFERS {path}\n   python: {x}\n   rust:   {y}")
    if len(diffs) > 60:
        print(f"... and {len(diffs) - 60} more")
    sys.exit(1 if diffs else 0)


main()
