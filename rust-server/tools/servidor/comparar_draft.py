"""Compara duas gravações de `gravar_draft.py`: a do Python (referência) e a do Rust.

Pedido a pedido (REST) e quadro a quadro **por conexão** (WebSocket; a ordem entre conexões
diferentes não conta, a de dentro de cada conexão tem de bater). Os ids e os tokens sorteados já
vêm trocados por rótulos pela sonda; `created_at` vem como `TS`. Só passa o que está na lista de
diferenças permitidas (`docs/pesquisa/servidor-rust.md`, seção 7): cada uma é conferida dos dois
lados (o Python tem de fazer o que a lista diz que ele faz, e o Rust o que ela diz que ele faz), e a
lista é impressa no fim com a contagem. Qualquer outra diferença sai com o caminho e os dois
valores, e o comando termina com código 1.

Uso:
  python3 tools/servidor/comparar_draft.py <python.jsonl> <rust.jsonl>
"""

import json
import sys
from collections import Counter

used = Counter()  # quantas vezes cada diferença permitida foi usada
seen = Counter()  # o que bateu, por seção (a cobertura)
diffs = []

# Diferenças de propósito do REST: marca da sonda -> (o que o Python faz, o que o Rust faz).
DIF_REST = {
    "barra-final": (
        lambda e: e["status"] == 200,
        lambda e: e["status"] == 404 and e["resp"] == {"detail": "Not Found"},
    ),
}

CLOSE_SUPERSEDED = ("close", 4002, "Connection superseded by a newer session")
READ_ONLY = (
    "recv",
    {
        "type": "ERROR",
        "detail": 'Draft WS is read-only; mutate via REST. Send {"type": "GET_VIEW"} to refresh.',
    },
)


def differ(where, path, py, rs, note=""):
    diffs.append((where, path, py, rs, note))


def short(value, n=200):
    text = json.dumps(value, ensure_ascii=False)
    return text if len(text) <= n else text[: n - 3] + "..."


def deep(where, path, py, rs):
    """Igual, com o mesmo tipo e a mesma ordem de chaves."""
    if path.endswith(".clock.server_now_ms") and isinstance(py, int) and isinstance(rs, int):
        # A hora de cada servidor (como em `comparar_sessoes.py`).
        used["clock.server_now_ms da partida criada: a hora de cada servidor"] += 1
        return
    if isinstance(py, dict) and isinstance(rs, dict):
        if list(py) != list(rs):
            differ(where, path, list(py), list(rs), "chaves ou ordem das chaves")
            return
        for key in py:
            deep(where, f"{path}.{key}", py[key], rs[key])
    elif isinstance(py, list) and isinstance(rs, list):
        if len(py) != len(rs):
            differ(where, path, py, rs, "tamanho da lista")
            return
        for i, (a, b) in enumerate(zip(py, rs)):
            deep(where, f"{path}[{i}]", a, b)
    elif py != rs or type(py) is not type(rs):
        differ(where, path, py, rs)


def load(path):
    with open(path) as f:
        return [json.loads(line) for line in f if line.strip()]


def compare_rest(py_all, rs_all):
    py = [e for e in py_all if e["dir"] == "rest"]
    rs = [e for e in rs_all if e["dir"] == "rest"]
    if len(py) != len(rs):
        differ("rest", "quantidade de pedidos", len(py), len(rs))
    for i, (a, b) in enumerate(zip(py, rs)):
        where = f"{a['section']} #{i} {a['method']} {a['path']} como {a['as']}"
        head = ("section", "as", "method", "path", "ctype", "req")
        for key in head:
            if a[key] != b[key]:
                differ(where, key, a[key], b[key], "os dois lados não fizeram o mesmo pedido")
        if a.get("dif") or b.get("dif"):
            tag = a.get("dif")
            ok_py, ok_rs = DIF_REST[tag]
            if ok_py(a) and ok_rs(b):
                used[f"REST {tag}: o Python aceita, o Rust recusa"] += 1
            else:
                differ(where, "dif " + tag, short(a["resp"]), short(b["resp"]), f"{a['status']} / {b['status']}")
            continue
        seen[a["section"]] += 1
        if a["method"] == "GET" and a["path"] == "/drafts/maps":
            compare_maps(where, a, b)
            continue
        for key in ("status", "resp_ctype"):
            if a[key] != b[key]:
                differ(where, key, a[key], b[key])
        for side in (a, b):
            for item in (side["resp"].get("detail") or []) if isinstance(side["resp"], dict) else []:
                if isinstance(item, dict) and item.get("type") == "json_invalid":
                    # O texto de um JSON que não se lê vem da biblioteca de cada lado (seção 7).
                    item["ctx"] = {"error": "<texto da biblioteca>"}
                    if side is a:
                        used["ctx.error de um JSON que não é JSON: o texto vem da biblioteca de cada lado"] += 1
        deep(where, "resp", a["resp"], b["resp"])


def compare_maps(where, py, rs):
    """`GET /drafts/maps`: a lista do Rust é a do Python, na mesma ordem."""
    if py["status"] != 200 or rs["status"] != 200:
        differ(where, "status", py["status"], rs["status"])
        return
    if py["resp"] != rs["resp"]:
        differ(where, "resp", py["resp"], rs["resp"], "lista de mapas")


def frames(entries):
    """As conexões: nome -> a lista de quadros, simplificados."""
    out = {}
    for e in entries:
        if e["dir"] in ("rest", "ext"):
            continue
        conn = e["conn"]
        if e["dir"] == "recv":
            frame = ("recv", e["msg"])
        elif e["dir"] == "send":
            frame = ("send", e["msg"])
        elif e["dir"] == "close":
            frame = ("close", e["code"], e["reason"])
        else:
            frame = ("reject", e["status"])
        out.setdefault(conn, []).append(frame)
    return out


def is_state(frame):
    return frame[0] == "recv" and isinstance(frame[1], dict) and frame[1].get("type") == "STATE_UPDATE"


def tail_without_my_close(fr):
    """Os quadros sem o `close` final (o da sonda ao fim da seção, que os dois têm)."""
    return fr[:-1] if fr and fr[-1][0] == "close" else fr


def compare_dif_ws(name, py, rs):
    """As conexões `dif-*`: o que cada lado tem de fazer (seção 7 do desenho)."""
    if name in ("dif-sem-token", "dif-token-vazio", "dif-token-ruim", "dif-token-de-outro"):
        close = (
            ("close", 4003, "Token does not match draft")
            if name == "dif-token-de-outro"
            else ("close", 4001, "Invalid token")
        )
        if py == [("reject", 403)] and rs == [close]:
            used[f"WS handshake recusado: o Python com HTTP 403, o Rust com {close[1]}"] += 1
            return
    elif name in ("dif-json-lista", "dif-json-null", "dif-json-texto", "dif-json-numero"):
        # O Python deixa a conexão estourar (cai sem quadro de fechamento, 1006); o Rust responde o
        # `ERROR` de somente leitura e a conexão segue.
        if (
            len(py) == 3
            and is_state(py[0])
            and py[2][:2] == ("close", 1006)
            and len(rs) == 4
            and rs[:2] == py[:2]
            and rs[2] == READ_ONLY
            and rs[3][0] == "close"
        ):
            used["WS JSON que não é objeto: o Python estoura (a conexão cai), o Rust responde o ERROR de somente leitura"] += 1
            return
    elif name == "dif-nan":
        # O Python lê `NaN`; o Rust, como JSON de verdade, recusa.
        if (
            len(py) == 4
            and is_state(py[0])
            and is_state(py[2])
            and len(rs) == 4
            and rs[:2] == py[:2]
            and rs[2] == ("recv", {"type": "ERROR", "detail": "Invalid JSON"})
        ):
            used["WS NaN no JSON: o Python lê, o Rust responde Invalid JSON"] += 1
            return
    elif name == "dif-velho":
        # O Python deixa o socket velho aberto e mudo; o Rust o fecha com 4002.
        a, b = tail_without_my_close(py), tail_without_my_close(rs)
        if rs and rs[-1] == CLOSE_SUPERSEDED and b == a:
            used["WS mesmo token: o Python deixa o socket velho aberto e mudo, o Rust o fecha com 4002"] += 1
            return
    differ(f"ws {name}", "quadros", short(py, 400), short(rs, 400), "fora da tabela de diferenças")


def compare_ws(py_all, rs_all):
    py, rs = frames(py_all), frames(rs_all)
    for name in sorted(py.keys() | rs.keys()):
        if name not in py or name not in rs:
            differ(f"ws {name}", "conexão", name in py, name in rs, "só de um lado")
            continue
        if name.startswith("dif-") and name != "dif-mesmo-token":
            compare_dif_ws(name, py[name], rs[name])
            continue
        a, b = py[name], rs[name]
        if len(a) != len(b):
            differ(f"ws {name}", "quantidade de quadros", len(a), len(b), short(a[-1:]) + " / " + short(b[-1:]))
        for i, (x, y) in enumerate(zip(a, b)):
            where = f"ws {name} quadro {i}"
            if x[0] != y[0]:
                differ(where, "tipo", x[0], y[0])
            else:
                deep(where, "quadro", list(x[1:]), list(y[1:]))
        seen[name] += len(a)


def compare_extensions(py_all, rs_all):
    """A extensão negociada em cada conexão (F9): a sonda oferece `permessage-deflate` como o
    navegador e o Rust tem de aceitar onde o Python aceita. As mensagens chegam descomprimidas."""
    # As conexões `dif-*` são as recusadas no handshake: o Python responde HTTP 403 (não chega a
    # ser um WebSocket, então não há extensão) e o Rust aceita o upgrade e fecha com 4001/4003/4004.
    ext = lambda entries: [  # noqa: E731
        (e["conn"], e["names"]) for e in entries if e["dir"] == "ext" and not e["conn"].startswith("dif-")
    ]
    a, b = ext(py_all), ext(rs_all)
    if a != b:
        differ("extensões negociadas", "ws", a[:4], b[:4], "o Rust tem de negociar o que o Python negocia")
    elif a:
        seen[f"extensão negociada em {len(a)} conexões: {a[0][1]}"] += len(a)


def main():
    py_all, rs_all = load(sys.argv[1]), load(sys.argv[2])
    compare_rest(py_all, rs_all)
    compare_extensions(py_all, rs_all)
    compare_ws(py_all, rs_all)
    print("Conferido (pedidos REST por seção; quadros do WebSocket por conexão):")
    for key, n in seen.items():
        print(f"  {n:5d}  {key}")
    print("\nDiferenças de propósito usadas (seção 7):")
    for key, n in used.items():
        print(f"  {n:5d}  {key}")
    if diffs:
        print(f"\n{len(diffs)} DIFERENÇAS FORA DA LISTA:")
        for where, path, a, b, note in diffs[:80]:
            print(f"- {where}\n    {path}: python={short(a)} rust={short(b)} {note}")
        if len(diffs) > 80:
            print(f"... e mais {len(diffs) - 80}")
        sys.exit(1)
    print("\n0 diferenças fora da lista.")


main()
