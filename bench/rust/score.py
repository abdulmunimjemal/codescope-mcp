"""How much of what rust-analyzer finds does codescope find, and how much of it is right?

usage: score.py <project> <index.scip> <dump.json> [how many differences to show]

The index: `rust-analyzer scip <project> --output index.scip`; the dump: `codescope debug <project> --dump dump.json`.
"""
import json, os, random, sys


def fields(b):
    i = 0

    def number():
        nonlocal i
        n = s = 0
        while True:
            c = b[i]
            i += 1
            n |= (c & 127) << s
            s += 7
            if c < 128:
                return n

    while i < len(b):
        k = number()
        if k & 7 == 0:
            yield k >> 3, number()
        elif k & 7 == 2:
            n = number()
            yield k >> 3, b[i : i + n]
            i += n
        else:
            i += {1: 8, 5: 4}[k & 7]


def numbers(b):
    out, n, s = [], 0, 0
    for c in b:
        n |= (c & 127) << s
        s += 7
        if c < 128:
            out.append(n)
            n = s = 0
    return out


root, index, dump = sys.argv[1:4]
show = int(sys.argv[4]) if len(sys.argv) > 4 else 0
defs, refs, texts = {}, [], {}
for k, doc in fields(open(index, "rb").read()):
    if k != 2:
        continue
    path, found = "", []
    for k, v in fields(doc):
        if k == 1:
            path = v.decode()
        elif k == 2:
            found.append(v)
    try:
        text = open(os.path.join(root, path), "rb").read()
    except OSError:
        continue
    starts = [0]
    for l in text.split(b"\n"):
        starts.append(starts[-1] + len(l) + 1)
    texts[path] = (text, starts)
    for o in found:
        o = dict(fields(o))
        at, sym = numbers(o.get(1, b"")), o.get(2, b"").decode()
        if not sym or not at:
            continue
        if sym.startswith("local "):
            continue
        end = starts[at[2]] + at[3] if len(at) == 4 else starts[at[0]] + at[2]
        if o.get(3, 0) & 1:
            defs.setdefault(sym, []).append((path, at[0] + 1))
        else:
            refs.append((path, starts[at[0]] + at[1], end, sym))

d = json.load(open(dump))
said = {}
for path, pos, to, _ in d["proven"] + d["keys"]:
    said.setdefault((path, pos), set()).update(to)
maybe = {tuple(x) for x in d["possible"]}
count = {}
odd = []
# What it forgets to declare, in packages that are here.
near = {s.split(" ")[2] for s in defs}
at = {}
for path, pos, end, sym in refs:
    at.setdefault((path, pos), set()).add(sym)
for (path, pos), syms in at.items():
    text, starts = texts[path]
    end = pos
    while end < len(text) and (text[end : end + 1].isalnum() or text[end : end + 1] == b"_"):
        end += 1
    after = text[end : end + 40].lstrip()
    word = text[pos:end].decode(errors="replace")
    # `Self` and `self` stand for a type that is named elsewhere; a closing `]` or `?` is an operator.
    if not word or word in ("self", "Self", "crate", "super"):
        continue
    fun = any(s.endswith(").") for s in syms)
    kind = "calls" if fun and (after[:1] == b"(" or after[:3] == b"::<") else "types" if any(s.endswith("#") for s in syms) else "others"
    lines = {f"{p}:{l}" for s in syms for p, l in defs.get(s, [])}
    got = said.get((path, pos))
    line = text.count(b"\n", 0, pos) + 1
    c = count.setdefault(kind, dict(own=0, right=0, wrong=0, possible=0, silent=0, outside=0, invented=0))
    # Modules: it takes the first line of the file for the place, we the `mod`.
    if all(s.endswith("/") for s in syms) or not lines and any(s.split(" ")[2] in near for s in syms):
        continue
    if not lines:
        c["outside"] += 1
        if got:
            c["invented"] += 1
            odd.append(f"INVENTED {kind} {path}:{line} {word}: {sorted(got)[:2]}, but {sorted(syms)[0][:90]}")
        continue
    c["own"] += 1
    what = "right" if got and got & lines else "wrong" if got else "possible" if (path, pos) in maybe else "silent"
    c[what] += 1
    if what != "right":
        odd.append(f"{what.upper()} {kind} {path}:{line} {word}: {sorted(got or [])[:2]}, should be {sorted(lines)[:2]}")
for k, c in sorted(count.items()):
    n = c["own"] or 1
    print(f"{os.path.basename(root):14} {k:7} own {c['own']:6}  right {100 * c['right'] / n:5.1f}  wrong {100 * c['wrong'] / n:4.1f}  possible {100 * c['possible'] / n:4.1f}  silent {100 * c['silent'] / n:4.1f}   outside {c['outside']:6} taken for own {c['invented']}")
random.Random(1).shuffle(odd)
for l in odd[:show]:
    print("  " + l)
