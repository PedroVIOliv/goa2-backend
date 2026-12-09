"""Probe of the REST routes of the moves (`routes_games.py`) that records each request and response.

Serves the reference Python server (`subir_python.py`) and the Rust server: the same
script on both, with the same seed (`GOA2_TEST_SEED`), has to give the same answers
(`docs/pesquisa/servidor-rust.md`, section 7). Compare the two outputs with `comparar_rest.py`.

Usage (standard library only):
  python3 tools/servidor/gravar_rest.py <port> <output.jsonl> [decisions] [--relogio] [--tipo LONG|QUICK]

The script has three parts, all through REST only:
1. **The input**: missing, invalid and another game's token, crooked JSON, fields of the wrong type, the
   spectator on each route, a game that does not exist, a method the route does not have.
2. **The rule refusals**: a card that is not in hand, repeating, undoing without a card, passing with a
   full hand, "finished" without a card, advancing in planning, undoing the resolution without an actor,
   an answer with an old `request_id` or from someone out of turn, gold cheat out of time, without
   permission, with a hero that does not exist and with a bad amount.
3. **The game**: Arien and Brogan playing up to `decisoes` moves (default 150), each request's option
   varying with the move number, a `ROLLBACK` when the request offers it, `advance` and the refusals
   above repeated at different moments (planning, resolution, attack, defense).

In part 3, on moves 6, 18 and 34, the first open request receives the crooked `request_id`s of `selecoes_tortas.py`
(`POST /input` without, null, number, list, object, empty and of 28 KB): both refuse and the view afterwards stays equal. At the end
of the script (final sweep) the request left open receives the whole malformed answers (`torta_final`: wrong
types, text in place of a number, huge indexes, `selection` missing, crooked `client_action_id`): Python
accepts them and asks again (200, new `request_id`), Rust refuses them (400 `Invalid selection`, same state); it stays
at the end because the drawn ids afterwards do not match. `comparar_rest.py` has the two differences in the `ALLOWED` table.

`--relogio`: the game is born with `time_control` (long deadlines: nothing expires during the probe) and the
probe checks `ready` (which only holds with a clock), playing before everyone is ready, the clock
running afterwards, and the end of the game (the clock stops). The `LONG` game does not end in a few hundred
moves; to see the end use `--tipo QUICK` and a high cap (the probe stops at the `winner`).

Each line of the file is `{"n", "rotulo", "metodo", "caminho", "status", "corpo"}`. The drawn ids
(`request_id`, 32 hexadecimals) become `<id1>`, `<id2>`... in the order they appear **in the output
itself**, and the game id becomes `<game>`: the two servers draw different ids, but the pattern
has to match.
"""

import argparse
import json
import re
import sys
import time
import urllib.error
import urllib.request

from selecoes_tortas import QUEBRA_O_PYTHON, corpos, pode_andar, selecoes

_args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
_args.add_argument("port", type=int)
_args.add_argument("saida")
_args.add_argument("decisoes", type=int, nargs="?", default=150)
_args.add_argument("--relogio", action="store_true")
_args.add_argument("--tipo", choices=["LONG", "QUICK"], default="LONG")
_opts = _args.parse_args()
PORT = _opts.port
MAX_DECISIONS = _opts.decisoes
RELOGIO = _opts.relogio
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
    "game_type": _opts.tipo,
    "time_control": TIME_CONTROL if RELOGIO else None,
    "player_names": {},
}
ID_RE = re.compile(r"\b[0-9a-f]{32}\b")
LONG_ID_RE = re.compile(r"[0-9a-f]{64,}")

out = open(_opts.saida, "w")
seen_ids = {}
counter = 0
GAME = ""


def anon(text):
    """The text with the game id and the drawn ids swapped for marks in the order of appearance."""
    text = text.replace(GAME, "<game>") if GAME else text

    def swap(m):
        return seen_ids.setdefault(m.group(0), f"<id{len(seen_ids) + 1}>")

    # The `request_id` repeated 900 times (`request-id-comprido`) comes back whole in the error: a single mark.
    return ID_RE.sub(swap, LONG_ID_RE.sub("<id-longo>", text))


def http(method, path, body=None, token=None, raw=None):
    data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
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


def call(label, method, path, token=None, body=None, raw=None):
    """A request: records the answer (with anonymous ids) and returns `(status, body read)`."""
    global counter
    status, text = http(method, path, body, token, raw)
    counter += 1
    try:
        parsed = json.loads(text)
    except ValueError:
        parsed = {"_texto": text}
    shown = parsed
    if method == "POST" and path == "/games" and status == 201:
        # The ids and tokens of the creation are drawn (or come from the seed, in Rust): only the shape counts.
        shown = {
            "game_id": "<game>",
            "player_tokens": [{**p, "token": "<token>"} for p in parsed["player_tokens"]],
            "spectator_token": "<token>",
        }
    line = {
        "n": counter,
        "rotulo": label,
        "metodo": method,
        "caminho": path.replace(GAME, "{id}") if GAME else path,
        "status": status,
        "corpo": json.loads(anon(json.dumps(shown, ensure_ascii=False))),
    }
    out.write(json.dumps(line, ensure_ascii=False) + "\n")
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


def torta_final(g, tokens):
    """What the probe does last: malformed answers to the request left open (final sweep).

    Python accepts the `selection` that the engine does not read and asks again, with a new `request_id` (200); Rust
    refuses it (400 `Invalid selection`) and leaves the state. That is why it is the end of the script (the drawn ids afterwards
    do not match), and each case reads the request again (`GET`) to send the current `request_id`.
    """
    request, token = None, None
    for who, tok in tokens:
        status, body = call(f"malformed, sees {who}", "GET", g, token=tok)
        if status == 200 and body.get("input_request"):
            request, token = body["input_request"], tok
            break
    if not request:
        return
    rid = request["request_id"]
    sel = [(label, (lambda r, v=value: {"request_id": r, "selection": v}))
           for label, value in selecoes(request) if label not in QUEBRA_O_PYTHON]
    sel += [(f"corpo {label}", (lambda r, l=label: {k: v for k, v in dict(corpos(request, r))[l].items() if k != "type"}))
            for label in ("sem-selection", "client-action-id-numero", "client-action-id-lista",
                          "client-action-id-comprido")]
    sel.sort(key=lambda c: pode_andar(c[0]))
    for label, build in sel:
        call(f"malformed {request['type']} {label}", "POST", g + "/input", token=token, body=build(rid))
        status, body = call(f"malformed sees after {label}", "GET", g, token=token)
        rid = (body.get("input_request") or {}).get("request_id") or rid


def main():
    global GAME
    # 1. The input that does not depend on a game.
    status, created = call("create", "POST", "/games", body=NEW)
    GAME = created["game_id"]
    tokens = {p["hero_id"]: p["token"] for p in created["player_tokens"]}
    spectator = created["spectator_token"]
    a, b = "hero_arien", "hero_brogan"
    ta, tb = tokens[a], tokens[b]
    g = f"/games/{GAME}"

    _, other = call("another game", "POST", "/games", body={**NEW, "time_control": None})
    other_token = other["player_tokens"][0]["token"]
    other_id = other["game_id"]

    routes = [
        ("GET", "", None),
        ("POST", "/ready", {"ready": True}),
        ("POST", "/cards", {"card_id": "x"}),
        ("POST", "/uncommit", None),
        ("POST", "/pass", None),
        ("POST", "/planning-done", None),
        ("POST", "/input", {"request_id": "x", "selection": 1}),
        ("POST", "/advance", None),
        ("POST", "/rollback", None),
        ("POST", "/cheats/gold", {"hero_id": a, "amount": 1}),
    ]
    for method, suffix, body in routes:
        name = suffix or "/"
        call(f"no token {name}", method, g + suffix, body=body)
        call(f"bad token {name}", method, g + suffix, token="nothing", body=body)
        call(f"another game's token {name}", method, g + suffix, token=other_token, body=body)
        call(f"spectator {name}", method, g + suffix, token=spectator, body=body)
        call(f"game that does not exist {name}", method, "/games/nonexistent" + suffix, token=ta, body=body)
    call("wrong method", "PUT", g, token=ta)
    call("wrong method /cards", "GET", g + "/cards", token=ta)
    call("POST on the game", "POST", g, token=ta)

    # 2. Crooked body (422), before the rule.
    for label, suffix, raw in [
        ("crooked json", "/cards", b"{not json"),
        ("empty body", "/cards", b""),
        ("null", "/cards", b"null"),
        ("list", "/cards", b"[1]"),
        ("text", "/cards", b'"x"'),
        ("card_id number", "/cards", b'{"card_id": 7}'),
        ("card_id missing", "/cards", b"{}"),
        ("request_id empty", "/input", b'{"request_id": "", "selection": 1}'),
        ("request_id number", "/input", b'{"request_id": 3}'),
        ("input with nothing", "/input", b"{}"),
        ("ready text", "/ready", b'{"ready": "maybe"}'),
        ("ready number 2", "/ready", b'{"ready": 2}'),
        ("ready missing", "/ready", b"{}"),
        ("gold with no fields", "/cheats/gold", b"{}"),
        ("gold amount text", "/cheats/gold", b'{"hero_id": "hero_arien", "amount": "lots"}'),
        ("gold amount fraction", "/cheats/gold", b'{"hero_id": "hero_arien", "amount": 1.5}'),
        ("gold hero_id number", "/cheats/gold", b'{"hero_id": 3, "amount": 1}'),
        # Final sweep: deep JSON and big body (Rust has a recursion and a size cap; see `comparar_rest.py`).
        ("nested json open", "/input", b"[" * 60000),
        ("nested json 100", "/input", b'{"request_id": "x", "selection": ' + b"[" * 100 + b"]" * 100 + b"}"),
        ("nested json 150", "/input", b'{"request_id": "x", "selection": ' + b"[" * 150 + b"]" * 150 + b"}"),
        ("100 KB body", "/input", b'{"request_id": "x", "selection": "' + b"y" * 100_000 + b'"}'),
        ("3 MB body", "/input", b'{"request_id": "x", "selection": "' + b"y" * 3_000_000 + b'"}'),
    ]:
        call(label, "POST", g + suffix, token=ta, raw=raw)
    call("crooked json without token", "POST", g + "/cards", raw=b"{not json")

    # 3. Seeing the table.
    for who, token in [("a", ta), ("b", tb), ("spectator", spectator)]:
        call(f"sees {who}", "GET", g, token=token)

    # 4. Planning refusals, and the cheat gold.
    call("ready without clock" if not RELOGIO else "ready", "POST", g + "/ready", token=ta, body={"ready": True})
    if RELOGIO:
        call("ready of b", "POST", g + "/ready", token=tb, body={"ready": True})
        call("ready unmarks", "POST", g + "/ready", token=ta, body={"ready": False})
        call("ready marks again", "POST", g + "/ready", token=ta, body={"ready": True})
        call("sees with clock", "GET", g, token=ta)
    call("card that is not mine", "POST", g + "/cards", token=ta, body={"card_id": "does_not_exist"})
    call("undo without card", "POST", g + "/uncommit", token=ta)
    call("finished without card", "POST", g + "/planning-done", token=ta)
    call("advance in planning", "POST", g + "/advance", token=ta)
    call("undo without actor", "POST", g + "/rollback", token=ta)
    call("input in planning", "POST", g + "/input", token=ta, body={"request_id": "x", "selection": 1})
    call("gold hero that does not exist", "POST", g + "/cheats/gold", token=ta, body={"hero_id": "nobody", "amount": 5})
    call("gold zero", "POST", g + "/cheats/gold", token=ta, body={"hero_id": a, "amount": 0})
    call("gold negative", "POST", g + "/cheats/gold", token=ta, body={"hero_id": a, "amount": -3})
    call("gold amount numeric text", "POST", g + "/cheats/gold", token=ta, body={"hero_id": a, "amount": "4"})
    call("gold from b to a", "POST", g + "/cheats/gold", token=tb, body={"hero_id": a, "amount": 2})
    _, view = call("sees a after the gold", "GET", g, token=ta)
    hand = own_hero(view["view"], a)["hand"]
    call("pass with a full hand", "POST", g + "/pass", token=ta)
    card = hand[0]["id"]
    call("play card", "POST", g + "/cards", token=ta, body={"card_id": card})
    call("play again", "POST", g + "/cards", token=ta, body={"card_id": hand[1]["id"]})
    call("a sees the card", "GET", g, token=ta)
    call("b sees a's card", "GET", g, token=tb)
    call("spectator sees", "GET", g, token=spectator)
    call("pass after playing", "POST", g + "/pass", token=ta)
    call("undo", "POST", g + "/uncommit", token=ta)
    call("undo again", "POST", g + "/uncommit", token=ta)
    call("finished after undoing", "POST", g + "/planning-done", token=ta)
    call("play once more", "POST", g + "/cards", token=ta, body={"card_id": hand[2]["id"]})
    call("finished with card", "POST", g + "/planning-done", token=ta)

    # 5. The game: each player answers through REST; refusals and deviations scattered around.
    heroes = [(a, ta), (b, tb)]
    decisions = 0
    probes_done = set()
    i = 0
    while decisions < MAX_DECISIONS:
        i += 1
        moved = False
        for hero, token in heroes:
            status, body = call(f"sees {hero[5:]} ({i})", "GET", g, token=token)
            if body.get("winner"):
                break
            request = body.get("input_request")
            phase = body["view"]["phase"]
            mine = own_hero(body["view"], hero)
            if request:
                # Occasional deviations before answering.
                if request.get("can_rollback") and "rollback" not in probes_done and i > 3:
                    probes_done.add("rollback")
                    other_hero = b if hero == a else a
                    other_token_ = tb if hero == a else ta
                    call(f"rollback by someone who does not answer ({i})", "POST", g + "/rollback", token=other_token_)
                    call(f"input by someone out of turn ({i})", "POST", g + "/input", token=other_token_,
                         body={"request_id": request["request_id"], "selection": 1})
                    call(f"input with old request_id ({i})", "POST", g + "/input", token=token,
                         body={"request_id": "ab" * 16, "selection": pick(request, hero, i)})
                    call(f"gold in the resolution ({i})", "POST", g + "/cheats/gold", token=token,
                         body={"hero_id": hero, "amount": 1})
                    call(f"plan in the resolution ({i})", "POST", g + "/cards", token=token,
                         body={"card_id": hand[0]["id"]})
                    call(f"undo in the resolution ({i})", "POST", g + "/uncommit", token=token)
                    call(f"pass in the resolution ({i})", "POST", g + "/pass", token=token)
                    call(f"finished in the resolution ({i})", "POST", g + "/planning-done", token=token)
                    call(f"rollback by the one responsible ({i})", "POST", g + "/rollback", token=token)
                    status, body = call(f"sees after the rollback ({i})", "GET", g, token=token)
                    request = body.get("input_request")
                    if not request:
                        continue
                if i in (6, 18, 34) and f"bad{i}" not in probes_done:
                    # Crooked `request_id` (final sweep): both servers refuse without touching the state.
                    probes_done.add(f"bad{i}")
                    for label, msg in corpos(request, request["request_id"]):
                        if label == "sem-request-id" or label.startswith("request-id-"):
                            msg.pop("type")
                            call(f"malformed body {label} ({i})", "POST", g + "/input", token=token, body=msg)
                    status, body = call(f"sees after the malformed ones ({i})", "GET", g, token=token)
                    request = body.get("input_request")
                    if not request:
                        continue
                if i in (9, 21, 40) and f"advance{i}" not in probes_done:
                    probes_done.add(f"advance{i}")
                    call(f"advance with an open request ({i})", "POST", g + "/advance", token=token)
                    status, body = call(f"sees after advancing ({i})", "GET", g, token=token)
                    request = body.get("input_request")
                    if not request:
                        continue
                selection = pick(request, hero, i)
                status, body = call(f"answers {hero[5:]} ({i})", "POST", g + "/input", token=token,
                                    body={"request_id": request["request_id"], "selection": selection})
                if status == 200:
                    decisions += 1
                    moved = True
                if i in (15, 30) and f"dup{i}" not in probes_done:
                    probes_done.add(f"dup{i}")
                    call(f"answers again ({i})", "POST", g + "/input", token=token,
                         body={"request_id": request["request_id"], "selection": selection})
            elif phase == "PLANNING":
                if mine["current_turn_card"] is None:
                    if mine["hand"]:
                        call(f"plays {hero[5:]} ({i})", "POST", g + "/cards", token=token,
                             body={"card_id": mine["hand"][i % len(mine["hand"])]["id"]})
                    else:
                        call(f"passes {hero[5:]} ({i})", "POST", g + "/pass", token=token)
                    decisions += 1
                    moved = True
                elif i in (4, 11) and f"unc{i}" not in probes_done:
                    # Thinking again: undo and play another.
                    probes_done.add(f"unc{i}")
                    call(f"undoes {hero[5:]} ({i})", "POST", g + "/uncommit", token=token)
                    mine = own_hero(call(f"sees again {hero[5:]} ({i})", "GET", g, token=token)[1]["view"], hero)
                    if mine["hand"]:
                        call(f"plays another {hero[5:]} ({i})", "POST", g + "/cards", token=token,
                             body={"card_id": mine["hand"][-1]["id"]})
                    moved = True
        else:
            if not moved:
                # Nobody had anything to do: tries to unstick the way the interface would.
                status, _ = call(f"advance stalled ({i})", "POST", g + "/advance", token=ta)
                if status != 200 or i > MAX_DECISIONS * 3:
                    break
            continue
        break  # a `winner`

    for who, token in [("a", ta), ("b", tb), ("spectator", spectator)]:
        call(f"end, sees {who}", "GET", g, token=token)
    call("end, play afterwards", "POST", g + "/cards", token=ta, body={"card_id": card})
    call("end, pass", "POST", g + "/pass", token=ta)
    call("end, gold", "POST", g + "/cheats/gold", token=ta, body={"hero_id": a, "amount": 1})
    call("end, rollback", "POST", g + "/rollback", token=ta)
    call("end, advance", "POST", g + "/advance", token=ta)
    torta_final(g, [("a", ta), ("b", tb)])
    out.close()
    print(f"{counter} requests recorded in {_opts.saida}")


main()
