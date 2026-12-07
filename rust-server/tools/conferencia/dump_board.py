"""Foto dos tabuleiros como o motor de referência os carrega, para a conferência do Rust.

Uso (da raiz deste repo, com o Python da referência):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/dump_board.py data/maps tests/fixtures/board
"""

import json
import sys
from pathlib import Path

from goa2.engine.map_loader import load_map


def spawn(sp):
    if sp is None:
        return None
    return {"team": sp.team.value, "type": sp.type.value,
            "minion_type": sp.minion_type.value if sp.minion_type else None}


def hexkey(h):
    return [h.q, h.r, h.s]


def main(maps_dir: str, out_dir: str) -> None:
    for path in sorted(Path(maps_dir).glob("*.json")):
        b = load_map(str(path))
        tiles = sorted(
            ({"hex": hexkey(h), "zone_id": t.zone_id, "is_terrain": t.is_terrain,
              "spawn": spawn(t.spawn_point)} for h, t in b.tiles.items()),
            key=lambda t: t["hex"],
        )
        zones = {
            # "hexes_order": a ordem em que o Python percorre o conjunto (os lacaios
            # iniciais são numerados nela).
            z.id: {"label": z.label, "hexes": sorted(hexkey(h) for h in z.hexes),
                   "hexes_order": [hexkey(h) for h in z.hexes],
                   "neighbors": sorted(z.neighbors),
                   "spawn_points": [hexkey(sp.location) for sp in z.spawn_points]}
            for z in b.zones.values()
        }
        out = {"map_id": b.map_id, "tiles": tiles, "zones": zones,
               "zone_order": list(b.zones),
               "spawn_points": [dict(hex=hexkey(sp.location), **spawn(sp)) for sp in b.spawn_points],
               "lanes": b.lanes, "starting_battle_zones": b.starting_battle_zones}
        Path(out_dir, path.name).write_text(json.dumps(out, separators=(",", ":")))
        print(path.name, len(tiles), "tiles")


if __name__ == "__main__":
    main(*sys.argv[1:3])
