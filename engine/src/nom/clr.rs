//! .NET assemblies: what others can see of the types in a `.dll`, going by its metadata
//! (ECMA-335, part II) alone. The code in it is not looked at. Only the tables are found
//! at first; a type is read when asked for. Nothing here is trusted: every place is
//! checked against the length of the file, and what does not add up is not there.

use super::class::{Asker, Class, Depth, Made, Mention, def, key, step};
use super::*;
use crate::facts::name as nm;
use memmap2::Mmap;

const MODULE_REF: u8 = 0x1a;
const TYPE_REF: u8 = 0x01;
const TYPE_DEF: u8 = 0x02;
const FIELD: u8 = 0x04;
const METHOD: u8 = 0x06;
const PARAM: u8 = 0x08;
const INTERFACE: u8 = 0x09;
const MEMBER_REF: u8 = 0x0a;
const ATTRIBUTE: u8 = 0x0c;
const EVENT_MAP: u8 = 0x12;
const EVENT: u8 = 0x14;
const PROPERTY_MAP: u8 = 0x15;
const PROPERTY: u8 = 0x17;
const SEMANTICS: u8 = 0x18;
const METHOD_IMPL: u8 = 0x19;
const TYPE_SPEC: u8 = 0x1b;
const NESTED: u8 = 0x29;
const GENERIC: u8 = 0x2a;
const BOUND: u8 = 0x2c;

/// What a column holds: a number of so many bytes, a place in a heap, a row of a table, or
/// one of several tables, with how many bits say which.
#[derive(Clone, Copy)]
enum Col {
    N(u8),
    S,
    G,
    B,
    R(u8),
    C(u8, &'static [u8]),
}

const NOT: u8 = 0xff;
const TYPE: Col = Col::C(2, &[TYPE_DEF, TYPE_REF, TYPE_SPEC]);
const HAS_ATTRIBUTE: Col = Col::C(
    5,
    &[0x06, 0x04, 0x01, 0x02, 0x08, 0x09, 0x0a, 0x00, 0x0e, 0x17, 0x14, 0x11, 0x1a, 0x1b, 0x20, 0x23, 0x26, 0x27, 0x28, 0x2a, 0x2c, 0x2b],
);
const SCOPE: Col = Col::C(2, &[0x00, MODULE_REF, 0x23, TYPE_REF]);
const METHOD_OR_REF: Col = Col::C(1, &[METHOD, MEMBER_REF]);
const PLACE: Col = Col::C(2, &[0x26, 0x23, 0x27]);
const MAKER: Col = Col::C(3, &[NOT, NOT, METHOD, MEMBER_REF, NOT]);

/// The columns of each table.
fn columns(t: u8) -> Option<&'static [Col]> {
    use Col::*;
    Some(match t {
        0x00 => &[N(2), S, G, G, G],
        TYPE_REF => &[SCOPE, S, S],
        TYPE_DEF => &[N(4), S, S, TYPE, R(FIELD), R(METHOD)],
        0x03 => &[R(FIELD)],
        FIELD => &[N(2), S, B],
        0x05 => &[R(METHOD)],
        METHOD => &[N(4), N(2), N(2), S, B, R(PARAM)],
        0x07 => &[R(PARAM)],
        PARAM => &[N(2), N(2), S],
        INTERFACE => &[R(TYPE_DEF), TYPE],
        MEMBER_REF => &[C(3, &[TYPE_DEF, TYPE_REF, MODULE_REF, METHOD, TYPE_SPEC]), S, B],
        0x0b => &[N(2), C(2, &[FIELD, PARAM, PROPERTY]), B],
        ATTRIBUTE => &[HAS_ATTRIBUTE, MAKER, B],
        0x0d => &[C(1, &[FIELD, PARAM]), B],
        0x0e => &[N(2), C(2, &[TYPE_DEF, METHOD, 0x20]), B],
        0x0f => &[N(2), N(4), R(TYPE_DEF)],
        0x10 => &[N(4), R(FIELD)],
        0x11 => &[B],
        EVENT_MAP => &[R(TYPE_DEF), R(EVENT)],
        0x13 => &[R(EVENT)],
        EVENT => &[N(2), S, TYPE],
        PROPERTY_MAP => &[R(TYPE_DEF), R(PROPERTY)],
        0x16 => &[R(PROPERTY)],
        PROPERTY => &[N(2), S, B],
        SEMANTICS => &[N(2), R(METHOD), C(1, &[EVENT, PROPERTY])],
        METHOD_IMPL => &[R(TYPE_DEF), METHOD_OR_REF, METHOD_OR_REF],
        MODULE_REF => &[S],
        TYPE_SPEC => &[B],
        0x1c => &[N(2), C(1, &[FIELD, METHOD]), S, R(MODULE_REF)],
        0x1d => &[N(4), R(FIELD)],
        0x1e => &[N(4), N(4)],
        0x1f => &[N(4)],
        0x20 => &[N(4), N(2), N(2), N(2), N(2), N(4), B, S, S],
        0x21 => &[N(4)],
        0x22 => &[N(4), N(4), N(4)],
        0x23 => &[N(2), N(2), N(2), N(2), N(4), B, S, S, B],
        0x24 => &[N(4), R(0x23)],
        0x25 => &[N(4), N(4), N(4), R(0x23)],
        0x26 => &[N(4), S, B],
        0x27 => &[N(4), N(4), S, S, PLACE],
        0x28 => &[N(4), N(4), S, PLACE],
        NESTED => &[R(TYPE_DEF), R(TYPE_DEF)],
        GENERIC => &[N(2), N(2), C(1, &[TYPE_DEF, METHOD]), S],
        0x2b => &[METHOD_OR_REF, B],
        BOUND => &[R(GENERIC), TYPE],
        _ => return None,
    })
}

#[derive(Default, Clone, Copy)]
struct Table {
    at: usize,
    rows: u32,
    width: usize,
    /// Of each column, where it starts and whether it takes four bytes.
    cols: [(u8, bool); 9],
}

/// Attributes that say something of a type or member.
#[derive(Default)]
struct Marks {
    extension: Vec<u32>,
    any_number: Vec<u32>,
    names: Vec<u32>,
    dynamic: Vec<u32>,
}

pub struct Dll {
    data: Mmap,
    tables: Vec<Table>,
    strings: (usize, usize),
    blobs: (usize, usize),
    /// The type each is inside of.
    outer: FxHashMap<u32, u32>,
    inner: FxHashMap<u32, Vec<u32>>,
    marks: Marks,
    /// What others can see: the whole name of a type, as a [`key`], and its row.
    pub types: Vec<(u64, u32)>,
    /// Functions called as members of another type: name, the type it is in, and its space.
    pub adds: Vec<(Name, u64, u64)>,
    /// The spaces its types are in.
    pub spaces: Vec<Str>,
}

fn u2(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?) as usize)
}

fn u4(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
}

/// Where the metadata is, and how long.
fn metadata(b: &[u8]) -> Option<(usize, usize)> {
    let pe = u4(b, 0x3c)?;
    if !b.starts_with(b"MZ") || b.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let (sections, opt) = (u2(b, pe + 6)?, pe + 24);
    let dirs = match u2(b, opt)? {
        0x10b => opt + 96,
        0x20b => opt + 112,
        _ => return None,
    };
    let first = opt + u2(b, pe + 20)?;
    let place = |rva: usize| {
        (0..sections).find_map(|i| {
            let s = first + i * 40;
            let (size, va, raw, at) = (u4(b, s + 8)?, u4(b, s + 12)?, u4(b, s + 16)?, u4(b, s + 20)?);
            let into = rva.checked_sub(va).filter(|i| *i < size.max(raw))?;
            at.checked_add(into)
        })
    };
    let head = place(u4(b, dirs + 14 * 8).filter(|a| *a > 0)?)?;
    let (at, len) = (place(u4(b, head.checked_add(8)?)?)?, u4(b, head.checked_add(12)?)?);
    (at.checked_add(len)? <= b.len() && u4(b, at)? == 0x424a_5342).then_some((at, len))
}

impl Dll {
    pub fn open(p: &Path) -> Option<Dll> {
        let f = std::fs::File::open(p).ok()?;
        // SAFETY: the file is only read, and every access is checked against its length.
        // Packages are not changed once they are there.
        Dll::read(unsafe { Mmap::map(&f) }.ok()?)
    }

    fn read(data: Mmap) -> Option<Dll> {
        let b = &data[..];
        let (at, len) = metadata(b)?;
        let mut s = at.checked_add(16)?.checked_add(u4(b, at + 12)?)?;
        let (mut strings, mut blobs, mut head) = ((0, 0), (0, 0), None);
        let count = u2(b, s + 2)?;
        s += 4;
        for _ in 0..count.min(16) {
            let (from, size) = (at.checked_add(u4(b, s)?)?, u4(b, s + 4)?);
            let end = from.checked_add(size).filter(|e| *e <= at + len)?;
            let name = b.get(s + 8..)?.iter().take(32).position(|c| *c == 0)?;
            match b.get(s + 8..s + 8 + name)? {
                b"#Strings" => strings = (from, end),
                b"#Blob" => blobs = (from, end),
                b"#~" | b"#-" => head = Some(from),
                _ => {}
            }
            s += 8 + (name / 4 + 1) * 4;
        }
        let head = head?;
        let heaps = *b.get(head.checked_add(6)?)?;
        let valid = u4(b, head + 8)? as u64 | (u4(b, head + 12)? as u64) << 32;
        let mut tables = vec![Table::default(); 64];
        let mut at_rows = head + 24;
        for (i, t) in tables.iter_mut().enumerate().filter(|(i, _)| valid >> i & 1 == 1) {
            columns(i as u8)?;
            t.rows = u4(b, at_rows)? as u32;
            if t.rows > 0xff_ffff {
                return None;
            }
            at_rows += 4;
        }
        let rows: Vec<u32> = tables.iter().map(|t| t.rows).collect();
        let wide = |c: Col| match c {
            Col::N(n) => n == 4,
            Col::S => heaps & 1 != 0,
            Col::G => heaps & 2 != 0,
            Col::B => heaps & 4 != 0,
            Col::R(t) => rows[t as usize] > 0xffff,
            Col::C(bits, all) => all.iter().any(|t| *t != NOT && rows[*t as usize] >= 1 << (16 - bits)),
        };
        let mut next = at_rows;
        for (i, t) in tables.iter_mut().enumerate().filter(|(_, t)| t.rows > 0) {
            t.at = next;
            for (k, c) in columns(i as u8)?.iter().enumerate() {
                t.cols[k] = (t.width as u8, wide(*c));
                t.width += if wide(*c) { 4 } else { 2 };
            }
            next = next.checked_add(t.width.checked_mul(t.rows as usize)?)?;
        }
        if next > b.len() {
            return None;
        }
        let mut d = Dll {
            data,
            tables,
            strings,
            blobs,
            outer: FxHashMap::default(),
            inner: FxHashMap::default(),
            marks: Marks::default(),
            types: vec![],
            adds: vec![],
            spaces: vec![],
        };
        d.survey();
        Some(d)
    }

    fn rows(&self, t: u8) -> u32 {
        self.tables[t as usize].rows
    }

    /// Column `c` of row `r`, counted from 1; 0 if there is none.
    fn get(&self, t: u8, r: u32, c: usize) -> u32 {
        let t = &self.tables[t as usize];
        if r == 0 || r > t.rows {
            return 0;
        }
        let (off, wide) = t.cols[c];
        let at = t.at + (r as usize - 1) * t.width + off as usize;
        if wide { u4(&self.data, at) } else { u2(&self.data, at) }.unwrap_or(0) as u32
    }

    fn string(&self, at: u32) -> &str {
        let all = self.data.get(self.strings.0..self.strings.1).unwrap_or(b"");
        let s = all.get(at as usize..).unwrap_or(b"");
        std::str::from_utf8(&s[..s.iter().position(|c| *c == 0).unwrap_or(0)]).unwrap_or("")
    }

    fn blob(&self, at: u32) -> Bytes<'_> {
        let all = self.data.get(self.blobs.0..self.blobs.1).unwrap_or(b"");
        let mut r = Bytes { b: all, at: at as usize };
        let n = r.number().unwrap_or(0) as usize;
        Bytes { b: r.take(n).unwrap_or(b""), at: 0 }
    }

    /// The rows of `t` whose column `c`, by which it is sorted, is `v`.
    fn sorted(&self, t: u8, c: usize, v: u32) -> std::ops::Range<u32> {
        let bound = |past: bool| {
            let (mut lo, mut hi) = (1, self.rows(t) + 1);
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                let x = self.get(t, mid, c);
                if x < v || past && x == v { lo = mid + 1 } else { hi = mid }
            }
            lo
        };
        bound(false)..bound(true)
    }

    /// The type that function `m` is of: the last one whose functions start no later.
    fn owner(&self, m: u32) -> u32 {
        let (mut lo, mut hi) = (0, self.rows(TYPE_DEF));
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if self.get(TYPE_DEF, mid, 5) <= m { lo = mid } else { hi = mid - 1 }
        }
        lo
    }

    /// The rows of `of` that row `r` of `t` has: from what its column `c` says up to what the next one's does.
    fn range(&self, t: u8, r: u32, c: usize, of: u8) -> std::ops::Range<u32> {
        let end = self.rows(of) + 1;
        let from = self.get(t, r, c).max(1);
        let to = if r < self.rows(t) { self.get(t, r + 1, c) } else { end };
        from.min(end)..to.clamp(from.min(end), end)
    }

    /// Is row `r`, being number `tag` of those that can be marked, marked with one of these?
    fn mark(&self, tag: u32, r: u32, by: &[u32]) -> Option<u32> {
        if by.is_empty() {
            return None;
        }
        self.sorted(ATTRIBUTE, 0, r << 5 | tag).find(|a| by.contains(&self.get(ATTRIBUTE, *a, 1)))
    }

    fn survey(&mut self) {
        for i in 1..=self.rows(NESTED) {
            let (n, o) = (self.get(NESTED, i, 0), self.get(NESTED, i, 1));
            // A type is written after the one around it.
            if o < n {
                self.outer.insert(n, o);
                self.inner.entry(o).or_default().push(n);
            }
        }
        let mut marks = Marks::default();
        let slot = |m: &mut Marks, n: &str, at: u32| match n {
            "ExtensionAttribute" => m.extension.push(at),
            "ParamArrayAttribute" | "ParamCollectionAttribute" => m.any_number.push(at),
            "TupleElementNamesAttribute" => m.names.push(at),
            "DynamicAttribute" => m.dynamic.push(at),
            _ => {}
        };
        const WORDS: [&str; 5] =
            ["ExtensionAttribute", "ParamArrayAttribute", "ParamCollectionAttribute", "TupleElementNamesAttribute", "DynamicAttribute"];
        let refs: FxHashMap<u32, &str> =
            (1..=self.rows(TYPE_REF)).map(|r| (r, self.string(self.get(TYPE_REF, r, 1)))).filter(|r| WORDS.contains(&r.1)).collect();
        if !refs.is_empty() {
            for r in 1..=self.rows(MEMBER_REF) {
                let of = self.get(MEMBER_REF, r, 0);
                if of & 7 == 1
                    && let Some(n) = refs.get(&(of >> 3))
                {
                    slot(&mut marks, n, r << 3 | 3);
                }
            }
        }
        let mut spaces: FxHashMap<u32, (u64, bool)> = FxHashMap::default();
        let mut types: Vec<(u64, u32)> = vec![];
        let mut keys: FxHashMap<u32, (u64, u64)> = FxHashMap::default();
        for r in 1..=self.rows(TYPE_DEF) {
            let flags = self.get(TYPE_DEF, r, 0) & 7;
            let word = self.string(self.get(TYPE_DEF, r, 1));
            if WORDS.contains(&word) {
                self.range(TYPE_DEF, r, 5, METHOD).for_each(|m| slot(&mut marks, word, m << 3 | 2));
            }
            // Public, or inside another and public or for its kind.
            let around = match flags {
                1 => {
                    let s = self.get(TYPE_DEF, r, 2);
                    let at = spaces.entry(s).or_insert_with(|| (key(&parts(self.string(s))), false));
                    at.1 = true;
                    Some((at.0, at.0))
                }
                2 | 4 | 7 => self.outer.get(&r).and_then(|o| keys.get(o)).copied(),
                _ => None,
            };
            if let Some((up, space)) = around {
                let k = step(up, nm(word));
                types.push((k, r));
                if flags == 1 || self.inner.contains_key(&r) {
                    keys.insert(r, (k, space));
                }
            }
        }
        let mut adds = vec![];
        if !marks.extension.is_empty() {
            for a in 1..=self.rows(ATTRIBUTE) {
                let on = self.get(ATTRIBUTE, a, 0);
                if on & 31 != 0 || !marks.extension.contains(&self.get(ATTRIBUTE, a, 1)) {
                    continue;
                }
                let m = on >> 5;
                if let Some((t, s)) = keys.get(&self.owner(m)) {
                    adds.push((nm(self.string(self.get(METHOD, m, 3))), *t, *s));
                }
            }
        }
        let all = spaces.iter().filter(|s| s.1.1).map(|(s, _)| Str::from(self.string(*s))).collect();
        (self.marks, self.types, self.adds, self.spaces) = (marks, types, adds, all);
    }

    /// The names that lead to a type: of a definition or, with `of_ref`, of a reference to one.
    fn path(&self, of_ref: bool, mut r: u32) -> Vec<Name> {
        let mut tail = vec![];
        let t = if of_ref { TYPE_REF } else { TYPE_DEF };
        for _ in 0..32 {
            tail.push(nm(self.string(self.get(t, r, 1))));
            let up = match of_ref {
                true => Some(self.get(t, r, 0)).filter(|s| s & 3 == 3).map(|s| s >> 2),
                false => self.outer.get(&r).copied(),
            };
            let Some(up) = up else { break };
            r = up;
        }
        parts(self.string(self.get(t, r, 2))).into_iter().chain(tail.into_iter().rev()).collect()
    }

    /// Does it write code while others are built?
    pub fn is_generator(&self) -> bool {
        (1..=self.rows(TYPE_REF))
            .any(|r| matches!(self.string(self.get(TYPE_REF, r, 1)), "GeneratorAttribute" | "IIncrementalGenerator" | "ISourceGenerator"))
    }

    /// The type in row `r`, with what `who` may ask of it. `from` is what the file it is in goes by.
    pub fn class(&self, r: u32, from: Name, who: &Asker) -> Option<Class> {
        let flags = self.get(TYPE_DEF, r, 0);
        let word = self.string(self.get(TYPE_DEF, r, 1));
        let path = self.path(false, r);
        let up = self.get(TYPE_DEF, r, 3);
        let base = self.token(up);
        let is = |n: [&str; 2]| base == key(&n.map(nm));
        let delegate = is(["System", "MulticastDelegate"]);
        let sort = match flags {
            f if f & 0x20 != 0 || delegate => Sort::Interface,
            _ if is(["System", "Enum"]) => Sort::Enum,
            f if f & 0x80 != 0 => Sort::Abstract,
            _ => Sort::Class,
        };
        let value = sort == Sort::Enum || is(["System", "ValueType"]) && path[..] != ["System", "Enum"].map(nm);
        let mut c = Reads {
            d: self,
            r: Reader::new(Lang::CSharp, ""),
            mentions: vec![],
            at: FxHashMap::default(),
            kin: Depth::Kin,
            all: Depth::All,
            dynamic: false,
            names: None,
        };
        let mut top = r;
        while let Some(o) = self.outer.get(&top) {
            top = *o;
        }
        c.r.n.spaces[0].path = self.string(self.get(TYPE_DEF, top, 2)).into();
        let said = word.split('`').next().unwrap_or(word);
        let kind = match sort {
            Sort::Interface if !delegate => Kind::Interface,
            Sort::Interface => Kind::Type,
            Sort::Enum => Kind::Enum,
            _ => Kind::Class,
        };
        c.r.f.defs.push(def(said, kind, None));
        let t = c.r.type_(nm(word), Some(0), sort);
        c.r.n.spaces[0].types.push(t);
        c.r.n.scopes.push(Scope { space: 0, ty: Some(t), fun: None, head: false });
        c.r.scope = 1;
        c.r.n.made = Some(Made { key: key(&path), inside: self.outer.contains_key(&r), whole: false, from });
        let ty = &mut c.r.n.types[0];
        (ty.value, ty.delegate, ty.open) = (value, delegate, who.open || delegate);
        c.r.n.types[0].tparams = c.params(r << 1)?;
        let root = key(&["System", "Object"].map(nm));
        let mut bases = vec![up];
        bases.extend(self.sorted(INTERFACE, 0, r).map(|i| self.get(INTERFACE, i, 1)));
        for (i, b) in bases.into_iter().enumerate() {
            // Only it knows of one that others cannot see.
            let hidden = b & 3 == 0 && !matches!(self.get(TYPE_DEF, b >> 2, 0) & 7, 1 | 2 | 4 | 7);
            if b >> 2 == 0 || delegate || i > 0 && hidden || self.token(b) == root {
                continue;
            }
            let b = c.type_at(b, 0)?;
            c.r.n.types[0].bases.push(b);
        }

        let mut left = vec![];
        for f in self.range(TYPE_DEF, r, 4, FIELD) {
            let flags = self.get(FIELD, f, 0);
            // For all, or for its kind; and not one the runtime alone knows of.
            if !matches!(flags & 7, 4..=6) || flags & 0x200 != 0 {
                continue;
            }
            let said = self.string(self.get(FIELD, f, 1));
            let name = nm(said);
            if !who.names.contains(&name) {
                left.push(name);
                continue;
            }
            (c.kin, c.all) = (Depth::None, Depth::All);
            c.marked(1, f);
            let mut s = self.blob(self.get(FIELD, f, 2));
            s.u1()?;
            let ty = c.ty(&mut s, 0)?;
            c.variable(said, ty, flags & 0x10 != 0, false, false);
        }
        self.properties(&mut c, r, who, sort, &mut left)?;
        for m in self.range(TYPE_DEF, r, 5, METHOD) {
            self.method(&mut c, m, word, who, sort, delegate, &mut left)?;
        }
        if value && sort != Sort::Enum && !c.r.n.funs.iter().any(|f| f.is_new && f.params.is_empty()) {
            let f = c.r.fun(nm(word), None);
            (c.r.n.funs[f as usize].is_new, c.r.n.funs[f as usize].has_body) = (true, true);
            c.r.member(0, nm(word), What::Fun(f), false);
        }
        // `string IFoo.Name => ..` in an interface based on `IFoo`: who is one need not have it.
        for i in self.sorted(METHOD_IMPL, 0, r).filter(|_| sort == Sort::Interface) {
            let to = self.get(METHOD_IMPL, i, 2);
            let of = match (to & 1, self.get(MEMBER_REF, to >> 1, 0)) {
                (0, _) => self.owner(to >> 1) << 2,
                (_, p) => match p & 7 {
                    0 => p >> 3 << 2,
                    1 => p >> 3 << 2 | 1,
                    4 => p >> 3 << 2 | 2,
                    _ => continue,
                },
            };
            let said = if to & 1 == 0 { self.get(METHOD, to >> 1, 3) } else { self.get(MEMBER_REF, to >> 1, 1) };
            let said = self.string(said);
            let word = ["get_", "set_", "add_", "remove_"].iter().find_map(|p| said.strip_prefix(p)).unwrap_or(said);
            (c.kin, c.all, c.dynamic, c.names) = (Depth::None, Depth::None, false, None);
            let of = c.type_at(of, 0)?;
            c.variable(word, of, false, false, false);
            let m = c.r.n.types[0].members.last_mut().expect("just added");
            (m.of, m.private) = (Some(of), true);
        }
        let mentions = std::mem::take(&mut c.mentions);
        let facts = Arc::new(c.r.done().fit());
        let inner = self.inner.get(&r).into_iter().flatten().filter(|i| matches!(self.get(TYPE_DEF, **i, 0) & 7, 2 | 4 | 7));
        let me = key(&path);
        let inner = inner
            .map(|i| {
                let n = nm(self.string(self.get(TYPE_DEF, *i, 1)));
                (n, step(me, n), Str::default())
            })
            .collect();
        left.sort_unstable();
        left.dedup();
        Some(Class { facts, mentions, inner, left })
    }

    fn properties(&self, c: &mut Reads, r: u32, who: &Asker, sort: Sort, left: &mut Vec<Name>) -> Option<()> {
        // Of each, who can use it: the most that one of its functions says.
        let by = |tag: u32, p: u32| {
            let all = self.sorted(SEMANTICS, 2, p << 1 | tag).map(|s| self.get(METHOD, self.get(SEMANTICS, s, 1), 2));
            all.max_by_key(|f| (matches!(f & 7, 4..=6), f & 7 == 6))
        };
        let open = matches!(sort, Sort::Interface | Sort::Abstract);
        for (map, table, tag) in [(PROPERTY_MAP, PROPERTY, 1), (EVENT_MAP, EVENT, 0)] {
            let Some(at) = (1..=self.rows(map)).find(|i| self.get(map, *i, 0) == r) else { continue };
            for p in self.range(map, at, 1, table) {
                let Some(flags) = by(tag, p).filter(|f| matches!(f & 7, 4..=6)) else { continue };
                let said = self.string(self.get(table, p, 1));
                let (is_static, needed, instead) = (flags & 0x10 != 0, flags & 0x400 != 0, flags & 0x140 == 0x40);
                (c.kin, c.all) = (Depth::None, Depth::All);
                if tag == 0 {
                    let named = who.names.contains(&nm(said));
                    if !named && !(needed && open) {
                        left.push(nm(said));
                        continue;
                    }
                    (c.dynamic, c.names) = (false, None);
                    let ty = c.type_at(self.get(table, p, 2), 0)?;
                    c.variable(said, ty, is_static, needed, instead);
                    continue;
                }
                let mut s = self.blob(self.get(table, p, 2));
                s.u1()?;
                let count = s.number()?;
                let word = if count > 0 { "this[]" } else { said };
                let named = who.names.contains(&nm(word));
                if !named && !(needed && open || instead && sort == Sort::Abstract) {
                    left.push(nm(word));
                    continue;
                }
                if !named {
                    c.all = Depth::None;
                }
                c.marked(9, p);
                let ty = c.ty(&mut s, 0)?;
                if count == 0 {
                    c.variable(said, ty, is_static, needed, instead);
                    continue;
                }
                c.r.f.defs.push(def("this", Kind::Property, Some(0)));
                let f = c.r.fun(nm(word), Some(c.r.f.defs.len() as u32 - 1));
                c.kin = Depth::None;
                c.all = Depth::Kin;
                (c.dynamic, c.names) = (false, None);
                for i in 0..count {
                    let ty = c.ty(&mut s, 0)?;
                    let v = c.r.var(Var { name: 0, def: None, ty: Some(ty), init: None, how: How::Param(f, i) });
                    c.r.n.funs[f as usize].params.push(v);
                }
                let fun = &mut c.r.n.funs[f as usize];
                (fun.required, fun.ret, fun.has_body, fun.instead) = (count, Some(ty), !needed, instead as u32);
                c.r.member(0, nm(word), What::Fun(f), is_static);
            }
        }
        Some(())
    }

    #[allow(clippy::too_many_arguments)]
    fn method(&self, c: &mut Reads, m: u32, of: &str, who: &Asker, sort: Sort, delegate: bool, left: &mut Vec<Name>) -> Option<()> {
        let flags = self.get(METHOD, m, 2);
        if !matches!(flags & 7, 4..=6) {
            return Some(());
        }
        let said = self.string(self.get(METHOD, m, 3));
        let is_new = said == ".ctor";
        // What stands for a property, an event or a sign is no function to call.
        if flags & 0x800 != 0 && !is_new && said != "op_Implicit" || delegate && said != "Invoke" {
            return Some(());
        }
        let name = if is_new { nm(of) } else { nm(said) };
        let (is_static, needed) = (flags & 0x10 != 0, flags & 0x400 != 0);
        let named = is_new || delegate || who.names.contains(&name);
        // What an abstract class does have of what the one it is based on asks for.
        let has = sort == Sort::Abstract && flags & 0x140 == 0x40 && !matches!(said, "ToString" | "Equals" | "GetHashCode");
        if !named && !has && !(needed && matches!(sort, Sort::Interface | Sort::Abstract)) {
            left.push(name);
            return Some(());
        }
        let shown = if is_new { of.split('`').next().unwrap_or(of) } else { said };
        let at = if delegate {
            None
        } else {
            c.r.f.defs.push(def(shown, Kind::Method, Some(0)));
            Some(c.r.f.defs.len() as u32 - 1)
        };
        let f = c.r.fun(name, at);
        (c.kin, c.all) = (Depth::None, if named { Depth::Kin } else { Depth::None });
        (c.dynamic, c.names) = (false, None);
        c.r.n.funs[f as usize].tparams = c.params(m << 1 | 1)?;
        // What is said of what it gives and takes.
        let mut said_of: FxHashMap<u32, u32> = FxHashMap::default();
        self.range(METHOD, m, 5, PARAM).for_each(|p| _ = said_of.insert(self.get(PARAM, p, 1), p));
        let mut s = self.blob(self.get(METHOD, m, 4));
        if s.u1()? & 0x10 != 0 {
            s.number()?;
        }
        let count = s.number()?;
        (c.kin, c.all) = match delegate {
            true => (Depth::Kin, Depth::All),
            _ if named && said != "op_Implicit" => (Depth::None, Depth::All),
            _ => (Depth::None, Depth::None),
        };
        (c.dynamic, c.names) = (false, None);
        said_of.get(&0).into_iter().for_each(|p| c.marked(4, *p));
        let ret = c.ty(&mut s, 0)?;
        (c.kin, c.all) = match delegate {
            true => (Depth::All, Depth::All),
            _ if named && said != "op_Implicit" => (Depth::None, Depth::Kin),
            _ => (Depth::None, Depth::None),
        };
        let (mut params, mut required, mut outs, mut rest) = (vec![], 0, 0u64, false);
        for i in 0..count {
            let p = said_of.get(&(i + 1)).copied();
            (c.dynamic, c.names) = (false, None);
            p.into_iter().for_each(|p| c.marked(4, p));
            let flags = p.map_or(0, |p| self.get(PARAM, p, 0));
            let by_ref = s.is_ref();
            let ty = c.ty(&mut s, 0)?;
            let name = p.map_or(0, |p| nm(self.string(self.get(PARAM, p, 2))));
            params.push(c.r.var(Var { name, def: None, ty: Some(ty), init: None, how: How::Param(f, i) }));
            outs |= ((by_ref && flags & 3 == 2) as u64) << i.min(63);
            rest = i + 1 == count && p.is_some_and(|p| self.mark(4, p, &self.marks.any_number).is_some());
            if flags & 0x10 == 0 && !rest {
                required = i + 1;
            }
        }
        let fun = &mut c.r.n.funs[f as usize];
        (fun.required, fun.outs, fun.rest, fun.ret, fun.is_new) = (required, outs, rest, Some(ret), is_new);
        // For its kind alone, or for its own file too.
        fun.kept = matches!(flags & 7, 4 | 5);
        fun.has_body = !needed && !delegate;
        fun.instead = (flags & 0x140 == 0x40) as u32;
        let on = params.first().map(|v| c.r.n.vars[*v as usize].ty);
        c.r.n.funs[f as usize].params = params;
        c.r.member(0, name, What::Fun(f), is_static);
        if is_static
            && let Some(on) = on
            && self.mark(0, m, &self.marks.extension).is_some()
        {
            let mut twin = c.r.n.funs[f as usize].clone();
            twin.params.remove(0);
            twin.required = twin.required.saturating_sub(1);
            (twin.on, twin.same) = (on, Some(f));
            c.r.n.funs.push(twin);
            c.r.n.added.push(c.r.n.funs.len() as u32 - 1);
        }
        Some(())
    }

    /// The whole name of the type that a reference to one of several tables means, if it is one by name.
    fn token(&self, at: u32) -> u64 {
        match at & 3 {
            0 => key(&self.path(false, at >> 2)),
            1 => key(&self.path(true, at >> 2)),
            _ => 0,
        }
    }
}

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

    /// A number that takes as many bytes as its first bits say.
    fn number(&mut self) -> Option<u32> {
        let a = self.u1()? as u32;
        Some(match a {
            a if a & 0x80 == 0 => a,
            a if a & 0xc0 == 0x80 => (a & 0x3f) << 8 | self.u1()? as u32,
            a if a & 0xe0 == 0xc0 => {
                let b = self.take(3)?;
                (a & 0x1f) << 24 | (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32
            }
            _ => return None,
        })
    }

    /// Is the type that comes next passed by its place?
    fn is_ref(&self) -> bool {
        let mut s = *self;
        while let Some(k) = s.u1() {
            match k {
                0x1f | 0x20 => _ = s.number(),
                k => return k == 0x10,
            }
        }
        false
    }
}

/// How deep types may be nested in one another.
const DEEP: usize = 100;

struct Reads<'a> {
    d: &'a Dll,
    r: Reader<'static>,
    mentions: Vec<Mention>,
    /// By class, its place in `mentions`.
    at: FxHashMap<u64, u32>,
    /// What the types read now are needed for.
    kin: Depth,
    all: Depth,
    /// Where it says `object`, anything goes.
    dynamic: bool,
    /// The names of the parts of tuples still to come.
    names: Option<std::vec::IntoIter<Name>>,
}

impl Reads<'_> {
    fn variable(&mut self, said: &str, ty: Ix, is_static: bool, needed: bool, instead: bool) {
        self.r.f.defs.push(def(said, Kind::Property, Some(0)));
        let d = self.r.f.defs.len() as u32 - 1;
        let v = self.r.var(Var { name: nm(said), def: Some(d), ty: Some(ty), init: None, how: How::Plain });
        self.r.member(0, nm(said), What::Var(v), is_static);
        let m = self.r.n.types[0].members.last_mut().expect("just added");
        (m.needed, m.instead) = (needed, instead as u32);
    }

    /// Notes what attributes say of the type of row `r`.
    fn marked(&mut self, tag: u32, r: u32) {
        let d = self.d;
        self.dynamic = d.mark(tag, r, &d.marks.dynamic).is_some();
        self.names = d.mark(tag, r, &d.marks.names).map(|a| {
            let mut s = d.blob(d.get(ATTRIBUTE, a, 2));
            let mut out = vec![];
            let count = s.take(6).and_then(|b| u4(b, 2)).unwrap_or(0);
            for _ in 0..count.min(256) {
                if s.b.get(s.at) == Some(&0xff) {
                    s.at += 1;
                    out.push(0);
                    continue;
                }
                let Some(n) = s.number().and_then(|n| s.take(n as usize)) else { break };
                out.push(std::str::from_utf8(n).map_or(0, nm));
            }
            out.into_iter()
        });
    }

    /// The type parameters of a type or function, and what each has to be.
    fn params(&mut self, of: u32) -> Option<Vec<(Name, Option<Ix>)>> {
        let d = self.d;
        let mut out = vec![];
        for g in d.sorted(GENERIC, 2, of) {
            let mut all = vec![];
            for b in d.sorted(BOUND, 0, g) {
                all.push(self.type_at(d.get(BOUND, b, 1), 0)?);
            }
            if d.get(GENERIC, g, 1) & 8 != 0 && all.is_empty() {
                let path = ["System", "ValueType"].map(nm);
                all.push(self.r.ty(T::Class(key(&path), path[1], [].into())));
            }
            let bound = if all.len() > 1 { Some(self.r.ty(T::Both(all.into()))) } else { all.first().copied() };
            out.push((nm(d.string(d.get(GENERIC, g, 3))), bound));
        }
        Some(out)
    }

    fn named(&mut self, path: &[Name], args: Vec<Ix>) -> Ix {
        let k = key(path);
        if self.all > Depth::None {
            let i = *self.at.entry(k).or_insert_with(|| {
                self.mentions.push(Mention { key: k, class: Str::default(), kin: Depth::None, all: Depth::None });
                self.mentions.len() as u32 - 1
            });
            let m = &mut self.mentions[i as usize];
            (m.kin, m.all) = (m.kin.max(self.kin), m.all.max(self.all));
        }
        self.r.ty(T::Class(k, path.last().copied().unwrap_or(0), args.into()))
    }

    /// The type at a place in one of the three tables that have some.
    fn type_at(&mut self, at: u32, deep: usize) -> Option<Ix> {
        if deep > DEEP {
            return None;
        }
        let d = self.d;
        match at & 3 {
            k @ (0 | 1) => {
                let path = d.path(k == 1, at >> 2);
                if path[..] == ["System", "Object"].map(nm) {
                    return Some(self.r.ty(T::Root));
                }
                Some(self.named(&path, vec![]))
            }
            2 => {
                let mut s = d.blob(d.get(TYPE_SPEC, at >> 2, 0));
                self.ty(&mut s, deep + 1)
            }
            _ => None,
        }
    }

    /// One type, as a signature writes it. 0 for one that is not known here.
    fn ty(&mut self, s: &mut Bytes, deep: usize) -> Option<Ix> {
        if deep > DEEP {
            return None;
        }
        // As they are in `Lang::numbers`.
        let num = |i: u8| T::Prim(P::Num(i));
        let t = match s.u1()? {
            0x01 => T::Prim(P::Void),
            0x02 => T::Prim(P::Bool),
            0x03 => T::Prim(P::Char),
            k @ 0x04..=0x0b => num(k - 4),
            0x0c => num(10),
            0x0d => num(11),
            0x0e => T::Prim(P::Str),
            0x18 => num(8),
            0x19 => num(9),
            0x1c if self.dynamic => return Some(0),
            0x1c => T::Root,
            0x0f => {
                self.ty(s, deep + 1)?;
                return Some(0);
            }
            0x10 => return self.ty(s, deep + 1),
            0x1f | 0x20 => {
                s.number()?;
                return self.ty(s, deep + 1);
            }
            0x11 | 0x12 => {
                let at = s.number()?;
                return self.type_at(at, deep + 1);
            }
            0x13 => T::Param(false, 0, s.number()?),
            0x1e => T::Param(true, (self.r.n.funs.len() as u32).checked_sub(1)?, s.number()?),
            0x14 => {
                self.ty(s, deep + 1)?;
                s.number()?;
                for _ in 0..2 {
                    for _ in 0..s.number()? {
                        s.number()?;
                    }
                }
                return Some(0);
            }
            0x1d => T::Array(self.ty(s, deep + 1)?),
            0x15 => return self.generic(s, deep),
            0x1b => {
                if s.u1()? & 0x10 != 0 {
                    s.number()?;
                }
                for _ in 0..s.number()? + 1 {
                    self.ty(s, deep + 1)?;
                }
                return Some(0);
            }
            0x16 => return Some(0),
            _ => return None,
        };
        Some(self.r.ty(t))
    }

    /// The rest of `A<B, C>`.
    fn generic(&mut self, s: &mut Bytes, deep: usize) -> Option<Ix> {
        s.u1()?;
        let (at, count) = (s.number()?, s.number()?);
        if count > 64 || at & 3 > 1 {
            return None;
        }
        let path = self.d.path(at & 3 == 1, at >> 2);
        let tuple = path.len() == 2 && path[0] == nm("System") && (2..9).any(|n| path[1] == nm(&format!("ValueTuple`{n}")));
        let names: Vec<Name> = match &mut self.names {
            Some(n) if tuple => n.by_ref().take(count as usize).collect(),
            _ => vec![],
        };
        // Whatever holds them, there may be a value of these.
        let was = (self.kin, self.all);
        let full = |d: Depth| if d > Depth::None { Depth::All } else { d };
        (self.kin, self.all) = (full(was.0), full(was.1));
        let args = (0..count).map(|_| self.ty(s, deep + 1)).collect::<Option<Vec<Ix>>>()?;
        (self.kin, self.all) = was;
        if tuple {
            // The eighth holds the ones that follow.
            let t = if count < 8 { T::Tuple(args.into(), names.into()) } else { T::Unknown };
            return Some(self.r.ty(t));
        }
        Some(self.named(&path, args))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All that can be read of an assembly.
    fn all(bytes: &[u8]) -> usize {
        let mut m = memmap2::MmapMut::map_anon(bytes.len().max(1)).unwrap();
        m[..bytes.len()].copy_from_slice(bytes);
        let Some(d) = Dll::read(m.make_read_only().unwrap()) else { return 0 };
        let words = "Turn Load TryFind Get Size Name Speed Stopped Most Shared OnTurn Take Put All Small Rank Oiled Sorted Limit this[] op_Implicit";
        let names = words.split(' ').map(nm).collect();
        let who = Asker { names: &names, near: true, open: false, whole: true };
        d.is_generator();
        d.types.iter().filter_map(|(_, row)| d.class(*row, 0, &who)).map(|c| c.facts.nom.as_ref().map_or(0, |n| n.funs.len())).sum()
    }

    #[test]
    fn odd_files_are_read_as_far_as_they_go() {
        let good = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/dotnet/Parts.dll")).unwrap();
        assert!(all(&good) > 20);
        for n in (0..good.len()).step_by(7) {
            all(&good[..n]);
        }
        for at in 0..good.len() {
            for to in [0, 0x7f, 0xff, good[at] ^ 1] {
                let mut bad = good.clone();
                bad[at] = to;
                all(&bad);
            }
        }
        // More than one at a time.
        let mut seed = 7u64;
        for _ in 0..4000 {
            let mut bad = good.clone();
            for _ in 0..12 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                bad[(seed >> 33) as usize % good.len()] = (seed >> 24) as u8;
            }
            all(&bad);
        }
    }
}
