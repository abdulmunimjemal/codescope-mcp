//! Answers as short plain text, written for an agent's context window. Every
//! list says how long it really is; nothing is cut without saying so.

use crate::change::{Check, What, signatures};
use crate::facts::*;
use crate::graph::{Graph, Node};
use crate::link::Gid;
use crate::project::Project;
use rustc_hash::FxHashMap;
use std::cell::RefCell;
use std::fmt::Write;
use std::path::Path;
use std::rc::Rc;

/// Lines per list before the rest is only counted.
const SHORT: usize = 25;

/// Source text, read when a line has to be shown.
pub struct Texts<'p> {
    p: &'p Project,
    seen: RefCell<FxHashMap<u32, Rc<Vec<String>>>>,
}

impl<'p> Texts<'p> {
    pub fn new(p: &'p Project) -> Self {
        Texts { p, seen: RefCell::default() }
    }

    fn file(&self, f: u32) -> Rc<Vec<String>> {
        self.seen
            .borrow_mut()
            .entry(f)
            .or_insert_with(|| {
                let b = std::fs::read(self.p.root.join(&self.p.files[f as usize].path)).unwrap_or_default();
                Rc::new(String::from_utf8_lossy(&b).lines().map(str::to_string).collect())
            })
            .clone()
    }

    /// One line of code, trimmed, at most `n` characters.
    fn line(&self, f: u32, line: u32, n: usize) -> String {
        let t = self.file(f);
        let s = t.get(line as usize - 1).map_or("", |s| s.trim());
        if s.chars().count() <= n { s.to_string() } else { s.chars().take(n - 1).collect::<String>() + "…" }
    }
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 {
        return format!("1 {one}");
    }
    match one.strip_suffix('y') {
        Some(s) if !s.ends_with(['a', 'e', 'o']) => format!("{n} {s}ies"),
        _ => format!("{n} {one}s"),
    }
}

fn describe(g: &Graph, d: Gid) -> String {
    format!("{} {} ({})", g.at(d), g.title(d), g.def(d).kind.label())
}

struct Uses {
    all: Vec<(u32, u32)>,
    files: usize,
}

/// Proven uses, without imports and re-exports, one per line of code.
fn uses(g: &Graph, d: Gid) -> Uses {
    let mut all: Vec<_> =
        g.uses(d).filter(|u| !matches!(g.rf(*u).kind, RefKind::Import | RefKind::Export)).collect();
    all.sort_by_key(|u| (g.is_test(u.0), u.0, g.rf(*u).pos));
    all.dedup_by_key(|u| (u.0, g.rf(*u).line));
    let mut files: Vec<u32> = all.iter().map(|u| u.0).collect();
    files.sort_unstable();
    files.dedup();
    Uses { files: files.len(), all }
}

/// References grouped by file, with the code of each line.
fn list(out: &mut String, g: &Graph, t: &Texts, refs: &[(u32, u32)], limit: usize) {
    let mut last = u32::MAX;
    for &(f, r) in refs.iter().take(limit) {
        if f != last {
            let _ = writeln!(out, "  {}", g.path(f));
            last = f;
        }
        let rf = g.rf((f, r));
        let inside = match g.user((f, r)) {
            Node::Def(d) if g.def(d).kind != Kind::Test => format!("  in {}", g.title(d)),
            _ => String::new(),
        };
        let _ = writeln!(out, "    {}: {}{inside}", rf.line, t.line(f, rf.line, 110));
    }
    if refs.len() > limit {
        let mut rest: Vec<(u32, usize)> = vec![];
        for (f, _) in &refs[limit..] {
            match rest.last_mut() {
                Some((g, n)) if g == f => *n += 1,
                _ => rest.push((*f, 1)),
            }
        }
        let names: Vec<String> = rest.iter().take(12).map(|(f, n)| format!("{} ({n})", g.path(*f))).collect();
        let _ = writeln!(
            out,
            "  … {} more in {}: {}{}",
            refs.len() - limit,
            plural(rest.len(), "file"),
            names.join(", "),
            if rest.len() > 12 { ", …" } else { "" }
        );
    }
}

/// What could make an answer incomplete, in one line, or nothing.
fn blind_spots(p: &Project) -> String {
    let bad: Vec<&str> = p.files.iter().filter(|f| f.facts.panicked).map(|f| f.path.as_str()).collect();
    let mut s = String::new();
    if !bad.is_empty() {
        let _ = writeln!(s, "Not read, syntax errors: {}", some(&bad, 5));
    }
    if !p.skipped.is_empty() {
        let v: Vec<&str> = p.skipped.iter().map(|s| s.as_str()).collect();
        let _ = writeln!(s, "Not read, too large: {}", some(&v, 5));
    }
    s
}

fn some(v: &[&str], n: usize) -> String {
    let mut s = v.iter().take(n).copied().collect::<Vec<_>>().join(", ");
    if v.len() > n {
        let _ = write!(s, " and {} more", v.len() - n);
    }
    s
}

fn not_found(g: &Graph, what: &str) -> String {
    let near = g.similar(what);
    let mut s = format!("Nothing named `{what}` is defined in the {} read.", plural(g.p.files.len(), "file"));
    if !near.is_empty() {
        let _ = write!(s, " Close: {}.", near.join(", "));
    }
    let mentions = mentions(g.p, what.rsplit(['.', ':', '#']).next().unwrap_or(what), None);
    if !mentions.is_empty() {
        let _ = write!(s, "\nThe word appears in:\n{}", mentions.join("\n"));
    }
    s + "\n"
}

/// Plain-text search for a word, for what no parser can see: templates, config,
/// strings. At most ten lines.
fn mentions(p: &Project, word: &str, skip: Option<(&str, u32)>) -> Vec<String> {
    if word.len() < 3 {
        return vec![];
    }
    let mut out = vec![];
    let walk = ignore::WalkBuilder::new(&p.root).hidden(true).require_git(false).build();
    for e in walk.flatten() {
        if !e.file_type().is_some_and(|t| t.is_file()) || e.metadata().is_ok_and(|m| m.len() > 400_000) {
            continue;
        }
        let path = e.path().strip_prefix(&p.root).unwrap_or(e.path()).to_string_lossy().replace('\\', "/");
        if path.ends_with(".lock") || path.ends_with("lock.json") || path.ends_with("-lock.yaml") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
        for (i, l) in text.lines().enumerate() {
            let hit = l.match_indices(word).any(|(at, _)| {
                let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '$');
                edge(l[..at].chars().next_back()) && edge(l[at + word.len()..].chars().next())
            });
            if hit && skip != Some((&path, i as u32 + 1)) {
                let s: String = l.trim().chars().take(100).collect();
                out.push(format!("  {path}:{}: {s}", i + 1));
                if out.len() == 10 {
                    out.push("  … and possibly more".into());
                    return out;
                }
            }
        }
    }
    out
}

/// Who uses this, and how sure is that?
pub fn uses_of(p: &Project, what: &str, all: bool) -> String {
    let g = Graph::new(p);
    let found = g.find(what);
    if found.is_empty() {
        return not_found(&g, what);
    }
    let t = Texts::new(p);
    let mut out = String::new();
    if found.len() > 4 {
        let _ = writeln!(out, "{} definitions match `{what}`. Ask again with file:name or file:line.", found.len());
        for d in found.iter().take(if all { usize::MAX } else { SHORT }) {
            let u = uses(&g, *d);
            let _ = writeln!(out, "  {}: {} in {}", describe(&g, *d), plural(u.all.len(), "use"), plural(u.files, "file"));
        }
        if !all && found.len() > SHORT {
            let _ = writeln!(out, "  … {} more", found.len() - SHORT);
        }
        return out;
    }
    let limit = if all { usize::MAX } else { SHORT * 2 / found.len().max(1) };
    let mut maybe_shown = false;
    for d in &found {
        let u = uses(&g, *d);
        let def = g.def(*d);
        let _ = writeln!(out, "{}: {} in {}", describe(&g, *d), plural(u.all.len(), "use"), plural(u.files, "file"));
        list(&mut out, &g, &t, &u.all, limit);
        for (label, others) in [("Overrides", g.bases(*d)), ("Implemented by", g.derived(*d))] {
            for o in others.iter().take(8) {
                let n = uses(&g, *o).all.len();
                let _ = writeln!(out, "  {label} {}: {}", describe(&g, *o), plural(n, "use"));
            }
            if others.len() > 8 {
                let _ = writeln!(out, "  … {} more", others.len() - 8);
            }
        }
        let maybe = g.possible(*d);
        if !maybe.is_empty() && !maybe_shown {
            maybe_shown = true;
            let _ = writeln!(
                out,
                "Possible: {} of `.{}` on a value whose type could not be worked out",
                plural(maybe.len(), "use"),
                def.name
            );
            let mut m = maybe.to_vec();
            m.sort_by_key(|u| (g.is_test(u.0), u.0, g.rf(*u).pos));
            list(&mut out, &g, &t, &m, if all { usize::MAX } else { 10 });
        }
        if u.all.is_empty() {
            zero(&mut out, &g, *d, !maybe.is_empty());
        }
    }
    out + &blind_spots(p)
}

/// "No uses" is three different answers. Say which.
fn zero(out: &mut String, g: &Graph, d: Gid, maybe: bool) {
    let def = g.def(d);
    let exported = g.uses(d).filter(|u| matches!(g.rf(*u).kind, RefKind::Import | RefKind::Export)).count();
    if exported > 0 {
        let _ = writeln!(out, "  No use in code, but {} or re-export it.", plural(exported, "import"));
    }
    let via: usize = g.bases(d).iter().map(|b| uses(g, *b).all.len()).sum();
    if via > 0 {
        let _ = writeln!(out, "  Not called by this name, but {} through the type it implements.", plural(via, "use"));
    }
    if exported == 0 && via == 0 && !maybe {
        let text = mentions(g.p, &def.name, Some((g.path(d.file), def.line)));
        if text.is_empty() {
            let _ = writeln!(out, "  Unused: no reference, and the name appears nowhere else in the project.");
        } else {
            let _ = writeln!(out, "  No reference in code. The word also appears here, which may be a use this tool cannot follow:");
            out.push_str(&text.join("\n"));
            out.push('\n');
        }
        if def.exported {
            let _ = writeln!(out, "  It is exported: code outside this project may use it.");
        }
    }
}

/// The source of a definition with what it calls and who calls it; or a file's outline.
pub fn show(p: &Project, what: &str, all: bool) -> String {
    let g = Graph::new(p);
    let t = Texts::new(p);
    let mut out = String::new();
    let mut found = vec![];
    for w in what.split([',', ' ']).filter(|w| !w.is_empty()) {
        let files = if w.contains('/') || crate::project::supported(w) { g.find_files(w) } else { vec![] };
        if !files.is_empty() {
            for f in files.iter().take(3) {
                outline(&mut out, &g, &t, *f, all);
            }
            continue;
        }
        let mut d = g.find(w);
        if d.is_empty() {
            out += &not_found(&g, w);
        }
        if d.len() > 3 {
            let _ = writeln!(out, "{} definitions match `{w}`, showing the first 3. The others:", d.len());
            for d in d.iter().skip(3).take(12) {
                let _ = writeln!(out, "  {}", describe(&g, *d));
            }
            d.truncate(3);
        }
        found.extend(d);
    }
    for d in found {
        source(&mut out, &g, &t, d, all);
    }
    out
}

fn source(out: &mut String, g: &Graph, t: &Texts, d: Gid, all: bool) {
    let def = g.def(d);
    let u = uses(g, d);
    let _ = writeln!(out, "{}: {} in {}", describe(g, d), plural(u.all.len(), "use"), plural(u.files, "file"));
    let text = t.file(d.file);
    let (a, b) = (def.line as usize, def.end_line as usize);
    let members: Vec<DefIx> =
        (0..g.facts(d.file).defs.len() as u32).filter(|i| g.facts(d.file).defs[*i as usize].owner == Some(d.def)).collect();
    if b - a > 160 && !all && !members.is_empty() {
        for l in text.iter().take(b.min(a + 3)).skip(a - 1) {
            let _ = writeln!(out, "{l}");
        }
        let _ = writeln!(out, "  … {} lines. Members:", b - a + 1);
        for m in members {
            let _ = writeln!(out, "  {}", member_line(g, t, Gid { file: d.file, def: m }));
        }
    } else {
        let end = if all { b } else { b.min(a + 219) };
        for (i, l) in text.iter().enumerate().take(end).skip(a - 1) {
            let _ = writeln!(out, "{}\t{l}", i + 1);
        }
        if end < b {
            let _ = writeln!(out, "… {} more lines, to {b}", b - end);
        }
    }
    // What it leads to, once each.
    let mut to: Vec<Gid> = vec![];
    let facts = g.facts(d.file);
    for (i, r) in facts.refs.iter().enumerate() {
        if r.pos >= def.start && r.pos < def.end && !matches!(r.kind, RefKind::Key | RefKind::Import | RefKind::Export) {
            for x in g.targets(d.file, i as u32) {
                let inside = x.file == d.file && g.def(x).start >= def.start && g.def(x).end <= def.end;
                if !inside && x != d && !to.contains(&x) {
                    to.push(x);
                }
            }
        }
    }
    if !to.is_empty() {
        let _ = writeln!(out, "Uses {}:", plural(to.len(), "definition"));
        let n = if all { usize::MAX } else { 15 };
        for x in to.iter().take(n) {
            let _ = writeln!(out, "  {}: {}", g.at(*x), t.line(x.file, g.def(*x).line, 100));
        }
        if to.len() > n {
            let _ = writeln!(out, "  … {} more", to.len() - n);
        }
    }
    if !u.all.is_empty() {
        let _ = writeln!(out, "Used by:");
        list(out, g, t, &u.all, if all { usize::MAX } else { 10 });
    }
}

fn member_line(g: &Graph, t: &Texts, m: Gid) -> String {
    let d = g.def(m);
    format!("{}: {}  [{}]", d.line, t.line(m.file, d.line, 100), plural(uses(g, m).all.len(), "use"))
}

fn outline(out: &mut String, g: &Graph, t: &Texts, f: u32, all: bool) {
    let facts = g.facts(f);
    let defs: Vec<u32> = (0..facts.defs.len() as u32)
        .filter(|i| {
            let d = &facts.defs[*i as usize];
            let top = |p: Option<DefIx>| p.is_none_or(|p| facts.defs[p as usize].kind == Kind::Namespace);
            top(d.parent) || d.owner.is_some_and(|o| top(facts.defs[o as usize].parent)) || d.kind == Kind::Test
        })
        .collect();
    let _ = writeln!(out, "{}: {}", g.path(f), plural(defs.len(), "definition"));
    let n = if all { usize::MAX } else { 80 };
    for i in defs.iter().take(n) {
        let d = &facts.defs[*i as usize];
        let pad = if d.owner.is_some() { "    " } else { "  " };
        let _ = writeln!(out, "{pad}{}", member_line(g, t, Gid { file: f, def: *i }));
    }
    if defs.len() > n {
        let _ = writeln!(out, "  … {} more", defs.len() - n);
    }
}

// ── A change ──────────────────────────────────────────────────────────────

fn needs((min, max): (u32, Option<u32>)) -> String {
    match max {
        Some(m) if m == min => format!("takes {m}"),
        Some(m) => format!("takes {min} to {m}"),
        None => format!("takes at least {min}"),
    }
}

pub fn check(c: &Check, all: bool) -> String {
    let (g, og) = (Graph::new(&c.now), Graph::new(&c.old));
    let (t, limit) = (Texts::new(&c.now), if all { usize::MAX } else { SHORT });
    let mut out = String::new();
    if c.files_changed == 0 && c.unread.is_empty() {
        return format!("Nothing changed since {}.\n", c.base);
    }
    let _ = writeln!(out, "Compared with {}: {} changed.", c.base, plural(c.files_changed, "source file"));
    let at = |u: (u32, u32)| format!("  {}:{}: {}", g.path(u.0), g.rf(u).line, t.line(u.0, g.rf(u).line, 110));
    let more = |out: &mut String, n: usize| {
        if n > limit {
            let _ = writeln!(out, "  … {} more", n - limit);
        }
    };

    if !c.syntax.is_empty() {
        let v: Vec<&str> = c.syntax.iter().map(|f| g.path(*f)).collect();
        let _ = writeln!(out, "\nSYNTAX ERRORS in {}. Fix these first: answers about them are incomplete.", some(&v, 8));
    }
    let sure: Vec<_> = c.broken.iter().filter(|b| !b.unsure).collect();
    let problems = sure.len() + c.bad_calls.len() + c.bad_imports.len() + c.lacks.len();
    if !sure.is_empty() {
        let _ = writeln!(out, "\nBROKEN: {} to something that is gone", plural(sure.len(), "reference"));
        for b in sure.iter().take(limit) {
            let to = c.changed.iter().find(|x| x.what == What::Removed && x.def == b.was).and_then(|x| x.moved_to);
            let to = to.map_or(String::new(), |m| format!(", now in {}", g.at(m)));
            let _ = writeln!(out, "{}\n      was {} ({}){to}", at(b.at), og.title(b.was), og.at(b.was));
        }
        more(&mut out, sure.len());
    }
    if !c.bad_imports.is_empty() {
        let _ = writeln!(out, "\nBROKEN IMPORTS: {}", c.bad_imports.len());
        for u in c.bad_imports.iter().take(limit) {
            let _ = writeln!(out, "{}", at(*u));
        }
        more(&mut out, c.bad_imports.len());
    }
    if !c.bad_calls.is_empty() {
        let _ = writeln!(out, "\nCALLS THAT NO LONGER FIT: {}", c.bad_calls.len());
        for b in c.bad_calls.iter().take(limit) {
            let _ = writeln!(out, "{}\n      passes {}, {} {}", at(b.at), b.passes, g.title(b.to), needs(b.needs));
        }
        more(&mut out, c.bad_calls.len());
    }
    if !c.lacks.is_empty() {
        let _ = writeln!(out, "\nOBJECTS MISSING A NEW MEMBER: {}", c.lacks.len());
        for l in c.lacks.iter().take(limit) {
            let _ = writeln!(out, "{}\n      has no `{}`, required by {}", at(l.at), g.def(l.member).name, g.at(l.member));
        }
        more(&mut out, c.lacks.len());
    }
    if problems == 0 && c.syntax.is_empty() && !c.changed.is_empty() {
        let _ = writeln!(out, "\nNothing broken: every reference that worked before still points at something.");
    }

    if !c.changed.is_empty() {
        let _ = writeln!(out, "\nCHANGED");
        let (tests, code): (Vec<_>, Vec<_>) = c.changed.iter().partition(|x| {
            let graph = if x.what == What::Removed { &og } else { &g };
            graph.def(x.def).kind == Kind::Test || graph.is_test(x.def.file)
        });
        for x in code.iter().take(limit) {
            let word = match (x.what, x.moved_to) {
                (What::Removed, Some(m)) => format!("moved to {}", g.at(m)),
                (What::Removed, None) => "removed".into(),
                (What::Added, _) => "new".into(),
                (What::Signature, _) => "signature".into(),
                (What::Body, _) => "body".into(),
            };
            let graph = if x.what == What::Removed { &og } else { &g };
            let u = uses(graph, x.def);
            let used = if u.all.is_empty() { "no uses".into() } else { format!("{} in {}", plural(u.all.len(), "use"), plural(u.files, "file")) };
            let _ = writeln!(out, "  {}: {word}, {used}", describe(graph, x.def));
            if x.what == What::Signature && !all {
                let shown: Vec<_> = u.all.iter().filter(|u| !g.is_test(u.0)).take(4).copied().collect();
                for s in &shown {
                    let _ = writeln!(out, "    {}", at(*s).trim_start());
                }
            }
        }
        more(&mut out, code.len());
        if !tests.is_empty() {
            let _ = writeln!(out, "  and {} in test files", plural(tests.len(), "definition"));
        }
    }

    out += &tests(c, &g, all);

    if !c.unsure.is_empty() || c.broken.iter().any(|b| b.unsure) {
        let _ = writeln!(out, "\nCANNOT TELL");
        for b in c.broken.iter().filter(|b| b.unsure).take(limit) {
            let _ = writeln!(out, "{}\n      was {}; its type can no longer be worked out", at(b.at), og.title(b.was));
        }
        for (d, at) in c.unsure.iter().take(8) {
            let gone = c.changed.iter().any(|x| x.what == What::Removed && x.def == *d);
            let graph = if gone { &og } else { &g };
            let v: Vec<String> = at.iter().take(4).map(|u| format!("{}:{}", g.path(u.0), g.rf(*u).line)).collect();
            let _ = writeln!(
                out,
                "  {} of `.{}` on untyped values may be {}: {}{}",
                at.len(),
                graph.def(*d).name,
                graph.title(*d),
                v.join(", "),
                if at.len() > 4 { ", …" } else { "" }
            );
        }
        if c.unsure.len() > 8 {
            let _ = writeln!(out, "  … and the same for {} more", plural(c.unsure.len() - 8, "changed member"));
        }
    }
    if !c.unread.is_empty() {
        let v: Vec<&str> = c.unread.iter().map(|s| s.as_str()).collect();
        let _ = writeln!(out, "\nChanged but not analysed: {}", some(&v, 8));
    }
    out + &blind_spots(&c.now)
}

/// The tests that can notice this change.
pub fn tests(c: &Check, g: &Graph, all: bool) -> String {
    let mut out = String::new();
    let limit = if all { usize::MAX } else { SHORT };
    let only_types = c.changed.iter().filter(|x| x.what != What::Removed).all(|x| {
        let d = g.def(x.def);
        let owner = d.owner.map(|o| g.facts(x.def.file).defs[o as usize].kind);
        let is_type = |k| matches!(k, Kind::Interface | Kind::Type);
        is_type(d.kind) || owner.is_some_and(is_type)
    });
    if c.tests.is_empty() {
        if !c.changed.is_empty() {
            let _ = writeln!(
                out,
                "\nTESTS: {}",
                if only_types {
                    "only types changed, so the type checker is the test"
                } else {
                    "none reaches this change through calls this tool can follow"
                }
            );
        }
    } else {
        let _ = writeln!(out, "\nTESTS TO RUN: {}, nearest first", plural(c.tests.len(), "file"));
        for h in c.tests.iter().take(limit) {
            let how = match (h.distance, h.via) {
                (0, _) => "changed itself".to_string(),
                (d, Some(v)) => format!("through {}, {}", g.title(v), plural(d as usize, "step")),
                (d, None) => plural(d as usize, "step"),
            };
            let _ = write!(out, "  {}  ({how})", g.path(h.file));
            let total = g.facts(h.file).defs.iter().filter(|d| d.kind == Kind::Test).count();
            if !h.names.is_empty() && h.names.len() <= 3 && total > h.names.len() {
                let _ = write!(out, ": {}", h.names.iter().map(|n| format!("\"{n}\"")).collect::<Vec<_>>().join(", "));
            } else if !h.names.is_empty() {
                let _ = write!(out, ": {}", plural(h.names.len(), "test"));
            }
            out.push('\n');
        }
        if c.tests.len() > limit {
            let _ = writeln!(out, "  … {} more", c.tests.len() - limit);
        }
        if let Some(cmd) = command(&c.now.root, &c.tests.iter().take(12).map(|h| g.path(h.file)).collect::<Vec<_>>())
            && c.tests.len() <= 12
        {
            let _ = writeln!(out, "  {cmd}");
        }
    }
    if !c.loading_tests.is_empty() {
        let v: Vec<&str> = c.loading_tests.iter().map(|f| g.path(*f)).collect();
        let _ = writeln!(
            out,
            "  {} {} the changed files but no call into the change was found: {}",
            plural(v.len(), "other test file"),
            if v.len() == 1 { "loads" } else { "load" },
            some(&v, if all { usize::MAX } else { 6 })
        );
    }
    out
}

/// How this project runs single test files, when package.json makes it plain.
fn command(root: &Path, files: &[&str]) -> Option<String> {
    let first = root.join(files.first()?);
    let mut dir = first.parent()?;
    loop {
        if let Ok(b) = std::fs::read(dir.join("package.json"))
            && let Ok(v) = serde_json::from_slice::<serde_json::Value>(&b)
        {
            let has = |n: &str| ["dependencies", "devDependencies"].iter().any(|k| v[*k].get(n).is_some());
            let run = if has("vitest") {
                "npx vitest run"
            } else if has("jest") {
                "npx jest"
            } else if has("mocha") {
                "npx mocha"
            } else if has("ava") {
                "npx ava"
            } else {
                ""
            };
            if !run.is_empty() {
                let here = dir.strip_prefix(root).ok()?.to_string_lossy().to_string();
                let rel: Vec<&str> =
                    files.iter().filter_map(|f| f.strip_prefix(here.as_str())).map(|f| f.trim_start_matches('/')).collect();
                if rel.len() != files.len() {
                    return None;
                }
                let cd = if here.is_empty() { String::new() } else { format!("cd {here} && ") };
                return Some(format!("{cd}{run} {}", rel.join(" ")));
            }
        }
        if dir == root {
            return None;
        }
        dir = dir.parent()?;
    }
}

/// Only what a person would want to be interrupted for, or nothing.
pub fn urgent(c: &Check) -> Option<String> {
    let g = Graph::new(&c.now);
    let og = Graph::new(&c.old);
    let t = Texts::new(&c.now);
    let sure: Vec<_> = c.broken.iter().filter(|b| !b.unsure).collect();
    let n = sure.len() + c.bad_calls.len() + c.bad_imports.len() + c.lacks.len();
    if n == 0 {
        return None;
    }
    let mut lines: Vec<String> = vec![];
    let at = |u: (u32, u32)| format!("{}:{}: {}", g.path(u.0), g.rf(u).line, t.line(u.0, g.rf(u).line, 100));
    for b in &sure {
        let to = c.changed.iter().find(|x| x.what == What::Removed && x.def == b.was).and_then(|x| x.moved_to);
        let to = to.map_or(String::new(), |m| format!(", now in {}", g.at(m)));
        lines.push(format!("{}  ({} is gone{to})", at(b.at), og.title(b.was)));
    }
    lines.extend(c.bad_imports.iter().map(|u| format!("{}  (no such export)", at(*u))));
    for b in &c.bad_calls {
        lines.push(format!("{}  (passes {}, {} {})", at(b.at), b.passes, g.title(b.to), needs(b.needs)));
    }
    for l in &c.lacks {
        lines.push(format!("{}  (now needs `{}`)", at(l.at), g.def(l.member).name));
    }
    let shown = lines.len().min(12);
    let mut out = format!("{} left broken by the current changes:\n", plural(n, "place"));
    out += &lines[..shown].iter().map(|l| format!("  {l}\n")).collect::<String>();
    if lines.len() > shown {
        let _ = writeln!(out, "  … {} more: run `codescope check`", lines.len() - shown);
    }
    Some(out)
}

pub fn signature_line(g: &Graph, d: Gid) -> String {
    let s = signatures(g, d);
    s.first().map_or(String::new(), |f| format!("{} parameters", f.params.len()))
}
