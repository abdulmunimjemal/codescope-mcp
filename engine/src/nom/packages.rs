//! Which assemblies the units of a .NET solution are compiled with: those of the SDK, and
//! those of the packages that are on this machine. What a restore has worked out is taken
//! from `project.assets.json` or `packages.lock.json`; without those it is worked out here
//! from the versions asked for. Nothing is downloaded, and nothing of a package is run.

use super::clr::Dll;
use super::units::tags;
use super::*;
use crate::facts::name as nm;
use rayon::prelude::*;
use rustc_hash::FxHashSet;
use std::path::PathBuf;
use std::sync::Mutex;

/// A version of .NET that something is made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum For {
    /// .NET Framework, as in `net462`.
    Old(u32),
    Standard(u32),
    Core(u32),
}

impl For {
    /// `net8.0`, `netstandard2.0`, `.NETFramework4.6.2`; not one for a system of its own.
    pub fn read(s: &str) -> Option<For> {
        let s = s.trim().to_ascii_lowercase();
        let s = s.trim_start_matches('.').replace(",version=v", "");
        if s.contains('-') {
            return None;
        }
        let dotted = |v: &str| {
            let mut p = v.split('.').map(|p| p.parse::<u32>());
            let (a, b) = (p.next()?.ok()?, p.next().map_or(Some(0), |b| b.ok())?);
            Some((a.min(99), b.min(99)))
        };
        let whole = |v: Option<(u32, u32)>| v.map(|(a, b)| a * 100 + b);
        if let Some(v) = s.strip_prefix("netstandard") {
            return Some(For::Standard(whole(dotted(v))?));
        }
        if let Some(v) = s.strip_prefix("netcoreapp") {
            return Some(For::Core(whole(dotted(v))?));
        }
        if let Some(v) = s.strip_prefix("netframework") {
            return Some(For::Old(whole(dotted(v))?));
        }
        let v = s.strip_prefix("net")?;
        if v.contains('.') {
            let v = dotted(v)?;
            return Some(if v.0 < 5 { For::Old(v.0 * 100 + v.1 * 10) } else { For::Core(v.0 * 100 + v.1) });
        }
        let digits: Vec<u32> = v.chars().map(|c| c.to_digit(10)).collect::<Option<_>>()?;
        let at = |i: usize| digits.get(i).copied().unwrap_or(0);
        (digits.len() > 1 && digits.len() < 4).then(|| For::Old(at(0) * 100 + at(1) * 10 + at(2)))
    }

    /// The .NET it needs at least.
    fn least(all: &str) -> Option<u32> {
        let one = |t| match For::read(t)? {
            For::Core(v) => Some(v),
            For::Standard(_) => Some(0),
            For::Old(_) => None,
        };
        all.split(';').filter_map(|t| one(t.split('-').next()?)).min()
    }

    /// The one that counts of all a unit is built for: the newest.
    pub fn best(all: &str) -> Option<For> {
        all.split(';').filter_map(|t| For::read(t.split('-').next()?)).max()
    }

    /// The same, of those that .NET `most` can build, if there are any.
    pub fn best_with(all: &str, most: Option<u32>) -> Option<For> {
        let can = |t: &For| most.is_some_and(|m| matches!(t, For::Core(v) if *v <= m));
        all.split(';').filter_map(|t| For::read(t.split('-').next()?)).filter(can).max().or_else(|| For::best(all))
    }

    /// Can what is made for `o` be used here, and how near is it?
    fn takes(self, o: For) -> Option<u32> {
        match (self, o) {
            (For::Core(a), For::Core(b)) => (b <= a).then_some(20_000 + b),
            (For::Core(a), For::Standard(b)) => (a >= 300 || b <= 200).then_some(10_000 + b),
            // With a warning, where there is nothing else.
            (For::Core(_), For::Old(b)) => Some(b),
            (For::Standard(a), For::Standard(b)) => (b <= a).then_some(10_000 + b),
            (For::Old(a), For::Old(b)) => (b <= a).then_some(20_000 + b),
            (For::Old(a), For::Standard(b)) => (a >= 461 && b <= 200 || b <= 104).then_some(10_000 + b),
            _ => None,
        }
    }
}

/// A package that a unit asks for.
#[derive(Debug, Clone, Default)]
pub struct Ask {
    pub id: String,
    /// As it is written, where that may matter.
    pub name: String,
    /// As it is written: maybe a range, maybe nothing.
    pub version: String,
    /// Nothing of it is seen by the code.
    pub hidden: bool,
}

/// What a unit needs to be compiled.
#[derive(Debug, Clone, Default)]
pub struct Needs {
    pub dir: PathBuf,
    /// What its project file is called, without its ending.
    pub file: String,
    pub target: Option<For>,
    /// All it is built for, as it is written.
    pub targets: String,
    /// It uses ASP.NET as well.
    pub web: bool,
    pub asks: Vec<Ask>,
    /// What versions are to be used of those that nobody asks for by name.
    pub central: FxHashMap<String, String>,
}

/// What was found for one unit.
#[derive(Default)]
pub struct Got {
    /// All of the .NET it is for was found.
    pub known: bool,
    /// The assemblies it sees, by name.
    pub libs: Vec<Name>,
    /// The packages of which not all is known.
    pub lost: Vec<Str>,
    /// The assemblies that were read as they are in a version far from the one it uses.
    pub other: Vec<Name>,
    /// Of some it is not even known what else they bring.
    pub blind: bool,
    /// Those that add code of their own while it is built.
    pub adds: Vec<Str>,
    /// Spaces that packages have every file import.
    pub uses: Vec<Str>,
}

/// An assembly, what it goes by, and whether it is of the very version that is meant.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Lib {
    pub path: PathBuf,
    pub stem: Name,
    pub sure: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Version {
    /// `1.2.3` as it is written on disk.
    text: String,
    parts: [u32; 4],
    /// Empty for one that is released.
    pre: String,
}

impl Version {
    fn read(s: &str) -> Option<Version> {
        let s = s.trim().split('+').next()?.to_ascii_lowercase();
        let (nums, pre) = s.split_once('-').map_or((&s[..], ""), |(a, b)| (a, b));
        let mut parts = [0; 4];
        for (i, p) in nums.split('.').enumerate() {
            *parts.get_mut(i)? = p.parse().ok()?;
        }
        let [a, b, c, d] = parts;
        let mut text = format!("{a}.{b}.{c}");
        if d > 0 {
            text += &format!(".{d}");
        }
        if !pre.is_empty() {
            text += &format!("-{pre}");
        }
        Some(Version { text, parts, pre: pre.into() })
    }

    fn rank(&self) -> ([u32; 4], bool, &str) {
        (self.parts, self.pre.is_empty(), &self.pre)
    }
}

/// The least that a range allows, and what it has to start with if any such will do.
fn least(range: &str) -> (Option<Version>, Option<String>) {
    let r = range.trim().trim_start_matches(['[', '(']);
    let first = r.split([',', ']', ')']).next().unwrap_or("").trim();
    match first.split_once('*') {
        Some((before, _)) => (None, Some(before.trim_end_matches('-').into())),
        None => (Version::read(first), None),
    }
}

/// One version of a package, for one version of .NET.
#[derive(Default)]
struct Pack {
    dlls: Vec<PathBuf>,
    deps: Vec<Ask>,
    /// It has code, or writes some, that is compiled with that of a unit.
    adds: bool,
    uses: Vec<Str>,
    web: bool,
    /// It has assemblies, but none for this.
    none: bool,
}

type Slot = std::sync::OnceLock<Arc<Pack>>;

#[derive(Default)]
pub struct Kept {
    packs: Mutex<FxHashMap<(PathBuf, For), Arc<Slot>>>,
    versions: Mutex<FxHashMap<String, Arc<Vec<Version>>>>,
}

/// The folder of the packages of this machine.
fn store(root: &Path) -> PathBuf {
    // `nuget.config` may say where.
    for n in ["nuget.config", "NuGet.config", "NuGet.Config"] {
        let Ok(text) = std::fs::read_to_string(root.join(n)) else { continue };
        let at = tags(&text)
            .iter()
            .find(|t| t.get("key").is_some_and(|k| k.eq_ignore_ascii_case("globalPackagesFolder")))
            .and_then(|t| t.get("value"));
        if let Some(p) = at.filter(|p| !p.contains('%')) {
            return root.join(p.replace('\\', "/"));
        }
    }
    let home = || std::env::home_dir().unwrap_or_default().join(".nuget/packages");
    std::env::var_os("NUGET_PACKAGES").filter(|p| !p.is_empty()).map_or_else(home, PathBuf::from)
}

/// Where an SDK may be.
fn sdks(root: &Path) -> Vec<PathBuf> {
    if let Some(d) = std::env::var_os("CODESCOPE_DOTNET") {
        return vec![d.into()];
    }
    // `global.json` may name places to look in, `$host$` for where it is installed.
    let named: Option<Global> = std::fs::read(root.join("global.json")).ok().and_then(|t| serde_json::from_slice(&t).ok());
    let mut first: Vec<PathBuf> = vec![];
    for p in named.and_then(|g| g.sdk?.paths).unwrap_or(vec!["$host$".into()]) {
        if p == "$host$" { first.extend(hosts()) } else { first.push(root.join(p)) }
    }
    first
}

/// Where one is installed for all.
fn hosts() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::env::var_os("DOTNET_ROOT").map(PathBuf::from).into_iter().collect();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let exe = if cfg!(windows) { "dotnet.exe" } else { "dotnet" };
    for at in std::env::split_paths(&path).map(|d| d.join(exe)).filter_map(|p| p.canonicalize().ok()) {
        let up = at.parent().map(Path::to_path_buf).unwrap_or_default();
        out.push(up.join("../libexec"));
        out.push(up);
    }
    let usual = ["/usr/local/share/dotnet", "/usr/share/dotnet", "/usr/lib/dotnet", "/usr/lib64/dotnet", "C:\\Program Files\\dotnet"];
    out.extend(usual.map(PathBuf::from));
    out.push(std::env::home_dir().unwrap_or_default().join(".dotnet"));
    out
}

fn names(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).collect()
}

/// The reference assemblies called `pack` for .NET `want`, or for the next one there is, or else the
/// last before that; and which one it is.
fn frame(pack: &str, want: u32, root: &Path, store: &Path) -> Option<(u32, Vec<PathBuf>)> {
    let mut found: Vec<(u32, Version, PathBuf)> = vec![];
    let homes = sdks(root).into_iter().map(|d| d.join("packs").join(pack)).chain([store.join(pack.to_ascii_lowercase())]);
    for home in homes {
        for v in names(&home) {
            let Some(version) = Version::read(&v) else { continue };
            found.push((version.parts[0] * 100 + version.parts[1], version, home.join(&v).join("ref")));
        }
    }
    let far = |v: u32| if v >= want { v - want } else { 100_000 - v };
    found.sort_by(|a, b| far(a.0).cmp(&far(b.0)).then(b.1.rank().cmp(&a.1.rank())));
    found.into_iter().find_map(|(v, _, at)| {
        let dir = names(&at).into_iter().filter(|n| n.starts_with("net")).max()?;
        let mut all: Vec<PathBuf> = names(&at.join(&dir)).iter().filter(|n| n.ends_with(".dll")).map(|n| at.join(&dir).join(n)).collect();
        all.sort_unstable();
        Some((v, all)).filter(|a| !a.1.is_empty())
    })
}

/// The newest .NET that is installed.
pub fn installed(root: &Path) -> Option<u32> {
    let store = store(root).join("microsoft.netcore.app.ref");
    let homes = sdks(root).into_iter().map(|d| d.join("packs/Microsoft.NETCore.App.Ref")).chain([store]);
    homes.flat_map(|h| names(&h)).filter_map(|v| Version::read(&v)).map(|v| v.parts[0] * 100 + v.parts[1]).max()
}

fn stem(p: &Path) -> Name {
    nm(&p.file_stem().unwrap_or_default().to_string_lossy().to_ascii_lowercase())
}

pub fn stem_of(assembly: &str) -> Name {
    nm(&assembly.to_ascii_lowercase())
}

/// The .NET that `std.cs` is of.
const WRITTEN: u32 = 1000;

/// What all units need, found.
#[derive(Default)]
pub struct Found {
    pub units: Vec<Got>,
    /// Of the same name there is one: the newest that a unit asks for.
    pub libs: Vec<Lib>,
    /// How many of these are what every unit sees: .NET itself. 0 if that was not found.
    pub core: usize,
}

pub fn find(root: &Path, units: &[Needs], kept: &Kept) -> Found {
    let store = store(root);
    let newest = units.iter().filter_map(|u| u.target).filter_map(|t| if let For::Core(v) = t { Some(v) } else { None }).max();
    // Something for .NET Standard alone can be used by the oldest there is.
    let any = units.iter().any(|u| matches!(u.target, Some(For::Core(_) | For::Standard(_))));
    let (version, core) =
        if any { frame("Microsoft.NETCore.App.Ref", newest.unwrap_or(0), root, &store).unwrap_or_default() } else { (0, vec![]) };
    // What is written down of .NET is nearer than one that is older than both.
    let (version, core) = if version < newest.unwrap_or(0).min(WRITTEN) { (0, vec![]) } else { (version, core) };
    let web = units.iter().any(|u| u.web);
    let web = if web && !core.is_empty() { frame("Microsoft.AspNetCore.App.Ref", version, root, &store).map(|w| w.1) } else { None };
    let web_stems: Vec<Name> = web.iter().flatten().map(|p| stem(p)).collect();
    let frame = Frame { version, core: core.iter().map(|p| stem(p)).collect(), web: web_stems };
    let s = Store { root: store, kept, frame };
    let all: Vec<(Vec<Seen>, Got)> = units.par_iter().map(|u| s.unit(root, u)).collect();
    let mut out = Found { core: core.len(), ..Default::default() };
    let own = |p: PathBuf| Lib { stem: stem(&p), path: p, sure: true };
    out.libs = core.into_iter().chain(web.into_iter().flatten()).map(own).collect();
    let taken: FxHashMap<Name, usize> = out.libs.iter().enumerate().map(|(i, l)| (l.stem, i)).collect();
    let mut best: FxHashMap<Name, (Version, Lib, bool)> = FxHashMap::default();
    for Seen { path, version: v, sure, id } in all.iter().flat_map(|a| &a.0) {
        let stem = stem(path);
        // Newer than the .NET that has it as well.
        if taken.contains_key(&stem) && !(*sure && v.parts[0] * 100 > version) {
            continue;
        }
        let new = Lib { path: path.clone(), stem, sure: *sure };
        match best.get_mut(&stem) {
            None => _ = best.insert(stem, (v.clone(), new, false)),
            Some((_, l, mixed)) if l.path == new.path => {
                *mixed |= l.sure != *sure;
                l.sure |= sure;
            }
            // Of one asked for by its number and one that may be meant, the former.
            Some(b) => {
                b.2 |= b.1.sure != *sure || !b.1.sure || !is_alike(id, &b.0, v);
                if b.1.sure == *sure && v.rank() > b.0.rank() || !b.1.sure && *sure {
                    (b.0, b.1) = (v.clone(), new);
                }
            }
        }
    }
    let chosen: FxHashMap<Name, (Version, PathBuf)> = best.iter().map(|(s, b)| (*s, (b.0.clone(), b.1.path.clone()))).collect();
    let (within, rest): (Vec<_>, Vec<_>) = best.into_iter().partition(|(s, _)| taken.contains_key(s));
    within.into_iter().for_each(|(s, (_, l, _))| out.libs[taken[&s]].path = l.path);
    let mut rest: Vec<Lib> = rest.into_iter().map(|(_, (_, l, mixed))| Lib { sure: l.sure && !mixed, ..l }).collect();
    rest.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    for ((seen, mut got), u) in all.into_iter().zip(units) {
        got.known = version > 0 && For::least(&u.targets).is_some_and(|v| v <= version);
        for s in seen {
            // What is read of another version may not be all there is in this one.
            match chosen.get(&stem(&s.path)) {
                Some((v, p)) if *p != s.path && !is_alike(&s.id, v, &s.version) => got.other.push(stem(&s.path)),
                None if s.version.parts[0] * 100 > version => got.lost.push(s.id),
                _ => {}
            }
        }
        out.units.push(got);
    }
    out.libs.extend(rest);
    out
}

/// Does the newer of two versions have what the older has?
fn is_alike(id: &str, a: &Version, b: &Version) -> bool {
    const KEPT: [&str; 3] = ["system.", "microsoft.extensions.", "microsoft.bcl."];
    a.parts[0] == b.parts[0]
        || KEPT.iter().any(|k| id.len() > k.len() && id.is_char_boundary(k.len()) && id[..k.len()].eq_ignore_ascii_case(k))
}

/// An assembly that a unit sees, and the package it is from.
struct Seen {
    path: PathBuf,
    id: Str,
    version: Version,
    sure: bool,
}

/// The .NET that was found, and what is in it.
struct Frame {
    version: u32,
    core: FxHashSet<Name>,
    web: Vec<Name>,
}

struct Store<'k> {
    root: PathBuf,
    frame: Frame,
    kept: &'k Kept,
}

impl Store<'_> {
    fn unit(&self, root: &Path, u: &Needs) -> (Vec<Seen>, Got) {
        let mut got = Got::default();
        let mut dlls = vec![];
        let target = u.target.unwrap_or(For::Core(1000));
        let mut see_web = u.web;
        let restored = self.restored(root, u);
        // Level by level: the nearest says which version it is, and of those the newest.
        let mut done: FxHashSet<String> = FxHashSet::default();
        let mut level: Vec<(Ask, bool)> = u.asks.iter().map(|a| (a.clone(), true)).collect();
        // Is there one that may want others in versions of its own?
        let (mut first, mut doubt) = (true, false);
        while !level.is_empty() && done.len() < 2_000 {
            let mut here: FxHashMap<String, (Ask, bool)> = FxHashMap::default();
            for (a, by) in level.drain(..).filter(|a| !done.contains(&a.0.id)) {
                let newer =
                    |x: &Ask, y: &Ask| least(&x.version).0.map(|v| (v.parts, v.pre)) > least(&y.version).0.map(|v| (v.parts, v.pre));
                match here.get(&a.id) {
                    Some(b) if !newer(&a, &b.0) => {}
                    _ => _ = here.insert(a.id.clone(), (a, by)),
                }
            }
            let mut here: Vec<(Ask, bool)> = here.into_values().collect();
            here.sort_unstable_by(|a, b| a.0.id.cmp(&b.0.id));
            let sure_yet = !doubt;
            for (a, by) in here {
                done.insert(a.id.clone());
                let said: Str = if a.name.is_empty() { a.id.as_str().into() } else { a.name.as_str().into() };
                let version = restored.as_ref().and_then(|r| r.get(&a.id));
                // Many are part of .NET by now.
                let old = |v: &Version| v.parts[0] * 100 <= self.frame.version;
                let within = self.frame.core.contains(&stem_of(&a.id)) || see_web && self.frame.web.contains(&stem_of(&a.id));
                if within && least(&a.version).0.or_else(|| least(u.central.get(&a.id)?).0).is_none_or(|v| old(&v)) {
                    continue;
                }
                let Some((v, sure)) = self.version(&a, version, u.central.get(&a.id)) else {
                    if !is_tool(&a.id) {
                        got.lost.push(said);
                        got.blind = true;
                        doubt = true;
                    }
                    continue;
                };
                // What it is said to need by another version of what needs it is a guess.
                let sure = sure && (by && sure_yet || version.is_some());
                doubt |= !sure;
                let p = self.pack(&a.id, &v, target);
                see_web |= p.web;
                if p.none {
                    got.lost.push(said.clone());
                }
                if first && p.adds && !is_plain(&a.id) {
                    got.adds.push(a.id.as_str().into());
                }
                if first {
                    got.uses.extend(p.uses.iter().cloned());
                }
                if !a.hidden {
                    got.libs.extend(p.dlls.iter().map(|d| stem(d)));
                    dlls.extend(p.dlls.iter().map(|d| Seen { path: d.clone(), id: said.clone(), version: v.clone(), sure }));
                    // What another version has in its spaces is a good guess, and no more.
                    if !sure {
                        got.other.extend(p.dlls.iter().map(|d| stem(d)));
                    }
                    level.extend(p.deps.iter().map(|d| (d.clone(), sure)));
                }
            }
            // What a restore wrote down has those that come with other units too.
            if first && let Some(r) = &restored {
                let more = r.iter().filter(|(id, _)| !done.contains(*id));
                level.extend(more.map(|(id, v)| (Ask { id: id.clone(), version: v.clone(), ..Default::default() }, true)));
            }
            first = false;
        }
        if see_web {
            got.libs.extend(&self.frame.web);
        }
        got.libs.sort_unstable();
        got.libs.dedup();
        (dlls, got)
    }

    /// What a restore made of it: package -> version.
    fn restored(&self, root: &Path, u: &Needs) -> Option<FxHashMap<String, String>> {
        let parsed = |p: PathBuf| serde_json::from_slice::<Assets>(&std::fs::read(p).ok()?).ok();
        // `UseArtifactsOutput` puts them all in one place.
        let at = [u.dir.join("obj/project.assets.json"), root.join("artifacts/obj").join(&u.file).join("project.assets.json")];
        if let Some(a) = at.into_iter().find_map(parsed) {
            let of = |t: &str| For::read(t.split(['/', '-']).next().unwrap_or(""));
            let pick = a.targets.iter().find(|t| of(t.0) == u.target).or(a.targets.iter().next())?;
            let split = |k: &String| k.split_once('/').map(|(a, b)| (a.to_ascii_lowercase(), b.to_owned()));
            return Some(pick.1.keys().filter_map(split).collect());
        }
        let lock: Lock = serde_json::from_slice(&std::fs::read(u.dir.join("packages.lock.json")).ok()?).ok()?;
        let of = |t: &str| For::read(t.split(['/', '-']).next().unwrap_or(""));
        let pick = lock.dependencies.iter().find(|t| of(t.0) == u.target).or(lock.dependencies.iter().next())?;
        Some(pick.1.iter().filter_map(|(k, l)| Some((k.to_ascii_lowercase(), l.resolved.clone()?))).collect())
    }

    /// Which version of a package on this machine is meant, and is that sure?
    fn version(&self, a: &Ask, restored: Option<&String>, central: Option<&String>) -> Option<(Version, bool)> {
        let there = |v: &Version| self.root.join(&a.id).join(&v.text).is_dir();
        if let Some(v) = restored.and_then(|r| Version::read(r)).filter(there) {
            return Some((v, true));
        }
        let said = if a.version.is_empty() { central.map_or("", |c| c) } else { &a.version };
        let (least, start) = least(said);
        if let Some(v) = least.clone().filter(there) {
            return Some((v, true));
        }
        if let Some(v) = central.and_then(|c| self::least(c).0).filter(there) {
            return Some((v, true));
        }
        let all = {
            let mut m = self.kept.versions.lock().expect("versions");
            m.entry(a.id.clone())
                .or_insert_with(|| {
                    let mut all: Vec<Version> = names(&self.root.join(&a.id)).iter().filter_map(|n| Version::read(n)).collect();
                    all.sort_by(|a, b| a.rank().cmp(&b.rank()));
                    all.into()
                })
                .clone()
        };
        if let Some(s) = start {
            return all.iter().rfind(|v| v.text.starts_with(&s)).map(|v| (v.clone(), true));
        }
        // Another of the same kind says most of it.
        match least {
            Some(l) => {
                let near = |v: &&Version| v.parts[0] == l.parts[0];
                let next = all.iter().filter(near).find(|v| v.rank() >= l.rank()).or(all.iter().rfind(|v| near(v)));
                // Even one of another kind says what else comes with it.
                next.or(all.iter().min_by_key(|v| v.parts[0].abs_diff(l.parts[0]))).map(|v| (v.clone(), false))
            }
            None => all.last().map(|v| (v.clone(), false)),
        }
    }

    fn pack(&self, id: &str, v: &Version, target: For) -> Arc<Pack> {
        let dir = self.root.join(id).join(&v.text);
        let slot = self.kept.packs.lock().expect("packages").entry((dir.clone(), target)).or_default().clone();
        slot.get_or_init(|| Arc::new(read(id, &dir, target))).clone()
    }
}

/// Packages that only help to build, or stand for .NET itself.
fn is_tool(id: &str) -> bool {
    const TOOLS: [&str; 10] = [
        "microsoft.sourcelink.",
        "microsoft.net.test.sdk",
        "microsoft.netcore.",
        "microsoft.netframework.referenceassemblies",
        "microsoft.codeanalysis.netanalyzers",
        "netstandard.library",
        "runtime.",
        "stylecop.",
        "coverlet.",
        "minver",
    ];
    TOOLS.iter().any(|p| id.starts_with(p)) || id.ends_with("analyzers")
}

/// Those whose code generators add nothing that anyone has to know of.
fn is_plain(id: &str) -> bool {
    // The last one writes what newer versions of .NET have themselves.
    const PLAIN: [&str; 5] = ["microsoft.extensions.", "microsoft.aspnetcore.", "system.", "xunit.", "polysharp"];
    is_tool(id) || PLAIN.iter().any(|p| id.starts_with(p))
}

/// Is there source text with more than types that newer versions of .NET have themselves?
fn adds_names(dir: &Path, depth: u32) -> bool {
    names(dir).iter().any(|n| {
        let at = dir.join(n);
        if at.is_dir() {
            return depth > 6 || adds_names(&at, depth + 1);
        }
        if !n.ends_with(".cs") && !n.ends_with(".cs.pp") {
            return false;
        }
        let text = std::fs::read_to_string(&at).unwrap_or_default();
        let mut spaces = text.lines().filter_map(|l| l.trim_start().strip_prefix("namespace ")).peekable();
        spaces.peek().is_none() || spaces.any(|s| !s.trim().starts_with("System")) || text.contains("(this ")
    })
}

fn read(id: &str, dir: &Path, target: For) -> Pack {
    let mut p = Pack::default();
    let top = names(dir);
    let has = |n: &str| top.iter().any(|t| t == n);
    for kind in ["ref", "lib"].into_iter().filter(|k| has(k)) {
        let all = names(&dir.join(kind));
        let near = all.iter().filter_map(|n| Some((target.takes(For::read(n)?)?, n))).max();
        let at = match near {
            Some((_, n)) => dir.join(kind).join(n),
            None if all.iter().any(|n| n.ends_with(".dll")) => dir.join(kind),
            None => {
                p.none |= kind == "lib";
                continue;
            }
        };
        p.dlls = names(&at).into_iter().filter(|n| n.ends_with(".dll")).map(|n| at.join(n)).collect();
        p.dlls.sort_unstable();
        p.none = false;
        break;
    }
    p.adds = has("contentFiles") && ["cs", "any"].iter().any(|l| adds_names(&dir.join("contentFiles").join(l), 0));
    if has("analyzers") {
        let at = |d: &str| dir.join("analyzers/dotnet").join(d);
        let mut dlls: Vec<PathBuf> = vec![];
        for d in [at(""), at("cs")].into_iter().chain(names(&at("")).iter().filter(|n| n.starts_with("roslyn")).map(|n| at(n).join("cs"))) {
            dlls.extend(names(&d).iter().filter(|n| n.ends_with(".dll")).map(|n| d.join(n)));
        }
        p.adds |= !is_plain(id) && dlls.iter().any(|d| Dll::open(d).is_none_or(|d| d.is_generator()));
    }
    for b in ["build", "buildTransitive", "buildMultiTargeting"].into_iter().filter(|b| has(b)) {
        let mut dirs = vec![dir.join(b)];
        let near = names(&dirs[0]).into_iter().filter_map(|n| Some((target.takes(For::read(&n)?)?, n))).max();
        dirs.extend(near.map(|n| dir.join(b).join(n.1)));
        for f in dirs.iter().flat_map(|d| names(d).into_iter().map(|n| d.join(n))) {
            if !f.extension().is_some_and(|e| e == "props" || e == "targets") {
                continue;
            }
            let text = std::fs::read_to_string(&f).unwrap_or_default();
            if !text.contains("<Using ") && !text.contains("<Compile ") && !text.contains("<Reference ") {
                continue;
            }
            for t in tags(&text) {
                p.adds |= t.name == "Compile" && t.get("Include").is_some();
                // Some have an assembly next to what is done with it.
                if t.name == "Reference"
                    && let Some(d) = t.get("Include").and_then(|i| Some(f.parent()?.join(i.split(',').next()?.to_owned() + ".dll")))
                    && !p.dlls.iter().any(|o| o.file_name() == d.file_name())
                    && d.is_file()
                {
                    p.dlls.push(d);
                }
                if t.name == "Using" {
                    p.uses.extend(t.get("Include").filter(|i| !i.contains('$')).map(Str::from));
                }
            }
        }
    }
    let Ok(text) = std::fs::read_to_string(dir.join(format!("{id}.nuspec"))) else { return p };
    // Of the groups for one version each, the nearest; what is in none is for all.
    let (mut groups, mut inside): (Vec<(Option<For>, Vec<Ask>)>, bool) = (vec![(None, vec![])], false);
    for t in tags(&text) {
        match t.name {
            "dependencies" | "frameworkReferences" => inside = t.name == "dependencies" && !t.ends && !t.alone,
            "group" if !t.ends && inside => groups.push((t.get("targetFramework").and_then(For::read), vec![])),
            "frameworkReference" => p.web |= t.get("name").is_some_and(|n| n == "Microsoft.AspNetCore.App"),
            "dependency" if inside && !t.ends => {
                let Some(id) = t.get("id") else { continue };
                let cut = |a: &str, w: &str| t.get(a).is_some_and(|v| v.split([',', ';']).any(|x| x.trim().eq_ignore_ascii_case(w)));
                let hidden = cut("exclude", "compile") || cut("exclude", "all");
                let ask = Ask { id: id.to_ascii_lowercase(), name: id.into(), version: t.get("version").unwrap_or("").into(), hidden };
                groups.last_mut().expect("one at least").1.push(ask);
            }
            _ => {}
        }
    }
    let near = groups.iter().filter_map(|g| Some((target.takes(g.0?)?, g))).max_by_key(|g| g.0).map(|g| g.1.1.clone());
    p.deps = near.unwrap_or_else(|| groups.swap_remove(0).1);
    p
}

type Any = serde::de::IgnoredAny;

#[derive(serde::Deserialize)]
struct Assets {
    targets: std::collections::BTreeMap<String, std::collections::BTreeMap<String, Any>>,
}

#[derive(serde::Deserialize)]
struct Global {
    sdk: Option<Sdk>,
}

#[derive(serde::Deserialize)]
struct Sdk {
    paths: Option<Vec<String>>,
}

#[derive(serde::Deserialize)]
struct Lock {
    dependencies: std::collections::BTreeMap<String, std::collections::BTreeMap<String, Locked>>,
}

#[derive(serde::Deserialize)]
struct Locked {
    resolved: Option<String>,
}
