"""Catálogo dos heróis: o que cada `*_effects.py` da referência usa, lido por AST.

Só biblioteca padrão (não importa o motor Python, não roda partida). Lê:
  - a referência (`--ref`, só leitura): `src/goa2/scripts/*_effects.py`, as classes `*Step`
    (`engine/steps/*.py`), `*Filter` (`engine/filters*.py`) e os enums (`domain/models/*.py`);
  - `data/effects.json` (ganchos que cada efeito sobrescreve, passivas, auras) e
    `data/heroes.json` (cartas, ultimate, magias, playtest), deste repositório.

Para cada efeito registrado (`@register_effect`/`@register_spell_effect`) junta, seguindo a
herança dentro do arquivo e as funções e classes auxiliares do módulo: passos, filtros,
membros de enum, argumentos de cada passo/filtro, funções importadas do motor e classes
definidas no próprio arquivo do herói. "Já existe no Rust" é a base dos heróis portados
(Arien e Brogan, `--done`): o que eles usam foi conferido partida a partida.

Uso (da raiz deste repositório; python3 puro, sem o venv da referência):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  python3 tools/conferencia/catalogar_herois.py --ref $REF --out /tmp/catalogo.json   # tudo, em JSON
  python3 tools/conferencia/catalogar_herois.py --ref $REF --hero Mortimer            # ficha de um herói
"""

import argparse
import ast
import collections
import json
import re
from pathlib import Path

# Argumentos que não mudam o que o passo faz (texto, obrigatoriedade, ligação de chaves).
IGNORED_KW = {"prompt", "is_mandatory", "active_if_key", "skip_if_key", "number_labels", "label", "message"}
NON_EFFECT_SCRIPTS = {"check_card_items", "demo_step_engine", "migrate_shares", "playtest", "replay"}
ENUM_BASES = {"StrEnum", "Enum", "IntEnum"}


def parse(path):
    return ast.parse(Path(path).read_text(), filename=str(path))


# ---------------------------------------------------------------------------------------
# A referência: enums, passos, filtros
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
    """(arquivo, linha, base, linhas de código, membros de enum que o corpo cita)."""
    members = sorted({f"{n.value.id}.{n.attr}" for n in ast.walk(node)
                      if isinstance(n, ast.Attribute) and isinstance(n.value, ast.Name)
                      and n.value.id in enums and n.attr in enums[n.value.id]})
    return (path.name, node.lineno, ast.unparse(node.bases[0]) if node.bases else "",
            node.end_lineno - node.lineno + 1, members)


def load_steps(ref, enums):
    out = {}
    for p in sorted((ref / "src/goa2/engine/steps").glob("*.py")):
        for node in parse(p).body:
            # `GameStep` é a classe-base (aparece só em anotações de tipo), não um passo usado.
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
# Um arquivo de herói
# ---------------------------------------------------------------------------------------

class Usage:
    def __init__(self):
        self.steps = collections.Counter()
        self.filters = collections.Counter()
        self.enums = set()                 # "EffectType.PETRIFY"
        self.step_args = set()             # ("SelectStep", "target_type=TargetType.TOKEN") ou ("MoveUnitStep", "range_val")
        self.engine = set()                # funções importadas de goa2.engine.* / goa2.domain.*
        self.custom = set()                # classes definidas no próprio arquivo (passos/filtros próprios)
        self.helpers = set()               # funções do módulo seguidas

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
        self.imports = {}                  # nome -> módulo
        for n in self.tree.body:
            if isinstance(n, ast.ImportFrom) and n.module:
                for a in n.names:
                    self.imports[a.asname or a.name] = n.module
        # `if TYPE_CHECKING:` também importa, mas só para tipos: ignorado de propósito.
        self.registered = {}               # id do efeito -> (nome da classe, é magia)
        for c in self.classes.values():
            for d in c.decorator_list:
                if isinstance(d, ast.Call) and getattr(d.func, "id", "") in ("register_effect", "register_spell_effect"):
                    self.registered[d.args[0].value] = (c.name, d.func.id == "register_spell_effect")

    def mro(self, cls):
        """Classe e ancestrais definidos neste arquivo, do mais específico ao mais geral."""
        out, todo = [], [cls]
        while todo:
            c = todo.pop(0)
            if c in out or c not in self.classes:
                continue
            out.append(c)
            todo += [b.id for b in self.classes[c].bases if isinstance(b, ast.Name)]
        return out

    def methods(self, cls):
        """Métodos resolvidos pela herança (o primeiro da ordem vence) e atributos de classe."""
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
            # Valor de enum entra no argumento: `target_type=TargetType.TOKEN`.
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
    """Linhas de código: sem vazias, comentários e docstrings."""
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
# O Rust: o que já existe
# ---------------------------------------------------------------------------------------

# Variante de `steps::Step` -> classe(s) Python que ela implementa, quando o nome muda.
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
    """Ficha de um herói: o que ele usa que o Rust ainda não tem, e com quem divide cada peça."""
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
        where = f"{defs[x][0]}:{defs[x][1]} ({defs[x][3]} linhas)" if x in defs else ""
        return f"  {x:38} {len(mine[x]):2} efeitos  {where}  " + (f"também: {', '.join(others)}" if others else "só ele")

    print(f"{name}: {len(h['effects'])} efeitos, {h['lines']} linhas ({h['file']}), ultimate {h['ultimate']}")
    print("Passos que o Rust não tem:")
    for x in sorted(x for x in mine if x.endswith("Step") and x not in rust_steps):
        print(line(x))
    print("Filtros que o Rust não tem:")
    for x in sorted(x for x in mine if x.endswith("Filter") and x not in rust_filters):
        print(line(x))
    for kind in ("EffectType", "TokenType", "MarkerType", "RuneType", "PassiveTrigger"):
        xs = sorted(x for x in mine if x.startswith(kind + "."))
        if xs:
            print(f"{kind}:")
            for x in xs:
                print(line(x))
    hooks = collections.Counter(k for e in h["effects"].values() for k in e["hooks"])
    print("Ganchos sobrescritos:", dict(hooks))
    print("Passivas:", sorted({t for e in h["effects"].values() for t in e["passives"]}))
    print("Por efeito (passos; filtros):")
    for eid, e in h["effects"].items():
        print(f"  {eid:28} {', '.join(sorted(e['steps']))}; {', '.join(sorted(e['filters']))}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--ref", required=True)
    ap.add_argument("--repo", default=".")
    ap.add_argument("--out", help="grava o catálogo completo (JSON)")
    ap.add_argument("--hero", help="imprime a ficha de um herói")
    a = ap.parse_args()
    ref, repo = Path(a.ref), Path(a.repo)
    data = scan_reference(ref, repo)
    steps, filters, effect_types = rust_pieces(repo)
    data["rust"] = {"steps": sorted(steps), "filters": sorted(filters),
                    "effect_types": {k: sorted(v) for k, v in effect_types.items()}}
    if a.out:
        Path(a.out).write_text(json.dumps(data, indent=1, sort_keys=True, default=list))
    n = sum(len(h["effects"]) for h in data["heroes"].values())
    print(len(data["heroes"]), "heróis,", n, "efeitos")
    if a.hero:
        report(data, a.hero)


if __name__ == "__main__":
    main()
