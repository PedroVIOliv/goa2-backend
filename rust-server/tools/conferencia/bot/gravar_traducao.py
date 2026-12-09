"""Grava o material do teste sem motor da tradução da posição (B4 de `docs/pesquisa/bot-no-rust.md`).

A tradução do Rust refaz os tensores que o Python grava; este material guarda o que dá para conferir
sem jogar nada, tudo calculado pelo próprio código de produção da referência:

- `blake2b`: o `hashlib.blake2b(payload, digest_size=16)` de entradas de vários tamanhos (a
  fronteira de 128 bytes do bloco pesa);
- `hash`: o vetor de `TensorFeatureSchema._hashed_string` (BLAKE2b + n-gramas de caracteres) de cada
  texto, nos dois espaços de nomes (`ACTION` e `OPTION`), como os 32 bits de cada `float32`. Os
  textos são todo texto de opção do material do B0 (`opts`/`legal`) e alguns casos de escape;
- `canonico`: o `_canonical` do codificador de grafo (`json.dumps(sort_keys, separators)`) de
  cartas mascaradas e outros valores;
- `cartas`: cenários de cartas de um herói passados ao `_GraphBuilder._cards` de verdade: as
  referências que saem (a numeração das cartas viradas, que vem da ordem do JSON canônico) e o que
  cada uma carrega;
- `vocabulario`: o índice que o esquema dá a textos de uma coluna categórica (conhecido, não
  conhecido, ausente);
- `mapas`: para cada mapa embutido, as referências de casa, zona e faixa na ordem em que o grafo as
  numera (ordem de texto por bytes): o que o Rust tem de reproduzir lendo o mesmo mapa.

Uso (da raiz deste repo; `regravar_bot.sh` roda este junto dos outros):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  CUDA_VISIBLE_DEVICES="" PYTHONHASHSEED=0 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=$REF/src \\
      taskset -c 4-7,12-15 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/gravar_traducao.py \\
      --saida tests/fixtures/bot/traducao.json.gz
"""

import argparse
import gzip
import hashlib
import json
import random
from pathlib import Path

import comum

comum.exigir_ambiente()

MATERIAL = Path(__file__).resolve().parents[3] / "tests" / "fixtures" / "bot"
MODELO = comum.MODELO


def textos_do_material() -> list[str]:
    """Todo texto de opção do material do B0, em ordem estável, sem repetição."""
    vistos: dict[str, None] = {}
    for nome in ("regra-de-bolso", "busca-material", "busca-rede"):
        with gzip.open(MATERIAL / f"{nome}.jsonl.gz", "rt") as f:
            for linha in f:
                jogo = json.loads(linha)
                if jogo.get("type") != "game" or not isinstance(jogo.get("decisions"), list):
                    continue
                for d in jogo["decisions"]:
                    for chave in ("opts", "legal", "hand"):
                        for x in d.get(chave) or []:
                            if isinstance(x, str) and x:
                                vistos.setdefault(x, None)
    # Casos que o material não traz: escapes do JSON, fora do ASCII, o limite dos blocos.
    extras = [
        "a",
        'aspas " e barra \\',
        "linha\nnova\te\rretorno",
        "\x00\x01\x1f\x7f",
        "acentuação ção ü",
        "emoji \U0001f600 fora do plano básico",
        "x" * 120,
        "y" * 121,
        "hex_-1_2_-1",
        "SKIP",
        "PASS",
    ]
    for x in extras:
        vistos.setdefault(x, None)
    return list(vistos)


def hash_vetores(textos: list[str]) -> dict:
    from automata.models.shared_encoder.schema.feature_schema import (
        HashedStringFeature,
        TensorFeatureSchema,
    )

    saida = {"dimension": 64, "min_n": 1, "max_n": 4, "textos": []}
    for texto in textos:
        item = {"texto": texto}
        for espaco in ("ACTION", "OPTION"):
            feature = HashedStringFeature(
                source="x", namespace=espaco, dimension=64, min_n=1, max_n=4
            )
            vetor = TensorFeatureSchema._hashed_string(feature, texto)
            item[espaco] = "".join(comum.fx32(v) for v in vetor)
        saida["textos"].append(item)
    return saida


def blake2b() -> list[dict]:
    rng = random.Random(7)
    casos = []
    for tamanho in (0, 1, 2, 3, 55, 56, 63, 64, 65, 127, 128, 129, 255, 256, 257, 1000):
        dado = bytes(rng.randrange(256) for _ in range(tamanho))
        casos.append(
            {
                "entrada": dado.hex(),
                "digest16": hashlib.blake2b(dado, digest_size=16).hexdigest(),
                "digest64": hashlib.blake2b(dado, digest_size=64).hexdigest(),
            }
        )
    return casos


def canonico() -> list[dict]:
    from automata.observation.graph.encoder import _canonical

    valores = [
        None,
        True,
        0,
        -5,
        "texto",
        'aspas " barra \\ e quebra \n',
        "ação \U0001f600",
        [],
        {},
        {"b": 1, "a": [1, 2, {"z": None, "y": False}]},
        {
            "tier": "UNTIERED",
            "color": None,
            "primary_action": None,
            "primary_action_value": None,
            "secondary_actions": {"HOLD": 0},
            "effect_id": None,
            "effect_text": "",
            "initiative": 0,
            "state": "HAND",
            "is_facedown": True,
            "item": None,
            "is_active": False,
        },
        {"ç": 1, "a": 2, "A": 3, "_": 4, "é": 5},
    ]
    return [{"valor": v, "texto": _canonical(v)} for v in valores]


def carta_mascarada(estado: str, desvirada: bool, hold: bool, ativa: bool = False, tier: str = "UNTIERED") -> dict:
    return {
        "tier": tier,
        "color": None,
        "primary_action": None,
        "primary_action_value": None,
        "secondary_actions": {"HOLD": 0} if hold else {},
        "effect_id": None,
        "effect_text": "",
        "initiative": 0,
        "state": estado,
        "is_facedown": not desvirada,
        "item": None,
        "is_active": ativa,
    }


def carta_inteira(id_: str, cor: str, tier: str, estado: str) -> dict:
    return {
        "id": id_,
        "name": id_.replace("_", " ").title(),
        "image_id": "",
        "tier": tier,
        "color": cor,
        "primary_action": "ATTACK",
        "primary_action_value": 3,
        "secondary_actions": {"DEFENSE": 2, "MOVEMENT": 3},
        "effect_id": f"{id_}_effect",
        "effect_text": "texto",
        "initiative": 7,
        "state": estado,
        "is_facedown": False,
        "is_ranged": False,
        "range_value": 0,
        "radius_value": 0,
        "item": None,
        "is_active": False,
    }


def cenarios_de_cartas() -> list[dict]:
    """Heróis com cartas viradas em áreas e estados diferentes: o que o Rust tem de numerar igual."""
    m = carta_mascarada
    heroi_a = {
        "id": "hero_a",
        "hand": [carta_inteira("zeta", "RED", "I", "HAND"), carta_inteira("alfa", "GREEN", "II", "HAND")],
        "deck": {"count": 3},
        "spellbook": None,
        "cast_spells": [],
        "played_cards": [m("PLAYED", False, False), None, m("PLAYED", False, True)],
        "current_turn_card": m("PLAYED", False, False, True),
        "extra_turn_card": None,
        "discard_pile": [
            m("DISCARD", False, True),
            m("DISCARD", False, False),
            carta_inteira("beta", "BLUE", "I", "DISCARD"),
            m("DISCARD", False, False),
        ],
        "ultimate_card": carta_inteira("ult", "PURPLE", "UNTIERED", "UNPLAYED"),
    }
    heroi_b = {
        "id": "hero_b",
        "hand": [],
        "hand_size": 4,
        "deck": {"count": 5},
        "spellbook": {"count": 2},
        "cast_spells": [],
        "played_cards": [m("PLAYED", False, False)],
        "current_turn_card": m("PLAYED", False, False),
        "extra_turn_card": m("PLAYED", False, True),
        "discard_pile": [m("DISCARD", False, False, tier="I"), m("DISCARD", False, True)],
        "ultimate_card": m("UNPLAYED", False, False),
    }
    heroi_c = {
        "id": "hero_c",
        "hand": [],
        "deck": {"count": 0},
        "spellbook": None,
        "cast_spells": [],
        "played_cards": [],
        "current_turn_card": None,
        "extra_turn_card": None,
        "discard_pile": [m("DISCARD", False, False)] * 3,
        "ultimate_card": None,
    }
    return [
        {"nome": "um herói só", "equipes": {"RED": [heroi_a]}},
        {"nome": "dois times", "equipes": {"BLUE": [heroi_b], "RED": [heroi_a, heroi_c]}},
    ]


def cartas() -> list[dict]:
    from automata.models.contracts import PublicSnapshot, Viewer
    from automata.observation.graph.encoder import _GraphBuilder

    saida = []
    for cenario in cenarios_de_cartas():
        equipes = {
            cor: {"color": cor, "life_counters": 5, "heroes": [dict(h, team=cor, name=h["id"], level=1, gold=0, items={}, rune_slots={}) for h in herois], "minions": []}
            for cor, herois in cenario["equipes"].items()
        }
        snap = PublicSnapshot(
            schema_version=2,
            viewer=Viewer(schema_version=2, private_hero_id="hero_a", perspective_team="RED"),
            map_id="forgotten_island",
            game_type="LONG",
            public_state={
                "phase": "PLANNING",
                "round": 1,
                "turn": 1,
                "teams": equipes,
                "board": {"tiles": {}, "zones": {}, "entity_locations": {}},
                "automata_topology": {"lanes": {}, "unit_relationships": {}},
                "automata_context": {},
            },
        )
        g = _GraphBuilder(snap)
        g._global_and_teams()
        g._heroes()
        g._cards()
        tokens = sorted(
            (t for t in g.tokens if t.kind == "CARD"), key=lambda t: (t.kind, t.local_ref)
        )
        saida.append(
            {
                "nome": cenario["nome"],
                "equipes": cenario["equipes"],
                "cartas": [
                    {
                        "ref": t.local_ref,
                        "dono": t.features["owner_ref"],
                        "area": t.features["area"],
                        "visibilidade": t.features["visibility"],
                        "contagem": t.features["count"],
                        "id": t.features["card_id"],
                    }
                    for t in tokens
                ],
            }
        )
    return saida


def vocabulario() -> list[dict]:
    """O índice que o esquema de produção dá a um texto de cada coluna categórica."""
    esquema = json.loads((MODELO / "decision_schema.json").read_text())
    casos = []
    for grupo in ("tokens", "candidates"):
        for registro in esquema[grupo]:
            for coluna in registro["categorical"]:
                palavras = coluna["vocabulary"]
                for texto in (palavras[3:6] + ["__desconhecido__", palavras[-1]]):
                    casos.append(
                        {
                            "tipo": registro["kind"],
                            "coluna": coluna["source"],
                            "texto": texto,
                            "indice": palavras.index(texto) if texto in palavras else 1,
                        }
                    )
    return casos


def mapas() -> list[dict]:
    """A ordem das casas, zonas e faixas de cada mapa embutido, como o `_GraphBuilder` as numera."""
    from automata.observation.graph.encoder import _tile_ref
    from goa2.engine.map_loader import load_map

    saida = []
    for arquivo in sorted((comum.REF / "src" / "goa2" / "data" / "maps").glob("*.json")):
        board = load_map(str(arquivo))
        casas = sorted(_tile_ref({"q": h.q, "r": h.r, "s": h.s}) for h in board.tiles)
        saida.append(
            {
                "mapa": arquivo.stem,
                "casas": casas,
                "zonas": sorted(board.zones),
                "faixas": [
                    {"id": lane_id, "zonas": list(zonas)} for lane_id, zonas in sorted(board.lanes.items())
                ],
            }
        )
    return saida


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--saida", type=Path, required=True)
    args = ap.parse_args()
    ref = comum.referencia()
    textos = textos_do_material()
    material = {
        "ref": ref,
        "blake2b": blake2b(),
        "hash": hash_vetores(textos),
        "canonico": canonico(),
        "cartas": cartas(),
        "vocabulario": vocabulario(),
        "mapas": mapas(),
    }
    args.saida.parent.mkdir(parents=True, exist_ok=True)
    with gzip.GzipFile(args.saida, "wb", compresslevel=9, mtime=0) as f:
        f.write(json.dumps(material, separators=(",", ":"), ensure_ascii=True).encode())
    print(f"{len(textos)} textos; {args.saida.stat().st_size} bytes em {args.saida}")


if __name__ == "__main__":
    main()
