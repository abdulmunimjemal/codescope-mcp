//! What the names in PHP code mean. A member is said to be missing only when every class
//! it could come from is known in full and none of them answers to unknown names.

use super::*;
use crate::link::{Edge, File, Gid, Lack, Links, Misfit};
use rayon::prelude::*;
use std::rc::Rc;

/// A class or function: its file and its number there.
type Id = (u32, Ix);

#[derive(Debug, Clone, PartialEq)]
enum V {
    Unknown,
    /// Nothing ever gets here.
    Never,
    /// Not an object.
    Plain,
    Array(Rc<V>),
    Inst(Id, Rc<[V]>),
    /// The class itself, or its name in a text.
    Static(Id, Rc<[V]>),
    Any(Rc<[V]>),
    All(Rc<[V]>),
    Closure(Id),
    /// A function that gives this.
    Fn(Rc<V>),
    /// It may have more members than its class says.
    Loose(Rc<V>),
    /// Most likely this. What it lacks is told only where it had it before.
    Soft(Rc<V>),
}

/// What templates stand for.
type Env = Rc<[(Name, V)]>;
/// The classes a class is made from, itself first, with what `@extends` says of each; and
/// whether all of them are known.
type Kin = (Vec<(Id, Rc<[V]>)>, bool);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Want {
    Method,
    Prop,
    SProp,
    Const,
}

/// A member: the class it is declared in, and its number among that class's.
#[derive(Debug, Clone)]
struct Hit {
    class: Id,
    at: usize,
    /// What a trait's method was made by `as`.
    seen: Option<Seen>,
}

#[derive(Default, Debug)]
struct Found {
    hits: Vec<Hit>,
    unknown: bool,
    absent: bool,
    /// Not there, though a class made from this one has it.
    below: bool,
    /// What it is asked of is not sure.
    soft: bool,
}

struct World<'g> {
    files: &'g [File],
    own: usize,
    classes: FxHashMap<u64, Vec<Id>>,
    funs: FxHashMap<u64, Vec<Id>>,
    consts: FxHashMap<u64, Vec<(u32, u32)>>,
    asked: FxHashSet<u64>,
    aliases: FxHashMap<u64, u64>,
    stored: FxHashSet<Name>,
    spaces: FxHashSet<u64>,
    unit: Option<&'g Unit>,
    /// Class -> those made from it directly.
    below: FxHashMap<Id, Vec<Id>>,
    /// Constants appear while it runs.
    open: bool,
    /// Classes get other names while it runs.
    renames: bool,
    /// Names of all methods there are.
    methods: FxHashSet<Name>,
    /// Of methods that write to what they are given.
    givers: FxHashSet<Name>,
    /// And those in a package of which not all was read, by the file that is asked about.
    near: std::sync::Mutex<FxHashMap<u32, std::sync::Arc<FxHashSet<Name>>>>,
    /// The project lives in something bigger that is not here, such as WordPress: names from
    /// outside of these kinds are often not found.
    strange: [bool; 3],
    /// Parts of the project's namespace are in packages of their own.
    split: bool,
}

fn php(f: &File) -> Option<&Php> {
    f.facts.php.as_deref()
}

/// These answer to the names of what they stand in for.
const MOCKS: [Name; 6] = [
    name("mockery\\legacymockinterface"),
    name("mockery\\mockinterface"),
    name("phpunit\\framework\\mockobject\\stub"),
    name("phpunit\\framework\\mockobject\\mockobject"),
    name("phpunit_framework_mockobject_mockobject"),
    name("prophecy\\prophecy\\objectprophecy"),
];

const DYNAMIC: [Name; 8] = [
    name("stdclass"),
    name("simplexmlelement"),
    name("simplexmliterator"),
    name("variant"),
    name("com"),
    name("arrayobject"),
    name("arrayiterator"),
    name("pdorow"),
];

/// What these are asked they ask of what they go through.
const FORWARDS: [Name; 2] = [name("iteratoriterator"), name("recursiveiteratoriterator")];

impl<'g> World<'g> {
    fn new(files: &'g [File], own: usize) -> Self {
        let mut w = World {
            files,
            own,
            classes: FxHashMap::default(),
            funs: FxHashMap::default(),
            consts: FxHashMap::default(),
            asked: FxHashSet::default(),
            aliases: FxHashMap::default(),
            stored: FxHashSet::default(),
            spaces: FxHashSet::default(),
            unit: None,
            below: FxHashMap::default(),
            open: false,
            renames: false,
            methods: FxHashSet::default(),
            near: Default::default(),
            givers: ["scan", "sscan", "hscan", "zscan", "bind", "exec", "match", "matchall", "fetch", "read"]
                .iter()
                .map(|n| name(n))
                .collect(),
            strange: [false; 3],
            split: false,
        };
        let all = || files.iter().enumerate().filter_map(|(i, f)| Some((i as u32, php(f)?)));
        for (i, n) in all() {
            for (t, c) in n.classes.iter().enumerate() {
                w.classes.entry(c.key).or_default().push((i, t as u32));
            }
            for &t in &n.top {
                w.funs.entry(n.funs[t as usize].key).or_default().push((i, t));
            }
            for (t, c) in n.consts.iter().enumerate() {
                w.consts.entry(c.0).or_default().push((i, t as u32));
            }
            w.aliases.extend(n.aliases.iter().map(|(old, new)| (*new, *old)));
            if (i as usize) < own {
                w.asked.extend(&n.asked);
                w.stored.extend(&n.stored);
                w.spaces.extend(&n.spaces);
            }
            w.open |= n.open;
            w.renames |= n.renames;
            let writes = |m: &&Method| n.funs[m.fun as usize].params.iter().any(|p| p.by_ref);
            w.givers.extend(n.classes.iter().flat_map(|c| &c.methods).filter(writes).map(|m| m.name));
            w.methods.extend(n.classes.iter().flat_map(|c| &c.methods).map(|m| m.name));
            w.unit = w.unit.or(n.unit.as_ref());
        }
        for (i, n) in all() {
            for (t, c) in n.classes.iter().enumerate() {
                for b in c.extends.iter().chain(&c.implements).chain(&c.traits) {
                    if let Some(up) = w.class(i, b.key) {
                        w.below.entry(up).or_default().push((i, t as u32));
                    }
                }
            }
        }
        let mut lost: [FxHashMap<u64, FxHashSet<u32>>; 3] = Default::default();
        let mut apart: FxHashSet<u64> = FxHashSet::default();
        for (i, n) in all().take_while(|f| (f.0 as usize) < own) {
            let mut gone: Vec<u64> = vec![];
            let mut missed = |k: u64| {
                let space = n.names.get(&k).and_then(|n| n.rsplit_once('\\')).map(|s| name(&s.0.to_ascii_lowercase()));
                if space.is_some_and(|s| !w.spaces.contains(&s)) && w.class(i, k).is_none() && !w.asked.contains(&k) && w.of_ours(n, k) {
                    apart.insert(k);
                }
                if w.class(i, k).is_none() && !w.asked.contains(&k) && !n.names.get(&k).is_some_and(|n| n.contains('\\')) {
                    gone.push(k);
                }
            };
            for r in &n.refs {
                match *r {
                    R::Fun(a, b, _) if w.fun(i, a, b).is_none() && !w.asked.contains(&b) => _ = lost[0].entry(b).or_default().insert(i),
                    R::Const(a, b) if w.constant(i, a, b).is_none() && !w.asked.contains(&b) => _ = lost[1].entry(b).or_default().insert(i),
                    R::Class(k, Sure::Yes) => missed(k),
                    R::New(e, _) => {
                        if let E::Class(k) = n.exs[e as usize] {
                            missed(k)
                        }
                    }
                    _ => {}
                }
            }
            for k in gone {
                lost[2].entry(k).or_default().insert(i);
            }
        }
        // Many of them, or the same in many files.
        w.strange = lost.map(|l| l.len() > 5 || l.values().any(|files| files.len() > 2));
        w.split = apart.len() > 3;
        w
    }

    /// Is the name below one that `composer.json` says is of this project?
    fn of_ours(&self, n: &Php, k: u64) -> bool {
        let low = n.names.get(&k).map(|n| n.to_ascii_lowercase()).unwrap_or_default();
        self.unit.is_some_and(|u| u.ours.iter().any(|p| !p.is_empty() && low.starts_with(p.as_str())))
    }

    fn nom(&self, f: u32) -> &'g Php {
        php(&self.files[f as usize]).expect("a file of this kind")
    }

    fn def(&self, c: Id) -> &'g Class {
        &self.nom(c.0).classes[c.1 as usize]
    }

    fn fun_at(&self, f: Id) -> &'g Fun {
        &self.nom(f.0).funs[f.1 as usize]
    }

    /// Of several declarations of one name, that nearest to `f`, and ours before others.
    fn nearest(&self, f: u32, all: &[Id]) -> Option<Id> {
        if all.len() < 2 {
            return all.first().copied();
        }
        let me = &self.files[f as usize].path;
        let shared = |i: &Id| self.files[i.0 as usize].path.bytes().zip(me.bytes()).take_while(|(a, b)| a == b).count();
        all.iter().max_by_key(|i| ((i.0 as usize) < self.own, i.0 == f, shared(i), std::cmp::Reverse(**i))).copied()
    }

    fn class(&self, f: u32, k: u64) -> Option<Id> {
        if let Some(c) = self.classes.get(&k) {
            return self.nearest(f, c);
        }
        let to = self.aliases.get(&k)?;
        self.nearest(f, self.classes.get(to)?)
    }

    fn fun(&self, f: u32, a: u64, b: u64) -> Option<Id> {
        self.funs.get(&a).or_else(|| self.funs.get(&b)).and_then(|l| self.nearest(f, l))
    }

    fn constant(&self, f: u32, a: u64, b: u64) -> Option<Id> {
        self.consts.get(&a).or_else(|| self.consts.get(&b)).and_then(|l| self.nearest(f, l))
    }

    fn gid(&self, file: u32, def: Option<DefIx>) -> Option<Gid> {
        def.filter(|_| (file as usize) < self.own).map(|def| Gid { file, def })
    }

    /// The same, also of a library.
    fn any_gid(&self, file: u32, def: Option<DefIx>) -> Option<Gid> {
        def.map(|def| Gid { file, def })
    }

    /// PHP's own, which takes no argument too many.
    fn is_php(&self, file: u32) -> bool {
        self.files[file as usize].path == "PHP"
    }

    /// Does a class of the package that file `f` is of have such a method?
    fn is_near(&self, f: u32, n: Name) -> bool {
        let Some(root) = self.unit.map(|u| &u.root).filter(|_| (f as usize) >= self.own && !self.is_php(f)) else { return false };
        let kept = self.near.lock().expect("near").get(&f).cloned();
        let all = kept.unwrap_or_else(|| {
            let all = std::sync::Arc::new(composer::methods_near(root, &self.files[f as usize].path));
            self.near.lock().expect("near").insert(f, all.clone());
            all
        });
        all.contains(&n)
    }

    /// Is it of a package of which the code may want another version than the one installed?
    fn several(&self, f: u32, k: u64) -> bool {
        let Some(n) = self.nom(f).names.get(&k).map(|n| n.to_ascii_lowercase()) else { return false };
        self.unit.is_some_and(|u| u.several.iter().any(|p| n.starts_with(p.as_str())))
    }

    /// Is it certain that no such class is anywhere?
    fn no_class(&self, f: u32, k: u64) -> bool {
        if self.asked.contains(&k) || self.aliases.contains_key(&k) || self.classes.contains_key(&k) {
            return false;
        }
        let Some(whole) = self.nom(f).names.get(&k) else { return false };
        if self.several(f, k) {
            return false;
        }
        let low = whole.to_ascii_lowercase();
        let all_here = self.unit.is_none_or(|u| u.whole(&self.files[f as usize].path));
        let Some((space, _)) = low.rsplit_once('\\') else {
            return all_here && !self.strange[2] && !self.renames;
        };
        let longest = |of: &[String]| of.iter().filter(|p| low.starts_with(p.as_str())).map(|p| p.len()).max();
        let (ours, theirs) = self.unit.map_or((None, None), |u| (longest(&u.ours), longest(&u.theirs)));
        let here = self.spaces.contains(&name(space));
        match (ours.filter(|n| *n > 0), theirs) {
            (Some(_), _) if self.split && !here => false,
            // `App\Foo` may be of a package that is not installed, unless some of `App` is ours.
            (Some(_), _) if !all_here => here,
            (Some(a), Some(b)) => a >= b,
            (Some(_), None) => true,
            // A package that is not installed may have a namespace in that of another.
            (None, Some(_)) => all_here && self.unit.is_some_and(|u| u.gone.contains(&k)),
            // Something else than Composer finds the classes.
            (None, None) => here && all_here && self.unit.is_none_or(|u| u.ours.is_empty()),
        }
    }

    fn no_fun(&self, a: u64, b: u64, f: u32) -> bool {
        // `Foo\bar()` of a namespace that is not ours.
        let far =
            a == b && self.nom(f).names.get(&a).and_then(|n| n.rsplit_once('\\')).is_some_and(|(s, _)| !self.spaces.contains(&key(s)));
        !far && !self.several(f, a)
            && !self.asked.contains(&a)
            && !self.asked.contains(&b)
            && self.unit.is_none_or(|u| u.whole(&self.files[f as usize].path))
            && !self.strange[0]
    }

    fn no_const(&self, a: u64, b: u64, f: u32) -> bool {
        let far =
            a == b && self.nom(f).names.get(&a).and_then(|n| n.rsplit_once('\\')).is_some_and(|(s, _)| !self.spaces.contains(&key(s)));
        !far && !self.several(f, a)
            && !self.open
            && !self.asked.contains(&a)
            && !self.asked.contains(&b)
            && self.unit.is_none_or(|u| u.whole(&self.files[f as usize].path))
            && !self.strange[1]
    }
}

/// Adds what the PHP files refer to.
pub fn link(files: &[File], own: usize, out: &mut Links) {
    let mine: Vec<u32> = (0..own as u32).filter(|f| php(&files[*f as usize]).is_some()).collect();
    if mine.is_empty() {
        return;
    }
    let w = World::new(files, own);
    let parts: Vec<Links> = mine
        .par_iter()
        .map(|f| {
            let mut l = Links::default();
            let work = || Eval::new(&w).file(*f, &mut l);
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).is_err() {
                l.failed.push(*f);
            }
            // What tests read as a sample may name what is nowhere.
            let path = &files[*f as usize].path;
            let sample = |d: &str| matches!(d.to_ascii_lowercase().as_str(), "fixtures" | "_fixtures" | "fixture" | "_files" | "stubs");
            if crate::extract::is_test_path(path) && path.split('/').any(sample) {
                l.inherited.append(&mut l.undeclared);
            }
            l
        })
        .collect();
    for p in parts {
        out.edges.extend(p.edges);
        out.possible.extend(p.possible);
        out.absent.extend(p.absent);
        out.undeclared.extend(p.undeclared);
        out.inherited.extend(p.inherited);
        out.doubtful.extend(p.doubtful);
        out.misfits.extend(p.misfits);
        out.doubts.extend(p.doubts);
        out.strays.extend(p.strays);
        out.lacking.extend(p.lacking);
        out.overrides.extend(p.overrides);
        out.outward.extend(p.outward);
        out.failed.extend(p.failed);
        out.limited += p.limited;
    }
}

/// What the engine believes about every reference on a line. For debugging.
pub fn explain(files: &[File], own: usize, f: u32, line: u32) -> String {
    use std::fmt::Write;
    let Some(n) = php(&files[f as usize]) else { return String::new() };
    let w = World::new(files, own);
    let mut ev = Eval::new(&w);
    ev.f = f;
    let mut out = String::new();
    for r in files[f as usize].facts.refs.iter().filter(|r| r.line == line) {
        let Target::Nom(i, _) = r.target else { continue };
        ev.steps = 0;
        let what = n.refs[i as usize];
        let _ = writeln!(out, "{:?} @{} {what:?}", r.kind, r.pos);
        let on = match what {
            R::Method(o, m, _) | R::ByName(o, m) => Some((o, m, Want::Method)),
            R::SMethod(o, m, _) => Some((o, m, Want::Method)),
            R::Prop(o, m) | R::Set(o, m) => Some((o, m, Want::Prop)),
            R::SProp(o, m) => Some((o, m, Want::SProp)),
            R::CConst(o, m) => Some((o, m, Want::Const)),
            _ => None,
        };
        if let Some((o, m, want)) = on {
            let v = ev.ex(f, o);
            let found = ev.member(&v, want, m);
            let _ = writeln!(
                out,
                "   on {:?} = {}\n   {} hits unknown={} absent={} below={}",
                n.exs[o as usize],
                ev.show(&v),
                found.hits.len(),
                found.unknown,
                found.absent,
                found.below
            );
        }
    }
    out
}

const MAX_DEPTH: u32 = 120;
const MAX_STEPS: u32 = 40_000;

struct Eval<'w, 'g> {
    w: &'w World<'g>,
    memo: FxHashMap<Id, V>,
    kin: FxHashMap<Id, Rc<Kin>>,
    found: FxHashMap<(Id, Want, Name), Option<Hit>>,
    /// What is being worked out now, and the outermost of these that was asked for again.
    busy: Vec<Id>,
    low: usize,
    depth: u32,
    steps: u32,
    f: u32,
    none: Rc<[V]>,
}

/// Asked by `::`, where a text is the name of some class.
fn by_name(v: V) -> V {
    match v {
        V::Plain => V::Unknown,
        V::Any(vs) if vs.contains(&V::Plain) => V::Unknown,
        v => v,
    }
}

/// The same, but not sure.
fn soft(v: V) -> V {
    match v {
        V::Array(v) => V::Array(Rc::new(soft((*v).clone()))),
        V::Any(vs) => V::Any(vs.iter().map(|v| soft(v.clone())).collect()),
        v @ (V::Unknown | V::Never | V::Plain | V::Loose(_) | V::Soft(_) | V::Fn(_)) => v,
        v => V::Soft(Rc::new(v)),
    }
}

/// Without what is said of how sure it is.
fn bare(v: &V) -> &V {
    if let V::Soft(v) | V::Loose(v) = v { bare(v) } else { v }
}

fn any(all: Vec<V>) -> V {
    let mut out: Vec<V> = vec![];
    for v in all {
        match v {
            V::Never => {}
            V::Any(vs) => {
                for v in vs.iter() {
                    if !out.contains(v) {
                        out.push(v.clone());
                    }
                }
            }
            v => {
                if !out.contains(&v) {
                    out.push(v);
                }
            }
        }
    }
    if out.contains(&V::Unknown) || out.len() > 40 {
        return V::Unknown;
    }
    match out.len() {
        0 => V::Never,
        1 => out.pop().expect("one"),
        _ => V::Any(out.into()),
    }
}

/// Around a type: what `static` is, and what templates stand for.
struct Around<'a> {
    this: Option<&'a V>,
    env: &'a [(Name, V)],
}

impl<'w, 'g> Eval<'w, 'g> {
    fn new(w: &'w World<'g>) -> Self {
        Eval {
            w,
            memo: FxHashMap::default(),
            kin: FxHashMap::default(),
            found: FxHashMap::default(),
            busy: vec![],
            low: usize::MAX,
            depth: 0,
            steps: 0,
            f: 0,
            none: Rc::new([]),
        }
    }

    fn show(&self, v: &V) -> String {
        let of = |c: &Id, a: &[V]| {
            let n = self.w.nom(c.0).names.get(&self.w.def(*c).key).map_or(&*self.w.def(*c).name, |n| &**n);
            if a.is_empty() { n.to_string() } else { format!("{n}<{}>", a.iter().map(|v| self.show(v)).collect::<Vec<_>>().join(", ")) }
        };
        let all = |vs: &[V], by: &str| vs.iter().map(|v| self.show(v)).collect::<Vec<_>>().join(by);
        match v {
            V::Inst(c, a) => of(c, a),
            V::Static(c, a) => format!("class {}", of(c, a)),
            V::Array(v) => format!("{}[]", self.show(v)),
            V::Any(vs) => all(vs, " | "),
            V::All(vs) => all(vs, " & "),
            V::Loose(v) => format!("loose {}", self.show(v)),
            V::Soft(v) => format!("soft {}", self.show(v)),
            v => format!("{v:?}"),
        }
    }

    // ── Entry points ──────────────────────────────────────────────────────

    fn file(&mut self, f: u32, out: &mut Links) {
        self.f = f;
        let n = self.w.nom(f);
        let facts = &self.w.files[f as usize].facts;
        // Which function each call calls, for what is passed by reference.
        let mut callees: FxHashMap<Ix, R> = FxHashMap::default();
        for r in &n.refs {
            if let R::Fun(.., c) | R::Method(.., c) | R::SMethod(.., c) | R::New(_, c) = *r {
                callees.insert(c, *r);
            }
        }
        for (i, r) in facts.refs.iter().enumerate() {
            let Target::Nom(at, _) = r.target else { continue };
            let i = i as u32;
            self.steps = 0;
            let within = n.within[at as usize];
            self.reference((f, i), n.refs[at as usize], within, &callees, out);
            out.limited += (self.steps >= MAX_STEPS) as u32;
        }
        for c in 0..n.classes.len() as u32 {
            self.steps = 0;
            self.contract((f, c), out);
        }
    }

    fn reference(&mut self, u: (u32, u32), r: R, within: (Option<Ix>, bool), callees: &FxHashMap<Ix, R>, out: &mut Links) {
        let (f, w) = (u.0, self.w);
        let edge = |out: &mut Links, g: Option<Gid>| out.edges.extend(g.map(|to| Edge { file: u.0, rf: u.1, to }));
        match r {
            R::Class(k, sure) => match w.class(f, k) {
                Some(c) => {
                    edge(out, w.gid(c.0, w.def(c).def));
                }
                None if sure == Sure::Yes && w.no_class(f, k) => out.undeclared.push(u),
                None => {
                    out.inherited.push(u);
                    if sure == Sure::Yes && w.several(f, k) && !w.asked.contains(&k) {
                        out.doubtful.push(u);
                    }
                }
            },
            R::New(e, call) => {
                let known = if let E::Class(k) = w.nom(f).exs[e as usize] {
                    match w.class(f, k) {
                        Some(c) => Some(c),
                        None => {
                            if w.no_class(f, k) {
                                out.undeclared.push(u)
                            } else {
                                out.inherited.push(u);
                                if w.several(f, k) && !w.asked.contains(&k) {
                                    out.doubtful.push(u);
                                }
                            }
                            return;
                        }
                    }
                } else {
                    match self.ex(f, e) {
                        V::Static(c, _) => Some(c),
                        _ => None,
                    }
                };
                let Some(c) = known else { return };
                edge(out, w.gid(c.0, w.def(c).def));
                let Some(h) = self.find(c, Want::Method, name("__construct")) else { return };
                let m = &w.def(h.class).methods[h.at];
                edge(out, w.gid(h.class.0, w.fun_at((h.class.0, m.fun)).def));
                if let Some(to) = w.any_gid(h.class.0, w.fun_at((h.class.0, m.fun)).def) {
                    if let Some(why) = self.shut(&h, Want::Method, within) {
                        if within.1 { &mut out.doubts } else { &mut out.misfits }.push(Misfit { at: u, to, why, line: None });
                    } else if !matches!(w.nom(f).exs[e as usize], E::Own(_, Own::Late)) {
                        self.fits(u, call, (h.class.0, m.fun), to, None, out);
                    }
                }
            }
            R::Fun(a, b, call) => match w.fun(f, a, b) {
                Some(g) => {
                    edge(out, w.gid(g.0, w.fun_at(g).def));
                    let to = w.any_gid(g.0, w.fun_at(g).def);
                    // One name may be declared in several ways: it has to fit none of them.
                    let mut l = Links::default();
                    let all = w.funs.get(&w.fun_at(g).key).map_or(std::slice::from_ref(&g), |l| l);
                    for (i, g) in all.iter().enumerate() {
                        let Some(to) = to.or(w.any_gid(g.0, w.fun_at(*g).def)) else { continue };
                        let mut one = Links::default();
                        self.fits(u, call, *g, to, None, &mut one);
                        if one.misfits.is_empty() && one.doubts.is_empty() {
                            l = one;
                            break;
                        }
                        if i == 0 || !one.doubts.is_empty() {
                            l = one;
                        }
                    }
                    out.misfits.extend(l.misfits);
                    out.doubts.extend(l.doubts);
                }
                None if w.no_fun(a, b, f) => out.undeclared.push(u),
                None => {
                    out.inherited.push(u);
                    // Not all packages are here. On a new line it is worth a word.
                    if !w.strange[0] && !w.asked.contains(&a) && !w.asked.contains(&b) {
                        out.doubtful.push(u);
                    }
                }
            },
            R::UseFun(k) => match w.fun(f, k, k) {
                Some(g) => edge(out, w.gid(g.0, w.fun_at(g).def)),
                None => out.inherited.push(u),
            },
            R::Const(a, b) => match w.constant(f, a, b) {
                Some(g) => edge(out, w.gid(g.0, w.nom(g.0).consts[g.1 as usize].1)),
                None if w.no_const(a, b, f) => out.undeclared.push(u),
                None => out.inherited.push(u),
            },
            R::UseConst(k) => match w.constant(f, k, k) {
                Some(g) => edge(out, w.gid(g.0, w.nom(g.0).consts[g.1 as usize].1)),
                None => out.inherited.push(u),
            },
            // It may name a function, also one that is not there any more.
            R::Word(_) => out.possible.push(u),
            R::ByName(..) => out.possible.push(u),
            R::Method(o, m, call) | R::SMethod(o, m, call) => {
                let v = self.ex(f, o);
                let is_static = matches!(r, R::SMethod(..));
                let v = if is_static { by_name(v) } else { v };
                let mut found = self.member(&v, Want::Method, m);
                // `Foo::bar()` may be answered by `__callStatic`, or by `__call` in an object.
                if found.absent && is_static && self.answers(&v, name("__callstatic")) {
                    (found.absent, found.unknown) = (false, true);
                }
                self.say(u, &found, Want::Method, within, out);
                for h in &found.hits {
                    let fun = (h.class.0, w.def(h.class).methods[h.at].fun);
                    if let (Some(to), 1) = (w.any_gid(fun.0, w.fun_at(fun).def), found.hits.len()) {
                        let mut l = Links::default();
                        self.fits(u, call, fun, to, Some(h), &mut l);
                        out.doubts.extend(l.doubts);
                        if found.soft { out.doubts.extend(l.misfits) } else { out.misfits.extend(l.misfits) }
                    }
                }
            }
            R::Prop(o, m) | R::Set(o, m) => {
                let v = self.ex(f, o);
                let mut found = self.member(&v, Want::Prop, m);
                // Given a value somewhere without being declared, it is there all the same.
                // Since PHP 8.2 that is not wanted any more.
                let modern = w.unit.is_some_and(|u| u.modern) && !crate::extract::is_test_path(&w.files[f as usize].path);
                if found.absent && matches!(r, R::Set(..)) {
                    found.soft |= !modern;
                } else if found.absent && w.stored.contains(&m) {
                    found.below = true;
                }
                self.say(u, &found, Want::Prop, within, out);
            }
            R::SProp(o, m) => {
                let v = by_name(self.ex(f, o));
                let found = self.member(&v, Want::SProp, m);
                self.say(u, &found, Want::SProp, within, out);
            }
            R::CConst(o, m) => {
                let v = by_name(self.ex(f, o));
                let mut found = self.member(&v, Want::Const, m);
                // `$x::NAME`: the class of `$x` may be made while it runs, and say it anew.
                found.soft |= !matches!(w.nom(f).exs[o as usize], E::Class(_) | E::Own(..));
                self.say(u, &found, Want::Const, within, out);
            }
            R::Var(from, to) => {
                for (call, i) in &w.nom(f).passed[from as usize..to as usize] {
                    let Some(r) = callees.get(call) else { return };
                    let Some(g) = self.callee(f, *r) else {
                        // Hardly any method does, and those that do have names of their own.
                        // Of a class that is not here, `Preg::isMatch($a, $b, $found)`, nothing is known.
                        let lost = matches!(*r, R::SMethod(o, ..) if matches!(self.ex(f, o), V::Unknown));
                        if let R::Method(_, m, _) | R::SMethod(_, m, _) = r
                            && !w.givers.contains(m)
                            && !lost
                        {
                            continue;
                        }
                        return;
                    };
                    let g = w.fun_at(g);
                    let p = match i.checked_sub(NAMED) {
                        Some(i) => {
                            let by = &w.nom(f).calls[*call as usize].named[i as usize].0;
                            g.params.iter().find(|p| p.name == *by).or(g.params.last().filter(|p| p.rest))
                        }
                        None => g.params.get(*i as usize).or(g.params.last().filter(|p| p.rest)),
                    };
                    // Of some only the name is known.
                    if p.is_some_and(|p| p.by_ref || p.rest && &*p.name == "a") {
                        return;
                    }
                }
                out.undeclared.push(u);
            }
        }
    }

    /// The function a call calls, if there can be only one.
    fn callee(&mut self, f: u32, r: R) -> Option<Id> {
        match r {
            R::Fun(a, b, _) => self.w.fun(f, a, b),
            R::Method(o, m, _) | R::SMethod(o, m, _) => {
                let v = self.ex(f, o);
                let found = self.member(&v, Want::Method, m);
                let [h] = &found.hits[..] else { return None };
                (!found.unknown).then(|| (h.class.0, self.w.def(h.class).methods[h.at].fun))
            }
            R::New(e, _) => {
                let V::Static(c, _) = self.ex(f, e) else { return None };
                let h = self.find(c, Want::Method, name("__construct"))?;
                Some((h.class.0, self.w.def(h.class).methods[h.at].fun))
            }
            _ => None,
        }
    }

    fn say(&mut self, u: (u32, u32), found: &Found, want: Want, within: (Option<Ix>, bool), out: &mut Links) {
        let mut shut = None;
        for h in &found.hits {
            let to = self.w.gid(h.class.0, self.def_of(h, want));
            out.edges.extend(to.map(|to| Edge { file: u.0, rf: u.1, to }));
            let why = self.shut(h, want, within);
            if let (Some(to), Some(why)) = (to, why)
                && !found.unknown
            {
                shut.get_or_insert(Misfit { at: u, to, why, line: None });
            }
        }
        if let (Some(m), 1) = (shut, found.hits.len()) {
            if found.soft || within.1 { out.doubts.push(m) } else { out.misfits.push(m) }
        }
        if !found.hits.is_empty() {
            return;
        }
        let Target::Nom(_, n) = self.w.files[u.0 as usize].facts.refs[u.1 as usize].target else { return };
        if found.unknown || found.absent && self.w.asked.contains(&n) {
            out.possible.push(u);
        } else if found.absent && self.by_mock(u) {
        } else if found.absent && !found.below && !found.soft && self.steps < MAX_STEPS {
            out.absent.push(u);
        } else if found.absent {
            out.inherited.push(u);
            // On a line that was just written it is worth a word.
            if !found.below && self.steps < MAX_STEPS {
                out.doubtful.push(u);
            }
        }
    }

    /// Is it a word by which a test tells a stand-in what to do? A type does not say it is one.
    fn by_mock(&self, u: (u32, u32)) -> bool {
        const WORDS: [Name; 16] = [
            name("expects"),
            name("method"),
            name("willreturn"),
            name("willthrow"),
            name("willreturnself"),
            name("willreturncallback"),
            name("shouldreceive"),
            name("shouldnotreceive"),
            name("shouldhavereceived"),
            name("shouldnothavereceived"),
            name("allows"),
            name("makepartial"),
            name("shouldbecalled"),
            name("shouldbecalledonce"),
            name("shouldallowmockingprotectedmethods"),
            name("reveal"),
        ];
        let file = &self.w.files[u.0 as usize];
        let Target::Nom(_, n) = file.facts.refs[u.1 as usize].target else { return false };
        WORDS.contains(&n) && crate::extract::is_test_path(&file.path)
    }

    fn def_of(&self, h: &Hit, want: Want) -> Option<DefIx> {
        let c = self.w.def(h.class);
        match want {
            Want::Method => self.w.fun_at((h.class.0, c.methods[h.at].fun)).def,
            Want::Prop | Want::SProp => c.props[h.at].def,
            Want::Const => c.consts[h.at].def,
        }
    }

    /// May it be used from here? If not, why.
    fn shut(&mut self, h: &Hit, want: Want, within: (Option<Ix>, bool)) -> Option<String> {
        let c = self.w.def(h.class);
        let seen = h.seen.unwrap_or(match want {
            Want::Method => c.methods[h.at].seen,
            Want::Prop | Want::SProp => c.props[h.at].seen,
            Want::Const => c.consts[h.at].seen,
        });
        // A closure may be bound to any class.
        if seen == Seen::Public || within.1 && self.w.nom(self.f).binds || c.sort == Sort::Trait {
            return None;
        }
        // `@property` says it can be read all the same.
        if want == Want::Prop {
            let n = c.props[h.at].name;
            let users: Vec<Id> = self.kin(h.class).0.iter().map(|k| k.0).chain(self.descendants(h.class)).collect();
            if users.iter().any(|k| self.w.def(*k).props.iter().any(|p| p.name == n && p.def.is_none())) {
                return None;
            }
        }
        // `__get` answers for what cannot be seen.
        let answers = match want {
            Want::Method => ["__call", "__callstatic"],
            _ => ["__get", "__get"],
        };
        if answers.iter().any(|n| self.find(h.class, Want::Method, name(n)).is_some()) {
            return None;
        }
        let me = within.0.map(|c| (self.f, c));
        if let Some(me) = me {
            if self.w.def(me).key == c.key || self.w.def(me).sort == Sort::Trait {
                return None;
            }
            if seen == Seen::Protected {
                let (a, b) = (self.kin(me), self.kin(h.class));
                if !a.1 || !b.1 || a.0.iter().any(|x| x.0 == h.class) || b.0.iter().any(|x| x.0 == me) {
                    return None;
                }
                // Both may have it from one above them.
                if a.0.iter().any(|x| b.0.iter().any(|y| y.0 == x.0)) {
                    return None;
                }
            }
        }
        Some(if seen == Seen::Private { "is private to its class" } else { "is protected, for its class and those made from it" }.into())
    }

    /// Notes a call that gives too little, too much, or something by a wrong name.
    fn fits(&mut self, u: (u32, u32), call: Ix, fun: Id, to: Gid, hit: Option<&Hit>, out: &mut Links) {
        let a = &self.w.nom(u.0).calls[call as usize];
        let g = self.w.fun_at(fun);
        if a.handle {
            return;
        }
        let takes = |g: &Fun| {
            let (least, most) = (g.required(), g.params.len());
            match (g.takes_any(), least == most) {
                (true, _) => format!("takes at least {least}"),
                (_, true) => format!("takes {least}"),
                _ => format!("takes {least} to {most}"),
            }
        };
        let passes = a.count as usize + a.named.len();
        // A class made from this one may take more, or need less.
        let some_below = |me: &Self, fits: &dyn Fn(&Fun) -> bool| {
            hit.is_some_and(|h| {
                let n = me.w.def(h.class).methods[h.at].name;
                me.descendants(h.class).iter().any(|c| {
                    let m = me.w.def(*c).methods.iter().find(|m| m.name == n);
                    m.is_some_and(|m| fits(me.w.fun_at((c.0, m.fun))))
                })
            })
        };
        let mut why = None;
        let mut line = None;
        if let Some((n, l)) = a.named.iter().find(|(n, _)| !g.params.iter().any(|p| p.name == *n)).filter(|_| !g.takes_any()) {
            why = Some(format!("has no parameter `{n}`"));
            line = Some(*l);
        } else if a.spread {
        } else if a.count as usize > g.params.len() && !g.takes_any() {
            // Its own functions refuse what is too much. Others pass over it: told only where it was right before.
            if self.w.is_php(fun.0) {
                why = Some(format!("{}, passes {passes}", takes(g)));
            } else if !some_below(self, &|g| g.takes_any() || g.params.len() >= a.count as usize) {
                out.doubts.push(Misfit { at: u, to, why: format!("{}, passes {passes}", takes(g)), line: None });
            }
        } else {
            let left = g.params.iter().enumerate().skip(a.count as usize).filter(|(_, p)| !p.optional);
            let mut left = left.filter(|(_, p)| !a.named.iter().any(|n| n.0 == p.name));
            if let Some((_, p)) = left.next() {
                let said = if a.named.is_empty() { format!("{}, passes {passes}", takes(g)) } else { format!("needs `{}`", p.name) };
                // It breaks what the type promises, and may still work with those there are.
                if some_below(self, &|g| g.required() <= passes) {
                    out.doubts.push(Misfit { at: u, to, why: said, line: None });
                } else {
                    why = Some(said);
                }
            }
        }
        out.misfits.extend(why.map(|why| Misfit { at: u, to, why, line }));
    }

    fn descendants(&self, c: Id) -> Vec<Id> {
        let mut out: Vec<Id> = vec![];
        let mut q = vec![c];
        while let Some(c) = q.pop() {
            for d in self.w.below.get(&c).into_iter().flatten() {
                if !out.contains(d) && out.len() < 3000 {
                    out.push(*d);
                    q.push(*d);
                }
            }
        }
        out
    }

    /// What a class has to have, and which of its members stand for one above.
    fn contract(&mut self, c: Id, out: &mut Links) {
        let w = self.w;
        let class = w.def(c);
        let kin = self.kin(c);
        let gid = |f: u32, fun: Ix| w.gid(f, w.fun_at((f, fun)).def);
        for m in class.methods.iter().filter(|m| !m.said) {
            let mut stands = false;
            for (up, _) in kin.0.iter().skip(1) {
                let above = w.def(*up);
                let Some(b) = above.methods.iter().find(|b| b.name == m.name && !b.said) else { continue };
                let is_ctor = m.name == name("__construct");
                if b.seen == Seen::Private && above.sort != Sort::Trait || is_ctor && !b.is_abstract {
                    continue;
                }
                stands = true;
                let Some(me) = gid(c.0, m.fun) else { continue };
                match gid(up.0, b.fun) {
                    Some(to) => out.overrides.push((me, to)),
                    None => _ = out.outward.insert(me),
                }
                let (g, h) = (w.fun_at((c.0, m.fun)), w.fun_at((up.0, b.fun)));
                let less = g.params.len() < h.params.len() && !g.params.last().is_some_and(|p| p.rest);
                let one = |k: u64| w.classes.get(&k).is_some_and(|l| l.len() == 1);
                if let Some(member) = w.any_gid(up.0, h.def)
                    && (less || g.required() > h.required() || m.seen > b.seen)
                    && above.sort != Sort::Trait
                    && one(above.key)
                    && one(class.key)
                {
                    out.lacking.push(Lack { file: c.0, line: g.line, member, by: w.gid(c.0, class.def), differs: true, made: None });
                }
            }
            if !stands
                && m.instead
                && kin.1
                && class.sort != Sort::Trait
                && let Some(me) = gid(c.0, m.fun)
            {
                out.strays.push((me, w.fun_at((c.0, m.fun)).line));
            }
        }
        if !matches!(class.sort, Sort::Class | Sort::Enum) || !kin.1 {
            return;
        }
        // Of two that are declared one is there only for some version of what is above.
        if w.classes.get(&class.key).is_none_or(|l| l.len() > 1) {
            return;
        }
        self.contract_of_traits(c, &kin, out);
        for (up, _) in kin.0.iter().skip(1) {
            // PHP writes these itself.
            if [name("unitenum"), name("backedenum")].contains(&w.def(*up).key) {
                continue;
            }
            for b in w.def(*up).methods.iter().filter(|b| b.is_abstract && !b.said) {
                let Some(member) = w.any_gid(up.0, w.fun_at((up.0, b.fun)).def) else { continue };
                let has = self.find(c, Want::Method, b.name).is_some_and(|h| {
                    let m = &w.def(h.class).methods[h.at];
                    !m.is_abstract && !m.said
                });
                // It may be written in a trait or class seen after this one.
                let has = has || kin.0.iter().any(|(k, _)| w.def(*k).methods.iter().any(|m| m.name == b.name && !m.is_abstract && !m.said));
                let renamed = || kin.0.iter().any(|(k, _)| w.def(*k).renames.iter().any(|r| r.2 == b.name));
                if !has && !renamed() {
                    out.lacking.push(Lack { file: c.0, line: class.line, member, by: w.gid(c.0, class.def), differs: false, made: None });
                }
            }
        }
    }

    /// A method that comes from a trait has to fit what the class promises too.
    fn contract_of_traits(&mut self, c: Id, kin: &Kin, out: &mut Links) {
        let w = self.w;
        let class = w.def(c);
        if class.traits.is_empty() {
            return;
        }
        for (up, _) in kin.0.iter().filter(|k| w.def(k.0).sort == Sort::Interface) {
            for b in w.def(*up).methods.iter().filter(|b| !b.said) {
                let Some(h) = self.find(c, Want::Method, b.name).filter(|h| w.def(h.class).sort == Sort::Trait && h.seen.is_none()) else {
                    continue;
                };
                let m = &w.def(h.class).methods[h.at];
                let (g, over) = (w.fun_at((h.class.0, m.fun)), w.fun_at((up.0, b.fun)));
                let less = g.params.len() < over.params.len() && !g.params.last().is_some_and(|p| p.rest);
                if m.is_abstract || m.said || (h.class.0 as usize) >= w.own || !(less || g.required() > over.required()) {
                    continue;
                }
                let Some(member) = w.any_gid(up.0, over.def) else { continue };
                let by = w.gid(h.class.0, w.def(h.class).def);
                if !out.lacking.iter().any(|l| l.file == h.class.0 && l.line == g.line && l.member == member) {
                    out.lacking.push(Lack { file: h.class.0, line: g.line, member, by, differs: true, made: None });
                }
            }
        }
    }

    // ── Classes ───────────────────────────────────────────────────────────

    fn kin(&mut self, c: Id) -> Rc<Kin> {
        if let Some(k) = self.kin.get(&c) {
            return k.clone();
        }
        let none = self.none.clone();
        let k = Rc::new(self.kin_of(c, &none));
        self.kin.insert(c, k.clone());
        k
    }

    fn kin_of(&mut self, c: Id, args: &Rc<[V]>) -> Kin {
        let w = self.w;
        let mut out: Vec<(Id, Rc<[V]>)> = vec![(c, args.clone())];
        let mut whole = true;
        let mut i = 0;
        while i < out.len() && out.len() < 500 {
            let (c, args) = out[i].clone();
            let class = w.def(c);
            // First what it is, then what it only promises.
            let env = self.env(c, &args);
            for b in class.traits.iter().chain(&class.extends).chain(&class.implements) {
                match w.class(c.0, b.key) {
                    Some(up) if !out.iter().any(|o| o.0 == up) => {
                        let args: Rc<[V]> = if b.args.is_empty() {
                            self.none.clone()
                        } else {
                            b.args.iter().map(|t| self.ty(c.0, *t, &Around { this: None, env: &env })).collect()
                        };
                        out.push((up, args));
                    }
                    Some(_) => {}
                    None => whole = false,
                }
            }
            i += 1;
        }
        (out, whole)
    }

    /// What the templates of class `c` stand for.
    fn env(&self, c: Id, args: &Rc<[V]>) -> Env {
        if args.is_empty() {
            return Rc::new([]);
        }
        self.w.def(c).tparams.iter().zip(args.iter()).map(|(t, v)| (t.0, v.clone())).collect()
    }

    fn is_kind_of(&mut self, a: Id, b: Id) -> Option<bool> {
        if a == b || self.w.def(a).key == self.w.def(b).key {
            return Some(true);
        }
        let k = self.kin(a);
        let key = self.w.def(b).key;
        if k.0.iter().any(|x| x.0 == b || self.w.def(x.0).key == key) {
            Some(true)
        } else if k.1 {
            Some(false)
        } else {
            None
        }
    }

    /// The member of class `c` by that name, looked for as PHP does.
    fn find(&mut self, c: Id, want: Want, n: Name) -> Option<Hit> {
        if let Some(h) = self.found.get(&(c, want, n)) {
            return h.clone();
        }
        // Until it is known, for a class that is above itself.
        self.found.insert((c, want, n), None);
        let h = self.look(c, want, n);
        if h.is_some() {
            self.found.insert((c, want, n), h.clone());
        }
        h
    }

    fn look(&mut self, c: Id, want: Want, n: Name) -> Option<Hit> {
        let w = self.w;
        let class = w.def(c);
        let here = match want {
            Want::Method => {
                let at = |said: bool| class.methods.iter().position(|m| m.name == n && m.said == said);
                at(false).or_else(|| at(true))
            }
            Want::Prop | Want::SProp => {
                // One can read a static property only by the class, and the other way round.
                let fits = |p: &Prop| p.name == n && p.is_static == (want == Want::SProp);
                class.props.iter().position(|p| fits(p) && p.def.is_some()).or_else(|| class.props.iter().position(fits))
            }
            Want::Const => class.consts.iter().position(|p| p.name == n),
        };
        let only_said = here.is_some_and(|at| want == Want::Method && class.methods[at].said);
        let mine = here.map(|at| Hit { class: c, at, seen: None });
        if mine.is_some() && !only_said {
            return mine;
        }
        if want == Want::Method {
            for (of, old, new, seen) in &class.renames {
                if *new != n {
                    continue;
                }
                let of = class.traits.iter().filter(|t| *of == 0 || t.key == *of);
                for t in of {
                    if let Some(mut h) = w.class(c.0, t.key).and_then(|t| self.find(t, want, *old)) {
                        h.seen = seen.or(h.seen);
                        return Some(h);
                    }
                }
            }
        }
        for t in &class.traits {
            if want == Want::Method && class.instead.contains(&(t.key, n)) {
                continue;
            }
            if let Some(h) = w.class(c.0, t.key).and_then(|t| self.find(t, want, n)) {
                return Some(h);
            }
        }
        for b in class.extends.iter().chain(&class.implements) {
            let up = w.class(c.0, b.key).filter(|u| *u != c);
            if let Some(h) = up.and_then(|u| self.find(u, want, n)) {
                // A comment there may say more of what this one is based on.
                return Some(h);
            }
        }
        if mine.is_some() {
            return mine;
        }
        for m in &class.mixins {
            let env: Vec<(Name, V)> = vec![];
            let v = self.ty(c.0, *m, &Around { this: None, env: &env });
            if let V::Inst(m, _) = v
                && m != c
                && let Some(h) = self.find(m, want, n)
            {
                return Some(h);
            }
        }
        // An interface's object has what every object has; nothing here.
        None
    }

    /// Does the class of `v` have a method of that name, such as `__call`?
    fn answers(&mut self, v: &V, n: Name) -> bool {
        match v {
            V::Inst(c, _) | V::Static(c, _) => self.find(*c, Want::Method, n).is_some(),
            V::Any(vs) | V::All(vs) => vs.iter().any(|v| self.answers(v, n)),
            V::Loose(v) | V::Soft(v) => self.answers(v, n),
            _ => false,
        }
    }

    fn member(&mut self, v: &V, want: Want, n: Name) -> Found {
        match v {
            V::Unknown | V::Fn(_) => Found { unknown: true, ..Found::default() },
            V::Never | V::Plain | V::Array(_) => Found::default(),
            V::Loose(v) => {
                let mut f = self.member(v, want, n);
                if f.hits.is_empty() {
                    (f.unknown, f.absent) = (true, false);
                }
                f
            }
            V::Soft(v) => {
                let mut f = self.member(v, want, n);
                f.soft = true;
                f
            }
            V::Closure(_) if n == name("__invoke") => Found::default(),
            V::Closure(_) => match self.w.class(self.f, name("closure")) {
                Some(c) => self.member_of(c, false, want, n),
                None => Found { unknown: true, ..Found::default() },
            },
            V::Inst(c, _) => self.member_of(*c, false, want, n),
            V::Static(c, _) => {
                // The name of a class is a text: nothing is asked of it by `->`.
                self.member_of(*c, true, want, n)
            }
            V::Any(vs) => {
                let mut out = Found { absent: true, ..Found::default() };
                let mut objects = 0;
                for v in vs.iter().filter(|v| !matches!(v, V::Plain | V::Array(_) | V::Never)) {
                    objects += 1;
                    let f = self.member(v, want, n);
                    out.absent &= f.absent && f.hits.is_empty();
                    out.unknown |= f.unknown;
                    out.below |= f.below;
                    out.soft |= f.soft;
                    for h in f.hits {
                        if !out.hits.iter().any(|o| o.class == h.class && o.at == h.at) {
                            out.hits.push(h);
                        }
                    }
                }
                out.absent &= objects > 0 && !out.unknown;
                out
            }
            V::All(vs) => {
                let all: Vec<Found> = vs.iter().map(|v| self.member(v, want, n)).collect();
                let unknown = all.iter().any(|f| f.unknown);
                let absent = !unknown && all.iter().all(|f| f.absent);
                let (below, soft) = (all.iter().any(|f| f.below), all.iter().any(|f| f.soft));
                let hits: Vec<Hit> = all.into_iter().find(|f| !f.hits.is_empty()).map_or(vec![], |f| f.hits);
                Found { unknown: unknown && hits.is_empty(), absent, below, soft, hits }
            }
        }
    }

    fn member_of(&mut self, c: Id, by_class: bool, want: Want, n: Name) -> Found {
        if let Some(h) = self.find(c, want, n) {
            return Found { hits: vec![h], ..Found::default() };
        }
        // `parent::$x` and `$x::$y` of one that is not static are mistakes of another kind.
        let w = self.w;
        let class = w.def(c);
        if class.sort == Sort::Trait {
            return self.of_users(c, by_class, want, n);
        }
        let kin = self.kin(c);
        let unknown = Found { unknown: true, ..Found::default() };
        if !kin.1 || !class.mixins.is_empty() || kin.0.iter().any(|k| !w.def(k.0).mixins.is_empty()) {
            return unknown;
        }
        let answers: &[Name] = match want {
            Want::Method if by_class => &[name("__callstatic"), name("__call")],
            Want::Method => &[name("__call")],
            Want::Prop => &[name("__get"), name("__set")],
            _ => &[],
        };
        // PHP's own classes may be of a later version than the one in use, not the other way.
        if answers.iter().any(|a| self.find(c, Want::Method, *a).is_some()) {
            return unknown;
        }
        if want == Want::Prop && kin.0.iter().any(|k| w.def(k.0).open || DYNAMIC.contains(&w.def(k.0).key)) {
            return unknown;
        }
        if want == Want::Method && kin.0.iter().any(|k| FORWARDS.contains(&w.def(k.0).key)) {
            return unknown;
        }
        // Each driver brings constants of its own.
        if want == Want::Const && kin.0.iter().any(|k| w.def(k.0).key == name("pdo")) {
            return unknown;
        }
        if kin.0.iter().any(|k| MOCKS.contains(&w.def(k.0).key)) {
            return unknown;
        }
        // Every enum has `name`, and some `value`.
        let of = |n: Name| kin.0.iter().any(|k| w.def(k.0).key == n);
        if want == Want::Prop && [name("name"), name("value")].contains(&n) && of(name("unitenum"))
            || want == Want::Method && n == name("__invoke") && of(name("closure"))
        {
            return Found::default();
        }
        // Another file may declare one of the same name.
        let twins = w.classes.get(&class.key).cloned().unwrap_or_default();
        if twins.len() > 1 {
            for t in twins.into_iter().filter(|t| *t != c) {
                if self.find(t, want, n).is_some() || !self.kin(t).1 {
                    return unknown;
                }
            }
        }
        let below = self.descendants(c);
        // `catch (Throwable $e)`: it may be of any class, also of one that is not here.
        let far = (c.0 as usize) >= w.own && class.sort != Sort::Enum && !w.unit.is_some_and(|u| u.whole(&w.files[self.f as usize].path));
        let has = far || below.iter().any(|d| self.find(*d, want, n).is_some() || !self.kin(*d).1 && w.def(*d).sort == Sort::Interface);
        // It may be one that answers to any name.
        let some = below.iter().any(|d| answers.iter().any(|a| self.find(*d, Want::Method, *a).is_some()));
        // Of a library not every class was read, and some class made from this one may have it.
        let open = matches!(class.sort, Sort::Interface | Sort::Abstract);
        let soft = some || open && if want == Want::Method { w.methods.contains(&n) || w.is_near(c.0, n) } else { (c.0 as usize) >= w.own };
        Found { absent: true, below: has, soft, ..Found::default() }
    }

    /// In a trait `$this` is of any class that uses it.
    fn of_users(&mut self, t: Id, by_class: bool, want: Want, n: Name) -> Found {
        let users: Vec<Id> = self.descendants(t).into_iter().filter(|c| self.w.def(*c).sort != Sort::Trait).take(60).collect();
        let mut out = Found { absent: !users.is_empty(), unknown: users.is_empty(), ..Found::default() };
        let tests = users.iter().all(|u| crate::extract::is_test_path(&self.w.files[u.0 as usize].path));
        for u in users {
            let f = self.member_of(u, by_class, want, n);
            out.absent &= f.absent;
            out.unknown |= f.unknown;
            out.below |= f.below;
            out.soft |= f.soft;
            for h in f.hits {
                if !out.hits.iter().any(|o| o.class == h.class && o.at == h.at) {
                    out.hits.push(h);
                }
            }
        }
        // One class that has it is enough to have written it so.
        if out.hits.is_empty() && !out.absent {
            out.unknown = true;
        }
        // One that only tests use is made for classes that are not here.
        out.below |= tests;
        out
    }

    // ── Types ─────────────────────────────────────────────────────────────

    fn ty(&mut self, f: u32, t: Ix, a: &Around) -> V {
        self.steps += 1;
        if self.steps > MAX_STEPS || self.depth > MAX_DEPTH {
            return V::Unknown;
        }
        self.depth += 1;
        let v = self.ty_(f, t, a);
        self.depth -= 1;
        v
    }

    fn ty_(&mut self, f: u32, t: Ix, a: &Around) -> V {
        let w = self.w;
        match &w.nom(f).tys[t as usize] {
            T::Unknown => V::Unknown,
            T::Plain | T::Nil => V::Plain,
            T::Never => V::Never,
            T::Class(k, args) => match w.class(f, *k) {
                Some(c) => {
                    let args = args.iter().map(|t| self.ty(f, *t, a)).collect();
                    V::Inst(c, args)
                }
                None => V::Unknown,
            },
            T::Own(c, how) => {
                let this = a.this.cloned();
                let mine = V::Inst((f, *c), a.env.iter().map(|e| e.1.clone()).take(w.def((f, *c)).tparams.len()).collect());
                match how {
                    Own::Late => this.unwrap_or(mine),
                    Own::Itself if w.def((f, *c)).sort == Sort::Trait => this.unwrap_or(mine),
                    Own::Itself => mine,
                    Own::Parent => match w.def((f, *c)).extends.first().and_then(|b| w.class(f, b.key)) {
                        Some(p) => V::Inst(p, self.none.clone()),
                        None => V::Unknown,
                    },
                }
            }
            T::This(c) => a.this.cloned().unwrap_or(V::Inst((f, *c), self.none.clone())),
            T::Array(t) => V::Array(Rc::new(self.ty(f, *t, a))),
            T::Union(all) => {
                let all = all.iter().map(|t| self.ty(f, *t, a)).collect();
                any(all)
            }
            T::Both(all) => {
                let all: Vec<V> = all.iter().map(|t| self.ty(f, *t, a)).filter(|v| *v != V::Plain).collect();
                self.both(all)
            }
            T::Name(t) => match self.ty(f, *t, a) {
                V::Inst(c, x) => V::Static(c, x),
                V::Any(vs) if vs.iter().all(|v| matches!(v, V::Inst(..))) => {
                    let all = vs.iter().map(|v| if let V::Inst(c, x) = v { V::Static(*c, x.clone()) } else { V::Unknown }).collect();
                    any(all)
                }
                _ => V::Unknown,
            },
            T::Param(n) => a.env.iter().find(|e| e.0 == *n).map_or(V::Unknown, |e| e.1.clone()),
            T::Fn(t) => {
                let v = self.ty(f, *t, a);
                V::Fn(Rc::new(v))
            }
            T::Said(t) => soft(self.ty(f, *t, a)),
        }
    }

    fn both(&mut self, all: Vec<V>) -> V {
        let mut out: Vec<V> = vec![];
        for v in all {
            match v {
                V::All(vs) => out.extend(vs.iter().cloned()),
                v => out.push(v),
            }
        }
        out.dedup();
        match out.len() {
            0 => V::Plain,
            1 => out.pop().expect("one"),
            _ => V::All(out.into()),
        }
    }

    // ── Values ────────────────────────────────────────────────────────────

    fn ex(&mut self, f: u32, e: Ix) -> V {
        if e < 2 {
            return if e == 0 { V::Unknown } else { V::Plain };
        }
        if let Some(v) = self.memo.get(&(f, e)) {
            return v.clone();
        }
        self.steps += 1;
        if self.steps > MAX_STEPS || self.depth > MAX_DEPTH {
            return V::Unknown;
        }
        if let Some(i) = self.busy.iter().position(|b| *b == (f, e)) {
            // It comes round to itself, which adds nothing.
            self.low = self.low.min(i);
            return V::Never;
        }
        let me = self.busy.len();
        self.busy.push((f, e));
        self.depth += 1;
        let v = self.ex_(f, e);
        self.depth -= 1;
        self.busy.pop();
        if self.low >= me {
            self.low = usize::MAX;
            if self.steps < MAX_STEPS && self.depth < MAX_DEPTH {
                self.memo.insert((f, e), v.clone());
            }
        }
        v
    }

    fn ex_(&mut self, f: u32, e: Ix) -> V {
        let w = self.w;
        let n = w.nom(f);
        match &n.exs[e as usize] {
            E::Unknown => V::Unknown,
            E::Plain => V::Plain,
            E::This(c, bound) => {
                let v = V::Inst((f, *c), self.own_args((f, *c)));
                if *bound { soft(v) } else { v }
            }
            E::Class(k) => match w.class(f, *k) {
                Some(c) => V::Static(c, self.none.clone()),
                None => V::Unknown,
            },
            E::Own(c, how) => match how {
                Own::Parent => match w.def((f, *c)).extends.first().and_then(|b| w.class(f, b.key)) {
                    Some(p) => V::Static(p, self.none.clone()),
                    None => V::Unknown,
                },
                _ => V::Static((f, *c), self.own_args((f, *c))),
            },
            E::New(c) => {
                let v = self.ex(f, *c);
                self.made(v)
            }
            E::Prop(o, m) => {
                let v = self.ex(f, *o);
                self.prop(&v, Want::Prop, *m)
            }
            E::SProp(o, m) => {
                let v = self.ex(f, *o);
                self.prop(&v, Want::SProp, *m)
            }
            E::Const(o, m) => {
                let v = self.ex(f, *o);
                let found = self.member(&v, Want::Const, *m);
                let [h] = &found.hits[..] else { return V::Unknown };
                let p = &w.def(h.class).consts[h.at];
                match (p.ty, p.ex) {
                    (_, Some(e)) => self.ex(h.class.0, e),
                    (Some(t), _) => self.ty(h.class.0, t, &Around { this: None, env: &[] }),
                    _ => V::Unknown,
                }
            }
            E::Method(o, m, call) => {
                let v = self.ex(f, *o);
                self.called(f, &v, *m, *call)
            }
            E::SMethod(o, m, call) => {
                let v = self.ex(f, *o);
                // `parent::foo()` is asked of the object at hand.
                let on = match n.exs[*o as usize] {
                    E::Own(c, Own::Parent) => Some(V::Inst((f, c), self.none.clone())),
                    _ => None,
                };
                self.called_as(f, &v, *m, *call, on)
            }
            E::Call(a, b, call) => match w.fun(f, *a, *b) {
                Some(g) => self.gives(g, None, &[], f, *call),
                None => V::Unknown,
            },
            E::Invoke(o) => match bare(&self.ex(f, *o)).clone() {
                V::Closure(g) => self.gives(g, None, &[], f, u32::MAX),
                V::Fn(v) => (*v).clone(),
                v @ V::Inst(..) => self.called(f, &v, name("__invoke"), u32::MAX),
                _ => V::Unknown,
            },
            E::Closure(i) => V::Closure((f, *i)),
            E::Global(..) => V::Unknown,
            E::Any(all) => {
                let all = all.iter().map(|e| self.ex(f, *e)).collect();
                any(all)
            }
            E::Each(o) => {
                let v = self.ex(f, *o);
                self.each(&v)
            }
            E::At(o) => {
                let v = self.ex(f, *o);
                self.at(&v)
            }
            E::ArrayOf(all) => {
                if all.is_empty() {
                    return V::Array(Rc::new(V::Never));
                }
                let all = all.iter().take(60).map(|e| self.ex(f, *e)).collect();
                V::Array(Rc::new(any(all)))
            }
            E::Param(g, i) => self.param((f, *g), *i),
            E::As(t) => self.within(f, *t),
            E::Is(o, t) => {
                let (v, t) = (self.ex(f, *o), self.within(f, *t));
                self.narrow(v, t)
            }
            E::Not(o, t) => {
                let (v, t) = (self.ex(f, *o), self.within(f, *t));
                self.without(v, &t)
            }
            E::Loose(o) => match self.ex(f, *o) {
                V::Unknown => V::Unknown,
                v => V::Loose(Rc::new(v)),
            },
            E::Soft(o) => soft(self.ex(f, *o)),
            E::Unless(call, o) => match self.ex(f, *call) {
                V::Never => V::Never,
                _ => self.ex(f, *o),
            },
            E::Handed(o, call, i) => {
                let r = match n.exs[*call as usize] {
                    E::Call(a, b, c) => Some(R::Fun(a, b, c)),
                    E::Method(o, m, c) if w.givers.contains(&m) => Some(R::Method(o, m, c)),
                    E::SMethod(o, m, c) if w.givers.contains(&m) => Some(R::SMethod(o, m, c)),
                    _ => None,
                };
                let taken = r.is_some_and(|r| match self.callee(f, r) {
                    Some(g) => {
                        let ps = &w.fun_at(g).params;
                        ps.get(*i as usize).or(ps.last().filter(|p| p.rest)).is_some_and(|p| p.by_ref)
                    }
                    // Of a method with such a name, not of a function nobody knows.
                    None => !matches!(r, R::Fun(..)),
                });
                if taken { V::Unknown } else { self.ex(f, *o) }
            }
            E::Known(a, b) => match self.ex(f, *a) {
                V::Unknown | V::Plain => self.ex(f, *b),
                v => v,
            },
        }
    }

    /// The templates of a class inside itself: as much as their bounds say.
    fn own_args(&mut self, c: Id) -> Rc<[V]> {
        let t = &self.w.def(c).tparams;
        if t.is_empty() {
            return self.none.clone();
        }
        t.iter().map(|t| t.1.map_or(V::Unknown, |t| self.ty(c.0, t, &Around { this: None, env: &[] }))).collect()
    }

    /// A type written in this file, outside of any call.
    fn within(&mut self, f: u32, t: Ix) -> V {
        self.ty(f, t, &Around { this: None, env: &[] })
    }

    fn made(&mut self, v: V) -> V {
        match v {
            V::Static(c, a) => V::Inst(c, a),
            V::Any(vs) => any(vs.iter().map(|v| self.made(v.clone())).collect()),
            V::Loose(v) => self.made((*v).clone()),
            V::Soft(v) => soft(self.made((*v).clone())),
            _ => V::Unknown,
        }
    }

    fn args_at(&mut self, v: &V, c: Id) -> Env {
        let (V::Inst(k, args) | V::Static(k, args)) = bare(v) else { return Rc::new([]) };
        if args.is_empty() && self.w.def(c).tparams.is_empty() {
            return Rc::new([]);
        }
        let kin = if args.is_empty() { self.kin(*k) } else { Rc::new(self.kin_of(*k, args)) };
        let at = kin.0.iter().find(|x| x.0 == c).map(|x| x.1.clone());
        at.map_or(Rc::new([]), |a| self.env(c, &a))
    }

    fn prop(&mut self, v: &V, want: Want, m: Name) -> V {
        if *v == V::Never {
            return V::Never;
        }
        if let V::Any(vs) = v {
            let all = vs.iter().filter(|v| !matches!(v, V::Plain | V::Array(_))).map(|v| self.prop(v, want, m)).collect();
            return any(all);
        }
        if let V::Loose(v) = v {
            return self.prop(v, want, m);
        }
        if let V::Soft(v) = v {
            return soft(self.prop(v, want, m));
        }
        let found = self.member(v, want, m);
        if found.hits.is_empty() {
            return V::Unknown;
        }
        let mut all = vec![];
        for h in &found.hits {
            let p = &self.w.def(h.class).props[h.at];
            let Some(t) = p.ty else { return V::Unknown };
            let env = self.args_at(v, h.class);
            let this = match v {
                V::Inst(..) => Some(v.clone()),
                _ => None,
            };
            all.push(self.ty(h.class.0, t, &Around { this: this.as_ref(), env: &env }));
        }
        any(all)
    }

    fn called(&mut self, f: u32, v: &V, m: Name, call: Ix) -> V {
        self.called_as(f, v, m, call, None)
    }

    fn called_as(&mut self, f: u32, v: &V, m: Name, call: Ix, on: Option<V>) -> V {
        if *v == V::Never {
            return V::Never;
        }
        if let V::Any(vs) = v {
            let all = vs.iter().filter(|v| !matches!(v, V::Plain | V::Array(_))).map(|v| self.called(f, v, m, call)).collect();
            return any(all);
        }
        if let V::Loose(v) = v {
            return self.called_as(f, v, m, call, on);
        }
        if let V::Soft(v) = v {
            return soft(self.called_as(f, v, m, call, on));
        }
        let found = self.member(v, Want::Method, m);
        if found.hits.is_empty() {
            return V::Unknown;
        }
        let mut all = vec![];
        for h in &found.hits {
            let env = self.args_at(v, h.class);
            let this = on.clone().unwrap_or_else(|| match v {
                V::Static(c, a) => V::Inst(*c, a.clone()),
                v => v.clone(),
            });
            let g = (h.class.0, self.w.def(h.class).methods[h.at].fun);
            // Without a word about it, it gives what the one it stands for gives.
            let g = match self.w.fun_at(g).ret {
                Some(_) => g,
                None => self.said_above(h.class, m).unwrap_or(g),
            };
            // What `@mixin` lends is done by another object.
            let this = match bare(&this) {
                V::Inst(c, _) if self.is_kind_of(*c, h.class) == Some(false) && self.w.def(h.class).sort != Sort::Trait => {
                    V::Inst(h.class, self.none.clone())
                }
                _ => this,
            };
            all.push(self.gives(g, Some(&this), &env, f, call));
        }
        any(all)
    }

    /// The method above this class by that name that says what it gives.
    fn said_above(&mut self, c: Id, m: Name) -> Option<Id> {
        let kin = self.kin(c);
        kin.0.iter().skip(1).find_map(|(up, _)| {
            let b = self.w.def(*up).methods.iter().find(|b| b.name == m)?;
            self.w.fun_at((up.0, b.fun)).ret.map(|_| (up.0, b.fun))
        })
    }

    /// What function `g` gives when it is called so.
    fn gives(&mut self, g: Id, this: Option<&V>, env: &[(Name, V)], f: u32, call: Ix) -> V {
        let w = self.w;
        let fun = w.fun_at(g);
        if (g.0 as usize) >= w.own
            && let Some(v) = self.built_in(fun, f, call)
        {
            return v;
        }
        let Some(ret) = fun.ret else {
            if fun.name.is_empty() && !fun.is_gen {
                let all = fun.gives.iter().map(|e| self.ex(g.0, *e)).collect();
                return match any(all) {
                    V::Never => V::Plain,
                    v => v,
                };
            }
            return V::Unknown;
        };
        let mut env: Vec<(Name, V)> = env.to_vec();
        if !fun.tparams.is_empty() {
            // What stands in the arguments says what the templates are.
            let args = w.nom(f).calls.get(call as usize);
            for (t, _) in &fun.tparams {
                let mut is = V::Never;
                if let Some(a) = args {
                    for (i, p) in fun.params.iter().enumerate() {
                        let Some(ty) = p.ty else { continue };
                        for e in a.exs.iter().skip(i).take(if p.rest { 9 } else { 1 }) {
                            let v = self.ex(f, *e);
                            if let Some(v) = self.matched(g.0, ty, &v, *t, 0) {
                                is = any(vec![is, v]);
                            }
                        }
                    }
                }
                env.push((*t, if is == V::Never { V::Unknown } else { is }));
            }
        }
        self.ty(g.0, ret, &Around { this, env: &env })
    }

    /// What template `n` is, where `v` is given for type `t`.
    fn matched(&mut self, f: u32, t: Ix, v: &V, n: Name, deep: u32) -> Option<V> {
        if deep > 8 {
            return None;
        }
        match &self.w.nom(f).tys[t as usize] {
            T::Param(m) if *m == n => Some(v.clone()),
            T::Name(t) => {
                let V::Static(c, a) = bare(v) else { return self.mentions(f, *t, n, 0).then_some(V::Unknown) };
                self.matched(f, *t, &V::Inst(*c, a.clone()), n, deep + 1)
            }
            T::Array(t) => {
                let V::Array(e) = v else { return self.mentions(f, *t, n, 0).then_some(V::Unknown) };
                self.matched(f, *t, e, n, deep + 1)
            }
            T::Union(all) | T::Both(all) => all.iter().find_map(|t| self.matched(f, *t, v, n, deep + 1)),
            T::Fn(t) => {
                if !self.mentions(f, *t, n, 0) {
                    return None;
                }
                let v = match v {
                    V::Closure(g) => self.gives(*g, None, &[], f, u32::MAX),
                    V::Fn(v) => (**v).clone(),
                    _ => V::Unknown,
                };
                self.matched(f, *t, &v, n, deep + 1)
            }
            T::Class(k, args) if !args.is_empty() => {
                let i = args.iter().position(|a| self.mentions(f, *a, n, 0))?;
                let c = self.w.class(f, *k)?;
                let V::Inst(k, a) = bare(v) else { return Some(V::Unknown) };
                let kin = self.kin_of(*k, a);
                let given = kin.0.iter().find(|x| x.0 == c).and_then(|x| x.1.get(i).cloned());
                match given {
                    Some(v) => self.matched(f, args[i], &v, n, deep + 1),
                    None => Some(V::Unknown),
                }
            }
            _ => None,
        }
    }

    fn mentions(&self, f: u32, t: Ix, n: Name, deep: u32) -> bool {
        deep < 8
            && match &self.w.nom(f).tys[t as usize] {
                T::Param(m) => *m == n,
                T::Name(t) | T::Array(t) | T::Fn(t) => self.mentions(f, *t, n, deep + 1),
                T::Union(all) | T::Both(all) | T::Class(_, all) => all.iter().any(|t| self.mentions(f, *t, n, deep + 1)),
                _ => false,
            }
    }

    /// PHP's own functions that hand on what is in an array.
    fn built_in(&mut self, fun: &Fun, f: u32, call: Ix) -> Option<V> {
        let a = self.w.nom(f).calls.get(call as usize)?;
        let mut arg = |i: usize| a.exs.get(i).map(|e| self.ex(f, *e));
        match &*fun.name {
            "array_filter"
            | "array_values"
            | "array_reverse"
            | "array_slice"
            | "array_unique"
            | "array_splice"
            | "array_diff"
            | "array_diff_key"
            | "array_intersect_key"
            | "array_pad"
            | "array_merge"
            | "array_replace" => match arg(0)? {
                v @ V::Array(_) if a.exs.len() < 2 || !matches!(&*fun.name, "array_merge" | "array_replace" | "array_pad") => Some(v),
                _ => None,
            },
            "current" | "reset" | "end" | "array_pop" | "array_shift" | "next" | "prev" | "array_find" => match arg(0)? {
                V::Array(v) => Some((*v).clone()),
                _ => None,
            },
            "array_map" => match (arg(0)?, a.exs.len()) {
                (V::Closure(g), 2) => {
                    let v = self.gives(g, None, &[], f, u32::MAX);
                    Some(V::Array(Rc::new(v)))
                }
                _ => None,
            },
            _ => None,
        }
    }

    /// The type of parameter `i` inside its function.
    fn param(&mut self, g: Id, i: Ix) -> V {
        let w = self.w;
        let fun = w.fun_at(g);
        let p = &fun.params[i as usize];
        let mut at = (g, p.ty);
        // One without a word about it is what the method it stands for says.
        if p.ty.is_none()
            && let Some(c) = fun.class
        {
            let kin = self.kin((g.0, c));
            let m = key(&fun.name);
            let above = kin.0.iter().skip(1).find_map(|(up, _)| {
                let b = w.def(*up).methods.iter().find(|b| b.name == m && !b.said && m != name("__construct"))?;
                let t = w.fun_at((up.0, b.fun)).params.get(i as usize)?.ty?;
                Some(((up.0, b.fun), Some(t)))
            });
            at = above.unwrap_or(at);
        }
        let (g, Some(t)) = at else { return V::Unknown };
        let fun = w.fun_at(g);
        // A template is at least what it is a kind of.
        let class = fun.class.map(|c| &w.def((g.0, c)).tparams);
        let env: Vec<(Name, V)> = fun
            .tparams
            .iter()
            .chain(class.into_iter().flatten())
            .map(|t| (t.0, t.1.map_or(V::Unknown, |t| self.ty(g.0, t, &Around { this: None, env: &[] }))))
            .collect();
        let v = self.ty(g.0, t, &Around { this: None, env: &env });
        if p.rest { V::Array(Rc::new(v)) } else { v }
    }

    fn each(&mut self, v: &V) -> V {
        match v {
            // Nothing was in it, and something may have been put there.
            V::Array(v) if **v == V::Never => V::Unknown,
            V::Array(v) => (**v).clone(),
            V::Any(vs) => {
                let all = vs.iter().filter(|v| **v != V::Plain).map(|v| self.each(v)).collect();
                any(all)
            }
            V::All(vs) => {
                let all: Vec<V> = vs.iter().map(|v| self.each(v)).collect();
                all.into_iter().find(|v| *v != V::Unknown).unwrap_or(V::Unknown)
            }
            V::Loose(v) => self.each(v),
            V::Soft(v) => soft(self.each(v)),
            V::Inst(c, args) => self.goes_through(*c, args, 0),
            V::Never => V::Never,
            _ => V::Unknown,
        }
    }

    /// What `foreach` over an object of this class gives.
    fn goes_through(&mut self, c: Id, args: &Rc<[V]>, deep: u32) -> V {
        const MANY: [Name; 6] = [
            name("traversable"),
            name("iterator"),
            name("iteratoraggregate"),
            name("generator"),
            name("arrayiterator"),
            name("arrayobject"),
        ];
        let kin = self.kin_of(c, args);
        for (k, a) in &kin.0 {
            if MANY.contains(&self.w.def(*k).key) && !a.is_empty() {
                return a.get(1).unwrap_or(&a[0]).clone();
            }
        }
        if deep > 3 {
            return V::Unknown;
        }
        let this = V::Inst(c, args.clone());
        for (m, whole) in [("getiterator", false), ("current", true)] {
            if let Some(h) = self.find(c, Want::Method, name(m))
                && (h.class.0 as usize) < self.w.own
            {
                let v = self.called(self.f, &this, name(m), u32::MAX);
                return match v {
                    v if whole => v,
                    V::Inst(k, a) if k != c => self.goes_through(k, &a, deep + 1),
                    _ => V::Unknown,
                };
            }
        }
        V::Unknown
    }

    fn at(&mut self, v: &V) -> V {
        match v {
            V::Array(v) => match &**v {
                // Nothing was in it, and something may have been put there.
                V::Never => V::Unknown,
                v => v.clone(),
            },
            V::Any(vs) => {
                let all = vs.iter().filter(|v| **v != V::Plain).map(|v| self.at(v)).collect();
                any(all)
            }
            V::Inst(c, _) => match self.find(*c, Want::Method, name("offsetget")) {
                Some(h) if (h.class.0 as usize) < self.w.own => self.called(self.f, v, name("offsetget"), u32::MAX),
                _ => V::Unknown,
            },
            V::Loose(v) => self.at(v),
            V::Soft(v) => soft(self.at(v)),
            _ => V::Unknown,
        }
    }

    /// `v`, known to be a `t`.
    fn narrow(&mut self, v: V, t: V) -> V {
        let t = bare(&t).clone();
        let V::Inst(want, _) = &t else {
            return match (&v, &t) {
                (V::Unknown, V::Any(_)) => t,
                _ => V::Loose(Rc::new(v)),
            };
        };
        match v {
            V::Unknown | V::Plain | V::Array(_) | V::Never | V::Fn(_) => t,
            V::Loose(v) => {
                let v = self.narrow((*v).clone(), t);
                V::Loose(Rc::new(v))
            }
            V::Soft(v) => self.narrow((*v).clone(), t),
            V::Inst(c, ref a) => match (self.is_kind_of(c, *want), self.is_kind_of(*want, c)) {
                (Some(true), _) => V::Inst(c, a.clone()),
                (_, Some(true)) => t,
                _ => V::All([v.clone(), t].into()),
            },
            V::Any(vs) => {
                // Those that already are, or else all of them made so.
                let mut are = vec![];
                for v in vs.iter() {
                    if let V::Inst(c, _) = bare(v)
                        && self.is_kind_of(*c, *want) == Some(true)
                    {
                        are.push(v.clone());
                    }
                }
                if are.is_empty() { t } else { any(are) }
            }
            V::All(ref vs) => {
                for v in vs.iter() {
                    if let V::Inst(c, _) = bare(v)
                        && self.is_kind_of(*c, *want) == Some(true)
                    {
                        return V::All(vs.clone());
                    }
                }
                self.both(vec![v, t])
            }
            v => V::Loose(Rc::new(v)),
        }
    }

    fn without(&mut self, v: V, t: &V) -> V {
        let t = bare(t);
        let V::Inst(no, _) = t else { return v };
        match v {
            V::Any(vs) => {
                let mut left = vec![];
                for v in vs.iter() {
                    let is = if let V::Inst(c, _) = bare(v) { self.is_kind_of(*c, *no) == Some(true) } else { false };
                    if !is {
                        left.push(v.clone());
                    }
                }
                any(left)
            }
            V::Inst(c, _) if self.is_kind_of(c, *no) == Some(true) => V::Never,
            v => v,
        }
    }
}
