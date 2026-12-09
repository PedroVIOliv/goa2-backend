"""Runs the server probes (`tools/servidor/`) against the Python server under `coverage.py`.

Part 2 of the sweep (`docs/varredura-python.md`). The reference server comes up with
`python -m coverage run subir_python.py`; the probes run as always (the same command line as
`docs/pesquisa/servidor-rust.md`, section 7, with `--silencio 0.7` because of the PC's load) and the
server is stopped with SIGINT (uvicorn closes in order and coverage writes the data). The probes that do not
bring up a server (`gravar_prejogo.py`, `gravar_relogio.py`, `gravar_overrides.py`) run under
`coverage run` directly, with the output in a temporary.

Usage (from the repo root; ports from 8360 on, which have to be free: `ss -ltn`):

  W=/home/jonathan/.claude/jobs/fb16804f/tmp/f15
  taskset -c 4-7,12-15 nice -n 19 python3 tools/varredura/cobertura_servidor.py --work $W --porta 8360

What runs, in order (each step is a file in `<work>/servidor/<step>.log`, and `feito.txt` beside it
lets it resume):
  sessao-*      `gravar_sessao.py`: the game, the undo (`--rollback-a-cada`), the rewind, the clock, the
                pre-game, the room and the overrides
  draft         `gravar_draft.py`
  bots-*        `gravar_bots.py` in the 3 scenarios (the creation table only in the first)
  replays       `jogar_ate_o_fim.py` and `comparar_replays.py` with two Python servers (both sides of the
                comparator; only to exercise Python's replay, link and report routes)
  limite        `sonda_limite.py` (with `GOA2_CREATE_LIMIT_PER_HOUR=3`), and the `--rascunhos` variant
  prejogo, relogio, overrides   the probes without a server
  rest          `gravar_rest.py` (the ten REST move routes: the 150-move game, the one with `--relogio` and the
                `--relogio --tipo QUICK 4000`, which goes to the end of the game)
  reinicio      `reiniciar.py python` (kills the Python server by SIGKILL and SIGTERM and brings it up again on the same
                folder), without and with `--relogio`; the server comes up under `coverage` through `GOA2_PY_LAUNCH`
  cors          `sonda_cors.py`, with the `GOA2_CORS_*` variables and with `--desligado`
  fecho         `fecho_partida.py` (a whole game, up to the `GAME_OVER`, with undo, rewind, reconnection and
                `PING`) against `fecho_subir_python.py`

Since version 4 the `sessao` group also includes `--passa`, `--sala --razzle`, the full session (`--prejogo
--varia --rollback-a-cada 7 --overrides-em 60 --rewind-em 90`), `--relogio --varia` and `--torta` (the battery of
malformed answers, on requests of different types: `CHOOSE_ACTION`, `SELECT_HEX`, `SELECT_NUMBER` and `UPGRADE_PHASE`).

Left out: `matar_e_continuar.py` (kills the Rust server), Playwright (`playwright_fecho.mjs`, which drives the
frontend against Rust) and the Python's return from disk.
"""

import argparse
import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
REF = "/var/www/html/goa2/goa2-backend.wt/ludoroo-ai"
PY = f"{REF}/.venv/bin/python"
SONDAS = REPO / "tools/servidor"


class Servidor:
    def __init__(self, work, port, name, extra_env=None, script="subir_python.py"):
        self.work, self.port = work, port
        self.dir = work / "servidor" / f"dados-{name}"
        shutil_rmtree(self.dir)
        env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": f"{REF}/src",
               "PYTHONDONTWRITEBYTECODE": "1", "GOA2_REPLAY_API": "1", **(extra_env or {})}
        self.log = open(work / "servidor" / f"servidor-{name}.log", "w")
        self.proc = subprocess.Popen(
            [PY, "-m", "coverage", "run", f"--rcfile={work}/coveragerc-servidor", str(SONDAS / script),
             str(port), str(self.dir)], env=env, cwd=REPO, stdout=self.log, stderr=subprocess.STDOUT)
        deadline = time.time() + 60
        import urllib.request
        while time.time() < deadline:
            try:
                urllib.request.urlopen(f"http://127.0.0.1:{port}/heroes", timeout=2).read()
                return
            except Exception:
                time.sleep(0.5)
        self.stop()
        raise RuntimeError(f"server on port {port} did not come up")

    def stop(self):
        self.proc.send_signal(signal.SIGINT)
        try:
            self.proc.wait(60)
        except subprocess.TimeoutExpired:
            self.proc.kill()  # this process's coverage data is lost
            print(f"WARNING: server {self.port} did not stop with SIGINT", flush=True)
        self.log.close()


def shutil_rmtree(path):
    shutil.rmtree(path, ignore_errors=True)


def run(work, name, cmd, env_extra=None, timeout=3600):
    """Runs a probe; returns the exit code. A probe failure does not stop the sweep."""
    env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": f"{REF}/src", "PYTHONDONTWRITEBYTECODE": "1",
           **(env_extra or {})}
    t0 = time.time()
    with open(work / "servidor" / f"{name}.log", "w") as log:
        try:
            code = subprocess.run(cmd, env=env, cwd=REPO, stdout=log, stderr=subprocess.STDOUT,
                                  timeout=timeout).returncode
        except subprocess.TimeoutExpired:
            code = -1
    print(f"{name}: code {code} in {time.time() - t0:.0f}s", flush=True)
    return code


def cov(work, script, *args):
    return [PY, "-m", "coverage", "run", f"--rcfile={work}/coveragerc-servidor", str(script), *map(str, args)]


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--work", type=Path, required=True)
    ap.add_argument("--porta", type=int, default=8360)
    ap.add_argument("--silencio", default="0.7")
    ap.add_argument("--so", action="append", help="only these groups: sessao, draft, bots, replays, limite, "
                    "sem-servidor, rest, reinicio, cors, fecho, or the name of a session (sessao-torta-upgrade)")
    a = ap.parse_args()
    work = a.work.resolve()
    (work / "servidor").mkdir(parents=True, exist_ok=True)
    # The Python server bakes the links and checks the log at the end of the game in child processes
    # (`workers.py`, a `ProcessPoolExecutor`): without `concurrency = multiprocessing` this code vanishes from the data.
    rc = (work / "coveragerc").read_text()
    (work / "coveragerc-servidor").write_text(rc.rstrip() + "\nconcurrency = multiprocessing\nsigterm = True\n")
    out = work / "servidor" / "saidas"
    out.mkdir(exist_ok=True)
    (work / "cov").mkdir(exist_ok=True)
    s = a.silencio
    P = a.porta
    want = lambda g: not a.so or g in a.so  # noqa: E731

    # --- one server for the session, draft, bots and replays probes
    so_sessoes = [x for x in (a.so or []) if x.startswith("sessao-")]  # one session only: `--so sessao-torta-upgrade`
    if any(want(g) for g in ("sessao", "draft", "bots")) or so_sessoes:
        srv = Servidor(work, P, "principal", {"GOA2_TEST_DRAFT_SEED": "1", "GOA2_TEST_SEED": "7"})
        try:
            g = lambda *c: [PY, str(SONDAS / c[0]), str(P), *map(str, c[1:])]  # noqa: E731
            if want("sessao") or so_sessoes:
                sess = [
                    ("sessao-base", ["sessao-base.jsonl", 300]),
                    ("sessao-desfazer", ["sessao-desfazer.jsonl", 300, "--rollback-a-cada", 7, "--varia"]),
                    ("sessao-rewind", ["sessao-rewind.jsonl", 120, "--rewind-em", 40]),
                    ("sessao-relogio", ["sessao-relogio.jsonl", 120, "--relogio", "--rewind-em", 60]),
                    ("sessao-prejogo", ["sessao-prejogo.jsonl", 80, "--prejogo"]),
                    ("sessao-sala", ["sessao-sala.jsonl", 60, "--sala"]),
                    ("sessao-overrides", ["sessao-overrides.jsonl", 80, "--overrides-em", 30]),
                    # Version 4: what the F11 to F14 slices and batches A and B added to the probe.
                    ("sessao-passa", ["sessao-passa.jsonl", 40, "--passa"]),
                    ("sessao-razzle", ["sessao-razzle.jsonl", 60, "--sala", "--razzle"]),
                    ("sessao-completa", ["sessao-completa.jsonl", 120, "--prejogo", "--varia", "--rollback-a-cada", 7,
                                         "--overrides-em", 60, "--rewind-em", 90]),
                    ("sessao-relogio-varia", ["sessao-relogio-varia.jsonl", 120, "--relogio", "--varia",
                                              "--rewind-em", 40]),
                    ("sessao-torta-30", ["sessao-torta-30.jsonl", 30, "--torta"]),
                    ("sessao-torta-55", ["sessao-torta-55.jsonl", 55, "--torta"]),
                    ("sessao-torta-90", ["sessao-torta-90.jsonl", 90, "--torta"]),
                    ("sessao-torta-upgrade", ["sessao-torta-upgrade.jsonl", 45, "--torta", "--varia",
                                              "--torta-tipo", "UPGRADE_PHASE"]),
                ]
                for name, args in sess:
                    if a.so and "sessao" not in a.so and name not in a.so:
                        continue
                    args[0] = str(out / args[0])
                    run(work, name, g("gravar_sessao.py", *args, "--silencio", s))
            if want("draft"):
                run(work, "draft", g("gravar_draft.py", out / "draft.jsonl", "--silencio", s))
            if want("bots"):
                run(work, "bots-1x1", g("gravar_bots.py", out / "bots-1x1.jsonl", 80, "--cenario", "1x1",
                                        "--silencio", s, "--varia", "--rollback-a-cada", 9))
                run(work, "bots-2x2", g("gravar_bots.py", out / "bots-2x2.jsonl", 80, "--cenario", "2x2",
                                        "--silencio", s, "--sem-tabela"))
                run(work, "bots-so-bots", g("gravar_bots.py", out / "bots-bots.jsonl", 80, "--cenario", "bots",
                                            "--silencio", s, "--sem-tabela"))
        finally:
            srv.stop()

    # --- replays: the comparator wants two servers and the same log on both. Here they are two Pythons (on
    # both sides the same code holds), only to exercise Python's replay, link and report routes.
    if want("replays"):
        sa, sb = Servidor(work, P + 2, "replays-a"), Servidor(work, P + 3, "replays-b")
        try:
            vivas = {}
            for srv, tag in ((sa, "py"), (sb, "rs")):
                linhas = []
                for extra in ([], ["--parar-em", "40"]):
                    r = subprocess.run([PY, str(SONDAS / "jogar_ate_o_fim.py"), str(srv.port), "--semente", "3", *extra],
                                       capture_output=True, text=True, cwd=REPO,
                                       env={**os.environ, "PYTHONPATH": f"{REF}/src"})
                    linhas.append(r.stdout.strip().splitlines()[-1] if r.stdout.strip() else "")
                vivas[tag] = out / f"vivas-{tag}.jsonl"
                vivas[tag].write_text("\n".join(linhas) + "\n")
            try:
                done, part = (json.loads(x)["game_id"] for x in vivas["py"].read_text().split("\n")[:2])
                for gid in (done, part):
                    shutil.copy(sa.dir / "replays" / f"{gid}.jsonl", sb.dir / "replays" / f"{gid}.jsonl")
                run(work, "replays", [PY, str(SONDAS / "comparar_replays.py"), "--py", str(sa.port), "--rs", str(sb.port),
                                      "--replay", done, "--parcial", part, "--vivas-py", str(vivas["py"]),
                                      "--vivas-rs", str(vivas["rs"])])
            except Exception as exc:  # the game did not reach the end
                print(f"replays: did not run ({exc})", flush=True)
        finally:
            sa.stop()
            sb.stop()

    # --- the per-IP creation limit needs a server with a low cap
    if want("limite"):
        for name, extra in (("limite", []), ("limite-rascunhos", ["--rascunhos"])):
            srv = Servidor(work, P + 1, name, {"GOA2_CREATE_LIMIT_PER_HOUR": "3"})
            try:
                run(work, name, [PY, str(SONDAS / "sonda_limite.py"), str(P + 1), *extra])
            finally:
                srv.stop()

    # --- the ten REST move routes (batch B)
    if want("rest"):
        srv = Servidor(work, P + 4, "rest")
        try:
            r = lambda *c: [PY, str(SONDAS / "gravar_rest.py"), str(P + 4), *map(str, c)]  # noqa: E731
            run(work, "rest-base", r(out / "rest-base.jsonl", 150))
            run(work, "rest-relogio", r(out / "rest-relogio.jsonl", 150, "--relogio"))
            run(work, "rest-quick", r(out / "rest-quick.jsonl", 4000, "--relogio", "--tipo", "QUICK"), timeout=7200)
        finally:
            srv.stop()

    # --- the server restart with a game in progress (batch B): the script brings up and kills the server
    if want("reinicio"):
        launch = f"{PY} -m coverage run --rcfile={work}/coveragerc-servidor"
        for name, extra in (("reinicio", []), ("reinicio-relogio", ["--relogio"])):
            dados = work / "servidor" / f"dados-{name}"
            shutil_rmtree(dados)
            run(work, name, [PY, str(SONDAS / "reiniciar.py"), "python", str(P + 7), str(dados),
                             str(out / f"{name}.jsonl"), *extra], env_extra={"GOA2_PY_LAUNCH": launch})

    # --- the optional CORS (batch B): the same script with the variables and without them
    if want("cors"):
        com = {"GOA2_CORS_ORIGINS": "http://app.test, http://other.test",
               "GOA2_CORS_ORIGIN_REGEX": r"https://.*\.dev\.test(:\d+)?"}
        for name, env, extra in (("cors", com, []), ("cors-desligado", {}, ["--desligado"])):
            srv = Servidor(work, P + 5, name, env)
            try:
                run(work, name, [PY, str(SONDAS / "sonda_cors.py"), str(P + 5), *extra])
            finally:
                srv.stop()

    # --- the closing (F14): a whole game, up to the GAME_OVER, with everything the probe can do
    if want("fecho"):
        srv = Servidor(work, P + 6, "fecho", {"GOA2_TEST_SEED": "20261208"}, script="fecho_subir_python.py")
        try:
            run(work, "fecho", [PY, str(SONDAS / "fecho_partida.py"), str(P + 6), str(out / "fecho"), "--jogo",
                                "c1|forgotten_island|Razzle|Min|QUICK|rollback=40;recusa=50;uncommit=7;rewind=200;"
                                "reconecta=100;ping=60;esp=2;sal=1"], timeout=7200)
        finally:
            srv.stop()

    # --- the probes that build the game by hand, without a server
    if want("sem-servidor"):
        with tempfile.TemporaryDirectory(prefix="sondas-", dir=work) as tmp:
            for name, script in (("prejogo", "gravar_prejogo.py"), ("relogio", "gravar_relogio.py"),
                                 ("overrides", "gravar_overrides.py")):
                run(work, name, cov(work, SONDAS / script, "--out", f"{tmp}/{name}"))


if __name__ == "__main__":
    sys.exit(main())
