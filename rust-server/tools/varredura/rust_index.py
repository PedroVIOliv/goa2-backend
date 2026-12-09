"""Index of the Rust code for the sweep: words (in code and in comments), text literals,
`enum` variants and axum routes. No dependency outside the standard library.

It is imported by `inventario.py`; it runs on its own only to check the index:
  python3 tools/varredura/rust_index.py
"""

import re
from collections import defaultdict
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
WORD = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
STRING = re.compile(r'"((?:[^"\\]|\\.)*)"')
RAW = re.compile(r'r(#+)"(.*?)"\1', re.S)


def split_code_comments(text):
    """Splits the text into (code, comments), each one with the lines in place (the rest blank).

    Understands `//`, `/* */`, texts with `"..."` and `r#"..."#`. The text literals stay in the code.
    """
    code, comm = [], []
    i, n, line_c, line_m = 0, len(text), [], []

    def newline():
        code.append("".join(line_c))
        comm.append("".join(line_m))
        line_c.clear()
        line_m.clear()

    while i < n:
        ch = text[i]
        two = text[i:i + 2]
        if two == "//":
            j = text.find("\n", i)
            j = n if j < 0 else j
            line_m.append(text[i:j])
            line_c.append(" " * (j - i))
            i = j
        elif two == "/*":
            depth, j = 1, i + 2
            while j < n and depth:
                if text[j:j + 2] == "/*":
                    depth, j = depth + 1, j + 2
                elif text[j:j + 2] == "*/":
                    depth, j = depth - 1, j + 2
                else:
                    j += 1
            for part in text[i:j].split("\n")[:-1]:
                line_m.append(part)
                newline()
            line_m.append(text[i:j].split("\n")[-1])
            i = j
        elif ch == '"' or (ch == "r" and re.match(r'r#*"', text[i:i + 8])):
            m = re.match(r'r(#*)"', text[i:i + 8])
            if m:
                end = '"' + m.group(1)
                j = text.find(end, i + len(m.group(0)))
                j = n if j < 0 else j + len(end)
            else:
                j = i + 1
                while j < n and text[j] != '"':
                    j += 2 if text[j] == "\\" else 1
                j += 1
            chunk = text[i:j]
            parts = chunk.split("\n")
            for part in parts[:-1]:
                line_c.append(part)
                newline()
            line_c.append(parts[-1])
            i = j
        elif ch == "'" and re.match(r"'(\\.|[^\\'])'", text[i:i + 4]):
            m = re.match(r"'(\\.|[^\\'])'", text[i:i + 4])
            line_c.append(m.group(0))
            i += len(m.group(0))
        elif ch == "\n":
            newline()
            i += 1
        else:
            line_c.append(ch)
            i += 1
    newline()
    return code, comm


def norm(name):
    """`FORCE_DISCARD_OR_DEFEAT`, `ForceDiscardOrDefeat`, `force_discard_or_defeat` -> igual."""
    return name.replace("_", "").lower()


class RustIndex:
    def __init__(self, repo=REPO):
        self.repo = repo
        self.files = sorted(p for d in ("src", "server/src") for p in (repo / d).rglob("*.rs"))
        self.code_words = defaultdict(list)     # word -> [(file, line)] in code
        self.comment_words = defaultdict(list)  # word -> [(file, line)] in comments
        self.literals = defaultdict(list)       # literal text -> [(file, line)]
        self.variants = defaultdict(list)       # norm(variant) -> [(enum, file, line)]
        self.enums = {}                         # enum -> (file, [variants])
        self.words_by_file = {}
        self.citations = defaultdict(set)       # cited .py path -> {files}
        self.text = {}
        for path in self.files:
            rel = str(path.relative_to(repo))
            text = path.read_text()
            self.text[rel] = text
            code, comm = split_code_comments(text)
            words = set()
            for n, (c, m) in enumerate(zip(code, comm), 1):
                for w in WORD.findall(c):
                    self.code_words[w].append((rel, n))
                    words.add(w)
                for lit in STRING.findall(c):
                    self.literals[lit].append((rel, n))
                for w in WORD.findall(m):
                    self.comment_words[w].append((rel, n))
                    words.add(w)
            self.words_by_file[rel] = words
            # hand-written JSON in an `r#"..."#` (`r#""type":"STATE_UPDATE","#`): the inner quotes
            # misalign the `STRING` above, so the quoted texts of the content come in separately.
            for m in RAW.finditer(text):
                line = text.count("\n", 0, m.start()) + 1
                for lit in STRING.findall(m.group(2)):
                    self.literals[lit].append((rel, line))
            for m in re.finditer(r"[\w/]*\.py\b", "\n".join(comm)):
                self.citations[m.group(0)].add(rel)
            self._enums(rel, "\n".join(code))
            if rel.endswith("domain/wire.rs"):
                self._macro_variants(rel, code)

    def _enums(self, rel, code):
        for m in re.finditer(r"\benum\s+(\w+)[^{]*\{", code):
            depth, j = 1, m.end()
            while j < len(code) and depth:
                depth += {"{": 1, "}": -1}.get(code[j], 0)
                j += 1
            body, variants, d, cur = code[m.end():j - 1], [], 0, ""
            for ch in body:
                if ch in "({[":
                    d += 1
                elif ch in ")}]":
                    d -= 1
                if d == 0 and ch == ",":
                    variants.append(cur)
                    cur = ""
                else:
                    cur += ch
            variants.append(cur)
            names = []
            for v in variants:
                v = re.sub(r"#\[[^\]]*\]", "", v).strip()
                mm = re.match(r"(\w+)", v)
                if mm:
                    names.append(mm.group(1))
            line = code[:m.start()].count("\n") + 1
            self.enums[m.group(1)] = (rel, names)
            for v in names:
                self.variants[norm(v)].append((m.group(1), rel, line))

    def _macro_variants(self, rel, code):
        """`event_types! { UnitMoved = "UNIT_MOVED", ... }` (the enum comes out of a macro)."""
        text = "\n".join(code)
        names = re.findall(r"^\s*(\w+)\s*=\s*\"[A-Z_]+\",", text, re.M)
        if names:
            self.enums["EventType"] = (rel, names)
            for v in names:
                self.variants[norm(v)].append(("EventType", rel, 0))

    def has_literal(self, text):
        return bool(self.literals.get(text))

    def first(self, word):
        """Where the word appears: the first in code, otherwise the first in a comment."""
        for table, kind in ((self.code_words, "code"), (self.comment_words, "comment")):
            if table.get(word):
                f, n = table[word][0]
                return f"{f}:{n}", kind
        return None, None


def routes(index):
    """The axum routes: [(method, path, handler)] read from the `.route("/x", get(h).post(h2))`.

    The handler is the function's path (`rest::heroes`); the file comes from the module's `use` (`server/src/<m>.rs`).
    """
    out = []
    for rel, text in index.text.items():
        code = "\n".join(split_code_comments(text)[0])
        for m in re.finditer(r"\.route\(\s*\"([^\"]+)\"\s*,((?:[^()]|\((?:[^()]|\([^()]*\))*\))*)\)", code):
            for meth, handler in re.findall(r"\b(get|post|put|patch|delete)\(\s*([\w:]+)", m.group(2)):
                mod = handler.split("::")[0]
                f = f"server/src/{mod}.rs" if f"server/src/{mod}.rs" in index.text else rel
                out.append((meth.upper(), m.group(1), f"{f} ({handler})"))
    return out


if __name__ == "__main__":
    idx = RustIndex()
    print(len(idx.files), "files;", len(idx.enums), "enums;", len(idx.code_words), "code words")
    print(sorted(idx.enums["EventType"][1])[:5], len(idx.enums["EventType"][1]))
    print(len(routes(idx)), "rotas")
