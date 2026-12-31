//! A compiled Java class -> the model of class-based languages: its own type, and what
//! others can see of it. A class inside another is a file of its own, as it is on disk.

use super::*;
use crate::facts::name as nm;
use rustc_hash::FxHashSet;

/// What is known of a type that came from a class file.
#[derive(Debug, Clone, Copy, Default)]
pub struct Made {
    /// Its whole name, see [`key`].
    pub key: u64,
    /// It is inside another class.
    pub inside: bool,
    /// Every type of its package is known: what was not found is not there.
    pub whole: bool,
    /// The assembly it is in; 0 for one that everything sees.
    pub from: Name,
}

/// How much of a class is needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Depth {
    None,
    /// What it is based on, and what it takes and gives if a function can stand for it.
    Kin,
    /// What its members lead to as well: there may be a value of it.
    All,
}

/// Another class a class speaks of.
pub struct Mention {
    pub key: u64,
    /// Its name, where that is needed to find it.
    pub class: Str,
    /// How much of it is needed when only the kin of this one is, and when all is.
    pub kin: Depth,
    pub all: Depth,
}

pub struct Class {
    pub facts: Arc<FileFacts>,
    pub mentions: Vec<Mention>,
    /// Classes inside it that others can see.
    pub inner: Vec<(Name, u64, Str)>,
    /// Members nobody asked for, and so left out.
    pub left: Vec<Name>,
}

/// Who asks for a class, and what about.
pub struct Asker<'a> {
    /// Every name the project uses for anything.
    pub names: &'a FxHashSet<Name>,
    /// The project has code in the package of this class, and sees more of it.
    pub near: bool,
    /// Another version of the class may be meant.
    pub open: bool,
    pub whole: bool,
}

/// One number for a name of several parts, and for that with one more.
pub fn key(path: &[Name]) -> u64 {
    path.iter().fold(7, |h, n| step(h, *n))
}

pub fn step(h: u64, n: Name) -> u64 {
    (h.rotate_left(9) ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

const PRIVATE: u16 = 0x2;
const SEEN: u16 = 0x1 | 0x4;
const STATIC: u16 = 0x8;
const VARARGS: u16 = 0x80;
const INTERFACE: u16 = 0x200;
const ABSTRACT: u16 = 0x400;
/// Also set on members a compiler added for itself, together with this.
const SYNTHETIC: u16 = 0x1000;
const ENUM: u16 = 0x4000;

#[derive(Clone, Copy)]
struct Bytes<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.at..self.at.checked_add(n)?)?;
        self.at += n;
        Some(s)
    }

    fn u1(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }

    fn u2(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16::from_be_bytes([b[0], b[1]]))
    }

    fn u4(&mut self) -> Option<usize> {
        self.take(4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    }
}

/// The numbered constants of a class file: where each is.
struct Pool<'a> {
    b: &'a [u8],
    at: Vec<u32>,
}

impl<'a> Pool<'a> {
    fn read(r: &mut Bytes<'a>) -> Option<Pool<'a>> {
        let n = r.u2()? as usize;
        let mut at = vec![0; n];
        let mut i = 1;
        while i < n {
            at[i] = r.at as u32;
            let tag = r.u1()?;
            let len = match tag {
                1 => r.u2()? as usize,
                3 | 4 | 9..=12 | 17 | 18 => 4,
                5 | 6 => 8,
                7 | 8 | 16 | 19 | 20 => 2,
                15 => 3,
                _ => return None,
            };
            r.take(len)?;
            // These two take the next number as well.
            i += if matches!(tag, 5 | 6) { 2 } else { 1 };
        }
        Some(Pool { b: r.b, at })
    }

    fn open(&self, i: u16, tag: u8) -> Option<Bytes<'a>> {
        let at = *self.at.get(i as usize).filter(|a| **a > 0)? as usize;
        let mut r = Bytes { b: self.b, at };
        (r.u1()? == tag).then_some(r)
    }

    fn text(&self, i: u16) -> Option<&'a str> {
        let mut r = self.open(i, 1)?;
        let n = r.u2()? as usize;
        std::str::from_utf8(r.take(n)?).ok()
    }

    /// `java/util/Map$Entry`
    fn class(&self, i: u16) -> Option<&'a str> {
        self.text(self.open(i, 7)?.u2()?)
    }
}

/// A field or method, not looked into yet.
struct Part<'a> {
    flags: u16,
    name: u16,
    says: u16,
    /// Its `Signature`, where the plain description leaves something out.
    generic: Option<&'a str>,
}

fn parts<'a>(r: &mut Bytes<'a>, pool: &Pool<'a>) -> Option<Vec<Part<'a>>> {
    let n = r.u2()?;
    let mut out = Vec::with_capacity((n as usize).min(r.b.len() / 8));
    for _ in 0..n {
        let (flags, name, says) = (r.u2()?, r.u2()?, r.u2()?);
        let mut generic = None;
        attributes(r, pool, |what, mut at| {
            if what == "Signature" {
                generic = pool.text(at.u2()?);
            }
            Some(())
        })?;
        out.push(Part { flags, name, says, generic });
    }
    Some(out)
}

fn attributes<'a>(r: &mut Bytes<'a>, pool: &Pool<'a>, mut each: impl FnMut(&str, Bytes<'a>) -> Option<()>) -> Option<()> {
    for _ in 0..r.u2()? {
        let what = pool.text(r.u2()?);
        let n = r.u4()?;
        let body = Bytes { b: r.take(n)?, at: 0 };
        if let Some(w) = what {
            each(w, body)?;
        }
    }
    Some(())
}

/// Reads class `path`, or nothing if this is not it.
pub fn read(path: &str, b: &[u8], who: &Asker) -> Option<Class> {
    let mut r = Bytes { b, at: 0 };
    if r.u4()? != 0xcafe_babe {
        return None;
    }
    r.take(4)?;
    let pool = Pool::read(&mut r)?;
    let (mut flags, me, up) = (r.u2()?, pool.class(r.u2()?)?, r.u2()?);
    if me != path {
        return None;
    }
    let bases = (0..r.u2()?).map(|_| pool.class(r.u2()?)).collect::<Option<Vec<_>>>()?;
    let fields = parts(&mut r, &pool)?;
    let methods = parts(&mut r, &pool)?;
    let (mut generic, mut nested) = (None, FxHashMap::default());
    attributes(&mut r, &pool, |what, mut at| {
        match what {
            "Signature" => generic = pool.text(at.u2()?),
            "InnerClasses" => {
                for _ in 0..at.u2()? {
                    let (class, outer, name, flags) = (at.u2()?, at.u2()?, at.u2()?, at.u2()?);
                    // One without a name or an outer class is only seen where it is written.
                    if let (Some(c), Some(o), Some(n)) = (pool.class(class), pool.class(outer), pool.text(name)) {
                        nested.insert(c, (o, n, flags));
                    }
                }
            }
            _ => {}
        }
        Some(())
    })?;
    let mine = nested.get(me).copied();
    // Of a class inside another, its own head does not say whether it needs an object of that.
    flags = mine.map_or(flags, |m| m.2 & !SYNTHETIC | flags & (INTERFACE | ABSTRACT | ENUM));
    let near = who.near;
    let sort = match flags {
        f if f & INTERFACE != 0 => Sort::Interface,
        f if f & ENUM != 0 => Sort::Enum,
        f if f & ABSTRACT != 0 => Sort::Abstract,
        _ => Sort::Class,
    };
    let (package, last) = me.rsplit_once('/').unwrap_or(("", me));
    let simple = mine.map_or(last, |m| m.1);
    let kind = if sort == Sort::Interface { Kind::Interface } else { Kind::Class };
    let mut c = Reads {
        r: Reader::new(Lang::Java, ""),
        nested: &nested,
        mentions: vec![],
        at: FxHashMap::default(),
        kin: Depth::None,
        all: Depth::None,
        own: vec![],
        fun: vec![],
        cut: false,
    };
    c.r.n.spaces[0].path = package.replace('/', ".").into();
    c.r.f.defs.push(def(simple, kind, None));
    let word = nm(simple);
    let t = c.r.type_(word, Some(0), sort);
    c.r.n.spaces[0].types.push(t);
    c.r.n.scopes.push(Scope { space: 0, ty: Some(t), fun: None, head: false });
    c.r.scope = 1;
    c.r.n.made = Some(Made { key: key(&c.path(me)), inside: mine.is_some() || last.contains('$'), whole: who.whole, from: 0 });

    // What it is based on.
    (c.kin, c.all) = (Depth::Kin, Depth::All);
    match generic {
        Some(g) => {
            let mut s = Bytes { b: g.as_bytes(), at: 0 };
            c.own = c.params(&mut s, None)?;
            c.r.n.types[0].tparams = c.own.clone();
            while s.at < s.b.len() {
                let b = c.ty(&mut s, 0)?;
                c.r.n.types[0].bases.push(b);
            }
        }
        None => {
            for b in pool.class(up).into_iter().chain(bases.iter().copied()) {
                let b = c.class(b, vec![]);
                c.r.n.types[0].bases.push(b);
            }
        }
    }
    // An interface says it is based on `Object`, and everything is.
    let object = key(&["java", "lang", "Object"].map(nm));
    let n = &mut c.r.n;
    n.types[0].bases.retain(|b| !matches!(n.tys[*b as usize], T::Class(k, ..) if k == object));

    let seen = |p: &Part| p.flags & SYNTHETIC == 0 && (p.flags & SEEN != 0 || near && p.flags & PRIVATE == 0);
    let mut left = vec![];
    for p in fields.iter().filter(|p| seen(p)) {
        let Some(name) = pool.text(p.name).map(nm) else { continue };
        if !who.names.contains(&name) {
            left.push(name);
            continue;
        }
        (c.kin, c.all) = (Depth::None, Depth::All);
        let ty = c.ty(&mut Bytes { b: p.generic.or_else(|| pool.text(p.says))?.as_bytes(), at: 0 }, 0)?;
        let v = c.r.var(Var { name, def: None, ty: Some(ty), init: None, how: How::Plain });
        c.r.member(t, name, What::Var(v), p.flags & STATIC != 0);
    }
    // The one function of an interface that a lambda can stand for is needed without being named.
    // `Comparator` repeats `equals`, which every object has.
    let common = |p: &Part| matches!(pool.text(p.name), Some("equals" | "hashCode" | "toString"));
    let asked = |p: &Part| sort == Sort::Interface && p.flags & (ABSTRACT | STATIC) == ABSTRACT && !common(p);
    // It may have a body for what one it is based on asks for.
    let settles = |p: &Part| sort == Sort::Interface && !bases.is_empty() && p.flags & STATIC == 0 && !common(p);
    let mut open_ones: Vec<u16> = methods.iter().filter(|p| asked(p)).map(|p| p.name).collect();
    open_ones.sort_unstable();
    open_ones.dedup();
    let single = open_ones.len() == 1;
    for p in methods.iter().filter(|p| seen(p)) {
        let Some(said) = pool.text(p.name) else { continue };
        let is_new = said == "<init>";
        let name = if is_new { word } else { nm(said) };
        if said == "<clinit>" {
            continue;
        }
        let named = who.names.contains(&name);
        if !named && !asked(p) && !settles(p) {
            left.push(name);
            continue;
        }
        c.r.f.defs.push(def(if is_new { simple } else { said }, Kind::Method, Some(0)));
        let f = c.r.fun(name, Some(c.r.f.defs.len() as u32 - 1));
        let plain = pool.text(p.says)?;
        let mut s = Bytes { b: p.generic.unwrap_or(plain).as_bytes(), at: 0 };
        let one = single && asked(p);
        c.fun = vec![];
        if s.b.first() == Some(&b'<') {
            (c.kin, c.all) = (if one { Depth::All } else { Depth::None }, if named || one { Depth::All } else { Depth::None });
            c.fun = c.params(&mut s, Some(f))?;
        }
        if s.u1()? != b'(' {
            return None;
        }
        // What a lambda is given it can ask anything of; what a call is given need only fit.
        (c.kin, c.all) = match (one, named) {
            (true, _) => (Depth::All, Depth::All),
            (_, true) => (Depth::None, Depth::Kin),
            _ => (Depth::None, Depth::None),
        };
        let mut types = vec![];
        while *s.b.get(s.at)? != b')' {
            types.push(c.ty(&mut s, 0)?);
        }
        s.at += 1;
        // Said in full only in the plain description: the object around it comes first.
        if is_new && p.generic.is_none() && mine.is_some_and(|m| m.2 & (STATIC | INTERFACE | ENUM) == 0) && !types.is_empty() {
            types.remove(0);
        }
        (c.kin, c.all) = (if one { Depth::Kin } else { Depth::None }, if named { Depth::All } else { Depth::None });
        let ret = c.ty(&mut s, 0)?;
        let params: Vec<Ix> = types
            .into_iter()
            .enumerate()
            .map(|(i, ty)| c.r.var(Var { name: 0, def: None, ty: Some(ty), init: None, how: How::Param(f, i as u32) }))
            .collect();
        let fun = &mut c.r.n.funs[f as usize];
        fun.tparams = std::mem::take(&mut c.fun);
        fun.rest = p.flags & VARARGS != 0 && !params.is_empty();
        fun.required = params.len() as u32 - fun.rest as u32;
        fun.params = params;
        fun.ret = Some(ret);
        fun.has_body = p.flags & ABSTRACT == 0;
        fun.is_new = is_new;
        c.r.member(t, name, What::Fun(f), p.flags & STATIC != 0);
    }
    c.r.n.types[0].open = who.open || c.cut;
    let mentions = std::mem::take(&mut c.mentions);
    let facts = Arc::new(c.r.done().fit());
    let inner = nested
        .iter()
        .filter(|(_, (o, _, f))| *o == me && f & SYNTHETIC == 0 && (f & SEEN != 0 || near && f & PRIVATE == 0))
        .map(|(c, (_, n, _))| (nm(n), nm(c), Str::from(*c)))
        .collect();
    left.sort_unstable();
    left.dedup();
    Some(Class { facts, mentions, inner, left })
}

pub fn def(name: &str, kind: Kind, owner: Option<DefIx>) -> Def {
    Def {
        name: name.into(),
        kind,
        line: 0,
        end_line: 0,
        name_pos: 0,
        start: 0,
        end: 0,
        body: None,
        owner,
        parent: None,
        sym: None,
        exported: true,
        shape: None,
        funcs: vec![],
        more_lines: vec![],
        ty: None,
        init: None,
        extends: None,
        extends_args: vec![],
        bases: vec![],
        tparams: vec![],
    }
}

/// How deep types may be nested in one another.
const DEEP: usize = 200;

type Generics = Vec<(Name, Option<Ix>)>;

struct Reads<'a> {
    r: Reader<'static>,
    /// Class -> the one around it, its name there, and its flags.
    nested: &'a FxHashMap<&'a str, (&'a str, &'a str, u16)>,
    mentions: Vec<Mention>,
    /// By class, its place in `mentions`.
    at: FxHashMap<u64, u32>,
    /// What the types read now are needed for.
    kin: Depth,
    all: Depth,
    /// Type parameters of the class, and of the method at hand.
    own: Generics,
    fun: Generics,
    /// Something in it could not be made out.
    cut: bool,
}

impl Reads<'_> {
    /// `java/util/Map$Entry` -> `java`, `util`, `Map`, `Entry`.
    fn path(&self, class: &str) -> Vec<Name> {
        let mut tail = vec![];
        let mut at = class;
        while let Some((outer, name, _)) = self.nested.get(at).filter(|_| tail.len() < 32) {
            tail.push(nm(name));
            at = outer;
        }
        at.split('/').map(nm).chain(tail.into_iter().rev()).collect()
    }

    fn class(&mut self, class: &str, args: Vec<Ix>) -> Ix {
        if self.all > Depth::None {
            let i = *self.at.entry(nm(class)).or_insert_with(|| {
                self.mentions.push(Mention { key: nm(class), class: class.into(), kin: Depth::None, all: Depth::None });
                self.mentions.len() as u32 - 1
            });
            let m = &mut self.mentions[i as usize];
            (m.kin, m.all) = (m.kin.max(self.kin), m.all.max(self.all));
        }
        let path = self.path(class);
        self.r.ty(T::Class(key(&path), path.last().copied().unwrap_or(0), args.into()))
    }

    /// `<T:Ljava/lang/Object;U::Ljava/lang/Runnable;>`, of the class or of a function.
    fn params(&mut self, s: &mut Bytes, of: Option<Ix>) -> Option<Generics> {
        if s.b.get(s.at) != Some(&b'<') {
            return Some(vec![]);
        }
        // A bound may name any of them, so their names come first.
        let mut out: Generics = vec![];
        let mut ahead = Bytes { at: s.at + 1, ..*s };
        while *ahead.b.get(ahead.at)? != b'>' {
            out.push((nm(until(&mut ahead, b":")?), None));
            while ahead.b.get(ahead.at) == Some(&b':') {
                ahead.at += 1;
                if ahead.b.get(ahead.at) != Some(&b':') {
                    skip(&mut ahead)?;
                }
            }
        }
        if of.is_some() {
            self.fun = out.clone()
        } else {
            self.own = out.clone()
        }
        s.at += 1;
        for p in &mut out {
            until(s, b":")?;
            let mut bounds = vec![];
            while s.b.get(s.at) == Some(&b':') {
                s.at += 1;
                if s.b.get(s.at) != Some(&b':') {
                    bounds.push(self.ty(s, 0)?);
                }
            }
            p.1 = if bounds.len() > 1 { Some(self.r.ty(T::Both(bounds.into()))) } else { bounds.first().copied() };
        }
        s.at += 1;
        Some(out)
    }

    /// One type, as class files write them: `[Ljava/util/List<TT;>;`
    fn ty(&mut self, s: &mut Bytes, deep: usize) -> Option<Ix> {
        if deep > DEEP {
            return None;
        }
        let num = |c: u8| "BSIJFD".bytes().position(|x| x == c).map(|i| P::Num(i as u8));
        let t = match s.u1()? {
            b'Z' => T::Prim(P::Bool),
            b'C' => T::Prim(P::Char),
            b'V' => T::Prim(P::Void),
            b'[' => T::Array(self.ty(s, deep + 1)?),
            b'T' => {
                let n = nm(until(s, b";")?);
                s.at += 1;
                let place = |ps: &Generics| ps.iter().position(|p| p.0 == n).map(|i| i as u32);
                match (place(&self.fun), place(&self.own)) {
                    (Some(i), _) => T::Param(true, self.r.n.funs.len() as u32 - 1, i),
                    (_, Some(i)) => T::Param(false, 0, i),
                    // Of the class around it: not known, which is not the same as `?`.
                    _ => {
                        self.r.n.tys.push(T::Unknown);
                        return Some(self.r.n.tys.len() as u32 - 1);
                    }
                }
            }
            b'L' => {
                let mut class = std::borrow::Cow::Borrowed(until(s, b";<.")?);
                let mut args = vec![];
                loop {
                    match s.u1()? {
                        b';' => return Some(self.class(&class, args)),
                        b'.' => {
                            let inner = until(s, b";<.")?;
                            class = format!("{class}${inner}").into();
                            args.clear();
                        }
                        _ => args = self.args(s, deep)?,
                    }
                }
            }
            c => T::Prim(num(c)?),
        };
        Some(self.r.ty(t))
    }

    /// The rest of `<..>`.
    fn args(&mut self, s: &mut Bytes, deep: usize) -> Option<Vec<Ix>> {
        // Whatever holds them, there may be a value of these.
        let was = (self.kin, self.all);
        let full = |d: Depth| if d > Depth::None { Depth::All } else { d };
        (self.kin, self.all) = (full(was.0), full(was.1));
        let mut out = vec![];
        loop {
            match *s.b.get(s.at)? {
                b'>' => break,
                b'*' => {
                    s.at += 1;
                    out.push(0);
                }
                c => {
                    s.at += matches!(c, b'+' | b'-') as usize;
                    out.push(self.ty(s, deep + 1)?);
                }
            }
        }
        s.at += 1;
        (self.kin, self.all) = was;
        Some(out)
    }
}

/// What comes before one of these.
fn until<'a>(s: &mut Bytes<'a>, ends: &[u8]) -> Option<&'a str> {
    let rest = s.b.get(s.at..)?;
    let n = rest.iter().position(|c| ends.contains(c))?;
    s.at += n;
    std::str::from_utf8(&rest[..n]).ok()
}

/// Goes past one type.
fn skip(s: &mut Bytes) -> Option<()> {
    while s.b.get(s.at) == Some(&b'[') {
        s.at += 1;
    }
    match s.u1()? {
        b'T' => until(s, b";")?,
        b'L' => {
            let mut open = 0usize;
            loop {
                match *s.b.get(s.at)? {
                    b'<' => open += 1,
                    b'>' => open = open.checked_sub(1)?,
                    b';' if open == 0 => break "",
                    _ => {}
                }
                s.at += 1;
            }
        }
        _ => return Some(()),
    };
    s.at += 1;
    Some(())
}
