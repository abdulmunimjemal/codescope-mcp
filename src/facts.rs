//! Per-file facts: everything the linker needs, with no borrow of the syntax tree.
//! A file's facts depend only on that file's text, so they can be computed in
//! parallel and cached by content.

pub type ExId = u32;
pub type TyId = u32;
pub type DefIx = u32;
pub type FnIx = u32;
pub type ShapeIx = u32;
pub type SymIx = u32;
pub type Str = Box<str>;
pub type CtxIx = u32;

/// An identifier, by hash. Comparing names is comparing integers, and well-known
/// names can be matched as constants. 64 bits: with a million distinct names the
/// chance of any collision is about 1 in 40 million.
pub type Name = u64;

pub const fn name(s: &str) -> Name {
    let b = s.as_bytes();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0;
    while i < b.len() {
        h = (h ^ b[i] as u64).wrapping_mul(0x0100_0000_01b3);
        i += 1;
    }
    h ^= h >> 32;
    h = h.wrapping_mul(0xd6e8_feb8_6659_fd93);
    h ^= h >> 32;
    let hidden = !b.is_empty() && b[0] == b'_' && !(b.len() > 4 && b[1] == b'_' && b[b.len() - 1] == b'_');
    h & !1 | hidden as u64
}

/// `_name`, by convention nobody's business.
pub const fn is_hidden(n: Name) -> bool {
    n & 1 == 1
}

/// Stands for a whole module where a name in it is expected.
pub const WHOLE: Name = name("*");

/// Where a function or object literal is written, which is what gives its
/// untyped parameters and members their types.
#[derive(Debug, Clone, Copy)]
pub enum Ctx {
    /// Argument `.1` of call or `new` expression `.0`.
    Arg(ExId, u32),
    Ty(TyId),
    /// Assigned to `.0`.
    To(ExId),
    /// Go: what `.0` is asked to hold, in `x.(T)`.
    Held(ExId),
    /// Returned from function `.0`.
    Ret(FnIx),
    /// Value of a member of object literal `.0`.
    Prop(ShapeIx, Name),
    /// An element of an array literal in context `.0`.
    Elem(CtxIx),
    /// Value of a member of object literal `.0` whose name is worked out.
    Slot(ShapeIx),
    /// The attributes of a JSX element, read as the call `.0` of its component.
    Attrs(ExId),
}

/// A lowered value expression. Only what can influence "which definition is this".
#[derive(Debug, Clone)]
pub enum Ex {
    Unknown,
    /// Literals and operators: a value that never has project members.
    Prim,
    /// A number, or `true` or `false`.
    Num,
    /// `null` or `undefined`.
    Nil,
    /// `a + b`: a number or a string.
    Sum,
    Str,
    /// A string literal.
    Lit(Name),
    Sym(SymIx),
    Global(Name),
    /// Untyped parameter `.1` of function `.0`.
    Param(FnIx, u32),
    This(ThisCtx),
    Super(ThisCtx),
    Member(ExId, Name),
    Index(ExId),
    /// `x[NAME]`: member `[NAME]` if there is one, else an index.
    IndexBy(ExId, Name),
    Call(ExId, Box<[ExId]>, Box<[TyId]>),
    New(ExId, Box<[ExId]>, Box<[TyId]>),
    Await(ExId),
    /// Vue: a name in markup no script declares: a member of `.0`, or else a global.
    InView(ExId, Name),
    /// Vue: what markup sees of it, which is the `.value` of a `Ref`.
    Shown(ExId),
    /// Here it is known to be made by this class: `if (e instanceof Foo) { e }`.
    Narrowed(ExId, ExId),
    /// A name with a type, and what is known here of its members: `if (x.kind === "a") { x }`.
    /// Each condition holds, or does not.
    Sorted(ExId, Box<[(Cond, bool)]>),
    /// One element of an iterable (`for (const x of xs)`).
    Elem(ExId),
    Array(Box<[ExId]>),
    Obj(ShapeIx),
    Fn(FnIx),
    Class(DefIx),
    OneOf(Box<[ExId]>),
    /// What `x` is where `x && y` gives `x`.
    Falsy(ExId),
    As(TyId),
    /// `import("x")` or `require("x")`.
    Module(Str),
    /// What the JSX tag `<div>` takes.
    Tag(Name),
    /// `rest` in `{ a, b, ...rest } = x`: `x` without `a` and `b`.
    Rest(ExId, Box<[Name]>),
    // Python only, from here on.
    /// What iterating over it gives.
    Iter(ExId),
    /// The same with `async for`.
    LateIter(ExId),
    /// What `with x as y` (or `async with`) binds.
    Enter(ExId, bool),
    /// `x[2]`, `x[-1]`
    Item(ExId, i32),
    /// `x[1:]`
    Part(ExId),
    /// A list, set or generator of such elements.
    ListOf(ExId),
    Dict(ExId, ExId),
    /// An arithmetic operator, and its method on the left and on the right side.
    Op(Box<[ExId]>, Name, Name),
    /// What the pytest fixture of that name provides.
    Fixture(Name),
    /// Django: the class a text names, `"Check"` or `"api.Check"`: all of it, and the last word.
    Called(Name, Name),
    /// `.0` if anything is known about it, else `.1`.
    Known(ExId, ExId),
    /// `.0` if that is an object of some class, else `.1`, its declared type.
    Assigned(ExId, ExId),
    /// `partial(f, ..)`: called like `f`, with other arguments.
    Partial(ExId),
    /// `x[key]`
    Of(ExId, Box<[ExId]>),
    // Go only, from here on.
    /// The first or second value of `range x`.
    Range(ExId, u8),
    /// `x[i]` or `F[int]`.
    At(ExId, Box<[TyId]>),
    /// `T{name: ..}`: field `name` of `.0`.
    Field(ExId, Name),
    /// The same `name` as the value `.1`, where `.0` is a map or array; `.2` holds all its keys.
    MapKey(ExId, ExId, ExId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThisCtx {
    None,
    Inst(DefIx),
    Static(DefIx),
    Shape(ShapeIx),
}

#[derive(Debug, Clone)]
pub enum Ty {
    Unknown,
    Prim,
    Str,
    Sym(SymIx, Box<[TyId]>),
    Global(Name, Box<[TyId]>),
    Qual(TyId, Name, Box<[TyId]>),
    Typeof(ExId),
    /// Python: the value, but none of these types: after `if isinstance(x, A): return`.
    Without(ExId, TyId),
    /// Python: the value once it proved to be one of these types.
    Within(ExId, TyId),
    /// Python: `TypeGuard[T]`
    Guard(TyId),
    /// Python: the value `.1` once `.0(value)` was true.
    Checked(ExId, ExId),
    Array(TyId),
    Tuple(Box<[TyId]>),
    Union(Box<[TyId]>),
    Inter(Box<[TyId]>),
    Shape(ShapeIx),
    Fn(FnIx),
    This(ThisCtx),
    Index(TyId, Option<Name>),
    /// `T[K]` where `K` is itself a type.
    IndexTy(TyId, TyId),
    Keyof(TyId),
    /// `check extends pattern ? yes : no`
    Cond([TyId; 4]),
    /// `infer X` inside a conditional's pattern.
    Infer(SymIx),
    /// `...T` inside a tuple.
    Spread(TyId),
    /// `{ [K in C]: V }`: K, C, V.
    MapOver(SymIx, TyId, TyId),
    Module(Str, Option<Name>),
    /// `{ [K in keyof T]: V }` where `V` does not depend on `T`.
    Mapped(TyId),
    /// A string literal type.
    Lit(Name),
    /// `type[T]`: the class itself.
    ClassOf(TyId),
    /// An instance of the class an expression names, with type arguments.
    InstOf(ExId, Box<[TyId]>),
    /// Go: a name from elsewhere in the package, or a basic type if `.1`.
    GoName(Name, bool, Box<[TyId]>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Function,
    Method,
    Class,
    /// A whole Vue, Svelte or Astro file: what a tag of its name makes.
    Component,
    Interface,
    Type,
    Enum,
    Variable,
    Property,
    Namespace,
    /// C: `#define`
    Macro,
    /// `test("name", ...)`, named by its title.
    Test,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Function => "function",
            Kind::Method => "method",
            Kind::Class => "class",
            Kind::Component => "component",
            Kind::Interface => "interface",
            Kind::Type => "type",
            Kind::Enum => "enum",
            Kind::Variable => "variable",
            Kind::Property => "property",
            Kind::Namespace => "namespace",
            Kind::Macro => "macro",
            Kind::Test => "test",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Def {
    pub name: Str,
    pub kind: Kind,
    /// 1-based lines.
    pub line: u32,
    pub end_line: u32,
    /// Byte offset of the name: the identity of a definition inside a file.
    pub name_pos: u32,
    pub start: u32,
    pub end: u32,
    /// Where the body starts: everything before it is what callers depend on.
    pub body: Option<u32>,
    /// Class, interface or object that owns this member.
    pub owner: Option<DefIx>,
    /// Lexically enclosing definition.
    pub parent: Option<DefIx>,
    pub sym: Option<SymIx>,
    pub exported: bool,
    pub shape: Option<ShapeIx>,
    /// Signatures: overloads first, else the implementation.
    pub funcs: Vec<FnIx>,
    /// Lines of further declarations of the same thing: overloads, a setter.
    pub more_lines: Vec<u32>,
    pub ty: Option<TyId>,
    pub init: Option<ExId>,
    /// `class A extends <expr>`.
    pub extends: Option<ExId>,
    /// `class A extends B<these>`
    pub extends_args: Vec<TyId>,
    /// Interface `extends` and class `implements`.
    pub bases: Vec<TyId>,
    /// Generic parameters, in order.
    pub tparams: Vec<SymIx>,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub name: Name,
    pub is_static: bool,
    pub accessor: bool,
    pub optional: bool,
    pub def: Option<DefIx>,
    pub ty: Option<TyId>,
    pub ex: Option<ExId>,
}

#[derive(Debug, Clone, Default)]
pub struct Shape {
    pub owner: Option<DefIx>,
    pub members: Vec<Member>,
    pub spreads: Vec<ExId>,
    /// `[key: string]: T`
    pub index: Option<TyId>,
    /// That is `[i: number]: T`, which says nothing about other names.
    pub by_number: bool,
    /// Call signatures: `{ (x: A): B }`.
    pub calls: Vec<FnIx>,
    /// `{ new (x: A): B }`
    pub news: Vec<FnIx>,
    /// Some member's name is only known when the code runs.
    pub open: bool,
    /// Line of the opening brace of an object literal.
    pub line: u32,
    /// `{...} as T`: allowed to lack members of `T`.
    pub cast: bool,
    /// Go: an interface without a name.
    pub asks: bool,
    pub ctx: Option<CtxIx>,
}

impl Shape {
    /// `{}`
    pub fn is_blank(&self) -> bool {
        let none = self.members.is_empty() && self.spreads.is_empty() && self.calls.is_empty() && self.news.is_empty();
        none && self.index.is_none() && !self.open
    }
}

#[derive(Debug, Clone, Default)]
pub struct Func {
    pub params: Vec<(Option<SymIx>, Option<TyId>)>,
    pub ret: Option<TyId>,
    /// Go: how many results.
    pub gives: u32,
    pub rets: Vec<ExId>,
    pub is_async: bool,
    pub is_gen: bool,
    pub has_body: bool,
    pub tparams: Vec<SymIx>,
    pub rest: bool,
    /// How many leading parameters a call must provide.
    pub required: u32,
    pub ctx: Option<CtxIx>,
    /// `x => x.kind === "a"`: what it says of its first parameter.
    pub tells: Option<Box<Cond>>,
}

/// `isFoo(x)`, `x instanceof Foo`, `"a" in x`
#[derive(Debug, Clone)]
pub struct Check {
    /// The variable or `this` that it is about,
    pub on: Checked,
    /// or this member of a member of that. `None` is one only known when the code runs.
    pub path: Box<[Option<Name>]>,
    pub by: By,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Checked {
    Sym(SymIx),
    This(ThisCtx),
}

/// A condition, as far as it tells the halves of a union apart.
#[derive(Debug, Clone)]
pub enum Cond {
    /// `x.kind === "a"`
    Is(Name, Name),
    /// `x.ok === true`
    Flag(Name, bool),
    /// `x.kind`
    Has(Name),
    Not(Box<Cond>),
    Both(Box<[Cond; 2]>),
    Either(Box<[Cond]>),
    /// It is about something else.
    Other,
    /// It may tell something that is not understood here.
    Unclear,
}

#[derive(Debug, Clone, Copy)]
pub enum By {
    /// The function asked.
    Call(ExId),
    Class(ExId),
    /// It has a member of this name, if that is known.
    In(Option<Name>),
    /// A member of it is something: that may leave less of a union, not more.
    Member,
}

#[derive(Debug, Clone)]
pub enum ImportName {
    Named(Name),
    Default,
    Namespace,
    /// `const x = require("m")`: whatever the module's `exports` ends up being.
    Require,
    /// `from a import b`: `b` in `a`, or else the module `a.b`.
    Sub(Name, Str),
}

#[derive(Debug, Clone)]
pub enum SymSrc {
    None,
    Import(Str, ImportName),
    Typed(TyId),
    Init(ExId),
    /// A generic parameter, with its constraint and default.
    TypeParam(Option<TyId>, Option<TyId>),
    /// `import A = B.C`
    AliasTy(TyId),
}

#[derive(Debug, Clone)]
pub struct Sym {
    pub name: Str,
    pub src: SymSrc,
    pub defs: Vec<DefIx>,
    /// Some check compares a member of it: `x.kind === "a"` tells which half of a union it is.
    pub sorted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RefKind {
    Call,
    New,
    Jsx,
    Extends,
    Use,
    Type,
    Import,
    Export,
    /// A key of an object literal, or a JSX prop, that supplies a declared member.
    Key,
}

impl RefKind {
    pub fn is_call(self) -> bool {
        matches!(self, RefKind::Call | RefKind::New | RefKind::Jsx)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Target {
    Ex(ExId),
    Ty(TyId),
    /// Name of an import or re-export specifier, by index into `spec_refs`.
    Spec(u32),
    /// Member `.1` of whatever type object literal `.0` is written for.
    Key(ShapeIx, Name),
    /// Prop `.1` of component `.0`.
    Prop(ExId, Name),
    /// Reference `.0` of [`crate::nom::Nom::refs`], and its last word.
    Nom(u32, Name),
}

#[derive(Debug, Clone)]
pub struct Ref {
    pub target: Target,
    pub kind: RefKind,
    pub pos: u32,
    pub line: u32,
    /// Arguments passed, for a call without spreads.
    pub argc: Option<u8>,
    /// Enclosing definition; `None` is module top level.
    pub from: Option<DefIx>,
}

#[derive(Debug, Clone)]
pub enum Export {
    Sym(SymIx),
    From(Str, Name),
    Namespace(Str),
    Ex(ExId),
    Def(DefIx),
}

/// A value handed to a place with a type of its own.
#[derive(Debug, Clone, Copy)]
pub struct Given {
    pub ex: ExId,
    pub want: CtxIx,
    pub line: u32,
}

/// Django: `check = ForeignKey(Check, related_name="pings")` in a class.
#[derive(Debug, Clone)]
pub struct Points {
    pub from: DefIx,
    pub to: ExId,
    /// What the other class calls its way back: `pings`, or `ping_set` where nothing is said.
    pub back: Name,
    /// `OneToOneField`: one object, and not a manager of many.
    pub one: bool,
}

/// Python: one parameter, and how it can be given.
#[derive(Debug, Clone)]
pub struct PyParam {
    pub name: Str,
    pub required: bool,
    pub by_place: bool,
    pub by_name: bool,
    /// `Literal[True]`: the values it takes, if they are listed.
    pub only: Vec<Name>,
}

/// Python: what a function takes, `self` left out.
#[derive(Debug, Clone, Default)]
pub struct Accepts {
    pub params: Vec<PyParam>,
    pub rest: bool,
    pub kwargs: bool,
    /// Has a `self` or `cls` that a call through the object supplies.
    pub on_object: bool,
    pub is_class: bool,
}

/// Python: what a call gives.
#[derive(Debug, Clone, Default)]
pub struct Passed {
    pub by_place: u32,
    /// Each with its line.
    pub by_name: Vec<(Str, u32)>,
    /// What is written out, `True`, `2` or `"rb"`: first those by place, then those by name.
    pub said: Vec<Option<Name>>,
    /// `*args`, `**kwargs`: any number more.
    pub star: bool,
    pub stars: bool,
}

/// Python: what decides how a class is made and which attributes it has.
#[derive(Debug, Clone, Default)]
pub struct PyClass {
    /// A metaclass or an unknown decorator may change anything.
    pub odd: bool,
    /// Its metaclass, unless that is `ABCMeta`.
    pub meta: Option<ExId>,
    /// Based on `ABC` or `Protocol` itself: Python makes no object of it while something is left out.
    pub strict: bool,
    /// Its `@abstractmethod`s.
    pub asks: Vec<Name>,
    /// Decorators to look at, and the class as their argument.
    pub remade: Vec<(ExId, Box<[ExId]>)>,
    /// `__init__` is written by `@dataclass` or `NamedTuple` from the fields.
    pub from_fields: bool,
    pub fields: Vec<PyParam>,
    /// Attributes appear while it runs: `setattr(self, ..)`.
    pub open: bool,
    /// Based on `Enum` or an exception, whose attributes are listed under this name.
    pub std: Option<&'static str>,
}

#[derive(Debug, Clone, Default)]
pub struct FileFacts {
    /// Comments and doc strings: changing these changes nothing.
    pub quiet: Vec<(u32, u32)>,
    pub accepts: rustc_hash::FxHashMap<FnIx, Accepts>,
    /// By position of the called name.
    pub passed: rustc_hash::FxHashMap<u32, Passed>,
    pub classes: rustc_hash::FxHashMap<DefIx, PyClass>,
    /// Functions whose signature a decorator or a second definition may change.
    pub loose: rustc_hash::FxHashSet<DefIx>,
    /// Attribute names set or asked for from outside the class: `x.a = 1`, `hasattr(x, "a")`.
    pub stored: Vec<Name>,
    /// `globals()[..] = ..`: names appear while it runs.
    pub open: bool,
    /// Python: `sys.path.insert(..)`, `with extend_sys_path(..)`. Where a module comes from changes while it runs.
    pub moves_path: bool,
    /// Fixtures every test nearby uses without naming them, and pytest hooks.
    pub autouse: Vec<DefIx>,
    /// Where a `#name` is used that no class around it declares.
    pub no_private: Vec<u32>,
    /// TypeScript: members that are `private`, or `protected` (false).
    pub kept: rustc_hash::FxHashMap<DefIx, bool>,
    /// TypeScript: abstract classes, and those of their members that are abstract.
    pub abstracts: rustc_hash::FxHashMap<DefIx, Vec<DefIx>>,
    /// Where a member is named as text, `x["get"]`: that way private ones may be used.
    pub quoted: Vec<u32>,
    /// Lines the author marked as errors on purpose: `@ts-expect-error`.
    pub excused: Vec<u32>,
    /// Python: those of them that speak of something else than what a call passes: `# type: ignore[union-attr]`.
    pub beside: Vec<u32>,
    pub exs: Vec<Ex>,
    pub tys: Vec<Ty>,
    pub defs: Vec<Def>,
    pub shapes: Vec<Shape>,
    pub funcs: Vec<Func>,
    pub syms: Vec<Sym>,
    pub refs: Vec<Ref>,
    pub ctxs: Vec<Ctx>,
    /// Values other than literals, where a declared type is wanted of them.
    pub given: Vec<Given>,
    /// Where a call's own result is wanted.
    pub call_ctx: rustc_hash::FxHashMap<ExId, CtxIx>,
    pub spec_refs: Vec<(Str, Name)>,
    pub exports: Vec<(Name, Export)>,
    pub stars: Vec<Str>,
    /// Files a `.d.ts` asks for in its first lines: `./fs.d.ts`, `types:node`.
    pub wants: Vec<Str>,
    /// Files next to a declaration file that it imports for no type of its own.
    pub idle: Vec<Str>,
    /// It has imports or exports, so its `declare module "x"` adds to an `x` that is there.
    pub is_module: bool,
    /// `@ts-nocheck`
    pub unchecked: bool,
    /// It has JSX, and the package `@jsxImportSource` names, or nothing.
    pub jsx: Option<Str>,
    /// Each `declare module "x" {..}` of a `.d.ts` outside the project that is no module itself.
    pub modules: Vec<(Str, std::sync::Arc<FileFacts>)>,
    /// Python: the names in `__all__`, when they are written out.
    pub listed: Option<Vec<Name>>,
    /// Declarations inside `declare module "x"` (or `declare global`, `None`),
    /// and top-level ones of a `.d.ts` that is not a module.
    pub ambient: Vec<(Option<Str>, DefIx)>,
    /// Every module specifier the file mentions.
    pub specs: Vec<Str>,
    pub py: bool,
    pub go: bool,
    /// Of a file of C or C++: what it says.
    pub c: Option<Box<crate::c::C>>,
    /// Of a language in `nom`: what it says.
    pub nom: Option<Box<crate::nom::Nom>>,
    pub php: Option<Box<crate::php::Php>>,
    /// Of a Rust file: what it says.
    pub rust: Option<Box<crate::rust::Rs>>,
    /// Of a Vue, Svelte or Astro file: the component, and where its scripts are. The rest is markup.
    pub component: Option<DefIx>,
    /// What it takes, as a value with a member for each.
    pub props: Option<ExId>,
    pub scripts: Vec<(u32, u32)>,
    /// Go: part of a plain build on this machine, and of one with some tags.
    pub built: bool,
    pub may_be_built: bool,
    /// Go: its `//go:build` line, where that asks for a version of Go.
    pub by_version: Option<Str>,
    /// Go: `f(g())`, by position of `f`: the one argument, which may give several values.
    pub handed_on: rustc_hash::FxHashMap<u32, ExId>,
    /// Go: `a, b := f()`, by position of `f`: how many values there is room for.
    pub fills: rustc_hash::FxHashMap<u32, u32>,
    /// Go: `package x`.
    pub package: Str,
    /// Go: stand-ins for types of other files that this one declares methods on.
    pub parts: Vec<(Name, DefIx)>,
    /// Go: `type A = B`.
    pub aliases: Vec<DefIx>,
    /// Python: where `passed` has what a call gives.
    pub call_at: rustc_hash::FxHashMap<ExId, u32>,
    /// Where a value may turn out to be more than its type says.
    pub checks: Vec<Check>,
    /// The types `true` and `false`.
    pub truths: rustc_hash::FxHashMap<TyId, bool>,
    /// Object literals that are one way of several, `a ? b : {..}`, and all of those.
    pub either: rustc_hash::FxHashMap<ShapeIx, ExId>,
    /// `f.on = ..`: names of members given to something later.
    pub assigned: rustc_hash::FxHashSet<Name>,
    /// Python: attributes with computed names are set on something here.
    pub dynamic: bool,
    /// Classes that are also tuples of their fields.
    pub tuples: Vec<DefIx>,
    /// Classes anything with the same members fits.
    pub protocols: Vec<DefIx>,
    /// Django: fields that refer to another class.
    pub points: Vec<Points>,
    /// pytest fixtures.
    pub fixtures: Vec<(Name, DefIx)>,
    /// `(a, b)` of `from a import b` -> `a.b`, which may be a module.
    pub subs: rustc_hash::FxHashMap<(Str, Name), Str>,
    /// What parses and is wrong all the same, with its line: a name declared twice in one place.
    pub twice: Vec<(u32, String)>,
    /// `const id = id("a")`: the name stands for the one being declared, which has no value yet.
    pub early: Vec<(u32, String)>,
    /// Go: a function with a result that can end without a return, `return a, b` where one is
    /// given, `a, b := 1`.
    pub miscounts: Vec<(u32, String)>,
    /// Go: imports whose names look alike: line, path, name, and whether it was given one.
    pub alike: Vec<(u32, Str, Str, bool)>,
    /// Overloads of which only some are exported.
    pub uneven: Vec<(u32, String)>,
    /// Go: locals and imports nothing uses, which its compiler refuses.
    pub unused: Vec<(u32, String)>,
    /// Go: imports no name of which is used here, going by the path: line, path, name, and whether it was given one.
    pub idle_imports: Vec<(u32, Str, Str, bool)>,
    /// Of a language that is read by name only: which.
    pub plain: Option<&'static str>,
    /// There: what stands before the name of each reference.
    pub before: Vec<u8>,
    pub parse_errors: u32,
    /// Line of the first syntax error, and what is wrong.
    pub first_error: Option<(u32, Str)>,
    /// The parser gave up: this file's facts are incomplete.
    pub panicked: bool,
}

/// Expressions that say the same wherever they stand, by what they say.
#[derive(Default)]
pub struct Shared(rustc_hash::FxHashMap<(u8, u32, Name), ExId>);

impl Shared {
    pub fn add(&mut self, exs: &mut Vec<Ex>, e: Ex) -> ExId {
        let key = match e {
            Ex::Sym(s) => (0, s, 0),
            Ex::Global(n) => (1, 0, n),
            Ex::Lit(n) => (2, 0, n),
            Ex::Member(o, n) => (3, o, n),
            Ex::This(ThisCtx::Inst(d)) => (4, d, 0),
            Ex::This(ThisCtx::Static(d)) => (5, d, 0),
            Ex::This(ThisCtx::Shape(s)) => (6, s, 0),
            Ex::This(ThisCtx::None) => (7, 0, 0),
            Ex::Str => (8, 0, 0),
            _ => {
                exs.push(e);
                return exs.len() as u32 - 1;
            }
        };
        *self.0.entry(key).or_insert_with(|| {
            exs.push(e);
            exs.len() as u32 - 1
        })
    }
}

impl FileFacts {
    /// Is it TypeScript or JavaScript, alone or in markup?
    pub fn is_script(&self) -> bool {
        !self.py && !self.go && self.nom.is_none() && self.php.is_none() && self.c.is_none() && self.rust.is_none() && self.plain.is_none()
    }

    /// Gives back what the vectors took for growing.
    pub fn fit(mut self) -> Self {
        self.exs.shrink_to_fit();
        self.tys.shrink_to_fit();
        self.defs.shrink_to_fit();
        self.shapes.shrink_to_fit();
        self.shapes.iter_mut().for_each(|s| s.members.shrink_to_fit());
        self.funcs.shrink_to_fit();
        self.syms.shrink_to_fit();
        self.refs.shrink_to_fit();
        self.ctxs.shrink_to_fit();
        self.given.shrink_to_fit();
        self
    }

    pub fn in_markup(&self, pos: u32) -> bool {
        self.component.is_some() && !self.scripts.iter().any(|s| s.0 <= pos && pos < s.1)
    }

    /// Go: is this only a stand-in for a type another file declares?
    pub fn is_part(&self, d: DefIx) -> bool {
        self.parts.iter().any(|p| p.1 == d)
    }
}
