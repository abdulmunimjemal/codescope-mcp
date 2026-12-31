//! How good is `codescope check` at finding what an edit breaks in Rust?
//! Makes one deliberate edit at a time in a scratch copy of a project and compares the
//! reported lines with the new errors `cargo check` finds. What may be edited is found with
//! `syn`, so that a mistake of codescope's own reader cannot hide itself.
//!
//!   codescope-bench-rust GIT_PROJECT CODESCOPE COUNT SEED
//!
//! `cargo check` runs build scripts and procedural macros. BOX says what to run it with, such
//! as a script that starts it without a network and lets it write to one folder only.

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use syn::spanned::Spanned;
use syn::visit::{self, Visit};

/// Errors that say "this name, member, argument or required item is wrong".
const OURS: &str = " E0425 E0412 E0432 E0433 E0405 E0407 E0437 E0438 E0404 E0423 E0424 E0531 E0532 E0574 E0573 E0576 E0583 E0599 E0609 E0610 E0560 \
E0559 E0026 E0027 E0063 E0061 E0057 E0107 E0046 E0004 E0005 E0603 E0616 E0624 E0451 E0050 E0053 E0185 E0186 E0195 E0220 E0364 E0365 E0191 E0023 E0769 E0618 ";

struct Edit {
    kind: &'static str,
    name: String,
    file: String,
    from: usize,
    to: usize,
    by: String,
}

#[derive(Clone, PartialEq)]
struct Err {
    code: String,
    text: String,
}

type Errors = BTreeMap<(String, u32), Vec<Err>>;

struct Find<'a> {
    file: &'a str,
    text: &'a str,
    out: Vec<Edit>,
    in_test: bool,
}

impl Find<'_> {
    fn put(&mut self, kind: &'static str, name: impl ToString, from: usize, to: usize, by: impl Into<String>) {
        if !self.in_test {
            self.out.push(Edit { kind, name: name.to_string(), file: self.file.into(), from, to, by: by.into() });
        }
    }

    fn rename(&mut self, id: &syn::Ident) {
        let r = id.span().byte_range();
        let old = &self.text[r.clone()];
        if old != "main" && old != "_" {
            let new = if old.chars().any(|c| c.is_lowercase()) && !old.starts_with(|c: char| c.is_uppercase()) {
                format!("{old}_renamed")
            } else if old.chars().any(|c| c.is_lowercase()) {
                format!("{old}Renamed")
            } else {
                format!("{old}_RENAMED")
            };
            self.put("rename", id, r.start, r.end, new);
        }
    }

    /// With the comma after it.
    fn drop_member(&mut self, id: &syn::Ident, r: std::ops::Range<usize>) {
        let rest = &self.text[r.end..];
        let comma = rest.len() - rest.trim_start().len();
        let end = if rest.trim_start().starts_with(',') { r.end + comma + 1 } else { r.end };
        self.put("delete member", id, r.start, end, "");
    }

    fn vis(&mut self, id: impl ToString, v: &syn::Visibility) {
        let r = v.span().byte_range();
        if !matches!(v, syn::Visibility::Inherited) {
            self.put("unexport", id, r.start, r.end + 1, "");
        }
    }

    fn sig(&mut self, s: &syn::Signature) {
        if s.variadic.is_none() && s.ident != "main" {
            let close = s.paren_token.span.close().byte_range().start;
            let comma = if s.inputs.is_empty() || s.inputs.trailing_punct() { "" } else { ", " };
            self.put("new parameter", &s.ident, close, close, format!("{comma}added: String"));
        }
    }

    fn uses(&mut self, t: &syn::UseTree, only: Option<std::ops::Range<usize>>) {
        match t {
            syn::UseTree::Path(p) => self.uses(&p.tree, only),
            syn::UseTree::Name(n) => {
                if let Some(r) = only {
                    self.put("dropped import", &n.ident, r.start, r.end, "");
                }
            }
            syn::UseTree::Group(g) if g.items.len() > 1 => {
                for (i, x) in g.items.iter().enumerate() {
                    if let syn::UseTree::Name(n) = x {
                        let r = n.span().byte_range();
                        let at = |i: usize| g.items[i].span().byte_range();
                        let (from, to) = if i + 1 == g.items.len() { (at(i - 1).end, r.end) } else { (r.start, at(i + 1).start) };
                        self.put("dropped import", &n.ident, from, to, "");
                    } else {
                        self.uses(x, None);
                    }
                }
            }
            _ => {}
        }
    }
}

fn is_test(attrs: &[syn::Attribute]) -> bool {
    attrs.iter().any(|a| {
        let last = a.path().segments.last().map(|s| s.ident.to_string()).unwrap_or_default();
        last == "test" || last == "bench" || last == "cfg" && matches!(&a.meta, syn::Meta::List(l) if l.tokens.to_string().contains("test"))
    })
}

impl<'a> Visit<'a> for Find<'_> {
    fn visit_item(&mut self, i: &'a syn::Item) {
        use syn::Item::*;
        let (attrs, id, vis) = match i {
            Const(x) => (&x.attrs, Some(&x.ident), Some(&x.vis)),
            Enum(x) => (&x.attrs, Some(&x.ident), Some(&x.vis)),
            Fn(x) => (&x.attrs, Some(&x.sig.ident), Some(&x.vis)),
            Mod(x) => (&x.attrs, None, Some(&x.vis)),
            Static(x) => (&x.attrs, Some(&x.ident), Some(&x.vis)),
            Struct(x) => (&x.attrs, Some(&x.ident), Some(&x.vis)),
            Trait(x) => (&x.attrs, Some(&x.ident), Some(&x.vis)),
            Type(x) => (&x.attrs, Some(&x.ident), Some(&x.vis)),
            Union(x) => (&x.attrs, Some(&x.ident), Some(&x.vis)),
            Use(x) => (&x.attrs, None, None),
            Impl(x) => (&x.attrs, None, None),
            _ => return visit::visit_item(self, i),
        };
        let was = self.in_test;
        self.in_test |= is_test(attrs);
        if let Some(id) = id {
            self.rename(id);
        }
        if let Some(v) = vis {
            self.vis(id.map_or("mod".into(), |i| i.to_string()), v);
        }
        match i {
            Fn(x) => self.sig(&x.sig),
            Use(x) => {
                let only = x.span().byte_range();
                self.uses(&x.tree, Some(only));
            }
            Struct(x) => {
                if let syn::Fields::Named(f) = &x.fields {
                    let at = f.brace_token.span.open().byte_range().end;
                    self.put("new required member", &x.ident, at, at, "\n    added_member: String,\n");
                }
            }
            Trait(x) => {
                let at = x.brace_token.span.open().byte_range().end;
                self.put("new required member", &x.ident, at, at, "\n    fn added_member(&self);\n");
            }
            _ => {}
        }
        visit::visit_item(self, i);
        self.in_test = was;
    }

    fn visit_field(&mut self, f: &'a syn::Field) {
        if let Some(id) = &f.ident {
            self.rename(id);
            self.drop_member(id, f.span().byte_range());
        }
        visit::visit_field(self, f);
    }

    fn visit_variant(&mut self, v: &'a syn::Variant) {
        self.rename(&v.ident);
        self.drop_member(&v.ident, v.span().byte_range());
        visit::visit_variant(self, v);
    }

    fn visit_impl_item_fn(&mut self, f: &'a syn::ImplItemFn) {
        let was = self.in_test;
        self.in_test |= is_test(&f.attrs);
        self.rename(&f.sig.ident);
        self.sig(&f.sig);
        self.drop_member(&f.sig.ident, f.span().byte_range());
        visit::visit_impl_item_fn(self, f);
        self.in_test = was;
    }

    fn visit_trait_item_fn(&mut self, f: &'a syn::TraitItemFn) {
        self.rename(&f.sig.ident);
        self.sig(&f.sig);
        self.drop_member(&f.sig.ident, f.span().byte_range());
        visit::visit_trait_item_fn(self, f);
    }

    fn visit_expr_method_call(&mut self, m: &'a syn::ExprMethodCall) {
        let r = m.method.span().byte_range();
        self.put("invented member", &m.method, r.start, r.end, format!("{}_invented", m.method));
        visit::visit_expr_method_call(self, m);
    }

    fn visit_expr_field(&mut self, m: &'a syn::ExprField) {
        if let syn::Member::Named(n) = &m.member {
            let r = n.span().byte_range();
            self.put("invented member", n, r.start, r.end, format!("{n}_invented"));
        }
        visit::visit_expr_field(self, m);
    }
}

/// Lines of the smallest statement or field around a line.
struct Around {
    line: u32,
    best: Option<(u32, u32)>,
}

impl Around {
    fn see(&mut self, s: proc_macro2::Span) {
        let (a, b) = (s.start().line as u32, s.end().line as u32);
        if (a..=b).contains(&self.line) && self.best.is_none_or(|x| b - a < x.1 - x.0) {
            self.best = Some((a, b));
        }
    }
}

impl<'a> Visit<'a> for Around {
    fn visit_stmt(&mut self, s: &'a syn::Stmt) {
        self.see(s.span());
        visit::visit_stmt(self, s);
    }
}

struct Bench {
    root: PathBuf,
    /// Files of each target, by its first file and whether it is built for tests.
    parts: HashMap<String, BTreeSet<String>>,
    /// Targets whose code for tests was looked at in the last run, whatever came of it.
    tested: HashSet<String>,
}

impl Bench {
    /// What the compiler says, the targets it got through, and those it did not.
    fn check(&mut self, learn: bool) -> (Errors, HashSet<String>) {
        let boxed = std::env::var("BOX").unwrap_or_default();
        let mut words = boxed.split_whitespace().chain(["cargo", "check", "--offline", "--workspace", "--all-targets", "--keep-going", "--message-format=json"]);
        let extra = std::env::var("CARGO_MORE").unwrap_or_default();
        let out = Command::new(words.next().expect("a command"))
            .args(words)
            .args(extra.split_whitespace())
            .current_dir(&self.root)
            .stdin(Stdio::null())
            .output()
            .expect("cargo check");
        self.tested.clear();
        let failed: HashSet<String> = String::from_utf8_lossy(&out.stderr)
            .lines()
            .filter(|l| l.contains("could not compile") && l.contains(" test)"))
            .filter_map(|l| Some(l.split('`').nth(1)?.replace('-', "_")))
            .collect();
        let mut errors = Errors::new();
        let mut seen = HashSet::new();
        for l in String::from_utf8_lossy(&out.stdout).lines() {
            let Ok(v) = serde_json::from_str::<Value>(l) else { continue };
            let src = v["target"]["src_path"].as_str().unwrap_or("");
            let Some(src) = self.rel(src) else { continue };
            let called = v["target"]["name"].as_str().unwrap_or("").replace('-', "_");
            if v["profile"]["test"] == true || failed.contains(&called) {
                self.tested.insert(src.clone());
            }
            match v["reason"].as_str() {
                Some("compiler-artifact") => {
                    seen.insert(src.clone());
                    if learn {
                        for f in v["filenames"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                            let p = Path::new(f);
                            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                            let d = p.with_file_name(format!("{}.d", stem.strip_prefix("lib").unwrap_or(stem)));
                            let Ok(t) = std::fs::read_to_string(d) else { continue };
                            let files = t.lines().filter_map(|l| l.strip_suffix(':')).filter(|f| f.ends_with(".rs"));
                            let files: Vec<String> = files.map(|f| self.rel(f).unwrap_or(f.to_string())).collect();
                            self.parts.entry(src.clone()).or_default().extend(files);
                        }
                    }
                }
                Some("compiler-message") if v["message"]["level"] == "error" => {
                    seen.insert(src);
                    let m = &v["message"];
                    let code = m["code"]["code"].as_str().unwrap_or("").to_string();
                    let text = m["message"].as_str().unwrap_or("").to_string();
                    for s in m["spans"].as_array().into_iter().flatten().filter(|s| s["is_primary"] == true) {
                        // Inside a macro: where that was called.
                        let mut s = s;
                        while !s["expansion"]["span"].is_null() {
                            s = &s["expansion"]["span"];
                        }
                        let at = (s["file_name"].as_str().unwrap_or("").to_string(), s["line_start"].as_u64().unwrap_or(0) as u32);
                        // A wrong count is shown at the parameters, which may stand below the name.
                        let at = if code == "E0050" { (at.0.clone(), self.head(&at.0, at.1)) } else { at };
                        let all = errors.entry(at).or_default();
                        let e = Err { code: code.clone(), text: text.clone() };
                        if !all.contains(&e) {
                            all.push(e);
                        }
                    }
                }
                _ => {}
            }
        }
        (errors, seen)
    }

    /// The line with the `fn` that the parameters on this line belong to.
    fn head(&self, file: &str, line: u32) -> u32 {
        let text = std::fs::read_to_string(self.root.join(file)).unwrap_or_default();
        let lines: Vec<&str> = text.lines().take(line as usize).collect();
        lines.iter().rposition(|l| l.contains("fn ")).map_or(line, |i| i as u32 + 1)
    }

    fn rel(&self, p: &str) -> Option<String> {
        Path::new(p).strip_prefix(&self.root).ok().map(|p| p.to_string_lossy().into_owned())
    }
}

fn line_of(text: &str, at: usize) -> u32 {
    text[..at].matches('\n').count() as u32 + 1
}

fn places(v: &Value, key: &str, how: &mut HashMap<(String, u32), String>) -> BTreeSet<(String, u32)> {
    let mut out = BTreeSet::new();
    for x in v[key].as_array().into_iter().flatten().filter(|x| x["problem"] != "follows") {
        if let (Some(f), Some(l)) = (x["file"].as_str(), x["line"].as_u64()) {
            let at = (f.to_string(), l as u32);
            how.entry(at.clone()).or_insert_with(|| format!("{} {}", x["problem"].as_str().unwrap_or(key), x["what"].as_str().or(x["name"].as_str()).unwrap_or("")));
            out.insert(at);
        }
    }
    out
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let root = std::fs::canonicalize(&a[0]).expect("project");
    let (count, mut s): (usize, u32) = (a[2].parse().expect("count"), a[3].parse::<u32>().expect("seed").wrapping_mul(2654435761));
    let mut rnd = |n: usize| {
        s = s.wrapping_mul(1664525).wrapping_add(1013904223);
        (s as u64 * n as u64 >> 32) as usize
    };
    let mut b = Bench { root: root.clone(), parts: HashMap::new(), tested: HashSet::new() };
    let (was, _) = b.check(true);
    let testable = b.tested.clone();
    let built: BTreeSet<String> = b.parts.values().flatten().cloned().collect();
    let listed = Command::new("git").arg("-C").arg(&root).args(["ls-files", "*.rs"]).output().expect("git");
    let mut kinds: BTreeMap<&str, Vec<Edit>> = BTreeMap::new();
    for f in String::from_utf8_lossy(&listed.stdout).lines() {
        let odd = |d: &str| matches!(d, "tests" | "test" | "examples" | "benches" | "docs") || d.contains("bench") || d.contains("fuzz");
        if !built.contains(f) || f.split('/').rev().skip(1).any(odd) || f.ends_with("tests.rs") || f.ends_with("build.rs") {
            continue;
        }
        let text = std::fs::read_to_string(root.join(f)).expect("source");
        let Ok(tree) = syn::parse_file(&text) else { continue };
        let mut find = Find { file: f, text: &text, out: vec![], in_test: false };
        find.visit_file(&tree);
        for e in find.out {
            kinds.entry(e.kind).or_default().push(e);
        }
    }
    println!("{} errors before, {} files built, edits to choose from: {}", was.len(), built.len(), kinds.iter().map(|(k, v)| format!("{k} {}", v.len())).collect::<Vec<_>>().join(", "));
    let names: Vec<&str> = kinds.keys().copied().collect();
    let mut score: BTreeMap<&str, [usize; 10]> = BTreeMap::new();
    let mut detail: Vec<String> = vec![];
    let mut took: Vec<u128> = vec![];
    let mut skipped = 0;
    for i in 0..count {
        let pool = &kinds[names[i % names.len()]];
        let e = &pool[rnd(pool.len())];
        let at = root.join(&e.file);
        let old = std::fs::read_to_string(&at).expect("source");
        let new = format!("{}{}{}", &old[..e.from], e.by, &old[e.to..]);
        let line = line_of(&old, e.from);
        let added = e.by.matches('\n').count() as i64 - old[e.from..e.to].matches('\n').count() as i64;
        std::fs::write(&at, &new).expect("edit");
        let t = std::time::Instant::now();
        let said = Command::new(&a[1]).args(["check", "--json", "--root"]).arg(&root).output().expect("codescope");
        took.push(t.elapsed().as_millis());
        let (now, seen) = b.check(false);
        std::fs::write(&at, &old).expect("put back");
        let said: Value = serde_json::from_slice(&said.stdout).unwrap_or(Value::Null);
        if said.is_null() {
            detail.push(format!("NO ANSWER {} {}:{line} {}", e.kind, e.file, e.name));
        }
        let mut all: BTreeMap<(String, u32), Err> = BTreeMap::new();
        for (k, v) in now {
            let before = if k.0 == e.file && k.1 > line { (k.0.clone(), (k.1 as i64 - added) as u32) } else { k.clone() };
            let before = was.get(&before).cloned().unwrap_or_default();
            let fresh: Vec<Err> = v.into_iter().filter(|m| !before.contains(m)).collect();
            if let Some(m) = fresh.iter().find(|m| is_ours(m)).or(fresh.first()) {
                all.insert(k, m.clone());
            }
        }
        let want: BTreeSet<(String, u32)> = all.iter().filter(|x| is_ours(x.1)).map(|x| x.0.clone()).collect();
        let mut how = HashMap::new();
        let mut got = places(&said, "problems", &mut how);
        got.extend(places(&said, "syntax_errors", &mut how));
        let mut soft = places(&said, "unsure", &mut how);
        soft.extend(got.iter().cloned());
        // What depends on a crate with an error is not looked at, and where a name cannot be
        // resolved the types are not. Nor are the rest of a statement and a file it knew nothing of.
        let looked: HashSet<&String> = b.parts.iter().filter(|p| seen.contains(p.0)).flat_map(|p| p.1).collect();
        let early = all.values().any(|m| " E0425 E0412 E0432 E0433 E0405 E0407 E0437 E0438 E0404 E0423 E0531 E0532 E0574 E0573 E0576 E0603 E0364 E0365 ".contains(&format!(" {} ", m.code)));
        let before = got.len();
        got.retain(|k| {
            if all.contains_key(k) {
                return true;
            }
            let text = if k.0 == e.file { new.clone() } else { std::fs::read_to_string(root.join(&k.0)).unwrap_or_default() };
            let mut near = Around { line: k.1, best: None };
            if let Ok(t) = syn::parse_file(&text) {
                near.visit_file(&t);
            }
            let shares = near.best.is_some_and(|(x, y)| (x..=y).any(|l| all.contains_key(&(k.0.clone(), l))));
            let late = early && !how[k].starts_with("undeclared") && !how[k].starts_with("import");
            // Tests of a library may need what depends on that library, and are not built without.
            let test = text.lines().position(|l| l.trim_start().starts_with("#[cfg(test)]")).is_some_and(|l| k.1 as usize > l);
            let unseen = |src: &&String| testable.contains(*src) && !b.tested.contains(*src);
            let untested = test && b.parts.iter().filter(|p| p.1.contains(&k.0)).map(|p| p.0).any(|src| unseen(&src));
            looked.contains(&k.0) && !shares && !late && !untested
        });
        skipped += before - got.len();
        // edits, broke, noticed, want, hit, told, said, right, quiet, cried
        let n = score.entry(e.kind).or_default();
        let hit = want.intersection(&got).count();
        n[0] += 1;
        n[3] += want.len();
        n[4] += hit;
        n[5] += want.intersection(&soft).count();
        n[6] += got.len();
        n[7] += got.iter().filter(|k| all.contains_key(k)).count();
        if !want.is_empty() {
            n[1] += 1;
            n[2] += (hit > 0) as usize;
        } else if all.is_empty() {
            n[8] += 1;
            n[9] += !got.is_empty() as usize;
        }
        let what = format!("{} {}:{line} {}:", e.kind, e.file, e.name);
        let brief = |k: &(String, u32)| format!("{}:{} {} {}", k.0, k.1, all[k].code, all[k].text.replace('\n', " "));
        if let (Some(k), 0) = (want.first(), hit) {
            detail.push(format!("UNNOTICED {what} {}", brief(k)));
        }
        detail.extend(want.iter().filter(|k| !soft.contains(k)).map(|k| format!("MISS  {what} {}", brief(k))));
        detail.extend(got.iter().filter(|k| !all.contains_key(k)).map(|k| format!("FALSE {what} {}:{} {}", k.0, k.1, how[k])));
    }
    took.sort_unstable();
    let name = root.file_name().and_then(|n| n.to_str()).unwrap_or("");
    println!("{name}  {count} edits, {} ms per check, {skipped} lines not judged", took.get(took.len() / 2).unwrap_or(&0));
    let pc = |a: usize, b: usize| if b == 0 { "    -".into() } else { format!("{:5.1}", 100.0 * a as f64 / b as f64) };
    let line = |k: &str, v: &[usize; 10]| {
        println!(
            "{k:<20} edits {:4}  noticed {} of {}  lines {:5} found {} (+unsure {})  reported {:5} right {}  harmless edits {}, false alarms {}",
            v[0], pc(v[2], v[1]), v[1], v[3], pc(v[4], v[3]), pc(v[5], v[3]), v[6], pc(v[7], v[6]), v[8], v[9]
        );
    };
    let mut sum = [0; 10];
    for (k, v) in &score {
        line(k, v);
        (0..10).for_each(|i| sum[i] += v[i]);
    }
    line("ALL", &sum);
    let keys = ["edits", "broke", "noticed", "want", "hit", "told", "said", "right", "quiet", "cried"];
    println!("JSON {{{}}}", keys.iter().zip(sum).map(|(k, n)| format!("\"{k}\":{n}")).collect::<Vec<_>>().join(","));
    detail.iter().for_each(|d| println!("{d}"));
}

/// Without a code it is about how the text reads.
fn is_ours(e: &Err) -> bool {
    OURS.contains(&format!(" {} ", e.code)) && !e.code.is_empty()
}
