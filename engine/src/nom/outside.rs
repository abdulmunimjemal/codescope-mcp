//! What a Java project uses and did not write, read from the JDK and the jars on this
//! machine. Of the many thousand classes there only those that code of the project can
//! get to are read: the ones it names, what those are based on, and what comes out of
//! members by a name that is used somewhere in the project.

use super::class::{Asker, Class, Depth, read};
use super::depends::{Builds, Wanted};
use super::store::{Jar, Jdk, hash};
use super::*;
use crate::disk::Disk;
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// What stays the same from one look at the project to the next.
#[derive(Default)]
pub struct Kept {
    jdk: Mutex<Option<(PathBuf, Option<Arc<Jdk>>)>>,
    jars: Mutex<FxHashMap<PathBuf, Option<Arc<Jar>>>>,
    wanted: Mutex<Option<(Builds, Arc<Wanted>)>>,
    shelf: Mutex<Option<Arc<Shelf>>>,
    loaded: Mutex<Option<Loaded>>,
}

/// The JDK and the jars of one project.
struct Shelf {
    wanted: Arc<Wanted>,
    jdk: Option<Arc<Jdk>>,
    jars: Vec<Option<Arc<Jar>>>,
    /// Class -> jar and entry; of two jars with it, the first.
    index: FxHashMap<u64, (u32, u32)>,
}

/// Where a class is.
#[derive(Clone, Copy)]
enum Place {
    Jdk,
    Jar(u32, u32),
}

impl Shelf {
    fn find(&self, class: &str) -> Option<Place> {
        match self.index.get(&hash(class)) {
            Some(&(j, e)) => Some(Place::Jar(j, e)),
            None => self.jdk.as_ref()?.has(class).then_some(Place::Jdk),
        }
    }

    fn read(&self, class: &str, asked: &Asks) -> Option<(String, Class)> {
        let package = hash(class.rsplit_once('/').map_or("", |c| c.0));
        let near = asked.packages.contains(&package);
        let who = |open, whole| Asker { names: &asked.names, near, open, whole };
        match self.find(class)? {
            Place::Jdk => {
                let (_, version, sure) = self.wanted.jdk.as_ref()?;
                let c = read(class, &self.jdk.as_ref()?.read(class)?, &who(!sure, *sure))?;
                Some((format!("jdk-{version}/{class}"), c))
            }
            Place::Jar(j, e) => {
                let (path, sure) = self.wanted.jars.get(j as usize)?;
                let c = read(class, &self.jars.get(j as usize)?.as_ref()?.read(e)?, &who(!sure, false))?;
                Some((format!("{}/{class}", path.file_name()?.to_string_lossy()), c))
            }
        }
    }
}

/// What a project asks for.
#[derive(Default)]
struct Asks {
    /// Every name it uses for anything.
    names: FxHashSet<Name>,
    /// The packages it has code in.
    packages: FxHashSet<u64>,
    /// The classes its files name, as far as they are there.
    classes: FxHashMap<u64, Str>,
}

/// What was read, for which files. Reading for one version of the project and then for
/// the next, only the files that differ have something to ask, and mostly nothing new.
#[derive(Clone)]
struct Loaded {
    shelf: Arc<Shelf>,
    asks: Arc<Asks>,
    /// The classes the project declares itself.
    own: FxHashSet<u64>,
    /// The facts of the files that asked, by where they are kept.
    seen: FxHashMap<usize, Arc<FileFacts>>,
    /// Members left out because the project uses no such name.
    left: Arc<FxHashSet<Name>>,
    files: Arc<Vec<(String, Arc<FileFacts>)>>,
}

impl Loaded {
    /// Would reading again for this find nothing new?
    fn covers(&self, a: &Asks) -> bool {
        a.packages.is_subset(&self.asks.packages)
            && a.classes.keys().all(|c| self.asks.classes.contains_key(c))
            && a.names.iter().all(|n| self.asks.names.contains(n) || !self.left.contains(n))
    }
}

/// Classes that are part of the language, whether named or not.
const ALWAYS: [&str; 22] = [
    "java/lang/Object",
    "java/lang/String",
    "java/lang/Enum",
    "java/lang/Record",
    "java/lang/Class",
    "java/lang/Iterable",
    "java/lang/AutoCloseable",
    "java/lang/Cloneable",
    "java/lang/Comparable",
    "java/lang/CharSequence",
    "java/lang/Throwable",
    "java/lang/Number",
    "java/lang/Byte",
    "java/lang/Short",
    "java/lang/Integer",
    "java/lang/Long",
    "java/lang/Float",
    "java/lang/Double",
    "java/lang/Boolean",
    "java/lang/Character",
    "java/lang/annotation/Annotation",
    "java/io/Serializable",
];

/// The classes the project's files lead to, and whether the JDK is among what was read.
pub fn java(root: &Path, files: &[(&str, &Arc<FileFacts>)], disk: &Disk, kept: &Kept) -> (Arc<Vec<(String, Arc<FileFacts>)>>, bool) {
    let nom = |f: &FileFacts| f.nom.as_deref().is_some_and(|n| n.lang == Lang::Java);
    let ours: Vec<(&str, &Arc<FileFacts>)> = files.iter().copied().filter(|(_, f)| nom(f)).collect();
    let builds = Builds::read(root, ours.iter().map(|f| f.0), disk);
    let wanted = match &*kept.wanted.lock().expect("builds") {
        Some((b, w)) if *b == builds => Some(w.clone()),
        _ => None,
    };
    let wanted = wanted.unwrap_or_else(|| {
        let w = Arc::new(builds.wanted(&std::env::home_dir().unwrap_or_default()));
        *kept.wanted.lock().expect("builds") = Some((builds, w.clone()));
        w
    });
    crate::project::trace("builds read");
    let own = own(&ours);
    let shelf = shelf(&wanted, &own, kept);
    crate::project::trace("shelf");
    let whole = shelf.jdk.is_some();
    if !whole && shelf.index.is_empty() {
        return (Arc::default(), false);
    }
    let place = |f: &Arc<FileFacts>| Arc::as_ptr(f) as usize;
    // Asking goes on from what was asked before, but not for ever.
    let old = kept.loaded.lock().expect("classes").clone();
    let old = old.filter(|l| Arc::ptr_eq(&l.shelf, &shelf) && own.is_subset(&l.own) && l.seen.len() <= 2 * ours.len() + 100);
    let fresh = ours.iter().filter(|(_, f)| old.as_ref().is_none_or(|l| !l.seen.contains_key(&place(f))));
    let fresh: Vec<(&str, &Arc<FileFacts>)> = fresh.copied().collect();
    if let Some(l) = old.as_ref().filter(|_| fresh.is_empty()) {
        return (l.files.clone(), whole);
    }
    let mut asks = asks(&fresh, &shelf, old.as_ref().map_or(&own, |l| &l.own));
    crate::project::trace("asks");
    let seen = fresh.iter().map(|(_, f)| (place(f), (*f).clone()));
    let l = match old {
        Some(mut l) if l.covers(&asks) => {
            l.seen.extend(seen);
            l
        }
        Some(mut l) => {
            asks.names.extend(&l.asks.names);
            asks.packages.extend(&l.asks.packages);
            asks.classes.extend(l.asks.classes.iter().map(|(h, c)| (*h, c.clone())));
            l.seen.extend(seen);
            load(shelf, asks, l.own, l.seen)
        }
        None => load(shelf, asks, own, seen.collect()),
    };
    crate::project::trace("classes");
    let files = l.files.clone();
    *kept.loaded.lock().expect("classes") = Some(l);
    (files, whole)
}

/// The classes the project declares itself.
fn own(ours: &[(&str, &Arc<FileFacts>)]) -> FxHashSet<u64> {
    let mut out = FxHashSet::default();
    for (path, f) in ours {
        let Some(n) = &f.nom else { continue };
        // In Java the file is named after what others can see of it, which is enough here.
        let name = path.rsplit('/').next().and_then(|f| f.strip_suffix(".java")).unwrap_or("");
        out.insert(hash(&join(&n.spaces[0].path.replace('.', "/"), name)));
    }
    out
}

fn join(package: &str, name: &str) -> String {
    if package.is_empty() { name.into() } else { format!("{package}/{name}") }
}

fn shelf(wanted: &Arc<Wanted>, own: &FxHashSet<u64>, kept: &Kept) -> Arc<Shelf> {
    let jdk = {
        let mut at = kept.jdk.lock().expect("jdk");
        let home = wanted.jdk.as_ref().map_or(PathBuf::new(), |j| j.0.clone());
        match &*at {
            Some((h, j)) if *h == home => j.clone(),
            _ => {
                let j = Jdk::open(&home).map(Arc::new);
                *at = Some((home, j.clone()));
                j
            }
        }
    };
    let jars: Vec<Option<Arc<Jar>>> = wanted
        .jars
        .par_iter()
        .map(|(p, _)| {
            if let Some(j) = kept.jars.lock().expect("jars").get(p) {
                return j.clone();
            }
            let j = Jar::open(p).map(Arc::new);
            kept.jars.lock().expect("jars").insert(p.clone(), j.clone());
            j
        })
        // What was built from this project before says how it was, not how it is.
        .map(|j| j.filter(|j| j.tops.iter().filter(|c| own.contains(c)).count() * 2 <= j.tops.len()))
        .collect();
    let same = |s: &Arc<Shelf>| {
        let mut both = s.jars.iter().zip(&jars);
        s.wanted == *wanted && both.all(|(a, b)| a.as_ref().map(Arc::as_ptr) == b.as_ref().map(Arc::as_ptr))
    };
    if let Some(s) = kept.shelf.lock().expect("shelf").as_ref().filter(|s| same(s)) {
        return s.clone();
    }
    let mut index = FxHashMap::default();
    index.reserve(jars.iter().flatten().map(|j| j.classes.len()).sum());
    for (i, j) in jars.iter().enumerate() {
        for (c, e) in j.iter().flat_map(|j| &j.classes) {
            index.entry(*c).or_insert((i as u32, *e));
        }
    }
    let s = Arc::new(Shelf { wanted: wanted.clone(), jdk, jars, index });
    *kept.shelf.lock().expect("shelf") = Some(s.clone());
    s
}

fn asks(ours: &[(&str, &Arc<FileFacts>)], shelf: &Shelf, own: &FxHashSet<u64>) -> Asks {
    let noms: Vec<&Nom> = ours.iter().filter_map(|(_, f)| f.nom.as_deref()).collect();
    let one = |n: &&Nom| {
        let mut names: FxHashSet<Name> = FxHashSet::default();
        for e in &n.exs {
            if let E::Name(x, _) | E::Member(_, x) | E::Handle(_, x) = e {
                names.insert(*x);
            }
        }
        names.extend(n.tys.iter().flat_map(|t| if let T::Path(p, ..) = t { &p[..] } else { &[] }));
        names.extend(n.funs.iter().map(|f| f.name));
        names.extend(n.words.keys());
        names.extend(n.spaces[0].imports.iter().filter_map(|i| i.name));
        (names, classes(n, shelf, own))
    };
    let each = noms.par_iter().map(one);
    let mut a = each.fold(Asks::default, add).reduce(Asks::default, |mut a, b| {
        a.names.extend(b.names);
        a.classes.extend(b.classes);
        a
    });
    fn add(mut a: Asks, (names, classes): (FxHashSet<Name>, Vec<Str>)) -> Asks {
        a.names.extend(names);
        for c in classes {
            a.classes.entry(hash(&c)).or_insert(c);
        }
        a
    }
    a.packages = noms.iter().map(|n| hash(&n.spaces[0].path.replace('.', "/"))).collect();
    a.classes.extend(ALWAYS.iter().filter(|c| shelf.find(c).is_some()).map(|c| (hash(c), Str::from(*c))));
    a
}

/// The classes outside the project one of its files may mean.
fn classes(n: &Nom, shelf: &Shelf, own: &FxHashSet<u64>) -> Vec<Str> {
    let mut out: Vec<Str> = vec![];
    let there = |c: &str| !own.contains(&hash(c)) && shelf.find(c).is_some();
    // `java.util.Map.Entry`: the longest package that has such a class, and what is inside that.
    let written = |path: &str, out: &mut Vec<Str>| -> bool {
        let ends: Vec<usize> = path.match_indices('.').map(|m| m.0).chain([path.len()]).collect();
        for k in (0..ends.len()).rev() {
            let mut c = path[..ends[k]].replace('.', "/");
            if !there(&c) {
                continue;
            }
            out.push(c.as_str().into());
            for w in ends[k..].windows(2) {
                c = format!("{c}${}", &path[w[0] + 1..w[1]]);
                if !there(&c) {
                    break;
                }
                out.push(c.as_str().into());
            }
            return true;
        }
        false
    };
    let space = &n.spaces[0];
    let mut from: Vec<String> = vec!["java/lang/".into()];
    let here = space.path.replace('.', "/");
    from.push(if here.is_empty() { here } else { here + "/" });
    for i in &space.imports {
        if i.name.is_none() && !i.members {
            let dir = i.path.replace('.', "/");
            // `import java.util.Map.*`
            if written(&i.path, &mut out) {
                from.push(format!("{}$", out.last().expect("just found")));
            } else {
                from.push(dir + "/");
            }
        } else {
            written(&i.path, &mut out);
        }
    }
    for p in &n.full {
        written(p, &mut out);
    }
    let mut c = String::new();
    for (w, text) in &n.words {
        if !text.starts_with(|c: char| c.is_uppercase()) || space.imports.iter().any(|i| i.name == Some(*w) && !i.members) {
            continue;
        }
        for f in &from {
            c.clear();
            c.push_str(f);
            c.push_str(text);
            if there(&c) {
                out.push(c.as_str().into());
            }
        }
    }
    out
}

fn load(shelf: Arc<Shelf>, asks: Asks, own: FxHashSet<u64>, seen: FxHashMap<usize, Arc<FileFacts>>) -> Loaded {
    let mut got: FxHashMap<u64, (Depth, Option<(String, Class)>)> = FxHashMap::default();
    let mut todo: Vec<(u64, Str, Depth)> = asks.classes.iter().map(|(h, c)| (*h, c.clone(), Depth::All)).collect();
    while !todo.is_empty() {
        let read: Vec<_> = todo.into_par_iter().map(|(h, c, d)| (h, d, (!got.contains_key(&h)).then(|| shelf.read(&c, &asks)))).collect();
        let mut next: FxHashMap<u64, (Str, Depth)> = FxHashMap::default();
        let mut turned: Vec<(u64, Depth)> = vec![];
        for (h, d, c) in read {
            let at = got.entry(h).or_insert((Depth::None, None));
            if let Some(c) = c {
                at.1 = c;
            }
            turned.push((h, at.0));
            at.0 = at.0.max(d);
        }
        for (h, was) in turned {
            let (now, Some((_, c))) = &got[&h] else { continue };
            let mut want = |c: &Str, d: Depth| {
                let k = hash(c);
                if d > got.get(&k).map_or(Depth::None, |g| g.0) {
                    let n = next.entry(k).or_insert_with(|| (c.clone(), d));
                    n.1 = n.1.max(d);
                }
            };
            if was == *now {
                continue;
            }
            for m in &c.mentions {
                want(&m.class, if *now == Depth::All { m.kin.max(m.all) } else { m.kin });
            }
            if *now == Depth::All {
                c.inner.iter().filter(|(n, _)| asks.names.contains(n)).for_each(|(_, c)| want(c, Depth::All));
            }
        }
        todo = next.into_iter().map(|(h, (c, d))| (h, c, d)).collect();
    }
    let mut all: Vec<(String, Class)> = got.into_values().filter_map(|g| g.1).collect();
    all.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let left = all.iter().flat_map(|(_, c)| c.left.iter().copied().chain(c.inner.iter().map(|i| i.0))).collect::<FxHashSet<_>>();
    let files = all.into_iter().map(|(p, c)| (p, c.facts)).collect::<Vec<_>>();
    Loaded { shelf, asks: asks.into(), own, seen, left: left.into(), files: files.into() }
}
