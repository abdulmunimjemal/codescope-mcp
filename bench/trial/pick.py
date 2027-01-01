#!/usr/bin/env python3
"""Tasks for trial.py, picked at random before any agent is run.

  python3 -I pick.py PYRIGHT_DIR OUT.json PROJECT_DIR ...

Of each project: two functions whose name only they have, and two whose name at least three functions have.
Each has 5 to 30 calls in 3 files or more, by pyright, nothing else that names it, and no
more calls of the same name of which pyright cannot tell. The first of each two is for
`list`, the next for `change`: one that overrides nothing."""
import ast, collections, json, os, random, subprocess, sys

PYRIGHT, OUT, *DIRS = sys.argv[1:]
HERE = os.path.dirname(os.path.abspath(__file__))
tasks = []
for d in DIRS:
    files = subprocess.run(["git", "-C", d, "ls-files", "*.py"], capture_output=True, text=True).stdout.split()
    defs, count, said, named = [], collections.Counter(), collections.Counter(), collections.defaultdict(list)
    above, has = collections.defaultdict(list), collections.defaultdict(set)
    for f in files:
        try:
            text = open(os.path.join(d, f)).read()
            tree = ast.parse(text)
        except (SyntaxError, UnicodeDecodeError, OSError):
            continue
        said.update(n.attr if isinstance(n, ast.Attribute) else n.id for n in ast.walk(tree) if isinstance(n, (ast.Attribute, ast.Name)))
        for n in ast.walk(tree):
            if isinstance(n, ast.Call) and isinstance(n.func, (ast.Attribute, ast.Name)):
                name = n.func.attr if isinstance(n.func, ast.Attribute) else n.func.id
                # The column is counted in bytes: a line with other letters before it may be told as unclear.
                named[name].append((f, n.func.end_lineno, n.func.end_col_offset - len(name.encode())))
        for c in ast.walk(tree):
            if isinstance(c, ast.ClassDef):
                # Classes of one name are taken together.
                above[c.name] += [b.attr if isinstance(b, ast.Attribute) else getattr(b, "id", "?") for b in c.bases]
                has[c.name] |= {n.name for n in c.body if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))}
            for n in getattr(c, "body", None) or [] if isinstance(getattr(c, "body", None), list) else []:
                if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef)):
                    count[n.name] += 1
                    test = any(x.startswith("test") for x in f.split("/")) or f.endswith("conftest.py")
                    if not test and not n.name.startswith("__") and not n.decorator_list and isinstance(c, (ast.Module, ast.ClassDef)):
                        line = text.split("\n")[n.lineno - 1]
                        owner = c.name + "." if isinstance(c, ast.ClassDef) else ""
                        defs.append(dict(file=f, line=n.lineno, col=line.index(n.name, line.index("def ") + 4), name=n.name, full=owner + n.name))
    random.Random(7).shuffle(defs)

    def free(x):
        # A parameter cannot be added to what a class from elsewhere asks for, or one above it.
        seen, todo = set(), [x["full"].split(".")[0]] if "." in x["full"] else []
        while todo:
            c = todo.pop()
            if c in seen or c == "object":
                continue
            seen.add(c)
            if c not in above or len(seen) > 1 and x["name"] in has[c]:
                return False
            todo += above[c]
        return True

    for kind, fits in (("one of its name", lambda n: count[n] == 1), ("a shared name", lambda n: count[n] >= 3)):
        ask = [dict(x, named=named[x["name"]] if len(named[x["name"]]) < 3000 else []) for x in defs if fits(x["name"]) and said[x["name"]] >= 5][:150 if kind[0] == "o" else 400]
        got = subprocess.run(["node", f"{HERE}/refs.mjs", PYRIGHT, d], input=json.dumps(ask), capture_output=True, text=True).stdout
        good = [x for x in json.loads(got) if 5 <= len(x["calls"]) <= 30 and len({c.rsplit(":", 1)[0] for c in x["calls"]}) >= 3
                and not x["other"] and len(x["unclear"]) <= len(x["calls"])]
        print(os.path.basename(d), kind, len(good), "of", len(ask), flush=True)
        pair = [("list", x) for x in good[:1]] + [("change", x) for x in good[1:] if free(x)][:1]
        for what, x in pair:
            tasks.append(dict(project=os.path.basename(d.rstrip("/")), what=what, kind=kind, **x))
json.dump(tasks, open(OUT, "w"), indent=1)
