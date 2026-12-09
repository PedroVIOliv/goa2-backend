"""Records games of the production search (step 2, `--hybrid`) for the bot check (B0).

The path is the production one: `automata.scripts.gen1_selfplay_npz._play` with the configuration that
`--hybrid --iterations N --parent <model>` builds, which calls `generate_npz_game` (an `ISMCTSAgent` per
side: search of N simulations of 2 rounds, rule of thumb playing for everyone, `HybridLeaf` leaf, the
`choose_root_action` lock with z = 3, `skip_settled_roots` with fewer than 16 simulations) and records the
`.npz` and the `meta.json`. Nothing is edited in the reference: everything is swapped in this process
(`comum.instrumentar_regra_de_bolso`, plus the hooks here).

Two modes (`--folha`):
- `rede`: the production leaf (`HybridLeaf`: the rule of thumb plays to the stable boundary and the network
  `runs/gen1/h3-b-model` gives the score). The weights do not go to git.
- `material`: the same construction as `_hybrid_agent`, with the material score
  (`HeuristicLeafEvaluator`, the reference bot's leaf, without a network) in place of the network. It is proof 1 of
  section 3.5 of the design: no network to disturb the last bit.

Per search decision (one per root that went through `ISMCTSStrategy.select`) it records:
- `legal`: the options in the order in which the engine hands them over (the action keys), and `req` (the request as the
  frontend receives it) or the hand (`hand`) in planning;
- `priors`: the rule of thumb's suggestion for each option (float64 bits, `null` if there was none);
- `stats`: per option `[visits, sum, sum of squares]` of the root's child (`null`: no child);
  `root`: the same for the root; `best`: the search's most robust child; `selected`: the move after the
  lock; `skipped`: `singleton` or `settled` when the search did not even simulate;
- `sims`: one per simulation: `w` (the search draw's words before and after), `child` (index of the
  option that took the visit, or `null`), `v` (the value returned to the root), `depth` (nodes below the root),
  `leaves` (the leaves' scores, in the order they were asked for; with the network, `[score, words of the
  leaf's rule-of-thumb draw before, after]`) and `ag` (rule-of-thumb agents that spent a draw
  in the simulation: `[index, before, after]`);
- `ag`: the words of each rule-of-thumb agent before and after the whole decision;
- `crc`: the CRC of the state summary (`trace_games.digest`) when the agent decided (before applying).
The decisions that the search does not decide (the upgrade, `decision_policy`) come out as in the rule-of-thumb
recorder (`tipo: input`, with scores); those without options, as `tipo: forced`.

At the start of the game, `agents` lists the rule-of-thumb agents in the order they are born: per side
(red, blue), the environment/prior/continuation one, the leaf's and the decision's (upgrade), each with
the seed and, at the end of the game, the words spent; `seeds` brings the 256-bit seeds (each side's `SEARCH`,
in decimal), which `random.Random(seed)` consumes at each decision.

Usage (from the root of this repo): see `gravar_regra_de_bolso.py`; here,
  ... gravar_busca.py --out <temporary folder> [--jogos name,name] [--folha rede|material]
"""

import argparse
import dataclasses
import enum
import gzip
import json
import time
import types
from pathlib import Path

import comum

comum.exigir_ambiente()

SEMENTE_BASE = 980000  # in the training range (below 1,000,000), far from the rule of thumb's

FI = "forgotten_island"
# (name, seed, red, blue, simulations, rounds, leaf, carries the .npz?). Production plays 9
# simulations; 16 and 32 let the lock (8 visits per option, z = 3) and the refusal of `skip_settled_roots`
# act. The `.npz` weighs ~3.3 KB per row and the material goes to git (15 MB cap): only a few games
# carry it.
JOGOS = [
    ("b-1v1-arien-brogan-n9", SEMENTE_BASE + 1, ["Arien"], ["Brogan"], 9, 2, "rede", True),
    ("b-1v1-razzle-nebkher-n9", SEMENTE_BASE + 2, ["Razzle"], ["NebKher"], 9, 2, "rede", False),
    ("b-1v1-gydion-tali-n16", SEMENTE_BASE + 3, ["Gydion"], ["Tali"], 16, 1, "rede", False),
    ("b-2v2-min-emmitt-dodger-mortimer-n9", SEMENTE_BASE + 4, ["Min", "Emmitt"], ["Dodger", "Mortimer"], 9, 1, "rede", True),
    ("b-3v3-razzle-min-gydion-nebkher-tali-emmitt-n9", SEMENTE_BASE + 5, ["Razzle", "Min", "Gydion"], ["NebKher", "Tali", "Emmitt"], 9, 1, "rede", False),
    ("m-1v1-arien-brogan-n9", SEMENTE_BASE + 1, ["Arien"], ["Brogan"], 9, 2, "material", False),
    ("m-1v1-razzle-nebkher-n32", SEMENTE_BASE + 2, ["Razzle"], ["NebKher"], 32, 1, "material", False),
    ("m-1v1-gydion-tali-n16", SEMENTE_BASE + 3, ["Gydion"], ["Tali"], 16, 1, "material", False),
    ("m-2v2-min-emmitt-dodger-mortimer-n9", SEMENTE_BASE + 4, ["Min", "Emmitt"], ["Dodger", "Mortimer"], 9, 1, "material", False),
    ("m-3v3-razzle-min-gydion-nebkher-tali-emmitt-n9", SEMENTE_BASE + 5, ["Razzle", "Min", "Gydion"], ["NebKher", "Tali", "Emmitt"], 9, 1, "material", False),
]


class Busca:
    """What the search hooks accumulate (one per process)."""

    def __init__(self):
        self.atualizacoes = []  # (node id, value) of each `Node.update` of the simulation in progress
        self.folhas = []  # the leaves' scores of the simulation in progress
        self.simulacoes = []  # the simulations of the search in progress
        self.config = None  # the search configuration (that of the first side that decided)


B = Busca()


def agentes_agora() -> list[int]:
    return [ag._rng.words for ag, _ in comum.G.agentes]


def json_do_config(cfg) -> dict:
    out = {}
    for campo in dataclasses.fields(cfg):
        valor = getattr(cfg, campo.name)
        if campo.name == "seed":
            continue
        if isinstance(valor, enum.Enum):
            valor = valor.name
        elif isinstance(valor, float):
            valor = comum.fx(valor)
        out[campo.name] = valor
    return out


def instrumentar_busca(folha: str) -> None:
    from automata.search import node as nodemod
    from automata.search.heuristic import HeuristicLeafEvaluator
    from automata.search.ismcts import engine
    from automata.search.ismcts.strategy import ISMCTSStrategy
    from automata.search.learned import HybridLeaf
    from goa2.domain.types import HeroID

    # 1. The search draw (`random.Random(cfg.seed)` per decision) starts counting words.
    engine.random = types.SimpleNamespace(Random=comum.CountingRandom)

    # 2. Each simulation: words spent, the option that took the visit and the leaves' scores.
    original_update = nodemod.Node.update

    def update(self, value):
        B.atualizacoes.append((id(self), value))
        original_update(self, value)

    nodemod.Node.update = update
    original_simulate = engine._simulate

    def simulate(*args, **kwargs):
        root, root_legal, rng = args[0], args[3], args[12]
        B.atualizacoes, B.folhas = [], []
        antes, w0 = agentes_agora(), rng.words
        original_simulate(*args, **kwargs)
        if not rng.posicao_confere(args[11].seed):
            raise RuntimeError("the draw counter does not explain the state of the search generator")
        depois = agentes_agora()
        filhos = {id(c): i for i, k in enumerate(root_legal) if (c := root.children.get(k))}
        child = filhos.get(B.atualizacoes[1][0]) if len(B.atualizacoes) > 1 else None
        B.simulacoes.append({
            "w": [w0, rng.words],
            "child": child,
            "v": comum.fx(B.atualizacoes[0][1]) if B.atualizacoes else None,
            "depth": len(B.atualizacoes) - 1,
            "leaves": B.folhas,
            "ag": [[i, a, b] for i, (a, b) in enumerate(zip(antes, depois)) if a != b],
        })

    engine._simulate = simulate

    # 3. The leaves' scores, in the order the search asks for them.
    original_hybrid, original_material = HybridLeaf.evaluate, HeuristicLeafEvaluator.evaluate

    def hybrid_evaluate(self, context, state):
        rng = self._policy._rng
        antes = rng.words
        out = original_hybrid(self, context, state)
        B.folhas.append([comum.fx(out.value), antes, rng.words])
        return out

    def material_evaluate(self, context, state):
        out = original_material(self, context, state)
        B.folhas.append(comum.fx(out.value))
        return out

    HybridLeaf.evaluate = hybrid_evaluate
    HeuristicLeafEvaluator.evaluate = material_evaluate

    # 4. The whole decision: the root, the statistics and the move after the lock.
    original_select = ISMCTSStrategy.select

    def select(self, state, perspective_team, root_target, legal_candidates):
        legal = tuple(legal_candidates)
        B.simulacoes = []
        if B.config is None:
            B.config = json_do_config(self._config)
        antes = agentes_agora()
        comum.G.mudo += 1
        try:
            result = original_select(self, state, perspective_team, root_target, legal)
        finally:
            comum.G.mudo -= 1
        depois = agentes_agora()
        sr = result.search_result
        root = sr.root
        rec = {
            "tipo": "search",
            "kind": root_target.kind,
            "legal": [comum.chave(k) for k in legal],
            "priors": [None if d.prior_probability is None else comum.fx(d.prior_probability)
                       for d in sr.root_action_diagnostics],
            "stats": [None if (c := root.children.get(k)) is None
                      else [c.visits, comum.fx(c.total_value), comum.fx(c.total_squared_value)]
                      for k in legal],
            "root": [root.visits, comum.fx(root.total_value), comum.fx(root.total_squared_value)],
            "best": legal.index(sr.best_key),
            "selected": result.selected_index,
            "requested": sr.requested_iterations,
            "effective": sr.effective_iterations,
            "coverage": sr.root_coverage_target,
            "schedule": sr.schedule_id,
            "leaf_mode": sr.effective_leaf_mode.name if sr.effective_leaf_mode else None,
            "request_type": sr.request_type,
            "role": str(sr.semantic_role),
            "puct": None if sr.effective_root_puct_c is None else comum.fx(sr.effective_root_puct_c),
            "skipped": ("singleton" if len(legal) == 1
                        else "settled" if sr.effective_iterations == 0 else None),
            "sims": B.simulacoes,
            "ag": [[i, a, b] for i, (a, b) in enumerate(zip(antes, depois)) if a != b],
        }
        if root_target.kind == "CARD":
            hero = state.get_hero(HeroID(root_target.hero_id))
            rec["who"] = str(root_target.hero_id)
            rec["hand"] = [c.id for c in hero.hand]
        else:
            rec["who"] = str(root_target.decision_owner_hero_id)
            rec["req"] = comum.fio(root_target.request)
        comum.G.pendentes.append(rec)
        return result

    ISMCTSStrategy.select = select


def agente_de_material():
    """`native_generation._hybrid_agent` with the material score in place of the network (copied from there,
    reference commit; only the leaf line changes). Returns the function."""
    from dataclasses import replace

    from automata.agents.heuristic_agent import HeuristicAgent
    from automata.agents.ismcts_agent import ISMCTSAgent
    from automata.search.config import PROD_EVIDENCE_Z
    from automata.search.continuation import AgentContinuationPolicy
    from automata.search.contracts import LeafMode
    from automata.search.heuristic import HeuristicLeafEvaluator, HeuristicPrior
    from automata.search.ismcts.engine import EVIDENCE_MIN_VISITS
    from automata.search.ismcts.strategy import ISMCTSStrategy
    from automata.training import native_generation as ng

    def hybrid_de_material(search_config, seed, runtime, recorder):
        config = replace(search_config, leaf_mode=LeafMode.BOUNDED_CONTINUATION, cutoff_limit=2)
        policy = HeuristicAgent(seed, live_hints=True)
        prior = HeuristicPrior(policy)
        continuation = AgentContinuationPolicy(policy)
        HeuristicAgent(seed, live_hints=True)  # the hybrid leaf's agent (unused here)
        leaf = HeuristicLeafEvaluator()
        strategy = ISMCTSStrategy(
            environment_policy=policy,
            config=config,
            prior=prior,
            leaf_evaluator=leaf,
            continuation_policy=continuation,
            evidence_z=PROD_EVIDENCE_Z,
            skip_settled_roots=config.iterations < 2 * EVIDENCE_MIN_VISITS,
        )
        return ISMCTSAgent(
            config,
            environment_policy=policy,
            continuation_policy=continuation,
            leaf_evaluator=leaf,
            prior=prior,
            strategy=ng._PlayedRootRecorder(strategy, recorder, played_move=True),
            decision_policy=HeuristicAgent(seed, live_hints=True, try_upgrades=True),
        )

    return hybrid_de_material


def job_de(jogo, saida: Path):
    """The job that `gen1_selfplay_npz._play` receives for this game (`--hybrid --parent`)."""
    from automata.training.native_generation import NativeGenerationGame

    nome, semente, vermelho, azul, n, rodadas, modo, _ = jogo
    game = NativeGenerationGame(
        world_seed=semente,
        seed_purpose="training",
        map_id=FI,
        game_type="LONG",
        red_composition=tuple(vermelho),
        blue_composition=tuple(azul),
    )
    tamanho = len(vermelho)
    pasta = saida / "train" / f"{semente:07d}-{tamanho}v{tamanho}-{modo}-n{n}"
    config = comum.config_de_producao("bot-b0", rodadas, hybrid=True, iterations=n)
    return (game, config, pasta, str(comum.MODELO), None, False)


def gravar_jogo(jogo, saida: Path, folha: str) -> dict:
    from automata.scripts.gen1_selfplay_npz import _play
    from automata.training import native_generation as ng
    from automata.training.native_generation import derive_native_generation_seed
    from automata.search.node import action_key
    from trace_games import digest

    nome, semente, vermelho, azul, n, rodadas, modo, _ = jogo
    comum.limpar_caches_da_regra_de_bolso()
    comum.G.agentes.clear()
    comum.G.pendentes.clear()
    B.config = None

    decisoes = []
    original = ng._HeuristicChoiceRecorder.record_decision

    def gravar(self, state, decision):
        if len(comum.G.pendentes) > 1:
            raise RuntimeError(f"{nome}: {len(comum.G.pendentes)} records for a single decision")
        rec = comum.G.pendentes.pop() if comum.G.pendentes else {"tipo": "forced"}
        rec.pop("agent", None)
        rec["n"] = len(decisoes)
        rec["round"], rec["turn"] = state.round, state.turn
        rec["who"] = str(decision.hero_id)
        rec["crc"] = comum.crc(digest(state))  # the state in which the agent decided (before applying)
        if decision.kind.name == "PLANNING":
            plano = decision.planning
            aplicado = [plano.kind.value, plano.card.id if plano.card else None]
            real = aplicado[1]
        else:
            aplicado = decision.selection
            real = comum.chave(action_key(aplicado))
        if rec["tipo"] == "search":
            escolhida = rec["legal"][rec["selected"]]
            if (real if rec["kind"] == "INPUT" else aplicado[1]) != escolhida:
                raise RuntimeError(f"{nome}: decision {rec['n']}: the search chose {escolhida!r}, the harness applied {aplicado!r}")
        elif rec["tipo"] != "forced" and rec["answer"] != aplicado:
            raise RuntimeError(f"{nome}: decision {rec['n']}: the record says {rec['answer']!r}, the harness applied {aplicado!r}")
        rec["answer"] = aplicado
        decisoes.append(rec)
        return original(self, state, decision)

    ng._HeuristicChoiceRecorder.record_decision = gravar
    try:
        job = job_de(jogo, saida)
        pasta, config = job[2], job[1]
        sementes = {
            f"{lado}_{fluxo}": str(derive_native_generation_seed(
                config, world_seed=semente, stream=f"{lado}_{fluxo}"))
            for lado in ("RED", "BLUE") for fluxo in ("SEARCH", "ENVIRONMENT")
        }
        inicio = time.perf_counter()
        linha = _play(job)
        segundos = time.perf_counter() - inicio
    finally:
        ng._HeuristicChoiceRecorder.record_decision = original

    ruins = comum.conferir_agentes()
    if ruins:
        raise RuntimeError(f"{nome}: the draw counter does not explain the generator's state: seeds {ruins}")
    meta = json.loads((pasta / "meta.json").read_text())
    agentes = [{"seed": seed, "words": ag._rng.words} for ag, seed in comum.G.agentes]
    print(f"{nome}: {len(decisoes)} decisions, {segundos:.0f} s; {linha}", flush=True)
    return {
        "type": "game",
        "name": nome,
        "world_seed": semente,
        "map": FI,
        "game_type": "LONG",
        "red": vermelho,
        "blue": azul,
        "iterations": n,
        "max_rounds": rodadas,
        "leaf": modo,
        "model_digest": comum.digest_do_modelo() if modo == "rede" else None,
        "seeds": sementes,
        "config": B.config,
        "agents": agentes,
        "rounds": meta["rounds"],
        "winner": meta["winner"],
        "decisions": decisoes,
        "dir": pasta.name,
    }


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True, help="temporary folder (creates train/ inside)")
    ap.add_argument("--jogos", help="comma-separated names (default: all)")
    ap.add_argument("--folha", choices=("rede", "material"), help="only the games of this mode")
    ap.add_argument("--arquivo", default="busca.jsonl.gz")
    args = ap.parse_args()

    ref = comum.referencia()
    escolhidos = set(args.jogos.split(",")) if args.jogos else None
    from automata.training import native_generation as ng

    producao, material = ng._hybrid_agent, agente_de_material()
    jogos = [j for j in JOGOS
             if (escolhidos is None or j[0] in escolhidos) and (args.folha is None or j[6] == args.folha)]
    comum.instrumentar_regra_de_bolso(registrar_internos=False)
    instrumentar_busca(args.folha or "rede")
    comum.publicar_partida_cortada()
    args.out.mkdir(parents=True, exist_ok=True)
    cabecalho = {"type": "header", "tool": "gravar_busca.py", "ref": ref,
                 "model": str(comum.MODELO), "model_digest": comum.digest_do_modelo()}
    with gzip.GzipFile(args.out / args.arquivo, "wb", compresslevel=9, mtime=0) as f:
        f.write((json.dumps(cabecalho, separators=(",", ":")) + "\n").encode())
        for jogo in jogos:
            ng._hybrid_agent = material if jogo[6] == "material" else producao
            registro = gravar_jogo(jogo, args.out, jogo[6])
            f.write((json.dumps(registro, separators=(",", ":")) + "\n").encode())
            pasta = args.out / "train" / registro["dir"]
            if jogo[7]:
                comum.regravar_npz(pasta)
            else:  # only the meta.json stays (the moves); the `.npz` files weigh
                for npz in pasta.glob("*.npz"):
                    npz.unlink()


if __name__ == "__main__":
    main()
