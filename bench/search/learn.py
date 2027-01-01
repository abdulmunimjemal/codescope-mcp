#!/usr/bin/env python3
"""Which words of a question stand for which words of a name: learned from doc comments and the names under them.

    learn.py OUT PROJECT...

The first sentence of a doc comment says in words what the name says in code. Over many projects that
tells that `create` is often `make` or `new` (IBM's model 1, as for translating between languages).
OUT gets lines "asked name:weight ...", all as stems. No text of the projects is kept, only these pairs."""
import ast, collections, math, os, re, sys

ENDS = [("izations", "iz"), ("ization", "iz"), ("ations", ""), ("ation", ""), ("ators", ""), ("ator", ""), ("ating", ""), ("ated", ""),
        ("ates", ""), ("ate", ""), ("ions", ""), ("ion", ""), ("ings", ""), ("ing", ""), ("ies", "y"), ("ied", "y"), ("ers", ""), ("er", ""),
        ("ors", ""), ("or", ""), ("ed", ""), ("es", ""), ("s", ""), ("e", "")]


def stem(w):
    """The same as `stem` in src/find.rs."""
    s = w.lower()
    for end, to in ENDS:
        if len(s) >= len(end) + 3 and s.endswith(end) and not (end == "s" and s.endswith("ss")):
            s = s[:-len(end)] + to
            break
    if len(s) > 3 and s[-1] == s[-2] and s[-1] not in "sl":
        s = s[:-1]
    return s


WORD = re.compile(r"[A-Z]+(?![a-z])|[A-Z]?[a-z]+")
words = lambda t: [stem(w) for w in WORD.findall(t) if len(w) > 1]
# A name after a block of comment lines.
NAME = re.compile(
    r"^\s*(?:(?:export|default|public|private|protected|internal|static|final|abstract|async|override|virtual|readonly|const|unsafe|pub(?:\([^)]*\))?|sealed|partial|declare|inline)\s+)*"
    r"(?:(?:func(?:tion)?|fn|class|interface|struct|trait|enum|type|const|let|var|record)\s+(?:\([^)]*\)\s*)?\*?([A-Za-z_]\w*)"
    r"|(?:[\w<>\[\],.?&*: ]+\s)?\**([A-Za-z_]\w*)\s*(?:<[^>()]*>)?\()")
CODE = (".go", ".ts", ".tsx", ".js", ".java", ".cs", ".php", ".rs", ".cpp", ".cc", ".h", ".hpp", ".c", ".kt")
SKIP = {".git", "node_modules", "vendor", "dist", "build", "third_party", "__pycache__", "testdata"}


def first(text):
    t = re.sub(r"<[^>]+>|\{@\w+\s+([^}]*)\}|:\w+:", r" \1 ", text)
    t = re.split(r"(?<=[.!?])\s|\n\s*\n|\n\s*@", t.strip())[0]
    return " ".join(t.split())


def pairs(root):
    for d, ds, fs in os.walk(root):
        ds[:] = sorted(x for x in ds if x not in SKIP and not os.path.islink(os.path.join(d, x)))
        for f in sorted(fs):
            p = os.path.join(d, f)
            if os.path.islink(p) or os.path.getsize(p) > 1_000_000:
                continue
            if f.endswith(".py"):
                try:
                    m = ast.parse(open(p, encoding="utf8").read())
                except Exception:
                    continue
                for n in ast.walk(m):
                    if isinstance(n, (ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)) and not n.name.startswith("__"):
                        if t := ast.get_docstring(n):
                            yield first(t), n.name
            elif f.endswith(CODE):
                block = []
                for l in open(p, encoding="utf8", errors="ignore"):
                    s = l.strip()
                    if s.startswith(("//", "/*", "*")):
                        block.append(s.lstrip("/*! ").rstrip("*/ "))
                    elif s.startswith(("@", "#[", "[")) and block:
                        continue
                    else:
                        if block and (m := NAME.match(l)):
                            n = m[1] or m[2]
                            if n not in ("if", "for", "while", "switch", "return", "catch"):
                                yield first("\n".join(block)), n
                        block = []


def main(out, roots):
    seen, data = set(), []
    for r in roots:
        for q, n in pairs(r):
            a, b = [w for w in dict.fromkeys(words(q.replace(n, " ")))], [w for w in dict.fromkeys(words(n))]
            if 3 <= len(a) <= 30 and b and (k := (tuple(a), tuple(b))) not in seen:
                seen.add(k)
                data.append((a, b))
    of, on = collections.Counter(w for a, _ in data for w in a), collections.Counter(w for _, b in data for w in b)
    # What a word gives when nothing asks for it.
    alone = {w: c / sum(on.values()) for w, c in on.items()}
    t = collections.defaultdict(lambda: 1e-3)
    for _ in range(6):
        c = collections.defaultdict(float)
        for a, b in data:
            for w in b:
                every = [(x, t[x, w]) for x in a]
                whole = sum(v for _, v in every) + 2 * alone[w]
                for x, v in every:
                    c[x, w] += v / whole
        t = collections.defaultdict(float, {(x, w): v / of[x] for (x, w), v in c.items() if v > 0.3})
        kept = c
    table = collections.defaultdict(list)
    for (x, w), v in t.items():
        if x != w and of[x] >= 15 and kept[x, w] >= 4 and v >= 0.01 and v > 4 * alone[w]:
            table[x].append((v, w))
    with open(out, "w") as f:
        for x in sorted(table):
            f.write(x + " " + " ".join(f"{w}:{v:.3f}" for v, w in sorted(table[x], reverse=True)[:8]) + "\n")
    print(len(data), "pairs", len(table), "words", sum(min(8, len(v)) for v in table.values()), "links")


main(sys.argv[1], sys.argv[2:])
