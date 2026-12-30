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

/// A lowered value expression. Only what can influence "which definition is this".
#[derive(Debug, Clone)]
pub enum Ex {
    Unknown,
    /// Literals and operators: a value that never has project members.
    Prim,
    Str,
    Sym(SymIx),
    Global(Str),
    This(ThisCtx),
    Super(ThisCtx),
    Member(ExId, Str),
    Index(ExId),
    Call(ExId, Box<[ExId]>, Box<[TyId]>),
    New(ExId, Box<[ExId]>, Box<[TyId]>),
    Await(ExId),
    /// One element of an iterable (`for (const x of xs)`).
    Elem(ExId),
    Array(Box<[ExId]>),
    Obj(ShapeIx),
    Fn(FnIx),
    Class(DefIx),
    OneOf(Box<[ExId]>),
    As(TyId),
    /// `import("x")` or `require("x")`.
    Module(Str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    Global(Str, Box<[TyId]>),
    Qual(TyId, Str),
    Typeof(ExId),
    Array(TyId),
    Tuple(Box<[TyId]>),
    Union(Box<[TyId]>),
    Inter(Box<[TyId]>),
    Shape(ShapeIx),
    Fn(Box<[TyId]>, TyId),
    This(ThisCtx),
    Index(TyId, Option<Str>),
    Module(Str, Option<Str>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Function,
    Method,
    Class,
    Interface,
    Type,
    Enum,
    Variable,
    Property,
    Namespace,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Function => "function",
            Kind::Method => "method",
            Kind::Class => "class",
            Kind::Interface => "interface",
            Kind::Type => "type",
            Kind::Enum => "enum",
            Kind::Variable => "variable",
            Kind::Property => "property",
            Kind::Namespace => "namespace",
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
    /// Class, interface or object that owns this member.
    pub owner: Option<DefIx>,
    /// Lexically enclosing definition.
    pub parent: Option<DefIx>,
    pub sym: Option<SymIx>,
    pub exported: bool,
    pub shape: Option<ShapeIx>,
    pub func: Option<FnIx>,
    pub ty: Option<TyId>,
    pub init: Option<ExId>,
    /// `class A extends <expr>`.
    pub extends: Option<ExId>,
    /// Interface `extends` and class `implements`.
    pub bases: Vec<TyId>,
    /// Generic parameters, in order.
    pub tparams: Vec<SymIx>,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub name: Str,
    pub is_static: bool,
    pub accessor: bool,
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
    /// Call signature's return type: `{ (x: A): B }`.
    pub call: Option<TyId>,
}

#[derive(Debug, Clone, Default)]
pub struct Func {
    pub params: Vec<(Option<SymIx>, Option<TyId>)>,
    pub ret: Option<TyId>,
    pub rets: Vec<ExId>,
    pub is_async: bool,
    pub is_gen: bool,
    pub has_body: bool,
    pub tparams: Vec<SymIx>,
    /// Passed as argument `.1` of the call to `.0`: its parameters get their
    /// types from there.
    pub ctx: Option<(ExId, u32)>,
    pub ctx_ty: Option<TyId>,
}

#[derive(Debug, Clone)]
pub enum ImportName {
    Named(Str),
    Default,
    Namespace,
}

#[derive(Debug, Clone)]
pub enum SymSrc {
    None,
    Import(Str, ImportName),
    Typed(TyId),
    Init(ExId),
    /// `const { key } = value`
    Field(ExId, Str),
    FieldTy(TyId, Str),
    /// Untyped parameter `.1` of function `.0`.
    Param(FnIx, u32),
    /// `({ key }) => ...`
    ParamField(FnIx, u32, Str),
    /// A generic parameter, with its constraint.
    TypeParam(Option<TyId>),
    /// `import A = B.C`
    AliasTy(TyId),
}

#[derive(Debug, Clone)]
pub struct Sym {
    pub name: Str,
    pub src: SymSrc,
    pub defs: Vec<DefIx>,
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
}

#[derive(Debug, Clone)]
pub struct Ref {
    pub target: Target,
    pub kind: RefKind,
    pub pos: u32,
    pub line: u32,
    /// Enclosing definition; `None` is module top level.
    pub from: Option<DefIx>,
}

#[derive(Debug, Clone)]
pub enum Export {
    Sym(SymIx),
    From(Str, Str),
    Namespace(Str),
    Ex(ExId),
    Def(DefIx),
}

#[derive(Debug, Clone, Default)]
pub struct FileFacts {
    pub exs: Vec<Ex>,
    pub tys: Vec<Ty>,
    pub defs: Vec<Def>,
    pub shapes: Vec<Shape>,
    pub funcs: Vec<Func>,
    pub syms: Vec<Sym>,
    pub refs: Vec<Ref>,
    pub spec_refs: Vec<(Str, Str)>,
    pub exports: Vec<(Str, Export)>,
    pub stars: Vec<Str>,
    /// Every module specifier the file mentions.
    pub specs: Vec<Str>,
    pub parse_errors: u32,
    /// The parser gave up: this file's facts are incomplete.
    pub panicked: bool,
}
