//! Code a project uses but did not write, read from where it is installed: Go's
//! standard library and the modules in the download cache, the type declarations of
//! npm packages, and the Python packages in the project's virtual environment. What
//! Python's own library offers comes along in `typeshed.txt`, and a little of Django, which
//! has no types and is often not installed, in `django.txt`. Only what types can lead
//! to is read. What is not installed stays unknown.

use crate::disk::{canonical, slashed};
use crate::facts::*;
use crate::link::{Dest, File};
use oxc_resolver::{ResolveOptions, Resolver};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

type Slot<T> = Arc<OnceLock<T>>;

/// Installed files do not change while a process runs, so each is read once.
#[derive(Default)]
pub struct Installed {
    files: Mutex<FxHashMap<PathBuf, Slot<Option<Arc<FileFacts>>>>>,
    dirs: Mutex<FxHashMap<PathBuf, Slot<Vec<PathBuf>>>>,
    names: Mutex<FxHashMap<PathBuf, Slot<Arc<FxHashSet<String>>>>>,
    adding: Mutex<FxHashMap<PathBuf, Slot<bool>>>,
    pub java: crate::nom::outside::Kept,
    pub php: crate::php::composer::Kept,
    pub rust: crate::rust::cargo::Kept,
}

fn once<K: std::hash::Hash + Eq + Clone, T: Clone>(m: &Mutex<FxHashMap<K, Slot<T>>>, k: &K, make: impl FnOnce() -> T) -> T {
    let slot = m.lock().expect("installed files").entry(k.clone()).or_default().clone();
    slot.get_or_init(make).clone()
}

impl Installed {
    /// The files that make up the package in `dir`.
    fn list(&self, dir: &PathBuf) -> Vec<PathBuf> {
        once(&self.dirs, dir, || {
            let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
            let mut out: Vec<PathBuf> = rd
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("_");
                    n.ends_with(".go") && !n.ends_with("_test.go") && !n.starts_with(['_', '.']) && crate::gobuild::may_be_built(n, "")
                })
                .collect();
            out.sort_unstable();
            out
        })
    }

    /// What is in `dir`, by name.
    fn names(&self, dir: &Path) -> Arc<FxHashSet<String>> {
        once(&self.names, &dir.to_path_buf(), || {
            let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
            Arc::new(all.filter_map(|e| e.file_name().into_string().ok()).collect())
        })
    }

    /// Does this declaration file add to a module other than itself?
    fn adds(&self, p: &PathBuf) -> bool {
        once(&self.adding, p, || std::fs::read(p).is_ok_and(|t| String::from_utf8_lossy(&t).contains("\ndeclare module ")))
    }

    fn facts(&self, p: &PathBuf) -> Option<Arc<FileFacts>> {
        once(&self.files, p, || {
            let path = slashed(p);
            let text = match path.strip_prefix(TYPESHED) {
                Some(p) => STUBS.get(p)?.as_bytes().into(),
                None if path.starts_with(TSLIB) => LIBS.iter().find(|l| l.0 == &path[TSLIB.len()..])?.1.as_bytes().into(),
                None => std::borrow::Cow::Owned(std::fs::read(p).ok()?),
            };
            let text = String::from_utf8_lossy(&text);
            let read = || {
                if path.ends_with(".pyi") || path.ends_with(".py") {
                    return Some(crate::python::declarations(&path, &text));
                }
                if path.ends_with(".go") {
                    crate::golang::declarations(&path, &text)
                } else {
                    Some(crate::extract::declarations(&path, &text))
                }
            };
            std::panic::catch_unwind(read).ok()?.map(|f| Arc::new(f.fit()))
        })
    }
}

/// `1.25.7` as numbers that compare; `1.26rc1` comes before `1.26.0`.
fn version(v: &str) -> (Vec<u64>, bool, Vec<Result<u64, String>>) {
    let v = v.trim_start_matches(['v', 'g', 'o']);
    let v = v.split('+').next().unwrap_or(v);
    let cut = v.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(v.len());
    let (nums, pre) = v.split_at(cut);
    let mut nums: Vec<u64> = nums.split('.').filter_map(|n| n.parse().ok()).collect();
    nums.resize(3, 0);
    let pre = pre.trim_start_matches('-');
    (nums, pre.is_empty(), pre.split('.').map(|p| p.parse().map_err(|_| p.to_string())).collect())
}

/// What one `go.mod` (or a workspace of them) says about modules outside the project.
#[derive(Default)]
struct Requires {
    /// Module path -> version, longest path first.
    modules: Vec<(String, String)>,
    replaced: FxHashMap<String, PathBuf>,
    /// `vendor/`, when there is one.
    vendor: Option<PathBuf>,
}

/// The lines of a `go.mod`, blocks taken apart: `require a v1`.
fn directives(text: &str) -> Vec<Vec<&str>> {
    let mut block: Option<&str> = None;
    let mut out = vec![];
    for l in text.lines() {
        let l = l.split("//").next().unwrap_or("").trim();
        let mut w: Vec<&str> = l.split_whitespace().map(|w| w.trim_matches('"')).collect();
        match (w.as_slice(), block) {
            ([], _) => {}
            ([")"], _) => block = None,
            ([d, "("], None) => block = Some(d),
            (_, Some(d)) => {
                w.insert(0, d);
                out.push(w);
            }
            _ => out.push(w),
        }
    }
    out
}

pub struct Go {
    /// `GOROOT/src`, if it is as new as the project asks for.
    std: Option<PathBuf>,
    /// Which Go 1.x that is, or the one the project asks for.
    go: u32,
    cache: Option<PathBuf>,
    /// Folder of each `go.mod` in the project, deepest first.
    mods: Vec<(String, Requires)>,
}

/// Which list of modules an outside file's own imports are looked up in.
type Scope = Option<usize>;
const STD: Scope = None;

impl Go {
    pub fn new(root: &Path, dirs: &[String]) -> Self {
        let mut wanted = String::from("1.0");
        let newer = |a: &str, b: &str| version(a) > version(b);
        let mut mods: Vec<(String, Requires)> = vec![];
        let read = |dir: &Path, text: &str, wanted: &mut String| {
            let mut r = Requires::default();
            for d in directives(text) {
                match d.as_slice() {
                    ["require", m, v, ..] => r.modules.push((m.to_string(), v.to_string())),
                    ["go", v] | ["toolchain", v] => {
                        let v = v.trim_start_matches("go");
                        if v != "default" && newer(v, wanted) {
                            *wanted = v.to_string();
                        }
                    }
                    ["replace", m, rest @ ..] => {
                        let Some(i) = rest.iter().position(|w| *w == "=>") else { continue };
                        match rest[i + 1..] {
                            [to] => {
                                r.replaced.insert(m.to_string(), dir.join(to));
                            }
                            [to, v] => {
                                r.replaced.insert(m.to_string(), PathBuf::from(format!("{}@{v}", escaped(to))));
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
            r
        };
        for d in dirs {
            let at = root.join(d);
            let Ok(text) = std::fs::read_to_string(at.join("go.mod")) else { continue };
            let mut r = read(&at, &text, &mut wanted);
            r.vendor = Some(at.join("vendor")).filter(|v| v.join("modules.txt").exists());
            mods.push((d.clone(), r));
        }
        // A workspace uses one version of everything: the newest any member asks for.
        if let Ok(text) = std::fs::read_to_string(root.join("go.work")) {
            let mut best: FxHashMap<String, String> = FxHashMap::default();
            let mut replaced = read(root, &text, &mut wanted).replaced;
            for (_, r) in &mods {
                for (m, v) in &r.modules {
                    let b = best.entry(m.clone()).or_insert_with(|| v.clone());
                    if newer(v, b) {
                        *b = v.clone();
                    }
                }
                for (m, p) in &r.replaced {
                    replaced.entry(m.clone()).or_insert_with(|| p.clone());
                }
            }
            for (_, r) in &mut mods {
                r.modules = best.iter().map(|(m, v)| (m.clone(), v.clone())).collect();
                r.replaced = replaced.clone();
            }
        }
        for (_, r) in &mut mods {
            r.modules.sort_by_key(|m| (std::cmp::Reverse(m.0.len()), m.0.clone()));
        }
        mods.sort_by_key(|m| (std::cmp::Reverse(m.0.len()), m.0.clone()));
        let cache = module_cache();
        let std = goroot(&wanted, cache.as_deref());
        let found = std.as_ref().and_then(|s| std::fs::read_to_string(s.with_file_name("VERSION")).ok());
        let go = version(found.as_deref().and_then(|v| v.split_whitespace().next()).unwrap_or(&wanted)).0[1];
        // Nothing says which: new enough for everything.
        Go { std, go: if go == 0 { u32::MAX } else { go as u32 }, cache, mods }
    }

    /// The `go.mod` a project file is under.
    fn scope(&self, path: &str) -> Scope {
        self.mods.iter().position(|(d, _)| d.is_empty() || path.strip_prefix(d.as_str()).is_some_and(|r| r.starts_with('/')))
    }

    /// The folder of package `spec`, and where the imports in it are looked up.
    fn find(&self, from: Scope, spec: &str) -> Option<(PathBuf, Scope)> {
        if matches!(spec, "C" | "unsafe" | "") {
            return None;
        }
        if !spec.split('/').next().is_some_and(|w| w.contains('.')) {
            return Some((self.std.as_ref()?.join(spec), STD));
        }
        let Some(at) = from else { return Some((self.std.as_ref()?.join("vendor").join(spec), STD)) };
        let r = &self.mods[at].1;
        if let Some(v) = &r.vendor {
            return Some((v.join(spec), from));
        }
        r.modules.iter().find_map(|(m, v)| {
            let sub = spec.strip_prefix(m.as_str()).filter(|r| r.is_empty() || r.starts_with('/'))?.trim_start_matches('/');
            let at = match r.replaced.get(m) {
                Some(p) if p.is_absolute() => p.clone(),
                Some(p) => self.cache.as_ref()?.join(p),
                None => self.cache.as_ref()?.join(format!("{}@{v}", escaped(m))),
            };
            let at = if sub.is_empty() { at } else { at.join(sub) };
            at.is_dir().then_some((at, from))
        })
    }

    /// Adds to `files` every outside package the project's types can lead to, and
    /// points the imports at them.
    pub fn add(&self, files: &mut Vec<File>, installed: &Installed) {
        let own = files.len();
        for f in files.iter_mut() {
            let Some(line) = f.facts.by_version.clone() else { continue };
            let (built, may) = crate::gobuild::by_go(&f.path, &line, self.go);
            if (built, may) != (f.facts.built, f.facts.may_be_built) {
                let facts = Arc::make_mut(&mut f.facts);
                (facts.built, facts.may_be_built) = (built, may);
            }
        }
        let mut at: FxHashMap<PathBuf, Option<u32>> = FxHashMap::default();
        let mut scopes: Vec<Scope> = files.iter().map(|f| self.scope(&f.path)).collect();
        let mut from = 0;
        // Says what `error` is; nothing imports it.
        let mut builtin = self.std.as_ref().map(|s| (s.join("builtin"), STD));
        while from < files.len() {
            // What the files of the last round import.
            let asks: Vec<(u32, Str, PathBuf, Scope)> = (from..files.len())
                .into_par_iter()
                // A file for another system sees packages that are not read here.
                .filter(|i| files[*i].facts.may_be_built && !(*i < own && scopes[*i].is_none()))
                .flat_map_iter(|i| {
                    let f = &files[i];
                    let open = f.facts.specs.iter().filter(|s| i >= own || f.dests.get(*s) == Some(&Dest::External));
                    open.filter_map(|s| self.find(scopes[i], s).map(|(d, sc)| (i as u32, s.clone(), d, sc))).collect::<Vec<_>>()
                })
                .collect();
            let mut new: Vec<(PathBuf, Scope)> = vec![];
            for (d, sc) in builtin.take().iter().map(|b| (&b.0, &b.1)).chain(asks.iter().map(|a| (&a.2, &a.3))) {
                if !at.contains_key(d) {
                    at.insert(d.clone(), None);
                    new.push((d.clone(), *sc));
                }
            }
            let listed: Vec<(PathBuf, usize)> =
                new.par_iter().enumerate().flat_map_iter(|(i, (d, _))| installed.list(d).into_iter().map(move |p| (p, i))).collect();
            let read: Vec<Option<Arc<FileFacts>>> = listed.par_iter().map(|(p, _)| installed.facts(p)).collect();
            from = files.len();
            for ((p, i), facts) in listed.into_iter().zip(read) {
                let Some(facts) = facts else { continue };
                let (dir, scope) = &new[i];
                let ix = files.len() as u32;
                let first = at.get_mut(dir).expect("just added");
                // `package main` beside a library is a tool that is run by hand.
                if &*facts.package != "main" && &*facts.package != "documentation" {
                    first.get_or_insert(ix);
                }
                files.push(File {
                    path: slashed(&p).into_owned(),
                    facts,
                    dests: FxHashMap::default(),
                    jsx: None,
                    lost: vec![],
                    nowhere: vec![],
                    auto: None,
                });
                scopes.push(*scope);
            }
            for (f, spec, dir, _) in asks {
                if let Some(Some(d)) = at.get(&dir) {
                    files[f as usize].dests.insert(spec, Dest::File(*d));
                }
            }
        }
        for f in files[own..].iter_mut().filter(|f| f.facts.go) {
            for s in &f.facts.specs {
                f.dests.entry(s.clone()).or_insert(Dest::External);
            }
        }
    }
}

/// Reads the type declarations of npm packages.
pub struct Node {
    resolver: Resolver,
}

/// Beyond this many files a dependency costs more than it tells.
const MAX_DECLARATIONS: usize = 4000;

/// Packages in `node_modules/@types` that declare what is there without an import.
/// Others in there matter once something imports them.
fn is_global(types: &str) -> bool {
    matches!(types, "node" | "bun" | "web" | "jest" | "mocha" | "jasmine" | "react" | "chrome" | "k6" | "deno")
        || types.starts_with("wicg")
        || types.starts_with("dom-")
}

/// Modules that come with Node. A package of the same name is something else.
fn is_node(spec: &str) -> bool {
    const ALL: &str = " assert async_hooks buffer child_process cluster console constants crypto dgram diagnostics_channel dns domain events fs http http2 https inspector module net os path perf_hooks process punycode querystring readline repl stream string_decoder sys timers tls trace_events tty url util v8 vm wasi worker_threads zlib ";
    let top = spec.split('/').next().unwrap_or(spec);
    spec.starts_with("node:") || ALL.split(' ').any(|m| !m.is_empty() && m == top)
}

/// The entries of `"types": [..]` in a `tsconfig.json`.
fn configured(text: &str) -> Vec<String> {
    let Some(list) = text.split_once("\"types\"").and_then(|(_, r)| r.trim_start().strip_prefix(':')) else { return vec![] };
    let Some((list, _)) = list.trim_start().strip_prefix('[').and_then(|l| l.split_once(']')) else { return vec![] };
    list.split('"').skip(1).step_by(2).map(|s| s.to_string()).collect()
}

/// `"typesVersions": { ">=4.1": { "lib/old.d.ts": ["lib/new.d.ts"] } }`: what a recent
/// compiler reads in place of `file`.
fn for_this_version(json: &Path, file: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(json).ok()?;
    if !text.contains("typesVersions") {
        return None;
    }
    let all: serde_json::Value = serde_json::from_str(&text).ok()?;
    let dir = json.parent()?;
    let here = canonical(dir).ok()?;
    let at = file.strip_prefix(dir).or(file.strip_prefix(&here)).ok()?;
    let at = &*slashed(at);
    let recent = |range: &str| {
        let r = range.trim();
        r == "*"
            || r.starts_with('>')
                && r.trim_start_matches(['>', '=', ' ']).split('.').next().and_then(|n| n.parse().ok()).is_some_and(|n: u32| n < 6)
    };
    let (_, paths) = all.get("typesVersions")?.as_object()?.iter().find(|(r, _)| recent(r))?;
    for (from, to) in paths.as_object()? {
        let to = to.as_array()?.first()?.as_str()?;
        let p = match from.split_once('*') {
            None if from.trim_start_matches("./") == at => to.to_string(),
            Some((a, b)) if at.len() >= a.len() + b.len() && at.starts_with(a) && at.ends_with(b) => {
                to.replacen('*', &at[a.len()..at.len() - b.len()], 1)
            }
            _ => continue,
        };
        return Some(dir.join(p.trim_start_matches("./"))).filter(|p| p.is_file());
    }
    None
}

impl Default for Node {
    fn default() -> Self {
        let own = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let resolver = Resolver::new(ResolveOptions {
            extensions: own(&[".ts", ".tsx", ".d.ts", ".mts", ".cts", ".d.mts", ".d.cts"]),
            extension_alias: vec![
                (".js".into(), own(&[".d.ts", ".ts", ".tsx"])),
                (".jsx".into(), own(&[".d.ts", ".tsx"])),
                (".mjs".into(), own(&[".d.mts", ".mts"])),
                (".cjs".into(), own(&[".d.cts", ".cts"])),
            ],
            condition_names: own(&["types", "import", "module", "node", "default", "require"]),
            main_fields: own(&["types", "typings", "main"]),
            ..Default::default()
        });
        Node { resolver }
    }
}

impl Node {
    fn find(&self, from: &Path, spec: &str) -> Option<PathBuf> {
        let typed = |p: &Path| {
            let s = p.to_string_lossy();
            if [".ts", ".tsx", ".mts", ".cts"].iter().any(|e| s.ends_with(e)) {
                return Some(p.to_path_buf());
            }
            let pairs = [(".js", ".d.ts"), (".mjs", ".d.mts"), (".cjs", ".d.cts"), (".js", ".d.mts")];
            pairs.iter().filter_map(|(js, ts)| Some(PathBuf::from(format!("{}{ts}", s.strip_suffix(js)?)))).find(|p| p.is_file())
        };
        // `./logo.svg?raw` is what a bundler makes of a file.
        if is_node(spec) || spec.contains('?') {
            return None;
        }
        let look = |spec: &str| {
            let r = self.resolver.resolve_file(from, spec).ok()?;
            let p = typed(r.path())?;
            Some(r.package_json().and_then(|j| for_this_version(j.path(), &p)).unwrap_or(p))
        };
        if let Some(name) = spec.strip_prefix("types:") {
            return look(&format!("@types/{name}")).or_else(|| look(name));
        }
        if let Some(p) = look(spec) {
            return Some(p);
        }
        if spec.starts_with(['.', '/', '#']) {
            return None;
        }
        // Types kept by others: `@types/lodash`, `@types/babel__core`.
        let named = spec.strip_prefix('@').map_or(spec.to_string(), |s| s.replacen('/', "__", 1));
        look(&format!("@types/{named}"))
    }

    /// What every TypeScript file here can use without an import: the declarations that
    /// come with the compiler, and the types packages it is told to take in. Also
    /// whether one of those is not installed.
    fn everywhere(&self, root: &Path, files: &[File]) -> (Vec<PathBuf>, bool) {
        let mut dirs: Vec<&str> = vec![""];
        let mut seen: FxHashSet<&str> = FxHashSet::default();
        for f in files.iter().filter(|f| [".ts", ".tsx", ".mts", ".cts"].iter().any(|e| f.path.ends_with(e))) {
            let mut d = f.path.as_str();
            while let Some((up, _)) = d.rsplit_once('/') {
                d = up;
                if !seen.insert(d) {
                    break;
                }
                dirs.push(d);
            }
        }
        let mut out: Vec<PathBuf> = vec![];
        let mut missing = false;
        let found: Vec<(Option<PathBuf>, Vec<PathBuf>, bool)> = dirs
            .par_iter()
            .map(|d| {
                let dir = root.join(d);
                let (mut lib, mut types, mut missing) = (None, vec![], false);
                let here = std::fs::read_dir(&dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok());
                for n in here {
                    if n == "node_modules" {
                        lib = compiler_lib(&dir.join("node_modules"));
                        let all = std::fs::read_dir(dir.join("node_modules/@types")).into_iter().flatten().flatten();
                        let names = all.filter_map(|e| e.file_name().into_string().ok()).filter(|n| is_global(n));
                        types.extend(names.filter_map(|n| self.find(&dir.join("x.ts"), &format!("types:{n}"))));
                    } else if n.starts_with("tsconfig") && n.ends_with(".json") {
                        for t in configured(&std::fs::read_to_string(dir.join(&n)).unwrap_or_default()) {
                            let spec = if t.starts_with('.') { t } else { format!("types:{t}") };
                            match self.find(&dir.join("x.ts"), &spec) {
                                Some(p) => types.push(p),
                                None => missing |= !spec.starts_with('.'),
                            }
                        }
                    }
                }
                (lib, types, missing)
            })
            .collect();
        let lib = found.iter().find_map(|f| f.0.clone());
        for (_, types, m) in found {
            missing |= m;
            types.into_iter().for_each(|t| {
                if !out.contains(&t) {
                    out.push(t)
                }
            });
        }
        let any_ts = files.iter().any(|f| [".ts", ".tsx", ".mts", ".cts"].iter().any(|e| f.path.ends_with(e)));
        let lib = lib.and_then(|l| canonical(&l).ok());
        if lib.is_none() && any_ts {
            missing = true;
            out.splice(0..0, LIBS.iter().map(|l| PathBuf::from(format!("{TSLIB}{}", l.0))));
        }
        if let Some(lib) = lib {
            let mut all: Vec<PathBuf> = std::fs::read_dir(&lib)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|e| {
                    let n = e.file_name().into_string().unwrap_or_default();
                    n.starts_with("lib.") && n.ends_with(".d.ts") && !["webworker", "scripthost", "full"].iter().any(|x| n.contains(x))
                })
                .map(|e| e.path())
                .collect();
            // Where most things are declared first; the others add to them.
            all.sort_unstable_by_key(|p| (!["lib.es5.d.ts", "lib.dom.d.ts"].iter().any(|n| p.ends_with(n)), p.clone()));
            out.splice(0..0, all);
        }
        (out, missing)
    }

    /// Adds the declarations of every package the project imports, and of what is there
    /// without an import. Says whether all of the latter could be found.
    pub fn add(&self, root: &Path, files: &mut Vec<File>, installed: &Installed) -> bool {
        let own = files.len();
        let mut at: FxHashMap<PathBuf, Option<u32>> = FxHashMap::default();
        // `declare module "x"` -> its own file.
        let mut modules: FxHashMap<Str, u32> = FxHashMap::default();
        let (mut everywhere, missing) = self.everywhere(root, files);
        let mut versions: FxHashMap<String, String> = FxHashMap::default();
        let mut from = 0;
        while from < files.len() && files.len() - own < MAX_DECLARATIONS {
            let asks: Vec<(u32, Str, PathBuf)> = (from..files.len())
                .into_par_iter()
                .filter(|i| files[*i].facts.is_script())
                .flat_map_iter(|i| {
                    let f = &files[i];
                    let open = f.facts.specs.iter().filter(|s| i >= own || f.dests.get(*s) == Some(&Dest::External));
                    let here = root.join(f.path.split('#').next().unwrap_or(&f.path));
                    let open = open.chain(&f.facts.wants).chain(f.jsx.iter().filter(|s| f.dests.get(*s) == Some(&Dest::External)));
                    let mut asks: Vec<_> = open.filter_map(|s| self.find(&here, s).map(|p| (i as u32, s.clone(), p))).collect();
                    let idle = f.facts.idle.iter().filter(|_| i >= own).filter_map(|s| Some((i as u32, s.clone(), self.find(&here, s)?)));
                    asks.extend(idle.filter(|(_, _, p)| installed.adds(p)));
                    asks
                })
                .collect();
            // Of a package that declares globals, one version is enough, and two are at odds.
            let mut one = |p: PathBuf| {
                let s = slashed(&p);
                let Some(at) = s.rfind("/node_modules/@types/").map(|i| i + 21) else { return p };
                let Some((name, rest)) = s[at..].split_once('/').filter(|(n, _)| is_global(n)) else { return p };
                let dir = s[..at + name.len()].to_string();
                let first = versions.entry(name.to_string()).or_insert(dir);
                PathBuf::from(format!("{first}/{rest}"))
            };
            let first: Vec<PathBuf> = std::mem::take(&mut everywhere).into_iter().map(&mut one).collect();
            let asks: Vec<(u32, Str, PathBuf)> = asks.into_iter().map(|(f, s, p)| (f, s, one(p))).collect();
            let mut new: Vec<PathBuf> = vec![];
            for p in first.iter().chain(asks.iter().map(|a| &a.2)) {
                if !at.contains_key(p) {
                    at.insert(p.clone(), None);
                    new.push(p.clone());
                }
            }
            let read: Vec<Option<Arc<FileFacts>>> = new.par_iter().map(|p| installed.facts(p)).collect();
            from = files.len();
            for (p, facts) in new.into_iter().zip(read) {
                let Some(facts) = facts else { continue };
                at.insert(p.clone(), Some(files.len() as u32));
                let path = slashed(&p).into_owned();
                let inner = facts.modules.iter().map(|(n, m)| (Some(n.clone()), format!("{path}#{n}"), m.clone())).collect::<Vec<_>>();
                files.push(File { path, facts, dests: FxHashMap::default(), jsx: None, lost: vec![], nowhere: vec![], auto: None });
                for (name, path, facts) in inner {
                    let (name, new) = (name.unwrap_or_default(), files.len() as u32);
                    let first = *modules.entry(name.clone()).or_insert(new);
                    // `@types/node` says in two files what `node:buffer` has.
                    if first != new {
                        let also: Str = format!("{name}#{new}").into();
                        let f = &mut files[first as usize];
                        Arc::make_mut(&mut f.facts).stars.push(also.clone());
                        f.dests.insert(also, Dest::File(new));
                    }
                    files.push(File { path, facts, dests: FxHashMap::default(), jsx: None, lost: vec![], nowhere: vec![], auto: None });
                }
            }
            for (f, spec, p) in asks {
                if let Some(Some(d)) = at.get(&p) {
                    // One file may declare all of a package: `declare module 'svelte/store'`.
                    let facts = &files[*d as usize].facts;
                    let inner = if facts.is_module { None } else { facts.modules.iter().position(|m| m.0 == spec) };
                    let d = inner.map_or(*d, |i| *d + 1 + i as u32);
                    files[f as usize].dests.insert(spec, Dest::File(d));
                }
            }
        }
        let known = |s: &Str| modules.get(s).map_or(Dest::External, |m| Dest::File(*m));
        // The file a package names may only point at the one with its `declare module`.
        let hollow: FxHashSet<u32> = (own..files.len())
            .filter(|i| {
                let f = &files[*i].facts;
                f.is_script() && !f.is_module && f.exports.is_empty() && f.stars.is_empty() && !files[*i].path.contains('#')
            })
            .map(|i| i as u32)
            .collect();
        for f in files.iter_mut().filter(|f| f.facts.is_script()) {
            for (s, d) in f.dests.iter_mut() {
                if let Dest::File(i) = d
                    && hollow.contains(i)
                    && !s.starts_with(['.', '/'])
                    && !s.starts_with("types:")
                {
                    *d = known(s);
                }
            }
        }
        for f in &mut files[own..] {
            for s in &f.facts.specs {
                f.dests.entry(s.clone()).or_insert(known(s));
            }
        }
        for f in files[..own].iter_mut().filter(|f| f.facts.is_script()) {
            f.dests.iter_mut().filter(|(_, d)| **d == Dest::External).for_each(|(s, d)| *d = known(s));
        }
        !missing
    }
}

/// In the download cache, `A` is written `!a`.
/// Where TypeScript's own declarations are said to be when it is not installed.
const TSLIB: &str = "typescript/";

/// Where the installed TypeScript keeps the declarations of the platform. Since version 7
/// they are in a package of their own for each system, next to it.
fn compiler_lib(modules: &Path) -> Option<PathBuf> {
    let has = |p: PathBuf| p.join("lib.es5.d.ts").is_file().then_some(p);
    let ts = canonical(&modules.join("typescript")).ok()?;
    has(ts.join("lib")).or_else(|| {
        let near = std::fs::read_dir(ts.parent()?.join("@typescript")).ok()?;
        near.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("typescript-")).find_map(|e| has(e.path().join("lib")))
    })
}

/// The compiler's `lib.*.d.ts`, version 6.0.3, without comments (Apache-2.0, see `licenses`).
static LIBS: LazyLock<Vec<(&str, &str)>> =
    LazyLock::new(|| include_str!("tslib.txt").split('\x01').skip(1).filter_map(|f| f.split_once('\n')).collect());

/// Where the types of Python's own library are said to be.
pub const TYPESHED: &str = "typeshed/";

/// Path below `stdlib` -> text.
static STUBS: LazyLock<FxHashMap<&str, &str>> = LazyLock::new(|| {
    [include_str!("typeshed.txt"), include_str!("django.txt")]
        .iter()
        .flat_map(|t| t.split('\x01').skip(1))
        .filter_map(|f| f.split_once('\n'))
        .collect()
});

/// Is this a module of `django.txt`, which names a few of many things?
pub fn is_sketch(path: &str) -> bool {
    path.strip_prefix(TYPESHED).is_some_and(|p| p.starts_with("django/"))
}

/// `os.path` for `typeshed/os/path.pyi`.
pub fn std_name(path: &str) -> Option<String> {
    let p = path.strip_prefix(TYPESHED)?;
    Some(p.strip_suffix("/__init__.pyi").or(p.strip_suffix(".pyi"))?.replace('/', "."))
}

/// Reads the packages of a Python project's virtual environment.
pub struct Python {
    site: Vec<PathBuf>,
}

/// Beyond this much text a dependency costs more than it tells.
const MAX_MODULES: usize = 2500;

impl Python {
    pub fn new(root: &Path) -> Self {
        let own = [".venv", "venv", "env", ".env"].iter().map(|d| root.join(d));
        let active = ["VIRTUAL_ENV", "CONDA_PREFIX"].iter().filter_map(std::env::var_os).map(PathBuf::from);
        let packages = |env: PathBuf| {
            let windows = env.join("Lib/site-packages");
            if windows.is_dir() {
                return Some(windows);
            }
            let mut found: Vec<PathBuf> =
                std::fs::read_dir(env.join("lib")).ok()?.flatten().map(|e| e.path().join("site-packages")).filter(|p| p.is_dir()).collect();
            found.sort_unstable();
            found.pop()
        };
        Python { site: own.chain(active).find_map(packages).into_iter().collect() }
    }

    /// What is installed, by the name it is imported with.
    pub fn installed(&self) -> FxHashSet<String> {
        let all = self.site.iter().filter_map(|s| std::fs::read_dir(s).ok()).flatten().flatten();
        all.filter_map(|e| {
            let n = e.file_name().into_string().ok()?;
            Some(n.strip_suffix(".py").unwrap_or(&n).to_string())
        })
        .collect()
    }

    /// The file of module `dotted` in folder `dir`.
    fn at(&self, dir: &str, dotted: &str, installed: &Installed) -> Option<PathBuf> {
        let base = match (dir, dotted) {
            (d, "") => d.to_string(),
            (d, m) => format!("{d}/{}", m.replace('.', "/")),
        };
        if let Some(p) = base.strip_prefix(TYPESHED) {
            let files = [format!("{p}/__init__.pyi"), format!("{p}.pyi")];
            return files.into_iter().find(|f| STUBS.contains_key(f.as_str())).map(|f| PathBuf::from(format!("{TYPESHED}{f}")));
        }
        let (up, last) = base.rsplit_once('/')?;
        let beside = installed.names(Path::new(up));
        if beside.contains(last) {
            let inside = installed.names(Path::new(&base));
            if let Some(f) = ["__init__.pyi", "__init__.py"].iter().find(|f| inside.contains(**f)) {
                return Some(PathBuf::from(format!("{base}/{f}")));
            }
        }
        [".pyi", ".py"].iter().map(|e| format!("{last}{e}")).find(|f| beside.contains(f)).map(|f| PathBuf::from(format!("{up}/{f}")))
    }

    /// The file module `spec` is read from, for a file at `from` or one of the project.
    fn find(&self, from: Option<&str>, spec: &str, installed: &Installed) -> Option<PathBuf> {
        let level = spec.bytes().take_while(|b| *b == b'.').count();
        if level > 0 {
            let mut dir = from?;
            for _ in 0..level {
                dir = dir.rsplit_once('/')?.0;
            }
            return self.at(dir, &spec[level..], installed);
        }
        if let Some(p) = self.at(TYPESHED.trim_end_matches('/'), spec, installed) {
            return Some(p);
        }
        let (top, rest) = spec.split_once('.').map_or((spec, ""), |(t, r)| (t, r));
        self.site.iter().find_map(|s| {
            let s = slashed(s);
            self.at(&format!("{s}/{top}-stubs"), rest, installed).or_else(|| self.at(&s, spec, installed))
        })
    }

    /// Adds the modules the project's types can lead to.
    pub fn add(&self, files: &mut Vec<File>, installed: &Installed) {
        let own = files.len();
        let mut at: FxHashMap<PathBuf, Option<u32>> = FxHashMap::default();
        let mut from = 0;
        while from < files.len() && files.len() - own < MAX_MODULES {
            let asks: Vec<(u32, Str, PathBuf)> = (from..files.len())
                .into_par_iter()
                .filter(|i| files[*i].facts.py)
                .flat_map_iter(|i| {
                    let f = &files[i];
                    let open = f.facts.specs.iter().filter(|s| i >= own || f.dests.get(*s) == Some(&Dest::External));
                    let here = (i >= own).then_some(f.path.as_str());
                    open.filter_map(|s| self.find(here, s, installed).map(|p| (i as u32, s.clone(), p))).collect::<Vec<_>>()
                })
                .collect();
            let mut new: Vec<PathBuf> = vec![];
            for (_, _, p) in &asks {
                if !at.contains_key(p) {
                    at.insert(p.clone(), None);
                    new.push(p.clone());
                }
            }
            let read: Vec<Option<Arc<FileFacts>>> = new.par_iter().map(|p| installed.facts(p)).collect();
            from = files.len();
            for (p, facts) in new.into_iter().zip(read) {
                let Some(facts) = facts else { continue };
                at.insert(p.clone(), Some(files.len() as u32));
                files.push(File {
                    path: slashed(&p).into_owned(),
                    facts,
                    dests: FxHashMap::default(),
                    jsx: None,
                    lost: vec![],
                    nowhere: vec![],
                    auto: None,
                });
            }
            for (f, spec, p) in asks {
                if let Some(Some(d)) = at.get(&p) {
                    files[f as usize].dests.insert(spec, Dest::File(*d));
                }
            }
        }
        for f in files[own..].iter_mut().filter(|f| f.facts.py) {
            for s in &f.facts.specs {
                f.dests.entry(s.clone()).or_insert(Dest::External);
            }
        }
    }
}

fn escaped(m: &str) -> String {
    m.chars().flat_map(|c| if c.is_ascii_uppercase() { vec!['!', c.to_ascii_lowercase()] } else { vec![c] }).collect()
}

/// A setting of the `go` command: from the environment, else from its own file.
fn setting(name: &str) -> Option<String> {
    if let Some(v) = std::env::var(name).ok().filter(|v| !v.is_empty()) {
        return Some(v);
    }
    let home = PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?);
    let base = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else {
        std::env::var_os("XDG_CONFIG_HOME").map_or(home.join(".config"), PathBuf::from)
    };
    let text = std::fs::read_to_string(base.join("go/env")).ok()?;
    text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('=').map(|v| v.trim().to_string())).filter(|v| !v.is_empty())
}

fn module_cache() -> Option<PathBuf> {
    if let Some(c) = setting("GOMODCACHE") {
        return Some(c.into());
    }
    let path = setting("GOPATH").and_then(|p| std::env::split_paths(&p).next()).or_else(|| {
        let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
        Some(PathBuf::from(home).join("go"))
    })?;
    Some(path.join("pkg/mod"))
}

/// The standard library's source: the installed one, or a newer one that the `go`
/// command has downloaded because the project asks for it.
fn goroot(wanted: &str, cache: Option<&Path>) -> Option<PathBuf> {
    let exe = if cfg!(windows) { "go.exe" } else { "go" };
    let on_path = || {
        let p = std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(exe)).find(|p| p.is_file())?;
        Some(canonical(&p).ok()?.parent()?.parent()?.to_path_buf())
    };
    let usual = ["/usr/local/go", "/opt/homebrew/opt/go/libexec", "/usr/lib/go", "C:\\Program Files\\Go"].map(PathBuf::from);
    let mut roots = setting("GOROOT").map(PathBuf::from).into_iter().chain(on_path()).chain(usual);
    let root = roots.find(|r| r.join("src/fmt").is_dir());
    if let Some(r) = &root {
        let v = std::fs::read_to_string(r.join("VERSION")).unwrap_or_default();
        if version(v.split_whitespace().next().unwrap_or("")) >= version(wanted) {
            return Some(r.join("src"));
        }
    }
    let os = match std::env::consts::OS {
        "macos" => "darwin",
        o => o,
    };
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        a => a,
    };
    let named = |v: &str| Some(cache?.join(format!("golang.org/toolchain@v0.0.1-go{v}.{os}-{arch}/src"))).filter(|p| p.is_dir());
    named(wanted).or_else(|| named(&format!("{wanted}.0")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_compare() {
        assert!(version("v1.10.0") > version("v1.9.3"));
        assert!(version("v1.2.0") > version("v1.2.0-rc.1"));
        assert!(version("v0.0.0-20240102000000-abc") > version("v0.0.0-20230102000000-def"));
        assert!(version("go1.25.7") >= version("1.25"));
        assert!(version("1.26rc1") < version("1.26.0"));
    }

    #[test]
    fn go_mod_is_read() {
        let d =
            directives("module a.b/c\ngo 1.22\nrequire x.y/z v1.0.0 // indirect\nrequire (\n\tq.r/S v2.0.0\n)\nreplace q.r/S => ../s\n");
        assert_eq!(d[2], ["require", "x.y/z", "v1.0.0"]);
        assert_eq!(d[3], ["require", "q.r/S", "v2.0.0"]);
        assert_eq!(d[4], ["replace", "q.r/S", "=>", "../s"]);
        assert_eq!(escaped("github.com/BurntSushi/toml"), "github.com/!burnt!sushi/toml");
    }
}
