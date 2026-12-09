"""A régua da rede no PyTorch (B5): o mesmo que `bot/examples/regua_rede.rs`, para comparar.

Mede, em CPU com `torch.set_num_threads(1)`, milissegundos por avaliação do `forward_policy` e do
`forward_stable_value` do modelo de produção, nas mesmas linhas de `tests/fixtures/bot/rede.json`
(1x1, 2x2 e 3x3), cada uma num lote de 1 com o tamanho real (sem o enchimento do pedaço). Só a
conta da rede entra no tempo (a montagem do lote a partir dos `.npz` fica de fora, nos dois lados).

Uso (da raiz do repositório; PYTHONHASHSEED=0, CUDA_VISIBLE_DEVICES=, nas cpus livres):
  taskset -c 5 nice -n 19 <ref>/.venv/bin/python tools/conferencia/bot/regua_rede.py [segundos por grupo]
"""

import json
import sys
import time
from pathlib import Path

import comum

comum.exigir_ambiente()

RAIZ = Path(__file__).resolve().parents[3]
MATERIAL = RAIZ / "tests" / "fixtures" / "bot"


def recortar(arrays: dict, i: int):
    """A linha `i` do pedaço, sem o enchimento (a máscara de cada grupo é um prefixo)."""
    out = {}
    for chave, a in arrays.items():
        if a.ndim == 1:
            out[chave] = a[i : i + 1]
            continue
        grupo = "c" if chave == "policy_targets" else chave.rsplit("/", 1)[0]
        n = int(arrays[f"{grupo}/mask"][i].sum())
        out[chave] = a[i : i + 1, :n]
    return out


def main() -> None:
    segundos = float(sys.argv[1]) if len(sys.argv) > 1 else 3.0
    import numpy as np
    import torch

    from automata.models.shared_encoder.schema import StableValueTensorSchema, TensorFeatureSchema
    from automata.runtime.effects import register_all_effects
    from automata.training.native_gen1 import load_current_gen1_parent_artifact
    from automata.training.native_npz import decision_batch, value_batch

    torch.set_num_threads(1)
    register_all_effects()
    modelo = load_current_gen1_parent_artifact(
        comum.MODELO, expected_model_digest=comum.digest_do_modelo()
    ).model.eval()
    esq_d, esq_v = TensorFeatureSchema.current(), StableValueTensorSchema.current()

    rede = json.loads((MATERIAL / "rede.json").read_text())
    grupos: dict[tuple[str, bool], list] = {}
    for jogo in rede["games"]:
        tamanho = next(s for s in ("1v1", "2v2", "3v3") if s in jogo["dir"])
        for cabeca, politica in (("policy", True), ("value", False)):
            for pedaco in jogo[cabeca]:
                arrays = dict(np.load(MATERIAL / "train" / jogo["dir"] / pedaco["chunk"]))
                for i in pedaco["rows"]:
                    r = recortar(arrays, i)
                    if politica:
                        r.pop("policy_targets")
                        lote = decision_batch(r, esq_d)
                    else:
                        r.pop("red")
                        lote = value_batch(r, esq_v)
                    grupos.setdefault((tamanho, politica), []).append(lote)

    print(f"{'mesa':<5} {'cabeça':<7} {'linhas':>6} {'ms/aval.':>10} {'min ms':>10} {'aval./s':>10}")
    for (tamanho, politica), lotes in sorted(grupos.items()):
        def passada() -> float:
            t0 = time.perf_counter()
            with torch.inference_mode():
                for lote in lotes:
                    if politica:
                        modelo.forward_policy(lote)
                    else:
                        modelo.forward_stable_value(lote)
            return time.perf_counter() - t0

        passada()  # aquece
        total, melhor, avaliacoes = 0.0, float("inf"), 0
        while total < segundos:
            t = passada()
            total, melhor, avaliacoes = total + t, min(melhor, t), avaliacoes + len(lotes)
        print(
            f"{tamanho:<5} {'jogada' if politica else 'valor':<7} {len(lotes):>6} "
            f"{total / avaliacoes * 1e3:>10.3f} {melhor / len(lotes) * 1e3:>10.3f} {avaliacoes / total:>10.1f}"
        )


if __name__ == "__main__":
    main()
