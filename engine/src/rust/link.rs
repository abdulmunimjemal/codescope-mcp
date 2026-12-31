//! What every reference of the project's own Rust files means, and what is wrong with them.

use super::infer::*;
use super::names::*;
use super::*;
use crate::link::{Edge, File, Gid, Lack, Links, Misfit};
use rustc_hash::FxHashSet;
use std::sync::atomic::{AtomicUsize, Ordering};

const STACK: usize = 256 << 20;

/// Runs `f` for each of `n` things on all threads, each with a state of its own.
fn on_all<S, O: Send>(n: usize, start: impl Fn() -> S + Sync, f: impl Fn(&mut S, usize) + Sync, end: impl Fn(S) -> O + Sync) -> Vec<O> {
    let next = AtomicUsize::new(0);
    let threads = std::env::var("RAYON_NUM_THREADS").ok().and_then(|n| n.parse().ok());
    let threads = threads.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, |n| n.get())).min(n.max(1));
    std::thread::scope(|s| {
        let work = || {
            let mut state = start();
            while let i = next.fetch_add(1, Ordering::Relaxed)
                && i < n
            {
                f(&mut state, i);
            }
            end(state)
        };
        let hs: Vec<_> =
            (0..threads).map(|_| std::thread::Builder::new().stack_size(STACK).spawn_scoped(s, work).expect("spawn")).collect();
        hs.into_iter().map(|h| h.join().expect("linker thread")).collect()
    })
}

/// Who implements what, over all files.
fn table(w: &World) -> Table {
    let none = Table::default();
    let known = Known::find(&Names::new(w));
    // Of a file in many crates, one is enough.
    let files: Vec<u32> = (0..w.files.len() as u32).filter(|f| !w.of_file[*f as usize].is_empty()).collect();
    let parts = on_all(
        files.len(),
        || (Infer::new(w, &none), Table::default()),
        |(inf, t), i| {
            let f = files[i];
            let r = w.rs(f);
            for (ix, im) in r.impls.iter().enumerate() {
                let head = inf.head_of(f, im.ty);
                if im.dim && w.there(f, im.line) == Some(false) {
                    continue;
                }
                let me = Im { file: f, ix: ix as u32, head };
                // For what, nobody can say here.
                let of = im.of.and_then(|p| inf.trait_at(f, p));
                if (head == Head::Odd || im.of.is_some() && of.is_none()) && !w.is_std(f) {
                    let c = w.krate_of(f);
                    t.astray.extend(im.items.iter().map(|x| (c, r.items[*x as usize].name)));
                    t.strays.extend(of.filter(|_| head == Head::Odd).map(|o| (c, o)));
                }
                match im.of {
                    None => {
                        for x in &im.items {
                            t.own.entry(r.items[*x as usize].name).or_default().push(Cand { im: me, it: It { file: f, ix: *x } });
                        }
                    }
                    Some(_) => {
                        if let Some(of) = of {
                            t.by_trait.entry(of).or_default().push(me);
                        }
                    }
                }
            }
            for (ix, it) in r.items.iter().enumerate() {
                let me = It { file: f, ix: ix as u32 };
                if let What::Trait { items, .. } = &it.what {
                    for x in items {
                        t.traits.entry(r.items[*x as usize].name).or_default().push((me, It { file: f, ix: *x }));
                    }
                }
                if !it.derives.is_empty() {
                    let all = it.derives.iter().filter_map(|d| {
                        known.of.iter().find(|(n, _)| name(n) == *d).map(|k| *k.1).or_else(|| {
                            let m = w.at(f, it.scope, NO)?;
                            inf.n.lexical(m, *d, Ns::Type).all.iter().find_map(|(r, _)| match r {
                                Res::Item(i, _) if matches!(w.item(*i).what, What::Trait { .. }) => Some(*i),
                                _ => None,
                            })
                        })
                    });
                    t.derives.insert(me, all.collect());
                }
            }
        },
        |s| s.1,
    );
    let mut out = Table { known: known.clone(), ..Table::default() };
    for p in parts {
        p.by_trait.into_iter().for_each(|(k, v)| out.by_trait.entry(k).or_default().extend(v));
        p.own.into_iter().for_each(|(k, v)| out.own.entry(k).or_default().extend(v));
        p.traits.into_iter().for_each(|(k, v)| out.traits.entry(k).or_default().extend(v));
        out.derives.extend(p.derives);
        out.astray.extend(p.astray);
        out.strays.extend(p.strays);
    }
    out.by_trait.values_mut().for_each(|v| v.sort_unstable_by_key(|i| (i.file, i.ix)));
    for (of, all) in &out.by_trait {
        all.iter().for_each(|i| out.by_head.entry((*of, i.head)).or_default().push(*i));
    }
    out.own.values_mut().for_each(|v| v.sort_unstable_by_key(|c| c.it));
    out.traits.values_mut().for_each(|v| v.sort_unstable());
    out
}

/// Items of a file that a thread takes at a time.
const PART: usize = 24;

/// What one thread has found.
#[derive(Default)]
struct Found {
    links: Links,
}

pub fn link(files: &[File], own: usize, out: &mut Links) {
    let Some(crates) = files.iter().find_map(|f| f.facts.rust.as_ref()?.crates.clone()) else { return };
    let w = World::new(files, own, &crates);
    crate::project::trace("rust: modules");
    let tab = table(&w);
    crate::project::trace("rust: impls");
    let mut parts: Vec<(u32, usize)> = vec![];
    for f in 0..own as u32 {
        if files[f as usize].facts.rust.is_some() {
            parts.extend((0..=w.rs(f).items.len().div_ceil(PART)).map(|p| (f, p)));
        }
    }
    let all = on_all(
        parts.len(),
        || (Infer::new(&w, &tab), Found::default()),
        |(inf, found), i| {
            let (f, part) = parts[i];
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if part == 0 { outside_functions(inf, found, f) } else { functions(inf, found, f, (part - 1) * PART) }
            }));
            if done.is_err() {
                *inf = Infer::new(&w, &tab);
                found.links.failed.push(f);
                return;
            }
            let o = std::mem::take(&mut inf.out);
            keep(&w, found, f, o);
            inf.tidy();
        },
        |s| s.1.links,
    );
    for l in all {
        out.edges.extend(l.edges);
        out.possible.extend(l.possible);
        out.absent.extend(l.absent);
        out.inherited.extend(l.inherited);
        out.undeclared.extend(l.undeclared);
        out.misfits.extend(l.misfits);
        out.lacking.extend(l.lacking);
        out.strays.extend(l.strays);
        out.overrides.extend(l.overrides);
        out.outward.extend(l.outward);
        out.failed.extend(l.failed);
        out.limited += l.limited;
    }
    crate::project::trace("rust: linked");
}

/// Takes over what was found out about file `f`.
fn keep(w: &World, to: &mut Found, f: u32, o: Out) {
    let facts = &w.files[f as usize].facts;
    // A file that no crate has, such as a sample for the tests of a parser, is not compiled.
    let loose = w.krate_of(f) == NO;
    let quiet = |line: u32| loose || w.there(f, line) != Some(true);
    let sure = |rf: &Ix| !quiet(facts.refs[*rf as usize].line);
    let l = &mut to.links;
    let linked: FxHashSet<Ix> = o.edges.iter().map(|e| e.0).collect();
    l.edges.extend(o.edges.iter().filter(|e| w.is_own(e.1.file)).map(|&(rf, to)| Edge { file: f, rf, to }));
    l.possible.extend(o.possible.iter().filter(|r| !linked.contains(r)).map(|r| (f, *r)));
    let at = |all: Vec<Ix>| -> Vec<(u32, u32)> { all.into_iter().filter(|r| !linked.contains(r)).filter(sure).map(|r| (f, r)).collect() };
    l.absent.extend(at(o.absent));
    l.inherited.extend(at(o.inherited));
    l.undeclared.extend(at(o.undeclared));
    let bad = o.misfits.into_iter().filter(|m| sure(&m.0));
    l.misfits.extend(bad.map(|(rf, to, why)| Misfit { at: (f, rf), to, why, line: None }));
    let lacks = o.lacks.into_iter().filter(|l| !quiet(l.0));
    l.lacking.extend(lacks.map(|(line, member, by, differs)| Lack { file: f, line, member, by, differs, made: None }));
    l.limited += o.limited;
}

/// Bodies of some functions, and values of constants.
fn functions(inf: &mut Infer, _: &mut Found, f: u32, from: usize) {
    let w = inf.w;
    let r = w.rs(f);
    let Some(&inst) = w.of_file[f as usize].first() else { return };
    for it in r.items.iter().skip(from).take(PART) {
        match &it.what {
            What::Fn(x) => {
                if let Some(b) = x.body {
                    inf.body(inst, it.scope, it.around, &x.params, Some(x.take), x.ret, b);
                }
            }
            What::Const { ty, ex: Some(e), .. } => inf.body(inst, it.scope, it.around, &[], None, Some(*ty), *e),
            _ => {}
        }
    }
}

/// Everything of a file besides: imports, types, and whether each `impl` fits its trait.
fn outside_functions(inf: &mut Infer, found: &mut Found, f: u32) {
    let w = inf.w;
    let r = w.rs(f);
    let Some(&inst) = w.of_file[f as usize].first() else { return };
    let base = w.insts[inst as usize].base;
    inf.enter(inst);
    inf.out.possible.extend(&r.soup);
    for &(e, scope, around) in &r.extra {
        inf.body(inst, scope, around, &[], None, None, e);
    }
    inf.enter(inst);
    for u in &r.uses {
        let p = &r.paths[u.path as usize];
        let m = base + u.scope;
        let kinds: &[Ns] = if u.name.is_none() || u.only_type { &[Ns::Type] } else { &[Ns::Type, Ns::Value, Ns::Macro] };
        let ends: Vec<Walked> = kinds.iter().map(|ns| inf.n.walk(m, p, *ns, true)).collect();
        let found = ends.iter().any(|e| matches!(e.end, End::Found(_)));
        for e in ends.iter().filter(|e| !matches!(e.end, End::Missing(..)) && !(found && matches!(e.end, End::Doubt(_)))) {
            inf.link_steps(&p.segs, e, true);
        }
        // `mod ensure` that is private says nothing of `ensure!`.
        let hidden = ends.iter().find(|e| matches!(e.end, End::Missing(_, Some(Res::Item(i, _))) if w.is_own(i.file))).filter(|_| !found);
        if let Some(e) = hidden {
            inf.link_steps(&p.segs, e, true);
        } else if ends.iter().all(|e| matches!(e.end, End::Missing(..) | End::Of(..))) {
            // As far as any of them got.
            let far = |e: &&Walked| if let End::Missing(i, _) = e.end { i + 1 } else { 0 };
            let best = ends.iter().max_by_key(far).expect("one at least");
            inf.link_steps(&p.segs, best, true);
        }
    }
    for t in &r.tys {
        match t {
            T::Path(p) => type_path(inf, base, *p),
            T::Dyn(b) | T::Impl(b) => b.iter().for_each(|b| type_path(inf, base, b.path)),
            _ => {}
        }
    }
    for g in &r.gens {
        let all = g.params.iter().flat_map(|p| p.bounds.iter()).chain(g.wheres.iter().flat_map(|w| w.1.iter()));
        all.for_each(|b| type_path(inf, base, b.path));
    }
    for it in &r.items {
        if let What::Trait { supers: b, .. } | What::Alias { bounds: b, .. } = &it.what {
            b.iter().for_each(|b| type_path(inf, base, b.path));
        }
    }
    for m in r.makers.iter().map(|m| m.path).chain(r.loose.iter().copied()) {
        let scope = r.paths[m as usize].scope;
        inf.at(base + scope);
        inf.link_macro(m);
        // `#[derive(a::B)]`, `#[error(..)]`: whatever it is, a type may be meant as well.
    }
    for (i, im) in r.impls.iter().enumerate() {
        implements(inf, found, f, base, i as u32, im);
    }
}

fn type_path(inf: &mut Infer, base: ModId, p: Ix) {
    let w = inf.w;
    let r = w.rs(inf.file());
    let path = &r.paths[p as usize];
    let m = base + path.scope;
    inf.at(m);
    inf.link_type(p);
}

fn implements(inf: &mut Infer, found: &mut Found, f: u32, base: ModId, i: Ix, im: &Impl) {
    let w = inf.w;
    let r = w.rs(f);
    let Some(p) = im.of else { return };
    inf.at(base + im.scope);
    type_path(inf, base, p);
    let Some(of) = inf.trait_at(f, p) else { return };
    if im.not {
        return;
    }
    let to = w.item(of);
    let What::Trait { items, .. } = &to.what else { return };
    let there = w.rs(of.file);
    let gid = |x: It| w.item(x).def.map(|def| Gid { file: x.file, def });
    let firm = !im.open && !to.open;
    let kind = |x: &Item| match x.what {
        What::Fn(_) => 0,
        What::Alias { .. } => 1,
        _ => 2,
    };
    let dim = w.there(f, im.line) != Some(true);
    for x in &im.items {
        let it = &r.items[*x as usize];
        let mine = It { file: f, ix: *x };
        let same = |t: &&Ix| there.items[**t as usize].name == it.name && kind(&there.items[**t as usize]) == kind(it);
        // Written twice, each for other builds.
        let here = |t: &&Ix| same(t) && w.there(of.file, there.items[**t as usize].line) == Some(true);
        let firm = firm && items.iter().filter(same).count() < 2;
        let same = items.iter().find(here).or_else(|| items.iter().find(same));
        match same {
            Some(t) => {
                let t = It { file: of.file, ix: *t };
                let (Some(a), Some(b)) = (gid(mine), gid(t)) else { continue };
                if w.is_own(of.file) {
                    found.links.overrides.push((a, b));
                } else {
                    found.links.outward.insert(a);
                }
                if let (What::Fn(a), What::Fn(o)) = (&it.what, &w.item(t).what) {
                    if a.ref_ != NO {
                        inf.out.edges.push((a.ref_, b));
                    }
                    let count = |x: &Fun| x.params.len() + !matches!(x.take, Take::Typed | Take::Not) as usize;
                    let (n, m) = (count(a), count(o));
                    if firm && !a.rest && !o.rest && !it.open && !w.item(t).open && a.ref_ != NO {
                        if n != m {
                            inf.out.misfits.push((a.ref_, b, format!("takes {n}, the trait says {m}")));
                        } else if (a.take == Take::Not) != (o.take == Take::Not) {
                            let has = |t: Take| if t == Take::Not { "no `self`" } else { "`self`" };
                            inf.out.misfits.push((a.ref_, b, format!("has {}, the trait says {}", has(a.take), has(o.take))));
                        }
                    }
                }
            }
            None if firm && !dim && w.there(f, it.line) == Some(true) && !inf.is_made(it.name) => {
                if let Some(a) = gid(mine) {
                    found.links.strays.push((a, it.line));
                }
            }
            None => {}
        }
    }
    if !firm {
        return;
    }
    let by = inf.gid_of(f, im.ty);
    for t in items {
        let x = &there.items[*t as usize];
        let needed = match &x.what {
            What::Fn(f) => !f.has_body,
            What::Alias { ty, .. } => ty.is_none(),
            What::Const { ex, .. } => ex.is_none() && w.is_own(of.file),
            _ => false,
        };
        let has = im.items.iter().map(|i| &r.items[*i as usize]).any(|i| i.name == x.name && w.there(f, i.line) != Some(false));
        if needed
            && !has
            && !w.may_give(f, &im.makers, x.name)
            && w.there(of.file, x.line) == Some(true)
            && let Some(member) = gid(It { file: of.file, ix: *t })
        {
            inf.out.lacks.push((im.line, member, by, false));
        }
    }
    let _ = i;
}

/// What is known of each reference on a line. For debugging.
pub fn explain(files: &[File], own: usize, f: u32, line: u32) -> String {
    use std::fmt::Write;
    let Some(crates) = files.iter().find_map(|f| f.facts.rust.as_ref()?.crates.clone()) else { return "no crates".into() };
    let w = World::new(files, own, &crates);
    let tab = table(&w);
    std::thread::scope(|s| {
        let work = || {
            let mut inf = Infer::new(&w, &tab);
            inf.notes = Some(vec![]);
            let mut found = Found::default();
            outside_functions(&mut inf, &mut found, f);
            for p in 0..w.rs(f).items.len().div_ceil(PART) {
                functions(&mut inf, &mut found, f, p * PART);
            }
            let mut out = String::new();
            let refs = &files[f as usize].facts.refs;
            let o = &inf.out;
            let base = w.of_file[f as usize].first().map_or(0, |i| w.insts[*i as usize].base);
            for (i, u) in w.rs(f).uses.iter().enumerate().filter(|(i, u)| inf.n.may_be_trait(base + u.scope, *i as u32)) {
                let last = w.rs(f).paths[u.path as usize].segs.last().and_then(|s| refs.get(s.rf as usize));
                let _ = writeln!(out, "use {i}, line {}: may be a trait nobody knows", last.map_or(0, |r| r.line));
            }
            for (i, r) in refs.iter().enumerate().filter(|(_, r)| r.line == line) {
                let i = i as u32;
                let _ = write!(out, "{:?} @{}", r.kind, r.pos);
                for (_, g) in o.edges.iter().filter(|e| e.0 == i) {
                    let d = &files[g.file as usize].facts.defs[g.def as usize];
                    let _ = write!(out, " -> {}:{} {}", files[g.file as usize].path, d.line, d.name);
                }
                let all = [("possible", &o.possible), ("absent", &o.absent), ("inherited", &o.inherited), ("undeclared", &o.undeclared)];
                all.iter().filter(|a| a.1.contains(&i)).for_each(|a| out += &format!(" {}", a.0));
                o.misfits.iter().filter(|m| m.0 == i).for_each(|m| out += &format!(" misfit: {}", m.2));
                for n in inf.notes.iter().flatten().filter(|n| n.0 == i) {
                    let _ = write!(out, "\n    {}", n.1);
                }
                out.push('\n');
            }
            for l in o.lacks.iter().filter(|l| l.0 == line) {
                let _ = writeln!(out, "lacks {}", files[l.1.file as usize].facts.defs[l.1.def as usize].name);
            }
            out
        };
        std::thread::Builder::new().stack_size(STACK).spawn_scoped(s, work).expect("spawn").join().expect("thread")
    })
}

/// Of each file, the methods and fields asked for whose owner is known, and all. For debugging.
pub fn known(files: &[File], own: usize) -> Vec<(String, usize, usize)> {
    let Some(crates) = files.iter().find_map(|f| f.facts.rust.as_ref()?.crates.clone()) else { return vec![] };
    let w = World::new(files, own, &crates);
    let tab = table(&w);
    let one = |out: &mut Vec<(String, usize, usize)>, f: usize| {
        if files[f].facts.rust.is_none() {
            return;
        }
        let mut inf = Infer::new(&w, &tab);
        inf.notes = Some(vec![]);
        for p in 0..w.rs(f as u32).items.len().div_ceil(PART) {
            functions(&mut inf, &mut Found::default(), f as u32, p * PART);
        }
        let asked: FxHashSet<Ix> = inf.notes.iter().flatten().map(|n| n.0).filter(|n| *n < NO - 1).collect();
        if std::env::var_os("CODESCOPE_BLANK").is_some() {
            for n in inf.notes.iter().flatten().filter(|n| n.0 == NO - 1) {
                let (rf, what) = n.1.split_once(' ').unwrap_or_default();
                let pos = files[f].facts.refs.get(rf.parse::<usize>().unwrap_or(usize::MAX)).map_or(0, |r| r.pos);
                eprintln!("{} {pos} {what}", files[f].path);
            }
        }
        let blind: FxHashSet<Ix> = inf.out.possible.iter().copied().filter(|r| asked.contains(r)).collect();
        out.push((files[f].path.clone(), asked.len() - blind.len(), asked.len()));
    };
    let mut all: Vec<_> = on_all(own, Vec::new, one, |v| v).into_iter().flatten().collect();
    all.sort_unstable();
    all
}
