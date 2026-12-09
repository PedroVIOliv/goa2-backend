"""Admin gate and replay routes with a token (batch E of the sweep): Python decides, Rust checks.

The same script on the reference Python server and on Rust, with the same seed, must give the same answers
(`comparar_rest.py` compares the two outputs). The server comes up here with `GOA2_ADMIN_TOKEN=segredo` and without
`GOA2_REPLAY_API`, so every admin route (`/replays`, `/shares`, `/bug-reports`) asks for `Authorization: Bearer segredo`.

Usage (from the repo root; standard library only):
  python3 tools/servidor/sonda_admin.py python 8600 <folder> <output.jsonl>
  python3 tools/servidor/sonda_admin.py rust 8601 <folder> <output.jsonl> --semente <Python's>
  python3 tools/servidor/comparar_rest.py <python.jsonl> <rust.jsonl>

What it records:
- the gate (`require_admin`): no header, wrong token, `Bearer ` empty, the token without the `Bearer ` word, `bearer` in
  lowercase, the right token; on each of the three routers;
- the unknown things behind the gate: a bug report that does not exist (PATCH, DELETE, bad status), a link that does not
  exist, a replay that does not exist;
- the replay of a game played through REST, seen while it grows (`ReplayCursor` kept when the log only grew), going back,
  a round past the end (`index_for_round_turn`) and the 40 other logs that push the cursor cache and the lock cache
  out (`_get_cursor`, `_game_lock`);
- logs that the server did not write (no `setup` header, hero that does not exist, card that is not in hand, a decision
  type that nobody knows): the 422 of the metadata and of the state.

Each line of the output is `{"n", "rotulo", "metodo", "caminho", "status", "corpo"}`; drawn ids become `<id1>`... in order
of appearance, the game's id `<game>`. Respects the work PC's rule: the server comes up with `taskset -c 4-7,12-15 nice -n 19`.
"""

import argparse
import hashlib
import json
import os
import re
import shlex
import shutil
import signal
import subprocess
import sys
import time
import urllib.error
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
REF = os.environ.get("GOA2_REF", "/var/www/html/goa2/goa2-backend.wt/ludoroo-ai")
TOKEN = "segredo"

_args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
_args.add_argument("servidor", choices=["python", "rust"])
_args.add_argument("port", type=int)
_args.add_argument("pasta")
_args.add_argument("saida")
_args.add_argument("--semente", type=int, default=0)
_args.add_argument("--binario", default=os.path.join(ROOT, "target/release/goa2-server"))
opts = _args.parse_args()

PORT = opts.port
DIR = os.path.abspath(opts.pasta)
BASE = f"http://127.0.0.1:{PORT}"
PY = opts.servidor == "python"
ID_RE = re.compile(r"\b[0-9a-f]{32}\b")
out = open(opts.saida, "w")
seen_ids = {}
counter = 0
GAMES = {}
proc = None


def anon(text):
    text = text.replace(DIR, "<dir>")
    for gid, name in GAMES.items():
        text = text.replace(gid, name)

    def swap(m):
        return seen_ids.setdefault(m.group(0), f"<id{len(seen_ids) + 1}>")

    return ID_RE.sub(swap, text)


def start():
    global proc
    os.makedirs(DIR, exist_ok=True)
    log = open(DIR + ".server.log", "ab")
    pin = ["taskset", "-c", "4-7,12-15", "nice", "-n", "19"]
    dirs = {name: os.path.join(DIR, sub) for name, sub in [
        ("GOA2_REPLAY_DIR", "replays"), ("GOA2_SAVE_DIR", "games"), ("GOA2_LOG_DIR", "logs"),
        ("GOA2_BUG_REPORT_DIR", "bug_reports"), ("GOA2_SHARE_DIR", "shares")]}
    env = {k: v for k, v in os.environ.items() if k != "GOA2_REPLAY_API"}
    if PY:
        env.update({"PYTHONHASHSEED": "0", "PYTHONPATH": f"{REF}/src", "GOA2_ADMIN_TOKEN": TOKEN})
        launch = shlex.split(os.environ.get("GOA2_PY_LAUNCH", f"{REF}/.venv/bin/python"))
        cmd = pin + [*launch, os.path.join(ROOT, "tools/servidor/subir_python.py"), str(PORT), DIR]
        cwd = ROOT
    else:
        env.update({"GOA2_PORT": str(PORT), "GOA2_HOST": "127.0.0.1", "GOA2_CREATE_LIMIT_PER_HOUR": "1000",
                    "GOA2_ADMIN_TOKEN": TOKEN, **dirs})
        if opts.semente:
            env["GOA2_TEST_SEED"] = str(opts.semente)
        cmd = pin + [opts.binario]
        cwd = DIR
    proc = subprocess.Popen(cmd, env=env, cwd=cwd, stdout=log, stderr=log)
    for _ in range(300):
        try:
            urllib.request.urlopen(BASE + "/heroes").read()
            return True
        except OSError:
            if proc.poll() is not None:
                return False
            time.sleep(0.1)
    proc.kill()
    return False


def stop(sig):
    if PY and os.environ.get("GOA2_PY_COV"):  # the coverage measurement records before the process dies
        try:
            http("POST", "/_test/cov")
        except Exception:
            pass
    proc.send_signal(sig)
    try:
        proc.wait(timeout=30)
    except subprocess.TimeoutExpired:
        proc.kill()
        proc.wait()


def http(method, path, body=None, token=None, auth=None, raw=None, timeout=120):
    """`token` goes as `Bearer <token>`; `auth` is the whole header value (the gate's odd cases)."""
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    if auth is not None:
        req.add_header("Authorization", auth)
    elif token is not None:
        req.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as res:
            return res.status, res.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()


def note(label, shown):
    global counter
    counter += 1
    line = {"n": counter, "rotulo": label, "metodo": "-", "caminho": "-", "status": 0,
            "corpo": json.loads(anon(json.dumps(shown, ensure_ascii=False)))}
    out.write(json.dumps(line, ensure_ascii=False) + "\n")
    out.flush()


def call(label, method, path, token=None, body=None, auth=None, show=None, quiet=False):
    global counter
    status, text = http(method, path, body, token, auth)
    try:
        parsed = json.loads(text) if text else None
    except ValueError:
        parsed = {"_texto": text[:200]}
    if quiet:
        return status, parsed
    shown = parsed
    if method == "POST" and path == "/games" and status == 201:
        shown = {"game_id": "<game>", "player_tokens": [{**p, "token": "<token>"} for p in parsed["player_tokens"]],
                 "spectator_token": "<token>"}
    if show is not None and status == 200:
        shown = show(parsed)
    counter += 1
    line = {"n": counter, "rotulo": label, "metodo": method, "caminho": anon(path), "status": status,
            "corpo": json.loads(anon(json.dumps(shown, ensure_ascii=False)))}
    out.write(json.dumps(line, ensure_ascii=False) + "\n")
    out.flush()
    return status, parsed


def pick(req, hero_id, i=0):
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


class Game:
    def __init__(self):
        body = {"map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"],
                "cheats_enabled": False, "game_type": "QUICK", "time_control": None, "player_names": {}}
        status, created = call("creates the game", "POST", "/games", body=body)
        self.id = created["game_id"]
        GAMES[self.id] = "<game>"
        self.me = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
        self.path = f"/games/{self.id}"
        self.i = 0

    def step(self):
        self.i += 1
        for hero in ("hero_arien", "hero_brogan"):
            status, body = call("", "GET", self.path, token=self.me[hero], quiet=True)
            if status != 200 or body.get("winner"):
                return False
            request = body.get("input_request")
            mine = own_hero(body["view"], hero)
            if request:
                s, _ = call("", "POST", self.path + "/input", token=self.me[hero], quiet=True,
                            body={"request_id": request["request_id"], "selection": pick(request, hero, self.i)})
                if s == 200:
                    return True
            elif body["view"]["phase"] == "PLANNING" and mine["current_turn_card"] is None and mine["hand"]:
                call("", "POST", self.path + "/cards", token=self.me[hero], quiet=True,
                     body={"card_id": mine["hand"][self.i % len(mine["hand"])]["id"]})
                return True
        return True

    def play(self, n):
        for _ in range(n):
            if not self.step():
                break


def replay_state(body):
    """What matters from `/replays/{id}/state`: the position, the winner and a hash of the whole omniscient view."""
    view = json.dumps(body["view"], sort_keys=True)
    return {"position": body["position"], "winner": body["winner"],
            "view": hashlib.sha1(view.encode()).hexdigest()[:16]}


def replay_meta(body):
    kinds = {}
    for d in body["decisions"]:
        kinds[d["type"]] = kinds.get(d["type"], 0) + 1
    return {"setup": sorted(body["setup"]), "decisions": len(body["decisions"]), "types": kinds}


def gate():
    cases = [("no header", {}), ("wrong token", {"token": "errado"}), ("`Bearer ` with nothing", {"auth": "Bearer "}),
             ("token without the `Bearer ` word", {"auth": TOKEN}), ("`bearer` in lowercase", {"auth": f"bearer {TOKEN}"}),
             ("two spaces after `Bearer`", {"auth": f"Bearer  {TOKEN}"}), ("token plus a letter", {"token": TOKEN + "x"}),
             ("a prefix of the token", {"token": TOKEN[:-1]}), ("the right token", {"token": TOKEN})]
    for path in ("/bug-reports", "/replays", "/shares"):
        for label, how in cases:
            call(f"{path}: {label}", "GET", path, show=lambda b: b, **how)
    for label, method, path, body in [
        ("PATCH a report with no token", "PATCH", "/bug-reports/br_00000001", {"status": "open"}),
        ("DELETE a report with no token", "DELETE", "/bug-reports/br_00000001", None),
        ("DELETE a link with no token", "DELETE", "/shares/nao-existe", None),
        ("replay state with no token", "GET", "/replays/nao-existe/state", None),
        ("replay metadata with no token", "GET", "/replays/nao-existe", None),
        ("minting a link with no token", "POST", "/replays/nao-existe/share", None),
    ]:
        call(label, method, path, body=body)


def unknowns():
    t = TOKEN
    call("PATCH a report that does not exist", "PATCH", "/bug-reports/br_00000001", token=t, body={"status": "open"})
    call("PATCH a report with a status that does not exist", "PATCH", "/bug-reports/br_00000001", token=t, body={"status": "x"})
    call("PATCH a report with no status", "PATCH", "/bug-reports/br_00000001", token=t, body={})
    call("DELETE a report that does not exist", "DELETE", "/bug-reports/br_00000001", token=t)
    call("DELETE a link that does not exist", "DELETE", "/shares/nao-existe", token=t)
    call("replay that does not exist: metadata", "GET", "/replays/nao-existe", token=t)
    call("replay that does not exist: state", "GET", "/replays/nao-existe/state", token=t)
    call("minting a link for a replay that does not exist", "POST", "/replays/nao-existe/share", token=t)


def forged(name, base_header, *lines):
    """A log the server never writes: the real header of the game and decisions that make no sense."""
    path = os.path.join(DIR, "replays", f"{name}.jsonl")
    with open(path, "w") as f:
        if base_header:
            f.write(base_header)
        for line in lines:
            f.write(json.dumps(line) + "\n")


def replays(game):
    t = TOKEN
    g = game.id
    call("the list of replays (the game's one)", "GET", "/replays", token=t,
         show=lambda b: [{"game_id": r["game_id"], "map": r["map"], "red": r["red"], "blue": r["blue"],
                          "num_decisions": r["num_decisions"]} for r in b])
    call("metadata with the game still going", "GET", f"/replays/{g}", token=t, show=replay_meta)
    call("state at decision 2 (a new cursor)", "GET", f"/replays/{g}/state?decision=2", token=t, show=replay_state)
    game.play(6)
    call("metadata after more decisions", "GET", f"/replays/{g}", token=t, show=replay_meta)
    call("state at decision 4 (the log only grew: the cursor is kept)", "GET", f"/replays/{g}/state?decision=4", token=t,
         show=replay_state)
    call("state at the end of the log", "GET", f"/replays/{g}/state", token=t, show=replay_state)
    game.play(6)
    call("state at the end after it grew again", "GET", f"/replays/{g}/state", token=t, show=replay_state)
    call("state at decision 1 (back: rebuilt from the seed)", "GET", f"/replays/{g}/state?decision=1", token=t, show=replay_state)
    call("state at decision 99999 (past the end)", "GET", f"/replays/{g}/state?decision=99999", token=t, show=replay_state)
    call("state at decision -5", "GET", f"/replays/{g}/state?decision=-5", token=t, show=replay_state)
    call("state at the start of round 1", "GET", f"/replays/{g}/state?round=1", token=t, show=replay_state)
    call("state at round 1, turn 2", "GET", f"/replays/{g}/state?round=1&turn=2", token=t, show=replay_state)
    call("state at round 99 (past the end)", "GET", f"/replays/{g}/state?round=99", token=t, show=replay_state)
    call("state with round and turn that are not numbers", "GET", f"/replays/{g}/state?round=x", token=t)
    # A log that is not the game's own, rewritten behind the server's back.
    src = os.path.join(DIR, "replays", f"{g}.jsonl")
    # Forty other logs push the cursor cache (8) and the lock cache (32) out.
    for n in range(1, 41):
        shutil.copy(src, os.path.join(DIR, "replays", f"ev{n:02d}.jsonl"))
    for n in range(1, 41):
        call(f"state of copy {n} (cache of cursors and of locks filling up)", "GET", f"/replays/ev{n:02d}/state?decision=1",
             token=t, show=replay_state)
    call("state of the first copy again (it had been pushed out)", "GET", "/replays/ev01/state?decision=1", token=t, show=replay_state)
    call("state of the game again (it had been pushed out)", "GET", f"/replays/{g}/state?decision=3", token=t, show=replay_state)
    head = open(src).readline()
    forged("ruim-sem-cabecalho", None, {"type": "commit", "hero": "hero_arien", "card": "x", "r": 1, "t": 1})
    forged("ruim-so-comeco", head)
    forged("ruim-heroi", head, {"type": "commit", "hero": "hero_ninguem", "card": "x", "r": 1, "t": 1})
    forged("ruim-carta", head, {"type": "commit", "hero": "hero_arien", "card": "carta_que_nao_existe", "r": 1, "t": 1})
    forged("ruim-tipo", head, {"type": "banana", "hero": "hero_arien", "r": 1, "t": 1})
    forged("ruim-ouro", head, {"type": "cheat_gold", "hero": "hero_ninguem", "amount": 1, "r": 1, "t": 1})
    forged("ruim-ouro-ok", head, {"type": "cheat_gold", "hero": "hero_arien", "amount": 3, "r": 1, "t": 1})
    forged("ruim-passa", head, {"type": "pass", "hero": "hero_arien", "r": 1, "t": 1})
    for name in ("ruim-sem-cabecalho", "ruim-so-comeco", "ruim-heroi", "ruim-carta", "ruim-tipo", "ruim-ouro", "ruim-ouro-ok",
                 "ruim-passa"):
        call(f"{name}: metadata", "GET", f"/replays/{name}", token=t, show=replay_meta)
        call(f"{name}: state", "GET", f"/replays/{name}/state", token=t, show=replay_state)


def main():
    if not start():
        print("the server did not come up", file=sys.stderr)
        sys.exit(1)
    gate()
    unknowns()
    game = Game()
    game.play(8)
    replays(game)
    stop(signal.SIGTERM)
    if GAMES:
        first = next(iter(GAMES))
        try:
            head = open(os.path.join(DIR, "replays", f"{first}.jsonl")).readline()
            print("seed:", json.loads(head).get("seed"))
        except (OSError, ValueError):
            print("seed: (unreadable log)")
    print(f"{counter} lines recorded in {opts.saida}")


try:
    main()
finally:
    if proc is not None and proc.poll() is None:
        proc.kill()
        proc.wait()
