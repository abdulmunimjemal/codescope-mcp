//! Which file a Python import means, from the files of one snapshot.

use crate::link::{Dest, File};
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::Path;
use std::sync::LazyLock;

static STDLIB: LazyLock<FxHashSet<&str>> = LazyLock::new(|| include_str!("py_stdlib.txt").lines().collect());

pub struct Modules<'f> {
    root: std::path::PathBuf,
    files: FxHashMap<&'f str, u32>,
    /// Folders that packages and scripts are imported from, shallowest first.
    roots: Vec<String>,
    /// First part of every importable name, to tell a missing module from a foreign one.
    tops: FxHashSet<String>,
    /// Folders with no `__init__.py` that their own files import by name: a package
    /// that may be shared with others, such as `src/poetry` with `poetry.core`.
    shared: FxHashSet<String>,
    /// What is installed next to the project.
    installed: FxHashSet<String>,
    /// Every module some file imports by its full name.
    asked: FxHashSet<&'f str>,
    /// What each file imports.
    specs: FxHashMap<&'f str, &'f [crate::facts::Str]>,
}

fn parent(p: &str) -> &str {
    p.rsplit_once('/').map_or("", |(d, _)| d)
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") }
}

impl<'f> Modules<'f> {
    pub fn new(root: &Path, all: &'f [File]) -> Self {
        let files: FxHashMap<&str, u32> =
            all.iter().enumerate().filter(|(_, f)| f.facts.py).map(|(i, f)| (f.path.as_str(), i as u32)).collect();
        let specs = all.iter().filter(|f| f.facts.py).map(|f| (f.path.as_str(), &f.facts.specs[..])).collect();
        let asked = all.iter().filter(|f| f.facts.py).flat_map(|f| f.facts.specs.iter().map(|s| &**s)).collect();
        let mut m = Modules {
            root: root.to_path_buf(),
            files,
            roots: vec![String::new()],
            tops: FxHashSet::default(),
            shared: FxHashSet::default(),
            asked,
            installed: crate::outside::Python::new(root).installed(),
            specs,
        };
        m.shared = m.find_shared();
        let mut dirs: FxHashSet<&str> = FxHashSet::default();
        for p in m.files.keys() {
            let mut d = parent(p);
            while dirs.insert(d) && !d.is_empty() {
                d = parent(d);
            }
        }
        let mut roots: Vec<String> = dirs
            .iter()
            .filter(|d| !m.is_package(d))
            .filter(|d| {
                let has_package = m.files.keys().any(|p| parent(parent(p)) == **d && p.ends_with("/__init__.py"));
                let project = |d: &str| ["pyproject.toml", "setup.py", "setup.cfg"].iter().any(|f| root.join(d).join(f).exists());
                // `src/` of a project may hold a part of a package that others share:
                // `client/src/acme/client/` and `otel/src/acme/otel/`.
                has_package || project(d) || d.rsplit('/').next() == Some("src") && project(parent(d))
            })
            .map(|d| d.to_string())
            .collect();
        roots.sort_by_key(|r| (r.matches('/').count(), r.clone()));
        m.roots.extend(roots);
        m.roots.dedup();
        for r in &m.roots {
            for p in m.files.keys() {
                let rest = if r.is_empty() { Some(*p) } else { p.strip_prefix(r.as_str()).and_then(|x| x.strip_prefix('/')) };
                // A plain folder is no package: `examples/redis/` does not make `redis` ours.
                if let Some(top) = rest.and_then(|x| x.split('/').next())
                    && (top.ends_with(".py") || m.is_package(&join(r, top)))
                {
                    m.tops.insert(top.trim_end_matches(".py").to_string());
                }
            }
        }
        m
    }

    fn find_shared(&self) -> FxHashSet<String> {
        let mut seen: FxHashSet<(&str, &str)> = FxHashSet::default();
        let mut out = FxHashSet::default();
        for (p, specs) in &self.specs {
            // The folder the outermost package in here lies in.
            let mut d = parent(p);
            while self.is_package(d) {
                d = parent(d);
            }
            let name = d.rsplit('/').next().unwrap_or("");
            if name.is_empty() || out.contains(d) {
                continue;
            }
            for s in specs.iter() {
                if s.strip_prefix(name).is_some_and(|r| r.starts_with('.')) && seen.insert((d, s)) && self.at(parent(d), s).is_some() {
                    out.insert(d.to_string());
                    break;
                }
            }
        }
        out
    }

    fn is_package(&self, dir: &str) -> bool {
        !dir.is_empty() && (self.shared.contains(dir) || self.files.contains_key(format!("{dir}/__init__.py").as_str()))
    }

    /// `poetry.core` where `poetry` is a folder shared with others, and has no `core` here.
    fn is_elsewhere(&self, dotted: &str) -> bool {
        let mut parts = dotted.split('.');
        let (Some(top), Some(next)) = (parts.next(), parts.next()) else { return false };
        self.shared.iter().any(|d| {
            let there = format!("{}/", join(d, next));
            d.rsplit('/').next() == Some(top) && self.at(d, next).is_none() && !self.files.keys().any(|p| p.starts_with(&there))
        })
    }

    fn at(&self, dir: &str, dotted: &str) -> Option<u32> {
        let base = if dotted.is_empty() { dir.to_string() } else { join(dir, &dotted.replace('.', "/")) };
        let package = join(&base, "__init__.py");
        self.files.get(package.as_str()).or_else(|| self.files.get(format!("{base}.py").as_str())).copied()
    }

    /// A module made of `fast.pyx` or `fast.c`, or of which only the stub `fast.pyi` is here.
    fn is_built(&self, dir: &str, dotted: &str) -> bool {
        let base = self.root.join(join(dir, &dotted.replace('.', "/")));
        let Some(last) = base.file_name().and_then(|n| n.to_str()).filter(|_| !dotted.is_empty()) else { return false };
        ["pyx", "pyi", "pxd", "c", "cpp", "so", "pyd"].iter().any(|e| base.with_file_name(format!("{last}.{e}")).is_file())
            || base.join("__init__.pyi").is_file()
    }

    /// Does this file import its own package by name or by dots, or do others import it
    /// from there? Then it is not run from its own folder, and `import redis` in `app/redis.py` means the other one.
    fn is_library(&self, from: &str, above: &str) -> bool {
        let top = from[above.len()..].trim_start_matches('/').split('/').next().unwrap_or("");
        let own = |s: &str| s.starts_with('.') || s.strip_prefix(top).is_some_and(|r| r.is_empty() || r.starts_with('.'));
        let me = from[above.len()..].trim_start_matches('/').trim_end_matches(".py").trim_end_matches("/__init__").replace('/', ".");
        self.specs.get(from).is_some_and(|v| v.iter().any(|s| own(s))) || me.contains('.') && self.asked.contains(me.as_str())
    }

    pub fn resolve(&self, from: &str, spec: &str) -> Dest {
        let level = spec.bytes().take_while(|b| *b == b'.').count();
        let dotted = &spec[level..];
        if level > 0 {
            let mut dir = parent(from);
            for _ in 1..level {
                dir = parent(dir);
            }
            let none = || if self.is_built(dir, dotted) { Dest::External } else { Dest::Missing };
            return self.at(dir, dotted).map_or_else(none, Dest::File);
        }
        let top = dotted.split('.').next().unwrap_or(dotted);
        // The folder a script is run from comes first, then the folder above its package.
        let mut own = parent(from);
        while self.is_package(own) {
            own = parent(own);
        }
        if let Some(f) = self.at(own, dotted) {
            return Dest::File(f);
        }
        if STDLIB.contains(top) {
            return Dest::External;
        }
        let mut d = own;
        while !d.is_empty() {
            d = parent(d);
            if !self.is_package(d)
                && let Some(f) = self.at(d, dotted)
            {
                return Dest::File(f);
            }
        }
        // `import build` is the installed one, not some `fixtures/x/build.py`.
        let theirs = self.installed.contains(top);
        if let Some(f) = self.roots.iter().filter(|r| !theirs || r.is_empty() || *r == "src").find_map(|r| self.at(r, dotted)) {
            return Dest::File(f);
        }
        // A module beside the file, when a script or test runs with its folder on the path.
        let mut d = parent(from);
        while self.is_package(d) && !self.is_library(from, own) {
            // Never a package this file is in: that is `import redis` in `app/redis/x.py`.
            if let Some(f) = self.at(d, dotted)
                && self.files.get(from) != Some(&f)
                && !from.starts_with(&format!("{}/", join(d, top)))
            {
                return Dest::File(f);
            }
            d = parent(d);
        }
        let above = std::iter::successors(Some(own), |d| (!d.is_empty()).then(|| parent(d)));
        let built = || above.chain(self.roots.iter().map(String::as_str)).any(|d| self.is_built(d, dotted));
        if self.tops.contains(top) && !theirs && !self.is_elsewhere(dotted) && !built() { Dest::Missing } else { Dest::External }
    }

    /// `(package, submodule name, submodule)` for `package.submodule`.
    pub fn submodules(files: &[File]) -> FxHashMap<(u32, crate::facts::Name), u32> {
        let ix: FxHashMap<&str, u32> =
            files.iter().enumerate().filter(|(_, f)| f.facts.py).map(|(i, f)| (f.path.as_str(), i as u32)).collect();
        // What is told of an installed package in a few words is still a part of it.
        let sketched = ix.iter().filter(|(p, _)| crate::outside::is_sketch(p)).filter_map(|(p, i)| {
            let me = p.strip_prefix(crate::outside::TYPESHED)?.trim_end_matches('i').strip_suffix(".py")?;
            let (up, name) = me.strip_suffix("/__init__").unwrap_or(me).rsplit_once('/')?;
            let real =
                ix.iter().find(|(p, _)| p.strip_suffix("/__init__.py").is_some_and(|p| p.ends_with(&format!("site-packages/{up}"))))?;
            Some(((*real.1, crate::facts::name(name)), *i))
        });
        ix.iter()
            .filter_map(|(p, i)| {
                let me = p.trim_end_matches('i').strip_suffix(".py")?;
                let me = me.strip_suffix("/__init__").unwrap_or(me);
                let up = ["__init__.py", "__init__.pyi"].iter().find_map(|n| ix.get(join(parent(me), n).as_str()).copied())?;
                (up != *i).then(|| ((up, crate::facts::name(me.rsplit('/').next().unwrap_or(me))), *i))
            })
            .chain(sketched)
            .collect()
    }
}
