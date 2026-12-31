#!/usr/bin/env python3
"""Do we find every address of the RealWorld API in programs written with different frameworks?

    realworld.py CODESCOPE DIR...

Each DIR is an implementation of https://github.com/gothinkster/realworld, whose specification
lists the 19 addresses below. Counted: found with the right method, and tied to a function."""
import re, subprocess, sys

SPEC = """POST /users/login|POST /users|GET /user|PUT /user|GET /profiles/*|POST /profiles/*/follow|DELETE /profiles/*/follow
GET /articles|GET /articles/feed|GET /articles/*|POST /articles|PUT /articles/*|DELETE /articles/*|POST /articles/*/comments
GET /articles/*/comments|DELETE /articles/*/comments/*|POST /articles/*/favorite|DELETE /articles/*/favorite|GET /tags"""
SPEC = [tuple(x.split()) for x in re.split(r"[|\n]", SPEC)]

total = [0, 0, 0]
for d in sys.argv[2:]:
    out = subprocess.run([sys.argv[1], "routes", "--all", "--root", d], capture_output=True, text=True).stdout
    got = {}
    for l in out.splitlines():
        m = re.match(r"  (\S+) (/\S*)  -> (.*)", l)
        if not m:
            continue
        p = re.sub(r"(:\w+|\{[^/]*\}|<[^/]*>)", "*", m[2]).rstrip("/")
        for v in m[1].split("|"):
            got.setdefault((v, re.sub(r"^/api(/v1)?(?=/)", "", p)), []).append((m[2], "written there" not in m[3] or "calls" in m[3]))
    hit = [(v, p) for v, p in SPEC if (v, p) in got or ("ANY", p) in got]
    tied = [k for k in hit if any(t for _, t in got.get(k, got.get(("ANY", k[1]), [])))]
    base = {x.split("/")[1] for k in hit for x, _ in got.get(k, got.get(("ANY", k[1]), []))}
    print(f"{d.rstrip('/').split('/')[-1]:10} {len(hit)}/{len(SPEC)} found, {len(tied)} tied to a function, begins with {sorted(base)[:3]}",
          "missing:", [k for k in SPEC if k not in hit])
    total = [total[0] + len(hit), total[1] + len(SPEC), total[2] + len(tied)]
print(total)
