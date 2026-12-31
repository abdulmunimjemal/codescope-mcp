//! PHP. Which file a name belongs to is decided by namespaces and `use` alone, so the
//! reader (`read.rs`) writes every name out in full. What a variable holds depends on the
//! way that leads to a line, so the reader follows assignments and checks as it goes and
//! notes for each use the values that can arrive there. The linker (`link.rs`) works out
//! what those are. What is not known for sure is never said to be missing.

use crate::facts::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::Arc;

pub mod composer;
pub mod doc;
pub mod link;
pub mod read;

pub type Ix = u32;

/// Is this file read as PHP?
pub fn is_php(path: &str) -> bool {
    path.ends_with(".php") || path.ends_with(".phtml")
}

/// A class or function by its whole name, however it is spelled.
pub fn key(whole: &str) -> u64 {
    let s = whole.trim_start_matches('\\');
    if s.bytes().any(|b| b.is_ascii_uppercase()) { name(&s.to_ascii_lowercase()) } else { name(s) }
}

/// A constant by its whole name, of which only the namespace may be spelled in other ways.
pub fn const_key(whole: &str) -> u64 {
    match whole.trim_start_matches('\\').rsplit_once('\\') {
        Some((space, n)) => name(&format!("{}\\{n}", space.to_ascii_lowercase())),
        None => name(whole.trim_start_matches('\\')),
    }
}

#[derive(Debug, Clone)]
pub enum E {
    Unknown,
    /// A plain value or an array of which nothing more is known.
    Plain,
    /// `$this`, in class `.0`. In a closure (`.1`) it may be bound to something else.
    This(Ix, bool),
    /// The class of that name itself, as in `Foo::bar()`.
    Class(u64),
    /// `self`, `static` or `parent` in class `.0`.
    Own(Ix, Own),
    New(Ix),
    Prop(Ix, Name),
    SProp(Ix, Name),
    /// `Foo::BAR`
    Const(Ix, Name),
    /// `$x->foo()`, with the call's number.
    Method(Ix, Name, Ix),
    SMethod(Ix, Name, Ix),
    /// A function in this namespace or else of this name everywhere.
    Call(u64, u64, Ix),
    /// `$f()`
    Invoke(Ix),
    Closure(Ix),
    /// A constant, looked for like a function.
    Global(u64, u64),
    /// Any of these, whichever way led here.
    Any(Vec<Ix>),
    /// One element of what is gone through.
    Each(Ix),
    /// `$x['a']`, `$x[$i]`
    At(Ix),
    ArrayOf(Vec<Ix>),
    /// Parameter `.1` of function `.0`.
    Param(Ix, Ix),
    As(Ix),
    /// Known to be of type `.1`.
    Is(Ix, Ix),
    /// Known not to be.
    Not(Ix, Ix),
    /// Asked whether it has some member: it may have more than its class says.
    Loose(Ix),
    /// Most likely this, but some code that is not followed may know better.
    Soft(Ix),
    /// `.1`, unless call `.0` never comes back.
    Unless(Ix, Ix),
    /// `.0` if that says anything, else `.1`.
    Known(Ix, Ix),
    /// `.0`, unless call `.1` takes its argument `.2` by reference.
    Handed(Ix, Ix, Ix),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Own {
    Itself,
    Late,
    Parent,
}

#[derive(Debug, Clone)]
pub enum T {
    Unknown,
    Plain,
    /// `null`, `false`: nothing is asked of these.
    Nil,
    /// Never comes back.
    Never,
    Class(u64, Box<[Ix]>),
    Own(Ix, Own),
    This(Ix),
    Array(Ix),
    Union(Box<[Ix]>),
    Both(Box<[Ix]>),
    /// `class-string<T>`
    Name(Ix),
    /// A `@template` of the function or class at hand.
    Param(Name),
    /// `callable(..): T`
    Fn(Ix),
    /// Only a comment says so.
    Said(Ix),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Class,
    Abstract,
    Interface,
    Trait,
    Enum,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, PartialOrd, Ord)]
pub enum Seen {
    #[default]
    Public,
    Protected,
    Private,
}

/// A class it is made from: its name, and what `@extends` says of its templates.
#[derive(Debug, Clone)]
pub struct Base {
    pub key: u64,
    pub args: Box<[Ix]>,
}

#[derive(Debug, Clone, Default)]
pub struct Class {
    pub key: u64,
    pub name: Str,
    pub def: Option<DefIx>,
    pub sort: Sort,
    pub line: u32,
    pub extends: Vec<Base>,
    pub implements: Vec<Base>,
    pub traits: Vec<Base>,
    /// `T::a as b`: trait (0: whichever), old and new name, and what it is made.
    pub renames: Vec<(u64, Name, Name, Option<Seen>)>,
    /// `T::a insteadof U`: the trait left out, and the name.
    pub instead: Vec<(u64, Name)>,
    pub methods: Vec<Method>,
    pub props: Vec<Prop>,
    pub consts: Vec<Prop>,
    pub mixins: Vec<Ix>,
    pub tparams: Vec<(Name, Option<Ix>)>,
    /// `#[AllowDynamicProperties]`, or it says so by `@property` of an unknown kind.
    pub open: bool,
}

/// From here on the number of an argument is its place among those with a name.
pub const NAMED: u32 = 1000;

#[derive(Debug, Clone)]
pub struct Method {
    pub name: Name,
    pub fun: Ix,
    pub seen: Seen,
    pub is_static: bool,
    pub is_abstract: bool,
    /// Only `@method` says so.
    pub said: bool,
    /// `#[Override]`
    pub instead: bool,
}

#[derive(Debug, Clone)]
pub struct Prop {
    pub name: Name,
    pub def: Option<DefIx>,
    pub ty: Option<Ix>,
    pub ex: Option<Ix>,
    pub seen: Seen,
    pub is_static: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Fun {
    pub name: Str,
    pub key: u64,
    pub def: Option<DefIx>,
    pub class: Option<Ix>,
    pub params: Vec<Param>,
    pub ret: Option<Ix>,
    /// What a closure returns, where that is not declared.
    pub gives: Vec<Ix>,
    /// It has `yield`.
    pub is_gen: bool,
    pub tparams: Vec<(Name, Option<Ix>)>,
    /// It asks for its arguments by `func_get_args()`.
    pub any_args: bool,
    pub line: u32,
}

impl Fun {
    pub fn required(&self) -> usize {
        self.params.iter().rposition(|p| !p.optional).map_or(0, |i| i + 1)
    }

    pub fn takes_any(&self) -> bool {
        self.any_args || self.params.last().is_some_and(|p| p.rest)
    }
}

#[derive(Debug, Clone)]
pub struct Param {
    pub name: Str,
    pub ty: Option<Ix>,
    pub optional: bool,
    pub rest: bool,
    pub by_ref: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Args {
    pub count: u32,
    /// `...$x`: any number more.
    pub spread: bool,
    /// Each with its line.
    pub named: Vec<(Str, u32)>,
    pub exs: Vec<Ix>,
    /// `foo(...)`: not called.
    pub handle: bool,
}

/// How sure a mention of a class means that it should be there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sure {
    /// The code stops, or can never do its work, without it.
    Yes,
    /// `use Foo;`, `Foo::class` in a test: no more than a name.
    Named,
    /// Only a comment says it.
    Said,
}

/// What a reference in [`FileFacts::refs`] stands for.
#[derive(Debug, Clone, Copy)]
pub enum R {
    Class(u64, Sure),
    /// `new` of the class in `.0`, with the call's number.
    New(Ix, Ix),
    Fun(u64, u64, Ix),
    Const(u64, u64),
    Method(Ix, Name, Ix),
    SMethod(Ix, Name, Ix),
    Prop(Ix, Name),
    /// The same where it is given a value, or asked if it is there.
    Set(Ix, Name),
    SProp(Ix, Name),
    CConst(Ix, Name),
    /// `[$x, 'foo']`: maybe a function by its name.
    ByName(Ix, Name),
    /// `use function a\b;`, `use const a\b;`
    UseFun(u64),
    UseConst(u64),
    /// A text that may be the name of a function.
    Word(u64),
    /// A variable nothing gives a value to, unless one of these arguments does: from, to in [`Php::passed`].
    Var(u32, u32),
}

#[derive(Debug, Clone, Default)]
pub struct Php {
    pub classes: Vec<Class>,
    pub funs: Vec<Fun>,
    /// Functions of the file that are not in a class.
    pub top: Vec<Ix>,
    pub consts: Vec<(u64, Option<DefIx>)>,
    pub exs: Vec<E>,
    pub tys: Vec<T>,
    pub refs: Vec<R>,
    /// For each of `refs` the class it is in, and whether in a closure that may be bound to another.
    pub within: Vec<(Option<Ix>, bool)>,
    pub calls: Vec<Args>,
    /// Calls that take a variable that was not there before, and at which place.
    pub passed: Vec<(Ix, u32)>,
    /// Whole names of classes, functions and constants, as they are written.
    pub names: FxHashMap<u64, Str>,
    /// Names in texts: `class_exists('Foo')` is asked before `Foo` is used.
    pub asked: FxHashSet<u64>,
    /// Properties given a value somewhere, and texts that may name a member.
    pub stored: FxHashSet<Name>,
    /// `class_alias(old, new)`
    pub aliases: Vec<(u64, u64)>,
    /// The namespaces it declares something in, by [`key`].
    pub spaces: Vec<u64>,
    /// `define($x, ..)`, `eval`: names appear while it runs.
    pub open: bool,
    /// `class_alias($a, $b)`: classes get other names while it runs, as Laravel's `DB`.
    pub renames: bool,
    /// It binds closures to other classes.
    pub binds: bool,
    /// Not of a file: what `composer.json` says.
    pub unit: Option<Unit>,
}

/// Are the classes of a file where Composer looks for them? `None`: it does not look for them
/// by their names. If they are not: a line, and what is wrong.
pub fn placed(unit: &Unit, path: &str, n: &Php) -> Option<Result<(), (u32, String)>> {
    let mut wrong = None;
    for c in n.classes.iter().filter(|c| !c.name.is_empty()) {
        let Some(whole) = n.names.get(&c.key) else { continue };
        let low = whole.to_ascii_lowercase();
        let at = |p: &str| path.strip_suffix(p).is_some_and(|before| before.is_empty() || before.ends_with('/'));
        let fits: Vec<String> = unit
            .ours
            .iter()
            .filter(|p| !p.is_empty() && low.starts_with(p.as_str()))
            .map(|p| format!("{}.php", whole[p.len()..].replace('\\', "/")))
            .collect();
        let first = fits.iter().min_by_key(|f| f.len())?;
        if fits.iter().any(|f| at(f)) || at(&format!("{}.php", whole.replace(['\\', '_'], "/"))) {
            return Some(Ok(()));
        }
        wrong.get_or_insert((c.line, format!("`{whole}` is looked for in `{first}`")));
    }
    wrong.map(Err)
}

/// Is reference `r` the name of a class or function, and not of what is in one?
pub fn is_global(f: &FileFacts, r: u32) -> bool {
    let Target::Nom(i, _) = f.refs[r as usize].target else { return false };
    f.php.as_ref().is_some_and(|n| matches!(n.refs[i as usize], R::Fun(..) | R::Class(..) | R::New(..)))
}

/// Is reference `r` only a text that may name a function?
pub fn is_word(f: &FileFacts, r: u32) -> bool {
    matches!((&f.php, f.refs[r as usize].target), (Some(n), Target::Nom(i, _)) if matches!(n.refs[i as usize], R::Word(_)))
}

/// Is reference `r` a variable that nothing gives a value to?
pub fn is_variable(f: &FileFacts, r: u32) -> bool {
    matches!((&f.php, f.refs[r as usize].target), (Some(n), Target::Nom(i, _)) if matches!(n.refs[i as usize], R::Var(..)))
}

/// How the project finds its classes.
#[derive(Debug, Clone, Default)]
pub struct Unit {
    /// `app\`, in small letters, for namespaces whose classes are files of the project.
    pub ours: Vec<String>,
    /// The same for installed packages.
    pub theirs: Vec<String>,
    /// The folders with a `composer.json` that asks for something that is not installed.
    pub short: Vec<String>,
    /// All folders with one.
    pub homes: Vec<String>,
    /// It asks for PHP 8.2 or later.
    pub modern: bool,
    /// Classes that are not in the folder of an installed package where they would be.
    pub gone: FxHashSet<u64>,
    /// `amp\`, of packages of which more than one version will do: the code may be for another.
    pub several: Vec<String>,
    /// Where paths begin.
    pub root: std::path::PathBuf,
}

impl Unit {
    /// Is all there that this file may need?
    pub fn whole(&self, path: &str) -> bool {
        let within = |all: &[String]| all.iter().any(|d| d.is_empty() || path.strip_prefix(d.as_str()).is_some_and(|p| p.starts_with('/')));
        within(&self.homes) && !within(&self.short)
    }
}

/// PHP's own functions and classes, read once.
pub fn library() -> &'static [(String, Arc<FileFacts>)] {
    static READ: std::sync::LazyLock<Vec<(String, Arc<FileFacts>)>> = std::sync::LazyLock::new(|| {
        let all: Vec<&str> = include_str!("php/std.txt").lines().collect();
        // Not with rayon: whoever waits there may be given work that waits for this.
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let next = || Some(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).filter(|i| *i < all.len());
            let one = |i: usize| {
                let mut f = read::read("library.php", all[i], true);
                f.defs.iter_mut().for_each(|d| d.line = 0);
                (i, "PHP".to_string(), Arc::new(f.fit()))
            };
            std::iter::from_fn(next).map(one).collect::<Vec<_>>()
        };
        let mut out: Vec<_> = std::thread::scope(|s| {
            let others: Vec<_> =
                (0..4).map(|_| std::thread::Builder::new().stack_size(64 << 20).spawn_scoped(s, work).expect("spawn")).collect();
            others.into_iter().flat_map(|t| t.join().expect("library")).collect()
        });
        out.sort_unstable_by_key(|f| f.0);
        out.into_iter().map(|(_, p, f)| (p, f)).collect()
    });
    &READ
}
