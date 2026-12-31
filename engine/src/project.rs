//! From a directory to a linked project, in one pass.

use crate::extract::extract;
use crate::facts::*;
use crate::link::{Dest, File, Links, link};
use oxc_resolver::{ResolveOptions, Resolver, TsconfigDiscovery};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const EXTS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "py", "go"];
/// Bigger files are bundles or generated data, and are reported as skipped.
const MAX_BYTES: u64 = 2_000_000;

pub struct Project {
    pub root: PathBuf,
    /// The project's own files, then those of installed packages it uses.
    pub files: Vec<File>,
    /// How many are its own.
    pub own: usize,
    pub links: Links,
    pub skipped: Vec<String>,
    pub times: Times,
}

impl Project {
    pub fn own(&self) -> &[File] {
        &self.files[..self.own]
    }

    /// Python: is `name` a compiled module beside installed package `d`?
    fn is_compiled(&self, d: u32, f: u32, spec: &Str, name: Name) -> bool {
        let sub = self.files[f as usize].facts.subs.get(&(spec.clone(), name));
        let (Some(sub), Some((dir, _))) = (sub.and_then(|s| s.rsplit('.').next()), self.files[d as usize].path.rsplit_once('/')) else {
            return false;
        };
        let named = |n: std::ffi::OsString| n.to_str().is_some_and(|n| n.strip_prefix(sub).is_some_and(|r| r.starts_with('.')));
        std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| named(e.file_name()))
    }

    /// Does `(module, name)` in file `f` ask a project file for something it does not export?
    pub fn is_missing(&self, f: u32, (spec, name): &(Str, Name)) -> bool {
        let file = &self.files[f as usize];
        if file.facts.go {
            return matches!(file.dests.get(spec), Some(Dest::Missing));
        }
        if file.facts.py {
            let sub = file.facts.subs.get(&(spec.clone(), *name)).and_then(|s| file.dests.get(s));
            return match file.dests.get(spec) {
                _ if matches!(sub, Some(Dest::File(_))) => false,
                Some(Dest::File(d)) if *d >= self.own as u32 && self.is_compiled(*d, f, spec, *name) => false,
                Some(Dest::File(d)) => {
                    *name != crate::facts::WHOLE
                        && (*d < self.own as u32 || crate::link::closed(&self.files, *d, 0))
                        && (!self.files[*d as usize].path.starts_with(crate::outside::TYPESHED) || crate::link::std_lacks(spec, *name))
                        && !crate::link::exports(&self.files, *d, *name)
                        && !crate::link::exports(&self.files, *d, crate::facts::name("__getattr__"))
                }
                Some(Dest::Missing) => *name == crate::facts::WHOLE,
                Some(Dest::External) => crate::link::std_lacks(spec, *name) && !(*name == crate::facts::WHOLE && spec.is_empty()),
                _ => false,
            };
        }
        match file.dests.get(spec) {
            // Only an ES module written here can be without a default: a CommonJS one is
            // its own, and a declaration does not say which of the two it describes.
            Some(Dest::File(d)) if *name == crate::facts::name("default") => {
                let to = &self.files[*d as usize];
                *d < self.own as u32
                    && to.facts.is_module
                    && ![".d.ts", ".d.mts", ".d.cts"].iter().any(|e| to.path.ends_with(e))
                    && !crate::link::exports(&self.files, *d, *name)
            }
            // Any module can be required whole.
            Some(Dest::File(d)) => {
                ![crate::facts::name("module.exports"), crate::facts::WHOLE].contains(name) && !crate::link::exports(&self.files, *d, *name)
            }
            Some(Dest::Missing) => {
                // What a build will put there is not missing.
                spec.starts_with('.')
                    && supported_or_bare(spec)
                    && !spec.split('/').any(|p| matches!(p, "dist" | "build" | "lib" | "out" | "generated" | "__generated__" | "types"))
            }
            _ => false,
        }
    }
}

/// `./style.css` is somebody else's business; `./store` and `./store.js` are ours.
fn supported_or_bare(spec: &str) -> bool {
    let last = spec.rsplit('/').next().unwrap_or(spec);
    !last.contains('.') || supported(last)
}

#[derive(Default, Debug, Clone, Copy)]
pub struct Times {
    pub walk: Duration,
    pub parse: Duration,
    pub resolve: Duration,
    pub link: Duration,
}

fn is_noise(name: &str) -> bool {
    matches!(name, "node_modules" | "__pycache__" | "site-packages" | "venv")
        // What tools keep for themselves. Other hidden folders hold hooks, stories and scripts.
        || matches!(
            name,
            ".git" | ".hg" | ".svn" | ".jj" | ".next" | ".nuxt" | ".output" | ".svelte-kit" | ".astro" | ".angular" | ".expo" | ".turbo" | ".nx"
                | ".parcel-cache" | ".vercel" | ".netlify" | ".wrangler" | ".serverless" | ".cache" | ".yarn" | ".pnpm-store" | ".pnp" | ".npm"
                | ".venv" | ".tox" | ".nox" | ".eggs" | ".mypy_cache" | ".pytest_cache" | ".ruff_cache" | ".ipynb_checkpoints" | ".hypothesis"
                | ".gradle" | ".terraform" | ".direnv" | ".devenv" | ".codescope" | ".codegraph" | ".worktrees"
        )
}

/// Another checkout of the project inside it: agents put theirs in `.claude/worktrees`.
fn is_worktree(dir: &Path) -> bool {
    let link = dir.join(".git");
    link.is_file() && std::fs::read_to_string(link).is_ok_and(|t| t.contains("/worktrees/"))
}

/// Folders that usually hold output. Git ignores them when they do, so what is
/// left is taken seriously if it is a language nothing is compiled to.
fn is_output(p: &Path) -> bool {
    let has = |names: &[&str]| p.components().any(|c| c.as_os_str().to_str().is_some_and(|c| names.contains(&c)));
    match p.extension().and_then(|x| x.to_str()) {
        Some("go") => has(&["vendor"]),
        // `setup.py build` copies the package to `build/lib`.
        Some("py" | "pyi") => p.components().zip(p.components().skip(1)).any(|(a, b)| {
            a.as_os_str() == "build" && b.as_os_str().to_str().is_some_and(|b| b.starts_with("lib") || b.starts_with("bdist"))
        }),
        _ => !is_typescript(p) && has(&["dist", "build", "coverage", "out", "vendor"]),
    }
}

fn is_typescript(p: &Path) -> bool {
    let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    [".ts", ".tsx", ".mts", ".cts"].iter().any(|e| n.ends_with(e)) && ![".d.ts", ".d.mts", ".d.cts"].iter().any(|e| n.ends_with(e))
}

fn walk(root: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let kept = std::thread::spawn({
        let root = root.to_path_buf();
        move || crate::git::kept(&root)
    });
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| {
            !(e.file_type().is_some_and(|t| t.is_dir())
                && e.depth() > 0
                && (is_noise(&e.file_name().to_string_lossy()) || is_worktree(e.path())))
        })
        .build_parallel()
        .run(|| {
            let tx = tx.clone();
            Box::new(move |e| {
                if let Ok(e) = e
                    && e.file_type().is_some_and(|t| t.is_file())
                    && e.path().extension().and_then(|x| x.to_str()).is_some_and(|x| EXTS.contains(&x))
                    && !is_output(e.path().strip_prefix(root).unwrap_or(e.path()))
                {
                    let big = e.metadata().is_ok_and(|m| m.len() > MAX_BYTES);
                    let _ = tx.send((e.into_path(), big));
                }
                ignore::WalkState::Continue
            })
        });
    drop(tx);
    let mut files = vec![];
    let mut skipped = vec![];
    for (p, big) in rx {
        if big { skipped.push(rel(root, &p)) } else { files.push(p) }
    }
    // A rule like `gh` also matches `internal/gh`, which is part of the project all the same.
    for path in kept.join().unwrap_or_default() {
        let p = root.join(&path);
        let in_noise = || Path::new(&path).ancestors().skip(1).filter_map(|a| a.file_name()).any(|n| is_noise(&n.to_string_lossy()));
        if p.extension().and_then(|x| x.to_str()).is_some_and(|x| EXTS.contains(&x))
            && !is_output(Path::new(&path))
            && !in_noise()
            && let Ok(m) = std::fs::metadata(&p)
            && m.is_file()
        {
            if m.len() > MAX_BYTES { skipped.push(path) } else { files.push(p) }
        }
    }
    files.sort_unstable();
    files.dedup();
    skipped.sort_unstable();
    (files, skipped)
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

/// With `CODESCOPE_TRACE` set: when `what` was done, and the memory held then.
pub fn trace(what: &str) {
    static START: std::sync::OnceLock<Option<Instant>> = std::sync::OnceLock::new();
    if let Some(t) = START.get_or_init(|| std::env::var_os("CODESCOPE_TRACE").map(|_| Instant::now())) {
        let me = std::process::id().to_string();
        let rss = std::process::Command::new("ps").args(["-o", "rss=", "-p", &me]).output();
        let kb: u64 = rss.ok().and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok()).unwrap_or_default();
        eprintln!("{:6} ms {:6} MB  {what}", t.elapsed().as_millis(), kb / 1024);
    }
}

const CONDITIONS: [&str; 7] = ["source", "types", "import", "module", "node", "default", "require"];

fn resolver() -> Resolver {
    let ext = |s: &str| s.to_string();
    Resolver::new(ResolveOptions {
        tsconfig: Some(TsconfigDiscovery::Auto),
        extensions: [".ts", ".tsx", ".d.ts", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".json"].map(ext).to_vec(),
        extension_alias: vec![
            (".js".into(), [".ts", ".tsx", ".js", ".jsx", ".d.ts"].map(ext).to_vec()),
            (".jsx".into(), [".tsx", ".jsx"].map(ext).to_vec()),
            (".mjs".into(), [".mts", ".mjs"].map(ext).to_vec()),
            (".cjs".into(), [".cts", ".cjs"].map(ext).to_vec()),
        ],
        condition_names: CONDITIONS.map(ext).to_vec(),
        main_fields: ["source", "types", "module", "main"].map(ext).to_vec(),
        ..Default::default()
    })
}

/// One file's facts, shared between snapshots of the project.
#[derive(Clone)]
pub struct Parsed {
    pub path: String,
    pub facts: Arc<FileFacts>,
}

/// What identifies a file's content without reading it.
#[derive(PartialEq, Eq, Clone, Copy)]
struct Stamp(u64, std::time::SystemTime, u64);

fn stamp(m: &std::fs::Metadata) -> Option<Stamp> {
    #[cfg(unix)]
    let (ino, changed) = {
        use std::os::unix::fs::MetadataExt;
        (m.ino(), m.ctime_nsec() as u64 ^ (m.ctime() as u64).rotate_left(32))
    };
    #[cfg(not(unix))]
    let (ino, changed) = (0u64, 0u64);
    Some(Stamp(m.len() ^ ino.rotate_left(24), m.modified().ok()?, changed))
}

/// Facts by path, for a process that answers more than once. Facts depend only
/// on a file's own text, so reusing them can never make an answer stale.
#[derive(Default)]
pub struct Cache {
    own: Mutex<FxHashMap<PathBuf, (Stamp, Arc<FileFacts>)>>,
    installed: crate::outside::Installed,
}

/// Every source file under `root`, parsed, and the files left out.
pub fn read(root: &Path, cache: Option<&Cache>, times: &mut Times) -> (Vec<Parsed>, Vec<String>) {
    let t = Instant::now();
    trace("start");
    let (paths, mut skipped) = walk(root);
    times.walk = t.elapsed();
    let t = Instant::now();
    let parsed: Vec<Result<Parsed, String>> = paths
        .par_iter()
        .map(|p| {
            let path = rel(root, p);
            let st = cache.and_then(|_| stamp(&std::fs::metadata(p).ok()?));
            if let (Some(c), Some(st)) = (cache, st)
                && let Some((old, facts)) = c.own.lock().expect("cache").get(p)
                && *old == st
            {
                return Ok(Parsed { path, facts: facts.clone() });
            }
            let Ok(b) = std::fs::read(p) else {
                return Err(path);
            };
            // One file that trips the parser must not take the others down.
            let text = String::from_utf8_lossy(&b);
            let Ok(facts) = std::panic::catch_unwind(|| extract(&path, &text)) else {
                return Err(path);
            };
            let facts = Arc::new(facts.fit());
            if let (Some(c), Some(st)) = (cache, st) {
                c.own.lock().expect("cache").insert(p.clone(), (st, facts.clone()));
            }
            Ok(Parsed { path, facts })
        })
        .collect();
    let mut files = Vec::with_capacity(parsed.len());
    for p in parsed {
        match p {
            Ok(f) => files.push(f),
            Err(p) => skipped.push(p),
        }
    }
    times.parse = t.elapsed();
    trace("read");
    (files, skipped)
}

pub fn parse_text(path: &str, text: &str) -> Parsed {
    Parsed { path: path.to_string(), facts: Arc::new(extract(path, text).fit()) }
}

/// Is this a file the engine can read?
pub fn supported(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, e)| EXTS.contains(&e))
}

pub fn build(root: &Path, files: Vec<Parsed>, skipped: Vec<String>, mut times: Times, cache: &Cache) -> Project {
    let t = Instant::now();
    let mut files: Vec<File> =
        files.into_iter().map(|p| File { path: p.path, facts: p.facts, dests: FxHashMap::default(), jsx: None }).collect();
    let index: FxHashMap<PathBuf, u32> = files.iter().enumerate().map(|(i, f)| (root.join(&f.path), i as u32)).collect();
    let packages = Packages::new(root, &files);
    let res = resolver();
    let golang = files.iter().any(|f| f.facts.go).then(|| crate::goimport::Modules::new(root, &files));
    let python = files.iter().any(|f| f.facts.py).then(|| crate::pyimport::Modules::new(root, &files));
    let configs = Mutex::new(FxHashMap::default());
    let dests: Vec<(FxHashMap<Str, Dest>, Option<Str>)> = files
        .par_iter()
        .map(|f| {
            if let (true, Some(m)) = (f.facts.py, &python) {
                return (f.facts.specs.iter().map(|s| (s.clone(), m.resolve(&f.path, s))).collect(), None);
            }
            if let (true, Some(m)) = (f.facts.go, &golang) {
                return (f.facts.specs.iter().map(|s| (s.clone(), m.resolve(&f.path, s))).collect(), None);
            }
            let abs = root.join(&f.path);
            let jsx = jsx_module(&res, f, &abs, &configs);
            let all = f.facts.specs.iter().chain(&jsx);
            (all.map(|s| (s.clone(), resolve_one(&res, root, &abs, s, &index, &packages))).collect(), jsx)
        })
        .collect();
    for (f, d) in files.iter_mut().zip(dests) {
        (f.dests, f.jsx) = d;
    }
    let own = files.len();
    let complete =
        files.iter().any(|f| !f.facts.go && !f.facts.py) && crate::outside::Node::default().add(root, &mut files, &cache.installed);
    if let Some(m) = &golang {
        crate::outside::Go::new(root, &m.folders()).add(&mut files, &cache.installed);
    }
    if files.iter().any(|f| f.facts.py) {
        crate::outside::Python::new(root).add(&mut files, &cache.installed);
    }
    times.resolve = t.elapsed();
    trace("resolved");

    let t = Instant::now();
    let links = link(&files, own, complete);
    times.link = t.elapsed();
    trace("linked");
    let mut skipped = skipped;
    let mut failed: Vec<String> = links.failed.iter().map(|f| files[*f as usize].path.clone()).collect();
    failed.sort_unstable();
    failed.dedup();
    skipped.extend(failed);
    Project { root: root.to_path_buf(), files, own, links, skipped, times }
}

pub fn load(root: &Path, cache: Option<&Cache>) -> Project {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut times = Times::default();
    let (files, skipped) = read(&root, cache, &mut times);
    build(&root, files, skipped, times, cache.unwrap_or(&Cache::default()))
}

/// Every `package.json` of the project.
#[derive(Default)]
struct Packages {
    /// By name, so `@scope/pkg` works before `npm install` ran.
    named: FxHashMap<String, Package>,
    /// What each folder's asks for: name and version.
    wanted: FxHashMap<PathBuf, Vec<(String, String)>>,
}

impl Packages {
    fn new(root: &Path, files: &[File]) -> Packages {
        let mut out = Packages::default();
        for (dir, named, wanted) in manifests(root, files) {
            out.named.extend(named);
            out.wanted.insert(dir, wanted);
        }
        out
    }

    /// The package of this project that `spec` names in `from`, and the rest of `spec`.
    fn find<'a>(&self, from: &Path, spec: &'a str) -> Option<(&Package, &'a str)> {
        let rest = |n: &str| spec.strip_prefix(n).filter(|r| r.is_empty() || r.starts_with('/'));
        let (name, package) = self.named.iter().find(|(n, _)| rest(n).is_some())?;
        let asked = from.ancestors().filter_map(|d| self.wanted.get(d)).find_map(|w| w.iter().find(|(n, _)| n == name));
        // An example that asks for `^2.1` of what is 3.0 here runs on the published one.
        if let (Some((_, a)), Some(v)) = (asked, &package.version)
            && let (Some(a), Some(v)) = (major(a), major(v))
            && a != v
        {
            return None;
        }
        Some((package, rest(name)?.trim_start_matches('/')))
    }
}

/// `3` of `^3.1.0`; nothing for `workspace:*`, `latest` or `>=2 <4`.
fn major(range: &str) -> Option<u32> {
    let r = range.trim_start_matches(['^', '~', 'v', '=']);
    if r.contains([' ', '|']) { None } else { r.split('.').next()?.parse().ok() }
}

type Manifest = (PathBuf, Option<(String, Package)>, Vec<(String, String)>);

fn manifests(root: &Path, files: &[File]) -> Vec<Manifest> {
    let mut dirs: Vec<PathBuf> =
        files.iter().flat_map(|f| Path::new(&f.path).ancestors().skip(1).map(|a| root.join(a)).collect::<Vec<_>>()).collect();
    dirs.sort_unstable();
    dirs.dedup();
    dirs.par_iter()
        .filter_map(|d| {
            let b = std::fs::read(d.join("package.json")).ok()?;
            let v: serde_json::Value = serde_json::from_slice(&b).ok()?;
            let mut entries = vec![];
            match v.get("exports") {
                Some(serde_json::Value::Object(o)) if o.keys().any(|k| k.starts_with('.')) => {
                    for (k, t) in o {
                        targets(t, &mut |t| entries.push((k.trim_start_matches("./").trim_start_matches('.').to_string(), t.to_string())));
                    }
                }
                Some(t) => targets(t, &mut |t| entries.push((String::new(), t.to_string()))),
                None => {}
            }
            let main = ["source", "types", "module", "main"].iter().filter_map(|k| v.get(*k)?.as_str());
            entries.extend(main.map(|t| (String::new(), t.to_string())));
            let version = v.get("version").and_then(|v| v.as_str()).map(String::from);
            let named = v.get("name").and_then(|n| n.as_str()).map(|n| (n.to_string(), Package { dir: d.clone(), entries, version }));
            let wanted = ["dependencies", "devDependencies"].iter().filter_map(|k| v.get(*k)?.as_object()).flatten();
            Some((d.clone(), named, wanted.filter_map(|(n, r)| Some((n.clone(), r.as_str()?.to_string()))).collect()))
        })
        .collect()
}

/// A package of this repository: its folder, and what `exports` says for each entry.
struct Package {
    dir: PathBuf,
    entries: Vec<(String, String)>,
    version: Option<String>,
}

fn targets(v: &serde_json::Value, out: &mut dyn FnMut(&str)) {
    match v {
        serde_json::Value::String(s) => out(s),
        serde_json::Value::Array(a) => a.iter().for_each(|v| targets(v, out)),
        serde_json::Value::Object(o) => {
            // What most code gets, before what a `react-server` or a `worker` does.
            let known = |k: &str| CONDITIONS.contains(&k);
            o.iter().filter(|(k, _)| known(k)).chain(o.iter().filter(|(k, _)| !known(k))).for_each(|(_, v)| targets(v, out))
        }
        _ => {}
    }
}

impl Package {
    /// The source behind entry `sub`, whether or not it was built.
    fn source(&self, sub: &str, index: &FxHashMap<PathBuf, u32>) -> Option<u32> {
        let meant = |(k, t): &(String, String)| match k.split_once('*') {
            Some((a, b)) => Some(t.replace('*', sub.strip_prefix(a)?.strip_suffix(b)?)),
            None => (k == sub).then(|| t.clone()),
        };
        let all: Vec<String> = self.entries.iter().filter_map(meant).map(|t| t.trim_start_matches("./").to_string()).collect();
        if let Some(i) = all.iter().find_map(|t| index.get(&self.dir.join(t))) {
            return Some(*i);
        }
        for t in &all {
            // `dist/react/index.d.mts` was made from `src/react/index.ts`.
            let ends = [".d.ts", ".d.mts", ".d.cts", ".mjs", ".cjs", ".js", ".jsx"];
            let Some(stem) = ends.iter().find_map(|e| t.strip_suffix(e)) else { continue };
            let mut rest = stem;
            while let Some((_, r)) = rest.split_once('/') {
                rest = r;
                if let Some(i) = ["src", "source", "lib", ""].iter().find_map(|s| probe(&self.dir.join(s).join(rest), index)) {
                    return Some(i);
                }
            }
        }
        let sub = Path::new(sub);
        let bases = [Path::new("src").join(sub), Path::new("source").join(sub), Path::new("lib").join(sub), sub.to_path_buf()];
        bases.iter().find_map(|b| probe(&self.dir.join(b), index))
    }
}

fn probe(base: &Path, index: &FxHashMap<PathBuf, u32>) -> Option<u32> {
    if let Some(&i) = index.get(base) {
        return Some(i);
    }
    let s = base.to_string_lossy();
    for e in ["ts", "tsx", "d.ts", "mts", "cts", "js", "jsx", "mjs", "cjs"] {
        if let Some(&i) = index.get(Path::new(&format!("{s}.{e}"))) {
            return Some(i);
        }
    }
    EXTS.iter().find_map(|e| index.get(&base.join(format!("index.{e}"))).copied())
}

fn relative(from: &Path, spec: &str, index: &FxHashMap<PathBuf, u32>) -> Option<u32> {
    let mut base = from.parent()?.to_path_buf();
    for part in spec.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                base.pop();
            }
            p => base.push(p),
        }
    }
    // TypeScript sources are imported by the name of their output.
    let s = base.to_string_lossy();
    for (js, ts) in
        [(".js", &[".ts", ".tsx", ".d.ts"][..]), (".jsx", &[".tsx"]), (".mjs", &[".mts", ".d.mts"]), (".cjs", &[".cts", ".d.cts"])]
    {
        if let Some(stem) = s.strip_suffix(js)
            && let Some(i) = ts.iter().find_map(|e| index.get(Path::new(&format!("{stem}{e}"))))
        {
            return Some(*i);
        }
    }
    probe(&base, index)
}

/// Where the types of JSX tags come from: what the file says, else its `tsconfig.json`
/// or one beside it, else React.
fn jsx_module(res: &Resolver, f: &File, abs: &Path, seen: &Mutex<FxHashMap<PathBuf, Option<String>>>) -> Option<Str> {
    let said = f.facts.jsx.as_ref()?;
    if !said.is_empty() {
        return Some(format!("{said}/jsx-runtime").into());
    }
    let config = res.find_tsconfig(abs).ok().flatten();
    let named = config.and_then(|c| {
        c.compiler_options.jsx_import_source.clone().or_else(|| {
            let dir = c.path.parent()?;
            let mut seen = seen.lock().expect("configs");
            seen.entry(dir.to_path_buf()).or_insert_with(|| beside(dir)).clone()
        })
    });
    Some(format!("{}/jsx-runtime", named.as_deref().unwrap_or("react")).into())
}

/// `jsxImportSource` of a `tsconfig.*.json` in this folder.
fn beside(dir: &Path) -> Option<String> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).collect();
    all.retain(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("tsconfig.") && n.ends_with(".json")));
    all.sort_unstable();
    all.iter().find_map(|p| {
        let text = std::fs::read_to_string(p).ok()?;
        let after = text.split_once("\"jsxImportSource\"")?.1.trim_start().strip_prefix(':')?;
        after.trim_start().strip_prefix('"')?.split('"').next().map(Into::into)
    })
}

fn resolve_one(res: &Resolver, root: &Path, from: &Path, spec: &str, index: &FxHashMap<PathBuf, u32>, packages: &Packages) -> Dest {
    // Relative imports resolve against the files of this snapshot, so a version
    // from git resolves correctly even where the disk has moved on.
    if spec.starts_with('.')
        && let Some(i) = relative(from, spec, index)
    {
        return Dest::File(i);
    }
    if let Ok(r) = res.resolve_file(from, spec) {
        let p = r.path();
        if let Some(&i) = index.get(p) {
            return Dest::File(i);
        }
        // A workspace package that resolves to its build output still means its source.
        if !p.starts_with(root) || p.components().any(|c| c.as_os_str() == "node_modules") {
            return Dest::External;
        }
    }
    if let Some((package, sub)) = packages.find(from, spec) {
        return package.source(sub, index).map_or(Dest::Missing, Dest::File);
    }
    if spec.starts_with('.') || spec.starts_with('/') || spec.starts_with('#') { Dest::Missing } else { Dest::External }
}
