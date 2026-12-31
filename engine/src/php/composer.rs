//! Where classes come from, as `composer.json` says, and the installed packages the project
//! uses. They are read as text; nothing in them is run.

use super::*;
use crate::disk::{Disk, slashed};
use crate::link::{Dest, File};
use oxc_resolver::FileSystem;
use rayon::prelude::*;
use serde_json::Value;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

/// Installed files do not change while a process runs, so each is read once.
#[derive(Default)]
pub struct Kept {
    files: Mutex<FxHashMap<PathBuf, Option<Arc<FileFacts>>>>,
    stems: Mutex<FxHashMap<PathBuf, Arc<Stems>>>,
    /// Name of a function -> the files in a `vendor` folder that declare one.
    makers: Mutex<FxHashMap<PathBuf, Arc<Stems>>>,
    /// Name of a class -> the files in a folder that have one.
    holders: Mutex<FxHashMap<PathBuf, Arc<Stems>>>,
}

/// Name of a file without its end -> the files.
type Stems = FxHashMap<String, Vec<PathBuf>>;

/// More of a library than this is not looked at.
const MOST: usize = 6000;

#[derive(Default)]
struct Autoload {
    /// `app\` in small letters, how long that is as written, and the folder.
    psr4: Vec<(String, PathBuf)>,
    psr0: Vec<(String, PathBuf)>,
    classmap: Vec<PathBuf>,
    files: Vec<PathBuf>,
    /// `phpstan\`: of packages that have a way of their own to find classes, as those that
    /// are one big archive.
    odd: Vec<String>,
    /// Package -> its namespaces.
    by: FxHashMap<String, Vec<String>>,
}

/// `a/./b/../c` -> `a/c`
fn plain(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => _ = out.pop(),
            c => out.push(c),
        }
    }
    out
}

fn texts(v: &Value) -> Vec<&str> {
    match v {
        Value::String(s) => vec![s],
        Value::Array(a) => a.iter().filter_map(|v| v.as_str()).collect(),
        _ => vec![],
    }
}

impl Autoload {
    fn add(&mut self, dir: &Path, v: Option<&Value>) {
        let Some(v) = v else { return };
        let at = |p: &str| plain(&dir.join(p));
        for (k, to) in [("psr-4", &mut self.psr4), ("psr-0", &mut self.psr0)] {
            for (space, dirs) in v.get(k).and_then(|v| v.as_object()).into_iter().flatten() {
                to.extend(texts(dirs).into_iter().map(|d| (space.trim_start_matches('\\').to_ascii_lowercase(), at(d))));
            }
        }
        self.classmap.extend(v.get("classmap").map(texts).unwrap_or_default().into_iter().map(at));
        self.files.extend(v.get("files").map(texts).unwrap_or_default().into_iter().map(at));
    }

    /// Where the file of this class may be, by the longest namespace first.
    fn places(&self, whole: &str) -> Vec<PathBuf> {
        let low = whole.to_ascii_lowercase();
        let mut fits: Vec<&(String, PathBuf)> = self.psr4.iter().filter(|p| low.starts_with(&p.0)).collect();
        fits.sort_by_key(|p| std::cmp::Reverse(p.0.len()));
        let mut out: Vec<PathBuf> = fits.iter().map(|p| p.1.join(format!("{}.php", whole[p.0.len()..].replace('\\', "/")))).collect();
        for (_, dir) in self.psr0.iter().filter(|p| low.starts_with(&p.0)) {
            let (space, n) = whole.rsplit_once('\\').map_or(("", whole), |(s, n)| (s, n));
            let n = n.replace('_', "/");
            out.push(if space.is_empty() {
                dir.join(format!("{n}.php"))
            } else {
                dir.join(space.replace('\\', "/")).join(format!("{n}.php"))
            });
        }
        out
    }
}

fn json(disk: &Disk, p: &Path) -> Option<Value> {
    serde_json::from_str(disk.text(p).ok()?.trim_start_matches('\u{feff}')).ok()
}

fn keys<'v>(v: &'v Value, k: &str) -> impl Iterator<Item = String> + 'v {
    v.get(k).and_then(|v| v.as_object()).into_iter().flat_map(|o| o.keys()).map(|k| k.to_ascii_lowercase())
}

fn stems(dir: &Path, kept: &Kept) -> Arc<Stems> {
    if let Some(s) = kept.stems.lock().expect("stems").get(dir) {
        return s.clone();
    }
    let mut out = Stems::default();
    let mut left = vec![dir.to_path_buf()];
    let mut seen = 0;
    while let Some(d) = left.pop() {
        if d.is_file() {
            out.entry(d.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase()).or_default().push(d);
            continue;
        }
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            seen += 1;
            let (p, t) = (e.path(), e.file_type());
            if seen < 100_000 && t.is_ok_and(|t| t.is_dir()) {
                left.push(p);
            } else if p.extension().is_some_and(|x| x == "php" || x == "inc") {
                left.push(p);
            }
        }
    }
    let out = Arc::new(out);
    kept.stems.lock().expect("stems").insert(dir.to_path_buf(), out.clone());
    out
}

/// What the files use of installed packages, and at the end one entry that says how
/// classes are found.
pub fn add(root: &Path, files: &[File], disk: &Disk, kept: &Kept) -> Vec<(String, Arc<FileFacts>)> {
    let mut dirs: Vec<PathBuf> = files
        .iter()
        .filter(|f| f.facts.php.is_some())
        .flat_map(|f| Path::new(&f.path).ancestors().skip(1).map(|a| root.join(a)).collect::<Vec<_>>())
        .collect();
    dirs.sort_unstable();
    dirs.dedup();
    let (mut ours, mut theirs) = (Autoload::default(), Autoload::default());
    let (mut asked, mut there): (Vec<(String, Vec<String>)>, FxHashSet<String>) = Default::default();
    let (mut any, mut modern, mut vendors, mut many) = (false, false, vec![], vec![]);
    for d in &dirs {
        let Some(v) = json(disk, &d.join("composer.json")) else { continue };
        any = true;
        ours.add(d, v.get("autoload"));
        ours.add(d, v.get("autoload-dev"));
        // `>=8.2`, `^8.3 || ^8.4`, but not `^8.1 || ^8.2`
        let php = v.get("require").and_then(|r| r.get("php")).and_then(|p| p.as_str()).unwrap_or("");
        modern |= !php.is_empty()
            && php.split('|').map(str::trim).filter(|p| !p.is_empty()).all(|p| {
                let mut n = p
                    .trim_start_matches(|c: char| !c.is_ascii_digit())
                    .split(|c: char| !c.is_ascii_digit())
                    .map(|n| n.parse::<u32>().unwrap_or(0));
                (n.next(), n.next().unwrap_or(0)) >= (Some(8), 2) && !p.starts_with('<')
            });
        for (k, what) in ["require", "require-dev"].iter().filter_map(|k| v.get(k)?.as_object()).flatten() {
            if what.as_str().is_some_and(|w| w.contains('|')) {
                many.push(k.to_ascii_lowercase());
            }
        }
        asked.push((slashed(d.strip_prefix(root).unwrap_or(d)).into_owned(), keys(&v, "require").chain(keys(&v, "require-dev")).collect()));
        there.extend(v.get("name").and_then(|n| n.as_str()).map(|n| n.to_ascii_lowercase()));
        there.extend(keys(&v, "replace").chain(keys(&v, "provide")));
        let vendor = v.get("config").and_then(|c| c.get("vendor-dir")).and_then(|d| d.as_str()).unwrap_or("vendor");
        let vendor = plain(&d.join(vendor));
        installed(&vendor, &mut theirs, &mut there);
        vendors.push(vendor);
    }
    // `php`, `ext-json`: not packages.
    let whole = |all: &[String]| all.iter().all(|a| !a.contains('/') || there.contains(a));
    let homes: Vec<String> = asked.iter().map(|a| a.0.clone()).collect();
    let short: Vec<String> = asked.iter().filter(|a| !whole(&a.1)).map(|a| a.0.clone()).collect();
    let own: FxHashSet<PathBuf> = files.iter().map(|f| root.join(&f.path)).collect();
    let mut out: Vec<(String, Arc<FileFacts>)> = library().to_vec();
    let mut known: FxHashSet<u64> = FxHashSet::default();
    let mut real: FxHashSet<u64> = FxHashSet::default();
    let declares = |n: &Php, real: &mut FxHashSet<u64>| {
        real.extend(
            n.classes.iter().map(|c| c.key).chain(n.top.iter().map(|f| n.funs[*f as usize].key)).chain(n.consts.iter().map(|c| c.0)),
        );
    };
    let php = |f: &FileFacts| f.php.is_some();
    for n in files.iter().map(|f| &f.facts).chain(out.iter().map(|f| &f.1)).filter_map(|f| f.php.as_deref()) {
        declares(n, &mut real);
    }
    if any {
        let maps: Vec<Arc<Stems>> = theirs.classmap.iter().map(|d| stems(d, kept)).collect();
        let mut seen: FxHashSet<PathBuf> = own;
        let mut wanted: FxHashMap<u64, Str> = FxHashMap::default();
        for f in files.iter().filter(|f| php(&f.facts)) {
            wanted.extend(f.facts.php.iter().flat_map(|n| &n.names).map(|(k, n)| (*k, n.clone())));
        }
        let mut next: Vec<PathBuf> = theirs.files.iter().chain(&ours.files).cloned().collect();
        let mut read = 0;
        let mut gone: Vec<(u64, Str)> = vec![];
        let mut searched = theirs.classmap.is_empty();
        while (!wanted.is_empty() || !next.is_empty()) && read < MOST {
            for (k, n) in wanted.drain() {
                gone.push((k, n.clone()));
                if known.insert(k) && !real.contains(&k) {
                    next.extend(theirs.places(&n));
                    // Made by some tool, and not kept by git.
                    next.extend(ours.places(&n));
                    let last = n.rsplit('\\').next().unwrap_or(&n).to_ascii_lowercase();
                    next.extend(maps.iter().filter_map(|m| m.get(&last)).flatten().cloned());
                }
            }
            next.retain(|p| seen.insert(p.clone()));
            let some: Vec<(PathBuf, Arc<FileFacts>)> =
                next.par_drain(..).filter_map(|p| Some((p.clone(), one(&p, root, disk, kept)?))).collect();
            read += some.len();
            for (p, facts) in some {
                if let Some(n) = facts.php.as_deref() {
                    declares(n, &mut real);
                    wanted.extend(n.names.iter().filter(|(k, _)| !known.contains(k)).map(|(k, n)| (*k, n.clone())));
                }
                out.push((slashed(p.strip_prefix(root).unwrap_or(&p)).into_owned(), facts));
            }
            // Composer reads the files of a class map, and one may have many: `exceptions.php`.
            if !searched && next.is_empty() && wanted.is_empty() {
                searched = true;
                let mut lost: FxHashSet<String> = FxHashSet::default();
                for n in files.iter().filter_map(|f| f.facts.php.as_deref()) {
                    let keys = n.refs.iter().filter_map(|r| match r {
                        R::Class(k, _) => Some(k),
                        R::New(e, _) => {
                            if let E::Class(k) = &n.exs[*e as usize] {
                                Some(k)
                            } else {
                                None
                            }
                        }
                        _ => None,
                    });
                    let names = keys.filter(|k| !real.contains(k)).filter_map(|k| n.names.get(k));
                    lost.extend(names.map(|n| n.rsplit('\\').next().unwrap_or(n).to_ascii_lowercase()));
                }
                if !lost.is_empty() {
                    let all: Vec<Arc<Stems>> = theirs.classmap.iter().map(|d| holders(d, kept)).collect();
                    next.extend(lost.iter().flat_map(|n| all.iter().filter_map(move |m| m.get(n))).flatten().cloned());
                }
            }
        }
        // `require` in a library brings functions that nothing says are there.
        let lost: FxHashSet<String> = files
            .iter()
            .filter_map(|f| f.facts.php.as_deref())
            .flat_map(|n| n.refs.iter().filter_map(move |r| if let R::Fun(a, b, _) = r { Some((n, a, b)) } else { None }))
            .filter(|(_, a, b)| !real.contains(a) && !real.contains(b))
            .filter_map(|(n, _, b)| Some(n.names.get(b)?.rsplit('\\').next()?.to_ascii_lowercase()))
            .collect();
        if (1..200).contains(&lost.len()) {
            let all: Vec<Arc<Stems>> = vendors.iter().map(|v| makers(v, kept)).collect();
            let mut all: Vec<&PathBuf> = lost.iter().flat_map(|n| all.iter().filter_map(move |m| m.get(n))).flatten().collect();
            all.retain(|p| seen.insert((*p).clone()));
            let some = all.into_par_iter().filter_map(|p| Some((p, one(p, root, disk, kept)?)));
            let some: Vec<(String, Arc<FileFacts>)> =
                some.map(|(p, f)| (slashed(p.strip_prefix(root).unwrap_or(p)).into_owned(), f)).collect();
            out.extend(some);
        }
        let has_folder = |n: &str| theirs.places(n).first().and_then(|p| p.parent()).is_some_and(|d| d.is_dir());
        // It may be in a file with that name elsewhere, which something else than Composer reads.
        let elsewhere = |n: &str| {
            let Some((space, last)) = n.rsplit_once('\\') else { return false };
            let text = |p: &PathBuf| std::fs::read(p).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            let all: Vec<Arc<Stems>> = vendors.iter().map(|v| stems(v, kept)).collect();
            let named = all.iter().filter_map(|s| s.get(&last.to_ascii_lowercase())).flatten();
            named.take(50).any(|p| text(p).contains(&format!("namespace {space}")))
        };
        let odd = |n: &str| theirs.odd.iter().any(|o| n.to_ascii_lowercase().starts_with(o.as_str()));
        let unit = Unit {
            ours: ours.psr4.iter().chain(&ours.psr0).map(|p| p.0.clone()).collect(),
            theirs: theirs.psr4.iter().chain(&theirs.psr0).map(|p| p.0.clone()).collect(),
            homes,
            several: many.iter().filter_map(|m| theirs.by.get(m)).flatten().cloned().collect(),
            short: if read < MOST { short } else { vec![String::new()] },
            modern,
            root: root.to_path_buf(),
            gone: gone.into_iter().filter(|(k, n)| !real.contains(k) && has_folder(n) && !odd(n) && !elsewhere(n)).map(|g| g.0).collect(),
        };
        let n = Php { unit: Some(unit), ..Php::default() };
        out.push(("composer.json".into(), Arc::new(FileFacts { php: Some(Box::new(n)), ..FileFacts::default() })));
    }
    out
}

/// The classes in the files of `dir` that have another name than their file, by their text.
fn holders(dir: &Path, kept: &Kept) -> Arc<Stems> {
    if let Some(s) = kept.holders.lock().expect("holders").get(dir) {
        return s.clone();
    }
    let all = stems(dir, kept);
    let all: Vec<(&String, &PathBuf)> = all.iter().flat_map(|(n, l)| l.iter().map(move |p| (n, p))).collect();
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let found = all.into_par_iter().map(|(stem, p)| {
        let t = std::fs::read(p).unwrap_or_default();
        let t = String::from_utf8_lossy(&t);
        let mut names = vec![];
        for w in ["class ", "interface ", "trait ", "enum "] {
            for (i, m) in t.match_indices(w).filter(|(i, _)| !t[..*i].ends_with(word)) {
                let rest = t[i + m.len()..].trim_start();
                let n = rest[..rest.find(|c| !word(c)).unwrap_or(rest.len())].to_ascii_lowercase();
                if !n.is_empty() && n != *stem {
                    names.push(n);
                }
            }
        }
        (p, names)
    });
    let mut out = Stems::default();
    for (p, names) in found.collect::<Vec<_>>() {
        for n in names {
            let l = out.entry(n).or_default();
            // A word such as "is" follows "class" in many comments.
            if l.len() < 20 && l.last() != Some(p) {
                l.push(p.clone());
            }
        }
    }
    let out = Arc::new(out);
    kept.holders.lock().expect("holders").insert(dir.to_path_buf(), out.clone());
    out
}

/// The functions declared in the files of `dir` that are not named like a class.
fn makers(dir: &Path, kept: &Kept) -> Arc<Stems> {
    if let Some(s) = kept.makers.lock().expect("makers").get(dir) {
        return s.clone();
    }
    let maybe = |p: &&PathBuf| {
        let n = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        // Or like its package, as `hamcrest/Hamcrest.php`.
        !n.contains('.')
            && (n.starts_with(|c: char| !c.is_uppercase())
                || p.parent().is_some_and(|d| d.components().any(|c| c.as_os_str().eq_ignore_ascii_case(n))))
    };
    let all = stems(dir, kept);
    let all: Vec<&PathBuf> = all.values().flatten().filter(maybe).collect();
    let found = all.into_par_iter().filter_map(|p| Some((p, declared(&std::fs::read_to_string(p).ok()?))));
    let mut out = Stems::default();
    for (p, names) in found.collect::<Vec<_>>() {
        for n in names {
            out.entry(n).or_default().push(p.clone());
        }
    }
    let out = Arc::new(out);
    kept.makers.lock().expect("makers").insert(dir.to_path_buf(), out.clone());
    out
}

/// The names of all methods in the package that the file is of.
pub fn methods_near(root: &Path, file: &str) -> FxHashSet<Name> {
    let mut parts = file.split('/');
    let mut dir = root.to_path_buf();
    for p in parts.by_ref() {
        dir.push(p);
        if p == "vendor" {
            break;
        }
    }
    dir.extend(parts.take(2));
    let all: Vec<PathBuf> = stems(&dir, &Kept::default()).values().flatten().cloned().collect();
    let names = |p: &PathBuf| {
        let t = std::fs::read(p).unwrap_or_default();
        let t = String::from_utf8_lossy(&t);
        let word = |i: usize| t[i + 9..].trim_start_matches(['&', ' ']).split(|c: char| !c.is_ascii_alphanumeric() && c != '_').next();
        t.match_indices("function ").filter_map(|(i, _)| word(i)).map(|n| name(&n.to_ascii_lowercase())).collect::<Vec<_>>()
    };
    all.par_iter().flat_map_iter(names).collect()
}

/// The names of the functions a text declares, more or less.
pub fn declared(text: &str) -> Vec<String> {
    let mut out: Vec<String> = text
        .match_indices("function ")
        .filter_map(|(i, m)| {
            let rest = text[i + m.len()..].trim_start_matches(['&', ' ']);
            let end = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(rest.len());
            let before = text[..i].trim_end();
            let of_class = ["public", "static", "private", "protected", "abstract", "final"].iter().any(|w| before.ends_with(w));
            (end > 0 && !of_class).then(|| rest[..end].to_ascii_lowercase())
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn one(p: &Path, root: &Path, disk: &Disk, kept: &Kept) -> Option<Arc<FileFacts>> {
    let read = |b: Vec<u8>| {
        let text = String::from_utf8_lossy(&b);
        std::panic::catch_unwind(|| Arc::new(read::read("library.php", &text, true).fit())).ok()
    };
    // Of the project itself: it may be another in another version.
    if !p.components().any(|c| c.as_os_str() == "vendor") && p.starts_with(root) {
        return read(FileSystem::read(disk, p).ok()?);
    }
    if let Some(f) = kept.files.lock().expect("installed").get(p) {
        return f.clone();
    }
    let f = std::fs::read(p).ok().filter(|b| b.len() < 2_000_000).and_then(read);
    kept.files.lock().expect("installed").insert(p.to_path_buf(), f.clone());
    f
}

/// The packages in a `vendor` folder.
fn installed(vendor: &Path, to: &mut Autoload, there: &mut FxHashSet<String>) {
    let mut note = |v: &Value, dir: &Path, to: &mut Autoload| {
        let had = to.psr4.len();
        to.add(dir, v.get("autoload"));
        if let Some(n) = v.get("name").and_then(|n| n.as_str()) {
            to.by.insert(n.to_ascii_lowercase(), to.psr4[had..].iter().map(|p| p.0.clone()).filter(|p| !p.is_empty()).collect());
        }
        let by = |k: &str| v.get("autoload").and_then(|a| a.get(k)).is_some();
        if by("files") && !["psr-4", "psr-0", "classmap"].iter().any(|k| by(k)) {
            let name = v.get("name").and_then(|n| n.as_str()).unwrap_or("");
            to.odd.extend(name.split_once('/').map(|(of, _)| format!("{}\\", of.to_ascii_lowercase())));
        }
        there.extend(v.get("name").and_then(|n| n.as_str()).map(|n| n.to_ascii_lowercase()));
        there.extend(keys(v, "replace").chain(keys(v, "provide")));
    };
    let list = std::fs::read_to_string(vendor.join("composer/installed.json")).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok());
    if let Some(v) = list {
        let all = v.get("packages").unwrap_or(&v).as_array().cloned().unwrap_or_default();
        for v in &all {
            let dir = match (v.get("install-path").and_then(|p| p.as_str()), v.get("name").and_then(|n| n.as_str())) {
                (Some(p), _) => plain(&vendor.join("composer").join(p)),
                // Some have no files at all, such as a list of versions to avoid.
                _ if v.get("install-path").is_some_and(|p| p.is_null()) => vendor.to_path_buf(),
                (None, Some(n)) => vendor.join(n),
                _ => continue,
            };
            if dir.is_dir() {
                note(v, &dir, to);
            }
        }
        return;
    }
    let sub = |d: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()
    };
    for dir in sub(vendor).iter().flat_map(|d| sub(d)) {
        if let Some(v) = json(&Disk::default(), &dir.join("composer.json")) {
            note(&v, &dir, to);
        }
    }
}

/// Where a `require` leads, from the folder of file `from`.
pub fn required(root: &Path, from: &str, spec: &str, index: &FxHashMap<PathBuf, u32>, disk: &Disk) -> (Dest, PathBuf) {
    let at = plain(&root.join(from).parent().unwrap_or(root).join(spec));
    let to = match index.get(&at) {
        Some(i) => Dest::File(*i),
        None if !at.starts_with(root) || at.components().any(|c| c.as_os_str() == "vendor") => Dest::External,
        None if FileSystem::metadata(disk, &at).is_ok() || !at.extension().is_some_and(|x| x == "php") => Dest::External,
        None => Dest::Missing,
    };
    (to, at)
}
