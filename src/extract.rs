//! TypeScript / JavaScript source text -> [`FileFacts`].

use crate::facts::{Str, name as nm, *};
use oxc_allocator::{Allocator, Vec as ArenaVec};
use oxc_ast::ast::*;
use oxc_ast_visit::{Visit, walk};
use oxc_parser::{ParseOptions, Parser};
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::{scope::ScopeFlags, symbol::SymbolId};
use rustc_hash::{FxHashMap, FxHashSet};

/// `/// <reference path="fs.d.ts" />` in a comment.
fn wanted(comment: &str) -> Option<Str> {
    let c = comment.strip_prefix("///")?.trim_start().strip_prefix("<reference")?;
    let after = |k: &str| c.split_once(k)?.1.split(['"', '\'']).next();
    match after("path=\"") {
        Some(p) if p.starts_with('.') => Some(p.into()),
        Some(p) => Some(format!("./{p}").into()),
        None => after("types=\"").map(|t| format!("types:{t}").into()),
    }
}

/// Takes the `declare module "x" {..}` blocks out of a file that is no module itself.
fn split_modules(text: &str) -> (std::borrow::Cow<'_, str>, Vec<(&str, &str)>) {
    let mut out = vec![];
    if !text.contains("declare module ") || text.lines().any(|l| l.starts_with("import ") || l.starts_with("export ")) {
        return (text.into(), out);
    }
    let mut rest = String::new();
    let mut at = 0;
    let mut open: Option<(&str, usize)> = None;
    for l in text.split_inclusive('\n') {
        let end = at + l.len();
        match open {
            Some((name, from)) if l.starts_with('}') => {
                out.push((name, &text[from..at]));
                open = None;
            }
            Some(_) => {}
            None => {
                let name = l.strip_prefix("declare module ").and_then(|r| r.trim_end().strip_suffix('{'));
                match name.map(|n| n.trim().trim_matches(['"', '\''])) {
                    Some(n) if !n.contains('*') => open = Some((n, end)),
                    _ => rest.push_str(l),
                }
            }
        }
        at = end;
    }
    (rest.into(), out)
}

/// Only what other code can use of a `.d.ts` file outside the project.
pub fn declarations(path: &str, text: &str) -> FileFacts {
    let (rest, blocks) = split_modules(text);
    let mut f = usable(read(path, &rest, false));
    // Several blocks of one name are one module.
    let mut modules: Vec<(&str, String)> = vec![];
    for (name, body) in blocks {
        match modules.iter_mut().find(|m| m.0 == name) {
            Some(m) => m.1.push_str(body),
            None => modules.push((name, body.into())),
        }
    }
    f.modules = modules
        .into_iter()
        .map(|(name, body)| {
            // Only inside another module may this go without `declare`.
            let body = body.replace("\n    global {", "\n    declare global {");
            (name.into(), std::sync::Arc::new(usable(read(path, &body, true))))
        })
        .collect();
    f
}

fn usable(mut f: FileFacts) -> FileFacts {
    let mut specs: Vec<Str> = f.stars.clone();
    specs.extend(f.ambient.iter().filter_map(|(s, _)| s.clone()));
    let mut need = |s: &Str| {
        if !specs.contains(s) {
            specs.push(s.clone());
        }
    };
    let named = f.tys.iter().filter_map(|t| if let Ty::Sym(s, _) = t { Some(*s) } else { None });
    let used = f.exs.iter().filter_map(|e| if let Ex::Sym(s) = e { Some(*s) } else { None });
    let given = f.exports.iter().filter_map(|(_, e)| if let Export::Sym(s) = e { Some(*s) } else { None });
    for s in named.chain(used).chain(given) {
        if let SymSrc::Import(spec, _) = &f.syms[s as usize].src {
            need(spec);
        }
    }
    f.tys.iter().for_each(|t| {
        if let Ty::Module(s, _) = t {
            need(s)
        }
    });
    f.exs.iter().for_each(|e| {
        if let Ex::Module(s) = e {
            need(s)
        }
    });
    f.exports.iter().for_each(|(_, e)| {
        if let Export::From(s, _) | Export::Namespace(s) = e {
            need(s)
        }
    });
    f.idle = f.specs.iter().filter(|s| s.starts_with('.') && !specs.contains(s)).cloned().collect();
    f.specs = specs;
    f.refs = vec![];
    f.given = vec![];
    f.quiet = vec![];
    f.spec_refs = vec![];
    f
}

pub fn extract(path: &str, text: &str) -> FileFacts {
    if path.ends_with(".py") {
        return crate::python::extract(path, text);
    }
    if path.ends_with(".go") {
        return crate::golang::extract(path, text);
    }
    if crate::php::is_php(path) {
        return crate::php::read::read(path, text, false);
    }
    if crate::c::is_c(path) {
        return crate::c::read(path, text);
    }
    if path.ends_with(".rs") {
        return crate::rust::extract(path, text);
    }
    if let Some(lang) = crate::nom::Lang::of(path) {
        return lang.read(path, text);
    }
    if crate::plain::is_plain(path) {
        return crate::plain::read(path, text);
    }
    read(path, text, false)
}

/// `inner`: the text is what is inside `declare module "x" {..}`.
fn read(path: &str, text: &str, inner: bool) -> FileFacts {
    thread_local! {
        static SPARE: std::cell::RefCell<Allocator> = std::cell::RefCell::default();
    }
    // One file after the other in the same memory.
    let mut allocator = SPARE.with(|a| a.take());
    let facts = read_in(&allocator, path, text, inner);
    allocator.reset();
    SPARE.with(|a| a.replace(allocator));
    facts
}

fn read_in(allocator: &Allocator, path: &str, text: &str, inner: bool) -> FileFacts {
    let mut markup = crate::markup::read(path, text);
    let code = markup.as_mut().map(|m| std::mem::take(&mut m.code));
    let text = code.as_deref().unwrap_or(text);
    let mut st = markup.as_ref().map_or_else(|| SourceType::from_path(path).unwrap_or_else(|_| SourceType::tsx()), |m| m.kind);
    if st.is_javascript() {
        st = st.with_jsx(true);
    }
    let opts = ParseOptions { preserve_parens: false, allow_return_outside_function: markup.is_some(), ..ParseOptions::default() };
    let ret = Parser::new(allocator, text, st).with_options(opts).parse();
    let program = allocator_ref(allocator, ret.program);
    let is_module = markup.is_some()
        || ret.module_record.as_ref().is_some_and(|m| m.has_module_syntax)
        || program.body.iter().any(|s| s.is_module_declaration());
    // Two scripts of one component may import the same thing.
    let one = markup.as_ref().is_none_or(|m| m.scripts.len() < 2);
    let checked = !inner && one && ret.diagnostics.is_empty() && !path.ends_with(".d.ts");
    let sem = SemanticBuilder::new().with_check_syntax_error(checked).build(program);
    let twice = sem.diagnostics.iter().filter(|d| d.message.contains("already been declared")).map(|d| {
        let at = d.labels.iter().map(|l| l.offset()).max().unwrap_or(0) as u32;
        (crate::python::line_at(text, at), d.message.replacen("Identifier ", "", 1))
    });
    let twice: Vec<_> = twice.collect();
    let scoping = sem.semantic.scoping();

    let mut x = X {
        text,
        lines: line_starts(text),
        sc: scoping,
        f: FileFacts {
            parse_errors: ret.diagnostics.len() as u32,
            first_error: ret.diagnostics.first().map(|d| {
                let at = d.labels.iter().map(|l| l.offset()).min().unwrap_or(0) as u32;
                (crate::python::line_at(text, at), d.message.as_ref().into())
            }),
            twice,
            uneven: vec![],
            panicked: program.is_empty() && !ret.diagnostics.is_empty(),
            syms: scoping
                .symbol_ids()
                .map(|s| Sym { name: scoping.symbol_name(s).into(), src: SymSrc::None, defs: vec![], sorted: false })
                .collect(),
            ..Default::default()
        },
        ex_memo: FxHashMap::default(),
        known: vec![],
        alias: FxHashMap::default(),
        compared: vec![],
        cases: vec![],
        shared: Shared::default(),
        fn_memo: FxHashMap::default(),
        shape_memo: FxHashMap::default(),
        class_memo: FxHashMap::default(),
        kind_at: FxHashMap::default(),
        argc_at: FxHashMap::default(),
        privates: vec![],
        is_test: is_test_path(path),
        is_dts: [".d.ts", ".d.mts", ".d.cts"].iter().any(|e| path.ends_with(e)),
        in_typeof: false,
        typed: st.is_typescript(),
        docs: vec![],
        filled: vec![],
        typedefs: vec![],
        var_fn: None,
        cur: None,
        this: ThisCtx::None,
        fns: vec![],
        exported: false,
        depth: 0,
        space: None,
        has_jsx: false,
        markup: None,
        view: None,
        declared: vec![],
        declared_fns: vec![],
    };
    x.f.exs.push(Ex::Unknown);
    x.f.exs.push(Ex::Prim);
    x.f.exs.push(Ex::Num);
    x.f.exs.push(Ex::Nil);
    x.f.exs.push(Ex::Sum);
    x.f.tys.push(Ty::Unknown);
    x.f.tys.push(Ty::Prim);
    for c in &program.comments {
        let t = &text[c.span.start as usize..c.span.end as usize];
        if t.contains("@ts-expect-error") || t.contains("@ts-ignore") {
            // It speaks about the next line of code, past other comments.
            let l = x.line(c.span.end) + 1;
            let below = text.lines().skip(l as usize - 1).take_while(|l| l.trim().is_empty() || l.trim_start().starts_with("//")).count();
            let l = l + below as u32;
            x.f.excused.push(l);
        }
        x.f.quiet.push((c.span.start, c.span.end));
        x.f.unchecked |= t.contains("@ts-nocheck");
        // A service worker has other globals, of which packages declare a part each.
        x.f.unchecked |= t.contains("reference lib=") && t.to_ascii_lowercase().contains("webworker");
        x.f.wants.extend(wanted(t));
        if let Some((_, s)) = t.split_once("@jsxImportSource ") {
            x.f.jsx = s.split_whitespace().next().map(Into::into);
        }
    }
    x.f.is_module = is_module;
    if !x.typed {
        let says = |t: &str| t.starts_with("/**") && ["@param", "@type", "@return"].iter().any(|w| t.contains(w));
        let all = program.comments.iter().map(|c| (c.span.start, c.span.end));
        x.typedefs = all
            .clone()
            .filter(|c| ["@typedef", "@callback", "@template"].iter().any(|w| text[c.0 as usize..c.1 as usize].contains(w)))
            .collect();
        x.docs = all.filter(|c| says(&text[c.0 as usize..c.1 as usize])).collect();
    }
    match markup {
        Some(m) => x.component(path, m, program),
        None => x.visit_program(program),
    }
    for s in std::mem::take(&mut x.filled) {
        if let SymSrc::Init(e) = x.f.syms[s as usize].src
            && let Ex::Obj(shape) = x.f.exs[e as usize]
        {
            x.f.shapes[shape as usize].open = true;
        }
    }
    if inner {
        // Everything in there can be imported, said or not, unless `export = x` says what.
        let whole = nm("module.exports");
        if !x.f.exports.iter().any(|(n, _)| *n == whole) {
            for (n, d) in x.block_defs(&program.body, true) {
                if !x.f.exports.iter().any(|(e, _)| *e == n)
                    && let Some(s) = x.f.syms.iter().position(|s| s.defs.contains(&d))
                {
                    x.f.exports.push((n, Export::Sym(s as u32)));
                }
            }
            for s in 0..x.f.syms.len() {
                let n = nm(&x.f.syms[s].name);
                if matches!(x.f.syms[s].src, SymSrc::Import(..)) && !x.f.exports.iter().any(|(e, _)| *e == n) {
                    x.f.exports.push((n, Export::Sym(s as u32)));
                }
            }
        }
    } else if is_module && [".d.ts", ".d.mts", ".d.cts"].iter().any(|e| path.ends_with(e)) && !program.body.iter().any(chooses) {
        for (n, d) in x.block_defs(&program.body, true) {
            if !x.f.exports.iter().any(|(e, _)| *e == n)
                && let Some(s) = x.f.syms.iter().position(|s| s.defs.contains(&d))
            {
                x.f.exports.push((n, Export::Sym(s as u32)));
            }
        }
    } else if path.ends_with(".d.ts") && !is_module && !program.body.iter().any(|s| s.is_module_declaration()) {
        for (_, d) in x.block_defs(&program.body, true) {
            x.f.ambient.push((None, d));
        }
    }
    if !x.has_jsx {
        x.f.jsx = None;
    } else if x.f.jsx.is_none() {
        x.f.jsx = Some("".into());
    }
    x.finish()
}

/// `export {}` and the like. A declaration file without any exports all it declares.
fn chooses(s: &Statement) -> bool {
    matches!(
        s,
        Statement::ExportNamedDeclaration(_)
            | Statement::ExportFromDeclaration(_)
            | Statement::ExportAllDeclaration(_)
            | Statement::ExportDefaultDeclaration(_)
            | Statement::TSExportAssignment(_)
    )
}

fn allocator_ref<'a>(a: &'a Allocator, p: Program<'a>) -> &'a Program<'a> {
    a.alloc(p)
}

fn line_starts(text: &str) -> Vec<u32> {
    let mut v = vec![0u32];
    v.extend(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i as u32 + 1));
    v
}

const EX_UNKNOWN: ExId = 0;
const EX_PRIM: ExId = 1;
const EX_NUM: ExId = 2;
const EX_NIL: ExId = 3;
const EX_SUM: ExId = 4;
const TY_UNKNOWN: TyId = 0;
const TY_PRIM: TyId = 1;

struct X<'s> {
    text: &'s str,
    lines: Vec<u32>,
    sc: &'s Scoping,
    f: FileFacts,
    ex_memo: FxHashMap<(u32, u32), ExId>,
    /// Names a check has just said the class of, and that class.
    known: Vec<(SymIx, Fact)>,
    /// `const { kind } = x`, `const kind = x.kind`: to ask that is to ask `x`.
    alias: FxHashMap<SymIx, (SymIx, Name)>,
    /// Names whose members were compared, in the order of the text.
    compared: Vec<SymIx>,
    /// What each `case` still to be read says of the name in its `switch`, last first.
    cases: Vec<Vec<(SymIx, Cond)>>,
    shared: Shared,
    fn_memo: FxHashMap<u32, FnIx>,
    shape_memo: FxHashMap<u32, ShapeIx>,
    class_memo: FxHashMap<u32, DefIx>,
    /// Role of the expression starting/ending at a span, set by its parent.
    kind_at: FxHashMap<(u32, u32), RefKind>,
    /// Argument count of the call whose callee's name is at a position.
    argc_at: FxHashMap<u32, u8>,
    /// Private names of the classes around.
    privates: Vec<FxHashSet<Name>>,
    is_test: bool,
    /// Nothing in here has to say `declare`.
    is_dts: bool,
    /// Inside `typeof a.b`, where dots are member access.
    in_typeof: bool,
    /// TypeScript: classes declare their members.
    typed: bool,
    /// Plain JavaScript: where comments with types in them start and end.
    docs: Vec<(u32, u32)>,
    /// Plain JavaScript: variables that are given members by names only known when the code runs.
    filled: Vec<SymIx>,
    /// Those that give a type a name.
    typedefs: Vec<(u32, u32)>,
    /// `const Old = function () {}`: the definition and where its function starts.
    var_fn: Option<(DefIx, u32)>,
    cur: Option<DefIx>,
    this: ThisCtx,
    fns: Vec<FnIx>,
    exported: bool,
    /// Function/class/block nesting: 0 is module level.
    depth: u32,
    /// Depth of what is directly in the namespace being read.
    space: Option<u32>,
    has_jsx: bool,
    markup: Option<crate::markup::Markup>,
    /// Vue: where markup finds a name the script does not declare: props, or an object's `methods`.
    view: Option<ExId>,
    /// Vue: objects that name props by what they accept: `{ size: Number }`.
    declared: Vec<ShapeIx>,
    /// Function declarations: which one, its line, is it exported?
    declared_fns: Vec<(DefIx, u32, bool)>,
}

/// What is known of a name for a while.
enum Fact {
    /// It was made by this class.
    Made(ExId),
    /// This holds of its members, or does not.
    Held(Cond, bool),
}

impl<'s> X<'s> {
    /// The comment that speaks of what starts at `pos`: between the two there is only
    /// the head of a declaration, `export const load = async`.
    fn doc(&self, pos: u32) -> Option<&'s str> {
        let (from, to) = *self.docs[..self.docs.partition_point(|d| d.1 <= pos)].last()?;
        let between = self.text.get(to as usize..pos as usize).filter(|b| b.len() < 300)?;
        let head =
            |c: char| c.is_alphanumeric() || c.is_whitespace() || matches!(c, '_' | '$' | '=' | '.' | ':' | '*' | '#' | '"' | '\'' | '-');
        between.chars().all(head).then(|| &self.text[from as usize..to as usize])
    }

    /// The type a comment says, if all of it is understood.
    fn said(&mut self, t: &str) -> Option<TyId> {
        Some(self.doc_ty(&crate::jsdoc::parse(t), 0)).filter(|t| *t != TY_UNKNOWN)
    }

    fn doc_ty(&mut self, t: &crate::jsdoc::Doc, depth: u32) -> TyId {
        use crate::jsdoc::Doc;
        let many = |x: &mut Self, v: &[Doc]| -> Box<[TyId]> { v.iter().map(|t| x.doc_ty(t, depth)).collect() };
        match t {
            Doc::Unknown => TY_UNKNOWN,
            Doc::Prim => TY_PRIM,
            Doc::Str => self.ty(Ty::Str),
            Doc::List(t) => {
                let t = self.doc_ty(t, depth);
                self.ty(Ty::Array(t))
            }
            Doc::Any(v) => {
                let v = many(self, v);
                if v.contains(&TY_UNKNOWN) { TY_UNKNOWN } else { self.ty(Ty::Union(v)) }
            }
            Doc::Import(from, name) => {
                let s = self.spec(from);
                self.ty(Ty::Module(s, name.map(nm)))
            }
            Doc::Name(n, args) => {
                // `@typedef {import("./cart").Cart} Cart`, or a type written out, which is not read.
                let here = self.docs_all().find_map(|c| {
                    let made = |tag| crate::jsdoc::tagged(c, tag).find(|(_, r)| crate::jsdoc::named(r) == Some(n)).map(|(t, _)| t);
                    made("@typedef").or_else(|| {
                        (c.contains("@callback") || c.contains("@template") || c.contains("@typedef")).then_some("*").filter(|_| {
                            c.split(['@', '\n']).any(|l| {
                                ["callback ", "template ", "typedef "].iter().any(|w| {
                                    l.strip_prefix(w)
                                        .is_some_and(|l| l.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).any(|w| w == *n))
                                })
                            })
                        })
                    })
                });
                if let Some(t) = here {
                    return if depth > 3 { TY_UNKNOWN } else { self.doc_ty(&crate::jsdoc::parse(t), depth + 1) };
                }
                let args = many(self, args);
                match self.sc.get_root_binding((*n).into()) {
                    Some(s) => self.ty(Ty::Sym(s.index() as u32, args)),
                    None => self.ty(Ty::Global(nm(n), args)),
                }
            }
        }
    }

    /// Every comment that may name a type.
    fn docs_all(&self) -> impl Iterator<Item = &'s str> + use<'s, '_> {
        self.typedefs.iter().map(|(a, b)| &self.text[*a as usize..*b as usize])
    }

    /// `/** @type {Cart} */`
    fn doc_type(&mut self, pos: u32) -> Option<TyId> {
        let doc = self.doc(pos)?;
        let (t, _) = crate::jsdoc::tagged(doc, "@type").next()?;
        self.said(t)
    }

    /// `@returns {Cart}`
    fn doc_ret(&mut self, pos: u32) -> Option<TyId> {
        let doc = self.doc(pos)?;
        let (t, _) = crate::jsdoc::tagged(doc, "@returns").chain(crate::jsdoc::tagged(doc, "@return")).next()?;
        self.said(t)
    }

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

    /// Values whose type a condition narrows: `isFoo(x)`, `x instanceof Foo`, `"a" in x`.
    fn guards(&mut self, e: &Expression) {
        match strip(e) {
            Expression::LogicalExpression(l) => {
                self.guards(&l.left);
                self.guards(&l.right);
            }
            Expression::UnaryExpression(u) => self.guards(&u.argument),
            Expression::AwaitExpression(u) => self.guards(&u.argument),
            Expression::CallExpression(c) => {
                let by = By::Call(self.lower(&c.callee));
                for a in c.arguments.iter().filter_map(|a| a.as_expression()) {
                    self.narrow(a, by);
                    // `assert(isFoo(x))`
                    if matches!(
                        strip(a),
                        Expression::CallExpression(_) | Expression::BinaryExpression(_) | Expression::LogicalExpression(_)
                    ) {
                        self.guards(a);
                    }
                }
            }
            Expression::BinaryExpression(b) if b.operator == BinaryOperator::Instanceof => {
                let by = By::Class(self.lower(&b.right));
                self.narrow(&b.left, by);
            }
            Expression::BinaryExpression(b) if b.operator == BinaryOperator::In => {
                let name = if let Expression::StringLiteral(s) = strip(&b.left) { Some(nm(js(&s.value))) } else { None };
                self.narrow(&b.right, By::In(name));
            }
            Expression::BinaryExpression(b) if b.operator.is_equality() => {
                self.sort(&b.left);
                self.sort(&b.right);
            }
            Expression::Identifier(_) | Expression::StaticMemberExpression(_) | Expression::ChainExpression(_) => self.sort(e),
            _ => {}
        }
    }

    /// What `x instanceof Foo` says while it is so (`yes`), or while it is not.
    fn learn(&mut self, e: &Expression, yes: bool) {
        match strip(e) {
            Expression::LogicalExpression(l) if l.operator != LogicalOperator::Coalesce && l.operator.is_and() == yes => {
                self.learn(&l.left, yes);
                self.learn(&l.right, yes);
            }
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => self.learn(&u.argument, !yes),
            Expression::BinaryExpression(b) if yes && b.operator == BinaryOperator::Instanceof => {
                if let Expression::Identifier(i) = strip(&b.left)
                    && let Some(s) = self.sym_of(i)
                    && self.is_open(s)
                {
                    let class = self.lower(&b.right);
                    self.known.push((s, Fact::Made(class)));
                }
            }
            _ => {}
        }
    }

    /// What `x.kind === "a"` says of each `x` compared since `from`.
    fn hold(&mut self, e: &Expression, yes: bool, from: usize) {
        for s in self.compared_since(from) {
            let c = self.cond(e, s);
            if !matches!(c, Cond::Other) {
                self.known.push((s, Fact::Held(c, yes)));
            }
        }
    }

    fn compared_since(&self, from: usize) -> Vec<SymIx> {
        let mut all = self.compared[from..].to_vec();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// From here on nothing can be said about those compared since `from`.
    fn unclear(&mut self, from: usize) {
        for s in self.compared_since(from) {
            self.known.push((s, Fact::Held(Cond::Unclear, true)));
        }
    }

    /// What condition `e` asks of the members of `s`.
    fn cond(&self, e: &Expression, s: SymIx) -> Cond {
        // `s.m`, `s?.m`
        let member = |e: &Expression| -> Option<Name> {
            let m = match strip(e) {
                Expression::Identifier(i) => return self.alias.get(&self.sym_of(i)?).filter(|a| a.0 == s).map(|a| a.1),
                Expression::StaticMemberExpression(m) => m,
                Expression::ChainExpression(c) => match &c.expression {
                    ChainElement::StaticMemberExpression(m) => m,
                    _ => return None,
                },
                _ => return None,
            };
            matches!(strip(&m.object), Expression::Identifier(i) if self.sym_of(i) == Some(s)).then(|| nm(m.property.name.as_str()))
        };
        match strip(e) {
            Expression::LogicalExpression(l) if l.operator != LogicalOperator::Coalesce => {
                let both = [self.cond(&l.left, s), self.cond(&l.right, s)];
                if both.iter().all(|c| matches!(c, Cond::Other)) {
                    Cond::Other
                } else if l.operator.is_and() {
                    Cond::Both(Box::new(both))
                } else {
                    Cond::Either(Box::new(both))
                }
            }
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => match self.cond(&u.argument, s) {
                Cond::Other => Cond::Other,
                c => Cond::Not(Box::new(c)),
            },
            Expression::BinaryExpression(b) if b.operator.is_equality() => {
                let one = |m: &Expression, v: &Expression| {
                    let m = member(m)?;
                    Some(match strip(v) {
                        Expression::StringLiteral(v) => Cond::Is(m, nm(js(&v.value))),
                        Expression::BooleanLiteral(v) => Cond::Flag(m, v.value),
                        _ => return None,
                    })
                };
                match one(&b.left, &b.right).or_else(|| one(&b.right, &b.left)) {
                    Some(c) if matches!(b.operator, BinaryOperator::Inequality | BinaryOperator::StrictInequality) => {
                        Cond::Not(Box::new(c))
                    }
                    Some(c) => c,
                    None if self.names(e, s) => Cond::Unclear,
                    None => Cond::Other,
                }
            }
            // `x && x.kind`: that it is there is known of every half.
            e @ Expression::Identifier(_) => member(e).map_or(Cond::Other, Cond::Has),
            e => match member(e) {
                Some(m) => Cond::Has(m),
                None if self.names(e, s) => Cond::Unclear,
                None => Cond::Other,
            },
        }
    }

    /// Is the name of `s` in there?
    fn names(&self, e: &Expression, s: SymIx) -> bool {
        struct Seek<'n>(&'n str, bool);
        impl<'a> Visit<'a> for Seek<'_> {
            fn visit_identifier_reference(&mut self, i: &IdentifierReference<'a>) {
                self.1 |= i.name == self.0;
            }
        }
        let mut seek = Seek(&self.f.syms[s as usize].name, false);
        seek.visit_expression(e);
        seek.1
    }

    /// `s` with all that is known of it here; `None` when that is not clear.
    fn sorted(&mut self, s: SymIx, plain: ExId) -> Option<ExId> {
        if !self.f.syms[s as usize].sorted
            || s as usize >= self.sc.symbols_len()
            || self.sc.symbol_is_mutated(SymbolId::from_usize(s as usize))
        {
            return None;
        }
        let mut all = vec![];
        for (_, k) in self.known.iter().filter(|k| k.0 == s) {
            match k {
                Fact::Held(Cond::Unclear, _) | Fact::Made(_) => return None,
                Fact::Held(c, yes) => all.push((c.clone(), *yes)),
            }
        }
        Some(self.ex(Ex::Sorted(plain, all.into())))
    }

    /// A name that is given a value once, of which no type is said.
    fn is_open(&self, s: SymIx) -> bool {
        if s as usize >= self.sc.symbols_len() || self.sc.symbol_is_mutated(SymbolId::from_usize(s as usize)) {
            return false;
        }
        match self.f.syms[s as usize].src {
            SymSrc::None => self.f.syms[s as usize].defs.is_empty(),
            SymSrc::Typed(t) => t == TY_UNKNOWN || matches!(self.f.tys[t as usize], Ty::Unknown),
            SymSrc::Init(e) => matches!(self.f.exs[e as usize], Ex::Param(..)),
            _ => false,
        }
    }

    fn while_known<R>(&mut self, test: &Expression, yes: bool, from: usize, inner: impl FnOnce(&mut Self) -> R) -> R {
        let n = self.known.len();
        self.learn(test, yes);
        self.hold(test, yes, from);
        let r = inner(self);
        self.known.truncate(n);
        r
    }

    /// `x.kind` is compared with something.
    fn sort(&mut self, whole: &Expression) {
        let e = whole;
        let mut e = strip(e);
        let mut inside = false;
        loop {
            let m = match e {
                Expression::ChainExpression(c) => c.expression.as_member_expression(),
                e => e.as_member_expression(),
            };
            let Some(m) = m else { break };
            (e, inside) = (strip(m.object()), true);
        }
        if matches!(e, Expression::ThisExpression(_)) && inside {
            return self.sort_this(whole);
        }
        if let Expression::Identifier(i) = e
            && let Some(s) = self.sym_of(i)
            && let Some(s) = if inside { Some(s) } else { self.alias.get(&s).map(|a| a.0) }
        {
            self.f.syms[s as usize].sorted = true;
            self.compared.push(s);
        }
    }

    /// `this.x.kind` is compared with something: that is about `this.x`.
    fn sort_this(&mut self, e: &Expression) {
        let Some(m) = strip(e).as_member_expression() else { return };
        if strip(m.object()).as_member_expression().is_some() {
            self.narrow(m.object(), By::Member);
        }
    }

    /// `const { kind } = x`, `const kind = x.kind`
    fn alias(&mut self, v: &VariableDeclarator) {
        if v.type_annotation.is_some() {
            return;
        }
        let of = |x: &Self, e: &Expression| match strip(e) {
            Expression::Identifier(i) => x.sym_of(i),
            _ => None,
        };
        match (&v.id, v.init.as_ref().map(strip)) {
            (BindingPattern::ObjectPattern(p), Some(e)) => {
                let Some(s) = of(self, e) else { return };
                for p in &p.properties {
                    if let (Some(k), BindingPattern::BindingIdentifier(b)) = (key_name(&p.key), &p.value)
                        && let Some(b) = Self::sym_ix(b)
                    {
                        self.alias.insert(b, (s, nm(&k)));
                    }
                }
            }
            (BindingPattern::BindingIdentifier(b), Some(Expression::StaticMemberExpression(m))) => {
                if let (Some(s), Some(b)) = (of(self, &m.object), Self::sym_ix(b)) {
                    self.alias.insert(b, (s, nm(m.property.name.as_str())));
                }
            }
            _ => {}
        }
    }

    /// An object under a cast may have more or less than the type says; so may those in a list.
    fn cast(&mut self, v: ExId) {
        match &self.f.exs[v as usize] {
            Ex::Obj(s) => self.f.shapes[*s as usize].cast = true,
            Ex::Array(vs) | Ex::OneOf(vs) => vs.clone().iter().for_each(|v| self.cast(*v)),
            _ => {}
        }
    }

    fn narrow(&mut self, e: &Expression, by: By) {
        let (mut e, mut path) = (strip(e), vec![]);
        while let Some(m) = e.as_member_expression() {
            path.push(m.static_property_name().and_then(|n| n.as_str().map(nm)));
            e = strip(m.object());
        }
        path.reverse();
        let on = match e {
            Expression::Identifier(i) => match self.sym_of(i) {
                Some(s) => Checked::Sym(s),
                None => return,
            },
            Expression::ThisExpression(_) => Checked::This(self.this),
            _ => return,
        };
        self.f.checks.push(Check { on, path: path.into(), by });
    }

    /// A Vue, Svelte or Astro file: a component around everything that runs when one is made.
    fn component<'a>(&mut self, path: &str, mut m: crate::markup::Markup, program: &Program<'a>) {
        let stem = path.rsplit('/').next().unwrap_or(path).rsplit_once('.').map_or(path, |s| s.0);
        let end = self.text.len() as u32;
        self.exported = true;
        let d = self.new_def(stem, Kind::Component, 0, Span::new(0, end), None);
        self.exported = false;
        self.f.defs[d as usize].body = Some(0);
        self.f.component = Some(d);
        self.f.scripts = m.scripts.iter().map(|s| (s.start, s.end)).collect();
        self.f.quiet.extend(&m.quiet);
        self.f.unchecked |= !m.typed;
        let sym = self.f.syms.len() as u32;
        self.f.syms.push(Sym { name: stem.into(), src: SymSrc::Typed(TY_UNKNOWN), defs: vec![d], sorted: false });
        self.f.exports.push((nm("default"), Export::Sym(sym)));
        self.kind_at.extend(m.tags.iter().map(|t| (*t, RefKind::Jsx)));
        if m.dialect == crate::markup::Dialect::Vue {
            self.vue_view(d, program);
        }
        for s in &program.body {
            let at = s.span().start;
            let export = matches!(s, Statement::ExportDefaultDeclaration(_));
            let once = !export && (m.script_at(at).is_some_and(|s| s.once) || s.is_module_declaration());
            self.cur = (!once).then_some(d);
            self.markup = None;
            // `export let size` is a prop.
            if let Statement::ExportDeclaration(e) = s
                && m.dialect == crate::markup::Dialect::Svelte
                && !m.script_at(at).is_some_and(|s| s.once)
                && !matches!(e.declaration, Declaration::TSTypeAliasDeclaration(_) | Declaration::TSInterfaceDeclaration(_))
            {
                self.cur = Some(d);
                self.visit_declaration(&e.declaration);
                continue;
            }
            self.markup = Some(m);
            self.visit_statement(s);
            let Some(back) = self.markup.take() else { return };
            m = back;
        }
        self.f.props = self.view.filter(|_| m.dialect == crate::markup::Dialect::Vue);
        if let Some(Ex::This(ThisCtx::Shape(v))) = self.view.map(|v| self.f.exs[v as usize].clone()) {
            // The third of what `vue_view` puts there.
            self.f.props = self.f.shapes[v as usize].spreads.get(2).copied();
        }
        if m.dialect != crate::markup::Dialect::Vue {
            self.f.props = self.typed_props(&m, program);
        }
        self.cur = Some(d);
        self.given_props(&m);
        // Of the script, unless the code around it has a name of its own like that.
        for (a, b) in m.short {
            let n = &self.text[a as usize..b as usize];
            let mut named = self.sc.symbol_ids().filter(|s| self.sc.symbol_name(*s) == n);
            if let (Some(s), None) = (named.next(), named.next())
                && self.sc.get_root_binding(n.into()) == Some(s)
            {
                let e = self.ex(Ex::Sym(s.index() as u32));
                self.push_ref(Target::Ex(e), RefKind::Use, a);
            }
        }
        self.cur = None;
    }

    /// Svelte: `let { a }: T = $props()`, `export let a`. Astro: the type `Props`.
    fn typed_props(&mut self, m: &crate::markup::Markup, program: &Program) -> Option<ExId> {
        if m.dialect == crate::markup::Dialect::Astro {
            let s = self.sc.get_root_binding("Props".into())?.index() as u32;
            let t = self.ty(Ty::Sym(s, Box::new([])));
            return Some(self.ex(Ex::As(t)));
        }
        let mut members = vec![];
        for s in &program.body {
            match s {
                Statement::VariableDeclaration(v) => {
                    for d in &v.declarations {
                        if let Some(Expression::CallExpression(c)) = &d.init
                            && c.callee_name() == Some("$props")
                            && let Some(t) = &d.type_annotation
                        {
                            let t = self.lower_ty(&t.type_annotation);
                            return Some(self.ex(Ex::As(t)));
                        }
                    }
                }
                Statement::ExportDeclaration(e) if !m.script_at(e.span.start).is_some_and(|s| s.once) => {
                    let Declaration::VariableDeclaration(v) = &e.declaration else { continue };
                    for b in v.declarations.iter().filter_map(|d| d.id.get_binding_identifier()) {
                        let def = Self::sym_ix(b).and_then(|s| self.f.syms[s as usize].defs.first().copied());
                        members.push(Member {
                            name: nm(&b.name),
                            is_static: false,
                            accessor: false,
                            optional: true,
                            def,
                            ty: None,
                            ex: None,
                        });
                    }
                }
                _ => {}
            }
        }
        if members.is_empty() {
            return None;
        }
        let ix = self.f.shapes.len() as u32;
        self.f.shapes.push(Shape { members, open: true, line: 1, ..Shape::default() });
        Some(self.ex(Ex::Obj(ix)))
    }

    /// `<Button :kind="x">`: read as `Button({ kind })`.
    fn given_props(&mut self, m: &crate::markup::Markup) {
        let mut last = None;
        for a in &m.attrs {
            let shape = match last {
                Some((t, s)) if t == a.tag => s,
                _ => {
                    let tag = &self.text[a.tag.0 as usize..a.tag.1 as usize];
                    let mut parts = tag.split('.');
                    let first = parts.next().unwrap_or("");
                    if m.is_local(nm(first), a.tag.0) {
                        continue;
                    }
                    let c = match self.sc.get_root_binding(first.into()) {
                        Some(s) => Ex::Sym(s.index() as u32),
                        None => Ex::Global(nm(first)),
                    };
                    let mut c = self.ex(c);
                    for p in parts {
                        c = self.ex(Ex::Member(c, nm(p)));
                    }
                    let s = self.shape_at(a.tag.0);
                    self.f.shapes[s as usize].open = true;
                    let me = self.ex(Ex::Obj(s));
                    let call = self.ex(Ex::Call(c, Box::new([me]), Box::new([])));
                    self.give(me, Ctx::Attrs(call), u32::MAX);
                    last = Some((a.tag, s));
                    s
                }
            };
            self.push_ref(Target::Key(shape, nm(&a.name)), RefKind::Key, a.pos);
        }
    }

    fn vue_view(&mut self, me: DefIx, program: &Program) {
        for s in &program.body {
            let e = match s {
                Statement::ExportDefaultDeclaration(e) => e.declaration.as_expression(),
                Statement::ExpressionStatement(e) => Some(&e.expression),
                Statement::VariableDeclaration(v) => v.declarations.first().and_then(|d| d.init.as_ref()),
                _ => None,
            };
            let Some(e) = e.map(strip) else { continue };
            if !matches!(s, Statement::ExportDefaultDeclaration(_)) {
                let macros = |e: &Expression| matches!(e, Expression::CallExpression(c) if c.callee_name().is_some_and(|n| matches!(n, "defineProps" | "withDefaults")));
                if macros(e) {
                    self.view = Some(self.lower(e));
                }
                continue;
            }
            // `export default {..}`, `defineComponent({..})`
            let o = match e {
                Expression::ObjectExpression(o) => o,
                Expression::CallExpression(c) => match c.arguments.last().and_then(|a| a.as_expression()).map(strip) {
                    Some(Expression::ObjectExpression(o)) => o,
                    _ => continue,
                },
                _ => continue,
            };
            let all = self.shape_at(o.span.start);
            self.f.shapes[all as usize].owner = Some(me);
            for p in &o.properties {
                if let ObjectPropertyKind::ObjectProperty(p) = p
                    && p.key.static_name().is_some_and(|n| n == "props")
                    && let Expression::ObjectExpression(o) = strip(&p.value)
                {
                    let s = self.shape_at(o.span.start);
                    self.declared.push(s);
                }
            }
            let all = self.ex(Ex::Obj(all));
            let mut spreads = vec![];
            for n in ["methods", "computed", "props"] {
                spreads.push(self.ex(Ex::Member(all, nm(n))));
            }
            for n in ["setup", "data"] {
                let f = self.ex(Ex::Member(all, nm(n)));
                spreads.push(self.ex(Ex::Call(f, Box::new([]), Box::new([]))));
            }
            let ix = self.f.shapes.len() as u32;
            self.f.shapes.push(Shape { spreads, open: true, line: 1, ..Shape::default() });
            self.view = Some(self.ex(Ex::This(ThisCtx::Shape(ix))));
            // `this` has more on it than is written down.
            self.f.unchecked = true;
        }
    }

    /// `this` in a method of object literal `s`.
    fn this_in(&self, s: ShapeIx) -> ThisCtx {
        match self.view.map(|v| &self.f.exs[v as usize]) {
            Some(Ex::This(view)) => *view,
            _ => ThisCtx::Shape(s),
        }
    }

    /// Vue: what a name in markup is when the script declares none like it.
    fn in_view(&mut self, i: &IdentifierReference) -> Option<ExId> {
        let v = self.view.filter(|_| self.in_vue(i.span.start))?;
        Some(self.ex(Ex::InView(v, nm(&i.name))))
    }

    /// Is this a name the markup itself declares?
    fn is_local(&self, i: &IdentifierReference) -> bool {
        self.markup.as_ref().is_some_and(|m| m.is_local(nm(&i.name), i.span.start))
    }

    /// `$count` in Svelte: the store `count`.
    fn store(&self, i: &IdentifierReference) -> Option<SymIx> {
        self.markup.as_ref().filter(|m| m.dialect == crate::markup::Dialect::Svelte)?;
        let n = i.name.strip_prefix('$').filter(|n| !n.is_empty())?;
        self.sc.get_root_binding(n.into()).map(|s| s.index() as u32)
    }

    fn in_vue(&self, pos: u32) -> bool {
        self.markup.as_ref().is_some_and(|m| m.dialect == crate::markup::Dialect::Vue && m.script_at(pos).is_none())
    }

    fn sym_of(&self, r: &IdentifierReference) -> Option<SymIx> {
        if self.is_local(r) {
            return None;
        }
        let id = r.reference_id.get()?;
        self.sc.get_reference(id).symbol_id().map(|s| s.index() as u32)
    }

    fn sym_ix(b: &BindingIdentifier) -> Option<SymIx> {
        b.symbol_id.get().map(|s| s.index() as u32)
    }

    fn spec(&mut self, s: &str) -> Str {
        if !self.f.specs.iter().any(|x| &**x == s) {
            self.f.specs.push(s.into());
        }
        s.into()
    }

    fn class<'a>(&mut self, c: &Class<'a>) {
        if c.is_declaration()
            && let Some(id) = &c.id
        {
            self.export_sym(id);
        }
        let d = self.class_def(c, None);
        self.f.defs[d as usize].body = Some(c.body.span.start);
        let shape = self.f.defs[d as usize].shape.unwrap();
        if c.r#abstract {
            self.f.abstracts.entry(d).or_default();
        }
        for t in &c.implements {
            let args = self.lower_targs(&t.type_arguments);
            let b = self.lower_tn(&t.expression, args);
            self.f.defs[d as usize].bases.push(b);
        }
        if let Some(h) = &c.heritage {
            let e = self.lower(&h.expression);
            let args = self.lower_targs(&h.type_arguments);
            self.f.defs[d as usize].extends = Some(e);
            self.f.defs[d as usize].extends_args = args.to_vec();
            self.mark(&h.expression, RefKind::Extends);
        }
        // Declare every member first so bodies can refer to later ones.
        for el in &c.body.body {
            match el {
                ClassElement::MethodDefinition(m) => {
                    let Some(name) = self.key(shape, &m.key) else {
                        continue;
                    };
                    let md = self.side_def(shape, &name, Kind::Method, m.key.span(), m.span, m.r#static);
                    if let Some(b) = &m.value.body {
                        self.f.defs[md as usize].body = Some(b.span.start);
                    }
                    self.keep(md, m.accessibility);
                    if m.r#type.is_abstract() {
                        self.f.abstracts.entry(d).or_default().push(md);
                    }
                    let fx = self.func_at(m.value.span.start);
                    if !matches!(m.kind, MethodDefinitionKind::Set) {
                        self.add_func(md, fx, m.value.body.is_some());
                    }
                    self.f.shapes[shape as usize].members.push(Member {
                        name: nm(&name),
                        is_static: m.r#static,
                        accessor: matches!(m.kind, MethodDefinitionKind::Get),
                        optional: false,
                        def: Some(md),
                        ty: None,
                        ex: None,
                    });
                    if m.kind.is_constructor() {
                        self.param_properties(shape, &m.value.params);
                    }
                }
                ClassElement::PropertyDefinition(p) => {
                    let Some(name) = self.key(shape, &p.key) else {
                        continue;
                    };
                    let prev = std::mem::replace(&mut self.this, if p.r#static { ThisCtx::Static(d) } else { ThisCtx::Inst(d) });
                    let ty =
                        p.type_annotation.as_ref().map(|t| self.lower_ty(&t.type_annotation)).or_else(|| self.doc_type(p.key.span().start));
                    let ex = p.value.as_ref().map(|v| self.lower(v));
                    self.this = prev;
                    let kind = if p.value.as_ref().is_some_and(is_fn_like) { Kind::Method } else { Kind::Property };
                    let pd = self.side_def(shape, &name, kind, p.key.span(), p.span, p.r#static);
                    self.keep(pd, p.accessibility);
                    if p.r#type.is_abstract() {
                        self.f.abstracts.entry(d).or_default().push(pd);
                    }
                    if let (Some(t), Some(e)) = (ty, ex) {
                        self.give(e, Ctx::Ty(t), p.key.span().start);
                    }
                    self.f.defs[pd as usize].ty = ty;
                    self.f.defs[pd as usize].init = ex;
                    self.f.defs[pd as usize].body = p.value.as_ref().map(value_body);
                    self.f.shapes[shape as usize].members.push(Member {
                        name: nm(&name),
                        is_static: p.r#static,
                        accessor: false,
                        optional: false,
                        def: Some(pd),
                        ty,
                        ex,
                    });
                }
                _ => {}
            }
        }
        let prev = std::mem::replace(&mut self.this, ThisCtx::Inst(d));
        self.with_def(Some(d), |x| walk::walk_class(x, c));
        self.this = prev;
    }

    /// Notes `const id = id("a")`, where a function called `id` was meant.
    fn early(&mut self, v: &VariableDeclarator) {
        struct Seek<'s>(&'s Scoping, Vec<SymbolId>, Vec<(u32, String)>);
        impl<'a> Visit<'a> for Seek<'_> {
            // What stands in those runs later, when there is a value.
            fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
            fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
            fn visit_class(&mut self, _: &Class<'a>) {}
            fn visit_ts_type(&mut self, _: &TSType<'a>) {}
            fn visit_ts_type_parameter_instantiation(&mut self, _: &TSTypeParameterInstantiation<'a>) {}
            fn visit_identifier_reference(&mut self, i: &IdentifierReference<'a>) {
                let s = i.reference_id.get().and_then(|r| self.0.get_reference(r).symbol_id());
                if s.is_some_and(|s| self.1.contains(&s)) {
                    self.2.push((i.span.start, i.name.to_string()));
                }
            }
        }
        let Some(e) = &v.init else { return };
        let names = v.id.get_binding_identifiers();
        let mine = names.iter().filter_map(|b| b.symbol_id.get());
        // Not a `var`: `var app = app || {}`.
        let mine = mine.filter(|s| self.sc.symbol_flags(*s).is_block_scoped()).collect();
        let mut seek = Seek(&self.sc, mine, vec![]);
        seek.visit_expression(e);
        for (pos, n) in seek.2 {
            let line = self.line(pos);
            self.f.early.push((line, format!("`{n}` is the one being declared here, and has no value yet")));
        }
    }

    /// Notes `private` and `protected`. Of several declarations of one member the last counts.
    fn keep(&mut self, d: DefIx, a: Option<TSAccessibility>) {
        match a {
            Some(TSAccessibility::Private) => self.f.kept.insert(d, true),
            Some(TSAccessibility::Protected) => self.f.kept.insert(d, false),
            _ => self.f.kept.remove(&d),
        };
    }

    fn push_ref(&mut self, target: Target, kind: RefKind, pos: u32) {
        let line = self.line(pos);
        let argc = if kind.is_call() { self.argc_at.get(&pos).copied() } else { None };
        self.f.refs.push(Ref { target, kind, pos, line, argc, from: self.cur });
    }

    fn new_def(&mut self, name: &str, kind: Kind, name_pos: u32, span: Span, sym: Option<SymIx>) -> DefIx {
        // Overloads and merged declarations share one symbol: keep one definition.
        if let Some(s) = sym
            && let Some(&d) = self.f.syms[s as usize].defs.iter().find(|&&d| self.f.defs[d as usize].kind == kind)
        {
            let end_line = self.line(span.end.saturating_sub(1));
            let line = self.line(name_pos);
            let def = &mut self.f.defs[d as usize];
            if def.name_pos != name_pos {
                def.more_lines.push(line);
            }
            if span.end > def.end {
                def.end = span.end;
                def.end_line = end_line;
            }
            return d;
        }
        let ix = self.f.defs.len() as u32;
        self.f.defs.push(Def {
            name: name.into(),
            kind,
            line: self.line(name_pos),
            end_line: self.line(span.end.saturating_sub(1)),
            name_pos,
            start: span.start,
            end: span.end,
            body: None,
            owner: None,
            parent: self.cur,
            sym,
            exported: self.exported,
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

    /// Definitions made directly in a namespace, ambient module or script body.
    fn block_defs(&self, body: &[Statement], all: bool) -> Vec<(Name, DefIx)> {
        let mut out = vec![];
        for s in body {
            let mut ids: Vec<&BindingIdentifier> = vec![];
            let decl = match s {
                Statement::ExportDeclaration(e) => Some(&e.declaration),
                s => s.as_declaration().filter(|_| all),
            };
            match decl {
                Some(Declaration::VariableDeclaration(v)) => ids.extend(v.declarations.iter().filter_map(|v| match &v.id {
                    BindingPattern::BindingIdentifier(b) => Some(&**b),
                    _ => None,
                })),
                Some(Declaration::FunctionDeclaration(f)) => ids.extend(f.id.as_ref()),
                Some(Declaration::ClassDeclaration(c)) => ids.extend(c.id.as_ref()),
                Some(Declaration::TSTypeAliasDeclaration(t)) => ids.push(&t.id),
                Some(Declaration::TSInterfaceDeclaration(t)) => ids.push(&t.id),
                Some(Declaration::TSEnumDeclaration(t)) => ids.push(&t.id),
                Some(Declaration::TSNamespaceDeclaration(t)) => ids.push(&t.id),
                _ => {}
            }
            for id in ids {
                let Some(s) = Self::sym_ix(id) else { continue };
                out.extend(self.f.syms[s as usize].defs.iter().map(|d| (nm(&id.name), *d)));
            }
        }
        out
    }

    // ── Functions ─────────────────────────────────────────────────────────

    fn func_at(&mut self, start: u32) -> FnIx {
        if let Some(&f) = self.fn_memo.get(&start) {
            return f;
        }
        let ix = self.f.funcs.len() as u32;
        self.f.funcs.push(Func::default());
        self.fn_memo.insert(start, ix);
        ix
    }

    fn params(&mut self, fx: FnIx, from: u32, params: &FormalParameters) {
        let mut out = Vec::with_capacity(params.items.len());
        let doc = if self.docs.is_empty() { None } else { self.doc(from) };
        for (i, p) in params.items.iter().enumerate() {
            let mut ty = p.type_annotation.as_ref().map(|t| self.lower_ty(&t.type_annotation));
            let pat = match &p.pattern {
                BindingPattern::AssignmentPattern(a) => &a.left,
                other => other,
            };
            if let (Some(doc), BindingPattern::BindingIdentifier(b)) = (doc, pat) {
                let said = crate::jsdoc::tagged(doc, "@param").find(|(_, r)| crate::jsdoc::named(r) == Some(b.name.as_str()));
                ty = ty.or_else(|| self.said(said?.0));
            }
            let sym = match pat {
                BindingPattern::BindingIdentifier(b) => Self::sym_ix(b),
                _ => None,
            };
            if let (Some(t), Some(init)) = (ty, &p.initializer) {
                let e = self.lower(init);
                self.give(e, Ctx::Ty(t), init.span().start);
            }
            if let (Some(s), None) = (sym, ty)
                && let Some(init) = &p.initializer
            {
                let e = self.lower(init);
                let p = self.ex(Ex::Param(fx, i as u32));
                let e = self.ex(Ex::OneOf([p, e].into()));
                self.f.syms[s as usize].src = SymSrc::Init(e);
            } else {
                self.bind_param(pat, ty, fx, i as u32);
            }
            out.push((sym, ty));
        }
        if let Some(r) = &params.rest {
            let ty = r.type_annotation.as_ref().map(|t| self.lower_ty(&t.type_annotation));
            let i = out.len() as u32;
            if let (Some(t), BindingPattern::BindingIdentifier(b)) = (ty, &r.rest.argument) {
                if let Some(s) = Self::sym_ix(b) {
                    self.f.syms[s as usize].src = SymSrc::Typed(t);
                }
            } else {
                self.bind_param(&r.rest.argument, ty, fx, i);
            }
            out.push((None, ty));
            self.f.funcs[fx as usize].rest = true;
        }
        let required = params.items.iter().take_while(|p| !p.optional && p.initializer.is_none()).count();
        self.f.funcs[fx as usize].required = required as u32;
        self.f.funcs[fx as usize].params = out;
    }

    fn bind_param(&mut self, pat: &BindingPattern, ty: Option<TyId>, fx: FnIx, i: u32) {
        match pat {
            BindingPattern::BindingIdentifier(b) => {
                if let Some(s) = Self::sym_ix(b) {
                    self.f.syms[s as usize].src = match ty {
                        Some(t) => SymSrc::Typed(t),
                        None => SymSrc::Init(self.ex(Ex::Param(fx, i))),
                    };
                }
            }
            pat => {
                let src = match ty {
                    Some(t) => self.ex(Ex::As(t)),
                    None => self.ex(Ex::Param(fx, i)),
                };
                self.bind_pattern(pat, src);
            }
        }
    }

    /// The module in `require("m")`.
    fn required(&mut self, e: &Expression) -> Option<Str> {
        let Expression::CallExpression(c) = strip(e) else {
            return None;
        };
        let v = self.lower_call(c);
        if let Ex::Module(s) = &self.f.exs[v as usize] { Some(s.clone()) } else { None }
    }

    /// `const x = require("m")`, `const x = require("m").y`,
    /// `const { x, y: z } = require("m")` and `= await import("m")` are imports. False if `v` is something else.
    fn bind_require(&mut self, v: &VariableDeclarator) -> bool {
        let Some(init) = v.init.as_ref().map(strip) else {
            return false;
        };
        if v.type_annotation.is_some() || self.exported {
            return false;
        }
        let once = |x: &Self, b: &BindingIdentifier| b.symbol_id.get().filter(|s| !x.sc.symbol_is_mutated(*s)).map(|s| s.index() as u32);
        match &v.id {
            BindingPattern::BindingIdentifier(b) => {
                let (spec, name, pos) = match init {
                    Expression::StaticMemberExpression(m) => {
                        let Some(spec) = self.required(&m.object) else {
                            return false;
                        };
                        (spec, ImportName::Named(nm(m.property.name.as_str())), m.property.span.start)
                    }
                    e => {
                        let Some(spec) = self.required(e) else {
                            return false;
                        };
                        (spec, ImportName::Require, b.span.start)
                    }
                };
                let Some(s) = once(self, b) else { return false };
                let n = if let ImportName::Named(n) = name { n } else { nm("module.exports") };
                self.import_ref(&spec, n, pos);
                self.f.syms[s as usize].src = SymSrc::Import(spec, name);
                true
            }
            BindingPattern::ObjectPattern(o) => {
                let plain = |p: &BindingProperty| matches!(&p.value, BindingPattern::BindingIdentifier(_)) && key_name(&p.key).is_some();
                if o.rest.is_some() || !o.properties.iter().all(plain) {
                    return false;
                }
                let spec = match init {
                    Expression::AwaitExpression(a) if matches!(strip(&a.argument), Expression::ImportExpression(_)) => {
                        let steady =
                            |p: &BindingProperty| matches!(&p.value, BindingPattern::BindingIdentifier(b) if once(self, b).is_some());
                        if o.properties.is_empty() || !o.properties.iter().all(steady) {
                            return false;
                        }
                        let m = self.lower(&a.argument);
                        if let Ex::Module(s) = &self.f.exs[m as usize] { Some(s.clone()) } else { None }
                    }
                    _ => self.required(init),
                };
                let Some(spec) = spec else {
                    return false;
                };
                for p in &o.properties {
                    let (BindingPattern::BindingIdentifier(b), Some(key)) = (&p.value, key_name(&p.key)) else {
                        continue;
                    };
                    self.import_ref(&spec, nm(&key), p.key.span().start);
                    if let Some(s) = Self::sym_ix(b) {
                        self.f.syms[s as usize].src = SymSrc::Import(spec.clone(), ImportName::Named(nm(&key)));
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// The file itself: noticed when it is no longer there.
    fn whole(&mut self, spec: &Str, kind: RefKind, pos: u32) {
        self.f.spec_refs.push((spec.clone(), crate::facts::WHOLE));
        let ix = self.f.spec_refs.len() as u32 - 1;
        self.push_ref(Target::Spec(ix), kind, pos);
    }

    fn import_ref(&mut self, spec: &Str, name: Name, pos: u32) {
        self.f.spec_refs.push((spec.clone(), name));
        let ix = self.f.spec_refs.len() as u32 - 1;
        self.push_ref(Target::Spec(ix), RefKind::Import, pos);
    }

    /// Bind the names of a destructuring pattern to pieces of `src`.
    fn bind_pattern(&mut self, pat: &BindingPattern, src: ExId) {
        match pat {
            BindingPattern::BindingIdentifier(b) => {
                if let Some(s) = Self::sym_ix(b) {
                    self.f.syms[s as usize].src = SymSrc::Init(src);
                }
            }
            BindingPattern::AssignmentPattern(a) => self.bind_pattern(&a.left, src),
            BindingPattern::ObjectPattern(o) => {
                for p in &o.properties {
                    let Some(key) = key_name(&p.key) else {
                        continue;
                    };
                    // `{ [index]: x }`
                    if matches!(p.key.as_expression(), Some(Expression::Identifier(_))) {
                        let m = self.ex(Ex::IndexBy(src, nm(&key)));
                        self.push_ref(Target::Ex(m), RefKind::Use, p.key.span().start);
                        self.bind_pattern(&p.value, m);
                        continue;
                    }
                    let m = self.ex(Ex::Member(src, nm(&key)));
                    self.push_ref(Target::Ex(m), RefKind::Use, p.key.span().start);
                    self.bind_pattern(&p.value, m);
                }
                if let Some(r) = &o.rest
                    && let Some(taken) = o.properties.iter().map(|p| key_name(&p.key).map(|n| nm(&n))).collect::<Option<_>>()
                {
                    let m = self.ex(Ex::Rest(src, taken));
                    self.bind_pattern(&r.argument, m);
                }
            }
            BindingPattern::ArrayPattern(a) => {
                for (i, el) in a.elements.iter().enumerate() {
                    if let Some(p) = el.as_binding_pattern() {
                        let m = self.ex(Ex::Member(src, nm(&i.to_string())));
                        self.bind_pattern(p, m);
                    }
                }
                if let Some(r) = &a.rest {
                    let m = self.ex(Ex::Part(src));
                    self.bind_pattern(&r.argument, m);
                }
            }
        }
    }

    // ── Expressions ───────────────────────────────────────────────────────

    /// Record where a function or object literal is written.
    /// `pos` is where, or `u32::MAX` if it need not fit.
    fn give(&mut self, e: ExId, c: Ctx, pos: u32) {
        match &self.f.exs[e as usize] {
            Ex::Fn(fx) => {
                let fx = *fx as usize;
                if self.f.funcs[fx].ctx.is_none() {
                    self.f.ctxs.push(c);
                    self.f.funcs[fx].ctx = Some(self.f.ctxs.len() as u32 - 1);
                    self.given(e, pos);
                }
            }
            Ex::Obj(s) => {
                let s = *s as usize;
                if self.f.shapes[s].ctx.is_none() {
                    self.f.ctxs.push(c);
                    self.f.shapes[s].ctx = Some(self.f.ctxs.len() as u32 - 1);
                }
            }
            Ex::Call(..) | Ex::New(..) => {
                self.f.ctxs.push(c);
                self.f.call_ctx.insert(e, self.f.ctxs.len() as u32 - 1);
                self.given(e, pos);
            }
            // In an object literal it is whatever the object is given to.
            Ex::This(ThisCtx::Shape(_) | ThisCtx::None) => {}
            Ex::Sym(_) | Ex::Member(..) | Ex::This(_) | Ex::Await(_) if pos != u32::MAX => {
                self.f.ctxs.push(c);
                self.given(e, pos);
            }
            Ex::OneOf(xs) => {
                for x in xs.clone() {
                    if let Ex::Obj(s) = self.f.exs[x as usize] {
                        self.f.either.insert(s, e);
                    }
                    self.give(x, c, pos);
                }
            }
            Ex::Array(xs) => {
                let xs = xs.clone();
                self.f.ctxs.push(c);
                let up = self.f.ctxs.len() as u32 - 1;
                for x in xs {
                    self.give(x, Ctx::Elem(up), pos);
                }
            }
            _ => {}
        }
    }

    /// In the context pushed last.
    fn given(&mut self, ex: ExId, pos: u32) {
        if pos != u32::MAX {
            let line = self.line(pos);
            self.f.given.push(Given { ex, want: self.f.ctxs.len() as u32 - 1, line });
        }
    }

    /// Overload signatures come before the implementation, and hide it.
    fn add_func(&mut self, d: DefIx, fx: FnIx, has_body: bool) {
        let v = &mut self.f.defs[d as usize].funcs;
        if !v.contains(&fx) && (v.is_empty() || !has_body) {
            v.push(fx);
        }
    }

    fn lower_args(&mut self, args: &[Argument], call: ExId) -> Box<[ExId]> {
        args.iter()
            .enumerate()
            .map(|(i, a)| {
                let Some(e) = a.as_expression() else {
                    return EX_UNKNOWN;
                };
                let id = self.lower(e);
                self.give(id, Ctx::Arg(call, i as u32), e.span().start);
                id
            })
            .collect()
    }

    fn lower_targs(&mut self, t: &Option<oxc_allocator::Box<'_, TSTypeParameterInstantiation<'_>>>) -> Box<[TyId]> {
        match t {
            Some(t) => t.params.iter().map(|p| self.lower_ty(p)).collect(),
            None => Box::new([]),
        }
    }

    fn lower(&mut self, e: &Expression) -> ExId {
        let span = e.span();
        if let Some(&id) = self.ex_memo.get(&(span.start, span.end)) {
            return id;
        }
        let id = self.lower_new(e);
        self.ex_memo.insert((span.start, span.end), id);
        id
    }

    /// `x[y]`
    fn lower_index(&mut self, m: &ComputedMemberExpression) -> ExId {
        let o = self.lower(&m.object);
        match &m.expression {
            Expression::StringLiteral(s) => self.ex(Ex::Member(o, nm(&js(&s.value)))),
            Expression::NumericLiteral(n) => self.ex(Ex::Member(o, nm(&n.value.to_string()))),
            Expression::Identifier(i) => self.ex(Ex::IndexBy(o, nm(&format!("[{}]", i.name)))),
            Expression::StaticMemberExpression(m) if root_ident(&m.object) == Some("Symbol") => self.ex(Ex::Unknown),
            _ => self.ex(Ex::Index(o)),
        }
    }

    fn lower_call(&mut self, c: &CallExpression) -> ExId {
        if let Some(&id) = self.ex_memo.get(&(c.span.start, c.span.end)) {
            return id;
        }
        let id = if let Expression::Identifier(i) = &c.callee
            && i.name == "require"
            && self.sym_of(i).is_none()
            && let Some(Argument::StringLiteral(s)) = c.arguments.first()
        {
            let s = self.spec(js(&s.value));
            self.ex(Ex::Module(s))
        } else if let Some(e) = self.vue_macro(c) {
            e
        } else {
            let callee = self.lower(&c.callee);
            let targs = self.lower_targs(&c.type_arguments);
            let call = self.ex(Ex::Unknown);
            let args = self.lower_args(&c.arguments, call);
            self.f.exs[call as usize] = Ex::Call(callee, args, targs);
            call
        };
        self.ex_memo.insert((c.span.start, c.span.end), id);
        id
    }

    /// `defineProps<T>()` is a `T`, and `withDefaults(p, ..)` what `p` is.
    fn vue_macro(&mut self, c: &CallExpression) -> Option<ExId> {
        let me = self.f.component?;
        let Expression::Identifier(i) = &c.callee else { return None };
        match i.name.as_str() {
            "withDefaults" => Some(self.lower(c.arguments.first()?.as_expression()?)),
            "defineProps" => {
                if let Some(t) = c.type_arguments.as_ref().and_then(|t| t.params.first()) {
                    let t = self.lower_ty(t);
                    return Some(self.ex(Ex::As(t)));
                }
                let Expression::ObjectExpression(o) = strip(c.arguments.first()?.as_expression()?) else { return None };
                let s = self.shape_at(o.span.start);
                self.f.shapes[s as usize].owner = Some(me);
                self.declared.push(s);
                Some(self.ex(Ex::Obj(s)))
            }
            _ => None,
        }
    }

    fn lower_construct(&mut self, n: &NewExpression) -> ExId {
        if let Some(&id) = self.ex_memo.get(&(n.span.start, n.span.end)) {
            return id;
        }
        let callee = self.lower(&n.callee);
        let targs = self.lower_targs(&n.type_arguments);
        let call = self.ex(Ex::Unknown);
        self.ex_memo.insert((n.span.start, n.span.end), call);
        let args = self.lower_args(&n.arguments, call);
        self.f.exs[call as usize] = Ex::New(callee, args, targs);
        call
    }

    fn lower_new(&mut self, e: &Expression) -> ExId {
        match e {
            Expression::StringLiteral(s) => self.ex(Ex::Lit(nm(js(&s.value)))),
            Expression::TemplateLiteral(_) => self.ex(Ex::Str),
            Expression::BooleanLiteral(_) | Expression::NumericLiteral(_) | Expression::BigIntLiteral(_) => EX_NUM,
            Expression::NullLiteral(_) => EX_NIL,
            Expression::BinaryExpression(b) if b.operator == BinaryOperator::Addition => EX_SUM,
            Expression::BinaryExpression(_) | Expression::UpdateExpression(_) => EX_NUM,
            Expression::RegExpLiteral(_) => {
                let t = self.ty(Ty::Global(nm("RegExp"), Box::new([])));
                self.ex(Ex::As(t))
            }
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::Typeof => self.ex(Ex::Str),
            Expression::UnaryExpression(_)
            | Expression::PrivateInExpression(_)
            | Expression::JSXElement(_)
            | Expression::JSXFragment(_) => EX_PRIM,
            Expression::Identifier(i) => match self.sym_of(i) {
                Some(s) => {
                    let e = self.ex(Ex::Sym(s));
                    if let Some((_, Fact::Made(class))) = self.known.iter().rfind(|k| k.0 == s && matches!(k.1, Fact::Made(_))) {
                        let class = *class;
                        return self.ex(Ex::Narrowed(e, class));
                    }
                    if self.in_vue(i.span.start) { self.ex(Ex::Shown(e)) } else { e }
                }
                None if i.name == "undefined" => EX_NIL,
                None if self.is_local(i) || self.store(i).is_some() => EX_UNKNOWN,
                None => match self.in_view(i) {
                    Some(e) => self.ex(Ex::Shown(e)),
                    None => self.ex(Ex::Global(nm(&i.name))),
                },
            },
            Expression::ThisExpression(_) => self.ex(Ex::This(self.this)),
            Expression::Super(_) => self.ex(Ex::Super(self.this)),
            Expression::StaticMemberExpression(m) => self.lower_static(m),
            Expression::ComputedMemberExpression(m) => self.lower_index(m),
            Expression::PrivateFieldExpression(m) => {
                let o = self.lower(&m.object);
                self.ex(Ex::Member(o, nm(&format!("#{}", m.field.name))))
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(c) => self.lower_call(c),
                ChainElement::TSNonNullExpression(n) => self.lower(&n.expression),
                ChainElement::StaticMemberExpression(m) => self.lower_static(m),
                ChainElement::ComputedMemberExpression(m) => {
                    let o = self.lower(&m.object);
                    match &m.expression {
                        Expression::StringLiteral(s) => self.ex(Ex::Member(o, nm(js(&s.value)))),
                        Expression::Identifier(i) => self.ex(Ex::IndexBy(o, nm(&format!("[{}]", i.name)))),
                        // `list[Symbol.iterator]` is not an element.
                        Expression::StaticMemberExpression(m) if root_ident(&m.object) == Some("Symbol") => self.ex(Ex::Unknown),
                        _ => self.ex(Ex::Index(o)),
                    }
                }
                ChainElement::PrivateFieldExpression(m) => {
                    let o = self.lower(&m.object);
                    self.ex(Ex::Member(o, nm(&format!("#{}", m.field.name))))
                }
            },
            Expression::CallExpression(c) => self.lower_call(c),
            Expression::NewExpression(n) => self.lower_construct(n),
            Expression::AwaitExpression(a) => {
                let v = self.lower(&a.argument);
                self.ex(Ex::Await(v))
            }
            Expression::AssignmentExpression(a) => self.lower(&a.right),
            Expression::SequenceExpression(s) => s.expressions.last().map_or(EX_UNKNOWN, |e| self.lower(e)),
            Expression::ImportMeta(_) => {
                let t = self.ty(Ty::Global(nm("ImportMeta"), Box::new([])));
                self.ex(Ex::As(t))
            }
            Expression::ConditionalExpression(c) => {
                let from = self.compared.len();
                self.guards(&c.test);
                let a = self.while_known(&c.test, true, from, |x| x.lower(&c.consequent));
                let b = self.while_known(&c.test, false, from, |x| x.lower(&c.alternate));
                self.ex(Ex::OneOf(Box::new([a, b])))
            }
            Expression::LogicalExpression(l) => {
                let left = self.lower(&l.left);
                let right = match l.operator {
                    LogicalOperator::Coalesce => self.lower(&l.right),
                    op => {
                        let from = self.compared.len();
                        self.guards(&l.left);
                        self.while_known(&l.left, op.is_and(), from, |x| x.lower(&l.right))
                    }
                };
                let mut v = Box::new([left, right]);
                if l.operator.is_and() {
                    v[0] = self.ex(Ex::Falsy(v[0]));
                }
                // `x ?? {}` is an `x` if there always is one.
                if !l.operator.is_and()
                    && let Ex::Obj(s) = self.f.exs[v[1] as usize]
                {
                    self.f.shapes[s as usize].cast = true;
                }
                self.ex(Ex::OneOf(v))
            }
            Expression::ArrayExpression(a) => {
                let v = a
                    .elements
                    .iter()
                    .map(|el| match el {
                        ArrayExpressionElement::SpreadElement(s) => {
                            let v = self.lower(&s.argument);
                            self.ex(Ex::Elem(v))
                        }
                        el => el.as_expression().map_or(EX_PRIM, |e| self.lower(e)),
                    })
                    .collect();
                self.ex(Ex::Array(v))
            }
            Expression::ObjectExpression(o) => {
                let s = self.shape_at(o.span.start);
                self.ex(Ex::Obj(s))
            }
            Expression::ArrowFunctionExpression(f) => {
                let fx = self.func_at(f.span.start);
                self.ex(Ex::Fn(fx))
            }
            Expression::FunctionExpression(f) => {
                let fx = self.func_at(f.span.start);
                self.ex(Ex::Fn(fx))
            }
            Expression::ClassExpression(c) => {
                let d = self.class_def(c, None);
                self.ex(Ex::Class(d))
            }
            Expression::TSAsExpression(a) => {
                // `as const` keeps the value's own shape.
                if matches!(&a.type_annotation, TSType::TSTypeReference(r)
                    if matches!(&r.type_name, TSTypeName::IdentifierReference(i) if i.name == "const"))
                {
                    return self.lower(&a.expression);
                }
                let t = self.lower_ty(&a.type_annotation);
                let v = self.lower(&a.expression);
                self.give(v, Ctx::Ty(t), u32::MAX);
                self.cast(v);
                self.ex(Ex::As(t))
            }
            Expression::TSTypeAssertion(a) => {
                let t = self.lower_ty(&a.type_annotation);
                let v = self.lower(&a.expression);
                self.give(v, Ctx::Ty(t), u32::MAX);
                self.cast(v);
                self.ex(Ex::As(t))
            }
            Expression::TSSatisfiesExpression(a) => {
                let v = self.lower(&a.expression);
                let t = self.lower_ty(&a.type_annotation);
                self.give(v, Ctx::Ty(t), a.span.start);
                v
            }
            Expression::TSNonNullExpression(a) => self.lower(&a.expression),
            Expression::TSInstantiationExpression(a) => self.lower(&a.expression),
            Expression::ParenthesizedExpression(p) => self.lower(&p.expression),
            Expression::ImportExpression(i) => match &i.source {
                Expression::StringLiteral(s) => {
                    let s = self.spec(js(&s.value));
                    let m = self.ex(Ex::Module(s));
                    m
                }
                _ => EX_UNKNOWN,
            },
            _ => EX_UNKNOWN,
        }
    }

    fn lower_static(&mut self, m: &StaticMemberExpression) -> ExId {
        if let Some(&id) = self.ex_memo.get(&(m.span.start, m.span.end)) {
            return id;
        }
        let mut o = self.lower(&m.object);
        if let Ex::Sym(s) = self.f.exs[o as usize] {
            o = self.sorted(s, o).unwrap_or(o);
        }
        let id = self.ex(Ex::Member(o, nm(&m.property.name.as_str())));
        self.ex_memo.insert((m.span.start, m.span.end), id);
        id
    }

    fn shape_at(&mut self, start: u32) -> ShapeIx {
        if let Some(&s) = self.shape_memo.get(&start) {
            return s;
        }
        let ix = self.f.shapes.len() as u32;
        let line = self.line(start);
        self.f.shapes.push(Shape { line, ..Shape::default() });
        self.shape_memo.insert(start, ix);
        ix
    }

    // ── Types ─────────────────────────────────────────────────────────────

    fn lower_tn(&mut self, n: &TSTypeName, args: Box<[TyId]>) -> TyId {
        match n {
            TSTypeName::IdentifierReference(i) => match self.sym_of(i) {
                Some(s) => self.ty(Ty::Sym(s, args)),
                None => self.ty(Ty::Global(nm(&i.name), args)),
            },
            TSTypeName::QualifiedName(q) => {
                let l = self.lower_tn(&q.left, Box::new([]));
                self.ty(Ty::Qual(l, nm(&q.right.name), args))
            }
            TSTypeName::ThisExpression(_) => self.ty(Ty::This(self.this)),
        }
    }

    fn tn_expr(&mut self, n: &TSTypeName) -> ExId {
        match n {
            TSTypeName::IdentifierReference(i) => match self.sym_of(i) {
                Some(s) => self.ex(Ex::Sym(s)),
                None => self.ex(Ex::Global(nm(&i.name))),
            },
            TSTypeName::QualifiedName(q) => {
                let l = self.tn_expr(&q.left);
                self.ex(Ex::Member(l, nm(&q.right.name.as_str())))
            }
            TSTypeName::ThisExpression(_) => self.ex(Ex::This(self.this)),
        }
    }

    fn lower_ty(&mut self, t: &TSType) -> TyId {
        match t {
            TSType::TSStringKeyword(_) | TSType::TSTemplateLiteralType(_) => self.ty(Ty::Str),
            TSType::TSLiteralType(l) => match &l.literal {
                TSLiteral::StringLiteral(s) => self.ty(Ty::Lit(nm(js(&s.value)))),
                TSLiteral::TemplateLiteral(_) => self.ty(Ty::Str),
                TSLiteral::BooleanLiteral(b) => {
                    let t = self.ty(Ty::Prim);
                    self.f.truths.insert(t, b.value);
                    t
                }
                _ => TY_PRIM,
            },
            TSType::TSBigIntKeyword(_)
            | TSType::TSBooleanKeyword(_)
            | TSType::TSNeverKeyword(_)
            | TSType::TSNullKeyword(_)
            | TSType::TSNumberKeyword(_)
            | TSType::TSSymbolKeyword(_)
            | TSType::TSUndefinedKeyword(_)
            | TSType::TSVoidKeyword(_) => TY_PRIM,
            TSType::TSTypePredicate(p) => match &p.type_annotation {
                Some(t) => {
                    let t = self.lower_ty(&t.type_annotation);
                    self.ty(Ty::Guard(t))
                }
                None => TY_PRIM,
            },
            TSType::TSArrayType(a) => {
                let e = self.lower_ty(&a.element_type);
                self.ty(Ty::Array(e))
            }
            TSType::TSTupleType(a) => {
                let v = a
                    .element_types
                    .iter()
                    .map(|e| match e {
                        TSTupleElement::TSOptionalType(o) => self.lower_ty(&o.type_annotation),
                        TSTupleElement::TSRestType(r) => {
                            let t = match &r.type_annotation {
                                TSType::TSNamedTupleMember(n) => n.element_type.as_ts_type().map_or(TY_UNKNOWN, |t| self.lower_ty(t)),
                                t => self.lower_ty(t),
                            };
                            self.ty(Ty::Spread(t))
                        }
                        TSTupleElement::TSNamedTupleMember(n) => n.element_type.as_ts_type().map_or(TY_UNKNOWN, |t| self.lower_ty(t)),
                        e => e.as_ts_type().map_or(TY_UNKNOWN, |t| self.lower_ty(t)),
                    })
                    .collect();
                self.ty(Ty::Tuple(v))
            }
            TSType::TSUnionType(u) => {
                let v = u.types.iter().map(|t| self.lower_ty(t)).collect();
                self.ty(Ty::Union(v))
            }
            TSType::TSIntersectionType(u) => {
                let v = u.types.iter().map(|t| self.lower_ty(t)).collect();
                self.ty(Ty::Inter(v))
            }
            TSType::TSConditionalType(c) => {
                let v = [&c.check_type, &c.extends_type, &c.true_type, &c.false_type].map(|t| self.lower_ty(t));
                self.ty(Ty::Cond(v))
            }
            TSType::TSMappedType(m) => {
                // `{ [K in keyof T]: ... T[K] ... }` has the members of `T`.
                let v = match &m.type_annotation {
                    Some(t) => self.lower_ty(t),
                    None => TY_UNKNOWN,
                };
                let c = self.lower_ty(&m.constraint);
                match (Self::sym_ix(&m.key), &m.name_type) {
                    (Some(k), None) => {
                        self.f.syms[k as usize].src = SymSrc::TypeParam(Some(c), None);
                        if let Ty::Keyof(_) = self.f.tys[c as usize]
                            && let Ty::IndexTy(obj, key) = self.f.tys[v as usize]
                            && matches!(self.f.tys[key as usize], Ty::Sym(s, _) if s == k)
                        {
                            return obj;
                        }
                        self.ty(Ty::MapOver(k, c, v))
                    }
                    _ => self.ty(Ty::Mapped(v)),
                }
            }
            TSType::TSParenthesizedType(p) => self.lower_ty(&p.type_annotation),
            TSType::TSTypeOperatorType(o) => match o.operator {
                TSTypeOperatorOperator::Readonly => self.lower_ty(&o.type_annotation),
                TSTypeOperatorOperator::Keyof => {
                    let t = self.lower_ty(&o.type_annotation);
                    self.ty(Ty::Keyof(t))
                }
                _ => TY_PRIM,
            },
            TSType::TSThisType(_) => self.ty(Ty::This(self.this)),
            TSType::TSTypeReference(r) => {
                let args = self.lower_targs(&r.type_arguments);
                self.lower_tn(&r.type_name, args)
            }
            TSType::TSTypeQuery(q) => match &q.expr_name {
                TSTypeQueryExprName::TSImportType(i) => {
                    let s = self.spec(js(&i.source.value));
                    match &i.qualifier {
                        Some(TSImportTypeQualifier::Identifier(n)) => {
                            let m = self.ex(Ex::Module(s));
                            let e = self.ex(Ex::Member(m, nm(&n.name)));
                            self.ty(Ty::Typeof(e))
                        }
                        Some(_) => TY_UNKNOWN,
                        None => self.ty(Ty::Module(s, None)),
                    }
                }
                n => match n.as_ts_type_name() {
                    Some(n) => {
                        let e = self.tn_expr(n);
                        self.ty(Ty::Typeof(e))
                    }
                    None => TY_UNKNOWN,
                },
            },
            TSType::TSImportType(i) => {
                let s = self.spec(js(&i.source.value));
                let q = match &i.qualifier {
                    Some(TSImportTypeQualifier::Identifier(n)) => Some(nm(&n.name)),
                    _ => None,
                };
                self.ty(Ty::Module(s, q))
            }
            TSType::TSIndexedAccessType(i) => {
                let o = self.lower_ty(&i.object_type);
                match &i.index_type {
                    TSType::TSLiteralType(l) => match &l.literal {
                        TSLiteral::StringLiteral(s) => self.ty(Ty::Index(o, Some(nm(js(&s.value))))),
                        TSLiteral::NumericLiteral(n) => self.ty(Ty::Index(o, Some(nm(&n.value.to_string())))),
                        _ => self.ty(Ty::Index(o, None)),
                    },
                    TSType::TSNumberKeyword(_) | TSType::TSStringKeyword(_) => self.ty(Ty::Index(o, None)),
                    k => {
                        let k = self.lower_ty(k);
                        self.ty(Ty::IndexTy(o, k))
                    }
                }
            }
            TSType::TSFunctionType(f) => {
                let fx = self.func_at(f.span.start);
                self.params(fx, f.span.start, &f.params);
                let r = self.lower_ty(&f.return_type.type_annotation);
                let tparams = self.tparams(&f.type_parameters);
                let func = &mut self.f.funcs[fx as usize];
                func.ret = Some(r);
                func.tparams = tparams;
                self.ty(Ty::Fn(fx))
            }
            TSType::TSInferType(i) => match Self::sym_ix(&i.type_parameter.name) {
                Some(s) => {
                    self.f.syms[s as usize].src = SymSrc::TypeParam(None, None);
                    self.ty(Ty::Infer(s))
                }
                None => TY_UNKNOWN,
            },
            TSType::TSTypeLiteral(l) => {
                let s = self.shape_at(l.span.start);
                self.ty(Ty::Shape(s))
            }
            _ => TY_UNKNOWN,
        }
    }

    fn tparams(&self, t: &Option<oxc_allocator::Box<'_, TSTypeParameterDeclaration<'_>>>) -> Vec<SymIx> {
        t.iter().flat_map(|t| t.params.iter()).filter_map(|p| Self::sym_ix(&p.name)).collect()
    }

    // ── Members ───────────────────────────────────────────────────────────

    fn owner_def(&self, shape: ShapeIx) -> Option<DefIx> {
        self.f.shapes[shape as usize].owner
    }

    fn member_def(&mut self, shape: ShapeIx, name: &str, kind: Kind, key: Span, span: Span) -> DefIx {
        self.side_def(shape, name, kind, key, span, false)
    }

    /// On the static side of a class, or on its instances.
    fn side_def(&mut self, shape: ShapeIx, name: &str, kind: Kind, key: Span, span: Span, is_static: bool) -> DefIx {
        // Overloaded signatures collapse onto the first one.
        if let Some(d) = self.f.shapes[shape as usize]
            .members
            .iter()
            .find(|m| m.name == nm(name) && m.is_static == is_static && m.def.is_some_and(|d| self.f.defs[d as usize].kind == kind))
            .and_then(|m| m.def)
        {
            let (line, end_line) = (self.line(key.start), self.line(span.end.saturating_sub(1)));
            let def = &mut self.f.defs[d as usize];
            if def.name_pos != key.start {
                def.more_lines.push(line);
                def.end = def.end.max(span.end);
                def.end_line = def.end_line.max(end_line);
            }
            return d;
        }
        let d = self.new_def(name, kind, key.start, span, None);
        let owner = self.owner_def(shape);
        let def = &mut self.f.defs[d as usize];
        def.owner = owner;
        def.parent = owner.or(def.parent);
        d
    }

    /// A member's name. A shape with a name that cannot be read is open.
    /// In a type or class `[KEY]` has to be a constant symbol or text.
    fn key(&mut self, shape: ShapeIx, k: &PropertyKey) -> Option<Str> {
        let open = self.f.shapes[shape as usize].open;
        let n = self.literal_key(shape, k);
        if matches!(k.as_expression(), Some(Expression::Identifier(_))) {
            self.f.shapes[shape as usize].open = open;
        }
        n
    }

    fn literal_key(&mut self, shape: ShapeIx, k: &PropertyKey) -> Option<Str> {
        let n = key_name(k);
        // `[Symbol.iterator]` and `[emitter.errorSymbol]` are not reached by a name.
        let symbol = k.as_expression().is_some_and(|e| {
            matches!(e, Expression::StaticMemberExpression(m) if m.property.name.ends_with("Symbol"))
                || !matches!(e, Expression::Identifier(_)) && root_ident(e) == Some("Symbol")
        });
        if n.as_ref().is_none_or(|n| n.starts_with('[')) && !symbol {
            self.f.shapes[shape as usize].open = true;
        }
        n
    }

    fn signatures(&mut self, shape: ShapeIx, sigs: &[TSSignature]) {
        for s in sigs {
            match s {
                TSSignature::TSPropertySignature(p) => {
                    let Some(name) = self.key(shape, &p.key) else {
                        continue;
                    };
                    let ty = p.type_annotation.as_ref().map(|t| self.lower_ty(&t.type_annotation));
                    let kind = match p.type_annotation.as_ref().map(|t| &t.type_annotation) {
                        Some(TSType::TSFunctionType(_)) => Kind::Method,
                        _ => Kind::Property,
                    };
                    let d = self.member_def(shape, &name, kind, p.key.span(), p.span);
                    self.f.defs[d as usize].ty = ty;
                    self.f.shapes[shape as usize].members.push(Member {
                        name: nm(&name),
                        is_static: false,
                        accessor: false,
                        optional: p.optional,
                        def: Some(d),
                        ty,
                        ex: None,
                    });
                }
                TSSignature::TSMethodSignature(m) => {
                    let Some(name) = self.key(shape, &m.key) else {
                        continue;
                    };
                    let d = self.member_def(shape, &name, Kind::Method, m.key.span(), m.span);
                    let fx = self.func_at(m.span.start);
                    self.params(fx, m.span.start, &m.params);
                    let ret = m.return_type.as_ref().map(|t| self.lower_ty(&t.type_annotation));
                    self.f.funcs[fx as usize].ret = ret;
                    self.f.funcs[fx as usize].tparams = self.tparams(&m.type_parameters);
                    self.add_func(d, fx, false);
                    self.f.shapes[shape as usize].members.push(Member {
                        name: nm(&name),
                        is_static: false,
                        accessor: m.kind == TSMethodSignatureKind::Get,
                        optional: m.optional,
                        def: Some(d),
                        ty: None,
                        ex: None,
                    });
                }
                TSSignature::TSIndexSignature(i) => {
                    let t = self.lower_ty(&i.type_annotation.type_annotation);
                    let sh = &mut self.f.shapes[shape as usize];
                    let by_number = matches!(i.parameter.type_annotation.type_annotation, TSType::TSNumberKeyword(_));
                    // One for any name says more than one for numbers.
                    if sh.index.is_none() || !by_number {
                        (sh.index, sh.by_number) = (Some(t), by_number);
                    }
                }
                TSSignature::TSCallSignatureDeclaration(c) => {
                    let fx = self.func_at(c.span.start);
                    self.params(fx, c.span.start, &c.params);
                    let ret = c.return_type.as_ref().map(|t| self.lower_ty(&t.type_annotation));
                    self.f.funcs[fx as usize].ret = ret;
                    self.f.funcs[fx as usize].tparams = self.tparams(&c.type_parameters);
                    self.f.shapes[shape as usize].calls.push(fx);
                }
                TSSignature::TSConstructSignatureDeclaration(c) => {
                    let fx = self.func_at(c.span.start);
                    self.params(fx, c.span.start, &c.params);
                    let ret = c.return_type.as_ref().map(|t| self.lower_ty(&t.type_annotation));
                    self.f.funcs[fx as usize].ret = ret;
                    self.f.funcs[fx as usize].tparams = self.tparams(&c.type_parameters);
                    self.f.shapes[shape as usize].news.push(fx);
                }
            }
        }
    }

    fn class_def(&mut self, c: &Class, name: Option<(&str, u32, Option<SymIx>)>) -> DefIx {
        if let Some(&d) = self.class_memo.get(&c.span.start) {
            return d;
        }
        let (n, pos, sym) = match (&c.id, name) {
            (_, Some(n)) => n,
            (Some(id), None) => (id.name.as_str(), id.span.start, Self::sym_ix(id)),
            (None, None) => ("(anonymous class)", c.span.start, None),
        };
        let d = self.new_def(n, Kind::Class, pos, c.span, sym);
        self.class_memo.insert(c.span.start, d);
        let shape = match self.f.defs[d as usize].shape {
            Some(s) => s,
            None => self.shape_at(c.body.span.start),
        };
        self.f.shapes[shape as usize].owner = Some(d);
        self.f.defs[d as usize].shape = Some(shape);
        self.f.defs[d as usize].tparams = self.tparams(&c.type_parameters);
        d
    }

    fn with_def<R>(&mut self, d: Option<DefIx>, f: impl FnOnce(&mut Self) -> R) -> R {
        let next = d.or(self.cur);
        let prev = std::mem::replace(&mut self.cur, next);
        let exp = std::mem::replace(&mut self.exported, false);
        self.depth += 1;
        let r = f(self);
        self.depth -= 1;
        self.exported = exp;
        self.cur = prev;
        r
    }

    fn mark(&mut self, e: &Expression, k: RefKind) {
        let s = match e {
            Expression::TSNonNullExpression(n) => n.expression.span(),
            Expression::TSInstantiationExpression(n) => n.expression.span(),
            e => e.span(),
        };
        self.kind_at.insert((s.start, s.end), k);
    }

    fn role(&self, s: Span) -> RefKind {
        self.kind_at.get(&(s.start, s.end)).copied().unwrap_or(RefKind::Use)
    }

    fn finish(mut self) -> FileFacts {
        for s in &self.declared {
            // `Number` is what `size` accepts, not what it is.
            self.f.shapes[*s as usize].members.iter_mut().for_each(|m| m.ex = None);
        }
        // The last of several overloads is the one with the body: that one decides.
        let mut last: FxHashMap<DefIx, bool> = FxHashMap::default();
        for (d, line, exported) in self.declared_fns.iter().rev() {
            if last.entry(*d).or_insert(*exported) != exported {
                let what = format!("`{}` is exported in some of its declarations and not in others", self.f.defs[*d as usize].name);
                self.f.uneven.push((*line, what));
            }
        }
        // References to plain locals can never point at a definition.
        let syms = &self.f.syms;
        let exs = &self.f.exs;
        let tys = &self.f.tys;
        let keep = |s: SymIx| {
            let s = &syms[s as usize];
            !s.defs.is_empty() || matches!(s.src, SymSrc::Import(..))
        };
        self.f.refs.retain(|r| match r.target {
            Target::Ex(e) => match exs[e as usize] {
                Ex::Sym(s) => keep(s),
                _ => true,
            },
            Target::Ty(t) => match tys[t as usize] {
                Ty::Sym(s, _) => keep(s),
                _ => true,
            },
            _ => true,
        });
        // `export { local }` marks the definition as exported.
        let named: Vec<SymIx> = self.f.exports.iter().filter_map(|(_, e)| if let Export::Sym(s) = e { Some(*s) } else { None }).collect();
        for s in named {
            for d in self.f.syms[s as usize].defs.clone() {
                self.f.defs[d as usize].exported = true;
            }
        }
        let _ = self.text;
        self.f
    }

    fn export_sym(&mut self, b: &BindingIdentifier) {
        if self.exported
            && let Some(s) = Self::sym_ix(b)
        {
            self.f.exports.push((nm(&b.name), Export::Sym(s)));
        }
    }

    fn export_pattern(&mut self, p: &BindingPattern) {
        match p {
            BindingPattern::BindingIdentifier(b) => self.export_sym(b),
            BindingPattern::AssignmentPattern(a) => self.export_pattern(&a.left),
            BindingPattern::ObjectPattern(o) => o.properties.iter().for_each(|p| self.export_pattern(&p.value)),
            BindingPattern::ArrayPattern(a) => {
                a.elements.iter().filter_map(|e| e.as_binding_pattern()).for_each(|p| self.export_pattern(p))
            }
        }
    }
}

/// String literals may hold lone surrogates; such names never match anything.
fn js<'b>(s: &'b oxc_str::JSStr<'_>) -> &'b str {
    s.as_str().unwrap_or("")
}

fn key_name(k: &PropertyKey) -> Option<Str> {
    if let PropertyKey::PrivateIdentifier(p) = k {
        return Some(format!("#{}", p.name).into());
    }
    // `[DRAFT_STATE]: ...`, a member named by a constant.
    if let Some(Expression::Identifier(i)) = k.as_expression() {
        return Some(format!("[{}]", i.name).into());
    }
    k.static_name().and_then(|n| n.as_str().map(Into::into))
}

/// Where the inside of a value starts: a function's body, or the value itself.
fn value_body(e: &Expression) -> u32 {
    match e {
        Expression::ArrowFunctionExpression(f) => f.body.span().start,
        Expression::FunctionExpression(f) => f.body.as_ref().map_or(f.span.start, |b| b.span.start),
        Expression::ClassExpression(c) => c.body.span.start,
        e => e.span().start,
    }
}

pub fn is_test_path(p: &str) -> bool {
    let file = p.rsplit('/').next().unwrap_or(p);
    let dirs = &p[..p.len() - file.len()];
    crate::plain::is_plain(file) && crate::plain::is_test(file, dirs)
        || file.contains(".test.")
        || file.contains(".spec.")
        || file.contains("-test.")
        || file.contains(".cy.")
        || file.starts_with("test_")
        || file.ends_with("_test.go")
        || file.ends_with("_test.py")
        || file == "conftest.py"
        || dirs.split('/').any(|d| matches!(d, "test" | "tests" | "__tests__" | "e2e" | "spec" | "testing"))
        || crate::c::is_c(file) && crate::c::is_test(file, dirs)
        || file.ends_with(".cs") && (file.ends_with("Tests.cs") || dirs.split('/').any(|d| d.ends_with("Tests") || d.ends_with(".Test")))
        || crate::php::is_php(file) && (file.ends_with("Test.php") || dirs.split('/').any(|d| d == "Tests"))
}

/// `it`, `test.only`, `describe.each(...)`: the name everything hangs off.
fn root_ident<'b>(e: &'b Expression) -> Option<&'b str> {
    match e {
        Expression::Identifier(i) => Some(i.name.as_str()),
        Expression::StaticMemberExpression(m) => root_ident(&m.object),
        Expression::CallExpression(c) => root_ident(&c.callee),
        _ => None,
    }
}

/// `Base` in `Object.create(Base.prototype)` or `new Base()`.
fn base_of<'b, 'a>(e: &'b Expression<'a>) -> Option<&'b Expression<'a>> {
    match strip(e) {
        Expression::NewExpression(n) => Some(&n.callee),
        Expression::CallExpression(c) => {
            let Expression::StaticMemberExpression(f) = &c.callee else {
                return None;
            };
            let Some(Expression::StaticMemberExpression(p)) = c.arguments.first().and_then(|a| a.as_expression()) else {
                return None;
            };
            (f.property.name == "create" && p.property.name == "prototype").then_some(&p.object)
        }
        _ => None,
    }
}

fn is_fn_like(e: &Expression) -> bool {
    matches!(e, Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))
}

impl<'a> Visit<'a> for X<'_> {
    // ── Definitions ───────────────────────────────────────────────────────

    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        let fx = self.func_at(f.span.start);
        let is_decl = matches!(f.r#type, FunctionType::FunctionDeclaration | FunctionType::TSDeclareFunction);
        let mut def = None;
        if is_decl {
            let (name, pos, sym) = match &f.id {
                Some(id) => {
                    self.export_sym(id);
                    (id.name.as_str(), id.span.start, Self::sym_ix(id))
                }
                None => ("default", f.span.start, None),
            };
            let d = self.new_def(name, Kind::Function, pos, f.span, sym);
            self.declared_fns.push((d, self.line(pos), self.exported));
            // The first overload carries the public signature; the body wins otherwise.
            self.add_func(d, fx, f.body.is_some());
            if let Some(b) = &f.body {
                self.f.defs[d as usize].body = Some(b.span.start);
            }
            def = Some(d);
        }
        self.params(fx, f.span.start, &f.params);
        let ret = f.return_type.as_ref().map(|t| self.lower_ty(&t.type_annotation)).or_else(|| self.doc_ret(f.span.start));
        let func = &mut self.f.funcs[fx as usize];
        func.ret = ret;
        func.is_async = f.r#async;
        func.is_gen = f.generator;
        func.has_body = f.body.is_some();
        self.f.funcs[fx as usize].tparams = self.tparams(&f.type_parameters);
        // Methods keep the `this` their class or object set up for them.
        let this = if flags.is_constructor() || flags.is_set_or_get_accessor() || self.kind_at.contains_key(&(f.span.start, u32::MAX)) {
            self.this
        } else {
            // In JavaScript any named function may be a constructor.
            match def.or_else(|| self.cur.filter(|d| self.var_fn == Some((*d, f.span.start)))) {
                Some(d) if !self.typed => ThisCtx::Inst(d),
                _ => ThisCtx::None,
            }
        };
        let prev_this = std::mem::replace(&mut self.this, this);
        self.fns.push(fx);
        self.with_def(def, |x| walk::walk_function(x, f, flags));
        self.fns.pop();
        self.this = prev_this;
    }

    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        let fx = self.func_at(f.span.start);
        self.params(fx, f.span.start, &f.params);
        let ret = f.return_type.as_ref().map(|t| self.lower_ty(&t.type_annotation)).or_else(|| self.doc_ret(f.span.start));
        let func = &mut self.f.funcs[fx as usize];
        func.ret = ret;
        func.is_async = f.r#async;
        func.has_body = true;
        self.f.funcs[fx as usize].tparams = self.tparams(&f.type_parameters);
        self.fns.push(fx);
        if let Some(e) = f.body.as_expression() {
            let from = self.compared.len();
            if ret.is_none()
                && let Some(BindingPattern::BindingIdentifier(p)) = f.params.items.first().map(|p| &p.pattern)
                && let Some(s) = Self::sym_ix(p)
            {
                self.guards(e);
                let tells = Some(self.cond(e, s)).filter(|c| !matches!(c, Cond::Other));
                self.f.funcs[fx as usize].tells = tells.map(Box::new);
            }
            self.compared.truncate(from);
            let v = self.lower(e);
            self.f.funcs[fx as usize].rets.push(v);
            self.give(v, Ctx::Ret(fx), e.span().start);
        }
        self.depth += 1;
        walk::walk_arrow_function_expression(self, f);
        self.depth -= 1;
        self.fns.pop();
    }

    fn visit_return_statement(&mut self, r: &ReturnStatement<'a>) {
        if let Some(a) = &r.argument {
            let v = self.lower(a);
            if let Some(&fx) = self.fns.last() {
                self.f.funcs[fx as usize].rets.push(v);
                self.give(v, Ctx::Ret(fx), r.span.start);
            }
        }
        walk::walk_return_statement(self, r);
    }

    fn visit_block_statement(&mut self, b: &BlockStatement<'a>) {
        self.depth += 1;
        walk::walk_block_statement(self, b);
        self.depth -= 1;
    }

    fn visit_class(&mut self, c: &Class<'a>) {
        let key = |el: &ClassElement| {
            let k = match el {
                ClassElement::MethodDefinition(m) => &m.key,
                ClassElement::PropertyDefinition(p) => &p.key,
                ClassElement::AccessorProperty(p) => &p.key,
                _ => return None,
            };
            k.private_name().map(|n| nm(n.as_str()))
        };
        self.privates.push(c.body.body.iter().filter_map(key).collect());
        self.class(c);
        self.privates.pop();
    }

    fn visit_private_field_expression(&mut self, m: &PrivateFieldExpression<'a>) {
        let o = self.lower(&m.object);
        let ex = self.ex(Ex::Member(o, nm(&format!("#{}", m.field.name))));
        let kind = self.role(m.span);
        self.push_ref(Target::Ex(ex), kind, m.field.span.start);
        let name = nm(&m.field.name);
        if !self.privates.iter().any(|p| p.contains(&name)) {
            self.f.no_private.push(m.field.span.start);
        }
        walk::walk_private_field_expression(self, m);
    }
    fn visit_method_definition(&mut self, m: &MethodDefinition<'a>) {
        let ThisCtx::Inst(c) = self.this else {
            return walk::walk_method_definition(self, m);
        };
        let md = key_name(&m.key).and_then(|n| self.find_member(c, &n));
        let this = if m.r#static { ThisCtx::Static(c) } else { ThisCtx::Inst(c) };
        let prev = std::mem::replace(&mut self.this, this);
        self.kind_at.insert((m.value.span.start, u32::MAX), RefKind::Use);
        self.with_def(md, |x| walk::walk_method_definition(x, m));
        self.this = prev;
    }

    fn visit_property_definition(&mut self, p: &PropertyDefinition<'a>) {
        let ThisCtx::Inst(c) = self.this else {
            return walk::walk_property_definition(self, p);
        };
        let pd = key_name(&p.key).and_then(|n| self.find_member(c, &n));
        let this = if p.r#static { ThisCtx::Static(c) } else { ThisCtx::Inst(c) };
        let prev = std::mem::replace(&mut self.this, this);
        self.with_def(pd, |x| walk::walk_property_definition(x, p));
        self.this = prev;
    }

    fn visit_object_expression(&mut self, o: &ObjectExpression<'a>) {
        let shape = self.shape_at(o.span.start);
        let owner = self.owner_def(shape);
        let mine = self.this_in(shape);
        let prev = std::mem::replace(&mut self.this, mine);
        let outer = prev;
        for p in &o.properties {
            match p {
                ObjectPropertyKind::SpreadProperty(s) => {
                    self.this = outer;
                    let e = self.lower(&s.argument);
                    self.f.shapes[shape as usize].spreads.push(e);
                    self.visit_expression(&s.argument);
                }
                ObjectPropertyKind::MethodProperty(m) => {
                    self.this = mine;
                    let Some(name) = self.literal_key(shape, &m.key) else {
                        self.visit_function(&m.value, ScopeFlags::Function);
                        continue;
                    };
                    let fx = self.func_at(m.value.span.start);
                    let ex = self.ex(Ex::Fn(fx));
                    // A getter is not the value, it makes it.
                    if m.kind == ObjectMethodKind::Method {
                        self.give(ex, Ctx::Prop(shape, nm(&name)), m.key.span().start);
                    }
                    self.push_ref(Target::Key(shape, nm(&name)), RefKind::Key, m.key.span().start);
                    let d = self.new_def(&name, Kind::Method, m.key.span().start, m.span, None);
                    self.f.defs[d as usize].owner = owner;
                    self.f.defs[d as usize].funcs = vec![fx];
                    self.f.defs[d as usize].body = m.value.body.as_ref().map(|b| b.span.start);
                    self.f.shapes[shape as usize].members.push(Member {
                        name: nm(&name),
                        is_static: false,
                        accessor: matches!(m.kind, ObjectMethodKind::Get),
                        optional: false,
                        def: Some(d),
                        ty: None,
                        ex: Some(ex),
                    });
                    self.kind_at.insert((m.value.span.start, u32::MAX), RefKind::Use);
                    self.with_def(Some(d), |x| x.visit_function(&m.value, ScopeFlags::Function));
                }
                ObjectPropertyKind::ObjectProperty(p) => {
                    // Arrow functions and plain values see the outer `this`.
                    self.this = outer;
                    let ex = self.lower(&p.value);
                    let mut def = None;
                    if let Some(name) = self.literal_key(shape, &p.key) {
                        self.give(ex, Ctx::Prop(shape, nm(&name)), p.key.span().start);
                        self.push_ref(Target::Key(shape, nm(&name)), RefKind::Key, p.key.span().start);
                        if is_fn_like(&p.value) || owner.is_some() {
                            let kind = if is_fn_like(&p.value) { Kind::Method } else { Kind::Property };
                            let d = self.new_def(&name, kind, p.key.span().start, p.span, None);
                            self.f.defs[d as usize].owner = owner;
                            self.f.defs[d as usize].init = Some(ex);
                            self.f.defs[d as usize].body = Some(value_body(&p.value));
                            if let Expression::ObjectExpression(inner) = &p.value {
                                let s = self.shape_at(inner.span.start);
                                self.f.shapes[s as usize].owner = Some(d);
                            }
                            def = Some(d);
                        }
                        self.f.shapes[shape as usize].members.push(Member {
                            name: nm(&name),
                            is_static: false,
                            accessor: false,
                            optional: false,
                            def,
                            ty: None,
                            ex: Some(ex),
                        });
                    } else {
                        self.give(ex, Ctx::Slot(shape), p.key.span().start);
                    }
                    if p.key.static_name().is_none() {
                        self.visit_property_key(&p.key);
                    }
                    if let Expression::FunctionExpression(f) = &p.value {
                        self.this = mine;
                        self.kind_at.insert((f.span.start, u32::MAX), RefKind::Use);
                    }
                    if def.is_some_and(|d| self.f.defs[d as usize].kind == Kind::Method) {
                        self.with_def(def, |x| x.visit_expression(&p.value));
                    } else {
                        self.visit_expression(&p.value);
                    }
                }
            }
        }
        self.this = prev;
    }

    fn visit_variable_declarator(&mut self, v: &VariableDeclarator<'a>) {
        if self.exported {
            self.export_pattern(&v.id);
        }
        if self.bind_require(v) {
            return;
        }
        self.alias(v);
        self.early(v);
        // `const isLine = isLineElement(x)`, asked later.
        if let (BindingPattern::BindingIdentifier(_), Some(e)) = (&v.id, &v.init) {
            self.guards(e);
        }
        let ty = v.type_annotation.as_ref().map(|t| self.lower_ty(&t.type_annotation)).or_else(|| self.doc_type(v.span.start));
        let mut def = None;
        if let BindingPattern::BindingIdentifier(b) = &v.id {
            let sym = Self::sym_ix(b);
            let is_class = matches!(&v.init, Some(Expression::ClassExpression(_)));
            let is_fn = v.init.as_ref().is_some_and(is_fn_like);
            if is_fn || is_class || self.depth == 0 || self.is_dts || self.space == Some(self.depth) {
                let d = if let Some(Expression::ClassExpression(c)) = &v.init {
                    self.class_def(c, Some((b.name.as_str(), b.span.start, sym)))
                } else {
                    let kind = if is_fn { Kind::Function } else { Kind::Variable };
                    self.new_def(b.name.as_str(), kind, b.span.start, v.span, sym)
                };
                if let Some(Expression::ObjectExpression(o)) = v.init.as_ref().map(strip) {
                    let s = self.shape_at(o.span.start);
                    self.f.shapes[s as usize].owner = Some(d);
                }
                def = Some(d);
            }
            let init = v.init.as_ref().map(|e| self.lower(e));
            if let (Some(t), Some(i)) = (ty, init) {
                self.give(i, Ctx::Ty(t), v.span.start);
            }
            if let Some(d) = def {
                self.f.defs[d as usize].ty = ty;
                self.f.defs[d as usize].init = init;
                if let Some(e) = &v.init {
                    self.f.defs[d as usize].body = Some(value_body(e));
                }
            }
            if let Some(s) = sym {
                self.f.syms[s as usize].src = match (ty, init) {
                    (Some(t), _) => SymSrc::Typed(t),
                    (None, Some(i)) => SymSrc::Init(i),
                    _ => SymSrc::None,
                };
            }
        } else {
            let src = match (ty, &v.init) {
                (Some(t), _) => Some(self.ex(Ex::As(t))),
                (None, Some(i)) => Some(self.lower(i)),
                _ => None,
            };
            if let Some(src) = src {
                self.bind_pattern(&v.id, src);
            }
        }
        if let (Some(d), Some(Expression::FunctionExpression(f))) = (def, v.init.as_ref()) {
            self.var_fn = Some((d, f.span.start));
        }
        let is_scope = def.is_some_and(|d| self.f.defs[d as usize].kind != Kind::Variable);
        if is_scope {
            self.with_def(def, |x| walk::walk_variable_declarator(x, v));
        } else if def.is_some() {
            // Module-level value: attribute references to it, but keep module depth.
            let prev = std::mem::replace(&mut self.cur, def);
            let exp = std::mem::replace(&mut self.exported, false);
            walk::walk_variable_declarator(self, v);
            self.exported = exp;
            self.cur = prev;
        } else {
            walk::walk_variable_declarator(self, v);
        }
    }

    fn visit_for_of_statement(&mut self, f: &ForOfStatement<'a>) {
        self.depth += 1;
        walk::walk_for_of_statement(self, f);
        self.depth -= 1;
        if let ForStatementLeft::VariableDeclaration(d) = &f.left
            && let Some(v) = d.declarations.first()
        {
            let xs = self.lower(&f.right);
            let el = self.ex(Ex::Elem(xs));
            self.bind_pattern(&v.id, el);
        }
    }

    fn visit_ts_interface_declaration(&mut self, i: &TSInterfaceDeclaration<'a>) {
        self.export_sym(&i.id);
        let d = self.new_def(i.id.name.as_str(), Kind::Interface, i.id.span.start, i.span, Self::sym_ix(&i.id));
        let shape = match self.f.defs[d as usize].shape {
            Some(s) => s,
            None => self.shape_at(i.body.span.start),
        };
        self.f.shapes[shape as usize].owner = Some(d);
        self.f.defs[d as usize].shape = Some(shape);
        // Declared twice, it has one list of type parameters under two sets of names.
        let mine = self.tparams(&i.type_parameters);
        let same: Vec<(SymIx, SymIx)> =
            self.f.defs[d as usize].tparams.iter().copied().zip(mine.iter().copied()).filter(|(a, b)| a != b).collect();
        if same.is_empty() {
            self.f.defs[d as usize].tparams = mine;
        }
        for h in &i.extends {
            let args = self.lower_targs(&h.type_arguments);
            let b = self.lower_tn(&h.type_name, args);
            self.f.defs[d as usize].bases.push(b);
        }
        let prev = std::mem::replace(&mut self.this, ThisCtx::Inst(d));
        self.with_def(Some(d), |x| {
            x.signatures(shape, &i.body.body);
            walk::walk_ts_interface_declaration(x, i)
        });
        for (first, other) in same {
            let t = self.ty(Ty::Sym(first, Box::default()));
            self.f.syms[other as usize].src = SymSrc::AliasTy(t);
        }
        self.this = prev;
    }

    fn visit_ts_type_alias_declaration(&mut self, t: &TSTypeAliasDeclaration<'a>) {
        self.export_sym(&t.id);
        let d = self.new_def(t.id.name.as_str(), Kind::Type, t.id.span.start, t.span, Self::sym_ix(&t.id));
        if let TSType::TSTypeLiteral(l) = &t.type_annotation {
            let s = self.shape_at(l.span.start);
            self.f.shapes[s as usize].owner = Some(d);
        }
        let ty = self.lower_ty(&t.type_annotation);
        self.f.defs[d as usize].ty = Some(ty);
        self.f.defs[d as usize].tparams = self.tparams(&t.type_parameters);
        self.with_def(Some(d), |x| walk::walk_ts_type_alias_declaration(x, t));
    }

    fn visit_ts_namespace_declaration(&mut self, n: &TSNamespaceDeclaration<'a>) {
        self.export_sym(&n.id);
        let d = self.new_def(n.id.name.as_str(), Kind::Namespace, n.id.span.start, n.span, Self::sym_ix(&n.id));
        let shape = match self.f.defs[d as usize].shape {
            Some(s) => s,
            None => self.shape_at(n.span.start),
        };
        self.f.shapes[shape as usize].owner = Some(d);
        self.f.defs[d as usize].shape = Some(shape);
        let space = self.space.replace(self.depth + 1);
        self.with_def(Some(d), |x| walk::walk_ts_namespace_declaration(x, n));
        self.space = space;
        let TSNamespaceDeclarationBody::TSModuleBlock(b) = &n.body else {
            // `namespace a.b {}`
            self.f.shapes[shape as usize].open = true;
            return;
        };
        // `namespace Emitter { export { internal as Emitter } }`
        for s in
            b.body.iter().filter_map(|s| if let Statement::ExportNamedDeclaration(e) = s { Some(&e.specifiers) } else { None }).flatten()
        {
            if let ModuleExportName::IdentifierReference(r) = &s.local
                && let Some(sym) = self.sym_of(r)
            {
                let ex = Some(self.ex(Ex::Sym(sym)));
                let name = nm(&s.exported.name());
                let m = Member { name, is_static: true, accessor: false, optional: false, def: None, ty: None, ex };
                self.f.shapes[shape as usize].members.push(m);
            }
        }
        // `export import Mark = Text.Mark`, `export const { a } = b`: more than is listed here.
        let vague = |s: &Statement| match s {
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::VariableDeclaration(v) => v.declarations.iter().any(|v| !matches!(v.id, BindingPattern::BindingIdentifier(_))),
                Declaration::TSImportEqualsDeclaration(_) => true,
                _ => false,
            },
            Statement::TSImportEqualsDeclaration(_) => n.declare || self.is_dts,
            Statement::ExportAllDeclaration(_) | Statement::TSExportAssignment(_) => true,
            Statement::ExportNamedDeclaration(e) => {
                e.specifiers.iter().any(|s| !matches!(&s.local, ModuleExportName::IdentifierReference(r) if self.sym_of(r).is_some()))
            }
            _ => false,
        };
        self.f.shapes[shape as usize].open |= b.body.iter().any(vague);
        for (name, def) in self.block_defs(&b.body, n.declare || self.is_dts) {
            self.f.shapes[shape as usize].members.push(Member {
                name,
                is_static: true,
                accessor: false,
                optional: false,
                def: Some(def),
                ty: None,
                ex: None,
            });
        }
    }

    fn visit_ts_external_module_declaration(&mut self, m: &TSExternalModuleDeclaration<'a>) {
        walk::walk_ts_external_module_declaration(self, m);
        let Some(b) = &m.body else { return };
        let spec = self.spec(js(&m.id.value));
        for (_, d) in self.block_defs(&b.body, true) {
            self.f.ambient.push((Some(spec.clone()), d));
        }
    }

    fn visit_ts_global_declaration(&mut self, g: &TSGlobalDeclaration<'a>) {
        walk::walk_ts_global_declaration(self, g);
        for (_, d) in self.block_defs(&g.body.body, true) {
            self.f.ambient.push((None, d));
        }
    }

    fn visit_ts_type_literal(&mut self, l: &TSTypeLiteral<'a>) {
        let s = self.shape_at(l.span.start);
        self.signatures(s, &l.members);
        walk::walk_ts_type_literal(self, l);
    }

    fn visit_ts_type_parameter(&mut self, t: &TSTypeParameter<'a>) {
        let c = t.constraint.as_ref().map(|c| self.lower_ty(c));
        let d = t.default.as_ref().map(|c| self.lower_ty(c));
        if let Some(s) = Self::sym_ix(&t.name) {
            self.f.syms[s as usize].src = SymSrc::TypeParam(c, d);
        }
        walk::walk_ts_type_parameter(self, t);
    }

    fn visit_ts_enum_declaration(&mut self, e: &TSEnumDeclaration<'a>) {
        self.export_sym(&e.id);
        let d = self.new_def(e.id.name.as_str(), Kind::Enum, e.id.span.start, e.span, Self::sym_ix(&e.id));
        let shape = self.shape_at(e.body.span.start);
        self.f.shapes[shape as usize].owner = Some(d);
        self.f.defs[d as usize].shape = Some(shape);
        for m in &e.body.members {
            let name: Str = match &m.id {
                TSEnumMemberName::Identifier(i) => i.name.as_str().into(),
                TSEnumMemberName::String(s) | TSEnumMemberName::ComputedString(s) => js(&s.value).into(),
                TSEnumMemberName::ComputedTemplateString(_) => continue,
            };
            let md = self.with_def(Some(d), |x| x.new_def(&name, Kind::Property, m.span.start, m.span, None));
            self.f.defs[md as usize].owner = Some(d);
            self.f.shapes[shape as usize].members.push(Member {
                name: nm(&name),
                is_static: true,
                accessor: false,
                optional: false,
                def: Some(md),
                ty: Some(TY_PRIM),
                ex: None,
            });
        }
        self.with_def(Some(d), |x| walk::walk_ts_enum_declaration(x, e));
    }

    // ── Modules ───────────────────────────────────────────────────────────

    fn visit_import_declaration(&mut self, i: &ImportDeclaration<'a>) {
        let spec = self.spec(js(&i.source.value));
        self.whole(&spec, RefKind::Import, i.source.span.start);
        for s in i.specifiers.iter().flatten() {
            let (local, name, pos) = match s {
                ImportDeclarationSpecifier::ImportSpecifier(s) => {
                    let n = s.imported.name();
                    let name = if n == "default" { ImportName::Default } else { ImportName::Named(nm(&n)) };
                    (&s.local, name, s.imported.span().start)
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => (&s.local, ImportName::Default, s.span.start),
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => (&s.local, ImportName::Namespace, s.span.start),
            };
            let refname = match &name {
                ImportName::Named(n) => Some(*n),
                ImportName::Default => Some(nm("default")),
                ImportName::Namespace | ImportName::Require | ImportName::Sub(..) => None,
            };
            if let Some(n) = refname {
                self.f.spec_refs.push((spec.clone(), n));
                let ix = self.f.spec_refs.len() as u32 - 1;
                self.push_ref(Target::Spec(ix), RefKind::Import, pos);
                if local.span.start != pos {
                    self.push_ref(Target::Spec(ix), RefKind::Import, local.span.start);
                }
            }
            if let Some(s) = Self::sym_ix(local) {
                self.f.syms[s as usize].src = SymSrc::Import(spec.clone(), name);
            }
        }
    }

    fn visit_ts_import_equals_declaration(&mut self, i: &TSImportEqualsDeclaration<'a>) {
        self.export_sym(&i.id);
        let Some(s) = Self::sym_ix(&i.id) else { return };
        match &i.module_reference {
            TSModuleReference::ExternalModuleReference(m) => {
                let spec = self.spec(js(&m.expression.value));
                let e = self.ex(Ex::Module(spec));
                self.f.syms[s as usize].src = SymSrc::Init(e);
            }
            TSModuleReference::IdentifierReference(r) => {
                let t = match self.sym_of(r) {
                    Some(s) => self.ty(Ty::Sym(s, Box::new([]))),
                    None => TY_UNKNOWN,
                };
                self.f.syms[s as usize].src = SymSrc::AliasTy(t);
            }
            TSModuleReference::QualifiedName(q) => {
                let l = self.lower_tn(&q.left, Box::new([]));
                let t = self.ty(Ty::Qual(l, nm(&q.right.name), Box::new([])));
                self.f.syms[s as usize].src = SymSrc::AliasTy(t);
            }
        }
    }

    fn visit_export_declaration(&mut self, e: &ExportDeclaration<'a>) {
        // `export` inside a namespace is not a module export.
        if self.depth == 0 {
            self.exported = true;
        }
        walk::walk_export_declaration(self, e);
        self.exported = false;
    }

    fn visit_export_named_declaration(&mut self, e: &ExportNamedDeclaration<'a>) {
        for s in &e.specifiers {
            if let ModuleExportName::IdentifierReference(r) = &s.local
                && self.sym_of(r).is_none()
            {
                let ex = self.ex(Ex::Global(nm(&r.name)));
                if self.depth == 0 {
                    self.f.exports.push((nm(&s.exported.name()), Export::Ex(ex)));
                }
                self.push_ref(Target::Ex(ex), RefKind::Export, r.span.start);
            }
            if let ModuleExportName::IdentifierReference(r) = &s.local
                && let Some(sym) = self.sym_of(r)
            {
                // In a namespace it exports from that.
                if self.depth == 0 {
                    self.f.exports.push((nm(&s.exported.name()), Export::Sym(sym)));
                }
                let ex = self.ex(Ex::Sym(sym));
                self.push_ref(Target::Ex(ex), RefKind::Export, r.span.start);
                if s.exported.span().start != r.span.start {
                    self.push_ref(Target::Ex(ex), RefKind::Export, s.exported.span().start);
                }
            }
        }
    }

    fn visit_export_from_declaration(&mut self, e: &ExportFromDeclaration<'a>) {
        let spec = self.spec(js(&e.source.value));
        self.whole(&spec, RefKind::Export, e.source.span.start);
        for s in &e.specifiers {
            let local = nm(&s.local.name());
            self.f.exports.push((nm(&s.exported.name()), Export::From(spec.clone(), local)));
            self.f.spec_refs.push((spec.clone(), local));
            let ix = self.f.spec_refs.len() as u32 - 1;
            self.push_ref(Target::Spec(ix), RefKind::Export, s.local.span().start);
            if s.exported.span().start != s.local.span().start {
                self.push_ref(Target::Spec(ix), RefKind::Export, s.exported.span().start);
            }
        }
    }

    fn visit_export_all_declaration(&mut self, e: &ExportAllDeclaration<'a>) {
        let spec = self.spec(js(&e.source.value));
        match &e.exported {
            Some(n) => self.f.exports.push((nm(&n.name()), Export::Namespace(spec.clone()))),
            None => self.f.stars.push(spec.clone()),
        }
        self.whole(&spec, RefKind::Export, e.source.span.start);
    }

    fn visit_export_default_declaration(&mut self, e: &ExportDefaultDeclaration<'a>) {
        let name = nm("default");
        self.exported = false;
        match &e.declaration {
            ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                self.visit_function(f, ScopeFlags::Function);
                let d = match f.id.as_ref().and_then(Self::sym_ix) {
                    Some(s) => self.f.syms[s as usize].defs.first().copied(),
                    None => self.f.defs.iter().position(|d| d.name_pos == f.span.start).map(|i| i as u32),
                };
                if let Some(d) = d {
                    self.f.defs[d as usize].exported = true;
                    self.f.exports.push((name, Export::Def(d)));
                }
            }
            ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                self.visit_class(c);
                let d = self.class_memo[&c.span.start];
                self.f.defs[d as usize].exported = true;
                self.f.exports.push((name, Export::Def(d)));
            }
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(i) => {
                self.visit_ts_interface_declaration(i);
                if let Some(s) = Self::sym_ix(&i.id) {
                    self.f.exports.push((name, Export::Sym(s)));
                }
            }
            k => {
                if let Some(ex) = k.as_expression() {
                    let mut def = None;
                    if is_fn_like(ex) || matches!(strip(ex), Expression::ObjectExpression(_)) {
                        let kind = if is_fn_like(ex) { Kind::Function } else { Kind::Variable };
                        let d = self.f.component.unwrap_or_else(|| self.new_def("default", kind, ex.span().start, e.span, None));
                        self.f.defs[d as usize].exported = true;
                        if let Expression::ObjectExpression(o) = strip(ex) {
                            let s = self.shape_at(o.span.start);
                            self.f.shapes[s as usize].owner = Some(d);
                        }
                        def = Some(d);
                    }
                    let v = self.lower(ex);
                    if let Some(d) = def {
                        self.f.defs[d as usize].init = Some(v);
                        self.f.exports.push((name, Export::Def(d)));
                    } else {
                        match self.f.exs[v as usize] {
                            Ex::Sym(s) => self.f.exports.push((name, Export::Sym(s))),
                            _ => self.f.exports.push((name, Export::Ex(v))),
                        }
                    }
                    self.with_def(def, |x| x.visit_expression(ex));
                }
            }
        }
    }

    fn visit_ts_export_assignment(&mut self, e: &TSExportAssignment<'a>) {
        let v = self.lower(&e.expression);
        self.f.exports.push((nm("default"), Export::Ex(v)));
        self.f.exports.push((nm("module.exports"), Export::Ex(v)));
        walk::walk_ts_export_assignment(self, e);
    }

    fn visit_assignment_expression(&mut self, a: &AssignmentExpression<'a>) {
        // Plain JavaScript: `result[name] = value` gives an object members nobody lists.
        if let AssignmentTarget::ComputedMemberExpression(m) = &a.left
            && !self.typed
            && let Expression::Identifier(o) = &m.object
            && let Some(s) = self.sym_of(o)
        {
            self.filled.push(s);
        }
        if let AssignmentTarget::StaticMemberExpression(m) = &a.left {
            let prop = m.property.name.as_str();
            if let Expression::Identifier(_) = &m.object {
                self.f.assigned.insert(nm(prop));
            }
            match &m.object {
                // `this.x = value` in a class that never declared `x` (plain JavaScript).
                Expression::ThisExpression(_) => {
                    if let ThisCtx::Inst(c) = self.this
                        && !self.typed
                    {
                        let shape = self.def_shape(c);
                        if self.add_member(shape, false, m, a).is_some() {
                            return walk::walk_assignment_expression(self, a);
                        }
                    }
                }
                Expression::Identifier(o) if self.sym_of(o).is_none() => {
                    if o.name == "module" && prop == "exports" {
                        return self.assign_export("module.exports", m.property.span, a);
                    } else if o.name == "exports" {
                        return self.assign_export(prop, m.property.span, a);
                    }
                }
                Expression::StaticMemberExpression(mm)
                    if mm.property.name == "exports"
                        && matches!(&mm.object, Expression::Identifier(o) if o.name == "module" && self.sym_of(o).is_none()) =>
                {
                    return self.assign_export(prop, m.property.span, a);
                }
                o => {
                    if let Some((shape, on_type, this)) = self.expando(o)
                        && let Some(d) = self.add_member(shape, on_type, m, a)
                    {
                        let prev = std::mem::replace(&mut self.this, this);
                        match &a.right {
                            Expression::FunctionExpression(f) => {
                                self.kind_at.insert((f.span.start, u32::MAX), RefKind::Use);
                            }
                            _ => self.this = prev,
                        }
                        self.visit_assignment_target(&a.left);
                        self.with_def(Some(d), |x| x.visit_expression(&a.right));
                        self.this = prev;
                        return;
                    }
                    // `Old.prototype = { draw() {} }`
                    if prop == "prototype"
                        && let Some(c) = self.function_of(o)
                        && let Expression::ObjectExpression(lit) = strip(&a.right)
                    {
                        let inner = self.shape_at(lit.span.start);
                        self.f.shapes[inner as usize].owner = Some(c);
                        walk::walk_assignment_expression(self, a);
                        let shape = self.def_shape(c);
                        let members = self.f.shapes[inner as usize].members.clone();
                        self.f.shapes[shape as usize].members.extend(members);
                        let me = self.ex(Ex::This(ThisCtx::Inst(c)));
                        self.f.shapes[inner as usize].spreads.push(me);
                        return;
                    }
                    // `Old.prototype = Object.create(Base.prototype)` or `new Base()`
                    if prop == "prototype"
                        && let Some(c) = self.function_of(o)
                        && let Some(base) = base_of(&a.right)
                    {
                        let base = self.lower(base);
                        self.f.defs[c as usize].extends = Some(base);
                    }
                }
            }
        }
        // `options.retry = {...}`: the literal is written for the target's type.
        // Not so where the assignment is what gives the target its type.
        let to = match &a.left {
            AssignmentTarget::StaticMemberExpression(m) => Some(self.lower_static(m)),
            AssignmentTarget::ComputedMemberExpression(m) => Some(self.lower_index(m)),
            AssignmentTarget::PrivateFieldExpression(m) => {
                let o = self.lower(&m.object);
                Some(self.ex(Ex::Member(o, nm(&format!("#{}", m.field.name)))))
            }
            AssignmentTarget::AssignmentTargetIdentifier(i) => self.sym_of(i).map(|s| self.ex(Ex::Sym(s))),
            _ => None,
        };
        if let Some(to) = to {
            let v = self.lower(&a.right);
            self.give(v, Ctx::To(to), a.span.start);
        }
        walk::walk_assignment_expression(self, a);
    }

    // ── References ────────────────────────────────────────────────────────

    fn visit_switch_statement(&mut self, s: &SwitchStatement<'a>) {
        let from = self.compared.len();
        self.sort(&s.discriminant);
        // `switch (true) { case x.kind === "a": .. }`
        s.cases.iter().filter_map(|c| c.test.as_ref()).for_each(|t| self.guards(t));
        let on = self.compared_since(from);
        let of = match on[..] {
            [s0] => match self.cond(&s.discriminant, s0) {
                Cond::Has(m) => Some((s0, m)),
                _ => None,
            },
            _ => None,
        };
        let label = |c: &SwitchCase, m: Name| match c.test.as_ref().map(strip) {
            Some(Expression::StringLiteral(v)) => Cond::Is(m, nm(js(&v.value))),
            Some(Expression::BooleanLiteral(v)) => Cond::Flag(m, v.value),
            _ => Cond::Unclear,
        };
        let mut cases = vec![];
        for i in 0..s.cases.len() {
            let mut first = i;
            while first > 0 && s.cases[first - 1].consequent.is_empty() {
                first -= 1;
            }
            // What comes before may go on into this one.
            let alone = first == 0 || s.cases[first - 1].consequent.last().is_some_and(exits);
            let group = first..=i;
            let known = match of {
                Some((s0, m)) if alone => {
                    let last = s.cases[group.clone()].iter().any(|c| c.test.is_none());
                    let not = |j: &usize| s.cases[*j].test.is_some() && !group.contains(j);
                    let c = if last {
                        Cond::Not(Box::new(Cond::Either((0..s.cases.len()).filter(not).map(|j| label(&s.cases[j], m)).collect())))
                    } else {
                        Cond::Either(s.cases[group].iter().map(|c| label(c, m)).collect())
                    };
                    vec![(s0, c)]
                }
                _ => on.iter().map(|s| (*s, Cond::Unclear)).collect(),
            };
            cases.push(known);
        }
        cases.reverse();
        let before = std::mem::replace(&mut self.cases, cases);
        walk::walk_switch_statement(self, s);
        self.cases = before;
    }

    fn visit_if_statement(&mut self, s: &IfStatement<'a>) {
        let from = self.compared.len();
        self.guards(&s.test);
        // Those compared in the test, however often.
        let to = self.compared.len();
        self.visit_expression(&s.test);
        self.compared.truncate(to);
        self.while_known(&s.test, true, from, |x| x.visit_statement(&s.consequent));
        if let Some(b) = &s.alternate {
            // What the first half compared is not known in the second.
            let inner = self.compared.split_off(to);
            self.while_known(&s.test, false, from, |x| x.visit_statement(b));
            self.compared.extend(inner);
        }
    }

    /// After `if (!(x instanceof Foo)) return`, `x` is a `Foo`.
    fn visit_statements(&mut self, list: &ArenaVec<'a, Statement<'a>>) {
        let n = self.known.len();
        for s in list {
            let from = self.compared.len();
            self.visit_statement(s);
            if let Statement::IfStatement(i) = s
                && i.alternate.is_none()
                && exits(&i.consequent)
            {
                self.learn(&i.test, false);
                self.hold(&i.test, false, from);
            } else if self.compared.len() > from && may_tell(s) {
                self.unclear(from);
            }
        }
        self.known.truncate(n);
    }

    fn visit_switch_case(&mut self, c: &SwitchCase<'a>) {
        let n = self.known.len();
        if let Some(t) = &c.test {
            self.visit_expression(t);
        }
        for (s, c) in self.cases.pop().unwrap_or_default() {
            self.known.push((s, Fact::Held(c, true)));
        }
        self.visit_statements(&c.consequent);
        self.known.truncate(n);
    }

    fn visit_conditional_expression(&mut self, e: &ConditionalExpression<'a>) {
        let from = self.compared.len();
        self.guards(&e.test);
        let to = self.compared.len();
        self.visit_expression(&e.test);
        self.compared.truncate(to);
        self.while_known(&e.test, true, from, |x| x.visit_expression(&e.consequent));
        self.while_known(&e.test, false, from, |x| x.visit_expression(&e.alternate));
    }

    fn visit_logical_expression(&mut self, e: &LogicalExpression<'a>) {
        let from = self.compared.len();
        self.guards(&e.left);
        let to = self.compared.len();
        self.visit_expression(&e.left);
        self.compared.truncate(to);
        match e.operator {
            LogicalOperator::Coalesce => self.visit_expression(&e.right),
            op => self.while_known(&e.left, op.is_and(), from, |x| x.visit_expression(&e.right)),
        }
    }

    fn visit_while_statement(&mut self, s: &WhileStatement<'a>) {
        let (n, from) = (self.known.len(), self.compared.len());
        self.guards(&s.test);
        self.unclear(from);
        walk::walk_while_statement(self, s);
        self.known.truncate(n);
    }

    fn visit_expression_statement(&mut self, s: &ExpressionStatement<'a>) {
        // `assertIsFoo(x);`, which has to be a plain name.
        if let Expression::CallExpression(c) = &s.expression {
            let mut callee = &c.callee;
            while let Expression::StaticMemberExpression(m) = callee {
                callee = &m.object;
            }
            if matches!(callee, Expression::Identifier(_) | Expression::ThisExpression(_)) {
                self.guards(&s.expression);
            }
        }
        walk::walk_expression_statement(self, s);
    }

    fn visit_call_expression(&mut self, c: &CallExpression<'a>) {
        self.mark(&c.callee, RefKind::Call);
        self.count_args(&c.callee, &c.arguments);
        self.lower_call(c);
        let mut test = None;
        if self.is_test
            && let Some(Argument::StringLiteral(s)) = c.arguments.first()
            && matches!(root_ident(&c.callee), Some("test" | "it" | "describe" | "suite" | "specify" | "context"))
            && c.arguments.len() > 1
        {
            test = Some(self.new_def(js(&s.value), Kind::Test, s.span.start, c.span, None));
        }
        match test {
            Some(d) => self.with_def(Some(d), |x| walk::walk_call_expression(x, c)),
            None => walk::walk_call_expression(self, c),
        }
    }

    fn visit_new_expression(&mut self, n: &NewExpression<'a>) {
        self.mark(&n.callee, RefKind::New);
        self.count_args(&n.callee, &n.arguments);
        self.lower_construct(n);
        walk::walk_new_expression(self, n);
    }

    fn visit_tagged_template_expression(&mut self, t: &TaggedTemplateExpression<'a>) {
        self.mark(&t.tag, RefKind::Call);
        walk::walk_tagged_template_expression(self, t);
    }

    fn visit_decorator(&mut self, d: &Decorator<'a>) {
        self.mark(&d.expression, RefKind::Call);
        walk::walk_decorator(self, d);
    }

    fn visit_jsx_element(&mut self, j: &JSXElement<'a>) {
        self.has_jsx = true;
        let component = match &j.opening_element.name {
            JSXElementName::IdentifierReference(i) => {
                self.kind_at.insert((i.span.start, i.span.end), RefKind::Jsx);
                self.sym_of(i).map(|s| self.ex(Ex::Sym(s)))
            }
            JSXElementName::MemberExpression(m) => {
                let e = self.jsx_member(m);
                self.push_ref(Target::Ex(e), RefKind::Jsx, m.property.span.start);
                Some(e)
            }
            JSXElementName::Identifier(i) => Some(self.ex(Ex::Tag(nm(&i.name)))),
            _ => None,
        };
        if let Some(c) = component {
            self.jsx_attributes(c, j);
        }
        walk::walk_jsx_element(self, j);
    }

    fn visit_identifier_reference(&mut self, i: &IdentifierReference<'a>) {
        if self.is_local(i) {
            return;
        }
        let s = self.sym_of(i).or_else(|| self.store(i));
        let is_type = i.reference_id.get().is_some_and(|r| {
            let f = self.sc.get_reference(r).flags();
            f.is_type() && !f.is_value()
        });
        let kind = if is_type { RefKind::Type } else { self.role(i.span) };
        let ex = match self.in_view(i).filter(|_| s.is_none()) {
            Some(e) => e,
            None => self.ex(s.map_or(Ex::Global(nm(&i.name)), Ex::Sym)),
        };
        self.push_ref(Target::Ex(ex), kind, i.span.start);
    }

    fn visit_static_member_expression(&mut self, m: &StaticMemberExpression<'a>) {
        let ex = self.lower_static(m);
        let kind = self.role(m.span);
        self.push_ref(Target::Ex(ex), kind, m.property.span.start);
        walk::walk_static_member_expression(self, m);
    }

    fn visit_computed_member_expression(&mut self, m: &ComputedMemberExpression<'a>) {
        if let Expression::StringLiteral(s) = &m.expression {
            let o = self.lower(&m.object);
            let ex = self.ex(Ex::Member(o, nm(&js(&s.value))));
            let kind = self.role(m.span);
            self.push_ref(Target::Ex(ex), kind, s.span.start);
            self.f.quoted.push(s.span.start);
        }
        walk::walk_computed_member_expression(self, m);
    }

    fn visit_ts_indexed_access_type(&mut self, i: &TSIndexedAccessType<'a>) {
        if let TSType::TSLiteralType(l) = &i.index_type
            && let TSLiteral::StringLiteral(s) = &l.literal
        {
            let o = self.lower_ty(&i.object_type);
            let t = self.ty(Ty::Index(o, Some(nm(js(&s.value)))));
            self.push_ref(Target::Ty(t), RefKind::Type, s.span.start);
        }
        walk::walk_ts_indexed_access_type(self, i);
    }

    fn visit_ts_type_query(&mut self, q: &TSTypeQuery<'a>) {
        let prev = std::mem::replace(&mut self.in_typeof, true);
        self.visit_ts_type_query_expr_name(&q.expr_name);
        self.in_typeof = prev;
        if let Some(a) = &q.type_arguments {
            self.visit_ts_type_parameter_instantiation(a);
        }
    }

    fn visit_ts_qualified_name(&mut self, q: &TSQualifiedName<'a>) {
        if self.in_typeof {
            let l = self.tn_expr(&q.left);
            let e = self.ex(Ex::Member(l, nm(&q.right.name)));
            self.push_ref(Target::Ex(e), RefKind::Type, q.right.span.start);
            return walk::walk_ts_qualified_name(self, q);
        }
        let l = self.lower_tn(&q.left, Box::new([]));
        let t = self.ty(Ty::Qual(l, nm(&q.right.name), Box::new([])));
        self.push_ref(Target::Ty(t), RefKind::Type, q.right.span.start);
        walk::walk_ts_qualified_name(self, q);
    }
}

impl X<'_> {
    /// `<C a={x} {...rest}>child</C>` is `C({ a: x, ...rest, children: child })`.
    fn jsx_attributes(&mut self, component: ExId, j: &JSXElement) {
        let shape = self.shape_at(j.span.start);
        let me = self.ex(Ex::Obj(shape));
        let targs = self.lower_targs(&j.opening_element.type_arguments);
        let call = self.ex(Ex::Call(component, Box::new([me]), targs));
        self.give(me, Ctx::Attrs(call), u32::MAX);
        let has = |x: &mut Self, name: Name, ex: ExId| {
            let m = Member { name, is_static: false, accessor: false, optional: false, def: None, ty: None, ex: Some(ex) };
            x.f.shapes[shape as usize].members.push(m);
        };
        for a in &j.opening_element.attributes {
            match a {
                JSXAttributeItem::SpreadAttribute(s) => {
                    let e = self.lower(&s.argument);
                    self.f.shapes[shape as usize].spreads.push(e);
                }
                JSXAttributeItem::Attribute(a) => {
                    let JSXAttributeName::Identifier(n) = &a.name else { continue };
                    let name = nm(&n.name);
                    let ex = match &a.value {
                        Some(JSXAttributeValue::StringLiteral(_)) => self.ex(Ex::Str),
                        Some(JSXAttributeValue::ExpressionContainer(c)) => c.expression.as_expression().map_or(EX_PRIM, |e| self.lower(e)),
                        _ => EX_PRIM,
                    };
                    self.give(ex, Ctx::Prop(shape, name), n.span.start);
                    // `data-x` is allowed on anything.
                    let to = if n.name.contains('-') { Target::Prop(me, name) } else { Target::Key(shape, name) };
                    self.push_ref(to, RefKind::Key, n.span.start);
                    has(self, name, ex);
                }
            }
        }
        let mut inside = j.children.iter().filter(|c| match c {
            JSXChild::Text(t) => !t.value.trim().is_empty(),
            JSXChild::ExpressionContainer(c) => !matches!(c.expression, JSXExpression::EmptyExpression(_)),
            _ => true,
        });
        if let Some(first) = inside.next() {
            let ex = match first {
                JSXChild::ExpressionContainer(c) if inside.next().is_none() => {
                    c.expression.as_expression().map_or(EX_PRIM, |e| self.lower(e))
                }
                _ => EX_PRIM,
            };
            self.give(ex, Ctx::Prop(shape, nm("children")), u32::MAX);
            has(self, nm("children"), ex);
        }
    }

    fn jsx_member(&mut self, m: &JSXMemberExpression) -> ExId {
        let o = match &m.object {
            JSXMemberExpressionObject::IdentifierReference(i) => match self.sym_of(i) {
                Some(s) => self.ex(Ex::Sym(s)),
                None => EX_UNKNOWN,
            },
            JSXMemberExpressionObject::MemberExpression(m) => self.jsx_member(m),
            JSXMemberExpressionObject::ThisExpression(_) => self.ex(Ex::This(self.this)),
        };
        self.ex(Ex::Member(o, nm(&m.property.name)))
    }

    fn count_args(&mut self, callee: &Expression, args: &[Argument]) {
        if args.len() > 200 || args.iter().any(|a| matches!(a, Argument::SpreadElement(_))) {
            return;
        }
        let pos = match callee {
            Expression::StaticMemberExpression(m) => m.property.span.start,
            Expression::PrivateFieldExpression(m) => m.field.span.start,
            e => e.span().start,
        };
        self.argc_at.insert(pos, args.len() as u8);
    }

    /// Members added to a definition from outside it, or by a constructor.
    fn def_shape(&mut self, d: DefIx) -> ShapeIx {
        if let Some(s) = self.f.defs[d as usize].shape {
            return s;
        }
        let ix = self.f.shapes.len() as u32;
        let line = self.f.defs[d as usize].line;
        self.f.shapes.push(Shape { line, owner: Some(d), open: true, ..Shape::default() });
        self.f.defs[d as usize].shape = Some(ix);
        ix
    }

    /// The function an expression names: `Old`, not a class or anything else.
    fn function_of(&self, e: &Expression) -> Option<DefIx> {
        let Expression::Identifier(i) = strip(e) else {
            return None;
        };
        let s = self.sym_of(i)?;
        self.f.syms[s as usize].defs.iter().copied().find(|d| self.f.defs[*d as usize].kind == Kind::Function)
    }

    /// Where `o.name = value` declares `name`, and what `this` is inside `value`:
    /// `o` is a function, its prototype, or a plain object in JavaScript.
    fn expando(&mut self, o: &Expression) -> Option<(ShapeIx, bool, ThisCtx)> {
        if let Expression::StaticMemberExpression(m) = strip(o) {
            if m.property.name != "prototype" {
                return None;
            }
            let c = self.function_of(&m.object)?;
            return Some((self.def_shape(c), false, ThisCtx::Inst(c)));
        }
        if let Some(c) = self.function_of(o) {
            if self.f.defs[c as usize].ty.is_some() {
                return None;
            }
            return Some((self.def_shape(c), true, ThisCtx::Static(c)));
        }
        let Expression::Identifier(i) = strip(o) else {
            return None;
        };
        let s = self.sym_of(i)?;
        let d = *self.f.syms[s as usize].defs.first()?;
        let def = &self.f.defs[d as usize];
        if self.typed || def.ty.is_some() {
            return None;
        }
        if def.kind == Kind::Class {
            return Some((def.shape?, true, ThisCtx::Static(d)));
        }
        if def.kind != Kind::Variable {
            return None;
        }
        let init = def.init?;
        let shape = match self.f.exs[init as usize] {
            Ex::Obj(s) => s,
            // Something from elsewhere, plus what is added here.
            Ex::Call(..) | Ex::New(..) | Ex::Unknown => {
                let ix = self.f.shapes.len() as u32;
                let line = def.line;
                self.f.shapes.push(Shape { line, owner: Some(d), open: true, spreads: vec![init], ..Shape::default() });
                let e = self.ex(Ex::Obj(ix));
                self.f.defs[d as usize].init = Some(e);
                self.f.syms[s as usize].src = SymSrc::Init(e);
                ix
            }
            _ => return None,
        };
        self.f.shapes[shape as usize].open = true;
        Some((shape, false, ThisCtx::Shape(shape)))
    }

    /// Declares what `m = value` adds, unless it was there already.
    fn add_member(&mut self, shape: ShapeIx, on_type: bool, m: &StaticMemberExpression, a: &AssignmentExpression) -> Option<DefIx> {
        let name = m.property.name.as_str();
        if self.f.shapes[shape as usize].members.iter().any(|x| x.name == nm(name) && x.is_static == on_type) {
            return None;
        }
        let ex = self.lower(&a.right);
        let mut value = &a.right;
        while let Expression::AssignmentExpression(next) = value {
            value = &next.right;
        }
        let kind = if is_fn_like(value) { Kind::Method } else { Kind::Property };
        let d = self.member_def(shape, name, kind, m.property.span, a.span);
        let ty = self.doc_type(a.span.start);
        self.f.defs[d as usize].ty = ty;
        self.f.defs[d as usize].init = Some(ex);
        self.f.defs[d as usize].body = Some(value_body(value));
        self.f.shapes[shape as usize].members.push(Member {
            name: nm(name),
            is_static: on_type,
            accessor: false,
            optional: false,
            def: Some(d),
            ty,
            ex: Some(ex),
        });
        Some(d)
    }

    /// `exports.load = value` or `module.exports = value`.
    fn assign_export<'a>(&mut self, name: &str, at: Span, a: &AssignmentExpression<'a>)
    where
        Self: Visit<'a>,
    {
        let v = self.lower(&a.right);
        let mut value = strip(&a.right);
        while let Expression::AssignmentExpression(next) = value {
            value = strip(&next.right);
        }
        let first = !self.f.exports.iter().any(|(n, _)| *n == nm(name));
        // Something that exists by itself is exported, not defined here; `= {...}`
        // for the whole module lists exports.
        let known = match &self.f.exs[v as usize] {
            Ex::Sym(_) | Ex::Module(_) | Ex::Class(_) => true,
            Ex::Obj(_) => name == "module.exports",
            Ex::Fn(_) => false,
            _ => name == "module.exports",
        };
        if known || !first || self.typed {
            self.f.exports.push((nm(name), Export::Ex(v)));
            return walk::walk_assignment_expression(self, a);
        }
        let own = match value {
            Expression::FunctionExpression(f) if name == "module.exports" => f.id.as_ref().map(|i| (i.name.as_str(), i.span.start)),
            _ => None,
        };
        let (title, pos) = own.unwrap_or((name, at.start));
        let kind = if is_fn_like(value) { Kind::Function } else { Kind::Variable };
        let exported = std::mem::replace(&mut self.exported, true);
        let d = self.new_def(title, kind, pos, a.span, None);
        self.exported = exported;
        self.f.defs[d as usize].init = Some(v);
        self.f.defs[d as usize].body = Some(value_body(value));
        if let Ex::Obj(s) = self.f.exs[v as usize] {
            self.f.shapes[s as usize].owner = Some(d);
        }
        self.f.exports.push((nm(name), Export::Def(d)));
        self.visit_assignment_target(&a.left);
        if kind == Kind::Function {
            self.with_def(Some(d), |x| x.visit_expression(&a.right));
        } else {
            self.visit_expression(&a.right);
        }
    }

    fn find_member(&self, class: DefIx, name: &str) -> Option<DefIx> {
        let s = self.f.defs[class as usize].shape?;
        self.f.shapes[s as usize].members.iter().find(|m| m.name == nm(name)).and_then(|m| m.def)
    }

    /// `constructor(private db: Db)` declares a property.
    fn param_properties(&mut self, shape: ShapeIx, params: &FormalParameters) {
        for p in &params.items {
            if p.accessibility.is_none() && !p.readonly {
                continue;
            }
            let pat = match &p.pattern {
                BindingPattern::AssignmentPattern(a) => &a.left,
                o => o,
            };
            let BindingPattern::BindingIdentifier(b) = pat else {
                continue;
            };
            let ty = p.type_annotation.as_ref().map(|t| self.lower_ty(&t.type_annotation));
            let ex = p.initializer.as_ref().map(|e| self.lower(e));
            let d = self.member_def(shape, b.name.as_str(), Kind::Property, b.span, p.span);
            if let Some(s) = Self::sym_ix(b)
                && !self.f.syms[s as usize].defs.contains(&d)
            {
                self.f.syms[s as usize].defs.push(d);
            }
            self.f.defs[d as usize].ty = ty;
            self.f.shapes[shape as usize].members.push(Member {
                name: nm(&b.name),
                is_static: false,
                accessor: false,
                optional: false,
                def: Some(d),
                ty,
                ex,
            });
        }
    }
}

/// After this statement, may a comparison in it still say something?
fn may_tell(s: &Statement) -> bool {
    struct Seek(bool);
    impl<'a> Visit<'a> for Seek {
        fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}
        fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}
        fn visit_class(&mut self, _: &Class<'a>) {}
        fn visit_return_statement(&mut self, _: &ReturnStatement<'a>) {
            self.0 = true;
        }
        fn visit_throw_statement(&mut self, _: &ThrowStatement<'a>) {
            self.0 = true;
        }
        fn visit_break_statement(&mut self, _: &BreakStatement<'a>) {
            self.0 = true;
        }
        fn visit_continue_statement(&mut self, _: &ContinueStatement<'a>) {
            self.0 = true;
        }
        // `fail(x)` may never come back, and `assert(x.kind === "a")` comes back only if so.
        fn visit_expression_statement(&mut self, s: &ExpressionStatement<'a>) {
            self.0 |= matches!(strip(&s.expression), Expression::CallExpression(_) | Expression::AwaitExpression(_));
        }
    }
    match s {
        Statement::ReturnStatement(_) | Statement::FunctionDeclaration(_) | Statement::ClassDeclaration(_) => false,
        // `const isText = x.kind === "text"`, asked later.
        Statement::VariableDeclaration(v) => v.declarations.iter().filter_map(|d| d.init.as_ref()).any(|e| {
            matches!(strip(e), Expression::BinaryExpression(_) | Expression::LogicalExpression(_) | Expression::UnaryExpression(_))
        }),
        Statement::IfStatement(_) | Statement::BlockStatement(_) | Statement::ExpressionStatement(_) => {
            let mut seek = Seek(false);
            seek.visit_statement(s);
            seek.0
        }
        _ => true,
    }
}

/// Does nothing after this statement run?
fn exits(s: &Statement) -> bool {
    match s {
        Statement::ReturnStatement(_) | Statement::ThrowStatement(_) | Statement::ContinueStatement(_) | Statement::BreakStatement(_) => {
            true
        }
        Statement::BlockStatement(b) => b.body.last().is_some_and(exits),
        _ => false,
    }
}

fn strip<'b, 'a>(e: &'b Expression<'a>) -> &'b Expression<'a> {
    match e {
        Expression::TSAsExpression(a) => strip(&a.expression),
        Expression::TSSatisfiesExpression(a) => strip(&a.expression),
        Expression::ParenthesizedExpression(a) => strip(&a.expression),
        e => e,
    }
}
