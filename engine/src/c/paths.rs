//! Which file an `#include` means. Folders to look in are read from the build files as
//! text; a header that is nowhere there is found by the end of its path if only one fits.

use super::{C, is_c, libc};
use crate::disk::Disk;
use crate::facts::*;
use crate::link::{Dest, File};
use rustc_hash::{FxHashMap, FxHashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

const BUILDS: &[&str] = &[
    "CMakeLists.txt",
    "Makefile",
    "makefile",
    "GNUmakefile",
    "Makefile.am",
    "Makefile.in",
    "meson.build",
    "compile_commands.json",
    "compile_flags.txt",
    "configure.ac",
    "configure.in",
    "premake5.lua",
    "BUILD.bazel",
    "BUILD",
    "SConstruct",
    "xmake.lua",
    "build.zig",
];

/// Does a file of this name say where headers are?
pub fn says(name: &str) -> bool {
    BUILDS.contains(&name) || name.ends_with(".cmake")
}

/// Holds code of others.
pub fn is_vendored(p: &Path) -> bool {
    const DIRS: [&str; 14] = [
        "extlibs",
        "vendor",
        "vendored",
        "third_party",
        "third-party",
        "thirdparty",
        "3rdparty",
        "3rd_party",
        "3rd-party",
        "external",
        "externals",
        "extern",
        "deps",
        "subprojects",
    ];
    p.parent().is_some_and(|d| d.components().any(|c| c.as_os_str().to_str().is_some_and(|c| DIRS.contains(&c))))
}

/// `a/./b/../c` -> `a/c`
fn plain(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir if out.file_name().is_some() => _ = out.pop(),
            c => out.push(c),
        }
    }
    out
}

fn slashed(p: &Path) -> String {
    crate::disk::slashed(p).into_owned()
}

/// Folders and words a build file speaks of.
/// `LIB = ../lib`, `set(LIB lib)`: what `$(LIB)` stands for.
fn values(text: &str) -> FxHashMap<&str, &str> {
    let mut out = FxHashMap::default();
    for l in text.lines() {
        let l = l.trim();
        let (n, v) = match l.split_once('=') {
            Some((n, v)) if !l.starts_with(['#', '-', '$']) => (n.trim_end_matches([':', '?', '+', ' ', '\t']), v),
            _ => match l.strip_prefix("set(").and_then(|r| r.strip_suffix(')')?.split_once(' ')) {
                Some(x) => x,
                None => continue,
            },
        };
        let v = v.trim().trim_matches('"');
        if !v.is_empty() && !v.contains([' ', '\t']) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            out.entry(n).or_insert(v);
        }
    }
    out
}

fn read_build(at: &Path, text: &str, dirs: &mut Vec<(PathBuf, PathBuf)>, words: &mut FxHashSet<Name>, made: &mut FxHashSet<String>) {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    words.extend(text.split(|c| !word(c)).filter(|w| w.len() > 1 && !w.starts_with(|c: char| c.is_ascii_digit())).map(name));
    let part = |c: char| word(c) || c == '-' || c == '.';
    made.extend(text.split(|c| !part(c)).filter(|w| w.ends_with(".h") && w.contains("config")).map(str::to_string));
    let values = values(text);
    let mut add = |d: &str| {
        let mut d = d.to_string();
        for _ in 0..4 {
            let Some((a, rest)) = d.split_once("$(").or_else(|| d.split_once("${")) else { break };
            let Some((n, z)) = rest.split_once([')', '}']) else { break };
            let Some(v) = values.get(n) else { break };
            d = format!("{a}{v}{z}");
        }
        let d = d.as_str();
        let mut d = d.trim_matches(['"', '\'', ',', ')', '(', ']', '[']);
        for v in ["CMAKE_CURRENT_SOURCE_DIR", "PROJECT_SOURCE_DIR", "CMAKE_SOURCE_DIR", "CMAKE_CURRENT_LIST_DIR", "srcdir", "top_srcdir"] {
            for (a, b) in [("${", "}"), ("$(", ")")] {
                d = d.strip_prefix(&format!("{a}{v}{b}")).unwrap_or(d);
            }
        }
        d = d.strip_prefix("$<BUILD_INTERFACE:").unwrap_or(d).trim_end_matches('>');
        for v in ["${CMAKE_CURRENT_SOURCE_DIR}", "${PROJECT_SOURCE_DIR}", "${CMAKE_SOURCE_DIR}"] {
            d = d.strip_prefix(v).unwrap_or(d);
        }
        let d = if d.starts_with('/') && !Path::new(d).is_dir() { d.trim_start_matches('/') } else { d };
        if d.contains(['$', '<', '*']) || d.len() > 200 {
            return;
        }
        let p = (plain(at), plain(&at.join(d)));
        if !dirs.contains(&p) && dirs.len() < 400 {
            dirs.push(p);
        }
    };
    for (i, _) in text.match_indices("-I") {
        let rest = text[i + 2..].trim_start_matches(' ');
        add(rest.split([' ', '\n', '\t', '"', '\\', ';']).next().unwrap_or(""));
    }
    for (i, w) in text.match_indices("include_directories") {
        let rest = &text[i + w.len()..];
        let Some(open) = rest.find('(').filter(|o| rest[..*o].trim().is_empty()) else { continue };
        // The parentheses of `$(..)` inside it do not end it.
        let end = rest[open..].find(")\n").or(rest[open..].find(')')).map_or(rest.len(), |n| open + n);
        rest[open + 1..end].split([' ', '\n', '\t', ',']).filter(|w| !w.is_empty() && w.to_uppercase() != *w).for_each(&mut add);
    }
}

struct Includes<'d> {
    root: PathBuf,
    disk: &'d Disk,
    /// Absolute path -> file.
    at: FxHashMap<PathBuf, u32>,
    /// File name -> those called that.
    named: FxHashMap<String, Vec<u32>>,
    /// The folder of a build file, and one it says to look in.
    dirs: Vec<(PathBuf, PathBuf)>,
    there: FxHashMap<PathBuf, bool>,
}

impl Includes<'_> {
    fn is_there(&mut self, p: &Path) -> bool {
        if let Some(b) = self.there.get(p) {
            return *b;
        }
        let meta = oxc_resolver::FileSystem::metadata(self.disk, p);
        let b = meta.is_ok_and(|m| m.is_file());
        self.there.insert(p.to_path_buf(), b);
        b
    }

    /// The file for `spec` in the file at `from`: read already, or only there.
    /// `Ok(.., true)`: there are others it might be.
    fn find(&mut self, from: &Path, files: &[File], spec: &str) -> Result<(u32, bool), Option<PathBuf>> {
        let (quoted, path) = (spec.starts_with('"'), &spec[1..]);
        let dir = from.parent().unwrap_or(from).to_path_buf();
        if !quoted && libc::is_known(path) {
            // `<regex.h>` with one of our own beside it: either. In `uv/errno.h`, `<errno.h>` is not that file.
            let beside = plain(&dir.join(path));
            return self.at.get(&beside).filter(|_| beside != plain(from)).map(|i| (*i, true)).ok_or(None);
        }
        let mut places: Vec<PathBuf> = vec![];
        if quoted {
            places.push(plain(&dir.join(path)));
        }
        // What the build files around it say comes first, the nearest before others.
        let mut near: Vec<_> = self.dirs.iter().filter(|d| dir.starts_with(&d.0)).collect();
        near.sort_by_key(|d| std::cmp::Reverse(d.0.components().count()));
        places.extend(near.iter().map(|d| plain(&d.1.join(path))));
        let near = near.len();
        places.extend(["include", "src", ""].iter().map(|d| plain(&self.root.join(d).join(path))));
        places.push(plain(&dir.join(path)));
        // The folders above it, and `include` in them.
        for up in dir.ancestors().skip(1).take_while(|a| a.starts_with(&self.root)) {
            places.push(plain(&up.join(path)));
            places.push(plain(&up.join("include").join(path)));
        }
        // A header does not mean itself: `<glib.h>` in our own `glib.h`.
        let me = plain(from);
        places.retain(|p| *p != me);
        let sure = places.len();
        places.extend(self.dirs.iter().map(|d| plain(&d.1.join(path))));
        places.retain(|p| *p != me);
        let file = path.rsplit('/').next().unwrap_or(path);
        let tail = format!("/{}", path.trim_start_matches("./").trim_start_matches("../"));
        let mine = self.at.get(&me).copied();
        let fits = |i: &&u32| format!("/{}", files[**i as usize].path).ends_with(&tail) && Some(**i) != mine;
        if let Some((n, i)) = places.iter().enumerate().find_map(|(n, p)| Some((n, *self.at.get(p)?))) {
            // Found where a build file of something else looks: one of several, maybe.
            let others = || self.named.get(file).into_iter().flatten().filter(fits).count() > 1;
            // Or in one of the folders that the same build file names, and another of them has one too.
            let first = quoted as usize;
            let both = || places[first..first + near].iter().filter_map(|p| self.at.get(p)).any(|j| *j != i);
            return Ok((i, n >= sure && others() || n >= first && n < first + near && both()));
        }
        if !quoted && libc::is_known(path) {
            return Err(None);
        }
        if let Some(p) = places.iter().find(|p| p.starts_with(&self.root) && self.is_there(p)) {
            return Err(Some(p.clone()));
        }
        // By the end of its path.
        let own = slashed(from.strip_prefix(&self.root).unwrap_or(from));
        let shared = |i: &u32| files[*i as usize].path.bytes().zip(own.bytes()).take_while(|(a, b)| a == b).count();
        let all: Vec<u32> = self.named.get(file).into_iter().flatten().filter(fits).copied().collect();
        let best = all.iter().max_by_key(|i| (shared(i), std::cmp::Reverse(**i)));
        if let Some(i) = best {
            return Ok((*i, all.len() > 1 || libc::is_known(path)));
        }
        if libc::is_known(path) {
            return Err(None);
        }
        if let Some(i) = mine.filter(|_| quoted && plain(&dir.join(path)) == me) {
            // It does include itself, once for each kind of letter.
            return Ok((i, false));
        }
        // What the build makes it from, if that is all there is to it.
        places.push(self.root.join("cmake").join(file));
        let from = |end: &str| places.iter().map(|p| PathBuf::from(format!("{}{end}", p.display()))).collect::<Vec<_>>();
        for p in [".in", ".cmake", ".cmake.in", ".cmakein"].iter().flat_map(|e| from(e)) {
            if p.starts_with(&self.root)
                && self.is_there(&p)
                && self.disk.text(&p).is_ok_and(|t| !t.lines().any(|l| l.trim_start().starts_with('@')))
            {
                return Err(Some(p));
            }
        }
        Err(None)
    }
}

type Kept = Mutex<FxHashMap<(PathBuf, u64), Arc<FileFacts>>>;

/// Says of every include which file it means, and reads those that are there and are not
/// the project's own: `ops.def`, headers of others beside it.
pub fn resolve(root: &Path, files: &mut Vec<File>, own: usize, disk: &Disk) {
    if !files[..own].iter().any(|f| f.facts.c.is_some()) {
        return;
    }
    static KEPT: std::sync::LazyLock<Kept> = std::sync::LazyLock::new(Kept::default);
    let mut folders: Vec<PathBuf> = vec![];
    let mut seen: FxHashSet<PathBuf> = FxHashSet::default();
    for f in files[..own].iter().filter(|f| f.facts.c.is_some()) {
        for a in Path::new(&f.path).ancestors().skip(1) {
            if !seen.insert(a.to_path_buf()) {
                break;
            }
            folders.push(a.to_path_buf());
        }
    }
    folders.sort_unstable();
    let (mut dirs, mut words, mut made) = (vec![], FxHashSet::default(), FxHashSet::default());
    for d in &folders {
        let at = plain(&root.join(d));
        for b in BUILDS {
            if let Ok(t) = disk.text(&at.join(b)) {
                read_build(&at, &t, &mut dirs, &mut words, &mut made);
            }
        }
    }
    for d in [root.to_path_buf(), root.join("cmake")] {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().ends_with(".cmake")
                && let Ok(t) = disk.text(&e.path())
            {
                read_build(&d, &t, &mut dirs, &mut words, &mut made);
            }
        }
    }
    let mut inc = Includes {
        root: root.to_path_buf(),
        disk,
        at: FxHashMap::default(),
        named: FxHashMap::default(),
        dirs,
        there: FxHashMap::default(),
    };
    for (i, f) in files[..own].iter().enumerate().filter(|(_, f)| is_c(&f.path)) {
        inc.at.insert(plain(&root.join(&f.path)), i as u32);
        inc.named.entry(f.path.rsplit('/').next().unwrap_or(&f.path).to_string()).or_default().push(i as u32);
    }
    let blank = |path: &str, c: C| {
        let facts = Arc::new(FileFacts { c: Some(Box::new(c)), ..FileFacts::default() });
        File { path: path.into(), facts, dests: FxHashMap::default(), jsx: None, lost: vec![], nowhere: vec![], auto: None }
    };
    let mut config = None;
    let mut i = 0;
    let mut found: FxHashMap<(PathBuf, Str), Dest> = FxHashMap::default();
    let mut unsure: FxHashSet<(PathBuf, Str)> = FxHashSet::default();
    while i < files.len() {
        if files[i].facts.c.is_none() {
            i += 1;
            continue;
        }
        let me = root.join(&files[i].path);
        let dir = me.parent().unwrap_or(&me).to_path_buf();
        let facts = files[i].facts.clone();
        for s in &facts.specs {
            let key = (dir.clone(), s.clone());
            let d = match found.get(&key) {
                Some(d) => *d,
                None => match inc.find(&me, files, s) {
                    Ok((f, several)) => {
                        if several {
                            unsure.insert(key.clone());
                        }
                        Dest::File(f)
                    }
                    Err(Some(p)) => {
                        let text = disk.text(&p).unwrap_or_default();
                        let hash = text.bytes().fold(0xcbf2_9ce4u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
                        let known = KEPT.lock().expect("headers").get(&(p.clone(), hash)).cloned();
                        let facts = known.unwrap_or_else(|| {
                            // Text for something else, such as a table of `X(..)`, reads as macros.
                            let f = Arc::new(super::read(&slashed(&p), if text.len() > 4_000_000 { "" } else { &text }).fit());
                            KEPT.lock().expect("headers").insert((p.clone(), hash), f.clone());
                            f
                        });
                        let n = files.len() as u32;
                        inc.at.insert(p.clone(), n);
                        let path = slashed(p.strip_prefix(root).unwrap_or(&p));
                        files.push(File { path, facts, dests: FxHashMap::default(), jsx: None, lost: vec![], nowhere: vec![], auto: None });
                        Dest::File(n)
                    }
                    Err(None) if s.starts_with('<') || libc::is_known(&s[1..]) => Dest::External,
                    Err(None) if made.contains(s[1..].rsplit('/').next().unwrap_or(s)) => {
                        let n = *config.get_or_insert(files.len() as u32);
                        if n as usize == files.len() {
                            let c = C { config: true, ..C::default() };
                            files.push(blank("(made by the build)", c));
                        }
                        Dest::File(n)
                    }
                    Err(None) => Dest::Missing,
                },
            };
            if unsure.contains(&key) {
                files[i].nowhere.push(s.clone());
            }
            found.insert(key, d);
            files[i].dests.insert(s.clone(), d);
        }
        i += 1;
    }
    // What the build files say, as a file of its own.
    files.push(blank("(build)", C { build: Some(words), ..C::default() }));
}

/// The tests that `CMakeLists.txt` makes of a source file, as patterns of their names.
pub fn ctest(text: &str, file: &str, names: &[String]) -> Option<Vec<String>> {
    // `add_test(NAME x COMMAND y)`, a call by its words.
    let calls = |what: &str| -> Vec<Vec<String>> {
        let mut out = vec![];
        for (i, _) in text.match_indices(what) {
            let rest = &text[i + what.len()..];
            let Some(open) = rest.find('(').filter(|o| rest[..*o].trim().is_empty()) else { continue };
            let end = rest.find(')').unwrap_or(rest.len());
            out.push(rest[open + 1..end.max(open + 1)].split_whitespace().map(|w| w.trim_matches('"').to_string()).collect());
        }
        out
    };
    let target = calls("add_executable").into_iter().find(|w| w.iter().skip(1).any(|w| w == file || w.ends_with(&format!("/{file}"))))?;
    let target = target.first()?;
    if target.contains('$') {
        return None;
    }
    for w in calls("add_test") {
        let (name, rest) = if w.first()? == "NAME" { (w.get(1)?, w.get(2..)?) } else { (w.first()?, w.get(1..)?) };
        let runs = rest.iter().any(|x| x == target || x.ends_with(&format!("/{target}")) || *x == format!("$<TARGET_FILE:{target}>"));
        if runs && !name.contains('$') {
            return Some(vec![name.clone()]);
        }
    }
    let each = ["gtest_discover_tests", "gtest_add_tests", "catch_discover_tests", "doctest_discover_tests"];
    let found = each.iter().any(|c| calls(c).iter().any(|w| w.iter().take(2).any(|x| x == target)));
    // By what they are called in the source.
    let plain = |n: &String| n.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ' ' | '-'));
    (found && !names.is_empty() && names.len() <= 6 && names.iter().all(plain))
        .then(|| names.iter().map(|n| n.replace('.', "\\.")).collect())
}
