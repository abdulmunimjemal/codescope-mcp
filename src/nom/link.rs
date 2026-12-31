//! What the names in class-based languages mean. Everything is worked out from
//! declared types; where one is not known, nothing is claimed.

use super::class::{key, step};
use super::*;
use crate::link::{Edge, File, Gid, Lack, Links, Misfit};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;

mod more;

/// A type or function: its file and its number there.
type Id = (u32, Ix);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Own {
    T(Id),
    F(Id),
    /// `?`, or nothing said: some type that the parameter of this type allows.
    W(Id),
}

#[derive(Debug, Clone, PartialEq)]
enum V {
    Unknown,
    Prim(P),
    Inst(Id, Rc<[V]>),
    Static(Id),
    /// A type from outside of which only the name is known.
    Out(Name),
    Array(Rc<V>),
    Funs(Rc<[Hit]>),
    Lambda(u32, Ix),
    /// `Foo::new`: a function that gives this.
    Maker(Rc<V>),
    /// A function type and what its parameters stand for.
    Fn(u32, Ix, Env),
    Space(u64),
    Any(Rc<[V]>),
    /// Each of these at once.
    All(Rc<[V]>),
    Param(Own, u32),
    /// `(int a, string b)`, with the names or 0.
    Tuple(Rc<[V]>, Rc<[Name]>),
}

/// What generic parameters stand for.
type Env = Rc<[(Own, Rc<[V]>)]>;

#[derive(Debug, Clone, PartialEq)]
struct Hit {
    file: u32,
    what: What,
    env: Env,
    /// For its own file only.
    private: bool,
}

#[derive(Default)]
struct Found {
    hits: Vec<Hit>,
    /// The type of what it is asked of is not known.
    unknown: bool,
    /// That type is known in full, and is the project's.
    absent: bool,
    /// There may be more by that name, somewhere not known.
    open: bool,
}

#[derive(Default)]
struct SpaceAt {
    types: FxHashMap<Name, Vec<Id>>,
    funs: FxHashMap<Name, Vec<Id>>,
    vars: FxHashMap<Name, Vec<Id>>,
    /// Every type in it that is asked for is here, or is nowhere.
    whole: bool,
}

/// Every space of one language, by the path it goes by.
struct World<'g> {
    files: &'g [File],
    own: usize,
    lang: Lang,
    spaces: FxHashMap<u64, SpaceAt>,
    /// Paths that lead to a space.
    ways: FxHashSet<u64>,
    /// Types by their whole name, where class files speak of them.
    classes: FxHashMap<u64, Id>,
    root: Option<Id>,
    /// Those the language itself knows: of texts, of what can be gone through, and of plain values.
    text: Option<Id>,
    each: Option<Id>,
    boxes: Vec<(P, Id)>,
    /// The types of the library that are asked for all the time.
    homely: FxHashMap<Name, Option<Id>>,
    more: more::More,
}

fn nom(f: &File) -> Option<&Nom> {
    f.facts.nom.as_deref()
}

impl<'g> World<'g> {
    fn new(files: &'g [File], own: usize, lang: Lang) -> Self {
        let mut w = World {
            files,
            own,
            lang,
            spaces: FxHashMap::default(),
            ways: FxHashSet::default(),
            classes: FxHashMap::default(),
            root: None,
            text: None,
            each: None,
            boxes: vec![],
            homely: FxHashMap::default(),
            more: more::More::default(),
        };
        let made = files[own..].iter().any(|f| nom(f).is_some_and(|n| n.made.is_some()));
        for (i, n) in files.iter().enumerate().filter_map(|(i, f)| Some((i as u32, nom(f)?))).filter(|(_, n)| n.lang == lang) {
            if let Some(m) = &n.made {
                // What an assembly speaks of is in one, whatever the project declares by that name.
                if lang.extends() {
                    if let Some(t) = w.classes.insert(m.key, (i, 0)).filter(|t| nom(&files[t.0 as usize]).is_some_and(|n| n.made.is_some()))
                    {
                        w.more.doubles.entry(m.key).or_default().push(t);
                    }
                } else {
                    w.classes.entry(m.key).or_insert((i, 0));
                }
                if m.inside {
                    continue;
                }
            }
            for s in &n.spaces {
                let path = parts(&s.path);
                (1..=path.len()).for_each(|k| _ = w.ways.insert(key(&path[..k])));
                let here = key(&path);
                let at = w.spaces.entry(here).or_default();
                at.whole |= n.made.is_some_and(|m| m.whole);
                for t in &s.types {
                    let name = n.types[*t as usize].name;
                    // The project's own comes before one of the same name elsewhere.
                    if n.made.is_none() || lang.extends() || !at.types.contains_key(&name) {
                        at.types.entry(name).or_default().push((i, *t));
                    }
                    if made && n.made.is_none() {
                        w.classes.entry(step(here, name)).or_insert((i, *t));
                        inside(n, i, *t, step(here, name), &mut w.classes);
                    }
                }
                s.funs.iter().for_each(|t| at.funs.entry(n.funs[*t as usize].name).or_default().push((i, *t)));
                s.vars.iter().for_each(|t| at.vars.entry(n.vars[*t as usize].name).or_default().push((i, *t)));
            }
        }
        if lang.extends() {
            w.more = more::More::new(&w);
            w.more.note_twins(w.spaces.values().flat_map(|s| s.types.values()));
        }
        w.root = lang.root().and_then(|(s, t)| w.spaces.get(&key(&parts(s)))?.types.get(&name(t))?.first().copied());
        if lang.extends() {
            const OFTEN: [&str; 9] =
                ["Nullable`1", "Array`1", "ValueTask`1", "Task`1", "Task", "ValueType", "Enum", "IQueryable`1", "IEnumerable`1"];
            let boxed = (0..lang.numbers().len()).map(|i| P::Num(i as u8)).chain([P::Bool, P::Char]).filter_map(|p| lang.boxed(p));
            w.homely = OFTEN.into_iter().chain(boxed).map(|n| (name(n), w.known(n))).collect();
        }
        w.text = w.known("String");
        w.each = w.known(lang.many());
        let plain = (0..lang.numbers().len()).map(|i| P::Num(i as u8)).chain([P::Bool, P::Char]);
        w.boxes = plain.filter_map(|p| Some((p, w.known(lang.boxed(p)?)?))).collect();
        w
    }

    /// Library class `n` that every file sees.
    fn known(&self, n: &str) -> Option<Id> {
        let n = name(n);
        if let Some(t) = self.homely.get(&n) {
            return *t;
        }
        self.lang.homes().iter().find_map(|p| match self.lang.extends() {
            true => self.of_library(p, n),
            false => self.type_in(0, key(&parts(p)), n),
        })
    }

    /// Library type `n`, whatever the project declares by that name.
    fn of_library(&self, space: &str, n: Name) -> Option<Id> {
        self.spaces.get(&key(&parts(space)))?.types.get(&n)?.iter().find(|t| t.0 as usize >= self.own).copied()
    }

    /// Is all of this type before us, and not only what someone wrote down of it?
    fn is_full(&self, t: Id) -> bool {
        (t.0 as usize) < self.own || self.nom(t.0).made.is_some()
    }

    fn nom(&self, f: u32) -> &'g Nom {
        nom(&self.files[f as usize]).expect("a file of this kind")
    }

    /// Of several declarations of one name, that nearest to `f`: `src/main` and `src/jdk21` may both have it.
    fn nearest(&self, f: u32, all: &[Id]) -> Option<Id> {
        if self.lang.extends() && (all.len() > 1 || all.first().is_some_and(|t| self.more.is_from(t.0))) {
            return self.more.nearest(f, all);
        }
        if all.len() < 2 {
            return all.first().copied();
        }
        let me = &self.files[f as usize].path;
        let shared = |i: &Id| self.files[i.0 as usize].path.bytes().zip(me.bytes()).take_while(|(a, b)| a == b).count();
        all.iter().max_by_key(|i| (shared(i), std::cmp::Reverse(**i))).copied()
    }

    fn type_in(&self, f: u32, space: u64, n: Name) -> Option<Id> {
        self.nearest(f, self.spaces.get(&space)?.types.get(&n)?).map(|t| self.more.whole(t))
    }
}

/// Adds the types inside type `t` by their whole names.
fn inside(n: &Nom, f: u32, t: Ix, at: u64, out: &mut FxHashMap<u64, Id>) {
    for m in &n.types[t as usize].members {
        if let What::Type(i) = m.what {
            out.entry(step(at, m.name)).or_insert((f, i));
            inside(n, f, i, step(at, m.name), out);
        }
    }
}

/// Adds what the files of these languages refer to.
pub fn link(files: &[File], own: usize, out: &mut Links) {
    let mut langs: Vec<Lang> = files.iter().filter_map(|f| Some(nom(f)?.lang)).collect();
    langs.sort_unstable_by_key(|l| *l as u32);
    langs.dedup();
    for lang in langs {
        let w = World::new(files, own, lang);
        let mine: Vec<u32> = (0..own as u32).filter(|f| nom(&files[*f as usize]).is_some_and(|n| n.lang == lang)).collect();
        let parts: Vec<Links> = mine
            .par_iter()
            .map(|f| {
                let mut l = Links::default();
                let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| Eval::new(&w).file(*f, &mut l)));
                if done.is_err() {
                    l.failed.push(*f);
                }
                l
            })
            .collect();
        for p in parts {
            out.edges.extend(p.edges);
            out.possible.extend(p.possible);
            out.absent.extend(p.absent);
            out.undeclared.extend(p.undeclared);
            out.doubts.extend(p.doubts);
            out.given.extend(p.given);
            out.inherited.extend(p.inherited);
            out.misfits.extend(p.misfits);
            out.strays.extend(p.strays);
            out.shut.extend(p.shut);
            out.lacking.extend(p.lacking);
            out.overrides.extend(p.overrides);
            out.outward.extend(p.outward);
            out.failed.extend(p.failed);
            out.limited += p.limited;
        }
    }
}

/// What the engine believes about every reference on a line. For debugging.
pub fn explain(files: &[File], own: usize, f: u32, line: u32) -> String {
    use std::fmt::Write;
    let Some(n) = nom(&files[f as usize]) else { return String::new() };
    let w = World::new(files, own, n.lang);
    let mut ev = Eval::new(&w);
    ev.f = f;
    let mut out = String::new();
    for r in files[f as usize].facts.refs.iter().filter(|r| r.line == line) {
        let Target::Nom(i, _) = r.target else { continue };
        ev.steps = 0;
        let found = ev.meaning(f, n.refs[i as usize]);
        let _ = writeln!(out, "{:?} @{} unknown={} absent={}", r.kind, r.pos, found.unknown, found.absent);
        for h in &found.hits {
            let at = ev.def_of(h).map(|g| (&files[g.file as usize].path, files[g.file as usize].facts.defs[g.def as usize].line));
            let _ = writeln!(out, "   {:?} {at:?}", h.what);
        }
        if let R::Ex(e) | R::Call(e) = n.refs[i as usize] {
            let on = match &n.exs[e as usize] {
                E::Call(c, ..) => *c,
                _ => e,
            };
            if let E::Member(o, _) = n.exs[on as usize] {
                let v = ev.ex(f, o);
                let _ = writeln!(out, "   on {:?} = {}", n.exs[o as usize], ev.show(&v));
            }
        }
    }
    out
}

/// How a value goes where another type is wanted: as it is, once made an object, or
/// as one of any number of them.
const SAME: u8 = 0;
const BOXED: u8 = 1;
const LAST: u8 = 2;

const MAX_DEPTH: u32 = 90;
const MAX_STEPS: u32 = 60_000;

struct Eval<'w, 'g> {
    w: &'w World<'g>,
    memo: FxHashMap<Id, V>,
    vars: FxHashMap<Id, V>,
    supers: FxHashMap<Id, Rc<Kin>>,
    depth: u32,
    steps: u32,
    /// The file at hand.
    f: u32,
    /// Something was held not to fit by what is written down of the library.
    loose: bool,
    /// A fit since this was last cleared was a guess.
    unsure: bool,
    /// What lambdas do is looked at only in arguments before this one: what it is given itself
    /// is still being worked out.
    shy: Option<usize>,
    /// The type parameters of what is called are filled in: one that is left is a type of its own.
    strict: bool,
    /// Only what it is counts, not what it could be made into: `this Foo x`.
    as_it_is: bool,
    /// What is said is only a doubt: nothing that may take the call after all is asked for.
    doubting: bool,
    none: Env,
    views: FxHashMap<Id, Rc<more::View>>,
}

/// What a type is based on, itself first; whether all their members are known; and
/// whether that is all it is based on.
type Kin = (Vec<(Id, Rc<[V]>)>, bool, bool);

/// One way to call something: which function, and what is known of its type parameters.
type Way = (Id, Env);

impl<'w, 'g> Eval<'w, 'g> {
    fn new(w: &'w World<'g>) -> Self {
        Eval {
            w,
            memo: FxHashMap::default(),
            vars: FxHashMap::default(),
            supers: FxHashMap::default(),
            depth: 0,
            steps: 0,
            f: 0,
            loose: false,
            unsure: false,
            shy: None,
            strict: false,
            as_it_is: false,
            doubting: false,
            none: Rc::new([]),
            views: FxHashMap::default(),
        }
    }

    fn show(&self, v: &V) -> String {
        let id = |i: &Id| {
            let n = self.w.nom(i.0);
            let d = n.types[i.1 as usize].def;
            d.map_or("(anonymous)".into(), |d| self.w.files[i.0 as usize].facts.defs[d as usize].name.to_string())
        };
        match v {
            V::Inst(t, a) => format!("{}<{}>", id(t), a.iter().map(|v| self.show(v)).collect::<Vec<_>>().join(", ")),
            V::Static(t) => format!("static {}", id(t)),
            V::Array(v) => format!("{}[]", self.show(v)),
            V::Any(v) => v.iter().map(|v| self.show(v)).collect::<Vec<_>>().join(" | "),
            _ => format!("{v:?}").chars().take(200).collect(),
        }
    }

    fn typ(&self, t: Id) -> &'g Type {
        &self.w.nom(t.0).types[t.1 as usize]
    }

    fn fun(&self, f: Id) -> &'g Fun {
        &self.w.nom(f.0).funs[f.1 as usize]
    }

    fn def_of(&self, h: &Hit) -> Option<Gid> {
        let n = self.w.nom(h.file);
        let def = match h.what {
            What::Fun(i) => n.funs[i as usize].def,
            What::Var(i) => n.vars[i as usize].def,
            What::Type(i) => n.types[i as usize].def,
        };
        Some(Gid { file: h.file, def: def? })
    }

    // ── Entry points ──────────────────────────────────────────────────────

    fn file(&mut self, f: u32, out: &mut Links) {
        self.f = f;
        let n = self.w.nom(f);
        let own = self.w.own as u32;
        for (i, r) in self.w.files[f as usize].facts.refs.iter().enumerate() {
            let Target::Nom(at, _) = r.target else { continue };
            let i = i as u32;
            self.steps = 0;
            let what = n.refs[at as usize];
            let found = self.meaning(f, what);
            out.limited += (self.steps >= MAX_STEPS) as u32;
            for g in found.hits.iter().flat_map(|h| self.defs_of(h)).filter(|g| g.file < own) {
                out.edges.push(Edge { file: f, rf: i, to: g });
            }
            if self.w.lang.extends() {
                self.note(f, i, what, &found, out);
            }
            if found.hits.is_empty() {
                let alone = match what {
                    R::Ex(e) => matches!(n.exs[e as usize], E::Name(..)),
                    R::Call(e) => matches!(n.exs[e as usize], E::Call(c, ..) if matches!(n.exs[c as usize], E::Name(..))),
                    _ => false,
                };
                let word = if let Target::Nom(_, w) = r.target { w } else { 0 };
                if self.is_undeclared(f, what) || alone && found.absent && self.steps < MAX_STEPS && !self.supplied(f, word) {
                    if !self.w.lang.extends() || !self.is_half(f, what, word) {
                        out.undeclared.push((f, i));
                    }
                } else if found.unknown {
                    out.possible.push((f, i));
                } else if found.absent && !alone && self.steps < MAX_STEPS && !(self.w.lang.extends() && self.may_be_member(f, what)) {
                    out.absent.push((f, i));
                } else {
                    out.inherited.push((f, i));
                }
            } else if let R::Call(e) | R::New(e) = what {
                self.misfit(f, i, e, &found, out);
            } else if let R::Ex(e) = what
                && self.w.lang.extends()
                && !found.open
                && !found.unknown
                // Added to a type, it may be read as a property is.
                && found.hits.iter().all(|h| matches!(h.what, What::Fun(i) if self.fun((h.file, i)).required < u32::MAX))
                && self.is_value(f, e)
            {
                match found.hits.iter().find_map(|h| self.def_of(h)).filter(|g| g.file < own) {
                    Some(to) => out.misfits.push(Misfit { at: (f, i), to, why: "is a method, not a value".into(), line: None }),
                    None => out.absent.push((f, i)),
                }
            } else if let R::Ex(e) = what
                && !self.w.lang.extends()
                && matches!(n.exs[e as usize], E::Handle(..))
            {
                if let Ok(at) = n.aims.binary_search_by_key(&e, |a| a.0) {
                    self.one_for_many(f, n.aims[at].1, r.line, out);
                }
            } else if matches!(what, R::Ex(_))
                && found.hits.iter().all(|h| h.private)
                && let Some(to) = found.hits.iter().find_map(|h| self.def_of(h)).filter(|g| g.file < own)
            {
                out.misfits.push(Misfit { at: (f, i), to, why: "is private to its class".into(), line: None });
            }
        }
        for t in 0..n.types.len() as u32 {
            self.steps = 0;
            self.contract((f, t), out);
            self.silent_base((f, t), out);
        }
        if self.w.lang.extends() {
            self.calm(f, out);
            return;
        }
        for g in n.funs.iter().filter(|g| g.line > 0) {
            self.steps = 0;
            if let Some(w) = g.wanted {
                self.one_for_many(f, w, g.line, out);
            }
        }
    }

    /// Notes a function that stands for an interface with more than one to write.
    fn one_for_many(&mut self, f: u32, aim: Wanted, line: u32, out: &mut Links) {
        let v = match aim {
            // Of several to call, one may have been left out for this very reason.
            Wanted::Arg(e, i) => {
                let (ways, found) = self.ways(f, e);
                let [(id, _)] = &ways[..] else { return };
                let fun = self.fun(*id);
                if found.open || i as usize >= fun.params.len() || fun.rest {
                    return;
                }
                self.param(*id, i as usize)
            }
            _ => self.goal(f, aim),
        };
        let V::Inst(t, a) = v else { return };
        if t.0 >= self.w.own as u32 || self.typ(t).sort != Sort::Interface || !self.supers(t).1 || self.steps >= MAX_STEPS {
            return;
        }
        let all = self.unwritten(t, &a);
        let kind = |w: &Way| (self.fun(w.0).name, self.fun(w.0).params.len());
        if all.iter().any(|w| kind(w) != kind(&all[0]))
            && let Some(def) = self.typ(t).def
        {
            out.lacking.push(Lack { file: f, line, member: Gid { file: t.0, def }, by: None, differs: false, made: None });
        }
    }

    /// Is this the name of a type that nothing declares, imports or brings along?
    fn is_undeclared(&mut self, f: u32, r: R) -> bool {
        let n = self.w.nom(f);
        let (path, scope) = match r {
            R::Import(s, i) if self.w.lang.extends() => return self.leads_nowhere(f, s, i),
            R::Import(s, i) => {
                let im = &n.spaces[s as usize].imports[i as usize];
                let path = parts(&im.path);
                let Some((last, up)) = path.split_last() else { return false };
                let ours = |t: &Id| (t.0 as usize) < self.w.own;
                let here = self.w.spaces.get(&key(up)).is_some_and(|s| s.whole || s.types.values().flatten().any(ours));
                if im.members || self.supplied(f, *last) || self.at_path(f, &path).is_some() {
                    return false;
                }
                return here || self.at_path(f, up).is_some_and(|o| self.w.is_full(o) && !self.typ(o).open && self.closed(o, *last));
            }
            R::Ty(t, 1) => match &n.tys[t as usize] {
                // It may be a space.
                T::Path(p, ..) if p.len() > 1 && self.w.lang.extends() => return false,
                T::Path(p, _, s) => (p, *s),
                _ => return false,
            },
            R::Ty(t, upto) => return self.lacks_inner(f, t, upto),
            R::New(e) => match &n.exs[e as usize] {
                E::New(t, _) => match &n.tys[*t as usize] {
                    T::Or(a, b) => {
                        let count = if let T::Path(p, ..) = &n.tys[*a as usize] { p.len() as u32 } else { 1 };
                        return [*a, *b].iter().all(|t| self.is_undeclared(f, R::Ty(*t, count)));
                    }
                    T::Path(p, _, s) if p.len() == 1 => (p, *s),
                    T::Path(p, ..) => return self.lacks_inner(f, *t, p.len() as u32),
                    _ => return false,
                },
                _ => return false,
            },
            _ => return false,
        };
        let at = n.scopes[scope as usize].space;
        let space = &n.spaces[at as usize];
        if space.imports.iter().any(|im| self.brings(f, im, path[0]))
            || self.may_bring(f, at, path[0])
            || self.alias(f, scope, path[0]).is_some()
            || self.supplied(f, path[0])
            // A space of that name in a unit not seen may hide it here, and not there.
            || self.w.lang.extends() && self.space_named(f, scope, path[0]).is_some()
        {
            return false;
        }
        // What `Foo implements Bar` says is not looked up inside `Foo`.
        let around = self.around(f, scope).split_off(n.scopes[scope as usize].head as usize);
        around.iter().all(|a| !matches!(a, What::Type(t) if !self.closed((f, *t), path[0]))) && self.find_type(f, scope, path).is_none()
    }

    /// Is every type inside `t`, or inside what it is based on, known, if it is called `n`?
    fn closed(&mut self, t: Id, n: Name) -> bool {
        let up = self.supers(t);
        up.2 && !up.0.iter().any(|(s, _)| (s.0 as usize) >= self.w.own && self.may_have(*s, n))
    }

    /// `Outer.Inner`: is `Outer` known in full, and without an `Inner`?
    fn lacks_inner(&mut self, f: u32, t: Ix, upto: u32) -> bool {
        let T::Path(path, _, scope) = &self.w.nom(f).tys[t as usize] else { return false };
        let up = &path[..upto as usize - 1];
        let Some(V::Static(o)) = self.find_type(f, *scope, up) else { return false };
        let last = path[upto as usize - 1];
        let more = self.w.lang.extends() && self.may_have(o, last);
        self.w.is_full(o) && !more && !self.typ(o).open && self.closed(o, last) && self.inner(o, last).is_none()
    }

    /// May this import bring along something called `n` that is not known?
    fn brings(&mut self, f: u32, im: &Import, n: Name) -> bool {
        match im.name {
            _ if self.w.lang.extends() => false,
            Some(m) => m == n && !im.members,
            None if im.members => false,
            None => {
                let path = parts(&im.path);
                match self.w.spaces.get(&key(&path)) {
                    Some(s) => !s.whole && s.types.values().flatten().any(|t| (t.0 as usize) >= self.w.own),
                    // `import a.Outer.*;` brings the types inside `Outer`.
                    None => !self.at_path(f, &path).is_some_and(|o| self.w.is_full(o) && !self.typ(o).open && self.closed(o, n)),
                }
            }
        }
    }

    /// Is a type of that name there anyway, or written by a tool?
    fn supplied(&self, f: u32, n: Name) -> bool {
        let Some(text) = self.w.nom(f).words.get(&n) else { return true };
        let ours = |s: &str| {
            let n = name(s);
            self.w.spaces.values().any(|s| s.types.get(&n).is_some_and(|t| t.iter().any(|t| (t.0 as usize) < self.w.own)))
        };
        self.w.lang.supplies(text, ours)
    }

    /// No way to call it takes that many arguments, or any of that kind.
    fn misfit(&mut self, f: u32, r: u32, e: Ix, found: &Found, out: &mut Links) {
        let n = self.w.nom(f);
        let (E::Call(_, args, _) | E::New(_, args)) = &n.exs[e as usize] else { return };
        let private = |w: &Self, h: &Hit| {
            let What::Fun(i) = h.what else { return false };
            !w.is_inside((h.file, i)) && w.is_private((h.file, i))
        };
        let all = found.hits.iter().filter(|h| matches!(h.what, What::Fun(_)));
        if all.clone().next().is_some() && all.clone().all(|h| private(self, h)) {
            if let Some(to) = all.clone().find_map(|h| self.def_of(h)).filter(|g| (g.file as usize) < self.w.own) {
                out.misfits.push(Misfit { at: (f, r), to, why: "is private to its class".into(), line: None });
            }
            return;
        }
        // `new D(f)` of a type of functions.
        if let E::New(t, _) = &n.exs[e as usize]
            && matches!(self.ty(f, *t), V::Inst(t, _) if self.typ(t).delegate)
        {
            return;
        }
        // A property that holds a function.
        if self.w.lang.extends() && !found.hits.is_empty() && found.hits.iter().all(|h| h.private && matches!(h.what, What::Var(_))) {
            if let Some(to) = found.hits.iter().find_map(|h| self.def_of(h)).filter(|g| (g.file as usize) < self.w.own) {
                out.misfits.push(Misfit { at: (f, r), to, why: "is private to its class".into(), line: None });
            }
            return;
        }
        if self.w.lang.extends()
            && let E::Call(_, _, given) = &n.exs[e as usize]
            && !given.is_empty()
            && !all.clone().any(|h| matches!(h.what, What::Fun(i) if self.fun((h.file, i)).tparams.len() == given.len()))
        {
            return self.miscounted(f, r, e, given.len(), found, out);
        }
        if n.named.contains_key(&e) {
            return self.misnamed(f, r, e, found, out);
        }
        // Something of which only the name is known may be added to it, and take this.
        if let (true, E::Call(c, ..)) = (self.w.lang.extends(), &n.exs[e as usize])
            && let E::Member(o, name) = n.exs[*c as usize]
        {
            let v = self.ex(f, o);
            if !self.doubting && self.may_take(f, name, &v) {
                return;
            }
        }
        let types = if let (true, E::Call(_, _, given)) = (self.w.lang.extends(), &n.exs[e as usize]) { given.len() } else { 0 };
        let mut takes: Vec<(u32, Option<u32>)> = vec![];
        let mut alike: Vec<Way> = vec![];
        for h in &found.hits {
            let What::Fun(i) = h.what else { continue };
            let fun = self.fun((h.file, i));
            // Of those that take as many types as are said.
            if types > 0 && fun.tparams.len() != types {
                continue;
            }
            if !self.w.is_full((h.file, 0)) || self.w.lang.extends() && self.is_one_of_more((h.file, i)) {
                return;
            }
            if arity(fun, args.len()) {
                alike.push(((h.file, i), h.env.clone()));
            }
            takes.push((fun.required, (!fun.rest).then_some(fun.params.len() as u32)));
        }
        let to = found.hits.iter().filter(|h| matches!(h.what, What::Fun(_))).find_map(|h| self.def_of(h));
        // One that is not written down is that of its type.
        let to = to.or_else(|| {
            let h = found.hits.iter().find(|h| matches!(h.what, What::Fun(_)))?;
            let What::Fun(i) = h.what else { return None };
            let n = self.w.nom(h.file);
            let t = n.scopes[n.funs[i as usize].scope as usize].ty?;
            Some(Gid { file: h.file, def: n.types[t as usize].def? })
        });
        let Some(to) = to.filter(|_| !takes.is_empty()) else { return };
        if let [w] = &alike[..] {
            if let Some(why) = self.unfit(f, args, w) {
                out.misfits.push(Misfit { at: (f, r), to, why, line: None });
            }
            return;
        }
        if !alike.is_empty() {
            if alike.iter().all(|w| self.unfit(f, args, w).is_some()) {
                let given: Vec<V> = args.iter().map(|a| self.ex(f, *a)).collect();
                let given: Vec<String> = given.iter().map(|v| self.say(v).unwrap_or("..".into())).collect();
                let why = format!("none of the {} by that name takes ({})", takes.len(), given.join(", "));
                out.misfits.push(Misfit { at: (f, r), to, why, line: None });
            }
            return;
        }
        out.misfits.push(Misfit { at: (f, r), to, why: format!("takes {}, passes {}", counts(takes), args.len()), line: None });
    }

    /// Constructors that call none of what the class is based on pass nothing to it: does one there take nothing?
    fn silent_base(&mut self, t: Id, out: &mut Links) {
        let n = self.w.nom(t.0);
        let ty = &n.types[t.1 as usize];
        let is_class = |t: &Type| matches!(t.sort, Sort::Class | Sort::Abstract) && !t.open && !t.partial;
        let Some(def) = ty.def.filter(|_| is_class(ty) && !ty.bases.is_empty()) else { return };
        let base = ty.bases.iter().find_map(|b| match self.ty(t.0, *b) {
            V::Inst(i, a) if (i.0 as usize) < self.w.own && i != t && is_class(self.typ(i)) => Some((*b, i, a)),
            _ => None,
        });
        let Some((at, b, a)) = base else { return };
        let takes = self.constructors(b, &a);
        if takes.is_empty() || takes.iter().any(|w| arity(self.fun(w.0), 0)) {
            return;
        }
        // `: base(1)`, or `this(1)`
        let calls = |e: &E| match e {
            E::Call(c, ..) => match n.exs[*c as usize] {
                E::Super(s) | E::This(s) => Some(&n.scopes[s as usize]).filter(|s| s.ty == Some(t.1)).map(|s| s.fun),
                _ => None,
            },
            _ => None,
        };
        let calls: Vec<Option<Ix>> = n.exs.iter().filter_map(calls).collect();
        let line = |d: DefIx| self.w.files[t.0 as usize].facts.defs[d as usize].line;
        let made: Vec<Ix> =
            ty.members.iter().filter(|m| !m.is_static).filter_map(|m| if let What::Fun(i) = m.what { Some(i) } else { None }).collect();
        let made: Vec<Ix> = made.into_iter().filter(|i| n.funs[*i as usize].is_new).collect();
        let mut lines: Vec<u32> = made
            .iter()
            .filter(|i| !calls.iter().any(|c| c.is_none_or(|c| c == **i)))
            .map(|i| line(n.funs[*i as usize].def.unwrap_or(def)))
            .collect();
        if made.is_empty() && calls.is_empty() {
            lines.push(line(def));
        }
        let Some(r) = n.refs.iter().rposition(|r| matches!(r, R::Ty(x, _) if *x == at)) else { return };
        let to = takes.iter().find_map(|w| Some(Gid { file: w.0.0, def: self.fun(w.0).def? }));
        let to = to.or_else(|| Some(Gid { file: b.0, def: self.typ(b).def? }));
        let Some(to) = to else { return };
        let word = if self.w.lang.extends() { "base" } else { "super" };
        let takes = counts(takes.iter().map(|w| self.fun(w.0)).map(|f| (f.required, (!f.rest).then_some(f.params.len() as u32))).collect());
        let why = format!("takes {takes}, passes 0: `{word}()` is implied");
        out.misfits.extend(lines.into_iter().map(|l| Misfit { at: (t.0, r as u32), to, why: why.clone(), line: Some(l) }));
    }

    /// Which argument cannot go where it is passed, whatever is not known.
    fn unfit(&mut self, f: u32, args: &[Ix], w: &Way) -> Option<String> {
        let given: Vec<V> = args.iter().map(|a| self.ex(f, *a)).collect();
        let (rest, many) = (self.fun(w.0).rest, self.fun(w.0).params.len());
        let i = (0..given.len()).find(|i| {
            // The last may be given one by one, or all in one.
            [false, true].into_iter().filter(|each| if *each { rest } else { !rest || given.len() == many || i + 1 < many }).all(|each| {
                let p = self.takes_at(w, *i, each);
                self.loose = false;
                self.fit(&p, &given[*i]).is_none() && !self.loose
            })
        })?;
        let p = self.takes_at(w, i, rest);
        let place = if given.len() > 1 { format!("argument {} is ", i + 1) } else { "passes ".into() };
        let (mut v, mut to) = (self.say(&given[i]), self.say(&p));
        if v == to && self.w.lang.extends() {
            (v, to) = (self.say_all(&given[i]), self.say_all(&p));
        }
        match (v, to) {
            (Some(v), Some(p)) if v != p => Some(format!("{place}`{v}`, not `{p}`")),
            _ => None,
        }
    }

    /// The type of `v` as people write it.
    fn say(&self, v: &V) -> Option<String> {
        let named = |t: &Id| {
            let d = self.typ(*t).def?;
            Some(self.w.files[t.0 as usize].facts.defs[d as usize].name.to_string())
        };
        Some(match v {
            V::Inst(t, _) => named(t)?,
            V::Array(v) => format!("{}[]", self.say(v)?),
            V::Prim(p) => self.w.lang.word(*p)?.into(),
            V::Lambda(..) | V::Funs(_) | V::Maker(_) => "a function".into(),
            _ => return None,
        })
    }

    /// What a type has to have from those it is based on, and what stands for it.
    fn contract(&mut self, t: Id, out: &mut Links) {
        if self.w.lang.extends() {
            return self.contract_all(t, out);
        }
        let (own, ty) = (self.w.own as u32, self.typ(t));
        let supers = self.supers(t);
        let gid = |def: DefIx| Gid { file: t.0, def };
        for m in ty.members.iter().filter(|m| !m.is_static) {
            let What::Fun(i) = m.what else { continue };
            let me = self.fun((t.0, i));
            let Some(def) = me.def.filter(|_| !me.is_new) else { continue };
            let mut stray = me.instead > 0 && supers.1;
            for (up, env) in supers.0.iter().skip(1) {
                for b in self.typ(*up).members.iter().filter(|b| b.name == m.name && !b.is_static && !b.private) {
                    let What::Fun(j) = b.what else { continue };
                    if !self.same_signature((t.0, i), &self.none.clone(), (up.0, j), &self.env_of(*up, env)) {
                        continue;
                    }
                    stray = false;
                    if up.0 >= own {
                        out.outward.insert(gid(def));
                    } else if let Some(to) = self.fun((up.0, j)).def {
                        out.overrides.push((gid(def), Gid { file: up.0, def: to }));
                    }
                }
            }
            // The reader of a part of a record may be marked too.
            let part = me.params.is_empty() && ty.members.iter().any(|x| x.name == m.name && matches!(x.what, What::Var(_)));
            if stray && !part {
                out.strays.push((gid(def), me.instead));
            }
        }
        // An enum may leave it to each of its constants.
        if !supers.1 || ty.sort != Sort::Class || ty.open {
            return;
        }
        for (k, (up, env)) in supers.0.iter().enumerate().skip(1) {
            let abst = self.typ(*up);
            if up.0 >= own || abst.sort == Sort::Class {
                continue;
            }
            // The first real class that owes it is the one to say so.
            let owed = |s: &Id| self.typ(*s).sort == Sort::Class && self.supers(*s).0.iter().any(|(x, _)| x == up);
            if supers.0.iter().skip(1).map(|(s, _)| *s).collect::<Vec<_>>().iter().any(owed) {
                continue;
            }
            for b in abst.members.iter().filter(|b| !b.is_static) {
                let What::Fun(j) = b.what else { continue };
                let need = self.fun((up.0, j));
                let Some(member) = need.def.filter(|_| !need.has_body && !need.is_new) else { continue };
                let env = self.env_of(*up, env);
                let mut named = false;
                let done = supers.0.iter().enumerate().any(|(l, (s, senv))| {
                    let senv = self.env_of(*s, senv);
                    let has = self.typ(*s).members.iter().filter(|m| m.name == b.name).any(|m| match m.what {
                        What::Fun(i) if self.fun((s.0, i)).has_body => {
                            named |= l == 0;
                            self.same_signature((s.0, i), &senv, (up.0, j), &env)
                        }
                        _ => false,
                    });
                    has && l != k
                });
                if !done {
                    let by = ty.def.map(gid);
                    let line = by.map_or(ty.line, |g| self.w.files[t.0 as usize].facts.defs[g.def as usize].line);
                    if line > 0 {
                        out.lacking.push(Lack { file: t.0, line, member: Gid { file: up.0, def: member }, by, differs: named, made: None });
                    }
                }
            }
        }
    }

    /// Would one of these stand for the other?
    fn same_signature(&mut self, a: Id, ae: &Env, b: Id, be: &Env) -> bool {
        let (x, y) = (self.fun(a), self.fun(b));
        if x.params.len() != y.params.len() || self.w.lang.extends() && x.tparams.len() != y.tparams.len() {
            return false;
        }
        (0..x.params.len()).all(|i| {
            let (p, q) = (self.param(a, i), self.param(b, i));
            let (x, y) = (self.fill(&p, ae), self.fill(&q, be));
            // `Object` stands for a `T` that could be anything.
            self.alike(&x, &y) || !self.w.lang.extends() && self.w.lang.boxed(P::Bool).is_some() && self.bound(&p) == self.bound(&q)
        })
    }

    /// Could these two declared types be the same one?
    fn alike(&self, a: &V, b: &V) -> bool {
        match (a, b) {
            (V::Unknown, _) | (_, V::Unknown) => true,
            (V::Out(a), V::Out(b)) => a == b,
            (V::Out(_), _) | (_, V::Out(_)) if self.w.lang.extends() => true,
            (V::Tuple(a, _), V::Tuple(b, _)) => a.len() == b.len(),
            // Not imported any more, which is told where it is used.
            (V::Out(n), V::Inst(t, _)) | (V::Inst(t, _), V::Out(n)) if self.typ(*t).name == *n => true,
            // The first type parameter of one is the first of the other.
            (V::Param(a, i), V::Param(b, j)) if a == b || matches!((a, b), (Own::F(_), Own::F(_))) => i == j,
            (V::Param(Own::T(_) | Own::W(_), _), _) | (_, V::Param(Own::T(_) | Own::W(_), _)) => true,
            (V::Inst(a, x), V::Inst(b, y)) => a == b && (!self.w.lang.extends() || x.iter().zip(y.iter()).all(|(x, y)| self.alike(x, y))),
            (V::Array(a), V::Array(b)) => self.alike(a, b),
            (V::Fn(..), V::Fn(..)) => true,
            (V::Prim(a), V::Prim(b)) => a == b,
            (V::Prim(P::Str), V::Inst(..)) | (V::Inst(..), V::Prim(P::Str)) => !self.w.lang.extends(),
            _ => false,
        }
    }

    // ── Names ─────────────────────────────────────────────────────────────

    /// The definitions a reference points at.
    fn meaning(&mut self, f: u32, r: R) -> Found {
        let n = self.w.nom(f);
        let only = |h: Hit| Found { hits: vec![h], ..Default::default() };
        let none = self.none.clone();
        match r {
            R::Ty(t, upto) => {
                let T::Path(path, _, scope) = &n.tys[t as usize] else { return Found::default() };
                match self.find_type(f, *scope, &path[..upto as usize]) {
                    Some(V::Static(t)) => only(Hit { file: t.0, what: What::Type(t.1), env: none, private: false }),
                    _ => Found::default(),
                }
            }
            R::Import(s, i) => {
                let im = &n.spaces[s as usize].imports[i as usize];
                let path = parts(&im.path);
                if im.name.is_none() || path.is_empty() {
                    return Found::default();
                }
                if let Some(t) = self.at_path(f, &path) {
                    return only(Hit { file: t.0, what: What::Type(t.1), env: none, private: false });
                }
                let (last, up) = path.split_last().expect("not empty");
                if let Some(t) = self.at_path(f, up) {
                    let mut found = self.in_type(t, &Rc::from([]), *last);
                    found.absent = false;
                    return found;
                }
                Found { hits: self.in_space(key(up), *last), ..Default::default() }
            }
            R::Ex(e) => {
                let mut found = match &n.exs[e as usize] {
                    E::Name(name, scope) => self.named(f, *scope, *name, false),
                    E::Member(o, name) => {
                        let v = self.ex(f, *o);
                        let mut found = self.member(&v, *name);
                        if found.hits.is_empty() && self.w.lang.extends() {
                            self.added_found(f, e, &v, *name, &mut found);
                        }
                        found
                    }
                    E::Handle(o, name) => {
                        let v = self.ex(f, *o);
                        let mut found = self.member(&v, *name);
                        found.hits.retain(|h| matches!(h.what, What::Fun(_)));
                        found.hits = self.aimed(f, e, &v, found.hits);
                        return found;
                    }
                    E::Any(xs) => {
                        let all: Vec<Found> = xs.iter().map(|x| self.meaning(f, R::Ex(*x))).collect();
                        let unknown = all.iter().any(|a| a.unknown);
                        let absent = all.iter().all(|a| a.absent);
                        if all.first().is_some_and(|a| a.unknown) {
                            return Found { unknown: true, ..Default::default() };
                        }
                        let hits = all.into_iter().find(|a| !a.hits.is_empty()).map_or(vec![], |a| a.hits);
                        return Found { hits, unknown, absent, open: false };
                    }
                    _ => return Found::default(),
                };
                if self.w.lang.extends() && found.hits.len() > 1 && found.hits.iter().all(|h| matches!(h.what, What::Fun(_))) {
                    found.hits = self.aimed(f, e, &V::Unknown, found.hits);
                }
                if self.w.lang.extends()
                    && let E::Name(name, _) = n.exs[e as usize]
                {
                    self.or_its_type(f, e, name, &mut found);
                }
                // A field and a method may go by the same name.
                if found.hits.iter().any(|h| matches!(h.what, What::Var(_))) {
                    found.hits.retain(|h| matches!(h.what, What::Var(_)));
                }
                found
            }
            R::Call(e) => {
                let (ways, mut found) = self.ways(f, e);
                if ways.is_empty()
                    && let Some(held) = self.held_by(f, e)
                {
                    return held;
                }
                let some = !ways.is_empty();
                let picked = self.pick(f, e, ways, found.open);
                found.unknown |= some && picked.is_empty();
                found.hits = picked.into_iter().map(|((file, i), env)| Hit { file, what: What::Fun(i), env, private: false }).collect();
                found
            }
            R::New(e) => {
                let v = match &n.exs[e as usize] {
                    E::New(t, _) => self.ty(f, *t),
                    E::Call(c, ..) => self.ex(f, *c),
                    _ => V::Unknown,
                };
                // `new(..)` may be of a type that is gone, which is said where that is named.
                let V::Inst(t, _) = &v else { return Found { unknown: self.w.lang.extends(), ..Default::default() } };
                let (ways, _) = self.ways(f, e);
                let mut hits: Vec<Hit> = self
                    .pick(f, e, ways, false)
                    .into_iter()
                    .map(|((file, i), env)| Hit { file, what: What::Fun(i), env, private: false })
                    .collect();
                if matches!(n.exs[e as usize], E::New(t, _) if !matches!(n.tys[t as usize], T::Goal(_))) {
                    hits.push(Hit { file: t.0, what: What::Type(t.1), env: none, private: false });
                }
                Found { hits, ..Default::default() }
            }
        }
    }

    /// The scopes around, from the inside: functions and types.
    fn around(&self, f: u32, scope: Ix) -> Vec<What> {
        let n = self.w.nom(f);
        let mut at = n.scopes[scope as usize];
        let mut out = vec![];
        while out.len() < 64 {
            let up = match (at.fun, at.ty) {
                (Some(g), _) => {
                    out.push(What::Fun(g));
                    n.funs[g as usize].scope
                }
                (None, Some(t)) => {
                    out.push(What::Type(t));
                    n.types[t as usize].scope
                }
                _ => break,
            };
            at = n.scopes[up as usize];
        }
        out
    }

    /// Type `path` wherever it is, or a type inside one.
    fn at_path(&mut self, f: u32, path: &[Name]) -> Option<Id> {
        (0..path.len()).rev().find_map(|k| {
            let mut t = self.w.type_in(f, key(&path[..k]), path[k])?;
            for n in &path[k + 1..] {
                t = self.inner(t, *n)?;
            }
            Some(t)
        })
    }

    /// Type `n` declared inside `t` or what that is based on.
    fn inner(&mut self, t: Id, n: Name) -> Option<Id> {
        self.supers(t).0.iter().find_map(|(s, _)| {
            // In C# one that a base class keeps to itself is passed over.
            let kept = self.w.lang.extends() && self.w.more.whole(*s) != self.w.more.whole(t);
            let own = self.typ(*s).members.iter().find_map(|m| match m.what {
                What::Type(i) if m.name == n && !(kept && m.private) => Some((s.0, i)),
                _ => None,
            });
            own.or_else(|| self.beside(*s, n))
        })
    }

    /// The class file of `n` inside the one of `t`.
    fn beside(&self, t: Id, n: Name) -> Option<Id> {
        self.w.classes.get(&step(self.w.nom(t.0).made?.key, n)).copied()
    }

    /// What a type's name stands for: `Static` for a type, or a parameter.
    fn find_type(&mut self, f: u32, scope: Ix, path: &[Name]) -> Option<V> {
        let (first, rest) = path.split_first()?;
        let head = self.find_simple(f, scope, *first);
        let mut t = match head {
            Some(V::Static(t)) => t,
            Some(v) if rest.is_empty() => return Some(v),
            _ if self.w.lang.extends() && !rest.is_empty() => return self.find_long(f, scope, path).map(V::Static),
            _ if !rest.is_empty() => return self.at_path(f, path).map(V::Static),
            _ => return None,
        };
        for n in rest {
            t = match self.inner(t, *n) {
                Some(t) => t,
                // A space may go by the name of a type.
                None if self.w.lang.extends() => return self.find_long(f, scope, path).map(V::Static),
                None => return None,
            };
        }
        Some(V::Static(t))
    }

    fn find_simple(&mut self, f: u32, scope: Ix, n: Name) -> Option<V> {
        let nom = self.w.nom(f);
        let at_head = nom.scopes[scope as usize].head;
        for (at, a) in self.around(f, scope).into_iter().enumerate() {
            match a {
                What::Fun(g) => {
                    let fun = &nom.funs[g as usize];
                    if let Some(i) = fun.tparams.iter().position(|p| p.0 == n) {
                        return Some(V::Param(Own::F((f, g)), i as u32));
                    }
                    if let Some(t) = fun.types.iter().rev().find(|t| nom.types[**t as usize].name == n) {
                        return Some(V::Static((f, *t)));
                    }
                }
                What::Type(t) => {
                    let ty = &nom.types[t as usize];
                    if ty.name == n && ty.def.is_some() {
                        return Some(V::Static(self.w.more.whole((f, t))));
                    }
                    if let Some(i) = ty.tparams.iter().position(|p| p.0 == n) {
                        return Some(V::Param(Own::T(self.w.more.whole((f, t))), i as u32));
                    }
                    if at_head && at == 0 {
                        continue;
                    }
                    if let Some(t) = self.inner((f, t), n) {
                        return Some(V::Static(t));
                    }
                }
                What::Var(_) => {}
            }
        }
        if self.w.lang.extends() {
            return self.find_around(f, nom.scopes[scope as usize].space, n).map(V::Static);
        }
        let space = &nom.spaces[nom.scopes[scope as usize].space as usize];
        for im in space.imports.iter().filter(|i| i.name == Some(n)) {
            if let Some(t) = self.at_path(f, &parts(&im.path)) {
                return Some(V::Static(t));
            }
            // Said outright, and not here: nothing else by that name is meant.
            if !im.members {
                return None;
            }
        }
        let mut path = parts(&space.path);
        loop {
            if let Some(t) = self.w.type_in(f, key(&path), n) {
                return Some(V::Static(t));
            }
            if !self.w.lang.sees_outer() || path.pop().is_none() {
                break;
            }
        }
        for im in space.imports.iter().filter(|i| i.name.is_none()) {
            let path = parts(&im.path);
            let t = match self.w.type_in(f, key(&path), n) {
                Some(t) if !im.members => Some(t),
                _ => self.at_path(f, &path).and_then(|t| self.inner(t, n)),
            };
            if t.is_some() {
                return t.map(V::Static);
            }
        }
        self.w.lang.prelude().iter().find_map(|p| self.w.type_in(f, key(&parts(p)), n)).map(V::Static)
    }

    fn in_space(&self, space: u64, n: Name) -> Vec<Hit> {
        let Some(s) = self.w.spaces.get(&space) else { return vec![] };
        let env = || self.none.clone();
        let vars = s.vars.get(&n).into_iter().flatten().map(|v| Hit { file: v.0, what: What::Var(v.1), env: env(), private: false });
        let funs = s.funs.get(&n).into_iter().flatten().map(|v| Hit { file: v.0, what: What::Fun(v.1), env: env(), private: false });
        vars.chain(funs).collect()
    }

    /// A name on its own: a member of a class around it, something imported, a type, or a space.
    fn named(&mut self, f: u32, scope: Ix, n: Name, called: bool) -> Found {
        let apart = self.w.lang.names_apart();
        let meant = |h: &Hit| !apart || matches!(h.what, What::Fun(_)) == called;
        let nom = self.w.nom(f);
        let mut open = false;
        for a in self.around(f, scope) {
            let What::Type(t) = a else { continue };
            let me = self.myself((f, t));
            let V::Inst(_, args) = &me else { continue };
            let mut found = self.in_type((f, t), args, n);
            found.hits.retain(meant);
            if called && !apart {
                found.hits.retain(|h| !matches!(h.what, What::Type(_)));
            }
            open |= found.open;
            if !found.hits.is_empty() {
                return Found { open, ..found };
            }
        }
        if self.w.lang.extends() {
            // `nameof(T)`
            open |= self.around(f, scope).iter().any(|a| match a {
                What::Type(t) => self.typ((f, *t)).tparams.iter().any(|p| p.0 == n),
                What::Fun(g) => self.fun((f, *g)).tparams.iter().any(|p| p.0 == n),
                What::Var(_) => false,
            });
            return self.named_around(f, nom.scopes[scope as usize].space, n, called, open);
        }
        let space = &nom.spaces[nom.scopes[scope as usize].space as usize];
        open |= space.imports.iter().any(|im| self.brings(f, im, n));
        let mut hits = vec![];
        for im in space.imports.iter().filter(|i| i.members && i.name.is_none_or(|m| m == n)) {
            let mut path = parts(&im.path);
            if im.name.is_some() {
                path.pop();
            }
            match self.at_path(f, &path) {
                Some(t) => {
                    let word = *parts(&im.path).last().filter(|_| im.name.is_some()).unwrap_or(&n);
                    let found = self.in_type(t, &Rc::from([]), word);
                    open |= found.hits.is_empty() && (found.open || im.name.is_some());
                    hits.extend(found.hits);
                }
                None => open = true,
            }
        }
        hits.retain(meant);
        if hits.is_empty() {
            let mut path = parts(&space.path);
            loop {
                hits = self.in_space(key(&path), n);
                if !hits.is_empty() || !self.w.lang.sees_outer() || path.pop().is_none() {
                    break;
                }
            }
        }
        if hits.is_empty() && !(apart && called) {
            match self.find_simple(f, scope, n) {
                Some(V::Static(t)) => hits.push(Hit { file: t.0, what: What::Type(t.1), env: self.none.clone(), private: false }),
                Some(_) => open = true,
                None => {}
            }
        }
        Found { absent: hits.is_empty() && !open, hits, unknown: false, open }
    }

    // ── Types ─────────────────────────────────────────────────────────────

    /// Everything a type is based on, itself first, each with its type arguments; and
    /// whether all of that is known.
    fn supers(&mut self, t: Id) -> Rc<Kin> {
        let t = self.w.more.whole(t);
        if let Some(s) = self.supers.get(&t) {
            return s.clone();
        }
        let me: Rc<[V]> = (0..self.typ(t).tparams.len() as u32).map(|i| V::Param(Own::T(t), i)).collect();
        // Looking up a base may lead here again.
        self.supers.insert(t, Rc::new((vec![(t, me.clone())], false, false)));
        let mut all = vec![(t, me)];
        let w = self.w;
        let whole = [t];
        let parts = w.more.parts(t).unwrap_or(&whole);
        let (mut known, mut kin) = (!parts.iter().any(|p| self.typ(*p).open), true);
        parts.iter().filter(|p| **p != t).for_each(|p| all.push((*p, all[0].1.clone())));
        let bases = parts.iter().flat_map(|p| w.nom(p.0).types[p.1 as usize].bases.iter().map(|b| (p.0, *b)));
        let mut bases: Vec<V> = bases.map(|(p, b)| self.ty(p, b)).collect();
        // `.xaml` and `.razor` say what the class beside them is based on.
        kin &= !parts.iter().any(|p| [".xaml.cs", ".razor.cs", ".axaml.cs"].iter().any(|e| w.files[p.0 as usize].path.ends_with(e)));
        if w.lang.extends() {
            // A part may say the interfaces, and another the class.
            bases.sort_by_key(|b| matches!(b, V::Inst(t, _) if self.typ(*t).sort == Sort::Interface));
        }
        for b in bases {
            match b {
                V::Inst(b, args) if b != t => {
                    let up = self.supers(b);
                    known &= up.1;
                    kin &= up.2 && !w.more.is_twin(t.0, b);
                    let env: Env = Rc::new([(Own::T(b), args)]);
                    for (s, a) in &up.0 {
                        if !all.iter().any(|x| x.0 == *s) {
                            all.push((*s, a.iter().map(|v| self.fill(v, &env)).collect()));
                        }
                    }
                }
                _ => (known, kin) = (false, false),
            }
        }
        if w.lang.extends()
            && self.typ(t).sort == Sort::Enum
            && let Some(e) = self.known("Enum")
        {
            all.extend(self.supers(e).0.iter().cloned());
        }
        if let Some(r) = self.w.root
            && !all.iter().any(|x| x.0 == r)
        {
            all.push((r, Rc::new([])));
        }
        // What only this way of asking left out must not stay that way.
        let s = Rc::new((all, known, kin));
        self.supers.insert(t, s.clone());
        s
    }

    fn env_of(&self, t: Id, args: &Rc<[V]>) -> Env {
        let t = self.w.more.whole(t);
        if args.is_empty() { self.none.clone() } else { Rc::new([(Own::T(t), args.clone())]) }
    }

    /// The object of a type, inside that type.
    fn myself(&self, t: Id) -> V {
        let t = self.w.more.whole(t);
        V::Inst(t, (0..self.typ(t).tparams.len() as u32).map(|i| V::Param(Own::T(t), i)).collect())
    }

    /// Puts in what type parameters stand for.
    fn fill(&self, v: &V, env: &Env) -> V {
        if env.is_empty() {
            return v.clone();
        }
        match v {
            V::Param(o, i) => match env.iter().find(|e| e.0 == *o) {
                Some((_, a)) => a.get(*i as usize).cloned().unwrap_or(V::Unknown),
                None => v.clone(),
            },
            V::Inst(t, a) if !a.is_empty() => V::Inst(*t, a.iter().map(|v| self.fill(v, env)).collect()),
            V::Array(e) => V::Array(Rc::new(self.fill(e, env))),
            V::Any(vs) => V::Any(vs.iter().map(|v| self.fill(v, env)).collect()),
            V::All(vs) => V::All(vs.iter().map(|v| self.fill(v, env)).collect()),
            V::Tuple(vs, ns) => V::Tuple(vs.iter().map(|v| self.fill(v, env)).collect(), ns.clone()),
            V::Fn(f, t, inner) => {
                let mut all: Vec<(Own, Rc<[V]>)> = inner.iter().map(|(o, a)| (*o, a.iter().map(|v| self.fill(v, env)).collect())).collect();
                all.extend(env.iter().filter(|e| !inner.iter().any(|i| i.0 == e.0)).cloned());
                V::Fn(*f, *t, all.into())
            }
            _ => v.clone(),
        }
    }

    fn ty(&mut self, f: u32, t: Ix) -> V {
        match &self.w.nom(f).tys[t as usize] {
            T::Unknown => V::Unknown,
            T::Root | T::Maybe(_) | T::Tuple(..) | T::Goal(_) | T::Or(..) => self.ty_more(f, t),
            T::Prim(p) => V::Prim(*p),
            T::Array(e) => V::Array(Rc::new(self.ty(f, *e))),
            T::Fn(..) => V::Fn(f, t, self.none.clone()),
            T::This(s) => self.this(f, *s),
            T::Both(ts) => V::All(ts.iter().map(|t| self.ty(f, *t)).collect()),
            T::Inside(o, n) => match self.ex(f, *o) {
                V::Inst(t, _) | V::Static(t) => match self.inner(t, *n) {
                    Some(t) => V::Inst(t, (0..self.typ(t).tparams.len()).map(|_| V::Unknown).collect()),
                    None => V::Unknown,
                },
                _ => V::Unknown,
            },
            T::Path(path, args, scope)
                if self.w.lang.extends()
                    && args.is_empty()
                    && path.len() == 1
                    && let Some(v) = self.alias(f, *scope, path[0]) =>
            {
                v
            }
            T::Path(path, args, scope) => match self.find_type(f, *scope, path) {
                Some(V::Static(t)) if self.w.lang.extends() => self.given(f, t, args),
                Some(V::Static(t)) => self.of(f, t, args),
                Some(v) => v,
                None => path.last().map_or(V::Unknown, |n| V::Out(*n)),
            },
            T::Class(k, n, args) => match self.w.classes.get(k) {
                Some(t) if self.w.lang.extends() => self.given(f, self.w.more.beside(f, *k, *t), args),
                Some(t) => self.of(f, *t, args),
                None => V::Out(*n),
            },
            T::Param(true, g, i) => V::Param(Own::F((f, *g)), *i),
            T::Param(false, t, i) => V::Param(Own::T((f, *t)), *i),
        }
    }

    /// An object of `t` with these type arguments, written in `f`.
    fn of(&mut self, f: u32, t: Id, args: &[Ix]) -> V {
        let want = self.typ(t).tparams.len();
        let mut a: Vec<V> = args.iter().take(want).map(|a| self.ty(f, *a)).collect();
        a.resize(want, V::Unknown);
        // `?`, or nothing said: whatever the type itself asks for.
        for (i, a) in a.iter_mut().enumerate().filter(|(i, _)| args.get(*i).is_none_or(|t| *t == 0)) {
            *a = V::Param(Own::W(t), i as u32);
        }
        V::Inst(t, a.into())
    }

    fn this(&self, f: u32, scope: Ix) -> V {
        self.around(f, scope)
            .iter()
            .find_map(|a| if let What::Type(t) = a { Some(self.myself((f, *t))) } else { None })
            .unwrap_or(V::Unknown)
    }

    /// `Chain<?, Foo>`, where `Chain<S extends Chain<S, T>, T>`: its `S` is some `Chain<?, Foo>`.
    fn opened(&mut self, t: Id, args: &Rc<[V]>) -> Rc<[V]> {
        if !is_open(t, args) {
            return args.clone();
        }
        let env = self.env_of(t, args);
        let one = |(i, v): (usize, &V)| match (v, self.typ(t).tparams.get(i)) {
            (V::Param(Own::W(o), _), Some((_, Some(b)))) if *o == t => {
                let b = self.ty(t.0, *b);
                self.fill(&b, &env)
            }
            _ => v.clone(),
        };
        args.iter().enumerate().map(one).collect()
    }

    /// Members `n` of a type and all it is based on.
    fn in_type(&mut self, t: Id, args: &Rc<[V]>, n: Name) -> Found {
        let t = self.w.more.whole(t);
        let args = &self.opened(t, args);
        let env = self.env_of(t, args);
        let supers = self.supers(t);
        let mut hits: Vec<Hit> = vec![];
        for (s, a) in &supers.0 {
            // Those of one type are all different; one of a type it is based on may be the same again.
            let below = hits.len();
            let face = *s != t && self.typ(*s).sort == Sort::Interface;
            // What a class has for an interface it has itself, or shows only as that.
            let class = self.typ(t).sort != Sort::Interface;
            if face && self.w.lang.extends() && class && ((t.0 as usize) < self.w.own || !hits.is_empty()) {
                continue;
            }
            let alone = face && !self.w.lang.passes_on_static();
            for m in self.typ(*s).members.iter().filter(|m| m.name == n && m.of.is_none()) {
                if alone && m.is_static && matches!(m.what, What::Fun(_)) {
                    continue;
                }
                if matches!(m.what, What::Fun(i) if self.fun((s.0, i)).is_new) {
                    continue;
                }
                // C# looks for what is overridden, which says who may call it.
                if m.private && self.w.lang.extends() && matches!(m.what, What::Fun(i) if self.fun((s.0, i)).instead > 0) {
                    continue;
                }
                let a: Rc<[V]> = if args.is_empty() { a.clone() } else { a.iter().map(|v| self.fill(v, &env)).collect() };
                let hit = Hit { file: s.0, what: m.what, env: self.env_of(*s, &a), private: m.private && !self.is_part(*s) };
                let hidden = match m.what {
                    What::Fun(i) => hits[..below].to_vec().iter().any(|h| match h.what {
                        What::Fun(j) => self.same_signature((h.file, j), &h.env, (s.0, i), &hit.env),
                        _ => false,
                    }),
                    _ => hits.iter().any(|h| std::mem::discriminant(&h.what) == std::mem::discriminant(&m.what)),
                };
                if !hidden {
                    hits.push(hit);
                }
            }
            if let Some(i) = self.beside(*s, n) {
                hits.push(Hit { file: i.0, what: What::Type(i.1), env: self.none.clone(), private: false });
            }
        }
        // What another file keeps to itself is not meant, if there is anything else.
        if hits.iter().any(|h| !h.private) {
            hits.retain(|h| !h.private);
        }
        let more = self.w.lang.extends();
        let open = if more {
            !supers.2 && !self.lacks_only_faces(&supers) || supers.0.iter().any(|s| self.may_have(s.0, n)) || self.w.more.is_twin(self.f, t)
        } else {
            !supers.1
        };
        Found { absent: hits.is_empty() && !open && (more || self.w.is_full(t)), hits, unknown: false, open }
    }

    fn member(&mut self, v: &V, n: Name) -> Found {
        self.steps += 1;
        if self.w.lang.all_objects()
            && let V::Prim(P::Num(_) | P::Bool | P::Char) | V::Array(_) = v
            && let Some(o) = self.object(v)
        {
            return self.member(&o, n);
        }
        match v {
            V::Inst(t, a) => self.in_type(*t, a, n),
            V::Static(t) => self.in_type(*t, &Rc::from([]), n),
            V::Param(..) => {
                let b = self.bound(v);
                if matches!(b, V::Param(..)) {
                    return Found { unknown: true, ..Default::default() };
                }
                let mut found = self.member(&b, n);
                // Seen from elsewhere, it stands for something that may have more. Of `?` that is all.
                let here = match v {
                    V::Param(Own::T(t) | Own::F(t), _) => t.0 == self.f,
                    _ => true,
                };
                if found.hits.is_empty() && !here {
                    (found.absent, found.unknown) = (false, true);
                }
                found
            }
            V::Any(vs) | V::All(vs) => {
                let mut out = Found { absent: true, ..Default::default() };
                for v in vs.iter() {
                    let one = self.member(v, n);
                    out.unknown |= one.unknown;
                    out.absent &= one.absent;
                    one.hits.into_iter().for_each(|h| {
                        if !out.hits.contains(&h) {
                            out.hits.push(h)
                        }
                    });
                }
                out
            }
            V::Space(s) => {
                let deeper = step(*s, n);
                let mut hits = self.in_space(*s, n);
                if let Some(t) = self.w.type_in(if self.w.lang.extends() { self.f } else { 0 }, *s, n) {
                    hits.push(Hit { file: t.0, what: What::Type(t.1), env: self.none.clone(), private: false });
                }
                Found { unknown: hits.is_empty() && !self.w.ways.contains(&deeper), hits, absent: false, open: false }
            }
            V::Prim(P::Str) => match self.w.text {
                Some(t) => self.in_type(t, &Rc::from([]), n),
                None => Found::default(),
            },
            // An array has members only the language gives it, and those of every object.
            V::Array(_) if n != name("length") && n != name("clone") => match self.w.root.filter(|r| self.w.is_full(*r)) {
                Some(r) => self.in_type(r, &Rc::from([]), n),
                None => Found::default(),
            },
            V::Array(_) | V::Prim(_) => Found::default(),
            V::Funs(_) | V::Lambda(..) | V::Maker(_) | V::Fn(..) => Found::default(),
            V::Unknown | V::Out(_) => Found { unknown: true, ..Default::default() },
            V::Tuple(_, ns) => self.in_tuple(ns, n),
        }
    }

    /// What a type parameter is at least.
    fn bound(&mut self, v: &V) -> V {
        let mut v = v.clone();
        for _ in 0..8 {
            let V::Param(o, i) = v else { return v };
            let (f, b) = match o {
                Own::T(t) if let Some(ps) = self.w.more.parts(t) => {
                    let said = ps.iter().find_map(|p| {
                        Some((p.0, self.w.nom(p.0).types[p.1 as usize].tparams.get(i as usize)?)).filter(|b| b.1.1.is_some())
                    });
                    said.map_or((t.0, None), |b| (b.0, Some(b.1)))
                }
                Own::T(t) | Own::W(t) => (t.0, self.typ(t).tparams.get(i as usize)),
                // What it overrides says what they are.
                Own::F(t) if self.w.lang.extends() && self.fun(t).instead > 0 => return V::Unknown,
                Own::F(t) => (t.0, self.fun(t).tparams.get(i as usize)),
            };
            match b {
                Some((_, Some(b))) => {
                    v = self.ty(f, *b);
                    if let Own::W(t) = o {
                        let any = (0..self.typ(t).tparams.len() as u32).map(|i| V::Param(Own::W(t), i)).collect();
                        let env: Env = Rc::new([(Own::T(t), any)]);
                        v = self.fill(&v, &env);
                    }
                }
                _ => return self.w.root.map_or(V::Unknown, |r| V::Inst(r, Rc::new([]))),
            }
        }
        V::Unknown
    }

    /// Is `a` a kind of `b`? With what type arguments of `b`.
    fn as_kind(&mut self, a: &V, b: Id) -> Option<Rc<[V]>> {
        let a = if let V::Param(..) = a { self.bound(a) } else { a.clone() };
        let a = if self.w.lang.all_objects() { self.object(&a).unwrap_or(a) } else { a };
        let (t, args) = match a {
            V::Inst(t, args) => (t, args),
            V::All(vs) => return vs.iter().find_map(|v| self.as_kind(v, b)),
            V::Prim(P::Str) => (self.w.text?, Rc::from([])),
            _ => return None,
        };
        let env = self.env_of(t, &args);
        let supers = self.supers(t);
        let (_, found) = supers.0.iter().find(|s| s.0 == b)?;
        Some(found.iter().map(|v| self.fill(v, &env)).collect())
    }

    // ── Values ────────────────────────────────────────────────────────────

    fn ex(&mut self, f: u32, e: Ix) -> V {
        if let Some(v) = self.memo.get(&(f, e)) {
            return v.clone();
        }
        self.steps += 1;
        if self.depth >= MAX_DEPTH || self.steps >= MAX_STEPS {
            return V::Unknown;
        }
        self.memo.insert((f, e), V::Unknown);
        self.depth += 1;
        let (shy, strict) = (self.shy.take(), std::mem::take(&mut self.strict));
        let v = self.work_out(f, e);
        let v = if self.w.lang.extends() { self.from_here(f, v) } else { v };
        (self.shy, self.strict) = (shy, strict);
        self.depth -= 1;
        self.memo.insert((f, e), v.clone());
        v
    }

    fn work_out(&mut self, f: u32, e: Ix) -> V {
        let n = self.w.nom(f);
        match &n.exs[e as usize] {
            E::Unknown => V::Unknown,
            E::Prim(p) => V::Prim(*p),
            E::Var(v) => self.var(f, *v),
            E::This(s) => self.this(f, *s),
            E::Super(s) => {
                let V::Inst(t, _) = self.this(f, *s) else { return V::Unknown };
                let w = self.w;
                let whole = [t];
                let parts = w.more.parts(t).unwrap_or(&whole);
                let bases: Vec<(u32, Ix)> =
                    parts.iter().flat_map(|p| w.nom(p.0).types[p.1 as usize].bases.iter().map(|b| (p.0, *b))).collect();
                for (p, b) in &bases {
                    match self.ty(*p, *b) {
                        V::Inst(b, _) if self.typ(b).sort == Sort::Interface => {}
                        V::Out(_) if bases.len() > 1 => return V::Unknown,
                        up => return up,
                    }
                }
                self.w.root.map_or(V::Unknown, |r| V::Inst(r, Rc::new([])))
            }
            E::As(t) => self.ty(f, *t),
            E::Made(t) => V::Inst((f, *t), Rc::from([])),
            E::New(t, args) => {
                let v = self.ty(f, *t);
                if self.w.lang.extends() {
                    return v;
                }
                // `new Box<>(x)`: what it holds is said by what it is given.
                if let V::Inst(id, a) = &v
                    && is_open(*id, a)
                {
                    let ways = self.constructors(*id, a);
                    let picked = self.pick(f, e, ways, false);
                    return V::Inst(*id, self.held(f, e, *id, a, picked.first().map(|w| w.0), args));
                }
                v
            }
            E::Type(t) => match self.ty(f, *t) {
                V::Inst(t, _) => V::Static(t),
                V::Out(_) => V::Unknown,
                v => v,
            },
            E::At(o) | E::Each(o) => {
                let v = self.ex(f, *o);
                self.element(&v)
            }
            E::Array(x) => V::Array(Rc::new(self.ex(f, *x))),
            E::Lambda(l) => V::Lambda(f, *l),
            E::Any(xs) => {
                let vs: Vec<V> = xs.iter().map(|x| self.ex(f, *x)).collect();
                if vs.len() == 2
                    && vs[0] != vs[1]
                    && let (Some(a), Some(b)) = (self.plain(&vs[0]), self.plain(&vs[1]))
                    && let Some(p) = self.w.lang.sum(a, b)
                {
                    return V::Prim(p);
                }
                any(vs)
            }
            E::Await(_) | E::Index(..) | E::Part(..) | E::Out(..) | E::Soft(_) | E::Or(..) | E::Of(..) | E::Tuple(..) | E::Query(..) => {
                self.ex_more(f, e)
            }
            E::Sum(a, b) => {
                let (a, b) = (self.ex(f, *a), self.ex(f, *b));
                let text = |v: &V| matches!(v, V::Prim(P::Str)) || matches!(v, V::Inst(t, _) if Some(*t) == self.w.text);
                if text(&a) || text(&b) {
                    return V::Prim(P::Str);
                }
                match (self.plain(&a), self.plain(&b)) {
                    (Some(a), Some(b)) => self.w.lang.sum(a, b).map_or(V::Unknown, V::Prim),
                    _ => V::Unknown,
                }
            }
            E::Maker(t) => match self.ex(f, *t) {
                V::Static(t) => {
                    let me: Rc<[V]> = (0..self.typ(t).tparams.len()).map(|_| V::Unknown).collect();
                    V::Maker(Rc::new(V::Inst(t, me)))
                }
                v @ V::Array(_) => V::Maker(Rc::new(v)),
                _ => V::Unknown,
            },
            E::Name(name, scope) => {
                let found = self.named(f, *scope, *name, false);
                if found.hits.is_empty() {
                    if let Some(v @ V::Param(..)) = self.find_simple(f, *scope, *name) {
                        return v;
                    }
                    if self.w.lang.extends() {
                        return self.space_named(f, *scope, *name).map_or(V::Unknown, V::Space);
                    }
                    let way = key(&[*name]);
                    return if self.w.ways.contains(&way) { V::Space(way) } else { V::Unknown };
                }
                self.value(&found.hits)
            }
            E::Member(o, name) => {
                let v = self.ex(f, *o);
                if let V::Tuple(vs, ns) = &v {
                    return part_named(vs, ns, *name);
                }
                let found = self.member_on(f, *o, &v, *name);
                if found.hits.is_empty() {
                    if self.w.lang.extends()
                        && let Some(r) = self.added_value(f, *o, *name, &v)
                    {
                        return r;
                    }
                    if let V::Space(s) = v {
                        let deeper = step(s, *name);
                        return if self.w.ways.contains(&deeper) { V::Space(deeper) } else { V::Unknown };
                    }
                    return if let V::Array(_) = v { self.w.lang.number("int").map_or(V::Unknown, V::Prim) } else { V::Unknown };
                }
                self.value(&found.hits)
            }
            E::Handle(o, name) => {
                let v = self.ex(f, *o);
                let found = self.member(&v, *name);
                V::Funs(found.hits.into_iter().filter(|h| matches!(h.what, What::Fun(_))).collect())
            }
            E::Call(..) => {
                let (ways, found) = self.ways(f, e);
                if ways.is_empty() && self.w.lang.extends() {
                    return self.invoked(f, e);
                }
                let picked = self.pick(f, e, ways, found.open);
                let Some(first) = picked.first().map(|w| self.result(f, e, w)) else { return V::Unknown };
                // Which of them is not decided: only what all of them give is known.
                if picked.iter().skip(1).all(|w| self.result(f, e, w) == first) { first } else { V::Unknown }
            }
        }
    }

    /// The type arguments of `new Box<>(..)`, by way of constructor `c`, as far as they are known.
    fn held(&mut self, f: u32, e: Ix, id: Id, a: &Rc<[V]>, c: Option<Id>, args: &[Ix]) -> Rc<[V]> {
        let open = |v: &V| matches!(v, V::Param(Own::W(t), _) if *t == id);
        let mut slots: Vec<Option<V>> = a.iter().map(|v| Some(v.clone()).filter(|v| !open(v))).collect();
        for (c, i, x) in c.iter().flat_map(|c| args.iter().enumerate().map(move |(i, x)| (*c, i, *x))) {
            let (p, x) = (self.param(c, i), self.ex(f, x));
            self.bind(&p, &x, Own::T(id), &mut slots);
        }
        // `List<Foo> l = new ArrayList<>()`
        if slots.iter().any(|s| s.is_none())
            && let Ok(at) = self.w.nom(f).aims.binary_search_by_key(&e, |a| a.0)
            && let V::Inst(t, want) = self.goal(f, self.w.nom(f).aims[at].1)
            && let me = self.myself(id)
            && let Some(mine) = self.as_kind(&me, t)
        {
            for (m, a) in mine.iter().zip(want.iter()) {
                self.bind(m, a, Own::T(id), &mut slots);
            }
        }
        slots.into_iter().map(|s| s.unwrap_or(V::Unknown)).collect()
    }

    /// What is gone through when one goes through `v`.
    fn element(&mut self, v: &V) -> V {
        match v {
            V::Array(e) => (**e).clone(),
            V::Any(vs) => any(vs.iter().map(|v| self.element(v)).collect()),
            V::Prim(P::Str) if self.w.lang.all_objects() => V::Prim(P::Char),
            V::Inst(..) | V::Param(..) => {
                let found = self.w.each.and_then(|t| self.as_kind(v, t)).and_then(|a| a.first().cloned());
                found.unwrap_or_else(|| if self.w.lang.extends() { self.element_more(v) } else { V::Unknown })
            }
            _ => V::Unknown,
        }
    }

    fn var(&mut self, f: u32, v: Ix) -> V {
        if let Some(x) = self.vars.get(&(f, v)) {
            return x.clone();
        }
        let var = &self.w.nom(f).vars[v as usize];
        self.vars.insert((f, v), V::Unknown);
        let x = match (var.ty, var.how, var.init) {
            (Some(t), ..) => self.ty(f, t),
            (None, How::Param(g, i), _) => self.wanted(f, g).map_or(V::Unknown, |w| w.0.get(i as usize).cloned().unwrap_or(V::Unknown)),
            (None, How::Each, Some(e)) => {
                let v = self.ex(f, e);
                self.element(&v)
            }
            (None, How::Plain, Some(e)) => self.ex(f, e),
            _ => V::Unknown,
        };
        self.vars.insert((f, v), x.clone());
        x
    }

    fn value(&mut self, hits: &[Hit]) -> V {
        let funs: Vec<Hit> = hits.iter().filter(|h| matches!(h.what, What::Fun(_))).cloned().collect();
        let mut out = vec![];
        for h in hits {
            match h.what {
                What::Var(v) => {
                    let v = self.var(h.file, v);
                    out.push(self.fill(&v, &h.env));
                }
                What::Type(t) => out.push(V::Static((h.file, t))),
                What::Fun(_) => {}
            }
        }
        if out.is_empty() { V::Funs(funs.into()) } else { out.swap_remove(0) }
    }

    // ── Calls ─────────────────────────────────────────────────────────────

    fn constructors(&mut self, t: Id, args: &Rc<[V]>) -> Vec<Way> {
        let env = self.env_of(t, args);
        let whole = [t];
        let parts = self.w.more.parts(t).unwrap_or(&whole).iter();
        let all =
            parts.flat_map(|t| self.typ(*t).members.iter().filter_map(|m| if let What::Fun(i) = m.what { Some((t.0, i)) } else { None }));
        let mut all: Vec<Way> = all.filter(|f| self.fun(*f).is_new).map(|f| (f, env.clone())).collect();
        // What another file keeps to itself is not meant, if there is anything else.
        let seen = |s: &Self, w: &Way| s.is_part(t) || !s.is_private(w.0);
        if all.iter().any(|w| seen(self, w)) {
            all.retain(|w| seen(self, w));
        }
        all
    }

    /// Everything a call may call, whatever it passes.
    fn ways(&mut self, f: u32, e: Ix) -> (Vec<Way>, Found) {
        let n = self.w.nom(f);
        let found = match &n.exs[e as usize] {
            E::New(t, _) => {
                let V::Inst(t, a) = self.ty(f, *t) else { return (vec![], Found::default()) };
                return (self.constructors(t, &a), Found::default());
            }
            E::Call(c, ..) => match &n.exs[*c as usize] {
                E::Member(o, name) => {
                    let v = self.ex(f, *o);
                    self.member_on(f, *o, &v, *name)
                }
                E::Name(name, scope) => self.named(f, *scope, *name, true),
                // `this(..)` and `super(..)` in a constructor.
                E::This(_) | E::Super(_) => {
                    let V::Inst(t, a) = self.ex(f, *c) else { return (vec![], Found::default()) };
                    return (self.constructors(t, &a), Found::default());
                }
                _ => Found { unknown: true, ..Default::default() },
            },
            _ => Found::default(),
        };
        let ways: Vec<Way> =
            found.hits.iter().filter_map(|h| if let What::Fun(i) = h.what { Some(((h.file, i), h.env.clone())) } else { None }).collect();
        if self.w.lang.extends() {
            return self.ways_added(f, e, ways, found);
        }
        (ways, Found { hits: vec![], ..found })
    }

    /// Those meant by what the call passes. More than one if that is not known well
    /// enough; all of them if none takes that many.
    /// If there may be more to choose from (`open`), only one that does take it.
    fn pick(&mut self, f: u32, e: Ix, ways: Vec<Way>, open: bool) -> Vec<Way> {
        if self.w.lang.extends() {
            return self.pick_more(f, e, ways, open);
        }
        if ways.len() < 2 && !open {
            return ways;
        }
        let (E::Call(_, args, _) | E::New(_, args)) = &self.w.nom(f).exs[e as usize] else { return ways };
        let fits: Vec<Way> = ways.iter().filter(|w| arity(self.fun(w.0), args.len())).cloned().collect();
        if fits.len() < 2 && !open {
            return if fits.is_empty() { ways } else { fits };
        }
        let given: Vec<V> = args.iter().map(|a| self.ex(f, *a)).collect();
        let best = self.closest(&fits, &given);
        if best.is_empty() && !open { fits } else { best }
    }

    fn closest(&mut self, ways: &[Way], given: &[V]) -> Vec<Way> {
        let fits: Vec<&Way> = ways.iter().filter(|w| arity(self.fun(w.0), given.len())).collect();
        let mut can: Vec<(u8, bool, Way)> = vec![];
        for w in fits {
            let fun = self.fun(w.0);
            let was = std::mem::take(&mut self.unsure);
            let whole = !fun.rest || given.len() == fun.params.len();
            let one = if whole { self.takes(w, given, false) } else { None };
            let step = match one {
                Some(s) => Some(s),
                None if fun.rest => self.takes(w, given, true).map(|_| LAST),
                None => None,
            };
            let unsure = std::mem::replace(&mut self.unsure, was);
            can.extend(step.map(|s| (s, unsure, w.clone())));
        }
        // One that surely takes them, and says more than that anything will do.
        if can.iter().any(|c| c.1) {
            let sure: Vec<bool> = can.iter().map(|c| !c.1 && (0..given.len()).all(|i| self.says(&c.2, i, c.0 == LAST))).collect();
            if sure.contains(&true) {
                let mut sure = sure.into_iter();
                can.retain(|_| sure.next() == Some(true));
            }
        }
        let Some(first) = can.iter().map(|c| c.0).min() else { return vec![] };
        can.retain(|c| c.0 == first);
        let can: Vec<Way> = can.into_iter().map(|c| c.2).collect();
        if can.len() < 2 {
            return can;
        }
        let spread = first == LAST;
        let types: Vec<Vec<V>> = can.iter().map(|w| (0..given.len()).map(|i| self.takes_at(w, i, spread)).collect()).collect();
        let closest: Vec<usize> = (0..can.len())
            .filter(|a| (0..can.len()).all(|b| *a == b || (0..given.len()).all(|i| self.closer(&types[*a][i], &types[b][i], &given[i]))))
            .collect();
        // Two may take the very same, one of them from a type the other's is based on.
        let closest = closest.into_iter().map(|i| can[i].clone());
        let best = if self.w.lang.extends() { closest.min_by_key(|w| self.left_out(w, given.len())) } else { closest.into_iter().next() };
        best.map_or(can, |w| vec![w])
    }

    /// Of several functions of one name passed on, the one that suits where it goes.
    fn aimed(&mut self, f: u32, e: Ix, on: &V, hits: Vec<Hit>) -> Vec<Hit> {
        if hits.len() < 2 {
            return hits;
        }
        let aims = &self.w.nom(f).aims;
        let Ok(at) = aims.binary_search_by_key(&e, |a| a.0) else { return hits };
        let Some((params, ret)) = self.aim(f, aims[at].1) else { return hits };
        if self.w.lang.extends() {
            return self.suited(hits, &params, &ret);
        }
        let ways: Vec<Way> =
            hits.iter().filter_map(|h| if let What::Fun(i) = h.what { Some(((h.file, i), h.env.clone())) } else { None }).collect();
        let mut out = self.closest(&ways, &params);
        // `Foo::bar` may take the object as the first thing it is given.
        if let (V::Static(_), [_, rest @ ..]) = (on, &params[..]) {
            let is_static = |w: &Way| self.is_static(w.0);
            out.retain(is_static);
            let on_it: Vec<Way> = ways.iter().filter(|w| !is_static(w)).cloned().collect();
            out.extend(self.closest(&on_it, rest));
        }
        if out.is_empty() {
            return hits;
        }
        out.into_iter().map(|((file, i), env)| Hit { file, what: What::Fun(i), env, private: false }).collect()
    }

    fn is_private(&self, f: Id) -> bool {
        let n = self.w.nom(f.0);
        let ty = n.scopes[n.funs[f.1 as usize].scope as usize].ty;
        ty.is_some_and(|t| n.types[t as usize].members.iter().any(|m| m.private && m.what == What::Fun(f.1)))
    }

    fn is_static(&self, f: Id) -> bool {
        let n = self.w.nom(f.0);
        let ty = n.scopes[n.funs[f.1 as usize].scope as usize].ty;
        ty.is_some_and(|t| n.types[t as usize].members.iter().any(|m| m.is_static && m.what == What::Fun(f.1)))
    }

    /// The type of what goes in place `i` of a call.
    fn takes_at(&mut self, w: &Way, i: usize, spread: bool) -> V {
        let fun = self.fun(w.0);
        let p = self.param(w.0, i);
        let p = if spread && i + 1 >= fun.params.len() { self.one_of(p) } else { p };
        self.fill(&p, &w.1)
    }

    /// Of the type of a parameter that takes any number: what each of them is.
    fn one_of(&mut self, p: V) -> V {
        match &p {
            V::Array(e) => (**e).clone(),
            _ if self.w.lang.extends() => self.element(&p),
            _ => p,
        }
    }

    /// Does it ask for something in place `i`, or take whatever comes?
    fn says(&mut self, w: &Way, i: usize, spread: bool) -> bool {
        let p = self.takes_at(w, i, spread);
        !matches!(self.bound(&p), V::Unknown | V::Param(..)) && !matches!(self.bound(&p), V::Inst(t, _) if Some(t) == self.w.root)
    }

    fn takes(&mut self, w: &Way, given: &[V], spread: bool) -> Option<u8> {
        let mut step = SAME;
        let fun = self.fun(w.0);
        let own = Own::F(w.0);
        // `f(Foo::name, Foo::age)`: what the first gives may be what the second is given.
        let tells = given.len() > 1 && !fun.tparams.is_empty() && given.iter().skip(1).any(|v| matches!(v, V::Funs(_)));
        let mut slots: Vec<Option<V>> = vec![None; if tells { fun.tparams.len() } else { 0 }];
        for (i, v) in given.iter().enumerate() {
            let mut p = self.takes_at(w, i, spread);
            if tells {
                let so_far = slots.iter().enumerate().map(|(i, s)| s.clone().unwrap_or(V::Param(own, i as u32))).collect();
                p = self.fill(&p, &(Rc::new([(own, so_far)]) as Env));
            }
            step = step.max(self.fit(&p, v)?);
            if tells && !matches!(v, V::Lambda(..)) {
                self.bind(&p, v, own, &mut slots);
            }
        }
        Some(step)
    }

    /// Of two types that both take `v`: is `p` the one that says more, or are they the same?
    fn closer(&mut self, p: &V, q: &V, v: &V) -> bool {
        if self.w.lang.extends() {
            let (a, b) = (self.as_given(p, v), self.as_given(q, v));
            if a != *p || b != *q {
                return self.closer(&a, &b, v);
            }
        }
        if p == q {
            return true;
        }
        if *v == V::Unknown {
            return false;
        }
        if let V::Lambda(..) | V::Funs(_) | V::Maker(_) = v
            && let V::Inst(b, _) = q
        {
            if self.as_kind(p, *b).is_some() {
                return true;
            }
            let (Some((x, r)), Some((y, s))) = (self.taken(p), self.taken(q)) else { return false };
            if x.len() != y.len() {
                return false;
            }
            return match (&r, &s) {
                (_, V::Prim(P::Void)) => true,
                (V::Prim(P::Void), _) => false,
                (V::Prim(_), V::Prim(_)) => self.fit(&s, &r) == Some(SAME),
                (V::Prim(_), _) | (_, V::Prim(_)) => {
                    let plain = self.gives(v).is_some_and(|g| matches!(g, V::Prim(x) if x != P::Str));
                    plain == matches!(r, V::Prim(_))
                }
                _ => self.fit(&s, &r) == Some(SAME),
            };
        }
        // Nothing says more than the very type it is.
        if let (V::Inst(a, _), V::Inst(b, _)) = (p, v)
            && a == b
        {
            return true;
        }
        if p == v && *v != V::Unknown {
            return true;
        }
        if matches!(p, V::Unknown) || matches!(q, V::Unknown | V::Out(_)) {
            return false;
        }
        let was = std::mem::take(&mut self.unsure);
        let fit = self.fit(q, p);
        fit == Some(SAME) && !std::mem::replace(&mut self.unsure, was)
    }

    /// What a function passed on gives, as far as that is known.
    fn gives(&mut self, v: &V) -> Option<V> {
        match v {
            V::Lambda(f, l) => {
                let e = *self.fun((*f, *l)).gives.first()?;
                Some(self.ex(*f, e))
            }
            V::Funs(hs) => {
                let [h] = &hs[..] else { return None };
                let What::Fun(i) = h.what else { return None };
                let r = self.fun((h.file, i)).ret?;
                Some(self.ty(h.file, r))
            }
            V::Maker(v) => Some((**v).clone()),
            _ => None,
        }
    }

    /// The declared type of parameter `i`; the last goes on for ever if it takes any number.
    fn param(&mut self, f: Id, i: usize) -> V {
        let fun = self.fun(f);
        let at = if fun.rest { i.min(fun.params.len().saturating_sub(1)) } else { i };
        let Some(v) = fun.params.get(at) else { return V::Unknown };
        self.var(f.0, *v)
    }

    /// Does `v` go where a `p` is wanted: as it is, or only once made an object or
    /// the other way round. What is not known might.
    fn fit(&mut self, p: &V, v: &V) -> Option<u8> {
        if self.w.lang.extends() {
            return self.fit_more(p, v);
        }
        self.fit_as(p, v)
    }

    fn fit_as(&mut self, p: &V, v: &V) -> Option<u8> {
        let root = self.w.root;
        let own = self.w.own as u32;
        let is_root = |t: &Id| Some(*t) == root;
        let yes = |b: bool| b.then_some(SAME);
        match (p, v) {
            (V::Unknown, _) | (_, V::Unknown) => self.maybe(true),
            (V::Prim(P::Void), _) | (_, V::Prim(P::Void)) => None,
            (_, V::Prim(P::Nil)) if matches!(p, V::Out(_)) => Some(SAME),
            (V::Out(a), V::Out(b)) if a != b => self.maybe(true),
            (V::Out(_), V::Lambda(..) | V::Funs(_) | V::Maker(_)) => self.maybe(true),
            (V::Out(_), V::Prim(_) | V::Array(_)) | (V::Prim(_) | V::Array(_), V::Out(_)) => None,
            (V::Out(_), V::Inst(t, _)) => {
                let could = self.w.is_full(*t) && !self.supers(*t).2;
                self.maybe(could)
            }
            (V::Inst(t, _), V::Out(_)) => {
                if is_root(t) {
                    Some(SAME)
                } else {
                    self.maybe(t.0 >= own)
                }
            }
            (_, V::Any(vs)) => {
                let all: Option<Vec<u8>> = vs.iter().map(|v| self.fit(p, v)).collect();
                all.and_then(|a| a.into_iter().max())
            }
            (_, V::All(vs)) => vs.iter().find_map(|v| self.fit(p, v)),
            (V::All(ps), _) => {
                let all: Option<Vec<u8>> = ps.iter().map(|p| self.fit(p, v)).collect();
                all.and_then(|a| a.into_iter().max())
            }
            (V::Prim(P::Str), V::Prim(P::Nil | P::Str)) => Some(SAME),
            (V::Prim(_), V::Prim(P::Nil)) => None,
            (_, V::Prim(P::Nil)) => Some(SAME),
            (V::Prim(a), V::Prim(b)) => yes(self.w.lang.widens(*b, *a)),
            (V::Param(..), V::Prim(x)) if *x != P::Str => {
                let b = self.bound(p);
                if let V::Param(..) = b { Some(BOXED) } else { self.fit(&b, v).map(|_| BOXED) }
            }
            (V::Param(..), _) => {
                if p == v {
                    return Some(SAME);
                }
                let b = self.bound(p);
                match (&b, v) {
                    (V::Param(..) | V::Unknown, _) => Some(SAME),
                    (V::Inst(t, _), _) if is_root(t) => Some(SAME),
                    _ => self.fit(&b, v),
                }
            }
            (V::Prim(P::Str), V::Inst(t, _)) => yes(Some(*t) == self.w.text),
            (V::Inst(t, _), V::Prim(P::Str)) => {
                let text = V::Prim(P::Str);
                yes(is_root(t) || self.as_kind(&text, *t).is_some())
            }
            (V::Inst(t, _), V::Prim(x)) => {
                if is_root(t) {
                    return Some(BOXED);
                }
                let b = self.boxed(*x)?;
                self.as_kind(&V::Inst(b, Rc::from([])), *t).map(|_| BOXED)
            }
            (V::Prim(x), V::Inst(t, _)) => self.unboxed(*t).filter(|b| self.w.lang.widens(*b, *x)).map(|_| BOXED),
            (V::Prim(_), V::Param(..)) => {
                let b = self.bound(v);
                if let V::Param(..) = b { None } else { self.fit(p, &b) }
            }
            (V::Array(a), V::Array(b)) => match (&**a, &**b) {
                (V::Prim(P::Str), _) | (_, V::Prim(P::Str)) => self.fit(a, b),
                (V::Prim(a), V::Prim(b)) => yes(a == b),
                (V::Prim(_), V::Unknown) | (V::Unknown, V::Prim(_)) => Some(SAME),
                (V::Param(..), V::Prim(_)) if self.w.lang.extends() => self.fit(a, b),
                (V::Prim(_), _) | (_, V::Prim(_)) => None,
                _ => self.fit(a, b),
            },
            (V::Inst(t, _), V::Array(_)) => yes(is_root(t) || t.0 >= own && self.name_is(*t, &["Cloneable", "Serializable"])),
            (V::Array(_), _) | (_, V::Array(_)) => None,
            (_, V::Lambda(f, l)) => {
                let (f, l) = (*f, *l);
                let Some((params, ret)) = self.taken(p) else {
                    return yes(matches!(p, V::Inst(t, _) if self.typ(*t).sort == Sort::Interface && !self.supers(*t).1));
                };
                let lam = self.fun((f, l));
                if params.len() != lam.params.len() {
                    return None;
                }
                // Where the parameters say what they are, that has to be it.
                for (p, v) in params.iter().zip(&lam.params) {
                    if let Some(t) = self.w.nom(f).vars[*v as usize].ty {
                        let t = self.ty(f, t);
                        // `Predicate<? extends Throwable>` takes `(IOException e) -> ..` too.
                        let near = !self.w.lang.extends() && self.fit(p, &t).is_some();
                        if !matches!(p, V::Param(..)) && !self.alike_yet(p, &t) && !near {
                            return None;
                        }
                    }
                }
                let void = ret == V::Prim(P::Void);
                if lam.has_body {
                    return yes(lam.throws || void == lam.gives.is_empty());
                }
                if void {
                    return yes(lam.does);
                }
                let e = lam.gives.first().copied().unwrap_or(0);
                yes(self.ex(f, e) != V::Prim(P::Void))
            }
            (_, V::Funs(hs)) => {
                let Some((params, ret)) = self.taken(p) else {
                    return yes(matches!(p, V::Inst(t, _) if self.typ(*t).sort == Sort::Interface && !self.supers(*t).1));
                };
                if hs.is_empty() {
                    return Some(SAME);
                }
                let void = ret == V::Prim(P::Void);
                let mut any = false;
                for h in hs.iter() {
                    let What::Fun(i) = h.what else { continue };
                    let fun = self.fun((h.file, i));
                    let gives = fun.ret.is_none_or(|r| !matches!(self.w.nom(h.file).tys[r as usize], T::Prim(P::Void)));
                    let n = params.len();
                    let on_first = n > 0 && !arity(fun, n) && arity(fun, n - 1);
                    if on_first && self.is_stranger(&params[0], (h.file, i)) {
                        continue;
                    }
                    if let ([_], Some(r), false) = (&hs[..], fun.ret, void) {
                        let r = self.ty(h.file, r);
                        let r = self.fill(&r, &h.env);
                        if !matches!(r, V::Param(..) | V::Prim(P::Void)) && self.fit(&ret, &r).is_none() {
                            continue;
                        }
                    }
                    any |= (arity(fun, n) || on_first) && (void || gives);
                }
                self.loose |= hs.iter().any(|h| !self.w.is_full((h.file, 0)));
                yes(any)
            }
            (V::Inst(t, _), V::Maker(_)) => yes(self.typ(*t).sort == Sort::Interface),
            (V::Inst(t, _), V::Param(..) | V::Inst(..)) => {
                if is_root(t) || self.as_kind(v, *t).is_some() {
                    return Some(SAME);
                }
                let V::Inst(u, _) = self.bound(v) else { return Some(SAME) };
                self.loose |= self.supers(u).0.iter().any(|s| !self.w.is_full(s.0) && Some(s.0) != root && self.may_be(s.0, *t));
                // Of the library, what is written down says what it is.
                let could = self.w.is_full(u) && !self.supers(u).2;
                self.maybe(could)
            }
            _ => Some(SAME),
        }
    }

    /// `Foo::bar`, given this as its object: is that surely no `Foo`?
    fn is_stranger(&mut self, v: &V, f: Id) -> bool {
        let Some(t) = self.w.nom(f.0).scopes[self.fun(f).scope as usize].ty else { return false };
        match v {
            V::Inst(u, _) if Some(*u) != self.w.root => self.supers(*u).2 && self.as_kind(v, (f.0, t)).is_none(),
            V::Prim(P::Str) => self.as_kind(v, (f.0, t)).is_none(),
            _ => false,
        }
    }

    /// It goes there for all that is known.
    fn maybe(&mut self, could: bool) -> Option<u8> {
        self.unsure |= could;
        could.then_some(SAME)
    }

    fn name_is(&self, t: Id, names: &[&str]) -> bool {
        // In C# it is always one of .NET that is asked for.
        !(self.w.lang.extends() && (t.0 as usize) < self.w.own)
            && self.typ(t).def.is_some_and(|d| names.contains(&&*self.w.files[t.0 as usize].facts.defs[d as usize].name))
    }

    /// Library class `n` that every file sees.
    fn known(&self, n: &str) -> Option<Id> {
        self.w.known(n)
    }

    /// The class of the objects that stand for a plain value.
    fn boxed(&self, p: P) -> Option<Id> {
        self.w.boxes.iter().find(|b| b.0 == p).map(|b| b.1)
    }

    /// The plain value `v` is or stands for.
    fn plain(&self, v: &V) -> Option<P> {
        match v {
            V::Prim(p) => Some(*p),
            V::Inst(t, _) => self.unboxed(*t),
            _ => None,
        }
    }

    /// `Integer`: the plain value it stands for.
    fn unboxed(&self, t: Id) -> Option<P> {
        self.w.boxes.iter().find(|b| b.1 == t).map(|b| b.0)
    }

    /// Of an interface a function can stand for: what that takes and gives.
    fn single(&mut self, t: Id, args: &Rc<[V]>) -> Option<(Vec<V>, V)> {
        if self.w.lang.extends() && !self.typ(t).delegate {
            // `Expression<Func<..>>` is written as the function is.
            return if self.name_is(t, &["Expression"]) { self.taken(args.first()?) } else { None };
        }
        if self.typ(t).sort != Sort::Interface {
            return None;
        }
        let all = self.unwritten(t, args);
        let (f, env) = all.first()?.clone();
        if all.iter().any(|g| self.fun(g.0).name != self.fun(f).name) {
            return None;
        }
        let params = (0..self.fun(f).params.len()).map(|i| self.param(f, i)).collect::<Vec<_>>();
        let ret = self.fun(f).ret.map_or(V::Unknown, |r| self.ty(f.0, r));
        Some((params.iter().map(|p| self.fill(p, &env)).collect(), self.fill(&ret, &env)))
    }

    /// The methods of an interface that whoever stands for it has to write.
    fn unwritten(&mut self, t: Id, args: &Rc<[V]>) -> Vec<Way> {
        let env = self.env_of(t, args);
        let supers = self.supers(t);
        let mut out: Vec<Way> = vec![];
        for (s, a) in supers.0.iter().filter(|s| Some(s.0) != self.w.root) {
            for m in self.typ(*s).members.iter().filter(|m| !m.is_static) {
                let What::Fun(i) = m.what else { continue };
                let fun = self.fun((s.0, i));
                let on_any = self.w.root.is_some_and(|r| self.typ(r).members.iter().any(|x| x.name == m.name));
                if fun.has_body || on_any {
                    continue;
                }
                // Another it is based on, or itself, may have a body for it.
                let given = supers.0.iter().filter(|o| o.0 != *s).any(|(o, _)| {
                    self.typ(*o).members.iter().any(|x| {
                        matches!(x.what, What::Fun(j) if x.name == m.name && {
                            let g = self.fun((o.0, j));
                            g.has_body && g.params.len() == fun.params.len()
                        })
                    })
                });
                if !given {
                    out.push(((s.0, i), self.env_of(*s, &a.iter().map(|v| self.fill(v, &env)).collect())));
                }
            }
        }
        out
    }

    /// What a value wanted here takes and gives, if it is a function.
    fn taken(&mut self, v: &V) -> Option<(Vec<V>, V)> {
        match v {
            V::Inst(t, a) => self.single(*t, a),
            V::Fn(f, t, env) => {
                let T::Fn(ps, r) = &self.w.nom(*f).tys[*t as usize] else { return None };
                let ps: Vec<V> = ps.iter().map(|p| self.ty(*f, *p)).collect();
                let r = r.map_or(V::Prim(P::Void), |r| self.ty(*f, r));
                Some((ps.iter().map(|p| self.fill(p, env)).collect(), self.fill(&r, env)))
            }
            V::Any(vs) => vs.iter().find_map(|v| self.taken(v)),
            _ => None,
        }
    }

    /// What lambda `g` is to take and give where it stands.
    fn wanted(&mut self, f: u32, g: Ix) -> Option<(Vec<V>, V)> {
        if let Some(Wanted::Arg(e, i)) = self.fun((f, g)).wanted
            && self.w.lang.extends()
        {
            return self.given_to(f, e, i);
        }
        self.aim(f, self.fun((f, g)).wanted?)
    }

    fn aim(&mut self, f: u32, aim: Wanted) -> Option<(Vec<V>, V)> {
        let v = self.goal(f, aim);
        self.taken(&v)
    }

    /// The type wanted where something goes.
    fn goal(&mut self, f: u32, aim: Wanted) -> V {
        self.steps += 1;
        if self.depth >= MAX_DEPTH || self.steps >= MAX_STEPS {
            return V::Unknown;
        }
        self.depth += 1;
        let v = match aim {
            Wanted::Ty(t) => self.ty(f, t),
            Wanted::Ret(o) => {
                let v = self.fun((f, o)).ret.map_or(V::Unknown, |r| self.ty(f, r));
                if self.fun((f, o)).is_async { self.awaited(&v) } else { v }
            }
            Wanted::Like(e) => self.ex(f, e),
            Wanted::Arg(e, i) => {
                let (ways, found) = self.ways(f, e);
                match self.pick(f, e, ways, found.open).first().cloned() {
                    Some(w) => {
                        let mut env = self.told(f, e, &w, i as usize);
                        if let E::New(_, args) = &self.w.nom(f).exs[e as usize]
                            && let [(Own::T(id), a), ..] = &w.1[..]
                            && is_open(*id, a)
                        {
                            let exs = &self.w.nom(f).exs;
                            let plain: Vec<Ix> = args.iter().map(|x| if let E::Lambda(_) = exs[*x as usize] { 0 } else { *x }).collect();
                            env = Rc::new([(Own::T(*id), self.held(f, e, *id, a, Some(w.0), &plain))]);
                        }
                        let i = self.place(f, e, w.0, i as usize);
                        let p = self.param(w.0, i);
                        let fun = self.fun(w.0);
                        let p = if fun.rest && i + 1 >= fun.params.len() { self.one_of(p) } else { p };
                        self.fill(&p, &env)
                    }
                    None if self.w.lang.extends() => self.goal_held(f, e, i),
                    None => V::Unknown,
                }
            }
        };
        self.depth -= 1;
        v
    }

    /// What the type parameters of a called function are, going by its arguments before `upto`
    /// and those after it that are no functions.
    fn told(&mut self, f: u32, e: Ix, way: &Way, upto: usize) -> Env {
        let (id, env) = way;
        let fun = self.fun(*id);
        let own = Own::F((id.0, fun.same.unwrap_or(id.1)));
        if fun.tparams.is_empty() {
            return env.clone();
        }
        let (args, targs): (&[Ix], &[Ix]) = match &self.w.nom(f).exs[e as usize] {
            E::Call(_, a, t) => (a, t),
            E::New(_, a) => (a, &[]),
            _ => (&[], &[]),
        };
        let mut slots: Vec<Option<V>> = vec![None; fun.tparams.len()];
        for (s, t) in slots.iter_mut().zip(targs) {
            *s = Some(self.ty(f, *t));
        }
        let exs = &self.w.nom(f).exs;
        if let Some(on) = fun.on
            && let Some(v) = self.receiver(f, e)
        {
            let on = self.ty(id.0, on);
            self.bind(&on, &v, own, &mut slots);
        }
        let is_fn = |a: &Ix| matches!(exs[*a as usize], E::Lambda(_) | E::Handle(..));
        for late in [false, true] {
            for (i, a) in args.iter().enumerate().filter(|(i, a)| is_fn(a) == late && (!late || *i < upto)) {
                if i >= fun.params.len() && !fun.rest {
                    break;
                }
                let i = self.place(f, e, *id, i);
                let p = self.param(*id, i);
                let p = self.fill(&p, env);
                let v = self.ex(f, *a);
                let p = match (p, &v) {
                    (V::Array(e), v) if fun.rest && i + 1 >= fun.params.len() && !matches!(v, V::Array(_)) => (*e).clone(),
                    (p, V::Unknown) => p,
                    (p, _) if fun.rest && i + 1 >= fun.params.len() && self.w.lang.extends() && self.fit(&p, &v).is_none() => {
                        self.one_of(p)
                    }
                    (p, _) => p,
                };
                // What was learned so far says what the function is given.
                let so_far: Env =
                    Rc::new([(own, slots.iter().enumerate().map(|(i, s)| s.clone().unwrap_or(V::Param(own, i as u32))).collect())]);
                // One more of the same: it may be another kind of thing than the ones before.
                let more = fun.rest && i >= fun.params.len();
                let p = if more { p } else { self.fill(&p, &so_far) };
                self.bind(&p, &v, own, &mut slots);
            }
        }
        // `Comparator<Foo> c = comparing(x -> ..)`: the place it goes to says the rest.
        if !self.w.lang.extends()
            && slots.iter().any(|s| s.is_none())
            && let Some(ret) = fun.ret
            && let Ok(at) = self.w.nom(f).aims.binary_search_by_key(&e, |a| a.0)
        {
            let want = self.goal(f, self.w.nom(f).aims[at].1);
            let ret = self.ty(id.0, ret);
            if let V::Inst(t, args) = &want
                && let Some(mine) = self.as_kind(&ret, *t)
            {
                for (m, a) in mine.iter().zip(args.iter()) {
                    self.bind(m, a, own, &mut slots);
                }
            } else if let V::Param(..) = ret {
                self.bind(&ret, &want, own, &mut slots);
            }
        }
        let mut all: Vec<(Own, Rc<[V]>)> = env.to_vec();
        all.push((own, slots.into_iter().map(|s| s.unwrap_or(V::Unknown)).collect()));
        all.into()
    }

    /// Finds what `own`'s parameters in `p` are, from the value `v` given for it.
    fn bind(&mut self, p: &V, v: &V, own: Own, slots: &mut [Option<V>]) {
        match (p, v) {
            (_, V::Unknown) => {}
            (V::Inst(_, a), _) if self.is_soft(p) && !self.is_soft(v) => self.bind(&a[0], v, own, slots),
            (V::Param(o, i), _) if *o == own && p != v => {
                let s = &mut slots[*i as usize];
                if self.w.lang.extends() {
                    return self.learn(s, v);
                }
                if matches!(v, V::Prim(P::Nil | P::Void)) {
                    return;
                }
                let v = match v {
                    V::Prim(_) if self.w.lang.all_objects() => v.clone(),
                    V::Prim(p) => self.boxed(*p).map_or(v.clone(), |b| V::Inst(b, Rc::from([]))),
                    _ => v.clone(),
                };
                match s {
                    None => *s = Some(v),
                    // Of two kinds of a thing, that both are.
                    Some(was) if *was != v => {
                        if let (V::Inst(a, _), V::Inst(b, _)) = (&*was, &v)
                            && a != b
                            && self.as_kind(was, *b).is_some()
                        {
                            *s = Some(v);
                        } else if self.as_much(was, &v) {
                            *s = Some(V::Unknown);
                        }
                    }
                    _ => {}
                }
            }
            (V::Array(a), V::Array(b)) => self.bind(a, b, own, slots),
            // What is in a row goes where a part of one is wanted.
            (V::Inst(t, a), V::Array(b)) if self.w.lang.extends() && self.name_is(*t, &["Span", "ReadOnlySpan"]) => {
                self.bind(&a[0], b, own, slots);
            }
            (V::Inst(t, a), V::Prim(P::Str)) if self.w.lang.extends() && self.name_is(*t, &["ReadOnlySpan"]) => {
                self.bind(&a[0], &V::Prim(P::Char), own, slots);
            }
            (V::Tuple(a, _), V::Tuple(b, _)) => a.iter().zip(b.iter()).for_each(|(a, b)| self.bind(a, b, own, slots)),
            (V::Inst(..) | V::Fn(..), V::Lambda(f, l)) => {
                let Some((_, ret)) = self.taken(p) else { return };
                if matches!(ret, V::Prim(_)) {
                    return;
                }
                let gives = &self.fun((*f, *l)).gives;
                let lam = self.fun((*f, *l));
                // `async () => { .. }` that gives nothing still gives something to wait for.
                if lam.is_async
                    && lam.has_body
                    && gives.is_empty()
                    && self.w.lang.extends()
                    && let Some(t) = self.known("Task")
                {
                    return self.bind(&ret, &V::Inst(t, Rc::from([])), own, slots);
                }
                let vs: Vec<V> = gives.iter().map(|g| self.ex(*f, *g)).collect();
                let r = any(vs);
                let r = if self.fun((*f, *l)).is_async { self.awaitable(&ret, r) } else { r };
                self.bind(&ret, &r, own, slots);
            }
            (V::Inst(..) | V::Fn(..), V::Maker(made)) => {
                if let Some((_, ret)) = self.taken(p) {
                    self.bind(&ret, made, own, slots);
                }
            }
            (V::Inst(..) | V::Fn(..), V::Funs(hs)) => {
                let Some((_, ret)) = self.taken(p) else { return };
                let mut all = vec![];
                for h in hs.iter() {
                    let What::Fun(i) = h.what else { continue };
                    let fun = self.fun((h.file, i));
                    let r = fun.ret.map_or(V::Unknown, |r| self.ty(h.file, r));
                    all.push(self.fill(&r, &h.env));
                }
                let r = any(all);
                self.bind(&ret, &r, own, slots);
            }
            (V::Inst(t, a), _) if !a.is_empty() => {
                if let Some(b) = self.as_kind(v, *t) {
                    for (a, b) in a.iter().zip(b.iter()) {
                        self.bind(a, b, own, slots);
                    }
                }
            }
            _ => {}
        }
    }

    /// Are these two things of which neither is a kind of the other?
    fn as_much(&mut self, a: &V, b: &V) -> bool {
        match (a, b) {
            (V::Inst(a, _), V::Prim(P::Str)) => self.as_kind(b, *a).is_none(),
            (_, V::Inst(b, _)) => {
                self.as_kind(a, *b).is_none() && !matches!(a, V::Inst(a, _) if self.as_kind(&V::Inst(*b, Rc::from([])), *a).is_some())
            }
            _ => false,
        }
    }

    /// What the call gives when it goes this way.
    fn result(&mut self, f: u32, e: Ix, w: &Way) -> V {
        let fun = self.fun(w.0);
        let env = self.told(f, e, w, usize::MAX);
        let r = match fun.ret {
            Some(r) => self.ty(w.0.0, r),
            None => any(fun.gives.iter().map(|g| self.ex(w.0.0, *g)).collect()),
        };
        self.fill(&r, &env)
    }
}

/// `x.Item1`, or by the name it was given.
fn part_named(vs: &[V], ns: &[Name], n: Name) -> V {
    let by_place = |i: usize| name(&format!("Item{}", i + 1)) == n;
    (0..vs.len()).find(|i| ns.get(*i) == Some(&n) || by_place(*i)).map_or(V::Unknown, |i| vs[i].clone())
}

/// `new Box<>(x)` or `new Box(x)`: it is not said what the type parameters of `t` are.
fn is_open(t: Id, args: &[V]) -> bool {
    args.iter().any(|v| matches!(v, V::Param(Own::W(o), _) if *o == t))
}

/// Can it be called with `n` arguments?
/// `1 or 3 to 4`
fn counts(takes: Vec<(u32, Option<u32>)>) -> String {
    let say = |(a, b): (u32, Option<u32>)| match b {
        None => format!("{a} or more"),
        Some(b) if a == b => a.to_string(),
        Some(b) => format!("{a} to {b}"),
    };
    let mut said: Vec<String> = takes.into_iter().map(say).collect();
    said.sort_unstable();
    said.dedup();
    said.join(" or ")
}

fn arity(f: &Fun, n: usize) -> bool {
    n >= f.required as usize && (f.rest || n <= f.params.len())
}

fn any(vs: Vec<V>) -> V {
    let mut out: Vec<V> = vec![];
    for v in vs {
        if !out.contains(&v) && v != V::Prim(P::Nil) {
            out.push(v);
        }
    }
    match out.len() {
        0 => V::Unknown,
        1 => out.swap_remove(0),
        _ => V::Any(out.into()),
    }
}
