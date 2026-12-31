//! What C# has and Java does not: types in several parts, functions added to types
//! that are there already, names that depend on the unit a file is compiled in,
//! values that are taken apart, waited for, or may be missing.

use super::*;
use crate::nom::csharp::{LIST, ROOT};

/// The types and added functions of the .NET libraries by space: `space|types|functions`.
/// Written by `bench/csharp`.
static LISTED: std::sync::LazyLock<FxHashMap<u64, FxHashSet<Name>>> = std::sync::LazyLock::new(|| {
    let row = |l: &'static str| {
        let (space, rest) = l.split_once('|')?;
        Some((key(&parts(space)), rest.split(['|', ' ']).filter(|w| !w.is_empty()).map(name).collect()))
    };
    include_str!("../std_cs.txt").lines().filter_map(row).collect()
});

/// The paths that lead to these.
static LEADING: std::sync::LazyLock<FxHashSet<u64>> = std::sync::LazyLock::new(|| {
    let path = |l: &'static str| parts(l.split('|').next().unwrap_or(""));
    include_str!("../std_cs.txt").lines().map(path).flat_map(|p| (1..=p.len()).map(move |k| key(&p[..k]))).collect()
});

/// Of each type in `std.cs`, the members it has besides, or in more ways, and what else it is: `space.type`arity|names`.
static MEMBERS: std::sync::LazyLock<FxHashMap<u64, FxHashSet<Name>>> = std::sync::LazyLock::new(|| {
    let row = |l: &'static str| l.split_once('|').map(|(t, all)| (key(&parts(t)), all.split(' ').map(name).collect()));
    include_str!("../std_members.txt").lines().filter_map(row).collect()
});

/// Packages in much use that add nothing to the spaces of .NET.
static APART: std::sync::LazyLock<FxHashSet<u64>> = std::sync::LazyLock::new(|| {
    let all = "xunit xunit.v3 xunit.assert xunit.core xunit.abstractions xunit.runner.visualstudio xunit.analyzers NUnit \
NUnit3TestAdapter NUnit.Analyzers MSTest MSTest.TestFramework MSTest.TestAdapter Microsoft.NET.Test.Sdk coverlet.collector \
coverlet.msbuild Shouldly FluentAssertions AwesomeAssertions Moq NSubstitute FakeItEasy AutoFixture Bogus Verify.Xunit \
BenchmarkDotNet Newtonsoft.Json MinVer GitVersion.MsBuild Nerdbank.GitVersioning Microsoft.SourceLink.GitHub PolySharp Nullable \
IsExternalInit Microsoft.NETFramework.ReferenceAssemblies StyleCop.Analyzers SonarAnalyzer.CSharp Roslynator.Analyzers \
JetBrains.Annotations Microsoft.CodeAnalysis.NetAnalyzers Microsoft.CodeAnalysis.PublicApiAnalyzers";
    all.split(' ').map(|p| key(&parts(p))).collect()
});

const NONE: u32 = u32::MAX;

/// Packages whose names every file sees, without a word about it.
const ADDING: [&str; 5] = ["Aspire.", "MSTest", "Microsoft.Maui", "Avalonia", "Uno."];

/// Words that are more than a name in some places, not all of which are understood.
const HALF: [&str; 10] = ["and", "or", "not", "field", "value", "async", "await", "when", "var", "with"];

#[derive(Default)]
pub struct More {
    /// The part that stands for all of a type, by its other parts.
    whole: FxHashMap<Id, Id>,
    parts: FxHashMap<Id, Vec<Id>>,
    twins: FxHashSet<Id>,
    /// Types only their own unit sees, unless it says otherwise.
    inner: FxHashSet<Id>,
    /// Types in parts of which one alone is here, or read from a file that was not understood.
    lone: FxHashSet<Id>,
    /// Types with an `implicit operator`.
    casts: FxHashSet<Id>,
    /// Functions called as members of a type that is there already, and the space they are in.
    added: FxHashMap<Name, Vec<(Id, u64)>>,
    /// The unit of each file.
    unit_of: Vec<u32>,
    units: Vec<At>,
    /// Paths that lead to a space of the project.
    own_ways: FxHashSet<u64>,
    /// What library types have besides what is written down.
    has: FxHashMap<Id, &'static FxHashSet<Name>>,
    /// Of each file that stands for a type of an assembly, that assembly.
    from: Vec<Option<Name>>,
    /// The types whose whole names more than one assembly has, but for the last.
    pub doubles: FxHashMap<u64, Vec<Id>>,
}

#[derive(Default)]
struct At {
    dir: Str,
    name: Str,
    /// The units it sees; `None`: any.
    sees: Option<FxHashSet<u32>>,
    /// Folders of no unit whose files it takes in.
    guests: Vec<Str>,
    common: Vec<(u32, Import)>,
    /// The packages it and those it sees use, and the parts of their names.
    said: Vec<Str>,
    /// All those it asks for by name.
    named: Vec<Str>,
    /// Of those, the ones of which it is not known what they have.
    packages: Vec<Vec<Name>>,
    old: bool,
    also: bool,
    loose: bool,
    /// What it is compiled with was read, and has all of .NET.
    read: bool,
    known: bool,
    /// Nor is what some of those packages bring with them.
    blind: bool,
    /// Spaces of which another version was read, each with its first name.
    vague: FxHashMap<u64, Name>,
    /// The assemblies it sees, besides .NET itself.
    libs: FxHashSet<Name>,
    /// Packages that add something to it alone.
    adds: Vec<Str>,
    /// Tools write some of its spaces.
    written: bool,
    sets: FxHashSet<Name>,
    /// Each word of those, as a space may be called.
    roots: FxHashSet<Name>,
}

/// What a file sees from one of its spaces.
pub struct View {
    /// From the inside.
    levels: Vec<Level>,
}

/// A way to call something that takes what is passed.
struct Can {
    way: Way,
    /// The type of the place of each argument, with that of the object last.
    takes: Vec<V>,
    unsure: bool,
    /// It takes something of which only the name is known, as it takes anything there.
    trivial: bool,
    /// Between two that take the same: is it for any type, does it take any number, is
    /// something left out, how much of it goes by a type parameter?
    last: (bool, bool, usize, bool, usize),
    level: usize,
}

/// Is `dir` a place like `src/**/Do*`?
fn is_like(dir: &str, like: &str) -> bool {
    fn word(w: &str, like: &str) -> bool {
        match like.split_once('*') {
            None => w == like,
            Some((head, tail)) => w.strip_prefix(head).is_some_and(|w| (0..=w.len()).any(|i| w.is_char_boundary(i) && word(&w[i..], tail))),
        }
    }
    fn all(dir: &[&str], like: &[&str]) -> bool {
        match (like, dir) {
            ([], _) => dir.is_empty(),
            (["**", rest @ ..], _) => (0..=dir.len()).any(|i| all(&dir[i..], rest)),
            ([l, rest @ ..], [d, more @ ..]) => word(d, l) && all(more, rest),
            _ => false,
        }
    }
    let of = |s: &str| s.split('/').filter(|p| !p.is_empty()).map(str::to_owned).collect::<Vec<_>>();
    let (dir, like) = (of(dir), of(like));
    all(&dir.iter().map(|s| &**s).collect::<Vec<_>>(), &like.iter().map(|s| &**s).collect::<Vec<_>>())
}

/// How often a type parameter of a function is in it.
fn holes(v: &V) -> usize {
    match v {
        V::Param(Own::F(_), _) => 1,
        V::Inst(_, a) | V::Any(a) | V::All(a) | V::Tuple(a, _) => a.iter().map(holes).sum(),
        V::Array(e) => holes(e),
        _ => 0,
    }
}

#[derive(Default)]
struct Level {
    path: Vec<Name>,
    /// Spaces it takes everything from: which, and whether all of them is known.
    stars: Vec<(u64, bool)>,
    statics: Vec<Id>,
    /// Something else may be there.
    open: bool,
    /// Something else may be there that is called without its type.
    open_static: bool,
    alias: Vec<(Name, Vec<Name>, Option<Id>)>,
}

impl More {
    pub fn new(w: &World) -> More {
        let cast = name("op_Implicit");
        let mut m = More::default();
        let noms = || w.files.iter().enumerate().filter_map(|(i, f)| Some((i as u32, nom(f)?))).filter(|(_, n)| n.lang == w.lang);
        // Two project files in one folder share its files.
        let mut dirs: Vec<(&Str, u32)> = vec![];
        let mut drops: Vec<Str> = vec![];
        for (i, n) in noms() {
            let Some(u) = &n.unit else { continue };
            let at = dirs.iter().position(|d| d.0 == &u.dir).unwrap_or_else(|| {
                dirs.push((&u.dir, i));
                m.units.push(At { dir: u.dir.clone(), name: u.name.clone(), sees: Some(FxHashSet::default()), ..Default::default() });
                dirs.len() - 1
            });
            let to = &mut m.units[at];
            to.common.extend(n.common.iter().map(|c| (i, c.clone())));
            let short: Vec<Str> = if u.read { u.lost.iter().chain(&u.adds).cloned().collect() } else { u.packages.clone() };
            to.said.extend(if u.read { u.lost.iter().cloned() } else { u.packages.iter().cloned() });
            to.old |= u.old;
            to.also |= u.also;
            (to.read, to.known) = (u.read, u.known);
            to.blind |= u.blind;
            to.vague.extend(u.vague.iter().copied());
            to.libs.extend(&u.libs);
            to.adds.extend(u.adds.iter().cloned());
            to.named.extend(u.packages.iter().cloned());
            let adding =
                |p: &Str| ADDING.iter().any(|a| p.len() >= a.len() && p.is_char_boundary(a.len()) && p[..a.len()].eq_ignore_ascii_case(a));
            to.loose |= u.loose || short.iter().any(adding);
            to.sets.extend(u.sets.iter().copied());
            let web = |p: &Str| p.starts_with("Grpc.") || p.starts_with("Microsoft.AspNetCore.Components") || p.starts_with("Refit");
            to.written |= u.loose
                || u.packages.iter().any(web)
                || !n.common.is_empty() && n.common.iter().any(|c| &*c.path == "Microsoft.AspNetCore.Builder");
            drops.extend(u.drops.iter().cloned());
        }
        let under = |dir: &str, path: &str| dir.is_empty() || path.strip_prefix(dir).is_some_and(|r| r.starts_with('/') || r.is_empty());
        let unit = |units: &[At], path: &str| {
            if drops.iter().any(|d| path == &**d || under(d, path)) {
                return NONE;
            }
            let all = units.iter().enumerate().filter(|(_, u)| under(&u.dir, path));
            all.max_by_key(|(_, u)| u.dir.len()).map_or(NONE, |(i, _)| i as u32)
        };
        for (_, n) in noms() {
            let Some(u) = &n.unit else { continue };
            let me = unit(&m.units, &u.dir) as usize;
            match &u.sees {
                None => m.units[me].sees = None,
                Some(all) => {
                    let (like, all): (Vec<&Str>, Vec<&Str>) = all.iter().partition(|d| d.contains('*'));
                    let like: Vec<u32> =
                        (0..m.units.len() as u32).filter(|i| like.iter().any(|d| is_like(&m.units[*i as usize].dir, d))).collect();
                    let guests: Vec<Str> = all.iter().filter(|d| unit(&m.units, d) == NONE).map(|d| (*d).clone()).collect();
                    m.units[me].guests.extend(guests);
                    let all: Vec<u32> = all.iter().map(|d| unit(&m.units, d)).filter(|u| *u != NONE).collect();
                    if let Some(s) = &mut m.units[me].sees {
                        s.extend(all);
                        s.extend(like);
                        s.insert(me as u32);
                    }
                }
            }
        }
        // A package may be made of a unit of this very project.
        let made: FxHashMap<Str, u32> = m.units.iter().enumerate().map(|(i, u)| (u.name.clone(), i as u32)).collect();
        for u in &mut m.units {
            let own = u.named.iter().filter_map(|p| made.get(p));
            if let Some(s) = &mut u.sees {
                s.extend(own);
            }
        }
        // What is seen there is seen from here.
        for _ in 0..m.units.len().min(12) {
            let was: Vec<Option<FxHashSet<u32>>> = m.units.iter().map(|u| u.sees.clone()).collect();
            let mut more = false;
            for u in &mut m.units {
                let Some(s) = &mut u.sees else { continue };
                let before = s.len();
                let further: Vec<u32> = s.iter().filter_map(|x| was[*x as usize].as_ref()).flatten().copied().collect();
                s.extend(further);
                more |= s.len() > before;
            }
            if !more {
                break;
            }
        }
        let named: FxHashMap<String, Str> =
            m.units.iter().flat_map(|u| &u.named).map(|p| (p.trim_end_matches('@').to_ascii_lowercase(), p.clone())).collect();
        for i in 0..m.units.len() {
            let from: Vec<u32> = m.units[i].sees.iter().flatten().copied().chain([i as u32]).collect();
            let all: FxHashSet<Str> = from
                .iter()
                .map(|u| &m.units[*u as usize])
                .flat_map(|u| u.said.iter().filter(|p| u.read || !made.contains_key(*p)).cloned())
                .collect();
            let own = &m.units[i].adds;
            // They are compared with spaces, however they are written.
            let words = |p: &Str| -> Vec<Vec<Name>> {
                let p = p.trim_end_matches('@');
                let was = named.get(&p.to_ascii_lowercase()).map_or(p, |n| n.trim_end_matches('@'));
                vec![parts(was)]
            };
            m.units[i].packages = all.iter().chain(own).flat_map(words).collect();
            let libs: FxHashSet<Name> = from.iter().flat_map(|u| &m.units[*u as usize].libs).copied().collect();
            m.units[i].libs = libs;
            let vague = from.iter().flat_map(|u| m.units[*u as usize].vague.iter().map(|(k, n)| (*k, *n))).collect();
            m.units[i].vague = vague;
            m.units[i].blind = from.iter().any(|u| m.units[*u as usize].blind);
            let all: FxHashSet<Str> = from.iter().flat_map(|u| m.units[*u as usize].named.iter().cloned()).collect();
            m.units[i].roots = all
                .iter()
                .flat_map(|p| p.trim_end_matches('@').split('.'))
                .flat_map(|w| [name(w), name(&(w[..1].to_uppercase() + &w[1..]))])
                .collect();
        }
        let of = |f: &File| if nom(f).is_some_and(|n| n.unit.is_none()) { unit(&m.units, &f.path) } else { NONE };
        m.unit_of = w.files.iter().enumerate().map(|(i, f)| if i < w.own { of(f) } else { NONE }).collect();
        m.from = w.files.iter().map(|f| nom(f)?.made.map(|m| m.from)).collect();

        let mut groups: FxHashMap<(u32, u64), Vec<Id>> = FxHashMap::default();
        for (i, n) in noms() {
            let mine = (i as usize) < w.own;
            for s in &n.spaces {
                let path = parts(&s.path);
                if mine && !path.is_empty() {
                    (1..=path.len()).for_each(|k| _ = m.own_ways.insert(key(&path[..k])));
                }
            }
            let to = m.unit_of[i as usize];
            for c in n.common.iter().filter(|_| mine && to != NONE) {
                m.units[to as usize].common.push((i, c.clone()));
            }
            // The name of a type with those of all it is in.
            let full = |ty: &Type| {
                let mut path = vec![ty.name];
                let mut at = n.scopes[ty.scope as usize];
                while let Some(o) = at.ty {
                    path.push(n.types[o as usize].name);
                    at = n.scopes[n.types[o as usize].scope as usize];
                }
                path.reverse();
                [parts(&n.spaces[at.space as usize].path), path].concat()
            };
            // The unit sets a symbol that was taken as not set.
            let misread = n.dim.iter().any(|d| !d.3 && m.units.get(to as usize).is_some_and(|u| u.sets.contains(&d.2)));
            for (t, ty) in n.types.iter().enumerate() {
                let id = (i, t as Ix);
                if ty.members.iter().any(|m| m.name == cast) {
                    m.casts.insert(id);
                }
                if mine && (n.broken || misread) {
                    m.lone.insert(id);
                }
                if mine && ty.inner {
                    m.inner.insert(id);
                }
                if mine && !ty.partial {
                } else if mine {
                    groups.entry((to, key(&full(ty)))).or_default().push(id);
                } else if let Some(all) = MEMBERS.get(&key(&full(ty))) {
                    m.has.insert(id, all);
                }
            }
            for f in &n.added {
                let space = n.scopes[n.funs[*f as usize].scope as usize].space;
                let at = key(&parts(&n.spaces[space as usize].path));
                m.added.entry(n.funs[*f as usize].name).or_default().push(((i, *f), at));
            }
        }
        m.lone.extend(groups.values().filter(|g| g.len() == 1).map(|g| g[0]));
        for (_, all) in groups.into_iter().filter(|g| g.1.len() > 1) {
            all.iter().skip(1).for_each(|p| _ = m.whole.insert(*p, all[0]));
            if !all.iter().all(|p| m.inner.contains(p)) {
                all.iter().for_each(|p| _ = m.inner.remove(p));
            }
            m.parts.insert(all[0], all);
        }
        m
    }

    /// Is it of an assembly that not every unit sees?
    pub fn is_from(&self, f: u32) -> bool {
        matches!(self.from.get(f as usize), Some(Some(l)) if *l != 0)
    }

    /// The type that file `f` of an assembly means by a name: its own, if others have one too.
    pub fn beside(&self, f: u32, key: u64, t: Id) -> Id {
        let from = |f: u32| self.from.get(f as usize).copied().flatten();
        let own = |t: &&Id| from(t.0).is_some() && from(t.0) == from(f);
        self.doubles.get(&key).filter(|_| !own(&&t)).and_then(|all| all.iter().find(own)).copied().unwrap_or(t)
    }

    /// The part of a type that stands for all of it.
    pub fn whole(&self, t: Id) -> Id {
        self.whole.get(&t).copied().unwrap_or(t)
    }

    /// Notes the types several units have under one name.
    pub fn note_twins<'a>(&mut self, all: impl Iterator<Item = &'a Vec<Id>>) {
        let unit = |t: &Id| self.unit_of.get(t.0 as usize).copied().unwrap_or(NONE);
        let twins = all.filter(|a| a.iter().any(|t| unit(t) != NONE && unit(t) != unit(&a[0]))).flatten();
        self.twins = twins.map(|t| self.whole(*t)).collect();
    }

    /// Seen from `f`, may another unit's type be the one meant by the name of `t`? Which one it is, is not
    /// always known: one may be kept to its unit.
    pub fn is_twin(&self, f: u32, t: Id) -> bool {
        self.twins.contains(&t) && self.unit_of.get(t.0 as usize) != self.unit_of.get(f as usize)
    }

    /// Of a type in several parts, all of them, itself first.
    pub fn parts(&self, t: Id) -> Option<&[Id]> {
        self.parts.get(&t).map(|p| &p[..])
    }

    /// Of several declarations of one name, that which file `f` means: of its own unit, or of one it sees.
    pub fn nearest(&self, f: u32, all: &[Id]) -> Option<Id> {
        let me = self.unit_of.get(f as usize).copied().unwrap_or(NONE);
        let rank = |t: &Id| {
            let there = self.unit_of.get(t.0 as usize).copied().unwrap_or(NONE);
            match self.units.get(me as usize) {
                _ if there == me && me != NONE => Some(3),
                Some(u) if u.read && matches!(self.from.get(t.0 as usize), Some(Some(l)) if *l != 0 && !u.libs.contains(l)) => None,
                _ if there == NONE => Some(1),
                Some(At { sees: Some(s), .. }) if self.inner.contains(t) => s.contains(&there).then_some(0),
                Some(At { sees: Some(s), .. }) => s.contains(&there).then_some(2),
                // One that sees this one is not seen by it.
                Some(_) if self.units.get(there as usize).is_some_and(|u| u.sees.as_ref().is_some_and(|s| s.contains(&me))) => None,
                _ => Some(2),
            }
        };
        // What a unit keeps to itself is mostly shown to its tests.
        let name = |u: u32| self.units.get(u as usize).map_or("", |u| &u.name);
        let of_mine = |t: &Id| {
            let there = name(self.unit_of.get(t.0 as usize).copied().unwrap_or(NONE));
            name(me).strip_prefix(there).filter(|r| r.starts_with('.')).map_or(0, |_| there.len())
        };
        all.iter().filter_map(|t| Some((rank(t)?, of_mine(t), std::cmp::Reverse(*t), *t))).max().map(|t| t.3)
    }
}

impl<'w, 'g> Eval<'w, 'g> {
    // ── What is seen from where ───────────────────────────────────────────

    /// Notes what `check` needs to tell what an edit took away, where nothing is sure by itself.
    pub fn note(&mut self, f: u32, i: u32, what: R, found: &Found, out: &mut Links) {
        let n = self.w.nom(f);
        let own = self.w.own as u32;
        let alone = |t: Ix| match &n.tys[t as usize] {
            T::Path(p, _, s) if p.len() == 1 => Some((p[0], *s)),
            _ => None,
        };
        let name = match what {
            R::Ty(t, _) => alone(t),
            R::New(e) => match &n.exs[e as usize] {
                E::New(t, _) => match n.tys[*t as usize] {
                    T::Or(a, _) => alone(a),
                    _ => alone(*t),
                },
                _ => None,
            },
            R::Ex(e) => {
                if let E::Name(n, s) = n.exs[e as usize] {
                    Some((n, s))
                } else {
                    None
                }
            }
            _ => None,
        };
        let added = |s: &Self, h: &Hit| matches!(h.what, What::Fun(g) if s.fun((h.file, g)).on.is_some());
        let given = match name {
            Some((n, s)) if found.hits.is_empty() => self.is_listed(f, self.w.nom(f).scopes[s as usize].space, n),
            Some(_) => found.hits.iter().all(|h| h.file >= own),
            // One that is still there may not be found only for what it is called on.
            None if found.hits.is_empty() => match what {
                R::Call(e) => match n.exs[e as usize] {
                    E::Call(c, ..) => match n.exs[c as usize] {
                        // Nor may one called on what is not known any more.
                        E::Member(o, _) if self.ex(f, o) == V::Unknown => true,
                        E::Member(_, n) => (0..self.w.nom(f).spaces.len() as u32).any(|s| self.is_listed(f, s, n)),
                        _ => false,
                    },
                    _ => false,
                },
                _ => false,
            },
            None => found.hits.iter().all(|h| h.file >= own && added(self, h)),
        };
        if given {
            out.given.push((f, i));
        }
        if let R::Call(e) = what
            && found.hits.is_empty()
            && found.unknown
        {
            let hits: Vec<Hit> =
                self.ways(f, e).0.into_iter().map(|((file, i), env)| Hit { file, what: What::Fun(i), env, private: false }).collect();
            let mut said = Links::default();
            self.doubting = true;
            self.misfit(f, i, e, &Found { hits, ..Default::default() }, &mut said);
            self.doubting = false;
            out.doubts.extend(said.misfits);
        }
    }

    /// May `t` itself have an `n` that is not written down?
    pub fn may_have(&self, t: Id, n: Name) -> bool {
        let more = &self.w.more;
        let old =
            || more.unit_of.get(self.f as usize).and_then(|u| more.units.get(*u as usize)).is_some_and(|u| u.old || u.read && !u.known);
        // What it has now is not all it once had.
        if more.from.get(t.0 as usize) == Some(&Some(0)) && old() {
            return true;
        }
        (self.typ(t).open || more.lone.contains(&t)) && more.has.get(&t).is_none_or(|all| all.contains(&n) || old())
    }

    /// Is function `i` of a type that may have others by its name?
    pub fn is_one_of_more(&self, i: Id) -> bool {
        let t = self.w.nom(i.0).scopes[self.fun(i).scope as usize].ty;
        let lone = |t| self.w.more.lone.contains(&self.w.more.whole((i.0, t)));
        t.is_some_and(|t| lone(t) || self.w.nom(i.0).made.is_some() && self.may_have((i.0, t), self.fun(i).name))
    }

    /// Is all that is not known of what a class is based on interfaces, which add nothing to call it by?
    pub fn lacks_only_faces(&mut self, up: &Kin) -> bool {
        up.0.iter().all(|(s, _)| {
            let n = self.w.nom(s.0);
            let ty = &n.types[s.1 as usize];
            ty.bases.iter().all(|b| {
                let face = |t: Ix| match &n.tys[t as usize] {
                    T::Path(p, ..) => p.last().and_then(|p| n.words.get(p)).is_some_and(|w| {
                        let mut c = w.chars();
                        c.next() == Some('I') && c.next().is_some_and(char::is_uppercase) && w.contains(char::is_lowercase)
                    }),
                    _ => false,
                };
                matches!(self.ty(s.0, *b), V::Inst(b, _) if !self.w.more.is_twin(s.0, b)) || ty.sort != Sort::Interface && face(*b)
            })
        })
    }

    /// May library type `t` be a `p` in a way that is not written down?
    pub fn may_be(&self, t: Id, p: Id) -> bool {
        !self.w.lang.extends() || self.w.more.has.get(&t).is_none_or(|all| all.contains(&self.typ(p).name))
    }

    /// The type of `v` with its type arguments.
    pub fn say_all(&self, v: &V) -> Option<String> {
        let V::Inst(_, a) = v else { return self.say(v) };
        let of: Option<Vec<String>> = a.iter().map(|v| self.say_all(v)).collect();
        Some(format!("{}<{}>", self.say(v)?, of?.join(", ")))
    }

    /// Is all known of what space `at`, going by `path`, holds?
    fn is_known(&self, u: Option<&At>, at: u64, path: &[Name]) -> bool {
        // A package of which not all is known may have types in a space called like it, or like many.
        if let Some(u) = u.filter(|u| u.known && self.w.spaces.contains_key(&at)) {
            let clear = |p: &Vec<Name>| !p.iter().zip(path).all(|(a, b)| a == b);
            // Where packages share a space, what is not known of one may be there.
            let shared = path.first().is_some_and(|n| *n != name("System"));
            let known = |p: &Vec<Name>| APART.contains(&key(p)) || p.first() != path.first();
            let unseen = shared && u.blind && !self.w.more.own_ways.contains(&at);
            return !unseen && !u.vague.contains_key(&at) && u.packages.iter().all(|p| clear(p) && (!shared || known(p)));
        }
        if LISTED.contains_key(&at) {
            // Many packages put `services.AddThis()` where .NET has its own.
            let known = |p: &Vec<Name>| LEADING.contains(&key(p)) || APART.contains(&key(p));
            return path.first() != Some(&name("Microsoft")) || u.is_some_and(|u| u.packages.iter().all(known));
        }
        // Some of what older versions of .NET had is not listed.
        if path.len() > 1 && LEADING.contains(&key(&path[..1])) && !self.w.more.own_ways.contains(&at) {
            return false;
        }
        // A package may have types in a space called like it.
        let of_package = |p: &Vec<Name>| p.iter().zip(path).all(|(a, b)| a == b);
        if u.is_some_and(|u| u.packages.iter().any(of_package)) {
            return false;
        }
        // `MongoDB.Bson` may come with `MongoDB.Driver`, though something here is in `MongoDB` too.
        let near = u.is_some_and(|u| u.blind && u.packages.iter().any(|p| p.first() == path.first()));
        self.w.more.own_ways.contains(&at) || !near && path.first().is_some_and(|n| self.w.more.own_ways.contains(&key(&[*n])))
    }

    /// Was all of .NET read from what is installed, for the unit of `f`?
    fn is_read(&self, f: u32) -> bool {
        self.unit_for(f).map_or(self.w.more.units.iter().any(|u| u.known), |u| u.known)
    }

    /// The unit that compiles file `f`.
    fn unit_for(&self, f: u32) -> Option<&'w At> {
        let more = &self.w.more;
        // One that units take in from a folder of none.
        let guest = || {
            let dir = self.w.files[f as usize].path.rsplit_once('/')?.0;
            more.units.iter().find(|u| u.guests.iter().any(|d| dir == &**d))
        };
        more.unit_of.get(f as usize).and_then(|u| more.units.get(*u as usize)).or_else(guest)
    }

    fn view(&mut self, f: u32, space: Ix) -> Rc<View> {
        if let Some(v) = self.views.get(&(f, space)) {
            return v.clone();
        }
        let n = self.w.nom(f);
        let more = &self.w.more;
        let unit = if (f as usize) < self.w.own { self.unit_for(f) } else { None };
        let mut levels = vec![];
        let mut at = Some(space);
        while let Some(s) = at {
            let sp = &n.spaces[s as usize];
            let mut path = parts(&sp.path);
            let outer = sp.up.map_or(0, |u| parts(&n.spaces[u as usize].path).len());
            let mut first = true;
            loop {
                let mut l = Level { path: path.clone(), ..Default::default() };
                l.open = !path.is_empty()
                    && !LEADING.contains(&key(&path))
                    && unit.is_some_and(|u| {
                        u.vague.contains_key(&key(&path)) || u.packages.iter().any(|p| p.iter().zip(&path).all(|(a, b)| a == b))
                    });
                // Who compiles a file of no unit is not known, nor what else it sees.
                if path.is_empty() && (f as usize) < self.w.own && unit.map_or(!more.units.is_empty(), |u| u.loose) {
                    l.stars.push((0, false));
                    l.open_static = true;
                }
                if std::mem::take(&mut first) {
                    let common = unit.into_iter().flat_map(|u| &u.common).filter(|_| path.is_empty()).map(|(_, i)| i);
                    for im in sp.imports.iter().chain(common) {
                        self.bring(f, unit, &path, im, &mut l);
                    }
                }
                levels.push(l);
                if path.pop().is_none() || path.len() < outer || path.len() == outer && sp.up.is_some() {
                    break;
                }
            }
            at = sp.up;
        }
        let v = Rc::new(View { levels });
        self.views.insert((f, space), v.clone());
        v
    }

    /// Notes what `im`, written in the space `inside`, brings.
    fn bring(&mut self, f: u32, unit: Option<&At>, inside: &[Name], im: &Import, l: &mut Level) {
        let (said, inside) = im.path.strip_prefix(ROOT).map_or((parts(&im.path), inside), |p| (parts(p), &[]));
        // It may be said from where it stands: `using Inner;` in `namespace Outer`.
        let ways: Vec<Vec<Name>> = (0..=inside.len()).rev().map(|k| [&inside[..k], &said[..]].concat()).collect();
        let ty = |s: &mut Self| ways.iter().find_map(|p| s.at_path(f, p));
        match im.name {
            Some(n) => {
                let t = ty(self);
                let path = ways.iter().find(|p| self.w.ways.contains(&key(p))).unwrap_or(&said).clone();
                l.alias.push((n, path, t));
            }
            None if im.members => match ty(self) {
                Some(t) => l.statics.push(t),
                None => (l.open, l.open_static) = (true, true),
            },
            None => {
                let path = ways.iter().find(|p| self.w.ways.contains(&key(p))).unwrap_or(&said);
                let k = key(path);
                l.stars.push((k, self.is_known(unit, k, path)));
            }
        }
    }

    /// May something from outside called `n`, of which nothing is known, be seen from there?
    pub fn may_bring(&mut self, f: u32, space: Ix, n: Name) -> bool {
        if !self.w.lang.extends() {
            return false;
        }
        let v = self.view(f, space);
        let whole = self.is_read(f);
        // It may be in an assembly that is not known to be seen here.
        let there = |k: u64| whole && self.w.spaces.get(&k).is_some_and(|s| s.types.contains_key(&n));
        let listed = |k: u64| if whole { there(k) } else { LISTED.get(&k).is_some_and(|l| l.contains(&n)) };
        v.levels.iter().any(|l| l.open || listed(key(&l.path)) || l.stars.iter().any(|(k, known)| !known || listed(*k)))
    }

    /// Is there an `n` in a space of the library seen from there?
    fn is_listed(&mut self, f: u32, space: Ix, n: Name) -> bool {
        if self.is_read(f) {
            return false;
        }
        let listed = |k: u64| LISTED.get(&k).is_some_and(|l| l.contains(&n));
        self.view(f, space).levels.iter().any(|l| listed(key(&l.path)) || l.stars.iter().any(|s| listed(s.0)))
    }

    /// Is `t` in another unit, and not known to be seen by that of `f`?
    fn is_far(&self, f: u32, t: Id) -> bool {
        let of = |f: u32| self.w.more.unit_of.get(f as usize).copied().filter(|u| *u != NONE);
        of(t.0).is_some_and(|u| {
            of(f).is_some_and(|me| me != u && self.w.more.units[me as usize].sees.as_ref().is_none_or(|s| !s.contains(&u)))
        })
    }

    /// Type `n`, going by the spaces around and what they take in.
    pub fn find_around(&mut self, f: u32, space: Ix, n: Name) -> Option<Id> {
        let v = self.view(f, space);
        // One of a unit that is maybe not seen counts where there is no other.
        let mut far = None;
        for l in &v.levels {
            if let Some(t) = self.w.type_in(f, key(&l.path), n) {
                if !self.is_far(f, t) {
                    return Some(t);
                }
                far = far.or(Some(t));
            }
            if let Some(a) = l.alias.iter().find(|a| a.0 == n) {
                return a.2;
            }
            // A space is nearer than any type further out.
            if self.w.more.own_ways.contains(&key(&[&l.path[..], &[n]].concat())) {
                break;
            }
            for s in &l.stars {
                if let Some(t) = self.w.type_in(f, s.0, n) {
                    if !self.is_far(f, t) {
                        return Some(t);
                    }
                    far = far.or(Some(t));
                }
            }
            if let Some(t) = l.statics.iter().find_map(|s| self.inner(*s, n)) {
                return Some(t);
            }
        }
        // And .NET has none.
        far.filter(|_| !self.is_listed(f, space, n))
    }

    /// `A.B.C`, where `A` is a space, or another name for one.
    pub fn find_long(&mut self, f: u32, scope: Ix, path: &[Name]) -> Option<Id> {
        let n = self.w.nom(f);
        let v = self.view(f, n.scopes[scope as usize].space);
        v.levels.iter().find_map(|l| {
            let by = l.alias.iter().find(|a| a.0 == path[0]).map(|a| [&a.1[..], &path[1..]].concat());
            by.and_then(|p| self.at_path(f, &p)).or_else(|| self.at_path(f, &[&l.path[..], path].concat()))
        })
    }

    /// The space that `n` alone means.
    pub fn space_named(&mut self, f: u32, scope: Ix, n: Name) -> Option<u64> {
        let v = self.view(f, self.w.nom(f).scopes[scope as usize].space);
        v.levels.iter().find_map(|l| {
            let by = l.alias.iter().find(|a| a.0 == n).map(|a| key(&a.1));
            by.into_iter().chain([key(&[&l.path[..], &[n]].concat())]).find(|k| self.w.ways.contains(k) || LEADING.contains(k))
        })
    }

    /// `using A.B;`: is `A` ours, and without a `B`?
    pub fn leads_nowhere(&mut self, f: u32, s: Ix, i: u32) -> bool {
        let n = self.w.nom(f);
        let im = &n.spaces[s as usize].imports[i as usize];
        let path = parts(im.path.strip_prefix(ROOT).unwrap_or(&im.path));
        // The .NET libraries have more than is written down here.
        if im.name.is_some() || im.members || path.is_empty() {
            return false;
        }
        let v = self.view(f, s);
        let Some(l) = v.levels.first() else { return false };
        let at = |k: usize| key(&[&l.path[..k], &path[..]].concat());
        let more = &self.w.more;
        let unit = more.unit_of.get(f as usize).and_then(|u| more.units.get(*u as usize));
        // All that is compiled with was read.
        let whole = unit.is_some_and(|u| u.known && !u.also && !u.blind && !u.loose && u.adds.is_empty());
        if !whole && LEADING.contains(&key(&path[..1])) {
            return false;
        }
        !(0..=l.path.len()).any(|k| self.w.ways.contains(&at(k)))
            && !LISTED.contains_key(&key(&path))
            && !unit.is_some_and(|u| {
                u.packages.iter().any(|p| p.first() == path.first()) || path.first().is_some_and(|n| u.vague.values().any(|v| v == n))
            })
            && (whole || more.own_ways.contains(&key(&path[..1])))
            && unit.is_some_and(|u| !u.written)
    }

    /// A name on its own that no type around has.
    pub fn named_around(&mut self, f: u32, space: Ix, n: Name, called: bool, open: bool) -> Found {
        let hit = |t: Id| Hit { file: t.0, what: What::Type(t.1), env: Rc::new([]), private: false };
        if !called && let Some(t) = self.find_around(f, space, n) {
            return Found { hits: vec![hit(t)], open, ..Default::default() };
        }
        let v = self.view(f, space);
        let mut open = open || self.may_bring(f, space, n);
        let mut hits = vec![];
        for l in &v.levels {
            open |= l.open_static;
            for s in &l.statics {
                let found = self.in_type(*s, &Rc::from([]), n);
                open |= found.open;
                hits.extend(found.hits.into_iter().filter(|h| !called || !matches!(h.what, What::Type(_))));
            }
            if !hits.is_empty() {
                break;
            }
        }
        let n_space = || self.w.nom(f).scopes.iter().position(|s| s.space == space).map(|s| s as Ix);
        open |= hits.is_empty() && !open && {
            let packages = |u: &At| u.roots.contains(&n);
            let unit = self.w.more.unit_of.get(f as usize).and_then(|u| self.w.more.units.get(*u as usize));
            unit.is_some_and(packages) || n_space().is_some_and(|s| self.space_named(f, s, n).is_some() || self.alias(f, s, n).is_some())
        };
        Found { absent: hits.is_empty() && !open, hits, unknown: false, open }
    }

    // ── Types ─────────────────────────────────────────────────────────────

    /// Is some of `t` in the file at hand?
    pub fn is_part(&self, t: Id) -> bool {
        let w = self.w.more.whole(t);
        t.0 == self.f || self.w.more.parts(w).is_some_and(|p| p.iter().any(|p| p.0 == self.f))
    }

    /// The same for the type of a function.
    pub fn is_inside(&self, f: Id) -> bool {
        let n = self.w.nom(f.0);
        f.0 == self.f || n.scopes[n.funs[f.1 as usize].scope as usize].ty.is_some_and(|t| self.is_part((f.0, t)))
    }

    /// The definitions of a hit: one for each part of a type.
    pub fn defs_of(&self, h: &Hit) -> Vec<Gid> {
        if let What::Type(t) = h.what
            && let Some(ps) = self.w.more.parts((h.file, t))
        {
            return ps.iter().filter_map(|p| Some(Gid { file: p.0, def: self.typ(*p).def? })).collect();
        }
        self.def_of(h).into_iter().collect()
    }

    /// What type `t` is with these type arguments; those that are not said are not known.
    pub fn given(&mut self, f: u32, t: Id, args: &[Ix]) -> V {
        if t.0 as usize >= self.w.own {
            if let Some(p) = self.unboxed(t) {
                return V::Prim(p);
            }
            if Some(t) == self.w.text {
                return V::Prim(P::Str);
            }
        }
        let want = self.typ(t).tparams.len();
        let mut a: Vec<V> = args.iter().take(want).map(|a| self.ty(f, *a)).collect();
        // In an assembly a type has those of the one it is inside of as well, and before its own.
        if a.len() < want && self.w.nom(t.0).made.is_some_and(|m| m.inside) {
            let missing = want - a.len();
            a.splice(0..0, std::iter::repeat_n(V::Unknown, missing));
        }
        a.resize(want, V::Unknown);
        V::Inst(t, a.into())
    }

    /// `using A = List<int>;`: what `A` is, where that is more than the name of a type.
    pub fn alias(&mut self, f: u32, scope: Ix, n: Name) -> Option<V> {
        let mut at = Some(self.w.nom(f).scopes[scope as usize].space);
        let plain = |f: u32, t: Ix, s: &Self| matches!(&s.w.nom(f).tys[t as usize], T::Path(_, a, _) if a.is_empty());
        while let Some(s) = at {
            let nom = self.w.nom(f);
            if let Some(a) = nom.aliases.iter().find(|a| a.0 == s && a.1 == n) {
                return if plain(f, a.2, self) { None } else { Some(self.ty(f, a.2)) };
            }
            at = nom.spaces[s as usize].up;
        }
        let more = &self.w.more;
        let u = more.units.get(*more.unit_of.get(f as usize)? as usize)?;
        let (g, _) = u.common.iter().find(|(_, i)| i.name == Some(n))?;
        let a = self.w.nom(*g).aliases.iter().find(|a| a.1 == n)?;
        if plain(*g, a.2, self) { None } else { Some(self.ty(*g, a.2)) }
    }

    pub fn ty_more(&mut self, f: u32, t: Ix) -> V {
        match &self.w.nom(f).tys[t as usize] {
            T::Root => self.w.root.map_or(V::Unknown, |r| V::Inst(r, Rc::new([]))),
            T::Maybe(t) => {
                let v = self.ty(f, *t);
                self.soft(v)
            }
            T::Tuple(ts, ns) => V::Tuple(ts.iter().map(|t| self.ty(f, *t)).collect(), ns.iter().copied().collect()),
            T::Goal(e) => {
                let aims = &self.w.nom(f).aims;
                let Ok(at) = aims.binary_search_by_key(e, |a| a.0) else { return V::Unknown };
                let v = self.goal(f, aims[at].1);
                self.sure(v)
            }
            T::Or(a, b) => match self.ty(f, *a) {
                // `[Range]` does not mean something else of that name.
                V::Out(_) => match self.ty(f, *b) {
                    V::Inst(t, _) if !self.supers(t).0.iter().any(|s| self.name_is(s.0, &["Attribute"])) => V::Unknown,
                    v => v,
                },
                v => v,
            },
            _ => V::Unknown,
        }
    }

    /// Is it never `null`?
    fn is_plain(&self, v: &V) -> bool {
        match v {
            V::Prim(P::Num(_) | P::Bool | P::Char) | V::Tuple(..) => true,
            V::Inst(t, _) => self.typ(*t).value,
            V::Param(o, i) => {
                let (f, b) = match o {
                    Own::T(t) | Own::W(t) => (t.0, self.typ(*t).tparams.get(*i as usize)),
                    Own::F(t) => (t.0, self.fun(*t).tparams.get(*i as usize)),
                };
                let said = b.and_then(|b| b.1).map(|b| &self.w.nom(f).tys[b as usize]);
                let value = |t: &T| matches!(t, T::Path(p, ..) if p.last() == Some(&name("ValueType")));
                match said {
                    Some(T::Both(all)) => all.iter().any(|t| value(&self.w.nom(f).tys[*t as usize])),
                    t => t.is_some_and(value),
                }
            }
            _ => false,
        }
    }

    pub fn is_soft(&self, v: &V) -> bool {
        matches!(v, V::Inst(t, _) if Some(*t) == self.known("Nullable`1"))
    }

    /// `T?`
    fn soft(&self, v: V) -> V {
        match self.known("Nullable`1") {
            Some(n) if self.is_plain(&v) && !self.is_soft(&v) => V::Inst(n, Rc::new([v])),
            _ => v,
        }
    }

    /// `T` of `T?`
    fn sure(&self, v: V) -> V {
        match &v {
            V::Inst(_, a) if self.is_soft(&v) => a.first().cloned().unwrap_or(V::Unknown),
            _ => v,
        }
    }

    /// The object a plain value or an array is.
    pub fn object(&self, v: &V) -> Option<V> {
        match v {
            V::Prim(p @ (P::Num(_) | P::Bool | P::Char)) => Some(V::Inst(self.known(self.w.lang.boxed(*p)?)?, Rc::from([]))),
            V::Array(e) => Some(V::Inst(self.known("Array`1")?, Rc::new([(**e).clone()]))),
            _ => None,
        }
    }

    // ── Values ────────────────────────────────────────────────────────────

    pub fn ex_more(&mut self, f: u32, e: Ix) -> V {
        match &self.w.nom(f).exs[e as usize] {
            E::Await(x) => {
                let v = self.ex(f, *x);
                self.awaited(&v)
            }
            E::Index(o, args) => {
                let v = self.ex(f, *o);
                let given: Vec<V> = args.iter().map(|a| self.ex(f, *a)).collect();
                let part = given.iter().any(|g| *g == V::Unknown || matches!(g, V::Inst(t, _) if self.name_is(*t, &["Range"])));
                match &v {
                    V::Inst(t, _) if part && t.0 as usize >= self.w.own => V::Unknown,
                    // `x[1..]` is another of the same.
                    V::Array(_) | V::Prim(P::Str) | V::Any(_) if part => V::Unknown,
                    V::Array(_) | V::Prim(P::Str) => self.element(&v),
                    _ => {
                        let found = self.member(&v, name("this[]"));
                        let ways = found
                            .hits
                            .iter()
                            .filter_map(|h| if let What::Fun(i) = h.what { Some(((h.file, i), h.env.clone())) } else { None });
                        let mut ways: Vec<Way> = ways.collect();
                        if ways.len() > 1 {
                            ways = self.closest(&ways, &given);
                        }
                        let [w] = &ways[..] else { return V::Unknown };
                        let Some(r) = self.fun(w.0).ret else { return V::Unknown };
                        let r = self.ty(w.0.0, r);
                        self.fill(&r, &w.1)
                    }
                }
            }
            E::Part(o, i) => {
                let v = self.ex(f, *o);
                self.part(&v, *i as usize)
            }
            E::Out(c, i) => {
                let v = self.goal(f, Wanted::Arg(*c, *i));
                if self.is_settled(&v) { v } else { V::Unknown }
            }
            E::Soft(x) => {
                let v = self.ex(f, *x);
                self.soft(v)
            }
            E::Or(a, b) => {
                let v = self.ex(f, *a);
                if *b == 0 {
                    return self.sure(v);
                }
                match (v, self.ex(f, *b)) {
                    (V::Unknown, _) => V::Unknown,
                    (V::Prim(P::Nil), w) => w,
                    (v, w) if self.is_soft(&w) => v,
                    (v, _) => self.sure(v),
                }
            }
            E::Of(n, _) if *n == name(LIST) => V::Out(*n),
            E::Of(n, args) => {
                let args = args.iter().map(|a| self.ex(f, *a)).collect();
                self.w.lang.homes().iter().find_map(|p| self.library_type(p, *n)).map_or(V::Unknown, |t| V::Inst(t, args))
            }
            E::Tuple(xs, ns) => V::Tuple(xs.iter().map(|x| self.ex(f, *x)).collect(), ns.iter().copied().collect()),
            E::Query(src, made) => {
                let (src, made) = (self.ex(f, *src), self.ex(f, *made));
                let of = ["IQueryable`1", "IEnumerable`1"].map(|n| self.known(n));
                match of.into_iter().flatten().find(|t| self.as_kind(&src, *t).is_some()) {
                    Some(t) => V::Inst(t, Rc::new([made])),
                    None => V::Unknown,
                }
            }
            _ => V::Unknown,
        }
    }

    /// Does it have no type parameter of a function in it that nothing was found for?
    /// A value worked out in file `f`: a type parameter of something elsewhere is left where a type
    /// inside a generic one was named, and says nothing.
    pub fn from_here(&self, f: u32, v: V) -> V {
        fn any(s: &Eval, f: u32, v: &V) -> bool {
            match v {
                V::Param(Own::F(g), _) => g.0 != f,
                V::Param(Own::T(t) | Own::W(t), _) => t.0 != f && !s.w.more.parts(*t).is_some_and(|p| p.iter().any(|p| p.0 == f)),
                V::Inst(_, a) | V::Any(a) | V::All(a) | V::Tuple(a, _) => a.iter().any(|v| any(s, f, v)),
                V::Array(e) => any(s, f, e),
                _ => false,
            }
        }
        if !any(self, f, &v) {
            return v;
        }
        let all = |a: &Rc<[V]>| -> Rc<[V]> { a.iter().map(|v| self.from_here(f, v.clone())).collect() };
        match &v {
            V::Inst(t, a) => V::Inst(*t, all(a)),
            V::Any(a) => V::Any(all(a)),
            V::All(a) => V::All(all(a)),
            V::Tuple(a, n) => V::Tuple(all(a), n.clone()),
            V::Array(e) => V::Array(Rc::new(self.from_here(f, (**e).clone()))),
            _ => V::Unknown,
        }
    }

    fn is_settled(&self, v: &V) -> bool {
        match v {
            V::Param(Own::F(_), _) => false,
            V::Inst(_, a) | V::Any(a) | V::All(a) | V::Tuple(a, _) => a.iter().all(|v| self.is_settled(v)),
            V::Array(e) => self.is_settled(e),
            _ => true,
        }
    }

    /// Part `i` of what is taken apart.
    fn part(&mut self, v: &V, i: usize) -> V {
        if let V::Tuple(vs, _) = v {
            return vs.get(i).cloned().unwrap_or(V::Unknown);
        }
        let V::Inst(t, args) = v else { return V::Unknown };
        if self.name_is(*t, &["Tuple", "KeyValuePair"]) && t.0 as usize >= self.w.own {
            return args.get(i).cloned().unwrap_or(V::Unknown);
        }
        let found = self.in_type(*t, args, name("Deconstruct"));
        let mut by: Vec<Way> = vec![];
        by.extend(found.hits.iter().filter_map(|h| if let What::Fun(g) = h.what { Some(((h.file, g), h.env.clone())) } else { None }));
        // A record is taken apart into what it is made of.
        let of_type =
            |s: &Self, w: &Way| s.fun(w.0).def.is_some_and(|d| s.w.files[w.0.0 as usize].facts.defs[d as usize].kind == Kind::Class);
        by.extend(self.constructors(*t, args).into_iter().filter(|w| of_type(self, w)));
        by.retain(|w| self.fun(w.0).params.len() > i);
        let all = by.iter().map(|w| {
            let p = self.param(w.0, i);
            self.fill(&p, &w.1)
        });
        // Into how many parts it is taken is not known here.
        let mut all: Vec<V> = all.collect();
        all.dedup();
        match all.pop() {
            Some(p) if all.is_empty() && self.is_settled(&p) => p,
            _ => V::Unknown,
        }
    }

    /// What member function `n` of `v`, called with nothing, gives.
    fn gives_by(&mut self, v: &V, n: &str) -> Option<V> {
        let found = self.member(v, name(n));
        let (id, env) = found.hits.iter().find_map(|h| match h.what {
            What::Fun(g) if self.fun((h.file, g)).required == 0 => Some(((h.file, g), h.env.clone())),
            _ => None,
        })?;
        let r = self.fun(id).ret?;
        let r = self.ty(id.0, r);
        Some(self.fill(&r, &env))
    }

    /// What is there once `v` was waited for.
    pub fn awaited(&mut self, v: &V) -> V {
        let by = self.gives_by(v, "GetAwaiter");
        by.and_then(|a| self.gives_by(&a, "GetResult")).unwrap_or(V::Unknown)
    }

    /// What a function that is waited for gives when it returns `r`, where a `want` is wanted.
    pub fn awaitable(&self, want: &V, r: V) -> V {
        let light = matches!(want, V::Inst(t, _) if Some(*t) == self.known("ValueTask`1"));
        match self.known(if light { "ValueTask`1" } else { "Task`1" }) {
            Some(t) if r != V::Unknown => V::Inst(t, Rc::new([r])),
            _ => V::Unknown,
        }
    }

    /// What a loop goes through where the type itself says how.
    pub fn element_more(&mut self, v: &V) -> V {
        let Some(by) = ["GetEnumerator", "GetAsyncEnumerator"].iter().find_map(|n| self.gives_by(v, n)) else { return V::Unknown };
        let found = self.member(&by, name("Current"));
        match found.hits.first() {
            Some(h) if matches!(h.what, What::Var(_)) => {
                let v = self.value(&found.hits);
                if self.is_settled(&v) { v } else { V::Unknown }
            }
            _ => V::Unknown,
        }
    }

    // ── Calls ─────────────────────────────────────────────────────────────

    /// The object of `x.foo(..)`.
    pub fn receiver(&mut self, f: u32, e: Ix) -> Option<V> {
        let n = self.w.nom(f);
        let E::Call(c, ..) = &n.exs[e as usize] else { return None };
        let E::Member(o, _) = &n.exs[*c as usize] else { return None };
        Some(self.ex(f, *o))
    }

    /// Leaves out what is said of lines that not every build has, or of a file that was not
    /// understood or that nothing says who compiles.
    pub fn calm(&self, f: u32, out: &mut Links) {
        let n = self.w.nom(f);
        let unit = self.unit_for(f);
        let stray = unit.is_none() && !self.w.more.units.is_empty();
        let dim: Vec<_> = n.dim.iter().filter(|d| d.3 != unit.is_some_and(|u| u.sets.contains(&d.2))).collect();
        if !n.broken && !stray && dim.is_empty() {
            return;
        }
        let facts = &self.w.files[f as usize].facts;
        // Where the wrong branch was read, what it brings is missed anywhere.
        let ok = |l: u32| !n.broken && !stray && !dim.iter().any(|d| !d.3 || d.0 <= l && l <= d.1);
        let at = |r: u32| ok(facts.refs[r as usize].line);
        out.undeclared.retain(|r| at(r.1));
        out.absent.retain(|r| at(r.1));
        out.misfits.retain(|m| at(m.at.1));
        out.doubts.retain(|m| at(m.at.1));
        let def = |g: &Gid| ok(self.w.files[g.file as usize].facts.defs[g.def as usize].line);
        out.strays.retain(|s| def(&s.0));
        out.shut.retain(|s| def(&s.0));
        out.lacking.retain(|l| ok(l.line));
    }

    /// Is this used where no function can be?
    pub fn is_value(&mut self, f: u32, e: Ix) -> bool {
        let n = self.w.nom(f);
        // The names of the parts of a tuple may have been lost.
        if let E::Member(o, _) = n.exs[e as usize]
            && matches!(self.ex(f, o), V::Tuple(..) | V::Unknown | V::Out(_) | V::Any(_))
        {
            return false;
        }
        if n.values.binary_search(&e).is_ok() {
            return true;
        }
        let Ok(at) = n.aims.binary_search_by_key(&e, |a| a.0) else { return false };
        matches!(self.goal(f, n.aims[at].1), V::Prim(p) if p != P::Nil && p != P::Void)
    }

    /// `User.Name` in a class based on something unknown: `User` may be a member it has from there.
    pub fn may_be_member(&mut self, f: u32, r: R) -> bool {
        let n = self.w.nom(f);
        let e = match r {
            R::Ex(e) => e,
            R::Call(e) => match n.exs[e as usize] {
                E::Call(c, ..) => c,
                _ => return false,
            },
            _ => return false,
        };
        let E::Member(o, _) = n.exs[e as usize] else { return false };
        let o = if let E::Or(o, 0) = n.exs[o as usize] { o } else { o };
        let E::Name(_, scope) = n.exs[o as usize] else { return false };
        let around = self.around(f, scope);
        around.iter().any(|a| matches!(a, What::Type(t) if !self.supers((f, *t)).2))
    }

    /// May the word mean something no declaration has?
    pub fn is_half(&self, f: u32, r: R, n: Name) -> bool {
        let nom = self.w.nom(f);
        // `A.B.C` may start with the space of a package.
        let long = |e: Ix| {
            let after = |e: Ix| matches!(nom.exs.get(e as usize + 1), Some(E::Member(o, _)) if *o == e);
            after(e) && after(e + 1)
        };
        let alias = |l: &Level| l.alias.iter().any(|a| a.0 == n);
        HALF.iter().any(|h| name(h) == n)
            || matches!(r, R::Ex(e) if long(e))
            || self.views.iter().any(|(at, v)| at.0 == f && v.levels.iter().any(alias))
    }

    /// Is a function that is in space `at` seen in file `f`?
    fn is_seen(&mut self, f: u32, id: Id, at: u64) -> bool {
        let spaces = self.w.nom(f).spaces.len() as u32;
        // `using static Foo;` brings what `Foo` adds to others as well.
        let of = self.w.nom(id.0).scopes[self.fun(id).scope as usize].ty.map(|t| self.w.more.whole((id.0, t)));
        let here = (0..spaces).any(|s| {
            let v = self.view(f, s);
            v.levels.iter().any(|l| {
                key(&l.path) == at || l.stars.iter().any(|s| s.0 == at) || l.statics.iter().any(|t| Some(self.w.more.whole(*t)) == of)
            })
        });
        here && self.w.more.nearest(f, &[id]).is_some()
    }

    /// May a function be added to `v` under this name by something of which only the name is known, or not even that?
    fn may_add(&mut self, f: u32, n: Name, v: &V) -> bool {
        if matches!(v, V::Static(_) | V::Space(_)) {
            return false;
        }
        let (ours, apart) = match v {
            V::Inst(t, _) => {
                let up = self.supers(*t);
                (self.is_all_ours(*t), up.2 && !up.0.iter().any(|s| self.is_of(s.0, "Microsoft")))
            }
            V::Prim(_) | V::Array(_) | V::Tuple(..) => (false, true),
            _ => (false, false),
        };
        let whole = self.is_read(f);
        let listed = |k: u64| !whole && LISTED.get(&k).is_some_and(|l| l.contains(&n));
        // What packages put in a space of ours or of .NET is not for types they cannot know, or that are not of there.
        (0..self.w.nom(f).spaces.len() as u32).any(|s| {
            let v = self.view(f, s);
            let star = |(k, known): &(u64, bool)| !known && !(apart && LISTED.contains_key(k)) || listed(*k);
            v.levels.iter().any(|l| l.open && !ours || listed(key(&l.path)) || l.stars.iter().any(star))
        })
    }

    /// May what is added so take what those of the type itself do not? Few add to types they
    /// cannot know, under a name such a type has.
    pub fn may_take(&mut self, f: u32, n: Name, v: &V) -> bool {
        !matches!(v, V::Inst(t, _) if self.is_all_ours(*t)) && self.may_add(f, n, v)
    }

    /// Is nothing `t` is based on from outside?
    fn is_all_ours(&mut self, t: Id) -> bool {
        let up = self.supers(t);
        up.2 && up.0.iter().all(|s| (s.0.0 as usize) < self.w.own || Some(s.0) == self.w.root)
    }

    /// Is library type `t` in a space that starts so?
    fn is_of(&self, t: Id, first: &str) -> bool {
        let n = self.w.nom(t.0);
        let s = n.scopes[n.types[t.1 as usize].scope as usize].space;
        t.0 as usize >= self.w.own && parts(&n.spaces[s as usize].path).first() == Some(&name(first))
    }

    /// The functions called `n` that are added to types such as that of `v`.
    fn added(&mut self, f: u32, n: Name, v: &V, called: bool) -> Vec<Way> {
        if matches!(v, V::Unknown | V::Space(_) | V::Prim(P::Nil | P::Void)) {
            return vec![];
        }
        // `extension(Foo) { static .. }` adds to the type itself.
        let whole = if let V::Static(t) = v { Some(V::Inst(*t, self.typ(*t).tparams.iter().map(|_| V::Unknown).collect())) } else { None };
        let (v, itself) = (whole.as_ref().unwrap_or(v), whole.is_some());
        let w = self.w;
        let mut out = vec![];
        for (id, at) in w.more.added.get(&n).into_iter().flatten() {
            let fun = self.fun(*id);
            let Some(on) = fun.on.filter(|_| (fun.required != u32::MAX) == called && !(itself && fun.same.is_some())) else { continue };
            let main = (id.0, fun.same.unwrap_or(id.1));
            if self.is_private(main) && !self.is_inside(main) {
                continue;
            }
            if !self.is_seen(f, *id, *at) {
                continue;
            }
            let on = self.ty(id.0, on);
            let was = std::mem::take(&mut self.unsure);
            self.as_it_is = true;
            let fits = self.fit(&on, v).is_some();
            self.as_it_is = false;
            let sure = !std::mem::replace(&mut self.unsure, was);
            if fits {
                out.push((sure, on, (*id, self.none.clone())));
            }
        }
        // The same may be written once for each unit.
        let ids: Vec<Id> = out.iter().map(|o: &(bool, V, Way)| o.2.0).collect();
        if ids.len() > 1
            && let Some(near) = w.more.nearest(f, &ids)
        {
            let kind = |id: Id| {
                (w.nom(id.0).scopes[self.fun(id).scope as usize].ty.map(|t| self.typ((id.0, t)).name), w.more.unit_of.get(id.0 as usize))
            };
            let near = kind(near);
            out.retain(|o| kind(o.2.0).0 != near.0 || kind(o.2.0).1 == near.1);
        }
        // Something of which little is known may be any of these.
        if out.iter().any(|o| o.0) {
            out.retain(|o| o.0);
        } else if matches!(v, V::Out(_)) || out.iter().any(|o| o.1 != out[0].1) {
            return vec![];
        }
        out.into_iter().map(|o| o.2).collect()
    }

    /// `x.foo<A, B>()` where none by that name has two type parameters.
    pub fn miscounted(&mut self, f: u32, r: u32, e: Ix, given: usize, found: &Found, out: &mut Links) {
        let E::Call(c, ..) = self.w.nom(f).exs[e as usize] else { return };
        // On its own, the name may be one further out.
        let E::Member(_, n) = self.w.nom(f).exs[c as usize] else { return };
        let Some(V::Inst(t, _) | V::Static(t)) = self.receiver(f, e) else { return };
        // A package could only add one to everything there is.
        let own = found.hits.iter().all(|h| matches!(h.what, What::Fun(_))) && self.is_all_ours(t);
        if own && !self.w.more.added.contains_key(&n) {
            let Some(to) = found.hits.iter().find_map(|h| self.def_of(h)) else { return };
            let s = if given == 1 { "" } else { "s" };
            out.misfits.push(Misfit { at: (f, r), to, why: format!("none by that name has {given} type parameter{s}"), line: None });
        }
    }

    /// Functions of the type itself, unless none of them takes what is passed.
    pub fn ways_added(&mut self, f: u32, e: Ix, ways: Vec<Way>, found: Found) -> (Vec<Way>, Found) {
        let bare = |found: Found| Found { hits: vec![], ..found };
        let n = self.w.nom(f);
        let E::Call(c, args, types) = &n.exs[e as usize] else { return (ways, bare(found)) };
        let E::Member(_, name) = n.exs[*c as usize] else { return (ways, bare(found)) };
        let known = self.w.more.added.contains_key(&name);
        if !ways.is_empty() && !known || ways.is_empty() && !found.hits.is_empty() && !(known && self.is_no_function(f, *c)) {
            return (ways, bare(found));
        }
        let typed = |w: &&Way| types.is_empty() || self.fun(w.0).tparams.len() == types.len();
        let fits: Vec<Way> = ways.iter().filter(typed).filter(|w| arity(self.fun(w.0), args.len())).cloned().collect();
        if !fits.is_empty() {
            let given: Vec<V> = args.iter().map(|a| self.ex(f, *a)).collect();
            if n.named.contains_key(&e) || !self.closest(&fits, &given).is_empty() {
                return (ways, bare(found));
            }
        }
        let v = self.receiver(f, e).unwrap_or(V::Unknown);
        if self.is_type_parameter(f, *c, &v) {
            return (ways, bare(found));
        }
        let mut more = self.added(f, name, &v, true);
        // Another may be added by something of which only the name is known.
        let open = matches!(v, V::Out(_)) || self.may_add(f, name, &v);
        if more.iter().any(|w| arity(self.fun(w.0), args.len())) {
            more.retain(|w| arity(self.fun(w.0), args.len()));
        }
        if more.is_empty() || !ways.is_empty() && !more.iter().any(|w| arity(self.fun(w.0), args.len())) {
            let absent = found.absent && !open;
            // Neither what it gives nor which one it is can be told.
            let ways = if !fits.is_empty() && self.may_take(f, name, &v) { vec![] } else { ways };
            return (ways, Found { absent, open: true, ..bare(found) });
        }
        (more, Found { absent: false, open, ..bare(found) })
    }

    /// `T.Parse`, member `e` of type parameter `T` itself: nothing is added to that.
    fn is_type_parameter(&self, f: u32, e: Ix, v: &V) -> bool {
        let n = self.w.nom(f);
        let E::Member(o, _) = n.exs[e as usize] else { return false };
        match (&n.exs[o as usize], v) {
            (E::Type(_), V::Param(..)) => true,
            (E::Name(w, _), V::Param(Own::F(g), i)) => self.fun(*g).tparams.get(*i as usize).is_some_and(|p| p.0 == *w),
            (E::Name(w, _), V::Param(Own::T(t), i)) => self.typ(*t).tparams.get(*i as usize).is_some_and(|p| p.0 == *w),
            _ => false,
        }
    }

    /// `x.foo` that is added to the type of `x`: a value, or a function handed on.
    pub fn added_found(&mut self, f: u32, e: Ix, v: &V, n: Name, found: &mut Found) {
        if self.is_type_parameter(f, e, v) {
            return;
        }
        if !self.w.more.added.contains_key(&n) {
            // A function that is not called has no members.
            let followed = matches!(self.w.nom(f).exs.get(e as usize + 1), Some(E::Member(o, _)) if *o == e);
            found.absent = found.absent && (followed || !self.may_add(f, n, v));
            return;
        }
        let mut all = self.added(f, n, v, false);
        all.extend(self.added(f, n, v, true));
        found.absent = false;
        found.hits = all.into_iter().map(|((file, i), env)| Hit { file, what: What::Fun(i), env, private: false }).collect();
    }

    /// Member `n` of what `o` is. `Foo<int>.Bar` knows what the type parameter is.
    pub fn member_on(&mut self, f: u32, o: Ix, v: &V, n: Name) -> Found {
        let V::Static(t) = v else { return self.member(v, n) };
        let count = self.typ(*t).tparams.len();
        if count == 0 || !self.w.lang.extends() {
            return self.member(v, n);
        }
        let args = match self.w.nom(f).exs[o as usize] {
            E::Type(ty) => match self.ty(f, ty) {
                V::Inst(_, a) if a.len() == count => a,
                _ => vec![V::Unknown; count].into(),
            },
            _ => vec![V::Unknown; count].into(),
        };
        self.in_type(*t, &args, n)
    }

    /// What a tuple has goes by its names, or by `Item1`; all have the rest.
    pub fn in_tuple(&self, ns: &[Name], n: Name) -> Found {
        const REST: [&str; 7] = ["Equals", "GetHashCode", "ToString", "GetType", "CompareTo", "Rest", "Deconstruct"];
        let by_place = (1..=ns.len()).any(|i| name(&format!("Item{i}")) == n);
        let has = by_place || ns.contains(&n) || REST.iter().any(|r| name(r) == n);
        Found { absent: !has && self.w.lang.extends() && !ns.is_empty() && !ns.contains(&0), ..Default::default() }
    }

    /// Is it kept to the types based on its own, of which file `f` has none?
    fn is_kept(&mut self, f: u32, id: Id) -> bool {
        let Some(t) = self.w.nom(id.0).scopes[self.fun(id).scope as usize].ty.filter(|_| self.fun(id).kept) else { return false };
        let t = self.w.more.whole((id.0, t));
        !(0..self.w.nom(f).types.len() as u32).any(|i| self.supers((f, i)).0.iter().any(|s| s.0 == t))
    }

    /// `Color.Red` where something is called `Color` that is a `Color`: the type is meant if
    /// what follows is one of its own.
    pub fn or_its_type(&mut self, f: u32, e: Ix, n: Name, found: &mut Found) {
        // What a dot follows is read right before the whole.
        let Some(E::Member(o, next)) = self.w.nom(f).exs.get(e as usize + 1) else { return };
        if *o != e || !found.hits.iter().any(|h| matches!(h.what, What::Var(_))) {
            return;
        }
        let V::Inst(t, _) = self.ex(f, e) else { return };
        if self.typ(t).name != n {
            return;
        }
        let member = self.in_type(t, &Rc::from([]), *next);
        let shared = |s: &Self, h: &Hit| match h.what {
            What::Type(_) => true,
            w => s.w.nom(h.file).types.iter().any(|t| t.members.iter().any(|m| m.is_static && m.what == w)),
        };
        if member.hits.first().is_some_and(|h| shared(self, h)) {
            found.hits = vec![Hit { file: t.0, what: What::Type(t.1), env: self.none.clone(), private: false }];
        }
    }

    /// The value of `x.foo`, where `foo` is added to the type of `x`.
    pub fn added_value(&mut self, f: u32, _: Ix, n: Name, v: &V) -> Option<V> {
        if !self.w.more.added.contains_key(&n) {
            return None;
        }
        if let [(id, _)] = &self.added(f, n, v, false)[..] {
            let fun = self.fun(*id);
            let (on, ret) = (self.ty(id.0, fun.on?), self.ty(id.0, fun.ret?));
            let mut slots = vec![None; fun.tparams.len()];
            self.bind(&on, v, Own::F(*id), &mut slots);
            let env: Env = Rc::new([(Own::F(*id), slots.into_iter().map(|s| s.unwrap_or(V::Unknown)).collect())]);
            return Some(self.fill(&ret, &env));
        }
        let all = self.added(f, n, v, true);
        let funs = all.into_iter().map(|((file, i), env)| Hit { file, what: What::Fun(i), env, private: false });
        Some(V::Funs(funs.collect())).filter(|v| !matches!(v, V::Funs(h) if h.is_empty()))
    }

    /// Called through a variable or property that holds a function.
    pub fn held_by(&mut self, f: u32, e: Ix) -> Option<Found> {
        let E::Call(c, ..) = &self.w.nom(f).exs[e as usize] else { return None };
        if !matches!(self.w.nom(f).exs[*c as usize], E::Name(..) | E::Member(..)) {
            return None;
        }
        let found = self.meaning(f, R::Ex(*c));
        let held = !found.hits.is_empty() && found.hits.iter().all(|h| matches!(h.what, What::Var(_)));
        (held && !self.is_no_function(f, *c)).then_some(found)
    }

    /// Surely nothing that can be called, so that `x.foo()` means another `foo` than the property.
    fn is_no_function(&mut self, f: u32, e: Ix) -> bool {
        match self.ex(f, e) {
            v @ (V::Inst(..) | V::Prim(_) | V::Array(_) | V::Tuple(..)) => self.taken(&v).is_none(),
            _ => false,
        }
    }

    /// What calling a value gives.
    pub fn invoked(&mut self, f: u32, e: Ix) -> V {
        let E::Call(c, ..) = &self.w.nom(f).exs[e as usize] else { return V::Unknown };
        match self.ex(f, *c) {
            V::Lambda(g, l) => {
                let fun = self.fun((g, l));
                if !fun.tparams.is_empty() {
                    return V::Unknown;
                }
                match fun.ret {
                    Some(r) => self.ty(g, r),
                    None => {
                        let r = any(fun.gives.iter().map(|x| self.ex(g, *x)).collect());
                        if fun.is_async { self.awaitable(&V::Unknown, r) } else { r }
                    }
                }
            }
            v => self.taken(&v).map_or(V::Unknown, |t| t.1),
        }
    }

    /// The parameter that argument `i` of call `e` is for.
    pub fn place(&self, f: u32, e: Ix, to: Id, i: usize) -> usize {
        let names = self.w.nom(f).named.get(&e);
        match names.and_then(|n| n.get(i)).filter(|n| **n != 0) {
            Some(n) => self.fun(to).params.iter().position(|p| self.w.nom(to.0).vars[*p as usize].name == *n).unwrap_or(usize::MAX / 2),
            None => i,
        }
    }

    /// Does it have every parameter that is named, and is every one that has to be given?
    fn names_fit(&self, f: u32, e: Ix, n: usize, to: Id) -> bool {
        let fun = self.fun(to);
        let at: Vec<usize> = (0..n).map(|i| self.place(f, e, to, i)).collect();
        at.iter().all(|p| *p < fun.params.len() || fun.rest && *p < usize::MAX / 2) && (0..fun.required as usize).all(|p| at.contains(&p))
    }

    /// Arguments passed by name that no way to call it has, or too few.
    pub fn misnamed(&mut self, f: u32, r: u32, e: Ix, found: &Found, out: &mut Links) {
        let n = self.w.nom(f);
        let (E::Call(_, args, _) | E::New(_, args)) = &n.exs[e as usize] else { return };
        let own = self.w.own as u32;
        let funs: Vec<Id> = found.hits.iter().filter_map(|h| if let What::Fun(i) = h.what { Some((h.file, i)) } else { None }).collect();
        if funs.is_empty() || funs.iter().any(|g| g.0 >= own || self.names_fit(f, e, args.len(), *g)) {
            return;
        }
        let Some(to) = found.hits.iter().filter(|h| matches!(h.what, What::Fun(_))).find_map(|h| self.def_of(h)) else { return };
        let has = |s: &Self, w: &Name| funs.iter().any(|g| s.fun(*g).params.iter().any(|p| s.w.nom(g.0).vars[*p as usize].name == *w));
        let lost = n.named[&e].iter().find(|w| **w != 0 && !has(self, w)).and_then(|w| n.words.get(w));
        let why = match lost {
            Some(w) => format!("has no parameter `{w}`"),
            None => "is not given all it needs".into(),
        };
        out.misfits.push(Misfit { at: (f, r), to, why, line: None });
    }

    /// Those meant by what the call passes, going by the rules of the language: of all that
    /// take it, the one that is better for some argument and worse for none.
    pub fn pick_more(&mut self, f: u32, e: Ix, mut ways: Vec<Way>, open: bool) -> Vec<Way> {
        let n = self.w.nom(f);
        let (args, targs): (&[Ix], &[Ix]) = match &n.exs[e as usize] {
            E::Call(_, a, t) => (a, t),
            E::New(_, a) => (a, &[]),
            _ => return ways,
        };
        if ways.len() < 2 && !open && ways.iter().all(|w| (w.0.0 as usize) < self.w.own) {
            return ways;
        }
        if !targs.is_empty() && ways.iter().any(|w| self.fun(w.0).tparams.len() == targs.len()) {
            ways.retain(|w| self.fun(w.0).tparams.len() == targs.len());
        }
        let named = n.named.contains_key(&e);
        let count = args.len();
        let fits = |s: &Self, w: &Way| if named { s.names_fit(f, e, count, w.0) } else { arity(s.fun(w.0), count) };
        let outs = n.outs.get(&e).copied().unwrap_or(0);
        let mut all: Vec<Way> = ways.iter().filter(|w| fits(self, w)).cloned().collect();
        if !named && all.iter().any(|w| self.fun(w.0).outs == outs) {
            all.retain(|w| self.fun(w.0).outs == outs);
        }
        if all.iter().any(|w| self.fun(w.0).kept) {
            let kept: Vec<bool> = all.iter().map(|w| self.is_kept(f, w.0)).collect();
            if kept.contains(&false) {
                let mut kept = kept.into_iter();
                all.retain(|_| kept.next() == Some(false));
            }
        }
        if all.len() < 2 && !open {
            // Of the library not every way to call something is written down.
            let listed =
                || ways.iter().all(|w| w.0.0 as usize >= self.w.own && (self.w.nom(w.0.0).made.is_none() || self.is_one_of_more(w.0)));
            return if !all.is_empty() || listed() { all } else { ways };
        }
        let mut given: Vec<V> = args.iter().map(|a| self.ex(f, *a)).collect();
        let on = if all.iter().any(|w| self.fun(w.0).on.is_some()) { self.receiver(f, e) } else { None };
        let mut can: Vec<Can> = all.iter().filter_map(|w| self.can(f, e, w, &given, !targs.is_empty(), on.as_ref())).collect();
        if can.is_empty() {
            return if open { vec![] } else { all };
        }
        if can.len() > 1 {
            let suits: Vec<bool> = can.iter().map(|c| self.suits(f, e, c, args)).collect();
            if suits.contains(&true) {
                let mut suits = suits.into_iter();
                can.retain(|_| suits.next() == Some(true));
            }
        }
        given.extend(on);
        // What a type has itself comes before what it is based on.
        let nearest = can.iter().map(|c| c.level).min();
        can.retain(|c| Some(c.level) == nearest);
        // One that surely takes them, and says more than that anything will do.
        if can.iter().any(|c| c.unsure) {
            let says = |c: &Can| {
                !c.unsure
                    && !c.trivial
                    && c.takes
                        .iter()
                        .all(|t| !matches!(t, V::Unknown | V::Param(..)) && !matches!(t, V::Inst(t, _) if Some(*t) == self.w.root))
            };
            if can.iter().any(says) {
                can.retain(says);
            }
        }
        let beats = |s: &mut Self, a: &Can, b: &Can| {
            let mut better = false;
            for ((p, q), v) in a.takes.iter().zip(&b.takes).zip(&given) {
                match s.nearer(p, q, v) {
                    Some(true) => better = true,
                    Some(false) => {}
                    None => return false,
                }
            }
            better || a.last <= b.last
        };
        let best: Vec<usize> = (0..can.len()).filter(|a| (0..can.len()).all(|b| *a == b || beats(self, &can[*a], &can[b]))).collect();
        match best[..] {
            [i, ..] => vec![can.swap_remove(i).way],
            [] => can.into_iter().map(|c| c.way).collect(),
        }
    }

    /// Can it be called like this, and what does it take then?
    fn can(&mut self, f: u32, e: Ix, w: &Way, given: &[V], told: bool, on: Option<&V>) -> Option<Can> {
        let fun = self.fun(w.0);
        let own = Own::F((w.0.0, fun.same.unwrap_or(w.0.1)));
        // `out var x` takes its type from there.
        let outs = self.w.nom(f).outs.get(&e).copied().unwrap_or(0);
        let env = self.told(f, e, w, self.shy.unwrap_or(usize::MAX));
        if !fun.tparams.is_empty() {
            // What a type parameter is has to come from something it takes.
            let mut from: Vec<V> = (0..fun.params.len()).map(|i| self.param(w.0, i)).collect();
            from.extend(fun.on.map(|t| self.ty(w.0.0, t)));
            if !told && (0..fun.tparams.len() as u32).any(|i| !from.iter().any(|v| self.has_param(v, own, i))) {
                return None;
            }
            // What throws, or is `default`, says nothing.
            let says = |s: &mut Self, v: &V| match v {
                V::Lambda(f, l) => {
                    let l = s.fun((*f, *l));
                    !l.throws && !matches!(l.gives[..], [e] if matches!(s.w.nom(*f).exs[e as usize], E::As(0)))
                }
                v => *v != V::Prim(P::Nil),
            };
            for i in 0..if told { 0 } else { fun.tparams.len() as u32 } {
                if !matches!(self.fill(&V::Param(own, i), &env), V::Unknown | V::Param(..))
                    || on.is_some() && self.has_param(from.last()?, own, i)
                {
                    continue;
                }
                let any = (0..given.len()).any(|a| {
                    let at = self.place(f, e, w.0, a).min(fun.params.len().saturating_sub(1));
                    from.get(at).is_some_and(|p| self.has_param(&p.clone(), own, i))
                        && says(self, &given[a])
                        && !(outs >> a.min(63) & 1 == 1 && given[a] == V::Unknown)
                });
                if !any {
                    return None;
                }
            }
            // One that lives on the stack only is no type for it.
            let short = |v: &V| matches!(v, V::Inst(t, _) if self.name_is(*t, &["Span", "ReadOnlySpan"]));
            if !told && (0..fun.tparams.len() as u32).any(|i| short(&self.fill(&V::Param(own, i), &env))) {
                return None;
            }
            // And be what is asked of it.
            for (i, t) in fun.tparams.iter().enumerate() {
                let is = self.fill(&V::Param(own, i as u32), &env);
                if let Some(b) = t.1
                    && !matches!(is, V::Unknown | V::Param(..) | V::Lambda(..) | V::Funs(_))
                {
                    let b = self.ty(w.0.0, b);
                    let b = self.fill(&b, &env);
                    let face = |s: &Self, b: &V| matches!(b, V::Inst(t, _) if s.typ(*t).sort == Sort::Interface);
                    let said: &[V] = if let V::All(vs) = &b { vs } else { std::slice::from_ref(&b) };
                    let empty = self.is_soft(&is) && said.iter().any(|b| face(self, b));
                    let fits = said.iter().all(|b| self.is_values(b) || self.fit(b, &is).is_some());
                    if empty
                        || !fits
                        || self.is_values(&b) && matches!(&is, V::Inst(t, _) if !self.typ(*t).value || self.is_soft(&is))
                        || matches!(&is, V::Prim(P::Str) | V::Array(_)) && self.is_values(&b)
                    {
                        return None;
                    }
                }
            }
        }
        let last = fun.params.len().saturating_sub(1);
        let forms: &[bool] = match (fun.rest, given.len() == fun.params.len()) {
            (false, _) => &[false],
            (true, true) => &[false, true],
            (true, false) => &[true],
        };
        for each in forms {
            let was = std::mem::take(&mut self.unsure);
            let (mut takes, mut trivial) = (vec![], false);
            for (i, v) in given.iter().enumerate() {
                let at = self.place(f, e, w.0, i);
                let p = self.param(w.0, at);
                let p = if *each && at >= last { self.one_of(p) } else { p };
                trivial |= matches!(v, V::Out(_)) && holes(&p) > 0;
                let p = self.fill(&p, &env);
                let was = std::mem::replace(&mut self.strict, true);
                let fits = self.fit(&p, v).is_some();
                self.strict = was;
                if !fits {
                    break;
                }
                takes.push(p);
            }
            let unsure = std::mem::replace(&mut self.unsure, was);
            if takes.len() < given.len() {
                continue;
            }
            if let (Some(t), Some(_)) = (fun.on, on) {
                let t = self.ty(w.0.0, t);
                takes.push(self.fill(&t, &env));
            }
            let left = fun.params.len().saturating_sub(given.len() + fun.rest as usize);
            // Anything at all says less than some kind of anything.
            let anything = |p: V| if let V::Param(..) = p { 100 } else { holes(&p) };
            let loose = (0..fun.params.len()).map(|i| self.param(w.0, i)).map(anything).sum();
            let last = (!fun.tparams.is_empty(), *each, if *each { usize::MAX - fun.params.len() } else { 0 }, left > 0, loose);
            return Some(Can { way: w.clone(), takes, unsure, trivial, last, level: self.level(w.0) });
        }
        None
    }

    /// How far up it is declared, counted from the types that have none above them: an override
    /// is where what it stands for is.
    fn level(&mut self, id: Id) -> usize {
        let fun = self.fun(id);
        let ty = |s: &Self, id: Id| s.w.nom(id.0).scopes[s.fun(id).scope as usize].ty.map(|t| s.w.more.whole((id.0, t)));
        let Some(t) = ty(self, id).filter(|_| fun.on.is_none() && !fun.is_new) else { return 0 };
        if self.typ(t).sort == Sort::Interface {
            return 0;
        }
        let mut at = t;
        if fun.instead > 0 {
            let none = self.none.clone();
            let up = self.supers(t);
            for (s, a) in up.0.iter().skip(1) {
                let env = self.env_of(*s, a);
                let same = |s2: &mut Self, m: &Member| match m.what {
                    What::Fun(j) if m.name == fun.name => s2.fun((s.0, j)).instead == 0 && s2.same_signature(id, &none, (s.0, j), &env),
                    _ => false,
                };
                if self.typ(*s).sort != Sort::Interface && self.typ(*s).members.iter().any(|m| same(self, m)) {
                    at = self.w.more.whole(*s);
                }
            }
        }
        let up = self.supers(at);
        // The further down, the more is above it.
        let above = up.0.iter().filter(|s| self.typ(s.0).sort != Sort::Interface && self.w.more.whole(s.0) == s.0).count();
        64 - above.min(64)
    }

    /// Is type parameter `i` of `own` in it?
    fn has_param(&self, v: &V, own: Own, i: u32) -> bool {
        match v {
            V::Param(o, j) => *o == own && *j == i,
            V::Inst(_, a) | V::Any(a) | V::All(a) | V::Tuple(a, _) => a.iter().any(|v| self.has_param(v, own, i)),
            V::Array(e) => self.has_param(e, own, i),
            _ => false,
        }
    }

    /// `where T : struct`
    fn is_values(&self, v: &V) -> bool {
        if let V::All(vs) = v {
            return vs.iter().any(|v| self.is_values(v));
        }
        matches!(v, V::Inst(t, _) if Some(*t) == self.known("ValueType"))
    }

    /// Of two types that both take `v`: `Some(true)` if `p` says more, `Some(false)` if they are the
    /// same, `None` if `q` may be better.
    fn nearer(&mut self, p: &V, q: &V, v: &V) -> Option<bool> {
        if p == q {
            return Some(false);
        }
        if p == v {
            return Some(true);
        }
        if q == v || matches!(v, V::Unknown) {
            return None;
        }
        if let V::Lambda(..) | V::Funs(_) = v {
            let (Some((_, r)), Some((_, s))) = (self.taken(p), self.taken(q)) else { return None };
            if r == s {
                return Some(false);
            }
            let is_async = matches!(v, V::Lambda(f, l) if self.fun((*f, *l)).is_async);
            let gives = self.gives(v).filter(|g| self.shy.is_none() && *g != V::Unknown);
            let gives = gives.map(|g| if is_async { self.awaitable(&r, g) } else { g });
            return match (&r, &s) {
                (_, V::Prim(P::Void)) => Some(true),
                (V::Prim(P::Void), _) => None,
                _ if gives.as_ref() == Some(&r) => Some(true),
                _ if gives.as_ref() == Some(&s) => None,
                _ => self.nearer(&r, &s, &V::Prim(P::Nil)),
            };
        }
        let was = std::mem::take(&mut self.unsure);
        let there = self.fit(q, p).is_some() && !self.unsure;
        let back = self.fit(p, q).is_some() && !self.unsure;
        self.unsure = was;
        // `int` before `uint`, as neither goes into the other.
        let signed = |v: &V| if let V::Prim(P::Num(n)) = v { Some(matches!(n, 0 | 2 | 4 | 6 | 8)) } else { None };
        match (there, back) {
            (true, false) => Some(true),
            (true, true) => Some(false),
            _ if signed(p) == Some(true) && signed(q) == Some(false) => Some(true),
            _ => None,
        }
    }

    /// Has what function `w` gives to the lambdas passed to it the members they ask for?
    fn suits(&mut self, f: u32, e: Ix, c: &Can, args: &[Ix]) -> bool {
        let (n, w) = (self.w.nom(f), c.way.0);
        for (i, a) in args.iter().enumerate() {
            let E::Lambda(l) = n.exs[*a as usize] else { continue };
            let at = self.place(f, e, w, i);
            if at >= self.fun(w).params.len() {
                continue;
            }
            let given = c.takes.get(i).and_then(|t| self.taken(t)).map_or_else(|| self.lambda_of(w, at), |t| t.0);
            for (t, k) in given.iter().zip(&n.funs[l as usize].params) {
                if !matches!(t, V::Inst(..)) || n.vars[*k as usize].ty.is_some() {
                    continue;
                }
                let of_it = |x: &E| match x {
                    E::Member(o, m) => matches!(n.exs[*o as usize], E::Var(w) if w == *k).then_some(*m),
                    _ => None,
                };
                for m in n.exs.iter().filter_map(of_it) {
                    let found = self.member(t, m);
                    if found.hits.is_empty() && found.absent && !self.w.more.added.contains_key(&m) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// What function `w` gives to the one it takes at place `at`.
    fn lambda_of(&mut self, w: Id, at: usize) -> Vec<V> {
        let p = self.param(w, at);
        self.taken(&p).map_or(vec![], |t| t.0)
    }

    /// The types of the parameters of the lambda at place `i` of call `e`. What it does with
    /// them is not looked at, as that depends on them.
    pub fn given_to(&mut self, f: u32, e: Ix, i: u32) -> Option<(Vec<V>, V)> {
        let was = self.shy.replace(i as usize);
        let (ways, _) = self.ways(f, e);
        let mut out: Option<(Vec<V>, V)> = None;
        for w in self.pick_more(f, e, ways, false) {
            let env = self.told(f, e, &w, i as usize);
            let at = self.place(f, e, w.0, i as usize);
            let fun = self.fun(w.0);
            let p = self.param(w.0, at);
            let p = if fun.rest && at + 1 >= fun.params.len() { self.one_of(p) } else { p };
            let p = self.fill(&p, &env);
            let Some(one) = self.taken(&p) else { continue };
            match &mut out {
                None => out = Some(one),
                // They may take different things.
                Some(o) if o.0.len() == one.0.len() => {
                    o.0.iter_mut().zip(one.0).filter(|(a, b)| **a != *b).for_each(|(a, _)| *a = V::Unknown)
                }
                Some(_) => out = None,
            }
        }
        self.shy = was;
        out
    }

    /// Adds what is known of a type parameter: of two, the one the other goes into.
    pub fn learn(&mut self, slot: &mut Option<V>, v: &V) {
        if matches!(v, V::Lambda(..) | V::Funs(_) | V::Maker(_) | V::Prim(P::Nil | P::Void) | V::Unknown) {
            return;
        }
        let keep = match slot {
            Some(was) if !matches!(was, V::Unknown) => {
                was == v || self.fit(&was.clone(), v).is_some() || self.fit(v, &was.clone()).is_none()
            }
            _ => false,
        };
        if !keep {
            *slot = Some(v.clone());
        }
    }

    /// Of two that take the same, the one that says more: fewer parameters left out,
    /// no type parameters, no open end.
    pub fn left_out(&self, w: &Way, n: usize) -> (usize, bool, bool) {
        let fun = self.fun(w.0);
        (fun.params.len().saturating_sub(n), !fun.tparams.is_empty(), fun.rest)
    }

    /// Does `v` go where a `p` is wanted? Something may turn the one into the other.
    pub fn fit_more(&mut self, p: &V, v: &V) -> Option<u8> {
        let own = self.w.own as u32;
        let r = match (p, v) {
            (V::Unknown, _) | (_, V::Unknown) => return self.maybe(true),
            (_, V::Out(l)) if *l == name(LIST) => return self.fit_list(p),
            (V::Inst(_, a), _) if self.is_soft(p) => {
                return match v {
                    V::Any(vs) => {
                        vs.iter().map(|v| self.fit_more(p, v)).max().flatten().filter(|_| vs.iter().all(|v| self.fit_more(p, v).is_some()))
                    }
                    V::Prim(P::Nil) => Some(SAME),
                    V::Inst(_, b) if self.is_soft(v) => self.fit_more(&a[0], &b[0]),
                    _ => self.fit_more(&a[0], v),
                };
            }
            (V::Inst(t, _), V::Prim(P::Nil)) if self.typ(*t).value => None,
            (V::Tuple(..), V::Prim(P::Nil)) => None,
            // `$"..."`
            (V::Inst(t, _), V::Prim(P::Str)) if t.0 >= own && self.is_handler(*t) => return self.maybe(true),
            // Whatever can be called.
            (V::Inst(t, _), V::Inst(d, _)) if self.typ(*d).delegate && self.name_is(*t, &["Delegate", "MulticastDelegate"]) => Some(SAME),
            (V::Tuple(a, _), V::Tuple(b, _)) => {
                if a.len() != b.len() {
                    return None;
                }
                return a.iter().zip(b.iter()).map(|(p, v)| self.fit_more(p, v)).collect::<Option<Vec<u8>>>().map(|_| SAME);
            }
            (V::Inst(t, _), V::Tuple(..)) => (Some(*t) == self.w.root || t.0 >= own).then_some(SAME),
            (V::Tuple(..), V::Inst(..) | V::Prim(_) | V::Array(_)) => None,
            // What a type may be is not known where it is any: only itself goes there.
            (V::Param(..), V::Param(..)) if p == v => return Some(SAME),
            (V::Param(o, _), V::Param(..)) if self.strict || matches!(o, Own::T(_)) => {
                let b = self.bound(v);
                return self.fit_more(p, &b);
            }
            (V::Param(o, _), V::Prim(P::Nil)) if self.strict || matches!(o, Own::T(_)) => return self.maybe(true),
            (V::Param(o, _), V::Prim(_) | V::Inst(..) | V::Array(_) | V::Tuple(..) | V::Lambda(..) | V::Funs(_))
                if self.strict || matches!(o, Own::T(_)) =>
            {
                None
            }
            (V::Param(..), V::Prim(x)) if *x != P::Nil => match self.bound(p) {
                V::Param(..) | V::Unknown => Some(SAME),
                V::Inst(t, _) if Some(t) == self.w.root => Some(SAME),
                b => self.fit_more(&b, v),
            },
            // `Foo(byte b)` takes a `1`.
            (V::Prim(P::Num(a)), V::Prim(P::Num(b))) if *a < 10 && *b < 10 => return self.fit_as(p, v).or_else(|| self.maybe(true)),
            (V::Inst(t, _), V::Prim(P::Num(_))) if self.typ(*t).sort == Sort::Enum => return self.maybe(true),
            (V::Inst(a, x), V::Inst(..) | V::Array(_) | V::Prim(P::Str))
                if !x.is_empty() && self.as_kind(v, *a).is_some_and(|y| x.iter().zip(y.iter()).any(|(x, y)| self.is_apart(x, y))) =>
            {
                None
            }
            (V::Inst(t, _), V::Array(_)) => (Some(*t) == self.w.root || self.as_kind(v, *t).is_some()).then_some(SAME),
            (V::Inst(..) | V::Array(_) | V::Prim(_) | V::Tuple(..), V::Lambda(g, l)) => {
                if self.fit_lambda(p, (*g, *l)) {
                    Some(SAME)
                } else {
                    None
                }
            }
            (V::Inst(..), V::Funs(hs)) if self.taken(p).is_some() => {
                let (params, ret) = self.taken(p)?;
                let fits = hs.is_empty() || hs.iter().any(|h| self.handed_on(h, &params, &ret));
                fits.then_some(SAME)
            }
            // What is ours is known: what it is based on elsewhere is no kind of ours.
            (V::Inst(a, _), V::Inst(b, _)) if a.0 < own && b.0 < own && self.as_kind(v, *a).is_none() => None,

            // `var f = Foo; Bar(f)`
            (V::Inst(t, _), V::Funs(hs)) if hs.len() == 1 && (Some(*t) == self.w.root || self.name_is(*t, &["Delegate"])) => Some(SAME),
            _ => self.fit_as(p, v),
        };
        match r {
            Some(BOXED) => Some(SAME),
            None if matches!(p, V::Out(_)) || matches!(v, V::Out(_)) => self.maybe(true),
            None if !self.as_it_is && self.converts(p, v) => Some(SAME),
            r => r,
        }
    }

    /// Does it take the parts of a text one by one?
    fn is_handler(&self, t: Id) -> bool {
        if self.name_is(t, &["FormattableString", "IFormattable"]) {
            return true;
        }
        let d = self.typ(t).def.map(|d| &self.w.files[t.0 as usize].facts.defs[d as usize].name);
        self.typ(t).value && d.is_some_and(|n| n.ends_with("InterpolatedStringHandler"))
    }

    /// Can a `p` be made of `[a, b]`?
    fn fit_list(&mut self, p: &V) -> Option<u8> {
        let V::Inst(t, _) = p else {
            return match p {
                V::Prim(_) | V::Tuple(..) => None,
                V::Array(_) => Some(SAME),
                _ => self.maybe(true),
            };
        };
        if self.is_soft(p) {
            return self.maybe(true);
        }
        let up = self.supers(*t);
        let listed = up.0.iter().any(|(s, _)| self.name_is(*s, &["IEnumerable"]));
        match self.typ(*t).sort {
            _ if self.typ(*t).delegate || Some(*t) == self.w.root => None,
            Sort::Interface => {
                self.name_is(*t, &["IEnumerable", "IReadOnlyCollection", "IReadOnlyList", "ICollection", "IList"]).then_some(SAME)
            }
            _ if listed || self.name_is(*t, &["Span", "ReadOnlySpan"]) => Some(SAME),
            _ => self.maybe(!up.2),
        }
    }

    /// Of several functions handed on, those that suit what is to be taken and given.
    pub fn suited(&mut self, hits: Vec<Hit>, params: &[V], ret: &V) -> Vec<Hit> {
        let mut out = vec![];
        for h in &hits {
            let What::Fun(i) = h.what else { return hits };
            let id = (h.file, i);
            let fun = self.fun(id);
            let own = Own::F((h.file, fun.same.unwrap_or(i)));
            let all: Vec<V> = (0..fun.params.len()).map(|p| self.param(id, p)).collect();
            // What a type parameter is has to come from what it is given.
            let told = (0..fun.tparams.len() as u32).all(|p| all.iter().any(|v| self.has_param(v, own, p)));
            if told && self.handed_on(h, params, ret) {
                out.push(h.clone());
            }
        }
        if out.is_empty() { hits } else { out }
    }

    /// What argument `i` is to be where a delegate is called, or made.
    pub fn goal_held(&mut self, f: u32, e: Ix, i: u32) -> V {
        match &self.w.nom(f).exs[e as usize] {
            E::New(t, _) => match self.ty(f, *t) {
                V::Inst(t, a) if self.typ(t).delegate => V::Inst(t, a),
                _ => V::Unknown,
            },
            E::Call(c, ..) => {
                let v = self.ex(f, *c);
                self.taken(&v).and_then(|t| t.0.get(i as usize).cloned()).unwrap_or(V::Unknown)
            }
            _ => V::Unknown,
        }
    }

    /// Can function `h` stand for one that takes and gives these?
    fn handed_on(&mut self, h: &Hit, params: &[V], ret: &V) -> bool {
        let What::Fun(i) = h.what else { return true };
        let id = (h.file, i);
        let fun = self.fun(id);
        // One that is added to a type may be written with its object before it.
        if fun.on.is_some() {
            return fun.params.len() == params.len() || fun.params.len() + 1 == params.len();
        }
        if fun.params.len() != params.len() {
            return false;
        }
        let void = |v: &V| *v == V::Prim(P::Void);
        let gives = fun.ret.map_or(V::Unknown, |r| self.ty(id.0, r));
        if gives != V::Unknown && void(&gives) != void(ret) && (void(&gives) || *ret != V::Unknown) {
            return false;
        }
        let was = std::mem::take(&mut self.unsure);
        let fits = params.iter().enumerate().all(|(i, given)| {
            let p = self.param(id, i);
            let p = self.fill(&p, &h.env);
            holes(&p) > 0 || matches!(given, V::Param(..)) || self.fit(&p, given).is_some()
        });
        self.unsure = was;
        fits
    }

    /// Are these surely not the same, nor one a kind of the other?
    fn is_apart(&mut self, a: &V, b: &V) -> bool {
        let open = |v: &V| matches!(v, V::Unknown | V::Out(_)) || !self.strict && matches!(v, V::Param(..));
        if a == b || open(a) || open(b) {
            return false;
        }
        if self.is_soft(a) != self.is_soft(b) {
            return true;
        }
        let was = (self.unsure, self.loose);
        let apart = self.fit(a, b).is_none() && self.fit(b, a).is_none();
        (self.unsure, self.loose) = was;
        apart
    }

    /// Is there an `implicit operator`, of either of them, that makes a `p` of a `v`?
    fn converts(&mut self, p: &V, v: &V) -> bool {
        let (word, w) = (name("op_Implicit"), self.w);
        // One made for a `T` is there for a `T?` too.
        let inner = match v {
            V::Inst(_, a) if self.is_soft(v) => a.first().cloned(),
            _ => None,
        };
        let v = &inner.unwrap_or(v.clone());
        for of in [p, v] {
            let whole = if let V::Prim(P::Str) = of { self.w.text.map(|t| V::Inst(t, Rc::from([]))) } else { self.object(of) };
            let V::Inst(t, a) = whole.unwrap_or(of.clone()) else { continue };
            let env = self.env_of(t, &a);
            for (s, a) in self.supers(t).0.iter().filter(|s| w.more.casts.contains(&s.0)) {
                let a: Rc<[V]> = a.iter().map(|x| self.fill(x, &env)).collect();
                let env = self.env_of(*s, &a);
                for m in self.typ(*s).members.iter().filter(|m| m.name == word) {
                    let What::Fun(i) = m.what else { continue };
                    let (from, to) = (self.param((s.0, i), 0), self.fun((s.0, i)).ret.map_or(V::Unknown, |r| self.ty(s.0, r)));
                    let (from, to) = (self.fill(&from, &env), self.fill(&to, &env));
                    // A `0` goes where a `uint` is wanted.
                    let number = matches!((&from, v), (V::Prim(P::Num(_)), V::Prim(P::Num(b))) if *b < 10);
                    if (number || self.fit_plain(&from, v)) && self.fit_plain(p, &to) {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// Does it go there as it is?
    fn fit_plain(&mut self, p: &V, v: &V) -> bool {
        if self.is_soft(p) && !self.is_soft(v) {
            let V::Inst(_, a) = p else { return false };
            return self.fit_plain(&a[0].clone(), v);
        }
        let was = std::mem::take(&mut self.unsure);
        let fits = p == v || self.fit_as(p, v).is_some() && !self.unsure;
        self.unsure = was;
        fits
    }

    /// The same type, as far as that is said before the type parameters in `p` stand for anything?
    pub fn alike_yet(&self, p: &V, t: &V) -> bool {
        self.alike(p, t) || holes(p) > 0 && matches!((p, t), (V::Inst(a, _), V::Inst(b, _)) if a == b)
    }

    fn fit_lambda(&mut self, p: &V, l: Id) -> bool {
        let Some((params, ret)) = self.taken(p) else {
            // Only one that says what it takes is something by itself.
            let whole = self.fun(l).params.iter().all(|v| self.w.nom(l.0).vars[*v as usize].ty.is_some());
            let any =
                |t: &Id| Some(*t) == self.w.root || self.name_is(*t, &["Delegate", "LambdaExpression", "MulticastDelegate", "Expression"]);
            return whole && matches!(p, V::Inst(t, _) if any(t));
        };
        let lam = self.fun(l);
        if params.len() != lam.params.len() {
            return false;
        }
        for (p, v) in params.iter().zip(&lam.params) {
            if let Some(t) = self.w.nom(l.0).vars[*v as usize].ty {
                let t = self.ty(l.0, t);
                // One with a name may take more than it is given; it says what it gives.
                let fits = if lam.ret.is_some() { self.fit(&t, p).is_some() } else { self.alike_yet(p, &t) };
                if !matches!(p, V::Param(..)) && !fits {
                    return false;
                }
            }
        }
        let void = ret == V::Prim(P::Void);
        // One with a name says what it gives, however it is written.
        if let Some(r) = lam.ret {
            let r = self.ty(l.0, r);
            let was = std::mem::take(&mut self.unsure);
            let fits = r == V::Unknown || if void || r == V::Prim(P::Void) { ret == r } else { self.fit(&ret, &r).is_some() };
            self.unsure = was;
            return fits;
        }
        // Waited for, `Task` is nothing and `Task<T>` a `T`.
        let bare = matches!(&ret, V::Inst(t, a) if a.is_empty() && self.name_is(*t, &["Task", "ValueTask"]));
        if lam.has_body {
            if lam.gives.is_empty() || void || self.shy.is_some() {
                let open = matches!(&ret, V::Param(..) | V::Unknown);
                return lam.throws || lam.is_async && open || lam.gives.is_empty() == (void || lam.is_async && bare);
            }
            let want = if lam.is_async { self.awaited(&ret) } else { ret };
            let was = std::mem::take(&mut self.unsure);
            let fits = lam.gives.iter().all(|e| {
                let v = self.ex(l.0, *e);
                self.fit(&want, &v).is_some()
            });
            self.unsure = was;
            return fits;
        }
        if void {
            return lam.does || lam.throws;
        }
        if self.shy.is_some() {
            return true;
        }
        let e = lam.gives.first().copied().unwrap_or(0);
        let v = self.ex(l.0, e);
        let nothing = v == V::Prim(P::Void);
        if lam.is_async {
            return nothing == bare || bare && lam.does;
        }
        if nothing || matches!(ret, V::Param(..) | V::Unknown) {
            return !nothing;
        }
        let was = std::mem::take(&mut self.unsure);
        let fits = self.fit(&ret, &v).is_some();
        self.unsure = was;
        fits
    }

    // ── What a type has to have ───────────────────────────────────────────

    pub fn contract_all(&mut self, t: Id, out: &mut Links) {
        if self.w.more.whole(t) != t {
            return;
        }
        let own = self.w.own as u32;
        let whole = [t];
        let w = self.w;
        let parts: &[Id] = w.more.parts(t).unwrap_or(&whole);
        let supers = self.supers(t);
        let none = self.none.clone();
        let ups: Vec<(Id, Env)> = supers.0.iter().filter(|s| !parts.contains(&s.0)).map(|(s, a)| (*s, self.env_of(*s, a))).collect();
        for p in parts {
            for m in self.typ(*p).members.iter().filter(|m| !m.is_static) {
                let (def, instead) = match m.what {
                    What::Fun(i) if !self.fun((p.0, i)).is_new => (self.fun((p.0, i)).def, self.fun((p.0, i)).instead),
                    What::Var(i) => (w.nom(p.0).vars[i as usize].def, m.instead),
                    _ => continue,
                };
                let Some(def) = def.map(|def| Gid { file: p.0, def }) else { continue };
                if instead > 0 && m.private {
                    out.shut.push((def, instead));
                    continue;
                }
                // `void IFoo.Bar()`: only of that one.
                let only = m.of.map(|o| self.ty(p.0, o));
                // Those of a record nobody writes.
                if ["PrintMembers", "EqualityContract"].iter().any(|n| m.name == name(n)) {
                    continue;
                }
                let mut stray = instead > 0 && supers.2 && !supers.0.iter().any(|s| self.may_have(s.0, m.name));
                if let Some(V::Inst(i, _)) = &only {
                    let up = self.supers(*i);
                    // One interface of the library may be there twice, each time of something else.
                    let count = |s: &Self, f: u32, what: What| if let What::Fun(g) = what { s.fun((f, g)).params.len() } else { 0 };
                    let mine = count(self, p.0, m.what);
                    let has = |s: &Self, up: Id| {
                        s.may_have(up, m.name)
                            || up.0 >= own && s.typ(up).members.iter().any(|b| b.name == m.name && count(s, up.0, b.what) == mine)
                    };
                    stray = up.2 && (supers.2 || ups.iter().any(|u| u.0 == *i)) && !up.0.iter().any(|s| has(self, s.0));
                }
                for (up, env) in &ups {
                    if matches!(&only, Some(V::Inst(i, _)) if i != up && !self.supers(*i).0.iter().any(|s| s.0 == *up)) {
                        continue;
                    }
                    for b in self.typ(*up).members.iter().filter(|b| b.name == m.name && !b.is_static && !b.private && b.of.is_none()) {
                        if !self.stands_for((p.0, m.what), &none, (up.0, b.what), env) {
                            continue;
                        }
                        stray = false;
                        let to = match b.what {
                            _ if up.0 >= own => {
                                out.outward.insert(def);
                                continue;
                            }
                            What::Fun(j) => self.fun((up.0, j)).def,
                            What::Var(j) => w.nom(up.0).vars[j as usize].def,
                            What::Type(_) => None,
                        };
                        out.overrides.extend(to.map(|to| (def, Gid { file: up.0, def: to })));
                    }
                }
                // One interface may be there twice, each time of something else.
                let twice = parts.iter().flat_map(|p| self.typ(*p).bases.iter().map(|b| (p.0, *b))).collect::<Vec<_>>();
                let same = |s: &mut Self, f: u32, b: Ix| matches!((s.ty(f, b), &only), (V::Inst(a, _), Some(V::Inst(b, _))) if a == *b);
                let twice = stray && twice.into_iter().filter(|(f, b)| same(self, *f, *b)).count() > 1;
                if stray && !twice {
                    let line = self.w.files[p.0 as usize].facts.defs[def.def as usize].line;
                    out.strays.push((def, if instead > 0 { instead } else { line }));
                }
            }
        }
        let ty = self.typ(t);
        let open = supers.0.iter().any(|s| s.0.0 < own && (self.typ(s.0).open || w.more.lone.contains(&s.0)));
        if !supers.2 || open || !matches!(ty.sort, Sort::Class | Sort::Abstract) {
            return;
        }
        // What a class it is based on says it is, that one has to see to.
        let (mut faces, mut seen): (FxHashMap<Id, Id>, FxHashSet<Id>) = Default::default();
        for (p, b) in parts.iter().flat_map(|p| w.nom(p.0).types[p.1 as usize].bases.iter().map(|b| (*p, *b))) {
            let V::Inst(b, _) = self.ty(p.0, b) else { continue };
            let all = self.supers(b);
            for (s, _) in &all.0 {
                faces.entry(*s).or_insert(p);
            }
            match self.typ(b).sort {
                Sort::Interface => {}
                // An abstract one may leave its own kind to others, but not an interface.
                Sort::Abstract => seen.extend(all.0.iter().map(|s| s.0).filter(|s| self.typ(*s).sort == Sort::Interface)),
                _ => seen.extend(all.0.iter().map(|s| s.0)),
            }
        }
        for (up, env) in ups.iter() {
            let abst = self.typ(*up);
            let face = abst.sort == Sort::Interface;
            // Said of the part that says it is one.
            let Some(t) = faces.get(up).copied().filter(|_| !seen.contains(up)) else { continue };
            let ty = self.typ(t);
            if abst.sort == Sort::Class || abst.delegate || abst.sort == Sort::Abstract && ty.sort == Sort::Abstract {
                continue;
            }
            // Read from another version than the one asked for, it may ask for other things.
            if abst.open && up.0 >= own {
                continue;
            }
            for b in abst.members.iter().filter(|b| !b.is_static && b.of.is_none()) {
                let need = match b.what {
                    What::Fun(j) => self.fun((up.0, j)).def.filter(|_| !self.fun((up.0, j)).has_body && !self.fun((up.0, j)).is_new),
                    What::Var(j) => w.nom(up.0).vars[j as usize].def.filter(|_| b.needed),
                    What::Type(_) => None,
                };
                let Some(member) = need else { continue };
                let mut named = false;
                // Another from outside may have it, written down or not.
                let mut done = supers
                    .0
                    .iter()
                    .any(|s| s.0 != *up && s.0.0 >= own && self.typ(s.0).sort != Sort::Interface && self.may_have(s.0, b.name));
                for (s, a) in supers.0.iter().filter(|s| s.0 != *up) {
                    let senv = self.env_of(*s, a);
                    let there = self.typ(*s);
                    for m in there.members.iter().filter(|m| m.name == b.name && !m.is_static) {
                        let real = match m.what {
                            What::Fun(i) => self.fun((s.0, i)).has_body,
                            _ => !m.needed,
                        };
                        // An abstract class may leave it to its own kind again.
                        if !real && (there.sort != Sort::Abstract || ty.sort != Sort::Abstract)
                            || there.sort == Sort::Interface && m.of.is_none()
                        {
                            continue;
                        }
                        named |= parts.contains(s);
                        // Of one from outside only that it does is known.
                        if there.sort == Sort::Interface && s.0 >= own {
                            done |= m.of.is_some_and(|o| matches!(self.ty(s.0, o), V::Inst(i, _) if i == *up));
                            continue;
                        }
                        // It has to be public, unless it says whose it is.
                        let hidden = m.private || matches!(m.what, What::Fun(i) if self.fun((s.0, i)).kept);
                        if face && hidden && m.of.is_none() {
                            continue;
                        }
                        let meant = m
                            .of
                            .is_none_or(|o| matches!(self.ty(s.0, o), V::Inst(i, _) if i == *up) || matches!(self.ty(s.0, o), V::Out(_)));
                        let mut stands = meant && self.stands_for((s.0, m.what), &senv, (up.0, b.what), env);
                        if face && let (true, What::Fun(i), What::Fun(j)) = (stands, m.what, b.what) {
                            stands = self.gives_same((s.0, i), &senv, (up.0, j), env);
                        }
                        done |= stands;
                    }
                }
                if !done {
                    let by = ty.def.map(|def| Gid { file: t.0, def });
                    let line = by.map_or(ty.line, |g| self.w.files[t.0 as usize].facts.defs[g.def as usize].line);
                    if line > 0 {
                        out.lacking.push(Lack { file: t.0, line, member: Gid { file: up.0, def: member }, by, differs: named, made: None });
                    }
                }
            }
        }
    }

    /// May both give the same type? What an interface asks for has to be given to the letter.
    fn gives_same(&mut self, a: Id, ae: &Env, b: Id, be: &Env) -> bool {
        let (Some(x), Some(y)) = (self.fun(a).ret, self.fun(b).ret) else { return true };
        let (x, y) = (self.ty(a.0, x), self.ty(b.0, y));
        match (self.fill(&x, ae), self.fill(&y, be)) {
            (V::Inst(x, _), V::Inst(y, _)) => x == y,
            (V::Prim(x), V::Prim(y)) => x == y,
            _ => true,
        }
    }

    /// Is the one, by its parameters, what the other asks for?
    fn stands_for(&mut self, a: (u32, What), ae: &Env, b: (u32, What), be: &Env) -> bool {
        match (a.1, b.1) {
            (What::Fun(i), What::Fun(j)) => self.same_signature((a.0, i), ae, (b.0, j), be),
            (What::Var(_), What::Var(_)) => true,
            _ => false,
        }
    }

    /// Library type `n`, whatever the project declares by that name.
    fn library_type(&self, space: &str, n: Name) -> Option<Id> {
        self.w.of_library(space, n)
    }

    /// The type a value of type parameter `p` is given as `v`.
    pub fn as_given(&self, p: &V, v: &V) -> V {
        match (p, v) {
            (V::Param(Own::F(_), _), V::Lambda(..) | V::Funs(_) | V::Unknown | V::Prim(P::Nil)) => p.clone(),
            (V::Param(Own::F(_), _), _) => v.clone(),
            _ => p.clone(),
        }
    }
}
