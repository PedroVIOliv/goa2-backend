"""Runs a whole-game check against Python and Rust, end to end (F14).

Brings up both servers (the reference Python through `fecho_subir_python.py` and the Rust binary), with the
same seed, plays the same games on both (`fecho_partida.py`, one client per server), measures the
Rust process's memory peak (`VmHWM`), shuts down what it brought up and compares (`fecho_comparar.py`). Everything
runs on the free cpus (`taskset -c 4-7,12-15 nice -n 19`).

By default one side at a time (Rust first, which is fast and flags a probe defect early; then
Python, which is the slow one): two processes at once. With `--juntos` both sides run at the
same time (four processes: two servers and two clients).

Usage (from the repo root; `cargo build --release -p goa2-server` first):
  python3 tools/servidor/fecho_rodar.py --saida <folder> --semente 12345 --portas 8320 8321 \
      --jogo 'g1|forgotten_island|Razzle|Min|LONG|rollback=60;rewind=1000;esp=1' [--jogo ...] \
      [--ref /var/www/html/goa2/goa2-backend.wt/ludoroo-ai] [--cpus 4-7,12-15] [--juntos]

Each `--jogo` is the one of `fecho_partida.py`. With several, the games run together on each server (one
seed for all: Rust's `GOA2_TEST_SEED` is one value per process, and Python's hook does the
same). Output in <folder>/py and <folder>/rs (one subfolder per game) and `<folder>/medida.json`.
`--so-comparar` only compares what is already in <folder>; `--so-lado rs|py` plays only one side.
"""

import argparse
import json
import os
import socket
import subprocess
import sys
import threading
import time

AQUI = os.path.dirname(os.path.abspath(__file__))
RAIZ = os.path.dirname(os.path.dirname(AQUI))


def esperar_porta(port, tempo=60):
    fim = time.monotonic() + tempo
    while time.monotonic() < fim:
        try:
            socket.create_connection(("127.0.0.1", port), timeout=1).close()
            return
        except OSError:
            time.sleep(0.2)
    raise SystemExit(f"port {port} did not open within {tempo} s")


def porta_livre(port):
    with socket.socket() as s:
        return s.connect_ex(("127.0.0.1", port)) != 0


def status_kb(pid, campo):
    try:
        with open(f"/proc/{pid}/status") as f:
            for line in f:
                if line.startswith(campo + ":"):
                    return int(line.split()[1])
    except OSError:
        pass
    return None


class Medidor(threading.Thread):
    """Reads the process's `VmRSS` every 0.25 s (the peak that counts is the kernel's `VmHWM`, read at the end)."""

    def __init__(self, pid):
        super().__init__(daemon=True)
        self.pid, self.parar, self.rss_max = pid, threading.Event(), 0

    def run(self):
        while not self.parar.is_set():
            rss = status_kb(self.pid, "VmRSS")
            if rss:
                self.rss_max = max(self.rss_max, rss)
            self.parar.wait(0.25)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--saida", required=True)
    ap.add_argument("--semente", type=int, required=True)
    ap.add_argument("--portas", type=int, nargs=2, required=True, metavar=("PYTHON", "RUST"))
    ap.add_argument("--jogo", action="append", default=[])
    ap.add_argument("--ref", default="/var/www/html/goa2/goa2-backend.wt/ludoroo-ai")
    ap.add_argument("--binario", default=os.path.join(RAIZ, "target", "release", "goa2-server"))
    ap.add_argument("--cpus", default="4-7,12-15")
    ap.add_argument("--juntos", action="store_true", help="both sides at the same time (4 processes)")
    ap.add_argument("--so-lado", choices=("py", "rs"))
    ap.add_argument("--so-comparar", action="store_true", help="does not play: only compares what is already in --saida")
    ap.add_argument("--paralelo", type=int, default=2, help="comparison processes at the same time")
    args = ap.parse_args()
    py_port, rs_port = args.portas
    saida = os.path.abspath(args.saida)
    comparador = [sys.executable, os.path.join(AQUI, "fecho_comparar.py"), os.path.join(saida, "py"),
                  os.path.join(saida, "rs"), "--paralelo", str(args.paralelo)]
    if args.so_comparar:
        raise SystemExit(subprocess.call(comparador))
    if not args.jogo:
        raise SystemExit("missing --jogo")
    prefixo = ["taskset", "-c", args.cpus, "nice", "-n", "19"]
    py_python = os.path.join(args.ref, ".venv", "bin", "python")
    portas = {"py": py_port, "rs": rs_port}
    lados = [args.so_lado] if args.so_lado else ["rs", "py"]
    for lado in lados:
        if not porta_livre(portas[lado]):
            raise SystemExit(f"port {portas[lado]} is busy")
        os.makedirs(os.path.join(saida, "servidor-" + lado), exist_ok=True)
        os.makedirs(os.path.join(saida, lado), exist_ok=True)
    jogos = [x for j in args.jogo for x in ("--jogo", j)]
    medida = {}
    procs = []

    def subir(lado):
        if lado == "py":
            env = {**os.environ, "GOA2_TEST_SEED": str(args.semente), "PYTHONHASHSEED": "0",
                   "PYTHONPATH": os.path.join(args.ref, "src")}
            cmd = [*prefixo, py_python, os.path.join(AQUI, "fecho_subir_python.py"), str(py_port),
                   os.path.join(saida, "servidor-py")]
            cwd = None
        else:
            env = {**os.environ, "GOA2_TEST_SEED": str(args.semente), "GOA2_CREATE_LIMIT_PER_HOUR": "100000",
                   "GOA2_HOST": "127.0.0.1", "GOA2_PORT": str(rs_port)}
            cmd, cwd = [*prefixo, args.binario], os.path.join(saida, "servidor-rs")
        p = subprocess.Popen(cmd, env=env, cwd=cwd, stdout=open(os.path.join(saida, "servidor-" + lado + ".log"), "w"),
                             stderr=subprocess.STDOUT)
        procs.append(p)
        esperar_porta(portas[lado])
        return p

    def cliente(lado):
        p = subprocess.Popen(
            [*prefixo, py_python, os.path.join(AQUI, "fecho_partida.py"), str(portas[lado]), os.path.join(saida, lado), *jogos],
            stdout=open(os.path.join(saida, "cliente-" + lado + ".log"), "w"), stderr=subprocess.STDOUT)
        procs.append(p)
        return p

    def terminou(lado, p, servidor, inicio, medidor):
        medida.setdefault("tempos", {})[lado] = {"codigo": p.returncode, "segundos": round(time.monotonic() - inicio, 1)}
        print(f"client {lado} finished: code {p.returncode} in {medida['tempos'][lado]['segundos']} s", flush=True)
        if lado == "rs":
            medidor.parar.set()
            medida["rust_vmhwm_kb"] = status_kb(servidor.pid, "VmHWM")
            medida["rust_vmrss_fim_kb"] = status_kb(servidor.pid, "VmRSS")
            medida["rust_vmrss_max_amostrado_kb"] = medidor.rss_max
            print(f"Rust: VmHWM {medida['rust_vmhwm_kb'] / 1024:.1f} MB, VmRSS at the end "
                  f"{medida['rust_vmrss_fim_kb'] / 1024:.1f} MB (before the games {medida['rust_vmrss_inicio_kb'] / 1024:.1f} MB)",
                  flush=True)

    try:
        grupos = [lados] if args.juntos else [[l] for l in lados]
        for grupo in grupos:
            servidores = {lado: subir(lado) for lado in grupo}
            medidor = Medidor(servidores["rs"].pid) if "rs" in servidores else None
            if medidor:
                medida["rust_vmrss_inicio_kb"] = status_kb(servidores["rs"].pid, "VmRSS")
                medidor.start()
            inicio = time.monotonic()
            clientes = {lado: cliente(lado) for lado in grupo}
            pendentes = set(grupo)
            while pendentes:
                for lado in list(pendentes):
                    if clientes[lado].poll() is not None:
                        terminou(lado, clientes[lado], servidores[lado], inicio, medidor)
                        pendentes.discard(lado)
                time.sleep(1)
            for lado in grupo:  # shuts down the group's server before bringing up the next
                servidores[lado].terminate()
                try:
                    servidores[lado].wait(15)
                except subprocess.TimeoutExpired:
                    servidores[lado].kill()
        with open(os.path.join(saida, "medida.json"), "w") as f:
            json.dump(medida, f, indent=1)
    finally:
        for p in procs:
            if p.poll() is None:
                p.terminate()
        for p in procs:
            try:
                p.wait(10)
            except subprocess.TimeoutExpired:
                p.kill()
    for lado in lados:
        print(f"--- client {lado} ---")
        print(open(os.path.join(saida, "cliente-" + lado + ".log")).read())
    if args.so_lado:
        raise SystemExit(0)
    raise SystemExit(subprocess.call(comparador))


main()
