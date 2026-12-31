//! Types as values: each different one is kept once, so that comparing is comparing numbers.

use super::names::{It, Prim};
use super::*;
use rustc_hash::FxHashMap;

pub type Ty = u32;

pub const UNKNOWN: Ty = 0;
pub const NEVER: Ty = 1;
pub const UNIT: Ty = 2;
pub const BOOL: Ty = 3;
pub const CHAR: Ty = 4;
pub const STR: Ty = 5;
/// `&str`
pub const TEXT: Ty = 6;
/// The first of the numbers, in the order of [`super::names::NUMBERS`].
pub const FIRST_NUMBER: Ty = 7;
pub const U8: Ty = FIRST_NUMBER + 6;
pub const U32: Ty = FIRST_NUMBER + 8;
pub const USIZE: Ty = FIRST_NUMBER + 11;

/// The place of `Self` among the parameters of a trait.
pub const ME: u32 = u32::MAX;

/// `Trait<args, name = ty>`
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct B {
    pub of: It,
    pub args: Box<[Ty]>,
    pub named: Box<[(Name, Ty)]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum K {
    Unknown,
    Never,
    Prim(Prim),
    Adt(It, Box<[Ty]>),
    /// Parameter `.2` of the generics `.1` in file `.0`.
    Param(u32, Ix, u32),
    Ref(bool, Ty),
    Ptr(Ty),
    Slice(Ty),
    Array(Ty),
    Tuple(Box<[Ty]>),
    Fn(Box<[Ty]>, Ty),
    /// One of the closures of the function at hand.
    Closure(u32),
    Dyn(Box<[B]>),
    /// `impl Trait`
    Opaque(Box<[B]>),
    /// `<.0 as .1<.3>>::.2`
    Proj(Ty, Option<It>, Name, Box<[Ty]>),
    /// To be found out.
    Var(u32),
}

const HAS_PARAM: u8 = 1;
const HAS_VAR: u8 = 2;
const HAS_UNKNOWN: u8 = 4;

pub struct Pool {
    all: Vec<K>,
    flags: Vec<u8>,
    seen: FxHashMap<K, Ty>,
}

impl Default for Pool {
    fn default() -> Self {
        let mut p = Pool { all: vec![], flags: vec![], seen: FxHashMap::default() };
        let first =
            [K::Unknown, K::Never, K::Tuple([].into()), K::Prim(Prim::Bool), K::Prim(Prim::Char), K::Prim(Prim::Str), K::Ref(false, STR)];
        for k in first.into_iter().chain((0..14).map(|n| K::Prim(Prim::Num(n)))) {
            p.add(k);
        }
        p
    }
}

/// What to put for the parameters: for generics `.1` of file `.0` these, and this for `Self`.
#[derive(Debug, Clone, Default)]
pub struct Sub(pub Vec<(u32, Ix, Vec<Ty>, Option<Ty>)>);

impl Pool {
    pub fn add(&mut self, k: K) -> Ty {
        if let Some(t) = self.seen.get(&k) {
            return *t;
        }
        let of = |ts: &[Ty]| ts.iter().fold(0, |f, t| f | self.flags[*t as usize]);
        let bounds = |bs: &[B]| bs.iter().fold(0, |f, b| f | of(&b.args) | b.named.iter().fold(0, |f, n| f | self.flags[n.1 as usize]));
        let f = match &k {
            K::Unknown => HAS_UNKNOWN,
            K::Never | K::Prim(_) | K::Closure(_) => 0,
            K::Adt(_, a) | K::Tuple(a) => of(a),
            K::Param(..) => HAS_PARAM,
            K::Ref(_, t) | K::Ptr(t) | K::Slice(t) | K::Array(t) => of(&[*t]),
            K::Fn(a, r) => of(a) | of(&[*r]),
            K::Dyn(b) | K::Opaque(b) => bounds(b),
            K::Proj(t, _, _, a) => of(a) | of(&[*t]),
            K::Var(_) => HAS_VAR,
        };
        self.all.push(k.clone());
        self.flags.push(f);
        let t = self.all.len() as Ty - 1;
        self.seen.insert(k, t);
        t
    }

    pub fn get(&self, t: Ty) -> &K {
        &self.all[t as usize]
    }

    pub fn len(&self) -> usize {
        self.all.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn has_param(&self, t: Ty) -> bool {
        self.flags[t as usize] & HAS_PARAM != 0
    }

    pub fn has_var(&self, t: Ty) -> bool {
        self.flags[t as usize] & HAS_VAR != 0
    }

    pub fn has_unknown(&self, t: Ty) -> bool {
        self.flags[t as usize] & HAS_UNKNOWN != 0
    }

    /// `t` with each part replaced by what `f` makes of it.
    pub fn map(&mut self, t: Ty, f: &mut impl FnMut(&mut Pool, Ty) -> Ty) -> Ty {
        let k = self.all[t as usize].clone();
        let k = match k {
            K::Unknown | K::Never | K::Prim(_) | K::Param(..) | K::Closure(_) | K::Var(_) => return t,
            K::Adt(i, a) => K::Adt(i, a.iter().map(|x| f(self, *x)).collect()),
            K::Tuple(a) => K::Tuple(a.iter().map(|x| f(self, *x)).collect()),
            K::Ref(m, x) => K::Ref(m, f(self, x)),
            K::Ptr(x) => K::Ptr(f(self, x)),
            K::Slice(x) => K::Slice(f(self, x)),
            K::Array(x) => K::Array(f(self, x)),
            K::Fn(a, r) => {
                let a = a.iter().map(|x| f(self, *x)).collect();
                K::Fn(a, f(self, r))
            }
            K::Dyn(b) => K::Dyn(self.bounds(&b, f)),
            K::Opaque(b) => K::Opaque(self.bounds(&b, f)),
            K::Proj(x, i, n, a) => {
                let x = f(self, x);
                K::Proj(x, i, n, a.iter().map(|x| f(self, *x)).collect())
            }
        };
        self.add(k)
    }

    pub fn bounds(&mut self, b: &[B], f: &mut impl FnMut(&mut Pool, Ty) -> Ty) -> Box<[B]> {
        b.iter().map(|b| self.bound(b, f)).collect()
    }

    pub fn bound(&mut self, b: &B, f: &mut impl FnMut(&mut Pool, Ty) -> Ty) -> B {
        let args = b.args.iter().map(|x| f(self, *x)).collect();
        B { of: b.of, args, named: b.named.iter().map(|(n, x)| (*n, f(self, *x))).collect() }
    }

    pub fn subst(&mut self, t: Ty, s: &Sub) -> Ty {
        if !self.has_param(t) || s.0.is_empty() {
            return t;
        }
        if let K::Param(f, g, i) = self.all[t as usize] {
            let Some(e) = s.0.iter().find(|e| (e.0, e.1) == (f, g)) else { return t };
            return if i == ME { e.3.unwrap_or(t) } else { e.2.get(i as usize).copied().unwrap_or(UNKNOWN) };
        }
        self.map(t, &mut |p, x| p.subst(x, s))
    }

    pub fn subst_bound(&mut self, b: &B, s: &Sub) -> B {
        self.bound(b, &mut |p, x| p.subst(x, s))
    }
}
