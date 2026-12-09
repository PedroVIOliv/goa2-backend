"""Compara duas gravações de `gravar_rest.py` (a do Python e a do Rust), pedido a pedido.

Uso:
  python3 tools/servidor/comparar_rest.py <python.jsonl> <rust.jsonl> [--tolerancia-ms N]

Cada pedido tem de dar o mesmo status e o mesmo corpo. As diferenças de propósito (seção 7 de
`docs/pesquisa/servidor-rust.md`) estão na tabela `ALLOWED`: cada entrada diz o que o Rust responde
no lugar do que o Python responde, e é contada. Qualquer outra diferença é listada e a saída é 1.

Os tempos do relógio (`remaining_ms` e parentes) vêm do relógio de parede de cada servidor: valem
com a tolerância de `CLOCK_TOLERANCE_MS`. As duas gravações são feitas uma depois da outra, então os
instantes absolutos (`server_now_ms`, `deadline_ms`...) saem com a defasagem entre elas: o primeiro
par dá a defasagem, e o resto vale com ela descontada.
"""

import json
import re
import sys
from collections import Counter

CLOCK_TOLERANCE_MS = 3000
# Uma partida inteira (`gravar_rest.py --tipo QUICK`) dura minutos, e o Python é bem mais lento que o
# Rust: o tempo gasto em cada jogada, e com ele o relógio de cada jogador, se afasta um do outro. Para
# esse roteiro, `--tolerancia-ms` alarga a tolerância; a forma do relógio (estado, ativo, prontos,
# pausa) segue exata.
if "--tolerancia-ms" in sys.argv:
    i = sys.argv.index("--tolerancia-ms")
    CLOCK_TOLERANCE_MS = int(sys.argv[i + 1])
    del sys.argv[i : i + 2]
max_clock_gap = [0]
TIME_KEYS = re.compile(r"(_ms|_at|_seconds)$")
EPOCH_MS = 10**12  # acima disto, o número é um instante (ms desde 1970), não uma duração
offset = [None]

# (rótulo da diferença, função que olha o pedido do Python e do Rust e diz se vale)
ALLOWED = []


def allowed(name):
    def wrap(fn):
        ALLOWED.append((name, fn))
        return fn

    return wrap


def without_request_ids(value):
    """O corpo sem os `request_id`: o do Python depois de uma resposta torta é outro, o do Rust o mesmo."""
    if isinstance(value, dict):
        return {k: without_request_ids(v) for k, v in value.items() if k != "request_id"}
    if isinstance(value, list):
        return [without_request_ids(v) for v in value]
    return value


@allowed("pastas de partidas e de replays sem nenhuma permissão, a de logs boa (decisão do Jonathan, 09/12): o "
         "Python sobe vazio e as partidas somem (401 `Invalid token`, a criação segue); o Rust não sobe e diz qual "
         "pasta não se lê. Com a de logs também sem permissão os dois não sobem")
def sem_permissao_nas_partidas(a, b):
    corpo = b["corpo"] or {}
    return ("games+replays sem permissão" in a["rotulo"] or "com as pastas sem permissão" in a["rotulo"]) and (
        corpo.get("subiu") is False or corpo.get("_erro") == "URLError")


@allowed("resposta torta que o motor não lê (varredura final): o Python aceita e pergunta de novo (200, "
         "`request_id` novo); o Rust recusa com 400 `Invalid selection` e o estado fica")
def torta_nao_lida(a, b):
    return (a["rotulo"].startswith("torta ") and a["metodo"] == "POST" and a["status"] == 200
            and (a["corpo"] or {}).get("result_type") == "INPUT_NEEDED"
            and b["status"] == 400 and b["corpo"] == {"detail": "Invalid selection"})


@allowed("visão depois de uma resposta torta (varredura final): a mesma nos dois, menos o `request_id` (o Python "
         "tem o novo, o Rust o de antes)")
def torta_visao_depois(a, b):
    if not (a["rotulo"].startswith("torta vê depois de ") and a["status"] == b["status"]):
        return False
    leafs = []  # com a tolerância dos tempos do relógio, como no resto
    deep(without_request_ids(a["corpo"]), without_request_ids(b["corpo"]), "corpo", leafs)
    return not leafs


@allowed("JSON aninhado além de 128 níveis (varredura final): o Python o lê (e responde pelo conteúdo ou aponta a "
         "posição do fim); o Rust recusa com 422 `json_invalid` \"recursion limit exceeded\" (o teto do `serde_json`, "
         "como `sala-dif-aninhado-*` no WebSocket)")
def json_aninhado(a, b):
    detail = (b["corpo"] or {}).get("detail")
    error = detail[0].get("ctx", {}).get("error", "") if isinstance(detail, list) and detail else ""
    return a["rotulo"].startswith("json aninhado") and b["status"] == 422 and error.startswith("recursion limit exceeded")


@allowed("corpo REST acima de 2 MiB (varredura final, o teto padrão do axum): o Rust responde 413, o Python o lê")
def corpo_grande(a, b):
    return a["rotulo"].startswith("corpo de 3 MB") and b["status"] == 413


# Folhas que diferem de propósito: (nome, função do caminho).
LEAVES = [
    (
        "json_invalid: o texto de `ctx.error` vem da biblioteca de JSON de cada lado (a posição, `loc`, bate)",
        lambda path: path.endswith(".ctx.error") and ".detail[" in path,
    ),
    (
        "reinício: o `request_id` do pedido em aberto sobrevive no Rust; o Python o refaz (`reiniciar.py`)",
        lambda path: path == "corpo.mesmo_request_id",
    ),
]
leaf_used = Counter()


def load(path):
    with open(path) as f:
        return [json.loads(line) for line in f]


def short(value, n=240):
    text = json.dumps(value, ensure_ascii=False)
    return text if len(text) <= n else text[: n - 3] + "..."


def deep(py, rs, path, out):
    """Acrescenta a `out` cada folha em que os dois lados destoam (tempos com tolerância)."""
    if isinstance(py, dict) and isinstance(rs, dict):
        for key in list(py) + [k for k in rs if k not in py]:
            if key not in py:
                out.append((f"{path}.{key}", "<ausente>", rs[key]))
            elif key not in rs:
                out.append((f"{path}.{key}", py[key], "<ausente>"))
            else:
                deep(py[key], rs[key], f"{path}.{key}", out)
        # A ordem das chaves também é parte da resposta.
        shared = [k for k in py if k in rs]
        if shared != [k for k in rs if k in py]:
            out.append((f"{path} (ordem das chaves)", list(py), list(rs)))
    elif isinstance(py, list) and isinstance(rs, list):
        if len(py) != len(rs):
            out.append((f"{path} (tamanho)", len(py), len(rs)))
        for i, (x, y) in enumerate(zip(py, rs)):
            deep(x, y, f"{path}[{i}]", out)
    elif py != rs:
        leaf = path.rsplit(".", 1)[-1]
        both_numbers = all(isinstance(v, (int, float)) and not isinstance(v, bool) for v in (py, rs))
        if both_numbers and TIME_KEYS.search(leaf):
            if py > EPOCH_MS and rs > EPOCH_MS:
                if offset[0] is None:
                    offset[0] = rs - py
                py += offset[0]
            if abs(py - rs) <= CLOCK_TOLERANCE_MS:
                max_clock_gap[0] = max(max_clock_gap[0], abs(py - rs))
                return
        for name, fits in LEAVES:
            if fits(path):
                leaf_used[name] += 1
                return
        out.append((path, py, rs))


def main():
    py, rs = load(sys.argv[1]), load(sys.argv[2])
    used = Counter()
    diffs = []
    if len(py) != len(rs):
        diffs.append(("<arquivo>", f"{len(py)} pedidos", f"{len(rs)} pedidos"))
    boot = None
    for a, b in zip(py, rs):
        head = f"#{a['n']} {a['rotulo']} [{a['metodo']} {a['caminho']}]"
        # A subida de cada servidor leva um tempo (o Python importa o mundo, o Rust não): o instante
        # absoluto de depois de um reinício é ancorado de novo; as durações (`*_allowance_ms`) não.
        m = re.search(r"depois do reinício (\d+)", a["rotulo"])
        if m and m.group(1) != boot:
            boot = m.group(1)
            offset[0] = None
        if (a["rotulo"], a["metodo"], a["caminho"]) != (b["rotulo"], b["metodo"], b["caminho"]):
            diffs.append((head, "o roteiro saiu do compasso", f"{b['rotulo']}"))
            break
        if a["status"] != b["status"]:
            hit = next((n for n, fn in ALLOWED if fn(a, b)), None)
            if hit:
                used[hit] += 1
            else:
                diffs.append((f"{head} status", a["status"], b["status"]))
                diffs.append((f"{head} corpo", short(a["corpo"]), short(b["corpo"])))
            continue
        leafs = []
        deep(a["corpo"], b["corpo"], "corpo", leafs)
        if leafs:
            hit = next((n for n, fn in ALLOWED if fn(a, b)), None)
            if hit:
                used[hit] += 1
                continue
            for path, x, y in leafs[:8]:
                diffs.append((f"{head} {path}", short(x), short(y)))
            if len(leafs) > 8:
                diffs.append((head, f"... e mais {len(leafs) - 8} folhas", ""))
    total = len(py)
    print(f"{total} pedidos comparados; {len(diffs)} diferenças fora da lista")
    print(f"  maior distância entre dois tempos do relógio aceitos: {max_clock_gap[0]} ms (teto {CLOCK_TOLERANCE_MS} ms)")
    used.update(leaf_used)
    for name, n in sorted(used.items()):
        print(f"  permitida x{n}: {name}")
    for path, x, y in diffs[:60]:
        print(f"DIFERE {path}\n   python: {x}\n   rust:   {y}")
    if len(diffs) > 60:
        print(f"... e mais {len(diffs) - 60}")
    sys.exit(1 if diffs else 0)


main()
