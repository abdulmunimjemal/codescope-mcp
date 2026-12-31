//! What type every value inside a function has, worked out from top to bottom as the
//! compiler does: unknown types get a number, and what is learned about them is written
//! down where it is learned. Methods are looked up through references, `Deref` and the
//! traits that can be used there.
//!
//! It never says that types do not fit. What it cannot tell is `UNKNOWN`, which fits
//! everything, and nothing is claimed about a value of such a type.

use super::names::*;
use super::ty::Ty;
use super::ty::*;
use super::*;
use crate::link::Gid;
use rustc_hash::{FxHashMap, FxHashSet};
use std::rc::Rc;

/// The outermost thing of a type, to find what is implemented for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Head {
    Adt(It),
    Prim(Prim),
    Ref,
    Ptr,
    Slice,
    Array,
    Tuple,
    Fn,
    Never,
    Dyn,
    /// Any type, by a parameter: `impl<T> A for T`.
    Any,
    Odd,
}

/// An `impl` block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Im {
    pub file: u32,
    pub ix: Ix,
    pub head: Head,
}

/// Something in an `impl X {}`.
#[derive(Debug, Clone, Copy)]
pub struct Cand {
    pub im: Im,
    pub it: It,
}

/// Traits and types of the library that the language itself knows of.
#[derive(Debug, Default, Clone)]
pub struct Known {
    pub of: FxHashMap<&'static str, It>,
}

impl Known {
    fn is(&self, n: &str, i: It) -> bool {
        self.of.get(n) == Some(&i)
    }

    fn get(&self, n: &str) -> Option<It> {
        self.of.get(n).copied()
    }
}

const KNOWN: &[(&str, &str)] = &[
    ("Option", "option"),
    ("Result", "result"),
    ("Vec", "vec"),
    ("String", "string"),
    ("Box", "boxed"),
    ("Iterator", "iter"),
    ("IntoIterator", "iter"),
    ("Deref", "ops"),
    ("Fn", "ops"),
    ("FnMut", "ops"),
    ("FnOnce", "ops"),
    ("AsyncFn", "ops"),
    ("AsyncFnMut", "ops"),
    ("AsyncFnOnce", "ops"),
    ("Future", "future"),
    ("IntoFuture", "future"),
    ("Index", "ops"),
    ("Neg", "ops"),
    ("Not", "ops"),
    ("Add", "ops"),
    ("Sub", "ops"),
    ("Mul", "ops"),
    ("Div", "ops"),
    ("Rem", "ops"),
    ("BitAnd", "ops"),
    ("BitOr", "ops"),
    ("BitXor", "ops"),
    ("Shl", "ops"),
    ("Shr", "ops"),
    ("Range", "ops"),
    ("RangeFrom", "ops"),
    ("RangeTo", "ops"),
    ("RangeInclusive", "ops"),
    ("RangeToInclusive", "ops"),
    ("RangeFull", "ops"),
    ("Clone", "clone"),
    ("Copy", "marker"),
    ("Sized", "marker"),
    ("Send", "marker"),
    ("Sync", "marker"),
    ("Unpin", "marker"),
    ("Destruct", "marker"),
    ("PointeeSized", "marker"),
    ("MetaSized", "marker"),
    ("Tuple", "marker"),
    ("Freeze", "marker"),
    ("UnwindSafe", "panic"),
    ("RefUnwindSafe", "panic"),
    ("Any", "any"),
    ("Debug", "fmt"),
    ("Default", "default"),
    ("PartialEq", "cmp"),
    ("Eq", "cmp"),
    ("PartialOrd", "cmp"),
    ("Ord", "cmp"),
    ("Hash", "hash"),
    ("CStr", "ffi"),
    ("Arguments", "fmt"),
];

const OUTPUT: Name = name("Output");
const SELF_TY: Name = name("Self");
const SELF: Name = name("self");

/// What is implemented for what, over all crates.
#[derive(Default)]
pub struct Table {
    pub by_trait: FxHashMap<It, Vec<Im>>,
    /// The same by what they are for: `Clone` alone has thousands.
    pub by_head: FxHashMap<(It, Head), Vec<Im>>,
    /// What types have by themselves, by name.
    pub own: FxHashMap<Name, Vec<Cand>>,
    /// What traits have, by name: the trait and the item.
    pub traits: FxHashMap<Name, Vec<(It, It)>>,
    pub derives: FxHashMap<It, Vec<It>>,
    pub known: Known,
    /// Items and traits of `impl`s for a type that could not be made out.
    pub astray: FxHashSet<(u32, Name)>,
    pub strays: FxHashSet<(u32, It)>,
}

/// The answer to "is this trait implemented for that".
#[derive(Clone)]
enum Sel {
    Yes(Option<(Im, Sub)>),
    No,
    Maybe,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sort {
    Any,
    Int,
    Float,
}

/// How far `a.b` got.
#[derive(Debug)]
pub enum Pick {
    Found(Box<Found>),
    /// Every type on the way is known and none has it.
    Absent,
    /// The same, but a trait nobody here knows is imported.
    Doubt,
    /// It is there and may not be used here.
    Hidden(It),
    Unknown,
}

#[derive(Debug)]
pub struct Found {
    pub it: It,
    pub sub: Sub,
    /// What `Self` is.
    pub me: Ty,
    pub via: Option<It>,
    pub sure: bool,
    /// When not sure: another of this name may be meant.
    pub rival: bool,
}

/// What was found out about the references of one file.
#[derive(Default)]
pub struct Out {
    pub edges: Vec<(Ix, Gid)>,
    pub possible: Vec<Ix>,
    pub absent: Vec<Ix>,
    pub inherited: Vec<Ix>,
    pub undeclared: Vec<Ix>,
    /// At, of what, and why.
    pub misfits: Vec<(Ix, Gid, String)>,
    pub lacks: Vec<(u32, Gid, Option<Gid>, bool)>,
    pub limited: u32,
}

type Env = Rc<Vec<(Ty, B)>>;

/// Works out types; one for each thread.
pub struct Infer<'w, 'a> {
    pub w: &'w World<'a>,
    pub n: Names<'w, 'a>,
    pub tab: &'w Table,
    pool: Pool,
    lowered: FxHashMap<(u32, Ix), Ty>,
    lowering: Vec<(u32, Ix)>,
    bounds: FxHashMap<(u32, Ix), Option<B>>,
    // Of the function at hand:
    vars: Vec<(Option<Ty>, Sort)>,
    trail: Vec<u32>,
    vague: bool,
    env: Env,
    locals: Vec<(Name, Ty)>,
    closures: Vec<(Vec<Ty>, Ty)>,
    pending: Vec<(Ty, B)>,
    ret: Ty,
    loops: Vec<Option<Ty>>,
    /// The scope and file at hand.
    m: ModId,
    f: u32,
    base: ModId,
    /// The trait this is part of, or of an `impl` of.
    here: Option<It>,
    /// That trait is not known: any method may be one of its.
    strange: bool,
    fuel: u32,
    /// What was selected before for types with nothing open.
    chosen: FxHashMap<(Ty, It, Box<[Ty]>), Sel>,
    choosing: Vec<(Ty, It, Box<[Ty]>)>,
    depth: u32,
    /// Macros called as statements in this function, which may declare what they like.
    softs: Vec<Ix>,
    /// Types with bounds that lead nowhere.
    fuzzy: FxHashSet<Ty>,
    given: Option<(u32, Rc<FxHashSet<Name>>)>,
    pub out: Out,
    /// Types seen, for debugging.
    pub notes: Option<Vec<(Ix, String)>>,
}

fn gid(w: &World, i: It) -> Option<Gid> {
    w.item(i).def.map(|def| Gid { file: i.file, def })
}

impl<'w, 'a> Infer<'w, 'a> {
    pub fn new(w: &'w World<'a>, tab: &'w Table) -> Self {
        Infer {
            w,
            n: Names::new(w),
            tab,
            pool: Pool::default(),
            lowered: Default::default(),
            lowering: vec![],
            bounds: Default::default(),
            vars: vec![],
            trail: vec![],
            vague: false,
            env: Env::default(),
            locals: vec![],
            closures: vec![],
            pending: vec![],
            ret: UNKNOWN,
            loops: vec![],
            m: 0,
            f: 0,
            base: 0,
            here: None,
            strange: false,
            fuel: 0,
            chosen: Default::default(),
            choosing: vec![],
            depth: 0,
            softs: vec![],
            fuzzy: FxHashSet::default(),
            given: None,
            out: Out::default(),
            notes: None,
        }
    }

    fn k(&self, t: Ty) -> &K {
        self.pool.get(t)
    }

    fn mk(&mut self, k: K) -> Ty {
        self.pool.add(k)
    }

    fn known(&self, n: &str) -> Option<It> {
        self.tab.known.get(n)
    }

    fn adt(&mut self, n: &str, args: &[Ty]) -> Ty {
        let Some(i) = self.known(n) else { return UNKNOWN };
        let all = self.fill(i, args.to_vec(), false);
        self.mk(K::Adt(i, all.into()))
    }

    fn reference(&mut self, t: Ty) -> Ty {
        self.mk(K::Ref(false, t))
    }

    fn var(&mut self, s: Sort) -> Ty {
        self.vars.push((None, s));
        let v = self.vars.len() as u32 - 1;
        self.mk(K::Var(v))
    }

    // ── types as written ────────────────────────────────────────────────────

    /// The type numbered `t` in `file`. Holes are filled by `hole`, or unknown.
    pub fn lower(&mut self, file: u32, t: Ix, holes: bool) -> Ty {
        let r = self.w.rs(file);
        if t as usize >= r.tys.len() {
            return UNKNOWN;
        }
        let holes = holes && has_hole(r, t, 0);
        if !holes {
            if let Some(t) = self.lowered.get(&(file, t)) {
                return *t;
            }
            // `type A = B; type B = A;`
            if self.lowering.contains(&(file, t)) || self.lowering.len() > 60 {
                return UNKNOWN;
            }
            self.lowering.push((file, t));
        }
        let ty = self.lower_inner(file, t, holes);
        if !holes {
            self.lowering.pop();
            self.lowered.insert((file, t), ty);
        }
        ty
    }

    fn lower_inner(&mut self, file: u32, t: Ix, holes: bool) -> Ty {
        let r = self.w.rs(file);
        let k = match &r.tys[t as usize] {
            T::Unknown => return UNKNOWN,
            T::Infer => return if holes { self.var(Sort::Any) } else { UNKNOWN },
            T::Never => return NEVER,
            T::Path(p) => return self.path_type(file, *p, holes),
            T::Ref(m, t) => K::Ref(*m, self.lower(file, *t, holes)),
            T::Ptr(t) => K::Ptr(self.lower(file, *t, holes)),
            T::Slice(t) => K::Slice(self.lower(file, *t, holes)),
            T::Array(t) => K::Array(self.lower(file, *t, holes)),
            T::Tuple(ts) => K::Tuple(ts.iter().map(|t| self.lower(file, *t, holes)).collect()),
            T::Fn(ts, ret) => {
                let a = ts.iter().map(|t| self.lower(file, *t, holes)).collect();
                K::Fn(a, ret.map_or(UNIT, |r| self.lower(file, r, holes)))
            }
            T::Dyn(b) => {
                let n = b.iter().filter(|b| !b.maybe).count();
                let b = self.all_bounds(file, b, UNKNOWN);
                if b.len() < n {
                    return UNKNOWN;
                }
                K::Dyn(b)
            }
            T::Impl(b) => {
                let n = b.iter().filter(|b| !b.maybe).count();
                let b = self.all_bounds(file, b, UNKNOWN);
                if b.len() < n {
                    return UNKNOWN;
                }
                K::Opaque(b)
            }
        };
        self.mk(k)
    }

    fn all_bounds(&mut self, file: u32, b: &[Bound], me: Ty) -> Box<[B]> {
        b.iter().filter(|b| !b.maybe).filter_map(|b| self.bound_for(file, b.path, me)).collect()
    }

    /// Remembers `me` where it is said to be something nobody here knows.
    fn bound_for(&mut self, file: u32, p: Ix, me: Ty) -> Option<B> {
        let b = self.bound(file, p, me);
        if b.is_none() && me != UNKNOWN {
            self.fuzzy.insert(me);
        }
        b
    }

    /// `Trait<..>` as written at path `p`, for type `me`.
    fn bound(&mut self, file: u32, p: Ix, me: Ty) -> Option<B> {
        let had = self.bounds.get(&(file, p)).cloned();
        let b = match had {
            Some(b) => b?,
            None => {
                self.bounds.insert((file, p), None);
                let b = self.bound_inner(file, p);
                self.bounds.insert((file, p), b.clone());
                b?
            }
        };
        let g = self.w.item(b.of).gens;
        Some(self.pool.subst_bound(&b, &Sub(vec![(b.of.file, g, vec![], Some(me))])))
    }

    fn bound_inner(&mut self, file: u32, p: Ix) -> Option<B> {
        let r = self.w.rs(file);
        let path = &r.paths[p as usize];
        let m = self.scope_of(file, path.scope)?;
        let of = match self.n.walk(m, path, Ns::Type, false).end {
            End::Found(all) => all.iter().find_map(|(r, _)| match r {
                Res::Item(i, _) if matches!(self.w.item(*i).what, What::Trait { .. }) => Some(*i),
                _ => None,
            })?,
            _ => return None,
        };
        let mut b = B { of, args: [].into(), named: [].into() };
        let mut args = vec![];
        if let Some(a) = path.segs.last().and_then(|s| r.args.get(s.args as usize)) {
            if let Some((ts, ret)) = &a.call {
                let ts = ts.iter().map(|t| self.lower(file, *t, false)).collect();
                args = vec![self.mk(K::Tuple(ts))];
                let ret = ret.map_or(UNIT, |r| self.lower(file, r, false));
                b.named = [(OUTPUT, ret)].into();
            } else {
                args = a.tys.iter().map(|t| self.lower(file, *t, false)).collect();
                b.named = a.named.iter().map(|(n, t)| (*n, self.lower(file, *t, false))).collect();
            }
        }
        let g = &self.w.rs(of.file).gens[self.w.item(of).gens as usize];
        for x in args.len()..g.params.len() {
            args.push(match g.params[x].default {
                Some(d) => self.lower(of.file, d, false),
                None => UNKNOWN,
            });
        }
        b.args = args.into();
        Some(b)
    }

    fn scope_of(&self, file: u32, s: Ix) -> Option<ModId> {
        if file == self.f && self.fuel > 0 {
            return Some(self.base + s);
        }
        self.w.at(file, s, self.w.insts.get(self.w.of_file[self.f as usize].first().copied().unwrap_or(0) as usize)?.krate)
    }

    /// The type parameter called `n` at `around`.
    pub fn param(&self, file: u32, around: Ix, n: Name) -> Option<(Ix, u32, bool)> {
        let r = self.w.rs(file);
        let mut at = Some(around);
        while let Some(a) = at {
            let a = r.around[a as usize];
            if let Some(i) = r.gens[a.gens as usize].params.iter().position(|p| p.name == n) {
                return Some((a.gens, i as u32, r.gens[a.gens as usize].params[i].is_const));
            }
            at = a.up;
        }
        None
    }

    /// What `Self` is at `around`.
    fn me(&mut self, file: u32, around: Ix) -> Ty {
        let r = self.w.rs(file);
        let mut at = Some(around);
        while let Some(a) = at {
            let a = r.around[a as usize];
            match a.me {
                Me::Impl(i) => {
                    let t = r.impls[i as usize].ty;
                    return self.lower(file, t, false);
                }
                Me::Item(i) => {
                    if let What::Trait { .. } = r.items[i as usize].what {
                        return self.mk(K::Param(file, a.gens, ME));
                    }
                    let args = (0..r.gens[a.gens as usize].params.len() as u32).map(|x| K::Param(file, a.gens, x)).collect::<Vec<_>>();
                    let args = args.into_iter().map(|k| self.mk(k)).collect();
                    return self.mk(K::Adt(It { file, ix: i }, args));
                }
                Me::None => at = a.up,
            }
        }
        UNKNOWN
    }

    fn path_type(&mut self, file: u32, p: Ix, holes: bool) -> Ty {
        let r = self.w.rs(file);
        let path = &r.paths[p as usize];
        let Some(m) = self.scope_of(file, path.scope) else { return UNKNOWN };
        let segs = &path.segs;
        let (mut ty, mut i) = match path.start {
            Start::Of(t, 0) => (self.lower(file, t, holes), 0),
            Start::Of(t, n) => {
                let me = self.lower(file, t, holes);
                let Some(last) = segs.get(n as usize) else { return UNKNOWN };
                let Some(b) = self.bound_of(file, m, &segs[..n as usize], me) else { return UNKNOWN };
                (self.mk(K::Proj(me, Some(b.of), last.name, b.args)), n as usize + 1)
            }
            Start::Plain if segs[0].name == SELF_TY => (self.me(file, path.around), 1),
            Start::Plain if let Some((g, x, is_const)) = self.param(file, path.around, segs[0].name) => {
                (if is_const { UNKNOWN } else { self.mk(K::Param(file, g, x)) }, 1)
            }
            _ => match self.n.walk(m, path, Ns::Type, false).end {
                End::Found(all) => {
                    let args = segs.last().map_or(NO, |s| s.args);
                    if segs.len() == 1
                        && all.iter().any(|(r, _)| matches!(r, Res::Mod(_)))
                        && let Some(p) = prim(segs[0].name)
                    {
                        return self.mk(K::Prim(p));
                    }
                    let [(res, _)] = all[..] else { return UNKNOWN };
                    // `Enum::<T>::A`
                    let args = match res {
                        Res::Variant(..) if args == NO && segs.len() > 1 => segs[segs.len() - 2].args,
                        _ => args,
                    };
                    return self.res_type(res, file, args, holes);
                }
                End::Of(res, at) => (self.res_type(res, file, segs[at - 1].args, holes), at),
                _ => return UNKNOWN,
            },
        };
        while let Some(s) = segs.get(i) {
            ty = self.inner_type(file, path.around, ty, s.name, i == 1 && segs[0].name == SELF_TY);
            i += 1;
        }
        ty
    }

    /// Bound of the first segments of `<T as these>::x`.
    fn bound_of(&mut self, file: u32, m: ModId, segs: &[Seg], me: Ty) -> Option<B> {
        let start = if segs[0].name == 0 { Start::Global } else { Start::Plain };
        let segs = if segs[0].name == 0 { &segs[1..] } else { segs };
        let End::Found(all) = self.n.walk_segs(m, start, segs, Ns::Type, false).end else { return None };
        let of = all.iter().find_map(|(r, _)| match r {
            Res::Item(i, _) if matches!(self.w.item(*i).what, What::Trait { .. }) => Some(*i),
            _ => None,
        })?;
        let r = self.w.rs(file);
        let mut args: Vec<Ty> = match segs.last().and_then(|s| r.args.get(s.args as usize)) {
            Some(a) => a.tys.iter().map(|t| self.lower(file, *t, false)).collect(),
            None => vec![],
        };
        let g = &self.w.rs(of.file).gens[self.w.item(of).gens as usize];
        for x in args.len()..g.params.len() {
            let d = g.params[x].default.map_or(UNKNOWN, |d| self.lower(of.file, d, false));
            args.push(self.pool.subst(d, &Sub(vec![(of.file, self.w.item(of).gens, vec![], Some(me))])));
        }
        Some(B { of, args: args.into(), named: [].into() })
    }

    /// `T::Name`
    fn inner_type(&mut self, file: u32, around: Ix, of: Ty, n: Name, by_self: bool) -> Ty {
        let r = self.w.rs(file);
        // `Self::Item` in an `impl` that says what it is.
        if by_self {
            let mut at = Some(around);
            while let Some(a) = at {
                let a = r.around[a as usize];
                if let Me::Impl(i) = a.me {
                    let items = &r.impls[i as usize].items;
                    if let Some(x) = items.iter().find(|x| r.items[**x as usize].name == n)
                        && let What::Alias { ty: Some(t), .. } = r.items[*x as usize].what
                    {
                        let t = self.lower(file, t, false);
                        return self.without(t, file, r.items[*x as usize].gens);
                    }
                    if let Some(p) = r.impls[i as usize].of
                        && let Some(b) = self.bound(file, p, of)
                    {
                        return match self.owner_of(b.of, n, 0) {
                            Some(t) => self.mk(K::Proj(of, Some(t), n, if t == b.of { b.args } else { [].into() })),
                            None => UNKNOWN,
                        };
                    }
                }
                if let Me::Item(i) = a.me
                    && let What::Trait { .. } = r.items[i as usize].what
                {
                    let me = It { file, ix: i };
                    let to = self.owner_of(me, n, 0);
                    let args: Vec<K> = match to {
                        Some(t) if t == me => (0..r.gens[a.gens as usize].params.len() as u32).map(|x| K::Param(file, a.gens, x)).collect(),
                        _ => vec![],
                    };
                    let args = args.into_iter().map(|k| self.mk(k)).collect();
                    return self.mk(K::Proj(of, to, n, args));
                }
                at = a.up;
            }
        }
        let mut to = None;
        let mut args: Box<[Ty]> = [].into();
        if let K::Param(..) = self.k(of) {
            for (t, b) in self.written_bounds(file, around, of) {
                if t == of
                    && let Some(o) = self.owner_of(b.of, n, 0)
                {
                    to = Some(o);
                    if o == b.of {
                        args = b.args.clone();
                    }
                    if let Some((_, t)) = b.named.iter().find(|x| x.0 == n) {
                        return *t;
                    }
                }
            }
        }
        self.mk(K::Proj(of, to, n, args))
    }

    /// The trait that declares type `n`: this one, or one it is based on.
    fn owner_of(&mut self, t: It, n: Name, deep: u32) -> Option<It> {
        let What::Trait { supers, items } = &self.w.item(t).what else { return None };
        let r = self.w.rs(t.file);
        if items.iter().any(|i| r.items[*i as usize].name == n && matches!(r.items[*i as usize].what, What::Alias { .. })) {
            return Some(t);
        }
        if deep > 8 {
            return None;
        }
        supers.iter().find_map(|b| {
            let b = self.bound(t.file, b.path, UNKNOWN)?;
            self.owner_of(b.of, n, deep + 1)
        })
    }

    /// The bounds written at `around` that are about parameter `of`, or all.
    fn written_bounds(&mut self, file: u32, around: Ix, of: Ty) -> Vec<(Ty, B)> {
        let r = self.w.rs(file);
        let mut out = vec![];
        let mut at = Some(around);
        while let Some(a) = at {
            let a = r.around[a as usize];
            let g = &r.gens[a.gens as usize];
            for (i, p) in g.params.iter().enumerate() {
                let me = self.mk(K::Param(file, a.gens, i as u32));
                if of != UNKNOWN && me != of {
                    continue;
                }
                for b in p.bounds.iter().filter(|b| !b.maybe) {
                    out.extend(self.bound_for(file, b.path, me).map(|b| (me, b)));
                }
            }
            for (t, bs) in &g.wheres {
                // Only `T: ..` helps to find out what `T::X` is, and asking for more goes round.
                if of != UNKNOWN && !self.is_plain(file, *t, of) {
                    continue;
                }
                let me = self.lower(file, *t, false);
                for b in bs.iter().filter(|b| !b.maybe) {
                    out.extend(self.bound_for(file, b.path, me).map(|b| (me, b)));
                }
            }
            if let Me::Item(i) = a.me
                && let What::Trait { .. } = r.items[i as usize].what
            {
                let me = self.mk(K::Param(file, a.gens, ME));
                if of == UNKNOWN || me == of {
                    let args = (0..g.params.len() as u32).map(|x| self.mk(K::Param(file, a.gens, x))).collect();
                    out.push((me, B { of: It { file, ix: i }, args, named: [].into() }));
                }
            }
            at = a.up;
        }
        out
    }

    /// Is this type written as just the parameter `of`?
    fn is_plain(&self, file: u32, t: Ix, of: Ty) -> bool {
        let r = self.w.rs(file);
        let T::Path(p) = r.tys[t as usize] else { return false };
        let p = &r.paths[p as usize];
        let [s] = &p.segs[..] else { return false };
        match (self.k(of), s.name) {
            (K::Param(_, _, ME), SELF_TY) => true,
            (K::Param(_, g, i), n) => self.param(file, p.around, n).is_some_and(|x| (x.0, x.1) == (*g, *i)),
            _ => false,
        }
    }

    /// The type that a name found stands for, with arguments `args` of `file`.
    fn res_type(&mut self, res: Res, file: u32, args: Ix, holes: bool) -> Ty {
        let given: Vec<Ty> = match self.w.rs(file).args.get(args as usize) {
            Some(a) => a.tys.iter().map(|t| self.lower(file, *t, holes)).collect(),
            None => vec![],
        };
        match res {
            Res::Prim(p) => self.mk(K::Prim(p)),
            Res::Mod(_) => UNKNOWN,
            Res::Variant(i, ..) => {
                let a = self.fill(i, given, holes);
                self.mk(K::Adt(i, a.into()))
            }
            Res::Item(i, _) => {
                let it = self.w.item(i);
                match &it.what {
                    What::Struct(_) | What::Enum(_) | What::Union(_) => {
                        let a = self.fill(i, given, holes);
                        self.mk(K::Adt(i, a.into()))
                    }
                    What::Alias { ty: Some(t), .. } if !it.open => {
                        let a = self.fill(i, given, holes);
                        let t = self.lower(i.file, *t, false);
                        self.pool.subst(t, &Sub(vec![(i.file, it.gens, a, None)]))
                    }
                    What::Trait { .. } => {
                        let b = B { of: i, args: given.into(), named: [].into() };
                        self.mk(K::Dyn([b].into()))
                    }
                    _ => UNKNOWN,
                }
            }
        }
    }

    /// Arguments for all parameters of `i`: those given, the defaults, or holes.
    fn fill(&mut self, i: It, mut given: Vec<Ty>, holes: bool) -> Vec<Ty> {
        let gens = self.w.item(i).gens;
        let g = &self.w.rs(i.file).gens[gens as usize];
        let none = given.is_empty();
        given.truncate(g.params.len());
        for x in given.len()..g.params.len() {
            let t = match g.params[x].default {
                Some(d) if !(holes && none) => {
                    let d = self.lower(i.file, d, false);
                    self.pool.subst(d, &Sub(vec![(i.file, gens, given.clone(), None)]))
                }
                _ if holes => self.var(Sort::Any),
                _ => UNKNOWN,
            };
            given.push(t);
        }
        given
    }

    // ── making types the same ───────────────────────────────────────────────

    /// `t`, or what is known to stand in its place.
    fn see(&mut self, t: Ty) -> Ty {
        let mut t = t;
        for _ in 0..40 {
            match self.k(t) {
                K::Var(v) => match self.vars[*v as usize].0 {
                    Some(x) => t = x,
                    None => return t,
                },
                K::Proj(me, of, n, args) => {
                    let (me, of, n, args) = (*me, *of, *n, args.clone());
                    match self.project(me, of, n, &args) {
                        Some(x) if x != t => t = x,
                        _ => return t,
                    }
                }
                _ => return t,
            }
        }
        UNKNOWN
    }

    fn bind(&mut self, v: u32, t: Ty) {
        self.vars[v as usize].0 = Some(t);
        self.trail.push(v);
    }

    fn mentions(&mut self, t: Ty, v: u32, deep: u32) -> bool {
        if !self.pool.has_var(t) {
            return false;
        }
        if deep > 30 {
            return true;
        }
        if let K::Var(x) = *self.k(t) {
            return match self.vars[x as usize].0 {
                Some(t) => self.mentions(t, v, deep + 1),
                None => x == v,
            };
        }
        let mut parts = vec![];
        self.pool.map(t, &mut |_, x| {
            parts.push(x);
            x
        });
        parts.into_iter().any(|p| self.mentions(p, v, deep + 1))
    }

    /// Makes both the same as far as that goes, and says whether it did.
    fn unify(&mut self, a: Ty, b: Ty) -> bool {
        if self.fuel == 0 || self.depth > 60 {
            self.vague = true;
            return true;
        }
        self.depth += 1;
        let r = self.unify_inner(a, b);
        self.depth -= 1;
        r
    }

    fn unify_inner(&mut self, a: Ty, b: Ty) -> bool {
        self.fuel -= 1;
        let (a, b) = (self.see(a), self.see(b));
        if a == b {
            self.vague |= self.pool.has_unknown(a);
            return true;
        }
        match (self.k(a).clone(), self.k(b).clone()) {
            (K::Var(x), K::Var(y)) => match (self.vars[x as usize].1, self.vars[y as usize].1) {
                (Sort::Any, _) => {
                    self.bind(x, b);
                    true
                }
                (_, Sort::Any) => {
                    self.bind(y, a);
                    true
                }
                (p, q) if p == q => {
                    self.bind(x, b);
                    true
                }
                _ => false,
            },
            (K::Var(x), k) => self.fill_in(x, b, &k),
            (k, K::Var(y)) => self.fill_in(y, a, &k),
            (K::Unknown, _) | (_, K::Unknown) => {
                self.vague = true;
                true
            }
            (K::Never, _) | (_, K::Never) => true,
            (K::Proj(..), _) | (_, K::Proj(..)) => {
                if self.pool.has_var(a) || self.pool.has_var(b) || self.pool.has_unknown(a) || self.pool.has_unknown(b) {
                    self.vague = true;
                    return true;
                }
                false
            }
            (K::Adt(i, x), K::Adt(j, y)) => i == j && self.each(&x, &y),
            (K::Tuple(x), K::Tuple(y)) => x.len() == y.len() && self.each(&x, &y),
            (K::Ref(_, x), K::Ref(_, y)) | (K::Ptr(x), K::Ptr(y)) | (K::Slice(x), K::Slice(y)) | (K::Array(x), K::Array(y)) => {
                self.unify(x, y)
            }
            (K::Fn(x, r), K::Fn(y, s)) => x.len() == y.len() && self.each(&x, &y) && self.unify(r, s),
            (K::Fn(x, r), K::Closure(c)) | (K::Closure(c), K::Fn(x, r)) => {
                let (y, s) = self.closures[c as usize].clone();
                x.len() == y.len() && self.each(&x, &y) && self.unify(r, s)
            }
            (K::Dyn(x), K::Dyn(y)) | (K::Opaque(x), K::Opaque(y)) => {
                x.len() == y.len()
                    && x.iter().zip(y.iter()).all(|(x, y)| {
                        x.of == y.of && self.each(&x.args, &y.args) && {
                            let named =
                                |s: &mut Self, (n, t): &(Name, Ty)| y.named.iter().find(|m| m.0 == *n).is_none_or(|m| s.unify(*t, m.1));
                            x.named.iter().all(|n| named(self, n))
                        }
                    })
            }
            _ => false,
        }
    }

    fn fill_in(&mut self, v: u32, t: Ty, k: &K) -> bool {
        let fits = match (self.vars[v as usize].1, k) {
            (Sort::Any, _) | (_, K::Unknown | K::Never) => true,
            (Sort::Int, K::Prim(Prim::Num(n))) => *n < 12,
            (Sort::Float, K::Prim(Prim::Num(n))) => *n >= 12,
            _ => false,
        };
        if let K::Never = k {
            return true;
        }
        if fits && self.mentions(t, v, 0) {
            self.vague = true;
            return true;
        }
        if fits {
            self.bind(v, t);
        }
        fits
    }

    fn each(&mut self, x: &[Ty], y: &[Ty]) -> bool {
        x.iter().zip(y).all(|(x, y)| self.unify(*x, *y))
    }

    /// Runs `f`, and forgets what it learned unless that says to keep it.
    fn trying<X>(&mut self, f: impl FnOnce(&mut Self) -> (X, bool)) -> X {
        let (trail, was) = (self.trail.len(), self.vague);
        self.vague = false;
        let (x, keep) = f(self);
        if !keep {
            for v in self.trail.drain(trail..) {
                self.vars[v as usize].0 = None;
            }
        }
        self.vague = was;
        x
    }

    /// A value of `got` goes where `want` is wanted.
    fn coerce(&mut self, got: Ty, want: Ty) {
        if want == UNKNOWN || got == NEVER {
            return;
        }
        let (g, w) = (self.see(got), self.see(want));
        if g == w || g == NEVER {
            return;
        }
        let ok = self.trying(|s| {
            let ok = s.unify(g, w);
            (ok, ok)
        });
        // `&String` for `&str`, `&Vec<T>` for `&[T]`: what is inside says something still.
        if !ok && let (K::Ref(_, a), K::Ref(_, b)) = (self.k(g).clone(), self.k(w).clone()) {
            let b = self.see(b);
            for t in self.steps(a).0.into_iter().skip(1) {
                let done = self.trying(|s| {
                    let ok = s.unify(t, b);
                    (ok, ok)
                });
                if done {
                    break;
                }
            }
        }
    }

    // ── traits ──────────────────────────────────────────────────────────────

    fn head(&mut self, t: Ty) -> Head {
        match self.k(t) {
            K::Adt(i, _) => Head::Adt(*i),
            K::Prim(p) => Head::Prim(*p),
            K::Ref(..) => Head::Ref,
            K::Ptr(_) => Head::Ptr,
            K::Slice(_) => Head::Slice,
            K::Array(_) => Head::Array,
            K::Tuple(_) => Head::Tuple,
            K::Fn(..) | K::Closure(_) => Head::Fn,
            K::Never => Head::Never,
            K::Dyn(_) => Head::Dyn,
            K::Param(..) | K::Proj(..) => Head::Any,
            _ => Head::Odd,
        }
    }

    pub fn head_of(&mut self, file: u32, t: Ix) -> Head {
        let t = self.lower(file, t, false);
        self.head(t)
    }

    /// Parameters of an `impl` as new numbers.
    fn open_impl(&mut self, im: Im) -> Sub {
        let r = self.w.rs(im.file);
        let i = &r.impls[im.ix as usize];
        let n = r.gens[i.gens as usize].params.len();
        let vars = (0..n).map(|_| self.var(Sort::Any)).collect();
        Sub(vec![(im.file, i.gens, vars, None)])
    }

    /// Is `im` for type `t`? Learns its parameters if so.
    fn fits(&mut self, im: Im, t: Ty) -> Option<Sub> {
        let h = self.head(t);
        let near = match (im.head, h) {
            (Head::Any, _) => true,
            (Head::Prim(Prim::Num(n)), Head::Odd) => match *self.k(t) {
                K::Var(v) => match self.vars[v as usize].1 {
                    Sort::Int => n < 12,
                    Sort::Float => n >= 12,
                    Sort::Any => true,
                },
                _ => false,
            },
            (a, b) => a == b,
        };
        if !near {
            return None;
        }
        self.fuel = self.fuel.saturating_sub(1);
        let sub = self.open_impl(im);
        let me = self.lower(im.file, self.w.rs(im.file).impls[im.ix as usize].ty, false);
        let me = self.pool.subst(me, &sub);
        (self.same_ref(me, t) && self.unify(me, t)).then_some(sub)
    }

    /// `&T` and `&mut T` are two types where an `impl` is looked for.
    fn same_ref(&mut self, a: Ty, b: Ty) -> bool {
        let (a, b) = (self.see(a), self.see(b));
        !matches!((self.k(a), self.k(b)), (K::Ref(x, _), K::Ref(y, _)) if x != y)
    }

    /// Is trait `of` with `args` implemented for `t`?
    fn select(&mut self, t: Ty, of: It, args: &[Ty], deep: u32) -> Sel {
        let t = self.see(t);
        // Of a type with nothing to be found out, the answer stays the same.
        let plain = |s: &Self, t: Ty| !s.pool.has_var(t) && !matches!(s.k(t), K::Closure(_));
        if !plain(self, t) || !args.iter().all(|a| plain(self, *a)) {
            return self.select_new(t, of, args, deep);
        }
        let key = (t, of, Box::<[Ty]>::from(args));
        if let Some(s) = self.chosen.get(&key) {
            return s.clone();
        }
        if self.choosing.contains(&key) {
            return Sel::Maybe;
        }
        self.choosing.push(key.clone());
        let s = self.select_new(t, of, args, deep);
        self.choosing.pop();
        // What was cut short may come out otherwise when it is asked first.
        let cut = self.fuel == 0 || matches!(s, Sel::Maybe) && deep > 0;
        let s = match s {
            Sel::Yes(Some((im, mut sub))) => {
                for t in sub.0[0].2.iter_mut() {
                    *t = self.settled(*t, 0);
                }
                if sub.0[0].2.iter().any(|t| self.pool.has_var(*t)) {
                    return Sel::Yes(Some((im, sub)));
                }
                Sel::Yes(Some((im, sub)))
            }
            s => s,
        };
        if !cut {
            self.chosen.insert(key, s.clone());
        }
        s
    }

    /// `t` with all that is known by now put in.
    fn settled(&mut self, t: Ty, deep: u32) -> Ty {
        let t = self.see(t);
        if !self.pool.has_var(t) || deep > 20 || matches!(self.k(t), K::Var(_)) {
            return t;
        }
        let k = t;
        let mut parts = vec![];
        self.pool.map(k, &mut |_, x| {
            parts.push(x);
            x
        });
        let parts: Vec<Ty> = parts.into_iter().map(|x| self.settled(x, deep + 1)).collect();
        let mut i = 0;
        self.pool.map(k, &mut |_, _| {
            i += 1;
            parts[i - 1]
        })
    }

    fn select_new(&mut self, t: Ty, of: It, args: &[Ty], deep: u32) -> Sel {
        self.fuel = self.fuel.saturating_sub(1);
        if self.fuel == 0 || deep > 7 {
            return Sel::Maybe;
        }
        let known = &self.tab.known;
        let is = |n: &str| known.is(n, of);
        if [
            "Sized",
            "Send",
            "Sync",
            "Unpin",
            "Destruct",
            "PointeeSized",
            "MetaSized",
            "Tuple",
            "Freeze",
            "UnwindSafe",
            "RefUnwindSafe",
            "Any",
        ]
        .iter()
        .any(|n| is(n))
        {
            return Sel::Yes(None);
        }
        let callable = ["Fn", "FnMut", "FnOnce", "AsyncFn", "AsyncFnMut", "AsyncFnOnce"].iter().any(|n| is(n));
        match self.k(t).clone() {
            K::Unknown | K::Never => return Sel::Maybe,
            K::Var(v) if self.vars[v as usize].1 == Sort::Any => return Sel::Maybe,
            // `1` whose size is still open: what every number can do.
            K::Var(v) if args.is_empty() => {
                let some = if self.vars[v as usize].1 == Sort::Int { [0, 11] } else { [12, 13] };
                let can = some.map(|n| {
                    let t = self.mk(K::Prim(Prim::Num(n)));
                    self.select(t, of, &[], deep + 1)
                });
                return match can {
                    [Sel::Yes(_), Sel::Yes(_)] => Sel::Yes(None),
                    [Sel::No, Sel::No] => Sel::No,
                    _ => Sel::Maybe,
                };
            }
            K::Closure(_) | K::Fn(..) if callable => {
                if let Some(a) = args.first() {
                    let ps = match self.k(t).clone() {
                        K::Closure(c) => self.closures[c as usize].0.clone(),
                        K::Fn(ps, _) => ps.to_vec(),
                        _ => vec![],
                    };
                    let ps = self.mk(K::Tuple(ps.into()));
                    self.unify(ps, *a);
                }
                return Sel::Yes(None);
            }
            K::Closure(_) => return if is("Clone") || is("Copy") { Sel::Maybe } else { self.by_impl(t, of, args, deep) },
            K::Param(..) | K::Dyn(_) | K::Opaque(_) | K::Proj(..) => {
                let bs = self.bounds_of(t);
                let mut found = false;
                for b in bs.iter().filter(|b| b.of == of) {
                    let ok = self.trying(|s| {
                        let ok = s.each(&b.args, args);
                        (ok, ok)
                    });
                    if ok {
                        found = true;
                        break;
                    }
                }
                if found {
                    return Sel::Yes(None);
                }
                if self.pool.has_var(t) {
                    return Sel::Maybe;
                }
            }
            K::Tuple(ts) if is("Clone") || is("Copy") => {
                let all: Vec<Sel> = ts.iter().map(|t| self.select(*t, of, &[], deep + 1)).collect();
                if all.iter().any(|s| matches!(s, Sel::No)) {
                    return Sel::No;
                }
                return if all.iter().all(|s| matches!(s, Sel::Yes(_))) { Sel::Yes(None) } else { Sel::Maybe };
            }
            K::Array(e) if is("Clone") || is("Copy") => return self.select(e, of, &[], deep + 1),
            K::Fn(..) if is("Clone") || is("Copy") => return Sel::Yes(None),
            K::Adt(i, ts) if self.tab.derives.get(&i).is_some_and(|d| d.contains(&of)) => {
                let mut sure = true;
                for t in ts.iter() {
                    match self.select(*t, of, &[], deep + 1) {
                        Sel::No => return Sel::No,
                        Sel::Maybe => sure = false,
                        Sel::Yes(_) => {}
                    }
                }
                return if sure { Sel::Yes(None) } else { Sel::Maybe };
            }
            _ => {}
        }
        self.by_impl(t, of, args, deep)
    }

    fn by_impl(&mut self, t: Ty, of: It, args: &[Ty], deep: u32) -> Sel {
        // Of `Allocator` or `Step` the outline of the library does not say who has them.
        if self.w.is_std(of.file) && super::outline::QUIET.iter().any(|q| name(q) == self.w.item(of).name) {
            // Nobody else can have `Step` yet.
            let no = self.w.item(of).name == name("Step") && matches!(self.k(t), K::Adt(i, _) if !self.w.is_std(i.file));
            return if no { Sel::No } else { Sel::Yes(None) };
        }
        let Some(all) = self.tab.by_trait.get(&of) else {
            return if self.is_loose(t, of) { Sel::Maybe } else { Sel::No };
        };
        let mut best: Vec<(Im, bool)> = vec![];
        let of_head = |h: Head| self.tab.by_head.get(&(of, h)).map_or(&[][..], |v| v);
        let (mine, any) = match self.head(t) {
            Head::Odd => (&all[..], &[][..]),
            Head::Any => (of_head(Head::Any), &[][..]),
            h => (of_head(h), of_head(Head::Any)),
        };
        for im in mine.iter().chain(any) {
            if self.fuel == 0 {
                return Sel::Maybe;
            }
            let got = self.trying(|s| (s.try_impl(*im, t, args, deep).map(|(_, sure)| sure), false));
            if let Some(sure) = got {
                best.push((*im, sure));
            }
        }
        // One made for this type goes before one for all, but `into` is mostly that by `From`.
        let by_from = self.w.is_std(of.file) && self.w.item(of).name == name("Into") && args.iter().any(|a| self.pool.has_var(*a));
        if best.len() > 1 && !by_from && best.iter().any(|b| b.0.head != Head::Any) && best.iter().any(|b| b.0.head == Head::Any) {
            best.retain(|b| b.0.head != Head::Any);
        }
        match best[..] {
            [] => {
                if self.is_loose(t, of) {
                    Sel::Maybe
                } else {
                    Sel::No
                }
            }
            [(im, sure)] => {
                let got = self.trying(|s| (s.try_impl(im, t, args, deep), true));
                match got {
                    Some((sub, _)) if sure => Sel::Yes(Some((im, sub))),
                    _ => Sel::Maybe,
                }
            }
            _ => Sel::Maybe,
        }
    }

    /// May a macro or a derive have implemented trait `of` for `t`, unseen?
    fn is_loose(&mut self, t: Ty, of: It) -> bool {
        let mut names = vec![];
        if let K::Adt(i, _) = self.k(t) {
            let it = self.w.item(*i);
            if it.open || it.grown || self.w.is_fed(*i) {
                return true;
            }
            names.push((i.file, it.name));
        }
        let from = names.first().map(|n| n.0).into_iter().chain([of.file]);
        if from.into_iter().any(|f| self.tab.strays.contains(&(self.w.krate_of(f), of))) {
            return true;
        }
        let of_name = self.w.item(of).name;
        if !self.w.is_own(of.file) {
            // Only the crate of the type or of the trait may say so.
            let Some(&(f, n)) = names.first() else { return !self.w.is_std(of.file) && self.w.is_made_in(of.file, of_name) };
            if !self.w.is_own(f) {
                let both = |w: &World, at: u32| !w.is_std(at) && w.is_made_in(at, of_name) && w.is_made_in(at, n);
                return self.w.has_holes(f) || both(self.w, f) || both(self.w, of.file);
            }
        }
        if self.w.has_holes(of.file) {
            return true;
        }
        // Both named in some macro, or in what is given to one.
        self.w.made.contains(&self.w.item(of).name) && names.iter().all(|n| !self.w.is_own(n.0) || self.w.made.contains(&n.1))
    }

    fn try_impl(&mut self, im: Im, t: Ty, args: &[Ty], deep: u32) -> Option<(Sub, bool)> {
        let r = self.w.rs(im.file);
        let i = &r.impls[im.ix as usize];
        if i.not {
            return None;
        }
        let sub = self.fits(im, t)?;
        let b = self.bound(im.file, i.of?, t)?;
        let b = self.pool.subst_bound(&b, &sub);
        if b.args.iter().zip(args).any(|(a, b)| !self.same_ref(*a, *b)) || !self.each(&b.args, args) {
            return None;
        }
        let mut sure = !self.vague && !i.dim;
        for (me, b) in self.bounds_for(im.file, i.gens, &sub) {
            match self.holds(me, &b, deep + 1) {
                Sel::No => return None,
                Sel::Maybe => sure = false,
                Sel::Yes(_) => {}
            }
        }
        Some((sub, sure))
    }

    /// All bounds of these generics, with `sub` put in.
    fn bounds_for(&mut self, file: u32, gens: Ix, sub: &Sub) -> Vec<(Ty, B)> {
        let g = &self.w.rs(file).gens[gens as usize];
        let mut out = vec![];
        for (i, p) in g.params.iter().enumerate() {
            if p.bounds.is_empty() {
                continue;
            }
            let me = self.mk(K::Param(file, gens, i as u32));
            for b in p.bounds.iter().filter(|b| !b.maybe) {
                if let Some(b) = self.bound(file, b.path, me) {
                    out.push((self.pool.subst(me, sub), self.pool.subst_bound(&b, sub)));
                }
            }
        }
        for (t, bs) in &g.wheres {
            let me = self.lower(file, *t, false);
            for b in bs.iter().filter(|b| !b.maybe) {
                if let Some(b) = self.bound(file, b.path, me) {
                    out.push((self.pool.subst(me, sub), self.pool.subst_bound(&b, sub)));
                }
            }
        }
        out
    }

    /// Does `me: b` hold? Learns from it what can be learned.
    fn holds(&mut self, me: Ty, b: &B, deep: u32) -> Sel {
        let s = self.select(me, b.of, &b.args, deep);
        if let Sel::Yes(_) = s {
            for (n, t) in b.named.iter() {
                if let Some(x) = self.project(me, Some(b.of), *n, &b.args)
                    && !self.unify(x, *t)
                {
                    return Sel::No;
                }
            }
        }
        s
    }

    /// What is known of a type that is only described by its traits.
    fn bounds_of(&mut self, t: Ty) -> Vec<B> {
        let mut out: Vec<B> = match self.k(t).clone() {
            K::Dyn(b) | K::Opaque(b) => b.to_vec(),
            K::Param(..) => self.env.iter().filter(|(x, _)| *x == t).map(|x| x.1.clone()).collect(),
            K::Proj(me, of, n, args) => {
                let mut out: Vec<B> = self.env.iter().filter(|(x, _)| *x == t).map(|x| x.1.clone()).collect();
                if let Some(of) = of
                    && let What::Trait { items, .. } = &self.w.item(of).what
                {
                    let r = self.w.rs(of.file);
                    let x = items.iter().map(|i| &r.items[*i as usize]).find(|i| i.name == n);
                    if let Some(What::Alias { bounds, .. }) = x.map(|x| &x.what) {
                        let b = self.all_bounds(of.file, bounds, t);
                        let sub = Sub(vec![(of.file, self.w.item(of).gens, args.to_vec(), Some(me))]);
                        out.extend(b.iter().map(|b| self.pool.subst_bound(b, &sub)));
                    }
                }
                out
            }
            _ => vec![],
        };
        // And what those traits are based on.
        let mut i = 0;
        while i < out.len() && out.len() < 60 {
            let b = out[i].clone();
            if let What::Trait { supers, .. } = &self.w.item(b.of).what {
                let gens = self.w.item(b.of).gens;
                let sub = Sub(vec![(b.of.file, gens, b.args.to_vec(), Some(t))]);
                let mut supers = self.all_bounds(b.of.file, supers, t).to_vec();
                for (w, bs) in &self.w.rs(b.of.file).gens[gens as usize].wheres {
                    if let T::Path(p) = self.w.rs(b.of.file).tys[*w as usize]
                        && matches!(&self.w.rs(b.of.file).paths[p as usize].segs[..], [s] if s.name == SELF_TY)
                    {
                        supers.extend(self.all_bounds(b.of.file, bs, t).to_vec());
                    }
                }
                for s in supers {
                    let s = self.pool.subst_bound(&s, &sub);
                    if !out.iter().any(|o| o.of == s.of && o.args == s.args) {
                        out.push(s);
                    }
                }
            }
            i += 1;
        }
        out
    }

    /// `<t as of>::n`, if that can be told now.
    fn project(&mut self, t: Ty, of: Option<It>, n: Name, args: &[Ty]) -> Option<Ty> {
        if self.depth > 40 || self.fuel == 0 {
            return Some(UNKNOWN);
        }
        self.depth += 1;
        let r = self.project_inner(t, of, n, args);
        self.depth -= 1;
        r
    }

    fn project_inner(&mut self, t: Ty, of: Option<It>, n: Name, args: &[Ty]) -> Option<Ty> {
        let t = self.see(t);
        let by_call =
            of.is_none_or(|o| ["Fn", "FnMut", "FnOnce", "AsyncFn", "AsyncFnMut", "AsyncFnOnce"].iter().any(|n| self.tab.known.is(n, o)));
        match self.k(t).clone() {
            K::Unknown | K::Never => return Some(UNKNOWN),
            K::Var(v) if self.vars[v as usize].1 == Sort::Any => return None,
            K::Param(..) | K::Dyn(_) | K::Opaque(_) | K::Proj(..) => {
                let bs = self.bounds_of(t);
                if let Some(x) = bs.iter().find_map(|b| b.named.iter().find(|x| x.0 == n)) {
                    return Some(x.1);
                }
                // `impl IntoIterator for I: Iterator` still says something.
                if let Some(o) = of
                    && !bs.iter().any(|b| b.of == o)
                {
                    return self.by_name(t, o, n, args);
                }
                let of = of.or_else(|| bs.iter().find_map(|b| self.owner_of(b.of, n, 0)));
                return of.map(|o| self.mk(K::Proj(t, Some(o), n, args.into())));
            }
            K::Closure(c) if n == OUTPUT && by_call => return Some(self.closures[c as usize].1),
            K::Fn(_, r) if n == OUTPUT && by_call => return Some(r),
            _ => {}
        }
        if let Some(o) = of {
            return self.by_name(t, o, n, args);
        }
        // `Foo::Item`: of the one trait with such a type that is implemented.
        let all: Vec<It> = self.tab.traits.get(&n).into_iter().flatten().map(|x| x.0).collect();
        all.into_iter().find_map(|o| self.by_name(t, o, n, &[]).filter(|t| *t != UNKNOWN)).or(Some(UNKNOWN))
    }

    fn by_name(&mut self, t: Ty, of: It, n: Name, args: &[Ty]) -> Option<Ty> {
        let filled: Vec<Ty>;
        let count = self.w.rs(of.file).gens[self.w.item(of).gens as usize].params.len();
        let args = if args.len() < count {
            filled = (0..count).map(|_| self.var(Sort::Any)).collect();
            &filled
        } else {
            args
        };
        match self.select(t, of, args, 0) {
            Sel::Yes(Some((im, sub))) => {
                let r = self.w.rs(im.file);
                let i = &r.impls[im.ix as usize];
                let x = i.items.iter().map(|x| &r.items[*x as usize]).find(|x| x.name == n);
                match x.map(|x| (&x.what, x.gens)) {
                    Some((What::Alias { ty: Some(a), .. }, gens)) => {
                        let a = self.lower(im.file, *a, false);
                        let a = self.without(a, im.file, gens);
                        // What a closure gives may be known only from its bound.
                        for (me, b) in self.bounds_for(im.file, i.gens, &sub) {
                            self.holds(me, &b, 5);
                        }
                        Some(self.pool.subst(a, &sub))
                    }
                    _ => Some(UNKNOWN),
                }
            }
            Sel::Maybe if self.pool.has_var(t) || args.iter().any(|a| self.pool.has_var(*a)) => None,
            _ => Some(UNKNOWN),
        }
    }

    /// `type Output<T> = Vec<T>`: which `T` was asked for is not kept.
    fn without(&mut self, t: Ty, file: u32, gens: Ix) -> Ty {
        match self.w.rs(file).gens[gens as usize].params.len() {
            0 => t,
            n => self.pool.subst(t, &Sub(vec![(file, gens, vec![UNKNOWN; n], None)])),
        }
    }

    // ── methods and fields ──────────────────────────────────────────────────

    /// `t` and all it can be read through, and whether that is everything.
    fn steps(&mut self, t: Ty) -> (Vec<Ty>, bool) {
        let mut out = vec![];
        let mut t = self.see(t);
        for _ in 0..12 {
            if out.contains(&t) {
                return (out, false);
            }
            match self.k(t).clone() {
                K::Unknown | K::Never => return (out, false),
                K::Var(v) if self.vars[v as usize].1 == Sort::Any => return (out, false),
                K::Ref(_, x) => {
                    out.push(t);
                    t = self.see(x);
                    continue;
                }
                K::Array(x) => {
                    out.push(t);
                    let s = self.mk(K::Slice(x));
                    out.push(s);
                    return (out, true);
                }
                K::Adt(..) | K::Param(..) | K::Dyn(_) | K::Opaque(_) | K::Proj(..) => {
                    out.push(t);
                    let Some(d) = self.known("Deref") else { return (out, false) };
                    match self.select(t, d, &[], 0) {
                        Sel::No => return (out, true),
                        Sel::Maybe => return (out, false),
                        Sel::Yes(_) => {}
                    }
                    let Some(x) = self.project(t, Some(d), name("Target"), &[]) else { return (out, false) };
                    let x = self.see(x);
                    if x == t {
                        return (out, true);
                    }
                    t = x;
                }
                _ => {
                    out.push(t);
                    return (out, true);
                }
            }
        }
        (out, false)
    }

    /// Field `n` of `t`: its type, itself, and where it is declared.
    fn field(&mut self, t: Ty, n: Name) -> Result<(Ty, Option<Gid>), Pick> {
        let (steps, whole) = self.steps(t);
        let mut hidden = None;
        let mut open = !whole;
        for t in steps {
            match self.k(t).clone() {
                K::Tuple(ts) => {
                    if let Some(i) = (0..ts.len()).find(|i| name(&i.to_string()) == n) {
                        return Ok((ts[i], None));
                    }
                }
                K::Adt(i, args) => {
                    let it = self.w.item(i);
                    open |= it.open;
                    if let What::Struct(f) | What::Union(f) = &it.what
                        && let Some(x) = f.list.iter().find(|x| x.name == n)
                    {
                        let from = self.w.at(i.file, it.scope, self.w.inst(self.m).krate);
                        let see = from.map_or(None, |m| self.w.see(m, x.vis));
                        if !self.w.sees(see, self.m) {
                            hidden = Some(i);
                            continue;
                        }
                        let ty = self.lower(i.file, x.ty, false);
                        let ty = self.pool.subst(ty, &Sub(vec![(i.file, it.gens, args.to_vec(), None)]));
                        return Ok((ty, x.def.map(|def| Gid { file: i.file, def })));
                    }
                }
                _ => {}
            }
        }
        Err(match hidden {
            _ if open => Pick::Unknown,
            Some(i) => Pick::Hidden(i),
            None => Pick::Absent,
        })
    }

    /// Something unknown, or any reference to it.
    fn is_blank(&mut self, t: Ty) -> bool {
        let mut t = self.see(t);
        while let K::Ref(_, x) = *self.k(t) {
            t = self.see(x);
        }
        matches!(self.k(t), K::Unknown) || matches!(self.k(t), K::Var(v) if self.vars[*v as usize].1 == Sort::Any)
    }

    /// Method `n` called on a value of type `t`.
    fn method(&mut self, t: Ty, n: Name) -> Pick {
        let (steps, whole) = self.steps(t);
        let own: Vec<Cand> = self.tab.own.get(&n).cloned().unwrap_or_default();
        let traits = self.n.traits(self.m);
        let all: Vec<(It, It)> = self.tab.traits.get(&n).cloned().unwrap_or_default();
        let (near, far): (Vec<_>, Vec<_>) = all.into_iter().partition(|x| self.can_use(&traits, x.0));
        let mut doubt = false;
        let mut hidden = None;
        let mut open = !whole || steps.is_empty() || self.strange;
        for t in &steps {
            if self.is_blank(*t) {
                return Pick::Unknown;
            }
            if let K::Param(..) | K::Proj(..) | K::Dyn(_) | K::Opaque(_) = self.k(*t) {
                self.bounds_of(*t);
                open |= self.fuzzy.contains(t);
            }
            if let K::Adt(i, _) = self.k(*t) {
                open |= self.w.item(*i).open
                    || self.w.item(*i).grown
                    || self.w.is_made_in(i.file, n)
                    || self.w.has_holes(i.file)
                    || self.w.is_fed(*i);
                open |= self.tab.astray.contains(&(self.w.krate_of(i.file), n));
            }
            // As it is, then by `&`, then by `&mut`.
            for way in 0..3 {
                for c in &own {
                    let Some(me) = self.fits_take(c.it, *t, way) else { continue };
                    let im = c.im;
                    let got = self.trying(|s| {
                        let got = s.fits(im, me).filter(|sub| s.typed_self(c.it, sub, *t, way));
                        (got.map(|x| (x, s.vague)), false)
                    });
                    let Some((_, vague)) = got else { continue };
                    if !self.can_see(c.it, im) {
                        hidden = Some(c.it);
                        continue;
                    }
                    // Of two for different arguments, which one depends on what is not known.
                    let others = own.iter().filter(|o| o.it != c.it && o.im.head == im.head).count();
                    if vague && others > 0 {
                        doubt = true;
                    }
                    let sub = self.trying(|s| (s.fits(im, me), true)).unwrap_or_default();
                    return Pick::Found(Box::new(Found { it: c.it, sub, me, via: None, sure: !doubt, rival: true }));
                }
                let mut found: Option<(It, It, Ty, bool)> = None;
                let mut said = false;
                for &(of, it) in near.iter().chain(&far) {
                    let Some(me) = self.fits_take(it, *t, way) else { continue };
                    let me = self.see(me);
                    let by_bound = matches!(self.k(me), K::Param(..) | K::Dyn(_) | K::Opaque(_) | K::Proj(..));
                    let in_scope = near.iter().any(|x| x.0 == of);
                    // What a value is only known to do can be asked of it everywhere, but not that of a `T::Item`.
                    if !in_scope && (!by_bound || matches!(self.k(me), K::Proj(..))) {
                        continue;
                    }
                    let count = self.w.rs(of.file).gens[self.w.item(of).gens as usize].params.len();
                    let got = if by_bound && self.bounds_of(me).iter().any(|b| b.of == of) {
                        // What `T` is said to do goes before what everything does.
                        if !said {
                            (said, found) = (true, None);
                        }
                        Some(true)
                    } else if said {
                        None
                    } else if !in_scope {
                        None
                    } else {
                        self.trying(|s| {
                            let args: Vec<Ty> = (0..count).map(|_| s.var(Sort::Any)).collect();
                            let r = match s.select(me, of, &args, 0) {
                                Sel::Yes(_) => Some(true),
                                Sel::Maybe => Some(false),
                                Sel::No => None,
                            };
                            (r, false)
                        })
                    };
                    match got {
                        // Which of its forms is meant is open, that it is meant is not.
                        Some(sure) => {
                            if found.is_none_or(|f| !f.3 && sure) {
                                found = Some((of, it, me, sure));
                            }
                        }
                        None => {}
                    }
                }
                if let Some((of, it, me, sure)) = found {
                    if !sure {
                        // Known traits only: something has this name, and may be it.
                        doubt = true;
                        if !matches!(self.k(me), K::Adt(..) | K::Prim(_) | K::Slice(_) | K::Var(_)) {
                            continue;
                        }
                        // It has one of its own, for `&self` or `&mut self`.
                        let own_too = |s: &mut Self| {
                            own.iter().any(|c| {
                                (way + 1..3)
                                    .any(|w| s.fits_take(c.it, *t, w).is_some_and(|me| s.trying(|s| (s.fits(c.im, me).is_some(), false))))
                            })
                        };
                        if own_too(self) {
                            continue;
                        }
                    }
                    let count = self.w.rs(of.file).gens[self.w.item(of).gens as usize].params.len();
                    let args: Vec<Ty> = (0..count).map(|_| self.var(Sort::Any)).collect();
                    if let K::Param(..) | K::Dyn(_) | K::Opaque(_) | K::Proj(..) = self.k(me)
                        && let Some(b) = self.bounds_of(me).into_iter().find(|b| b.of == of)
                    {
                        self.each(&b.args, &args);
                    }
                    let mut to = it;
                    if let Sel::Yes(Some((im, _))) = self.select(me, of, &args, 0) {
                        // The one written for this very type.
                        let r = self.w.rs(im.file);
                        if let Some(x) = r.impls[im.ix as usize].items.iter().find(|x| r.items[**x as usize].name == n) {
                            to = It { file: im.file, ix: *x };
                        }
                    }
                    let sub = Sub(vec![(of.file, self.w.item(of).gens, args, Some(me))]);
                    let head = self.head(*t);
                    let rival = near.len() > 1 || own.iter().any(|c| c.im.head == head);
                    let via = (to != it).then_some(to);
                    return Pick::Found(Box::new(Found { it, sub, me, via, sure: sure && !doubt, rival }));
                }
            }
        }
        match hidden {
            _ if open || doubt => Pick::Unknown,
            // Some trait in reach has one of that name, though it does not seem to be for this.
            _ if !near.is_empty() => Pick::Unknown,
            Some(i) => Pick::Hidden(i),
            None if self.is_made(n) => Pick::Unknown,
            None if traits.unknown => Pick::Doubt,
            None => Pick::Absent,
        }
    }

    /// Can methods of trait `t` be called here? In an `impl` of it, always.
    fn can_use(&self, traits: &Traits, t: It) -> bool {
        traits.all.binary_search(&t).is_ok() || self.here == Some(t)
    }

    /// May a macro have declared something of this name?
    pub fn is_made(&self, n: Name) -> bool {
        self.w.made.contains(&n) || self.w.is_pasted(self.f)
    }

    /// For `t.f()` in this way: what `Self` has to be, if it can work at all.
    fn fits_take(&mut self, f: It, t: Ty, way: u8) -> Option<Ty> {
        let What::Fn(x) = &self.w.item(f).what else { return None };
        match (x.take, way) {
            (Take::Own, 0) => Some(t),
            (Take::Ref, 0) => match self.k(t) {
                K::Ref(_, x) => {
                    let x = *x;
                    Some(self.see(x))
                }
                _ => None,
            },
            (Take::Mut, 0) => match self.k(t) {
                K::Ref(true, x) => {
                    let x = *x;
                    Some(self.see(x))
                }
                _ => None,
            },
            (Take::Ref, 1) | (Take::Mut, 2) => Some(t),
            (Take::Typed, _) => {
                // `self: Rc<Self>`, `self: &Arc<Self>`, `self: Pin<&mut Self>`
                let r = self.w.rs(f.file);
                let (mut at, mut deep) = (x.params[0].1, 0);
                match (&r.tys[at as usize], way) {
                    (_, 0) => {}
                    (T::Ref(m, x), _) if *m == (way == 2) => at = *x,
                    _ => return None,
                }
                loop {
                    at = match &r.tys[at as usize] {
                        T::Ref(_, x) => *x,
                        T::Path(p) => match r.paths[*p as usize].segs.last().and_then(|s| r.args.get(s.args as usize)?.tys.first()) {
                            Some(x) => *x,
                            None => break,
                        },
                        _ => break,
                    };
                    deep += 1;
                }
                let mut t = t;
                for _ in 0..deep {
                    t = match self.k(t) {
                        K::Adt(_, a) if !a.is_empty() => a[0],
                        K::Ref(_, x) => *x,
                        _ => return None,
                    };
                    t = self.see(t);
                }
                Some(t)
            }
            _ => None,
        }
    }

    fn typed_self(&mut self, f: It, sub: &Sub, t: Ty, way: u8) -> bool {
        let What::Fn(x) = &self.w.item(f).what else { return false };
        if x.take != Take::Typed {
            return true;
        }
        let want = self.lower(f.file, x.params[0].1, false);
        let want = self.pool.subst(want, sub);
        // `fn into_vec<A: Allocator>(self: Box<Self, A>)`
        let gens = self.w.item(f).gens;
        let n = self.w.rs(f.file).gens[gens as usize].params.len();
        let vars = (0..n).map(|_| self.var(Sort::Any)).collect();
        let want = self.pool.subst(want, &Sub(vec![(f.file, gens, vars, None)]));
        let t = if way == 0 { t } else { self.mk(K::Ref(way == 2, t)) };
        self.unify(want, t)
    }

    fn can_see(&self, f: It, im: Im) -> bool {
        let it = self.w.item(f);
        if it.vis == Vis::All {
            return true;
        }
        let r = self.w.rs(im.file);
        match self.w.at(im.file, r.impls[im.ix as usize].scope, self.w.inst(self.m).krate) {
            Some(m) => self.w.sees(self.w.see(m, it.vis), self.m),
            None => true,
        }
    }

    /// `T::n` among values: a function, a constant or a variant.
    fn associated(&mut self, t: Ty, n: Name) -> Pick {
        let t = self.see(t);
        let mut open = self.strange;
        match self.k(t) {
            K::Unknown | K::Never => return Pick::Unknown,
            K::Var(v) if self.vars[*v as usize].1 == Sort::Any => return Pick::Unknown,
            K::Param(..) | K::Proj(..) | K::Dyn(_) | K::Opaque(_) => {
                self.bounds_of(t);
                open |= self.fuzzy.contains(&t);
            }
            K::Adt(i, _) => {
                let it = self.w.item(*i);
                open |= it.open || it.grown || self.w.is_made_in(i.file, n) || self.w.has_holes(i.file) || self.w.is_fed(*i);
                open |= self.tab.astray.contains(&(self.w.krate_of(i.file), n));
            }
            _ => {}
        }
        let own: Vec<Cand> = self.tab.own.get(&n).cloned().unwrap_or_default();
        let mut hidden = None;
        let mut hits = vec![];
        for c in &own {
            let got = self.trying(|s| (s.fits(c.im, t).map(|_| s.vague), false));
            let Some(vague) = got else { continue };
            if !self.can_see(c.it, c.im) {
                hidden = Some(c.it);
                continue;
            }
            hits.push((*c, vague));
        }
        if let Some((c, _)) = hits.first() {
            let sub = self.trying(|s| (s.fits(c.im, t), true)).unwrap_or_default();
            return Pick::Found(Box::new(Found { it: c.it, sub, me: t, via: None, sure: hits.len() == 1, rival: true }));
        }
        let traits = self.n.traits(self.m);
        let all: Vec<(It, It)> = self.tab.traits.get(&n).cloned().unwrap_or_default();
        let by_bound = matches!(self.k(t), K::Param(..) | K::Dyn(_) | K::Opaque(_) | K::Proj(..));
        let mut near = false;
        let mut maybe = None;
        for (of, it) in all {
            let in_scope = self.can_use(&traits, of);
            near |= in_scope;
            let bounds = if by_bound { self.bounds_of(t) } else { vec![] };
            let bound = bounds.into_iter().find(|b| b.of == of);
            if bound.is_none() && !in_scope {
                continue;
            }
            let count = self.w.rs(of.file).gens[self.w.item(of).gens as usize].params.len();
            let args: Vec<Ty> = (0..count).map(|_| self.var(Sort::Any)).collect();
            let sure = match &bound {
                Some(b) => {
                    self.each(&b.args, &args);
                    true
                }
                None => match self.trying(|s| (s.select(t, of, &args, 0), false)) {
                    Sel::Yes(_) => true,
                    // `Vec<u8>: From<?>` holds for many.
                    Sel::Maybe => false,
                    Sel::No => continue,
                },
            };
            let mut via = None;
            if sure && let Sel::Yes(Some((im, _))) = self.select(t, of, &args, 0) {
                let r = self.w.rs(im.file);
                via = r.impls[im.ix as usize].items.iter().find(|x| r.items[**x as usize].name == n).map(|x| It { file: im.file, ix: *x });
            }
            let sub = Sub(vec![(of.file, self.w.item(of).gens, args, Some(t))]);
            let f = Found { it, sub, me: t, via, sure, rival: true };
            if sure {
                return Pick::Found(Box::new(f));
            }
            maybe.get_or_insert(f);
        }
        match (maybe, hidden) {
            (Some(f), _) => Pick::Found(Box::new(f)),
            _ if open || near || self.is_made(n) => Pick::Unknown,
            (_, Some(i)) => Pick::Hidden(i),
            _ if traits.unknown => Pick::Doubt,
            _ => Pick::Absent,
        }
    }

    // ── functions ───────────────────────────────────────────────────────────

    /// Parameters of a function (without `self`) and what it gives. Its own type
    /// parameters are `turbo`, or found out from here on.
    /// `&mut [impl Foo]` as a parameter takes any type that is a `Foo`.
    fn any_such(&mut self, t: Ty) -> Ty {
        let k = match self.k(t).clone() {
            K::Opaque(bs) if self.by_fn_bound(&bs).is_none() => {
                let v = self.var(Sort::Any);
                self.pending.extend(bs.iter().map(|b| (v, b.clone())));
                return v;
            }
            K::Ref(m, x) => K::Ref(m, self.any_such(x)),
            K::Slice(x) => K::Slice(self.any_such(x)),
            K::Array(x) => K::Array(self.any_such(x)),
            K::Tuple(a) => K::Tuple(a.iter().map(|x| self.any_such(*x)).collect()),
            K::Adt(i, a) => K::Adt(i, a.iter().map(|x| self.any_such(*x)).collect()),
            _ => return t,
        };
        self.mk(k)
    }

    fn signature(&mut self, f: It, sub: &Sub, turbo: Option<Vec<Ty>>) -> (Vec<Ty>, Ty) {
        let it = self.w.item(f);
        let What::Fn(x) = &it.what else { return (vec![], UNKNOWN) };
        let r = self.w.rs(f.file);
        let mut sub = sub.clone();
        let count = r.gens[it.gens as usize].params.len();
        if it.gens != 0 {
            let given = turbo.unwrap_or_default();
            let vars = (0..count).map(|i| given.get(i).copied().unwrap_or_else(|| self.var(Sort::Any))).collect();
            sub.0.push((f.file, it.gens, vars, None));
        }
        let skip = (x.take == Take::Typed) as usize;
        let ps: Vec<Ty> = x.params[skip..]
            .iter()
            .map(|p| {
                let t = self.lower(f.file, p.1, false);
                let t = self.pool.subst(t, &sub);
                self.any_such(t)
            })
            .collect();
        let mut ret = x.ret.map_or(UNIT, |t| self.lower(f.file, t, false));
        ret = self.pool.subst(ret, &sub);
        if x.is_async {
            ret = self.future(ret);
        }
        if it.open {
            ret = UNKNOWN;
        }
        if it.gens != 0 {
            for (me, b) in self.bounds_for(f.file, it.gens, &sub) {
                self.pending.push((me, b));
            }
        }
        (ps, ret)
    }

    fn future(&mut self, t: Ty) -> Ty {
        match self.known("Future") {
            Some(of) => self.mk(K::Opaque([B { of, args: [].into(), named: [(OUTPUT, t)].into() }].into())),
            None => UNKNOWN,
        }
    }

    /// Learns what it can from the bounds that wait for their type.
    fn settle(&mut self) {
        for _ in 0..4 {
            let all = std::mem::take(&mut self.pending);
            let mut left = vec![];
            let mut news = false;
            for (me, b) in all {
                let t = self.see(me);
                if matches!(self.k(t), K::Var(v) if self.vars[*v as usize].1 == Sort::Any) {
                    left.push((me, b));
                    continue;
                }
                news = true;
                // `F: Fn(A) -> B` and `T: Into<X>` say something about A, B and X.
                if b.args.is_empty() && b.named.is_empty() {
                    continue;
                }
                let kept = self.trying(|s| {
                    let r = s.holds(t, &b, 1);
                    let yes = matches!(r, Sel::Yes(_));
                    ((), yes)
                });
                let () = kept;
            }
            left.append(&mut self.pending);
            self.pending = left;
            if !news {
                break;
            }
        }
        let n = self.pending.len();
        if n > 400 {
            self.pending.drain(..n - 200);
        }
    }

    /// What a callable type takes and gives.
    fn callable(&mut self, t: Ty) -> Option<(Vec<Ty>, Ty)> {
        let (steps, _) = self.steps(t);
        let t0 = self.see(t);
        for t in steps.into_iter().chain([t0]) {
            match self.k(t).clone() {
                K::Fn(a, r) => return Some((a.to_vec(), r)),
                K::Closure(c) => return Some(self.closures[c as usize].clone()),
                K::Var(_) => {
                    let all: Vec<B> = self.pending.clone().into_iter().filter(|(me, _)| self.see(*me) == t).map(|x| x.1).collect();
                    return self.by_fn_bound(&all);
                }
                K::Param(..) | K::Dyn(_) | K::Opaque(_) | K::Proj(..) => {
                    let all = self.bounds_of(t);
                    if let Some(x) = self.by_fn_bound(&all) {
                        return Some(x);
                    }
                }
                _ => {}
            }
        }
        None
    }

    fn by_fn_bound(&mut self, all: &[B]) -> Option<(Vec<Ty>, Ty)> {
        for b in all {
            let late = ["AsyncFn", "AsyncFnMut", "AsyncFnOnce"].iter().any(|n| self.tab.known.is(n, b.of));
            if late || ["Fn", "FnMut", "FnOnce"].iter().any(|n| self.tab.known.is(n, b.of)) {
                let a = b.args.first().map_or(UNKNOWN, |a| *a);
                let a = self.see(a);
                let K::Tuple(ps) = self.k(a).clone() else { continue };
                let r = b.named.iter().find(|n| n.0 == OUTPUT).map_or(UNKNOWN, |n| n.1);
                let r = if late { self.future(r) } else { r };
                return Some((ps.to_vec(), r));
            }
        }
        None
    }

    fn edge(&mut self, rf: Ix, to: Option<Gid>) {
        if let Some(g) = to
            && rf != NO
        {
            self.out.edges.push((rf, g));
        }
    }

    /// Notes what a name stands for, or what is wrong with it.
    fn told(&mut self, rf: Ix, p: &Pick) {
        if rf == NO {
            return;
        }
        match p {
            Pick::Found(f) => {
                if f.sure {
                    let (a, b) = (gid(self.w, f.it), f.via.and_then(|v| gid(self.w, v)));
                    self.edge(rf, a);
                    self.edge(rf, b);
                } else {
                    self.out.possible.push(rf);
                }
            }
            Pick::Absent | Pick::Hidden(_) => self.out.absent.push(rf),
            Pick::Doubt => self.out.inherited.push(rf),
            Pick::Unknown => self.out.possible.push(rf),
        }
    }

    /// Links each segment of a path that names something by itself.
    pub fn link_steps(&mut self, segs: &[Seg], w: &Walked, last: bool) {
        for (i, res) in &w.steps {
            if !last && *i + 1 == segs.len() {
                continue;
            }
            let g = self.res_gid(*res);
            self.edge(segs[*i].rf, g);
        }
        if let End::Missing(i, _) | End::Doubt(i) = w.end
            && segs[i].rf != NO
        {
            let n = segs[i].name;
            let soft = if i == 0 { self.is_soft(n).or_else(|| self.given().contains(&n).then_some(true)) } else { None };
            let to = match w.end {
                _ if soft == Some(true) => &mut self.out.possible,
                End::Doubt(_) => &mut self.out.inherited,
                _ if soft.is_some() => &mut self.out.inherited,
                _ => &mut self.out.undeclared,
            };
            to.push(segs[i].rf);
        }
    }

    /// `Result<T>` where two types belong.
    fn arity(&mut self, s: &Seg, i: It) {
        let it = self.w.item(i);
        if !matches!(it.what, What::Struct(_) | What::Enum(_) | What::Union(_) | What::Alias { .. }) || it.open || it.owner != Owner::None {
            return;
        }
        let none = Args::default();
        let args = self.w.rs(self.f).args.get(s.args as usize).unwrap_or(&none);
        let all = &self.w.rs(i.file).gens[it.gens as usize].params;
        let (n, least) = (args.tys.len(), all.iter().filter(|p| p.default.is_none()).count());
        if (n < least || n > all.len()) && args.call.is_none() && s.rf != NO {
            let some = if least < all.len() { format!("{least} to {}", all.len()) } else { least.to_string() };
            self.count_types(s.rf, i, format!("needs {some} types in `<>`, given {n}"));
        }
    }

    fn count_types(&mut self, rf: Ix, i: It, why: String) {
        if let Some(g) = gid(self.w, i) {
            self.out.misfits.push((rf, g, why));
        }
    }

    pub fn res_gid(&self, r: Res) -> Option<Gid> {
        match r {
            Res::Item(i, _) => gid(self.w, i),
            Res::Variant(i, v, _) => match &self.w.item(i).what {
                What::Enum(vs) => vs[v as usize].def.map(|def| Gid { file: i.file, def }),
                _ => None,
            },
            Res::Mod(m) => self.w.home(m).and_then(|i| gid(self.w, i)),
            Res::Prim(_) => None,
        }
    }

    // ── values ──────────────────────────────────────────────────────────────

    /// Links and types one body: of a function, or a value on its own.
    pub fn body(&mut self, inst: u32, scope: Ix, around: Ix, params: &[(Ix, Ix)], me: Option<Take>, ret: Option<Ix>, ex: Ix) {
        self.enter(inst);
        self.m = self.base + scope;
        let env = self.written_bounds(self.f, around, UNKNOWN);
        self.env = Rc::new(env);
        (self.here, self.strange) = self.trait_here(around);
        if let Some(t) = me.filter(|t| *t != Take::Typed && *t != Take::Not) {
            let s = self.me(self.f, around);
            let s = match t {
                Take::Ref => self.reference(s),
                Take::Mut => self.mk(K::Ref(true, s)),
                _ => s,
            };
            self.locals.push((SELF, s));
        }
        for (p, t) in params {
            let t = self.lower(self.f, *t, false);
            self.pattern(*p, t, 0);
        }
        self.ret = ret.map_or(if me.is_some() { UNIT } else { UNKNOWN }, |t| self.lower(self.f, t, false));
        let want = self.ret;
        let got = self.ex(ex, want);
        self.coerce(got, want);
        self.settle();
        if self.fuel == 0 {
            self.out.limited += 1;
        }
        self.fuel = 0;
    }

    fn trait_here(&mut self, around: Ix) -> (Option<It>, bool) {
        let r = self.w.rs(self.f);
        let mut at = Some(around);
        while let Some(a) = at {
            let a = r.around[a as usize];
            match a.me {
                Me::Impl(i) => {
                    let of = r.impls[i as usize].of;
                    let t = of.and_then(|p| self.trait_at(self.f, p));
                    return (t, of.is_some() && t.is_none());
                }
                Me::Item(i) if matches!(r.items[i as usize].what, What::Trait { .. }) => {
                    return (Some(It { file: self.f, ix: i }), false);
                }
                _ => at = a.up,
            }
        }
        (None, false)
    }

    /// Starts afresh, in this file.
    pub fn enter(&mut self, inst: u32) {
        let i = &self.w.insts[inst as usize];
        (self.f, self.base, self.m) = (i.file, i.base, i.base);
        self.fuel = 400_000;
        self.vars.clear();
        self.trail.clear();
        self.locals.clear();
        self.closures.clear();
        self.chosen.clear();
        self.choosing.clear();
        self.pending.clear();
        self.loops.clear();
        self.softs.clear();
        self.vague = false;
        self.depth = 0;
    }

    pub fn at(&mut self, m: ModId) {
        self.m = m;
        self.fuel = 400_000;
    }

    pub fn file(&self) -> u32 {
        self.f
    }

    /// What is remembered is for speed only.
    pub fn tidy(&mut self) {
        if self.pool.len() > 200_000 {
            self.pool = Pool::default();
            self.lowered.clear();
            self.bounds.clear();
            self.chosen.clear();
            self.fuzzy.clear();
        }
    }

    /// `a?` is unknown though `a` is not. For debugging.
    fn blank_of(&mut self, what: &str, got: Ty, of: Ty) {
        if self.notes.is_some() && self.see(got) == UNKNOWN && self.see(of) != UNKNOWN {
            let s = self.show(of, 0);
            self.notes.iter_mut().for_each(|n| n.push((NO - 1, format!("{NO} 0 {what} {s}"))));
        }
    }

    fn note(&mut self, rf: Ix, t: Ty) {
        if self.notes.is_some() {
            let s = self.show(t, 0);
            self.notes.iter_mut().for_each(|n| n.push((rf, s.clone())));
        }
    }

    /// The trait that a path names.
    pub fn trait_at(&mut self, file: u32, p: Ix) -> Option<It> {
        self.bound(file, p, UNKNOWN).map(|b| b.of)
    }

    /// The definition of a type of this project.
    pub fn gid_of(&mut self, file: u32, t: Ix) -> Option<Gid> {
        let t = self.lower(file, t, false);
        match self.k(t) {
            K::Adt(i, _) if self.w.is_own(i.file) => gid(self.w, *i),
            _ => None,
        }
    }

    /// Links a path that names a type or trait.
    pub fn link_type(&mut self, p: Ix) {
        let r = self.w.rs(self.f);
        let path = &r.paths[p as usize];
        let segs = &path.segs;
        let of = match path.start {
            Start::Odd => return,
            Start::Of(t, 0) => (self.lower(self.f, t, false), 0),
            Start::Of(_, n) => {
                let global = segs[0].name == 0;
                let (start, from) = (if global { Start::Global } else { Start::Plain }, global as usize);
                let w = self.n.walk_segs(self.m, start, &segs[from..n as usize], Ns::Type, false);
                self.link_steps(&segs[from..n as usize], &w, true);
                let End::Found(all) = w.end else { return };
                let (Some(s), Some((Res::Item(i, _), _))) = (segs.get(n as usize), all.first()) else { return };
                return self.link_inner(*i, s);
            }
            Start::Plain if segs[0].name == SELF_TY => (UNKNOWN, 1),
            Start::Plain if let Some((g, x, _)) = self.param(self.f, path.around, segs[0].name) => (self.mk(K::Param(self.f, g, x)), 1),
            _ => {
                let mut w = self.n.walk(self.m, path, Ns::Type, false);
                // `Few<u8, SIZE>`: a constant, if there is no such type.
                if let (End::Missing(..), [_]) = (&w.end, &segs[..]) {
                    let v = self.n.walk(self.m, path, Ns::Value, false);
                    if !matches!(v.end, End::Missing(..)) {
                        w = v;
                    }
                }
                self.link_steps(segs, &w, true);
                if let End::Found(all) = &w.end
                    && let [(Res::Item(i, _), _)] = all[..]
                {
                    let last = &segs[segs.len() - 1];
                    self.arity(last, i);
                    if let (What::Trait { .. }, Some(a)) = (&self.w.item(i).what, r.args.get(last.args as usize)) {
                        a.refs.iter().for_each(|&(name, rf)| self.link_inner(i, &Seg { name, rf, args: NO }));
                    }
                }
                return;
            }
        };
        let Some(s) = segs.get(of.1) else { return };
        if of.0 == UNKNOWN {
            let mut at = Some(path.around);
            while let Some(a) = at {
                let a = r.around[a as usize];
                match a.me {
                    Me::Impl(i) => {
                        let im = &r.impls[i as usize];
                        let mine = im.items.iter().find(|x| r.items[**x as usize].name == s.name);
                        if let Some(x) = mine {
                            let g = gid(self.w, It { file: self.f, ix: *x });
                            self.edge(s.rf, g);
                        }
                        if self.by_where(path.around, s) {
                            return;
                        }
                        if let Some(t) = im.of.and_then(|p| self.trait_at(self.f, p)) {
                            self.link_inner(t, s);
                        }
                        return;
                    }
                    Me::Item(i) => {
                        if let What::Trait { .. } = r.items[i as usize].what
                            && !self.by_where(path.around, s)
                        {
                            self.link_inner(It { file: self.f, ix: i }, s);
                        }
                        return;
                    }
                    Me::None => at = a.up,
                }
            }
            return;
        }
        for (t, b) in self.written_bounds(self.f, path.around, of.0) {
            if t == of.0 && self.owner_of(b.of, s.name, 0).is_some() {
                return self.link_inner(b.of, s);
            }
        }
    }

    /// `Self::Item` with `where Self: Iterator`.
    fn by_where(&mut self, around: Ix, s: &Seg) -> bool {
        let me = self.me(self.f, around);
        for (t, b) in self.written_bounds(self.f, around, me) {
            if t == me && self.owner_of(b.of, s.name, 0).is_some() {
                self.link_inner(b.of, s);
                return true;
            }
        }
        false
    }

    /// `T::Item`, of trait `t` or one it is based on.
    fn link_inner(&mut self, t: It, s: &Seg) {
        if let Some(o) = self.owner_of(t, s.name, 0)
            && let What::Trait { items, .. } = &self.w.item(o).what
        {
            let r = self.w.rs(o.file);
            let x = items.iter().find(|i| r.items[**i as usize].name == s.name);
            let g = x.and_then(|x| gid(self.w, It { file: o.file, ix: *x }));
            self.edge(s.rf, g);
        } else if self.w.is_own(t.file) && !self.w.item(t).open && s.rf != NO && !self.is_made(s.name) {
            let known = self.supers(t).len();
            let said: usize = match &self.w.item(t).what {
                What::Trait { supers, .. } => supers.iter().filter(|b| !b.maybe).count(),
                _ => return,
            };
            // Only where all it is based on is known.
            if known > said {
                self.out.absent.push(s.rf);
            }
        }
    }

    /// Words given to macros that stand like statements in this file, or written in them: they may declare any of them.
    fn given(&mut self) -> Rc<FxHashSet<Name>> {
        if let Some((f, all)) = &self.given
            && *f == self.f
        {
            return all.clone();
        }
        let r = self.w.rs(self.f);
        let (mut all, mut had) = (FxHashSet::default(), FxHashSet::default());
        for e in &r.exs {
            let E::Block(stmts, ..) = e else { continue };
            for s in stmts.iter() {
                if let Stmt::Ex(e, _) = s
                    && let E::Soft(_, p, words, _) = &r.exs[*e as usize]
                {
                    all.extend(words.iter().copied());
                    let last = r.paths[*p as usize].segs.last().map_or(0, |s| s.name);
                    // And in those it calls.
                    let mut todo = vec![last];
                    while let Some(m) = todo.pop() {
                        if !had.insert(m) {
                            continue;
                        }
                        for m in self.n.macro_named(self.m, m) {
                            if let What::Macro { words, calls, .. } = &self.w.item(m).what {
                                all.extend(words);
                                todo.extend(calls);
                            }
                        }
                    }
                }
            }
        }
        let all = Rc::new(all);
        self.given = Some((self.f, all.clone()));
        all
    }

    /// May a macro called as a statement here have declared `n`? `Some(false)`: only one that nobody can look into.
    fn is_soft(&self, n: Name) -> Option<bool> {
        let mut out = None;
        for p in &self.softs {
            let last = self.w.rs(self.f).paths[*p as usize].segs.last().map_or(0, |s| s.name);
            let known = self.n.macro_named(self.m, last);
            if known.iter().any(|k| matches!(&self.w.item(*k).what, What::Macro { words, .. } if words.contains(&n))) {
                return Some(true);
            }
            if known.is_empty() {
                out = Some(false);
            }
        }
        out
    }

    fn ex(&mut self, e: Ix, want: Ty) -> Ty {
        let t = self.ex_inner(e, want);
        if self.notes.is_some() && self.see(t) == UNKNOWN {
            self.why_blank(e);
        }
        t
    }

    /// Why is the type of this unknown? For debugging.
    fn why_blank(&mut self, e: Ix) {
        let r = self.w.rs(self.f);
        let refs = &self.w.files[self.f as usize].facts.refs;
        let last = |s: &Self, n: Ix| s.notes.iter().flatten().rev().find(|x| x.0 == n).map_or(String::new(), |x| x.1.clone());
        let (rf, what) = match &r.exs[e as usize] {
            E::Method(_, m, ..) | E::Field(_, m) => (m.rf, last(self, m.rf)),
            E::Path(p) => (r.paths[*p as usize].segs.last().map_or(NO, |s| s.rf), "path".into()),
            E::Call(f, _) => match r.exs[*f as usize] {
                E::Path(p) => (r.paths[p as usize].segs.last().map_or(NO, |s| s.rf), "call".into()),
                _ => return,
            },
            _ => return,
        };
        if !what.trim_start_matches('&').starts_with('?') || rf == NO {
            let line = refs.get(rf as usize).map_or(0, |r| r.line);
            self.notes.iter_mut().for_each(|n| n.push((NO - 1, format!("{rf} {line} {what}"))));
        }
    }

    fn ex_inner(&mut self, e: Ix, want: Ty) -> Ty {
        if self.fuel == 0 {
            return UNKNOWN;
        }
        self.fuel -= 1;
        let r = self.w.rs(self.f);
        match &r.exs[e as usize] {
            E::Unknown => UNKNOWN,
            E::Some(all) => {
                self.every(all);
                UNKNOWN
            }
            E::Lit(l) => self.literal(*l, want),
            E::Path(p) => self.value(*p),
            E::Field(o, m) => {
                let o = self.ex(*o, UNKNOWN);
                self.settle_for(o);
                self.note(m.rf, o);
                match self.field(o, m.name) {
                    Ok((t, g)) => {
                        self.edge(m.rf, g);
                        t
                    }
                    Err(p) => {
                        self.told(m.rf, &p);
                        UNKNOWN
                    }
                }
            }
            E::Method(o, m, args, given) => self.call_method(*o, *m, *args, given, want),
            E::Call(f, given) => self.call(*f, given, want),
            E::Not(x) | E::Neg(x) => {
                let t = self.ex(*x, want);
                let t = self.see(t);
                match self.k(t) {
                    K::Prim(_) | K::Var(_) => t,
                    K::Ref(_, x) => *x,
                    K::Unknown => UNKNOWN,
                    _ => match self.known(if matches!(r.exs[e as usize], E::Neg(_)) { "Neg" } else { "Not" }) {
                        Some(o) => self.project(t, Some(o), OUTPUT, &[]).unwrap_or(UNKNOWN),
                        None => UNKNOWN,
                    },
                }
            }
            E::Deref(e) => {
                let t = self.ex(*e, UNKNOWN);
                let t = self.see(t);
                match *self.k(t) {
                    K::Ref(_, x) | K::Ptr(x) => x,
                    _ => self.steps(t).0.get(1).copied().unwrap_or(UNKNOWN),
                }
            }
            E::Ref(m, e) => {
                let want = self.see(want);
                let inner = if let K::Ref(_, x) = *self.k(want) { x } else { UNKNOWN };
                // `&[1, 2]` for `&[u8]`, but no `&String` from `&str`.
                let inner =
                    if matches!(r.exs[*e as usize], E::Array(_) | E::Lit(_) | E::Closure(..) | E::Path(_)) { inner } else { UNKNOWN };
                let t = self.ex(*e, inner);
                self.mk(K::Ref(*m, t))
            }
            E::Bin(op, a, b) => self.binary(*op, *a, *b, want),
            E::Assign(a, b) => {
                let a = self.ex(*a, UNKNOWN);
                let b = self.ex(*b, a);
                self.coerce(b, a);
                UNIT
            }
            E::Index(a, i) => {
                let a = self.ex(*a, UNKNOWN);
                let i = self.ex(*i, UNKNOWN);
                let out = self.index(a, i);
                self.blank_of("index", out, a);
                out
            }
            E::Cast(e, t) => {
                self.ex(*e, UNKNOWN);
                self.lower(self.f, *t, true)
            }
            E::Struct(p, fields, base, loose) => self.make(*p, fields, *base, *loose, want),
            E::Tuple(all) => {
                let want = self.see(want);
                let wants = if let K::Tuple(w) = self.k(want) { w.clone() } else { [].into() };
                let all = all.iter().enumerate().map(|(i, e)| self.ex(*e, wants.get(i).copied().unwrap_or(UNKNOWN))).collect();
                self.mk(K::Tuple(all))
            }
            E::Array(all) => {
                let t = self.elements(all, want);
                self.mk(K::Array(t))
            }
            E::Repeat(e, n) => {
                let want = self.element_wanted(want);
                let t = self.ex(*e, want);
                self.ex(*n, USIZE);
                self.mk(K::Array(t))
            }
            E::Vec(all, many) => {
                let want = self.element_wanted(want);
                let t = if *many {
                    self.elements(all, want)
                } else {
                    let t = self.ex(all[0], want);
                    if let Some(n) = all.get(1) {
                        self.ex(*n, USIZE);
                    }
                    t
                };
                self.adt("Vec", &[t])
            }
            E::Block(all, kind, scope) => self.block(all, *kind, *scope, want),
            E::If(c, then, other) => {
                let n = self.locals.len();
                self.ex(*c, BOOL);
                let t = self.ex(*then, want);
                self.locals.truncate(n);
                match other {
                    Some(o) => {
                        let o = self.ex(*o, want);
                        self.either(t, o)
                    }
                    None => UNIT,
                }
            }
            E::Let(p, e) => {
                let t = self.ex(*e, UNKNOWN);
                self.pattern(*p, t, 0);
                BOOL
            }
            E::Match(on, arms, line) => {
                let on = self.ex(*on, UNKNOWN);
                let mut out = NEVER;
                for a in arms.iter() {
                    let n = self.locals.len();
                    self.pattern(a.pat, on, 0);
                    if let Some(g) = a.guard {
                        self.ex(g, BOOL);
                    }
                    let t = self.ex(a.body, want);
                    self.locals.truncate(n);
                    out = self.either(out, t);
                }
                if *line > 0 {
                    self.is_covered(on, arms, *line);
                }
                out
            }
            E::While(c, b) => {
                let n = self.locals.len();
                self.ex(*c, BOOL);
                self.loops.push(None);
                self.ex(*b, UNIT);
                self.loops.pop();
                self.locals.truncate(n);
                UNIT
            }
            E::Loop(b) => {
                self.loops.push(None);
                self.ex(*b, UNIT);
                self.loops.pop().flatten().unwrap_or(NEVER)
            }
            E::For(p, over, b) => {
                let t = self.ex(*over, UNKNOWN);
                let t = self.item_of(t);
                let n = self.locals.len();
                self.pattern(*p, t, 0);
                self.loops.push(None);
                self.ex(*b, UNIT);
                self.loops.pop();
                self.locals.truncate(n);
                UNIT
            }
            E::Closure(params, ret, body, late) => self.closure(params, *ret, *body, *late, want),
            E::Range(a, b, closed) => {
                let t = match (a, b) {
                    (Some(a), Some(b)) => {
                        let a = self.ex(*a, UNKNOWN);
                        let b = self.ex(*b, a);
                        self.coerce(b, a);
                        let seen = self.see(a);
                        if let K::Var(_) = self.k(seen) { b } else { a }
                    }
                    (Some(a), None) | (None, Some(a)) => self.ex(*a, UNKNOWN),
                    (None, None) => UNKNOWN,
                };
                let n = match (a, b, closed) {
                    (Some(_), Some(_), false) => "Range",
                    (Some(_), Some(_), true) => "RangeInclusive",
                    (Some(_), None, _) => "RangeFrom",
                    (None, Some(_), false) => "RangeTo",
                    (None, Some(_), true) => "RangeToInclusive",
                    _ => "RangeFull",
                };
                self.adt(n, &[t])
            }
            E::Return(e) => {
                if let Some(e) = e {
                    let want = self.ret;
                    let t = self.ex(*e, want);
                    self.coerce(t, want);
                }
                NEVER
            }
            E::Break(e, named) => {
                let t = e.map_or(UNIT, |e| self.ex(e, UNKNOWN));
                if *named {
                    // Which loop is meant is not looked into.
                    self.loops.iter_mut().for_each(|l| *l = Some(UNKNOWN));
                } else if let Some(l) = self.loops.last_mut() {
                    l.get_or_insert(t);
                }
                NEVER
            }
            E::Continue => NEVER,
            E::Try(e) => {
                let t = self.ex(*e, UNKNOWN);
                self.settle_for(t);
                let t = self.see(t);
                let out = match self.k(t) {
                    K::Adt(i, a) if self.tab.known.is("Option", *i) || self.tab.known.is("Result", *i) => a[0],
                    _ => UNKNOWN,
                };
                self.blank_of("?", out, t);
                out
            }
            E::Await(e) => {
                let t = self.ex(*e, UNKNOWN);
                let t = self.see(t);
                let out = self.awaited(t);
                self.blank_of("await", out, t);
                out
            }
            E::Mac(kind, all, path) => {
                let t = match kind {
                    Mac::Same if all.len() == 1 => self.ex(all[0], want),
                    _ => {
                        self.every(all);
                        UNKNOWN
                    }
                };
                self.link_macro(*path);
                match kind {
                    Mac::Unit => UNIT,
                    Mac::Never => NEVER,
                    Mac::String => self.adt("String", &[]),
                    Mac::Str => TEXT,
                    Mac::Bool => BOOL,
                    Mac::Num => U32,
                    Mac::Same => t,
                    Mac::Write => self.adt("Result", &[UNIT, UNKNOWN]),
                    Mac::Odd => UNKNOWN,
                }
            }
            E::Soft(all, path, _, values) => {
                let last = self.w.rs(self.f).paths[*path as usize].segs.last().map_or(0, |s| s.name);
                if let Some(idents) = self.w.is_plain_macro(self.f, last) {
                    let r = self.w.rs(self.f);
                    // A name on its own may be anything, and the rest may use it.
                    let bare = |e: &Ix| match &r.exs[*e as usize] {
                        E::Path(p) if idents => Some(&r.paths[*p as usize]).filter(|p| p.segs.len() == 1).map(|p| p.segs[0].name),
                        _ => None,
                    };
                    let n = self.locals.len();
                    self.locals.extend(all.iter().filter_map(bare).filter(|n| *n != 0).map(|n| (n, UNKNOWN)));
                    // `check!(std::path::Path)` takes a type, and no such value is missing.
                    let (paths, others): (Vec<Ix>, Vec<Ix>) = all.iter().partition(|e| idents && matches!(r.exs[**e as usize], E::Path(_)));
                    self.every(&others);
                    let was = std::mem::take(&mut self.out);
                    self.every(&paths);
                    let got = std::mem::replace(&mut self.out, was);
                    self.out.edges.extend(got.edges);
                    self.out.possible.extend(got.possible.into_iter().chain(got.undeclared).chain(got.absent).chain(got.inherited));
                    self.locals.truncate(n);
                    self.link_macro(*path);
                    return UNKNOWN;
                }
                // What it does with these is not known: what they lead to is only possible.
                let was = std::mem::take(&mut self.out);
                self.every(all);
                let got = std::mem::replace(&mut self.out, was);
                if *values {
                    self.out.edges.extend(got.edges);
                    self.out.possible.extend(got.possible);
                    // Missed if it was there before, but no more than that.
                    self.out.inherited.extend(got.undeclared.into_iter().chain(got.absent).chain(got.inherited));
                } else {
                    self.out.possible.extend(got.edges.iter().map(|e| e.0).chain(got.possible));
                }
                self.link_macro(*path);
                UNKNOWN
            }
        }
    }

    pub fn link_macro(&mut self, path: Ix) {
        let r = self.w.rs(self.f);
        let segs = &r.paths[path as usize].segs;
        let Some(last) = segs.last() else { return };
        let w = self.n.walk(self.m, &r.paths[path as usize], Ns::Macro, false);
        // Those of this crate go by where they stand; others by what is imported, if that can be told.
        let mut all = self.n.macro_named(self.m, last.name);
        if let End::Found(f) = &w.end
            && !all.iter().any(|m| self.w.krate_of(m.file) == self.w.krate_of(self.f))
        {
            all = f.iter().filter_map(|(r, _)| if let Res::Item(i, _) = r { Some(*i) } else { None }).collect();
        }
        for m in all {
            self.edge(last.rf, gid(self.w, m));
        }
        if segs.len() > 1 {
            for (i, res) in &w.steps {
                if *i + 1 < segs.len() {
                    let g = self.res_gid(*res);
                    self.edge(segs[*i].rf, g);
                }
            }
        }
    }

    fn every(&mut self, all: &[Ix]) {
        for e in all {
            self.ex(*e, UNKNOWN);
        }
    }

    fn either(&mut self, a: Ty, b: Ty) -> Ty {
        if a == NEVER {
            return b;
        }
        if b != NEVER {
            self.coerce(b, a);
        }
        let s = self.see(a);
        if s == UNKNOWN && b != NEVER { b } else { a }
    }

    fn element_wanted(&mut self, want: Ty) -> Ty {
        let want = self.see(want);
        match self.k(want) {
            K::Array(t) | K::Slice(t) => *t,
            K::Adt(i, a) if self.tab.known.is("Vec", *i) => a[0],
            _ => UNKNOWN,
        }
    }

    fn elements(&mut self, all: &[Ix], want: Ty) -> Ty {
        let want = self.element_wanted_or(want);
        let mut t = self.var(Sort::Any);
        for (i, e) in all.iter().enumerate() {
            let x = self.ex(*e, if i == 0 { want } else { t });
            if i == 0 { t = x } else { self.coerce(x, t) }
        }
        t
    }

    fn element_wanted_or(&mut self, want: Ty) -> Ty {
        let t = self.element_wanted(want);
        if t == UNKNOWN { want } else { t }
    }

    fn literal(&mut self, l: Lit, want: Ty) -> Ty {
        let number = |n: Name| if n == 0 { None } else { prim(n) };
        match l {
            Lit::Int(n) | Lit::Float(n) if let Some(p) = number(n) => self.mk(K::Prim(p)),
            Lit::Int(_) | Lit::Float(_) => {
                let want = self.see(want);
                match (l, self.k(want)) {
                    (Lit::Int(_), K::Prim(Prim::Num(n))) if *n < 12 => want,
                    (Lit::Float(_), K::Prim(Prim::Num(n))) if *n >= 12 => want,
                    (Lit::Int(_), _) => self.var(Sort::Int),
                    _ => self.var(Sort::Float),
                }
            }
            Lit::Str => TEXT,
            Lit::Bool => BOOL,
            Lit::Char => CHAR,
            Lit::Byte => U8,
            Lit::Bytes => {
                let t = self.mk(K::Array(U8));
                self.reference(t)
            }
            Lit::CStr => {
                let t = self.adt("CStr", &[]);
                self.reference(t)
            }
        }
    }

    fn block(&mut self, all: &[Stmt], kind: BlockKind, scope: Ix, want: Ty) -> Ty {
        let (n, m) = (self.locals.len(), self.m);
        if scope != NO {
            self.m = self.base + scope;
        }
        let (ret, loops) = (self.ret, self.loops.len());
        let inner = if kind == BlockKind::Async {
            self.ret = self.var(Sort::Any);
            self.ret
        } else if kind == BlockKind::Odd {
            self.loops.push(None);
            UNKNOWN
        } else {
            want
        };
        let mut out = UNIT;
        // Of a statement with a `#[cfg]`: how many names there were before it, and whether it counts.
        let mut under: Option<(usize, Option<bool>)> = None;
        for (i, s) in all.iter().enumerate() {
            let (cond, before) = (under.take(), out);
            match s {
                Stmt::If(line) => {
                    under = Some((self.locals.len(), self.w.there(self.f, *line)));
                    continue;
                }
                Stmt::Let { pat, ty, init, or } => {
                    let said = ty.map(|t| self.lower(self.f, t, true));
                    let got = init.map(|e| self.ex(e, said.unwrap_or(UNKNOWN)));
                    let t = match (said, got) {
                        (Some(s), Some(g)) => {
                            self.coerce(g, s);
                            s
                        }
                        (Some(s), None) => s,
                        (None, Some(g)) => g,
                        (None, None) => self.var(Sort::Any),
                    };
                    if let Some(o) = or {
                        self.ex(*o, NEVER);
                    }
                    self.pattern(*pat, t, 0);
                    out = match out {
                        _ if got == Some(NEVER) => NEVER,
                        UNKNOWN => UNKNOWN,
                        _ => UNIT,
                    };
                }
                Stmt::Ex(e, semi) => {
                    if let E::Soft(_, path, words, _) = &self.w.rs(self.f).exs[*e as usize] {
                        self.softs.push(*path);
                        for w in words.iter().filter(|w| self.local(**w).is_none()).copied().collect::<Vec<_>>() {
                            if self.n.lexical(self.m, w, Ns::Value).all.is_empty() {
                                self.locals.push((w, UNKNOWN));
                            }
                        }
                    }
                    let last = i + 1 == all.len() && !semi;
                    let t = self.ex(*e, if last { inner } else { UNKNOWN });
                    out = if last || t == NEVER {
                        t
                    } else if out == NEVER {
                        NEVER
                    } else if out == UNKNOWN || self.see(t) == UNKNOWN {
                        // `abort!(..);` may be one that never comes back.
                        UNKNOWN
                    } else {
                        UNIT
                    };
                }
            }
            if let Some((n, there)) = cond {
                match there {
                    Some(true) => {}
                    Some(false) => self.locals.truncate(n),
                    None => self.locals[n..].iter_mut().for_each(|l| l.1 = UNKNOWN),
                }
                out = match there {
                    Some(true) => out,
                    _ if i + 1 == all.len() => UNKNOWN,
                    _ => before,
                };
            }
        }
        self.locals.truncate(n);
        self.m = m;
        match kind {
            BlockKind::Plain => out,
            BlockKind::Async => {
                let r = self.ret;
                self.coerce(out, r);
                self.ret = ret;
                self.future(r)
            }
            BlockKind::Odd => {
                let by_break = self.loops.get(loops).copied().flatten();
                self.loops.truncate(loops);
                if by_break.is_some() { UNKNOWN } else { out }
            }
        }
    }

    fn binary(&mut self, op: Op, a: Ix, b: Ix, want: Ty) -> Ty {
        if op == Op::Both {
            self.ex(a, BOOL);
            self.ex(b, BOOL);
            return BOOL;
        }
        let a = self.ex(a, if op == Op::Test { UNKNOWN } else { want });
        let sa = self.see(a);
        let hint = if matches!(op, Op::Shl | Op::Shr) || !matches!(self.k(sa), K::Prim(_)) { UNKNOWN } else { sa };
        let b = self.ex(b, hint);
        if op == Op::Test {
            let sb = self.see(b);
            if matches!(self.k(sa), K::Var(_)) || matches!(self.k(sb), K::Var(_)) {
                self.coerce(b, a);
            }
            return BOOL;
        }
        let bare = |s: &mut Self, t: Ty| {
            let t = s.see(t);
            if let K::Ref(_, x) = *s.k(t) { s.see(x) } else { t }
        };
        let (x, y) = (bare(self, a), bare(self, b));
        let plain = |s: &Self, t: Ty| matches!(s.k(t), K::Prim(_)) || matches!(s.k(t), K::Var(v) if s.vars[*v as usize].1 != Sort::Any);
        if plain(self, x) && (plain(self, y) || matches!(op, Op::Shl | Op::Shr)) {
            if !matches!(op, Op::Shl | Op::Shr) {
                self.coerce(x, y);
            }
            return x;
        }
        if matches!(self.k(x), K::Unknown | K::Var(_)) {
            return UNKNOWN;
        }
        let n = match op {
            Op::Add => "Add",
            Op::Sub => "Sub",
            Op::Mul => "Mul",
            Op::Div => "Div",
            Op::Rem => "Rem",
            Op::And => "BitAnd",
            Op::Or => "BitOr",
            Op::Xor => "BitXor",
            Op::Shl => "Shl",
            Op::Shr => "Shr",
            _ => return BOOL,
        };
        // `String + &str`, whatever is given.
        if self.known("String").is_some_and(|s| matches!(self.k(x), K::Adt(i, _) if *i == s)) {
            return x;
        }
        match self.known(n) {
            Some(o) => self.project(a, Some(o), OUTPUT, &[b]).unwrap_or(UNKNOWN),
            None => UNKNOWN,
        }
    }

    fn index(&mut self, a: Ty, i: Ty) -> Ty {
        let i = self.see(i);
        let is_range = matches!(self.k(i), K::Adt(x, _) if ["Range", "RangeFrom", "RangeTo", "RangeInclusive", "RangeToInclusive", "RangeFull"].iter().any(|n| self.tab.known.is(n, *x)));
        for t in self.steps(a).0 {
            match self.k(t).clone() {
                K::Array(x) | K::Slice(x) => {
                    return if is_range {
                        self.mk(K::Slice(x))
                    } else if matches!(self.k(i), K::Prim(_) | K::Var(_)) {
                        x
                    } else {
                        // `impl Index<Span> for [u8]`
                        let Some(o) = self.known("Index") else { return UNKNOWN };
                        self.project(t, Some(o), OUTPUT, &[i]).unwrap_or(UNKNOWN)
                    };
                }
                K::Prim(Prim::Str) => return STR,
                K::Adt(..) | K::Param(..) => {
                    let Some(o) = self.known("Index") else { return UNKNOWN };
                    let got = self.trying(|s| {
                        let r = s.project(t, Some(o), OUTPUT, &[i]);
                        let ok = r.is_some_and(|r| r != UNKNOWN);
                        (r.filter(|_| ok), ok)
                    });
                    if let Some(x) = got {
                        return self.see(x);
                    }
                }
                _ => {}
            }
        }
        UNKNOWN
    }

    /// What `for x in t` goes through.
    fn item_of(&mut self, t: Ty) -> Ty {
        self.settle_for(t);
        let Some(o) = self.known("IntoIterator") else { return UNKNOWN };
        self.project(t, Some(o), name("Item"), &[]).unwrap_or(UNKNOWN)
    }

    fn awaited(&mut self, t: Ty) -> Ty {
        let (Some(o), Some(into)) = (self.known("Future"), self.known("IntoFuture")) else { return UNKNOWN };
        match self.project(t, Some(o), OUTPUT, &[]) {
            Some(x) if x != UNKNOWN => x,
            _ => self.project(t, Some(into), OUTPUT, &[]).unwrap_or(UNKNOWN),
        }
    }

    /// Before something is asked of `t`: is it known by now?
    fn settle_for(&mut self, t: Ty) {
        let s = self.see(t);
        if self.pool.has_var(s) && !self.pending.is_empty() {
            self.settle();
        }
    }

    fn closure(&mut self, params: &[(Ix, Option<Ix>)], ret: Option<Ix>, body: Ix, late: bool, want: Ty) -> Ty {
        let wanted = self.callable(want);
        let mut ps = vec![];
        let n = self.locals.len();
        for (i, (p, t)) in params.iter().enumerate() {
            let w = wanted.as_ref().and_then(|w| w.0.get(i).copied());
            let ty = match t {
                Some(t) => {
                    let t = self.lower(self.f, *t, true);
                    if let Some(w) = w {
                        self.coerce(w, t);
                    }
                    t
                }
                None => w.unwrap_or_else(|| self.var(Sort::Any)),
            };
            self.pattern(*p, ty, 0);
            ps.push(ty);
        }
        let r = match ret {
            Some(t) => self.lower(self.f, t, true),
            None => self.var(Sort::Any),
        };
        if let Some(w) = &wanted
            && ret.is_none()
            && !late
        {
            // What it gives is what is wanted, if that is told.
            let w = self.see(w.1);
            if !self.pool.has_var(w) && !matches!(self.k(w), K::Unknown | K::Opaque(_) | K::Proj(..)) {
                self.unify(r, w);
            }
        }
        let (was, loops) = (std::mem::replace(&mut self.ret, r), std::mem::take(&mut self.loops));
        let got = self.ex(body, r);
        if got == NEVER {
            // `|| panic!()` gives whatever is wanted.
        } else {
            self.coerce(got, r);
        }
        (self.ret, self.loops) = (was, loops);
        self.locals.truncate(n);
        let given = if late { self.future(r) } else { r };
        self.closures.push((ps, given));
        let c = self.closures.len() as u32 - 1;
        self.mk(K::Closure(c))
    }

    // ── names among values ──────────────────────────────────────────────────

    fn local(&self, n: Name) -> Option<Ty> {
        self.locals.iter().rev().find(|l| l.0 == n).map(|l| l.1)
    }

    /// The type of what a path names.
    fn value(&mut self, p: Ix) -> Ty {
        match self.named(p) {
            Named::Ty(t) => t,
            Named::Fn(f) => {
                let (ps, r) = self.instance(p, &f);
                self.mk(K::Fn(ps.into(), r))
            }
            Named::Make(i, v, t) => {
                let Some(f) = self.fields_of(i, v) else { return UNKNOWN };
                if f.form != Form::Tuple {
                    return t;
                }
                let ps = self.field_types(i, f, t);
                self.mk(K::Fn(ps.into(), t))
            }
        }
    }

    fn turbo(&mut self, p: Ix) -> Option<Vec<Ty>> {
        let r = self.w.rs(self.f);
        let a = r.paths[p as usize].segs.last()?.args;
        let a = r.args.get(a as usize)?;
        Some(a.tys.iter().map(|t| self.lower(self.f, *t, true)).collect())
    }

    fn instance(&mut self, p: Ix, f: &Found) -> (Vec<Ty>, Ty) {
        let turbo = self.turbo(p);
        let (mut ps, r) = self.signature(f.it, &f.sub, turbo);
        // `Foo::bar` for `fn bar(&self)`: that comes first.
        if let What::Fn(x) = &self.w.item(f.it).what {
            let me = match x.take {
                Take::Not => return (ps, r),
                Take::Own => f.me,
                Take::Ref => self.reference(f.me),
                Take::Mut => self.mk(K::Ref(true, f.me)),
                Take::Typed => {
                    let t = self.lower(f.it.file, x.params[0].1, false);
                    self.pool.subst(t, &f.sub)
                }
            };
            ps.insert(0, me);
        }
        (ps, r)
    }

    fn fields_of(&self, i: It, v: Option<Ix>) -> Option<&'a Fields> {
        match (&self.w.item(i).what, v) {
            (What::Struct(f) | What::Union(f), None) => Some(f),
            (What::Enum(vs), Some(v)) => Some(&vs[v as usize].fields),
            _ => None,
        }
    }

    fn field_types(&mut self, i: It, f: &Fields, t: Ty) -> Vec<Ty> {
        let args = if let K::Adt(_, a) = self.k(t) { a.to_vec() } else { vec![] };
        let sub = Sub(vec![(i.file, self.w.item(i).gens, args, None)]);
        f.list
            .iter()
            .map(|x| {
                let t = self.lower(i.file, x.ty, false);
                self.pool.subst(t, &sub)
            })
            .collect()
    }

    /// What a path among values names; links all of it.
    fn named(&mut self, p: Ix) -> Named {
        let r = self.w.rs(self.f);
        let path = &r.paths[p as usize];
        let segs = &path.segs;
        let odd = Named::Ty(UNKNOWN);
        if path.start == Start::Plain && segs.len() == 1 {
            if let Some(t) = self.local(segs[0].name) {
                return Named::Ty(t);
            }
            if segs[0].name == SELF {
                return odd;
            }
        }
        let first = segs[0].name;
        let (base, at) = match path.start {
            Start::Odd => return odd,
            Start::Of(t, n) => {
                let me = self.lower(self.f, t, true);
                if n == 0 {
                    (me, 0)
                } else {
                    let b = self.bound_of(self.f, self.m, &segs[..n as usize], me);
                    let start = if segs[0].name == 0 { Start::Global } else { Start::Plain };
                    let from = (segs[0].name == 0) as usize;
                    let w = self.n.walk_segs(self.m, start, &segs[from..n as usize], Ns::Type, false);
                    self.link_steps(&segs[from..n as usize], &w, true);
                    let (Some(b), Some(s)) = (b, segs.get(n as usize)) else { return odd };
                    return self.of_trait(b.of, b.args.to_vec(), me, s);
                }
            }
            Start::Plain if first == SELF_TY => {
                let me = self.me(self.f, path.around);
                if segs.len() == 1 {
                    // `Self(a, b)`, and `Self` of a struct with nothing in it.
                    let K::Adt(i, _) = *self.k(me) else { return odd };
                    let g = gid(self.w, i);
                    self.edge(segs[0].rf, g);
                    return Named::Make(i, None, me);
                }
                (me, 1)
            }
            Start::Plain if let Some((g, x, is_const)) = self.param(self.f, path.around, first) => {
                if is_const {
                    return Named::Ty(if segs.len() == 1 { UNKNOWN } else { UNKNOWN });
                }
                (self.mk(K::Param(self.f, g, x)), 1)
            }
            _ => {
                let w = self.n.walk(self.m, path, Ns::Value, false);
                self.link_steps(segs, &w, true);
                match w.end {
                    End::Found(all) => {
                        let args = segs.last().map_or(NO, |s| s.args);
                        let [(res, _)] = all[..] else { return odd };
                        return match res {
                            Res::Item(i, _) => match &self.w.item(i).what {
                                What::Fn(_) => Named::Fn(Box::new(Found {
                                    it: i,
                                    sub: Sub::default(),
                                    me: UNKNOWN,
                                    via: None,
                                    sure: true,
                                    rival: false,
                                })),
                                What::Struct(_) => {
                                    let t = self.res_type(res, self.f, args, true);
                                    Named::Make(i, None, t)
                                }
                                What::Const { ty, .. } => Named::Ty(self.lower(i.file, *ty, false)),
                                _ => odd,
                            },
                            Res::Variant(i, v, _) => {
                                let args = if args == NO && segs.len() > 1 { segs[segs.len() - 2].args } else { args };
                                let t = self.res_type(res, self.f, args, true);
                                Named::Make(i, Some(v), t)
                            }
                            _ => odd,
                        };
                    }
                    End::Of(res, at) => {
                        if let Res::Item(i, _) = res
                            && let What::Trait { .. } = self.w.item(i).what
                        {
                            // `Default::default()`: of what, the rest tells.
                            let me = self.var(Sort::Any);
                            let count = self.w.rs(i.file).gens[self.w.item(i).gens as usize].params.len();
                            let args: Vec<Ty> = (0..count).map(|_| self.var(Sort::Any)).collect();
                            return self.of_trait(i, args, me, &segs[at]);
                        }
                        (self.res_type(res, self.f, segs[at - 1].args, true), at)
                    }
                    _ => return odd,
                }
            }
        };
        let Some(s) = segs.get(at) else { return odd };
        if segs.len() > at + 1 {
            // `T::Item::new()`
            let mut t = base;
            for s in &segs[at..segs.len() - 1] {
                t = self.inner_type(self.f, path.around, t, s.name, at == 1 && first == SELF_TY);
            }
            return self.of_type(t, &segs[segs.len() - 1]);
        }
        self.of_type(base, s)
    }

    /// `T::s`
    fn of_type(&mut self, t: Ty, s: &Seg) -> Named {
        let t = self.see(t);
        if let K::Adt(i, _) = *self.k(t)
            && let What::Enum(vs) = &self.w.item(i).what
            && let Some(v) = vs.iter().position(|v| v.name == s.name)
        {
            let g = vs[v].def.map(|def| Gid { file: i.file, def });
            self.edge(s.rf, g);
            return Named::Make(i, Some(v as u32), t);
        }
        let p = self.associated(t, s.name);
        self.told(s.rf, &p);
        let Pick::Found(f) = p else { return Named::Ty(UNKNOWN) };
        match &self.w.item(f.it).what {
            What::Fn(_) => Named::Fn(f),
            What::Const { ty, .. } => {
                let ty = self.lower(f.it.file, *ty, false);
                Named::Ty(self.pool.subst(ty, &f.sub))
            }
            _ => Named::Ty(UNKNOWN),
        }
    }

    /// `<me as of>::s`
    fn of_trait(&mut self, of: It, args: Vec<Ty>, me: Ty, s: &Seg) -> Named {
        let odd = Named::Ty(UNKNOWN);
        let all: Vec<(It, It)> = self.tab.traits.get(&s.name).cloned().unwrap_or_default();
        let supers = self.supers(of);
        let Some(&(o, it)) = all.iter().find(|x| x.0 == of).or_else(|| all.iter().find(|x| supers.contains(&x.0))) else {
            if !self.w.item(of).open && self.w.is_own(of.file) && s.rf != NO && !self.is_made(s.name) {
                self.out.absent.push(s.rf);
            }
            return odd;
        };
        let g = gid(self.w, it);
        self.edge(s.rf, g);
        let args = if o == of { args } else { vec![] };
        let sub = Sub(vec![(o.file, self.w.item(o).gens, args.clone(), Some(me))]);
        self.pending.push((me, B { of: o, args: args.into(), named: [].into() }));
        match &self.w.item(it).what {
            What::Fn(_) => Named::Fn(Box::new(Found { it, sub, me, via: None, sure: true, rival: false })),
            What::Const { ty, .. } => {
                let ty = self.lower(it.file, *ty, false);
                Named::Ty(self.pool.subst(ty, &sub))
            }
            _ => odd,
        }
    }

    pub fn supers(&mut self, t: It) -> Vec<It> {
        let mut out = vec![t];
        let mut i = 0;
        while i < out.len() && i < 40 {
            let t = out[i];
            if let What::Trait { supers, .. } = &self.w.item(t).what {
                for b in self.all_bounds(t.file, supers, UNKNOWN).iter() {
                    if !out.contains(&b.of) {
                        out.push(b.of);
                    }
                }
            }
            i += 1;
        }
        out
    }

    // ── calls ───────────────────────────────────────────────────────────────

    fn call(&mut self, f: Ix, given: &[Ix], want: Ty) -> Ty {
        let r = self.w.rs(self.f);
        let E::Path(p) = r.exs[f as usize] else {
            let t = self.ex(f, UNKNOWN);
            return self.call_value(t, given);
        };
        let rf = r.paths[p as usize].segs.last().map_or(NO, |s| s.rf);
        match self.named(p) {
            Named::Ty(t) => self.call_value(t, given),
            Named::Fn(f) => {
                let (ps, ret) = self.instance(p, &f);
                let sure = f.sure;
                self.count(rf, f.it, ps.len(), given.len(), sure);
                self.arguments(&ps, given, ret, want)
            }
            Named::Make(i, v, t) => {
                let Some(fs) = self.fields_of(i, v) else {
                    self.every(given);
                    return t;
                };
                if fs.form == Form::Tuple && fs.list.len() != given.len() && rf != NO && !fs.list.iter().any(|f| f.dim) {
                    let g = match v {
                        Some(v) => self.res_gid(Res::Variant(i, v, 0)),
                        None => gid(self.w, i),
                    };
                    if let Some(g) = g {
                        self.out.misfits.push((rf, g, passes(given.len(), fs.list.len())));
                    }
                }
                let ps = self.field_types(i, fs, t);
                self.arguments(&ps, given, t, want)
            }
        }
    }

    fn count(&mut self, rf: Ix, f: It, takes: usize, given: usize, sure: bool) {
        let it = self.w.item(f);
        let What::Fn(x) = &it.what else { return };
        if takes == given || x.rest || it.open || rf == NO || !sure {
            return;
        }
        if let Some(g) = gid(self.w, f)
            && self.w.is_own(f.file)
            && self.w.there(f.file, it.line) == Some(true)
        {
            self.out.misfits.push((rf, g, passes(given, takes)));
        }
    }

    fn call_value(&mut self, t: Ty, given: &[Ix]) -> Ty {
        match self.callable(t) {
            Some((ps, r)) => self.arguments(&ps, given, r, UNKNOWN),
            None => {
                self.every(given);
                UNKNOWN
            }
        }
    }

    /// Values for parameters `ps`; closures last, when more is known of what they take.
    fn arguments(&mut self, ps: &[Ty], given: &[Ix], ret: Ty, want: Ty) -> Ty {
        let r = self.w.rs(self.f);
        // `let x: Vec<Foo> = Vec::new()`: what is wanted tells about the parameters.
        let (sr, sw) = (self.see(ret), self.see(want));
        if self.pool.has_var(sr) && sw != UNKNOWN && !matches!(self.k(sw), K::Var(_)) && !matches!(self.k(sr), K::Var(_)) {
            self.trying(|s| {
                let ok = s.unify(sr, sw);
                ((), ok)
            });
        }
        let late = |e: Ix| matches!(r.exs[e as usize], E::Closure(..));
        for (i, e) in given.iter().enumerate().filter(|(_, e)| !late(**e)) {
            let w = ps.get(i).copied().unwrap_or(UNKNOWN);
            let t = self.ex(*e, w);
            self.coerce(t, w);
            // `impl Into<X>`, `F: Fn(A) -> B` with a function by name.
            if let K::Opaque(bs) = self.k(w).clone() {
                for b in bs.iter() {
                    self.pending.push((t, b.clone()));
                }
            }
        }
        if given.iter().any(|e| late(*e)) {
            self.settle();
        }
        for (i, e) in given.iter().enumerate().filter(|(_, e)| late(**e)) {
            let w = ps.get(i).copied().unwrap_or(UNKNOWN);
            let t = self.ex(*e, w);
            if let K::Opaque(bs) = self.k(w).clone() {
                for b in bs.iter() {
                    self.pending.push((t, b.clone()));
                }
            }
            self.coerce(t, w);
            self.settle();
        }
        self.settle_for(ret);
        self.see(ret)
    }

    fn call_method(&mut self, o: Ix, m: Mention, args: Ix, given: &[Ix], want: Ty) -> Ty {
        let t = self.ex(o, UNKNOWN);
        self.settle_for(t);
        self.note(m.rf, t);
        let p = self.method(t, m.name);
        self.told(m.rf, &p);
        let Pick::Found(f) = p else {
            // `(self.f)(x)` aside, a field cannot be called like this.
            self.every(given);
            return UNKNOWN;
        };
        let turbo = self.w.rs(self.f).args.get(args as usize).map(|a| a.tys.clone());
        let turbo = turbo.map(|a| a.iter().map(|t| self.lower(self.f, *t, true)).collect());
        let (ps, ret) = self.signature(f.it, &f.sub, turbo);
        self.count(m.rf, f.it, ps.len(), given.len(), f.sure);
        if let Some(of) = self.trait_of(f.it) {
            // `a.into()`, `x.add(y)`: which of the forms of the trait, its arguments tell.
            let s = &f.sub.0[0];
            if !s.2.is_empty() {
                self.pending.push((f.me, B { of, args: s.2.clone().into(), named: [].into() }));
            }
        }
        let t = self.arguments(&ps, given, ret, want);
        // Of two that may be meant, what the first gives says nothing.
        if f.sure || !self.pool.has_unknown(t) && !f.rival { t } else { UNKNOWN }
    }

    pub fn trait_of(&self, f: It) -> Option<It> {
        match self.w.item(f).owner {
            Owner::Trait(ix) => Some(It { file: f.file, ix }),
            _ => None,
        }
    }

    /// `X { a: 1, b, ..c }`
    fn make(&mut self, p: Ix, fields: &[(Mention, Ix)], base: Option<Ix>, loose: bool, want: Ty) -> Ty {
        let (i, v, t) = self.shape(p);
        let want = self.see(want);
        if t != UNKNOWN && matches!(self.k(want), K::Adt(..)) {
            self.trying(|s| {
                let ok = s.unify(t, want);
                ((), ok)
            });
        }
        let fs = i.and_then(|i| Some((i, self.fields_of(i, v)?)));
        let tys = fs.map_or(vec![], |(i, f)| self.field_types(i, f, t));
        let mut had = vec![];
        for (m, e) in fields {
            let at = fs.and_then(|(_, f)| f.list.iter().position(|x| x.name == m.name));
            if let (Some((i, f)), Some(at)) = (fs, at) {
                self.edge(m.rf, f.list[at].def.map(|def| Gid { file: i.file, def }));
                had.push(at);
                if v.is_none() && !self.sees_field(i, &f.list[at]) && m.rf != NO {
                    self.out.edges.retain(|e| e.0 != m.rf);
                    self.out.absent.push(m.rf);
                }
            } else if let Some((i, _)) = fs
                && !self.w.item(i).open
                && m.rf != NO
            {
                self.out.absent.push(m.rf);
            } else if m.rf != NO {
                self.out.possible.push(m.rf);
            }
            let w = at.map_or(UNKNOWN, |a| tys[a]);
            let got = self.ex(*e, w);
            self.coerce(got, w);
        }
        if let Some(b) = base {
            self.ex(b, t);
        } else if let Some((i, f)) = fs
            && !loose
            && !self.w.item(i).open
            && !matches!(self.w.item(i).what, What::Union(_))
        {
            self.lacking(p, i, f, &had, |_| true);
        }
        t
    }

    fn sees_field(&self, i: It, x: &Field) -> bool {
        let from = self.w.at(i.file, self.w.item(i).scope, self.w.inst(self.m).krate);
        from.is_none_or(|m| self.w.sees(self.w.see(m, x.vis), self.m))
    }

    /// Fields that have to be named and are not.
    fn lacking(&mut self, p: Ix, i: It, f: &Fields, had: &[usize], _all: impl Fn(&Field) -> bool) {
        let r = self.w.rs(self.f);
        let Some(line) =
            r.paths[p as usize].segs.iter().find(|s| s.rf != NO).map(|s| self.w.files[self.f as usize].facts.refs[s.rf as usize].line)
        else {
            return;
        };
        for (n, x) in f.list.iter().enumerate() {
            if !had.iter().any(|h| *h == n || f.list[*h].name == x.name)
                && !x.dim
                && let Some(def) = x.def
                && self.w.is_own(i.file)
            {
                self.out.lacks.push((line, Gid { file: i.file, def }, None, false));
            }
        }
    }

    /// The struct or variant that a path before `{` or in a pattern names; links it.
    fn shape(&mut self, p: Ix) -> (Option<It>, Option<Ix>, Ty) {
        let r = self.w.rs(self.f);
        let path = &r.paths[p as usize];
        let segs = &path.segs;
        let none = (None, None, UNKNOWN);
        if path.start == Start::Plain && segs[0].name == SELF_TY {
            let me = self.me(self.f, path.around);
            let me = self.see(me);
            let K::Adt(i, _) = *self.k(me) else { return none };
            if segs.len() == 1 {
                let g = gid(self.w, i);
                self.edge(segs[0].rf, g);
                return (Some(i), None, me);
            }
            return self.variant(i, &segs[1], me);
        }
        if let Start::Of(..) | Start::Odd = path.start {
            return none;
        }
        let w = self.n.walk(self.m, path, Ns::Type, false);
        self.link_steps(segs, &w, true);
        match w.end {
            End::Found(all) => {
                let [(res, _)] = all[..] else { return none };
                let args = segs.last().map_or(NO, |s| s.args);
                match res {
                    Res::Variant(i, v, _) => {
                        let args = if args == NO && segs.len() > 1 { segs[segs.len() - 2].args } else { args };
                        let t = self.res_type(res, self.f, args, true);
                        (Some(i), Some(v), t)
                    }
                    _ => {
                        let t = self.res_type(res, self.f, args, true);
                        let t = self.see(t);
                        let K::Adt(i, _) = *self.k(t) else { return none };
                        (Some(i), None, t)
                    }
                }
            }
            // `Alias::Variant`
            End::Of(res, at) if at + 1 == segs.len() => {
                let t = self.res_type(res, self.f, segs[at - 1].args, true);
                let t = self.see(t);
                let K::Adt(i, _) = *self.k(t) else { return none };
                self.variant(i, &segs[at], t)
            }
            _ => none,
        }
    }

    fn variant(&mut self, i: It, s: &Seg, t: Ty) -> (Option<It>, Option<Ix>, Ty) {
        let it = self.w.item(i);
        let What::Enum(vs) = &it.what else { return (None, None, UNKNOWN) };
        match vs.iter().position(|v| v.name == s.name) {
            Some(v) => {
                let g = vs[v].def.map(|def| Gid { file: i.file, def });
                self.edge(s.rf, g);
                (Some(i), Some(v as u32), t)
            }
            None => {
                if !it.open && s.rf != NO && !self.is_made(s.name) {
                    self.out.absent.push(s.rf);
                }
                (None, None, UNKNOWN)
            }
        }
    }

    // ── patterns ────────────────────────────────────────────────────────────

    /// Takes `t` apart. `by`: 0 by value, 1 what is found is behind `&`, 2 behind `&mut`.
    fn pattern(&mut self, p: Ix, t: Ty, by: u8) {
        if self.fuel == 0 {
            return;
        }
        self.fuel -= 1;
        let r = self.w.rs(self.f);
        let through = |s: &mut Self, t: Ty, by: u8| match by {
            0 => t,
            _ if t == UNKNOWN => UNKNOWN,
            b => s.mk(K::Ref(b == 2, t)),
        };
        // Looks through references as patterns do.
        let bare = |s: &mut Self, t: Ty, mut by: u8| {
            let mut t = s.see(t);
            while let K::Ref(m, x) = *s.k(t) {
                by = if by == 1 || !m { 1 } else { 2 };
                t = s.see(x);
            }
            (t, by)
        };
        match &r.pats[p as usize] {
            Pa::Unknown | Pa::Wild | Pa::Rest => {}
            Pa::Bind(n, rf, by_ref, sub) => {
                if *rf != NO {
                    let g = self.n.lexical(self.m, *n, Ns::Value);
                    let is_const = |r: &Res| match r {
                        Res::Item(i, _) => matches!(self.w.item(*i).what, What::Const { .. } | What::Struct(_)),
                        Res::Variant(..) => true,
                        _ => false,
                    };
                    if g.all.iter().any(|(r, _)| is_const(r)) {
                        for (r, _) in &g.all {
                            let g = self.res_gid(*r);
                            self.edge(*rf, g);
                        }
                        return;
                    }
                    if g.unknown {
                        self.out.possible.push(*rf);
                    }
                }
                let x = if *by_ref && by == 0 { self.reference(t) } else { through(self, t, by) };
                self.locals.push((*n, x));
                if let Some(s) = sub {
                    self.pattern(*s, t, by);
                }
            }
            Pa::Path(p) => {
                if let Named::Make(_, _, t2) = self.named(*p) {
                    let (t, _) = bare(self, t, by);
                    self.coerce(t2, t);
                }
            }
            Pa::Ref(p) => {
                let t = self.see(t);
                if let K::Ref(_, x) = *self.k(t) {
                    self.pattern(*p, x, by);
                } else {
                    self.pattern(*p, if by > 0 { t } else { UNKNOWN }, 0);
                }
            }
            Pa::Or(all) => {
                for (i, x) in all.iter().enumerate() {
                    let n = self.locals.len();
                    self.pattern(*x, t, by);
                    // All bind the same names.
                    if i > 0 {
                        self.locals.truncate(n);
                    }
                }
            }
            Pa::Ex(e) => {
                self.ex(*e, UNKNOWN);
            }
            Pa::Tuple(all) => {
                let (t, by) = bare(self, t, by);
                let ts = match self.k(t) {
                    K::Tuple(ts) => ts.to_vec(),
                    K::Var(_) if !all.iter().any(|p| matches!(r.pats[*p as usize], Pa::Rest)) => {
                        let ts: Vec<Ty> = all.iter().map(|_| self.var(Sort::Any)).collect();
                        let whole = self.mk(K::Tuple(ts.clone().into()));
                        self.unify(whole, t);
                        ts
                    }
                    _ => vec![],
                };
                self.parts(all, &ts, by);
            }
            Pa::Slice(all) => {
                let (t, by) = bare(self, t, by);
                let e = match self.k(t) {
                    K::Slice(e) | K::Array(e) => *e,
                    _ => UNKNOWN,
                };
                for x in all.iter() {
                    match &r.pats[*x as usize] {
                        // `rest @ ..`
                        Pa::Bind(n, _, by_ref, Some(s)) if matches!(r.pats[*s as usize], Pa::Rest) => {
                            let s = if e == UNKNOWN { UNKNOWN } else { self.mk(K::Slice(e)) };
                            let s = if *by_ref && by == 0 { self.reference(s) } else { through(self, s, by) };
                            self.locals.push((*n, s));
                        }
                        _ => self.pattern(*x, e, by),
                    }
                }
            }
            Pa::Of(p, all) => {
                let (t, by) = bare(self, t, by);
                let rf = r.paths[*p as usize].segs.last().map_or(NO, |s| s.rf);
                let Named::Make(i, v, mine) = self.named(*p) else {
                    self.parts(all, &[], by);
                    return;
                };
                self.coerce(mine, t);
                let Some(fs) = self.fields_of(i, v) else {
                    self.parts(all, &[], by);
                    return;
                };
                let rest = all.iter().any(|p| matches!(r.pats[*p as usize], Pa::Rest));
                if fs.form == Form::Tuple && !fs.list.iter().any(|f| f.dim) && rf != NO {
                    let bad = if rest { all.len() - 1 > fs.list.len() } else { all.len() != fs.list.len() };
                    let g = match v {
                        Some(v) => self.res_gid(Res::Variant(i, v, 0)),
                        None => gid(self.w, i),
                    };
                    if bad && let Some(g) = g {
                        self.out.misfits.push((rf, g, format!("takes {} apart, it has {}", all.len() - rest as usize, fs.list.len())));
                    }
                }
                let ts = self.field_types(i, fs, mine);
                self.parts(all, &ts, by);
            }
            Pa::Struct(p, fields, rest) => {
                let (t, by) = bare(self, t, by);
                let (i, v, mine) = self.shape(*p);
                self.coerce(mine, t);
                let fs = i.and_then(|i| Some((i, self.fields_of(i, v)?)));
                let tys = fs.map_or(vec![], |(i, f)| self.field_types(i, f, mine));
                let mut had = vec![];
                for (m, x) in fields.iter() {
                    let at = fs.and_then(|(_, f)| f.list.iter().position(|x| x.name == m.name));
                    if let (Some((i, f)), Some(at)) = (fs, at) {
                        self.edge(m.rf, f.list[at].def.map(|def| Gid { file: i.file, def }));
                        had.push(at);
                    } else if m.rf != NO {
                        match fs {
                            Some((i, _)) if !self.w.item(i).open => self.out.absent.push(m.rf),
                            _ => self.out.possible.push(m.rf),
                        }
                    }
                    self.pattern(*x, at.map_or(UNKNOWN, |a| tys[a]), by);
                }
                if let Some((i, f)) = fs
                    && !rest
                    && !self.w.item(i).open
                    && !matches!(self.w.item(i).what, What::Union(_))
                {
                    self.lacking(*p, i, f, &had, |_| true);
                }
            }
        }
    }

    fn parts(&mut self, all: &[Ix], ts: &[Ty], by: u8) {
        let r = self.w.rs(self.f);
        let rest = all.iter().position(|p| matches!(r.pats[*p as usize], Pa::Rest));
        for (i, x) in all.iter().enumerate() {
            let at = match rest {
                Some(k) if i > k => (ts.len() + i).checked_sub(all.len()),
                Some(k) if i == k => continue,
                _ => Some(i),
            };
            let t = at.and_then(|a| ts.get(a)).copied().unwrap_or(UNKNOWN);
            self.pattern(*x, t, by);
        }
    }

    /// Does a `match` on an enum have an arm for each variant?
    fn is_covered(&mut self, on: Ty, arms: &[Arm], line: u32) {
        let mut t = self.see(on);
        while let K::Ref(_, x) = *self.k(t) {
            t = self.see(x);
        }
        let K::Adt(i, _) = *self.k(t) else { return };
        let it = self.w.item(i);
        let What::Enum(vs) = &it.what else { return };
        if it.open || !self.w.is_own(i.file) || vs.iter().any(|v| v.dim) {
            return;
        }
        let r = self.w.rs(self.f);
        let mut todo: Vec<Ix> = arms.iter().map(|a| a.pat).collect();
        let mut had: Vec<Name> = vec![];
        while let Some(p) = todo.pop() {
            match &r.pats[p as usize] {
                Pa::Or(all) => todo.extend(all.iter()),
                Pa::Ref(p) | Pa::Bind(_, _, _, Some(p)) => todo.push(*p),
                Pa::Path(p) | Pa::Of(p, _) | Pa::Struct(p, ..) => had.extend(r.paths[*p as usize].segs.last().map(|s| s.name)),
                Pa::Bind(n, rf, _, None) if *rf != NO && vs.iter().any(|v| v.name == *n) => had.push(*n),
                _ => return,
            }
        }
        for v in vs.iter().filter(|v| !had.contains(&v.name)) {
            if let Some(def) = v.def {
                self.out.lacks.push((line, Gid { file: i.file, def }, None, false));
            }
        }
    }

    /// For debugging.
    pub fn show(&mut self, t: Ty, deep: u32) -> String {
        let t = self.see(t);
        if deep > 6 {
            return "..".into();
        }
        let list = |s: &mut Self, ts: &[Ty]| ts.iter().map(|t| s.show(*t, deep + 1)).collect::<Vec<_>>().join(", ");
        match self.k(t).clone() {
            K::Unknown => "?".into(),
            K::Never => "!".into(),
            K::Prim(Prim::Num(n)) => NUMBERS[n as usize].into(),
            K::Prim(p) => format!("{p:?}").to_lowercase(),
            K::Adt(i, a) => {
                let n = self.w.item(i).def.map_or("", |d| &*self.w.files[i.file as usize].facts.defs[d as usize].name);
                if a.is_empty() { n.into() } else { format!("{n}<{}>", list(self, &a)) }
            }
            K::Param(f, g, i) => format!("P{f}.{g}.{}", i as i32),
            K::Ref(m, t) => format!("&{}{}", if m { "mut " } else { "" }, self.show(t, deep + 1)),
            K::Ptr(t) => format!("*{}", self.show(t, deep + 1)),
            K::Slice(t) => format!("[{}]", self.show(t, deep + 1)),
            K::Array(t) => format!("[{}; _]", self.show(t, deep + 1)),
            K::Tuple(a) => format!("({})", list(self, &a)),
            K::Fn(a, r) => format!("fn({}) -> {}", list(self, &a), self.show(r, deep + 1)),
            K::Closure(c) => {
                let (a, r) = self.closures[c as usize].clone();
                format!("|{}| {}", list(self, &a), self.show(r, deep + 1))
            }
            K::Dyn(b) | K::Opaque(b) => {
                let one = |s: &mut Self, b: &B| {
                    let n = s.w.item(b.of).def.map_or("", |d| &*s.w.files[b.of.file as usize].facts.defs[d as usize].name);
                    let named: Vec<String> = b.named.iter().map(|n| s.show(n.1, deep + 1)).collect();
                    format!("{n}<{}; {}>", list(s, &b.args), named.join(", "))
                };
                format!("impl {}", b.iter().map(|b| one(self, b)).collect::<Vec<_>>().join(" + "))
            }
            K::Proj(t, of, ..) => format!("<{} as {of:?}>::_", self.show(t, deep + 1)),
            K::Var(v) => format!("_{v}{:?}", self.vars[v as usize].1),
        }
    }
}

fn passes(given: usize, takes: usize) -> String {
    format!("passes {given}, takes {takes}")
}

fn has_hole(r: &Rs, t: Ix, deep: u32) -> bool {
    if deep > 20 {
        return false;
    }
    let one = |t: &Ix| has_hole(r, *t, deep + 1);
    match &r.tys[t as usize] {
        T::Infer => true,
        T::Ref(_, t) | T::Ptr(t) | T::Slice(t) | T::Array(t) => one(t),
        T::Tuple(ts) => ts.iter().any(one),
        T::Fn(ts, ret) => ts.iter().any(one) || ret.iter().any(one),
        T::Path(p) => r.paths[*p as usize].segs.iter().filter_map(|s| r.args.get(s.args as usize)).any(|a| a.tys.iter().any(one)),
        _ => false,
    }
}

/// What a path among values names.
enum Named {
    Ty(Ty),
    Fn(Box<Found>),
    /// A struct or variant, and the type it makes.
    Make(It, Option<Ix>, Ty),
}

impl Known {
    pub fn find(n: &Names) -> Known {
        let mut k = Known::default();
        let Some(root) = n.w.roots.get(2).copied().flatten() else { return k };
        for (what, place) in KNOWN {
            let segs = [name("crate"), name(place), name(what)].map(|n| Seg { name: n, rf: NO, args: NO });
            if let End::Found(all) = n.walk_segs(root, Start::Plain, &segs, Ns::Type, false).end
                && let Some(i) = all.iter().find_map(|(r, _)| if let Res::Item(i, _) = r { Some(*i) } else { None })
            {
                k.of.insert(what, i);
            }
        }
        k
    }
}
