"""Grava partidas da busca de produção (o degrau 2, `--hybrid`) para a conferência do bot (B0).

O caminho é o de produção: `automata.scripts.gen1_selfplay_npz._play` com a configuração que
`--hybrid --iterations N --parent <modelo>` monta, que chama `generate_npz_game` (um `ISMCTSAgent` por
lado: busca de N simulações de 2 rodadas, regra de bolso jogando por todos, folha `HybridLeaf`, a
trava `choose_root_action` com z = 3, `skip_settled_roots` com menos de 16 simulações) e grava o
`.npz` e o `meta.json`. Nada é editado na referência: tudo é trocado neste processo
(`comum.instrumentar_regra_de_bolso`, mais os ganchos daqui).

Dois modos (`--folha`):
- `rede`: a folha de produção (`HybridLeaf`: a regra de bolso joga até a fronteira estável e a rede
  `runs/gen1/h3-b-model` dá a nota). Os pesos não vão para o git.
- `material`: a mesma construção de `_hybrid_agent`, com a nota de material
  (`HeuristicLeafEvaluator`, a folha do bot de referência, sem rede) no lugar da rede. É a prova 1 da
  seção 3.5 do desenho: nada de rede para mexer no último bit.

Por decisão de busca (uma por raiz que passou por `ISMCTSStrategy.select`) grava:
- `legal`: as opções na ordem em que o motor as entrega (as chaves de ação), e `req` (o pedido como o
  frontend o recebe) ou a mão (`hand`) no planejamento;
- `priors`: a sugestão da regra de bolso para cada opção (bits do float64, `null` se não houve);
- `stats`: por opção `[visitas, soma, soma dos quadrados]` do filho da raiz (`null`: sem filho);
  `root`: o mesmo para a raiz; `best`: o filho mais robusto da busca; `selected`: o lance depois da
  trava; `skipped`: `singleton` ou `settled` quando a busca nem simulou;
- `sims`: uma por simulação: `w` (palavras do sorteio da busca antes e depois), `child` (índice da
  opção que levou a visita, ou `null`), `v` (o valor devolvido à raiz), `depth` (nós abaixo da raiz),
  `leaves` (as notas das folhas, na ordem em que foram pedidas; com a rede, `[nota, palavras do sorteio
  da regra de bolso da folha antes, depois]`) e `ag` (agentes de regra de bolso que gastaram sorteio
  na simulação: `[índice, antes, depois]`);
- `ag`: as palavras de cada agente de regra de bolso antes e depois da decisão inteira;
- `crc`: o CRC do resumo do estado (`trace_games.digest`) quando o agente decidiu (antes de aplicar).
As decisões que a busca não decide (o upgrade, `decision_policy`) saem como no gravador da regra de
bolso (`tipo: input`, com notas); as sem opção, como `tipo: forced`.

No começo do jogo, `agents` lista os agentes de regra de bolso na ordem em que nascem: por lado
(vermelho, azul), o de ambiente/prior/continuação, o da folha e o de decisão (upgrade), cada um com
a semente e, no fim do jogo, as palavras gastas; `seeds` traz as sementes de 256 bits (`SEARCH` de cada
lado, em decimal), que `random.Random(semente)` consome a cada decisão.

Uso (da raiz deste repo): ver `gravar_regra_de_bolso.py`; aqui,
  ... gravar_busca.py --out <pasta temporária> [--jogos nome,nome] [--folha rede|material]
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

SEMENTE_BASE = 980000  # no intervalo de treino (abaixo de 1.000.000), longe do da regra de bolso

FI = "forgotten_island"
# (nome, semente, vermelho, azul, simulações, rodadas, folha, leva o .npz?). A produção joga 9
# simulações; 16 e 32 deixam a trava (8 visitas por opção, z = 3) e a recusa de `skip_settled_roots`
# agirem. O `.npz` pesa ~3,3 KB por linha e o material vai para o git (teto de 15 MB): só alguns jogos
# o levam.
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
    """O que os ganchos da busca acumulam (um por processo)."""

    def __init__(self):
        self.atualizacoes = []  # (id do nó, valor) de cada `Node.update` da simulação em curso
        self.folhas = []  # as notas das folhas da simulação em curso
        self.simulacoes = []  # as simulações da busca em curso
        self.config = None  # a configuração da busca (a do primeiro lado que decidiu)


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

    # 1. O sorteio da busca (`random.Random(cfg.seed)` por decisão) passa a contar palavras.
    engine.random = types.SimpleNamespace(Random=comum.CountingRandom)

    # 2. Cada simulação: palavras gastas, a opção que levou a visita e as notas das folhas.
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
            raise RuntimeError("o contador de sorteios não explica o estado do gerador da busca")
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

    # 3. As notas das folhas, na ordem em que a busca as pede.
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

    # 4. A decisão inteira: a raiz, as estatísticas e o lance depois da trava.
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
    """`native_generation._hybrid_agent` com a nota de material no lugar da rede (copiado de lá,
    commit da referência; só a linha da folha muda). Devolve a função."""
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
        HeuristicAgent(seed, live_hints=True)  # o agente da folha do hybrid (sem uso aqui)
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
    """O trabalho que `gen1_selfplay_npz._play` recebe para esta partida (`--hybrid --parent`)."""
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
            raise RuntimeError(f"{nome}: {len(comum.G.pendentes)} registros para uma decisão só")
        rec = comum.G.pendentes.pop() if comum.G.pendentes else {"tipo": "forced"}
        rec.pop("agent", None)
        rec["n"] = len(decisoes)
        rec["round"], rec["turn"] = state.round, state.turn
        rec["who"] = str(decision.hero_id)
        rec["crc"] = comum.crc(digest(state))  # o estado em que o agente decidiu (antes de aplicar)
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
                raise RuntimeError(f"{nome}: decisão {rec['n']}: a busca escolheu {escolhida!r}, o harness aplicou {aplicado!r}")
        elif rec["tipo"] != "forced" and rec["answer"] != aplicado:
            raise RuntimeError(f"{nome}: decisão {rec['n']}: o registro diz {rec['answer']!r}, o harness aplicou {aplicado!r}")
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
        raise RuntimeError(f"{nome}: o contador de sorteios não explica o estado do gerador: sementes {ruins}")
    meta = json.loads((pasta / "meta.json").read_text())
    agentes = [{"seed": seed, "words": ag._rng.words} for ag, seed in comum.G.agentes]
    print(f"{nome}: {len(decisoes)} decisões, {segundos:.0f} s; {linha}", flush=True)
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
    ap.add_argument("--out", type=Path, required=True, help="pasta temporária (cria train/ dentro)")
    ap.add_argument("--jogos", help="nomes separados por vírgula (padrão: todos)")
    ap.add_argument("--folha", choices=("rede", "material"), help="só os jogos deste modo")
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
            else:  # fica só o meta.json (as jogadas); os `.npz` pesam
                for npz in pasta.glob("*.npz"):
                    npz.unlink()


if __name__ == "__main__":
    main()
