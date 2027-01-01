//! Questions about a linked project: what is this, who uses it, what reaches it.

use crate::extract::is_test_path;
use crate::facts::*;
use crate::link::Gid;
use crate::project::Project;
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;

pub struct Graph<'p> {
    pub p: &'p Project,
    /// Definition -> range of `links.edges` that point at it.
    ranges: FxHashMap<Gid, (u32, u32)>,
    /// (file, ref) -> its definitions, sorted.
    targets: Vec<(u32, u32, Gid)>,
    possible: FxHashMap<Name, Vec<(u32, u32)>>,
    bases: FxHashMap<Gid, Vec<Gid>>,
    derived: FxHashMap<Gid, Vec<Gid>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Node {
    Def(Gid),
    /// Code that runs when a file is loaded.
    File(u32),
}

/// How something was reached: distance and the step before.
pub type Reached = FxHashMap<Node, (u32, Option<Node>)>;

pub fn ref_name(f: &FileFacts, r: &Ref) -> Option<Name> {
    match r.target {
        Target::Ex(e) => match &f.exs[e as usize] {
            Ex::Sym(s) => Some(name(&f.syms[*s as usize].name)),
            Ex::Member(_, n)
            | Ex::InView(_, n)
            | Ex::Global(n)
            | Ex::IndexBy(_, n)
            | Ex::Fixture(n)
            | Ex::Called(_, n)
            | Ex::Field(_, n) => Some(*n),
            _ => None,
        },
        Target::Ty(t) => match &f.tys[t as usize] {
            Ty::Sym(s, _) => Some(name(&f.syms[*s as usize].name)),
            Ty::Qual(_, n, _) | Ty::Global(n, _) | Ty::GoName(n, ..) | Ty::Index(_, Some(n)) => Some(*n),
            _ => None,
        },
        Target::Spec(i) => Some(f.spec_refs[i as usize].1),
        Target::Key(_, n) | Target::Prop(_, n) | Target::Nom(_, n) => Some(n),
    }
}

/// Names of languages that are read by name only are no names of others.
fn by_name(f: &FileFacts, n: Name) -> Name {
    f.plain.map_or(n, |l| n ^ (u64::from(crate::plain::family(l)) << 56 | 0x5aa5))
}

impl<'p> Graph<'p> {
    pub fn new(p: &'p Project) -> Self {
        let edges = &p.links.edges;
        let mut ranges = FxHashMap::default();
        let mut i = 0;
        while i < edges.len() {
            let mut j = i;
            while j < edges.len() && edges[j].to == edges[i].to {
                j += 1;
            }
            ranges.insert(edges[i].to, (i as u32, j as u32));
            i = j;
        }
        let mut targets: Vec<_> = edges.iter().map(|e| (e.file, e.rf, e.to)).collect();
        rayon::slice::ParallelSliceMut::par_sort_unstable(&mut targets[..]);
        let mut possible: FxHashMap<Name, Vec<(u32, u32)>> = FxHashMap::default();
        for &(f, r) in &p.links.possible {
            let facts = &p.files[f as usize].facts;
            if let Some(n) = ref_name(facts, &facts.refs[r as usize]) {
                // PHP: a text that may name a function is no use of a method of that name.
                let n = if facts.php.is_some() && crate::php::is_word(facts, r) { !n } else { by_name(facts, n) };
                possible.entry(n).or_default().push((f, r));
            }
        }
        let mut bases: FxHashMap<Gid, Vec<Gid>> = FxHashMap::default();
        let mut derived: FxHashMap<Gid, Vec<Gid>> = FxHashMap::default();
        for &(m, b) in &p.links.overrides {
            bases.entry(m).or_default().push(b);
            derived.entry(b).or_default().push(m);
        }
        Graph { p, ranges, targets, possible, bases, derived }
    }

    pub fn p(&self) -> &'p Project {
        self.p
    }

    pub fn facts(&self, f: u32) -> &'p FileFacts {
        &self.p.files[f as usize].facts
    }

    pub fn path(&self, f: u32) -> &'p str {
        &self.p.files[f as usize].path
    }

    pub fn def(&self, g: Gid) -> &'p Def {
        &self.facts(g.file).defs[g.def as usize]
    }

    pub fn rf(&self, (f, r): (u32, u32)) -> &'p Ref {
        &self.facts(f).refs[r as usize]
    }

    /// Proven references to a definition, as (file, ref).
    pub fn uses(&self, g: Gid) -> impl Iterator<Item = (u32, u32)> + '_ {
        let (a, b) = self.ranges.get(&g).copied().unwrap_or((0, 0));
        self.p.links.edges[a as usize..b as usize].iter().map(|e| (e.file, e.rf))
    }

    /// C: the definition that a declaration in a header stands for, which has the uses.
    pub fn meant(&self, g: Gid) -> Gid {
        self.p.links.parts.get(&g).copied().filter(|_| self.facts(g.file).c.is_some()).unwrap_or(g)
    }

    /// What a reference means.
    /// All proven references of file `f`: (file, ref, definition), in order.
    pub fn targets_of(&self, f: u32) -> &[(u32, u32, Gid)] {
        let i = self.targets.partition_point(|t| t.0 < f);
        let n = self.targets[i..].partition_point(|t| t.0 == f);
        &self.targets[i..i + n]
    }

    pub fn targets(&self, f: u32, r: u32) -> impl Iterator<Item = Gid> + '_ {
        let i = self.targets.partition_point(|t| (t.0, t.1) < (f, r));
        self.targets[i..].iter().take_while(move |t| (t.0, t.1) == (f, r)).map(|t| t.2)
    }

    /// PHP: a function that may be called by its name in a text.
    pub fn by_text(&self, g: Gid) -> bool {
        let d = self.def(g);
        self.facts(g.file).php.is_some() && d.owner.is_none() && d.kind == Kind::Function
    }

    /// References that name `g` on a value whose type is not known.
    pub fn possible(&self, g: Gid) -> &[(u32, u32)] {
        let d = self.def(g);
        if self.by_text(g) {
            return self.possible.get(&!name(&d.name)).map_or(&[], |v| v);
        }
        let facts = self.facts(g.file);
        if d.owner.is_none() && d.kind != Kind::Method && facts.plain.is_none() {
            return &[];
        }
        self.possible.get(&by_name(facts, name(&d.name))).map_or(&[], |v| v)
    }

    /// The same for what is not there any more; `of` is where it was.
    pub fn possible_named(&self, of: (&Graph, Gid)) -> Vec<(u32, u32)> {
        let n = by_name(of.0.facts(of.1.file), name(&of.0.def(of.1).name));
        self.possible.get(&if of.0.by_text(of.1) { !n } else { n }).cloned().unwrap_or_default()
    }

    pub fn possible_word(&self, word: &str) -> Vec<(u32, u32)> {
        self.possible.get(&name(word)).cloned().unwrap_or_default()
    }

    pub fn is_possible(&self, f: u32, r: u32) -> bool {
        self.p.links.possible.binary_search(&(f, r)).is_ok()
    }

    pub fn is_partial(&self, u: (u32, u32)) -> bool {
        self.p.links.partial.binary_search(&u).is_ok()
    }

    /// The same member on base classes and interfaces.
    pub fn bases(&self, g: Gid) -> &[Gid] {
        self.bases.get(&g).map_or(&[], |v| v)
    }

    /// The same member on subclasses and implementations.
    pub fn derived(&self, g: Gid) -> &[Gid] {
        self.derived.get(&g).map_or(&[], |v| v)
    }

    pub fn is_test(&self, f: u32) -> bool {
        is_test_path(self.path(f))
    }

    /// What a definition is, in the words of its language.
    pub fn kind(&self, g: Gid) -> &'static str {
        match self.def(g).kind {
            Kind::Class if self.facts(g.file).go => "struct",
            Kind::Class if let Some(c) = self.facts(g.file).c.as_deref().filter(|c| !c.cpp) => {
                let union = c.recs.iter().any(|r| r.union && r.decl.is_some_and(|d| c.decls[d as usize].def == Some(g.def)));
                if union { "union" } else { "struct" }
            }
            k if self.facts(g.file).rust.is_some() => match k {
                Kind::Class => "struct",
                Kind::Interface => "trait",
                Kind::Namespace => "module",
                Kind::Property => "field",
                _ => k.label(),
            },
            k => k.label(),
        }
    }

    /// `Store.setState`, or a test's title path.
    pub fn title(&self, g: Gid) -> String {
        title(self.facts(g.file), g.def)
    }

    /// `src/store.ts:12`
    pub fn at(&self, g: Gid) -> String {
        match self.def(g).line {
            // A compiled class says nothing of lines.
            0 => self.path(g.file).into(),
            l => format!("{}:{l}", self.path(g.file)),
        }
    }

    /// Definitions a user might mean by `what`: `name`, `Owner.name`, `file:name`,
    /// `file:line`, or a file. Best matches only.
    pub fn find(&self, what: &str) -> Vec<Gid> {
        // PHP: `App\Store::save`, `Store::$items`, `$store->save`. `Foo::bar` of C++ and Rust is told
        // apart from `file:bar`; pytest writes its names so too, with the file before them.
        let what = what.trim().trim_end_matches("()");
        let plain = if what.contains(".py::") { what.into() } else { what.replace("::", ".").replace("->", ".").replace('$', "") };
        let what = match plain.rsplit_once('\\') {
            Some((_, last)) if self.p.own().iter().any(|f| f.facts.php.is_some()) => last,
            _ => &plain,
        };
        let what = what.trim_start_matches('.');
        let what = what.strip_prefix("crate.").unwrap_or(what);
        let (file, rest) = match what.rsplit_once(':') {
            Some((f, r)) if !f.is_empty() && !r.is_empty() => (Some(f), r),
            _ => (None, what),
        };
        let file_ok = |f: u32| file.is_none_or(|w| path_matches(self.path(f), w));
        if let (Some(_), Ok(line)) = (file, rest.parse::<u32>()) {
            // The innermost definition on that line.
            return (0..self.p.own().len() as u32).filter(|f| file_ok(*f)).filter_map(|f| self.at_line(f, line)).collect();
        }
        let parts: Vec<&str> = rest.split(['.', '#']).filter(|s| !s.is_empty()).collect();
        let Some(last) = parts.last() else {
            return vec![];
        };
        let mut best: Vec<Gid> = vec![];
        for fold in [false, true] {
            for (f, file) in self.p.own().iter().enumerate() {
                if !file_ok(f as u32) {
                    continue;
                }
                for (i, d) in file.facts.defs.iter().enumerate() {
                    let same = if fold { d.name.eq_ignore_ascii_case(last) } else { *d.name == **last };
                    if d.kind == Kind::Test || !same || file.facts.is_part(i as u32) {
                        continue;
                    }
                    let g = Gid { file: f as u32, def: i as u32 };
                    // In C, what a header declares and a source defines is one thing.
                    if file.facts.c.is_some() && self.p.links.parts.contains_key(&g) {
                        continue;
                    }
                    if parts.len() == 1 || ends_with_parts(&title(&file.facts, i as u32), &parts, fold) {
                        best.push(g);
                    }
                }
            }
            if !best.is_empty() {
                break;
            }
        }
        // A class and its constructors are of one name, and the class is meant.
        if best.len() > 1 && parts.len() == 1 {
            let classes: FxHashSet<Gid> = best.iter().copied().filter(|g| self.def(*g).kind == Kind::Class).collect();
            best.retain(|g| {
                let d = self.def(*g);
                let owner = d.owner.map(|def| Gid { file: g.file, def });
                d.kind == Kind::Class || !owner.is_some_and(|o| classes.contains(&o) && self.def(o).name == d.name)
            });
        }
        // Module-level and exported things first, tests last.
        best.sort_by_key(|g| (self.is_test(g.file), !self.def(*g).exported, self.def(*g).parent.is_some(), *g));
        best
    }

    /// The one module-level thing exported under this name, if there is one.
    pub fn find_exported(&self, n: &str) -> Option<Gid> {
        let mut found = self.p.own().iter().enumerate().filter(|(f, _)| !self.is_test(*f as u32)).flat_map(|(f, file)| {
            let hit = move |(_, d): &(usize, &Def)| d.exported && d.parent.is_none() && *d.name == *n;
            file.facts.defs.iter().enumerate().filter(hit).map(move |(i, _)| Gid { file: f as u32, def: i as u32 })
        });
        found.next()
    }

    pub fn at_line(&self, f: u32, line: u32) -> Option<Gid> {
        let defs = &self.facts(f).defs;
        (0..defs.len() as u32)
            .filter(|i| {
                let d = &defs[*i as usize];
                d.kind != Kind::Test && d.line <= line && line <= d.end_line
            })
            .min_by_key(|i| {
                let d = &defs[*i as usize];
                (d.end_line - d.line, std::cmp::Reverse(*i))
            })
            .map(|def| Gid { file: f, def })
    }

    /// Files whose path is, or ends with, `what`.
    pub fn find_files(&self, what: &str) -> Vec<u32> {
        (0..self.p.own().len() as u32).filter(|f| path_matches(self.path(*f), what)).collect()
    }

    /// Names close to one that was not found.
    pub fn similar(&self, what: &str) -> Vec<String> {
        let w = what.rsplit(['.', ':', '#']).next().unwrap_or(what).to_lowercase();
        let mut seen: FxHashSet<&str> = FxHashSet::default();
        let mut out: Vec<(usize, String)> = vec![];
        for f in self.p.own() {
            for d in &f.facts.defs {
                if d.kind == Kind::Test || !seen.insert(&d.name) {
                    continue;
                }
                let n = d.name.to_lowercase();
                let score = if n.contains(&w) || (n.len() > 3 && w.contains(&n)) {
                    n.len().abs_diff(w.len())
                } else {
                    let dist = distance(&n, &w);
                    if dist > w.len() / 3 {
                        continue;
                    }
                    10 + dist
                };
                out.push((score, d.name.to_string()));
            }
        }
        out.sort();
        out.into_iter().take(6).map(|(_, n)| n).collect()
    }

    /// Everything whose behaviour can depend on `from`, nearest first.
    /// Type-only references are left out: they cannot change what runs.
    pub fn reach(&self, from: &[Gid]) -> Reached {
        let mut seen: Reached = FxHashMap::default();
        let mut q: VecDeque<Node> = VecDeque::new();
        for g in from.iter().flat_map(|g| [*g, self.meant(*g)]) {
            if seen.insert(Node::Def(g), (0, None)).is_none() {
                q.push_back(Node::Def(g));
            }
        }
        while let Some(n) = q.pop_front() {
            let (d, _) = seen[&n];
            let Node::Def(g) = n else { continue };
            for m in self.dependents(g) {
                if let std::collections::hash_map::Entry::Vacant(e) = seen.entry(m) {
                    e.insert((d + 1, Some(n)));
                    q.push_back(m);
                }
            }
        }
        seen
    }

    /// One step of [`Self::reach`].
    pub fn dependents(&self, g: Gid) -> Vec<Node> {
        let d = self.def(g);
        let facts = self.facts(g.file);
        let mut out = vec![];
        let mut used = false;
        for u in self.uses(g) {
            let r = self.rf(u);
            if matches!(r.kind, RefKind::Type | RefKind::Import | RefKind::Export | RefKind::Key) {
                continue;
            }
            used = true;
            out.push(self.user(u));
        }
        // A library calls it, or the language does, without naming it here.
        let by_language = match () {
            _ if facts.py => d.name.starts_with("__") && d.name.ends_with("__"),
            _ if facts.go => matches!(&*d.name, "Error" | "String"),
            _ if facts.php.is_some() => d.name.starts_with("__") && !d.name.eq_ignore_ascii_case("__construct"),
            _ => matches!(&*d.name, "toString" | "toJSON" | "valueOf" | "then"),
        };
        let outward = d.owner.is_some() && (by_language || self.p.links.outward.contains(&g));
        used &= !outward;
        // `sort.Sort(ns)`: a value of a type that is not a struct is made without naming the type.
        if outward
            && facts.go
            && let Some(p) = d.parent.filter(|p| facts.defs[*p as usize].kind == Kind::Type)
        {
            let uses = self.uses(Gid { file: g.file, def: p });
            out.extend(uses.filter(|u| self.rf(*u).kind == RefKind::Type).map(|u| self.user(u)));
        }
        out.extend(self.bases(g).iter().map(|b| Node::Def(*b)));
        // What encloses a definition runs it, or hands it to whoever will.
        if let Some(p) = d.parent {
            let up = &facts.defs[p as usize];
            let owner_is_class = d.owner.is_some_and(|o| facts.defs[o as usize].kind == Kind::Class);
            let part_of = match up.kind {
                Kind::Class | Kind::Type if up.kind == Kind::Class || facts.go => {
                    (owner_is_class || facts.go)
                        && (matches!(&*d.name, "constructor" | "__construct" | "__init__" | "__new__" | "__post_init__")
                            || d.kind == Kind::Property
                            || !used)
                }
                Kind::Interface | Kind::Type | Kind::Namespace | Kind::Enum => false,
                _ => d.owner.is_none() || !used,
            };
            if part_of {
                let up = Gid { file: g.file, def: p };
                out.push(Node::Def(self.p.links.parts.get(&up).copied().unwrap_or(up)));
            }
        }
        out
    }

    /// The definition (or file) that contains a reference.
    pub fn user(&self, (f, r): (u32, u32)) -> Node {
        match self.facts(f).refs[r as usize].from {
            Some(def) => Node::Def(Gid { file: f, def }),
            None => Node::File(f),
        }
    }

    /// Files that load `f`, directly or not.
    pub fn loaders(&self, from: &[u32]) -> FxHashSet<u32> {
        let mut back: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        for (i, f) in self.p.own().iter().enumerate() {
            for d in f.dests.values() {
                if let crate::link::Dest::File(t) = d {
                    back.entry(*t).or_default().push(i as u32);
                }
            }
        }
        // A Go package loads as a whole.
        let dir = |f: u32| self.path(f).rsplit_once('/').map_or("", |(d, _)| d);
        let mut beside: FxHashMap<&str, Vec<u32>> = FxHashMap::default();
        for f in (0..self.p.own().len() as u32).filter(|f| self.facts(*f).go) {
            beside.entry(dir(f)).or_default().push(f);
        }
        let mut seen: FxHashSet<u32> = from.iter().copied().collect();
        let mut q: Vec<u32> = from.to_vec();
        while let Some(f) = q.pop() {
            if self.facts(f).go {
                for &g in beside.get(dir(f)).into_iter().flatten() {
                    if seen.insert(g) {
                        q.push(g);
                    }
                }
            }
            for &g in back.get(&f).into_iter().flatten() {
                if seen.insert(g) {
                    q.push(g);
                }
            }
        }
        seen
    }
}

pub fn title(f: &FileFacts, d: DefIx) -> String {
    let def = &f.defs[d as usize];
    // `TestStore::test_save`, as pytest writes it.
    if f.py && def.kind == Kind::Test {
        return match def.owner {
            Some(o) => format!("{}::{}", f.defs[o as usize].name, def.name),
            None => def.name.to_string(),
        };
    }
    // `tests::saves`, as cargo writes it.
    if f.rust.is_some() && def.kind == Kind::Test {
        let up = std::iter::successors(def.parent, |p| f.defs[*p as usize].parent).map(|p| &f.defs[p as usize]);
        let mut parts: Vec<&str> = up.filter(|d| d.kind == Kind::Namespace).map(|d| &*d.name).collect();
        parts.reverse();
        parts.push(&def.name);
        return parts.join("::");
    }
    let mut parts = vec![&*def.name];
    let mut at = if def.kind == Kind::Test { def.parent } else { def.owner.or(def.parent) };
    while let Some(p) = at {
        let up = &f.defs[p as usize];
        if (up.kind == Kind::Test) != (def.kind == Kind::Test) {
            break;
        }
        parts.push(&up.name);
        at = if def.kind == Kind::Test { up.parent } else { up.owner.or(up.parent) };
    }
    parts.reverse();
    let cpp = || f.c.as_ref().is_some_and(|c| c.cpp);
    parts.join(if def.kind == Kind::Test {
        " > "
    } else if cpp() {
        "::"
    } else {
        "."
    })
}

fn ends_with_parts(title: &str, parts: &[&str], fold: bool) -> bool {
    let title = title.replace("::", ".");
    let t: Vec<&str> = title.split('.').collect();
    t.len() >= parts.len()
        && t[t.len() - parts.len()..].iter().zip(parts).all(|(a, b)| if fold { a.eq_ignore_ascii_case(b) } else { a == b })
}

fn path_matches(path: &str, what: &str) -> bool {
    let what = what.trim_start_matches("./");
    path == what || (path.ends_with(what) && path[..path.len() - what.len()].ends_with('/'))
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let cost = prev + (x != *y) as usize;
            prev = row[j + 1];
            row[j + 1] = cost.min(row[j] + 1).min(prev + 1);
        }
    }
    row[b.len()]
}
