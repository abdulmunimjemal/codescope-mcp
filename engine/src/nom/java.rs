//! Java source text -> the model of class-based languages.

use super::*;
use crate::facts::name as nm;

pub fn read(path: &str, text: &str) -> FileFacts {
    let mut j = Java { r: Reader::new(Lang::Java, text), on: None, library: path.starts_with("library/") };
    let Some(tree) = parse(tree_sitter_java::LANGUAGE.into(), text) else {
        j.r.f.panicked = true;
        return j.r.done();
    };
    j.r.survey(tree.root_node(), |k| matches!(k, "line_comment" | "block_comment"));
    j.file(tree.root_node());
    j.r.n.aims.sort_unstable_by_key(|a| a.0);
    j.r.done()
}

const INT: P = P::Num(2);
const LONG: P = P::Num(3);
const FLOAT: P = P::Num(4);
const DOUBLE: P = P::Num(5);

struct Java<'s> {
    r: Reader<'s>,
    /// What the switch at hand is about.
    on: Option<Ix>,
    /// Written down for the library: types are only known in part unless marked.
    library: bool,
}

/// Annotations whose tools write members of the class they are on.
const WRITERS: [&str; 24] = [
    "Data",
    "Getter",
    "Setter",
    "Value",
    "Builder",
    "SuperBuilder",
    "With",
    "Slf4j",
    "Log",
    "Log4j",
    "Log4j2",
    "CommonsLog",
    "Flogger",
    "AllArgsConstructor",
    "NoArgsConstructor",
    "RequiredArgsConstructor",
    "Delegate",
    "UtilityClass",
    "FieldNameConstants",
    "XSlf4j",
    "Accessors",
    "ToString",
    "EqualsAndHashCode",
    "Jacksonized",
];

struct Mods {
    is_static: bool,
    is_abstract: bool,
    is_default: bool,
    is_test: bool,
    written: bool,
    whole: bool,
    /// The line of `@Override`, or 0.
    instead: u32,
    /// The project's, unless `private`.
    seen: bool,
}

impl<'s> Java<'s> {
    fn file(&mut self, root: Node) {
        for n in children(root) {
            match n.kind() {
                "package_declaration" => {
                    if let Some(p) = children(n).into_iter().find(|c| matches!(c.kind(), "scoped_identifier" | "identifier")) {
                        self.r.n.spaces[0].path = path(self.r.say(p));
                    }
                }
                "import_declaration" => self.import(n),
                _ => {
                    if let Some(t) = self.class(n, None) {
                        self.r.n.spaces[0].types.push(t);
                    }
                }
            }
        }
    }

    fn import(&mut self, n: Node) {
        let Some(p) = children(n).into_iter().find(|c| matches!(c.kind(), "scoped_identifier" | "identifier")) else { return };
        let all = child(n, "asterisk").is_some();
        let members = (0..n.child_count()).filter_map(|i| n.child(i as u32)).any(|c| c.kind() == "static");
        let said = path(self.r.say(p));
        let last = p.child_by_field_name("name").unwrap_or(p);
        let name = (!all).then(|| nm(self.r.say(last)));
        self.r.n.spaces[0].imports.push(Import { path: said, name, members });
        if !all {
            let i = self.r.n.spaces[0].imports.len() as u32 - 1;
            self.r.refer(RefKind::Import, last, R::Import(0, i), None);
        }
    }

    fn mods(&mut self, n: Node) -> Mods {
        let mut m = Mods {
            is_static: false,
            is_abstract: false,
            is_default: false,
            is_test: false,
            written: false,
            whole: false,
            instead: 0,
            seen: true,
        };
        let Some(all) = child(n, "modifiers") else { return m };
        for i in 0..all.child_count() {
            let Some(c) = all.child(i as u32) else { continue };
            match c.kind() {
                "static" => m.is_static = true,
                "abstract" => m.is_abstract = true,
                "default" => m.is_default = true,
                "private" => m.seen = false,
                "marker_annotation" | "annotation" => {
                    let name = c.child_by_field_name("name").map_or("", |n| self.r.say(n));
                    let name = name.rsplit('.').next().unwrap_or(name);
                    m.whole |= name == "Whole";
                    if name == "Override" {
                        m.instead = c.start_position().row as u32 + 1;
                    }
                    m.written |= WRITERS.contains(&name);
                    m.is_test |=
                        matches!(name, "Test" | "ParameterizedTest" | "RepeatedTest" | "TestFactory" | "TestTemplate" | "Property");
                }
                _ => {}
            }
        }
        m
    }

    /// Names used in annotations.
    fn annotations(&mut self, n: Node) {
        let Some(all) = child(n, "modifiers") else { return };
        for c in children(all) {
            self.annotation(c);
        }
    }

    fn annotation(&mut self, c: Node) {
        let Some(name) = c.child_by_field_name("name") else { return };
        let t = self.path_type(name, &[]);
        if let Some(args) = c.child_by_field_name("arguments") {
            for a in children(args) {
                let (key, value) = match a.kind() {
                    "element_value_pair" => (a.child_by_field_name("key"), a.child_by_field_name("value")),
                    _ => (None, Some(a)),
                };
                if let Some(k) = key {
                    let on = self.r.ex(E::As(t));
                    let e = self.r.ex(E::Member(on, nm(self.r.say(k))));
                    self.r.refer(RefKind::Use, k, R::Ex(e), None);
                }
                if let Some(v) = value {
                    self.expr(v);
                }
            }
        }
    }

    // ── Declarations ──────────────────────────────────────────────────────

    /// A class, interface, enum, record or annotation; `None` if `n` is something else.
    fn class(&mut self, n: Node, owner: Option<(Ix, Option<DefIx>)>) -> Option<Ix> {
        let (kind, mut sort) = match n.kind() {
            "class_declaration" | "record_declaration" => (Kind::Class, Sort::Class),
            "interface_declaration" | "annotation_type_declaration" => (Kind::Interface, Sort::Interface),
            "enum_declaration" => (Kind::Enum, Sort::Enum),
            _ => return None,
        };
        let name = n.child_by_field_name("name")?;
        let body = n.child_by_field_name("body");
        let mods = self.mods(n);
        if mods.is_abstract && sort == Sort::Class {
            sort = Sort::Abstract;
        }
        let d = self.r.def(kind, name, n, body, owner.and_then(|o| o.1));
        self.r.f.defs[d as usize].exported = mods.seen;
        let t = self.r.type_(nm(self.r.say(name)), Some(d), sort);
        self.r.n.types[t as usize].open = mods.written || self.library && !mods.whole;
        let scope = Scope { ty: Some(t), fun: None, head: false, ..self.r.at() };
        self.with(d, |j| {
            j.annotations(n);
            j.inside(Scope { head: true, ..scope }, |j| {
                j.tparams(n, |j, p| j.r.n.types[t as usize].tparams = p);
                if n.kind() == "annotation_type_declaration" {
                    let path = ["java", "lang", "annotation", "Annotation"].map(nm);
                    let up = j.r.ty(T::Path(path.into(), [].into(), j.r.scope));
                    j.r.n.types[t as usize].bases.push(up);
                }
                for field in ["superclass", "interfaces", "permits"] {
                    let Some(up) = n.child_by_field_name(field) else { continue };
                    j.based(up, t, field != "permits");
                }
                for c in children(n).into_iter().filter(|c| c.kind() == "extends_interfaces") {
                    j.based(c, t, true);
                }
            });
            j.inside(scope, |j| {
                match n.kind() {
                    "enum_declaration" => j.enum_base(t),
                    "record_declaration" => j.record(n, t, d),
                    _ => {}
                }
                if let Some(b) = body {
                    j.members(b, t, Some(d));
                }
            });
        });
        Some(t)
    }

    fn inside<X>(&mut self, s: Scope, f: impl FnOnce(&mut Self) -> X) -> X {
        self.r.n.scopes.push(s);
        let was = std::mem::replace(&mut self.r.scope, self.r.n.scopes.len() as u32 - 1);
        let x = f(self);
        self.r.scope = was;
        x
    }

    fn based(&mut self, n: Node, t: Ix, counts: bool) {
        for c in children(n) {
            if c.kind() == "type_list" {
                self.based(c, t, counts);
                continue;
            }
            let b = self.type_as(c, RefKind::Extends);
            if counts {
                self.r.n.types[t as usize].bases.push(b);
            }
        }
    }

    /// `Enum<Me>`, and `values()` that every enum has.
    fn enum_base(&mut self, t: Ix) {
        let me = self.r.ty(T::This(self.r.scope));
        let e = self.r.ty(T::Path([nm("java"), nm("lang"), nm("Enum")].into(), [me].into(), self.r.scope));
        self.r.n.types[t as usize].bases.push(e);
        let all = self.r.ty(T::Array(me));
        let text = self.r.ty(T::Prim(P::Str));
        for (name, ret, takes) in [("values", all, None), ("valueOf", me, Some(text))] {
            let f = self.r.fun(nm(name), None);
            if let Some(p) = takes {
                let v = self.r.var(Var { name: nm("name"), def: None, ty: Some(p), init: None, how: How::Param(f, 0) });
                self.r.n.funs[f as usize].params = vec![v];
                self.r.n.funs[f as usize].required = 1;
            }
            self.r.n.funs[f as usize].ret = Some(ret);
            self.r.n.funs[f as usize].has_body = true;
            self.r.member(t, nm(name), What::Fun(f), true);
        }
    }

    /// The parts of a record: a field and a method for each, and the constructor from all.
    fn record(&mut self, n: Node, t: Ix, d: DefIx) {
        let Some(ps) = n.child_by_field_name("parameters") else { return };
        let mut params = vec![];
        for p in children(ps) {
            let (Some(name), Some(ty)) = (p.child_by_field_name("name"), p.child_by_field_name("type")) else { continue };
            self.annotations(p);
            let ty = self.type_(ty);
            let part = self.r.def(Kind::Property, name, p, None, Some(d));
            self.r.f.defs[part as usize].exported = true;
            let word = nm(self.r.say(name));
            let v = self.r.var(Var { name: word, def: Some(part), ty: Some(ty), init: None, how: How::Plain });
            self.r.member(t, word, What::Var(v), false);
            let f = self.r.fun(word, Some(part));
            self.r.n.funs[f as usize].ret = Some(ty);
            self.r.n.funs[f as usize].has_body = true;
            self.r.member(t, word, What::Fun(f), false);
            params.push(self.r.var(Var { name: word, def: None, ty: Some(ty), init: None, how: How::Plain }));
        }
        let body = n.child_by_field_name("body");
        let own = body.is_some_and(|b| {
            children(b).iter().any(|c| {
                c.kind() == "constructor_declaration"
                    && c.child_by_field_name("parameters").is_some_and(|p| children(p).len() == params.len())
            })
        });
        if !own {
            let f = self.r.fun(self.r.n.types[t as usize].name, None);
            let fun = &mut self.r.n.funs[f as usize];
            (fun.required, fun.params, fun.is_new, fun.has_body) = (params.len() as u32, params, true, true);
            self.r.member(t, self.r.n.types[t as usize].name, What::Fun(f), false);
        }
    }

    fn members(&mut self, body: Node, t: Ix, d: Option<DefIx>) {
        let in_interface = self.r.n.types[t as usize].sort == Sort::Interface;
        for m in children(body) {
            match m.kind() {
                "field_declaration" | "constant_declaration" => self.field(m, t, d, in_interface),
                "method_declaration" | "annotation_type_element_declaration" => self.method(m, t, d, in_interface),
                "constructor_declaration" | "compact_constructor_declaration" => self.constructor(m, t, d),
                "enum_constant" => self.constant(m, t, d),
                "enum_body_declarations" => self.members(m, t, d),
                "static_initializer" => {
                    if let Some(b) = child(m, "block") {
                        self.r_block(|j| j.stmt(b));
                    }
                }
                "block" => self.r_block(|j| j.stmt(m)),
                _ => {
                    if let Some(inner) = self.class(m, Some((t, d))) {
                        self.r.member(t, self.r.n.types[inner as usize].name, What::Type(inner), true);
                    }
                }
            }
        }
        // Without one written, a class can be made with nothing.
        let has = self.r.n.types[t as usize].members.iter().any(|m| matches!(m.what, What::Fun(f) if self.r.n.funs[f as usize].is_new));
        if !has && !in_interface && !self.r.n.types[t as usize].open {
            let f = self.r.fun(self.r.n.types[t as usize].name, None);
            (self.r.n.funs[f as usize].is_new, self.r.n.funs[f as usize].has_body) = (true, true);
            self.r.member(t, self.r.n.types[t as usize].name, What::Fun(f), false);
        }
    }

    fn r_block<X>(&mut self, f: impl FnOnce(&mut Self) -> X) -> X {
        self.r.blocks.push(vec![]);
        let x = f(self);
        self.r.blocks.pop();
        x
    }

    fn field(&mut self, n: Node, t: Ix, d: Option<DefIx>, in_interface: bool) {
        let mods = self.mods(n);
        self.annotations(n);
        self.r.n.types[t as usize].open |= mods.written;
        let Some(ty) = n.child_by_field_name("type") else { return };
        let ty = self.type_(ty);
        for v in children(n).into_iter().filter(|c| c.kind() == "variable_declarator") {
            let Some(name) = v.child_by_field_name("name") else { continue };
            let value = v.child_by_field_name("value");
            let ty = self.dims(v, ty);
            let def = self.r.def(Kind::Property, name, n, value, d);
            self.r.f.defs[def as usize].exported = mods.seen;
            let word = nm(self.r.say(name));
            let i = self.r.var(Var { name: word, def: Some(def), ty: Some(ty), init: None, how: How::Plain });
            self.r.member(t, word, What::Var(i), mods.is_static || in_interface);
            if !mods.seen {
                self.r.keep(t);
            }
            if let Some(x) = value {
                self.with(def, |j| {
                    let e = j.expr(x);
                    j.wants(e, Wanted::Ty(ty));
                });
            }
        }
    }

    /// Does `f` with `d` as the definition at hand.
    fn with<X>(&mut self, d: DefIx, f: impl FnOnce(&mut Self) -> X) -> X {
        let was = self.r.from.replace(d);
        let x = f(self);
        self.r.from = was;
        x
    }

    fn constant(&mut self, n: Node, t: Ix, d: Option<DefIx>) {
        let Some(name) = n.child_by_field_name("name") else { return };
        self.annotations(n);
        let def = self.r.def(Kind::Property, name, n, None, d);
        self.r.f.defs[def as usize].exported = true;
        let me = self.r.ty(T::This(self.r.scope));
        let word = nm(self.r.say(name));
        let v = self.r.var(Var { name: word, def: Some(def), ty: Some(me), init: None, how: How::Plain });
        self.r.member(t, word, What::Var(v), true);
        self.with(def, |j| {
            let args = n.child_by_field_name("arguments");
            let (xs, _) = args.map_or((vec![], 0), |a| j.args(a));
            let e = j.r.ex(E::New(me, xs.clone().into()));
            j.arg_wants(e, &xs);
            if args.is_some() {
                j.r.refer(RefKind::New, name, R::Call(e), Some(xs.len()));
            }
            if let Some(b) = n.child_by_field_name("body") {
                j.anonymous(b, me);
            }
        });
    }

    /// `new Foo() { .. }`: a class of its own.
    fn anonymous(&mut self, body: Node, base: Ix) -> Ix {
        let t = self.r.type_(nm("(anonymous)"), None, Sort::Class);
        self.r.n.types[t as usize].bases.push(base);
        self.r.n.types[t as usize].line = body.start_position().row as u32 + 1;
        let scope = Scope { ty: Some(t), fun: None, head: false, ..self.r.at() };
        self.inside(scope, |j| j.members(body, t, None));
        t
    }

    fn method(&mut self, n: Node, t: Ix, d: Option<DefIx>, in_interface: bool) {
        let Some(name) = n.child_by_field_name("name") else { return };
        let mods = self.mods(n);
        self.annotations(n);
        let body = n.child_by_field_name("body");
        let kind = if mods.is_test { Kind::Test } else { Kind::Method };
        let def = self.r.def(kind, name, n, body, d);
        self.r.f.defs[def as usize].exported = mods.seen;
        let f = self.r.fun(nm(self.r.say(name)), Some(def));
        self.r.member(t, nm(self.r.say(name)), What::Fun(f), mods.is_static);
        if !mods.seen {
            self.r.keep(t);
        }
        // A native method has its body elsewhere.
        self.r.n.funs[f as usize].instead = if mods.is_static { 0 } else { mods.instead };
        self.r.n.funs[f as usize].has_body = body.is_some() || !in_interface && !mods.is_abstract;
        if let (Some(b), Some(t)) = (body, n.child_by_field_name("type"))
            && t.kind() != "void_type"
            && runs_off(b)
        {
            let what = format!("`{}` gives a value, and can get to its end without a return", self.r.say(name));
            self.r.f.miscounts.push((b.end_position().row as u32 + 1, what));
        }
        self.with(def, |j| j.function(n, f, body));
    }

    fn function(&mut self, n: Node, f: Ix, body: Option<Node>) {
        let scope = Scope { fun: Some(f), ..self.r.at() };
        self.inside(scope, |j| {
            j.r_block(|j| {
                j.tparams(n, |j, p| j.r.n.funs[f as usize].tparams = p);
                if let Some(t) = n.child_by_field_name("type") {
                    let t = j.type_(t);
                    let t = j.dims(n, t);
                    j.r.n.funs[f as usize].ret = Some(t);
                }
                if let Some(ps) = n.child_by_field_name("parameters") {
                    j.params(ps, f);
                }
                for c in children(n).into_iter().filter(|c| c.kind() == "throws") {
                    for t in children(c) {
                        j.type_(t);
                    }
                }
                if let Some(v) = n.child_by_field_name("value") {
                    j.expr(v);
                }
                if let Some(b) = body {
                    j.stmt(b);
                }
            })
        });
    }

    fn constructor(&mut self, n: Node, t: Ix, d: Option<DefIx>) {
        let Some(name) = n.child_by_field_name("name") else { return };
        let mods = self.mods(n);
        self.annotations(n);
        let body = n.child_by_field_name("body");
        let def = self.r.def(Kind::Method, name, n, body, d);
        self.r.f.defs[def as usize].exported = mods.seen;
        let word = nm(self.r.say(name));
        if n.kind() == "compact_constructor_declaration" {
            // It takes what the record does, by the same names.
            let parts: Vec<(Name, Ix)> = self.r.n.types[t as usize]
                .members
                .iter()
                .filter_map(|m| if let What::Var(v) = m.what { (!m.is_static).then_some((m.name, v)) } else { None })
                .collect();
            self.with(def, |j| {
                j.r_block(|j| {
                    parts.iter().for_each(|(n, v)| j.r.show(*n, *v));
                    if let Some(b) = body {
                        j.stmt(b);
                    }
                })
            });
            return;
        }
        let f = self.r.fun(word, Some(def));
        (self.r.n.funs[f as usize].is_new, self.r.n.funs[f as usize].has_body) = (true, true);
        self.r.member(t, word, What::Fun(f), false);
        if !mods.seen {
            self.r.keep(t);
        }
        self.with(def, |j| j.function(n, f, body));
        // Newer versions of Java let other things come before `super(..)`, which is not read as such.
        let first = |b: Node| children(b).iter().any(|c| c.kind() == "explicit_constructor_invocation");
        let later = |b: &Node| !first(*b) && ["super(", "this(", "super ("].iter().any(|w| self.r.say(*b).contains(w));
        if body.filter(later).is_some()
            && let Some(scope) = self.r.n.scopes.iter().rposition(|s| s.fun == Some(f))
        {
            let on = self.r.ex(E::Super(scope as u32));
            self.r.ex(E::Call(on, [].into(), [].into()));
        }
    }

    fn params(&mut self, ps: Node, f: Ix) {
        let mut out = vec![];
        for p in children(ps) {
            let i = out.len() as u32;
            let (name, ty) = match p.kind() {
                "formal_parameter" => (p.child_by_field_name("name"), p.child_by_field_name("type")),
                "spread_parameter" => {
                    self.r.n.funs[f as usize].rest = true;
                    let name = child(p, "variable_declarator").and_then(|v| v.child_by_field_name("name"));
                    (name, children(p).into_iter().find(|c| !matches!(c.kind(), "modifiers" | "variable_declarator")))
                }
                "identifier" => (Some(p), None),
                _ => continue,
            };
            self.annotations(p);
            let Some(name) = name else { continue };
            let ty = ty.filter(|t| self.r.say(*t) != "var").map(|t| {
                let t = self.type_(t);
                let t = self.dims(p, t);
                if p.kind() == "spread_parameter" { self.r.ty(T::Array(t)) } else { t }
            });
            let word = nm(self.r.say(name));
            out.push(self.r.declare(Var { name: word, def: None, ty, init: None, how: How::Param(f, i) }));
        }
        let fun = &mut self.r.n.funs[f as usize];
        fun.required = out.len() as u32 - fun.rest as u32;
        fun.params = out;
    }

    fn tparams(&mut self, n: Node, set: impl Fn(&mut Self, Vec<(Name, Option<Ix>)>)) {
        let list = n.child_by_field_name("type_parameters").or_else(|| child(n, "type_parameters"));
        let Some(list) = list else { return };
        let all: Vec<Node> = children(list).into_iter().filter(|c| c.kind() == "type_parameter").collect();
        let mut names: Vec<(Name, Option<Ix>)> = vec![];
        for p in &all {
            let Some(id) = children(*p).into_iter().find(|c| matches!(c.kind(), "type_identifier" | "identifier")) else { continue };
            names.push((nm(self.r.say(id)), None));
        }
        // A bound may name any of them.
        set(self, names.clone());
        for (p, slot) in all.iter().zip(names.iter_mut()) {
            if let Some(b) = child(*p, "type_bound") {
                let ts: Vec<Ix> = children(b).into_iter().map(|t| self.type_(t)).collect();
                slot.1 = if ts.len() > 1 { Some(self.r.ty(T::Both(ts.into()))) } else { ts.first().copied() };
            }
        }
        set(self, names);
    }

    // ── Types ─────────────────────────────────────────────────────────────

    fn type_(&mut self, n: Node) -> Ix {
        self.type_as(n, RefKind::Type)
    }

    fn type_as(&mut self, n: Node, kind: RefKind) -> Ix {
        match n.kind() {
            "type_identifier" | "scoped_type_identifier" | "identifier" | "scoped_identifier" => self.path_as(n, &[], kind),
            "generic_type" => {
                let args: Vec<Ix> = child(n, "type_arguments").map(children).into_iter().flatten().map(|a| self.type_(a)).collect();
                match children(n).into_iter().find(|c| c.kind() != "type_arguments") {
                    Some(c) => self.path_as(c, &args, kind),
                    None => 0,
                }
            }
            "array_type" => {
                let Some(e) = n.child_by_field_name("element") else { return 0 };
                let t = self.type_(e);
                self.dims(n, t)
            }
            "wildcard" => {
                let inner = children(n).into_iter().filter(|c| !matches!(c.kind(), "super" | "marker_annotation" | "annotation")).last();
                inner.map_or(0, |t| self.type_(t))
            }
            "annotated_type" => {
                for c in children(n) {
                    self.annotation(c);
                }
                children(n).into_iter().last().map_or(0, |t| self.type_(t))
            }
            "integral_type" | "floating_point_type" => {
                let p = Lang::Java.number(self.r.say(n)).unwrap_or(P::Char);
                self.r.ty(T::Prim(p))
            }
            "boolean_type" => self.r.ty(T::Prim(P::Bool)),
            "void_type" => self.r.ty(T::Prim(P::Void)),
            _ => 0,
        }
    }

    /// `int x[]`
    fn dims(&mut self, n: Node, mut t: Ix) -> Ix {
        if let Some(d) = n.child_by_field_name("dimensions") {
            for _ in 0..self.r.say(d).matches('[').count() {
                t = self.r.ty(T::Array(t));
            }
        }
        t
    }

    fn path_type(&mut self, n: Node, args: &[Ix]) -> Ix {
        self.path_as(n, args, RefKind::Type)
    }

    /// `a.b.C`: a reference for each part that may be a type.
    fn path_as(&mut self, n: Node, args: &[Ix], kind: RefKind) -> Ix {
        fn segments<'t>(n: Node<'t>, out: &mut Vec<Node<'t>>) {
            match n.kind() {
                "scoped_type_identifier" | "scoped_identifier" | "generic_type" => {
                    children(n).into_iter().filter(|c| c.kind() != "type_arguments").for_each(|c| segments(c, out))
                }
                "type_identifier" | "identifier" => out.push(n),
                _ => {}
            }
        }
        let mut at = vec![];
        segments(n, &mut at);
        let names: Box<[Name]> = at.iter().map(|s| nm(self.r.say(*s))).collect();
        if names.is_empty() {
            return 0;
        }
        if at.len() > 1 {
            self.r.n.full.push(path(self.r.say(n)));
        }
        let t = self.r.ty(T::Path(names, args.into(), self.r.scope));
        for (i, s) in at.iter().enumerate() {
            let last = i + 1 == at.len();
            // Parts in lower case are packages.
            if last || self.r.say(*s).starts_with(|c: char| c.is_uppercase()) {
                self.r.refer(if last { kind } else { RefKind::Type }, *s, R::Ty(t, i as u32 + 1), None);
            }
        }
        t
    }

    // ── Statements ────────────────────────────────────────────────────────

    fn stmt(&mut self, n: Node) {
        match n.kind() {
            "block" | "constructor_body" | "for_statement" | "switch_block_statement_group" | "switch_rule" => {
                self.r_block(|j| children(n).into_iter().for_each(|c| j.stmt(c)))
            }
            "local_variable_declaration" => {
                self.annotations(n);
                let Some(tn) = n.child_by_field_name("type") else { return };
                let ty = (self.r.say(tn) != "var").then(|| self.type_(tn));
                for v in children(n).into_iter().filter(|c| c.kind() == "variable_declarator") {
                    let Some(name) = v.child_by_field_name("name") else { continue };
                    let word = nm(self.r.say(name));
                    let init = v.child_by_field_name("value").map(|x| self.expr(x));
                    let ty = ty.map(|t| self.dims(v, t));
                    if let (Some(e), Some(t)) = (init, ty) {
                        self.wants(e, Wanted::Ty(t));
                    }
                    self.r.declare(Var { name: word, def: None, ty, init, how: How::Plain });
                }
            }
            "enhanced_for_statement" => self.r_block(|j| {
                let over = n.child_by_field_name("value").map(|x| j.expr(x));
                let (Some(name), Some(tn)) = (n.child_by_field_name("name"), n.child_by_field_name("type")) else { return };
                let ty = (j.r.say(tn) != "var").then(|| j.type_(tn));
                let word = nm(j.r.say(name));
                j.r.declare(Var { name: word, def: None, ty, init: over, how: How::Each });
                if let Some(b) = n.child_by_field_name("body") {
                    j.stmt(b);
                }
            }),
            "try_with_resources_statement" => self.r_block(|j| {
                for c in children(n) {
                    if c.kind() != "resource_specification" {
                        j.stmt(c);
                        continue;
                    }
                    for x in children(c) {
                        let Some(name) = x.child_by_field_name("name") else {
                            children(x).into_iter().for_each(|c| _ = j.expr(c));
                            continue;
                        };
                        let ty = x.child_by_field_name("type").filter(|t| j.r.say(*t) != "var").map(|t| j.type_(t));
                        let init = x.child_by_field_name("value").map(|v| j.expr(v));
                        let word = nm(j.r.say(name));
                        j.r.declare(Var { name: word, def: None, ty, init, how: How::Plain });
                    }
                }
            }),
            "catch_clause" => self.r_block(|j| {
                for c in children(n) {
                    if c.kind() == "catch_formal_parameter" {
                        let ts: Vec<Ix> = child(c, "catch_type").map(children).into_iter().flatten().map(|t| j.type_(t)).collect();
                        let each: Vec<Ix> = ts.iter().map(|t| j.r.ex(E::As(*t))).collect();
                        let init = j.r.ex(E::Any(each.into()));
                        if let Some(name) = c.child_by_field_name("name") {
                            let word = nm(j.r.say(name));
                            let ty = if ts.len() == 1 { Some(ts[0]) } else { None };
                            j.r.declare(Var { name: word, def: None, ty, init: Some(init), how: How::Plain });
                        }
                    } else {
                        j.stmt(c);
                    }
                }
            }),
            "explicit_constructor_invocation" => {
                let (xs, _) = n.child_by_field_name("arguments").map_or((vec![], 0), |a| self.args(a));
                let Some(c) = n.child_by_field_name("constructor") else { return };
                let on = if c.kind() == "super" { E::Super(self.r.scope) } else { E::This(self.r.scope) };
                let on = self.r.ex(on);
                let e = self.r.ex(E::Call(on, xs.clone().into(), [].into()));
                self.arg_wants(e, &xs);
                self.r.refer(RefKind::Call, c, R::New(e), Some(xs.len()));
            }
            "return_statement" | "yield_statement" => {
                for x in children(n) {
                    let e = self.expr(x);
                    if let Some(f) = self.r.at().fun.filter(|_| n.kind() == "return_statement") {
                        self.r.n.funs[f as usize].gives.push(e);
                        self.wants(e, Wanted::Ret(f));
                    }
                }
            }
            "class_declaration" | "interface_declaration" | "enum_declaration" | "record_declaration" => {
                if let Some(t) = self.class(n, None)
                    && let Some(f) = self.r.at().fun
                {
                    self.r.n.funs[f as usize].types.push(t);
                }
            }
            // `if (!(x instanceof Foo f)) return;`: `f` is seen after it.
            "if_statement" | "while_statement" => children(n).into_iter().for_each(|c| self.stmt(c)),
            "switch_label" => {
                for c in children(n) {
                    match c.kind() {
                        "pattern" | "type_pattern" | "record_pattern" => self.pattern(c),
                        "identifier" => {
                            // `case RED`: of the enum switched on, or a constant.
                            let on = self.on;
                            let word = nm(self.r.say(c));
                            let e = match (self.r.local(word), on) {
                                (None, Some(o)) => {
                                    let there = self.r.ex(E::Member(o, word));
                                    let here = self.r.ex(E::Name(word, self.r.scope));
                                    self.r.ex(E::Any([there, here].into()))
                                }
                                _ => self.r.ex(E::Name(word, self.r.scope)),
                            };
                            self.r.refer(RefKind::Use, c, R::Ex(e), None);
                        }
                        _ => _ = self.expr(c),
                    }
                }
            }
            "break_statement" | "continue_statement" => {}
            "labeled_statement" => children(n).into_iter().skip(1).for_each(|c| self.stmt(c)),
            k if k.ends_with("_statement") || matches!(k, "finally_clause" | "switch_block" | "resource_specification") => {
                children(n).into_iter().for_each(|c| self.stmt(c))
            }
            _ => drop(self.expr(n)),
        }
    }

    fn pattern(&mut self, n: Node) {
        match n.kind() {
            "type_pattern" | "record_pattern_component" => {
                let cs = children(n);
                let Some(name) = cs.iter().rev().find(|c| c.kind() == "identifier") else {
                    return cs.into_iter().for_each(|c| self.pattern(c));
                };
                let ty = cs.iter().find(|c| c.id() != name.id() && c.kind() != "modifiers").copied();
                let ty = ty.filter(|t| self.r.say(*t) != "var").map(|t| self.type_(t));
                let word = nm(self.r.say(*name));
                self.r.declare(Var { name: word, def: None, ty, init: None, how: How::Plain });
            }
            "record_pattern" => {
                for c in children(n) {
                    if c.kind() == "record_pattern_body" {
                        children(c).into_iter().for_each(|c| self.pattern(c));
                    } else {
                        self.type_(c);
                    }
                }
            }
            "pattern" => children(n).into_iter().for_each(|c| self.pattern(c)),
            _ => {}
        }
    }

    // ── Expressions ───────────────────────────────────────────────────────

    fn args(&mut self, n: Node) -> (Vec<Ix>, usize) {
        let xs: Vec<Ix> = children(n).into_iter().map(|a| self.expr(a)).collect();
        let len = xs.len();
        (xs, len)
    }

    /// Tells functions among the arguments what they are for.
    fn arg_wants(&mut self, call: Ix, xs: &[Ix]) {
        for (i, x) in xs.iter().enumerate() {
            self.wants(*x, Wanted::Arg(call, i as u32));
        }
    }

    fn wants(&mut self, e: Ix, w: Wanted) {
        match self.r.n.exs[e as usize].clone() {
            E::Lambda(f) => self.r.n.funs[f as usize].wanted = Some(w),
            E::Any(xs) => xs.iter().for_each(|x| self.wants(*x, w)),
            E::Handle(..) | E::Call(..) | E::New(..) => self.r.n.aims.push((e, w)),
            _ => {}
        }
    }

    fn word(&mut self, n: Node, kind: RefKind) -> Ix {
        let word = nm(self.r.say(n));
        if let Some(v) = self.r.local(word) {
            return self.r.ex(E::Var(v));
        }
        let e = self.r.ex(E::Name(word, self.r.scope));
        self.r.refer(kind, n, R::Ex(e), None);
        e
    }

    fn expr(&mut self, n: Node) -> Ix {
        match n.kind() {
            "identifier" => self.word(n, RefKind::Use),
            "this" => self.r.ex(E::This(self.r.scope)),
            "super" => self.r.ex(E::Super(self.r.scope)),
            "string_literal" => self.r.ex(E::Prim(P::Str)),
            "character_literal" => self.r.ex(E::Prim(P::Char)),
            "true" | "false" => self.r.ex(E::Prim(P::Bool)),
            "null_literal" => self.r.ex(E::Prim(P::Nil)),
            "decimal_integer_literal" | "hex_integer_literal" | "octal_integer_literal" | "binary_integer_literal" => {
                let long = self.r.say(n).ends_with(['l', 'L']);
                self.r.ex(E::Prim(if long { LONG } else { INT }))
            }
            "decimal_floating_point_literal" | "hex_floating_point_literal" => {
                let float = self.r.say(n).ends_with(['f', 'F']) && !self.r.say(n).starts_with("0x");
                self.r.ex(E::Prim(if float { FLOAT } else { DOUBLE }))
            }
            "parenthesized_expression" => children(n).into_iter().last().map_or(0, |c| self.expr(c)),
            "field_access" => {
                let (Some(o), Some(f)) = (n.child_by_field_name("object"), n.child_by_field_name("field")) else { return 0 };
                if f.kind() == "this" {
                    let t = self.type_of_name(o);
                    return self.r.ex(E::As(t));
                }
                // `Foo.super.bar()`
                if children(n).iter().any(|c| c.kind() == "super") && f.kind() != "super" && o.kind() != "super" {
                    let t = self.type_of_name(o);
                    let on = self.r.ex(E::As(t));
                    return self.member(on, f);
                }
                // `java.util.List.of()`: only what is in lower case can be a package.
                let up = self.r.say(o);
                if self.r.say(f).starts_with(|c: char| c.is_uppercase()) && !up.contains(|c: char| c.is_uppercase() || "()[]\"".contains(c))
                {
                    self.r.n.full.push(path(self.r.say(n)));
                }
                let on = self.expr(o);
                self.member(on, f)
            }
            "method_invocation" => {
                let Some(name) = n.child_by_field_name("name") else { return 0 };
                let targs: Vec<Ix> =
                    n.child_by_field_name("type_arguments").map(children).into_iter().flatten().map(|t| self.type_(t)).collect();
                let word = nm(self.r.say(name));
                let callee = match n.child_by_field_name("object") {
                    Some(o) => {
                        // `Foo.super.bar()`
                        let up = children(n).iter().any(|c| c.kind() == "super") && o.kind() != "super";
                        let on = if up {
                            let t = self.type_of_name(o);
                            self.r.ex(E::As(t))
                        } else {
                            self.expr(o)
                        };
                        self.r.ex(E::Member(on, word))
                    }
                    None => self.r.ex(E::Name(word, self.r.scope)),
                };
                let (xs, _) = n.child_by_field_name("arguments").map_or((vec![], 0), |a| self.args(a));
                let e = self.r.ex(E::Call(callee, xs.clone().into(), targs.into()));
                self.arg_wants(e, &xs);
                self.r.refer(RefKind::Call, name, R::Call(e), Some(xs.len()));
                e
            }
            "object_creation_expression" => {
                let Some(tn) = n.child_by_field_name("type") else { return 0 };
                // `outer.new Inner()`
                let mut outer = None;
                for c in children(n).into_iter().take_while(|c| c.id() != tn.id()) {
                    if !matches!(c.kind(), "type_arguments" | "marker_annotation" | "annotation") {
                        outer = Some(self.expr(c));
                    }
                }
                let before = self.r.f.refs.len();
                let t = self.type_as(tn, RefKind::New);
                if let Some(o) = outer
                    && let T::Path(path, ..) = &self.r.n.tys[t as usize]
                    && let [name] = path[..]
                {
                    self.r.n.tys[t as usize] = T::Inside(o, name);
                }
                let (xs, _) = n.child_by_field_name("arguments").map_or((vec![], 0), |a| self.args(a));
                let e = self.r.ex(E::New(t, xs.clone().into()));
                self.arg_wants(e, &xs);
                // The reference to the type is the call.
                if let Some(at) = (before..self.r.f.refs.len()).find(|i| self.r.f.refs[*i].kind == RefKind::New)
                    && let Target::Nom(i, _) = self.r.f.refs[at].target
                    && matches!(self.r.n.refs[i as usize], R::Ty(x, _) if x == t)
                {
                    self.r.n.refs[i as usize] = R::New(e);
                    self.r.f.refs[at].argc = Some(xs.len().min(255) as u8);
                }
                match child(n, "class_body") {
                    Some(b) => {
                        let made = self.anonymous(b, t);
                        self.r.ex(E::Made(made))
                    }
                    None => e,
                }
            }
            "array_access" => {
                let (Some(a), Some(i)) = (n.child_by_field_name("array"), n.child_by_field_name("index")) else { return 0 };
                let a = self.expr(a);
                self.expr(i);
                self.r.ex(E::At(a))
            }
            "array_creation_expression" => {
                let Some(t) = n.child_by_field_name("type") else { return 0 };
                let mut t = self.type_(t);
                for c in children(n) {
                    match c.kind() {
                        "dimensions" => (0..self.r.say(c).matches('[').count()).for_each(|_| t = self.r.ty(T::Array(t))),
                        "dimensions_expr" => {
                            children(c).into_iter().for_each(|x| _ = self.expr(x));
                            t = self.r.ty(T::Array(t));
                        }
                        "array_initializer" => _ = self.expr(c),
                        _ => {}
                    }
                }
                self.r.ex(E::As(t))
            }
            "array_initializer" | "element_value_array_initializer" => {
                let xs: Vec<Ix> = children(n).into_iter().map(|c| self.expr(c)).collect();
                let first = xs.first().copied().unwrap_or(0);
                self.r.ex(E::Array(first))
            }
            "cast_expression" => {
                // `(LIMIT) + 1` parses as `+1` made a `LIMIT`, but only a primitive takes a sign.
                if let (Some(l), Some(r)) = (n.child_by_field_name("type"), n.child_by_field_name("value"))
                    && matches!(l.kind(), "type_identifier" | "scoped_type_identifier")
                    && r.kind() == "unary_expression"
                    && self.r.say(r).starts_with(['+', '-'])
                {
                    let (l, r) = (self.value(l), self.expr(r));
                    return self.r.ex(E::Sum(l, r));
                }
                let t = n.child_by_field_name("type").map_or(0, |t| self.type_(t));
                if let Some(v) = n.child_by_field_name("value") {
                    let e = self.expr(v);
                    self.wants(e, Wanted::Ty(t));
                }
                self.r.ex(E::As(t))
            }
            "ternary_expression" => {
                if let Some(c) = n.child_by_field_name("condition") {
                    self.expr(c);
                }
                let xs: Vec<Ix> =
                    ["consequence", "alternative"].iter().filter_map(|f| n.child_by_field_name(f)).map(|c| self.expr(c)).collect();
                self.r.ex(E::Any(xs.into()))
            }
            "assignment_expression" => {
                let l = n.child_by_field_name("left").map_or(0, |c| self.expr(c));
                if let Some(c) = n.child_by_field_name("right") {
                    let e = self.expr(c);
                    // `this.f = x -> ..`: what the field takes says what `x` is.
                    if let Some(t) = self.declared(l) {
                        self.wants(e, Wanted::Ty(t));
                    }
                }
                l
            }
            "update_expression" | "unary_expression" => {
                let xs: Vec<Ix> = children(n).into_iter().map(|c| self.expr(c)).collect();
                let x = xs.first().copied().unwrap_or(0);
                match n.kind() {
                    _ if self.r.say(n).starts_with('!') => self.r.ex(E::Prim(P::Bool)),
                    "unary_expression" => self.r.ex(E::Sum(x, x)),
                    _ => x,
                }
            }
            "binary_expression" => {
                let l = n.child_by_field_name("left").map_or(0, |c| self.expr(c));
                let r = n.child_by_field_name("right").map_or(0, |c| self.expr(c));
                let op = n.child_by_field_name("operator").map_or("", |o| self.r.say(o));
                match op {
                    "==" | "!=" | "<" | ">" | "<=" | ">=" | "&&" | "||" => self.r.ex(E::Prim(P::Bool)),
                    "<<" | ">>" | ">>>" => self.r.ex(E::Sum(l, l)),
                    "+" if self.is_text(l) || self.is_text(r) => self.r.ex(E::Prim(P::Str)),
                    _ => self.r.ex(E::Sum(l, r)),
                }
            }
            "instanceof_expression" => {
                if let Some(l) = n.child_by_field_name("left") {
                    self.expr(l);
                }
                if let Some(p) = n.child_by_field_name("pattern") {
                    self.pattern(p);
                } else if let Some(t) = n.child_by_field_name("right") {
                    let ty = self.type_(t);
                    if let Some(name) = n.child_by_field_name("name") {
                        let word = nm(self.r.say(name));
                        self.r.declare(Var { name: word, def: None, ty: Some(ty), init: None, how: How::Plain });
                    }
                }
                self.r.ex(E::Prim(P::Bool))
            }
            "lambda_expression" => {
                let f = self.r.fun(nm("(lambda)"), None);
                self.r.n.funs[f as usize].line = n.start_position().row as u32 + 1;
                let scope = Scope { fun: Some(f), ..self.r.at() };
                self.inside(scope, |j| {
                    j.r_block(|j| {
                        if let Some(ps) = n.child_by_field_name("parameters") {
                            if ps.kind() == "identifier" {
                                let word = nm(j.r.say(ps));
                                let v = j.r.declare(Var { name: word, def: None, ty: None, init: None, how: How::Param(f, 0) });
                                j.r.n.funs[f as usize].params = vec![v];
                                j.r.n.funs[f as usize].required = 1;
                            } else {
                                j.params(ps, f);
                            }
                        }
                        let Some(b) = n.child_by_field_name("body") else { return };
                        if b.kind() == "block" {
                            j.r.n.funs[f as usize].has_body = true;
                            j.r.n.funs[f as usize].throws = leaves(b) && !has(b, "return_statement");
                            j.stmt(b);
                        } else {
                            let e = j.expr(b);
                            j.r.n.funs[f as usize].does = matches!(
                                b.kind(),
                                "method_invocation" | "object_creation_expression" | "assignment_expression" | "update_expression"
                            );
                            j.r.n.funs[f as usize].gives.push(e);
                            j.wants(e, Wanted::Ret(f));
                        }
                    })
                });
                self.r.ex(E::Lambda(f))
            }
            "method_reference" => {
                let cs = children(n);
                let Some(first) = cs.first() else { return 0 };
                let is_type = first.kind().contains("type") || first.kind() == "generic_type";
                let on = if is_type {
                    let t = self.type_(*first);
                    self.r.ex(E::Type(t))
                } else {
                    self.expr(*first)
                };
                match cs.last().filter(|l| l.kind() == "identifier" && l.id() != first.id()) {
                    Some(name) => {
                        let e = self.r.ex(E::Handle(on, nm(self.r.say(*name))));
                        self.r.refer(RefKind::Use, *name, R::Ex(e), None);
                        e
                    }
                    // `Foo::new`
                    None => self.r.ex(E::Maker(on)),
                }
            }
            "class_literal" => {
                let t = children(n).into_iter().next().map_or(0, |t| self.type_of_name(t));
                let t = self.r.ty(T::Path([nm("java"), nm("lang"), nm("Class")].into(), [t].into(), self.r.scope));
                self.r.ex(E::As(t))
            }
            "switch_expression" => {
                let on = n.child_by_field_name("condition").map_or(0, |c| self.expr(c));
                let mut gives = vec![];
                if let Some(b) = n.child_by_field_name("body") {
                    let was = self.on.replace(on);
                    for c in children(b) {
                        self.r_block(|j| {
                            for x in children(c) {
                                if c.kind() == "switch_rule" && x.kind() == "expression_statement" {
                                    let e = children(x).into_iter().next().map_or(0, |x| j.expr(x));
                                    gives.push(e);
                                } else {
                                    j.stmt(x);
                                }
                            }
                        });
                    }
                    self.on = was;
                }
                self.r.ex(E::Any(gives.into()))
            }
            "marker_annotation" | "annotation" => {
                self.annotation(n);
                0
            }
            "type_identifier" | "scoped_type_identifier" | "generic_type" | "array_type" => {
                let t = self.type_(n);
                self.r.ex(E::Type(t))
            }
            "template_expression" => {
                children(n).into_iter().for_each(|c| _ = self.expr(c));
                0
            }
            k if k.ends_with("_statement") || matches!(k, "block" | "class_declaration") => {
                self.stmt(n);
                0
            }
            _ => {
                children(n).into_iter().for_each(|c| _ = self.expr(c));
                0
            }
        }
    }

    fn member(&mut self, on: Ix, name: Node) -> Ix {
        let e = self.r.ex(E::Member(on, nm(self.r.say(name))));
        self.r.refer(RefKind::Use, name, R::Ex(e), None);
        e
    }

    /// `Foo` or `a.Foo` read as an expression, where a type stands.
    fn type_of_name(&mut self, n: Node) -> Ix {
        if n.kind() != "field_access" {
            return self.type_(n);
        }
        let mut at = vec![];
        let (whole, mut n) = (n, n);
        while let (Some(o), Some(f)) = (n.child_by_field_name("object"), n.child_by_field_name("field")) {
            at.push(f);
            n = o;
        }
        at.push(n);
        at.reverse();
        self.r.n.full.push(path(self.r.say(whole)));
        let names: Box<[Name]> = at.iter().map(|s| nm(self.r.say(*s))).collect();
        let t = self.r.ty(T::Path(names, [].into(), self.r.scope));
        self.r.refer(RefKind::Type, at[at.len() - 1], R::Ty(t, at.len() as u32), None);
        t
    }

    /// What was taken for a type and is a value.
    fn value(&mut self, n: Node) -> Ix {
        match children(n)[..] {
            [on, name] if n.kind() == "scoped_type_identifier" => {
                let on = self.value(on);
                self.member(on, name)
            }
            _ => self.word(n, RefKind::Use),
        }
    }

    /// The declared type of what is assigned to, as far as this file says it.
    fn declared(&self, e: Ix) -> Option<Ix> {
        let field = |n: Name| {
            let t = self.r.at().ty?;
            self.r.n.types[t as usize].members.iter().find_map(|m| match m.what {
                What::Var(v) if m.name == n => self.r.n.vars[v as usize].ty,
                _ => None,
            })
        };
        match self.r.n.exs[e as usize] {
            E::Var(v) => self.r.n.vars[v as usize].ty,
            E::Name(n, _) => field(n),
            E::Member(o, n) if matches!(self.r.n.exs[o as usize], E::This(_)) => field(n),
            _ => None,
        }
    }

    fn is_text(&self, e: Ix) -> bool {
        matches!(self.r.n.exs[e as usize], E::Prim(P::Str))
    }
}

/// Is there one of these in the statement, whatever functions and classes it holds?
fn has(n: Node, kind: &str) -> bool {
    n.kind() == kind || !matches!(n.kind(), "lambda_expression" | "class_body") && children(n).into_iter().any(|c| has(c, kind))
}

/// Does what follows this statement never run: does it always throw, return or go on for ever?
fn leaves(n: Node) -> bool {
    let part = |f: &str| n.child_by_field_name(f);
    match n.kind() {
        "throw_statement" | "return_statement" => true,
        "block" | "switch_block_statement_group" => children(n).last().is_some_and(|l| leaves(*l)),
        "if_statement" => part("consequence").is_some_and(leaves) && part("alternative").is_some_and(leaves),
        "while_statement" | "do_statement" => {
            part("condition").is_some_and(|c| children(c).iter().any(|c| c.kind() == "true")) && !has(n, "break_statement")
        }
        "for_statement" => part("condition").is_none() && !has(n, "break_statement"),
        "synchronized_statement" | "labeled_statement" => children(n).last().is_some_and(|l| leaves(*l)),
        "expression_statement" => children(n).first().is_some_and(|e| e.kind() == "switch_expression" && leaves(*e)),
        "switch_expression" | "switch_statement" => {
            let Some(b) = part("body") else { return false };
            let ways = children(b);
            let any =
                |c: &Node| children(*c).iter().any(|l| l.kind() == "switch_label" && l.child(0).is_some_and(|w| w.kind() == "default"));
            // One group of statements runs on into the next.
            let all = match ways.first().map(|w| w.kind()) {
                Some("switch_rule") => ways.iter().all(|w| children(*w).last().is_some_and(|l| leaves(*l))),
                _ => ways.last().is_some_and(|w| leaves(*w)),
            };
            all && ways.iter().any(any) && !has(b, "break_statement")
        }
        "try_statement" | "try_with_resources_statement" => {
            let cs = children(n);
            let last = cs.iter().find(|c| c.kind() == "finally_clause").and_then(|c| children(*c).last().copied());
            last.is_some_and(leaves)
                || part("body").is_some_and(leaves)
                    && cs.iter().filter(|c| c.kind() == "catch_clause").all(|c| c.child_by_field_name("body").is_some_and(leaves))
        }
        _ => false,
    }
}

/// Can what follows this statement surely run, by the rules of Java's specification (14.22)?
/// Where a constant decides that is not said here, no.
fn runs_off(n: Node) -> bool {
    let part = |f: &str| n.child_by_field_name(f);
    let body = || part("body").is_some_and(runs_off);
    let here = std::slice::from_ref(&n);
    match n.kind() {
        "throw_statement" | "return_statement" | "break_statement" | "continue_statement" | "yield_statement" | "ERROR" => false,
        "block" | "switch_block_statement_group" => {
            let last = children(n).into_iter().rfind(|c| !matches!(c.kind(), "line_comment" | "block_comment" | "switch_label"));
            last.is_none_or(runs_off)
        }
        "if_statement" => part("alternative").is_none_or(runs_off) || part("consequence").is_some_and(runs_off),
        "while_statement" => part("condition").is_some_and(varies) || jumps(here, "break_statement", true),
        "for_statement" => part("condition").is_some_and(varies) || jumps(here, "break_statement", true),
        "do_statement" => {
            jumps(here, "break_statement", true)
                || part("condition").is_some_and(varies) && (body() || jumps(here, "continue_statement", true))
        }
        "synchronized_statement" => body(),
        "labeled_statement" => children(n).last().is_some_and(|s| runs_off(*s)),
        "expression_statement" => children(n).first().is_none_or(|e| e.kind() != "switch_expression" || runs_off(*e)),
        "switch_expression" | "switch_statement" => {
            let Some(b) = part("body") else { return false };
            let ways = children(b);
            let ways: Vec<Node> = ways.into_iter().filter(|c| c.kind().starts_with("switch_")).collect();
            let labels: Vec<Node> = ways.iter().flat_map(|w| children(*w)).filter(|l| l.kind() == "switch_label").collect();
            // `case Circle c` has to cover every case there is.
            if labels.iter().any(|l| children(*l).iter().any(|c| c.kind().contains("pattern") || c.kind() == "null_literal")) {
                return false;
            }
            let rest = labels.iter().any(|l| l.child(0).is_some_and(|w| w.kind() == "default"));
            let ends = match ways.first().map(|w| w.kind()) {
                Some("switch_rule") => ways.iter().any(|w| children(*w).last().is_some_and(|l| runs_off(*l))),
                _ => ways.last().is_none_or(|w| runs_off(*w)),
            };
            !rest || ends || jumps(&ways, "break_statement", false)
        }
        "try_statement" | "try_with_resources_statement" => {
            let cs = children(n);
            let last = cs.iter().find(|c| c.kind() == "finally_clause").and_then(|c| children(*c).last().copied());
            let caught = cs.iter().filter(|c| c.kind() == "catch_clause").any(|c| c.child_by_field_name("body").is_some_and(runs_off));
            last.is_none_or(runs_off) && (body() || caught)
        }
        _ => true,
    }
}

/// Is this condition surely no constant? `true`, `1 < 2` and `DEBUG` may be.
fn varies(n: Node) -> bool {
    match n.kind() {
        "method_invocation" | "null_literal" | "assignment_expression" | "update_expression" | "instanceof_expression" | "array_access" => {
            true
        }
        "identifier" | "field_access" => false,
        // Nobody goes on for ever by comparing two constants that have names.
        "binary_expression" if n.child(1).is_some_and(|o| matches!(o.kind(), "<" | ">" | "<=" | ">=" | "==" | "!=")) => {
            has(n, "identifier")
        }
        _ => children(n).into_iter().any(varies),
    }
}

/// Does a `break` or `continue` in these end the loop or switch around them? `at_loop`:
/// they are that loop.
fn jumps(ns: &[Node], kind: &str, at_loop: bool) -> bool {
    ns.iter().any(|n| {
        let k = n.kind();
        if k == kind {
            // One that names a label may mean another statement.
            return children(*n).is_empty();
        }
        if matches!(k, "lambda_expression" | "class_body") {
            return false;
        }
        let holds = matches!(k, "while_statement" | "for_statement" | "enhanced_for_statement" | "do_statement")
            || kind == "break_statement" && matches!(k, "switch_expression" | "switch_statement");
        if holds && !at_loop {
            return false;
        }
        jumps(&children(*n), kind, false)
    })
}

/// `a . b` as `a.b`.
fn path(s: &str) -> Str {
    s.split_whitespace().collect::<String>().into()
}
