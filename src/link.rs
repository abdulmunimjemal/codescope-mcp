//! Cross-file resolution: which definition does each reference mean?
//!
//! A reference is *proven* when scopes, imports and types lead to a definition.
//! When the receiver of `x.name` cannot be typed, the reference is *possible*:
//! it is reported as such, never silently dropped and never presented as fact.
//!
//! Type values are hash-consed in an arena: equal values have one address, so
//! comparing is a pointer check and every evaluation can be remembered.

use crate::facts::{name as nm, *};
use bumpalo::Bump;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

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
    pub facts: Arc<FileFacts>,
    pub dests: FxHashMap<Str, Dest>,
    /// The module that says what JSX tags take, if this file has any.
    pub jsx: Option<Str>,
    /// Imports of files of this project that are not there, and where they would be.
    pub lost: Vec<(Str, std::path::PathBuf)>,
    /// Imports of a package that is not here, not installed and not asked for.
    pub nowhere: Vec<Str>,
    /// What a build tool imports into it unasked.
    pub auto: Option<Arc<crate::auto::Auto>>,
}

#[derive(Debug, Clone, Copy)]
pub struct Edge {
    pub file: u32,
    pub rf: u32,
    pub to: Gid,
}

/// A value in `file` lacks `member`, which its place there requires.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Lack {
    pub file: u32,
    pub line: u32,
    pub member: Gid,
    /// The class or type of the value, unless it is a literal.
    pub by: Option<Gid>,
    /// It has one of that name, called differently.
    pub differs: bool,
    /// Python: where an object of the class is made, which fails. The place above is the class.
    pub made: Option<(u32, u32)>,
}

#[derive(Default)]
pub struct Links {
    pub edges: Vec<Edge>,
    /// `x.name` with an untypable receiver: (file, ref).
    pub possible: Vec<(u32, u32)>,
    /// References to a member that their fully known type does not have.
    pub absent: Vec<(u32, u32)>,
    /// Names on their own that nothing declares or imports, in languages of [`crate::nom`].
    pub undeclared: Vec<(u32, u32)>,
    /// C++: names that nothing here declares, where a header from outside that is not known might. It
    /// does not if the file had no such name before: those with one are `loose`.
    pub apart: Vec<(u32, u32)>,
    pub loose: Vec<u32>,
    /// The same for a type that also gets attributes while it runs.
    pub doubtful: Vec<(u32, u32)>,
    /// Definitions said (on this line) to replace one of a base type, where none has it.
    pub strays: Vec<(Gid, u32)>,
    /// Private, and said to override something, which C# does not allow.
    pub shut: Vec<(Gid, u32)>,
    /// Python: calls that do not fit what they call, and why.
    pub misfits: Vec<Misfit>,
    /// C#: calls that fit nothing of ours by that name, where something unknown may fit.
    pub doubts: Vec<Misfit>,
    /// C#: names, and functions added to a type, that the .NET library gives.
    pub given: Vec<(u32, u32)>,
    /// Keys of object literals that their type does not have, where no other key says that
    /// it is meant for that type.
    pub alone: Vec<(u32, u32)>,
    /// References to a member that one half of a union does not have.
    pub partial: Vec<(u32, u32)>,
    /// Calls of what may be ours or something from outside.
    pub mixed: Vec<(u32, u32)>,
    /// Calls on a value that is one of several of ours: they have to fit each of them.
    pub either: Vec<(u32, u32)>,
    /// Members of a project class that only its base class from outside could supply.
    pub inherited: Vec<(u32, u32)>,
    /// Python: of those, the ones that some class made from that class does have.
    pub varied: Vec<(u32, u32)>,
    /// Django: names of fields, given to a query or to the class.
    pub asked: Vec<(u32, u32)>,
    /// Values without a member that is required where they go.
    pub lacking: Vec<Lack>,
    /// TypeScript: uses of what is private, protected or abstract where that is not allowed.
    pub closed: Vec<((u32, u32), Gid)>,
    /// Python: the same of classes that nothing here makes an object of or a class from.
    pub unmade: Vec<Lack>,
    /// Python: classes that have all that the abstract classes they are based on ask for.
    pub complete: FxHashSet<Gid>,
    /// Python: classes that another one is based on.
    based_on: FxHashSet<Gid>,
    /// member -> the same member on a base class or interface.
    pub overrides: Vec<(Gid, Gid)>,
    /// Members that code outside the project may call: they replace one of a library's class.
    pub outward: FxHashSet<Gid>,
    /// Go: stand-in for a type -> the type.
    pub parts: FxHashMap<Gid, Gid>,
    /// C: declarations that do not agree: file, line, and what is wrong.
    pub odd: Vec<(u32, u32, String)>,
    /// C: functions declared and used, but nowhere defined.
    pub orphans: Vec<Gid>,
    /// References whose evaluation hit a safety limit.
    pub limited: u32,
    /// Files this engine broke down on, a bug of its own.
    pub failed: Vec<u32>,
}

/// Declarations that reach code without an import, and merged interfaces.
#[derive(Default)]
struct Ambient {
    /// pytest fixtures by name.
    fixtures: FxHashMap<Name, Vec<Gid>>,
    /// Python: (package, name) -> the module of that name in it.
    submodules: FxHashMap<(u32, Name), u32>,
    globals: FxHashMap<Name, Vec<Gid>>,
    /// What the compiler's own declarations and types packages say is there everywhere.
    lib: FxHashMap<Name, Vec<Gid>>,
    /// The declaration that stands for one in `adds`, for those in `lib`.
    first: FxHashMap<Gid, Gid>,
    /// Nothing that declares globals is missing.
    /// Platform types something that is not installed may add to.
    added_to: FxHashSet<Gid>,
    /// `ArrayConstructor`, `Console`: more is declared of these too, but only `CORE_MORE`.
    core: FxHashSet<Gid>,
    /// Outside files -> the global namespaces they add to.
    spaces: FxHashMap<u32, Vec<Name>>,
    /// `declare module "x"` for a module outside the project.
    modules: FxHashMap<(Str, Name), Vec<Gid>>,
    /// Interface -> the declarations elsewhere that add to it.
    adds: FxHashMap<Gid, Vec<Gid>>,
    /// Declarations that add to something defined outside the project.
    outside: FxHashSet<Gid>,
    /// Members those add, by name.
    outside_members: FxHashSet<Name>,
    /// Every member name in the declarations of TypeScript packages.
    far_members: FxHashSet<Name>,
    /// Python: attributes set or asked for from outside a class.
    stored: FxHashSet<Name>,
    /// Python: class -> the members of every class that is a kind of it, and of what
    /// else those are based on.
    kin: FxHashMap<Gid, FxHashSet<Name>>,
    /// Python: class -> what some class made from it and others has from those others.
    beside: FxHashMap<Gid, FxHashSet<Name>>,
    /// Every member name of every type and object here.
    members: FxHashSet<Name>,
    go: go::Packages,
    django: Option<django::Django>,
    /// `Error` of Go's `error`.
    go_error: Option<Gid>,
    /// How many files are the project's own.
    own: usize,
}

/// What JavaScript's own types and globals offer.
struct Lib {
    members: FxHashMap<Std, FxHashSet<Name>>,
    statics: FxHashMap<Name, FxHashSet<Name>>,
}

/// Python: names in each standard module, and under `.str`, `.list`, `.map`, `.enum`
/// and `.error` the attributes of built-in types. Written by `bench/py-members.py`.
static PY_STD: std::sync::LazyLock<FxHashMap<Name, FxHashSet<Name>>> = std::sync::LazyLock::new(|| {
    let lines = include_str!("py_std.txt").lines();
    lines
        .map(|l| {
            let mut w = l.split(' ');
            (nm(w.next().unwrap_or("")), w.map(nm).collect())
        })
        .collect()
});

/// Python: `module.Class` -> what it has in fact, though the description of the library
/// says nothing of it. Written by `bench/py-unsaid.py`.
static PY_UNSAID: std::sync::LazyLock<FxHashMap<&str, FxHashSet<Name>>> = std::sync::LazyLock::new(|| {
    let lines = include_str!("py_unsaid.txt").lines();
    lines.filter_map(|l| l.split_once(' ')).map(|(c, names)| (c, names.split(' ').map(nm).collect())).collect()
});

/// `(os, path, os.path)`: the standard modules inside standard modules.
static PY_PARTS: std::sync::LazyLock<Vec<(&str, Name, &str)>> = std::sync::LazyLock::new(|| {
    let whole = include_str!("py_std.txt").lines().filter_map(|l| l.split(' ').next());
    whole.filter_map(|m| m.rsplit_once('.').filter(|(up, _)| !up.is_empty()).map(|(up, n)| (up, nm(n), m))).collect()
});

/// Python: is `name` not in standard module `spec`? `false` when the module is not known.
pub fn std_lacks(spec: &str, name: Name) -> bool {
    match PY_STD.get(&nm(spec)) {
        Some(m) => name != WHOLE && !m.contains(&name),
        // `import os.nothing`
        None => name == WHOLE && spec.rsplit_once('.').is_some_and(|(up, _)| PY_STD.contains_key(&nm(up))),
    }
}

static LIB: std::sync::LazyLock<Lib> = std::sync::LazyLock::new(|| {
    let mut lib = Lib { members: FxHashMap::default(), statics: FxHashMap::default() };
    for l in include_str!("lib_members.txt").lines() {
        let mut w = l.split(' ');
        let head = w.next().unwrap_or("");
        let names = w.map(nm).collect();
        if let Some(g) = head.strip_prefix("s_") {
            // These get additions from the runtime.
            if !matches!(g, "Error" | "Symbol" | "Atomics" | "Intl" | "URL" | "RegExp") {
                lib.statics.insert(nm(g), names);
            }
        } else if let Some(s) = head.strip_prefix("i_") {
            let s = match s {
                "Array" => Std::Array,
                "Tuple" => Std::Tuple,
                "Str" => Std::Str,
                "Map" => Std::Map,
                "Set" => Std::Set,
                _ => Std::Promise,
            };
            lib.members.insert(s, names);
        }
    }
    // Iterators and matches are followed as arrays; `string | number` as a string.
    let more = |l: &mut FxHashSet<Name>, w: &str| l.extend(w.split(' ').map(nm));
    for s in [Std::Array, Std::Tuple] {
        more(lib.members.entry(s).or_default(), "next return throw value done toArray drop take groups index input indices");
    }
    more(lib.members.entry(Std::Str).or_default(), "toFixed toPrecision toExponential description");
    lib
});

/// Types whose workings are written out here, rather than read from declarations.
fn is_followed(n: Name) -> bool {
    matches!(
        n,
        G_ARRAY
            | G_READONLY_ARRAY
            | G_ITERABLE
            | G_ASYNC_ITERABLE
            | G_ITERATOR
            | G_ASYNC_ITERATOR
            | G_GENERATOR
            | G_ASYNC_GENERATOR
            | G_ITERABLE_ITERATOR
            | G_ASYNC_ITERABLE_ITERATOR
            | G_ARRAY_LIKE
            | G_MAP
            | G_READONLY_MAP
            | G_WEAK_MAP
            | G_SET
            | G_READONLY_SET
            | G_WEAK_SET
            | G_PROMISE
            | G_PROMISE_LIKE
            | G_PROXY
    )
}

fn ambient(files: &[File], own: usize, complete: bool) -> Ambient {
    let arena = Bump::new();
    let empty = Ambient::default();
    let ev = Eval::new(files, &empty, &arena);
    let mut out = Ambient { own, ..Ambient::default() };
    for (i, f) in files.iter().enumerate() {
        for (spec, def) in &f.facts.ambient {
            let g = Gid { file: i as u32, def: *def };
            let name = nm(&f.facts.defs[*def as usize].name);
            match spec {
                None if i >= own => {
                    out.lib.entry(name).or_default().push(g);
                    if f.facts.defs[*def as usize].kind == Kind::Namespace {
                        out.spaces.entry(i as u32).or_default().push(name);
                    }
                }
                None => {
                    out.globals.entry(name).or_default().push(g);
                    // `declare global { interface Window {} }` adds to the real one.
                    if f.facts.defs[*def as usize].kind == Kind::Interface {
                        out.outside.insert(g);
                    }
                }
                Some(s) => match ev.dest(i as u32, s) {
                    Dest::File(d) => {
                        let to = ev.export_defs(d, name);
                        if to.is_empty() {
                            out.modules.entry((s.clone(), name)).or_default().push(g);
                        }
                        if let [t] = to[..]
                            && t != g
                            && f.facts.defs[*def as usize].kind == Kind::Interface
                        {
                            out.first.insert(g, t);
                        }
                        for t in to {
                            out.adds.entry(t).or_default().push(g);
                        }
                    }
                    d => {
                        out.modules.entry((s.clone(), name)).or_default().push(g);
                        if d == Dest::External || f.facts.is_module {
                            out.outside.insert(g);
                        }
                    }
                },
            }
        }
    }
    // `class A` and `interface A` side by side, or the same interface twice, are one.
    for (i, f) in files.iter().enumerate().filter(|(_, f)| !f.facts.py && !f.facts.go) {
        for s in f.facts.syms.iter().filter(|s| s.defs.len() > 1) {
            let kind = |d: &u32| f.facts.defs[*d as usize].kind;
            let gid = |d: u32| Gid { file: i as u32, def: d };
            let class = s.defs.iter().copied().find(|d| kind(d) == Kind::Class);
            let Some(first) = class.or_else(|| s.defs.iter().copied().find(|d| kind(d) == Kind::Interface)) else { continue };
            for d in s.defs.iter().copied().filter(|d| *d != first && kind(d) == Kind::Interface) {
                out.first.insert(gid(d), gid(first));
                out.adds.entry(gid(first)).or_default().push(gid(d));
            }
        }
    }
    // The same inside a global namespace: `Intl.NumberFormat` is declared in many files.
    for (name, ds) in &out.lib {
        let mut one: FxHashMap<Name, Gid> = FxHashMap::default();
        let ours = out.globals.get(name).into_iter().flatten();
        for g in ds.iter().chain(ours).filter(|g| files[g.file as usize].facts.defs[g.def as usize].kind == Kind::Namespace) {
            let facts = &files[g.file as usize].facts;
            let Some(s) = facts.defs[g.def as usize].shape else { continue };
            for m in &facts.shapes[s as usize].members {
                let Some(d) = m.def.filter(|d| facts.defs[*d as usize].kind == Kind::Interface) else { continue };
                let me = Gid { file: g.file, def: d };
                let me = out.first.get(&me).copied().unwrap_or(me);
                let first = *one.entry(m.name).or_insert(me);
                if first != me && out.first.insert(me, first).is_none() {
                    let own = out.adds.remove(&me).unwrap_or_default();
                    out.first.extend(own.iter().map(|g| (*g, first)));
                    let to = out.adds.entry(first).or_default();
                    to.push(me);
                    to.extend(own);
                }
            }
        }
    }
    // An interface declared several times is one: the first stands for all.
    let is_interface = |g: &Gid| files[g.file as usize].facts.defs[g.def as usize].kind == Kind::Interface;
    for (name, ds) in &mut out.lib {
        // Of several `declare var x`, all have to say the same.
        let mut vars = 0;
        ds.retain(|g| {
            vars += (files[g.file as usize].facts.defs[g.def as usize].kind == Kind::Variable) as u32;
            vars < 2 || files[g.file as usize].facts.defs[g.def as usize].kind != Kind::Variable
        });
        let Some(first) = ds.iter().copied().find(is_interface) else { continue };
        let more: Vec<Gid> = ds.extract_if(.., |g| *g != first && is_interface(g)).collect();
        for g in more {
            if out.first.insert(g, first).is_none() {
                let own = out.adds.remove(&g).unwrap_or_default();
                out.first.extend(own.iter().map(|g| (*g, first)));
                let to = out.adds.entry(first).or_default();
                to.push(g);
                to.extend(own);
            }
        }
        if let Some(ours) = out.globals.get_mut(name)
            && !is_followed(*name)
        {
            for g in ours.extract_if(.., |g| is_interface(g)) {
                out.outside.remove(&g);
                out.adds.entry(first).or_default().push(g);
            }
            if ours.is_empty() {
                out.globals.remove(name);
            }
        }
    }
    if !complete {
        let is_lib = |g: &Gid| files[g.file as usize].path.rsplit('/').next().is_some_and(|n| n.starts_with("lib."));
        let shared = |g: &&Gid| is_lib(g) && is_shared(&files[g.file as usize].facts.defs[g.def as usize].name);
        let (core, open) =
            out.lib.values().flatten().filter(shared).partition(|g| is_core(&files[g.file as usize].facts.defs[g.def as usize].name));
        (out.core, out.added_to) = (core, open);
    }
    if files[..own].iter().any(|f| !f.facts.py && !f.facts.go) {
        let far = files[own..].par_iter().filter(|f| !f.facts.py && !f.facts.go);
        out.far_members = far
            .fold(FxHashSet::default, |mut all: FxHashSet<Name>, f| {
                all.extend(f.facts.shapes.iter().flat_map(|s| s.members.iter().map(|m| m.name)));
                all
            })
            .reduce(FxHashSet::default, |a, b| {
                if a.len() > b.len() { a.into_iter().chain(b).collect() } else { b.into_iter().chain(a).collect() }
            });
    }
    for g in &out.outside {
        let facts = &files[g.file as usize].facts;
        if let Some(s) = facts.defs[g.def as usize].shape {
            out.outside_members.extend(facts.shapes[s as usize].members.iter().map(|m| m.name));
        }
    }
    for (i, f) in files.iter().enumerate() {
        for (n, def) in &f.facts.fixtures {
            out.fixtures.entry(*n).or_default().push(Gid { file: i as u32, def: *def });
        }
    }
    out.submodules = crate::pyimport::Modules::submodules(files);
    out.go = go::packages(files, &mut out.adds);
    let builtin = files.iter().enumerate().skip(own).find(|(_, f)| f.facts.go && &*f.facts.package == "builtin");
    out.go_error = builtin.and_then(|(i, f)| {
        let def = f.facts.defs.iter().position(|d| d.kind == Kind::Method && &*d.name == "Error")?;
        Some(Gid { file: i as u32, def: def as u32 })
    });
    for f in &files[..own] {
        out.stored.extend(&f.facts.stored);
        out.members.extend(f.facts.shapes.iter().flat_map(|s| s.members.iter().map(|m| m.name)));
    }
    if files[..own].iter().any(|f| f.facts.py) {
        django::find(files, own, &mut out);
        (out.kin, out.beside) = kin(files, own, &out);
    }
    out
}

type Names = FxHashMap<Gid, FxHashSet<Name>>;

/// Stands among those names where some of them come from a class nobody has read.
const ANYTHING: Name = nm("*");

fn kin(files: &[File], own: usize, amb: &Ambient) -> (Names, Names) {
    let arena = Bump::new();
    let mut ev = Eval::new(files, amb, &arena);
    let (mut out, mut beside) = (Names::default(), Names::default());
    for (i, f) in files[..own].iter().enumerate().filter(|(_, f)| f.facts.py) {
        for (def, d) in f.facts.defs.iter().enumerate() {
            if d.kind != Kind::Class || d.bases.is_empty() {
                continue;
            }
            ev.start();
            let v = ev.inst(Gid { file: i as u32, def: def as u32 }, &[]);
            let order = ev.order(v, 0);
            let line: Vec<Gid> = order.iter().filter_map(|v| if let N::Inst(g, _) = *v.0 { Some(g) } else { None }).collect();
            // Nobody knows all that such a class has.
            let open = line.len() < order.len() || line.iter().any(|g| ev.is_sketch(*g));
            let shape = |g: &Gid| ev.def(*g).shape.map(|s| &files[g.file as usize].facts.shapes[s as usize]);
            let of = |g: &Gid| shape(g).into_iter().flat_map(|s| s.members.iter().map(|m| m.name)).collect::<Vec<Name>>();
            let names: Vec<Vec<Name>> = line.iter().map(of).collect();
            let mixed = line.iter().any(|g| ev.def(*g).bases.len() > 1);
            for (k, g) in line.iter().enumerate().skip(1) {
                let to = out.entry(*g).or_default();
                to.extend(names.iter().flatten());
                if open {
                    to.insert(ANYTHING);
                }
                if mixed {
                    beside.entry(*g).or_default().extend(names[k + 1..].iter().flatten());
                }
            }
        }
    }
    (out, beside)
}

/// Bytes of values that a thread remembers before it starts afresh.
const KEPT: usize = 2 << 20;

/// References of one file that a thread takes at a time.
const PART: usize = 600;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    /// What the references of this range point at.
    Refs(usize, usize),
    /// Do the values and classes of the file fit?
    Shapes,
}

/// What the types of Node, Bun and others add to the types of the language itself.
const CORE_MORE: [&str; 12] = [
    "captureStackTrace",
    "prepareStackTrace",
    "stackTraceLimit",
    "Console",
    "profile",
    "profileEnd",
    "timeStamp",
    "context",
    "write",
    "allKeyed",
    "allSettledKeyed",
    // rxjs
    "observable",
];

/// `Array`, `Object`, `console`: the same wherever the code runs, save for `CORE_MORE`.
fn is_core(name: &str) -> bool {
    const ALL: &str = " Array Object Promise Number Date String Symbol Boolean RegExp Map Set WeakMap WeakSet BigInt Proxy Error ";
    name == "Console" || name.strip_suffix("Constructor").is_some_and(|n| ALL.contains(&format!(" {n} ")))
}

/// Platform types that Node, Bun, Deno, Workers or a bundler declare more of.
fn is_shared(name: &str) -> bool {
    const PARTS: [&str; 5] = ["Constructor", "Stream", "Iterat", "Worker", "Cache"];
    const ALL: &str = " AbortController AbortSignal Blob Body BroadcastChannel Console Crypto CryptoKey CustomEvent DOMException Document Element ErrorEvent Error Event EventSource EventTarget File FormData Function Headers ImportAttributes ImportMeta ImportMetaEnv Location MessageChannel MessageEvent MessagePort Navigator Performance PerformanceEntry Request RequestInit Response ResponseInit Storage SubtleCrypto Text TextDecoder TextEncoder URL URLSearchParams WebSocket Window WindowOrWorkerGlobalScope ";
    PARTS.iter().any(|p| name.contains(p)) || ALL.contains(&format!(" {name} "))
}

/// Links the first `own` files; the others are only there to be used.
pub fn link(files: &[File], own: usize, complete: bool) -> Links {
    let amb = &ambient(files, own, complete);
    // Big files first and in parts, so no thread is left holding one at the end.
    let mut order: Vec<(u32, Part)> = vec![];
    let apart = |f: &FileFacts| f.nom.is_some() || f.php.is_some() || f.c.is_some() || f.rust.is_some() || f.plain.is_some();
    for f in (0..own as u32).filter(|f| !apart(&files[*f as usize].facts)) {
        let n = files[f as usize].facts.refs.len();
        order.extend((0..n.div_ceil(PART)).map(|i| (f, Part::Refs(i * PART, n.min((i + 1) * PART)))));
        order.push((f, Part::Shapes));
    }
    order.sort_by_key(|(f, p)| std::cmp::Reverse((files[*f as usize].facts.refs.len(), *p)));
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(own.max(1));
    let parts: Vec<Links> = std::thread::scope(|s| {
        let work = || {
            let mut out = Links::default();
            let mut arena = Bump::new();
            let floor = here().saturating_sub(STACK - (4 << 20));
            let mut ev = Eval { floor, ..Eval::new(files, amb, &arena) };
            while let Some(&(f, part)) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
                // What is remembered is for speed only; on a big project it is too much to keep.
                if arena.allocated_bytes() > KEPT {
                    drop(ev);
                    arena = Bump::new();
                    ev = Eval { floor, ..Eval::new(files, amb, &arena) };
                }
                // A mistake in here must cost one file, not the answer.
                let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| ev.link_part(f, part, &mut out)));
                if done.is_err() {
                    out.failed.push(f);
                    ev = Eval { floor, ..Eval::new(files, amb, &arena) };
                }
            }
            out
        };
        let hs: Vec<_> =
            (0..threads).map(|_| std::thread::Builder::new().stack_size(STACK).spawn_scoped(s, work).expect("spawn")).collect();
        hs.into_iter().map(|h| h.join().expect("linker thread")).collect()
    });
    let mut out = Links::default();
    for p in parts {
        for e in p.edges {
            // `declare module "lib" { interface X {..} }` here is part of the `X` there.
            let added = if (e.to.file as usize) < own { None } else { amb.adds.get(&e.to) };
            out.edges.extend(added.into_iter().flatten().filter(|g| (g.file as usize) < own).map(|&to| Edge { to, ..e }));
            if (e.to.file as usize) < own {
                out.edges.push(e);
            }
        }
        out.possible.extend(p.possible);
        out.absent.extend(p.absent);
        out.doubtful.extend(p.doubtful);
        out.misfits.extend(p.misfits);
        out.partial.extend(p.partial);
        out.alone.extend(p.alone);
        out.mixed.extend(p.mixed);
        out.either.extend(p.either);
        out.inherited.extend(p.inherited);
        out.varied.extend(p.varied);
        out.asked.extend(p.asked);
        out.lacking.extend(p.lacking);
        out.unmade.extend(p.unmade);
        out.complete.extend(p.complete);
        out.based_on.extend(p.based_on);
        out.outward.extend(p.outward);
        for o in p.overrides {
            if (o.1.file as usize) < own {
                out.overrides.push(o);
            } else {
                out.outward.insert(o.0);
            }
        }
        out.limited += p.limited;
        out.failed.extend(p.failed);
    }
    go::implementations(files, own, amb, &mut out);
    crate::nom::link::link(files, own, &mut out);
    crate::php::link::link(files, own, &mut out);
    crate::c::link::link(files, own, &mut out);
    crate::rust::link::link(files, own, &mut out);
    crate::plain::link(files, own, &mut out);
    for (t, ps) in amb.adds.iter().filter(|(t, _)| (t.file as usize) < own && files[t.file as usize].facts.go) {
        out.parts.extend(ps.iter().map(|p| (*p, *t)));
    }
    out.edges.sort_unstable_by_key(|e| (e.to, e.file, e.rf));
    out.edges.dedup_by_key(|e| (e.to, e.file, e.rf));
    out.possible.sort_unstable();
    out.absent.sort_unstable();
    out.undeclared.sort_unstable();
    out.apart.sort_unstable();
    out.loose.sort_unstable();
    out.loose.dedup();
    out.doubtful.sort_unstable();
    out.misfits.sort_unstable();
    out.doubts.sort_unstable();
    out.given.sort_unstable();
    out.partial.sort_unstable();
    out.alone.sort_unstable();
    out.mixed.sort_unstable();
    out.either.sort_unstable();
    out.inherited.sort_unstable();
    out.varied.sort_unstable();
    out.asked.sort_unstable();
    abstracts::sort_out(files, &mut out);
    out.lacking.sort_unstable();
    out.closed = closed::uses(files, &out.edges);
    out.overrides.sort_unstable();
    out.overrides.dedup();
    out
}

/// Can `name` be imported from file `f`?
pub fn exports(files: &[File], f: u32, name: Name) -> bool {
    let (empty, arena) = (Ambient::default(), Bump::new());
    let mut ev = Eval::new(files, &empty, &arena);
    // `export = React`, a namespace: what is in it can be imported by name.
    let whole = match ev.export(f, MODULE_EXPORTS) {
        Exported::Missing => false,
        Exported::Defs(ds) if name != DEFAULT && !ev.on_function(name) => {
            let space = ds.iter().find(|g| ev.def(**g).kind == Kind::Namespace);
            space.and_then(|g| ev.space_keys(*g)).is_none_or(|k| k.contains(&name))
        }
        // `module.exports = { load, save }`
        Exported::Ex(d, e) if name != DEFAULT && is_script(&files[d as usize].path) && !files[d as usize].facts.py => {
            let facts = &files[d as usize].facts;
            let Ex::Obj(s) = facts.exs[e as usize] else { return true };
            let shape = &facts.shapes[s as usize];
            !shape.spreads.is_empty() || shape.members.iter().any(|m| m.name == name) || shape.open || shape.index.is_some()
        }
        _ => true,
    };
    // `export default x`, where `x` comes round to this again.
    let said = |e: &(Name, Export)| e.0 == name && matches!(e.1, Export::Ex(_) | Export::Def(_));
    !matches!(ev.export(f, name), Exported::Missing)
        || !files[f as usize].facts.py && files[f as usize].facts.exports.iter().any(said)
        || whole
        || is_script(&files[f as usize].path)
            && files[f as usize].facts.exports.is_empty()
            && files[f as usize].facts.stars.is_empty()
            && (files[f as usize].facts.py || gives_somehow(&files[f as usize].facts))
}

/// Plain JavaScript that exports nothing by name: may it in some way that is not followed?
fn gives_somehow(f: &FileFacts) -> bool {
    f.unchecked
        || !f.is_module
            && f.exs
                .iter()
                .any(|e| matches!(e, Ex::Global(n) if matches!(*n, MODULE | EXPORTS) || *n == name("define")) || matches!(e, Ex::This(_)))
}

/// TypeScript: is it certain that module `f` does not export `name`? What a module
/// lists is exported, even if where it comes from cannot be followed.
pub fn lacks(files: &[File], own: usize, f: u32, name: Name) -> bool {
    fn listed(files: &[File], own: usize, f: u32, name: Name, seen: &mut Vec<(u32, Name)>) -> bool {
        if seen.contains(&(f, name)) {
            return false;
        }
        seen.push((f, name));
        let file = &files[f as usize];
        let mine = (f as usize) < own;
        let mut on = |spec: &Str, name: Name| match file.dests.get(spec) {
            Some(Dest::File(d)) => listed(files, own, *d, name, seen),
            Some(Dest::External) => true,
            _ => !mine,
        };
        if let Some((_, e)) = file.facts.exports.iter().find(|e| e.0 == name) {
            return !mine
                || match e {
                    Export::From(s, n) => on(s, *n),
                    Export::Sym(s) => match &file.facts.syms[*s as usize].src {
                        SymSrc::Import(s, ImportName::Named(n)) => on(s, *n),
                        _ => false,
                    },
                    _ => false,
                };
        }
        name != DEFAULT && file.facts.stars.iter().any(|s| on(s, name))
    }
    !exports(files, f, name) && !listed(files, own, f, name, &mut vec![])
}

/// What the engine believes about every reference on a line. For debugging.
pub fn explain(files: &[File], own: usize, complete: bool, path: &str, line: u32) -> String {
    use std::fmt::Write;
    let (amb, arena) = (ambient(files, own, complete), Bump::new());
    let mut ev = Eval::new(files, &amb, &arena);
    let mut out = String::new();
    let Some(f) = files.iter().position(|f| f.path == path) else {
        return format!("no file {path}");
    };
    let facts = &files[f].facts;
    if facts.c.is_some() {
        return crate::c::link::explain(files, own, f as u32, line);
    }
    if facts.nom.is_some() {
        return crate::nom::link::explain(files, own, f as u32, line);
    }
    if facts.php.is_some() {
        return crate::php::link::explain(files, own, f as u32, line);
    }
    if facts.rust.is_some() {
        return crate::rust::link::explain(files, own, f as u32, line);
    }
    (ev.py, ev.go) = (facts.py, facts.go);
    for r in facts.refs.iter().filter(|r| r.line == line) {
        ev.start();
        let (defs, unknown) = ev.resolve(f as u32, r.target);
        let at: Vec<_> = defs.iter().map(|g| (ev.files[g.file as usize].path.as_str(), ev.def(*g).line, &*ev.def(*g).name)).collect();
        let _ = write!(out, "{:?} @{} unknown={unknown} {at:?}", r.kind, r.pos);
        if let Target::Key(s, _) = r.target
            && let Some(c) = facts.shapes[s as usize].ctx
        {
            let v = ev.expected(f as u32, c);
            let _ =
                write!(out, "\n    wanted by {:?} = {}", facts.ctxs[c as usize], format!("{v:?}").chars().take(1500).collect::<String>());
        }
        if let Target::Ex(e) = r.target
            && let Ex::Member(o, _) = facts.exs[e as usize]
        {
            let v = ev.ex(f as u32, o);
            let mut s = format!("{v:?}");
            while let Some((a, b)) = s.split_once("Gid { file: ")
                && let Some((x, c)) = b.split_once(" }")
                && let Some((i, d)) = x.split_once(", def: ")
                && let (Ok(i), Ok(d)) = (i.parse::<usize>(), d.parse::<usize>())
            {
                s = format!("{a}<{} in {}>{c}", files[i].facts.defs[d].name, files[i].path);
            }
            let _ = write!(out, "\n    on {:?}\n    = {}", facts.exs[o as usize], s.chars().take(700).collect::<String>());
            if let Some(w) = ev.not_closed(v, 0) {
                let _ = write!(out, "\n    open: {w}");
            }
            if defs.is_empty() {
                ev.start();
                let absent = ev.is_absent(f as u32, r);
                let (l, t, n) = (ev.limited, ev.tainted, ev.is_narrowed(f as u32, o));
                let _ = write!(out, "\n    absent={absent} limited={l} tainted={t} narrowed={n} unchecked={}", facts.unchecked);
            }
        }
        out.push('\n');
    }
    // The contexts of functions written on the line, outermost last.
    for (i, func) in facts.funcs.iter().enumerate() {
        let mut c = func.ctx;
        while let Some(cx) = c {
            if i as u32 == u32::MAX {
                break;
            }
            ev.start();
            let v = ev.expected(f as u32, cx);
            let s = format!("{v:?}");
            if std::env::var("FN").is_ok_and(|n| n == i.to_string()) {
                let _ = writeln!(out, "fn {i} {:?} = {}", facts.ctxs[cx as usize], s.chars().take(900).collect::<String>());
            }
            c = match facts.ctxs[cx as usize] {
                Ctx::Elem(u) => Some(u),
                Ctx::Prop(s, _) => facts.shapes[s as usize].ctx,
                Ctx::Ret(f) => facts.funcs[f as usize].ctx,
                _ => None,
            };
        }
    }
    out
}

// ── Python calls ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Misfit {
    pub at: (u32, u32),
    pub to: Gid,
    pub why: String,
    /// The line of the wrong argument.
    pub line: Option<u32>,
}

type Why = (String, Option<u32>);

/// Why a call that passes `p` cannot go to something that takes `a`.
fn mismatch(a: &Accepts, p: &Passed, given_self: bool) -> Option<Why> {
    let quote = |v: Vec<&str>| v.iter().map(|n| format!("`{n}`")).collect::<Vec<_>>().join(", ");
    let mut by_place = p.by_place as usize;
    if given_self {
        // `Base.run(self, x)`
        if by_place == 0 {
            return None;
        }
        by_place -= 1;
    }
    let places: Vec<&PyParam> = a.params.iter().filter(|x| x.by_place).collect();
    if by_place > places.len() && !a.rest {
        let why = match places.len() {
            0 => format!("passes {by_place} by position, takes none"),
            n => format!("passes {by_place} by position, takes at most {n}"),
        };
        return Some((why, None));
    }
    let named = |n: &str| p.by_name.iter().find(|k| *k.0 == *n);
    if let Some(x) = places.iter().take(by_place).find(|x| x.by_name && named(&x.name).is_some()) {
        return Some((format!("gives `{}` twice", x.name), named(&x.name).map(|k| k.1)));
    }
    if !a.kwargs {
        let known = |k: &str| a.params.iter().any(|x| x.by_name && *x.name == *k);
        let extra: Vec<_> = p.by_name.iter().filter(|k| !known(&k.0)).collect();
        if let Some(first) = extra.first() {
            return Some((format!("passes {}, which it does not take", quote(extra.iter().map(|k| &*k.0).collect())), Some(first.1)));
        }
    }
    let mut place = 0;
    let mut missing = vec![];
    for x in &a.params {
        let filled = x.by_place && {
            place += 1;
            place <= by_place || p.star
        };
        if x.required && !filled && !p.stars && !(x.by_name && named(&x.name).is_some()) {
            missing.push(&*x.name);
        }
    }
    (!missing.is_empty()).then(|| (format!("does not pass {}", quote(missing)), None))
}

/// Python: does `p` give each parameter that lists its values one of them? `None`: it may.
fn says(a: &Accepts, p: &Passed) -> Option<bool> {
    let mut all = Some(true);
    let (by_place, by_name) = p.said.split_at((p.by_place as usize).min(p.said.len()));
    let places = a.params.iter().filter(|x| x.by_place).map(|x| Some(&x.only));
    let names = p.by_name.iter().map(|k| a.params.iter().find(|x| *x.name == *k.0).map(|x| &x.only));
    for (only, said) in places.zip(by_place).chain(names.zip(by_name)) {
        let Some(only) = only.filter(|o| !o.is_empty()) else { continue };
        all = both(all, said.map(|s| only.contains(&s)));
    }
    all
}

// ── Values ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Std {
    Array,
    Tuple,
    Map,
    Set,
    Promise,
    Record,
    Str,
}

/// What Python puts in every module.
static MODULE_ATTRS: std::sync::LazyLock<[Name; 8]> = std::sync::LazyLock::new(|| {
    ["__doc__", "__name__", "__file__", "__path__", "__package__", "__spec__", "__loader__", "__dict__"].map(nm)
});

/// What every Python object, class, function or module has.
const PY_OBJECT: &[&str] = &[
    "__abstractmethods__",
    "__all__",
    "__annotations__",
    "__bases__",
    "__base__",
    "__cached__",
    "__call__",
    "__class__",
    "__closure__",
    "__code__",
    "__dataclass_fields__",
    "__dataclass_params__",
    "__defaults__",
    "__delattr__",
    "__dict__",
    "__dir__",
    "__doc__",
    "__eq__",
    "__file__",
    "__format__",
    "__func__",
    "__ge__",
    "__getattribute__",
    "__getstate__",
    "__globals__",
    "__gt__",
    "__hash__",
    "__init__",
    "__init_subclass__",
    "__kwdefaults__",
    "__le__",
    "__loader__",
    "__lt__",
    "__match_args__",
    "__module__",
    "__mro__",
    "__name__",
    "__ne__",
    "__new__",
    "__orig_bases__",
    "__orig_class__",
    "__package__",
    "__parameters__",
    "__path__",
    "__post_init__",
    "__qualname__",
    "__reduce__",
    "__reduce_ex__",
    "__repr__",
    "__self__",
    "__setattr__",
    "__sizeof__",
    "__slots__",
    "__spec__",
    "__str__",
    "__subclasses__",
    "__subclasshook__",
    "__text_signature__",
    "__type_params__",
    "__version__",
    "__weakref__",
    "__wrapped__",
    "__enter__",
    "__exit__",
    "__aenter__",
    "__aexit__",
    "mro",
    "register",
];

/// Python: are all names of module `f` known, also those it takes over with `*`?
pub fn closed(files: &[File], f: u32, d: u32) -> bool {
    let file = &files[f as usize];
    d < 8
        && !file.facts.open
        && !file.facts.panicked
        && file.facts.parse_errors == 0
        && file.facts.stars.iter().all(|s| matches!(file.dests.get(s), Some(Dest::File(t)) if closed(files, *t, d + 1)))
}

/// Python: does this module, or one it takes everything from, make names as they are asked for?
pub fn makes_names(files: &[File], f: u32, d: u32) -> bool {
    let stars = || files[f as usize].facts.stars.iter().filter_map(|s| files[f as usize].dests.get(s));
    d < 8 && (exports(files, f, GETATTR) || stars().any(|t| matches!(t, Dest::File(t) if makes_names(files, *t, d + 1))))
}

/// Is this value the object a method was called on, or in a class method a new one
/// of the class it was called on: `return cls()`?
fn gives_this(f: &FileFacts, e: ExId) -> bool {
    let mut e = e;
    for _ in 0..4 {
        e = match &f.exs[e as usize] {
            Ex::This(ThisCtx::Inst(_)) => return true,
            Ex::Call(c, ..) => {
                return f.py && matches!(f.exs[*c as usize], Ex::This(ThisCtx::Static(_)));
            }
            Ex::Sym(s) if f.py => match f.syms[*s as usize].src {
                SymSrc::Init(e) => e,
                _ => return false,
            },
            _ => return false,
        };
    }
    false
}

/// Does this type mention `this`, itself or as an argument?
fn says_this(f: &FileFacts, t: TyId, d: u32) -> bool {
    d < 4
        && match &f.tys[t as usize] {
            Ty::This(ThisCtx::Inst(_)) => true,
            Ty::Sym(_, a) | Ty::Global(_, a) | Ty::Qual(_, _, a) | Ty::Union(a) | Ty::Inter(a) | Ty::Tuple(a) => {
                a.iter().any(|t| says_this(f, *t, d + 1))
            }
            Ty::Array(t) => says_this(f, *t, d + 1),
            Ty::Cond(t) => t.iter().any(|t| says_this(f, *t, d + 1)),
            _ => false,
        }
}

/// JavaScript, where any object may be given new members anywhere.
pub fn is_script(path: &str) -> bool {
    path.rsplit('.').next().is_some_and(|e| matches!(e, "js" | "jsx" | "mjs" | "cjs" | "py"))
}

/// What a value can be, as far as finding definitions is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum N<'a> {
    Unknown,
    /// Known to come from outside the project.
    Ext,
    Prim,
    Str,
    Lit(Name),
    Inst(Gid, &'a [V<'a>]),
    Static(Gid),
    Shape(u32, ShapeIx, Env<'a>),
    /// One signature.
    Fn(u32, FnIx, Env<'a>),
    /// A named function or method: all its signatures.
    Over(Gid, Env<'a>),
    /// `{ [K in C]: V }`, by its type id.
    Mapped(u32, TyId, Env<'a>),
    Module(u32),
    Std(Std, &'a [V<'a>]),
    StdFn(Std, Name, &'a [V<'a>]),
    /// `Object.values`, `Promise.all`, ...
    GlobalFn(Name, Name),
    Union(&'a [V<'a>]),
    Inter(&'a [V<'a>]),
    /// Everything on `.0` except the listed names.
    Omit(V<'a>, &'a [Name]),
    /// Python's `super()` inside this class.
    Super(Gid),
    /// Go's `error`.
    GoError,
}

#[derive(Debug, Clone, Copy)]
struct V<'a>(&'a N<'a>);

/// What a condition can turn out to be.
const CAN_HOLD: u8 = 1;
const CAN_FAIL: u8 = 2;
const UNCLEAR: u8 = 4;

impl PartialEq for V<'_> {
    fn eq(&self, o: &Self) -> bool {
        std::ptr::eq(self.0, o.0)
    }
}
impl Eq for V<'_> {}
impl Hash for V<'_> {
    fn hash<H: Hasher>(&self, h: &mut H) {
        (self.0 as *const N as usize).hash(h)
    }
}

/// Values of generic parameters in scope.
type Env<'a> = &'a [((u32, SymIx), V<'a>)];

/// Stands in an `Env` for the value a method was called on.
const THIS: (u32, SymIx) = (u32::MAX, 0);

#[derive(Clone, Copy)]
enum HitSrc<'a> {
    Member(u32, ShapeIx, usize, Env<'a>),
    Export(u32),
    Value(V<'a>),
}

#[derive(Default)]
struct Look<'a> {
    hits: Vec<(Vec<Gid>, HitSrc<'a>)>,
    values: Vec<V<'a>>,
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

#[derive(PartialEq, Eq, Hash, Clone, Copy)]
enum Key<'a> {
    Ex(u32, ExId),
    Ty(u32, TyId, Env<'a>),
    Member(V<'a>, Name),
    Ctx(u32, CtxIx),
}

/// What an entry in a class's order of lookup is: the class, or something from outside.
fn same_class(a: V, b: V) -> bool {
    match (a.0, b.0) {
        (N::Inst(a, _), N::Inst(b, _)) => a == b,
        _ => a == b,
    }
}

const MAX_DEPTH: u32 = 160;
/// Work allowed for one reference, and for a file before it gets much less.
const MAX_STEPS: u32 = 10_000;
/// Steps for one reference, counting the smallest.
const MAX_HOPS: u32 = 4_000_000;
/// Stack an evaluation may use on a thread that is not made for it.
const SMALL_ROOM: usize = 1 << 20;
/// The same on a thread that is.
const STACK: usize = 32 << 20;

/// About where the stack is now.
#[inline(always)]
fn here() -> usize {
    let x = 0u8;
    std::hint::black_box(&x) as *const u8 as usize
}
/// What is left for each reference once its file has taken this many steps: libraries that
/// compute with types would take a minute otherwise.
const LEFT: [(u64, u32); 3] = [(300_000, 300), (100_000, 2_000), (0, MAX_STEPS)];
/// How often a type alias may be inside itself: types that count do it a lot.
const MAX_NESTED: usize = 10;
/// Marks an object literal of which only some members count, see `Eval::upto`.
const UPTO: u32 = u32::MAX - 7;

struct Eval<'g, 'a> {
    files: &'g [File],
    amb: &'g Ambient,
    arena: &'a Bump,
    interned: FxHashSet<&'a N<'a>>,
    /// Results that hold no matter where evaluation started.
    memo: FxHashMap<Key<'a>, V<'a>>,
    /// Results that depended on something still in progress. They are valid for
    /// the current reference only, which keeps answers independent of the order
    /// threads visit files in.
    local: FxHashMap<Key<'a>, Option<V<'a>>>,
    depth: u32,
    steps: u32,
    spent: u64,
    /// The lowest address the stack may reach.
    floor: usize,
    /// Steps of any kind for the reference at hand.
    hops: u32,
    tainted: bool,
    limited: bool,
    unknown: V<'a>,
    ext: V<'a>,
    prim: V<'a>,
    str: V<'a>,
    lib: &'static Lib,
    digits: FxHashMap<Name, usize>,
    /// The generic type aliases being worked out.
    nested: Vec<Gid>,
    /// A callback was to say what a type parameter is, and what it gives is not known.
    vague: bool,
    /// Callbacks from this member on do not say what type parameters are.
    upto: u32,
    /// `JSX.name` as each file sees it.
    jsx_memo: FxHashMap<(u32, Name), Option<V<'a>>>,
    /// Python: the classes a lookup goes through, in order.
    orders: FxHashMap<V<'a>, &'a [V<'a>]>,
    /// Is the file being linked Python?
    py: bool,
    go: bool,
    /// Count attributes that are only ever assigned from outside as missing.
    any_stored: bool,
    /// A class that gets attributes while it runs was on the way.
    opened: bool,
    /// No other key of the object literal at hand is known to its type.
    lone: bool,
    /// The reference at hand gives a Django field by name.
    asks: bool,
    on_py_object: FxHashSet<Name>,
    /// Members of `Object.prototype`.
    on_any_object: FxHashSet<Name>,
    /// How many type arguments the call says, for the next [`Self::pick_among`].
    told: usize,
    /// Python: where the call being worked out says what it passes.
    site: Option<(u32, u32)>,
    /// Methods of a JavaScript string: do they give a string?
    text_methods: FxHashMap<Name, bool>,
}

macro_rules! names {
    ($($id:ident = $s:expr;)*) => { $(const $id: Name = nm($s);)* };
}
names! {
    GO_STRING = "string"; GO_ANY = "any"; GO_ERROR = "error"; GO_ERROR_METHOD = "Error"; GO_TRUE = "true"; GO_FALSE = "false"; GO_NIL = "nil"; GO_IOTA = "iota"; INIT = "__init__"; DUNDER_NEW = "__new__"; GETATTR = "__getattr__"; GETATTRIBUTE = "__getattribute__"; DUNDER_GET = "__get__"; ITER = "__iter__"; AITER = "__aiter__"; NEXT = "__next__"; ANEXT = "__anext__"; ENTER = "__enter__"; AENTER = "__aenter__";
    GETITEM = "__getitem__"; DUNDER_CALL = "__call__"; DUNDER_CLASS = "__class__"; ITEMS = "items"; SETDEFAULT = "setdefault"; COPY = "copy"; SEND = "send";
    DEFAULT = "default"; EXPORTS = "exports"; MODULE = "module"; MODULE_EXPORTS = "module.exports"; THEN = "then"; CATCH = "catch"; FINALLY = "finally";
    REG_EXP_MATCH = "RegExpMatchArray"; ARGUMENTS = "arguments"; I_ARGUMENTS = "IArguments";
    N_NAME = "name"; PROTOTYPE = "prototype"; LENGTH = "length"; BIND = "bind"; CALL = "call"; APPLY = "apply"; TO_STRING = "toString";
    POP_LEFT = "popleft"; FIND = "find"; FIND_LAST = "findLast"; POP = "pop"; SHIFT = "shift"; AT = "at"; FILTER = "filter"; SLICE = "slice";
    REVERSE = "reverse"; SORT = "sort"; TO_SORTED = "toSorted"; TO_REVERSED = "toReversed"; SPLICE = "splice"; VALUES = "values";
    CONCAT = "concat"; WITH = "with"; FILL = "fill"; MAP_ = "map"; FLAT_MAP = "flatMap"; FLAT = "flat"; ENTRIES = "entries";
    REDUCE = "reduce"; REDUCE_RIGHT = "reduceRight"; JOIN = "join"; GET = "get"; KEYS = "keys"; SET_ = "set"; ADD = "add";
    FOR_EACH = "forEach"; PUSH = "push"; UNSHIFT = "unshift"; SPLIT = "split"; MATCH = "match";
    G_MAP = "Map"; G_WEAK_MAP = "WeakMap"; G_READONLY_MAP = "ReadonlyMap"; G_SET = "Set"; G_WEAK_SET = "WeakSet"; G_READONLY_SET = "ReadonlySet";
    G_ARRAY = "Array"; G_READONLY_ARRAY = "ReadonlyArray"; G_ITERABLE = "Iterable"; G_ASYNC_ITERABLE = "AsyncIterable"; G_ITERATOR = "Iterator";
    G_ASYNC_ITERATOR = "AsyncIterator"; G_GENERATOR = "Generator"; G_ASYNC_GENERATOR = "AsyncGenerator"; G_ITERABLE_ITERATOR = "IterableIterator";
    G_ASYNC_ITERABLE_ITERATOR = "AsyncIterableIterator"; G_ARRAY_LIKE = "ArrayLike";
    G_PROMISE = "Promise"; G_PROMISE_LIKE = "PromiseLike"; G_PROXY = "Proxy"; G_OBJECT = "Object"; G_FUNCTION = "Function"; G_RECORD = "Record";
    PARTIAL = "Partial"; REQUIRED = "Required"; READONLY = "Readonly"; PICK = "Pick"; OMIT = "Omit"; NON_NULLABLE = "NonNullable";
    EXTRACT = "Extract"; EXCLUDE = "Exclude"; THIS_TYPE = "ThisType"; NO_INFER = "NoInfer"; AWAITED = "Awaited"; RETURN_TYPE = "ReturnType";
    INSTANCE_TYPE = "InstanceType"; PARAMETERS = "Parameters"; STRING_TYPE = "String";
    ALL = "all"; ALL_SETTLED = "allSettled"; RACE = "race"; ANY = "any"; RESOLVE = "resolve"; ASSIGN = "assign"; FREEZE = "freeze"; SEAL = "seal"; FROM = "from";
    GLOBAL_THIS = "globalThis"; WINDOW = "window"; SELF_ = "self"; GLOBAL = "global"; ERROR = "Error";
}

mod abstracts;
mod closed;
mod django;
mod go;
pub use go::{qualifiers as go_qualifiers, undeclared as go_undeclared};

impl<'g, 'a> Eval<'g, 'a> {
    fn new(files: &'g [File], amb: &'g Ambient, arena: &'a Bump) -> Self {
        let mut interned = FxHashSet::default();
        let mut fixed = |n: N<'a>| {
            let r: &'a N<'a> = arena.alloc(n);
            interned.insert(r);
            V(r)
        };
        let (unknown, ext, prim, str) = (fixed(N::Unknown), fixed(N::Ext), fixed(N::Prim), fixed(N::Str));
        Eval {
            files,
            amb,
            arena,
            interned,
            memo: FxHashMap::default(),
            local: FxHashMap::default(),
            depth: 0,
            steps: 0,
            spent: 0,
            floor: here().saturating_sub(SMALL_ROOM),
            hops: 0,
            tainted: false,
            limited: false,
            nested: vec![],
            upto: 0,
            vague: false,
            jsx_memo: FxHashMap::default(),
            unknown,
            ext,
            prim,
            str,
            lib: &LIB,
            orders: FxHashMap::default(),
            digits: (0..32).map(|i| (nm(&i.to_string()), i)).collect(),
            py: false,
            go: false,
            any_stored: false,
            opened: false,
            lone: false,
            asks: false,
            on_py_object: PY_OBJECT.iter().map(|n| nm(n)).collect(),
            text_methods: {
                let text = "at charAt concat normalize padEnd padStart repeat replace replaceAll slice substr substring toLocaleLowerCase toLocaleUpperCase toLowerCase toString toUpperCase toWellFormed trim trimEnd trimLeft trimRight trimStart valueOf";
                let other = "charCodeAt codePointAt endsWith includes indexOf isWellFormed lastIndexOf localeCompare search startsWith";
                text.split(' ').map(|n| (nm(n), true)).chain(other.split(' ').map(|n| (nm(n), false))).collect()
            },
            told: 0,
            site: None,
            on_any_object: [
                "constructor",
                "hasOwnProperty",
                "isPrototypeOf",
                "propertyIsEnumerable",
                "toLocaleString",
                "toString",
                "valueOf",
                "__proto__",
            ]
            .map(nm)
            .into_iter()
            .collect(),
        }
    }

    fn v(&mut self, n: N<'a>) -> V<'a> {
        if let Some(&r) = self.interned.get(&n) {
            return V(r);
        }
        let r: &'a N<'a> = self.arena.alloc(n);
        self.interned.insert(r);
        V(r)
    }

    fn list(&self, v: &[V<'a>]) -> &'a [V<'a>] {
        self.arena.alloc_slice_copy(v)
    }

    fn std(&mut self, s: Std, a: &[V<'a>]) -> V<'a> {
        let a = self.list(a);
        self.v(N::Std(s, a))
    }

    fn array(&mut self, e: V<'a>) -> V<'a> {
        self.std(Std::Array, &[e])
    }

    fn promise(&mut self, v: V<'a>) -> V<'a> {
        let v = self.awaited(v);
        self.std(Std::Promise, &[v])
    }

    fn inst(&mut self, g: Gid, a: &[V<'a>]) -> V<'a> {
        let g = self.amb.first.get(&g).copied().unwrap_or(g);
        let a = self.list(a);
        self.v(N::Inst(g, a))
    }

    fn many(&mut self, vs: Vec<V<'a>>, inter: bool) -> V<'a> {
        let mut out: Vec<V<'a>> = Vec::with_capacity(vs.len());
        let push = |v: V<'a>, out: &mut Vec<V<'a>>| {
            if v != self.prim && !out.contains(&v) {
                out.push(v)
            }
        };
        for v in vs {
            match v.0 {
                N::Union(u) if !inter => u.iter().for_each(|v| push(*v, &mut out)),
                N::Inter(u) if inter => u.iter().for_each(|v| push(*v, &mut out)),
                _ => push(v, &mut out),
            }
        }
        match out.len() {
            0 => self.prim,
            1 => out[0],
            _ => {
                if inter && let Some(l) = out.iter().find(|v| matches!(v.0, N::Lit(_))) {
                    return *l;
                }
                let most = if matches!(out[0].0, N::Lit(_)) { 512 } else { 128 };
                if out.len() > most {
                    // Whatever is left out may have any member.
                    out.truncate(most);
                    out.push(self.unknown);
                }
                let l = self.list(&out);
                self.v(if inter { N::Inter(l) } else { N::Union(l) })
            }
        }
    }

    fn union(&mut self, vs: Vec<V<'a>>) -> V<'a> {
        self.many(vs, false)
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

    fn start(&mut self) {
        self.spent += self.steps as u64;
        self.steps = 0;
        self.hops = 0;
        self.depth = 0;
        self.tainted = false;
        self.limited = false;
        self.local.clear();
    }

    fn link_part(&mut self, f: u32, part: Part, out: &mut Links) {
        let facts = self.facts(f);
        (self.py, self.go) = (facts.py, facts.go);
        (self.steps, self.spent) = (0, 0);
        let Part::Refs(from, to) = part else {
            self.link_unfinished(f, out);
            self.link_abstract(f, out);
            return self.link_shapes(f, out);
        };
        for (i, r) in facts.refs.iter().enumerate().take(to).skip(from) {
            self.start();
            self.asks = false;
            let (defs, unknown) = self.resolve(f, r.target);
            if self.asks {
                out.asked.push((f, i as u32));
                if defs.is_empty() {
                    out.inherited.push((f, i as u32));
                }
            }
            out.limited += self.limited as u32;
            out.edges.extend(defs.iter().map(|&to| Edge { file: f, rf: i as u32, to }));
            let far = |g: &Gid| g.file as usize >= self.amb.own;
            // `x.run(1)`, where `x` may also be something that says nothing about `run`.
            if r.argc.is_some()
                && !defs.is_empty()
                && !facts.py
                && !facts.go
                && let Target::Ex(e) = r.target
                && let Ex::Member(o, name) = facts.exs[e as usize]
                && let N::Union(u) = *self.ex(f, o).0
            {
                let each: Vec<_> = u.iter().map(|v| self.member_defs(*v, name)).collect();
                if each.iter().any(|(d, _)| d.is_empty()) || defs.iter().any(far) && !defs.iter().all(far) {
                    out.mixed.push((f, i as u32));
                } else if !self.limited && !self.tainted && !unknown && each.iter().all(|(d, unknown)| d.len() == 1 && !unknown) {
                    out.either.push((f, i as u32));
                }
            } else if r.argc.is_some() && defs.iter().any(far) && !defs.iter().all(far) {
                out.mixed.push((f, i as u32));
            }
            if defs.is_empty() {
                if unknown {
                    out.possible.push((f, i as u32));
                }
                (self.opened, self.lone) = (false, false);
                let absent = !facts.unchecked && !facts.in_markup(r.pos) && !self.limited && !self.tainted && self.is_absent(f, r);
                if absent && self.opened && !self.lone {
                    out.doubtful.push((f, i as u32));
                }
                if absent && self.lone {
                    out.alone.push((f, i as u32));
                } else if absent && !self.opened {
                    out.absent.push((f, i as u32));
                } else if ((!unknown || self.is_on_shared(f, r)) && self.is_inherited(f, r) || facts.py && self.is_only_assigned(f, r))
                    && !self.is_beside(f, r)
                {
                    out.inherited.push((f, i as u32));
                    if facts.py && self.is_varied(f, r) {
                        out.varied.push((f, i as u32));
                    }
                }
            } else if self.is_partial(f, r) {
                out.partial.push((f, i as u32));
            }
            if facts.go
                && r.kind == RefKind::Call
                && let Target::Ex(e) = r.target
                && (r.argc.is_some() || facts.handed_on.contains_key(&r.pos) || facts.fills.contains_key(&r.pos))
            {
                self.start();
                if let Some((to, (why, line))) = self.go_misfit(f, e, r)
                    && !self.limited
                    && !self.tainted
                {
                    out.misfits.push(Misfit { at: (f, i as u32), to, why, line });
                }
            }
            if facts.py
                && r.kind == RefKind::Call
                && let Some(p) = facts.passed.get(&r.pos)
                && let Target::Ex(e) = r.target
            {
                self.start();
                if let Some((to, (why, line))) = self.misfit(f, e, p)
                    && !self.limited
                    && !self.tainted
                {
                    out.misfits.push(Misfit { at: (f, i as u32), to, why, line });
                }
            }
        }
    }

    fn link_shapes(&mut self, f: u32, out: &mut Links) {
        let facts = self.facts(f);
        for (i, sh) in facts.shapes.iter().enumerate() {
            let Some(c) = sh.ctx else { continue };
            if sh.cast || sh.open || self.unchecked(f) || !facts.go && self.is_loose(f, c, true) {
                continue;
            }
            self.start();
            let want = self.expected(f, c);
            let Some(need) = self.required(want, 0).filter(|n| !n.is_empty()) else {
                continue;
            };
            let me = self.v(N::Shape(f, i as u32, &[]));
            let Some(have) = self.keys(me, 0) else {
                continue;
            };
            if self.limited || self.tainted || self.is_choice(f, c) || self.is_beside_any(f, i as u32) {
                continue;
            }
            let any = &self.on_any_object;
            let missing = need.into_iter().filter(|(n, _)| have.binary_search(n).is_err() && (facts.go || facts.py || !any.contains(n)));
            out.lacking.extend(missing.map(|(_, member)| Lack { file: f, line: sh.line, member, by: None, differs: false, made: None }));
        }
        if !facts.py && !self.unchecked(f) {
            self.link_given(f, out);
        }
        for (i, d) in facts.defs.iter().enumerate().filter(|_| !facts.go) {
            let me = Gid { file: f, def: i as u32 };
            let Some(owner) = d.owner else { continue };
            let o = &facts.defs[owner as usize];
            if o.extends.is_none() && o.bases.is_empty() {
                continue;
            }
            self.start();
            for base in self.bases(Gid { file: f, def: owner }, &[]) {
                for (defs, _) in self.lookup(base, nm(&d.name)).hits {
                    out.overrides.extend(defs.into_iter().filter(|b| *b != me).map(|b| (me, b)));
                }
            }
        }
    }

    fn unchecked(&self, f: u32) -> bool {
        self.facts(f).unchecked || is_script(&self.files[f as usize].path)
    }

    /// Is `e` a call that gives what is asked for: `const x: A = find()`, where that is
    /// `find<T>(): T`?
    fn is_obliging(&mut self, f: u32, e: ExId) -> bool {
        let facts = self.facts(f);
        let (Ex::Call(c, _, targs) | Ex::New(c, _, targs)) = &facts.exs[e as usize] else {
            return matches!(facts.exs[e as usize], Ex::Await(e) if self.is_obliging(f, e));
        };
        if !targs.is_empty() || facts.py || facts.go {
            return false;
        }
        let v = self.ex(f, *c);
        let (at, fs) = self.signatures(v);
        let there = self.facts(at);
        fs.iter().map(|fx| &there.funcs[*fx as usize]).any(|fun| {
            let told = |tp| fun.params.iter().any(|p| p.1.is_some_and(|t| self.mentions(at, t, tp, 0)));
            fun.tparams.iter().any(|tp| fun.ret.is_some_and(|r| self.mentions(at, r, *tp, 0)) && !told(*tp))
        })
    }

    /// Values and classes that lack what is wanted of them.
    fn link_given(&mut self, f: u32, out: &mut Links) {
        let facts = self.facts(f);
        for g in &facts.given {
            self.start();
            // A check may have made it more than it was, and a function may have been given members.
            if !facts.go
                && !facts.py
                && (self.is_narrowed(f, g.ex) || matches!(facts.exs[g.ex as usize], Ex::Sym(s) if self.is_fn_sym(f, s)))
            {
                continue;
            }
            if matches!(facts.exs[g.ex as usize], Ex::Obj(s) if self.is_beside_any(f, s)) {
                continue;
            }
            let want = self.expected(f, g.want);
            if facts.go {
                let Some(need) = self.go_wanted(want) else { continue };
                let have = self.ex(f, g.ex);
                // One interface may well hold what another asks for.
                if matches!(facts.ctxs[g.want as usize], Ctx::Held(_)) && self.go_wanted(have).is_some() {
                    continue;
                }
                let lacks = self.go_lacks(have, &need);
                if !self.limited && !self.tainted {
                    let by = if let N::Inst(t, _) = *have.0 { Some(t) } else { None };
                    out.lacking.extend(lacks.into_iter().map(|(member, differs)| Lack {
                        file: f,
                        line: g.line,
                        member,
                        by,
                        differs,
                        made: None,
                    }));
                }
                continue;
            }
            let Some(need) = self.required(want, 0).filter(|n| !n.is_empty()) else { continue };
            let have = self.ex(f, g.ex);
            if have != want && !self.is_choice(f, g.want) && !self.is_obliging(f, g.ex) {
                self.lacks(f, g.line, need, have, out);
            }
        }
        for (i, d) in facts.defs.iter().enumerate().filter(|(_, d)| d.kind == Kind::Class && !d.bases.is_empty() && !facts.go) {
            self.start();
            let me = self.inst(Gid { file: f, def: i as u32 }, &[]);
            for t in &d.bases {
                let want = self.ty(f, *t, &[]);
                if let Some(need) = self.required(want, 0) {
                    self.lacks(f, d.line, need, me, out);
                }
            }
        }
    }

    fn lacks(&mut self, file: u32, line: u32, need: Vec<(Name, Gid)>, have: V<'a>, out: &mut Links) {
        let have = self.present(have);
        let ts = !self.py && !self.go;
        let (by, keys) = match *have.0 {
            // `new Map()` for a `Cache` of ours.
            N::Std(Std::Record, [k, _]) if ts && matches!(k.0, N::Str) => (None, Some(vec![])),
            N::Std(s @ (Std::Map | Std::Set), _) if ts => {
                let mut ks: Vec<Name> = self.lib.members.get(&s).into_iter().flatten().copied().collect();
                ks.sort_unstable();
                (None, Some(ks).filter(|k| !k.is_empty()))
            }
            N::Inst(g, _) => (Some(g), self.keys(have, 0)),
            N::Shape(..) => (None, self.keys(have, 0)),
            // `const run: Task = () => {}`, where a `Task` also has members.
            N::Fn(..) => {
                let mut ks = vec![N_NAME, LENGTH, PROTOTYPE, BIND, CALL, APPLY, nm("arguments"), nm("caller")];
                // `run.quick = true` further down.
                ks.extend(self.facts(file).assigned.iter());
                ks.sort_unstable();
                (None, Some(ks))
            }
            _ => return,
        };
        let Some(keys) = keys else { return };
        if self.limited || self.tainted {
            return;
        }
        let any = &self.on_any_object;
        let missing = need.into_iter().filter(|(n, _)| keys.binary_search(n).is_err() && !any.contains(n));
        out.lacking.extend(missing.map(|(_, member)| Lack { file, line, member, by, differs: false, made: None }));
    }

    /// What this project calls `n` where nothing declares it: a global, or one a tool imports.
    fn anywhere(&self, f: u32, n: Name) -> Option<Vec<Gid>> {
        match self.auto(f, n) {
            Some(Exported::Defs(ds)) => Some(ds),
            _ => self.amb.globals.get(&n).cloned(),
        }
    }

    fn auto(&self, f: u32, n: Name) -> Option<Exported> {
        let auto = self.files[f as usize].auto.as_ref()?;
        if let Some((d, export)) = auto.names.get(&n) {
            return (*d != f || self.facts(f).component.is_some()).then(|| self.export(*d, *export));
        }
        if auto.not.contains(&n) {
            return None;
        }
        let mut found = auto.whole.iter().map(|d| self.export(*d, n));
        found.find(|e| matches!(e, Exported::Defs(d) if !d.is_empty()))
    }

    fn resolve(&mut self, f: u32, t: Target) -> (Vec<Gid>, bool) {
        let facts = self.facts(f);
        match t {
            Target::Ex(e) => match &facts.exs[e as usize] {
                Ex::Sym(s) => (self.sym_defs(f, *s), false),
                Ex::Global(n) if facts.py => (self.export_defs(f, *n), false),
                Ex::Global(n) if facts.go => (self.go_defs(f, *n), false),
                Ex::Global(n) => (self.anywhere(f, *n).unwrap_or_default(), false),
                Ex::InView(v, n) => {
                    let v = self.ex(f, *v);
                    match self.member_defs(v, *n) {
                        (ds, unknown) if ds.is_empty() => (self.anywhere(f, *n).unwrap_or_default(), unknown),
                        found => found,
                    }
                }
                Ex::Field(on, name) => {
                    let v = self.ex(f, *on);
                    if self.go_has_fields(v) { self.member_defs(v, *name) } else { (vec![], false) }
                }
                Ex::MapKey(on, key, all) => {
                    let v = self.ex(f, *on);
                    if self.go_is_map(v, f, *all) { self.resolve(f, Target::Ex(*key)) } else { (vec![], false) }
                }
                Ex::Fixture(n) => (self.fixture(f, *n).into_iter().collect(), false),
                Ex::Called(whole, last) => (self.called(f, *whole, *last).into_iter().collect(), false),
                Ex::Member(o, name) => {
                    let v = self.ex(f, *o);
                    self.member_defs(v, *name)
                }
                // By a constant or by a variable: a fact if there is one of that name.
                Ex::IndexBy(o, name) => {
                    let v = self.ex(f, *o);
                    (self.member_defs(v, *name).0, false)
                }
                _ => (vec![], false),
            },
            Target::Ty(t) => match &facts.tys[t as usize] {
                Ty::Sym(s, _) => (self.sym_defs(f, *s), false),
                Ty::Global(n, _) => (self.anywhere(f, *n).unwrap_or_default(), false),
                Ty::GoName(n, ..) => (self.go_defs(f, *n), false),
                Ty::Qual(q, name, _) => (self.qual(f, *q, *name), false),
                Ty::Index(o, Some(name)) => {
                    let v = self.ty(f, *o, &[]);
                    self.member_defs(v, *name)
                }
                _ => (vec![], false),
            },
            // Supplying a member is a fact or nothing: an untyped literal is no clue.
            Target::Key(s, name) => match facts.shapes[s as usize].ctx {
                Some(c) => {
                    let v = self.expected(f, c);
                    (self.member_defs(v, name).0, false)
                }
                None => (vec![], false),
            },
            // The linker in `nom` sees to those.
            Target::Nom(..) => (vec![], false),
            Target::Prop(c, name) => {
                let v = self.ex(f, c);
                if facts.py {
                    // `Check.objects.filter(status="up")` asks about the field.
                    if let N::Over(g, _) = *v.0
                        && self.is_sketch(g)
                        && let Ex::Member(o, _) = facts.exs[c as usize]
                    {
                        let on = self.ex(f, o);
                        let Some(model) = self.asked_of(on) else { return (vec![], false) };
                        let ds = self.member_defs(model, name).0;
                        self.asks = ds.is_empty() || ds.iter().any(|d| (d.file as usize) < self.amb.own);
                        return (ds.into_iter().filter(|d| self.def(*d).kind == Kind::Property).collect(), false);
                    }
                    // `Point(x=1)` sets the field, unless a constructor of its own takes it.
                    let N::Static(g) = *v.0 else {
                        return (vec![], false);
                    };
                    let me = self.inst(g, &[]);
                    let made = self.member_defs(me, INIT).0;
                    if made.iter().any(|g| !self.is_sketch(*g)) {
                        return (vec![], false);
                    }
                    let ds = self.member_defs(me, name).0;
                    self.asks = !made.is_empty() && (ds.is_empty() || ds.iter().any(|d| (d.file as usize) < self.amb.own));
                    return (ds, false);
                }
                let N::Shape(..) = *v.0 else { return (vec![], false) };
                let Ex::Obj(s) = facts.exs[c as usize] else { return (vec![], false) };
                self.resolve(f, Target::Key(s, name))
            }
            Target::Spec(i) => {
                let (spec, name) = &facts.spec_refs[i as usize];
                if let Some(d) = self.amb.modules.get(&(spec.clone(), *name)) {
                    return (d.clone(), false);
                }
                match self.dest(f, spec) {
                    Dest::File(d) => (self.export_defs(d, *name), false),
                    _ => (vec![], false),
                }
            }
        }
    }

    fn member_defs(&mut self, v: V<'a>, name: Name) -> (Vec<Gid>, bool) {
        let l = self.lookup(v, name);
        let mut d: Vec<Gid> = l.hits.into_iter().flat_map(|(d, _)| d).collect();
        d.sort_unstable();
        d.dedup();
        let unknown = l.unknown || (d.is_empty() && self.amb.outside_members.contains(&name));
        (d, unknown)
    }

    // ── Modules ───────────────────────────────────────────────────────────

    fn export(&self, f: u32, name: Name) -> Exported {
        self.export_in(f, name, &mut vec![])
    }

    fn export_in(&self, f: u32, name: Name, seen: &mut Vec<(u32, Name)>) -> Exported {
        if seen.contains(&(f, name)) {
            return Exported::Missing;
        }
        seen.push((f, name));
        let facts = self.facts(f);
        if facts.go {
            let ds = self.go_export(f, name);
            return if ds.is_empty() { Exported::Missing } else { Exported::Defs(ds) };
        }
        let via = |spec: &str| match self.dest(f, spec) {
            Dest::File(d) => Ok(d),
            Dest::External => Err(Exported::External),
            Dest::Missing => Err(Exported::Missing),
        };
        if let Some((_, e)) = facts.exports.iter().find(|(n, _)| *n == name) {
            return match e {
                Export::Def(d) => Exported::Defs(vec![Gid { file: f, def: *d }]),
                Export::Sym(s) => self.sym_target_in(f, *s, seen),
                Export::Ex(e) => match facts.exs[*e as usize] {
                    Ex::Sym(s) => self.sym_target_in(f, s, seen),
                    Ex::Class(def) => Exported::Defs(vec![Gid { file: f, def }]),
                    Ex::Module(ref spec) => via(spec).map_or_else(|e| e, |d| self.required_module(d, seen)),
                    // `export { Buffer }`, which is there everywhere.
                    Ex::Global(n) if !facts.py => {
                        let ds = self.amb.globals.get(&n).or_else(|| self.amb.lib.get(&n));
                        ds.map_or(Exported::External, |ds| Exported::Defs(ds.clone()))
                    }
                    _ => Exported::Ex(f, *e),
                },
                Export::Namespace(spec) => via(spec).map_or_else(|e| e, Exported::Module),
                Export::From(spec, n) => via(spec).map_or_else(|e| e, |d| self.export_in(d, *n, seen)),
            };
        }
        // It names a few of many.
        if f as usize >= self.amb.own && crate::outside::is_sketch(&self.files[f as usize].path) {
            return Exported::External;
        }
        // `from app import __doc__`
        if facts.py && MODULE_ATTRS.contains(&name) {
            return Exported::External;
        }
        let mut external = false;
        if name != DEFAULT {
            for s in &facts.stars {
                match via(s) {
                    // Python: `*` takes what `__all__` lists.
                    Ok(d) if self.facts(d).listed.as_ref().is_some_and(|l| !l.contains(&name)) => {}
                    Ok(d) => match self.export_in(d, name, seen) {
                        Exported::Missing => {}
                        Exported::External => external = true,
                        found => return found,
                    },
                    Err(Exported::External) => external = true,
                    Err(_) => {}
                }
            }
        }
        if external {
            return Exported::External;
        }
        if name != MODULE_EXPORTS && name != DEFAULT {
            return self.assigned_export(f, name, seen);
        }
        Exported::Missing
    }

    /// Plain JavaScript: is this function what its file exports as a whole?
    fn is_module_itself(&self, g: Gid) -> bool {
        self.facts(g.file).is_script()
            && is_script(&self.files[g.file as usize].path)
            && matches!(self.export(g.file, MODULE_EXPORTS), Exported::Defs(d) if d.contains(&g))
    }

    /// Is this plain JavaScript that says `exports.x = ...` or `module.exports = ...`?
    fn is_common(&self, d: u32) -> bool {
        let f = &self.files[d as usize];
        is_script(&f.path) && !f.facts.py && !f.facts.is_module && !f.facts.exports.is_empty()
    }

    /// What `require` of file `d` gives.
    fn required_module(&self, d: u32, seen: &mut Vec<(u32, Name)>) -> Exported {
        match self.export_in(d, MODULE_EXPORTS, seen) {
            Exported::Missing => Exported::Module(d),
            // `module.exports = { load }` is a list of exports, not an object of its own.
            Exported::Ex(f, e) if f == d && matches!(self.facts(f).exs[e as usize], Ex::Obj(_)) => Exported::Module(d),
            e => e,
        }
    }

    /// `name` as a member of what a CommonJS module assigned to `module.exports`.
    fn assigned_export(&self, f: u32, name: Name, seen: &mut Vec<(u32, Name)>) -> Exported {
        let whole = match self.export_in(f, MODULE_EXPORTS, seen) {
            // `import events = require("events"); export = events`
            Exported::Sym(f, s) => match self.facts(f).syms[s as usize].src {
                SymSrc::Init(e) => Exported::Ex(f, e),
                _ => return Exported::Missing,
            },
            e => e,
        };
        let (at, shape, on_type) = match whole {
            Exported::Ex(at, e) => match &self.facts(at).exs[e as usize] {
                Ex::Obj(s) => (at, *s, false),
                Ex::Module(spec) => match self.dest(at, spec) {
                    Dest::File(d) => return self.export_in(d, name, seen),
                    Dest::External => return Exported::External,
                    Dest::Missing => return Exported::Missing,
                },
                _ => return Exported::Missing,
            },
            Exported::Defs(ds) => {
                // `export = e`, where `e` is a function and a namespace of its types.
                let inside = |g: &&Gid| {
                    let f = self.facts(g.file);
                    f.defs[g.def as usize].shape.is_some_and(|s| f.shapes[s as usize].members.iter().any(|m| m.name == name && m.is_static))
                };
                let Some(g) = ds.iter().find(inside).or(ds.first()) else {
                    return Exported::Missing;
                };
                let d = self.def(*g);
                match (d.shape, d.init.map(|e| &self.facts(g.file).exs[e as usize])) {
                    (Some(s), _) => (g.file, s, true),
                    (_, Some(Ex::Obj(s))) => (g.file, *s, false),
                    _ => return Exported::Missing,
                }
            }
            Exported::Module(d) => return self.export_in(d, name, seen),
            Exported::External => return Exported::External,
            _ => return Exported::Missing,
        };
        let sh = &self.facts(at).shapes[shape as usize];
        let Some(m) = sh.members.iter().rev().find(|m| m.name == name && m.is_static == on_type) else {
            // `module.exports = { ...require("./a"), b }`
            for e in sh.spreads.iter().rev() {
                let from = match &self.facts(at).exs[*e as usize] {
                    Ex::Module(spec) => match self.dest(at, spec) {
                        Dest::File(d) => Exported::Module(d),
                        _ => continue,
                    },
                    Ex::Sym(s) => self.sym_target_in(at, *s, seen),
                    _ => continue,
                };
                if let Exported::Module(d) = from
                    && let found @ (Exported::Defs(_) | Exported::Ex(..) | Exported::Module(_)) = self.export_in(d, name, seen)
                {
                    return found;
                }
            }
            return Exported::Missing;
        };
        match (m.ex.map(|e| (e, &self.facts(at).exs[e as usize])), m.def) {
            // `{ load }` or `{ load: loadAll }`: what matters is what it names.
            (Some((_, Ex::Sym(s))), _) => self.sym_target_in(at, *s, seen),
            // A class and an interface of that name are both in there.
            (_, Some(_)) => Exported::Defs(
                sh.members
                    .iter()
                    .filter(|m| m.name == name && m.is_static == on_type)
                    .filter_map(|m| Some(Gid { file: at, def: m.def? }))
                    .collect(),
            ),
            (Some((e, _)), None) => Exported::Ex(at, e),
            _ => Exported::Missing,
        }
    }

    fn sym_target(&self, f: u32, s: SymIx) -> Exported {
        self.sym_target_in(f, s, &mut vec![])
    }

    fn sym_target_in(&self, f: u32, s: SymIx, seen: &mut Vec<(u32, Name)>) -> Exported {
        let sym = &self.facts(f).syms[s as usize];
        let mine = || sym.defs.iter().map(|&def| Gid { file: f, def });
        if !sym.defs.is_empty() && !matches!(sym.src, SymSrc::Import(..)) {
            return Exported::Defs(mine().collect());
        }
        let found = match &sym.src {
            SymSrc::Import(spec, ImportName::Named(n)) if self.amb.modules.contains_key(&(spec.clone(), *n)) => {
                Exported::Defs(self.amb.modules[&(spec.clone(), *n)].clone())
            }
            SymSrc::Import(spec, name) => match (self.dest(f, spec), name) {
                // `from . import path` in the package itself.
                (Dest::File(d), ImportName::Sub(_, sub)) if d == f && matches!(self.dest(f, sub), Dest::File(_)) => {
                    let Dest::File(d) = self.dest(f, sub) else { return Exported::Missing };
                    Exported::Module(d)
                }
                (d, ImportName::Sub(n, sub)) => {
                    let found = match d {
                        Dest::File(d) => self.export_in(d, *n, seen),
                        Dest::External => Exported::External,
                        Dest::Missing => Exported::Missing,
                    };
                    match (found, self.dest(f, sub)) {
                        (Exported::Missing | Exported::External, Dest::File(d)) => Exported::Module(d),
                        (e, _) => e,
                    }
                }
                (Dest::External, _) => Exported::External,
                (Dest::Missing, _) => Exported::Missing,
                // `import * as path from "path"`, where that has `export = path`.
                (Dest::File(d), ImportName::Namespace) if d as usize >= self.amb.own && !self.facts(d).py && !self.facts(d).go => {
                    self.required_module(d, seen)
                }
                (Dest::File(d), ImportName::Namespace) => Exported::Module(d),
                (Dest::File(d), ImportName::Named(n)) => self.export_in(d, *n, seen),
                (Dest::File(d), ImportName::Default) => match self.export_in(d, DEFAULT, seen) {
                    Exported::Missing => match self.export_in(d, MODULE_EXPORTS, seen) {
                        // `import fs from "fs"`
                        Exported::Missing if self.files[d as usize].path.contains('#') => Exported::Module(d),
                        // `import type Sass from "sass"`, which has no default: all of it.
                        Exported::Missing if d as usize >= self.amb.own && !self.facts(d).exports.is_empty() => Exported::Module(d),
                        // `import utils from "./utils.cjs"`, which has `exports.clean = ...`: all of it.
                        Exported::Missing if self.is_common(d) => Exported::Module(d),
                        Exported::Ex(..) if self.is_common(d) => self.required_module(d, seen),
                        e => e,
                    },
                    e => e,
                },
                (Dest::File(d), ImportName::Require) => self.required_module(d, seen),
            },
            _ => Exported::Sym(f, s),
        };
        // `try: from fast import f` and `except ImportError: def f()`: either one.
        match found {
            Exported::Defs(ds) if !sym.defs.is_empty() && self.facts(f).py => Exported::Defs(ds.into_iter().chain(mine()).collect()),
            Exported::Module(_) if self.facts(f).py => found,
            _ if !sym.defs.is_empty() => Exported::Defs(mine().collect()),
            _ => found,
        }
    }

    fn export_defs(&self, f: u32, name: Name) -> Vec<Gid> {
        match self.export(f, name) {
            Exported::Defs(d) => d,
            _ => vec![],
        }
    }

    fn sym_defs(&self, f: u32, s: SymIx) -> Vec<Gid> {
        match self.sym_target(f, s) {
            Exported::Defs(d) => d,
            _ => vec![],
        }
    }

    fn exported_value(&mut self, e: Exported) -> V<'a> {
        match e {
            Exported::Defs(mut ds) => {
                // Variants for other systems have the same name.
                if ds.len() > 1 && ds.iter().any(|g| self.facts(g.file).built) {
                    ds.retain(|g| self.facts(g.file).built);
                }
                // `namespace path { type P = .. }` beside `const path: P` is no value.
                if ds.iter().any(|g| self.def(*g).kind == Kind::Variable) {
                    ds.retain(|g| self.def(*g).kind != Kind::Namespace);
                }
                let vs: Vec<_> = ds.into_iter().filter_map(|g| self.is_value(g).then(|| self.def_value(g, &[]))).collect();
                if vs.is_empty() { self.unknown } else { self.union(vs) }
            }
            Exported::Sym(f, s) => self.sym_value(f, s),
            Exported::Ex(f, e) => self.ex(f, e),
            Exported::Module(d) => self.v(N::Module(d)),
            Exported::External => self.ext,
            Exported::Missing => self.unknown,
        }
    }

    /// `A.B` in a type position.
    fn qual(&mut self, f: u32, left: TyId, name: Name) -> Vec<Gid> {
        match self.qualified(f, left, name) {
            Exported::Defs(d) => d,
            _ => vec![],
        }
    }

    /// `export default x`: what `x` is.
    fn named_by(&mut self, mut e: Exported) -> Exported {
        for _ in 0..6 {
            e = match e {
                // `import x = require("x")`
                Exported::Sym(f, s) if matches!(self.facts(f).syms[s as usize].src, SymSrc::Init(_)) => {
                    match self.facts(f).syms[s as usize].src {
                        SymSrc::Init(x) if matches!(self.facts(f).exs[x as usize], Ex::Module(_)) => Exported::Ex(f, x),
                        _ => return Exported::Sym(f, s),
                    }
                }
                Exported::Ex(f, x) => match &self.facts(f).exs[x as usize] {
                    Ex::Sym(s) => self.sym_target(f, *s),
                    Ex::Module(spec) => match self.dest(f, spec) {
                        Dest::File(d) => self.required_module(d, &mut vec![]),
                        Dest::External => return Exported::External,
                        Dest::Missing => return Exported::Missing,
                    },
                    _ => return Exported::Ex(f, x),
                },
                Exported::Sym(f, s) => match &self.facts(f).syms[s as usize].src {
                    SymSrc::AliasTy(t) => match self.facts(f).tys[*t as usize] {
                        Ty::Qual(l, n, _) => return self.qualified(f, l, n),
                        Ty::Sym(s, _) => self.sym_target(f, s),
                        _ => return Exported::Sym(f, s),
                    },
                    _ => return Exported::Sym(f, s),
                },
                e => return e,
            };
        }
        e
    }

    /// `name` in a global namespace this file adds to: inside it needs no prefix.
    fn beside(&mut self, f: u32, name: Name) -> Vec<Gid> {
        let amb = self.amb;
        for s in amb.spaces.get(&f).into_iter().flatten() {
            let mut out = vec![];
            for g in amb.lib.get(s).into_iter().flatten() {
                if self.def(*g).kind != Kind::Namespace {
                    continue;
                }
                let v = self.v(N::Static(*g));
                out.extend(self.member_defs(v, name).0);
            }
            if !out.is_empty() {
                return out;
            }
        }
        vec![]
    }

    fn qualified(&mut self, f: u32, left: TyId, name: Name) -> Exported {
        let m = self.left_of(f, left);
        self.inside(m, name)
    }

    /// `A` in `A.B`.
    fn left_of(&mut self, f: u32, left: TyId) -> Exported {
        let facts = self.facts(f);
        match &facts.tys[left as usize] {
            Ty::Sym(s, _) => self.sym_target(f, *s),
            Ty::Qual(l, n, _) => self.qualified(f, *l, *n),
            Ty::GoName(n, ..) => self.go_import(f, *n).map_or(Exported::External, Exported::Module),
            Ty::Global(n, _) => match self.amb.globals.get(n).or_else(|| self.amb.lib.get(n)) {
                Some(ds) => Exported::Defs(ds.clone()),
                None => Exported::External,
            },
            _ => Exported::Missing,
        }
    }

    /// `name` in the module or namespace `m`.
    fn inside(&mut self, m: Exported, name: Name) -> Exported {
        let m = self.named_by(m);
        match m {
            Exported::Module(d) => self.export(d, name),
            Exported::Defs(mut ds) => {
                // A global namespace is spread over many files.
                if let Some(g) = ds.first().copied().filter(|g| self.def(*g).kind == Kind::Namespace) {
                    let n = nm(&self.def(g).name);
                    for all in [self.amb.globals.get(&n), self.amb.lib.get(&n)].into_iter().flatten() {
                        if all.contains(&g) || self.amb.globals.get(&n).is_some_and(|o| o.contains(&g)) {
                            ds.extend(all.iter().filter(|o| **o != g));
                        }
                    }
                    ds.sort_unstable();
                    ds.dedup();
                }
                let mut out = vec![];
                for g in ds {
                    if matches!(self.def(g).kind, Kind::Namespace | Kind::Enum) {
                        let v = self.v(N::Static(g));
                        out.extend(self.member_defs(v, name).0);
                    }
                }
                Exported::Defs(out)
            }
            Exported::External => Exported::External,
            _ => Exported::Missing,
        }
    }

    // ── Remembering ───────────────────────────────────────────────────────

    /// Too deep or too long? Types can go round in circles in more ways than anyone can list,
    /// so every step that may lead back to itself asks this first.
    #[inline]
    fn deep(&mut self) -> bool {
        self.hops += 1;
        if here() > self.floor && self.hops < MAX_HOPS {
            return false;
        }
        self.tainted = true;
        self.limited = true;
        true
    }

    fn enter(&mut self) -> bool {
        self.steps += 1;
        let most = LEFT.iter().find(|l| self.spent >= l.0).map_or(MAX_STEPS, |l| l.1);
        if self.depth >= MAX_DEPTH || self.steps > most {
            self.tainted = true;
            self.limited = true;
            return false;
        }
        self.depth += 1;
        true
    }

    fn remember(&mut self, k: Key<'a>, eval: impl FnOnce(&mut Self) -> V<'a>) -> V<'a> {
        if let Some(&v) = self.memo.get(&k) {
            return v;
        }
        match self.local.get(&k) {
            Some(Some(v)) => {
                self.tainted = true;
                return *v;
            }
            Some(None) => {
                self.tainted = true;
                return self.unknown;
            }
            None => {}
        }
        if !self.enter() {
            return self.unknown;
        }
        self.local.insert(k, None);
        let outer = std::mem::replace(&mut self.tainted, false);
        let v = eval(self);
        self.depth -= 1;
        if self.tainted {
            self.local.insert(k, Some(v));
        } else {
            self.local.remove(&k);
            self.memo.insert(k, v);
        }
        self.tainted |= outer;
        v
    }

    // ── Values ────────────────────────────────────────────────────────────

    fn is_value(&self, g: Gid) -> bool {
        self.facts(g.file).go || !matches!(self.def(g).kind, Kind::Interface | Kind::Type)
    }

    fn def_value(&mut self, g: Gid, env: Env<'a>) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        let d = self.def(g);
        match d.kind {
            Kind::Class | Kind::Enum | Kind::Namespace => self.v(N::Static(g)),
            // `Kind(3)`
            Kind::Interface | Kind::Type if self.facts(g.file).go => self.v(N::Static(g)),
            Kind::Interface | Kind::Type => self.unknown,
            _ => {
                if let Some(t) = d.ty {
                    self.ty(g.file, t, env)
                } else if !d.funcs.is_empty() {
                    self.v(N::Over(g, env))
                } else if let Some(e) = d.init {
                    self.ex(g.file, e)
                } else {
                    self.unknown
                }
            }
        }
    }

    fn sym_value(&mut self, f: u32, s: SymIx) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        let sym = &self.facts(f).syms[s as usize];
        if !sym.defs.is_empty() || matches!(sym.src, SymSrc::Import(..)) {
            let t = self.sym_target(f, s);
            let v = self.exported_value(t);
            // `except ImportError: class Lazy: ..` stands in for the real one.
            if let SymSrc::Import(spec, _) = &sym.src
                && !sym.defs.is_empty()
                && self.dest(f, spec) == Dest::External
            {
                return self.union(vec![v, self.ext]);
            }
            return v;
        }
        match &sym.src {
            SymSrc::Typed(t) => self.ty(f, *t, &[]),
            SymSrc::Init(e) => self.ex(f, *e),
            SymSrc::AliasTy(t) => match &self.facts(f).tys[*t as usize] {
                Ty::Sym(s, _) if *s != sym_ix(self.facts(f), sym) => self.sym_value(f, *s),
                Ty::Qual(q, n, _) => {
                    let ds = self.qual(f, *q, *n);
                    self.exported_value(Exported::Defs(ds))
                }
                _ => self.unknown,
            },
            SymSrc::Import(..) | SymSrc::None | SymSrc::TypeParam(..) => self.unknown,
        }
    }

    /// The type expected at the place an expression is written.
    fn expected(&mut self, f: u32, c: CtxIx) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        self.remember(Key::Ctx(f, c), |x| {
            let outer = std::mem::replace(&mut x.upto, 0);
            let v = x.expected_new(f, c);
            x.upto = outer;
            v
        })
    }

    fn is_accessor(&mut self, f: u32, e: ExId) -> bool {
        let Ex::Member(o, name) = self.facts(f).exs[e as usize] else { return false };
        let v = self.ex(f, o);
        self.lookup(v, name).hits.iter().any(|(defs, h)| {
            let in_shape = |f: u32, s: ShapeIx, is: &dyn Fn(&Member) -> bool| {
                self.facts(f).shapes[s as usize].members.iter().any(|m| m.accessor && is(m))
            };
            matches!(*h, HitSrc::Member(f, s, ..) if in_shape(f, s, &|m| m.name == name))
                || defs.iter().any(|g| {
                    let shape = self.def(*g).owner.and_then(|o| self.facts(g.file).defs[o as usize].shape);
                    shape.is_some_and(|s| in_shape(g.file, s, &|m| m.def == Some(g.def)))
                })
        })
    }

    fn expected_new(&mut self, f: u32, c: CtxIx) -> V<'a> {
        let facts = self.facts(f);
        match facts.ctxs[c as usize] {
            Ctx::Ty(t) => self.ty(f, t, &[]),
            // What a setter takes may be more than what the getter gives.
            Ctx::To(e) if !facts.py && !facts.go && self.is_accessor(f, e) => self.ext,
            Ctx::To(e) | Ctx::Held(e) => self.ex(f, e),
            Ctx::Attrs(_) => self.expected_arg(f, c),
            Ctx::Elem(up) => {
                let v = self.expected(f, up);
                self.elem(v)
            }
            Ctx::Prop(s, name) => match facts.shapes[s as usize].ctx {
                Some(c) => {
                    // A callback learns from the members before it.
                    let v = match self.callback_at(f, s, name) {
                        Some(at) if matches!(facts.ctxs[c as usize], Ctx::Arg(..) | Ctx::Attrs(_)) => {
                            self.upto = at;
                            self.expected_arg(f, c)
                        }
                        _ => self.expected(f, c),
                    };
                    if matches!(v.0, N::Unknown | N::Ext | N::Prim) { v } else { self.member_value(v, name) }
                }
                None => self.unknown,
            },
            Ctx::Ret(fx) => {
                let func = &facts.funcs[fx as usize];
                let v = match (func.ret, func.ctx) {
                    (Some(t), _) => self.ty(f, t, &[]),
                    (None, Some(c)) => {
                        let v = self.expected(f, c);
                        self.returns(v)
                    }
                    _ => return self.unknown,
                };
                if func.is_async { self.awaited(v) } else { v }
            }
            Ctx::Slot(s) => match facts.shapes[s as usize].ctx {
                Some(c) => {
                    let v = self.expected(f, c);
                    self.index(v)
                }
                None => self.unknown,
            },
            Ctx::Arg(..) => self.expected_arg(f, c),
        }
    }

    /// Where in object literal `s` the function `name` is, if its parameters have no types.
    fn callback_at(&self, f: u32, s: ShapeIx, name: Name) -> Option<u32> {
        let sh = &self.facts(f).shapes[s as usize];
        let at = sh.members.iter().position(|m| m.name == name)?;
        self.is_open_fn(f, &sh.members[at]).then_some(at as u32)
    }

    fn is_open_fn(&self, f: u32, m: &Member) -> bool {
        let facts = self.facts(f);
        let Some(Ex::Fn(fx)) = m.ex.map(|e| &facts.exs[e as usize]) else { return false };
        facts.funcs[*fx as usize].params.iter().any(|p| p.1.is_none())
    }

    /// What a call takes at the place of an argument.
    fn expected_arg(&mut self, f: u32, c: CtxIx) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        let facts = self.facts(f);
        let (call, i) = match facts.ctxs[c as usize] {
            Ctx::Arg(call, i) => (call, i),
            Ctx::Attrs(call) => return self.props(f, call),
            _ => return self.unknown,
        };
        let (callee, args, targs) = match &facts.exs[call as usize] {
            Ex::Call(c, a, t) => (*c, a, t),
            Ex::New(c, a, t) => (*c, a, t),
            _ => return self.unknown,
        };
        // `run(...args, {..})`: nobody counted how many came before.
        if !facts.py && !facts.go && args.iter().take(i as usize).any(|a| matches!(facts.exs[*a as usize], Ex::Unknown)) {
            return self.unknown;
        }
        let is_new = facts.py || matches!(facts.exs[call as usize], Ex::New(..));
        let mut v = self.ex(f, callee);
        // `T(x)`
        if facts.go {
            if let N::Static(g) = *v.0 {
                return self.inst(g, &[]);
            }
            // `type Ready func(Instance) bool`
            v = self.under(v);
        }
        if is_new {
            // `new Proxy(x, {..})`, where `Proxy` is a value with a `new` signature.
            let made = match *v.0 {
                N::Inst(g, a) if !facts.py => self.def(g).shape.map(|s| (g.file, s, self.bind(g.file, &self.def(g).tparams, a))),
                N::Shape(sf, s, env) => Some((sf, s, env)),
                _ => None,
            };
            if let Some((sf, s, env)) = made
                && let news = &self.facts(sf).shapes[s as usize].news
                && !news.is_empty()
            {
                return match self.pick(sf, news, env, f, args, Some(i as usize)) {
                    Some(fx) => self.fn_arg(sf, fx, env, i, f, args, targs, Some(call)),
                    None => self.unknown,
                };
            }
            v = match v.0 {
                N::Static(g) => self.constructor(*g),
                _ => v,
            };
        }
        // `f.bind(me, x)`: `x` is the first thing `f` takes.
        if !facts.py
            && !facts.go
            && let Ex::Member(_, BIND | CALL | APPLY) = facts.exs[callee as usize]
        {
            let bound = matches!(facts.exs[callee as usize], Ex::Member(_, BIND));
            return if bound && i > 0 { self.param_of(v, i - 1) } else { self.unknown };
        }
        self.arg_type(v, i, f, args, targs, Some(call))
    }

    fn constructor(&mut self, g: Gid) -> V<'a> {
        let v = self.v(N::Static(g));
        let Some(s) = self.def(g).shape else { return v };
        if self.facts(g.file).py {
            let me = self.inst(g, &[]);
            return self.member_value(me, INIT);
        }
        let ctor = nm("constructor");
        match self.facts(g.file).shapes[s as usize].members.iter().find(|m| m.name == ctor).and_then(|m| m.def) {
            Some(def) => self.v(N::Over(Gid { file: g.file, def }, &[])),
            None => match self.def(g).extends {
                Some(e) => match *self.ex(g.file, e).0 {
                    N::Static(b) if b != g && self.enter() => {
                        let v = self.constructor(b);
                        self.depth -= 1;
                        v
                    }
                    _ => self.unknown,
                },
                None => self.unknown,
            },
        }
    }

    /// Type of parameter `i` of `callee`, given the call it is made with.
    #[allow(clippy::too_many_arguments)]
    fn arg_type(&mut self, callee: V<'a>, i: u32, f: u32, args: &'g [ExId], targs: &'g [TyId], site: Option<ExId>) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        self.told = if matches!(callee.0, N::Over(..) | N::Shape(..)) { targs.len() } else { 0 };
        match *callee.0 {
            N::Over(g, env) => match self.pick(g.file, &self.def(g).funcs, env, f, args, Some(i as usize)) {
                Some(fx) => self.fn_arg(g.file, fx, env, i, f, args, targs, site),
                None => self.unknown,
            },
            N::Fn(cf, fx, env) => self.fn_arg(cf, fx, env, i, f, args, targs, site),
            N::StdFn(Std::Array | Std::Tuple, PUSH | UNSHIFT, a) => a.first().copied().unwrap_or(self.unknown),
            N::StdFn(Std::Set, ADD, a) => a.first().copied().unwrap_or(self.unknown),
            N::StdFn(Std::Map, SET_, a) => a.get(i as usize).copied().unwrap_or(self.unknown),
            N::StdFn(Std::Array | Std::Tuple, REDUCE | REDUCE_RIGHT, a) if i == 0 => {
                let me = self.v(N::Std(Std::Array, a));
                let sum = if args.len() > 1 { self.folded(f, args, targs) } else { self.elem(me) };
                let l = [sum, self.elem(me), self.prim, me];
                let l = self.list(&l);
                self.v(N::StdFn(Std::Tuple, APPLY, l))
            }
            N::StdFn(s, name, a) if i == 0 => self.std_callback(s, name, a),
            N::Shape(sf, s, env) => match self.pick(sf, &self.facts(sf).shapes[s as usize].calls, env, f, args, Some(i as usize)) {
                Some(fx) => self.fn_arg(sf, fx, env, i, f, args, targs, site),
                None => self.unknown,
            },
            N::Inst(g, a) => {
                let d = self.def(g);
                let env = self.bind(g.file, &d.tparams, a);
                if let Some(s) = d.shape
                    && let Some(fx) = self.pick(g.file, &self.facts(g.file).shapes[s as usize].calls, env, f, args, Some(i as usize))
                {
                    return self.fn_arg(g.file, fx, env, i, f, args, targs, site);
                }
                let vs: Vec<_> = self.bases(g, env).into_iter().map(|b| self.arg_type(b, i, f, args, targs, site)).collect();
                self.known(vs)
            }
            N::Ext => {
                // `external(ours, x => ...)`: `x` may well be ours.
                let mut vs: Vec<V> = targs.iter().map(|t| self.ty(f, *t, &[])).collect();
                for (j, a) in args.iter().enumerate() {
                    if j != i as usize {
                        vs.push(self.ex(f, *a));
                    }
                }
                self.outside(&vs)
            }
            N::Union(u) | N::Inter(u) => {
                let vs: Vec<_> = u.iter().map(|v| self.arg_type(*v, i, f, args, targs, site)).collect();
                self.known(vs)
            }
            _ => self.param_of(callee, i),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn fn_arg(
        &mut self,
        cf: u32,
        fx: FnIx,
        env: Env<'a>,
        i: u32,
        f: u32,
        args: &'g [ExId],
        targs: &'g [TyId],
        site: Option<ExId>,
    ) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        let func = &self.facts(cf).funcs[fx as usize];
        let env = self.infer(cf, func, env, f, args, targs, Some(i as usize), site);
        let v = self.v(N::Fn(cf, fx, env));
        self.param_of(v, i)
    }

    /// Drop unknowns if anything is known.
    fn known(&mut self, vs: Vec<V<'a>>) -> V<'a> {
        let k: Vec<_> = vs.iter().copied().filter(|v| *v != self.unknown && *v != self.ext).collect();
        if !k.is_empty() {
            // It may also be something nobody here knows.
            self.tainted |= self.py && k.len() < vs.len();
            return self.union(k);
        }
        // "Outside" only when nothing is in doubt.
        if vs.is_empty() || vs.contains(&self.unknown) { self.unknown } else { self.ext }
    }

    /// What the callback given to a built-in method receives, as a function type.
    /// Encoded as a tuple of parameter values, read by [`Self::param_of`].
    fn std_callback(&mut self, s: Std, name: Name, a: &'a [V<'a>]) -> V<'a> {
        let at = |i: usize| a.get(i).copied();
        let me = self.v(N::Std(s, a));
        let (u, p) = (self.unknown, self.prim);
        let params: Vec<V<'a>> = match (s, name) {
            (Std::Array | Std::Tuple, REDUCE | REDUCE_RIGHT) => vec![u, self.elem(me), p, me],
            (Std::Array | Std::Tuple, SORT | TO_SORTED) => vec![self.elem(me), self.elem(me)],
            (Std::Array | Std::Tuple, _) => vec![self.elem(me), p, me],
            (Std::Map, FOR_EACH) => vec![at(1).unwrap_or(u), at(0).unwrap_or(u), me],
            (Std::Set, FOR_EACH) => vec![at(0).unwrap_or(u), at(0).unwrap_or(u), me],
            (Std::Promise, THEN) => vec![at(0).unwrap_or(u)],
            _ => return u,
        };
        let l = self.list(&params);
        self.v(N::StdFn(Std::Tuple, APPLY, l))
    }

    /// Type of parameter `i` of a function value.
    fn param_of(&mut self, v: V<'a>, i: u32) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        let i = i as usize;
        match *v.0 {
            N::Fn(f, fx, env) => {
                let func = &self.facts(f).funcs[fx as usize];
                if func.rest && i + 1 >= func.params.len() {
                    let Some((_, Some(t))) = func.params.last() else {
                        return self.unknown;
                    };
                    let r = self.ty(f, *t, env);
                    return self.item(r, i + 1 - func.params.len());
                }
                match func.params.get(i) {
                    Some((_, Some(t))) => self.ty(f, *t, env),
                    Some(_) => match func.ctx {
                        Some(c) => {
                            let wanted = self.expected(f, c);
                            // A function can end up being what is wanted of itself.
                            if wanted == v || !self.enter() {
                                return self.unknown;
                            }
                            let p = self.param_of(wanted, i as u32);
                            self.depth -= 1;
                            p
                        }
                        None => self.unknown,
                    },
                    None => self.unknown,
                }
            }
            N::Over(g, env) => match self.def(g).funcs.first() {
                Some(&fx) => {
                    let v = self.v(N::Fn(g.file, fx, env));
                    self.param_of(v, i as u32)
                }
                None => self.unknown,
            },
            N::Shape(f, s, env) => match self.facts(f).shapes[s as usize].calls.first() {
                Some(&fx) => {
                    let v = self.v(N::Fn(f, fx, env));
                    self.param_of(v, i as u32)
                }
                None => self.unknown,
            },
            N::Inst(g, a) => {
                let d = self.def(g);
                match d.shape.and_then(|s| self.facts(g.file).shapes[s as usize].calls.first()) {
                    Some(&fx) => {
                        let env = self.bind(g.file, &d.tparams, a);
                        let v = self.v(N::Fn(g.file, fx, env));
                        self.param_of(v, i as u32)
                    }
                    None => self.unknown,
                }
            }
            N::StdFn(Std::Tuple, APPLY, ps) => ps.get(i).copied().unwrap_or(self.unknown),
            N::Union(u) | N::Inter(u) => {
                let vs: Vec<_> = u
                    .iter()
                    .filter(|v| matches!(v.0, N::Fn(..) | N::Over(..) | N::Inst(..) | N::Shape(..)))
                    .map(|v| self.param_of(*v, i as u32))
                    .collect();
                self.known(vs)
            }
            N::Ext => self.ext,
            _ => self.unknown,
        }
    }

    /// `v[i]` for a known index.
    fn item(&mut self, v: V<'a>, i: usize) -> V<'a> {
        match *v.0 {
            N::Std(Std::Tuple, a) => a.get(i).copied().unwrap_or(self.unknown),
            _ => self.elem(v),
        }
    }

    fn ex(&mut self, f: u32, e: ExId) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        match &self.facts(f).exs[e as usize] {
            Ex::Unknown => self.unknown,
            Ex::Prim | Ex::Num | Ex::Nil | Ex::Sum => self.prim,
            Ex::Str => self.str,
            Ex::Lit(n) => self.v(N::Lit(*n)),
            Ex::Obj(s) => self.v(N::Shape(f, *s, &[])),
            Ex::Fn(fx) => self.v(N::Fn(f, *fx, &[])),
            Ex::Tag(n) => match self.jsx(f, nm("IntrinsicElements")) {
                Some(v) => self.member_value(v, *n),
                None => self.unknown,
            },
            Ex::Class(d) => self.v(N::Static(Gid { file: f, def: *d })),
            Ex::As(t) => self.ty(f, *t, &[]),
            _ => self.remember(Key::Ex(f, e), |x| x.ex_new(f, e)),
        }
    }

    fn exs(&mut self, f: u32, xs: &[ExId]) -> Vec<V<'a>> {
        xs.iter().map(|x| self.ex(f, *x)).collect()
    }

    fn ex_new(&mut self, f: u32, e: ExId) -> V<'a> {
        let facts = self.facts(f);
        match &facts.exs[e as usize] {
            Ex::Sym(s) => self.sym_value(f, *s),
            Ex::Global(n) if facts.py => match self.export(f, *n) {
                Exported::Missing => self.ext,
                e => self.exported_value(e),
            },
            Ex::Global(n) if facts.go => {
                let ds = self.go_defs(f, *n);
                if !ds.is_empty() {
                    return self.exported_value(Exported::Defs(ds));
                }
                match self.go_import(f, *n) {
                    Some(d) => self.v(N::Module(d)),
                    None => self.ext,
                }
            }
            Ex::Range(o, i) => {
                let v = self.ex(f, *o);
                self.range(v, *i)
            }
            Ex::Field(on, name) => {
                let v = self.ex(f, *on);
                self.member_value(v, *name)
            }
            Ex::At(o, ts) => {
                let v = self.ex(f, *o);
                self.go_at(v, f, ts)
            }
            Ex::Part(o) if facts.go => self.ex(f, *o),
            Ex::Part(o) if !facts.py => {
                let v = self.ex(f, *o);
                let e = self.elem(v);
                if e == self.ext { e } else { self.array(e) }
            }
            Ex::Iter(o) => {
                let v = self.ex(f, *o);
                self.iter(v, false)
            }
            Ex::LateIter(o) => {
                let v = self.ex(f, *o);
                self.iter(v, true)
            }
            Ex::Enter(o, is_async) => {
                let v = self.ex(f, *o);
                self.enter_with(v, *is_async)
            }
            Ex::Item(o, i) => {
                let v = self.ex(f, *o);
                match *v.0 {
                    N::Std(Std::Tuple, a) => {
                        let i = if *i < 0 { a.len() as i32 + i } else { *i };
                        a.get(i as usize).copied().unwrap_or(self.unknown)
                    }
                    N::Inst(g, a) if *i >= 0 && self.facts(g.file).tuples.contains(&g.def) => {
                        let d = self.def(g);
                        let fields = d.shape.map_or(&[][..], |s| &self.facts(g.file).shapes[s as usize].members[..]);
                        match fields.iter().filter_map(|m| m.ty).nth(*i as usize) {
                            Some(t) => {
                                let env = self.bind(g.file, &d.tparams, a);
                                self.ty(g.file, t, env)
                            }
                            None => self.unknown,
                        }
                    }
                    N::Union(u) => {
                        let vs = u
                            .iter()
                            .map(|v| match *v.0 {
                                N::Std(Std::Tuple, a) if *i >= 0 => a.get(*i as usize).copied().unwrap_or(self.unknown),
                                _ => self.index(*v),
                            })
                            .collect();
                        self.known(vs)
                    }
                    _ => self.index(v),
                }
            }
            Ex::Part(o) => {
                let v = self.ex(f, *o);
                match *v.0 {
                    N::Std(Std::Tuple, _) => {
                        let e = self.elem(v);
                        self.array(e)
                    }
                    N::Inst(..) => self.py_index(v, true),
                    _ => v,
                }
            }
            Ex::ListOf(e) => {
                let v = self.ex(f, *e);
                self.array(v)
            }
            Ex::Dict(k, v) => {
                let kv = [self.ex(f, *k), self.ex(f, *v)];
                self.std(Std::Map, &kv)
            }
            Ex::Op(of, left, right) => {
                let (l, r) = (self.ex(f, of[0]), self.ex(f, of[1]));
                if l == self.unknown || l == self.ext {
                    return l;
                }
                for (v, name, other) in [(l, *left, &of[1..]), (r, *right, &of[..1])] {
                    let vs = if let N::Union(u) = v.0 { u } else { std::slice::from_ref(self.arena.alloc(v)) };
                    if vs.iter().any(|v| matches!(v.0, N::Inst(..)) && !self.member_defs(*v, name).0.is_empty()) {
                        let ms: Vec<_> = vs.iter().map(|v| self.member_value(*v, name)).collect();
                        let made = ms.into_iter().map(|m| self.call(m, f, other, &[])).collect();
                        return self.known(made);
                    }
                }
                // Usually the kind of value on the left.
                if matches!(l.0, N::Prim) { r } else { l }
            }
            Ex::Fixture(n) => match self.fixture(f, *n) {
                Some(g) => {
                    let fx = self.def(g).funcs.first().map(|fx| &self.facts(g.file).funcs[*fx as usize]);
                    let v = self.def_value(g, &[]);
                    let v = self.returns(v);
                    match fx {
                        Some(x) if x.is_gen => self.elem(v),
                        Some(x) if x.is_async => self.awaited(v),
                        _ => v,
                    }
                }
                None => self.unknown,
            },
            Ex::Called(whole, last) => match self.called(f, *whole, *last) {
                Some(g) => self.v(N::Static(g)),
                None => self.ext,
            },
            Ex::Global(EXPORTS) if is_script(&self.files[f as usize].path) => self.v(N::Module(f)),
            Ex::Global(ARGUMENTS) if self.amb.lib.contains_key(&I_ARGUMENTS) => {
                let ds = self.amb.lib[&I_ARGUMENTS].clone();
                self.named(&ds, &[])
            }
            Ex::InView(v, n) => {
                let v = self.ex(f, *v);
                if self.lookup(v, *n).hits.is_empty()
                    && let Some(e) = self.auto(f, *n)
                {
                    return self.exported_value(e);
                }
                self.member_value(v, *n)
            }
            Ex::Global(n) if let Some(e) = self.auto(f, *n) => {
                let v = self.exported_value(e);
                if v == self.unknown { self.ext } else { v }
            }
            Ex::Global(n) => match self.amb.globals.get(n).or_else(|| self.amb.lib.get(n)) {
                Some(ds) => {
                    let v = self.exported_value(Exported::Defs(ds.clone()));
                    if v == self.unknown { self.ext } else { v }
                }
                None => self.ext,
            },
            Ex::Param(fx, i) => {
                let v = self.v(N::Fn(f, *fx, &[]));
                self.param_of(v, *i)
            }
            Ex::This(c) => self.this(f, *c),
            Ex::Super(ThisCtx::Inst(d)) if facts.py => {
                if facts.defs[*d as usize].bases.is_empty() {
                    return self.ext;
                }
                self.v(N::Super(Gid { file: f, def: *d }))
            }
            Ex::Super(c) => match c {
                ThisCtx::Inst(d) | ThisCtx::Static(d) => match facts.defs[*d as usize].extends {
                    Some(x) if matches!(c, ThisCtx::Static(_)) => self.ex(f, x),
                    Some(_) => self.bases(Gid { file: f, def: *d }, &[])[0],
                    None => self.unknown,
                },
                _ => self.unknown,
            },
            Ex::Member(o, name) => {
                // In Python that is a name `from x import *` may bring.
                if let Ex::Global(g) = facts.exs[*o as usize]
                    && !facts.go
                    && !facts.py
                {
                    if is_script(&self.files[f as usize].path) {
                        if (g, *name) == (MODULE, EXPORTS) {
                            let e = self.required_module(f, &mut vec![]);
                            return self.exported_value(e);
                        }
                        if g == EXPORTS {
                            let e = self.export(f, *name);
                            return self.exported_value(e);
                        }
                    }
                    return self.global_member(g, *name);
                }
                let v = self.ex(f, *o);
                self.member_value(v, *name)
            }
            Ex::Index(o) => {
                let v = self.ex(f, *o);
                self.index(v)
            }
            Ex::Of(o, key) => {
                let v = self.ex(f, *o);
                if let N::Inst(..) = v.0 {
                    let m = self.member_value(v, GETITEM);
                    return self.call(m, f, key, &[]);
                }
                self.index(v)
            }
            Ex::IndexBy(o, name) => {
                let v = self.ex(f, *o);
                let l = self.lookup(v, *name);
                if l.hits.is_empty() { self.index(v) } else { self.member_value(v, *name) }
            }
            Ex::Elem(o) => {
                let v = self.ex(f, *o);
                self.elem(v)
            }
            Ex::Sorted(o, known) => {
                let v = self.ex(f, *o);
                let N::Union(u) = *v.0 else { return v };
                if known.is_empty() || facts.py || facts.go {
                    return v;
                }
                let left: Vec<V> = u.iter().filter(|h| self.may_be(**h, known) != Some(false)).copied().collect();
                if left.is_empty() { self.unknown } else { self.union(left) }
            }
            Ex::Narrowed(o, class) => {
                let v = self.ex(f, *o);
                match (v.0, self.ex(f, *class).0) {
                    (N::Unknown, N::Static(g)) => self.inst(*g, &[]),
                    _ => v,
                }
            }
            Ex::Shown(o) => {
                let v = self.ex(f, *o);
                self.shown(v)
            }
            Ex::Await(o) => {
                let v = self.ex(f, *o);
                if facts.py && matches!(v.0, N::Inst(..)) {
                    return self.unknown;
                }
                self.awaited(v)
            }
            Ex::Call(c, args, targs) => {
                let v = self.ex(f, *c);
                self.site = if facts.py { facts.call_at.get(&e).map(|at| (f, *at)) } else { None };
                let v = self.call(v, f, args, targs);
                self.site = None;
                v
            }
            Ex::New(c, args, targs) => self.construct(f, *c, args, targs, e),
            Ex::Array(xs) => {
                if xs.is_empty() {
                    // `const xs = []` says nothing about what it will hold.
                    return self.array(self.unknown);
                }
                let vs = self.exs(f, xs);
                self.std(Std::Tuple, &vs)
            }
            Ex::OneOf(xs) => {
                let vs = self.exs(f, xs);
                self.union(vs)
            }
            Ex::Falsy(o) => {
                let v = self.ex(f, *o);
                let object = |v: &V| !matches!(v.0, N::Unknown | N::Ext | N::Prim | N::Str | N::Lit(_));
                match *v.0 {
                    N::Union(u) => self.union(u.iter().copied().filter(|v| !object(v)).collect()),
                    _ if object(&v) => self.prim,
                    _ => v,
                }
            }
            Ex::Module(spec) => match self.dest(f, spec) {
                Dest::File(d) => {
                    let e = self.required_module(d, &mut vec![]);
                    self.exported_value(e)
                }
                Dest::External => self.ext,
                Dest::Missing => self.unknown,
            },
            Ex::Rest(v, taken) => {
                let v = self.ex(f, *v);
                if matches!(v.0, N::Unknown | N::Ext | N::Prim) {
                    return v;
                }
                let taken = self.arena.alloc_slice_copy(taken);
                self.v(N::Omit(v, taken))
            }
            Ex::Partial(v) => {
                let v = self.ex(f, *v);
                let l = self.list(&[v]);
                self.v(N::Inter(l))
            }
            Ex::Assigned(v, or) => {
                let v = self.ex(f, *v);
                if matches!(v.0, N::Inst(..)) { v } else { self.ex(f, *or) }
            }
            Ex::Known(v, or) => {
                let v = self.ex(f, *v);
                if v == self.unknown || v == self.ext || v == self.prim { self.ex(f, *or) } else { v }
            }
            _ => self.unknown,
        }
    }

    fn construct(&mut self, f: u32, c: ExId, args: &'g [ExId], targs: &'g [TyId], site: ExId) -> V<'a> {
        let ta: Vec<V> = targs.iter().map(|t| self.ty(f, *t, &[])).collect();
        if let Ex::Global(g) = self.facts(f).exs[c as usize] {
            let u = self.unknown;
            let at = |i: usize| ta.get(i).copied().unwrap_or(u);
            return match g {
                G_MAP | G_WEAK_MAP => {
                    if ta.is_empty() && !args.is_empty() {
                        let v = self.ex(f, args[0]);
                        let pair = self.elem(v);
                        let kv = [self.item(pair, 0), self.item(pair, 1)];
                        return self.std(Std::Map, &kv);
                    }
                    self.std(Std::Map, &[at(0), at(1)])
                }
                G_SET | G_WEAK_SET => {
                    if ta.is_empty() && !args.is_empty() {
                        let v = self.ex(f, args[0]);
                        let e = self.elem(v);
                        return self.std(Std::Set, &[e]);
                    }
                    self.std(Std::Set, &[at(0)])
                }
                G_ARRAY => self.array(at(0)),
                G_PROMISE => self.promise(at(0)),
                G_PROXY if !args.is_empty() => self.ex(f, args[0]),
                _ => {
                    let v = self.ex(f, c);
                    let made = self.construct_value(v, &ta, f, args, Some(site));
                    if made == self.unknown { self.ext } else { made }
                }
            };
        }
        let v = self.ex(f, c);
        self.construct_value(v, &ta, f, args, Some(site))
    }

    /// `new v(args)`, or in Python `v(args)`.
    fn construct_value(&mut self, v: V<'a>, ta: &[V<'a>], f: u32, args: &'g [ExId], site: Option<ExId>) -> V<'a> {
        match *v.0 {
            N::Static(g) if self.def(g).kind == Kind::Namespace => self.unknown,
            N::Static(g) => {
                let ps = &self.def(g).tparams;
                if ta.is_empty() && !ps.is_empty() {
                    // `new Box(item)`: read the parameters off the constructor's.
                    let ctor = self.constructor(g);
                    if let N::Over(cg, _) = *ctor.0
                        && let Some(fx) = self.pick(cg.file, &self.def(cg).funcs, &[], f, args, None)
                    {
                        let func = &self.facts(cg.file).funcs[fx as usize];
                        let (mut out, mut a) = (vec![], vec![]);
                        for tp in ps {
                            // The constructor of a base class speaks of that one's parameters.
                            let own = cg.file == g.file && self.def(cg).owner == Some(g.def);
                            let v = match () {
                                _ if self.py => self.infer_one(cg.file, func, *tp, f, args, None),
                                _ if own => self.tell(cg.file, func, *tp, f, args, None, site, &out),
                                _ if args.is_empty() => self.default_of(g.file, *tp, &out),
                                _ => None,
                            };
                            let v = v.unwrap_or(self.unknown);
                            out.push(((g.file, *tp), v));
                            a.push(v);
                        }
                        return self.inst(g, &a);
                    }
                }
                self.inst(g, ta)
            }
            // A function with members of its own to give: `function Old() { this.x = 1 }`.
            N::Over(g, _) if self.def(g).shape.is_some() || self.def(g).extends.is_some() => self.inst(g, &[]),
            N::Ext => self.ext,
            N::Union(_) if self.class_in(v) != v => {
                let v = self.class_in(v);
                self.construct_value(v, ta, f, args, site)
            }
            _ => match self.news(v) {
                Some((sf, fs, env)) => match self.pick(sf, fs, env, f, args, None) {
                    Some(fx) => {
                        let func = &self.facts(sf).funcs[fx as usize];
                        let env = if ta.is_empty() || ta.len() > func.tparams.len() {
                            self.infer(sf, func, env, f, args, &[], None, None)
                        } else {
                            let given = func.tparams.iter().zip(ta).map(|(p, v)| ((sf, *p), *v));
                            let all: Vec<_> = env.iter().copied().chain(given).collect();
                            self.arena.alloc_slice_copy(&all)
                        };
                        func.ret.map_or(self.unknown, |r| self.ty(sf, r, env))
                    }
                    None => self.unknown,
                },
                None => self.unknown,
            },
        }
    }

    /// Of a class and a namespace of the same name, the class.
    fn class_in(&self, v: V<'a>) -> V<'a> {
        let N::Union(u) = *v.0 else { return v };
        let is_space = |v: &&V<'a>| matches!(*v.0, N::Static(g) if self.def(g).kind == Kind::Namespace);
        let mut rest = u.iter().filter(|v| !is_space(v));
        match (rest.next(), rest.next()) {
            (Some(one), None) => *one,
            _ => v,
        }
    }

    /// `{ new (x: A): B }`: the ways to make something of `v`.
    fn news(&mut self, v: V<'a>) -> Option<(u32, &'g [FnIx], Env<'a>)> {
        let (f, s, env) = match *v.0 {
            N::Shape(f, s, env) => (f, s, env),
            N::Inst(g, a) if !self.facts(g.file).py && !self.facts(g.file).go => {
                (g.file, self.def(g).shape?, self.bind(g.file, &self.def(g).tparams, a))
            }
            _ => return None,
        };
        let fs = &self.facts(f).shapes[s as usize].news;
        (!fs.is_empty()).then_some((f, fs, env))
    }

    /// What `new v()` gives, whatever it is given.
    fn made_by(&mut self, v: V<'a>) -> Option<V<'a>> {
        if self.deep() {
            return None;
        }
        // `{ new (..): A } & { new (..): B }`: a class with mixins gives both.
        if let N::Inter(u) = *v.0
            && !self.py
            && !self.go
        {
            let made: Vec<_> = u
                .iter()
                .filter_map(|v| match *v.0 {
                    N::Static(g) => Some(self.inst(g, &[])),
                    _ => self.made_by(*v),
                })
                .collect();
            return (!made.is_empty()).then(|| self.many(made, true));
        }
        if let N::Static(g) = *v.0
            && self.def(g).kind == Kind::Class
            && !self.facts(g.file).py
            && !self.facts(g.file).go
        {
            return Some(self.inst(g, &[]));
        }
        let (f, fs, env) = self.news(v)?;
        let r = self.facts(f).funcs[*fs.first()? as usize].ret?;
        Some(self.ty(f, r, env))
    }

    fn this(&mut self, f: u32, c: ThisCtx) -> V<'a> {
        match c {
            ThisCtx::None => self.unknown,
            ThisCtx::Inst(def) => self.inst(Gid { file: f, def }, &[]),
            ThisCtx::Static(def) => self.v(N::Static(Gid { file: f, def })),
            ThisCtx::Shape(s) => self.v(N::Shape(f, s, &[])),
        }
    }

    // ── Types ─────────────────────────────────────────────────────────────

    fn ty(&mut self, f: u32, t: TyId, env: Env<'a>) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        match &self.facts(f).tys[t as usize] {
            Ty::Unknown => self.unknown,
            Ty::Prim => self.prim,
            Ty::Str => self.str,
            Ty::Lit(n) => self.v(N::Lit(*n)),
            Ty::Fn(fx) => self.v(N::Fn(f, *fx, env)),
            Ty::MapOver(..) => self.v(N::Mapped(f, t, env)),
            Ty::Shape(s) => self.v(N::Shape(f, *s, env)),
            _ => self.remember(Key::Ty(f, t, env), |x| x.ty_new(f, t, env)),
        }
    }

    fn tys(&mut self, f: u32, ts: &[TyId], env: Env<'a>) -> Vec<V<'a>> {
        ts.iter().map(|t| self.ty(f, *t, env)).collect()
    }

    fn ty_new(&mut self, f: u32, t: TyId, env: Env<'a>) -> V<'a> {
        let v = self.ty_of(f, t, env);
        // What a library does not say about its own is no reason to guess.
        if v == self.unknown && f as usize >= self.amb.own { self.ext } else { v }
    }

    fn ty_of(&mut self, f: u32, t: TyId, env: Env<'a>) -> V<'a> {
        let facts = self.facts(f);
        match &facts.tys[t as usize] {
            Ty::Sym(s, args) => {
                if let Some((_, v)) = env.iter().find(|(k, _)| *k == (f, *s)) {
                    return *v;
                }
                if let SymSrc::TypeParam(c, _) = &facts.syms[*s as usize].src {
                    return match c {
                        Some(c) => self.ty(f, *c, env),
                        None => self.unknown,
                    };
                }
                let mut to = self.sym_target(f, *s);
                if matches!(to, Exported::Sym(..) | Exported::Ex(..)) {
                    to = self.named_by(to);
                }
                match to {
                    Exported::Defs(ds) => {
                        let a = self.tys(f, args, env);
                        self.named(&ds, &a)
                    }
                    Exported::External => {
                        let a = self.tys(f, args, env);
                        self.outside(&a)
                    }
                    _ => self.unknown,
                }
            }
            Ty::GoName(n, basic, args) => {
                let ds = self.go_defs(f, *n);
                if ds.is_empty() {
                    return match *n {
                        GO_STRING => self.str,
                        GO_ANY => self.unknown,
                        GO_ERROR => self.v(N::GoError),
                        _ if *basic => self.prim,
                        _ => self.ext,
                    };
                }
                let a = self.tys(f, args, env);
                self.named(&ds, &a)
            }
            Ty::Global(n, args) => {
                let a = self.tys(f, args, env);
                match self.anywhere(f, *n) {
                    Some(ds) => self.named(&ds, &a),
                    None => {
                        let v = self.global_ty(*n, &a);
                        match self.amb.lib.get(n) {
                            // `Partial<T>` and the like are worked out above.
                            Some(ds) if v == self.ext && ds.iter().any(|g| self.def(*g).kind != Kind::Type || a.is_empty()) => {
                                self.named(ds, &a)
                            }
                            _ if v == self.ext => match self.beside(f, *n) {
                                ds if ds.is_empty() => self.outside(&a),
                                ds => self.named(&ds, &a),
                            },
                            _ => v,
                        }
                    }
                }
            }
            Ty::Qual(q, n, args) => {
                let e = self.qualified(f, *q, *n);
                let a = self.tys(f, args, env);
                match e {
                    Exported::Defs(ds) if !ds.is_empty() => self.named(&ds, &a),
                    Exported::External => self.outside(&a),
                    _ => self.unknown,
                }
            }
            Ty::Guard(_) => self.prim,
            Ty::Checked(check, e) => {
                if let N::Over(g, _) = *self.ex(f, *check).0
                    && let Some(fx) = self.def(g).funcs.first()
                    && let Some(r) = self.facts(g.file).funcs[*fx as usize].ret
                    && let Ty::Guard(t) = self.facts(g.file).tys[r as usize]
                {
                    return self.ty(g.file, t, &[]);
                }
                self.ex(f, *e)
            }
            Ty::Within(e, t) => {
                let v = self.ex(f, *e);
                let t = self.ty(f, *t, env);
                self.within(v, t)
            }
            Ty::Without(e, t) => {
                let v = self.ex(f, *e);
                let t = self.ty(f, *t, env);
                self.without(v, t)
            }
            Ty::Typeof(e) => self.ex(f, *e),
            Ty::ClassOf(t) => {
                let v = self.ty(f, *t, env);
                self.class_of(v)
            }
            Ty::InstOf(e, args) => {
                let v = self.ex(f, *e);
                match *v.0 {
                    N::Static(g) => {
                        let a = self.tys(f, args, env);
                        self.inst(g, &a)
                    }
                    N::Ext => self.ext,
                    _ => self.made_by(v).unwrap_or(self.unknown),
                }
            }
            Ty::Array(t) => {
                let e = self.ty(f, *t, env);
                self.array(e)
            }
            Ty::Tuple(ts) => {
                let mut vs = vec![];
                let mut open = false;
                for t in ts {
                    if let Ty::Spread(inner) = facts.tys[*t as usize] {
                        let v = self.ty(f, inner, env);
                        if let N::Std(Std::Tuple, a) = *v.0 {
                            vs.extend_from_slice(a);
                        } else {
                            open = true;
                            vs.push(self.elem(v));
                        }
                    } else {
                        vs.push(self.ty(f, *t, env));
                    }
                }
                if open {
                    let e = self.known(vs);
                    return self.array(e);
                }
                self.std(Std::Tuple, &vs)
            }
            Ty::Cond([c, e, y, n]) => {
                let cv = self.ty(f, *c, env);
                match (&facts.tys[*c as usize], *cv.0) {
                    // A union given to a naked type parameter is tried one by one.
                    (Ty::Sym(s, _), N::Union(u)) if matches!(facts.syms[*s as usize].src, SymSrc::TypeParam(..)) => {
                        let vs: Vec<_> = u
                            .iter()
                            .map(|v| {
                                let mut one: Vec<_> = env.iter().copied().filter(|(k, _)| *k != (f, *s)).collect();
                                one.push(((f, *s), *v));
                                let one = self.arena.alloc_slice_copy(&one);
                                self.cond(f, *v, [*c, *e, *y, *n], one)
                            })
                            .collect();
                        self.union(vs)
                    }
                    _ => self.cond(f, cv, [*c, *e, *y, *n], env),
                }
            }
            Ty::Keyof(o) => {
                let v = self.ty(f, *o, env);
                match self.keys(v, 0) {
                    Some(ks) => {
                        let vs = ks.into_iter().map(|k| self.v(N::Lit(k))).collect();
                        self.union(vs)
                    }
                    None => self.unknown,
                }
            }
            Ty::IndexTy(o, k) => {
                let v = self.ty(f, *o, env);
                let k = self.ty(f, *k, env);
                match *k.0 {
                    N::Lit(k) => self.member_value(v, k),
                    N::Union(u) if u.len() <= 40 && u.iter().all(|v| matches!(v.0, N::Lit(_))) => {
                        let vs = u.iter().map(|k| if let N::Lit(k) = k.0 { self.member_value(v, *k) } else { v }).collect();
                        self.known(vs)
                    }
                    _ => self.index(v),
                }
            }
            Ty::Union(ts) => {
                let vs = self.tys(f, ts, env);
                self.union(vs)
            }
            Ty::Inter(ts) => {
                let vs = self.tys(f, ts, env);
                self.many(vs, true)
            }
            Ty::Mapped(t) => {
                let v = self.ty(f, *t, env);
                self.std(Std::Record, &[self.str, v])
            }
            Ty::This(c) => match env.iter().find(|(k, _)| *k == THIS) {
                Some((_, v)) if matches!(c, ThisCtx::Inst(_)) => *v,
                _ => self.this(f, *c),
            },
            Ty::Index(o, k) => {
                let v = self.ty(f, *o, env);
                match k {
                    Some(k) => self.member_value(v, *k),
                    None => self.index(v),
                }
            }
            Ty::Module(spec, name) => match (self.dest(f, spec), name) {
                (Dest::File(d), None) => self.v(N::Module(d)),
                (Dest::File(d), Some(n)) => {
                    let ds = self.export_defs(d, *n);
                    self.named(&ds, &[])
                }
                (Dest::External, _) => self.ext,
                _ => self.unknown,
            },
            _ => self.unknown,
        }
    }

    /// A type name applied to arguments.
    fn named(&mut self, ds: &[Gid], args: &[V<'a>]) -> V<'a> {
        let mut vs = vec![];
        for &g in ds {
            let d = self.def(g);
            match d.kind {
                Kind::Class | Kind::Interface => vs.push(self.inst(g, args)),
                Kind::Type if self.facts(g.file).go && !self.facts(g.file).aliases.contains(&g.def) => vs.push(self.inst(g, args)),
                Kind::Type => {
                    if let Some(t) = d.ty {
                        let env = self.bind(g.file, &d.tparams, args);
                        if env.is_empty() {
                            vs.push(self.ty(g.file, t, env));
                        } else if self.nested.iter().filter(|x| **x == g).count() < MAX_NESTED {
                            self.nested.push(g);
                            vs.push(self.ty(g.file, t, env));
                            self.nested.pop();
                        } else {
                            self.tainted = true;
                            vs.push(self.unknown);
                        }
                    }
                }
                Kind::Enum => vs.push(self.prim),
                // `Alias = Item`
                Kind::Variable if self.facts(g.file).py => {
                    let v = self.def_value(g, &[]);
                    match *v.0 {
                        N::Static(c) => vs.push(self.inst(c, args)),
                        N::Ext => vs.push(self.ext),
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        if vs.is_empty() { self.unknown } else { self.union(vs) }
    }

    fn bind(&mut self, f: u32, ps: &[SymIx], args: &[V<'a>]) -> Env<'a> {
        if ps.is_empty() {
            return &[];
        }
        let mut out: Vec<((u32, SymIx), V<'a>)> = vec![];
        for (i, p) in ps.iter().enumerate() {
            let given = args.get(i).copied().or_else(|| self.default_of(f, *p, &out));
            // Not said, and nothing here to say what it can do.
            let unsaid = self.facts(f).py && f as usize >= self.amb.own;
            if let Some(v) = given.or(unsaid.then_some(self.ext)) {
                out.push(((f, *p), v));
            }
        }
        self.arena.alloc_slice_copy(&out)
    }

    /// `T = Default`
    fn default_of(&mut self, f: u32, p: SymIx, env: &[((u32, SymIx), V<'a>)]) -> Option<V<'a>> {
        let SymSrc::TypeParam(_, Some(d)) = self.facts(f).syms[p as usize].src else {
            return None;
        };
        let env = self.arena.alloc_slice_copy(env);
        Some(self.ty(f, d, env))
    }

    // ── Type-level evaluation ─────────────────────────────────────────────

    /// The type parameters that a pattern says to `infer`.
    fn params_in(&self, f: u32, t: TyId, out: &mut Vec<SymIx>, d: u32) {
        if d > 8 {
            return;
        }
        let facts = self.facts(f);
        match &facts.tys[t as usize] {
            Ty::Infer(s) => out.push(*s),
            Ty::Sym(_, a) | Ty::Qual(_, _, a) | Ty::Global(_, a) | Ty::Tuple(a) | Ty::Union(a) | Ty::Inter(a) => {
                a.iter().for_each(|t| self.params_in(f, *t, out, d + 1));
            }
            Ty::Array(t) | Ty::Spread(t) => self.params_in(f, *t, out, d + 1),
            Ty::Fn(fx) => {
                let func = &facts.funcs[*fx as usize];
                func.params.iter().filter_map(|p| p.1).chain(func.ret).for_each(|t| self.params_in(f, t, out, d + 1));
            }
            Ty::Shape(s) => {
                let sh = &facts.shapes[*s as usize];
                sh.members.iter().filter_map(|m| m.ty).for_each(|t| self.params_in(f, t, out, d + 1));
            }
            _ => {}
        }
    }

    /// `check extends pattern ? yes : no`. Both branches when it cannot be decided.
    fn cond(&mut self, f: u32, v: V<'a>, [_, pat, yes, no]: [TyId; 4], env: Env<'a>) -> V<'a> {
        let mut binds = env.to_vec();
        let r = self.matches(v, f, pat, env, &mut binds, 0);
        if r != Some(false) {
            // `infer C extends Client`, and nothing told what `C` is: not merely a `Client`.
            let mut named = vec![];
            self.params_in(f, pat, &mut named, 0);
            for s in named {
                if !binds.iter().any(|(k, _)| *k == (f, s)) {
                    binds.push(((f, s), self.unknown));
                }
            }
        }
        let binds: Env<'a> = self.arena.alloc_slice_copy(&binds);
        match r {
            Some(true) => self.ty(f, yes, binds),
            Some(false) => self.ty(f, no, env),
            None => {
                let vs = vec![self.ty(f, yes, binds), self.ty(f, no, env)];
                let blank = vs.contains(&self.unknown) || vs.contains(&self.ext);
                let v = self.known(vs);
                // `K extends .. ? K : never`, and nobody knows `K`: that is not `never`.
                if blank && v == self.prim {
                    return self.unknown;
                }
                self.tainted |= blank;
                v
            }
        }
    }

    /// Does `v` match type `t`, and what do its `infer`s stand for?
    fn matches(&mut self, v: V<'a>, f: u32, t: TyId, env: Env<'a>, out: &mut Vec<((u32, SymIx), V<'a>)>, d: u32) -> Option<bool> {
        if self.deep() {
            return None;
        }
        if d > 8 {
            return None;
        }
        let facts = self.facts(f);
        let vague = matches!(v.0, N::Unknown | N::Ext | N::Prim | N::Union(_));
        let miss = if vague { None } else { Some(false) };
        match &facts.tys[t as usize] {
            Ty::Infer(s) => {
                out.push(((f, *s), v));
                Some(true)
            }
            // `(infer T) | null`: what is none of the others.
            Ty::Union(ts) if let Some(at) = ts.iter().position(|t| matches!(facts.tys[*t as usize], Ty::Infer(_))) => {
                let vs = if let N::Union(vs) = v.0 { vs } else { std::slice::from_ref(self.arena.alloc(v)) };
                let mut rest = vec![];
                for v in vs {
                    let mut other = false;
                    for (_, t) in ts.iter().enumerate().filter(|(i, _)| *i != at) {
                        other |= self.matches(*v, f, *t, env, &mut vec![], d + 1) != Some(false);
                    }
                    if !other {
                        rest.push(*v);
                    }
                }
                let rest = if rest.is_empty() { v } else { self.union(rest) };
                self.matches(rest, f, ts[at], env, out, d + 1)
            }
            Ty::Unknown => Some(true),
            Ty::Prim => miss,
            Ty::Str => {
                if matches!(v.0, N::Str | N::Lit(_)) {
                    Some(true)
                } else {
                    miss
                }
            }
            Ty::Tuple(ts) => {
                let N::Std(Std::Tuple, a) = *v.0 else {
                    return if matches!(v.0, N::Std(Std::Array, _)) { None } else { miss };
                };
                let spread = ts.iter().position(|t| matches!(facts.tys[*t as usize], Ty::Spread(_)));
                let Some(k) = spread else {
                    if a.len() != ts.len() {
                        return Some(false);
                    }
                    return self.matches_all(a, f, ts, env, out, d);
                };
                let tail = ts.len() - k - 1;
                if a.len() < k + tail {
                    return Some(false);
                }
                let head = self.matches_all(&a[..k], f, &ts[..k], env, out, d);
                let last = self.matches_all(&a[a.len() - tail..], f, &ts[k + 1..], env, out, d);
                let mid = self.std(Std::Tuple, &a[k..a.len() - tail]);
                if let Ty::Spread(inner) = facts.tys[ts[k] as usize] {
                    self.matches(mid, f, inner, env, out, d + 1);
                }
                both(head, last)
            }
            Ty::Array(e) => match *v.0 {
                N::Std(Std::Tuple | Std::Array, _) => {
                    let e1 = self.elem(v);
                    self.matches(e1, f, *e, env, out, d + 1).filter(|r| *r)
                }
                _ => miss,
            },
            Ty::Global(G_PROMISE | G_PROMISE_LIKE, a) if a.len() == 1 => match *v.0 {
                N::Std(Std::Promise, _) => {
                    let e = self.awaited(v);
                    self.matches(e, f, a[0], env, out, d + 1)
                }
                N::Inst(..) | N::Inter(_) => None,
                _ => miss,
            },
            Ty::Global(
                G_ARRAY
                | G_READONLY_ARRAY
                | G_ITERABLE
                | G_ASYNC_ITERABLE
                | G_SET
                | G_ITERATOR
                | G_ASYNC_ITERATOR
                | G_GENERATOR
                | G_ASYNC_GENERATOR
                | G_ITERABLE_ITERATOR
                | G_ASYNC_ITERABLE_ITERATOR
                | G_READONLY_SET,
                a,
            ) if !a.is_empty() => match *v.0 {
                N::Std(Std::Tuple | Std::Array | Std::Set, _) => {
                    let e = self.elem(v);
                    self.matches(e, f, a[0], env, out, d + 1).filter(|r| *r)
                }
                _ => None,
            },
            Ty::Fn(fx) => {
                let sigs = self.sigs(v);
                match sigs.first() {
                    Some(s) => self.matches_fn(*s, f, *fx, env, out, d),
                    None => miss,
                }
            }
            Ty::Shape(s) => {
                let sh = &facts.shapes[*s as usize];
                let mut all = Some(true);
                if !sh.calls.is_empty() {
                    // Overloads pair up from the last one.
                    let sigs = self.sigs(v);
                    if sigs.is_empty() {
                        return miss;
                    }
                    for (i, fx) in sh.calls.iter().rev().enumerate() {
                        let sig = sigs[sigs.len().saturating_sub(i + 1)];
                        all = both(all, self.matches_fn(sig, f, *fx, env, out, d));
                    }
                }
                for m in &sh.members {
                    let l = self.lookup(v, m.name);
                    if l.hits.is_empty() && l.values.is_empty() {
                        all = both(all, None);
                        continue;
                    }
                    let mv = self.member_value(v, m.name);
                    let r = match (m.ty, m.def) {
                        (Some(t), _) => self.matches(mv, f, t, env, out, d + 1),
                        (None, Some(def)) => match (self.sigs(mv).last(), facts.defs[def as usize].funcs.last()) {
                            (Some(s), Some(fx)) => self.matches_fn(*s, f, *fx, env, out, d),
                            _ => None,
                        },
                        _ => None,
                    };
                    all = both(all, r);
                }
                all
            }
            Ty::Sym(s, args) if args.iter().any(|a| matches!(facts.tys[*a as usize], Ty::Infer(_))) => {
                let Exported::Defs(ds) = self.sym_target(f, *s) else {
                    return None;
                };
                let g = *ds.first()?;
                let mut all = Some(true);
                for (i, a) in args.iter().enumerate() {
                    let p = *self.def(g).tparams.get(i)?;
                    let got = match *v.0 {
                        N::Inst(vg, va) if vg == g => va.get(i).copied(),
                        _ => self.alias_arg(v, g.file, p).or_else(|| {
                            let def = self.def(g);
                            match (def.ty, def.shape) {
                                (Some(t), _) => self.unify(g.file, t, p, v, d + 1),
                                (_, Some(s)) => self.unify_shape(g.file, s, p, v, d + 1),
                                _ => None,
                            }
                        }),
                    };
                    match got {
                        Some(x) => all = both(all, self.matches(x, f, *a, env, out, d + 1)),
                        None => all = both(all, None),
                    }
                }
                all
            }
            // `E extends CustomEvent<infer D>`
            Ty::Global(n, args) if args.iter().any(|a| matches!(facts.tys[*a as usize], Ty::Infer(_))) => {
                let g = *self.amb.globals.get(n).or_else(|| self.amb.lib.get(n))?.first()?;
                let g = self.amb.first.get(&g).copied().unwrap_or(g);
                let N::Inst(vg, va) = *v.0 else { return None };
                if vg != g {
                    return None;
                }
                let mut all = Some(true);
                for (i, a) in args.iter().enumerate() {
                    all = both(all, va.get(i).and_then(|x| self.matches(*x, f, *a, env, out, d + 1)));
                }
                all
            }
            // `number extends T["length"]` asks "is T an open array, not a tuple?"
            Ty::Index(o, _) | Ty::IndexTy(o, _) if *v.0 == N::Prim => match *self.ty(f, *o, env).0 {
                N::Std(Std::Tuple, _) => Some(false),
                N::Std(Std::Array, _) => Some(true),
                _ => None,
            },
            _ => {
                let p = self.ty(f, t, env);
                self.assignable(v, p)
            }
        }
    }

    fn matches_all(
        &mut self,
        vs: &[V<'a>],
        f: u32,
        ts: &[TyId],
        env: Env<'a>,
        out: &mut Vec<((u32, SymIx), V<'a>)>,
        d: u32,
    ) -> Option<bool> {
        let mut all = Some(true);
        for (v, t) in vs.iter().zip(ts) {
            all = both(all, self.matches(*v, f, *t, env, out, d + 1));
        }
        all
    }

    /// Single signature `v` against function type `fx`.
    fn matches_fn(&mut self, v: V<'a>, f: u32, fx: FnIx, env: Env<'a>, out: &mut Vec<((u32, SymIx), V<'a>)>, d: u32) -> Option<bool> {
        if self.deep() {
            return None;
        }
        let func = &self.facts(f).funcs[fx as usize];
        for (i, (_, t)) in func.params.iter().enumerate() {
            let Some(t) = t else { continue };
            let p = if func.rest && i + 1 == func.params.len() { self.params_from(v, i) } else { self.param_of(v, i as u32) };
            self.matches(p, f, *t, env, out, d + 1);
        }
        match func.ret {
            Some(t) => {
                let r = self.returns(v);
                self.matches(r, f, t, env, out, d + 1)
            }
            None => Some(true),
        }
    }

    /// A function's parameters from `i` on, as a tuple.
    fn params_from(&mut self, v: V<'a>, i: usize) -> V<'a> {
        let N::Fn(f, fx, env) = *v.0 else {
            return self.unknown;
        };
        let func = &self.facts(f).funcs[fx as usize];
        let fixed = func.params.len() - func.rest as usize;
        let mut vs: Vec<V> = (i..fixed).map(|i| self.param_of(v, i as u32)).collect();
        if func.rest {
            let r = match func.params[fixed].1 {
                Some(t) => self.ty(f, t, env),
                None => self.unknown,
            };
            match *r.0 {
                N::Std(Std::Tuple, a) => vs.extend_from_slice(a),
                _ => {
                    vs.push(self.elem(r));
                    let e = self.known(vs);
                    return self.array(e);
                }
            }
        }
        self.std(Std::Tuple, &vs)
    }

    /// Every signature of a callable value, each as its own function.
    fn sigs(&mut self, v: V<'a>) -> Vec<V<'a>> {
        if self.deep() {
            return vec![];
        }
        let (f, fs, env) = match *v.0 {
            N::Fn(..) => return vec![v],
            N::Over(g, env) => (g.file, &self.def(g).funcs, env),
            N::Shape(f, s, env) => (f, &self.facts(f).shapes[s as usize].calls, env),
            N::Inst(g, a) => match self.def(g).shape {
                Some(s) => {
                    let env = self.bind(g.file, &self.def(g).tparams, a);
                    (g.file, &self.facts(g.file).shapes[s as usize].calls, env)
                }
                None => return vec![],
            },
            N::Inter(u) => return u.iter().flat_map(|v| self.sigs(*v)).collect(),
            _ => return vec![],
        };
        fs.iter().map(|fx| self.v(N::Fn(f, *fx, env))).collect()
    }

    fn assignable(&mut self, v: V<'a>, p: V<'a>) -> Option<bool> {
        if self.deep() {
            return None;
        }
        if v == p && !matches!(v.0, N::Unknown | N::Prim | N::Ext) {
            return Some(true);
        }
        let lits = |v: V| match *v.0 {
            N::Lit(_) => true,
            N::Union(u) => u.iter().all(|v| matches!(v.0, N::Lit(_))),
            _ => false,
        };
        match (*v.0, *p.0) {
            (N::Lit(_), N::Str) => Some(true),
            (N::Lit(_), N::Union(u)) if u.contains(&v) || u.contains(&self.str) => Some(true),
            (N::Lit(_), _) if lits(p) => Some(false),
            (N::Inst(g, a), N::Inst(..)) => {
                let env = self.bind(g.file, &self.def(g).tparams, a);
                let bs = self.bases(g, env);
                bs.into_iter().any(|b| self.assignable(b, p) == Some(true)).then_some(true)
            }
            // `{ type: 'a' }` out of a union told apart by `type`.
            (N::Shape(..) | N::Inst(..) | N::Inter(_), N::Shape(f, s, env)) if !self.py && !self.go => {
                let sh = &self.facts(f).shapes[s as usize];
                if sh.members.is_empty() || !sh.calls.is_empty() || !sh.news.is_empty() || sh.index.is_some() {
                    return None;
                }
                let mut all = Some(true);
                for m in &sh.members {
                    let has = !self.lookup(v, m.name).hits.is_empty();
                    all = both(
                        all,
                        match m.ty {
                            _ if !has && m.optional => Some(true),
                            _ if !has => self.keys(v, 0).map(|_| false),
                            Some(t) => {
                                let (a, b) = (self.member_value(v, m.name), self.ty(f, t, env));
                                self.assignable(a, b)
                            }
                            None => None,
                        },
                    );
                }
                all
            }
            _ => None,
        }
    }

    /// Python: does the call `e(p)` not fit the only thing it can go to?
    fn misfit(&mut self, f: u32, e: ExId, p: &Passed) -> Option<(Gid, Why)> {
        let v = self.ex(f, e);
        let on = match self.facts(f).exs[e as usize] {
            Ex::Member(o, _) => Some(self.ex(f, o)),
            _ => None,
        };
        match *v.0 {
            N::Over(g, _) => {
                let facts = self.facts(g.file);
                if !facts.py || facts.loose.contains(&g.def) {
                    return None;
                }
                // `x.run = Mock()` earlier in this file.
                if on.is_some() && self.facts(f).stored.contains(&nm(&self.def(g).name)) {
                    return None;
                }
                let given_self = match on.map(|o| *o.0) {
                    None | Some(N::Module(_)) => {
                        // A method by its bare name inside the class body.
                        if self.def(g).owner.is_some() {
                            return None;
                        }
                        false
                    }
                    Some(N::Static(_)) => {
                        let a = facts.accepts.get(self.def(g).funcs.first()?)?;
                        a.on_object && !a.is_class
                    }
                    // `run = some_function` in a class receives the object.
                    Some(N::Inst(..) | N::Super(_)) if self.def(g).owner.is_some() => false,
                    // `Writer | None`: it can only be called on the writer.
                    Some(N::Union(u))
                        if self.def(g).owner.is_some()
                            && u.iter().all(|v| matches!(v.0, N::Inst(..) | N::Prim))
                            && u.iter().any(|v| matches!(v.0, N::Inst(..))) =>
                    {
                        false
                    }
                    _ => return None,
                };
                self.fits_none(g, p, given_self).map(|why| (g, why))
            }
            // `self.item_class(..)`: a subclass may hold another one.
            N::Static(_) if matches!(self.facts(f).exs[e as usize], Ex::Member(o, _) if matches!(self.facts(f).exs[o as usize], Ex::This(_))) => {
                None
            }
            N::Static(g) if self.facts(g.file).py => {
                let v = self.inst(g, &[]);
                let order = self.order(v, 0);
                let mut classes = vec![];
                for v in order {
                    let N::Inst(c, _) = *v.0 else { return None };
                    let odd = self.is_odd(c);
                    let facts = self.facts(c.file);
                    let member = |n: Name| {
                        let s = self.def(c).shape?;
                        facts.shapes[s as usize].members.iter().find(|m| m.name == n)
                    };
                    let k = facts.classes.get(&c.def);
                    if odd || member(DUNDER_NEW).is_some() || facts.protocols.contains(&c.def) {
                        return None;
                    }
                    let init = member(INIT).map(|m| m.def);
                    classes.push((c, init));
                    // Written out here, whatever the classes above it do.
                    if init.is_some() {
                        break;
                    }
                    if k.is_some_and(|k| k.std.is_some() && !k.from_fields || k.meta.is_some()) {
                        return None;
                    }
                }
                let at = classes
                    .iter()
                    .position(|(c, init)| init.is_some() || self.facts(c.file).classes.get(&c.def).is_some_and(|k| k.from_fields));
                let Some(at) = at else {
                    // Nothing but `object()`.
                    let some = p.by_place > 0 || !p.by_name.is_empty();
                    return some.then(|| (g, ("passes arguments, takes none".to_string(), None)));
                };
                if let (c, Some(init)) = classes[at] {
                    let init = Gid { file: c.file, def: init? };
                    if self.facts(c.file).loose.contains(&init.def) {
                        return None;
                    }
                    return self.fits_none(init, p, false).map(|why| (g, why));
                }
                // The fields, those of the furthest base first.
                let mut a = Accepts::default();
                for (c, _) in classes[at..].iter().rev() {
                    let Some(k) = self.facts(c.file).classes.get(&c.def).filter(|k| k.from_fields) else { continue };
                    for x in &k.fields {
                        match a.params.iter_mut().find(|y| y.name == x.name) {
                            Some(y) => *y = x.clone(),
                            None => a.params.push(x.clone()),
                        }
                    }
                }
                mismatch(&a, p, false).map(|why| (g, why))
            }
            _ => None,
        }
    }

    /// No signature of `g` takes this call: why the last one does not.
    fn fits_none(&self, g: Gid, p: &Passed, given_self: bool) -> Option<Why> {
        let mut why = None;
        for fx in &self.def(g).funcs {
            why = Some(mismatch(self.facts(g.file).accepts.get(fx)?, p, given_self)?);
        }
        why
    }

    /// Python: does a built-in type lack `name`? `None` for anything else.
    fn builtin_lacks(&self, v: V<'a>, name: Name) -> Option<bool> {
        let list = match v.0 {
            N::Str | N::Lit(_) => ".str",
            N::Std(Std::Array | Std::Tuple | Std::Set, _) => ".list",
            N::Std(Std::Map, _) => ".map",
            _ => return None,
        };
        // A generator, late or not, is seen as a list.
        Some(!PY_STD[&nm(list)].contains(&name) && !self.on_py_object.contains(&name) && name != AITER)
    }

    /// Python: may something have made another class of `c`?
    fn is_odd(&mut self, c: Gid) -> bool {
        let Some(k) = self.facts(c.file).classes.get(&c.def) else { return false };
        k.odd
            || k.meta.is_some_and(|m| {
                // A metaclass that is written out, and sets nothing by a computed name.
                let N::Static(m) = *self.ex(c.file, m).0 else { return true };
                let v = self.inst(m, &[]);
                let line = self.order(v, 0);
                let odd = |v: &V| match *v.0 {
                    N::Inst(g, _) => self.facts(g.file).dynamic || self.facts(g.file).classes.get(&g.def).is_some_and(|k| k.odd),
                    _ => true,
                };
                line.iter().any(odd)
            })
            || k.remade.iter().any(|(deco, class)| {
                let v = self.ex(c.file, *deco);
                // `def mark(cls): ..; return cls`
                if let N::Over(g, _) = *v.0
                    && let [fx] = self.def(g).funcs[..]
                {
                    let facts = self.facts(g.file);
                    let fun = &facts.funcs[fx as usize];
                    let first = |e: &ExId| match facts.exs[*e as usize] {
                        Ex::Param(of, i) => of == fx && i == 0,
                        Ex::Sym(s) => fun.params.first().is_some_and(|p| p.0 == Some(s)) || matches!(facts.syms[s as usize].src, SymSrc::Init(e) if matches!(facts.exs[e as usize], Ex::Param(of, 0) if of == fx)),
                        _ => false,
                    };
                    if !fun.rets.is_empty() && fun.rets.iter().all(first) {
                        return false;
                    }
                }
                let made = self.call(v, c.file, class, &[]);
                !matches!(*made.0, N::Static(g) if g == c)
            })
    }

    /// Python: `v` has no attribute `name`, and nothing can have added it.
    fn py_lacks(&mut self, g: Gid, name: Name) -> bool {
        let v = self.inst(g, &[]);
        self.order(v, 0).iter().all(|v| {
            let N::Inst(c, _) = *v.0 else { return self.builtin_lacks(*v, name) == Some(true) };
            let facts = self.facts(c.file);
            let k = facts.classes.get(&c.def);
            // What a library keeps to itself is not in its description.
            let path = &self.files[c.file as usize].path;
            if is_hidden(name) && !self.any_stored && path.ends_with(".pyi") {
                return false;
            }
            if let Some(m) = crate::outside::std_name(path)
                && PY_UNSAID.get(&*format!("{m}.{}", self.def(c).name)).is_some_and(|n| n.contains(&name))
            {
                return false;
            }
            if self.is_odd(c)
                || k.is_some_and(|k| {
                    k.open && !self.any_stored && self.amb.members.contains(&name) || k.std.is_some_and(|s| PY_STD[&nm(s)].contains(&name))
                })
            {
                return false;
            }
            // `Model.objects` may come from the metaclass.
            if let Some(m) = k.and_then(|k| k.meta)
                && let N::Static(m) = *self.ex(c.file, m).0
                && !self.py_lacks(m, name)
            {
                return false;
            }
            self.opened |= k.is_some_and(|k| k.open);
            self.def(c).shape.is_some_and(|s| {
                facts.shapes[s as usize].members.iter().all(|m| m.name != name && !matches!(m.name, GETATTR | GETATTRIBUTE))
            })
        })
    }

    /// Python: nothing in module `f` can be called `name`.
    fn py_module_lacks(&self, f: u32, name: Name) -> bool {
        let facts = self.facts(f);
        let std = crate::outside::std_name(&self.files[f as usize].path);
        matches!(self.export(f, name), Exported::Missing)
            && std.is_none_or(|s| std_lacks(&s, name))
            && !makes_names(self.files, f, 0)
            && !self.amb.submodules.contains_key(&(f, name))
            && !facts.open
            && closed(self.files, f, 0)
    }

    /// Python: the name of the outside module this value is.
    fn std_module(&self, f: u32, e: ExId) -> Option<String> {
        let facts = self.facts(f);
        let spec = match &facts.exs[e as usize] {
            Ex::Module(spec) => spec,
            Ex::Sym(s) => match &facts.syms[*s as usize].src {
                SymSrc::Import(spec, ImportName::Namespace) if facts.syms[*s as usize].defs.is_empty() => spec,
                _ => return None,
            },
            Ex::Member(o, name) => {
                let up = self.std_module(f, *o)?;
                let sub = PY_PARTS.iter().find(|(m, n, _)| *m == up && *n == *name)?;
                return Some(sub.2.to_string());
            }
            _ => return None,
        };
        (self.dest(f, spec) == Dest::External).then(|| spec.to_string())
    }

    /// Is this a member that cannot be there? Only when the whole type is known.
    fn is_absent(&mut self, f: u32, r: &Ref) -> bool {
        let facts = self.facts(f);
        let (v, name) = match r.target {
            // Of several variants of a type, this file may see another one.
            Target::Ex(e)
                if facts.go
                    && !facts.built
                    && matches!(facts.exs[e as usize], Ex::Member(_, n) | Ex::Field(_, n) if self.amb.members.contains(&n)) =>
            {
                return false;
            }
            Target::Ex(_) if facts.no_private.contains(&r.pos) => return true,
            Target::Ex(e) => {
                if let Ex::Field(on, name) = facts.exs[e as usize] {
                    let v = self.ex(f, on);
                    return self.go_has_fields(v) && self.has_not(v, name) && !self.limited && !self.tainted;
                }
                // `map[string]int{Nmae: 1}`
                if let Ex::MapKey(on, key, _) = facts.exs[e as usize] {
                    let v = self.ex(f, on);
                    let named = matches!(facts.exs[key as usize], Ex::Global(n) if !matches!(n, GO_TRUE | GO_FALSE | GO_NIL | GO_IOTA));
                    return named && matches!(self.under(v).0, N::Std(..)) && go::undeclared(self.files, f, r);
                }
                let Ex::Member(o, name) = facts.exs[e as usize] else {
                    return false;
                };
                // `this` in an object literal is whatever the object is given to.
                if matches!(facts.exs[o as usize], Ex::This(ThisCtx::Shape(_) | ThisCtx::None)) {
                    return false;
                }
                // `import("x").then(..)`, also where `x` has `export = value`.
                if matches!(facts.exs[o as usize], Ex::Module(_)) && matches!(name, THEN | CATCH | FINALLY) {
                    return false;
                }
                // Anyone may add to those, and one is there to ask what is.
                if !facts.py && !facts.go && self.is_global_this(f, o) {
                    return false;
                }
                if facts.py {
                    if self.on_py_object.contains(&name) || !self.any_stored && self.amb.stored.contains(&name) {
                        return false;
                    }
                    // `os.nothing`, `os.path.nothing`
                    if matches!(facts.exs[o as usize], Ex::Global(_)) {
                        return false;
                    }
                    if let Some(spec) = self.std_module(f, o) {
                        return std_lacks(&spec, name);
                    }
                    // A mixin uses what the classes it is mixed into have, and a test
                    // knows which subclass it was given.
                    let in_test = crate::extract::is_test_path(&self.files[f as usize].path);
                    let on_self = matches!(facts.exs[o as usize], Ex::This(_) | Ex::Super(_));
                    if !self.any_stored {
                        let v = self.ex(f, o);
                        let vs = if let N::Union(u) = v.0 { u } else { std::slice::from_ref(self.arena.alloc(v)) };
                        let has = |v: &V| match *v.0 {
                            // What is said to be a `Shape` may well be a `Circle`.
                            N::Inst(g, _) | N::Static(g) | N::Super(g) => self.amb.kin.get(&g).is_some_and(|k| k.contains(&name)),
                            N::Module(_) => false,
                            _ if !on_self && !in_test => false,
                            _ => self.amb.members.contains(&name),
                        };
                        if vs.iter().any(has) {
                            return false;
                        }
                        let any = |v: &V| matches!(*v.0, N::Inst(g, _) | N::Static(g) | N::Super(g) if self.amb.kin.get(&g).is_some_and(|k| k.contains(&ANYTHING)));
                        self.opened |= vs.iter().any(any);
                        // `p.db.filename`, where a test gave `p` a `db` of its own.
                        let from_outside = |v: &V| matches!(*v.0, N::Inst(g, _) if g.file as usize >= self.amb.own);
                        if in_test && matches!(facts.exs[o as usize], Ex::Member(..)) && vs.iter().any(from_outside) {
                            return false;
                        }
                    }
                }
                if let Ex::Global(g) = facts.exs[o as usize]
                    && !facts.go
                {
                    return !self.amb.globals.contains_key(&g)
                        && !self.on_any_object.contains(&name)
                        && !matches!(name, N_NAME | PROTOTYPE | LENGTH | BIND | CALL | APPLY)
                        && match self.amb.lib.get(if g == ARGUMENTS { &I_ARGUMENTS } else { &g }) {
                            Some(_) => {
                                let v = self.ex(f, o);
                                self.has_not(v, name) && !self.limited && !self.tainted
                            }
                            None => self.lib.statics.get(&g).is_some_and(|m| !m.contains(&name)),
                        };
                }
                // A check may have narrowed it to a type that has this, if any does.
                if self.checks(f, o, Some(name)) {
                    let v = self.ex(f, o);
                    // Whatever is checked, a string stays one.
                    let text = |v: &V| matches!(v.0, N::Str | N::Lit(_));
                    let is_text = !facts.py && !facts.go && (text(&v) || matches!(v.0, N::Union(u) if u.iter().all(text)));
                    let known_far = |x: &Self| x.amb.far_members.contains(&name);
                    if self.amb.members.contains(&name) || !is_text && !self.is_ours(v, 0) && (facts.py || facts.go || known_far(self)) {
                        return false;
                    }
                }
                let v = self.ex(f, o);
                // Installed packages are read as this system sees them.
                if facts.go && !facts.built && matches!(*v.0, N::Inst(g, _) | N::Static(g) if g.file as usize >= self.amb.own) {
                    return false;
                }
                (v, name)
            }
            Target::Key(s, name) => {
                let sh = &facts.shapes[s as usize];
                let Some(c) = sh.ctx else { return false };
                if sh.cast || sh.open || !facts.py && !facts.go && self.is_loose(f, c, false) {
                    return false;
                }
                if self.is_inferred(f, c) || self.is_beside_any(f, s) {
                    return false;
                }
                let v = self.expected(f, c);
                // Another key has to fit, or the type is only a generic's lower bound.
                if let Ctx::Attrs(_) = facts.ctxs[c as usize]
                    && (self.files[f as usize].jsx.as_deref() != Some("react/jsx-runtime")
                        || self.jsx(f, nm("IntrinsicAttributes")).is_none())
                {
                    return false;
                }
                self.lone = !sh.members.iter().any(|m| m.name != name && !self.member_defs(v, m.name).0.is_empty());
                if self.lone && (facts.py || facts.go || self.is_choice(f, c))
                    || !facts.py && !facts.go && self.is_read_off(f, c, self.lone)
                {
                    return false;
                }
                (v, name)
            }
            Target::Ty(t) => {
                let Ty::Qual(q, name, _) = facts.tys[t as usize] else {
                    return false;
                };
                let within = self.left_of(f, q);
                return !matches!(within, Exported::Missing) && matches!(self.inside(within, name), Exported::Missing);
            }
            _ => return false,
        };
        !self.amb.outside_members.contains(&name)
            && !self.on_any_object.contains(&name)
            && (self.has_not(v, name) || !facts.py && !facts.go && self.is_written_blank(f, r))
            && !self.limited
            && !self.tainted
    }

    /// Is an object literal here free to have more than its type says, or (`less`) to
    /// lack some of it? `{ a: {..} } as T`; and what a function gives back is only
    /// held against a type that is written on it.
    fn is_loose(&self, f: u32, c: CtxIx, less: bool) -> bool {
        let facts = self.facts(f);
        let mut c = c;
        for _ in 0..32 {
            c = match facts.ctxs[c as usize] {
                Ctx::Elem(up) => up,
                Ctx::Attrs(_) => return false,
                Ctx::Prop(s, _) | Ctx::Slot(s) => {
                    let sh = &facts.shapes[s as usize];
                    match sh.ctx {
                        _ if sh.cast => return true,
                        Some(c) => c,
                        None => return false,
                    }
                }
                Ctx::Ret(fx) => return !less && facts.funcs[fx as usize].ret.is_none(),
                _ => return false,
            };
        }
        true
    }

    /// Does this context come from a call with several signatures? Which one is
    /// meant is then a guess.
    fn is_choice(&mut self, f: u32, c: CtxIx) -> bool {
        let facts = self.facts(f);
        let up = match facts.ctxs[c as usize] {
            Ctx::Ty(_) | Ctx::To(_) | Ctx::Held(_) => return false,
            Ctx::Elem(up) => Some(up),
            Ctx::Attrs(call) => {
                let Ex::Call(c, ..) = facts.exs[call as usize] else { return true };
                let v = self.ex(f, c);
                return !self.one_way(v, 0);
            }
            Ctx::Prop(s, _) | Ctx::Slot(s) => facts.shapes[s as usize].ctx,
            Ctx::Ret(fx) if facts.funcs[fx as usize].ret.is_some() => return false,
            Ctx::Ret(fx) => facts.funcs[fx as usize].ctx,
            Ctx::Arg(call, _) => {
                let (Ex::Call(callee, ref args, _) | Ex::New(callee, ref args, _)) = facts.exs[call as usize] else {
                    return true;
                };
                let spread = args.iter().any(|a| matches!(facts.exs[*a as usize], Ex::Unknown));
                let argc = (!spread).then_some(args.len());
                if self.is_inferred(f, c) {
                    return true;
                }
                let mut v = self.ex(f, callee);
                if let N::Static(g) = *v.0 {
                    v = self.constructor(g);
                }
                let (at, fs) = match *v.0 {
                    N::Fn(..) | N::StdFn(Std::Array, PUSH | UNSHIFT, _) => return false,
                    N::Over(g, _) => (g.file, &self.def(g).funcs),
                    N::Shape(f, s, _) => (f, &self.facts(f).shapes[s as usize].calls),
                    N::Inst(g, _) if let Some(s) = self.def(g).shape => (g.file, &self.facts(g.file).shapes[s as usize].calls),
                    _ => return true,
                };
                let Some(n) = argc else { return fs.len() != 1 };
                // Those that take another number of arguments are not in question.
                let takes = |fx: &&FnIx| {
                    let fun = &self.facts(at).funcs[**fx as usize];
                    n >= fun.required as usize && (fun.rest || n <= fun.params.len())
                };
                return fs.iter().filter(takes).count() != 1;
            }
        };
        up.is_none_or(|c| self.is_choice(f, c))
    }

    /// Is this somewhere in an argument whose type is `T`, for the call to find out?
    /// Then it fits whatever it is.
    fn is_inferred(&mut self, f: u32, c: CtxIx) -> bool {
        let facts = self.facts(f);
        if facts.py || facts.go {
            return false;
        }
        match facts.ctxs[c as usize] {
            Ctx::Elem(up) => self.is_inferred(f, up),
            Ctx::Prop(s, _) | Ctx::Slot(s) => facts.shapes[s as usize].ctx.is_some_and(|c| self.is_inferred(f, c)),
            Ctx::Arg(call, i) => {
                let (Ex::Call(callee, _, targs) | Ex::New(callee, _, targs)) = &facts.exs[call as usize] else { return false };
                if !targs.is_empty() {
                    return false;
                }
                let mut v = self.ex(f, *callee);
                // `class Event<T extends Data> { constructor(data: T) }`
                let mut of_class: &[SymIx] = &[];
                if let N::Static(g) = *v.0 {
                    v = self.constructor(g);
                    of_class = &self.def(g).tparams;
                }
                let (at, fs) = self.signatures(v);
                let there = self.facts(at);
                fs.iter().map(|fx| &there.funcs[*fx as usize]).any(|fun| {
                    let Some((_, Some(t))) = fun.params.get(i as usize) else { return false };
                    fun.tparams.iter().chain(of_class).any(|tp| self.is_bare_list(at, *t, *tp))
                })
            }
            _ => false,
        }
    }

    /// Does what a call takes here depend on what it is given? Its type may then have any key.
    fn is_read_off(&mut self, f: u32, c: CtxIx, one: bool) -> bool {
        let facts = self.facts(f);
        match facts.ctxs[c as usize] {
            Ctx::Elem(up) => self.is_read_off(f, up, one),
            Ctx::Prop(s, _) | Ctx::Slot(s) => facts.shapes[s as usize].ctx.is_some_and(|c| self.is_read_off(f, c, one)),
            Ctx::Arg(call, i) => {
                let (Ex::Call(callee, _, targs) | Ex::New(callee, _, targs)) = &facts.exs[call as usize] else { return true };
                let mut v = self.ex(f, *callee);
                let mut of_class: &[SymIx] = &[];
                if let N::Static(g) = *v.0 {
                    v = self.constructor(g);
                    of_class = &self.def(g).tparams;
                }
                let (at, fs) = self.signatures(v);
                let there = self.facts(at);
                // Of several signatures, any may be the one that is meant.
                targs.is_empty()
                    && (one || fs.len() > 1)
                    && fs.iter().map(|fx| &there.funcs[*fx as usize]).any(|fun| {
                        let t = fun.params.get(i as usize).or(fun.params.last().filter(|_| fun.rest)).and_then(|p| p.1);
                        t.is_none_or(|t| fun.tparams.iter().chain(of_class).any(|tp| self.mentions(at, t, *tp, 0)))
                    })
            }
            _ => false,
        }
    }

    /// The functions `v` may be, and the file they are in.
    fn signatures(&self, v: V<'a>) -> (u32, &'a [FnIx]) {
        let copy = |fs: &[FnIx]| self.arena.alloc_slice_copy(fs) as &[FnIx];
        match *v.0 {
            N::Fn(at, fx, _) => (at, copy(&[fx])),
            N::Over(g, _) => (g.file, copy(&self.def(g).funcs)),
            N::Shape(at, s, _) => (at, copy(&self.facts(at).shapes[s as usize].calls)),
            // `interface Hook { (key: string): Response }`
            N::Inst(g, _) if !self.py && !self.go => {
                (g.file, self.def(g).shape.map_or(&[], |s| copy(&self.facts(g.file).shapes[s as usize].calls)))
            }
            _ => (0, &[]),
        }
    }

    /// Is there exactly one way to call `v`, as a JSX tag?
    fn one_way(&mut self, v: V<'a>, d: u32) -> bool {
        match *v.0 {
            N::Fn(..) => true,
            // Members a class has defaults for need not be given.
            N::Static(g) => {
                let v = self.v(N::Static(g));
                self.member_defs(v, nm("defaultProps")).0.is_empty()
            }
            N::Over(g, _) => self.def(g).funcs.len() == 1,
            N::Shape(f, s, _) => self.facts(f).shapes[s as usize].calls.len() == 1,
            N::Inst(g, a) if d < 6 => {
                let Some(s) = self.def(g).shape else { return false };
                match self.facts(g.file).shapes[s as usize].calls.len() {
                    0 => {
                        let env = self.bind(g.file, &self.def(g).tparams, a);
                        let bases = self.bases(g, env);
                        bases.len() == 1 && self.one_way(bases[0], d + 1)
                    }
                    n => n == 1,
                }
            }
            _ => false,
        }
    }

    /// What `<div>` or `<Component>` may be given, for the call it stands for.
    fn props(&mut self, f: u32, call: ExId) -> V<'a> {
        let facts = self.facts(f);
        let Ex::Call(c, args, targs) = &facts.exs[call as usize] else { return self.unknown };
        // A component in a file of its own.
        if let Some(g) = self.resolve(f, Target::Ex(*c)).0.first().copied()
            && self.def(g).kind == Kind::Component
        {
            return self.facts(g.file).props.map_or(self.ext, |p| self.ex(g.file, p));
        }
        let v = self.ex(f, *c);
        let props = match *v.0 {
            _ if matches!(facts.exs[*c as usize], Ex::Tag(_)) => v,
            N::Static(g) => {
                let me = self.inst(g, &[]);
                self.member_value(me, nm("props"))
            }
            _ => self.arg_type(v, 0, f, args, targs, None),
        };
        match self.jsx(f, nm("IntrinsicAttributes")) {
            Some(any) if !matches!(props.0, N::Unknown | N::Ext | N::Prim) => {
                let l = self.list(&[props, any]);
                self.v(N::Inter(l))
            }
            _ => props,
        }
    }

    /// `JSX.name`, of the library this file's tags are made with.
    fn jsx(&mut self, f: u32, name: Name) -> Option<V<'a>> {
        if let Some(v) = self.jsx_memo.get(&(f, name)) {
            return *v;
        }
        let space = nm("JSX");
        let facts = self.facts(f);
        let mut spaces: Vec<Exported> = vec![];
        if let Some(Dest::File(d)) = self.files[f as usize].jsx.as_ref().map(|s| self.dest(f, s)) {
            spaces.push(self.export(d, space));
        }
        for maker in ["React", "h", "jsx"] {
            if let Some(s) = facts.syms.iter().position(|s| &*s.name == maker) {
                let m = self.sym_target(f, s as u32);
                spaces.push(self.inside(m, space));
            }
        }
        for all in [&self.amb.globals, &self.amb.lib] {
            spaces.extend(all.get(&space).map(|ds| Exported::Defs(ds.clone())));
        }
        let mut found = None;
        for s in spaces {
            if let Exported::Defs(ds) = self.inside(s, name)
                && !ds.is_empty()
            {
                found = Some(self.named(&ds, &[]));
                break;
            }
        }
        self.jsx_memo.insert((f, name), found);
        found
    }

    /// `T | undefined`: the `T`.
    fn present(&self, v: V<'a>) -> V<'a> {
        let N::Union(u) = *v.0 else { return v };
        let mut some = u.iter().filter(|v| !matches!(v.0, N::Prim));
        match (some.next(), some.next()) {
            (Some(one), None) if !self.py && !self.go => *one,
            _ => v,
        }
    }

    /// Members an object written for `v` cannot leave out.
    fn required(&mut self, v: V<'a>, d: u32) -> Option<Vec<(Name, Gid)>> {
        let v = self.present(v);
        if self.deep() {
            return None;
        }
        if d > 8 {
            return None;
        }
        let own = |x: &Self, f: u32, s: ShapeIx| {
            let ms = x.facts(f).shapes[s as usize].members.iter();
            ms.filter(|m| !m.optional && !m.is_static).filter_map(|m| Some((m.name, Gid { file: f, def: m.def? }))).collect::<Vec<_>>()
        };
        match *v.0 {
            N::Shape(f, s, _) => Some(own(self, f, s)),
            N::Inst(g, a) if matches!(self.def(g).kind, Kind::Interface | Kind::Type) => {
                let mut out = vec![];
                for g in std::iter::once(g).chain(self.amb.adds.get(&g).into_iter().flatten().copied()) {
                    if let Some(s) = self.def(g).shape {
                        out.extend(own(self, g.file, s));
                    }
                }
                let env = self.bind(g.file, &self.def(g).tparams, a);
                for b in self.bases(g, env) {
                    // A member declared again closer by decides whether it is optional.
                    let shape = self.def(g).shape.map(|s| &self.facts(g.file).shapes[s as usize].members);
                    let near = |n: Name| shape.is_some_and(|ms| ms.iter().any(|m| m.name == n));
                    out.extend(self.required(b, d + 1).unwrap_or_default().into_iter().filter(|(n, _)| !near(*n)));
                }
                Some(out)
            }
            N::Inter(u) if u[0] == self.unknown => None,
            N::Inter(u) => {
                let mut out = vec![];
                for v in u {
                    out.extend(self.required(*v, d + 1).unwrap_or_default());
                }
                Some(out)
            }
            _ => None,
        }
    }

    /// Python: `x.a = 1` where no class says that `x` has an `a`.
    fn is_only_assigned(&mut self, f: u32, r: &Ref) -> bool {
        self.start();
        self.any_stored = true;
        let yes = self.is_absent(f, r);
        self.any_stored = false;
        yes && !self.limited && !self.tainted
    }

    /// Python: a mixin counts on what the classes it is mixed with have.
    fn is_beside(&mut self, f: u32, r: &Ref) -> bool {
        let Target::Ex(e) = r.target else { return false };
        let Ex::Member(o, name) = self.facts(f).exs[e as usize] else { return false };
        let (N::Inst(g, _) | N::Static(g)) = *self.ex(f, o).0 else { return false };
        self.amb.beside.get(&g).is_some_and(|b| b.contains(&name))
    }

    /// Python: `shape.area()`, where `Shape` has none and `Circle` does. Not for one that
    /// was made right here, which is a `Shape` and nothing more.
    fn is_varied(&mut self, f: u32, r: &Ref) -> bool {
        let facts = self.facts(f);
        let Target::Ex(e) = r.target else { return false };
        let Ex::Member(mut o, name) = facts.exs[e as usize] else { return false };
        let (N::Inst(g, _) | N::Static(g)) = *self.ex(f, o).0 else { return false };
        if !self.amb.kin.get(&g).is_some_and(|k| k.contains(&name)) {
            return false;
        }
        for _ in 0..4 {
            match facts.exs[o as usize] {
                Ex::Sym(s) if let SymSrc::Init(e) = facts.syms[s as usize].src => o = e,
                Ex::Call(c, ..) => return !matches!(self.ex(f, c).0, N::Static(_)),
                _ => break,
            }
        }
        true
    }

    fn is_inherited(&mut self, f: u32, r: &Ref) -> bool {
        let Target::Ex(e) = r.target else {
            return false;
        };
        let Ex::Member(o, name) = self.facts(f).exs[e as usize] else {
            return false;
        };
        let v = self.ex(f, o);
        match *v.0 {
            // `class Headers(Mapping)` still has `keys` after its own is gone.
            N::Inst(g, _) | N::Static(g) if self.facts(g.file).py => {
                let v = self.inst(g, &[]);
                !self.order(v, 0).iter().any(|v| match *v.0 {
                    N::Inst(c, _) => {
                        self.facts(c.file).classes.get(&c.def).and_then(|k| k.std).is_some_and(|s| PY_STD[&nm(s)].contains(&name))
                    }
                    _ => self.builtin_lacks(*v, name) == Some(false),
                }) && !self.on_py_object.contains(&name)
                    && !self.django_makes(v, name)
            }
            N::Inst(g, _) | N::Static(g) if self.facts(g.file).go => false,
            N::Inst(g, _) | N::Static(g) => self.def(g).kind == Kind::Class && !self.amb.outside.contains(&g),
            _ => false,
        }
    }

    /// Is all that is open about this class that the runtime adds to `Error` and its like?
    fn is_on_shared(&mut self, f: u32, r: &Ref) -> bool {
        let Target::Ex(e) = r.target else { return false };
        let facts = self.facts(f);
        let Ex::Member(o, _) = facts.exs[e as usize] else { return false };
        if facts.py || facts.go || self.amb.added_to.is_empty() || self.is_narrowed(f, o) {
            return false;
        }
        let (mut v, mut n) = (self.ex(f, o), 0);
        while let N::Inst(g, args) = *v.0 {
            if self.amb.added_to.contains(&g) {
                return n > 0;
            }
            if self.def(g).kind != Kind::Class || n > 8 {
                return false;
            }
            let env = self.bind(g.file, &self.def(g).tparams, args);
            let [up] = self.bases(g, env)[..] else { return false };
            (v, n) = (up, n + 1);
        }
        false
    }

    fn is_partial(&mut self, f: u32, r: &Ref) -> bool {
        let Target::Ex(e) = r.target else {
            return false;
        };
        let Ex::Member(o, name) = self.facts(f).exs[e as usize] else {
            return false;
        };
        // Where checks have told halves apart, those that are surely left.
        let (o, known): (ExId, &[(Cond, bool)]) = match &self.facts(f).exs[o as usize] {
            Ex::Sorted(o, known) => (*o, known),
            _ if self.is_sorted(f, o) => return false,
            _ => (o, &[]),
        };
        let v = self.ex(f, o);
        let N::Union(u) = *v.0 else { return false };
        u.iter().any(|v| self.has_not(*v, name) && self.may_be(*v, known) == Some(true))
            && !self.is_narrowed(f, o)
            && !self.limited
            && !self.tainted
    }

    /// `xs.filter(x => x.kind === "a")`: of a union, the halves that can be so.
    fn those_told(&mut self, v: V<'a>, f: u32, args: &'g [ExId]) -> V<'a> {
        let facts = self.facts(f);
        let (N::Union(u), Some(Ex::Fn(fx))) = (v.0, args.first().map(|a| &facts.exs[*a as usize])) else { return v };
        let Some(c) = &facts.funcs[*fx as usize].tells else { return v };
        let known = [((**c).clone(), true)];
        let left: Vec<V> = u.iter().filter(|h| self.may_be(**h, &known) != Some(false)).copied().collect();
        if left.is_empty() { v } else { self.union(left) }
    }

    /// Is this half of a union left where all of this is known? `None`: cannot tell.
    fn may_be(&mut self, half: V<'a>, known: &[(Cond, bool)]) -> Option<bool> {
        let mut sure = Some(true);
        for (c, yes) in known {
            let can = self.can_be(half, c);
            if can & if *yes { CAN_HOLD } else { CAN_FAIL } == 0 && can & UNCLEAR == 0 {
                return Some(false);
            }
            if can & UNCLEAR != 0 {
                sure = None;
            }
        }
        sure
    }

    /// Whether condition `c` can hold of this half, can fail, or cannot be told.
    fn can_be(&mut self, half: V<'a>, c: &Cond) -> u8 {
        let both = CAN_HOLD | CAN_FAIL;
        let (name, asks) = match c {
            Cond::Other => return both,
            Cond::Unclear => return both | UNCLEAR,
            Cond::Not(c) => {
                let can = self.can_be(half, c);
                return can & UNCLEAR | (can & CAN_HOLD) << 1 | (can & CAN_FAIL) >> 1;
            }
            Cond::Both(cs) => {
                let (a, b) = (self.can_be(half, &cs[0]), self.can_be(half, &cs[1]));
                return (a | b) & (UNCLEAR | CAN_FAIL) | a & b & CAN_HOLD;
            }
            Cond::Either(cs) => {
                let mut all = CAN_FAIL;
                for c in cs {
                    let one = self.can_be(half, c);
                    all = (all | one) & (UNCLEAR | CAN_HOLD) | all & one & CAN_FAIL;
                }
                return all;
            }
            Cond::Is(n, _) | Cond::Flag(n, _) | Cond::Has(n) => (*n, c),
        };
        let vague = both | UNCLEAR;
        let l = self.lookup(half, name);
        let [(_, HitSrc::Member(f, s, i, env))] = l.hits[..] else { return vague };
        let facts = self.facts(f);
        let m = &facts.shapes[s as usize].members[i];
        let Some(t) = m.ty.filter(|_| !m.accessor) else { return vague };
        let truth = facts.truths.get(&t).copied();
        let is = |b: bool| if b { CAN_HOLD } else { CAN_FAIL };
        let missing = if m.optional { CAN_FAIL } else { 0 };
        match (asks, &facts.tys[t as usize]) {
            (Cond::Is(_, lit), Ty::Lit(n)) => is(n == lit) | missing,
            (Cond::Has(_), Ty::Lit(n)) => is(*n != nm("")) | missing,
            (Cond::Flag(_, b), _) => truth.map_or(vague, |t| is(t == *b) | missing),
            (Cond::Has(_), _) if truth.is_some() => is(truth == Some(true)) | missing,
            (Cond::Is(..), Ty::Str) => both,
            (Cond::Is(_, lit), _) => {
                // `kind: Kind`, `kind: "a" | "b"`
                let v = self.ty(f, t, env);
                let all: &[V] = if let N::Union(u) = v.0 { u } else { &[v] };
                if !all.iter().all(|v| matches!(v.0, N::Lit(_))) {
                    return vague;
                }
                let has = all.iter().any(|v| matches!(v.0, N::Lit(n) if n == lit));
                // It may also be `undefined`, which is not kept.
                CAN_FAIL | if has { CAN_HOLD } else { 0 }
            }
            (_, Ty::Str) => both,
            _ => vague,
        }
    }

    /// `const f = () => {}`
    fn is_fn_sym(&self, f: u32, s: SymIx) -> bool {
        let facts = self.facts(f);
        matches!(facts.syms[s as usize].src, SymSrc::Init(e) if matches!(facts.exs[e as usize], Ex::Fn(_)))
    }

    fn is_sorted(&self, f: u32, e: ExId) -> bool {
        let facts = self.facts(f);
        match &facts.exs[e as usize] {
            Ex::Sym(s) => facts.syms[*s as usize].sorted,
            Ex::Member(o, _) => self.is_sorted(f, *o),
            Ex::Sorted(..) => true,
            _ => false,
        }
    }

    /// `globalThis`, `const g = globalThis`
    fn is_global_this(&self, f: u32, e: ExId) -> bool {
        let facts = self.facts(f);
        match &facts.exs[e as usize] {
            Ex::Global(GLOBAL_THIS | GLOBAL) => true,
            Ex::Sym(s) => {
                matches!(facts.syms[*s as usize].src, SymSrc::Init(i) if matches!(facts.exs[i as usize], Ex::Global(GLOBAL_THIS | GLOBAL)))
            }
            _ => false,
        }
    }

    /// `x ? JSON.parse(y) : {..}` is anything at all.
    fn is_beside_any(&mut self, f: u32, s: ShapeIx) -> bool {
        let facts = self.facts(f);
        let Some(Ex::OneOf(xs)) = facts.either.get(&s).map(|e| &facts.exs[*e as usize]) else { return false };
        xs.iter().any(|x| {
            let v = self.ex(f, *x);
            v == self.unknown || v == self.ext
        })
    }

    /// May a check have found out more about this than its type says?
    fn is_narrowed(&mut self, f: u32, e: ExId) -> bool {
        self.checks(f, e, None)
    }

    /// Is there a check that may have given `e` more, or more than being without `name`?
    fn checks(&mut self, f: u32, e: ExId, name: Option<Name>) -> bool {
        let facts = self.facts(f);
        if facts.checks.is_empty() {
            return false;
        }
        let (mut at, mut path) = (e, vec![]);
        let on = loop {
            match facts.exs[at as usize] {
                Ex::This(c) => break Checked::This(c),
                Ex::Sym(s) => break Checked::Sym(s),
                Ex::Sorted(o, _) => at = o,
                // Here it is known what the check found.
                Ex::Narrowed(o, _) => {
                    if *self.ex(f, o).0 == N::Unknown {
                        return false;
                    }
                    at = o;
                }
                Ex::Member(o, n) => {
                    at = o;
                    path.push(n);
                }
                _ => return false,
            }
        };
        path.reverse();
        // To check a member of something says nothing about all of it, nor about another.
        let about =
            |c: &&Check| c.on == on && c.path.len() <= path.len() && c.path.iter().zip(&path).all(|(a, b)| a.is_none_or(|a| a == *b));
        facts.checks.iter().filter(about).map(|c| (c, c.path.len() < path.len())).any(|(c, deep)| match c.by {
            By::Member => name.is_none(),
            By::In(n) => name.is_none() || deep || n.is_none() || n == name,
            By::Class(x) => {
                let v = self.ex(f, x);
                !matches!((*v.0, name), (N::Static(g), Some(name)) if !deep && {
                    let v = self.inst(g, &[]);
                    self.has_not(v, name)
                })
            }
            By::Call(x) => {
                let v = self.ex(f, x);
                let (at, fs) = self.signatures(v);
                let there = self.facts(at);
                fs.is_empty()
                    || fs.iter().any(|fx| {
                        let fun = &there.funcs[*fx as usize];
                        match fun.ret {
                            // TypeScript finds out by itself what `x => x !== null` tells.
                            None => fun.rets.len() == 1,
                            Some(t) => match there.tys[t as usize] {
                                Ty::Guard(t) => {
                                    let v = self.ty(at, t, &[]);
                                    deep || name.is_none_or(|n| !self.has_not(v, n))
                                }
                                Ty::Unknown => true,
                                _ => false,
                            },
                        }
                    })
            }
        })
    }

    /// `(state: {}) => state.name`, `(x as {}).name`: said in so many words to have nothing.
    fn is_written_blank(&self, f: u32, r: &Ref) -> bool {
        let facts = self.facts(f);
        let Target::Ex(e) = r.target else { return false };
        let Ex::Member(o, _) = facts.exs[e as usize] else { return false };
        let t = match facts.exs[o as usize] {
            Ex::As(t) => t,
            Ex::Sym(s) => match facts.syms[s as usize].src {
                SymSrc::Typed(t) => t,
                _ => return false,
            },
            _ => return false,
        };
        matches!(facts.tys[t as usize], Ty::Shape(s) if facts.shapes[s as usize].is_blank())
    }

    /// `interface Options {}`, `type Props = {}`
    fn is_empty_type(&self, v: V<'a>) -> bool {
        // Written out under a name of its own. Elsewhere `{}` is what a type
        // parameter falls back to, and says that nothing was found.
        if let N::Shape(f, s, _) = *v.0 {
            let (facts, own) = (self.facts(f), (f as usize) < self.amb.own);
            let sh = &facts.shapes[s as usize];
            return own
                && sh.is_blank()
                && sh.owner.is_some_and(|d| {
                    let d = &facts.defs[d as usize];
                    let whole = d.ty.is_some_and(|t| matches!(facts.tys[t as usize], Ty::Shape(x) if x == s));
                    d.kind == Kind::Type && d.tparams.is_empty() && whole
                });
        }
        let N::Inst(g, _) = *v.0 else { return false };
        let d = self.def(g);
        d.kind == Kind::Interface && (g.file as usize) < self.amb.own && d.bases.is_empty() && d.extends.is_none() && d.tparams.is_empty()
            // One that can be called is a function, which has members.
            && d.shape.is_none_or(|s| {
                let s = &self.facts(g.file).shapes[s as usize];
                s.calls.is_empty() && s.news.is_empty()
            })
    }

    fn has_not(&mut self, v: V<'a>, name: Name) -> bool {
        if self.deep() {
            return false;
        }
        match *v.0 {
            // A function and the namespace of its name are one thing.
            N::Union(u) if u.iter().any(|v| matches!(*v.0, N::Static(g) if self.def(g).kind == Kind::Namespace)) => {
                u.iter().all(|v| matches!(v.0, N::Over(g, _) if g.file as usize >= self.amb.own) || self.has_not(*v, name))
            }
            N::Union(u) => {
                // `given || {}`: the empty one says nothing of its own.
                let is_blank = |v: &&V<'a>| {
                    matches!(*v.0, N::Shape(f, s, _) if {
                        self.facts(f).shapes[s as usize].is_blank()
                    })
                };
                let vs: Vec<V> = u.iter().filter(|v| !is_blank(v)).copied().collect();
                (if vs.is_empty() { u } else { &vs }).iter().all(|v| self.has_not(*v, name))
            }
            N::Module(f) if self.facts(f).py => self.py_module_lacks(f, name),
            N::Inst(g, _) | N::Static(g) if self.facts(g.file).py => self.py_lacks(g, name),
            // `(await import("pkg")).default`: a CommonJS package has one without saying so.
            N::Module(f) if name == DEFAULT && f as usize >= self.amb.own => false,
            N::Inst(..) | N::Shape(..) | N::Static(_) | N::Inter(_) if name == DEFAULT && !self.go => false,
            N::Module(f) => matches!(self.export(f, name), Exported::Missing) && !matches!(name, THEN | CATCH | FINALLY),
            N::Inst(g, _) if self.amb.outside.contains(&g) => false,
            // `Intl.Collator.prototype`: what can be called or made is a function.
            N::Shape(..) | N::Inst(..) | N::Inter(..) if self.on_function(name) && self.is_function(v, 0) => false,
            N::Shape(..) | N::Inst(..) | N::Inter(..) | N::Omit(..) => {
                self.keys(v, 0).is_some_and(|k| (!k.is_empty() || self.is_empty_type(v)) && k.binary_search(&name).is_err())
            }
            N::GoError => name != GO_ERROR_METHOD,
            // `module.exports = make; module.exports.json = json`: what such a function carries is listed there.
            N::Over(g, _) if self.is_module_itself(g) => {
                let has = |s: ShapeIx| self.facts(g.file).shapes[s as usize].members.iter().any(|m| m.name == name);
                !self.on_function(name) && !self.def(g).shape.is_some_and(has) && matches!(self.export(g.file, name), Exported::Missing)
            }
            // Go: slices, maps, strings and functions without a name of their own have no members.
            N::Std(..) | N::Str | N::Fn(..) if self.go => true,
            N::Lit(_) if self.go => false,
            N::Static(g) if self.facts(g.file).go => {
                let v = self.inst(g, &[]);
                self.has_not(v, name)
            }
            N::Std(..) | N::Str | N::Lit(_) if self.py => self.builtin_lacks(v, name) == Some(true),
            N::Static(g) => {
                !self.on_function(name)
                    && self.static_keys(g, 0).is_some_and(|k| !k.contains(&name))
                    // `declare module "react" { function useMore(): void }`
                    && (self.def(g).kind != Kind::Namespace || self.amb.modules.keys().all(|k| k.1 != name))
            }
            N::Std(s, _) if s != Std::Record => {
                !matches!(self.digits.get(&name), Some(_)) && self.lib.members.get(&s).is_some_and(|m| !m.contains(&name))
            }
            N::Str | N::Lit(_) => self.lib.members.get(&Std::Str).is_some_and(|m| !m.contains(&name)),
            _ => false,
        }
    }

    fn is_function(&mut self, v: V<'a>, d: u32) -> bool {
        if self.deep() {
            return false;
        }
        let called = |s: &Shape| !s.calls.is_empty() || !s.news.is_empty();
        match *v.0 {
            N::Shape(f, s, _) => called(&self.facts(f).shapes[s as usize]),
            N::Inst(g, a) => {
                let def = self.def(g);
                def.shape.is_some_and(|s| called(&self.facts(g.file).shapes[s as usize]))
                    || d < 6 && {
                        let env = self.bind(g.file, &def.tparams, a);
                        self.bases(g, env).into_iter().any(|b| self.is_function(b, d + 1))
                    }
            }
            N::Inter(u) => u.iter().any(|v| self.is_function(*v, d + 1)),
            _ => false,
        }
    }

    fn on_function(&self, name: Name) -> bool {
        matches!(name, N_NAME | PROTOTYPE | LENGTH | BIND | CALL | APPLY | TO_STRING) || name == nm("arguments") || name == nm("caller")
    }

    /// Names in a namespace, with everything else that is declared under its name.
    fn space_keys(&mut self, g: Gid) -> Option<Vec<Name>> {
        let name = nm(&self.def(g).name);
        let mut all: Vec<Gid> = self
            .facts(g.file)
            .syms
            .iter()
            .find(|s| s.defs.contains(&g.def))
            .map_or(vec![g], |s| s.defs.iter().map(|d| Gid { file: g.file, def: *d }).collect());
        for more in [self.amb.globals.get(&name), self.amb.lib.get(&name)].into_iter().flatten() {
            if more.contains(&g) {
                all.extend(more);
            }
        }
        for g in all.clone() {
            all.extend(self.amb.adds.get(&g).into_iter().flatten());
        }
        all.sort_unstable();
        all.dedup();
        let mut out = vec![];
        for g in all {
            let def = self.def(g);
            match def.kind {
                Kind::Interface | Kind::Type => {}
                // One written here may be given members later: `f.on = ..`.
                Kind::Function if g.file as usize >= self.amb.own => {}
                Kind::Namespace | Kind::Enum => {
                    let sh = &self.facts(g.file).shapes[def.shape? as usize];
                    if sh.open || sh.index.is_some() || !sh.spreads.is_empty() {
                        return None;
                    }
                    out.extend(sh.members.iter().map(|m| m.name));
                }
                _ => return None,
            }
        }
        Some(out)
    }

    /// What a class or enum itself has, when all of it is known.
    fn static_keys(&mut self, g: Gid, d: u32) -> Option<Vec<Name>> {
        if self.deep() {
            return None;
        }
        let def = self.def(g);
        if def.kind == Kind::Namespace {
            return self.space_keys(g);
        }
        let facts = self.facts(g.file);
        // Together with a namespace or a function it is more than its own.
        let mixed = |s: &Sym| {
            s.defs.contains(&g.def)
                && s.defs.iter().any(|d| !matches!(facts.defs[*d as usize].kind, Kind::Class | Kind::Enum | Kind::Interface))
        };
        if d > 16 || !matches!(def.kind, Kind::Class | Kind::Enum) || self.amb.outside.contains(&g) || facts.syms.iter().any(mixed) {
            return None;
        }
        let is_space = |g: &Gid| self.def(*g).kind == Kind::Namespace;
        if self.amb.adds.get(&g).is_some_and(|a| a.iter().any(is_space)) {
            return None;
        }
        let sh = &facts.shapes[def.shape? as usize];
        if sh.open || sh.index.is_some() || !sh.spreads.is_empty() {
            return None;
        }
        let mut out: Vec<Name> = sh.members.iter().filter(|m| m.is_static || def.kind == Kind::Enum).map(|m| m.name).collect();
        if let Some(e) = def.extends {
            let N::Static(b) = *self.ex(g.file, e).0 else { return None };
            out.extend(self.static_keys(b, d + 1)?);
        }
        Some(out)
    }

    /// For `explain`: the part of `v` that keeps its members from all being known.
    fn not_closed(&mut self, v: V<'a>, d: u32) -> Option<String> {
        if d > 8 || self.keys(v, 0).is_some() {
            return None;
        }
        let parts: Vec<(String, V<'a>)> = match *v.0 {
            N::Inst(g, a) => {
                let more = self.amb.adds.get(&g).cloned().unwrap_or_default();
                let mut out = vec![];
                for g in std::iter::once(g).chain(more) {
                    let env = self.bind(g.file, &self.def(g).tparams, a);
                    let at = format!("{} in {}:{}", self.def(g).name, self.files[g.file as usize].path, self.def(g).line);
                    out.extend(self.bases(g, env).into_iter().map(|b| (at.clone(), b)));
                }
                out
            }
            N::Inter(u) | N::Union(u) => u.iter().map(|v| (String::new(), *v)).collect(),
            _ => vec![],
        };
        for (at, p) in parts {
            if self.keys(p, 0).is_none() {
                return Some(format!(
                    "{at} > {}",
                    self.not_closed(p, d + 1).unwrap_or_else(|| format!("{p:?}").chars().take(200).collect())
                ));
            }
        }
        Some("its own members".into())
    }

    /// Names of the members of `v`, when all of them are known.
    fn keys(&mut self, v: V<'a>, d: u32) -> Option<Vec<Name>> {
        if self.deep() {
            return None;
        }
        if d > 16 {
            return None;
        }
        let own = |x: &mut Self, f: u32, s: ShapeIx| {
            let sh = &x.facts(f).shapes[s as usize];
            if sh.index.is_some() && !sh.by_number || sh.open {
                return None;
            }
            let mut ks: Vec<Name> = sh.members.iter().filter(|m| !m.is_static).map(|m| m.name).collect();
            for e in &sh.spreads {
                // A check may have found out more.
                if !x.py && !x.go && x.is_narrowed(f, *e) {
                    return None;
                }
                let v = x.ex(f, *e);
                ks.extend(x.keys(v, d + 1)?);
            }
            Some(ks)
        };
        let mut out = match *v.0 {
            N::Shape(f, s, _) => own(self, f, s)?,
            N::Inst(g, _) if self.amb.added_to.contains(&g) => return None,
            N::Inst(g, a) => {
                let mut ks = if self.amb.core.contains(&g) { CORE_MORE.map(nm).to_vec() } else { vec![] };
                let more = self.amb.adds.get(&g).map_or(&[][..], |a| a);
                for g in std::iter::once(g).chain(more.iter().copied()) {
                    if let Some(s) = self.def(g).shape {
                        ks.extend(own(self, g.file, s)?);
                    }
                }
                for m in more {
                    let env = self.bind(m.file, &self.def(*m).tparams, a);
                    for b in self.bases(*m, env) {
                        ks.extend(self.keys(b, d + 1)?);
                    }
                }
                let env = self.bind(g.file, &self.def(g).tparams, a);
                // What a class says it implements it still has to have.
                let at = self.facts(g.file);
                let promised = if self.def(g).kind == Kind::Class && !at.py && !at.go { self.def(g).bases.len() } else { 0 };
                let bases = self.bases(g, env);
                for b in &bases[..bases.len() - promised] {
                    ks.extend(self.keys(*b, d + 1)?);
                }
                if self.facts(g.file).go && self.def(g).ty.is_some() {
                    let u = self.under(v);
                    if !matches!(u.0, N::Std(..) | N::Str | N::Prim | N::Fn(..)) {
                        ks.extend(self.keys(u, d + 1)?);
                    }
                }
                ks
            }
            N::Inter(u) => {
                let mut ks = vec![];
                for v in u {
                    // `A & (B | C)`: whichever it is.
                    for v in if let N::Union(w) = v.0 { w } else { std::slice::from_ref(v) } {
                        ks.extend(self.keys(*v, d + 1)?);
                    }
                }
                ks
            }
            N::Omit(v, names) => {
                let mut ks = self.keys(v, d + 1)?;
                ks.retain(|k| !names.contains(k));
                ks
            }
            N::Mapped(f, t, env) => {
                let Ty::MapOver(_, c, _) = self.facts(f).tys[t as usize] else {
                    return None;
                };
                let c = self.ty(f, c, env);
                literals(c)?
            }
            N::Std(Std::Record, a) => literals(*a.first()?)?,
            // `interface Match extends Array<string>`
            N::Std(s, _) if d > 0 => self.lib.members.get(&s)?.iter().copied().collect(),
            N::GoError => vec![GO_ERROR_METHOD],
            _ => return None,
        };
        out.sort_unstable();
        out.dedup();
        Some(out)
    }

    /// What a value made from alias `.0` was given for its parameter `p`.
    fn alias_arg(&self, v: V<'a>, f: u32, p: SymIx) -> Option<V<'a>> {
        match *v.0 {
            N::Fn(_, _, e) | N::Over(_, e) | N::Shape(_, _, e) | N::Mapped(_, _, e) => {
                e.iter().find(|(k, _)| *k == (f, p)).map(|(_, v)| *v)
            }
            N::Inter(u) | N::Union(u) => u.iter().find_map(|v| self.alias_arg(*v, f, p)),
            _ => None,
        }
    }

    /// Something from outside the project that was handed `vs`. `Mocked<Store>`
    /// or `wrap(store)` may well have the members of `Store`.
    fn outside(&self, vs: &[V<'a>]) -> V<'a> {
        if vs.iter().any(|v| self.is_ours(*v, 0)) { self.unknown } else { self.ext }
    }

    fn is_ours(&self, v: V<'a>, d: u32) -> bool {
        match *v.0 {
            N::Unknown | N::Ext | N::Prim | N::Str | N::Lit(_) | N::GlobalFn(..) => false,
            N::Inst(g, _) | N::Static(g) | N::Over(g, _) if g.file as usize >= self.amb.own => false,
            N::Shape(f, ..) | N::Fn(f, ..) | N::Mapped(f, ..) | N::Module(f) if f as usize >= self.amb.own => false,
            N::Union(a) | N::Inter(a) | N::Std(_, a) | N::StdFn(_, _, a) => d < 6 && a.iter().any(|v| self.is_ours(*v, d + 1)),
            _ => true,
        }
    }

    /// The members of a union, also of `A & (B | C)`.
    fn ways(&mut self, v: V<'a>) -> Vec<V<'a>> {
        match *v.0 {
            N::Union(u) => u.to_vec(),
            N::Inter(ps) => {
                let is_union = |p: &V| matches!(p.0, N::Union(_));
                let Some(at) = ps.iter().position(is_union) else { return vec![v] };
                let N::Union(u) = *ps[at].0 else { return vec![v] };
                u.iter()
                    .map(|x| {
                        let mut all = ps.to_vec();
                        all[at] = *x;
                        let l = self.list(&all);
                        self.v(N::Inter(l))
                    })
                    .collect()
            }
            _ => vec![v],
        }
    }

    fn global_ty(&mut self, n: Name, a: &[V<'a>]) -> V<'a> {
        let unknown = self.unknown;
        let at = |i: usize| a.get(i).copied().unwrap_or(unknown);
        let first = at(0);
        match n {
            G_ARRAY
            | G_READONLY_ARRAY
            | G_ITERABLE
            | G_ASYNC_ITERABLE
            | G_ITERATOR
            | G_ASYNC_ITERATOR
            | G_GENERATOR
            | G_ASYNC_GENERATOR
            | G_ITERABLE_ITERATOR
            | G_ASYNC_ITERABLE_ITERATOR
            | G_ARRAY_LIKE => self.array(first),
            G_MAP | G_READONLY_MAP | G_WEAK_MAP => {
                let kv = [first, at(1)];
                self.std(Std::Map, &kv)
            }
            G_SET | G_READONLY_SET | G_WEAK_SET => self.std(Std::Set, &[first]),
            G_PROMISE | G_PROMISE_LIKE => self.promise(first),
            G_RECORD => {
                let kv = [first, at(1)];
                self.std(Std::Record, &kv)
            }
            EXCLUDE | EXTRACT if literals(first).is_some() && literals(at(1)).is_some() => {
                let (all, other) = (literals(first).unwrap_or_default(), literals(at(1)).unwrap_or_default());
                let vs: Vec<V> = all.into_iter().filter(|k| other.contains(k) == (n == EXTRACT)).map(|k| self.v(N::Lit(k))).collect();
                self.union(vs)
            }
            EXCLUDE | EXTRACT if self.ways(first).len() > 1 => {
                let u = self.ways(first);
                let other = at(1);
                let callable = |v: V| matches!(v.0, N::Fn(..) | N::Over(..));
                let fits = |x: &mut Self, v: V<'a>| {
                    let ok = x.assignable(v, other);
                    // Either may be the one: nothing is certain about what is left.
                    x.tainted |= ok.is_none() && !callable(other) && matches!(other.0, N::Shape(..));
                    ok == Some(true) || callable(v) && callable(other)
                };
                let vs = u.iter().copied().filter(|v| fits(self, *v) == (n == EXTRACT)).collect();
                self.union(vs)
            }
            // The same members, not all of them needed.
            PARTIAL | THIS_TYPE => self.v(N::Omit(first, &[])),
            PICK => {
                let names = match (self.keys(first, 0), literals(at(1))) {
                    (Some(mut all), Some(some)) => {
                        all.retain(|k| !some.contains(k));
                        all
                    }
                    _ => vec![],
                };
                let names = self.arena.alloc_slice_copy(&names);
                self.v(N::Omit(first, names))
            }
            REQUIRED | READONLY | NON_NULLABLE | EXTRACT | EXCLUDE | NO_INFER => first,
            OMIT => match literals(at(1)) {
                Some(n) => {
                    let n = self.arena.alloc_slice_copy(&n);
                    self.v(N::Omit(first, n))
                }
                None => first,
            },
            AWAITED => self.awaited(first),
            RETURN_TYPE => self.returns(first),
            PARAMETERS => {
                let vs: Vec<V> = (0..6).map(|i| self.param_of(first, i)).collect();
                self.std(Std::Tuple, &vs)
            }
            INSTANCE_TYPE => match *first.0 {
                N::Static(g) => self.inst(g, &[]),
                _ => self.unknown,
            },
            STRING_TYPE => self.str,
            G_FUNCTION => self.unknown,
            _ => self.ext,
        }
    }

    // ── Members ───────────────────────────────────────────────────────────

    /// Base types of a class or interface instance.
    fn bases(&mut self, g: Gid, env: Env<'a>) -> Vec<V<'a>> {
        if self.deep() {
            return vec![];
        }
        let d = self.def(g);
        let mut out = vec![];
        if let Some(e) = d.extends
            && let Ex::Global(n @ (G_PROMISE | G_ARRAY | G_MAP | G_SET)) = self.facts(g.file).exs[e as usize]
            && !self.facts(g.file).py
            && !self.facts(g.file).go
            && !self.amb.globals.contains_key(&n)
            && !d.extends_args.is_empty()
        {
            let args = self.tys(g.file, &d.extends_args, env);
            out.push(self.global_ty(n, &args));
        } else if let Some(e) = d.extends {
            let v = self.ex(g.file, e);
            let v = self.class_in(v);
            out.push(match *v.0 {
                N::Static(b) => {
                    let args = self.tys(g.file, &d.extends_args, env);
                    self.inst(b, &args)
                }
                N::Over(b, _) if d.kind == Kind::Function => self.inst(b, &[]),
                _ => self.made_by(v).unwrap_or(v),
            });
        }
        for b in &d.bases {
            out.push(self.ty(g.file, *b, env));
        }
        out
    }

    fn lookup(&mut self, v: V<'a>, name: Name) -> Look<'a> {
        if self.deep() {
            return Look::default();
        }
        let mut l = Look::default();
        self.look(v, name, &mut l, 0);
        l
    }

    /// Returns whether `name` was found on `v`.
    fn look(&mut self, v: V<'a>, name: Name, out: &mut Look<'a>, d: u32) -> bool {
        if d > 24 {
            out.unknown = true;
            return false;
        }
        match *v.0 {
            N::Unknown => {
                out.unknown = true;
                false
            }
            N::Ext | N::Prim => {
                out.values.push(self.ext);
                false
            }
            N::GoError => {
                if name == GO_ERROR_METHOD {
                    out.values.push(self.ext);
                } else {
                    out.unknown = true;
                }
                name == GO_ERROR_METHOD
            }
            _ if self.py && self.builtin_lacks(v, name) == Some(true) => {
                out.unknown = true;
                false
            }
            N::Str | N::Lit(_) => {
                let v = self.v(N::StdFn(Std::Str, name, &[]));
                out.values.push(v);
                true
            }
            N::Union(u) => {
                let mut any = false;
                let mut inner = Look::default();
                for v in u {
                    any |= self.look(*v, name, &mut inner, d + 1);
                }
                out.unknown |= inner.unknown && !any;
                out.hits.extend(inner.hits);
                if any {
                    let ext = self.ext;
                    inner.values.retain(|v| *v != ext);
                }
                out.values.extend(inner.values);
                any
            }
            N::Inter(u) => {
                // Every part that declares the member, closed parts before records.
                let (mut any, mut doubt, mut ext) = (false, false, false);
                let open = |v: &&V| matches!(v.0, N::Std(Std::Record, _));
                for v in u.iter().filter(|v| !open(v)).chain(u.iter().filter(open)) {
                    if any && open(&v) {
                        break;
                    }
                    let mut one = Look::default();
                    let found = self.look(*v, name, &mut one, d + 1);
                    ext |= one.values.contains(&self.ext);
                    if found {
                        out.hits.extend(one.hits);
                        out.values.extend(one.values);
                        any = true;
                    }
                    doubt |= one.unknown && !matches!(v.0, N::Shape(..) | N::Inst(..) | N::Omit(..) | N::Fn(..) | N::Over(..));
                }
                if !any {
                    if ext && !doubt {
                        out.values.push(self.ext);
                    } else {
                        out.unknown = true;
                    }
                }
                any
            }
            N::Omit(v, names) => {
                if names.contains(&name) {
                    out.unknown = true;
                    return false;
                }
                self.look(v, name, out, d + 1)
            }
            N::Inst(g, args) => {
                let def = self.def(g);
                if self.facts(g.file).go {
                    return self.go_look(v, name, out, d);
                }
                let env = self.bind(g.file, &def.tparams, args);
                if self.facts(g.file).py {
                    if name == DUNDER_CLASS {
                        let v = self.v(N::Static(g));
                        out.values.push(v);
                        return true;
                    }
                    let order = self.order(v, 0);
                    return self.look_up(order, name, out, d);
                }
                if let Some(s) = def.shape
                    && self.shape_member(g.file, s, name, false, env, out, d)
                {
                    return true;
                }
                if self.digits.contains_key(&name)
                    && let Some(v) = self.indexed(g, args)
                {
                    out.values.push(v);
                    return true;
                }
                if let Some(adds) = self.amb.adds.get(&g) {
                    for a in adds {
                        let ad = self.def(*a);
                        let env = self.bind(a.file, &ad.tparams, args);
                        if let Some(s) = ad.shape
                            && self.shape_member(a.file, s, name, false, env, out, d)
                        {
                            return true;
                        }
                        for b in self.bases(*a, env) {
                            let mut one = Look::default();
                            if self.look(b, name, &mut one, d + 1) {
                                out.hits.extend(one.hits);
                                out.values.extend(one.values);
                                return true;
                            }
                        }
                    }
                }
                // `implements` is only a promise the class itself must keep.
                let is_class = def.kind == Kind::Class;
                let n = def.extends.is_some() as usize;
                let mut open = false;
                for (i, b) in self.bases(g, env).into_iter().enumerate() {
                    if is_class && i >= n {
                        break;
                    }
                    let mut one = Look::default();
                    if self.look(b, name, &mut one, d + 1) {
                        out.hits.extend(one.hits);
                        out.values.extend(one.values);
                        return true;
                    }
                    open |= !one.unknown;
                }
                if let Some(s) = def.shape
                    && let sh = &self.facts(g.file).shapes[s as usize]
                    && let Some(t) = sh.index
                    && (!sh.by_number || self.digits.contains_key(&name))
                {
                    let v = self.ty(g.file, t, env);
                    out.values.push(v);
                    return true;
                }
                if open || self.amb.outside.contains(&g) {
                    out.values.push(self.ext);
                } else {
                    out.unknown = true;
                }
                false
            }
            // `T.Method`
            N::Static(g) if self.facts(g.file).go => {
                let v = self.inst(g, &[]);
                self.look(v, name, out, d + 1)
            }
            N::Static(g) if self.facts(g.file).py => {
                let v = self.inst(g, &[]);
                let order = self.order(v, 0);
                self.look_up(order, name, out, d)
            }
            N::Super(g) => {
                let v = self.inst(g, &[]);
                let order = self.order(v, 0);
                self.look_along(&order[1..], name, out, d)
            }
            N::Static(g) => {
                let def = self.def(g);
                if let Some(s) = def.shape
                    && self.shape_member(g.file, s, name, true, &[], out, d)
                {
                    return true;
                }
                match def.extends {
                    Some(e) => {
                        let b = self.ex(g.file, e);
                        self.look(b, name, out, d + 1)
                    }
                    None => {
                        out.unknown |= !matches!(name, N_NAME | PROTOTYPE | LENGTH);
                        false
                    }
                }
            }
            N::Shape(f, s, env) => {
                if self.shape_member(f, s, name, false, env, out, d) {
                    return true;
                }
                let sh = &self.facts(f).shapes[s as usize];
                if let Some(t) = sh.index
                    && (!sh.by_number || self.digits.contains_key(&name))
                {
                    let v = self.ty(f, t, env);
                    out.values.push(v);
                    return true;
                }
                out.unknown = true;
                false
            }
            N::Module(f) => {
                let e = self.export(f, name);
                if let Exported::Missing = e {
                    if let Some(d) = self.amb.submodules.get(&(f, name)) {
                        let v = self.v(N::Module(*d));
                        out.values.push(v);
                        return true;
                    }
                    if matches!(name, THEN | CATCH | FINALLY) {
                        let l = self.list(&[v]);
                        let v = self.v(N::StdFn(Std::Promise, name, l));
                        out.values.push(v);
                        return true;
                    }
                    out.unknown = true;
                    return false;
                }
                let defs = if let Exported::Defs(d) = e { d } else { vec![] };
                out.hits.push((defs, HitSrc::Export(f)));
                true
            }
            N::Mapped(f, t, env) => {
                let Ty::MapOver(k, c, val) = self.facts(f).tys[t as usize] else {
                    return false;
                };
                let mut e = env.to_vec();
                e.push(((f, k), self.v(N::Lit(name))));
                let e: Env<'a> = self.arena.alloc_slice_copy(&e);
                if let Ty::Keyof(o) = self.facts(f).tys[c as usize] {
                    let src = self.ty(f, o, env);
                    let mut one = Look::default();
                    if !self.look(src, name, &mut one, d + 1) {
                        out.unknown = true;
                        return false;
                    }
                    let v = self.ty(f, val, e);
                    let defs = one.hits.into_iter().flat_map(|(d, _)| d).collect();
                    out.hits.push((defs, HitSrc::Value(v)));
                    return true;
                }
                let keys = self.ty(f, c, env);
                if !self.key_allowed(Some(keys), name) {
                    out.unknown = true;
                    return false;
                }
                let v = self.ty(f, val, e);
                out.values.push(v);
                true
            }
            N::Std(Std::Record, a) if !self.key_allowed(a.first().copied(), name) => {
                out.unknown = true;
                false
            }
            N::Std(s, a) => {
                let v = match (s, self.digits.get(&name)) {
                    (Std::Tuple, Some(&i)) => a.get(i).copied().unwrap_or(self.unknown),
                    (Std::Array, Some(_)) => a.first().copied().unwrap_or(self.unknown),
                    (Std::Record, _) => a.get(1).copied().unwrap_or(self.unknown),
                    _ => self.v(N::StdFn(s, name, a)),
                };
                out.values.push(v);
                true
            }
            N::Fn(..) | N::Over(..) => {
                if name == BIND {
                    out.values.push(v);
                    return true;
                }
                if let N::Over(g, _) = *v.0
                    && let Some(s) = self.def(g).shape
                    && self.shape_member(g.file, s, name, true, &[], out, d)
                {
                    return true;
                }
                // `exports = module.exports = make; exports.json = json`
                if let N::Over(g, _) = *v.0
                    && self.facts(g.file).exports.iter().any(|e| e.0 == name)
                    && self.is_module_itself(g)
                {
                    let m = self.v(N::Module(g.file));
                    return self.look(m, name, out, d + 1);
                }
                out.unknown |= !matches!(name, CALL | APPLY | N_NAME | LENGTH | TO_STRING);
                false
            }
            N::StdFn(..) | N::GlobalFn(..) => {
                out.values.push(self.ext);
                false
            }
        }
    }

    /// Python: the classes a lookup on an instance goes through, itself first
    /// (the order Python calls `__mro__`), with what comes from outside.
    fn order(&mut self, v: V<'a>, d: u32) -> &'a [V<'a>] {
        if self.deep() {
            return &[];
        }
        if let Some(o) = self.orders.get(&v) {
            return o;
        }
        let N::Inst(g, args) = *v.0 else {
            return self.list(&[v]);
        };
        if d > 24 || !self.facts(g.file).py {
            return self.list(&[v]);
        }
        let env = self.bind(g.file, &self.def(g).tparams, args);
        let mut bases = self.bases(g, env);
        // A manager without parameters of its own is still about one model.
        if let Some(dj) = &self.amb.django
            && self.def(g).tparams.is_empty()
            && let Some(of) = args.first().copied().or_else(|| dj.managed_by(g).map(|m| self.inst(m, &[])))
        {
            for b in &mut bases {
                if let N::Inst(up, a) = *b.0
                    && a.iter().all(|a| *a == self.unknown || *a == self.ext)
                {
                    *b = self.inst(up, &[of]);
                }
            }
        }
        let mut lists: Vec<Vec<V<'a>>> = bases.iter().map(|b| self.order(*b, d + 1).to_vec()).collect();
        lists.push(bases);
        let mut out = vec![v];
        loop {
            lists.retain(|l| !l.is_empty());
            let Some(first) = lists.first().map(|l| l[0]) else {
                break;
            };
            // The first class that no other class still has to come before.
            let next =
                lists.iter().map(|l| l[0]).find(|c| !lists.iter().any(|l| l[1..].iter().any(|x| same_class(*x, *c)))).unwrap_or(first);
            out.push(next);
            lists.iter_mut().for_each(|l| l.retain(|x| !same_class(*x, next)));
        }
        let out = self.list(&out);
        // An answer cut short by a cycle or the work limit is not kept.
        if d == 0 && !self.tainted {
            self.orders.insert(v, out);
        }
        out
    }

    /// Where along `order` the class is that declares `name` with a type or as a
    /// method, when the first class only assigns to it.
    fn declared_in(&self, order: &[V<'a>], name: Name) -> Option<usize> {
        let declares = |v: &V<'a>| -> Option<bool> {
            let N::Inst(g, _) = *v.0 else { return None };
            if self.amb.django.is_some() && self.is_sketch(g) {
                return None;
            }
            let facts = self.facts(g.file);
            let m = facts.shapes[self.def(g).shape? as usize].members.iter().find(|m| m.name == name)?;
            let def = &facts.defs[m.def? as usize];
            Some(def.kind != Kind::Property || m.ty.is_some())
        };
        if order.iter().find_map(declares) != Some(false) {
            return None;
        }
        order.iter().position(|v| declares(v) == Some(true))
    }

    /// The definition is the one that declares a type; the value is the nearest one.
    fn look_up(&mut self, order: &[V<'a>], name: Name, out: &mut Look<'a>, d: u32) -> bool {
        let Some(at) = self.declared_in(order, name) else { return self.look_along(order, name, out, d) };
        let mut near = Look::default();
        self.look_along(order, name, &mut near, d);
        let mut far = Look::default();
        let found = self.look_along(&order[at..], name, &mut far, d);
        if let [(_, HitSrc::Member(f, s, i, _))] = near.hits[..]
            && let Some(e) = self.facts(f).shapes[s as usize].members[i].ex
        {
            let v = self.ex(f, e);
            if v != self.unknown && v != self.ext && v != self.prim {
                far.hits.iter_mut().for_each(|h| h.1 = HitSrc::Value(v));
            }
        }
        out.hits.extend(far.hits);
        out.values.extend(far.values);
        out.unknown |= far.unknown;
        found
    }

    fn look_along(&mut self, order: &[V<'a>], name: Name, out: &mut Look<'a>, d: u32) -> bool {
        let mut open = false;
        for v in order {
            let N::Inst(g, args) = *v.0 else {
                if self.builtin_lacks(*v, name) == Some(true) {
                    continue;
                }
                let mut one = Look::default();
                if self.look(*v, name, &mut one, d + 1) {
                    out.hits.extend(one.hits);
                    out.values.extend(one.values);
                    return true;
                }
                open |= !one.unknown;
                continue;
            };
            let def = self.def(g);
            let env = self.bind(g.file, &def.tparams, args);
            if let Some(s) = def.shape
                && self.shape_member(g.file, s, name, false, env, out, d)
            {
                return true;
            }
            if self.amb.django.is_some() {
                if let Some(v) = self.way_back(g, name) {
                    out.values.push(v);
                    return true;
                }
                open |= self.is_sketch(g);
            }
            open |= self
                .facts(g.file)
                .classes
                .get(&g.def)
                .and_then(|k| k.std)
                .is_some_and(|s| PY_STD[&nm(s)].contains(&name) || self.on_py_object.contains(&name));
        }
        if open {
            out.values.push(self.ext);
        } else {
            out.unknown = true;
        }
        false
    }

    /// Python: reading `x.a` where `a` is an object with `__get__` gives what that returns.
    fn got(&mut self, v: V<'a>, on: V<'a>) -> V<'a> {
        let N::Inst(..) = *v.0 else { return v };
        let l = self.lookup(v, DUNDER_GET);
        let Some((defs, HitSrc::Member(f, _, _, env))) = l.hits.first() else {
            return v;
        };
        let (Some(g), f, env) = (defs.first().copied(), *f, *env) else {
            return v;
        };
        let facts = self.facts(f);
        // `instance: None` is the signature for reading it from the class.
        let on_class = matches!(on.0, N::Static(_));
        let fs = &self.def(g).funcs;
        let of_class = |fx: &&FnIx| {
            facts.funcs[**fx as usize].params.first().is_some_and(|p| p.1.is_some_and(|t| matches!(facts.tys[t as usize], Ty::Prim)))
        };
        let Some(fx) = fs.iter().find(|fx| of_class(fx) == on_class).or(fs.first()) else {
            return v;
        };
        let got = self.call_fn(f, *fx, env, f, &[], &[]);
        match *got.0 {
            // `if instance is None: return self`
            N::Union(u) if !on_class => {
                let vs: Vec<V> = u.iter().copied().filter(|x| *x != v).collect();
                self.union(vs)
            }
            _ => got,
        }
    }

    /// Can a record with keys of type `k` have `name`?
    fn key_allowed(&self, k: Option<V<'a>>, name: Name) -> bool {
        match k.map(|k| *k.0) {
            Some(N::Lit(n)) => n == name,
            Some(N::Union(u)) if u.iter().all(|v| matches!(v.0, N::Lit(_))) => u.iter().any(|v| *v.0 == N::Lit(name)),
            _ => true,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn shape_member(&mut self, f: u32, s: ShapeIx, name: Name, is_static: bool, env: Env<'a>, out: &mut Look<'a>, d: u32) -> bool {
        let sh = &self.facts(f).shapes[s as usize];
        let mut found: Vec<Option<DefIx>> = vec![];
        let upto = env.first().and_then(|((f, at), _)| (*f == UPTO).then_some(*at as usize));
        for (i, m) in sh.members.iter().enumerate() {
            if upto.is_some_and(|at| i >= at && self.is_open_fn(f, m)) {
                continue;
            }
            if m.name == name && (m.is_static == is_static || self.facts(f).py) && !(m.def.is_some() && found.contains(&m.def)) {
                let defs = m.def.map(|def| Gid { file: f, def }).into_iter().collect();
                out.hits.push((defs, HitSrc::Member(f, s, i, env)));
                found.push(m.def);
            }
        }
        if !found.is_empty() {
            return true;
        }
        for e in sh.spreads.iter().rev() {
            let v = self.ex(f, *e);
            let mut one = Look::default();
            if self.look(v, name, &mut one, d + 1) {
                out.hits.extend(one.hits);
                out.values.extend(one.values);
                return true;
            }
        }
        false
    }

    /// Vue: markup reads a `Ref` as what it holds.
    fn shown(&mut self, v: V<'a>) -> V<'a> {
        match *v.0 {
            N::Inst(d, _) if self.facts(d.file).defs[d.def as usize].name.ends_with("Ref") => {
                if self.lookup(v, name("value")).hits.is_empty() { v } else { self.member_value(v, name("value")) }
            }
            N::Inter(vs) => vs.iter().copied().find(|x| self.shown(*x) != *x).map_or(v, |x| self.shown(x)),
            N::Union(vs) => {
                let vs = vs.iter().map(|x| self.shown(*x)).collect();
                self.union(vs)
            }
            _ => v,
        }
    }

    fn member_value(&mut self, v: V<'a>, name: Name) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        self.remember(Key::Member(v, name), |x| x.member_value_new(v, name))
    }

    fn member_value_new(&mut self, v: V<'a>, name: Name) -> V<'a> {
        let mut l = self.lookup(v, name);
        // `class Duplex` and `interface Duplex` in one namespace: the value is the class.
        if l.hits.len() > 1 && !self.go && !self.py {
            l.hits.retain(|(ds, _)| ds.is_empty() || ds.iter().any(|g| !matches!(self.def(*g).kind, Kind::Interface | Kind::Type)));
        }
        let mut vs = l.values;
        for (_, h) in l.hits {
            let v = match h {
                HitSrc::Value(v) => v,
                HitSrc::Export(f) => {
                    let e = self.export(f, name);
                    self.exported_value(e)
                }
                HitSrc::Member(f, s, i, env) => {
                    let facts = self.facts(f);
                    let m = &facts.shapes[s as usize].members[i];
                    // A method that returns `this` returns what it was called on.
                    let me = match *v.0 {
                        N::Inst(..) | N::Inter(..) => Some(v),
                        N::Static(g) | N::Super(g) if facts.py => Some(self.inst(g, &[])),
                        _ => None,
                    };
                    let env = if let Some(me) = me
                        && (facts.py && m.ty.is_some_and(|t| says_this(facts, t, 0))
                            || m.def.is_some_and(|d| {
                                facts.defs[d as usize].funcs.iter().any(|fx| {
                                    let fx = &facts.funcs[*fx as usize];
                                    fx.ret.is_some_and(|t| says_this(facts, t, 0)) || fx.rets.iter().any(|e| gives_this(facts, *e))
                                })
                            })) {
                        let mut e = env.to_vec();
                        e.push((THIS, me));
                        self.arena.alloc_slice_copy(&e)
                    } else {
                        env
                    };
                    let got = if facts.py && m.accessor && matches!(*v.0, N::Static(_)) {
                        // `Owner.name` is the property and not what it gives.
                        self.unknown
                    } else if let Some(t) = m.ty {
                        self.ty(f, t, env)
                    } else if let Some(def) = m.def.filter(|d| {
                        let d = &facts.defs[*d as usize];
                        !d.funcs.is_empty() || d.kind == Kind::Class || (m.ex.is_none() && d.owner.is_none())
                    }) {
                        let v = self.def_value(Gid { file: f, def }, env);
                        if m.accessor { self.returns(v) } else { v }
                    } else if let Some(e) = m.ex {
                        self.ex_with(f, e, env)
                    } else {
                        self.unknown
                    };
                    // Only what the class itself holds is asked to `__get__`, never `self.x = ..`.
                    let in_method = |d: DefIx| {
                        let up = facts.defs[d as usize].parent;
                        up.is_some_and(|p| matches!(facts.defs[p as usize].kind, Kind::Function | Kind::Method))
                    };
                    if facts.py && !m.def.is_some_and(in_method) {
                        let got = self.got(got, v);
                        self.managed(got, v)
                    } else {
                        got
                    }
                }
            };
            vs.push(v);
        }
        if vs.is_empty() || (l.unknown && vs.iter().all(|v| *v == self.ext)) {
            return self.unknown;
        }
        self.union(vs)
    }

    fn elem(&mut self, v: V<'a>) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        match *v.0 {
            N::Std(Std::Array | Std::Set, a) => a.first().copied().unwrap_or(self.unknown),
            N::Std(Std::Tuple, a) => self.union(a.to_vec()),
            N::Std(Std::Map, a) => self.v(N::Std(Std::Tuple, a)),
            N::Union(u) => {
                let vs: Vec<_> = u.iter().map(|v| self.elem(*v)).collect();
                self.known(vs)
            }
            N::Ext => self.ext,
            N::Str | N::Lit(_) => self.str,
            // `interface RegExpMatchArray extends Array<string>`
            N::Inst(g, a) if !self.py && !self.go => {
                let env = self.bind(g.file, &self.def(g).tparams, a);
                let lists = |v: &V<'a>| matches!(v.0, N::Std(Std::Array | Std::Set | Std::Map | Std::Tuple, _));
                match self.bases(g, env).into_iter().find(lists) {
                    Some(b) => self.elem(b),
                    None => self.unknown,
                }
            }
            _ => self.unknown,
        }
    }

    /// `for x in v` in Python.
    fn iter(&mut self, v: V<'a>, late: bool) -> V<'a> {
        match *v.0 {
            N::Std(Std::Map, a) => a.first().copied().unwrap_or(self.unknown),
            N::Inst(..) => {
                for m in if late { [AITER, ITER] } else { [ITER, AITER] } {
                    let f = self.member_value(v, m);
                    if f != self.unknown && f != self.ext {
                        let r = self.returns(f);
                        if r == v {
                            let n = self.member_value(v, if m == ITER { NEXT } else { ANEXT });
                            let n = self.returns(n);
                            return self.awaited(n);
                        }
                        if let N::Inst(..) = *r.0 {
                            // An iterator of its own.
                            let n = self.member_value(r, if m == ITER { NEXT } else { ANEXT });
                            let n = self.returns(n);
                            return self.awaited(n);
                        }
                        return self.elem(r);
                    }
                }
                let n = self.member_value(v, NEXT);
                if n != self.unknown && n != self.ext {
                    return self.returns(n);
                }
                self.index(v)
            }
            N::Union(u) => {
                let vs: Vec<_> = u.iter().map(|v| self.iter(*v, late)).collect();
                self.union(vs)
            }
            // `for color in Color`
            N::Static(g) => self.inst(g, &[]),
            _ => self.elem(v),
        }
    }

    fn enter_with(&mut self, v: V<'a>, is_async: bool) -> V<'a> {
        match *v.0 {
            N::Inst(..) => {
                let f = self.member_value(v, if is_async { AENTER } else { ENTER });
                if f == self.ext {
                    // The base from outside nearly always gives back the object itself.
                    return v;
                }
                let r = self.returns(f);
                let r = if is_async { self.awaited(r) } else { r };
                // `-> Base` where the object gives back itself.
                if let N::Inst(g, _) = *r.0
                    && self.order(v, 0).iter().any(|b| matches!(*b.0, N::Inst(b, _) if b == g))
                {
                    return v;
                }
                r
            }
            // A generator function made into a context manager.
            N::Std(Std::Array, _) => self.elem(v),
            N::Union(u) => {
                let vs: Vec<_> = u.iter().map(|v| self.enter_with(*v, is_async)).collect();
                self.union(vs)
            }
            N::Ext => self.ext,
            _ => self.unknown,
        }
    }

    fn class_of(&mut self, v: V<'a>) -> V<'a> {
        match *v.0 {
            N::Inst(g, _) => self.v(N::Static(g)),
            N::Union(u) => {
                let vs = u.iter().map(|v| self.class_of(*v)).collect();
                self.union(vs)
            }
            N::Ext => self.ext,
            _ => self.unknown,
        }
    }

    /// The fixture a test in file `f` gets by that name: its own file's, or the
    /// nearest `conftest.py`'s.
    fn fixture(&self, f: u32, name: Name) -> Option<Gid> {
        let all = self.amb.fixtures.get(&name)?;
        if let Some(g) = all.iter().rev().find(|g| g.file == f) {
            return Some(*g);
        }
        let mut dir = self.files[f as usize].path.as_str();
        while let Some((d, _)) = dir.rsplit_once('/') {
            dir = d;
            let conf = format!("{d}/conftest.py");
            if let Some(g) = all.iter().find(|g| self.files[g.file as usize].path == conf) {
                return Some(*g);
            }
        }
        if let Some(g) = all.iter().find(|g| self.files[g.file as usize].path == "conftest.py") {
            return Some(*g);
        }
        // A plugin or a module of shared fixtures.
        if let [g] = all[..]
            && !crate::extract::is_test_path(&self.files[g.file as usize].path)
        {
            return Some(g);
        }
        match self.export(f, name) {
            Exported::Defs(d) => d.into_iter().find(|g| all.contains(g)),
            _ => None,
        }
    }

    fn index(&mut self, v: V<'a>) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        match *v.0 {
            N::Std(Std::Map, a) => a.get(1).copied().unwrap_or(self.unknown),
            // `Object.values(Color)`: strings and numbers.
            N::Static(g) if self.def(g).kind == Kind::Enum && !self.py && !self.go => self.prim,
            // `Box[int]`
            N::Static(_) => v,
            N::Inst(g, _) if self.facts(g.file).py => self.py_index(v, false),
            N::Std(Std::Record, a) => a.get(1).copied().unwrap_or(self.unknown),
            N::Mapped(f, t, env) => match self.facts(f).tys[t as usize] {
                Ty::MapOver(_, _, val) => self.ty(f, val, env),
                _ => self.unknown,
            },
            N::Shape(f, s, env) => {
                let sh = &self.facts(f).shapes[s as usize];
                if let Some(t) = sh.index {
                    return self.ty(f, t, env);
                }
                // `table[key]`: one of the entries.
                if sh.members.is_empty() || sh.members.len() > 40 {
                    return self.unknown;
                }
                let vs = sh.members.iter().map(|m| self.member_value(v, m.name)).collect();
                self.union(vs)
            }
            N::Inst(g, args) => self.indexed(g, args).unwrap_or(self.unknown),
            N::Union(u) => {
                let vs = u.iter().map(|v| self.index(*v)).collect();
                self.known(vs)
            }
            _ => self.elem(v),
        }
    }

    /// What `[key: string]: T` says, in any of the places that declare the interface.
    fn indexed(&mut self, g: Gid, args: &[V<'a>]) -> Option<V<'a>> {
        if self.deep() {
            return None;
        }
        let more = self.amb.adds.get(&g).map_or(&[][..], |a| a);
        let (g, t) = std::iter::once(&g).chain(more).find_map(|g| {
            let s = self.def(*g).shape?;
            Some((*g, self.facts(g.file).shapes[s as usize].index?))
        })?;
        let env = self.bind(g.file, &self.def(g).tparams, args);
        Some(self.ty(g.file, t, env))
    }

    /// `x[1]`, or `x[1:]` if `part`, where a class says what each gives.
    fn py_index(&mut self, v: V<'a>, part: bool) -> V<'a> {
        let m = self.member_value(v, GETITEM);
        let N::Over(g, env) = *m.0 else { return self.returns(m) };
        let funcs = &self.def(g).funcs;
        let slice = nm("slice");
        for fx in funcs {
            let there = self.facts(g.file);
            let takes = there.funcs[*fx as usize].params.last().and_then(|p| p.1).map(|t| &there.tys[t as usize]);
            let is_slice = match takes {
                Some(Ty::Global(n, _)) => *n == slice,
                Some(Ty::Sym(s, _)) => &*there.syms[*s as usize].name == "slice",
                _ => false,
            };
            if funcs.len() > 1 && is_slice == part {
                return self.call_fn(g.file, *fx, env, 0, &[], &[]);
            }
        }
        self.returns(m)
    }

    fn awaited(&mut self, v: V<'a>) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        match *v.0 {
            N::Std(Std::Promise, a) => a.first().copied().unwrap_or(self.unknown),
            N::Union(u) => {
                let vs = u.iter().map(|v| self.awaited(*v)).collect();
                self.union(vs)
            }
            // A class that extends or a type that includes a promise.
            N::Inter(u) => match u.iter().find(|v| matches!(v.0, N::Std(Std::Promise, _))) {
                Some(p) => self.awaited(*p),
                None => v,
            },
            N::Inst(g, args) if !self.def(g).bases.is_empty() || self.def(g).extends.is_some() => {
                let env = self.bind(g.file, &self.def(g).tparams, args);
                for b in self.bases(g, env) {
                    if matches!(b.0, N::Std(Std::Promise, _)) {
                        return self.awaited(b);
                    }
                }
                self.thenable(v)
            }
            N::Inst(..) | N::Shape(..) if !self.py => self.thenable(v),
            _ => v,
        }
    }

    /// `{ then(done: (text: string) => void): .. }` is awaited like a promise.
    fn thenable(&mut self, v: V<'a>) -> V<'a> {
        if self.py || self.member_defs(v, THEN).0.is_empty() {
            return v;
        }
        let then = self.member_value(v, THEN);
        let done = self.param_of(then, 0);
        self.param_of(done, 0)
    }

    // ── Calls ─────────────────────────────────────────────────────────────

    /// The signature a call uses: the first whose parameters could take the
    /// arguments. `typing` is an argument whose own type is being worked out.
    fn pick(&mut self, cf: u32, fs: &'g [FnIx], env: Env<'a>, f: u32, args: &'g [ExId], typing: Option<usize>) -> Option<FnIx> {
        let mut split = vec![];
        let fx = self.pick_among(cf, fs, env, f, args, typing, &mut split);
        self.tainted |= !split.is_empty();
        fx
    }

    /// As [`Self::pick`]; `split` gets the signatures of a library's function that may each
    /// be the one meant.
    #[allow(clippy::too_many_arguments)]
    fn pick_among(
        &mut self,
        cf: u32,
        fs: &[FnIx],
        env: Env<'a>,
        f: u32,
        args: &'g [ExId],
        typing: Option<usize>,
        split: &mut Vec<FnIx>,
    ) -> Option<FnIx> {
        if self.deep() {
            return None;
        }
        let told = std::mem::take(&mut self.told);
        let site = std::mem::take(&mut self.site);
        if fs.len() < 2 {
            return fs.first().copied();
        }
        let funcs = &self.facts(cf).funcs;
        // `useStorage<Name[]>(..)` is none of those without type parameters.
        let told = if fs.iter().any(|f| funcs[*f as usize].tparams.len() >= told) { told } else { 0 };
        let arity = |fx: &&FnIx| {
            let fun = &funcs[**fx as usize];
            fun.tparams.len() >= told && args.len() >= fun.required as usize && (fun.rest || args.len() <= fun.params.len())
        };
        // Python: what is passed by name counts, and so do the values a signature lists.
        let given = site.filter(|_| self.py).and_then(|(f, at)| self.facts(f).passed.get(&at));
        let mut told_apart = false;
        let kept: Vec<FnIx>;
        let mut fs = fs;
        if let Some(p) = given.filter(|p| !p.star && !p.stars) {
            let there = self.facts(cf);
            let ok = |fx: &&FnIx| there.accepts.get(fx).is_none_or(|a| mismatch(a, p, false).is_none() && says(a, p) != Some(false));
            kept = fs.iter().filter(ok).copied().collect();
            if !kept.is_empty() {
                told_apart = kept.len() < fs.len();
                fs = &kept;
            }
        }
        if told_apart && fs.len() == 1 {
            return fs.first().copied();
        }
        let mut maybe = None;
        // Declarations of others often differ only in what a string or option says.
        let outside = cf as usize >= self.amb.own && !self.py;
        let mut sure = true;
        // What is not known fits the first of them and perhaps the others as well.
        let mut blank = false;
        let result = outside && typing.is_none();
        let mut fit: Vec<FnIx> = vec![];
        let mut chosen = None;
        for fx in fs.iter().filter(arity) {
            let fun = &funcs[*fx as usize];
            let fixed = fun.params.len() - fun.rest as usize;
            if self.breaks_bound(cf, fun, f, args, typing) {
                continue;
            }
            let mut ok = Some(true);
            for (i, a) in args.iter().take(fixed).enumerate() {
                let Some((_, Some(t))) = fun.params.get(i) else {
                    continue;
                };
                let p = self.ty(cf, *t, env);
                let plain = match self.facts(f).exs[*a as usize] {
                    // `{ [K in keyof T]: .. }` has members and cannot be called.
                    Ex::Fn(_) => matches!(self.facts(cf).tys[*t as usize], Ty::MapOver(..)),
                    Ex::Nil if i >= fun.required as usize => {
                        // `null` is no value for `x?: string`, `undefined` is.
                        blank |= !self.py && !self.go;
                        false
                    }
                    ref e @ (Ex::Num | Ex::Nil | Ex::Sum) => !self.takes_plain(cf, *t, e, 0),
                    _ => false,
                };
                if plain {
                    ok = Some(false);
                    break;
                }
                // Its own shape is known even while its parameters are not.
                let literal = matches!(self.facts(f).exs[*a as usize], Ex::Fn(_) | Ex::Obj(_));
                if typing == Some(i) && !literal {
                    continue;
                }
                // A check may have made it one of the things it can be.
                let ts = !self.py && !self.go;
                self.tainted |= ts && self.is_narrowed(f, *a);
                let a = self.ex(f, *a);
                let ways = if ts { self.ways(a) } else { vec![] };
                if ways.len() > 1 {
                    let fit = ways.iter().filter(|w| self.fits(**w, p, 0) != Some(false)).count();
                    if fit < ways.len() {
                        ok = both(ok, if fit == 0 { Some(false) } else { None });
                        if fit == 0 {
                            break;
                        }
                        continue;
                    }
                }
                blank |= ts && a == self.unknown;
                sure &= !matches!(a.0, N::Unknown | N::Ext | N::Prim | N::Shape(..)) && !matches!(p.0, N::Unknown | N::Ext);
                ok = both(ok, self.fits(a, p, 0));
                if ok == Some(false) {
                    break;
                }
            }
            match ok {
                Some(true) => {
                    if blank && !outside && maybe.is_none() && fs.iter().filter(arity).count() > 1 {
                        self.tainted |= !(typing.is_none() && self.same_result(cf, fs, env, args.len()));
                    }
                    if result && !self.go && (maybe.is_some() || !sure) {
                        fit.push(*fx);
                        chosen = chosen.or(Some(*fx));
                        continue;
                    }
                    if result && !fit.is_empty() {
                        fit.push(*fx);
                        chosen = chosen.or(Some(*fx));
                        break;
                    }
                    self.tainted |= !self.go && maybe.is_some() || outside && !sure;
                    // Nobody looked at what goes to `...rest`; another one may take it.
                    self.tainted |= !self.go && !self.py && args.len() > fixed && fs.iter().filter(arity).count() > 1;
                    return Some(*fx);
                }
                None => {
                    // Which of them it is decides what comes out.
                    if result {
                        fit.push(*fx);
                    }
                    self.tainted |= !self.go && !result && maybe.is_some();
                    maybe = maybe.or(Some(*fx))
                }
                Some(false) => {}
            }
        }
        if result && !fit.is_empty() {
            if fit.len() > 1 && !self.same_result(cf, fs, env, args.len()) {
                *split = fit;
            }
            return chosen.or(maybe);
        }
        if outside && (maybe.is_some() || fs.iter().filter(arity).count() != 1) {
            self.tainted |= !(typing.is_none() && self.same_result(cf, fs, env, args.len()));
        }
        if maybe.is_some() {
            return maybe;
        }
        fs.iter().find(arity).or(fs.last()).copied()
    }

    /// `<T extends unknown[]>(x: Ref<T>)`, given a `Ref<User>`.
    fn breaks_bound(&mut self, cf: u32, fun: &'g Func, f: u32, args: &'g [ExId], typing: Option<usize>) -> bool {
        if self.py || self.go {
            return false;
        }
        let facts = self.facts(cf);
        fun.tparams.iter().any(|&tp| {
            let SymSrc::TypeParam(Some(b), _) = facts.syms[tp as usize].src else { return false };
            matches!(facts.tys[b as usize], Ty::Array(_) | Ty::Tuple(_) | Ty::Global(G_ARRAY | G_READONLY_ARRAY, _))
                && self.infer_clean(cf, fun, tp, f, args, typing).is_some_and(|v| match v.0 {
                    N::Union(u) => u.iter().any(|v| self.is_no_list(*v)),
                    _ => self.is_no_list(v),
                })
        })
    }

    fn is_no_list(&mut self, v: V<'a>) -> bool {
        match *v.0 {
            N::Str | N::Lit(_) | N::Fn(..) | N::Over(..) | N::Std(Std::Map | Std::Set | Std::Promise, _) => true,
            N::Shape(..) | N::Inst(..) => self.keys(v, 0).is_some_and(|k| !k.is_empty() && !k.contains(&LENGTH)),
            _ => false,
        }
    }

    fn named_type(&mut self, f: u32, t: &Ty) -> Exported {
        match t {
            Ty::Sym(s, _) => self.sym_target(f, *s),
            Ty::Qual(q, n, _) => self.qualified(f, *q, *n),
            _ => Exported::Missing,
        }
    }

    /// Can `e`, a number or the like, be given where type `t` is asked for? True when unsure.
    fn takes_plain(&mut self, f: u32, t: TyId, e: &Ex, d: u32) -> bool {
        let files = self.files;
        let needy = |f: u32, s: ShapeIx| {
            if matches!(e, Ex::Nil) {
                return true;
            }
            let sh = &files[f as usize].facts.shapes[s as usize];
            !sh.calls.is_empty() || !sh.news.is_empty() || sh.members.iter().any(|m| !m.optional && !m.is_static)
        };
        match &self.facts(f).tys[t as usize] {
            _ if d > 6 => true,
            Ty::Str | Ty::Lit(_) => matches!(e, Ex::Sum),
            Ty::Fn(_) | Ty::Array(_) | Ty::Tuple(_) => false,
            Ty::Shape(s) => !needy(f, *s),
            Ty::Union(ts) => ts.iter().any(|t| self.takes_plain(f, *t, e, d + 1)),
            Ty::Inter(ts) => ts.iter().all(|t| self.takes_plain(f, *t, e, d + 1)),
            t @ (Ty::Sym(..) | Ty::Qual(..)) => match self.named_type(f, t) {
                Exported::Defs(mut ds) if !ds.is_empty() => {
                    // `interface Date` and `const Date` share a name.
                    ds.retain(|g| matches!(self.def(*g).kind, Kind::Type | Kind::Interface | Kind::Class));
                    let [_] = ds[..] else { return true };
                    let def = self.def(ds[0]);
                    match def.kind {
                        Kind::Type => def.ty.is_none_or(|t| self.takes_plain(ds[0].file, t, e, d + 1)),
                        Kind::Interface | Kind::Class => def.shape.is_none_or(|s| !needy(ds[0].file, s)),
                        _ => true,
                    }
                }
                _ => true,
            },
            _ => true,
        }
    }

    /// Do all signatures that take this many arguments give the same?
    fn same_result(&mut self, cf: u32, fs: &[FnIx], env: Env<'a>, n: usize) -> bool {
        let mut one = None;
        for fx in fs {
            let fun = &self.facts(cf).funcs[*fx as usize];
            if n < fun.required as usize || !fun.rest && n > fun.params.len() {
                continue;
            }
            let Some(t) = fun.ret.filter(|_| fun.tparams.is_empty()) else { return false };
            let v = self.ty(cf, t, env);
            if one.is_some_and(|o| o != v) {
                return false;
            }
            one = Some(v);
        }
        one.is_some()
    }

    /// Can a value of type `a` be passed as `p`? `None`: only if an outside type allows it.
    fn fits(&mut self, a: V<'a>, p: V<'a>, d: u32) -> Option<bool> {
        self.fits_in(a, p, d, false)
    }

    /// `part`: `p` is one part of an intersection, so it need not cover all of `a`.
    fn fits_in(&mut self, a: V<'a>, p: V<'a>, d: u32, part: bool) -> Option<bool> {
        if self.deep() {
            return None;
        }
        if d > 4 {
            return Some(true);
        }
        let callable = |v: V| matches!(v.0, N::Fn(..) | N::Over(..));
        if let (N::Shape(f, s, _), N::Shape(..) | N::Inst(..) | N::Inter(_) | N::Omit(..)) = (*a.0, *p.0)
            && !part
        {
            let sh = &self.facts(f).shapes[s as usize];
            // A member it does not know, or one it needs and does not get.
            if sh.spreads.is_empty()
                && !sh.members.is_empty()
                && (self.keys(p, 0).is_some_and(|ks| sh.members.iter().any(|m| !ks.contains(&m.name))) || self.needs_more(p, sh))
            {
                return Some(false);
            }
        }
        let ok = match (*a.0, *p.0) {
            // `atom(1)`, for `atom(read: () => T)` and `atom(value: T)`.
            (N::Prim, N::Fn(..) | N::Over(..)) if !self.py && !self.go => false,
            (_, N::Unknown) | (N::Unknown | N::Ext | N::Prim, _) => true,
            (_, N::Ext) => return None,
            (N::Lit(a), N::Lit(p)) => a == p,
            (N::Str | N::Lit(_), N::Str | N::Lit(_)) => true,
            (_, N::Union(ps)) => return self.any_fits(ps.iter().map(|p| (a, *p)).collect(), d),
            (N::Union(xs), _) => return self.any_fits(xs.iter().map(|x| (*x, p)).collect(), d),
            (_, N::Inter(ps)) => {
                let mut all = Some(true);
                for p in ps {
                    all = both(all, self.fits_in(a, *p, d + 1, true));
                }
                return all;
            }
            (N::Str | N::Lit(_), _) => false,
            (_, N::Str | N::Lit(_) | N::Prim) => false,
            (N::Inst(g, _) | N::Static(g), N::Inst(..) | N::Static(_)) if self.facts(g.file).py => {
                return self.fits_class(a, p);
            }
            _ if callable(a) => match *p.0 {
                N::Shape(f, s, _) => !self.facts(f).shapes[s as usize].calls.is_empty(),
                N::Inst(g, _) => {
                    let s = self.def(g).shape;
                    s.is_none_or(|s| !self.facts(g.file).shapes[s as usize].calls.is_empty()) || !self.def(g).bases.is_empty()
                }
                N::Std(..) => false,
                N::Fn(..) | N::Over(..) => {
                    if let (N::Fn(af, ax, _), N::Fn(pf, px, penv)) = (*a.0, *p.0)
                        && !self.py
                        && !self.go
                    {
                        let (have, want) = (&self.facts(af).funcs[ax as usize], &self.facts(pf).funcs[px as usize]);
                        // `x => ..` cannot stand for a `() => ..`.
                        if !want.rest && have.required as usize > want.params.len() {
                            return Some(false);
                        }
                        // `async () => ..` does not give a string.
                        if have.is_async
                            && !have.is_gen
                            && let Some(t) = want.ret
                            && matches!(self.ty(pf, t, penv).0, N::Str | N::Lit(_) | N::Std(Std::Array, _))
                        {
                            return Some(false);
                        }
                    }
                    // `() => ({ ... })` fits if what it returns does.
                    if let N::Fn(cf, fx, _) = *a.0
                        && let [r] = self.facts(cf).funcs[fx as usize].rets[..]
                        && let Ex::Obj(s) = self.facts(cf).exs[r as usize]
                    {
                        let ra = self.v(N::Shape(cf, s, &[]));
                        let rp = self.returns(p);
                        return self.fits_in(ra, rp, d + 1, false);
                    }
                    true
                }
                _ => true,
            },
            (N::Shape(..) | N::Inst(..), _) if callable(p) => false,
            (N::Std(..), _) if callable(p) && !self.py => false,
            (N::Inter(xs), N::Shape(..) | N::Inst(..)) if !self.py && !self.go => {
                !xs.iter().any(|x| matches!(x.0, N::Shape(..)) && self.fits_in(*x, p, d + 1, true) == Some(false))
            }
            (N::Shape(af, s, aenv), N::Shape(..) | N::Inst(..)) => {
                // `{ ...options }`, where the options say which.
                if !self.facts(af).shapes[s as usize].spreads.is_empty()
                    && let N::Shape(pf, ps, penv) = *p.0
                    && !self.py
                {
                    for m in &self.facts(pf).shapes[ps as usize].members {
                        let Some(pv) = m.ty.map(|t| self.ty(pf, t, penv)).filter(|v| literals(*v).is_some()) else { continue };
                        let av = self.member_value(a, m.name);
                        if literals(av).is_some() && self.fits(av, pv, d + 1) == Some(false) {
                            return Some(false);
                        }
                    }
                }
                // `{ auto?: undefined }` is there to refuse an `auto`.
                if let N::Shape(pf, ps, _) = *p.0
                    && !self.py
                    && !self.go
                {
                    let given = &self.facts(af).shapes[s as usize].members;
                    for m in self.facts(pf).shapes[ps as usize].members.iter().filter(|m| m.optional) {
                        if m.ty.is_some_and(|t| matches!(self.facts(pf).tys[t as usize], Ty::Prim))
                            && let Some(x) = given.iter().find(|g| g.name == m.name).and_then(|g| g.ex)
                        {
                            let av = self.ex(af, x);
                            if matches!(av.0, N::Shape(..) | N::Inst(..) | N::Str | N::Lit(_) | N::Std(..) | N::Fn(..)) {
                                return Some(false);
                            }
                        }
                    }
                }
                // A literal member decides between `{ type: 'a' }` and `{ type: 'b' }`.
                for m in self.facts(af).shapes[s as usize].members.iter().take(12) {
                    let av = match (m.ex, m.ty) {
                        (Some(x), _) if matches!(self.facts(af).exs[x as usize], Ex::Lit(_)) => self.ex(af, x),
                        (None, Some(t)) if !self.py && !self.go => self.ty(af, t, aenv),
                        _ => continue,
                    };
                    if literals(av).is_none() {
                        continue;
                    }
                    let pv = self.member_value(p, m.name);
                    if self.fits(av, pv, d + 1) == Some(false) {
                        return Some(false);
                    }
                }
                true
            }
            _ => true,
        };
        Some(ok)
    }

    /// Python: `v` after it turned out to be a `t`.
    fn within(&mut self, v: V<'a>, t: V<'a>) -> V<'a> {
        let parts = |v: V<'a>| if let N::Union(u) = *v.0 { u.to_vec() } else { vec![v] };
        let ts = parts(t);
        let mut closer = vec![];
        for p in parts(v) {
            if !matches!(p.0, N::Inst(..)) {
                continue;
            }
            for t in ts.iter().filter(|t| matches!(t.0, N::Inst(..))) {
                match self.fits_class(p, *t) {
                    // It says more than what was asked: `assert isinstance(dog, Animal)`.
                    Some(true) => closer.push(p),
                    // It may be both.
                    None => self.tainted = true,
                    Some(false) => {}
                }
            }
        }
        if closer.is_empty() { t } else { self.union(closer) }
    }

    /// Python: `v` after it turned out not to be a `t`.
    fn without(&mut self, v: V<'a>, t: V<'a>) -> V<'a> {
        let out = match *t.0 {
            N::Union(ts) => return ts.iter().fold(v, |v, t| self.without(v, *t)),
            _ => match *v.0 {
                N::Union(u) => u.iter().copied().filter(|x| !self.is_a(*x, t)).collect(),
                _ if self.is_a(v, t) => vec![],
                _ => return v,
            },
        };
        self.union(out)
    }

    fn is_a(&mut self, v: V<'a>, t: V<'a>) -> bool {
        match (*v.0, *t.0) {
            (N::Str | N::Lit(_), N::Str) => true,
            // `isinstance(x, list)`; what a sequence is made of cannot be asked.
            (N::Std(a, _), N::Std(b, _)) => a == b,
            (N::Inst(..), N::Inst(..)) => self.fits_class(v, t) == Some(true),
            _ => false,
        }
    }

    /// Python: is `a` an instance (or a subclass) of what `p` asks for?
    fn fits_class(&mut self, a: V<'a>, p: V<'a>) -> Option<bool> {
        let (N::Inst(want, _) | N::Static(want)) = *p.0 else {
            return Some(true);
        };
        if self.facts(want.file).protocols.contains(&want.def) {
            let Some(s) = self.def(want).shape else {
                return Some(true);
            };
            let has = self.facts(want.file).shapes[s as usize].members.iter().all(|m| {
                let l = self.lookup(a, m.name);
                !l.hits.is_empty() || !l.values.is_empty()
            });
            return Some(has);
        }
        let of = match (*a.0, *p.0) {
            (N::Inst(..), N::Inst(..)) => a,
            (N::Static(g), N::Static(_)) => self.inst(g, &[]),
            _ => return Some(false),
        };
        let order = self.order(of, 0);
        if order.iter().any(|v| matches!(v.0, N::Inst(g, _) if *g == want)) {
            return Some(true);
        }
        if order.iter().any(|v| !matches!(v.0, N::Inst(..))) { None } else { Some(false) }
    }

    /// Does `p` require a member that object literal `sh` does not have?
    fn needs_more(&mut self, p: V<'a>, sh: &Shape) -> bool {
        self.required(p, 0).is_some_and(|r| r.iter().any(|(n, _)| !sh.members.iter().any(|m| m.name == *n)))
    }

    fn any_fits(&mut self, pairs: Vec<(V<'a>, V<'a>)>, d: u32) -> Option<bool> {
        let mut best = Some(false);
        for (a, p) in pairs {
            match self.fits(a, p, d + 1) {
                Some(true) => return Some(true),
                None => best = None,
                _ => {}
            }
        }
        best
    }

    fn arg(&mut self, f: u32, args: &[ExId], i: usize) -> V<'a> {
        args.get(i).map_or(self.unknown, |a| self.ex(f, *a))
    }

    /// Return type, without knowing the arguments.
    fn returns(&mut self, v: V<'a>) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        self.call(v, 0, &[], &[])
    }

    fn callback(&mut self, f: u32, args: &[ExId], i: usize) -> V<'a> {
        let v = self.arg(f, args, i);
        self.returns(v)
    }

    fn call(&mut self, callee: V<'a>, f: u32, args: &'g [ExId], targs: &'g [TyId]) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        if !self.enter() {
            return self.unknown;
        }
        let v = self.call_new(callee, f, args, targs);
        self.depth -= 1;
        v
    }

    fn call_new(&mut self, callee: V<'a>, f: u32, args: &'g [ExId], targs: &'g [TyId]) -> V<'a> {
        match *callee.0 {
            N::Over(g, env) => {
                // A decorator may make it give something else.
                self.tainted |= self.facts(g.file).py && self.facts(g.file).loose.contains(&g.def);
                self.call_any(g.file, &self.def(g).funcs, env, f, args, targs).unwrap_or(self.unknown)
            }
            N::Fn(cf, fx, env) => self.call_fn(cf, fx, env, f, args, targs),
            N::Shape(sf, s, env) => {
                let fs = &self.facts(sf).shapes[s as usize].calls;
                self.call_any(sf, fs, env, f, args, targs).unwrap_or(self.unknown)
            }
            N::Static(g) if self.facts(g.file).go => self.named(&[g], &[]),
            N::Inst(g, _) if self.facts(g.file).go => {
                let v = self.under(callee);
                if v == callee { self.unknown } else { self.call(v, f, args, targs) }
            }
            N::Static(g) if self.facts(g.file).py => {
                let ta: Vec<V> = targs.iter().map(|t| self.ty(f, *t, &[])).collect();
                self.construct_value(callee, &ta, f, args, None)
            }
            N::Inst(g, _) if self.facts(g.file).py => {
                let v = self.member_value(callee, DUNDER_CALL);
                self.call(v, f, args, targs)
            }
            N::Inst(g, a) => {
                let d = self.def(g);
                let env = self.bind(g.file, &d.tparams, a);
                if let Some(s) = d.shape
                    && let Some(v) = self.call_any(g.file, &self.facts(g.file).shapes[s as usize].calls, env, f, args, targs)
                {
                    return v;
                }
                let vs: Vec<_> = self.bases(g, env).into_iter().map(|b| self.call(b, f, args, targs)).collect();
                self.known(vs)
            }
            N::StdFn(Std::Array | Std::Tuple, REDUCE | REDUCE_RIGHT, _) if args.len() > 1 => self.folded(f, args, targs),
            N::StdFn(s, name, a) => self.std_call(s, name, a, f, args),
            N::GlobalFn(g, name) => self.global_call(g, name, f, args),
            N::Union(u) | N::Inter(u) => {
                let vs = u.iter().map(|v| self.call(*v, f, args, targs)).collect();
                self.known(vs)
            }
            N::Omit(v, _) => self.call(v, f, args, targs),
            N::Ext => {
                // `wrap(projectThing)` or `make<Thing>()` may hand the thing back.
                let mut vs = self.exs(f, args);
                vs.extend(targs.iter().map(|t| self.ty(f, *t, &[])));
                self.outside(&vs)
            }
            _ => self.unknown,
        }
    }

    /// What a call gives, by whichever signatures it may mean.
    fn call_any(&mut self, cf: u32, fs: &'g [FnIx], env: Env<'a>, f: u32, args: &'g [ExId], targs: &'g [TyId]) -> Option<V<'a>> {
        let mut split = vec![];
        self.told = targs.len();
        let fx = self.pick_among(cf, fs, env, f, args, None, &mut split)?;
        let one = self.call_fn(cf, fx, env, f, args, targs);
        if split.is_empty() || one == self.unknown || one == self.ext {
            self.tainted |= !split.is_empty();
            return Some(one);
        }
        let mut all = vec![one];
        for x in split.iter().filter(|x| **x != fx).take(8) {
            let v = self.call_fn(cf, *x, env, f, args, targs);
            if v == self.unknown || v == self.ext || split.len() > 9 {
                self.tainted = true;
                return Some(one);
            }
            all.push(v);
        }
        Some(self.union(all))
    }

    fn call_fn(&mut self, cf: u32, fx: FnIx, env: Env<'a>, f: u32, args: &'g [ExId], targs: &'g [TyId]) -> V<'a> {
        let v = self.call_fn_new(cf, fx, env, f, args, targs);
        if v == self.unknown && cf as usize >= self.amb.own { self.ext } else { v }
    }

    /// `e` where type parameters are bound: `return x as T`, `return (y: T) => ..`.
    fn ex_with(&mut self, f: u32, e: ExId, env: Env<'a>) -> V<'a> {
        if self.deep() {
            return self.unknown;
        }
        if env.is_empty() || self.py || self.go {
            return self.ex(f, e);
        }
        let facts = self.facts(f);
        match facts.exs[e as usize] {
            Ex::As(t) => self.ty(f, t, env),
            Ex::Fn(fx) => self.v(N::Fn(f, fx, env)),
            Ex::Obj(s) => self.v(N::Shape(f, s, env)),
            Ex::Sym(s) if let SymSrc::Typed(t) = facts.syms[s as usize].src => self.ty(f, t, env),
            // `const it = new Service(..); return { it }`
            Ex::Sym(s)
                if let SymSrc::Init(x) = facts.syms[s as usize].src
                    && matches!(facts.exs[x as usize], Ex::New(..) | Ex::As(_) | Ex::Obj(_) | Ex::Fn(_) | Ex::Array(_)) =>
            {
                self.ex_with(f, x, env)
            }
            // `return [() => state as T, (next: T) => { .. }]`
            Ex::Array(ref xs) if !xs.is_empty() && xs.len() < 9 => {
                let vs: Vec<_> = xs.iter().map(|x| self.ex_with(f, *x, env)).collect();
                self.std(Std::Tuple, &vs)
            }
            Ex::OneOf(ref xs) if xs.len() < 9 => {
                let vs: Vec<_> = xs.iter().map(|x| self.ex_with(f, *x, env)).collect();
                self.union(vs)
            }
            // `new Service(..)`, where `Service: Constructor<T>` was given.
            Ex::New(c, ..)
                if let Ex::Sym(s) = facts.exs[c as usize]
                    && let SymSrc::Typed(t) = facts.syms[s as usize].src =>
            {
                let v = self.ty(f, t, env);
                match self.made_by(v) {
                    Some(made) => made,
                    None => self.ex(f, e),
                }
            }
            _ => self.ex(f, e),
        }
    }

    fn call_fn_new(&mut self, cf: u32, fx: FnIx, env: Env<'a>, f: u32, args: &'g [ExId], targs: &'g [TyId]) -> V<'a> {
        let func = &self.facts(cf).funcs[fx as usize];
        if let Some(r) = func.ret {
            let env = self.infer(cf, func, env, f, args, targs, None, None);
            return self.ty(cf, r, env);
        }
        if !func.has_body {
            return self.unknown;
        }
        let env = if self.py || self.go { env } else { self.infer(cf, func, env, f, args, targs, None, None) };
        let mut vs: Vec<V> = func.rets.iter().map(|e| self.ex_with(cf, *e, env)).collect();
        if let Some((_, this)) = env.iter().find(|(k, _)| *k == THIS) {
            for (v, e) in vs.iter_mut().zip(&func.rets) {
                if gives_this(self.facts(cf), *e) {
                    *v = *this;
                }
            }
        }
        let v = self.union(vs);
        if func.is_gen {
            return self.array(if self.facts(cf).py { v } else { self.unknown });
        }
        if func.is_async { self.promise(v) } else { v }
    }

    /// Bind a generic function's parameters from explicit or argument types.
    /// `skip` is the argument being typed right now.
    #[allow(clippy::too_many_arguments)]
    fn infer(
        &mut self,
        cf: u32,
        func: &'g Func,
        env: Env<'a>,
        f: u32,
        args: &'g [ExId],
        targs: &'g [TyId],
        skip: Option<usize>,
        site: Option<ExId>,
    ) -> Env<'a> {
        if self.deep() {
            return env;
        }
        if func.tparams.is_empty() {
            return env;
        }
        let mut out = env.to_vec();
        for (i, &tp) in func.tparams.iter().enumerate() {
            let v = match targs.get(i) {
                Some(t) => Some(self.ty(f, *t, &[])),
                None => self.tell(cf, func, tp, f, args, skip, site, &out),
            };
            if let Some(v) = v {
                out.push(((cf, tp), v));
            }
        }
        self.arena.alloc_slice_copy(&out)
    }

    /// What a type parameter is in one call, by its arguments, by what is wanted, or by default.
    #[allow(clippy::too_many_arguments)]
    fn tell(
        &mut self,
        cf: u32,
        func: &'g Func,
        tp: SymIx,
        f: u32,
        args: &'g [ExId],
        skip: Option<usize>,
        site: Option<ExId>,
        out: &[((u32, SymIx), V<'a>)],
    ) -> Option<V<'a>> {
        if let Some(v) = self.infer_clean(cf, func, tp, f, args, skip) {
            return Some(v);
        }
        // `const s: Store<User> = make(x => ...)`: read it off what is wanted.
        let c = site.and_then(|e| self.facts(f).call_ctx.get(&e).copied());
        if let (Some(c), Some(ret)) = (c, func.ret) {
            let want = self.expected(f, c);
            if !matches!(want.0, N::Unknown | N::Ext | N::Prim)
                && let Some(v) = self.unify(cf, ret, tp, want, 0)
            {
                return Some(v);
            }
        }
        let vague = std::mem::take(&mut self.vague);
        if !self.py
            && !self.go
            // Where a type is wanted, that may tell; a result is read past it.
            && c.is_none()
            && let Some(d) = self.default_of(cf, tp, out)
            && self.untold(cf, func, tp, f, args)
        {
            return Some(d);
        }
        let v = self.fallback(cf, func, tp, args.len(), out);
        if vague && !self.py && !self.go && self.default_of(cf, tp, out).is_some() { Some(self.unknown) } else { v }
    }

    /// What a type parameter is when the arguments did not tell. If one of them should
    /// have, it is at least its bound, and its default is no more than a hint.
    fn fallback(&mut self, cf: u32, func: &'g Func, tp: SymIx, args: usize, env: &[((u32, SymIx), V<'a>)]) -> Option<V<'a>> {
        let default = self.default_of(cf, tp, env);
        if self.py || self.go || !func.params.iter().take(args).any(|p| p.1.is_some_and(|t| self.mentions(cf, t, tp, 0))) {
            return default;
        }
        let parts = match default {
            Some(d) if matches!(d.0, N::Inst(..) | N::Shape(..)) => [self.unknown, d],
            Some(_) => return default,
            None => {
                let SymSrc::TypeParam(Some(b), _) = self.facts(cf).syms[tp as usize].src else { return None };
                // `C extends Callback | undefined` may well be neither.
                if matches!(&self.facts(cf).tys[b as usize], Ty::Union(ts) if ts.iter().any(|t| matches!(self.facts(cf).tys[*t as usize], Ty::Prim)))
                {
                    return Some(self.unknown);
                }
                let env = self.arena.alloc_slice_copy(env);
                let b = self.ty(cf, b, env);
                if !matches!(b.0, N::Inst(..) | N::Shape(..)) {
                    return None;
                }
                [b, self.unknown]
            }
        };
        // Its first part says whether it asks for anything: see `required`.
        let l = self.list(&parts);
        Some(self.v(N::Inter(l)))
    }

    /// None of the arguments says anything about this type parameter, so it is its default.
    fn untold(&self, cf: u32, func: &'g Func, tp: SymIx, f: u32, args: &'g [ExId]) -> bool {
        !func.rest
            && func.params.iter().zip(args).all(|((_, t), a)| {
                let Some(t) = t else { return true };
                if !self.mentions(cf, *t, tp, 0) {
                    return true;
                }
                let facts = self.facts(f);
                let Ex::Obj(s) = facts.exs[*a as usize] else { return false };
                let given = &facts.shapes[s as usize];
                given.spreads.is_empty() && !given.open && !self.asks(cf, *t, tp, given, 0)
            })
    }

    /// Does the type of a member given here involve type parameter `tp`? True when unsure.
    fn asks(&self, f: u32, t: TyId, tp: SymIx, given: &Shape, d: u32) -> bool {
        if d > 6 {
            return true;
        }
        let of = |f: u32, s: ShapeIx, tp: SymIx| {
            let sh = &self.facts(f).shapes[s as usize];
            !sh.calls.is_empty()
                || !sh.news.is_empty()
                || sh.index.is_some()
                || sh.open
                || sh
                    .members
                    .iter()
                    .any(|m| given.members.iter().any(|g| g.name == m.name) && m.ty.is_none_or(|t| self.mentions(f, t, tp, 0)))
        };
        match &self.facts(f).tys[t as usize] {
            Ty::Shape(s) => of(f, *s, tp),
            Ty::Inter(ts) => ts.iter().any(|t| self.mentions(f, *t, tp, 0) && self.asks(f, *t, tp, given, d + 1)),
            Ty::Sym(s, a) if *s != tp => {
                let Exported::Defs(ds) = self.sym_target(f, *s) else { return true };
                ds.is_empty()
                    || ds.into_iter().any(|g| {
                        let def = self.def(g);
                        a.iter().enumerate().any(|(i, t)| {
                            if !self.mentions(f, *t, tp, 0) {
                                return false;
                            }
                            let Some(&p) = def.tparams.get(i) else { return true };
                            match def.kind {
                                Kind::Type => def.ty.is_none_or(|t| self.asks(g.file, t, p, given, d + 1)),
                                Kind::Interface => {
                                    def.shape.is_none_or(|s| of(g.file, s, p))
                                        || def
                                            .bases
                                            .iter()
                                            .any(|b| self.mentions(g.file, *b, p, 0) && self.asks(g.file, *b, p, given, d + 1))
                                }
                                _ => true,
                            }
                        })
                    })
            }
            _ => true,
        }
    }

    /// Leaves `vague` as this parameter alone makes it.
    fn infer_clean(&mut self, cf: u32, func: &'g Func, tp: SymIx, f: u32, args: &'g [ExId], skip: Option<usize>) -> Option<V<'a>> {
        self.vague = false;
        self.infer_one(cf, func, tp, f, args, skip)
    }

    fn infer_one(&mut self, cf: u32, func: &'g Func, tp: SymIx, f: u32, args: &'g [ExId], skip: Option<usize>) -> Option<V<'a>> {
        for (pi, (_, pt)) in func.params.iter().enumerate() {
            let Some(pt) = pt else { continue };
            if pi >= args.len() || !self.mentions(cf, *pt, tp, 0) {
                continue;
            }
            // The argument being typed tells by those of its members that need no telling.
            if skip == Some(pi) {
                let Ex::Obj(s) = self.facts(f).exs[args[pi] as usize] else { continue };
                if self.py || self.go || matches!(self.facts(cf).tys[*pt as usize], Ty::Sym(..)) && self.is_bare(cf, *pt, tp) {
                    continue;
                }
                let env = self.arena.alloc_slice_copy(&[((UPTO, self.upto), self.unknown)]);
                let part = self.v(N::Shape(f, s, env));
                match self.unify(cf, *pt, tp, part, 0) {
                    Some(v) if v != self.unknown && v != part => return Some(v),
                    _ => continue,
                }
            }
            let is_rest = func.rest && pi + 1 == func.params.len();
            let av = if is_rest {
                let vs = self.exs(f, &args[pi..]);
                self.std(Std::Tuple, &vs)
            } else {
                self.arg(f, args, pi)
            };
            if let Some(v) = self.unify(cf, *pt, tp, av, 0)
                && v != self.unknown
            {
                self.tainted |= !self.py && !self.go && self.is_narrowed(f, args[pi]);
                return Some(v);
            }
        }
        None
    }

    fn is_bare(&self, f: u32, t: TyId, tp: SymIx) -> bool {
        match self.facts(f).tys[t as usize] {
            Ty::Sym(s, _) => s == tp,
            _ => false,
        }
    }

    /// `T`, or a list of it.
    fn is_bare_list(&self, f: u32, t: TyId, tp: SymIx) -> bool {
        match self.facts(f).tys[t as usize] {
            Ty::Array(e) => self.is_bare(f, e, tp),
            _ => self.is_bare(f, t, tp),
        }
    }

    fn mentions(&self, f: u32, t: TyId, tp: SymIx, d: u32) -> bool {
        if d > 12 {
            return false;
        }
        let any = |ts: &[TyId]| ts.iter().any(|t| self.mentions(f, *t, tp, d + 1));
        match &self.facts(f).tys[t as usize] {
            Ty::Sym(s, a) => *s == tp || any(a),
            Ty::Global(_, a) | Ty::Qual(_, _, a) => any(a),
            Ty::ClassOf(e) | Ty::Array(e) | Ty::Mapped(e) | Ty::Spread(e) | Ty::MapOver(_, _, e) => any(&[*e]),
            Ty::Cond(ts) => any(&ts[2..]),
            Ty::Tuple(a) | Ty::Union(a) | Ty::Inter(a) => any(a),
            Ty::Fn(fx) => {
                let func = &self.facts(f).funcs[*fx as usize];
                func.params.iter().filter_map(|p| p.1).chain(func.ret).any(|t| any(&[t]))
            }
            Ty::Shape(s) => {
                let sh = &self.facts(f).shapes[*s as usize];
                let made = sh.news.iter().chain(&sh.calls).filter_map(|fx| self.facts(f).funcs[*fx as usize].ret);
                let taken = sh.calls.iter().flat_map(|fx| self.facts(f).funcs[*fx as usize].params.iter().filter_map(|p| p.1));
                sh.members.iter().filter_map(|m| m.ty).chain(made).chain(taken).any(|t| any(&[t]))
            }
            _ => false,
        }
    }

    /// If parameter type `t` mentions type parameter `tp`, read it off `v`.
    fn unify(&mut self, f: u32, t: TyId, tp: SymIx, v: V<'a>, d: u32) -> Option<V<'a>> {
        if self.deep() {
            return None;
        }
        if d > 24 {
            return None;
        }
        let facts = self.facts(f);
        match &facts.tys[t as usize] {
            Ty::Sym(s, _) if *s == tp => Some(v),
            t @ (Ty::Sym(_, a) | Ty::Qual(_, _, a)) => {
                let i = a.iter().position(|t| self.mentions(f, *t, tp, 0))?;
                let of = match t {
                    Ty::Sym(s, _) => self.sym_target(f, *s),
                    Ty::Qual(q, n, _) => self.qualified(f, *q, *n),
                    _ => return None,
                };
                let Exported::Defs(ds) = of else {
                    return None;
                };
                for g in ds {
                    let def = self.def(g);
                    let Some(&p) = def.tparams.get(i) else {
                        continue;
                    };
                    // A value made from this very alias remembers its arguments.
                    if def.kind == Kind::Type
                        && let Some(iv) = self.alias_arg(v, g.file, p)
                    {
                        return self.unify(f, a[i], tp, iv, d + 1);
                    }
                    let inner = match (def.kind, *v.0) {
                        // `Box<T>` against an instance of `Box`.
                        (_, N::Inst(vg, va)) if vg == g => va.get(i).copied(),
                        // Or of a class made from `Box`.
                        (Kind::Class, N::Inst(..)) if facts.py => {
                            let up =
                                self.order(v, 0).iter().find_map(|b| if let N::Inst(b, a) = *b.0 { (b == g).then_some(a) } else { None });
                            up.and_then(|a| a.get(i).copied())
                        }
                        // `type Fn<T> = (x: T) => void`: look inside the alias.
                        (Kind::Type, _) => def.ty.and_then(|t| self.unify(g.file, t, p, v, d + 1)),
                        (Kind::Interface | Kind::Class, _) => {
                            let here = def.shape.and_then(|s| self.unify_shape(g.file, s, p, v, d));
                            here.or_else(|| def.bases.iter().find_map(|b| self.unify(g.file, *b, p, v, d + 1)))
                        }
                        _ => None,
                    };
                    if let Some(iv) = inner {
                        return self.unify(f, a[i], tp, iv, d + 1);
                    }
                }
                None
            }
            Ty::Array(e) => {
                let v = self.elem(v);
                self.unify(f, *e, tp, v, d + 1)
            }
            Ty::Tuple(ts) => ts.iter().enumerate().find_map(|(i, t)| {
                if let Ty::Spread(t) = facts.tys[*t as usize] {
                    let tail = ts.len() - i - 1;
                    let N::Std(Std::Tuple, a) = *v.0 else {
                        return None;
                    };
                    let mid = self.std(Std::Tuple, a.get(i..a.len().saturating_sub(tail))?);
                    return self.unify(f, t, tp, mid, d + 1);
                }
                let v = self.item(v, i);
                self.unify(f, *t, tp, v, d + 1)
            }),
            Ty::Fn(fx) => {
                let func = &facts.funcs[*fx as usize];
                let (ps, rest) = (&func.params, func.rest);
                if let Some(r) = &func.ret
                    && self.mentions(f, *r, tp, 0)
                {
                    let is_fn = matches!(v.0, N::Fn(..) | N::Over(..));
                    let v = self.returns(v);
                    self.vague |= is_fn && v == self.unknown;
                    if v != self.unknown
                        && let Some(v) = self.unify(f, *r, tp, v, d + 1)
                    {
                        return Some(v);
                    }
                }
                for (i, (_, p)) in ps.iter().enumerate() {
                    let Some(p) = p else { continue };
                    if !self.mentions(f, *p, tp, 0) {
                        continue;
                    }
                    let pv = if rest && i + 1 == ps.len() {
                        let vs: Vec<V> = (i..i + 6).map(|j| self.param_of(v, j as u32)).collect();
                        if vs.iter().all(|v| *v == self.unknown) {
                            continue;
                        }
                        self.std(Std::Tuple, &vs)
                    } else {
                        self.param_of(v, i as u32)
                    };
                    if pv != self.unknown
                        && let Some(v) = self.unify(f, *p, tp, pv, d + 1)
                    {
                        return Some(v);
                    }
                }
                None
            }
            Ty::Global(G_PROMISE | G_PROMISE_LIKE, a) => {
                let whole = v;
                let v = self.awaited(v);
                // `use<T>(x: Promise<T> | Context<T>)`, given a context.
                if v == whole && !self.py && matches!(v.0, N::Inst(..)) {
                    return None;
                }
                self.unify(f, *a.first()?, tp, v, d + 1)
            }
            Ty::Global(
                G_ITERABLE | G_READONLY_ARRAY | G_ARRAY | G_SET | G_READONLY_SET | G_ASYNC_ITERABLE | G_GENERATOR | G_ASYNC_GENERATOR,
                a,
            ) => {
                let v = self.elem(v);
                self.unify(f, *a.first()?, tp, v, d + 1)
            }
            Ty::Global(G_RECORD, a) => {
                let v = self.index(v);
                self.unify(f, *a.get(1)?, tp, v, d + 1)
            }
            // It may have more than `v` shows.
            Ty::Global(OMIT | PICK | PARTIAL, a) => {
                let part = v;
                let v = self.unify(f, *a.first()?, tp, v, d + 1)?;
                if v != part {
                    return Some(v);
                }
                let l = self.list(&[v, self.unknown]);
                Some(self.v(N::Inter(l)))
            }
            Ty::Global(READONLY | REQUIRED | NO_INFER, a) => self.unify(f, *a.first()?, tp, v, d + 1),
            Ty::ClassOf(t) => {
                let N::Static(g) = *v.0 else { return None };
                let v = self.inst(g, &[]);
                self.unify(f, *t, tp, v, d + 1)
            }
            Ty::Shape(s) => self.unify_shape(f, *s, tp, v, d),
            // `T | Promise<T>`: what is spelled out says more.
            Ty::Union(ts) | Ty::Inter(ts) => {
                let bare = |t: &&TyId| matches!(facts.tys[**t as usize], Ty::Sym(s, _) if s == tp);
                let made = |t: &&TyId| match facts.tys[**t as usize] {
                    Ty::Global(G_PROMISE | G_PROMISE_LIKE, _) => matches!(v.0, N::Std(Std::Promise, _)),
                    // What a generator gives is seen as a list too.
                    Ty::Array(_) | Ty::Global(G_ASYNC_ITERABLE | G_ITERABLE | G_GENERATOR | G_ASYNC_GENERATOR, _) => {
                        matches!(v.0, N::Std(Std::Array | Std::Tuple, _))
                    }
                    _ => false,
                };
                if matches!(facts.tys[t as usize], Ty::Union(_))
                    && let Some(t) = ts.iter().find(made)
                    && self.mentions(f, *t, tp, 0)
                {
                    // A list given for `T | AsyncIterable<T>` is most likely the `T`; what a
                    // stream was made from is not kept, so another argument has to tell.
                    let late = matches!(facts.tys[*t as usize], Ty::Global(G_ASYNC_ITERABLE | G_ASYNC_GENERATOR, _));
                    if late && self.elem(v) != self.unknown && ts.iter().any(|t| bare(&t)) {
                        self.vague = true;
                        return None;
                    }
                    return self.unify(f, *t, tp, v, d + 1);
                }
                // `(draft: T) => void | T`, given one that returns nothing, says nothing.
                let nothing = |t: &TyId| matches!(facts.tys[*t as usize], Ty::Prim);
                if !self.py && v == self.prim && matches!(facts.tys[t as usize], Ty::Union(_)) && ts.iter().any(nothing) {
                    return None;
                }
                let spelled = ts.iter().filter(|t| !bare(t)).chain(ts.iter().filter(bare));
                {
                    let unknown = self.unknown;
                    spelled.filter_map(|t| self.unify(f, *t, tp, v, d + 1)).find(|v| *v != unknown)
                }
            }
            Ty::Cond(ts) => {
                let bare = |t: &&TyId| matches!(facts.tys[**t as usize], Ty::Sym(s, _) if s == tp);
                let ways = &ts[2..];
                let plain = ways.iter().filter(bare).chain(ways.iter().filter(|t| !bare(t)));
                {
                    let unknown = self.unknown;
                    plain.filter_map(|t| self.unify(f, *t, tp, v, d + 1)).find(|v| *v != unknown)
                }
            }
            _ => None,
        }
    }

    fn unify_shape(&mut self, f: u32, s: ShapeIx, tp: SymIx, v: V<'a>, depth: u32) -> Option<V<'a>> {
        if self.deep() {
            return None;
        }
        let sh = &self.facts(f).shapes[s as usize];
        // `{ new (def: D): T }`, `{ (x: number): T }`
        for (fx, new) in sh.news.iter().map(|x| (x, true)).chain(sh.calls.iter().map(|x| (x, false))) {
            let Some(r) = self.facts(f).funcs[*fx as usize].ret.filter(|r| self.mentions(f, *r, tp, 0)) else { continue };
            let made = if new { self.made_by(v) } else { Some(self.returns(v)) };
            if let Some(made) = made.filter(|m| *m != self.unknown && *m != self.ext)
                && let Some(v) = self.unify(f, r, tp, made, depth + 1)
            {
                return Some(v);
            }
        }
        // `{ (props: P): Node }`
        for fx in &sh.calls {
            for (i, (_, p)) in self.facts(f).funcs[*fx as usize].params.iter().enumerate() {
                let Some(p) = p.filter(|p| self.mentions(f, *p, tp, 0)) else { continue };
                let given = self.param_of(v, i as u32);
                if given != self.unknown
                    && given != self.ext
                    && let Some(v) = self.unify(f, p, tp, given, depth + 1)
                {
                    return Some(v);
                }
            }
        }
        for m in &sh.members {
            let Some(t) = m.ty else {
                // A method: `interface { Get() T }`, or one of a protocol.
                let facts = self.facts(f);
                if let Some(d) = m.def
                    && let Some(fx) = facts.defs[d as usize].funcs.first()
                    && let Some(r) = facts.funcs[*fx as usize].ret
                    && self.mentions(f, r, tp, 0)
                {
                    let mv = self.member_value(v, m.name);
                    let mv = self.returns(mv);
                    if mv != self.unknown
                        && let Some(v) = self.unify(f, r, tp, mv, depth + 1)
                    {
                        return Some(v);
                    }
                }
                continue;
            };
            if !self.mentions(f, t, tp, 0) {
                continue;
            }
            let mv = self.member_value(v, m.name);
            if mv != self.unknown
                && let Some(v) = self.unify(f, t, tp, mv, depth + 1)
            {
                return Some(v);
            }
        }
        None
    }

    fn global_member(&mut self, g: Name, name: Name) -> V<'a> {
        match (g, name) {
            (G_PROMISE, ALL | ALL_SETTLED | RACE | ANY | RESOLVE)
            | (G_OBJECT, VALUES | ENTRIES | ASSIGN | FREEZE | SEAL)
            | (G_ARRAY, FROM) => self.v(N::GlobalFn(g, name)),
            (GLOBAL_THIS | WINDOW | SELF_ | GLOBAL, _) => {
                let ds: Vec<Gid> =
                    [&self.amb.globals, &self.amb.lib].iter().filter_map(|m| m.get(&nm("Window"))).flatten().copied().collect();
                for g in ds {
                    let w = self.inst(g, &[]);
                    if !self.member_defs(w, name).0.is_empty() {
                        return self.member_value(w, name);
                    }
                }
                self.unknown
            }
            _ => match self.amb.lib.get(&g) {
                Some(ds) => {
                    let on = self.exported_value(Exported::Defs(ds.clone()));
                    let v = self.member_value(on, name);
                    if v == self.unknown { self.ext } else { v }
                }
                None => self.ext,
            },
        }
    }

    fn global_call(&mut self, g: Name, name: Name, f: u32, args: &'g [ExId]) -> V<'a> {
        let a0 = self.arg(f, args, 0);
        match (g, name) {
            (G_PROMISE, ALL) => {
                let v = match *a0.0 {
                    N::Std(Std::Tuple, a) => {
                        let vs: Vec<_> = a.iter().map(|v| self.awaited(*v)).collect();
                        self.std(Std::Tuple, &vs)
                    }
                    _ => {
                        let e = self.elem(a0);
                        let e = self.awaited(e);
                        self.array(e)
                    }
                };
                self.std(Std::Promise, &[v])
            }
            (G_PROMISE, RACE | ANY) => {
                let e = self.elem(a0);
                self.promise(e)
            }
            (G_PROMISE, RESOLVE) => self.promise(a0),
            (G_OBJECT, VALUES) => {
                let v = self.index(a0);
                self.array(v)
            }
            (G_OBJECT, ENTRIES) => {
                let kv = [self.str, self.index(a0)];
                let t = self.std(Std::Tuple, &kv);
                self.array(t)
            }
            (G_OBJECT, FREEZE | SEAL) => a0,
            (G_OBJECT, ASSIGN) => {
                let vs = self.exs(f, args);
                self.many(vs, true)
            }
            (G_ARRAY, FROM) => {
                let e = if args.len() > 1 { self.callback(f, args, 1) } else { self.elem(a0) };
                self.array(e)
            }
            _ => self.unknown,
        }
    }

    /// What calling a method of a JavaScript string gives.
    fn text_method(&self, name: Name) -> V<'a> {
        match self.text_methods.get(&name) {
            Some(true) => self.str,
            Some(false) => self.prim,
            None => self.unknown,
        }
    }

    /// What `xs.reduce(callback, start)` gives: what is written, else the start.
    fn folded(&mut self, f: u32, args: &'g [ExId], targs: &'g [TyId]) -> V<'a> {
        if let Some(t) = targs.first() {
            return self.ty(f, *t, &[]);
        }
        if let Ex::Fn(fx) = self.facts(f).exs[args[0] as usize]
            && let Some((_, Some(t))) = self.facts(f).funcs[fx as usize].params.first()
        {
            return self.ty(f, *t, &[]);
        }
        self.arg(f, args, 1)
    }

    fn std_call(&mut self, s: Std, name: Name, a: &'a [V<'a>], f: u32, args: &'g [ExId]) -> V<'a> {
        let me = self.v(N::Std(s, a));
        let at = |i: usize| a.get(i).copied().unwrap_or(self.unknown);
        match (s, name) {
            // An iterator gives `{ value, done }`.
            (Std::Array | Std::Tuple, NEXT) if !self.py && !self.go => self.unknown,
            (Std::Str, MATCH) if !self.py && !self.go => match self.amb.lib.get(&REG_EXP_MATCH) {
                Some(ds) => self.named(ds, &[]),
                None => self.unknown,
            },
            (Std::Str, _) if !self.py && !self.go && name != SPLIT => self.text_method(name),
            (Std::Str, SPLIT | MATCH) => self.array(self.str),
            (Std::Str, _) => self.str,
            (Std::Array, FIND | FIND_LAST) => {
                let e = self.elem(me);
                self.those_told(e, f, args)
            }
            (Std::Array | Std::Tuple, FIND | FIND_LAST | POP | POP_LEFT | SHIFT | AT | SEND | NEXT) => self.elem(me),
            (
                Std::Array | Std::Tuple,
                FILTER | SLICE | REVERSE | SORT | TO_SORTED | TO_REVERSED | SPLICE | VALUES | CONCAT | WITH | FILL,
            ) => {
                let e = self.elem(me);
                let e = if name == FILTER { self.those_told(e, f, args) } else { e };
                self.array(e)
            }
            (Std::Array | Std::Tuple, MAP_) => {
                let e = self.callback(f, args, 0);
                self.array(e)
            }
            (Std::Array | Std::Tuple, FLAT_MAP) => {
                let v = self.callback(f, args, 0);
                let e = self.elem(v);
                self.array(e)
            }
            (Std::Array | Std::Tuple, FLAT) => {
                let e = self.elem(me);
                let e = self.elem(e);
                self.array(e)
            }
            (Std::Array | Std::Tuple, ENTRIES) => {
                let kv = [self.prim, self.elem(me)];
                let t = self.std(Std::Tuple, &kv);
                self.array(t)
            }
            (Std::Array | Std::Tuple, REDUCE | REDUCE_RIGHT) => self.elem(me),
            (Std::Array | Std::Tuple, JOIN) => self.str,
            (Std::Map, GET | SETDEFAULT | POP) => at(1),
            (Std::Map | Std::Set | Std::Array, COPY) => me,
            (Std::Tuple, COPY) => {
                let e = self.elem(me);
                self.array(e)
            }
            (Std::Set, POP) => at(0),
            (Std::Map, ITEMS) => {
                let t = self.v(N::Std(Std::Tuple, a));
                self.array(t)
            }
            (Std::Map, VALUES) => self.array(at(1)),
            (Std::Map, KEYS) => self.array(at(0)),
            (Std::Map, ENTRIES) => {
                let t = self.v(N::Std(Std::Tuple, a));
                self.array(t)
            }
            (Std::Map, SET_) | (Std::Set, ADD) => me,
            (Std::Set, VALUES | KEYS) => self.array(at(0)),
            (Std::Promise, THEN) => {
                let v = self.callback(f, args, 0);
                self.promise(v)
            }
            // What the handler gives stands in for it.
            (Std::Promise, CATCH) if !self.py && !self.go => {
                let held = at(0);
                let v = self.callback(f, args, 0);
                let v = self.union(vec![held, v]);
                self.promise(v)
            }
            (Std::Promise, CATCH | FINALLY) => me,
            _ => self.prim,
        }
    }
}

fn both(a: Option<bool>, b: Option<bool>) -> Option<bool> {
    match (a, b) {
        (Some(false), _) | (_, Some(false)) => Some(false),
        (Some(true), Some(true)) => Some(true),
        _ => None,
    }
}

/// The names in a literal type or a union of them.
fn literals(v: V) -> Option<Vec<Name>> {
    match *v.0 {
        N::Lit(n) => Some(vec![n]),
        N::Union(u) => u.iter().map(|v| if let N::Lit(n) = v.0 { Some(*n) } else { None }).collect(),
        _ => None,
    }
}

/// Index of a symbol inside its file, from its address.
fn sym_ix(f: &FileFacts, s: &Sym) -> SymIx {
    ((s as *const Sym as usize - f.syms.as_ptr() as usize) / size_of::<Sym>()) as u32
}

const _: Name = ERROR;
