"""Tabela de valores do `random.Random` do CPython para o `PyRandom` do Rust (B1).

Cada caso é uma semente e uma sequência **misturada** de chamadas (`random`, `getrandbits`,
`randbelow` com `n` de qualquer tamanho até 128 bits, `randrange`, `randint`, `choice`, `shuffle`,
`sample`, `choices` com e sem pesos, `uniform`, `randbytes`) sobre o mesmo gerador, com o resultado de
cada uma e as palavras de 32 bits gastas até ali (`words`, cumulativo). O Rust refaz a sequência e tem
de dar os mesmos valores e a mesma contagem (`tests/bot_sorteios.rs` / `src/py.rs`, `matches_cpython_bot`).

Sementes: inteiros de 1 a 256 bits (inclusive os que o gerador de produção deriva por SHA-256 de
`namespace`, semente do mundo e fluxo, `native_generation.derive_native_generation_seed`) e
negativos (o CPython usa o valor absoluto), textos (versão 2: os bytes mais o SHA-512 deles) e bytes.

Codificação: `seed` = `{"int": "<hexa do módulo>", "neg": bool}`, `{"text": "..."}` ou
`{"bytes": "<hexa>"}`; resultado de `getrandbits` em hexa (sem zeros à esquerda; "0" para zero); de
`randbelow`/`randrange`/`randint` em decimal (cabem em 128 bits com sinal); de `random`/`uniform`, os
64 bits do float em hexa; de `choice`, o índice; de `shuffle`/`sample`/`choices`, a lista de índices
(a população é sempre `range(n)`); de `randbytes`, os bytes em hexa. Erro do CPython: `"err"`.

Uso:
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  CUDA_VISIBLE_DEVICES="" PYTHONHASHSEED=0 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=$REF/src \\
      $REF/.venv/bin/python tools/conferencia/bot/gravar_sorteios.py tests/fixtures/bot/sorteios.json
"""

import json
import random
import struct
import sys

import comum

comum.exigir_ambiente()


def bits(x: float) -> str:
    return struct.pack(">d", x).hex()


def seed_json(seed) -> dict:
    if isinstance(seed, int):
        return {"int": format(abs(seed), "x"), "neg": seed < 0}
    if isinstance(seed, str):
        return {"text": seed}
    return {"bytes": bytes(seed).hex()}


def derivadas() -> list[int]:
    """As sementes de 256 bits que o gerador de produção deriva (`derive_native_generation_seed`):
    uma por mundo e por fluxo (`<LADO>_SEARCH`, `_ACTION`, `_ENVIRONMENT`)."""
    from automata.training.native_generation import derive_native_generation_seed

    config = comum.config_de_producao("sorteios", 3)
    return [
        derive_native_generation_seed(config, world_seed=mundo, stream=f"{lado}_{fluxo}")
        for mundo in (400002, 990001)
        for lado in ("RED", "BLUE")
        for fluxo in ("SEARCH", "ENVIRONMENT")
    ]


def sementes() -> list:
    return [
        0, 1, 2, 7, 2**31, 2**32 - 1, 2**32, 2**32 + 5, 15840016, 2**63, 2**64 - 1, 2**64,
        2**127 + 12345, 2**128 - 1, 2**128, 2**160 + 99, 2**255 + 1, 2**256 - 1,
        -5, -(2**70),
        *derivadas(),
        "", "a", "goa2:mine-supply:1", "goa2:mine-supply:900010", "ação ☃ e outros", "x" * 150,
        b"", b"\x00\x01\xff", bytes(range(256)),
    ]

TAMANHOS_DE_BITS = [0, 1, 2, 7, 8, 31, 32, 33, 53, 63, 64, 65, 96, 127, 128, 129, 191, 192, 200, 256, 300]


def n_aleatorio(r: random.Random) -> int:
    """Um `n` para `randbelow` (1 a 128 bits), com os extremos mais frequentes."""
    escolha = r.randrange(8)
    if escolha == 0:
        return r.choice([1, 2, 3, 4, 5, 7, 8, 9])
    if escolha == 1:
        return 2 ** r.randrange(1, 128) + r.choice([-1, 0, 1])
    return r.randrange(1, 2 ** r.randrange(1, 129))


def uma_operacao(r: random.Random):
    nome = r.choice(["random", "random", "getrandbits", "getrandbits", "randbelow", "randbelow",
                     "randrange", "randint", "choice", "shuffle", "sample", "choices",
                     "choices_uniform", "uniform", "randbytes"])
    if nome == "random":
        return ["random"]
    if nome == "getrandbits":
        return ["getrandbits", r.choice(TAMANHOS_DE_BITS)]
    if nome == "randbelow":
        return ["randbelow", str(n_aleatorio(r))]
    if nome == "randrange":
        forma = r.randrange(4)
        if forma == 0:
            return ["randrange", str(min(n_aleatorio(r), 2**127 - 1)), None, "1"]  # teto do Rust: i128
        a = r.randrange(-1000, 1000)
        if forma == 1:
            return ["randrange", str(a), str(a + r.randrange(-3, 60)), "1"]  # às vezes vazio: erro
        passo = r.choice([2, 3, 7, -1, -2, -5, 0])
        b = a + r.randrange(-60, 60)
        return ["randrange", str(a), str(b), str(passo)]
    if nome == "randint":
        a = r.randrange(-50, 50)
        return ["randint", str(a), str(a + r.randrange(-2, 100))]
    if nome == "choice":
        return ["choice", r.randrange(1, 40)]
    if nome == "shuffle":
        return ["shuffle", r.randrange(0, 40)]
    if nome == "sample":
        n = r.choice([1, 2, 5, 10, 20, 21, 22, 30, 60, 100, 300])
        return ["sample", n, r.randrange(0, min(n, 40) + 1)]
    if nome == "choices_uniform":
        return ["choices_uniform", r.randrange(1, 20), r.randrange(0, 6)]
    if nome == "choices":
        n = r.randrange(1, 12)
        pesos = [r.choice([0.0, 0.5, 1.0, 2.0, r.random() * 10, 1e-9, 3.0]) for _ in range(n)]
        if r.randrange(8) == 0:
            pesos = [0.0] * n  # o CPython recusa: total 0
        return ["choices", [bits(p) for p in pesos], r.randrange(0, 5)]
    if nome == "uniform":
        a, b = r.uniform(-100, 100), r.uniform(-100, 100)
        return ["uniform", bits(a), bits(b)]
    return ["randbytes", r.choice([0, 1, 3, 4, 5, 16, 33, 100])]


def executar(rng: comum.CountingRandom, op):
    nome = op[0]
    if nome == "random":
        return bits(rng.random())
    if nome == "getrandbits":
        return format(rng.getrandbits(op[1]), "x")
    if nome == "randbelow":
        return str(rng._randbelow(int(op[1])))
    if nome == "randrange":
        a, b, p = int(op[1]), None if op[2] is None else int(op[2]), int(op[3])
        return str(rng.randrange(a) if b is None else rng.randrange(a, b, p))
    if nome == "randint":
        return str(rng.randint(int(op[1]), int(op[2])))
    if nome == "choice":
        return rng.choice(range(op[1]))
    if nome == "shuffle":
        xs = list(range(op[1]))
        rng.shuffle(xs)
        return xs
    if nome == "sample":
        return rng.sample(range(op[1]), op[2])
    if nome == "choices_uniform":
        return rng.choices(range(op[1]), k=op[2])
    if nome == "choices":
        pesos = [struct.unpack(">d", bytes.fromhex(p))[0] for p in op[1]]
        return rng.choices(range(len(pesos)), weights=pesos, k=op[2])
    if nome == "uniform":
        a, b = (struct.unpack(">d", bytes.fromhex(x))[0] for x in op[1:])
        return bits(rng.uniform(a, b))
    if nome == "randbytes":
        return rng.randbytes(op[1]).hex()
    raise AssertionError(nome)


def main() -> None:
    destino = sys.argv[1]
    ref = comum.referencia()
    sorteador = random.Random(20261209)  # só escolhe as operações: a tabela se regrava igual
    casos = []
    for seed in sementes():
        rng = comum.CountingRandom(seed)
        ops, saidas, palavras = [], [], []
        gasto = 0
        while gasto < 1600 or len(ops) < 40:  # passa de duas regenerações do MT (624 palavras)
            op = uma_operacao(sorteador)
            try:
                saida = executar(rng, op)
            except (ValueError, IndexError):
                saida = "err"
            ops.append(op)
            saidas.append(saida)
            palavras.append(rng.words)
            gasto = rng.words
        assert rng.posicao_confere(seed), seed
        casos.append({"seed": seed_json(seed), "ops": ops, "out": saidas, "words": palavras})
    with open(destino, "w") as f:
        json.dump({"ref": ref, "cases": casos}, f, separators=(",", ":"))
    n = sum(len(c["ops"]) for c in casos)
    print(f"{len(casos)} sementes, {n} chamadas, {sum(1 for c in casos for o in c['out'] if o == 'err')} erros")


if __name__ == "__main__":
    main()
