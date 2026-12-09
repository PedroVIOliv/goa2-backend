"""Records whole rule-of-thumb games (the `--heuristic` generator) for the bot check (B0).

The path is the production one: `automata.scripts.gen1_selfplay_npz._play` with `--heuristic`, which calls
`generate_heuristic_npz_game` (a `HeuristicAgent(seed=seed*16+index, live_hints=True,
try_upgrades=True)` per hero, the harness's `run_game`, the `NpzGameRecorder` recording the rows).
Nothing is edited in the reference: the `HeuristicAgent`'s methods are swapped in this process
(`comum.instrumentar_regra_de_bolso`).

Per decision it records: the request as the engine hands it over (the request's `to_dict()`, in `req`, and the
answer values of each option in the **raw order**, in `opts`; in planning, the hand), the score of each option
where the rule of thumb computes a score (`scores`, in the order of `opts`/`hand`, float64 bits in hex;
`null` where there was no score), the answer (`answer`), the 32-bit words that the agent's draw
generator spent (`words = [before, after]`, per hero; see `agents` at the start of the game) and the CRC of the
state summary (`trace_games.digest`) before the decision. In planning, `scores_exatas`: the live
server agent's scores (`exact_cards=True`, B3a) and, in Ursafar's and Snorri's decisions, `sondas`
(`_enraged` and `_rune_active`). In `internos`: the answers of `_text_open`
(card open or closed) and `_rehearse_defense` (defense rehearsal) that the decision asked for. In the upgrades,
`upgrade_scores` brings the rehearsal's scores.

At the start of each game the rule of thumb's three per-effect caches (`_TARGET_RULE_EFFECTS`,
`_COPY_EFFECTS`, `_PLAIN_TEXT_EFFECTS`) are emptied (`--sem-limpar` does not empty them, to measure whether
any result changes with or without the cleanup).

The games are cut by `max_rounds` (the production generator discards the cut game; here the
`NpzGameRecorder` is swapped for a subclass that publishes it with `winner: null` and `partial: true`),
so the material fits in git.

Usage (from the root of this repo; `regravar_bot.sh` runs all the recorders):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  CUDA_VISIBLE_DEVICES="" PYTHONHASHSEED=0 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=$REF/src \\
      taskset -c 4-7,12-15 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/gravar_regra_de_bolso.py \\
      --out <temporary folder> [--jogos name,name] [--sem-limpar]
"""

import argparse
import gzip
import json
import os
import shutil
import sys
import time
from pathlib import Path

import comum

comum.exigir_ambiente()

SEMENTE_BASE = 990000  # below 1,000,000: the training range, as in production

# (name, seed, red, blue, map, carries the .npz?). All LONG; cut at 3 rounds, except the `-completa` ones. The generator
# in production only plays `forgotten_island`; the other map only enters in the rule of thumb (the live server's
# bot plays all of them). The `.npz` weighs ~3.3 KB per row and the material goes to git (15 MB cap), so
# only some games carry the `.npz` (those that, together, bring more heroes, both maps and the three table sizes); the `meta.json` (the moves) always goes.
FI, MAGMA = "forgotten_island", "magma_and_ice"
JOGOS = [
    ("h-1v1-arien-brogan", SEMENTE_BASE + 1, ["Arien"], ["Brogan"], FI, True),
    ("h-1v1-razzle-nebkher", SEMENTE_BASE + 2, ["Razzle"], ["NebKher"], FI, False),
    ("h-1v1-gydion-tali", SEMENTE_BASE + 3, ["Gydion"], ["Tali"], FI, False),
    ("h-2v2-min-emmitt-dodger-mortimer", SEMENTE_BASE + 4, ["Min", "Emmitt"], ["Dodger", "Mortimer"], FI, True),
    ("h-2v2-snorri-hanu-wuk-xargatha", SEMENTE_BASE + 5, ["Snorri", "Hanu"], ["Wuk", "Xargatha"], FI, True),
    ("h-2v2-cutter-swift-silverarrow-ignatia", SEMENTE_BASE + 6, ["Cutter", "Swift"], ["Silverarrow", "Ignatia"], FI, False),
    ("h-2v2-magma-wasp-sabina-garrus-whisper", SEMENTE_BASE + 7, ["Wasp", "Sabina"], ["Garrus", "Whisper"], MAGMA, True),
    ("h-3v3-razzle-min-gydion-nebkher-tali-emmitt", SEMENTE_BASE + 8, ["Razzle", "Min", "Gydion"], ["NebKher", "Tali", "Emmitt"], FI, True),
    ("h-3v3-dodger-mortimer-ursafar-trinkets-misa-bain", SEMENTE_BASE + 9, ["Dodger", "Mortimer", "Ursafar"], ["Trinkets", "Misa", "Bain"], FI, True),
    ("h-3v3-mrak-widget-brynn-rowenna-takahide-tigerclaw", SEMENTE_BASE + 10, ["Mrak", "Widget", "Brynn"], ["Rowenna", "Takahide", "Tigerclaw"], FI, False),
    # Two games to the end (production's cap, 40 rounds): they bring the winner, the end of the game and the
    # value rows with a target. The 1v1 carries the `.npz` (B6's recording checks the `winner`).
    ("h-1v1-arien-brogan-completa", SEMENTE_BASE + 11, ["Arien"], ["Brogan"], FI, True),
    ("h-2v2-min-emmitt-dodger-mortimer-completa", SEMENTE_BASE + 12, ["Min", "Emmitt"], ["Dodger", "Mortimer"], FI, False),
    # Two 1v1 games to the end in which a hero reaches level 8 and their supreme card offers an optional
    # passive: they bring the `CONFIRM_PASSIVE` request, which none of the others has (the passive only opens at level 8, and
    # the 3-round ones do not get there). The seeds came out of a sweep of Rust games with the rule of
    # thumb (1v1, optional-passive heroes); Python plays each one its own way and the `free` test checks.
    ("h-1v1-silverarrow-arien-completa", SEMENTE_BASE + 1019, ["Silverarrow"], ["Arien"], FI, False),
    ("h-1v1-swift-silverarrow-completa", SEMENTE_BASE + 1026, ["Swift"], ["Silverarrow"], FI, False),
    # Two 1v1 cut at 3 rounds that bring two `choose_input` paths the other 14 do not have:
    # the choice of tokens to clear (`MultiSelect` of `clear_targets`, Mortimer and Swift) and the token that
    # leaves nothing to the rest of the text (`_pick_closes_the_text`, Rowenna and NebKher). Same sweep.
    ("h-1v1-mortimer-swift", SEMENTE_BASE + 3199, ["Mortimer"], ["Swift"], FI, False),
    ("h-1v1-rowenna-nebkher", SEMENTE_BASE + 3211, ["Rowenna"], ["NebKher"], FI, False),
]
RODADAS = 3
RODADAS_COMPLETA = 40  # production's `--max-rounds`
TIPO = "LONG"


def job_de(jogo, saida: Path):
    """The job that `gen1_selfplay_npz._play` receives for this game (`--heuristic`)."""
    from automata.training.native_generation import NativeGenerationGame

    nome, semente, vermelho, azul, mapa, _ = jogo
    rodadas = RODADAS_COMPLETA if nome.endswith("-completa") else RODADAS
    game = NativeGenerationGame(
        world_seed=semente,
        seed_purpose="training",
        map_id=mapa,
        game_type=TIPO,
        red_composition=tuple(vermelho),
        blue_composition=tuple(azul),
    )
    tamanho = len(vermelho)
    pasta = saida / "train" / f"{semente:07d}-{tamanho}v{tamanho}"
    return (game, comum.config_de_producao("bot-b0", rodadas), pasta, None, None, True)


def gravar_jogo(jogo, saida: Path, limpar: bool) -> dict:
    from automata.scripts.gen1_selfplay_npz import _play
    from automata.training import native_generation as ng
    from trace_games import digest

    nome, semente, vermelho, azul, mapa, _ = jogo
    rodadas, tipo = (RODADAS_COMPLETA if nome.endswith("-completa") else RODADAS), TIPO
    if limpar:
        comum.limpar_caches_da_regra_de_bolso()
    comum.G.agentes.clear()
    comum.G.pendentes.clear()

    decisoes = []
    original = ng._HeuristicChoiceRecorder.record_decision

    def gravar(self, state, decision):
        rec = comum.tomar_pendente()
        if rec is None:
            raise RuntimeError(f"{nome}: decision with no rule-of-thumb record")
        rec.pop("agent")
        rec["n"] = len(decisoes)
        rec["round"], rec["turn"] = state.round, state.turn
        rec["who"] = str(decision.hero_id)
        rec["crc"] = comum.crc(digest(state))
        if rec["tipo"] == "planning":
            plano = decision.planning
            esperado = [plano.kind.value, plano.card.id if plano.card else None]
        else:
            esperado = decision.selection
        if rec["answer"] != esperado:
            raise RuntimeError(f"{nome}: decision {rec['n']}: the record says {rec['answer']!r}, the harness applied {esperado!r}")
        decisoes.append(rec)
        return original(self, state, decision)

    ng._HeuristicChoiceRecorder.record_decision = gravar
    try:
        job = job_de(jogo, saida)
        pasta = job[2]
        inicio = time.perf_counter()
        linha = _play(job)
        segundos = time.perf_counter() - inicio
    finally:
        ng._HeuristicChoiceRecorder.record_decision = original

    heroes = [h for h in comum.G.agentes]
    ruins = comum.conferir_agentes()
    if ruins:
        raise RuntimeError(f"{nome}: the draw counter does not explain the generator's state: seeds {ruins}")
    meta = json.loads((pasta / "meta.json").read_text())
    agentes = [{"seed": seed, "words": ag._rng.words} for ag, seed in heroes]
    print(f"{nome}: {len(decisoes)} decisions, {segundos:.1f} s; {linha}", flush=True)
    return {
        "type": "game",
        "name": nome,
        "world_seed": semente,
        "map": mapa,
        "game_type": tipo,
        "red": vermelho,
        "blue": azul,
        "max_rounds": rodadas,
        "agents": agentes,  # in the order of the heroes (red, then blue): seed and words at the end
        "rounds": meta["rounds"],
        "winner": meta["winner"],
        "decisions": decisoes,
        "dir": pasta.name,  # the time goes in the benchmark (`regua.py`), not here: it is not reproducible
    }


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True, help="temporary folder (creates train/ inside)")
    ap.add_argument("--jogos", help="comma-separated names (default: all)")
    ap.add_argument("--sem-limpar", action="store_true", help="does not empty the caches between games")
    ap.add_argument("--arquivo", default="regra-de-bolso.jsonl.gz")
    args = ap.parse_args()

    ref = comum.referencia()
    comum.instrumentar_regra_de_bolso(registrar_exatas=True)
    comum.publicar_partida_cortada()
    escolhidos = set(args.jogos.split(",")) if args.jogos else None
    jogos = [j for j in JOGOS if escolhidos is None or j[0] in escolhidos]
    args.out.mkdir(parents=True, exist_ok=True)
    cabecalho = {"type": "header", "tool": "gravar_regra_de_bolso.py", "ref": ref,
                 "limpa_caches": not args.sem_limpar,
                 "agent": {"live_hints": True, "try_upgrades": True, "seed": "semente*16+indice"}}
    with gzip.GzipFile(args.out / args.arquivo, "wb", compresslevel=9, mtime=0) as f:
        f.write((json.dumps(cabecalho, separators=(",", ":")) + "\n").encode())
        for jogo in jogos:
            registro = gravar_jogo(jogo, args.out, not args.sem_limpar)
            f.write((json.dumps(registro, separators=(",", ":")) + "\n").encode())
    for jogo in jogos:
        pasta = args.out / "train" / f"{jogo[1]:07d}-{len(jogo[2])}v{len(jogo[2])}"
        if jogo[5]:
            comum.regravar_npz(pasta)
        else:  # only the meta.json stays (the moves); the `.npz` files weigh
            for npz in pasta.glob("*.npz"):
                npz.unlink()


if __name__ == "__main__":
    main()
