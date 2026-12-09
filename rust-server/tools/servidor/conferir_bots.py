"""Confere os bots `heuristic` e `ismcts` do servidor Rust contra o Python (B11a), de ponta a ponta.

Sobe o servidor Python de referência e o servidor Rust, **com a mesma semente** (`GOA2_TEST_SEED`: a
primeira partida de cada um tem o mesmo `game_id` e as mesmas sementes de bot), grava a mesma sonda
(`gravar_bots.py`) num e noutro, para os dois e compara: a saída de texto e a tabela de criação
(`comparar_bots.py`), a sessão quadro a quadro (`comparar_sessoes.py`, menos no cenário `bots`) e os
dois logs de decisões (`cruzar_log.py --iguais`). Mede o pico de memória e de threads do Rust.

Roda nas cpus livres (`taskset -c 4-7,12-15 nice -n 19`). Só encerra os processos que abriu.

Uso (da raiz do repo; `cargo build --release -p goa2-server --example refazer_log` antes):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  python3 tools/servidor/conferir_bots.py <pasta de saída> --semente 7 --portas 8520 8521 \\
      -- --cenario bots --bot ismcts --iteracoes 9 --prazo 15 --tempo 900 --sem-tabela

O que vem depois de `--` vai para o `gravar_bots.py`. `--trabalhadores N` põe `GOA2_SEARCH_WORKERS=N`
nos dois servidores; `--prefixo` compara só até onde o menor log chega (partida cortada pelo tempo).
"""

import argparse
import json
import os
import re
import socket
import subprocess
import sys
import threading
import time

AQUI = os.path.dirname(os.path.abspath(__file__))
RAIZ = os.path.dirname(os.path.dirname(AQUI))
REF_PADRAO = "/var/www/html/goa2/goa2-backend.wt/ludoroo-ai"


def esperar_porta(porta, limite=60):
    fim = time.monotonic() + limite
    while time.monotonic() < fim:
        with socket.socket() as s:
            s.settimeout(0.2)
            if s.connect_ex(("127.0.0.1", porta)) == 0:
                return
        time.sleep(0.1)
    raise SystemExit(f"a porta {porta} não abriu em {limite} s")


def porta_livre(porta):
    with socket.socket() as s:
        s.settimeout(0.2)
        return s.connect_ex(("127.0.0.1", porta)) != 0


def status_kb(pid, chave):
    try:
        for linha in open(f"/proc/{pid}/status"):
            if linha.startswith(chave + ":"):
                return int(linha.split()[1])
    except OSError:
        pass
    return 0


class Medidor(threading.Thread):
    """Amostra o pico de memória residente e de threads de um processo (a cada 50 ms)."""

    def __init__(self, pid):
        super().__init__(daemon=True)
        self.pid, self.parar = pid, threading.Event()
        self.rss_kb = self.threads = 0
        self.serie = []  # a memória residente (MB) a cada 10 s: o que não cresce com o tempo fica reto

    def run(self):
        proxima = time.monotonic()
        while not self.parar.is_set():
            atual = status_kb(self.pid, "VmRSS")
            self.rss_kb = max(self.rss_kb, atual)
            self.threads = max(self.threads, status_kb(self.pid, "Threads"))
            if time.monotonic() >= proxima:
                self.serie.append(round(atual / 1024, 1))
                proxima += 10
            time.sleep(0.05)


def resumo(valores):
    """n, mediana, p95 e máximo, em segundos."""
    if not valores:
        return "n=0"
    v = sorted(valores)
    return (f"n={len(v)} mediana={v[len(v) // 2]:.3f}s p95={v[min(len(v) - 1, int(len(v) * 0.95))]:.3f}s "
            f"max={v[-1]:.3f}s soma={sum(v):.1f}s")


def busca_no_log(caminho):
    """O `search_wall` de cada decisão de busca que o servidor loga (`ismcts: ok ...`, nível DEBUG)."""
    achados = []
    for linha in open(caminho, errors="replace"):
        achado = re.search(r"ismcts: ok .*search_wall=([0-9.]+)s", linha)
        if achado:
            achados.append(float(achado.group(1)))
    return achados


def reacao_do_bot(sessao):
    """Do que o humano manda ao primeiro `STATE_UPDATE` que ele recebe depois: o que o cliente espera
    até ver a jogada do bot (inclui a decisão, a fila e o envio)."""
    quadros = [json.loads(l) for l in open(sessao)]
    humano = next((f["conn"] for f in quadros if f["dir"] == "send" and f["conn"] != "spectator"), None)
    esperas, enviado = [], None
    for f in quadros:
        if f["conn"] != humano:
            continue
        if f["dir"] == "send" and f["msg"].get("type") in ("SUBMIT_INPUT", "COMMIT_CARD"):
            enviado = f["t"]
        elif f["dir"] == "recv" and f["msg"].get("type") == "STATE_UPDATE" and enviado is not None:
            esperas.append(f["t"] - enviado)
            enviado = None
    return esperas


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("saida")
    ap.add_argument("--semente", type=int, required=True)
    ap.add_argument("--portas", type=int, nargs=2, default=[8520, 8521], metavar=("PY", "RS"))
    ap.add_argument("--ref", default=REF_PADRAO)
    ap.add_argument("--binario", default=os.path.join(RAIZ, "target", "release", "goa2-server"))
    ap.add_argument("--refazer", default=os.path.join(RAIZ, "target", "release", "examples", "refazer_log"))
    ap.add_argument("--cpus", default="4-7,12-15")
    ap.add_argument("--trabalhadores", type=int, default=1)
    ap.add_argument("--prefixo", action="store_true")
    ap.add_argument("--so-rust", action="store_true", help="não sobe o Python (só grava e mede o Rust)")
    ap.add_argument("--cem", action="store_true",
                    help="a sonda é `cem_partidas_bots.py` (várias partidas, sem comparar): só mede o Rust")
    # O que vem depois de `--` é da sonda (`gravar_bots.py`) e não passa pelo `argparse`.
    argv = sys.argv[1:]
    corte = argv.index("--") if "--" in argv else len(argv)
    args, sonda = ap.parse_args(argv[:corte]), argv[corte + 1 :]
    saida = os.path.abspath(args.saida)
    cenario = sonda[sonda.index("--cenario") + 1] if "--cenario" in sonda else "1x1"
    py_porta, rs_porta = args.portas
    py_python = os.path.join(args.ref, ".venv", "bin", "python")
    prefixo = ["taskset", "-c", args.cpus, "nice", "-n", "19"]
    lados = ["rs"] if args.so_rust or args.cem else ["py", "rs"]
    portas = {"py": py_porta, "rs": rs_porta}
    for lado in lados:
        if not porta_livre(portas[lado]):
            raise SystemExit(f"a porta {portas[lado]} está ocupada")
        os.makedirs(os.path.join(saida, "servidor-" + lado), exist_ok=True)
    comum = {"GOA2_TEST_SEED": str(args.semente), "GOA2_SEARCH_WORKERS": str(args.trabalhadores),
             "GOA2_CREATE_LIMIT_PER_HOUR": "100000", "GOA2_LOG_LEVEL": "DEBUG"}
    medidas = {}
    mortos = 0

    for lado in lados:
        if lado == "py":
            env = {**os.environ, **comum, "PYTHONHASHSEED": "0", "PYTHONPATH": os.path.join(args.ref, "src")}
            cmd = [*prefixo, py_python, os.path.join(AQUI, "fecho_subir_python.py"), str(py_porta),
                   os.path.join(saida, "servidor-py")]
            cwd = None
        else:
            cwd = os.path.join(saida, "servidor-rs")
            env = {**os.environ, **comum, "GOA2_HOST": "127.0.0.1", "GOA2_PORT": str(rs_porta),
                   "GOA2_SAVE_DIR": os.path.join(cwd, "games"), "GOA2_REPLAY_DIR": os.path.join(cwd, "replays")}
            cmd = [*prefixo, args.binario]
        servidor = subprocess.Popen(cmd, env=env, cwd=cwd, stderr=subprocess.STDOUT,
                                    stdout=open(os.path.join(saida, f"servidor-{lado}.log"), "w"))
        medidor = Medidor(servidor.pid)
        try:
            esperar_porta(portas[lado])
            if lado == "rs":
                medidor.start()
            inicio = time.monotonic()
            sonda_cmd = (
                [os.path.join(AQUI, "cem_partidas_bots.py"), str(portas[lado]), *sonda] if args.cem
                else [os.path.join(AQUI, "gravar_bots.py"), str(portas[lado]), os.path.join(saida, f"{lado}.jsonl"), *sonda]
            )
            gravar = subprocess.run(
                [*prefixo, py_python, *sonda_cmd],
                stdout=open(os.path.join(saida, f"{lado}.txt"), "w"), stderr=subprocess.STDOUT, check=False)
            medidas[lado] = {"codigo": gravar.returncode, "segundos": round(time.monotonic() - inicio, 1)}
            if lado == "rs":
                medidor.parar.set()
                medidas[lado].update({
                    "vmhwm_mb": round(status_kb(servidor.pid, "VmHWM") / 1024, 1),
                    "rss_max_mb": round(medidor.rss_kb / 1024, 1),
                    "threads_max": medidor.threads,
                    "rss_a_cada_10s_mb": medidor.serie,
                })
        finally:
            medidor.parar.set()
            servidor.terminate()
            try:
                servidor.wait(15)
            except subprocess.TimeoutExpired:
                servidor.kill()
                servidor.wait()
        print(f"{lado}: {medidas[lado]}", flush=True)
        print(f"{lado}: decisões de busca no log do servidor: "
              f"{resumo(busca_no_log(os.path.join(saida, f'servidor-{lado}.log')))}", flush=True)
        if cenario != "bots" and not args.cem:
            print(f"{lado}: espera do cliente pela jogada do bot: "
                  f"{resumo(reacao_do_bot(os.path.join(saida, f'{lado}.jsonl')))}", flush=True)
        mortos += medidas[lado]["codigo"] != 0
    if args.so_rust or args.cem:
        raise SystemExit(1 if mortos else 0)

    codigo = 0
    pyt, rst = os.path.join(saida, "py.txt"), os.path.join(saida, "rs.txt")
    print("== comparar_bots.py ==", flush=True)
    codigo |= subprocess.call([sys.executable, os.path.join(AQUI, "comparar_bots.py"), pyt, rst])
    if cenario != "bots":
        print("== comparar_sessoes.py ==", flush=True)
        codigo |= subprocess.call([sys.executable, os.path.join(AQUI, "comparar_sessoes.py"),
                                   os.path.join(saida, "py.jsonl"), os.path.join(saida, "rs.jsonl")])
    game_id = next(l.split()[1] for l in open(pyt) if l.startswith("game_id:"))
    print(f"== cruzar_log.py (game_id {game_id}) ==", flush=True)
    logs = [os.path.join(saida, f"servidor-{l}", "replays", f"{game_id}.jsonl") for l in ("py", "rs")]
    env = {**os.environ, "PYTHONHASHSEED": "0", "PYTHONPATH": os.path.join(args.ref, "src")}
    codigo |= subprocess.call(
        [py_python, os.path.join(AQUI, "cruzar_log.py"), "--rust", args.refazer, *logs, "--iguais",
         "--hero-do-upgrade", *(["--prefixo"] if args.prefixo else [])], env=env)
    print(json.dumps(medidas))
    raise SystemExit(codigo)


main()
