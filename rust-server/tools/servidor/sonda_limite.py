"""Probe of the per-IP creation limit (F8): the same script on both servers, comparable output.

Each server is brought up with `GOA2_CREATE_LIMIT_PER_HOUR=3` and this script runs on each one; the two
outputs have to be identical (the `Retry-After` comes out rounded to the minute, because it depends on
when the window's first request was spent).

Usage:
  python3 tools/servidor/sonda_limite.py <port> [--rascunhos] > output.txt

`--rascunhos` (F10): the same limit seen through `POST /drafts`, which shares the window with
`POST /games` (creating a draft and a game spends the same IP slot; the 422 comes before the limit and the
400 and the 404 come after, without spending).

The limit is per client IP, read from `X-Forwarded-For` when the peer is the trusted proxy (the
`127.0.0.1` of the test, as in uvicorn). The script checks: the 422 comes before the limit; the map 404
and the type 400 come after it and do not spend a slot; only the created game spends; each IP has its own
window; the IP is the last address of the list that is not a trusted one.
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
    step("draft with blank name (422, does not spend)", {"host_name": " "}, xff=ip, path="/drafts")
    for n in range(2):
        step(f"draft with a mode that does not exist #{n + 1} (400, does not spend)", {**DRAFT, "draft_mode": "x"}, xff=ip, path="/drafts")
        step(f"draft with a map that does not exist #{n + 1} (404, does not spend)", {**DRAFT, "map_name": "does_not_exist"}, xff=ip, path="/drafts")
    step("draft created #1", DRAFT, xff=ip, path="/drafts")
    step("game created #2 (the same window)", GOOD, xff=ip)
    step("draft created #3", DRAFT, xff=ip, path="/drafts")
    step("the fourth, draft: 429", DRAFT, xff=ip, path="/drafts")
    step("the fourth, game: 429", GOOD, xff=ip)
    step("429 comes before the mode 400", {**DRAFT, "draft_mode": "x"}, xff=ip, path="/drafts")
    step("422 comes before the 429", {"host_name": " "}, xff=ip, path="/drafts")
    step("another IP has its own window", DRAFT, xff="203.0.113.21", path="/drafts")
    sys.exit()

for n in range(2):
    step(f"map that does not exist #{n + 1} (does not spend)", {**GOOD, "map_name": "does_not_exist"}, xff="203.0.113.9")
step("invalid body (422)", {"map_name": 3}, xff="203.0.113.9")
step("invalid game type (does not spend)", {**GOOD, "game_type": "NONE"}, xff="203.0.113.9")
for n in range(3):
    step(f"created #{n + 1} from IP 203.0.113.9", GOOD, xff="203.0.113.9")
step("the fourth: 429", GOOD, xff="203.0.113.9")
step("429 comes before the map 404", {**GOOD, "map_name": "does_not_exist"}, xff="203.0.113.9")
step("422 comes before the 429", {"map_name": 3}, xff="203.0.113.9")
step("another IP has its own window", GOOD, xff="203.0.113.10")
for n in range(3):
    step(f"no header (the peer, 127.0.0.1) #{n + 1}", GOOD)
step("no header: the fourth", GOOD)
for n in range(3):
    step(f"IP list #{n + 1} (the last one is what counts)", GOOD, xff="198.51.100.1, 198.51.100.2")
step("the same last IP, another first: 429", GOOD, xff="203.0.113.77, 198.51.100.2")
step("the last trusted one is skipped: the previous counts", GOOD, xff="198.51.100.2, 127.0.0.1")
step("body that is not JSON (422)", None, raw=b"this is not json")
