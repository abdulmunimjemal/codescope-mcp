//! What a Java or C# project uses and did not write, read from the JDK and the jars, or
//! the .NET SDK and the packages, on this machine. Of the many thousand classes there only those that code of the project can
//! get to are read: the ones it names, what those are based on, and what comes out of
//! members by a name that is used somewhere in the project.

use super::class::{Asker, Class, Depth, key, read, step};
use super::clr::Dll;
use super::depends::{Builds, Wanted};
use super::store::{Jar, Jdk, hash};
use super::*;
use crate::disk::Disk;
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use std::collections::hash_map::Entry;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// What stays the same from one look at the project to the next.
#[derive(Default)]
pub struct Kept {
    jdk: Mutex<Option<(PathBuf, Option<Arc<Jdk>>)>>,
    jars: Mutex<FxHashMap<PathBuf, Option<Arc<Jar>>>>,
    wanted: Mutex<Option<(Builds, Arc<Wanted>)>>,
    shelf: Mutex<Option<Arc<Shelf>>>,
    loaded: Mutex<Option<Loaded<Shelf>>>,
    packages: super::packages::Kept,
    dlls: Mutex<FxHashMap<PathBuf, Option<Arc<Dll>>>>,
    rack: Mutex<Option<Arc<Rack>>>,
    sharp: Mutex<Option<Loaded<Rack>>>,
    /// Names that will be asked for in C#.
    coming: Mutex<FxHashSet<Name>>,
}

/// Where classes are read from.
trait Source: Sync + Send {
    /// The class that goes by this number, and by this name if there is one.
    fn class(&self, key: u64, name: &str, asked: &Asks) -> Option<(String, Class)>;

    /// The numbers of others by the same name.
    fn twins(&self, _: u64) -> &[u64] {
        &[]
    }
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
}

impl Source for Shelf {
    fn class(&self, _: u64, class: &str, asked: &Asks) -> Option<(String, Class)> {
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
struct Loaded<S> {
    shelf: Arc<S>,
    asks: Arc<Asks>,
    /// The classes the project declares itself.
    own: FxHashSet<u64>,
    /// The facts of the files that asked, by where they are kept.
    seen: FxHashMap<usize, Arc<FileFacts>>,
    /// Members left out because the project uses no such name.
    left: Arc<FxHashSet<Name>>,
    files: Arc<Vec<(String, Arc<FileFacts>)>>,
}

impl<S> Clone for Loaded<S> {
    fn clone(&self) -> Self {
        let Loaded { shelf, asks, own, seen, left, files } = self;
        let (shelf, asks, left, files) = (shelf.clone(), asks.clone(), left.clone(), files.clone());
        Loaded { shelf, asks, own: own.clone(), seen: seen.clone(), left, files }
    }
}

impl<S> Loaded<S> {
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
    let files = fetch(&kept.loaded, shelf, &ours, own, asks);
    (files, whole)
}

type Files = Arc<Vec<(String, Arc<FileFacts>)>>;

/// The classes that these files lead to, going on from what was read before.
fn fetch<S: Source>(
    kept: &Mutex<Option<Loaded<S>>>,
    shelf: Arc<S>,
    ours: &[(&str, &Arc<FileFacts>)],
    own: FxHashSet<u64>,
    asks: impl Fn(&[(&str, &Arc<FileFacts>)], &S, &FxHashSet<u64>) -> Asks,
) -> Files {
    let place = |f: &Arc<FileFacts>| Arc::as_ptr(f) as usize;
    // Asking goes on from what was asked before, but not for ever.
    let old = kept.lock().expect("classes").clone();
    let old = old.filter(|l| Arc::ptr_eq(&l.shelf, &shelf) && own.is_subset(&l.own) && l.seen.len() <= 2 * ours.len() + 100);
    let fresh = ours.iter().filter(|(_, f)| old.as_ref().is_none_or(|l| !l.seen.contains_key(&place(f))));
    let fresh: Vec<(&str, &Arc<FileFacts>)> = fresh.copied().collect();
    if let Some(l) = old.as_ref().filter(|_| fresh.is_empty()) {
        return l.files.clone();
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
    *kept.lock().expect("classes") = Some(l);
    files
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

fn load<S: Source>(shelf: Arc<S>, asks: Asks, own: FxHashSet<u64>, seen: FxHashMap<usize, Arc<FileFacts>>) -> Loaded<S> {
    let mut got: FxHashMap<u64, (Depth, Option<(String, Class)>)> = FxHashMap::default();
    let mut todo: Vec<(u64, Str, Depth)> = asks.classes.iter().map(|(h, c)| (*h, c.clone(), Depth::All)).collect();
    while !todo.is_empty() {
        let read: Vec<_> =
            todo.into_par_iter().map(|(h, c, d)| (h, d, (!got.contains_key(&h)).then(|| shelf.class(h, &c, &asks)))).collect();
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
            let mut want = |k: u64, c: &Str, d: Depth| {
                if d > got.get(&k).map_or(Depth::None, |g| g.0) {
                    let n = next.entry(k).or_insert_with(|| (c.clone(), d));
                    n.1 = n.1.max(d);
                }
            };
            if was == *now {
                continue;
            }
            for t in shelf.twins(h) {
                want(*t, &Str::default(), *now);
            }
            for m in &c.mentions {
                want(m.key, &m.class, if *now == Depth::All { m.kin.max(m.all) } else { m.kin });
            }
            if *now == Depth::All {
                c.inner.iter().filter(|(n, ..)| asks.names.contains(n)).for_each(|(_, k, c)| want(*k, c, Depth::All));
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

// ── C# ────────────────────────────────────────────────────────────────────

/// The assemblies a .NET solution is compiled with.
struct Rack {
    libs: Vec<super::packages::Lib>,
    dlls: Vec<Option<Arc<Dll>>>,
    /// How many of them every unit sees.
    core: usize,
    /// Type -> assembly and row; of two assemblies with it, the first.
    index: FxHashMap<u64, (u32, u32)>,
    /// Those that the others have go by numbers of their own.
    twins: FxHashMap<u64, Vec<u64>>,
    /// Functions added to types elsewhere: the types they are in, with the spaces of those.
    adds: FxHashMap<Name, Vec<(u64, u64)>>,
    spaces: FxHashSet<u64>,
    /// Paths that lead to a space.
    ways: FxHashSet<u64>,
    /// A file that has all the spaces, and nothing in them.
    map: (String, Arc<FileFacts>),
}

impl Source for Rack {
    fn class(&self, key: u64, _: &str, asked: &Asks) -> Option<(String, Class)> {
        let (d, row) = *self.index.get(&key)?;
        let (dll, lib) = (self.dlls.get(d as usize)?.as_ref()?, self.libs.get(d as usize)?);
        let from = if (d as usize) < self.core { 0 } else { lib.stem };
        let who = Asker { names: &asked.names, near: false, open: !lib.sure, whole: false };
        let c = dll.class(row, from, &who)?;
        Some((format!("{}/{row}", lib.path.file_name()?.to_string_lossy()), c))
    }

    fn twins(&self, key: u64) -> &[u64] {
        self.twins.get(&key).map_or(&[], |t| t)
    }
}

impl Rack {
    fn new(found: &super::packages::Found, own: &FxHashSet<Name>, kept: &Kept) -> Arc<Rack> {
        let open = |l: &super::packages::Lib| -> Option<Arc<Dll>> {
            // What is made here is not what was made of it before.
            if own.contains(&l.stem) {
                return None;
            }
            if let Some(d) = kept.dlls.lock().expect("assemblies").get(&l.path) {
                return d.clone();
            }
            let d = Dll::open(&l.path).map(Arc::new);
            kept.dlls.lock().expect("assemblies").insert(l.path.clone(), d.clone());
            d
        };
        let dlls: Vec<Option<Arc<Dll>>> = found.libs.par_iter().map(open).collect();
        let same = |r: &Arc<Rack>| {
            let all = r.dlls.iter().zip(&dlls).all(|(a, b)| a.as_ref().map(Arc::as_ptr) == b.as_ref().map(Arc::as_ptr));
            r.libs == found.libs && r.core == found.core && all
        };
        if let Some(r) = kept.rack.lock().expect("assemblies").as_ref().filter(|r| same(r)) {
            return r.clone();
        }
        let (mut index, mut adds) = (FxHashMap::default(), FxHashMap::<Name, Vec<(u64, u64)>>::default());
        index.reserve(dlls.iter().flatten().map(|d| d.types.len()).sum());
        let (mut twins, mut more) = (FxHashMap::<u64, Vec<u64>>::default(), vec![]);
        let mut map = Reader::new(Lang::CSharp, "");
        let (mut spaces, mut ways) = (FxHashSet::default(), FxHashSet::default());
        for (i, d) in dlls.iter().enumerate().filter_map(|(i, d)| Some((i as u32, d.as_ref()?))) {
            for (k, row) in &d.types {
                match index.entry(*k) {
                    Entry::Vacant(at) => _ = at.insert((i, *row)),
                    // One that gives its assembly twice has its own there.
                    Entry::Occupied(at) if at.get().0 == i => {}
                    Entry::Occupied(_) => {
                        let own = step(*k, i as Name);
                        twins.entry(*k).or_default().push(own);
                        more.push((own, (i, *row)));
                    }
                }
            }
            for (n, t, s) in &d.adds {
                let to = adds.entry(*n).or_default();
                if to.last() != Some(&(*t, *s)) {
                    to.push((*t, *s));
                }
            }
            for s in &d.spaces {
                let path = parts(s);
                if spaces.insert(key(&path)) {
                    (0..=path.len()).for_each(|k| _ = ways.insert(key(&path[..k])));
                    map.n.spaces.push(Space { path: s.clone(), ..Default::default() });
                }
            }
        }
        index.extend(more);
        let map = ("library/spaces.cs".to_string(), Arc::new(map.done().fit()));
        let r = Arc::new(Rack { libs: found.libs.clone(), dlls, core: found.core, index, twins, adds, spaces, ways, map });
        *kept.rack.lock().expect("assemblies") = Some(r.clone());
        r
    }
}

/// Types that are part of the language, whether named or not.
const KNOWN: &str = "System.Object System.String System.ValueType System.Enum System.Array System.Attribute System.Exception System.Type \
System.Delegate System.MulticastDelegate System.Nullable`1 System.SByte System.Byte System.Int16 System.UInt16 System.Int32 System.UInt32 \
System.Int64 System.UInt64 System.IntPtr System.UIntPtr System.Single System.Double System.Decimal System.Boolean System.Char System.Index \
System.Range System.Span`1 System.ReadOnlySpan`1 System.IDisposable System.IAsyncDisposable System.FormattableString System.Tuple \
System.Collections.IEnumerable System.Collections.IEnumerator System.Collections.IList System.Collections.Generic.IEnumerable`1 \
System.Collections.Generic.IEnumerator`1 System.Collections.Generic.IAsyncEnumerable`1 System.Collections.Generic.IAsyncEnumerator`1 \
System.Collections.Generic.IList`1 System.Collections.Generic.ICollection`1 System.Collections.Generic.IReadOnlyList`1 \
System.Collections.Generic.IReadOnlyCollection`1 System.Collections.Generic.KeyValuePair`2 System.Linq.IQueryable`1 \
System.Linq.Expressions.Expression`1 System.Linq.Expressions.LambdaExpression System.Threading.Tasks.Task System.Threading.Tasks.Task`1 \
System.Threading.Tasks.ValueTask System.Threading.Tasks.ValueTask`1";

/// Names that are used without being written.
const SILENT: [&str; 17] = [
    "GetAwaiter",
    "GetResult",
    "GetEnumerator",
    "GetAsyncEnumerator",
    "Current",
    "MoveNext",
    "Deconstruct",
    "this[]",
    "op_Implicit",
    "Invoke",
    "Value",
    "HasValue",
    "GetValueOrDefault",
    "Add",
    "Dispose",
    "DisposeAsync",
    "Length",
];

fn is_sharp(f: &FileFacts) -> bool {
    f.nom.as_deref().is_some_and(|n| n.lang == Lang::CSharp)
}

/// Notes the names in files that will be asked about, so that they are asked for at once.
pub fn foresee(files: &[(&str, &Arc<FileFacts>)], kept: &Kept) {
    let all: Vec<&Nom> = files.iter().filter(|f| is_sharp(f.1)).filter_map(|f| f.1.nom.as_deref()).collect();
    let all: Vec<FxHashSet<Name>> = all.par_iter().map(|n| words(n)).collect();
    kept.coming.lock().expect("names").extend(all.into_iter().flatten());
}

/// Every name a file uses for anything.
fn words(n: &Nom) -> FxHashSet<Name> {
    let mut names: FxHashSet<Name> = FxHashSet::default();
    for e in &n.exs {
        if let E::Name(x, _) | E::Member(_, x) | E::Handle(_, x) | E::Of(x, _) = e {
            names.insert(*x);
        }
    }
    names.extend(n.tys.iter().flat_map(|t| if let T::Path(p, ..) = t { &p[..] } else { &[] }));
    names.extend(n.funs.iter().map(|f| f.name));
    names.extend(n.types.iter().flat_map(|t| t.members.iter().map(|m| m.name)));
    names.extend(n.spaces.iter().flat_map(|s| &s.imports).chain(&n.common).flat_map(|i| parts(&i.path)));
    names
}

/// The units of a .NET solution, and what its files lead to in the assemblies they are compiled
/// with. What is written down of .NET stands in where that is not installed.
pub fn csharp(root: &Path, files: &[(&str, &Arc<FileFacts>)], disk: &Disk, kept: &Kept) -> Vec<(String, Arc<FileFacts>)> {
    let ours: Vec<(&str, &Arc<FileFacts>)> = files.iter().copied().filter(|(_, f)| is_sharp(f)).collect();
    let (mut units, mut needs) = (vec![], vec![]);
    for (path, facts, need) in units::read(root, ours.iter().copied(), disk) {
        units.push((path, facts));
        needs.push(need);
    }
    crate::project::trace("units");
    let found = super::packages::find(root, &needs, &kept.packages);
    crate::project::trace("packages");
    let whole = found.core > 0;
    // One of ours that comes as a package too may not be as it is here.
    let names: Vec<Str> = units.iter().filter_map(|u| Some(u.1.nom.as_ref()?.unit.as_ref()?.name.clone())).collect();
    let made: FxHashSet<Name> = names.iter().map(|n| super::packages::stem_of(n)).collect();
    let rack = whole.then(|| Rack::new(&found, &made, kept));
    let spaces = |lib: &Name| -> Vec<(u64, Name)> {
        let Some(r) = &rack else { return vec![] };
        let all = r.libs.iter().zip(&r.dlls).filter(|(l, _)| l.stem == *lib).filter_map(|(_, d)| d.as_ref());
        all.flat_map(|d| &d.spaces).map(|s| parts(s)).filter_map(|p| Some((key(&p), *p.first()?))).collect()
    };
    for ((_, f), got) in units.iter_mut().zip(&found.units) {
        let Some(n) = &mut f.nom else { continue };
        let old = n.unit.as_ref().is_some_and(|u| u.old);
        // They do so only where the SDK does.
        if !n.common.is_empty() {
            n.common.extend(got.uses.iter().map(|p| Import { path: p.clone(), name: None, members: false }));
        }
        if let Some(u) = &mut n.unit {
            (u.read, u.known, u.libs) = (whole, got.known && !old, got.libs.clone());
            (u.lost, u.adds, u.blind) = (got.lost.clone(), got.adds.clone(), got.blind);
            u.vague = got.other.iter().flat_map(spaces).collect();
            u.vague.sort_unstable();
            u.vague.dedup();
            u.lost.extend(names.iter().filter(|n| got.libs.contains(&super::packages::stem_of(n))).cloned());
        }
    }
    let units = units.into_iter().map(|(p, f)| (p, Arc::new(f)));
    let Some(rack) = rack else { return units.chain(library(Lang::CSharp)).collect() };
    let units: Vec<(String, Arc<FileFacts>)> = units.collect();
    crate::project::trace("assemblies");
    // What every file of some unit imports.
    let all = units.iter().map(|u| &u.1).chain(ours.iter().map(|f| f.1)).filter_map(|f| f.nom.as_deref());
    let mut common: Vec<Vec<Name>> = all.flat_map(|n| &n.common).map(|i| parts(i.path.trim_start_matches(csharp::ROOT))).collect();
    common.sort_unstable();
    common.dedup();
    let files = fetch(&kept.sharp, rack.clone(), &ours, FxHashSet::default(), |fresh, rack, _| asks_sharp(fresh, rack, &common, kept));
    units.into_iter().chain(built_in(Lang::CSharp)).chain([rack.map.clone()]).chain(files.iter().cloned()).collect()
}

fn asks_sharp(ours: &[(&str, &Arc<FileFacts>)], rack: &Rack, common: &[Vec<Name>], kept: &Kept) -> Asks {
    let noms: Vec<&Nom> = ours.iter().filter_map(|(_, f)| f.nom.as_deref()).collect();
    let each: Vec<(FxHashSet<Name>, FxHashSet<u64>)> = noms
        .par_iter()
        .map(|n| {
            let names = words(n);
            let classes = types(n, &names, rack, common);
            (names, classes)
        })
        .collect();
    let mut a = Asks::default();
    a.names.extend(SILENT.map(name));
    a.names.extend(kept.coming.lock().expect("names").iter());
    let known = KNOWN.split_whitespace().map(|p| key(&parts(p)));
    a.classes.extend(known.filter(|k| rack.index.contains_key(k)).map(|k| (k, Str::default())));
    for (names, classes) in each {
        a.names.extend(names);
        a.classes.extend(classes.into_iter().map(|k| (k, Str::default())));
    }
    a
}

/// The types outside the project that one of its files may mean.
fn types(n: &Nom, names: &FxHashSet<Name>, rack: &Rack, common: &[Vec<Name>]) -> FxHashSet<u64> {
    let mut out: FxHashSet<u64> = FxHashSet::default();
    // Goes along a path as far as it leads somewhere.
    let follow = |from: u64, path: &[Name], out: &mut FxHashSet<u64>| {
        let mut at = from;
        for p in path {
            at = step(at, *p);
            if rack.index.contains_key(&at) {
                out.insert(at);
            } else if !rack.ways.contains(&at) {
                break;
            }
        }
        at
    };
    let top = key(&[]);
    // The spaces around, and those that are imported.
    let (mut around, mut spaces) = (vec![top], FxHashSet::default());
    for s in &n.spaces {
        let path = parts(&s.path);
        around.extend((1..=path.len()).map(|k| key(&path[..k])));
    }
    around.sort_unstable();
    around.dedup();
    around.retain(|a| rack.ways.contains(a));
    spaces.extend(around.iter().copied());
    let own: Vec<Vec<Name>> = n.spaces.iter().flat_map(|s| &s.imports).map(|i| parts(i.path.trim_start_matches(csharp::ROOT))).collect();
    for path in own.iter().chain(common) {
        for a in &around {
            spaces.insert(follow(*a, path, &mut out));
        }
    }
    spaces.retain(|s| rack.spaces.contains(s));
    let mut firsts: FxHashSet<Name> = FxHashSet::default();
    // `System.Text.Encoding.UTF8`: where each part of it leads to.
    let mut chains: FxHashMap<Ix, Vec<u64>> = FxHashMap::default();
    for (i, e) in n.exs.iter().enumerate() {
        let (from, x) = match e {
            E::Name(x, _) => {
                firsts.insert(*x);
                (&around[..], *x)
            }
            E::Member(o, x) => match chains.get(o) {
                Some(c) => (&c[..], *x),
                None => continue,
            },
            _ => continue,
        };
        let to: Vec<u64> = from.iter().map(|a| step(*a, x)).collect();
        out.extend(to.iter().filter(|k| rack.index.contains_key(k)));
        let to: Vec<u64> = to.into_iter().filter(|k| rack.ways.contains(k)).collect();
        if !to.is_empty() {
            chains.insert(i as Ix, to);
        }
    }
    for t in &n.tys {
        if let T::Path(p, ..) = t
            && let Some(first) = p.first()
        {
            firsts.insert(*first);
            if p.len() > 1 {
                around.iter().for_each(|a| _ = follow(*a, p, &mut out));
            }
        }
    }
    for x in &firsts {
        out.extend(spaces.iter().map(|s| step(*s, *x)).filter(|k| rack.index.contains_key(k)));
    }
    for x in names {
        let all = rack.adds.get(x).into_iter().flatten();
        out.extend(all.filter(|(_, s)| spaces.contains(s)).map(|(t, _)| *t));
    }
    out
}
