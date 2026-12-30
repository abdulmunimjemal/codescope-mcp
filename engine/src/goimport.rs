//! Which files a Go import path means, from the `go.mod` files of the project.

use crate::link::{Dest, File};
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::Path;

pub struct Modules {
    /// Module path and its folder, longest path first.
    mods: Vec<(String, String)>,
    /// Folder -> a file of the package other code imports from it.
    dirs: FxHashMap<String, u32>,
    /// Folder -> a test file of that same package, for tests of package `x_test`.
    inside: FxHashMap<String, u32>,
}

fn parent(p: &str) -> &str {
    p.rsplit_once('/').map_or("", |(d, _)| d)
}

impl Modules {
    pub fn new(root: &Path, files: &[File]) -> Self {
        let mut dirs: FxHashMap<String, u32> = FxHashMap::default();
        let mut inside: FxHashMap<String, u32> = FxHashMap::default();
        let mut above: FxHashSet<&str> = FxHashSet::default();
        for (i, f) in files.iter().enumerate().filter(|(_, f)| f.facts.go) {
            let mut d = parent(&f.path);
            if f.path.ends_with("_test.go") {
                if !f.facts.package.ends_with("_test") {
                    inside.insert(d.to_string(), i as u32);
                }
            } else {
                // A lone `package main` beside a library is a script that is run by hand.
                let best = dirs.entry(d.to_string()).or_insert(i as u32);
                if &*files[*best as usize].facts.package == "main" && &*f.facts.package != "main" {
                    *best = i as u32;
                }
            }
            while above.insert(d) && !d.is_empty() {
                d = parent(d);
            }
        }
        let mut mods: Vec<(String, String)> = above
            .iter()
            .filter_map(|d| {
                let text = std::fs::read_to_string(root.join(d).join("go.mod")).ok()?;
                let path = text.lines().find_map(|l| l.trim().strip_prefix("module "))?;
                Some((path.split("//").next()?.trim().trim_matches('"').to_string(), d.to_string()))
            })
            .collect();
        mods.sort_by_key(|m| (std::cmp::Reverse(m.0.len()), m.1.clone()));
        Modules { mods, dirs, inside }
    }

    /// Where the `go.mod` files are.
    pub fn folders(&self) -> Vec<String> {
        self.mods.iter().map(|m| m.1.clone()).collect()
    }

    pub fn resolve(&self, from: &str, spec: &str) -> Dest {
        for (path, dir) in &self.mods {
            let Some(rest) = spec.strip_prefix(path.as_str()).filter(|r| r.is_empty() || r.starts_with('/')) else { continue };
            let sub = rest.trim_start_matches('/');
            let at = if dir.is_empty() || sub.is_empty() { format!("{dir}{sub}") } else { format!("{dir}/{sub}") };
            if from.ends_with("_test.go")
                && parent(from) == at
                && let Some(i) = self.inside.get(&at)
            {
                return Dest::File(*i);
            }
            return self.dirs.get(&at).map_or(Dest::Missing, |i| Dest::File(*i));
        }
        Dest::External
    }
}
