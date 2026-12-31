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
pub mod depends;
pub mod java;
pub mod link;
pub mod outside;
pub mod store;

pub type Ix = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Lang {
    #[default]
    Java,
}

impl Lang {
    pub fn of(path: &str) -> Option<Lang> {
        Some(match path.rsplit_once('.')?.1 {
            "java" => Lang::Java,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Lang::Java => "Java",
        }
    }

    pub fn read(self, path: &str, text: &str) -> FileFacts {
        match self {
            Lang::Java => java::read(path, text),
        }
    }

    /// What its standard library offers, as source files.
    fn library(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Lang::Java => &[("std.java", include_str!("nom/std.java"))],
        }
    }

    /// What its files use and the project did not write: from where it is installed, or
    /// else what is written down of the standard library.
    pub fn outside(self, root: &Path, files: &[File], disk: &Disk, kept: &outside::Kept) -> Vec<(String, Arc<FileFacts>)> {
        match self {
            Lang::Java => {
                let ours: Vec<(&str, &Arc<FileFacts>)> = files.iter().map(|f| (&f.path[..], &f.facts)).collect();
                let (known, whole) = outside::java(root, &ours, disk, kept);
                let mut out = known.to_vec();
                if !whole {
                    out.extend(library(self));
                }
                out
            }
        }
    }

    /// Spaces every file sees without asking.
    fn prelude(self) -> &'static [&'static str] {
        match self {
            Lang::Java => &["java.lang"],
        }
    }

    /// What every class is a kind of.
    fn root(self) -> Option<(&'static str, &'static str)> {
        match self {
            Lang::Java => Some(("java.lang", "Object")),
        }
    }

    /// The numbers, from the narrowest, and what each is called as an object.
    fn numbers(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Lang::Java => {
                &[("byte", "Byte"), ("short", "Short"), ("int", "Integer"), ("long", "Long"), ("float", "Float"), ("double", "Double")]
            }
        }
    }

    /// The number type called `n`.
    pub fn number(self, n: &str) -> Option<P> {
        self.numbers().iter().position(|x| x.0 == n).map(|i| P::Num(i as u8))
    }

    /// The class of the objects that stand for a plain value.
    fn boxed(self, p: P) -> Option<&'static str> {
        match (self, p) {
            (Lang::Java, P::Num(i)) => self.numbers().get(i as usize).map(|n| n.1),
            (Lang::Java, P::Bool) => Some("Boolean"),
            (Lang::Java, P::Char) => Some("Character"),
            _ => None,
        }
    }

    /// Does an `a` go where a `b` is wanted, both being plain values?
    fn widens(self, a: P, b: P) -> bool {
        match (self, a, b) {
            _ if a == b => true,
            (Lang::Java, P::Num(a), P::Num(b)) => a < b,
            (Lang::Java, P::Char, P::Num(b)) => b >= 2,
            _ => false,
        }
    }

    /// What adding two plain values makes.
    fn sum(self, a: P, b: P) -> Option<P> {
        Some(match (self, a, b) {
            (Lang::Java, P::Num(a), P::Num(b)) => P::Num(a.max(b).max(2)),
            (Lang::Java, P::Char, P::Num(b)) | (Lang::Java, P::Num(b), P::Char) => P::Num(b.max(2)),
            (Lang::Java, P::Char, P::Char) => P::Num(2),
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
        }
    }

    /// May a field and a method of one class go by the same name?
    fn names_apart(self) -> bool {
        match self {
            Lang::Java => true,
        }
    }

    /// Does a class have the functions of its interfaces that need no object?
    fn passes_on_static(self) -> bool {
        match self {
            Lang::Java => false,
        }
    }

    /// Does a space see what is in the spaces around it?
    fn sees_outer(self) -> bool {
        match self {
            Lang::Java => false,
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

/// A library file holds a part for each space, one after the other.
fn read_all(lang: Lang, path: &str, text: &str) -> Vec<(String, Arc<FileFacts>)> {
    let mut parts: Vec<String> = vec![];
    for l in text.split_inclusive('\n') {
        if l.starts_with("package ") || parts.is_empty() {
            parts.push(String::new());
        }
        parts.last_mut().expect("just added").push_str(l);
    }
    parts
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let p = format!("library/{i}.{path}");
            let f = lang.read(&p, t);
            debug_assert!(f.first_error.is_none(), "{p}: {:?}", f.first_error);
            (p, Arc::new(f.fit()))
        })
        .collect()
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
}

#[derive(Debug, Clone, Copy)]
pub struct Member {
    pub name: Name,
    pub what: What,
    pub is_static: bool,
    /// Only its own file can use it.
    pub private: bool,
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
    /// Of a lambda: the call it is given to and its place there, or the type wanted.
    pub wanted: Option<Wanted>,
}

#[derive(Debug, Clone, Copy)]
pub enum Wanted {
    Arg(Ix, u32),
    Ty(Ix),
    /// What this function returns.
    Ret(Ix),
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
    /// The types and other names on their own in it, in full.
    pub words: FxHashMap<Name, Str>,
    /// What may be a type written with its space, as in `a.b.C.d()`.
    pub full: Vec<Str>,
    /// Read from a class file: this is all there is to it.
    pub made: Option<class::Made>,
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
        });
        self.n.types.len() as u32 - 1
    }

    pub fn member(&mut self, t: Ix, name: Name, what: What, is_static: bool) {
        self.n.types[t as usize].members.push(Member { name, what, is_static, private: false });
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
