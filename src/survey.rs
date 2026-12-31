//! The project as a whole: what it is made of, where it starts, what holds it together,
//! and what nothing uses.

use crate::answer::{blind_spots, describe, plural};
use crate::facts::*;
use crate::graph::Graph;
use crate::link::Gid;
use crate::project::Project;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cmp::Reverse;
use std::collections::BTreeMap;
use std::fmt::Write;

/// Does the program start here?
fn starts(g: &Graph, d: Gid) -> bool {
    let (def, f) = (g.def(d), g.facts(d.file));
    if g.is_test(d.file) {
        return false;
    }
    let main = &*def.name == "main" || &*def.name == "Main" && f.nom.is_some();
    main && match def.owner {
        None => f.go || f.rust.is_some() || f.c.is_some() || f.py && def.parent.is_none(),
        Some(_) => f.nom.is_some(),
    }
}

/// `if __name__ == "__main__":` at the left edge.
fn by_itself(p: &Project, path: &str) -> bool {
    std::fs::read_to_string(p.root.join(path)).is_ok_and(|t| t.starts_with("if __name__ ==") || t.contains("\nif __name__ =="))
}

/// Folders as a reader sees them: a folder that has only one in it is not a step.
fn folders(p: &Project, most: usize) -> Vec<String> {
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    for f in p.own() {
        let mut at = 0;
        while let Some(i) = f.path[at..].find('/') {
            *count.entry(f.path[..at + i].to_string()).or_default() += 1;
            at += i + 1;
        }
    }
    // Open the biggest one until there are enough.
    let mut shown: Vec<(usize, String)> = count.iter().filter(|(k, _)| !k.contains('/')).map(|(k, n)| (*n, k.clone())).collect();
    let all = p.own().len();
    for _ in 0..200 {
        shown.sort_by(|a, b| b.cmp(a));
        let split = shown.iter().enumerate().find_map(|(i, (n, k))| {
            let inner: Vec<(usize, String)> = count
                .range(format!("{k}/")..format!("{k}0"))
                .filter(|(c, _)| !c[k.len() + 1..].contains('/'))
                .map(|(c, m)| (*m, c.clone()))
                .collect();
            let alone = inner.len() == 1 && inner[0].0 == *n;
            let big = *n * 6 > all && *n > 8 && inner.len() > 1 && shown.len() + inner.len() <= most;
            (alone || big).then_some((i, inner))
        });
        let Some((i, inner)) = split else { break };
        shown.remove(i);
        shown.extend(inner);
    }
    shown.sort_by(|a, b| b.cmp(a));
    shown.truncate(most);
    shown.into_iter().map(|s| s.1).collect()
}

/// What is this project made of?
pub fn map(p: &Project, all: bool) -> String {
    let g = Graph::new(p);
    let mut out = String::new();
    let n = p.own().len();
    if n == 0 {
        return "No source files that can be read are here.\n".into();
    }
    let mut langs: BTreeMap<&str, usize> = BTreeMap::new();
    for f in p.own() {
        *langs.entry(crate::project::spoken(&f.path)).or_default() += 1;
    }
    let unread = || p.left.foreign.iter().filter(|f| !crate::plain::is_plain(&f.0));
    for (_, l) in unread() {
        *langs.entry(l).or_default() += 1;
    }
    let mut langs: Vec<(usize, &str)> = langs.into_iter().map(|(l, n)| (n, l)).collect();
    langs.sort_by(|a, b| b.cmp(a));
    let defs: usize = p.own().iter().map(|f| f.facts.defs.iter().filter(|d| d.kind != Kind::Test).count()).sum();
    let tests = (0..n as u32).filter(|f| g.is_test(*f)).count();
    let _ = writeln!(
        out,
        "{}, {} of them tests, {}: {}",
        plural(n + unread().count(), "source file"),
        tests,
        plural(defs, "definition"),
        langs.iter().map(|(n, l)| format!("{l} {n}")).collect::<Vec<_>>().join(", ")
    );

    // Who needs whom, by folder.
    let shown = folders(p, if all { 60 } else { 24 });
    let of: Vec<Option<usize>> = p
        .own()
        .iter()
        .map(|f| {
            let hit = shown.iter().enumerate().filter(|(_, s)| f.path.starts_with(s.as_str()) && f.path[s.len()..].starts_with('/'));
            hit.max_by_key(|(_, s)| s.len()).map(|(i, _)| i)
        })
        .collect();
    let mut needs: FxHashMap<(usize, usize), usize> = FxHashMap::default();
    for f in 0..n as u32 {
        for (_, _, to) in g.targets_of(f) {
            if let (Some(a), Some(b)) = (of[f as usize], of.get(to.file as usize).copied().flatten())
                && a != b
            {
                *needs.entry((a, b)).or_default() += 1;
            }
        }
    }
    let _ = writeln!(out, "\nFOLDERS, with what each uses most");
    for (i, s) in shown.iter().enumerate() {
        let files = of.iter().filter(|o| **o == Some(i)).count();
        let mut to: Vec<(usize, usize)> = needs.iter().filter(|(k, _)| k.0 == i).map(|(k, n)| (*n, k.1)).collect();
        to.sort_by(|a, b| b.cmp(a));
        let to: Vec<&str> = to.iter().take(4).map(|t| shown[t.1].as_str()).collect();
        let arrow = if to.is_empty() { String::new() } else { format!("  -> {}", to.join(", ")) };
        let _ = writeln!(out, "  {s}: {}{arrow}", plural(files, "file"));
    }
    let loose = of.iter().filter(|o| o.is_none()).count();
    if loose > 0 {
        let _ = writeln!(out, "  and {} elsewhere", plural(loose, "file"));
    }

    let mut entry: Vec<String> = started(p);
    let each = (0..n as u32).flat_map(|file| (0..g.facts(file).defs.len() as u32).map(move |def| Gid { file, def }));
    let runs = |f: &u32| g.path(*f).ends_with("__main__.py") || g.facts(*f).py && by_itself(p, g.path(*f));
    entry.extend((0..n as u32).filter(|f| !g.is_test(*f)).filter(runs).map(|f| format!("{}: a program by itself", g.path(f))));
    entry.extend(each.clone().filter(|d| starts(&g, *d)).map(|d| format!("{} {}", g.at(d), g.title(d))));
    if !entry.is_empty() {
        let _ = writeln!(out, "\nWHERE IT STARTS");
        list(&mut out, &entry, if all { 80 } else { 10 });
    }

    // What most of it stands on: used from many files.
    let mut used: Vec<(usize, Gid)> = each
        .filter(|d| !g.is_test(d.file) && g.def(*d).owner.is_none() && g.def(*d).kind != Kind::Test)
        .collect::<Vec<_>>()
        .into_par_iter()
        .map(|d| {
            let mut f: Vec<u32> = g.uses(d).map(|u| u.0).filter(|f| !g.is_test(*f) && *f != d.file).collect();
            f.sort_unstable();
            f.dedup();
            (f.len(), d)
        })
        .filter(|x| x.0 > 1)
        .collect();
    used.sort_by_key(|x| (Reverse(x.0), x.1));
    if !used.is_empty() {
        let _ = writeln!(out, "\nWHAT MOST OF IT STANDS ON");
        let v: Vec<String> = used.iter().take(400).map(|(n, d)| format!("{}: used in {}", describe(&g, *d), plural(*n, "file"))).collect();
        list(&mut out, &v, if all { 40 } else { 12 });
    }

    let commits = crate::history::commits(&p.root, &[], 2000);
    if commits.len() > 20 {
        let mut hot: FxHashMap<&str, (usize, usize)> = FxHashMap::default();
        let own: FxHashSet<&str> = p.own().iter().map(|f| f.path.as_str()).collect();
        for c in &commits {
            let fix = crate::history::is_fix(&c.subject);
            for f in c.files.iter().filter(|f| own.contains(f.as_str()) && !crate::extract::is_test_path(f)) {
                let h = hot.entry(f).or_default();
                *h = (h.0 + 1, h.1 + usize::from(fix));
            }
        }
        let mut hot: Vec<_> = hot.into_iter().filter(|h| h.1.0 > 2).collect();
        hot.sort_by_key(|h| (Reverse(h.1.1 * 2 + h.1.0), h.0));
        if !hot.is_empty() {
            let _ = writeln!(out, "\nWHERE IT CHANGES AND IS REPAIRED MOST, in the last {}", plural(commits.len(), "commit"));
            let v: Vec<String> =
                hot.iter().take(60).map(|(f, (n, x))| format!("{f}: {}, {x} of them repairs", plural(*n, "change"))).collect();
            list(&mut out, &v, if all { 40 } else { 8 });
        }
    }
    let rings = crate::explore::rings(p);
    if !rings.is_empty() {
        let _ = writeln!(out, "\nFILES THAT LOAD EACH OTHER IN A RING: {}, the shortest of each knot", rings.len());
        let v: Vec<String> = rings.iter().map(|r| r.iter().map(|f| g.path(*f)).collect::<Vec<_>>().join(" -> ")).collect();
        list(&mut out, &v, if all { 60 } else { 5 });
    }
    out + &blind_spots(p, &[])
}

fn list(out: &mut String, v: &[String], most: usize) {
    v.iter().take(most).for_each(|l| {
        let _ = writeln!(out, "  {l}");
    });
    if v.len() > most {
        let _ = writeln!(out, "  … {} more", v.len() - most);
    }
}

/// Programs and commands that a manifest names.
fn started(p: &Project) -> Vec<String> {
    let mut out = vec![];
    let read = |f: &str| std::fs::read_to_string(p.root.join(f)).unwrap_or_default();
    if let Ok(j) = serde_json::from_str::<serde_json::Value>(&read("package.json")) {
        match &j["bin"] {
            serde_json::Value::String(s) => out.push(format!("package.json: the command runs {s}")),
            serde_json::Value::Object(o) => {
                out.extend(o.iter().filter_map(|(k, v)| Some(format!("package.json: `{k}` runs {}", v.as_str()?))))
            }
            _ => {}
        }
        for k in ["dev", "start"] {
            out.extend(j["scripts"][k].as_str().map(|s| format!("package.json: `npm run {k}` is `{s}`")));
        }
    }
    // `[project.scripts]` and what follows it, up to the next heading.
    let toml = read("pyproject.toml");
    let mut at = false;
    for l in toml.lines().map(str::trim) {
        if l.starts_with('[') {
            at = matches!(l, "[project.scripts]" | "[tool.poetry.scripts]" | "[project.gui-scripts]");
        } else if let Some((k, v)) = l.split_once('=').filter(|_| at) {
            out.push(format!("pyproject.toml: `{}` runs {}", k.trim().trim_matches('"'), v.trim().trim_matches('"')));
        }
    }
    out
}

/// Every word of every file that git has, and in how many places. Comments and texts are in it too:
/// a name that stands in one of them may be used by it.
#[derive(Default)]
struct Words {
    count: FxHashMap<Name, u32>,
    /// `"clean_%s"`, `` `on${x}` ``: how names begin that are put together while it runs.
    heads: FxHashSet<Name>,
    /// `f"{x}_handler"`: and how they end.
    tails: FxHashSet<Name>,
}

impl Words {
    /// Could this name be one that is put together?
    fn made(&self, n: &str) -> bool {
        let ends = |i: &usize| n.is_char_boundary(*i);
        (3..n.len()).filter(ends).any(|i| self.heads.contains(&name(&n[..i])))
            || (1..n.len().saturating_sub(3)).filter(ends).any(|i| self.tails.contains(&name(&n[i..])))
    }

    fn read(&mut self, t: &str) {
        let b = t.as_bytes();
        let quote = |c: Option<&u8>| matches!(c, Some(b'"' | b'\'' | b'`'));
        for w in t.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$'))).filter(|w| w.len() > 1) {
            *self.count.entry(name(w)).or_default() += 1;
            let from = w.as_ptr() as usize - t.as_ptr() as usize;
            let (before, after) = (from.checked_sub(1).and_then(|i| b.get(i)), &b[from + w.len()..]);
            if quote(before) {
                let hole = after.first() == Some(&b'{') || after.starts_with(b"%s");
                let joined = quote(after.first()) && matches!(after[1..].trim_ascii_start().first(), Some(b'+' | b'.'));
                let head = w.trim_end_matches('$');
                if head.len() > 2 && (hole || joined) {
                    self.heads.insert(name(head));
                }
            } else if quote(after.first()) {
                let tail = if before == Some(&b'%') { w.strip_prefix('s') } else { (before == Some(&b'}')).then_some(w) };
                self.tails.extend(tail.filter(|t| t.len() > 3).map(name));
            }
        }
    }

    fn and(self, o: Words) -> Words {
        let (mut a, b) = if self.count.len() > o.count.len() { (self, o) } else { (o, self) };
        b.count.into_iter().for_each(|(k, n)| *a.count.entry(k).or_default() += n);
        a.heads.extend(b.heads);
        a.tails.extend(b.tails);
        a
    }
}

fn all_words(p: &Project) -> Words {
    let walk = ignore::WalkBuilder::new(&p.root)
        .hidden(false)
        .require_git(crate::project::in_git(&p.root))
        .filter_entry(|e| !crate::project::is_noise(&e.file_name().to_string_lossy()))
        .build();
    let files: Vec<_> = walk
        .flatten()
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()) && e.metadata().is_ok_and(|m| m.len() < 3_000_000))
        .map(|e| e.into_path())
        .filter(|p| !p.to_string_lossy().ends_with("lock.json") && p.extension().is_none_or(|x| x != "lock" && x != "map" && x != "svg"))
        .collect();
    let read = |mut m: Words, f: &std::path::PathBuf| {
        if let Ok(t) = std::fs::read_to_string(f) {
            m.read(&t);
        }
        m
    };
    files.par_iter().fold(Words::default, read).reduce(Words::default, Words::and)
}

/// What nothing in the project uses, in order of how sure that is.
pub fn unused(p: &Project, within: &str, all: bool) -> String {
    let g = Graph::new(p);
    let words = all_words(p);
    let here = |f: u32| within.is_empty() || g.path(f).starts_with(within.trim_start_matches("./").trim_end_matches('/'));
    let (mut sure, mut out_there, mut only_tests): (Vec<Gid>, Vec<Gid>, Vec<Gid>) = Default::default();
    let (mut asked, mut made) = (0, 0);
    for f in (0..p.own().len() as u32).filter(|f| here(*f) && !g.is_test(*f) && !g.facts(*f).panicked && g.facts(*f).plain.is_none()) {
        let facts = g.facts(f);
        // A package without a program is there for others.
        for i in 0..facts.defs.len() as u32 {
            let d = Gid { file: f, def: i };
            let def = &facts.defs[i as usize];
            let counts = matches!(def.kind, Kind::Function | Kind::Method | Kind::Class | Kind::Component) && def.body.is_some()
                || def.kind == Kind::Class
                || matches!(def.kind, Kind::Variable | Kind::Interface | Kind::Type | Kind::Enum) && def.parent.is_none();
            // Something in a function that is a value of its own, and what the language calls by itself.
            let own = def.name.len() > 1
                && def.name.starts_with(|c: char| c.is_alphanumeric() || matches!(c, '_' | '$' | '#'))
                && !(def.name.starts_with('_') && def.name.ends_with('_'))
                && !def.name.starts_with("__")
                && def.parent.is_none_or(|p| matches!(facts.defs[p as usize].kind, Kind::Class | Kind::Namespace | Kind::Interface));
            if !counts || !own || starts(&g, d) || p.links.parts.contains_key(&d) {
                continue;
            }
            asked += 1;
            let is_use = |u: &(u32, u32)| {
                let r = g.rf(*u);
                !matches!(r.kind, RefKind::Import | RefKind::Export) && (u.0 != f || r.pos != def.name_pos && r.from != Some(i))
            };
            let used: Vec<u32> = g.uses(d).filter(is_use).map(|u| u.0).collect();
            if used.iter().any(|u| !g.is_test(*u)) {
                continue;
            }
            let tied = !g.bases(d).is_empty()
                || !g.derived(d).is_empty()
                || p.links.outward.contains(&d)
                || !g.possible(d).is_empty()
                || matches!(
                    &*def.name,
                    "constructor" | "default" | "init" | "toString" | "toJSON" | "String" | "Error" | "setUp" | "tearDown"
                );
            if tied || decorated(p, facts, &g, d) {
                continue;
            }
            if words.made(&def.name) {
                made += 1;
                continue;
            }
            if !used.is_empty() {
                only_tests.push(d);
                continue;
            }
            // The name stands nowhere else at all. Imports of it do not count as a use of it.
            let imports = g.uses(d).filter(|u| !is_use(u)).count() as u32;
            let said = words.count.get(&name(&def.name)).copied().unwrap_or(0).saturating_sub(1 + imports);
            if said == 0 {
                if def.exported && def.owner.is_none() && !facts.py { out_there.push(d) } else { sure.push(d) }
            }
        }
    }
    let mut out = String::new();
    let mut part = |head: &str, v: &mut Vec<Gid>, most: usize| {
        // What is in a class that is itself in the list goes with it.
        let there: FxHashSet<Gid> = v.iter().copied().collect();
        v.retain(|d| !g.def(*d).owner.is_some_and(|o| there.contains(&Gid { file: d.file, def: o })));
        if v.is_empty() {
            return;
        }
        let lines: u32 = v.iter().map(|d| g.def(*d).end_line + 1 - g.def(*d).line).sum();
        let _ = writeln!(out, "{head}: {}, {}", plural(v.len(), "definition"), plural(lines as usize, "line"));
        let v: Vec<String> = v.iter().map(|d| describe(&g, *d)).collect();
        list(&mut out, &v, if all { usize::MAX } else { most });
    };
    part("NOTHING USES IT, and its name stands nowhere else, not even in a text or a comment", &mut sure, 30);
    part("THE SAME, BUT IT IS EXPORTED, so code outside this project may use it", &mut out_there, 15);
    part("ONLY TESTS USE IT", &mut only_tests, 15);
    if out.is_empty() {
        out = format!("Of {}, none is without a use.\n", plural(asked, "definition"));
    } else {
        out += "Look before removing: a framework may find something by its place.\n";
    }
    if made > 0 {
        let _ = writeln!(out, "Left out: {} that a name put together while it runs may mean.", plural(made, "definition"));
    }
    out + &blind_spots(p, &[])
}

/// `@app.get("/")`, `@Component`: whoever wrote that hands it to something else.
fn decorated(p: &Project, facts: &FileFacts, g: &Graph, d: Gid) -> bool {
    let def = &facts.defs[d.def as usize];
    let Ok(text) = std::fs::read(p.root.join(g.path(d.file))) else { return false };
    let from = def.start as usize;
    let head = text.get(from..(def.name_pos as usize).max(from)).unwrap_or_default();
    let before = text.get(..from).unwrap_or_default();
    let before = String::from_utf8_lossy(&before[before.len().saturating_sub(600)..]).into_owned();
    let marked = |l: &str| {
        let l = l.trim_start();
        l.starts_with('@')
            || l.starts_with("#[") && !l.starts_with("#[allow") && !l.starts_with("#[inline")
            || l.starts_with('[') && l.ends_with(']')
    };
    String::from_utf8_lossy(head).lines().any(marked)
        || before.lines().rev().skip(usize::from(!before.ends_with('\n'))).take_while(|l| !l.trim().is_empty()).take(6).any(marked)
}
