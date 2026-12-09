"""PyTorch inputs and outputs on the network's two heads, on a sample of rows (B0, for B5).

Each row's input is the `.npz` row itself that is in `tests/fixtures/bot/` (Rust reads it from
there); here only the output of the production model's `Gen1PolicyValueModel` is recorded (CPU, float32, one thread,
`eval()`): for the move head, the score (logit) of each candidate that the mask lets count, in the
order of the candidates; for the value head, the value in [-1, 1]. The `float32` go as 8 hexadecimal digits
(the bits). Rust's comparison is by tolerance (1e-5), not bit for bit: the order of the sums changes the
last bit outside PyTorch.

Each sample is evaluated in a single batch with the drawn rows of the same chunk (`chunk`), cut from the
chunk without redoing the padding: `rows` says which. The rows chosen are those of spaced index,
equal at each recording.

Usage:
  ... gravar_rede.py --pasta <recorder folder, with train/> --out rede.json [--linhas 12]
"""

import argparse
import json
from pathlib import Path

import comum

comum.exigir_ambiente()


def espacadas(n: int, k: int) -> list[int]:
    if n <= k:
        return list(range(n))
    return sorted({round(i * (n - 1) / (k - 1)) for i in range(k)})


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--pasta", type=Path, required=True)
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--linhas", type=int, default=12, help="rows per head and per game")
    args = ap.parse_args()

    ref = comum.referencia()
    import numpy as np
    import torch

    from automata.runtime.effects import register_all_effects
    from automata.models.shared_encoder.schema import StableValueTensorSchema, TensorFeatureSchema
    from automata.training.native_gen1 import load_current_gen1_parent_artifact
    from automata.training.native_npz import decision_batch, value_batch

    torch.set_num_threads(1)
    register_all_effects()  # like the generator: every hero, the test ones too (the model's scope counts them)
    digest = comum.digest_do_modelo()
    modelo = load_current_gen1_parent_artifact(comum.MODELO, expected_model_digest=digest).model.eval()
    esquema_d, esquema_v = TensorFeatureSchema.current(), StableValueTensorSchema.current()

    jogos = []
    for meta in sorted(args.pasta.glob("train/*/meta.json")):
        pasta = meta.parent
        if not list(pasta.glob("*.npz")):
            continue
        saida = {"dir": pasta.name, "policy": [], "value": []}
        for cabeca in ("policy", "value"):
            for caminho in sorted(pasta.glob(f"{cabeca}-*.npz")):
                arrays = dict(np.load(caminho))
                linhas = espacadas(len(arrays["c/mask"] if cabeca == "policy" else arrays["v/mask"]), args.linhas)
                recorte = {k: v[linhas] for k, v in arrays.items()}
                with torch.no_grad():
                    if cabeca == "policy":
                        recorte.pop("policy_targets")
                        logits = modelo.forward_policy(decision_batch(recorte, esquema_d)).policy_logits
                        mascara = recorte["c/mask"].astype(bool)
                        itens = [
                            [comum.fx32(float(x)) for x in logits[i][torch.from_numpy(mascara[i])].tolist()]
                            for i in range(len(linhas))
                        ]
                    else:
                        recorte.pop("red")
                        valores = modelo.forward_stable_value(value_batch(recorte, esquema_v)).value
                        itens = [comum.fx32(float(x)) for x in valores.tolist()]
                saida[cabeca].append({"chunk": caminho.name, "rows": linhas, "out": itens})
        jogos.append(saida)

    args.out.write_text(json.dumps({
        "ref": ref, "model_digest": digest, "dtype": "float32 (8 hex digits, the bits)",
        "tolerance": 1e-5, "games": jogos,
    }, separators=(",", ":")))
    print(f"{len(jogos)} games, {sum(len(c['rows']) for g in jogos for h in ('policy', 'value') for c in g[h])} rows")


if __name__ == "__main__":
    main()
