//! Rust. A reader of its own (`parse.rs`) turns a file into a small tree with positions;
//! `names.rs` works out modules, imports and visibility over all crates, `infer.rs` the
//! types inside functions, and `link.rs` says what every reference means and what is wrong.
//!
//! It does not go through [`crate::nom`]: names here live in modules and three namespaces,
//! types are inferred both ways, and methods come from traits, which has little in common
//! with classes.

use crate::facts::*;

pub mod cargo;
pub mod infer;
pub mod lex;
pub mod link;
pub mod names;
pub mod outline;
pub mod parse;
pub mod ty;

pub type Ix = u32;
/// No reference, no type.
pub const NO: Ix = u32::MAX;

/// A place names are looked up from: a module, or a block with items or imports of its own.
#[derive(Debug, Clone, Default)]
pub struct Scope {
    pub up: Option<Ix>,
    /// A module, and not a block.
    pub module: bool,
    pub items: Vec<Ix>,
    pub uses: Vec<Ix>,
    /// Macros called where items stand: they may declare anything they mention.
    pub makers: Vec<Ix>,
    /// Names given to attributes, as in `#[extension(trait Foo)]`: they may declare them.
    pub given: Vec<Name>,
    /// Folders its `mod x;` are looked for in, below that of the file.
    pub dirs: Vec<Str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vis {
    /// Only this module.
    Own,
    Super,
    Crate,
    All,
}

/// The condition of a `#[cfg(..)]`.
#[derive(Debug, Clone, Default)]
pub enum Cond {
    Yes,
    No,
    /// Set by a build script, or in a way nobody here knows.
    #[default]
    Unknown,
    /// `feature = "x"`, by the name of the feature.
    /// Inside a call of this macro, which takes values if it is a plain one.
    Macro(Name),
    Feature(Name),
    Not(Box<Cond>),
    Any(Vec<Cond>),
    All(Vec<Cond>),
}

impl Cond {
    /// Whether it holds, where that can be told. `has`: is this feature on?
    pub fn holds(&self, has: &dyn Fn(Name) -> Option<bool>) -> Option<bool> {
        match self {
            Cond::Yes => Some(true),
            Cond::No => Some(false),
            Cond::Unknown | Cond::Macro(_) => None,
            Cond::Feature(n) => has(*n),
            Cond::Not(c) => c.holds(has).map(|x| !x),
            Cond::Any(all) => {
                let all: Vec<_> = all.iter().map(|c| c.holds(has)).collect();
                if all.contains(&Some(true)) {
                    Some(true)
                } else if all.contains(&None) {
                    None
                } else {
                    Some(false)
                }
            }
            Cond::All(all) => {
                let all: Vec<_> = all.iter().map(|c| c.holds(has)).collect();
                if all.contains(&Some(false)) {
                    Some(false)
                } else if all.contains(&None) {
                    None
                } else {
                    Some(true)
                }
            }
        }
    }

    fn and(self, c: Cond) -> Cond {
        match (self, c) {
            (Cond::Yes, c) | (c, Cond::Yes) => c,
            (a, b) => Cond::All(vec![a, b]),
        }
    }

    /// In every build on this machine?
    fn is_plain(&self) -> bool {
        self.holds(&|_| None) == Some(true)
    }
}

/// What is inside `<>` of something declared, and its `where`.
#[derive(Debug, Clone, Default)]
pub struct Generics {
    pub params: Vec<GParam>,
    pub wheres: Vec<(Ix, Box<[Bound]>)>,
}

#[derive(Debug, Clone)]
pub struct GParam {
    pub name: Name,
    pub is_const: bool,
    pub bounds: Box<[Bound]>,
    pub default: Option<Ix>,
}

/// `Trait<..>`, by path.
#[derive(Debug, Clone, Copy)]
pub struct Bound {
    pub path: Ix,
    /// `?Sized`
    pub maybe: bool,
}

/// What `Self` and the type parameters are at some place.
#[derive(Debug, Clone, Copy)]
pub struct Around {
    pub up: Option<Ix>,
    pub gens: Ix,
    pub me: Me,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Me {
    None,
    Impl(Ix),
    /// The struct, enum or trait with this number.
    Item(Ix),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Owner {
    None,
    Impl(Ix),
    Trait(Ix),
}

#[derive(Debug, Clone)]
pub struct Item {
    pub name: Name,
    pub def: Option<DefIx>,
    pub scope: Ix,
    pub vis: Vis,
    pub gens: Ix,
    pub around: Ix,
    pub line: u32,
    pub owner: Owner,
    /// Only in some builds: `#[cfg(..)]` that is not plainly true.
    pub dim: bool,
    /// A derive or an attribute nobody here knows may add to it or change it.
    pub open: bool,
    /// A derive nobody here knows: it may add methods, and items beside it.
    pub grown: bool,
    pub derives: Vec<Name>,
    pub what: What,
}

#[derive(Debug, Clone)]
pub enum What {
    Fn(Box<Fun>),
    Struct(Fields),
    Union(Fields),
    Enum(Vec<Variant>),
    Trait {
        supers: Box<[Bound]>,
        items: Vec<Ix>,
    },
    /// `type A = B;`; without `= B` in a trait, where it has bounds.
    Alias {
        ty: Option<Ix>,
        bounds: Box<[Bound]>,
    },
    Const {
        ty: Ix,
        ex: Option<Ix>,
        is_static: bool,
    },
    /// Written out here, or in a file of its own that `#[path]` may name.
    Mod {
        inner: Option<Ix>,
        path: Option<Str>,
    },
    /// `macro_rules!`, and the words in it.
    Macro {
        words: Vec<Name>,
        /// Macros called in it.
        calls: Vec<Name>,
        exported: bool,
        /// It takes values and names, and nothing between them but commas: `($a:expr, $b:expr)`.
        plain: bool,
        /// Some of what it takes is a name or a type and no value.
        idents: bool,
        /// `use a::*;` is in it.
        globs: bool,
    },
    Crate {
        name: Name,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Take {
    /// No `self`.
    Not,
    Own,
    Ref,
    Mut,
    /// `self: Box<Self>`, the type of parameter 0.
    Typed,
}

#[derive(Debug, Clone)]
pub struct Fun {
    pub take: Take,
    /// Pattern and type, `self` among them only when it is `Typed`.
    pub params: Vec<(Ix, Ix)>,
    pub ret: Option<Ix>,
    pub body: Option<Ix>,
    pub has_body: bool,
    pub is_async: bool,
    /// `...`
    pub rest: bool,
    pub ref_: Ix,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    Unit,
    Tuple,
    Named,
}

#[derive(Debug, Clone)]
pub struct Fields {
    pub form: Form,
    pub list: Vec<Field>,
}

#[derive(Debug, Clone)]
pub struct Field {
    pub name: Name,
    pub ty: Ix,
    pub vis: Vis,
    pub def: Option<DefIx>,
    pub dim: bool,
}

#[derive(Debug, Clone)]
pub struct Variant {
    pub name: Name,
    pub def: Option<DefIx>,
    pub fields: Fields,
    pub dim: bool,
}

#[derive(Debug, Clone)]
pub struct Impl {
    pub scope: Ix,
    pub gens: Ix,
    pub around: Ix,
    pub of: Option<Ix>,
    pub not: bool,
    pub ty: Ix,
    pub items: Vec<Ix>,
    pub dim: bool,
    pub open: bool,
    pub line: u32,
    /// Macros called among its items.
    pub makers: Vec<Ix>,
}

#[derive(Debug, Clone)]
pub struct Use {
    pub scope: Ix,
    pub path: Ix,
    /// What it is called here; `None`: everything in it.
    pub name: Option<Name>,
    /// `use a::b::{self}`: only the module or type.
    pub only_type: bool,
    pub vis: Vis,
    pub dim: bool,
}

/// A macro called where items stand, and the words given to it.
#[derive(Debug, Clone)]
pub struct Maker {
    pub path: Ix,
    pub words: Vec<Name>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    Plain,
    /// `::a`
    Global,
    /// `<T as Trait>::a`: the type; the first segments, this many, are the trait.
    Of(Ix, u32),
    /// `$crate`, or something that cannot be known.
    Odd,
}

#[derive(Debug, Clone)]
pub struct Path {
    pub scope: Ix,
    pub around: Ix,
    pub start: Start,
    pub segs: Box<[Seg]>,
}

#[derive(Debug, Clone, Copy)]
pub struct Seg {
    pub name: Name,
    /// Its place among the file's references.
    pub rf: Ix,
    pub args: Ix,
}

#[derive(Debug, Clone, Default)]
pub struct Args {
    pub tys: Vec<Ix>,
    /// `Item = T`
    pub named: Vec<(Name, Ix)>,
    /// Where those names stand.
    pub refs: Vec<(Name, Ix)>,
    /// `Fn(A) -> B`
    pub call: Option<(Box<[Ix]>, Option<Ix>)>,
}

#[derive(Debug, Clone)]
pub enum T {
    Unknown,
    Never,
    Path(Ix),
    Ref(bool, Ix),
    Ptr(Ix),
    Slice(Ix),
    Array(Ix),
    Tuple(Box<[Ix]>),
    Fn(Box<[Ix]>, Option<Ix>),
    Dyn(Box<[Bound]>),
    Impl(Box<[Bound]>),
    /// `_`
    Infer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lit {
    /// With what is said after it, or 0: `1u8`
    Int(Name),
    Float(Name),
    Str,
    Bool,
    Char,
    Byte,
    Bytes,
    CStr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    And,
    Or,
    Xor,
    Shl,
    Shr,
    /// `==`, `<`, `&&`: a `bool`.
    Test,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockKind {
    Plain,
    Async,
    /// `'a: {..}`, `const {..}`
    Odd,
}

#[derive(Debug, Clone)]
pub struct Arm {
    pub pat: Ix,
    pub guard: Option<Ix>,
    pub body: Ix,
}

#[derive(Debug, Clone, Copy)]
pub struct Mention {
    pub name: Name,
    pub rf: Ix,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let {
        pat: Ix,
        ty: Option<Ix>,
        init: Option<Ix>,
        or: Option<Ix>,
    },
    /// An expression, and whether a `;` follows.
    Ex(Ix, bool),
    /// The next one has a `#[cfg]`, and stands on this line.
    If(u32),
}

#[derive(Debug, Clone)]
pub enum E {
    Unknown,
    /// Of a type nobody can tell, with these inside.
    Some(Box<[Ix]>),
    Lit(Lit),
    Path(Ix),
    Field(Ix, Mention),
    Method(Ix, Mention, Ix, Box<[Ix]>),
    Call(Ix, Box<[Ix]>),
    Not(Ix),
    Neg(Ix),
    Deref(Ix),
    Ref(bool, Ix),
    Bin(Op, Ix, Ix),
    Assign(Ix, Ix),
    Index(Ix, Ix),
    Cast(Ix, Ix),
    Struct(Ix, Box<[(Mention, Ix)]>, Option<Ix>, bool),
    Tuple(Box<[Ix]>),
    Array(Box<[Ix]>),
    Repeat(Ix, Ix),
    Block(Box<[Stmt]>, BlockKind, Ix),
    If(Ix, Ix, Option<Ix>),
    Let(Ix, Ix),
    Match(Ix, Box<[Arm]>, u32),
    While(Ix, Ix),
    Loop(Ix),
    For(Ix, Ix, Ix),
    Closure(Box<[(Ix, Option<Ix>)]>, Option<Ix>, Ix, bool),
    Range(Option<Ix>, Option<Ix>, bool),
    Return(Option<Ix>),
    Break(Option<Ix>, bool),
    Continue,
    Try(Ix),
    Await(Ix),
    /// `vec![..]`, `vec![x; n]`
    Vec(Box<[Ix]>, bool),
    /// A macro of the standard library that gives something known.
    Mac(Mac, Box<[Ix]>, Ix),
    /// Arguments of a macro nobody here knows, which happen to read as expressions.
    /// All words in it come last.
    /// `true`: by its name it takes values, as `assert_snapshot!(a, b)` does.
    Soft(Box<[Ix]>, Ix, Box<[Name]>, bool),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mac {
    /// `println!`, `assert!`
    Unit,
    Never,
    String,
    Str,
    Bool,
    Num,
    /// `dbg!`
    Same,
    /// `write!`
    Write,
    Odd,
}

#[derive(Debug, Clone)]
pub enum Pa {
    Unknown,
    Wild,
    Rest,
    /// `x`, `ref x`, `x @ ..`; with a reference when it may as well be a constant.
    Bind(Name, Ix, bool, Option<Ix>),
    Path(Ix),
    Tuple(Box<[Ix]>),
    Slice(Box<[Ix]>),
    Of(Ix, Box<[Ix]>),
    /// Path, fields, and whether it ends in `..`.
    Struct(Ix, Box<[(Mention, Ix)]>, bool),
    Ref(Ix),
    Or(Box<[Ix]>),
    Ex(Ix),
}

#[derive(Debug, Clone, Default)]
pub struct Rs {
    pub scopes: Vec<Scope>,
    pub items: Vec<Item>,
    pub impls: Vec<Impl>,
    pub uses: Vec<Use>,
    pub makers: Vec<Maker>,
    pub gens: Vec<Generics>,
    pub around: Vec<Around>,
    pub paths: Vec<Path>,
    pub args: Vec<Args>,
    pub tys: Vec<T>,
    pub exs: Vec<E>,
    pub pats: Vec<Pa>,
    /// Words given to macros nobody here knows.
    pub soup: Vec<Ix>,
    /// Paths in attributes and such, only to be linked.
    pub loose: Vec<Ix>,
    /// Values outside every function, such as how long an array is; with scope and surroundings.
    pub extra: Vec<(Ix, Ix, Ix)>,
    /// Lines that only some builds have, from and to, and which.
    pub dim: Vec<(u32, u32, Cond)>,
    /// `paste!`: names here are put together from parts.
    pub pastes: bool,
    /// `#![no_std]`, `#![no_implicit_prelude]`
    pub bare: bool,
    /// Of the file that stands for the crates of the project.
    pub crates: Option<std::sync::Arc<cargo::Crates>>,
}

pub fn extract(_path: &str, text: &str) -> FileFacts {
    parse::read(text, false)
}
