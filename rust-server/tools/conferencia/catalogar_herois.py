"""Hero catalog: what each `*_effects.py` of the reference uses, read by AST.

Standard library only (does not import the Python engine, does not run a game). Reads:
  - the reference (`--ref`, read-only): `src/goa2/scripts/*_effects.py`, the `*Step` classes
    (`engine/steps/*.py`), `*Filter` (`engine/filters*.py`) and the enums (`domain/models/*.py`);
  - `data/effects.json` (hooks each effect overrides, passives, auras) and
    `data/heroes.json` (cards, ultimate, spells, playtest), from this repository.

For each registered effect (`@register_effect`/`@register_spell_effect`) it gathers, following the
inheritance inside the file and the module's helper functions and classes: steps, filters,
enum members, arguments of each step/filter, functions imported from the engine and classes
defined in the hero's own file. "Already exists in Rust" is based on the ported heroes
(Arien and Brogan, `--done`): what they use was checked game by game.

Usage (from the root of this repository; plain python3, without the reference's venv):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  python3 tools/conferencia/catalogar_herois.py --ref $REF --out /tmp/catalogo.json   # everything, as JSON
  python3 tools/conferencia/catalogar_herois.py --ref $REF --hero Mortimer            # one hero's sheet
"""

import argparse
import ast
import collections
import json
import re
from pathlib import Path

# Arguments that do not change what the step does (text, whether it is mandatory, key bindings).
IGNORED_KW = {"prompt", "is_mandatory", "active_if_key", "skip_if_key", "number_labels", "label", "message"}
NON_EFFECT_SCRIPTS = {"check_card_items", "demo_step_engine", "migrate_shares", "playtest", "replay"}
ENUM_BASES = {"StrEnum", "Enum", "IntEnum"}


def parse(path):
    return ast.parse(Path(path).read_text(), filename=str(path))


# ---------------------------------------------------------------------------------------
# The reference: enums, steps, filters
# ---------------------------------------------------------------------------------------

def load_enums(ref):
    enums = {}
    for p in sorted((ref / "src/goa2/domain/models").glob("*.py")):
        for node in parse(p).body:
            if isinstance(node, ast.ClassDef) and any(getattr(b, "id", None) in ENUM_BASES for b in node.bases):
                enums[node.name] = [t.id for s in node.body if isinstance(s, ast.Assign)
                                    for t in s.targets if isinstance(t, ast.Name) and t.id.isupper()]
    return enums


def class_info(node, path, enums):
    """(file, line, base, code lines, enum members the body cites)."""
    members = sorted({f"{n.value.id}.{n.attr}" for n in ast.walk(node)
                      if isinstance(n, ast.Attribute) and isinstance(n.value, ast.Name)
                      and n.value.id in enums and n.attr in enums[n.value.id]})
    return (path.name, node.lineno, ast.unparse(node.bases[0]) if node.bases else "",
            node.end_lineno - node.lineno + 1, members)


def load_steps(ref, enums):
    out = {}
    for p in sorted((ref / "src/goa2/engine/steps").glob("*.py")):
        for node in parse(p).body:
            # `GameStep` is the base class (it appears only in type annotations), not a step in use.
            if isinstance(node, ast.ClassDef) and node.name.endswith("Step") and node.name != "GameStep":
                out[node.name] = class_info(node, p, enums)
    return out


def load_filters(ref, enums):
    out = {}
    for p in sorted((ref / "src/goa2/engine").glob("filters*.py")):
        for node in parse(p).body:
            if isinstance(node, ast.ClassDef) and node.name.endswith("Filter"):
                out[node.name] = class_info(node, p, enums)
    return out


# ---------------------------------------------------------------------------------------
# A hero file
# ---------------------------------------------------------------------------------------

class Usage:
    def __init__(self):
        self.steps = collections.Counter()
        self.filters = collections.Counter()
        self.enums = set()                 # "EffectType.PETRIFY"
        self.step_args = set()             # ("SelectStep", "target_type=TargetType.TOKEN") or ("MoveUnitStep", "range_val")
        self.engine = set()                # functions imported from goa2.engine.* / goa2.domain.*
        self.custom = set()                # classes defined in the file itself (the steps/filters of its own)
        self.helpers = set()               # module functions that are followed

    def merge(self, other):
        self.steps.update(other.steps)
        self.filters.update(other.filters)
        self.enums |= other.enums
        self.step_args |= other.step_args
        self.engine |= other.engine
        self.custom |= other.custom
        self.helpers |= other.helpers


class Module:
    def __init__(self, path, enums, steps, filters):
        self.path = Path(path)
        self.tree = parse(path)
        self.enums, self.steps, self.filters = enums, steps, filters
        self.classes = {n.name: n for n in self.tree.body if isinstance(n, ast.ClassDef)}
        self.funcs = {n.name: n for n in self.tree.body if isinstance(n, ast.FunctionDef)}
        self.imports = {}                  # name -> module
        for n in self.tree.body:
            if isinstance(n, ast.ImportFrom) and n.module:
                for a in n.names:
                    self.imports[a.asname or a.name] = n.module
        # `if TYPE_CHECKING:` also imports, but only for types: ignored on purpose.
        self.registered = {}               # effect id -> (class name, is a spell)
        for c in self.classes.values():
            for d in c.decorator_list:
                if isinstance(d, ast.Call) and getattr(d.func, "id", "") in ("register_effect", "register_spell_effect"):
                    self.registered[d.args[0].value] = (c.name, d.func.id == "register_spell_effect")

    def mro(self, cls):
        """Class and ancestors defined in this file, from the most specific to the most general."""
        out, todo = [], [cls]
        while todo:
            c = todo.pop(0)
            if c in out or c not in self.classes:
                continue
            out.append(c)
            todo += [b.id for b in self.classes[c].bases if isinstance(b, ast.Name)]
        return out

    def methods(self, cls):
        """Methods resolved through inheritance (the first in the order wins) and class attributes."""
        found, attrs = {}, []
        for c in self.mro(cls):
            for n in self.classes[c].body:
                if isinstance(n, ast.FunctionDef) and n.name not in found:
                    found[n.name] = n
                elif isinstance(n, (ast.Assign, ast.AnnAssign)):
                    attrs.append(n)
        return found, attrs

    def scan(self, nodes, usage, seen):
        for root in nodes:
            for n in ast.walk(root):
                if isinstance(n, ast.Call):
                    self.call(n, usage)
                if isinstance(n, ast.Attribute) and isinstance(n.value, ast.Name) and n.value.id in self.enums:
                    if n.attr in self.enums[n.value.id]:
                        usage.enums.add(f"{n.value.id}.{n.attr}")
                if isinstance(n, ast.Name):
                    self.name(n.id, usage, seen)

    def call(self, n, usage):
        f = n.func.id if isinstance(n.func, ast.Name) else None
        if f is None:
            return
        kind = "step" if f in self.steps else "filter" if f in self.filters else None
        if kind is None and f in self.classes and f.endswith(("Step", "Filter")):
            kind = "custom"
        if kind is None:
            return
        for kw in n.keywords:
            if kw.arg is None or kw.arg in IGNORED_KW:
                continue
            v = kw.value
            # An enum value enters the argument: `target_type=TargetType.TOKEN`.
            if isinstance(v, ast.Attribute) and isinstance(v.value, ast.Name) and v.value.id in self.enums:
                usage.step_args.add((f, f"{kw.arg}={v.value.id}.{v.attr}"))
            else:
                usage.step_args.add((f, kw.arg))

    def name(self, ident, usage, seen):
        if ident in self.steps:
            usage.steps[ident] += 1
        elif ident in self.filters:
            usage.filters[ident] += 1
        if ident in seen:
            return
        if ident in self.funcs:
            seen.add(ident)
            usage.helpers.add(ident)
            self.scan([self.funcs[ident]], usage, seen)
        elif ident in self.classes and ident in self._noneffect_classes():
            seen.add(ident)
            if ident.endswith(("Step", "Filter")) or self._is_piece(ident):
                usage.custom.add(ident)
            self.scan([self.classes[ident]], usage, seen)
        elif ident in self.imports and self.imports[ident].startswith(("goa2.engine", "goa2.domain")):
            mod = self.imports[ident]
            if not (ident in self.steps or ident in self.filters or ident in self.enums or ident[0].isupper()):
                usage.engine.add(f"{mod.split('.', 1)[1]}.{ident}")

    def _noneffect_classes(self):
        reg = {c for c, _ in self.registered.values()}
        return {c for c in self.classes if c not in reg}

    def _is_piece(self, ident):
        bases = {getattr(b, "id", "") for b in self.classes[ident].bases}
        return bool(bases & {"GameStep", "Filter", "ABC", "BaseModel"}) or any(b.endswith(("Step", "Filter")) for b in bases)

    def effect_usage(self, eid):
        cls, _ = self.registered[eid]
        methods, attrs = self.methods(cls)
        usage, seen = Usage(), set()
        self.scan(list(methods.values()) + attrs, usage, seen)
        return usage, sorted(methods), self.mro(cls)


def code_lines(path):
    """Code lines: without blanks, comments and docstrings."""
    text = Path(path).read_text()
    skip = set()
    for n in ast.walk(ast.parse(text)):
        if isinstance(n, (ast.Module, ast.ClassDef, ast.FunctionDef)) and n.body:
            f = n.body[0]
            if isinstance(f, ast.Expr) and isinstance(f.value, ast.Constant) and isinstance(f.value.value, str):
                skip.update(range(f.lineno, f.end_lineno + 1))
    return sum(1 for i, l in enumerate(text.splitlines(), 1) if l.strip() and not l.strip().startswith("#") and i not in skip)


def family_root(mod, cls):
    chain = mod.mro(cls)
    return chain[-1] if chain else cls


def scan_reference(ref, repo):
    enums = load_enums(ref)
    steps = load_steps(ref, enums)
    filters = load_filters(ref, enums)
    effects_json = json.loads((repo / "data/effects.json").read_text())
    heroes_json = {h["name"]: h for h in json.loads((repo / "data/heroes.json").read_text())["heroes"]}
    by_stem = {n.lower(): n for n in heroes_json}
    out = {"heroes": {}}
    for p in sorted((ref / "src/goa2/scripts").glob("*_effects.py")):
        if p.stem in NON_EFFECT_SCRIPTS:
            continue
        m = Module(p, enums, steps, filters)
        hero = by_stem[p.stem.removesuffix("_effects")]
        eids = list(m.registered)
        hj = heroes_json[hero]
        if True:
            hero_usage = Usage()
            effects = {}
            for eid in eids:
                usage, methods, mro = m.effect_usage(eid)
                hero_usage.merge(usage)
                info = (effects_json["spells"] if m.registered[eid][1] else effects_json["effects"]).get(eid, {})
                effects[eid] = {
                    "class": m.registered[eid][0], "spell": m.registered[eid][1], "mro": mro,
                    "family": family_root(m, m.registered[eid][0]), "methods": methods,
                    "hooks": info.get("overrides", []), "other_methods": info.get("other_methods", []),
                    "plays_two_cards": info.get("plays_two_cards", False),
                    "passives": [c["trigger"] for c in info.get("passive_configs", [])],
                    "stat_auras": len(info.get("stat_auras", [])), "movement_aura": bool(info.get("movement_aura")),
                    "steps": dict(usage.steps), "filters": dict(usage.filters), "enums": sorted(usage.enums),
                    "step_args": sorted(usage.step_args), "engine": sorted(usage.engine),
                    "custom": sorted(usage.custom),
                }
            cards = {c["effect_id"]: c for c in hj.get("deck", []) + [c for c in [hj.get("ultimate_card")] if c]
                     + (hj.get("spells") or [])}
            out["heroes"][hero] = {
                "file": p.name, "lines": len(p.read_text().splitlines()),
                "code_lines": code_lines(p), "effects": effects,
                "families": sorted({e["family"] for e in effects.values()}),
                "module_custom": sorted(c for c in m.classes if c not in {x for x, _ in m.registered.values()}
                                        and (c.endswith(("Step", "Filter")) or m._is_piece(c))),
                "cards": {e: {k: cards[e][k] for k in ("id", "name", "tier", "color", "initiative", "primary_action",
                                                       "effect_text") if k in cards[e]} for e in eids if e in cards},
                "ultimate": (hj.get("ultimate_card") or {}).get("effect_id"),
                "is_playtest": hj.get("is_playtest", False), "difficulty": hj.get("difficulty_stars"),
                "piece_supply": hj.get("piece_supply"),
            }
    out["step_defs"] = steps
    out["filter_defs"] = filters
    out["enums"] = enums
    return out


# ---------------------------------------------------------------------------------------
# The Rust: what already exists
# ---------------------------------------------------------------------------------------

# Variant of `steps::Step` -> Python class(es) it implements, when the name changes.
STEP_ALIAS = {
    "Select": ["SelectStep"], "AttackSequence": ["AttackSequenceStep"], "MoveUnitFull": ["MoveUnitStep"],
    "MoveUnit": ["MoveUnitStep"], "DiscardCardKey": ["DiscardCardStep"], "CreateEffect": ["CreateEffectStep"],
    "MayRepeatOnce": ["MayRepeatOnceStep"], "Clear": [], "FastTravelSequence": ["FastTravelSequenceStep"],
}


def rust_pieces(repo):
    src = (repo / "src/engine/steps/mod.rs").read_text()
    body = src.split("pub enum Step {", 1)[1].split("\n}\n", 1)[0]
    variants = re.findall(r"^    ([A-Z]\w*)\b", body, re.M)
    steps = set()
    for v in variants:
        steps |= set(STEP_ALIAS.get(v, [v + "Step"]))
    filt = (repo / "src/engine/filters/mod.rs").read_text()
    fbody = filt.split("pub enum Filter {", 1)[1].split("\n}\n", 1)[0]
    filters = {v + "Filter" for v in re.findall(r"^    ([A-Z]\w*)\b", fbody, re.M)}
    filters |= {"ObstacleFilter", "TeamFilter", "UnitTypeFilter", "RangeFilter", "OrFilter", "ImmunityFilter"}
    effect_types = collections.defaultdict(set)
    for p in sorted((repo / "src").rglob("*.rs")):
        for m in re.finditer(r"EffectType::(\w+)", p.read_text()):
            effect_types[m.group(1)].add(str(p.relative_to(repo)))
    return steps, filters, effect_types


def report(data, name, done=("Arien", "Brogan")):
    """A hero's sheet: what they use that Rust does not have yet, and with whom each piece is shared."""
    h = data["heroes"][name]
    rust_steps, rust_filters = set(data["rust"]["steps"]), set(data["rust"]["filters"])
    users = collections.defaultdict(set)
    for hero, hd in data["heroes"].items():
        if hero in done:
            continue
        for e in hd["effects"].values():
            for x in list(e["steps"]) + list(e["filters"]) + list(e["enums"]):
                users[x].add(hero)
    mine = collections.defaultdict(set)
    for eid, e in h["effects"].items():
        for x in list(e["steps"]) + list(e["filters"]) + list(e["enums"]):
            mine[x].add(eid)
    defs = {**data["step_defs"], **data["filter_defs"]}

    def line(x):
        others = sorted(users[x] - {name})
        where = f"{defs[x][0]}:{defs[x][1]} ({defs[x][3]} lines)" if x in defs else ""
        return f"  {x:38} {len(mine[x]):2} effects  {where}  " + (f"also: {', '.join(others)}" if others else "only them")

    print(f"{name}: {len(h['effects'])} effects, {h['lines']} lines ({h['file']}), ultimate {h['ultimate']}")
    print("Steps Rust does not have:")
    for x in sorted(x for x in mine if x.endswith("Step") and x not in rust_steps):
        print(line(x))
    print("Filters Rust does not have:")
    for x in sorted(x for x in mine if x.endswith("Filter") and x not in rust_filters):
        print(line(x))
    for kind in ("EffectType", "TokenType", "MarkerType", "RuneType", "PassiveTrigger"):
        xs = sorted(x for x in mine if x.startswith(kind + "."))
        if xs:
            print(f"{kind}:")
            for x in xs:
                print(line(x))
    hooks = collections.Counter(k for e in h["effects"].values() for k in e["hooks"])
    print("Overridden hooks:", dict(hooks))
    print("Passives:", sorted({t for e in h["effects"].values() for t in e["passives"]}))
    print("Per effect (steps; filters):")
    for eid, e in h["effects"].items():
        print(f"  {eid:28} {', '.join(sorted(e['steps']))}; {', '.join(sorted(e['filters']))}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--ref", required=True)
    ap.add_argument("--repo", default=".")
    ap.add_argument("--out", help="writes the full catalog (JSON)")
    ap.add_argument("--hero", help="prints a hero's sheet")
    a = ap.parse_args()
    ref, repo = Path(a.ref), Path(a.repo)
    data = scan_reference(ref, repo)
    steps, filters, effect_types = rust_pieces(repo)
    data["rust"] = {"steps": sorted(steps), "filters": sorted(filters),
                    "effect_types": {k: sorted(v) for k, v in effect_types.items()}}
    if a.out:
        Path(a.out).write_text(json.dumps(data, indent=1, sort_keys=True, default=list))
    n = sum(len(h["effects"]) for h in data["heroes"].values())
    print(len(data["heroes"]), "heroes,", n, "effects")
    if a.hero:
        report(data, a.hero)


if __name__ == "__main__":
    main()
