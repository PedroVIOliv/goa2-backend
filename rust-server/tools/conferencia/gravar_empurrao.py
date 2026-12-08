"""Grava os cenários do empurrão de onda de várias faixas (`CheckLanePushStep._resolve_multi_lane`).

Numa partida aleatória quase nunca acontece o trono (uma faixa a um passo da base), o empate da
última onda ou dois empurrões ao mesmo tempo. Aqui o Python joga a rodada 1 normalmente e, na
entrada do fim da rodada (a mesma de `start_end_phase`, antes da foto do ponto de retomada),
arruma as faixas de um jeito escolhido: a zona de batalha de cada uma, quantas ondas faltam e qual
time ficou sem lacaios. Depois deixa o motor de referência resolver o fim da rodada (batalha de
lacaios, empurrão, nascimento, subida de nível) e mais uma rodada, e grava como as outras
partidas (`trace_games.py`, com `--views`).

O arquivo traz `scenario` na cabeça de cada partida. O teste (`tests/trace.rs`) pula o replay
desde o começo dessas partidas (o cenário muda o estado no meio, sem decisão) e confere só os
trechos a partir das fotos: o fim da rodada arrumado → o ponto seguinte, com o estado inteiro, os
pedidos, os eventos e as visões.

Uso (da raiz do repo, com o Python da referência; `regravar_fixtures.py` o chama):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/gravar_empurrao.py \\
      --out tests/fixtures/traces/empurrao-faixas.jsonl
  gzip -9 -n -f tests/fixtures/traces/empurrao-faixas.jsonl
"""

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import trace_games as tg  # noqa: E402  (ao lado deste arquivo)

# `lane`: (posição da zona de batalha na faixa, onde -1 é a base azul, ondas, time que fica sem
# lacaios na zona). A posição 1 é a praia vermelha (a um passo do trono vermelho), -2 a azul.
# Cada cenário fala das duas faixas; a que não é citada fica como estava (zona do meio, 7 ondas).
SCENARIOS = {
    "dois-empurroes": {1: (2, 7, "RED"), 2: (2, 7, "BLUE")},
    "um-empurrao": {1: (2, 7, "RED")},
    "trono-vermelho": {1: (1, 7, "RED")},
    "trono-azul": {2: (-2, 7, "BLUE")},
    "tronos-opostos": {1: (1, 7, "RED"), 2: (-2, 7, "BLUE")},
    "tronos-do-mesmo-time": {1: (1, 7, "RED"), 2: (1, 7, "RED")},
    "ultima-onda-decide": {1: (2, 1, "RED")},
    "ultima-onda-empata": {1: (2, 1, "RED"), 2: (-2, 7, None)},
    "ultima-onda-empata-com-heroi-no-nascimento": {1: (2, 1, "RED"), 2: (-2, 7, None),
                                                    "hero_on_spawn": 1},
    "onda-zerada-decide": {1: (2, 3, "RED"), 2: (2, 0, None)},
    "onda-zerada-empata": {1: (2, 3, "RED"), 2: (-2, 0, None)},
    "duas-ultimas-ondas": {1: (2, 1, "RED"), 2: (2, 7, "BLUE")},
    "dois-empurroes-com-heroi-no-nascimento": {1: (2, 7, "RED"), 2: (2, 7, "BLUE"),
                                                "hero_on_spawn": 2},
}


def arrange(state, spec):
    """Põe as faixas como o cenário pede."""
    from goa2.domain.models import TeamColor
    from goa2.engine.steps.combat import _respawn_minions_at_spawn_points, _wipe_minions_in_zone

    for lane_no, (idx, waves, loser) in ((k, v) for k, v in spec.items() if k != "hero_on_spawn"):
        lane_id = f"lane_{lane_no}"
        lane = state.board.lanes[lane_id]
        zone_id = lane[idx]
        _wipe_minions_in_zone(state, state.battle_zones[lane_id])
        state.battle_zones[lane_id] = zone_id
        _respawn_minions_at_spawn_points(state, lane_id, zone_id)
        state.wave_counters[lane_id] = waves
        if loser:
            team = TeamColor[loser]
            zone = state.board.zones[zone_id]
            for minion in state.teams[team].minions:
                if state.unit_locations.get(minion.id) in zone.hexes:
                    state.remove_unit(minion.id)
    lane_no = spec.get("hero_on_spawn")
    if lane_no:
        # Um herói parado num nascimento de lacaio da zona de batalha: o nascimento fica bloqueado
        # e o lacaio vira deslocamento pendente (`ResolveDisplacementStep`).
        zone = state.board.zones[state.battle_zones[f"lane_{lane_no}"]]
        spawn = next(sp for sp in zone.spawn_points if sp.is_minion_spawn)
        tile = state.board.get_tile(spawn.location)
        if tile and tile.occupant_id:
            state.remove_unit(tile.occupant_id)
        hero = next(h for t in state.teams.values() for h in t.heroes if h.team == spawn.team)
        state.move_unit(hero.id, spawn.location)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    a = ap.parse_args()
    import goa2.engine.phases as phases
    import goa2

    ref = goa2.__file__.rsplit("/src/", 1)[0]
    live = tg.install_hooks()
    installed = phases.start_end_phase
    current = {}

    def start_end_phase(state):
        # Só na rodada 1 e só uma vez por partida: a foto do ponto já sai com o cenário.
        if state is live.get("state") and current.get("spec") and state.round == 1:
            arrange(state, current.pop("spec"))
        installed(state)

    phases.start_end_phase = start_end_phase
    maps = [("magma_and_ice", ["Arien"], ["Brogan"]),
            ("across_the_river", ["Arien", "Wuk"], ["Brogan", "Tali"])]
    with open(a.out, "w") as f:
        for map_name, red, blue in maps:
            for seed, (name, spec) in enumerate(SCENARIOS.items(), 1):
                current["spec"] = spec
                views = tg.Views(0, full=False)
                record, result = tg.play(live, ref, map_name, red, blue, "LONG", seed, "random",
                                         2, None, views)
                record["game"]["scenario"] = name
                f.write(json.dumps(record, separators=(",", ":")) + "\n")
                print(f"{map_name} {name}: {result.reason} {result.winner} r{result.rounds} "
                      f"{len(record['decisions'])} decisões", flush=True)


if __name__ == "__main__":
    main()
