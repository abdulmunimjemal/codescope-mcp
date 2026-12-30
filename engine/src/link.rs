//! Cross-file resolution: which definition does each reference mean?
//!
//! A reference is *proven* when scopes, imports and types lead to a definition.
//! When the receiver of `x.name` cannot be typed, the reference is *possible*:
//! it is reported as such, never silently dropped and never presented as fact.

use crate::facts::*;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Gid {
    pub file: u32,
    pub def: DefIx,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dest {
    File(u32),
    /// Resolves outside the project (npm package, runtime module).
    External,
    /// Looks like project code but was not found.
    Missing,
}

pub struct File {
    pub path: String,
    pub facts: FileFacts,
    pub dests: FxHashMap<Str, Dest>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Std {
    Array,
    Tuple,
    Map,
    Set,
    Promise,
    Record,
}

type Env = Option<Rc<Vec<((u32, SymIx), V)>>>;

/// What a value can be, as far as finding definitions is concerned.
#[derive(Debug, Clone)]
enum V {
    Unknown,
    /// Known to come from outside the project.
    Ext,
    Prim,
    Str,
    Inst(Gid, Rc<[V]>),
    Static(Gid),
    Shape(u32, ShapeIx, Env),
    Fn(u32, FnIx, Env),
    FnTy(u32, TyId, Env),
    Module(u32),
    Std(Std, Rc<[V]>),
    StdFn(Std, Str, Rc<[V]>),
    /// `Object.values`, `Promise.all`, ...
    GlobalFn(&'static str, Str),
    Union(Rc<[V]>),
}

fn union(vs: Vec<V>) -> V {
    let mut out: Vec<V> = vec![];
    for v in vs {
        match v {
            V::Prim => {}
            V::Union(u) => out.extend(u.iter().cloned()),
            v => out.push(v),
        }
    }
    match out.len() {
        0 => V::Prim,
        1 => out.pop().unwrap(),
        _ => {
            out.truncate(12);
            V::Union(out.into())
        }
    }
}

enum HitSrc {
    Member(u32, ShapeIx, usize, Env),
    Export(u32, Str),
}

#[derive(Default)]
struct Look {
    hits: Vec<(Vec<Gid>, HitSrc)>,
    values: Vec<V>,
    unknown: bool,
}

enum Exported {
    Defs(Vec<Gid>),
    Sym(u32, SymIx),
    Ex(u32, ExId),
    Module(u32),
    External,
    Missing,
}

#[derive(Debug, Clone, Copy)]
pub struct Edge {
    pub file: u32,
    pub rf: u32,
    pub to: Gid,
}

#[derive(Default)]
pub struct Links {
    pub edges: Vec<Edge>,
    /// `x.name` with an untypable receiver: (file, ref).
    pub possible: Vec<(u32, u32)>,
    /// member -> the same member on a base class or interface.
    pub overrides: Vec<(Gid, Gid)>,
}

pub fn link(files: &[File]) -> Links {
    let parts: Vec<Links> = files
        .par_iter()
        .enumerate()
        .fold(
            || (None, Links::default()),
            |(mut ev, mut out), (i, _)| {
                let e = ev.get_or_insert_with(|| SendEval(Eval::new(files)));
                e.0.link_file(i as u32, &mut out);
                (ev, out)
            },
        )
        .map(|(_, l)| l)
        .collect();
    let mut out = Links::default();
    for p in parts {
        out.edges.extend(p.edges);
        out.possible.extend(p.possible);
        out.overrides.extend(p.overrides);
    }
    out.edges.sort_unstable_by_key(|e| (e.to, e.file, e.rf));
    out.edges.dedup_by_key(|e| (e.to, e.file, e.rf));
    out.possible.sort_unstable();
    out.overrides.sort_unstable();
    out.overrides.dedup();
    out
}

/// `Eval` holds `Rc`s. Rayon moves a fold accumulator between threads only as a
/// whole, and no `Rc` inside is ever shared outside its own `Eval`.
struct SendEval<'g>(Eval<'g>);
unsafe impl Send for SendEval<'_> {}

const MAX_DEPTH: u32 = 80;
const MAX_STEPS: u32 = 60_000;

struct Eval<'g> {
    files: &'g [File],
    memo: FxHashMap<(u32, ExId), Option<V>>,
    ty_memo: FxHashMap<(u32, TyId), Option<V>>,
    depth: u32,
    steps: u32,
    /// A cycle or limit was hit below: the result is partial, do not cache it.
    tainted: bool,
}

impl<'g> Eval<'g> {
    fn new(files: &'g [File]) -> Self {
        Eval { files, memo: FxHashMap::default(), ty_memo: FxHashMap::default(), depth: 0, steps: 0, tainted: false }
    }

    fn facts(&self, f: u32) -> &'g FileFacts {
        &self.files[f as usize].facts
    }

    fn def(&self, g: Gid) -> &'g Def {
        &self.facts(g.file).defs[g.def as usize]
    }

    fn dest(&self, f: u32, spec: &str) -> Dest {
        self.files[f as usize].dests.get(spec).copied().unwrap_or(Dest::Missing)
    }

    // ── Entry points ──────────────────────────────────────────────────────

    fn link_file(&mut self, f: u32, out: &mut Links) {
        let facts = self.facts(f);
        for (i, r) in facts.refs.iter().enumerate() {
            self.steps = 0;
            self.tainted = false;
            let (defs, unknown) = self.resolve(f, r.target);
            for to in &defs {
                out.edges.push(Edge { file: f, rf: i as u32, to: *to });
            }
            if defs.is_empty() && unknown {
                out.possible.push((f, i as u32));
            }
        }
        for (i, d) in facts.defs.iter().enumerate() {
            let me = Gid { file: f, def: i as u32 };
            let Some(owner) = d.owner else { continue };
            let o = &facts.defs[owner as usize];
            if o.extends.is_none() && o.bases.is_empty() {
                continue;
            }
            self.steps = 0;
            for base in self.bases(Gid { file: f, def: owner }, &None) {
                let l = self.lookup(&base, &d.name);
                for (defs, _) in l.hits {
                    out.overrides.extend(defs.into_iter().filter(|b| *b != me).map(|b| (me, b)));
                }
            }
        }
    }

    fn resolve(&mut self, f: u32, t: Target) -> (Vec<Gid>, bool) {
        let facts = self.facts(f);
        match t {
            Target::Ex(e) => match &facts.exs[e as usize] {
                Ex::Sym(s) => (self.sym_defs(f, *s), false),
                Ex::Member(o, name) => {
                    let v = self.ex(f, *o);
                    self.member_defs(&v, name)
                }
                _ => (vec![], false),
            },
            Target::Ty(t) => match &facts.tys[t as usize] {
                Ty::Sym(s, _) => (self.sym_defs(f, *s), false),
                Ty::Qual(q, name) => (self.qual(f, *q, name), false),
                Ty::Index(o, Some(name)) => {
                    let v = self.ty(f, *o, &None);
                    self.member_defs(&v, name)
                }
                _ => (vec![], false),
            },
            Target::Spec(i) => {
                let (spec, name) = &facts.spec_refs[i as usize];
                match self.dest(f, spec) {
                    Dest::File(d) => (self.export_defs(d, name), false),
                    _ => (vec![], false),
                }
            }
        }
    }

    fn member_defs(&mut self, v: &V, name: &str) -> (Vec<Gid>, bool) {
        let l = self.lookup(v, name);
        let mut d: Vec<Gid> = l.hits.into_iter().flat_map(|(d, _)| d).collect();
        d.sort_unstable();
        d.dedup();
        (d, l.unknown)
    }

    // ── Modules ───────────────────────────────────────────────────────────

    fn export(&self, f: u32, name: &str, seen: &mut FxHashSet<(u32, Str)>) -> Exported {
        if !seen.insert((f, name.into())) {
            return Exported::Missing;
        }
        let facts = self.facts(f);
        for (n, e) in &facts.exports {
            if &**n != name {
                continue;
            }
            return match e {
                Export::Def(d) => Exported::Defs(vec![Gid { file: f, def: *d }]),
                Export::Sym(s) => self.sym_target(f, *s, seen),
                Export::Ex(e) => match facts.exs[*e as usize] {
                    Ex::Sym(s) => self.sym_target(f, s, seen),
                    _ => Exported::Ex(f, *e),
                },
                Export::Namespace(spec) => match self.dest(f, spec) {
                    Dest::File(d) => Exported::Module(d),
                    Dest::External => Exported::External,
                    Dest::Missing => Exported::Missing,
                },
                Export::From(spec, n) => match self.dest(f, spec) {
                    Dest::File(d) => self.export(d, n, seen),
                    Dest::External => Exported::External,
                    Dest::Missing => Exported::Missing,
                },
            };
        }
        let mut external = false;
        if name != "default" {
            for s in &facts.stars {
                match self.dest(f, s) {
                    Dest::File(d) => match self.export(d, name, seen) {
                        Exported::Missing => {}
                        Exported::External => external = true,
                        found => return found,
                    },
                    Dest::External => external = true,
                    Dest::Missing => {}
                }
            }
        }
        if external { Exported::External } else { Exported::Missing }
    }

    fn sym_target(&self, f: u32, s: SymIx, seen: &mut FxHashSet<(u32, Str)>) -> Exported {
        let sym = &self.facts(f).syms[s as usize];
        if !sym.defs.is_empty() {
            return Exported::Defs(sym.defs.iter().map(|&def| Gid { file: f, def }).collect());
        }
        match &sym.src {
            SymSrc::Import(spec, name) => match (self.dest(f, spec), name) {
                (Dest::External, _) => Exported::External,
                (Dest::Missing, _) => Exported::Missing,
                (Dest::File(d), ImportName::Namespace) => Exported::Module(d),
                (Dest::File(d), ImportName::Named(n)) => self.export(d, n, seen),
                (Dest::File(d), ImportName::Default) => match self.export(d, "default", seen) {
                    Exported::Missing => self.export(d, "module.exports", seen),
                    e => e,
                },
            },
            _ => Exported::Sym(f, s),
        }
    }

    fn export_defs(&self, f: u32, name: &str) -> Vec<Gid> {
        match self.export(f, name, &mut FxHashSet::default()) {
            Exported::Defs(d) => d,
            _ => vec![],
        }
    }

    fn sym_defs(&self, f: u32, s: SymIx) -> Vec<Gid> {
        match self.sym_target(f, s, &mut FxHashSet::default()) {
            Exported::Defs(d) => d,
            _ => vec![],
        }
    }

    fn exported_value(&mut self, e: Exported) -> V {
        match e {
            Exported::Defs(ds) => {
                let vs = ds.into_iter().filter_map(|g| self.is_value(g).then(|| self.def_value(g, &None))).collect();
                union(vs)
            }
            Exported::Sym(f, s) => self.sym_value(f, s),
            Exported::Ex(f, e) => self.ex(f, e),
            Exported::Module(d) => V::Module(d),
            Exported::External => V::Ext,
            Exported::Missing => V::Unknown,
        }
    }

    /// `A.B` in a type position.
    fn qual(&mut self, f: u32, left: TyId, name: &str) -> Vec<Gid> {
        let facts = self.facts(f);
        let m = match &facts.tys[left as usize] {
            Ty::Sym(s, _) => self.sym_target(f, *s, &mut FxHashSet::default()),
            _ => return vec![],
        };
        match m {
            Exported::Module(d) => self.export_defs(d, name),
            Exported::Defs(ds) => {
                let mut out = vec![];
                for g in ds {
                    out.extend(self.member_defs(&V::Static(g), name).0);
                }
                out
            }
            _ => vec![],
        }
    }

    // ── Values ────────────────────────────────────────────────────────────

    fn is_value(&self, g: Gid) -> bool {
        !matches!(self.def(g).kind, Kind::Interface | Kind::Type)
    }

    fn def_value(&mut self, g: Gid, env: &Env) -> V {
        let d = self.def(g);
        match d.kind {
            Kind::Class | Kind::Enum | Kind::Namespace => V::Static(g),
            Kind::Interface | Kind::Type => V::Unknown,
            _ => {
                if let Some(t) = d.ty {
                    return self.ty(g.file, t, env);
                }
                if let Some(fx) = d.func {
                    return V::Fn(g.file, fx, env.clone());
                }
                match d.init {
                    Some(e) => self.ex(g.file, e),
                    None => V::Unknown,
                }
            }
        }
    }

    fn sym_value(&mut self, f: u32, s: SymIx) -> V {
        let sym = &self.facts(f).syms[s as usize];
        if !sym.defs.is_empty() || matches!(sym.src, SymSrc::Import(..)) {
            let t = self.sym_target(f, s, &mut FxHashSet::default());
            return self.exported_value(t);
        }
        match &sym.src {
            SymSrc::Typed(t) => self.ty(f, *t, &None),
            SymSrc::Init(e) => self.ex(f, *e),
            SymSrc::Field(e, k) => {
                let v = self.ex(f, *e);
                self.member_value(&v, k)
            }
            SymSrc::FieldTy(t, k) => {
                let v = self.ty(f, *t, &None);
                self.member_value(&v, k)
            }
            SymSrc::Param(fx, i) => self.param_value(f, *fx, *i),
            SymSrc::ParamField(fx, i, k) => {
                let v = self.param_value(f, *fx, *i);
                self.member_value(&v, k)
            }
            SymSrc::AliasTy(t) => match &self.facts(f).tys[*t as usize] {
                Ty::Sym(s, _) if self.enter() => {
                    let v = self.sym_value(f, *s);
                    self.depth -= 1;
                    v
                }
                Ty::Qual(q, n) => {
                    let ds = self.qual(f, *q, n);
                    self.exported_value(Exported::Defs(ds))
                }
                _ => V::Unknown,
            },
            SymSrc::Import(..) | SymSrc::None | SymSrc::TypeParam(_) => V::Unknown,
        }
    }

    /// The type an untyped parameter gets from where its function is used.
    fn param_value(&mut self, f: u32, fx: FnIx, i: u32) -> V {
        let func = &self.facts(f).funcs[fx as usize];
        if let Some(t) = func.ctx_ty {
            let v = self.ty(f, t, &None);
            return self.param_of(&v, i);
        }
        let Some((callee, argi)) = func.ctx else { return V::Unknown };
        match self.ex(f, callee) {
            V::Fn(f2, fx2, env) => {
                let func2 = &self.facts(f2).funcs[fx2 as usize];
                match func2.params.get(argi as usize) {
                    Some((_, Some(t))) => {
                        let v = self.ty(f2, *t, &env);
                        self.param_of(&v, i)
                    }
                    _ => V::Unknown,
                }
            }
            V::FnTy(f2, t, env) => match &self.facts(f2).tys[t as usize] {
                Ty::Fn(ps, _) => match ps.get(argi as usize) {
                    Some(t) => {
                        let v = self.ty(f2, *t, &env);
                        self.param_of(&v, i)
                    }
                    None => V::Unknown,
                },
                _ => V::Unknown,
            },
            V::StdFn(s, name, a) if argi == 0 => {
                let first = |n: usize| a.get(n).cloned().unwrap_or(V::Unknown);
                match (s, &*name, i) {
                    (Std::Array | Std::Tuple, "reduce" | "reduceRight", 1) => self.elem(&V::Std(s, a.clone())),
                    (Std::Array | Std::Tuple, "reduce" | "reduceRight", _) => V::Unknown,
                    (Std::Array | Std::Tuple, "sort" | "toSorted", _) => self.elem(&V::Std(s, a.clone())),
                    (Std::Array | Std::Tuple, _, 0) => self.elem(&V::Std(s, a.clone())),
                    (Std::Array | Std::Tuple, _, 2) => V::Std(s, a.clone()),
                    (Std::Map, "forEach", 0) => first(1),
                    (Std::Map, "forEach", 1) => first(0),
                    (Std::Set, "forEach", 0 | 1) => first(0),
                    (Std::Promise, "then", 0) => first(0),
                    _ => V::Prim,
                }
            }
            V::Ext => V::Ext,
            _ => V::Unknown,
        }
    }

    fn param_of(&mut self, v: &V, i: u32) -> V {
        match v {
            V::FnTy(f, t, env) => match &self.facts(*f).tys[*t as usize] {
                Ty::Fn(ps, _) => match ps.get(i as usize) {
                    Some(t) => self.ty(*f, *t, env),
                    None => V::Unknown,
                },
                _ => V::Unknown,
            },
            V::Fn(f, fx, env) => match self.facts(*f).funcs[*fx as usize].params.get(i as usize) {
                Some((_, Some(t))) => self.ty(*f, *t, env),
                _ => V::Unknown,
            },
            V::Union(u) => {
                let vs = u
                    .iter()
                    .filter(|v| matches!(v, V::FnTy(..) | V::Fn(..)))
                    .map(|v| self.param_of(v, i))
                    .collect::<Vec<_>>();
                if vs.is_empty() { V::Unknown } else { union(vs) }
            }
            V::Ext => V::Ext,
            _ => V::Unknown,
        }
    }

    fn enter(&mut self) -> bool {
        self.steps += 1;
        if self.depth >= MAX_DEPTH || self.steps > MAX_STEPS {
            self.tainted = true;
            return false;
        }
        self.depth += 1;
        true
    }

    fn ex(&mut self, f: u32, e: ExId) -> V {
        match self.memo.get(&(f, e)) {
            Some(Some(v)) => return v.clone(),
            Some(None) => {
                self.tainted = true;
                return V::Unknown;
            }
            None => {}
        }
        if !self.enter() {
            return V::Unknown;
        }
        self.memo.insert((f, e), None);
        let outer = std::mem::replace(&mut self.tainted, false);
        let v = self.ex_new(f, e);
        self.depth -= 1;
        if self.tainted && self.depth > 0 {
            self.memo.remove(&(f, e));
        } else {
            self.memo.insert((f, e), Some(v.clone()));
        }
        self.tainted |= outer;
        v
    }

    fn ex_new(&mut self, f: u32, e: ExId) -> V {
        let facts = self.facts(f);
        match &facts.exs[e as usize] {
            Ex::Unknown => V::Unknown,
            Ex::Prim => V::Prim,
            Ex::Str => V::Str,
            Ex::Sym(s) => self.sym_value(f, *s),
            Ex::Global(_) => V::Ext,
            Ex::This(c) => self.this(f, *c),
            Ex::Super(c) => match c {
                ThisCtx::Inst(d) | ThisCtx::Static(d) => match facts.defs[*d as usize].extends {
                    Some(x) => match (self.ex(f, x), c) {
                        (V::Static(g), ThisCtx::Inst(_)) => V::Inst(g, Rc::new([])),
                        (v, _) => v,
                    },
                    None => V::Unknown,
                },
                _ => V::Unknown,
            },
            Ex::Member(o, name) => {
                if let Ex::Global(g) = &facts.exs[*o as usize] {
                    return global_member(g, name);
                }
                let v = self.ex(f, *o);
                self.member_value(&v, name)
            }
            Ex::Index(o) => {
                let v = self.ex(f, *o);
                self.index(&v)
            }
            Ex::Elem(o) => {
                let v = self.ex(f, *o);
                self.elem(&v)
            }
            Ex::Await(o) => {
                let v = self.ex(f, *o);
                awaited(v)
            }
            Ex::Call(c, args, targs) => {
                let v = self.ex(f, *c);
                self.call(&v, f, args, targs)
            }
            Ex::New(c, args, targs) => {
                if let Ex::Global(g) = &facts.exs[*c as usize] {
                    let ta: Vec<V> = targs.iter().map(|t| self.ty(f, *t, &None)).collect();
                    return match &**g {
                        "Map" | "WeakMap" => V::Std(Std::Map, pad(ta, 2)),
                        "Set" | "WeakSet" => {
                            if ta.is_empty()
                                && let Some(a) = args.first()
                            {
                                let v = self.ex(f, *a);
                                let e = self.elem(&v);
                                return V::Std(Std::Set, [e].into());
                            }
                            V::Std(Std::Set, pad(ta, 1))
                        }
                        "Array" => V::Std(Std::Array, pad(ta, 1)),
                        "Promise" => V::Std(Std::Promise, pad(ta, 1)),
                        "Proxy" => args.first().map_or(V::Unknown, |a| self.ex(f, *a)),
                        _ => V::Ext,
                    };
                }
                match self.ex(f, *c) {
                    V::Static(g) => {
                        let ta: Vec<V> = targs.iter().map(|t| self.ty(f, *t, &None)).collect();
                        V::Inst(g, ta.into())
                    }
                    V::Ext => V::Ext,
                    _ => V::Unknown,
                }
            }
            Ex::Array(xs) => {
                let vs = xs.iter().map(|x| self.ex(f, *x)).collect();
                if xs.is_empty() {
                    // `const xs = []` says nothing about what it will hold.
                    return V::Std(Std::Array, [V::Unknown].into());
                }
                V::Std(Std::Tuple, vs)
            }
            Ex::Obj(s) => V::Shape(f, *s, None),
            Ex::Fn(fx) => V::Fn(f, *fx, None),
            Ex::Class(d) => V::Static(Gid { file: f, def: *d }),
            Ex::OneOf(xs) => {
                let vs = xs.iter().map(|x| self.ex(f, *x)).collect();
                union(vs)
            }
            Ex::As(t) => self.ty(f, *t, &None),
            Ex::Module(spec) => match self.dest(f, spec) {
                Dest::File(d) => match self.export(d, "module.exports", &mut FxHashSet::default()) {
                    Exported::Missing => V::Module(d),
                    e => self.exported_value(e),
                },
                Dest::External => V::Ext,
                Dest::Missing => V::Unknown,
            },
        }
    }

    fn this(&mut self, f: u32, c: ThisCtx) -> V {
        match c {
            ThisCtx::None => V::Unknown,
            ThisCtx::Inst(def) => V::Inst(Gid { file: f, def }, Rc::new([])),
            ThisCtx::Static(def) => V::Static(Gid { file: f, def }),
            ThisCtx::Shape(s) => V::Shape(f, s, None),
        }
    }

    // ── Types ─────────────────────────────────────────────────────────────

    fn ty(&mut self, f: u32, t: TyId, env: &Env) -> V {
        if env.is_some() {
            if !self.enter() {
                return V::Unknown;
            }
            let v = self.ty_new(f, t, env);
            self.depth -= 1;
            return v;
        }
        match self.ty_memo.get(&(f, t)) {
            Some(Some(v)) => return v.clone(),
            Some(None) => {
                self.tainted = true;
                return V::Unknown;
            }
            None => {}
        }
        if !self.enter() {
            return V::Unknown;
        }
        self.ty_memo.insert((f, t), None);
        let outer = std::mem::replace(&mut self.tainted, false);
        let v = self.ty_new(f, t, env);
        self.depth -= 1;
        if self.tainted && self.depth > 0 {
            self.ty_memo.remove(&(f, t));
        } else {
            self.ty_memo.insert((f, t), Some(v.clone()));
        }
        self.tainted |= outer;
        v
    }

    fn ty_new(&mut self, f: u32, t: TyId, env: &Env) -> V {
        let facts = self.facts(f);
        match &facts.tys[t as usize] {
            Ty::Unknown => V::Unknown,
            Ty::Prim => V::Prim,
            Ty::Str => V::Str,
            Ty::Sym(s, args) => {
                if let Some(e) = env
                    && let Some((_, v)) = e.iter().find(|(k, _)| *k == (f, *s))
                {
                    return v.clone();
                }
                if let SymSrc::TypeParam(c) = &facts.syms[*s as usize].src {
                    return match c {
                        Some(c) => self.ty(f, *c, env),
                        None => V::Unknown,
                    };
                }
                match self.sym_target(f, *s, &mut FxHashSet::default()) {
                    Exported::Defs(ds) => {
                        let a: Vec<V> = args.iter().map(|t| self.ty(f, *t, env)).collect();
                        self.named(&ds, a.into())
                    }
                    Exported::External => V::Ext,
                    _ => V::Unknown,
                }
            }
            Ty::Global(n, args) => {
                let a: Vec<V> = args.iter().map(|t| self.ty(f, *t, env)).collect();
                self.global_ty(n, a)
            }
            Ty::Qual(q, n) => {
                let ds = self.qual(f, *q, n);
                if ds.is_empty() { V::Unknown } else { self.named(&ds, Rc::new([])) }
            }
            Ty::Typeof(e) => self.ex(f, *e),
            Ty::Array(t) => V::Std(Std::Array, [self.ty(f, *t, env)].into()),
            Ty::Tuple(ts) => V::Std(Std::Tuple, ts.iter().map(|t| self.ty(f, *t, env)).collect()),
            Ty::Union(ts) | Ty::Inter(ts) => {
                let vs = ts.iter().map(|t| self.ty(f, *t, env)).collect();
                union(vs)
            }
            Ty::Shape(s) => V::Shape(f, *s, env.clone()),
            Ty::Fn(..) => V::FnTy(f, t, env.clone()),
            Ty::This(c) => self.this(f, *c),
            Ty::Index(o, k) => {
                let v = self.ty(f, *o, env);
                match k {
                    Some(k) => self.member_value(&v, k),
                    None => self.index(&v),
                }
            }
            Ty::Module(spec, name) => match (self.dest(f, spec), name) {
                (Dest::File(d), None) => V::Module(d),
                (Dest::File(d), Some(n)) => {
                    let ds = self.export_defs(d, n);
                    self.named(&ds, Rc::new([]))
                }
                (Dest::External, _) => V::Ext,
                _ => V::Unknown,
            },
        }
    }

    /// A type name applied to arguments.
    fn named(&mut self, ds: &[Gid], args: Rc<[V]>) -> V {
        let mut vs = vec![];
        for &g in ds {
            let d = self.def(g);
            match d.kind {
                Kind::Class | Kind::Interface => vs.push(V::Inst(g, args.clone())),
                Kind::Type => {
                    if let Some(t) = d.ty {
                        let env = self.bind(g.file, &d.tparams, &args);
                        vs.push(self.ty(g.file, t, &env));
                    }
                }
                Kind::Enum => vs.push(V::Prim),
                _ => {}
            }
        }
        if vs.is_empty() { V::Unknown } else { union(vs) }
    }

    fn bind(&self, f: u32, ps: &[SymIx], args: &[V]) -> Env {
        if ps.is_empty() || args.is_empty() {
            return None;
        }
        Some(Rc::new(ps.iter().zip(args).map(|(p, a)| ((f, *p), a.clone())).collect()))
    }

    fn global_ty(&mut self, n: &str, a: Vec<V>) -> V {
        let first = a.first().cloned().unwrap_or(V::Unknown);
        match n {
            "Array" | "ReadonlyArray" | "Iterable" | "AsyncIterable" | "Iterator" | "AsyncIterator" | "Generator"
            | "AsyncGenerator" | "IterableIterator" | "AsyncIterableIterator" | "ArrayLike" => {
                V::Std(Std::Array, [first].into())
            }
            "Map" | "ReadonlyMap" | "WeakMap" => V::Std(Std::Map, pad(a, 2)),
            "Set" | "ReadonlySet" | "WeakSet" => V::Std(Std::Set, pad(a, 1)),
            "Promise" | "PromiseLike" => V::Std(Std::Promise, [first].into()),
            "Record" => V::Std(Std::Record, pad(a, 2)),
            "Partial" | "Required" | "Readonly" | "Pick" | "Omit" | "NonNullable" | "Extract" | "Exclude"
            | "ThisType" | "NoInfer" => first,
            "Awaited" => awaited(first),
            "ReturnType" => self.call(&first, 0, &[], &[]),
            "InstanceType" => match first {
                V::Static(g) => V::Inst(g, Rc::new([])),
                _ => V::Unknown,
            },
            "Function" => V::Unknown,
            _ => V::Ext,
        }
    }

    // ── Members ───────────────────────────────────────────────────────────

    /// Base types of a class or interface instance.
    fn bases(&mut self, g: Gid, env: &Env) -> Vec<V> {
        let d = self.def(g);
        let mut out = vec![];
        if let Some(e) = d.extends {
            out.push(match self.ex(g.file, e) {
                V::Static(b) => V::Inst(b, Rc::new([])),
                v => v,
            });
        }
        for b in &d.bases {
            out.push(self.ty(g.file, *b, env));
        }
        out
    }

    fn lookup(&mut self, v: &V, name: &str) -> Look {
        let mut l = Look::default();
        self.look(v, name, &mut l, 0);
        l
    }

    /// Returns whether `name` was found on `v`.
    fn look(&mut self, v: &V, name: &str, out: &mut Look, d: u32) -> bool {
        if d > 24 {
            out.unknown = true;
            return false;
        }
        match v {
            V::Unknown => {
                out.unknown = true;
                false
            }
            V::Ext | V::Prim => {
                out.values.push(V::Ext);
                false
            }
            V::Str => {
                out.values.push(V::StdFn(Std::Array, format!("str.{name}").into(), Rc::new([])));
                true
            }
            V::Union(u) => {
                let mut any = false;
                let mut inner = Look::default();
                for v in u.iter() {
                    any |= self.look(v, name, &mut inner, d + 1);
                }
                out.unknown |= inner.unknown && !any;
                out.hits.extend(inner.hits);
                out.values.extend(inner.values);
                any
            }
            V::Inst(g, args) => {
                let def = self.def(*g);
                let env = self.bind(g.file, &def.tparams, args);
                if let Some(s) = def.shape
                    && self.shape_member(g.file, s, name, false, &env, out, d)
                {
                    return true;
                }
                // `implements` is only a promise the class itself must keep.
                let is_class = def.kind == Kind::Class;
                let n = def.extends.is_some() as usize;
                let bases = self.bases(*g, &env);
                let mut open = false;
                for (i, b) in bases.iter().enumerate() {
                    if is_class && i >= n {
                        break;
                    }
                    if self.look(b, name, out, d + 1) {
                        return true;
                    }
                    open |= matches!(b, V::Ext);
                }
                if !open {
                    out.unknown = true;
                }
                false
            }
            V::Static(g) => {
                let def = self.def(*g);
                if let Some(s) = def.shape
                    && self.shape_member(g.file, s, name, true, &None, out, d)
                {
                    return true;
                }
                match def.extends {
                    Some(e) => {
                        let b = self.ex(g.file, e);
                        self.look(&b, name, out, d + 1)
                    }
                    None => {
                        if !matches!(name, "name" | "prototype" | "length") {
                            out.unknown = true;
                        }
                        false
                    }
                }
            }
            V::Shape(f, s, env) => {
                if self.shape_member(*f, *s, name, false, env, out, d) {
                    return true;
                }
                let sh = &self.facts(*f).shapes[*s as usize];
                if let Some(t) = sh.index {
                    let v = self.ty(*f, t, env);
                    out.values.push(v);
                    return true;
                }
                out.unknown = true;
                false
            }
            V::Module(f) => {
                let e = self.export(*f, name, &mut FxHashSet::default());
                match &e {
                    Exported::Missing if name == "then" => {
                        out.values.push(V::StdFn(Std::Promise, name.into(), [V::Module(*f)].into()));
                        return true;
                    }
                    Exported::Missing => {
                        out.unknown = true;
                        return false;
                    }
                    _ => {}
                }
                let defs = if let Exported::Defs(d) = e { d } else { vec![] };
                out.hits.push((defs, HitSrc::Export(*f, name.into())));
                true
            }
            V::Std(s, a) => {
                let v = match (s, name.parse::<usize>()) {
                    (Std::Tuple, Ok(i)) => a.get(i).cloned().unwrap_or(V::Unknown),
                    (Std::Array, Ok(_)) => a.first().cloned().unwrap_or(V::Unknown),
                    (Std::Record, _) => a.get(1).cloned().unwrap_or(V::Unknown),
                    _ => V::StdFn(*s, name.into(), a.clone()),
                };
                out.values.push(v);
                true
            }
            V::Fn(..) | V::FnTy(..) => {
                out.values.push(match name {
                    "bind" | "call" | "apply" => V::GlobalFn("Function", name.into()),
                    _ => V::Ext,
                });
                if !matches!(name, "bind" | "call" | "apply" | "name" | "length" | "toString") {
                    out.unknown = true;
                }
                false
            }
            V::StdFn(..) | V::GlobalFn(..) => {
                out.values.push(V::Ext);
                false
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_member(
        &mut self,
        f: u32,
        s: ShapeIx,
        name: &str,
        is_static: bool,
        env: &Env,
        out: &mut Look,
        d: u32,
    ) -> bool {
        let sh = &self.facts(f).shapes[s as usize];
        let mut found = false;
        for (i, m) in sh.members.iter().enumerate() {
            if m.is_static == is_static && &*m.name == name {
                let defs = m.def.map(|def| Gid { file: f, def }).into_iter().collect();
                out.hits.push((defs, HitSrc::Member(f, s, i, env.clone())));
                found = true;
            }
        }
        if found {
            return true;
        }
        for e in sh.spreads.iter().rev() {
            let v = self.ex(f, *e);
            if self.look(&v, name, out, d + 1) {
                return true;
            }
        }
        false
    }

    fn member_value(&mut self, v: &V, name: &str) -> V {
        if !self.enter() {
            return V::Unknown;
        }
        let l = self.lookup(v, name);
        let mut vs = l.values;
        let mut seen = 0;
        for (_, h) in l.hits {
            match h {
                HitSrc::Export(f, n) => {
                    let e = self.export(f, &n, &mut FxHashSet::default());
                    vs.push(self.exported_value(e));
                }
                HitSrc::Member(f, s, i, env) => {
                    let facts = self.facts(f);
                    let m = &facts.shapes[s as usize].members[i];
                    let def = m.def.map(|d| &facts.defs[d as usize]);
                    let v = if let Some(t) = m.ty {
                        self.ty(f, t, &env)
                    } else if let Some(fx) = def.and_then(|d| d.func) {
                        seen += 1;
                        if seen > 1 {
                            continue; // further overloads of the same method
                        }
                        let v = V::Fn(f, fx, env);
                        if m.accessor { self.call(&v, f, &[], &[]) } else { v }
                    } else if let Some(e) = m.ex {
                        self.ex(f, e)
                    } else {
                        V::Unknown
                    };
                    vs.push(v);
                }
            }
        }
        self.depth -= 1;
        if vs.is_empty() || (l.unknown && vs.iter().all(|v| matches!(v, V::Ext))) {
            return V::Unknown;
        }
        union(vs)
    }

    fn elem(&mut self, v: &V) -> V {
        match v {
            V::Std(Std::Array | Std::Set, a) => a.first().cloned().unwrap_or(V::Unknown),
            V::Std(Std::Tuple, a) => union(a.to_vec()),
            V::Std(Std::Map, a) => V::Std(Std::Tuple, a.clone()),
            V::Union(u) => {
                let vs = u.iter().map(|v| self.elem(v)).collect();
                union(vs)
            }
            V::Ext => V::Ext,
            V::Str => V::Str,
            _ => V::Unknown,
        }
    }

    fn index(&mut self, v: &V) -> V {
        match v {
            V::Std(Std::Record, a) => a.get(1).cloned().unwrap_or(V::Unknown),
            V::Shape(f, s, env) => {
                let sh = &self.facts(*f).shapes[*s as usize];
                if let Some(t) = sh.index {
                    return self.ty(*f, t, env);
                }
                // `table[key]`: one of the entries.
                if sh.members.is_empty() || sh.members.len() > 40 {
                    return V::Unknown;
                }
                let names: Vec<&Str> = sh.members.iter().map(|m| &m.name).collect();
                let vs = names.into_iter().map(|n| self.member_value(v, n)).collect();
                union(vs)
            }
            v => self.elem(v),
        }
    }

    // ── Calls ─────────────────────────────────────────────────────────────

    fn call(&mut self, callee: &V, f: u32, args: &[ExId], targs: &[TyId]) -> V {
        if !self.enter() {
            return V::Unknown;
        }
        let v = self.call_new(callee, f, args, targs);
        self.depth -= 1;
        v
    }

    fn arg(&mut self, f: u32, args: &[ExId], i: usize) -> V {
        args.get(i).map_or(V::Unknown, |a| self.ex(f, *a))
    }

    /// What a callback argument returns.
    fn callback(&mut self, f: u32, args: &[ExId], i: usize) -> V {
        let v = self.arg(f, args, i);
        self.call(&v, f, &[], &[])
    }

    fn call_new(&mut self, callee: &V, f: u32, args: &[ExId], targs: &[TyId]) -> V {
        match callee {
            V::Fn(cf, fx, env) => {
                let func = &self.facts(*cf).funcs[*fx as usize];
                if let Some(r) = func.ret {
                    let env = self.infer(*cf, func, env, f, args, targs);
                    return self.ty(*cf, r, &env);
                }
                if !func.has_body {
                    return V::Unknown;
                }
                let vs: Vec<V> = func.rets.iter().map(|r| self.ex(*cf, *r)).collect();
                let v = union(vs);
                if func.is_gen {
                    return V::Std(Std::Array, [V::Unknown].into());
                }
                if func.is_async { V::Std(Std::Promise, [awaited(v)].into()) } else { v }
            }
            V::FnTy(cf, t, env) => match &self.facts(*cf).tys[*t as usize] {
                Ty::Fn(_, r) => self.ty(*cf, *r, env),
                _ => V::Unknown,
            },
            V::Shape(sf, s, env) => match self.facts(*sf).shapes[*s as usize].call {
                Some(t) => self.ty(*sf, t, env),
                None => V::Unknown,
            },
            V::Inst(g, a) => {
                let d = self.def(*g);
                let env = self.bind(g.file, &d.tparams, a);
                match d.shape.and_then(|s| self.facts(g.file).shapes[s as usize].call) {
                    Some(t) => self.ty(g.file, t, &env),
                    None => V::Unknown,
                }
            }
            V::StdFn(s, name, a) => self.std_call(*s, name, a, f, args),
            V::GlobalFn(g, name) => match (*g, &**name) {
                ("Promise", "all" | "allSettled") => {
                    let v = match self.arg(f, args, 0) {
                        V::Std(Std::Tuple, a) => V::Std(Std::Tuple, a.iter().cloned().map(awaited).collect()),
                        v => V::Std(Std::Array, [awaited(self.elem(&v))].into()),
                    };
                    V::Std(Std::Promise, [v].into())
                }
                ("Promise", "race" | "any") => {
                    let v = self.arg(f, args, 0);
                    V::Std(Std::Promise, [awaited(self.elem(&v))].into())
                }
                ("Promise", "resolve") => V::Std(Std::Promise, [awaited(self.arg(f, args, 0))].into()),
                ("Object", "values") => {
                    let v = self.arg(f, args, 0);
                    V::Std(Std::Array, [self.index(&v)].into())
                }
                ("Object", "entries") => {
                    let v = self.arg(f, args, 0);
                    let t = V::Std(Std::Tuple, [V::Str, self.index(&v)].into());
                    V::Std(Std::Array, [t].into())
                }
                ("Object", "freeze" | "seal") => self.arg(f, args, 0),
                ("Object", "assign") => {
                    let vs = (0..args.len()).map(|i| self.arg(f, args, i)).collect();
                    union(vs)
                }
                ("Array", "from") => {
                    if args.len() > 1 {
                        return V::Std(Std::Array, [self.callback(f, args, 1)].into());
                    }
                    let v = self.arg(f, args, 0);
                    V::Std(Std::Array, [self.elem(&v)].into())
                }
                _ => V::Unknown,
            },
            V::Union(u) => {
                let vs = u.iter().map(|v| self.call(v, f, args, targs)).collect();
                union(vs)
            }
            V::Ext => {
                // `wrap(projectThing)` may hand the thing back.
                for i in 0..args.len() {
                    if matches!(self.arg(f, args, i), V::Inst(..) | V::Static(_) | V::Fn(..) | V::Shape(..) | V::Module(_)) {
                        return V::Unknown;
                    }
                }
                V::Ext
            }
            _ => V::Unknown,
        }
    }

    /// Bind a generic function's parameters from explicit or argument types.
    fn infer(&mut self, cf: u32, func: &'g Func, env: &Env, f: u32, args: &[ExId], targs: &[TyId]) -> Env {
        if func.tparams.is_empty() {
            return env.clone();
        }
        let mut out: Vec<((u32, SymIx), V)> = env.as_ref().map(|e| e.to_vec()).unwrap_or_default();
        for (i, &tp) in func.tparams.iter().enumerate() {
            if let Some(t) = targs.get(i) {
                let v = self.ty(f, *t, &None);
                out.push(((cf, tp), v));
                continue;
            }
            for (pi, (_, pt)) in func.params.iter().enumerate() {
                let (Some(pt), true) = (pt, pi < args.len()) else { continue };
                let av = self.arg(f, args, pi);
                if let Some(v) = self.unify(cf, *pt, tp, av, 0) {
                    out.push(((cf, tp), v));
                    break;
                }
            }
        }
        if out.is_empty() { None } else { Some(Rc::new(out)) }
    }

    /// If parameter type `t` mentions type parameter `tp`, read it off `v`.
    fn unify(&mut self, f: u32, t: TyId, tp: SymIx, v: V, d: u32) -> Option<V> {
        if d > 6 {
            return None;
        }
        match &self.facts(f).tys[t as usize] {
            Ty::Sym(s, _) if *s == tp => Some(v),
            Ty::Array(e) => {
                let v = self.elem(&v);
                self.unify(f, *e, tp, v, d + 1)
            }
            Ty::Fn(_, r) => {
                let v = self.call(&v, f, &[], &[]);
                self.unify(f, *r, tp, v, d + 1)
            }
            Ty::Global(n, a) if &**n == "Promise" => {
                let e = *a.first()?;
                self.unify(f, e, tp, awaited(v), d + 1)
            }
            Ty::Global(n, a) if matches!(&**n, "Iterable" | "ReadonlyArray" | "Array" | "Set") => {
                let e = *a.first()?;
                let v = self.elem(&v);
                self.unify(f, e, tp, v, d + 1)
            }
            Ty::Union(ts) => ts.iter().find_map(|t| self.unify(f, *t, tp, v.clone(), d + 1)),
            _ => None,
        }
    }

    fn std_call(&mut self, s: Std, name: &str, a: &Rc<[V]>, f: u32, args: &[ExId]) -> V {
        let me = V::Std(s, a.clone());
        let at = |i: usize| a.get(i).cloned().unwrap_or(V::Unknown);
        match (s, name) {
            (_, "str.split" | "str.match") => V::Std(Std::Array, [V::Str].into()),
            (_, n) if n.starts_with("str.") => V::Str,
            (Std::Array | Std::Tuple, "find" | "findLast" | "pop" | "shift" | "at") => self.elem(&me),
            (
                Std::Array | Std::Tuple,
                "filter" | "slice" | "reverse" | "sort" | "toSorted" | "toReversed" | "splice" | "values" | "concat"
                | "with" | "fill",
            ) => V::Std(Std::Array, [self.elem(&me)].into()),
            (Std::Array | Std::Tuple, "map") => V::Std(Std::Array, [self.callback(f, args, 0)].into()),
            (Std::Array | Std::Tuple, "flatMap") => {
                let v = self.callback(f, args, 0);
                V::Std(Std::Array, [self.elem(&v)].into())
            }
            (Std::Array | Std::Tuple, "flat") => {
                let e = self.elem(&me);
                V::Std(Std::Array, [self.elem(&e)].into())
            }
            (Std::Array | Std::Tuple, "entries") => {
                let e = self.elem(&me);
                V::Std(Std::Array, [V::Std(Std::Tuple, [V::Prim, e].into())].into())
            }
            (Std::Array | Std::Tuple, "reduce" | "reduceRight") => {
                if args.len() > 1 { self.arg(f, args, 1) } else { self.elem(&me) }
            }
            (Std::Array | Std::Tuple, "join") => V::Str,
            (Std::Map, "get") => at(1),
            (Std::Map, "values") => V::Std(Std::Array, [at(1)].into()),
            (Std::Map, "keys") => V::Std(Std::Array, [at(0)].into()),
            (Std::Map, "entries") => V::Std(Std::Array, [V::Std(Std::Tuple, a.clone())].into()),
            (Std::Map, "set") | (Std::Set, "add") => me,
            (Std::Set, "values" | "keys") => V::Std(Std::Array, [at(0)].into()),
            (Std::Promise, "then") => {
                let v = self.callback(f, args, 0);
                V::Std(Std::Promise, [awaited(v)].into())
            }
            (Std::Promise, "catch" | "finally") => me,
            _ => V::Prim,
        }
    }
}

fn pad(mut a: Vec<V>, n: usize) -> Rc<[V]> {
    while a.len() < n {
        a.push(V::Unknown);
    }
    a.into()
}

fn awaited(v: V) -> V {
    match v {
        V::Std(Std::Promise, a) => a.first().cloned().unwrap_or(V::Unknown),
        V::Union(u) => union(u.iter().cloned().map(awaited).collect()),
        v => v,
    }
}

fn global_member(g: &str, name: &str) -> V {
    match (g, name) {
        ("Promise", "all" | "allSettled" | "race" | "any" | "resolve") => V::GlobalFn("Promise", name.into()),
        ("Object", "values" | "entries" | "assign" | "freeze" | "seal") => V::GlobalFn("Object", name.into()),
        ("Array", "from") => V::GlobalFn("Array", name.into()),
        ("globalThis" | "window" | "self" | "global", _) => V::Unknown,
        _ => V::Ext,
    }
}
