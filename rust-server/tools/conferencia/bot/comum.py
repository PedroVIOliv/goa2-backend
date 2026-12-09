"""Peças comuns dos gravadores do bot (B0 de `docs/pesquisa/bot-no-rust.md`).

Os gravadores rodam o caminho de produção do gerador (`automata.scripts.gen1_selfplay_npz` /
`automata.training.native_generation`) **sem editar nada** no worktree de referência: tudo o que
instrumenta é feito aqui, por fora, trocando métodos no processo (monkeypatch) e embrulhando o
`random.Random` dos agentes numa subclasse que conta as palavras de 32 bits sorteadas.

Tudo roda só em CPU, com `PYTHONHASHSEED=0` (ver `exigir_ambiente`). Números de ponto flutuante
vão como 16 dígitos hexadecimais (os bits do `float64`, `fx`): o `serde_json` do Rust, sem o
recurso `float_roundtrip`, pode errar 1 ULP ao ler um decimal, e a conferência é bit a bit.

Uso: ver os gravadores ao lado (`gravar_regra_de_bolso.py`, `gravar_busca.py`, `gravar_rede.py`).
"""

import json
import os
import random
import struct
import subprocess
import sys
import zipfile
import zlib
from pathlib import Path

REF = Path(os.environ.get("REF", "/var/www/html/goa2/goa2-backend.wt/ludoroo-ai"))
# O commit que o `CLAUDE.md` do repositório fixa; o juiz do bot é o HEAD do worktree de referência
# na hora da gravação (as regras, `src/goa2`, não podem ter mudado desde este).
RULES_COMMIT = "dc95744"

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # trace_games.py, ao lado


def exigir_ambiente() -> None:
    """Falha cedo se o processo não está no ambiente em que as fixtures são reproduzíveis."""
    # `BOT_B0_HASHSEED_LIVRE=1` só serve para medir se a gravação depende do hash de texto.
    if os.environ.get("PYTHONHASHSEED") != "0" and not os.environ.get("BOT_B0_HASHSEED_LIVRE"):
        raise SystemExit("rode com PYTHONHASHSEED=0 (a ordem de `set` de texto depende dele)")
    if os.environ.get("CUDA_VISIBLE_DEVICES") != "":
        raise SystemExit('rode com CUDA_VISIBLE_DEVICES="" (só CPU)')


def git(*args: str) -> str:
    return subprocess.run(
        ["git", "-C", str(REF), *args], capture_output=True, text=True, check=True
    ).stdout


def referencia() -> dict:
    """Identidade da referência: o commit, se há mudança sem commit e se as regras andaram."""
    head = git("rev-parse", "HEAD").strip()
    regras = git("diff", RULES_COMMIT, "HEAD", "--stat", "--", "src/goa2").strip()
    if regras:
        raise SystemExit(f"as regras (src/goa2) mudaram desde {RULES_COMMIT}:\n{regras}")
    sujo = git("status", "--porcelain", "--", "src").strip()
    if sujo:
        print(f"AVISO: o worktree de referência tem mudança sem commit em src/:\n{sujo}", file=sys.stderr)
    # A identidade da fonte que o gerador grava nas partidas (`_source_identity`) vem daqui, e não
    # do diretório em que o gravador roda: a fixture não depende de onde se grava.
    import hashlib

    os.environ["GOA2_SOURCE_REVISION"] = head
    os.environ["GOA2_DIRTY_TREE_HASH"] = (
        hashlib.sha256(sujo.encode()).hexdigest()[:16] if sujo else "clean"
    )
    import numpy
    import torch

    return {
        "commit": head,
        "regras_desde": RULES_COMMIT,
        "src_sujo": bool(sujo),
        "python": sys.version.split()[0],
        "torch": torch.__version__,
        "numpy": numpy.__version__,
    }


def fx(x: float) -> str:
    """Os 64 bits de um `float` como 16 dígitos hexadecimais (big-endian)."""
    return struct.pack(">d", x).hex()


def fx32(x: float) -> str:
    """Os 32 bits de um `float32` (já como `float` do Python) como 8 dígitos hexadecimais."""
    return struct.pack(">f", x).hex()


def canon(v) -> str:
    return json.dumps(v, sort_keys=True, separators=(",", ":"))


def crc(v) -> str:
    return f"{zlib.crc32(canon(v).encode()):08x}"


def chave(k):
    """Uma chave de ação do motor (`automata.search.node.action_key`) como JSON."""
    if isinstance(k, tuple):
        return [chave(x) for x in k]
    return k


# --- sorteio ----------------------------------------------------------------------------------


class CountingRandom(random.Random):
    """`random.Random` que conta as palavras de 32 bits do Mersenne Twister que gastou.

    `random()` gasta 2, `getrandbits(k)` gasta ceil(k/32) (0 para k = 0), e tudo o mais
    (`choice`, `shuffle`, `sample`, `randrange`...) passa por `getrandbits`.
    """

    def __init__(self, seed=None):
        self.words = 0
        super().__init__(seed)

    def random(self):
        self.words += 2
        return super().random()

    def getrandbits(self, k):
        if k > 0:
            self.words += (k + 31) // 32
        return super().getrandbits(k)

    def posicao_confere(self, seed) -> bool:
        """O estado atual é o de um gerador novo, com a mesma semente, que gastou `words`
        palavras? Pega qualquer sorteio que o contador não viu (`seed()`, `setstate`...)."""
        novo = random.Random(seed)
        for _ in range(self.words):
            novo.getrandbits(32)
        return novo.getstate() == self.getstate()


# --- a regra de bolso ---------------------------------------------------------------------------


class Gancho:
    """O estado das instrumentações da `HeuristicAgent` (um por processo)."""

    def __init__(self):
        self.profundidade = 0  # choose_* aninhados: os agentes de ensaio dentro do de fora
        self.mudo = 0  # >0 dentro de uma busca (o `gravar_busca` grava a busca por outro caminho)
        self.rec = None  # o registro do choose_* mais externo em andamento
        self.pendentes = []  # registros prontos que ainda não viraram uma decisão
        self.agentes = []  # (agente, semente) dos agentes criados fora de ensaios
        self.internos = None  # lista que recebe `_text_open` / `_rehearse_defense`, ou None
        self.sombra = None  # o agente do servidor ao vivo (`exact_cards=True`), criado na primeira vez


G = Gancho()


def fio(request) -> dict:
    """O pedido como o servidor o manda (`to_dict()`), sem o `request_id` do harness."""
    from pydantic_core import to_jsonable_python

    wire = request.to_dict()
    wire.pop("request_id", None)
    return to_jsonable_python(wire)


def limpar_caches_da_regra_de_bolso() -> None:
    """Esvazia os três caches por efeito da regra de bolso (seção 3.2 do desenho)."""
    from automata.agents import heuristic_agent as h

    h._TARGET_RULE_EFFECTS.clear()
    h._COPY_EFFECTS.clear()
    h._PLAIN_TEXT_EFFECTS.clear()


def instrumentar_regra_de_bolso(registrar_internos: bool = True, registrar_exatas: bool = False) -> None:
    """Troca, neste processo, os métodos da `HeuristicAgent` por versões que gravam.

    Cada chamada de `choose_planning` / `choose_input` que não está dentro de outra (os agentes
    de ensaio, `_play_out` e companhia, ficam de fora) vira um registro em `G.pendentes`: o
    pedido, as notas de cada opção (as chamadas de `score_card` / `score_option` que a escolha
    fez, na ordem das opções) e as palavras de sorteio gastas. As decisões que o harness aplica
    pegam esses registros (`tomar_pendente`).
    """
    from automata.agents import heuristic_agent as h
    from automata.agents.contracts import PlanningKind
    from goa2.engine.phases import planning_open_for_second_card
    from goa2.domain.input import selection_value
    from goa2.domain.types import HeroID

    A = h.HeuristicAgent
    orig_init, orig_plan, orig_input = A.__init__, A.choose_planning, A.choose_input
    orig_card, orig_option = A.score_card, A.score_option

    def init(self, seed=0, *a, **kw):
        orig_init(self, seed, *a, **kw)
        if G.profundidade == 0 and not G.mudo:
            self._rng = CountingRandom(seed)
            G.agentes.append((self, seed))

    def plan(self, state, hero):
        topo = G.profundidade == 0 and not G.mudo and isinstance(self._rng, CountingRandom)
        G.profundidade += 1
        if topo:
            G.rec = rec = {
                "agent": self, "tipo": "planning", "hero": str(hero.id),
                "hand": [c.id for c in hero.hand],
                "second": bool(planning_open_for_second_card(state, HeroID(hero.id))),
                "words": [self._rng.words], "scores": {}, "internos": [],
            }
            G.internos = rec["internos"]
        try:
            out = orig_plan(self, state, hero)
        finally:
            G.profundidade -= 1
        if topo:
            rec["words"].append(self._rng.words)
            card = out.card.id if out.kind is PlanningKind.COMMIT and out.card else None
            rec["answer"] = [out.kind.value, card]
            rec["scores"] = [rec["scores"].get(c) for c in rec["hand"]]
            G.rec = G.internos = None
            if registrar_exatas:
                rec["scores_exatas"] = exatas(state, hero)
                if sondas_do_heroi := sondas(state, hero):
                    rec["sondas"] = sondas_do_heroi
            G.pendentes.append(rec)
        return out

    def exatas(state, hero):
        """As notas da mão do agente do servidor ao vivo (`exact_cards=True`), sem gravar nada."""
        G.mudo += 1  # o agente de sombra não entra na contagem de agentes nem nos registros
        try:
            if G.sombra is None:
                G.sombra = h.HeuristicAgent(0, live_hints=True, exact_cards=True)
            sombra = G.sombra
            inimigos = sombra._enemy_positions(state, hero.team or h.TeamColor.RED)
            return [fx(sombra.score_card(state, hero, c, inimigos)) for c in hero.hand]
        finally:
            G.mudo -= 1

    def sondas(state, hero):
        """As consultas de herói que o texto só lê às vezes: `_enraged` (Ursafar) em todo planejamento
        dele, `_rune_active` (Snorri) para cada carta da mão. A conferência as compara em toda decisão,
        não só onde a leitura do texto chega a elas."""
        out = {}
        G.mudo += 1
        try:
            if str(hero.id) == "hero_ursafar":
                out["enraged"] = bool(h._enraged(state, hero, None))
            if str(hero.id) == "hero_snorri":
                out["runes"] = {c.id: bool(h._rune_active(state, hero, c)) for c in hero.hand}
        finally:
            G.mudo -= 1
        return out

    def entrada(self, state, request, **kw):
        topo = G.profundidade == 0 and not G.mudo and isinstance(self._rng, CountingRandom)
        G.profundidade += 1
        if topo:
            opts = [selection_value(o) for o in request.options]
            G.rec = rec = {
                "agent": self, "tipo": "input", "req": fio(request), "opts": opts,
                "skip": bool(request.can_skip), "words": [self._rng.words], "scores": {},
                "internos": [],
                "owned": sorted(kw.get("owned_hero_ids") or []),
                "owner": kw.get("decision_owner_hero_id"),
            }
            G.internos = rec["internos"]
        try:
            out = orig_input(self, state, request, **kw)
        finally:
            G.profundidade -= 1
        if topo:
            rec["words"].append(self._rng.words)
            rec["answer"] = out
            rec["scores"] = [rec["scores"].get(id(o)) for o in request.options]
            if request.request_type.value == "UPGRADE_PHASE" and self.upgrade_scores:
                rec["upgrade_scores"] = {self.upgrade_scores[0]: {
                    k: fx(v) for k, v in self.upgrade_scores[1].items()}}
            G.rec = G.internos = None
            G.pendentes.append(rec)
        return out

    def card(self, state, hero, card_, enemies=None):
        v = orig_card(self, state, hero, card_, enemies)
        r = G.rec
        if r is not None and r["agent"] is self and G.profundidade == 1:
            r["scores"].setdefault(card_.id, fx(v))
        return v

    def option(self, state, request, opt):
        v = orig_option(self, state, request, opt)
        r = G.rec
        if r is not None and r["agent"] is self and G.profundidade == 1:
            r["scores"].setdefault(id(opt), fx(v))
        return v

    A.__init__, A.choose_planning, A.choose_input = init, plan, entrada
    A.score_card, A.score_option = card, option

    if registrar_internos:
        # As respostas internas que a seção 3.2 pede à parte: carta aberta ou fechada
        # (`_text_open`) e o ensaio de defesa (`_rehearse_defense`), só as feitas pelo agente de
        # fora (o ensaio dentro de um ensaio não entra).
        orig_text, orig_defense = h._text_open, h._rehearse_defense

        def text_open(agent, state, hero, card_, spells_out=None):
            out = orig_text(agent, state, hero, card_, spells_out)
            if G.internos is not None and G.profundidade == 1 and G.rec["agent"] is agent:
                G.internos.append(["text_open", card_.id, out])
            return out

        def rehearse(state, request, option_):
            out = orig_defense(state, request, option_)
            if G.internos is not None and G.profundidade == 1:
                G.internos.append(["rehearse_defense", str(option_.id), out])
            return out

        h._text_open, h._rehearse_defense = text_open, rehearse


def tomar_pendente(esperado: int | None = None) -> dict | None:
    """O registro da regra de bolso (ou da busca) da decisão que acabou de ser pedida."""
    if len(G.pendentes) > 1:
        raise RuntimeError(f"{len(G.pendentes)} registros para uma decisão só")
    return G.pendentes.pop() if G.pendentes else None


def conferir_agentes() -> list:
    """No fim da partida: o contador de cada agente explica o estado do gerador dele?"""
    ruins = [seed for ag, seed in G.agentes if not ag._rng.posicao_confere(seed)]
    return ruins


# --- o formato das fixtures -------------------------------------------------------------------


def escrever_npz(destino: Path, arrays: dict) -> None:
    """Um `.npz` (zip de `.npy`) com tudo fixo (data, ordem, nível de compressão): gravar duas
    vezes dá os mesmos bytes. `np.load` lê igual ao do `np.savez_compressed`."""
    import numpy as np

    with zipfile.ZipFile(destino, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for nome, arr in arrays.items():
            info = zipfile.ZipInfo(nome + ".npy", date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o600 << 16
            with z.open(info, "w") as f:
                np.lib.format.write_array(f, np.ascontiguousarray(arr), allow_pickle=False)


def regravar_npz(pasta: Path) -> int:
    """Troca cada `.npz` da pasta por uma cópia determinística; devolve os bytes dos `.npz`."""
    import numpy as np

    total = 0
    for caminho in sorted(pasta.glob("*.npz")):
        with np.load(caminho) as dados:
            arrays = {k: dados[k] for k in dados.files}
        escrever_npz(caminho, arrays)
        total += caminho.stat().st_size
    return total


# --- o gerador de produção ---------------------------------------------------------------------

NAMESPACE = "gen1-npz-v1"
# O modelo que a produção usa hoje (lido de /proc/<pid>/cmdline do gerador em 09/12/2026). Os pesos
# NÃO vão para o git: o gravador da busca lê daqui, e o caminho e o tamanho vão no relatório.
MODELO = Path(os.environ.get("BOT_B0_MODELO", str(REF / "runs/gen1/h3-b-model")))


def digest_do_modelo() -> str:
    return json.loads((MODELO / "manifest.json").read_text())["model_digest"]


def config_de_producao(
    nome_da_saida: str,
    max_rounds: int,
    *,
    hybrid: bool = False,
    iterations: int = 32,
):
    """A `NativeGenerationConfig` que `gen1_selfplay_npz.main()` monta: `--heuristic` (padrão),
    ou `--hybrid --iterations N --parent <modelo>` (`hybrid=True`)."""
    from automata.scripts.gen1_selfplay_npz import TRAINING_SEEDS, VALIDATION_SEEDS, _source_identity
    from automata.search.config import SearchConfig, with_learned_root
    from automata.search.contracts import LeafMode
    from automata.training.native_generation import NativeGenerationConfig
    from automata.training.native_splits import NativeSeedRange, NativeSplitConfig

    split = NativeSplitConfig(
        namespace=NAMESPACE,
        salt="v1",
        validation_fraction=0.2,
        seed_ranges=(
            NativeSeedRange(purpose="training", start=TRAINING_SEEDS[0], stop=TRAINING_SEEDS[1]),
            NativeSeedRange(purpose="validation", start=VALIDATION_SEEDS[0], stop=VALIDATION_SEEDS[1]),
        ),
    )
    revision, dirty = _source_identity()
    return NativeGenerationConfig(
        generation_id=f"{NAMESPACE}:{nome_da_saida}",
        source_revision=revision,
        dirty_tree_hash=dirty,
        teacher_kind="GEN1_PARENT" if hybrid else "HEURISTIC_BOOTSTRAP",
        source_model_digest=digest_do_modelo() if hybrid else None,
        search_config=with_learned_root(
            SearchConfig(iterations=iterations, leaf_mode=LeafMode.STABLE_TRANSITION)
        ),
        split_config=split,
        random_stream_namespace=NAMESPACE,
        visit_temperature=1.0,
        max_steps=50_000,
        max_rounds=max_rounds,
        explore_rounds=1,
        generator="HYBRID" if hybrid else "SEARCH",
    )


def publicar_partida_cortada(extra: dict | None = None) -> None:
    """A produção descarta a partida cortada por `max_rounds`; aqui ela é publicada com
    `winner: null` e `partial: true` no `meta.json`. As linhas do `.npz` não dependem do vencedor
    (o treino junta o vencedor do `meta.json` depois), então valem como as de uma partida inteira."""
    from automata.training import native_generation as ng
    from automata.training.native_npz import NpzGameRecorder

    class RecorderParcial(NpzGameRecorder):
        def record_outcome(self, *, winner_side, rounds, reason):
            if reason != "max_rounds":
                return super().record_outcome(winner_side=winner_side, rounds=rounds, reason=reason)
            # Publica pelo caminho de sempre (com um vencedor de mentira) e corrige o `meta.json`.
            super().record_outcome(winner_side="RED", rounds=rounds, reason="game_over")
            if not self._final.exists():
                return
            caminho = self._final / "meta.json"
            meta = json.loads(caminho.read_text())
            meta["winner"] = None
            meta["partial"] = True
            meta.update(extra or {})
            caminho.write_text(json.dumps(meta, indent=1))

    ng.NpzGameRecorder = RecorderParcial
