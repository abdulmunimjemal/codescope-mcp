#!/usr/bin/env python3
"""Which files change along with this one: code-review-graph's test, by its rules.

    together.py CODESCOPE REPOS COMMITS.txt [LAST]

COMMITS.txt has lines "repo sha". The project is put where it was before the commit, `codescope history`
is asked about the first code file of the commit, and its answer is compared with the other files the
commit changed. With LAST, that many of the latest commits of each project with 2 to 20 files instead."""
import re, statistics, subprocess, sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

tool, repos = Path(sys.argv[1]).resolve(), Path(sys.argv[2]).resolve()
CODE = (".py", ".js", ".ts", ".tsx", ".jsx", ".go", ".java", ".rs", ".c", ".h", ".cc", ".cpp", ".cs", ".php")


def git(r, *a):
    return subprocess.run(["git", "-C", str(r), *a], capture_output=True, text=True).stdout


def one_repo(job):
    r, shas = job
    out = []
    for sha in shas:
        changed = sorted(git(repos / r, "diff", "--name-only", f"{sha}~1", sha).split())
        # Theirs takes the first file that has a function or a class in it.
        code = [f for f in changed if f.endswith(CODE)]
        full = (f for f in code if re.search(r"\b(def|class|function|func|fn|interface|struct)\b|=>|\) \{", git(repos / r, "show", f"{sha}:{f}")))
        seed = next(full, None)
        if len(changed) < 2 or not seed:
            continue
        subprocess.run(["git", "-C", str(repos / r), "checkout", "-qf", f"{sha}~1"], check=True)
        said = subprocess.run([tool, "history", seed, "--root", str(repos / r)], capture_output=True, text=True).stdout
        got = {m[1] for m in re.finditer(r"^    \d+ times?: (\S+)", said, re.M)} - {seed}
        want = set(changed) - {seed}
        hit = len(got & want)
        p, c = hit / max(len(got), 1), hit / len(want)
        out.append((r, sha[:9], seed, len(got), len(want), hit, p, c, 2 * p * c / max(p + c, 0.001)))
    return out


jobs = {}
for l in open(sys.argv[3]):
    r, sha = l.split()
    jobs.setdefault(r, []).append(sha)
if len(sys.argv) > 4:
    for r in jobs:
        log = git(repos / r, "log", "--no-merges", "--format=%x00%H", "--name-only", "-n", "2000", "origin/HEAD").split("\0")[1:]
        many = [(x.split()[0], len(x.split()) - 1) for x in log]
        jobs[r] = [s for s, n in many if 2 <= n <= 20][: int(sys.argv[4])]
with ThreadPoolExecutor(4) as ex:
    rows = [x for v in ex.map(one_repo, jobs.items()) for x in v]
if len(rows) < 30:
    for x in rows:
        print(*x[:6], *(f"{v:.2f}" for v in x[6:]))
print(f"{len(rows)} commits: precision {statistics.mean(x[6] for x in rows):.3f}, recall {statistics.mean(x[7] for x in rows):.3f}, F1 {statistics.mean(x[8] for x in rows):.3f}")
