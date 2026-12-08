"""Sonda do limite de criação por IP (F8): o mesmo roteiro nos dois servidores, saída comparável.

Sobe-se cada servidor com `GOA2_CREATE_LIMIT_PER_HOUR=3` e roda-se este roteiro em cada um; as duas
saídas têm de ser idênticas (o `Retry-After` sai arredondado para o minuto, porque depende de
quando o primeiro pedido da janela foi gasto).

Uso:
  python3 tools/servidor/sonda_limite.py <porta> [--rascunhos] > saida.txt

`--rascunhos` (F10): o mesmo limite visto pelo `POST /drafts`, que divide a janela com o
`POST /games` (criar rascunho e partida gasta a mesma vaga do IP; o 422 vem antes do limite e o
400 e o 404 vêm depois, sem gastar).

O limite é por IP do cliente, lido do `X-Forwarded-For` quando o par é o proxy de confiança (o
`127.0.0.1` do teste, como no uvicorn). O roteiro confere: o 422 vem antes do limite; o 404 de mapa
e o 400 de tipo vêm depois dele e não gastam vaga; só a partida criada gasta; cada IP tem a sua
janela; o IP é o último endereço da lista que não é de confiança.
"""

import json
import sys
import urllib.error
import urllib.request

PORT = int(sys.argv[1])
BASE = f"http://127.0.0.1:{PORT}"
GOOD = {"map_name": "forgotten_island", "red_heroes": ["Arien"], "blue_heroes": ["Brogan"]}


def post(body, xff=None, raw=None, path="/games"):
    data = raw if raw is not None else json.dumps(body).encode()
    req = urllib.request.Request(BASE + path, data=data, method="POST")
    req.add_header("Content-Type", "application/json")
    if xff:
        req.add_header("X-Forwarded-For", xff)
    try:
        with urllib.request.urlopen(req) as res:
            status, headers, text = res.status, res.headers, res.read().decode()
    except urllib.error.HTTPError as e:
        status, headers, text = e.code, e.headers, e.read().decode()
    retry = headers.get("Retry-After")
    shown = f" retry-after~{round(int(retry) / 60)}min" if retry else ""
    if status == 201:
        text = "<criada>"
    elif status == 422:
        text = "<422>"
    print(f"{status}{shown} {text}")


def step(label, *args, **kwargs):
    print(f"-- {label}")
    post(*args, **kwargs)


if "--rascunhos" in sys.argv:
    DRAFT = {"host_name": "Ana"}
    ip = "203.0.113.20"
    step("rascunho com nome em branco (422, não gasta)", {"host_name": " "}, xff=ip, path="/drafts")
    for n in range(2):
        step(f"rascunho com modo que não existe #{n + 1} (400, não gasta)", {**DRAFT, "draft_mode": "x"}, xff=ip, path="/drafts")
        step(f"rascunho com mapa que não existe #{n + 1} (404, não gasta)", {**DRAFT, "map_name": "nao_existe"}, xff=ip, path="/drafts")
    step("rascunho criado #1", DRAFT, xff=ip, path="/drafts")
    step("partida criada #2 (a mesma janela)", GOOD, xff=ip)
    step("rascunho criado #3", DRAFT, xff=ip, path="/drafts")
    step("o quarto, rascunho: 429", DRAFT, xff=ip, path="/drafts")
    step("o quarto, partida: 429", GOOD, xff=ip)
    step("429 vem antes do 400 de modo", {**DRAFT, "draft_mode": "x"}, xff=ip, path="/drafts")
    step("422 vem antes do 429", {"host_name": " "}, xff=ip, path="/drafts")
    step("outro IP tem a sua janela", DRAFT, xff="203.0.113.21", path="/drafts")
    sys.exit()

for n in range(2):
    step(f"mapa que não existe #{n + 1} (não gasta)", {**GOOD, "map_name": "nao_existe"}, xff="203.0.113.9")
step("corpo inválido (422)", {"map_name": 3}, xff="203.0.113.9")
step("tipo de partida inválido (não gasta)", {**GOOD, "game_type": "NADA"}, xff="203.0.113.9")
for n in range(3):
    step(f"criada #{n + 1} do IP 203.0.113.9", GOOD, xff="203.0.113.9")
step("a quarta: 429", GOOD, xff="203.0.113.9")
step("429 vem antes do 404 de mapa", {**GOOD, "map_name": "nao_existe"}, xff="203.0.113.9")
step("422 vem antes do 429", {"map_name": 3}, xff="203.0.113.9")
step("outro IP tem a sua janela", GOOD, xff="203.0.113.10")
for n in range(3):
    step(f"sem cabeçalho (o par, 127.0.0.1) #{n + 1}", GOOD)
step("sem cabeçalho: a quarta", GOOD)
for n in range(3):
    step(f"lista de IPs #{n + 1} (o último é o que conta)", GOOD, xff="198.51.100.1, 198.51.100.2")
step("o mesmo último IP, outro primeiro: 429", GOOD, xff="203.0.113.77, 198.51.100.2")
step("o último de confiança é pulado: o anterior conta", GOOD, xff="198.51.100.2, 127.0.0.1")
step("corpo que não é JSON (422)", None, raw=b"isto nao e json")
