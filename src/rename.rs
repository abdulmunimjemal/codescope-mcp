//! A new name for something, everywhere it is meant.
//!
//! The project is put together a second time with the new name, in memory. Only if everything
//! in it still means what it meant before is the edit a good one, and only then is it written.

use crate::answer::{describe, not_found, plural};
use crate::change::word_at;
use crate::disk::Disk;
use crate::facts::*;
use crate::graph::Graph;
use crate::link::Gid;
use crate::project::{Cache, Parsed, Project, Times, build, parse_text, read};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::Path;

/// Put `text` in place of `len` bytes at `pos`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Edit {
    pos: u32,
    len: u32,
    text: String,
}

struct Plan {
    edits: BTreeMap<String, Vec<Edit>>,
    /// Java and PHP find a class by the name of its file.
    moves: Vec<(String, String)>,
    texts: FxHashMap<String, String>,
}

fn apply(text: &str, edits: &[Edit]) -> String {
    let (mut out, mut at) = (String::with_capacity(text.len() + 64), 0);
    for e in edits {
        out += &text[at..e.pos as usize];
        out += &e.text;
        at = (e.pos + e.len) as usize;
    }
    out + &text[at..]
}

fn is_name(n: &str) -> bool {
    let first = n.trim_start_matches('#').chars().next();
    first.is_some_and(|c| c.is_alphabetic() || matches!(c, '_' | '$'))
        && n.trim_start_matches('#').chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '$'))
}

/// Words that a language keeps for itself.
fn kept(n: &str) -> bool {
    matches!(
        n,
        "if" | "else"
            | "for"
            | "while"
            | "do"
            | "return"
            | "class"
            | "new"
            | "import"
            | "from"
            | "in"
            | "is"
            | "as"
            | "try"
            | "catch"
            | "finally"
            | "switch"
            | "case"
            | "break"
            | "continue"
            | "default"
            | "function"
            | "def"
            | "fn"
            | "func"
            | "var"
            | "let"
            | "const"
            | "static"
            | "public"
            | "private"
            | "protected"
            | "struct"
            | "enum"
            | "interface"
            | "type"
            | "package"
            | "null"
            | "None"
            | "nil"
            | "true"
            | "false"
            | "True"
            | "False"
            | "this"
            | "self"
            | "super"
            | "void"
            | "lambda"
            | "async"
            | "await"
            | "yield"
            | "with"
            | "pass"
            | "match"
            | "impl"
            | "trait"
            | "use"
            | "mod"
            | "pub"
            | "where"
            | "throw"
            | "throws"
            | "raise"
            | "delete"
    )
}

/// `{ foo }` or `{ a, foo = 1 }`: the name stands for a member and for a value at once.
fn is_short(text: &str, pos: usize, len: usize) -> bool {
    let before = text[..pos].trim_end();
    let after = text[pos + len..].trim_start();
    let default = after.starts_with('=') && !after.starts_with("==") && !after.starts_with("=>");
    before.ends_with(['{', ',']) && (after.starts_with([',', '}']) || default)
}

/// Is `pos` between the braces of an import or export?
fn in_list(text: &str, pos: usize) -> bool {
    let Some(open) = text[..pos].rfind('{') else { return false };
    let line = text[..open].rsplit([';', '\n', '}']).next().unwrap_or("").trim();
    let said = line.strip_prefix("export").map(|r| matches!(r.trim(), "" | "type"));
    said.or(line.strip_prefix("import").map(|r| !r.contains('='))).unwrap_or(false)
}

/// All that has to have one name with `d`: the same member above and below, and what makes a class.
fn family(g: &Graph, d: Gid) -> Vec<Gid> {
    let mut all = vec![];
    let mut seen: FxHashSet<Gid> = FxHashSet::default();
    let mut todo = vec![d];
    while let Some(x) = todo.pop() {
        if !seen.insert(x) {
            continue;
        }
        all.push(x);
        todo.extend(g.bases(x).iter().chain(g.derived(x)));
        let (facts, def) = (g.facts(x.file), g.def(x));
        let same = |i: &(usize, &Def)| i.1.owner == Some(x.def) && i.1.name == def.name && i.1.kind == Kind::Method;
        if def.kind == Kind::Class && !facts.py {
            todo.extend(facts.defs.iter().enumerate().filter(same).map(|(i, _)| Gid { file: x.file, def: i as u32 }));
        }
        // Declared in a header, defined in a source.
        todo.extend(g.p().links.parts.iter().filter(|(_, m)| **m == x).map(|(p, _)| *p));
        todo.extend(g.p().links.parts.get(&x));
    }
    all.sort_unstable();
    all
}

fn plan(g: &Graph, all: &[Gid], old: &str, new: &str) -> Plan {
    let p = g.p();
    let mut places: BTreeMap<u32, BTreeSet<(u32, bool)>> = BTreeMap::new();
    let mut tags: BTreeSet<u32> = BTreeSet::new();
    for d in all {
        let def = g.def(*d);
        let member = def.owner.is_some();
        let v = places.entry(d.file).or_default();
        v.insert((def.name_pos, member));
        for (f, r) in g.uses(*d) {
            let r = g.rf((f, r));
            places.entry(f).or_default().insert((r.pos, member));
            if r.kind == RefKind::Jsx {
                tags.insert(f);
            }
        }
    }
    let mut out = Plan { edits: BTreeMap::new(), moves: vec![], texts: FxHashMap::default() };
    for (f, v) in places {
        let path = g.path(f).to_string();
        let text = String::from_utf8_lossy(&std::fs::read(p.root.join(&path)).unwrap_or_default()).into_owned();
        let mut edits: BTreeSet<Edit> = BTreeSet::new();
        let script = g.facts(f).is_script() || g.facts(f).rust.is_some();
        for (pos, member) in v {
            let word = word_at(&text, pos);
            // `$name` in PHP, `#name` in JavaScript
            let lead = word.len() - word.trim_start_matches(['$', '#']).len();
            let (bare, want) = (&word[lead..], new.trim_start_matches(['$', '#']));
            if bare != old.trim_start_matches(['$', '#']) {
                continue;
            }
            let pos = pos + lead as u32;
            let short = script && is_short(&text, pos as usize, bare.len()) && !in_list(&text, pos as usize);
            let rust = g.facts(f).rust.is_some();
            let said = match (short, member) {
                (true, true) => format!("{want}: {bare}"),
                (true, false) if !rust => format!("{bare}: {want}"),
                _ => want.to_string(),
            };
            edits.insert(Edit { pos, len: bare.len() as u32, text: said });
        }
        // Further declarations of it: overloads, a setter.
        for d in all.iter().filter(|d| d.file == f) {
            for l in &g.def(*d).more_lines {
                let start = text.split_inclusive('\n').take(*l as usize - 1).map(str::len).sum::<usize>();
                let line = text[start..].lines().next().unwrap_or("");
                let hit = line.match_indices(old).map(|(i, _)| start + i).find(|i| {
                    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
                    !text[..*i].ends_with(part) && word_at(&text, *i as u32) == old
                });
                if let Some(pos) = hit {
                    edits.insert(Edit { pos: pos as u32, len: old.len() as u32, text: new.into() });
                }
            }
        }
        // `</Card>` belongs to `<Card>`.
        if tags.contains(&f) {
            for (i, m) in text.match_indices(&format!("</{old}")) {
                let pos = (i + 2) as u32;
                if word_at(&text, pos) == old && m.len() > 2 {
                    edits.insert(Edit { pos, len: old.len() as u32, text: new.into() });
                }
            }
        }
        let mut edits: Vec<Edit> = edits.into_iter().collect();
        edits.dedup_by_key(|e| e.pos);
        if !edits.is_empty() {
            out.edits.insert(path.clone(), edits);
        }
        out.texts.insert(path, text);
    }
    for d in all.iter().filter(|d| g.def(**d).owner.is_none() && g.def(**d).kind != Kind::Function) {
        let path = g.path(d.file);
        let (dir, file) = path.rsplit_once('/').map_or(("", path), |x| x);
        if let Some(ext) = file.strip_prefix(old).filter(|e| matches!(*e, ".java" | ".php")) {
            let to = if dir.is_empty() { format!("{new}{ext}") } else { format!("{dir}/{new}{ext}") };
            out.moves.push((path.to_string(), to));
        }
    }
    out
}

/// What every reference means, by the path and the order of the references: not by where they stand.
fn meanings(g: &Graph, moved: &FxHashMap<&str, &str>, skip: &FxHashSet<u32>) -> BTreeSet<(String, u32, String, u32)> {
    let name = |f: u32| {
        let p = g.path(f);
        moved.get(p).copied().unwrap_or(p).to_string()
    };
    let e = g.p().links.edges.iter().filter(|e| !skip.contains(&e.file));
    e.map(|e| {
        (
            name(e.file),
            e.rf,
            if (e.to.file as usize) < g.p().own { name(e.to.file) } else { g.p().files[e.to.file as usize].path.clone() },
            e.to.def,
        )
    })
    .collect()
}

/// Is there something of that name next to it, or where it is imported to?
fn taken(g: &Graph, all: &[Gid], plan: &Plan, new: &str) -> Option<String> {
    let bare = |n: &str| n.trim_start_matches(['$', '#']).to_string();
    for d in all {
        let (def, defs) = (g.def(*d), &g.facts(d.file).defs);
        let hit = |x: &&Def| x.owner == def.owner && x.parent == def.parent && x.kind != Kind::Test && bare(&x.name) == bare(new);
        if let Some(x) = defs.iter().find(hit) {
            return Some(format!("{}:{}", g.path(d.file), x.line));
        }
    }
    if g.def(all[0]).owner.is_some() {
        return None;
    }
    for (f, file) in g.p().own().iter().enumerate() {
        let (Some(text), true) = (plan.texts.get(&file.path), plan.edits.contains_key(&file.path)) else { continue };
        let own = file.facts.defs.iter().find(|x| x.owner.is_none() && x.parent.is_none() && x.kind != Kind::Test && *x.name == *new);
        // Only where the new name would be made too.
        let made = file.facts.refs.iter().any(|r| r.kind == RefKind::Import && plan.edits[&file.path].iter().any(|e| e.pos == r.pos));
        let got = file.facts.refs.iter().find(|r| r.kind == RefKind::Import && word_at(text, r.pos) == new);
        if let Some(l) = own.map(|x| x.line).or(got.map(|r| r.line)).filter(|_| made) {
            return Some(format!("{}:{l}", g.path(f as u32)));
        }
    }
    None
}

/// What would be wrong with it, in words.
fn trouble(g: &Graph, now: &Graph, plan: &Plan) -> Vec<String> {
    let back: FxHashMap<&str, &str> = plan.moves.iter().map(|(a, b)| (b.as_str(), a.as_str())).collect();
    // Writing out `{ foo }` as `{ bar: foo }` makes one reference two, so only their number of links is compared.
    let longer = |path: &str| plan.edits.get(path).is_some_and(|v| v.iter().any(|e| e.text.contains(": ")));
    let skip = |g: &Graph| -> FxHashSet<u32> {
        (0..g.p().own as u32).filter(|f| longer(back.get(g.path(*f)).copied().unwrap_or(g.path(*f)))).collect()
    };
    let (a, b) = (meanings(g, &FxHashMap::default(), &skip(g)), meanings(now, &back, &skip(now)));
    let mut out = vec![];
    let place = |g: &Graph, x: &(String, u32, String, u32)| {
        let f = g.p().own().iter().position(|f| back.get(f.path.as_str()).copied().unwrap_or(&f.path) == x.0)? as u32;
        Some(format!("{}:{}", g.path(f), g.facts(f).refs.get(x.1 as usize)?.line))
    };
    let mut told: FxHashSet<(String, u32)> = FxHashSet::default();
    for (graph, x) in a.difference(&b).map(|x| (g, x)).chain(b.difference(&a).map(|x| (now, x))) {
        if told.len() < 8
            && told.insert((x.0.clone(), x.1))
            && let Some(l) = place(graph, x)
        {
            out.push(format!("{l} would mean something else"));
        }
    }
    let l = |g: &Graph| {
        let l = &g.p().links;
        (l.undeclared.len() + l.apart.len(), l.absent.len(), l.misfits.len(), l.lacking.len(), l.strays.len())
    };
    // There the order may be another, and not what is meant, nor how often.
    let often = |g: &Graph, moved: &FxHashMap<&str, &str>, only: &FxHashSet<u32>| -> BTreeMap<(String, String, u32), usize> {
        let name = |f: u32| moved.get(g.path(f)).copied().unwrap_or(g.path(f)).to_string();
        let mut m = BTreeMap::new();
        for e in g.p().links.edges.iter().filter(|e| only.contains(&e.file) && (e.to.file as usize) < g.p().own) {
            *m.entry((name(e.file), name(e.to.file), e.to.def)).or_default() += 1;
        }
        m
    };
    let (x, y) = (often(g, &FxHashMap::default(), &skip(g)), often(now, &back, &skip(now)));
    for k in x.keys().chain(y.keys()).filter(|k| x.get(*k) != y.get(*k)).collect::<BTreeSet<_>>().into_iter().take(6) {
        let (was, is) = (x.get(k).unwrap_or(&0), y.get(k).unwrap_or(&0));
        let what = g.p().own().iter().position(|p| p.path == k.1).map(|f| g.title(Gid { file: f as u32, def: k.2 }));
        let why = if is < was { ". Is the name in a text or a type like `Pick<T, 'name'>`?" } else { "" };
        out.push(format!("{} would have {is} uses of {}, and has {was}{why}", k.0, what.unwrap_or_default()));
    }
    // A method that had nothing above it would take the place of one, or the other way round.
    let above = |g: &Graph, moved: &FxHashMap<&str, &str>| -> BTreeSet<(String, u32, String, u32)> {
        let name = |f: u32| moved.get(g.path(f)).copied().unwrap_or(g.path(f)).to_string();
        let own = |d: &Gid| (d.file as usize) < g.p().own;
        g.p().links.overrides.iter().filter(|(a, b)| own(a) && own(b)).map(|(a, b)| (name(a.file), a.def, name(b.file), b.def)).collect()
    };
    let (x, y) = (above(g, &FxHashMap::default()), above(now, &back));
    for (f, d, ..) in x.symmetric_difference(&y).take(4) {
        let at = g.p().own().iter().position(|p| p.path == *f).map(|file| Gid { file: file as u32, def: *d });
        out.extend(at.map(|d| format!("{} would override something else than now", describe(g, d))));
    }
    if out.is_empty() && l(g) != l(now) {
        out.push("something in the project would no longer fit".into());
    }
    for (path, edits) in &plan.edits {
        let new = plan.moves.iter().find(|m| m.0 == *path).map_or(path, |m| &m.1);
        let errors = |g: &Graph, p: &str| g.p().own().iter().find(|f| f.path == p).map(|f| f.facts.parse_errors);
        if !edits.is_empty() && errors(g, path) != errors(now, new) {
            out.push(format!("{new} would not parse any more"));
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Where the word still stands after it: comments, texts, files in other languages.
fn mentions(root: &Path, p: &Project, old: &str, plan: &Plan) -> Vec<String> {
    use rayon::prelude::*;
    let walk = ignore::WalkBuilder::new(root)
        .hidden(true)
        .require_git(crate::project::in_git(root))
        .filter_entry(|e| !crate::project::is_noise(&e.file_name().to_string_lossy()))
        .build();
    let files: Vec<_> = walk
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()) && e.metadata().is_ok_and(|m| m.len() < 1_000_000))
        .map(|e| e.into_path())
        .collect();
    let _ = p;
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    let mut out: Vec<(String, u32, String)> = files
        .par_iter()
        .flat_map_iter(|f| {
            let rel = f.strip_prefix(root).unwrap_or(f).to_string_lossy().replace('\\', "/");
            let text = std::fs::read_to_string(f).unwrap_or_default();
            let edits = plan.edits.get(&rel).cloned().unwrap_or_default();
            let mut v = vec![];
            if text.contains(old) {
                for (i, _) in text.match_indices(old) {
                    let alone = !text[..i].ends_with(part) && !text[i + old.len()..].starts_with(part);
                    let ours = |e: &Edit| {
                        let (a, b) = ((e.pos as usize).min(i), (e.pos as usize).max(i));
                        a == b || e.text.contains(": ") && !text.as_bytes()[a..b].contains(&b'\n')
                    };
                    if alone && !edits.iter().any(ours) {
                        let n = text[..i].matches('\n').count() as u32 + 1;
                        let line: String = text.lines().nth(n as usize - 1).unwrap_or("").trim().chars().take(100).collect();
                        v.push((rel.clone(), n, line));
                    }
                }
            }
            v
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out.into_iter().map(|(f, l, t)| format!("{f}:{l}: {t}")).collect()
}

/// Gives `what` the name `new`. Without `write` it only says what it would do.
pub fn rename(root: &Path, what: &str, new: &str, write: bool, all_lines: bool, cache: Option<&Cache>) -> Result<String, String> {
    let fresh = Cache::default();
    let cache = cache.unwrap_or(&fresh);
    let root = crate::disk::canonical(root).map_err(|e| e.to_string())?;
    if !is_name(new) || kept(new) {
        return Err(format!("`{new}` cannot be a name."));
    }
    let mut times = Times::default();
    let (files, left) = read(&root, Some(cache), &mut times);
    let before = build(&root, files.clone(), left, times, cache, &Disk::default());
    let g = Graph::new(&before);
    let mut found = g.find(what);
    if found.is_empty() {
        return Ok(not_found(&g, what));
    }
    // `price` is hardly the key of some `{ price: 1 }`.
    let key = |d: &Gid| g.def(*d).owner.is_some_and(|o| matches!(g.facts(d.file).defs[o as usize].kind, Kind::Variable | Kind::Property));
    if !what.contains('.') && !found.iter().all(key) {
        found.retain(|d| !key(d));
    }
    found.iter_mut().for_each(|d| *d = g.meant(*d));
    found.sort_unstable();
    found.dedup();
    let whole = family(&g, found[0]);
    if found.iter().any(|d| !whole.contains(d)) {
        let mut out = format!("{} have that name. Say which one, as file:name or file:line:\n", found.len());
        found.iter().take(12).for_each(|d| out += &format!("  {}\n", describe(&g, *d)));
        return Err(out);
    }
    let d = found[0];
    let old = g.def(d).name.to_string();
    if old == new {
        return Err(format!("{} has that name already.", describe(&g, d)));
    }
    if let Some(x) = whole.iter().find(|x| before.links.outward.contains(x)) {
        return Err(format!("{} takes the place of a member of a library's class, which finds it by that name.", describe(&g, *x)));
    }
    if whole.iter().any(|x| x.file as usize >= before.own || matches!(g.def(*x).kind, Kind::Component | Kind::Test)) {
        return Err(format!("{} gets its name from outside of this code.", describe(&g, d)));
    }
    if &*old == "constructor" || old.starts_with("__") && g.facts(d.file).py {
        return Err(format!("`{old}` is a name that the language gives."));
    }

    let plan = plan(&g, &whole, &old, new);
    if let Some(at) = taken(&g, &whole, &plan, new) {
        return Err(format!("`{new}` is there already: {at}. Nothing was changed."));
    }
    let mut again: Vec<Parsed> = vec![];
    for f in files {
        let to = plan.moves.iter().find(|m| m.0 == f.path).map_or(&f.path, |m| &m.1);
        match (plan.edits.get(&f.path), plan.texts.get(&f.path)) {
            (Some(e), Some(t)) => again.push(parse_text(to, &apply(t, e))),
            _ => again.push(f),
        }
    }
    again.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    cache.prepare(&root, again.iter());
    let after = build(&root, again, Default::default(), Times::default(), cache, &Disk::default());
    let now = Graph::new(&after);
    let wrong = trouble(&g, &now, &plan);

    let count: usize = plan.edits.values().map(Vec::len).sum();
    let mut out = String::new();
    let and = if whole.len() > 1 {
        format!(", with {} that have to be named alike", plural(whole.len() - 1, "definition"))
    } else {
        String::new()
    };
    let _ =
        writeln!(out, "{}{and}: `{old}` to `{new}`, {} in {}", describe(&g, d), plural(count, "edit"), plural(plan.edits.len(), "file"));
    if !wrong.is_empty() {
        let _ = writeln!(out, "NOT DONE. With that name");
        wrong.iter().take(8).for_each(|w| out += &format!("  {w}\n"));
        out += "Another name may do.\n";
        return Ok(out);
    }
    if write {
        done(&root, &plan)?;
    }
    let limit = if all_lines { usize::MAX } else { 40 };
    let mut shown = 0;
    for (path, edits) in &plan.edits {
        if shown >= limit {
            break;
        }
        let to = plan.moves.iter().find(|m| m.0 == *path).map_or(path, |m| &m.1);
        let _ = writeln!(out, "  {to}{}", if to == path { String::new() } else { format!(" (was {path})") });
        let text = apply(&plan.texts[path], edits);
        let (mut shift, mut last) = (0i64, 0);
        for e in edits {
            let pos = (e.pos as i64 + shift) as usize;
            shift += e.text.len() as i64 - e.len as i64;
            let line = text[..pos].matches('\n').count() + 1;
            if line != last && shown < limit {
                let said: String = text.lines().nth(line - 1).unwrap_or("").trim().chars().take(100).collect();
                let _ = writeln!(out, "    {line}: {said}");
                shown += 1;
            }
            last = line;
        }
    }
    if count > shown && shown >= limit {
        let _ = writeln!(out, "  … {} in all", plural(count, "edit"));
    }
    let links = before.links.edges.len();
    match whole.iter().find_map(|d| g.facts(d.file).plain) {
        Some(l) => {
            let _ = writeln!(
                out,
                "{l} is read by name, without types: these are the places where the name can only mean this. Go through them."
            );
        }
        None => {
            let _ = writeln!(out, "Put together again with the new name, all {links} links of the project still lead where they led.");
        }
    }
    let mut maybe: BTreeSet<_> = whole.iter().flat_map(|d| g.possible(*d)).copied().collect();
    // C# takes a method added to a type where none of the type's own takes what is passed, and the other way
    // round. Which it is can hang on types that are not known here.
    let texts = crate::answer::Texts::new(&before);
    let added = |d: Gid| {
        let (from, to) = (g.def(d).line, g.def(d).line + 6);
        let head = (from..to).map(|l| texts.line(d.file, l, 400)).collect::<Vec<_>>().join(" ");
        g.path(d.file).ends_with(".cs") && head.split(['{', ';']).next().is_some_and(|h| h.contains("(this ") || h.contains("( this "))
    };
    let ours = whole.iter().any(|d| added(*d));
    let others =
        before.links.edges.iter().filter(|e| *g.def(e.to).name == *old && !whole.contains(&e.to) && g.path(e.to.file).ends_with(".cs"));
    maybe.extend(others.filter(|e| ours || added(e.to)).map(|e| (e.file, e.rf)));
    let maybe: Vec<_> = maybe.into_iter().collect();
    if !maybe.is_empty() {
        let _ = writeln!(out, "\nNOT CHANGED, and may be meant: `{old}` where the type of a value is not known well enough");
        let t = &texts;
        for u in maybe.iter().take(if all_lines { usize::MAX } else { 10 }) {
            let line = g.rf(*u).line;
            let _ = writeln!(out, "  {}:{line}: {}", g.path(u.0), t.line(u.0, line, 100));
        }
        if maybe.len() > 10 && !all_lines {
            let _ = writeln!(out, "  … {} more", maybe.len() - 10);
        }
    }
    let known: FxHashSet<String> = maybe.iter().map(|u| format!("{}:{}:", g.path(u.0), g.rf(*u).line)).collect();
    let gone = if write { Plan { edits: BTreeMap::new(), moves: vec![], texts: FxHashMap::default() } } else { plan };
    let mut said = mentions(&root, &before, &old, &gone);
    said.retain(|m| !known.iter().any(|k| m.starts_with(k.as_str())));
    if !said.is_empty() {
        let _ = writeln!(out, "\nTHE WORD ALSO STANDS IN comments, texts or other things of that name: {}", plural(said.len(), "line"));
        said.iter().take(if all_lines { usize::MAX } else { 10 }).for_each(|m| out += &format!("  {m}\n"));
        if said.len() > 10 && !all_lines {
            let _ = writeln!(out, "  … {} more", said.len() - 10);
        }
    }
    out += if write { "Written.\n" } else { "Nothing is written yet: `--write` does it.\n" };
    Ok(out)
}

/// All of it or nothing.
fn done(root: &Path, plan: &Plan) -> Result<(), String> {
    // Somebody may have been faster.
    for (path, text) in plan.texts.iter().filter(|(p, _)| plan.edits.contains_key(*p)) {
        if std::fs::read(root.join(path)).ok().as_deref() != Some(text.as_bytes()) {
            return Err(format!("{path} has changed in the meantime, or is no UTF-8. Nothing was written."));
        }
    }
    if let Some(m) = plan.moves.iter().find(|m| root.join(&m.1).exists()) {
        return Err(format!("{} is there already. Nothing was written.", m.1));
    }
    let mut written: Vec<&String> = vec![];
    let mut failed = None;
    for (path, edits) in &plan.edits {
        written.push(path);
        if let Err(e) = std::fs::write(root.join(path), apply(&plan.texts[path], edits)) {
            failed = Some(format!("{path}: {e}"));
            break;
        }
    }
    let mut moved = vec![];
    for m in &plan.moves {
        if failed.is_some() {
            break;
        }
        match std::fs::rename(root.join(&m.0), root.join(&m.1)) {
            Ok(()) => moved.push(m),
            Err(e) => failed = Some(format!("{}: {e}", m.1)),
        }
    }
    let Some(why) = failed else { return Ok(()) };
    for m in moved {
        let _ = std::fs::rename(root.join(&m.1), root.join(&m.0));
    }
    for path in written {
        let _ = std::fs::write(root.join(path), &plan.texts[path]);
    }
    Err(format!("{why}. Everything was put back."))
}
