"""Table of values of CPython's `random.Random` for Rust's `PyRandom` (B1).

Each case is a seed and a **mixed** sequence of calls (`random`, `getrandbits`,
`randbelow` with an `n` of any size up to 128 bits, `randrange`, `randint`, `choice`, `shuffle`,
`sample`, `choices` with and without weights, `uniform`, `randbytes`) on the same generator, with the result of
each one and the 32-bit words spent up to there (`words`, cumulative). Rust redoes the sequence and has
to give the same values and the same count (`tests/bot_sorteios.rs` / `src/py.rs`, `matches_cpython_bot`).

Seeds: integers of 1 to 256 bits (including those that the production generator derives by SHA-256 from
`namespace`, world seed and stream, `native_generation.derive_native_generation_seed`) and
negatives (CPython uses the absolute value), texts (version 2: the bytes plus their SHA-512) and bytes.

Encoding: `seed` = `{"int": "<hex of the modulus>", "neg": bool}`, `{"text": "..."}` or
`{"bytes": "<hex>"}`; result of `getrandbits` in hex (no leading zeros; "0" for zero); of
`randbelow`/`randrange`/`randint` in decimal (they fit in 128 bits with sign); of `random`/`uniform`, the
64 bits of the float in hex; of `choice`, the index; of `shuffle`/`sample`/`choices`, the list of indices
(the population is always `range(n)`); of `randbytes`, the bytes in hex. CPython error: `"err"`.

Usage:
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
    """The 256-bit seeds that the production generator derives (`derive_native_generation_seed`):
    one per world and per stream (`<SIDE>_SEARCH`, `_ACTION`, `_ENVIRONMENT`)."""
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
    """An `n` for `randbelow` (1 to 128 bits), with the extremes more frequent."""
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
            return ["randrange", str(min(n_aleatorio(r), 2**127 - 1)), None, "1"]  # Rust's cap: i128
        a = r.randrange(-1000, 1000)
        if forma == 1:
            return ["randrange", str(a), str(a + r.randrange(-3, 60)), "1"]  # sometimes empty: error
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
            pesos = [0.0] * n  # CPython refuses: total 0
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
    sorteador = random.Random(20261209)  # only chooses the operations: the table is re-recorded equal
    casos = []
    for seed in sementes():
        rng = comum.CountingRandom(seed)
        ops, saidas, palavras = [], [], []
        gasto = 0
        while gasto < 1600 or len(ops) < 40:  # goes past two regenerations of the MT (624 words)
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
    print(f"{len(casos)} seeds, {n} calls, {sum(1 for c in casos for o in c['out'] if o == 'err')} errors")


if __name__ == "__main__":
    main()
