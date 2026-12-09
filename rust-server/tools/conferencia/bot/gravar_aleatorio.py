"""Records games of the random bot (`RandomAgent`) for the B2 check of `docs/pesquisa/bot-no-rust.md`.

The path is the production generator's for the rule of thumb (`generate_heuristic_npz_game`): the
harness's `run_game` with one agent per hero (seed `world_seed * 16 + index`, as
production seeds the `HeuristicAgent`s), `max_rounds=200` (production's 40 cuts most of the
random games, which take from 12 to 52 rounds; the cut serves the generator to discard a bad
game, and here we want them to the end) and production's
`_HeuristicChoiceRecorder` as the `decision_observer`, which writes the list of moves
(`moves`) of the `meta.json`. Only two things stay out: the `NpzGameRecorder` (the `.npz` rows are
no use to the random bot) and the `boundary_observer` (it only observes the stable boundaries; the random bot does not
use them). Nothing is edited in the reference.

Rust plays **from the seed alone** (`bot/tests/random.rs`): it creates the game, seeds a
`RandomBot` per hero and the list of moves has to come out equal, move by move, and each generator has to
have spent the same 32-bit words (`words`, counted by `comum.CountingRandom`).

Records `aleatorio.jsonl.gz` (one record per game: table, map, type, seeds, result and the
words spent per hero) and `train/<seed>-NvN-aleatorio/meta.json` (the moves, in compact JSON
to fit the folder's 15 MB cap).

Usage (from the root of this repo; `regravar_bot.sh` runs all the recorders):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  CUDA_VISIBLE_DEVICES="" PYTHONHASHSEED=0 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=$REF/src \\
      taskset -c 4-7,12-15 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/gravar_aleatorio.py \\
      --out <temporary folder> [--jogos name,name]
"""

import argparse
import gzip
import json
import time
from pathlib import Path

import comum

comum.exigir_ambiente()

SEMENTE_BASE = 970000  # below 1,000,000 (the training range), far from the rule of thumb and the search

FI, MAGMA, CLIFFS = "forgotten_island", "magma_and_ice", "vexing_cliffs_v2"
# (name, seed, red, blue, map, type). All to the end (`max_rounds` 200). The
# production generator plays LONG on `forgotten_island`; the other tables vary the type and the map so the
# random bot goes through more requests (the two lanes, the multi-piece heroes, two-card heroes,
# spellbook heroes and individual-victory heroes).
JOGOS = [
    ("a-1v1-arien-brogan", SEMENTE_BASE + 1, ["Arien"], ["Brogan"], FI, "LONG"),
    ("a-1v1-razzle-gydion", SEMENTE_BASE + 2, ["Razzle"], ["Gydion"], FI, "LONG"),
    ("a-1v1-emmitt-cutter", SEMENTE_BASE + 3, ["Emmitt"], ["Cutter"], CLIFFS, "QUICK"),
    ("a-2v2-min-hanu-trinkets-wuk", SEMENTE_BASE + 4, ["Min", "Hanu"], ["Trinkets", "Wuk"], FI, "LONG"),
    ("a-2v2-wasp-sabina-garrus-whisper", SEMENTE_BASE + 5, ["Wasp", "Sabina"], ["Garrus", "Whisper"], MAGMA, "LONG"),
    ("a-2v2-tali-xargatha-snorri-misa", SEMENTE_BASE + 6, ["Tali", "Xargatha"], ["Snorri", "Misa"], FI, "QUICK"),
    ("a-3v3-razzle-min-gydion-nebkher-tali-emmitt", SEMENTE_BASE + 7, ["Razzle", "Min", "Gydion"], ["NebKher", "Tali", "Emmitt"], FI, "LONG"),
    ("a-3v3-dodger-mortimer-ursafar-trinkets-misa-bain", SEMENTE_BASE + 8, ["Dodger", "Mortimer", "Ursafar"], ["Trinkets", "Misa", "Bain"], FI, "QUICK"),
    ("a-3v3-hanu-cutter-brynn-rowenna-takahide-tigerclaw", SEMENTE_BASE + 9, ["Hanu", "Cutter", "Brynn"], ["Rowenna", "Takahide", "Tigerclaw"], FI, "LONG"),
]
RODADAS = 200  # production uses 40, which cuts most of the random games (from 12 to 52 rounds)


class Recorder:
    """The `NpzGameRecorder` that the `_HeuristicChoiceRecorder` expects, with only what it uses (`add_meta`)."""

    def __init__(self):
        self.meta = {}

    def add_meta(self, **kw):
        self.meta.update(kw)


def jogar(jogo, contar: bool):
    """Plays the game through the production path. `contar` swaps each agent's generator for one that
    counts the words spent (slower: the benchmark plays without it). Returns `(result, moves,
    agents, heroes, seconds)`."""
    from automata.agents.random_agent import RandomAgent
    from automata.harness.game_runner import run_game
    from automata.training import native_generation as ng

    nome, semente, vermelho, azul, mapa, tipo = jogo
    heroes = [*ng._hero_ids(tuple(vermelho)), *ng._hero_ids(tuple(azul))]
    agentes = {h: RandomAgent(semente * 16 + i) for i, h in enumerate(heroes)}
    if contar:  # with the same seed, before the first draw
        for i, h in enumerate(heroes):
            agentes[h]._rng = comum.CountingRandom(semente * 16 + i)
    caminho = Path(ng.__file__).resolve().parents[2] / "goa2" / "data" / "maps" / f"{mapa}.json"
    rec = Recorder()
    inicio = time.perf_counter()
    resultado = run_game(
        list(vermelho), list(azul), agentes, map_path=str(caminho), game_type=tipo, seed=semente,
        max_rounds=RODADAS, decision_observer=ng._HeuristicChoiceRecorder(rec, agentes, picks=False),
    )
    return resultado, rec.meta["moves"], agentes, heroes, time.perf_counter() - inicio


def gravar_jogo(jogo, saida: Path) -> dict:
    nome, semente, vermelho, azul, mapa, tipo = jogo
    resultado, moves, agentes, heroes, segundos = jogar(jogo, contar=True)
    ruins = [h for i, h in enumerate(heroes) if not agentes[h]._rng.posicao_confere(semente * 16 + i)]
    if ruins:
        raise RuntimeError(f"{nome}: the draw counter does not explain the generator state of {ruins}")
    tamanho = len(vermelho)
    pasta = saida / "train" / f"{semente:07d}-{tamanho}v{tamanho}-aleatorio"
    pasta.mkdir(parents=True, exist_ok=True)
    (pasta / "meta.json").write_text(json.dumps({
        "red": vermelho, "blue": azul, "split": "training", "world_seed": semente, "agent": "random",
        "winner": resultado.winner_side, "rounds": resultado.rounds, "moves": moves,
    }, separators=(",", ":")))
    print(f"{nome}: {len(moves)} moves, {resultado.rounds} rounds, {resultado.reason}, "
          f"winner {resultado.winner}, {segundos:.1f} s", flush=True)
    return {
        "type": "game", "name": nome, "world_seed": semente, "map": mapa, "game_type": tipo,
        "red": vermelho, "blue": azul, "max_rounds": RODADAS,
        "agent_seeds": [semente * 16 + i for i in range(len(heroes))],
        "words": [agentes[h]._rng.words for h in heroes],  # in the order of the heroes (red, then blue)
        "reason": resultado.reason, "winner": resultado.winner, "winner_side": resultado.winner_side,
        "rounds": resultado.rounds, "turns": resultado.turns, "decisions": len(moves),
        "dir": pasta.name,  # the time goes in the benchmark (`regua.py`), not here: it is not reproducible
    }


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True, help="temporary folder (creates train/ inside)")
    ap.add_argument("--jogos", help="comma-separated names (default: all)")
    ap.add_argument("--arquivo", default="aleatorio.jsonl.gz")
    args = ap.parse_args()

    ref = comum.referencia()
    escolhidos = set(args.jogos.split(",")) if args.jogos else None
    jogos = [j for j in JOGOS if escolhidos is None or j[0] in escolhidos]
    args.out.mkdir(parents=True, exist_ok=True)
    cabecalho = {"type": "header", "tool": "gravar_aleatorio.py", "ref": ref,
                 "agent": {"kind": "random", "seed": "semente*16+indice", "max_rounds": RODADAS}}
    with gzip.GzipFile(args.out / args.arquivo, "wb", compresslevel=9, mtime=0) as f:
        f.write((json.dumps(cabecalho, separators=(",", ":")) + "\n").encode())
        for jogo in jogos:
            registro = gravar_jogo(jogo, args.out)
            f.write((json.dumps(registro, separators=(",", ":")) + "\n").encode())


if __name__ == "__main__":
    main()
