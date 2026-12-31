"""How far the references codescope proves agree with libclang's.

  python3 -I score.py ROOT CODESCOPE REFDUMP [--misses 10] [--cpp] [-- FLAGS]

Only sources that clang takes without an error are asked about, and only names written out in
the files themselves, not those a macro makes."""
import collections, concurrent.futures, json, os, re, subprocess, sys, tempfile

args = sys.argv[1:]
flags = []
if "--" in args:
    flags = args[args.index("--") + 1:]
    args = args[:args.index("--")]
show = 0
if "--misses" in args:
    i = args.index("--misses")
    show = int(args[i + 1])
    del args[i:i + 2]
CPP = "--cpp" in args
args = [a for a in args if a != "--cpp"]
ROOT, TOOL, DUMP = os.path.realpath(args[0]), args[1], args[2]
SRC = (".cc", ".cpp", ".cxx", ".c++") if CPP else (".c",)
HDR = (".h", ".hh", ".hpp", ".hxx", ".ipp", ".inl")
AWAY = re.compile(r"(^|/)(vendor|vendored|third_party|third-party|thirdparty|3rdparty|external|extern|deps|subprojects|contrib|examples?|fuzz\w*|bench\w*)/")

def run(cmd):
    return subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=ROOT)

own = [f for f in run(["git", "ls-files"]).stdout.decode().split("\n") if f.endswith(SRC + HDR) and not AWAY.search(f)]
heads = sorted({""} | {d for f in own if f.endswith(HDR) for d in (os.path.dirname(f), f.rsplit("include/", 1)[0] + "include" if "include/" in f else "")}, key=lambda d: (d not in ("", "include", "src", "lib"), d.count("/"), d))
ask = lambda *c: subprocess.run(c, stdout=subprocess.PIPE).stdout.decode().strip()
sdk = ["-isysroot", ask("xcrun", "--show-sdk-path"), "-resource-dir", ask("/usr/bin/clang", "-print-resource-dir")]
more = sdk + flags + [x for d in heads for x in ("-I", os.path.join(ROOT, d))] + ["-w"]
if CPP and not any(f.startswith("-std") for f in flags):
    more.append("-std=c++17")
with concurrent.futures.ThreadPoolExecutor(3) as pool:
    outs = list(pool.map(lambda t: run([DUMP, ROOT, t] + more), [f for f in own if f.endswith(SRC)]))
defs, refs, read = collections.defaultdict(set), collections.defaultdict(set), 0
names = {}
for o in outs:
    clean = not o.stderr.strip()
    read += clean
    for l in o.stdout.decode(errors="replace").split("\n"):
        p = l.split("\t")
        # Parameters of a template are names of their own block.
        if p[0] == "D" and len(p) >= 8 and p[5] not in ("27", "28", "29"):
            defs[p[1]].add(f"{p[2]}:{p[3]}")
        elif p[0] == "R" and len(p) >= 7 and clean:
            refs[(p[2], int(p[6]))].add(p[1])
            names[(p[2], int(p[6]))] = (int(p[3]), p[4], p[5])
with tempfile.NamedTemporaryFile(suffix=".json") as f:
    run([TOOL, "debug", ".", "--dump", f.name])
    dump = json.load(open(f.name))
proven = collections.defaultdict(set)
for p, o, to, *_ in dump["proven"] + dump["keys"]:
    proven[(p, o)] |= set(to)
maybe = {(p, o) for p, o, *_ in dump["possible"]}
good = miss = wrong = perhaps = 0
kinds, bad = collections.Counter(), []
missed = []
own = set(own)
for at, usrs in refs.items():
    if at[0] not in own:
        continue
    want = set().union(*(defs[u] for u in usrs))
    if not any(w.rsplit(":", 1)[0] in own for w in want):
        continue
    got = proven.get(at)
    if got and got & want:
        good += 1
    elif got:
        wrong += 1
        bad.append((at, names[at], sorted(got)[:2], sorted(want)[:2]))
    elif at in maybe:
        perhaps += 1
    else:
        miss += 1
        kinds[names[at][2]] += 1
        missed.append((at, names[at], sorted(want)[:2]))
all_ = good + miss + wrong + perhaps
print(f"{os.path.basename(ROOT)}: {read} of {len(outs)} sources; {all_} references: found {good} ({100 * good / max(all_, 1):.1f}%), "
      f"possible {perhaps}, missed {miss}, to something else {wrong} (right when sure {100 * good / max(good + wrong, 1):.2f}%)")
if show:
    step = lambda v: v[:: max(1, len(v) // show)][:show]
    for at, n, want in step(missed):
        print(f"  missed {at[0]}:{n[0]} {n[1]} -> {want}")
    for at, n, got, want in step(bad):
        print(f"  other  {at[0]}:{n[0]} {n[1]} -> {got}, not {want}")
