//! From a directory to a linked project, in one pass.

use crate::extract::extract;
use crate::facts::*;
use crate::link::{Dest, File, Links, link};
use oxc_resolver::{ResolveOptions, Resolver, TsconfigDiscovery};
use rayon::prelude::*;
use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const EXTS: &[&str] = &["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];
/// Bigger files are bundles or generated data, and are reported as skipped.
const MAX_BYTES: u64 = 2_000_000;

pub struct Project {
    pub root: PathBuf,
    pub files: Vec<File>,
    pub links: Links,
    pub skipped: Vec<String>,
    pub times: Times,
}

#[derive(Default, Debug, Clone, Copy)]
pub struct Times {
    pub walk: Duration,
    pub parse: Duration,
    pub resolve: Duration,
    pub link: Duration,
}

fn is_noise(name: &str) -> bool {
    matches!(name, "node_modules" | "dist" | "build" | "coverage" | ".git" | ".next" | "out" | "vendor" | ".codescope")
}

fn walk(root: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let (tx, rx) = std::sync::mpsc::channel();
    ignore::WalkBuilder::new(root)
        .hidden(true)
        .require_git(false)
        .filter_entry(|e| !(e.file_type().is_some_and(|t| t.is_dir()) && e.depth() > 0 && is_noise(&e.file_name().to_string_lossy())))
        .build_parallel()
        .run(|| {
            let tx = tx.clone();
            Box::new(move |e| {
                if let Ok(e) = e
                    && e.file_type().is_some_and(|t| t.is_file())
                    && e.path().extension().and_then(|x| x.to_str()).is_some_and(|x| EXTS.contains(&x))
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
    files.sort_unstable();
    skipped.sort_unstable();
    (files, skipped)
}

fn rel(root: &Path, p: &Path) -> String {
    p.strip_prefix(root).unwrap_or(p).to_string_lossy().replace('\\', "/")
}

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
        condition_names: ["source", "types", "import", "module", "node", "default", "require"].map(ext).to_vec(),
        main_fields: ["source", "types", "module", "main"].map(ext).to_vec(),
        ..Default::default()
    })
}

pub fn load(root: &Path) -> Project {
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let mut times = Times::default();
    let t = Instant::now();
    let (paths, mut skipped) = walk(&root);
    times.walk = t.elapsed();

    let t = Instant::now();
    let parsed: Vec<Result<File, String>> = paths
        .par_iter()
        .map(|p| {
            let path = rel(&root, p);
            match std::fs::read(p) {
                Ok(b) => {
                    let text = String::from_utf8_lossy(&b);
                    let facts = extract(&path, &text);
                    Ok(File { path, facts, dests: FxHashMap::default() })
                }
                Err(_) => Err(path),
            }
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

    let t = Instant::now();
    let index: FxHashMap<PathBuf, u32> =
        files.iter().enumerate().map(|(i, f)| (root.join(&f.path), i as u32)).collect();
    let packages = workspace_packages(&root, &files);
    let res = resolver();
    let dests: Vec<FxHashMap<Str, Dest>> = files
        .par_iter()
        .map(|f| {
            let abs = root.join(&f.path);
            f.facts.specs.iter().map(|s| (s.clone(), resolve_one(&res, &root, &abs, s, &index, &packages))).collect()
        })
        .collect();
    for (f, d) in files.iter_mut().zip(dests) {
        f.dests = d;
    }
    times.resolve = t.elapsed();

    let t = Instant::now();
    let links = link(&files);
    times.link = t.elapsed();
    Project { root, files, links, skipped, times }
}

/// Workspace packages by name, so `@scope/pkg` works before `npm install` ran.
fn workspace_packages(root: &Path, files: &[File]) -> FxHashMap<String, PathBuf> {
    let mut dirs: Vec<PathBuf> = files
        .iter()
        .flat_map(|f| Path::new(&f.path).ancestors().skip(1).map(|a| root.join(a)).collect::<Vec<_>>())
        .collect();
    dirs.sort_unstable();
    dirs.dedup();
    dirs.par_iter()
        .filter_map(|d| {
            let b = std::fs::read(d.join("package.json")).ok()?;
            let v: serde_json::Value = serde_json::from_slice(&b).ok()?;
            Some((v.get("name")?.as_str()?.to_string(), d.clone()))
        })
        .collect()
}

fn probe(base: &Path, index: &FxHashMap<PathBuf, u32>) -> Option<u32> {
    if let Some(&i) = index.get(base) {
        return Some(i);
    }
    let s = base.to_string_lossy();
    for e in EXTS {
        if let Some(&i) = index.get(Path::new(&format!("{s}.{e}"))) {
            return Some(i);
        }
    }
    EXTS.iter().find_map(|e| index.get(&base.join(format!("index.{e}"))).copied())
}

fn resolve_one(
    res: &Resolver,
    root: &Path,
    from: &Path,
    spec: &str,
    index: &FxHashMap<PathBuf, u32>,
    packages: &FxHashMap<String, PathBuf>,
) -> Dest {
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
    if let Some((name, dir)) = packages.iter().find(|(n, _)| {
        spec.strip_prefix(n.as_str()).is_some_and(|r| r.is_empty() || r.starts_with('/'))
    }) {
        let sub = spec[name.len()..].trim_start_matches('/');
        for base in [dir.join("src").join(sub), dir.join(sub)] {
            if let Some(i) = probe(&base, index) {
                return Dest::File(i);
            }
        }
        return Dest::Missing;
    }
    if spec.starts_with('.') || spec.starts_with('/') || spec.starts_with('#') { Dest::Missing } else { Dest::External }
}
