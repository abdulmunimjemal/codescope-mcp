//! What the names in C and C++ mean, as seen from each file through what it includes.
//! A header is also seen through the files that include it, as it may count on them for
//! what it does not include itself.

use super::*;
use crate::link::{Dest, Edge, File, Gid, Links, Misfit};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;
use std::sync::Arc;

/// A declaration: its file and its number there.
type Id = (u32, Ix);

#[derive(Debug, Clone, PartialEq)]
enum V {
    Unknown,
    Prim(P),
    /// A struct, union, class or enum: by number in its file, and what its template is given.
    Rec(Id, Rc<[V]>),
    Ptr(Rc<V>),
    Fn(u32, Ix),
    Funs(Rc<[Id]>),
    Any(Rc<[V]>),
    /// The type itself, as in `Foo::bar`.
    Type(Rc<V>),
    /// Something of the C++ library.
    Std(Name, Rc<[V]>),
    /// Said to be somewhere that is not known.
    Out,
}

#[derive(Default, Debug)]
struct Found {
    hits: Vec<Id>,
    /// The type of what it is asked of is not known, or not in full.
    unknown: bool,
    /// That type is known in full and has none.
    absent: bool,
    /// Not in every build, or the system may have one that has it.
    weak: bool,
    /// Of a base, where the class may well have its own that is not seen.
    far: bool,
}

/// The files seen from one place.
#[derive(Default, Clone)]
struct View {
    files: Vec<u64>,
    /// Those that are there in every build.
    firm: Vec<u64>,
    list: Vec<u32>,
    heads: FxHashSet<u16>,
    /// A header of the C++ library.
    cpp: bool,
    /// Which of them, see [`super::libc::std_bit`].
    std: u128,
    /// Every header in it is known.
    whole: bool,
    /// What the conditions around those that are not known have to do with.
    odd: FxHashSet<Name>,
    /// Those that are not known: the file and the branch they are asked for in.
    miss: Vec<(u32, u32)>,
    /// Those that are not here, but of which it is known what they have.
    lent: Vec<(u32, u32)>,
    /// The folders those are asked for in: `folly/Executor.h` is from a library that has a space `folly`.
    outer: FxHashSet<Name>,
    /// One of them is only the likeliest of several.
    doubt: bool,
    /// One is made by the build, for macros.
    config: bool,
    /// One is of a test library: macros, and spaces of its own.
    tests: bool,
    /// Those that are there without anything that is not known coming along in the same branch.
    clear: Vec<u64>,
}

impl View {
    fn has(&self, f: u32) -> bool {
        self.files[f as usize / 64] >> (f % 64) & 1 == 1
    }

    fn is_clear(&self, f: u32) -> bool {
        self.clear.get(f as usize / 64).is_some_and(|w| w >> (f % 64) & 1 == 1)
    }

    fn is_firm(&self, f: u32) -> bool {
        self.firm[f as usize / 64] >> (f % 64) & 1 == 1
    }
}

type Twins = FxHashMap<(Name, (u64, Option<Name>)), Vec<Id>>;

struct World<'g> {
    files: &'g [File],
    own: usize,
    /// By space and name.
    names: FxHashMap<(u64, Name), Vec<Id>>,
    /// Definitions of functions and variables that other files see.
    made: FxHashMap<Name, Vec<Id>>,
    /// Structs with all that is in them.
    tags: FxHashMap<Name, Vec<Id>>,
    /// `void Foo::bar()`
    outs: FxHashMap<Name, Vec<Id>>,
    /// `using namespace`, by the space it is written in.
    usings: FxHashMap<u64, Vec<Id>>,
    /// Those of them that stand in a function.
    inner: FxHashSet<Id>,
    /// Which files include each.
    by: Vec<Vec<u32>>,
    build: Option<&'g FxHashSet<Name>>,
    /// What half of all conditions have to do with: the name of the project.
    common: FxHashSet<Name>,
    /// Asked about in some `#if`.
    asked: FxHashSet<Name>,
    spaces: std::sync::OnceLock<FxHashMap<u64, Vec<u32>>>,
    called: std::sync::OnceLock<FxHashMap<Name, Vec<Id>>>,
    said: std::sync::OnceLock<FxHashSet<Name>>,
    starts: std::sync::OnceLock<FxHashMap<String, u32>>,
    in_macros: std::sync::OnceLock<FxHashMap<Name, FxHashSet<Name>>>,
    macros_in: std::sync::OnceLock<FxHashMap<Name, Vec<Name>>>,
    twins: std::sync::OnceLock<Twins>,
    inlines: FxHashMap<u64, u64>,
    /// A macro opens some namespace: what is in it does not seem to be.
    hazy: Vec<(u32, Vec<Name>)>,
    /// What each file sees.
    views: Vec<std::sync::OnceLock<Arc<View>>>,
}

const STD: Name = name("std");
const TESTS: [Name; 5] = [name("testing"), name("Catch"), name("doctest"), name("benchmark"), name("boost")];
const ITERATOR: Name = name("iterator");
const ITERATORS: [Name; 4] = [ITERATOR, name("const_iterator"), name("reverse_iterator"), name("const_reverse_iterator")];

fn c(f: &File) -> Option<&C> {
    f.facts.c.as_deref()
}

impl<'g> World<'g> {
    fn new(files: &'g [File], own: usize) -> Self {
        let mut w = World {
            files,
            own,
            names: FxHashMap::default(),
            made: FxHashMap::default(),
            tags: FxHashMap::default(),
            outs: FxHashMap::default(),
            usings: FxHashMap::default(),
            inner: FxHashSet::default(),
            by: vec![vec![]; files.len()],
            build: files.iter().find_map(|f| c(f)?.build.as_ref()),
            common: {
                let mut n: FxHashMap<Name, usize> = FxHashMap::default();
                let all = files.iter().filter_map(c).flat_map(|c| &c.about[c.about.len().min(1)..]);
                let count =
                    all.inspect(|a| a.iter().collect::<FxHashSet<_>>().into_iter().for_each(|w| *n.entry(*w).or_default() += 1)).count();
                n.into_iter().filter(|(w, n)| *n > 4 && n * 3 > count && *w != name("WINDOWS")).map(|(w, _)| w).collect()
            },
            asked: files
                .iter()
                .filter_map(c)
                .flat_map(|c| &c.refs)
                .filter_map(|p| if let R::Cond(n) = p.r { Some(n) } else { None })
                .collect(),
            spaces: std::sync::OnceLock::new(),
            called: std::sync::OnceLock::new(),
            said: std::sync::OnceLock::new(),
            starts: std::sync::OnceLock::new(),
            in_macros: std::sync::OnceLock::new(),
            macros_in: std::sync::OnceLock::new(),
            twins: std::sync::OnceLock::new(),
            hazy: files
                .iter()
                .enumerate()
                .filter_map(|(i, f)| Some((i as u32, c(f)?)))
                .filter(|(_, c)| c.cpp)
                .flat_map(|(i, c)| c.macros.iter().filter(|m| !m.opens.is_empty()).map(move |m| (i, m)))
                .map(|(i, m)| {
                    // `#define SPACE foo` and `#define BEGIN namespace SPACE {`
                    let to = |(c, m): (&C, &Macro), n: Name| match c.exs.get(m.value as usize) {
                        Some(E::Name(to, _)) if m.name == n && m.params.is_none() && !m.odd => Some(*to),
                        _ => None,
                    };
                    let all = || files.iter().filter_map(c).flat_map(|c| c.macros.iter().map(move |m| (c, m)));
                    let more = m.opens.iter().flat_map(|n| all().filter_map(|x| to(x, *n)).collect::<Vec<_>>());
                    (i, m.opens.iter().copied().chain(more).collect())
                })
                .collect(),
            inlines: FxHashMap::default(),
            views: (0..files.len()).map(|_| std::sync::OnceLock::new()).collect(),
        };
        // What a macro opens is taken as the outside of everything, whoever opens it.
        let opened: FxHashSet<Name> = w.hazy.iter().flat_map(|h| &h.1).copied().filter(|n| *n != STD).collect();
        for (k, path) in files.iter().filter_map(c).flat_map(|c| &c.paths).filter(|p| opened.contains(&p.1[0])) {
            w.inlines.insert(*k, path.iter().skip_while(|n| opened.contains(n)).fold(0, |k, n| step(k, *n)));
        }
        w.inlines.extend(opened.iter().map(|n| (step(0, *n), 0)));
        for (k, up) in files.iter().filter_map(c).flat_map(|c| c.inlines.iter().copied()) {
            let up = w.at(up);
            w.inlines.insert(k, up);
        }
        for (i, f) in files.iter().enumerate() {
            let Some(c) = c(f) else { continue };
            let i = i as u32;
            // One that includes every source is another way to build them, not where they belong.
            let all = c.includes.iter().filter(|i| i.cond == 0 && is_source(&i.path)).count() > 5;
            for d in f.dests.values() {
                if let Dest::File(t) = d
                    && !(all && is_source(&files[*t as usize].path))
                    && !w.by[*t as usize].contains(&i)
                {
                    w.by[*t as usize].push(i);
                }
            }
            for &d in &c.top {
                let x = &c.decls[d as usize];
                if x.of.is_some() {
                    w.outs.entry(x.name).or_default().push((i, d));
                    continue;
                }
                let k = w.space_of(c, x.scope);
                w.names.entry((k, x.name)).or_default().push((i, d));
                let shared = match x.sort {
                    Sort::Fun => x.body && !x.is_static,
                    Sort::Var => !x.is_static && !x.is_extern,
                    _ => false,
                };
                if shared {
                    w.made.entry(x.name).or_default().push((i, d));
                }
            }
            for (d, x) in c.decls.iter().enumerate().filter(|(_, x)| x.sort == Sort::Tag && x.body && x.def.is_some()) {
                w.tags.entry(x.name).or_default().push((i, d as u32));
            }
            for (s, x) in c.scopes.iter().enumerate().filter(|(_, x)| !x.usings.is_empty()) {
                if matches!(x.around, Around::File | Around::Space(_)) {
                    let k = w.space_of(c, s as u32);
                    w.usings.entry(k).or_default().extend(x.usings.iter().map(|t| (i, *t)));
                    if x.up.is_some_and(|u| c.scopes[u as usize].around == x.around) {
                        w.inner.extend(x.usings.iter().map(|t| (i, *t)));
                    }
                }
            }
        }
        w
    }

    /// The key a space goes by: one that is inline by that of the one around it.
    fn at(&self, k: u64) -> u64 {
        self.inlines.get(&k).copied().unwrap_or(k)
    }

    fn space_of(&self, c: &C, s: Ix) -> u64 {
        self.at(space_of(c, s))
    }

    fn c(&self, f: u32) -> &'g C {
        c(&self.files[f as usize]).expect("a file of this kind")
    }

    fn decl(&self, d: Id) -> &'g Decl {
        &self.c(d.0).decls[d.1 as usize]
    }

    fn rec(&self, r: Id) -> &'g Rec {
        &self.c(r.0).recs[r.1 as usize]
    }

    fn seen(&self, f: u32) -> &Arc<View> {
        self.views[f as usize].get_or_init(|| Arc::new(self.view(&[f])))
    }

    /// Everything `from` include, directly or not.
    fn view(&self, from: &[u32]) -> View {
        let none = vec![0; self.files.len().div_ceil(64)];
        let mut v = View { files: none.clone(), firm: none, whole: true, ..View::default() };
        let mut todo = from.to_vec();
        let mut later = vec![];
        let mut firm = true;
        loop {
            let Some(f) = todo.pop() else {
                if later.is_empty() {
                    break;
                }
                firm = false;
                todo.append(&mut later);
                continue;
            };
            if v.has(f) {
                continue;
            }
            v.firm[f as usize / 64] |= (firm as u64) << (f % 64);
            v.files[f as usize / 64] |= 1 << (f % 64);
            v.list.push(f);
            let file = &self.files[f as usize];
            let c = self.c(f);
            v.config |= c.config;
            let miss = |v: &mut View, i: &Include| {
                v.odd.extend(c.about.get(i.cond as usize).into_iter().flatten());
                let known = (!i.quoted || i.path.contains('/')) && super::outside::is_known(&i.path);
                if known { &mut v.lent } else { &mut v.miss }.push((f, i.cond));
                v.outer.extend(i.path.split_once('/').map(|(lib, _)| name(lib)));
            };
            for i in &c.includes {
                let spec: Str = format!("{}{}", if i.quoted { '"' } else { '<' }, i.path).into();
                match file.dests.get(&spec) {
                    Some(Dest::File(t)) => {
                        v.doubt |= file.nowhere.contains(&spec);
                        if i.cond != 0 { later.push(*t) } else { todo.push(*t) }
                    }
                    _ if i.path.is_empty() => miss(&mut v, i),
                    _ => match super::libc::header(&i.path) {
                        Some(h) => _ = v.heads.insert(h),
                        None if super::libc::is_cpp(&i.path) => (v.cpp, v.std) = (true, v.std | super::libc::std_bit(&i.path)),
                        None if super::libc::is_of_compiler(&i.path) => {}
                        None if super::libc::is_for_tests(&i.path) => (v.tests, v.cpp) = (true, true),
                        None => miss(&mut v, i),
                    },
                }
            }
        }
        v.whole = v.miss.is_empty() || !self.is_cut_short(&v, from);
        if v.whole && !v.miss.is_empty() {
            v.clear = self.clear(&v, from);
        }
        v
    }

    /// What `from` lead to without a branch that has a header in it that is not known.
    fn clear(&self, v: &View, from: &[u32]) -> Vec<u64> {
        let lost: FxHashSet<(u32, u32)> = v.miss.iter().copied().collect();
        let mut out = vec![0; v.files.len()];
        let mut todo = from.to_vec();
        while let Some(f) = todo.pop() {
            if out[f as usize / 64] >> (f % 64) & 1 == 1 {
                continue;
            }
            out[f as usize / 64] |= 1u64 << (f % 64);
            let dests = &self.files[f as usize].dests;
            for i in self.c(f).includes.iter().filter(|i| i.cond == 0 || !lost.contains(&(f, i.cond))) {
                if let Some(Dest::File(t)) = dests.get(&*format!("{}{}", if i.quoted { '"' } else { '<' }, i.path)) {
                    todo.push(*t);
                }
            }
        }
        out
    }

    /// Does one of `from` need a header that is not known, whichever way each `#if` goes?
    fn is_cut_short(&self, v: &View, from: &[u32]) -> bool {
        let lost: FxHashSet<(u32, u32)> = v.miss.iter().copied().collect();
        let mut short: FxHashSet<u32> = FxHashSet::default();
        loop {
            let before = short.len();
            for &f in &v.list {
                if short.contains(&f) {
                    continue;
                }
                let c = self.c(f);
                let dests = &self.files[f as usize].dests;
                let to = |i: &Include| match dests.get(&*format!("{}{}", if i.quoted { '"' } else { '<' }, i.path)) {
                    Some(Dest::File(t)) => Some(*t),
                    _ => None,
                };
                let mut gone: Vec<u32> = vec![];
                for i in &c.includes {
                    if lost.contains(&(f, i.cond)) || to(i).is_some_and(|t| short.contains(&t)) {
                        if !gone.contains(&i.cond) {
                            gone.push(i.cond);
                        }
                    }
                }
                // Where each branch of an `#if` has one, so has what is around it.
                let mut n = 0;
                while let Some(&(up, fork)) = gone.get(n).and_then(|g| c.within.get(*g as usize)) {
                    n += 1;
                    let all = gone.iter().filter(|g| c.within[**g as usize].1 == fork).count();
                    if fork.0 != 0 && all as u32 == fork.1 && !gone.contains(&up) {
                        gone.push(up);
                    }
                }
                let is_short = gone.contains(&0);
                if is_short {
                    short.insert(f);
                }
            }
            if short.len() == before {
                return from.iter().any(|f| short.contains(f));
            }
        }
    }

    /// Every file that includes `f`, directly or not.
    fn above(&self, f: u32) -> Vec<u32> {
        let mut seen: FxHashSet<u32> = [f].into_iter().collect();
        let mut todo = vec![f];
        while let Some(x) = todo.pop() {
            todo.extend(self.by[x as usize].iter().filter(|y| seen.insert(**y)));
        }
        seen.remove(&f);
        let mut out: Vec<u32> = seen.into_iter().collect();
        out.sort_unstable();
        out
    }

    fn gid(&self, d: Id) -> Option<Gid> {
        Some(Gid { file: d.0, def: self.decl(d).def? })
    }
}

/// The namespace scope `s` is in.
fn space_of(c: &C, s: Ix) -> u64 {
    let mut s = Some(s);
    while let Some(i) = s {
        if let Around::Space(k) = c.scopes[i as usize].around {
            return k;
        }
        s = c.scopes[i as usize].up;
    }
    0
}

/// Adds what the files of the two languages refer to.
pub fn link(files: &[File], own: usize, out: &mut Links) {
    let mine: Vec<u32> = (0..own as u32).filter(|f| c(&files[*f as usize]).is_some()).collect();
    if mine.is_empty() {
        return;
    }
    let w = World::new(files, own);
    let parts: Vec<Links> = mine
        .par_iter()
        .map(|f| {
            let mut l = Links::default();
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Eval::new(&w, *f).file(&mut l)));
            if done.is_err() {
                l = Links::default();
                l.failed.push(*f);
            }
            l
        })
        .collect();
    let mut used: FxHashSet<Gid> = FxHashSet::default();
    let mut bare = vec![];
    for p in parts {
        used.extend(p.edges.iter().map(|e| e.to));
        out.edges.extend(p.edges);
        out.possible.extend(p.possible);
        out.absent.extend(p.absent);
        out.undeclared.extend(p.undeclared);
        out.apart.extend(p.apart);
        out.doubtful.extend(p.doubtful);
        out.loose.extend(p.loose);
        out.inherited.extend(p.inherited);
        out.misfits.extend(p.misfits);
        out.strays.extend(p.strays);
        out.lacking.extend(p.lacking);
        out.overrides.extend(p.overrides);
        out.parts.extend(p.parts);
        out.odd.extend(p.odd);
        out.failed.extend(p.failed);
        out.limited += p.limited;
        bare.extend(p.orphans);
    }
    out.lacking.sort_unstable();
    out.lacking.dedup();
    out.orphans.extend(bare.into_iter().filter(|g| used.contains(g)));
}

/// What the engine believes about every reference on a line. For debugging.
pub fn explain(files: &[File], own: usize, f: u32, line: u32) -> String {
    use std::fmt::Write;
    let w = World::new(files, own);
    let mut ev = Eval::new(&w, f);
    let facts = &files[f as usize].facts;
    let c = w.c(f);
    let mut out = format!("cpp={} whole={} files={}\n", c.cpp, ev.near.whole, ev.near.list.len());
    for g in &ev.near.list {
        for i in &w.c(*g).includes {
            let spec: Str = format!("{}{}", if i.quoted { '"' } else { '<' }, i.path).into();
            if files[*g as usize].nowhere.contains(&spec) {
                let _ = writeln!(out, "  one of several: {} in {}", i.path, files[*g as usize].path);
            }
            if !matches!(files[*g as usize].dests.get(&spec), Some(Dest::File(_)))
                && !super::libc::is_known(&i.path)
                && !super::outside::is_known(&i.path)
            {
                let _ = writeln!(out, "  not known: {} in {} branch {}", i.path, files[*g as usize].path, i.cond);
            }
        }
    }
    for (v, what) in [(Some(&*ev.near), "near"), (ev.wide.as_ref(), "wide")] {
        let Some(v) = v else { continue };
        let _ = writeln!(out, "  {what}: whole={} doubt={} tests={} config={} miss={:?}", v.whole, v.doubt, v.tests, v.config, v.miss);
    }
    for (i, r) in facts.refs.iter().enumerate().filter(|(_, r)| r.line == line) {
        let Target::Nom(_, n) = r.target else { continue };
        let p = c.refs[i];
        ev.steps = 0;
        let found = ev.meaning(p.r);
        let word = c.words.get(&n).map_or("", |s| s);
        let _ = writeln!(
            out,
            "{word} {:?} {:?} soft={} unknown={} absent={} weak={}",
            r.kind, p.r, p.soft, found.unknown, found.absent, found.weak
        );
        if found.hits.is_empty() {
            let about: Vec<&Name> = c.about.get(p.cond as usize).into_iter().flatten().filter(|a| ev.near.odd.contains(a)).collect();
            let _ = writeln!(out, "   about {about:?}");
            let claim = ev.claim(n, word, &p, r);
            let (why, given) = (ev.why, ev.is_given(&p));
            let _ = writeln!(
                out,
                "   {:?} ({}) cond={} doubt={} whole={} given={}",
                claim,
                why,
                p.cond,
                ev.is_doubtful(),
                ev.is_whole(),
                given
            );
        }
        for h in found.hits.iter().take(6) {
            let d = w.decl(*h);
            let _ = writeln!(out, "   {:?} {}:{} -> {:?}", d.sort, files[h.0 as usize].path, d.line, ev.targets(*h));
        }
        let e = match p.r {
            R::Ex(e) => e,
            R::Call(x) => c.calls[x as usize].callee,
            _ => continue,
        };
        if let E::Member(o, _) | E::Arrow(o, _) = c.exs[e as usize] {
            let v = ev.ex(f, o);
            let _ = writeln!(out, "   on {:?} = {}", c.exs[o as usize], ev.show(&v));
        }
    }
    out
}

const MAX_DEPTH: u32 = 80;
const MAX_STEPS: u32 = 40_000;

struct Eval<'w, 'g> {
    w: &'w World<'g>,
    /// The file at hand.
    f: u32,
    cpp: bool,
    near: Arc<View>,
    /// Of a header: what is there where it is included.
    wide: Option<View>,
    /// The sources that include it.
    by: Vec<u32>,
    exs: FxHashMap<Id, V>,
    tys: FxHashMap<Id, V>,
    looks: FxHashMap<(u64, Name), Rc<[Id]>>,
    depth: u32,
    steps: u32,
    why: u32,
    elsewhere: bool,
    /// Classes that were asked whether they have all they must.
    checked: Vec<Id>,
}

impl<'w, 'g> Eval<'w, 'g> {
    fn new(w: &'w World<'g>, f: u32) -> Self {
        let mut near = w.seen(f).clone();
        let is_c = w.files[f as usize].path.ends_with(".c");
        if is_c && near.list.iter().any(|x| w.c(*x).cpp) {
            // One of them was read as C++: what is in it for C is not seen.
            Arc::make_mut(&mut near).whole = false;
        }
        let above = w.above(f);
        let by = above.iter().filter(|x| is_source(&w.files[**x as usize].path) && w.by[**x as usize].is_empty()).copied().collect();
        let wide = (!above.is_empty()).then(|| w.view(&above));
        let mut me = Eval {
            w,
            f,
            // Nothing in a header may tell, but who includes it does.
            cpp: w.c(f).cpp || !is_c && near.list.iter().any(|x| w.c(*x).cpp) || !above.is_empty() && above.iter().all(|x| w.c(*x).cpp),
            near,
            wide,
            by,
            exs: FxHashMap::default(),
            tys: FxHashMap::default(),
            looks: FxHashMap::default(),
            depth: 0,
            steps: 0,
            why: 0,
            checked: vec![],
            elsewhere: false,
        };
        me.elsewhere = me.is_elsewhere();
        me
    }

    fn show(&self, v: &V) -> String {
        match v {
            V::Rec(r, a) => {
                let x = self.w.rec(*r);
                let n = self.w.c(r.0).words.get(&x.name).map_or("?", |s| s);
                let d = x.decl.and_then(|d| self.w.c(r.0).decls[d as usize].def);
                let n = d.map_or(n, |d| &self.w.files[r.0 as usize].facts.defs[d as usize].name);
                format!("{n}<{}>{}", a.iter().map(|v| self.show(v)).collect::<Vec<_>>().join(", "), if x.open { " open" } else { "" })
            }
            V::Ptr(v) => format!("{}*", self.show(v)),
            V::Any(v) => v.iter().map(|v| self.show(v)).collect::<Vec<_>>().join(" | "),
            _ => format!("{v:?}").chars().take(200).collect(),
        }
    }

    /// Was some header taken for want of a better one?
    fn is_doubtful(&self) -> bool {
        self.near.doubt || self.wide.as_ref().is_some_and(|w| w.doubt)
    }

    /// Is this file for one system, whose headers are asked for in an `#if`?
    fn is_elsewhere(&self) -> bool {
        let path = self.w.files[self.f as usize].path.to_ascii_lowercase();
        let odd = |v: &View| {
            !(v.odd.is_empty() && v.miss.is_empty() && v.lent.is_empty())
                && (path.contains("win")
                    || path.contains("msvc")
                    || v.list.iter().any(|f| {
                        let c = self.w.c(*f);
                        v.odd.iter().filter_map(|n| c.words.get(n)).any(|w| {
                            let w = w.trim_matches('_').to_ascii_lowercase();
                            w.len() > 3 && path.contains(&w)
                        })
                    }))
        };
        odd(&self.near) || self.wide.as_ref().is_some_and(odd)
    }

    fn is_whole(&self) -> bool {
        self.near.whole && self.wide.as_ref().is_none_or(|w| w.whole)
    }

    // ── Every reference ───────────────────────────────────────────────────

    fn file(&mut self, out: &mut Links) {
        let f = self.f;
        let me = self.w.c(f);
        let own = self.w.own as u32;
        let facts = &self.w.files[f as usize].facts;
        let mut by_ex: FxHashMap<Ix, u32> = FxHashMap::default();
        for (i, r) in facts.refs.iter().enumerate() {
            let Target::Nom(_, n) = r.target else { continue };
            let i = i as u32;
            let place = me.refs[i as usize];
            if let R::Ex(e) = place.r {
                by_ex.insert(e, i);
            }
            if let R::Local = place.r {
                continue;
            }
            self.steps = 0;
            let mut found = self.meaning(place.r);
            if self.cpp && found.hits.iter().any(|h| self.w.decl(*h).sort == Sort::Alias) {
                found.hits = self.beyond(found.hits);
            }
            out.limited += (self.steps >= MAX_STEPS) as u32;
            let mut any = false;
            let on = self.meant(place.r, &found);
            let mut to: Vec<Gid> = on.iter().flat_map(|h| self.targets(*h)).filter(|g| g.file < own).collect();
            to.sort_unstable();
            to.dedup();
            for g in to {
                // A definition is no use of itself.
                if !(matches!(place.r, R::Out(_)) && r.from == Some(g.def) && g.file == f) {
                    out.edges.push(Edge { file: f, rf: i, to: g });
                }
                any = true;
            }
            let word = me.words.get(&n).map_or("", |w| w);
            match place.r {
                R::Call(call) if found.hits.is_empty() && self.cpp => {
                    // `std::make_unique<Foo>(1)`
                    if let E::Path(t) = me.exs[me.calls[call as usize].callee as usize]
                        && let T::Path { segs, .. } = &me.tys[t as usize]
                        && ["make_unique", "make_shared"].iter().any(|w| name(w) == segs[segs.len() - 1])
                        && let V::Std(_, a) = self.made_by_std(f, t, call)
                        && let [v] = &a[..]
                    {
                        self.misbuilt(i, v, call, out);
                        self.whole(v, out);
                    }
                }
                R::Call(call) => self.misfit(i, call, &found, out),
                R::Init(_, call) if call != u32::MAX && !found.unknown => {
                    if let Some(v) = self.made_of(&found.hits) {
                        self.misbuilt(i, &v, call, out);
                    }
                }
                R::Ex(e) if let E::New(t, call) = me.exs[e as usize] => {
                    let v = self.ty(f, t);
                    self.misbuilt(i, &v, call, out);
                    self.whole(&v, out);
                    // The name here is that of a variable, whose type has been looked at.
                    if place.soft && found.hits.is_empty() {
                        continue;
                    }
                }
                _ => {}
            }
            // `struct foo<int> {`, and the template itself is gone.
            if self.cpp
                && !found.hits.is_empty()
                && self.is_only_versions(n, &found.hits)
                && (matches!(self.claim(n, word, &place, r), Claim::Sure)
                    || self.near.whole && self.near.miss.is_empty() && !place.soft && !self.elsewhere && !super::libc::is_std(n))
            {
                out.undeclared.push((f, i));
                continue;
            }
            if any || !found.hits.is_empty() {
                let alone = matches!(place.r, R::Ex(_) | R::Call(_) | R::Ty(_, 1)) && !place.soft && !self.is_member(place.r);
                // `friend class Foo;` is a word on `Foo` in itself.
                let first = self.cpp && matches!(place.r, R::Ty(t, _) if matches!(me.tys[t as usize], T::Path { tag: true, .. }));
                if alone
                    && !first
                    && !self.is_way(f, place.r, n)
                    && !(self.cpp && (super::libc::is_std(n) || n == STD || self.is_open_call(f, place.r)))
                    && self.wide.is_some()
                    && !found.hits.iter().any(|h| self.near.has(h.0))
                    && !super::libc::may_have(word)
                    && (self.near.lent.is_empty() || !super::outside::may_have(word))
                    && (self.is_missed(&found.hits) || found.hits.iter().all(|h| self.comes_after(*h)))
                    && !self.is_handed(n, facts.refs[i as usize].from)
                    && !self.is_made_up(n, word)
                {
                    out.undeclared.push((f, i));
                }
                continue;
            }
            if (found.absent || found.unknown)
                && matches!(place.r, R::Ex(_) | R::Call(_) | R::Key(..))
                && self.look(0, n).iter().any(|h| self.w.decl(*h).mac.is_some())
            {
                // `#define Freq fc.freq`
                let to: Vec<Gid> = self.look(0, n).iter().filter_map(|h| self.w.gid(*h)).filter(|g| g.file < own).collect();
                out.edges.extend(to.into_iter().map(|to| Edge { file: f, rf: i, to }));
            } else if found.absent
                && (!place.soft || place.cond != 0)
                && !found.weak
                && !self.is_given(&place)
                && self.steps < MAX_STEPS
                && !super::libc::may_have(word)
                && !(self.cpp && !self.is_of_value(place.r) && self.is_made_up(n, word))
            {
                out.absent.push((f, i));
            } else if found.absent {
                out.inherited.push((f, i));
            } else if found.unknown && (self.is_without_std(n, &place) || self.is_not_brought(n, &place)) {
                out.undeclared.push((f, i));
            } else if found.unknown && self.is_through(f, place.r) {
                // `a::b` of `a::b::c`, where that is a namespace.
            } else if found.unknown {
                out.possible.push((f, i));
            } else if !matches!(place.r, R::Cond(_)) && !self.is_member(place.r) {
                match self.claim(n, word, &place, r) {
                    Claim::Sure => out.undeclared.push((f, i)),
                    Claim::Apart => {
                        out.apart.push((f, i));
                        out.inherited.push((f, i));
                        out.loose.push(f);
                    }
                    Claim::Likely => {
                        if self.is_odd(n, word, &place, r) {
                            out.apart.push((f, i));
                            if !self.has_kin(n, word) {
                                out.doubtful.push((f, i));
                            }
                        }
                        out.inherited.push((f, i));
                        // One that nothing here explains is of a header that is not here.
                        if self.is_stranger(n, word, &place, r) {
                            out.loose.push(f);
                        }
                    }
                    Claim::None => {}
                }
            }
        }
        for &(e, want, _) in &me.given {
            self.steps = 0;
            if let Some(rf) = by_ex.get(&e) {
                self.handed_over(e, (f, want), *rf, out);
            }
        }
        for d in 0..me.decls.len() as u32 {
            self.steps = 0;
            let x = &me.decls[d as usize];
            if self.cpp && matches!(x.sort, Sort::Var | Sort::Field) && matches!(me.tys[x.ty as usize], T::Path { .. }) {
                let v = self.ty(f, x.ty);
                self.whole(&v, out);
            }
            self.contract((f, d), out);
        }
    }

    /// `using a::b;`: what that is, if it is ours.
    fn beyond(&mut self, hits: Vec<Id>) -> Vec<Id> {
        let mut out = vec![];
        for h in hits {
            let d = self.w.decl(h);
            let to = match &self.w.c(h.0).tys[d.ty as usize] {
                T::Path { segs, scope, global, .. } if d.sort == Sort::Alias && segs.len() > 1 => {
                    self.part_of(h.0, segs, *scope, false, *global).hits
                }
                _ => vec![],
            };
            match to.is_empty() || to.contains(&h) {
                true => out.push(h),
                false => out.extend(to),
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Of several functions with the same name, those that this call can go to, and
    /// what makes an object of a class, where it does that.
    fn meant(&mut self, r: R, found: &Found) -> Vec<Id> {
        let hits = found.hits.clone();
        let me = self.w.c(self.f);
        if !self.cpp || hits.is_empty() {
            return hits;
        }
        let (call, v) = match r {
            R::Call(c) if hits.iter().all(|h| self.w.decl(*h).sort == Sort::Fun) => {
                let some = self.chosen(hits.clone(), c);
                return if some.is_empty() { hits } else { some };
            }
            R::Call(c) => (c, self.made_of(&hits)),
            R::Init(_, c) if c != u32::MAX => (c, self.made_of(&hits)),
            R::Ex(e) => match me.exs[e as usize] {
                E::New(t, c) => (c, Some(self.ty(self.f, t))),
                _ => return hits,
            },
            _ => return hits,
        };
        let Some(V::Rec(c, _)) = v else { return hits };
        let all = self.makers(c);
        let some = self.chosen(all.clone(), call);
        [hits, if some.is_empty() { all } else { some }].concat()
    }

    /// The constructors of a class.
    fn makers(&self, r: Id) -> Vec<Id> {
        let (x, c) = (self.w.rec(r), self.w.c(r.0));
        let mine = |d: &&Ix| c.decls[**d as usize].sort == Sort::Fun && c.decls[**d as usize].name == x.name && x.name != 0;
        x.fields.iter().filter(mine).map(|d| (r.0, *d)).collect()
    }

    /// The class of which `hits`, called, gives a new object: the class itself, or a member of that type.
    fn made_of(&mut self, hits: &[Id]) -> Option<V> {
        let [h] = hits else { return None };
        let d = self.w.decl(*h);
        match d.sort {
            Sort::Tag | Sort::Type => Some(self.type_of(hits, vec![])),
            Sort::Field => match self.w.c(h.0).tys[d.ty as usize] {
                T::Path { .. } => Some(self.ty(h.0, d.ty)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Of these functions, those that can take what `call` passes: by how many, and then by plain types.
    fn chosen(&mut self, mut all: Vec<Id>, call: Ix) -> Vec<Id> {
        let c = &self.w.c(self.f).calls[call as usize];
        let Some(n) = c.argc else { return all };
        all.retain(|h| self.fits(*h, n).is_ok());
        if all.len() < 2 {
            return all;
        }
        let args: Vec<V> = c.args.iter().map(|a| self.ex(self.f, *a)).collect();
        let marks: Vec<Option<u32>> =
            all.iter()
                .map(|h| {
                    let (f, x) = self.called(*h)?;
                    let params = self.w.c(f).funs[x as usize].params.clone();
                    let mut sum = 0;
                    for (a, p) in args.iter().zip(params) {
                        let p = self.ty(f, p);
                        sum += match (a, &p) {
                            (V::Rec(a, _), V::Rec(b, _)) if a == b => 4,
                            (V::Ptr(a), V::Ptr(b)) if a == b => 4,
                            (V::Std(a, _), V::Std(b, _)) if a == b => 4,
                            (V::Prim(P::Nil), V::Ptr(_)) => 3,
                            (V::Prim(a), V::Prim(b)) => {
                                if a == b {
                                    4
                                } else {
                                    2
                                }
                            }
                            // One that is no such thing at all.
                            (V::Prim(P::Int | P::Char | P::Float | P::Bool), V::Ptr(_))
                            | (V::Ptr(_), V::Prim(P::Int | P::Char | P::Float)) => return None,
                            (V::Rec(..), V::Ptr(_)) | (V::Ptr(_), V::Rec(..)) => 0,
                            _ => 1,
                        };
                    }
                    Some(sum)
                })
                .collect();
        // Where two do as well, both may be meant.
        let best = marks.iter().flatten().max().copied();
        if best.is_none() {
            return all;
        }
        let known = !args.contains(&V::Unknown) && !args.contains(&V::Out);
        let keep: Vec<bool> = marks.iter().map(|m| if known { *m == best } else { m.is_some() }).collect();
        let mut keep = keep.into_iter();
        all.retain(|_| keep.next().unwrap_or(true));
        all
    }

    /// Can a pointer to `a` never stand for one to `b`? Both are classes written out here.
    fn is_other(&mut self, a: &V, b: &V) -> bool {
        // A `Node*` is no string, and a string no `char*`.
        let text = |v: &V| matches!(v, V::Std(n, _) if ["string", "string_view", "basic_string"].iter().any(|w| name(w) == *n));
        match (a, b) {
            (V::Ptr(a), b) if text(b) => return matches!(**a, V::Rec(..)) && self.is_known(a),
            (a, V::Ptr(b)) if text(a) => return matches!(**b, V::Prim(_) | V::Rec(..)),
            _ => {}
        }
        let (V::Ptr(a), V::Ptr(b)) = (a, b) else { return false };
        let (V::Rec(r, _), V::Rec(to, _)) = (&**a, &**b) else { return false };
        if !self.is_known(a) || !self.is_known(b) {
            return false;
        }
        let (mut todo, mut n) = (vec![*r], 0);
        while let Some(r) = todo.pop() {
            n += 1;
            if r == *to || n > 50 || self.w.rec(r).name == self.w.rec(*to).name {
                return false;
            }
            for b in self.w.rec(r).bases.clone() {
                match self.ty(r.0, b) {
                    V::Rec(b, _) => todo.push(b),
                    _ => return false,
                }
            }
        }
        true
    }

    /// Does the call pass a pointer to one class where each of these takes one to another?
    fn is_mixed(&mut self, hits: &[Id], call: Ix) -> bool {
        let c = &self.w.c(self.f).calls[call as usize];
        let args: Vec<V> = c.args.iter().map(|a| self.ex(self.f, *a)).collect();
        let sure = |h: &Id| self.w.decl(*h).sort == Sort::Fun && !self.w.decl(*h).cond;
        let n = args.len() as u32;
        args.iter().any(|a| matches!(a, V::Ptr(_) | V::Std(..)))
            && hits.iter().all(sure)
            && hits.iter().any(|h| self.fits(*h, n).is_ok())
            && hits.iter().all(|h| {
                let Some((f, x)) = self.called(*h) else { return false };
                let fun = &self.w.c(f).funs[x as usize];
                if fun.vague || fun.generic {
                    return false;
                }
                let params = fun.params.clone();
                if self.fits(*h, n).is_err() {
                    return true;
                }
                args.iter().zip(params).any(|(a, p)| {
                    let p = self.ty(f, p);
                    self.is_other(a, &p)
                })
            })
    }

    /// An object of class `v` made with what `call` passes: is there a constructor for that?
    fn misbuilt(&mut self, i: u32, v: &V, call: Ix, out: &mut Links) {
        let V::Rec(r, _) = v else { return };
        let (x, c) = (self.w.rec(*r), self.w.c(r.0));
        let me = &self.w.c(self.f).calls[call as usize];
        let Some(n) = me.argc.filter(|_| !self.is_several(&me.args)) else { return };
        let all = self.makers(*r);
        // One is that of another of its kind, which goes without saying. `using Base::Base` brings more.
        if !x.body
            || x.open
            || !self.is_bare(r.0, x, x.name)
            || all.is_empty()
            || n == 1
            || x.fields.iter().any(|d| c.decls[*d as usize].sort == Sort::Alias)
        {
            return;
        }
        let mut why = None;
        for h in &all {
            match self.fits(*h, n) {
                Ok(()) => return,
                Err(w) => why = why.or(Some((w, *h))),
            }
        }
        let Some((w, h)) = why else { return };
        let w = if all.len() > 1 { "has no constructor for that".to_string() } else { w };
        if let Some(to) = self.targets(h).into_iter().next().filter(|t| (t.file as usize) < self.w.own) {
            out.misfits.push(Misfit { at: (self.f, i), to, why: format!("{w}, passes {n}"), line: None });
        }
    }

    /// An object of class `v` is made here: does it have all that it is said to have?
    fn whole(&mut self, v: &V, out: &mut Links) {
        let V::Rec(r, a) = v else { return };
        let x = self.w.rec(*r);
        if !a.is_empty() || x.bases.is_empty() || !self.is_known(v) || self.near.doubt || self.checked.contains(r) {
            return;
        }
        self.checked.push(*r);
        let Some(def) = x.decl.and_then(|d| self.w.gid((r.0, d))).filter(|d| (d.file as usize) < self.w.own) else { return };
        let mut have: Vec<(Name, usize)> = vec![];
        let mut lack = vec![];
        if !self.promised(*r, &mut have, &mut lack) {
            return;
        }
        for h in lack {
            let Some(member) = self.w.gid(h).filter(|g| (g.file as usize) < self.w.own) else { continue };
            let differs = have.iter().any(|x| x.0 == self.w.decl(h).name);
            out.lacking.push(crate::link::Lack {
                file: r.0,
                line: self.w.c(r.0).decls[x.decl.unwrap_or(0) as usize].line,
                member,
                by: Some(def),
                differs,
                made: None,
            });
        }
    }

    /// Goes through a class and its bases: what is there, and what is only promised. False: hard to say.
    fn promised(&mut self, r: Id, have: &mut Vec<(Name, usize)>, lack: &mut Vec<Id>) -> bool {
        let (x, c) = (self.w.rec(r), self.w.c(r.0));
        if self.depth > MAX_DEPTH || !x.macros.is_empty() {
            return false;
        }
        let mut open = vec![];
        for d in &x.fields {
            let y = &c.decls[*d as usize];
            let Some(f) = y.fun.filter(|_| y.sort == Sort::Fun).map(|f| &c.funs[f as usize]) else { continue };
            if y.cond || f.vague || f.generic {
                return false;
            }
            let key = (y.name, f.params.len());
            if !f.pure {
                have.push(key);
            } else if !have.contains(&key)
                && !y.def.is_some_and(|d| self.w.files[r.0 as usize].facts.defs[d as usize].name.starts_with('~'))
            {
                open.push((r.0, *d));
            }
        }
        lack.extend(open);
        for b in &x.bases {
            let V::Rec(b, a) = self.ty(r.0, *b) else { return false };
            self.depth += 1;
            let ok = a.is_empty() && self.promised(b, have, lack);
            self.depth -= 1;
            if !ok {
                return false;
            }
        }
        true
    }

    fn meaning(&mut self, r: R) -> Found {
        let f = self.f;
        let me = self.w.c(f);
        match r {
            R::Ex(e) => self.named(f, e),
            R::Call(c) => self.named(f, me.calls[c as usize].callee),
            R::Init(e, _) => {
                let mut found = self.named(f, e);
                if let (true, E::Arrow(this, n)) = (found.hits.is_empty(), &me.exs[e as usize])
                    && let E::This(s) = me.exs[*this as usize]
                {
                    let hits = self.any(f, *n, s);
                    if !hits.is_empty() || self.is_vague(f, s) {
                        found = Found { unknown: hits.is_empty(), hits, ..Found::default() };
                    }
                }
                found
            }
            R::Ty(t, n) | R::Space(t, n) => self.part(f, t, n as usize),
            R::Key(t, n) => {
                let v = self.ty(f, t);
                self.member(&v, n)
            }
            R::Cond(n) => {
                let mut hits = self.look(0, n).to_vec();
                hits.retain(|h| self.w.decl(*h).sort == Sort::Macro);
                Found { hits, ..Found::default() }
            }
            R::Word(_, true) => Found { unknown: true, ..Found::default() },
            R::Word(n, false) => Found { hits: self.any(f, n, 0), ..Found::default() },
            R::Local => Found::default(),
            R::Out(d) => {
                let x = &me.decls[d as usize];
                let v = self.ty(f, x.of.unwrap_or(0));
                match v {
                    V::Rec(..) => {
                        let mut found = self.member(&v, x.name);
                        if !found.hits.is_empty() {
                            found.hits = vec![(f, d)];
                        }
                        found
                    }
                    _ => Found { hits: vec![(f, d)], ..Found::default() },
                }
            }
        }
    }

    /// `std::`, in a source that includes nothing that could have it.
    fn is_without_std(&self, n: Name, at: &Place) -> bool {
        let v = &self.near;
        n == STD
            && at.cond == 0
            && !at.soft
            && matches!(at.r, R::Ty(_, 1))
            && is_source(&self.w.files[self.f as usize].path)
            && !v.heads.iter().any(|h| super::libc::is_both(*h))
            && !(v.cpp || v.tests || v.config || v.doubt || !v.miss.is_empty() || !v.lent.is_empty())
            && !self.w.files.iter().filter_map(c).any(|c| c.spaces.contains(&STD))
    }

    /// `std::regex`, and no header here brings it, in whichever library.
    fn is_not_brought(&self, n: Name, at: &Place) -> bool {
        let c = self.w.c(self.f);
        let of_std = |t: Ix| matches!(&c.tys[t as usize], T::Path { segs, .. } if segs.len() > 1 && segs[0] == STD && segs[1] == n);
        let said = match at.r {
            R::Ty(t, 2) => of_std(t),
            R::Ex(e) => matches!(c.exs[e as usize], E::Path(t) if of_std(t)),
            R::Call(x) => matches!(c.exs[c.calls[x as usize].callee as usize], E::Path(t) if of_std(t)),
            _ => false,
        };
        let clean = |v: &View| v.whole && !(v.tests || v.config || v.doubt) && v.miss.is_empty() && v.lent.is_empty();
        let Some((from, _)) = super::libc::std_from(n).filter(|_| said && (!at.soft || at.cond != 0) && !self.elsewhere) else {
            return false;
        };
        let wide = self.wide.as_ref();
        let has = self.near.std | wide.map_or(0, |w| w.std);
        // What C has too may come with a header of C.
        let of_c = super::libc::sources(n).is_some();
        has != 0
            && has & from == 0
            && !of_c
            && clean(&self.near)
            && wide.is_none_or(clean)
            && (wide.is_some() || is_source(&self.w.files[self.f as usize].path))
            && !self.w.files.iter().filter_map(self::c).any(|c| c.spaces.contains(&STD))
    }

    /// `a.b`, `a->b`
    fn is_of_value(&self, r: R) -> bool {
        let c = self.w.c(self.f);
        let e = match r {
            R::Ex(e) => e,
            R::Call(x) => c.calls[x as usize].callee,
            R::Ty(..) => return false,
            _ => return self.is_member(r),
        };
        !matches!(c.exs[e as usize], E::Path(_)) && self.is_member(r)
    }

    fn is_member(&self, r: R) -> bool {
        let c = self.w.c(self.f);
        let e = match r {
            R::Init(..) => return true,
            R::Ex(e) => e,
            R::Call(x) => c.calls[x as usize].callee,
            R::Key(..) => return true,
            R::Ty(_, n) => return n > 1,
            _ => return false,
        };
        matches!(c.exs[e as usize], E::Member(..) | E::Arrow(..) | E::Path(_))
    }

    /// What an expression that is a name stands for.
    fn named(&mut self, f: u32, e: Ix) -> Found {
        match &self.w.c(f).exs[e as usize] {
            E::Name(n, s) => {
                let hits = self.any(f, *n, *s);
                let hits = self.values(hits);
                // A base that is not known may have it.
                let unknown = hits.is_empty() && self.cpp && self.is_vague(f, *s);
                Found { hits, unknown, ..Found::default() }
            }
            E::Path(t) => {
                let T::Path { segs, .. } = &self.w.c(f).tys[*t as usize] else { return Found { unknown: true, ..Found::default() } };
                self.part(f, *t, segs.len())
            }
            E::Member(o, n) => {
                let v = self.ex(f, *o);
                self.member(&v, *n)
            }
            E::Arrow(o, n) => {
                let v = self.ex(f, *o);
                let v = self.pointee(&v);
                self.member(&v, *n)
            }
            E::Local(d) => Found { hits: vec![(f, *d)], ..Found::default() },
            E::New(t, _) => match &self.w.c(f).tys[*t as usize] {
                T::Path { segs, .. } => self.part(f, *t, segs.len()),
                _ => Found { unknown: true, ..Found::default() },
            },
            _ => Found::default(),
        }
    }

    /// `to_string(x)`, where `x` is of a type that the code around it is given: it may be found there.
    fn is_open_call(&mut self, f: u32, r: R) -> bool {
        let R::Call(c) = r else { return false };
        let args = &self.w.c(f).calls[c as usize].args;
        args.iter().any(|a| matches!(self.ex(f, *a), V::Unknown))
    }

    /// In C the name of a struct says nothing without `struct` before it.
    fn values(&self, mut hits: Vec<Id>) -> Vec<Id> {
        // A header that could be of either language, for sources of C++.
        let both = || self.by.iter().any(|s| self.w.c(*s).cpp);
        if !self.cpp && !both() {
            hits.retain(|h| self.w.decl(*h).sort != Sort::Tag);
        }
        hits
    }

    /// Does the type of this value wait for what a template is given, or a lambda?
    fn waits(&self, e: Ix) -> bool {
        let c = self.w.c(self.f);
        match &c.exs[e as usize] {
            E::Local(d) => c.decls[*d as usize].ty == 0 || self.is_dependent(self.f, c.decls[*d as usize].ty),
            E::New(t, _) | E::Cast(t) => self.is_dependent(self.f, *t),
            E::Member(x, _) | E::Arrow(x, _) | E::At(x) | E::Deref(x) | E::Addr(x) => self.waits(*x),
            _ => false,
        }
    }

    /// Does this type wait for what a template is given?
    fn is_dependent(&self, f: u32, t: Ix) -> bool {
        let c = self.w.c(f);
        match &c.tys[t as usize] {
            T::Local(d) => c.decls[*d as usize].sort == Sort::TParam,
            T::Path { args, .. } => args.iter().any(|a| self.is_dependent(f, *a)),
            T::Ptr(x) | T::Ref(x) | T::Array(x) => self.is_dependent(f, *x),
            _ => false,
        }
    }

    /// Is a class around scope `s` not known in full? A base that waits for what a template is given
    /// has no say: names on their own are not looked for in it.
    fn is_vague(&mut self, f: u32, s: Ix) -> bool {
        let mut at = Some(s);
        while let Some(i) = at {
            let x = &self.w.c(f).scopes[i as usize];
            let v = match x.around {
                Around::Rec(r) if self.w.rec((f, r)).bases.iter().any(|b| self.is_dependent(f, *b)) => {
                    let r = self.w.rec((f, r));
                    let others = || r.bases.iter().filter(|b| !self.is_dependent(f, **b)).copied().collect::<Vec<_>>();
                    if r.open && !r.version
                        || !r.macros.is_empty()
                        || !r.body
                        || others().into_iter().any(|b| {
                            let v = self.ty(f, b);
                            !self.is_known(&v)
                        })
                    {
                        return true;
                    }
                    None
                }
                Around::Rec(r) => Some(V::Rec((f, r), [].into())),
                Around::Out(t) => {
                    let v = self.ty(f, t);
                    // `void ns::foo() {`: a space has no bases.
                    let space = !matches!(v, V::Rec(..)) && self.space(f, t).is_some_and(|k| !self.is_std(k));
                    (!space).then_some(v)
                }
                // Only a name for the test, if it is no class.
                Around::Made(t) => Some(self.ty(f, t)).filter(|v| matches!(v, V::Rec(..))),
                _ => None,
            };
            // From inside it is clear which version of a template this is.
            let version = match x.around {
                Around::Rec(r) => Some(self.w.rec((f, r))).filter(|r| r.version),
                _ => None,
            };
            let known = |me: &mut Self, v: V| match version {
                Some(r) => r.bases.iter().filter(|b| !me.is_dependent(f, **b)).copied().collect::<Vec<_>>().iter().all(|b| {
                    let v = me.ty(f, *b);
                    me.is_known(&v)
                }),
                None => me.is_known(&v),
            };
            if v.is_some_and(|v| !known(self, v)) {
                return true;
            }
            at = x.up;
        }
        false
    }

    fn is_macro(&mut self, m: Name) -> bool {
        self.look(0, m).iter().any(|h| self.w.decl(*h).mac.is_some())
    }

    /// Do the macros in this class, such as `FOO_API`, leave it without another `n`?
    fn is_bare(&mut self, f: u32, x: &Rec, n: Name) -> bool {
        let given = |m: &Name| self.w.c(f).makers.iter().any(|(by, words)| by == m && words.iter().any(|w| name(w) == n));
        !x.macros.iter().any(given)
            && x.macros.iter().all(|m| {
                let hits = self.look(0, *m);
                let plain = |h: &Id| {
                    self.w.decl(*h).mac.is_some_and(|i| {
                        let m = &self.w.c(h.0).macros[i as usize];
                        m.glues.is_empty() && m.makes.is_empty()
                    })
                };
                !hits.is_empty() && hits.iter().all(plain)
            })
            && (x.macros.is_empty() || !self.w.in_macros().contains_key(&n))
    }

    /// Is all of this type before us, and all it is based on?
    fn is_known(&mut self, v: &V) -> bool {
        match v {
            V::Rec(r, _) => {
                let x = self.w.rec(*r);
                if self.depth > MAX_DEPTH || x.open || !x.body || !x.macros.iter().all(|m| self.is_macro(*m)) {
                    return false;
                }
                self.depth += 1;
                let all = x.bases.iter().all(|b| {
                    let v = self.ty(r.0, *b);
                    self.is_known(&v)
                });
                self.depth -= 1;
                all
            }
            V::Any(a) => a.iter().all(|v| self.is_known(v)),
            V::Std(b, _) => is_small(*b),
            _ => false,
        }
    }

    // ── Names ─────────────────────────────────────────────────────────────

    /// What `n` is in the space with this key.
    fn look(&mut self, space: u64, n: Name) -> Rc<[Id]> {
        if let Some(x) = self.looks.get(&(space, n)) {
            return x.clone();
        }
        let all = self.w.names.get(&(space, n)).map_or(&[][..], |v| v);
        let mut hits: Vec<Id> = all.iter().filter(|d| self.near.has(d.0)).copied().collect();
        if let (true, Some(w)) = (hits.is_empty(), &self.wide) {
            // What a source file keeps to itself is not for others.
            hits = all
                .iter()
                .filter(|d| {
                    w.has(d.0)
                        && !(self.w.decl(**d).is_static
                            && is_source(&self.w.files[d.0 as usize].path)
                            && self.w.by[d.0 as usize].is_empty())
                })
                .copied()
                .collect();
        }
        // `struct foo` says nothing of a type `foo`, which may be there where this is included.
        if let (false, false, Some(w)) = (self.cpp, hits.is_empty(), &self.wide)
            && hits.iter().all(|h| self.w.decl(*h).sort == Sort::Tag)
        {
            hits.extend(all.iter().filter(|d| w.has(d.0) && self.w.decl(**d).sort != Sort::Tag && !self.w.decl(**d).is_static));
        }
        let hits: Rc<[Id]> = hits.into();
        self.looks.insert((space, n), hits.clone());
        hits
    }

    /// The same, and in the spaces that one says it uses.
    fn look_through(&mut self, space: u64, n: Name, seen: &mut Vec<u64>) -> Vec<Id> {
        let hits = self.look(space, n);
        if !hits.is_empty() || !self.cpp || seen.contains(&space) || seen.len() > 20 {
            return hits.to_vec();
        }
        seen.push(space);
        let mut out = vec![];
        for (f, t) in self.w.usings.get(&space).into_iter().flatten() {
            if (self.near.has(*f) || self.wide.as_ref().is_some_and(|w| w.has(*f)))
                && let Some(k) = self.space(*f, *t)
            {
                out.extend(self.look_through(k, n, seen));
            }
        }
        out
    }

    /// `n` on its own, in scope `s` of file `f`.
    fn any(&mut self, f: u32, n: Name, s: Ix) -> Vec<Id> {
        if !self.cpp {
            return self.look(0, n).to_vec();
        }
        // A macro is one wherever it stands.
        let top = self.look(0, n);
        if top.iter().any(|h| self.w.decl(*h).sort == Sort::Macro && (self.wide.is_none() || self.near.has(h.0))) {
            return top.to_vec();
        }
        let mut at = Some(s);
        // One that some file that includes this one may have seen: another further out can be nearer.
        let mut far: Vec<Id> = vec![];
        while let Some(i) = at {
            let x = &self.w.c(f).scopes[i as usize];
            let hits = match x.around {
                Around::Rec(r) => {
                    let v = V::Rec((f, r), [].into());
                    let own = &self.w.rec((f, r)).name;
                    if *own == n && n != 0 {
                        self.w.rec((f, r)).decl.map(|d| (f, d)).into_iter().collect()
                    } else {
                        self.member(&v, n).hits
                    }
                }
                Around::Out(t) | Around::Made(t) => match self.space(f, t) {
                    Some(k) => self.look_through(k, n, &mut vec![]),
                    None => {
                        let v = self.ty(f, t);
                        match v {
                            // And what is around the class.
                            V::Rec(r, _) if self.depth < MAX_DEPTH && self.steps < MAX_STEPS => {
                                self.depth += 1;
                                self.steps += 1;
                                let hits = self.any(r.0, n, self.w.rec(r).scope);
                                self.depth -= 1;
                                hits
                            }
                            v => self.member(&v, n).hits,
                        }
                    }
                },
                Around::Space(k) => self.look_through(self.w.at(k), n, &mut vec![]),
                Around::File => self.look_through(0, n, &mut vec![]),
            };
            if hits.iter().any(|h| self.near.has(h.0)) || !hits.is_empty() && self.wide.is_none() {
                return hits;
            }
            if far.is_empty() {
                far = hits;
            }
            // `using namespace` inside a function.
            if !x.usings.is_empty() && !matches!(x.around, Around::File | Around::Space(_)) {
                let all: Vec<Id> = x
                    .usings
                    .iter()
                    .filter_map(|t| self.space(f, *t))
                    .collect::<Vec<_>>()
                    .into_iter()
                    .flat_map(|k| self.look_through(k, n, &mut vec![]))
                    .collect();
                if !all.is_empty() {
                    return all;
                }
            }
            at = x.up;
        }
        // Where a macro opens namespaces, what is in them seems to be in none.
        for (g, names) in &self.w.hazy {
            if !far.is_empty() {
                break;
            }
            if self.near.has(*g) || self.wide.as_ref().is_some_and(|w| w.has(*g)) {
                let mut ks: Vec<u64> = names
                    .iter()
                    .scan(0, |k, n| {
                        *k = self.inner(*k, *n);
                        Some(*k)
                    })
                    .collect();
                ks.reverse();
                far = ks.into_iter().map(|k| self.look_through(k, n, &mut vec![])).find(|h| !h.is_empty()).unwrap_or_default();
            }
        }
        far
    }

    /// The class around a class.
    fn outer(&self, r: Id) -> Option<Id> {
        self.w.outer(r)
    }

    /// The key of the namespace that type `t` names, if it is one of the project's.
    fn space(&mut self, f: u32, t: Ix) -> Option<u64> {
        let T::Path { segs, scope, global, .. } = &self.w.c(f).tys[t as usize] else { return None };
        self.space_at(f, segs, *scope, *global)
    }

    /// Is it a namespace here, that a path goes through?
    fn is_way(&self, f: u32, r: R, n: Name) -> bool {
        let R::Ty(t, 1) = r else { return false };
        let T::Path { segs, scope, .. } = &self.w.c(f).tys[t as usize] else { return false };
        let mut k = Some(self.w.space_of(self.w.c(f), *scope));
        let mut at = Some(*scope);
        while let (Some(i), true) = (at, segs.len() > 1) {
            let x = &self.w.c(f).scopes[i as usize];
            if let Around::Space(s) = x.around {
                k = Some(self.w.at(s));
            }
            if k.is_some_and(|k| self.is_space(self.inner(k, n))) || self.is_space(self.inner(0, n)) {
                return true;
            }
            at = x.up;
        }
        false
    }

    fn is_through(&mut self, f: u32, r: R) -> bool {
        let R::Ty(t, n) = r else { return false };
        let T::Path { segs, scope, global, .. } = &self.w.c(f).tys[t as usize] else { return false };
        (n as usize) < segs.len() && self.space_at(f, &segs[..n as usize], *scope, *global).is_some_and(|k| !self.is_std(k))
    }

    fn is_space(&self, k: u64) -> bool {
        k == 0 && !self.w.hazy.is_empty() || self.w.spaces().contains_key(&k)
    }

    /// The key of `n` in space `up`. An inline one is the same as that around it.
    fn inner(&self, up: u64, n: Name) -> u64 {
        self.w.at(step(up, n))
    }

    /// Does this space take in no other that is not known?
    fn is_closed(&mut self, k: u64) -> bool {
        let w = self.w;
        // What is in `std` is known by its name.
        let std = |(f, t): &Id| matches!(&w.c(*f).tys[*t as usize], T::Path { segs, .. } if segs[0] == STD);
        // Only a part of it is here, the rest is in the library.
        if self.near.outer.iter().any(|n| self.is_in(k, step(0, *n))) {
            return false;
        }
        w.usings.get(&k).into_iter().flatten().all(|u| std(u) || self.space(u.0, u.1).is_some_and(|k| !self.is_std(k)))
    }

    /// `std`, or something in it: ours adds to it, and no more.
    fn is_std(&self, k: u64) -> bool {
        // Nor is all of `testing` ours, where a test adds to it.
        if self.near.tests || self.wide.as_ref().is_some_and(|w| w.tests) {
            TESTS.iter().any(|t| self.is_in(k, step(0, *t))) || self.is_in(k, step(0, STD))
        } else {
            self.is_in(k, step(0, STD))
        }
    }

    /// Is this space `std`, or one inside it?
    fn is_in(&self, k: u64, std: u64) -> bool {
        k == std
            || self.w.files.iter().filter_map(c).any(|c| {
                c.scopes.iter().any(|s| {
                    matches!(s.around, Around::Space(x) if self.w.at(x) == k) && {
                        let mut up = s.up;
                        while let Some(i) = up {
                            if c.scopes[i as usize].around == Around::Space(std) {
                                return true;
                            }
                            up = c.scopes[i as usize].up;
                        }
                        false
                    }
                })
            })
    }

    fn space_at(&mut self, f: u32, segs: &[Name], scope: Ix, global: bool) -> Option<u64> {
        if segs.is_empty() {
            return None;
        }
        let me = self.w.c(f);
        let mut ups = vec![0];
        let mut at = (!global).then_some(scope);
        let mut outer = vec![];
        while let Some(i) = at {
            if let Around::Space(k) = me.scopes[i as usize].around {
                outer.push(self.w.at(k));
            }
            at = me.scopes[i as usize].up;
        }
        ups.splice(0..0, outer);
        // Spaces that are used without being named.
        for k in ups.clone() {
            for (g, t) in self.w.usings.get(&k).into_iter().flatten() {
                if self.near.has(*g)
                    && let T::Path { segs: s, .. } = &self.w.c(*g).tys[*t as usize]
                {
                    let k = s.iter().fold(0, |k, n| self.inner(k, *n));
                    if self.is_space(k) {
                        ups.push(k);
                    }
                }
            }
        }
        // One that nothing included here has a part in is not meant, if there is another.
        let sees = |me: &Self, k: u64| {
            k == 0
                || me
                    .w
                    .spaces()
                    .get(&k)
                    .is_some_and(|all| all.iter().any(|f| me.near.has(*f) || me.wide.as_ref().is_some_and(|w| w.has(*f))))
        };
        let any = ups.iter().any(|up| sees(self, self.inner(*up, segs[0])));
        for up in ups {
            let first = self.inner(up, segs[0]);
            if any && self.is_space(first) && !sees(self, first) {
                continue;
            }
            let mut k = if self.is_space(first) {
                first
            } else {
                let alias = self.look(up, segs[0]).iter().find(|h| self.w.decl(**h).sort == Sort::Alias).copied();
                let Some(a) = alias else { continue };
                if a == (f, scope) || self.depth > MAX_DEPTH {
                    continue;
                }
                self.depth += 1;
                let to = self.space(a.0, self.w.decl(a).ty);
                self.depth -= 1;
                let Some(k) = to else { continue };
                k
            };
            let mut ok = true;
            for s in &segs[1..] {
                k = self.inner(k, *s);
                ok &= self.is_space(k);
            }
            if ok {
                return Some(k);
            }
        }
        None
    }

    /// The first `n` parts of the path that is type `t`.
    fn part(&mut self, f: u32, t: Ix, n: usize) -> Found {
        self.steps += 1;
        if self.depth > MAX_DEPTH || self.steps > MAX_STEPS {
            return Found { unknown: true, ..Found::default() };
        }
        let T::Path { segs, scope, tag, global, .. } = &self.w.c(f).tys[t as usize] else {
            return Found { unknown: true, ..Found::default() };
        };
        self.depth += 1;
        let mut found = self.part_of(f, &segs[..n], *scope, *tag, *global);
        self.depth -= 1;
        if n < segs.len() && found.hits.iter().any(|h| !self.has_parts(*h)) {
            // `node::foo &node`: a variable is not what is meant there.
            found.hits.retain(|h| self.has_parts(*h));
            found.unknown |= found.hits.is_empty();
        }
        found
    }

    /// `a::b::c` where a macro opens `a`, so that `b` seems to be in no space.
    fn outside_of(&mut self, segs: &[Name]) -> Vec<Id> {
        let (last, up) = segs.split_last().expect("several");
        let opened = |n: &Name| self.w.hazy.iter().any(|h| h.1.contains(n));
        for i in 1..=up.iter().take_while(|n| opened(n)).count() {
            let k = up[i..].iter().fold(0, |k, n| self.inner(k, *n));
            if k == 0 || self.is_space(k) {
                let hits = self.look_through(k, *last, &mut vec![]);
                if !hits.is_empty() {
                    return hits;
                }
            }
        }
        vec![]
    }

    fn has_parts(&self, h: Id) -> bool {
        matches!(self.w.decl(h).sort, Sort::Tag | Sort::Type | Sort::Alias | Sort::TParam | Sort::Macro)
    }

    fn part_of(&mut self, f: u32, segs: &[Name], scope: Ix, tag: bool, global: bool) -> Found {
        let unknown = || Found { unknown: true, ..Found::default() };
        if let [n] = segs {
            let mut hits = if global { self.look_through(0, *n, &mut vec![]) } else { self.any(f, *n, scope) };
            if tag {
                // `struct stat` beside the function `stat`.
                let tags: Vec<Id> = hits.iter().filter(|h| self.w.decl(**h).sort == Sort::Tag).copied().collect();
                hits = if tags.is_empty() && self.cpp { hits } else { tags };
                if hits.is_empty() {
                    hits = self.look(0, *n).iter().filter(|h| self.w.decl(**h).sort == Sort::Tag).copied().collect();
                }
            } else {
                hits = self.values(hits);
            }
            if hits.is_empty() && self.cpp {
                if self.space_at(f, segs, scope, global).is_some() || *n == STD || tag {
                    return unknown();
                }
                if self.is_vague(f, scope) {
                    return unknown();
                }
            }
            return Found { hits, ..Found::default() };
        }
        let (last, up) = segs.split_last().expect("several");
        if let Some(k) = self.space_at(f, up, scope, global) {
            let mut hits = self.look_through(k, *last, &mut vec![]);
            if hits.is_empty() && !self.w.hazy.is_empty() {
                hits = self.outside_of(segs);
                // A macro opens the space around, so where things are is not sure, but this is nowhere.
                let absent = hits.is_empty()
                    && !super::libc::is_std(*last)
                    && self.is_nowhere(*last)
                    && !self.is_space(self.inner(k, *last))
                    && self.near.whole
                    && !self.is_std(k)
                    && self.is_closed(k);
                return Found { unknown: hits.is_empty() && !absent, hits, absent, ..Found::default() };
            }
            // A space of ours that has no such thing, unless there is one inside it.
            let absent = hits.is_empty()
                && !super::libc::is_std(*last)
                && !self.is_space(self.inner(k, *last))
                && self.near.whole
                && !self.is_std(k)
                && self.is_closed(k);
            return Found { unknown: hits.is_empty() && !absent, hits, absent, ..Found::default() };
        }
        let mut on = self.part_of(f, up, scope, false, global);
        on.hits.retain(|h| self.has_parts(*h));
        if !self.w.hazy.is_empty() && self.cpp && on.hits.is_empty() {
            let hits = self.outside_of(segs);
            if !hits.is_empty() {
                return Found { hits, ..Found::default() };
            }
        }
        if on.hits.is_empty() {
            return unknown();
        }
        let v = self.type_of(&on.hits, vec![]);
        // `Foo::Foo`
        if let V::Rec(r, _) = &v
            && self.w.rec(*r).name == *last
        {
            return Found { hits: self.w.rec(*r).decl.map(|d| (r.0, d)).into_iter().collect(), ..Found::default() };
        }
        self.member(&v, *last)
    }

    // ── Types ─────────────────────────────────────────────────────────────

    fn ty(&mut self, f: u32, t: Ix) -> V {
        if t == 0 {
            return V::Unknown;
        }
        if let Some(v) = self.tys.get(&(f, t)) {
            return v.clone();
        }
        self.steps += 1;
        if self.depth > MAX_DEPTH || self.steps > MAX_STEPS {
            return V::Unknown;
        }
        self.tys.insert((f, t), V::Unknown);
        self.depth += 1;
        let v = self.ty_new(f, t);
        self.depth -= 1;
        self.tys.insert((f, t), v.clone());
        v
    }

    fn ty_new(&mut self, f: u32, t: Ix) -> V {
        match &self.w.c(f).tys[t as usize] {
            T::Unknown | T::Param(_) => V::Unknown,
            T::Prim(p) => V::Prim(*p),
            T::Path { segs, args, scope, tag, global } => {
                let args: Vec<V> = args.iter().map(|a| self.ty(f, *a)).collect();
                if self.cpp && segs[0] == STD && segs.len() > 1 {
                    return V::Std(segs[segs.len() - 1], args.into());
                }
                let found = self.part_of(f, segs, *scope, *tag, *global);
                if found.hits.is_empty() {
                    let n = segs[segs.len() - 1];
                    return match self.cpp && super::libc::is_std(segs[0]) {
                        true => V::Std(n, args.into()),
                        false => V::Out,
                    };
                }
                self.type_of(&found.hits, args)
            }
            T::Local(d) => self.type_of(&[(f, *d)], vec![]),
            T::Rec(r) => V::Rec((f, *r), [].into()),
            T::Ptr(x) | T::Array(x) => V::Ptr(Rc::new(self.ty(f, *x))),
            T::Ref(x) => self.ty(f, *x),
            T::Fn(x) => V::Fn(f, *x),
            T::Of(e) => self.ex(f, *e),
            T::Field(on, n) => {
                let v = self.ty(f, *on);
                let found = self.member(&v, *n);
                self.value_of(&found)
            }
            T::Nth(on, n) => match self.ty(f, *on) {
                V::Ptr(x) => (*x).clone(),
                V::Std(_, a) if a.len() == 1 => a[0].clone(),
                V::Rec(r, _) => {
                    let x = self.w.rec(r);
                    let n = if x.union { 0 } else { *n as usize };
                    // Not where some are only there in some builds.
                    let steady = x.fields.iter().take(n.saturating_add(1)).all(|d| !self.w.c(r.0).decls[*d as usize].cond);
                    let fields: Vec<Ix> =
                        x.fields.iter().copied().filter(|d| self.w.c(r.0).decls[*d as usize].sort == Sort::Field).collect();
                    match fields.get(n) {
                        Some(d)
                            if steady
                                && !x.open
                                && !(self.cpp && !x.macros.is_empty())
                                && self.makers(r).is_empty()
                                && x.bases.is_empty()
                                && !x.enumeration =>
                        {
                            self.ty(r.0, self.w.c(r.0).decls[*d as usize].ty)
                        }
                        _ => V::Unknown,
                    }
                }
                _ => V::Unknown,
            },
        }
    }

    /// The type that these declarations declare.
    fn type_of(&mut self, hits: &[Id], args: Vec<V>) -> V {
        let args: Rc<[V]> = args.into();
        let mut all: Vec<V> = vec![];
        for h in hits {
            let d = self.w.decl(*h);
            let v = match d.sort {
                Sort::Type => self.ty(h.0, d.ty),
                Sort::Tag => {
                    let Some(r) = d.rec else { continue };
                    if self.w.rec((h.0, r)).body {
                        V::Rec((h.0, r), args.clone())
                    } else {
                        if let Some(r) = self.apart(*h) {
                            V::Rec(r, args.clone())
                        } else {
                            // Only named here: it may be written out where this file does not look.
                            continue;
                        }
                    }
                }
                Sort::Alias => match self.w.c(h.0).tys[d.ty as usize].clone() {
                    T::Path { segs, scope, global, .. } if self.depth < MAX_DEPTH => {
                        self.depth += 1;
                        let found = match segs.split_last() {
                            Some((_, up)) if !up.is_empty() && up != [STD] => self.part_of(h.0, &segs, scope, false, global),
                            _ => Found::default(),
                        };
                        self.depth -= 1;
                        match (found.hits.contains(h), found.hits.is_empty()) {
                            (true, _) => V::Out,
                            (_, true) if segs[0] == STD => V::Std(segs[segs.len() - 1], args.clone()),
                            (_, true) => V::Out,
                            _ => {
                                self.depth += 1;
                                let v = self.type_of(&found.hits, args.to_vec());
                                self.depth -= 1;
                                v
                            }
                        }
                    }
                    _ => V::Out,
                },
                Sort::Macro => {
                    let m = &self.w.c(h.0).macros[d.mac.unwrap_or(0) as usize];
                    match self.w.c(h.0).exs.get(m.value as usize) {
                        Some(E::Name(n, _)) if m.params.is_none() && !m.odd => {
                            let on: Vec<Id> = self.look(0, *n).iter().filter(|x| *x != h).copied().collect();
                            if self.depth > MAX_DEPTH {
                                return V::Unknown;
                            }
                            self.depth += 1;
                            let v = self.type_of(&on, vec![]);
                            self.depth -= 1;
                            // Not in every build: then it is what it says, whatever that is.
                            if d.cond || !self.near.is_firm(h.0) { V::Unknown } else { v }
                        }
                        _ => V::Unknown,
                    }
                }
                _ => V::Unknown,
            };
            if !all.contains(&v) {
                all.push(v);
            }
        }
        match all.len() {
            0 => {
                // `struct foo;` and no more is seen from here.
                let bare = hits.iter().find_map(|h| Some((h.0, self.w.decl(*h).rec.filter(|_| self.w.decl(*h).sort == Sort::Tag)?)));
                // It may be written out in a source, before that includes this.
                if let (Some(r), Some(w)) = (bare, &self.wide) {
                    let n = self.w.rec(r).name;
                    let all = self.w.tags.get(&n).into_iter().flatten().filter(|t| w.has(t.0));
                    let all: Vec<V> = all.filter_map(|t| Some(V::Rec((t.0, self.w.decl(*t).rec?), args.clone()))).collect();
                    match all.len() {
                        0 => {}
                        1 => return all.into_iter().next().expect("one"),
                        _ => return V::Any(all.into()),
                    }
                }
                bare.map_or(V::Out, |r| V::Rec(r, args))
            }
            1 => all.pop().expect("one"),
            _ => V::Any(all.into()),
        }
    }

    /// `struct Foo::Bar { .. };` for a `struct Bar;` in `Foo`.
    fn apart(&self, h: Id) -> Option<Id> {
        let d = self.w.decl(h);
        let Around::Rec(o) = self.w.c(h.0).scopes[d.scope as usize].around else { return None };
        let class = self.w.rec((h.0, o)).name;
        let all = self.w.outs.get(&d.name)?.iter().filter(|x| {
            let y = self.w.decl(**x);
            let T::Path { segs, .. } = &self.w.c(x.0).tys[y.of.unwrap_or(0) as usize] else { return false };
            y.sort == Sort::Tag && y.body && segs.len() > 1 && segs[segs.len() - 2] == class
        });
        let all = self.nearest(all.copied().collect(), h);
        let x = all.iter().find(|x| self.near.has(x.0)).or(all.first())?;
        Some((x.0, self.w.decl(*x).rec?))
    }

    fn pointee(&mut self, v: &V) -> V {
        match v {
            V::Ptr(x) => (**x).clone(),
            V::Std(n, a) if is_holder(*n) && !a.is_empty() || ITERATORS.contains(n) && a.len() == 1 => a[0].clone(),
            V::Std(n, a) if ITERATORS.contains(n) && a.len() > 1 => V::Std(name("pair"), a[..2].into()),
            V::Any(all) => {
                let all: Vec<V> = all.iter().map(|v| self.pointee(v)).collect();
                V::Any(all.into())
            }
            V::Rec(r, _) if self.cpp && !self.w.rec(*r).enumeration => {
                // `operator->`
                let found = self.member(v, name("operator->"));
                match found.hits.is_empty() {
                    true => v.clone(),
                    false => {
                        let v = self.gives(&found.hits);
                        self.pointee(&v)
                    }
                }
            }
            // `array->x`
            _ => v.clone(),
        }
    }

    /// What `v` has by the name of `n`.
    fn member(&mut self, v: &V, n: Name) -> Found {
        self.steps += 1;
        if self.depth > MAX_DEPTH || self.steps > MAX_STEPS {
            return Found { unknown: true, ..Found::default() };
        }
        self.depth += 1;
        let found = self.member_of(v, n);
        self.depth -= 1;
        found
    }

    fn member_of(&mut self, v: &V, n: Name) -> Found {
        match v {
            V::Rec(r, args) => {
                let x = self.w.rec(*r);
                let me = self.w.c(r.0);
                let mut out = Found::default();
                // C: `struct foo` with all of it said nowhere has no members to ask for.
                let elsewhere = |t: &Id| self.w.decl(*t).rec.is_some_and(|i| self.w.rec((t.0, i)).body);
                let bare = !x.body
                    // `class space::foo {`
                    && !(self.cpp && self.w.tags.get(&x.name).is_some_and(|all| all.iter().any(elsewhere)))
                    && !x.open
                    && !self.look(0, x.name).iter().any(|h| self.w.decl(*h).mac.is_some())
                    && self.is_whole()
                    && !self.is_doubtful()
                    // All of it may be in a header of a library that is not here.
                    && self.near.lent.is_empty()
                    && self.wide.as_ref().is_none_or(|w| w.lent.is_empty())
                    && !me.strange;
                let mut unknown = x.open || !x.body && !bare;
                for d in &x.fields {
                    let y = &me.decls[*d as usize];
                    if y.name == n {
                        // The name of a class in it is that class, though its constructors go by it too.
                        let class = x.decl.filter(|_| n == x.name && y.sort == Sort::Fun);
                        out.hits.push((r.0, class.unwrap_or(*d)));
                    } else if y.name == 0 {
                        let v = self.ty(r.0, y.ty);
                        let inner = self.member(&v, n);
                        unknown |= inner.unknown;
                        out.hits.extend(inner.hits);
                    }
                }
                out.hits.dedup();
                if out.hits.is_empty() && self.cpp && !me.cpp {
                    // `enum` in a `struct` of a header read as C, where it is outside.
                    let inner = |d: &&Ix| {
                        me.decls[**d as usize].name == n && matches!(me.decls[**d as usize].sort, Sort::Const | Sort::Tag | Sort::Type)
                    };
                    out.hits.extend(me.top.iter().filter(inner).map(|d| (r.0, *d)));
                }
                let mut macros = if out.hits.is_empty() { x.macros.clone() } else { vec![] };
                let mut at = 0;
                while let Some(m) = macros.get(at).copied() {
                    let m = &m;
                    at += 1;
                    // C++: whatever is said in it, or put together there.
                    unknown |= self.cpp && self.w.in_macros().get(&n).is_some_and(|by| by.contains(m));
                    let by: Vec<Id> = self.look(0, *m).iter().filter(|h| self.w.decl(**h).mac.is_some()).copied().collect();
                    unknown |= by.is_empty();
                    let has = |h: &Id| {
                        let m = &self.w.c(h.0).macros[self.w.decl(*h).mac.unwrap_or(0) as usize];
                        m.makes.contains(&n)
                    };
                    let hits: Vec<Id> = by.iter().filter(|h| has(h)).copied().collect();
                    out.hits.extend(hits);
                    for w in self.w.macros_in().get(m).into_iter().flatten().filter(|w| !x.macros.contains(w)) {
                        if !macros.contains(w) {
                            macros.push(*w);
                        }
                    }
                }
                if self.cpp && out.hits.is_empty() && !unknown && !x.macros.is_empty() {
                    let word = self.w.c(self.f).words.get(&n).cloned();
                    unknown = word.is_none_or(|w| self.is_made_up(n, &w));
                }
                if out.hits.is_empty() {
                    for b in &x.bases {
                        let v = self.ty(r.0, *b);
                        let up = match &v {
                            // The name of a base is known in what is based on it.
                            V::Rec(b, _) if self.w.rec(*b).name == n && n != 0 => {
                                Found { hits: self.w.rec(*b).decl.map(|d| (b.0, d)).into_iter().collect(), ..Found::default() }
                            }
                            _ => self.member(&v, n),
                        };
                        unknown |= !up.absent && up.hits.is_empty();
                        out.weak |= up.weak;
                        out.hits.extend(up.hits);
                    }
                    out.far = x.open;
                    out.weak |= x.open;
                }
                out.unknown = out.hits.is_empty() && unknown;
                out.absent = out.hits.is_empty() && !unknown;
                // Another version of a template may be the one.
                out.weak |= !args.is_empty() && self.w.tags.get(&x.name).is_some_and(|t| t.len() > 1);
                let is_version = |t: &Id| self.w.decl(*t).rec.is_some_and(|i| self.w.rec((t.0, i)).version);
                out.weak |= self.w.tags.get(&x.name).is_some_and(|t| t.len() > 1 && t.iter().any(is_version));
                // `template <class T> struct scanner {};`: others say what is in it.
                out.weak |= !args.is_empty() && x.fields.iter().all(|d| me.decls[*d as usize].name == x.name);
                let others = x.name != 0 && self.w.twins().get(&(x.name, self.w.place(*r))).is_some_and(|all| all.iter().any(|t| t != r));
                let firm = !others || self.near.is_firm(r.0) || self.wide.as_ref().is_some_and(|w| w.is_firm(r.0));
                out.weak |= !firm
                    || (others || x.name == 0 && r.0 != self.f) && self.is_doubtful()
                    || others && x.decl.is_some_and(|d| me.decls[d as usize].cond)
                    || super::libc::sources(x.name).is_some()
                    || me.words.get(&x.name).is_some_and(|w| super::libc::may_have(w));
                out
            }
            V::Ptr(x) => self.member(x, n),
            V::Type(x) => self.member(x, n),
            V::Any(all) => {
                let mut out = Found { absent: true, ..Found::default() };
                for v in all.iter() {
                    let f = self.member(v, n);
                    out.absent &= f.absent;
                    out.weak |= f.weak;
                    out.unknown |= f.unknown || !f.absent && f.hits.is_empty();
                    out.hits.extend(f.hits);
                }
                out.absent &= out.hits.is_empty();
                out.unknown &= out.hits.is_empty();
                out
            }
            // All that these have, for the many classes based on them.
            V::Std(b, _) if is_small(*b) => {
                let has = n == *b || ["what", "shared_from_this", "weak_from_this"].iter().any(|w| name(w) == n);
                Found { unknown: has, absent: !has, ..Found::default() }
            }
            // Of something that is not the project's.
            V::Std(..) => Found::default(),
            _ => Found { unknown: true, ..Found::default() },
        }
    }

    // ── Values ────────────────────────────────────────────────────────────

    fn ex(&mut self, f: u32, e: Ix) -> V {
        if e == 0 {
            return V::Unknown;
        }
        if let Some(v) = self.exs.get(&(f, e)) {
            return v.clone();
        }
        self.steps += 1;
        if self.depth > MAX_DEPTH || self.steps > MAX_STEPS {
            return V::Unknown;
        }
        self.exs.insert((f, e), V::Unknown);
        self.depth += 1;
        let v = self.ex_new(f, e);
        self.depth -= 1;
        self.exs.insert((f, e), v.clone());
        v
    }

    fn ex_new(&mut self, f: u32, e: Ix) -> V {
        let me = self.w.c(f);
        match &me.exs[e as usize] {
            E::Unknown => V::Unknown,
            E::Prim(p) => V::Prim(*p),
            E::Str => V::Ptr(Rc::new(V::Prim(P::Char))),
            E::Name(..) | E::Path(_) | E::Member(..) | E::Arrow(..) | E::Local(_) => {
                let found = self.named(f, e);
                if let (true, true, E::Member(..) | E::Arrow(..)) = (self.cpp, found.hits.is_empty(), &me.exs[e as usize]) {
                    return self.std_part(f, e);
                }
                self.value_of(&found)
            }
            E::Call(c) => {
                let callee = me.calls[*c as usize].callee;
                if callee == 0 {
                    return V::Unknown;
                }
                let v = match &me.exs[callee as usize] {
                    E::Name(..) | E::Path(_) | E::Member(..) | E::Arrow(..) => {
                        let found = self.named(f, callee);
                        match found.hits.is_empty() {
                            true => {
                                return match me.exs[callee as usize] {
                                    E::Path(t) => self.made_by_std(f, t, *c),
                                    E::Member(..) | E::Arrow(..) if self.cpp => self.std_part(f, callee),
                                    _ => V::Unknown,
                                };
                            }
                            false if found.far => return V::Unknown,
                            false => return self.gives(&found.hits),
                        }
                    }
                    _ => self.ex(f, callee),
                };
                self.result(&v)
            }
            E::At(x) => {
                let v = self.ex(f, *x);
                match &v {
                    V::Ptr(x) => (**x).clone(),
                    V::Std(n, a) if !a.is_empty() => {
                        if is_map(*n) && a.len() > 1 {
                            a[1].clone()
                        } else {
                            a[0].clone()
                        }
                    }
                    V::Rec(..) if self.cpp => {
                        let found = self.member(&v, name("operator[]"));
                        self.gives(&found.hits)
                    }
                    _ => V::Unknown,
                }
            }
            E::Deref(x) => {
                let v = self.ex(f, *x);
                match &v {
                    V::Fn(..) | V::Funs(_) => v,
                    V::Rec(..) if self.cpp => {
                        let found = self.member(&v, name("operator*"));
                        self.gives(&found.hits)
                    }
                    V::Prim(_) => V::Unknown,
                    _ => self.pointee(&v),
                }
            }
            E::Addr(x) => {
                let v = self.ex(f, *x);
                match v {
                    V::Funs(_) | V::Unknown => v,
                    _ => V::Ptr(Rc::new(v)),
                }
            }
            E::Cast(t) => self.ty(f, *t),
            E::Either(t, call) => {
                let found = match &me.tys[*t as usize] {
                    T::Path { segs, .. } => self.part(f, *t, segs.len()),
                    _ => Found::default(),
                };
                let sort = found.hits.first().map(|h| self.w.decl(*h).sort);
                match sort {
                    Some(Sort::Type | Sort::Tag) => self.ty(f, *t),
                    Some(_) => self.ex(f, *call),
                    None => V::Unknown,
                }
            }
            E::Sum(a, b) => {
                let (a, b) = (self.ex(f, *a), self.ex(f, *b));
                match (&a, &b) {
                    (V::Ptr(_), _) => a,
                    (_, V::Ptr(_)) => b,
                    (V::Prim(P::Float), V::Prim(_)) | (V::Prim(_), V::Prim(P::Float)) => V::Prim(P::Float),
                    (V::Prim(_), V::Prim(_)) => V::Prim(P::Int),
                    _ => V::Unknown,
                }
            }
            E::Or(a, b) => match self.ex(f, *a) {
                V::Unknown | V::Prim(P::Nil | P::Int) => self.ex(f, *b),
                V::Ptr(x) if matches!(*x, V::Prim(P::Void) | V::Unknown) => self.ex(f, *b),
                v => v,
            },
            E::This(s) => match self.class_around(f, *s) {
                Some(v) => V::Ptr(Rc::new(v)),
                None => V::Unknown,
            },
            E::New(t, _) => self.ty(f, *t),
            E::Each(x) => {
                let v = self.ex(f, *x);
                match &v {
                    V::Ptr(x) => (**x).clone(),
                    V::Std(n, a) if a.len() > 1 && is_map(*n) => V::Std(name("pair"), a[..2].into()),
                    V::Std(_, a) if !a.is_empty() => a[0].clone(),
                    V::Rec(..) => {
                        let found = self.member(&v, name("begin"));
                        let v = self.gives(&found.hits);
                        match &v {
                            V::Rec(..) => {
                                let found = self.member(&v, name("operator*"));
                                self.gives(&found.hits)
                            }
                            _ => self.pointee(&v),
                        }
                    }
                    _ => V::Unknown,
                }
            }
            E::Lambda(x) => V::Fn(f, *x),
            E::Part(x, n) => match self.ex(f, *x) {
                V::Std(_, a) => a.get(*n as usize).cloned().unwrap_or(V::Unknown),
                V::Rec(r, _) => {
                    let x = self.w.rec(r);
                    match x.fields.get(*n as usize) {
                        Some(d) if !x.open && x.macros.is_empty() && x.bases.is_empty() => {
                            self.ty(r.0, self.w.c(r.0).decls[*d as usize].ty)
                        }
                        _ => V::Unknown,
                    }
                }
                _ => V::Unknown,
            },
        }
    }

    fn std_part(&mut self, f: u32, e: Ix) -> V {
        let (v, n) = match self.w.c(f).exs[e as usize] {
            E::Member(o, n) => (self.ex(f, o), n),
            E::Arrow(o, n) => {
                let v = self.ex(f, o);
                (self.pointee(&v), n)
            }
            _ => return V::Unknown,
        };
        self.of_std(&v, n)
    }

    /// What `v`, of the C++ library, gives for its member `n`.
    fn of_std(&mut self, v: &V, n: Name) -> V {
        let V::Std(kind, a) = v else { return V::Unknown };
        let is = |all: &[&str]| all.iter().any(|w| name(w) == n);
        if a.is_empty() {
            return V::Unknown;
        }
        let map = is_map(*kind);
        if is(&["begin", "end", "cbegin", "cend", "rbegin", "rend", "find", "lower_bound", "upper_bound"]) && !is_holder(*kind) {
            let on = if map && a.len() > 1 { V::Std(name("pair"), a[..2].into()) } else { a[0].clone() };
            return V::Std(ITERATOR, [on].into());
        }
        if map {
            return if is(&["at"]) && a.len() > 1 { a[1].clone() } else { V::Unknown };
        }
        if is(&["first", "second"]) && *kind == name("pair") {
            return a.get((n == name("second")) as usize).cloned().unwrap_or(V::Unknown);
        }
        if is(&["front", "back", "at", "top", "value"]) {
            return a[0].clone();
        }
        if is(&["get", "release"]) && is_holder(*kind) { V::Ptr(Rc::new(a[0].clone())) } else { V::Unknown }
    }

    /// `std::make_unique<Foo>()`
    fn made_by_std(&mut self, f: u32, t: Ix, call: Ix) -> V {
        let T::Path { segs, args, .. } = &self.w.c(f).tys[t as usize] else { return V::Unknown };
        let last = segs[segs.len() - 1];
        // `std::move(x)` is `x`.
        if segs[0] != STD {
            return V::Unknown;
        }
        if ["move", "forward", "ref", "cref"].iter().any(|w| name(w) == last)
            && let [x] = self.w.c(f).calls[call as usize].args[..]
        {
            return self.ex(f, x);
        }
        let kind = [("make_unique", "unique_ptr"), ("make_shared", "shared_ptr")].into_iter().find(|k| name(k.0) == last);
        match (kind, args.first()) {
            (Some(k), Some(a)) => V::Std(name(k.1), [self.ty(f, *a)].into()),
            _ => V::Unknown,
        }
    }

    /// The class whose member is written in scope `s`.
    fn class_around(&mut self, f: u32, s: Ix) -> Option<V> {
        let mut at = Some(s);
        while let Some(i) = at {
            let x = &self.w.c(f).scopes[i as usize];
            match x.around {
                Around::Rec(r) => return Some(V::Rec((f, r), [].into())),
                Around::Out(t) | Around::Made(t) if self.space(f, t).is_none() => return Some(self.ty(f, t)),
                _ => at = x.up,
            }
        }
        None
    }

    fn value_of(&mut self, found: &Found) -> V {
        let mut all: Vec<V> = vec![];
        let funs: Vec<Id> = found.hits.iter().filter(|h| self.w.decl(**h).sort == Sort::Fun).copied().collect();
        if !funs.is_empty() {
            all.push(V::Funs(funs.into()));
        }
        for h in &found.hits {
            let d = self.w.decl(*h);
            let v = match d.sort {
                Sort::Fun => continue,
                Sort::Var | Sort::Field | Sort::Const => self.ty(h.0, d.ty),
                Sort::Type | Sort::Tag => V::Type(Rc::new(self.type_of(&[*h], vec![]))),
                Sort::Macro => {
                    let m = &self.w.c(h.0).macros[d.mac.unwrap_or(0) as usize];
                    if m.odd || m.params.is_some() { V::Unknown } else { self.ex(h.0, m.value) }
                }
                Sort::Alias | Sort::TParam => V::Unknown,
            };
            if !all.contains(&v) {
                all.push(v);
            }
        }
        match all.len() {
            0 => V::Unknown,
            1 => all.pop().expect("one"),
            _ => V::Any(all.into()),
        }
    }

    /// What calling one of these gives.
    fn gives(&mut self, hits: &[Id]) -> V {
        let mut all: Vec<V> = vec![];
        for h in hits {
            let d = self.w.decl(*h);
            let v = match (d.sort, d.fun) {
                (Sort::Fun, Some(f)) => self.ty(h.0, self.w.c(h.0).funs[f as usize].ret),
                (Sort::Macro, _) => {
                    let m = &self.w.c(h.0).macros[d.mac.unwrap_or(0) as usize];
                    match (m.params, m.odd) {
                        (_, true) => V::Unknown,
                        (Some(_), _) => self.ex(h.0, m.value),
                        (None, _) => {
                            let v = self.ex(h.0, m.value);
                            self.result(&v)
                        }
                    }
                }
                (Sort::Type | Sort::Tag, _) => self.type_of(&[*h], vec![]),
                (Sort::Var | Sort::Field, _) => {
                    let v = self.ty(h.0, d.ty);
                    self.result(&v)
                }
                _ => V::Unknown,
            };
            if !all.contains(&v) {
                all.push(v);
            }
        }
        match all.len() {
            0 => V::Unknown,
            1 => all.pop().expect("one"),
            _ => V::Any(all.into()),
        }
    }

    fn result(&mut self, v: &V) -> V {
        match v {
            V::Fn(f, x) => self.ty(*f, self.w.c(*f).funs[*x as usize].ret),
            V::Ptr(x) if matches!(**x, V::Fn(..)) => self.result(x),
            V::Funs(h) => self.gives(h),
            V::Type(x) => (**x).clone(),
            V::Rec(..) => {
                let found = self.member(v, name("operator()"));
                self.gives(&found.hits)
            }
            _ => V::Unknown,
        }
    }

    // ── What is wrong ─────────────────────────────────────────────────────

    /// The definitions to point at for a declaration: that with a body, wherever it is.
    fn targets(&mut self, h: Id) -> Vec<Gid> {
        let d = self.w.decl(h);
        let mut out: Vec<Id> = vec![];
        let c = self.w.c(h.0);
        match d.sort {
            Sort::Fun if !d.body => {
                let around = &c.scopes[d.scope as usize].around;
                if d.of.is_none() && !matches!(around, Around::Rec(_)) {
                    let space = self.w.space_of(c, d.scope);
                    // In this file, or anywhere else.
                    let here = self.look(space, d.name);
                    out.extend(here.iter().filter(|x| self.w.decl(**x).body && self.w.decl(**x).sort == Sort::Fun));
                    if out.is_empty() && !d.is_static {
                        let all = self.w.made.get(&d.name).into_iter().flatten().filter(|x| {
                            let y = self.w.decl(**x);
                            y.sort == Sort::Fun && self.w.space_of(self.w.c(x.0), y.scope) == space
                        });
                        out = self.nearest(all.copied().collect(), h);
                    }
                    if self.cpp && out.len() > 1 {
                        self.like(&mut out, h);
                    }
                } else if let Around::Rec(r) = around {
                    let class = c.recs[*r as usize].name;
                    let around = self.outer((h.0, *r)).map(|o| self.w.rec(o).name);
                    let mut all: Vec<Id> = self
                        .w
                        .outs
                        .get(&d.name)
                        .into_iter()
                        .flatten()
                        .filter(|x| {
                            let y = self.w.decl(**x);
                            let T::Path { segs, .. } = &self.w.c(x.0).tys[y.of.unwrap_or(0) as usize] else { return false };
                            // `Foo::Bar::baz` is not of a `Bar` that is on its own.
                            let up = segs.len().checked_sub(2).map(|i| segs[i]);
                            let fits = match around {
                                Some(a) => up == Some(a),
                                None => up.is_none_or(|u| !self.w.tags.contains_key(&u)),
                            };
                            y.body && segs.last() == Some(&class) && fits
                        })
                        .copied()
                        .collect();
                    let space = self.w.space_of(c, d.scope);
                    if all.iter().any(|x| self.w.space_of(self.w.c(x.0), self.w.decl(*x).scope) == space) {
                        all.retain(|x| self.w.space_of(self.w.c(x.0), self.w.decl(*x).scope) == space);
                    }
                    out = self.nearest(all, h);
                    if out.len() > 1 {
                        self.like(&mut out, h);
                    }
                }
            }
            Sort::Var if d.is_extern => {
                let all = self.w.made.get(&d.name).into_iter().flatten().filter(|x| self.w.decl(**x).sort == Sort::Var);
                out = self.nearest(all.copied().collect(), h);
            }
            Sort::Tag if !d.body => {
                let all = self.w.tags.get(&d.name).into_iter().flatten().copied().collect::<Vec<_>>();
                let seen: Vec<Id> = all.iter().filter(|x| self.near.has(x.0)).copied().collect();
                out = if seen.is_empty() { self.nearest(all, h) } else { seen };
            }
            _ => {}
        }
        if out.is_empty() {
            out.push(h);
        }
        out.iter().filter_map(|h| self.w.gid(*h)).collect()
    }

    /// Of functions with the same name, those that take what `h` takes.
    fn like(&self, out: &mut Vec<Id>, h: Id) {
        let takes = |h: &Id| {
            let f = &self.w.c(h.0).funs[self.w.decl(*h).fun? as usize];
            Some((f.params.len(), f.is_const))
        };
        let want = takes(&h);
        let fit: Vec<Id> = out.iter().filter(|x| takes(x) == want).copied().collect();
        if !fit.is_empty() {
            *out = fit;
        }
    }

    /// Of several definitions, those in files that see declaration `h`.
    fn nearest(&self, all: Vec<Id>, h: Id) -> Vec<Id> {
        if all.len() < 2 {
            return all;
        }
        let sees = |f: u32| {
            let mut seen: FxHashSet<u32> = [f].into_iter().collect();
            let mut todo = vec![f];
            while let Some(x) = todo.pop() {
                if x == h.0 {
                    return true;
                }
                for d in self.w.files[x as usize].dests.values() {
                    if let Dest::File(t) = d
                        && seen.insert(*t)
                    {
                        todo.push(*t);
                    }
                }
            }
            false
        };
        let some: Vec<Id> = all.iter().filter(|x| sees(x.0)).copied().collect();
        if some.is_empty() { all } else { some }
    }

    /// May a name that nothing declares be there all the same?
    fn claim(&mut self, n: Name, word: &str, at: &Place, r: &Ref) -> Claim {
        let me = self.w.c(self.f);
        if word.starts_with('_') && at.soft {
            // `_strdup` and its like, of one system.
            return Claim::None;
        }
        if super::libc::may_have(word) {
            // It is there if its header is, and that can be told.
            let Some(from) = super::libc::sources(n) else { return Claim::None };
            if self.by.is_empty() && self.near.list.len() < 2 && self.near.heads.is_empty() {
                return Claim::None;
            }
            let there = |v: &View| v.cpp || !v.whole || !v.lent.is_empty() || from.iter().any(|h| v.heads.contains(h));
            // A header may count on the sources to bring it, but then on each of them.
            let seen = there(&self.near)
                || self.wide.as_ref().is_some_and(there)
                    && !(!self.is_doubtful()
                        && self.by.iter().any(|s| {
                            let v = self.w.seen(*s);
                            v.is_firm(self.f) && !v.doubt && !there(v)
                        }));
            return if seen || self.cpp || self.elsewhere || at.soft || self.is_given(at) || self.is_handed(n, r.from) {
                Claim::None
            } else {
                Claim::Sure
            };
        }
        let loud = word.to_uppercase() == word;
        let config = self.near.config || self.wide.as_ref().is_some_and(|w| w.config);
        if self.w.build.is_some_and(|b| b.contains(&n)) && (loud || config) || loud && config || self.w.asked.contains(&n) {
            return Claim::None;
        }
        // A header that nobody includes, or not in a way that can be seen. A source with nothing to go by.
        let apart = self.wide.is_none() && (!is_source(&self.w.files[self.f as usize].path) || me.includes.is_empty());
        // In a branch of an `#if`, only what is nowhere at all.
        let (about, holds) = (me.about.get(at.cond as usize), me.holds.get(at.cond as usize));
        // Those whose names are all known do not have it.
        let may_lend = super::outside::may_have(word);
        let apart_from = |v: &View| {
            about.zip(holds).is_some_and(|(a, h)| {
                !a.iter().all(|w| self.w.common.contains(w))
                    && v.miss.iter().chain(v.lent.iter().filter(|_| may_lend)).all(|(f, i)| {
                        let c = self.w.c(*f);
                        // It is about something else, or never there together with this.
                        !c.about[*i as usize].iter().any(|w| a.contains(w) && !self.w.common.contains(w))
                            || c.holds[*i as usize].iter().any(|(q, yes)| h.contains(&(*q, !yes)))
                    })
            })
        };
        // A word that can only be a macro, and there is none.
        let macros = |d: DefIx| me.decls.iter().any(|x| x.def == Some(d) && x.mac.is_some());
        let bare = loud
            && at.cond == 0
            && matches!(at.r, R::Word(_, false) | R::Call(_))
            && word.len() > 3
            && !self.w.names.contains_key(&(0, n))
            && !r.from.is_some_and(macros);
        let soft = at.soft
            && !bare
            && !(at.cond != 0
                && !self.w.names.contains_key(&(0, n))
                && apart_from(&self.near)
                && self.wide.as_ref().is_none_or(apart_from));
        let seen = !apart && self.is_seen(n);
        let lent = |v: &View| !v.lent.is_empty();
        if lent(&self.near) || self.wide.as_ref().is_some_and(lent) {
            // One of those has it. What a header has for one system only is in the list as well.
            if super::outside::may_have(word) || super::outside::is_for_one(&self.w.files[self.f as usize].path) {
                return self.likely(line!());
            }
        }
        if self.elsewhere || soft || me.strange || !seen && !(at.cond == 0 && self.is_on_its_own(n)) || self.is_given(at) {
            return self.likely(line!());
        }
        // Where a macro opens the spaces, which of them one is in is not known.
        if self.cpp && !self.w.hazy.is_empty() && !self.is_nowhere(n) {
            return self.likely(line!());
        }
        if self.is_made_up(n, word) || self.w.hazy.iter().any(|h| h.1.contains(&n)) {
            return self.likely(line!());
        }
        if !self.near.miss.is_empty() && self.has_kin(n, word) {
            return self.likely(line!());
        }
        // A macro that makes a test may name something for it.
        let test = |d: DefIx| self.w.files[self.f as usize].facts.defs[d as usize].kind == Kind::Test;
        if self.cpp && r.from.is_some_and(test) && self.w.in_macros().contains_key(&n) {
            return self.likely(line!());
        }
        if self.is_handed(n, r.from) {
            return self.likely(line!());
        }
        if self.cpp {
            // Often used without saying that it is of `std`.
            if super::libc::is_std(n) {
                return Claim::None;
            }
            // `TEST_CASE`, `Catch::Approx`, `testing::Values`.
            let lent = self.wide.as_ref().is_some_and(|w| w.tests) && self.w.files[self.f as usize].path.contains("test");
            let small = |w: &str| w.len() > 1 && w.starts_with(|c: char| c.is_ascii_lowercase() || c == '_');
            if (self.near.tests || lent) && (!small(word) || TESTS.contains(&n) || word == "info") {
                return self.likely(line!());
            }
            // A function is found by what it is given, too, wherever that is from.
            let later =
                matches!(at.r, R::Call(x) if self.w.called().contains_key(&n) || me.calls[x as usize].args.iter().any(|a| self.waits(*a)));
            return match if later { self.likely(line!()) } else { self.in_reach(word) } {
                Claim::Sure if !seen => Claim::Apart,
                other => other,
            };
        }
        Claim::Sure
    }

    /// For `explain`: where it was decided that it is not sure.
    fn likely(&mut self, line: u32) -> Claim {
        self.why = line;
        Claim::Likely
    }

    /// C++: a header brings all it needs itself, as far as can be seen, and the project does not have
    /// this name anywhere. Only a header from outside, included before it, could.
    fn is_on_its_own(&self, n: Name) -> bool {
        self.cpp
            && !self.w.c(self.f).includes.is_empty()
            && !self.near.doubt
            && self.near.miss.iter().all(|m| m.1 != 0)
            && self.is_nowhere(n)
    }

    /// `FOR_EACH(x, list)` may declare `x`.
    fn is_handed(&mut self, n: Name, by: Option<DefIx>) -> bool {
        let handed = &self.w.c(self.f).handed;
        handed.iter().any(|(from, w, call)| *w == n && *from == by && !self.is_plain(*call, None))
    }

    /// Are there other words in this file that start as this one does, and are nowhere either? `MHD_YES`
    /// next to `MHD_NO`: both are of a header that is only included under some `#if`.
    fn has_kin(&self, n: Name, word: &str) -> bool {
        // `_lock_file` and `_unlock_file`.
        let own = word.starts_with('_');
        let Some(k) = word.find('_').filter(|k| own || *k > 1) else { return false };
        // `TPMT_HA` and `TPM2B_NAME`.
        let start = if !own && word.is_ascii() && word.to_uppercase() == word { &word[..k.min(3)] } else { &word[..=k] };
        // `uv_foo` is ours where most of what starts so is.
        if !own && start.to_lowercase() == start && self.w.starts(start) > 40 {
            return false;
        }
        // `CPPHTTPLIB_` is long enough to be of one project alone.
        if !own && k > 4 && self.w.starts(&word[..=k]) > 9 {
            return false;
        }
        let (c, facts) = (self.w.c(self.f), &self.w.files[self.f as usize].facts);
        let mine = |m: Name| c.decls.iter().any(|d| d.name == m);
        c.refs.iter().zip(&facts.refs).any(|(p, r)| {
            let Target::Nom(_, m) = r.target else { return false };
            // `_fseeki64`: one that is known to be of Windows says nothing of the others.
            let like = |w: &Str| w.starts_with(start) && !super::libc::may_have(w) && !super::outside::may_have(w);
            // Not `is_same` in what could not be read.
            let bare = !self.is_member(p.r) && !matches!(p.r, R::Local) && !(self.cpp && matches!(p.r, R::Word(..)));
            m != n && bare && c.words.get(&m).is_some_and(like) && self.is_nowhere(m) && !mine(m)
        })
    }

    /// May a macro have put this name together, or declare it?
    fn is_made_up(&mut self, n: Name, word: &str) -> bool {
        let files: Vec<u32> = self.near.list.iter().chain(self.wide.iter().flat_map(|w| &w.list)).copied().collect();
        let mut glues: Vec<&(Str, Str)> = vec![];
        // A word given to a macro becomes part of another only if some macro joins them.
        let joins: FxHashSet<&(Str, Str)> = files.iter().flat_map(|f| &self.w.c(*f).macros).flat_map(|m| &m.glues).collect();
        let first = joins.iter().any(|(a, b)| a.is_empty() && word.ends_with(&**b));
        let last = joins.iter().any(|(a, b)| b.is_empty() && word.starts_with(&**a));
        for f in files.iter().copied() {
            let c = self.w.c(f);
            let made = c.makers.iter().any(|(by, words)| {
                let known = self.look(0, *by).iter().any(|h| self.w.decl(*h).mac.is_some());
                let ends = |w: &str| w.len() > 2 && (first && word.starts_with(w) || last && word.ends_with(w));
                // `TEST(file, size)` in a source comes after the headers it includes.
                let after = f != self.f && is_source(&self.w.files[f as usize].path);
                !after && words.iter().any(|w| if known { **w == *word || ends(w) } else { w.len() > 1 && word.contains(&**w) })
            }) || c.macros.iter().any(|m| m.makes.contains(&n));
            glues.extend(
                c.macros
                    .iter()
                    .flat_map(|m| &m.glues)
                    .filter(|(a, b)| word.len() > a.len() + b.len() && word.starts_with(&**a) && word.ends_with(&**b)),
            );
            // `#define foo our_foo` before `int foo(void);`
            let renamed = c.macros.iter().any(|m| {
                m.params.is_none()
                    && matches!(c.exs.get(m.value as usize), Some(E::Name(v, _)) if *v == n)
                    && self.look(0, m.name).iter().any(|h| self.w.decl(*h).mac.is_none())
            });
            // `enum { LIST(ITEM) }`, where `LIST` says the names.
            let listed = !c.makers.is_empty() && self.w.in_macros().get(&n).is_some_and(|by| c.makers.iter().any(|m| by.contains(&m.0)));
            if made || renamed || listed {
                return true;
            }
        }
        // `OP_##x` makes `OP_ADD` where `ADD` is a word somewhere.
        let middle = |(a, b): &&(Str, Str)| &word[a.len()..word.len() - b.len()];
        let said =
            |f: &u32, n: Name| self.w.c(*f).words.contains_key(&n) || self.w.c(*f).makers.iter().any(|m| m.1.iter().any(|w| name(w) == n));
        // Or `X_##a##_##b`, by its parts.
        let part = |w: &str| {
            w.bytes().all(|b| b.is_ascii_digit())
                || ["int", "long", "short", "char", "float", "double", "unsigned", "signed", "bool", "void"].contains(&w)
                || self.w.names.contains_key(&(0, name(w)))
                || files.iter().any(|f| said(f, name(w)))
        };
        glues.iter().any(|g| {
            let m = middle(g);
            let whole = g.0.is_empty() && g.1.is_empty();
            !whole && part(m) || m.contains('_') && m.split('_').all(part)
        })
    }

    /// Is there a source that has this file, or this one itself, of which all that it includes is known?
    fn is_seen(&self, n: Name) -> bool {
        if self.wide.is_none() || self.by.is_empty() {
            return self.is_whole() && (!self.is_doubtful() || self.is_nowhere(n));
        }
        // What is nowhere at all is not there in another build either.
        let nowhere = self.is_nowhere(n);
        let own = is_source(&self.w.files[self.f as usize].path) && self.w.c(self.f).includes.iter().any(|i| i.cond == 0);
        self.near.whole
            && (nowhere && own
                || (nowhere || !self.near.doubt)
                    && self.by.iter().any(|s| {
                        let v = self.w.seen(*s);
                        v.whole
                            && (nowhere && (v.miss.is_empty() || v.is_firm(self.f) || v.is_clear(self.f)) || !v.doubt && v.is_firm(self.f))
                    }))
    }

    /// Nothing here says this name, and only a header that is not here could. Worth a look where it is new.
    fn is_odd(&mut self, n: Name, word: &str, at: &Place, r: &Ref) -> bool {
        word.len() > 2
            && !matches!(at.r, R::Ty(..))
            && (!self.near.miss.is_empty()
                || !self.near.lent.is_empty()
                || self.wide.as_ref().is_some_and(|w| !w.miss.is_empty() || !w.lent.is_empty()))
            && !self.elsewhere
            && !self.near.tests
            && !(self.wide.as_ref().is_some_and(|w| w.tests) && self.w.files[self.f as usize].path.contains("test"))
            && self.is_stranger(n, word, at, r)
    }

    /// Nothing that can be read has this name, and no macro that can be read makes it.
    fn is_stranger(&mut self, n: Name, word: &str, at: &Place, r: &Ref) -> bool {
        self.is_nowhere(n)
            && !(!self.near.lent.is_empty() && super::outside::may_have(word))
            && !self.w.in_macros().contains_key(&n)
            && !(self.cpp && super::libc::is_std(n))
            && !self.is_given(at)
            && !self.is_handed(n, r.from)
            && !self.is_made_up(n, word)
    }

    /// No file of the project has it, whichever of them is included.
    fn is_nowhere(&self, n: Name) -> bool {
        if self.cpp { !self.w.said().contains(&n) } else { !self.w.names.contains_key(&(0, n)) }
    }

    /// Are all of these, and all others by that name, a template for some of what it can be given?
    fn is_only_versions(&self, n: Name, hits: &[Id]) -> bool {
        let version = |h: &Id| self.w.decl(*h).rec.is_some_and(|r| self.w.rec((h.0, r)).version);
        let first = |(i, f): (usize, &File)| {
            c(f).is_some_and(|c| c.decls.iter().any(|d| d.name == n && !d.rec.is_some_and(|r| self.w.rec((i as u32, r)).version)))
        };
        hits.iter().all(version) && !self.w.files.iter().enumerate().any(first)
    }

    /// Does the file of `h` include this one before it says that? Then it is not there yet.
    fn comes_after(&self, h: Id) -> bool {
        let line = self.w.decl(h).line;
        h.0 != self.f
            && self.near.whole
            && !self.near.has(h.0)
            && !self.elsewhere
            && self.w.c(h.0).includes.iter().filter(|i| i.cond == 0 && i.line < line).any(|i| {
                let to = self.w.files[h.0 as usize].dests.get(&*format!("{}{}", if i.quoted { '"' } else { '<' }, i.path));
                matches!(to, Some(Dest::File(t)) if *t == self.f || self.w.seen(*t).is_firm(self.f))
            })
    }

    /// A header counts on what is included before it: does some source that has it lack these?
    fn is_missed(&self, hits: &[Id]) -> bool {
        !self.is_doubtful()
            && !self.elsewhere
            && self.by.iter().any(|s| {
                let v = self.w.seen(*s);
                v.whole && !v.doubt && v.is_firm(self.f) && !self.w.c(*s).strange && !hits.iter().any(|h| v.has(h.0))
            })
    }

    /// C++: is every `using namespace` seen from here one that is known?
    fn in_reach(&mut self, word: &str) -> Claim {
        // What a source says for itself comes after the headers it includes.
        let after = |f: u32| f != self.f && is_source(&self.w.files[f as usize].path);
        let has = |f: u32| !after(f) && (self.near.has(f) || self.wide.as_ref().is_some_and(|w| w.has(f)));
        let all: Vec<Id> =
            self.w.usings.values().flatten().filter(|u| has(u.0) && (u.0 == self.f || !self.w.inner.contains(u))).copied().collect();
        // `std` itself was asked already. What is in the spaces in it, the list of outside names has.
        let plain = ["literals", "string_literals", "string_view_literals", "chrono_literals", "placeholders"].map(name);
        let other = !super::outside::may_have(word);
        let std = |w: &World, (f, t): Id| matches!(&w.c(f).tys[t as usize], T::Path { segs, .. } if segs[0] == STD && (segs.len() == 1 || other || plain.contains(&segs[1])));
        for (f, t) in all {
            if !std(self.w, (f, t)) && self.space(f, t).is_none_or(|k| self.is_std(k)) {
                return self.likely(line!());
            }
        }
        Claim::Sure
    }

    /// Is it an argument of something that may be a macro and do with it as it likes?
    fn is_given(&mut self, at: &Place) -> bool {
        let (mut within, mut nth) = (at.within, at.nth);
        while within != 0 {
            if !self.is_plain(within - 1, Some(nth)) {
                return true;
            }
            let c = &self.w.c(self.f).calls[within as usize - 1];
            (within, nth) = (c.within, c.nth);
        }
        false
    }

    /// Does this call take its arguments as values, and no more?
    fn is_plain(&mut self, call: Ix, nth: Option<u32>) -> bool {
        let f = self.f;
        let callee = self.w.c(f).calls[call as usize].callee;
        let found = self.named(f, callee);
        if found.hits.is_empty() {
            let E::Name(n, _) = self.w.c(f).exs[callee as usize] else {
                // Of an object, or worked out: no macro.
                return true;
            };
            // Functions of C, some of which may be macros but behave as functions.
            let odd = ["offsetof", "va_arg", "va_start", "container_of", "FD_SET", "LIST_FOREACH"].iter().any(|w| name(w) == n);
            return super::libc::sources(n).is_some() && !odd && !self.w.c(f).words.get(&n).is_some_and(|w| w.to_uppercase() == **w);
        }
        found.hits.iter().all(|h| {
            let d = self.w.decl(*h);
            let Some(m) = d.mac else { return true };
            let m = &self.w.c(h.0).macros[m as usize];
            match nth {
                Some(n) => m.roles.get(n as usize).is_some_and(|r| *r == Role::Value),
                None => m.roles.iter().all(|r| *r == Role::Value) && m.makes.is_empty(),
            }
        })
    }

    /// Does a call that passes `n` fit this declaration? And what it takes, if not.
    fn fits(&mut self, h: Id, n: u32) -> Result<(), String> {
        let d = self.w.decl(h);
        let c = self.w.c(h.0);
        let (g, f) = match d.sort {
            Sort::Macro => {
                let m = &c.macros[d.mac.unwrap_or(0) as usize];
                let Some(p) = m.params else { return Ok(()) };
                let ok = n == p || m.rest && n + 1 >= p || p == 1 && n == 0;
                return if ok { Ok(()) } else { Err(takes(p, if m.rest { None } else { Some(p) })) };
            }
            _ => match self.called(h) {
                Some((g, x)) => (g, &self.w.c(g).funs[x as usize]),
                None => return Ok(()),
            },
        };
        // The system may have another by that name.
        if d.cond && self.w.gid(h).is_some_and(|g| super::libc::may_have(&self.w.files[g.file as usize].facts.defs[g.def as usize].name)) {
            return Ok(());
        }
        if f.vague || f.generic || n >= f.required && (f.rest || n as usize <= f.params.len()) {
            return Ok(());
        }
        // `int f(ARGS)`: what a macro stands for there, nobody has looked at.
        if self.has_macro(g, &f.params) || self.cpp && d.sort == Sort::Fun && !d.body && self.is_object(g, &f.params) {
            return Ok(());
        }
        Err(takes(f.required, if f.rest { None } else { Some(f.params.len() as u32) }))
    }

    /// What `h` takes, be it a function or something that points at one.
    fn called(&mut self, h: Id) -> Option<(u32, Ix)> {
        let d = self.w.decl(h);
        match d.sort {
            Sort::Fun => Some((h.0, d.fun?)),
            Sort::Var | Sort::Field => match self.ty(h.0, d.ty) {
                V::Fn(g, x) => Some((g, x)),
                V::Ptr(x) => {
                    if let V::Fn(g, x) = *x {
                        Some((g, x))
                    } else {
                        None
                    }
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// `Foo x(y);` reads as a function that takes a `y`, but `y` is no type: `x` is a `Foo`.
    fn is_object(&mut self, f: u32, params: &[Ix]) -> bool {
        params.iter().any(|p| {
            let T::Path { segs, scope, .. } = &self.w.c(f).tys[*p as usize] else { return false };
            let hits = self.any(f, segs[segs.len() - 1], *scope);
            !hits.is_empty() && hits.iter().all(|h| matches!(self.w.decl(*h).sort, Sort::Fun | Sort::Var | Sort::Const))
        })
    }

    fn has_macro(&mut self, f: u32, params: &[Ix]) -> bool {
        params.iter().any(|p| {
            let T::Path { segs, .. } = &self.w.c(f).tys[*p as usize] else { return *p == 0 };
            let hits = self.look(0, segs[0]);
            let odd = |h: &Id| {
                self.w.decl(*h).mac.is_some_and(|m| {
                    let m = &self.w.c(h.0).macros[m as usize];
                    m.several || m.empty || params.len() == 1
                })
            };
            !hits.is_empty() && hits.iter().all(odd)
                || hits.is_empty() && !self.cpp && self.w.c(f).words.get(&segs[0]).is_some_and(|w| w.to_uppercase() == **w)
        })
    }

    /// May a macro have made another function of this name? `DECLARE_BOTH(Status, Get, int x);` in a class does.
    fn is_one_made(&self, found: &Found) -> bool {
        let Some(word) =
            found.hits.iter().find_map(|h| self.w.gid(*h)).map(|g| &self.w.files[g.file as usize].facts.defs[g.def as usize].name)
        else {
            return false;
        };
        found.hits.iter().any(|h| self.w.c(h.0).makers.iter().any(|(_, words)| words.iter().any(|w| **w == **word)))
    }

    fn misfit(&mut self, i: u32, call: Ix, found: &Found, out: &mut Links) {
        let f = self.f;
        let c = &self.w.c(f).calls[call as usize];
        if found.hits.is_empty() || found.unknown || self.elsewhere && (self.cpp || !found.hits.iter().any(|h| self.near.is_firm(h.0))) {
            return;
        }
        if self.cpp
            && !found.hits.iter().any(|h| self.w.decl(*h).sort == Sort::Fun)
            && let Some(v) = self.made_of(&found.hits).filter(|_| self.w.decl(found.hits[0]).sort != Sort::Field)
        {
            self.misbuilt(i, &v, call, out);
            return self.whole(&v, out);
        }
        // A class around it that is not known in full may have one of its own.
        let hidden = self.cpp
            && match self.w.c(f).exs[c.callee as usize] {
                E::Name(n, s) => {
                    let d = self.w.decl(found.hits[0]);
                    // Or the namespace of what it is given has.
                    let of_rec = |d: &Decl, f: u32| matches!(self.w.c(f).scopes[d.scope as usize].around, Around::Rec(_));
                    let all = self.w.called().get(&n).filter(|a| !c.args.is_empty() && a.len() < 200).cloned().unwrap_or_default();
                    // One of a source that is not included here cannot be meant, nor one that is said to be of a class.
                    let out = |h: &Id| !self.near.has(h.0) && h.0 != f && is_source(&self.w.files[h.0 as usize].path);
                    let all: Vec<Id> =
                        all.into_iter().filter(|h| !of_rec(self.w.decl(*h), h.0) && self.w.decl(*h).of.is_none() && !out(h)).collect();
                    let other = all.iter().any(|h| c.argc.is_none_or(|n| self.fits(*h, n).is_ok()));
                    other || !matches!(self.w.c(found.hits[0].0).scopes[d.scope as usize].around, Around::Rec(_)) && self.is_vague(f, s)
                }
                _ => false,
            };
        // `<process.h>` may be the one for another system, which has it too.
        let twin = || match self.w.c(f).exs[c.callee as usize] {
            E::Name(n, _) if self.is_doubtful() => {
                let file = |f: u32| self.w.files[f as usize].path.rsplit('/').next();
                self.w
                    .called()
                    .get(&n)
                    .is_some_and(|all| all.iter().any(|h| !found.hits.contains(h) && found.hits.iter().any(|x| file(x.0) == file(h.0))))
            }
            _ => false,
        };
        let hidden = hidden || twin();
        let hidden = hidden || self.cpp && self.is_one_made(found);
        // In a branch for some builds, where the type may be another one.
        let hidden = hidden || found.weak && self.w.c(f).refs[i as usize].soft;
        if let Some(n) = c.argc.filter(|_| !hidden && !self.is_several(&c.args)) {
            if self.cpp
                && n > 0
                && self.is_mixed(&found.hits, call)
                && let Some(to) = self.targets(found.hits[0]).into_iter().next().filter(|t| (t.file as usize) < self.w.own)
            {
                let why = if found.hits.len() > 1 { "none of that name takes these" } else { "takes something else" };
                out.misfits.push(Misfit { at: (f, i), to, why: why.into(), line: None });
                return;
            }
            let mut why = None;
            for h in &found.hits {
                match self.fits(*h, n) {
                    Ok(()) => {
                        why = None;
                        break;
                    }
                    Err(w) => why = why.or(Some((w, *h))),
                }
            }
            if let Some((w, h)) = why {
                let to = self.targets(h).into_iter().next().or_else(|| {
                    // A variable of a function has no definition to point at.
                    let from = self.w.files[f as usize].facts.refs[i as usize].from?;
                    Some(Gid { file: f, def: from })
                });
                if let Some(to) = to.filter(|t| (t.file as usize) < self.w.own) {
                    out.misfits.push(Misfit { at: (f, i), to, why: format!("{w}, passes {n}"), line: None });
                    return;
                }
            }
        }
        // Functions passed on: do they take what they will be called with?
        if let [h] = found.hits[..]
            && let Some((g, fun)) = self.called(h)
        {
            let params = &self.w.c(g).funs[fun as usize].params;
            for (a, p) in c.args.iter().zip(params) {
                let mut a = *a;
                if let E::Addr(x) = self.w.c(f).exs[a as usize] {
                    a = x;
                }
                if matches!(self.w.c(f).exs[a as usize], E::Name(..)) {
                    let refs = &self.w.c(f).refs;
                    // It stands after the call it is given to.
                    let rf = (i as usize..refs.len().min(i as usize + 400)).find(|j| matches!(refs[*j].r, R::Ex(e) if e == a));
                    if let Some(rf) = rf {
                        self.handed_over(a, (g, *p), rf as u32, out);
                    }
                }
            }
        }
    }

    /// Is one of them a macro that stands for more than one?
    fn is_several(&mut self, args: &[Ix]) -> bool {
        let f = self.f;
        args.iter().any(|a| {
            let e = match self.w.c(f).exs[*a as usize] {
                E::Call(c) => self.w.c(f).calls[c as usize].callee,
                _ => *a,
            };
            let E::Name(n, _) = self.w.c(f).exs[e as usize] else { return false };
            self.look(0, n).iter().any(|h| self.w.decl(*h).mac.is_some_and(|m| self.w.c(h.0).macros[m as usize].several))
        })
    }

    /// A function given where one of a certain type is wanted.
    fn handed_over(&mut self, e: Ix, want: Id, rf: u32, out: &mut Links) {
        let f = self.f;
        let found = self.named(f, e);
        let [h] = found.hits[..] else { return };
        let d = self.w.decl(h);
        let (Sort::Fun, Some(x)) = (d.sort, d.fun) else { return };
        let mut v = self.ty(want.0, want.1);
        if let V::Ptr(x) = v {
            v = (*x).clone();
        }
        let V::Fn(g, y) = v else { return };
        let (a, b) = (&self.w.c(h.0).funs[x as usize], &self.w.c(g).funs[y as usize]);
        let plain = |f: &Fun| !f.vague && !f.generic && !f.rest;
        if !plain(a) || !plain(b) || a.params.len() == b.params.len() || self.has_macro(h.0, &a.params) || self.has_macro(g, &b.params) {
            return;
        }
        let Some(to) = self.targets(h).into_iter().next().filter(|t| (t.file as usize) < self.w.own) else { return };
        let n = b.params.len();
        let why = format!("{}, and is called with {n} from here", takes(a.required, Some(a.params.len() as u32)));
        out.misfits.push(Misfit { at: (f, rf), to, why, line: None });
    }

    /// What declaration `d` has to agree with.
    fn contract(&mut self, d: Id, out: &mut Links) {
        let me = self.w.decl(d);
        let Some(def) = me.def else { return };
        let gid = Gid { file: d.0, def };
        let c = self.w.c(d.0);
        let Some(fun) = me.fun.filter(|_| me.sort == Sort::Fun) else {
            if me.sort == Sort::Var && me.is_extern || me.sort == Sort::Tag && !me.body {
                let to = self.targets(d);
                if to[..] != [gid] && !to.is_empty() {
                    out.parts.insert(gid, to[0]);
                }
            }
            return;
        };
        let f = &c.funs[fun as usize];
        let class = matches!(c.scopes[me.scope as usize].around, Around::Rec(_));
        if !me.body && !f.pure {
            let to = self.targets(d);
            if to[..] != [gid] && !to.is_empty() {
                out.parts.insert(gid, to[0]);
            } else if !me.is_static && !class && !f.deleted && me.of.is_none() && !self.is_made(d) {
                out.orphans.push(gid);
            }
        }
        if me.body && self.cpp && me.of.is_some() && !f.vague && !self.near.doubt && !self.has_macro(d.0, &f.params) {
            self.outside(d, def, f, out);
        }
        // `int foo(int)` in a header and `int foo(int, int)` in the source.
        if me.body && !self.cpp && !class && me.of.is_none() && !f.vague && !me.cond && !self.has_macro(d.0, &f.params) {
            for h in self.look(0, me.name).iter() {
                let other = self.w.decl(*h);
                let Some(g) = other.fun.filter(|_| {
                    other.sort == Sort::Fun
                        && *h != d
                        && !(me.is_static && !other.is_static && h.0 != d.0)
                        && !self.near.doubt
                        && !other.body
                        && !other.cond
                        && self.near.has(h.0)
                }) else {
                    continue;
                };
                let g = &self.w.c(h.0).funs[g as usize];
                if !g.vague && (g.params.len(), g.rest) != (f.params.len(), f.rest) && !self.has_macro(h.0, &g.params) {
                    let word = c.words.get(&me.name).map_or("", |w| w);
                    let name = if word.is_empty() { &*self.w.files[d.0 as usize].facts.defs[def as usize].name } else { word };
                    let what = format!(
                        "`{name}` {} here, and {} where it is declared ({})",
                        takes(f.required, Some(f.params.len() as u32)),
                        takes(g.required, Some(g.params.len() as u32)),
                        self.w.files[h.0 as usize].path
                    );
                    out.odd.push((d.0, me.line, what));
                    break;
                }
            }
        }
        if self.cpp && class {
            self.stands_for(d, f, gid, out);
        }
    }

    /// Is what declaration `d` promises there, as far as can be told?
    fn is_made(&mut self, d: Id) -> bool {
        let me = self.w.decl(d);
        let Some(all) = self.w.made.get(&me.name) else { return false };
        let fun = |h: Id| self.w.decl(h).fun.map(|f| &self.w.c(h.0).funs[f as usize]);
        let Some(f) = fun(d).filter(|f| self.cpp && !f.vague && !f.generic && !me.cond) else { return true };
        let space = self.w.space_of(self.w.c(d.0), me.scope);
        // In C++ one that takes something else is another function.
        self.has_macro(d.0, &f.params)
            || all.iter().any(|h| {
                let same = self.w.space_of(self.w.c(h.0), self.w.decl(*h).scope) == space;
                !same || fun(*h).is_none_or(|g| g.vague || g.generic || g.params.len() == f.params.len() || self.has_macro(h.0, &g.params))
            })
    }

    /// `void Foo::bar(int) { .. }`: does the class have one that takes as much?
    fn outside(&mut self, d: Id, def: DefIx, f: &Fun, out: &mut Links) {
        let me = self.w.decl(d);
        let of = me.of.unwrap_or(0);
        let V::Rec(r, _) = self.ty(d.0, of) else {
            // `void ns::foo(int) { .. }`: what the namespace says of it.
            let Some(space) = self.space(d.0, of).filter(|k| !self.is_std(*k)) else { return };
            let all: Vec<Id> = self.look(space, me.name).iter().filter(|h| **h != d).copied().collect();
            let w = self.w;
            let fun = |h: &Id| w.decl(*h).fun.map(|g| &w.c(h.0).funs[g as usize]);
            let Some((at, g)) = all.iter().filter(|h| self.near.has(h.0) && !w.decl(**h).body).find_map(|h| Some((h.0, fun(h)?))) else {
                return;
            };
            let mut other = |h: &Id| {
                fun(h).is_some_and(|g| {
                    !(g.vague || g.generic || g.rest) && g.params.len() != f.params.len() && !self.has_macro(h.0, &g.params)
                })
            };
            if !f.rest && !f.generic && all.iter().all(&mut other) {
                out.odd.push((d.0, me.line, self.takes_other(d, def, f, g, at)));
            }
            return;
        };
        let (x, c) = (self.w.rec(r), self.w.c(r.0));
        if !x.body || x.open || !self.is_bare(r.0, x, me.name) {
            return;
        }
        let mut other = None;
        for i in &x.fields {
            let y = &c.decls[*i as usize];
            let Some(g) = y.fun.filter(|_| y.name == me.name).map(|g| &c.funs[g as usize]) else { continue };
            if g.vague || g.rest || f.rest || y.cond && !me.cond || g.params.len() == f.params.len() || self.has_macro(r.0, &g.params) {
                return;
            }
            other = Some(g);
        }
        let Some(g) = other else { return };
        out.odd.push((d.0, me.line, self.takes_other(d, def, f, g, r.0)));
    }

    fn takes_other(&self, d: Id, def: DefIx, f: &Fun, g: &Fun, at: u32) -> String {
        format!(
            "`{}` {} here, and {} where it is declared ({})",
            self.w.files[d.0 as usize].facts.defs[def as usize].name,
            takes(f.params.len() as u32, Some(f.params.len() as u32)),
            takes(g.params.len() as u32, Some(g.params.len() as u32)),
            self.w.files[at as usize].path
        )
    }

    /// C++: which function of a base this one stands for.
    fn stands_for(&mut self, d: Id, f: &Fun, gid: Gid, out: &mut Links) {
        let c = self.w.c(d.0);
        let Around::Rec(r) = c.scopes[self.w.decl(d).scope as usize].around else { return };
        let x = &c.recs[r as usize];
        let (mut hits, mut known) = (vec![], !x.open && self.is_bare(d.0, x, self.w.decl(d).name));
        for b in &x.bases {
            let v = self.ty(d.0, *b);
            known &= self.is_known(&v);
            hits.extend(self.member(&v, self.w.decl(d).name).hits);
        }
        // One further up counts too, even where a class between them hides it.
        let (mut todo, mut n) = (vec![(d.0, r)], 0);
        while let Some(r) = todo.pop().filter(|_| n < 50) {
            n += 1;
            for b in self.w.rec(r).bases.clone() {
                if let V::Rec(b, _) = self.ty(r.0, b) {
                    let c = self.w.c(b.0);
                    let more = self.w.rec(b).fields.iter().filter(|i| c.decls[**i as usize].name == self.w.decl(d).name).map(|i| (b.0, *i));
                    let more: Vec<Id> = more.filter(|h| !hits.contains(h)).collect();
                    hits.extend(more);
                    todo.push(b);
                }
            }
        }
        let takes = |h: &Id| self.w.decl(*h).fun.map(|g| self.w.c(h.0).funs[g as usize].params.len());
        let same: Vec<Id> = hits.into_iter().filter(|h| takes(h) == Some(f.params.len())).collect();
        for h in &same {
            for to in self.targets(*h) {
                if (to.file as usize) < self.w.own {
                    let from = self.targets(d);
                    out.overrides.extend(from.into_iter().map(|m| (m, to)));
                }
            }
        }
        let word = &self.w.files[d.0 as usize].facts.defs[gid.def as usize].name;
        if same.is_empty() && known && f.instead > 0 && x.body && !word.contains('~') && !word.ends_with("what") {
            out.strays.push((gid, f.instead));
        }
    }
}

impl World<'_> {
    /// C++: the names of all functions there are.
    fn called(&self) -> &FxHashMap<Name, Vec<Id>> {
        self.called.get_or_init(|| {
            let mut out: FxHashMap<Name, Vec<Id>> = FxHashMap::default();
            for (i, c) in self.files.iter().enumerate().filter_map(|(i, f)| Some((i as u32, c(f)?))) {
                for (n, d) in c.decls.iter().enumerate().filter(|(_, d)| matches!(d.sort, Sort::Fun | Sort::Macro)) {
                    out.entry(d.name).or_default().push((i, n as Ix));
                }
            }
            out
        })
    }

    /// How many names of the project start like this: `uv_`, or the first three letters of a loud one.
    fn starts(&self, with: &str) -> u32 {
        let all = self.starts.get_or_init(|| {
            let mut out: FxHashMap<String, u32> = FxHashMap::default();
            let mut seen: FxHashSet<Name> = FxHashSet::default();
            for c in self.files.iter().filter_map(c) {
                for n in c.top.iter().map(|d| c.decls[*d as usize].name).filter(|n| seen.insert(*n)) {
                    let Some(w) = c.words.get(&n) else { continue };
                    let Some(k) = w.find('_').filter(|k| *k > 1 && w.is_ascii()) else { continue };
                    *out.entry(w[..=k].into()).or_default() += 1;
                    if k > 3 || w[..k.min(3)].len() < k + 1 {
                        *out.entry(w[..k.min(3)].into()).or_default() += 1;
                    }
                }
            }
            out
        });
        all.get(with).copied().unwrap_or(0)
    }

    /// The names of all that is not in a function.
    fn said(&self) -> &FxHashSet<Name> {
        self.said.get_or_init(|| {
            let all = self.files.iter().filter_map(c);
            all.flat_map(|c| {
                c.decls.iter().filter(|d| !matches!(d.sort, Sort::Var | Sort::TParam)).chain(c.top.iter().map(|d| &c.decls[*d as usize]))
            })
            .map(|d| d.name)
            .chain(self.files.iter().filter_map(c).flat_map(|c| c.spaces.iter().copied()))
            .chain(self.hazy.iter().flat_map(|h| h.1.iter().copied()))
            .collect()
        })
    }

    fn outer(&self, r: Id) -> Option<Id> {
        let c = self.c(r.0);
        match c.scopes[c.scopes[self.rec(r).scope as usize].up? as usize].around {
            Around::Rec(o) => Some((r.0, o)),
            _ => None,
        }
    }

    /// The namespace a class is in, and the name of the class around it.
    fn place(&self, r: Id) -> (u64, Option<Name>) {
        (self.space_of(self.c(r.0), self.rec(r).scope), self.outer(r).map(|o| self.rec(o).name))
    }

    /// The first two classes of each name and place.
    fn twins(&self) -> &Twins {
        self.twins.get_or_init(|| {
            let mut out = Twins::default();
            for (n, all) in &self.tags {
                for t in all {
                    let Some(r) = self.decl(*t).rec.map(|i| (t.0, i)) else { continue };
                    let of = out.entry((*n, self.place(r))).or_default();
                    if of.len() < 2 && !of.contains(&r) {
                        of.push(r);
                    }
                }
            }
            out
        })
    }

    /// The macros that others use, by the name of the other. A word that is loud and nowhere is one, too.
    fn macros_in(&self) -> &FxHashMap<Name, Vec<Name>> {
        self.macros_in.get_or_init(|| {
            let mut out: FxHashMap<Name, Vec<Name>> = FxHashMap::default();
            for (n, by) in self.in_macros() {
                let all = self.names.get(&(0, *n));
                let loud = || self.files.iter().filter_map(c).find_map(|c| c.words.get(n)).is_some_and(|w| w.to_uppercase() == **w);
                if all.map_or_else(loud, |all| all.iter().any(|d| self.decl(*d).mac.is_some())) {
                    by.iter().for_each(|m| out.entry(*m).or_default().push(*n));
                }
            }
            out
        })
    }

    /// The names that macros use, and which do.
    fn in_macros(&self) -> &FxHashMap<Name, FxHashSet<Name>> {
        self.in_macros.get_or_init(|| {
            let mut out: FxHashMap<Name, FxHashSet<Name>> = FxHashMap::default();
            for (f, c) in self.files.iter().filter_map(|f| Some((f, c(f)?))) {
                let macros: FxHashMap<DefIx, Name> =
                    c.decls.iter().filter(|d| d.mac.is_some()).filter_map(|d| Some((d.def?, d.name))).collect();
                for r in &f.facts.refs {
                    if let (Some(m), Target::Nom(_, n)) = (r.from.and_then(|d| macros.get(&d)), &r.target) {
                        out.entry(*n).or_default().insert(*m);
                    }
                }
            }
            out
        })
    }

    /// The keys of every namespace, and the files that have something in it.
    fn spaces(&self) -> &FxHashMap<u64, Vec<u32>> {
        self.spaces.get_or_init(|| {
            let mut out: FxHashMap<u64, Vec<u32>> = FxHashMap::default();
            for (i, c) in self.files.iter().enumerate().filter_map(|(i, f)| Some((i as u32, c(f)?))) {
                for s in &c.scopes {
                    if let Around::Space(k) = s.around {
                        let all = out.entry(self.at(k)).or_default();
                        if all.last() != Some(&i) {
                            all.push(i);
                        }
                    }
                }
            }
            out
        })
    }
}

#[derive(Debug)]
enum Claim {
    Sure,
    /// If the file got along without a name from who knows where until now.
    Apart,
    Likely,
    None,
}

fn takes(min: u32, max: Option<u32>) -> String {
    match max {
        Some(m) if m == min => format!("takes {m}"),
        Some(m) => format!("takes {min} to {m}"),
        None => format!("takes at least {min}"),
    }
}

/// `unique_ptr<T>` and others that lead to a `T`.
fn is_holder(n: Name) -> bool {
    ["unique_ptr", "shared_ptr", "weak_ptr", "optional", "auto_ptr"].iter().any(|w| name(w) == n)
}

/// Classes of `std` that many others are based on, and that have next to nothing in them.
fn is_small(n: Name) -> bool {
    [
        "exception",
        "runtime_error",
        "logic_error",
        "invalid_argument",
        "out_of_range",
        "domain_error",
        "length_error",
        "range_error",
        "bad_alloc",
        "enable_shared_from_this",
    ]
    .iter()
    .any(|w| name(w) == n)
}

fn is_map(n: Name) -> bool {
    ["map", "unordered_map", "multimap", "unordered_multimap"].iter().any(|w| name(w) == n)
}
