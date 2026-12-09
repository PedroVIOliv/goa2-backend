"""Restarts the server in the middle of the game and records what each player sees before and after (batch B, item 9).

Serves the reference Python server and Rust: the same probe on both, with the same
seed, has to give the same views. The server is brought up and killed from here (the data folder is the
same across restarts), and everything goes through REST, which Python and Rust serve through the same transaction
as the WebSocket commands.

Usage (from the repo root, with the reference's Python):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  python3 tools/servidor/reiniciar.py python 8280 <folder> <output.jsonl> [--relogio]
  python3 tools/servidor/reiniciar.py rust 8281 <folder> <output.jsonl> --semente <Python's>
      [--binario target/release/goa2-server]
  python3 tools/servidor/comparar_rest.py <python.jsonl> <rust.jsonl>

Python's seed comes from the first line of `<folder>/replays/<id>.jsonl` (the script prints it at the
end); Rust receives it through `GOA2_TEST_SEED`.

The script (each `restart` mark is a death and a coming up on the same folder):
 1. the table in planning with one card confirmed and the other not: SIGKILL; the three views;
 2. the other confirms; the resolution walks to an open request: SIGKILL; the three views; whether the request
    kept the same `request_id` (Rust keeps it, Python redoes it: it is the difference the
    comparator accepts, and `matar_e_continuar.py` checks that Rust accepts the earlier id); more
    moves;
 3. on a request that offers `can_rollback`: SIGKILL; `POST /rollback` by whoever answers; the views;
 4. the polite stop (SIGTERM) in the middle of a request; the views and more moves;
 5. the end of the script: the views and the log (the copy of the `<id>.jsonl`, without the time and the engine, stays
    next to the output, `<output>.log`).

With `--relogio` the game is born with a `time_control` of long deadlines (nothing expires during the probe) and
the view carries the clock. The server stays dead `--morto` seconds (5 with `--relogio`, more than the
comparator's tolerance): the clock resumes from where it stopped, without counting the dead time, on both
servers. The absolute instants (`server_now_ms`) advance by that time and by each server's coming up, and
the comparator anchors them again at each restart.

Respects the work PC rule: the server comes up with `taskset -c 4-7,12-15 nice -n 19`.
"""

import argparse
import json
import os
import re
import shlex
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
REF = os.environ.get("GOA2_REF", "/var/www/html/goa2/goa2-backend.wt/ludoroo-ai")

_args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
_args.add_argument("servidor", choices=["python", "rust"])
_args.add_argument("port", type=int)
_args.add_argument("pasta")
_args.add_argument("saida")
_args.add_argument("--semente", type=int, default=0)
_args.add_argument("--binario", default=os.path.join(ROOT, "target/release/goa2-server"))
_args.add_argument("--relogio", action="store_true")
_args.add_argument(
    "--morto",
    type=float,
    default=None,
    help="seconds with the server stopped between the death and the coming up (default: 5 with --relogio, otherwise 0)",
)
opts = _args.parse_args()
if opts.morto is None:
    opts.morto = 5.0 if opts.relogio else 0.0
PORT = opts.port
DIR = os.path.abspath(opts.pasta)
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
    "game_type": "LONG",
    "time_control": TIME_CONTROL if opts.relogio else None,
    "player_names": {},
}
ID_RE = re.compile(r"\b[0-9a-f]{32}\b")

out = open(opts.saida, "w")
seen_ids = {}
counter = 0
GAME = ""
restarts = 0
proc = None


def anon(text):
    """The text with the game id and the drawn ids swapped for marks in the order of appearance.
    After the first restart Python redoes the requests' ids: only the shape counts (`<id>`)."""
    text = text.replace(GAME, "<game>") if GAME else text
    if restarts:
        return ID_RE.sub("<id>", text)

    def swap(m):
        return seen_ids.setdefault(m.group(0), f"<id{len(seen_ids) + 1}>")

    return ID_RE.sub(swap, text)


def start():
    global proc
    os.makedirs(DIR, exist_ok=True)
    log = open(os.path.join(DIR, "server.log"), "ab")
    pin = ["taskset", "-c", "4-7,12-15", "nice", "-n", "19"]
    if opts.servidor == "python":
        env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": f"{REF}/src"}
        # `GOA2_PY_LAUNCH`: the command that brings Python up (the sweep runs the server under `coverage`).
        launch = shlex.split(os.environ.get("GOA2_PY_LAUNCH", f"{REF}/.venv/bin/python"))
        cmd = pin + [*launch, os.path.join(ROOT, "tools/servidor/subir_python.py"), str(PORT), DIR]
        cwd = ROOT
    else:
        env = {
            **os.environ,
            "GOA2_PORT": str(PORT),
            "GOA2_HOST": "127.0.0.1",
            "GOA2_CREATE_LIMIT_PER_HOUR": "1000",
            "GOA2_REPLAY_DIR": os.path.join(DIR, "replays"),
            "GOA2_SAVE_DIR": os.path.join(DIR, "games"),
            "GOA2_LOG_DIR": os.path.join(DIR, "logs"),
            "GOA2_BUG_REPORT_DIR": os.path.join(DIR, "bug_reports"),
            "GOA2_SHARE_DIR": os.path.join(DIR, "shares"),
        }
        if opts.semente:
            env["GOA2_TEST_SEED"] = str(opts.semente)
        cmd = pin + [opts.binario]
        cwd = DIR
    proc = subprocess.Popen(cmd, env=env, cwd=cwd, stdout=log, stderr=log)
    for _ in range(300):
        try:
            urllib.request.urlopen(BASE + "/heroes").read()
            return
        except OSError:
            time.sleep(0.1)
    proc.kill()
    raise RuntimeError("the server did not come up")


def stop(sig):
    """Kills the whole process (`taskset` and `nice` enter through `exec`, so it is just one)."""
    proc.send_signal(sig)
    try:
        proc.wait(timeout=30)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()


def restart(label, sig):
    global restarts
    stop(sig)
    # The dead time does not count in the game's clock (the deadline goes on from where it stopped): with dead time
    # greater than the comparator's tolerance, a server that counted it would be caught.
    time.sleep(opts.morto)
    start()
    restarts += 1
    call(f"{label}: the server came back", "GET", "/heroes")


def http(method, path, body=None, token=None):
    data = json.dumps(body).encode() if body is not None else None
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


def call(label, method, path, token=None, body=None, show=None):
    """A request: records the answer (with anonymous ids) and returns `(status, body read)`."""
    global counter
    status, text = http(method, path, body, token)
    counter += 1
    try:
        parsed = json.loads(text)
    except ValueError:
        parsed = {"_texto": text}
    shown = parsed
    if method == "POST" and path == "/games" and status == 201:
        # The ids and tokens of the creation come from the seed in Rust and from the draw in Python: only the shape counts.
        shown = {
            "game_id": "<game>",
            "player_tokens": [{**p, "token": "<token>"} for p in parsed["player_tokens"]],
            "spectator_token": "<token>",
        }
    if method == "GET" and path == "/heroes":
        # Rust's list is Python's without the heroes it does not port yet; here all that matters is that it came up.
        shown = {"heroes": len(parsed) > 0}
    if show is not None:
        shown = show(parsed)
    line = {
        "n": counter,
        "rotulo": label,
        "metodo": method,
        "caminho": path.replace(GAME, "{id}") if GAME else path,
        "status": status,
        "corpo": json.loads(anon(json.dumps(shown, ensure_ascii=False))),
    }
    out.write(json.dumps(line, ensure_ascii=False) + "\n")
    out.flush()
    return status, parsed


def pick(req, hero_id, i=0):
    """The option `i` of the request (modulo the number of options)."""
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
    raise ValueError(f"request type with no rule: {t}")


def own_hero(view, hero_id):
    for team in view["teams"].values():
        for hero in team["heroes"]:
            if hero["id"] == hero_id:
                return hero
    raise KeyError(hero_id)


def log_text():
    """The game's log without what changes from one coming up to the other (time, engine)."""
    path = os.path.join(DIR, "replays", f"{GAME}.jsonl")
    lines = []
    with open(path) as f:
        for raw in f:
            rec = json.loads(raw)
            for key in ("ts", "created_at", "engine"):
                rec.pop(key, None)
            lines.append(json.dumps(rec, sort_keys=True))
    return "\n".join(lines) + "\n"


def main():
    global GAME
    start()
    _, created = call("create", "POST", "/games", body=NEW)
    GAME = created["game_id"]
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    spectator = created["spectator_token"]
    a, b = "hero_arien", "hero_brogan"
    ta, tb = tokens[a], tokens[b]
    g = f"/games/{GAME}"
    me = {a: ta, b: tb}
    # Who answers each request may change: what counts is the `input_request` that the player themselves sees.

    def views(tag):
        out_ = {}
        for who, token in [("a", ta), ("b", tb), ("espectador", spectator)]:
            _, out_[who] = call(f"sees {who} ({tag})", "GET", g, token=token)
        return out_

    def play_one(i):
        """A decision by whoever can (first `a`, then `b`). Returns what it did."""
        for hero in (a, b):
            _, body = call(f"sees {hero[5:]} to play ({i})", "GET", g, token=me[hero])
            if body.get("winner"):
                return "end"
            request = body.get("input_request")
            mine = own_hero(body["view"], hero)
            if request:
                selection = pick(request, hero, i)
                status, _ = call(f"answers {hero[5:]} ({i})", "POST", g + "/input", token=me[hero],
                                 body={"request_id": request["request_id"], "selection": selection})
                if status == 200:
                    return "respondeu"
            elif body["view"]["phase"] == "PLANNING" and mine["current_turn_card"] is None:
                if mine["hand"]:
                    call(f"plays {hero[5:]} ({i})", "POST", g + "/cards", token=me[hero],
                         body={"card_id": mine["hand"][i % len(mine["hand"])]["id"]})
                else:
                    call(f"passa {hero[5:]} ({i})", "POST", g + "/pass", token=me[hero])
                return "planejou"
        return "parado"

    def open_request(tag):
        for hero in (a, b):
            _, body = call(f"sees {hero[5:]} ({tag})", "GET", g, token=me[hero])
            if body.get("input_request"):
                return hero, body["input_request"]
        return None, None

    if opts.relogio:
        call("a pronto", "POST", g + "/ready", token=ta, body={"ready": True})
        call("b pronto", "POST", g + "/ready", token=tb, body={"ready": True})

    # 1. Planning halfway.
    _, view = call("sees a", "GET", g, token=ta)
    hand = own_hero(view["view"], a)["hand"]
    call("a plays a card", "POST", g + "/cards", token=ta, body={"card_id": hand[0]["id"]})
    views("before restart 1")
    restart("restart 1 (SIGKILL in planning)", signal.SIGKILL)
    views("after restart 1")
    _, view = call("sees b", "GET", g, token=tb)
    hand_b = own_hero(view["view"], b)["hand"]
    call("b plays a card", "POST", g + "/cards", token=tb, body={"card_id": hand_b[1]["id"]})
    call("a undoes", "POST", g + "/uncommit", token=ta)
    call("a plays another card", "POST", g + "/cards", token=ta, body={"card_id": hand[2]["id"]})

    # 2. The resolution up to an open request, and the death with it open.
    i = 0
    while i < 14:
        i += 1
        if play_one(i) == "end":
            break
    hero, request = open_request("open request")
    old_id = request["request_id"] if request else None
    views("before restart 2")
    restart("restart 2 (SIGKILL with an open request)", signal.SIGKILL)
    after = views("after restart 2")
    if hero is not None:
        now = after["a" if hero == a else "b"].get("input_request")
        call("is the request still the same?", "GET", "/heroes",
             show=lambda _: {"mesmo_request_id": bool(now) and now["request_id"] == old_id})
    for _ in range(6):
        i += 1
        if play_one(i) == "end":
            break

    # 3. The undo after the death.
    for _ in range(40):
        i += 1
        hero, request = open_request("looks for can_rollback")
        if request and request.get("can_rollback"):
            break
        if play_one(i) == "end":
            break
    else:
        request = None
    views("before restart 3")
    restart("restart 3 (SIGKILL with undo)", signal.SIGKILL)
    views("after restart 3")
    if request and request.get("can_rollback"):
        call("rollback after the restart", "POST", g + "/rollback", token=me[hero])
        views("after the rollback")
        for _ in range(4):
            i += 1
            if play_one(i) == "end":
                break

    # 4. The polite stop.
    views("before restart 4")
    restart("restart 4 (SIGTERM)", signal.SIGTERM)
    views("after restart 4")
    for _ in range(10):
        i += 1
        if play_one(i) == "end":
            break

    # 5. The end of the script: the views and the log.
    views("at the end")
    stop(signal.SIGTERM)
    with open(opts.saida + ".log", "w") as f:
        f.write(log_text())
    seed_line = open(os.path.join(DIR, "replays", f"{GAME}.jsonl")).readline()
    print("seed:", json.loads(seed_line).get("seed"))
    print(f"{counter} requests recorded in {opts.saida}")


try:
    main()
finally:
    if proc is not None and proc.poll() is None:
        proc.kill()
        proc.wait()
