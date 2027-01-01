//! Facts of a Python file, in the terms the linker already understands.
//!
//! Names follow Python's scoping. A local variable gets a new version at every
//! assignment, versions meet again after a branch, and `isinstance` makes a
//! narrower one, so `x.save()` is looked up on what `x` holds at that point.

use crate::facts::{name as nm, *};
use ruff_python_ast::token::TokenKind;
use ruff_python_ast::visitor::{self, Visitor};
use ruff_python_ast::{self as ast, Expr, ExprContext, Pattern, PySourceType, Stmt, TypeParam};
use ruff_text_size::{Ranged, TextRange};
use rustc_hash::{FxHashMap, FxHashSet};

pub fn extract(path: &str, text: &str) -> FileFacts {
    read(path, text, false, false)
}

/// An installed module: only what others see of it matters.
pub fn declarations(path: &str, text: &str) -> FileFacts {
    let mut f = read(path, text, true, path.ends_with(".pyi"));
    f.refs = vec![];
    f.quiet = vec![];
    f
}

/// The line of a position in the text, from 1.
/// Two plain functions or classes of one name in one body: the first can never be used.
fn redefined(body: &[Stmt], text: &str) -> Vec<(u32, String)> {
    let mut out = vec![];
    let mut last: FxHashMap<&str, usize> = FxHashMap::default();
    for s in body {
        let (name, plain, inner, at) = match s {
            Stmt::FunctionDef(f) => (&f.name, f.decorator_list.is_empty(), &f.body, f.range),
            Stmt::ClassDef(c) => (&c.name, c.decorator_list.is_empty(), &c.body, c.range),
            _ => continue,
        };
        out.extend(redefined(inner, text));
        if let Some(end) = last.remove(name.as_str())
            && plain
            // Something may have kept the first one: `x = wrap(x)`.
            && !text[end..at.start().to_usize()].split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == name.as_str())
        {
            out.push((
                line_at(text, name.start().to_u32()),
                format!("`{name}` is defined twice in one place, and this one replaces the first"),
            ));
        }
        if plain {
            last.insert(name.as_str(), at.end().to_usize());
        }
    }
    out
}

/// A value written out: `True`, `2`, `"rb"`.
fn written(e: &Expr) -> Option<Name> {
    Some(match e {
        Expr::BooleanLiteral(b) => nm(if b.value { "True" } else { "False" }),
        Expr::NoneLiteral(_) => nm("None"),
        Expr::NumberLiteral(n) => nm(&n.value.as_int()?.to_string()),
        Expr::StringLiteral(s) => nm(&format!("'{}'", s.value.to_str())),
        _ => return None,
    })
}

pub fn line_at(text: &str, pos: u32) -> u32 {
    1 + text.bytes().take(pos as usize).filter(|b| *b == b'\n').count() as u32
}

fn read(path: &str, text: &str, outside: bool, stub: bool) -> FileFacts {
    let parsed = ruff_python_parser::parse_unchecked_source(text, if stub { PySourceType::Stub } else { PySourceType::Python });
    let mut p = P {
        text,
        outside,
        stub,
        lines: std::iter::once(0).chain(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i as u32 + 1)).collect(),
        f: FileFacts {
            py: true,
            exs: vec![Ex::Unknown, Ex::Prim, Ex::Str],
            tys: vec![Ty::Unknown, Ty::Prim, Ty::Str],
            twice: if parsed.errors().is_empty() { redefined(&parsed.syntax().body, text) } else { vec![] },
            parse_errors: parsed.errors().len() as u32,
            first_error: parsed.errors().first().map(|e| (line_at(text, e.location.start().to_u32()), e.error.to_string().as_str().into())),
            ..FileFacts::default()
        },
        is_test: crate::extract::is_test_path(path),
        ..P::default()
    };
    let body = &parsed.syntax().body;
    for t in parsed.tokens().iter().filter(|t| t.kind() == TokenKind::Comment) {
        let (a, b) = (t.start().to_u32(), t.end().to_u32());
        let said = &text[a as usize..b as usize];
        if said.contains("type: ignore") || said.contains("pyright: ignore") || said.contains("ty: ignore") || said.contains("noqa: F821") {
            let l = p.line(a);
            p.f.excused.push(l);
            // `call-arg`, `reportCallIssue`, `missing-argument`; `misc` may be anything.
            let codes = said.split_once("ignore[").and_then(|x| x.1.split_once(']')).map(|x| x.0.to_ascii_lowercase());
            if codes.is_some_and(|c| !["call", "arg", "misc", "general"].iter().any(|w| c.contains(w))) {
                p.f.beside.push(l);
            }
        }
        p.f.quiet.push((a, b));
    }
    p.doc_string(body);
    p.enter(ScopeKind::Module);
    p.declare(body);
    p.block(body);
    for (class, name, pos, range) in std::mem::take(&mut p.slots) {
        let shape = p.shape_of(class);
        if !p.f.shapes[shape as usize].members.iter().any(|m| m.name == nm(&name)) {
            p.member(class, &name, Kind::Property, pos, range);
        }
    }
    if p.makes_classes {
        let keys = std::mem::take(&mut p.keys);
        p.f.stored.extend(keys);
    }
    p.finish()
}

const UNKNOWN: u32 = 0;
const PRIM: u32 = 1;
const STR: u32 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ScopeKind {
    Module,
    Class(DefIx),
    Func,
    Comp,
    /// Type parameters of a class or function.
    Params,
}

#[derive(Clone, Debug)]
struct Scope {
    kind: ScopeKind,
    names: FxHashMap<Name, SymIx>,
}

/// Which version of a local variable is current.
type Versions = FxHashMap<SymIx, SymIx>;

#[derive(Default)]
struct P<'t> {
    text: &'t str,
    shared: Shared,
    /// Installed, not the project's own.
    outside: bool,
    /// Only signatures: what is not said is not known.
    stub: bool,
    /// `__slots__ = ("a", "b")`: attributes, whoever sets them.
    slots: Vec<(DefIx, String, u32, TextRange)>,
    lines: Vec<u32>,
    f: FileFacts,
    is_test: bool,
    scopes: Vec<Scope>,
    /// Scopes of comprehensions and lambdas, which are read twice.
    kept: FxHashMap<TextRange, Scope>,
    memo: FxHashMap<(u32, u32), ExId>,
    lambdas: FxHashMap<u32, FnIx>,
    roles: FxHashMap<(u32, u32), RefKind>,
    cur: Option<DefIx>,
    class: Option<DefIx>,
    funcs: Vec<FnIx>,
    /// `self` and `cls`.
    selfs: FxHashMap<SymIx, ThisCtx>,
    ver: Versions,
    /// Every value a name or member is given.
    vals: FxHashMap<SymIx, Vec<ExId>>,
    given: FxHashMap<(ShapeIx, usize), Vec<ExId>>,
    declared: FxHashMap<SymIx, TyId>,
    /// Bound by `def`, `class` or `import`: one meaning, no versions.
    fixed: FxHashSet<SymIx>,
    /// Where an imported name comes from: module, and name in it.
    origin: FxHashMap<SymIx, (String, Option<String>)>,
    /// `import a.b.c` makes `a.b` and `a.b.c` modules.
    dotted: FxHashMap<SymIx, Vec<String>>,
    /// The names in `__all__`, and whether some of it is computed.
    listed: Option<Vec<Name>>,
    unlisted: bool,
    typevars: Vec<SymIx>,
    /// The type variable that stands for `self` in this method.
    self_var: Option<SymIx>,
    enums: FxHashSet<DefIx>,
    /// Annotations of the function being read.
    outer: FxHashMap<TextRange, TyId>,
    /// What `yield` gives back in each enclosing function.
    sent: Vec<TyId>,
    in_type: bool,
    dead: bool,
    /// `x.a.b` that a check or an assignment said something about, by its text.
    paths: FxHashMap<String, SymIx>,
    path_syms: FxHashMap<SymIx, String>,
    /// Inside `except`, where a failed import gets its replacement.
    handler: bool,
    /// Fields of the data class being read are given by name from here on.
    by_name_only: bool,
    /// Text keys of the dictionaries written here, and whether a class is made from one:
    /// `type("Name", (Base,), {"key": 1})`.
    keys: FxHashSet<Name>,
    makes_classes: bool,
    /// Where an `x.__dict__` starts that is only looked at.
    only_read: Option<u32>,
}

/// Every name in an expression.
#[derive(Default)]
struct Names<'a>(Vec<&'a str>);

impl<'a> Visitor<'a> for Names<'a> {
    fn visit_expr(&mut self, e: &'a Expr) {
        if let Expr::Name(n) = e {
            self.0.push(n.id.as_str());
        }
        ast::visitor::walk_expr(self, e);
    }
}

/// Names a block binds, without going into nested functions and classes.
#[derive(Default)]
struct Binder<'a> {
    names: Vec<&'a str>,
    fixed: Vec<&'a str>,
    outer: Vec<(&'a str, bool)>,
    /// Attributes assigned to: `a` of `x.a = 1`.
    attrs: Vec<&'a str>,
    yields: bool,
}

impl<'a> Visitor<'a> for Binder<'a> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::FunctionDef(f) => {
                self.names.push(f.name.as_str());
                self.fixed.push(f.name.as_str());
            }
            Stmt::ClassDef(c) => {
                self.names.push(c.name.as_str());
                self.fixed.push(c.name.as_str());
            }
            Stmt::Import(i) => {
                for a in &i.names {
                    let n = a.asname.as_ref().map_or_else(|| a.name.as_str().split('.').next().unwrap_or(""), |n| n.as_str());
                    self.names.push(n);
                    self.fixed.push(n);
                }
            }
            Stmt::ImportFrom(i) => {
                for a in i.names.iter().filter(|a| a.name.as_str() != "*") {
                    let n = a.asname.as_ref().unwrap_or(&a.name).as_str();
                    self.names.push(n);
                    self.fixed.push(n);
                }
            }
            Stmt::Global(g) => self.outer.extend(g.names.iter().map(|n| (n.as_str(), true))),
            Stmt::Nonlocal(g) => self.outer.extend(g.names.iter().map(|n| (n.as_str(), false))),
            _ => visitor::walk_stmt(self, s),
        }
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        match e {
            Expr::Name(n) if n.ctx != ExprContext::Load => self.names.push(n.id.as_str()),
            Expr::Lambda(_) => {}
            Expr::Attribute(a) if a.ctx != ExprContext::Load => {
                self.attrs.push(a.attr.as_str());
                self.visit_expr(&a.value);
            }
            Expr::Subscript(s) if s.ctx != ExprContext::Load => {
                self.attrs.push("[");
                self.visit_expr(&s.value);
                self.visit_expr(&s.slice);
            }
            Expr::Yield(_) | Expr::YieldFrom(_) => {
                self.yields = true;
                visitor::walk_expr(self, e);
            }
            _ => visitor::walk_expr(self, e),
        }
    }

    fn visit_comprehension(&mut self, c: &'a ast::Comprehension) {
        // The target lives in the comprehension.
        self.visit_expr(&c.iter);
        c.ifs.iter().for_each(|e| self.visit_expr(e));
    }

    fn visit_except_handler(&mut self, h: &'a ast::ExceptHandler) {
        let ast::ExceptHandler::ExceptHandler(e) = h;
        self.names.extend(e.name.as_ref().map(|n| n.as_str()));
        visitor::walk_except_handler(self, h);
    }

    fn visit_pattern(&mut self, p: &'a Pattern) {
        self.names.extend(p.capture_name().map(|n| n.as_str()));
        visitor::walk_pattern(self, p);
    }
}

/// What a decorator makes of a function.
#[derive(Default)]
struct Marks {
    property: bool,
    is_static: bool,
    is_class: bool,
    overload: bool,
    setter: bool,
    /// `@abstractmethod`
    asked: bool,
    fixture: Option<String>,
    autouse: bool,
    /// Something here may change what the function takes.
    loose: bool,
}

fn is_typing(module: &str) -> bool {
    matches!(
        module,
        "builtins" | "typing" | "typing_extensions" | "collections" | "collections.abc" | "abc" | "contextlib" | "contextvars" | "queue"
    )
}

fn ends(body: &[Stmt]) -> bool {
    match body.last() {
        Some(Stmt::Return(_) | Stmt::Raise(_) | Stmt::Continue(_) | Stmt::Break(_)) => true,
        Some(Stmt::If(i)) => {
            ends(&i.body)
                && i.elif_else_clauses.iter().all(|c| ends(&c.body))
                && i.elif_else_clauses.last().is_some_and(|c| c.test.is_none())
        }
        Some(Stmt::With(w)) => ends(&w.body),
        _ => false,
    }
}

impl<'t> P<'t> {
    fn line(&self, pos: u32) -> u32 {
        self.lines.partition_point(|&s| s <= pos) as u32
    }

    fn ex(&mut self, e: Ex) -> ExId {
        self.shared.add(&mut self.f.exs, e)
    }

    fn ty(&mut self, t: Ty) -> TyId {
        self.f.tys.push(t);
        self.f.tys.len() as u32 - 1
    }

    fn one_of(&mut self, mut es: Vec<ExId>) -> ExId {
        es.dedup();
        if es.len() == 1 { es[0] } else { self.ex(Ex::OneOf(es.into())) }
    }

    fn push_ref(&mut self, target: Target, kind: RefKind, pos: u32) {
        let line = self.line(pos);
        self.f.refs.push(Ref { target, kind, pos, line, argc: None, from: self.cur });
    }

    // ── Scopes ────────────────────────────────────────────────────────────

    fn enter(&mut self, kind: ScopeKind) {
        self.scopes.push(Scope { kind, names: FxHashMap::default() });
    }

    fn new_sym(&mut self, name: &str, src: SymSrc) -> SymIx {
        self.f.syms.push(Sym { name: name.into(), src, defs: vec![], sorted: false });
        self.f.syms.len() as u32 - 1
    }

    fn bind(&mut self, n: &str) -> SymIx {
        let key = nm(n);
        if let Some(s) = self.scopes.last().and_then(|s| s.names.get(&key)) {
            return *s;
        }
        let s = self.new_sym(n, SymSrc::None);
        self.scopes.last_mut().expect("a scope").names.insert(key, s);
        s
    }

    /// Makes every name a block binds known before anything in it is read.
    fn declare(&mut self, body: &[Stmt]) -> bool {
        let mut b = Binder::default();
        body.iter().for_each(|s| b.visit_stmt(s));
        for (n, global) in &b.outer {
            let key = nm(n);
            let depth = self.scopes.len() - 1;
            let at = if *global {
                0
            } else {
                (0..depth).rev().find(|i| self.scopes[*i].kind == ScopeKind::Func && self.scopes[*i].names.contains_key(&key)).unwrap_or(0)
            };
            let s = match self.scopes[at].names.get(&key) {
                Some(s) => *s,
                None => {
                    let s = self.new_sym(n, SymSrc::None);
                    self.scopes[at].names.insert(key, s);
                    s
                }
            };
            // Written from here, read from there: no order to follow.
            self.fixed.insert(s);
            self.scopes[depth].names.insert(key, s);
        }
        for n in &b.names {
            self.bind(n);
        }
        for n in &b.fixed {
            let s = self.bind(n);
            self.fixed.insert(s);
        }
        b.yields
    }

    /// The variable `n` means here, before versions.
    fn find(&self, n: &str) -> Option<(SymIx, bool)> {
        let key = nm(n);
        let mut same = true;
        for (i, s) in self.scopes.iter().enumerate().rev() {
            // A class body is seen from right inside it only, or from where its
            // methods and inner classes have their type parameters.
            if matches!(s.kind, ScopeKind::Class(_)) && self.scopes[i + 1..].iter().any(|s| s.kind != ScopeKind::Params) {
                continue;
            }
            if let Some(&ix) = s.names.get(&key) {
                // `Conn = Conn` in a class: until it is assigned there, the outer one.
                let sym = &self.f.syms[ix as usize];
                let waits = matches!(s.kind, ScopeKind::Class(_)) && sym.defs.is_empty() && matches!(sym.src, SymSrc::None);
                if !waits {
                    return Some((ix, same));
                }
            }
            same &= matches!(s.kind, ScopeKind::Comp | ScopeKind::Params);
        }
        None
    }

    fn lookup(&self, n: &str) -> Option<SymIx> {
        let (s, same) = self.find(n)?;
        Some(if same { self.ver.get(&s).copied().unwrap_or(s) } else { s })
    }

    /// Is this a plain local, whose value is followed through the code?
    fn is_local(&self, s: SymIx) -> bool {
        !self.fixed.contains(&s) && self.scopes.last().is_some_and(|x| x.kind == ScopeKind::Func && x.names.values().any(|v| *v == s))
    }

    /// A variable of this function, or of the comprehension in it we are in.
    fn can_narrow(&self, s: SymIx) -> bool {
        for x in self.scopes.iter().rev() {
            let here = x.names.values().any(|v| *v == s);
            match x.kind {
                ScopeKind::Comp | ScopeKind::Params if here => return true,
                ScopeKind::Comp | ScopeKind::Params => {}
                ScopeKind::Func => return here && !self.fixed.contains(&s),
                _ => return false,
            }
        }
        false
    }

    /// `x.a.b`, when `x` is a name of this function: a text that says which.
    fn path_of(&self, e: &Expr) -> Option<String> {
        match e {
            Expr::Name(n) => self.find(n.id.as_str()).filter(|(_, same)| *same).map(|(s, _)| s.to_string()),
            Expr::Attribute(a) => Some(format!("{}.{}", self.path_of(&a.value)?, a.attr)),
            // `x["key"]`, `x[0]`
            Expr::Subscript(s) => {
                let key = match &*s.slice {
                    Expr::StringLiteral(k) => format!("{:?}", k.value.to_str()),
                    Expr::NumberLiteral(n) => n.value.as_int()?.to_string(),
                    _ => return None,
                };
                Some(format!("{}.[{key}]", self.path_of(&s.value)?))
            }
            _ => None,
        }
    }

    /// The variable or attribute path `e`, as something with versions.
    fn place(&mut self, e: &Expr) -> Option<SymIx> {
        if let Expr::Name(n) = e {
            return self.find(n.id.as_str()).and_then(|(s, same)| (same && self.is_local(s) && !self.selfs.contains_key(&s)).then_some(s));
        }
        let p = self.path_of(e)?;
        if let Some(s) = self.paths.get(&p) {
            return Some(*s);
        }
        let s = self.new_sym(&p, SymSrc::None);
        self.paths.insert(p.clone(), s);
        self.path_syms.insert(s, p);
        Some(s)
    }

    /// Something below `prefix` may have changed.
    fn forget(&mut self, prefix: &str) {
        if !self.paths.is_empty() {
            let syms = &self.path_syms;
            self.ver.retain(|s, _| !syms.get(s).is_some_and(|p| p.starts_with(prefix)));
        }
    }

    fn new_version(&mut self, s: SymIx, src: SymSrc) {
        let name = self.f.syms[s as usize].name.clone();
        let v = self.new_sym(&name, src);
        self.ver.insert(s, v);
    }

    fn assign(&mut self, s: SymIx, e: ExId) {
        self.vals.entry(s).or_default().push(e);
        if self.is_local(s) {
            let e = match self.declared.get(&s) {
                Some(&t) => {
                    let t = self.ex(Ex::As(t));
                    self.ex(Ex::Assigned(e, t))
                }
                None => e,
            };
            self.new_version(s, SymSrc::Init(e));
        }
    }

    /// Versions that reach the point after several branches.
    fn merge(&mut self, before: &Versions, ways: Vec<Versions>) {
        let Some(first) = ways.first() else {
            self.ver = before.clone();
            return;
        };
        let mut out = first.clone();
        let mut keys: Vec<SymIx> = ways.iter().flat_map(|w| w.keys().copied()).collect();
        keys.sort_unstable();
        keys.dedup();
        for k in keys {
            if self.path_syms.contains_key(&k) && ways.iter().any(|w| !w.contains_key(&k)) {
                out.remove(&k);
                continue;
            }
            let mut vs: Vec<SymIx> = ways.iter().filter_map(|w| w.get(&k).copied()).collect();
            vs.sort_unstable();
            vs.dedup();
            if vs.len() == 1 {
                out.insert(k, vs[0]);
                continue;
            }
            let es = vs.into_iter().map(|v| self.ex(Ex::Sym(v))).collect();
            let e = self.one_of(es);
            let name = self.f.syms[k as usize].name.clone();
            let v = self.new_sym(&name, SymSrc::Init(e));
            out.insert(k, v);
        }
        self.ver = out;
    }

    // ── Definitions ───────────────────────────────────────────────────────

    fn new_def(&mut self, name: &str, kind: Kind, name_pos: u32, span: TextRange, sym: Option<SymIx>) -> DefIx {
        let (start, end) = (span.start().to_u32(), span.end().to_u32());
        let (line, end_line) = (self.line(name_pos), self.line(end.saturating_sub(1)));
        if let Some(s) = sym
            && let Some(&d) = self.f.syms[s as usize].defs.iter().find(|&&d| self.f.defs[d as usize].kind == kind)
        {
            self.more(d, line, end, end_line);
            return d;
        }
        let ix = self.f.defs.len() as u32;
        self.f.defs.push(Def {
            name: name.into(),
            kind,
            line,
            end_line,
            name_pos,
            start,
            end,
            body: None,
            owner: None,
            parent: self.cur,
            sym,
            exported: self.scopes.len() == 1,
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
        if let Some(s) = sym {
            self.f.syms[s as usize].defs.push(ix);
        }
        ix
    }

    /// A definition given again further down.
    fn more(&mut self, d: DefIx, line: u32, end: u32, end_line: u32) {
        let def = &mut self.f.defs[d as usize];
        if def.line != line && !def.more_lines.contains(&line) {
            def.more_lines.push(line);
        }
        // Functions and classes given twice span both; a variable stays where it began.
        if !matches!(def.kind, Kind::Variable | Kind::Property) && end > def.end {
            def.end = end;
            def.end_line = end_line;
        }
    }

    fn shape_of(&self, class: DefIx) -> ShapeIx {
        self.f.defs[class as usize].shape.expect("classes have a shape")
    }

    fn member(&mut self, class: DefIx, name: &str, kind: Kind, name_pos: u32, span: TextRange) -> (DefIx, usize) {
        let shape = self.shape_of(class);
        let at = self.f.shapes[shape as usize].members.iter().position(|m| m.name == nm(name));
        if let Some(i) = at {
            let d = self.f.shapes[shape as usize].members[i].def.expect("members have definitions");
            let end = span.end().to_u32();
            self.more(d, self.line(name_pos), end, self.line(end.saturating_sub(1)));
            return (d, i);
        }
        let d = self.new_def(name, kind, name_pos, span, None);
        let def = &mut self.f.defs[d as usize];
        def.owner = Some(class);
        def.parent = Some(class);
        def.exported = false;
        self.f.shapes[shape as usize].members.push(Member {
            name: nm(name),
            is_static: false,
            accessor: false,
            optional: false,
            def: Some(d),
            ty: None,
            ex: None,
        });
        (d, self.f.shapes[shape as usize].members.len() - 1)
    }

    fn give_member(&mut self, class: DefIx, i: usize, ty: Option<TyId>, ex: Option<ExId>) {
        let shape = self.shape_of(class);
        let m = &mut self.f.shapes[shape as usize].members[i];
        if ty.is_some() {
            m.ty = m.ty.or(ty);
        }
        if let Some(e) = ex {
            self.given.entry((shape, i)).or_default().push(e);
        }
    }

    /// `import x`, `from m import x`, and builtins: `(module, name)` of what `e` names.
    fn origin_of(&self, e: &Expr) -> Option<(String, String)> {
        match e {
            Expr::Name(n) => match self.find(n.id.as_str()) {
                None => Some(("builtins".into(), n.id.to_string())),
                Some((s, _)) => match self.origin.get(&s) {
                    Some((m, Some(n))) => Some((m.clone(), n.clone())),
                    _ => None,
                },
            },
            Expr::Attribute(a) => {
                let Expr::Name(n) = &*a.value else {
                    return None;
                };
                let (s, _) = self.find(n.id.as_str())?;
                match self.origin.get(&s) {
                    Some((m, None)) => Some((m.clone(), a.attr.to_string())),
                    _ => None,
                }
            }
            Expr::Call(c) => self.origin_of(&c.func),
            _ => None,
        }
    }

    /// The name of a builtin or something from `typing` and its friends.
    fn known(&self, e: &Expr) -> Option<String> {
        self.origin_of(e).filter(|(m, _)| is_typing(m)).map(|(_, n)| n)
    }

    // ── Values ────────────────────────────────────────────────────────────

    /// `a.b` when `a.b` or something below it was imported by that path.
    fn module_path(&self, e: &Expr) -> Option<(SymIx, String)> {
        match e {
            Expr::Name(n) => {
                let (s, _) = self.find(n.id.as_str())?;
                self.dotted.contains_key(&s).then(|| (s, n.id.to_string()))
            }
            Expr::Attribute(a) => {
                let (s, p) = self.module_path(&a.value)?;
                let p = format!("{p}.{}", a.attr);
                let below = |d: &String| d.strip_prefix(p.as_str()).is_some_and(|r| r.is_empty() || r.starts_with('.'));
                self.dotted[&s].iter().any(below).then_some((s, p))
            }
            _ => None,
        }
    }

    fn spec(&mut self, s: &str) -> Str {
        if !self.f.specs.iter().any(|x| **x == *s) {
            self.f.specs.push(s.into());
        }
        s.into()
    }

    fn lower(&mut self, e: &Expr) -> ExId {
        match e {
            Expr::NumberLiteral(_) | Expr::BooleanLiteral(_) | Expr::NoneLiteral(_) | Expr::EllipsisLiteral(_) | Expr::Compare(_) => {
                return PRIM;
            }
            Expr::StringLiteral(_) | Expr::FString(_) | Expr::BytesLiteral(_) => return STR,
            Expr::Starred(s) => return self.lower(&s.value),
            _ => {}
        }
        let r = e.range();
        let key = (r.start().to_u32(), r.end().to_u32());
        if let Some(id) = self.memo.get(&key) {
            return *id;
        }
        let id = self.lower_new(e);
        self.memo.insert(key, id);
        id
    }

    fn lower_new(&mut self, e: &Expr) -> ExId {
        match e {
            Expr::Name(n) => match self.lookup(n.id.as_str()) {
                Some(s) => match self.selfs.get(&s) {
                    Some(c) => {
                        let c = *c;
                        self.ex(Ex::This(c))
                    }
                    None => self.ex(Ex::Sym(s)),
                },
                None => self.ex(Ex::Global(nm(n.id.as_str()))),
            },
            Expr::Attribute(a) => {
                if let Some((_, path)) = self.module_path(e) {
                    let s = self.spec(&path);
                    return self.ex(Ex::Module(s));
                }
                match self.path_version(e) {
                    Some(v) => v,
                    None => self.attribute(a),
                }
            }
            Expr::Call(c) => self.lower_call(c),
            Expr::Subscript(s) => {
                if let Some(v) = self.path_version(e) {
                    return v;
                }
                let o = self.lower(&s.value);
                let whole = |e: &Expr| -> Option<i32> {
                    match e {
                        Expr::NumberLiteral(n) => n.value.as_int().and_then(|i| i.as_i32()),
                        Expr::UnaryOp(u) if u.op == ast::UnaryOp::USub => match &*u.operand {
                            Expr::NumberLiteral(n) => n.value.as_int().and_then(|i| i.as_i32()).map(|i| -i),
                            _ => None,
                        },
                        _ => None,
                    }
                };
                match &*s.slice {
                    Expr::Slice(_) => self.ex(Ex::Part(o)),
                    k => match whole(k) {
                        Some(i) => self.ex(Ex::Item(o, i)),
                        None => {
                            let k = self.lower(k);
                            self.ex(Ex::Of(o, [k].into()))
                        }
                    },
                }
            }
            Expr::BoolOp(b) => {
                let before = self.ver.clone();
                let mut es = vec![];
                for v in &b.values {
                    es.push(self.lower(v));
                    let (y, n) = self.narrowings(v);
                    self.narrow(if b.op == ast::BoolOp::And { y } else { n });
                }
                self.ver = before;
                self.one_of(es)
            }
            Expr::If(i) => {
                let (yes, no) = self.narrowings(&i.test);
                let before = self.ver.clone();
                self.narrow(yes);
                let a = self.lower(&i.body);
                self.ver = before.clone();
                self.narrow(no);
                let b = self.lower(&i.orelse);
                self.ver = before;
                self.one_of(vec![a, b])
            }
            Expr::Named(n) => self.lower(&n.value),
            Expr::UnaryOp(u) if u.op != ast::UnaryOp::Not => self.lower(&u.operand),
            Expr::UnaryOp(_) => PRIM,
            Expr::BinOp(b) => {
                let l = self.lower(&b.left);
                let r = self.lower(&b.right);
                let names = match b.op {
                    ast::Operator::Add => ("__add__", "__radd__"),
                    ast::Operator::Sub => ("__sub__", "__rsub__"),
                    ast::Operator::Mult => ("__mul__", "__rmul__"),
                    ast::Operator::MatMult => ("__matmul__", "__rmatmul__"),
                    ast::Operator::Div => ("__truediv__", "__rtruediv__"),
                    ast::Operator::FloorDiv => ("__floordiv__", "__rfloordiv__"),
                    ast::Operator::Mod => ("__mod__", "__rmod__"),
                    ast::Operator::Pow => ("__pow__", "__rpow__"),
                    ast::Operator::LShift => ("__lshift__", "__rlshift__"),
                    ast::Operator::RShift => ("__rshift__", "__rrshift__"),
                    ast::Operator::BitOr => ("__or__", "__ror__"),
                    ast::Operator::BitXor => ("__xor__", "__rxor__"),
                    ast::Operator::BitAnd => ("__and__", "__rand__"),
                };
                self.ex(Ex::Op([l, r].into(), nm(names.0), nm(names.1)))
            }
            Expr::Await(a) => {
                let v = self.lower(&a.value);
                self.ex(Ex::Await(v))
            }
            Expr::List(ast::ExprList { elts, .. }) | Expr::Set(ast::ExprSet { elts, .. }) => {
                let es: Vec<ExId> = elts.iter().map(|e| self.element(e)).collect();
                let one = if es.is_empty() { UNKNOWN } else { self.one_of(es) };
                self.ex(Ex::ListOf(one))
            }
            Expr::Tuple(t) => {
                if t.elts.iter().any(|e| e.is_starred_expr()) {
                    let es: Vec<ExId> = t.elts.iter().map(|e| self.element(e)).collect();
                    let one = self.one_of(es);
                    return self.ex(Ex::ListOf(one));
                }
                let es: Vec<ExId> = t.elts.iter().map(|e| self.lower(e)).collect();
                self.ex(Ex::Array(es.into()))
            }
            Expr::Dict(d) => {
                let texts = d.items.iter().filter_map(|i| i.key.as_ref()?.as_string_literal_expr());
                self.keys.extend(texts.map(|t| nm(t.value.to_str())));
                let ks: Vec<ExId> = d.items.iter().filter_map(|i| i.key.as_ref()).map(|k| self.lower(k)).collect();
                let vs: Vec<ExId> = d.items.iter().filter(|i| i.key.is_some()).map(|i| self.lower(&i.value)).collect();
                let k = if ks.is_empty() { UNKNOWN } else { self.one_of(ks) };
                let v = if vs.is_empty() || vs.len() != d.items.len() { UNKNOWN } else { self.one_of(vs) };
                self.ex(Ex::Dict(k, v))
            }
            Expr::ListComp(c) => self.comp(e, &c.generators, |x| {
                let v = x.lower(&c.elt);
                x.ex(Ex::ListOf(v))
            }),
            Expr::SetComp(c) => self.comp(e, &c.generators, |x| {
                let v = x.lower(&c.elt);
                x.ex(Ex::ListOf(v))
            }),
            Expr::Generator(c) => self.comp(e, &c.generators, |x| {
                let v = x.lower(&c.elt);
                x.ex(Ex::ListOf(v))
            }),
            Expr::DictComp(c) => self.comp(e, &c.generators, |x| {
                let k = c.key.as_ref().map_or(UNKNOWN, |k| x.lower(k));
                let v = x.lower(&c.value);
                x.ex(Ex::Dict(k, v))
            }),
            Expr::Lambda(l) => {
                let fx = self.new_func();
                self.lambdas.insert(l.range.start().to_u32(), fx);
                self.enter(ScopeKind::Func);
                if let Some(ps) = &l.parameters {
                    self.params(fx, ps, None);
                }
                // `lambda: x if (x := f()) else None`
                let mut b = Binder::default();
                b.visit_expr(&l.body);
                for n in b.names {
                    self.bind(n);
                }
                let v = self.lower(&l.body);
                self.f.funcs[fx as usize].rets.push(v);
                self.f.funcs[fx as usize].has_body = true;
                let s = self.scopes.pop().expect("lambda scope");
                self.kept.insert(l.range, s);
                self.ex(Ex::Fn(fx))
            }
            Expr::Yield(_) => match self.sent.last() {
                Some(t) if *t != UNKNOWN => self.ex(Ex::As(*t)),
                _ => UNKNOWN,
            },
            _ => UNKNOWN,
        }
    }

    /// What is known here about `x.a` or `x["a"]` in particular.
    fn path_version(&mut self, e: &Expr) -> Option<ExId> {
        if self.ver.is_empty() || self.paths.is_empty() {
            return None;
        }
        let v = *self.ver.get(self.paths.get(&self.path_of(e)?)?)?;
        Some(self.ex(Ex::Sym(v)))
    }

    fn attribute(&mut self, a: &ast::ExprAttribute) -> ExId {
        let o = self.lower(&a.value);
        self.ex(Ex::Member(o, nm(a.attr.as_str())))
    }

    /// An element of a list: `*xs` stands for the elements of `xs`.
    fn element(&mut self, e: &Expr) -> ExId {
        match e {
            Expr::Starred(s) => {
                let v = self.lower(&s.value);
                self.ex(Ex::Iter(v))
            }
            e => self.lower(e),
        }
    }

    fn comp(&mut self, e: &Expr, gens: &[ast::Comprehension], f: impl FnOnce(&mut Self) -> ExId) -> ExId {
        // The first `in` is read outside: `[x for x in here]`.
        let mut first = gens.first().map(|g| self.lower(&g.iter));
        let ver = self.ver.clone();
        self.enter(ScopeKind::Comp);
        for g in gens {
            let it = first.take().unwrap_or_else(|| self.lower(&g.iter));
            let v = self.ex(if g.is_async { Ex::LateIter(it) } else { Ex::Iter(it) });
            self.unpack_new(&g.target, v);
            for i in &g.ifs {
                let (yes, _) = self.narrowings(i);
                for (s, t) in yes {
                    let v = self.ex(Ex::As(t));
                    // Only this comprehension's own variables.
                    if self.scopes.last().is_some_and(|x| x.names.values().any(|n| *n == s)) {
                        self.vals.insert(s, vec![v]);
                    } else if self.path_syms.contains_key(&s) {
                        self.new_version(s, SymSrc::Init(v));
                    }
                }
            }
        }
        let v = f(self);
        let s = self.scopes.pop().expect("comprehension scope");
        self.ver = ver;
        self.kept.insert(e.range(), s);
        v
    }

    /// Binds comprehension targets.
    fn unpack_new(&mut self, t: &Expr, v: ExId) {
        match t {
            Expr::Name(n) => {
                let s = self.bind(n.id.as_str());
                self.vals.entry(s).or_default().push(v);
            }
            Expr::Tuple(ast::ExprTuple { elts, .. }) | Expr::List(ast::ExprList { elts, .. }) => {
                for (i, t) in elts.iter().enumerate() {
                    let v = self.ex(Ex::Item(v, i as i32));
                    self.unpack_new(t, v);
                }
            }
            Expr::Starred(s) => self.unpack_new(&s.value, UNKNOWN),
            _ => {}
        }
    }

    /// A text that names a class as `to` says.
    fn push_named(&mut self, to: ExId, s: &ast::ExprStringLiteral) {
        let at = s.range.start().to_u32() as usize;
        let last = s.value.to_str().rsplit('.').next().unwrap_or("");
        if let Some(i) = self.text[at..s.range.end().to_u32() as usize].rfind(last).filter(|_| !last.is_empty()) {
            self.push_ref(Target::Ex(to), RefKind::Use, (at + i) as u32);
        }
    }

    /// Django: `apps.get_model("shop", "Order")`, or a function of that name made to do it:
    /// what it asks for, and the text that names the class.
    fn model_named<'c>(&self, c: &'c ast::ExprCall) -> Option<(String, &'c ast::ExprStringLiteral)> {
        let asks = match &*c.func {
            Expr::Name(n) => n.id.as_str() == "get_model",
            // Not `old_apps.get_model(..)`, which gives a class as it once was.
            Expr::Attribute(a) => {
                a.attr.as_str() == "get_model"
                    && self.origin_of(&a.value).is_some_and(|(m, n)| (m.as_str(), n.as_str()) == ("django.apps", "apps"))
            }
            _ => false,
        };
        match &c.arguments.args[..] {
            [Expr::StringLiteral(s)] if asks && s.value.to_str().contains('.') => Some((s.value.to_str().to_string(), s)),
            [Expr::StringLiteral(app), Expr::StringLiteral(s)] if asks => Some((format!("{}.{}", app.value.to_str(), s.value.to_str()), s)),
            _ => None,
        }
    }

    fn lower_call(&mut self, c: &ast::ExprCall) -> ExId {
        let args = &c.arguments.args;
        let first = args.first();
        if let Some((m, n)) = self.origin_of(&c.func) {
            match (m.as_str(), n.as_str(), first) {
                // `Enum("Colour", "red green")`
                ("enum", _, Some(_)) if args.len() > 1 => return UNKNOWN,
                ("builtins", "super", _) => {
                    let cx = match self.class {
                        Some(c) => ThisCtx::Inst(c),
                        None => ThisCtx::None,
                    };
                    return self.ex(Ex::Super(cx));
                }
                ("builtins", "sorted" | "list" | "tuple" | "reversed" | "set" | "frozenset" | "iter", Some(a)) => {
                    let v = self.lower(a);
                    let v = self.ex(Ex::Iter(v));
                    return self.ex(Ex::ListOf(v));
                }
                ("builtins", "next" | "max" | "min", Some(a)) if args.len() == 1 || n == "next" => {
                    let v = self.lower(a);
                    return self.ex(Ex::Iter(v));
                }
                ("builtins", "enumerate", Some(a)) => {
                    let v = self.lower(a);
                    let v = self.ex(Ex::Iter(v));
                    let t = self.ex(Ex::Array([PRIM, v].into()));
                    return self.ex(Ex::ListOf(t));
                }
                ("builtins", "zip", Some(_)) => {
                    let vs: Vec<ExId> = args
                        .iter()
                        .map(|a| {
                            let v = self.lower(a);
                            self.ex(Ex::Iter(v))
                        })
                        .collect();
                    let t = self.ex(Ex::Array(vs.into()));
                    return self.ex(Ex::ListOf(t));
                }
                ("builtins", "filter", Some(_)) if args.len() == 2 => {
                    let v = self.lower(&args[1]);
                    let v = self.ex(Ex::Iter(v));
                    return self.ex(Ex::ListOf(v));
                }
                ("builtins", "type", Some(a)) if args.len() == 1 => {
                    let v = self.lower(a);
                    if let Ex::This(ThisCtx::Inst(c)) = self.f.exs[v as usize] {
                        return self.ex(Ex::This(ThisCtx::Static(c)));
                    }
                    return UNKNOWN;
                }
                ("builtins", "str" | "repr" | "format", _) => return STR,
                ("builtins", "int" | "float" | "bool" | "len" | "isinstance" | "hasattr" | "id" | "hash" | "abs" | "sum" | "print", _) => {
                    return PRIM;
                }
                ("typing" | "typing_extensions", "cast", Some(t)) => {
                    let t = self.lower_ty(t);
                    return self.ex(Ex::As(t));
                }
                ("builtins", "staticmethod" | "classmethod", Some(a)) => return self.lower(a),
                ("collections", "deque", Some(a)) => {
                    let v = self.lower(a);
                    let v = self.ex(Ex::Iter(v));
                    return self.ex(Ex::ListOf(v));
                }
                ("functools", "partial", Some(a)) => {
                    let v = self.lower(a);
                    return self.ex(Ex::Partial(v));
                }
                ("copy", "copy" | "deepcopy", Some(a)) => return self.lower(a),
                ("django.contrib.auth", "get_user_model", None) => {
                    return self.ex(Ex::Called(nm("AUTH_USER_MODEL"), nm("AUTH_USER_MODEL")));
                }
                _ => {}
            }
        }
        // `object.__new__(cls)`
        if let (Expr::Attribute(a), [of]) = (&*c.func, &args[..])
            && a.attr.as_str() == "__new__"
        {
            let v = self.lower(of);
            return self.ex(Ex::Call(v, [].into(), [].into()));
        }
        let callee = self.lower(&c.func);
        let call = self.ex(Ex::Unknown);
        let mut out = vec![];
        for a in args.iter().take_while(|a| !a.is_starred_expr()) {
            let v = self.lower(a);
            if let Expr::Lambda(l) = a {
                let fx = self.lambdas[&l.range.start().to_u32()];
                self.f.ctxs.push(Ctx::Arg(call, out.len() as u32));
                self.f.funcs[fx as usize].ctx = Some(self.f.ctxs.len() as u32 - 1);
            }
            out.push(v);
        }
        if let Some(to) = self.points_to(c) {
            out.truncate(1);
            match out.first_mut() {
                Some(v) => *v = to,
                None => out.push(to),
            }
        }
        self.f.exs[call as usize] = Ex::Call(callee, out.into(), [].into());
        let at = match &*c.func {
            Expr::Name(n) => n.range.start(),
            Expr::Attribute(a) => a.attr.range.start(),
            _ => return call,
        };
        self.f.call_at.insert(call, at.to_u32());
        if let Some((whole, s)) = self.model_named(c) {
            let class = self.ex(Ex::Called(nm(&whole), nm(s.value.to_str().rsplit('.').next().unwrap_or(""))));
            return self.ex(Ex::Known(class, call));
        }
        call
    }

    /// Django: the class that a field like `check = ForeignKey("api.Check")` holds one of.
    fn points_to(&mut self, c: &ast::ExprCall) -> Option<ExId> {
        let from = self.class.filter(|_| self.funcs.is_empty())?;
        let field = match &*c.func {
            Expr::Name(n) => n.id.as_str(),
            Expr::Attribute(a) => a.attr.as_str(),
            _ => return None,
        };
        let many = field.ends_with("ManyToManyField");
        let one = field.ends_with("OneToOneField");
        if !many && !one && !field.ends_with("ForeignKey") && !field.ends_with("ParentalKey") {
            return None;
        }
        let given = |n: &str| c.arguments.keywords.iter().find(|k| k.arg.as_ref().is_some_and(|a| a.as_str() == n)).map(|k| &k.value);
        let to = c.arguments.args.first().or(given("to"))?;
        let to = match to {
            Expr::StringLiteral(s) => match s.value.to_str() {
                "self" => self.ex(Ex::Class(from)),
                s => self.ex(Ex::Called(nm(s), nm(s.rsplit('.').next().unwrap_or(s)))),
            },
            // The class of users is a setting.
            Expr::Attribute(a) if a.attr.as_str() == "AUTH_USER_MODEL" => self.ex(Ex::Called(nm("AUTH_USER_MODEL"), nm("AUTH_USER_MODEL"))),
            to => self.lower(to),
        };
        let class = self.f.defs[from as usize].name.to_lowercase();
        let back = match given("related_name") {
            Some(Expr::StringLiteral(s)) => {
                let s = s.value.to_str();
                Some(s.replace("%(class)s", &class)).filter(|s| !s.ends_with('+') && !s.contains('%'))
            }
            Some(_) => None,
            None => Some(if one { class } else { format!("{class}_set") }),
        };
        if let Some(back) = back {
            self.f.points.push(Points { from, to, back: nm(&back), one });
        }
        Some(to)
    }

    // ── Types ─────────────────────────────────────────────────────────────

    fn quoted<R: Default>(&mut self, s: &ast::ExprStringLiteral, f: impl FnOnce(&mut Self, &Expr) -> R) -> R {
        let Some(one) = s.value.iter().next().filter(|_| s.value.iter().count() == 1) else {
            return R::default();
        };
        match ruff_python_parser::parse_string_annotation(self.text, one) {
            Ok(p) => f(self, &p.syntax().body),
            Err(_) => R::default(),
        }
    }

    fn lower_ty(&mut self, e: &Expr) -> TyId {
        match e {
            Expr::NoneLiteral(_) => PRIM,
            Expr::StringLiteral(s) => self.quoted(s, |x, e| x.lower_ty(e)),
            Expr::BinOp(b) if b.op == ast::Operator::BitOr => {
                let ts = [self.lower_ty(&b.left), self.lower_ty(&b.right)];
                self.ty(Ty::Union(ts.into()))
            }
            Expr::Name(_) | Expr::Attribute(_) => self.named_ty(e, &[]),
            Expr::Subscript(s) => {
                let args: Vec<&Expr> = match &*s.slice {
                    Expr::Tuple(t) => t.elts.iter().collect(),
                    e => vec![e],
                };
                self.named_ty(&s.value, &args)
            }
            _ => UNKNOWN,
        }
    }

    fn named_ty(&mut self, e: &Expr, args: &[&Expr]) -> TyId {
        if let Some(n) = self.known(e) {
            let first = |x: &mut Self| args.first().map_or(UNKNOWN, |a| x.lower_ty(a));
            let last = |x: &mut Self| args.last().map_or(UNKNOWN, |a| x.lower_ty(a));
            return match n.as_str() {
                "str" | "bytes" | "AnyStr" | "LiteralString" => STR,
                "int" | "float" | "bool" | "complex" | "None" | "Literal" | "NoReturn" | "Never" | "range" => PRIM,
                "slice" => self.ty(Ty::Global(nm("slice"), [].into())),
                "Any" | "object" => UNKNOWN,
                "list"
                | "List"
                | "Sequence"
                | "MutableSequence"
                | "Iterable"
                | "Iterator"
                | "Collection"
                | "AsyncIterator"
                | "AsyncIterable"
                | "Generator"
                | "AsyncGenerator"
                | "deque"
                | "Deque"
                | "Reversible"
                | "set"
                | "Set"
                | "frozenset"
                | "FrozenSet"
                | "AbstractSet"
                | "MutableSet"
                | "KeysView"
                | "ValuesView"
                | "ContextManager"
                | "AsyncContextManager"
                | "AbstractContextManager"
                | "AbstractAsyncContextManager" => {
                    let t = first(self);
                    self.ty(Ty::Array(t))
                }
                "tuple" | "Tuple" => {
                    if args.is_empty() || matches!(args.last(), Some(Expr::EllipsisLiteral(_))) {
                        let t = first(self);
                        return self.ty(Ty::Array(t));
                    }
                    let ts: Vec<TyId> = args.iter().map(|a| self.lower_ty(a)).collect();
                    self.ty(Ty::Tuple(ts.into()))
                }
                "dict" | "Dict" | "Mapping" | "MutableMapping" | "defaultdict" | "DefaultDict" | "OrderedDict" | "Counter" | "ChainMap" => {
                    let kv = [first(self), last(self)];
                    self.ty(Ty::Global(nm("Map"), kv.into()))
                }
                "ItemsView" => {
                    let kv = [first(self), last(self)];
                    let t = self.ty(Ty::Tuple(kv.into()));
                    self.ty(Ty::Array(t))
                }
                // `var.get()` gives what it holds, like a dictionary.
                "ContextVar" | "Queue" => {
                    let kv = [PRIM, first(self)];
                    self.ty(Ty::Global(nm("Map"), kv.into()))
                }
                "TypeGuard" | "TypeIs" => {
                    let t = first(self);
                    self.ty(Ty::Guard(t))
                }
                "Optional" => first(self),
                "Annotated" | "ClassVar" | "Final" | "Required" | "NotRequired" | "ReadOnly" | "Unpack" => first(self),
                "Union" => {
                    let ts: Vec<TyId> = args.iter().map(|a| self.lower_ty(a)).collect();
                    self.ty(Ty::Union(ts.into()))
                }
                "type" | "Type" => {
                    let Some(a) = args.first() else {
                        return UNKNOWN;
                    };
                    let t = self.lower_ty(a);
                    self.ty(Ty::ClassOf(t))
                }
                "Awaitable" | "Coroutine" | "Future" | "Task" => {
                    let t = last(self);
                    self.ty(Ty::Global(nm("Promise"), [t].into()))
                }
                "Callable" => {
                    let fx = self.new_func();
                    if let Some(Expr::List(ps)) = args.first() {
                        let mut inside = Names::default();
                        for p in &ps.elts {
                            let t = self.lower_ty(p);
                            self.f.funcs[fx as usize].params.push((None, Some(t)));
                            inside.visit_expr(p);
                        }
                        for n in inside.0 {
                            if let Some((s, _)) = self.find(n)
                                && matches!(self.f.syms[s as usize].src, SymSrc::TypeParam(..))
                                && !self.f.funcs[fx as usize].tparams.contains(&s)
                            {
                                self.f.funcs[fx as usize].tparams.push(s);
                            }
                        }
                    }
                    let r = last(self);
                    self.f.funcs[fx as usize].ret = Some(r);
                    self.ty(Ty::Fn(fx))
                }
                "Self" => {
                    let c = self.class.map_or(ThisCtx::None, ThisCtx::Inst);
                    self.ty(Ty::This(c))
                }
                _ => UNKNOWN,
            };
        }
        let targs: Vec<TyId> = args.iter().map(|a| self.lower_ty(a)).collect();
        if let Expr::Name(n) = e
            && let Some((s, _)) = self.find(n.id.as_str())
        {
            if self.self_var == Some(s) {
                let c = self.class.map_or(ThisCtx::None, ThisCtx::Inst);
                return self.ty(Ty::This(c));
            }
            if matches!(self.f.syms[s as usize].src, SymSrc::TypeParam(..)) && !self.typevars.contains(&s) {
                self.typevars.push(s);
            }
            return self.ty(Ty::Sym(s, targs.into()));
        }
        let v = self.lower(e);
        self.ty(Ty::InstOf(v, targs.into()))
    }

    // ── Functions ─────────────────────────────────────────────────────────

    fn new_func(&mut self) -> FnIx {
        self.f.funcs.push(Func::default());
        self.f.funcs.len() as u32 - 1
    }

    /// The type of an annotation already read in the scope around the function.
    fn outer_ty(&mut self, e: &Expr) -> TyId {
        match self.outer.get(&e.range()) {
            Some(t) => *t,
            None => self.lower_ty(e),
        }
    }

    /// The values in `Literal[1, "a"]`.
    fn listed_values(&mut self, e: &Expr) -> Vec<Name> {
        let Expr::Subscript(s) = e else { return vec![] };
        if self.known(&s.value).as_deref() != Some("Literal") {
            return vec![];
        }
        let all = if let Expr::Tuple(t) = &*s.slice { &t.elts[..] } else { std::slice::from_ref(&*s.slice) };
        all.iter().map(written).collect::<Option<_>>().unwrap_or_default()
    }

    /// Binds parameters in the current scope. `me` is what the first one stands for.
    fn params(&mut self, fx: FnIx, ps: &ast::Parameters, me: Option<ThisCtx>) {
        let places = ps.posonlyargs.len() + ps.args.len();
        let mut all: Vec<PyParam> = ps
            .posonlyargs
            .iter()
            .chain(&ps.args)
            .chain(&ps.kwonlyargs)
            .enumerate()
            .map(|(i, p)| PyParam {
                name: p.parameter.name.as_str().into(),
                required: p.default.is_none(),
                by_place: i < places,
                // `__x` is the old way to say "by place only".
                by_name: i >= ps.posonlyargs.len() && !(p.parameter.name.starts_with("__") && !p.parameter.name.ends_with("__")),
                only: vec![],
            })
            .collect();
        for (x, p) in all.iter_mut().zip(ps.posonlyargs.iter().chain(&ps.args).chain(&ps.kwonlyargs)) {
            if let Some(a) = &p.parameter.annotation {
                x.only = self.listed_values(a);
            }
        }
        if me.is_some() && places > 0 {
            all.remove(0);
        }
        let is_class = matches!(me, Some(ThisCtx::Static(_)));
        let (rest, kwargs) = (ps.vararg.is_some(), ps.kwarg.is_some());
        self.f.accepts.insert(fx, Accepts { params: all, rest, kwargs, on_object: me.is_some(), is_class });
        let positional: Vec<_> = ps.posonlyargs.iter().chain(&ps.args).collect();
        let fixtures = self.is_test && me.is_none_or(|m| matches!(m, ThisCtx::Inst(_)));
        for (i, p) in positional.iter().copied().chain(&ps.kwonlyargs).enumerate() {
            let s = self.bind(p.parameter.name.as_str());
            if i == 0
                && let Some(me) = me
            {
                self.selfs.insert(s, me);
                self.fixed.insert(s);
                continue;
            }
            let ty = p.parameter.annotation.as_ref().map(|a| self.outer_ty(a));
            let func = &self.f.funcs[fx as usize];
            let at = func.params.len() as u32;
            // `def test_a(db: Database)` asks for the fixture `db` as well.
            if ty.is_some()
                && p.default.is_none()
                && fixtures
                && let Some(d) = self.cur
                && self.f.defs[d as usize].funcs.contains(&fx)
                && (self.f.defs[d as usize].kind == Kind::Test || self.f.fixtures.iter().any(|x| x.1 == d))
            {
                let v = self.ex(Ex::Fixture(nm(p.parameter.name.as_str())));
                self.push_ref(Target::Ex(v), RefKind::Use, p.parameter.name.range.start().to_u32());
            }
            let v = match (ty, &p.default) {
                (Some(t), _) => self.ex(Ex::As(t)),
                (None, Some(d)) if !d.is_none_literal_expr() => self.lower(d),
                (None, None) if fixtures && self.funcs.len() < 2 && !self.lambdas.values().any(|l| *l == fx) => {
                    let pos = p.parameter.name.range.start().to_u32();
                    let v = self.ex(Ex::Fixture(nm(p.parameter.name.as_str())));
                    self.push_ref(Target::Ex(v), RefKind::Use, pos);
                    v
                }
                _ => self.ex(Ex::Param(fx, at)),
            };
            if let Some(t) = ty {
                self.declared.insert(s, t);
            }
            self.assign(s, v);
            if i < positional.len() {
                let func = &mut self.f.funcs[fx as usize];
                func.params.push((Some(s), ty));
                func.required += p.default.is_none() as u32;
            }
        }
        if let Some(p) = &ps.vararg {
            let s = self.bind(p.name.as_str());
            let t = p.annotation.as_ref().map_or(UNKNOWN, |a| self.outer_ty(a));
            let t = self.ty(Ty::Array(t));
            let v = self.ex(Ex::As(t));
            self.assign(s, v);
            let func = &mut self.f.funcs[fx as usize];
            func.params.push((Some(s), Some(t)));
            func.rest = true;
        }
        if let Some(p) = &ps.kwarg {
            let s = self.bind(p.name.as_str());
            let t = p.annotation.as_ref().map_or(UNKNOWN, |a| self.outer_ty(a));
            let t = self.ty(Ty::Global(nm("Map"), [STR, t].into()));
            let v = self.ex(Ex::As(t));
            self.assign(s, v);
        }
    }

    /// `def __enter__(self: T) -> T`: here `T` is the type of the object itself.
    fn find_self_var(&mut self, ps: &ast::Parameters, me: ThisCtx) {
        let first = ps.posonlyargs.iter().chain(&ps.args).next().and_then(|p| p.parameter.annotation.as_deref());
        let named = match (first, me) {
            (Some(Expr::Subscript(s)), ThisCtx::Static(_)) => &*s.slice,
            (Some(e), _) => e,
            _ => return,
        };
        if let Expr::Name(n) = named {
            let s = self.find(n.id.as_str()).map(|s| s.0);
            self.self_var = s.filter(|s| matches!(self.f.syms[*s as usize].src, SymSrc::TypeParam(..)));
        }
    }

    /// `try: import x except ImportError:` may fail, and says so.
    fn excuse(&mut self, t: &ast::StmtTry) {
        let names: Vec<&str> = t
            .handlers
            .iter()
            .flat_map(|h| {
                let ast::ExceptHandler::ExceptHandler(h) = h;
                match h.type_.as_deref() {
                    None => vec!["Exception"],
                    Some(Expr::Tuple(t)) => t.elts.iter().filter_map(|e| Some(e.as_name_expr()?.id.as_str())).collect(),
                    Some(e) => e.as_name_expr().map(|n| n.id.as_str()).into_iter().collect(),
                }
            })
            .collect();
        let any = |ns: &[&str]| names.iter().any(|n| ns.contains(n));
        let imports = any(&["ImportError", "ModuleNotFoundError", "Exception", "BaseException"]);
        let all = any(&["NameError", "AttributeError"]);
        // What is imported in its place is for another version of Python.
        let instead = t.handlers.iter().flat_map(|ast::ExceptHandler::ExceptHandler(h)| &h.body);
        let tries = t.body.iter().any(|s| matches!(s, Stmt::Import(_) | Stmt::ImportFrom(_)));
        for s in t.body.iter().chain(instead.filter(|_| tries && imports)) {
            if all || imports && matches!(s, Stmt::Import(_) | Stmt::ImportFrom(_)) {
                let (a, b) = (self.line(s.range().start().to_u32()), self.line(s.range().end().to_u32()));
                self.f.excused.extend(a..=b);
            }
        }
    }

    fn is_mark(&self, e: &Expr) -> bool {
        match e {
            Expr::Call(c) => self.is_mark(&c.func),
            Expr::Attribute(a) => self.origin_of(&a.value).is_some_and(|(m, n)| m == "pytest" && n == "mark"),
            _ => false,
        }
    }

    /// The string a module, class or function starts with only describes it.
    fn doc_string(&mut self, body: &[Stmt]) {
        if let Some(Stmt::Expr(e)) = body.first()
            && let Expr::StringLiteral(s) = &*e.value
        {
            self.f.quiet.push((s.range.start().to_u32(), s.range.end().to_u32()));
        }
    }

    fn marks(&self, ds: &[ast::Decorator]) -> Marks {
        let mut m = Marks::default();
        for d in ds {
            let e = &d.expression;
            if let Expr::Attribute(a) = e
                && matches!(a.attr.as_str(), "setter" | "deleter" | "getter")
                && let Expr::Name(_) = &*a.value
            {
                m.setter = true;
                continue;
            }
            // `@pytest.mark.parametrize(..)`
            if self.is_mark(e) {
                continue;
            }
            let Some((from, n)) = self.origin_of(e) else {
                m.loose = true;
                continue;
            };
            match (from.as_str(), n.as_str()) {
                (from, n @ ("property" | "cached_property" | "abstractproperty")) => {
                    m.property = true;
                    m.asked |= (from, n) == ("abc", "abstractproperty");
                }
                ("abc", "abstractmethod") => m.asked = true,
                ("builtins", "staticmethod") => m.is_static = true,
                ("builtins", "classmethod") => m.is_class = true,
                ("typing" | "typing_extensions", "overload") => m.overload = true,
                ("pytest" | "pytest_asyncio", "fixture") => {
                    let given = match e {
                        Expr::Call(c) => {
                            c.arguments.keywords.iter().find(|k| k.arg.as_ref().is_some_and(|a| a.as_str() == "name")).and_then(
                                |k| match &k.value {
                                    Expr::StringLiteral(s) => Some(s.value.to_str().to_string()),
                                    _ => None,
                                },
                            )
                        }
                        _ => None,
                    };
                    m.fixture = Some(given.unwrap_or_default());
                    m.autouse = matches!(e, Expr::Call(c) if c.arguments.keywords.iter().any(|k| {
                        k.arg.as_ref().is_some_and(|a| a.as_str() == "autouse") && matches!(&k.value, Expr::BooleanLiteral(b) if b.value)
                    }));
                }
                (
                    "abc" | "typing" | "typing_extensions" | "functools" | "contextlib" | "warnings",
                    "final"
                    | "override"
                    | "cache"
                    | "lru_cache"
                    | "contextmanager"
                    | "asynccontextmanager"
                    | "deprecated"
                    | "no_type_check",
                ) => {}
                _ => m.loose = true,
            }
        }
        m
    }

    fn function(&mut self, f: &ast::StmtFunctionDef) {
        let marks = self.marks(&f.decorator_list);
        // `@size.setter` where nothing gets `size` any more.
        if marks.setter
            && let Some(ScopeKind::Class(c)) = self.scopes.last().map(|s| s.kind)
            && let Some(x) = f.decorator_list.iter().find_map(|d| match &d.expression {
                Expr::Attribute(a) if matches!(a.attr.as_str(), "setter" | "deleter") => a.value.as_name_expr(),
                _ => None,
            })
            && x.id == f.name.id
            && let shape = self.shape_of(c)
            && !self.f.shapes[shape as usize].members.iter().any(|m| m.name == nm(x.id.as_str()))
            && !self.f.syms.iter().any(|s| *s.name == *x.id.as_str() && matches!(s.src, SymSrc::Import(..)))
        {
            let e = self.ex(Ex::Global(nm(x.id.as_str())));
            self.push_ref(Target::Ex(e), RefKind::Use, x.range.start().to_u32());
            return;
        }
        let first = self.f.refs.len();
        for d in &f.decorator_list {
            self.visit_expr(&d.expression);
        }
        let decorated = first..self.f.refs.len();
        let n = f.name.as_str();
        let pos = f.name.range.start().to_u32();
        let sym = self.bind(n);
        let owner = match self.scopes.last().map(|s| s.kind) {
            Some(ScopeKind::Class(c)) => Some(c),
            _ => None,
        };
        let test = self.is_test && n.starts_with("test") && marks.fixture.is_none() && self.scopes.len() <= 3;
        let d = match owner {
            Some(c) => {
                let (d, i) = self.member(c, n, if test { Kind::Test } else { Kind::Method }, pos, f.range);
                let shape = self.shape_of(c);
                self.f.shapes[shape as usize].members[i].accessor |= marks.property;
                if marks.asked {
                    self.f.classes.entry(c).or_default().asks.push(nm(n));
                }
                if !self.f.syms[sym as usize].defs.contains(&d) {
                    self.f.syms[sym as usize].defs.push(d);
                }
                d
            }
            None => self.new_def(n, if test { Kind::Test } else { Kind::Function }, pos, f.range, Some(sym)),
        };
        self.f.defs[d as usize].body = self.f.defs[d as usize].body.or(f.body.first().map(|s| s.range().start().to_u32()));
        if let Some(name) = &marks.fixture {
            let name = if name.is_empty() { n } else { name.as_str() };
            self.f.fixtures.push((nm(name), d));
        }
        let fx = self.new_func();
        self.f.funcs[fx as usize].has_body = !marks.overload;
        self.f.funcs[fx as usize].is_async = f.is_async;
        let have = self.f.defs[d as usize].funcs.clone();
        self.doc_string(&f.body);
        // Defined a second time, and not as an overload: which one is meant?
        // An interface of `zope` describes how a method is called: without the object.
        let on_nothing = owner.is_some()
            && !marks.is_static
            && f.parameters.args.is_empty()
            && f.parameters.posonlyargs.is_empty()
            && f.parameters.vararg.is_none()
            || owner.is_some()
                && !marks.is_static
                && f.parameters.iter_non_variadic_params().next().is_some_and(|p| {
                    let n = p.parameter.name.as_str();
                    !n.starts_with('_') && !["self", "cls", "mcs", "this", "klass", "mcls", "metacls", "meta"].contains(&n) && n.len() > 1
                });
        // `if sys.version_info >= (3, 12): def f(..)` and `else: def f(..)`.
        let again = self.stub && !marks.setter && !have.is_empty();
        if on_nothing || marks.loose || !marks.setter && !again && have.last().is_some_and(|x| self.f.funcs[*x as usize].has_body) {
            self.f.loose.insert(d);
        }
        if marks.autouse || n.starts_with("pytest_") && self.scopes.len() == 1 {
            self.f.autouse.push(d);
        }
        if !marks.setter && (marks.overload || again || have.is_empty()) {
            self.f.defs[d as usize].funcs.push(fx);
        }

        // Defaults and annotations belong to the scope around the function.
        let defaults = self.f.refs.len();
        for p in f.parameters.iter_non_variadic_params() {
            p.default.iter().for_each(|e| self.visit_expr(e));
        }
        // But it is this function that works with them.
        for i in decorated.chain(defaults..self.f.refs.len()) {
            if self.f.refs[i].from == self.cur {
                self.f.refs[i].from = Some(d);
            }
        }
        let me = owner
            .filter(|_| !marks.is_static)
            .map(|c| if marks.is_class || n == "__new__" || n == "__init_subclass__" { ThisCtx::Static(c) } else { ThisCtx::Inst(c) });
        let cur = std::mem::replace(&mut self.cur, Some(d));
        let ver = std::mem::take(&mut self.ver);
        let seen = std::mem::take(&mut self.typevars);
        let dead = std::mem::replace(&mut self.dead, false);
        let self_var = self.self_var.take();
        let generic = f.type_params.is_some();
        if generic {
            self.enter(ScopeKind::Params);
            self.type_params(f.type_params.as_deref());
        }
        if let Some(c) = me {
            self.find_self_var(&f.parameters, c);
        }
        let read = |x: &mut Self, a: &Expr| {
            let t = x.lower_ty(a);
            x.outer.insert(a.range(), t);
            x.annotation(a);
        };
        f.parameters.iter().filter_map(|p| p.annotation()).for_each(|a| read(self, a));
        f.returns.iter().for_each(|r| read(self, r));
        let mut sent = UNKNOWN;
        if let Some(Expr::Subscript(s)) = f.returns.as_deref()
            && self.known(&s.value).is_some_and(|n| matches!(n.as_str(), "Generator" | "AsyncGenerator"))
            && let Expr::Tuple(t) = &*s.slice
            && t.elts.len() > 1
        {
            sent = self.lower_ty(&t.elts[1]);
        }
        self.sent.push(sent);
        self.funcs.push(fx);
        self.enter(ScopeKind::Func);
        self.params(fx, &f.parameters, me);
        let yields = self.declare(&f.body);
        if let Some(r) = &f.returns {
            let mut t = self.outer_ty(r);
            if f.is_async && !yields {
                t = self.ty(Ty::Global(nm("Promise"), [t].into()));
            }
            self.f.funcs[fx as usize].ret = Some(t);
        } else if self.stub {
            self.f.funcs[fx as usize].ret = Some(UNKNOWN);
        }
        self.f.funcs[fx as usize].is_gen = yields;
        let class_has = owner.map_or(vec![], |c| self.f.defs[c as usize].tparams.clone());
        let mine: Vec<SymIx> = std::mem::replace(&mut self.typevars, seen).into_iter().filter(|t| !class_has.contains(t)).collect();
        self.f.funcs[fx as usize].tparams = mine;
        self.self_var = self_var;
        self.block(&f.body);
        self.scopes.pop();
        if generic {
            self.scopes.pop();
        }
        self.sent.pop();
        self.funcs.pop();
        self.dead = dead;
        self.ver = ver;
        self.cur = cur;
    }

    fn type_params(&mut self, t: Option<&ast::TypeParams>) {
        for p in t.into_iter().flat_map(|t| &t.type_params) {
            let (n, bound) = match p {
                TypeParam::TypeVar(v) => (&v.name, v.bound.as_ref()),
                TypeParam::TypeVarTuple(v) => (&v.name, None),
                TypeParam::ParamSpec(v) => (&v.name, None),
            };
            let s = self.bind(n.as_str());
            let b = bound.map(|b| self.lower_ty(b));
            self.f.syms[s as usize].src = SymSrc::TypeParam(b, None);
            self.fixed.insert(s);
            self.typevars.push(s);
        }
    }

    fn class_kind(&mut self, d: DefIx, c: &ast::StmtClassDef) {
        let mut k = PyClass::default();
        for x in &c.decorator_list {
            match self.origin_of(&x.expression).as_ref().map(|(m, n)| (m.as_str(), n.as_str())) {
                Some(("dataclasses", "dataclass")) => {
                    k.from_fields = true;
                    let Expr::Call(call) = &x.expression else { continue };
                    for a in &call.arguments.keywords {
                        let on = !matches!(&a.value, Expr::BooleanLiteral(b) if !b.value);
                        match a.arg.as_ref().map(|a| a.as_str()) {
                            Some("init") => k.from_fields = on,
                            Some("kw_only") => self.by_name_only = on,
                            None => k.odd = true,
                            _ => {}
                        }
                    }
                }
                Some(("typing" | "typing_extensions" | "mypy_extensions" | "warnings", _) | ("functools", "total_ordering")) => {}
                _ => {
                    let deco = self.lower(&x.expression);
                    let me = self.ex(Ex::Class(d));
                    k.remade.push((deco, [me].into()));
                }
            }
        }
        for a in c.arguments.iter().flat_map(|a| &a.keywords) {
            match a.arg.as_ref().map(|a| a.as_str()) {
                Some("metaclass") if self.origin_of(&a.value).is_some_and(|(m, n)| (m.as_str(), n.as_str()) == ("abc", "ABCMeta")) => {
                    k.strict = true
                }
                Some("metaclass") => k.meta = Some(self.lower(&a.value)),
                None => k.odd = true,
                _ => {}
            }
        }
        // `class A(*bases)`
        k.odd |= c.arguments.iter().flat_map(|a| &a.args).any(|a| a.is_starred_expr());
        let was = self.f.classes.entry(d).or_default();
        // The same class twice: `if new_python: class A` and `else: class A`.
        k.odd |= was.odd || !was.fields.is_empty();
        *was = k;
    }

    /// `x: int = 1` in a class: a parameter of the constructor `@dataclass` writes.
    fn field(&mut self, c: DefIx, name: &str, a: &ast::StmtAnnAssign) {
        let head = match &*a.annotation {
            Expr::Subscript(s) => &*s.value,
            e => e,
        };
        let text = match head {
            Expr::StringLiteral(s) => s.value.to_str().to_string(),
            _ => String::new(),
        };
        if self.known(head).as_deref() == Some("ClassVar") || text.contains("ClassVar") {
            return;
        }
        if self.origin_of(head).is_some_and(|(m, n)| m == "dataclasses" && n == "KW_ONLY") {
            self.by_name_only = true;
            return;
        }
        let mut f = PyParam { name: name.into(), required: a.value.is_none(), by_place: !self.by_name_only, by_name: true, only: vec![] };
        if let Some(Expr::Call(v)) = a.value.as_deref()
            && self.origin_of(&v.func).is_some_and(|(m, n)| m == "dataclasses" && n == "field")
        {
            f.required = true;
            for k in &v.arguments.keywords {
                let off = matches!(&k.value, Expr::BooleanLiteral(b) if !b.value);
                match k.arg.as_ref().map(|a| a.as_str()) {
                    Some("default" | "default_factory") => f.required = false,
                    Some("init") if off => return,
                    Some("kw_only") => f.by_place = off,
                    None => f.required = false,
                    _ => {}
                }
            }
        }
        let k = self.f.classes.entry(c).or_default();
        match k.fields.iter_mut().find(|x| x.name == f.name) {
            Some(x) => *x = f,
            None => k.fields.push(f),
        }
    }

    fn find_slots(&mut self, class: DefIx, body: &[Stmt]) {
        for s in body {
            let Stmt::Assign(a) = s else { continue };
            if !matches!(&a.targets[..], [Expr::Name(n)] if n.id.as_str() == "__slots__") {
                continue;
            }
            let names = match &*a.value {
                Expr::Tuple(t) => &t.elts,
                Expr::List(l) => &l.elts,
                _ => continue,
            };
            for e in names {
                if let Expr::StringLiteral(x) = e
                    && !x.value.to_str().starts_with("__")
                {
                    self.slots.push((class, x.value.to_str().to_string(), x.range.start().to_u32() + 1, x.range));
                }
            }
        }
    }

    fn class_def(&mut self, c: &ast::StmtClassDef) {
        for d in &c.decorator_list {
            self.visit_expr(&d.expression);
        }
        let n = c.name.as_str();
        let sym = self.bind(n);
        let nested = match self.scopes.last().map(|s| s.kind) {
            Some(ScopeKind::Class(o)) => Some(o),
            _ => None,
        };
        let pos = c.name.range.start().to_u32();
        let d = match nested {
            Some(o) => {
                let (d, _) = self.member(o, n, Kind::Class, pos, c.range);
                self.f.syms[sym as usize].defs.push(d);
                d
            }
            None => self.new_def(n, Kind::Class, pos, c.range, Some(sym)),
        };
        if self.f.defs[d as usize].shape.is_none() {
            let line = self.line(pos);
            self.f.shapes.push(Shape { owner: Some(d), line, ..Shape::default() });
            self.f.defs[d as usize].shape = Some(self.f.shapes.len() as u32 - 1);
        }
        self.f.defs[d as usize].body = c.body.first().map(|s| s.range().start().to_u32());
        self.doc_string(&c.body);
        let by_name_only = std::mem::take(&mut self.by_name_only);
        self.class_kind(d, c);
        let seen = std::mem::take(&mut self.typevars);
        let cur = std::mem::replace(&mut self.cur, Some(d));
        // `class A[T]`: `T` is visible in the bases and the body.
        self.enter(ScopeKind::Params);
        self.type_params(c.type_params.as_deref());
        for b in c.arguments.iter().flat_map(|a| &a.args) {
            let (head, args) = match b {
                Expr::Subscript(s) => (&*s.value, Some(&*s.slice)),
                b => (b, None),
            };
            if let Some((_, n)) = self.origin_of(head)
                && matches!(n.as_str(), "Enum" | "IntEnum" | "StrEnum" | "Flag" | "IntFlag")
            {
                self.enums.insert(d);
            }
            // `class Url(namedtuple("Url", "host port"))`
            if head.is_call_expr() {
                self.f.classes.entry(d).or_default().odd = true;
            }
            if self.known(head).as_deref() == Some("NamedTuple") {
                self.f.tuples.push(d);
                self.f.classes.entry(d).or_default().from_fields = true;
            }
            let std = self.origin_of(head).and_then(|(m, n)| match (m.as_str(), n.as_str()) {
                ("enum", "Enum" | "IntEnum" | "StrEnum" | "Flag" | "IntFlag") => Some(".enum"),
                ("builtins", "type") | ("abc", "ABCMeta") => Some(".type"),
                ("typing" | "typing_extensions", "NamedTuple") => Some(".namedtuple"),
                ("builtins", n)
                    if n.ends_with("Error")
                        || n.ends_with("Warning")
                        || matches!(
                            n,
                            "Exception"
                                | "BaseException"
                                | "ExceptionGroup"
                                | "BaseExceptionGroup"
                                | "KeyboardInterrupt"
                                | "SystemExit"
                                | "StopIteration"
                                | "StopAsyncIteration"
                                | "GeneratorExit"
                        ) =>
                {
                    Some(".error")
                }
                _ => None,
            });
            if std.is_some() {
                self.f.classes.entry(d).or_default().std = std;
                self.mark(head, RefKind::Extends);
                self.visit_expr(head);
                continue;
            }
            // These add nothing anyone could look up.
            if self.origin_of(head).is_some_and(|(m, n)| matches!((m.as_str(), n.as_str()), ("builtins", "object") | ("abc", "ABC"))) {
                self.f.classes.entry(d).or_default().strict |= self.origin_of(head).is_some_and(|(_, n)| n == "ABC");
                self.mark(head, RefKind::Extends);
                self.visit_expr(head);
                continue;
            }
            if self.known(head).as_deref() == Some("Protocol") {
                self.f.classes.entry(d).or_default().strict = true;
                self.f.protocols.push(d);
            }
            if self.known(head).is_some_and(|n| matches!(n.as_str(), "Generic" | "Protocol")) {
                for a in args.into_iter().flat_map(|a| if let Expr::Tuple(t) = a { t.elts.iter().collect() } else { vec![a] }) {
                    self.lower_ty(a);
                }
            } else {
                // `Manager.from_queryset(Checks)` has what both have.
                if let Expr::Call(call) = b
                    && let Expr::Attribute(a) = &*call.func
                    && a.attr.as_str() == "from_queryset"
                    && let Some(with) = call.arguments.args.first()
                {
                    for part in [&*a.value, with] {
                        let v = self.lower(part);
                        let t = self.ty(Ty::InstOf(v, [].into()));
                        self.f.defs[d as usize].bases.push(t);
                    }
                } else {
                    let t = self.lower_ty(b);
                    self.f.defs[d as usize].bases.push(t);
                }
            }
            self.mark(head, RefKind::Extends);
            self.visit_expr(head);
            args.into_iter().for_each(|a| self.annotation(a));
        }
        for k in c.arguments.iter().flat_map(|a| &a.keywords) {
            self.visit_expr(&k.value);
        }
        self.f.defs[d as usize].tparams = std::mem::replace(&mut self.typevars, seen);
        let class = std::mem::replace(&mut self.class, Some(d));
        let ver = std::mem::take(&mut self.ver);
        self.enter(ScopeKind::Class(d));
        self.declare(&c.body);
        self.block(&c.body);
        self.find_slots(d, &c.body);
        self.by_name_only = by_name_only;
        self.scopes.pop();
        self.scopes.pop();
        self.ver = ver;
        self.class = class;
        self.cur = cur;
    }

    // ── Statements ────────────────────────────────────────────────────────

    fn block(&mut self, body: &[Stmt]) {
        for s in body {
            self.visit_stmt(s);
        }
    }

    /// A variable, attribute or pattern of them receives `v`.
    fn store(&mut self, t: &Expr, v: ExId, span: TextRange) -> Option<DefIx> {
        match t {
            Expr::Name(n) => {
                let pos = n.range.start().to_u32();
                let s = match self.scopes.last().map(|s| s.kind) {
                    Some(ScopeKind::Class(_)) => self.bind(n.id.as_str()),
                    _ => self.find(n.id.as_str()).map_or_else(|| self.bind(n.id.as_str()), |s| s.0),
                };
                self.forget(&format!("{s}."));
                match self.scopes.last().map(|s| s.kind) {
                    Some(ScopeKind::Class(c)) => {
                        let (d, i) = self.member(c, n.id.as_str(), Kind::Property, pos, span);
                        let v = if self.enums.contains(&c) { self.ex(Ex::This(ThisCtx::Inst(c))) } else { v };
                        self.give_member(c, i, None, Some(v));
                        if !self.f.syms[s as usize].defs.contains(&d) {
                            self.f.syms[s as usize].defs.push(d);
                        }
                        return Some(d);
                    }
                    _ if self.scopes[0].names.get(&nm(n.id.as_str())) == Some(&s) => {
                        // A function or import that is replaced stays what it was.
                        if !self.f.syms[s as usize].defs.is_empty()
                            && self.f.defs[self.f.syms[s as usize].defs[0] as usize].kind != Kind::Variable
                            || matches!(self.f.syms[s as usize].src, SymSrc::Import(..)) && !self.handler
                        {
                            self.f.loose.extend(&self.f.syms[s as usize].defs);
                            return None;
                        }
                        if !self.f.syms[s as usize].defs.is_empty() {
                            let e = self.ex(Ex::Sym(s));
                            self.push_ref(Target::Ex(e), RefKind::Use, pos);
                        }
                        let cur = if self.scopes.len() == 1 { self.cur } else { self.cur.take() };
                        let d = self.new_def(n.id.as_str(), Kind::Variable, pos, span, Some(s));
                        self.f.defs[d as usize].exported = true;
                        self.cur = cur;
                        self.vals.entry(s).or_default().push(v);
                        return Some(d);
                    }
                    _ => self.assign(s, v),
                }
                None
            }
            Expr::Attribute(a) => {
                let o = self.lower(&a.value);
                if let Some(p) = self.path_of(t) {
                    self.forget(&p);
                }
                let raw = self.attribute(a);
                self.store_attribute(t, a, o, v, span);
                // From here on it is what it was just given, if that is known.
                if matches!(self.f.exs[v as usize], Ex::Call(..) | Ex::Sym(_) | Ex::Member(..) | Ex::ListOf(_) | Ex::Dict(..))
                    && self.funcs.last().is_some()
                    && let Some(s) = self.place(t)
                {
                    let e = self.ex(Ex::Known(v, raw));
                    self.new_version(s, SymSrc::Init(e));
                }
                None
            }
            Expr::Tuple(ast::ExprTuple { elts, .. }) | Expr::List(ast::ExprList { elts, .. }) => {
                let star = elts.iter().position(|e| e.is_starred_expr());
                for (i, t) in elts.iter().enumerate() {
                    let at = match star {
                        Some(s) if i > s => i as i32 - elts.len() as i32,
                        _ => i as i32,
                    };
                    let v = if Some(i) == star { self.ex(Ex::Part(v)) } else { self.ex(Ex::Item(v, at)) };
                    self.store(t, v, span);
                }
                None
            }
            Expr::Starred(s) => self.store(&s.value, v, span),
            Expr::Subscript(s) => {
                if let Some(p) = self.path_of(&s.value) {
                    self.forget(&format!("{p}.["));
                }
                self.visit_expr(t);
                None
            }
            t => {
                self.visit_expr(t);
                None
            }
        }
    }

    fn store_attribute(&mut self, t: &Expr, a: &ast::ExprAttribute, o: ExId, v: ExId, span: TextRange) {
        if let Ex::This(ThisCtx::Inst(c) | ThisCtx::Static(c)) = self.f.exs[o as usize] {
            let pos = a.attr.range.start().to_u32();
            let shape = self.shape_of(c);
            let old = self.f.shapes[shape as usize].members.iter().position(|m| m.name == nm(a.attr.as_str()));
            let is_new = old.is_none_or(|i| {
                let d = self.f.shapes[shape as usize].members[i].def.expect("members have definitions");
                self.f.defs[d as usize].kind == Kind::Property
            });
            if is_new {
                if old.is_some() {
                    // The first assignment declares it; the others use it.
                    let m = self.lower(t);
                    self.push_ref(Target::Ex(m), RefKind::Use, pos);
                }
                let (_, i) = self.member(c, a.attr.as_str(), Kind::Property, pos, span);
                self.give_member(c, i, None, Some(v));
                self.visit_expr(&a.value);
                return;
            }
        }
        // `twin.__class__ = self.__class__`: from here on it is one of those.
        if a.attr.as_str() == "__class__" {
            self.open_up(&a.value);
            if let Expr::Name(n) = &*a.value
                && let Some((s, _)) = self.find(n.id.as_str())
            {
                let one = self.ex(Ex::Call(v, [].into(), [].into()));
                self.visit_expr(t);
                self.assign(s, one);
                return;
            }
        }
        self.f.stored.push(nm(a.attr.as_str()));
        self.visit_expr(t);
    }

    fn annotation(&mut self, e: &Expr) {
        let was = std::mem::replace(&mut self.in_type, true);
        self.visit_expr(e);
        self.in_type = was;
    }

    /// `X = Union[A, B]` names a type.
    fn is_type_expr(&self, e: &Expr) -> bool {
        match e {
            // `Checks = QuerySet[Check]`
            Expr::Subscript(s) if self.origin_of(&s.value).is_some_and(|(m, _)| m.starts_with("django.")) => true,
            Expr::Subscript(s) => self.known(&s.value).is_some_and(|n| {
                matches!(
                    n.as_str(),
                    "Union" | "Optional" | "Callable" | "Literal" | "Annotated" | "Type" | "type" | "Awaitable" | "Iterable" | "Iterator"
                ) || n.starts_with(char::is_uppercase)
                    || matches!(n.as_str(), "list" | "dict" | "set" | "tuple" | "frozenset")
            }),
            Expr::BinOp(b) => b.op == ast::Operator::BitOr && (self.is_type_part(&b.left) && self.is_type_part(&b.right)),
            _ => false,
        }
    }

    fn is_type_part(&self, e: &Expr) -> bool {
        match e {
            Expr::NoneLiteral(_) => true,
            Expr::Name(n) => {
                n.id.starts_with(char::is_uppercase)
                    || self.known(e).is_some_and(|n| matches!(n.as_str(), "str" | "int" | "float" | "bool" | "bytes" | "dict" | "list"))
            }
            Expr::Attribute(a) => a.attr.starts_with(char::is_uppercase),
            e => self.is_type_expr(e),
        }
    }

    fn assignment(&mut self, a: &ast::StmtAssign) {
        if let [Expr::Name(n)] = &a.targets[..] {
            // `T = TypeVar("T", bound=Item)`
            if let Expr::Call(c) = &*a.value
                && self.origin_of(&c.func).is_some_and(|(_, n)| matches!(n.as_str(), "TypeVar" | "ParamSpec" | "TypeVarTuple"))
            {
                let s = self.bind(n.id.as_str());
                let bound = c.arguments.keywords.iter().find(|k| k.arg.as_ref().is_some_and(|a| a.as_str() == "bound"));
                let b = bound.map(|k| self.lower_ty(&k.value));
                self.f.syms[s as usize].src = SymSrc::TypeParam(b, None);
                self.fixed.insert(s);
                self.new_def(n.id.as_str(), Kind::Variable, n.range.start().to_u32(), a.range, Some(s));
                self.visit_expr(&c.func);
                bound.into_iter().for_each(|k| self.annotation(&k.value));
                return;
            }
            if self.scopes.len() == 1 && self.is_type_expr(&a.value) {
                let s = self.bind(n.id.as_str());
                let t = self.lower_ty(&a.value);
                let d = self.new_def(n.id.as_str(), Kind::Type, n.range.start().to_u32(), a.range, Some(s));
                self.f.defs[d as usize].ty = Some(t);
                self.f.defs[d as usize].body = Some(a.value.range().start().to_u32());
                let cur = std::mem::replace(&mut self.cur, Some(d));
                self.annotation(&a.value);
                self.cur = cur;
                return;
            }
        }
        // The right side runs first.
        let v = self.lower(&a.value);
        if self.scopes.len() > 1 && !matches!(self.scopes.last().map(|s| s.kind), Some(ScopeKind::Class(_))) {
            self.visit_expr(&a.value);
            a.targets.iter().for_each(|t| {
                self.store(t, v, a.range);
            });
            return;
        }
        let mut def = None;
        for t in &a.targets {
            def = def.or(self.store(t, v, a.range));
        }
        if let Some(d) = def {
            self.f.defs[d as usize].body = self.f.defs[d as usize].body.or(Some(a.value.range().start().to_u32()));
        }
        let cur = self.cur;
        self.cur = def.or(cur);
        self.visit_expr(&a.value);
        self.cur = cur;
    }

    fn annotated(&mut self, a: &ast::StmtAnnAssign) {
        // `X: Final = value` leaves the type to the value.
        if let Some(value) = &a.value
            && matches!(&*a.annotation, Expr::Name(_) | Expr::Attribute(_))
            && matches!(self.known(&a.annotation).as_deref(), Some("Final" | "ClassVar"))
        {
            self.annotation(&a.annotation);
            let v = self.lower(value);
            let def = self.store(&a.target, v, a.range);
            let cur = self.cur;
            self.cur = def.or(cur);
            self.visit_expr(value);
            self.cur = cur;
            if let Some(d) = def {
                self.f.defs[d as usize].body = Some(value.range().start().to_u32());
            }
            return;
        }
        self.annotation(&a.annotation);
        let t = self.lower_ty(&a.annotation);
        let v = a.value.as_ref().map(|v| self.lower(v));
        let in_class = match self.scopes.last().map(|s| s.kind) {
            Some(ScopeKind::Class(c)) => Some(c),
            _ => None,
        };
        let mut def = None;
        match &*a.target {
            Expr::Name(n) if self.known(&a.annotation).as_deref() == Some("TypeAlias") => {
                if let Some(value) = &a.value {
                    let s = self.bind(n.id.as_str());
                    let t = self.lower_ty(value);
                    let d = self.new_def(n.id.as_str(), Kind::Type, n.range.start().to_u32(), a.range, Some(s));
                    self.f.defs[d as usize].ty = Some(t);
                    self.annotation(value);
                    return;
                }
            }
            Expr::Name(n) if in_class.is_none() => {
                let s = self.bind(n.id.as_str());
                self.declared.entry(s).or_insert(t);
                let v = self.ex(Ex::As(t));
                def = self.store(&a.target, v, a.range);
                if let Some(d) = def {
                    self.f.defs[d as usize].ty = Some(t);
                }
            }
            Expr::Name(n) => {
                let c = in_class.expect("checked above");
                self.field(c, n.id.as_str(), a);
                let (d, i) = self.member(c, n.id.as_str(), Kind::Property, n.range.start().to_u32(), a.range);
                self.give_member(c, i, Some(t), v);
                self.f.defs[d as usize].ty = Some(t);
                let s = self.bind(n.id.as_str());
                self.f.syms[s as usize].defs.push(d);
                def = Some(d);
            }
            Expr::Attribute(at) => {
                let o = self.lower(&at.value);
                if let Ex::This(ThisCtx::Inst(c) | ThisCtx::Static(c)) = self.f.exs[o as usize] {
                    let (_, i) = self.member(c, at.attr.as_str(), Kind::Property, at.attr.range.start().to_u32(), a.range);
                    self.give_member(c, i, Some(t), v);
                    self.visit_expr(&at.value);
                } else {
                    self.visit_expr(&a.target);
                }
            }
            t => self.visit_expr(t),
        }
        if let Some(v) = &a.value {
            let cur = self.cur;
            self.cur = def.or(cur);
            self.visit_expr(v);
            self.cur = cur;
            if let Some(d) = def {
                self.f.defs[d as usize].body = Some(v.range().start().to_u32());
            }
        }
    }

    fn import(&mut self, i: &ast::StmtImport) {
        for a in &i.names {
            let path = a.name.as_str();
            let spec = self.spec(path);
            self.whole(&spec, a.name.range.start().to_u32());
            if let Some(n) = &a.asname {
                let s = self.bind(n.as_str());
                self.imported(s, spec, ImportName::Namespace, path, None);
            } else {
                let top = path.split('.').next().unwrap_or(path);
                let s = self.bind(top);
                let spec = self.spec(top);
                self.imported(s, spec, ImportName::Namespace, top, None);
                if path != top {
                    self.dotted.entry(s).or_default().push(path.to_string());
                }
            }
        }
    }

    /// The first import of a name wins: a second one is a fallback.
    fn imported(&mut self, s: SymIx, spec: Str, name: ImportName, module: &str, what: Option<&str>) {
        if matches!(self.f.syms[s as usize].src, SymSrc::Import(..)) {
            return;
        }
        self.f.syms[s as usize].src = SymSrc::Import(spec, name);
        self.origin.insert(s, (module.to_string(), what.map(|w| w.to_string())));
    }

    fn whole(&mut self, spec: &Str, pos: u32) {
        self.f.spec_refs.push((spec.clone(), WHOLE));
        let ix = self.f.spec_refs.len() as u32 - 1;
        self.push_ref(Target::Spec(ix), RefKind::Import, pos);
    }

    fn import_from(&mut self, i: &ast::StmtImportFrom) {
        let module = i.module.as_ref().map_or("", |m| m.as_str());
        let path = ".".repeat(i.level as usize) + module;
        let spec = self.spec(&path);
        if let Some(m) = &i.module {
            self.whole(&spec, m.range.start().to_u32());
        }
        for a in &i.names {
            let n = a.name.as_str();
            if n == "*" {
                self.f.stars.push(spec.clone());
                continue;
            }
            // `from package import module`
            let sub = if module.is_empty() { format!("{path}{n}") } else { format!("{path}.{n}") };
            let sub = self.spec(&sub);
            self.f.subs.insert((spec.clone(), nm(n)), sub.clone());
            self.f.spec_refs.push((spec.clone(), nm(n)));
            let ix = self.f.spec_refs.len() as u32 - 1;
            self.push_ref(Target::Spec(ix), RefKind::Import, a.name.range.start().to_u32());
            if let Some(n) = &a.asname {
                self.push_ref(Target::Spec(ix), RefKind::Import, n.range.start().to_u32());
            }
            let s = self.bind(a.asname.as_ref().unwrap_or(&a.name).as_str());
            self.imported(s, spec.clone(), ImportName::Sub(nm(n), sub), &path, Some(n));
        }
    }

    /// What `isinstance(x, ..)` narrows: a variable that is not `self`, or `x.a`.
    fn narrowed(&mut self, x: &Expr) -> Option<SymIx> {
        match x {
            Expr::Name(n) => self.find(n.id.as_str()).filter(|(s, same)| *same && !self.selfs.contains_key(s)).map(|s| s.0),
            Expr::Attribute(_) | Expr::Subscript(_) => self.place(x),
            // `isinstance(f := node.func, ..)`
            Expr::Named(n) => self.narrowed(&n.target),
            _ => None,
        }
    }

    /// What a condition says about variables when it holds, and when it does not.
    #[allow(clippy::type_complexity)]
    fn narrowings(&mut self, test: &Expr) -> (Vec<(SymIx, TyId)>, Vec<(SymIx, TyId)>) {
        match test {
            Expr::Call(c) => {
                if let Some((m, n)) = self.origin_of(&c.func)
                    && (m.as_str(), n.as_str()) == ("builtins", "isinstance")
                    && let [x, ty] = &c.arguments.args[..]
                    && let Some(s) = self.narrowed(x)
                {
                    let ts: Vec<TyId> = match ty {
                        Expr::Tuple(t) => t.elts.iter().map(|e| self.lower_ty(e)).collect(),
                        e => vec![self.lower_ty(e)],
                    };
                    let t = if ts.len() == 1 { ts[0] } else { self.ty(Ty::Union(ts.clone().into())) };
                    let v = self.lower(x);
                    // Text and bytes are not told apart, so one cannot be taken away.
                    if ts.contains(&STR) && !matches!(self.known(ty).as_deref(), Some("str")) {
                        return (vec![(s, t)], vec![]);
                    }
                    let not = self.ty(Ty::Without(v, t));
                    let t = self.ty(Ty::Within(v, t));
                    return (vec![(s, t)], vec![(s, not)]);
                }
                // `is_call(x)`, which may promise a type.
                if let Some(x) = c.arguments.args.first()
                    && !matches!(&*c.func, Expr::Name(n) if self.find(n.id.as_str()).is_none())
                    && let Some(s) = self.narrowed(x)
                {
                    let (callee, v) = (self.lower(&c.func), self.lower(x));
                    let t = self.ty(Ty::Checked(callee, v));
                    return (vec![(s, t)], vec![]);
                }
                (vec![], vec![])
            }
            Expr::UnaryOp(u) if u.op == ast::UnaryOp::Not => {
                let (y, n) = self.narrowings(&u.operand);
                (n, y)
            }
            Expr::BoolOp(b) => {
                // All parts of `a and b` hold; of `a or b` one does, and only what
                // each of them says something about is known.
                let and = b.op == ast::BoolOp::And;
                let (mut all, mut one) = (vec![], None::<Vec<(SymIx, TyId)>>);
                let before = self.ver.clone();
                for v in &b.values {
                    let (y, n) = self.narrowings(v);
                    let (a, o) = if and { (y, n) } else { (n, y) };
                    // The next part is read knowing this.
                    self.narrow(a.clone());
                    all.extend(a);
                    one = Some(match one {
                        None => o,
                        Some(old) => old
                            .into_iter()
                            .filter_map(|(s, t)| {
                                let (_, u) = o.iter().rev().find(|(x, _)| *x == s)?;
                                Some((s, self.ty(Ty::Union([t, *u].into()))))
                            })
                            .collect(),
                    });
                }
                self.ver = before;
                let one = one.unwrap_or_default();
                if and { (all, one) } else { (one, all) }
            }
            _ => (vec![], vec![]),
        }
    }

    fn narrow(&mut self, to: Vec<(SymIx, TyId)>) {
        for (s, t) in to {
            if self.can_narrow(s) || self.path_syms.contains_key(&s) {
                self.new_version(s, SymSrc::Typed(t));
            }
        }
    }

    fn if_statement(&mut self, test: &Expr, body: &[Stmt], rest: &[ast::ElifElseClause]) {
        let rest = if self.outside && self.known(test).as_deref() == Some("TYPE_CHECKING") { &[] } else { rest };
        self.condition(test);
        let (yes, no) = self.narrowings(test);
        let before = self.ver.clone();
        let mut ways = vec![];
        self.narrow(yes);
        self.block(body);
        if !ends(body) {
            ways.push(std::mem::take(&mut self.ver));
        }
        self.ver = before.clone();
        self.narrow(no);
        match rest.split_first() {
            Some((c, more)) => match &c.test {
                Some(t) => {
                    self.if_statement(t, &c.body, more);
                    if !(ends(&c.body)
                        && !more.is_empty()
                        && more.iter().all(|c| ends(&c.body))
                        && more.last().is_some_and(|c| c.test.is_none()))
                    {
                        ways.push(std::mem::take(&mut self.ver));
                    }
                }
                None => {
                    self.block(&c.body);
                    if !ends(&c.body) {
                        ways.push(std::mem::take(&mut self.ver));
                    }
                }
            },
            None => ways.push(std::mem::take(&mut self.ver)),
        }
        self.merge(&before, ways);
    }

    /// Reads a condition; each part of `a and b` knows what the parts before it say.
    fn condition(&mut self, test: &Expr) {
        let Expr::BoolOp(b) = test else {
            return self.visit_expr(test);
        };
        let before = self.ver.clone();
        for v in &b.values {
            self.condition(v);
            let (y, n) = self.narrowings(v);
            self.narrow(if b.op == ast::BoolOp::And { y } else { n });
        }
        self.ver = before;
    }

    /// A loop body sees what the round before it left behind.
    fn loop_body(&mut self, body: &[Stmt], first: impl FnOnce(&mut Self)) {
        let mut b = Binder::default();
        body.iter().for_each(|s| b.visit_stmt(s));
        for a in &b.attrs {
            let (part, last) = (format!(".{a}."), format!(".{a}"));
            let syms = &self.path_syms;
            self.ver.retain(|s, _| !syms.get(s).is_some_and(|p| p.contains(&part) || p.ends_with(&last) || *a == "[" && p.contains('[')));
        }
        let before = self.ver.clone();
        let mut open = vec![];
        for n in b.names {
            if let Some((s, true)) = self.find(n) {
                self.forget(&format!("{s}."));
            }
            let Some((s, true)) = self.find(n) else {
                continue;
            };
            if !self.is_local(s) || open.iter().any(|(k, _)| *k == s) {
                continue;
            }
            let Some(old) = self.ver.get(&s).copied() else {
                continue;
            };
            let name = self.f.syms[s as usize].name.clone();
            let v = self.new_sym(&name, SymSrc::Init(UNKNOWN));
            self.ver.insert(s, v);
            open.push((s, (v, old)));
        }
        first(self);
        self.block(body);
        for (s, (v, old)) in open {
            let end = self.ver.get(&s).copied().unwrap_or(old);
            let es = [old, end].iter().map(|s| self.ex(Ex::Sym(*s))).collect();
            let e = if end == v { self.ex(Ex::Sym(old)) } else { self.one_of(es) };
            self.f.syms[v as usize].src = SymSrc::Init(e);
        }
        let after = std::mem::take(&mut self.ver);
        self.merge(&before, vec![before.clone(), after]);
    }

    fn pattern(&mut self, p: &Pattern, subject: ExId) {
        let bind = |x: &mut Self, n: &ast::Identifier, v: ExId| {
            if let Some((s, _)) = x.find(n.as_str()) {
                x.assign(s, v);
            }
        };
        match p {
            Pattern::MatchValue(v) => self.visit_expr(&v.value),
            Pattern::MatchSequence(s) => {
                for (i, p) in s.patterns.iter().enumerate() {
                    let v = self.ex(Ex::Item(subject, i as i32));
                    self.pattern(p, v);
                }
            }
            Pattern::MatchMapping(m) => {
                let v = self.ex(Ex::Index(subject));
                for i in &m.items {
                    if let ast::MappingPatternItem::KeyPatternPair { key, pattern, .. } = i {
                        self.visit_expr(key);
                        self.pattern(pattern, v);
                    }
                }
            }
            Pattern::MatchClass(c) => {
                let v = self.class_pattern(c);
                self.visit_expr(&c.cls);
                for i in &c.arguments.items {
                    match i {
                        ast::PatternOrKeyword::Keyword(k) => {
                            let m = self.ex(Ex::Member(v, nm(k.attr.as_str())));
                            self.push_ref(Target::Ex(m), RefKind::Use, k.attr.range.start().to_u32());
                            self.pattern(&k.pattern, m);
                        }
                        ast::PatternOrKeyword::Pattern(p) => self.pattern(p, UNKNOWN),
                    }
                }
            }
            Pattern::MatchAs(a) => {
                let v = match a.pattern.as_deref() {
                    Some(Pattern::MatchClass(c)) => self.class_pattern(c),
                    _ => subject,
                };
                if let Some(p) = &a.pattern {
                    self.pattern(p, subject);
                }
                if let Some(n) = &a.name {
                    bind(self, n, v);
                }
            }
            Pattern::MatchOr(o) => o.patterns.iter().for_each(|p| self.pattern(p, subject)),
            Pattern::MatchSingleton(_) | Pattern::MatchStar(_) => {}
        }
    }

    fn class_pattern(&mut self, c: &ast::PatternMatchClass) -> ExId {
        let t = self.lower_ty(&c.cls);
        self.ex(Ex::As(t))
    }

    fn passed(&mut self, c: &ast::ExprCall) {
        let pos = match &*c.func {
            Expr::Name(n) => n.range.start().to_u32(),
            Expr::Attribute(a) => a.attr.range.start().to_u32(),
            _ => return,
        };
        let (args, keys) = (&c.arguments.args, &c.arguments.keywords);
        self.f.passed.insert(
            pos,
            Passed {
                by_place: args.iter().filter(|a| !a.is_starred_expr()).count() as u32,
                by_name: keys.iter().filter_map(|k| Some((k.arg.as_ref()?.as_str().into(), self.line(k.range.start().to_u32())))).collect(),
                said: args
                    .iter()
                    .filter(|a| !a.is_starred_expr())
                    .map(written)
                    .chain(keys.iter().filter(|k| k.arg.is_some()).map(|k| written(&k.value)))
                    .collect(),
                star: args.iter().any(|a| a.is_starred_expr()),
                stars: keys.iter().any(|k| k.arg.is_none()),
            },
        );
        self.f.moves_path |= match &*c.func {
            Expr::Name(f) => f.id.contains("sys_path") || f.id.contains("syspath"),
            Expr::Attribute(a) => {
                let on_path = matches!(&*a.value, Expr::Attribute(p) if p.attr.as_str() == "path" && matches!(&*p.value, Expr::Name(s) if s.id == "sys"));
                on_path || a.attr.contains("sys_path") || a.attr.contains("syspath")
            }
            _ => false,
        };
        // Attributes that come and go while it runs.
        let Expr::Name(f) = &*c.func else {
            if let Expr::Attribute(a) = &*c.func
                && a.attr.as_str() == "__setattr__"
            {
                c.arguments.args.first().iter().for_each(|x| self.open_up(x));
                if let Some(Expr::StringLiteral(s)) = args.get(1) {
                    self.f.stored.push(nm(s.value.to_str()));
                }
            }
            return;
        };
        match (f.id.as_str(), args.first()) {
            ("hasattr" | "getattr" | "setattr" | "delattr", Some(x)) => match args.get(1) {
                Some(Expr::StringLiteral(s)) => self.f.stored.push(nm(s.value.to_str())),
                _ if f.id.as_str() == "setattr" => {
                    self.f.dynamic = true;
                    self.open_up(x)
                }
                _ => {}
            },
            ("vars", Some(x)) => self.open_up(x),
            ("type", Some(_)) => self.makes_classes |= args.len() == 3,
            ("globals", None) => self.f.open = true,
            _ => {}
        }
    }

    /// `self` gets attributes nobody can list.
    fn open_up(&mut self, x: &Expr) {
        let v = self.lower(x);
        if let Ex::This(ThisCtx::Inst(c) | ThisCtx::Static(c)) = self.f.exs[v as usize] {
            self.f.classes.entry(c).or_default().open = true;
        }
    }

    fn mark(&mut self, e: &Expr, k: RefKind) {
        let r = e.range();
        self.roles.insert((r.start().to_u32(), r.end().to_u32()), k);
    }

    fn role(&self, e: &Expr) -> RefKind {
        if self.in_type {
            return RefKind::Type;
        }
        let r = e.range();
        self.roles.get(&(r.start().to_u32(), r.end().to_u32())).copied().unwrap_or(RefKind::Use)
    }

    /// Reads a comprehension or lambda inside the scope `lower` made for it.
    fn inside(&mut self, e: &Expr, f: impl FnOnce(&mut Self)) {
        self.lower(e);
        let Some(s) = self.kept.get(&e.range()).cloned() else {
            return;
        };
        self.scopes.push(s);
        f(self);
        self.scopes.pop();
    }

    fn finish(mut self) -> FileFacts {
        let vals = std::mem::take(&mut self.vals);
        for (s, es) in vals {
            let v = self.one_of(es);
            let sym = &self.f.syms[s as usize];
            for d in sym.defs.clone() {
                let def = &mut self.f.defs[d as usize];
                if def.kind == Kind::Variable {
                    def.init = Some(v);
                }
            }
            if matches!(self.f.syms[s as usize].src, SymSrc::None) {
                self.f.syms[s as usize].src = SymSrc::Init(v);
            }
        }
        for ((shape, i), es) in std::mem::take(&mut self.given) {
            let v = self.one_of(es);
            self.f.shapes[shape as usize].members[i].ex = Some(v);
            if let Some(d) = self.f.shapes[shape as usize].members[i].def {
                self.f.defs[d as usize].init = Some(v);
            }
        }
        let syms = &self.f.syms;
        let exs = &self.f.exs;
        self.f.refs.retain(|r| match r.target {
            Target::Ex(e) => match exs[e as usize] {
                Ex::Sym(s) => {
                    let s = &syms[s as usize];
                    !s.defs.is_empty() || matches!(s.src, SymSrc::Import(..))
                }
                Ex::This(_) | Ex::Module(_) => false,
                _ => true,
            },
            _ => true,
        });
        let top = self.scopes.pop().expect("module scope");
        let mut names: Vec<_> = top.names.into_iter().collect();
        names.sort_unstable_by_key(|n| n.1);
        self.f.listed = self.listed.take().filter(|_| !self.unlisted);
        self.f.exports = names.into_iter().map(|(n, s)| (n, Export::Sym(s))).collect();
        self.f
    }
}

impl<'a> Visitor<'a> for P<'_> {
    fn visit_stmt(&mut self, s: &'a Stmt) {
        match s {
            Stmt::FunctionDef(f) => self.function(f),
            Stmt::ClassDef(c) => self.class_def(c),
            Stmt::Assign(a) => {
                // `sys.modules[__name__] = other`
                self.f.open |= a.targets.iter().any(|t| {
                    matches!(t, Expr::Subscript(s) if matches!(&*s.slice, Expr::Name(n) if n.id.as_str() == "__name__")
                        && self.origin_of(&s.value).is_some_and(|(m, n)| m == "sys" && n == "modules"))
                });
                if a.targets.iter().any(is_all) {
                    self.list_names(&a.value);
                }
                self.assignment(a)
            }
            Stmt::AnnAssign(a) => {
                if is_all(&a.target)
                    && let Some(v) = &a.value
                {
                    self.list_names(v);
                }
                self.annotated(a)
            }
            Stmt::AugAssign(a) => {
                self.visit_expr(&a.value);
                if is_all(&a.target) {
                    self.list_names(&a.value);
                }
                match &*a.target {
                    Expr::Name(n) => {
                        // Reads what it changes; the kind of value stays.
                        if let Some((s, _)) = self.find(n.id.as_str())
                            && !self.f.syms[s as usize].defs.is_empty()
                        {
                            let e = self.ex(Ex::Sym(s));
                            self.push_ref(Target::Ex(e), RefKind::Use, n.range.start().to_u32());
                        }
                    }
                    t => self.visit_expr(t),
                }
            }
            Stmt::Return(r) => {
                if let Some(v) = &r.value {
                    let e = self.lower(v);
                    if let Some(&fx) = self.funcs.last()
                        && !self.f.funcs[fx as usize].is_gen
                    {
                        self.f.funcs[fx as usize].rets.push(e);
                    }
                    self.visit_expr(v);
                }
            }
            Stmt::Import(i) => self.import(i),
            Stmt::ImportFrom(i) => self.import_from(i),
            Stmt::If(i) => self.if_statement(&i.test, &i.body, &i.elif_else_clauses),
            Stmt::Assert(a) => {
                self.condition(&a.test);
                a.msg.iter().for_each(|m| self.visit_expr(m));
                let (yes, _) = self.narrowings(&a.test);
                self.narrow(yes);
            }
            Stmt::For(f) => {
                self.visit_expr(&f.iter);
                let it = self.lower(&f.iter);
                let v = self.ex(if f.is_async { Ex::LateIter(it) } else { Ex::Iter(it) });
                self.loop_body(&f.body, |x| {
                    x.store(&f.target, v, f.target.range());
                });
                self.block(&f.orelse);
            }
            Stmt::While(w) => {
                let (yes, _) = self.narrowings(&w.test);
                self.loop_body(&w.body, |x| {
                    x.condition(&w.test);
                    x.narrow(yes);
                });
                self.block(&w.orelse);
            }
            Stmt::With(w) => {
                for i in &w.items {
                    self.visit_expr(&i.context_expr);
                    if let Some(t) = &i.optional_vars {
                        let e = self.lower(&i.context_expr);
                        let v = self.ex(Ex::Enter(e, w.is_async));
                        self.store(t, v, t.range());
                    }
                }
                self.block(&w.body);
            }
            Stmt::Try(t) => {
                self.excuse(t);
                let before = self.ver.clone();
                self.block(&t.body);
                self.block(&t.orelse);
                let mut ways = vec![];
                let tried = std::mem::take(&mut self.ver);
                // A handler may start after any of the assignments above.
                self.merge(&before, vec![before.clone(), tried.clone()]);
                let start = std::mem::take(&mut self.ver);
                if !ends(&t.body) && !ends(&t.orelse) {
                    ways.push(tried);
                }
                for h in &t.handlers {
                    let ast::ExceptHandler::ExceptHandler(h) = h;
                    self.ver = start.clone();
                    if let Some(ty) = &h.type_ {
                        self.visit_expr(ty);
                        if let Some(n) = &h.name {
                            let ts: Vec<TyId> = match &**ty {
                                Expr::Tuple(t) => t.elts.iter().map(|e| self.lower_ty(e)).collect(),
                                e => vec![self.lower_ty(e)],
                            };
                            let t = self.ty(Ty::Union(ts.into()));
                            let v = self.ex(Ex::As(t));
                            if let Some((s, _)) = self.find(n.as_str()) {
                                self.assign(s, v);
                            }
                        }
                    }
                    let handler = std::mem::replace(&mut self.handler, true);
                    self.block(&h.body);
                    self.handler = handler;
                    if !ends(&h.body) {
                        ways.push(std::mem::take(&mut self.ver));
                    }
                }
                self.merge(&start, ways);
                self.block(&t.finalbody);
            }
            Stmt::Match(m) => {
                self.visit_expr(&m.subject);
                let v = self.lower(&m.subject);
                let before = self.ver.clone();
                let mut ways = vec![before.clone()];
                for c in &m.cases {
                    self.ver = before.clone();
                    self.pattern(&c.pattern, v);
                    if let Pattern::MatchClass(p) = &c.pattern
                        && let Expr::Name(n) = &*m.subject
                        && let Some((s, true)) = self.find(n.id.as_str())
                    {
                        let t = self.lower_ty(&p.cls);
                        self.narrow(vec![(s, t)]);
                    }
                    c.guard.iter().for_each(|g| self.condition(g));
                    self.block(&c.body);
                    if !ends(&c.body) {
                        ways.push(std::mem::take(&mut self.ver));
                    }
                }
                self.merge(&before, ways);
            }
            Stmt::TypeAlias(t) => {
                if let Expr::Name(n) = &*t.name {
                    let s = self.bind(n.id.as_str());
                    let ty = self.lower_ty(&t.value);
                    let d = self.new_def(n.id.as_str(), Kind::Type, n.range.start().to_u32(), t.range, Some(s));
                    self.f.defs[d as usize].ty = Some(ty);
                }
                self.annotation(&t.value);
            }
            _ => visitor::walk_stmt(self, s),
        }
    }

    fn visit_expr(&mut self, e: &'a Expr) {
        // `"a" in x.__dict__` and `x.__dict__.items()` add nothing to `x`.
        let read = match e {
            Expr::Compare(c) => c.comparators().first(),
            Expr::Subscript(s) if s.ctx == ExprContext::Load => Some(&*s.value),
            Expr::Attribute(a) if matches!(a.attr.as_str(), "get" | "items" | "keys" | "values" | "copy") => Some(&*a.value),
            _ => None,
        };
        if let Some(Expr::Attribute(a)) = read
            && a.attr.as_str() == "__dict__"
        {
            self.only_read = Some(a.range.start().to_u32());
        }
        match e {
            Expr::Name(n) => {
                if n.ctx == ExprContext::Load || n.ctx == ExprContext::Del {
                    let v = self.lower(e);
                    let k = self.role(e);
                    self.push_ref(Target::Ex(v), k, n.range.start().to_u32());
                }
            }
            Expr::Attribute(a) => {
                // `__all__.extend(..)`
                self.unlisted |= is_all(&a.value);
                if a.attr.as_str() == "__dict__" && self.only_read != Some(a.range.start().to_u32()) {
                    self.open_up(&a.value);
                }
                let mut v = self.lower(e);
                if matches!(self.f.exs[v as usize], Ex::Sym(_)) {
                    v = self.attribute(a);
                }
                let k = self.role(e);
                self.push_ref(Target::Ex(v), k, a.attr.range.start().to_u32());
                self.visit_expr(&a.value);
            }
            Expr::Call(c) => {
                self.lower(e);
                if !self.in_type {
                    self.mark(&c.func, RefKind::Call);
                    self.passed(c);
                }
                self.visit_expr(&c.func);
                for a in &c.arguments.args {
                    self.visit_expr(a);
                }
                let f = self.lower(&c.func);
                let query = matches!(&*c.func, Expr::Attribute(a) if asks(a.attr.as_str()));
                for k in &c.arguments.keywords {
                    if let Some(n) = &k.arg {
                        // `filter(status__in=..)` asks about `status`.
                        let field =
                            n.as_str().split_once("__").map_or(n.as_str(), |(f, _)| if query && !f.is_empty() { f } else { n.as_str() });
                        self.push_ref(Target::Prop(f, nm(field)), RefKind::Key, n.range.start().to_u32());
                    }
                    self.visit_expr(&k.value);
                }
                // `order_by("-created")`
                if matches!(&*c.func, Expr::Attribute(a) if lists_fields(a.attr.as_str())) {
                    for a in &c.arguments.args {
                        let Expr::StringLiteral(s) = a else { continue };
                        let at = s.range.start().to_u32();
                        // Only where the text stands as it is written.
                        let sign = s.value.to_str().starts_with(['-', '+']) as usize;
                        let field = s.value.to_str()[sign..].split("__").next().unwrap_or("");
                        let quote = self.text[at as usize..].find(['"', '\'']).map_or(0, |q| q + 1);
                        if !field.is_empty() && self.text[at as usize + quote + sign..].starts_with(field) {
                            self.push_ref(Target::Prop(f, nm(field)), RefKind::Key, at + (quote + sign) as u32);
                        }
                    }
                }
                // `ForeignKey("api.Check")`
                let v = self.lower(e);
                if let Ex::Call(_, args, _) = &self.f.exs[v as usize]
                    && let Some(&to) = args.first()
                    && let Ex::Called(..) = self.f.exs[to as usize]
                {
                    let named = c.arguments.keywords.iter().find(|k| k.arg.as_ref().is_some_and(|a| a.as_str() == "to")).map(|k| &k.value);
                    if let Some(Expr::StringLiteral(s)) = c.arguments.args.first().or(named) {
                        self.push_named(to, s);
                    }
                }
                if let Some((_, s)) = self.model_named(c)
                    && let Ex::Known(to, _) = self.f.exs[v as usize]
                {
                    self.push_named(to, s);
                }
                // `cast("Item", x)`, `usefixtures("db")`
                if let Some((m, n)) = self.origin_of(&c.func)
                    && (m == "typing" && n == "cast")
                    && let Some(t @ Expr::StringLiteral(_)) = c.arguments.args.first()
                {
                    self.annotation(t);
                }
                if let Expr::Attribute(a) = &*c.func
                    && a.attr.as_str() == "usefixtures"
                {
                    for a in &c.arguments.args {
                        if let Expr::StringLiteral(s) = a {
                            let v = self.ex(Ex::Fixture(nm(s.value.to_str())));
                            self.push_ref(Target::Ex(v), RefKind::Use, s.range.start().to_u32() + 1);
                        }
                    }
                }
            }
            Expr::Subscript(s) if self.in_type => {
                self.visit_expr(&s.value);
                match self.known(&s.value).as_deref() {
                    Some("Literal") => {}
                    Some("Annotated") => {
                        if let Expr::Tuple(t) = &*s.slice {
                            for (i, e) in t.elts.iter().enumerate() {
                                self.in_type = i == 0;
                                self.visit_expr(e);
                            }
                            self.in_type = true;
                        }
                    }
                    _ => self.visit_expr(&s.slice),
                }
            }
            Expr::StringLiteral(s) if self.in_type => self.quoted(s, |x, e| {
                // The parsed text lives only as long as this call.
                x.visit_expr(e)
            }),
            Expr::BoolOp(_) => self.condition(e),

            Expr::If(i) => {
                self.condition(&i.test);
                let (yes, no) = self.narrowings(&i.test);
                let before = self.ver.clone();
                self.narrow(yes);
                self.visit_expr(&i.body);
                self.ver = before.clone();
                self.narrow(no);
                self.visit_expr(&i.orelse);
                self.ver = before;
            }
            Expr::Named(n) => {
                self.visit_expr(&n.value);
                let v = self.lower(&n.value);
                self.store(&n.target, v, n.range);
            }
            Expr::Yield(y) => {
                if let Some(v) = &y.value {
                    let e = self.lower(v);
                    if let Some(&fx) = self.funcs.last() {
                        self.f.funcs[fx as usize].rets.push(e);
                    }
                    self.visit_expr(v);
                }
            }
            Expr::YieldFrom(y) => {
                let v = self.lower(&y.value);
                let v = self.ex(Ex::Iter(v));
                if let Some(&fx) = self.funcs.last() {
                    self.f.funcs[fx as usize].rets.push(v);
                }
                self.visit_expr(&y.value);
            }
            Expr::ListComp(ast::ExprListComp { elt, generators, .. })
            | Expr::SetComp(ast::ExprSetComp { elt, generators, .. })
            | Expr::Generator(ast::ExprGenerator { elt, generators, .. }) => {
                generators.first().iter().for_each(|g| self.visit_expr(&g.iter));
                self.inside(e, |x| {
                    x.generators(generators);
                    x.visit_expr(elt);
                })
            }
            Expr::DictComp(c) => {
                c.generators.first().iter().for_each(|g| self.visit_expr(&g.iter));
                self.inside(e, |x| {
                    x.generators(&c.generators);
                    c.key.iter().for_each(|k| x.visit_expr(k));
                    x.visit_expr(&c.value);
                })
            }
            Expr::Lambda(l) => {
                for p in l.parameters.iter().flat_map(|p| p.iter_non_variadic_params()) {
                    p.default.iter().for_each(|d| self.visit_expr(d));
                }
                self.inside(e, |x| x.visit_expr(&l.body));
            }
            _ => visitor::walk_expr(self, e),
        }
    }
}

/// Django: does this method of a query take fields by name?
fn asks(method: &str) -> bool {
    let method = method.strip_prefix('a').unwrap_or(method);
    matches!(method, "filter" | "exclude" | "get" | "create" | "update" | "get_or_create" | "update_or_create")
}

/// Django: does it take them as texts?
fn lists_fields(method: &str) -> bool {
    matches!(method, "order_by" | "values" | "values_list" | "only" | "defer" | "select_related" | "prefetch_related")
}

fn is_all(e: &Expr) -> bool {
    matches!(e, Expr::Name(n) if n.id.as_str() == "__all__")
}

impl P<'_> {
    /// `__all__ = ["a", "b"]`
    fn list_names(&mut self, v: &Expr) {
        let es = match v {
            Expr::List(l) => &l.elts,
            Expr::Tuple(t) => &t.elts,
            _ => {
                self.unlisted = true;
                return;
            }
        };
        for e in es {
            match e {
                Expr::StringLiteral(s) => self.listed.get_or_insert_default().push(nm(s.value.to_str())),
                _ => self.unlisted = true,
            }
        }
    }

    fn generators(&mut self, gens: &[ast::Comprehension]) {
        for (i, g) in gens.iter().enumerate() {
            if i > 0 {
                self.visit_expr(&g.iter);
            }
            g.ifs.iter().for_each(|i| self.condition(i));
        }
    }
}
