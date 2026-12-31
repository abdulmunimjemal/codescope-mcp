"""How good is `codescope check` at finding what an edit breaks in Python?

Makes one deliberate breaking edit at a time in a scratch copy of a project and
compares the reported lines with the new errors pyright finds.
usage: python3 -I mutate.py <git project> <codescope> <pyright> [count] [seed]
"""
import ast, json, os, random, re, subprocess, sys, tempfile, time

root, tool, pyright = os.path.realpath(sys.argv[1]), sys.argv[2], sys.argv[3]
count = int(sys.argv[4]) if len(sys.argv) > 4 else 20
rnd = random.Random(int(sys.argv[5]) if len(sys.argv) > 5 else 1)
RULES = {"reportAttributeAccessIssue", "reportCallIssue", "reportUndefinedVariable", "reportMissingImports"}

conf = tempfile.mkdtemp()
rel = os.path.relpath(root, os.path.realpath(conf))
venv = {"venvPath": rel, "venv": ".venv"} if os.path.isdir(os.path.join(root, ".venv")) else {}
json.dump(venv | {"include": [rel], "extraPaths": [rel, rel + "/src"], "typeCheckingMode": "off", "reportMissingModuleSource": "none", "reportAbstractUsage": "none"}
          | {r: "error" for r in RULES}, open(conf + "/pyrightconfig.json", "w"))


def errors():
    p = subprocess.run([pyright, "-p", conf, "--outputjson"], capture_output=True, text=True)
    out = {}
    j = json.loads(p.stdout)
    assert j["summary"]["filesAnalyzed"] > 0
    for d in j["generalDiagnostics"]:
        f = os.path.relpath(os.path.realpath(d["file"]), root)
        out.setdefault((f, d["range"]["start"]["line"] + 1), d.get("rule", "syntax") + ": " + d["message"].split("\n")[0])
    return out


files = subprocess.run(["git", "-C", root, "ls-files", "*.py"], capture_output=True, text=True).stdout.split()
src = [f for f in files if not re.search(r"(^|/)(tests?|testing|t|docs?|docs_src|examples?|bench\w*|scripts|extras|tools)/|(^|/)(conftest|setup|noxfile|test_\w+|_\w*test\w*)\.py", f)]
edits = []
for f in src:
    text = open(os.path.join(root, f), encoding="utf8").read()
    raw = text.encode()
    try:
        tree = ast.parse(text)
    except SyntaxError:
        continue
    starts = [0]
    for line in raw.split(b"\n"):
        starts.append(starts[-1] + len(line) + 1)
    at = lambda l, c: starts[l - 1] + c

    def put(kind, name, a, b, by, f=f):
        edits.append((kind, f, name, a, b, by.encode()))

    def visit(n, owner=None):
        for c in ast.iter_child_nodes(n):
            fn = isinstance(c, (ast.FunctionDef, ast.AsyncFunctionDef))
            if (fn or isinstance(c, ast.ClassDef)) and isinstance(n, (ast.Module, ast.ClassDef)) and not c.name.startswith("__"):
                head = re.compile(rb"(?:def|class)\s+(\w+)").search(raw, at(c.lineno, c.col_offset))
                put("rename", c.name, head.start(1), head.end(1), c.name + "_renamed")
                if fn and isinstance(n, ast.ClassDef) and len(n.body) > 1:
                    first = min([c.lineno] + [d.lineno for d in c.decorator_list])
                    put("delete method", c.name, at(first, 0), at(c.end_lineno, c.end_col_offset), "")
            if fn and isinstance(n, (ast.Module, ast.ClassDef)) and not c.decorator_list and (not c.name.startswith("__") or c.name == "__init__"):
                a = c.args
                plain = a.posonlyargs + a.args
                if plain and not a.defaults and not a.vararg and not a.kwonlyargs and not a.kwarg:
                    last = plain[-1]
                    put("new parameter", c.name, at(last.end_lineno, last.end_col_offset), at(last.end_lineno, last.end_col_offset), ", added")
                for p in (a.args[1:] if owner else a.args) + a.kwonlyargs:
                    body = b"".join(raw[at(s.lineno, 0) : at(s.end_lineno, s.end_col_offset)] for s in c.body)
                    # Renamed everywhere in the function, as a person would.
                    spot = at(p.lineno, p.col_offset)
                    whole = raw[spot : at(c.end_lineno, c.end_col_offset)]
                    new = re.sub(rb"(?<![\w.])" + p.arg.encode() + rb"(?!\w)(?!\s*=[^=])", p.arg.encode() + b"_renamed", whole)
                    new = re.sub(rb"^" + p.arg.encode() + rb"(?!\w)", p.arg.encode() + b"_renamed", new)
                    edits.append(("rename parameter", f, f"{c.name}({p.arg})", spot, spot + len(whole), new))
            if isinstance(c, ast.ClassDef) and any("dataclass" in ast.dump(d) for d in c.decorator_list):
                s = c.body[1] if isinstance(c.body[0], ast.Expr) and len(c.body) > 1 else c.body[0]
                put("new required field", c.name, at(s.lineno, s.col_offset), at(s.lineno, s.col_offset), "added_field: int\n" + " " * s.col_offset)
            if isinstance(c, ast.Attribute) and isinstance(c.ctx, ast.Load):
                put("invented member", c.attr, at(c.end_lineno, c.end_col_offset), at(c.end_lineno, c.end_col_offset), "_invented")
            if isinstance(c, ast.ImportFrom) and isinstance(n, ast.Module) and len(c.names) > 1:
                i = rnd.randrange(len(c.names))
                x = c.names[i]
                if i + 1 < len(c.names):
                    y = c.names[i + 1]
                    put("dropped import", x.name, at(x.lineno, x.col_offset), at(y.lineno, y.col_offset), "")
            visit(c, c if isinstance(c, ast.ClassDef) else owner if not fn else None)

    visit(tree)

kinds = {}
for e in edits:
    kinds.setdefault(e[0], []).append(e)
pools = [kinds[k] for k in sorted(kinds)]
base = errors()
score, detail, ms = {}, [], 0.0
for i in range(count):
    kind, f, name, a, b, by = rnd.choice(pools[i % len(pools)])
    path = os.path.join(root, f)
    before = open(path, "rb").read()
    open(path, "wb").write(before[:a] + by + before[b:])
    added, line = by.count(b"\n") - before[a:b].count(b"\n"), before[:a].count(b"\n") + 1
    back = lambda k: (k[0], k[1] - added) if k[0] == f and k[1] > line else k
    now = errors()
    new = {k: v for k, v in now.items() if back(k) not in base}
    want = {k for k, v in new.items() if v.split(":")[0] in RULES}
    t = time.perf_counter()
    out = subprocess.run([tool, "check", "--json", "--root", root], capture_output=True, text=True).stdout
    ms += (time.perf_counter() - t) * 1000
    open(path, "wb").write(before)
    r = json.loads(out)
    got = {(p["file"], p["line"]): p for p in r["problems"] if p["problem"] != "follows"}
    soft = {(p["file"], p["line"]) for p in r["problems"] + r["unsure"]}
    s = score.setdefault(kind, dict.fromkeys(["edits", "broke", "noticed", "want", "hit", "told", "said", "right", "quiet", "cried"], 0))
    s["edits"] += 1
    s["want"] += len(want)
    s["hit"] += len(want & got.keys())
    s["told"] += len(want & soft)
    s["said"] += len(got)
    s["right"] += len(got.keys() & new.keys())
    if want:
        s["broke"] += 1
        s["noticed"] += bool(want & got.keys())
        if not want & got.keys():
            k = min(want)
            detail.append(f"UNNOTICED {kind} {f}:{line} {name}: {len(want)} lines, {k[0]}:{k[1]} {new[k][:140]}")
    elif not new:  # no error of any kind
        s["quiet"] += 1
        s["cried"] += bool(got)
    detail += [f"MISS  {kind} {f} {name}: {k[0]}:{k[1]} {new[k][:110]}" for k in sorted(want - soft)]
    detail += [f"ALONE {kind} {f} {name}: {k[0]}:{k[1]} {got[k]['problem']}" for k in sorted(got.keys() - new.keys())]


def pc(a, b):
    return f"{100 * a / b:5.1f}" if b else "    -"


def show(k, v):
    print(f"{k:20} edits {v['edits']:4}  noticed {pc(v['noticed'], v['broke'])}  lines {v['want']:5} found {pc(v['hit'], v['want'])} (+unsure {pc(v['told'], v['want'])})"
          f"  reported {v['said']:5} agreed {pc(v['right'], v['said'])}  no pyright error {v['quiet']}, reported anyway {v['cried']}")


print(f"{os.path.basename(root)}  {count} edits, {ms / count:.0f} ms per check")
total = {}
for k, v in score.items():
    show(k, v)
    for x in v:
        total[x] = total.get(x, 0) + v[x]
show("ALL", total)
print("JSON " + json.dumps(total))
print("\n".join(detail))
