#!/usr/bin/env python3
"""Addresses that a project's own API description lists, and that `codescope routes` finds in its code.

    spec.py CODESCOPE DIR=SPEC.json ...

The descriptions are made by the projects from their running code or annotations, not by us."""
import json, os, re, sqlite3, subprocess, sys

VERBS = ("get", "post", "put", "patch", "delete", "head", "options")


def shape(p):
    return re.sub(r"(:\w+\??|\{[^/]*\}|<[^/]*>|\*\w*)", "*", p).strip("/").lower()


for a in sys.argv[2:]:
    d, spec = a.split("=")
    parts = [os.path.join(spec, f) for f in sorted(os.listdir(spec))] if os.path.isdir(spec) else [spec]
    text = "\n".join(open(f).read() for f in parts)
    if len(parts) > 1 and parts[0].endswith("json"):
        # One description in many files.
        spec, text = spec + "json", json.dumps({"paths": {p: o for f in parts for p, o in json.load(open(f)).get("paths", {}).items()}})
    if spec.endswith("json"):
        j = json.loads(text)
        base = (j.get("basePath") or (j.get("servers") or [{}])[0].get("url", "")).strip("/")
        base = re.sub(r"^\w+://[^/]*/?", "", base)
        want = {(v.upper(), shape(p)) for p, o in j["paths"].items() for v in o if v in VERBS}
    else:
        base = re.search(r"^basePath:\s*['\"]?/?([^\s'\"]*)", text, re.M)
        base, want, p = (base[1].strip("/") if base else ""), set(), None
        for l in text.splitlines():
            if m := re.match(r"(?:  |    )?['\"]?(/[^'\":]*)['\"]?:\s*$", l):
                p = m[1]
            elif p and (m := re.match(r" {2,8}(\w+):\s*$", l)) and m[1] in VERBS:
                want.add((m[1].upper(), shape(p)))
    if other := sys.argv[1].startswith("codegraph:"):
        # What codegraph keeps as routes, in the folder where the same projects were indexed.
        db = sqlite3.connect(f"{sys.argv[1][10:]}/{d.rstrip('/').split('/')[-1]}/.codegraph/codegraph.db")
        rows = db.execute("select name, id in (select source from edges where kind != 'contains') from nodes where kind = 'route'")
        rows = [(n if " " in n else f"ANY {n}", t) for n, t in rows]
        rows = [(n.split(" ", 1)[0], n.split(" ", 1)[1], t) for n, t in rows]
        out = "\n".join(f"  {v} /{p.lstrip('/')}  -> {'x' if t else 'written there'}" for v, p, t in rows)
    else:
        out = subprocess.run([sys.argv[1], "routes", "--all", "--root", d], capture_output=True, text=True).stdout
    got, tied = set(), set()
    for m in re.finditer(r"^  (\S+) (/.*?)  -> (.*)", out, re.M):
        # What a test sets up for itself is not counted.
        if re.search(r"(_test\.go|\.(test|spec)\.[jt]sx?|/tests?/|/__tests__/|Tests?\.(java|kt|cs)):\d", m[3]):
            continue
        for v in m[1].split("|"):
            for v in [x.upper() for x in VERBS] if v == "ANY" else [v]:
                p = shape(m[2])
                for q in {p, p.removeprefix(base.lower()).strip("/")} | ({p.removeprefix("api/")} if not base else set()):
                    got.add((v, q))
                    if "written there" not in m[3] or "calls" in m[3]:
                        tied.add((v, q))
    # A description may leave out what the whole program is mounted under. One such beginning, for
    # all of the addresses of a project, is allowed.
    first = lambda s, n: {"/".join(p.split("/")[:n]) for _, p in s}
    def cut(s, b):
        return {(v, p[len(b):].strip("/")) for v, p in s if p == b or p.startswith(b + "/")} if b else s
    total = len(want)
    if len(want & got) < len(want) / 2:
        ours = {""} | first(got, 1) | first(got, 2) | first(got, 3)
        theirs = {""} | {b for n in (1, 2) for b in first(want, n) if len(cut(want, b)) > .8 * len(want)}
        n, a, b = max(((len(cut(want, t) & cut(got, o)), t, o) for o in ours if len(cut(got, o)) > 9 for t in theirs), default=(0, "", ""))
        if n > len(want & got):
            print(f"{'':12} here {b!r} stands for {a!r}")
            want, got, tied = cut(want, a), cut(got, b), cut(tied, b)
    hit = want & got
    print(f"{d.rstrip('/').split('/')[-1]:12} {len(hit)}/{total} = {100 * len(hit) / max(1, total):.1f}% found, {len(want & tied)} tied to a function")
    if other:
        # In its favour: only the end of the address, which is what stands in the source.
        part = {(v, p) for v, p in want if any((v, "/".join(p.split("/")[i:])) in got for i in range(p.count("/") + 1))}
        print(f"{'':12} {len(part)}/{total} with only the end of the address")
    print("   missing:", sorted(want - got)[:int(os.environ.get('SHOW', 9))])
