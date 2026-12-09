"""Game finished after the restart, memory unload and disk errors (batch D of the sweep).

The same script on the reference Python server and on Rust, with the same seed, must give the
same answers (`comparar_rest.py` compares the two outputs). Everything goes through REST. The server is
brought up and killed from here; the data folder is the same across restarts.

Usage (from the repo root; standard library only, the reference's Python only brings up its own server):
  python3 tools/servidor/disco.py python 8480 <folder> <output.jsonl> --roteiro acabada
  python3 tools/servidor/disco.py rust 8481 <folder> <output.jsonl> --roteiro acabada --semente <Python's>
  python3 tools/servidor/comparar_rest.py <python.jsonl> <rust.jsonl>

The scripts (`--roteiro`):
- `acabada`: a `QUICK` game played to the `winner`; the three views; the refusals after the end; the
  memory unload (in Python, `unload_idle_finished_games` through the `/_test/unload` test route of
  `subir_python.py`; in Rust, `GOA2_MAX_GAMES=1` and a new game takes the finished one out of memory); the
  views again (the game comes back from disk); SIGKILL and the views; the link; SIGTERM and the views.
- `corrompida`: eight games in progress (one healthy); each one's save file ruined in a
  different way (empty, garbage, truncated, `{}`, list, JSON without the main key, and the whole folder replaced by
  a file); the restart; what each token answers, and the healthy game and a new one carry on.
- `permissao`: the data folders become read-only (chmod 555) in the middle of the game, and then without any
  permission (000) before a restart.
- `cheio`: the data folders on an almost full `tmpfs` (the script redoes itself inside `unshare -Urm`, the free
  space really runs out: `ENOSPC`); the game goes on, and what is left comes back after the restart.

Each line of the output is `{"n", "rotulo", "metodo", "caminho", "status", "corpo"}`; drawn ids become
`<id1>`... in order of appearance, the game's id `<game>` (and `<game-k>` in the others).

Respects the work PC's rule: the server comes up with `taskset -c 4-7,12-15 nice -n 19`.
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
_args.add_argument("--roteiro", required=True, choices=["acabada", "corrompida", "permissao", "cheio"])
_args.add_argument("--semente", type=int, default=0)
_args.add_argument("--binario", default=os.path.join(ROOT, "target/release/goa2-server"))
_args.add_argument("--livre", type=int, default=2048, help="free bytes in the tmpfs of the `cheio` scenario")
_args.add_argument("--arruina-descarregada", action="store_true",
                   help="`acabada` only: ruin the save of the finished game once it is out of memory (batch E)")
_args.add_argument("--reiniciar-cheio", action="store_true",
                   help="`cheio` only: restart once with the disk still full, before freeing it (batch E)")
_args.add_argument("--no-namespace", action="store_true", help=argparse.SUPPRESS)
opts = _args.parse_args()

PORT = opts.port
DIR = os.path.abspath(opts.pasta)
BASE = f"http://127.0.0.1:{PORT}"
PY = opts.servidor == "python"

if opts.roteiro == "cheio" and not opts.no_namespace:
    # The free space really runs out: a small `tmpfs` mounted inside a user namespace (no root). The
    # whole script runs in there, so the restarted server sees the same disk.
    os.makedirs(DIR, exist_ok=True)
    inner = " ".join(shlex.quote(a) for a in [sys.executable, *sys.argv, "--no-namespace"])
    os.execvp("unshare", ["unshare", "-Urm", "sh", "-c",
                          f"mount -t tmpfs -o size=1024k tmpfs {shlex.quote(DIR)} && exec {inner}"])

ID_RE = re.compile(r"\b[0-9a-f]{32}\b")
out = open(opts.saida, "w")
seen_ids = {}
counter = 0
GAMES = {}  # game id -> label (`<game>`, `<game-2>`...)
proc = None


def anon(text):
    for gid, name in GAMES.items():
        text = text.replace(gid, name)

    def swap(m):
        return seen_ids.setdefault(m.group(0), f"<id{len(seen_ids) + 1}>")

    return ID_RE.sub(swap, text)


def server_env():
    dirs = {name: os.path.join(DIR, sub) for name, sub in [
        ("GOA2_REPLAY_DIR", "replays"), ("GOA2_SAVE_DIR", "games"), ("GOA2_LOG_DIR", "logs"),
        ("GOA2_BUG_REPORT_DIR", "bug_reports"), ("GOA2_SHARE_DIR", "shares")]}
    return dirs


def start():
    global proc
    os.makedirs(DIR, exist_ok=True)
    log = open(DIR + ".server.log", "ab")  # outside the folder: in `cheio` it is a tmpfs that disappears
    pin = ["taskset", "-c", "4-7,12-15", "nice", "-n", "19"]
    if PY:
        env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": f"{REF}/src", "GOA2_TEST_UNLOAD": "1"}
        launch = shlex.split(os.environ.get("GOA2_PY_LAUNCH", f"{REF}/.venv/bin/python"))
        cmd = pin + [*launch, os.path.join(ROOT, "tools/servidor/subir_python.py"), str(PORT), DIR]
        cwd = ROOT
    else:
        env = {**os.environ, "GOA2_PORT": str(PORT), "GOA2_HOST": "127.0.0.1",
               "GOA2_CREATE_LIMIT_PER_HOUR": "1000", **server_env()}
        if opts.semente:
            env["GOA2_TEST_SEED"] = str(opts.semente)
        if opts.roteiro == "acabada":
            env["GOA2_MAX_GAMES"] = "1"  # the new game takes the finished one out of memory (Rust's unload)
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
    if PY and os.environ.get("GOA2_PY_COV"):  # the coverage measurement records before the SIGKILL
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


def restart(label, sig):
    stop(sig)
    up = start()
    note(f"{label}: the server came back", {"subiu": up})
    return up


def http(method, path, body=None, token=None, timeout=60):
    data = json.dumps(body).encode() if body is not None else None
    req = urllib.request.Request(BASE + path, data=data, method=method)
    if data is not None:
        req.add_header("Content-Type", "application/json")
    if token is not None:
        req.add_header("Authorization", f"Bearer {token}")
    try:
        with urllib.request.urlopen(req, timeout=timeout) as res:
            return res.status, res.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()
    except OSError as e:  # the server went down in the middle: it is a result, not a probe error
        return 0, json.dumps({"_erro": type(e).__name__})


def note(label, shown):
    """A line without a request (what the script wants to record)."""
    global counter
    counter += 1
    line = {"n": counter, "rotulo": label, "metodo": "-", "caminho": "-", "status": 0,
            "corpo": json.loads(anon(json.dumps(shown, ensure_ascii=False)))}
    out.write(json.dumps(line, ensure_ascii=False) + "\n")
    out.flush()


def call(label, method, path, token=None, body=None, show=None, quiet=False, timeout=60):
    """A request: records the answer (anonymous ids) and returns `(status, body read)`."""
    global counter
    status, text = http(method, path, body, token, timeout)
    try:
        parsed = json.loads(text)
    except ValueError:
        parsed = {"_texto": text[:200]}
    if quiet:
        return status, parsed
    shown = parsed
    if method == "POST" and path == "/games" and status == 201:
        shown = {"game_id": "<game>", "player_tokens": [{**p, "token": "<token>"} for p in parsed["player_tokens"]],
                 "spectator_token": "<token>"}
    if method == "GET" and path == "/heroes":
        shown = {"heroes": isinstance(parsed, list) and len(parsed) > 0}
    if show is not None:
        shown = show(parsed)
    counter += 1
    line = {"n": counter, "rotulo": label, "metodo": method,
            "caminho": anon(path), "status": status,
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


def ws_door(path):
    """What a browser finds at the WebSocket's door: the status of the handshake and, if the upgrade was accepted, the
    code of the close frame that comes right after (Python refuses the handshake with 403; Rust accepts and closes)."""
    import socket

    s = socket.create_connection(("127.0.0.1", PORT), timeout=5)
    s.sendall((f"GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{PORT}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
               "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
    buf = b""
    try:
        while True:
            chunk = s.recv(4096)
            if not chunk:
                break
            buf += chunk
            _, sep, rest = buf.partition(b"\r\n\r\n")
            if sep and (not buf.startswith(b"HTTP/1.1 101") or len(rest) >= 4):
                break
    except OSError:
        pass
    s.close()
    head, _, rest = buf.partition(b"\r\n\r\n")
    status = head.split(b"\r\n")[0].decode(errors="replace").split(" ")
    close = int.from_bytes(rest[2:4], "big") if len(rest) >= 4 and rest[0] & 0x0F == 8 else None
    return {"handshake": status[1] if len(status) > 1 else None, "close_code": close}


def own_hero(view, hero_id):
    for team in view["teams"].values():
        for hero in team["heroes"]:
            if hero["id"] == hero_id:
                return hero
    raise KeyError(hero_id)


class Game:
    """A game created from here: tokens and the game of the two heroes."""

    def __init__(self, name, tipo="QUICK", **extra):
        body = {"map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"],
                "cheats_enabled": True, "game_type": tipo, "time_control": None, "player_names": {}, **extra}
        status, created = call(f"creates {name}", "POST", "/games", body=body)
        self.ok = status == 201
        if not self.ok:
            return
        self.id = created["game_id"]
        GAMES[self.id] = f"<game{'' if not GAMES else '-' + str(len(GAMES) + 1)}>"
        self.me = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
        self.spectator = created["spectator_token"]
        self.path = f"/games/{self.id}"
        self.i = 0

    def view(self, label, who="hero_arien", show=None, quiet=False):
        token = self.spectator if who == "espectador" else self.me[who]
        return call(label, "GET", self.path, token=token, show=show, quiet=quiet)

    def views(self, tag, show=None):
        return {w: self.view(f"sees {w[5:] if w.startswith('hero_') else w} ({tag})", w, show)[1]
                for w in ("hero_arien", "hero_brogan", "espectador")}

    def step(self, quiet=True):
        """A decision by whoever can (first Arien, then Brogan): `fim`, `respondeu`, `planejou` or `parado`."""
        self.i += 1
        for hero in ("hero_arien", "hero_brogan"):
            status, body = self.view("", hero, quiet=True)
            if status != 200:
                return "erro"
            if body.get("winner"):
                return "fim"
            request = body.get("input_request")
            mine = own_hero(body["view"], hero)
            tag = hero[5:]
            if request:
                s, _ = call(f"answers {tag}", "POST", self.path + "/input", token=self.me[hero], quiet=quiet,
                            body={"request_id": request["request_id"], "selection": pick(request, hero, self.i)})
                if s == 200:
                    return "respondeu"
            elif body["view"]["phase"] == "PLANNING" and mine["current_turn_card"] is None:
                if mine["hand"]:
                    call(f"plays {tag}", "POST", self.path + "/cards", token=self.me[hero], quiet=quiet,
                         body={"card_id": mine["hand"][self.i % len(mine["hand"])]["id"]})
                else:
                    call(f"passa {tag}", "POST", self.path + "/pass", token=self.me[hero], quiet=quiet)
                return "planejou"
        return "parado"

    def play(self, n):
        for _ in range(n):
            if self.step() in ("fim", "erro"):
                break

    def play_to_end(self, limit=6000):
        for _ in range(limit):
            r = self.step()
            if r == "fim":
                return True
            if r == "erro":
                return False
        return False


def resume(body):
    """What matters from an answer of `GET /games/{id}` without depending on the seed."""
    if not isinstance(body, dict) or "view" not in body:
        return body
    request = body.get("input_request")
    return {"fase": body["view"]["phase"], "rodada": body["view"]["round"], "turno": body["view"]["turn"],
            "pedido": request and request["type"], "winner": body.get("winner")}


def saves(game):
    """Each server's save file (what the restart reads)."""
    sub = f"{game.id}.json" if PY else f"{game.id}.meta.json"
    return os.path.join(DIR, "games", sub)


def post_end_refusals(g):
    for label, method, sub, token, body in [
        ("plays card after the end", "POST", "/cards", g.me["hero_arien"], {"card_id": "x"}),
        ("passes after the end", "POST", "/pass", g.me["hero_arien"], None),
        ("undoes card after the end", "POST", "/uncommit", g.me["hero_arien"], None),
        ("answers after the end", "POST", "/input", g.me["hero_arien"], {"request_id": "x", "selection": "x"}),
        ("rollback after the end", "POST", "/rollback", g.me["hero_arien"], None),
        ("advance after the end", "POST", "/advance", g.me["hero_arien"], None),
        ("gold after the end", "POST", "/cheats/gold", g.me["hero_arien"], {"hero_id": "hero_arien", "amount": 1}),
        ("ready after the end", "POST", "/ready", g.me["hero_arien"], {"ready": True}),
    ]:
        call(label, method, g.path + sub, token=token, body=body)


def roteiro_acabada():
    g = Game("a")
    chegou = g.play_to_end()
    note("the game reached the end", {"fim": chegou})
    shown = g.views("at the end", resume)
    post_end_refusals(g)
    call("game that does not exist", "GET", "/games/" + "0" * 32, token=g.me["hero_arien"])
    call("no token", "GET", g.path)
    # The memory unload. Python: `unload_idle_finished_games` through a test route (the real routine,
    # without waiting for the idle time). Rust: the cap of one game in memory (`GOA2_MAX_GAMES=1`): creating
    # another game takes the finished one (stopped, without a connection) out of the loaded index.
    if PY:
        _, r = call("descarga", "POST", "/_test/unload", quiet=True)
        print("memory unload (Python): games unloaded =", r.get("unloaded"))
    h = Game("b (pushes the unload in Rust)")
    after = g.views("after the unload", resume)
    note("the views did not change with the unload", {"iguais": after == shown})
    h.view("the new game carries on", "hero_arien", resume)
    restart("restart 1 (SIGKILL with the finished game on disk)", signal.SIGKILL)
    g.views("after restart 1", resume)
    post_end_refusals(g)
    # Python bakes the link by redoing the 1,100 decisions (minutes); Rust, in seconds.
    call("finished game's link", "POST", g.path + "/share", token=g.me["hero_arien"], timeout=900,
         show=lambda b: {"chaves": sorted(b) if isinstance(b, dict) else b})
    call("the other game after the restart", "GET", h.path, token=h.me["hero_arien"], show=resume)
    restart("restart 2 (SIGTERM)", signal.SIGTERM)
    g.views("after restart 2", resume)
    call("creates after the restart", "POST", "/games", body={
        "map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"],
        "cheats_enabled": False, "game_type": "LONG", "time_control": None, "player_names": {}})
    if opts.arruina_descarregada:
        # Batch E: the finished game is out of memory (Python: the test route; Rust: the one that was created
        # pushed it out) and its save is ruined before anyone asks for it: what the next request finds.
        if PY:
            _, r = call("descarga", "POST", "/_test/unload", quiet=True)
            print("memory unload (Python): games unloaded =", r.get("unloaded"))
        estraga(saves(g), "lixo")
        note("the finished game's save was ruined while the game was out of memory", {})
        # The WebSocket is the first to ask: the token still holds (the game is only indexed), the load fails, and
        # the failed load forgets the game, so what comes after finds no token at all.
        note("websocket of the game with the ruined save", ws_door(f"/games/{g.id}/ws?token={g.me['hero_arien']}"))
        call("player asks for the game with the ruined save", "GET", g.path, token=g.me["hero_arien"], show=resume)
        call("the same player asks again", "GET", g.path, token=g.me["hero_arien"], show=resume)
        call("the spectator asks", "GET", g.path, token=g.spectator, show=resume)
        h.view("the other game carries on", "hero_arien", resume)


def estraga(path, how):
    """Ruins the save file. `how` says the way."""
    if how == "vazio":
        open(path, "w").close()
    elif how == "lixo":
        with open(path, "wb") as f:
            f.write(b"\x00\xff\xfe not json at all \x80\x81")
    elif how == "cortado":
        data = open(path, "rb").read()
        with open(path, "wb") as f:
            f.write(data[: len(data) // 2])
    elif how == "objeto-vazio":
        with open(path, "w") as f:
            f.write("{}")
    elif how == "lista":
        with open(path, "w") as f:
            f.write("[]")
    elif how == "sem-chave":
        data = json.load(open(path))
        data.pop("state" if PY else "player_tokens", None)
        with open(path, "w") as f:
            json.dump(data, f)
    elif how == "pasta":
        os.remove(path)
        os.mkdir(path)
    else:
        raise ValueError(how)


def roteiro_corrompida():
    kinds = ["sa", "vazio", "lixo", "cortado", "objeto-vazio", "lista", "sem-chave", "pasta"]
    games = {}
    for k in kinds:
        g = Game(k)
        g.play(6)
        games[k] = g
    stop(signal.SIGTERM)
    for k, g in games.items():
        if k != "sa":
            estraga(saves(g), k)
    up = start()
    note("the server came up with the ruined saves", {"subiu": up})
    if not up:
        return
    files = {k: {"save": os.path.exists(saves(g)),
                 "replay": os.path.exists(os.path.join(DIR, "replays", f"{g.id}.jsonl"))}
             for k, g in games.items()}
    note("each game's files after the start-up (nothing is deleted)", files)
    for k, g in games.items():
        call(f"game `{k}`", "GET", g.path, token=g.me["hero_arien"], show=resume)
        call(f"game `{k}` (spectator)", "GET", g.path, token=g.spectator, show=resume)
    games["sa"].play(4)
    games["sa"].view("the healthy one carries on", "hero_arien", resume)
    n = Game("new after the ruin")
    n.play(4)
    n.view("a nova segue", "hero_arien", resume)
    restart("restart after the ruin (SIGKILL)", signal.SIGKILL)
    for k, g in games.items():
        call(f"game `{k}` after the second restart", "GET", g.path, token=g.me["hero_arien"], show=resume)
    call("the new one after the second restart", "GET", n.path, token=n.me["hero_arien"], show=resume)


def modo(path, mode):
    os.chmod(path, mode)


def roteiro_permissao():
    a = Game("a")
    a.play(6)
    a.views("healthy", resume)
    subs = ["games", "replays", "logs"]
    data = ["games", "replays"]
    # Read only: the game's folders and the files that already exist in them (Rust appends to the
    # existing log, which a folder without write permission does not prevent; a file without write permission does).
    files = [os.path.join(DIR, sub, f) for sub in data for f in os.listdir(os.path.join(DIR, sub))]
    for path in files:
        modo(path, 0o444)
    for sub in data:
        modo(os.path.join(DIR, sub), 0o555)
    note("the folders and data files became read-only", {"modo": "555/444"})
    try:
        a.play(6)
        a.view("the game carries on", "hero_arien", resume)
        b = Game("b with read-only data")
        if b.ok:
            b.play(4)
            b.view("a nova segue", "hero_arien", resume)
            # The log of `b` could not be created: the history has nothing to read (`recorder.path.is_file()` is false).
            call("decision history of the game whose log could not be written", "GET", b.path + "/overrides/history",
                 token=b.me["hero_arien"], show=lambda x: x)
        call("rollback with read-only data", "POST", a.path + "/rollback", token=a.me["hero_arien"])
        call("link with read-only data", "POST", a.path + "/share", token=a.me["hero_arien"],
             show=lambda x: {"chaves": sorted(x) if isinstance(x, dict) else x})
    finally:
        for sub in data:
            modo(os.path.join(DIR, sub), 0o755)
        for path in files:
            modo(path, 0o644)
    note("the data can be written again", {"modo": "755/644"})
    a.play(2)
    here = resume(a.view("", "hero_arien", quiet=True)[1])
    restart("restart with good data (SIGKILL)", signal.SIGKILL)
    _, back = call("game `a` after the restart", "GET", a.path, token=a.me["hero_arien"], show=resume)
    note("game `a` came back at the same point it was at", {"igual": resume(back) == here})
    if b.ok:
        call("game `b` after the restart", "GET", b.path, token=b.me["hero_arien"], show=resume)
    new_game = {"map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"],
                "cheats_enabled": False, "game_type": "LONG", "time_control": None, "player_names": {}}
    # (a) only the game's folders (save and decision log) without permission; (b) all, the log ones too.
    for names in (["games", "replays"], subs):
        for sub in names:
            modo(os.path.join(DIR, sub), 0o000)
        note(f"the folders {'+'.join(names)} were left with no permission at all", {"modo": "000"})
        try:
            restart(f"restart with {'+'.join(names)} without permission (SIGKILL)", signal.SIGKILL)
            call("game `a` with the folders without permission", "GET", a.path, token=a.me["hero_arien"], show=resume)
            call("creates with the folders without permission", "POST", "/games", body=new_game)
        finally:
            for sub in subs:
                modo(os.path.join(DIR, sub), 0o755)
        restart("restart, folders released again (SIGKILL)", signal.SIGKILL)
        call("game `a` with the folders released", "GET", a.path, token=a.me["hero_arien"], show=resume)


def roteiro_cheio():
    # The 1 MiB tmpfs fits Python's whole recording (~150 KB, plus the temporary file). Game
    # `a` starts healthy; then a filler file leaves only `--livre` bytes; it keeps playing with the disk
    # full; the disk is freed WITHOUT restarting (Python writes the whole state on the next move; Rust's
    # log stopped and does not come back); more moves; the restart shows how far each server kept it.
    for sub in ("games", "replays", "logs", "shares", "bug_reports"):
        os.makedirs(os.path.join(DIR, sub), exist_ok=True)
    a = Game("a")
    a.play(4)
    a.views("healthy", resume)
    filler = os.path.join(DIR, "enchimento")
    free = os.statvfs(DIR).f_bavail * os.statvfs(DIR).f_frsize
    with open(filler, "wb") as f:
        f.write(b"\0" * max(0, free - opts.livre))
    note("the disk filled up", {"livre_bytes_aprox": opts.livre})
    a.play(40)
    a.view("the game carries on with the disk full", "hero_arien", resume)
    b = Game("b with the disk full")
    if b.ok:
        b.play(6)
        b.view("a nova segue", "hero_arien", resume)
    call("rollback with the disk full", "POST", a.path + "/rollback", token=a.me["hero_arien"])
    if opts.reiniciar_cheio:
        # Batch E: the restart with the disk still full. The decision log that missed lines (the disk was full
        # when they were written) has to be rewritten from the save, and there is no room for the new file.
        restart("restart with the disk still full (SIGKILL)", signal.SIGKILL)
        call("game `a` after the restart with the disk full", "GET", a.path, token=a.me["hero_arien"], show=resume)
        if b.ok:
            call("game `b` after the restart with the disk full", "GET", b.path, token=b.me["hero_arien"], show=resume)
        # Python goes back to the last whole save and Rust to the last line its log kept: the two stories part here,
        # so what comes after (more moves, the disk freed) is not comparable and the script ends.
        return
    os.remove(filler)
    note("the disk was freed (without restarting)", {})
    a.play(10)
    a.view("the game carries on with the disk freed", "hero_arien", resume)
    here = resume(a.view("", "hero_arien", quiet=True)[1])
    restart("restart with the disk freed (SIGKILL)", signal.SIGKILL)
    _, back = call("game `a` after the restart", "GET", a.path, token=a.me["hero_arien"], show=resume)
    note("game `a` came back at the same point it was at", {"igual": resume(back) == here})
    if b.ok:
        call("game `b` after the restart", "GET", b.path, token=b.me["hero_arien"], show=resume)


def main():
    if not start():
        print("the server did not come up", file=sys.stderr)
        sys.exit(1)
    globals()[f"roteiro_{opts.roteiro}"]()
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
