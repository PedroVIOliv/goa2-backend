"""Records the `determinize` calls (the hidden-card draw, B7 of `docs/pesquisa/bot-no-rust.md`).

Nothing is edited in the reference. Each call becomes a record with the perspective hero, the generator's
seed (`random.Random(seed)`), how many 32-bit words it had already spent before (`skip`),
the words after (`after`) and what the draw left: the hand, the discard pile, the played slots, the turn
card, the second card and the state of each card of **every other hero**, plus the confirmation
lists (`pending_inputs`, `pending_second_cards`, `planning_done`). Rust, in the same state (the
game redone by the moves) and with the same generator at the same position, has to draw the same and leave
the generator at the same position (`bot/tests/hidden.rs`).

Two modes (`--modo`):
- `jogos`: games already recorded in B0, played again through the production path (the 16 rule-of-thumb ones
  and the 9 of the random bot, to the end, with the high levels). At each sampled planning
  decision it calls `determinize` with the deciding hero and with one more (one who has already confirmed a card
  covers `perspective_was_pending`); the seed and the generator's position are chosen here. The
  sample is full in the rule-of-thumb games and sparse in the random ones (which have thousands of
  plannings), with the rare decisions (second card, "terminei" ("I'm done"), pass) always in.
- `busca`: the 5 search games with B0's material score (`busca-material.jsonl.gz`), played
  again, and each call that the real search makes (`engine._simulate` -> `determinize`), with the
  decision's 256-bit seed and the position the generator was at. Outside planning the call
  only clones (no draw): it records only the position, before and after.

The game check: the moves (first 4 fields) come out equal to the already versioned `meta.json`'s.
The true state does not change (the `trace_games.digest` summary before and after each decision).

Usage (from the root of this repo; `regravar_bot.sh` runs the recorders):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  CUDA_VISIBLE_DEVICES="" PYTHONHASHSEED=0 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=$REF/src \\
      taskset -c 4-7,12-15 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/gravar_oculto.py \\
      --out <temporary folder> --modo jogos|busca [--jogos name,name]
"""

import argparse
import gzip
import json
import random
import shutil
import sys
import time
import types
from pathlib import Path

import comum

comum.exigir_ambiente()

import gravar_aleatorio as al
import gravar_busca as gb
import gravar_regra_de_bolso as rb

REPO = Path(__file__).resolve().parents[3]
FIXTURES = REPO / "tests" / "fixtures" / "bot"
# In the random games (thousands of plannings) one planning in each `PASSO` enters.
PASSO = 6


class SementeRandom(comum.CountingRandom):
    """`CountingRandom` that keeps the seed: the search recreates the generator at each decision."""

    def __init__(self, seed=None):
        self.semente = seed
        super().__init__(seed)


# The path that each `_determinize_hero` took to find the upgrade hypotheses, per hero: `E` (exact
# items), `A` (items with an effect's spare), `F` (only the revealed cards), `N` (non-standard hero:
# no conditioning) and how many hypotheses came out (`None`: the hero does not follow the ordinary upgrade).
TRILHA = []
# How many of the attempts to find hypotheses (exact items, then items with spare) the recorder pretends
# failed: 0 in the normal game, 1 and 2 in the calls that force Python's fallback paths.
FORCAR = [0]


def instrumentar_hipoteses() -> None:
    """Wraps, in this process, the `enumerate_static_loadout_hypotheses` that `determinize` calls."""
    import importlib

    dz = importlib.import_module("automata.runtime.determinize")  # the package re-exports the function with the same name

    original = dz.enumerate_static_loadout_hypotheses

    def enumerar(hero, level, **kw):
        if FORCAR[0] and kw.get("public_items") is not None and (
                FORCAR[0] >= 2 or not kw.get("allow_extra_public_items")):
            out = ()  # the "found nothing" attempt: `determinize` goes on to the fallback one
        else:
            out = original(hero, level, **kw)
        if kw.get("public_items") is not None:
            tipo = "A" if kw.get("allow_extra_public_items") else "E"
        else:
            tipo = "F" if "revealed_card_ids" in kw else "N"
        TRILHA.append([str(hero.id), tipo, None if out is None else len(out)])
        return out

    dz.enumerate_static_loadout_hypotheses = enumerar


def pasta_da_fonte(arquivo: str, nome: str) -> str:
    """The `dir` (the `train/<dir>` folder with the `meta.json`) that the game has in the B0 file it came from:
    `tests/bot_fixtures.rs` requires every recorded game to point to its folder."""
    with gzip.open(FIXTURES / arquivo, "rt") as f:
        for linha in f:
            jogo = json.loads(linha)
            if jogo.get("name") == nome:
                return jogo["dir"]
    raise KeyError(f"{nome} is not in {arquivo}")


def hexa(semente) -> str:
    """The seed (an integer of any size) as hexadecimal text."""
    return format(int(semente), "x")


def estado_do_oculto(state) -> dict:
    """What `determinize` may touch, of each hero and of the planning, as JSON."""
    heroes = {}
    for team in state.teams.values():
        for h in team.heroes:
            heroes[str(h.id)] = {
                "hand": [c.id for c in h.hand],
                "discard": [c.id for c in h.discard_pile],
                "played": [None if c is None else c.id for c in h.played_cards],
                "current": h.current_turn_card.id if h.current_turn_card else None,
                "extra": h.extra_turn_card.id if h.extra_turn_card else None,
                "cards": [[c.state.value, bool(c.is_facedown), bool(c.played_this_round)] for c in h.deck],
            }
    return {
        "pending": [[str(k), v.id if v is not None else None] for k, v in state.pending_inputs.items()],
        "second": {str(k): v.id for k, v in sorted(state.pending_second_cards.items())},
        "done": sorted(str(h) for h in state.planning_done),
        "heroes": heroes,
    }


def so_outros(dump: dict, perspectiva: str) -> dict:
    """The dump without the perspective hero (Rust checks separately that it did not change)."""
    return {**dump, "heroes": {h: v for h, v in dump["heroes"].items() if h != perspectiva}}


def chamar(determinize, state, perspectiva, rng, n, extra=None) -> dict:
    """One call: returns the record. The true state is only read."""
    skip = rng.words
    TRILHA.clear()
    out = determinize(state, perspectiva, rng)
    rec = {
        "n": n, "p": perspectiva, "seed": hexa(rng.semente), "skip": skip, "after": rng.words,
        "phase": state.phase.value,
    }
    if state.phase.value == "PLANNING":
        rec["res"] = so_outros(estado_do_oculto(out), perspectiva)
        rec["was_pending"] = perspectiva in state.pending_inputs
        rec["hyp"] = TRILHA[:]
    if extra:
        rec.update(extra)
    if not rng.posicao_confere(rng.semente):
        raise RuntimeError(f"{n}: the draw counter does not explain the generator's state")
    return rec


def interessante(state) -> bool:
    """Rare decisions that the sparse sample must not lose: second card, "terminei" ("I'm done"), pass."""
    return bool(state.pending_second_cards) or bool(state.planning_done) or any(
        v is None for v in state.pending_inputs.values())


class Observador:
    """The `decision_observer` that the harness calls before applying each decision (the state is still that of the
    decision): counts the decisions, keeps the thread of the moves and, in planning, makes the calls."""

    def __init__(self, heroes, semente, passo, registros, determinize):
        self.heroes, self.semente, self.passo = heroes, semente, passo
        self.registros, self.determinize = registros, determinize
        self.n = 0
        self.moves = []  # the first 4 fields of each move of the `meta.json`

    def record_decision(self, state, decision):
        if decision.kind.name == "PLANNING" and (
                self.passo == 1 or self.n % self.passo == 0 or interessante(state)):
            self.amostrar(state, decision)
        self.n += 1
        hero = str(decision.hero_id)
        if decision.kind.name == "PLANNING":
            plano = decision.planning
            carta = plano.card.id if plano.kind.value == "COMMIT" and plano.card else None
            self.moves.append(["PLANNING", hero, plano.kind.value, carta])
        else:
            self.moves.append(["INPUT", hero, decision.request.request_type.value, decision.selection])

    def amostrar(self, state, decision):
        from trace_games import digest

        quem = str(decision.hero_id)
        outros = [h for h in self.heroes if h != quem]
        perspectivas = [quem] + ([outros[self.n % len(outros)]] if outros else [])
        antes = comum.crc(digest(state))
        for k, p in enumerate(perspectivas):
            seed = self.semente * 1_000_000 + self.n * 8 + k
            rng = SementeRandom(seed)
            for _ in range((self.n + 3 * k) % 9):  # the generator does not start at position 0
                rng.getrandbits(32)
            self.registros.append(chamar(self.determinize, state, p, rng, self.n))
        self.variantes(state, quem)
        if comum.crc(digest(state)) != antes:
            raise RuntimeError(f"decision {self.n}: determinize touched the true state")

    def variantes(self, state, quem):
        """Two families of calls that the real game almost never produces, for Rust to check:
        (1) the hypotheses' fallback paths (`force`: 1 = items with spare, 2 = only the revealed ones),
        in one in every four decisions; (2) a two-card hero who has already confirmed the first and
        announced "terminei" ("I'm done") while another is still planning (`prep`: the hero who finished), on a copy of the
        state in which the engine applied `finish_planning`."""
        from automata.runtime.clone import clone_state
        from goa2.domain.models import GamePhase
        from goa2.engine.phases import finish_planning, hero_can_play_two_cards

        if self.n % 4 == 0:
            for force in (1, 2):
                rng = SementeRandom(self.semente * 1_000_000 + self.n * 8 + 2 + force)
                FORCAR[0] = force
                try:
                    self.registros.append(chamar(self.determinize, state, quem, rng, self.n, {"force": force}))
                finally:
                    FORCAR[0] = 0
        for h in self.heroes:
            if h == quem or state.pending_inputs.get(h) is None or h in state.planning_done:
                continue
            if not hero_can_play_two_cards(state.get_hero(h)):
                continue
            copia = clone_state(state)
            finish_planning(copia, h)
            if copia.phase != GamePhase.PLANNING:
                continue
            rng = SementeRandom(self.semente * 1_000_000 + self.n * 8 + 5)
            self.registros.append(chamar(self.determinize, copia, quem, rng, self.n, {"prep": h}))

    def record_outcome(self, **kw):
        pass


def conferir_lances(nome, moves, pasta) -> None:
    """The moves of the replayed game are those of the already versioned `meta.json` (first 4 fields)."""
    meta = json.loads((FIXTURES / "train" / pasta / "meta.json").read_text())
    novos = [m[:4] for m in moves]
    antigos = [m[:4] for m in meta["moves"]]
    if novos != antigos:
        primeiro = next((i for i, (a, b) in enumerate(zip(novos, antigos)) if a != b), min(len(novos), len(antigos)))
        raise RuntimeError(f"{nome}: the moves differ from the versioned ones from move {primeiro}")


def jogar_heuristica(jogo, determinize) -> dict:
    """A rule-of-thumb game (`rb.JOGOS`), all the planning decisions sampled."""
    from automata.agents.heuristic_agent import HeuristicAgent
    from automata.harness.game_runner import run_game
    from automata.training import native_generation as ng

    nome, semente, vermelho, azul, mapa, _ = jogo
    rodadas = rb.RODADAS_COMPLETA if nome.endswith("-completa") else rb.RODADAS
    comum.limpar_caches_da_regra_de_bolso()
    heroes = [*ng._hero_ids(tuple(vermelho)), *ng._hero_ids(tuple(azul))]
    agentes = {h: HeuristicAgent(seed=semente * 16 + i, live_hints=True, try_upgrades=True)
               for i, h in enumerate(heroes)}
    caminho = Path(ng.__file__).resolve().parents[2] / "goa2" / "data" / "maps" / f"{mapa}.json"
    registros = []
    obs = Observador(heroes, semente, 1, registros, determinize)
    inicio = time.perf_counter()
    run_game(list(vermelho), list(azul), agentes, map_path=str(caminho), game_type=rb.TIPO,
             seed=semente, max_rounds=rodadas, decision_observer=obs)
    pasta = f"{semente:07d}-{len(vermelho)}v{len(vermelho)}"
    conferir_lances(nome, obs.moves, pasta)
    print(f"{nome}: {obs.n} decisions, {len(registros)} calls, {time.perf_counter() - inicio:.0f} s", flush=True)
    return {"type": "game", "name": nome, "source": "regra-de-bolso.jsonl.gz", "dir": pasta_da_fonte("regra-de-bolso.jsonl.gz", nome),
            "calls": registros}


def jogar_aleatorio(jogo, determinize) -> dict:
    """A random-bot game (`al.JOGOS`), to the end, with the sparse sample."""
    from automata.agents.random_agent import RandomAgent
    from automata.harness.game_runner import run_game
    from automata.training import native_generation as ng

    nome, semente, vermelho, azul, mapa, tipo = jogo
    heroes = [*ng._hero_ids(tuple(vermelho)), *ng._hero_ids(tuple(azul))]
    agentes = {h: RandomAgent(semente * 16 + i) for i, h in enumerate(heroes)}
    caminho = Path(ng.__file__).resolve().parents[2] / "goa2" / "data" / "maps" / f"{mapa}.json"
    registros = []
    obs = Observador(heroes, semente, PASSO, registros, determinize)
    inicio = time.perf_counter()
    run_game(list(vermelho), list(azul), agentes, map_path=str(caminho), game_type=tipo,
             seed=semente, max_rounds=al.RODADAS, decision_observer=obs)
    pasta = f"{semente:07d}-{len(vermelho)}v{len(vermelho)}-aleatorio"
    conferir_lances(nome, obs.moves, pasta)
    print(f"{nome}: {obs.n} decisions, {len(registros)} calls, {time.perf_counter() - inicio:.0f} s", flush=True)
    return {"type": "game", "name": nome, "source": "aleatorio.jsonl.gz", "dir": pasta_da_fonte("aleatorio.jsonl.gz", nome),
            "calls": registros}


def jogar_busca(jogo, saida: Path) -> dict:
    """A search game with the material score (`gb.JOGOS`), each search call recorded."""
    from automata.scripts.gen1_selfplay_npz import _play
    from automata.search.ismcts import engine
    from automata.training import native_generation as ng

    nome, semente, vermelho, azul, n_sims, rodadas, modo, _ = jogo
    comum.limpar_caches_da_regra_de_bolso()
    registros, contagem = [], [0]
    original_det = engine.determinize
    original_rec = ng._HeuristicChoiceRecorder.record_decision
    moves_vistos = []

    def determinize(root_state, owner, rng):
        skip = rng.words
        TRILHA.clear()
        out = original_det(root_state, owner, rng)
        rec = {
            "n": contagem[0], "p": str(owner), "seed": hexa(rng.semente), "skip": skip,
            "after": rng.words, "phase": root_state.phase.value,
            "was_pending": str(owner) in root_state.pending_inputs,
        }
        if root_state.phase.value == "PLANNING":
            rec["res"] = so_outros(estado_do_oculto(out), str(owner))
            rec["hyp"] = TRILHA[:]
        if not rng.posicao_confere(rng.semente):
            raise RuntimeError(f"{nome}: the counter does not explain the search generator")
        registros.append(rec)
        return out

    def gravar(self, state, decision):
        contagem[0] += 1
        return original_rec(self, state, decision)

    engine.determinize = determinize
    engine.random = types.SimpleNamespace(Random=SementeRandom)
    ng._HeuristicChoiceRecorder.record_decision = gravar
    try:
        job = gb.job_de(jogo, saida)
        inicio = time.perf_counter()
        _play(job)
        segundos = time.perf_counter() - inicio
    finally:
        engine.determinize = original_det
        ng._HeuristicChoiceRecorder.record_decision = original_rec
    pasta = job[2]
    meta = json.loads((pasta / "meta.json").read_text())
    conferir_lances(nome, meta["moves"], pasta.name)
    shutil.rmtree(pasta)  # the folder this game created (the `.npz` files and the `meta.json`)
    planejamento = sum(1 for r in registros if r["phase"] == "PLANNING")
    print(f"{nome}: {contagem[0]} decisions, {len(registros)} calls ({planejamento} in planning), "
          f"{segundos:.0f} s", flush=True)
    return {"type": "game", "name": nome, "source": "busca-material.jsonl.gz", "dir": pasta_da_fonte("busca-material.jsonl.gz", nome),
            "calls": registros}


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True, help="temporary folder")
    ap.add_argument("--modo", choices=("jogos", "busca"), required=True)
    ap.add_argument("--jogos", help="comma-separated names (default: all of the mode)")
    ap.add_argument("--arquivo", help="output file name (default: oculto-<mode>.jsonl.gz)")
    args = ap.parse_args()

    ref = comum.referencia()
    instrumentar_hipoteses()
    from automata.runtime.determinize import determinize
    from automata.training import native_generation as ng

    escolhidos = set(args.jogos.split(",")) if args.jogos else None
    args.out.mkdir(parents=True, exist_ok=True)
    arquivo = args.arquivo or f"oculto-{args.modo}.jsonl.gz"
    cabecalho = {"type": "header", "tool": "gravar_oculto.py", "mode": args.modo, "ref": ref,
                 "passo_aleatorio": PASSO}
    with gzip.GzipFile(args.out / arquivo, "wb", compresslevel=9, mtime=0) as f:
        f.write((json.dumps(cabecalho, separators=(",", ":")) + "\n").encode())

        def gravar(registro):
            f.write((json.dumps(registro, separators=(",", ":")) + "\n").encode())

        if args.modo == "jogos":
            for jogo in rb.JOGOS:
                if escolhidos is None or jogo[0] in escolhidos:
                    gravar(jogar_heuristica(jogo, determinize))
            for jogo in al.JOGOS:
                if escolhidos is None or jogo[0] in escolhidos:
                    gravar(jogar_aleatorio(jogo, determinize))
        else:
            ng._hybrid_agent = gb.agente_de_material()
            comum.publicar_partida_cortada()
            for jogo in gb.JOGOS:
                if jogo[6] == "material" and (escolhidos is None or jogo[0] in escolhidos):
                    gravar(jogar_busca(jogo, args.out))


if __name__ == "__main__":
    main()
