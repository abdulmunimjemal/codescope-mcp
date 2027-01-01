//! What a change really does: the project is linked twice, as it was and as it
//! is, and the two are compared. A reference that pointed at something before and
//! points at nothing now is broken. No guessing, and nothing kept on disk.

use crate::disk::Disk;
use crate::facts::*;
use crate::git::{self, FileChange, moved};
use crate::graph::{Graph, Node, ref_name, title};
use crate::link::{Gid, Misfit, is_script};
use crate::project::{Cache, Parsed, Project, Times, build, parse_text, read, supported};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum What {
    Removed,
    Signature,
    /// The same as before, and other files can no longer import it.
    Hidden,
    Body,
    Added,
    /// The same as before, and now other files can import it.
    Shown,
}

pub struct Changed {
    pub what: What,
    /// In the current project, except for `Removed`, which is in the old one.
    pub def: Gid,
    /// Where a removed definition went, if it only moved.
    pub moved_to: Option<Gid>,
    /// For something removed: what was added in its place with nearly the same text. A guess.
    pub likely: Option<Gid>,
}

pub struct Broken {
    pub at: (u32, u32),
    /// The old definition it pointed at.
    pub was: Gid,
    /// Where that definition is now, under whatever name.
    pub now: Option<Gid>,
    /// The value is no longer typed well enough to say.
    pub unsure: bool,
    /// The reference that has to be fixed first; this one only follows from it.
    pub echo: bool,
    /// Why it is not certain, where that is known.
    pub note: &'static str,
}

/// `self.size = 1` in a method is all that is left of `size = 0` in the class.
const ONLY_SET: &str = "the class no longer declares it, only its methods still set it";
const VARIED: &str = "the class no longer has it, only some of those made from it do";

/// An untouched line that silently means something else now.
pub struct Retargeted {
    pub at: (u32, u32),
    pub was: Gid,
    pub now: Gid,
}

pub struct BadCall {
    pub at: (u32, u32),
    pub to: Gid,
    pub passes: u8,
    pub needs: (u32, Option<u32>),
    /// Python: what is wrong with it, in words.
    pub why: Option<String>,
    pub line: u32,
}

/// A value that no longer has all that is required where it goes.
pub struct Lacks {
    /// File and line.
    pub at: (u32, u32),
    pub member: Gid,
    /// Its class or type, unless it is written out there.
    pub by: Option<Gid>,
    /// It has one of that name with other parameters.
    pub differs: bool,
    /// Python: where an object of the class is made.
    pub made: Option<(u32, u32)>,
}

pub struct TestHit {
    pub file: u32,
    /// Steps from the change. 0: the test itself changed.
    pub distance: u32,
    /// Titles of the test blocks reached, nearest first.
    pub names: Vec<String>,
    /// The definition the path enters through.
    pub via: Option<Gid>,
    /// It never names what leads to the change.
    pub silent: Option<Silent>,
    /// How much its name has of what changed, of a hundred.
    pub named: usize,
    /// It was committed with what changed: how often, of how many times, and what that says.
    pub beside: Option<(usize, usize, f32)>,
    /// Only reached through things everything goes through.
    pub afar: bool,
}

/// How a test runs code without a call to it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Silent {
    /// A fixture that runs for every test beside it.
    Fixture(Gid),
    /// Loading this file runs it.
    Load(u32),
}

/// What is wrong with a changed file by itself, or with its package.
pub struct Fault {
    /// File and line.
    pub at: (u32, u32),
    pub what: String,
    pub kind: FaultKind,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FaultKind {
    Twice,
    /// More or fewer values than there is room for.
    Miscount,
    /// Overloads of which only some are exported.
    Uneven,
    /// Said to replace something that is not there.
    Stray,
    /// Private, protected or abstract, and used where that does not go.
    Closed,
    /// Used before it has a value.
    Early,
    /// C: a declaration that says something else than the definition.
    Odd,
    /// C: declared and used, and defined no more.
    Undefined,
    /// Declared or imported and not used. While work goes on this is no mistake.
    Unused,
    /// PHP: a class whose file has another name than Composer will look for.
    Misplaced,
}

/// Uses that may be of something that changed: what they are used on is not known.
pub struct Unsure {
    pub name: String,
    /// `Cart.total`, and where that is, or was.
    pub title: String,
    pub place: String,
    pub at: Vec<(u32, u32)>,
    /// PHP: a function that may be called by its name in a text.
    pub text: bool,
    /// It went away, and nothing else in the project has that name.
    pub alone: bool,
}

pub struct Check {
    /// What the working tree was compared with, in words.
    pub base: String,
    pub now: Project,
    pub old: Project,
    pub changed: Vec<Changed>,
    pub broken: Vec<Broken>,
    pub retargeted: Vec<Retargeted>,
    pub bad_calls: Vec<BadCall>,
    pub lacks: Vec<Lacks>,
    /// Imports of names a project file does not export, in changed files.
    pub bad_imports: Vec<(u32, u32)>,
    /// Edited lines that ask a fully known type for a member it does not have.
    pub no_member: Vec<((u32, u32), String)>,
    /// The same for types that also get attributes while they run.
    pub doubtful: Vec<((u32, u32), String)>,
    /// Names used without being declared or imported, and where the project has them.
    pub undeclared: Vec<Undeclared>,
    pub faults: Vec<Fault>,
    pub tests: Vec<TestHit>,
    /// Test files that load changed code without a provable call into it.
    pub loading_tests: Vec<u32>,
    /// Untyped references that share a changed member's name.
    pub unsure: Vec<Unsure>,
    /// Lines of templates that say the name of something Python code lost, by its old definition.
    pub in_templates: Vec<(Gid, Vec<(String, u32)>)>,
    /// Web addresses asked for that nothing answers any more, or never did.
    pub astray: Vec<crate::routes::Astray>,
    /// Changed files this engine cannot read.
    pub unread: Vec<String>,
    /// Changed files it could read and did not, and why.
    pub skipped: Vec<(String, &'static str)>,
    /// Files staged with other contents than those on disk, which are what was read.
    pub staged: Vec<String>,
    /// Changed files that do not parse: file, line, what is wrong. The project is
    /// linked with the version before.
    pub syntax: Vec<(String, u32, Str)>,
    pub files_changed: usize,
    /// Files that only got a new path: (before, now).
    pub moved_files: Vec<(String, String)>,
    /// Changed lines outside any definition run when these files load.
    pub top_level: Vec<u32>,
}

/// The definitions of a file, matched between before and now: by title on a line
/// that only moved, then by title in order.
fn matched(of: &FileFacts, nf: &FileFacts, hunks: &[git::Hunk]) -> Vec<(DefIx, DefIx)> {
    let key = |f: &FileFacts, i: DefIx| (title(f, i), matches!(f.defs[i as usize].kind, Kind::Interface | Kind::Type | Kind::Namespace));
    let mut new: FxHashMap<(String, bool), Vec<DefIx>> = FxHashMap::default();
    for i in 0..nf.defs.len() as u32 {
        new.entry(key(nf, i)).or_default().push(i);
    }
    let mut out = vec![];
    let mut left = vec![];
    for i in 0..of.defs.len() as u32 {
        let k = key(of, i);
        let line = moved(hunks, of.defs[i as usize].line);
        let same = new.get_mut(&k).and_then(|v| {
            let at = v.iter().position(|n| Some(nf.defs[*n as usize].line) == line)?;
            Some(v.remove(at))
        });
        match same {
            Some(n) => out.push((i, n)),
            None => left.push((i, k)),
        }
    }
    for (i, k) in left {
        if let Some(v) = new.get_mut(&k)
            && !v.is_empty()
        {
            out.push((i, v.remove(0)));
        }
    }
    out.sort_unstable();
    out
}

/// Text without comments and with whitespace collapsed, so that neither is a change.
/// In Python the indentation of a line is part of what it says.
fn squash(s: &str, py: bool) -> String {
    if !py {
        return s.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    let mut out = String::with_capacity(s.len());
    for l in s.lines().map(str::trim_end).filter(|l| !l.is_empty()) {
        out.push_str(l);
        out.push('\n');
    }
    out
}

/// The text with everything that only talks to people blanked out, in place.
fn without_comments(text: &str, f: &FileFacts) -> String {
    let mut b = text.as_bytes().to_vec();
    for &(from, to) in &f.quiet {
        for c in b.get_mut(from as usize..to as usize).into_iter().flatten().filter(|c| **c != b'\n') {
            *c = b' ';
        }
    }
    String::from_utf8(b).unwrap_or_else(|_| text.to_string())
}

/// The words of a definition with its own name blanked out.
fn words(s: &str, own: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.char_indices().peekable();
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    while let Some((i, c)) = it.next() {
        if part(c) {
            let mut end = i + c.len_utf8();
            while let Some((j, d)) = it.next_if(|(_, d)| part(*d)) {
                end = j + d.len_utf8();
            }
            out.push_str(if &s[i..end] == own { "\u{1}" } else { &s[i..end] });
            out.push(' ');
        } else if !c.is_whitespace() {
            out.push(c);
        }
    }
    out
}

/// `getDecoderPool` and `getDecoders` share a word of some length; `isBinary` and `hasRules` do not.
fn related(a: &str, b: &str) -> bool {
    let parts = |s: &str| -> Vec<String> {
        let mut out = vec![String::new()];
        let mut low = false;
        for c in s.chars() {
            if !c.is_alphanumeric() || c.is_uppercase() && low {
                out.push(String::new());
            }
            low = c.is_lowercase();
            if c.is_alphanumeric() {
                out.last_mut().expect("starts with one").extend(c.to_lowercase());
            }
        }
        out.retain(|w| w.chars().count() > 3);
        out
    };
    let (a, b) = (parts(a), parts(b));
    a.iter().any(|x| b.iter().any(|y| x.starts_with(y.as_str()) || y.starts_with(x.as_str())))
}

/// How much of two texts from `words` is the same, from 0 to 1. Too little text says nothing.
fn alike(a: &str, b: &str) -> f32 {
    let split = |s: &str| -> FxHashMap<String, i32> {
        let mut m = FxHashMap::default();
        for w in s.split_inclusive(|c: char| c == ' ' || c.is_ascii_punctuation() && !matches!(c, '_' | '$')) {
            // `x ` is a word, `x)` cannot be: words end in a space.
            *m.entry(w.to_string()).or_insert(0) += 1;
        }
        m
    };
    let (x, y) = (split(a), split(b));
    let all = x.values().sum::<i32>() + y.values().sum::<i32>();
    if all < 24 {
        return 0.0;
    }
    let both: i32 = x.iter().map(|(w, n)| *n.min(y.get(w).unwrap_or(&0))).sum();
    2.0 * both as f32 / all as f32
}

/// The identifier that starts at `pos`.
pub fn word_at(text: &str, pos: u32) -> &str {
    let s = text.get(pos as usize..).unwrap_or("");
    // `#private` starts with it; elsewhere it starts a Python comment.
    let end = s.char_indices().find(|(i, c)| !(c.is_alphanumeric() || matches!(c, '_' | '$') || *c == '#' && *i == 0));
    &s[..end.map_or(s.len(), |e| e.0)]
}

fn slice(text: &str, a: u32, b: u32) -> &str {
    text.get(a as usize..b as usize).unwrap_or("")
}

struct Pair<'a> {
    old: Option<(u32, &'a str)>,
    new: Option<(u32, &'a str)>,
    change: &'a FileChange,
}

/// Does this file, which is no source, decide what the sources mean?
fn says(p: &str) -> bool {
    let name = p.rsplit('/').next().unwrap_or(p);
    [".json", ".csproj", ".props", ".targets"].iter().any(|e| p.ends_with(e))
        || matches!(name, "go.mod" | "go.work" | "Cargo.toml" | "Cargo.lock")
        || crate::nom::depends::says(name)
        || crate::c::paths::says(name)
}

/// Can an answer change when this file does?
pub fn matters(p: &str) -> bool {
    supported(p) || says(p)
}

pub fn check(root: &Path, base: Option<&str>, cache: Option<&Cache>) -> Result<Check, String> {
    let fresh = Cache::default();
    let cache = cache.unwrap_or(&fresh);
    let root = crate::disk::canonical(root).map_err(|e| e.to_string())?;
    if !git::has_head(&root) {
        return Err(match git::toplevel(&root) {
            Some(_) => "There is no commit here yet, and `check` compares with one. Commit first (`git add -A`, `git commit`), then edit and check.\n\
                        `uses`, `show` and `tests NAME` work without a commit."
                .into(),
            None => format!(
                "{} is not in a git repository, and `check` compares with the last commit.\n`uses`, `show` and `tests NAME` work without git.",
                root.display()
            ),
        });
    }
    let (mut label, mut commit) = match base {
        Some(b) => (b.to_string(), git::base(&root, b)?),
        None => ("the last commit".to_string(), "HEAD".to_string()),
    };
    let (read_now, changes, staged) = std::thread::scope(|s| {
        let staged = s.spawn(|| if base.is_none() { git::staged(&root) } else { vec![] });
        let c = s.spawn(|| {
            let mut c = git::changes(&root, &commit)?;
            // A clean tree on a branch: the change is the branch.
            if c.is_empty()
                && base.is_none()
                && let Some((point, name)) = git::branch_point(&root)
            {
                c = git::changes(&root, &point)?;
                label = format!("{name}, where this branch started");
                commit = point;
            }
            Ok::<_, String>(c)
        });
        let mut times = Times::default();
        let (files, left) = read(&root, Some(cache), &mut times);
        (((files, left), times), c.join().expect("git thread"), staged.join().expect("git thread"))
    });
    let mut changes = changes?;
    let ((mut files, left), times) = read_now;
    crate::project::trace("changes known");

    // The project's folder as it was, for what is looked up there and not in the sources.
    let mut was: FxHashMap<std::path::PathBuf, Option<Vec<u8>>> = FxHashMap::default();
    // C includes files of any name: `config.h.in`, `ops.def`.
    let c = files.iter().any(|f| f.facts.c.is_some());
    let included = |p: &str| c && !supported(p) && !is_binary(p);
    let configs: Vec<&str> = changes.iter().filter_map(|c| c.old.as_deref()).filter(|p| says(p) || included(p)).collect();
    let texts = git::show(&root, &commit, &configs)?;
    for c in &changes {
        was.extend(c.new.as_deref().map(|p| (root.join(p), None)));
    }
    for c in &changes {
        was.extend(c.old.as_deref().map(|p| (root.join(p), Some(vec![]))));
    }
    was.extend(configs.iter().zip(texts).map(|(p, t)| (root.join(p), t.map(String::into_bytes))));
    let was = Disk::with(was);

    let mut unread: Vec<String> = vec![];
    let configured = changes.iter().any(|c| [&c.old, &c.new].into_iter().flatten().any(|p| says(p)));
    changes.retain(|c| {
        let p = c.new.as_deref().or(c.old.as_deref()).unwrap_or("");
        let ours = supported(p);
        if !ours && !p.is_empty() {
            unread.push(p.to_string());
        }
        ours
    });
    // A file the project scan leaves out (ignored, generated, too big) is left out here too.
    let known: FxHashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
    let mut skipped: Vec<(String, &'static str)> = vec![];
    changes.retain(|c| {
        let Some(p) = c.new.as_deref().filter(|p| !known.contains(p)) else { return true };
        skipped.push((p.to_string(), crate::project::why_not(&root, p)));
        false
    });

    // Nothing here can have broken anything, so nothing has to be worked out.
    if changes.is_empty() && !configured {
        files.clear();
    }

    let old_paths: Vec<&str> = changes.iter().filter_map(|c| c.old.as_deref()).collect();
    let old_texts: FxHashMap<&str, String> =
        old_paths.iter().zip(git::show(&root, &commit, &old_paths)?).filter_map(|(p, t)| Some((*p, t?))).collect();
    let new_texts: FxHashMap<&str, String> = changes
        .iter()
        .filter_map(|c| c.new.as_deref())
        .map(|p| (p, std::fs::read(root.join(p)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()))
        .collect();

    // Half an edit says nothing about the rest of the project: a file that does not
    // parse any more counts as it was until it does.
    let mut syntax = vec![];
    let set_aside = |c: &FileChange| {
        let Some(f) = c.new.as_deref().and_then(|p| files.iter_mut().find(|f| f.path == p)) else { return false };
        let Some((line, what)) = f.facts.first_error.clone() else { return false };
        let was = c.old.as_deref().and_then(|p| Some(parse_text(&f.path, old_texts.get(p)?)));
        // In C a macro may have the brace that is missing: then it was so before.
        if f.facts.c.is_some() && was.as_ref().is_some_and(|w| w.facts.parse_errors > 0) {
            return false;
        }
        syntax.push((f.path.clone(), line, what));
        let Some(was) = was else { return false };
        if was.facts.parse_errors > 0 {
            // Rust is read by our own parser: what it could not read before may well be fine.
            if f.facts.rust.is_some() {
                syntax.pop();
            }
            return false;
        }
        f.facts = was.facts;
        true
    };
    let aside: Vec<bool> = changes.iter().map(set_aside).collect();

    // The project as it was: every unchanged file is shared with the current one.
    let changed_now: FxHashSet<&str> = changes.iter().filter_map(|c| c.new.as_deref()).collect();
    let mut old_files: Vec<Parsed> = files.iter().filter(|f| !changed_now.contains(f.path.as_str())).cloned().collect();
    let before: Vec<Parsed> = old_texts.iter().map(|(p, t)| parse_text(p, t)).collect();
    cache.prepare(&root, files.iter().chain(&before));
    old_files.extend(before);
    old_files.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let big = files.len() > 2000;

    let one = || build(&root, files, left, times, cache, &Disk::default());
    let two = || build(&root, old_files, Default::default(), Times::default(), cache, &was);
    // Each of them keeps every core busy on a big project; at once they only take more memory.
    let (now, old) = if big { (one(), two()) } else { rayon::join(one, two) };
    let ix = |p: &Project| -> FxHashMap<String, u32> { p.own().iter().enumerate().map(|(i, f)| (f.path.clone(), i as u32)).collect() };
    let (now_ix, old_ix) = (ix(&now), ix(&old));
    let pairs: Vec<Pair> = changes
        .iter()
        .zip(&aside)
        .filter(|(_, aside)| !**aside)
        .map(|(c, _)| Pair {
            old: c.old.as_deref().and_then(|p| Some((*old_ix.get(p)?, old_texts.get(p)?.as_str()))),
            new: c.new.as_deref().and_then(|p| Some((*now_ix.get(p)?, new_texts.get(p)?.as_str()))),
            change: c,
        })
        .collect();

    let (g, og) = rayon::join(|| Graph::new(&now), || Graph::new(&old));
    crate::project::trace("graphs");
    let (mut changed, survives, top_level, dropped) = compare(&g, &og, &pairs);
    let mut bad_calls = bad_calls(&g, &og, &changed, &pairs);
    let mut lacks = lacks(&g, &og, &pairs, &now_ix);
    let (mut broken, mut retargeted) = broken(&g, &og, &pairs, &now_ix, &survives, &changed, &bad_calls, &dropped);
    settle(&g, &og, &changed, &mut broken);
    settle_c(&g, &og, &pairs, &mut broken);
    // Of a name alone nothing is certain.
    for b in broken.iter_mut().filter(|b| og.facts(b.was.file).plain.is_some()) {
        (b.unsure, b.echo, b.note) = (true, false, "found by name only");
    }
    retargeted.retain(|r| g.facts(r.at.0).plain.is_none());
    let far = elsewhere(&g, &og, &root, &pairs, &old_ix);
    let more = far.iter().map(|(o, n, text, change)| Pair { old: Some((*o, text)), new: Some((*n, text)), change });
    let every: Vec<Pair> = pairs.iter().map(|p| Pair { ..*p }).chain(more).collect();
    let (no_member, undeclared) = invented(&g, &og, &every, &broken);
    let doubtful = no_members(&g, &og, &every, &broken, |l| &l.doubtful);
    drop(every);
    prune(&g, &og, &mut changed);
    crate::project::trace("compared");
    let bad_imports = bad_imports(&g, &og, &pairs, &broken);
    let faults = faults(&g, Some(&og), &pairs);
    let (mut tests, loading_tests) = tests_to_run(&g, &og, &changed, &broken, &top_level);
    let touched: Vec<&str> = changes.iter().filter_map(|c| c.old.as_deref()).filter(|p| !crate::extract::is_test_path(p)).collect();
    if !tests.is_empty() || !loading_tests.is_empty() || !changed.is_empty() {
        by_history(&g, &mut tests, &touched);
    }
    crate::project::trace("tests");
    let mut unsure: Vec<Unsure> = changed
        .iter()
        .filter(|c| c.what != What::Added)
        .filter_map(|c| {
            // For something removed, only what the current code still says matters.
            let at: Vec<(u32, u32)> = if c.what == What::Removed {
                let mut at = if og.possible(c.def).is_empty() { vec![] } else { g.possible_named((&og, c.def)) };
                at.extend(on_outsiders(&g, &og, c.def));
                at.sort_unstable();
                at.dedup();
                at
            } else {
                g.possible(c.def).to_vec()
            };
            // Those that are told of already need no second line.
            let at: Vec<(u32, u32)> = at.into_iter().filter(|u| !broken.iter().any(|b| b.at == *u)).collect();
            let graph = if c.what == What::Removed { &og } else { &g };
            let (name, title, place) = (&graph.def(c.def).name, graph.title(c.def), graph.at(c.def));
            (!at.is_empty()).then_some(Unsure {
                name: name.to_string(),
                title,
                place,
                at,
                text: graph.by_text(c.def),
                alone: c.what == What::Removed,
            })
        })
        .collect();
    keys_gone(&g, &og, &pairs, &mut unsure);
    let gone = never_made(&g, unsure.iter().filter(|u| u.alone).map(|u| u.name.clone()).collect(), true);
    unsure.iter_mut().for_each(|u| u.alone &= gone.contains(&u.name));
    unsure.sort_by_key(|u| !u.alone);
    let in_templates = in_templates(&g, &og, &changed);
    let text = |t: Option<&(u32, &str)>| t.map_or("", |t| t.1).to_string();
    let web = pairs.iter().any(|p| {
        let path = p.change.new.as_deref().or(p.change.old.as_deref()).unwrap_or("");
        let moved = p.change.old != p.change.new && p.change.old.is_some();
        crate::routes::differs(path, &text(p.old.as_ref()), &text(p.new.as_ref())) || moved && crate::routes::by_its_place(path)
    });
    let astray = if web { crate::routes::astray((&old, &og), (&now, &g), &old_texts) } else { vec![] };
    let files_changed = changes.len();
    let moved_files = changes.iter().filter_map(|c| Some((c.old.clone()?, c.new.clone()?))).filter(|(a, b)| a != b).collect();
    drop(pairs);
    // Lines of a file that counts as it was are not the lines on disk.
    let as_was: FxHashSet<u32> =
        changes.iter().zip(&aside).filter(|(_, a)| **a).filter_map(|(c, _)| now_ix.get(c.new.as_deref()?).copied()).collect();
    if !as_was.is_empty() {
        let shown = |f: u32| !as_was.contains(&f);
        broken.retain(|b| shown(b.at.0));
        retargeted.retain(|r| shown(r.at.0));
        bad_calls.retain(|b| shown(b.at.0));
        lacks.retain(|l| shown(l.at.0));
    }
    Ok(Check {
        base: label,
        changed,
        broken,
        retargeted,
        bad_calls,
        lacks,
        bad_imports,
        no_member,
        doubtful,
        undeclared,
        faults,
        tests,
        loading_tests,
        unsure,
        in_templates,
        astray,
        unread,
        skipped,
        staged: staged.into_iter().filter(|p| supported(p)).collect(),
        syntax,
        files_changed,
        moved_files,
        top_level,
        now,
        old,
    })
}

/// Python: what Django and Jinja templates say of names that are gone. `{{ check.status }}`
/// does not tell what `check` is, so these are doubts and no facts.
fn in_templates(g: &Graph, og: &Graph, changed: &[Changed]) -> Vec<(Gid, Vec<(String, u32)>)> {
    let gone: Vec<(Gid, &str, bool)> = changed
        .iter()
        .filter(|c| c.what == What::Removed && og.facts(c.def.file).py && !og.is_test(c.def.file))
        .filter(|c| c.moved_to.is_none_or(|n| g.def(n).name != og.def(c.def).name))
        .filter_map(|c| {
            let d = og.def(c.def);
            let member = d.owner.is_some() && matches!(d.kind, Kind::Method | Kind::Property);
            // A tag or a filter for templates.
            let tag = d.kind == Kind::Function && d.parent.is_none() && og.path(c.def.file).contains("templatetags/");
            (member || tag).then_some((c.def, &*d.name, member))
        })
        // Templates cannot say those.
        .filter(|(_, n, _)| !n.starts_with('_'))
        .collect();
    if gone.is_empty() {
        return vec![];
    }
    let mut out: Vec<(Gid, Vec<(String, u32)>)> = gone.iter().map(|x| (x.0, vec![])).collect();
    let (tx, rx) = std::sync::mpsc::channel();
    let walk = ignore::WalkBuilder::new(&g.p.root)
        .hidden(false)
        .require_git(false)
        .filter_entry(|e| !crate::project::is_noise(&e.file_name().to_string_lossy()))
        .build_parallel();
    walk.run(|| {
        let (tx, gone) = (tx.clone(), &gone);
        Box::new(move |e| {
            let Ok(e) = e else { return ignore::WalkState::Continue };
            const KINDS: [&str; 8] = ["html", "htm", "txt", "xml", "jinja", "jinja2", "j2", "djhtml"];
            if !e.path().extension().and_then(|x| x.to_str()).is_some_and(|x| KINDS.contains(&x))
                || !e.file_type().is_some_and(|t| t.is_file())
                || e.metadata().is_ok_and(|m| m.len() > 2_000_000)
            {
                return ignore::WalkState::Continue;
            }
            let Ok(text) = std::fs::read_to_string(e.path()) else { return ignore::WalkState::Continue };
            for (i, (_, name, member)) in gone.iter().enumerate() {
                for line in template_lines(&text, name, *member) {
                    let path = e.path().strip_prefix(&g.p.root).unwrap_or(e.path()).to_string_lossy().replace('\\', "/");
                    let _ = tx.send((i, path, line));
                }
            }
            ignore::WalkState::Continue
        })
    });
    drop(tx);
    for (i, path, line) in rx {
        out[i].1.push((path, line));
    }
    out.iter_mut().for_each(|o| o.1.sort_unstable());
    out.retain(|o| !o.1.is_empty());
    out
}

/// Lines where a template asks something for its member `name`, `{{ x.name }}` or
/// `{% if x.name %}`; or, if it is no member, uses it as a tag or a filter.
fn template_lines(text: &str, name: &str, member: bool) -> Vec<u32> {
    let mut out: Vec<u32> = vec![];
    for (at, _) in text.match_indices(name) {
        let (before, after) = (&text[..at], &text[at + name.len()..]);
        let part = |c: char| c.is_alphanumeric() || c == '_';
        if before.ends_with(part) || after.starts_with(part) {
            continue;
        }
        // The last mark before it opens an expression.
        let open = [before.rfind("{{"), before.rfind("{%")].into_iter().flatten().max();
        let Some(open) = open.filter(|o| !before[*o..].contains("}}") && !before[*o..].contains("%}")) else { continue };
        let said = &before[open + 2..];
        let fits = match member {
            true => said.ends_with('.') && said[..said.len() - 1].ends_with(|c| part(c) || c == ')' || c == ']'),
            false => said.trim_end().ends_with('|') || before[open..].starts_with("{%") && said.trim_start_matches('-').trim().is_empty(),
        };
        // `{% url 'checks.name' %}` is a text.
        let quoted = ['"', '\''].iter().any(|q| said.matches(*q).count() % 2 == 1);
        if fits && !quoted {
            out.push(1 + before.matches('\n').count() as u32);
        }
    }
    out.dedup();
    out
}

/// Old definition -> the same definition now.
type Survives = FxHashMap<Gid, Gid>;

/// Python: does the class itself give this member, and not a method of it?
fn declares(f: &FileFacts, d: DefIx) -> bool {
    let me = &f.defs[d as usize];
    // `x: int` alone gives it no value.
    me.kind == Kind::Property
        && me.body.is_some()
        && me.owner.is_some()
        && !f.defs.iter().any(|m| m.kind == Kind::Method && m.owner == me.owner && m.start <= me.name_pos && me.name_pos < m.end)
}

/// Python: does every object have this member from the start?
fn set_at_first(f: &FileFacts, d: DefIx) -> bool {
    let me = &f.defs[d as usize];
    let lines = || std::iter::once(me.line).chain(me.more_lines.iter().copied());
    f.defs.iter().any(|m| {
        matches!(&*m.name, "__init__" | "__new__" | "__post_init__" | "setUp" | "setUpClass" | "setup_method" | "asyncSetUp")
            && m.owner == me.owner
            && lines().any(|l| m.line <= l && l <= m.end_line)
    })
}

/// What stands behind the word at `pos`, up to the end of its line.
fn line_of(g: &Graph, f: u32, pos: u32) -> Option<String> {
    let text = std::fs::read_to_string(g.p.root.join(g.path(f))).ok()?;
    let rest = text.get(pos as usize..)?;
    Some(rest[word_at(rest, 0).len()..].lines().next()?.trim_start().to_string())
}

/// Old definition in a class -> what methods still set under that name.
type Dropped = FxHashMap<Gid, Gid>;

fn compare(g: &Graph, og: &Graph, pairs: &[Pair]) -> (Vec<Changed>, Survives, Vec<u32>, Dropped) {
    let mut dropped = Dropped::default();
    let mut out: Vec<Changed> = vec![];
    let mut survives = Survives::default();
    let mut top_level = vec![];
    for p in pairs {
        let old = p.old.map(|(f, t)| (f, without_comments(t, og.facts(f)), og.facts(f)));
        let new = p.new.map(|(f, t)| (f, without_comments(t, g.facts(f)), g.facts(f)));
        let mut pairs: Vec<(DefIx, DefIx)> = vec![];
        if let (Some((of, ot, off)), Some((nf, nt, nff))) = (&old, &new) {
            let py = nff.py;
            let trivial = squash(ot, py) == squash(nt, py);
            pairs = matched(off, nff, &p.change.hunks);
            pairs.retain(|&(od, nd)| {
                let gone =
                    py && declares(off, od) && !declares(nff, nd) && nff.defs[nd as usize].kind == Kind::Property && !set_at_first(nff, nd);
                if gone {
                    dropped.insert(Gid { file: *of, def: od }, Gid { file: *nf, def: nd });
                }
                !gone
            });
            for &(od, nd) in &pairs {
                survives.insert(Gid { file: *of, def: od }, Gid { file: *nf, def: nd });
                if trivial {
                    continue;
                }
                if nff.is_part(nd) {
                    continue;
                }
                let (a, b) = (&off.defs[od as usize], &nff.defs[nd as usize]);
                let sig = |t: &str, d: &Def| squash(slice(t, d.start, d.body.unwrap_or(d.end)), py);
                let body = |t: &str, d: &Def| d.body.map(|b| squash(slice(t, b, d.end), py));
                let what = if sig(ot, a) != sig(nt, b) {
                    What::Signature
                } else if body(ot, a) != body(nt, b) {
                    What::Body
                } else if nff.is_script() && a.owner.is_none() && a.exported != b.exported {
                    if a.exported { What::Hidden } else { What::Shown }
                } else {
                    continue;
                };
                out.push(Changed { what, def: Gid { file: *nf, def: nd }, moved_to: None, likely: None });
            }
            if !trivial && top_level_changed(p.change, off, nff, ot, nt) {
                top_level.push(*nf);
            }
        }
        let (was, is): (FxHashSet<DefIx>, FxHashSet<DefIx>) = pairs.iter().copied().unzip();
        for (side, known, what) in [(&old, was, What::Removed), (&new, is, What::Added)] {
            let Some((f, _, facts)) = side else { continue };
            let left = |d: u32| what == What::Added && dropped.values().any(|g| *g == Gid { file: *f, def: d });
            for def in (0..facts.defs.len() as u32).filter(|d| !known.contains(d) && !facts.is_part(*d) && !left(*d)) {
                out.push(Changed { what, def: Gid { file: *f, def }, moved_to: None, likely: None });
            }
        }
    }
    // Removed here and added there under the same name is a move; added with the
    // same text under another name is a rename.
    let mut added: Vec<Gid> = out.iter().filter(|c| c.what == What::Added).map(|c| c.def).collect();
    let old_text: FxHashMap<u32, &str> = pairs.iter().filter_map(|p| p.old).collect();
    let new_text: FxHashMap<u32, &str> = pairs.iter().filter_map(|p| p.new).collect();
    let bare = |t: &str, d: &Def| words(slice(t, d.start, d.end), &d.name);
    for c in out.iter_mut().filter(|c| c.what == What::Removed) {
        let d = og.def(c.def);
        let same_file = |a: &Gid| {
            og.path(c.def.file) == g.path(a.file)
                || pairs.iter().any(|p| p.old.map(|o| o.0) == Some(c.def.file) && p.new.map(|n| n.0) == Some(a.file))
        };
        let mut by_name = added.iter().filter(|a| {
            let n = g.def(**a);
            n.name == d.name && n.kind == d.kind && !same_file(a)
        });
        let to = match (by_name.next(), by_name.next()) {
            (Some(a), None) => Some(*a),
            _ => {
                let owner = |f: &FileFacts, d: &Def| d.owner.map(|o| f.defs[o as usize].name.clone());
                let text = bare(old_text.get(&c.def.file).copied().unwrap_or(""), d);
                let mut alike = added.iter().filter(|a| {
                    let n = g.def(**a);
                    same_file(a)
                        && n.kind == d.kind
                        && owner(g.facts(a.file), n) == owner(og.facts(c.def.file), d)
                        && bare(new_text.get(&a.file).copied().unwrap_or(""), n) == text
                });
                match (alike.next(), alike.next()) {
                    (Some(a), None) => Some(*a),
                    _ => None,
                }
            }
        };
        if let Some(a) = to {
            c.moved_to = Some(a);
            added.retain(|x| *x != a);
        }
    }
    // Renamed and edited at once: the one added beside it that reads nearly the same.
    let mut near: Vec<(f32, usize, Gid)> = vec![];
    for (i, c) in out.iter().enumerate().filter(|(_, c)| c.what == What::Removed && c.moved_to.is_none()) {
        let d = og.def(c.def);
        let owner = |f: &FileFacts, d: &Def| d.owner.map(|o| f.defs[o as usize].name.clone());
        let text = bare(old_text.get(&c.def.file).copied().unwrap_or(""), d);
        for a in &added {
            let n = g.def(*a);
            let beside = pairs.iter().any(|p| p.old.map(|o| o.0) == Some(c.def.file) && p.new.map(|n| n.0) == Some(a.file));
            if beside && n.kind == d.kind && owner(g.facts(a.file), n) == owner(og.facts(c.def.file), d) {
                let by = alike(&text, &bare(new_text.get(&a.file).copied().unwrap_or(""), n));
                near.push((by, i, *a));
            }
        }
    }
    let clear = |x: &(f32, usize, Gid)| near.iter().all(|y| (x.1, x.2) == (y.1, y.2) || x.1 != y.1 && x.2 != y.2 || y.0 + 0.15 < x.0);
    // Names with nothing in common need more proof.
    let enough = |x: &(f32, usize, Gid)| if related(&og.def(out[x.1].def).name, &g.def(x.2).name) { 0.7 } else { 0.85 };
    let likely: Vec<(usize, Gid)> = near.iter().filter(|x| x.0 >= enough(x) && clear(x)).map(|x| (x.1, x.2)).collect();
    for (i, a) in likely {
        out[i].likely = Some(a);
    }
    let gone_to: FxHashSet<Gid> = out.iter().filter_map(|c| c.moved_to).collect();
    out.retain(|c| c.what != What::Added || !gone_to.contains(&c.def));
    let path = |c: &Changed| {
        if c.what == What::Removed { og.at(c.def) } else { g.at(c.def) }
    };
    out.sort_by_cached_key(|c| (c.what, path(c)));
    (out, survives, top_level, dropped)
}

/// Keep the level a person would name: a function, not the helpers inside it; a
/// method, not the class around it.
fn prune(g: &Graph, og: &Graph, out: &mut Vec<Changed>) {
    let side = |c: &Changed| c.what == What::Removed;
    let set: FxHashMap<(bool, Gid), What> = out.iter().map(|c| ((side(c), c.def), c.what)).collect();
    let mut drop: FxHashSet<(bool, Gid)> = FxHashSet::default();
    for c in out.iter() {
        let graph = if side(c) { og } else { g };
        let facts = graph.facts(c.def.file);
        let mut at = facts.defs[c.def.def as usize].parent;
        while let Some(p) = at {
            let up = Gid { file: c.def.file, def: p };
            let kind = facts.defs[p as usize].kind;
            if let Some(w) = set.get(&(side(c), up)) {
                let inside = matches!(kind, Kind::Function | Kind::Method | Kind::Test);
                if inside || *w == c.what && matches!(w, What::Added | What::Removed) {
                    drop.insert((side(c), c.def));
                } else if *w == What::Body || matches!(kind, Kind::Interface | Kind::Type | Kind::Enum) {
                    // The member says it more precisely.
                    drop.insert((side(c), up));
                }
            }
            at = facts.defs[p as usize].parent;
        }
        // Declared inside a function that did not itself change its name: noise.
        let d = graph.def(c.def);
        if matches!(c.what, What::Added | What::Removed)
            && d.parent.is_some_and(|p| matches!(facts.defs[p as usize].kind, Kind::Function | Kind::Method | Kind::Test))
        {
            drop.insert((side(c), c.def));
        }
    }
    // C: a function is named once, not again where a header declares it.
    for c in out.iter() {
        let graph = if side(c) { og } else { g };
        if graph.facts(c.def.file).c.is_some()
            && let Some(to) = graph.p.links.parts.get(&c.def)
            && set.contains_key(&(side(c), *to))
        {
            drop.insert((side(c), c.def));
        }
    }
    out.retain(|c| !drop.contains(&(side(c), c.def)));
}

fn lines(t: &str) -> Vec<&str> {
    t.lines().collect()
}

/// Did code outside every definition change? Imports do not count.
fn top_level_changed(c: &FileChange, of: &FileFacts, nf: &FileFacts, ot: &str, nt: &str) -> bool {
    let loose = |f: &FileFacts, text: &[&str], at: u32, n: u32| {
        (at..at + n).any(|l| {
            let s = text.get(l as usize - 1).map_or("", |s| s.trim());
            let plain = s.is_empty()
                || s.starts_with("import ")
                || s.starts_with("export {")
                || s.starts_with("export *")
                || s.starts_with('}')
                || s.starts_with("from ");
            !plain
                && !f.defs.iter().any(|d| d.line <= l && l <= d.end_line)
                && f.refs.iter().any(|r| r.line == l && !matches!(r.kind, RefKind::Import | RefKind::Export))
        })
    };
    let (o, n) = (lines(ot), lines(nt));
    c.hunks.iter().any(|h| loose(of, &o, h.old, h.old_len) || loose(nf, &n, h.new, h.new_len))
}

#[allow(clippy::too_many_arguments)]
fn broken(
    g: &Graph,
    og: &Graph,
    pairs: &[Pair],
    now_ix: &FxHashMap<String, u32>,
    survives: &Survives,
    changed: &[Changed],
    bad_calls: &[BadCall],
    dropped: &Dropped,
) -> (Vec<Broken>, Vec<Retargeted>) {
    let by_old: FxHashMap<u32, &Pair> = pairs.iter().filter_map(|p| Some((p.old?.0, p))).collect();
    let misfit: FxHashSet<(u32, u32)> = bad_calls.iter().map(|b| b.at).collect();
    let moved_to: FxHashMap<Gid, Gid> = changed.iter().filter_map(|c| Some((c.def, c.moved_to?))).collect();
    // Files that did not change, by their number before: their number now.
    let kept: Vec<Option<u32>> =
        (0..og.p.own().len() as u32).map(|f| now_ix.get(og.path(f)).copied().filter(|_| !by_old.contains_key(&f))).collect();
    // The same definition in the current project.
    let today = |d: Gid| -> Option<Gid> {
        match kept[d.file as usize] {
            Some(file) => Some(Gid { file, def: d.def }),
            None if by_old.contains_key(&d.file) => survives.get(&d).or_else(|| moved_to.get(&d)).copied(),
            None => None,
        }
    };
    let by_line = |facts: &FileFacts| -> FxHashMap<u32, Vec<u32>> {
        let mut m: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        for (i, r) in facts.refs.iter().enumerate() {
            m.entry(r.line).or_default().push(i as u32);
        }
        for v in m.values_mut() {
            v.sort_by_key(|i| facts.refs[*i as usize].pos);
        }
        m
    };
    let mut old_lines: FxHashMap<u32, FxHashMap<u32, Vec<u32>>> = FxHashMap::default();
    let mut new_lines: FxHashMap<u32, FxHashMap<u32, Vec<u32>>> = FxHashMap::default();
    let mut out: Vec<Broken> = vec![];
    let mut other: Vec<Retargeted> = vec![];
    let mut seen: FxHashSet<(u32, u32)> = FxHashSet::default();
    // Most files mean exactly what they meant.
    let same = |of: u32| {
        let Some(nf) = kept[of as usize] else { return false };
        let (was, is) = (og.targets_of(of), g.targets_of(nf));
        was.len() == is.len()
            && was.iter().zip(is).all(|(a, b)| {
                let steady = |f: u32| kept[f as usize].is_some() || og.facts(f).built == g.facts(b.2.file).built;
                a.1 == b.1 && today(a.2) == Some(b.2) && steady(a.2.file)
            })
    };
    let same: Vec<bool> = {
        use rayon::prelude::*;
        (0..og.p.own().len() as u32).into_par_iter().map(same).collect()
    };
    for e in og.p.links.edges.iter().filter(|e| !same[e.file as usize]) {
        let (of, or) = (e.file, e.rf);
        let facts = og.facts(of);
        let (nf, nr) = match by_old.get(&of) {
            None => {
                let Some(&nf) = now_ix.get(og.path(of)) else {
                    continue;
                };
                (nf, or)
            }
            // The same place on the same line, if the line was not touched.
            Some(p) => {
                let (Some((nf, text)), Some((_, was))) = (p.new, p.old) else { continue };
                let r = &facts.refs[or as usize];
                let Some(line) = moved(&p.change.hunks, r.line) else {
                    continue;
                };
                let olds = old_lines.entry(of).or_insert_with(|| by_line(facts));
                // Not by order: a name declared elsewhere may be one more reference now.
                let column = |text: &str, pos: u32| pos as usize - text[..pos as usize].rfind('\n').map_or(0, |n| n + 1);
                let at = column(was, r.pos);
                let Some(nth) = olds[&r.line].iter().filter(|i| facts.refs[**i as usize].pos == r.pos).position(|i| *i == or) else {
                    continue;
                };
                let news = new_lines.entry(nf).or_insert_with(|| by_line(g.facts(nf)));
                let refs = &g.facts(nf).refs;
                let Some(&nr) = news.get(&line).and_then(|v| v.iter().filter(|i| column(text, refs[**i as usize].pos) == at).nth(nth))
                else {
                    continue;
                };
                (nf, nr)
            }
        };
        let now = today(e.to);
        let r = g.rf((nf, nr));
        if g.facts(nf).excused.contains(&r.line) {
            continue;
        }
        if let Some(first) = g.targets(nf, nr).next() {
            if let Some(left) = dropped.get(&e.to) {
                // A field that a query or the class itself is asked for has to be declared.
                let sure = g.p.links.asked.binary_search(&(nf, nr)).is_ok();
                let sets = || line_of(g, nf, r.pos).is_some_and(|rest| rest.starts_with('=') && !rest.starts_with("=="));
                if g.targets(nf, nr).all(|t| t == *left) && (sure || !sets()) && seen.insert((nf, nr)) {
                    out.push(Broken {
                        at: (nf, nr),
                        was: e.to,
                        now: moved_to.get(&e.to).copied(),
                        unsure: !sure,
                        echo: false,
                        note: ONLY_SET,
                    });
                }
                continue;
            }
            // It only means something else if every old meaning is still there and none is meant.
            let member = |d: Gid| g.def(d).owner.is_some();
            // One half of a union lost it.
            if now.is_none_or(|n| g.def(n).name != og.def(e.to).name) && g.is_partial((nf, nr)) && !og.is_partial((of, or)) {
                if seen.insert((nf, nr)) {
                    out.push(Broken { at: (nf, nr), was: e.to, now, unsure: false, echo: false, note: "" });
                }
                continue;
            }
            let was: Vec<Gid> = og.targets(of, or).filter_map(today).collect();
            // What is left is only for other systems.
            let built = |g: &Graph, d: Gid| g.facts(d.file).built;
            if g.facts(nf).built && built(og, e.to) && !g.targets(nf, nr).any(|t| built(g, t)) {
                if seen.insert((nf, nr)) {
                    out.push(Broken { at: (nf, nr), was: e.to, now, unsure: false, echo: false, note: "" });
                }
                continue;
            }
            if r.kind != RefKind::Key
                && r.kind != RefKind::Type
                && was.len() == og.targets(of, or).count()
                && !g.targets(nf, nr).any(|t| was.contains(&t) || was.iter().any(|w| g.def(*w).name != g.def(t).name))
                && (!member(first) || g.def(first).kind == Kind::Method)
                // One that does not fit means nothing.
                && !(misfit.contains(&(nf, nr)) && g.path(nf).ends_with(".cs"))
                // C: a declaration, and now its definition.
                && !(g.facts(nf).c.is_some() && og.def(e.to).kind == g.def(first).kind && (og.p.links.parts.contains_key(&e.to) || g.p.links.parts.len() != og.p.links.parts.len()))
                && seen.insert((nf, nr))
            {
                other.push(Retargeted { at: (nf, nr), was: e.to, now: first });
            }
            continue;
        }
        if !seen.insert((nf, nr)) || misfit.contains(&(nf, nr)) {
            continue;
        }
        let kept = now.is_some_and(|n| g.def(n).name == og.def(e.to).name);
        let unsure = match lost(g, (nf, nr), &og.def(e.to).name) {
            // By name it means another one, or several, now.
            _ if og.facts(e.to.file).plain.is_some() && kept => continue,
            _ if og.facts(e.to.file).plain.is_some() => true,
            Lost::No => continue,
            // It is there as before, and what it is asked of is something else now, by an edit in this very file.
            Lost::Maybe if kept && by_old.contains_key(&of) && now.is_some_and(|n| g.def(n).owner.is_some()) => continue,
            Lost::Maybe | Lost::Varies => true,
            Lost::Yes => false,
        };
        if r.kind == RefKind::Key && kept && unsure {
            // The member is still there; what the object is for changed.
            continue;
        }
        let note = if unsure && g.p.links.varied.binary_search(&(nf, nr)).is_ok() { VARIED } else { "" };
        out.push(Broken { at: (nf, nr), was: e.to, now, unsure, echo: false, note });
    }
    out.sort_by_key(|b| (b.unsure, b.was, b.at.0, g.rf(b.at).pos));
    out.dedup_by(|a, b| a.at.0 == b.at.0 && g.rf(a.at).line == g.rf(b.at).line && a.was == b.was);

    // A use after a broken import, or an import of a broken re-export, is fixed by fixing that.
    let edge = |b: &Broken| matches!(g.rf(b.at).kind, RefKind::Import | RefKind::Export);
    let imports: FxHashSet<(u32, Gid)> = out.iter().filter(|b| g.rf(b.at).kind == RefKind::Import).map(|b| (b.at.0, b.was)).collect();
    let exports: FxHashSet<(u32, Gid)> = out.iter().filter(|b| g.rf(b.at).kind == RefKind::Export).map(|b| (b.at.0, b.was)).collect();
    for b in &mut out {
        b.echo = if edge(b) {
            let from = match g.rf(b.at).target {
                Target::Spec(s) => g.p.files[b.at.0 as usize].dests.get(&g.facts(b.at.0).spec_refs[s as usize].0),
                _ => None,
            };
            matches!(from, Some(crate::link::Dest::File(d)) if *d != b.at.0 && exports.contains(&(*d, b.was)))
                || g.rf(b.at).kind == RefKind::Export && imports.contains(&(b.at.0, b.was))
        } else {
            imports.contains(&(b.at.0, b.was))
        };
    }
    // Where an import is broken, everything after it is in doubt for that reason.
    let hurt: FxHashSet<u32> = out.iter().filter(|b| !b.unsure && edge(b)).map(|b| b.at.0).collect();
    out.retain(|b| !b.unsure || !hurt.contains(&b.at.0));
    let imported: FxHashSet<(u32, Gid)> =
        other.iter().filter(|b| matches!(g.rf(b.at).kind, RefKind::Import | RefKind::Export)).map(|b| (b.at.0, b.was)).collect();
    other.retain(|b| matches!(g.rf(b.at).kind, RefKind::Import | RefKind::Export) || !imported.contains(&(b.at.0, b.was)));
    other.sort_by_key(|b| (b.was, b.at.0, g.rf(b.at).pos));
    other.dedup_by(|a, b| a.at.0 == b.at.0 && g.rf(a.at).line == g.rf(b.at).line && a.was == b.was);
    (out, other)
}

/// A member went away while what it belonged to stayed, and nothing in the project has
/// that name now: then uses that pointed at it are broken, whatever is known of their type.
fn settle(g: &Graph, og: &Graph, changed: &[Changed], broken: &mut [Broken]) {
    let gone: FxHashSet<Gid> = changed.iter().filter(|c| c.what == What::Removed).map(|c| c.def).collect();
    let stays = |d: Gid| {
        let owner = og.def(d).owner.map(|o| &og.facts(d.file).defs[o as usize].name);
        let file = g.p.own().iter().find(|f| f.path == og.path(d.file));
        file.is_some_and(|f| owner.is_none_or(|o| f.facts.defs.iter().any(|d| d.name == *o)))
    };
    let member = |b: &Broken| matches!(g.rf(b.at).target, Target::Ex(e) if matches!(g.facts(b.at.0).exs[e as usize], Ex::Member(..)));
    let may = |b: &Broken| b.unsure && gone.contains(&b.was) && member(b) && stays(b.was);
    let words = never_made(g, broken.iter().filter(|b| may(b)).map(|b| og.def(b.was).name.to_string()).collect(), true);
    for b in broken.iter_mut().filter(|b| words.contains(&*og.def(b.was).name)) {
        b.unsure &= !may(b);
    }
}

/// The same for C and C++: what a name stood for went away, and nothing took its place. Not
/// where the edit brings in headers that are not known: it may be of those from now on.
fn settle_c(g: &Graph, og: &Graph, pairs: &[Pair], broken: &mut [Broken]) {
    let c = |b: &Broken| g.facts(b.at.0).c.is_some() && og.facts(b.was.file).c.is_some();
    if !broken.iter().any(|b| b.unsure && c(b)) {
        return;
    }
    let strange = |g: &Graph, f: u32| -> FxHashSet<String> {
        let of = g.facts(f).c.iter().flat_map(|c| &c.includes);
        of.map(|i| i.path.to_string()).filter(|p| !crate::c::libc::is_known(p) && !crate::c::libc::is_cpp(p)).collect()
    };
    let new = pairs.iter().filter_map(|p| Some((p.old.map(|o| o.0), p.new?.0)));
    let ours = |p: &str| g.p.own().iter().any(|f| f.path.ends_with(p.trim_start_matches(['.', '/'])));
    if new.into_iter().any(|(o, n)| strange(g, n).difference(&o.map(|o| strange(og, o)).unwrap_or_default()).any(|p| !ours(p))) {
        return;
    }
    for b in broken.iter_mut().filter(|b| b.unsure && c(b)) {
        let word = &og.def(b.was).name;
        // Or nothing by that name is new, and there is less of it.
        let n = name(word);
        let count = |g: &Graph, f: u32| g.facts(f).c.iter().flat_map(|c| &c.decls).filter(|d| d.name == n).count();
        let all = pairs.iter().map(|p| (p.old.map_or(0, |o| count(og, o.0)), p.new.map_or(0, |n| count(g, n.0))));
        let less = all.clone().all(|(old, new)| new <= old) && all.clone().any(|(old, new)| new < old);
        b.unsure = !less && crate::c::is_said(g.p.own().iter().filter_map(|f| f.facts.c.as_deref()), word);
    }
}

enum Lost {
    Yes,
    Maybe,
    /// The class lacks it, and some of those made from it do not.
    Varies,
    No,
}

/// A reference no longer points into the project. Is that wrong, or does it now
/// mean something from outside, or can nobody tell?
fn lost(g: &Graph, at: (u32, u32), word: &str) -> Lost {
    let (f, facts, r) = (at.0, g.facts(at.0), g.rf(at));
    let nowhere = |s: &Str| g.p.is_nowhere(f, s);
    let sym = |s: SymIx| match &facts.syms[s as usize].src {
        SymSrc::Import(spec, _) if nowhere(spec) => Lost::Yes,
        SymSrc::Import(spec, ImportName::Named(n)) if g.p.is_missing(f, &(spec.clone(), *n)) => Lost::Yes,
        SymSrc::Import(spec, ImportName::Sub(n, _)) if g.p.is_missing(f, &(spec.clone(), *n)) => Lost::Yes,
        SymSrc::Import(spec, ImportName::Default) if g.p.is_missing(f, &(spec.clone(), name("default"))) => Lost::Yes,
        _ => Lost::No,
    };
    let member = || {
        if g.p.links.absent.binary_search(&at).is_ok() {
            Lost::Yes
        } else if g.p.links.undeclared.binary_search(&at).is_ok() || g.p.links.alone.binary_search(&at).is_ok() {
            // An object with nothing else in it was of that type until now.
            Lost::Yes
        } else if g.p.links.varied.binary_search(&at).is_ok() {
            Lost::Varies
        } else if g.p.links.inherited.binary_search(&at).is_ok() {
            // The class had it; its base from outside is unlikely to.
            if facts.rust.is_some() && may_grow(g, word) { Lost::Maybe } else { Lost::Yes }
        } else if g.is_possible(at.0, at.1) || r.kind == RefKind::Key {
            Lost::Maybe
        } else {
            Lost::No
        }
    };
    let global = || {
        if may_be_undeclared(g, f, r, word) {
            Lost::Yes
        } else if facts.is_script() && g.find_exported(word).is_some() {
            // It means the platform's `Option` now, and ours is still there.
            Lost::Maybe
        } else {
            Lost::No
        }
    };
    match r.target {
        Target::Spec(s) => match nowhere(&facts.spec_refs[s as usize].0) || g.p.is_missing(f, &facts.spec_refs[s as usize]) {
            true => Lost::Yes,
            false => Lost::No,
        },
        Target::Ex(e) => match facts.exs[e as usize] {
            Ex::Sym(s) => sym(s),
            Ex::Global(_) => global(),
            // `ForeignKey("api.Check")`: no such class any more.
            Ex::Called(..) => Lost::Yes,
            _ => member(),
        },
        Target::Ty(t) => match facts.tys[t as usize] {
            Ty::Sym(s, _) => sym(s),
            Ty::Global(..) | Ty::GoName(..) => global(),
            _ => member(),
        },
        _ => member(),
    }
}

/// Signatures of a definition, or of a class's constructor.
pub fn signatures<'p>(g: &Graph<'p>, d: Gid) -> Vec<&'p Func> {
    let facts = g.facts(d.file);
    let def = g.def(d);
    let of = |def: &'p Def| -> Vec<&'p Func> {
        if !def.funcs.is_empty() {
            return def.funcs.iter().map(|f| &facts.funcs[*f as usize]).collect();
        }
        match def.init.map(|e| &facts.exs[e as usize]) {
            Some(Ex::Fn(f)) => vec![&facts.funcs[*f as usize]],
            _ => vec![],
        }
    };
    if def.kind == Kind::Class {
        let ctor = name("constructor");
        return def
            .shape
            .and_then(|s| facts.shapes[s as usize].members.iter().find(|m| m.name == ctor))
            .and_then(|m| m.def)
            .map_or(vec![], |c| of(&facts.defs[c as usize]));
    }
    of(def)
}

type Takes = (u32, Option<u32>);

/// A call that passes a number of arguments no signature takes.
fn misfit(g: &Graph, u: (u32, u32)) -> Option<(Gid, u8, Takes)> {
    // `localStorage` in the browser, else an object of ours.
    if g.rf(u).argc.is_none() || g.p.links.mixed.binary_search(&u).is_ok() {
        return None;
    }
    let mut t = g.targets(u.0, u.1);
    match (t.next(), t.next()) {
        (Some(to), None) => refuses(g, u, to),
        (Some(_), Some(_)) if g.p.links.either.binary_search(&u).is_ok() => g.targets(u.0, u.1).find_map(|to| refuses(g, u, to)),
        _ => None,
    }
}

/// `to` does not take the number of arguments that the call `u` passes.
fn refuses(g: &Graph, u: (u32, u32), to: Gid) -> Option<(Gid, u8, Takes)> {
    let r = g.rf(u);
    let n = r.argc?;
    let d = g.def(to);
    // JavaScript lets a call leave arguments out, and `<Component/>` is another kind of call.
    if is_script(g.path(to.file))
        || is_script(g.path(u.0))
        || g.facts(u.0).unchecked
        || r.kind == RefKind::Jsx
        || d.ty.is_some() && d.funcs.is_empty()
    {
        return None;
    }
    let facts = g.facts(to.file);
    let as_member = d
        .owner
        .and_then(|o| facts.defs[o as usize].shape)
        .and_then(|s| facts.shapes[s as usize].members.iter().find(|m| m.def == Some(to.def)));
    // The type decides, not the function given; a getter is not what is called.
    if as_member
        .is_some_and(|m| m.accessor || m.ty.is_some() && d.funcs.len() < 2 && d.kind == Kind::Property || m.ty.is_some() && m.ex.is_some())
    {
        return None;
    }
    // `this` in an object literal is whatever the object is given to.
    let exs = &g.facts(u.0).exs;
    if let Target::Ex(e) = r.target
        && let Ex::Member(o, _) = exs[e as usize]
        && matches!(exs[o as usize], Ex::This(ThisCtx::Shape(_)))
    {
        return None;
    }
    let sigs = signatures(g, to);
    if sigs.is_empty() || sigs.iter().any(|s| n as u32 >= s.required && (s.rest || n as usize <= s.params.len())) {
        return None;
    }
    // `mutate(variables: T)` takes nothing when `T` is `void`.
    let generic = |t: TyId| matches!(facts.tys[t as usize], Ty::Sym(s, _) if matches!(facts.syms[s as usize].src, SymSrc::TypeParam(..)));
    if sigs.iter().any(|s| s.params.get(n as usize).is_some_and(|p| p.1.is_some_and(generic))) {
        return None;
    }
    if g.facts(u.0).excused.iter().any(|l| (r.line..r.line + 8).contains(l)) {
        return None;
    }
    let min = sigs.iter().map(|s| s.required).min().unwrap_or(0);
    let max = if sigs.iter().any(|s| s.rest) { None } else { sigs.iter().map(|s| s.params.len() as u32).max() };
    Some((to, n, (min, max)))
}

/// Calls that do not fit: on lines the change wrote, and of functions it changed.
fn bad_calls(g: &Graph, og: &Graph, changed: &[Changed], pairs: &[Pair]) -> Vec<BadCall> {
    let mut at: Vec<(u32, u32)> = vec![];
    for c in changed.iter().filter(|c| c.what == What::Signature) {
        let to = match (&*g.def(c.def).name, g.def(c.def).owner) {
            ("constructor", Some(o)) => Gid { file: c.def.file, def: o },
            _ => c.def,
        };
        at.extend(g.uses(to));
    }
    for p in pairs {
        let Some((f, _)) = p.new else { continue };
        let refs = g.facts(f).refs.iter().enumerate();
        at.extend(refs.filter(|(_, r)| r.argc.is_some() && fresh(p.change, r.line)).map(|(i, _)| (f, i as u32)));
    }
    at.sort_unstable();
    at.dedup();
    // Called like that before, and it worked: something here is not understood.
    let mut usual: FxHashMap<Gid, bool> = FxHashMap::default();
    let mut odd = |to: Gid| {
        *usual.entry(to).or_insert_with(|| {
            let t = title(g.facts(to.file), to.def);
            let same = og.p.own().iter().position(|f| f.path == g.path(to.file)).map(|f| f as u32);
            same.is_some_and(|f| {
                let d = (0..og.facts(f).defs.len() as u32).find(|d| title(og.facts(f), *d) == t);
                d.is_some_and(|def| og.uses(Gid { file: f, def }).any(|u| misfit(og, u).is_some()))
            })
        })
    };
    let mut out: Vec<BadCall> = at
        .into_iter()
        .filter_map(|u| misfit(g, u).map(|(to, passes, needs)| BadCall { at: u, to, passes, needs, why: None, line: g.rf(u).line }))
        .filter(|b| !odd(b.to))
        .collect();
    // Go counts what a call passes in two ways, and one of them has the number already.
    let told: FxHashSet<((u32, u32), Gid)> = out.iter().map(|b| (b.at, b.to)).collect();
    out.extend(python_calls(g, og, pairs).into_iter().filter(|b| !told.contains(&(b.at, b.to))));
    out.sort_by_key(|b| (b.at.0, g.rf(b.at).line));
    out
}

/// Python calls that do not fit now and did before, or are new.
fn python_calls(g: &Graph, og: &Graph, pairs: &[Pair]) -> Vec<BadCall> {
    if g.p.links.misfits.is_empty() && g.p.links.doubts.is_empty() {
        return vec![];
    }
    let old_ix: FxHashMap<&str, u32> = og.p.own().iter().enumerate().map(|(i, f)| (f.path.as_str(), i as u32)).collect();
    let by_old: FxHashMap<u32, &Pair> = pairs.iter().filter_map(|p| Some((p.old?.0, p))).collect();
    let now_ix: FxHashMap<&str, u32> = g.p.own().iter().enumerate().map(|(i, f)| (f.path.as_str(), i as u32)).collect();
    let mut before: FxHashSet<(u32, u32, String)> = FxHashSet::default();
    let mut often: FxHashMap<String, (usize, usize)> = FxHashMap::default();
    let php = |m: &&Misfit| og.facts(m.at.0).php.is_some();
    for m in og.p.links.misfits.iter().chain(og.p.links.doubts.iter().filter(php)) {
        let line = m.line.unwrap_or(og.rf(m.at).line);
        let now = match by_old.get(&m.at.0) {
            Some(p) => p.new.and_then(|n| Some((n.0, moved(&p.change.hunks, line)?))),
            None => now_ix.get(og.path(m.at.0)).map(|n| (*n, line)),
        };
        let t = og.title(m.to);
        if let Some((f, l)) = now {
            before.insert((f, l, t.clone()));
        }
        often.entry(t).or_insert_with(|| (0, og.uses(m.to).count())).0 += 1;
    }
    // C#: something from a package might take it, but until now it was ours that did.
    let was_ours = |m: &&Misfit| {
        let line = g.rf(m.at).line;
        let olds = match pairs.iter().find(|p| p.new.is_some_and(|n| n.0 == m.at.0)) {
            Some(p) => p.old.map(|o| o.0),
            None => old_ix.get(g.path(m.at.0)).copied(),
        };
        let Some(of) = olds else { return false };
        let same = |r: &Ref| nom_word(r).is_some() && nom_word(r) == nom_word(g.rf(m.at));
        let at = pairs.iter().find(|p| p.new.is_some_and(|n| n.0 == m.at.0));
        // PHP: that something of a library was meant before is not written down.
        let php = g.facts(m.at.0).php.is_some();
        let theirs = php && m.to.file as usize >= g.p.own().len();
        // Nor what a line was that is written anew.
        let anew = php && at.is_some_and(|p| fresh(p.change, line));
        og.facts(of).refs.iter().enumerate().any(|(i, r)| {
            let there = at.map_or(Some(r.line), |p| moved(&p.change.hunks, r.line));
            same(r)
                && (there == Some(line) || anew && there.is_none())
                && (theirs || og.targets(of, i as u32).any(|t| og.title(t) == g.title(m.to)))
        })
    };
    let ours = g.p.links.misfits.iter().chain(g.p.links.doubts.iter().filter(was_ours)).filter(|m| {
        let (line, t) = (m.line.unwrap_or(g.rf(m.at).line), g.title(m.to));
        // One odd call may be a test of the error; many mean something here is not understood.
        !before.contains(&(m.at.0, line, t.clone()))
            && often.get(&t).is_none_or(|(odd, all)| odd * 4 <= *all)
            && (!g.facts(m.at.0).excused.contains(&line) || g.facts(m.at.0).beside.contains(&line))
    });
    ours.map(|m| {
        let line = m.line.unwrap_or(g.rf(m.at).line);
        BadCall { at: m.at, to: m.to, passes: 0, needs: (0, None), why: Some(m.why.clone()), line }
    })
    .collect()
}

fn lacking<'g>(g: &'g Graph) -> impl Iterator<Item = &'g crate::link::Lack> + 'g {
    g.p.links.lacking.iter().filter(|l| !g.facts(l.file).excused.iter().any(|x| (l.line..l.line + 8).contains(x)))
}

/// Objects that lack a required member now and did not before.
fn lacks(g: &Graph, og: &Graph, pairs: &[Pair], now_ix: &FxHashMap<String, u32>) -> Vec<Lacks> {
    let by_old: FxHashMap<u32, &Pair> = pairs.iter().filter_map(|p| Some((p.old?.0, p))).collect();
    let mut before: FxHashSet<((u32, u32), String)> = FxHashSet::default();
    // A pair of types that did not seem to fit before either: something here is not understood.
    let mut usual: FxHashSet<(String, Option<String>)> = FxHashSet::default();
    let pair = |g: &Graph, l: &crate::link::Lack| {
        let owner = g.def(l.member).owner.map_or(l.member, |def| Gid { file: l.member.file, def });
        (g.title(owner), l.by.map(|b| g.title(b)))
    };
    for l in lacking(og) {
        let &crate::link::Lack { file: f, line, member: d, .. } = l;
        let now = match by_old.get(&f) {
            Some(p) => p.new.and_then(|n| Some((n.0, moved(&p.change.hunks, line)?))),
            None => now_ix.get(og.path(f)).map(|n| (*n, line)),
        };
        let t = og.title(d);
        if let Some(n) = now {
            before.insert((n, t.clone()));
        }
        usual.insert(pair(og, l));
    }
    let mut out: Vec<Lacks> = lacking(g)
        .filter(|l| {
            let t = g.title(l.member);
            !usual.contains(&pair(g, l)) && !before.contains(&((l.file, l.line), t))
        })
        .chain(unfinished(g, og, &by_old, now_ix))
        .map(|l| Lacks { at: (l.file, l.line), member: l.member, by: l.by, differs: l.differs, made: l.made })
        .collect();
    out.sort_by_key(|l| (l.at, l.member));
    out.dedup_by_key(|l| (l.at, l.member));
    out
}

/// Python: `make().area()`, where something from outside gives the object and `area`, which is
/// gone, was a name that only this project had. It may well have been one of ours.
fn on_outsiders(g: &Graph, og: &Graph, d: Gid) -> Vec<(u32, u32)> {
    let was = og.def(d);
    if !og.facts(d.file).py || was.owner.is_none() || was.name.starts_with("__") {
        return vec![];
    }
    let any = |g: &Graph| g.p.files.iter().filter(|f| f.facts.py).flat_map(|f| &f.facts.defs).filter(|x| x.name == was.name).count();
    if any(og) != 1 || any(g) > 0 {
        return vec![];
    }
    let n = name(&was.name);
    let mut out = vec![];
    for (f, file) in g.p.own().iter().enumerate().filter(|(_, f)| f.facts.py) {
        let exs = &file.facts.exs;
        for (i, r) in file.facts.refs.iter().enumerate() {
            let Target::Ex(e) = r.target else { continue };
            let Ex::Member(on, m) = exs[e as usize] else { continue };
            // What a module or a class from outside has is not ours.
            let known = matches!(exs[on as usize], Ex::Sym(s) if matches!(file.facts.syms[s as usize].src, SymSrc::Import(..)));
            if m == n && !known && g.targets(f as u32, i as u32).next().is_none() {
                out.push((f as u32, i as u32));
            }
        }
    }
    out
}

/// Python: classes at the end of their line that had all that was asked of them, and so were
/// meant to be used, and now lack something.
fn unfinished<'g>(g: &'g Graph, og: &Graph, by_old: &FxHashMap<u32, &Pair>, now_ix: &FxHashMap<String, u32>) -> Vec<&'g crate::link::Lack> {
    if g.p.links.unmade.is_empty() {
        return vec![];
    }
    let now = |f: u32| match by_old.get(&f) {
        Some(p) => p.new.map(|n| n.0),
        None => now_ix.get(og.path(f)).copied(),
    };
    let whole: FxHashSet<(u32, String)> = og.p.links.complete.iter().filter_map(|c| Some((now(c.file)?, og.title(*c)))).collect();
    // Each test may have its own `class Fake(Base)`, and some of them were never whole.
    let key = |g: &Graph, l: &crate::link::Lack, file: u32| Some((file, g.title(l.by?), g.title(l.member)));
    let never: FxHashSet<(u32, String, String)> = og.p.links.unmade.iter().filter_map(|l| key(og, l, now(l.file)?)).collect();
    let new = |l: &&crate::link::Lack| key(g, l, l.file).is_some_and(|k| !never.contains(&k));
    g.p.links.unmade.iter().filter(|l| l.by.is_some_and(|c| whole.contains(&(c.file, g.title(c))))).filter(new).collect()
}

/// The name a reference looks up outside the file, when nothing declares it.
/// Is this the bare name of something no file declares?
pub fn is_global(g: &Graph, at: (u32, u32)) -> bool {
    global(g.facts(at.0), g.rf(at)).is_some()
}

fn global(f: &FileFacts, r: &Ref) -> Option<Name> {
    match r.target {
        Target::Ex(e) => match f.exs[e as usize] {
            Ex::Global(n) => Some(n),
            _ => None,
        },
        Target::Ty(t) => match f.tys[t as usize] {
            Ty::Global(n, _) | Ty::GoName(n, false, _) if !f.go || !matches!(f.tys[t as usize], Ty::Global(..)) => Some(n),
            _ => None,
        },
        _ => None,
    }
}

/// Is this a file where something that cannot be found is a mistake? Not in plain JavaScript.
fn strict(g: &Graph, f: u32) -> bool {
    !g.facts(f).is_script() || !g.facts(f).unchecked && !is_script(g.path(f))
}

/// Plain JavaScript that is a module: nothing but the language, the platform and
/// what the project says of itself gives it names.
fn plain(g: &Graph, f: u32) -> bool {
    let x = g.facts(f);
    let module = x.is_module || !x.exports.is_empty() || !x.spec_refs.is_empty();
    x.is_script() && !x.unchecked && is_script(g.path(f)) && module && x.component.is_none()
}

/// `router({ byId: .. })`, `create((set) => ({ add: .. }))`: keys of objects handed to something
/// from outside, which gives them back in a way of its own. Those that went away and are still read.
fn keys_gone(g: &Graph, og: &Graph, pairs: &[Pair], unsure: &mut Vec<Unsure>) {
    for p in pairs {
        let Some((o, text)) = p.old.filter(|o| og.facts(o.0).is_script()) else { continue };
        let facts = og.facts(o);
        // Settings are plain values, and what reads those is not here.
        let says = |e: ExId| !matches!(facts.exs[e as usize], Ex::Prim | Ex::Num | Ex::Nil | Ex::Sum | Ex::Str | Ex::Lit(_) | Ex::Unknown);
        let keys = |f: &FileFacts, all: bool| -> FxHashSet<Name> {
            let own = f.shapes.iter().filter(|s| s.owner.is_none()).flat_map(|s| &s.members);
            own.filter(|m| all || m.def.is_none() && m.ex.is_some_and(says)).map(|m| m.name).collect()
        };
        let mut gone = keys(facts, false);
        if let Some((n, _)) = p.new {
            let still = keys(g.facts(n), true);
            gone.retain(|k| !still.contains(k));
        }
        if gone.is_empty() {
            continue;
        }
        let went = |l: u32| p.new.is_none() || p.change.hunks.iter().any(|h| h.old <= l && l < h.old + h.old_len);
        for (i, line) in text.lines().enumerate().filter(|(i, _)| went(*i as u32 + 1)) {
            for word in line.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$'))).filter(|w| !w.is_empty()) {
                if !gone.remove(&crate::facts::name(word)) || unsure.iter().any(|u| u.name == word) {
                    continue;
                }
                // `(e) => e.currentTarget` is the browser's, whatever went away here.
                let known = include_str!("tslib.txt").split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == word);
                let (mut at, l) = (if known { vec![] } else { g.possible_word(word) }, i as u32 + 1);
                at.extend(read_through(g, crate::facts::name(word)));
                let around = |d: &&Def| d.line <= l && l <= d.end_line;
                let of = facts.defs.iter().filter(around).min_by_key(|d| d.end_line - d.line);
                let title = of.map_or(word.to_string(), |d| format!("{word} of {}", d.name));
                if !at.is_empty() {
                    unsure.push(Unsure { name: word.into(), title, place: format!("{}:{l}", og.path(o)), at, text: false, alone: true });
                }
            }
        }
    }
}

/// Reads of a member called `n` on what something from outside made of something of ours:
/// `trpc.user.byId`, where `trpc` is ours and what `createTRPCReact<AppRouter>()` gave.
fn read_through(g: &Graph, n: Name) -> Vec<(u32, u32)> {
    let mut out = vec![];
    for (f, file) in g.p.own().iter().enumerate().filter(|(_, f)| f.facts.is_script()) {
        let facts = &file.facts;
        let ours = |mut e: ExId| {
            loop {
                match &facts.exs[e as usize] {
                    Ex::Member(o, _) | Ex::Index(o) | Ex::Call(o, ..) | Ex::Await(o) => e = *o,
                    Ex::Sym(s) => {
                        return match &facts.syms[*s as usize].src {
                            SymSrc::Import(spec, _) => matches!(file.dests.get(spec), Some(crate::link::Dest::File(_))),
                            SymSrc::Init(_) => true,
                            _ => false,
                        };
                    }
                    _ => return false,
                }
            }
        };
        for (i, r) in facts.refs.iter().enumerate() {
            let at = (f as u32, i as u32);
            if let Target::Ex(e) = r.target
                && let Ex::Member(o, name) = facts.exs[e as usize]
                && name == n
                && ours(o)
                && g.targets(at.0, at.1).next().is_none()
                && !g.is_possible(at.0, at.1)
            {
                out.push(at);
            }
        }
    }
    out
}

/// Plain JavaScript can be given a member or a global from anywhere, in ways that cannot
/// be followed. Of `words`, those that nothing in the project writes, lists or names as text.
/// `members`: they stand after a dot.
fn never_made(g: &Graph, mut words: FxHashSet<String>, members: bool) -> FxHashSet<String> {
    let given = |file: &crate::link::File, text: &str, word: &str| {
        let setting = file.path.rsplit('/').next().is_some_and(|n| n.contains(".config.") || n.contains("eslint"));
        text.match_indices(word).any(|(at, _)| {
            let (before, after) = (&text[..at], &text[at + word.len()..]);
            let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
            if before.ends_with(part) || after.starts_with(part) {
                return false;
            }
            let after = after.trim_start();
            let set = after.starts_with('=') && !after.starts_with("==") && !after.starts_with("=>")
                || ["+=", "-=", "||=", "&&=", "??=", "++", "--"].iter().any(|o| after.starts_with(o));
            let owner = before.trim_end().strip_suffix('.');
            if members {
                // `from "./user"` names a file.
                return set || owner.is_none() && !before.ends_with('/');
            }
            let line = &before[before.rfind('\n').map_or(0, |n| n + 1)..];
            let of = |o: &str| ["global", "globalThis", "window", "self", "root"].iter().any(|w| o.ends_with(w));
            setting
                || set && owner.is_none_or(of)
                || owner.is_some_and(of)
                || before.trim_end().ends_with("typeof")
                || line.contains("/*") && line.contains("global")
                || line.contains("defineProperty")
        })
    };
    for file in g.p.own().iter().filter(|f| members || f.facts.is_script()) {
        if words.is_empty() {
            break;
        }
        if let Ok(text) = std::fs::read_to_string(g.p.root.join(file.path.split('#').next().unwrap_or(""))) {
            words.retain(|w| !given(file, &text, w));
        }
    }
    words
}

fn may_be_undeclared(g: &Graph, f: u32, r: &Ref, word: &str) -> bool {
    if g.facts(f).go {
        return crate::link::go_undeclared(&g.p.files, f, r) && !crate::golang::is_builtin(word);
    }
    if g.facts(f).py {
        // `_` is often installed as the translation function.
        return !is_python(word) && word != "_" && crate::link::closed(&g.p.files, f, 0);
    }
    // `const` of `as const` stands where a type would.
    !is_builtin(word) && word != "const"
}

/// C: in a branch that is perhaps never built.
fn is_soft(g: &Graph, at: (u32, u32)) -> bool {
    g.facts(at.0).c.as_ref().is_some_and(|c| c.refs[at.1 as usize].soft)
}

/// Everything this engine would object to if the whole project were new. In a
/// project that compiles, each of these is a mistake of the engine.
pub fn audit(p: &Project) -> Vec<String> {
    let g = Graph::new(p);
    let mut out = vec![];
    let ok = |f: u32, l: u32| strict(&g, f) && !g.facts(f).excused.contains(&l);
    let all: Vec<FileChange> = p.own().iter().map(|f| FileChange { old: None, new: Some(f.path.clone()), hunks: vec![] }).collect();
    let new: Vec<Pair> = all.iter().enumerate().map(|(i, change)| Pair { old: None, new: Some((i as u32, "")), change }).collect();
    for f in p.own().iter().filter(|f| f.facts.rust.is_some()) {
        out.extend(f.facts.first_error.iter().map(|(line, what)| format!("syntax    {}:{line} {what}", f.path)));
    }
    out.extend(faults(&g, None, &new).iter().map(|f| format!("fault     {}:{} {}", g.path(f.at.0), f.at.1, f.what)));
    for m in &p.links.misfits {
        let r = g.rf(m.at);
        // In a branch that is perhaps never built, nobody would have noticed.
        if ok(m.at.0, r.line) && !is_soft(&g, m.at) {
            out.push(format!("arguments {}:{} {}: {}", g.path(m.at.0), m.line.unwrap_or(r.line), g.title(m.to), m.why));
        }
    }
    for (f, file) in p.own().iter().enumerate().filter(|(_, f)| f.facts.is_script()) {
        let f = f as u32;
        let what = |r: &Ref| if let Target::Spec(s) = r.target { file.facts.spec_refs.get(s as usize) } else { None };
        for (i, r) in file.facts.refs.iter().enumerate() {
            if let Some(w) = what(r)
                && !file.facts.excused.contains(&r.line)
                && g.targets(f, i as u32).next().is_none()
                && p.is_missing(f, w)
            {
                out.push(format!("import    {}:{} from {}", file.path, r.line, w.0));
            }
        }
    }
    for (f, file) in p.own().iter().enumerate().filter(|(_, f)| f.facts.py || f.facts.go) {
        let f = f as u32;
        let text = std::fs::read_to_string(p.root.join(&file.path)).unwrap_or_default();
        for (i, r) in file.facts.refs.iter().enumerate() {
            let word = word_at(&text, r.pos);
            if ok(f, r.line)
                && global(&file.facts, r).is_some()
                && g.targets(f, i as u32).next().is_none()
                && may_be_undeclared(&g, f, r, word)
            {
                out.push(format!("name      {}:{} {word}", file.path, r.line));
            }
            if let Target::Spec(s) = r.target
                && ok(f, r.line)
                && g.targets(f, i as u32).next().is_none()
                && p.is_missing(f, &file.facts.spec_refs[s as usize])
            {
                out.push(format!("import    {}:{} {word}", file.path, r.line));
            }
        }
    }
    for &u in p.links.undeclared.iter().filter(|u| !is_soft(&g, **u)) {
        let text = std::fs::read_to_string(p.root.join(g.path(u.0))).unwrap_or_default();
        out.push(format!("name      {}:{} {}", g.path(u.0), g.rf(u).line, word_at(&text, g.rf(u).pos)));
    }
    for &u in p.links.absent.iter().filter(|u| !is_soft(&g, **u)) {
        let r = g.rf(u);
        if ok(u.0, r.line) {
            let text = std::fs::read_to_string(p.root.join(g.path(u.0))).unwrap_or_default();
            out.push(format!("member    {}:{} {}", g.path(u.0), r.line, word_at(&text, r.pos)));
        }
    }
    // Plain JavaScript, as if each file were the only new one.
    let texts = |f: u32| std::fs::read_to_string(p.root.join(g.path(f))).unwrap_or_default();
    let named = |us: Vec<(u32, u32)>, members: bool| {
        let us: Vec<_> = us.into_iter().map(|u| (u, word_at(&texts(u.0), g.rf(u).pos).to_string())).collect();
        let sure = never_made(&g, us.iter().map(|u| u.1.clone()).collect(), members);
        us.into_iter().filter(move |u| sure.contains(&u.1))
    };
    let absent = p.links.absent.iter().copied().filter(|u| plain(&g, u.0) && !g.facts(u.0).excused.contains(&g.rf(*u).line)).collect();
    out.extend(named(absent, true).map(|(u, w)| format!("member    {}:{} {w}", g.path(u.0), g.rf(u).line)));
    let mut free: FxHashMap<Name, Vec<(u32, u32)>> = FxHashMap::default();
    for (f, file) in p.own().iter().enumerate().filter(|(_, f)| f.facts.is_script()) {
        for (i, r) in file.facts.refs.iter().enumerate() {
            if let Some(n) = global(&file.facts, r).filter(|_| g.targets(f as u32, i as u32).next().is_none()) {
                free.entry(n).or_default().push((f as u32, i as u32));
            }
        }
    }
    let lone = free.into_values().filter(|us| us.iter().all(|u| u.0 == us[0].0) && plain(&g, us[0].0)).flatten();
    let lone = lone.filter(|u| may_be_undeclared(&g, u.0, g.rf(*u), word_at(&texts(u.0), g.rf(*u).pos))).collect();
    out.extend(named(lone, false).map(|(u, w)| format!("name      {}:{} {w}", g.path(u.0), g.rf(u).line)));
    for &u in &p.links.partial {
        let r = g.rf(u);
        if ok(u.0, r.line) && !p.links.absent.contains(&u) {
            let text = std::fs::read_to_string(p.root.join(g.path(u.0))).unwrap_or_default();
            out.push(format!("half      {}:{} {}", g.path(u.0), r.line, word_at(&text, r.pos)));
        }
    }
    for ((f, r), d) in p.links.closed.iter().filter(|(at, _)| ok(at.0, g.rf(*at).line)) {
        out.push(format!("closed    {}:{} {}", g.path(*f), g.rf((*f, *r)).line, g.title(*d)));
    }
    for (f, file) in p.own().iter().enumerate() {
        out.extend(file.facts.early.iter().filter(|e| ok(f as u32, e.0)).map(|(l, w)| format!("early     {}:{l} {w}", g.path(f as u32))));
    }
    out.extend(lacking(&g).map(|l| {
        format!("lacks     {}:{} {} by {}", g.path(l.file), l.line, g.title(l.member), l.by.map_or(String::new(), |b| g.title(b)))
    }));
    for (f, file) in p.own().iter().enumerate() {
        for i in 0..file.facts.refs.len() as u32 {
            if let Some((to, n, needs)) = misfit(&g, (f as u32, i)) {
                out.push(format!(
                    "arguments {}:{} {} passes {n} needs {needs:?}",
                    file.path,
                    file.facts.refs[i as usize].line,
                    g.title(to)
                ));
            }
        }
    }
    out
}

fn bad_imports(g: &Graph, og: &Graph, pairs: &[Pair], broken: &[Broken]) -> Vec<(u32, u32)> {
    let known: FxHashSet<(u32, u32)> = broken.iter().map(|b| b.at).collect();
    let mut out = vec![];
    for p in pairs {
        let Some((f, _)) = p.new else { continue };
        for (i, r) in g.facts(f).refs.iter().enumerate() {
            let Target::Spec(s) = r.target else { continue };
            let what = &g.facts(f).spec_refs[s as usize];
            // It was already so before the change.
            let before = |o: u32| og.facts(o).spec_refs.iter().any(|w| w == what) && og.p.is_missing(o, what);
            if g.targets(f, i as u32).next().is_none()
                && !g.facts(f).excused.contains(&r.line)
                && g.p.is_missing(f, what)
                && !known.contains(&(f, i as u32))
                && !p.old.is_some_and(|o| before(o.0))
            {
                out.push((f, i as u32));
            }
        }
    }
    // Files nobody touched, whose module went away.
    let touched: FxHashSet<u32> = pairs.iter().filter_map(|p| Some(p.new?.0)).collect();
    let old_ix: FxHashMap<&str, u32> = og.p.own().iter().enumerate().map(|(i, f)| (f.path.as_str(), i as u32)).collect();
    for (f, file) in g.p.own().iter().enumerate().filter(|(f, _)| !touched.contains(&(*f as u32))) {
        for (i, r) in file.facts.refs.iter().enumerate() {
            let Target::Spec(s) = r.target else { continue };
            let what = &file.facts.spec_refs[s as usize];
            let Some(o) = old_ix.get(file.path.as_str()) else { continue };
            // `from .compat import quote`, where `compat` passed on something from outside.
            let gone = || {
                // A module that was as absent before: `is_missing` would start git to say so twice.
                let absent = |file: &crate::link::File| matches!(file.dests.get(&what.0), Some(crate::link::Dest::Missing));
                what.1 != WHOLE
                    && !(absent(file) && absent(&og.p.files[*o as usize]))
                    && g.targets(f as u32, i as u32).next().is_none()
                    && !g.facts(f as u32).excused.contains(&r.line)
                    && g.p.is_missing(f as u32, what)
                    && !og.p.is_missing(*o, what)
            };
            if what.1 == WHOLE
                && matches!(og.p.files[*o as usize].dests.get(&what.0), Some(crate::link::Dest::File(d)) if (*d as usize) < og.p.own)
                && (matches!(file.dests.get(&what.0), Some(crate::link::Dest::Missing)) || g.p.is_nowhere(f as u32, &what.0))
                || gone()
            {
                out.push((f as u32, i as u32));
            }
        }
    }
    // An import already reported by name.
    let named: FxHashSet<(u32, u32)> = broken.iter().filter(|b| !b.unsure).map(|b| (b.at.0, g.rf(b.at).line)).collect();
    out.retain(|u| !named.contains(&(u.0, g.rf(*u).line)));
    out.sort_unstable();
    out.dedup_by_key(|u| (u.0, g.rf(*u).line));
    out
}

/// Was this line written by the change?
fn fresh(c: &FileChange, line: u32) -> bool {
    c.old.is_none() || c.hunks.iter().any(|h| h.new <= line && line < h.new + h.new_len)
}

/// `og`: the project before, when it is not all new.
fn faults(g: &Graph, og: Option<&Graph>, pairs: &[Pair]) -> Vec<Fault> {
    let mut out = vec![];
    // By folder and package: each name there is, and where.
    type Named<'a> = FxHashMap<(&'a str, &'a str, Option<&'a str>, &'a str), Vec<Gid>>;
    fn named<'a>(g: &'a Graph, dirs: &FxHashSet<&str>) -> Named<'a> {
        let mut all = Named::default();
        for (f, file) in g.p.own().iter().enumerate().filter(|(_, f)| f.facts.go && f.facts.built) {
            let dir = file.path.rsplit_once('/').map_or("", |(d, _)| d);
            if !dirs.contains(dir) {
                continue;
            }
            // Folders the go command passes over.
            if file.path.split('/').rev().skip(1).any(|p| p.starts_with(['.', '_']) || p == "testdata") {
                continue;
            }
            let top = file.facts.exports.iter().filter_map(|(_, e)| if let Export::Def(d) = e { Some((*d, None)) } else { None });
            let methods = file.facts.defs.iter().enumerate().filter(|(_, d)| d.kind == Kind::Method && d.body.is_some());
            let methods = methods.filter_map(|(i, d)| Some((i as u32, Some(&*file.facts.defs[d.owner? as usize].name))));
            for (d, owner) in top.chain(methods) {
                let name = &*file.facts.defs[d as usize].name;
                if !matches!((owner, name), (None, "init") | (_, "_")) {
                    all.entry((dir, &file.facts.package, owner, name)).or_default().push(Gid { file: f as u32, def: d });
                }
            }
        }
        all.retain(|_, v| v.len() > 1);
        all
    }
    let dir = |f: u32| g.path(f).rsplit_once('/').map_or("", |(d, _)| d);
    let dirs: FxHashSet<&str> = pairs.iter().filter_map(|p| p.new).filter(|(f, _)| g.facts(*f).go).map(|(f, _)| dir(f)).collect();
    if !dirs.is_empty() {
        let before = og.map(|g| named(g, &dirs)).unwrap_or_default();
        for (key, at) in named(g, &dirs) {
            if before.contains_key(&key) {
                continue;
            }
            // The one the change wrote is the one to look at.
            let wrote = |d: &Gid| pairs.iter().any(|p| p.new.is_some_and(|n| n.0 == d.file) && fresh(p.change, g.def(*d).line));
            let new = at.iter().rposition(wrote).unwrap_or(at.len() - 1);
            let other = at[usize::from(new == 0)];
            let what = format!("`{}` is declared twice in this package, also in {}", g.title(at[new]), g.at(other));
            out.push(Fault { at: (at[new].file, g.def(at[new]).line), what, kind: FaultKind::Twice });
        }
    }
    let called = |g: &Graph, d: &Gid| (g.path(d.file).to_string(), g.title(*d));
    let before: FxHashSet<(String, String)> = og.map(|g| g.p.links.strays.iter().map(|(d, _)| called(g, d)).collect()).unwrap_or_default();
    for (d, line) in g.p.links.strays.iter().filter(|(d, _)| !before.contains(&called(g, d))) {
        let what = if g.facts(d.file).rust.is_some() {
            format!("`{}` is written for a trait that has no such item", g.title(*d))
        } else {
            format!("`{}` is said to override something, but nothing it is based on has it with these parameters", g.title(*d))
        };
        out.push(Fault { at: (d.file, *line), what, kind: FaultKind::Stray });
    }
    let before: FxHashSet<(String, String)> = og.map(|g| g.p.links.shut.iter().map(|(d, _)| called(g, d)).collect()).unwrap_or_default();
    for (d, line) in g.p.links.shut.iter().filter(|(d, _)| !before.contains(&called(g, d))) {
        let what = format!("`{}` is private, but said to override something", g.title(*d));
        out.push(Fault { at: (d.file, *line), what, kind: FaultKind::Stray });
    }
    let before: FxHashSet<(String, String)> = og.map(|g| g.p.links.closed.iter().map(|(_, d)| called(g, d)).collect()).unwrap_or_default();
    for ((f, r), d) in g.p.links.closed.iter().filter(|(at, d)| at.0 < g.p.own().len() as u32 && !before.contains(&called(g, d))) {
        let (r, file) = (g.rf((*f, *r)), g.facts(*f));
        if !file.excused.contains(&r.line) {
            let what = match (g.def(*d).kind, g.facts(d.file).kept.get(&d.def)) {
                (Kind::Class, _) => "is abstract, no object of it can be made",
                (_, Some(true)) => "is private",
                _ => "is protected",
            };
            out.push(Fault { at: (*f, r.line), what: format!("`{}` {what} ({})", g.title(*d), g.at(*d)), kind: FaultKind::Closed });
        }
    }
    let unit = |g: &Graph| -> Option<usize> { g.p.files.iter().rposition(|f| f.facts.php.as_ref().is_some_and(|n| n.unit.is_some())) };
    let units = og.and_then(|og| Some((unit(g)?, unit(og)?)));
    let before: FxHashSet<&str> = og.map(|g| g.p.links.odd.iter().map(|o| &*o.2).collect()).unwrap_or_default();
    for (f, line, what) in g.p.links.odd.iter().filter(|o| !before.contains(&*o.2)) {
        out.push(Fault { at: (*f, *line), what: what.clone(), kind: FaultKind::Odd });
    }
    if let Some(og) = og.filter(|_| !g.p.links.orphans.is_empty()) {
        let had: FxHashSet<(String, String)> =
            og.p.links.parts.keys().filter(|d| og.facts(d.file).c.is_some()).map(|d| called(og, d)).collect();
        for d in g.p.links.orphans.iter().filter(|d| had.contains(&called(g, d))) {
            let what = format!("`{}` is still declared and used, but nothing defines it any more", g.title(*d));
            out.push(Fault { at: (d.file, g.def(*d).line), what, kind: FaultKind::Undefined });
        }
    }
    for p in pairs {
        let Some((f, _)) = p.new else { continue };
        let (facts, was) = (g.facts(f), p.old.and_then(|o| Some(og?.facts(o.0))));
        if let (Some((a, b)), Some(og), Some(o), Some(n)) = (units, og, p.old, &facts.php)
            && !crate::extract::is_test_path(g.path(f))
        {
            let of = |g: &Graph, u: usize, f: u32, n: &crate::php::Php| {
                crate::php::placed(g.p.files[u].facts.php.as_ref()?.unit.as_ref()?, g.path(f), n)
            };
            let was = og.facts(o.0).php.as_ref().and_then(|n| of(og, b, o.0, n));
            if let (Some(Ok(())), Some(Err((l, what)))) = (was, of(g, a, f, n)) {
                out.push(Fault { at: (f, l), what, kind: FaultKind::Misplaced });
            }
        }
        let ok = |l: u32| !facts.unchecked && !facts.excused.contains(&l);
        for (l, what) in facts.twice.iter().filter(|(l, w)| ok(*l) && !was.is_some_and(|o| o.twice.iter().any(|t| t.1 == *w))) {
            out.push(Fault { at: (f, *l), what: what.clone(), kind: FaultKind::Twice });
        }
        for (l, what) in facts.early.iter().filter(|(l, w)| ok(*l) && !was.is_some_and(|o| o.early.iter().any(|t| t.1 == *w))) {
            out.push(Fault { at: (f, *l), what: what.clone(), kind: FaultKind::Early });
        }
        for (l, what) in facts.miscounts.iter().filter(|(l, w)| ok(*l) && !was.is_some_and(|o| o.miscounts.iter().any(|t| t.1 == *w))) {
            out.push(Fault { at: (f, *l), what: what.clone(), kind: FaultKind::Miscount });
        }
        for (l, what) in facts.uneven.iter().filter(|(l, w)| ok(*l) && !was.is_some_and(|o| o.uneven.iter().any(|t| t.1 == *w))) {
            out.push(Fault { at: (f, *l), what: what.clone(), kind: FaultKind::Uneven });
        }
        if !facts.built {
            continue;
        }
        for (l, what) in facts.unused.iter().filter(|(_, w)| !was.is_some_and(|o| o.unused.iter().any(|t| t.1 == *w))) {
            out.push(Fault { at: (f, *l), what: what.clone(), kind: FaultKind::Unused });
        }
        let mut names: FxHashMap<Str, &str> = FxHashMap::default();
        for (l, spec, name, said) in &facts.alike {
            let real = match g.p.files[f as usize].dests.get(spec) {
                _ if *said => name.clone(),
                Some(crate::link::Dest::File(d)) => g.facts(*d).package.clone(),
                _ if !spec.split('/').next().unwrap_or("").contains('.') => name.clone(),
                _ => continue,
            };
            if let Some(other) = names.insert(real.clone(), spec)
                && other != &**spec
            {
                let what = format!("`{real}` is the name of two imports, \"{other}\" and \"{spec}\"");
                if !was.is_some_and(|o| [other, spec].iter().all(|s| o.alike.iter().any(|t| *t.1 == **s))) {
                    out.push(Fault { at: (f, *l), what, kind: FaultKind::Twice });
                }
            }
        }
        let before: FxHashSet<&str> = match (og, p.old) {
            (Some(og), Some(o)) => idle_imports(og, o.0).iter().map(|x| x.1).collect(),
            _ => FxHashSet::default(),
        };
        for (l, spec) in idle_imports(g, f).into_iter().filter(|x| !before.contains(x.1)) {
            out.push(Fault { at: (f, l), what: format!("\"{spec}\" is imported and not used"), kind: FaultKind::Unused });
        }
    }
    out.sort_by_key(|f| f.at);
    out
}

/// Go: the imports of `f` that nothing in it uses, with their lines.
fn idle_imports<'g>(g: &'g Graph, f: u32) -> Vec<(u32, &'g str)> {
    let facts = g.facts(f);
    if facts.idle_imports.is_empty() {
        return vec![];
    }
    // Names something is asked of and nothing declares: one may be the true name of a package.
    let asked = crate::link::go_qualifiers(facts);
    let odd = facts
        .refs
        .iter()
        .enumerate()
        .any(|(i, r)| global(facts, r).is_some_and(|n| asked.contains(&n)) && g.targets(f, i as u32).next().is_none());
    let idle = facts.idle_imports.iter().filter_map(|(l, spec, name, said)| {
        let real = match g.p.files[f as usize].dests.get(spec) {
            _ if *said => name,
            Some(crate::link::Dest::File(d)) => &g.facts(*d).package,
            // Of the standard library, whose paths end in the package's name.
            _ if !odd || !spec.split('/').next().unwrap_or("").contains('.') => name,
            _ => return None,
        };
        let used = facts.refs.iter().any(|r| global(facts, r).is_some_and(|n| n == crate::facts::name(real)));
        (!used).then_some((*l, &**spec))
    });
    idle.collect()
}

pub type Undeclared = ((u32, u32), String, Option<Gid>);

/// C#: when what every file imports has become less, the files that did not change.
fn elsewhere(g: &Graph, og: &Graph, root: &Path, pairs: &[Pair], old: &FxHashMap<String, u32>) -> Vec<(u32, u32, String, FileChange)> {
    let common = |g: &Graph| -> FxHashSet<Name> {
        let all = g.p.files.iter().filter_map(|f| Some((&f.path, f.facts.nom.as_ref()?)));
        let of = |(p, n): (&String, &crate::nom::Nom)| -> Vec<Name> {
            n.common.iter().filter(|i| i.name.is_none()).map(|i| name(&format!("{p}:{}", i.path))).collect()
        };
        all.flat_map(|(p, n)| of((p, n))).collect()
    };
    let is = common(g);
    if common(og).is_subset(&is) {
        return vec![];
    }
    let told: FxHashSet<u32> = pairs.iter().filter_map(|p| Some(p.new?.0)).collect();
    let sharp = |f: &u32| !told.contains(f) && g.facts(*f).nom.as_ref().is_some_and(|n| n.lang.extends());
    let all = (0..g.p.own().len() as u32).filter(sharp).filter_map(|f| {
        let path = g.path(f).to_string();
        let text = std::fs::read(root.join(&path)).ok()?;
        let text = String::from_utf8_lossy(&text).into_owned();
        Some((*old.get(&path)?, f, text, FileChange { old: Some(path.clone()), new: Some(path), hunks: vec![] }))
    });
    all.collect()
}

/// Members and names that do not exist, on lines the change wrote. A name that
/// already looked missing before the change is one this engine cannot follow.
fn invented(g: &Graph, og: &Graph, pairs: &[Pair], broken: &[Broken]) -> (Vec<((u32, u32), String)>, Vec<Undeclared>) {
    let told: FxHashSet<(u32, u32)> = broken.iter().map(|b| b.at).collect();
    let mut names: Vec<Undeclared> = vec![];
    let mut loose: Vec<Undeclared> = vec![];
    let mut ambient: Option<FxHashSet<Name>> = None;
    for p in pairs {
        let Some((f, text)) = p.new else { continue };
        let facts = g.facts(f);
        let had: FxHashSet<&str> = p.old.map_or(FxHashSet::default(), |o| og.facts(o.0).syms.iter().map(|s| &*s.name).collect());
        for (i, r) in facts.refs.iter().enumerate() {
            let at = (f, i as u32);
            let key = || map_key(facts, r).filter(|_| g.p.links.absent.binary_search(&at).is_ok());
            let Some(n) = global(facts, r).or_else(key) else { continue };
            if told.contains(&at) || g.targets(f, i as u32).next().is_some() || facts.excused.contains(&r.line) {
                continue;
            }
            let known = ambient
                .get_or_insert_with(|| og.p.own().iter().flat_map(|f| f.facts.refs.iter().filter_map(|r| global(&f.facts, r))).collect());
            // In Python a name belongs to its file; elsewhere it may be anyone's.
            let before = || p.old.is_some_and(|o| og.facts(o.0).refs.iter().any(|r| global(og.facts(o.0), r) == Some(n)));
            // Declared here until now, it was this file's own.
            if if facts.py || facts.go || had.contains(word_at(text, r.pos)) { before() } else { known.contains(&n) } {
                continue;
            }
            let word = word_at(text, r.pos);
            if !may_be_undeclared(g, f, r, word) {
                continue;
            }
            if provided(g, f, r, text, word) && !had.contains(word) {
                continue;
            }
            // Exported somewhere here, or declared in this file until now.
            let there = fresh(p.change, r.line).then(|| g.find_exported(word)).flatten();
            // In TypeScript a name nobody declares and nobody used before is a mistake.
            let new = fresh(p.change, r.line);
            if there.is_some() || had.contains(word) || new && strict(g, f) {
                names.push((at, word.to_string(), there));
            } else if new && plain(g, f) {
                loose.push((at, word.to_string(), None));
            }
        }
    }
    let sure = never_made(g, loose.iter().map(|l| l.1.clone()).collect(), false);
    names.extend(loose.into_iter().filter(|l| sure.contains(&l.1)));
    // Other packages may import other things for every file, or have moved what they had.
    let same = pairs.iter().any(|p| p.new.is_some_and(|n| g.facts(n.0).nom.as_ref().is_some_and(|n| n.lang.extends())))
        && packages(g) == packages(og);
    for p in pairs.iter().filter(|_| same) {
        names.extend(taken_away(g, og, p).into_iter().filter(|u| !told.contains(&u.0)));
    }
    // Languages of classes: the linker has found them already.
    let usual: FxHashSet<Name> = og.p.links.undeclared.iter().filter_map(|u| nom_word(og.rf(*u))).collect();
    for p in pairs {
        let Some((f, text)) = p.new else { continue };
        let all = &g.p.links.undeclared;
        for &at in all[all.partition_point(|u| u.0 < f)..].iter().take_while(|u| u.0 == f) {
            let r = g.rf(at);
            let is_variable = crate::php::is_variable(g.facts(f), at.1);
            let Some(n) = nom_word(r).filter(|n| !told.contains(&at) && (is_variable || !usual.contains(n))) else { continue };
            // PHP: a variable that lost what gave it a value, wherever it is used.
            if is_variable {
                let old = &og.p.links.undeclared;
                let before = p.old.is_some_and(|o| {
                    let mine = old[old.partition_point(|u| u.0 < o.0)..].iter().take_while(|u| u.0 == o.0);
                    mine.into_iter().any(|u| nom_word(og.rf(*u)) == Some(n))
                });
                if !before {
                    names.push((at, word_at(text, r.pos).to_string(), None));
                }
                continue;
            }
            let had = || p.old.is_some_and(|o| og.facts(o.0).refs.iter().any(|r| nom_word(r) == Some(n)));
            if g.facts(f).php.is_some() && !fresh(p.change, r.line) && !had() {
                continue;
            }
            // On a line nobody touched it had a meaning before, if only as a local.
            let word = word_at(text, r.pos);
            names.push((at, word.to_string(), g.find_exported(word)));
        }
    }
    let places = places(g, og, pairs);
    names.extend(
        since(g, og, pairs, |l| &l.undeclared)
            .filter(|u| g.facts(u.0).c.is_none() || !was_unknown(g, og, &places, *u))
            .filter(|u| !told.contains(u) && nom_word(g.rf(*u)).is_some_and(|n| !usual.contains(&n)))
            .map(|u| {
                let word = g.facts(u.0).c.as_ref().and_then(|c| c.words.get(&nom_word(g.rf(u))?)).map_or(String::new(), |w| w.to_string());
                let there = g.find_exported(&word);
                (u, word, there)
            }),
    );
    names.extend(left_alone(g, og, pairs).into_iter().filter(|u| !told.contains(&u.0)));
    names.extend(pairs.iter().flat_map(|p| local_gone(g, og, p)).filter(|u| !told.contains(&u.0)));
    for (at, word) in no_longer(g, og, pairs, &told) {
        if !word.starts_with('.') {
            names.push((at, word.clone(), g.find_exported(&word)));
        }
    }
    names.sort_by_key(|n| (n.0.0, g.rf(n.0).line));
    names.dedup_by(|a, b| (a.0.0, g.rf(a.0).line, &a.1) == (b.0.0, g.rf(b.0).line, &b.1));
    let mut members = no_members(g, og, pairs, broken, |l| &l.absent);
    members.extend(no_longer(g, og, pairs, &told).into_iter().filter_map(|(at, word)| Some((at, word.strip_prefix('.')?.to_string()))));
    (members, names)
}

/// Rust: names and members (with their dot) that a macro or an unknown trait might give, but that were
/// clear until now. Whatever was there before the change did not give them.
fn no_longer(g: &Graph, og: &Graph, pairs: &[Pair], told: &FxHashSet<(u32, u32)>) -> Vec<((u32, u32), String)> {
    let mut out = vec![];
    for p in pairs {
        let (Some((f, text)), Some(o)) = (p.new, p.old.map(|o| o.0)) else { continue };
        if g.facts(f).rust.is_none() {
            continue;
        }
        fn of(all: &[(u32, u32)], f: u32) -> impl Iterator<Item = u32> {
            all[all.partition_point(|u| u.0 < f)..].iter().take_while(move |u| u.0 == f).map(|u| u.1)
        }
        let was = og.facts(o);
        let l = &og.p.links;
        let vague: FxHashSet<u32> = [&l.possible, &l.inherited, &l.absent, &l.undeclared].into_iter().flat_map(|all| of(all, o)).collect();
        let named = |clear: bool| -> FxHashSet<Name> {
            let refs = was.refs.iter().enumerate().filter(|(i, _)| vague.contains(&(*i as u32)) != clear);
            refs.filter_map(|(_, r)| ref_name(was, r)).collect()
        };
        let (clear, vague) = (named(true), named(false));
        for i in of(&g.p.links.inherited, f) {
            let r = g.rf((f, i));
            let Some(n) = ref_name(g.facts(f), r) else { continue };
            let word = word_at(text, r.pos);
            if clear.contains(&n) && !vague.contains(&n) && !told.contains(&(f, i)) && !may_grow(g, word) {
                let dot = text[..r.pos as usize].trim_end().ends_with('.');
                out.push(((f, i), format!("{}{word}", if dot { "." } else { "" })));
            }
        }
    }
    // Elsewhere each reference is the one it was: a macro may have made what is missing now.
    let (l, was) = (&g.p.links, &og.p.links);
    let changed: FxHashSet<u32> = pairs.iter().filter_map(|p| p.new).map(|n| n.0).collect();
    let mut far: Vec<(u32, u32)> = [&l.undeclared, &l.inherited, &l.absent].into_iter().flatten().copied().collect();
    far.retain(|at| g.facts(at.0).rust.is_some() && !changed.contains(&at.0) && !told.contains(at));
    if far.is_empty() {
        return out;
    }
    let places: FxHashMap<&str, u32> = og.p.own().iter().enumerate().map(|(i, f)| (f.path.as_str(), i as u32)).collect();
    for at in far {
        let Some(o) = places.get(g.path(at.0)).map(|o| (*o, at.1)) else { continue };
        if [&was.possible, &was.inherited, &was.absent, &was.undeclared].into_iter().any(|all| all.binary_search(&o).is_ok()) {
            continue;
        }
        let text = std::fs::read_to_string(g.p.root.join(g.path(at.0))).unwrap_or_default();
        let r = g.rf(at);
        let word = word_at(&text, r.pos);
        if l.inherited.binary_search(&at).is_err() || !may_grow(g, word) {
            let dot = text[..r.pos as usize].trim_end().ends_with('.');
            out.push((at, format!("{}{word}", if dot { "." } else { "" })));
        }
    }
    out
}

/// Rust: `FooBuilder` may come from a derive or an attribute on `Foo`.
fn may_grow(g: &Graph, word: &str) -> bool {
    let plain = |s: &str| s.replace('_', "").to_lowercase();
    let word = plain(word);
    g.p.own().iter().any(|f| {
        let items = f.facts.rust.iter().flat_map(|r| &r.items).filter(|i| i.grown || i.open);
        items.filter_map(|i| Some(plain(&f.facts.defs[i.def? as usize].name))).any(|n| n.len() > 2 && word != n && word.contains(&n))
    })
}

/// C: what is wrong now in files the change did not touch, and was not before.
fn since<'a>(
    g: &'a Graph,
    og: &'a Graph,
    pairs: &'a [Pair],
    list: impl Fn(&crate::link::Links) -> &Vec<(u32, u32)> + Copy + 'a,
) -> impl Iterator<Item = (u32, u32)> + 'a {
    let touched: FxHashSet<u32> = pairs.iter().filter_map(|p| Some(p.new?.0)).collect();
    let any = pairs
        .iter()
        .any(|p| p.new.or(p.old).is_some_and(|_| crate::c::is_c(p.change.new.as_deref().or(p.change.old.as_deref()).unwrap_or(""))));
    let old_ix: FxHashMap<&str, u32> = match any {
        true => og.p.own().iter().enumerate().map(|(i, f)| (f.path.as_str(), i as u32)).collect(),
        false => FxHashMap::default(),
    };
    let all = if any { &list(&g.p.links)[..] } else { &[] };
    all.iter().copied().filter(move |u| {
        g.facts(u.0).c.is_some()
            && !touched.contains(&u.0)
            && old_ix.get(g.path(u.0)).is_some_and(|o| list(&og.p.links).binary_search(&(*o, u.1)).is_err())
    })
}

/// By its name, something that no program is made of.
fn is_binary(path: &str) -> bool {
    const ENDS: &[&str] = &[
        "png", "jpg", "jpeg", "gif", "webp", "ico", "icns", "svg", "pdf", "zip", "gz", "xz", "bz2", "zst", "tar", "jar", "a", "o", "so",
        "dll", "dylib", "exe", "lib", "woff", "woff2", "ttf", "otf", "mp3", "mp4", "wav", "ogg", "webm", "bin", "dat", "db", "md", "rst",
        "lock",
    ];
    path.rsplit('/').next().and_then(|n| n.rsplit_once('.')).is_some_and(|(_, e)| ENDS.contains(&e.to_ascii_lowercase().as_str()))
}

/// Where each file was before.
fn places<'a>(g: &'a Graph, og: &'a Graph, pairs: &[Pair]) -> FxHashMap<&'a str, u32> {
    let mut places: FxHashMap<&str, u32> = og.p.own().iter().enumerate().map(|(i, f)| (f.path.as_str(), i as u32)).collect();
    places.extend(pairs.iter().filter_map(|p| Some((g.path(p.new?.0), p.old?.0))));
    places
}

/// The file had this name before, and as little was known about it.
fn was_unknown(g: &Graph, og: &Graph, places: &FxHashMap<&str, u32>, u: (u32, u32)) -> bool {
    let (Some(o), Some(n)) = (places.get(g.path(u.0)), nom_word(g.rf(u))) else { return false };
    let known = &og.p.links.inherited;
    known[known.partition_point(|k| k.0 < *o)..].iter().take_while(|k| k.0 == *o).any(|k| nom_word(og.rf(*k)) == Some(n))
}

/// C++: names that only a header nobody can find might declare, in files that needed none until now.
fn left_alone(g: &Graph, og: &Graph, pairs: &[Pair]) -> Vec<Undeclared> {
    if g.p.links.apart.is_empty() {
        return vec![];
    }
    let places = places(g, og, pairs);
    let stood = |f: u32| places.get(g.path(f)).is_some_and(|o| og.facts(*o).c.is_some() && og.p.links.loose.binary_search(o).is_err());
    let word = |u: (u32, u32)| Some(g.facts(u.0).c.as_ref()?.words.get(&nom_word(g.rf(u))?)?.to_string());
    let all = g.p.links.apart.iter().filter(|u| stood(u.0) && !was_unknown(g, og, &places, **u));
    all.filter_map(|u| word(*u).map(|w| (*u, w, None))).collect()
}

/// C++: a type that was named in this file, often inside a function, and is not any more:
/// `using T = decltype(x);`. A header from outside may know the word, but it was not meant.
fn local_gone(g: &Graph, og: &Graph, p: &Pair) -> Vec<Undeclared> {
    let (Some((of, was)), Some((nf, text))) = (p.old, p.new) else { return vec![] };
    let (Some(old), Some(new)) = (og.facts(of).c.as_ref(), g.facts(nf).c.as_ref()) else { return vec![] };
    if new.includes.iter().any(|i| !old.includes.iter().any(|o| o.path == i.path)) {
        return vec![];
    }
    /// Each, and where.
    fn named(t: &str) -> Vec<(usize, &str)> {
        let word = |w: &str| !w.is_empty() && w.chars().all(|c| c.is_alphanumeric() || c == '_');
        let (mut at, mut out) = (0, vec![]);
        for l in t.split_inclusive('\n') {
            let s = l.trim();
            let w = match s.strip_prefix("using ") {
                Some(r) => r.split_once('=').map(|x| x.0.trim()),
                None => s.strip_prefix("typedef ").and_then(|s| s.strip_suffix(';')).and_then(|s| s.rsplit([' ', '*', '&']).next()),
            };
            out.extend(w.filter(|w| word(w)).map(|w| (at, w)));
            at += l.len();
        }
        out
    }
    let (before, now) = (named(was), named(text));
    let count = |all: &[(usize, &str)], w: &str| all.iter().filter(|x| x.1 == w).count();
    let gone: FxHashMap<Name, &str> =
        before.iter().filter(|(_, w)| count(&now, w) < count(&before, w)).map(|(_, w)| (crate::facts::name(w), *w)).collect();
    // Those inside other functions are no answer.
    let said = |w: &str| {
        let n = crate::facts::name(w);
        g.p.files.iter().filter_map(|f| f.facts.c.as_deref()).any(|c| {
            c.decls.iter().any(|d| d.name == n && (d.def.is_some() || d.mac.is_some()))
                || c.macros.iter().any(|m| m.makes.contains(&n) || m.opens.contains(&n))
        })
    };
    let gone: FxHashMap<Name, &str> = gone.into_iter().filter(|(_, w)| !said(w)).collect();
    let l = &g.p.links.inherited;
    let mine = l[l.partition_point(|u| u.0 < nf)..].iter().take_while(|u| u.0 == nf && !gone.is_empty());
    mine.filter_map(|u| {
        let (r, w) = (g.rf(*u), nom_word(g.rf(*u)).and_then(|n| gone.get(&n))?);
        // Another one of that name, in this function or outside of all of them.
        let defs = &g.facts(nf).defs;
        let within = |at: usize| defs.iter().any(|d| d.start as usize <= at && at < d.end as usize);
        let mine = r.from.map(|d| defs[d as usize].start as usize);
        if now.iter().any(|(at, x)| x == w && (!within(*at) || mine.is_none_or(|m| *at >= m && *at < r.pos as usize))) {
            return None;
        }
        // Not a member, and not in a space.
        let before = text[..g.rf(*u).pos as usize].trim_end();
        (!["::", "->", "."].iter().any(|e| before.ends_with(e))).then(|| (*u, w.to_string(), None))
    })
    .collect()
}

/// The packages of every unit, and what of them could be read.
fn packages(g: &Graph) -> Vec<(String, Vec<String>, bool, Vec<Name>)> {
    let sorted = |all: Vec<String>| {
        let mut all = all;
        all.sort_unstable();
        all
    };
    let of = |u: &crate::nom::Unit| {
        let names = sorted(u.packages.iter().chain(&u.lost).map(|p| p.to_string()).collect());
        let mut libs = u.libs.to_vec();
        libs.sort_unstable();
        (u.dir.to_string(), names, u.known, libs)
    };
    let mut all: Vec<_> = g.p.files.iter().filter_map(|f| f.facts.nom.as_ref()?.unit.as_ref()).map(of).collect();
    all.sort_unstable();
    all
}

/// C#: what a dropped `using` gave. Something else that is not known here might give
/// it as well, but then it had two meanings before.
fn taken_away(g: &Graph, og: &Graph, p: &Pair) -> Vec<Undeclared> {
    let (Some((of, _)), Some((nf, text))) = (p.old, p.new) else { return vec![] };
    let imports = |g: &Graph, f: u32| -> Vec<(String, Option<Name>)> {
        let all = g.facts(f).nom.iter().filter(|n| n.lang.extends()).flat_map(|n| &n.spaces);
        all.flat_map(|s| s.imports.iter().map(|i| (i.path.to_string(), i.name))).collect()
    };
    let (was, is) = (imports(og, of), imports(g, nf));
    // One that did not change is here for what every file imports.
    let here = p.change.old != p.change.new || !p.change.hunks.is_empty();
    if here && (is.len() >= was.len() || !is.iter().all(|i| was.contains(i))) {
        return vec![];
    }
    let given = |g: &Graph, f: u32| -> Vec<u32> {
        let all = &g.p.links.given;
        all[all.partition_point(|u| u.0 < f)..].iter().take_while(|u| u.0 == f).map(|u| u.1).collect()
    };
    // `x.Foo` is another than `Foo`.
    let word = |g: &Graph, at: (u32, u32)| {
        let Target::Nom(r, n) = g.rf(at).target else { return None };
        Some((n, g.facts(at.0).nom.as_ref()?.is_member(r)))
    };
    let had: FxHashSet<(Name, bool)> = given(og, of).into_iter().filter_map(|i| word(og, (of, i))).collect();
    // What is asked of something may be there for another reason: at that very place it was so.
    let place = |i: u32| Some((moved(&p.change.hunks, og.rf((of, i)).line)?, nom_word(og.rf((of, i)))?));
    let there: FxHashSet<(u32, Name)> = given(og, of).into_iter().filter_map(place).collect();
    let has: FxHashSet<u32> = given(g, nf).into_iter().collect();
    // One that had no meaning anybody could tell is not missed.
    let vague: FxHashSet<(Name, bool)> = (0..og.facts(of).refs.len() as u32)
        .filter(|i| og.is_possible(of, *i) && og.p.links.given.binary_search(&(of, *i)).is_err())
        .filter_map(|i| word(og, (of, i)))
        .collect();
    let l = &g.p.links;
    let refs = g.facts(nf).refs.iter().enumerate();
    let gone = refs.filter(|(i, r)| {
        let i = *i as u32;
        word(g, (nf, i)).is_some_and(|n| had.contains(&n) && !vague.contains(&n) && (!n.1 || there.contains(&(r.line, n.0))))
            && !has.contains(&i)
            && [&l.possible, &l.inherited].iter().any(|all| all.binary_search(&(nf, i)).is_ok())
    });
    gone.map(|(i, r)| ((nf, i as u32), word_at(text, r.pos).to_string(), None)).collect()
}

fn nom_word(r: &Ref) -> Option<Name> {
    if let Target::Nom(_, n) = r.target { Some(n) } else { None }
}

/// May a compiler or a build tool put this name there?
fn provided(g: &Graph, f: u32, r: &Ref, text: &str, word: &str) -> bool {
    if g.p.files[f as usize].auto.is_some() {
        return true;
    }
    let facts = g.facts(f);
    if facts.component.is_none() {
        return false;
    }
    const OWN: &[&str] =
        &["Astro", "Fragment", "withDefaults", "defineProps", "defineEmits", "defineSlots", "defineModel", "defineExpose", "defineOptions"];
    // Svelte: `$: twice = n * 2` declares it. Vue: anything can be registered for all markup.
    let assigned = || {
        text.match_indices(word).any(|(p, _)| text[p + word.len()..].trim_start().starts_with('=') && text[..p].trim_end().ends_with(':'))
    };
    OWN.contains(&word) || word.starts_with('$') || facts.in_markup(r.pos) && g.path(f).ends_with(".vue") || assigned()
}

/// Go: the name that is a key of a map literal.
fn map_key(f: &FileFacts, r: &Ref) -> Option<Name> {
    let Target::Ex(e) = r.target else { return None };
    let Ex::MapKey(_, key, _) = f.exs[e as usize] else { return None };
    if let Ex::Global(n) = f.exs[key as usize] { Some(n) } else { None }
}

fn no_members(
    g: &Graph,
    og: &Graph,
    pairs: &[Pair],
    broken: &[Broken],
    list: impl Fn(&crate::link::Links) -> &Vec<(u32, u32)> + Copy,
) -> Vec<((u32, u32), String)> {
    let told: FxHashSet<(u32, u32)> = broken.iter().map(|b| b.at).collect();
    let named = |g: &Graph, u: &(u32, u32)| ref_name(g.facts(u.0), g.rf(*u));
    let usual: FxHashSet<Name> = list(&og.p.links).iter().filter_map(|u| named(og, u)).collect();
    let mut out = vec![];
    for p in pairs {
        let Some((f, text)) = p.new else { continue };
        let all = list(&g.p.links);
        for u in all[all.partition_point(|u| u.0 < f)..].iter().take_while(|u| u.0 == f) {
            let line = g.rf(*u).line;
            // C#: what a dropped `using` brought is missed on lines the change did not write.
            // Rust: a dropped trait, or another type for what it is asked of.
            let had = || {
                let Some(o) = p.old.map(|o| og.facts(o.0)) else { return false };
                if o.rust.is_some() {
                    return named(g, u).is_some_and(|n| o.refs.iter().any(|r| ref_name(o, r) == Some(n)));
                }
                o.nom.as_ref().is_some_and(|n| n.lang.extends())
                    && o.refs.iter().any(|r| nom_word(r).is_some() && nom_word(r) == nom_word(g.rf(*u)))
            };
            if (fresh(p.change, line) || had())
                && (strict(g, f) || plain(g, f))
                && !g.facts(f).excused.contains(&line)
                && !told.contains(u)
                && map_key(g.facts(f), g.rf(*u)).is_none()
                && named(g, u).is_some_and(|n| !usual.contains(&n))
            {
                out.push((*u, word_at(text, g.rf(*u).pos).to_string()));
            }
        }
    }
    let new = since(g, og, pairs, list).filter(|u| !told.contains(u) && named(g, u).is_some_and(|n| !usual.contains(&n)));
    out.extend(
        new.map(|u| (u, g.facts(u.0).c.as_ref().and_then(|c| c.words.get(&named(g, &u)?)).map_or(String::new(), |w| w.to_string()))),
    );
    out.dedup_by_key(|u| (u.0.0, g.rf(u.0).line));
    let loose = |u: &((u32, u32), String)| !strict(g, u.0.0);
    // A comment that says `Cart` where it means a list of them.
    let usual = |w: &str| include_str!("lib_members.txt").split([' ', '\n', ',']).any(|m| m == w);
    let sure = never_made(g, out.iter().filter(|u| loose(u) && !usual(&u.1)).map(|u| u.1.clone()).collect(), true);
    out.retain(|u| !loose(u) || sure.contains(&u.1));
    out
}

/// Names the language, a browser, Node or a test runner supplies.
fn is_builtin(n: &str) -> bool {
    static NAMES: std::sync::LazyLock<FxHashSet<&str>> = std::sync::LazyLock::new(|| include_str!("globals.txt").lines().collect());
    NAMES.contains(n)
}

/// Names Python itself supplies.
fn is_python(n: &str) -> bool {
    static NAMES: std::sync::LazyLock<FxHashSet<&str>> = std::sync::LazyLock::new(|| include_str!("py_builtins.txt").lines().collect());
    NAMES.contains(n)
}

fn tests_to_run(g: &Graph, og: &Graph, changed: &[Changed], broken: &[Broken], top_level: &[u32]) -> (Vec<TestHit>, Vec<u32>) {
    let mut start: Vec<Gid> = changed.iter().filter(|c| c.what != What::Removed).map(|c| c.def).collect();
    // What used a removed definition behaves differently now.
    for b in broken {
        if let Node::Def(d) = g.user(b.at) {
            start.push(d);
        }
    }
    let _ = og;
    tests_reaching(g, &start, top_level)
}

/// Test files whose behaviour depends on `start` or on what `loaded` files do
/// when loaded; then those that only load them.
pub fn tests_reaching(g: &Graph, start: &[Gid], top_level: &[u32]) -> (Vec<TestHit>, Vec<u32>) {
    let seen = g.reach(start);
    let mut hits: FxHashMap<u32, Vec<(u32, Option<String>, Node)>> = FxHashMap::default();
    let mut ran: FxHashMap<u32, u32> = top_level.iter().map(|f| (*f, 0)).collect();
    for (n, (d, prev)) in &seen {
        let (f, name) = match n {
            Node::Def(x) => {
                // `var std = New()` runs `New` when the file loads.
                let y = g.def(*x);
                let at_load = || match (y.kind, prev) {
                    (Kind::Variable, _) => y.funcs.is_empty(),
                    // `@register(build())`, `def f(x=build())`
                    (_, Some(Node::Def(p))) if g.facts(x.file).py => {
                        y.body.is_some_and(|b| g.uses(*p).any(|u| g.user(u) == *n && g.rf(u).pos < b))
                    }
                    _ => false,
                };
                if y.parent.is_none() && *d > 0 && at_load() {
                    let at = ran.entry(x.file).or_insert(*d);
                    *at = (*at).min(*d);
                }
                (x.file, (y.kind == Kind::Test).then(|| g.title(*x)))
            }
            Node::File(f) => {
                let at = ran.entry(*f).or_insert(*d);
                *at = (*at).min(*d);
                (*f, None)
            }
        };
        // In Rust the tests stand among the code.
        if if g.facts(f).rust.is_some() { name.is_some() } else { g.is_test(f) && has_tests(g, f) } {
            hits.entry(f).or_default().push((*d, name, *n));
        }
    }
    let mut out: Vec<TestHit> = hits
        .into_iter()
        .map(|(file, mut v)| {
            v.sort_by(|a, b| (a.0, a.1.is_none(), &a.1).cmp(&(b.0, b.1.is_none(), &b.1)));
            let distance = v[0].0;
            let mut via = v[0].2;
            while let Some((d, Some(prev))) = seen.get(&via)
                && *d > 0
            {
                via = *prev;
                if !matches!(via, Node::Def(d) if d.file == file) {
                    break;
                }
            }
            let mut names: Vec<String> = v.into_iter().filter_map(|x| x.1).collect();
            // `suite` says nothing once `suite > case` is there.
            let all = names.clone();
            names.retain(|n| !all.iter().any(|m| m.len() > n.len() && m.starts_with(n.as_str()) && m[n.len()..].starts_with(" > ")));
            names.dedup();
            TestHit {
                file,
                distance,
                names,
                via: if let Node::Def(d) = via { Some(d) } else { None },
                silent: None,
                named: 0,
                beside: None,
                afar: false,
            }
        })
        .collect();
    // `test_parser.py` for a change to `parser.py` or to `Parser`, then the nearest, then
    // those with most to say.
    let subjects: BTreeSet<Vec<String>> = start
        .iter()
        .take(300)
        .filter(|d| !g.is_test(d.file))
        .flat_map(|d| {
            let file = g.path(d.file).rsplit('/').next().unwrap_or_default();
            let owner = g.def(*d).owner.map(|o| &*g.facts(d.file).defs[o as usize].name);
            [Some(file.split('.').next().unwrap_or(file)), owner, Some(&*g.def(*d).name)]
        })
        .flatten()
        .map(name_words)
        .filter(|w| !w.is_empty())
        .collect();
    // `telegram/tests/test_notify.py` for `authorize_telegram`: a word few of them have.
    let paths: FxHashMap<u32, FxHashSet<String>> = out.iter().map(|t| (t.file, name_words(g.path(t.file)).into_iter().collect())).collect();
    let words: BTreeSet<&String> = subjects.iter().flatten().filter(|w| w.len() > 5).collect();
    let rare: Vec<&String> =
        words.into_iter().filter(|w| paths.values().filter(|p| p.contains(*w)).count() <= 1 + out.len() / 10).collect();
    let named = |t: &TestHit| {
        let file = g.path(t.file).rsplit('/').next().unwrap_or_default();
        let file = name_words(file.split('.').next().unwrap_or(file));
        let own: Vec<Vec<String>> = t.names.iter().map(|n| name_words(n)).collect();
        let near = |s: &Vec<String>| {
            let shared = file.iter().filter(|w| s.contains(w)).count();
            // Of a hundred: how much of both names is the same.
            let alike = 200 * shared / (file.len() + s.len());
            // Its tests are called after it: one word says that only if it is a long one.
            let tells = s.len() > 1 || s[0].len() > 6;
            if tells && own.iter().any(|n| s.iter().all(|w| n.contains(w))) { alike.max(60) } else { alike }
        };
        let by_path = if rare.iter().any(|w| paths[&t.file].contains(*w)) { 55 } else { 0 };
        subjects.iter().map(near).max().filter(|n| *n > 50).unwrap_or(0).max(by_path)
    };
    let names: Vec<usize> = out.iter().map(named).collect();
    out.iter_mut().zip(names).for_each(|(t, n)| t.named = n);
    out.sort_by_key(|t| (t.distance > 0 && t.named == 0, t.distance, std::cmp::Reverse((t.named, t.names.len())), t.file));
    let sure: FxHashSet<u32> = out.iter().map(|t| t.file).collect();
    // Fixtures and hooks every test beside or below them runs without naming them.
    let mut around: Vec<(u32, Gid)> = seen
        .iter()
        .filter_map(|(n, (d, _))| match n {
            Node::Def(x) if g.facts(x.file).autouse.contains(&x.def) => Some((*d, *x)),
            _ => None,
        })
        .collect();
    around.sort_unstable();
    let beside = |f: u32, x: Gid| {
        let a = g.path(x.file);
        match a.strip_suffix("conftest.py") {
            Some(dir) => g.facts(f).py && g.path(f).starts_with(dir),
            None if a.ends_with(".go") => a.rsplit_once('/').map(|p| p.0) == g.path(f).rsplit_once('/').map(|p| p.0),
            None => x.file == f,
        }
    };
    for file in (0..g.p.own().len() as u32).filter(|f| !around.is_empty() && !sure.contains(f) && g.is_test(*f) && has_tests(g, *f)) {
        if let Some((d, x)) = around.iter().find(|(_, x)| beside(file, *x)) {
            out.push(TestHit {
                file,
                distance: d + 1,
                names: vec![],
                via: Some(*x),
                silent: Some(Silent::Fixture(*x)),
                named: 0,
                beside: None,
                afar: false,
            });
        }
    }
    let mut sure: FxHashSet<u32> = out.iter().map(|t| t.file).collect();
    let mut at_load: Vec<(u32, u32)> = ran.iter().map(|(f, d)| (*d, *f)).collect();
    at_load.sort_unstable();
    // More of them than this, and which one it was says little.
    for (d, f) in at_load.into_iter().take(12) {
        let mut by: Vec<u32> = g.loaders(&[f]).into_iter().filter(|t| g.is_test(*t) && has_tests(g, *t) && !sure.contains(t)).collect();
        by.sort_unstable();
        sure.extend(&by);
        out.extend(by.into_iter().map(|file| TestHit {
            file,
            distance: d + 1,
            names: vec![],
            via: None,
            silent: Some(Silent::Load(f)),
            named: 0,
            beside: None,
            afar: false,
        }));
    }
    // Loading a Go package runs only its variables and `init`, which are in `ran`.
    let mut from: Vec<u32> = start.iter().map(|d| d.file).filter(|f| !g.facts(*f).go).chain(ran.into_keys()).collect();
    from.sort_unstable();
    from.dedup();
    let mut loading: Vec<u32> = g.loaders(&from).into_iter().collect();
    loading.retain(|f| g.is_test(*f) && has_tests(g, *f) && !sure.contains(f));
    loading.sort_unstable();
    loading.dedup();
    (out, loading)
}

/// Puts the tests first that used to be committed with these files.
pub fn by_history(g: &Graph, tests: &mut Vec<TestHit>, files: &[&str]) {
    if files.is_empty() || files.len() > 40 {
        return;
    }
    let commits = crate::history::commits(&g.p.root, files, 200);
    let (with, of) = crate::history::together(&commits, files);
    let ids: FxHashMap<&str, u32> = (0..g.p.own().len() as u32).map(|f| (g.path(f), f)).collect();
    // Once is chance: the first commit has everything in it.
    let with: Vec<(u32, (usize, usize, f32))> =
        with.iter().filter(|b| b.times > 1).filter_map(|b| Some((*ids.get(b.path.as_str())?, (b.times, of, b.share)))).collect();
    let at: FxHashMap<u32, (usize, usize, f32)> = with.iter().copied().collect();
    tests.iter_mut().for_each(|t| t.beside = at.get(&t.file).copied());
    let there: FxHashSet<u32> = tests.iter().map(|t| t.file).collect();
    for (file, b) in with {
        if g.is_test(file) && has_tests(g, file) && !there.contains(&file) {
            tests.push(TestHit { file, distance: FAR, names: vec![], via: None, silent: None, named: 0, beside: Some(b), afar: false });
        }
    }
    // Weighed on 289 fixes of five projects, and looked at on 204 of seven others.
    let says = |t: &TestHit| {
        let near = if t.distance == FAR { 0.0 } else { 0.1 + 1.0 / (1.0 + t.distance as f32) };
        let late = if t.silent.is_some() { 0.3 } else { 0.0 };
        near + 0.3 * t.named as f32 / 100.0 + t.beside.map_or(0.0, |b| b.2.sqrt()) - late
    };
    tests.sort_by(|a, b| {
        let key = |t: &TestHit| (t.distance > 0, std::cmp::Reverse(t.names.len()));
        (a.distance > 0).cmp(&(b.distance > 0)).then(says(b).total_cmp(&says(a))).then(key(a).cmp(&key(b)))
    });
    tests.iter_mut().skip(1).for_each(|t| t.afar = t.distance > 0 && t.silent.is_none() && says(t) < 0.2);
}

/// The distance of a test that nothing leads to: it only used to change with this.
pub const FAR: u32 = u32::MAX;

/// `parse`, `url` of `test_parse_url`, `parseUrl.test` and `ParseURLTests`.
fn name_words(n: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let c: Vec<char> = n.chars().collect();
    for (i, x) in c.iter().enumerate() {
        if !x.is_alphanumeric() {
            out.push(String::new());
            continue;
        }
        let lower = |j: usize| c.get(j).is_some_and(|c| c.is_lowercase());
        if out.is_empty() || x.is_uppercase() && i > 0 && (lower(i - 1) || c[i - 1].is_uppercase() && lower(i + 1)) {
            out.push(String::new());
        }
        out.last_mut().expect("just made").extend(x.to_lowercase());
    }
    out.retain(|w| !w.is_empty() && !matches!(w.as_str(), "test" | "tests" | "spec"));
    out
}

/// A file of tests, not a helper or fixture beside them.
pub fn has_tests(g: &Graph, f: u32) -> bool {
    let p = g.path(f);
    let n = p.rsplit('/').next().unwrap_or(p);
    let main = || g.facts(f).c.as_ref().is_some_and(|c| c.main || crate::c::is_source(p));
    g.facts(f).plain.is_some()
        || g.facts(f).defs.iter().any(|d| d.kind == Kind::Test)
        || n.contains(".test.")
        || n.contains(".spec.")
        || main()
}
