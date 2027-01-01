//! Answers as short plain text, written for an agent's context window. Every
//! list says how long it really is; nothing is cut without saying so.

use crate::change::{Check, FaultKind, What};
use crate::facts::*;
use crate::graph::{Graph, Node};
use crate::link::Gid;
use crate::project::Project;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::fmt::Write;
use std::path::Path;
use std::rc::Rc;

/// Lines per list before the rest is only counted.
const SHORT: usize = 25;
/// Test files that are named. They are also what the command runs.
const FEW: usize = 8;

/// Source text, read when a line has to be shown.
pub struct Texts<'p> {
    p: &'p Project,
    seen: RefCell<FxHashMap<u32, Rc<Vec<String>>>>,
}

impl<'p> Texts<'p> {
    pub fn new(p: &'p Project) -> Self {
        Texts { p, seen: RefCell::default() }
    }

    pub(crate) fn file(&self, f: u32) -> Rc<Vec<String>> {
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
    pub(crate) fn line(&self, f: u32, line: u32, n: usize) -> String {
        let t = self.file(f);
        let s = t.get(line as usize - 1).map_or("", |s| s.trim());
        if s.chars().count() <= n { s.to_string() } else { s.chars().take(n - 1).collect::<String>() + "…" }
    }
}

pub(crate) fn plural(n: usize, one: &str) -> String {
    if n == 1 {
        return format!("1 {one}");
    }
    match one.strip_suffix('y') {
        Some(s) if !s.ends_with(['a', 'e', 'o']) => format!("{n} {s}ies"),
        _ => format!("{n} {one}s"),
    }
}

pub(crate) fn describe(g: &Graph, d: Gid) -> String {
    let by = g.facts(d.file).plain.map_or(String::new(), |l| format!(", {l} is read by name"));
    format!("{} {} ({}{by})", g.at(d), g.title(d), g.kind(d))
}

pub(crate) struct Uses {
    pub all: Vec<(u32, u32)>,
    pub files: usize,
}

/// Proven uses, without imports and re-exports, one per line of code.
pub(crate) fn uses(g: &Graph, d: Gid) -> Uses {
    // `res.send = function () {}` makes it, and is no use of it.
    let itself = |u: &(u32, u32)| u.0 == d.file && g.rf(*u).pos == g.def(d).name_pos;
    let mut all: Vec<_> =
        g.uses(g.meant(d)).filter(|u| !matches!(g.rf(*u).kind, RefKind::Import | RefKind::Export) && !itself(u)).collect();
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
            // A test that is a function has a name; the others have a sentence.
            Node::Def(d) if g.def(d).kind != Kind::Test || !g.def(d).funcs.is_empty() || g.facts(f).py => format!("  in {}", g.title(d)),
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
pub(crate) fn blind_spots(p: &Project, told: &[(String, &str)]) -> String {
    let bad: Vec<&str> = p.own().iter().filter(|f| f.facts.panicked).map(|f| f.path.as_str()).collect();
    let mut s = String::new();
    if !bad.is_empty() {
        let _ = writeln!(s, "Not read, syntax errors: {}", some(&bad, 5));
    }
    let v: Vec<&str> = p.left.skipped.iter().map(|s| s.as_str()).filter(|s| !told.iter().any(|t| t.0 == **s)).collect();
    if !v.is_empty() {
        let _ = writeln!(s, "Not read, too large or unreadable: {}", some(&v, 5));
    }
    s
}

/// `38 Rust, 4 Ruby`
fn foreign(p: &Project) -> String {
    let mut by: Vec<(usize, &str)> = vec![];
    for (_, l) in &p.left.foreign {
        match by.iter_mut().find(|b| b.1 == *l) {
            Some(b) => b.0 += 1,
            None => by.push((1, l)),
        }
    }
    by.sort_unstable_by(|a, b| b.cmp(a));
    by.iter().map(|(n, l)| format!("{n} {l}")).collect::<Vec<_>>().join(", ")
}

/// What files in other languages say about these names. They are searched, not understood.
fn unseen(p: &Project, names: &[&str], about: &str, limit: usize) -> String {
    use rayon::prelude::*;
    let names: Vec<&str> = names.iter().copied().filter(|n| n.len() > 2).collect();
    if p.left.foreign.is_empty() || names.is_empty() {
        return String::new();
    }
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let hits: Vec<String> = p
        .left
        .foreign
        .par_iter()
        .flat_map_iter(|(path, _)| {
            let text = std::fs::read_to_string(p.root.join(path)).unwrap_or_default();
            let mut out = vec![];
            for (i, l) in text.lines().enumerate() {
                if l.split(|c| !word(c)).any(|w| names.contains(&w)) {
                    out.push(format!("  {path}:{}: {}", i + 1, l.trim().chars().take(100).collect::<String>()));
                }
            }
            out
        })
        .collect();
    let mut s = format!("Files in languages whose types are not known here ({}) were searched as plain text: ", foreign(p));
    if hits.is_empty() {
        let _ = writeln!(s, "no mention of {about}.");
        return s;
    }
    let _ = writeln!(s, "mentions of {about}:");
    hits.iter().take(limit).for_each(|h| s += &format!("{h}\n"));
    if hits.len() > limit {
        let _ = writeln!(s, "  … {} more lines", hits.len() - limit);
    }
    s
}

pub(crate) fn some(v: &[&str], n: usize) -> String {
    let mut s = v.iter().take(n).copied().collect::<Vec<_>>().join(", ");
    if v.len() > n {
        let _ = write!(s, " and {} more", v.len() - n);
    }
    s
}

const NOTHING: &str = "Nothing named `";

/// Did this answer find nothing of a name it was asked for?
pub fn is_missing(answer: &str) -> bool {
    answer.lines().any(|l| l.starts_with(NOTHING))
}

pub(crate) fn not_found(g: &Graph, what: &str) -> String {
    let near = g.similar(what);
    let mut s = format!("{NOTHING}{what}` is defined in the {} read.", plural(g.p.own().len(), "file"));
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
    if word.is_empty() {
        return vec![];
    }
    let mut out = vec![];
    let walk = ignore::WalkBuilder::new(&p.root)
        .hidden(false)
        .require_git(crate::project::in_git(&p.root))
        .filter_entry(|e| !crate::project::is_noise(&e.file_name().to_string_lossy()))
        .build();
    for e in walk.flatten() {
        if !e.file_type().is_some_and(|t| t.is_file()) || e.metadata().is_ok_and(|m| m.len() > 5_000_000) {
            continue;
        }
        let path = e.path().strip_prefix(&p.root).unwrap_or(e.path()).to_string_lossy().replace('\\', "/");
        if path.ends_with(".lock") || path.ends_with("lock.json") || path.ends_with("-lock.yaml") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else {
            continue;
        };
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
    let mut found = g.find(what);
    // `Cart total` for `Cart.total`, and a question where a name belongs.
    if found.is_empty() && what.contains(' ') {
        found = g.find(&what.split_whitespace().collect::<Vec<_>>().join("."));
        if found.is_empty() {
            return find_in(&g, what, all);
        }
    }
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
            let what = if g.by_text(*d) {
                format!("the text '{}'", def.name)
            } else if g.facts(d.file).plain.is_some() {
                format!("the name `{}`, which several things here have", def.name)
            } else {
                format!("`.{}` on a value whose type could not be worked out", def.name)
            };
            let _ = writeln!(out, "Possible: {} of {what}", plural(maybe.len(), "use"));
            let mut m = maybe.to_vec();
            m.sort_by_key(|u| (g.is_test(u.0), u.0, g.rf(*u).pos));
            list(&mut out, &g, &t, &m, if all { usize::MAX } else { 10 });
        }
        if u.all.is_empty() {
            zero(&mut out, &g, *d, !maybe.is_empty());
        }
    }
    let names: Vec<&str> = found.iter().map(|d| &*g.def(*d).name).take(1).collect();
    // What is read by name was found by name already.
    if g.facts(found[0].file).plain.is_some() {
        return out + &blind_spots(p, &[]);
    }
    out += &unseen(p, &names, &format!("`{}`", names[0]), if all { usize::MAX } else { 6 });
    out + &blind_spots(p, &[])
}

/// Where in this project is that? By the words in names, comments and code.
pub fn find(p: &Project, question: &str, all: bool) -> String {
    let g = Graph::new(p);
    find_in(&g, question, all)
}

fn find_in(g: &Graph, question: &str, all: bool) -> String {
    let (found, asked) = crate::find::find(g, question, if all { 40 } else { 12 }, &crate::find::WEIGHTS);
    if found.is_empty() {
        return format!("{NOTHING}{question}`, and none of its words are in the {} read.\n", plural(g.p.own().len(), "file"));
    }
    let mut out = String::from("Likeliest places, by the words in names, comments and code:\n");
    for (d, n) in &found {
        let some = if asked > 2 { format!(", {n} of {asked} words") } else { String::new() };
        let _ = writeln!(out, "  {}: {}{some}", describe(g, *d), plural(uses(g, *d).all.len(), "use"));
    }
    out + "`show` gives the source of one, with what it uses and who uses it.\n"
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
    let others = calls_outside(g, d);
    if !others.is_empty() {
        let v: Vec<&str> = others.iter().map(String::as_str).collect();
        let _ = writeln!(out, "Also calls, from outside or not followed: {}", some(&v, if all { usize::MAX } else { 12 }));
    }
    if !u.all.is_empty() {
        let _ = writeln!(out, "Used by:");
        list(out, g, t, &u.all, if all { usize::MAX } else { 10 });
    }
}

/// What a definition calls that is not in this project, or that nobody can tell: `mixin`, `app.init`.
fn calls_outside(g: &Graph, d: Gid) -> Vec<String> {
    let (def, facts) = (g.def(d), g.facts(d.file));
    let mut out: Vec<String> = vec![];
    if def.kind == Kind::Class {
        return out;
    }
    let path = g.path(d.file);
    let text = std::fs::read_to_string(g.p.root.join(path)).unwrap_or_default();
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    for (i, r) in facts.refs.iter().enumerate() {
        if r.pos < def.start || r.pos >= def.end || !r.kind.is_call() || g.targets(d.file, i as u32).next().is_some() {
            continue;
        }
        let (Some(before), Some(after)) = (text.get(..r.pos as usize), text.get(r.pos as usize..)) else { continue };
        let name = &after[..after.find(|c| !part(c)).unwrap_or(after.len())];
        let from = before.rfind(|c| !part(c) && c != '.').map_or(0, |at| at + before[at..].chars().next().map_or(1, char::len_utf8));
        let said = format!("{}{name}", before[from..].trim_start_matches('.'));
        if !name.is_empty() && !out.contains(&said) {
            out.push(said);
        }
    }
    out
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

/// Places in the code under the thing they are about.
struct Section<'a, 'p> {
    g: &'a Graph<'p>,
    t: &'a Texts<'p>,
    limit: usize,
    /// Heading, then (file, line) and a note.
    groups: Vec<(String, Vec<((u32, u32), String)>)>,
}

impl Section<'_, '_> {
    fn add(&mut self, head: String, u: (u32, u32), note: String) {
        self.add_line(head, (u.0, self.g.rf(u).line), note);
    }

    fn add_line(&mut self, head: String, at: (u32, u32), note: String) {
        match self.groups.iter_mut().find(|g| g.0 == head) {
            Some(g) => g.1.push((at, note)),
            None => self.groups.push((head, vec![(at, note)])),
        }
    }

    fn len(&self) -> usize {
        self.groups.iter().map(|g| g.1.len()).sum()
    }

    /// The program before its tests, and each line once under its heading.
    fn write(mut self, out: &mut String, title: &str) {
        if self.groups.is_empty() {
            return;
        }
        for (_, at) in &mut self.groups {
            let mut seen = FxHashSet::default();
            at.retain(|(at, note)| seen.insert((*at, note.clone())));
            at.sort_by_key(|((f, _), _)| self.g.is_test(*f));
        }
        self.groups.sort_by_key(|(_, at)| at.iter().all(|((f, _), _)| self.g.is_test(*f)));
        let total = self.len();
        let _ = writeln!(out, "\n{title}: {}", plural(total, "place"));
        // Every group gets its share before any gets more.
        let share = (self.limit / self.groups.len()).max(3);
        let shown = if self.limit == usize::MAX { usize::MAX } else { 30 };
        for (head, at) in self.groups.iter().take(shown) {
            let _ = writeln!(out, "  {head}");
            for ((f, line), note) in at.iter().take(share) {
                let _ = writeln!(out, "    {}:{line}: {}{note}", self.g.path(*f), self.t.line(*f, *line, 100));
            }
            if at.len() > share {
                let mut files: Vec<u32> = at[share..].iter().map(|x| x.0.0).collect();
                files.dedup();
                let names: Vec<&str> = files.iter().map(|f| self.g.path(*f)).collect();
                let _ = writeln!(out, "    … {} more in {}", at.len() - share, some(&names, 6));
            }
        }
        if self.groups.len() > shown {
            let _ = writeln!(out, "  … {} more groups", self.groups.len() - shown);
        }
    }
}

/// Everything that is certainly wrong now, most basic first.
const UNUSED: &str = "NOT USED, WHICH GO REFUSES";

fn problems<'a, 'p>(c: &Check, g: &'a Graph<'p>, og: &Graph, t: &'a Texts<'p>, limit: usize) -> Vec<(&'static str, Section<'a, 'p>)> {
    let section = || Section { g, t, limit, groups: vec![] };
    let mut gone = section();
    for b in c.broken.iter().filter(|b| !b.unsure && !b.echo) {
        let name = &og.def(b.was).name;
        let now = match b.now {
            Some(n) if g.def(n).name != *name => {
                format!("renamed to `{}`, {}", g.def(n).name, g.at(n))
            }
            Some(n) if g.path(n.file) != og.path(b.was.file) => format!("now in {}", g.at(n)),
            Some(n) if g.def(n).exported != og.def(b.was).exported => {
                format!("no longer exported from {}", g.at(n))
            }
            Some(n) => format!("still at {}, but not reachable from here any more", g.at(n)),
            None => match c.changed.iter().find(|x| x.def == b.was && x.what == What::Removed).and_then(|x| x.likely) {
                Some(n) => format!("removed, probably renamed to `{}`, {}", g.def(n).name, g.at(n)),
                None => "removed".into(),
            },
        };
        gone.add(format!("{} ({}): {now}", og.title(b.was), og.at(b.was)), b.at, String::new());
    }
    for (head, at) in &mut gone.groups {
        let n = c.broken.iter().filter(|b| b.echo && head.starts_with(&format!("{} ({})", og.title(b.was), og.at(b.was)))).count();
        if n > 0 {
            let _ = write!(head, ". Fixing {} also fixes {}", if at.len() == 1 { "this" } else { "these" }, plural(n, "more use"));
        }
    }
    let mut imports = section();
    for u in &c.bad_imports {
        let f = g.facts(u.0);
        let gone = matches!(g.rf(*u).target, crate::facts::Target::Spec(s) if matches!(g.p.files[u.0 as usize].dests.get(&f.spec_refs[s as usize].0), Some(crate::link::Dest::Missing)))
            || matches!(g.rf(*u).target, crate::facts::Target::Spec(s) if g.p.is_nowhere(u.0, &f.spec_refs[s as usize].0));
        let why = match gone {
            true if f.go => "there is no such package",
            true => "there is no such file",
            false => "the module does not export this",
        };
        imports.add(why.into(), *u, String::new());
    }
    let mut names = section();
    for (at, n, there) in &c.undeclared {
        let why = match there {
            Some(d) => format!("`{n}` is not imported; it is in {}", g.at(*d)),
            None => format!("`{n}` is not declared or imported"),
        };
        names.add(why, *at, String::new());
    }
    let mut members = section();
    for (u, n) in &c.no_member {
        members.add(format!("nothing called `{n}` on this type"), *u, String::new());
    }
    let mut calls = section();
    for b in &c.bad_calls {
        match &b.why {
            Some(why) => calls.add_line(format!("{} ({})", g.title(b.to), g.at(b.to)), (b.at.0, b.line), format!("  {why}")),
            None => calls.add(format!("{} {} ({})", g.title(b.to), needs(b.needs), g.at(b.to)), b.at, format!("  passes {}", b.passes)),
        }
    }
    let mut lacks = section();
    for l in &c.lacks {
        let what = match l.by {
            Some(t) if l.differs => format!("  {} has it with other parameters or results", g.title(t)),
            Some(t) => match l.made {
                Some(at) => format!("  {} has none, and is made at {}:{}", g.title(t), g.path(at.0), at.1),
                None => format!("  {} has none", g.title(t)),
            },
            None => String::new(),
        };
        let why = match g.def(l.member).kind {
            // Said of a function that stands for it.
            Kind::Interface => format!("`{}` has more than one method to write ({})", g.title(l.member), g.at(l.member)),
            _ => format!("`{}` is required ({})", g.title(l.member), g.at(l.member)),
        };
        lacks.add_line(why, l.at, what);
    }
    let [mut twice, mut counts, mut uneven, mut unused, mut stray, mut closed, mut early, mut placed, mut odd, mut bare] =
        std::array::from_fn(|_| section());
    for f in &c.faults {
        let to = match f.kind {
            FaultKind::Twice => &mut twice,
            FaultKind::Miscount => &mut counts,
            FaultKind::Uneven => &mut uneven,
            FaultKind::Unused => &mut unused,
            FaultKind::Stray => &mut stray,
            FaultKind::Closed => &mut closed,
            FaultKind::Early => &mut early,
            FaultKind::Misplaced => &mut placed,
            FaultKind::Odd => &mut odd,
            FaultKind::Undefined => &mut bare,
        };
        to.add_line(f.what.clone(), f.at, String::new());
    }
    vec![
        ("DECLARED TWICE", twice),
        ("WRONG NUMBER OF VALUES", counts),
        ("EXPORTED IN PART", uneven),
        ("OVERRIDES NOTHING", stray),
        ("NOT ALLOWED HERE", closed),
        ("USED TOO EARLY", early),
        ("COMPOSER WILL NOT FIND IT", placed),
        ("DECLARED ANOTHER WAY", odd),
        ("DECLARED, NOT DEFINED", bare),
        (UNUSED, unused),
        ("BROKEN", gone),
        ("BROKEN IMPORTS", imports),
        ("UNDECLARED NAMES", names),
        ("NO SUCH MEMBER", members),
        ("CALLS THAT DO NOT FIT", calls),
        ("MISSING A MEMBER", lacks),
    ]
}

type Lines = FxHashSet<(u32, u32)>;

/// What is broken for certain is not in doubt as well.
fn open(g: &Graph, told: &Lines, u: (u32, u32)) -> bool {
    !told.contains(&(u.0, g.rf(u).line))
}

/// Uses of a changed name on values nobody can tell the type of. `alone`: of names that nothing here has any more.
fn untyped(c: &Check, g: &Graph, told: &Lines, alone: bool) -> String {
    let mut out = String::new();
    let some = c.unsure.iter().filter(|u| u.alone == alone).map(|u| (u, u.at.iter().filter(|a| open(g, told, **a)).collect::<Vec<_>>()));
    let some: Vec<_> = some.filter(|u| !u.1.is_empty()).collect();
    for (u, at) in some.iter().take(8) {
        let v: Vec<String> = at.iter().take(4).map(|u| format!("{}:{}", g.path(u.0), g.rf(**u).line)).collect();
        let (n, title) = (plural(at.len(), "use"), &u.title);
        let said = if u.text { format!("the text '{}'", u.name) } else { format!("`.{}`", u.name) };
        let on = if u.text { "" } else { " on untyped values" };
        let places = format!("{}{}", v.join(", "), if at.len() > 4 { ", …" } else { "" });
        let _ = match alone {
            true => writeln!(out, "  {n} of {said}, which was {title}, and nothing here has that name now: {places}"),
            false => writeln!(out, "  {n} of {said}{on} may be {title}: {places}"),
        };
    }
    if some.len() > 8 {
        let _ = writeln!(out, "  … and the same for {} more", plural(some.len() - 8, "changed member"));
    }
    out
}

/// What may be broken, but cannot be told by reading.
fn doubts(c: &Check, g: &Graph, og: &Graph, t: &Texts, told: &Lines) -> String {
    let mut out = String::new();
    let v: Vec<_> = c.broken.iter().filter(|b| b.unsure && open(g, told, b.at)).collect();
    let doubtful: Vec<_> = c.doubtful.iter().filter(|d| open(g, told, d.0)).collect();
    let alone = c.unsure.iter().filter(|u| u.alone).flat_map(|u| &u.at).filter(|a| open(g, told, **a)).count();
    let astray: Vec<_> = c.astray.iter().filter(|a| !told.contains(&(a.file, a.line))).collect();
    let n = doubtful.len() + v.len() + alone + astray.len();
    if n == 0 {
        return out;
    }
    let _ = writeln!(out, "\nNEEDS A LOOK, may be broken: {}", plural(n, "place"));
    for a in astray.iter().take(12) {
        let _ = writeln!(out, "  {}:{}: {}  {}", g.path(a.file), a.line, t.line(a.file, a.line, 80), a.what);
    }
    if astray.len() > 12 {
        let _ = writeln!(out, "  … {} more like these", astray.len() - 12);
    }
    for (u, n) in doubtful.iter().take(8) {
        let line = g.rf(*u).line;
        let _ = writeln!(
            out,
            "  {}:{line}: {}  nothing here declares `{n}`, but {}",
            g.path(u.0),
            t.line(u.0, line, 80),
            match g.facts(u.0).php.is_some() {
                _ if g.facts(u.0).c.is_some() => "it may be of a header that is not here",
                true if crate::php::is_global(g.facts(u.0), u.1) => "it may be of a package, or a version of one, that is not installed",
                true => "what it is asked of is not certain",
                false => "the class also sets attributes while it runs",
            }
        );
    }
    if doubtful.len() > 8 {
        let _ = writeln!(out, "  … {} more like these", doubtful.len() - 8);
    }
    for b in v.iter().take(8) {
        let line = g.rf(b.at).line;
        let _ = writeln!(
            out,
            "  {}:{line}: {}  was {}; {}",
            g.path(b.at.0),
            t.line(b.at.0, line, 80),
            og.title(b.was),
            if !b.note.is_empty() {
                b.note
            } else if g.facts(b.at.0).is_script() && crate::change::is_global(g, b.at) {
                "it is no longer imported, and the platform has one of that name"
            } else if g.rf(b.at).kind == RefKind::Key {
                "the object no longer matches that type"
            } else {
                "its type can no longer be worked out"
            }
        );
    }
    if v.len() > 8 {
        let _ = writeln!(out, "  … {} more like these", v.len() - 8);
    }
    out += &untyped(c, g, told, true);
    out
}

pub fn check(c: &Check, all: bool) -> String {
    let (g, og) = (Graph::new(&c.now), Graph::new(&c.old));
    let (t, limit) = (Texts::new(&c.now), if all { usize::MAX } else { SHORT });
    let mut out = String::new();
    let staged: Vec<&str> = c.staged.iter().map(String::as_str).collect();
    if !staged.is_empty() {
        let _ = writeln!(
            out,
            "\nStaged with other contents than on disk: {}. What is on disk was checked, and a commit takes what is staged: `git add` first.",
            some(&staged, 8)
        );
    }
    if c.files_changed == 0 && c.unread.is_empty() && c.skipped.is_empty() {
        return format!("Nothing changed since {}.\n{out}", c.base);
    }
    let mut unread: Vec<String> = c.skipped.iter().take(8).map(|(p, why)| format!("{p} ({why})")).collect();
    if c.skipped.len() > 8 {
        unread.push(format!("{} more", c.skipped.len() - 8));
    }
    // It is said at the top, as nothing after it covers these files.
    let unread = match unread.len() {
        0 => String::new(),
        _ => format!(" NOT READ, though changed: {}. What that breaks is not known.", unread.join(", ")),
    };
    out.insert_str(0, &format!("Compared with {}: {} changed.{unread}\n", c.base, plural(c.files_changed, "source file")));
    let more = |out: &mut String, n: usize| {
        if n > limit {
            let _ = writeln!(out, "  … {} more", n - limit);
        }
    };

    if !c.syntax.is_empty() {
        out.push_str("\nSYNTAX ERRORS, fix these first: what these files break is checked once they parse\n");
        for (f, line, what) in c.syntax.iter().take(limit) {
            let _ = writeln!(out, "  {f}:{line}  {what}");
        }
        more(&mut out, c.syntax.len());
    }
    let problems = problems(c, &g, &og, &t, limit);
    let count: usize = problems.iter().map(|p| p.1.len()).sum();
    let told: Lines = problems.iter().flat_map(|p| &p.1.groups).flat_map(|g| g.1.iter().map(|x| x.0)).collect();
    for (title, s) in problems {
        s.write(&mut out, title);
    }
    let mut other = Section { g: &g, t: &t, limit, groups: vec![] };
    for r in &c.retargeted {
        other.add(format!("{}, was {} ({})", describe(&g, r.now), og.title(r.was), og.at(r.was)), r.at, String::new());
    }
    other.write(&mut out, "SAME CODE, NEW MEANING: these lines were not edited but now point at");
    let doubts = doubts(c, &g, &og, &t, &told);
    let edited = !c.changed.is_empty() || !c.moved_files.is_empty() || !c.top_level.is_empty();
    if count == 0 && c.syntax.is_empty() && c.files_changed > 0 {
        let _ = writeln!(
            out,
            "\n{}",
            if !doubts.is_empty() {
                "Nothing is broken for certain, but these may be. (Types and behaviour: not checked.)"
            } else if edited && c.unsure.is_empty() {
                "Nothing broken in names, members, imports or argument counts. (Types and behaviour: not checked.)"
            } else if edited {
                "Nothing broken in names, members, imports or argument counts, as far as types are known: see CANNOT TELL. (Types and behaviour: not checked.)"
            } else {
                "Only comments, formatting or imports changed. Nothing broken, nothing to test."
            }
        );
    }

    out += &doubts;

    if !c.changed.is_empty() || !c.moved_files.is_empty() {
        let _ = writeln!(out, "\nCHANGED");
        for (a, b) in c.moved_files.iter().take(limit) {
            let _ = writeln!(out, "  {a} moved to {b}");
        }
        more(&mut out, c.moved_files.len());
        let (tests, code): (Vec<_>, Vec<_>) = c.changed.iter().partition(|x| {
            let graph = if x.what == What::Removed { &og } else { &g };
            graph.def(x.def).kind == Kind::Test || graph.is_test(x.def.file)
        });
        for x in code.iter().take(limit) {
            let old = x.what == What::Removed;
            let word = match (x.what, x.moved_to) {
                (What::Removed, Some(m)) if g.def(m).name != og.def(x.def).name => {
                    format!("renamed to `{}`", g.def(m).name)
                }
                (What::Removed, Some(m)) => format!("moved to {}", g.at(m)),
                (What::Removed, None) => match x.likely {
                    Some(m) => format!("removed, probably renamed to `{}`", g.def(m).name),
                    None => "removed".into(),
                },
                (What::Added, _) => "new".into(),
                (What::Signature, _) => "signature".into(),
                (What::Body, _) => "body".into(),
                (What::Hidden, _) => "no longer exported".into(),
                (What::Shown, _) => "now exported".into(),
            };
            let graph = if old { &og } else { &g };
            let u = uses(graph, x.def);
            let used = match u.all.len() {
                0 => "no uses".into(),
                n => format!("{} in {}{}", plural(n, "use"), plural(u.files, "file"), if old { " before" } else { "" }),
            };
            let _ = writeln!(out, "  {}: {word}, {used}", describe(graph, x.def));
            // Who depends on the shape that changed, unless they are listed as broken already.
            if x.what == What::Signature {
                let told = |s: &(u32, u32)| c.bad_calls.iter().any(|b| b.at == *s);
                let shown: Vec<_> = u.all.iter().filter(|u| !g.is_test(u.0) && !told(u)).copied().collect();
                for s in shown.iter().take(4) {
                    let line = g.rf(*s).line;
                    let _ = writeln!(out, "    {}:{line}: {}", g.path(s.0), t.line(s.0, line, 100));
                }
                if shown.len() > 4 {
                    let _ = writeln!(out, "    … {} more outside tests: `codescope uses {}`", shown.len() - 4, g.title(x.def));
                }
            }
        }
        more(&mut out, code.len());
        if !tests.is_empty() {
            let _ = writeln!(out, "  and {} in test files", plural(tests.len(), "definition"));
        }
    }

    out += &tests(c, &g, all);

    let more_uses = untyped(c, &g, &told, false);
    if !more_uses.is_empty() || !c.in_templates.is_empty() {
        let _ = write!(out, "\nCANNOT TELL\n{more_uses}");
    }
    for (d, at) in c.in_templates.iter().take(8) {
        let (name, whose) = (&og.def(*d).name, og.title(*d));
        let _ = writeln!(out, "  `{name}` in templates may be {whose}: {}", plural(at.len(), "line"));
        for (path, line) in at.iter().take(if all { usize::MAX } else { 6 }) {
            let text = std::fs::read_to_string(c.now.root.join(path)).unwrap_or_default();
            let said: String = text.lines().nth(*line as usize - 1).unwrap_or("").trim().chars().take(100).collect();
            let _ = writeln!(out, "    {path}:{line}: {said}");
        }
        if at.len() > 6 && !all {
            let _ = writeln!(out, "    … {} more", at.len() - 6);
        }
    }
    if c.in_templates.len() > 8 {
        let _ = writeln!(out, "  … and the same for {} more", plural(c.in_templates.len() - 8, "name"));
    }
    if !c.unread.is_empty() {
        let v: Vec<&str> = c.unread.iter().map(|s| s.as_str()).collect();
        let _ = writeln!(out, "\nChanged but not analysed: {}", some(&v, 8));
    }
    let gone = c.changed.iter().filter(|x| matches!(x.what, What::Removed | What::Signature));
    let whose = |x: &&crate::change::Changed| if x.what == What::Removed { &og } else { &g };
    let mut names: Vec<&str> = gone.filter(|x| whose(x).facts(x.def.file).plain.is_none()).map(|x| &*whose(&x).def(x.def).name).collect();
    names.sort_unstable();
    names.dedup();
    let other = unseen(&c.now, &names, "what changed", if all { usize::MAX } else { 6 });
    if !other.is_empty() {
        let _ = write!(out, "\n{other}");
    }
    out + &blind_spots(&c.now, &c.skipped)
}

/// The tests that can notice this change.
pub fn tests(c: &Check, g: &Graph, all: bool) -> String {
    let only_types = c.changed.iter().all(|x| {
        let p = if x.what == What::Removed { &c.old } else { &c.now };
        let defs = &p.files[x.def.file as usize].facts.defs;
        let d = &defs[x.def.def as usize];
        let owner = d.owner.map(|o| defs[o as usize].kind);
        let is_type = |k| matches!(k, Kind::Interface | Kind::Type);
        is_type(d.kind) || owner.is_some_and(is_type)
    });
    if c.tests.is_empty() {
        if c.changed.is_empty() {
            return String::new();
        }
        let why = if only_types {
            "only types changed, so the type checker is the test"
        } else {
            "none reaches this change through calls this tool can follow"
        };
        return format!("\nTESTS: {why}\n") + &loading(g, &c.loading_tests, c.tests.len(), all);
    }
    let likely = c.tests.iter().filter(|t| !t.afar).count();
    format!("\nTESTS TO RUN: {}, likeliest first\n", plural(likely, "file"))
        + &test_list(g, &c.tests, all)
        + &loading(g, &c.loading_tests, c.tests.len(), all)
}

fn test_list(g: &Graph, tests: &[crate::change::TestHit], all: bool) -> String {
    let mut out = String::new();
    let limit = if all { usize::MAX } else { FEW };
    let (tests, far): (Vec<_>, Vec<_>) = tests.iter().partition(|h| all || !h.afar);
    let (direct, around): (Vec<&crate::change::TestHit>, Vec<_>) = tests.iter().copied().partition(|h| h.silent.is_none());
    for h in direct.iter().take(limit) {
        let how = match (h.distance, h.via) {
            (0, _) => "changed, or uses something broken".to_string(),
            (crate::change::FAR, _) => {
                let (n, of, _) = h.beside.unwrap_or_default();
                format!("no call into it was found, but it changed with this in {n} of {}", plural(of, "commit"))
            }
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
    if direct.len() > limit {
        let _ = writeln!(out, "  and {} more, less likely (`all` lists them)", direct.len() - limit);
    }
    let mut ways: Vec<crate::change::Silent> = vec![];
    for w in around.iter().filter_map(|h| h.silent) {
        if !ways.contains(&w) {
            ways.push(w);
        }
    }
    for w in ways {
        let of: Vec<&str> = around.iter().filter(|h| h.silent == Some(w)).map(|h| g.path(h.file)).collect();
        let n = plural(of.len(), if direct.is_empty() { "file" } else { "more file" });
        let how = match w {
            crate::change::Silent::Fixture(x) => {
                format!("through {} in {}, which runs for every test beside it", g.title(x), g.path(x.file))
            }
            crate::change::Silent::Load(f) if of.len() == 1 => format!("as it loads {}, which runs this", g.path(f)),
            crate::change::Silent::Load(f) => format!("as they load {}, which runs this", g.path(f)),
        };
        let _ = writeln!(out, "  {n} {how}: {}", some(&of, if all { usize::MAX } else { 3 }));
    }
    if !far.is_empty() {
        let _ = writeln!(
            out,
            "  {} only from afar, through code that most things use (`all` lists them)",
            match far.len() {
                1 => "1 other reaches it".to_string(),
                n => format!("{n} others reach it"),
            }
        );
    }
    let first = if direct.is_empty() { &around } else { &direct };
    let first: Vec<&crate::change::TestHit> = first.iter().copied().take(FEW).collect();
    if !first.is_empty() {
        if first.len() < tests.len() {
            let _ = writeln!(out, "  Run {} first:", if first.len() == 1 { "this" } else { "these" });
        }
        let (classes, rest): (Vec<_>, Vec<_>) = first.iter().copied().partition(|h| g.facts(h.file).nom.is_some());
        let (java, dotnet): (Vec<_>, Vec<_>) = classes.into_iter().partition(|h| g.path(h.file).ends_with(".java"));
        let (php, rest): (Vec<_>, Vec<_>) = rest.into_iter().partition(|h| g.facts(h.file).php.is_some());
        let (c, rest): (Vec<_>, Vec<_>) = rest.into_iter().partition(|h| g.facts(h.file).c.is_some());
        let (go, rest): (Vec<_>, Vec<_>) = rest.into_iter().partition(|h| g.facts(h.file).go);
        let (rust, rest): (Vec<_>, Vec<_>) = rest.into_iter().partition(|h| g.facts(h.file).rust.is_some());
        let (plain, rest): (Vec<_>, Vec<_>) = rest.into_iter().partition(|h| g.facts(h.file).plain.is_some());
        let (py, js): (Vec<_>, Vec<_>) = rest.into_iter().partition(|h| g.facts(h.file).py);
        let (django, py) = if has_pytest(g) { (vec![], py) } else { django_test(g, &py) };
        let cmds = crate::runner::javascript(g, &js).into_iter().chain(django).chain((!py.is_empty()).then(|| pytest(g, &py)));
        let classes = java_test(g, &java).into_iter().chain(dotnet_test(g, &dotnet));
        let own = go_test(g, &go).into_iter().chain(cargo_test(g, &rust)).chain(php_test(g, &php)).chain(plain_test(g, &plain));
        cmds.chain(own).chain(classes).chain(c_test(g, &c)).for_each(|c| {
            let _ = writeln!(out, "  {c}");
        });
    }
    out
}

/// What runs tests of languages that are read by name.
fn plain_test(g: &Graph, tests: &[&crate::change::TestHit]) -> Vec<String> {
    let has = |n: &str| g.p.root.join(n).exists();
    let of =
        |ends: &[&str]| -> Vec<&str> { tests.iter().map(|h| g.path(h.file)).filter(|p| ends.iter().any(|e| p.ends_with(e))).collect() };
    let stems = |v: &[&str]| -> Vec<String> {
        v.iter().map(|p| p.rsplit('/').next().unwrap_or(p).split('.').next().unwrap_or("").to_string()).collect()
    };
    let mut out = vec![];
    let mut add = |ends: &[&str], run: &str| {
        let v = of(ends);
        if !v.is_empty() {
            out.push(format!("{run} {}", v.join(" ")));
        }
    };
    add(&["_spec.rb"], "bundle exec rspec");
    add(&["_test.exs"], "mix test");
    add(
        &["_test.dart"],
        if has("pubspec.yaml") && std::fs::read_to_string(g.p.root.join("pubspec.yaml")).is_ok_and(|t| t.contains("sdk: flutter")) {
            "flutter test"
        } else {
            "dart test"
        },
    );
    add(&[".bats"], "bats");
    add(&["_spec.lua"], "busted");
    let swift = of(&[".swift"]);
    if !swift.is_empty() && has("Package.swift") {
        out.push(format!("swift test --filter '{}'", stems(&swift).join("|")));
    }
    let jvm = of(&[".kt", ".groovy"]);
    if !jvm.is_empty() && has("gradlew") {
        out.push(format!("./gradlew test {}", stems(&jvm).iter().map(|s| format!("--tests '*{s}'")).collect::<Vec<_>>().join(" ")));
    }
    out
}

/// `sure`: how many tests are known to run it. With enough of them the rest is only counted.
fn loading(g: &Graph, files: &[u32], sure: usize, all: bool) -> String {
    if files.is_empty() {
        return String::new();
    }
    if sure > FEW && !all {
        return format!(
            "  {} it without a call into it that was found\n",
            match files.len() {
                1 => "1 other test file loads".to_string(),
                n => format!("{n} other test files load"),
            }
        );
    }
    let v: Vec<&str> = files.iter().map(|f| g.path(*f)).collect();
    format!(
        "  {} {} this code, but no call into it was found: {}\n",
        plural(v.len(), "other test file"),
        if v.len() == 1 { "loads" } else { "load" },
        some(&v, if all { usize::MAX } else { 3 })
    )
}

/// Which tests reach a definition?
pub fn tests_of(p: &Project, what: &str, all: bool) -> String {
    let g = Graph::new(p);
    let found = g.find(what);
    if found.is_empty() {
        return not_found(&g, what);
    }
    let mut out = String::new();
    for d in found.iter().take(5) {
        let (mut tests, loaded) = crate::change::tests_reaching(&g, &[*d], &[]);
        if !g.is_test(d.file) {
            crate::change::by_history(&g, &mut tests, &[g.path(d.file)]);
        }
        let n = if tests.is_empty() {
            "no test reaches it through calls this tool can follow".into()
        } else {
            plural(tests.len(), "test file")
        };
        let _ = writeln!(out, "{}: {n}", describe(&g, *d));
        out += &test_list(&g, &tests, all);
        out += &loading(&g, &loaded, tests.len(), all);
    }
    if found.len() > 5 {
        let _ = writeln!(out, "… {} more definitions match `{what}`: use file:name", found.len() - 5);
    }
    out + &blind_spots(p, &[])
}

/// Does anything in this Python project say that it uses pytest?
fn has_pytest(g: &Graph) -> bool {
    let py = || g.p.own().iter().filter(|f| f.facts.py);
    if py().any(|f| f.facts.specs.iter().any(|s| **s == *"pytest") || f.path.rsplit('/').next() == Some("conftest.py")) {
        return true;
    }
    let mut dirs: Vec<std::path::PathBuf> = vec![g.p.root.clone(), g.p.root.join("requirements")];
    dirs.extend(py().filter(|f| f.path.ends_with("/manage.py")).filter_map(|f| Some(g.p.root.join(&f.path).parent()?.to_path_buf())));
    dirs.iter().filter_map(|d| std::fs::read_dir(d).ok()).flatten().flatten().any(|e| {
        let n = e.file_name().to_string_lossy().into_owned();
        let says =
            matches!(&*n, "pyproject.toml" | "setup.cfg" | "setup.py" | "tox.ini" | "Pipfile" | "uv.lock" | "poetry.lock" | "pdm.lock")
                || n.ends_with(".txt") && (n.contains("require") || e.path().parent().is_some_and(|d| d.ends_with("requirements")));
        if n == "pytest.ini" || n == ".pytest.ini" {
            return true;
        }
        let text = if says { std::fs::read_to_string(e.path()).unwrap_or_default() } else { String::new() };
        // Not the `.pytest_cache` that a formatter leaves out.
        text.match_indices("pytest").any(|(at, w)| {
            let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.');
            !text[..at].ends_with(part) && !text[at + w.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_')
        })
    })
}

/// `python manage.py test shop.tests.test_cart` for each `manage.py` above a test, and the tests below none.
fn django_test<'a>(g: &Graph, tests: &[&'a crate::change::TestHit]) -> (Vec<String>, Vec<&'a crate::change::TestHit>) {
    let (mut out, mut rest) = (vec![], vec![]);
    let run = if g.p.root.join("uv.lock").exists() { "uv run python manage.py test" } else { "python manage.py test" };
    for (dir, tests) in by_module(g, tests, &["manage.py"]) {
        if !g.p.root.join(&dir).join("manage.py").exists() {
            rest.extend(tests);
            continue;
        }
        let mut c = if dir.is_empty() { run.to_string() } else { format!("cd {dir} && {run}") };
        for h in tests {
            let path = g.path(h.file).strip_prefix(dir.as_str()).unwrap_or("").trim_start_matches('/');
            let module = path.trim_end_matches(".py").trim_end_matches("/__init__").replace('/', ".");
            let total = g.facts(h.file).defs.iter().filter(|d| d.kind == Kind::Test).count();
            if h.names.is_empty() || h.names.len() > 6 || h.names.len() == total {
                let _ = write!(c, " {module}");
            } else {
                h.names.iter().for_each(|n| {
                    let _ = write!(c, " {module}.{}", n.replace("::", "."));
                });
            }
        }
        out.push(c);
    }
    (out, rest)
}

/// The tests by name when they are few, else their files.
fn pytest(g: &Graph, tests: &[&crate::change::TestHit]) -> String {
    let has = |n: &str| g.p.root.join(n).exists();
    let run = match () {
        _ if has("uv.lock") => "uv run pytest",
        _ if has("poetry.lock") => "poetry run pytest",
        _ if has("pdm.lock") => "pdm run pytest",
        _ => "python -m pytest",
    };
    if crate::runner::is_unittest(g, tests) {
        let files: Vec<&str> = tests.iter().map(|h| g.path(h.file)).collect();
        return format!("python -m unittest {}", files.join(" "));
    }
    let mut out = run.to_string();
    let many = tests.iter().map(|h| h.names.len()).sum::<usize>() > 12;
    for h in tests {
        let total = g.facts(h.file).defs.iter().filter(|d| d.kind == Kind::Test).count();
        if many || h.names.is_empty() || h.names.len() > 6 || h.names.len() == total {
            let _ = write!(out, " {}", g.path(h.file));
        } else {
            h.names.iter().for_each(|n| {
                let _ = write!(out, " {}::{n}", g.path(h.file));
            });
        }
    }
    out
}

type Modules<'a> = std::collections::BTreeMap<String, Vec<&'a crate::change::TestHit>>;

/// The nearest folder above each test with one of these files in it.
fn by_module<'a>(g: &Graph, tests: &[&'a crate::change::TestHit], marks: &[&str]) -> Modules<'a> {
    let mut out = Modules::default();
    for h in tests {
        let mut dir = Path::new(g.path(h.file)).parent().unwrap_or(Path::new(""));
        while !marks.iter().any(|m| g.p.root.join(dir).join(m).exists())
            && let Some(up) = dir.parent()
        {
            dir = up;
        }
        out.entry(dir.to_string_lossy().replace('\\', "/")).or_default().push(h);
    }
    out
}

/// One run of Maven or Gradle for each module, by test name when they are few.
fn java_test(g: &Graph, tests: &[&crate::change::TestHit]) -> Vec<String> {
    let has = |n: &str| g.p.root.join(n).exists();
    let class = |h: &crate::change::TestHit| {
        let p = g.path(h.file);
        p.rsplit_once('/').map_or(p, |(_, n)| n).trim_end_matches(".java").to_string()
    };
    let few = |h: &crate::change::TestHit| !h.names.is_empty() && h.names.len() <= 4;
    let gradle = ["build.gradle", "build.gradle.kts"];
    if has("pom.xml") {
        let run = if has("mvnw") { "./mvnw" } else { "mvn" };
        let each = by_module(g, tests, &["pom.xml"]).into_iter();
        let each = each.map(|(module, hs)| {
            let of = |h: &&crate::change::TestHit| {
                if few(h) { format!("{}#{}", class(h), h.names.join("+")) } else { class(h) }
            };
            let names = hs.iter().map(of).collect::<Vec<_>>().join(",");
            // Those it needs are built too, and have no such test.
            let only = format!(" -pl {module} -am -Dsurefire.failIfNoSpecifiedTests=false");
            format!("{run} test{} -Dtest='{names}'", if module.is_empty() { "" } else { &only })
        });
        return each.collect();
    }
    if !gradle.iter().any(|n| has(n)) && !has("settings.gradle") && !has("settings.gradle.kts") {
        return vec![];
    }
    let run = if has("gradlew") { "./gradlew" } else { "gradle" };
    let each = by_module(g, tests, &gradle).into_iter().map(|(module, hs)| {
        let of = |h: &&crate::change::TestHit| {
            let c = class(h);
            if few(h) { h.names.iter().map(|n| format!(" --tests '{c}.{n}'")).collect() } else { format!(" --tests '{c}'") }
        };
        let at = if module.is_empty() { "test".into() } else { format!(":{}:test", module.replace('/', ":")) };
        format!("{run} {at}{}", hs.iter().map(of).collect::<String>())
    });
    each.collect()
}

/// One run of PHPUnit or Pest for each folder that has its settings, by test name when they are few.
fn php_test(g: &Graph, tests: &[&crate::change::TestHit]) -> Vec<String> {
    let mut out = vec![];
    for (module, hs) in by_module(g, tests, &["phpunit.xml", "phpunit.xml.dist", "phpunit.dist.xml"]) {
        let dir = g.p.root.join(&module);
        let has = |n: &str| dir.join(n).exists();
        let pest =
            has("vendor/bin/pest") || std::fs::read_to_string(dir.join("composer.json")).is_ok_and(|t| t.contains("\"pestphp/pest\""));
        let run = match () {
            _ if pest => "vendor/bin/pest",
            _ if has("vendor/bin/phpunit") => "vendor/bin/phpunit",
            _ if has("bin/phpunit") => "bin/phpunit",
            _ => "vendor/bin/phpunit",
        };
        // `--filter` takes a pattern, and names of Pest's tests are sentences.
        let plain = |n: &str| -> String {
            n.chars()
                .flat_map(|c| [Some('\\').filter(|_| "\\.+*?()[]{}|^$/'".contains(c)), Some(if c == '\'' { '.' } else { c })])
                .flatten()
                .collect()
        };
        let names =
            |h: &crate::change::TestHit| h.names.iter().map(|n| plain(n.rsplit(" > ").next().unwrap_or(n))).collect::<Vec<_>>().join("|");
        let few = |h: &crate::change::TestHit| !h.names.is_empty() && h.names.len() <= 4;
        let file = |h: &crate::change::TestHit| {
            g.path(h.file).strip_prefix(module.as_str()).unwrap_or(g.path(h.file)).trim_start_matches('/').to_string()
        };
        let what = match &hs[..] {
            [h] if few(h) => format!("--filter '{}' {}", names(h), file(h)),
            [h] => file(h),
            // Before version 11 it takes one path only.
            _ => {
                let one = |h: &&crate::change::TestHit| {
                    let f = file(h);
                    let class = f.rsplit('/').next().unwrap_or(&f).trim_end_matches(".php").to_string();
                    if few(h) { format!("{class}::.*({})", names(h)) } else { class }
                };
                format!("--filter '{}'", hs.iter().map(one).collect::<Vec<_>>().join("|"))
            }
        };
        out.push(format!("{}{run} {what}", if module.is_empty() { String::new() } else { format!("cd {module} && ") }));
    }
    out
}

/// One `cargo test` for each package, by test name when they are few.
fn cargo_test(g: &Graph, tests: &[&crate::change::TestHit]) -> Vec<String> {
    let mut out = vec![];
    for (dir, hs) in by_module(g, tests, &["Cargo.toml"]) {
        let Ok(text) = std::fs::read_to_string(g.p.root.join(&dir).join("Cargo.toml")) else { continue };
        let called = text.split("[package]").nth(1).and_then(|t| {
            let line = t.lines().take_while(|l| !l.starts_with('[')).find(|l| l.split('=').next().is_some_and(|k| k.trim() == "name"))?;
            line.split(['"', '\'']).nth(1)
        });
        let mut cmd = "cargo test".to_string();
        if let Some(n) = called {
            let _ = write!(cmd, " -p {n}");
        }
        // `tests/api.rs` is a program of its own.
        let own = |h: &&crate::change::TestHit| {
            let p = g.path(h.file).strip_prefix(dir.as_str()).unwrap_or(g.path(h.file)).trim_start_matches('/');
            let n = p.strip_prefix("tests/")?;
            n.strip_suffix("/main.rs").or(n.strip_suffix(".rs")).filter(|n| !n.contains('/')).map(String::from)
        };
        let targets: Option<Vec<String>> = hs.iter().map(own).collect();
        for t in targets.into_iter().flatten() {
            let _ = write!(cmd, " --test {t}");
        }
        let mut names: Vec<&str> = hs.iter().flat_map(|h| h.names.iter().map(|n| n.as_str())).collect();
        names.sort_unstable();
        names.dedup();
        match names[..] {
            [] => {}
            [one] => cmd.push_str(&format!(" {one}")),
            _ if names.len() <= 8 => cmd.push_str(&format!(" -- {}", names.join(" "))),
            _ => {}
        }
        out.push(cmd);
    }
    out
}

/// One `go test` for each module, by test name when they are few.
fn go_test(g: &Graph, tests: &[&crate::change::TestHit]) -> Vec<String> {
    let mut out = vec![];
    for (module, hs) in by_module(g, tests, &["go.mod"]) {
        let mut dirs: Vec<String> = hs
            .iter()
            .map(|h| {
                let d = g.path(h.file).rsplit_once('/').map_or("", |(d, _)| d);
                let d = d.strip_prefix(module.as_str()).unwrap_or(d).trim_start_matches('/');
                if d.is_empty() { ".".into() } else { format!("./{d}") }
            })
            .collect();
        dirs.sort_unstable();
        dirs.dedup();
        let mut names: Vec<&str> = hs.iter().flat_map(|h| h.names.iter().map(|n| n.as_str())).collect();
        names.sort_unstable();
        names.dedup();
        let mut cmd = if module.is_empty() { String::new() } else { format!("cd {module} && ") };
        let _ = write!(cmd, "go test {}", dirs.join(" "));
        if names.len() <= 8 && hs.iter().all(|h| !h.names.is_empty()) {
            let _ = write!(cmd, " -run '^({})$'", names.join("|"));
        }
        out.push(cmd);
    }
    out
}

/// One `dotnet test` for each project file, by test name when they are few.
fn dotnet_test(g: &Graph, tests: &[&crate::change::TestHit]) -> Vec<String> {
    let mut by_project: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for h in tests.iter().filter(|h| g.path(h.file).ends_with(".cs")) {
        let project = |d: &Path| {
            let all = std::fs::read_dir(g.p.root.join(d)).into_iter().flatten().flatten();
            let n = all.map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".csproj")).min()?;
            Some(d.join(n).to_string_lossy().replace('\\', "/"))
        };
        let Some(project) = Path::new(g.path(h.file)).ancestors().skip(1).find_map(project) else { continue };
        let f = g.facts(h.file);
        let to = by_project.entry(project).or_default();
        for d in f.defs.iter().filter(|d| d.kind == Kind::Test) {
            let Some(class) = d.owner.or(d.parent).map(|c| &f.defs[c as usize].name) else { continue };
            let few = !h.names.is_empty() && h.names.len() <= 4;
            if !few {
                to.push(class.to_string());
            } else if h.names.iter().any(|n| **n == *d.name) {
                to.push(format!("{class}.{}", d.name));
            }
        }
    }
    let mut out = vec![];
    for (project, mut names) in by_project {
        names.sort_unstable();
        names.dedup();
        if names.len() > FEW {
            names.iter_mut().for_each(|n| *n = n.split('.').next().unwrap_or(n).to_string());
            names.dedup();
        }
        let mut cmd = format!("dotnet test {project}");
        if (1..=2 * FEW).contains(&names.len()) {
            let _ = write!(cmd, " --filter \"{}\"", names.iter().map(|c| format!("FullyQualifiedName~{c}")).collect::<Vec<_>>().join("|"));
        }
        out.push(cmd);
    }
    out
}

/// `ctest` by name where a `CMakeLists.txt` says which test a file belongs to.
fn c_test(g: &Graph, tests: &[&crate::change::TestHit]) -> Option<String> {
    let mut names: Vec<String> = vec![];
    for h in tests {
        let p = g.path(h.file);
        let file = p.rsplit('/').next().unwrap_or(p);
        let said = Path::new(p).ancestors().skip(1).find_map(|d| {
            let text = std::fs::read_to_string(g.p.root.join(d).join("CMakeLists.txt")).ok()?;
            crate::c::paths::ctest(&text, file, &h.names)
        });
        names.extend(said?);
    }
    names.sort_unstable();
    names.dedup();
    (1..=12).contains(&names.len()).then(|| format!("ctest --test-dir build -R '^({})$'", names.join("|")))
}

/// Each problem as a line that stays the same while other lines move.
fn keys_of(s: &Section) -> Vec<String> {
    s.groups
        .iter()
        .flat_map(|(h, at)| {
            let h = h.split(". Fixing").next().unwrap_or(h);
            // Line numbers shift as the work goes on.
            let h: String = h.split(':').next().unwrap_or(h).into();
            at.iter().map(move |((f, l), _)| format!("{h}|{}|{}", s.g.path(*f), s.t.line(*f, *l, 200)))
        })
        .collect()
}

const LOOK: &str = "NEEDS A LOOK, may be broken";

/// Uses of a name that nothing here has any more, on values of unknown type.
fn to_look_at<'a, 'p>(c: &Check, g: &'a Graph<'p>, t: &'a Texts<'p>) -> Section<'a, 'p> {
    let mut s = Section { g, t, limit: 10, groups: vec![] };
    for u in c.unsure.iter().filter(|u| u.alone) {
        u.at.iter()
            .for_each(|at| s.add(format!("{} ({}) went away, and nothing here has that name now", u.title, u.place), *at, String::new()));
    }
    c.astray.iter().for_each(|a| s.add_line(a.what.clone(), (a.file, a.line), String::new()));
    s
}

pub fn problem_keys(c: &Check) -> std::collections::BTreeSet<String> {
    let (g, og, t) = (Graph::new(&c.now), Graph::new(&c.old), Texts::new(&c.now));
    let syntax = c.syntax.iter().map(syntax_key);
    let look = keys_of(&to_look_at(c, &g, &t));
    problems(c, &g, &og, &t, 10).iter().flat_map(|(_, s)| keys_of(s)).chain(syntax).chain(look).collect()
}

fn syntax_key((f, _, what): &(String, u32, crate::facts::Str)) -> String {
    format!("{f} {what}")
}

/// Only what is worth interrupting for, or nothing. Leaves out what was `told`.
/// `done`: the work is meant to be finished.
pub fn urgent(c: &Check, told: &std::collections::BTreeSet<String>, done: bool) -> Option<String> {
    let (g, og, t) = (Graph::new(&c.now), Graph::new(&c.old), Texts::new(&c.now));
    let mut out = String::new();
    for e in c.syntax.iter().filter(|e| !told.contains(&syntax_key(e))) {
        let _ = writeln!(out, "Syntax error at {}:{}  {}", e.0, e.1, e.2);
    }
    let mut all = problems(c, &g, &og, &t, 10);
    // Not certain enough to keep anybody from finishing.
    if !done {
        all.push((LOOK, to_look_at(c, &g, &t)));
    }
    for (title, mut s) in all {
        // An import often comes one edit before its first use.
        if title == UNUSED && !done {
            continue;
        }
        let mut keys = keys_of(&s).into_iter();
        for group in &mut s.groups {
            group.1.retain(|_| keys.next().is_none_or(|k| !told.contains(&k)));
        }
        s.groups.retain(|g| !g.1.is_empty());
        s.write(&mut out, title);
    }
    (!out.is_empty()).then(|| out.trim().to_string())
}

/// The same answer for programs.
pub fn check_json(c: &Check) -> String {
    use serde_json::json;
    let (g, og) = (Graph::new(&c.now), Graph::new(&c.old));
    let at = |u: (u32, u32)| json!({"file": g.path(u.0), "line": g.rf(u).line});
    let lacks: Vec<_> = c.lacks.iter().map(|l| json!({"file": g.path(l.at.0), "line": l.at.1, "problem": "lacks"})).collect();
    let def = |g: &Graph, d: Gid| json!({"name": g.title(d), "kind": g.kind(d), "file": g.path(d.file), "line": g.def(d).line});
    let mut problems = vec![];
    let mut add = |kind: &str, u: (u32, u32), about: serde_json::Value| {
        let mut v = at(u);
        v["problem"] = kind.into();
        v["about"] = about;
        problems.push(v);
    };
    for b in c.broken.iter().filter(|b| !b.unsure) {
        add(if b.echo { "follows" } else { "broken" }, b.at, def(&og, b.was));
    }
    c.bad_imports.iter().for_each(|u| add("import", *u, json!(null)));
    c.undeclared.iter().for_each(|(u, n, _)| add("undeclared", *u, json!(n)));
    c.no_member.iter().for_each(|(u, n)| add("member", *u, json!(n)));
    problems.extend(
        c.bad_calls.iter().map(|b| json!({"file": g.path(b.at.0), "line": b.line, "problem": "arguments", "about": def(&g, b.to)})),
    );
    problems.extend(lacks);
    problems.extend(c.faults.iter().map(|f| {
        let problem = match f.kind {
            FaultKind::Twice => "twice",
            FaultKind::Miscount => "number of values",
            FaultKind::Uneven => "exported in part",
            FaultKind::Unused => "unused",
            FaultKind::Stray => "overrides nothing",
            FaultKind::Closed => "not allowed here",
            FaultKind::Early => "used too early",
            FaultKind::Misplaced => "composer will not find it",
            FaultKind::Odd => "declared another way",
            FaultKind::Undefined => "not defined",
        };
        json!({"file": g.path(f.at.0), "line": f.at.1, "problem": problem, "about": f.what})
    }));
    let changed: Vec<_> = c
        .changed
        .iter()
        .map(|x| {
            let old = x.what == What::Removed;
            let mut v = def(if old { &og } else { &g }, x.def);
            v["change"] = format!("{:?}", x.what).to_lowercase().into();
            if let Some(m) = x.moved_to {
                v["now"] = def(&g, m);
            }
            if let Some(m) = x.likely {
                v["probably_now"] = def(&g, m);
            }
            v
        })
        .collect();
    let tests: Vec<_> = c.tests.iter().map(|t| json!({"file": g.path(t.file), "distance": (t.distance != crate::change::FAR).then_some(t.distance), "names": t.names, "far": t.afar, "changed_with": t.beside.map(|b| json!({"times": b.0, "of": b.1}))})).collect();
    json!({
        "base": c.base,
        "problems": problems,
        "changed": changed,
        "unsure": c.broken.iter().filter(|b| b.unsure).map(|b| at(b.at)).chain(c.doubtful.iter().map(|d| at(d.0))).chain(c.unsure.iter().filter(|u| u.alone).flat_map(|u| u.at.iter().map(|a| at(*a)))).collect::<Vec<_>>(),
        "tests": tests,
        "loading_tests": c.loading_tests.iter().map(|f| g.path(*f)).collect::<Vec<_>>(),
        "syntax_errors": c.syntax.iter().map(|(f, l, w)| json!({ "file": f, "line": l, "message": **w })).collect::<Vec<_>>(),
        "not_analysed": c.unread,
        "not_read": c.skipped.iter().map(|(p, why)| json!({ "file": p, "why": why })).collect::<Vec<_>>(),
        "staged_differs": c.staged,
        "addresses": c.astray.iter().map(|a| json!({ "file": g.path(a.file), "line": a.line, "problem": a.what })).collect::<Vec<_>>(),
        "in_templates": c.in_templates.iter().flat_map(|t| &t.1).map(|(f, l)| json!({ "file": f, "line": l })).collect::<Vec<_>>(),
    })
    .to_string()
        + "\n"
}
