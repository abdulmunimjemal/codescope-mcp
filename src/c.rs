//! C and C++. Both are read by a parser of our own: what a file means hangs on macros and
//! on `#if`, and a grammar that takes neither into account loses its way in ordinary
//! headers. A reader turns one file into the small model below, all branches of `#if`
//! included, and the linker (`c/link.rs`) works out what each name means as seen from
//! that file, through everything it includes.

use crate::facts::*;

pub mod lex;
pub mod libc;
pub mod link;
pub mod outside;
pub mod parse;
pub mod paths;

pub type Ix = u32;

/// Endings of files in one of the two languages.
pub const SOURCES: &[&str] = &["c", "cc", "cpp", "cxx", "c++"];
pub const HEADERS: &[&str] = &["h", "hh", "hpp", "hxx", "h++", "ipp", "tpp", "tcc", "inl"];

pub fn ending(path: &str) -> &str {
    let file = path.rsplit('/').next().unwrap_or(path);
    file.rsplit_once('.').map_or("", |(_, e)| e)
}

pub fn is_c(path: &str) -> bool {
    let e = ending(path);
    SOURCES.contains(&e) || HEADERS.contains(&e)
}

pub fn is_source(path: &str) -> bool {
    SOURCES.contains(&ending(path))
}

/// `foo_test.c`, `test-foo.c`, `foo_unittest.cc`, `FooTest.cpp`, `t/foo.c`
pub fn is_test(file: &str, dirs: &str) -> bool {
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let low = stem.to_ascii_lowercase();
    let cut = |c: char| matches!(c, '_' | '-');
    low.split(cut).any(|w| matches!(w, "test" | "tests" | "unittest" | "unittests"))
        || stem.ends_with("Test")
        || stem.ends_with("Tests")
        || dirs.split('/').any(|d| matches!(d, "t" | "unittest" | "unittests" | "unit_tests" | "gtest" | "Tests" | "UnitTests"))
}

/// Plain values, as far as telling overloads apart goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum P {
    Void,
    Bool,
    Char,
    Int,
    Float,
    Nil,
}

#[derive(Debug, Clone)]
pub enum E {
    Unknown,
    Prim(P),
    Str,
    /// A variable, parameter or other name of the block.
    Local(Ix),
    /// Anything else on its own, and the scope it is written in.
    Name(Name, Ix),
    /// `a::b::c`, `foo<int>`
    Path(Ix),
    Member(Ix, Name),
    /// `x->y`
    Arrow(Ix, Name),
    /// By number in [`C::calls`].
    Call(Ix),
    At(Ix),
    Deref(Ix),
    Addr(Ix),
    Cast(Ix),
    /// `(foo)(x)`: a value of type `.0`, or call `.1`.
    Either(Ix, Ix),
    /// `a + b`
    Sum(Ix, Ix),
    /// `a ? b : c`
    Or(Ix, Ix),
    This(Ix),
    /// `T(..)`, `T{..}`, `new T(..)`: the type and the call.
    New(Ix, Ix),
    /// An element of what a loop goes through.
    Each(Ix),
    Lambda(Ix),
    /// Part of `auto [a, b] = x`.
    Part(Ix, u32),
}

#[derive(Debug, Clone)]
pub enum T {
    Unknown,
    Prim(P),
    /// `a::b<c>` in a scope. `tag`: said to be a struct, union, enum or class.
    Path {
        segs: Box<[Name]>,
        args: Box<[Ix]>,
        scope: Ix,
        tag: bool,
        global: bool,
    },
    Local(Ix),
    /// Defined right here: by number in [`C::recs`].
    Rec(Ix),
    Ptr(Ix),
    /// `T&`
    Ref(Ix),
    Array(Ix),
    Fn(Ix),
    /// What this expression is.
    Of(Ix),
    /// The field `.1` of a `.0`.
    Field(Ix, Name),
    /// Part number `.1` of a `.0`, written without its name.
    Nth(Ix, u32),
    /// Parameter of a template, declared here.
    Param(Ix),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Fun,
    Var,
    Field,
    Type,
    Tag,
    Const,
    Macro,
    /// `namespace a = b;` and `using a::b;`
    Alias,
    TParam,
}

#[derive(Debug, Clone)]
pub struct Decl {
    pub name: Name,
    pub sort: Sort,
    pub def: Option<DefIx>,
    /// What it is or, of a function, what it gives.
    pub ty: Ix,
    pub init: Ix,
    pub fun: Option<Ix>,
    pub rec: Option<Ix>,
    /// By number in [`C::macros`].
    pub mac: Option<Ix>,
    pub scope: Ix,
    /// `void Foo::bar()`: the type or space it is said to be in.
    pub of: Option<Ix>,
    pub is_static: bool,
    pub is_extern: bool,
    pub body: bool,
    /// Not in every build: inside an `#if`.
    pub cond: bool,
    pub line: u32,
}

/// A struct, union or class.
#[derive(Debug, Clone, Default)]
pub struct Rec {
    pub name: Name,
    pub decl: Option<Ix>,
    /// The scope inside it.
    pub scope: Ix,
    pub fields: Vec<Ix>,
    pub bases: Vec<Ix>,
    /// There is more in it than could be read.
    pub open: bool,
    /// `struct Foo<int> { .. }`: it is in full view, only not from outside, where another `Foo` may be meant.
    pub version: bool,
    /// `CommonHeader;`: macros that stand for members.
    pub macros: Vec<Name>,
    pub union: bool,
    pub enumeration: bool,
    /// Only by the name of it: `enum class`.
    pub scoped: bool,
    pub body: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Fun {
    pub params: Vec<Ix>,
    pub required: u32,
    pub rest: bool,
    /// What it takes is not said, or differs between builds.
    pub vague: bool,
    /// Has parameters of a template, or is inside one.
    pub generic: bool,
    pub ret: Ix,
    pub is_virtual: bool,
    /// `= 0`
    pub pure: bool,
    /// The line that says `override`, or 0.
    pub instead: u32,
    pub deleted: bool,
    pub is_const: bool,
}

/// What a macro does with one of its parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Used as a value and nothing else.
    Value,
    /// After a dot or an arrow.
    Member,
    Other,
}

#[derive(Debug, Clone, Default)]
pub struct Macro {
    pub name: Name,
    /// How many it takes; `None` for one without parentheses.
    pub params: Option<u32>,
    pub rest: bool,
    pub roles: Vec<Role>,
    /// Names it puts together, by how they start and end.
    pub glues: Vec<(Str, Str)>,
    /// Names it declares.
    pub makes: Vec<Name>,
    pub value: Ix,
    /// It is more than a value: a statement, a declaration or part of one.
    pub odd: bool,
    /// `a, b`: several arguments, where it is one.
    pub several: bool,
    /// `namespace a { namespace b {`: what they are called.
    pub opens: Vec<Name>,
    pub empty: bool,
}

#[derive(Debug, Clone)]
pub struct Call {
    pub callee: Ix,
    pub args: Box<[Ix]>,
    /// Not known where an `#if` or `...` is among them.
    pub argc: Option<u32>,
    /// The call it is an argument of, plus 1, and which.
    pub within: Ix,
    pub nth: u32,
    pub line: u32,
}

#[derive(Debug, Clone, Copy)]
pub enum R {
    Ex(Ix),
    Call(Ix),
    /// Part `.1` of the path of a type.
    Ty(Ix, u32),
    /// `.x = ..` in a value of this type.
    Key(Ix, Name),
    /// `#ifdef X`
    Cond(Name),
    /// In something that was not understood: just a word, and whether it follows a dot.
    Word(Name, bool),
    Local,
    /// `using namespace a::b`: part of the path of this type.
    Space(Ix, u32),
    /// A member said to be of a type, where it is defined outside it.
    Out(Ix),
    /// `: foo(1)` of a constructor: the member, or else a base by that name, and the call.
    Init(Ix, Ix),
}

/// Where a reference stands.
#[derive(Debug, Clone, Copy)]
pub struct Place {
    pub r: R,
    /// The call it is an argument of, plus 1, and which.
    pub within: Ix,
    pub nth: u32,
    /// Something here may differ between builds, or was not understood.
    pub soft: bool,
    /// Soft for no other reason than this branch, by number in [`C::about`]. Else 0.
    pub cond: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Around {
    File,
    /// A namespace, by the key of its path.
    Space(u64),
    Rec(Ix),
    /// The body of a function said to be in this type.
    Out(Ix),
    /// `TEST(Foo, bar) {`: in class `Foo`, if there is one.
    Made(Ix),
}

#[derive(Debug, Clone)]
pub struct Scope {
    pub up: Option<Ix>,
    pub around: Around,
    /// `using namespace`: paths of types.
    pub usings: Vec<Ix>,
}

#[derive(Debug, Clone)]
pub struct Include {
    pub path: Str,
    pub quoted: bool,
    pub line: u32,
    /// The branch of an `#if` it is in, by number in [`C::about`], or 0.
    pub cond: u32,
}

#[derive(Debug, Clone, Default)]
pub struct C {
    pub cpp: bool,
    pub exs: Vec<E>,
    pub tys: Vec<T>,
    pub decls: Vec<Decl>,
    pub recs: Vec<Rec>,
    pub funs: Vec<Fun>,
    pub macros: Vec<Macro>,
    pub calls: Vec<Call>,
    pub scopes: Vec<Scope>,
    pub refs: Vec<Place>,
    pub includes: Vec<Include>,
    /// Those declared for all of the file, in no order.
    pub top: Vec<Ix>,
    /// `inline namespace b` in `a`: the keys of `a::b` and `a`.
    pub inlines: Vec<(u64, u64)>,
    /// The spaces opened here, by key: what they are called, from the outside in.
    pub paths: Vec<(u64, Vec<Name>)>,
    /// The names of all spaces opened here.
    pub spaces: Vec<Name>,
    /// Calls that stand where a declaration would: the macro, and the words it is given.
    pub makers: Vec<(Name, Vec<Str>)>,
    /// Functions given where a type is wanted: the value, the type, the line.
    pub given: Vec<(Ix, Ix, u32)>,
    /// Words given to something in a function that may be a macro and declare them.
    pub handed: Vec<(Option<DefIx>, Name, Ix)>,
    pub words: rustc_hash::FxHashMap<Name, Str>,
    /// What each branch of an `#if` has to do with.
    pub about: Vec<Vec<Name>>,
    /// The branch around each, and its `#if`, where that has an `#else`: the first of its branches, and how many there are.
    pub within: Vec<(u32, (u32, u32))>,
    /// And what is so in it: a question, and the answer.
    pub holds: Vec<Vec<(u64, bool)>>,
    /// A test program: it has `main`.
    pub main: bool,
    /// Not all of it is C or C++.
    pub strange: bool,
    /// It stands for a header that the build makes, whose macros are not known.
    pub config: bool,
    /// Of the file that stands for the build files: every word in them.
    pub build: Option<rustc_hash::FxHashSet<Name>>,
}

pub fn read(path: &str, text: &str) -> FileFacts {
    parse::read(path, text)
}

/// Does any of these files declare this name, or may a macro of theirs make it?
pub fn is_said<'c>(all: impl Iterator<Item = &'c C>, word: &str) -> bool {
    let n = crate::facts::name(word);
    let fits = |(a, b): &(Str, Str)| word.len() > a.len() + b.len() && word.starts_with(&**a) && word.ends_with(&**b);
    all.into_iter().any(|c| {
        c.decls.iter().any(|d| d.name == n)
            || c.spaces.contains(&n)
            || c.macros.iter().any(|m| m.makes.contains(&n) || m.opens.contains(&n) || m.glues.iter().any(fits))
            || c.makers.iter().any(|m| m.1.iter().any(|w| **w == *word))
            || c.build.as_ref().is_some_and(|b| b.contains(&n))
    })
}

/// The key of a namespace inside another.
pub fn step(up: u64, n: Name) -> u64 {
    (up.rotate_left(17) ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15)
}
