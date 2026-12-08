"""Roda as sondas do servidor (`tools/servidor/`) contra o servidor Python sob o `coverage.py`.

Parte 2 da varredura (`docs/varredura-python.md`). O servidor de referência sobe com
`python -m coverage run subir_python.py`; as sondas rodam como sempre (a mesma linha de comando de
`docs/pesquisa/servidor-rust.md`, seção 7, com `--silencio 0.7` por causa da carga do PC) e o
servidor é parado com SIGINT (o uvicorn fecha em ordem e o coverage grava o dado). As sondas que não
sobem servidor (`gravar_prejogo.py`, `gravar_relogio.py`, `gravar_overrides.py`) rodam sob o
`coverage run` direto, com a saída num temporário.

Uso (da raiz do repo; portas a partir de 8160, que têm de estar livres: `ss -ltn`):

  W=/home/jonathan/.claude/jobs/fb16804f/tmp/f15
  taskset -c 4-7,12-15 nice -n 19 python3 tools/varredura/cobertura_servidor.py --work $W --porta 8160

O que roda, na ordem (cada passo é um arquivo em `<work>/servidor/<passo>.log`, e `feito.txt` ao lado
deixa retomar):
  sessao-*      `gravar_sessao.py`: o jogo, o desfazer (`--rollback-a-cada`), o rewind, o relógio, o
                pré-jogo, a sala e os overrides
  draft         `gravar_draft.py`
  bots-*        `gravar_bots.py` nos 3 cenários (a tabela de criação só no primeiro)
  replays       `jogar_ate_o_fim.py` e `comparar_replays.py` com dois servidores Python (os dois lados do
                comparador; só para exercitar as rotas de replay, link e relatório do Python)
  limite        `sonda_limite.py` (com `GOA2_CREATE_LIMIT_PER_HOUR=3`), e a variante `--rascunhos`
  prejogo, relogio, overrides   as sondas sem servidor

Fica de fora: `matar_e_continuar.py` (mata o servidor Rust) e a volta do disco do Python.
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
    def __init__(self, work, port, name, extra_env=None):
        self.work, self.port = work, port
        self.dir = work / "servidor" / f"dados-{name}"
        shutil_rmtree(self.dir)
        env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": f"{REF}/src",
               "PYTHONDONTWRITEBYTECODE": "1", "GOA2_REPLAY_API": "1", **(extra_env or {})}
        self.log = open(work / "servidor" / f"servidor-{name}.log", "w")
        self.proc = subprocess.Popen(
            [PY, "-m", "coverage", "run", f"--rcfile={work}/coveragerc-servidor", str(SONDAS / "subir_python.py"),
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
        raise RuntimeError(f"servidor da porta {port} não subiu")

    def stop(self):
        self.proc.send_signal(signal.SIGINT)
        try:
            self.proc.wait(60)
        except subprocess.TimeoutExpired:
            self.proc.kill()  # o dado do coverage deste processo se perde
            print(f"AVISO: servidor {self.port} não parou com SIGINT", flush=True)
        self.log.close()


def shutil_rmtree(path):
    shutil.rmtree(path, ignore_errors=True)


def run(work, name, cmd, env_extra=None, timeout=3600):
    """Roda uma sonda; devolve o código de saída. Falha de sonda não para a varredura."""
    env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": f"{REF}/src", "PYTHONDONTWRITEBYTECODE": "1",
           **(env_extra or {})}
    t0 = time.time()
    with open(work / "servidor" / f"{name}.log", "w") as log:
        try:
            code = subprocess.run(cmd, env=env, cwd=REPO, stdout=log, stderr=subprocess.STDOUT,
                                  timeout=timeout).returncode
        except subprocess.TimeoutExpired:
            code = -1
    print(f"{name}: código {code} em {time.time() - t0:.0f}s", flush=True)
    return code


def cov(work, script, *args):
    return [PY, "-m", "coverage", "run", f"--rcfile={work}/coveragerc-servidor", str(script), *map(str, args)]


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--work", type=Path, required=True)
    ap.add_argument("--porta", type=int, default=8160)
    ap.add_argument("--silencio", default="0.7")
    ap.add_argument("--so", action="append", help="só estes grupos: sessao, draft, bots, replays, limite, "
                    "sem-servidor")
    a = ap.parse_args()
    work = a.work.resolve()
    (work / "servidor").mkdir(parents=True, exist_ok=True)
    # O servidor Python assa os links e confere o log no fim da partida em processos filhos
    # (`workers.py`, um `ProcessPoolExecutor`): sem `concurrency = multiprocessing` esse código some do dado.
    rc = (work / "coveragerc").read_text()
    (work / "coveragerc-servidor").write_text(rc.rstrip() + "\nconcurrency = multiprocessing\nsigterm = True\n")
    out = work / "servidor" / "saidas"
    out.mkdir(exist_ok=True)
    (work / "cov").mkdir(exist_ok=True)
    s = a.silencio
    P = a.porta
    want = lambda g: not a.so or g in a.so  # noqa: E731

    # --- um servidor para as sondas de sessão, draft, bots e replays
    if any(want(g) for g in ("sessao", "draft", "bots")):
        srv = Servidor(work, P, "principal", {"GOA2_TEST_DRAFT_SEED": "1", "GOA2_TEST_SEED": "7"})
        try:
            g = lambda *c: [PY, str(SONDAS / c[0]), str(P), *map(str, c[1:])]  # noqa: E731
            if want("sessao"):
                sess = [
                    ("sessao-base", ["sessao-base.jsonl", 300]),
                    ("sessao-desfazer", ["sessao-desfazer.jsonl", 300, "--rollback-a-cada", 7, "--varia"]),
                    ("sessao-rewind", ["sessao-rewind.jsonl", 120, "--rewind-em", 40]),
                    ("sessao-relogio", ["sessao-relogio.jsonl", 120, "--relogio", "--rewind-em", 60]),
                    ("sessao-prejogo", ["sessao-prejogo.jsonl", 80, "--prejogo"]),
                    ("sessao-sala", ["sessao-sala.jsonl", 60, "--sala"]),
                    ("sessao-overrides", ["sessao-overrides.jsonl", 80, "--overrides-em", 30]),
                ]
                for name, args in sess:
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

    # --- replays: o comparador quer dois servidores e o mesmo log nos dois. Aqui são dois Python (nos
    # dois lados vale o mesmo código), só para exercitar as rotas de replay, link e relatório.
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
            except Exception as exc:  # a partida não chegou ao fim
                print(f"replays: não rodou ({exc})", flush=True)
        finally:
            sa.stop()
            sb.stop()

    # --- o limite de criação por IP precisa de um servidor com o teto baixo
    if want("limite"):
        for name, extra in (("limite", []), ("limite-rascunhos", ["--rascunhos"])):
            srv = Servidor(work, P + 1, name, {"GOA2_CREATE_LIMIT_PER_HOUR": "3"})
            try:
                run(work, name, [PY, str(SONDAS / "sonda_limite.py"), str(P + 1), *extra])
            finally:
                srv.stop()

    # --- as sondas que montam o jogo à mão, sem servidor
    if want("sem-servidor"):
        with tempfile.TemporaryDirectory(prefix="sondas-", dir=work) as tmp:
            for name, script in (("prejogo", "gravar_prejogo.py"), ("relogio", "gravar_relogio.py"),
                                 ("overrides", "gravar_overrides.py")):
                run(work, name, cov(work, SONDAS / script, "--out", f"{tmp}/{name}"))


if __name__ == "__main__":
    sys.exit(main())
