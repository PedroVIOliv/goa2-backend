"""Valores do CPython que o Rust imita (src/py.rs): hash de casa, SHA-512, random.Random.

Uso: <python da referência> tools/conferencia/py_values.py tests/fixtures/py_values.json
"""

import hashlib
import json
import random
import sys

out = {
    "hex_hash": [[q, r, -q - r, hash((q, r, -q - r))] for q in range(-17, 18, 3) for r in range(-17, 18, 2)]
    + [[1, -2, 1, hash((1, -2, 1))], [-1, 0, 1, hash((-1, 0, 1))], [0, -1, 1, hash((0, -1, 1))]],
    "sha512_abc": hashlib.sha512(b"abc").hexdigest(),
    "int_seeds": [],
    "str_seeds": [],
}
for seed in [0, 1, 7, 900010, 2**32 + 5, 2**64 - 1, 2**127 + 12345]:
    r = random.Random(seed)
    out["int_seeds"].append({"seed": str(seed), "randbelow_1000": [r._randbelow(1000) for _ in range(5)],
                             "random_after53": int(r.random() * 2**53)})
for seed in ["goa2:mine-supply:1", "goa2:mine-supply:900010", "x"]:
    r = random.Random(seed)
    xs = list(range(20))
    r.shuffle(xs)
    out["str_seeds"].append({"seed": seed, "shuffle20": xs})
json.dump(out, open(sys.argv[1], "w"))
print(sys.version.split()[0], "ok")
