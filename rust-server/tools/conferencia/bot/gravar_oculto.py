"""Grava as chamadas do `determinize` (o sorteio do oculto, B7 de `docs/pesquisa/bot-no-rust.md`).

Nada é editado na referência. Cada chamada vira um registro com o herói da perspectiva, a semente do
gerador (`random.Random(semente)`), quantas palavras de 32 bits ele já tinha gastado antes (`skip`),
as palavras depois (`after`) e o que o sorteio deixou: a mão, o descarte, as vagas jogadas, a carta
da vez, a segunda carta e o estado de cada carta de **cada outro herói**, mais as listas de
confirmação (`pending_inputs`, `pending_second_cards`, `planning_done`). O Rust, no mesmo estado (a
partida refeita pelos lances) e com o mesmo gerador na mesma posição, tem de sortear o mesmo e deixar
o gerador na mesma posição (`bot/tests/hidden.rs`).

Dois modos (`--modo`):
- `jogos`: partidas já gravadas no B0, jogadas de novo pelo caminho de produção (as 16 da regra de bolso
  e as 9 do bot aleatório, até o fim, com os níveis altos). Em cada decisão de planejamento
  amostrada chama o `determinize` com o herói que decide e com mais um (um que já confirmou carta
  cobre o `perspective_was_pending`); a semente e a posição do gerador são escolhidas aqui. A
  amostra é cheia nas partidas da regra de bolso e rala nas aleatórias (que têm milhares de
  planejamentos), com as decisões raras (segunda carta, "terminei", passe) sempre dentro.
- `busca`: as 5 partidas da busca com a nota de material do B0 (`busca-material.jsonl.gz`), jogadas de
  novo, e cada chamada que a busca de verdade faz (`engine._simulate` -> `determinize`), com a
  semente de 256 bits da decisão e a posição em que o gerador estava. Fora do planejamento a chamada
  só clona (sem sorteio): grava só a posição, antes e depois.

A conferência da partida: os lances (4 primeiros campos) saem iguais aos do `meta.json` já versionado.
O estado verdadeiro não muda (o resumo `trace_games.digest` antes e depois de cada decisão).

Uso (da raiz deste repo; `regravar_bot.sh` roda os gravadores):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  CUDA_VISIBLE_DEVICES="" PYTHONHASHSEED=0 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=$REF/src \\
      taskset -c 4-7,12-15 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/gravar_oculto.py \\
      --out <pasta temporária> --modo jogos|busca [--jogos nome,nome]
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
# Nas partidas aleatórias (milhares de planejamentos) entra um planejamento em cada `PASSO`.
PASSO = 6


class SementeRandom(comum.CountingRandom):
    """`CountingRandom` que guarda a semente: a busca recria o gerador a cada decisão."""

    def __init__(self, seed=None):
        self.semente = seed
        super().__init__(seed)


# O caminho que cada `_determinize_hero` tomou para achar as hipóteses de upgrade, por herói: `E` (itens
# exatos), `A` (itens com sobra de efeito), `F` (só as cartas reveladas), `N` (herói fora do padrão:
# nenhum condicionamento) e quantas hipóteses saíram (`None`: o herói não segue o upgrade comum).
TRILHA = []
# Quantas das tentativas de achar hipóteses (itens exatos, depois itens com sobra) o gravador finge que
# falharam: 0 no jogo normal, 1 e 2 nas chamadas que forçam os caminhos de reserva do Python.
FORCAR = [0]


def instrumentar_hipoteses() -> None:
    """Embrulha, neste processo, o `enumerate_static_loadout_hypotheses` que o `determinize` chama."""
    import importlib

    dz = importlib.import_module("automata.runtime.determinize")  # o pacote reexporta a função com o mesmo nome

    original = dz.enumerate_static_loadout_hypotheses

    def enumerar(hero, level, **kw):
        if FORCAR[0] and kw.get("public_items") is not None and (
                FORCAR[0] >= 2 or not kw.get("allow_extra_public_items")):
            out = ()  # a tentativa "não achou nada": o `determinize` segue para a de reserva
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
    """O `dir` (a pasta `train/<dir>` com o `meta.json`) que a partida tem no arquivo do B0 de onde veio:
    `tests/bot_fixtures.rs` exige que toda partida gravada aponte para a sua pasta."""
    with gzip.open(FIXTURES / arquivo, "rt") as f:
        for linha in f:
            jogo = json.loads(linha)
            if jogo.get("name") == nome:
                return jogo["dir"]
    raise KeyError(f"{nome} não está em {arquivo}")


def hexa(semente) -> str:
    """A semente (inteiro de qualquer tamanho) como texto hexadecimal."""
    return format(int(semente), "x")


def estado_do_oculto(state) -> dict:
    """O que o `determinize` pode mexer, de cada herói e do planejamento, em JSON."""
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
    """O dump sem o herói da perspectiva (o Rust confere à parte que ele não mudou)."""
    return {**dump, "heroes": {h: v for h, v in dump["heroes"].items() if h != perspectiva}}


def chamar(determinize, state, perspectiva, rng, n, extra=None) -> dict:
    """Uma chamada: devolve o registro. O estado verdadeiro é só lido."""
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
        raise RuntimeError(f"{n}: o contador de sorteios não explica o estado do gerador")
    return rec


def interessante(state) -> bool:
    """Decisões raras que a amostra rala não pode perder: segunda carta, "terminei", passe."""
    return bool(state.pending_second_cards) or bool(state.planning_done) or any(
        v is None for v in state.pending_inputs.values())


class Observador:
    """O `decision_observer` que o harness chama antes de aplicar cada decisão (estado ainda é o da
    decisão): conta as decisões, guarda o fio dos lances e, no planejamento, faz as chamadas."""

    def __init__(self, heroes, semente, passo, registros, determinize):
        self.heroes, self.semente, self.passo = heroes, semente, passo
        self.registros, self.determinize = registros, determinize
        self.n = 0
        self.moves = []  # os 4 primeiros campos de cada lance do `meta.json`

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
            for _ in range((self.n + 3 * k) % 9):  # o gerador não começa na posição 0
                rng.getrandbits(32)
            self.registros.append(chamar(self.determinize, state, p, rng, self.n))
        self.variantes(state, quem)
        if comum.crc(digest(state)) != antes:
            raise RuntimeError(f"decisão {self.n}: o determinize mexeu no estado verdadeiro")

    def variantes(self, state, quem):
        """Duas famílias de chamadas que o jogo de verdade quase não produz, para o Rust conferir:
        (1) os caminhos de reserva das hipóteses (`force`: 1 = itens com sobra, 2 = só as reveladas),
        numa em cada quatro decisões; (2) um herói de duas cartas que já confirmou a primeira e
        avisou "terminei" enquanto outro ainda planeja (`prep`: o herói que terminou), numa cópia do
        estado em que o motor aplicou `finish_planning`."""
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
    """Os lances da partida jogada de novo são os do `meta.json` já versionado (4 primeiros campos)."""
    meta = json.loads((FIXTURES / "train" / pasta / "meta.json").read_text())
    novos = [m[:4] for m in moves]
    antigos = [m[:4] for m in meta["moves"]]
    if novos != antigos:
        primeiro = next((i for i, (a, b) in enumerate(zip(novos, antigos)) if a != b), min(len(novos), len(antigos)))
        raise RuntimeError(f"{nome}: os lances diferem do versionado a partir do {primeiro}")


def jogar_heuristica(jogo, determinize) -> dict:
    """Uma partida da regra de bolso (`rb.JOGOS`), todas as decisões de planejamento amostradas."""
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
    print(f"{nome}: {obs.n} decisões, {len(registros)} chamadas, {time.perf_counter() - inicio:.0f} s", flush=True)
    return {"type": "game", "name": nome, "source": "regra-de-bolso.jsonl.gz", "dir": pasta_da_fonte("regra-de-bolso.jsonl.gz", nome),
            "calls": registros}


def jogar_aleatorio(jogo, determinize) -> dict:
    """Uma partida do bot aleatório (`al.JOGOS`), até o fim, com a amostra rala."""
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
    print(f"{nome}: {obs.n} decisões, {len(registros)} chamadas, {time.perf_counter() - inicio:.0f} s", flush=True)
    return {"type": "game", "name": nome, "source": "aleatorio.jsonl.gz", "dir": pasta_da_fonte("aleatorio.jsonl.gz", nome),
            "calls": registros}


def jogar_busca(jogo, saida: Path) -> dict:
    """Uma partida da busca com a nota de material (`gb.JOGOS`), cada chamada da busca gravada."""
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
            raise RuntimeError(f"{nome}: o contador não explica o gerador da busca")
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
    shutil.rmtree(pasta)  # a pasta que esta partida criou (os `.npz` e o `meta.json`)
    planejamento = sum(1 for r in registros if r["phase"] == "PLANNING")
    print(f"{nome}: {contagem[0]} decisões, {len(registros)} chamadas ({planejamento} no planejamento), "
          f"{segundos:.0f} s", flush=True)
    return {"type": "game", "name": nome, "source": "busca-material.jsonl.gz", "dir": pasta_da_fonte("busca-material.jsonl.gz", nome),
            "calls": registros}


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True, help="pasta temporária")
    ap.add_argument("--modo", choices=("jogos", "busca"), required=True)
    ap.add_argument("--jogos", help="nomes separados por vírgula (padrão: todos do modo)")
    ap.add_argument("--arquivo", help="nome do arquivo de saída (padrão: oculto-<modo>.jsonl.gz)")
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
