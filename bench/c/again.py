"""Asks another build about the edits that `mutate.py --save` kept, without clang.

  python3 -I again.py ROOT CODESCOPE FILE [--show]"""
import collections, json, os, re, subprocess, sys

ROOT, TOOL, FILE = os.path.realpath(sys.argv[1]), sys.argv[2], sys.argv[3]
show = "--show" in sys.argv
head, *kept = json.load(open(FILE))
seen, where = set(head["seen"]), {f: set(x) for f, x in head["where"].items()}
n = collections.Counter()
for k in kept:
    was = {}
    by = collections.defaultdict(list)
    for f, o, size, new in k["edits"]:
        by[f].append((o, size, new.encode("latin-1")))
    try:
        for f, es in by.items():
            t = was[f] = open(os.path.join(ROOT, f), "rb").read()
            for o, size, new in sorted(es, reverse=True):
                t = t[:o] + new + t[o + size:]
            open(os.path.join(ROOT, f), "wb").write(t)
        said = json.loads(subprocess.run([TOOL, "check", "--json"], cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, env={**os.environ, "RAYON_NUM_THREADS": "2"}).stdout)
    finally:
        for f, t in was.items():
            open(os.path.join(ROOT, f), "wb").write(t)
    truth, right, wrong = {tuple(x) for x in k["truth"]}, 0, []
    for p in said["problems"] + [{"file": s["file"], "line": s["line"], "problem": "syntax"} for s in said["syntax_errors"]]:
        at, about = (p["file"], p["line"]), p.get("about")
        about = about.get("name", "") if isinstance(about, dict) else about or ""
        if p["problem"] == "not defined":
            continue
        if at in truth or p["problem"] == "lacks" and k["abstract"] or re.split(r"\W+", about)[-1] in k["unknown"] and p["problem"] in ("broken", "undeclared", "member", "follows"):
            right += 1
        elif p["file"] in seen and p["line"] not in where.get(p["file"], ()):
            wrong.append((p["problem"], *at, about))
    n["breaks" if k["broken"] else "harmless"] += 1
    n["lines right"] += right
    n["lines wrong"] += len(wrong)
    if k["broken"]:
        n["noticed"] += right > 0
    else:
        n["alarms"] += bool(wrong)
    f, o = k["edits"][0][:2]
    at = f"{f}:{was[f][:o].count(b'\n') + 1}"
    if show and k["broken"] and not right:
        print(f"  MISSED {k['kind']}: {k['about'][:60]} at {at}  unsure {len(said.get('unsure', []))}\n     clang: {k['said'][:2]}")
    if show and wrong:
        print(f"  WRONG {k['kind']}: {k['about'][:60]} at {at}\n     said: {wrong[:3]}")
print(f"{os.path.basename(ROOT)}: noticed {n['noticed']}/{n['breaks']}, alarms {n['alarms']}/{n['harmless']}, lines right {n['lines right']}, wrong {n['lines wrong']}")
