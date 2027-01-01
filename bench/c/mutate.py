"""Breaks a C or C++ project on purpose, one edit at a time, and asks `codescope check` and
clang what is wrong with it. clang only reads: nothing of the project is built or run.

  python3 -I mutate.py ROOT CODESCOPE REFDUMP [-n 60] [--seed 1] [--show 20] [--save FILE] [--cpp] [-- FLAGS]

Only sources that clang takes without an error to begin with are asked about. A line codescope
names is right if clang objects to it, or if it used what the edit took away (clang tells of an
undeclared function once and no more).

--save keeps each edit and what clang said of it, for `again.py` to ask another build about the same."""
import collections, concurrent.futures, json, os, random, re, subprocess, sys

args = sys.argv[1:]
flags = []
if "--" in args:
    flags = args[args.index("--") + 1:]
    args = args[:args.index("--")]
opt = {"-n": "60", "--seed": "1", "--show": "20", "--only": "", "--save": ""}
for k in list(opt):
    if k in args:
        i = args.index(k)
        opt[k] = args[i + 1]
        del args[i:i + 2]
CPP = "--cpp" in args
args = [a for a in args if a != "--cpp"]
ROOT, TOOL, DUMP = os.path.realpath(args[0]), args[1], args[2]
JOBS = 3
SRC = (".cc", ".cpp", ".cxx", ".c++") if CPP else (".c",)
HDR = (".h", ".hh", ".hpp", ".hxx", ".ipp", ".inl")
AWAY = re.compile(r"(^|/)catch\.hpp$|(^|/)(extlibs|vendor|vendored|third_party|third-party|thirdparty|3rdparty|external|extern|deps|subprojects|contrib|examples?|fuzz\w*|bench\w*)/")

def run(cmd, **k):
    return subprocess.run(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=ROOT, **k)

files = run(["git", "ls-files"]).stdout.decode().split("\n")
own = [f for f in files if f.endswith(SRC + HDR) and not AWAY.search(f)]
heads = sorted({""} | {d for f in own if f.endswith(HDR) for d in (os.path.dirname(f), f.rsplit("include/", 1)[0] + "include" if "include/" in f else "")}, key=lambda d: (d not in ("", "include", "src", "lib"), d.count("/"), d))
inc = [x for d in heads for x in ("-I", os.path.join(ROOT, d))]
base_flags = flags + inc + ["-w", "-Wno-error"]
pool = concurrent.futures.ThreadPoolExecutor(JOBS)

MSG = re.compile(r"^(.+?):(\d+):\d+: (fatal error|error|note): (.*)$")

def clang(tu):
    """The errors of one source: {(file, line): message}, macros' own lines included."""
    out = run(["/usr/bin/clang", "-fsyntax-only", "-ferror-limit=0", "-fno-caret-diagnostics", "-fmacro-backtrace-limit=0", "-ftemplate-backtrace-limit=0"]
              + (["-std=c++17"] if CPP and not any(f.startswith("-std") for f in flags) else []) + base_flags + [tu]).stderr.decode(errors="replace")
    got, last = {}, None
    for l in out.split("\n"):
        m = MSG.match(l)
        if not m:
            continue
        p = os.path.relpath(os.path.join(ROOT, m[1]), ROOT)
        if m[3] == "note":
            if last and ("expanded from" in m[4] or "in instantiation" in m[4]):
                got[(p, int(m[2]))] = last
            continue
        last = m[4]
        got[(p, int(m[2]))] = last
    return got

def deps(tu):
    out = run(["/usr/bin/clang", "-MM"] + base_flags + [tu]).stdout.decode(errors="replace")
    names = out.split(":", 1)[-1].replace("\\\n", " ").split()
    return {os.path.relpath(os.path.join(ROOT, n), ROOT) for n in names}

tus = [f for f in own if f.endswith(SRC)]
start = dict(zip(tus, pool.map(clang, tus)))
good = [t for t in tus if not start[t]]
need = dict(zip(good, pool.map(deps, good)))
seen = set().union(*need.values()) if need else set()
print(f"{os.path.basename(ROOT)}: {len(good)} of {len(tus)} sources clean")

# What clang makes of every name.
defs, refs = collections.defaultdict(dict), collections.defaultdict(dict)
comes = collections.defaultdict(set)
where = {}
ask = lambda *c: subprocess.run(c, stdout=subprocess.PIPE).stdout.decode().strip()
sdk = ["-isysroot", ask("xcrun", "--show-sdk-path"), "-resource-dir", ask("/usr/bin/clang", "-print-resource-dir")]
def dump(t):
    return run([DUMP, ROOT, t] + sdk + base_flags + (["-std=c++17"] if CPP and not any(f.startswith("-std") for f in flags) else [])).stdout.decode(errors="replace")
for t, out in zip(good, pool.map(dump, good)):
    gone = {}
    for l in out.split("\n"):
        p = l.split("\t")
        if p[0] == "D" and len(p) >= 8:
            defs[p[1]][(p[2], int(p[6]))] = (int(p[3]), p[4], p[5], p[7] == "1")
        elif p[0] == "R" and len(p) >= 7:
            refs[p[1]][(p[2], int(p[6]))] = (int(p[3]), p[4], p[5])
            if len(p) >= 9:
                comes[p[8]].add((p[2], int(p[3])))
        elif p[0] == "S" and len(p) >= 4:
            gone.setdefault(p[1], []).append((int(p[2]), int(p[3])))
    for f in need[t]:
        # Skipped only if every source that reads it skips it.
        mine = {n for a, b in gone.get(f, []) for n in range(a, b + 1)}
        where[f] = mine if f not in where else where[f] & mine

texts = {}
def text(f):
    if f not in texts:
        texts[f] = open(os.path.join(ROOT, f), "rb").read()
    return texts[f]

ours = {f for f in own if f in seen}
def there(at, name):
    f, off = at
    return f in ours and text(f)[off:off + len(name.encode())] == name.encode() and not re.match(rb"\w", text(f)[off + len(name.encode()):][:1] or b" ")

rnd = random.Random(int(opt["--seed"]))

def lines_of(usr):
    return {(f, l) for (f, _), (l, *_ ) in refs[usr].items()} | {(f, l) for (f, _), (l, *_ ) in defs[usr].items()}

def closing(t, i):
    """The end of the bracket that opens at `i`."""
    deep = 0
    for j in range(i, len(t)):
        if t[j:j + 1] in b"([{" and t[j:j + 1]:
            deep += 1
        elif t[j:j + 1] in b")]}" and t[j:j + 1]:
            deep -= 1
            if deep == 0:
                return j
    return -1

def edits():
    """(kind, what is edited [(file, offset, length, new)], the thing meant or None, harmless)"""
    kinds = collections.defaultdict(list)
    for u, d in defs.items():
        ds = [(at, x) for at, x in d.items() if there(at, x[1])]
        if not ds or len(ds) != len(d):
            continue
        name, kind = ds[0][1][1], ds[0][1][2]
        used = [at for at, x in refs[u].items() if there(at, name)]
        if name == "main" or not name or name.startswith("operator") or name.startswith("~"):
            continue
        # The numbers are those of `CXCursorKind`.
        k = {"8": "function", "30": "function", "21": "method", "2": "type", "3": "type", "4": "type", "5": "type", "20": "type", "31": "type", "36": "type",
             "6": "field", "7": "constant", "9": "variable", "501": "macro"}.get(kind)
        if not k:
            continue
        # Without a linkage of its own a variable is one of a function.
        if k == "variable" and "@" in u.split("#")[-1] and re.search(r"@F@|@S@.*@F@", u):
            if used:
                kinds["harmless: local renamed"].append((u, name, ds, used))
            continue
        if used:
            kinds["renamed " + k].append((u, name, ds, used))
            if k in ("function", "method"):
                kinds["parameter added"].append((u, name, ds, used))
                if any(x[3] for _, x in ds) and len(ds) > 1:
                    kinds["parameter added in the definition"].append((u, name, ds, used))
                kinds["harmless: body"].append((u, name, ds, used))
                kinds["harmless: renamed everywhere"].append((u, name, ds, used))
            if k == "field":
                kinds["field removed"].append((u, name, ds, used))
                kinds["harmless: field added"].append((u, name, ds, used))
                kinds["invented member"].append((u, name, ds, used))
            if k == "function":
                kinds["invented function"].append((u, name, ds, used))
                kinds["argument dropped"].append((u, name, ds, used))
            if k == "method":
                kinds["invented method"].append((u, name, ds, used))
                kinds["argument dropped, method"].append((u, name, ds, used))
            if k in ("constant", "variable", "macro"):
                kinds["invented name"].append((u, name, ds, used))
    for f in sorted(ours):
        for m in re.finditer(rb'^[ \t]*#[ \t]*include[ \t]*["<][^">\n]+[">][^\n]*', text(f), re.M):
            kinds["include dropped"].append((None, m[0].decode(errors="replace"), [((f, m.start()), None)], []))
        kinds["harmless: comment"].append((None, f, [((f, 0), None)], []))
    return kinds

def hidden(name):
    """Is there more of it in a branch that clang does not read? Then it is not gone."""
    w = re.compile(rb"(?<!\w)" + re.escape(name.encode()) + rb"(?!\w)")
    for f in ours:
        gone = where.get(f)
        if gone and any(text(f)[:m.start()].count(b"\n") + 1 in gone for m in w.finditer(text(f))):
            return True
    return False

def make(kind, one):
    u, name, ds, used = one
    if kind.startswith(("renamed", "parameter", "field")) and hidden(name):
        return None
    n = len(name.encode())
    new = (name + ("_ZZ" if name.isupper() else "_zz")).encode()
    f0, o0 = ds[0][0]
    if kind.startswith("renamed "):
        return [(f, o, n, new) for (f, o), _ in ds]
    if kind == "harmless: renamed everywhere":
        got = set()
        for f in own:
            t = text(f)
            got |= {(f, m.start()) for m in re.finditer(rb"(?<!\w)" + re.escape(name.encode()) + rb"(?!\w)", t)}
        return [(f, o, n, new) for f, o in got]
    if kind == "harmless: local renamed":
        return [(f, o, n, new) for (f, o) in {a for a, _ in ds} | set(used)]
    if kind.startswith("parameter added"):
        out = []
        for (f, o), x in ds:
            if "definition" in kind and not x[3]:
                continue
            t = text(f)
            i = o + n
            while t[i:i + 1].isspace():
                i += 1
            if t[i:i + 1] != b"(":
                return None
            e = closing(t, i)
            inner = t[i + 1:e].strip()
            if b"..." in inner:
                return None
            if inner in (b"", b"void"):
                out.append((f, i + 1, e - i - 1, b"int extra_zz"))
            elif CPP and b"=" in inner:
                return None
            else:
                out.append((f, e, 0, b", int extra_zz"))
        return out
    if kind == "field removed":
        t = text(f0)
        a, b = t.rfind(b"\n", 0, o0) + 1, t.find(b"\n", o0)
        line = t[a:b]
        if not re.match(rb"^[ \t]*[\w \t*:<>]+(\[[^\]]*\])*;[^;]*$", line) or b"," in line.split(b";")[0]:
            return None
        return [(f0, a, b - a, b"")]
    if kind == "harmless: field added":
        t = text(f0)
        a, b = t.rfind(b"\n", 0, o0) + 1, t.find(b"\n", o0)
        if not re.match(rb"^[ \t]*[\w \t*:<>]+(\[[^\]]*\])*;[^;]*$", t[a:b]):
            return None
        return [(f0, b, 0, b" int extra_zz;")] if b"//" not in t[a:b] and b"/*" not in t[a:b] else None
    if kind == "harmless: body":
        for (f, o), x in ds:
            if x[3]:
                t = text(f)
                i = t.find(b"{", o)
                if i < 0 or b";" in t[o:i]:
                    return None
                return [(f, i + 1, 0, b" { int extra_zz = 0; (void)extra_zz; }")]
        return None
    if kind == "harmless: comment":
        return [(f0, 0, 0, b"/* a note about this_zz(file) */ ")]
    if kind == "include dropped":
        return [(f0, o0, len(name.encode()), b"")]
    f, o = rnd.choice(sorted(used))
    if kind.startswith("invented"):
        return [(f, o, n, new)]
    if kind.startswith("argument dropped"):
        t = text(f)
        i = o + n
        if t[i:i + 1] != b"(":
            return None
        e = closing(t, i)
        inner = t[i + 1:e]
        deep, cut = 0, None
        for j, c in enumerate(inner):
            deep += c in b"([{"
            deep -= c in b")]}"
            if c == 44 and deep == 0:
                cut = j
        if cut is None or b"\n" in inner[cut:] or b'"' in inner:
            return None
        return [(f, i + 1 + cut, len(inner) - cut, b"")]
    return None

def apply(es):
    by = collections.defaultdict(list)
    for f, o, n, new in set(es):
        by[f].append((o, n, new))
    for f, x in by.items():
        t = text(f)
        for o, n, new in sorted(x, reverse=True):
            t = t[:o] + new + t[o + n:]
        open(os.path.join(ROOT, f), "wb").write(t)
    return set(by)

def restore(fs):
    for f in fs:
        open(os.path.join(ROOT, f), "wb").write(text(f))

kinds = edits()
if opt["--only"]:
    kinds = {k: v for k, v in kinds.items() if opt["--only"] in k}
order = []
pots = {k: rnd.sample(sorted(v, key=lambda x: (str(x[0]), x[1], x[2][0][0])), len(v)) for k, v in sorted(kinds.items())}
while len(order) < int(opt["-n"]) * 3 and any(pots.values()):
    for k in sorted(pots):
        if pots[k]:
            order.append((k, pots[k].pop()))

kept = [{"seen": sorted(seen), "where": {f: sorted(x) for f, x in where.items() if x}}]
tally = collections.Counter()
per = collections.defaultdict(collections.Counter)
shown = 0
done = 0
for kind, one in order:
    if done >= int(opt["-n"]):
        break
    es = make(kind, one)
    if not es:
        continue
    fs = apply(es)
    try:
        hit = [t for t in good if need[t] & fs]
        errs = {}
        for e in pool.map(clang, hit):
            errs.update(e)
        lost = set()
        if kind == "include dropped" and errs:
            lost = set().union(*(need[t] - d for t, d in zip(hit, pool.map(deps, hit))))
        got = run([TOOL, "check", "--json"], env={**os.environ, "RAYON_NUM_THREADS": "2"})
        try:
            said = json.loads(got.stdout)
        except ValueError:
            print("  no answer:", kind, one[1], got.stderr.decode()[:200])
            continue
    finally:
        restore(fs)
    harmless = kind.startswith("harmless")
    if harmless and errs:
        continue
    done += 1
    broken = bool(errs)
    truth = set(errs)
    if kind == "include dropped" and broken:
        truth |= {l for f in lost for l in comes[f]}
    if kind == "renamed type" and broken:
        truth |= {(f, x[0]) for u in refs if u.startswith(one[0] + "@") for (f, _), x in refs[u].items()}
    if one[0] and broken:
        truth |= lines_of(one[0]) if not kind.startswith(("invented", "argument")) else set()
    # A function that is not declared is told of once in a source, however often it is called.
    unknown = {w for m in errs.values() if re.search("undeclared|unknown type|no member|no type named|unknown class", m) for w in re.findall(r"'(\w+)'", m)[:1]}
    kept.append({"kind": kind, "about": one[1], "edits": [[f, o, n, new.decode("latin-1")] for f, o, n, new in sorted(set(es))], "broken": broken,
                 "truth": sorted(truth), "unknown": sorted(unknown), "abstract": any("abstract" in m for m in errs.values()),
                 "said": [f"{k[0]}:{k[1]} {v[:160]}" for k, v in list(errs.items())[:3]]})
    here = {(f, text(f)[:o].count(b"\n") + 1) for f, o, _, _ in es}
    lines, odd = set(), []
    for p in said["problems"] + [{"file": s["file"], "line": s["line"], "problem": "syntax"} for s in said["syntax_errors"]]:
        at = (p["file"], p["line"])
        if p["problem"] == "not defined":
            tally["said: not defined"] += 1
            continue
        if at in lines:
            continue
        lines.add(at)
        about = p.get("about")
        about = about.get("name", "") if isinstance(about, dict) else about or ""
        # clang tells of it where an object is made, and we where the class is.
        if p["problem"] == "lacks" and any("abstract" in m for m in errs.values()):
            truth.add(at)
        if at in truth or re.split(r"\W+", about)[-1] in unknown and p["problem"] in ("broken", "undeclared", "member", "follows"):
            truth.add(at)
            tally["lines right"] += 1
        elif p["file"] not in seen or p["line"] in where.get(p["file"], ()):
            tally["lines clang does not read"] += 1
        else:
            tally["lines wrong"] += 1
            odd.append((p["problem"], at, p.get("about")))
    judged = {l for l in lines if l in truth}
    c = per[kind]
    if broken:
        c["breaks"] += 1
        c["noticed"] += bool(judged)
        real = {k for k in errs if k[0] in ours}
        tally["clang's lines"] += len(real)
        tally["clang's lines found"] += len(real & lines)
    else:
        c["harmless"] += 1
        c["alarms"] += bool(odd)
    miss = broken and not judged
    if (miss or odd) and shown < int(opt["--show"]):
        shown += 1
        print(f"  {'MISSED' if miss else 'WRONG'} {kind}: {one[1][:60]} at {sorted(here)[0][0]}:{sorted(here)[0][1]}")
        if miss:
            print("     clang:", [f"{k[0]}:{k[1]} {v[:80]}" for k, v in list(errs.items())[:2]], "unsure:", len(said.get("unsure", [])))
        for o in odd[:3]:
            print("     said:", o[0], f"{o[1][0]}:{o[1][1]}", (o[2] if isinstance(o[2], str) else (o[2] or {}).get("name")))
if opt["--save"]:
    json.dump(kept, open(opt["--save"], "w"))
for k, c in sorted(per.items()):
    print(f"  {k:42} " + (f"noticed {c['noticed']} of {c['breaks']}  " if c["breaks"] else "") + (f"alarms {c['alarms']} of {c['harmless']}" if c["harmless"] else ""))
b, n = sum(c["breaks"] for c in per.values()), sum(c["noticed"] for c in per.values())
h, a = sum(c["harmless"] for c in per.values()), sum(c["alarms"] for c in per.values())
print(f"TOTAL {os.path.basename(ROOT)}: noticed {n}/{b}, alarms {a}/{h}, " + ", ".join(f"{k} {v}" for k, v in sorted(tally.items())))
