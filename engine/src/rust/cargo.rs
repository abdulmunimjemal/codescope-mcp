//! Which crates there are: what the `Cargo.toml` files of a project say, read as text, and
//! the sources of what they depend on where cargo has put them already. Cargo is not run and
//! nothing is fetched; what is not on this machine stays unknown.

use super::*;
use crate::disk::{Disk, slashed};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value, json};
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

/// In place of a crate's number: one that gives macros only.
pub const MAKES: u32 = u32::MAX;

#[derive(Debug, Default)]
pub struct Crates {
    pub list: Vec<Crate>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Lib,
    Bin,
    /// Tests, examples and benchmarks.
    Other,
    Build,
    /// Of the standard library.
    Std,
}

#[derive(Debug, Clone)]
pub struct Crate {
    pub name: Name,
    /// Its first file, by the path that [`crate::link::File`] has.
    pub root: String,
    /// What it may start a path with, and which crate that is; `None`: its source is not here.
    pub deps: Vec<(Name, Option<u32>)>,
    pub edition: u32,
    pub sort: Sort,
    /// The package's name, as `cargo test -p` takes it.
    pub package: Str,
    /// Where its `Cargo.toml` is.
    pub dir: String,
    /// All `mod`s could be followed, and nothing is written while it is built.
    pub whole: bool,
    /// Those that are on in a usual build, where that is known.
    pub features: Option<Arc<FxHashSet<Name>>>,
}

/// Crates from outside, by folder. They do not change while a process runs.
#[derive(Default)]
pub struct Kept(Mutex<FxHashMap<PathBuf, Arc<Dep>>>);

struct Dep {
    manifest: Value,
    root: PathBuf,
    files: Vec<(String, Arc<FileFacts>)>,
    /// First words of what it passes on with `pub use` or `extern crate`.
    passes: FxHashSet<Name>,
}

/// The files of the standard library, and that they are core, alloc and std in this order.
pub fn library() -> &'static [(String, Arc<FileFacts>)] {
    static READ: LazyLock<Vec<(String, Arc<FileFacts>)>> = LazyLock::new(|| {
        let one = |(n, text): (&str, &'static str)| {
            let n = format!("library/{n}.rs");
            // Not with rayon: whoever waits there may be given work that waits for this.
            std::thread::Builder::new().stack_size(1 << 26).spawn(move || (n, Arc::new(parse::read(text, true).fit()))).expect("thread")
        };
        let all = [("core", include_str!("core.txt")), ("alloc", include_str!("alloc.txt")), ("std", include_str!("std.txt"))].map(one);
        all.into_iter().map(|t| t.join().expect("library")).collect()
    });
    &READ
}

/// The files from outside that the Rust files among `own` use, and one that says which
/// crates there are.
pub fn outside<'a>(
    root: &Path,
    own: impl Iterator<Item = (&'a str, &'a Arc<FileFacts>)>,
    disk: &Disk,
    kept: &Kept,
) -> Vec<(String, Arc<FileFacts>)> {
    let own: Vec<&str> = own.filter(|f| f.1.rust.is_some()).map(|f| f.0).collect();
    if own.is_empty() {
        return vec![];
    }
    let (crates, mut files) = read(root, &own, disk, kept);
    let mut says = parse::read("", true);
    says.rust.as_mut().expect("read as Rust").crates = Some(Arc::new(crates));
    files.push(("library/crates.rs".into(), Arc::new(says)));
    files
}

/// The crates of the files in `own`, and the files from outside they use.
pub fn read(root: &Path, own: &[&str], disk: &Disk, kept: &Kept) -> (Crates, Vec<(String, Arc<FileFacts>)>) {
    let there: FxHashSet<&str> = own.iter().copied().collect();
    let mut dirs: Vec<&str> = vec![""];
    for f in own {
        let mut d = *f;
        while let Some((up, _)) = d.rsplit_once('/') {
            dirs.push(up);
            d = up;
        }
    }
    dirs.sort_unstable();
    dirs.dedup();
    let manifests: Vec<(&str, Value)> =
        dirs.iter().filter_map(|d| Some((*d, toml(&disk.text(&root.join(d).join("Cargo.toml")).ok()?)))).collect();
    let mut out = Crates::default();
    let mut files = vec![];
    for (n, (path, facts)) in ["core", "alloc", "std"].iter().zip(library()) {
        let mut deps: Vec<_> = (0..out.list.len()).map(|i| (out.list[i].name, Some(i as u32))).collect();
        // What std itself calls it.
        deps.push((name("alloc_crate"), Some(1).filter(|_| out.list.len() == 2)));
        out.list.push(Crate {
            name: name(n),
            root: path.clone(),
            deps,
            edition: 2024,
            sort: Sort::Std,
            package: (*n).into(),
            dir: String::new(),
            whole: false,
            features: None,
        });
        files.push((path.clone(), facts.clone()));
    }
    // First every crate here, then what each depends on.
    let mut libs: FxHashMap<String, u32> = FxHashMap::default();
    let mut found: Vec<(u32, usize)> = vec![];
    let mut on = features(&manifests);
    for (m, (dir, v)) in manifests.iter().enumerate() {
        let Some(p) = v.get("package").or(v.get("project")) else { continue };
        let up = workspace(&manifests, dir);
        let said = |k: &str| {
            let x = p.get(k)?;
            if x.get("workspace").is_some() { up?.get("workspace")?.get("package")?.get(k) } else { Some(x) }
        };
        let package = p.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        let edition = said("edition").and_then(Value::as_str).and_then(|e| e.parse().ok()).unwrap_or(2015);
        let features = Arc::new(std::mem::take(&mut on[m]));
        let at = |f: &str| join(dir, f);
        let has = |f: &str| there.contains(&*at(f));
        let mut add = |n: &str, path: &str, sort: Sort| {
            let path = at(path);
            if !there.contains(&*path) || out.list.iter().any(|c| c.root == path) {
                return;
            }
            found.push((out.list.len() as u32, m));
            out.list.push(Crate {
                name: name(&n.replace('-', "_")),
                root: path,
                deps: vec![],
                edition,
                sort,
                package: (&*package).into(),
                dir: dir.to_string(),
                whole: true,
                features: Some(features.clone()),
            });
        };
        let lib = v.get("lib");
        let lib_name = lib.and_then(|l| l.get("name")?.as_str()).unwrap_or(&package).to_string();
        let lib_path = lib.and_then(|l| l.get("path")?.as_str()).unwrap_or("src/lib.rs");
        if there.contains(&*at(lib_path)) {
            add(&lib_name, lib_path, Sort::Lib);
        }
        add(&package, "src/main.rs", Sort::Bin);
        let build = p.get("build").and_then(Value::as_str).unwrap_or("build.rs");
        if has(build) {
            add("build_script_build", build, Sort::Build);
        }
        for (key, folder, sort) in [
            ("bin", "src/bin", Sort::Bin),
            ("test", "tests", Sort::Other),
            ("example", "examples", Sort::Other),
            ("bench", "benches", Sort::Other),
        ] {
            for t in v.get(key).and_then(Value::as_array).into_iter().flatten() {
                let n = t.get("name").and_then(Value::as_str).unwrap_or("");
                match t.get("path").and_then(Value::as_str) {
                    Some(p) => add(n, p, sort),
                    None => {
                        add(n, &format!("{folder}/{n}.rs"), sort);
                        add(n, &format!("{folder}/{n}/main.rs"), sort);
                    }
                }
            }
            let folder = at(folder) + "/";
            for f in own.iter().filter_map(|f| f.strip_prefix(&*folder)) {
                let n = match f.split_once('/') {
                    None => f.trim_end_matches(".rs"),
                    Some((n, "main.rs")) => n,
                    _ => continue,
                };
                let whole = format!("{folder}{f}");
                add(n, whole.strip_prefix(*dir).unwrap_or(&whole).trim_start_matches('/'), sort);
            }
        }
    }
    // What a macro crate gives is not what it declares.
    let makes = |c: &Crate| {
        let v = manifests.iter().find(|m| m.0 == c.dir).and_then(|m| m.1.get("lib"));
        v.is_some_and(|l| l.get("proc-macro").or(l.get("proc_macro")) == Some(&Value::Bool(true)))
    };
    libs.extend(
        out.list
            .iter()
            .enumerate()
            .filter(|(_, c)| c.sort == Sort::Lib)
            .map(|(i, c)| (c.dir.clone(), if makes(c) { MAKES } else { i as u32 })),
    );
    let mut store =
        Store { root, disk, kept, places: places(), crates: FxHashMap::default(), files: vec![], shown: FxHashSet::default(), lock: None };
    let mut locks: FxHashMap<String, Option<Arc<Lock>>> = FxHashMap::default();
    for (c, m) in found {
        let (dir, v) = &manifests[m];
        let lock = lock_of(root, dir, disk, &mut locks);
        let up = workspace(&manifests, dir);
        let sort = out.list[c as usize].sort;
        let mut deps = vec![];
        for (n, d) in depends(v, sort == Sort::Build) {
            let shared = d.get("workspace").is_some();
            let (base, d) = match up.filter(|_| shared).and_then(|u| Some((u, u.get("workspace")?.get("dependencies")?.get(&n)?))) {
                Some((_, d)) => (manifests.iter().find(|m| std::ptr::eq(&m.1, up.expect("found by it"))).map_or("", |m| m.0), d),
                None if shared => {
                    deps.push((ident(&n), None));
                    continue;
                }
                None => (*dir, &d),
            };
            let to = match d.get("path").and_then(Value::as_str) {
                Some(p) => libs.get(&join(base, p)).copied(),
                None => {
                    let package = d.get("package").and_then(Value::as_str).unwrap_or(&n);
                    // One of this workspace, by version alone.
                    store.lock = lock.clone();
                    store.find(package, d, lock.as_deref()).and_then(|at| store.add(at, &mut out, 0))
                }
            };
            // `foo = ..` whose library is called otherwise.
            let called = match to {
                Some(t) if t != MAKES && d.get("package").is_none() => out.list[t as usize].name,
                _ => ident(&n),
            };
            deps.push((called, to));
        }
        if let Some(l) = libs.get(*dir).filter(|l| **l != c && sort != Sort::Build) {
            deps.push((out.list.iter().find(|c| c.dir == *dir && c.sort == Sort::Lib).expect("in libs").name, Some(*l)));
        }
        std_too(&mut deps);
        out.list[c as usize].deps = deps;
    }
    files.append(&mut store.files);
    (out, files)
}

/// The features of each package that are on when the whole project is built.
fn features(all: &[(&str, Value)]) -> Vec<FxHashSet<Name>> {
    // Packages here that each depends on, and by what name.
    let to: Vec<FxHashMap<String, usize>> = all
        .iter()
        .map(|(dir, m)| {
            let near = |(n, x): (String, Value)| {
                let (at, x) = if x.get("workspace").is_some() {
                    let up = all.iter().filter(|(d, v)| is_below(dir, d) && v.get("workspace").is_some()).max_by_key(|(d, _)| d.len())?;
                    (up.0, up.1.get("workspace")?.get("dependencies")?.get(&n)?.clone())
                } else {
                    (*dir, x)
                };
                let path = join(at, x.get("path")?.as_str()?);
                Some((n, all.iter().position(|(d, _)| *d == path)?))
            };
            depends(m, false).into_iter().filter_map(near).collect()
        })
        .collect();
    let mut on = vec![FxHashSet::default(); all.len()];
    let strings = |v: Option<&Value>| -> Vec<String> {
        v.and_then(Value::as_array).into_iter().flatten().filter_map(|f| f.as_str()).map(String::from).collect()
    };
    let mut todo: Vec<(usize, String)> = (0..all.len()).map(|m| (m, "default".into())).collect();
    for (m, (_, v)) in all.iter().enumerate() {
        for (n, x) in depends(v, false) {
            if let Some(t) = to[m].get(&n) {
                todo.extend(strings(x.get("features")).into_iter().map(|f| (*t, f)));
            }
        }
    }
    while let Some((m, f)) = todo.pop() {
        // `dep:x`, `x/std`, `x?/std`
        let f = f.strip_prefix("dep:").unwrap_or(&f);
        let (own, far) = f.split_once('/').map_or((f, None), |(a, b)| (a, Some(b)));
        if let Some(far) = far
            && let Some(t) = to[m].get(own.trim_end_matches('?'))
        {
            todo.push((*t, far.to_string()));
        }
        if !own.ends_with('?') && on[m].insert(name(own)) {
            todo.extend(strings(all[m].1.get("features").and_then(|v| v.get(own))).into_iter().map(|f| (m, f)));
        }
    }
    on
}

fn is_below(dir: &str, up: &str) -> bool {
    up.is_empty() || dir == up || dir.strip_prefix(up).is_some_and(|r| r.starts_with('/'))
}

fn std_too(deps: &mut Vec<(Name, Option<u32>)>) {
    deps.extend(["core", "alloc", "std"].iter().enumerate().map(|(i, n)| (name(n), Some(i as u32))));
    deps.extend(["test", "proc_macro"].iter().map(|n| (name(n), None)));
}

fn ident(n: &str) -> Name {
    name(&n.replace('-', "_"))
}

/// `a/b` and `../c` -> `a/c`
fn join(dir: &str, path: &str) -> String {
    let mut parts: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

/// The nearest manifest above with a `[workspace]`.
fn workspace<'v>(all: &'v [(&str, Value)], dir: &str) -> Option<&'v Value> {
    let mut d = dir;
    loop {
        if let Some((_, v)) = all.iter().find(|m| m.0 == d)
            && v.get("workspace").is_some()
        {
            return Some(v);
        }
        if d.is_empty() {
            return None;
        }
        d = d.rsplit_once('/').map_or("", |x| x.0);
    }
}

/// Each dependency: what it is called, and what is said of it.
fn depends(v: &Value, build: bool) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = vec![];
    let keys: &[&str] =
        if build { &["build-dependencies", "build_dependencies"] } else { &["dependencies", "dev-dependencies", "dev_dependencies"] };
    let others = v.get("target").and_then(Value::as_object).into_iter().flat_map(|t| t.values());
    for t in std::iter::once(v).chain(others) {
        for (n, d) in keys.iter().filter_map(|k| t.get(*k)?.as_object()).flatten() {
            if out.iter().all(|o| o.0 != *n) {
                out.push((n.clone(), if let Value::String(s) = d { json!({"version": s}) } else { d.clone() }));
            }
        }
    }
    out
}

/// Name -> versions in use.
type Lock = FxHashMap<String, Vec<String>>;

fn lock_of(root: &Path, dir: &str, disk: &Disk, seen: &mut FxHashMap<String, Option<Arc<Lock>>>) -> Option<Arc<Lock>> {
    if let Some(l) = seen.get(dir) {
        return l.clone();
    }
    let l = match disk.text(&root.join(dir).join("Cargo.lock")) {
        Ok(t) => {
            let mut all = Lock::default();
            let mut last = None;
            for l in t.lines() {
                if let Some(n) = l.strip_prefix("name = ") {
                    last = Some(n.trim_matches('"').to_string());
                } else if let (Some(v), Some(n)) = (l.strip_prefix("version = "), last.take()) {
                    all.entry(n).or_default().push(v.trim_matches('"').to_string());
                }
            }
            Some(Arc::new(all))
        }
        Err(_) if dir.is_empty() => None,
        Err(_) => lock_of(root, dir.rsplit_once('/').map_or("", |x| x.0), disk, seen),
    };
    seen.insert(dir.to_string(), l.clone());
    l
}

/// The folders cargo unpacks crates to.
fn places() -> Vec<PathBuf> {
    let home = std::env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
        Some(PathBuf::from(home).join(".cargo"))
    });
    let all = home.map(|h| h.join("registry/src")).and_then(|h| std::fs::read_dir(h).ok());
    all.into_iter().flatten().flatten().map(|e| e.path()).collect()
}

struct Store<'a> {
    root: &'a Path,
    disk: &'a Disk,
    kept: &'a Kept,
    places: Vec<PathBuf>,
    crates: FxHashMap<PathBuf, Option<u32>>,
    files: Vec<(String, Arc<FileFacts>)>,
    /// Of the package whose dependencies are looked for.
    lock: Option<Arc<Lock>>,
    shown: FxHashSet<Name>,
}

type Version = (u64, u64, u64, bool);

fn version(v: &str) -> Version {
    let (v, pre) = v.split_once(['-', '+']).map_or((v, false), |(a, _)| (a, true));
    let mut n = v.split('.').map(|p| p.trim().parse().unwrap_or(0));
    (n.next().unwrap_or(0), n.next().unwrap_or(0), n.next().unwrap_or(0), !pre)
}

/// `1.2` takes 1.2 up to 2; `0.3` only 0.3.
fn fits(asked: &str, v: Version) -> bool {
    let first = asked.split(',').next().unwrap_or("").trim().trim_start_matches(['^', '~', '=', '>', '<', ' ']);
    if first.is_empty() || first.starts_with('*') {
        return true;
    }
    let a = version(first);
    let dots = first.split('.').count();
    if asked.trim_start().starts_with('>') {
        return v >= a;
    }
    match () {
        _ if a.0 > 0 || dots == 1 => v.0 == a.0 && v >= a,
        _ if a.1 > 0 || dots == 2 => (v.0, v.1) == (a.0, a.1) && v >= a,
        _ => (v.0, v.1, v.2) == (a.0, a.1, a.2),
    }
}

impl Store<'_> {
    /// Where the source of this package is.
    fn find(&self, package: &str, said: &Value, lock: Option<&Lock>) -> Option<PathBuf> {
        if said.get("git").is_some() {
            return None;
        }
        let asked = said.get("version").and_then(Value::as_str).unwrap_or("*");
        let here = |v: &str| self.places.iter().map(|p| p.join(format!("{package}-{v}"))).find(|p| p.is_dir());
        if let Some(l) = lock {
            let all = l.get(package)?;
            let best = all.iter().filter(|v| fits(asked, version(v))).max_by_key(|v| version(v))?;
            return here(best);
        }
        let mut all: Vec<(Version, PathBuf)> = vec![];
        for p in &self.places {
            for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
                let n = e.file_name();
                let Some(v) = n.to_str().and_then(|n| n.strip_prefix(package)?.strip_prefix('-')) else { continue };
                if v.starts_with(|c: char| c.is_ascii_digit()) && fits(asked, version(v)) {
                    all.push((version(v), e.path()));
                }
            }
        }
        all.into_iter().max().map(|x| x.1)
    }

    /// Takes in the crate in `at`, and those it passes on.
    fn add(&mut self, at: PathBuf, out: &mut Crates, deep: u32) -> Option<u32> {
        if let Some(c) = self.crates.get(&at) {
            return *c;
        }
        self.crates.insert(at.clone(), None);
        let had = self.kept.0.lock().expect("crates").get(&at).cloned();
        let dep = match had {
            Some(d) => d,
            None => {
                let d = Arc::new(load(&at)?);
                self.kept.0.lock().expect("crates").insert(at.clone(), d.clone());
                d
            }
        };
        let p = dep.manifest.get("package")?;
        // What a macro crate has inside is no business of those who use it.
        let lib = dep.manifest.get("lib");
        if lib.is_some_and(|l| l.get("proc-macro").or(l.get("proc_macro")) == Some(&Value::Bool(true))) {
            self.crates.insert(at, Some(MAKES));
            return Some(MAKES);
        }
        let package = p.get("name")?.as_str()?;
        let called = lib.and_then(|l| l.get("name")?.as_str()).unwrap_or(package);
        let i = out.list.len() as u32;
        self.crates.insert(at.clone(), Some(i));
        out.list.push(Crate {
            name: ident(called),
            root: slashed(&dep.root).into_owned(),
            deps: vec![],
            edition: p.get("edition").and_then(Value::as_str).and_then(|e| e.parse().ok()).unwrap_or(2015),
            sort: Sort::Lib,
            package: package.into(),
            dir: slashed(&at).into_owned(),
            whole: false,
            features: None,
        });
        self.files.extend(dep.files.iter().cloned());
        let mut deps = vec![];
        for (n, d) in depends(&dep.manifest, false) {
            let id = ident(&n);
            let to = if deep < 6 && dep.passes.contains(&id) {
                let package = d.get("package").and_then(Value::as_str).unwrap_or(&n).to_string();
                self.find(&package, &d, self.lock.clone().as_deref()).and_then(|p| self.add(p, out, deep + 1))
            } else {
                None
            };
            deps.push((id, to));
        }
        std_too(&mut deps);
        out.list[i as usize].deps = deps;
        let _ = (self.root, self.disk, &self.shown);
        Some(i)
    }
}

/// A crate's files, from its first on along every `mod`.
fn load(at: &Path) -> Option<Dep> {
    let manifest = toml(&std::fs::read_to_string(at.join("Cargo.toml")).ok()?);
    let path = manifest.get("lib").and_then(|l| l.get("path")?.as_str()).unwrap_or("src/lib.rs");
    let root = at.join(path);
    let mut files: Vec<(String, Arc<FileFacts>)> = vec![];
    let mut wave = vec![(root.clone(), root.parent()?.to_path_buf())];
    let mut seen: FxHashSet<PathBuf> = wave.iter().map(|w| w.0.clone()).collect();
    let mut passes = FxHashSet::default();
    while !wave.is_empty() {
        let read: Vec<_> = wave
            .par_iter()
            .filter_map(|(p, dir)| {
                let m = std::fs::metadata(p).ok()?;
                // Tables, or bindings to a whole system.
                if m.len() > 4_000_000 {
                    return None;
                }
                let text = std::fs::read(p).ok()?;
                let text = String::from_utf8_lossy(&text);
                let text = if *p == root { written_out(&text, dir) } else { text };
                let facts = std::panic::catch_unwind(|| parse::read(&text, true).fit()).ok()?;
                Some((p.clone(), dir.clone(), Arc::new(facts)))
            })
            .collect();
        wave.clear();
        for (p, dir, facts) in read {
            let rs = facts.rust.as_ref()?;
            for (i, _) in rs.items.iter().enumerate() {
                for (to, below) in below(&facts, i as Ix, &dir, &p) {
                    if to.is_file() && seen.insert(to.clone()) {
                        wave.push((to, below));
                        break;
                    }
                }
            }
            let shown = rs.uses.iter().filter(|u| u.vis == Vis::All).filter_map(|u| rs.paths[u.path as usize].segs.first());
            passes.extend(shown.map(|s| s.name));
            passes.extend(rs.items.iter().filter_map(|i| if let What::Crate { name } = i.what { Some(name) } else { None }));
            files.push((slashed(&p).into_owned(), facts));
        }
    }
    (!files.is_empty()).then_some(Dep { manifest, root, files, passes })
}

/// `crate_root!();` with what the macro stands for put in its place: serde has all of itself in one.
fn written_out<'a>(text: &'a str, dir: &Path) -> Cow<'a, str> {
    let call = |l: &'a str| l.strip_suffix("!();").filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
    let Some(n) = text.lines().find_map(call) else { return text.into() };
    let body = |text: &str| -> Option<String> {
        let from = text.find(&format!("macro_rules! {n} {{"))?;
        let text = &text[from..];
        let toks = lex::lex(text).toks;
        // `macro_rules`, `!`, the name, `{`, `(`, `)`, `=>`, `{`
        let open = toks.iter().enumerate().skip(6).take(3).find(|(_, t)| t.k == lex::K::Open(b'{'))?.0;
        if toks[4].k != lex::K::Open(b'(') || toks[4].pair != 5 {
            return None;
        }
        Some(text[toks[open].end as usize..toks[toks[open].pair as usize].at as usize].to_string())
    };
    let body = body(text).or_else(|| body(&std::fs::read_to_string(dir.join(format!("{n}.rs"))).ok()?));
    body.map_or(text.into(), |b| text.replacen(&format!("{n}!();"), &b, 1).into())
}

/// Where `mod x;` may lead, and the folder for the `mod`s in it. `dir` is that of the file at `at`.
pub fn below(facts: &FileFacts, i: Ix, dir: &Path, at: &Path) -> Vec<(PathBuf, PathBuf)> {
    let Some(rs) = &facts.rust else { return vec![] };
    let it = &rs.items[i as usize];
    let What::Mod { inner: None, path } = &it.what else { return vec![] };
    let inside = &rs.scopes[it.scope as usize].dirs;
    let mut base = dir.to_path_buf();
    if let Some(p) = path {
        // Beside the file, whatever that is called; or below the modules around it.
        if inside.is_empty() {
            base = at.parent().unwrap_or(dir).to_path_buf();
        } else {
            base.extend(inside.iter().map(|d| &**d));
        }
        let to = tidy(&base.join(&**p));
        let below = to.parent().unwrap_or(&base).to_path_buf();
        return vec![(to, below)];
    }
    base.extend(inside.iter().map(|d| &**d));
    let Some(d) = it.def else { return vec![] };
    let n = &*facts.defs[d as usize].name;
    vec![(base.join(format!("{n}.rs")), base.join(n)), (base.join(n).join("mod.rs"), base.join(n))]
}

/// Without `..`
fn tidy(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            c => out.push(c),
        }
    }
    out
}

// ── TOML ────────────────────────────────────────────────────────────────────

/// As much of TOML as manifests have. What cannot be read is left out.
pub fn toml(text: &str) -> Value {
    let mut root = Value::Object(Map::new());
    let mut at: Vec<String> = vec![];
    let mut p = Toml { b: text.as_bytes(), text, i: 0 };
    loop {
        p.blank(true);
        if p.i >= p.b.len() {
            return root;
        }
        if p.b[p.i] == b'[' {
            let many = p.b.get(p.i + 1) == Some(&b'[');
            p.i += 1 + many as usize;
            at = p.key();
            if many {
                let mut to = &mut root;
                for k in &at[..at.len().max(1) - 1] {
                    to = step(to, k);
                }
                if let (Some(k), Some(o)) = (at.last(), to.as_object_mut()) {
                    let list = o.entry(k.clone()).or_insert_with(|| json!([]));
                    if let Some(l) = list.as_array_mut() {
                        l.push(json!({}));
                    }
                }
            } else {
                at.iter().fold(&mut root, |to, k| step(to, k));
            }
            p.line();
            continue;
        }
        let key = p.key();
        p.blank(false);
        if key.is_empty() || p.b.get(p.i) != Some(&b'=') {
            p.line();
            continue;
        }
        p.i += 1;
        let v = p.value();
        let mut to = at.iter().chain(&key[..key.len() - 1]).fold(&mut root, |to, k| step(to, k));
        if to.is_array() {
            to = to.as_array_mut().and_then(|l| l.last_mut()).expect("a table was added");
        }
        if let (Some(o), Some(v)) = (to.as_object_mut(), v) {
            o.insert(key[key.len() - 1].clone(), v);
        }
        p.line();
    }
}

/// Into a table, or the last of a list of tables.
fn step<'v>(v: &'v mut Value, k: &str) -> &'v mut Value {
    let v = if v.is_array() { v.as_array_mut().and_then(|l| l.last_mut()).expect("a table was added") } else { v };
    if !v.is_object() {
        *v = json!({});
    }
    v.as_object_mut().expect("just made one").entry(k.to_string()).or_insert_with(|| json!({}))
}

struct Toml<'t> {
    b: &'t [u8],
    text: &'t str,
    i: usize,
}

impl Toml<'_> {
    /// Past spaces, and past lines and comments too.
    fn blank(&mut self, lines: bool) {
        while let Some(c) = self.b.get(self.i) {
            match c {
                b' ' | b'\t' | b'\r' => self.i += 1,
                b'\n' if lines => self.i += 1,
                b'#' if lines => self.line(),
                _ => break,
            }
        }
    }

    fn line(&mut self) {
        while self.i < self.b.len() && self.b[self.i] != b'\n' {
            self.i += 1;
        }
    }

    /// `a.b."c d"`
    fn key(&mut self) -> Vec<String> {
        let mut out = vec![];
        loop {
            self.blank(false);
            let from = self.i;
            match self.b.get(self.i) {
                Some(b'"' | b'\'') => {
                    if let Some(Value::String(s)) = self.value() {
                        out.push(s);
                    }
                }
                _ => {
                    while self.b.get(self.i).is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')) {
                        self.i += 1;
                    }
                    if from == self.i {
                        return out;
                    }
                    out.push(self.text[from..self.i].to_string());
                }
            }
            self.blank(false);
            if self.b.get(self.i) != Some(&b'.') {
                return out;
            }
            self.i += 1;
        }
    }

    fn value(&mut self) -> Option<Value> {
        self.blank(false);
        let c = *self.b.get(self.i)?;
        match c {
            b'"' | b'\'' => {
                let long = self.b[self.i..].starts_with(&[c, c, c]);
                let n = if long { 3 } else { 1 };
                self.i += n;
                let from = self.i;
                while self.i < self.b.len() && !self.b[self.i..].starts_with(&[c, c, c][..n]) {
                    self.i += if self.b[self.i] == b'\\' && c == b'"' { 2 } else { 1 };
                    if !long && self.b.get(self.i) == Some(&b'\n') {
                        return None;
                    }
                }
                let s = self.text.get(from..self.i.min(self.b.len()))?.to_string();
                self.i += n;
                Some(Value::String(if c == b'"' { s.replace("\\\"", "\"").replace("\\\\", "\\") } else { s }))
            }
            b'[' => {
                self.i += 1;
                let mut all = vec![];
                loop {
                    self.blank(true);
                    match self.b.get(self.i)? {
                        b']' => {
                            self.i += 1;
                            return Some(Value::Array(all));
                        }
                        b',' => self.i += 1,
                        _ => all.push(self.value()?),
                    }
                }
            }
            b'{' => {
                self.i += 1;
                let mut all = json!({});
                loop {
                    self.blank(true);
                    match self.b.get(self.i)? {
                        b'}' => {
                            self.i += 1;
                            return Some(all);
                        }
                        b',' => self.i += 1,
                        _ => {
                            let k = self.key();
                            self.blank(false);
                            if k.is_empty() || self.b.get(self.i) != Some(&b'=') {
                                return None;
                            }
                            self.i += 1;
                            let v = self.value()?;
                            let to = k[..k.len() - 1].iter().fold(&mut all, |to, k| step(to, k));
                            to.as_object_mut()?.insert(k[k.len() - 1].clone(), v);
                        }
                    }
                }
            }
            _ => {
                let from = self.i;
                while self.b.get(self.i).is_some_and(|c| !matches!(c, b',' | b']' | b'}' | b'\n' | b'#' | b' ' | b'\r')) {
                    self.i += 1;
                }
                let s = &self.text[from..self.i];
                Some(match s {
                    "" => return None,
                    "true" => Value::Bool(true),
                    "false" => Value::Bool(false),
                    _ => s.parse::<i64>().map_or_else(|_| Value::String(s.into()), Value::from),
                })
            }
        }
    }
}
