//! C# source text -> the model of class-based languages.
//!
//! A generic type goes by its name and how many type parameters it has, `List`1`, as
//! in compiled code: `Task` and `Task<T>` are two types.

use super::*;
use crate::facts::name as nm;
use std::borrow::Cow;

pub fn read(path: &str, text: &str) -> FileFacts {
    let shown = shown(text);
    let mut c = CSharp { r: Reader::new(Lang::CSharp, &shown), on: 0, library: path.starts_with("library/"), has_field: false };
    let Some(tree) = parse(tree_sitter_c_sharp::LANGUAGE.into(), &shown) else {
        c.r.f.panicked = true;
        return c.r.done();
    };
    c.has_field = [" field;", " field =", " field,"].iter().any(|w| shown.contains(w));
    c.r.survey(tree.root_node(), |k| matches!(k, "comment" | "documentation_comment"));
    c.r.n.dim = dim(text);
    c.r.n.broken = tree.root_node().has_error();
    c.file(tree.root_node(), text.lines().any(|l| l.starts_with("#:")));
    c.r.n.aims.sort_unstable_by_key(|a| a.0);
    c.r.n.values.sort_unstable();
    c.r.done()
}

/// Before a path that is said from the root, whatever is around.
pub const ROOT: &str = "global::";

/// `[a, b]`: what it is made into depends on where it goes.
pub const LIST: &str = "[]";

const INT: u8 = 4;
const DOUBLE: u8 = 11;

/// Types the build of a usual project writes.
pub fn supplies(n: &str) -> bool {
    matches!(n, "Program" | "Resources" | "Resource" | "Strings" | "SR" | "ThisAssembly" | "GitVersionInformation" | "Startup" | "App")
}

/// Is a symbol of `#if` set in the build that counts: the newest .NET, for any system?
fn is_set(s: &str) -> bool {
    const OTHERS: [&str; 25] = [
        "NETFRAMEWORK",
        "NETSTANDARD",
        "NETFX",
        "NET1",
        "NET2",
        "NET3",
        "NET4",
        "UNITY",
        "MONO",
        "SILVERLIGHT",
        "WINDOWS_PHONE",
        "PORTABLE",
        "XAMARIN",
        "__",
        "UAP",
        "WINDOWS_UWP",
        "DNXCORE",
        "ASPNET50",
        "DNX",
        "WINDOWS_APP",
        "WP",
        "PocketPC",
        "NETCF",
        // What is left out only where something is missing.
        "NO_",
        "false",
    ];
    !OTHERS.iter().any(|o| s.starts_with(o)) || s.starts_with("NET10")
}

/// Is the condition of an `#if` met?
fn holds(cond: &str) -> bool {
    struct At<'c>(Vec<&'c str>, usize);
    fn one(a: &mut At) -> bool {
        a.1 += 1;
        match a.0.get(a.1 - 1).copied().unwrap_or("false") {
            "!" => !one(a),
            "(" => {
                let b = any(a);
                a.1 += 1;
                b
            }
            w => is_set(w),
        }
    }
    fn same(a: &mut At) -> bool {
        let mut b = one(a);
        while let Some(op @ ("==" | "!=")) = a.0.get(a.1).copied() {
            a.1 += 1;
            b = (one(a) == b) == (op == "==");
        }
        b
    }
    fn all(a: &mut At) -> bool {
        let mut b = same(a);
        while a.0.get(a.1) == Some(&"&&") {
            a.1 += 1;
            b &= same(a);
        }
        b
    }
    fn any(a: &mut At) -> bool {
        let mut b = all(a);
        while a.0.get(a.1) == Some(&"||") {
            a.1 += 1;
            b |= all(a);
        }
        b
    }
    let cond = cond.split("//").next().unwrap_or(cond);
    let (mut parts, mut i) = (vec![], 0);
    let b = cond.as_bytes();
    while i < b.len() {
        let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80;
        let from = i;
        i += 1;
        if word(b[from]) {
            while i < b.len() && word(b[i]) {
                i += 1;
            }
        } else if i < b.len() && (b[i] == b'=' || b[from] == b[i] && matches!(b[from], b'&' | b'|')) {
            i += 1;
        }
        parts.push(cond.get(from..i).unwrap_or("").trim());
    }
    parts.retain(|p| !p.is_empty());
    any(&mut At(parts, 0))
}

/// What follows the `#` that a line starts with.
fn hash(l: &str) -> Option<&str> {
    l.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}').strip_prefix('#')
}

/// The lines around which an `#if` asks for something only the project can say.
fn dim(text: &str) -> Vec<(u32, u32, Name, bool)> {
    const PLAIN: [&str; 8] = ["NET", "DEBUG", "TRACE", "RELEASE", "true", "false", "__", "WINDOWS"];
    let (mut out, mut around): (Vec<(u32, u32, Name, bool)>, Vec<Vec<usize>>) = Default::default();
    let mut here: Vec<&str> = vec![];
    for (i, l) in text.lines().enumerate().filter_map(|(i, l)| Some((i, hash(l)?))) {
        let rest = l.trim();
        let (w, cond) = rest.split_at(rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len()));
        match w {
            "define" => here.push(cond.trim()),
            "if" | "elif" => {
                let words =
                    cond.split("//").next().unwrap_or("").split(|c: char| !c.is_alphanumeric() && c != '_').filter(|w| !w.is_empty());
                let words = words.filter(|w| !here.contains(w) && !(is_set(w) && PLAIN.iter().any(|p| w.starts_with(p))));
                if w == "if" {
                    around.push(vec![]);
                }
                for w in words {
                    around.last_mut().into_iter().for_each(|a| a.push(out.len()));
                    out.push((i as u32 + 1, u32::MAX, nm(w), is_set(w)));
                }
            }
            "endif" => around.pop().into_iter().flatten().for_each(|k| out[k].1 = i as u32 + 1),
            _ => {}
        }
    }
    out
}

/// The text with only one branch of each `#if`, everything where it was.
fn shown(text: &str) -> Cow<'_, str> {
    // The grammar takes no `_` there. What it is called does not matter.
    if text.contains("from _ in ") {
        return Cow::Owned(branches(&text.replace("from _ in ", "from Z in ")).into_owned());
    }
    branches(text)
}

fn branches(text: &str) -> Cow<'_, str> {
    if !text.lines().any(|l| hash(l).is_some()) {
        return Cow::Borrowed(text);
    }
    let mut out = Vec::with_capacity(text.len());
    // Of each `#if` around: is this branch read, and was one of its branches?
    let mut around: Vec<(bool, bool)> = vec![];
    for l in text.split_inclusive('\n') {
        let mut hide = !around.iter().all(|a| a.0);
        if let Some(rest) = hash(l) {
            let rest = rest.trim();
            // `#:package Foo`, `#!/usr/bin/env dotnet`: a program of one file.
            hide |= rest.starts_with([':', '!']);
            let (w, cond) = rest.split_at(rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len()));
            match w {
                "if" => {
                    let b = holds(cond);
                    around.push((b, b));
                    hide = true;
                }
                "elif" | "else" => {
                    if let Some(a) = around.last_mut() {
                        let b = !a.1 && (w == "else" || holds(cond));
                        *a = (b, a.1 || b);
                    }
                    hide = true;
                }
                "endif" => {
                    around.pop();
                    hide = true;
                }
                "pragma" | "region" | "endregion" | "nullable" | "line" | "warning" | "error" | "define" | "undef" => hide = true,
                _ => {}
            }
        }
        match hide {
            true => out.extend(l.bytes().map(|b| if matches!(b, b'\n' | b'\r') { b } else { b' ' })),
            false => out.extend(l.bytes()),
        }
    }
    String::from_utf8(out).map_or(Cow::Borrowed(text), Cow::Owned)
}

struct CSharp<'s> {
    r: Reader<'s>,
    /// The value before a `?.`, inside what follows it.
    on: Ix,
    /// Written down for the library: types are only known in part unless marked.
    library: bool,
    /// Something here is called `field`.
    has_field: bool,
}

/// Attributes that no tool writes members for.
const QUIET: [&str; 57] = [
    "Serializable",
    "DebuggerDisplay",
    "DebuggerNonUserCode",
    "DebuggerStepThrough",
    "DebuggerTypeProxy",
    "Obsolete",
    "ExcludeFromCodeCoverage",
    "SuppressMessage",
    "EditorBrowsable",
    "Browsable",
    "StructLayout",
    "Flags",
    "AttributeUsage",
    "DataContract",
    "CompilerGenerated",
    "GeneratedCode",
    "UnconditionalSuppressMessage",
    "RequiresUnreferencedCode",
    "RequiresDynamicCode",
    "CLSCompliant",
    "ComVisible",
    "Guid",
    "DefaultMember",
    "TestFixture",
    "TestClass",
    "Collection",
    "CollectionDefinition",
    "Trait",
    "Category",
    "Parallelizable",
    "ApiController",
    "Route",
    "Authorize",
    "SecuritySafeCritical",
    "SecurityCritical",
    "DesignerCategory",
    "Description",
    "Table",
    "MemoryDiagnoser",
    "Config",
    "MethodImpl",
    "Pure",
    "Conditional",
    "Benchmark",
    "GlobalSetup",
    "GlobalCleanup",
    "OnError",
    "OnDeserialized",
    "OnSerialized",
    "HttpGet",
    "HttpPost",
    "HttpPut",
    "HttpDelete",
    "SetUp",
    "TearDown",
    "ItemNotNull",
    "CanBeNull",
];

const TESTS: [&str; 16] = [
    "Fact",
    "Theory",
    "Test",
    "TestCase",
    "TestCaseSource",
    "TestMethod",
    "DataTestMethod",
    "SkippableFact",
    "SkippableTheory",
    "Property",
    "ConditionalFact",
    "ConditionalTheory",
    "StaFact",
    "WpfFact",
    "RetryFact",
    "Arguments",
];

#[derive(Default)]
struct Mods {
    is_static: bool,
    is_abstract: bool,
    is_partial: bool,
    is_async: bool,
    is_extern: bool,
    is_override: bool,
    is_new: bool,
    is_test: bool,
    /// Tools may write members for it.
    written: bool,
    whole: bool,
    /// Said to be for others.
    seen: bool,
    /// Said not to be.
    private: bool,
    /// Only for types based on its own, unless `shared` with all of the unit.
    kept: bool,
    shared: bool,
    public: bool,
}

/// The children that say something, `this` and `base` among them.
fn kids<'t>(n: Node<'t>) -> Vec<Node<'t>> {
    let mut c = n.walk();
    n.children(&mut c).filter(|c| !c.is_extra() && (c.is_named() || matches!(c.kind(), "this" | "base"))).collect()
}

fn has(n: Node, token: &str) -> bool {
    let mut c = n.walk();
    n.children(&mut c).any(|c| c.kind() == token)
}

fn field<'t>(n: Node<'t>, f: &str) -> Option<Node<'t>> {
    n.child_by_field_name(f)
}

fn is_type(k: &str) -> bool {
    matches!(
        k,
        "class_declaration"
            | "struct_declaration"
            | "record_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "delegate_declaration"
            | "union_declaration"
    )
}

/// `a` of `a::B`, unless it is `global`.
fn alias<'t>(c: &CSharp, n: Node<'t>) -> Option<Node<'t>> {
    field(n, "alias").filter(|a| c.r.say(*a) != "global")
}

impl<'s> CSharp<'s> {
    fn word_of(&self, n: Node) -> Name {
        nm(self.r.say(n).trim_start_matches('@'))
    }

    fn file(&mut self, root: Node, alone: bool) {
        self.usings(root, 0);
        if alone {
            // What its packages bring is not known.
            self.r.n.spaces[0].imports.push(Import { path: "?".into(), name: None, members: true });
        }
        let globals: Vec<Node> = children(root).into_iter().filter(|c| c.kind() == "global_statement").collect();
        self.space(root, 0);
        if globals.is_empty() {
            return;
        }
        let text = self.r.ty(T::Prim(P::Str));
        let args = self.r.ty(T::Array(text));
        self.r.declare(Var { name: nm("args"), def: None, ty: Some(args), init: None, how: How::Plain });
        let all: Vec<Node> = globals.into_iter().flat_map(kids).collect();
        self.statements(all);
    }

    fn usings(&mut self, n: Node, at: Ix) {
        for u in children(n).into_iter().filter(|c| c.kind() == "using_directive") {
            let named = field(u, "name");
            let Some(what) = kids(u).into_iter().rfind(|c| Some(c.id()) != named.map(|n| n.id())) else { continue };
            let (members, common) = (has(u, "static"), has(u, "global"));
            let im = match named {
                Some(name) => {
                    let t = self.type_(what);
                    let name = self.word_of(name);
                    self.r.n.aliases.push((at, name, t));
                    Import { path: self.path(what), name: Some(name), members: false }
                }
                None => {
                    if members {
                        self.type_(what);
                    }
                    let mut path = self.path(what);
                    if self.r.say(what).starts_with("global::") {
                        path = format!("{ROOT}{path}").into();
                    }
                    Import { path, name: None, members }
                }
            };
            if common {
                self.r.n.common.push(im.clone());
            }
            self.r.n.spaces[at as usize].imports.push(im);
            if named.is_none() && !members {
                let last = field(what, "name").unwrap_or(what);
                let i = self.r.n.spaces[at as usize].imports.len() as u32 - 1;
                self.r.refer(RefKind::Import, last, R::Import(at, i), None);
            }
        }
    }

    /// `global::A.B<C>` as `A.B`1`.
    fn path(&self, n: Node) -> Str {
        fn go(c: &CSharp, n: Node, out: &mut String) {
            match n.kind() {
                "qualified_name" => {
                    field(n, "qualifier").into_iter().for_each(|q| go(c, q, out));
                    field(n, "name").into_iter().for_each(|q| go(c, q, out));
                }
                "alias_qualified_name" => {
                    alias(c, n).into_iter().for_each(|q| go(c, q, out));
                    field(n, "name").into_iter().for_each(|q| go(c, q, out));
                }
                "identifier" | "generic_name" => {
                    if !out.is_empty() {
                        out.push('.');
                    }
                    out.push_str(&c.full(n));
                }
                _ => {}
            }
        }
        let mut out = String::new();
        go(self, n, &mut out);
        out.into()
    }

    /// `List<int>` as `List`1`.
    fn full(&self, n: Node) -> Cow<'s, str> {
        if n.kind() != "generic_name" {
            return Cow::Borrowed(self.r.say(n).trim_start_matches('@'));
        }
        let name = child(n, "identifier").map_or("", |i| self.r.say(i).trim_start_matches('@'));
        let count = child(n, "type_argument_list")
            .map_or(0, |a| children(a).len().max(self.r.say(a).matches(',').count() * children(a).is_empty() as usize + 1));
        Cow::Owned(format!("{name}`{count}"))
    }

    /// The types of a file or a `namespace`.
    fn space(&mut self, n: Node, at: Ix) {
        for c in children(n) {
            match c.kind() {
                "namespace_declaration" | "file_scoped_namespace_declaration" => {
                    let Some(name) = field(c, "name") else { continue };
                    let up = self.r.n.spaces[at as usize].path.clone();
                    let path = self.path(name);
                    let path: Str = if up.is_empty() { path } else { format!("{up}.{path}").into() };
                    self.r.n.spaces.push(Space { path, up: Some(at), ..Default::default() });
                    let inner = self.r.n.spaces.len() as u32 - 1;
                    let body = field(c, "body").unwrap_or(c);
                    self.inside(Scope { space: inner, ty: None, fun: None, head: false }, |c| {
                        c.usings(body, inner);
                        c.space(body, inner);
                    });
                }
                "global_attribute" => children(c).into_iter().for_each(|a| self.attribute(a)),
                _ => {
                    if let Some((t, _)) = self.class(c, None) {
                        self.r.n.spaces[at as usize].types.push(t);
                    }
                }
            }
        }
    }

    fn inside<X>(&mut self, s: Scope, f: impl FnOnce(&mut Self) -> X) -> X {
        self.r.n.scopes.push(s);
        let was = std::mem::replace(&mut self.r.scope, self.r.n.scopes.len() as u32 - 1);
        let x = f(self);
        self.r.scope = was;
        x
    }

    fn with<X>(&mut self, d: DefIx, f: impl FnOnce(&mut Self) -> X) -> X {
        let was = self.r.from.replace(d);
        let x = f(self);
        self.r.from = was;
        x
    }

    fn block<X>(&mut self, f: impl FnOnce(&mut Self) -> X) -> X {
        self.r.blocks.push(vec![]);
        let x = f(self);
        self.r.blocks.pop();
        x
    }

    /// Does `f` and forgets what it referred to: it was read before.
    fn again<X>(&mut self, f: impl FnOnce(&mut Self) -> X) -> X {
        let (a, b) = (self.r.f.refs.len(), self.r.n.refs.len());
        let x = f(self);
        self.r.f.refs.truncate(a);
        self.r.n.refs.truncate(b);
        x
    }

    fn mods(&mut self, n: Node) -> Mods {
        let mut m = Mods::default();
        for c in children(n) {
            match c.kind() {
                "modifier" => match self.r.say(c) {
                    "static" | "const" => m.is_static = true,
                    "abstract" => m.is_abstract = true,
                    "partial" => m.is_partial = true,
                    "async" => m.is_async = true,
                    "extern" => m.is_extern = true,
                    "override" => m.is_override = true,
                    "new" => m.is_new = true,
                    "protected" => (m.seen, m.kept) = (true, !m.shared),
                    w @ ("public" | "internal") => (m.seen, m.kept, m.shared, m.public) = (true, false, true, w == "public"),
                    "private" => m.private = true,
                    _ => {}
                },
                "attribute_list" => {
                    for a in children(c).into_iter().filter(|a| a.kind() == "attribute") {
                        let name = field(a, "name").map_or("", |n| self.r.say(n));
                        let name = name.rsplit(['.', ':']).next().unwrap_or(name);
                        let name = name.strip_suffix("Attribute").unwrap_or(name);
                        m.whole |= name == "Whole";
                        m.is_test |= TESTS.contains(&name);
                        m.written |= !QUIET.contains(&name) && !TESTS.contains(&name);
                    }
                }
                _ => {}
            }
        }
        m
    }

    fn attributes(&mut self, n: Node) {
        for l in children(n).into_iter().filter(|c| c.kind() == "attribute_list") {
            children(l).into_iter().for_each(|a| self.attribute(a));
        }
    }

    fn attribute(&mut self, a: Node) {
        if a.kind() != "attribute" {
            return;
        }
        let Some(name) = field(a, "name") else { return };
        let before = self.r.f.refs.len();
        let t = self.path_as(name, RefKind::New);
        // `[Foo]` is `FooAttribute`, if there is one.
        let T::Path(path, args, scope) = self.r.n.tys[t as usize].clone() else { return };
        let last = field(name, "name").unwrap_or(name);
        let longer = match self.full(last).split_once('`') {
            Some((n, k)) => format!("{n}Attribute`{k}"),
            None => format!("{}Attribute", self.full(last)),
        };
        let mut long = path.to_vec();
        *long.last_mut().expect("a name") = nm(&longer);
        let long = self.r.ty(T::Path(long.into(), args, scope));
        let t = self.r.ty(T::Or(long, t));
        let list = child(a, "attribute_argument_list");
        let (mut xs, mut names, mut sets) = (vec![], vec![], vec![]);
        for x in list.map(children).into_iter().flatten() {
            let key = field(x, "name");
            let Some(v) = kids(x).into_iter().rfind(|c| Some(c.id()) != key.map(|k| k.id())) else { continue };
            let e = self.expr(v);
            match key {
                Some(k) if has(x, "=") => sets.push(k),
                Some(k) => {
                    names.push(self.word_of(k));
                    xs.push(e);
                }
                None => {
                    names.push(0);
                    xs.push(e);
                }
            }
        }
        let e = self.r.ex(E::New(t, xs.clone().into()));
        self.name_args(e, names);
        self.made_by(before, e, xs.len());
        for k in sets {
            self.member(e, k, RefKind::Use);
        }
    }

    /// The reference to a type just read, from `before`, is the call that makes one.
    fn made_by(&mut self, before: usize, e: Ix, argc: usize) {
        if let Some(at) = (before..self.r.f.refs.len()).find(|i| self.r.f.refs[*i].kind == RefKind::New)
            && let Target::Nom(i, _) = self.r.f.refs[at].target
        {
            self.r.n.refs[i as usize] = R::New(e);
            self.r.f.refs[at].argc = Some(argc.min(255) as u8);
        }
    }

    fn name_args(&mut self, e: Ix, names: Vec<Name>) {
        if names.iter().any(|n| *n != 0) {
            self.r.n.named.insert(e, names.into());
        }
    }

    // ── Declarations ──────────────────────────────────────────────────────

    /// A class or the like, with whether only its own type sees it; `None` if `n` is something else.
    fn class(&mut self, n: Node, owner: Option<(Ix, Option<DefIx>)>) -> Option<(Ix, bool)> {
        let (kind, mut sort) = match n.kind() {
            "class_declaration" | "struct_declaration" | "record_declaration" | "union_declaration" => (Kind::Class, Sort::Class),
            "interface_declaration" => (Kind::Interface, Sort::Interface),
            "delegate_declaration" => (Kind::Type, Sort::Interface),
            "enum_declaration" => (Kind::Enum, Sort::Enum),
            _ => return None,
        };
        let name = field(n, "name")?;
        let body = field(n, "body");
        let mods = self.mods(n);
        if mods.is_abstract && sort == Sort::Class {
            sort = Sort::Abstract;
        }
        let d = self.r.def(kind, name, n, body, owner.and_then(|o| o.1));
        self.r.f.defs[d as usize].exported = mods.seen;
        let count = child(n, "type_parameter_list").map_or(0, |l| children(l).len());
        let word = if count > 0 { nm(&format!("{}`{count}", self.r.say(name).trim_start_matches('@'))) } else { self.word_of(name) };
        let t = self.r.type_(word, Some(d), sort);
        let is_record = n.kind() == "record_declaration";
        let ty = &mut self.r.n.types[t as usize];
        ty.open = self.library && !mods.whole || mods.is_partial && mods.written || n.kind() == "union_declaration";
        ty.partial = mods.is_partial;
        ty.inner = owner.is_none() && !mods.public && !self.library;
        ty.delegate = n.kind() == "delegate_declaration";
        ty.value = matches!(n.kind(), "struct_declaration" | "enum_declaration" | "union_declaration") || is_record && has(n, "struct");
        let scope = Scope { ty: Some(t), fun: None, head: false, ..self.r.at() };
        self.with(d, |c| {
            // What is in it may be named there.
            c.inside(scope, |c| c.attributes(n));
            let params = child(n, "parameter_list");
            c.inside(Scope { head: true, ..scope }, |c| {
                c.tparams(n, |c, p| c.r.n.types[t as usize].tparams = p);
                if n.kind() == "delegate_declaration" {
                    return c.delegate(n, t, d);
                }
                if let Some(l) = child(n, "base_list").filter(|_| sort != Sort::Enum) {
                    for b in children(l).into_iter().filter(|b| !matches!(b.kind(), "argument_list" | "primary_constructor_base_type")) {
                        let b = c.type_as(b, RefKind::Extends);
                        c.r.n.types[t as usize].bases.push(b);
                    }
                    for b in children(l).into_iter().filter(|b| b.kind() == "primary_constructor_base_type") {
                        let Some(b) = field(b, "type") else { continue };
                        let b = c.type_as(b, RefKind::Extends);
                        c.r.n.types[t as usize].bases.insert(0, b);
                    }
                }
                let home = match n.kind() {
                    _ if c.library && mods.whole || sort == Sort::Interface => None,
                    "enum_declaration" => Some("Enum"),
                    _ if c.r.n.types[t as usize].value => Some("ValueType"),
                    _ => None,
                };
                if let Some(h) = home {
                    let up = c.r.ty(T::Path([nm("System"), nm(h)].into(), [].into(), 0));
                    c.r.n.types[t as usize].bases.push(up);
                }
            });
            c.inside(scope, |c| {
                // In a record they are properties to all but its base.
                if let Some(ps) = params.filter(|_| is_record) {
                    c.block(|c| c.primary(n, ps, t, d, is_record, mods.is_partial));
                }
                c.block(|c| {
                    if let Some(ps) = params.filter(|_| !is_record) {
                        c.primary(n, ps, t, d, is_record, mods.is_partial);
                    }
                    if let Some(b) = body {
                        c.members(b, t, Some(d));
                    }
                    c.maker(t, mods.is_static);
                })
            });
        });
        Some((t, mods.private || owner.is_some() && !mods.seen && !self.library))
    }

    /// Without one written, a class can be made with nothing; and a struct always can.
    fn maker(&mut self, t: Ix, is_static: bool) {
        let ty = &self.r.n.types[t as usize];
        let news = ty.members.iter().filter_map(|m| if let What::Fun(f) = m.what { Some(&self.r.n.funs[f as usize]) } else { None });
        let news: Vec<&Fun> = news.filter(|f| f.is_new).collect();
        let done = if ty.value { news.iter().any(|f| f.params.is_empty()) } else { !news.is_empty() };
        if done || is_static || ty.open || ty.partial || matches!(ty.sort, Sort::Interface | Sort::Enum) {
            return;
        }
        let name = ty.name;
        let f = self.r.fun(name, None);
        (self.r.n.funs[f as usize].is_new, self.r.n.funs[f as usize].has_body) = (true, true);
        self.r.member(t, name, What::Fun(f), false);
    }

    /// `class Foo(int a)`: a constructor whose parameters all of the class sees; of a record, properties.
    #[allow(clippy::too_many_arguments)]
    fn primary(&mut self, n: Node, ps: Node, t: Ix, d: DefIx, is_record: bool, partial: bool) {
        let f = self.r.fun(self.r.n.types[t as usize].name, Some(d));
        (self.r.n.funs[f as usize].is_new, self.r.n.funs[f as usize].has_body) = (true, true);
        self.params(ps, f);
        self.r.member(t, self.r.n.types[t as usize].name, What::Fun(f), false);
        let params = self.r.n.funs[f as usize].params.clone();
        let nodes = children(ps).into_iter().filter_map(|p| if p.kind() == "parameter" { field(p, "name").map(|n| (p, n)) } else { None });
        for ((p, name), v) in nodes.zip(params) {
            let (word, ty) = (self.word_of(name), self.r.n.vars[v as usize].ty);
            // One that is written out as well is that.
            let written = |m: &Node| {
                m.kind() == "property_declaration"
                    && child(*m, "explicit_interface_specifier").is_none()
                    && field(*m, "name").is_some_and(|x| self.r.say(x) == self.r.say(name))
            };
            if is_record && field(n, "body").map(children).into_iter().flatten().any(|m| written(&m)) {
                continue;
            }
            if is_record {
                let part = self.r.def(Kind::Property, name, p, None, Some(d));
                self.r.f.defs[part as usize].exported = true;
                let v = self.r.var(Var { name: word, def: Some(part), ty, init: None, how: How::Plain });
                self.r.member(t, word, What::Var(v), false);
            } else if partial {
                let v = self.r.var(Var { name: word, def: None, ty, init: None, how: How::Plain });
                self.r.member(t, word, What::Var(v), false);
                self.r.keep(t);
            }
        }
        // `: Base(a, b)`
        let Some(l) = child(n, "base_list") else { return };
        let args = child(l, "argument_list").or_else(|| child(child(l, "primary_constructor_base_type")?, "argument_list"));
        if let Some(a) = args {
            let on = self.r.ex(E::Super(self.r.scope));
            let e = self.call(on, a, vec![]).0;
            let base = child(l, "primary_constructor_base_type").and_then(|b| field(b, "type")).or_else(|| kids(l).into_iter().next());
            if let Some(mut at) = base {
                while let Some(x) = field(at, "name").or_else(|| child(at, "identifier")) {
                    at = x;
                }
                let count = if let E::Call(_, xs, _) = &self.r.n.exs[e as usize] { xs.len() } else { 0 };
                self.r.refer(RefKind::New, at, R::New(e), Some(count));
            }
        }
    }

    /// `delegate R Foo(A a)`: a type with `Invoke`.
    fn delegate(&mut self, n: Node, t: Ix, d: DefIx) {
        let f = self.r.fun(nm("Invoke"), None);
        let scope = Scope { head: false, fun: Some(f), ..self.r.at() };
        self.inside(scope, |c| {
            c.block(|c| {
                let ret = field(n, "type").map(|x| c.type_(x));
                c.r.n.funs[f as usize].ret = ret;
                if let Some(ps) = field(n, "parameters") {
                    c.params(ps, f);
                }
            })
        });
        let _ = d;
        self.r.member(t, nm("Invoke"), What::Fun(f), false);
        self.r.n.types[t as usize].open |= true;
    }

    fn members(&mut self, body: Node, t: Ix, d: Option<DefIx>) {
        for m in children(body) {
            match m.kind() {
                "field_declaration" | "event_field_declaration" => self.fields(m, t, d),
                "property_declaration" | "event_declaration" => self.property(m, t, d),
                "indexer_declaration" => self.indexer(m, t, d),
                "method_declaration" => self.method(m, t, d, None),
                "constructor_declaration" => self.constructor(m, t, d),
                "destructor_declaration" => {
                    if let Some(b) = field(m, "body") {
                        self.block(|c| c.stmt(b));
                    }
                }
                "operator_declaration" | "conversion_operator_declaration" => self.operator(m, t),
                "enum_member_declaration" => self.constant(m, t, d),
                "extension_declaration" => self.extension(m, t, d),
                _ => {
                    if let Some((inner, private)) = self.class(m, Some((t, d))) {
                        self.r.member(t, self.r.n.types[inner as usize].name, What::Type(inner), true);
                        if private && self.r.n.types[t as usize].sort != Sort::Interface {
                            self.r.keep(t);
                        }
                    }
                }
            }
        }
    }

    /// The member of `t` added last: who sees it, whom it is for, and whether others have to have it.
    fn note(&mut self, n: Node, t: Ix, mods: &Mods, needed: bool, line: u32) {
        let in_interface = self.r.n.types[t as usize].sort == Sort::Interface;
        let of = child(n, "explicit_interface_specifier").and_then(|s| children(s).into_iter().next()).map(|s| self.type_(s));
        let private = !in_interface && !mods.seen && of.is_none() && !self.library;
        let Some(m) = self.r.n.types[t as usize].members.last_mut() else { return };
        (m.private, m.of, m.needed) = (private, of, needed);
        if let What::Fun(f) = m.what {
            self.r.n.funs[f as usize].kept = mods.kept;
        }
        if mods.is_override && matches!(m.what, What::Var(_)) {
            m.instead = line;
        }
    }

    fn fields(&mut self, n: Node, t: Ix, d: Option<DefIx>) {
        let mods = self.mods(n);
        self.attributes(n);
        // `[ObservableProperty] int _age;` makes an `Age`.
        self.r.n.types[t as usize].open |= mods.written && self.r.n.types[t as usize].partial;
        let Some(vd) = child(n, "variable_declaration") else { return };
        let ty = field(vd, "type").map(|x| self.type_(x));
        let needed = mods.is_abstract || n.kind() == "event_field_declaration" && self.r.n.types[t as usize].sort == Sort::Interface;
        for v in children(vd).into_iter().filter(|c| c.kind() == "variable_declarator") {
            let Some(name) = field(v, "name") else { continue };
            let value = kids(v).into_iter().rfind(|c| c.id() != name.id() && c.kind() != "bracketed_argument_list");
            let def = self.r.def(Kind::Property, name, n, value, d);
            self.r.f.defs[def as usize].exported = mods.seen;
            let word = self.word_of(name);
            let i = self.r.var(Var { name: word, def: Some(def), ty, init: None, how: How::Plain });
            self.r.member(t, word, What::Var(i), mods.is_static);
            self.note(n, t, &mods, needed, name.start_position().row as u32 + 1);
            if let Some(x) = value {
                self.with(def, |c| c.value(x, ty.map_or(Wanted::Like(0), Wanted::Ty)));
            }
        }
    }

    /// `x`, where that is wanted.
    fn value(&mut self, x: Node, w: Wanted) -> Ix {
        let e = self.expr(x);
        self.wants(e, w);
        e
    }

    fn property(&mut self, n: Node, t: Ix, d: Option<DefIx>) {
        let Some(name) = field(n, "name") else { return };
        let mods = self.mods(n);
        self.attributes(n);
        self.r.n.types[t as usize].open |= mods.written && self.r.n.types[t as usize].partial && mods.is_partial;
        let ty = field(n, "type").map(|x| self.type_(x));
        let accessors = field(n, "accessors");
        let value = field(n, "value");
        let def = self.r.def(Kind::Property, name, n, accessors.or(value), d);
        self.r.f.defs[def as usize].exported = mods.seen;
        let word = self.word_of(name);
        let i = self.r.var(Var { name: word, def: Some(def), ty, init: None, how: How::Plain });
        self.r.member(t, word, What::Var(i), mods.is_static);
        let bodies = accessors.is_some_and(|a| children(a).iter().any(|x| field(*x, "body").is_some())) || value.is_some();
        let in_interface = self.r.n.types[t as usize].sort == Sort::Interface;
        self.note(n, t, &mods, mods.is_abstract || in_interface && !bodies, name.start_position().row as u32 + 1);
        self.with(def, |c| c.accessors(accessors, value, ty));
    }

    fn accessors(&mut self, accessors: Option<Node>, value: Option<Node>, ty: Option<Ix>) {
        let want = ty.map_or(Wanted::Like(0), Wanted::Ty);
        for a in accessors.map(children).into_iter().flatten() {
            self.attributes(a);
            let Some(b) = field(a, "body") else { continue };
            if let Some(get) = field(a, "name").filter(|g| self.r.say(*g) == "get") {
                let of = a.parent().and_then(|l| field(l.parent()?, "name")).map_or("this", |n| self.r.say(n));
                self.ends(get, format!("{of}.get"), b);
            }
            self.block(|c| {
                if !matches!(field(a, "name").map_or("", |n| c.r.say(n)), "get") {
                    c.r.declare(Var { name: nm("value"), def: None, ty, init: None, how: How::Plain });
                }
                if !c.has_field {
                    c.r.declare(Var { name: nm("field"), def: None, ty, init: None, how: How::Plain });
                }
                c.body(b, Some(want));
            });
        }
        if let Some(v) = value {
            match v.kind() {
                "arrow_expression_clause" => kids(v).into_iter().for_each(|x| _ = self.value(x, want)),
                _ => _ = self.value(v, want),
            }
        }
    }

    /// A block, or `=> x`.
    fn body(&mut self, b: Node, want: Option<Wanted>) -> Ix {
        if b.kind() != "arrow_expression_clause" {
            self.stmt(b);
            return 0;
        }
        let Some(x) = kids(b).into_iter().next() else { return 0 };
        let e = self.expr(x);
        if let Some(w) = want {
            self.wants(e, w);
        }
        e
    }

    fn indexer(&mut self, n: Node, t: Ix, d: Option<DefIx>) {
        let Some(this) = kids(n).into_iter().find(|c| c.kind() == "this") else { return };
        let mods = self.mods(n);
        self.attributes(n);
        let accessors = field(n, "accessors");
        let value = field(n, "value");
        let def = self.r.def(Kind::Property, this, n, accessors.or(value), d);
        self.r.f.defs[def as usize].exported = mods.seen;
        let f = self.r.fun(nm("this[]"), Some(def));
        self.r.member(t, nm("this[]"), What::Fun(f), false);
        let bodies = accessors.is_some_and(|a| children(a).iter().any(|x| field(*x, "body").is_some())) || value.is_some();
        self.r.n.funs[f as usize].has_body = bodies || !mods.is_abstract && self.r.n.types[t as usize].sort != Sort::Interface;
        self.note(n, t, &mods, false, 0);
        self.r.n.funs[f as usize].instead = if mods.is_override { this.start_position().row as u32 + 1 } else { 0 };
        let scope = Scope { fun: Some(f), ..self.r.at() };
        self.with(def, |c| {
            c.inside(scope, |c| {
                c.block(|c| {
                    let ty = field(n, "type").map(|x| c.type_(x));
                    c.r.n.funs[f as usize].ret = ty;
                    if let Some(ps) = field(n, "parameters") {
                        c.params(ps, f);
                    }
                    c.accessors(accessors, value, ty);
                })
            })
        });
    }

    fn constant(&mut self, n: Node, t: Ix, d: Option<DefIx>) {
        let Some(name) = field(n, "name") else { return };
        self.attributes(n);
        let def = self.r.def(Kind::Property, name, n, None, d);
        self.r.f.defs[def as usize].exported = true;
        let me = self.r.ty(T::This(self.r.scope));
        let word = self.word_of(name);
        let v = self.r.var(Var { name: word, def: Some(def), ty: Some(me), init: None, how: How::Plain });
        self.r.member(t, word, What::Var(v), true);
        if let Some(x) = field(n, "value") {
            self.with(def, |c| _ = c.expr(x));
        }
    }

    /// `block`: the `extension(T x) { .. }` it is in.
    fn method(&mut self, n: Node, t: Ix, d: Option<DefIx>, block: Option<Node>) {
        let Some(name) = field(n, "name") else { return };
        let mods = self.mods(n);
        self.attributes(n);
        let body = field(n, "body");
        let kind = if mods.is_test { Kind::Test } else { Kind::Method };
        let def = self.r.def(kind, name, n, body, d);
        self.r.f.defs[def as usize].exported = mods.seen;
        let word = self.word_of(name);
        let f = self.r.fun(word, Some(def));
        let in_interface = self.r.n.types[t as usize].sort == Sort::Interface;
        if block.is_none() {
            self.r.member(t, word, What::Fun(f), mods.is_static);
            self.note(n, t, &mods, false, 0);
            // `partial void OnFoo();` may be left without a body.
            let ty = &mut self.r.n.types[t as usize];
            ty.open |= mods.written && (mods.is_partial && body.is_none() || ty.partial);
        }
        let line = name.start_position().row as u32 + 1;
        let fun = &mut self.r.n.funs[f as usize];
        fun.instead = if mods.is_override && !mods.is_static { line } else { 0 };
        fun.has_body = body.is_some() || !in_interface && !mods.is_abstract;
        fun.is_async = mods.is_async;
        self.with(def, |c| c.function(n, f, body, block));
        // `static R foo(this T x)`: it can be called on an `x`.
        let ps: Vec<Node> = field(n, "parameters").map(children).into_iter().flatten().filter(|p| p.kind() == "parameter").collect();
        let first = ps.first().is_some_and(|p| children(*p).iter().any(|m| m.kind() == "modifier" && self.r.say(*m) == "this"));
        if first && let Some(on) = self.r.n.funs[f as usize].params.first().and_then(|v| self.r.n.vars[*v as usize].ty) {
            let mut twin = self.r.n.funs[f as usize].clone();
            twin.params.remove(0);
            twin.required = twin.required.saturating_sub(1);
            (twin.on, twin.same, twin.types) = (Some(on), Some(f), vec![]);
            self.r.n.funs.push(twin);
            self.r.n.added.push(self.r.n.funs.len() as u32 - 1);
        }
    }

    /// `extension<T>(List<T> x) { .. }`
    fn extension(&mut self, n: Node, t: Ix, d: Option<DefIx>) {
        // What the heading refers to, once.
        let f = self.r.fun(nm("(extension)"), None);
        let scope = Scope { fun: Some(f), ..self.r.at() };
        self.inside(scope, |c| c.block(|c| _ = c.receiver(n, f)));
        for m in child(n, "extension_body").map(children).into_iter().flatten() {
            match m.kind() {
                "method_declaration" => self.method(m, t, d, Some(n)),
                "property_declaration" => {
                    let Some(name) = field(m, "name") else { continue };
                    let mods = self.mods(m);
                    let (accessors, value) = (field(m, "accessors"), field(m, "value"));
                    let def = self.r.def(Kind::Property, name, m, accessors.or(value), d);
                    self.r.f.defs[def as usize].exported = mods.seen;
                    let g = self.r.fun(self.word_of(name), Some(def));
                    self.r.n.added.push(g);
                    let scope = Scope { fun: Some(g), ..self.r.at() };
                    self.with(def, |c| {
                        c.inside(scope, |c| {
                            c.block(|c| {
                                let on = c.again(|c| c.receiver(n, g));
                                let ty = field(m, "type").map(|x| c.type_(x));
                                // Nothing can be called by it: `required` says so.
                                let g = &mut c.r.n.funs[g as usize];
                                (g.on, g.ret, g.required) = (on, ty, u32::MAX);
                                c.accessors(accessors, value, ty);
                            })
                        })
                    });
                }
                _ => {}
            }
        }
    }

    /// The type parameters of an `extension` and what it is for, seen by `f`.
    fn receiver(&mut self, n: Node, f: Ix) -> Option<Ix> {
        self.tparams(n, |c, p| c.r.n.funs[f as usize].tparams = p);
        let p = child(n, "receiver_parameter")?;
        let ty = field(p, "type").map(|t| self.type_(t));
        if let Some(name) = field(p, "name") {
            let word = self.word_of(name);
            self.r.declare(Var { name: word, def: None, ty, init: None, how: How::Plain });
        }
        ty
    }

    fn function(&mut self, n: Node, f: Ix, body: Option<Node>, block: Option<Node>) {
        let scope = Scope { fun: Some(f), ..self.r.at() };
        self.inside(scope, |c| {
            c.block(|c| {
                let on = block.and_then(|b| c.again(|c| c.receiver(b, f)));
                let up = std::mem::take(&mut c.r.n.funs[f as usize].tparams);
                c.tparams(n, |c, p| c.r.n.funs[f as usize].tparams = up.iter().cloned().chain(p).collect());
                if c.r.n.funs[f as usize].tparams.is_empty() {
                    c.r.n.funs[f as usize].tparams = up.clone();
                }
                if let Some(t) = field(n, "returns").or_else(|| field(n, "type")) {
                    let t = c.type_(t);
                    c.r.n.funs[f as usize].ret = Some(t);
                }
                if let Some(ps) = field(n, "parameters") {
                    c.params(ps, f);
                }
                if on.is_some() {
                    c.r.n.funs[f as usize].on = on;
                    c.r.n.added.push(f);
                }
                if let Some(i) = child(n, "constructor_initializer") {
                    let word = kids(i).into_iter().find(|k| matches!(k.kind(), "this" | "base"));
                    let on = if word.is_some_and(|w| w.kind() == "base") { E::Super(c.r.scope) } else { E::This(c.r.scope) };
                    let on = c.r.ex(on);
                    if let (Some(a), Some(w)) = (child(i, "argument_list"), word) {
                        let (e, len) = c.call(on, a, vec![]);
                        c.r.refer(RefKind::Call, w, R::New(e), Some(len));
                    }
                }
                if let Some(b) = body {
                    let name = field(n, "name").or_else(|| field(n, "operator")).unwrap_or(n);
                    if field(n, "returns").or_else(|| field(n, "type")).is_some_and(|t| c.is_owed(t, f)) {
                        let word = if name == n { "operator" } else { c.r.say(name) }.to_string();
                        c.ends(name, word, b);
                    }
                    let e = c.body(b, Some(Wanted::Ret(f)));
                    if b.kind() == "arrow_expression_clause" {
                        c.r.n.funs[f as usize].gives.push(e);
                    }
                }
            })
        });
    }

    /// Has a function that is said to give `t` to return one?
    fn is_owed(&self, t: Node, f: Ix) -> bool {
        let t = self.r.say(t);
        // What an `async` one owes depends on how its type is made, but for these two.
        t != "void" && (!self.r.n.funs[f as usize].is_async || t.ends_with('>') && t.contains("Task<"))
    }

    /// Notes at `at` if the block `b`, which has to give a value, surely can get to its end without one.
    fn ends(&mut self, at: Node, name: String, b: Node) {
        let (from, to) = (b.start_position().row as u32 + 1, b.end_position().row as u32 + 1);
        let sure =
            b.kind() == "block" && !self.library && !self.r.n.broken && !self.r.n.dim.iter().any(|d| d.3 && d.0 <= to && from <= d.1);
        if sure && self.way(b).ends && !roams(b) {
            let what = format!("`{name}` gives a value, and can get to its end without a return");
            self.r.f.miscounts.push((at.start_position().row as u32 + 1, what));
        }
    }

    /// Where these lead, one after the other.
    fn ways(&self, ns: &[Node]) -> Way {
        let mut all = Way { ends: true, ..Way::default() };
        for w in ns.iter().map(|n| self.way(*n)) {
            all = Way { ends: w.ends, ..all.or(w) };
            if !all.ends {
                break;
            }
        }
        all
    }

    /// Where statement `n` leads for sure: where that hangs on what may be a constant, nowhere.
    fn way(&self, n: Node) -> Way {
        let on = Way { ends: true, ..Way::default() };
        let body = || field(n, "body").map_or(on, |b| self.way(b));
        let varies = |at_loop| field(n, "condition").is_some_and(|c| self.varies(c, at_loop));
        match n.kind() {
            "return_statement" | "throw_statement" | "goto_statement" | "ERROR" => Way::default(),
            "break_statement" => Way { breaks: true, ..Way::default() },
            "continue_statement" => Way { again: true, ..Way::default() },
            "block" => self.ways(&children(n)),
            "if_statement" => {
                let a = field(n, "consequence").map_or(on, |c| self.way(c));
                let b = field(n, "alternative").map_or(on, |c| self.way(c));
                if varies(false) { a.or(b) } else { a.and(b) }
            }
            "while_statement" => Way { ends: varies(true) || body().breaks, ..Way::default() },
            "for_statement" => Way { ends: varies(true) || body().breaks, ..Way::default() },
            "do_statement" => {
                let b = body();
                Way { ends: b.breaks || varies(true) && (b.ends || b.again), ..Way::default() }
            }
            "using_statement" => body(),
            "lock_statement" | "fixed_statement" | "checked_statement" | "unsafe_statement" | "labeled_statement" => {
                children(n).last().map_or(on, |s| self.way(*s))
            }
            "switch_statement" => {
                let sections = field(n, "body").map(children).unwrap_or_default();
                let is_part = |x: &Node| x.kind().ends_with("_statement") || x.kind() == "block";
                let all = sections.iter().map(|s| {
                    let parts: Vec<Node> = children(*s).into_iter().filter(is_part).collect();
                    Way { ends: false, ..self.ways(&parts) }
                });
                let all = all.fold(Way::default(), Way::or);
                let mut labels = sections.iter().flat_map(|s| children(*s)).filter(|x| !is_part(x) && x.kind() != "when_clause");
                // Patterns may cover all there is. A few constants never do.
                let few = !sections.iter().any(|s| has(*s, "default")) && labels.all(is_constant);
                Way { ends: all.breaks || few, breaks: false, again: all.again }
            }
            "try_statement" => {
                let parts = children(n);
                let caught = parts.iter().filter(|c| c.kind() == "catch_clause").filter_map(|c| field(*c, "body"));
                let all = caught.map(|b| self.way(b)).fold(body(), Way::or);
                let last = parts.iter().find(|c| c.kind() == "finally_clause").and_then(|c| child(*c, "block"));
                if last.is_none_or(|b| self.way(b).ends) { all } else { Way::default() }
            }
            _ => on,
        }
    }

    /// Is this condition surely no constant? `true`, `1 < 2` and `Debug` may be.
    fn varies(&self, n: Node, at_loop: bool) -> bool {
        // Constants are written `Like`, or else `LIKE`, this; or else it is seen here that they are.
        // Nobody gives a value only `if` one from elsewhere is set, and nothing if not.
        let small = |n: Node| {
            let w = self.r.say(n);
            let like = !at_loop || w.starts_with(|c: char| c.is_lowercase() || c == '_');
            like && !self.r.text.contains(&format!("const bool {w}"))
        };
        match n.kind() {
            "invocation_expression" | "null_literal" | "assignment_expression" | "element_access_expression" | "await_expression" => true,
            "is_pattern_expression" | "is_expression" | "conditional_access_expression" | "postfix_unary_expression" => true,
            "identifier" => small(n),
            "member_access_expression" => {
                field(n, "expression").is_some_and(|o| matches!(o.kind(), "this" | "this_expression") || self.varies(o, at_loop))
            }
            // Nobody goes on for ever by comparing two constants that have names.
            "binary_expression" if n.child(1).is_some_and(|o| matches!(o.kind(), "<" | ">" | "<=" | ">=" | "==" | "!=")) => {
                children(n).iter().any(|c| !c.kind().ends_with("_literal"))
            }
            _ => children(n).into_iter().any(|c| self.varies(c, at_loop)),
        }
    }

    fn constructor(&mut self, n: Node, t: Ix, d: Option<DefIx>) {
        let Some(name) = field(n, "name") else { return };
        let mods = self.mods(n);
        self.attributes(n);
        let body = field(n, "body");
        let def = self.r.def(Kind::Method, name, n, body, d);
        self.r.f.defs[def as usize].exported = mods.seen;
        let word = self.r.n.types[t as usize].name;
        let f = self.r.fun(word, Some(def));
        self.r.n.funs[f as usize].has_body = true;
        // `static Foo()` is not for making one.
        if !mods.is_static {
            self.r.n.funs[f as usize].is_new = true;
            self.r.member(t, word, What::Fun(f), false);
            self.note(n, t, &mods, false, 0);
        }
        self.with(def, |c| c.function(n, f, body, None));
    }

    fn operator(&mut self, n: Node, t: Ix) {
        self.attributes(n);
        let implicit = has(n, "implicit");
        let word =
            if implicit { "op_Implicit".to_string() } else { format!("op_{}", field(n, "operator").map_or("Explicit", |o| self.r.say(o))) };
        let f = self.r.fun(nm(&word), None);
        self.r.n.funs[f as usize].has_body = true;
        self.r.member(t, nm(&word), What::Fun(f), true);
        self.function(n, f, field(n, "body"), None);
    }

    fn params(&mut self, ps: Node, f: Ix) {
        let mut out = vec![];
        let (mut required, mut optional) = (0, false);
        let mut one = |c: &mut Self, p: Node, name: Node, ty: Option<Node>, rest: bool, default: bool| {
            let i = out.len() as u32;
            let ty = ty.filter(|t| t.kind() != "implicit_type").map(|t| c.type_(t));
            let word = c.word_of(name);
            let v = Var { name: word, def: None, ty, init: None, how: How::Param(f, i) };
            // Two may be called `_`, and mean nothing.
            out.push(if word == nm("_") { c.r.var(v) } else { c.r.declare(v) });
            optional |= rest || default;
            required += !optional as u32;
            let out = has(p, "out") || children(p).iter().any(|m| c.r.say(*m) == "out");
            let fun = &mut c.r.n.funs[f as usize];
            fun.rest |= rest;
            fun.outs |= (out as u64) << i.min(63);
        };
        let mut c = ps.walk();
        let all: Vec<Node> = ps.children(&mut c).collect();
        let mut rest = false;
        for (i, p) in all.iter().enumerate() {
            match p.kind() {
                "params" => rest = true,
                "attribute_list" => children(*p).into_iter().for_each(|a| self.attribute(a)),
                "parameter" => {
                    self.attributes(*p);
                    let Some(name) = field(*p, "name") else { continue };
                    let value = kids(*p).into_iter().rfind(|x| x.start_byte() > name.start_byte());
                    // `params` may be read as part of it.
                    one(self, *p, name, field(*p, "type"), false, value.is_some() || has(*p, "="));
                    if let Some(v) = value {
                        self.expr(v);
                    }
                }
                // The parts of `params T[] x`.
                _ if rest && p.is_named() => {
                    if let Some(name) = all.get(i + 1).filter(|n| n.kind() == "identifier") {
                        one(self, *p, *name, Some(*p), true, false);
                        rest = false;
                    }
                }
                _ => {}
            }
        }
        let fun = &mut self.r.n.funs[f as usize];
        (fun.required, fun.params) = (required, out);
    }

    fn tparams(&mut self, n: Node, set: impl Fn(&mut Self, Vec<(Name, Option<Ix>)>)) {
        let Some(list) = child(n, "type_parameter_list") else { return };
        let mut names: Vec<(Name, Option<Ix>)> =
            children(list).into_iter().filter_map(|p| field(p, "name")).map(|p| (self.word_of(p), None)).collect();
        // A bound may name any of them.
        set(self, names.clone());
        for w in children(n).into_iter().filter(|c| c.kind() == "type_parameter_constraints_clause") {
            let Some(id) = child(w, "identifier") else { continue };
            let who = self.word_of(id);
            let ts: Vec<Node> =
                children(w).into_iter().filter(|c| c.kind() == "type_parameter_constraint").filter_map(|c| field(c, "type")).collect();
            let mut ts: Vec<Ix> = ts.into_iter().map(|t| self.type_(t)).collect();
            if children(w).iter().any(|c| c.kind() == "type_parameter_constraint" && matches!(self.r.say(*c), "struct" | "unmanaged")) {
                ts.insert(0, self.r.ty(T::Path([nm("System"), nm("ValueType")].into(), [].into(), 0)));
            }
            if let Some(slot) = names.iter_mut().find(|n| n.0 == who) {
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
            "identifier" if self.r.say(n) == "dynamic" => 0,
            "identifier" | "generic_name" | "qualified_name" | "alias_qualified_name" => self.path_as(n, kind),
            "predefined_type" => {
                let t = match self.r.say(n) {
                    "string" => T::Prim(P::Str),
                    "bool" => T::Prim(P::Bool),
                    "char" => T::Prim(P::Char),
                    "void" => T::Prim(P::Void),
                    "object" => T::Root,
                    w => Lang::CSharp.number(w).map_or(T::Unknown, T::Prim),
                };
                self.r.ty(t)
            }
            "nullable_type" => {
                let t = field(n, "type").map_or(0, |t| self.type_as(t, kind));
                if t == 0 { 0 } else { self.r.ty(T::Maybe(t)) }
            }
            "array_type" => {
                let t = field(n, "type").map_or(0, |t| self.type_as(t, kind));
                if let Some(r) = field(n, "rank") {
                    kids(r).into_iter().for_each(|x| _ = self.expr(x));
                }
                // `T[,]` is not a row of anything.
                if field(n, "rank").is_some_and(|r| self.r.say(r).contains(',')) { 0 } else { self.r.ty(T::Array(t)) }
            }
            "tuple_type" => {
                let parts: Vec<(Ix, Name)> = children(n)
                    .into_iter()
                    .filter(|c| c.kind() == "tuple_element")
                    .map(|c| (field(c, "type").map_or(0, |t| self.type_(t)), field(c, "name").map_or(0, |n| self.word_of(n))))
                    .collect();
                self.r.ty(T::Tuple(parts.iter().map(|p| p.0).collect(), parts.iter().map(|p| p.1).collect()))
            }
            "ref_type" | "scoped_type" => field(n, "type").map_or(0, |t| self.type_as(t, kind)),
            "pointer_type" | "function_pointer_type" => {
                for c in children(n) {
                    let c = if c.kind() == "function_pointer_parameter" { field(c, "type").unwrap_or(c) } else { c };
                    self.type_(c);
                }
                0
            }
            _ => 0,
        }
    }

    /// `a.b.C<D>`: a reference for each part that may be a type.
    fn path_as(&mut self, n: Node, kind: RefKind) -> Ix {
        fn segments<'t>(c: &CSharp, n: Node<'t>, out: &mut Vec<Node<'t>>) -> bool {
            match n.kind() {
                "qualified_name" => {
                    let whole = field(n, "qualifier").is_some_and(|q| segments(c, q, out));
                    field(n, "name").into_iter().for_each(|q| _ = segments(c, q, out));
                    whole
                }
                "alias_qualified_name" => {
                    let by = alias(c, n);
                    out.extend(by);
                    field(n, "name").into_iter().for_each(|q| _ = segments(c, q, out));
                    by.is_none()
                }
                "identifier" | "generic_name" => {
                    out.push(n);
                    false
                }
                _ => false,
            }
        }
        let mut at = vec![];
        let whole = segments(self, n, &mut at);
        if at.is_empty() {
            return 0;
        }
        let mut args = vec![];
        for s in &at {
            args = child(*s, "type_argument_list").map(children).into_iter().flatten().map(|a| self.type_(a)).collect();
        }
        let full: Vec<Cow<str>> = at.iter().map(|s| self.full(*s)).collect();
        let names: Box<[Name]> = full.iter().map(|s| nm(s)).collect();
        let t = self.r.ty(T::Path(names.clone(), args.into(), if whole { 0 } else { self.r.scope }));
        for (i, s) in at.iter().enumerate() {
            if s.parent().is_some_and(|p| field(p, "alias") == Some(*s)) {
                continue;
            }
            let last = i + 1 == at.len();
            let id = child(*s, "identifier").unwrap_or(*s);
            self.r.refer(if last { kind } else { RefKind::Type }, id, R::Ty(t, i as u32 + 1), None);
            self.r.n.words.entry(names[i]).or_insert_with(|| full[i].as_ref().into());
        }
        t
    }

    // ── Statements ────────────────────────────────────────────────────────

    /// Those of one block: what functions it declares is seen from its start.
    fn statements(&mut self, all: Vec<Node>) {
        let mut funs = vec![];
        for n in all.iter().filter(|n| n.kind() == "local_function_statement") {
            let Some(name) = field(*n, "name") else { continue };
            let word = self.word_of(name);
            let f = self.r.fun(word, None);
            let init = self.r.ex(E::Lambda(f));
            self.r.declare(Var { name: word, def: None, ty: None, init: Some(init), how: How::Plain });
            funs.push(f);
        }
        let mut funs = funs.into_iter();
        for n in all {
            if n.kind() == "local_function_statement" {
                if let Some(f) = funs.next() {
                    let mods = self.mods(n);
                    self.attributes(n);
                    (self.r.n.funs[f as usize].has_body, self.r.n.funs[f as usize].is_async) = (true, mods.is_async);
                    let body = field(n, "body");
                    self.function(n, f, body, None);
                }
            } else {
                self.stmt(n);
            }
        }
    }

    fn locals(&mut self, vd: Node) {
        let ty = field(vd, "type").filter(|t| t.kind() != "implicit_type").map(|t| self.type_(t));
        for v in children(vd).into_iter().filter(|c| c.kind() == "variable_declarator") {
            let Some(name) = field(v, "name") else { continue };
            let value = kids(v).into_iter().rfind(|c| c.id() != name.id());
            // `const string X = nameof(X);`
            if value.is_some_and(|x| self.r.say(x).strip_prefix("nameof(").is_some_and(|r| r.strip_suffix(')') == Some(self.r.say(name)))) {
                self.local(name, ty, None);
            }
            let init = value.map(|x| match ty {
                Some(t) => self.value(x, Wanted::Ty(t)),
                None => self.expr(x),
            });
            self.local(name, ty, init);
        }
    }

    fn local(&mut self, name: Node, ty: Option<Ix>, init: Option<Ix>) {
        let word = self.word_of(name);
        if self.r.say(name) != "_" {
            self.r.declare(Var { name: word, def: None, ty, init, how: How::Plain });
        }
    }

    fn stmt(&mut self, n: Node) {
        match n.kind() {
            "block" => self.block(|c| c.statements(children(n))),
            "local_declaration_statement" | "fixed_statement" | "using_statement" | "for_statement" => {
                let own = n.kind() != "local_declaration_statement";
                let go = |c: &mut Self| {
                    for x in kids(n) {
                        match x.kind() {
                            "variable_declaration" => c.locals(x),
                            "modifier" => {}
                            _ => c.stmt(x),
                        }
                    }
                };
                if own { self.block(go) } else { go(self) }
            }
            "local_function_statement" => self.block(|c| c.statements(vec![n])),
            "foreach_statement" => self.block(|c| {
                let over = field(n, "right").map(|x| c.expr(x));
                let each = c.r.ex(E::Each(over.unwrap_or(0)));
                c.used(over.unwrap_or(0));
                if let Some(l) = field(n, "left") {
                    let ty = field(n, "type").filter(|t| t.kind() != "implicit_type").map(|t| c.type_(t));
                    match l.kind() {
                        "identifier" if field(n, "type").is_some() => c.local(l, ty, Some(each)),
                        _ => c.take_apart(l, each),
                    }
                }
                if let Some(b) = field(n, "body") {
                    c.stmt(b);
                }
            }),
            "catch_clause" => self.block(|c| {
                for x in kids(n) {
                    if x.kind() == "catch_declaration" {
                        let ty = field(x, "type").map(|t| c.type_(t));
                        if let Some(name) = field(x, "name") {
                            c.local(name, ty, None);
                        }
                    } else {
                        c.stmt(x);
                    }
                }
            }),
            "return_statement" => {
                for x in kids(n) {
                    let e = self.expr(x);
                    if let Some(f) = self.r.at().fun {
                        self.r.n.funs[f as usize].gives.push(e);
                        self.wants(e, Wanted::Ret(f));
                    }
                }
            }
            "yield_statement" => {
                for x in kids(n) {
                    self.expr(x);
                }
                // It gives a row of things, whatever else is returned.
                if let Some(f) = self.r.at().fun {
                    self.r.n.funs[f as usize].gives.push(0);
                }
            }
            "switch_statement" => {
                let on = field(n, "value").map_or(0, |v| self.expr(v));
                // What one section declares the next ones see.
                self.block(|c| {
                    for s in field(n, "body").map(children).into_iter().flatten() {
                        let mut rest = vec![];
                        for x in kids(s) {
                            match x.kind() {
                                k if k.ends_with("_pattern") || k == "discard" => c.pattern(x, on),
                                "when_clause" => c.stmt(x),
                                k if k.ends_with("_statement") || k == "block" => rest.push(x),
                                _ => _ = c.expr(x),
                            }
                        }
                        c.statements(rest);
                    }
                });
            }
            "goto_statement" => {
                if has(n, "case") {
                    kids(n).into_iter().for_each(|x| _ = self.expr(x));
                }
            }
            "labeled_statement" => kids(n).into_iter().skip(1).for_each(|c| self.stmt(c)),
            "break_statement" | "continue_statement" | "empty_statement" | "preproc_region" | "preproc_endregion" => {}
            k if k.ends_with("_statement") || matches!(k, "finally_clause" | "when_clause" | "catch_filter_clause") => {
                let asks = field(n, "condition").map(|c| c.id());
                for c in kids(n) {
                    if Some(c.id()) == asks {
                        let c = self.expr(c);
                        self.used(c);
                    } else {
                        self.stmt(c);
                    }
                }
            }
            _ => _ = self.expr(n),
        }
    }

    /// Declares, or assigns, the parts of `on`.
    fn take_apart(&mut self, n: Node, on: Ix) {
        match n.kind() {
            "declaration_expression" => {
                let ty = field(n, "type").filter(|t| t.kind() != "implicit_type").map(|t| self.type_(t));
                match (field(n, "name"), child(n, "parenthesized_variable_designation")) {
                    (Some(name), _) => self.local(name, ty, Some(on)),
                    (_, Some(d)) => self.named_by(d, on),
                    _ => {}
                }
            }
            "tuple_expression" => {
                for (i, a) in children(n).into_iter().filter(|c| c.kind() == "argument").enumerate() {
                    let part = self.r.ex(E::Part(on, i as u32));
                    if let Some(x) = kids(a).into_iter().last() {
                        self.take_apart(x, part);
                    }
                }
            }
            _ => _ = self.expr(n),
        }
    }

    /// `x` or `(x, (y, _))` after a type or `var`.
    fn named_by(&mut self, n: Node, on: Ix) {
        match n.kind() {
            "identifier" => self.local(n, None, Some(on)),
            "parenthesized_variable_designation" => {
                for (i, c) in children(n).into_iter().enumerate() {
                    let part = self.r.ex(E::Part(on, i as u32));
                    self.named_by(c, part);
                }
            }
            _ => {}
        }
    }

    /// What `on` is matched with.
    fn pattern(&mut self, n: Node, on: Ix) {
        let ty = field(n, "type").filter(|t| t.kind() != "implicit_type");
        // The name it is given, or the names of its parts.
        let name = field(n, "name").or_else(|| child(n, "parenthesized_variable_designation"));
        match n.kind() {
            "declaration_pattern" | "recursive_pattern" => {
                let on = match ty.map(|t| self.type_(t)) {
                    Some(t) => self.r.ex(E::As(t)),
                    None => self.r.ex(E::Or(on, 0)),
                };
                for c in children(n) {
                    match c.kind() {
                        "positional_pattern_clause" => {
                            for (i, s) in children(c).into_iter().enumerate() {
                                let part = self.r.ex(E::Part(on, i as u32));
                                kids(s).into_iter().last().into_iter().for_each(|p| self.pattern(p, part));
                            }
                        }
                        "property_pattern_clause" => {
                            for s in children(c) {
                                let cs = kids(s);
                                let e = match &cs[..] {
                                    [key, _] => self.below(*key, on),
                                    _ => 0,
                                };
                                cs.last().into_iter().for_each(|p| self.pattern(*p, e));
                            }
                        }
                        k if k.ends_with("_pattern") => self.pattern(c, on),
                        _ => {}
                    }
                }
                name.into_iter().for_each(|d| self.named_by(d, on));
            }
            "var_pattern" => {
                let d = name.or_else(|| children(n).into_iter().find(|c| c.kind() != "implicit_type"));
                d.into_iter().for_each(|d| self.named_by(d, on));
            }
            "type_pattern" => ty.into_iter().for_each(|t| _ = self.type_(t)),
            "list_pattern" => {
                let each = self.r.ex(E::Each(on));
                for c in children(n).into_iter().filter(|c| Some(c.id()) != name.map(|n| n.id())) {
                    match c.kind() {
                        "slice_pattern" => children(c).into_iter().for_each(|c| self.pattern(c, on)),
                        _ => self.pattern(c, each),
                    }
                }
                name.into_iter().for_each(|d| self.named_by(d, on));
            }
            "constant_pattern" => {
                for c in kids(n) {
                    match c.kind() {
                        "generic_name" => _ = self.type_(c),
                        _ => _ = self.expr(c),
                    }
                }
            }
            "relational_pattern" => kids(n).into_iter().for_each(|c| _ = self.expr(c)),
            "discard" => {}
            _ => children(n).into_iter().for_each(|c| self.pattern(c, on)),
        }
    }

    /// `A.B` read as members of `on`.
    fn below(&mut self, n: Node, on: Ix) -> Ix {
        match n.kind() {
            "member_access_expression" => {
                let (Some(o), Some(m)) = (field(n, "expression"), field(n, "name")) else { return 0 };
                let o = self.below(o, on);
                let o = self.r.ex(E::Or(o, 0));
                self.member(o, m, RefKind::Use)
            }
            "identifier" => self.member(on, n, RefKind::Use),
            _ => 0,
        }
    }

    // ── Expressions ───────────────────────────────────────────────────────

    /// The call of `on` with these arguments, and how many they are.
    fn call(&mut self, on: Ix, list: Node, targs: Vec<Ix>) -> (Ix, usize) {
        let (xs, names, outs) = self.args(list);
        let e = self.r.ex(E::Call(on, xs.clone().into(), targs.into()));
        (self.called(e, &xs, names, outs), xs.len())
    }

    fn called(&mut self, e: Ix, xs: &[Ix], names: Vec<Name>, outs: Vec<(Ix, u32)>) -> Ix {
        for (i, x) in xs.iter().enumerate() {
            self.wants(*x, Wanted::Arg(e, i as u32));
        }
        for (v, i) in outs {
            if v == u32::MAX {
                *self.r.n.outs.entry(e).or_default() |= 1 << i.min(63);
                continue;
            }
            let init = self.r.ex(E::Out(e, i));
            self.r.n.vars[v as usize].init = Some(init);
        }
        self.name_args(e, names);
        e
    }

    /// The arguments, the names they are given, and those of `out var x`: the variable and its place.
    fn args(&mut self, n: Node) -> (Vec<Ix>, Vec<Name>, Vec<(Ix, u32)>) {
        let (mut xs, mut names, mut outs) = (vec![], vec![], vec![]);
        for a in children(n).into_iter().filter(|c| c.kind() == "argument") {
            if has(a, "out") {
                outs.push((u32::MAX, xs.len() as u32));
            }
            let key = field(a, "name");
            names.push(key.map_or(0, |k| self.word_of(k)));
            let Some(x) = kids(a).into_iter().rfind(|c| Some(c.id()) != key.map(|k| k.id())) else { continue };
            if x.kind() == "declaration_expression" && field(x, "name").is_some() {
                let (Some(name), ty) = (field(x, "name"), field(x, "type").filter(|t| t.kind() != "implicit_type")) else { continue };
                let ty = ty.map(|t| self.type_(t));
                xs.push(ty.map_or(0, |t| self.r.ex(E::As(t))));
                if self.r.say(name) != "_" {
                    let word = self.word_of(name);
                    let v = self.r.declare(Var { name: word, def: None, ty, init: None, how: How::Plain });
                    outs.push((v, xs.len() as u32 - 1));
                }
                continue;
            }
            xs.push(self.expr(x));
        }
        (xs, names, outs)
    }

    /// The value of this is used right there.
    fn used(&mut self, e: Ix) {
        if let E::Name(..) | E::Member(..) = self.r.n.exs[e as usize] {
            self.r.n.values.push(e);
        }
    }

    fn wants(&mut self, e: Ix, w: Wanted) {
        match self.r.n.exs[e as usize].clone() {
            E::Lambda(f) => self.r.n.funs[f as usize].wanted = Some(w),
            // `a ? b : new(..)` makes one of what `b` is.
            E::Any(xs) => {
                let n = &self.r.n;
                let made = |x: Ix| matches!(n.exs[x as usize], E::New(t, _) if matches!(n.tys[t as usize], T::Goal(_)));
                let says = |x: &Ix| !made(*x) && !matches!(n.exs[*x as usize], E::Lambda(_) | E::Prim(P::Nil) | E::As(0)) && *x != 0;
                let like = xs.iter().copied().find(says).map(Wanted::Like);
                let all: Vec<Wanted> = xs.iter().map(|x| like.filter(|_| made(*x)).unwrap_or(w)).collect();
                xs.iter().zip(all).for_each(|(x, w)| self.wants(*x, w));
            }
            E::Or(a, b) if b != 0 => {
                self.wants(a, w);
                self.wants(b, w);
            }
            E::Call(..) | E::New(..) | E::Name(..) | E::Member(..) => self.r.n.aims.push((e, w)),
            _ => {}
        }
    }

    fn word(&mut self, n: Node, kind: RefKind) -> Ix {
        let word = self.word_of(n);
        if let Some(v) = self.r.local(word) {
            return self.r.ex(E::Var(v));
        }
        if self.r.say(n) == "_" {
            return 0;
        }
        let e = self.r.ex(E::Name(word, self.r.scope));
        self.r.refer(kind, n, R::Ex(e), None);
        self.r.n.words.entry(word).or_insert_with(|| self.r.text.get(n.byte_range()).unwrap_or("").trim_start_matches('@').into());
        e
    }

    fn member(&mut self, on: Ix, name: Node, kind: RefKind) -> Ix {
        let id = child(name, "identifier").unwrap_or(name);
        // `Outer.Inner<T>`, or `x.Make<T>` handed on.
        let mut word = self.word_of(id);
        if name.kind() == "generic_name" {
            child(name, "type_argument_list").map(children).into_iter().flatten().for_each(|t| _ = self.type_(t));
            if name
                .parent()
                .is_some_and(|p| p.kind() == "member_access_expression" && field(p, "expression").is_none_or(|e| e.id() != name.id()))
                && name.parent().and_then(|p| p.parent()).is_some_and(|p| p.kind() == "member_access_expression")
            {
                word = nm(&self.full(name));
            }
        }
        let e = self.r.ex(E::Member(on, word));
        self.r.refer(kind, id, R::Ex(e), None);
        e
    }

    /// What comes before a `.`: here a name may be that of a type.
    fn object(&mut self, n: Node) -> Ix {
        match n.kind() {
            "predefined_type" | "generic_name" | "nullable_type" | "array_type" => {
                let t = self.type_(n);
                self.r.ex(E::Type(t))
            }
            "alias_qualified_name" => {
                let Some(name) = field(n, "name") else { return 0 };
                if name.kind() == "generic_name" {
                    let t = self.type_(n);
                    return self.r.ex(E::Type(t));
                }
                let word = self.word_of(name);
                let on = alias(self, n).map(|a| self.r.ex(E::Name(self.word_of(a), self.r.scope)));
                let e = self.r.ex(on.map_or(E::Name(word, 0), |on| E::Member(on, word)));
                self.r.refer(RefKind::Use, name, R::Ex(e), None);
                e
            }
            _ => self.expr(n),
        }
    }

    fn invocation(&mut self, n: Node) -> Ix {
        let (Some(f), Some(list)) = (field(n, "function"), field(n, "arguments")) else { return 0 };
        let name = match f.kind() {
            "identifier" | "generic_name" => f,
            "member_access_expression" | "member_binding_expression" | "qualified_name" | "alias_qualified_name" => {
                let Some(m) = field(f, "name") else { return 0 };
                m
            }
            _ => {
                let on = self.expr(f);
                return self.call(on, list, vec![]).0;
            }
        };
        let id = child(name, "identifier").unwrap_or(name);
        let word = self.word_of(id);
        if f.kind() == "identifier" {
            if let Some(v) = self.r.local(word) {
                let on = self.r.ex(E::Var(v));
                return self.call(on, list, vec![]).0;
            }
            if self.r.say(f) == "nameof" {
                // On a member, it may be one of its parameters.
                let word = child(list, "argument").and_then(|a| child(a, "identifier"));
                if word.is_some() && std::iter::successors(n.parent(), |p| p.parent()).any(|p| p.kind() == "attribute") {
                    return self.r.ex(E::Prim(P::Str));
                }
                if let Some(g) = child(list, "argument").and_then(|a| child(a, "generic_name")) {
                    _ = self.type_(g);
                } else {
                    self.args(list);
                }
                return self.r.ex(E::Prim(P::Str));
            }
        }
        let on = match f.kind() {
            "identifier" | "generic_name" => {
                if let Some(v) = self.r.local(word) {
                    self.r.ex(E::Var(v))
                } else {
                    self.r.ex(E::Name(word, self.r.scope))
                }
            }
            "member_binding_expression" => self.r.ex(E::Member(self.on, word)),
            _ => {
                let o = field(f, "expression").or_else(|| field(f, "qualifier"));
                let o = o.map_or(0, |o| self.object(o));
                self.r.ex(E::Member(o, word))
            }
        };
        let targs: Vec<Ix> = child(name, "type_argument_list").map(children).into_iter().flatten().map(|t| self.type_(t)).collect();
        let (e, len) = self.call(on, list, targs);
        if !matches!(self.r.n.exs[on as usize], E::Var(_)) {
            self.r.refer(RefKind::Call, id, R::Call(e), Some(len));
        }
        e
    }

    /// `{ A = 1, B = { C = 2 }, x, { k, v }, [i] = 3 }` after what makes `on`.
    fn initializer(&mut self, n: Node, on: Ix) {
        for x in kids(n) {
            match x.kind() {
                "assignment_expression" | "with_initializer" => {
                    let l = field(x, "left").or_else(|| child(x, "identifier"));
                    let r = field(x, "right").or_else(|| kids(x).into_iter().rfind(|c| Some(c.id()) != l.map(|l| l.id())));
                    let (Some(l), Some(r)) = (l, r) else { continue };
                    let e = match l.kind() {
                        "identifier" => {
                            let e = self.member(on, l, RefKind::Use);
                            self.used(e);
                            e
                        }
                        "element_binding_expression" | "bracketed_argument_list" => {
                            let (xs, ..) = self.args(l);
                            self.r.ex(E::Index(on, xs.into()))
                        }
                        _ => {
                            self.expr(l);
                            0
                        }
                    };
                    match r.kind() {
                        "initializer_expression" => self.initializer(r, e),
                        _ => _ = self.value(r, Wanted::Like(e)),
                    }
                }
                "initializer_expression" => {
                    let xs: Vec<Ix> = kids(x).into_iter().map(|c| self.expr(c)).collect();
                    self.add(on, xs);
                }
                _ => {
                    let e = self.expr(x);
                    self.add(on, vec![e]);
                }
            }
        }
    }

    /// Where one goes that is put in a collection as it is made.
    fn add(&mut self, on: Ix, xs: Vec<Ix>) {
        if xs.iter().any(|x| matches!(self.r.n.exs[*x as usize], E::Lambda(_) | E::New(..) | E::Name(..) | E::Member(..) | E::Any(_))) {
            let add = self.r.ex(E::Member(on, nm("Add")));
            let e = self.r.ex(E::Call(add, xs.clone().into(), [].into()));
            self.called(e, &xs, vec![], vec![]);
        }
    }

    fn expr(&mut self, n: Node) -> Ix {
        match n.kind() {
            "identifier" => self.word(n, RefKind::Use),
            "generic_name" => {
                // A type, or a function handed on.
                let id = child(n, "identifier").unwrap_or(n);
                child(n, "type_argument_list").map(children).into_iter().flatten().for_each(|t| _ = self.type_(t));
                self.word(id, RefKind::Use)
            }
            "this" => self.r.ex(E::This(self.r.scope)),
            "base" => self.r.ex(E::Super(self.r.scope)),
            "string_literal" | "verbatim_string_literal" | "raw_string_literal" => {
                let text = self.r.say(n);
                if text.ends_with("u8") { 0 } else { self.r.ex(E::Prim(P::Str)) }
            }
            "interpolated_string_expression" => {
                for i in children(n).into_iter().filter(|c| c.kind() == "interpolation") {
                    children(i).into_iter().filter(|c| !c.kind().starts_with("interpolation_")).for_each(|c| _ = self.expr(c));
                }
                self.r.ex(E::Prim(P::Str))
            }
            "character_literal" => self.r.ex(E::Prim(P::Char)),
            "boolean_literal" => self.r.ex(E::Prim(P::Bool)),
            "null_literal" => self.r.ex(E::Prim(P::Nil)),
            "integer_literal" => {
                let s = self.r.say(n).to_ascii_lowercase();
                let p = match (s.trim_end_matches(['u', 'l']).len(), &s) {
                    (k, s) if k + 2 == s.len() => 7,
                    (_, s) if s.ends_with('l') => 6,
                    (_, s) if s.ends_with('u') => 5,
                    (_, s) if s.starts_with("0x") || s.starts_with("0b") || s.len() > 9 => return self.r.ex(E::Prim(P::Num(wide(s)))),
                    _ => INT,
                };
                self.r.ex(E::Prim(P::Num(p)))
            }
            "real_literal" => {
                let p = match self.r.say(n).bytes().last() {
                    Some(b'f' | b'F') => 10,
                    Some(b'm' | b'M') => 12,
                    _ => DOUBLE,
                };
                self.r.ex(E::Prim(P::Num(p)))
            }
            "parenthesized_expression" | "checked_expression" | "unsafe_expression" | "ref_expression" => {
                kids(n).into_iter().last().map_or(0, |c| self.expr(c))
            }
            "member_access_expression" | "qualified_name" => {
                let o = field(n, "expression").or_else(|| field(n, "qualifier"));
                let (Some(o), Some(f)) = (o, field(n, "name")) else { return 0 };
                let on = self.object(o);
                self.member(on, f, RefKind::Use)
            }
            "alias_qualified_name" => self.object(n),
            "member_binding_expression" => {
                let on = self.on;
                field(n, "name").map_or(0, |f| self.member(on, f, RefKind::Use))
            }
            "element_binding_expression" | "bracketed_argument_list" => {
                let on = self.on;
                let (xs, ..) = self.args(n);
                self.r.ex(E::Index(on, xs.into()))
            }
            "conditional_access_expression" => {
                let Some(c) = field(n, "condition") else { return 0 };
                let on = self.expr(c);
                let on = self.r.ex(E::Or(on, 0));
                let was = std::mem::replace(&mut self.on, on);
                let e = kids(n).into_iter().rfind(|k| k.id() != c.id()).map_or(0, |b| self.expr(b));
                self.on = was;
                if e == 0 { 0 } else { self.r.ex(E::Soft(e)) }
            }
            "invocation_expression" => self.invocation(n),
            "element_access_expression" => {
                let on = field(n, "expression").map_or(0, |o| self.expr(o));
                let (xs, ..) = field(n, "subscript").map_or(Default::default(), |s| self.args(s));
                self.r.ex(E::Index(on, xs.into()))
            }
            "object_creation_expression" => {
                let Some(tn) = field(n, "type") else { return 0 };
                let before = self.r.f.refs.len();
                let t = self.type_as(tn, RefKind::New);
                let (xs, names, outs) = field(n, "arguments").map_or(Default::default(), |a| self.args(a));
                let e = self.r.ex(E::New(t, xs.clone().into()));
                self.called(e, &xs, names, outs);
                self.made_by(before, e, xs.len());
                if let Some(i) = field(n, "initializer") {
                    self.initializer(i, e);
                }
                e
            }
            "implicit_object_creation_expression" => {
                let (xs, names, outs) = child(n, "argument_list").map_or(Default::default(), |a| self.args(a));
                let e = self.r.n.exs.len() as u32;
                let t = self.r.ty(T::Goal(e));
                let e = self.r.ex(E::New(t, xs.clone().into()));
                self.called(e, &xs, names, outs);
                if let Some(at) = n.child(0) {
                    self.r.refer(RefKind::New, at, R::New(e), Some(xs.len()));
                }
                if let Some(i) = child(n, "initializer_expression") {
                    self.initializer(i, e);
                }
                e
            }
            "anonymous_object_creation_expression" => {
                let t = self.r.type_(nm("(anonymous)"), None, Sort::Class);
                let mut c = n.walk();
                let all: Vec<Node> = n.children(&mut c).filter(|c| !c.is_extra()).collect();
                let mut i = 0;
                while i < all.len() {
                    let x = all[i];
                    i += 1;
                    if !x.is_named() && !matches!(x.kind(), "this" | "base") {
                        continue;
                    }
                    let (name, value) = match all.get(i) {
                        Some(eq) if eq.kind() == "=" && i + 1 < all.len() => {
                            i += 2;
                            (Some(x), all[i - 1])
                        }
                        _ => (None, x),
                    };
                    let e = self.expr(value);
                    // `new { x.Name }`
                    let mut last = value;
                    while name.is_none() && last.kind() != "identifier" {
                        let Some(l) = field(last, "name")
                            .or_else(|| kids(last).into_iter().last().filter(|_| last.kind() == "conditional_access_expression"))
                        else {
                            break;
                        };
                        last = l;
                    }
                    let word = self.word_of(name.unwrap_or(last));
                    let v = self.r.var(Var { name: word, def: None, ty: None, init: Some(e), how: How::Plain });
                    self.r.member(t, word, What::Var(v), false);
                }
                self.r.ex(E::Made(t))
            }
            "array_creation_expression" | "stackalloc_expression" => {
                let Some(tn) = field(n, "type") else { return 0 };
                let t = self.type_(tn);
                if let Some(i) = child(n, "initializer_expression")
                    && let T::Array(of) = self.r.n.tys[t as usize]
                {
                    self.items(i, Wanted::Ty(of));
                }
                if n.kind() == "stackalloc_expression" { 0 } else { self.r.ex(E::As(t)) }
            }
            "implicit_array_creation_expression" | "implicit_stackalloc_expression" => {
                let xs = child(n, "initializer_expression").map_or(vec![], |i| self.items(i, Wanted::Like(0)));
                let xs = self.r.ex(E::Any(xs.into()));
                if n.kind() == "implicit_stackalloc_expression" { 0 } else { self.r.ex(E::Array(xs)) }
            }
            "initializer_expression" => {
                self.items(n, Wanted::Like(0));
                0
            }
            "collection_expression" => {
                fn elements<'t>(n: Node<'t>, out: &mut Vec<Node<'t>>) {
                    for c in kids(n) {
                        match c.kind() {
                            "collection_element" | "expression_element" | "spread_element" | "with_element" => elements(c, out),
                            _ => out.push(c),
                        }
                    }
                }
                let mut all = vec![];
                elements(n, &mut all);
                all.into_iter().for_each(|c| _ = self.expr(c));
                self.r.ex(E::Of(nm(LIST), [].into()))
            }
            "argument_list" => {
                self.args(n);
                0
            }
            "tuple_expression" => {
                let args: Vec<Node> = children(n).into_iter().filter(|c| c.kind() == "argument").collect();
                let (mut xs, mut names) = (vec![], vec![]);
                for a in args {
                    let key = field(a, "name");
                    let Some(x) = kids(a).into_iter().rfind(|c| Some(c.id()) != key.map(|k| k.id())) else { continue };
                    let said = match x.kind() {
                        "identifier" => Some(x),
                        "member_access_expression" => field(x, "name"),
                        _ => None,
                    };
                    names.push(key.or(said).map_or(0, |k| self.word_of(k)));
                    xs.push(self.expr(x));
                }
                self.r.ex(E::Tuple(xs.into(), names.into()))
            }
            "declaration_expression" => {
                self.take_apart(n, 0);
                0
            }
            "cast_expression" => {
                let t = field(n, "type").map_or(0, |t| self.type_(t));
                if let Some(v) = field(n, "value") {
                    self.value(v, Wanted::Ty(t));
                }
                self.r.ex(E::As(t))
            }
            "as_expression" => {
                if let Some(l) = field(n, "left") {
                    self.expr(l);
                }
                let t = field(n, "right").map_or(0, |t| self.type_(t));
                self.r.ex(E::As(t))
            }
            "is_expression" => {
                if let Some(l) = field(n, "left") {
                    self.expr(l);
                }
                // What is said to be a type may be a constant.
                if let Some(r) = field(n, "right") {
                    match r.kind() {
                        "identifier" | "qualified_name" => _ = self.expr(r),
                        _ => _ = self.type_(r),
                    }
                }
                self.r.ex(E::Prim(P::Bool))
            }
            "is_pattern_expression" => {
                let on = field(n, "expression").map_or(0, |x| self.expr(x));
                if let Some(p) = field(n, "pattern") {
                    self.pattern(p, on);
                }
                self.r.ex(E::Prim(P::Bool))
            }
            "default_expression" => match field(n, "type") {
                Some(t) => {
                    let t = self.type_(t);
                    self.r.ex(E::As(t))
                }
                // Something, of a type that only the place it goes to says.
                None => self.r.ex(E::As(0)),
            },
            "typeof_expression" | "sizeof_expression" => {
                field(n, "type").into_iter().for_each(|t| _ = self.type_(t));
                if n.kind() == "sizeof_expression" {
                    return self.r.ex(E::Prim(P::Num(INT)));
                }
                self.r.ex(E::Of(nm("Type"), [].into()))
            }
            "conditional_expression" => {
                if let Some(c) = field(n, "condition") {
                    let c = self.expr(c);
                    self.used(c);
                }
                let xs: Vec<Ix> = ["consequence", "alternative"].iter().filter_map(|f| field(n, f)).map(|c| self.expr(c)).collect();
                self.r.ex(E::Any(xs.into()))
            }
            "switch_expression" => {
                let cs = kids(n);
                let on = cs.first().map_or(0, |v| self.expr(*v));
                let mut gives = vec![];
                for arm in cs.into_iter().filter(|c| c.kind() == "switch_expression_arm") {
                    self.block(|c| {
                        let parts = kids(arm);
                        for (i, x) in parts.iter().enumerate() {
                            match x.kind() {
                                _ if i == 0 => c.pattern(*x, on),
                                "when_clause" => c.stmt(*x),
                                "throw_expression" => _ = c.expr(*x),
                                _ => {
                                    let e = c.expr(*x);
                                    gives.push(e);
                                }
                            }
                        }
                    });
                }
                self.r.ex(E::Any(gives.into()))
            }
            "assignment_expression" => {
                let (Some(l), Some(r)) = (field(n, "left"), field(n, "right")) else { return 0 };
                if matches!(l.kind(), "declaration_expression" | "tuple_expression") {
                    let v = self.expr(r);
                    self.take_apart(l, v);
                    return v;
                }
                let l = self.expr(l);
                self.used(l);
                self.value(r, Wanted::Like(l));
                if has(n, "??=") { self.r.ex(E::Or(l, 0)) } else { l }
            }
            "prefix_unary_expression" | "postfix_unary_expression" => {
                let x = kids(n).into_iter().last().map_or(0, |c| self.expr(c));
                let s = self.r.say(n);
                if !s.starts_with('&') && !s.ends_with('!') {
                    self.used(x);
                }
                match n.kind() {
                    "prefix_unary_expression" if s.starts_with('!') => self.r.ex(E::Prim(P::Bool)),
                    "prefix_unary_expression" if s.starts_with(['*', '&', '^']) => 0,
                    "prefix_unary_expression" if s.starts_with(['-', '~', '+']) && !s.starts_with("--") && !s.starts_with("++") => {
                        self.r.ex(E::Sum(x, x))
                    }
                    _ => x,
                }
            }
            "binary_expression" => {
                let l = field(n, "left").map_or(0, |c| self.expr(c));
                let r = field(n, "right").map_or(0, |c| self.expr(c));
                let op = field(n, "operator").map_or("", |o| self.r.say(o));
                // Functions can be compared with one another and added up.
                let number = |c: &Self, e: Ix| matches!(c.r.n.exs[e as usize], E::Prim(p) if p != P::Nil);
                let all = !matches!(op, "==" | "!=" | "+" | "-" | "??");
                if op != "??" && (all || number(self, r)) {
                    self.used(l);
                }
                if op != "??" && (all || number(self, l)) {
                    self.used(r);
                }
                match op {
                    "==" | "!=" | "<" | ">" | "<=" | ">=" | "&&" | "||" => self.r.ex(E::Prim(P::Bool)),
                    "<<" | ">>" | ">>>" => self.r.ex(E::Sum(l, l)),
                    "??" if r != 0 => {
                        self.wants(r, Wanted::Like(l));
                        self.r.ex(E::Or(l, r))
                    }
                    "??" => self.r.ex(E::Or(l, 0)),
                    _ => self.r.ex(E::Sum(l, r)),
                }
            }
            "await_expression" => {
                let x = kids(n).into_iter().last().map_or(0, |c| self.expr(c));
                self.r.ex(E::Await(x))
            }
            "with_expression" => {
                let on = kids(n).into_iter().next().map_or(0, |c| self.expr(c));
                self.initializer_of(n, on);
                on
            }
            "lambda_expression" | "anonymous_method_expression" => self.lambda(n),
            "query_expression" => self.block(|c| c.query(n)),
            "range_expression" => {
                kids(n).into_iter().for_each(|c| _ = self.expr(c));
                0
            }
            "throw_expression" => {
                kids(n).into_iter().for_each(|c| _ = self.expr(c));
                0
            }
            "predefined_type" | "nullable_type" | "array_type" | "tuple_type" | "pointer_type" => {
                let t = self.type_(n);
                self.r.ex(E::Type(t))
            }
            "modifier" | "implicit_type" | "ERROR" => 0,
            k if is_type(k) || k == "attribute_list" => 0,
            k if k.ends_with("_statement") || k == "block" => {
                self.stmt(n);
                0
            }
            _ => {
                kids(n).into_iter().for_each(|c| _ = self.expr(c));
                0
            }
        }
    }

    fn initializer_of(&mut self, n: Node, on: Ix) {
        // The first is what is copied.
        for x in kids(n).into_iter().skip(1).filter(|c| c.kind() == "with_initializer") {
            let Some(l) = child(x, "identifier") else { continue };
            let e = self.member(on, l, RefKind::Use);
            if let Some(r) = kids(x).into_iter().rfind(|c| c.id() != l.id()) {
                self.value(r, Wanted::Like(e));
            }
        }
    }

    /// `{ a, { b, c } }` of an array.
    fn items(&mut self, n: Node, w: Wanted) -> Vec<Ix> {
        let one = |c: &mut Self, x: Node| if x.kind() == "initializer_expression" { _ = c.items(x, w) } else { _ = c.value(x, w) };
        let mut out = vec![];
        for x in kids(n) {
            match x.kind() {
                "initializer_expression" => one(self, x),
                _ => out.push(self.value(x, w)),
            }
        }
        out
    }

    fn lambda(&mut self, n: Node) -> Ix {
        let f = self.r.fun(nm("(lambda)"), None);
        let scope = Scope { fun: Some(f), ..self.r.at() };
        let any = n.kind() == "anonymous_method_expression" && field(n, "parameters").is_none();
        self.inside(scope, |c| {
            c.block(|c| {
                c.r.n.funs[f as usize].is_async = c.mods(n).is_async;
                c.attributes(n);
                if let Some(t) = field(n, "type") {
                    let t = c.type_(t);
                    c.r.n.funs[f as usize].ret = Some(t).filter(|t| *t != 0);
                }
                let bare: Vec<Node> = children(n).into_iter().filter(|c| c.kind() == "implicit_parameter").collect();
                if let Some(ps) = field(n, "parameters").filter(|p| p.kind() == "parameter_list") {
                    c.params(ps, f);
                } else {
                    let mut vs = vec![];
                    for (i, p) in bare.iter().enumerate() {
                        let word = c.word_of(*p);
                        vs.push(c.r.declare(Var { name: word, def: None, ty: None, init: None, how: How::Param(f, i as u32) }));
                    }
                    (c.r.n.funs[f as usize].required, c.r.n.funs[f as usize].params) = (vs.len() as u32, vs);
                }
                let Some(b) = field(n, "body").or_else(|| child(n, "block")) else { return };
                if b.kind() == "block" {
                    c.r.n.funs[f as usize].has_body = true;
                    c.r.n.funs[f as usize].throws =
                        children(b).last().is_some_and(|l| matches!(l.kind(), "throw_statement" | "while_statement" | "for_statement"));
                    c.stmt(b);
                    let ends = c.way(b).ends;
                    let fun = &mut c.r.n.funs[f as usize];
                    fun.throws |= fun.gives.is_empty() && !ends;
                } else {
                    let e = c.expr(b);
                    let fun = &mut c.r.n.funs[f as usize];
                    fun.does = matches!(
                        b.kind(),
                        "invocation_expression"
                            | "object_creation_expression"
                            | "implicit_object_creation_expression"
                            | "assignment_expression"
                            | "postfix_unary_expression"
                            | "prefix_unary_expression"
                            | "await_expression"
                            | "conditional_access_expression"
                            | "throw_expression"
                    );
                    fun.throws = b.kind() == "throw_expression";
                    fun.gives.push(e);
                    c.wants(e, Wanted::Ret(f));
                }
            })
        });
        if any { 0 } else { self.r.ex(E::Lambda(f)) }
    }

    fn query(&mut self, n: Node) -> Ix {
        let (mut src, mut made) = (0, 0);
        for c in kids(n) {
            let xs: Vec<Node> = kids(c);
            let name = field(c, "name");
            let ty = field(c, "type");
            let of = |x: &Node| Some(x.id()) != name.map(|n| n.id()) && Some(x.id()) != ty.map(|n| n.id());
            match c.kind() {
                "from_clause" => {
                    let over = xs.into_iter().rfind(|x| of(x)).map_or(0, |x| self.expr(x));
                    let ty = ty.map(|t| self.type_(t));
                    if src == 0 {
                        src = over;
                    }
                    let each = self.r.ex(E::Each(over));
                    name.into_iter().for_each(|n| self.local(n, ty, Some(each)));
                }
                "let_clause" => {
                    let v = xs.into_iter().rfind(|x| of(x)).map_or(0, |x| self.expr(x));
                    name.into_iter().for_each(|n| self.local(n, None, Some(v)));
                }
                "join_clause" => {
                    let into = child(c, "join_into_clause").and_then(|i| field(i, "name"));
                    let ty = ty.map(|t| self.type_(t));
                    let parts: Vec<Node> = xs.into_iter().filter(|x| of(x) && x.kind() != "join_into_clause").collect();
                    let over = parts.first().map_or(0, |x| self.expr(*x));
                    let each = self.r.ex(E::Each(over));
                    let own = |c: &mut Self| {
                        name.into_iter().for_each(|n| c.local(n, ty, Some(each)));
                        parts.iter().skip(1).for_each(|x| _ = c.expr(*x));
                    };
                    match into {
                        Some(i) => {
                            self.block(own);
                            let all = self.r.ex(E::Of(nm("IEnumerable`1"), [each].into()));
                            self.local(i, None, Some(all));
                        }
                        None => own(self),
                    }
                }
                "select_clause" => made = xs.into_iter().last().map_or(0, |x| self.expr(x)),
                "group_clause" => {
                    let both: Vec<Ix> = xs.into_iter().map(|x| self.expr(x)).collect();
                    if let [what, by] = both[..] {
                        made = self.r.ex(E::Of(nm("IGrouping`2"), [by, what].into()));
                    }
                }
                // `into x`
                "identifier" => self.local(c, None, Some(made)),
                _ => xs.into_iter().for_each(|x| _ = self.expr(x)),
            }
        }
        self.r.ex(E::Query(src, made))
    }
}

/// Where a statement leads: to the next one, out of the loop or `switch` around it, or to
/// the next round of the loop.
#[derive(Debug, Clone, Copy, Default)]
struct Way {
    ends: bool,
    breaks: bool,
    again: bool,
}

impl Way {
    fn or(self, o: Way) -> Way {
        Way { ends: self.ends || o.ends, breaks: self.breaks || o.breaks, again: self.again || o.again }
    }

    fn and(self, o: Way) -> Way {
        Way { ends: self.ends && o.ends, breaks: self.breaks && o.breaks, again: self.again && o.again }
    }
}

/// Does it give one thing after the other, with `yield`, or jump about, with `goto`?
fn roams(n: Node) -> bool {
    match n.kind() {
        "yield_statement" => true,
        "goto_statement" => !has(n, "case") && !has(n, "default"),
        "local_function_statement" | "lambda_expression" | "anonymous_method_expression" => false,
        _ => children(n).into_iter().any(roams),
    }
}

/// Is `case n:` for one value out of very many?
fn is_constant(n: Node) -> bool {
    match n.kind() {
        "constant_pattern" => children(n).first().is_some_and(|c| is_constant(*c)),
        "member_access_expression" => true,
        k => k.ends_with("_literal") && k != "boolean_literal",
    }
}

/// The type of a number written without saying: the first of these with room for it.
fn wide(s: &str) -> u8 {
    let s: String = s.chars().filter(|c| *c != '_').collect();
    let n = match s.get(..2) {
        Some("0x") => u64::from_str_radix(&s[2..], 16),
        Some("0b") => u64::from_str_radix(&s[2..], 2),
        _ => s.parse(),
    };
    match n {
        Ok(n) if n <= i32::MAX as u64 => 4,
        Ok(n) if n <= u32::MAX as u64 => 5,
        Ok(n) if n <= i64::MAX as u64 => 6,
        _ => 7,
    }
}
