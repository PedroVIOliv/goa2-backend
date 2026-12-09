"""What a hero's recorded games exercise, card by card, and what never ran.

Reads the `coverage` field of the games (`trace_games.py` + `medir_cobertura.py`: what Python
executed, per card effect) and shows, per hero card:

- `hook`: each hook the effect overrides (`build_steps`, `build_defense_steps`,
  `build_on_block_steps`, `get_passive_steps`, `should_offer_passive`,
  `get_action_prevention_reason`, `get_stat_auras`, `get_movement_aura`) and how many times it ran;
- `step`: each step the effect's lists have (`SelectStep[prompt text]`, `PushUnitStep`...)
  and how many times it ran to the end, inside a play of the card (the steps it creates on the fly
  count for it);
- `filter`: the same for the filters in those lists (counts queries).

"Never ran" is what Rust's parity check did not see: it only checks what is in the recorded
games. `only in the menu rehearsal` means it ran only in the action-menu check (`probe`), which Rust
repeats but only compares by result. The ultimate turns on by level (8) and is never played: the item
`ult active` counts the times a hook of a hero card ran with the hero at level 8 or more
(the ultimate only changes what the other cards do; its `build_steps`, when it exists, is not part of
the count).

The universe of each effect is what the games read build (plus the hooks the effect
overrides, from `data/effects.json`): a step that no game ever built does not
appear. To measure against more games, join files (`--fixture`) or run
`gravar_cobertura.py`, which tests many candidates.

Usage (from the repo root, plain python3):
  python3 tools/conferencia/cobertura.py Rowenna                     # her games that Rust redoes
  python3 tools/conferencia/cobertura.py Misa --faltas               # only what never ran
  python3 tools/conferencia/cobertura.py Misa --fixture tests/fixtures/traces/misa-cobertura.jsonl.gz

A game recorded before the `coverage` field does not count: re-record the fixture with
`regravar_fixtures.py --only <name>`.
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

# The hooks `medir_cobertura.py` counts (the others, like the passive's configuration, are data).
HOOKS = ("build_steps", "build_defense_steps", "build_on_block_steps", "get_passive_steps",
         "should_offer_passive", "get_action_prevention_reason", "get_stat_auras",
         "get_movement_aura", "get_steps")
STEP_HOOKS = ("build_steps", "build_defense_steps", "build_on_block_steps", "get_steps")
ULT = ("*", "ult", "active")
KINDS = ("hook", "step", "filter", "ult")  # the order the report shows them in


class Hero:
    """The hero and their effects: from `data/heroes.json` and `data/effects.json`."""

    def __init__(self, name):
        heroes = json.loads((REPO / "data/heroes.json").read_text())["heroes"]
        found = [h for h in heroes if h["name"].lower() == name.lower()]
        if not found:
            sys.exit(f"unknown hero: {name}")
        data = found[0]
        self.name = data["name"]
        module = self.name.lower() + "_effects"
        effects = json.loads((REPO / "data/effects.json").read_text())
        self.cards = {}  # effect id -> (card name, tier, color, main action), in deck order
        for card in [*data["deck"], *([data["ultimate_card"]] if data["ultimate_card"] else [])]:
            self.cards[card["effect_id"]] = (card["name"], card["tier"], card["color"],
                                             card["primary_action"])
        for card in data.get("spells") or []:
            self.cards["spell:" + card["effect_id"]] = (card["name"], "spell", "", "")
        self.ultimate = data["ultimate_card"]["effect_id"] if data["ultimate_card"] else None
        self.overrides = {}  # effect id -> hooks it overrides and that are measured
        for table, prefix in ((effects["effects"], ""), (effects["spells"], "spell:")):
            for effect_id, info in table.items():
                if info["module"] == module:
                    key = prefix + effect_id
                    self.overrides[key] = [h for h in info["overrides"] if h in HOOKS]
                    if key == self.ultimate:
                        # The ultimate is passive: the engine never plays it, so the hooks of its
                        # steps do not run; what it does lives in the other cards (`ult ativa` item).
                        self.overrides[key] = [h for h in self.overrides[key] if h not in STEP_HOOKS]
                    self.cards.setdefault(key, (f"({effect_id}, no card)", "", "", ""))
        self.ids = [i for i in self.cards if i in self.overrides]


def ready_heroes():
    """The heroes marked ready in `src/effects/mod.rs` (`HEROES`, third column `true`)."""
    text = (REPO / "src/effects/mod.rs").read_text()
    modules = re.findall(r'\("(\w+_effects)",\s*&[\w:]+,\s*true\)', text)
    names = {h["name"].lower() + "_effects": h["name"]
             for h in json.loads((REPO / "data/heroes.json").read_text())["heroes"]}
    return [names[m] for m in modules]


def games_of(hero, paths=None, only_ready=True):
    """(file, game) of each recorded game in which the hero plays; one in memory at a time.

    Only the games in which every hero is ready (`only_ready`; the requested hero counts, even
    if not yet ready): those are the ones Rust redoes whole; in the others it stops at the first
    not ported effect.
    """
    paths = paths or sorted(p for p in TRACES.glob("*.jsonl.gz") if p.name != "setups.jsonl.gz")
    ready = {*ready_heroes(), hero.name} if only_ready else None  # today's hero may not be ready
    name = f'"{hero.name}"'
    for path in paths:
        with (gzip.open if str(path).endswith(".gz") else open)(path, "rt") as f:
            for line in f:
                # The game header comes first in the line: the rest is only read if the hero plays.
                if name not in line[:600]:
                    continue
                if ready is not None:
                    head = json.loads(line[len('{"game":'):line.index(',"decisions"')])
                    if not {*head["red"], *head["blue"]} <= ready:
                        continue
                yield Path(path).name, json.loads(line)


def game_hits(cov, hero):
    """(possible, hits, rehearsal) of a game: `(effect, kind, name)` items.

    Possible: what the effect's lists build and the hooks it overrides. Hits:
    how many times each item ran (may include items that only another game builds; `Report`
    filters by the universe). Rehearsal: the same for what only ran in the menu check.
    """
    possible, hits, probe = set(), collections.Counter(), collections.Counter()
    for effect in hero.ids:
        possible.update((effect, "hook", h) for h in hero.overrides[effect])
        possible.update((effect, "step", s) for s in cov["built"].get(effect, {}))
        possible.update((effect, "filter", f) for f in cov["built_filters"].get(effect, {}))
        for hook, n in cov["hooks"].get(effect, {}).items():
            if hook == "@ult":
                hits[ULT] += n
            else:
                possible.add((effect, "hook", hook))
                hits[(effect, "hook", hook)] += n
        for step, n in cov["ran"].get(effect, {}).items():
            hits[(effect, "step", step)] += n
        for flt, n in cov["ran_filters"].get(effect, {}).items():
            hits[(effect, "filter", flt)] += n
        for step, n in cov["probe"].get(effect, {}).items():
            probe[(effect, "step", step)] += n
    possible.add(ULT)
    return possible, hits, probe


class Report:
    """The hits of several games added up."""

    def __init__(self, hero):
        self.hero = hero
        self.games = 0
        self.without = []  # files without the `coverage` field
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
        # Only items of the universe enter: a step hit that this game does not build (it
        # came from another step) is not an item.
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
        w(f"\n{label}  [{meta}]  {'COMPLETE' if done else f'MISSING {len(lacking)} of {len(items)}'}\n")
        for item in lacking if only_missing else items:
            _, kind, what = item
            n = report.counts[item]
            note = ""
            if n == 0:
                note = "  <-- NEVER RAN"
                if report.probe[item]:
                    note += f" (only in the menu rehearsal: {report.probe[item]})"
            w(f"    {kind:6} {what}: {n}{note}\n")
    if report.counts[ULT] == 0 or not only_missing:
        w(f"\nultimate on (level 8): {report.counts[ULT]} hook calls with ult active"
          f"{'  <-- NEVER' if report.counts[ULT] == 0 else ''}\n")
    total = [i for i in report.universe if i != ULT]
    hit = [i for i in total if report.counts[i] > 0]
    done = [e for e in hero.ids if report.complete(e)]
    w(f"\n{hero.name}: {len(done)} of {len(hero.ids)} effects complete; "
      f"{len(hit)} of {len(total)} items (hook, step, filter) ran; "
      f"{report.games} games\n")


def summary(report):
    """The hero's numbers (for the report and for `gravar_cobertura.py`)."""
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
                    help="`.jsonl.gz` file (repeatable); the default is every fixture with the hero")
    ap.add_argument("--faltas", action="store_true", help="only what never ran")
    ap.add_argument("--todas", action="store_true",
                    help="includes the games with heroes not yet ready (the default only counts those "
                         "that Rust redoes whole)")
    a = ap.parse_args()
    hero = Hero(a.hero)
    report = Report(hero)
    files = collections.Counter()
    for file, game in games_of(hero, a.fixture, only_ready=not a.todas):
        files[file] += 1
        report.add(file, game)
    print(f"{hero.name}: " + (", ".join(f"{f} ({n})" for f, n in files.items()) or "no game"))
    if report.without:
        print("without the `coverage` field (re-record with regravar_fixtures.py --only <name>): "
              + ", ".join(report.without))
    if report.games:
        show(report, a.faltas)


if __name__ == "__main__":
    main()
