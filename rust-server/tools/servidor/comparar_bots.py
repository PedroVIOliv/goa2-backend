"""Compara a saída de texto de `gravar_bots.py` no Python (referência) e no Rust.

Cada caso da tabela de criação (`POST /games` com um `bots`) tem de dar o mesmo status e o mesmo
corpo nos dois servidores. A única diferença permitida (seção 7 de `docs/pesquisa/servidor-rust.md`):
`heuristic` e `ismcts` válidos criam a partida no Python (201) e saem 400 no Rust, com o texto
"... is not supported by this server yet ...". O resto da saída (o que a partida jogou) tem de ser
igual linha a linha; a sessão gravada (quadro a quadro) e os logs são conferidos por
`comparar_sessoes.py` e `cruzar_log.py --iguais`.

Uso:
  python3 tools/servidor/comparar_bots.py <python.txt> <rust.txt>

Sai com código 1 se algo fora da lista diferir.
"""

import json
import sys
from collections import Counter

TABLE_START = "== REST: bots na criação =="
UNSUPPORTED = "is not supported by this server yet"


def read(path):
    lines = open(path, encoding="utf-8").read().splitlines()
    if TABLE_START in lines:
        cut = lines.index(TABLE_START)
        return lines[:cut], lines[cut + 1 :]
    return lines, []


def parse(line):
    name, body, rest = line.split(" | ", 2)
    status, _, text = rest.partition(" ")
    return name, body, int(status), text


def big_int_only(py_text, rs_text):
    """O corpo é lido como `serde_json::Value`, que não guarda inteiro acima de 64 bits: o Python
    (inteiro de qualquer tamanho) responde o limite violado, o Rust `int_parsing_size`, no mesmo
    campo."""
    try:
        py, rs = json.loads(py_text)["detail"], json.loads(rs_text)["detail"]
    except (ValueError, KeyError, TypeError):
        return False
    if len(py) != len(rs):
        return False
    for a, b in zip(py, rs):
        if a == b:
            continue
        if not (
            a["loc"] == b["loc"]
            and b["type"] == "int_parsing_size"
            and a["type"] in ("less_than_equal", "greater_than_equal")
        ):
            return False
    return True


def main():
    py_head, py_table = read(sys.argv[1])
    rs_head, rs_table = read(sys.argv[2])
    diffs = []
    allowed = Counter()
    compared = 0

    # A parte da partida: o que a sonda imprimiu antes da tabela, linha a linha (o `game_id` é o
    # mesmo porque a semente é a mesma).
    if len(py_head) != len(rs_head):
        diffs.append(("linhas da partida", len(py_head), len(rs_head)))
    for a, b in zip(py_head, rs_head):
        compared += 1
        if a != b:
            diffs.append(("linha da partida", a, b))

    if len(py_table) != len(rs_table):
        diffs.append(("casos da tabela", len(py_table), len(rs_table)))
    for a, b in zip(py_table, rs_table):
        compared += 1
        if a == b:
            continue
        pname, pbody, pstatus, ptext = parse(a)
        rname, rbody, rstatus, rtext = parse(b)
        if (pname, pbody) != (rname, rbody):
            diffs.append(("caso", a, b))
            continue
        kinds = {
            spec.get("kind")
            for spec in (json.loads(pbody).get("bots") or {}).values()
            if isinstance(spec, dict)
        }
        if pstatus == 201 and rstatus == 400 and UNSUPPORTED in rtext and kinds & {"heuristic", "ismcts"}:
            allowed["heuristic/ismcts válido: o Python cria a partida, o Rust responde 400 com o texto claro"] += 1
            continue
        if pstatus == rstatus == 422 and big_int_only(ptext, rtext):
            allowed["inteiro além de 64 bits: o Python mede a faixa (less_than_equal), o Rust diz int_parsing_size"] += 1
            continue
        diffs.append((pname, f"{pstatus} {ptext[:300]}", f"{rstatus} {rtext[:300]}"))

    print(f"{compared} linhas comparadas ({len(py_table)} casos de criação)")
    for name, n in allowed.items():
        print(f"  diferença permitida ({n}x): {name}")
    for d in diffs:
        print("DIFERENÇA:", *d)
    print("OK" if not diffs else f"{len(diffs)} diferenças")
    sys.exit(1 if diffs else 0)


main()
