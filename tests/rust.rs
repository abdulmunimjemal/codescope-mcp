//! Rust: what `check` says after an edit of a small workspace, and when it says nothing.

use codescope::{answer, change, project};
use std::path::PathBuf;
use std::process::Command;

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn with(files: &[(&str, &str)]) -> Repo {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("codescope-check-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir.canonicalize().unwrap());
        files.iter().for_each(|(p, t)| r.write(p, t));
        r.git(&["init", "-q", "-b", "main"]);
        // Git for Windows rewrites files it checks out.
        r.git(&["config", "core.autocrlf", "false"]);
        r.commit();
        r
    }

    fn git(&self, args: &[&str]) {
        let set = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"];
        let ok = Command::new("git").arg("-C").arg(&self.0).args(set).args(args).status().unwrap().success();
        assert!(ok, "git {args:?}");
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "x"]);
    }

    fn write(&self, path: &str, text: &str) {
        let p = self.0.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn edit(&self, path: &str, from: &str, to: &str) {
        let t = self.read(path);
        assert!(t.contains(from), "{path} has no {from:?}");
        self.write(path, &t.replace(from, to));
    }

    fn undo(&self) {
        self.git(&["checkout", "-q", "--", "."]);
        self.git(&["clean", "-fdq"]);
    }

    fn check(&self) -> String {
        answer::check(&change::check(&self.0, None, None).unwrap(), false)
    }
}

/// The lines of one section of an answer.
fn section(text: &str, title: &str) -> String {
    let mut out = String::new();
    let mut on = false;
    for l in text.lines() {
        if !l.starts_with(' ') {
            on = l.starts_with(title);
        }
        if on {
            out += l;
            out.push('\n');
        }
    }
    out
}

fn quiet(text: &str) {
    for bad in ["BROKEN", "UNDECLARED", "NO SUCH", "DO NOT FIT", "MISSING A MEMBER"] {
        assert!(!text.contains(bad), "should not report {bad}:\n{text}");
    }
}

/// A workspace of two packages: a library, and a program that uses it under another name.
fn workspace() -> Repo {
    Repo::with(&[
        ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\nresolver = \"2\"\n\n[workspace.package]\nedition = \"2021\"\n"),
        (
            "crates/shop/Cargo.toml",
            "[package]\nname = \"shop-core\"\nversion = \"0.1.0\"\nedition.workspace = true\n\n[features]\nfast = []\n",
        ),
        (
            "crates/shop/src/lib.rs",
            "//! A shop.\nmod store;\npub mod text;\n#[path = \"odd/place.rs\"]\npub mod place;\n\npub use store::{Item, Kind, Memory, Store};\npub use text::*;\n",
        ),
        (
            "crates/shop/src/store.rs",
            "use std::collections::HashMap;\nuse std::fmt;\n\n#[derive(Debug, Clone, PartialEq)]\npub enum Kind {\n    Small,\n    Big { by: u32 },\n    Other(String),\n}\n\n#[derive(Debug, Clone)]\npub struct Item {\n    pub id: String,\n    pub size: u32,\n    pub kind: Kind,\n}\n\npub trait Store {\n    fn save(&mut self, item: Item) -> Result<u32, fmt::Error>;\n    fn load(&self, id: &str) -> Option<&Item>;\n    fn has(&self, id: &str) -> bool {\n        self.load(id).is_some()\n    }\n}\n\n#[derive(Default)]\npub struct Memory {\n    items: HashMap<String, Item>,\n}\n\nimpl Memory {\n    pub fn new() -> Self {\n        Self::default()\n    }\n    pub fn all(&self) -> impl Iterator<Item = &Item> {\n        self.items.values()\n    }\n}\n\nimpl Store for Memory {\n    fn save(&mut self, item: Item) -> Result<u32, fmt::Error> {\n        let size = item.size;\n        self.items.insert(item.id.clone(), item);\n        Ok(size)\n    }\n    fn load(&self, id: &str) -> Option<&Item> {\n        self.items.get(id)\n    }\n}\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn saves() {\n        let mut m = Memory::new();\n        let item = Item { id: \"a\".into(), size: 1, kind: Kind::Small };\n        assert_eq!(m.save(item).unwrap(), 1);\n    }\n}\n",
        ),
        (
            "crates/shop/src/text.rs",
            "pub trait Shorten {\n    fn shorten(&self, to: usize) -> &str;\n}\n\nimpl Shorten for str {\n    fn shorten(&self, to: usize) -> &str {\n        &self[..to.min(self.len())]\n    }\n}\n\npub const LONGEST: usize = 9;\n",
        ),
        ("crates/shop/src/odd/place.rs", "pub fn near(a: i32, b: i32) -> bool {\n    (a - b).abs() < 2\n}\n"),
        (
            "crates/app/Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nwares = { path = \"../shop\", package = \"shop-core\" }\n",
        ),
        (
            "crates/app/src/main.rs",
            "use wares::place::near;\nuse wares::{Item, Kind, Memory, Shorten, Store, LONGEST};\n\nstruct Desk {\n    store: Box<dyn Store>,\n}\n\nimpl Desk {\n    fn total(&self, ids: &[String]) -> u32 {\n        ids.iter().filter_map(|id| self.store.load(id)).map(|i| i.size).sum()\n    }\n}\n\nfn weight(k: &Kind) -> u32 {\n    match k {\n        Kind::Small => 1,\n        Kind::Big { by } => *by,\n        Kind::Other(_) => 0,\n    }\n}\n\nfn main() -> Result<(), std::fmt::Error> {\n    let mut memory = Memory::new();\n    memory.save(Item { id: \"a\".into(), size: 2, kind: Kind::Big { by: 3 } })?;\n    for item in memory.all() {\n        println!(\"{} {}\", item.id.shorten(LONGEST), weight(&item.kind));\n    }\n    let desk = Desk { store: Box::new(memory) };\n    println!(\"{}\", desk.total(&[\"a\".to_string()]));\n    if near(1, 2) {\n        println!(\"near\");\n    }\n    Ok(())\n}\n",
        ),
        (
            "crates/shop/tests/api.rs",
            "use shop_core::{Item, Kind, Memory, Store};\n\n#[test]\nfn loads() {\n    let mut m = Memory::new();\n    m.save(Item { id: \"b\".into(), size: 1, kind: Kind::Other(\"x\".into()) }).unwrap();\n    assert!(m.has(\"b\"));\n}\n",
        ),
    ])
}

#[test]
fn a_workspace() {
    let r = workspace();
    quiet(&r.check());
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());
    let store = "crates/shop/src/store.rs";

    // A field, through `Option<&Item>`, an iterator and a renamed crate.
    r.edit(store, "pub size: u32", "pub weight: u32");
    let t = r.check();
    for at in ["store.rs:42", "store.rs:58", "main.rs:10", "main.rs:24", "api.rs:6"] {
        assert!(t.contains(at), "{at}:\n{t}");
    }
    r.undo();

    // A method of a trait: its impl, and who calls it through `Box<dyn Store>`.
    r.edit(store, "    fn load(&self, id: &str) -> Option<&Item>;\n", "    fn find(&self, id: &str) -> Option<&Item>;\n");
    let t = r.check();
    assert!(section(&t, "MISSING A MEMBER").contains("find"), "{t}");
    assert!(t.contains("main.rs:10") && t.contains("has no such item"), "{t}");
    r.undo();

    // A new parameter.
    r.edit("crates/shop/src/odd/place.rs", "b: i32)", "b: i32, by: i32)");
    let t = r.check();
    assert!(section(&t, "CALLS THAT DO NOT FIT").contains("main.rs:30"), "{t}");
    r.undo();

    // A new required method, and a new field.
    r.edit(store, "pub trait Store {\n", "pub trait Store {\n    fn clear(&mut self);\n");
    assert!(section(&r.check(), "MISSING A MEMBER").contains("clear"), "{}", r.check());
    r.undo();
    r.edit(store, "    pub kind: Kind,\n", "    pub kind: Kind,\n    pub price: u32,\n");
    let t = r.check();
    assert!(t.contains("price") && t.contains("main.rs:24") && t.contains("api.rs:6"), "{t}");
    r.undo();

    // A variant, and one more to a `match`.
    r.edit(store, "    Small,\n", "    Tiny,\n");
    let t = r.check();
    assert!(t.contains("main.rs:16") && t.contains("store.rs:58"), "{t}");
    r.undo();

    // What is not shown any more, by itself or by `pub use`.
    r.edit("crates/shop/src/odd/place.rs", "pub fn near", "fn near");
    assert!(r.check().contains("main.rs:1"), "{}", r.check());
    r.undo();
    r.edit("crates/shop/src/lib.rs", "Kind, ", "");
    let t = r.check();
    assert!(t.contains("main.rs:2") && t.contains("api.rs:1"), "{t}");
    r.undo();

    // A trait nobody brings in: its methods are not there.
    r.edit("crates/app/src/main.rs", "Shorten, ", "");
    assert!(r.check().contains("shorten"), "{}", r.check());
    r.undo();

    // Newly written: a name, a method and a type there is not.
    r.edit("crates/app/src/main.rs", "    Ok(())\n", "    desk.close();\n    let k: Sort = nothing();\n    Ok(())\n");
    let t = r.check();
    assert!(t.contains("close") && t.contains("Sort") && t.contains("nothing"), "{t}");
    r.undo();

    // Which tests to run.
    r.edit(store, "        Ok(size)", "        Ok(size + 0)");
    let t = r.check();
    assert!(t.contains("cargo test -p shop-core"), "{t}");
    assert!(t.contains("saves") && t.contains("loads"), "{t}");
}

/// Code that compiles, of the kinds that are easily taken for wrong.
#[test]
fn no_objections() {
    let r = Repo::with(&[
        (
            "Cargo.toml",
            "[package]\nname = \"odd\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[features]\ndefault = [\"on\"]\non = []\noff = []\n",
        ),
        (
            "src/lib.rs",
            r#"use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::{self, Display};
use std::ops::{Deref, Index};
use std::path::{Path, PathBuf};
use std::rc::Rc;

macro_rules! getter {
    ($t:ident, $n:ident, $v:expr) => {
        impl $t {
            pub fn $n(&self) -> u32 { $v }
        }
    };
}

macro_rules! make {
    ($n:ident) => { mod $n { pub fn get() -> u32 { 1 } } };
}

macro_rules! check {
    ($a:expr, $b:expr) => { if $a != $b { return None; } };
}

pub struct Point { x: u32 }
getter!(Point, made, 7);
make!(built);

#[cfg(feature = "on")]
pub fn mode(a: u32) -> u32 { a }
#[cfg(not(feature = "on"))]
pub fn mode() -> u32 { 0 }

#[cfg(windows)]
mod sys { pub fn name() -> &'static str { "w" } }
#[cfg(not(windows))]
mod sys { pub fn name() -> &'static str { "u" } }

pub struct Wrap<T>(Rc<T>);
impl<T> Deref for Wrap<T> {
    type Target = T;
    fn deref(&self) -> &T { &self.0 }
}

pub struct Span(usize, usize);
impl Index<Span> for Point {
    type Output = str;
    fn index(&self, _: Span) -> &str { "ab" }
}

pub trait Shape {
    const SIDES: u32;
    type Unit: Display;
    fn unit(&self) -> Self::Unit;
    fn boxed(self: Box<Self>) -> u32 { Self::SIDES }
}

impl Shape for Point {
    const SIDES: u32 = 0;
    type Unit = String;
    fn unit(&self) -> String { format!("{:>1$}", self.x, 4) }
}

pub fn all<S: Shape>(shapes: &[S]) -> String where S::Unit: Clone {
    shapes.iter().map(|s| s.unit().clone().to_string()).collect::<Vec<_>>().join(", ")
}

pub fn few<const N: usize>(a: [u8; N]) -> usize {
    const M: usize = 3;
    let b: [u8; M] = [0; M];
    a.iter().chain(&b).filter(|x| **x > 1).count() + a.len()
}

pub fn path(p: Cow<Path>) -> PathBuf { p.join("a").with_extension("b") }

pub fn deep(w: &Wrap<Point>) -> Option<u32> {
    check!(w.x, 1);
    let mut seen: BTreeMap<&str, Vec<(u32, char)>> = BTreeMap::new();
    seen.entry("a").or_default().push((1, 'c'));
    for (k, v) in &mut seen {
        v.sort_by_key(|(n, _)| std::cmp::Reverse(*n));
        println!("{k} {0} {n}", v[0].0, n = v.len());
    }
    let (a, b) = seen.values().flatten().fold((0, 0), |(a, b), (n, _)| (a + n, b.max(*n)));
    let s = &w[Span(0, 1)];
    Some(w.made() + built::get() + mode(a) + b + s.len() as u32 + sys::name().len() as u32)
}

pub enum Tree { Leaf, Node(Box<Tree>, u32, Box<Tree>) }

impl Tree {
    pub fn sum(&self) -> u32 {
        use Tree::*;
        match self {
            Leaf => 0,
            Node(a, n, b) if *n > 0 => a.sum() + n + b.sum(),
            Node(..) => 0,
        }
    }
}

impl fmt::Display for Tree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Tree").field("sum", &self.sum()).finish()
    }
}

pub fn dynamic(all: Vec<Box<dyn Fn(u32) -> Result<u32, String> + Send>>) -> Result<u32, Box<dyn std::error::Error>> {
    let mut n = 0;
    for f in all { n = f(n)?.saturating_add(1); }
    let text: String = n.to_string().chars().rev().collect();
    Ok(text.trim().parse::<u32>()?.pow(2))
}

pub fn async_too() -> impl std::future::Future<Output = Option<String>> {
    async { let s = async { Some("a") }.await?; Some(s.to_uppercase()) }
}
"#,
        ),
    ]);
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());
    // Nor where all of it is new.
    let t = r.read("src/lib.rs");
    r.write("src/lib.rs", "");
    r.commit();
    r.write("src/lib.rs", &t);
    quiet(&r.check());

    // What a macro makes goes with what was given to it.
    r.commit();
    r.edit("src/lib.rs", "getter!(Point, made, 7);", "getter!(Point, done, 7);");
    let t = r.check();
    assert!(t.contains("nothing called `made`") && !t.contains("`built`") && !t.contains("`get`"), "{t}");
    r.undo();

    // Of two `let`s the one for this machine is meant.
    r.write(
        "src/both.rs",
        "pub struct A;\npub struct B;\nimpl A { pub fn stop(&self, a: u32) {} }\nimpl B { pub fn stop(&self) {} }\npub fn f() {\n    #[cfg(not(windows))]\n    let t = A;\n    #[cfg(windows)]\n    let t = B;\n    #[cfg(not(windows))]\n    t.stop(1);\n    #[cfg(windows)]\n    t.stop();\n}\n",
    );
    r.edit("src/lib.rs", "macro_rules! getter", "pub mod both;\nmacro_rules! getter");
    quiet(&r.check());
    r.undo();

    // One form for this build changes, the other stays.
    r.edit("src/lib.rs", "pub fn mode(a: u32) -> u32 { a }", "pub fn mode(a: u32, b: u32) -> u32 { a + b }");
    let t = r.check();
    assert!(section(&t, "CALLS THAT DO NOT FIT").contains("mode"), "{t}");
}

/// Code that compiles, from projects where something was wrongly objected to.
#[test]
fn once_mistaken() {
    let r = Repo::with(&[
        ("Cargo.toml", "[workspace]\nmembers = [\"app\", \"watch\"]\nresolver = \"2\"\n"),
        ("watch/Cargo.toml", "[package]\nname = \"watch\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        ("watch/src/lib.rs", "pub fn channel(a: u32) -> u32 { a }\n"),
        (
            "app/Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nwatch = { path = \"../watch\" }\nnowhere = \"9\"\n",
        ),
        (
            "app/src/lib.rs",
            r#"mod types;
pub mod far;
nowhere::one_of! { extern crate lexer or other_lexer; }
"#,
        ),
        // Nobody can say what `nowhere` has, only that it goes before what is further out.
        (
            "app/src/far.rs",
            r#"use nowhere::watch;

pub fn f() -> u32 { let (a, b) = watch::channel(); lexer::go(a, b) }

pub mod inner {
    nowhere::bindgen!({ world: "x" });
    pub fn g() { let _ = watch::Sender::new(); }
}

#[nowhere::extension(pub trait Longer)]
impl u32 { fn longer(&self) -> u32 { *self } }

pub fn named(a: Option<u32>) -> usize {
    let mut n = match a {
        Some(a) => nowhere::Name::new(a),
        None => {
            nowhere::abort!("none");
        }
    };
    n.value().len()
}

pub struct Held(u32);
impl nowhere::Save for Held { fn save(&self) { self.0.save() } }

pub mod user { use super::Longer; pub fn h() -> u32 { 1.longer() } }
"#,
        ),
        (
            "app/src/types.rs",
            r#"use std::cfg;
use std::fmt;
use std::ops::{Range, RangeInclusive};
use std::sync::Arc;

pub trait Sorted<T> { fn sorted(&self) -> Self; }
impl<T: Ord + Clone> Sorted<T> for Range<T> {
    fn sorted(&self) -> Self { self.start.clone().min(self.end.clone())..self.end.clone() }
}

pub trait Iter2: Iterator {
    fn sorted(self) -> std::vec::IntoIter<Self::Item> where Self: Sized { self.collect::<Vec<_>>().into_iter() }
}
impl<I: Iterator> Iter2 for I {}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Row { pub at: u32 }
pub fn first(r: Range<Row>) -> u32 { r.sorted().start.at }

pub struct Job { name: String }
impl Job {
    pub fn global() -> Arc<Job> { Arc::new(Job { name: String::new() }) }
    pub fn start(self: &Arc<Self>, by: &str) -> usize { self.name.len() + by.len() }
}
pub fn odd() -> bool { cfg!(windows) }
pub fn run() -> usize { Job::global().start("a") }

pub fn total<I>(all: I) -> u32 where I: IntoIterator<Item: Into<u32>> {
    all.into_iter().map(|x| x.into()).sum()
}

pub trait Wrap { type Out<T>; fn wrap<T>(t: T) -> Self::Out<T>; }
pub struct Plain;
impl Wrap for Plain { type Out<T> = T; fn wrap<T>(t: T) -> T { t } }
pub fn wrapped() -> u32 { let r: <Plain as Wrap>::Out<Row> = Plain::wrap(Row { at: 1 }); r.at }

pub fn sort(all: &mut [impl AsRef<Row>]) { all.reverse(); }
impl AsRef<Row> for Row { fn as_ref(&self) -> &Row { self } }
pub fn find() -> Option<usize> {
    let mut all: Vec<_> = [1, 2].iter().map(|n| Row { at: *n }).collect();
    sort(&mut all);
    all.iter().position(|r| r.at == 1)
}

extern "C" { fn printf(format: *const i8, ...,) -> i32; }

impl fmt::Debug for Job {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let _: RangeInclusive<u32> = 0..=1;
        f.debug_struct("Job").field("rest", &..).finish()
    }
}
"#,
        ),
        // A sample that no crate has.
        ("app/samples/odd.rs", "fn f() { self::gone(); nothing() }\n"),
    ]);
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());
}
