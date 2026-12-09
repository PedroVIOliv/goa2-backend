"""Entradas e saídas do PyTorch nas duas cabeças da rede, numa amostra de linhas (B0, para o B5).

A entrada de cada linha é a própria linha do `.npz` que está em `tests/fixtures/bot/` (o Rust a lê de
lá); aqui só se grava a saída do `Gen1PolicyValueModel` do modelo de produção (CPU, float32, uma thread,
`eval()`): para a cabeça de jogada, a nota (logit) de cada candidato que a máscara deixa valer, na
ordem dos candidatos; para a de valor, o valor em [-1, 1]. Os `float32` vão como 8 dígitos hexadecimais
(os bits). A comparação do Rust é por tolerância (1e-5), não bit a bit: a ordem das somas muda o
último bit fora do PyTorch.

Cada amostra é avaliada num lote só com as linhas sorteadas do mesmo pedaço (`chunk`), cortadas do
pedaço sem refazer o enchimento: `rows` diz quais. As linhas escolhidas são as de índice espaçado,
iguais a cada gravação.

Uso:
  ... gravar_rede.py --pasta <pasta do gravador, com train/> --out rede.json [--linhas 12]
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
    ap.add_argument("--linhas", type=int, default=12, help="linhas por cabeça e por jogo")
    args = ap.parse_args()

    ref = comum.referencia()
    import numpy as np
    import torch

    from automata.runtime.effects import register_all_effects
    from automata.models.shared_encoder.schema import StableValueTensorSchema, TensorFeatureSchema
    from automata.training.native_gen1 import load_current_gen1_parent_artifact
    from automata.training.native_npz import decision_batch, value_batch

    torch.set_num_threads(1)
    register_all_effects()  # como o gerador: todo herói, os de teste também (o escopo do modelo os conta)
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
    print(f"{len(jogos)} jogos, {sum(len(c['rows']) for g in jogos for h in ('policy', 'value') for c in g[h])} linhas")


if __name__ == "__main__":
    main()
