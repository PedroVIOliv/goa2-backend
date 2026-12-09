"""Shared pieces of the bot recorders (B0 of `docs/pesquisa/bot-no-rust.md`).

The recorders run the generator's production path (`automata.scripts.gen1_selfplay_npz` /
`automata.training.native_generation`) **without editing anything** in the reference worktree: everything
that instruments it is done here, from the outside, by swapping methods in the process (monkeypatch) and wrapping the
agents' `random.Random` in a subclass that counts the 32-bit words drawn.

Everything runs on CPU only, with `PYTHONHASHSEED=0` (see `exigir_ambiente`). Floating-point numbers
go as 16 hexadecimal digits (the bits of the `float64`, `fx`): Rust's `serde_json`, without the
`float_roundtrip` feature, can be off by 1 ULP when reading a decimal, and the check is bit for bit.

Usage: see the recorders beside this one (`gravar_regra_de_bolso.py`, `gravar_busca.py`, `gravar_rede.py`).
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
# The commit that the repository's `CLAUDE.md` pins; the bot's judge is the reference worktree's HEAD
# at recording time (the rules, `src/goa2`, cannot have changed since this one).
RULES_COMMIT = "dc95744"

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))  # trace_games.py, beside this one


def exigir_ambiente() -> None:
    """Fails early if the process is not in the environment where the fixtures are reproducible."""
    # `BOT_B0_HASHSEED_LIVRE=1` only serves to measure whether the recording depends on the text hash.
    if os.environ.get("PYTHONHASHSEED") != "0" and not os.environ.get("BOT_B0_HASHSEED_LIVRE"):
        raise SystemExit("run with PYTHONHASHSEED=0 (the order of a text `set` depends on it)")
    if os.environ.get("CUDA_VISIBLE_DEVICES") != "":
        raise SystemExit('run with CUDA_VISIBLE_DEVICES="" (CPU only)')


def git(*args: str) -> str:
    return subprocess.run(
        ["git", "-C", str(REF), *args], capture_output=True, text=True, check=True
    ).stdout


def referencia() -> dict:
    """The reference's identity: the commit, whether there is an uncommitted change and whether the rules moved."""
    head = git("rev-parse", "HEAD").strip()
    regras = git("diff", RULES_COMMIT, "HEAD", "--stat", "--", "src/goa2").strip()
    if regras:
        raise SystemExit(f"the rules (src/goa2) changed since {RULES_COMMIT}:\n{regras}")
    sujo = git("status", "--porcelain", "--", "src").strip()
    if sujo:
        print(f"WARNING: the reference worktree has an uncommitted change in src/:\n{sujo}", file=sys.stderr)
    # The source identity that the generator records in the games (`_source_identity`) comes from here, and not
    # from the directory where the recorder runs: the fixture does not depend on where it is recorded.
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
    """The 64 bits of a `float` as 16 hexadecimal digits (big-endian)."""
    return struct.pack(">d", x).hex()


def fx32(x: float) -> str:
    """The 32 bits of a `float32` (already as a Python `float`) as 8 hexadecimal digits."""
    return struct.pack(">f", x).hex()


def canon(v) -> str:
    return json.dumps(v, sort_keys=True, separators=(",", ":"))


def crc(v) -> str:
    return f"{zlib.crc32(canon(v).encode()):08x}"


def chave(k):
    """An engine action key (`automata.search.node.action_key`) as JSON."""
    if isinstance(k, tuple):
        return [chave(x) for x in k]
    return k


# --- draw -------------------------------------------------------------------------------------


class CountingRandom(random.Random):
    """`random.Random` that counts the 32-bit words of the Mersenne Twister it spent.

    `random()` spends 2, `getrandbits(k)` spends ceil(k/32) (0 for k = 0), and everything else
    (`choice`, `shuffle`, `sample`, `randrange`...) goes through `getrandbits`.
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
        """Is the current state that of a new generator, with the same seed, that spent `words`
        words? Catches any draw the counter did not see (`seed()`, `setstate`...)."""
        novo = random.Random(seed)
        for _ in range(self.words):
            novo.getrandbits(32)
        return novo.getstate() == self.getstate()


# --- the rule of thumb ------------------------------------------------------------------------


class Gancho:
    """The state of the `HeuristicAgent` instrumentations (one per process)."""

    def __init__(self):
        self.profundidade = 0  # nested choose_*: the rehearsal agents inside the outer one
        self.mudo = 0  # >0 inside a search (`gravar_busca` records the search by another path)
        self.rec = None  # the record of the outermost choose_* in progress
        self.pendentes = []  # finished records that have not become a decision yet
        self.agentes = []  # (agent, seed) of the agents created outside rehearsals
        self.internos = None  # list that receives `_text_open` / `_rehearse_defense`, or None
        self.sombra = None  # the live server's agent (`exact_cards=True`), created the first time


G = Gancho()


def fio(request) -> dict:
    """The request as the server sends it (`to_dict()`), without the harness's `request_id`."""
    from pydantic_core import to_jsonable_python

    wire = request.to_dict()
    wire.pop("request_id", None)
    return to_jsonable_python(wire)


def limpar_caches_da_regra_de_bolso() -> None:
    """Empties the rule of thumb's three per-effect caches (section 3.2 of the design)."""
    from automata.agents import heuristic_agent as h

    h._TARGET_RULE_EFFECTS.clear()
    h._COPY_EFFECTS.clear()
    h._PLAIN_TEXT_EFFECTS.clear()


def instrumentar_regra_de_bolso(registrar_internos: bool = True, registrar_exatas: bool = False) -> None:
    """Swaps, in this process, the `HeuristicAgent`'s methods for versions that record.

    Each call of `choose_planning` / `choose_input` that is not inside another (the rehearsal
    agents, `_play_out` and company, stay out) becomes a record in `G.pendentes`: the
    request, each option's scores (the `score_card` / `score_option` calls that the choice
    made, in the order of the options) and the draw words spent. The decisions the harness applies
    take those records (`tomar_pendente`).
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
        """The live server agent's hand scores (`exact_cards=True`), without recording anything."""
        G.mudo += 1  # the shadow agent does not enter the agent count nor the records
        try:
            if G.sombra is None:
                G.sombra = h.HeuristicAgent(0, live_hints=True, exact_cards=True)
            sombra = G.sombra
            inimigos = sombra._enemy_positions(state, hero.team or h.TeamColor.RED)
            return [fx(sombra.score_card(state, hero, c, inimigos)) for c in hero.hand]
        finally:
            G.mudo -= 1

    def sondas(state, hero):
        """The hero queries that the text only reads sometimes: `_enraged` (Ursafar) in every planning
        of hers, `_rune_active` (Snorri) for each card in the hand. The check compares them in every decision,
        not only where the text reading reaches them."""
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
        # The internal answers that section 3.2 asks for separately: card open or closed
        # (`_text_open`) and the defense rehearsal (`_rehearse_defense`), only those made by the outer
        # agent (a rehearsal inside a rehearsal does not count).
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
    """The record of the rule of thumb (or of the search) for the decision that was just asked."""
    if len(G.pendentes) > 1:
        raise RuntimeError(f"{len(G.pendentes)} records for a single decision")
    return G.pendentes.pop() if G.pendentes else None


def conferir_agentes() -> list:
    """At the end of the game: does each agent's counter explain its generator's state?"""
    ruins = [seed for ag, seed in G.agentes if not ag._rng.posicao_confere(seed)]
    return ruins


# --- the fixtures format ----------------------------------------------------------------------


def escrever_npz(destino: Path, arrays: dict) -> None:
    """An `.npz` (zip of `.npy`) with everything fixed (date, order, compression level): recording twice
    gives the same bytes. `np.load` reads it the same as the `np.savez_compressed` one."""
    import numpy as np

    with zipfile.ZipFile(destino, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for nome, arr in arrays.items():
            info = zipfile.ZipInfo(nome + ".npy", date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o600 << 16
            with z.open(info, "w") as f:
                np.lib.format.write_array(f, np.ascontiguousarray(arr), allow_pickle=False)


def regravar_npz(pasta: Path) -> int:
    """Replaces each `.npz` in the folder with a deterministic copy; returns the bytes of the `.npz`."""
    import numpy as np

    total = 0
    for caminho in sorted(pasta.glob("*.npz")):
        with np.load(caminho) as dados:
            arrays = {k: dados[k] for k in dados.files}
        escrever_npz(caminho, arrays)
        total += caminho.stat().st_size
    return total


# --- the production generator ------------------------------------------------------------------

NAMESPACE = "gen1-npz-v1"
# The model that production uses today (read from the generator's /proc/<pid>/cmdline on 09/12/2026). The weights
# do NOT go to git: the search recorder reads from here, and the path and the size go in the report.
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
    """The `NativeGenerationConfig` that `gen1_selfplay_npz.main()` builds: `--heuristic` (default),
    or `--hybrid --iterations N --parent <model>` (`hybrid=True`)."""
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
    """Production discards the game cut by `max_rounds`; here it is published with
    `winner: null` and `partial: true` in the `meta.json`. The `.npz` rows do not depend on the winner
    (training joins the `meta.json` winner afterwards), so they are worth the same as those of a whole game."""
    from automata.training import native_generation as ng
    from automata.training.native_npz import NpzGameRecorder

    class RecorderParcial(NpzGameRecorder):
        def record_outcome(self, *, winner_side, rounds, reason):
            if reason != "max_rounds":
                return super().record_outcome(winner_side=winner_side, rounds=rounds, reason=reason)
            # Publishes through the usual path (with a fake winner) and fixes the `meta.json`.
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
