//! What the names in C and C++ mean, as seen from each file through what it includes.
//! A header is also seen through the files that include it, as it may count on them for
//! what it does not include itself.

use super::*;
use crate::link::{Dest, Edge, File, Gid, Links, Misfit};
use std::rc::Rc;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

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
    /// Every header in it is known.
    whole: bool,
    /// Those of single branches of an `#if` too.
    full: bool,
    /// One of them is only the likeliest of several.
    doubt: bool,
}

impl View {
    fn has(&self, f: u32) -> bool {
        self.files[f as usize / 64] >> (f % 64) & 1 == 1
    }

    fn is_firm(&self, f: u32) -> bool {
        self.firm[f as usize / 64] >> (f % 64) & 1 == 1
    }
}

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
    /// Which files include each.
    by: Vec<Vec<u32>>,
    build: Option<&'g FxHashSet<Name>>,
    spaces: std::sync::OnceLock<FxHashSet<u64>>,
}

const STD: Name = name("std");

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
            by: vec![vec![]; files.len()],
            build: files.iter().find_map(|f| c(f)?.build.as_ref()),
            spaces: std::sync::OnceLock::new(),
        };
        for (i, f) in files.iter().enumerate() {
            let Some(c) = c(f) else { continue };
            let i = i as u32;
            for d in f.dests.values() {
                if let Dest::File(t) = d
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
                w.names.entry((space_of(c, x.scope), x.name)).or_default().push((i, d));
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
                    w.usings.entry(space_of(c, s as u32)).or_default().extend(x.usings.iter().map(|t| (i, *t)));
                }
            }
        }
        w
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

    /// Everything `from` include, directly or not.
    fn view(&self, from: &[u32]) -> View {
        let none = vec![0; self.files.len().div_ceil(64)];
        let mut v = View { files: none.clone(), firm: none, whole: true, full: true, ..View::default() };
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
            for i in &self.c(f).includes {
                let spec: Str = format!("{}{}", if i.quoted { '"' } else { '<' }, i.path).into();
                match file.dests.get(&spec) {
                    Some(Dest::File(t)) => {
                        v.doubt |= file.nowhere.contains(&spec);
                        if i.cond { later.push(*t) } else { todo.push(*t) }
                    }
                    _ if i.path.is_empty() => {
                        v.whole &= i.soft;
                        v.full = false;
                    }
                    _ => match super::libc::header(&i.path) {
                        Some(h) => _ = v.heads.insert(h),
                        None if super::libc::is_cpp(&i.path) => v.cpp = true,
                        None => {
                            v.whole &= i.soft;
                            v.full = false;
                        }
                    },
                }
            }
        }
        v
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
    for (i, r) in facts.refs.iter().enumerate().filter(|(_, r)| r.line == line) {
        let Target::Nom(_, n) = r.target else { continue };
        let p = c.refs[i];
        ev.steps = 0;
        let found = ev.meaning(p.r);
        let word = c.words.get(&n).map_or("", |s| s);
        let _ = writeln!(out, "{word} {:?} {:?} soft={} unknown={} absent={}", r.kind, p.r, p.soft, found.unknown, found.absent);
        for h in &found.hits {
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
    near: View,
    /// Of a header: what is there where it is included.
    wide: Option<View>,
    exs: FxHashMap<Id, V>,
    tys: FxHashMap<Id, V>,
    looks: FxHashMap<(u64, Name), Rc<[Id]>>,
    depth: u32,
    steps: u32,
}

impl<'w, 'g> Eval<'w, 'g> {
    fn new(w: &'w World<'g>, f: u32) -> Self {
        let near = w.view(&[f]);
        let above = w.above(f);
        let wide = (!above.is_empty()).then(|| w.view(&above));
        Eval {
            w,
            f,
            cpp: w.c(f).cpp,
            near,
            wide,
            exs: FxHashMap::default(),
            tys: FxHashMap::default(),
            looks: FxHashMap::default(),
            depth: 0,
            steps: 0,
        }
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
            let found = self.meaning(place.r);
            out.limited += (self.steps >= MAX_STEPS) as u32;
            let mut any = false;
            let mut to: Vec<Gid> = found.hits.iter().flat_map(|h| self.targets(*h)).filter(|g| g.file < own).collect();
            to.sort_unstable();
            to.dedup();
            for g in to {
                // A definition is no use of itself.
                if !(matches!(place.r, R::Out(_)) && r.from == Some(g.def) && g.file == f) {
                    out.edges.push(Edge { file: f, rf: i, to: g });
                }
                any = true;
            }
            if let R::Call(call) = place.r {
                self.misfit(i, call, &found, out);
            }
            if any || !found.hits.is_empty() {
                continue;
            }
            let word = me.words.get(&n).map_or("", |w| w);
            if (found.absent || found.unknown) && matches!(place.r, R::Ex(_) | R::Call(_) | R::Key(..)) && self.look(0, n).iter().any(|h| self.w.decl(*h).mac.is_some()) {
                // `#define Freq fc.freq`
                let to: Vec<Gid> = self.look(0, n).iter().filter_map(|h| self.w.gid(*h)).filter(|g| g.file < own).collect();
                out.edges.extend(to.into_iter().map(|to| Edge { file: f, rf: i, to }));
            } else if found.absent && !place.soft && !found.weak && self.steps < MAX_STEPS && !super::libc::may_have(word) && !self.is_doubtful() {
                out.absent.push((f, i));
            } else if found.absent {
                out.inherited.push((f, i));
            } else if found.unknown {
                out.possible.push((f, i));
            } else if !matches!(place.r, R::Cond(_)) && !self.is_member(place.r) {
                match self.claim(n, word, &place, r) {
                    Claim::Sure => out.undeclared.push((f, i)),
                    Claim::Likely => out.inherited.push((f, i)),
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
            self.contract((f, d), out);
        }
    }

    fn meaning(&mut self, r: R) -> Found {
        let f = self.f;
        let me = self.w.c(f);
        match r {
            R::Ex(e) => self.named(f, e),
            R::Call(c) => self.named(f, me.calls[c as usize].callee),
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

    fn is_member(&self, r: R) -> bool {
        let c = self.w.c(self.f);
        let e = match r {
            R::Ex(e) => e,
            R::Call(x) => c.calls[x as usize].callee,
            R::Key(..) => return true,
            _ => return false,
        };
        matches!(c.exs[e as usize], E::Member(..) | E::Arrow(..))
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
            _ => Found::default(),
        }
    }

    /// In C the name of a struct says nothing without `struct` before it.
    fn values(&self, mut hits: Vec<Id>) -> Vec<Id> {
        if !self.cpp {
            hits.retain(|h| self.w.decl(*h).sort != Sort::Tag);
        }
        hits
    }

    /// Is a class around scope `s` not known in full?
    fn is_vague(&mut self, f: u32, s: Ix) -> bool {
        let mut at = Some(s);
        while let Some(i) = at {
            let x = &self.w.c(f).scopes[i as usize];
            let v = match x.around {
                Around::Rec(r) => Some(V::Rec((f, r), [].into())),
                Around::Out(t) => Some(self.ty(f, t)),
                _ => None,
            };
            if v.is_some_and(|v| !self.is_known(&v)) {
                return true;
            }
            at = x.up;
        }
        false
    }

    /// Is all of this type before us, and all it is based on?
    fn is_known(&mut self, v: &V) -> bool {
        match v {
            V::Rec(r, _) => {
                let x = self.w.rec(*r);
                if x.open || !x.body || self.depth > MAX_DEPTH {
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
            hits = all.iter().filter(|d| w.has(d.0) && !(self.w.decl(**d).is_static && is_source(&self.w.files[d.0 as usize].path))).copied().collect();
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
        if top.iter().any(|h| self.w.decl(*h).sort == Sort::Macro) {
            return top.to_vec();
        }
        let mut at = Some(s);
        while let Some(i) = at {
            let x = &self.w.c(f).scopes[i as usize];
            let hits = match x.around {
                Around::Rec(r) => {
                    let v = V::Rec((f, r), [].into());
                    let own = &self.w.rec((f, r)).name;
                    if *own == n && n != 0 { self.w.rec((f, r)).decl.map(|d| (f, d)).into_iter().collect() } else { self.member(&v, n).hits }
                }
                Around::Out(t) => match self.space(f, t) {
                    Some(k) => self.look_through(k, n, &mut vec![]),
                    None => {
                        let v = self.ty(f, t);
                        self.member(&v, n).hits
                    }
                },
                Around::Space(k) => self.look_through(k, n, &mut vec![]),
                Around::File => self.look_through(0, n, &mut vec![]),
            };
            if !hits.is_empty() {
                return hits;
            }
            // `using namespace` inside a function.
            if !x.usings.is_empty() && !matches!(x.around, Around::File | Around::Space(_)) {
                let all: Vec<Id> = x.usings.iter().filter_map(|t| self.space(f, *t)).collect::<Vec<_>>().into_iter().flat_map(|k| self.look_through(k, n, &mut vec![])).collect();
                if !all.is_empty() {
                    return all;
                }
            }
            at = x.up;
        }
        vec![]
    }

    /// The key of the namespace that type `t` names, if it is one of the project's.
    fn space(&mut self, f: u32, t: Ix) -> Option<u64> {
        let T::Path { segs, scope, global, .. } = &self.w.c(f).tys[t as usize] else { return None };
        self.space_at(f, segs, *scope, *global)
    }

    fn is_space(&self, k: u64) -> bool {
        self.w.spaces().contains(&k)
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
                outer.push(k);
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
                    let k = s.iter().fold(0, |k, n| step(k, *n));
                    if self.is_space(k) {
                        ups.push(k);
                    }
                }
            }
        }
        for up in ups {
            let first = step(up, segs[0]);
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
                k = step(k, *s);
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
        let found = self.part_of(f, &segs[..n], *scope, *tag, *global);
        self.depth -= 1;
        found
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
            let hits = self.look_through(k, *last, &mut vec![]);
            // A space of ours that has no such thing, unless there is one inside it.
            let absent = hits.is_empty() && !self.is_space(step(k, *last)) && self.near.whole;
            return Found { unknown: hits.is_empty() && !absent, hits, absent, weak: false };
        }
        let on = self.part_of(f, up, scope, false, global);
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
                    return match self.cpp && is_usual(n) {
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
                    match x.fields.get(n) {
                        Some(d) if steady && !x.open && x.bases.is_empty() && !x.enumeration => self.ty(r.0, self.w.c(r.0).decls[*d as usize].ty),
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
                        // Only named here: it may be written out where this file does not look.
                        continue;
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
                            v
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
                V::Out
            }
            1 => all.pop().expect("one"),
            _ => V::Any(all.into()),
        }
    }

    fn pointee(&mut self, v: &V) -> V {
        match v {
            V::Ptr(x) => (**x).clone(),
            V::Std(n, a) if is_holder(*n) && !a.is_empty() => a[0].clone(),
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
            V::Rec(r, _) => {
                let x = self.w.rec(*r);
                let me = self.w.c(r.0);
                let mut out = Found::default();
                let mut unknown = x.open || !x.body;
                for d in &x.fields {
                    let y = &me.decls[*d as usize];
                    if y.name == n {
                        out.hits.push((r.0, *d));
                    } else if y.name == 0 {
                        let v = self.ty(r.0, y.ty);
                        let inner = self.member(&v, n);
                        unknown |= inner.unknown;
                        out.hits.extend(inner.hits);
                    }
                }
                if out.hits.is_empty() {
                    for b in &x.bases {
                        let v = self.ty(r.0, *b);
                        let up = self.member(&v, n);
                        unknown |= !up.absent && up.hits.is_empty();
                        out.weak |= up.weak;
                        out.hits.extend(up.hits);
                    }
                }
                out.unknown = out.hits.is_empty() && unknown;
                out.absent = out.hits.is_empty() && !unknown;
                let firm = self.near.is_firm(r.0) || self.wide.as_ref().is_some_and(|w| w.is_firm(r.0));
                out.weak |= !firm || x.decl.is_some_and(|d| me.decls[d as usize].cond) || me.words.get(&x.name).is_some_and(|w| super::libc::may_have(w));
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
                            true => return if let E::Path(t) = me.exs[callee as usize] { self.made_by_std(f, t) } else { V::Unknown },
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
                    V::Std(_, a) if !a.is_empty() => a[a.len() - 1].clone(),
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
                    V::Std(n, a) if a.len() == 2 && is_map(*n) => V::Std(name("pair"), a.clone()),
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
                        Some(d) if !x.open && x.bases.is_empty() => self.ty(r.0, self.w.c(r.0).decls[*d as usize].ty),
                        _ => V::Unknown,
                    }
                }
                _ => V::Unknown,
            },
        }
    }

    /// `std::make_unique<Foo>()`
    fn made_by_std(&mut self, f: u32, t: Ix) -> V {
        let T::Path { segs, args, .. } = &self.w.c(f).tys[t as usize] else { return V::Unknown };
        let last = segs[segs.len() - 1];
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
                Around::Out(t) if self.space(f, t).is_none() => return Some(self.ty(f, t)),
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
                let same = |x: &Decl| match (x.fun, d.fun) {
                    (Some(a), Some(b)) => (a, b),
                    _ => (0, 0),
                };
                let around = &c.scopes[d.scope as usize].around;
                if d.of.is_none() && !matches!(around, Around::Rec(_)) {
                    let space = space_of(c, d.scope);
                    // In this file, or anywhere else.
                    let here = self.look(space, d.name);
                    out.extend(here.iter().filter(|x| self.w.decl(**x).body && self.w.decl(**x).sort == Sort::Fun));
                    if out.is_empty() && !d.is_static {
                        let all = self.w.made.get(&d.name).into_iter().flatten().filter(|x| {
                            let y = self.w.decl(**x);
                            y.sort == Sort::Fun && space_of(self.w.c(x.0), y.scope) == space
                        });
                        out = self.nearest(all.copied().collect(), h);
                    }
                    if self.cpp && out.len() > 1 {
                        self.like(&mut out, h);
                    }
                } else if let Around::Rec(r) = around {
                    let class = c.recs[*r as usize].name;
                    let all = self.w.outs.get(&d.name).into_iter().flatten().filter(|x| {
                        let y = self.w.decl(**x);
                        let T::Path { segs, .. } = &self.w.c(x.0).tys[y.of.unwrap_or(0) as usize] else { return false };
                        y.body && segs.last() == Some(&class)
                    });
                    out = self.nearest(all.copied().collect(), h);
                    if out.len() > 1 {
                        self.like(&mut out, h);
                    }
                }
                let _ = same;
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
        if super::libc::may_have(word) {
            // It is there if its header is, and that can be told.
            let Some(from) = super::libc::sources(n) else { return Claim::None };
            if self.near.list.len() < 2 && self.near.heads.is_empty() {
                return Claim::None;
            }
            let there = |v: &View| v.cpp || !v.whole || from.iter().any(|h| v.heads.contains(h));
            let seen = there(&self.near) || self.wide.as_ref().is_some_and(there);
            return if seen || self.cpp || at.soft || self.is_given(at) { Claim::None } else { Claim::Sure };
        }
        if self.w.build.is_some_and(|b| b.contains(&n)) && word.to_uppercase() == word {
            return Claim::None;
        }
        // A header that nobody includes, or not in a way that can be seen. A source with nothing to go by.
        let apart = self.wide.is_none() && (!is_source(&self.w.files[self.f as usize].path) || me.includes.is_empty());
        // In a branch of an `#if`, only what is nowhere at all.
        let full = |v: &View| v.full;
        let soft = at.soft && !(at.cond && !self.w.names.contains_key(&(0, n)) && full(&self.near) && self.wide.as_ref().is_none_or(full));
        if apart || self.is_doubtful() || soft || me.strange || !self.is_whole() || self.is_given(at) {
            return Claim::Likely;
        }
        let files: Vec<u32> = self.near.list.iter().chain(self.wide.iter().flat_map(|w| &w.list)).copied().collect();
        for f in files {
            let c = self.w.c(f);
            let made = c.makers.iter().any(|(_, words)| words.iter().any(|w| w.len() > 1 && word.contains(&**w)))
                || c.macros.iter().any(|m| {
                    m.makes.contains(&n)
                        || m.glues.iter().any(|(a, b)| (!a.is_empty() || !b.is_empty()) && word.len() > a.len() + b.len() && word.starts_with(&**a) && word.ends_with(&**b))
                });
            // `#define foo our_foo` before `int foo(void);`
            let renamed = c.macros.iter().any(|m| {
                m.params.is_none() && matches!(c.exs.get(m.value as usize), Some(E::Name(v, _)) if *v == n) && self.look(0, m.name).iter().any(|h| self.w.decl(*h).mac.is_none())
            });
            if made || renamed {
                return Claim::Likely;
            }
        }
        // `FOR_EACH(x, list)` may declare `x`.
        for (from, w, call) in &me.handed {
            if *w == n && *from == r.from && !self.is_plain(*call, None) {
                return Claim::Likely;
            }
        }
        if self.cpp && self.near.cpp && matches!(at.r, R::Ty(..)) && is_usual(n) {
            return Claim::None;
        }
        if self.cpp {
            // Found by what it is given, or in a space of others.
            let R::Call(_) = at.r else { return self.in_reach() };
            return Claim::Likely;
        }
        Claim::Sure
    }

    /// C++: is every `using namespace` seen from here one that is known?
    fn in_reach(&mut self) -> Claim {
        let all: Vec<Id> = self.w.usings.values().flatten().filter(|u| self.near.has(u.0)).copied().collect();
        match all.into_iter().all(|(f, t)| self.space(f, t).is_some()) {
            true => Claim::Sure,
            false => Claim::Likely,
        }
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
        let f = match d.sort {
            Sort::Macro => {
                let m = &c.macros[d.mac.unwrap_or(0) as usize];
                let Some(p) = m.params else { return Ok(()) };
                let ok = n == p || m.rest && n + 1 >= p || p == 1 && n == 0;
                return if ok { Ok(()) } else { Err(takes(p, if m.rest { None } else { Some(p) })) };
            }
            Sort::Fun => &c.funs[d.fun.unwrap_or(0) as usize],
            Sort::Var | Sort::Field => {
                let v = self.ty(h.0, d.ty);
                match &v {
                    V::Fn(g, x) => &self.w.c(*g).funs[*x as usize],
                    V::Ptr(x) => match &**x {
                        V::Fn(g, x) => &self.w.c(*g).funs[*x as usize],
                        _ => return Ok(()),
                    },
                    _ => return Ok(()),
                }
            }
            _ => return Ok(()),
        };
        // The system may have another by that name.
        if d.cond && self.w.gid(h).is_some_and(|g| super::libc::may_have(&self.w.files[g.file as usize].facts.defs[g.def as usize].name)) {
            return Ok(());
        }
        if f.vague || f.generic || n >= f.required && (f.rest || n as usize <= f.params.len()) {
            return Ok(());
        }
        // `int f(ARGS)`: what a macro stands for there, nobody has looked at.
        if self.has_macro(h.0, &f.params) {
            return Ok(());
        }
        Err(takes(f.required, if f.rest { None } else { Some(f.params.len() as u32) }))
    }

    fn has_macro(&mut self, f: u32, params: &[Ix]) -> bool {
        params.iter().any(|p| {
            let T::Path { segs, .. } = &self.w.c(f).tys[*p as usize] else { return *p == 0 };
            let hits = self.look(0, segs[0]);
            hits.iter().any(|h| self.w.decl(*h).sort == Sort::Macro) || hits.is_empty() && !self.cpp && self.w.c(f).words.get(&segs[0]).is_some_and(|w| w.to_uppercase() == **w)
        })
    }

    fn misfit(&mut self, i: u32, call: Ix, found: &Found, out: &mut Links) {
        let f = self.f;
        let c = &self.w.c(f).calls[call as usize];
        if found.hits.is_empty() || found.unknown {
            return;
        }
        if let Some(n) = c.argc.filter(|_| !self.is_several(&c.args)) {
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
            && let Some(fun) = self.w.decl(h).fun
            && self.w.decl(h).sort == Sort::Fun
        {
            let params = &self.w.c(h.0).funs[fun as usize].params;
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
                        self.handed_over(a, (h.0, *p), rf as u32, out);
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
            } else if !me.is_static && !class && !f.deleted && self.w.made.get(&me.name).is_none() {
                out.orphans.push(gid);
            }
        }
        // `int foo(int)` in a header and `int foo(int, int)` in the source.
        if me.body && !self.cpp && !class && me.of.is_none() && !f.vague && !me.cond && !self.has_macro(d.0, &f.params) {
            for h in self.look(0, me.name).iter() {
                let other = self.w.decl(*h);
                let Some(g) = other.fun.filter(|_| other.sort == Sort::Fun && *h != d && !other.body && !other.cond && self.near.has(h.0)) else { continue };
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

    /// C++: which function of a base this one stands for.
    fn stands_for(&mut self, d: Id, f: &Fun, gid: Gid, out: &mut Links) {
        let c = self.w.c(d.0);
        let Around::Rec(r) = c.scopes[self.w.decl(d).scope as usize].around else { return };
        let x = &c.recs[r as usize];
        let (mut hits, mut known) = (vec![], !x.open);
        for b in &x.bases {
            let v = self.ty(d.0, *b);
            known &= self.is_known(&v);
            hits.extend(self.member(&v, self.w.decl(d).name).hits);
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
        if same.is_empty() && known && f.instead > 0 && x.params_known() {
            out.strays.push((gid, f.instead));
        }
    }
}

impl Rec {
    fn params_known(&self) -> bool {
        self.body && !self.open
    }
}

impl World<'_> {
    /// The keys of every namespace.
    fn spaces(&self) -> &FxHashSet<u64> {
        self.spaces.get_or_init(|| {
            let all = self.files.iter().filter_map(c).flat_map(|c| &c.scopes);
            all.filter_map(|s| if let Around::Space(k) = s.around { Some(k) } else { None }).collect()
        })
    }
}

enum Claim {
    Sure,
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

fn is_map(n: Name) -> bool {
    ["map", "unordered_map", "multimap", "unordered_multimap"].iter().any(|w| name(w) == n)
}

/// Types of the C++ library that are often named without `std::`.
fn is_usual(n: Name) -> bool {
    const ALL: [&str; 22] = [
        "string", "vector", "map", "set", "list", "pair", "unique_ptr", "shared_ptr", "weak_ptr", "function", "string_view", "ostream",
        "istream", "deque", "queue", "stack", "array", "tuple", "optional", "unordered_map", "unordered_set", "stringstream",
    ];
    ALL.iter().any(|w| name(w) == n)
}
