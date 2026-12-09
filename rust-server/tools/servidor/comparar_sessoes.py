"""Compara duas sessões gravadas por `gravar_sessao.py`: a do Python (referência) e a do Rust.

Quadro a quadro, **por conexão** (a ordem entre conexões diferentes não conta; a de dentro de cada
conexão tem de bater). Só passa o que está na lista de diferenças permitidas
(`docs/pesquisa/servidor-rust.md`, seção 7); a lista é impressa no fim, com a contagem de quantas
vezes cada uma foi usada. Qualquer outra diferença sai com o caminho e os dois valores, e o
comando termina com código 1.

Uso:
  python3 tools/servidor/comparar_sessoes.py <python.jsonl> <rust.jsonl> [--sem-visao]
      [--sem-desfazer] [--sondas <python.txt> <rust.txt>]

`--sem-visao`: enquanto a visão por jogador não chega ao Rust (fatia F1a), ignora o conteúdo de
`view` e o que o filtro de visibilidade apagaria para quem não é o autor da jogada (os valores
dentro de `metadata` dos eventos que chegam por `STATE_UPDATE` sem `client_action_id`). Todo o resto
tem de bater: tipos e ordem das mensagens, padrão dos `request_id`, `ACTION_RESULT`, pedidos para
quem decide, erros e os eventos de quem jogou.

`--sem-desfazer`: ignora a chave `can_rollback` dos pedidos (serve a um servidor com o desfazer
desligado). Sem ela, `can_rollback` é comparado como qualquer chave (presença e posição), e a
resposta ao `ROLLBACK` também.

`--sondas`: compara também a saída de texto das duas sondas (erros do REST, listas, handshakes).

Partida com relógio (`gravar_sessao.py --relogio`, F6): o `clock` da visão é conferido campo a campo
(estado, quem está ativo, prontos, pausa, as marcas de cada jogador); só os tempos saem do relógio de
parede de cada servidor e valem com tolerância (`CLOCK_TOLERANCE_MS`). Depois de um rewind aprovado o
Python fica sem relógio (defeito 2 de `docs/defeitos-do-python.md`) e o Rust o mantém: é a diferença
permitida "clock depois do rewind".
"""

import argparse
import json
import re
import sys
from collections import Counter
from difflib import SequenceMatcher

# Ids sorteados: o comparador traduz pelo primeiro aparecimento, então o padrão tem de bater.
ID_KEYS = ("request_id", "ping_id", "proposal_id", "token")
# Tempos.
TIME_KEYS = ("expires_at", "ts", "created_at")
# Quanto dois relógios de parede (o do Python e o do Rust) podem destoar num tempo do relógio de
# partida, em ms: a sonda espera o mesmo em cada um, mas cada servidor responde na sua hora.
CLOCK_TOLERANCE_MS = 1500

used = Counter()  # quantas vezes cada diferença permitida foi usada
exercised = Counter()  # o que a comparação viu e bateu (não é diferença: mostra a cobertura)
diffs = []  # diferenças fora da lista
translate = {k: ({}, {}) for k in ID_KEYS}  # chave -> (python->rust, rust->python)


state = {"rewound": False}  # nesta conexão já houve um rewind aprovado


def allow(name):
    used[name] += 1


def differ(path, a, b, note=""):
    diffs.append((path, a, b, note))


def short(value, n=160):
    text = json.dumps(value, ensure_ascii=False)
    return text if len(text) <= n else text[: n - 3] + "..."


def check_id(path, key, a, b):
    """`a` do Python e `b` do Rust são o mesmo id sorteado, pelo primeiro aparecimento."""
    py_to_rs, rs_to_py = translate[key]
    if a not in py_to_rs and b not in rs_to_py:
        py_to_rs[a] = b
        rs_to_py[b] = a
        allow(f"{key}: id sorteado (traduzido pelo primeiro aparecimento)")
    elif py_to_rs.get(a) == b and rs_to_py.get(b) == a:
        pass
    else:
        differ(path, a, b, f"{key}: o padrão dos ids não bate (já visto como {py_to_rs.get(a)!r})")


def erased(py, rs):
    """O que o filtro de visibilidade do Python apaga: `py` é `None` e `rs` tem o valor."""
    return py is None and rs is not None


def cmp_metadata(path, py, rs):
    """`metadata` de um evento visto por quem não jogou: valores apagados pelo filtro valem."""
    if isinstance(py, dict) and isinstance(rs, dict):
        for k in py.keys() | rs.keys():
            if k not in py or k not in rs:
                differ(f"{path}.{k}", py.get(k, "<ausente>"), rs.get(k, "<ausente>"), "chave só de um lado")
            elif k == "token_type" and py[k] == "mine":
                allow("metadata: o filtro mostra a ficha virada como mine")
            else:
                cmp_metadata(f"{path}.{k}", py[k], rs[k])
    elif isinstance(py, list) and isinstance(rs, list):
        if len(py) == len(rs):
            for i, (x, y) in enumerate(zip(py, rs)):
                cmp_metadata(f"{path}[{i}]", x, y)
        elif len(py) < len(rs):
            # O filtro compacta listas de carta ou magia: o Python é o Rust sem alguns itens.
            it = iter(rs)
            if all(any(cmp_silent(x, y) for y in it) for x in py):
                allow("metadata: lista de cartas compactada pelo filtro")
            else:
                differ(path, py, rs, "lista diferente")
        else:
            differ(path, py, rs, "lista mais longa no Python")
    elif erased(py, rs):
        allow("metadata: valor apagado (null) pelo filtro de visibilidade")
    elif py != rs:
        differ(path, py, rs)


def cmp_silent(py, rs):
    if py is None:
        return True
    if isinstance(py, dict) and isinstance(rs, dict):
        return py.keys() == rs.keys() and all(cmp_silent(py[k], rs[k]) for k in py)
    if isinstance(py, list) and isinstance(rs, list):
        return len(py) == len(rs) and all(cmp_silent(x, y) for x, y in zip(py, rs))
    return py == rs


def cmp_clock(path, py, rs):
    """O `clock` da visão: tudo igual, menos os tempos (tolerância) e os ids sorteados."""
    if py is None and rs is None:
        return
    if py is None and isinstance(rs, dict) and state["rewound"]:
        allow("clock depois do rewind: o Python perde o relógio (defeito 2), o Rust o mantém")
        return
    if not (isinstance(py, dict) and isinstance(rs, dict)):
        differ(path, short(py, 80), short(rs, 80), "relógio de um lado só")
        return
    exercised["relógios da visão comparados (estado, ativo, prontos, pausa, jogadores)"] += 1
    if list(py) != list(rs):
        differ(path, list(py), list(rs), "chaves do relógio")
    for k in py:
        if k not in rs:
            continue
        sub, a, b = f"{path}.{k}", py[k], rs[k]
        if k == "server_now_ms":
            allow("clock.server_now_ms: hora do servidor")
        elif k == "pause":
            if (a is None) != (b is None) or (a and a.get("requested_by") != b.get("requested_by")):
                differ(sub, a, b)
            elif a:
                allow("clock.pause.since_ms: hora do servidor")
        elif k == "active" and isinstance(a, dict) and isinstance(b, dict):
            for key in a.keys() | b.keys():
                if key == "request_id":
                    if isinstance(a.get(key), str) and isinstance(b.get(key), str):
                        check_id(f"{sub}.{key}", "request_id", a[key], b[key])
                    elif a.get(key) != b.get(key):
                        differ(f"{sub}.{key}", a.get(key), b.get(key))
                elif a.get(key) != b.get(key):
                    differ(f"{sub}.{key}", a.get(key), b.get(key))
        elif k == "players" and isinstance(a, dict) and isinstance(b, dict):
            if list(a) != list(b):
                differ(sub, list(a), list(b), "jogadores do relógio")
            for hero in a.keys() & b.keys():
                for key in a[hero].keys() | b[hero].keys():
                    x, y = a[hero].get(key), b[hero].get(key)
                    if key.endswith("_ms") and isinstance(x, int) and isinstance(y, int):
                        if abs(x - y) > CLOCK_TOLERANCE_MS:
                            differ(f"{sub}.{hero}.{key}", x, y, f"mais de {CLOCK_TOLERANCE_MS} ms de diferença")
                        else:
                            allow(f"clock: tempos dos jogadores dentro de {CLOCK_TOLERANCE_MS} ms (relógio de parede)")
                    elif x != y:
                        differ(f"{sub}.{hero}.{key}", x, y)
        elif a != b:
            differ(sub, a, b)


def cmp_value(path, py, rs, ctx):
    if isinstance(py, dict) and isinstance(rs, dict):
        if ctx["sem_desfazer"] and ("can_rollback" in py or "can_rollback" in rs):
            allow("can_rollback: ignorado (--sem-desfazer)")
            py = {k: v for k, v in py.items() if k != "can_rollback"}
            rs = {k: v for k, v in rs.items() if k != "can_rollback"}
        elif "can_rollback" in py and "type" in py and "prompt" in py:
            exercised["pedidos com can_rollback comparados (chave e posição)"] += 1
        if list(py.keys()) != list(rs.keys()):
            if set(py) == set(rs):
                differ(path, list(py), list(rs), "mesmas chaves, ordem diferente")
            else:
                differ(path, sorted(set(py) - set(rs)), sorted(set(rs) - set(py)), "chaves só de um lado (Python | Rust)")
        for k in py:
            if k not in rs:
                continue
            sub = f"{path}.{k}"
            if k == "clock" and sub.endswith(".view.clock"):
                cmp_clock(sub, py[k], rs[k])
            elif k in TIME_KEYS:
                allow(f"{k}: tempo")
            elif k in ID_KEYS and isinstance(py[k], str) and isinstance(rs[k], str):
                check_id(sub, k, py[k], rs[k])
            elif k == "id" and ".starting_position.requests[" in path and isinstance(py[k], str):
                # O pedido de troca de posição: o mesmo namespace do `request_id` que o cliente
                # devolve em `respond_swap`.
                check_id(sub, "request_id", py[k], rs[k])
            elif k == "view" and ctx["sem_visao"] and ctx["top"]:
                if isinstance(py[k], dict) and isinstance(rs[k], dict):
                    allow("view: conteúdo ignorado (--sem-visao, F1a)")
                else:
                    differ(sub, short(py[k], 40), short(rs[k], 40), "view tem de ser objeto nos dois")
            elif k == "events" and ctx["tolerant_events"] and ctx["top"]:
                cmp_events(sub, py[k], rs[k])
            else:
                cmp_value(sub, py[k], rs[k], {**ctx, "top": False})
    elif isinstance(py, list) and isinstance(rs, list):
        if len(py) != len(rs):
            differ(path, f"{len(py)} itens", f"{len(rs)} itens", "listas de tamanhos diferentes")
        for i, (x, y) in enumerate(zip(py, rs)):
            cmp_value(f"{path}[{i}]", x, y, {**ctx, "top": False})
    elif type(py) is not type(rs) and not (isinstance(py, (int, float)) and isinstance(rs, (int, float))):
        differ(path, py, rs, "tipos diferentes")
    elif (
        path.endswith(".ERROR.detail")
        and isinstance(py, str)
        and isinstance(rs, str)
        and py.startswith("1 validation error for InputResponse")
        and rs == "request_id must be a string"
    ):
        # F8: o texto do `ValidationError` do Pydantic para um `request_id` que não é texto.
        allow("SUBMIT_INPUT: texto do ValidationError do Pydantic para um request_id que não é texto")
    elif (
        path.endswith(".ERROR.detail")
        and isinstance(py, str)
        and isinstance(rs, str)
        and py.startswith("1 validation error for Hex")
        and rs.startswith("Invalid destination")
    ):
        # F11: o texto do `ValidationError` do Pydantic para um `destination` que não é um hex.
        allow("STARTING_POSITION: texto do ValidationError do Pydantic para um destino que não é hex")
    elif path.endswith(".ERROR.detail") and isinstance(py, str) and isinstance(rs, str) and ping_diff(path, py, rs):
        pass
    elif py != rs:
        # Um texto com ids sorteados dentro (o `ERROR` de `request_id` velho cita o pedido em
        # aberto): igual se o resto bate e cada id é o mesmo, pelo primeiro aparecimento.
        a, b = HEX32.findall(py) if isinstance(py, str) else [], HEX32.findall(rs) if isinstance(rs, str) else []
        if a and len(a) == len(b) and HEX32.sub("<id>", py) == HEX32.sub("<id>", rs):
            for x, y in zip(a, b):
                check_id(path, "request_id", x, y)
        else:
            differ(path, py, rs)


# Lote B, `PING` de carta e de casa: onde o texto do erro difere de propósito (seção 7). O status é o mesmo
# (`ERROR`, a conexão segue); muda o texto, e só nestes casos: o do `ValidationError` do Pydantic para um hex
# cuja soma não dá zero, e o inteiro além de 64 bits (o Python lê como `int`; o `serde_json`, sem a
# precisão arbitrária, lê como número fracionário, como o `1e30`).
PING_DIFFS = (
    ("ping-casa-s-errado", "1 validation error for Hex", "PING hex is not on the board",
     "PING: texto do ValidationError do Pydantic para um hex cuja soma não é zero"),
    ("ping-casa-enorme", "PING hex is not on the board", "PING hex coordinates must be integers",
     "PING: coordenada inteira além de 64 bits (o Rust a lê como número fracionário)"),
    ("ping-indice-enorme", "PING card target is not currently on the table",
     "PING card target zone requires a non-negative index",
     "PING: índice inteiro além de 64 bits (o Rust o lê como número fracionário)"),
)


def ping_diff(path, py, rs):
    """Registra e devolve `True` se `py` e `rs` são uma das diferenças de texto do `PING` da lista."""
    for label, py_text, rs_text, note in PING_DIFFS:
        if label in path and py.startswith(py_text) and rs == rs_text:
            allow(note)
            return True
    return False


def cmp_events(path, py, rs):
    """Eventos recebidos por quem não jogou: tudo igual, menos o que o filtro apaga em `metadata`."""
    if not (isinstance(py, list) and isinstance(rs, list)) or len(py) != len(rs):
        differ(path, short(py, 60), short(rs, 60), "lista de eventos diferente")
        return
    for i, (x, y) in enumerate(zip(py, rs)):
        if not (isinstance(x, dict) and isinstance(y, dict)) or list(x) != list(y):
            differ(f"{path}[{i}]", short(x, 80), short(y, 80), "evento com chaves diferentes")
            continue
        for k in x:
            if k == "metadata":
                cmp_metadata(f"{path}[{i}].metadata", x[k], y[k])
            else:
                cmp_value(f"{path}[{i}].{k}", x[k], y[k], {**NO_CTX})


def signature(fr):
    if fr["dir"] == "close":
        return f"close:{fr.get('code')}"
    if "raw" in fr:
        return f"{fr['dir']}:RAW"
    m = fr["msg"]
    extra = f":{m['result_type']}" if m.get("type") == "ACTION_RESULT" else ""
    kind = m.get("type")
    # A sonda da sala manda `type` que não é texto (número, lista, objeto): a assinatura só mostra o texto.
    return f"{fr['dir']}:{kind if isinstance(kind, str) or kind is None else 'RAW'}{extra}"


NO_CTX = {"sem_visao": False, "sem_desfazer": False, "tolerant_events": False, "top": False}


def cmp_frame(where, py, rs, sem_visao, sem_desfazer):
    if py["dir"] == "close":
        if (py.get("code"), py.get("reason")) != (rs.get("code"), rs.get("reason")):
            differ(where, (py.get("code"), py.get("reason")), (rs.get("code"), rs.get("reason")), "fechamento")
        return
    if "raw" in py or "raw" in rs:
        if py.get("raw") != rs.get("raw"):
            differ(where, py.get("raw"), rs.get("raw"), "texto enviado")
        return
    msg_py, msg_rs = py["msg"], rs["msg"]
    if py["dir"] == "send" and msg_py.get("type") == "ROLLBACK":
        exercised["ROLLBACK enviados"] += 1
    # Quem jogou recebe os próprios eventos inteiros (`client_action_id`); os outros, o que o
    # filtro deixa passar. O `ACTION_RESULT` é sempre do autor.
    mine = msg_py.get("type") == "ACTION_RESULT" or "client_action_id" in msg_py
    ctx = {
        "sem_visao": sem_visao,
        "sem_desfazer": sem_desfazer,
        "tolerant_events": sem_visao and msg_py.get("type") == "STATE_UPDATE" and not mine,
        "top": True,
    }
    cmp_value(f"{where}.{msg_py.get('type')}", msg_py, msg_rs, ctx)


# F8, `gravar_sessao.py --sala`: onde o Rust responde diferente do Python **de propósito** (seção 7 do
# desenho). Cada conexão `sala-dif-*` não é comparada quadro a quadro: o que o Rust tem de responder
# está aqui, e o que o Python fez fica registrado na contagem das diferenças usadas.
SALA_DIF = {
    "sala-dif-nao-objeto-lista": ("ERROR", "Message must be a JSON object"),
    "sala-dif-nao-objeto-nulo": ("ERROR", "Message must be a JSON object"),
    "sala-dif-nao-objeto-numero": ("ERROR", "Message must be a JSON object"),
    "sala-dif-nao-objeto-texto": ("ERROR", "Message must be a JSON object"),
    "sala-dif-espectador-nao-objeto": ("ERROR", "Message must be a JSON object"),
    # O Python aceita `NaN` (fora do JSON) e um texto aninhado além de 128 níveis; o Rust os recusa
    # como qualquer texto que não é JSON.
    "sala-dif-tipo-lista": ("ERROR", "Unknown message type: ['a']"),
    "sala-dif-tipo-objeto": ("ERROR", "Unknown message type: {'a': 1}"),
    "sala-dif-nan": ("ERROR", "Invalid JSON"),
    "sala-dif-aninhado-fechado": ("ERROR", "Invalid JSON"),
    # Quadro binário com JSON válido: o Rust lê como texto, o Python derruba a conexão.
    "sala-dif-binario": ("STATE_UPDATE", None),
}


def check_sala_dif(conn, py, rs):
    kind, detail = SALA_DIF[conn]
    got = [(f["msg"].get("type"), f["msg"].get("detail")) for f in rs if f["dir"] == "recv"]
    if got[1:] != [(kind, detail)]:
        differ(conn, f"{kind}: {detail}", got[1:], "o Rust devia responder isto à entrada inválida")
        return
    what = " ".join(signature(f) for f in py[1:]) or "nada"
    allow(f"entrada inválida (F8) {conn[len('sala-dif-'):]}: Rust responde {kind}; Python: {what}")


# Varredura final, `gravar_sessao.py --torta`, as respostas que o Rust trata diferente de propósito:
# (1) a mensagem acima do teto do Rust (`GOA2_MAX_MESSAGE_BYTES`, 64 KiB) fecha a conexão com 1009; o Python (teto de
# 16 MiB) a processa como qualquer resposta torta; (2) `dif-upgrade-carta-lista`: o `card_id` que não é texto no
# `UPGRADE_PHASE` derruba a conexão do Python (`TypeError` em `process_stack`, defeito 8) e deixa a partida sem passo
# para receber resposta; o Rust pergunta de novo.
TORTA_DIF = {"torta-dif-gigante", "torta-dif-upgrade-carta-lista"}


def check_torta_dif(conn, py, rs):
    what = " ".join(signature(f) for f in py[1:]) or "nada"
    if conn == "torta-dif-gigante":
        closes = [f for f in rs if f["dir"] == "close"]
        if not closes or closes[-1].get("code") != 1009:
            differ(conn, 1009, [f["dir"] for f in rs], "o Rust devia fechar com 1009 uma mensagem acima do teto")
            return
        allow(f"mensagem acima do teto (varredura final): Rust fecha com 1009; Python: {what}")
        return
    got = torta_outcome(rs)
    if got != [("ACTION_RESULT", "INPUT_NEEDED"), ("STATE_UPDATE", "UPGRADE_PHASE")]:
        differ(conn, "ACTION_RESULT INPUT_NEEDED + STATE_UPDATE UPGRADE_PHASE", got, "o Rust devia perguntar de novo")
        return
    allow("`card_id` que não é texto no UPGRADE_PHASE (defeito 8 do Python): o Python derruba a conexão e trava a "
          f"partida; o Rust pergunta de novo. Python: {what}")


LONG_HEX = re.compile(r"[0-9a-f]{32,}")  # o `request_id` sorteado, e o `corpo-request-id-comprido` (ele repetido)


def torta_outcome(frames):
    """O que o servidor fez com a mensagem torta (o primeiro envio da conexão), sem os ids sorteados."""
    sent, out = False, []
    for f in frames:
        if f["dir"] == "send":
            if sent:
                break
            sent = True
        elif sent and f["dir"] == "close":
            out.append(("fecha", f.get("code")))
        elif sent:
            m = f["msg"]
            if m.get("type") == "ERROR":
                detail = LONG_HEX.sub("<id>", m.get("detail", ""))
                if detail.startswith(("1 validation error for InputResponse", "request_id must be a string")):
                    detail = "request_id que não é texto"  # o texto do Pydantic x o do Rust (já permitido)
                out.append(("ERROR", detail))
            elif m.get("type") == "ACTION_RESULT":
                out.append(("ACTION_RESULT", m.get("result_type")))
            elif m.get("type") == "STATE_UPDATE":
                out.append(("STATE_UPDATE", (m.get("input_request") or {}).get("type")))
    return out


def check_torta(conn, py, rs):
    """Uma resposta torta a um pedido em aberto (`gravar_sessao.py --torta`).

    A tabela de saídas, não os quadros: depois da primeira resposta aceita o Python tem um `request_id` novo e o
    Rust o antigo, então as conexões seguintes não se comparam por padrão de id. Vale: (1) igual nos dois;
    (2) a diferença de propósito do `SUBMIT_INPUT` que o motor não lê (abaixo); (3) quando o Rust recusa, a visão de
    `GET_VIEW` depois é a de antes (o estado não mexeu); (4) o Rust responde ao `GET_VIEW` (a partida segue de pé).
    """
    po, ro = torta_outcome(py), torta_outcome(rs)
    label = conn[len("torta-"):]
    recv = [f["msg"] for f in rs if f["dir"] == "recv"]
    if ro and ro[0][0] == "ERROR":
        views = [m for m in recv if m.get("type") == "STATE_UPDATE"]
        if len(views) < 2 or views[0] != views[-1]:
            differ(conn, "visão de antes == visão de depois", [m.get("type") for m in recv],
                   "o Rust recusou e o estado devia ficar igual")
    if not [m for m in recv if m.get("type") == "STATE_UPDATE"][-1:]:
        differ(conn, "STATE_UPDATE ao GET_VIEW", [m.get("type") for m in recv], "o Rust devia seguir de pé")
    if po == ro:
        allow(f"resposta torta (varredura final): a mesma nos dois ({'; '.join(f'{a} {b}' for a, b in ro) or 'nada'})")
    elif po[:1] == [("ACTION_RESULT", "INPUT_NEEDED")] and ro == [("ERROR", "Invalid selection")]:
        allow("resposta torta que o motor não lê (varredura final): o Python aceita e pergunta de novo (id novo, "
              "`STATE_UPDATE` a todos); o Rust recusa com ERROR \"Invalid selection\" e o estado fica")
    else:
        differ(conn, po, ro, f"resposta torta `{label}`: saídas diferentes")


def load(path):
    by_conn = {}
    for line in open(path, encoding="utf-8"):
        fr = json.loads(line)
        by_conn.setdefault(fr["conn"], []).append(fr)
    return by_conn


def compare_sessions(py_path, rs_path, sem_visao, sem_desfazer):
    py, rs = load(py_path), load(rs_path)
    total = 0
    for conn in sorted(py.keys() | rs.keys()):
        a, b = py.get(conn, []), rs.get(conn, [])
        total += len(a)
        state["rewound"] = False
        family = None
        if conn in SALA_DIF:
            check_sala_dif(conn, a, b)
            continue
        if conn in TORTA_DIF:
            check_torta_dif(conn, a, b)
            continue
        if conn.startswith("torta-") and not conn.startswith("torta-vista-"):
            check_torta(conn, a, b)
            continue
        sig_a, sig_b = [signature(f) for f in a], [signature(f) for f in b]
        if sig_a == sig_b:
            pairs = list(zip(range(len(a)), range(len(b))))
        else:
            pairs = []
            for tag, i1, i2, j1, j2 in SequenceMatcher(None, sig_a, sig_b, autojunk=False).get_opcodes():
                if tag == "equal":
                    pairs += list(zip(range(i1, i2), range(j1, j2)))
                else:
                    differ(f"{conn} quadros {i1}..{i2} (Python) x {j1}..{j2} (Rust)", sig_a[i1:i2], sig_b[j1:j2],
                           "sequência de mensagens diferente")
        for i, j in pairs:
            cmp_frame(f"{conn}#{i}", a[i], b[j], sem_visao, sem_desfazer)
            msg = a[i].get("msg") or {}
            if a[i]["dir"] == "recv" and msg.get("type") == "OVERRIDE_PROPOSED":
                family = msg.get("family")
            elif a[i]["dir"] == "recv" and msg.get("type") == "OVERRIDE_RESOLVED" and msg.get("outcome") == "applied":
                state["rewound"] = state["rewound"] or family == "rewind"
    allow("ordem entre conexões diferentes: ignorada (cada conexão é comparada à parte)")
    return len(py), total


HEX32 = re.compile(r"\b[0-9a-f]{32}\b")
# O texto de um destino que não é hex: o do Pydantic (Python) e o do Rust (já permitido nos quadros).
BAD_DESTINATION = re.compile(r"'detail': '(?:1 validation error for Hex.*?|Invalid destination: [^']*)'\}")
BAD_REQUEST_ID = re.compile(r"'detail': '(?:1 validation error for InputResponse.*?|request_id must be a string)'\}")


def probe_sections(path):
    """Linhas da sonda (`gravar_sessao.py`), por seção, sem o que muda de uma execução para outra."""
    sections, current = {}, None
    for line in open(path, encoding="utf-8"):
        line = line.rstrip("\n")
        if line.startswith("== "):
            current = line
            sections[current] = []
        elif current:
            sections[current].append(line)
    return sections


DETAIL = re.compile(r"'detail': '(.*?)'\}")


def same_but_ping_texts(la, lb):
    """As linhas `erros:` da sonda só diferem nos textos de `PING` de `PING_DIFFS` (item a item, na ordem).

    Os quadros já foram conferidos um a um, com o rótulo da conexão (`cmp_value`); aqui o rótulo não existe,
    então vale o par de textos. O que sobra da linha, fora dos `detail`, tem de ser igual.
    """
    if len(la) != len(lb):
        return False
    for x, y in zip(la, lb):
        if DETAIL.sub("<d>", x) != DETAIL.sub("<d>", y):
            return False
        for a, b in zip(DETAIL.findall(x), DETAIL.findall(y)):
            # `norm` já trocou o texto do Pydantic para um hex pelo marcador (`BAD_DESTINATION`).
            a = "1 validation error for Hex" if a == "<destino que não é hex>" else a
            if a != b and not any(a.startswith(p) and b == r for _, p, r, _ in PING_DIFFS):
                return False
    return True


def compare_probes(py_path, rs_path):
    py, rs = probe_sections(py_path), probe_sections(rs_path)

    # A extensão negociada (F9): a biblioteca da sonda oferece `permessage-deflate` como o navegador, e
    # o Rust tem de aceitar em todas as conexões, como o Python. A sonda lê as mensagens já
    # descomprimidas; o que o servidor respondeu no cabeçalho está na seção 7 do desenho.
    connected = lambda path: [  # noqa: E731
        ln.rstrip("\n") for ln in open(path, encoding="utf-8") if ln.startswith("conectado ")
    ]
    ea, eb = connected(py_path), connected(rs_path)
    if ea != eb:
        differ("sonda extensões negociadas", ea, eb, "o Rust tem de negociar o que o Python negocia")
    elif ea:
        exercised[f"extensão negociada em {len(ea)} conexões: {ea[0].split('extensões:')[1].strip()}"] += len(ea)
    key = lambda s, n: next((k for k in s if k.startswith(n)), None)  # noqa: E731

    # REST: o mesmo status e o mesmo corpo, sem o cabeçalho `server` e sem os tokens.
    def rest(lines):
        out = []
        for line in lines:
            line = line.replace("'server': 'uvicorn', ", "").replace(", 'server': 'uvicorn'", "")
            line = re.sub(r" \{[^}]*\} ", " ", line, count=1)  # cabeçalhos: só o status e o corpo contam
            out.append(re.sub(r'"game_id":"[0-9a-f]{12}"', '"game_id":"<id>"', HEX32.sub("<token>", line)))
        return out

    ka, kb = key(py, "== REST"), key(rs, "== REST")
    ra, rb = rest(py[ka]), rest(rs[kb])
    if len(ra) != len(rb):
        differ("sonda REST", len(ra), len(rb), "número de linhas")
    for i, (x, y) in enumerate(zip(ra, rb)):
        if x == y:
            continue
        if " /heroes/metadata -> 200" in x or " /drafts/maps -> 200" in x:
            # Heróis e mapas ainda não portados ficam fora das listas: a do Rust é a do Python
            # sem alguns itens, na mesma ordem.
            body_a, body_b = json.loads(x.split(" ", 5)[-1]), json.loads(y.split(" ", 5)[-1])
            it = iter(body_a)
            if all(item in it for item in body_b):
                allow("listas de heróis e de mapas: só o que o motor já porta")
                continue
        differ(f"sonda REST linha {i + 1}", x[:200], y[:200])
    allow("cabeçalhos HTTP `date` e `server`, texto `msg` do 422, `game_id` e tokens: fora da comparação")

    # Handshakes recusados: no Python, HTTP 403; no Rust, aceita e fecha com 4001, 4003 ou 4004.
    # A sonda usa um token de espectador no jogo "outra": o token existe, mas é de outra partida.
    expected = {"token inválido": 4001, "token de outra partida": 4003, "sem token": 4001}
    lines = rs[key(rs, "== WebSocket")]
    for label, code in expected.items():
        start = next((i for i, ln in enumerate(lines) if ln.startswith(label)), None)
        got = None
        if start is not None:
            got = next((ln for ln in lines[start + 1 : start + 4] if "fechado com código" in ln), None)
        if got and f"código {code} " in got:
            allow("link inválido: Python recusa com HTTP 403, Rust aceita e fecha com 4001/4003/4004 (decisão 3)")
        else:
            differ(f"sonda handshake '{label}'", "HTTP 403", got, f"o Rust devia fechar com {code}")

    # Substituição de socket: o mesmo fechamento 4002 (sem o instante).
    sa, sb = key(py, "== substituição"), key(rs, "== substituição")
    strip = lambda ls: [re.sub(r"'t': [0-9.]+, ", "", ln) for ln in ls]  # noqa: E731
    if strip(py[sa]) != strip(rs[sb]):
        differ("sonda 4002", py[sa], rs[sb])

    # O histórico de decisões (`--rewind-em`): sem ids nem tempos, tem de ser idêntico.
    hist = lambda s: [ln for k in s for ln in s[k] if ln.startswith("histórico ")]  # noqa: E731
    ha, hb = hist(py), hist(rs)
    if len(ha) != len(hb):
        differ("sonda histórico", len(ha), len(hb), "número de históricos")
    for x, y in zip(ha, hb):
        if x == y:
            exercised["históricos de decisões iguais (rótulos, índices, superseded)"] += 1
        else:
            differ(f"sonda {x.split(' -> ')[0]}", x[:300], y[:300])
    for n in ("rewind: decisões no log", "rewind: decisões no log depois"):
        la = [ln for k in py for ln in py[k] if ln.startswith(n)]
        lb = [ln for k in rs for ln in rs[k] if ln.startswith(n)]
        if la != lb:
            differ(f"sonda '{n}'", la, lb)

    # `--relogio`: o que a sonda fez com o relógio (quem deixou o prazo vencer) tem de ser igual.
    clock_lines = lambda s: [ln for k in s for ln in s[k] if ln.startswith("relógio")]  # noqa: E731
    ca, cb = clock_lines(py), clock_lines(rs)
    if ca != cb:
        differ("sonda relógio", ca, cb)
    elif ca:
        exercised["linhas da sonda do relógio iguais"] += len(ca)

    # Erros recebidos pela sonda e quantas decisões foram jogadas.
    for n in ("decisões jogadas", "desfazeres pedidos"):
        la = [ln for k in py for ln in py[k] if ln.startswith(n)]
        lb = [ln for k in rs for ln in rs[k] if ln.startswith(n)]
        if la != lb:
            differ(f"sonda '{n}'", la, lb)
    for name in ("erros:",):
        # Os ids sorteados que o texto cita já foram conferidos nos quadros (`cmp_value`).
        norm = lambda ln: BAD_REQUEST_ID.sub(  # noqa: E731
            "'detail': '<request_id que não é texto>'}",
            BAD_DESTINATION.sub("'detail': '<destino que não é hex>'}", HEX32.sub("<id>", ln)),
        )
        la = [norm(ln) for k in py for ln in py[k] if ln.startswith(name)]
        lb = [norm(ln) for k in rs for ln in rs[k] if ln.startswith(name)]
        if la != lb and not same_but_ping_texts(la, lb):
            differ(f"sonda '{name}'", la, lb)


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("python_jsonl")
    ap.add_argument("rust_jsonl")
    ap.add_argument("--sem-visao", action="store_true")
    ap.add_argument("--sem-desfazer", action="store_true")
    ap.add_argument("--sondas", nargs=2, metavar=("PYTHON_TXT", "RUST_TXT"))
    args = ap.parse_args()

    conns, frames = compare_sessions(args.python_jsonl, args.rust_jsonl, args.sem_visao, args.sem_desfazer)
    print(f"conexões: {conns}; quadros do Python: {frames}")
    if args.sondas:
        compare_probes(*args.sondas)

    print("\n== diferenças permitidas usadas (lista da seção 7) ==")
    for name, n in sorted(used.items()):
        print(f"{n:6d}  {name}")
    print("        de propósito, fora do que a sonda exercita: cliente lento é desconectado; tetos de memória;")
    print("        parâmetros da compressão na resposta do handshake (sem janela entre mensagens) e o nível do")
    print("        deflate (seção 7, F9): a sonda confere que a extensão é negociada e lê as mensagens descomprimidas")
    print("\n== o que a comparação exercitou ==")
    for name, n in sorted(exercised.items()):
        print(f"{n:6d}  {name}")

    print(f"\n== diferenças fora da lista: {len(diffs)} ==")
    for path, a, b, note in diffs[:40]:
        print(f"- {path}{': ' + note if note else ''}")
        print(f"    python: {short(a)}")
        print(f"    rust:   {short(b)}")
    if len(diffs) > 40:
        print(f"... e mais {len(diffs) - 40}")
    sys.exit(1 if diffs else 0)


main()
