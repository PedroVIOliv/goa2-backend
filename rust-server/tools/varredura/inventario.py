"""Inventário do Python de referência contra o Rust (parte 1 da varredura, `docs/varredura-python.md`).

Lê o `src/goa2/` da referência (por `ast`, e pelo próprio Python para o que só existe em execução:
os `Enum`, o registro de efeitos e o OpenAPI do FastAPI) e o Rust deste repo (`rust_index.py`) e
gera as tabelas do relatório, por assunto:

  tipos     os `Enum` de regra: cada valor contra a variante ou o texto no Rust
  efeitos   todo `effect_id` registrado (cartas, itens, feitiços, fichas) contra os braços do Rust
  api       rotas REST (OpenAPI), mensagens do WebSocket da partida e do draft, campos do `POST /games`
  simbolos  módulos, classes e funções: dono no Rust, ou a classe (a) portado, (b) falta portar,
            (c) fora de propósito, (d) morto no Python (a lista de motivos é `julgamentos.py`)
  naoportado  os `not_ported!` do Rust: o que ainda aborta
  versoes   as 12 versões de regra do Python (`rules_version.py`): onde cada porta é lida; o Rust só joga a 12

Uso (da raiz do repo; precisa do Python da referência, que tem FastAPI e Pydantic):

  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/varredura/inventario.py \\
      --out /tmp/f15/tabelas.md --json /tmp/f15/inventario.json
  # só alguns assuntos:  ... inventario.py tipos efeitos --out /tmp/f15/tabelas.md
  # atualizar o corpo do relatório (entre as marcas <!-- varredura:inicio --> e <!-- varredura:fim -->):
  ... inventario.py --atualizar docs/varredura-python.md

Sem argumento de assunto, roda todos. O que o script não sabe decidir sozinho (um símbolo sem par
no Rust que não é morto) entra como (b) "falta portar", e quem revisa grava o veredito em
`julgamentos.py`; a próxima rodada já sai com ele.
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
    """`selectstep` -> `select`, `rangefilter` -> `range` (o Rust tira o sufixo)."""
    for suf in ("step", "filter"):
        if n.endswith(suf) and len(n) > len(suf):
            return n[:-len(suf)]
    return n


class Rust:
    """O índice mais as consultas que a varredura faz."""

    def __init__(self):
        self.idx = RustIndex(REPO)
        self.norm_code = {}
        for w, locs in self.idx.code_words.items():
            self.norm_code.setdefault(norm(w), (w, locs[0]))
        self.norm_comment = {}
        for w, locs in self.idx.comment_words.items():
            self.norm_comment.setdefault(norm(w), (w, locs[0]))

    def where_name(self, name, loose=True):
        """Acha um nome do Python no Rust: a palavra exata, ou normalizada (sem `_`, sem o sufixo
        `Step`/`Filter`). Devolve ('código'|'comentário', 'arquivo:linha', palavra) ou None."""
        for table, kind in ((self.idx.code_words, "código"), (self.idx.comment_words, "comentário")):
            if table.get(name):
                f, n = table[name][0]
                return kind, f"{f}:{n}", name
        if not loose:
            return None
        cands = [norm(name), strip_suffix(norm(name))]
        for table, kind in ((self.norm_code, "código"), (self.norm_comment, "comentário")):
            for c in cands:
                if c in table:
                    w, (f, n) = table[c]
                    return kind, f"{f}:{n}", w
        return None

    def variant_of(self, value_name):
        """Variante de enum no Rust cujo nome bate (sem `_`, sem sufixo)."""
        for c in (norm(value_name), strip_suffix(norm(value_name))):
            if self.idx.variants.get(c):
                e, f, n = self.idx.variants[c][0]
                return f"{e}::{c}", f"{f}:{n}"
        return None


# ---------------------------------------------------------------- tipos fechados


def py_enums():
    """Todos os `Enum` do goa2, com os membros (nome -> valor), carregados de verdade."""
    import enum
    import pkgutil

    import goa2

    for m in pkgutil.walk_packages(goa2.__path__, "goa2."):
        if m.name.startswith("goa2.scripts.playtest"):
            continue
        try:
            importlib.import_module(m.name)
        except Exception:  # módulo que exige o servidor ou a CLI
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
    """`StepType.X` / `FilterType.X` -> nome da classe do Python que usa o valor como `type`."""
    from goa2.engine import filters  # noqa: F401  (registra as classes)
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
        # Enums do Rust que têm variantes deste: só valem os com pelo menos 2 (1 se o enum do Python
        # tem 2 valores ou menos), para uma variante solta de outro enum não contar como par.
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
            or "só em texto"
        data.append({"enum": name, "module": mod, "members": len(members), "missing": miss})
        rows.append((f"`{name}`", f"`{mod.removeprefix('goa2.')}`", len(members), len(members) - len(miss),
                     best, len(miss)))
        if miss:
            details.append((name, miss, members))
    out = ["### Tipos fechados (os `Enum` do Python)\n",
           "Cada valor é procurado no Rust como variante de `enum` (nome sem `_`, sem o sufixo `Step` ou "
           "`Filter`) ou como texto entre aspas (o valor ou o nome). Quem não tem nenhum dos dois é um "
           "achado, listado abaixo com a classificação.\n",
           md_table(["Enum", "Módulo", "Valores", "Com par", "Enum Rust (valores)", "Sem par"], rows), ""]
    for name, miss, members in details:
        out.append(f"**`{name}` sem par ({len(miss)}):** " + ", ".join(
            f"`{k}`" + (f" ({julgamentos.valor_enum(name, k)})" if julgamentos.valor_enum(name, k) else "")
            for k in miss) + "\n")
    return "\n".join(out), data


# ---------------------------------------------------------------- efeitos


def py_effects():
    from goa2.bootstrap import register_all_effects
    from goa2.engine.effects import CardEffect, CardEffectRegistry

    register_all_effects()
    base = {n for n, _ in inspect.getmembers(CardEffect, inspect.isfunction)}
    out = []
    for kind, table in (("carta", CardEffectRegistry._effects), ("feitiço", CardEffectRegistry._spell_effects)):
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
    """Para cada arquivo `src/effects/<herói>.rs`: gancho -> texto do corpo da função do gancho."""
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
                    loose += 1  # o id está no arquivo do herói, fora do corpo do gancho (tabela, `if id !=`)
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
    out = ["### Efeitos de carta (os `effect_id` registrados)\n",
           f"{total} ids registrados no Python (cartas, itens, feitiços e fichas; `CardEffectRegistry`). Para "
           "cada gancho que o efeito sobrescreve (`build_steps`, `build_defense_steps`, "
           "`build_on_block_steps`, `get_passive_steps`, `should_offer_passive`, "
           "`get_action_prevention_reason`, `on_ultimate_unlocked`), procura-se o id como texto no corpo da "
           "função do gancho no `HeroEffects` do herói. \"Ids com texto\" são os ids que aparecem como texto "
           "no Rust; \"Gancho fora do corpo\" conta os ganchos cujo id está no arquivo do herói mas não no "
           "corpo da função (tabela de ids, `if id != ...`; a conferência das partidas é quem confirma); "
           "\"Sem gancho\" são os que não aparecem em lugar nenhum.\n",
           md_table(["Módulo", "Efeitos", "Ganchos (Py)", "Ids com texto", "Gancho fora do corpo", "Sem gancho",
                     "Nota"], rows), ""]
    if miss_rows:
        out += ["Ganchos sem nenhum texto no Rust:\n",
                md_table(["Módulo", "Efeito", "Tipo", "Gancho", "Classe", "Nota"], miss_rows[:300]), ""]
    return "\n".join(out), data


# ---------------------------------------------------------------- API


def ws_types(path):
    """Tipos de mensagem de um tratador de WebSocket: o que chega (comparado com `msg_type` ou
    `data.get("type")`) e o que sai (`{"type": "X", ...}`), por `ast`."""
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

    os.environ["GOA2_REPLAY_API"] = "1"  # liga as rotas de administração (replays, shares, relatórios)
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
            rows.append((f"`{m.upper()} {p}`", summ, f"`{owner}`" if owner else "**falta**"))
            data.append({"route": f"{m.upper()} {p}", "rust": owner})
    wsr = [r for r in app.routes if r.__class__.__name__ == "APIWebSocketRoute"]
    for r in wsr:
        key = ("GET", re.sub(r"\{[^}]+\}", "{}", r.path))
        owner = next((f for mm, pp, f in rrs if (mm, re.sub(r"\{[^}]+\}", "{}", pp)) == key), None)
        rows.append((f"`WS {r.path}`", "WebSocket", f"`{owner}`" if owner else "**falta**"))
        data.append({"route": f"WS {r.path}", "rust": owner})
    py_keys = {(m.upper(), re.sub(r"\{[^}]+\}", "{}", pp)) for pp, ops in schema["paths"].items() for m in ops}
    py_keys |= {("GET", re.sub(r"\{[^}]+\}", "{}", r.path)) for r in wsr}
    extra = sorted(f"{m} {p}" for m, p in rs_set if (m, p) not in py_keys)
    out = ["### API: rotas REST e WebSocket\n", "As rotas do Python vêm do `app.openapi()` e das rotas de "
           "WebSocket do FastAPI; as do Rust, dos `.route(...)` do axum (`server/src/lib.rs`).\n",
           md_table(["Rota (Python)", "Resumo", "Dono no Rust"], rows), ""]
    if extra:
        out += ["Rotas só do Rust (sem par no Python): " + ", ".join(f"`{e}`" for e in extra) + "\n"]

    ws_rows = []
    for label, files in (("partida", ("ws.py", "overrides.py")), ("draft", ("draft_ws.py",))):
        came, went = set(), set()
        for f in files:
            c, w = ws_types(GOA2 / "server" / f)
            came |= set(c)
            went |= set(w)
        came, went = sorted(came), sorted(went)
        for t in came:
            ws_rows.append((label, "cliente -> servidor", f"`{t}`", "ok" if rust.idx.has_literal(t) else "**falta**"))
        for t in went:
            ws_rows.append((label, "servidor -> cliente", f"`{t}`", "ok" if rust.idx.has_literal(t) else "**falta**"))
            data.append({"ws": label, "type": t, "rust": rust.idx.has_literal(t)})
    out += ["### API: mensagens do WebSocket\n", "Tipos de `type` tratados (`msg_type == ...`) e enviados "
            "(`{\"type\": ...}`) em `server/ws.py` e `server/draft_ws.py`, procurados como texto no Rust.\n",
            md_table(["Socket", "Sentido", "Tipo", "Rust"], ws_rows), ""]

    # Campos dos corpos de POST /games e do draft
    from goa2.server import models as M

    body_rows = []
    for cls in (M.CreateGameRequest, M.CreateBotSpec, M.CreateDraftRequest, M.UpdateDraftSettingsRequest,
                M.JoinDraftRequest, M.SetTeamRequest, M.SetCaptainRequest, M.DraftActionRequest,
                M.ClaimHeroRequest, M.SubmitBugReportRequest, M.CommitCardRequest, M.SubmitInputRequest,
                M.GiveGoldRequest, M.ReadyRequest):
        for fname in cls.model_fields:
            ok = rust.idx.has_literal(fname) or bool(rust.idx.code_words.get(fname))
            body_rows.append((f"`{cls.__name__}`", f"`{fname}`", "ok" if ok else "**falta**"))
    out += ["### API: campos dos corpos\n", "Campo de cada modelo de pedido, procurado como texto ou "
            "identificador no Rust (`server/src/`).\n", md_table(["Modelo", "Campo", "Rust"], body_rows), ""]
    return "\n".join(out), data


# ---------------------------------------------------------------- símbolos


def py_symbols():
    """Módulos, classes e funções de `src/goa2/` (fora de testes), por `ast`."""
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
    """Quantas vezes cada palavra aparece no código do Python (`src/goa2` e `src/automata`, e à
    parte `tests/`), para achar o que ninguém chama."""
    count_src, count_tests = collections.Counter(), collections.Counter()
    for base, counter in ((SRC, count_src), (REF / "tests", count_tests)):
        for p in base.rglob("*.py"):
            if "__pycache__" in p.parts:
                continue
            counter.update(re.findall(r"[A-Za-z_][A-Za-z0-9_]*", p.read_text()))
    return count_src, count_tests


def citations_for(rust, mods):
    """Arquivos Rust que citam cada módulo Python (`steps/cards.py`, `goa2/engine/rules.py`...)."""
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
    """(arquivo, função) -> linhas executadas, do JSON de `relatorio_cobertura.py`."""
    if not path:
        return {}
    # Menos 1: a linha do `def` roda ao importar o módulo, mesmo que o corpo nunca rode.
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
                continue  # um efeito de carta: vai na tabela de efeitos, gancho a gancho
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
                            hit_m = ("código", f, short)
                            break
                    if not hit_m and len(short) >= 8 and "_" in short:
                        hit_m = rust.where_name(short, loose=False)
                    if not hit_m and short.startswith("_") and owner_files:
                        hit_m = ("código", sorted(owner_files)[0], "auxiliar de classe portada")
                    if not hit_m and short.startswith("_apply_") and rust.idx.has_literal(short[7:]):
                        hit_m = ("código", "src/engine/overrides.rs", short[7:])
                    hit_s = hit_m
                else:
                    hit_s = rust.where_name(short)
                    if not hit_s and short.startswith("_apply_") and rust.idx.has_literal(short[7:]):
                        hit_s = ("código", "src/engine/overrides.rs", short[7:])
                    if not hit_s and name.endswith("Mixin") and owners.get(rel):
                        hit_s = ("comentário", owners[rel].most_common(1)[0][0], "módulo citado")
                refs = refs_src[short] - (1 if kind != "method" or True else 0)
                dead = refs <= 0 and not deco and not short.startswith("test_")
                dead_tests = dead and refs_tests[short] > 0
                cls = julgamentos.classificar(rel, full, kind, bool(hit_s), dead, mod_class, size)
                if cls[0] == "b" and ran:
                    # Executado por alguma gravação que o Rust refaz: está portado, só não tem nome igual.
                    pre = full + "."
                    n = ran.get((rel, full), 0) + sum(v for (f, fn), v in ran.items() if f == rel and fn.startswith(pre))
                    if n > 0:
                        cls = ("a", "executado nas gravações conferidas (o Rust refaz a partida); sem nome igual no Rust")
                cls_counter[cls[0]] += 1
                totals[cls[0]] += 1
                rows.append((full, line, size, kind, cls[0], cls[1], hit_s, dead_tests))
        owner_files = ", ".join(f"`{f}` ({n})" for f, n in owners.get(rel, collections.Counter()).most_common(3))
        rows_mod.append((f"`{rel.removeprefix('goa2/')}`", info["lines"], len(rows), cls_counter["a"],
                         cls_counter["b"], cls_counter["c"], cls_counter["d"], owner_files or "-"))
        detail.append((rel, rows))

    out = ["### Módulos, classes e funções de `src/goa2/`\n",
           "Cada classe, função de módulo e método (fora os triviais: `__x__`, `model_*` e os de até 2 "
           "linhas) é procurado no Rust: a palavra exata, ou sem `_`/sem o sufixo `Step`/`Filter`, em código "
           "ou em comentário (o Rust cita o nome do Python). Método sem nome único conta como portado se o "
           "nome aparece num arquivo que cita a classe. Classes: **a** portado, **b** falta portar, "
           "**c** fora de propósito, **d** código morto no Python (nenhuma referência em `src/`); as do tipo "
           "**c** e **d** levam o motivo. \"Dono no Rust\" são os arquivos que citam o módulo "
           "(entre parênteses, quantas citações).\n",
           md_table(["Módulo", "Linhas", "Símbolos", "a", "b", "c", "d", "Dono no Rust (citações)"], rows_mod),
           "",
           f"Total: a={totals['a']}, b={totals['b']}, c={totals['c']}, d={totals['d']}.\n"]
    out += ["#### Falta portar (b) e morto (d), por módulo\n"]
    for rel, rows in detail:
        sel = [r for r in rows if r[4] in ("b", "d")]
        if not sel:
            continue
        out.append(f"**`{rel.removeprefix('goa2/')}`**\n")
        out.append(md_table(["Símbolo", "Linha", "Linhas", "Classe", "Nota"],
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
                if msg and not text:  # a mensagem fica na linha de baixo
                    nxt = re.match(r'\s*("(?:[^"\\]|\\.)*")', text_lines[n]) if n < len(text_lines) else None
                    text = nxt.group(1) if nxt else None
                shown = text or (line.strip() if not msg else "(próxima linha)")
                rows.append((f"`{rel}:{n}`", shown, julgamentos.veredito_nao_portado(shown)))
    out = ["### `not_ported!` no Rust\n", f"{len(rows)} pontos que ainda abortam a partida (o `not_ported!` "
           "é o que falta portar; o servidor isola a partida).\n",
           md_table(["Local", "Mensagem", "Quem valida antes, ou como se chega lá"], rows), ""]
    return "\n".join(out), [{"at": r[0], "msg": r[1], "why": r[2]} for r in rows]


# ---------------------------------------------------------------- rules_version


def versoes(rust):
    """Cada constante de `domain/rules_version.py` e os lugares onde o motor a lê."""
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
    out = ["### Versões de regra do Python\n",
           f"O Python carrega a versão de regra no log (`rules_version`) e mantém o caminho de cada versão antiga; o Rust "
           f"só joga a `{supported.group(1) if supported else '?'}` (`ReplayError::Rules` para as outras). Um log "
           "gravado em versão menor não abre no Rust.\n",
           md_table(["Porta", "Versão", "O que muda (comentário do Python)", "Onde é lida"], rows), ""]
    return "\n".join(out), [{"gate": r[0], "version": r[2]} for r in rows]


SECTIONS = {"tipos": tipos, "efeitos": efeitos, "api": api, "simbolos": simbolos, "naoportado": naoportado,
            "versoes": versoes}


ARGS = None


def main():
    global ARGS
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--cobertura", type=Path, help="JSON do relatorio_cobertura.py: o que as gravações executaram "
                    "vira (a) em vez de (b)")
    ap.add_argument("assuntos", nargs="*", choices=[*SECTIONS, []], default=[])
    ap.add_argument("--out", type=Path)
    ap.add_argument("--json", type=Path)
    ap.add_argument("--atualizar", type=Path, help="troca o trecho entre as marcas varredura:inicio e fim")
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
