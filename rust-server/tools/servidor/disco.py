"""Partida acabada depois do reinício, descarga da memória e erros de disco (lote D da varredura).

O mesmo roteiro no servidor Python de referência e no Rust, com a mesma semente, tem de dar as
mesmas respostas (`comparar_rest.py` compara as duas saídas). Tudo vai pelo REST. O servidor é
subido e morto por aqui; a pasta de dados é a mesma entre os reinícios.

Uso (da raiz do repo; só a biblioteca padrão, o Python da referência só sobe o servidor dele):
  python3 tools/servidor/disco.py python 8480 <pasta> <saida.jsonl> --roteiro acabada
  python3 tools/servidor/disco.py rust 8481 <pasta> <saida.jsonl> --roteiro acabada --semente <a do Python>
  python3 tools/servidor/comparar_rest.py <python.jsonl> <rust.jsonl>

Os roteiros (`--roteiro`):
- `acabada`: uma partida `QUICK` jogada até o `winner`; as três visões; as recusas depois do fim; a
  descarga da memória (no Python, `unload_idle_finished_games` pela rota de teste `/_test/unload` de
  `subir_python.py`; no Rust, `GOA2_MAX_GAMES=1` e uma partida nova tira a acabada da memória); as
  visões de novo (a partida volta do disco); SIGKILL e as visões; o link; SIGTERM e as visões.
- `corrompida`: oito partidas em andamento (uma sã); o arquivo de save de cada uma estragado de um
  jeito (vazio, lixo, cortado, `{}`, lista, JSON sem a chave principal, e a pasta inteira trocada por
  um arquivo); o reinício; o que cada token responde, e a partida sã e uma nova seguem.
- `permissao`: as pastas de dados viram só leitura (chmod 555) no meio da partida, e depois sem nenhuma
  permissão (000) antes de um reinício.
- `cheio`: as pastas de dados num `tmpfs` quase cheio (o script se refaz dentro de `unshare -Urm`, o
  espaço livre acaba de verdade: `ENOSPC`); a partida segue, e o que sobrou volta depois do reinício.

Cada linha da saída é `{"n", "rotulo", "metodo", "caminho", "status", "corpo"}`; ids sorteados viram
`<id1>`... na ordem de aparição, o id da partida `<partida>` (e `<partida-k>` nas outras).

Respeita a regra do PC de trabalho: o servidor sobe com `taskset -c 4-7,12-15 nice -n 19`.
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
_args.add_argument("--livre", type=int, default=2048, help="bytes livres no tmpfs do roteiro `cheio`")
_args.add_argument("--no-namespace", action="store_true", help=argparse.SUPPRESS)
opts = _args.parse_args()

PORT = opts.port
DIR = os.path.abspath(opts.pasta)
BASE = f"http://127.0.0.1:{PORT}"
PY = opts.servidor == "python"

if opts.roteiro == "cheio" and not opts.no_namespace:
    # O espaço livre acaba de verdade: um `tmpfs` pequeno montado dentro de um espaço de nomes de
    # usuário (sem root). O roteiro inteiro roda lá dentro, para o servidor reiniciado ver o mesmo disco.
    os.makedirs(DIR, exist_ok=True)
    inner = " ".join(shlex.quote(a) for a in [sys.executable, *sys.argv, "--no-namespace"])
    os.execvp("unshare", ["unshare", "-Urm", "sh", "-c",
                          f"mount -t tmpfs -o size=1024k tmpfs {shlex.quote(DIR)} && exec {inner}"])

ID_RE = re.compile(r"\b[0-9a-f]{32}\b")
out = open(opts.saida, "w")
seen_ids = {}
counter = 0
GAMES = {}  # id da partida -> rótulo (`<partida>`, `<partida-2>`...)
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
    log = open(DIR + ".server.log", "ab")  # fora da pasta: no `cheio` ela é um tmpfs que some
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
            env["GOA2_MAX_GAMES"] = "1"  # a partida nova tira a acabada da memória (a descarga do Rust)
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
    if PY and os.environ.get("GOA2_PY_COV"):  # a medição de cobertura grava antes do SIGKILL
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
    note(f"{label}: o servidor voltou", {"subiu": up})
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
    except OSError as e:  # o servidor caiu no meio: é um resultado, não um erro da sonda
        return 0, json.dumps({"_erro": type(e).__name__})


def note(label, shown):
    """Uma linha sem pedido (o que o roteiro quer registrar)."""
    global counter
    counter += 1
    line = {"n": counter, "rotulo": label, "metodo": "-", "caminho": "-", "status": 0,
            "corpo": json.loads(anon(json.dumps(shown, ensure_ascii=False)))}
    out.write(json.dumps(line, ensure_ascii=False) + "\n")
    out.flush()


def call(label, method, path, token=None, body=None, show=None, quiet=False, timeout=60):
    """Um pedido: grava a resposta (ids anônimos) e devolve `(status, corpo lido)`."""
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
        shown = {"game_id": "<partida>", "player_tokens": [{**p, "token": "<token>"} for p in parsed["player_tokens"]],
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
    raise ValueError(f"tipo de pedido sem regra: {t}")


def own_hero(view, hero_id):
    for team in view["teams"].values():
        for hero in team["heroes"]:
            if hero["id"] == hero_id:
                return hero
    raise KeyError(hero_id)


class Game:
    """Uma partida criada por aqui: tokens e o jogo dos dois heróis."""

    def __init__(self, name, tipo="QUICK", **extra):
        body = {"map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"],
                "cheats_enabled": True, "game_type": tipo, "time_control": None, "player_names": {}, **extra}
        status, created = call(f"cria {name}", "POST", "/games", body=body)
        self.ok = status == 201
        if not self.ok:
            return
        self.id = created["game_id"]
        GAMES[self.id] = f"<partida{'' if not GAMES else '-' + str(len(GAMES) + 1)}>"
        self.me = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
        self.spectator = created["spectator_token"]
        self.path = f"/games/{self.id}"
        self.i = 0

    def view(self, label, who="hero_arien", show=None, quiet=False):
        token = self.spectator if who == "espectador" else self.me[who]
        return call(label, "GET", self.path, token=token, show=show, quiet=quiet)

    def views(self, tag, show=None):
        return {w: self.view(f"vê {w[5:] if w.startswith('hero_') else w} ({tag})", w, show)[1]
                for w in ("hero_arien", "hero_brogan", "espectador")}

    def step(self, quiet=True):
        """Uma decisão de quem pode (primeiro Arien, depois Brogan): `fim`, `respondeu`, `planejou` ou `parado`."""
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
                s, _ = call(f"responde {tag}", "POST", self.path + "/input", token=self.me[hero], quiet=quiet,
                            body={"request_id": request["request_id"], "selection": pick(request, hero, self.i)})
                if s == 200:
                    return "respondeu"
            elif body["view"]["phase"] == "PLANNING" and mine["current_turn_card"] is None:
                if mine["hand"]:
                    call(f"joga {tag}", "POST", self.path + "/cards", token=self.me[hero], quiet=quiet,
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
    """O que importa de uma resposta de `GET /games/{id}` sem depender da semente."""
    if not isinstance(body, dict) or "view" not in body:
        return body
    request = body.get("input_request")
    return {"fase": body["view"]["phase"], "rodada": body["view"]["round"], "turno": body["view"]["turn"],
            "pedido": request and request["type"], "winner": body.get("winner")}


def saves(game):
    """O arquivo de save de cada servidor (o que o reinício lê)."""
    sub = f"{game.id}.json" if PY else f"{game.id}.meta.json"
    return os.path.join(DIR, "games", sub)


def post_end_refusals(g):
    for label, method, sub, token, body in [
        ("joga carta depois do fim", "POST", "/cards", g.me["hero_arien"], {"card_id": "x"}),
        ("passa depois do fim", "POST", "/pass", g.me["hero_arien"], None),
        ("desfaz carta depois do fim", "POST", "/uncommit", g.me["hero_arien"], None),
        ("responde depois do fim", "POST", "/input", g.me["hero_arien"], {"request_id": "x", "selection": "x"}),
        ("rollback depois do fim", "POST", "/rollback", g.me["hero_arien"], None),
        ("advance depois do fim", "POST", "/advance", g.me["hero_arien"], None),
        ("ouro depois do fim", "POST", "/cheats/gold", g.me["hero_arien"], {"hero_id": "hero_arien", "amount": 1}),
        ("pronto depois do fim", "POST", "/ready", g.me["hero_arien"], {"ready": True}),
    ]:
        call(label, method, g.path + sub, token=token, body=body)


def roteiro_acabada():
    g = Game("a")
    chegou = g.play_to_end()
    note("a partida chegou ao fim", {"fim": chegou})
    shown = g.views("no fim", resume)
    post_end_refusals(g)
    call("partida que não existe", "GET", "/games/" + "0" * 32, token=g.me["hero_arien"])
    call("sem token", "GET", g.path)
    # A descarga da memória. Python: `unload_idle_finished_games` por uma rota de teste (a rotina de
    # verdade, sem esperar a hora ociosa). Rust: o teto de uma partida na memória (`GOA2_MAX_GAMES=1`): a
    # criação de outra partida tira a acabada (parada, sem conexão) do índice carregado.
    if PY:
        _, r = call("descarga", "POST", "/_test/unload", quiet=True)
        print("descarga da memória (Python): partidas descarregadas =", r.get("unloaded"))
    h = Game("b (empurra a descarga no Rust)")
    after = g.views("depois da descarga", resume)
    note("as visões não mudaram com a descarga", {"iguais": after == shown})
    h.view("a partida nova segue", "hero_arien", resume)
    restart("reinício 1 (SIGKILL com a partida acabada no disco)", signal.SIGKILL)
    g.views("depois do reinício 1", resume)
    post_end_refusals(g)
    # O Python assa o link refazendo as 1.100 decisões (minutos); o Rust, em segundos.
    call("link da partida acabada", "POST", g.path + "/share", token=g.me["hero_arien"], timeout=900,
         show=lambda b: {"chaves": sorted(b) if isinstance(b, dict) else b})
    call("a outra partida depois do reinício", "GET", h.path, token=h.me["hero_arien"], show=resume)
    restart("reinício 2 (SIGTERM)", signal.SIGTERM)
    g.views("depois do reinício 2", resume)
    call("cria depois do reinício", "POST", "/games", body={
        "map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"],
        "cheats_enabled": False, "game_type": "LONG", "time_control": None, "player_names": {}})


def estraga(path, how):
    """Estraga o arquivo de save. `how` diz o jeito."""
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
    note("o servidor subiu com os saves estragados", {"subiu": up})
    if not up:
        return
    files = {k: {"save": os.path.exists(saves(g)),
                 "replay": os.path.exists(os.path.join(DIR, "replays", f"{g.id}.jsonl"))}
             for k, g in games.items()}
    note("os arquivos de cada partida depois da subida (nada é apagado)", files)
    for k, g in games.items():
        call(f"partida `{k}`", "GET", g.path, token=g.me["hero_arien"], show=resume)
        call(f"partida `{k}` (espectador)", "GET", g.path, token=g.spectator, show=resume)
    games["sa"].play(4)
    games["sa"].view("a sã segue", "hero_arien", resume)
    n = Game("nova depois dos estragos")
    n.play(4)
    n.view("a nova segue", "hero_arien", resume)
    restart("reinício depois dos estragos (SIGKILL)", signal.SIGKILL)
    for k, g in games.items():
        call(f"partida `{k}` depois do segundo reinício", "GET", g.path, token=g.me["hero_arien"], show=resume)
    call("a nova depois do segundo reinício", "GET", n.path, token=n.me["hero_arien"], show=resume)


def modo(path, mode):
    os.chmod(path, mode)


def roteiro_permissao():
    a = Game("a")
    a.play(6)
    a.views("sã", resume)
    subs = ["games", "replays", "logs"]
    data = ["games", "replays"]
    # Só leitura: as pastas da partida e os arquivos que já existem nelas (o Rust acrescenta ao log
    # existente, que uma pasta sem escrita não impede; o arquivo sem escrita, sim).
    files = [os.path.join(DIR, sub, f) for sub in data for f in os.listdir(os.path.join(DIR, sub))]
    for path in files:
        modo(path, 0o444)
    for sub in data:
        modo(os.path.join(DIR, sub), 0o555)
    note("as pastas e os arquivos de dados viraram só leitura", {"modo": "555/444"})
    try:
        a.play(6)
        a.view("a partida segue", "hero_arien", resume)
        b = Game("b com os dados só leitura")
        if b.ok:
            b.play(4)
            b.view("a nova segue", "hero_arien", resume)
        call("rollback com os dados só leitura", "POST", a.path + "/rollback", token=a.me["hero_arien"])
        call("link com os dados só leitura", "POST", a.path + "/share", token=a.me["hero_arien"],
             show=lambda x: {"chaves": sorted(x) if isinstance(x, dict) else x})
    finally:
        for sub in data:
            modo(os.path.join(DIR, sub), 0o755)
        for path in files:
            modo(path, 0o644)
    note("os dados voltaram a gravar", {"modo": "755/644"})
    a.play(2)
    here = resume(a.view("", "hero_arien", quiet=True)[1])
    restart("reinício com os dados bons (SIGKILL)", signal.SIGKILL)
    _, back = call("a partida `a` depois do reinício", "GET", a.path, token=a.me["hero_arien"], show=resume)
    note("a partida `a` voltou no mesmo ponto em que estava", {"igual": resume(back) == here})
    if b.ok:
        call("a partida `b` depois do reinício", "GET", b.path, token=b.me["hero_arien"], show=resume)
    new_game = {"map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"],
                "cheats_enabled": False, "game_type": "LONG", "time_control": None, "player_names": {}}
    # (a) só as pastas da partida (save e log de decisões) sem permissão; (b) todas, as de log também.
    for names in (["games", "replays"], subs):
        for sub in names:
            modo(os.path.join(DIR, sub), 0o000)
        note(f"as pastas {'+'.join(names)} ficaram sem nenhuma permissão", {"modo": "000"})
        try:
            restart(f"reinício com {'+'.join(names)} sem permissão (SIGKILL)", signal.SIGKILL)
            call("a partida `a` com as pastas sem permissão", "GET", a.path, token=a.me["hero_arien"], show=resume)
            call("cria com as pastas sem permissão", "POST", "/games", body=new_game)
        finally:
            for sub in subs:
                modo(os.path.join(DIR, sub), 0o755)
        restart("reinício, pastas liberadas de novo (SIGKILL)", signal.SIGKILL)
        call("a partida `a` com as pastas liberadas", "GET", a.path, token=a.me["hero_arien"], show=resume)


def roteiro_cheio():
    # O tmpfs de 1 MiB cabe a gravação inteira do Python (~150 KB, mais o arquivo temporário). A partida
    # `a` nasce sã; depois um arquivo de enchimento deixa só `--livre` bytes; ela segue jogando com o disco
    # cheio; o disco é liberado SEM reiniciar (o Python grava o estado inteiro na jogada seguinte; o log do
    # Rust parou e não volta); mais jogadas; o reinício mostra até onde cada servidor guardou.
    for sub in ("games", "replays", "logs", "shares", "bug_reports"):
        os.makedirs(os.path.join(DIR, sub), exist_ok=True)
    a = Game("a")
    a.play(4)
    a.views("sã", resume)
    filler = os.path.join(DIR, "enchimento")
    free = os.statvfs(DIR).f_bavail * os.statvfs(DIR).f_frsize
    with open(filler, "wb") as f:
        f.write(b"\0" * max(0, free - opts.livre))
    note("o disco encheu", {"livre_bytes_aprox": opts.livre})
    a.play(40)
    a.view("a partida segue com o disco cheio", "hero_arien", resume)
    b = Game("b com o disco cheio")
    if b.ok:
        b.play(6)
        b.view("a nova segue", "hero_arien", resume)
    call("rollback com o disco cheio", "POST", a.path + "/rollback", token=a.me["hero_arien"])
    os.remove(filler)
    note("o disco foi liberado (sem reiniciar)", {})
    a.play(10)
    a.view("a partida segue com o disco liberado", "hero_arien", resume)
    here = resume(a.view("", "hero_arien", quiet=True)[1])
    restart("reinício com o disco liberado (SIGKILL)", signal.SIGKILL)
    _, back = call("a partida `a` depois do reinício", "GET", a.path, token=a.me["hero_arien"], show=resume)
    note("a partida `a` voltou no mesmo ponto em que estava", {"igual": resume(back) == here})
    if b.ok:
        call("a partida `b` depois do reinício", "GET", b.path, token=b.me["hero_arien"], show=resume)


def main():
    if not start():
        print("o servidor não subiu", file=sys.stderr)
        sys.exit(1)
    globals()[f"roteiro_{opts.roteiro}"]()
    stop(signal.SIGTERM)
    if GAMES:
        first = next(iter(GAMES))
        try:
            head = open(os.path.join(DIR, "replays", f"{first}.jsonl")).readline()
            print("semente:", json.loads(head).get("seed"))
        except (OSError, ValueError):
            print("semente: (log ilegível)")
    print(f"{counter} linhas gravadas em {opts.saida}")


try:
    main()
finally:
    if proc is not None and proc.poll() is None:
        proc.kill()
        proc.wait()
