"""Exporta os pesos do modelo de produção para o arquivo que o Rust lê (B5, `bot/src/net/`).

O formato (`goa2-net-v1`) é de propósito simples: 8 bytes de assinatura (`GOA2NET1`), o tamanho do
cabeçalho (`u32` little-endian), o cabeçalho em JSON (preenchido com espaços até o bloco de números
começar num múltiplo de 16) e o bloco: todos os tensores em `f32` little-endian, um depois do outro,
na ordem do `state_dict()`. O cabeçalho diz a origem (o digest e o sha256 do `weights.pt`), a
arquitetura (larguras, camadas), a forma de cada tipo de registro (colunas numéricas, vocabulário de
cada coluna categórica) e, para cada tensor, nome, forma e deslocamento em bytes dentro do bloco.

O exportador **recusa o que não conhece** (a arquitetura da rede é escrita à mão no Rust, e um
modelo diferente daria notas erradas em silêncio):
  - o manifesto tem de ser de um `GEN1_POLICY_STABLE_VALUE` da arquitetura `v1`, sem dropout, e os
    arquivos têm de bater com o sha256 e o tamanho do manifesto;
  - o modelo é carregado pelo mesmo carregador do gerador (confere o digest executável);
  - a estrutura (a lista de módulos e as formas) e o código do `forward` (a árvore sintática das
    funções que a conta do Rust copia, sem comentários nem formatação) têm de ser os que o Rust
    implementa (`ESTRUTURA_CONHECIDA` e `FORWARD_CONHECIDO` abaixo). Se o Python mudou, o exportador
    para com a diferença; porte a mudança para `bot/src/net/`, rode `--verificar` e só então
    atualize as duas constantes.

Uso (sempre só CPU, `PYTHONHASHSEED=0`, nas cpus livres):
  ... exportar_rede.py --out tests/fixtures/rede/h3-b.goa2net [--modelo <pasta do modelo>]
  ... exportar_rede.py --verificar tests/fixtures/rede/h3-b.goa2net   # reexporta e compara byte a byte
"""

import argparse
import ast
import hashlib
import inspect
import json
import struct
import sys
import textwrap
import zlib
from pathlib import Path

import comum

comum.exigir_ambiente()

MAGIA = b"GOA2NET1"
FORMATO = "goa2-net-v1"
ARQUITETURA = "goa2-gen1-policy-stable-value-v1"

# Os dois selos do que o Rust implementa. Ver o docstring: só se atualizam depois de portar a mudança.
ESTRUTURA_CONHECIDA = "3d9af780f7c14061ebf64e68c3030c10d6e11cfc52b78a3e0a62e4282632bf08"
FORWARD_CONHECIDO = "80b63c51ce1f5300c26a05a9ecf2d560528bb6fb561b6032c6d460dbc9a2cfa9"


def sha256(caminho: Path) -> str:
    return hashlib.sha256(caminho.read_bytes()).hexdigest()


def selo_do_forward() -> str:
    """sha256 das árvores sintáticas (sem docstrings) das funções cuja conta o Rust reproduz."""
    from automata.models.shared_encoder import batching, gen1_model, model

    funcoes = [
        gen1_model.Gen1PolicyValueModel.forward_policy,
        gen1_model.Gen1PolicyValueModel.forward_stable_value,
        gen1_model.Gen1PolicyValueModel.forward_stable_value_with_state,
        gen1_model.Gen1PolicyValueModel._encode_graph,
        gen1_model.Gen1PolicyValueModel._encode_state,
        gen1_model.Gen1PolicyValueModel._encode_single_context,
        gen1_model.Gen1PolicyValueModel._encode_candidates,
        model._RecordEncoder.forward,
        model._MessageLayer.forward,
        model._MessageLayer._scatter_add,
        batching.DecisionBatch.gather_candidate_targets,
        batching.masked_mean,
        batching.safe_gather,
    ]
    h = hashlib.sha256()
    for f in funcoes:
        arvore = ast.parse(textwrap.dedent(inspect.getsource(f)))
        for no in ast.walk(arvore):  # tira as docstrings: texto de ajuda não é conta
            corpo = getattr(no, "body", None)
            if (
                isinstance(corpo, list)
                and corpo
                and isinstance(corpo[0], ast.Expr)
                and isinstance(getattr(corpo[0], "value", None), ast.Constant)
                and isinstance(corpo[0].value.value, str)
            ):
                del corpo[0]
                if not corpo:
                    corpo.append(ast.Pass())
        h.update(f.__qualname__.encode() + ast.dump(arvore).encode())
    return h.hexdigest()


def descrever(modulo) -> dict:
    """Um `_RecordEncoder`: colunas numéricas, vocabulário e largura de cada coluna categórica."""
    camada1, camada2 = modulo.network[0], modulo.network[3]
    return {
        "numeric": modulo.numeric_width,
        "vocab": [e.num_embeddings for e in modulo.embeddings],
        "embedding": [e.embedding_dim for e in modulo.embeddings],
        "width": camada2.out_features,
        "input": camada1.in_features,
    }


def estrutura(modelo) -> list:
    """Os módulos que existem (caminho e tipo), sem os nomes dos tipos de registro nem as larguras:
    uma ficha nova no esquema ou um herói a mais no vocabulário não muda a conta; uma camada nova ou
    outra ativação muda. As formas dos tensores o Rust confere pelo cabeçalho, uma a uma."""
    from torch import nn

    itens = set()

    def anda(modulo, caminho):
        itens.add((caminho, type(modulo).__name__))
        for nome, filho in modulo.named_children():
            sub = "<K>" if isinstance(modulo, nn.ModuleDict) else "<i>" if isinstance(modulo, nn.ModuleList) else nome
            anda(filho, f"{caminho}.{sub}")

    anda(modelo, "")
    return sorted(itens)


def exportar(pasta: Path) -> bytes:
    import torch

    from automata.runtime.effects import register_all_effects
    from automata.training.native_gen1 import load_current_gen1_parent_artifact

    manifesto = json.loads((pasta / "manifest.json").read_text())
    config = manifesto["architecture_config"]
    if manifesto.get("artifact_kind") != "GEN1_POLICY_STABLE_VALUE" or manifesto.get("model_id") != ARQUITETURA:
        raise SystemExit(f"arquitetura desconhecida: {manifesto.get('artifact_kind')} / {manifesto.get('model_id')}")
    if (
        config.get("architecture_id") != ARQUITETURA
        or config.get("architecture_version") != 1
        or config.get("dropout") != 0.0
    ):
        raise SystemExit(f"config de arquitetura desconhecida: {config}")
    for nome, info in manifesto["files"].items():
        arquivo = pasta / nome
        if arquivo.stat().st_size != info["length"] or sha256(arquivo) != info["sha256"]:
            raise SystemExit(f"{nome} não bate com o manifesto (tamanho ou sha256)")

    register_all_effects()  # como o gerador: o escopo do modelo conta os heróis de teste
    carregado = load_current_gen1_parent_artifact(pasta, expected_model_digest=manifesto["model_digest"])
    modelo = carregado.model.eval()

    selo = hashlib.sha256(json.dumps(estrutura(modelo), sort_keys=True).encode()).hexdigest()
    if selo != ESTRUTURA_CONHECIDA:
        raise SystemExit(
            "a estrutura do modelo mudou em relação à que o Rust implementa (bot/src/net/).\n"
            f"selo novo: {selo}\n" + json.dumps(estrutura(modelo))
        )
    selo_f = selo_do_forward()
    if selo_f != FORWARD_CONHECIDO:
        raise SystemExit(
            "o código do forward mudou (ou a versão do Python, que muda a árvore sintática) em relação "
            "ao que o Rust implementa (bot/src/net/). Compare com o commit anterior do worktree de "
            f"referência, porte o que mudou e atualize FORWARD_CONHECIDO.\nselo novo: {selo_f}"
        )

    estado = {nome: t.detach().cpu().contiguous() for nome, t in modelo.state_dict().items()}
    if any(t.dtype != torch.float32 for t in estado.values()):
        raise SystemExit("só tensores float32")
    if set(estado) != set(manifesto["tensors"]):
        raise SystemExit("os tensores do modelo não são os do manifesto")

    corpo = bytearray()
    tensores = []
    for nome, t in estado.items():
        tensores.append({"name": nome, "shape": list(t.shape), "offset": len(corpo)})
        corpo += t.numpy().astype("<f4", copy=False).tobytes()

    tokens = [{"kind": k, **descrever(modelo.token_encoders[k])} for k in modelo.token_kinds]
    ligacoes = [{"kind": k, **descrever(modelo.edge_encoders[k])} for k in modelo.relationship_kinds]
    candidatos = [{"kind": k, **descrever(modelo.candidate_encoders[k])} for k in modelo.candidate_kinds]
    cfg = modelo.config
    cabecalho = {
        "format": FORMATO,
        "source": {
            "model_id": manifesto["model_id"],
            "model_digest": manifesto["model_digest"],
            "weights_pt_sha256": manifesto["files"]["weights.pt"]["sha256"],
            "weights_pt_length": manifesto["files"]["weights.pt"]["length"],
            "decision_schema_digest": cfg.decision_schema_digest,
            "stable_value_schema_digest": cfg.stable_value_schema_digest,
            "structure_seal": selo,
            "forward_seal": selo_f,
        },
        "architecture": {
            "id": cfg.architecture_id,
            "version": cfg.architecture_version,
            "token_width": cfg.token_width,
            "state_width": cfg.state_width,
            "candidate_width": cfg.candidate_width,
            "message_passing_layers": cfg.message_passing_layers,
        },
        "tokens": tokens,
        "relationships": ligacoes,
        "candidates": candidatos,
        "decision_context": descrever(modelo.decision_encoder),
        "value_context": descrever(modelo.value_context_encoder),
        "tensors": tensores,
        "blob": {"length": len(corpo), "crc32": f"{zlib.crc32(bytes(corpo)):08x}"},
    }
    texto = json.dumps(cabecalho, separators=(",", ":")).encode()
    # `8 + 4 + len(texto) + preenchimento` múltiplo de 16: o bloco começa alinhado.
    texto += b" " * (-(12 + len(texto)) % 16)
    return MAGIA + struct.pack("<I", len(texto)) + texto + bytes(corpo)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--modelo", type=Path, default=comum.MODELO)
    grupo = ap.add_mutually_exclusive_group(required=True)
    grupo.add_argument("--out", type=Path)
    grupo.add_argument("--verificar", type=Path, help="reexporta e compara byte a byte com este arquivo")
    args = ap.parse_args()

    dados = exportar(args.modelo)
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_bytes(dados)
        print(f"{args.out}: {len(dados)} bytes")
    else:
        if args.verificar.read_bytes() != dados:
            sys.exit(f"{args.verificar} não é o que este exportador gera do modelo {args.modelo}")
        print(f"{args.verificar}: igual ao que o exportador gera ({len(dados)} bytes)")


if __name__ == "__main__":
    main()
