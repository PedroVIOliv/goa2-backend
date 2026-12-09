"""Inventory of the reference Python against Rust (part 1 of the sweep, `docs/varredura-python.md`).

Reads the reference's `src/goa2/` (through `ast`, and through Python itself for what only exists at run time:
the `Enum`s, the effect registry and FastAPI's OpenAPI) and this repo's Rust (`rust_index.py`) and
generates the report's tables, by subject:

  tipos     the rule `Enum`s: each value against the variant or the text in Rust
  efeitos   every registered `effect_id` (cards, items, spells, tokens) against Rust's arms
  api       REST routes (OpenAPI), WebSocket messages of the game and of the draft, `POST /games` fields
  simbolos  modules, classes and functions: owner in Rust, or the class (a) ported, (b) still to port,
            (c) left out on purpose, (d) dead in Python (the list of reasons is `julgamentos.py`)
  naoportado  the `not_ported!` of Rust: what still aborts
  versoes   the 12 rules versions of Python (`rules_version.py`): where each gate is read; Rust only plays the 12

Usage (from the repo root; needs the reference's Python, which has FastAPI and Pydantic):

  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/varredura/inventario.py \\
      --out /tmp/f15/tabelas.md --json /tmp/f15/inventario.json
  # only some subjects:  ... inventario.py tipos efeitos --out /tmp/f15/tabelas.md
  # update the report's body (between the marks <!-- varredura:inicio --> and <!-- varredura:fim -->):
  ... inventario.py --atualizar docs/varredura-python.md

With no subject argument, it runs all of them. What the script cannot decide on its own (a symbol with no pair
in Rust that is not dead) comes in as (b) "still to port", and the reviewer records the verdict in
`julgamentos.py`; the next round already comes out with it.
"""

import argparse
import ast
import collections
import importlib
import inspect
import json
import re
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import julgamentos  # noqa: E402
from rust_index import RustIndex, norm, routes  # noqa: E402

REPO = Path(__file__).resolve().parents[2]
REF = Path("/var/www/html/goa2/goa2-backend.wt/ludoroo-ai")
SRC = REF / "src"
GOA2 = SRC / "goa2"

TRIVIAL = re.compile(r"^(__\w+__|model_\w+|get_hero_id)$")


def md_table(head, rows):
    out = ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    for r in rows:
        out.append("| " + " | ".join(str(c).replace("|", "\\|").replace("\n", " ") for c in r) + " |")
    return "\n".join(out)


def camel(name):
    return "".join(p.capitalize() for p in name.lower().split("_"))


def strip_suffix(n):
    """`selectstep` -> `select`, `rangefilter` -> `range` (Rust drops the suffix)."""
    for suf in ("step", "filter"):
        if n.endswith(suf) and len(n) > len(suf):
            return n[:-len(suf)]
    return n


class Rust:
    """The index plus the queries that the sweep makes."""

    def __init__(self):
        self.idx = RustIndex(REPO)
        self.norm_code = {}
        for w, locs in self.idx.code_words.items():
            self.norm_code.setdefault(norm(w), (w, locs[0]))
        self.norm_comment = {}
        for w, locs in self.idx.comment_words.items():
            self.norm_comment.setdefault(norm(w), (w, locs[0]))

    def where_name(self, name, loose=True):
        """Finds a Python name in Rust: the exact word, or normalized (without `_`, without the suffix
        `Step`/`Filter`). Returns ('code'|'comment', 'file:line', word) or None."""
        for table, kind in ((self.idx.code_words, "code"), (self.idx.comment_words, "comment")):
            if table.get(name):
                f, n = table[name][0]
                return kind, f"{f}:{n}", name
        if not loose:
            return None
        cands = [norm(name), strip_suffix(norm(name))]
        for table, kind in ((self.norm_code, "code"), (self.norm_comment, "comment")):
            for c in cands:
                if c in table:
                    w, (f, n) = table[c]
                    return kind, f"{f}:{n}", w
        return None

    def variant_of(self, value_name):
        """Rust enum variant whose name matches (without `_`, without suffix)."""
        for c in (norm(value_name), strip_suffix(norm(value_name))):
            if self.idx.variants.get(c):
                e, f, n = self.idx.variants[c][0]
                return f"{e}::{c}", f"{f}:{n}"
        return None


# ---------------------------------------------------------------- closed types


def py_enums():
    """All of goa2's `Enum`s, with the members (name -> value), loaded for real."""
    import enum
    import pkgutil

    import goa2

    for m in pkgutil.walk_packages(goa2.__path__, "goa2."):
        if m.name.startswith("goa2.scripts.playtest"):
            continue
        try:
            importlib.import_module(m.name)
        except Exception:  # module that requires the server or the CLI
            pass
    found = {}

    def walk(cls):
        for sub in cls.__subclasses__():
            if sub.__module__.startswith("goa2."):
                found[(sub.__module__, sub.__name__)] = {k: v.value for k, v in sub.__members__.items()}
            walk(sub)

    walk(enum.Enum)
    return found


def classes_do_tipo():
    """`StepType.X` / `FilterType.X` -> name of the Python class that uses the value as `type`."""
    from goa2.engine import filters  # noqa: F401  (registers the classes)
    from goa2.engine.steps import GameStep
    from goa2.engine.filters_base import FilterCondition

    out = {}

    def walk(cls):
        for sub in cls.__subclasses__():
            f = sub.model_fields.get("type")
            if f is not None and f.default is not None and hasattr(f.default, "name"):
                out.setdefault((type(f.default).__name__, f.default.name), sub.__name__)
            walk(sub)

    walk(GameStep)
    walk(FilterCondition)
    return out


def tipos(rust):
    rows, details, data = [], [], []
    cls_of = classes_do_tipo()
    for (mod, name), members in sorted(py_enums().items(), key=lambda kv: (kv[0][1])):
        # Rust enums that have variants of this one: only the ones with at least 2 count (1 if the Python enum
        # has 2 values or fewer), so a loose variant of another enum does not count as a pair.
        per_enum = collections.defaultdict(set)
        for k, v in members.items():
            for cand in (k, str(v)):
                for c in (norm(cand), strip_suffix(norm(cand))):
                    for e, _, _ in rust.idx.variants.get(c, []):
                        per_enum[e].add(k)
        need = 1 if len(members) <= 2 else 2
        good = {e: ks for e, ks in per_enum.items() if len(ks) >= need}
        miss = []
        for k, v in members.items():
            lit = rust.idx.has_literal(str(v)) or rust.idx.has_literal(k)
            by_class = cls_of.get((name, k))
            if not (lit or any(k in ks for ks in good.values()) or (by_class and rust.where_name(by_class))):
                miss.append(k)
        best = ", ".join(f"`{e}` ({len(ks)})" for e, ks in sorted(good.items(), key=lambda kv: -len(kv[1]))[:3]) \
            or "text only"
        data.append({"enum": name, "module": mod, "members": len(members), "missing": miss})
        rows.append((f"`{name}`", f"`{mod.removeprefix('goa2.')}`", len(members), len(members) - len(miss),
                     best, len(miss)))
        if miss:
            details.append((name, miss, members))
    out = ["### Closed types (Python's `Enum`s)\n",
           "Each value is searched for in Rust as an `enum` variant (name without `_`, without the suffix `Step` or "
           "`Filter`) or as text between quotes (the value or the name). Whatever has neither is a "
           "finding, listed below with the classification.\n",
           md_table(["Enum", "Module", "Values", "With a pair", "Rust enum (values)", "Without a pair"], rows), ""]
    for name, miss, members in details:
        out.append(f"**`{name}` without a pair ({len(miss)}):** " + ", ".join(
            f"`{k}`" + (f" ({julgamentos.valor_enum(name, k)})" if julgamentos.valor_enum(name, k) else "")
            for k in miss) + "\n")
    return "\n".join(out), data


# ---------------------------------------------------------------- effects


def py_effects():
    from goa2.bootstrap import register_all_effects
    from goa2.engine.effects import CardEffect, CardEffectRegistry

    register_all_effects()
    base = {n for n, _ in inspect.getmembers(CardEffect, inspect.isfunction)}
    out = []
    for kind, table in (("card", CardEffectRegistry._effects), ("spell", CardEffectRegistry._spell_effects)):
        for eid, inst in table.items():
            cls = inst if inspect.isclass(inst) else type(inst)
            hooks = sorted(n for n, f in cls.__dict__.items()
                           if inspect.isfunction(f) and n in base and n != "__init__")
            extra = sorted(n for n, f in cls.__dict__.items()
                           if inspect.isfunction(f) and n not in base and not n.startswith("_"))
            out.append({"id": eid, "kind": kind, "class": cls.__name__,
                        "module": cls.__module__.removeprefix("goa2.scripts."), "hooks": hooks,
                        "extra": extra})
    return out


HOOK_TO_RUST = {
    "build_steps": "steps", "build_defense_steps": "defense_steps",
    "build_on_block_steps": "on_block_steps", "get_passive_steps": "passive_steps",
    "should_offer_passive": "should_offer_passive", "get_action_prevention_reason": "prevents_action",
    "on_ultimate_unlocked": "on_ultimate_unlocked",
}


def rust_arms(rust):
    """For each file `src/effects/<hero>.rs`: hook -> text of the hook function's body."""
    from rust_index import split_code_comments

    out = {}
    for rel, text in rust.idx.text.items():
        if not rel.startswith("src/effects/") or rel.endswith("mod.rs"):
            continue
        code = "\n".join(split_code_comments(text)[0])
        hooks = {}
        for m in re.finditer(r"\bfn (steps|defense_steps|on_block_steps|passive_steps|should_offer_passive|"
                             r"on_ultimate_unlocked|prevents_action)\s*\(", code):
            j = code.find("{", m.end())
            depth, k = 1, j + 1
            while k < len(code) and depth:
                depth += {"{": 1, "}": -1}.get(code[k], 0)
                k += 1
            hooks[m.group(1)] = code[j:k]
        hooks["_arquivo"] = code
        out[rel.split("/")[-1].removesuffix(".rs")] = hooks
    return out


def efeitos(rust):
    effs = py_effects()
    arms = rust_arms(rust)
    by_mod = collections.defaultdict(list)
    for e in effs:
        by_mod[e["module"]].append(e)
    rows, miss_rows, data = [], [], []
    for mod, lst in sorted(by_mod.items()):
        hero = mod.removesuffix("_effects")
        rs = arms.get(hero)
        alone = [e["id"] for e in lst if not rust.idx.literals.get(e["id"])]
        missing, loose = [], 0
        for e in lst:
            for h in e["hooks"] + (["on_ultimate_unlocked"] if "on_ultimate_unlocked" in e["extra"] else []):
                rh = HOOK_TO_RUST.get(h)
                if not rh:
                    continue
                lit = f'"{e["id"]}"'
                if rs is not None and lit in rs.get(rh, ""):
                    continue
                if rs is not None and lit in rs["_arquivo"] or (rs is None and rust.idx.literals.get(e["id"])):
                    loose += 1  # the id is in the hero's file, outside the hook's body (table, `if id !=`)
                    continue
                missing.append((e["id"], e["kind"], h))
        cls = julgamentos.classe_modulo(f"goa2/scripts/{mod}.py")
        data.append({"module": mod, "effects": len(lst), "ids_sem_texto": alone, "missing_hooks": len(missing),
                     "class": cls[0] if cls else ""})
        rows.append((f"`{mod}`", len(lst), sum(len(e["hooks"]) for e in lst), len(lst) - len(alone),
                     loose, len(missing), (cls[1] if cls else "")))
        for eid, kind, h in missing:
            miss_rows.append((f"`{mod}`", f"`{eid}`", kind, f"`{h}`", cls[0] if cls else "b", cls[1] if cls else ""))
    total = len(effs)
    out = ["### Card effects (the registered `effect_id`s)\n",
           f"{total} ids registered in Python (cards, items, spells and tokens; `CardEffectRegistry`). For "
           "each hook that the effect overrides (`build_steps`, `build_defense_steps`, "
           "`build_on_block_steps`, `get_passive_steps`, `should_offer_passive`, "
           "`get_action_prevention_reason`, `on_ultimate_unlocked`), the id is searched for as text in the body of the "
           "hook function in the hero's `HeroEffects`. \"Ids with text\" are the ids that appear as text "
           "in Rust; \"Hook outside the body\" counts the hooks whose id is in the hero's file but not in the "
           "function body (table of ids, `if id != ...`; the game check is what confirms it); "
           "\"No hook\" are the ones that do not appear anywhere.\n",
           md_table(["Module", "Effects", "Hooks (Py)", "Ids with text", "Hook outside the body", "No hook",
                     "Note"], rows), ""]
    if miss_rows:
        out += ["Hooks with no text at all in Rust:\n",
                md_table(["Module", "Effect", "Type", "Hook", "Class", "Note"], miss_rows[:300]), ""]
    return "\n".join(out), data


# ---------------------------------------------------------------- API


def ws_types(path):
    """Message types of a WebSocket handler: what arrives (compared with `msg_type` or
    `data.get("type")`) and what goes out (`{"type": "X", ...}`), through `ast`."""
    tree = ast.parse(path.read_text())
    came, went = set(), set()

    def is_msg_type(n):
        return (isinstance(n, ast.Name) and n.id == "msg_type") or (
            isinstance(n, ast.Call) and ast.unparse(n).replace("'", '"').startswith('data.get("type")'))

    consts = {}
    for n in tree.body:
        if isinstance(n, ast.Assign) and isinstance(n.targets[0], ast.Name):
            try:
                consts[n.targets[0].id] = {c.value for c in ast.walk(n.value)
                                           if isinstance(c, ast.Constant) and isinstance(c.value, str)}
            except Exception:
                pass
    for n in ast.walk(tree):
        if isinstance(n, ast.Compare) and is_msg_type(n.left):
            for c in n.comparators:
                came |= {k.value for k in ast.walk(c) if isinstance(k, ast.Constant) and isinstance(k.value, str)}
                if isinstance(c, ast.Name) and c.id in consts:
                    came |= consts[c.id]
        if isinstance(n, ast.Dict):
            for k, v in zip(n.keys, n.values):
                if isinstance(k, ast.Constant) and k.value == "type" and isinstance(v, ast.Constant) \
                        and isinstance(v.value, str) and re.fullmatch(r"[A-Z_]+", v.value):
                    went.add(v.value)
    came.discard("")
    return sorted(c for c in came if re.fullmatch(r"[A-Z_]+", c)), sorted(went)


def api(rust):
    import os

    os.environ["GOA2_REPLAY_API"] = "1"  # turns on the admin routes (replays, shares, reports)
    from goa2.server.app import create_app

    app = create_app()
    schema = app.openapi()
    rrs = routes(rust.idx)
    rs_set = {(m, re.sub(r"\{[^}]+\}", "{}", p)) for m, p, _ in rrs}
    rows, data = [], []
    for p, ops in sorted(schema["paths"].items()):
        for m in ops:
            key = (m.upper(), re.sub(r"\{[^}]+\}", "{}", p))
            owner = next((f for mm, pp, f in rrs if (mm, re.sub(r"\{[^}]+\}", "{}", pp)) == key), None)
            summ = ops[m].get("summary", "")
            rows.append((f"`{m.upper()} {p}`", summ, f"`{owner}`" if owner else "**missing**"))
            data.append({"route": f"{m.upper()} {p}", "rust": owner})
    wsr = [r for r in app.routes if r.__class__.__name__ == "APIWebSocketRoute"]
    for r in wsr:
        key = ("GET", re.sub(r"\{[^}]+\}", "{}", r.path))
        owner = next((f for mm, pp, f in rrs if (mm, re.sub(r"\{[^}]+\}", "{}", pp)) == key), None)
        rows.append((f"`WS {r.path}`", "WebSocket", f"`{owner}`" if owner else "**missing**"))
        data.append({"route": f"WS {r.path}", "rust": owner})
    py_keys = {(m.upper(), re.sub(r"\{[^}]+\}", "{}", pp)) for pp, ops in schema["paths"].items() for m in ops}
    py_keys |= {("GET", re.sub(r"\{[^}]+\}", "{}", r.path)) for r in wsr}
    extra = sorted(f"{m} {p}" for m, p in rs_set if (m, p) not in py_keys)
    out = ["### API: REST routes and WebSocket\n", "Python's routes come from `app.openapi()` and from FastAPI's "
           "WebSocket routes; Rust's, from axum's `.route(...)` (`server/src/lib.rs`).\n",
           md_table(["Route (Python)", "Summary", "Owner in Rust"], rows), ""]
    if extra:
        out += ["Routes only in Rust (no pair in Python): " + ", ".join(f"`{e}`" for e in extra) + "\n"]

    ws_rows = []
    for label, files in (("game", ("ws.py", "overrides.py")), ("draft", ("draft_ws.py",))):
        came, went = set(), set()
        for f in files:
            c, w = ws_types(GOA2 / "server" / f)
            came |= set(c)
            went |= set(w)
        came, went = sorted(came), sorted(went)
        for t in came:
            ws_rows.append((label, "client -> server", f"`{t}`", "ok" if rust.idx.has_literal(t) else "**missing**"))
        for t in went:
            ws_rows.append((label, "server -> client", f"`{t}`", "ok" if rust.idx.has_literal(t) else "**missing**"))
            data.append({"ws": label, "type": t, "rust": rust.idx.has_literal(t)})
    out += ["### API: WebSocket messages\n", "`type`s handled (`msg_type == ...`) and sent "
            "(`{\"type\": ...}`) in `server/ws.py` and `server/draft_ws.py`, searched for as text in Rust.\n",
            md_table(["Socket", "Direction", "Type", "Rust"], ws_rows), ""]

    # Fields of the POST /games and draft bodies
    from goa2.server import models as M

    body_rows = []
    for cls in (M.CreateGameRequest, M.CreateBotSpec, M.CreateDraftRequest, M.UpdateDraftSettingsRequest,
                M.JoinDraftRequest, M.SetTeamRequest, M.SetCaptainRequest, M.DraftActionRequest,
                M.ClaimHeroRequest, M.SubmitBugReportRequest, M.CommitCardRequest, M.SubmitInputRequest,
                M.GiveGoldRequest, M.ReadyRequest):
        for fname in cls.model_fields:
            ok = rust.idx.has_literal(fname) or bool(rust.idx.code_words.get(fname))
            body_rows.append((f"`{cls.__name__}`", f"`{fname}`", "ok" if ok else "**missing**"))
    out += ["### API: body fields\n", "Field of each request model, searched for as text or "
            "identifier in Rust (`server/src/`).\n", md_table(["Model", "Field", "Rust"], body_rows), ""]
    return "\n".join(out), data


# ---------------------------------------------------------------- symbols


def py_symbols():
    """Modules, classes and functions of `src/goa2/` (outside tests), through `ast`."""
    mods = {}
    for p in sorted(GOA2.rglob("*.py")):
        if "__pycache__" in p.parts:
            continue
        rel = str(p.relative_to(SRC))
        tree = ast.parse(p.read_text())
        syms = []

        def deco(n):
            return [ast.unparse(d).split("(")[0] for d in n.decorator_list]

        for n in tree.body:
            if isinstance(n, ast.ClassDef):
                bases = [ast.unparse(b) for b in n.bases]
                meths = [(m.name, m.lineno, (m.end_lineno or m.lineno) - m.lineno + 1, deco(m))
                         for m in n.body if isinstance(m, (ast.FunctionDef, ast.AsyncFunctionDef))]
                syms.append({"kind": "class", "name": n.name, "line": n.lineno, "bases": bases,
                             "deco": deco(n), "methods": meths,
                             "size": (n.end_lineno or n.lineno) - n.lineno + 1})
            elif isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef)):
                syms.append({"kind": "func", "name": n.name, "line": n.lineno, "deco": deco(n),
                             "size": (n.end_lineno or n.lineno) - n.lineno + 1})
        mods[rel] = {"symbols": syms, "lines": len(p.read_text().splitlines())}
    return mods


def py_references():
    """How many times each word appears in Python's code (`src/goa2` and `src/automata`, and apart from
    `tests/`), to find what nobody calls."""
    count_src, count_tests = collections.Counter(), collections.Counter()
    for base, counter in ((SRC, count_src), (REF / "tests", count_tests)):
        for p in base.rglob("*.py"):
            if "__pycache__" in p.parts:
                continue
            counter.update(re.findall(r"[A-Za-z_][A-Za-z0-9_]*", p.read_text()))
    return count_src, count_tests


def citations_for(rust, mods):
    """Rust files that cite each Python module (`steps/cards.py`, `goa2/engine/rules.py`...)."""
    owners = collections.defaultdict(collections.Counter)
    for cited, files in rust.idx.citations.items():
        tail = cited.removeprefix("goa2/").lstrip("/")
        for rel in mods:
            r = rel.removeprefix("goa2/")
            if r == tail or (r.endswith("/" + tail) and "/" in tail) or (
                    "/" not in tail and r.split("/")[-1] == tail and
                    len([m for m in mods if m.split("/")[-1] == tail]) == 1):
                for f in files:
                    owners[rel][f] += 1
    return owners


def executados(path):
    """(file, function) -> executed lines, from the JSON of `relatorio_cobertura.py`."""
    if not path:
        return {}
    # Minus 1: the `def` line runs when the module is imported, even if the body never runs.
    return {(f["file"], f["func"]): f["stmts"] - f["missing"] - 1 for f in json.loads(Path(path).read_text())["funcs"]}


def simbolos(rust):
    ran = executados(ARGS.cobertura)
    mods = py_symbols()
    refs_src, refs_tests = py_references()
    owners = citations_for(rust, mods)
    class_rust_files = {}
    rows_mod, detail = [], []
    totals = collections.Counter()
    for rel, info in mods.items():
        cls_counter = collections.Counter()
        mod_class = julgamentos.classe_modulo(rel)
        rows = []
        for s in info["symbols"]:
            name = s["name"]
            if any(d.startswith("register_") for d in s.get("deco", [])):
                continue  # a card effect: goes in the effects table, hook by hook
            hit = rust.where_name(name)
            if s["kind"] == "class":
                if hit:
                    class_rust_files[(rel, name)] = {hit[1].split(":")[0]}
                    fs = {f for f, _ in rust.idx.code_words.get(hit[2], [])} | {
                        f for f, _ in rust.idx.comment_words.get(hit[2], [])}
                    class_rust_files[(rel, name)] |= fs
            items = [(name, s["line"], s["size"], s["kind"], s.get("deco", []))]
            for m in s.get("methods", []):
                items.append((f"{name}.{m[0]}", m[1], m[2], "method", m[3]))
            for full, line, size, kind, deco in items:
                short = full.split(".")[-1]
                if kind == "method" and (TRIVIAL.match(short) or size <= 2):
                    continue
                if kind == "method":
                    cname = full.split(".")[0]
                    owner_files = class_rust_files.get((rel, cname), set())
                    hit_m = None
                    for f in owner_files:
                        if short in rust.idx.words_by_file.get(f, ()):
                            hit_m = ("code", f, short)
                            break
                    if not hit_m and len(short) >= 8 and "_" in short:
                        hit_m = rust.where_name(short, loose=False)
                    if not hit_m and short.startswith("_") and owner_files:
                        hit_m = ("code", sorted(owner_files)[0], "helper of a ported class")
                    if not hit_m and short.startswith("_apply_") and rust.idx.has_literal(short[7:]):
                        hit_m = ("code", "src/engine/overrides.rs", short[7:])
                    hit_s = hit_m
                else:
                    hit_s = rust.where_name(short)
                    if not hit_s and short.startswith("_apply_") and rust.idx.has_literal(short[7:]):
                        hit_s = ("code", "src/engine/overrides.rs", short[7:])
                    if not hit_s and name.endswith("Mixin") and owners.get(rel):
                        hit_s = ("comment", owners[rel].most_common(1)[0][0], "cited module")
                refs = refs_src[short] - (1 if kind != "method" or True else 0)
                dead = refs <= 0 and not deco and not short.startswith("test_")
                dead_tests = dead and refs_tests[short] > 0
                cls = julgamentos.classificar(rel, full, kind, bool(hit_s), dead, mod_class, size)
                if cls[0] == "b" and ran:
                    # Executed by some recording that Rust redoes: it is ported, it just has no identical name.
                    pre = full + "."
                    n = ran.get((rel, full), 0) + sum(v for (f, fn), v in ran.items() if f == rel and fn.startswith(pre))
                    if n > 0:
                        cls = ("a", "executed in the checked recordings (Rust redoes the game); no identical name in Rust")
                cls_counter[cls[0]] += 1
                totals[cls[0]] += 1
                rows.append((full, line, size, kind, cls[0], cls[1], hit_s, dead_tests))
        owner_files = ", ".join(f"`{f}` ({n})" for f, n in owners.get(rel, collections.Counter()).most_common(3))
        rows_mod.append((f"`{rel.removeprefix('goa2/')}`", info["lines"], len(rows), cls_counter["a"],
                         cls_counter["b"], cls_counter["c"], cls_counter["d"], owner_files or "-"))
        detail.append((rel, rows))

    out = ["### Modules, classes and functions of `src/goa2/`\n",
           "Each class, module function and method (apart from the trivial ones: `__x__`, `model_*` and those of up to 2 "
           "lines) is searched for in Rust: the exact word, or without `_`/without the suffix `Step`/`Filter`, in code "
           "or in a comment (Rust cites Python's name). A method with no unique name counts as ported if the "
           "name appears in a file that cites the class. Classes: **a** ported, **b** still to port, "
           "**c** left out on purpose, **d** dead code in Python (no reference in `src/`); the **c** and **d** "
           "ones carry the reason. \"Owner in Rust\" are the files that cite the module "
           "(in parentheses, how many citations).\n",
           md_table(["Module", "Lines", "Symbols", "a", "b", "c", "d", "Owner in Rust (citations)"], rows_mod),
           "",
           f"Total: a={totals['a']}, b={totals['b']}, c={totals['c']}, d={totals['d']}.\n"]
    out += ["#### Still to port (b) and dead (d), by module\n"]
    for rel, rows in detail:
        sel = [r for r in rows if r[4] in ("b", "d")]
        if not sel:
            continue
        out.append(f"**`{rel.removeprefix('goa2/')}`**\n")
        out.append(md_table(["Symbol", "Line", "Lines", "Class", "Note"],
                            [(f"`{r[0]}`", r[1], r[2], r[4], r[5] or "") for r in sel]))
        out.append("")
    return "\n".join(out), {"totals": dict(totals), "modules": {
        rel: [dict(zip(("name", "line", "size", "kind", "class", "note"), r[:6])) for r in rows]
        for rel, rows in detail}}


# ---------------------------------------------------------------- not_ported!


def naoportado(rust):
    rows = []
    for rel, text in rust.idx.text.items():
        text_lines = text.splitlines()
        for n, line in enumerate(text_lines, 1):
            if "not_ported!(" in line and "macro_rules" not in line and not line.lstrip().startswith(("//", "///", "//!")):
                msg = re.search(r'not_ported!\(\s*("(?:[^"\\]|\\.)*")?', line)
                text = msg.group(1) if msg else None
                if msg and not text:  # the message stays on the line below
                    nxt = re.match(r'\s*("(?:[^"\\]|\\.)*")', text_lines[n]) if n < len(text_lines) else None
                    text = nxt.group(1) if nxt else None
                shown = text or (line.strip() if not msg else "(next line)")
                rows.append((f"`{rel}:{n}`", shown, julgamentos.veredito_nao_portado(shown)))
    out = ["### `not_ported!` in Rust\n", f"{len(rows)} points that still abort the game (the `not_ported!` "
           "is what is left to port; the server isolates the game).\n",
           md_table(["Place", "Message", "Who validates beforehand, or how to get there"], rows), ""]
    return "\n".join(out), [{"at": r[0], "msg": r[1], "why": r[2]} for r in rows]


# ---------------------------------------------------------------- rules_version


def versoes(rust):
    """Each constant of `domain/rules_version.py` and the places where the engine reads it."""
    gates = {}
    for n, line in enumerate((GOA2 / "domain/rules_version.py").read_text().splitlines(), 1):
        m = re.match(r"^([A-Z_]+) = (\d+)(?:\s*#\s*(.*))?$", line)
        if m:
            gates[m.group(1)] = (int(m.group(2)), m.group(3) or "")
    uses = collections.defaultdict(list)
    for path in sorted(GOA2.rglob("*.py")):
        rel = str(path.relative_to(GOA2))
        if rel == "domain/rules_version.py":
            continue
        for n, line in enumerate(path.read_text().splitlines(), 1):
            if "rules_version" not in line and not any(g in line for g in gates):
                continue
            for g in gates:
                if re.search(rf"\b{g}\b", line) and "import" not in line:
                    uses[g].append(f"`{rel}:{n}`")
    rows = [(f"`{g}`", v, why, ", ".join(uses[g][:4]) + (f" (+{len(uses[g]) - 4})" if len(uses[g]) > 4 else "") or "-")
            for g, (v, why) in sorted(gates.items(), key=lambda kv: kv[1][0])]
    supported = re.search(r"RULES_VERSION: u\d+ = (\d+)", rust.idx.text.get("src/engine/replay.rs", ""))
    out = ["### Python rules versions\n",
           f"Python carries the rules version in the log (`rules_version`) and keeps the path of each old version; Rust "
           f"only plays `{supported.group(1) if supported else '?'}` (`ReplayError::Rules` for the others). A log "
           "recorded in a lower version does not open in Rust.\n",
           md_table(["Gate", "Version", "What changes (Python's comment)", "Where it is read"], rows), ""]
    return "\n".join(out), [{"gate": r[0], "version": r[2]} for r in rows]


SECTIONS = {"tipos": tipos, "efeitos": efeitos, "api": api, "simbolos": simbolos, "naoportado": naoportado,
            "versoes": versoes}


ARGS = None


def main():
    global ARGS
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--cobertura", type=Path, help="JSON of relatorio_cobertura.py: what the recordings executed "
                    "becomes (a) instead of (b)")
    ap.add_argument("assuntos", nargs="*", choices=[*SECTIONS, []], default=[])
    ap.add_argument("--out", type=Path)
    ap.add_argument("--json", type=Path)
    ap.add_argument("--atualizar", type=Path, help="replaces the stretch between the varredura:inicio and fim marks")
    a = ap.parse_args()
    ARGS = a
    rust = Rust()
    names = a.assuntos or list(SECTIONS)
    text, data = [], {}
    for n in names:
        t, d = SECTIONS[n](rust)
        text.append(t)
        data[n] = d
        print(f"{n}: ok", file=sys.stderr)
    body = "\n".join(text)
    if a.out:
        a.out.write_text(body)
    if a.json:
        a.json.write_text(json.dumps(data, indent=1, ensure_ascii=False))
    if a.atualizar:
        doc = a.atualizar.read_text()
        start, end = "<!-- varredura:inicio -->", "<!-- varredura:fim -->"
        i, j = doc.index(start) + len(start), doc.index(end)
        a.atualizar.write_text(doc[:i] + "\n" + body + "\n" + doc[j:])
    if not (a.out or a.json or a.atualizar):
        print(body)


if __name__ == "__main__":
    main()
