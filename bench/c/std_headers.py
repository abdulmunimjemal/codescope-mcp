#!/usr/bin/env python3
"""Which names of `std` each header of the C++ library may bring, whichever library it is.

    std_headers.py LLVM GCC STL OUT

LLVM, GCC and STL are checkouts of llvm-project (libcxx), gcc (libstdc++-v3) and microsoft/STL.
A header may bring a name if the word stands in it, or in anything it includes, in any of the three,
whatever the `#if` around it. So what the table denies is denied by all of them."""
import os, re, sys

llvm, gcc, stl, out = sys.argv[1:]
g = f"{gcc}/libstdc++-v3"
ROOTS = [
    [f"{llvm}/libcxx/include"],
    [f"{g}/include/std", f"{g}/include/c_global", f"{g}/include/c_compatibility", f"{g}/include", f"{g}/libsupc++", f"{g}/include/bits"],
    [f"{stl}/stl/inc"],
]
names = {}
for f in sorted(os.listdir(f"{llvm}/libcxx/modules/std")):
    if f.endswith(".inc"):
        for n in re.findall(r"using std::(\w+);", open(f"{llvm}/libcxx/modules/std/{f}").read()):
            names.setdefault(n, f[:-4])
# The header that a person would take for it.
heads = sorted(h for h in os.listdir(f"{llvm}/libcxx/include") if re.fullmatch(r"[a-z_]+", h) and not h.startswith("_"))
reach = {h: set() for h in heads}
for dirs in ROOTS:
    memo = {}

    def find(p):
        return next((f"{d}/{p}" for d in dirs if os.path.isfile(f"{d}/{p}")), None)

    def read(p):
        if p not in memo:
            t = re.sub(r"/\*.*?\*/|//[^\n]*", " ", open(p, errors="replace").read(), flags=re.S)
            inc = [find(x) or find("bits/" + x.split("/")[-1]) for x in re.findall(r'#\s*include(?:_next)?\s*[<"]([^>"]+)[>"]', t)]
            memo[p] = (set(re.findall(r"\b[a-z]\w+", t)) & names.keys(), [i for i in inc if i])
        return memo[p]

    for h in heads:
        todo, seen = [find(h)], set()
        if not todo[0]:
            continue
        while todo:
            p = todo.pop()
            if p in seen:
                continue
            seen.add(p)
            w, inc = read(p)
            reach[h] |= w
            todo += inc
with open(out, "w") as f:
    f.write(" ".join(heads) + "\n")
    groups = {}
    for n in sorted(names):
        bits = sum(1 << i for i, h in enumerate(heads) if n in reach[h])
        # One that is not found where it is said to be is made in a way this does not see.
        if names[n] not in heads or bits >> heads.index(names[n]) & 1:
            groups.setdefault((bits, names[n]), []).append(n)
    for (bits, h), all_ in sorted(groups.items()):
        f.write(f"{bits:x} {h} {' '.join(all_)}\n")
print(len(names), "names,", len(heads), "headers,", len(groups), "groups")
for n, h in [("regex", "string"), ("string", "vector"), ("unordered_map", "string"), ("stringstream", "iostream"), ("unique_ptr", "string"), ("sort", "vector"), ("vector", "string"), ("function", "memory"), ("optional", "string"), ("thread", "string"), ("mutex", "memory")]:
    print(n, h, n in reach[h])
