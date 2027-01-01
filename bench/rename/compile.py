#!/usr/bin/env python3
"""Does the compiler accept the project after `codescope rename`?

    compile.py CODESCOPE DIR N SEED -- COMMAND...

DIR is a clean git clone that is changed and put back, N times. COMMAND ends with 0 when all is well,
as it has to at the beginning. Names are drawn at random from all that something in the project uses."""
import collections, json, os, random, re, subprocess, sys, tempfile

i = sys.argv.index("--")
(tool, d, n, seed), cmd = sys.argv[1:i], sys.argv[i + 1 :]
run = lambda *a: subprocess.run(a, cwd=d, capture_output=True, text=True)
assert not run("git", "status", "--porcelain").stdout, "not a clean clone"
first = run(*cmd)
assert first.returncode == 0, first.stdout[-2000:] + first.stderr[-2000:]
dump = tempfile.mktemp()
run(tool, "debug", ".", "--dump", dump)
uses = collections.Counter(t for _, _, to, _ in json.load(open(dump))["proven"] for t in to[:1])
os.remove(dump)
exts = (".go", ".rs", ".ts", ".tsx", ".java", ".cs", ".c", ".h", ".js")
all_ = sorted(t for t in uses if t.rsplit(":", 1)[0].endswith(exts))
random.Random(int(seed)).shuffle(all_)
got = collections.Counter()
for what in all_:
    if got["accepted"] + got["rejected"] >= int(n):
        break
    plan = run(tool, "rename", what, "zq_new")
    m = re.search(r": `([^`]+)` to `", plan.stdout)
    if not m:
        got["not asked: " + (plan.stderr or plan.stdout).strip().split("\n")[0][:46].split("`")[0]] += 1
        continue
    old = m[1]
    new = ("Zq" if old[0].isupper() else "zq") + old[0].upper() + old[1:]
    out = run(tool, "rename", what, new, "--write").stdout
    if "Written." not in out:
        got["refused"] += 1
        print("refused", what, old, "|", out.split("\n")[2].strip()[:110])
        continue
    ok = run(*cmd)
    got["accepted" if ok.returncode == 0 else "rejected"] += 1
    e = re.search(r"\d+ edits? in \d+ files?", out)
    got["edits"] += int(e[0].split()[0])
    if ok.returncode:
        maybe = "maybe" if "may be meant" in out else ""
        err = [l for l in (ok.stdout + ok.stderr).splitlines() if "error" in l.lower() or old in l or new in l]
        print("REJECTED", what, old, e[0], maybe, "|", *[l.strip()[:150] for l in err[:3]], sep="\n    ")
    run("git", "checkout", "-q", "--", ".")
    run("git", "clean", "-fdq")
print(d.rstrip("/").split("/")[-1], dict(got))
