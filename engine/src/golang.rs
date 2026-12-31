//! Facts of a Go file.
//!
//! A pointer counts as what it points to, a channel as a set of what it carries,
//! and an embedded field as a base whose members the struct also has. Names that
//! this file does not declare are left to the linker, which knows the package.

use crate::extract::is_test_path;
use crate::facts::{name as nm, *};
use crate::gobuild;
use crate::goparse::{self, *};
use rustc_hash::{FxHashMap, FxHashSet};

struct G<'s> {
    f: FileFacts,
    shared: Shared,
    lines: Vec<u32>,
    is_test: bool,
    scopes: Vec<FxHashMap<&'s str, SymIx>>,
    cur: Option<DefIx>,
    /// Types declared at the top of this file.
    types: FxHashMap<&'s str, DefIx>,
    /// `type A = B`
    alias_of: FxHashMap<&'s str, &'s str>,
    /// Stand-ins for types declared in other files, to hang methods on.
    parts: FxHashMap<&'s str, DefIx>,
    /// The one value that is never of a project type.
    none: ExId,
    /// What the types being read are for: `T{}` makes a `T`, `x T` only mentions it.
    makes: bool,
    /// Functions being read, innermost last.
    fns: Vec<FnIx>,
    /// Those whose results have names: a bare `return` gives them.
    named: FxHashSet<FnIx>,
    /// Names something here reads.
    used: std::cell::RefCell<FxHashSet<SymIx>>,
    /// Variables of functions: Go wants each of them read.
    locals: Vec<(SymIx, u32)>,
    imports: Vec<(SymIx, u32, Str, bool)>,
}

pub fn extract(path: &str, text: &str) -> FileFacts {
    let mut f = lower(is_test_path(path), text, goparse::parse(text));
    f.built = gobuild::is_built(path, text);
    f.may_be_built = f.built || gobuild::may_be_built(path, text);
    f.by_version = gobuild::by_version(text).map(Str::from);
    f
}

/// Only what other code can use of a file outside the project; `None` when no
/// build on this machine includes it.
pub fn declarations(path: &str, text: &str) -> Option<FileFacts> {
    if !gobuild::may_be_built(path, text) {
        return None;
    }
    let mut file = goparse::parse_surface(text);
    keep_public(&mut file.decls);
    let mut f = lower(false, text, file);
    (f.built, f.may_be_built) = (true, true);
    f.refs = vec![];
    (f.given, f.ctxs) = (vec![], vec![]);
    f.quiet = vec![];
    f.spec_refs = vec![];
    // An import that only function bodies needed leads nowhere.
    let named = f.tys.iter().filter_map(|t| if let Ty::Sym(s, _) = t { Some(*s) } else { None });
    let used = f.exs.iter().filter_map(|e| if let Ex::Sym(s) = e { Some(*s) } else { None });
    let mut specs: Vec<Str> = f.stars.clone();
    for s in named.chain(used) {
        if let SymSrc::Import(spec, _) = &f.syms[s as usize].src
            && !specs.contains(spec)
        {
            specs.push(spec.clone());
        }
    }
    f.specs = specs;
    Some(f)
}

fn is_public(n: &Id) -> bool {
    n.s.starts_with(char::is_uppercase)
}

/// Drops what other packages cannot reach, and where it would lead: values that a
/// public variable is not made from, private functions, and types of private fields.
fn keep_public(decls: &mut Vec<Decl>) {
    fn made_from<'s>(e: &E<'s>, out: &mut Vec<&'s str>) {
        match e {
            E::Name(n) => out.push(n.s),
            E::Paren(x) | E::Same(x) | E::Star(x) | E::Sel(x, _) => made_from(x, out),
            E::Call(c) => made_from(&c.f, out),
            _ => {}
        }
    }
    let mut used: Vec<&str> = vec![];
    // A public one can be made from a private one, and that from another.
    for _ in 0..3 {
        for d in decls.iter() {
            let (Decl::Var(v) | Decl::Const(v)) = d else { continue };
            for s in v {
                if s.names.iter().any(|n| is_public(n) || used.contains(&n.s)) {
                    s.values.iter().for_each(|x| made_from(x, &mut used));
                }
            }
        }
    }
    for d in decls.iter_mut() {
        match d {
            // Constants stay: each takes its type from the ones before.
            Decl::Var(v) => {
                v.retain(|s| s.names.iter().any(|n| is_public(n) || used.contains(&n.s)));
                for s in v.iter_mut() {
                    for x in &mut s.values {
                        match if let E::Same(x) = x { &mut **x } else { x } {
                            E::Lit(_, inside) => inside.clear(),
                            E::Func(_, inside) => inside.clear(),
                            _ => {}
                        }
                    }
                }
            }
            Decl::Type(v) => {
                for t in v {
                    let E::StructT(fields) = &mut t.ty else { continue };
                    for f in fields.iter_mut().filter(|f| !f.names.is_empty() && !f.names.iter().any(is_public)) {
                        f.ty = E::Bad;
                    }
                }
            }
            _ => {}
        }
    }
    decls.retain(|d| match d {
        Decl::Func(f) => is_public(&f.name) || f.recv.is_none() && used.contains(&f.name.s),
        Decl::Var(v) => !v.is_empty(),
        _ => true,
    });
}

fn lower(is_test: bool, text: &str, mut file: goparse::File) -> FileFacts {
    let mut lines = vec![0];
    lines.extend(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i as u32 + 1));
    let bad = (file.errors.count > 0).then_some(file.errors.first);
    let first_error = bad.map(|p| (lines.partition_point(|l| *l <= p) as u32, "not valid Go here".into()));
    let mut g = G {
        f: FileFacts { go: true, parse_errors: file.errors.count, first_error, ..FileFacts::default() },
        lines,
        shared: Shared::default(),
        is_test,
        scopes: vec![FxHashMap::default()],
        cur: None,
        types: FxHashMap::default(),
        alias_of: FxHashMap::default(),
        parts: FxHashMap::default(),
        none: 0,
        makes: false,
        fns: vec![],
        named: Default::default(),
        used: Default::default(),
        locals: vec![],
        imports: vec![],
    };
    g.none = g.ex(Ex::Prim);
    g.f.quiet = std::mem::take(&mut file.comments);
    g.f.package = file.package.map_or("", |p| p.s).into();
    g.declare(&file.decls);
    for d in &file.decls {
        if let Decl::Type(ts) = d {
            let named = ts.iter().filter(|t| t.alias).filter_map(|t| match plain(&t.ty) {
                E::Name(n) => Some((t.name.s, n.s)),
                _ => None,
            });
            g.alias_of.extend(named.filter(|(a, b)| a != b));
        }
    }
    // Types first: methods hang on them, wherever they are written.
    let (types, rest): (Vec<_>, Vec<_>) = file.decls.iter().partition(|d| matches!(d, Decl::Type(_)));
    for d in types.into_iter().chain(rest) {
        g.decl(d);
    }
    g.f.refs.sort_by_key(|r| r.pos);
    if g.f.parse_errors == 0 {
        g.unused();
        for pos in std::mem::take(&mut file.open_ends) {
            let line = g.line(pos);
            // The function written last of those around it.
            let of = g.f.defs.iter().filter(|d| d.body.is_some() && d.line <= line && line <= d.end_line).max_by_key(|d| d.line);
            let what = of.map_or("a function".into(), |d| format!("`{}`", d.name));
            g.f.miscounts.push((line, format!("{what} gives a value, and can get to its end without a return")));
        }
    }
    g.f
}

/// Where an expression begins, as far as names tell.
fn start(e: &E) -> Option<u32> {
    match e {
        E::Name(n) => Some(n.pos),
        E::Sel(x, n) => start(x).or(Some(n.pos)),
        E::Paren(x) | E::Star(x) | E::Same(x) | E::Recv(x) | E::Index(x, _) | E::Slice(x, _) | E::Assert(x, _) => start(x),
        E::Lit(Some(x), _) => start(x),
        E::Call(c) => start(&c.f),
        _ => None,
    }
}

/// Where the last path element says little about the package's name.
fn package_name(path: &str) -> &str {
    let mut parts = path.rsplit('/');
    let last = parts.next().unwrap_or(path);
    // `example.com/pkg/v2`
    let version = last.len() > 1 && last.starts_with('v') && last[1..].bytes().all(|b| b.is_ascii_digit());
    let last = if version { parts.next().unwrap_or(last) } else { last };
    // `gopkg.in/yaml.v3`
    last.split_once(".v").map_or(last, |(n, _)| n)
}

/// The type names and functions Go supplies.
pub fn is_builtin(n: &str) -> bool {
    is_basic(n)
        || matches!(
            n,
            "error"
                | "any"
                | "comparable"
                | "true"
                | "false"
                | "nil"
                | "iota"
                | "append"
                | "cap"
                | "clear"
                | "close"
                | "complex"
                | "copy"
                | "delete"
                | "imag"
                | "len"
                | "make"
                | "max"
                | "min"
                | "new"
                | "panic"
                | "print"
                | "println"
                | "real"
                | "recover"
        )
}

fn is_basic(n: &str) -> bool {
    matches!(
        n,
        "string"
            | "int"
            | "int8"
            | "int16"
            | "int32"
            | "int64"
            | "uint"
            | "uint8"
            | "uint16"
            | "uint32"
            | "uint64"
            | "uintptr"
            | "byte"
            | "rune"
            | "bool"
            | "float32"
            | "float64"
            | "complex64"
            | "complex128"
    )
}

/// `TestX`, `FuzzX`, `ExampleX`: what `go test` runs.
fn is_go_test(n: &str) -> bool {
    ["Test", "Fuzz", "Example"]
        .iter()
        .any(|p| n.strip_prefix(p).is_some_and(|r| !r.starts_with(|c: char| c.is_lowercase())) && n != "TestMain")
}

/// The name a type is called by: `T` of `*pkg.T[int]`.
fn base<'a, 's>(e: &'a E<'s>) -> Option<&'a Id<'s>> {
    match e {
        E::Name(n) | E::Sel(_, n) => Some(n),
        E::Star(x) | E::Paren(x) | E::Index(x, _) => base(x),
        _ => None,
    }
}

fn plain<'a, 's>(e: &'a E<'s>) -> &'a E<'s> {
    if let E::Paren(x) = e { plain(x) } else { e }
}

/// Can only be a type, never a value.
fn is_type(e: &E) -> bool {
    match plain(e) {
        E::ArrayT(..) | E::MapT(..) | E::ChanT(_) | E::FuncT(_) | E::StructT(_) | E::IfaceT(_) => true,
        E::Star(x) => is_type(x),
        _ => false,
    }
}

impl<'s> G<'s> {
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

    fn sym(&mut self, name: &str, src: SymSrc) -> SymIx {
        self.f.syms.push(Sym { name: name.into(), src, defs: vec![], sorted: false });
        self.f.syms.len() as u32 - 1
    }

    fn refer(&mut self, target: Target, kind: RefKind, pos: u32) {
        let line = self.line(pos);
        self.f.refs.push(Ref { target, kind, pos, line, argc: None, from: self.cur });
    }

    fn find(&self, n: &str) -> Option<SymIx> {
        let s = self.scopes.iter().rev().find_map(|s| s.get(n)).copied();
        self.used.borrow_mut().extend(s);
        s
    }

    fn unused(&mut self) {
        let used = self.used.take();
        for (s, pos) in std::mem::take(&mut self.locals) {
            if !used.contains(&s) {
                let name = &self.f.syms[s as usize].name;
                self.f.unused.push((self.line(pos), format!("`{name}` is declared and not used")));
            }
        }
        for (s, pos, spec, named) in std::mem::take(&mut self.imports) {
            if !used.contains(&s) {
                self.f.idle_imports.push((self.line(pos), spec, self.f.syms[s as usize].name.clone(), named));
            }
        }
    }

    /// A variable of a function.
    fn local(&mut self, n: &Id<'s>, src: SymSrc) {
        let s = self.bind(n, src);
        if n.s != "_" {
            self.locals.push((s, n.pos));
        }
    }

    /// `x = ..` does not read `x`.
    fn assigned(&mut self, e: &E<'s>) -> ExId {
        let E::Name(n) = plain(e) else { return self.e(e) };
        let had = self.scopes.iter().rev().find_map(|s| s.get(n.s)).copied().filter(|s| !self.used.borrow().contains(s));
        let x = self.e(e);
        if let Some(s) = had {
            self.used.borrow_mut().remove(&s);
        }
        x
    }

    fn bind(&mut self, n: &Id<'s>, src: SymSrc) -> SymIx {
        let s = self.sym(n.s, src);
        if n.s != "_" {
            self.scopes.last_mut().expect("a scope").insert(n.s, s);
        }
        s
    }

    fn scoped<R>(&mut self, inner: impl FnOnce(&mut Self) -> R) -> R {
        self.scopes.push(FxHashMap::default());
        let r = inner(self);
        self.scopes.pop();
        r
    }

    fn within<R>(&mut self, d: DefIx, inner: impl FnOnce(&mut Self) -> R) -> R {
        let up = self.cur.replace(d);
        let r = inner(self);
        self.cur = up;
        r
    }

    fn def(&mut self, n: &Id<'s>, kind: Kind, start: u32, end: u32, body: Option<u32>, owner: Option<DefIx>) -> DefIx {
        let (line, end_line) = (self.line(n.pos), self.line(end.max(1) - 1));
        self.f.defs.push(Def {
            name: n.s.into(),
            kind,
            line,
            end_line,
            name_pos: n.pos,
            start,
            end,
            body,
            owner,
            parent: owner.or(self.cur),
            sym: None,
            exported: n.s.starts_with(char::is_uppercase),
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

    /// A declaration other code can name.
    fn named_def(&mut self, n: &Id<'s>, kind: Kind, start: u32, end: u32, body: Option<u32>) -> DefIx {
        let d = self.def(n, kind, start, end, body, None);
        let s = self.bind(n, SymSrc::None);
        self.f.syms[s as usize].defs.push(d);
        self.f.defs[d as usize].sym = Some(s);
        if self.scopes.len() == 1 {
            self.f.exports.push((nm(n.s), Export::Def(d)));
        }
        d
    }

    // ── Declarations ──────────────────────────────────────────────────────

    /// Makes everything at the top of the file known, whatever the order.
    fn declare(&mut self, decls: &[Decl<'s>]) {
        let mut guessed: FxHashMap<&str, u32> = FxHashMap::default();
        let mut once: FxHashSet<(&str, &str)> = FxHashSet::default();
        for d in decls {
            if let Decl::Import(v) = d {
                for (name, path, _) in v {
                    let name_of = name.as_ref().map_or("", |n| n.s);
                    if !once.insert((*path, name_of)) {
                        continue;
                    }
                    *guessed.entry(name.as_ref().map_or(package_name(path), |n| n.s)).or_default() += 1;
                }
            }
        }
        let mut told: FxHashSet<(&str, &str)> = FxHashSet::default();
        for d in decls {
            match d {
                Decl::Import(v) => {
                    for (name, path, pos) in v {
                        let spec: Str = (*path).into();
                        let name_of = name.as_ref().map_or("", |n| n.s);
                        let known_as = name.as_ref().map_or(package_name(path), |n| n.s);
                        if !matches!(name_of, "_" | ".") && guessed[known_as] > 1 {
                            self.f.alike.push((self.line(*pos), spec.clone(), known_as.into(), name.is_some()));
                        }
                        if !matches!(name_of, "_" | ".") && !told.insert((*path, name_of)) {
                            self.f.twice.push((self.line(*pos), format!("\"{path}\" is imported twice")));
                            continue;
                        }
                        if !self.f.specs.contains(&spec) {
                            self.f.specs.push(spec.clone());
                        }
                        self.f.spec_refs.push((spec.clone(), WHOLE));
                        let r = self.f.spec_refs.len() as u32 - 1;
                        self.refer(Target::Spec(r), RefKind::Import, *pos);
                        match name {
                            Some(n) if n.s == "." => self.f.stars.push(spec),
                            Some(n) => {
                                let s = self.bind(n, SymSrc::Import(spec.clone(), ImportName::Namespace));
                                if n.s != "_" {
                                    self.imports.push((s, *pos, spec, true));
                                }
                            }
                            None => {
                                let n = Id { pos: *pos, s: package_name(path) };
                                let src = SymSrc::Import(spec.clone(), ImportName::Namespace);
                                // `apis/abac` and `apis/abac/v0`: the linker knows what each is called.
                                let s = if guessed[n.s] > 1 { self.sym(n.s, src) } else { self.bind(&n, src) };
                                if *path != "C" {
                                    self.imports.push((s, *pos, spec, false));
                                }
                            }
                        }
                    }
                }
                Decl::Const(v) | Decl::Var(v) => self.declare_values(v),
                Decl::Type(v) => {
                    for t in v {
                        let d = self.declare_type(t);
                        self.types.insert(t.name.s, d);
                    }
                }
                Decl::Func(x) => {
                    // `init` cannot be named, and runs when the package loads.
                    if x.recv.is_none() && !matches!(x.name.s, "init" | "_") {
                        let test = self.is_test && is_go_test(x.name.s) && x.sig.params.len() < 2;
                        let d = self.named_def(&x.name, if test { Kind::Test } else { Kind::Function }, x.start, x.end, x.at);
                        if self.is_test && x.name.s == "TestMain" {
                            self.f.autouse.push(d);
                        }
                    }
                }
            }
        }
    }

    fn declare_values(&mut self, v: &[ValueSpec<'s>]) {
        for s in v {
            for n in &s.names {
                if n.s != "_" {
                    self.named_def(n, Kind::Variable, s.start, s.end, s.at);
                }
            }
        }
    }

    fn declare_type(&mut self, t: &TypeSpec<'s>) -> DefIx {
        let kind = match &t.ty {
            E::StructT(_) if !t.alias => Kind::Class,
            E::IfaceT(_) if !t.alias => Kind::Interface,
            _ => Kind::Type,
        };
        self.named_def(&t.name, kind, t.start, t.end, None)
    }

    fn decl(&mut self, d: &Decl<'s>) {
        match d {
            Decl::Import(_) => {}
            Decl::Const(v) => self.values(v, true),
            Decl::Var(v) => self.values(v, false),
            Decl::Type(v) => v.iter().for_each(|t| self.type_decl(t)),
            Decl::Func(x) => self.func_decl(x),
        }
    }

    fn values(&mut self, specs: &[ValueSpec<'s>], is_const: bool) {
        let mut last: Option<&ValueSpec<'s>> = None;
        let mut last_ty = None;
        for s in specs {
            let ids: Vec<Option<DefIx>> = s
                .names
                .iter()
                .map(|n| {
                    let sym = self.scopes.last()?.get(n.s)?;
                    self.f.syms[*sym as usize].defs.first().copied()
                })
                .collect();
            let first = ids.iter().flatten().next().copied();
            let up = self.cur;
            self.cur = first.or(up);
            let mut ty = s.ty.as_ref().map(|t| self.t(t));
            let xs: Vec<ExId> = s.values.iter().map(|v| self.e(v)).collect();
            if !s.values.is_empty() {
                self.fill(s.names.len(), &s.values, Some(s.start));
            }
            self.give_all(s, &xs, ty);
            self.cur = up;
            if is_const {
                // `B` after `A Kind = iota` is a `Kind` as well.
                if s.ty.is_none() && s.values.is_empty() {
                    ty = last_ty;
                } else {
                    (last, last_ty) = (Some(s), ty);
                }
            }
            let from = if s.values.is_empty() && is_const { last } else { Some(s) };
            for (i, d) in ids.iter().enumerate() {
                let init = if ty.is_some() {
                    None
                } else if xs.len() == 1 && s.names.len() > 1 {
                    from.map(|f| self.part(&f.values[0], xs[0], i))
                } else {
                    xs.get(i).copied()
                };
                if let Some(d) = d {
                    let d = &mut self.f.defs[*d as usize];
                    (d.ty, d.init) = (ty, init);
                }
            }
        }
    }

    /// Value `i` of `a, b := x`.
    fn part(&mut self, e: &E<'s>, x: ExId, i: usize) -> ExId {
        match plain(e) {
            E::Call(_) => self.ex(Ex::Item(x, i as i32)),
            // `v, ok := m[k]`
            _ if i == 0 => x,
            _ => self.none,
        }
    }

    fn type_params(&mut self, ps: &[Param<'s>]) -> Vec<SymIx> {
        // All are in scope for each other's constraints.
        let syms: Vec<Vec<SymIx>> =
            ps.iter().map(|p| p.names.iter().map(|n| self.bind(n, SymSrc::TypeParam(None, None))).collect()).collect();
        for (p, ss) in ps.iter().zip(&syms) {
            let t = self.t(&p.ty);
            // `T ~[]E` says what `T` is like; `T any` says nothing.
            let known = !matches!(&p.ty, E::Name(n) if matches!(n.s, "any" | "comparable"));
            for s in ss {
                self.f.syms[*s as usize].src = SymSrc::TypeParam(known.then_some(t), None);
            }
        }
        syms.into_iter().flatten().collect()
    }

    fn type_decl(&mut self, t: &TypeSpec<'s>) {
        let Some(d) = self.scopes.last().and_then(|s| s.get(t.name.s)).and_then(|s| self.f.syms[*s as usize].defs.first().copied()) else {
            return;
        };
        self.within(d, |g| {
            g.scoped(|g| {
                let ps = g.type_params(&t.tparams);
                g.f.defs[d as usize].tparams = ps;
                match &t.ty {
                    E::StructT(fields) if !t.alias => {
                        let s = g.fields(fields, Some(d));
                        g.f.defs[d as usize].shape = Some(s);
                    }
                    E::IfaceT(elems) if !t.alias => {
                        let s = g.methods(elems, Some(d));
                        g.f.defs[d as usize].shape = Some(s);
                    }
                    x => {
                        let x = g.t(x);
                        g.f.defs[d as usize].ty = Some(x);
                        if t.alias {
                            g.f.aliases.push(d);
                        }
                    }
                }
            })
        });
    }

    fn shape(&mut self, owner: Option<DefIx>, line: u32) -> ShapeIx {
        self.f.shapes.push(Shape { owner, line, ..Shape::default() });
        self.f.shapes.len() as u32 - 1
    }

    fn member(&mut self, s: ShapeIx, n: &str, def: DefIx, ty: Option<TyId>) {
        self.f.shapes[s as usize].members.push(Member {
            name: nm(n),
            is_static: false,
            accessor: false,
            optional: false,
            def: Some(def),
            ty,
            ex: None,
        });
    }

    fn fields(&mut self, fs: &[Field<'s>], owner: Option<DefIx>) -> ShapeIx {
        let s = self.shape(owner, 0);
        let mut seen: FxHashSet<&str> = FxHashSet::default();
        for n in fs.iter().flat_map(|f| f.names.iter().chain(f.names.is_empty().then(|| base(&f.ty)).flatten())) {
            if n.s != "_" && !seen.insert(n.s) {
                self.f.twice.push((self.line(n.pos), format!("the field `{}` is in this struct twice", n.s)));
            }
        }
        for f in fs {
            let ty = self.t(&f.ty);
            for n in f.names.iter().filter(|n| n.s != "_") {
                let d = self.def(n, Kind::Property, f.start, f.end, None, owner);
                self.f.defs[d as usize].ty = Some(ty);
                self.member(s, n.s, d, Some(ty));
            }
            if f.names.is_empty()
                && let Some(n) = base(&f.ty)
            {
                let d = self.def(n, Kind::Property, f.start, f.end, None, owner);
                self.f.defs[d as usize].ty = Some(ty);
                self.member(s, n.s, d, Some(ty));
                match owner {
                    Some(o) => self.f.defs[o as usize].bases.push(ty),
                    None => {
                        let e = self.ex(Ex::As(ty));
                        self.f.shapes[s as usize].spreads.push(e);
                    }
                }
            }
        }
        s
    }

    fn methods(&mut self, es: &[Elem<'s>], owner: Option<DefIx>) -> ShapeIx {
        let s = self.shape(owner, 0);
        self.f.shapes[s as usize].asks = true;
        for e in es {
            match e {
                Elem::Method(n, sig, end) => {
                    let d = self.def(n, Kind::Method, n.pos, *end, None, owner);
                    let fx = self.scoped(|g| g.sig(sig, vec![]));
                    self.f.defs[d as usize].funcs.push(fx);
                    self.member(s, n.s, d, None);
                }
                Elem::Embed(t) => {
                    let ty = self.t(t);
                    match owner {
                        Some(o) => self.f.defs[o as usize].bases.push(ty),
                        None => {
                            let e = self.ex(Ex::As(ty));
                            self.f.shapes[s as usize].spreads.push(e);
                        }
                    }
                }
                Elem::Union(v) => {
                    for t in v {
                        self.t(t);
                    }
                }
            }
        }
        s
    }

    fn func_decl(&mut self, x: &FuncDecl<'s>) {
        let own = |g: &Self| g.scopes[0].get(x.name.s).and_then(|s| g.f.syms[*s as usize].defs.first().copied());
        let Some(r) = &x.recv else {
            // `init` belongs to loading the package.
            let d = if matches!(x.name.s, "init" | "_") { None } else { own(self) };
            let up = std::mem::replace(&mut self.cur, d);
            let fx = self.scoped(|g| {
                let tps = g.type_params(&x.tparams);
                let fx = g.sig(&x.sig, tps);
                g.body(fx, x.body.as_deref());
                fx
            });
            if let Some(d) = d {
                self.f.defs[d as usize].funcs.push(fx);
            }
            self.cur = up;
            return;
        };
        let Some(t) = base(&r.ty) else { return };
        let owner = self.owner(t, x);
        let d = self.def(&x.name, Kind::Method, x.start, x.end, x.at, Some(owner));
        self.f.defs[d as usize].parent = Some(owner);
        self.within(d, |g| {
            g.scoped(|g| {
                // `func (s *Stack[E]) ..`: `E` is the type's own parameter by another name.
                let inner = if let E::Star(x) = plain(&r.ty) { plain(x) } else { plain(&r.ty) };
                if let E::Index(_, ps) = inner {
                    let mine = g.f.defs[owner as usize].tparams.clone();
                    for (i, p) in ps.iter().enumerate() {
                        let E::Name(n) = p else { continue };
                        match mine.get(i) {
                            Some(s) => {
                                g.scopes.last_mut().expect("a scope").insert(n.s, *s);
                            }
                            None => {
                                let s = g.bind(n, SymSrc::TypeParam(None, None));
                                g.f.defs[owner as usize].tparams.push(s);
                            }
                        }
                    }
                }
                let ty = match inner {
                    E::Index(x, ps) => {
                        let args: Vec<TyId> = ps.iter().map(|p| g.t_quiet(p)).collect();
                        g.name_ty(x, args.into())
                    }
                    x => g.t(x),
                };
                let fx = g.sig(&x.sig, vec![]);
                for n in &r.names {
                    g.bind(n, SymSrc::Typed(ty));
                }
                g.f.defs[d as usize].funcs.push(fx);
                let s = g.f.defs[owner as usize].shape.expect("an owner has one");
                g.member(s, x.name.s, d, None);
                g.body(fx, x.body.as_deref());
            })
        });
    }

    /// What the methods of `t` hang on: its declaration, or a stand-in.
    fn owner(&mut self, t: &Id<'s>, x: &FuncDecl<'s>) -> DefIx {
        // `type A = B`: a method of `A` is one of `B`.
        let mut t = *t;
        for _ in 0..4 {
            let Some(s) = self.alias_of.get(t.s) else { break };
            t.s = s;
        }
        let t = &t;
        let d = match (self.types.get(t.s), self.parts.get(t.s)) {
            (Some(d), _) | (None, Some(d)) => *d,
            _ => {
                let d = self.def(t, Kind::Class, x.start, x.start, None, None);
                self.parts.insert(t.s, d);
                self.f.parts.push((nm(t.s), d));
                d
            }
        };
        if self.f.defs[d as usize].shape.is_none() {
            let s = self.shape(Some(d), 0);
            self.f.defs[d as usize].shape = Some(s);
        }
        d
    }

    fn sig(&mut self, s: &Sig<'s>, tparams: Vec<SymIx>) -> FnIx {
        let mut f = Func { tparams, ..Func::default() };
        // The types first: in `func(url string, v url.Values)` the second `url` is the package.
        let ts: Vec<TyId> = s.params.iter().chain(&s.results).map(|p| self.t(&p.ty)).collect();
        for (p, t) in s.params.iter().zip(&ts) {
            let mut ty = *t;
            if p.rest {
                ty = self.ty(Ty::Array(ty));
                f.rest = true;
            }
            if p.names.is_empty() {
                f.params.push((None, Some(ty)));
            }
            for n in &p.names {
                let s = self.bind(n, SymSrc::Typed(ty));
                f.params.push((Some(s), Some(ty)));
            }
        }
        f.required = f.params.len() as u32 - f.rest as u32;
        let mut rets = vec![];
        for (p, ty) in s.results.iter().zip(&ts[s.params.len()..]) {
            if p.names.is_empty() {
                rets.push(*ty);
            }
            for n in &p.names {
                self.bind(n, SymSrc::Typed(*ty));
                rets.push(*ty);
            }
        }
        f.gives = rets.len() as u32;
        if s.results.iter().any(|p| !p.names.is_empty()) {
            self.named.insert(self.f.funcs.len() as u32);
        }
        f.ret = Some(match rets.len() {
            0 => self.ty(Ty::Prim),
            1 => rets[0],
            _ => self.ty(Ty::Tuple(rets.into())),
        });
        self.f.funcs.push(f);
        self.f.funcs.len() as u32 - 1
    }

    fn body(&mut self, fx: FnIx, b: Option<&[S<'s>]>) {
        if let Some(b) = b {
            self.f.funcs[fx as usize].has_body = true;
            self.fns.push(fx);
            // Its parameters and results share the scope of its body.
            self.stmts(b);
            self.fns.pop();
        }
    }

    // ── Types ─────────────────────────────────────────────────────────────

    fn t(&mut self, e: &E<'s>) -> TyId {
        match e {
            E::Name(_) | E::Sel(..) => self.name_ty(e, Box::new([])),
            E::Index(x, a) => {
                let a: Vec<TyId> = a.iter().map(|a| self.t(a)).collect();
                self.name_ty(x, a.into())
            }
            E::Paren(x) | E::Star(x) | E::Same(x) => self.t(x),
            E::ArrayT(n, x) => {
                if let Some(n) = n {
                    self.e(n);
                }
                let t = self.t(x);
                self.ty(Ty::Array(t))
            }
            E::MapT(k, v) => {
                let kv = [self.t(k), self.t(v)];
                self.ty(Ty::Global(nm("Map"), kv.into()))
            }
            E::ChanT(x) => {
                let t = self.t(x);
                self.ty(Ty::Global(nm("Set"), [t].into()))
            }
            E::FuncT(s) => {
                let fx = self.scoped(|g| g.sig(s, vec![]));
                self.ty(Ty::Fn(fx))
            }
            E::StructT(f) => {
                let s = self.fields(f, None);
                self.ty(Ty::Shape(s))
            }
            E::IfaceT(m) => {
                let s = self.methods(m, None);
                self.ty(Ty::Shape(s))
            }
            E::Bad => self.ty(Ty::Unknown),
            x => {
                self.e(x);
                self.ty(Ty::Unknown)
            }
        }
    }

    /// The type in `T{}` and `new(T)`.
    fn made(&mut self, e: &E<'s>) -> TyId {
        let up = std::mem::replace(&mut self.makes, true);
        let t = self.t(e);
        self.makes = up;
        t
    }

    /// Is this surely a value and not a type?
    fn is_value(&self, e: &E<'s>) -> bool {
        let named = |n: &Id<'s>| {
            self.find(n.s).is_some_and(|s| {
                let s = &self.f.syms[s as usize];
                let kinds = |k: Kind| matches!(k, Kind::Variable | Kind::Function);
                !matches!(s.src, SymSrc::Import(..) | SymSrc::TypeParam(..)) && s.defs.iter().all(|d| kinds(self.f.defs[*d as usize].kind))
            })
        };
        match e {
            E::Num
            | E::Str
            | E::Func(..)
            | E::Lit(..)
            | E::Slice(..)
            | E::Assert(..)
            | E::Same(_)
            | E::Not(_)
            | E::Recv(_)
            | E::Ops(..) => true,
            E::Name(n) => matches!(n.s, "true" | "false") || named(n),
            E::Sel(x, _) | E::Index(x, _) | E::Star(x) | E::Paren(x) => self.is_value(x),
            E::Call(c) => !matches!(&c.f, E::Name(n) if n.s == "new"),
            _ => false,
        }
    }

    /// A type without noting that it was mentioned here.
    fn t_quiet(&mut self, e: &E<'s>) -> TyId {
        let n = self.f.refs.len();
        let t = self.t(e);
        self.f.refs.truncate(n);
        t
    }

    fn name_ty(&mut self, e: &E<'s>, args: Box<[TyId]>) -> TyId {
        match e {
            E::Name(n) => {
                let t = match self.find(n.s) {
                    Some(s) => self.ty(Ty::Sym(s, args)),
                    None if n.s == "string" => self.ty(Ty::GoName(nm(n.s), true, args)),
                    None => self.ty(Ty::GoName(nm(n.s), is_basic(n.s), args)),
                };
                self.refer(Target::Ty(t), if self.makes { RefKind::New } else { RefKind::Type }, n.pos);
                t
            }
            E::Sel(x, n) => {
                let q = match &**x {
                    E::Name(p) => {
                        let q = match self.find(p.s) {
                            Some(s) => self.ty(Ty::Sym(s, Box::new([]))),
                            None => self.ty(Ty::GoName(nm(p.s), false, Box::new([]))),
                        };
                        self.refer(Target::Ty(q), RefKind::Use, p.pos);
                        q
                    }
                    x => self.t(x),
                };
                let t = self.ty(Ty::Qual(q, nm(n.s), args));
                self.refer(Target::Ty(t), if self.makes { RefKind::New } else { RefKind::Type }, n.pos);
                t
            }
            E::Paren(x) | E::Star(x) => self.name_ty(x, args),
            x => self.t(x),
        }
    }

    // ── Expressions ───────────────────────────────────────────────────────

    fn es(&mut self, es: &[E<'s>]) -> Vec<ExId> {
        es.iter().map(|e| self.e(e)).collect()
    }

    fn e(&mut self, e: &E<'s>) -> ExId {
        self.value(e, RefKind::Use)
    }

    /// Reads an expression, noting what it mentions; `kind` is what is done with it.
    fn value(&mut self, e: &E<'s>, kind: RefKind) -> ExId {
        match e {
            E::Bad => self.ex(Ex::Unknown),
            E::Num => self.none,
            E::Str => self.ex(Ex::Str),
            E::Name(n) => {
                if n.s == "_" {
                    return self.ex(Ex::Unknown);
                }
                let x = match self.find(n.s) {
                    Some(s) => self.ex(Ex::Sym(s)),
                    None if matches!(n.s, "true" | "false" | "nil" | "iota") => return self.none,
                    None => self.ex(Ex::Global(nm(n.s))),
                };
                self.refer(Target::Ex(x), kind, n.pos);
                x
            }
            E::Paren(x) => self.value(x, kind),
            E::Star(x) | E::Same(x) => self.e(x),
            E::Not(x) => {
                self.e(x);
                self.none
            }
            E::Recv(x) => {
                let x = self.e(x);
                self.ex(Ex::Range(x, 0))
            }
            E::Ops(v, test) => {
                let xs = self.es(v);
                if *test {
                    return self.none;
                }
                // `2 * time.Second`: the operand that has a type gives it.
                let mut all = xs.into_iter();
                let first = all.next().unwrap_or(self.none);
                all.fold(first, |l, r| if l == self.none { r } else { l })
            }
            E::Sel(x, n) => {
                let o = self.e(x);
                let m = self.ex(Ex::Member(o, nm(n.s)));
                self.refer(Target::Ex(m), kind, n.pos);
                m
            }
            E::Index(x, a) => {
                let x = self.value(x, kind);
                // An index, or type arguments: `At` tells by what `x` is.
                let ts: Vec<TyId> = a
                    .iter()
                    .map(|a| {
                        if is_type(a) {
                            self.t(a)
                        } else {
                            self.e(a);
                            self.t_quiet(a)
                        }
                    })
                    .collect();
                self.ex(Ex::At(x, ts.into()))
            }
            E::Slice(x, a) => {
                let x = self.e(x);
                self.es(a);
                self.ex(Ex::Part(x))
            }
            E::Assert(x, t) => {
                let on = self.e(x);
                match t {
                    Some(t) => {
                        let t = self.t(t);
                        let to = self.ex(Ex::As(t));
                        self.give(x, to, Ctx::Held(on));
                        to
                    }
                    None => self.ex(Ex::Unknown),
                }
            }
            E::Func(s, b) => {
                let fx = self.scoped(|g| {
                    let fx = g.sig(s, vec![]);
                    g.body(fx, Some(b));
                    fx
                });
                self.ex(Ex::Fn(fx))
            }
            E::Lit(t, v) => {
                let on = match t {
                    Some(t) => {
                        let t = self.made(t);
                        self.ex(Ex::As(t))
                    }
                    None => self.ex(Ex::Unknown),
                };
                self.literal(on, v, t.as_deref());
                on
            }
            E::Call(c) => self.call(c),
            E::ArrayT(..) | E::MapT(..) | E::ChanT(_) | E::FuncT(_) | E::StructT(_) | E::IfaceT(_) => {
                let t = self.t(e);
                self.ex(Ex::As(t))
            }
        }
    }

    /// The entries of `T{..}`, where `on` is a value of `T` and `t` is how `T` is written.
    fn literal(&mut self, on: ExId, v: &[(Option<E<'s>>, E<'s>)], t: Option<&E<'s>>) {
        let (key_t, elem_t) = match t.map(plain) {
            Some(E::MapT(k, v)) => (Some(&**k), Some(&**v)),
            Some(E::ArrayT(_, v)) => (None, Some(&**v)),
            Some(E::Star(x)) => return self.literal(on, v, Some(x)),
            _ => (None, None),
        };
        let mut others = vec![];
        let mut seen: FxHashSet<&str> = FxHashSet::default();
        for (k, _) in v.iter().filter(|_| elem_t.is_none()) {
            if let Some(E::Name(n)) = k
                && !seen.insert(n.s)
            {
                self.f.twice.push((self.line(n.pos), format!("`{}` is given twice in one literal", n.s)));
            }
        }
        for (i, (k, x)) in v.iter().enumerate() {
            let mut inner = None;
            let mut to = None;
            match k {
                Some(E::Name(n)) if elem_t.is_none() => {
                    // A field, unless `T` is a map or array with this as a key.
                    let f = self.ex(Ex::Field(on, nm(n.s)));
                    self.refer(Target::Ex(f), RefKind::Key, n.pos);
                    to = Some(f);
                    let other = match self.find(n.s) {
                        Some(s) => self.ex(Ex::Sym(s)),
                        None => self.ex(Ex::Global(nm(n.s))),
                    };
                    others.push((n.pos, other));
                }
                Some(E::Lit(None, kv)) => {
                    let key = self.ex(Ex::Range(on, 0));
                    self.literal(key, kv, key_t);
                }
                Some(k) => {
                    self.e(k);
                }
                None => {}
            }
            if let E::Lit(None, xv) = x {
                let at = *inner.get_or_insert_with(|| self.ex(Ex::Range(on, 1)));
                self.literal(at, xv, elem_t);
            } else {
                let v = self.e(x);
                if self.may_lack(v) {
                    // `T{a, b}` of a struct gives its fields in order.
                    let nth = if k.is_none() && elem_t.is_none() { 2 + i.min(250) as u8 } else { 1 };
                    let to = to.unwrap_or_else(|| self.ex(Ex::Range(on, nth)));
                    self.give(x, v, Ctx::To(to));
                }
            }
        }
        if !others.is_empty() {
            let all = others.iter().map(|o| o.1).collect::<Vec<_>>();
            let all = self.ex(Ex::Array(all.into()));
            for (pos, other) in others {
                let k = self.ex(Ex::MapKey(on, other, all));
                self.refer(Target::Ex(k), RefKind::Use, pos);
            }
        }
    }

    fn call(&mut self, c: &Call<'s>) -> ExId {
        let f = plain(&c.f);
        if is_type(f) {
            let t = self.t(f);
            self.es(&c.args);
            return self.ex(Ex::As(t));
        }
        if let E::Name(n) = f
            && self.find(n.s).is_none()
            && is_builtin(n.s)
        {
            // Something else, should the package declare a function of that name.
            let g = self.ex(Ex::Global(nm(n.s)));
            self.refer(Target::Ex(g), RefKind::Call, n.pos);
            let at = self.f.refs.len() - 1;
            self.count(at, c, None);
            let mut xs = vec![];
            let mut made = None;
            for (i, a) in c.args.iter().enumerate() {
                if i == 0 && n.s == "new" && self.is_value(a) {
                    // `new(x)` of a value, since Go 1.26: a pointer to a copy.
                    let v = self.e(a);
                    made = Some(v);
                } else if i == 0 && matches!(n.s, "new" | "make") {
                    let t = self.made(a);
                    made = Some(self.ex(Ex::As(t)));
                } else {
                    xs.push(self.e(a));
                }
            }
            let otherwise = match n.s {
                "new" | "make" => made.unwrap_or(self.none),
                "append" => xs.first().copied().unwrap_or(self.none),
                "min" | "max" => self.ex(Ex::OneOf(xs.clone().into())),
                "recover" => self.ex(Ex::Unknown),
                "string" => self.ex(Ex::Str),
                _ => self.none,
            };
            let call = self.ex(Ex::Call(g, xs.into(), Box::new([])));
            return self.ex(Ex::Known(call, otherwise));
        }
        let callee = self.value(&c.f, RefKind::Call);
        let mut called = None;
        // The callee's own reference is the last one before its type arguments.
        let named = match f {
            E::Index(x, _) => plain(x),
            f => f,
        };
        if let E::Name(n) | E::Sel(_, n) = named
            && let Some(at) = self.f.refs.iter().rposition(|r| r.pos == n.pos)
        {
            called = Some(at);
        }
        let xs = self.es(&c.args);
        if let Some(at) = called {
            self.count(at, c, xs.first().copied());
        }
        let call = self.ex(Ex::Call(callee, xs.clone().into(), Box::new([])));
        for (i, (e, x)) in c.args.iter().zip(xs).enumerate() {
            if !c.spread || i + 1 < c.args.len() {
                self.give(e, x, Ctx::Arg(call, i as u32));
            }
        }
        call
    }

    /// Can this be a value of some named type?
    fn may_lack(&self, x: ExId) -> bool {
        !matches!(self.f.exs[x as usize], Ex::Prim | Ex::Str | Ex::Fn(_) | Ex::Unknown)
    }

    /// Notes that value `x`, written as `e`, goes where something else says its type.
    fn give(&mut self, e: &E<'s>, x: ExId, c: Ctx) {
        if self.may_lack(x)
            && let Some(pos) = start(e)
        {
            self.f.ctxs.push(c);
            let line = self.line(pos);
            self.f.given.push(Given { ex: x, want: self.f.ctxs.len() as u32 - 1, line });
        }
    }

    /// `var a, b T = x, y`
    fn give_all(&mut self, s: &ValueSpec<'s>, xs: &[ExId], ty: Option<TyId>) {
        if let Some(t) = ty {
            for (e, x) in s.values.iter().zip(xs) {
                self.give(e, *x, Ctx::Ty(t));
            }
        }
    }

    fn count(&mut self, at: usize, c: &Call<'s>, first: Option<ExId>) {
        // `f(g())` may pass several values, `f(xs...)` any number.
        let one = c.args.len() == 1 && matches!(plain(&c.args[0]), E::Call(_));
        let open = c.spread || one;
        if let (true, false, Some(x)) = (one, c.spread, first) {
            self.f.handed_on.insert(self.f.refs[at].pos, x);
        }
        self.f.refs[at].argc = if open { None } else { u8::try_from(c.args.len()).ok() };
    }

    /// Can these fill the room for `n` values? A call by itself may give any number:
    /// the linker looks at what it calls.
    fn room(&mut self, v: &[E<'s>], n: usize) -> bool {
        if let [e] = v
            && let E::Call(c) = plain(e)
        {
            let f = match plain(&c.f) {
                E::Index(x, _) => plain(x),
                f => f,
            };
            if let E::Name(at) | E::Sel(_, at) = f {
                self.f.fills.insert(at.pos, n as u32);
            }
            return true;
        }
        v.len() == n
    }

    /// `a, b = x, y`
    fn fill(&mut self, n: usize, v: &[E<'s>], at: Option<u32>) {
        // `v, ok := m[k]`
        let two = n == 2 && matches!(v, [e] if matches!(plain(e), E::Index(..) | E::Assert(..) | E::Recv(_) | E::Bad));
        if !two
            && !self.room(v, n)
            && let Some(at) = at
        {
            let s = |n: usize| if n == 1 { "" } else { "s" };
            let what = format!("{} value{} for {n} variable{}", v.len(), s(v.len()), s(n));
            self.f.miscounts.push((self.line(at), what));
        }
    }

    // ── Statements ────────────────────────────────────────────────────────

    fn stmts(&mut self, b: &[S<'s>]) {
        b.iter().for_each(|s| self.stmt(s));
    }

    fn block(&mut self, b: &[S<'s>]) {
        self.scoped(|g| g.stmts(b));
    }

    fn opt(&mut self, s: &Option<Box<S<'s>>>) {
        if let Some(s) = s {
            self.stmt(s);
        }
    }

    /// `a, b := ..`: new names, except those this block already has.
    fn define(&mut self, lhs: &[E<'s>], values: &[ExId]) {
        for (e, v) in lhs.iter().zip(values) {
            match e {
                E::Name(n) if self.scopes.last().is_some_and(|s| s.contains_key(n.s)) => {
                    self.assigned(e);
                }
                E::Name(n) => self.local(n, SymSrc::Init(*v)),
                _ => {}
            }
        }
    }

    fn stmt(&mut self, s: &S<'s>) {
        match s {
            S::Empty | S::Jump(..) => {}
            S::Label(_, s) => self.stmt(s),
            S::Expr(e) => {
                self.e(e);
            }
            S::Exprs(v) => {
                self.es(v);
            }
            S::Return(v, at) => {
                let xs = self.es(v);
                if let Some(f) = self.fns.last().copied() {
                    let gives = self.f.funcs[f as usize].gives as usize;
                    if !(v.is_empty() && self.named.contains(&f)) && !self.room(v, gives) {
                        let (line, n) = (self.line(*at), v.len());
                        let s = |n: usize| if n == 1 { "" } else { "s" };
                        self.f.miscounts.push((line, format!("returns {n} value{}, the function gives {gives}", s(n))));
                    }
                }
                let ret = self.fns.last().and_then(|f| self.f.funcs[*f as usize].ret);
                let ts: Vec<TyId> = match ret.map(|t| (t, &self.f.tys[t as usize])) {
                    Some((_, Ty::Tuple(ts))) => ts.to_vec(),
                    Some((t, _)) => vec![t],
                    None => vec![],
                };
                if ts.len() == v.len() {
                    for ((e, x), t) in v.iter().zip(xs).zip(ts) {
                        self.give(e, x, Ctx::Ty(t));
                    }
                }
            }
            S::Assign { lhs, rhs, define, op } => {
                let xs = self.es(rhs);
                self.fill(lhs.len(), rhs, lhs.first().and_then(start));
                if !*define {
                    let to: Vec<ExId> = lhs.iter().map(|e| if *op { self.e(e) } else { self.assigned(e) }).collect();
                    if lhs.len() == rhs.len() {
                        for ((e, x), to) in rhs.iter().zip(xs).zip(to) {
                            self.give(e, x, Ctx::To(to));
                        }
                    }
                    return;
                }
                let vs: Vec<ExId> =
                    if rhs.len() == 1 && lhs.len() > 1 { (0..lhs.len()).map(|i| self.part(&rhs[0], xs[0], i)).collect() } else { xs };
                self.define(lhs, &vs);
            }
            S::Block(b) => self.block(b),
            S::If(init, cond, then, other) => self.scoped(|g| {
                g.opt(init);
                if let Some(c) = cond {
                    g.e(c);
                }
                g.block(then);
                g.opt(other);
            }),
            S::Switch(init, tag, clauses) => self.scoped(|g| {
                g.opt(init);
                g.opt(tag);
                for (on, b) in clauses {
                    g.es(on);
                    g.block(b);
                }
            }),
            S::TypeSwitch(init, name, x, clauses) => self.scoped(|g| {
                g.opt(init);
                let x = g.e(x);
                let mut bound = vec![];
                for (on, b) in clauses {
                    let mut ts: Vec<TyId> = vec![];
                    for on in on.iter().filter(|t| !matches!(t, E::Name(n) if n.s == "nil")) {
                        let t = g.t(on);
                        let to = g.ex(Ex::As(t));
                        g.give(on, to, Ctx::Held(x));
                        ts.push(t);
                    }
                    g.scoped(|g| {
                        if let Some(n) = name {
                            let src = if let ([t], 1) = (&ts[..], on.len()) { SymSrc::Typed(*t) } else { SymSrc::Init(x) };
                            bound.push(g.bind(n, src));
                        }
                        g.stmts(b);
                    });
                }
                // One name, whichever clause reads it.
                let read = bound.iter().any(|s| g.used.borrow().contains(s));
                if let (Some(n), false) = (name, read)
                    && n.s != "_"
                {
                    let s = g.sym(n.s, SymSrc::None);
                    g.locals.push((s, n.pos));
                }
            }),
            S::Select(clauses) => {
                for (on, b) in clauses {
                    self.scoped(|g| {
                        if let Some(s) = on {
                            g.stmt(s);
                        }
                        g.stmts(b);
                    });
                }
            }
            S::For(init, cond, post, body) => self.scoped(|g| {
                g.opt(init);
                g.opt(cond);
                g.opt(post);
                g.block(body);
            }),
            S::Range { lhs, define, over, body } => {
                let x = self.e(over);
                self.scoped(|g| {
                    if *define {
                        let vs: Vec<ExId> = (0..lhs.len()).map(|i| g.ex(Ex::Range(x, i as u8))).collect();
                        g.define(lhs, &vs);
                    } else {
                        g.es(lhs);
                    }
                    g.block(body);
                });
            }
            S::Decl(d) => {
                match d {
                    Decl::Const(v) | Decl::Var(v) => return self.local_values(v, matches!(d, Decl::Const(_))),
                    Decl::Type(v) => v.iter().for_each(|t| {
                        self.declare_type(t);
                    }),
                    _ => {}
                }
                self.decl(d);
            }
        }
    }

    fn local_values(&mut self, specs: &[ValueSpec<'s>], is_const: bool) {
        let mut last_ty = None;
        for s in specs {
            let mut ty = s.ty.as_ref().map(|t| self.t(t));
            let xs = self.es(&s.values);
            if !s.values.is_empty() {
                self.fill(s.names.len(), &s.values, Some(s.start));
            }
            self.give_all(s, &xs, ty);
            if is_const {
                if s.ty.is_none() && s.values.is_empty() {
                    ty = last_ty;
                } else {
                    last_ty = ty;
                }
            }
            for (i, n) in s.names.iter().enumerate() {
                let src = match ty {
                    Some(t) => SymSrc::Typed(t),
                    None if xs.len() == 1 && s.names.len() > 1 => SymSrc::Init(self.part(&s.values[0], xs[0], i)),
                    None => SymSrc::Init(xs.get(i).copied().unwrap_or(self.none)),
                };
                if is_const {
                    self.bind(n, src);
                } else {
                    self.local(n, src);
                }
            }
        }
    }
}
