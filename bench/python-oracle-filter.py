"""Keep the referee's sites that point at a function, class, member or module variable."""
import ast, json, os, sys, warnings
warnings.simplefilter("ignore")
root, src, out = sys.argv[1:4]
d = json.load(open(src)); defs = {}
def load(f):
    if f in defs: return defs[f]
    s = defs[f] = set()
    try: tree = ast.parse(open(os.path.join(root, f), encoding="utf8", errors="replace").read())
    except (SyntaxError, ValueError): return s
    def names(t):
        if isinstance(t, ast.Name): yield t
        elif isinstance(t, (ast.Tuple, ast.List)): 
            for e in t.elts: yield from names(e)
        elif isinstance(t, ast.Starred): yield from names(t.value)
    def walk(body, kind):
        for n in body: visit(n, kind)
    def visit(n, kind):
        if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef)):
            s.add(n.lineno)
            me = (n.args.posonlyargs + n.args.args)[:1]
            if kind == "class" and me:
                for x in ast.walk(n):
                    ts = x.targets if isinstance(x, ast.Assign) else [x.target] if isinstance(x, (ast.AnnAssign, ast.AugAssign)) else []
                    for t in ts:
                        for a in ([t] if isinstance(t, ast.Attribute) else getattr(t, "elts", [])):
                            if isinstance(a, ast.Attribute) and isinstance(a.value, ast.Name) and a.value.id == me[0].arg: s.add((a.end_lineno, a.end_col_offset - len(a.attr)))
            walk(n.body, "func")
        elif isinstance(n, ast.ClassDef): s.add(n.lineno); walk(n.body, "class")
        else:
            if kind != "func":
                ts = n.targets if isinstance(n, ast.Assign) else [n.target] if isinstance(n, ast.AnnAssign) else []
                for t in ts:
                    for x in names(t): s.add((x.lineno, x.col_offset))
            for c in ast.iter_child_nodes(n):
                if isinstance(c, ast.stmt): visit(c, kind)
                elif isinstance(c, (ast.ExceptHandler,)): walk(c.body, kind)
    walk(tree.body, "module"); return s
import re
texts = {}
def is_key(x):
    t = texts.get(x["file"]) or texts.setdefault(x["file"], open(os.path.join(root, x["file"]), "rb").read())
    return re.search(rb"[(,]\s*(#[^\n]*\s*)*$", t[max(0, x["pos"] - 400):x["pos"]]) and re.match(rb"\s*=(?!=)", t[x["pos"] + len(x["name"].encode()):][:40])
sites = []; dropped = 0
for x in d["sites"]:
    to = set()
    if x["kind"] == "use" and is_key(x): x["kind"] = "key"
    for r in x["raw"]:
        s = load(r["f"])
        # a def or class is known by line (its name follows the keyword), a variable by position
        if r["e"] > 0 and ((r["l"], r["c"]) in s or r["l"] in s): to.add(f'{r["f"]}:{r["l"]}')
    # parameters on a `def` line are not the function
    to = {t for t, r in ((f'{r["f"]}:{r["l"]}', r) for r in x["raw"]) if t in to and ((r["l"], r["c"]) in load(r["f"]) or r["e"] - r["c"] == len(x["name"]) or True)}
    lines = []
    for r in x["raw"]:
        t = f'{r["f"]}:{r["l"]}'
        if t in to and (r["l"], r["c"]) not in load(r["f"]):
            text = open(os.path.join(root, r["f"]), encoding="utf8", errors="replace").read().split("\n")[r["l"] - 1]
            if not text[: r["c"]].rstrip().endswith(("def", "class")): continue
        if t in to: lines.append(t)
    if lines: x.pop("raw"); x["to"] = sorted(set(lines)); sites.append(x)
    else: dropped += 1
keys = [s for s in sites if s["kind"] == "key"]
json.dump({"sites": [s for s in sites if s["kind"] != "key"], "keys": keys, "untyped": [e for e in d["external"] if not e["any"]]}, open(out, "w"))
print(os.path.basename(root), len(sites), "sites", dropped, "locals and modules dropped")
