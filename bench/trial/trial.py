#!/usr/bin/env python3
"""Do agents finish their work better with codescope? The same agent and the same tasks, with it and without.

  python3 -I trial.py TASKS.json SOURCES PYRIGHT_DIR CODESCOPE OUT.jsonl --model sonnet --each 1.00 --total 20
  python3 -I trial.py --sum OUT.jsonl

`list`: name every call of a function. `change`: give it a parameter that must be given, and bring all its callers along.
Pyright judges both. Each run has a fresh copy of the project, in a folder of its own, with the settings of that project only.
With codescope, the copy is what `codescope install claude` leaves. Nothing in the task says to use it.

It costs money. Before each pair it makes sure that both could spend all they may and the total would still hold."""
import argparse, ast, collections, json, os, re, shutil, subprocess, sys, tempfile, time

LIST = """In this project, find every call of `{full}`, which is defined in {file}:{line}.
Only calls of that very function count: not calls of others that have the same name, not its definition, not mentions in text. Tests count too.
Change no file. End with the complete list, one `path:line` on each line, where line is the one on which the name stands, inside one ``` block."""
CHANGE = """Give `{full}`, which is defined in {file}:{line}, a new keyword-only parameter `trace_id` that must be given: no default value.
Then bring every call of it in this project along, tests too, by passing `trace_id=None`. Methods that override it need the parameter too.
Do not change functions that only have the same name. Nothing needs to be done with the value. The work is done when no call is left that would fail."""
MAY = ["Read", "Edit", "Write", "Grep", "Glob", "Bash(grep:*)", "Bash(rg:*)", "Bash(git grep:*)", "Bash(git diff:*)", "Bash(git status:*)",
       "Bash(ls:*)", "Bash(cat:*)", "Bash(head:*)", "Bash(wc:*)"]
RULES = {"reportCallIssue", "reportAttributeAccessIssue", "reportUndefinedVariable", "reportArgumentType", "reportIncompatibleMethodOverride"}


def errors(pyright, d, files):
    """What pyright objects to in these files: what it says and how often, without where."""
    conf = {"include": sorted(files), "typeCheckingMode": "off", **{r: "error" for r in RULES}}
    with open(os.path.join(d, ".trial.json"), "w") as f:
        json.dump(conf, f)
    out = subprocess.run(["node", "--max-old-space-size=6000", f"{pyright}/index.js", "-p", ".trial.json", "--outputjson"], cwd=d, capture_output=True, text=True).stdout
    os.remove(os.path.join(d, ".trial.json"))
    got = json.loads(out)["generalDiagnostics"]
    root = os.path.realpath(d)
    return collections.Counter((os.path.relpath(x["file"], root), x.get("rule") or "syntax", x["message"]) for x in got if x["severity"] == "error")


def judge(t, d, answer, pyright, before):
    if t["what"] == "list":
        said = set()
        for block in re.findall(r"```\w*\n(.*?)```", answer, re.S)[-1:]:
            for l in block.splitlines():
                if m := re.match(r"\W*(?:\./)?([\w./-]+\.pyi?):(\d+)", l):
                    said.add(f"{m[1]}:{m[2]}")
        want, unclear = set(t["calls"]), set(t["unclear"])
        wrong = said - want - unclear
        return dict(right=want <= said and not wrong, found=len(said & want), of=len(want), wrong=len(wrong), unclear=len(said & unclear))
    files = {c.rsplit(":", 1)[0] for c in t["calls"]} | {t["file"]}
    edited = subprocess.run(["git", "diff", "--name-only", "HEAD"], cwd=d, capture_output=True, text=True).stdout.split()
    edited = {f for f in edited if f.endswith(".py")}
    was = before(files | edited)
    new = errors(pyright, d, {f for f in files | edited if os.path.exists(os.path.join(d, f))}) - was
    # The function itself has it, and it has no default.
    try:
        tree = ast.parse(open(os.path.join(d, t["file"])).read())
    except (OSError, SyntaxError):
        tree = ast.Module([], [])
    owner = t["full"].rpartition(".")[0]
    within = [c for c in ast.walk(tree) if isinstance(c, ast.ClassDef) and c.name == owner] if owner else [tree]
    defs = [n for c in within for n in c.body if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef)) and n.name == t["name"]]
    has = any(p.arg == "trace_id" and v is None for n in defs for p, v in zip(n.args.kwonlyargs, n.args.kw_defaults))
    left = sum(n for (f, rule, m), n in new.items() if rule == "reportCallIssue" and '"trace_id"' in m and "missing" in m.lower())
    return dict(right=has and not new, has=has, found=max(0, len(t["calls"]) - left) if has else 0, of=len(t["calls"]), wrong=sum(new.values()) - left,
                new=[" | ".join(k) for k in list(new)[:6]])


def run(t, arm, a, before):
    d = tempfile.mkdtemp(prefix="trial-")
    try:
        d = os.path.join(d, t["project"])
        subprocess.run(["cp", "-Rc", os.path.join(a.sources, t["project"]), d], check=True)
        for f in ("CLAUDE.md", ".claude", ".mcp.json", "AGENTS.md"):
            p = os.path.join(d, f)
            shutil.rmtree(p) if os.path.isdir(p) and not os.path.islink(p) else os.path.lexists(p) and os.remove(p)
        mcp = '{"mcpServers":{}}'
        if arm == "with":
            subprocess.run([a.codescope, "install", "claude"], cwd=d, check=True, capture_output=True)
            mcp = os.path.join(d, ".mcp.json")
        git = ["git", "-c", "user.name=trial", "-c", "user.email=trial@localhost", "-c", "commit.gpgsign=false"]
        subprocess.run([*git, "add", "-A"], cwd=d, capture_output=True)
        subprocess.run([*git, "commit", "-qm", "start", "--no-verify", "--allow-empty"], cwd=d, check=True, capture_output=True)
        may = MAY + (["mcp__codescope"] if arm == "with" else [])
        cmd = [a.agent, "-p", (LIST if t["what"] == "list" else CHANGE).format(**t), "--model", a.model, "--output-format", "json", "--max-budget-usd", f"{a.each:.2f}",
               "--setting-sources", "project", "--strict-mcp-config", "--mcp-config", mcp, "--no-session-persistence", "--permission-mode", "acceptEdits",
               "--tools", "Read,Edit,Write,Grep,Glob,Bash", "--allowedTools", ",".join(may)]
        env = {k: v for k, v in os.environ.items() if not k.startswith("CLAUDE") or k == "CLAUDE_CONFIG_DIR"}
        start = time.time()
        try:
            r = subprocess.run(cmd, cwd=d, env=env, capture_output=True, text=True, timeout=a.minutes * 60, stdin=subprocess.DEVNULL)
            j = json.loads(r.stdout) if r.stdout.strip().startswith("{") else dict(subtype="no answer", result=(r.stdout + r.stderr)[-300:])
        except subprocess.TimeoutExpired:
            j = dict(subtype="too long")
        row = dict(project=t["project"], what=t["what"], kind=t["kind"], full=t["full"], arm=arm, model=a.model, end=j.get("subtype"), cost=j.get("total_cost_usd"),
                   turns=j.get("num_turns"), seconds=round(time.time() - start, 1), refused=len(j.get("permission_denials") or []))
        row.update(judge(t, d, j.get("result") or "", a.pyright, before))
        if row["end"] != "success":
            row["said"] = str(j.get("result"))[:300]
        return row
    finally:
        shutil.rmtree(os.path.dirname(d))


def summed(rows):
    for what in ("list", "change"):
        for kind in ("one of its name", "a shared name", None):
            for arm in ("without", "with"):
                v = [r for r in rows if r["what"] == what and r["arm"] == arm and kind in (None, r["kind"])]
                if v:
                    mid = lambda k: sorted(r[k] or 0 for r in v)[len(v) // 2]
                    print(f"{what:7} {kind or 'all':16} {arm:8} all right {sum(r['right'] for r in v)}/{len(v)}  calls {sum(r['found'] for r in v)}/{sum(r['of'] for r in v)}"
                          f"  wrong {sum(r['wrong'] for r in v)}  cost {sum(r['cost'] or 0 for r in v):.2f}  middle: {mid('turns')} turns, {mid('seconds')} s")
    by = collections.defaultdict(dict)
    for r in rows:
        by[r["project"], r["what"], r["full"]][r["arm"]] = r["right"]
    both = [v for v in by.values() if len(v) == 2]
    print(f"pairs {len(both)}: only with it {sum(v['with'] > v['without'] for v in both)}, only without it {sum(v['with'] < v['without'] for v in both)}")


def main():
    if sys.argv[1:2] == ["--sum"]:
        return summed([json.loads(l) for l in open(sys.argv[2])])
    p = argparse.ArgumentParser()
    for x in ("tasks", "sources", "pyright", "codescope", "out"):
        p.add_argument(x, type=os.path.abspath)
    p.add_argument("--model", required=True)
    p.add_argument("--each", type=float, required=True, help="dollars one run may spend")
    p.add_argument("--total", type=float, required=True, help="dollars all runs together may spend")
    p.add_argument("--minutes", type=int, default=10)
    p.add_argument("--agent", default="claude")
    a = p.parse_args()
    rows = [json.loads(l) for l in open(a.out)] if os.path.exists(a.out) else []
    # A run that did not say what it cost is taken to have cost all it might.
    spent = sum(a.each if r["cost"] is None else r["cost"] for r in rows)
    done = {(r["project"], r["what"], r["full"], r["arm"]) for r in rows}
    memo = {}
    for i, t in enumerate(json.load(open(a.tasks))):
        src = os.path.join(a.sources, t["project"])

        def before(files):
            k = (t["project"], *sorted(files))
            if k not in memo:
                memo[k] = errors(a.pyright, src, {f for f in files if os.path.exists(os.path.join(src, f))})
            return memo[k]

        arms = [x for x in (("with", "without") if i % 2 else ("without", "with")) if (t["project"], t["what"], t["full"], x) not in done]
        # The limit of one run is looked at between its steps, so the last step may go a little over.
        if spent + a.each * 1.25 * len(arms) > a.total:
            print(f"stopped: {spent:.2f} spent, and the next pair could go over {a.total:.2f}")
            break
        for arm in arms:
            r = run(t, arm, a, before)
            spent += a.each if r["cost"] is None else r["cost"]
            rows.append(r)
            with open(a.out, "a") as f:
                f.write(json.dumps(r) + "\n")
            print(f"{r['project']:8} {r['what']:6} {r['full'][:34]:34} {arm:8} {'right' if r['right'] else 'not'} {r['found']}/{r['of']} wrong {r['wrong']} "
                  f"{r['end']} ${r['cost'] or 0:.2f} {r['seconds']} s, total ${spent:.2f}", flush=True)
    summed(rows)


main()
