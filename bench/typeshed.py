"""Packs typeshed's standard library stubs into one text file.

python3 -I typeshed.py TYPESHED_DIR OUT
"""
import io, pathlib, sys, tokenize

root, out = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
# What the engine knows by itself, or nobody imports.
SKIP = ("distutils", "lib2to3", "idlelib", "msilib", "tkinter/tix", "pydoc_data", "ensurepip", "typing.pyi", "typing_extensions.pyi", "builtins.pyi", "abc.pyi", "collections/abc.pyi")


def squeeze(text):
    """Without comments and blank lines."""
    lines = text.split("\n")
    for t in tokenize.generate_tokens(io.StringIO(text).readline):
        if t.type == tokenize.COMMENT:
            i = t.start[0] - 1
            lines[i] = lines[i][: t.start[1]].rstrip()
    return "\n".join(l for l in lines if l.strip()) + "\n"


parts = []
for p in sorted((root / "stdlib").rglob("*.pyi")):
    rel = p.relative_to(root / "stdlib").as_posix()
    if not rel.startswith(SKIP):
        parts.append(f"\x01{rel}\n{squeeze(p.read_text())}")
head = "From https://github.com/python/typeshed, without comments.\n\n" + (root / "LICENSE").read_text()
out.write_text(head + "".join(parts))
print(len(parts), "files", out.stat().st_size, "bytes")
