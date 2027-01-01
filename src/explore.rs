//! Finding one's way in a project: how something works, how one thing leads to another,
//! what is around it, and what the project is made of.

use crate::answer::{Texts, blind_spots, describe, not_found, plural, some, uses};
use crate::facts::*;
use crate::graph::Graph;
use crate::link::{Dest, Gid};
use crate::project::Project;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::fmt::Write;

/// How one definition leads to the next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum How {
    /// A line that calls or names it.
    Line(u32, u32),
    /// The same on a value whose type is not known.
    Maybe(u32, u32),
    /// What is called is a method of a base type or an interface, and this is one of those it stands for.
    Stands,
    /// It is written inside.
    Inside,
}

/// Is this a definition whose code runs? Types only describe.
fn runs(g: &Graph, d: Gid) -> bool {
    !matches!(g.def(d).kind, Kind::Interface | Kind::Type | Kind::Namespace)
}

fn is_maker(name: &str) -> bool {
    matches!(name, "constructor" | "__construct" | "__init__" | "__new__" | "new")
}

/// `super().save()` runs the one above and no other.
fn is_super(g: &Graph, (f, r): (u32, u32)) -> bool {
    let facts = g.facts(f);
    matches!(facts.refs[r as usize].target, Target::Ex(e)
        if matches!(facts.exs[e as usize], Ex::Member(o, _) if matches!(facts.exs[o as usize], Ex::Super(_))))
}

/// Who leads to `d` in one step. `stood`: it is asked for what stands for another below it.
fn leads_to(g: &Graph, d: Gid, maybe: bool, stood: bool) -> Vec<(Gid, How)> {
    let mut out = vec![];
    let inside = |(f, r): (u32, u32)| g.rf((f, r)).from.map(|def| Gid { file: f, def });
    let def = g.def(d);
    let is_class = |d: Gid| matches!(g.def(d).kind, Kind::Class | Kind::Enum | Kind::Interface);
    for u in g.uses(g.meant(d)) {
        let r = g.rf(u);
        if matches!(r.kind, RefKind::Type | RefKind::Import | RefKind::Export | RefKind::Key | RefKind::Extends) || stood && is_super(g, u)
        {
            continue;
        }
        // `isinstance(x, Cart)` runs nothing of it, and neither does what a class says of its members.
        let Some(x) = inside(u).filter(|x| *x != d && (r.kind.is_call() || !is_class(d) && !is_class(*x))) else { continue };
        out.push((x, How::Line(u.0, r.line)));
    }
    if !is_maker(&def.name) {
        out.extend(g.bases(d).iter().map(|b| (*b, How::Stands)));
    }
    // `new Cart()` runs its constructor, and a function runs or hands on what is written in it.
    if let Some(p) = def.parent {
        let up = Gid { file: d.file, def: p };
        let kind = g.def(up).kind;
        if matches!(kind, Kind::Function | Kind::Method | Kind::Component | Kind::Variable | Kind::Property)
            || kind == Kind::Class && is_maker(&def.name)
        {
            out.push((up, How::Inside));
        }
    }
    // A name that half the project has says nothing.
    let many = g.possible(d);
    if maybe && many.len() <= 40 {
        out.extend(many.iter().filter_map(|u| Some((inside(*u)?, How::Maybe(u.0, g.rf(*u).line)))));
    }
    out
}

/// The shortest way from one of `from` to one of `to`: each step with how it was reached.
/// What is certain is preferred over what is possible, even when it is longer.
pub fn way(g: &Graph, from: &[Gid], to: &[Gid], far: u32, maybe: bool) -> Option<Vec<(Gid, Option<How>)>> {
    let start: FxHashSet<Gid> = from.iter().flat_map(|d| [*d, g.meant(*d)]).collect();
    // `Cart` means anything that is written in it.
    let within = |d: Gid| {
        start.contains(&d) || {
            let mut up = g.def(d).owner;
            std::iter::from_fn(|| {
                let o = up?;
                up = g.facts(d.file).defs[o as usize].owner;
                Some(Gid { file: d.file, def: o })
            })
            .any(|o| start.contains(&o))
        }
    };
    let mut best: FxHashMap<Gid, (u32, Option<(Gid, How)>)> = FxHashMap::default();
    let mut heap = BinaryHeap::new();
    for d in to {
        let members = (0..g.facts(d.file).defs.len() as u32).filter(|i| g.facts(d.file).defs[*i as usize].owner == Some(d.def));
        for d in std::iter::once(*d).chain(members.map(|def| Gid { file: d.file, def })) {
            best.insert(d, (0, None));
            heap.push(Reverse((0u32, d)));
        }
    }
    while let Some(Reverse((cost, d))) = heap.pop() {
        if best[&d].0 < cost {
            continue;
        }
        if cost > 0 && within(d) {
            let mut out = vec![(d, None)];
            let mut at = d;
            while let Some((next, how)) = best[&at].1 {
                out.push((next, Some(how)));
                at = next;
            }
            return Some(out);
        }
        let stood = matches!(best[&d].1, Some((_, How::Stands)));
        for (x, how) in leads_to(g, d, maybe, stood) {
            // One of two it may be is nearly certain. One of fifty is not.
            let step = match how {
                How::Maybe(..) => 6,
                How::Stands => 1 + g.derived(x).len().max(1).ilog2(),
                _ => 1,
            };
            // Through a test is no way that the program takes.
            let test = g.is_test(x.file) && !g.is_test(d.file) && !start.iter().any(|s| g.is_test(s.file));
            let c = cost + step;
            if c <= far && !test && runs(g, x) && best.get(&x).is_none_or(|b| c < b.0) {
                best.insert(x, (c, Some((d, how))));
                heap.push(Reverse((c, x)));
            }
        }
    }
    None
}

fn write_way(out: &mut String, g: &Graph, t: &Texts, way: &[(Gid, Option<How>)]) {
    for (d, how) in way {
        match how {
            Some(How::Line(f, l)) => {
                let _ = writeln!(out, "    {}:{l}: {}", g.path(*f), t.line(*f, *l, 110));
            }
            Some(How::Maybe(f, l)) => {
                let _ = writeln!(out, "    {}:{l}: {}   (possible: the type of the value is not known)", g.path(*f), t.line(*f, *l, 110));
            }
            Some(How::Stands) => {
                let n = g.bases(*d).iter().map(|b| g.derived(*b).len()).max().unwrap_or(1);
                out.push_str(&if n > 1 {
                    format!("    which stands for {n}, this one among them:\n")
                } else {
                    "    which is this one:\n".into()
                });
            }
            Some(How::Inside) => out.push_str("    in which there is:\n"),
            None => {}
        }
        let _ = writeln!(out, "  {}", describe(g, *d));
    }
}

/// How does one thing lead to another?
pub fn path(p: &Project, what: &str) -> String {
    let words: Vec<&str> = what.split([' ', ',']).filter(|w| !w.is_empty() && !matches!(*w, "->" | "to")).collect();
    let [a, b] = words[..] else { return "Two names are needed: from where, and to where.\n".into() };
    let g = Graph::new(p);
    let (mut from, mut to) = (g.find(a), g.find(b));
    // The program is meant, when both it and its tests have the name.
    for d in [&mut from, &mut to] {
        if d.iter().any(|d| !g.is_test(d.file)) {
            d.retain(|d| !g.is_test(d.file));
        }
    }
    for (w, d) in [(a, &from), (b, &to)] {
        if d.is_empty() {
            return not_found(&g, w);
        }
    }
    let t = Texts::new(p);
    let mut out = String::new();
    // The other way round only when it is near: with enough steps everything leads to everything.
    let found = way(&g, &from, &to, 25, false)
        .or_else(|| way(&g, &from, &to, 25, true))
        .map(|w| (w, a, b))
        .or_else(|| way(&g, &to, &from, 8, false).map(|w| (w, b, a)));
    let Some((w, x, y)) = found else {
        let _ = writeln!(out, "No way from `{a}` to `{b}`, or back, through calls that could be followed.");
        // What both are used by is often what was meant.
        let up = |ds: &[Gid]| -> FxHashMap<Gid, u32> {
            let r = g.reach(ds);
            r.into_iter().filter_map(|(n, (d, _))| if let crate::graph::Node::Def(x) = n { Some((x, d)) } else { None }).collect()
        };
        let (ua, ub) = (up(&from), up(&to));
        let mut both: Vec<(u32, Gid)> = ua
            .iter()
            .filter(|(d, _)| !g.is_test(d.file) && !is_maker(&g.def(**d).name))
            .filter_map(|(d, n)| Some((n + ub.get(d)?, *d)))
            .collect();
        both.sort_unstable();
        if let Some((n, d)) = both.first().filter(|b| b.0 <= 8) {
            let _ = writeln!(out, "Nearest thing that uses both, {} away in all: {}", plural(*n as usize, "step"), describe(&g, *d));
        }
        return out + &blind_spots(p, &[]);
    };
    if x != a {
        let _ = writeln!(out, "Nothing leads from `{a}` to `{b}`. The other way round:");
    }
    let guess = w.iter().filter(|s| matches!(s.1, Some(How::Maybe(..)))).count();
    let how = if guess > 0 { format!(", {guess} of them only possible") } else { String::new() };
    let _ = writeln!(out, "`{x}` leads to `{y}` in {}{how}:", plural(w.len() - 1, "step"));
    write_way(&mut out, &g, &t, &w);
    out
}

/// What `d` leads to in one step, each once, in the order of its code.
fn leads_from(g: &Graph, d: Gid) -> Vec<(Gid, u32)> {
    let (def, facts) = (g.def(d), g.facts(d.file));
    let mut out: Vec<(Gid, u32)> = vec![];
    for (_, r, x) in g.targets_of(d.file) {
        let rf = &facts.refs[*r as usize];
        let own = rf.pos >= def.start && rf.pos < def.end;
        let inside = x.file == d.file && g.def(*x).start >= def.start && g.def(*x).end <= def.end;
        if own && !inside && rf.kind.is_call() && !out.iter().any(|o| o.0 == *x) {
            out.push((*x, rf.line));
        }
    }
    out
}

/// Callers of callers, or what is called and what that calls, as a tree.
pub fn tree(p: &Project, what: &str, down: bool, all: bool) -> String {
    let g = Graph::new(p);
    let found = g.find(what);
    if found.is_empty() {
        return not_found(&g, what);
    }
    let (deep, most) = if all { (8, 400) } else { (4, 40) };
    let mut out = String::new();
    for d in found.iter().take(3) {
        let _ = writeln!(out, "{}", describe(&g, *d));
        let mut seen: FxHashSet<Gid> = FxHashSet::from_iter([*d]);
        let mut left = most;
        let mut cut = 0;
        branch(&mut out, &g, *d, down, 1, deep, &mut left, &mut cut, &mut seen);
        if seen.len() == 1 {
            let _ = writeln!(
                out,
                "  {}",
                if down { "calls nothing of this project that could be followed" } else { "nothing that could be followed calls it" }
            );
        }
        if cut > 0 {
            let _ = writeln!(out, "  … {cut} more (`all` lists them)");
        }
        let maybe = g.possible(*d).len();
        if !down && maybe > 0 {
            let _ = writeln!(out, "  Possible: {} of the name on values whose type is not known. `uses` lists them.", plural(maybe, "use"));
        }
    }
    if found.len() > 3 {
        let _ = writeln!(out, "{} more of that name. Ask with file:name.", found.len() - 3);
    }
    out + &blind_spots(p, &[])
}

#[allow(clippy::too_many_arguments)]
fn branch(
    out: &mut String,
    g: &Graph,
    d: Gid,
    down: bool,
    at: usize,
    deep: usize,
    left: &mut usize,
    cut: &mut usize,
    seen: &mut FxHashSet<Gid>,
) {
    let mut next: Vec<(Gid, String, u32)> = vec![];
    let mut tests: FxHashSet<u32> = FxHashSet::default();
    if down {
        next.extend(leads_from(g, d).into_iter().map(|(x, l)| (x, "line ".into(), l)));
        next.extend(g.derived(d).iter().map(|x| (*x, "may be this one".into(), 0)));
    } else {
        for (x, how) in leads_to(g, d, false, false) {
            if g.is_test(x.file) && !g.is_test(d.file) {
                tests.insert(x.file);
            } else if !next.iter().any(|n| n.0 == x) {
                match how {
                    How::Line(_, l) | How::Maybe(_, l) => next.push((x, "line ".into(), l)),
                    How::Stands => next.push((x, "as".into(), 0)),
                    How::Inside => next.push((x, "it is in".into(), 0)),
                }
            }
        }
    }
    let pad = "  ".repeat(at);
    for (x, how, line) in next {
        if *left == 0 {
            *cut += 1;
            continue;
        }
        *left -= 1;
        let line = if line > 0 { line.to_string() } else { String::new() };
        let new = seen.insert(x);
        let again = if new || g.def(x).body.is_none() { "" } else { ", see above" };
        let _ = writeln!(out, "{pad}{} {}  ({how}{line}{again})", g.at(x), g.title(x));
        if new && at < deep {
            branch(out, g, x, down, at + 1, deep, left, cut, seen);
        }
    }
    if !tests.is_empty() {
        let _ = writeln!(out, "{pad}+ {}", plural(tests.len(), "test file"));
    }
}

/// The types above and below a type, or the same method on them.
pub fn family(p: &Project, what: &str, all: bool) -> String {
    let g = Graph::new(p);
    let found = g.find(what);
    if found.is_empty() {
        return not_found(&g, what);
    }
    let (mut up, mut down): (BTreeMap<Gid, Vec<Gid>>, BTreeMap<Gid, Vec<Gid>>) = Default::default();
    let mut add = |low: Gid, high: Gid| {
        if low != high && !up.get(&low).is_some_and(|v| v.contains(&high)) {
            up.entry(low).or_default().push(high);
            down.entry(high).or_default().push(low);
        }
    };
    let owner = |d: Gid| g.def(d).owner.map(|def| Gid { file: d.file, def });
    // Go and structural types: whoever has the methods. Elsewhere it is written down.
    for (m, b) in &p.links.overrides {
        if let (Some(m), Some(b)) = (owner(*m), owner(*b)) {
            add(m, b);
        }
    }
    for f in 0..p.own().len() as u32 {
        for (_, r, to) in g.targets_of(f) {
            let r = g.rf((f, *r));
            if r.kind == RefKind::Extends {
                let around = g.facts(f).defs.iter().enumerate();
                let class = |d: &Def| matches!(d.kind, Kind::Class | Kind::Interface | Kind::Component | Kind::Type | Kind::Enum);
                let low = around.filter(|(_, d)| class(d) && d.start <= r.pos && r.pos < d.end).max_by_key(|(_, d)| d.start);
                if let Some((i, _)) = low {
                    add(Gid { file: f, def: i as u32 }, *to);
                }
            }
        }
    }
    let mut out = String::new();
    // A field that shares the name says nothing next to a type.
    let has = |d: &Gid| up.contains_key(d) || down.contains_key(d) || !g.bases(*d).is_empty() || !g.derived(*d).is_empty();
    let some = found.iter().any(has);
    for d in found.iter().filter(|d| !some || has(d)).take(4) {
        let _ = writeln!(out, "{}", describe(&g, *d));
        let is_member = g.def(*d).owner.is_some() && !up.contains_key(d) && !down.contains_key(d);
        for (label, of) in [("above", &up), ("below", &down)] {
            let mut left = if all { 1000 } else { 60 };
            let mut lines = String::new();
            let next = |x: Gid| -> Vec<Gid> {
                if is_member {
                    if label == "above" { g.bases(x).to_vec() } else { g.derived(x).to_vec() }
                } else {
                    of.get(&x).cloned().unwrap_or_default()
                }
            };
            let mut seen = FxHashSet::from_iter([*d]);
            let mut todo: Vec<(Gid, usize)> = next(*d).into_iter().rev().map(|x| (x, 1)).collect();
            let mut more = 0;
            while let Some((x, at)) = todo.pop() {
                if !seen.insert(x) {
                    continue;
                }
                if left == 0 {
                    more += 1;
                } else {
                    left -= 1;
                    let _ = writeln!(lines, "  {}{}", "  ".repeat(at), describe(&g, x));
                }
                todo.extend(next(x).into_iter().rev().map(|y| (y, at + 1)));
            }
            if more > 0 {
                let _ = writeln!(lines, "    … {more} more");
            }
            if lines.is_empty() {
                let _ = writeln!(out, "  Nothing {label} it in this project.");
            } else {
                let _ = write!(out, "  {}:\n{lines}", if label == "above" { "It is a" } else { "Those that are one" });
            }
        }
    }
    out
}

/// How does this work? The likeliest places with their code, and how they lead to each other.
pub fn explore(p: &Project, question: &str, all: bool) -> String {
    let g = Graph::new(p);
    let t = Texts::new(p);
    // Names written in the question are meant.
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '.' | ':' | '/');
    let telling = |w: &&str| w.contains(['.', '_', ':', '/']) || w.chars().skip(1).any(char::is_uppercase);
    let mut picked: Vec<Gid> = vec![];
    for w in question.split(|c| !part(c)).map(|w| w.trim_matches(['.', ':', '/'])).filter(telling) {
        let d = g.find(w);
        if d.len() <= 3 {
            picked.extend(d);
        }
    }
    let (found, asked) = crate::find::find(&g, question, 14, &crate::find::WEIGHTS);
    let enough = if all { 12 } else { 6 };
    // What has most of the words. Half of them is a guess, unless nothing is better.
    let most = found.iter().map(|f| f.1).max().unwrap_or(0);
    let only_says = |d: &Gid| g.path(d.file).ends_with(".d.ts");
    // One of a family says what the others do.
    let kin = |a: Gid, b: Gid| {
        g.def(a).name == g.def(b).name
            && (g.bases(a).contains(&b) || g.bases(b).contains(&a) || g.bases(a).iter().any(|x| g.bases(b).contains(x)))
    };
    for (d, n) in &found {
        if picked.len() < enough
            && !picked.contains(d)
            && !picked.iter().any(|x| kin(*x, *d))
            && !(only_says(d) && !found.iter().all(|f| only_says(&f.0)))
            && (2 * n >= asked.min(most + 1) || picked.len() < 3)
        {
            picked.push(*d);
        }
    }
    // What an interface asks for is done elsewhere.
    for d in picked.iter_mut() {
        let real: Vec<Gid> = g.derived(*d).iter().copied().filter(|x| !g.is_test(x.file)).collect();
        if g.def(*d).body.is_none() && !real.is_empty() && real.len() < 4 {
            *d = real[0];
        }
    }
    let mut once = FxHashSet::default();
    picked.retain(|d| once.insert(*d));
    if picked.is_empty() {
        return not_found(&g, question);
    }
    // A class is there already when one of its methods is.
    let inside = |a: &Gid, b: &Gid| a.file == b.file && a != b && g.def(*a).start >= g.def(*b).start && g.def(*a).end <= g.def(*b).end;
    let all_picked = picked.clone();
    picked.retain(|d| !(all_picked.iter().any(|x| inside(x, d)) && lines(&g, *d) > 60));

    let mut ways: Vec<Vec<(Gid, Option<How>)>> = vec![];
    for a in &picked {
        for b in &picked {
            if a != b
                && !inside(a, b)
                && !inside(b, a)
                && let Some(w) = way(&g, &[*a], &[*b], 5, false)
            {
                ways.push(w);
            }
        }
    }
    // A way that is part of a longer one says nothing new.
    ways.sort_by_key(|w| Reverse(w.len()));
    let mut kept: Vec<Vec<(Gid, Option<How>)>> = vec![];
    for w in ways {
        let has = |k: &Vec<(Gid, Option<How>)>| {
            let mut i = 0;
            k.iter().for_each(|s| i += usize::from(i < w.len() && s.0 == w[i].0));
            i == w.len()
        };
        if kept.len() < 6 && !kept.iter().any(has) {
            kept.push(w);
        }
    }
    let mut out = String::new();
    if !kept.is_empty() {
        out += "HOW THEY LEAD TO EACH OTHER\n";
        for w in &kept {
            let _ = writeln!(
                out,
                "  {}",
                w.iter()
                    .map(|(d, how)| {
                        let sign = match how {
                            None => "",
                            Some(How::Stands) => " => ",
                            Some(_) => " -> ",
                        };
                        format!("{sign}{}", g.title(*d))
                    })
                    .collect::<String>()
            );
        }
        out.push('\n');
    }
    let mut room: usize = if all { 1200 } else { 260 };
    for d in &picked {
        let (def, u) = (g.def(*d), uses(&g, *d));
        let _ = writeln!(out, "{}: {} in {}", describe(&g, *d), plural(u.all.len(), "use"), plural(u.files, "file"));
        let text = t.file(d.file);
        let (a, b) = (def.line as usize, def.end_line as usize);
        let show = (b + 1 - a).min(room).min(if all { 200 } else { 60 });
        for (i, l) in text.iter().enumerate().skip(a - 1).take(show) {
            let _ = writeln!(out, "{}\t{}", i + 1, l.chars().take(200).collect::<String>());
        }
        if show < b + 1 - a {
            let _ = writeln!(out, "… {} more lines: `show {}:{}`", b + 1 - a - show, g.path(d.file), def.line);
        }
        room = room.saturating_sub(show);
        let to: Vec<String> =
            leads_from(&g, *d).iter().filter(|x| !picked.contains(&x.0)).map(|x| format!("{} ({})", g.title(x.0), g.at(x.0))).collect();
        if !to.is_empty() {
            let _ = writeln!(out, "Calls: {}", some(&to.iter().map(String::as_str).collect::<Vec<_>>(), 6));
        }
        let by: Vec<String> = {
            let mut v: Vec<String> = leads_to(&g, *d, false, false)
                .into_iter()
                .filter(|x| !g.is_test(x.0.file))
                .map(|x| format!("{} ({})", g.title(x.0), g.at(x.0)))
                .collect();
            v.dedup();
            v
        };
        if !by.is_empty() {
            let _ = writeln!(out, "Called by: {}", some(&by.iter().map(String::as_str).collect::<Vec<_>>(), 6));
        }
        out.push('\n');
    }
    let rest: Vec<&Gid> = found.iter().map(|f| &f.0).filter(|d| !picked.contains(d)).take(8).collect();
    if !rest.is_empty() {
        out += "MAYBE ALSO\n";
        for d in rest {
            let _ = writeln!(out, "  {}", describe(&g, *d));
        }
    }
    out + &blind_spots(p, &[])
}

fn lines(g: &Graph, d: Gid) -> u32 {
    g.def(d).end_line + 1 - g.def(d).line
}

/// Files that load each other in a ring, smallest rings first.
pub fn rings(p: &Project) -> Vec<Vec<u32>> {
    let n = p.own().len();
    let next: Vec<Vec<u32>> = (0..n)
        .map(|f| {
            // What is only a type is gone when the program runs.
            let mut to: Vec<u32> = p.files[f].dests.values().filter_map(|d| if let Dest::File(t) = d { Some(*t) } else { None }).collect();
            to.retain(|t| (*t as usize) < n && *t as usize != f);
            to.sort_unstable();
            to.dedup();
            to
        })
        .collect();
    // Tarjan, without recursion.
    let (mut index, mut low, mut on) = (vec![u32::MAX; n], vec![0u32; n], vec![false; n]);
    let (mut stack, mut count, mut out): (Vec<u32>, u32, Vec<Vec<u32>>) = (vec![], 0, vec![]);
    for root in 0..n as u32 {
        if index[root as usize] != u32::MAX {
            continue;
        }
        let mut work = vec![(root, 0usize)];
        while let Some((v, i)) = work.pop() {
            let vi = v as usize;
            if i == 0 {
                (index[vi], low[vi]) = (count, count);
                count += 1;
                stack.push(v);
                on[vi] = true;
            }
            if let Some(&w) = next[vi].get(i) {
                work.push((v, i + 1));
                if index[w as usize] == u32::MAX {
                    work.push((w, 0));
                } else if on[w as usize] {
                    low[vi] = low[vi].min(index[w as usize]);
                }
                continue;
            }
            if low[vi] == index[vi] {
                let at = stack.iter().rposition(|x| *x == v).expect("it is on the stack");
                let ring = stack.split_off(at);
                ring.iter().for_each(|x| on[*x as usize] = false);
                if ring.len() > 1 {
                    out.push(shortest(&next, &ring));
                }
            }
            if let Some((u, _)) = work.last() {
                low[*u as usize] = low[*u as usize].min(low[vi]);
            }
        }
    }
    out.sort_by_key(|r| (r.len(), r[0]));
    out
}

/// The shortest ring through a knot of files, in the order they load each other.
fn shortest(next: &[Vec<u32>], knot: &[u32]) -> Vec<u32> {
    let within: FxHashSet<u32> = knot.iter().copied().collect();
    let mut best: Vec<u32> = vec![];
    for &from in knot.iter().take(60) {
        let mut before: FxHashMap<u32, u32> = FxHashMap::default();
        let mut q = std::collections::VecDeque::from([from]);
        'search: while let Some(v) = q.pop_front() {
            for &w in next[v as usize].iter().filter(|w| within.contains(w)) {
                if w == from {
                    let mut ring = vec![v];
                    while *ring.last().expect("has one") != from {
                        ring.push(before[ring.last().expect("has one")]);
                    }
                    ring.reverse();
                    if best.is_empty() || ring.len() < best.len() {
                        best = ring;
                    }
                    break 'search;
                }
                if w != from && !before.contains_key(&w) {
                    before.insert(w, v);
                    q.push_back(w);
                }
            }
        }
    }
    best
}

/// What git remembers of a file, or of one definition: how often it changed and was repaired,
/// and what else changed then.
pub fn history(p: &Project, what: &str, all: bool) -> String {
    let g = Graph::new(p);
    let files = if what.contains(['/', '.']) { g.find_files(what) } else { vec![] };
    let found = if files.is_empty() { g.find(what) } else { vec![] };
    let mut out = String::new();
    let day = |when: i64| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
        match (now - when).max(0) / 86_400 {
            0 => "today".to_string(),
            d if d < 60 => format!("{} ago", plural(d as usize, "day")),
            d if d < 700 => format!("{} ago", plural(d as usize / 30, "month")),
            d => format!("{} ago", plural(d as usize / 365, "year")),
        }
    };
    let path = match (files.first(), found.first()) {
        (Some(f), _) => g.path(*f).to_string(),
        (_, Some(d)) => g.path(d.file).to_string(),
        // A file that is no source has a history as well.
        _ if p.root.join(what).is_file() => what.to_string(),
        _ => return not_found(&g, what),
    };
    if let Some(d) = found.first() {
        let def = g.def(*d);
        let _ = writeln!(out, "{}", describe(&g, *d));
        let own = crate::history::of_lines(&p.root, &path, def.line, def.end_line, if all { 60 } else { 12 });
        let fixes = own.iter().filter(|c| crate::history::is_fix(&c.subject)).count();
        if own.is_empty() {
            out += "  No commit has it yet.\n";
        } else {
            let _ = writeln!(out, "  Last {} to it, {fixes} of them repairs:", plural(own.len(), "change"));
        }
        for c in &own {
            let _ = writeln!(out, "    {} {}: {}", c.id, day(c.when), c.subject);
        }
    }
    let commits = crate::history::commits(&p.root, &[&path], 300);
    let _ = writeln!(out, "{path}");
    if commits.is_empty() {
        return out + "  No commit has touched it lately, or there is no git here.\n";
    }
    let fixes: Vec<&crate::history::Commit> = commits.iter().filter(|c| crate::history::is_fix(&c.subject)).collect();
    let mut who: Vec<&str> = commits.iter().map(|c| c.who.as_str()).collect();
    who.sort_unstable();
    who.dedup();
    let _ = writeln!(
        out,
        "  {}{} by {}, {} of them repairs. The last was {}.",
        plural(commits.len(), "commit"),
        if commits.len() == 300 { " or more" } else { "" },
        plural(who.len(), "person").replace("persons", "people"),
        fixes.len(),
        day(commits[0].when)
    );
    if found.is_empty() {
        for c in fixes.iter().take(if all { 40 } else { 5 }) {
            let _ = writeln!(out, "    {} {}: {}", c.id, day(c.when), c.subject);
        }
    }
    let (with, of) = crate::history::together(&commits, &[&path]);
    let mut with: Vec<_> = with.iter().filter(|b| p.root.join(&b.path).exists()).collect();
    // Those that do so half as often as the first are noise more often than not.
    let least = with.first().map_or(0.0, |b| b.share / 2.0);
    let more = with.len();
    with.retain(|b| if all { b.times > 1 } else { b.share >= least });
    with.truncate(if all { 60 } else { 10 });
    let more = more - with.len();
    if with.is_empty() {
        out += "  No other file changes with it.\n";
        return out;
    }
    let _ = writeln!(out, "  Of {} with few files, these changed with it:", plural(of, "commit"));
    for b in with {
        // Is it known why, or do only the commits say so?
        let ids = (g.find_files(&path).first().copied(), g.find_files(&b.path).first().copied());
        // Files of one Go package need not load each other.
        let folder = |f: &str| f.rsplit_once('/').map_or(String::new(), |x| x.0.to_string());
        let package = path.ends_with(".go") && b.path.ends_with(".go") && folder(&path) == folder(&b.path);
        let tied = package || matches!(ids, (Some(a), Some(b)) if loads(p, a, b) || loads(p, b, a));
        let _ = writeln!(
            out,
            "    {}: {}{}",
            plural(b.times, "time"),
            b.path,
            if tied || ids.1.is_none() { "" } else { "   (neither loads the other)" }
        );
    }
    if more > 0 && !all {
        let _ = writeln!(out, "  {} did so less often (--all).", plural(more, "other file"));
    }
    out
}

fn loads(p: &Project, a: u32, b: u32) -> bool {
    p.files[a as usize].dests.values().any(|d| matches!(d, Dest::File(t) if *t == b))
}
