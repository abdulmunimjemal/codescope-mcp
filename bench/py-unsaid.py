"""Writes src/py_unsaid.txt: attributes that classes of Python's own library give themselves
and that its type stubs do not mention, a line for each class. Reads, runs nothing of it.
usage: python3 -I py-unsaid.py src/typeshed.txt > src/py_unsaid.txt
"""
import ast, pathlib, sys, sysconfig, warnings

warnings.simplefilter("ignore")
lib = pathlib.Path(sysconfig.get_paths()["stdlib"])
for part in open(sys.argv[1], encoding="utf8").read().split("\x01")[1:]:
    path, text = part.split("\n", 1)
    real = lib / path.replace(".pyi", ".py")
    if not real.exists():
        continue
    said = {c.name: {n.id if isinstance(n, ast.Name) else n.name for n in ast.walk(c) if isinstance(n, (ast.Name, ast.FunctionDef))} for c in ast.parse(text).body if isinstance(c, ast.ClassDef)}
    module = path.replace("/__init__.pyi", "").replace(".pyi", "").replace("/", ".")
    for c in ast.parse(real.read_text(encoding="utf8")).body:
        if isinstance(c, ast.ClassDef) and c.name in said:
            has = {n.attr for n in ast.walk(c) if isinstance(n, ast.Attribute) and isinstance(n.ctx, ast.Store) and isinstance(n.value, ast.Name) and n.value.id == "self"}
            has |= {n.name for n in c.body if isinstance(n, ast.FunctionDef)}
            has |= {t.id for n in c.body if isinstance(n, ast.Assign) for t in n.targets if isinstance(t, ast.Name)}
            if left := sorted(n for n in has - said[c.name] if not n.startswith("_")):
                print(f"{module}.{c.name}", *left)
