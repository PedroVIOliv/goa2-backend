"""Relatório das linhas de regra do Python que nenhuma gravação executou (parte 2 da varredura).

Junta os dados do `coverage.py` que `cobertura_partidas.py` e `cobertura_servidor.py` deixaram em
`<work>/cov/` e, para cada função de `src/goa2/` em área de regra (`engine/`, `domain/`, `scripts/`
dos heróis, `server/`, `draft/`), conta as linhas não executadas e dá a cada bloco uma classe:

  1  regra alcançável que nunca foi exercitada: precisa de partida ou teste novo
  2  beta (Cordelia): fora de propósito até sair oficialmente
  3  defesa ou código morto (só `raise`, `return` vazio, log; ou nenhuma referência em `src/`)
  4  só de ferramenta ou de IA (referenciado só por `automata/`, `scripts/playtest` etc.)

A classe de uma função vem, nesta ordem, de `julgamentos.NAO_COBERTO` (veredito escrito à mão, com o
motivo ou o jeito de alcançar), do módulo (`julgamentos.classe_cobertura_modulo`) e de regras
automáticas (bloco só de defesa; função sem referência). O que sobra é a classe `1?`: candidata a
classe 1, ainda sem veredito (revisar e gravar em `julgamentos.py`).

Uso (da raiz do repo, com o Python da referência, que tem o `coverage`):

  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  W=/home/jonathan/.claude/jobs/fb16804f/tmp/f15
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/varredura/relatorio_cobertura.py \\
      --work $W --out $W/cobertura.md --json $W/cobertura.json
  # --combinar refaz o `.coverage` único a partir dos arquivos paralelos (mantém os originais)
  # --atualizar docs/varredura-python.md troca o trecho entre <!-- cobertura:inicio --> e <!-- cobertura:fim -->
"""

import argparse
import ast
import collections
import json
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import julgamentos  # noqa: E402

REF = Path("/var/www/html/goa2/goa2-backend.wt/ludoroo-ai")
SRC = REF / "src"
GOA2 = SRC / "goa2"
AREAS = ("engine/", "domain/", "scripts/", "server/", "draft/")
SKIP_FILES = {"goa2/scripts/playtest.py", "goa2/scripts/replay.py", "goa2/scripts/demo_step_engine.py",
              "goa2/scripts/check_card_items.py", "goa2/scripts/migrate_shares.py"}
DEFENSIVE = (ast.Raise, ast.Pass, ast.Continue, ast.Break, ast.Assert)


def combine(work, rc):
    out = work / "junto"
    out.mkdir(exist_ok=True)
    for f in out.glob(".coverage*"):
        f.unlink()
    subprocess.run([sys.executable, "-m", "coverage", "combine", "--keep", f"--rcfile={rc}",
                    f"--data-file={out}/.coverage", str(work / "cov")], check=True,
                   stdout=subprocess.DEVNULL)
    return out / ".coverage"


def py_files():
    for p in sorted(GOA2.rglob("*.py")):
        rel = str(p.relative_to(SRC))
        r = rel.removeprefix("goa2/")
        if "__pycache__" in p.parts or rel in SKIP_FILES:
            continue
        if r.startswith(AREAS) and not r.startswith("data/"):
            yield p, rel


class FileMap:
    """Funções (com o intervalo de linhas) e que tipo de comando está em cada linha."""

    def __init__(self, path):
        self.tree = ast.parse(path.read_text())
        self.funcs = []  # (inicio, fim, nome qualificado)
        self.stmt_at = {}
        self.excluded = set()
        self._walk(self.tree, [])
        self.legacy = self._legacy_lines()

    def _legacy_lines(self):
        """Linhas que só rodam com `rules_version` abaixo da 12 (`if state.rules_version < X:` ou o `else` de
        `>= X`): o Rust só joga a 12 e as gravações do Python também, então nenhuma chega a elas."""
        lines = set()
        for node in ast.walk(self.tree):
            if not isinstance(node, ast.If):
                continue
            test = node.test
            if not (isinstance(test, ast.Compare) and len(test.ops) == 1
                    and "rules_version" in ast.unparse(test.left)):
                continue
            op = test.ops[0]
            if isinstance(op, (ast.Lt, ast.LtE)):
                dead = node.body  # `rules_version < X` é falso na 12
            elif isinstance(op, (ast.Gt, ast.GtE)):
                dead = node.orelse  # `rules_version >= X` é verdadeiro na 12
            else:
                continue
            for stmt in dead:
                lines.update(range(stmt.lineno, stmt.end_lineno + 1))
        return lines

    def _walk(self, node, stack):
        for child in ast.iter_child_nodes(node):
            if isinstance(child, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                name = ".".join([*stack, child.name])
                if not isinstance(child, ast.ClassDef):
                    self.funcs.append((child.lineno, child.end_lineno, name))
                self._walk(child, [*stack, child.name] if isinstance(child, ast.ClassDef) else stack + [child.name])
                continue
            if isinstance(child, ast.If) and "TYPE_CHECKING" in ast.unparse(child.test):
                for sub in ast.walk(child):
                    if hasattr(sub, "lineno"):
                        self.excluded.add(sub.lineno)
            if isinstance(child, ast.stmt):
                self.stmt_at.setdefault(child.lineno, child)
            self._walk(child, stack)

    def func_of(self, line):
        best = None
        for a, b, name in self.funcs:
            if a <= line <= b and (best is None or a >= best[0]):
                best = (a, b, name)
        return best[2] if best else "<módulo>"

    def defensive(self, line):
        s = self.stmt_at.get(line)
        if s is None:
            return False
        if isinstance(s, DEFENSIVE):
            return True
        if isinstance(s, ast.Return):
            v = s.value
            if v is None or isinstance(v, ast.Constant):
                return True
            if isinstance(v, (ast.List, ast.Dict, ast.Tuple, ast.Set)) and not getattr(v, "elts", getattr(v, "keys", [1])):
                return True
            return ast.unparse(v) in ("StepResult(is_finished=True)", "[]", "{}")
        if isinstance(s, (ast.Import, ast.ImportFrom)):
            return True  # importação preguiçosa dentro da função: não é regra
        if isinstance(s, ast.Assign):
            # `context[chave] = 0` / `[]` / `None` antes de sair: o valor padrão da saída, não regra.
            v = s.value
            empty = isinstance(v, ast.Constant) or (isinstance(v, (ast.List, ast.Dict, ast.Tuple, ast.Set))
                                                   and not getattr(v, "elts", getattr(v, "keys", [1])))
            return empty and all(isinstance(t, ast.Subscript) and ast.unparse(t.value).startswith("context")
                                 for t in s.targets)
        if isinstance(s, ast.Expr):
            txt = ast.unparse(s.value)
            return isinstance(s.value, ast.Constant) or txt.startswith(("logger.", "logging.", "print(", "log("))
        return False


def refs_in_src():
    """Palavra -> quantas vezes aparece em `src/goa2` e em `src/automata`."""
    goa, aut = collections.Counter(), collections.Counter()
    for base, c in ((GOA2, goa), (SRC / "automata", aut)):
        for p in base.rglob("*.py"):
            if "__pycache__" not in p.parts:
                c.update(re.findall(r"[A-Za-z_][A-Za-z0-9_]*", p.read_text()))
    return goa, aut


def ranges(lines):
    out, start, prev = [], None, None
    for n in sorted(lines):
        if start is None:
            start = prev = n
        elif n == prev + 1:
            prev = n
        else:
            out.append((start, prev))
            start = prev = n
    if start is not None:
        out.append((start, prev))
    return ",".join(f"{a}" if a == b else f"{a}-{b}" for a, b in out)


def analyse(data_file, rc):
    import coverage

    cov = coverage.Coverage(data_file=str(data_file), config_file=str(rc))
    cov.load()
    goa, aut = refs_in_src()
    funcs = []
    for path, rel in py_files():
        fm = FileMap(path)
        try:
            _, stmts, _, missing, _ = cov.analysis2(str(path))
        except Exception as exc:  # arquivo sem fonte legível
            print(f"sem análise: {rel}: {exc}", file=sys.stderr)
            continue
        stmts = [n for n in stmts if n not in fm.excluded]
        missing = [n for n in missing if n not in fm.excluded]
        by_func = collections.defaultdict(lambda: [0, []])
        body_lines = collections.defaultdict(list)
        starts = {name: a for a, _, name in fm.funcs}
        for n in stmts:
            by_func[fm.func_of(n)][0] += 1
            if n != starts.get(fm.func_of(n)):
                body_lines[fm.func_of(n)].append(n)  # fora a linha do `def`, que roda ao importar
        for n in missing:
            by_func[fm.func_of(n)][1].append(n)
        for name, (total, miss) in by_func.items():
            if not miss and not total:
                continue
            short = name.split(".")[-1]
            legacy = sum(n in fm.legacy for n in miss)
            defensive = sum(fm.defensive(n) and n not in fm.legacy for n in miss)
            decos = []
            for a, b, fname in fm.funcs:
                if fname == name:
                    node = fm.stmt_at.get(a)
                    decos = [ast.unparse(d).split("(")[0] for d in getattr(node, "decorator_list", [])]
            refs_goa = goa[short] - 1
            refs_aut = aut[short]
            funcs.append({
                "file": rel, "func": name, "stmts": total, "missing": len(miss), "defensive": defensive, "legacy": legacy,
                "lines": ranges(miss), "refs_goa2": refs_goa, "refs_automata": refs_aut, "decos": decos,
                "all_missing": bool(body_lines[name]) and all(n in set(miss) for n in body_lines[name]),
            })
    return funcs


def classify(f):
    key = f"{f['file']}::{f['func']}"
    v = julgamentos.NAO_COBERTO.get(key)
    if v:
        return v
    mod = julgamentos.classe_cobertura_modulo(f["file"])
    if mod:
        return mod
    if f["missing"] and f["defensive"] + f["legacy"] == f["missing"]:
        return ("3", "só defesa (`raise`, retorno vazio, log) ou porta de versão antiga")
    short = f["func"].split(".")[-1]
    if re.fullmatch(r"__\w+__", short):
        return ("3", "método especial de utilidade")
    if f["all_missing"] and f["refs_goa2"] <= 0 and not f["decos"]:
        if f["refs_automata"] > 0:
            return ("4", "só `automata/` (IA) chama")
        return ("3", "nenhuma referência em `src/`: código morto")
    for pat, cls, why in julgamentos.PADROES_COBERTURA:
        if re.search(pat, key):
            return (cls, why)
    return ("1?", "")


def build(funcs):
    rows = collections.defaultdict(lambda: collections.Counter())
    detail = collections.defaultdict(list)
    total = collections.Counter()
    for f in funcs:
        cls, why = classify(f)
        f["class"], f["why"] = cls, why
        area = f["file"].removeprefix("goa2/").split("/")[0]
        mod = f["file"].removeprefix("goa2/")
        # Numa função candidata a classe 1, a linha que só sai, loga ou zera a saída é defesa (3).
        guard = f["defensive"] + f["legacy"] if cls in ("1?", "1") else 0
        total["L"] += f["legacy"]
        rows[mod]["stmts"] += f["stmts"]
        rows[mod]["covered"] += f["stmts"] - f["missing"]
        rows[mod][cls] += f["missing"] - guard
        rows[mod]["3"] += guard
        total["stmts"] += f["stmts"]
        total["covered"] += f["stmts"] - f["missing"]
        total[cls] += f["missing"] - guard
        total["3"] += guard
        f["real"] = f["missing"] - guard
        total["area:" + area + ":stmts"] += f["stmts"]
        total["area:" + area + ":missing"] += f["missing"]
        if f["missing"]:
            detail[cls].append(f)
    return rows, detail, total


def md_table(head, rows):
    out = ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    for r in rows:
        out.append("| " + " | ".join(str(c).replace("|", "\\|") for c in r) + " |")
    return "\n".join(out)


def render(rows, detail, total):
    classes = ("1", "1?", "2", "3", "4")
    miss = sum(total[c] for c in classes)
    out = ["### Cobertura das linhas de regra (`coverage.py`)\n",
           f"Linhas de regra (comandos executáveis em `engine/`, `domain/`, `scripts/` dos heróis, `server/` e "
           f"`draft/`): **{total['stmts']}**. Executadas por alguma gravação: **{total['covered']}** "
           f"({100 * total['covered'] / max(1, total['stmts']):.1f}%). Não executadas: **{miss}**.\n",
           md_table(["Classe", "Linhas", "O que é"], [
               ("1", total["1"], "regra alcançável, sem prova: nunca foi exercitada (precisa de partida, teste ou sonda nova)"),
               ("1?", total["1?"], "candidata a 1, sem veredito ainda (deve ser 0)"),
               ("2", total["2"], "beta (Cordelia)"),
               ("3", total["3"], "guarda, código morto ou inalcançável na versão 12"),
               ("4", total["4"], "só de ferramenta ou de IA"),
           ]), ""]
    areas = sorted({k.split(":")[1] for k in total if k.startswith("area:")})
    out += ["Por área:\n", md_table(["Área", "Linhas", "Não executadas", "%"], [
        (f"`{a}/`", total[f"area:{a}:stmts"], total[f"area:{a}:missing"],
         f"{100 * total[f'area:{a}:missing'] / max(1, total[f'area:{a}:stmts']):.1f}") for a in areas]), ""]
    out += ["Por módulo (só os com linha não executada):\n"]
    mrows = []
    for mod, c in sorted(rows.items(), key=lambda kv: -sum(kv[1][k] for k in classes)):
        m = sum(c[k] for k in classes)
        if m:
            mrows.append((f"`{mod}`", c["stmts"], c["covered"], c["1"], c["1?"], c["2"], c["3"], c["4"]))
    out += [md_table(["Módulo", "Linhas", "Executadas", "1", "1?", "2", "3", "4"], mrows), ""]
    for cls, title in (("1", "Classe 1: regra alcançável nunca exercitada"),
                       ("1?", "Classe 1?: candidatas sem veredito"),
                       ("2", "Classe 2: beta"),
                       ("3", "Classe 3: guarda, código morto ou inalcançável na versão 12"),
                       ("4", "Classe 4: ferramenta ou IA")):
        shown = (lambda f: f.get("real", f["missing"])) if cls in ("1", "1?") else (lambda f: f["missing"])
        fs = sorted(detail.get(cls, []), key=lambda f: -shown(f))
        if not fs:
            continue
        limit = 150 if cls in ("1", "1?") else 60
        out += [f"#### {title}\n", f"{len(fs)} funções, {sum(shown(f) for f in fs)} linhas"
                + (" (fora as linhas de defesa de cada uma, contadas na classe 3)" if cls in ("1", "1?") else "") + ".\n",
                md_table(["Função", "Não exec./total", "Linhas", "Nota"], [
                    (f"`{f['file'].removeprefix('goa2/')}::{f['func']}`", f"{shown(f)}/{f['stmts']}",
                     f["lines"][:90] + ("..." if len(f["lines"]) > 90 else ""), f["why"]) for f in fs[:limit]]), ""]
        if len(fs) > limit:
            out.append(f"(mais {len(fs) - limit} funções menores, no JSON)\n")
    return "\n".join(out)


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--work", type=Path, required=True)
    ap.add_argument("--combinar", action="store_true")
    ap.add_argument("--out", type=Path)
    ap.add_argument("--json", type=Path)
    ap.add_argument("--atualizar", type=Path)
    a = ap.parse_args()
    rc = a.work / "coveragerc"
    data = a.work / "junto" / ".coverage"
    if a.combinar or not data.exists():
        data = combine(a.work, rc)
    funcs = analyse(data, rc)
    rows, detail, total = build(funcs)
    text = render(rows, detail, total)
    if a.out:
        a.out.write_text(text)
    if a.json:
        a.json.write_text(json.dumps({"total": dict(total), "funcs": funcs}, indent=1, ensure_ascii=False))
    if a.atualizar:
        doc = a.atualizar.read_text()
        i = doc.index("<!-- cobertura:inicio -->") + len("<!-- cobertura:inicio -->")
        j = doc.index("<!-- cobertura:fim -->")
        a.atualizar.write_text(doc[:i] + "\n" + text + "\n" + doc[j:])
    if not (a.out or a.json or a.atualizar):
        print(text)
    print({k: v for k, v in total.items() if not k.startswith("area:")}, file=sys.stderr)


if __name__ == "__main__":
    main()
