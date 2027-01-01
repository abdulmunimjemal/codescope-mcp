//! From a directory to a linked project, in one pass.

use crate::disk::Disk;
use crate::extract::extract;
use crate::facts::*;
use crate::link::{Dest, File, Links, link};
use oxc_resolver::{ResolveOptions, ResolverGeneric, TsconfigDiscovery};

type Resolver = ResolverGeneric<Disk>;
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Source files that were not read.
#[derive(Default)]
pub struct Left {
    /// Too large, or the reader failed on them.
    pub skipped: Vec<String>,
    /// In languages this engine does not know: path and language.
    pub foreign: Vec<(String, &'static str)>,
}

/// Languages whose types are not known here. Most are read by name, some only searched.
fn language(ext: &str) -> Option<&'static str> {
    crate::plain::language(ext).or(match ext {
        "mdx" => Some("MDX"),
        "ipynb" => Some("notebook"),
        _ => None,
    })
}

pub const EXTS: &[&str] = &[
    "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs", "vue", "svelte", "astro", "py", "go", "java", "cs", "php", "phtml", "c", "h",
    "cc", "cpp", "cxx", "hh", "hpp", "hxx", "ipp", "tpp", "tcc", "inl", "rs",
];
/// Bigger files are bundles or generated data, and are reported as skipped.
const MAX_BYTES: u64 = 2_000_000;

pub struct Project {
    pub root: PathBuf,
    /// The project's own files, then those of installed packages it uses.
    pub files: Vec<File>,
    /// How many are its own.
    pub own: usize,
    /// Everything that declares names for all files was found.
    pub complete: bool,
    pub links: Links,
    pub left: Left,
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
        if file.facts.c.is_some() {
            return false;
        }
        if file.facts.go {
            return matches!(file.dests.get(spec), Some(Dest::Missing));
        }
        if file.facts.php.is_some() {
            let at = file.lost.iter().find(|l| l.0 == *spec);
            return matches!(file.dests.get(spec), Some(Dest::Missing)) && at.is_some_and(|l| !self.is_made(&l.1));
        }
        if file.facts.py {
            // `from settings import X`, where the folder it is in was only just added.
            if file.facts.moves_path && !spec.contains('.') {
                return false;
            }
            let sub = file.facts.subs.get(&(spec.clone(), *name)).and_then(|s| file.dests.get(s));
            return match file.dests.get(spec) {
                _ if matches!(sub, Some(Dest::File(_))) => false,
                Some(Dest::File(d)) if *d >= self.own as u32 && self.is_compiled(*d, f, spec, *name) => false,
                // `from . import fast`, which is `fast.pyx`.
                Some(Dest::File(_)) if matches!(sub, Some(Dest::External)) => false,
                Some(Dest::File(d)) => {
                    *name != crate::facts::WHOLE
                        && (*d < self.own as u32 || crate::link::closed(&self.files, *d, 0))
                        && (!self.files[*d as usize].path.starts_with(crate::outside::TYPESHED) || crate::link::std_lacks(spec, *name))
                        && !crate::link::exports(&self.files, *d, *name)
                        && !crate::link::makes_names(&self.files, *d, 0)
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
                    && crate::link::lacks(&self.files, self.own, *d, *name)
            }
            // Any module can be required whole.
            Some(Dest::File(d)) => {
                // `declare module "jsdom" { class JSDOM {} }` in some other file.
                let says = |f: &File| {
                    f.facts
                        .ambient
                        .iter()
                        .any(|(s, d)| s.as_ref() == Some(spec) && crate::facts::name(&f.facts.defs[*d as usize].name) == *name)
                };
                ![crate::facts::name("module.exports"), crate::facts::WHOLE].contains(name)
                    && crate::link::lacks(&self.files, self.own, *d, *name)
                    && !self.files.iter().any(says)
            }
            Some(Dest::Missing) => {
                let Some((_, at)) = file.lost.iter().find(|l| l.0 == *spec) else { return false };
                supported_or_bare(spec) && !self.is_made(at)
            }
            _ => false,
        }
    }
}

impl Project {
    /// Does this import name a package that is not here, not installed and not asked for?
    pub fn is_nowhere(&self, f: u32, spec: &Str) -> bool {
        let file = &self.files[f as usize];
        // Modules of the platform get their files later than the rest.
        file.nowhere.contains(spec) && !matches!(file.dests.get(spec), Some(Dest::File(_)))
    }

    /// Will a build put this file there? It goes to a folder with such a name and
    /// no source in it, or to where git does not look.
    fn is_made(&self, at: &Path) -> bool {
        let rest = at.strip_prefix(&self.root).unwrap_or(at);
        // SvelteKit and React Router write the types of a route as if beside it.
        if rest.iter().filter_map(|p| p.to_str()).any(|p| p == "+types" || p.split('.').next() == Some("$types")) {
            return true;
        }
        let mut dir = PathBuf::new();
        for part in rest.components() {
            dir.push(part);
            let usual = ["dist", "build", "lib", "out", "generated", "__generated__", "types"];
            if usual.iter().any(|u| part.as_os_str() == *u)
                && !self.own().iter().any(|f| Path::new(&f.path).starts_with(&dir) && !f.path.ends_with(".d.ts"))
            {
                return true;
            }
        }
        crate::git::is_ignored(&self.root, at)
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

pub fn is_noise(name: &str) -> bool {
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
        Some("go" | "php" | "phtml") => has(&["vendor"]),
        // What the compiler makes of a project goes beside it.
        Some("cs") => has(&["obj", "bin"]),
        // `src/build`, `src/out` are modules like others.
        Some("rs") => has(&["target"]),
        // `setup.py build` copies the package to `build/lib`.
        Some("py" | "pyi") => p.components().zip(p.components().skip(1)).any(|(a, b)| {
            a.as_os_str() == "build" && b.as_os_str().to_str().is_some_and(|b| b.starts_with("lib") || b.starts_with("bdist"))
        }),
        Some(_) if crate::c::is_c(&p.to_string_lossy()) => has(&["dist", "build", "out"]) || crate::c::paths::is_vendored(p),
        _ => !is_typescript(p) && has(&["dist", "build", "coverage", "out", "vendor"]),
    }
}

/// Why a source file was not read with the rest.
pub fn why_not(root: &Path, p: &str) -> &'static str {
    let path = Path::new(p);
    let is_dir_noise = |a: &Path| a.file_name().is_some_and(|n| is_noise(&n.to_string_lossy()));
    match std::fs::metadata(root.join(p)) {
        Ok(m) if !m.is_file() => "not a plain file",
        Ok(_) if is_output(path) || path.ancestors().skip(1).any(is_dir_noise) => "in a folder for built or installed code",
        Ok(m) if m.len() > MAX_BYTES => "over 2 MB",
        Ok(_) if std::fs::symlink_metadata(root.join(p)).is_ok_and(|m| m.is_symlink()) => "a link",
        _ => "unreadable",
    }
}

fn is_typescript(p: &Path) -> bool {
    let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
    [".ts", ".tsx", ".mts", ".cts", ".vue", ".svelte", ".astro"].iter().any(|e| n.ends_with(e))
        && ![".d.ts", ".d.mts", ".d.cts"].iter().any(|e| n.ends_with(e))
}

/// If so, ignore rules from above the repository say nothing about it: a home folder
/// kept in git often ignores everything. Without git every rule found counts.
pub fn in_git(root: &Path) -> bool {
    root.ancestors().any(|a| a.join(".git").exists())
}

fn walk(root: &Path) -> (Vec<PathBuf>, Left) {
    let (tx, rx) = std::sync::mpsc::channel();
    let kept = std::thread::spawn({
        let root = root.to_path_buf();
        move || crate::git::kept(&root)
    });
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .require_git(in_git(root))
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
                    && e.path().extension().and_then(|x| x.to_str()).is_some_and(|x| EXTS.contains(&x) || language(x).is_some())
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
    let (mut skipped, mut foreign) = (vec![], vec![]);
    for (p, big) in rx {
        if let Some(l) = p.extension().and_then(|x| language(x.to_str()?)) {
            foreign.push((rel(root, &p), l));
            if big || !crate::plain::is_plain(&foreign[foreign.len() - 1].0) {
                continue;
            }
        }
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
    foreign.sort_unstable();
    (files, Left { skipped, foreign })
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

fn resolver(disk: &Disk) -> Resolver {
    let ext = |s: &str| s.to_string();
    let options = ResolveOptions {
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
    };
    Resolver::new_with_file_system(disk.clone(), options)
}

/// Threads with room for code nested as deeply as a file of the greatest size can
/// be. Memory is only used as far as the nesting really goes.
fn roomy() -> &'static rayon::ThreadPool {
    static POOL: std::sync::LazyLock<rayon::ThreadPool> =
        std::sync::LazyLock::new(|| rayon::ThreadPoolBuilder::new().stack_size(1 << 30).build().expect("threads"));
    &POOL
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

impl Cache {
    /// Reads what files of both the project as it is and as it was use of libraries, so
    /// that building the two does not do it twice.
    pub fn prepare<'a>(&self, root: &Path, files: impl Iterator<Item = &'a Parsed>) {
        let files: Vec<&Parsed> = files.collect();
        crate::rust::cargo::outside(root, files.iter().map(|f| (&f.path[..], &f.facts)), &Disk::default(), &self.installed.rust);
        let all: Vec<_> = files.into_iter().filter(|f| f.facts.nom.is_some()).map(|f| (&f.path[..], &f.facts)).collect();
        if !all.is_empty() {
            crate::nom::outside::java(root, &all, &Disk::default(), &self.installed.java);
            crate::nom::outside::foresee(&all, &self.installed.java);
        }
    }
}

/// Every source file under `root`, parsed, and the files left out.
pub fn read(root: &Path, cache: Option<&Cache>, times: &mut Times) -> (Vec<Parsed>, Left) {
    let t = Instant::now();
    trace("start");
    let (paths, mut left) = walk(root);
    times.walk = t.elapsed();
    let t = Instant::now();
    let parse = || -> Vec<Result<Parsed, String>> {
        paths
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
            .collect()
    };
    let parsed = roomy().install(parse);
    let mut files = Vec::with_capacity(parsed.len());
    for p in parsed {
        match p {
            Ok(f) => files.push(f),
            Err(p) => left.skipped.push(p),
        }
    }
    times.parse = t.elapsed();
    trace("read");
    (files, left)
}

pub fn parse_text(path: &str, text: &str) -> Parsed {
    Parsed { path: path.to_string(), facts: roomy().install(|| Arc::new(extract(path, text).fit())) }
}

/// A file named the way a shell in `here` names it, as the project names it. The rest
/// of a question (`:name`, `:12`) stays, and so does what is no file.
pub fn from_here(root: &Path, here: &Path, what: &str) -> String {
    let real = |p: &Path| crate::disk::canonical(p).ok().filter(|p| p.is_file());
    let Some(top) = crate::disk::canonical(root).ok() else { return what.into() };
    let one = |w: &str| {
        let (file, rest) = match w.rsplit_once(':') {
            Some((f, _)) if !f.is_empty() && !w[f.len() + 1..].contains(['/', '\\']) => (f, &w[f.len()..]),
            _ => (w, ""),
        };
        let p = Path::new(file);
        let dotted = file.starts_with("./") || file.starts_with("../");
        // Answers name files from the top, so that comes first.
        if !file.contains(['/', '\\', '.']) || !dotted && !p.is_absolute() && root.join(p).is_file() {
            return w.to_string();
        }
        let found = real(&here.join(p)).and_then(|f| Some(rel(&top, f.strip_prefix(&top).ok()?)));
        found.map_or(w.to_string(), |f| f + rest)
    };
    what.split_inclusive([',', ' '])
        .map(|w| {
            let bare = w.trim_end_matches([',', ' ']);
            one(bare) + &w[bare.len()..]
        })
        .collect()
}

/// The language of a file, by its ending.
pub fn spoken(path: &str) -> &'static str {
    let x = path.rsplit_once('.').map_or("", |p| p.1);
    match x {
        "ts" | "tsx" | "mts" | "cts" => "TypeScript",
        "js" | "jsx" | "mjs" | "cjs" => "JavaScript",
        "vue" => "Vue",
        "svelte" => "Svelte",
        "astro" => "Astro",
        "py" => "Python",
        "go" => "Go",
        "java" => "Java",
        "cs" => "C#",
        "php" | "phtml" => "PHP",
        "rs" => "Rust",
        "c" | "h" => "C",
        _ => language(x).unwrap_or("C++"),
    }
}

/// Is this a file the engine can read?
pub fn supported(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, e)| EXTS.contains(&e)) || crate::plain::is_plain(path)
}

pub fn build(root: &Path, files: Vec<Parsed>, mut left: Left, mut times: Times, cache: &Cache, disk: &Disk) -> Project {
    let t = Instant::now();
    let mut files: Vec<File> = files
        .into_iter()
        .map(|p| File { path: p.path, facts: p.facts, dests: FxHashMap::default(), jsx: None, lost: vec![], nowhere: vec![], auto: None })
        .collect();
    let index: FxHashMap<PathBuf, u32> = files.iter().enumerate().map(|(i, f)| (root.join(&f.path), i as u32)).collect();
    let packages = Packages::new(root, &files, disk);
    let res = resolver(disk);
    let golang = files.iter().any(|f| f.facts.go).then(|| crate::goimport::Modules::new(root, &files, disk));
    let python = files.iter().any(|f| f.facts.py).then(|| crate::pyimport::Modules::new(root, &files));
    let configs = Mutex::new(FxHashMap::default());
    type Found = (FxHashMap<Str, Dest>, Option<Str>, Vec<(Str, PathBuf)>, Vec<Str>);
    let dests: Vec<Found> = files
        .par_iter()
        .map(|f| {
            if f.facts.c.is_some() {
                return Default::default();
            }
            if let (true, Some(m)) = (f.facts.py, &python) {
                return (f.facts.specs.iter().map(|s| (s.clone(), m.resolve(&f.path, s))).collect(), None, vec![], vec![]);
            }
            if let (true, Some(m)) = (f.facts.go, &golang) {
                return (
                    f.facts.specs.iter().map(|s| (s.clone(), m.resolve(&f.path, s))).collect(),
                    None,
                    vec![],
                    f.facts.specs.iter().filter(|s| !m.is_known(s)).cloned().collect(),
                );
            }
            if f.facts.php.is_some() {
                let mut lost = vec![];
                let one = |s: &Str| {
                    let (to, at) = crate::php::composer::required(root, &f.path, s, &index, disk);
                    if to == Dest::Missing {
                        lost.push((s.clone(), at));
                    }
                    (s.clone(), to)
                };
                return (f.facts.specs.iter().map(one).collect(), None, lost, vec![]);
            }
            if f.facts.rust.is_some() || f.facts.plain.is_some() {
                return Default::default();
            }
            let abs = root.join(&f.path);
            let jsx = jsx_module(&res, f, &abs, &configs);
            let all = f.facts.specs.iter().chain(&jsx);
            let (mut lost, mut nowhere) = (vec![], vec![]);
            let one = |s: &Str| match resolve_one(&res, root, &abs, s, &index, &packages) {
                Ok(d) => (s.clone(), d),
                Err(Some(at)) => {
                    lost.push((s.clone(), at));
                    (s.clone(), Dest::Missing)
                }
                Err(None) => {
                    nowhere.push(s.clone());
                    (s.clone(), Dest::External)
                }
            };
            let dests = all.map(one).collect();
            (dests, jsx, lost, nowhere)
        })
        .collect();
    for (f, d) in files.iter_mut().zip(dests) {
        (f.dests, f.jsx, f.lost, f.nowhere) = d;
    }
    let own = files.len();
    crate::c::paths::resolve(root, &mut files, own, disk);
    let complete = files.iter().any(|f| f.facts.is_script()) && crate::outside::Node::default().add(root, &mut files, &cache.installed);
    let wanted: Vec<(String, Vec<String>)> =
        packages.wanted.iter().map(|(d, w)| (rel(root, d), w.iter().map(|(n, _)| n.clone()).collect())).collect();
    crate::auto::find(&mut files, own, &wanted);
    if let Some(m) = &golang {
        crate::outside::Go::new(root, &m.folders()).add(&mut files, &cache.installed);
    }
    let mut langs: Vec<crate::nom::Lang> = files[..own].iter().filter_map(|f| Some(f.facts.nom.as_ref()?.lang)).collect();
    langs.sort_unstable_by_key(|l| *l as u32);
    langs.dedup();
    let mut known: Vec<(String, Arc<FileFacts>)> =
        langs.into_iter().flat_map(|l| l.outside(root, &files[..own], disk, &cache.installed.java)).collect();
    if files[..own].iter().any(|f| f.facts.php.is_some()) {
        known.extend(crate::php::composer::add(root, &files[..own], disk, &cache.installed.php));
    }
    known.extend(crate::rust::cargo::outside(root, files[..own].iter().map(|f| (&f.path[..], &f.facts)), disk, &cache.installed.rust));
    for (path, facts) in known {
        files.push(File { path, facts, dests: FxHashMap::default(), jsx: None, lost: vec![], nowhere: vec![], auto: None });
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
    let mut failed: Vec<String> = links.failed.iter().map(|f| files[*f as usize].path.clone()).collect();
    failed.sort_unstable();
    failed.dedup();
    left.skipped.extend(failed);
    Project { root: root.to_path_buf(), files, own, complete, links, left, times }
}

pub fn load(root: &Path, cache: Option<&Cache>) -> Project {
    let root = crate::disk::canonical(root).unwrap_or_else(|_| root.to_path_buf());
    let mut times = Times::default();
    let (files, left) = read(&root, cache, &mut times);
    build(&root, files, left, times, cache.unwrap_or(&Cache::default()), &Disk::default())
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
    fn new(root: &Path, files: &[File], disk: &Disk) -> Packages {
        let mut out = Packages::default();
        for (dir, named, wanted) in manifests(root, files, disk) {
            out.named.extend(named);
            out.wanted.insert(dir, wanted);
        }
        out
    }

    /// Does a `package.json` above `from` ask for the package of `spec`?
    fn asked(&self, from: &Path, spec: &str) -> bool {
        let of = |n: &str| spec.strip_prefix(n).is_some_and(|r| r.is_empty() || r.starts_with('/'));
        from.ancestors().filter_map(|d| self.wanted.get(d)).any(|w| w.iter().any(|(n, _)| of(n)))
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

fn manifests(root: &Path, files: &[File], disk: &Disk) -> Vec<Manifest> {
    let mut dirs: Vec<PathBuf> =
        files.iter().flat_map(|f| Path::new(&f.path).ancestors().skip(1).map(|a| root.join(a)).collect::<Vec<_>>()).collect();
    dirs.sort_unstable();
    dirs.dedup();
    dirs.par_iter()
        .filter_map(|d| {
            let b = disk.text(&d.join("package.json")).ok()?;
            let v: serde_json::Value = serde_json::from_str(&b).ok()?;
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
            let wanted = ["dependencies", "devDependencies", "peerDependencies", "optionalDependencies"]
                .iter()
                .filter_map(|k| v.get(*k)?.as_object())
                .flatten();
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
                // `dist/nuxt/index` is not what the package itself gives.
                if names(t, sub) && !names(r, sub) {
                    break;
                }
                if let Some(i) = ["src", "source", "lib", ""].iter().find_map(|s| probe(&self.dir.join(s).join(rest), index)) {
                    return Some(i);
                }
                // `dist/types/element/src/types.d.ts`: made from the package beside it.
                if let Some(i) = rest.contains('/').then(|| self.dir.parent()).flatten().and_then(|up| probe(&up.join(rest), index)) {
                    return Some(i);
                }
            }
        }
        let sub = Path::new(sub);
        let bases = [Path::new("src").join(sub), Path::new("source").join(sub), Path::new("lib").join(sub), sub.to_path_buf()];
        bases.iter().find_map(|b| probe(&self.dir.join(b), index))
    }
}

/// Are the parts of `sub` in `path`, in that order?
fn names(path: &str, sub: &str) -> bool {
    let mut parts = path.split('/').map(|p| p.split('.').next().unwrap_or(p));
    sub.split('/').filter(|s| !s.is_empty() && *s != ".").all(|s| parts.any(|p| Some(p) == s.split('.').next()))
}

fn probe(base: &Path, index: &FxHashMap<PathBuf, u32>) -> Option<u32> {
    if let Some(&i) = index.get(base) {
        return Some(i);
    }
    let s = base.to_string_lossy();
    for e in ["ts", "tsx", "d.ts", "mts", "cts", "js", "jsx", "mjs", "cjs", "vue", "svelte"] {
        if let Some(&i) = index.get(Path::new(&format!("{s}.{e}"))) {
            return Some(i);
        }
    }
    EXTS.iter().find_map(|e| index.get(&base.join(format!("index.{e}"))).copied())
}

fn relative(from: &Path, spec: &str, index: &FxHashMap<PathBuf, u32>) -> Option<u32> {
    let base = joined(from, spec);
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

/// Where an import leads. `Err`: to this file of the project, which is not there, or to nothing known.
fn resolve_one(
    res: &Resolver,
    root: &Path,
    from: &Path,
    spec: &str,
    index: &FxHashMap<PathBuf, u32>,
    packages: &Packages,
) -> Result<Dest, Option<PathBuf>> {
    if spec.starts_with('.')
        && let Some(i) = relative(from, spec, index)
    {
        return Ok(Dest::File(i));
    }
    // `./logo.svg?raw`: text or an address that a build tool makes of it.
    if spec.contains('?') {
        return Ok(Dest::External);
    }
    let there = res.resolve_file(from, spec).ok();
    if let Some(r) = &there {
        let p = r.path();
        if let Some(&i) = index.get(p) {
            return Ok(Dest::File(i));
        }
        // A workspace package that resolves to its build output still means its source.
        if !p.starts_with(root) || p.components().any(|c| c.as_os_str() == "node_modules") {
            return Ok(Dest::External);
        }
    }
    if let Some((package, sub)) = packages.find(from, spec) {
        return Ok(package.source(sub, index).map_or(Dest::External, Dest::File));
    }
    // A file this engine does not read.
    if there.is_some() {
        return Ok(Dest::External);
    }
    let said = || res.find_tsconfig(from).ok().flatten().is_some_and(|c| c.compiler_options.paths.is_some());
    if let Some(i) = by_habit(root, from, spec, index).filter(|_| !said()) {
        return Ok(Dest::File(i));
    }
    match if spec.starts_with('.') { Some(joined(from, spec)) } else { aliased(res, root, from, spec) } {
        // The settings are of the files beside this one, and still say what the name means.
        Some(at) if let Some(i) = relative(&root.join("x"), &format!("./{}", rel(root, &at)), index) => Ok(Dest::File(i)),
        Some(at) => Err(Some(at)),
        None if packages.asked(from, spec) => Ok(Dest::External),
        None => Err(None),
    }
}

fn joined(from: &Path, spec: &str) -> PathBuf {
    let mut base = from.parent().unwrap_or(from).to_path_buf();
    for part in spec.split('/') {
        match part {
            "." | "" => {}
            ".." => {
                base.pop();
            }
            p => base.push(p),
        }
    }
    base
}

/// `@/store`, where only the settings of a build tool, or a file it makes, say what `@` is.
fn by_habit(root: &Path, from: &Path, spec: &str, index: &FxHashMap<PathBuf, u32>) -> Option<u32> {
    let (dirs, rest): (&[&str], &str) = if let Some(r) = spec.strip_prefix("@/").or_else(|| spec.strip_prefix("~/")) {
        (&["src", "app", ""], r)
    } else if let Some(r) = spec.strip_prefix("@@/").or_else(|| spec.strip_prefix("~~/")) {
        (&[""], r)
    } else if let Some(r) = spec.strip_prefix("#shared/") {
        (&["shared"], r)
    } else {
        (&["src/lib"], spec.strip_prefix("$lib/")?)
    };
    let mut up = from.ancestors().skip(1).take_while(|d| d.starts_with(root));
    up.find_map(|d| {
        // The file beside, not the output it would have.
        let top = || d == root || d.join("package.json").is_file();
        dirs.iter().filter(|s| !s.is_empty() || top()).find_map(|s| relative(&d.join(s).join("x"), &format!("./{rest}"), index))
    })
}

/// What `@/store` stands for, when `paths` of the `tsconfig.json` say it is in this project.
fn aliased(res: &Resolver, root: &Path, from: &Path, spec: &str) -> Option<PathBuf> {
    let config = res.find_tsconfig(from).ok().flatten()?;
    let paths = config.compiler_options.paths.as_ref()?;
    let fits = |key: &str| match key.split_once('*') {
        // `*` alone matches the names of packages too.
        Some(("", "")) => None,
        Some((a, b)) => Some((a.len(), spec.strip_prefix(a)?.strip_suffix(b)?)),
        None => (key == spec).then_some((usize::MAX, "")),
    };
    let (_, rest, to) = paths.iter().filter_map(|(k, to)| fits(k).map(|(n, r)| (n, r, to))).max_by_key(|m| m.0)?;
    let at: Vec<PathBuf> = to.iter().map(|t| PathBuf::from(t.to_string_lossy().replace('*', rest))).collect();
    let here = |p: &PathBuf| p.starts_with(root) && !p.components().any(|c| c.as_os_str() == "node_modules");
    at.iter().all(here).then(|| at.into_iter().next())?
}
