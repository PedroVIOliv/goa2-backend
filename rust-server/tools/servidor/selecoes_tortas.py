"""Malformed answers to an open request: the battery that `gravar_sessao.py --torta` and `gravar_rest.py`
send to the server (item 5 of the final sweep, `docs/varredura-python.md`).

`selecoes(req)` returns `(label, value)` for the `selection` field of a `SUBMIT_INPUT` (or of the body of
`POST /games/{id}/input`) when `req` is the open request of whoever answers: wrong types, text
in place of a number, huge indexes, tiles off the map, ids that do not exist, deeply nested junk,
giant text and, for each request type, the right shape wrapped the wrong way. `corpos(req,
request_id)` returns the whole messages with a defect in the rest of the body (`request_id` missing,
null, number, list; crooked `client_action_id`; missing `selection` field).

The same script goes to Python and Rust and the answers have to match (the intentional differences are
in `docs/pesquisa/servidor-rust.md`, section 7). No answer may change the state: the probe checks
with a `GET_VIEW` after each one.
"""


def nested(depth, leaf=1):
    """`[[[...leaf...]]]` with `depth` levels (`serde_json` accepts up to 128, Python more)."""
    value = leaf
    for _ in range(depth):
        value = [value]
    return value


def nested_object(depth):
    value = {"q": 0, "r": 0, "s": 0}
    for _ in range(depth):
        value = {"a": value}
    return value


def offered(req):
    """The options the request offers, in the form the client returns (`pick` of `gravar_sessao.py`)."""
    t = req["type"]
    if t in ("SELECT_UNIT", "SELECT_UNIT_OR_TOKEN", "SELECT_NUMBER", "SELECT_CARD", "SELECT_HEX"):
        return list(req["valid_options"])
    if t in ("CHOOSE_ACTION", "SELECT_OPTION", "SELECT_CARD_OR_PASS"):
        return [o["id"] for o in req["options"]]
    if t == "CONFIRM_PASSIVE":
        return list(req["options"])
    if t == "CHOOSE_ACTOR":
        return list(req["player_ids"])
    if t in ("CHOOSE_RESPAWN", "CHOOSE_RESPAWN_HEX"):
        return list(req.get("options") or req.get("valid_hexes") or [])
    return []


def selecoes(req):
    cases = [
        ("nulo", None),
        ("verdadeiro", True),
        ("falso", False),
        ("zero", 0),
        ("menos-um", -1),
        ("um", 1),
        ("decimal", 1.5),
        ("decimal-inteiro", 2.0),
        ("enorme", 10**30),
        ("2-63", 2**63),
        ("menos-2-63-1", -(2**63) - 1),
        ("texto-vazio", ""),
        ("texto", "qualquer coisa"),
        ("texto-numero", "1"),
        ("texto-numero-negativo", "-1"),
        ("texto-numero-enorme", "9" * 40),
        ("texto-numero-espaco", " 1 "),
        ("texto-numero-expoente", "1e3"),
        ("texto-longo", "x" * 50_000),
        ("texto-unicode", "‮\U0001f600é"),
        ("texto-nul", "a\x00b"),
        ("lista-vazia", []),
        ("lista-um", [1]),
        ("lista-numeros", [1, 2, 3]),
        ("lista-aninhada-100", nested(100)),
        ("lista-aninhada-120", nested(120)),
        ("objeto-vazio", {}),
        ("objeto-id", {"id": "x"}),
        ("objeto-aninhado-100", nested_object(100)),
        ("hex-zero", {"q": 0, "r": 0, "s": 0}),
        ("hex-enorme", {"q": 10**9, "r": -(10**9), "s": 0}),
        ("hex-enorme-30", {"q": 10**30, "r": -(10**30), "s": 0}),
        ("hex-soma-errada", {"q": 1, "r": 1, "s": 1}),
        ("hex-sem-s", {"q": 1, "r": 1}),
        ("hex-texto", {"q": "a", "r": "b", "s": "c"}),
        ("hex-texto-numero", {"q": "0", "r": "0", "s": "0"}),
        ("hex-decimal", {"q": 0.5, "r": -0.5, "s": 0}),
        ("hex-nulo", {"q": None, "r": None, "s": None}),
        ("hex-lista", [0, 0, 0]),
        ("id-que-nao-existe", "hero_ninguem"),
        ("carta-que-nao-existe", "nao_existe"),
        ("confirma", "CONFIRM"),
        ("pula", "SKIP"),
        ("sim", "YES"),
        ("nao", "NO"),
        ("passa", "PASS"),
        ("minusculo", "confirm"),
    ]
    options = offered(req)
    if options:
        first = options[0]
        cases += [
            ("opcao-embrulhada-lista", [first]),
            ("opcao-embrulhada-id", {"id": first}),
            ("opcao-embrulhada-valor", {"value": first}),
            ("opcao-como-texto", str(first)),
            ("opcao-com-lixo-no-fim", f"{first} "),
            ("opcao-repetida", [first, first]),
            ("ultima-mais-um", options[-1] if isinstance(options[-1], (dict, list)) else str(options[-1]) + "x"),
        ]
        if isinstance(first, dict):
            cases += [
                ("opcao-sem-um-campo", {k: v for k, v in list(first.items())[1:]}),
                ("opcao-com-campo-extra", {**first, "extra": [1, 2]}),
                ("opcao-campos-trocados", {k: -v if isinstance(v, int) and not isinstance(v, bool) else v
                                           for k, v in first.items()}),
                ("opcao-campos-enormes", {k: 10**12 if isinstance(v, int) and not isinstance(v, bool) else v
                                          for k, v in first.items()}),
            ]
    if req["type"] == "UPGRADE_PHASE":
        cases += [
            ("upgrade-sem-carta", {"hero_id": "hero_arien"}),
            ("upgrade-carta-nula", {"hero_id": "hero_arien", "card_id": None}),
            ("upgrade-heroi-numero", {"hero_id": 5, "card_id": "x"}),
            ("upgrade-carta-lista", {"hero_id": "hero_arien", "card_id": ["x"]}),
        ]
    # What can be a valid answer (and walk the game) goes last: after it the request changes.
    cases.sort(key=lambda c: pode_andar(c[0]))
    return cases


# The cases that can be a valid answer to the request (and walk the game on both servers).
MAYBE = {"zero", "um", "texto-numero", "texto-numero-espaco", "hex-zero", "confirma", "pula", "sim",
         "nao", "passa", "minusculo", "ultima-mais-um"}


# Answers that bring Python down (defect 8 of `docs/defeitos-do-python.md`: a `card_id` that is not text in the
# `UPGRADE_PHASE` gives a `TypeError` inside `process_stack`, the connection drops and the game is left with no step to receive
# an answer). They go last and in `torta-dif-*` connections: after them Python no longer answers anything.
QUEBRA_O_PYTHON = {"upgrade-carta-lista"}


def pode_andar(label):
    return label in MAYBE or label.startswith("opcao-")


def corpos(req, request_id):
    """`SUBMIT_INPUT` messages with the defect outside the `selection` (the selection is the first option)."""
    options = offered(req)
    sel = options[0] if options else 1
    return [
        ("sem-request-id", {"type": "SUBMIT_INPUT", "selection": sel}),
        ("request-id-nulo", {"type": "SUBMIT_INPUT", "request_id": None, "selection": sel}),
        ("request-id-numero", {"type": "SUBMIT_INPUT", "request_id": 7, "selection": sel}),
        ("request-id-lista", {"type": "SUBMIT_INPUT", "request_id": [request_id], "selection": sel}),
        ("request-id-objeto", {"type": "SUBMIT_INPUT", "request_id": {"id": request_id}, "selection": sel}),
        ("request-id-vazio", {"type": "SUBMIT_INPUT", "request_id": "", "selection": sel}),
        ("request-id-comprido", {"type": "SUBMIT_INPUT", "request_id": request_id * 900, "selection": sel}),
        ("sem-selection", {"type": "SUBMIT_INPUT", "request_id": request_id}),
        ("client-action-id-numero", {"type": "SUBMIT_INPUT", "request_id": request_id,
                                     "selection": 10**30, "client_action_id": 5}),
        ("client-action-id-lista", {"type": "SUBMIT_INPUT", "request_id": request_id,
                                    "selection": 10**30, "client_action_id": [1]}),
        ("client-action-id-comprido", {"type": "SUBMIT_INPUT", "request_id": request_id,
                                       "selection": 10**30, "client_action_id": "c" * 10_000}),
    ]
