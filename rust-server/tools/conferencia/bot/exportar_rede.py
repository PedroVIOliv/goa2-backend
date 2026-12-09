"""Exports the production model's weights to the file that Rust reads (B5, `bot/src/net/`).

The format (`goa2-net-v1`) is deliberately simple: 8 bytes of signature (`GOA2NET1`), the header
size (`u32` little-endian), the header in JSON (padded with spaces until the block of numbers
starts at a multiple of 16) and the block: all the tensors as little-endian `f32`, one after the other,
in the order of the `state_dict()`. The header says the origin (the digest and sha256 of `weights.pt`), the
architecture (widths, layers), the shape of each record type (numeric columns, vocabulary of
each categorical column) and, for each tensor, name, shape and byte offset inside the block.

The exporter **refuses what it does not know** (the network's architecture is written by hand in Rust, and a
different model would silently give wrong scores):
  - the manifest has to be from a `GEN1_POLICY_STABLE_VALUE` of architecture `v1`, without dropout, and the
    files have to match the manifest's sha256 and size;
  - the model is loaded by the same loader as the generator (checks the executable digest);
  - the structure (the list of modules and the shapes) and the `forward` code (the syntax tree of the
    functions that Rust's computation copies, without comments or formatting) have to be those that Rust
    implements (`ESTRUTURA_CONHECIDA` and `FORWARD_CONHECIDO` below). If Python changed, the exporter
    stops with the difference; port the change to `bot/src/net/`, run `--verificar` and only then
    update the two constants.

Usage (always CPU only, `PYTHONHASHSEED=0`, on the free cpus):
  ... exportar_rede.py --out tests/fixtures/rede/h3-b.goa2net [--modelo <model folder>]
  ... exportar_rede.py --verificar tests/fixtures/rede/h3-b.goa2net   # re-exports and compares byte for byte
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

# The two seals of what Rust implements. See the docstring: they are only updated after porting the change.
ESTRUTURA_CONHECIDA = "3d9af780f7c14061ebf64e68c3030c10d6e11cfc52b78a3e0a62e4282632bf08"
FORWARD_CONHECIDO = "80b63c51ce1f5300c26a05a9ecf2d560528bb6fb561b6032c6d460dbc9a2cfa9"


def sha256(caminho: Path) -> str:
    return hashlib.sha256(caminho.read_bytes()).hexdigest()


def selo_do_forward() -> str:
    """sha256 of the syntax trees (without docstrings) of the functions whose computation Rust reproduces."""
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
        for no in ast.walk(arvore):  # strips the docstrings: help text is not computation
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
    """A `_RecordEncoder`: numeric columns, vocabulary and width of each categorical column."""
    camada1, camada2 = modulo.network[0], modulo.network[3]
    return {
        "numeric": modulo.numeric_width,
        "vocab": [e.num_embeddings for e in modulo.embeddings],
        "embedding": [e.embedding_dim for e in modulo.embeddings],
        "width": camada2.out_features,
        "input": camada1.in_features,
    }


def estrutura(modelo) -> list:
    """The modules that exist (path and type), without the record type names nor the widths:
    a new token in the schema or one more hero in the vocabulary does not change the computation; a new layer or
    another activation does. Rust checks the tensor shapes through the header, one by one."""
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
        raise SystemExit(f"unknown architecture: {manifesto.get('artifact_kind')} / {manifesto.get('model_id')}")
    if (
        config.get("architecture_id") != ARQUITETURA
        or config.get("architecture_version") != 1
        or config.get("dropout") != 0.0
    ):
        raise SystemExit(f"unknown architecture config: {config}")
    for nome, info in manifesto["files"].items():
        arquivo = pasta / nome
        if arquivo.stat().st_size != info["length"] or sha256(arquivo) != info["sha256"]:
            raise SystemExit(f"{nome} does not match the manifest (size or sha256)")

    register_all_effects()  # like the generator: the model's scope counts the test heroes
    carregado = load_current_gen1_parent_artifact(pasta, expected_model_digest=manifesto["model_digest"])
    modelo = carregado.model.eval()

    selo = hashlib.sha256(json.dumps(estrutura(modelo), sort_keys=True).encode()).hexdigest()
    if selo != ESTRUTURA_CONHECIDA:
        raise SystemExit(
            "the model's structure changed relative to the one Rust implements (bot/src/net/).\n"
            f"new seal: {selo}\n" + json.dumps(estrutura(modelo))
        )
    selo_f = selo_do_forward()
    if selo_f != FORWARD_CONHECIDO:
        raise SystemExit(
            "the forward code changed (or the Python version, which changes the syntax tree) relative "
            "to what Rust implements (bot/src/net/). Compare with the reference worktree's previous "
            f"commit, port what changed and update FORWARD_CONHECIDO.\nnew seal: {selo_f}"
        )

    estado = {nome: t.detach().cpu().contiguous() for nome, t in modelo.state_dict().items()}
    if any(t.dtype != torch.float32 for t in estado.values()):
        raise SystemExit("only float32 tensors")
    if set(estado) != set(manifesto["tensors"]):
        raise SystemExit("the model's tensors are not the manifest's")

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
    # `8 + 4 + len(text) + padding` a multiple of 16: the block starts aligned.
    texto += b" " * (-(12 + len(texto)) % 16)
    return MAGIA + struct.pack("<I", len(texto)) + texto + bytes(corpo)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--modelo", type=Path, default=comum.MODELO)
    grupo = ap.add_mutually_exclusive_group(required=True)
    grupo.add_argument("--out", type=Path)
    grupo.add_argument("--verificar", type=Path, help="re-exports and compares byte for byte with this file")
    args = ap.parse_args()

    dados = exportar(args.modelo)
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_bytes(dados)
        print(f"{args.out}: {len(dados)} bytes")
    else:
        if args.verificar.read_bytes() != dados:
            sys.exit(f"{args.verificar} is not what this exporter generates from the model {args.modelo}")
        print(f"{args.verificar}: equal to what the exporter generates ({len(dados)} bytes)")


if __name__ == "__main__":
    main()
