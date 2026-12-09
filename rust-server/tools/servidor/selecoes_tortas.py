"""Respostas tortas a um pedido em aberto: a bateria que `gravar_sessao.py --torta` e `gravar_rest.py`
mandam ao servidor (item 5 da varredura final, `docs/varredura-python.md`).

`selecoes(req)` devolve `(rótulo, valor)` para o campo `selection` de um `SUBMIT_INPUT` (ou do corpo de
`POST /games/{id}/input`) quando `req` é o pedido em aberto de quem responde: tipos errados, texto
no lugar de número, índices enormes, casas fora do mapa, ids que não existem, lixo aninhado fundo,
texto gigante e, para cada tipo de pedido, a forma certa embrulhada do jeito errado. `corpos(req,
request_id)` devolve as mensagens inteiras com defeito no resto do corpo (`request_id` ausente,
nulo, número, lista; `client_action_id` torto; campo `selection` ausente).

O mesmo roteiro vai ao Python e ao Rust e as respostas têm de bater (as diferenças de propósito estão
em `docs/pesquisa/servidor-rust.md`, seção 7). Nenhuma resposta pode mudar o estado: a sonda confere
com um `GET_VIEW` depois de cada uma.
"""


def nested(depth, leaf=1):
    """`[[[...leaf...]]]` com `depth` níveis (o `serde_json` aceita até 128, o Python mais)."""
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
    """As opções que o pedido oferece, na forma que o cliente devolve (`pick` de `gravar_sessao.py`)."""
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
    # O que pode ser uma resposta válida (e andar a partida) vai por último: depois dela o pedido muda.
    cases.sort(key=lambda c: pode_andar(c[0]))
    return cases


# Os casos que podem ser uma resposta válida ao pedido (e andar a partida nos dois servidores).
MAYBE = {"zero", "um", "texto-numero", "texto-numero-espaco", "hex-zero", "confirma", "pula", "sim",
         "nao", "passa", "minusculo", "ultima-mais-um"}


# Respostas que derrubam o Python (defeito 8 de `docs/defeitos-do-python.md`: um `card_id` que não é texto no
# `UPGRADE_PHASE` dá `TypeError` dentro de `process_stack`, a conexão cai e a partida fica sem passo para receber
# resposta). Vão por último e em conexões `torta-dif-*`: depois delas o Python não responde mais a nada.
QUEBRA_O_PYTHON = {"upgrade-carta-lista"}


def pode_andar(label):
    return label in MAYBE or label.startswith("opcao-")


def corpos(req, request_id):
    """Mensagens de `SUBMIT_INPUT` com o defeito fora da `selection` (a seleção é a primeira opção)."""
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
