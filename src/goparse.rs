//! A Go parser made for one purpose: names, types and calls, fast, also in files
//! that do not compile right now. Precedence of operators is not kept, because no
//! answer depends on it.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum T {
    Eof,
    Semi,
    Name,
    Num,
    Str,
    Break,
    Case,
    Chan,
    Const,
    Continue,
    Default,
    Defer,
    Else,
    Fallthrough,
    For,
    Func,
    Go,
    Goto,
    If,
    Import,
    Interface,
    Map,
    Package,
    Range,
    Return,
    Select,
    Struct,
    Switch,
    Type,
    Var,
    LParen,
    RParen,
    LBrack,
    RBrack,
    LBrace,
    RBrace,
    Comma,
    Dot,
    Dots,
    Colon,
    Define,
    Assign,
    /// `+=` and the like.
    OpAssign,
    /// `++`, `--`
    Step,
    Arrow,
    Star,
    And,
    Tilde,
    Not,
    Plus,
    Minus,
    Caret,
    /// `/ % | << >> &^`
    Bin,
    /// `== != < <= > >= && ||`: gives a bool.
    Test,
}

#[derive(Clone, Copy)]
struct Tok {
    t: T,
    pos: u32,
    end: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Id<'s> {
    pub pos: u32,
    pub s: &'s str,
}

/// An expression or a type: Go's grammar cannot always tell them apart either.
#[derive(Debug)]
pub enum E<'s> {
    Bad,
    Name(Id<'s>),
    Num,
    Str,
    Func(Box<Sig<'s>>, Vec<S<'s>>),
    /// `T{k: v, ..}`; no type where the outer literal implies it.
    Lit(Option<Box<E<'s>>>, Vec<(Option<E<'s>>, E<'s>)>),
    Paren(Box<E<'s>>),
    Sel(Box<E<'s>>, Id<'s>),
    /// `x[i]`, `F[int]`, `Pair[K, V]`
    Index(Box<E<'s>>, Vec<E<'s>>),
    Slice(Box<E<'s>>, Vec<E<'s>>),
    /// `x.(T)`; none for `x.(type)`.
    Assert(Box<E<'s>>, Option<Box<E<'s>>>),
    Call(Box<Call<'s>>),
    /// `*x` or a pointer type.
    Star(Box<E<'s>>),
    /// `&x`, `-x`, `^x`, `~T`: the same kind of value.
    Same(Box<E<'s>>),
    Not(Box<E<'s>>),
    Recv(Box<E<'s>>),
    /// Operands of a chain of operators, and whether the result is a bool.
    Ops(Vec<E<'s>>, bool),
    ArrayT(Option<Box<E<'s>>>, Box<E<'s>>),
    MapT(Box<E<'s>>, Box<E<'s>>),
    ChanT(Box<E<'s>>),
    FuncT(Box<Sig<'s>>),
    StructT(Vec<Field<'s>>),
    IfaceT(Vec<Elem<'s>>),
}

#[derive(Debug)]
pub struct Call<'s> {
    pub f: E<'s>,
    pub args: Vec<E<'s>>,
    /// `f(xs...)`
    pub spread: bool,
}

#[derive(Debug, Default)]
pub struct Sig<'s> {
    pub params: Vec<Param<'s>>,
    pub results: Vec<Param<'s>>,
}

#[derive(Debug)]
pub struct Param<'s> {
    pub names: Vec<Id<'s>>,
    pub ty: E<'s>,
    pub rest: bool,
}

#[derive(Debug)]
pub struct Field<'s> {
    /// None when embedded.
    pub names: Vec<Id<'s>>,
    pub ty: E<'s>,
    pub start: u32,
    pub end: u32,
}

#[derive(Debug)]
pub enum Elem<'s> {
    Method(Id<'s>, Sig<'s>, u32),
    Embed(E<'s>),
    /// `~int | ~string`: says which types fit, adds no methods.
    Union(Vec<E<'s>>),
}

#[derive(Debug)]
pub enum S<'s> {
    Expr(E<'s>),
    Exprs(Vec<E<'s>>),
    /// `a, b := x, y`, `a = b`, `a += b`
    Assign {
        lhs: Vec<E<'s>>,
        rhs: Vec<E<'s>>,
        define: bool,
        /// `x += y` reads `x`, which `x = y` does not.
        op: bool,
    },
    /// The values, and where it stands.
    Return(Vec<E<'s>>, u32),
    Block(Vec<S<'s>>),
    If(Option<Box<S<'s>>>, Option<E<'s>>, Vec<S<'s>>, Option<Box<S<'s>>>),
    Switch(Option<Box<S<'s>>>, Option<Box<S<'s>>>, Vec<(Vec<E<'s>>, Vec<S<'s>>)>),
    /// `switch v := x.(type)`
    TypeSwitch(Option<Box<S<'s>>>, Option<Id<'s>>, E<'s>, Vec<(Vec<E<'s>>, Vec<S<'s>>)>),
    Select(Vec<(Option<S<'s>>, Vec<S<'s>>)>),
    For(Option<Box<S<'s>>>, Option<Box<S<'s>>>, Option<Box<S<'s>>>, Vec<S<'s>>),
    Range {
        lhs: Vec<E<'s>>,
        define: bool,
        over: E<'s>,
        body: Vec<S<'s>>,
    },
    Decl(Decl<'s>),
    /// `L: for ..`
    Label(&'s str, Box<S<'s>>),
    /// `break L`, `continue`, `goto L` or `fallthrough`, and the label.
    Jump(Jump, Option<&'s str>),
    Empty,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Jump {
    Break,
    Continue,
    Goto,
    Through,
}

#[derive(Debug)]
pub struct TypeSpec<'s> {
    pub name: Id<'s>,
    pub tparams: Vec<Param<'s>>,
    pub alias: bool,
    pub ty: E<'s>,
    pub start: u32,
    /// Where the type itself begins.
    pub at: u32,
    pub end: u32,
}

#[derive(Debug)]
pub struct ValueSpec<'s> {
    pub names: Vec<Id<'s>>,
    pub ty: Option<E<'s>>,
    pub values: Vec<E<'s>>,
    pub start: u32,
    pub at: Option<u32>,
    pub end: u32,
}

#[derive(Debug)]
pub struct FuncDecl<'s> {
    pub name: Id<'s>,
    pub recv: Option<Param<'s>>,
    pub tparams: Vec<Param<'s>>,
    pub sig: Sig<'s>,
    pub body: Option<Vec<S<'s>>>,
    pub start: u32,
    pub at: Option<u32>,
    pub end: u32,
}

#[derive(Debug)]
pub enum Decl<'s> {
    /// Name, path, position of the path.
    Import(Vec<(Option<Id<'s>>, &'s str, u32)>),
    Const(Vec<ValueSpec<'s>>),
    Var(Vec<ValueSpec<'s>>),
    Type(Vec<TypeSpec<'s>>),
    Func(Box<FuncDecl<'s>>),
}

#[derive(Default)]
pub struct File<'s> {
    pub package: Option<Id<'s>>,
    pub decls: Vec<Decl<'s>>,
    pub comments: Vec<(u32, u32)>,
    pub errors: Errors,
    /// Where functions with results end that can get there without a return.
    pub open_ends: Vec<u32>,
}

fn keyword(s: &str) -> T {
    match s {
        "break" => T::Break,
        "case" => T::Case,
        "chan" => T::Chan,
        "const" => T::Const,
        "continue" => T::Continue,
        "default" => T::Default,
        "defer" => T::Defer,
        "else" => T::Else,
        "fallthrough" => T::Fallthrough,
        "for" => T::For,
        "func" => T::Func,
        "go" => T::Go,
        "goto" => T::Goto,
        "if" => T::If,
        "import" => T::Import,
        "interface" => T::Interface,
        "map" => T::Map,
        "package" => T::Package,
        "range" => T::Range,
        "return" => T::Return,
        "select" => T::Select,
        "struct" => T::Struct,
        "switch" => T::Switch,
        "type" => T::Type,
        "var" => T::Var,
        _ => T::Name,
    }
}

/// Text to tokens, with the semicolons Go puts at line ends.
/// How many places do not read as Go, and where the first is.
#[derive(Clone, Copy, Default, Debug)]
pub struct Errors {
    pub count: u32,
    pub first: u32,
}

impl Errors {
    fn add(&mut self, pos: u32) {
        if self.count == 0 {
            self.first = pos;
        }
        self.count += 1;
    }
}

fn lex(text: &str, comments: &mut Vec<(u32, u32)>, errors: &mut Errors, surface: bool) -> Vec<Tok> {
    let b = text.as_bytes();
    let mut out: Vec<Tok> = Vec::with_capacity(b.len() / 4);
    let mut i = 0;
    let ends = |out: &Vec<Tok>| {
        out.last().is_some_and(|t| {
            matches!(
                t.t,
                T::Name
                    | T::Num
                    | T::Str
                    | T::Break
                    | T::Continue
                    | T::Fallthrough
                    | T::Return
                    | T::Step
                    | T::RParen
                    | T::RBrack
                    | T::RBrace
            )
        })
    };
    let semi = |out: &mut Vec<Tok>, at: usize| out.push(Tok { t: T::Semi, pos: at as u32, end: at as u32 });
    // In the head of a top-level function, and how many brackets are open there.
    let (mut head, mut open) = (false, 0i32);
    while i < b.len() {
        let s = i;
        let c = b[i];
        if surface {
            match c {
                b'f' if i == 0 || b[i - 1] == b'\n' => (head, open) = (b[i..].starts_with(b"func "), 0),
                b'(' | b'[' => open += 1,
                b')' | b']' | b'}' => open -= 1,
                b'{' if head && open == 0 && !out.last().is_some_and(|t| matches!(t.t, T::Struct | T::Interface)) => {
                    let n = body(&b[i..]);
                    out.push(Tok { t: T::LBrace, pos: i as u32, end: i as u32 + 1 });
                    out.push(Tok { t: T::RBrace, pos: (i + n - 1) as u32, end: (i + n) as u32 });
                    head = false;
                    i += n;
                    continue;
                }
                b'{' => open += 1,
                _ => {}
            }
        }
        let next = b.get(i + 1).copied().unwrap_or(0);
        let mut one = |t: T, n: usize| {
            out.push(Tok { t, pos: s as u32, end: (s + n) as u32 });
            n
        };
        i += match c {
            b'\n' => {
                if ends(&out) {
                    semi(&mut out, i);
                }
                1
            }
            b' ' | b'\t' | b'\r' => 1,
            b'/' if next == b'/' => {
                let n = memchr(b'\n', &b[i..]).unwrap_or(b.len() - i);
                // `//go:build linux` means something.
                if !b[i..].starts_with(b"//go:") {
                    comments.push((i as u32, (i + n) as u32));
                }
                n
            }
            b'/' if next == b'*' => {
                let n = text[i + 2..].find("*/").map_or(b.len() - i, |n| n + 4);
                comments.push((i as u32, (i + n) as u32));
                if ends(&out) && b[i..i + n].contains(&b'\n') {
                    semi(&mut out, i);
                }
                n
            }
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | 0x80.. => {
                let n = b[i..].iter().position(|c| !(c.is_ascii_alphanumeric() || *c == b'_' || *c >= 0x80)).unwrap_or(b.len() - i);
                one(keyword(&text[i..i + n]), n)
            }
            b'0'..=b'9' => one(T::Num, number(&b[i..])),
            b'.' if next.is_ascii_digit() => one(T::Num, number(&b[i..])),
            b'"' | b'\'' => {
                let mut j = i + 1;
                while j < b.len() && b[j] != c && b[j] != b'\n' {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                if b.get(j) != Some(&c) {
                    errors.add(i as u32);
                    one(T::Str, j.min(b.len()) - i)
                } else {
                    one(if c == b'"' { T::Str } else { T::Num }, j + 1 - i)
                }
            }
            b'`' => {
                let n = memchr(b'`', &b[i + 1..]).map_or(b.len() - i, |n| n + 2);
                one(T::Str, n)
            }
            _ => {
                let third = b.get(i + 2).copied().unwrap_or(0);
                match (c, next, third) {
                    (b'.', b'.', b'.') => one(T::Dots, 3),
                    (b'<', b'<', b'=') | (b'>', b'>', b'=') | (b'&', b'^', b'=') => one(T::OpAssign, 3),
                    (b'<', b'<', _) | (b'>', b'>', _) | (b'&', b'^', _) => one(T::Bin, 2),
                    (b'<', b'-', _) => one(T::Arrow, 2),
                    (b'&', b'&', _) | (b'|', b'|', _) | (b'=' | b'!' | b'<' | b'>', b'=', _) => one(T::Test, 2),
                    (b':', b'=', _) => one(T::Define, 2),
                    (b'+', b'+', _) | (b'-', b'-', _) => one(T::Step, 2),
                    (b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^', b'=', _) => one(T::OpAssign, 2),
                    (b'<' | b'>', ..) => one(T::Test, 1),
                    (b'/' | b'%' | b'|', ..) => one(T::Bin, 1),
                    (b'(', ..) => one(T::LParen, 1),
                    (b')', ..) => one(T::RParen, 1),
                    (b'[', ..) => one(T::LBrack, 1),
                    (b']', ..) => one(T::RBrack, 1),
                    (b'{', ..) => one(T::LBrace, 1),
                    (b'}', ..) => one(T::RBrace, 1),
                    (b',', ..) => one(T::Comma, 1),
                    (b';', ..) => one(T::Semi, 1),
                    (b'.', ..) => one(T::Dot, 1),
                    (b':', ..) => one(T::Colon, 1),
                    (b'=', ..) => one(T::Assign, 1),
                    (b'*', ..) => one(T::Star, 1),
                    (b'&', ..) => one(T::And, 1),
                    (b'~', ..) => one(T::Tilde, 1),
                    (b'!', ..) => one(T::Not, 1),
                    (b'+', ..) => one(T::Plus, 1),
                    (b'-', ..) => one(T::Minus, 1),
                    (b'^', ..) => one(T::Caret, 1),
                    _ => {
                        errors.add(i as u32);
                        1
                    }
                }
            }
        };
    }
    if ends(&out) {
        semi(&mut out, b.len());
    }
    out.push(Tok { t: T::Eof, pos: b.len() as u32, end: b.len() as u32 });
    out
}

/// The length of a `{..}`, whatever is in it.
fn body(b: &[u8]) -> usize {
    let (mut i, mut open) = (0, 0);
    while i < b.len() {
        match b[i] {
            b'{' => open += 1,
            b'}' => {
                open -= 1;
                if open == 0 {
                    return i + 1;
                }
            }
            q @ (b'"' | b'\'') => {
                i += 1;
                while i < b.len() && b[i] != q && b[i] != b'\n' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'`' => i += 1 + memchr(b'`', &b[i + 1..]).unwrap_or(b.len()),
            b'/' if b.get(i + 1) == Some(&b'/') => i += memchr(b'\n', &b[i..]).unwrap_or(b.len()),
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i += 2;
                while i + 1 < b.len() && !b[i..].starts_with(b"*/") {
                    i += 1;
                }
                i += 1;
            }
            _ => {}
        }
        i += 1;
    }
    b.len()
}

fn memchr(c: u8, b: &[u8]) -> Option<usize> {
    b.iter().position(|x| *x == c)
}

fn number(b: &[u8]) -> usize {
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let sign = matches!(c, b'+' | b'-')
            && matches!(b[i - 1], b'e' | b'E' | b'p' | b'P')
            && !(b.len() > 1 && matches!(b[1], b'x' | b'X') && matches!(b[i - 1], b'e' | b'E'));
        if !(c.is_ascii_alphanumeric() || c == b'.' || c == b'_' || (i > 0 && sign)) {
            break;
        }
        i += 1;
    }
    i.max(1)
}

struct P<'s> {
    text: &'s str,
    toks: Vec<Tok>,
    i: usize,
    /// Below zero in the head of `if`, `for` and `switch`, where `T {` starts the block.
    lev: i32,
    depth: u32,
    errors: Errors,
    /// Function bodies are passed over.
    surface: bool,
    open_ends: Vec<u32>,
}

/// Deeper nesting than any person writes.
const MAX_DEPTH: u32 = 400;

pub fn parse(text: &str) -> File<'_> {
    parse_as(text, false)
}

/// Without the bodies of functions.
pub fn parse_surface(text: &str) -> File<'_> {
    parse_as(text, true)
}

fn parse_as(text: &str, surface: bool) -> File<'_> {
    let mut f = File::default();
    let mut errors = Errors::default();
    let toks = lex(text, &mut f.comments, &mut errors, surface);
    let mut p = P { text, toks, i: 0, lev: 0, depth: 0, errors, surface, open_ends: vec![] };
    p.file(&mut f);
    f.errors = p.errors;
    f.open_ends = p.open_ends;
    f
}

impl<'s> P<'s> {
    fn t(&self) -> T {
        self.toks[self.i].t
    }

    fn peek(&self, n: usize) -> T {
        self.toks.get(self.i + n).map_or(T::Eof, |t| t.t)
    }

    fn pos(&self) -> u32 {
        self.toks[self.i].pos
    }

    /// Where the last token ended.
    fn end(&self) -> u32 {
        if self.i == 0 { 0 } else { self.toks[self.i - 1].end }
    }

    fn next(&mut self) {
        if self.i + 1 < self.toks.len() {
            self.i += 1;
        }
    }

    fn eat(&mut self, t: T) -> bool {
        let yes = self.t() == t;
        if yes {
            self.next();
        }
        yes
    }

    fn bad(&mut self) {
        let pos = self.toks[self.i].pos;
        self.errors.add(pos);
    }

    fn want(&mut self, t: T) -> bool {
        let yes = self.eat(t);
        if !yes {
            self.bad();
        }
        yes
    }

    fn id(&mut self) -> Option<Id<'s>> {
        let k = self.toks[self.i];
        if k.t != T::Name {
            self.bad();
            return None;
        }
        self.next();
        Some(Id { pos: k.pos, s: &self.text[k.pos as usize..k.end as usize] })
    }

    /// Ends a statement; after an error, goes on at the next one.
    fn done(&mut self) {
        if matches!(self.t(), T::RParen | T::RBrace | T::Eof) || self.eat(T::Semi) {
            return;
        }
        self.bad();
        let mut depth = 0;
        loop {
            match self.t() {
                T::Eof => return,
                T::Semi if depth == 0 => {
                    self.next();
                    return;
                }
                T::LParen | T::LBrack | T::LBrace => depth += 1,
                T::RParen | T::RBrack | T::RBrace => {
                    if depth == 0 {
                        return;
                    }
                    depth -= 1;
                }
                _ => {}
            }
            // A new declaration at the left edge: whatever was open is over.
            if self.at_edge() && matches!(self.t(), T::Func | T::Type | T::Var | T::Const) {
                return;
            }
            self.next();
        }
    }

    fn at_edge(&self) -> bool {
        let p = self.pos() as usize;
        p == 0 || self.text.as_bytes()[p - 1] == b'\n'
    }

    fn file(&mut self, f: &mut File<'s>) {
        if self.want(T::Package) {
            f.package = self.id();
            self.done();
        }
        while self.t() != T::Eof {
            let at = self.i;
            let import = self.t() == T::Import;
            if let Some(d) = self.decl(true) {
                if import && f.decls.last().is_some_and(|d| !matches!(d, Decl::Import(_))) {
                    self.errors.add(self.toks[at].pos);
                }
                f.decls.push(d);
                self.done();
            }
            if self.i == at {
                // Nothing here starts a declaration.
                if self.t() != T::Semi {
                    self.bad();
                }
                self.next();
                while self.t() != T::Eof && !(self.at_edge() && matches!(self.t(), T::Func | T::Type | T::Var | T::Const | T::Import)) {
                    self.next();
                }
            }
        }
    }

    // ── Declarations ──────────────────────────────────────────────────────

    fn group<X>(&mut self, one: impl Fn(&mut Self) -> Option<X>) -> Vec<X> {
        let mut out = vec![];
        if !self.eat(T::LParen) {
            out.extend(one(self));
            return out;
        }
        while !matches!(self.t(), T::RParen | T::Eof) {
            let at = self.i;
            out.extend(one(self));
            self.done();
            if self.i == at {
                self.bad();
                self.next();
            }
        }
        self.want(T::RParen);
        out
    }

    fn decl(&mut self, top: bool) -> Option<Decl<'s>> {
        let start = self.pos();
        Some(match self.t() {
            T::Import => {
                self.next();
                Decl::Import(self.group(|p| {
                    let name = match p.t() {
                        T::Name => p.id(),
                        T::Dot => {
                            let pos = p.pos();
                            p.next();
                            Some(Id { pos, s: "." })
                        }
                        _ => None,
                    };
                    let k = p.toks[p.i];
                    if !p.want(T::Str) {
                        return None;
                    }
                    let path = p.text[k.pos as usize..k.end as usize].trim_matches(['"', '`']);
                    Some((name, path, k.pos))
                }))
            }
            T::Const => {
                self.next();
                Decl::Const(self.group(Self::values))
            }
            T::Var => {
                self.next();
                Decl::Var(self.group(Self::values))
            }
            T::Type => {
                self.next();
                Decl::Type(self.group(Self::type_spec))
            }
            T::Func if top => Decl::Func(Box::new(self.func_decl(start)?)),
            _ => return None,
        })
    }

    fn values(&mut self) -> Option<ValueSpec<'s>> {
        let start = self.pos();
        let mut names = vec![self.id()?];
        while self.eat(T::Comma) {
            names.extend(self.id());
        }
        let ty = if matches!(self.t(), T::Assign | T::Semi | T::RParen | T::Eof) { None } else { self.ty() };
        let mut values = vec![];
        let mut at = None;
        if self.eat(T::Assign) {
            at = Some(self.pos());
            values = self.exprs();
        }
        Some(ValueSpec { names, ty, values, start, at, end: self.end() })
    }

    fn type_spec(&mut self) -> Option<TypeSpec<'s>> {
        let start = self.pos();
        let name = self.id()?;
        let mut tparams = vec![];
        // `type T[P any]` and `type T [N]int` start alike.
        if self.t() == T::LBrack
            && self.peek(1) == T::Name
            && !matches!(self.peek(2), T::RBrack | T::Dot | T::Plus | T::Minus | T::Bin | T::LParen)
        {
            tparams = self.tparams();
        }
        let alias = self.eat(T::Assign);
        let at = self.pos();
        let ty = self.ty().unwrap_or(E::Bad);
        Some(TypeSpec { name, tparams, alias, ty, start, at, end: self.end() })
    }

    fn tparams(&mut self) -> Vec<Param<'s>> {
        self.want(T::LBrack);
        let mut out = vec![];
        while !matches!(self.t(), T::RBrack | T::Eof) {
            let mut names = vec![];
            names.extend(self.id());
            while self.eat(T::Comma) {
                names.extend(self.id());
            }
            let ty = self.constraint();
            out.push(Param { names, ty, rest: false });
            if !self.eat(T::Comma) {
                break;
            }
        }
        self.want(T::RBrack);
        out
    }

    /// `any`, `~int | ~string`, `interface{ .. }`
    fn constraint(&mut self) -> E<'s> {
        let mut all = vec![];
        loop {
            self.eat(T::Tilde);
            all.extend(self.ty());
            if !(self.t() == T::Bin && self.text.as_bytes()[self.pos() as usize] == b'|') {
                break;
            }
            self.next();
        }
        if all.len() == 1 { all.remove(0) } else { E::IfaceT(vec![Elem::Union(all)]) }
    }

    fn func_decl(&mut self, start: u32) -> Option<FuncDecl<'s>> {
        self.want(T::Func);
        let recv = if self.t() == T::LParen { self.params().into_iter().next() } else { None };
        let name = self.id()?;
        let tparams = if self.t() == T::LBrack { self.tparams() } else { vec![] };
        let sig = self.sig();
        let at = (self.t() == T::LBrace).then(|| self.pos());
        self.lev = 0;
        let body = at.is_some().then(|| if self.surface { self.skip_block() } else { self.body(&sig) });
        Some(FuncDecl { name, recv, tparams, sig, body, start, at, end: self.end() })
    }

    fn sig(&mut self) -> Sig<'s> {
        let params = self.params();
        let results = match self.t() {
            T::LParen => self.params(),
            _ if self.starts_type() => {
                let ty = self.ty().unwrap_or(E::Bad);
                vec![Param { names: vec![], ty, rest: false }]
            }
            _ => vec![],
        };
        Sig { params, results }
    }

    /// `(a, b int, c ...string)` or `(int, string)`
    fn params(&mut self) -> Vec<Param<'s>> {
        if !self.want(T::LParen) {
            return vec![];
        }
        // Each entry: a name and a type, or one thing that may be either.
        let mut raw: Vec<(Option<Id<'s>>, Option<E<'s>>, bool)> = vec![];
        while !matches!(self.t(), T::RParen | T::Eof) {
            let at = self.i;
            if self.t() == T::Name {
                // `xs []T`, `m Map[K]`: a type of its own only if nothing follows.
                let errors = self.errors;
                let whole = self.ty();
                if matches!(self.t(), T::Comma | T::RParen) {
                    raw.push((None, whole, false));
                } else {
                    (self.i, self.errors) = (at, errors);
                    let n = self.id();
                    let rest = self.eat(T::Dots);
                    raw.push((n, self.ty(), rest));
                }
            } else {
                let rest = self.eat(T::Dots);
                raw.push((None, self.ty(), rest));
            }
            if !self.eat(T::Comma) {
                break;
            }
        }
        if !self.want(T::RParen) {
            // Skip to the end of this list.
            while !matches!(self.t(), T::RParen | T::LBrace | T::Semi | T::Eof) {
                self.next();
            }
            self.eat(T::RParen);
        }
        let named = raw.iter().any(|r| r.0.is_some());
        let mut out: Vec<Param<'s>> = vec![];
        let mut waiting = vec![];
        for (n, t, rest) in raw {
            match (n, t) {
                (Some(n), t) => {
                    waiting.push(n);
                    out.push(Param { names: std::mem::take(&mut waiting), ty: t.unwrap_or(E::Bad), rest });
                }
                (None, Some(E::Name(n))) if named => waiting.push(n),
                (None, t) => out.push(Param { names: vec![], ty: t.unwrap_or(E::Bad), rest }),
            }
        }
        out
    }

    // ── Types ─────────────────────────────────────────────────────────────

    fn starts_type(&self) -> bool {
        matches!(self.t(), T::Name | T::Star | T::LBrack | T::Map | T::Chan | T::Func | T::Struct | T::Interface | T::LParen | T::Arrow)
    }

    fn deeper(&mut self) -> bool {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            self.bad();
            self.depth -= 1;
            return false;
        }
        true
    }

    fn ty(&mut self) -> Option<E<'s>> {
        if !self.deeper() {
            return None;
        }
        let t = self.ty_in();
        self.depth -= 1;
        t
    }

    fn ty_in(&mut self) -> Option<E<'s>> {
        Some(match self.t() {
            T::Name => {
                let mut t = E::Name(self.id()?);
                if self.t() == T::Dot {
                    self.next();
                    t = E::Sel(Box::new(t), self.id()?);
                }
                if self.t() == T::LBrack && !matches!(self.peek(1), T::RBrack | T::Num | T::Dots) {
                    self.next();
                    let mut a = vec![];
                    while !matches!(self.t(), T::RBrack | T::Eof) {
                        a.extend(self.ty());
                        if !self.eat(T::Comma) {
                            break;
                        }
                    }
                    self.want(T::RBrack);
                    t = E::Index(Box::new(t), a);
                }
                t
            }
            T::Star => {
                self.next();
                E::Star(Box::new(self.ty()?))
            }
            T::LParen => {
                self.next();
                let t = self.ty();
                self.want(T::RParen);
                E::Paren(Box::new(t?))
            }
            T::LBrack => {
                self.next();
                let mut n = None;
                if !matches!(self.t(), T::RBrack | T::Dots) {
                    let lev = std::mem::replace(&mut self.lev, 0);
                    n = Some(Box::new(self.expr()));
                    self.lev = lev;
                }
                self.eat(T::Dots);
                self.want(T::RBrack);
                E::ArrayT(n, Box::new(self.ty()?))
            }
            T::Map => {
                self.next();
                self.want(T::LBrack);
                let k = self.ty();
                self.want(T::RBrack);
                E::MapT(Box::new(k?), Box::new(self.ty()?))
            }
            T::Arrow => {
                self.next();
                self.want(T::Chan);
                E::ChanT(Box::new(self.ty()?))
            }
            T::Chan => {
                self.next();
                self.eat(T::Arrow);
                E::ChanT(Box::new(self.ty()?))
            }
            T::Func => {
                self.next();
                E::FuncT(Box::new(self.sig()))
            }
            T::Struct => self.struct_ty(),
            T::Interface => self.iface(),
            _ => {
                self.bad();
                return None;
            }
        })
    }

    fn struct_ty(&mut self) -> E<'s> {
        self.next();
        self.want(T::LBrace);
        let mut out = vec![];
        while !matches!(self.t(), T::RBrace | T::Eof) {
            let (at, start) = (self.i, self.pos());
            let embedded = match self.t() {
                T::Star | T::LParen => true,
                T::Name => match self.peek(1) {
                    T::Dot | T::Semi | T::RBrace | T::Str => true,
                    // `List[T]` alone, or a field `xs []T`.
                    T::LBrack => {
                        let errors = self.errors;
                        let _ = self.ty();
                        let alone = matches!(self.t(), T::Semi | T::RBrace | T::Str);
                        (self.i, self.errors) = (at, errors);
                        alone
                    }
                    _ => false,
                },
                _ => {
                    self.bad();
                    self.next();
                    continue;
                }
            };
            let mut names = vec![];
            if !embedded {
                names.extend(self.id());
                while self.eat(T::Comma) {
                    names.extend(self.id());
                }
            }
            let ty = self.ty().unwrap_or(E::Bad);
            self.eat(T::Str);
            out.push(Field { names, ty, start, end: self.end() });
            self.done();
        }
        self.want(T::RBrace);
        E::StructT(out)
    }

    fn iface(&mut self) -> E<'s> {
        self.next();
        self.want(T::LBrace);
        let mut out = vec![];
        while !matches!(self.t(), T::RBrace | T::Eof) {
            let at = self.i;
            if self.t() == T::Name && self.peek(1) == T::LParen {
                if let Some(n) = self.id() {
                    let s = self.sig();
                    out.push(Elem::Method(n, s, self.end()));
                }
            } else {
                match self.constraint() {
                    E::IfaceT(mut v) if v.len() == 1 && matches!(v[0], Elem::Union(_)) => out.push(v.remove(0)),
                    t => out.push(Elem::Embed(t)),
                }
            }
            self.done();
            if self.i == at {
                self.next();
            }
        }
        self.want(T::RBrace);
        E::IfaceT(out)
    }

    // ── Expressions ───────────────────────────────────────────────────────

    fn exprs(&mut self) -> Vec<E<'s>> {
        let mut out = vec![self.expr()];
        while self.eat(T::Comma) {
            out.push(self.expr());
        }
        out
    }

    fn expr(&mut self) -> E<'s> {
        if !self.deeper() {
            self.next();
            return E::Bad;
        }
        let first = self.unary();
        let mut all = vec![];
        let mut test = false;
        while matches!(self.t(), T::Plus | T::Minus | T::Star | T::And | T::Caret | T::Bin | T::Test) {
            test |= self.t() == T::Test;
            self.next();
            all.push(self.unary());
        }
        self.depth -= 1;
        if all.is_empty() {
            return first;
        }
        all.insert(0, first);
        E::Ops(all, test)
    }

    fn unary(&mut self) -> E<'s> {
        if !self.deeper() {
            self.next();
            return E::Bad;
        }
        let e = match self.t() {
            T::Plus | T::Minus | T::Caret | T::And | T::Tilde => {
                self.next();
                E::Same(Box::new(self.unary()))
            }
            T::Not => {
                self.next();
                E::Not(Box::new(self.unary()))
            }
            T::Star => {
                self.next();
                E::Star(Box::new(self.unary()))
            }
            T::Arrow if self.peek(1) != T::Chan => {
                self.next();
                E::Recv(Box::new(self.unary()))
            }
            _ => self.primary(),
        };
        self.depth -= 1;
        e
    }

    fn operand(&mut self) -> E<'s> {
        match self.t() {
            T::Name => self.id().map_or(E::Bad, E::Name),
            T::Num => {
                self.next();
                E::Num
            }
            T::Str => {
                self.next();
                E::Str
            }
            T::LParen => {
                self.next();
                let lev = std::mem::replace(&mut self.lev, 0);
                let e = self.expr();
                self.lev = lev;
                self.want(T::RParen);
                E::Paren(Box::new(e))
            }
            T::Func => {
                self.next();
                let s = self.sig();
                if self.t() == T::LBrace {
                    let lev = std::mem::replace(&mut self.lev, 0);
                    let b = self.body(&s);
                    self.lev = lev;
                    return E::Func(Box::new(s), b);
                }
                E::FuncT(Box::new(s))
            }
            T::LBrack | T::Map | T::Chan | T::Struct | T::Interface | T::Arrow => self.ty().unwrap_or(E::Bad),
            _ => {
                self.bad();
                E::Bad
            }
        }
    }

    fn primary(&mut self) -> E<'s> {
        let mut x = self.operand();
        loop {
            match self.t() {
                T::Dot => {
                    self.next();
                    if self.eat(T::LParen) {
                        let t = if self.eat(T::Type) { None } else { self.ty().map(Box::new) };
                        self.want(T::RParen);
                        x = E::Assert(Box::new(x), t);
                    } else {
                        // Half-typed `x.`: the rest of the line is still read.
                        let Some(n) = self.id() else { return x };
                        x = E::Sel(Box::new(x), n);
                    }
                }
                T::LBrack => {
                    self.next();
                    let lev = std::mem::replace(&mut self.lev, 0);
                    let mut a = vec![];
                    let mut slice = false;
                    while !matches!(self.t(), T::RBrack | T::Eof) {
                        if self.eat(T::Colon) {
                            slice = true;
                            continue;
                        }
                        let at = self.i;
                        a.push(self.expr());
                        self.eat(T::Comma);
                        if self.i == at {
                            break;
                        }
                    }
                    self.lev = lev;
                    self.want(T::RBrack);
                    x = if slice { E::Slice(Box::new(x), a) } else { E::Index(Box::new(x), a) };
                }
                T::LParen => {
                    self.next();
                    let lev = std::mem::replace(&mut self.lev, 0);
                    let mut args = vec![];
                    let mut spread = false;
                    while !matches!(self.t(), T::RParen | T::Eof) {
                        let at = self.i;
                        args.push(self.expr());
                        spread |= self.eat(T::Dots);
                        if !self.eat(T::Comma) || self.i == at {
                            break;
                        }
                    }
                    self.lev = lev;
                    if !self.want(T::RParen) {
                        // Up to the end of the line, so that the rest is still read.
                        while !matches!(self.t(), T::RParen | T::Semi | T::LBrace | T::RBrace | T::Eof) {
                            self.next();
                        }
                        self.eat(T::RParen);
                    }
                    x = E::Call(Box::new(Call { f: x, args, spread }));
                }
                T::LBrace => {
                    let named = matches!(x, E::Name(_))
                        || matches!(&x, E::Sel(l, _) if matches!(**l, E::Name(_)))
                        || matches!(&x, E::Index(l, _) if matches!(&**l, E::Name(_) | E::Sel(..)));
                    let is_type = matches!(x, E::ArrayT(..) | E::MapT(..) | E::StructT(_));
                    if !(is_type || named && self.lev >= 0) {
                        return x;
                    }
                    x = E::Lit(Some(Box::new(x)), self.elements());
                }
                _ => return x,
            }
        }
    }

    /// `{a, k: v, {..}}`
    fn elements(&mut self) -> Vec<(Option<E<'s>>, E<'s>)> {
        self.want(T::LBrace);
        let lev = std::mem::replace(&mut self.lev, 0);
        let mut out = vec![];
        while !matches!(self.t(), T::RBrace | T::Eof) {
            let at = self.i;
            let a = self.element();
            out.push(if self.eat(T::Colon) { (Some(a), self.element()) } else { (None, a) });
            if !self.eat(T::Comma) {
                if self.t() != T::RBrace {
                    // A missing comma at the end of a line.
                    self.bad();
                    if !self.eat(T::Semi) && self.i == at {
                        self.next();
                    }
                }
                continue;
            }
        }
        self.lev = lev;
        self.want(T::RBrace);
        out
    }

    fn element(&mut self) -> E<'s> {
        if self.t() == T::LBrace {
            if !self.deeper() {
                self.next();
                return E::Bad;
            }
            let e = E::Lit(None, self.elements());
            self.depth -= 1;
            return e;
        }
        self.expr()
    }

    // ── Statements ────────────────────────────────────────────────────────

    fn skip_block(&mut self) -> Vec<S<'s>> {
        let mut open = 0;
        loop {
            match self.t() {
                T::LBrace => open += 1,
                T::RBrace => open -= 1,
                T::Eof => break,
                _ => {}
            }
            self.next();
            if open == 0 {
                break;
            }
        }
        vec![]
    }

    /// The block of a function.
    fn body(&mut self, sig: &Sig<'s>) -> Vec<S<'s>> {
        let b = self.block();
        if !sig.results.is_empty() && !ends(&b) {
            self.open_ends.push(self.end().saturating_sub(1));
        }
        b
    }

    fn block(&mut self) -> Vec<S<'s>> {
        if !self.want(T::LBrace) {
            return vec![];
        }
        let out = self.stmts();
        self.want(T::RBrace);
        out
    }

    fn stmts(&mut self) -> Vec<S<'s>> {
        let mut out = vec![];
        while !matches!(self.t(), T::RBrace | T::Case | T::Default | T::Eof) {
            let at = self.i;
            if self.at_edge() && matches!(self.t(), T::Func | T::Type) && self.peek(1) == T::Name {
                // A declaration at the left edge: a brace is missing above.
                self.bad();
                break;
            }
            match self.stmt() {
                S::Empty => {}
                s => out.push(s),
            }
            self.done();
            if self.i == at {
                self.next();
            }
        }
        out
    }

    fn stmt(&mut self) -> S<'s> {
        if !self.deeper() {
            self.next();
            return S::Empty;
        }
        let s = self.stmt_in();
        self.depth -= 1;
        s
    }

    fn stmt_in(&mut self) -> S<'s> {
        match self.t() {
            T::Semi => S::Empty,
            T::Const | T::Var | T::Type => self.decl(false).map_or(S::Empty, S::Decl),
            T::LBrace => S::Block(self.block()),
            T::Return => {
                let at = self.pos();
                self.next();
                S::Return(if matches!(self.t(), T::Semi | T::RBrace) { vec![] } else { self.exprs() }, at)
            }
            T::Go | T::Defer => {
                self.next();
                S::Expr(self.expr())
            }
            t @ (T::Break | T::Continue | T::Goto | T::Fallthrough) => {
                self.next();
                let label = if self.t() == T::Name { self.id().map(|i| i.s) } else { None };
                let jump = match t {
                    T::Break => Jump::Break,
                    T::Continue => Jump::Continue,
                    T::Goto => Jump::Goto,
                    _ => Jump::Through,
                };
                S::Jump(jump, label)
            }
            T::If => self.if_stmt(),
            T::Switch => self.switch(),
            T::Select => {
                self.next();
                let mut out = vec![];
                self.want(T::LBrace);
                while matches!(self.t(), T::Case | T::Default) {
                    let on = if self.eat(T::Case) {
                        Some(self.simple())
                    } else {
                        self.next();
                        None
                    };
                    self.want(T::Colon);
                    out.push((on, self.stmts()));
                }
                self.want(T::RBrace);
                S::Select(out)
            }
            T::For => self.for_stmt(),
            T::Name if self.peek(1) == T::Colon => {
                let label = self.id().map_or("", |i| i.s);
                self.next();
                S::Label(label, Box::new(if self.t() == T::RBrace { S::Empty } else { self.stmt() }))
            }
            _ => self.simple(),
        }
    }

    fn simple(&mut self) -> S<'s> {
        let mut lhs = self.exprs();
        match self.t() {
            t @ (T::Define | T::Assign | T::OpAssign) => {
                self.next();
                let define = t == T::Define;
                if self.eat(T::Range) {
                    let over = self.expr();
                    return S::Range { lhs, define, over, body: vec![] };
                }
                S::Assign { lhs, rhs: self.exprs(), define, op: t == T::OpAssign }
            }
            T::Step => {
                self.next();
                S::Exprs(lhs)
            }
            T::Arrow => {
                self.next();
                lhs.push(self.expr());
                S::Exprs(lhs)
            }
            _ if lhs.len() == 1 => S::Expr(lhs.remove(0)),
            _ => S::Exprs(lhs),
        }
    }

    fn if_stmt(&mut self) -> S<'s> {
        self.next();
        let lev = std::mem::replace(&mut self.lev, -1);
        let mut init = None;
        let mut cond = None;
        if self.t() != T::LBrace {
            let first = if self.t() == T::Semi { S::Empty } else { self.simple() };
            if self.eat(T::Semi) {
                init = Some(Box::new(first));
                if self.t() != T::LBrace {
                    cond = Some(self.expr());
                }
            } else {
                match first {
                    S::Expr(e) => cond = Some(e),
                    s => init = Some(Box::new(s)),
                }
            }
        }
        self.lev = lev;
        let then = self.block();
        let other = if self.eat(T::Else) {
            match self.t() {
                T::If => Some(Box::new(self.stmt())),
                _ => Some(Box::new(S::Block(self.block()))),
            }
        } else {
            None
        };
        S::If(init, cond, then, other)
    }

    fn switch(&mut self) -> S<'s> {
        self.next();
        let lev = std::mem::replace(&mut self.lev, -1);
        let (mut init, mut tag) = (None, None);
        if self.t() != T::LBrace {
            let first = if self.t() == T::Semi { S::Empty } else { self.simple() };
            if self.eat(T::Semi) {
                init = Some(Box::new(first));
                if self.t() != T::LBrace {
                    tag = Some(self.simple());
                }
            } else {
                tag = Some(first);
            }
        }
        self.lev = lev;
        let mut clauses = vec![];
        self.want(T::LBrace);
        while matches!(self.t(), T::Case | T::Default) {
            let mut on = vec![];
            if self.eat(T::Case) {
                // Types and values are read alike.
                on = self.exprs();
            } else {
                self.next();
            }
            self.want(T::Colon);
            clauses.push((on, self.stmts()));
        }
        self.want(T::RBrace);
        match tag {
            Some(S::Expr(E::Assert(x, None))) => S::TypeSwitch(init, None, *x, clauses),
            Some(S::Assign { mut lhs, mut rhs, define: true, .. })
                if lhs.len() == 1 && rhs.len() == 1 && matches!(rhs[0], E::Assert(_, None)) =>
            {
                let name = if let E::Name(n) = lhs.remove(0) { Some(n) } else { None };
                let E::Assert(x, None) = rhs.remove(0) else { return S::Empty };
                S::TypeSwitch(init, name, *x, clauses)
            }
            tag => S::Switch(init, tag.map(Box::new), clauses),
        }
    }

    fn for_stmt(&mut self) -> S<'s> {
        self.next();
        let lev = std::mem::replace(&mut self.lev, -1);
        let (mut init, mut cond, mut post) = (None, None, None);
        if self.eat(T::Range) {
            let over = self.expr();
            self.lev = lev;
            return S::Range { lhs: vec![], define: false, over, body: self.block() };
        }
        if self.t() != T::LBrace {
            let first = if self.t() == T::Semi { S::Empty } else { self.simple() };
            if let S::Range { lhs, define, over, .. } = first {
                self.lev = lev;
                return S::Range { lhs, define, over, body: self.block() };
            }
            if self.eat(T::Semi) {
                init = Some(Box::new(first));
                if self.t() != T::Semi && self.t() != T::LBrace {
                    cond = Some(Box::new(self.simple()));
                }
                self.eat(T::Semi);
                if self.t() != T::LBrace {
                    post = Some(Box::new(self.simple()));
                }
            } else {
                cond = Some(Box::new(first));
            }
        }
        self.lev = lev;
        S::For(init, cond, post, self.block())
    }
}

/// Does this list end in what Go's specification calls a terminating statement?
fn ends(b: &[S]) -> bool {
    b.last().is_some_and(|s| stops(s, None))
}

fn stops(s: &S, label: Option<&str>) -> bool {
    match s {
        S::Return(..) | S::Jump(Jump::Goto, _) => true,
        S::Expr(E::Call(c)) => matches!(&c.f, E::Name(n) if n.s == "panic"),
        S::Block(b) => ends(b),
        S::If(_, _, then, Some(other)) => ends(then) && stops(other, None),
        S::For(_, None, _, b) => !leaves(b, label, false),
        S::Switch(_, _, c) | S::TypeSwitch(_, _, _, c) => {
            c.iter().any(|(on, _)| on.is_empty())
                && c.iter().all(|(_, b)| (ends(b) || matches!(b.last(), Some(S::Jump(Jump::Through, _)))) && !leaves(b, label, false))
        }
        S::Select(c) => c.iter().all(|(_, b)| ends(b) && !leaves(b, label, false)),
        S::Label(l, s) => stops(s, Some(l)),
        _ => false,
    }
}

/// Does a `break` in here end the statement around it, which has this label?
/// Within another loop or switch only one that names it does.
fn leaves(b: &[S], label: Option<&str>, inner: bool) -> bool {
    b.iter().any(|s| match s {
        S::Jump(Jump::Break, None) => !inner,
        S::Jump(Jump::Break, l) => *l == label,
        S::Block(b) => leaves(b, label, inner),
        S::If(_, _, then, other) => {
            leaves(then, label, inner) || other.as_deref().is_some_and(|s| leaves(std::slice::from_ref(s), label, inner))
        }
        S::Label(_, s) => leaves(std::slice::from_ref(&**s), label, inner),
        S::For(_, _, _, b) | S::Range { body: b, .. } => leaves(b, label, true),
        S::Switch(_, _, c) | S::TypeSwitch(_, _, _, c) => c.iter().any(|(_, b)| leaves(b, label, true)),
        S::Select(c) => c.iter().any(|(_, b)| leaves(b, label, true)),
        _ => false,
    })
}

/// Every identifier in the tree, in order of position: for checking the parser.
pub fn names(f: &File) -> Vec<u32> {
    let mut out = Names(vec![]);
    out.0.extend(f.package.map(|p| p.pos));
    f.decls.iter().for_each(|d| out.decl(d));
    out.0.sort_unstable();
    out.0
}

struct Names(Vec<u32>);

impl Names {
    fn id(&mut self, i: &Id) {
        self.0.push(i.pos);
    }

    fn all(&mut self, es: &[E]) {
        es.iter().for_each(|e| self.e(e));
    }

    fn params(&mut self, ps: &[Param]) {
        for p in ps {
            p.names.iter().for_each(|n| self.id(n));
            self.e(&p.ty);
        }
    }

    fn sig(&mut self, s: &Sig) {
        self.params(&s.params);
        self.params(&s.results);
    }

    fn decl(&mut self, d: &Decl) {
        match d {
            Decl::Import(v) => v.iter().filter_map(|i| i.0.as_ref()).for_each(|n| self.id(n)),
            Decl::Const(v) | Decl::Var(v) => {
                for s in v {
                    s.names.iter().for_each(|n| self.id(n));
                    s.ty.iter().for_each(|t| self.e(t));
                    self.all(&s.values);
                }
            }
            Decl::Type(v) => {
                for t in v {
                    self.id(&t.name);
                    self.params(&t.tparams);
                    self.e(&t.ty);
                }
            }
            Decl::Func(f) => {
                f.recv.iter().for_each(|r| self.params(std::slice::from_ref(r)));
                self.id(&f.name);
                self.params(&f.tparams);
                self.sig(&f.sig);
                f.body.iter().for_each(|b| self.body(b));
            }
        }
    }

    fn e(&mut self, e: &E) {
        match e {
            E::Bad | E::Num | E::Str => {}
            E::Name(n) => self.id(n),
            E::Func(s, b) => {
                self.sig(s);
                self.body(b);
            }
            E::Lit(t, v) => {
                t.iter().for_each(|t| self.e(t));
                for (k, v) in v {
                    k.iter().for_each(|k| self.e(k));
                    self.e(v);
                }
            }
            E::Paren(x) | E::Star(x) | E::Same(x) | E::Not(x) | E::Recv(x) | E::ChanT(x) | E::Assert(x, None) => self.e(x),
            E::Sel(x, n) => {
                self.e(x);
                self.id(n);
            }
            E::Index(x, v) | E::Slice(x, v) => {
                self.e(x);
                self.all(v);
            }
            E::Assert(x, Some(y)) | E::MapT(x, y) => {
                self.e(x);
                self.e(y);
            }
            E::Call(c) => {
                self.e(&c.f);
                self.all(&c.args);
            }
            E::Ops(v, _) => self.all(v),
            E::ArrayT(n, t) => {
                n.iter().for_each(|n| self.e(n));
                self.e(t);
            }
            E::FuncT(s) => self.sig(s),
            E::StructT(v) => {
                for f in v {
                    f.names.iter().for_each(|n| self.id(n));
                    self.e(&f.ty);
                }
            }
            E::IfaceT(v) => {
                for x in v {
                    match x {
                        Elem::Method(n, s, _) => {
                            self.id(n);
                            self.sig(s);
                        }
                        Elem::Embed(t) => self.e(t),
                        Elem::Union(v) => self.all(v),
                    }
                }
            }
        }
    }

    fn body(&mut self, b: &[S]) {
        b.iter().for_each(|s| self.s(s));
    }

    fn s(&mut self, s: &S) {
        match s {
            S::Empty | S::Jump(..) => {}
            S::Label(_, s) => self.s(s),
            S::Expr(e) => self.e(e),
            S::Exprs(v) | S::Return(v, _) => self.all(v),
            S::Assign { lhs, rhs, .. } => {
                self.all(lhs);
                self.all(rhs);
            }
            S::Block(b) => self.body(b),
            S::If(i, c, t, o) => {
                i.iter().for_each(|s| self.s(s));
                c.iter().for_each(|e| self.e(e));
                self.body(t);
                o.iter().for_each(|s| self.s(s));
            }
            S::Switch(i, t, c) => {
                i.iter().chain(t).for_each(|s| self.s(s));
                for (on, b) in c {
                    self.all(on);
                    self.body(b);
                }
            }
            S::TypeSwitch(i, n, x, c) => {
                i.iter().for_each(|s| self.s(s));
                n.iter().for_each(|n| self.id(n));
                self.e(x);
                for (on, b) in c {
                    self.all(on);
                    self.body(b);
                }
            }
            S::Select(c) => {
                for (on, b) in c {
                    on.iter().for_each(|s| self.s(s));
                    self.body(b);
                }
            }
            S::For(a, b, c, body) => {
                a.iter().chain(b).chain(c).for_each(|s| self.s(s));
                self.body(body);
            }
            S::Range { lhs, over, body, .. } => {
                self.all(lhs);
                self.e(over);
                self.body(body);
            }
            S::Decl(d) => self.decl(d),
        }
    }
}
