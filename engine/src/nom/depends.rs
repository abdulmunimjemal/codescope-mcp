//! Which jars and which JDK a Java project is compiled with, going by its build files
//! and by what Maven and Gradle have downloaded. Nothing is run and nothing is fetched.
//! Where the version is not certain the jar is still read, but then a member that is
//! not in it may be in the one that is meant.

use crate::disk::Disk;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// What to read, each with whether it is surely the right version.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct Wanted {
    pub jdk: Option<(PathBuf, u32, bool)>,
    pub jars: Vec<(PathBuf, bool)>,
}

/// The build files of a project and what they say.
#[derive(PartialEq, Eq, Default)]
pub struct Builds {
    poms: Vec<(PathBuf, String)>,
    gradle: Vec<(PathBuf, String)>,
}

/// Not `gradle.properties`: people keep passwords there.
const GRADLE: [&str; 3] = ["build.gradle", "build.gradle.kts", "gradle.lockfile"];

/// Is a file of this name one that says what a project depends on?
pub fn says(name: &str) -> bool {
    name == "pom.xml" || name == "libs.versions.toml" || GRADLE.contains(&name)
}

impl Builds {
    /// `sources`: the project's files, by their paths in it.
    pub fn read<'a>(root: &Path, sources: impl Iterator<Item = &'a str>, disk: &Disk) -> Builds {
        // `core/src/main/java/a/B.java` is of the module in `core`.
        let mut homes: FxHashSet<&str> = FxHashSet::default();
        for p in sources {
            let dir = p.rsplit_once('/').map_or("", |d| d.0);
            homes.insert(match dir.split_once("/src/") {
                Some((module, _)) => module,
                None if dir.starts_with("src/") => "",
                None => dir,
            });
        }
        let mut dirs: Vec<PathBuf> = homes.iter().flat_map(|h| Path::new(h).ancestors().map(|a| root.join(a))).collect();
        dirs.sort_unstable();
        dirs.dedup();
        let mut b = Builds::default();
        let read = |p: PathBuf| disk.text(&p).ok().map(|t| (p, t));
        for d in &dirs {
            b.poms.extend(read(d.join("pom.xml")));
            b.gradle.extend(GRADLE.iter().filter_map(|n| read(d.join(n))));
        }
        let shared = dirs.iter().flat_map(|d| listed(&d.join("gradle")));
        let mut shared: Vec<PathBuf> =
            shared.filter(|p| [".toml", ".gradle", ".gradle.kts"].iter().any(|e| p.to_string_lossy().ends_with(e))).collect();
        shared.sort_unstable();
        b.gradle.extend(shared.into_iter().filter_map(read));
        b
    }

    pub fn wanted(&self, home: &Path) -> Wanted {
        let jdk = jdk(self.release(), home);
        if let Some(dirs) = std::env::var_os("CODESCOPE_JARS") {
            let all = std::env::split_paths(&dirs).flat_map(|d| listed(&d)).filter(|p| p.extension().is_some_and(|x| x == "jar"));
            let mut jars: Vec<(PathBuf, bool)> = all.map(|p| (p, true)).collect();
            jars.sort_unstable();
            return Wanted { jdk, jars };
        }
        let gradle = std::env::var_os("GRADLE_USER_HOME").map_or(home.join(".gradle"), PathBuf::from);
        let at = Places { maven: home.join(".m2/repository"), gradle: gradle.join("caches/modules-2/files-2.1") };
        let store = Store { at, ..Store::default() };
        let mut all = Asked::default();
        self.maven(&store, &mut all);
        self.gradle(&store, &mut all);
        Wanted { jdk, jars: all.jars(&store.at) }
    }

    /// The newest Java any part of it is written for.
    fn release(&self) -> Option<u32> {
        let mut found: Vec<u32> = vec![];
        for (_, t) in &self.poms {
            for tag in ["release", "source", "target", "testRelease", "java.version", "maven.compiler.release", "maven.compiler.source"] {
                let tag = format!("<{tag}>");
                found.extend(t.split(&tag).skip(1).filter_map(|r| java(r.split('<').next()?)));
            }
        }
        for (_, t) in &self.gradle {
            for mark in ["JavaLanguageVersion.of(", "VERSION_", "release = ", "release.set(", "sourceCompatibility = ", "jvmToolchain("] {
                let said = t.split(mark).skip(1);
                found.extend(said.filter_map(|r| {
                    let r = r.trim_start_matches(['"', '\'']).replacen("1_", "", 1);
                    java(r.split(|c: char| !c.is_ascii_digit() && c != '.').next()?)
                }));
            }
        }
        found.into_iter().max()
    }

    fn maven(&self, store: &Store, all: &mut Asked) {
        let mine: Vec<Rc<Pom>> = self.poms.iter().filter_map(|(_, t)| Some(Rc::new(Pom::parse(t)?))).collect();
        let ours: FxHashSet<Id> = mine.iter().map(|p| p.id.clone()).collect();
        for p in &mine {
            let top = store.whole(p, &mine, 0);
            let mut seen: FxHashSet<(Id, String)> = FxHashSet::default();
            let first = top.deps.iter().map(|d| (d.clone(), Rc::new(vec![])));
            let mut queue: std::collections::VecDeque<(Dep, Rc<Vec<Id>>)> = first.collect();
            while let Some((d, without)) = queue.pop_front() {
                if ours.contains(&d.id) || d.scope == "system" || !seen.insert((d.id.clone(), d.kind.clone())) {
                    continue;
                }
                let v = d.version.clone().or_else(|| store.managed(&top, &d.id));
                if let Some(pom) = v.as_ref().and_then(|v| store.pom(&d.id, v)) {
                    let mut without = without.to_vec();
                    without.extend(d.without.iter().cloned());
                    let without = Rc::new(without);
                    let cut = |id: &Id| without.iter().any(|w| (w.0 == "*" || w.0 == id.0) && (w.1 == "*" || w.1 == id.1));
                    for n in pom.deps.iter().filter(|n| n.passes_on() && !cut(&n.id)) {
                        // What the project says about a version goes before what its dependencies say.
                        let version = store.managed(&top, &n.id).or(n.version.clone());
                        queue.push_back((Dep { version, ..n.clone() }, without.clone()));
                    }
                }
                all.add(d.id, d.kind, v);
            }
        }
    }

    fn gradle(&self, store: &Store, all: &mut Asked) {
        if self.gradle.is_empty() {
            return;
        }
        let mut said = Coordinates::default();
        self.gradle.iter().for_each(|(_, t)| said.values(t));
        self.gradle.iter().for_each(|(p, t)| said.read(p, t));
        // What a platform says of versions goes for those given without.
        let mut managed: FxHashMap<Id, String> = FxHashMap::default();
        for (id, v) in &said.deps {
            if let Some(pom) = v.as_ref().and_then(|v| store.pom(id, v)).filter(|p| !p.managed.is_empty()) {
                pom.managed.iter().for_each(|(i, v)| _ = managed.entry(i.clone()).or_insert_with(|| v.clone()));
            }
        }
        // Of two versions the newer one is taken.
        let mut best: FxHashMap<Id, Option<String>> = FxHashMap::default();
        let mut queue = said.deps;
        let mut at = 0;
        while at < queue.len() && at < 20_000 {
            let (id, v) = queue[at].clone();
            at += 1;
            let v = said.locked.get(&id).cloned().or(v).or_else(|| managed.get(&id).cloned());
            let newer = match (best.get(&id), &v) {
                (None, _) | (Some(None), Some(_)) => true,
                (Some(Some(a)), Some(b)) => compare(a, b) == Ordering::Less,
                _ => false,
            };
            if !newer {
                continue;
            }
            if let Some(pom) = v.as_ref().and_then(|v| store.pom(&id, v)) {
                queue.extend(pom.deps.iter().filter(|d| d.passes_on()).map(|d| (d.id.clone(), d.version.clone())));
            }
            best.insert(id, v);
        }
        let mut best: Vec<_> = best.into_iter().collect();
        best.sort_unstable();
        best.into_iter().for_each(|(id, v)| all.add(id, String::new(), v));
    }
}

/// `17`, `1.8`
fn java(v: &str) -> Option<u32> {
    let v = v.trim();
    v.strip_prefix("1.").unwrap_or(v).split('.').next()?.parse().ok().filter(|n| (5..100).contains(n))
}

/// Group and name.
type Id = (String, String);

/// Every version of every jar some part of the project asks for, in order.
#[derive(Default)]
struct Asked {
    order: Vec<(Id, String)>,
    versions: FxHashMap<(Id, String), Vec<Option<String>>>,
}

impl Asked {
    fn add(&mut self, id: Id, kind: String, version: Option<String>) {
        let k = (id, kind);
        let all = self.versions.entry(k.clone()).or_default();
        if all.is_empty() {
            self.order.push(k);
        }
        if !all.contains(&version) {
            all.push(version);
        }
    }

    fn jars(&self, store: &Places) -> Vec<(PathBuf, bool)> {
        let one = |k: &(Id, String)| {
            let (id, kind) = k;
            let asked = &self.versions[k];
            let mut there: Vec<(String, PathBuf)> =
                asked.iter().flatten().filter_map(|v| Some((v.clone(), store.jar(id, v, kind)?))).collect();
            // Parts of the project that want different ones share a view of them here.
            let mut sure = there.len() == 1 && asked.len() == 1;
            if there.is_empty() {
                there = store.versions(id).into_iter().filter_map(|v| Some((v.clone(), store.jar(id, &v, kind)?))).collect();
                sure = there.len() == 1 && asked[..] == [None];
            }
            there.into_iter().max_by(|a, b| compare(&a.0, &b.0)).map(|(_, p)| (p, sure))
        };
        self.order.par_iter().filter_map(one).collect()
    }
}

/// Versions in the order they came out: `1.9` before `1.10-rc1` before `1.10`.
fn compare(a: &str, b: &str) -> Ordering {
    let cut = |v: &str| -> Vec<Result<u64, String>> {
        let parts = v.split(['.', '-', '_', '+']).filter(|p| !p.is_empty());
        parts.map(|p| p.parse().map_err(|_| p.to_lowercase())).collect()
    };
    let (a, b) = (cut(a), cut(b));
    fn rank(p: Option<&Result<u64, String>>) -> (u8, u64, &str) {
        match p {
            Some(Ok(n)) => (2, *n, ""),
            // `33.4.0-jre` and `6.1.0.RELEASE` are no tries before the real one.
            None => (1, 0, ""),
            Some(Err(w)) if matches!(&w[..], "final" | "release" | "ga" | "jre" | "android" | "sp") => (1, 0, ""),
            Some(Err(w)) => (0, 0, w),
        }
    }
    let each = (0..a.len().max(b.len())).map(|i| {
        let (x, y) = (rank(a.get(i)), rank(b.get(i)));
        // `1.0` and `1.0.0`
        if matches!((x, y), ((2, 0, _), (1, ..)) | ((1, ..), (2, 0, _))) { Ordering::Equal } else { x.cmp(&y) }
    });
    each.fold(Ordering::Equal, Ordering::then)
}

fn listed(d: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).collect()
}

/// Where Maven and Gradle keep what they have downloaded.
#[derive(Default)]
struct Places {
    maven: PathBuf,
    gradle: PathBuf,
}

/// The `pom.xml` files there, as they are and worked out, by whose they are.
#[derive(Default)]
struct Store {
    at: Places,
    read: RefCell<FxHashMap<(Id, String), Option<Rc<Pom>>>>,
    poms: RefCell<FxHashMap<(Id, String), Option<Rc<Whole>>>>,
}

impl Places {
    /// The folders that may hold version `v` of `id`.
    fn file(&self, id: &Id, v: &str, end: &str) -> Option<PathBuf> {
        // These come from files anyone may have written, and are made into paths.
        let odd = |s: &str| s.is_empty() || s.contains(['/', '\\', ':', '$']) || s.starts_with('.') || s.contains("..");
        if odd(&id.0) || odd(&id.1) || odd(v) {
            return None;
        }
        let name = format!("{}-{v}{end}", id.1);
        let one = self.maven.join(id.0.replace('.', "/")).join(&id.1).join(v).join(&name);
        if one.is_file() {
            return Some(one);
        }
        listed(&self.gradle.join(&id.0).join(&id.1).join(v)).into_iter().map(|d| d.join(&name)).find(|p| p.is_file())
    }

    fn jar(&self, id: &Id, v: &str, kind: &str) -> Option<PathBuf> {
        let end = if kind.is_empty() { ".jar".into() } else { format!("-{kind}.jar") };
        self.file(id, v, &end)
    }

    fn versions(&self, id: &Id) -> Vec<String> {
        let dirs = [self.maven.join(id.0.replace('.', "/")).join(&id.1), self.gradle.join(&id.0).join(&id.1)];
        let mut all: Vec<String> = dirs.iter().flat_map(|d| listed(d)).filter_map(|p| Some(p.file_name()?.to_str()?.to_string())).collect();
        all.sort_unstable();
        all.dedup();
        all
    }
}

impl Store {
    fn pom(&self, id: &Id, v: &str) -> Option<Rc<Whole>> {
        self.pom_at(id, v, 0)
    }

    fn pom_at(&self, id: &Id, v: &str, deep: u32) -> Option<Rc<Whole>> {
        let k = (id.clone(), v.to_string());
        if let Some(w) = self.poms.borrow().get(&k) {
            return w.clone();
        }
        // One may lead back to itself.
        self.poms.borrow_mut().insert(k.clone(), None);
        let w = self.read(&k).map(|pom| Rc::new(self.whole(&pom, &[], deep + 1)));
        self.poms.borrow_mut().insert(k, w.clone());
        w
    }

    fn read(&self, k: &(Id, String)) -> Option<Rc<Pom>> {
        if let Some(w) = self.read.borrow().get(k) {
            return w.clone();
        }
        let text = self.at.file(&k.0, &k.1, ".pom").and_then(|p| std::fs::read(p).ok());
        let pom = text.and_then(|b| Pom::parse(&String::from_utf8_lossy(&b))).map(Rc::new);
        self.read.borrow_mut().insert(k.clone(), pom.clone());
        pom
    }

    /// The version `w` settles on for everyone who names none. Only when what it says itself
    /// does not tell are the lists it takes in looked at: there are many and they are long.
    fn managed(&self, w: &Whole, id: &Id) -> Option<String> {
        w.managed.get(id).cloned().or_else(|| {
            w.lists.iter().find_map(|(i, v)| {
                let list = self.pom_at(i, v, w.deep)?;
                self.managed(&list, id)
            })
        })
    }

    /// A `pom.xml` with what those it is based on say, its versions worked out.
    fn whole(&self, pom: &Rc<Pom>, mine: &[Rc<Pom>], deep: u32) -> Whole {
        let mut line = vec![pom.clone()];
        while let Some(k) = line[line.len() - 1].parent.clone().filter(|_| line.len() < 16) {
            let up = mine.iter().find(|p| p.id == k.0).cloned().or_else(|| self.read(&k));
            match up {
                Some(p) => line.push(p),
                None => break,
            }
        }
        let mut says: FxHashMap<&str, &str> = FxHashMap::default();
        line.iter().rev().for_each(|p| says.extend(p.says.iter().map(|(k, v)| (&k[..], &v[..]))));
        let full = |d: &Dep| {
            Some(Dep {
                id: (filled(&d.id.0, &says)?, filled(&d.id.1, &says)?),
                version: d.version.as_ref().and_then(|v| filled(v, &says)),
                ..d.clone()
            })
        };
        let mut managed: FxHashMap<Id, String> = FxHashMap::default();
        let mut scopes: FxHashMap<Id, Dep> = FxHashMap::default();
        let all: Vec<Dep> = line.iter().flat_map(|p| &p.managed).filter_map(full).collect();
        for d in all.iter().filter(|d| d.scope != "import" && d.kind.is_empty()) {
            if let Some(v) = &d.version {
                managed.entry(d.id.clone()).or_insert_with(|| v.clone());
            }
            scopes.entry(d.id.clone()).or_insert_with(|| d.clone());
        }
        let lists = all.iter().filter(|d| d.scope == "import" && deep < 12);
        let lists = lists.filter_map(|d| Some((d.id.clone(), d.version.clone()?))).collect();
        let mut w = Whole { managed, lists, deps: vec![], deep };
        let mut seen: FxHashSet<(Id, String)> = FxHashSet::default();
        for mut d in line.iter().flat_map(|p| &p.deps).filter_map(full) {
            if !seen.insert((d.id.clone(), d.kind.clone())) {
                continue;
            }
            if let Some(m) = scopes.get(&d.id) {
                if d.scope.is_empty() {
                    d.scope = m.scope.clone();
                }
                d.without.extend(m.without.iter().cloned());
            }
            d.version = d.version.or_else(|| self.managed(&w, &d.id));
            w.deps.push(d);
        }
        w
    }
}

/// `${x}` replaced by what `x` is; nothing if that is not known.
fn filled(s: &str, says: &FxHashMap<&str, &str>) -> Option<String> {
    let mut s = s.to_string();
    for _ in 0..16 {
        let Some((a, rest)) = s.split_once("${") else {
            // `[1.0,2.0)` is any of many.
            return Some(s).filter(|s| !s.contains(['[', '(', ',']));
        };
        let (k, b) = rest.split_once('}')?;
        s = format!("{a}{}{b}", says.get(k)?);
    }
    None
}

#[derive(Debug, Clone, Default)]
struct Dep {
    id: Id,
    version: Option<String>,
    scope: String,
    optional: bool,
    /// What its file is called after the version: `tests`.
    kind: String,
    without: Vec<Id>,
}

impl Dep {
    /// Is it there for those who use what asks for it?
    fn passes_on(&self) -> bool {
        !self.optional && matches!(&self.scope[..], "" | "compile")
    }
}

/// What a `pom.xml` says once all it is based on is put in.
struct Whole {
    managed: FxHashMap<Id, String>,
    /// Others whose `managed` counts too.
    lists: Vec<(Id, String)>,
    deps: Vec<Dep>,
    /// How many led to this one.
    deep: u32,
}

/// What one `pom.xml` says.
struct Pom {
    id: Id,
    parent: Option<(Id, String)>,
    says: Vec<(String, String)>,
    managed: Vec<Dep>,
    deps: Vec<Dep>,
}

impl Pom {
    fn parse(text: &str) -> Option<Pom> {
        let doc = xml(text)?;
        let top = doc.kids.iter().find(|t| t.name == "project")?;
        let parent = top.kid("parent").map(|p| ((p.said("groupId"), p.said("artifactId")), p.said("version")));
        let or_up = |k: &str, up: fn(&(Id, String)) -> &String| {
            let own = top.said(k);
            if own.is_empty() { parent.as_ref().map_or(String::new(), |p| up(p).clone()) } else { own }
        };
        let (group, version) = (or_up("groupId", |p| &p.0.0), or_up("version", |p| &p.1));
        let mut says: Vec<(String, String)> = vec![];
        for k in ["project.", "pom.", ""] {
            says.push((format!("{k}version"), version.clone()));
            says.push((format!("{k}groupId"), group.clone()));
        }
        if let Some((id, v)) = &parent {
            says.push(("project.parent.version".into(), v.clone()));
            says.push(("project.parent.groupId".into(), id.0.clone()));
        }
        says.extend(top.kid("properties").into_iter().flat_map(|p| &p.kids).map(|p| (p.name.to_string(), p.text.to_string())));
        let deps = |t: Option<&Tag>| -> Vec<Dep> {
            let all = t.and_then(|t| t.kid("dependencies")).into_iter().flat_map(|d| &d.kids);
            all.map(|d| {
                let v = d.said("version");
                let kind = d.said("classifier");
                let without = d.kid("exclusions").into_iter().flat_map(|e| &e.kids);
                Dep {
                    id: (d.said("groupId"), d.said("artifactId")),
                    version: Some(v).filter(|v| !v.is_empty()),
                    scope: d.said("scope"),
                    optional: d.said("optional") == "true",
                    kind: if kind.is_empty() && d.said("type") == "test-jar" { "tests".into() } else { kind },
                    without: without.map(|e| (e.said("groupId"), e.said("artifactId"))).collect(),
                }
            })
            .collect()
        };
        let (managed, deps) = (deps(top.kid("dependencyManagement")), deps(Some(top)));
        Some(Pom { id: (group, top.said("artifactId")), parent, says, managed, deps })
    }
}

#[derive(Default)]
struct Tag<'a> {
    name: &'a str,
    text: &'a str,
    kids: Vec<Tag<'a>>,
}

impl Tag<'_> {
    fn kid(&self, n: &str) -> Option<&Tag<'_>> {
        self.kids.iter().find(|k| k.name == n)
    }

    fn said(&self, n: &str) -> String {
        self.kid(n).map_or(String::new(), |k| k.text.to_string())
    }
}

/// Tags and what is in them, which is all a `pom.xml` has. The answer holds the outermost.
fn xml(text: &str) -> Option<Tag<'_>> {
    let mut open = vec![Tag::default()];
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('<') {
        if !before.trim_start().is_empty() {
            open.last_mut()?.text = before.trim();
        }
        let skipped = [("!--", "-->"), ("?", "?>"), ("![CDATA[", "]]>"), ("!", ">")].iter().find(|s| after.starts_with(s.0));
        if let Some((_, end)) = skipped {
            rest = after.split_once(end)?.1;
            continue;
        }
        let (tag, next) = after.split_once('>')?;
        rest = next;
        if tag.starts_with('/') {
            let done = open.pop()?;
            open.last_mut()?.kids.push(done);
            continue;
        }
        let name = tag.split(|c: char| c.is_whitespace() || c == '/').next()?;
        let new = Tag { name, ..Default::default() };
        if tag.ends_with('/') {
            open.last_mut()?.kids.push(new)
        } else {
            open.push(new)
        }
        if open.len() > 200 {
            return None;
        }
    }
    (open.len() == 1).then(|| open.pop())?
}

/// What Gradle's files name, without running them.
#[derive(Default)]
struct Coordinates {
    /// `ext.guava = "33.0"`, `guava = "33.0"` under `[versions]`
    values: FxHashMap<String, String>,
    deps: Vec<(Id, Option<String>)>,
    locked: FxHashMap<Id, String>,
}

impl Coordinates {
    fn values(&mut self, t: &str) {
        for l in t.lines().filter(|l| l.len() < 1000) {
            let Some((k, v)) = l.split_once('=') else { continue };
            let k = k.trim().rsplit([' ', '.']).next().unwrap_or("");
            let v = v.trim();
            let Some(v) = quoted(v).next().filter(|_| v.starts_with(['"', '\''])) else { continue };
            if v.starts_with(|c: char| c.is_ascii_digit()) {
                self.values.insert(k.to_string(), v.to_string());
            }
        }
    }

    fn version(&self, v: &str) -> Option<String> {
        let v = v.trim();
        let name = v.strip_prefix("${").and_then(|v| v.strip_suffix('}')).or(v.strip_prefix('$'));
        match name {
            Some(n) => self.values.get(n.rsplit('.').next()?).cloned(),
            None => {
                Some(v.to_string()).filter(|v| v.starts_with(|c: char| c.is_ascii_alphanumeric()) && !v.contains(['+', '$', '[', ',', ' ']))
            }
        }
    }

    fn read(&mut self, p: &Path, t: &str) {
        if p.ends_with("gradle.lockfile") {
            for l in t.lines().filter(|l| !l.starts_with('#')) {
                let mut c = l.split('=').next().unwrap_or("").split(':');
                if let (Some(g), Some(a), Some(v)) = (c.next(), c.next(), c.next()) {
                    self.locked.insert((g.into(), a.into()), v.into());
                    self.deps.push(((g.into(), a.into()), Some(v.into())));
                }
            }
            return;
        }
        let word = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || b".-_".contains(&c));
        for l in t.lines().filter(|l| l.len() < 1000 && !l.trim_start().starts_with("//")) {
            // `group = "a", name = "b", version.ref = "c"`, with `:` in Groovy.
            let field = |k: &str| {
                let mut at = l.match_indices(k).filter(|(i, _)| !l[..*i].ends_with(|c: char| c.is_alphanumeric()));
                let rest = at.find_map(|(i, _)| l[i + k.len()..].trim_start().strip_prefix(['=', ':']))?.trim_start();
                rest.starts_with(['"', '\'']).then(|| quoted(rest).next()).flatten()
            };
            let version = match (field("version.ref"), field("version")) {
                (Some(r), _) => self.values.get(r).cloned(),
                (_, Some(v)) => self.version(v),
                _ => None,
            };
            if let (Some(g), Some(a)) = (field("group"), field("name")) {
                self.deps.push(((g.into(), a.into()), version));
                continue;
            }
            for q in quoted(l) {
                let mut c = q.split('@').next().unwrap_or(q).split(':');
                let (Some(g), Some(a), v) = (c.next(), c.next(), c.next()) else { continue };
                if word(g) && word(a) && g.contains(|c: char| c.is_ascii_alphabetic()) {
                    let v = v.map_or(version.clone(), |v| self.version(v));
                    self.deps.push(((g.into(), a.into()), v));
                }
            }
        }
    }
}

/// What is between quotes on a line.
fn quoted(l: &str) -> impl Iterator<Item = &str> {
    let mut rest = l;
    std::iter::from_fn(move || {
        let i = rest.find(['"', '\''])?;
        let mark = rest[i..].chars().next()?;
        let (q, after) = rest[i + 1..].split_once(mark)?;
        rest = after;
        Some(q)
    })
}

/// The JDK to read: that of `JAVA_HOME`, or of `java` on the path, or else one of those
/// installed in the usual places, as long as it is as new as what the project is written for.
fn jdk(needs: Option<u32>, home: &Path) -> Option<(PathBuf, u32, bool)> {
    let is = |d: &Path| ["lib/modules", "jre/lib/rt.jar", "lib/rt.jar"].iter().any(|f| d.join(f).is_file());
    let one = |d: PathBuf| [d.join("Contents/Home"), d].into_iter().find(|d| is(d)).map(|d| (age(&d), d));
    let fits = |v: u32| needs.is_none_or(|n| v >= n);
    if let Some(d) = std::env::var_os("CODESCOPE_JDK") {
        return one(d.into()).map(|(v, d)| (d, v, true));
    }
    let on_path = || {
        let dirs = std::env::var_os("PATH")?;
        let java = std::env::split_paths(&dirs).map(|d| d.join(if cfg!(windows) { "java.exe" } else { "java" })).find(|p| p.is_file())?;
        one(crate::disk::canonical(&java).ok()?.parent()?.parent()?.to_path_buf())
    };
    let usual = std::env::var_os("JAVA_HOME").filter(|h| !h.is_empty()).and_then(|h| one(h.into())).or_else(on_path);
    if let Some((v, d)) = usual.clone().filter(|(v, _)| fits(*v)) {
        return Some((d, v, true));
    }
    let of_user = [".sdkman/candidates/java", ".jdks", ".gradle/jdks", ".asdf/installs/java", ".local/share/mise/installs/java"];
    let mut places: Vec<PathBuf> = of_user.iter().map(|d| home.join(d)).collect();
    if cfg!(target_os = "macos") {
        places.extend(["/Library/Java/JavaVirtualMachines".into(), home.join("Library/Java/JavaVirtualMachines")]);
    } else if cfg!(windows) {
        let programs = std::env::var_os("ProgramFiles").map_or(PathBuf::from(r"C:\Program Files"), PathBuf::from);
        let makers = ["Java", "Eclipse Adoptium", "Microsoft", "Zulu", "Amazon Corretto", "BellSoft"];
        places.extend(makers.iter().map(|m| programs.join(m)));
    } else {
        places.extend(["/usr/lib/jvm", "/usr/java", "/opt/java"].map(PathBuf::from));
    }
    let mut all: Vec<(u32, PathBuf)> = places.iter().flat_map(|p| listed(p)).filter_map(one).collect();
    if cfg!(target_os = "macos") {
        let brewed = ["/opt/homebrew/opt", "/usr/local/opt"].iter().flat_map(|d| listed(Path::new(d)));
        let brewed = brewed.filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("openjdk")));
        all.extend(brewed.filter_map(|d| one(d.join("libexec/openjdk.jdk"))));
    }
    all.sort_unstable();
    let best = all.iter().find(|(v, _)| needs.is_some() && fits(*v)).cloned().or(usual).or(all.pop())?;
    Some((best.1, best.0, fits(best.0)))
}

/// Which Java this is, by its `release` file.
fn age(home: &Path) -> u32 {
    let said = std::fs::read_to_string(home.join("release")).unwrap_or_default();
    let v = said.lines().find_map(|l| java(l.strip_prefix("JAVA_VERSION=")?.trim_matches('"')));
    v.unwrap_or(if home.join("lib/modules").is_file() { 9 } else { 8 })
}
