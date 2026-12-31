//! What names mean across modules and crates: items, imports, globs, re-exports, the
//! preludes, and who may see what.
//!
//! Every answer has three ends: found, certainly not there, or unknown. A name is unknown
//! where a crate has no source here, or a macro may have declared it.

use super::cargo::{Crate, Crates, MAKES, Sort, below};
use super::*;
use crate::link::File;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::{Cell, RefCell};
use std::path::{Path as Fs, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;

/// A module, or a block with names of its own, in one crate.
pub type ModId = u32;

/// An item of some file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct It {
    pub file: u32,
    pub ix: Ix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ns {
    Type,
    Value,
    Macro,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Res {
    Mod(ModId),
    /// And the module it is written in.
    Item(It, ModId),
    Variant(It, Ix, ModId),
    Prim(Prim),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Prim {
    Bool,
    Char,
    Str,
    /// By its place in [`NUMBERS`].
    Num(u8),
}

pub const NUMBERS: [&str; 14] = ["i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32", "f64"];

pub fn prim(n: Name) -> Option<Prim> {
    static ALL: OnceLock<FxHashMap<Name, Prim>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        let mut m: FxHashMap<Name, Prim> = NUMBERS.iter().enumerate().map(|(i, n)| (name(n), Prim::Num(i as u8))).collect();
        m.extend([(name("bool"), Prim::Bool), (name("char"), Prim::Char), (name("str"), Prim::Str)]);
        m
    });
    all.get(&n).copied()
}

/// Seen in this module and below; `None`: everywhere.
pub type See = Option<ModId>;

#[derive(Debug, Clone, Default)]
pub struct Got {
    pub all: Vec<(Res, See)>,
    /// There may be something, but not what.
    pub unknown: bool,
    /// There may be something only if a macro makes it, and nothing of this name was given to one.
    pub made: bool,
    /// An import has this name, and nobody can say of what.
    pub taken: bool,
    /// A macro was given this name, and may declare it.
    pub given: bool,
    /// A crate, though something nearer may have its name.
    pub loose: bool,
}

/// One file as part of one crate.
pub struct Inst {
    pub file: u32,
    /// Its crate, or `NO` when no crate has it.
    pub krate: u32,
    /// Scope 0 of the file; the others follow.
    pub base: ModId,
    pub up: Option<ModId>,
}

/// Where things of a file are declared, by scope and name.
struct Index {
    items: FxHashMap<(Ix, Name), Vec<Ix>>,
    uses: FxHashMap<(Ix, Name), Vec<Ix>>,
    globs: FxHashMap<Ix, Vec<Ix>>,
}

/// All crates, their modules, and what is in them. The same for every thread.
pub struct World<'a> {
    pub files: &'a [File],
    pub own: usize,
    pub crates: &'a [Crate],
    pub roots: Vec<Option<ModId>>,
    pub insts: Vec<Inst>,
    of_mod: Vec<u32>,
    pub of_file: Vec<Vec<u32>>,
    /// `mod x;` -> the file's first scope.
    led: FxHashMap<(u32, Ix), ModId>,
    /// `mod x;` that lead to no file.
    pub lost: Vec<(u32, Ix)>,
    index: Vec<OnceLock<Index>>,
    /// Macros by name: of each crate, those declared in it.
    macros: FxHashMap<(u32, Name), Vec<It>>,
    /// Words that macros of a crate, or what is given to them, may turn into names.
    pub made: FxHashSet<Name>,
    /// Crates with macros that put names together: `[<get_ $x>]`.
    pastes: Vec<bool>,
    pasting: bool,
    /// Macros that lead to `use a::*;`.
    globbed: FxHashSet<(u32, Name)>,
    /// Crates with a `mod` whose file is not there.
    pub holes: Vec<bool>,
    /// The same words for each crate.
    mades: Vec<OnceLock<FxHashSet<Name>>>,
    /// Of each crate, the words given to macros that are not its own.
    feeds: Vec<OnceLock<FxHashSet<Name>>>,
    /// The `mod x` of a module.
    homes: FxHashMap<ModId, It>,
    /// Files that only some builds have, and whether this is one.
    dim: FxHashMap<u32, Option<bool>>,
}

pub fn rs(files: &[File], f: u32) -> &Rs {
    static NONE: OnceLock<Rs> = OnceLock::new();
    match &files[f as usize].facts.rust {
        Some(r) => r,
        None => NONE.get_or_init(|| Rs {
            scopes: vec![Scope { module: true, ..Default::default() }],
            gens: vec![Generics::default()],
            around: vec![Around { up: None, gens: 0, me: Me::None }],
            tys: vec![T::Unknown],
            exs: vec![E::Unknown],
            pats: vec![Pa::Unknown],
            ..Default::default()
        }),
    }
}

impl<'a> World<'a> {
    pub fn new(files: &'a [File], own: usize, crates: &'a Crates) -> World<'a> {
        let by_path: FxHashMap<&str, u32> =
            files.iter().enumerate().filter(|(_, f)| f.facts.rust.is_some()).map(|(i, f)| (f.path.as_str(), i as u32)).collect();
        let mut w = World {
            files,
            own,
            crates: &crates.list,
            roots: vec![None; crates.list.len()],
            insts: vec![],
            of_mod: vec![],
            of_file: vec![vec![]; files.len()],
            led: FxHashMap::default(),
            lost: vec![],
            index: (0..files.len()).map(|_| OnceLock::new()).collect(),
            macros: FxHashMap::default(),
            made: FxHashSet::default(),
            pastes: vec![false; crates.list.len()],
            pasting: false,
            globbed: FxHashSet::default(),
            holes: vec![false; crates.list.len()],
            mades: (0..crates.list.len()).map(|_| OnceLock::new()).collect(),
            feeds: (0..crates.list.len()).map(|_| OnceLock::new()).collect(),
            homes: FxHashMap::default(),
            dim: FxHashMap::default(),
        };
        for (c, krate) in crates.list.iter().enumerate() {
            let Some(&f) = by_path.get(krate.root.as_str()) else { continue };
            let dir = Fs::new(&krate.root).parent().unwrap_or(Fs::new("")).to_path_buf();
            let root = w.place(f, c as u32, None);
            w.roots[c] = Some(root);
            let mut todo = vec![(root, dir)];
            let mut seen = FxHashSet::from_iter([f]);
            while let Some((m, dir)) = todo.pop() {
                let inst = w.of_mod[m as usize];
                let f = w.insts[inst as usize].file;
                let facts = &files[f as usize].facts;
                for i in 0..rs(files, f).items.len() as u32 {
                    let ways = below(facts, i, &dir, Fs::new(&files[f as usize].path));
                    let Some(first) = ways.first().cloned() else { continue };
                    let there = ways.into_iter().find_map(|(p, d)| Some((*by_path.get(&*crate::disk::slashed(&p))?, d)));
                    let Some((to, d)) = there else {
                        let there = w.there(f, rs(files, f).items[i as usize].line);
                        w.holes[c] |= there != Some(false);
                        if (f as usize) < own && there == Some(true) {
                            w.lost.push((f, i));
                        }
                        let _: (PathBuf, PathBuf) = first;
                        continue;
                    };
                    if !seen.insert(to) {
                        continue;
                    }
                    let up = w.insts[inst as usize].base + rs(files, f).items[i as usize].scope;
                    let base = w.place(to, c as u32, Some(up));
                    w.led.insert((inst, i), base);
                    w.homes.insert(base, It { file: f, ix: i });
                    let there = w.there(f, rs(files, f).items[i as usize].line);
                    if there != Some(true) {
                        w.dim.insert(to, there);
                    }
                    todo.push((base, d));
                }
            }
        }
        for f in 0..own as u32 {
            if files[f as usize].facts.rust.is_some() && w.of_file[f as usize].is_empty() {
                w.place(f, NO, None);
            }
        }
        for i in &w.insts {
            let r = rs(files, i.file);
            for (ix, it) in r.items.iter().enumerate() {
                if let What::Mod { inner: Some(s), .. } = it.what {
                    w.homes.insert(i.base + s, It { file: i.file, ix: ix as u32 });
                }
                if let What::Macro { words, .. } = &it.what {
                    w.macros.entry((i.krate, it.name)).or_default().push(It { file: i.file, ix: ix as u32 });
                    if (i.file as usize) < own {
                        w.made.extend(words);
                    }
                }
            }
            if (i.file as usize) < own {
                w.made.extend(r.makers.iter().flat_map(|m| &m.words));
            }
            if let Some(p) = w.pastes.get_mut(i.krate as usize) {
                *p |= r.pastes;
            }
        }
        w.pasting = w.insts.iter().any(|i| (i.file as usize) < own && w.pasted(i.krate) && w.crates[i.krate as usize].sort == Sort::Lib);
        // Those that have it, and those that call them.
        let of = |i: &It| {
            if let What::Macro { words, globs, .. } = &rs(files, i.file).items[i.ix as usize].what {
                (&words[..], *globs)
            } else {
                (&[][..], false)
            }
        };
        let own_ones: Vec<_> = w.macros.iter().filter(|(_, v)| v.iter().any(|i| (i.file as usize) < own)).collect();
        let mut on: FxHashSet<(u32, Name)> = own_ones.iter().filter(|(_, v)| v.iter().any(|i| of(i).1)).map(|x| *x.0).collect();
        let mut had = 0;
        while on.len() > had {
            had = on.len();
            let more =
                own_ones.iter().filter(|(k, v)| !on.contains(k) && v.iter().any(|i| of(i).0.iter().any(|n| on.contains(&(k.0, *n)))));
            let more: Vec<_> = more.map(|x| *x.0).collect();
            on.extend(more);
        }
        w.globbed = on;
        w.lost.sort_unstable();
        w.lost.dedup();
        w
    }

    fn place(&mut self, file: u32, krate: u32, up: Option<ModId>) -> ModId {
        let base = self.of_mod.len() as ModId;
        let inst = self.insts.len() as u32;
        self.insts.push(Inst { file, krate, base, up });
        self.of_mod.extend(std::iter::repeat_n(inst, rs(self.files, file).scopes.len()));
        self.of_file[file as usize].push(inst);
        base
    }

    pub fn rs(&self, f: u32) -> &'a Rs {
        rs(self.files, f)
    }

    pub fn item(&self, i: It) -> &'a Item {
        &self.rs(i.file).items[i.ix as usize]
    }

    pub fn inst(&self, m: ModId) -> &Inst {
        &self.insts[self.of_mod[m as usize] as usize]
    }

    pub fn scope(&self, m: ModId) -> &'a Scope {
        let i = self.inst(m);
        &self.rs(i.file).scopes[(m - i.base) as usize]
    }

    /// The scope around this one: of a module, the module above.
    pub fn up(&self, m: ModId) -> Option<ModId> {
        let i = self.inst(m);
        match self.rs(i.file).scopes[(m - i.base) as usize].up {
            Some(s) => Some(i.base + s),
            None => i.up,
        }
    }

    /// The module a scope is in, which may be itself.
    pub fn module(&self, mut m: ModId) -> ModId {
        while !self.scope(m).module {
            let Some(u) = self.up(m) else { break };
            m = u;
        }
        m
    }

    pub fn parent(&self, m: ModId) -> Option<ModId> {
        self.up(self.module(m)).map(|u| self.module(u))
    }

    pub fn krate(&self, m: ModId) -> Option<&'a Crate> {
        self.crates.get(self.inst(m).krate as usize)
    }

    /// The scope of `file` numbered `s`, in crate `krate` if the file is part of that.
    pub fn at(&self, file: u32, s: Ix, krate: u32) -> Option<ModId> {
        let all = &self.of_file[file as usize];
        let i = all.iter().find(|i| self.insts[**i as usize].krate == krate).or(all.first())?;
        Some(self.insts[*i as usize].base + s)
    }

    pub fn sees(&self, see: See, from: ModId) -> bool {
        let Some(s) = see else { return true };
        let mut at = Some(from);
        while let Some(m) = at {
            if m == s {
                return true;
            }
            at = self.up(m);
        }
        false
    }

    /// Who sees something declared in `m` with this.
    pub fn see(&self, m: ModId, v: Vis) -> See {
        match v {
            Vis::All => None,
            Vis::Own => Some(self.module(m)),
            Vis::Super => Some(self.parent(m).unwrap_or(self.module(m))),
            Vis::Crate => match self.roots.get(self.inst(m).krate as usize) {
                Some(r) => *r,
                None => None,
            },
        }
    }

    fn index(&self, f: u32) -> &Index {
        self.index[f as usize].get_or_init(|| {
            let r = self.rs(f);
            let mut x = Index { items: FxHashMap::default(), uses: FxHashMap::default(), globs: FxHashMap::default() };
            for (s, scope) in r.scopes.iter().enumerate() {
                let s = s as u32;
                for i in &scope.items {
                    x.items.entry((s, r.items[*i as usize].name)).or_default().push(*i);
                }
                for u in &scope.uses {
                    match r.uses[*u as usize].name {
                        Some(n) => x.uses.entry((s, n)).or_default().push(*u),
                        None => x.globs.entry(s).or_default().push(*u),
                    }
                }
            }
            x
        })
    }

    /// The item that declares a module.
    pub fn home(&self, m: ModId) -> Option<It> {
        self.homes.get(&m).copied()
    }

    /// Of the standard library?
    pub fn is_std(&self, f: u32) -> bool {
        self.of_file[f as usize]
            .first()
            .and_then(|i| self.crates.get(self.insts[*i as usize].krate as usize))
            .is_some_and(|c| c.sort == Sort::Std)
    }

    /// May one of these macro calls declare `n`? Only macros of the same crate can be looked into.
    pub fn may_give(&self, f: u32, makers: &[Ix], n: Name) -> bool {
        let (c, r) = (self.krate_of(f), self.rs(f));
        let made = |d: u32, n: Name| self.crates.get(d as usize).is_some_and(|c| c.sort != Sort::Std) && self.macros.contains_key(&(d, n));
        let far = |n: Name| self.crates[c as usize].deps.iter().any(|(by, d)| d.map_or(*by == n, |d| made(d, n) || d == MAKES && *by == n));
        let mut todo = vec![];
        for m in makers.iter().map(|m| &r.makers[*m as usize]) {
            let Some(last) = r.paths[m.path as usize].segs.last().filter(|s| self.macros.contains_key(&(c, s.name))) else { return true };
            if m.words.contains(&n) {
                return true;
            }
            todo.push(last.name);
        }
        let mut had = FxHashSet::default();
        while let Some(m) = todo.pop() {
            if !had.insert(m) {
                continue;
            }
            // Files may each have one of this name.
            let all = self.macros.get(&(c, m)).map_or(&[][..], |a| a);
            let here = all.iter().any(|i| i.file == f);
            for i in all.iter().filter(|i| !here || i.file == f) {
                let What::Macro { words, calls, .. } = &self.item(*i).what else { return true };
                if words.contains(&n) || calls.iter().any(|w| far(*w)) {
                    return true;
                }
                todo.extend(calls.iter().filter(|w| self.macros.contains_key(&(c, **w))));
            }
        }
        self.pasted(c) && !makers.is_empty()
    }

    /// Was this type given to a macro that may do anything with it? `bitflags! { impl Flags: u8 { .. } }`
    pub fn is_fed(&self, i: It) -> bool {
        let Some(c) = self.of_file[i.file as usize].first().map(|i| self.insts[*i as usize].krate).filter(|c| *c != NO) else {
            return true;
        };
        if self.is_std(i.file) {
            return false;
        }
        let all = self.feeds[c as usize].get_or_init(|| {
            let mut out = FxHashSet::default();
            for r in self.insts.iter().filter(|i| i.krate == c).map(|i| self.rs(i.file)) {
                let far = r.makers.iter().filter(|m| {
                    let last = r.paths[m.path as usize].segs.last().map_or(0, |s| s.name);
                    !self.macros.contains_key(&(c, last))
                });
                out.extend(far.flat_map(|m| &m.words));
            }
            out
        });
        all.contains(&self.item(i).name)
    }

    pub fn pasted(&self, krate: u32) -> bool {
        self.pastes.get(krate as usize) == Some(&true)
    }

    /// The same for all of the project: what a library declares can be used anywhere.
    pub fn is_pasted(&self, f: u32) -> bool {
        self.pasted(self.krate_of(f)) || self.pasting
    }

    pub fn krate_of(&self, f: u32) -> u32 {
        self.of_file[f as usize].first().map_or(NO, |i| self.insts[*i as usize].krate)
    }

    /// Is part of the crate that `f` belongs to missing?
    pub fn has_holes(&self, f: u32) -> bool {
        self.of_file[f as usize].first().is_some_and(|i| self.holes.get(self.insts[*i as usize].krate as usize) == Some(&true))
    }

    /// May a macro in the crate of file `f` have declared `n`?
    pub fn is_made_in(&self, f: u32, n: Name) -> bool {
        let Some(c) = self.of_file[f as usize].first().map(|i| self.insts[*i as usize].krate).filter(|c| *c != NO) else { return true };
        if self.is_std(f) {
            return false;
        }
        let all = self.mades[c as usize].get_or_init(|| {
            let files = self.insts.iter().filter(|i| i.krate == c).map(|i| self.rs(i.file));
            let mut out = FxHashSet::default();
            for r in files {
                out.extend(
                    r.items.iter().filter_map(|i| if let What::Macro { words, .. } = &i.what { Some(words) } else { None }).flatten(),
                );
                out.extend(r.makers.iter().flat_map(|m| &m.words));
            }
            out
        });
        all.contains(&n) || self.pasted(c)
    }

    /// Is this line of file `f` part of the usual build on this machine? `None`: who knows.
    pub fn there(&self, f: u32, line: u32) -> Option<bool> {
        let mut out = self.dim.get(&f).copied().unwrap_or(Some(true));
        let on = self.of_file[f as usize]
            .first()
            .and_then(|i| self.crates.get(self.insts[*i as usize].krate as usize))
            .and_then(|c| c.features.as_ref());
        for d in self.rs(f).dim.iter().filter(|d| (d.0..=d.1).contains(&line)) {
            let holds = match d.2 {
                Cond::Macro(n) => self.is_plain_macro(f, n).map(|_| true),
                _ => d.2.holds(&|n| on.map(|on| on.contains(&n))),
            };
            match (holds, out) {
                (Some(false), _) => return Some(false),
                (None, Some(true)) => out = None,
                _ => {}
            }
        }
        out
    }

    /// Does what is called so in file `f` take values and nothing else?
    /// `Some`: yes, and whether it takes names as well as values.
    pub fn is_plain_macro(&self, f: u32, n: Name) -> Option<bool> {
        let c = self.of_file[f as usize].first().map(|i| self.insts[*i as usize].krate)?;
        let deps = self.crates.get(c as usize).into_iter().flat_map(|c| &c.deps).filter_map(|d| d.1);
        let all = [c].into_iter().chain(deps).find_map(|c| self.macros.get(&(c, n)))?;
        let plain =
            |m: &It| if let What::Macro { plain: true, idents, globs: false, .. } = self.item(*m).what { Some(idents) } else { None };
        all.iter().map(plain).try_fold(false, |any, x| Some(any | x?))
    }

    pub fn is_own(&self, f: u32) -> bool {
        (f as usize) < self.own
    }
}

/// Is this item found among such names?
pub fn is_in(i: &Item, ns: Ns) -> bool {
    match &i.what {
        What::Fn(_) | What::Const { .. } => ns == Ns::Value,
        What::Struct(f) => ns == Ns::Type || ns == Ns::Value && f.form != Form::Named,
        What::Macro { .. } => ns == Ns::Macro,
        What::Union(_) | What::Enum(_) | What::Trait { .. } | What::Alias { .. } | What::Mod { .. } | What::Crate { .. } => ns == Ns::Type,
    }
}

/// How following a path ended.
#[derive(Debug, Clone)]
pub enum End {
    Found(Vec<(Res, See)>),
    /// The segments from here on are of this type or trait.
    Of(Res, usize),
    /// Segment `.0` is not there. It is, but is not for everybody, if `.1`.
    Missing(usize, Option<Res>),
    /// Segment `.0` is not there, unless a macro makes it.
    Doubt(usize),
    Unknown,
}

/// What each segment means, by its place, and the end.
pub struct Walked {
    pub steps: Vec<(usize, Res)>,
    pub end: End,
}

/// Follows names; one for each thread, as it remembers.
pub struct Names<'w, 'a> {
    pub w: &'w World<'a>,
    memo: RefCell<FxHashMap<(ModId, Name, Ns), Rc<Got>>>,
    active: RefCell<Vec<(ModId, Name, Ns)>>,
    /// The lowest place, among what is being worked out, that something came back to.
    /// What was worked out above that place is not the whole answer.
    cut: Cell<usize>,
    /// Imports being followed, and their place.
    using: RefCell<Vec<(ModId, Ix, usize)>>,
    globs: RefCell<FxHashMap<ModId, Rc<Globs>>>,
    /// How much was looked up for one question.
    spent: Cell<u32>,
    traits: RefCell<FxHashMap<ModId, Rc<Traits>>>,
    preludes: RefCell<FxHashMap<(u32, bool), Option<ModId>>>,
    in_mod: RefCell<FxHashMap<ModId, Rc<Traits>>>,
}

/// Where the `use x::*` of a module lead.
#[derive(Default)]
struct Globs {
    to: Vec<(Res, See)>,
    unknown: bool,
}

/// Traits whose methods can be called at some place.
#[derive(Default, Debug)]
pub struct Traits {
    pub all: Vec<It>,
    /// Something imported may be a trait nobody here knows.
    pub unknown: bool,
}

const STD_MACROS: &[Name] = &[
    name("pin"),
    name("ready"),
    name("join"),
    name("vec"),
    name("format"),
    name("print"),
    name("println"),
    name("eprint"),
    name("eprintln"),
    name("write"),
    name("writeln"),
    name("addr_of"),
    name("addr_of_mut"),
    name("assert"),
    name("assert_eq"),
    name("assert_ne"),
    name("assert_matches"),
    name("debug_assert_matches"),
    name("debug_assert"),
    name("debug_assert_eq"),
    name("debug_assert_ne"),
    name("matches"),
    name("offset_of"),
    name("thread_local"),
    name("asm"),
    name("global_asm"),
    name("naked_asm"),
    name("todo"),
    name("unimplemented"),
    name("unreachable"),
    name("panic"),
    name("dbg"),
    name("concat"),
    name("env"),
    name("include_str"),
    name("is_x86_feature_detected"),
    name("is_aarch64_feature_detected"),
    name("format_args"),
    name("cfg"),
    name("cfg_select"),
    name("column"),
    name("compile_error"),
    name("concat_bytes"),
    name("const_format_args"),
    name("file"),
    name("include"),
    name("include_bytes"),
    name("line"),
    name("log_syntax"),
    name("module_path"),
    name("option_env"),
    name("stringify"),
    name("trace_macros"),
    name("derive"),
    name("derive_const"),
    name("test"),
    name("bench"),
    name("test_case"),
    name("global_allocator"),
    name("alloc_error_handler"),
    name("cfg_accessible"),
    name("cfg_eval"),
    name("is_arm_feature_detected"),
    name("is_riscv_feature_detected"),
    name("is_powerpc_feature_detected"),
    name("is_powerpc64_feature_detected"),
    name("is_s390x_feature_detected"),
    name("is_loongarch_feature_detected"),
    name("is_mips_feature_detected"),
    name("is_mips64_feature_detected"),
];

/// Lookups for one question before cycles are cut short.
const ENOUGH: u32 = 2000;

const CRATE: Name = name("crate");
const SELF: Name = name("self");
const SUPER: Name = name("super");

impl<'w, 'a> Names<'w, 'a> {
    pub fn new(w: &'w World<'a>) -> Self {
        Names {
            w,
            memo: Default::default(),
            active: Default::default(),
            cut: Cell::new(usize::MAX),
            using: Default::default(),
            globs: Default::default(),
            spent: Cell::new(0),
            traits: Default::default(),
            preludes: Default::default(),
            in_mod: Default::default(),
        }
    }

    fn enter(&self, m: ModId, i: It) -> Option<Res> {
        // Modules and crates are what they lead to.
        match &self.w.item(i).what {
            What::Mod { inner: Some(s), .. } => Some(Res::Mod(self.w.inst(m).base + s)),
            What::Mod { .. } => self.w.led.get(&(self.w.of_mod[m as usize], i.ix)).map(|b| Res::Mod(*b)),
            What::Crate { name } => {
                if *name == SELF {
                    return self.w.roots.get(self.w.inst(m).krate as usize).copied().flatten().map(Res::Mod);
                }
                let d = self.w.krate(m)?.deps.iter().find(|d| d.0 == *name)?.1?;
                self.w.roots.get(d as usize)?.map(Res::Mod)
            }
            _ => Some(Res::Item(i, m)),
        }
    }

    /// What `m` itself has by this name: items, imports, globs.
    pub fn inside(&self, m: ModId, n: Name, ns: Ns) -> Rc<Got> {
        let key = (m, n, ns);
        if let Some(g) = self.memo.borrow().get(&key) {
            return g.clone();
        }
        let depth = self.active.borrow().len();
        if let Some(at) = self.active.borrow().iter().position(|a| *a == key) {
            self.cut.set(self.cut.get().min(2 * at + 1));
            return Rc::default();
        }
        if depth > 200 {
            self.cut.set(0);
            return Rc::new(Got { unknown: true, ..Got::default() });
        }
        if depth == 0 {
            self.spent.set(0);
        }
        self.spent.set(self.spent.get() + 1);
        self.active.borrow_mut().push(key);
        let was = self.cut.replace(usize::MAX);
        let mut got = self.look_inside(m, n, ns);
        let tired = self.spent.get() > ENOUGH && self.cut.get() <= 2 * depth;
        // Modules that import each other without end: what is known by now has to do.
        got.unknown |= tired;
        let got = Rc::new(got);
        self.active.borrow_mut().pop();
        if tired || self.cut.get() > 2 * depth {
            self.memo.borrow_mut().insert(key, got.clone());
            self.cut.set(was);
        } else {
            self.cut.set(was.min(self.cut.get()));
        }
        got
    }

    /// Runs `f` while import `u` of `m` is being followed; nothing if it is already.
    fn following<X>(&self, m: ModId, u: Ix, f: impl FnOnce() -> X) -> Option<X> {
        let had = self.using.borrow().iter().find(|x| (x.0, x.1) == (m, u)).map(|x| x.2);
        if let Some(at) = had {
            self.cut.set(self.cut.get().min(at));
            return None;
        }
        let at = 2 * self.active.borrow().len();
        self.using.borrow_mut().push((m, u, at));
        let x = f();
        self.using.borrow_mut().pop();
        Some(x)
    }

    /// Where the globs of `m` lead.
    fn globs(&self, m: ModId) -> Rc<Globs> {
        if let Some(g) = self.globs.borrow().get(&m) {
            return g.clone();
        }
        let w = self.w;
        let inst = w.inst(m);
        let r = w.rs(inst.file);
        let at = 2 * self.active.borrow().len();
        let was = self.cut.replace(usize::MAX);
        let mut out = Globs::default();
        for u in w.index(inst.file).globs.get(&(m - inst.base)).into_iter().flatten() {
            let us = &r.uses[*u as usize];
            match self.following(m, *u, || self.walk(m, &r.paths[us.path as usize], Ns::Type, true).end) {
                Some(End::Found(all)) => out.to.extend(all.into_iter().map(|(r, _)| (r, w.see(m, us.vis)))),
                Some(_) => out.unknown = true,
                None => {}
            }
        }
        let tired = self.spent.get() > ENOUGH && self.cut.get() < at;
        out.unknown |= tired;
        let out = Rc::new(out);
        if tired || self.cut.get() >= at {
            self.globs.borrow_mut().insert(m, out.clone());
            self.cut.set(was);
        } else {
            self.cut.set(was.min(self.cut.get()));
        }
        out
    }

    fn look_inside(&self, m: ModId, n: Name, ns: Ns) -> Got {
        let w = self.w;
        let mut out = Got::default();
        // Every module that globs lead to, once for each way it can be seen.
        let mut todo: Vec<(ModId, See, ModId)> = vec![(m, None, m)];
        let mut at = 0;
        while at < todo.len() {
            let (t, see, by) = todo[at];
            at += 1;
            let g = self.declared(t, n, ns);
            let seen = g.all.iter().filter(|(_, s)| t == m || w.sees(*s, by));
            out.all.extend(seen.map(|(r, s)| (*r, narrower(w, *s, see))));
            out.unknown |= g.unknown;
            out.made |= g.made;
            out.taken |= g.taken;
            if !g.all.is_empty() || g.taken {
                continue;
            }
            match self.may_make(t, n) {
                Some(true) => (out.unknown, out.given) = (true, true),
                // Another version of a crate may be made in another way.
                Some(false) if w.is_own(w.inst(t).file) => out.made = true,
                Some(false) => out.unknown = true,
                None => {}
            }
            let all = self.globs(t);
            out.unknown |= all.unknown;
            for (res, s) in &all.to {
                // A private import is not passed on, but seen by those below.
                if t != m && !w.sees(*s, by) {
                    continue;
                }
                let s = narrower(w, *s, see);
                match *res {
                    Res::Mod(to) => {
                        if !todo.iter().any(|x| x.0 == to && (x.1 == s || x.1.is_none())) && todo.len() < 3000 {
                            todo.push((to, s, t));
                        }
                    }
                    Res::Item(i, home) => {
                        if let What::Enum(vs) = &w.item(i).what
                            && let Some(v) = vs.iter().position(|v| v.name == n)
                            && (ns == Ns::Type || ns == Ns::Value && vs[v].fields.form != Form::Named)
                        {
                            out.all.push((Res::Variant(i, v as u32, home), s));
                        }
                        out.unknown |= w.item(i).open && matches!(w.item(i).what, What::Enum(_));
                    }
                    _ => {}
                }
            }
        }
        out.all.sort_by_key(|(r, s)| (format_key(r), s.is_some()));
        out.all.dedup_by_key(|x| x.0);
        out
    }

    /// Of `m` itself, without what its globs bring.
    fn declared(&self, m: ModId, n: Name, ns: Ns) -> Got {
        let w = self.w;
        let inst = w.inst(m);
        let (f, s, r) = (inst.file, m - inst.base, w.rs(inst.file));
        let x = w.index(f);
        let mut out = Got::default();
        // Of `#[cfg(unix)] fn a` and `#[cfg(windows)] fn a`, the one for this machine.
        let mut off: Vec<Ix> = vec![];
        let uses = x.uses.get(&(s, n)).map_or(&[][..], |u| u);
        if let Some(all) = x.items.get(&(s, n)).filter(|a| a.len() + uses.len() > 1 && a.iter().any(|i| r.items[*i as usize].dim)) {
            let there: Vec<Option<bool>> = all.iter().map(|i| w.there(f, r.items[*i as usize].line)).collect();
            if there.contains(&Some(true)) {
                off.extend(all.iter().zip(&there).filter(|(_, t)| **t != Some(true)).map(|x| *x.0));
            } else if !uses.is_empty() {
                off.extend(all.iter().zip(&there).filter(|(_, t)| **t == Some(false)).map(|x| *x.0));
            }
        }
        for i in x.items.get(&(s, n)).into_iter().flatten() {
            let it = &r.items[*i as usize];
            // `#[cfg(not(feature = "std"))] extern crate core as std;`
            let other = it.dim && matches!(it.what, What::Crate { .. }) && n == name("std") || off.contains(i);
            if is_in(it, ns) && !other {
                match self.enter(m, It { file: f, ix: *i }) {
                    // The outline leaves out who else may see a module.
                    Some(res @ Res::Mod(_)) if w.is_std(f) => out.all.push((res, None)),
                    Some(res) => out.all.push((res, w.see(m, it.vis))),
                    None => out.unknown = true,
                }
            }
        }
        if ns == Ns::Macro {
            // `#[macro_export]` puts it in the first module, wherever it stands.
            if w.roots.get(inst.krate as usize) == Some(&Some(m)) {
                for i in w.macros.get(&(inst.krate, n)).into_iter().flatten() {
                    if let What::Macro { exported: true, .. } = w.item(*i).what {
                        out.all.push((Res::Item(*i, m), None));
                    }
                }
            }
            // The outline of the library has no macros.
            out.unknown |= w.is_std(f) && STD_MACROS.contains(&n);
        }
        let many = uses.len() + out.all.len() + off.len() > 1;
        for u in uses {
            let us = &r.uses[*u as usize];
            if many && us.dim && self.line_of(f, us).is_some_and(|l| w.there(f, l) == Some(false)) {
                continue;
            }
            self.imported(m, *u, ns, &mut out);
        }
        out
    }

    fn line_of(&self, f: u32, us: &Use) -> Option<u32> {
        let last = self.w.rs(f).paths[us.path as usize].segs.last()?;
        self.w.files[f as usize].facts.refs.get(last.rf as usize).map(|r| r.line)
    }

    /// The macros of this name that may be meant in `m`.
    pub fn macro_named(&self, m: ModId, n: Name) -> Vec<It> {
        let w = self.w;
        let krate = w.inst(m).krate;
        if let Some(all) = w.macros.get(&(krate, n)) {
            return all.clone();
        }
        let deps = w.krate(m).into_iter().flat_map(|c| &c.deps).filter_map(|d| d.1);
        let exported = |i: &It| matches!(w.item(*i).what, What::Macro { exported: true, .. }) || w.item(*i).vis == Vis::All;
        deps.filter_map(|d| w.macros.get(&(d, n))).flatten().filter(|i| exported(i)).copied().collect()
    }

    /// May a macro called in `m` declare `n`?
    fn may_make(&self, m: ModId, n: Name) -> Option<bool> {
        let w = self.w;
        let inst = w.inst(m);
        let r = w.rs(inst.file);
        let makers = &w.scope(m).makers;
        let mut out = None;
        // `#[derive(Builder)] struct Foo` makes a `FooBuilder` too.
        let news = |i: &Item| i.grown || i.open && !matches!(i.what, What::Fn(_));
        if w.is_own(inst.file) && w.scope(m).items.iter().any(|i| news(&r.items[*i as usize])) {
            out = Some(false);
        }
        if w.scope(m).given.contains(&n) {
            return Some(true);
        }
        for x in makers {
            let x = &r.makers[*x as usize];
            // `os_only! { mod unix; pub use unix::*; }`
            if x.words.contains(&n) || x.words.contains(&name("use")) {
                return Some(true);
            }
            let last = r.paths[x.path as usize].segs.last().map_or(0, |s| s.name);
            let known = self.macro_named(m, last);
            if w.pasted(inst.krate)
                || w.globbed.contains(&(inst.krate, last))
                || known.iter().any(|k| matches!(&w.item(*k).what, What::Macro { words, .. } if words.contains(&n)))
            {
                return Some(true);
            }
            if last == name("include") || known.is_empty() {
                out = out.or(Some(false));
            }
        }
        out
    }

    /// What import `u` of `m` brings among these names.
    fn imported(&self, m: ModId, u: Ix, ns: Ns, out: &mut Got) {
        let w = self.w;
        let r = w.rs(w.inst(m).file);
        let us = &r.uses[u as usize];
        if us.only_type && ns != Ns::Type {
            return;
        }
        let p = &r.paths[us.path as usize];
        self.following(m, u, || {
            let look = |ns: Ns| self.walk(m, p, ns, true).end;
            let see = w.see(m, us.vis);
            match look(ns) {
                End::Found(all) => out.all.extend(all.into_iter().map(|(r, s)| (r, narrower(w, s, see)))),
                End::Unknown => (out.unknown, out.taken) = (true, true),
                End::Doubt(_) => (out.made, out.taken) = (true, true),
                // Not of this kind; or not there at all, which is said once, where it is imported.
                _ => {
                    let others = [Ns::Type, Ns::Value, Ns::Macro].into_iter().filter(|o| *o != ns);
                    let mut there = false;
                    for o in others {
                        match look(o) {
                            End::Found(_) => there = true,
                            End::Unknown | End::Doubt(_) => there = true,
                            _ => {}
                        }
                    }
                    out.unknown |= !there;
                    out.taken |= !there;
                }
            }
        });
    }

    /// A name on its own, as seen from inside `m`.
    pub fn lexical(&self, m: ModId, n: Name, ns: Ns) -> Rc<Got> {
        let w = self.w;
        let mut at = m;
        // Something nearer may have this name, by a macro or an import nobody can follow.
        let (mut unknown, mut made) = (false, false);
        loop {
            let g = self.inside(at, n, ns);
            if !g.all.is_empty() || g.taken {
                return g;
            }
            unknown |= g.unknown;
            made |= g.made;
            if w.scope(at).module {
                break;
            }
            let Some(u) = w.up(at) else { break };
            at = u;
        }
        if ns == Ns::Type {
            let g = self.extern_crate(m, n);
            if !g.all.is_empty() || g.unknown {
                return Rc::new(Got { unknown: g.unknown || unknown, made, loose: unknown || made, ..g });
            }
        }
        // `use anyhow::*` often brings a `Result`, hardly ever a `Some`.
        if ns != Ns::Macro
            && !(unknown && [name("Result"), name("Error")].contains(&n))
            && let Some(p) = self.prelude(m)
        {
            let g = self.inside(p, n, ns);
            if !g.all.is_empty() {
                return g;
            }
        }
        if ns == Ns::Type
            && let Some(p) = prim(n)
        {
            return Rc::new(Got { all: vec![(Res::Prim(p), None)], ..Got::default() });
        }
        // In no crate anybody told us of.
        Rc::new(Got { unknown: unknown || w.krate(m).is_none(), made, ..Got::default() })
    }

    fn extern_crate(&self, m: ModId, n: Name) -> Got {
        let w = self.w;
        let mut out = Got::default();
        let Some(c) = w.krate(m) else { return out };
        for d in c.deps.iter().filter(|d| d.0 == n) {
            match d.1.and_then(|d| *w.roots.get(d as usize)?) {
                Some(r) => {
                    out.all.push((Res::Mod(r), None));
                    return out;
                }
                None => out.unknown = true,
            }
        }
        // `extern crate foo as bar;` in the first module counts everywhere.
        let root = w.roots[w.inst(m).krate as usize];
        if let Some(root) = root {
            let r = w.rs(w.inst(root).file);
            for i in w.index(w.inst(root).file).items.get(&(0, n)).into_iter().flatten() {
                if let What::Crate { .. } = r.items[*i as usize].what {
                    match self.enter(root, It { file: w.inst(root).file, ix: *i }) {
                        Some(x) => out.all.push((x, None)),
                        None => out.unknown = true,
                    }
                }
            }
            // `either! { extern crate foo or bar; }`
            out.unknown |= out.all.is_empty() && self.may_make(root, n) == Some(true);
        }
        out
    }

    fn prelude(&self, m: ModId) -> Option<ModId> {
        let w = self.w;
        let krate = w.krate(m)?;
        let root = w.roots[w.inst(m).krate as usize]?;
        // std has the one it gives to others.
        let bare = w.rs(w.inst(root).file).bare || krate.sort == Sort::Std && w.roots[2] != Some(root);
        let key = (krate.edition, bare);
        if let Some(p) = self.preludes.borrow().get(&key) {
            return *p;
        }
        let of = w.roots[if bare { 0 } else { 2 }]?;
        let step = |m: ModId, n: &str| {
            self.inside(m, name(n), Ns::Type).all.iter().find_map(|(r, _)| if let Res::Mod(m) = r { Some(*m) } else { None })
        };
        let year = match krate.edition {
            ..2018 => "rust_2015",
            2018..2021 => "rust_2018",
            2021..2024 => "rust_2021",
            _ => "rust_2024",
        };
        let p = step(of, "prelude").and_then(|p| step(p, year));
        self.preludes.borrow_mut().insert(key, p);
        p
    }

    /// Follows `p` from `m`. `import`: it is that of a `use`.
    pub fn walk(&self, m: ModId, p: &Path, ns: Ns, import: bool) -> Walked {
        self.walk_segs(m, p.start, &p.segs, ns, import)
    }

    pub fn walk_segs(&self, m: ModId, start: Start, segs: &[Seg], ns: Ns, import: bool) -> Walked {
        let w = self.w;
        let mut steps = vec![];
        let done = |steps, end| Walked { steps, end };
        let old = w.krate(m).is_some_and(|c| c.edition < 2018);
        let Some(first) = segs.first() else {
            // `use ::{a, b}`, `use {a::b}`
            let root = w.roots.get(w.inst(m).krate as usize).copied().flatten();
            return done(steps, root.map_or(End::Unknown, |r| End::Found(vec![(Res::Mod(r), None)])));
        };
        let last = segs.len() - 1;
        let ns_at = |i: usize| if i == last { ns } else { Ns::Type };
        let root = || w.roots.get(w.inst(m).krate as usize).copied().flatten();
        let only = |r: Option<ModId>| match r {
            Some(r) => Got { all: vec![(Res::Mod(r), None)], ..Got::default() },
            None => Got { unknown: true, ..Got::default() },
        };
        let here: Got = match (start, first.name) {
            (Start::Odd | Start::Of(..), _) => return done(steps, End::Unknown),
            (Start::Plain, CRATE) => only(root()),
            (Start::Plain, SELF) => only(Some(w.module(m))),
            (Start::Plain, SUPER) => match w.parent(m) {
                Some(p) => only(Some(p)),
                None if w.krate(m).is_none() => return done(steps, End::Unknown),
                None => return done(steps, End::Missing(0, None)),
            },
            (Start::Global, _) if !old => self.extern_crate(m, first.name),
            (Start::Global, _) => self.of_root(m, first.name, ns_at(0)),
            (_, n) if import && old => self.of_root(m, n, ns_at(0)),
            (_, 0) => return done(steps, End::Unknown),
            (_, n) => (*self.lexical(m, n, ns_at(0))).clone(),
        };
        let mut all: Vec<(Res, See)> = here.all;
        if all.is_empty() {
            // `use serde_derive::Serialize`: a macro if anything.
            let makes = |c: &Crate| c.deps.iter().any(|d| d.0 == first.name && d.1 == Some(super::cargo::MAKES));
            if (here.unknown || here.made) && last > 0 && ns != Ns::Macro && w.krate(m).is_some_and(makes) {
                return done(steps, End::Missing(last, None));
            }
            let end = match () {
                _ if here.unknown || w.krate(m).is_none() => End::Unknown,
                _ if here.made => End::Doubt(0),
                _ => End::Missing(0, None),
            };
            return done(steps, end);
        }
        let loose = here.loose.then_some(here.unknown);
        // What the first name means is seen already, unless it was looked up in the first module.
        let mut i = 0;
        loop {
            steps.extend(all.iter().map(|(r, _)| (i, *r)));
            if i == last {
                return done(steps, End::Found(all));
            }
            i += 1;
            let (n, want) = (segs[i].name, ns_at(i));
            let mut next: Vec<(Res, See)> = vec![];
            let mut hidden = None;
            let (mut unknown, mut made) = (loose == Some(true), loose == Some(false));
            let mut masked = loose.is_some();
            let mut of = None;
            for (r, _) in &all {
                match *r {
                    Res::Mod(t) if n == SUPER => match w.parent(t) {
                        Some(p) => next.push((Res::Mod(p), None)),
                        None => unknown = true,
                    },
                    Res::Mod(t) if n == SELF => next.push((Res::Mod(t), None)),
                    Res::Mod(t) => {
                        let g = self.inside(t, n, want);
                        unknown |= g.unknown;
                        made |= g.made;
                        masked |= g.taken || g.given;
                        for x in &g.all {
                            if w.sees(x.1, m) { next.push(*x) } else { hidden = Some(x.0) }
                        }
                    }
                    Res::Item(it, at) => {
                        if let What::Enum(vs) = &w.item(it).what {
                            let v = vs.iter().position(|v| v.name == n && (want != Ns::Value || v.fields.form != Form::Named));
                            if let Some(v) = v {
                                next.push((Res::Variant(it, v as u32, at), None));
                                continue;
                            }
                        }
                        of = Some(*r);
                    }
                    Res::Prim(_) => of = Some(*r),
                    Res::Variant(..) => {}
                }
            }
            if next.is_empty() {
                if let Some(r) = of {
                    return done(steps, End::Of(r, i));
                }
                // `u32::MAX` where `use std::u32;` stands.
                if i == 1
                    && let Some(p) = prim(segs[0].name)
                    && !matches!(start, Start::Global)
                {
                    return done(steps, End::Of(Res::Prim(p), 1));
                }
                // What is there but not for us leaves no room for another of that name.
                let sure = !masked && matches!(hidden, Some(Res::Item(h, _)) if w.there(h.file, w.item(h).line) == Some(true));
                let end = match () {
                    _ if sure => End::Missing(i, hidden),
                    _ if unknown => End::Unknown,
                    _ if made && hidden.is_none() => End::Doubt(i),
                    _ if made => End::Unknown,
                    _ => End::Missing(i, hidden),
                };
                return done(steps, end);
            }
            all = next;
        }
    }

    /// 2015: a path from the crate's first module, or of another crate.
    fn of_root(&self, m: ModId, n: Name, ns: Ns) -> Got {
        let w = self.w;
        let Some(root) = w.roots.get(w.inst(m).krate as usize).copied().flatten() else {
            return Got { unknown: true, ..Got::default() };
        };
        let g = self.inside(root, n, ns);
        let all: Vec<_> = g.all.iter().filter(|x| w.sees(x.1, m)).copied().collect();
        if !all.is_empty() {
            return Got { all, ..Got::default() };
        }
        let e = if ns == Ns::Type { self.extern_crate(m, n) } else { Got::default() };
        Got { unknown: e.unknown || g.unknown, made: e.made || g.made, ..e }
    }

    /// The traits whose methods can be called in `m`.
    pub fn traits(&self, m: ModId) -> Rc<Traits> {
        if let Some(t) = self.traits.borrow().get(&m) {
            return t.clone();
        }
        let w = self.w;
        let mut out = Traits::default();
        let mut at = m;
        loop {
            let t = self.traits_in(at, m, &mut vec![]);
            out.all.extend(&t.all);
            out.unknown |= t.unknown;
            if w.scope(at).module {
                break;
            }
            let Some(u) = w.up(at) else { break };
            at = u;
        }
        match self.prelude(m) {
            Some(p) => {
                let t = self.traits_in(p, m, &mut vec![]);
                out.all.extend(&t.all);
            }
            None => out.unknown = true,
        }
        out.all.sort_unstable();
        out.all.dedup();
        let out = Rc::new(out);
        self.traits.borrow_mut().insert(m, out.clone());
        out
    }

    /// The traits that scope `m` itself declares or brings in, as `from` sees them.
    fn traits_in(&self, m: ModId, from: ModId, seen: &mut Vec<ModId>) -> Rc<Traits> {
        if seen.contains(&m) {
            return Rc::default();
        }
        let first = seen.is_empty();
        if first && let Some(t) = self.in_mod.borrow().get(&m) {
            return t.clone();
        }
        seen.push(m);
        let w = self.w;
        let inst = w.inst(m);
        let r = w.rs(inst.file);
        let mut out = Traits::default();
        let scope = w.scope(m);
        for i in &scope.items {
            if let What::Trait { .. } = r.items[*i as usize].what
                && w.sees(w.see(m, r.items[*i as usize].vis), from)
            {
                out.all.push(It { file: inst.file, ix: *i });
            }
        }
        for u in &scope.uses {
            let us = &r.uses[*u as usize];
            if !w.sees(w.see(m, us.vis), from)
                || us.dim && self.line_of(inst.file, us).is_some_and(|l| w.there(inst.file, l) == Some(false))
            {
                continue;
            }
            let Some(end) = self.following(m, *u, || self.walk(m, &r.paths[us.path as usize], Ns::Type, true).end) else { continue };
            match end {
                End::Found(all) => {
                    for (res, _) in all {
                        match res {
                            Res::Item(i, _) if us.name.is_some() && matches!(w.item(i).what, What::Trait { .. }) => out.all.push(i),
                            Res::Mod(t) if us.name.is_none() => {
                                let t = self.traits_in(t, from, seen);
                                out.all.extend(&t.all);
                                out.unknown |= t.unknown;
                            }
                            _ => {}
                        }
                    }
                }
                End::Unknown | End::Doubt(_) => out.unknown |= self.may_be_trait(m, *u),
                _ => {}
            }
        }
        // A macro may declare a trait as well.
        out.unknown |= !scope.makers.is_empty()
            && scope.makers.iter().any(|x| {
                let x = &r.makers[*x as usize];
                let last = r.paths[x.path as usize].segs.last().map_or(0, |s| s.name);
                let known = self.macro_named(m, last);
                known.is_empty()
                    || known.iter().any(|k| matches!(&w.item(*k).what, What::Macro { words, .. } if words.contains(&name("trait"))))
            });
        seen.pop();
        let out = Rc::new(out);
        if first {
            self.in_mod.borrow_mut().insert(m, out.clone());
        }
        out
    }

    /// A function or a macro is no trait; something from an unknown crate may be.
    pub fn may_be_trait(&self, m: ModId, u: Ix) -> bool {
        let r = self.w.rs(self.w.inst(m).file);
        let us = &r.uses[u as usize];
        let p = &r.paths[us.path as usize];
        matches!(self.walk(m, p, Ns::Type, true).end, End::Unknown | End::Doubt(_))
            && !(us.name.is_some() && [Ns::Value, Ns::Macro].iter().any(|ns| matches!(self.walk(m, p, *ns, true).end, End::Found(_))))
    }
}

fn format_key(r: &Res) -> (u8, u32, u32, u32) {
    match *r {
        Res::Mod(m) => (0, m, 0, 0),
        Res::Item(i, _) => (1, i.file, i.ix, 0),
        Res::Variant(i, v, _) => (2, i.file, i.ix, v),
        Res::Prim(p) => (3, matches!(p, Prim::Bool) as u32, 0, 0),
    }
}

/// The smaller of two places something is seen in.
fn narrower(w: &World, a: See, b: See) -> See {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(x), Some(y)) => Some(if w.sees(Some(y), x) { x } else { y }),
    }
}
