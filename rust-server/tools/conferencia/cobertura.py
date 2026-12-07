"""O que as partidas gravadas de um herói exercitam, carta a carta, e o que nunca rodou.

Lê o campo `coverage` das partidas (`trace_games.py` + `medir_cobertura.py`: o que o Python
executou, por efeito de carta) e mostra, por carta do herói:

- `gancho`: cada gancho que o efeito sobrescreve (`build_steps`, `build_defense_steps`,
  `build_on_block_steps`, `get_passive_steps`, `should_offer_passive`,
  `get_action_prevention_reason`, `get_stat_auras`, `get_movement_aura`) e quantas vezes rodou;
- `passo`: cada passo que as listas do efeito têm (`SelectStep[texto do prompt]`, `PushUnitStep`...)
  e quantas vezes rodou até o fim, dentro de uma jogada da carta (os passos que ele cria na hora
  contam para ele);
- `filtro`: o mesmo para os filtros dessas listas (conta consultas).

"Nunca rodou" é o que a conferência do Rust não viu: ela só confere o que está nas partidas
gravadas. `só no ensaio` quer dizer que rodou apenas na prova do menu de ações (`probe`), que o
Rust repete mas só compara pelo resultado. A ultimate liga por nível (8) e nunca é jogada: o item
`ult ativa` conta as vezes que um gancho de carta do herói rodou com o herói no nível 8 ou mais
(a ultimate só muda o que as outras cartas fazem; o `build_steps` dela, quando existe, não entra
na conta).

O universo de cada efeito é o que as partidas lidas constroem (mais os ganchos que o efeito
sobrescreve, de `data/effects.json`): um passo que nenhuma partida chegou a construir não
aparece. Para medir contra mais partidas, junte arquivos (`--fixture`) ou rode
`gravar_cobertura.py`, que testa muitas candidatas.

Uso (da raiz do repo, python3 puro):
  python3 tools/conferencia/cobertura.py Rowenna                     # as partidas dela que o Rust refaz
  python3 tools/conferencia/cobertura.py Misa --faltas               # só o que nunca rodou
  python3 tools/conferencia/cobertura.py Misa --fixture tests/fixtures/traces/misa-cobertura.jsonl.gz

Partida gravada antes do campo `coverage` não entra: regrave a fixture com
`regravar_fixtures.py --only <nome>`.
"""

import argparse
import collections
import gzip
import json
import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
TRACES = REPO / "tests/fixtures/traces"

# Os ganchos que `medir_cobertura.py` conta (os outros, como a configuração da passiva, são dado).
HOOKS = ("build_steps", "build_defense_steps", "build_on_block_steps", "get_passive_steps",
         "should_offer_passive", "get_action_prevention_reason", "get_stat_auras",
         "get_movement_aura", "get_steps")
STEP_HOOKS = ("build_steps", "build_defense_steps", "build_on_block_steps", "get_steps")
ULT = ("*", "ult", "ativa")
KINDS = ("gancho", "passo", "filtro", "ult")  # a ordem em que o relatório os mostra


class Hero:
    """O herói e os efeitos dele: de `data/heroes.json` e `data/effects.json`."""

    def __init__(self, name):
        heroes = json.loads((REPO / "data/heroes.json").read_text())["heroes"]
        found = [h for h in heroes if h["name"].lower() == name.lower()]
        if not found:
            sys.exit(f"herói desconhecido: {name}")
        data = found[0]
        self.name = data["name"]
        module = self.name.lower() + "_effects"
        effects = json.loads((REPO / "data/effects.json").read_text())
        self.cards = {}  # id do efeito -> (nome da carta, tier, cor, ação principal), na ordem do baralho
        for card in [*data["deck"], *([data["ultimate_card"]] if data["ultimate_card"] else [])]:
            self.cards[card["effect_id"]] = (card["name"], card["tier"], card["color"],
                                             card["primary_action"])
        for card in data.get("spells") or []:
            self.cards["spell:" + card["effect_id"]] = (card["name"], "magia", "", "")
        self.ultimate = data["ultimate_card"]["effect_id"] if data["ultimate_card"] else None
        self.overrides = {}  # id do efeito -> ganchos que ele sobrescreve e que são medidos
        for table, prefix in ((effects["effects"], ""), (effects["spells"], "spell:")):
            for effect_id, info in table.items():
                if info["module"] == module:
                    key = prefix + effect_id
                    self.overrides[key] = [h for h in info["overrides"] if h in HOOKS]
                    if key == self.ultimate:
                        # A ultimate é passiva: o motor nunca a joga, então os ganchos de passos
                        # dela não rodam; o que ela faz mora nas outras cartas (item `ult ativa`).
                        self.overrides[key] = [h for h in self.overrides[key] if h not in STEP_HOOKS]
                    self.cards.setdefault(key, (f"({effect_id}, sem carta)", "", "", ""))
        self.ids = [i for i in self.cards if i in self.overrides]


def ready_heroes():
    """Os heróis marcados prontos em `src/effects/mod.rs` (`HEROES`, terceira coluna `true`)."""
    text = (REPO / "src/effects/mod.rs").read_text()
    modules = re.findall(r'\("(\w+_effects)",\s*&[\w:]+,\s*true\)', text)
    names = {h["name"].lower() + "_effects": h["name"]
             for h in json.loads((REPO / "data/heroes.json").read_text())["heroes"]}
    return [names[m] for m in modules]


def games_of(hero, paths=None, only_ready=True):
    """(arquivo, partida) de cada partida gravada em que o herói joga; uma na memória por vez.

    Só as partidas em que todos os heróis estão prontos (`only_ready`; o herói pedido conta, mesmo
    ainda não pronto): são as que o Rust refaz inteiras; nas outras ele para no primeiro efeito
    não portado.
    """
    paths = paths or sorted(p for p in TRACES.glob("*.jsonl.gz") if p.name != "setups.jsonl.gz")
    ready = {*ready_heroes(), hero.name} if only_ready else None  # o herói de agora pode não estar pronto
    name = f'"{hero.name}"'
    for path in paths:
        with (gzip.open if str(path).endswith(".gz") else open)(path, "rt") as f:
            for line in f:
                # O cabeçalho da partida vem primeiro na linha: só lê o resto se o herói joga.
                if name not in line[:600]:
                    continue
                if ready is not None:
                    head = json.loads(line[len('{"game":'):line.index(',"decisions"')])
                    if not {*head["red"], *head["blue"]} <= ready:
                        continue
                yield Path(path).name, json.loads(line)


def game_hits(cov, hero):
    """(possíveis, acertos, ensaio) de uma partida: itens `(efeito, tipo, nome)`.

    Possíveis: o que as listas do efeito constroem e os ganchos que ele sobrescreve. Acertos:
    quantas vezes cada item rodou (pode incluir itens que só outra partida constrói; `Report`
    filtra pelo universo). Ensaio: o mesmo para o que só rodou na prova do menu.
    """
    possible, hits, probe = set(), collections.Counter(), collections.Counter()
    for effect in hero.ids:
        possible.update((effect, "gancho", h) for h in hero.overrides[effect])
        possible.update((effect, "passo", s) for s in cov["built"].get(effect, {}))
        possible.update((effect, "filtro", f) for f in cov["built_filters"].get(effect, {}))
        for hook, n in cov["hooks"].get(effect, {}).items():
            if hook == "@ult":
                hits[ULT] += n
            else:
                possible.add((effect, "gancho", hook))
                hits[(effect, "gancho", hook)] += n
        for step, n in cov["ran"].get(effect, {}).items():
            hits[(effect, "passo", step)] += n
        for flt, n in cov["ran_filters"].get(effect, {}).items():
            hits[(effect, "filtro", flt)] += n
        for step, n in cov["probe"].get(effect, {}).items():
            probe[(effect, "passo", step)] += n
    possible.add(ULT)
    return possible, hits, probe


class Report:
    """Os acertos de várias partidas somados."""

    def __init__(self, hero):
        self.hero = hero
        self.games = 0
        self.without = []  # arquivos sem o campo `coverage`
        self.universe = set()
        self._raw = collections.Counter()
        self._raw_probe = collections.Counter()
        self._cache = None

    def add(self, file, game):
        cov = game.get("coverage")
        if cov is None:
            if file not in self.without:
                self.without.append(file)
            return
        self.games += 1
        possible, hits, probe = game_hits(cov, self.hero)
        self.universe |= possible
        self._raw.update(hits)
        self._raw_probe.update(probe)
        self._cache = None

    def _counts(self):
        # Só entram os itens do universo: acerto de passo que esta partida não constrói (ele
        # nasceu de outro passo) não é item.
        if self._cache is None:
            keep = lambda raw: collections.Counter({i: n for i, n in raw.items() if i in self.universe})
            self._cache = keep(self._raw), keep(self._raw_probe)
        return self._cache

    @property
    def counts(self):
        return self._counts()[0]

    @property
    def probe(self):
        return self._counts()[1]

    def missing(self):
        return sorted(i for i in self.universe if self.counts[i] == 0)

    def items_of(self, effect):
        return sorted((i for i in self.universe if i[0] == effect), key=lambda i: (KINDS.index(i[1]), i[2]))

    def complete(self, effect):
        return all(self.counts[i] > 0 for i in self.items_of(effect))


def show(report, only_missing=False, out=sys.stdout):
    hero = report.hero
    w = out.write
    for effect in hero.ids:
        name, tier, color, action = hero.cards[effect]
        items = report.items_of(effect)
        done = report.complete(effect)
        label = f"{name} ({effect})"
        meta = " ".join(x for x in (tier, color, action) if x)
        lacking = [i for i in items if report.counts[i] == 0]
        if only_missing and not lacking:
            continue
        w(f"\n{label}  [{meta}]  {'COMPLETO' if done else f'FALTAM {len(lacking)} de {len(items)}'}\n")
        for item in lacking if only_missing else items:
            _, kind, what = item
            n = report.counts[item]
            note = ""
            if n == 0:
                note = "  <-- NUNCA RODOU"
                if report.probe[item]:
                    note += f" (só no ensaio do menu: {report.probe[item]})"
            w(f"    {kind:6} {what}: {n}{note}\n")
    if report.counts[ULT] == 0 or not only_missing:
        w(f"\nultimate ligada (nível 8): {report.counts[ULT]} chamadas de gancho com ult ativa"
          f"{'  <-- NUNCA' if report.counts[ULT] == 0 else ''}\n")
    total = [i for i in report.universe if i != ULT]
    hit = [i for i in total if report.counts[i] > 0]
    done = [e for e in hero.ids if report.complete(e)]
    w(f"\n{hero.name}: {len(done)} de {len(hero.ids)} efeitos completos; "
      f"{len(hit)} de {len(total)} itens (gancho, passo, filtro) rodaram; "
      f"{report.games} partidas\n")


def summary(report):
    """Os números do herói (para o relatório e para `gravar_cobertura.py`)."""
    total = [i for i in report.universe if i != ULT]
    return {
        "efeitos": len(report.hero.ids),
        "completos": sum(report.complete(e) for e in report.hero.ids),
        "itens": len(total),
        "itens_rodaram": sum(report.counts[i] > 0 for i in total),
        "ult": report.counts[ULT] > 0,
    }


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("hero")
    ap.add_argument("--fixture", action="append", type=Path,
                    help="arquivo `.jsonl.gz` (repetível); o padrão são todas as fixtures com o herói")
    ap.add_argument("--faltas", action="store_true", help="só o que nunca rodou")
    ap.add_argument("--todas", action="store_true",
                    help="inclui as partidas com heróis ainda não prontos (o padrão só conta as "
                         "que o Rust refaz inteiras)")
    a = ap.parse_args()
    hero = Hero(a.hero)
    report = Report(hero)
    files = collections.Counter()
    for file, game in games_of(hero, a.fixture, only_ready=not a.todas):
        files[file] += 1
        report.add(file, game)
    print(f"{hero.name}: " + (", ".join(f"{f} ({n})" for f, n in files.items()) or "nenhuma partida"))
    if report.without:
        print("sem o campo `coverage` (regrave com regravar_fixtures.py --only <nome>): "
              + ", ".join(report.without))
    if report.games:
        show(report, a.faltas)


if __name__ == "__main__":
    main()
