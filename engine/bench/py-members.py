"""Writes src/py_std.txt: the names every standard module has, and the attributes of
the built-in types, from the official type stubs (typeshed) and the running Python.
usage: python3 -I py-members.py <typeshed>/stdlib > src/py_std.txt
"""
import ast, builtins, collections, contextvars, enum, importlib, io, os, queue, sys, warnings

warnings.simplefilter("ignore")
root = sys.argv[1]
names: dict[str, set[str]] = {}


def bound(body, out, stars, me):
    for n in body:
        if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
            out.add(n.name)
        elif isinstance(n, (ast.Assign, ast.AnnAssign)):
            for t in n.targets if isinstance(n, ast.Assign) else [n.target]:
                out.update(x.id for x in ast.walk(t) if isinstance(x, ast.Name))
        elif isinstance(n, ast.Import):
            out.update(a.asname or a.name.split(".")[0] for a in n.names)
        elif isinstance(n, ast.ImportFrom):
            for a in n.names:
                if a.name == "*":
                    up = me.split(".")[: len(me.split(".")) - n.level + (1 if me in packages else 0)] if n.level else []
                    stars.append(".".join(up + ([n.module] if n.module else [])))
                else:
                    out.add(a.asname or a.name)
        elif isinstance(n, (ast.If, ast.Try)):
            bound(n.body, out, stars, me)
            bound(n.orelse, out, stars, me)


paths, packages = {}, set()
for d, _, fs in os.walk(root):
    for f in fs:
        if f.endswith(".pyi"):
            m = os.path.relpath(os.path.join(d, f), root)[:-4].replace(os.sep, ".")
            if m.endswith("__init__"):
                m = m[: -len(".__init__")]
                packages.add(m)
            paths[m] = os.path.join(d, f)
stars = {}
for m, p in paths.items():
    names[m], stars[m] = set(), []
    bound(ast.parse(open(p, encoding="utf8").read()).body, names[m], stars[m], m)
for _ in range(4):
    for m, s in stars.items():
        for x in s:
            names[m] |= names.get(x, set())
for m in list(names):
    if "." in m:
        names.setdefault(m.rsplit(".", 1)[0], set()).add(m.rsplit(".", 1)[1])
for m in sorted(names):
    if m.split(".")[0] in {"antigravity", "this", "idlelib", "turtledemo", "lib2to3", "__main__"}:
        continue
    try:
        names[m] |= set(dir(importlib.import_module(m)))
    except BaseException:
        pass


def show(k, v):
    print(k, *sorted(n for n in v if n.isidentifier()))


stubs = {}
for m in ["builtins", "typing", "collections", "queue", "contextvars", "enum", "types", "_collections_abc"]:
    for n in ast.walk(ast.parse(open(paths[m], encoding="utf8").read())):
        if isinstance(n, ast.ClassDef):
            own = stubs.setdefault(n.name, set())
            bound(n.body, own, [], m)
            for x in ast.walk(n):  # versions behind `if`
                if isinstance(x, ast.FunctionDef):
                    own.add(x.name)


def of(*types):
    out = set()
    for t in types:
        out |= set(dir(t)) | stubs.get(t.__name__, set())
    return out


show(".str", of(str, bytes, bytearray, memoryview))
show(".list", of(list, tuple, set, frozenset, collections.deque, range, dict) | stubs["Generator"] | stubs["AsyncGenerator"] | stubs["Sequence"] | stubs["MutableSequence"] | set(dir(type((lambda: (yield))()))))
show(".map", of(dict, collections.OrderedDict, collections.Counter, collections.defaultdict, collections.ChainMap, collections.UserDict, queue.Queue, contextvars.ContextVar) | stubs["Mapping"] | stubs["MutableMapping"])
show(".enum", of(enum.Enum, enum.Flag, int, str) | {"name", "value", "_name_", "_value_", "_sort_order_", "_ignore_", "_order_", "_generate_next_value_", "_missing_"})
show(".error", set().union(*(of(e) for e in vars(builtins).values() if isinstance(e, type) and issubclass(e, BaseException))))
show(".type", set(dir(type)) | {"register"})
show(".namedtuple", set(dir(collections.namedtuple("A", "a"))) - {"a"})
for m in sorted(names):
    show(m, names[m])
