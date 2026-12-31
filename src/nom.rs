//! Languages made of classes with declared types: Java and its relatives. A reader for
//! each turns its syntax tree into the same small model, and one linker (`link.rs`)
//! works out what every name in it means. What the standard library offers is written
//! down in each language's own words and read by the same reader.

use crate::disk::Disk;
use crate::facts::*;
use crate::link::File;
use rustc_hash::FxHashMap;
use std::path::Path;
use std::sync::Arc;
use tree_sitter::Node;

pub mod class;
pub mod clr;
pub mod csharp;
pub mod depends;
pub mod java;
pub mod link;
pub mod outside;
pub mod packages;
pub mod store;
pub mod units;

pub type Ix = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Lang {
    #[default]
    Java,
    CSharp,
}

impl Lang {
    pub fn of(path: &str) -> Option<Lang> {
        Some(match path.rsplit_once('.')?.1 {
            "java" => Lang::Java,
            "cs" => Lang::CSharp,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Lang::Java => "Java",
            Lang::CSharp => "C#",
        }
    }

    pub fn read(self, path: &str, text: &str) -> FileFacts {
        match self {
            Lang::Java => java::read(path, text),
            Lang::CSharp => csharp::read(path, text),
        }
    }

    /// What its standard library offers, as source files.
    fn library(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Lang::Java => &[("std.java", include_str!("nom/std.java"))],
            Lang::CSharp => &[("std.cs", include_str!("nom/std.cs"))],
        }
    }

    /// What its files use and the project did not write: from where it is installed, or
    /// else what is written down of the standard library.
    pub fn outside(self, root: &Path, files: &[File], disk: &Disk, kept: &outside::Kept) -> Vec<(String, Arc<FileFacts>)> {
        let ours: Vec<(&str, &Arc<FileFacts>)> = files.iter().map(|f| (&f.path[..], &f.facts)).collect();
        match self {
            Lang::Java => {
                let (known, whole) = outside::java(root, &ours, disk, kept);
                let mut out = known.to_vec();
                if !whole {
                    out.extend(library(self));
                }
                out
            }
            Lang::CSharp => outside::csharp(root, &ours, disk, kept),
        }
    }

    /// Spaces every file sees without asking.
    fn prelude(self) -> &'static [&'static str] {
        match self {
            Lang::Java => &["java.lang"],
            Lang::CSharp => &[],
        }
    }

    /// Spaces with the library classes that the language itself knows of.
    fn homes(self) -> &'static [&'static str] {
        match self {
            Lang::Java => self.prelude(),
            Lang::CSharp => &[
                "System",
                "System.Collections.Generic",
                "System.Threading.Tasks",
                "System.Linq",
                "System.Linq.Expressions",
                "System.BuiltIn",
            ],
        }
    }

    /// The library's class of what a loop goes through.
    fn many(self) -> &'static str {
        match self {
            Lang::Java => "Iterable",
            Lang::CSharp => "IEnumerable`1",
        }
    }

    /// What every class is a kind of.
    fn root(self) -> Option<(&'static str, &'static str)> {
        match self {
            Lang::Java => Some(("java.lang", "Object")),
            Lang::CSharp => Some(("System", "Object")),
        }
    }

    /// The numbers, from the narrowest, and what each is called as an object.
    fn numbers(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Lang::Java => {
                &[("byte", "Byte"), ("short", "Short"), ("int", "Integer"), ("long", "Long"), ("float", "Float"), ("double", "Double")]
            }
            Lang::CSharp => &[
                ("sbyte", "SByte"),
                ("byte", "Byte"),
                ("short", "Int16"),
                ("ushort", "UInt16"),
                ("int", "Int32"),
                ("uint", "UInt32"),
                ("long", "Int64"),
                ("ulong", "UInt64"),
                ("nint", "IntPtr"),
                ("nuint", "UIntPtr"),
                ("float", "Single"),
                ("double", "Double"),
                ("decimal", "Decimal"),
            ],
        }
    }

    /// The number type called `n`.
    pub fn number(self, n: &str) -> Option<P> {
        self.numbers().iter().position(|x| x.0 == n).map(|i| P::Num(i as u8))
    }

    /// The class of the objects that stand for a plain value.
    fn boxed(self, p: P) -> Option<&'static str> {
        match (self, p) {
            (_, P::Num(i)) => self.numbers().get(i as usize).map(|n| n.1),
            (Lang::Java, P::Bool) => Some("Boolean"),
            (Lang::Java, P::Char) => Some("Character"),
            (Lang::CSharp, P::Bool) => Some("Boolean"),
            (Lang::CSharp, P::Char) => Some("Char"),
            _ => None,
        }
    }

    /// Does an `a` go where a `b` is wanted, both being plain values?
    fn widens(self, a: P, b: P) -> bool {
        match (self, a, b) {
            _ if a == b => true,
            (Lang::Java, P::Num(a), P::Num(b)) => a < b,
            (Lang::Java, P::Char, P::Num(b)) => b >= 2,
            // Into anything wider that has room for the sign.
            (Lang::CSharp, P::Num(a), P::Num(b)) => match a {
                0 => matches!(b, 2 | 4 | 6 | 8 | 10..),
                1 => b > 1,
                2 => matches!(b, 4 | 6 | 8 | 10..),
                3 => b > 3,
                4 => matches!(b, 6 | 8 | 10..),
                5 => matches!(b, 6 | 7 | 9..),
                6 | 7 => b > 9,
                8 => b == 6 || b > 9,
                9 => b == 7 || b > 9,
                _ => a == 10 && b == 11,
            },
            (Lang::CSharp, P::Char, P::Num(b)) => b > 2,
            _ => false,
        }
    }

    /// What adding two plain values makes.
    fn sum(self, a: P, b: P) -> Option<P> {
        Some(match (self, a, b) {
            (Lang::Java, P::Num(a), P::Num(b)) => P::Num(a.max(b).max(2)),
            (Lang::Java, P::Char, P::Num(b)) | (Lang::Java, P::Num(b), P::Char) => P::Num(b.max(2)),
            (Lang::Java, P::Char, P::Char) => P::Num(2),
            (Lang::CSharp, P::Num(4), P::Num(5)) | (Lang::CSharp, P::Num(5), P::Num(4)) => P::Num(6),
            (Lang::CSharp, P::Num(a), P::Num(b)) => P::Num(a.max(b).max(4)),
            (Lang::CSharp, P::Char, P::Num(b)) | (Lang::CSharp, P::Num(b), P::Char) => P::Num(b.max(4)),
            (Lang::CSharp, P::Char, P::Char) => P::Num(4),
            (_, P::Bool, P::Bool) => P::Bool,
            _ => return None,
        })
    }

    /// Is type `n` there without being imported, or is it of the kind that tools write
    /// while the project is built?
    fn supplies(self, n: &str, ours: impl Fn(&str) -> bool) -> bool {
        match self {
            Lang::Java => {
                const MADE: [&str; 9] = ["Impl", "Grpc", "OuterClass", "Proto", "Binding", "Component", "Mapper", "Builder", "Directions"];
                const ROOTS: [&str; 12] = ["java", "javax", "jakarta", "com", "org", "net", "io", "sun", "jdk", "kotlin", "scala", "dev"];
                ROOTS.contains(&n)
                    || JAVA_LANG.split(' ').any(|x| x == n)
                    || n.contains('_')
                    || n.starts_with("Dagger")
                    || matches!(n, "R" | "BR" | "BuildConfig")
                    || n.strip_prefix('Q').is_some_and(&ours)
                    || MADE.iter().any(|e| n.strip_suffix(e).is_some_and(&ours))
            }
            Lang::CSharp => csharp::supplies(n),
        }
    }

    /// May a field and a method of one class go by the same name?
    fn names_apart(self) -> bool {
        match self {
            Lang::Java => true,
            Lang::CSharp => false,
        }
    }

    /// Does a class have the functions of its interfaces that need no object?
    fn passes_on_static(self) -> bool {
        match self {
            Lang::Java => false,
            Lang::CSharp => false,
        }
    }

    /// Are plain values objects as they are, a number just as much as `string` and an array?
    fn all_objects(self) -> bool {
        self == Lang::CSharp
    }

    /// Can functions be declared elsewhere for a type that is there already, and be
    /// called as if they were its own? The other things only C# has go by this too.
    pub fn extends(self) -> bool {
        self == Lang::CSharp
    }

    /// A plain value in the words of the language.
    fn word(self, p: P) -> Option<&'static str> {
        Some(match (self, p) {
            (_, P::Num(i)) => self.numbers().get(i as usize)?.0,
            (Lang::Java, P::Str) => "String",
            (Lang::Java, P::Bool) => "boolean",
            (_, P::Str) => "string",
            (_, P::Bool) => "bool",
            (_, P::Char) => "char",
            (_, P::Nil) => "null",
            (_, P::Void) => return None,
        })
    }

    /// Does a space see what is in the spaces around it?
    fn sees_outer(self) -> bool {
        match self {
            Lang::Java => false,
            Lang::CSharp => true,
        }
    }
}

/// What is in `java.lang`.
const JAVA_LANG: &str = "Appendable AutoCloseable CharSequence Cloneable Comparable Iterable Readable Runnable StringTemplate Boolean \
Byte Character Class ClassLoader ClassValue Compiler Double Enum Float InheritableThreadLocal Integer Long Math Module ModuleLayer \
Number Object Package Process ProcessBuilder ProcessHandle Record Runtime RuntimePermission ScopedValue SecurityManager Short \
StableValue StackTraceElement StackWalker StrictMath String StringBuffer StringBuilder System Thread ThreadGroup ThreadLocal \
Throwable Void IO ArithmeticException ArrayIndexOutOfBoundsException ArrayStoreException ClassCastException ClassNotFoundException \
CloneNotSupportedException EnumConstantNotPresentException Exception IllegalAccessException IllegalArgumentException \
IllegalCallerException IllegalMonitorStateException IllegalStateException IllegalThreadStateException IndexOutOfBoundsException \
InstantiationException InterruptedException LayerInstantiationException MatchException NegativeArraySizeException \
NoSuchFieldException NoSuchMethodException NullPointerException NumberFormatException ReflectiveOperationException \
RuntimeException SecurityException StringIndexOutOfBoundsException TypeNotPresentException UnsupportedOperationException \
WrongThreadException AbstractMethodError AssertionError BootstrapMethodError ClassCircularityError ClassFormatError Error \
ExceptionInInitializerError IllegalAccessError IncompatibleClassChangeError InstantiationError InternalError LinkageError \
NoClassDefFoundError NoSuchFieldError NoSuchMethodError OutOfMemoryError StackOverflowError ThreadDeath UnknownError \
UnsatisfiedLinkError UnsupportedClassVersionError VerifyError VirtualMachineError Deprecated FunctionalInterface Override \
SafeVarargs SuppressWarnings";

/// The library files of a language, read once.
pub fn library(lang: Lang) -> Vec<(String, Arc<FileFacts>)> {
    static READ: std::sync::Mutex<Option<FxHashMap<Lang, Vec<(String, Arc<FileFacts>)>>>> = std::sync::Mutex::new(None);
    let mut all = READ.lock().expect("library");
    let all = all.get_or_insert_with(FxHashMap::default);
    all.entry(lang).or_insert_with(|| lang.library().iter().flat_map(|(p, t)| read_all(lang, p, t)).collect()).clone()
}

/// The part of it that is nowhere else: what the language itself makes.
pub fn built_in(lang: Lang) -> Vec<(String, Arc<FileFacts>)> {
    static READ: std::sync::OnceLock<Vec<(String, Arc<FileFacts>)>> = std::sync::OnceLock::new();
    let first = |(p, t): &(&'static str, &'static str)| {
        let end = t[1..].find("\nnamespace ").map_or(t.len(), |e| e + 2);
        read_all(lang, p, &t[..end])
    };
    READ.get_or_init(|| lang.library().iter().flat_map(first).collect()).clone()
}

/// A library file holds a part for each space, one after the other.
fn read_all(lang: Lang, path: &str, text: &str) -> Vec<(String, Arc<FileFacts>)> {
    let mut parts: Vec<String> = vec![];
    for l in text.split_inclusive('\n') {
        if l.starts_with("package ") || l.starts_with("namespace ") || parts.is_empty() {
            parts.push(String::new());
        }
        parts.last_mut().expect("just added").push_str(l);
    }
    let one = |i: usize| {
        let p = format!("library/{i}.{path}");
        let f = lang.read(&p, &parts[i]);
        debug_assert!(f.first_error.is_none(), "{p}: {:?}", f.first_error);
        (i, p, Arc::new(f.fit()))
    };
    // Not with rayon: whoever waits there may be given work that waits for this.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let work = || {
        let next = || Some(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)).filter(|i| *i < parts.len());
        std::iter::from_fn(next).map(one).collect::<Vec<_>>()
    };
    let mut all: Vec<_> = std::thread::scope(|s| {
        let others: Vec<_> = (0..parts.len().min(5)).map(|_| s.spawn(work)).collect();
        others.into_iter().flat_map(|t| t.join().expect("library")).collect()
    });
    all.sort_unstable_by_key(|f| f.0);
    all.into_iter().map(|(_, p, f)| (p, f)).collect()
}

/// What a value is when it is no object of a class: enough to tell overloads apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum P {
    Str,
    /// A number, by its place among those of its language.
    Num(u8),
    Bool,
    Char,
    Nil,
    Void,
}

#[derive(Debug, Clone)]
pub enum E {
    Unknown,
    Prim(P),
    Var(Ix),
    /// A name no local has, and the scope it is used in.
    Name(Name, Ix),
    This(Ix),
    Super(Ix),
    Member(Ix, Name),
    Call(Ix, Box<[Ix]>, Box<[Ix]>),
    New(Ix, Box<[Ix]>),
    As(Ix),
    /// The type itself, as in `Foo.bar()`.
    Type(Ix),
    /// `x[i]`
    At(Ix),
    /// One element of what is gone through.
    Each(Ix),
    Array(Ix),
    Lambda(Ix),
    /// `Foo::bar`: the function, not called.
    Handle(Ix, Name),
    /// One of these.
    Any(Box<[Ix]>),
    Await(Ix),
    /// Adding these two: a text if either is one.
    Sum(Ix, Ix),
    /// `Foo::new`
    Maker(Ix),
    /// An object of a class that has no name.
    Made(Ix),
    /// `x[i, j]`, where a type says itself what that is.
    Index(Ix, Box<[Ix]>),
    /// Part `.1` of what is taken apart: `var (a, b) = x`.
    Part(Ix, u32),
    /// What a call puts in its argument `.1`: `out var x`.
    Out(Ix, u32),
    /// `a?.b`: this, or nothing.
    Soft(Ix),
    /// `a ?? b`; or, when `.1` is 0, `a` where it is something.
    Or(Ix, Ix),
    /// An object of library class `.0` of things such as these.
    Of(Name, Box<[Ix]>),
    /// `(a, name: b)`
    Tuple(Box<[Ix]>, Box<[Name]>),
    /// `from x in .0 select .1`
    Query(Ix, Ix),
}

#[derive(Debug, Clone)]
pub enum T {
    Unknown,
    Prim(P),
    /// `a.b.C<X>`, in a scope.
    Path(Box<[Name]>, Box<[Ix]>, Ix),
    Array(Ix),
    /// A function type: what it takes and gives.
    Fn(Box<[Ix]>, Option<Ix>),
    /// The type of the object at hand.
    This(Ix),
    /// A type inside that of this value.
    Inside(Ix, Name),
    /// All of these at once.
    Both(Box<[Ix]>),
    /// What every class is a kind of.
    Root,
    /// `T?`
    Maybe(Ix),
    /// `(int a, string b)`
    Tuple(Box<[Ix]>, Box<[Name]>),
    /// What is wanted where this expression stands.
    Goal(Ix),
    /// The first of these that there is: `[Foo]` may mean `FooAttribute`.
    Or(Ix, Ix),
    /// Of a class file: the class with this whole name (see [`class::key`]), called this, of these.
    Class(u64, Name, Box<[Ix]>),
    /// Of a class file: type parameter `.2` of function `.1`, or if not `.0` of type `.1`.
    Param(bool, Ix, u32),
}

/// Where names are looked up from.
#[derive(Debug, Clone, Copy)]
pub struct Scope {
    pub space: Ix,
    pub ty: Option<Ix>,
    pub fun: Option<Ix>,
    /// The heading of `ty`: its type parameters are seen, what is inside it is not.
    pub head: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Space {
    pub path: Str,
    /// The one it is written in, in the same file.
    pub up: Option<Ix>,
    pub imports: Vec<Import>,
    pub types: Vec<Ix>,
    pub funs: Vec<Ix>,
    pub vars: Vec<Ix>,
}

#[derive(Debug, Clone)]
pub struct Import {
    /// `a.b.C`, or what holds everything it brings in.
    pub path: Str,
    /// What it is called here; `None` for all of what is in `path`.
    pub name: Option<Name>,
    /// Members of the type `path` (or that member of a type) and not the type.
    pub members: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Class,
    Abstract,
    Interface,
    Enum,
}

#[derive(Debug, Clone)]
pub struct Type {
    pub name: Name,
    pub def: Option<DefIx>,
    pub sort: Sort,
    pub scope: Ix,
    pub tparams: Vec<(Name, Option<Ix>)>,
    pub bases: Vec<Ix>,
    pub members: Vec<Member>,
    /// Members can appear that are not written here: something generates them.
    pub open: bool,
    pub line: u32,
    /// Other files may say more of it.
    pub partial: bool,
    /// A type of functions, and no other interface.
    pub delegate: bool,
    /// Of plain values: never `null`.
    pub value: bool,
    /// Shown to its own unit alone, unless that says otherwise.
    pub inner: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Member {
    pub name: Name,
    pub what: What,
    pub is_static: bool,
    /// Only its own file can use it.
    pub private: bool,
    /// Said to be for this interface, and only seen through that.
    pub of: Option<Ix>,
    /// Of a property: those based on this have to have it.
    pub needed: bool,
    /// Of a property: the line that says it stands for one its type is based on, or 0.
    pub instead: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum What {
    Fun(Ix),
    Var(Ix),
    Type(Ix),
}

#[derive(Debug, Clone)]
pub struct Fun {
    pub name: Name,
    pub def: Option<DefIx>,
    pub scope: Ix,
    pub tparams: Vec<(Name, Option<Ix>)>,
    pub params: Vec<Ix>,
    pub required: u32,
    pub rest: bool,
    pub ret: Option<Ix>,
    /// What it returns, where that is not declared.
    pub gives: Vec<Ix>,
    pub has_body: bool,
    /// It cannot come to its end: what it throws is all it does.
    pub throws: bool,
    /// Of a lambda without a block: it is something done, such as a call, and not only a value.
    pub does: bool,
    pub is_new: bool,
    /// The line that says it stands for one of a type its own is based on, or 0.
    pub instead: u32,
    /// Types declared inside it.
    pub types: Vec<Ix>,
    /// Of a lambda: the line it starts on.
    pub line: u32,
    /// Of a lambda: the call it is given to and its place there, or the type wanted.
    pub wanted: Option<Wanted>,
    /// It is called as if a member of this type: `x.foo()` for `foo(x)`.
    pub on: Option<Ix>,
    /// The function this is another way to call, whose type parameters it has.
    pub same: Option<Ix>,
    /// What it returns is waited for.
    pub is_async: bool,
    /// Which parameters it gives something back through, by bit.
    pub outs: u64,
    /// Only types based on its own see it (and may tell, unlike in Java).
    pub kept: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum Wanted {
    Arg(Ix, u32),
    Ty(Ix),
    /// What this function returns.
    Ret(Ix),
    /// Whatever this one is.
    Like(Ix),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    Plain,
    /// The type is that of one element of `init`.
    Each,
    /// Parameter `.1` of function `.0`.
    Param(Ix, u32),
}

#[derive(Debug, Clone)]
pub struct Var {
    pub name: Name,
    pub def: Option<DefIx>,
    pub ty: Option<Ix>,
    pub init: Option<Ix>,
    pub how: How,
}

/// What a reference in [`FileFacts::refs`] stands for.
#[derive(Debug, Clone, Copy)]
pub enum R {
    Ex(Ix),
    /// The function a call calls.
    Call(Ix),
    /// The first `.1` parts of a type's path.
    Ty(Ix, u32),
    /// Import `.1` of space `.0`.
    Import(Ix, u32),
    /// `new T(..)` or `super(..)`: the type and, if written, the constructor.
    New(Ix),
}

#[derive(Debug, Clone, Default)]
pub struct Nom {
    pub lang: Lang,
    pub spaces: Vec<Space>,
    pub scopes: Vec<Scope>,
    pub types: Vec<Type>,
    pub funs: Vec<Fun>,
    pub vars: Vec<Var>,
    pub exs: Vec<E>,
    pub tys: Vec<T>,
    pub refs: Vec<R>,
    /// Where functions passed on by name (`Foo::bar`) go, in order of the expression.
    pub aims: Vec<(Ix, Wanted)>,
    /// Names and members of which the value is used right there, so that they are no functions.
    pub values: Vec<Ix>,
    /// The types and other names on their own in it, in full.
    pub words: FxHashMap<Name, Str>,
    /// Imports that every file of the same unit sees.
    pub common: Vec<Import>,
    /// `using A = B<C>;`: in which space, the name, and the type.
    pub aliases: Vec<(Ix, Name, Ix)>,
    /// Calls with arguments that say which parameter they are for (0: the next).
    pub named: FxHashMap<Ix, Box<[Name]>>,
    /// Calls that take something back through an argument: which, by bit.
    pub outs: FxHashMap<Ix, u64>,
    /// Functions called as if members of a type that is there already, and other such members.
    pub added: Vec<Ix>,
    /// Of a file that stands for a unit of the project, such as a `.csproj`.
    pub unit: Option<Unit>,
    /// Lines that hang on a symbol not every build has: from, to, which, and whether it was taken as set.
    pub dim: Vec<(u32, u32, Name, bool)>,
    /// Some of it was not understood.
    pub broken: bool,
    /// What may be a type written with its space, as in `a.b.C.d()`.
    pub full: Vec<Str>,
    /// Read from a class file: this is all there is to it.
    pub made: Option<class::Made>,
}

impl Nom {
    /// Is it asked of something: `x.foo`, and not `foo`?
    pub fn is_member(&self, r: Ix) -> bool {
        let e = match self.refs[r as usize] {
            R::Ex(e) => e,
            R::Call(e) => match self.exs[e as usize] {
                E::Call(c, ..) => c,
                _ => return false,
            },
            _ => return false,
        };
        matches!(self.exs[e as usize], E::Member(..))
    }
}

/// Files that are compiled together.
#[derive(Debug, Clone, Default)]
pub struct Unit {
    /// Where its files are.
    pub dir: Str,
    /// What others call the package made of it.
    pub name: Str,
    /// The folders of the units whose types it sees. `None`: that is not known.
    pub sees: Option<Vec<Str>>,
    /// The names of packages it uses.
    pub packages: Vec<Str>,
    /// It is for the old .NET Framework alone, which has more than .NET has now.
    pub old: bool,
    /// It is for that too.
    pub also: bool,
    /// Something besides its packages adds to it: another SDK, or code written while it is built.
    pub loose: bool,
    /// Files and folders of its own that it leaves out.
    pub drops: Vec<Str>,
    /// The symbols it sets.
    pub sets: Vec<Name>,
    /// What it is compiled with was read from what is installed, and that has all of .NET.
    pub read: bool,
    pub known: bool,
    /// The assemblies it sees besides that, by name.
    pub libs: Vec<Name>,
    /// Of the packages, those of which not all is known, and those that add code to it.
    pub lost: Vec<Str>,
    /// Spaces that may have more here than was read, as another version was, each with its first name.
    pub vague: Vec<(u64, Name)>,
    /// Of some of them not even what else they bring.
    pub blind: bool,
    pub adds: Vec<Str>,
}

/// What the readers of all these languages share.
pub struct Reader<'s> {
    pub text: &'s str,
    pub f: FileFacts,
    pub n: Nom,
    /// The scope at hand.
    pub scope: Ix,
    /// The definition at hand.
    pub from: Option<DefIx>,
    pub blocks: Vec<Vec<(Name, Ix)>>,
}

impl<'s> Reader<'s> {
    pub fn new(lang: Lang, text: &'s str) -> Self {
        let n = Nom {
            lang,
            spaces: vec![Space::default()],
            scopes: vec![Scope { space: 0, ty: None, fun: None, head: false }],
            exs: vec![E::Unknown],
            tys: vec![T::Unknown],
            ..Default::default()
        };
        Reader { text, f: FileFacts::default(), n, scope: 0, from: None, blocks: vec![vec![]] }
    }

    pub fn done(mut self) -> FileFacts {
        self.f.nom = Some(Box::new(self.n));
        self.f
    }

    pub fn say(&self, n: Node) -> &'s str {
        self.text.get(n.byte_range()).unwrap_or("")
    }

    pub fn ex(&mut self, e: E) -> Ix {
        if let E::Unknown = e {
            return 0;
        }
        self.n.exs.push(e);
        self.n.exs.len() as u32 - 1
    }

    pub fn ty(&mut self, t: T) -> Ix {
        if let T::Unknown = t {
            return 0;
        }
        self.n.tys.push(t);
        self.n.tys.len() as u32 - 1
    }

    pub fn at(&self) -> Scope {
        self.n.scopes[self.scope as usize]
    }

    pub fn local(&self, n: Name) -> Option<Ix> {
        self.blocks.iter().rev().flat_map(|b| b.iter().rev()).find(|v| v.0 == n).map(|v| v.1)
    }

    pub fn var(&mut self, v: Var) -> Ix {
        self.n.vars.push(v);
        self.n.vars.len() as u32 - 1
    }

    /// A variable the rest of the block sees.
    pub fn declare(&mut self, v: Var) -> Ix {
        let name = v.name;
        let i = self.var(v);
        self.blocks.last_mut().expect("a block").push((name, i));
        i
    }

    pub fn show(&mut self, n: Name, v: Ix) {
        self.blocks.last_mut().expect("a block").push((n, v));
    }

    /// Room for a function that is filled in later.
    pub fn fun(&mut self, n: Name, def: Option<DefIx>) -> Ix {
        self.n.funs.push(Fun {
            line: 0,
            name: n,
            def,
            scope: self.scope,
            tparams: vec![],
            params: vec![],
            required: 0,
            rest: false,
            ret: None,
            gives: vec![],
            has_body: false,
            throws: false,
            does: false,
            is_new: false,
            instead: 0,
            types: vec![],
            wanted: None,
            on: None,
            same: None,
            is_async: false,
            outs: 0,
            kept: false,
        });
        self.n.funs.len() as u32 - 1
    }

    /// Room for a type that is filled in later.
    pub fn type_(&mut self, n: Name, def: Option<DefIx>, sort: Sort) -> Ix {
        self.n.types.push(Type {
            name: n,
            def,
            sort,
            scope: self.scope,
            tparams: vec![],
            bases: vec![],
            members: vec![],
            open: false,
            line: 0,
            partial: false,
            delegate: false,
            value: false,
            inner: false,
        });
        self.n.types.len() as u32 - 1
    }

    pub fn member(&mut self, t: Ix, name: Name, what: What, is_static: bool) {
        self.n.types[t as usize].members.push(Member { name, what, is_static, private: false, of: None, needed: false, instead: 0 });
    }

    /// The member added last is only for its own file.
    pub fn keep(&mut self, t: Ix) {
        if let Some(m) = self.n.types[t as usize].members.last_mut() {
            m.private = true;
        }
    }

    /// A definition: its name, all of it, and where its body starts.
    pub fn def(&mut self, kind: Kind, name: Node, whole: Node, body: Option<Node>, owner: Option<DefIx>) -> DefIx {
        self.f.defs.push(Def {
            name: self.say(name).into(),
            kind,
            line: name.start_position().row as u32 + 1,
            end_line: whole.end_position().row as u32 + 1,
            name_pos: name.start_byte() as u32,
            start: whole.start_byte() as u32,
            end: whole.end_byte() as u32,
            body: body.map(|b| b.start_byte() as u32),
            owner,
            parent: self.from,
            sym: None,
            exported: false,
            shape: None,
            funcs: vec![],
            more_lines: vec![],
            ty: None,
            init: None,
            extends: None,
            extends_args: vec![],
            bases: vec![],
            tparams: vec![],
        });
        self.f.defs.len() as u32 - 1
    }

    /// A reference written at `at`.
    pub fn refer(&mut self, kind: RefKind, at: Node, r: R, argc: Option<usize>) {
        self.n.refs.push(r);
        let text = self.say(at);
        let word = name(text);
        let alone = |e: Ix| matches!(self.n.exs[e as usize], E::Name(..));
        let lone = match r {
            R::Ex(e) => alone(e),
            R::Call(e) => matches!(&self.n.exs[e as usize], E::Call(c, ..) if alone(*c)),
            _ => true,
        };
        if lone {
            self.n.words.entry(word).or_insert_with(|| text.into());
        }
        self.f.refs.push(Ref {
            target: Target::Nom(self.n.refs.len() as u32 - 1, word),
            kind,
            pos: at.start_byte() as u32,
            line: at.start_position().row as u32 + 1,
            argc: argc.map(|n| n.min(255) as u8),
            from: self.from,
        });
    }

    /// Notes comments and the first thing that does not parse.
    pub fn survey(&mut self, root: Node, is_comment: impl Fn(&str) -> bool) {
        let mut c = root.walk();
        let mut deep = true;
        loop {
            let n = c.node();
            if deep && is_comment(n.kind()) {
                self.f.quiet.push((n.start_byte() as u32, n.end_byte() as u32));
            }
            if deep && (n.is_error() || n.is_missing()) {
                self.f.parse_errors += 1;
                if self.f.first_error.is_none() {
                    let what = if n.is_missing() { format!("`{}` is missing", n.kind()) } else { "this does not parse".to_string() };
                    self.f.first_error = Some((n.start_position().row as u32 + 1, what.into()));
                }
            }
            if deep && c.goto_first_child() {
                continue;
            }
            deep = true;
            if c.goto_next_sibling() {
                continue;
            }
            if !c.goto_parent() {
                break;
            }
            deep = false;
        }
    }
}

/// The parts of `a.b.c`.
pub fn parts(path: &str) -> Vec<Name> {
    path.split('.').filter(|p| !p.is_empty()).map(name).collect()
}

/// The children that have a name in the grammar.
pub fn children<'t>(n: Node<'t>) -> Vec<Node<'t>> {
    let mut c = n.walk();
    n.named_children(&mut c).filter(|c| !c.is_extra()).collect()
}

pub fn child<'t>(n: Node<'t>, kind: &str) -> Option<Node<'t>> {
    children(n).into_iter().find(|c| c.kind() == kind)
}

pub fn parse<'s>(language: tree_sitter::Language, text: &'s str) -> Option<tree_sitter::Tree> {
    let mut p = tree_sitter::Parser::new();
    p.set_language(&language).ok()?;
    p.parse(text, None)
}
