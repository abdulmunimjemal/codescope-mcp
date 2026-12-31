//! PHP source text -> [`FileFacts`]. The values a variable can hold are followed along the
//! ways through the code; the linker asks what they are.

use super::doc::{D, Parser, Tag, tags};
use super::*;
use mago_allocator::LocalArena;
use mago_span::{HasSpan, Span};
use mago_syntax::cst::*;

/// What a file imports under one name.
type Uses = FxHashMap<Name, Str>;

#[derive(Default, Clone)]
struct Space {
    /// `App\Model`, or nothing.
    path: String,
    classes: Uses,
    funs: Uses,
    consts: Uses,
}

/// A value, and when it was given.
#[derive(Clone, Copy)]
struct Held {
    ex: Ix,
    at: u32,
}

/// One known thing about a variable after a check: what it was, and what it is.
#[derive(Clone, Copy)]
struct Fact {
    path: Name,
    was: Ix,
    is: Ix,
}

type Facts = Vec<Fact>;

/// What a way through the code leaves behind: the new values, `None` for one dropped.
type Changes = Vec<(Name, Option<Ix>)>;

struct Loop {
    /// Values from before it count as of any round.
    since: u32,
    again: bool,
    seen: FxHashMap<Name, Ix>,
    exits: Vec<Changes>,
    mark: usize,
}

/// A use of a variable: name, where, and the arguments it is, if it is one.
struct Read {
    name: Name,
    pos: u32,
    end: u32,
    args: Option<(Ix, u32)>,
    from: Option<DefIx>,
    /// Nothing before it, and no round of a loop, gave it a value.
    early: bool,
}

#[derive(Default)]
struct Body {
    held: FxHashMap<Name, Held>,
    log: Vec<(Name, Option<Held>)>,
    clock: u32,
    loops: Vec<Loop>,
    /// `$x` -> the longer paths something is known of.
    below: FxHashMap<Name, Vec<Name>>,
    given: FxHashSet<Name>,
    /// Changed from elsewhere, too: `global $x`, `$y = &$x`.
    shared: FxHashSet<Name>,
    /// `self::$x`, `Foo::$x`
    statics: FxHashSet<Name>,
    reads: Vec<Read>,
    /// Variables may appear without being written out: `extract`, `include`, `$$x`.
    open: bool,
    /// Of the file, not of a function.
    top: bool,
    gives: Vec<Ix>,
    is_gen: bool,
    any_args: bool,
    fun: Ix,
}

/// How a way through the code ends.
#[derive(Clone, Copy, PartialEq)]
enum End {
    On,
    Gone,
    /// It ends with this call, which may not come back.
    Maybe(Ix),
}

struct Rd<'a> {
    text: &'a str,
    f: FileFacts,
    n: Php,
    lines: Vec<u32>,
    docs: Vec<(u32, u32)>,
    space: Space,
    from: Option<DefIx>,
    class: Option<Ix>,
    /// In a closure, whose `$this` may be another.
    bound: bool,
    body: Body,
    /// Only what others can see of it.
    outline: bool,
    is_test: bool,
    tparams: Vec<Vec<Name>>,
    /// `@phpstan-type Foo ..`
    typedefs: FxHashSet<Name>,
    quiet_vars: u32,
    /// Pest: the test that the call at hand declares.
    pest: Option<DefIx>,
    deep: u32,
}

fn s<'b>(b: &'b [u8]) -> &'b str {
    std::str::from_utf8(b).unwrap_or("")
}

fn low(n: &str) -> Name {
    key(n)
}

pub fn read(path: &str, text: &str, outline: bool) -> FileFacts {
    // Notes for an editor, in the shape of code.
    if path.contains(".phpstorm.meta.php") {
        return FileFacts { php: Some(Box::default()), ..FileFacts::default() };
    }
    let arena = LocalArena::new();
    let program = mago_syntax::parser::parse_file_content(&arena, mago_database::file::FileId::new(b"php"), text.as_bytes());
    let mut r = Rd {
        text,
        f: FileFacts::default(),
        n: Php { exs: vec![E::Unknown, E::Plain], tys: vec![T::Unknown, T::Plain, T::Nil], ..Php::default() },
        lines: std::iter::once(0).chain(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i as u32 + 1)).collect(),
        docs: vec![],
        space: Space::default(),
        from: None,
        class: None,
        bound: false,
        body: Body { top: true, ..Body::default() },
        outline,
        is_test: crate::extract::is_test_path(path),
        tparams: vec![],
        typedefs: FxHashSet::default(),
        quiet_vars: 0,
        pest: None,
        deep: 0,
    };
    for t in program.trivia.iter().filter(|t| t.kind.is_comment()) {
        let (a, b) = (t.span.start.offset, t.span.end.offset);
        if !outline {
            r.f.quiet.push((a, b));
            r.excuse(a, b);
        }
        if t.kind.is_docblock() {
            r.docs.push((a, b));
        }
    }
    if let Some(e) = program.errors.first() {
        r.f.parse_errors = program.errors.len() as u32;
        r.f.first_error = Some((r.line(e.span().start.offset), "this does not parse".into()));
    }
    for &(a, b) in &r.docs {
        for t in tags(text, a as usize, b as usize) {
            if matches!(t.name, "type" | "import-type") {
                let mut p = Parser::new(text, &t);
                p.skip();
                r.typedefs.insert(name(p.word().0));
                // `@phpstan-import-type Foo from Bar as Baz`
                if let Some((_, to)) = text[t.at..t.end].split_once(" as ") {
                    r.typedefs.insert(name(to.split_whitespace().next().unwrap_or("")));
                }
            }
        }
    }
    r.statements(program.statements.iter());
    r.settle();
    // `define($name, ..)` in a function of a library, whose inside was not read.
    // A test may hold a piece of code in a text, and run it.
    if r.is_test && text.matches("<?php").count() > 1 {
        r.n.asked.extend(super::composer::declared(text).iter().map(|n| key(n)));
    }
    r.n.binds = ["::bind(", "->bindTo(", "->call("].iter().any(|w| text.contains(w));
    // Mockery does it for its stand-ins alone.
    r.n.renames |= !text.contains("namespace Mockery\\")
        && text.match_indices("class_alias(").any(|(i, m)| text[i + m.len()..].trim_start().starts_with('$'));
    r.n.open |= outline && text.match_indices("define(").any(|(i, m)| text[i + m.len()..].trim_start().starts_with('$'));
    let n = std::mem::take(&mut r.n);
    r.f.php = Some(Box::new(n));
    r.f
}

impl<'a> Rd<'a> {
    // ── Small things ──────────────────────────────────────────────────────

    fn line(&self, pos: u32) -> u32 {
        self.lines.partition_point(|l| *l <= pos) as u32
    }

    /// Lines somebody marked as wrong on purpose.
    fn excuse(&mut self, a: u32, b: u32) {
        let t = self.text.get(a as usize..b as usize).unwrap_or("");
        if !t.contains("@p") {
            return;
        }
        // It may name what it is about, and that may be something this does not look at.
        let ours = ["otFound", "ndefined", "rgument", "ptional", "rivate", "rotected", "naccessible", "bstract", "nimplemented"];
        for mark in ["@phpstan-ignore ", "@psalm-suppress "] {
            if let Some((_, what)) = t.split_once(mark) {
                let what = what.split_whitespace().next().unwrap_or("");
                let named = if mark.contains("psalm") { !what.is_empty() } else { what.contains('.') };
                if named && !ours.iter().any(|o| t.contains(o)) {
                    return;
                }
            }
        }
        if t.contains("@phpstan-ignore-next-line") || t.contains("@psalm-suppress") || t.contains("@phan-suppress-next-line") {
            self.f.excused.push(self.line(b) + 1);
        } else if t.contains("@phpstan-ignore") || t.contains("@phan-suppress-current-line") {
            // On a line of its own it speaks of the next one.
            let start = self.lines[self.line(a) as usize - 1];
            let alone = self.text[start as usize..a as usize].trim().is_empty();
            self.f.excused.push(self.line(b) + (alone && !t.contains("ignore-line")) as u32);
        }
    }

    fn ex(&mut self, e: E) -> Ix {
        match e {
            E::Unknown => 0,
            E::Plain => 1,
            _ => {
                self.n.exs.push(e);
                self.n.exs.len() as u32 - 1
            }
        }
    }

    fn ty(&mut self, t: T) -> Ix {
        match t {
            T::Unknown => 0,
            T::Plain => 1,
            T::Nil => 2,
            _ => {
                self.n.tys.push(t);
                self.n.tys.len() as u32 - 1
            }
        }
    }

    fn any(&mut self, mut all: Vec<Ix>) -> Ix {
        let mut seen: Vec<Ix> = vec![];
        all.retain(|e| {
            !seen.contains(e) && {
                seen.push(*e);
                true
            }
        });
        match all.len() {
            0 => 0,
            1 => all[0],
            _ => self.ex(E::Any(all)),
        }
    }

    fn refer(&mut self, kind: RefKind, span: Span, r: R, argc: Option<u32>) {
        if self.outline {
            return;
        }
        let (a, b) = (span.start.offset, span.end.offset);
        self.refer_at(kind, a, b, r, argc);
    }

    fn refer_at(&mut self, kind: RefKind, a: u32, b: u32, r: R, argc: Option<u32>) {
        if self.outline {
            return;
        }
        let text = self.text.get(a as usize..b as usize).unwrap_or("");
        // Of `App\Foo` the last word is what is meant.
        let skip = text.rfind('\\').map_or(0, |i| i + 1);
        self.n.refs.push(r);
        self.n.within.push((self.class, self.bound));
        self.f.refs.push(Ref {
            target: Target::Nom(self.n.refs.len() as u32 - 1, name(&text[skip..])),
            kind,
            pos: a + skip as u32,
            line: self.line(a),
            argc: argc.map(|n| n.min(255) as u8),
            from: self.from,
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn def(
        &mut self,
        kind: Kind,
        word: &str,
        pos: u32,
        whole: Span,
        body: Option<u32>,
        owner: Option<DefIx>,
        exported: bool,
    ) -> Option<DefIx> {
        // Of a library only what can be called wrongly needs to be named.
        if self.outline && !matches!(kind, Kind::Function | Kind::Method | Kind::Class) {
            return None;
        }
        self.f.defs.push(Def {
            name: word.into(),
            kind,
            line: self.line(pos),
            end_line: self.line(whole.end.offset.saturating_sub(1)),
            name_pos: pos,
            start: whole.start.offset,
            end: whole.end.offset,
            body,
            owner,
            parent: owner.or(self.from),
            sym: None,
            exported,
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
        Some(self.f.defs.len() as u32 - 1)
    }

    /// The comment right before `pos`.
    fn doc_before(&self, pos: u32) -> Option<(usize, usize)> {
        let i = self.docs.partition_point(|d| d.1 <= pos);
        let (a, b) = *self.docs.get(i.checked_sub(1)?)?;
        let between = self.text.get(b as usize..pos as usize)?;
        // Another kind of comment may stand between them.
        between.lines().all(|l| l.trim().is_empty() || l.trim_start().starts_with("//")).then_some((a as usize, b as usize))
    }

    fn tags_before(&self, pos: u32) -> Vec<Tag<'a>> {
        self.doc_before(pos).map_or(vec![], |(a, b)| tags(self.text, a, b))
    }

    // ── Names ─────────────────────────────────────────────────────────────

    /// The whole name of a class written as `n`.
    fn class_name(&self, n: &str) -> String {
        if let Some(n) = n.strip_prefix('\\') {
            return n.to_string();
        }
        let (first, rest) = n.split_once('\\').map_or((n, None), |(a, b)| (a, Some(b)));
        if first.eq_ignore_ascii_case("namespace")
            && let Some(r) = rest
        {
            return self.here(r);
        }
        match (self.space.classes.get(&low(first)), rest) {
            (Some(p), Some(r)) => format!("{p}\\{r}"),
            (Some(p), None) => p.to_string(),
            _ => self.here(n),
        }
    }

    /// `n` in the namespace at hand.
    fn here(&self, n: &str) -> String {
        if self.space.path.is_empty() { n.to_string() } else { format!("{}\\{n}", self.space.path) }
    }

    fn note(&mut self, whole: &str) -> u64 {
        let k = key(whole);
        self.n.names.entry(k).or_insert_with(|| whole.trim_start_matches('\\').into());
        k
    }

    fn class_key(&mut self, n: &str) -> u64 {
        let whole = self.class_name(n);
        self.note(&whole)
    }

    /// A function or constant `n`: in this namespace, or else of this name anywhere.
    fn either(&mut self, n: &str, is_fun: bool) -> (u64, u64) {
        let of = |w: &str| if is_fun { key(w) } else { const_key(w) };
        let whole = if let Some(n) = n.strip_prefix('\\') {
            n.to_string()
        } else if let Some((first, rest)) = n.split_once('\\') {
            if first.eq_ignore_ascii_case("namespace") {
                self.here(rest)
            } else {
                self.space.classes.get(&low(first)).map_or_else(|| self.here(n), |p| format!("{p}\\{rest}"))
            }
        } else {
            let found = if is_fun { self.space.funs.get(&low(n)) } else { self.space.consts.get(&name(n)) };
            match found {
                Some(p) => p.to_string(),
                None => {
                    let whole = self.here(n);
                    let k = (of(&whole), of(n));
                    self.n.names.entry(k.0).or_insert_with(|| whole.as_str().into());
                    self.n.names.entry(k.1).or_insert_with(|| n.into());
                    return k;
                }
            }
        };
        let k = of(&whole);
        self.n.names.entry(k).or_insert_with(|| whole.as_str().into());
        (k, k)
    }

    fn uses(&mut self, u: &Use) {
        let one = |me: &mut Self, up: Option<&str>, item: &UseItem, what: Option<&UseType>| {
            let own = s(item.name.value());
            let whole = up.map_or(own.to_string(), |u| format!("{u}\\{own}"));
            let whole = whole.trim_start_matches('\\').to_string();
            let short = item.alias.as_ref().map_or_else(|| s(item.name.last_segment()), |a| s(a.identifier.value));
            let span = item.name.span();
            match what {
                None => {
                    let k = me.note(&whole);
                    me.refer(RefKind::Import, span, R::Class(k, Sure::Named), None);
                    me.space.classes.insert(low(short), whole.into());
                }
                Some(UseType::Function(_)) => {
                    let k = me.note(&whole);
                    me.refer(RefKind::Import, span, R::UseFun(k), None);
                    me.space.funs.insert(low(short), whole.into());
                }
                Some(UseType::Const(_)) => {
                    let k = const_key(&whole);
                    me.n.names.entry(k).or_insert_with(|| whole.as_str().into());
                    me.refer(RefKind::Import, span, R::UseConst(k), None);
                    me.space.consts.insert(name(short), whole.into());
                }
            }
        };
        match &u.items {
            UseItems::Sequence(q) => q.items.iter().for_each(|i| one(self, None, i, None)),
            UseItems::TypedSequence(q) => q.items.iter().for_each(|i| one(self, None, i, Some(&q.r#type))),
            UseItems::TypedList(q) => q.items.iter().for_each(|i| one(self, Some(s(q.namespace.value())), i, Some(&q.r#type))),
            UseItems::MixedList(q) => q.items.iter().for_each(|i| one(self, Some(s(q.namespace.value())), &i.item, i.r#type.as_ref())),
        }
    }

    // ── Types ─────────────────────────────────────────────────────────────

    fn hint(&mut self, h: &Hint) -> Ix {
        let own = |me: &mut Self, o: Own| me.class.map_or(0, |c| me.ty(T::Own(c, o)));
        match h {
            Hint::Identifier(i) => {
                let n = s(i.value());
                let k = self.class_key(n);
                self.refer(RefKind::Type, i.span(), R::Class(k, Sure::Yes), None);
                self.ty(T::Class(k, [].into()))
            }
            Hint::Parenthesized(p) => self.hint(p.hint),
            Hint::Nullable(n) => {
                let t = self.hint(n.hint);
                self.ty(T::Union([t, 2].into()))
            }
            Hint::Union(u) => {
                let (a, b) = (self.hint(u.left), self.hint(u.right));
                self.ty(T::Union([a, b].into()))
            }
            Hint::Intersection(u) => {
                let (a, b) = (self.hint(u.left), self.hint(u.right));
                self.ty(T::Both([a, b].into()))
            }
            Hint::Self_(_) => own(self, Own::Itself),
            Hint::Static(_) => own(self, Own::Late),
            Hint::Parent(_) => own(self, Own::Parent),
            Hint::Null(_) | Hint::False(_) | Hint::Void(_) => 2,
            Hint::Never(_) => self.ty(T::Never),
            Hint::Object(_) | Hint::Mixed(_) | Hint::Callable(_) | Hint::Iterable(_) => 0,
            Hint::Array(_) => self.ty(T::Array(0)),
            _ => 1,
        }
    }

    /// A type out of a comment.
    fn said(&mut self, d: &D) -> Ix {
        let own = |me: &mut Self, o: Own| me.class.map_or(0, |c| me.ty(T::Own(c, o)));
        match d {
            D::Unknown => 0,
            D::Array(t) => {
                let t = self.said(t);
                self.ty(T::Array(t))
            }
            D::Union(all) => {
                let all: Vec<Ix> = all.iter().map(|d| self.said(d)).collect();
                self.ty(T::Union(all.into()))
            }
            D::Both(all) => {
                let all: Vec<Ix> = all.iter().map(|d| self.said(d)).collect();
                self.ty(T::Both(all.into()))
            }
            D::Fn(w, pos, ret) => {
                let ret = ret.as_ref().map_or(0, |r| self.said(r));
                if w.trim_start_matches('\\').eq_ignore_ascii_case("closure") {
                    self.said_class(w, *pos);
                }
                self.ty(T::Fn(ret))
            }
            D::Of(w, pos, args) => {
                let args: Vec<Ix> = args.iter().map(|d| self.said(d)).collect();
                match w.to_ascii_lowercase().as_str() {
                    "array" | "non-empty-array" | "list" | "non-empty-list" | "iterable" | "associative-array" => {
                        self.ty(T::Array(*args.last().unwrap_or(&0)))
                    }
                    "class-string" | "interface-string" => self.ty(T::Name(args[0])),
                    n if n.contains('-') || n == "int" => {
                        if n.starts_with("int") {
                            1
                        } else {
                            0
                        }
                    }
                    _ if self.is_tparam(w) || self.typedefs.contains(&name(w)) => 0,
                    _ => {
                        let k = self.said_class(w, *pos);
                        self.ty(T::Class(k, args.into()))
                    }
                }
            }
            D::Word(w, pos) => match w.to_ascii_lowercase().as_str() {
                "null" | "false" | "void" => 2,
                "never" | "never-return" | "never-returns" | "no-return" => self.ty(T::Never),
                "mixed" | "object" | "resource" | "callable" | "iterable" | "scalar" | "empty" | "type" | "numeric" | "array-key" => 0,
                "int" | "integer" | "string" | "bool" | "boolean" | "float" | "double" | "true" | "number" => 1,
                "array" | "list" => self.ty(T::Array(0)),
                "class-string" => self.ty(T::Name(0)),
                "self" => own(self, Own::Itself),
                "static" | "$this" => own(self, Own::Late),
                "parent" => own(self, Own::Parent),
                n if n.contains('-') => {
                    if ["string", "int", "lowercase", "uppercase"].iter().any(|e| n.ends_with(e)) {
                        1
                    } else {
                        0
                    }
                }
                _ if self.is_tparam(w) => self.ty(T::Param(name(w))),
                _ if self.typedefs.contains(&name(w)) || w.is_empty() => 0,
                _ => {
                    let k = self.said_class(w, *pos);
                    self.ty(T::Class(k, [].into()))
                }
            },
        }
    }

    fn said_class(&mut self, w: &str, pos: u32) -> u64 {
        let k = self.class_key(w);
        if pos > 0 {
            self.refer_at(RefKind::Type, pos, pos + w.len() as u32, R::Class(k, Sure::Said), None);
        }
        k
    }

    fn is_tparam(&self, w: &str) -> bool {
        let n = name(w);
        self.tparams.iter().any(|t| t.contains(&n))
    }

    fn type_of(&mut self, t: &Tag<'a>) -> (Ix, Parser<'a>) {
        let mut p = Parser::new(self.text, t);
        let d = p.ty();
        (self.said(&d), p)
    }

    /// `@template T of X`, before anything that uses them.
    fn templates(&mut self, tags: &[Tag<'a>]) -> Vec<(Name, Option<Ix>)> {
        let all: Vec<&Tag> =
            tags.iter().filter(|t| matches!(t.name, "template" | "template-covariant" | "template-contravariant")).collect();
        let mut named = vec![];
        for t in &all {
            let mut p = Parser::new(self.text, t);
            p.skip();
            named.push((name(p.word().0), p));
        }
        self.tparams.push(named.iter().map(|n| n.0).collect());
        let mut out: Vec<(Name, Option<Ix>)> = vec![];
        for (n, mut p) in named {
            if out.iter().any(|o| o.0 == n) {
                continue;
            }
            p.skip();
            let bound = matches!(p.word().0, "of" | "as").then(|| {
                p.skip();
                let d = p.ty();
                self.said(&d)
            });
            out.push((n, bound));
        }
        out
    }

    // ── What variables hold ───────────────────────────────────────────────

    fn put(&mut self, path: Name, ex: Ix) {
        let b = &mut self.body;
        b.clock += 1;
        let at = b.clock;
        let old = b.held.insert(path, Held { ex, at });
        b.log.push((path, old));
    }

    fn drop_path(&mut self, path: Name) {
        if let Some(old) = self.body.held.remove(&path) {
            self.body.log.push((path, Some(old)));
        }
    }

    /// Something new is in `path`: what was known of its parts is no longer so.
    fn forget_below(&mut self, path: Name) {
        for p in self.body.below.get(&path).cloned().unwrap_or_default() {
            self.drop_path(p);
        }
    }

    fn assign(&mut self, path: Name, ex: Ix) {
        self.forget_below(path);
        if !self.body.shared.contains(&path) {
            self.put(path, ex);
        }
    }

    /// From here on others may put something in there, unseen.
    fn share(&mut self, e: &Expression) {
        if let Some((_, p)) = self.path(e) {
            self.assign(p, 0);
            self.body.shared.insert(p);
        }
    }

    /// Anything may be in any variable now.
    fn forget_all(&mut self) {
        let this = name("$this");
        let all: Vec<Name> = self.body.held.keys().copied().filter(|p| *p != this).collect();
        all.into_iter().for_each(|p| self.put(p, 0));
    }

    fn get(&mut self, path: Name) -> Option<Ix> {
        let h = *self.body.held.get(&path)?;
        let mut ex = h.ex;
        for i in 0..self.body.loops.len() {
            let l = &self.body.loops[i];
            if !l.again || l.since < h.at {
                continue;
            }
            ex = match l.seen.get(&path) {
                Some(e) => *e,
                None => {
                    self.n.exs.push(E::Any(vec![ex]));
                    let e = self.n.exs.len() as u32 - 1;
                    self.body.loops[i].seen.insert(path, e);
                    e
                }
            };
        }
        Some(ex)
    }

    fn mark(&self) -> usize {
        self.body.log.len()
    }

    /// What changed since `mark`, as it is now.
    fn since(&self, mark: usize) -> Changes {
        let mut out: Changes = vec![];
        for (p, _) in &self.body.log[mark.min(self.body.log.len())..] {
            if !out.iter().any(|o| o.0 == *p) {
                out.push((*p, self.body.held.get(p).map(|h| h.ex)));
            }
        }
        out
    }

    /// Takes back what changed since `mark`, and says what it was.
    fn take(&mut self, mark: usize) -> Changes {
        let out = self.since(mark);
        while self.body.log.len() > mark {
            let (p, old) = self.body.log.pop().expect("longer than that");
            match old {
                Some(h) => _ = self.body.held.insert(p, h),
                None => _ = self.body.held.remove(&p),
            }
        }
        out
    }

    /// Several ways come together here. Those that end elsewhere are left out before.
    fn join(&mut self, ways: Vec<(Changes, End)>) {
        let mut names: Vec<Name> = vec![];
        for (w, _) in &ways {
            for (n, _) in w {
                if !names.contains(n) {
                    names.push(*n);
                }
            }
        }
        if ways.is_empty() {
            return;
        }
        for n in names {
            let before = self.get(n);
            let mut all = vec![];
            let mut lost = false;
            for (w, end) in &ways {
                let v = w.iter().find(|c| c.0 == n).map_or(before, |c| c.1);
                match (v, *end) {
                    (Some(e), End::Maybe(call)) => {
                        let e = self.ex(E::Unless(call, e));
                        all.push(e);
                    }
                    (Some(e), _) => all.push(e),
                    // One way knows nothing of it: a longer path is read anew, a variable may be unset.
                    (None, _) => lost = true,
                }
            }
            if lost && !self.body.given.contains(&n) || all.is_empty() {
                self.drop_path(n);
                continue;
            }
            let e = self.any(all);
            self.put(n, e);
        }
    }

    fn apply(&mut self, facts: &Facts) {
        for f in facts {
            let is = match self.body.held.get(&f.path).copied() {
                Some(h) if h.ex == f.was || self.get(f.path) == Some(f.was) => true,
                None => true,
                _ => false,
            };
            if is {
                self.put(f.path, f.is);
            }
        }
    }

    /// Reads `e` with these facts, which count for nothing after it.
    fn given_that<X>(&mut self, facts: &Facts, f: impl FnOnce(&mut Self) -> X) -> X {
        let before: Vec<_> = facts.iter().map(|f| (f.path, self.body.held.get(&f.path).copied())).collect();
        self.apply(facts);
        let set: Vec<_> = facts.iter().map(|f| self.body.held.get(&f.path).map(|h| h.at)).collect();
        let out = f(self);
        for ((p, old), at) in before.into_iter().zip(set).rev() {
            // Unless it was given another value meanwhile.
            if self.body.held.get(&p).map(|h| h.at) == at {
                let was = match old {
                    Some(h) => self.body.held.insert(p, h),
                    None => self.body.held.remove(&p),
                };
                self.body.log.push((p, was));
            }
        }
        out
    }

    /// `$x`, `$x->a`, `$x->a()`: what facts can be known of, by a name for it.
    fn path(&mut self, e: &Expression) -> Option<(String, Name)> {
        let (text, up) = match e {
            Expression::Parenthesized(p) => return self.path(p.expression),
            Expression::Variable(Variable::Direct(v)) => (s(v.name).to_string(), None),
            Expression::Access(Access::Property(PropertyAccess { object, property: ClassLikeMemberSelector::Identifier(i), .. }))
            | Expression::Access(Access::NullSafeProperty(NullSafePropertyAccess {
                object,
                property: ClassLikeMemberSelector::Identifier(i),
                ..
            })) => {
                let (o, n) = self.path(object)?;
                (format!("{o}->{}", s(i.value)), Some(n))
            }
            Expression::Call(Call::Method(MethodCall {
                object, method: ClassLikeMemberSelector::Identifier(i), argument_list, ..
            })) if argument_list.arguments.is_empty() => {
                let (o, n) = self.path(object)?;
                (format!("{o}->{}()", s(i.value)), Some(n))
            }
            Expression::Access(Access::StaticProperty(StaticPropertyAccess { class, property: Variable::Direct(v), .. })) => {
                let c = match class {
                    Expression::Self_(_) | Expression::Static(_) => "self",
                    Expression::Identifier(i) => s(i.value()),
                    _ => return None,
                };
                let t = format!("{c}::{}", s(v.name));
                self.body.statics.insert(name(&t));
                (t, None)
            }
            Expression::ArrayAccess(a) => {
                let k = match a.index {
                    Expression::Literal(Literal::String(l)) => s(l.raw).to_string(),
                    Expression::Literal(Literal::Integer(l)) => s(l.raw).to_string(),
                    Expression::Variable(Variable::Direct(v)) => s(v.name).to_string(),
                    _ => return None,
                };
                let (o, n) = self.path(a.array)?;
                (format!("{o}[{k}]"), Some(n))
            }
            _ => return None,
        };
        let n = name(&text);
        let mut up = up;
        // Known under every shorter path.
        if let Some(u) = up {
            let ups: Vec<Name> = self.body.below.iter().filter(|(_, v)| v.contains(&u)).map(|(k, _)| *k).chain([u]).collect();
            for u in ups {
                let l = self.body.below.entry(u).or_default();
                if !l.contains(&n) {
                    l.push(n);
                }
            }
        }
        up.take();
        Some((text, n))
    }

    // ── Checks ────────────────────────────────────────────────────────────

    /// Reads a condition: what is known if it holds, and if it does not.
    fn test(&mut self, e: &Expression<'a>) -> (Facts, Facts) {
        match e {
            Expression::Parenthesized(p) => self.test(p.expression),
            Expression::UnaryPrefix(u) if matches!(u.operator, UnaryPrefixOperator::Not(_)) => {
                let (y, n) = self.test(u.operand);
                (n, y)
            }
            Expression::UnaryPrefix(u) if matches!(u.operator, UnaryPrefixOperator::ErrorControl(_)) => self.test(u.operand),
            Expression::Binary(b) => match b.operator {
                BinaryOperator::And(_) | BinaryOperator::LowAnd(_) => {
                    let (ly, ln) = self.test(b.lhs);
                    let (ry, rn) = self.given_that(&ly, |me| me.test(b.rhs));
                    let no = self.either_way(&ln, &rn);
                    (ly.into_iter().chain(ry).collect(), no)
                }
                BinaryOperator::Or(_) | BinaryOperator::LowOr(_) => {
                    let (ly, ln) = self.test(b.lhs);
                    let (ry, rn) = self.given_that(&ln, |me| me.test(b.rhs));
                    let yes = self.either_way(&ly, &ry);
                    (yes, ln.into_iter().chain(rn).collect())
                }
                BinaryOperator::Instanceof(_) => {
                    self.expr(b.lhs);
                    let t = match b.rhs {
                        Expression::Identifier(i) => {
                            let k = self.class_key(s(i.value()));
                            self.refer(RefKind::Use, i.span(), R::Class(k, Sure::Yes), None);
                            self.ty(T::Class(k, [].into()))
                        }
                        Expression::Self_(_) => self.class.map_or(0, |c| self.ty(T::Own(c, Own::Itself))),
                        Expression::Static(_) => self.class.map_or(0, |c| self.ty(T::Own(c, Own::Late))),
                        Expression::Parent(_) => self.class.map_or(0, |c| self.ty(T::Own(c, Own::Parent))),
                        o => {
                            self.expr(o);
                            0
                        }
                    };
                    self.is_a(b.lhs, t)
                }
                BinaryOperator::Identical(_) | BinaryOperator::Equal(_) => {
                    let (l, r) = (self.expr(b.lhs), self.expr(b.rhs));
                    // `$x::class === Foo::class`, `get_class($x) === Foo::class`
                    for (a, other) in [(b.lhs, r), (b.rhs, l)] {
                        let on = match a {
                            Expression::Access(Access::ClassConstant(c))
                                if matches!(&c.constant, ClassLikeConstantSelector::Identifier(i) if i.value.eq_ignore_ascii_case(b"class"))
                                    && matches!(c.class, Expression::Variable(_)) =>
                            {
                                Some(c.class)
                            }
                            Expression::Call(Call::Function(f)) if called(f).is_some_and(|n| n.eq_ignore_ascii_case("get_class")) => {
                                f.argument_list.arguments.first().map(|a| a.value())
                            }
                            _ => None,
                        };
                        if let (Some(on), E::Class(k)) = (on, &self.n.exs[other as usize]) {
                            let t = T::Class(*k, [].into());
                            let t = self.ty(t);
                            return (self.is_a(on, t).0, vec![]);
                        }
                    }
                    self.handed(b.lhs, l);
                    self.handed(b.rhs, r);
                    (vec![], vec![])
                }
                BinaryOperator::NotIdentical(_) | BinaryOperator::NotEqual(_) => {
                    let (l, r) = (self.expr(b.lhs), self.expr(b.rhs));
                    self.handed(b.lhs, l);
                    self.handed(b.rhs, r);
                    (vec![], vec![])
                }
                _ => {
                    self.expr(e);
                    (vec![], vec![])
                }
            },
            Expression::Call(Call::Function(f)) => {
                let v = self.expr(e);
                self.handed(e, v);
                let args = &f.argument_list.arguments;
                let Some(n) = called(f) else { return (self.soften(args.iter()), vec![]) };
                let Some(on) = args.first().map(|a| a.value()) else { return (vec![], vec![]) };
                match n.to_ascii_lowercase().as_str() {
                    "is_a" | "is_subclass_of" => {
                        let k = args.get(1).and_then(|a| self.named_class(a.value()));
                        match k {
                            Some(k) if args.len() == 2 && n.eq_ignore_ascii_case("is_a") => {
                                let t = self.ty(T::Class(k, [].into()));
                                (self.is_a(on, t).0, vec![])
                            }
                            _ => (self.loosen(on), vec![]),
                        }
                    }
                    "method_exists" | "property_exists" | "is_callable" | "class_exists" | "defined" | "enum_exists" => {
                        // `if (!method_exists($x, 'y')) return;` leaves it as open.
                        // `is_callable([$x, 'y'])`
                        let on = match on {
                            Expression::Array(a) => a.elements.first(),
                            Expression::LegacyArray(a) => a.elements.first(),
                            _ => None,
                        }
                        .map_or(on, |e| if let ArrayElement::Value(v) = e { v.value } else { on });
                        let l = self.loosen(on);
                        (l.clone(), l)
                    }
                    "is_string" | "is_array" | "is_int" | "is_integer" | "is_float" | "is_bool" | "is_null" | "is_scalar"
                    | "is_numeric" => {
                        let yes = match self.path(on) {
                            Some((_, p)) => {
                                let was = self.value(on);
                                vec![Fact { path: p, was, is: 1 }]
                            }
                            None => vec![],
                        };
                        (yes, vec![])
                    }
                    _ => (self.soften(args.iter()), vec![]),
                }
            }
            Expression::Call(c) => {
                let v = self.expr(e);
                self.handed(e, v);
                let args = match c {
                    Call::Method(m) => &m.argument_list,
                    Call::NullSafeMethod(m) => &m.argument_list,
                    Call::StaticMethod(m) => &m.argument_list,
                    Call::Function(f) => &f.argument_list,
                };
                (self.soften(args.arguments.iter()), vec![])
            }
            Expression::Construct(Construct::Isset(i)) => {
                self.expr(e);
                // `isset($x->a)`: there may be such a one.
                let mut out = vec![];
                for v in i.values.iter() {
                    if let Expression::Access(Access::Property(p)) = v {
                        out.extend(self.loosen(p.object));
                    }
                }
                (out.clone(), out)
            }
            Expression::Assignment(a) if a.operator.is_assign() => {
                let v = self.expr(e);
                self.handed(e, v);
                (vec![], vec![])
            }
            _ => {
                self.expr(e);
                (vec![], vec![])
            }
        }
    }

    /// What is known when either of two ways led here.
    fn either_way(&mut self, a: &Facts, b: &Facts) -> Facts {
        let mut out = vec![];
        for x in a {
            if let Some(y) = b.iter().find(|y| y.path == x.path) {
                let is = self.ex(E::Any(vec![x.is, y.is]));
                out.push(Fact { path: x.path, was: x.was, is });
            }
        }
        out
    }

    /// What `e` holds, without reading it again.
    fn value(&mut self, e: &Expression<'a>) -> Ix {
        let (r, reads) = (self.f.refs.len(), self.body.reads.len());
        let v = self.expr(e);
        self.f.refs.truncate(r);
        self.body.reads.truncate(reads);
        v
    }

    fn is_a(&mut self, on: &Expression<'a>, t: Ix) -> (Facts, Facts) {
        let on = match on {
            Expression::Parenthesized(Parenthesized { expression: Expression::Assignment(a), .. }) | Expression::Assignment(a) => a.lhs,
            o => o,
        };
        let Some((_, path)) = self.path(on) else { return (vec![], vec![]) };
        let was = self.value(on);
        let (y, n) = (self.ex(E::Is(was, t)), self.ex(E::Not(was, t)));
        (vec![Fact { path, was, is: y }], vec![Fact { path, was, is: n }])
    }

    /// `if ($this->isFoo($x))`: a check of its own of what `$x` is.
    fn soften<'b>(&mut self, args: impl Iterator<Item = &'b Argument<'a>>) -> Facts
    where
        'a: 'b,
    {
        let mut out = vec![];
        for a in args {
            if let Some((_, path)) = self.path(a.value()) {
                let was = self.value(a.value());
                out.push(Fact { path, was, is: self.ex(E::Soft(was)) });
            }
        }
        out
    }

    fn loosen(&mut self, on: &Expression<'a>) -> Facts {
        let Some((_, path)) = self.path(on) else { return vec![] };
        let was = self.value(on);
        vec![Fact { path, was, is: self.ex(E::Loose(was)) }]
    }

    /// The class that `Foo::class` or `'Foo'` names.
    fn named_class(&mut self, e: &Expression<'a>) -> Option<u64> {
        match e {
            Expression::Access(Access::ClassConstant(c)) => {
                let Expression::Identifier(i) = c.class else { return None };
                Some(self.class_key(s(i.value())))
            }
            Expression::Literal(Literal::String(l)) => {
                let t = l.value.map(s)?.replace("\\\\", "\\");
                (!t.is_empty()).then(|| self.note(&t))
            }
            _ => None,
        }
    }

    // ── Statements ────────────────────────────────────────────────────────

    fn statements<'b>(&mut self, all: impl Iterator<Item = &'b Statement<'a>>) -> End
    where
        'a: 'b,
    {
        let mut end = End::On;
        for st in all {
            let e = self.statement(st);
            if e != End::On || !matches!(st, Statement::Noop(_) | Statement::ClosingTag(_) | Statement::OpeningTag(_)) {
                // Code after a `return` is read all the same.
                if end != End::Gone {
                    end = e;
                }
            }
        }
        end
    }

    fn block(&mut self, b: &Block<'a>) -> End {
        self.statements(b.statements.iter())
    }

    /// One way through: its changes are taken back, for [`Self::join`].
    fn way(&mut self, facts: &Facts, f: impl FnOnce(&mut Self) -> End) -> (Changes, End) {
        let m = self.mark();
        self.apply(facts);
        let end = f(self);
        (self.take(m), end)
    }

    fn come_together(&mut self, ways: Vec<(Changes, End)>, facts: &[&Facts]) {
        let mut ways: Vec<_> = ways.into_iter().filter(|w| w.1 != End::Gone).collect();
        // Known to be so on one way and not so on the other says nothing after both.
        if ways.len() == facts.len() && ways.iter().all(|w| w.1 == End::On) {
            let same = |p: Name, ways: &[(Changes, End)]| {
                ways.iter().zip(facts).all(|(w, f)| {
                    let is = w.0.iter().find(|c| c.0 == p).map(|c| c.1);
                    is.is_none() || f.iter().rev().find(|f| f.path == p).is_some_and(|f| is == Some(Some(f.is)))
                })
            };
            let all: Vec<Name> = facts.iter().flat_map(|f| f.iter().map(|f| f.path)).collect();
            for p in all {
                if same(p, &ways) {
                    ways.iter_mut().for_each(|w| w.0.retain(|c| c.0 != p));
                }
            }
        }
        self.join(ways);
    }

    fn leave(&mut self) {
        // A way out of the loop or `switch` around.
        if let Some(l) = self.body.loops.last() {
            let c = self.since(l.mark);
            self.body.loops.last_mut().expect("just seen").exits.push(c);
        }
    }

    fn enter(&mut self, again: bool) {
        self.body.clock += 1;
        let l = Loop { since: self.body.clock, again, seen: FxHashMap::default(), exits: vec![], mark: self.mark() };
        self.body.loops.push(l);
    }

    fn looped(&mut self, body: impl FnOnce(&mut Self) -> End) {
        self.enter(true);
        let m = self.mark();
        let end = body(self);
        let last = self.take(m);
        let l = self.body.loops.pop().expect("the one just entered");
        let mut ways: Vec<(Changes, End)> = l.exits.into_iter().map(|c| (c, End::On)).collect();
        if end != End::Gone {
            ways.push((last, end));
        }
        for (p, phi) in l.seen {
            for (w, end) in &ways {
                let Some((_, v)) = w.iter().find(|c| c.0 == p) else { continue };
                let v = match (*v, *end) {
                    (Some(v), End::Maybe(c)) => self.ex(E::Unless(c, v)),
                    (Some(v), _) => v,
                    // A path nothing is known of any more.
                    (None, _) => 0,
                };
                if let E::Any(all) = &mut self.n.exs[phi as usize]
                    && v != phi
                    && !all.contains(&v)
                {
                    all.push(v);
                }
            }
        }
        // It may not run at all.
        ways.push((vec![], End::On));
        self.join(ways);
    }

    fn statement(&mut self, st: &Statement<'a>) -> End {
        if self.outline {
            return self.declared(st);
        }
        self.deep += 1;
        if self.deep > 300 {
            self.deep -= 1;
            return End::On;
        }
        let end = self.statement_(st);
        self.deep -= 1;
        end
    }

    /// Of a library only what it declares is read.
    fn declared(&mut self, st: &Statement<'a>) -> End {
        match st {
            Statement::Namespace(_)
            | Statement::Use(_)
            | Statement::Class(_)
            | Statement::Interface(_)
            | Statement::Trait(_)
            | Statement::Enum(_)
            | Statement::Constant(_)
            | Statement::Function(_) => _ = self.statement_(st),
            Statement::Block(b) => b.statements.iter().for_each(|s| _ = self.declared(s)),
            Statement::If(i) => match &i.body {
                IfBody::Statement(b) => {
                    self.declared(b.statement);
                    b.else_if_clauses.iter().for_each(|c| _ = self.declared(c.statement));
                    b.else_clause.iter().for_each(|c| _ = self.declared(c.statement));
                }
                IfBody::ColonDelimited(b) => {
                    b.statements.iter().for_each(|s| _ = self.declared(s));
                    b.else_if_clauses.iter().for_each(|c| c.statements.iter().for_each(|s| _ = self.declared(s)));
                    b.else_clause.iter().for_each(|c| c.statements.iter().for_each(|s| _ = self.declared(s)));
                }
            },
            Statement::Expression(e) => self.declared_by(e.expression),
            _ => {}
        }
        End::On
    }

    /// `define('X', 1);`, `class_alias(..);`, `require __DIR__ . '/functions.php';`
    fn declared_by(&mut self, e: &Expression<'a>) {
        match e {
            Expression::Call(Call::Function(f)) => self.special(f),
            Expression::Construct(c) => self.included(c),
            Expression::Binary(b) => {
                self.declared_by(b.lhs);
                self.declared_by(b.rhs);
            }
            _ => {}
        }
    }

    fn statement_(&mut self, st: &Statement<'a>) -> End {
        match st {
            Statement::Namespace(n) => {
                self.space = Space {
                    path: n.name.as_ref().map_or(String::new(), |n| s(n.value()).trim_start_matches('\\').to_string()),
                    ..Space::default()
                };
                match &n.body {
                    NamespaceBody::Implicit(b) => self.statements(b.statements.iter()),
                    NamespaceBody::BraceDelimited(b) => self.block(b),
                };
                End::On
            }
            Statement::Use(u) => {
                self.uses(u);
                End::On
            }
            Statement::Class(c) => {
                let abstract_ = c.modifiers.iter().any(|m| matches!(m, Modifier::Abstract(_)));
                let sort = if abstract_ { Sort::Abstract } else { Sort::Class };
                let ext = c.extends.iter().flat_map(|e| e.types.iter()).collect();
                let imp = c.implements.iter().flat_map(|e| e.types.iter()).collect();
                self.class(Some((s(c.name.value), c.name.span)), c.span(), c.left_brace, sort, ext, imp, &c.members, &c.attribute_lists);
                End::On
            }
            Statement::Interface(c) => {
                let imp = c.extends.iter().flat_map(|e| e.types.iter()).collect();
                self.class(
                    Some((s(c.name.value), c.name.span)),
                    c.span(),
                    c.left_brace,
                    Sort::Interface,
                    vec![],
                    imp,
                    &c.members,
                    &c.attribute_lists,
                );
                End::On
            }
            Statement::Trait(c) => {
                self.class(
                    Some((s(c.name.value), c.name.span)),
                    c.span(),
                    c.left_brace,
                    Sort::Trait,
                    vec![],
                    vec![],
                    &c.members,
                    &c.attribute_lists,
                );
                End::On
            }
            Statement::Enum(c) => {
                let imp = c.implements.iter().flat_map(|e| e.types.iter()).collect();
                let i = self.class(
                    Some((s(c.name.value), c.name.span)),
                    c.span(),
                    c.left_brace,
                    Sort::Enum,
                    vec![],
                    imp,
                    &c.members,
                    &c.attribute_lists,
                );
                let up = key(if c.backing_type_hint.is_some() { "BackedEnum" } else { "UnitEnum" });
                self.n.classes[i as usize].implements.push(Base { key: up, args: [].into() });
                End::On
            }
            Statement::Function(f) => {
                self.attributes(&f.attribute_lists);
                self.function(f);
                End::On
            }
            Statement::Constant(c) => {
                for i in c.items.iter() {
                    let n = s(i.name.value);
                    let whole = self.here(n);
                    let def = self.def(Kind::Variable, n, i.name.span.start.offset, c.span(), None, None, true);
                    self.n.consts.push((const_key(&whole), def));
                    let up = {
                        let to = def.or(self.from);
                        std::mem::replace(&mut self.from, to)
                    };
                    if !self.outline {
                        self.expr(i.value);
                    }
                    self.from = up;
                }
                self.declares();
                End::On
            }
            Statement::Block(b) => self.block(b),
            Statement::Declare(d) => match &d.body {
                DeclareBody::Statement(s) => self.statement(s),
                DeclareBody::ColonDelimited(b) => self.statements(b.statements.iter()),
            },
            Statement::Expression(e) => self.done(e.expression, st.span().start.offset),
            Statement::Echo(e) => {
                e.values.iter().for_each(|v| _ = self.expr(v));
                End::On
            }
            Statement::EchoTag(e) => {
                e.values.iter().for_each(|v| _ = self.expr(v));
                End::On
            }
            Statement::Return(r) => {
                self.said_vars(st.span().start.offset, None);
                if let Some(v) = r.value {
                    let e = self.expr(v);
                    self.body.gives.push(e);
                }
                End::Gone
            }
            Statement::If(i) => self.if_(i),
            Statement::Foreach(f) => {
                self.said_vars(st.span().start.offset, None);
                let on = self.expr(f.expression);
                let each = self.ex(E::Each(on));
                self.looped(|me| {
                    let (k, v) = match &f.target {
                        ForeachTarget::Value(v) => (None, v.value),
                        ForeachTarget::KeyValue(v) => (Some(v.key), v.value),
                    };
                    if let Some(k) = k {
                        me.give(k, 0);
                    }
                    me.give(v, each);
                    // `/** @var Foo $x */` before the loop may speak of what it gives.
                    let refs = me.f.refs.len();
                    me.said_vars(st.span().start.offset, None);
                    me.f.refs.truncate(refs);
                    match &f.body {
                        ForeachBody::Statement(b) => me.statement(b),
                        ForeachBody::ColonDelimited(b) => me.statements(b.statements.iter()),
                    }
                });
                End::On
            }
            Statement::For(f) => {
                f.initializations.iter().for_each(|e| _ = self.expr(e));
                self.looped(|me| {
                    f.conditions.iter().for_each(|e| _ = me.expr(e));
                    let end = match &f.body {
                        ForBody::Statement(b) => me.statement(b),
                        ForBody::ColonDelimited(b) => me.statements(b.statements.iter()),
                    };
                    f.increments.iter().for_each(|e| _ = me.expr(e));
                    end
                });
                End::On
            }
            Statement::While(w) => {
                self.said_vars(st.span().start.offset, None);
                let mut no = vec![];
                let mut breaks = false;
                self.looped(|me| {
                    let (y, n) = me.test(w.condition);
                    no = n;
                    me.apply(&y);
                    let end = match &w.body {
                        WhileBody::Statement(b) => me.statement(b),
                        WhileBody::ColonDelimited(b) => me.statements(b.statements.iter()),
                    };
                    breaks = me.body.loops.last().is_some_and(|l| !l.exits.is_empty());
                    end
                });
                let _ = (no, breaks);
                // `while (true)` ends only by what is in it.
                if matches!(w.condition, Expression::Literal(Literal::True(_))) && !breaks { End::Gone } else { End::On }
            }
            Statement::DoWhile(w) => {
                self.looped(|me| {
                    let end = me.statement(w.statement);
                    me.expr(w.condition);
                    end
                });
                End::On
            }
            Statement::Continue(_) | Statement::Break(_) => {
                self.leave();
                End::Gone
            }
            Statement::Switch(w) => {
                self.switch(w);
                End::On
            }
            Statement::Try(t) => {
                let m = self.mark();
                let end = self.block(&t.block);
                let tried = self.take(m);
                let mut ways = vec![];
                for c in t.catch_clauses.iter() {
                    let way = self.way(&vec![], |me| {
                        // Anywhere in the block it may have stopped.
                        me.join(vec![(vec![], End::On), (tried.clone(), End::On)]);
                        let t = me.hint(&c.hint);
                        if let Some(v) = &c.variable {
                            let e = me.ex(E::As(t));
                            me.body.given.insert(name(s(v.name)));
                            me.assign(name(s(v.name)), e);
                        }
                        me.block(&c.block)
                    });
                    ways.push(way);
                }
                ways.push((tried, end));
                let gone = ways.iter().all(|w| w.1 == End::Gone);
                if let (Some(_), true) = (&t.finally_clause, gone) {
                    // Whatever happened, this comes after it.
                    let mut all: Vec<_> = ways.iter().map(|w| (w.0.clone(), End::On)).collect();
                    all.push((vec![], End::On));
                    self.join(all);
                } else {
                    self.come_together(ways, &[]);
                }
                if let Some(f) = &t.finally_clause {
                    let e = self.block(&f.block);
                    if e == End::Gone {
                        return e;
                    }
                }
                if gone { End::Gone } else { End::On }
            }
            Statement::Global(g) => {
                let tags = self.function_tags();
                for v in g.variables.iter() {
                    if let Variable::Direct(d) = v {
                        let n = s(d.name);
                        self.body.given.insert(name(n));
                        // `@global wpdb $wpdb`
                        let mut e = 0;
                        for t in tags.iter().filter(|t| matches!(t.name, "global" | "var")) {
                            let mut p = Parser::new(self.text, t);
                            let d = p.ty();
                            if p.variable().is_some_and(|v| v == &n[1..]) {
                                let refs = self.f.refs.len();
                                let ty = self.said(&d);
                                self.f.refs.truncate(refs);
                                e = self.ex(E::As(ty));
                            }
                        }
                        self.assign(name(n), e);
                        self.body.shared.insert(name(n));
                    }
                }
                self.said_vars(st.span().start.offset, None);
                End::On
            }
            Statement::Static(g) => {
                for i in g.items.iter() {
                    let (v, init) = match i {
                        StaticItem::Abstract(a) => (&a.variable, None),
                        StaticItem::Concrete(c) => (&c.variable, Some(c.value)),
                    };
                    init.into_iter().for_each(|e| _ = self.expr(e));
                    self.body.given.insert(name(s(v.name)));
                    self.assign(name(s(v.name)), 0);
                }
                self.said_vars(st.span().start.offset, None);
                End::On
            }
            Statement::Unset(u) => {
                for v in u.values.iter() {
                    if let Some((_, p)) = self.path(v) {
                        self.forget_below(p);
                        self.drop_path(p);
                    }
                    self.quiet_vars += 1;
                    self.asked_for(v);
                    self.quiet_vars -= 1;
                }
                End::On
            }
            Statement::Goto(_) | Statement::Label(_) => {
                // Any way may lead here.
                self.forget_all();
                End::On
            }
            Statement::Inline(_)
            | Statement::OpeningTag(_)
            | Statement::ClosingTag(_)
            | Statement::Noop(_)
            | Statement::HaltCompiler(_) => End::On,
            #[allow(unreachable_patterns)]
            _ => End::On,
        }
    }

    /// The tags of the function at hand.
    fn function_tags(&self) -> Vec<Tag<'a>> {
        let at = self.from.map(|d| self.f.defs[d as usize].start);
        at.map_or(vec![], |a| self.tags_before(a))
    }

    /// Does it ask what there is, or which version this is?
    fn asks(&self, c: Span) -> bool {
        const WORDS: [&str; 7] =
            ["defined(", "_VERSION", "version_compare", "extension_loaded", "is_callable", "InstalledVersions", "HHVM"];
        let t = self.text.get(c.start.offset as usize..c.end.offset as usize).unwrap_or("");
        // `array_key_exists` and `file_exists` ask for something else.
        let exists = || t.match_indices("_exists").any(|(i, _)| !t[..i].ends_with("key") && !t[..i].ends_with("file"));
        WORDS.iter().any(|w| t.contains(w)) || exists()
    }

    /// What was read since reference `from` depends on such a question.
    fn depends(&mut self, from: usize) {
        for r in from..self.f.refs.len() {
            let Target::Nom(at, _) = self.f.refs[r].target else { continue };
            match self.n.refs[at as usize] {
                R::Class(k, _) | R::UseFun(k) | R::UseConst(k) => _ = self.n.asked.insert(k),
                R::Fun(a, b, _) | R::Const(a, b) => self.n.asked.extend([a, b]),
                R::New(e, _) => {
                    if let E::Class(k) = self.n.exs[e as usize] {
                        self.n.asked.insert(k);
                    }
                }
                // The other branch may be for a version that had it.
                R::Method(o, m, c) => self.n.refs[at as usize] = R::Method(self.ex(E::Loose(o)), m, c),
                R::SMethod(o, m, c) => self.n.refs[at as usize] = R::SMethod(self.ex(E::Loose(o)), m, c),
                R::Prop(o, m) => self.n.refs[at as usize] = R::Prop(self.ex(E::Loose(o)), m),
                // `self::MAX` is in this very class, whatever else there is.
                R::CConst(o, _) if matches!(self.n.exs[o as usize], E::Own(_, Own::Itself)) => {}
                R::CConst(o, m) => self.n.refs[at as usize] = R::CConst(self.ex(E::Loose(o)), m),
                _ => {}
            }
        }
    }

    fn if_(&mut self, i: &If<'a>) -> End {
        let from = self.f.refs.len();
        let end = self.if_all(i);
        if self.asks(i.condition.span()) {
            self.depends(from);
        }
        end
    }

    fn if_all(&mut self, i: &If<'a>) -> End {
        let (y, n) = self.test(i.condition);
        // The rest is one more `if` in its `else`.
        fn rest<'a>(me: &mut Rd<'a>, b: &IfBody<'a>, k: usize) -> End {
            let count = match b {
                IfBody::Statement(b) => b.else_if_clauses.len(),
                IfBody::ColonDelimited(b) => b.else_if_clauses.len(),
            };
            if k < count {
                let c = match b {
                    IfBody::Statement(b) => b.else_if_clauses.get(k).expect("counted").condition,
                    IfBody::ColonDelimited(b) => b.else_if_clauses.get(k).expect("counted").condition,
                };
                let (y, n) = me.test(c);
                let a = me.way(&y, |me| match b {
                    IfBody::Statement(b) => me.statement(b.else_if_clauses.get(k).expect("counted").statement),
                    IfBody::ColonDelimited(b) => me.statements(b.else_if_clauses.get(k).expect("counted").statements.iter()),
                });
                let o = me.way(&n, |me| rest(me, b, k + 1));
                let end = if a.1 == End::Gone && o.1 == End::Gone { End::Gone } else { End::On };
                me.come_together(vec![a, o], &[&y, &n]);
                return end;
            }
            match b {
                IfBody::Statement(b) => b.else_clause.as_ref().map_or(End::On, |c| me.statement(c.statement)),
                IfBody::ColonDelimited(b) => b.else_clause.as_ref().map_or(End::On, |c| me.statements(c.statements.iter())),
            }
        }
        let a = self.way(&y, |me| match &i.body {
            IfBody::Statement(b) => me.statement(b.statement),
            IfBody::ColonDelimited(b) => me.statements(b.statements.iter()),
        });
        let o = self.way(&n, |me| rest(me, &i.body, 0));
        let end = if a.1 == End::Gone && o.1 == End::Gone { End::Gone } else { End::On };
        self.come_together(vec![a, o], &[&y, &n]);
        end
    }

    fn switch(&mut self, w: &Switch<'a>) {
        let on = self.expr(w.expression);
        let is_true = matches!(w.expression, Expression::Literal(Literal::True(_)));
        let _ = on;
        let cases = match &w.body {
            SwitchBody::BraceDelimited(b) => &b.cases,
            SwitchBody::ColonDelimited(b) => &b.cases,
        };
        self.enter(false);
        let mut falls: Option<(Changes, End)> = None;
        let mut others = false;
        for c in cases.iter() {
            let (facts, body) = match c {
                SwitchCase::Expression(e) => {
                    let f = if is_true {
                        self.test(e.expression).0
                    } else {
                        self.expr(e.expression);
                        vec![]
                    };
                    (f, &e.statements)
                }
                SwitchCase::Default(d) => {
                    others = true;
                    (vec![], &d.statements)
                }
            };
            let before = falls.take();
            let way = self.way(&vec![], |me| {
                match before {
                    Some(b) if b.1 != End::Gone => {
                        let m = me.mark();
                        me.apply(&facts);
                        let first = me.take(m);
                        me.join(vec![(first, End::On), b]);
                    }
                    _ => me.apply(&facts),
                }
                me.statements(body.iter())
            });
            falls = Some(way);
        }
        let l = self.body.loops.pop().expect("the one just entered");
        let mut ways: Vec<_> = l.exits.into_iter().map(|c| (c, End::On)).collect();
        ways.extend(falls.filter(|f| f.1 != End::Gone));
        if !others {
            ways.push((vec![], End::On));
        }
        self.join(ways);
    }

    /// `/** @var Foo $x */` before a statement. Returns what it says of a value without a name.
    fn said_vars(&mut self, pos: u32, only: Option<&str>) -> Option<Ix> {
        let mut out = None;
        for t in self.tags_before(pos).iter().filter(|t| t.name == "var") {
            let (ty, mut p) = self.type_of(t);
            match p.variable() {
                Some(v) if only.is_none_or(|o| o == v) => {
                    if ty > 0 {
                        let ty = self.ty(T::Said(ty));
                        let e = self.ex(E::As(ty));
                        let n = name(&format!("${v}"));
                        self.body.given.insert(n);
                        self.assign(n, e);
                    }
                }
                Some(_) => {}
                None if ty > 0 => out = Some(self.ty(T::Said(ty))),
                None => out = Some(ty),
            }
        }
        out
    }

    /// An expression on its own.
    fn done(&mut self, e: &Expression<'a>, pos: u32) -> End {
        if self.outline {
            self.declared_by(e);
            return End::On;
        }
        match e {
            Expression::Assignment(a) if a.operator.is_assign() => {
                let said = if self.doc_before(pos).is_some() { self.said_vars(pos, None) } else { None };
                let v = self.assigned(a, said.filter(|t| *t > 0));
                self.handed(e, v);
                let to = self.path(a.lhs).map(|p| p.1);
                self.anything_ran(a.rhs, to);
                if said.is_none() && self.doc_before(pos).is_some() {
                    // `/** @var Foo $x */ $x = ..`: the comment knows better.
                    let refs = self.f.refs.len();
                    self.said_vars(pos, None);
                    self.f.refs.truncate(refs);
                }
                return End::On;
            }
            Expression::Throw(t) => {
                self.expr(t.exception);
                return End::Gone;
            }
            Expression::Construct(Construct::Exit(_) | Construct::Die(_)) => {
                self.expr(e);
                return End::Gone;
            }
            Expression::Binary(b)
                if matches!(
                    b.operator,
                    BinaryOperator::And(_) | BinaryOperator::Or(_) | BinaryOperator::LowAnd(_) | BinaryOperator::LowOr(_)
                ) =>
            {
                let (y, n) = self.test(b.lhs);
                let is_and = matches!(b.operator, BinaryOperator::And(_) | BinaryOperator::LowAnd(_));
                let (go, not) = if is_and { (y, n) } else { (n, y) };
                let way = self.way(&go, |me| me.done(b.rhs, b.rhs.span().start.offset));
                let other = self.way(&not, |_| End::On);
                self.come_together(vec![way, other], &[&go, &not]);
                return End::On;
            }
            _ => {}
        }
        self.said_vars(pos, None);
        let v = self.expr(e);
        self.handed(e, v);
        self.anything_ran(e, None);
        // What a call leaves of what was known: `$this->load()` may put something else in `$this->x`.
        if let Expression::Call(c) = e {
            let on = match c {
                Call::Method(m) => Some(m.object),
                _ => None,
            };
            if let Some(Expression::Variable(Variable::Direct(d))) = on {
                self.forget_below(name(s(d.name)));
            }
            self.asserted(c);
            return End::Maybe(v);
        }
        End::On
    }

    /// What a class holds may be another after any call.
    fn anything_ran(&mut self, e: &Expression<'a>, but: Option<Name>) {
        if let Expression::Call(_) = e {
            let all: Vec<Name> = self.body.held.keys().copied().filter(|p| self.body.statics.contains(p) && Some(*p) != but).collect();
            all.into_iter().for_each(|p| self.drop_path(p));
        }
    }

    /// `load($x);`, `$ok = load($x);`: it may take `$x` by reference and put something else there.
    fn handed(&mut self, e: &Expression<'a>, v: Ix) {
        let (c, v) = match e {
            Expression::Call(c) => (c, v),
            Expression::Assignment(a) => match a.rhs {
                Expression::Call(c) => (c, v),
                _ => return,
            },
            _ => return,
        };
        if !matches!(self.n.exs[v as usize], E::Call(..) | E::Method(..) | E::SMethod(..)) {
            return;
        }
        for (i, x) in c.get_argument_list().arguments.iter().enumerate() {
            let Argument::Positional(p) = x else { break };
            let Expression::Variable(Variable::Direct(d)) = p.value else { continue };
            let n = name(s(d.name));
            if let Some(was) = self.get(n).filter(|e| *e > 1 && s(d.name) != "$this") {
                let e = self.ex(E::Handed(was, v, i as Ix));
                self.put(n, e);
            }
        }
    }

    /// `assert($x instanceof Foo)`, `$this->assertInstanceOf(Foo::class, $x)`.
    fn asserted(&mut self, c: &Call<'a>) {
        let args = &c.get_argument_list().arguments;
        let at = |i: usize| args.get(i).map(|a| a.value());
        let word = match c {
            Call::Function(f) => called(f).unwrap_or(""),
            Call::Method(MethodCall { method: ClassLikeMemberSelector::Identifier(i), .. })
            | Call::StaticMethod(StaticMethodCall { method: ClassLikeMemberSelector::Identifier(i), .. }) => s(i.value),
            _ => "",
        };
        let facts = match word.to_ascii_lowercase().as_str() {
            "assert" | "asserttrue" | "true" | "invariant" => {
                let Some(a) = at(0) else { return };
                let (r, d) = (self.f.refs.len(), self.body.reads.len());
                let f = self.test(a).0;
                self.f.refs.truncate(r);
                self.body.reads.truncate(d);
                f
            }
            "assertinstanceof" | "isinstanceof" => {
                let (Some(a), Some(b)) = (at(0), at(1)) else { return };
                let (class, on) = if word.len() > 13 { (a, b) } else { (b, a) };
                let Some(k) = self.named_class(class) else {
                    let l = self.loosen(on);
                    return self.apply(&l);
                };
                let t = self.ty(T::Class(k, [].into()));
                self.is_a(on, t).0
            }
            _ => return,
        };
        self.apply(&facts);
    }

    // ── Expressions ───────────────────────────────────────────────────────

    /// Puts `v` into what is written on the left.
    fn give(&mut self, to: &Expression<'a>, v: Ix) {
        match to {
            Expression::Variable(Variable::Direct(d)) => {
                let n = name(s(d.name));
                self.body.given.insert(n);
                self.assign(n, v);
            }
            Expression::Variable(x) => {
                self.body.open = true;
                self.variable(x);
                self.forget_all();
            }
            Expression::Array(a) => self.take_apart(&a.elements, v),
            Expression::LegacyArray(a) => self.take_apart(&a.elements, v),
            Expression::List(a) => self.take_apart(&a.elements, v),
            Expression::UnaryPrefix(u) if matches!(u.operator, UnaryPrefixOperator::Reference(_)) => self.give(u.operand, v),
            Expression::Parenthesized(p) => self.give(p.expression, v),
            Expression::ArrayAccess(a) => {
                self.element(a.array);
                self.expr(a.index);
                if let Some((_, p)) = self.path(to) {
                    self.assign(p, v);
                }
            }
            Expression::ArrayAppend(a) => self.element(a.array),
            Expression::Access(Access::Property(p)) => {
                let o = self.expr(p.object);
                if let ClassLikeMemberSelector::Identifier(i) = &p.property {
                    let n = name(s(i.value));
                    self.n.stored.insert(n);
                    self.refer(RefKind::Use, i.span, R::Set(o, n), None);
                    if let Some((_, path)) = self.path(to) {
                        // Of what is declared more may be known than of what is given.
                        let own = self.ex(E::Prop(o, n));
                        let v = if v > 1 { self.ex(E::Known(v, own)) } else { v };
                        self.assign(path, v);
                    }
                } else {
                    self.selector(&p.property);
                }
            }
            Expression::Access(Access::StaticProperty(p)) => {
                self.expr(to);
                let _ = p;
                if let Some((_, path)) = self.path(to) {
                    self.assign(path, v);
                }
            }
            _ => _ = self.expr(to),
        }
    }

    /// `$x[..] = ..` makes `$x` an array where there was none.
    fn element(&mut self, of: &Expression<'a>) {
        match of {
            Expression::Variable(Variable::Direct(d)) => {
                let n = name(s(d.name));
                self.body.given.insert(n);
                self.forget_below(n);
                match self.get(n) {
                    // What an array of it holds is no longer known, what an object is stays.
                    Some(e) if matches!(self.n.exs[e as usize], E::ArrayOf(_)) => self.put(n, 0),
                    Some(_) => {}
                    None => self.put(n, 0),
                }
            }
            Expression::ArrayAccess(a) => {
                self.element(a.array);
                self.expr(a.index);
            }
            Expression::ArrayAppend(a) => self.element(a.array),
            _ => {
                // `$this->x[] = ..` makes `$this->x`, too.
                match of {
                    Expression::Access(Access::Property(p)) => {
                        let o = self.expr(p.object);
                        if let ClassLikeMemberSelector::Identifier(i) = &p.property {
                            self.n.stored.insert(name(s(i.value)));
                        }
                        self.set_or_asked(of, o, &p.property);
                    }
                    _ => _ = self.expr(of),
                }
                if let Some((_, p)) = self.path(of) {
                    self.forget_below(p);
                }
            }
        }
    }

    fn take_apart(&mut self, all: &TokenSeparatedSequence<'a, ArrayElement<'a>>, v: Ix) {
        for e in all.iter() {
            match e {
                ArrayElement::KeyValue(k) => {
                    self.expr(k.key);
                    let x = self.ex(E::At(v));
                    self.give(k.value, x);
                }
                ArrayElement::Value(k) => {
                    let x = self.ex(E::At(v));
                    self.give(k.value, x);
                }
                _ => {}
            }
        }
    }

    fn assigned(&mut self, a: &Assignment<'a>, said: Option<Ix>) -> Ix {
        if a.operator.is_assign() {
            // `$x = &$y`: what is done to one is done to the other.
            let by_ref = matches!(a.rhs, Expression::UnaryPrefix(u) if matches!(u.operator, UnaryPrefixOperator::Reference(_)));
            let v = if by_ref { self.passed(a.rhs, None) } else { self.expr(a.rhs) };
            let v = match said {
                Some(t) => self.ex(E::As(t)),
                None => v,
            };
            self.give(a.lhs, v);
            if let (true, Expression::UnaryPrefix(u)) = (by_ref, a.rhs) {
                self.share(a.lhs);
                self.share(u.operand);
            }
            return v;
        }
        if let AssignmentOperator::Coalesce(_) = a.operator {
            self.quiet_vars += 1;
            let old = self.expr(a.lhs);
            self.quiet_vars -= 1;
            let new = self.expr(a.rhs);
            let v = self.any(vec![old, new]);
            self.give(a.lhs, v);
            return v;
        }
        self.expr(a.lhs);
        self.expr(a.rhs);
        let v = if a.operator.is_arithmetic() { 0 } else { 1 };
        self.give(a.lhs, v);
        v
    }

    fn variable(&mut self, v: &Variable<'a>) -> Ix {
        match v {
            Variable::Direct(d) => {
                let n = s(d.name);
                if n == "$this" {
                    return match self.class {
                        Some(c) => {
                            let held = self.get(name(n));
                            held.unwrap_or_else(|| self.ex(E::This(c, self.bound)))
                        }
                        None => self.get(name(n)).unwrap_or(0),
                    };
                }
                let k = name(n);
                if self.quiet_vars == 0 {
                    let (pos, end) = (d.span.start.offset, d.span.end.offset);
                    let early = self.body.loops.is_empty() && !self.body.given.contains(&k);
                    self.body.reads.push(Read { name: k, pos, end, args: None, from: self.from, early });
                }
                self.get(k).unwrap_or(0)
            }
            Variable::Indirect(i) => {
                self.body.open = true;
                self.expr(i.expression);
                0
            }
            Variable::Nested(n) => {
                self.body.open = true;
                self.variable(n.variable);
                0
            }
        }
    }

    /// `isset($x)`, `$x ?? y`: it need not be there.
    fn asked_for(&mut self, e: &Expression<'a>) -> Ix {
        self.quiet_vars += 1;
        let v = match e {
            Expression::Access(Access::Property(p)) => {
                let o = self.asked_for(p.object);
                self.set_or_asked(e, o, &p.property)
            }
            Expression::Access(Access::NullSafeProperty(p)) => {
                let o = self.asked_for(p.object);
                self.set_or_asked(e, o, &p.property)
            }
            Expression::ArrayAccess(a) => {
                let o = self.asked_for(a.array);
                // By what it is looked up has to be there.
                let quiet = std::mem::take(&mut self.quiet_vars);
                self.expr(a.index);
                self.quiet_vars = quiet;
                let known = self.path(e).and_then(|(_, p)| self.get(p));
                known.unwrap_or_else(|| self.ex(E::At(o)))
            }
            // What a call is given has to be there.
            Expression::Call(_) => {
                let quiet = std::mem::take(&mut self.quiet_vars);
                let v = self.expr(e);
                self.quiet_vars = quiet;
                v
            }
            _ => self.expr(e),
        };
        self.quiet_vars -= 1;
        v
    }

    fn set_or_asked(&mut self, e: &Expression<'a>, o: Ix, m: &ClassLikeMemberSelector<'a>) -> Ix {
        let ClassLikeMemberSelector::Identifier(i) = m else {
            self.selector(m);
            return 0;
        };
        let n = name(s(i.value));
        self.refer(RefKind::Use, i.span, R::Set(o, n), None);
        let known = self.path(e).and_then(|(_, p)| self.get(p));
        known.unwrap_or_else(|| self.ex(E::Prop(o, n)))
    }

    fn selector(&mut self, m: &ClassLikeMemberSelector<'a>) {
        match m {
            ClassLikeMemberSelector::Variable(v) => _ = self.variable(v),
            ClassLikeMemberSelector::Expression(e) => _ = self.expr(e.expression),
            _ => {}
        }
    }

    /// Reads an argument, which the function may take by reference.
    fn passed(&mut self, e: &Expression<'a>, to: Option<(Ix, u32)>) -> Ix {
        let e = match e {
            Expression::UnaryPrefix(u) if matches!(u.operator, UnaryPrefixOperator::Reference(_)) => {
                // `&$x` makes it, if it was not there.
                if let Expression::Variable(Variable::Direct(d)) = u.operand {
                    self.body.given.insert(name(s(d.name)));
                }
                u.operand
            }
            e => e,
        };
        // `foo($x['a'])` may make `$x`, too.
        let mut root = e;
        while let Expression::ArrayAccess(ArrayAccess { array, .. }) | Expression::ArrayAppend(ArrayAppend { array, .. }) = root {
            root = array;
        }
        if let (Some(to), Expression::Variable(Variable::Direct(d))) = (to, root)
            && s(d.name) != "$this"
        {
            let n = self.body.reads.len();
            let v = self.expr(e);
            let k = name(s(d.name));
            for r in self.body.reads[n..].iter_mut().filter(|r| r.name == k) {
                r.args = Some(to);
            }
            return v;
        }
        self.expr(e)
    }

    /// Reads what a call is given. The call's number is known before, as arguments speak of it.
    fn args(&mut self, by: &str, all: Option<&ArgumentList<'a>>) -> Ix {
        if by.contains("xist") {
            for x in all.into_iter().flat_map(|l| l.arguments.iter()) {
                if let Some(k) = self.named_class(x.value()) {
                    self.n.asked.insert(k);
                }
            }
        }
        let c = self.n.calls.len() as u32;
        self.n.calls.push(Args::default());
        let mut a = Args::default();
        for (i, x) in all.into_iter().flat_map(|l| l.arguments.iter()).enumerate() {
            // By its place, or by its place among those with a name.
            let at = if matches!(x, Argument::Named(_)) { NAMED + a.named.len() as u32 } else { i as u32 };
            let v = self.passed(x.value(), Some((c, at)));
            match x {
                Argument::Positional(p) if p.ellipsis.is_some() => a.spread = true,
                Argument::Positional(_) => {
                    a.count += 1;
                    a.exs.push(v);
                }
                Argument::Named(n) => a.named.push((s(n.name.value).into(), self.line(n.name.span.start.offset))),
            }
            self.by_text(x.value());
        }
        self.n.calls[c as usize] = a;
        c
    }

    fn partial(&mut self, all: &PartialArgumentList<'a>) -> Ix {
        let mut a = Args { handle: all.arguments.iter().any(|a| a.value().is_none()), ..Args::default() };
        for x in all.arguments.iter() {
            let v = x.value().map(|v| {
                let e = self.expr(v);
                self.by_text(v);
                e
            });
            match x {
                PartialArgument::Positional(p) if p.ellipsis.is_some() => a.spread = true,
                PartialArgument::Positional(_) => {
                    a.count += 1;
                    a.exs.push(v.unwrap_or(0));
                }
                PartialArgument::Named(n) => a.named.push((s(n.name.value).into(), self.line(n.name.span.start.offset))),
                _ => {}
            }
        }
        self.n.calls.push(a);
        self.n.calls.len() as u32 - 1
    }

    /// `'my_function'`, `'Foo::bar'`: a text may name something.
    fn by_text(&mut self, e: &Expression<'a>) {
        let Expression::Literal(Literal::String(l)) = e else { return };
        let Some(t) = l.value.map(s) else { return };
        self.text_names(t, l.span.start.offset + 1);
    }

    fn text_names(&mut self, t: &str, pos: u32) {
        let ok = |t: &str| {
            !t.is_empty() && !t.as_bytes()[0].is_ascii_digit() && t.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'\\')
        };
        if t.len() > 200 {
            return;
        }
        if let Some((c, m)) = t.split_once("::") {
            if ok(c) && ok(m) {
                let whole = c.replace("\\\\", "\\");
                let k = self.note(&whole);
                self.refer_at(RefKind::Use, pos, pos + c.len() as u32, R::Class(k, Sure::Said), None);
                let e = self.ex(E::Class(k));
                let at = pos + c.len() as u32 + 2;
                self.refer_at(RefKind::Use, at, at + m.len() as u32, R::ByName(e, low(m)), None);
            }
        } else if ok(t) {
            let whole = t.replace("\\\\", "\\");
            if t.contains('\\') {
                let k = self.note(&whole);
                self.refer_at(RefKind::Use, pos, pos + t.len() as u32, R::Class(k, Sure::Said), None);
            }
            self.refer_at(RefKind::Use, pos, pos + t.len() as u32, R::Word(key(&whole)), None);
        }
    }

    fn own(&mut self, how: Own) -> Ix {
        let Some(c) = self.class else { return 0 };
        let e = self.ex(E::Own(c, how));
        if self.bound { self.ex(E::Soft(e)) } else { e }
    }

    /// What stands before `::`.
    fn class_side(&mut self, e: &Expression<'a>, sure: Sure) -> Ix {
        match e {
            Expression::Identifier(i) => {
                let k = self.class_key(s(i.value()));
                self.refer(RefKind::Use, i.span(), R::Class(k, sure), None);
                self.ex(E::Class(k))
            }
            Expression::Self_(_) => self.own(Own::Itself),
            Expression::Static(_) => self.own(Own::Late),
            Expression::Parent(_) => self.own(Own::Parent),
            Expression::Parenthesized(p) => self.class_side(p.expression, sure),
            _ => self.expr(e),
        }
    }

    fn elements(&mut self, all: &TokenSeparatedSequence<'a, ArrayElement<'a>>) -> Ix {
        // `[$this, 'foo']` may be a function.
        let two: Vec<_> = all.iter().filter_map(|e| if let ArrayElement::Value(v) = e { Some(v.value) } else { None }).collect();
        let mut out = vec![];
        let mut first = None;
        for e in all.iter() {
            let v = match e {
                ArrayElement::KeyValue(k) => {
                    self.expr(k.key);
                    self.passed(k.value, None)
                }
                ArrayElement::Value(v) => self.passed(v.value, None),
                ArrayElement::Variadic(v) => {
                    let x = self.expr(v.value);
                    self.ex(E::Each(x))
                }
                ArrayElement::Missing(_) => continue,
            };
            if let ArrayElement::KeyValue(KeyValueArrayElement { value, .. }) | ArrayElement::Value(ValueArrayElement { value }) = e
                && (two.len() != 2 || all.len() != 2)
            {
                self.by_text(value);
            }
            first.get_or_insert(v);
            if !out.contains(&v) {
                out.push(v);
            }
        }
        if let [on, Expression::Literal(Literal::String(l))] = two[..]
            && all.len() == 2
            && let Some(m) = l.value.map(s)
            && !m.is_empty()
            && m.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            let on = match on {
                Expression::Access(Access::ClassConstant(c))
                    if matches!(c.class, Expression::Identifier(_) | Expression::Self_(_) | Expression::Static(_)) =>
                {
                    let n = self.f.refs.len();
                    let e = self.class_side(c.class, Sure::Said);
                    self.f.refs.truncate(n);
                    Some(e)
                }
                Expression::Literal(Literal::String(_)) => self.named_class(on).map(|k| self.ex(E::Class(k))),
                Expression::Variable(_) | Expression::Access(_) | Expression::Call(_) | Expression::Instantiation(_) => first,
                _ => None,
            };
            if let Some(e) = on {
                self.refer_at(RefKind::Use, l.span.start.offset + 1, l.span.end.offset - 1, R::ByName(e, low(m)), None);
            } else {
                two.iter().for_each(|e| self.by_text(e));
            }
        }
        self.ex(E::ArrayOf(out))
    }

    fn expr(&mut self, e: &Expression<'a>) -> Ix {
        self.deep += 1;
        // Deeper than anybody writes by hand.
        let v = if self.deep > 400 { 0 } else { self.expr_(e) };
        self.deep -= 1;
        v
    }

    fn expr_(&mut self, e: &Expression<'a>) -> Ix {
        match e {
            Expression::Parenthesized(p) => self.expr(p.expression),
            Expression::Binary(b) => match b.operator {
                BinaryOperator::NullCoalesce(_) => {
                    let a = self.asked_for(b.lhs);
                    let c = self.expr(b.rhs);
                    self.any(vec![a, c])
                }
                BinaryOperator::And(_)
                | BinaryOperator::Or(_)
                | BinaryOperator::LowAnd(_)
                | BinaryOperator::LowOr(_)
                | BinaryOperator::Instanceof(_)
                | BinaryOperator::Identical(_)
                | BinaryOperator::Equal(_) => {
                    self.test(e);
                    1
                }
                _ => {
                    // A long chain of `.` is as deep as it is long.
                    let mut rights = vec![b.rhs];
                    let mut left = b.lhs;
                    while let Expression::Binary(l) = left
                        && matches!(l.operator, BinaryOperator::StringConcat(_) | BinaryOperator::Addition(_))
                    {
                        rights.push(l.rhs);
                        left = l.lhs;
                    }
                    self.expr(left);
                    rights.into_iter().rev().for_each(|r| _ = self.expr(r));
                    // `GMP + 1`
                    if matches!(b.operator, BinaryOperator::StringConcat(_)) { 1 } else { 0 }
                }
            },
            Expression::UnaryPrefix(u) => {
                if matches!(u.operator, UnaryPrefixOperator::Not(_)) {
                    self.test(u.operand);
                    return 1;
                }
                let v = self.expr(u.operand);
                match u.operator {
                    UnaryPrefixOperator::ErrorControl(_) | UnaryPrefixOperator::Reference(_) => v,
                    UnaryPrefixOperator::ObjectCast(..) | UnaryPrefixOperator::ArrayCast(..) => 0,
                    _ => 1,
                }
            }
            Expression::UnaryPostfix(u) => {
                self.expr(u.operand);
                1
            }
            Expression::Literal(_) => 1,
            Expression::CompositeString(c) => {
                let parts = match c {
                    CompositeString::ShellExecute(x) => &x.parts,
                    CompositeString::Interpolated(x) => &x.parts,
                    CompositeString::Document(x) => &x.parts,
                };
                for p in parts.iter() {
                    match p {
                        StringPart::Expression(e) => _ = self.expr(e),
                        StringPart::BracedExpression(e) => _ = self.expr(e.expression),
                        StringPart::Literal(_) => {}
                    }
                }
                1
            }
            Expression::Assignment(a) => self.assigned(a, None),
            Expression::Conditional(c) => {
                let Some(then) = c.then else {
                    let v = self.expr(c.condition);
                    let b = self.expr(c.r#else);
                    return self.any(vec![v, b]);
                };
                let from = self.f.refs.len();
                let (y, n) = self.test(c.condition);
                let a = self.given_that(&y, |me| me.expr(then));
                let b = self.given_that(&n, |me| me.expr(c.r#else));
                if self.asks(c.condition.span()) {
                    self.depends(from);
                }
                self.any(vec![a, b])
            }
            Expression::Array(a) => self.elements(&a.elements),
            Expression::LegacyArray(a) => self.elements(&a.elements),
            Expression::List(l) => {
                l.elements.iter().for_each(|e| {
                    if let ArrayElement::Value(v) = e {
                        self.expr(v.value);
                    }
                });
                0
            }
            Expression::ArrayAccess(a) => {
                let o = self.expr(a.array);
                self.expr(a.index);
                let known = self.path(e).and_then(|(_, p)| self.get(p));
                known.unwrap_or_else(|| self.ex(E::At(o)))
            }
            Expression::ArrayAppend(a) => {
                self.element(a.array);
                0
            }
            Expression::AnonymousClass(c) => self.anonymous(c),
            Expression::Closure(c) => self.closure(c),
            Expression::ArrowFunction(c) => self.arrow(c),
            Expression::Variable(v) => self.variable(v),
            Expression::ConstantAccess(c) => {
                let n = s(c.name.value());
                if ["true", "false", "null"].iter().any(|w| n.eq_ignore_ascii_case(w)) {
                    return 1;
                }
                let (a, b) = self.either(n, false);
                self.refer(RefKind::Use, c.name.span(), R::Const(a, b), None);
                self.ex(E::Global(a, b))
            }
            Expression::Identifier(i) => {
                let k = self.class_key(s(i.value()));
                self.ex(E::Class(k))
            }
            Expression::Match(m) => {
                self.expr(m.expression);
                let is_true = matches!(m.expression, Expression::Literal(Literal::True(_)));
                let mut all = vec![];
                for a in m.arms.iter() {
                    match a {
                        MatchArm::Expression(a) => {
                            let mut facts: Option<Facts> = None;
                            for c in a.conditions.iter() {
                                if is_true {
                                    let f = self.test(c).0;
                                    facts = Some(match facts {
                                        Some(g) => self.either_way(&g, &f),
                                        None => f,
                                    });
                                } else {
                                    self.expr(c);
                                }
                            }
                            let v = self.given_that(&facts.unwrap_or_default(), |me| me.expr(a.expression));
                            all.push(v);
                        }
                        MatchArm::Default(a) => all.push(self.expr(a.expression)),
                    }
                }
                self.any(all)
            }
            Expression::Yield(y) => {
                self.body.is_gen = true;
                match y {
                    Yield::Value(v) => v.value.into_iter().for_each(|v| _ = self.expr(v)),
                    Yield::Pair(p) => {
                        self.expr(p.key);
                        self.expr(p.value);
                    }
                    Yield::From(f) => _ = self.expr(f.iterator),
                }
                0
            }
            Expression::Construct(c) => {
                match c {
                    Construct::Isset(i) => i.values.iter().for_each(|v| _ = self.asked_for(v)),
                    Construct::Empty(i) => _ = self.asked_for(i.value),
                    Construct::Eval(i) => {
                        self.expr(i.value);
                        self.body.open = true;
                        self.n.open = true;
                    }
                    Construct::Include(_) | Construct::IncludeOnce(_) | Construct::Require(_) | Construct::RequireOnce(_) => {
                        self.body.open = true;
                        self.included(c);
                    }
                    Construct::Print(p) => _ = self.expr(p.value),
                    Construct::Exit(x) => _ = x.arguments.as_ref().map(|a| self.args("", Some(a))),
                    Construct::Die(x) => _ = x.arguments.as_ref().map(|a| self.args("", Some(a))),
                }
                if matches!(c, Construct::Isset(_) | Construct::Empty(_) | Construct::Print(_)) { 1 } else { 0 }
            }
            Expression::Throw(t) => {
                self.expr(t.exception);
                let t = self.ty(T::Never);
                self.ex(E::As(t))
            }
            Expression::Clone(c) => self.expr(c.object),
            Expression::Call(c) => self.call(c, e),
            Expression::PartialApplication(p) => {
                match p {
                    PartialApplication::Function(f) => {
                        let a = self.partial(&f.argument_list);
                        if let Expression::Identifier(i) = f.function {
                            let (x, y) = self.either(s(i.value()), true);
                            self.refer(RefKind::Call, i.span(), R::Fun(x, y, a), None);
                        } else {
                            self.expr(f.function);
                        }
                    }
                    PartialApplication::Method(m) => {
                        let o = self.expr(m.object);
                        let a = self.partial(&m.argument_list);
                        match &m.method {
                            ClassLikeMemberSelector::Identifier(i) => {
                                self.refer(RefKind::Call, i.span, R::Method(o, low(s(i.value)), a), None);
                            }
                            x => self.selector(x),
                        }
                    }
                    PartialApplication::StaticMethod(m) => {
                        let o = self.class_side(m.class, Sure::Yes);
                        let a = self.partial(&m.argument_list);
                        match &m.method {
                            ClassLikeMemberSelector::Identifier(i) => {
                                self.refer(RefKind::Call, i.span, R::SMethod(o, low(s(i.value)), a), None);
                            }
                            x => self.selector(x),
                        }
                    }
                }
                let k = key("Closure");
                let t = self.ty(T::Class(k, [].into()));
                self.ex(E::As(t))
            }
            Expression::Access(a) => match a {
                Access::Property(PropertyAccess { object, property, .. })
                | Access::NullSafeProperty(NullSafePropertyAccess { object, property, .. }) => {
                    let o = self.expr(object);
                    let ClassLikeMemberSelector::Identifier(i) = property else {
                        self.selector(property);
                        return 0;
                    };
                    let n = name(s(i.value));
                    self.refer(RefKind::Use, i.span, R::Prop(o, n), None);
                    let known = self.path(e).and_then(|(_, p)| self.get(p));
                    known.unwrap_or_else(|| self.ex(E::Prop(o, n)))
                }
                Access::StaticProperty(p) => {
                    let o = self.class_side(p.class, Sure::Yes);
                    let Variable::Direct(d) = &p.property else {
                        self.variable(&p.property);
                        return 0;
                    };
                    let n = name(&s(d.name)[1..]);
                    let span = Span { start: d.span.start.forward(1), ..d.span };
                    self.refer(RefKind::Use, span, R::SProp(o, n), None);
                    let known = self.path(e).and_then(|(_, p)| self.get(p));
                    known.unwrap_or_else(|| self.ex(E::SProp(o, n)))
                }
                Access::ClassConstant(c) => {
                    let ClassLikeConstantSelector::Identifier(i) = &c.constant else {
                        self.class_side(c.class, Sure::Yes);
                        if let ClassLikeConstantSelector::Expression(x) = &c.constant {
                            self.expr(x.expression);
                        }
                        return 0;
                    };
                    if i.value.eq_ignore_ascii_case(b"class") {
                        // Tests name classes that are not there on purpose.
                        return self.class_side(c.class, if self.is_test { Sure::Named } else { Sure::Yes });
                    }
                    let o = self.class_side(c.class, Sure::Yes);
                    let n = name(s(i.value));
                    self.refer(RefKind::Use, i.span, R::CConst(o, n), None);
                    self.ex(E::Const(o, n))
                }
            },
            Expression::Instantiation(i) => {
                let class = match i.class {
                    Expression::Identifier(n) => {
                        let k = self.class_key(s(n.value()));
                        self.ex(E::Class(k))
                    }
                    c => self.class_side(c, Sure::Yes),
                };
                let a = self.args("", i.argument_list.as_ref());
                if matches!(i.class, Expression::Identifier(_) | Expression::Self_(_) | Expression::Static(_) | Expression::Parent(_)) {
                    let n = &self.n.calls[a as usize];
                    let argc = n.count + n.named.len() as u32;
                    self.refer(RefKind::New, i.class.span(), R::New(class, a), Some(argc));
                }
                self.ex(E::New(class))
            }
            Expression::MagicConstant(_) => 1,
            Expression::Pipe(p) => {
                self.expr(p.input);
                self.expr(p.callable);
                0
            }
            // `new static`, `$x instanceof self` are read where they stand.
            Expression::Parent(_) | Expression::Static(_) | Expression::Self_(_) => self.class_side(e, Sure::Yes),
            Expression::Error(_) => 0,
            #[allow(unreachable_patterns)]
            _ => 0,
        }
    }

    fn call(&mut self, c: &Call<'a>, e: &Expression<'a>) -> Ix {
        let argc = |me: &Self, a: Ix| {
            let a = &me.n.calls[a as usize];
            (!a.spread).then_some(a.count + a.named.len() as u32)
        };
        match c {
            Call::Function(f) => {
                let Expression::Identifier(i) = f.function else {
                    let v = self.expr(f.function);
                    self.args("", Some(&f.argument_list));
                    return self.ex(E::Invoke(v));
                };
                let n = s(i.value());
                self.special(f);
                // What is in the function given to `it(..)` belongs to that test.
                let up = self.pest.take().map(|d| self.from.replace(d));
                let a = self.args(n, Some(&f.argument_list));
                up.into_iter().for_each(|u| self.from = u);
                let (x, y) = self.either(n, true);
                self.refer(RefKind::Call, i.span(), R::Fun(x, y, a), argc(self, a));
                self.ex(E::Call(x, y, a))
            }
            Call::Method(MethodCall { object, method, argument_list, .. })
            | Call::NullSafeMethod(NullSafeMethodCall { object, method, argument_list, .. }) => {
                let o = self.expr(object);
                let by = if let ClassLikeMemberSelector::Identifier(i) = method { s(i.value) } else { "" };
                let a = self.args(by, Some(argument_list));
                let ClassLikeMemberSelector::Identifier(i) = method else {
                    self.selector(method);
                    return 0;
                };
                let n = low(s(i.value));
                self.refer(RefKind::Call, i.span, R::Method(o, n, a), argc(self, a));
                self.mocked(s(i.value), argument_list);
                let known = self.path(e).and_then(|(_, p)| self.get(p));
                known.unwrap_or_else(|| self.ex(E::Method(o, n, a)))
            }
            Call::StaticMethod(m) => {
                let o = self.class_side(m.class, Sure::Yes);
                let by = if let ClassLikeMemberSelector::Identifier(i) = &m.method { s(i.value) } else { "" };
                let a = self.args(by, Some(&m.argument_list));
                let ClassLikeMemberSelector::Identifier(i) = &m.method else {
                    self.selector(&m.method);
                    return 0;
                };
                let n = low(s(i.value));
                self.refer(RefKind::Call, i.span, R::SMethod(o, n, a), argc(self, a));
                self.ex(E::SMethod(o, n, a))
            }
        }
    }

    /// `$mock->method('save')`: a method by its name.
    fn mocked(&mut self, by: &str, list: &ArgumentList<'a>) {
        if !matches!(
            by,
            "method"
                | "shouldReceive"
                | "allows"
                | "expects"
                | "shouldHaveReceived"
                | "shouldNotReceive"
                | "onlyMethods"
                | "setMethods"
                | "addMethods"
        ) {
            return;
        }
        let one = |me: &mut Self, e: &Expression<'a>| {
            if let Expression::Literal(Literal::String(l)) = e
                && let Some(t) = l.value.map(s)
                && !t.is_empty()
                && t.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
            {
                me.refer_at(RefKind::Use, l.span.start.offset + 1, l.span.end.offset - 1, R::ByName(0, low(t)), None);
            }
        };
        for a in list.arguments.iter() {
            match a.value() {
                Expression::Array(x) => x.elements.iter().for_each(|e| {
                    if let ArrayElement::Value(v) = e {
                        one(self, v.value);
                    }
                }),
                e => one(self, e),
            }
        }
    }

    /// Functions that make names, or ask for them.
    fn special(&mut self, f: &FunctionCall<'a>) {
        let Some(n) = called(f) else { return };
        let args = &f.argument_list.arguments;
        let text = |i: usize| match args.get(i).map(|a| a.value()) {
            Some(Expression::Literal(Literal::String(l))) => l.value.map(s).map(|t| (t, l.span)),
            _ => None,
        };
        match n.trim_start_matches('\\').to_ascii_lowercase().as_str() {
            "define" => match text(0) {
                Some((t, span)) => {
                    let t = t.replace("\\\\", "\\");
                    let word = t.rsplit('\\').next().unwrap_or(&t).to_string();
                    let pos = span.start.offset + 1 + (t.len() - word.len()) as u32;
                    let def = self.def(Kind::Variable, &word, pos, f.span(), None, None, true);
                    self.n.consts.push((const_key(&t), def));
                }
                None => self.n.open = true,
            },
            "class_alias" => {
                let of = |me: &mut Self, i: usize| args.get(i).and_then(|a| me.named_class(a.value()));
                if let (Some(old), Some(new)) = (of(self, 0), of(self, 1)) {
                    self.n.aliases.push((old, new));
                    self.n.asked.insert(new);
                }
            }
            "class_exists" | "interface_exists" | "trait_exists" | "enum_exists" | "function_exists" | "is_callable" | "defined"
            | "constant" | "is_a" | "method_exists" | "property_exists" => {
                for i in 0..2 {
                    if let Some(k) = args.get(i).and_then(|a| self.named_class(a.value())) {
                        self.n.asked.insert(k);
                    }
                    if let Some((t, _)) = text(i) {
                        let whole = t.replace("\\\\", "\\");
                        self.n.asked.extend(whole.split("::").flat_map(|w| [const_key(w), key(w)]));
                    }
                }
            }
            "extract" | "parse_str" | "get_defined_vars" => {
                self.body.open = true;
                self.forget_all();
            }
            "eval" => self.n.open = true,
            "func_get_args" | "func_num_args" | "func_get_arg" => self.body.any_args = true,
            "compact" => {
                // What it names is used by it.
                for a in args.iter() {
                    if !matches!(a.value(), Expression::Literal(_)) {
                        self.body.open = true;
                    }
                }
            }
            "it" | "test" | "describe" | "todo" | "arch" if self.is_test && self.class.is_none() => {
                if let Some((t, span)) = text(0) {
                    let kind = Kind::Test;
                    let def = self.def(kind, t, span.start.offset + 1, f.span(), None, None, false);
                    if let Some(d) = def {
                        self.f.defs[d as usize].parent = self.from;
                        self.f.defs[d as usize].name = if n == "it" { format!("it {t}").into() } else { t.into() };
                        self.pest = Some(d);
                    }
                }
            }
            _ => {}
        }
    }

    /// `require __DIR__ . '/x.php'`
    fn included(&mut self, c: &Construct<'a>) {
        let v = match c {
            Construct::Include(i) => i.value,
            Construct::IncludeOnce(i) => i.value,
            Construct::Require(i) => i.value,
            Construct::RequireOnce(i) => i.value,
            _ => return,
        };
        if !self.outline {
            self.expr(v);
        }
        if let Some(p) = here_path(v) {
            let must = matches!(c, Construct::Require(_) | Construct::RequireOnce(_));
            let p: Str = p.into();
            self.f.specs.push(p.clone());
            if !self.outline && must {
                self.f.spec_refs.push((p, WHOLE));
                let at = v.span();
                self.f.refs.push(Ref {
                    target: Target::Spec(self.f.spec_refs.len() as u32 - 1),
                    kind: RefKind::Import,
                    pos: at.start.offset,
                    line: self.line(at.start.offset),
                    argc: None,
                    from: self.from,
                });
            }
        }
    }

    // ── Functions ─────────────────────────────────────────────────────────

    fn params(&mut self, list: &FunctionLikeParameterList<'a>, tags: &[Tag<'a>]) -> Vec<Param> {
        let mut said: Vec<(&str, Ix)> = vec![];
        for t in tags.iter().filter(|t| t.name == "param") {
            let (ty, mut p) = self.type_of(t);
            if let Some(v) = p.variable()
                && !said.iter().any(|s| s.0 == v)
            {
                said.push((v, ty));
            }
        }
        let mut out = vec![];
        for p in list.parameters.iter() {
            self.attributes(&p.attribute_lists);
            let n = &s(p.variable.name)[1..];
            let own = p.hint.as_ref().map(|h| self.hint(h));
            let doc = said.iter().find(|s| s.0 == n).map(|s| s.1).filter(|t| *t > 0);
            let ty = self.better(doc, own);
            let rest = p.ellipsis.is_some();
            if let (Some(d), false) = (&p.default_value, self.outline) {
                self.expr(d.value);
            }
            out.push(Param { name: n.into(), ty, optional: rest || p.default_value.is_some(), rest, by_ref: p.ampersand.is_some() });
        }
        out
    }

    /// Reads what is in a function: its body, with its parameters given.
    fn inside(&mut self, fun: Ix, mut body: Body, read: impl FnOnce(&mut Self)) {
        body.fun = fun;
        let outer = std::mem::replace(&mut self.body, body);
        let quiet = std::mem::take(&mut self.quiet_vars);
        for i in 0..self.n.funs[fun as usize].params.len() {
            let n = name(&format!("${}", self.n.funs[fun as usize].params[i].name));
            let e = self.ex(E::Param(fun, i as u32));
            self.body.given.insert(n);
            self.assign(n, e);
        }
        read(self);
        self.settle();
        self.quiet_vars = quiet;
        let done = std::mem::replace(&mut self.body, outer);
        let f = &mut self.n.funs[fun as usize];
        f.gives = done.gives;
        f.is_gen = done.is_gen;
        f.any_args = done.any_args;
        // A closure without a list of what it uses takes it from outside.
    }

    /// Notes the variables that nothing gave a value to.
    fn settle(&mut self) {
        let b = &mut self.body;
        let reads = std::mem::take(&mut b.reads);
        if b.top || b.open || self.outline {
            return;
        }
        const ALWAYS: [Name; 12] = [
            name("$this"),
            name("$GLOBALS"),
            name("$_SERVER"),
            name("$_GET"),
            name("$_POST"),
            name("$_FILES"),
            name("$_COOKIE"),
            name("$_SESSION"),
            name("$_REQUEST"),
            name("$_ENV"),
            name("$http_response_header"),
            name("$argv"),
        ];
        let given = std::mem::take(&mut b.given);
        let mut missing: FxHashMap<Name, Vec<Read>> = FxHashMap::default();
        let jumps = self.text.contains("goto ");
        let lost = |r: &Read| !given.contains(&r.name) || r.early && !jumps;
        for r in reads.into_iter().filter(|r| lost(r) && !ALWAYS.contains(&r.name)) {
            missing.entry(r.name).or_default().push(r);
        }
        self.body.given = given;
        let mut all: Vec<_> = missing.into_values().collect();
        all.sort_by_key(|v| v[0].pos);
        for v in all {
            // Any function that takes it by reference may have made it.
            let from = self.n.passed.len() as u32;
            self.n.passed.extend(v.iter().filter_map(|r| r.args));
            let to = self.n.passed.len() as u32;
            for r in v {
                let was = std::mem::replace(&mut self.from, r.from);
                self.refer_at(RefKind::Use, r.pos, r.end, R::Var(from, to), None);
                self.from = was;
            }
        }
    }

    fn returned(&mut self, h: Option<&FunctionLikeReturnTypeHint<'a>>, tags: &[Tag<'a>]) -> Option<Ix> {
        let own = h.map(|h| self.hint(&h.hint));
        let doc = tags.iter().find(|t| t.name == "return").map(|t| self.type_of(t).0).filter(|t| *t > 0);
        self.better(doc, own)
    }

    /// What the comment says is more exact, if it says anything, and less sure.
    fn better(&mut self, doc: Option<Ix>, own: Option<Ix>) -> Option<Ix> {
        let Some(d) = doc else { return own };
        let is_class = |t: Ix| matches!(self.n.tys[t as usize], T::Class(..) | T::Own(..) | T::This(_));
        let sure = own.is_some_and(|t| {
            is_class(t) || matches!(&self.n.tys[t as usize], T::Union(all) | T::Both(all) if all.iter().any(|t| is_class(*t)))
        });
        Some(if sure { d } else { self.ty(T::Said(d)) })
    }

    fn declares(&mut self) {
        let k = key(&self.space.path);
        if !self.n.spaces.contains(&k) {
            self.n.spaces.push(k);
        }
    }

    fn function(&mut self, f: &Function<'a>) {
        let n = s(f.name.value);
        let whole = self.here(n);
        let tags = self.tags_before(f.span().start.offset);
        let body = f.body.left_brace.start.offset;
        let def = self.def(Kind::Function, n, f.name.span.start.offset, f.span(), Some(body), None, true);
        let up = {
            let to = def.or(self.from);
            std::mem::replace(&mut self.from, to)
        };
        let class = self.class.take();
        let tparams = self.templates(&tags);
        let params = self.params(&f.parameter_list, &tags);
        let ret = self.returned(f.return_type_hint.as_ref(), &tags);
        let line = self.line(f.name.span.start.offset);
        self.n.funs.push(Fun { name: n.into(), key: key(&whole), def, params, ret, tparams, line, ..Fun::default() });
        let i = self.n.funs.len() as u32 - 1;
        self.n.top.push(i);
        self.declares();
        if !self.outline {
            self.inside(i, Body::default(), |me| _ = me.block(&f.body));
        }
        self.tparams.pop();
        self.class = class;
        self.from = up;
    }

    fn closure(&mut self, c: &Closure<'a>) -> Ix {
        self.attributes(&c.attribute_lists);
        let tags = self.tags_before(c.span().start.offset);
        let params = self.params(&c.parameter_list, &tags);
        let ret = c.return_type_hint.as_ref().map(|h| self.hint(&h.hint));
        let mut b = Body { top: false, ..Body::default() };
        for v in c.use_clause.iter().flat_map(|u| u.variables.iter()) {
            let n = name(s(v.variable.name));
            if v.ampersand.is_some() {
                // It is made here if it was not there, and changed in there.
                self.body.given.insert(n);
                b.held.insert(n, Held { ex: 0, at: 0 });
                self.put(n, 0);
            } else {
                let x = self.variable(&Variable::Direct(v.variable.clone()));
                b.held.insert(n, Held { ex: x, at: 0 });
            }
            b.given.insert(n);
        }
        let line = self.line(c.span().start.offset);
        self.n.funs.push(Fun { params, ret, line, ..Fun::default() });
        let i = self.n.funs.len() as u32 - 1;
        let bound = std::mem::replace(&mut self.bound, true);
        let this = self.get(name("$this"));
        this.into_iter().for_each(|t| _ = b.held.insert(name("$this"), Held { ex: t, at: 0 }));
        self.inside(i, b, |me| _ = me.block(&c.body));
        self.bound = bound;
        self.ex(E::Closure(i))
    }

    fn arrow(&mut self, c: &ArrowFunction<'a>) -> Ix {
        self.attributes(&c.attribute_lists);
        let tags = self.tags_before(c.span().start.offset);
        let params = self.params(&c.parameter_list, &tags);
        let ret = c.return_type_hint.as_ref().map(|h| self.hint(&h.hint));
        // It sees all there is around it, which it leaves as it is.
        let paths: Vec<Name> = self.body.held.keys().copied().collect();
        let mut held = FxHashMap::default();
        for p in paths {
            if let Some(ex) = self.get(p) {
                held.insert(p, Held { ex, at: 0 });
            }
        }
        let b = Body {
            held,
            given: self.body.given.clone(),
            below: self.body.below.clone(),
            open: self.body.open,
            top: true,
            ..Body::default()
        };
        let line = self.line(c.span().start.offset);
        self.n.funs.push(Fun { params, ret, line, ..Fun::default() });
        let i = self.n.funs.len() as u32 - 1;
        let bound = std::mem::replace(&mut self.bound, true);
        let own: Vec<Name> = self.n.funs[i as usize].params.iter().map(|p| name(&format!("${}", p.name))).collect();
        let mut reads = vec![];
        self.inside(i, b, |me| {
            let e = me.expr(c.expression);
            me.body.gives.push(e);
            reads = std::mem::take(&mut me.body.reads);
            let given = std::mem::take(&mut me.body.given);
            reads.retain(|r| !own.contains(&r.name) && !given.contains(&r.name));
        });
        // What it does not have itself is asked of the function around.
        if self.quiet_vars == 0 {
            let once = self.body.loops.is_empty();
            self.body.reads.extend(reads.into_iter().map(|r| Read { early: r.early && once, ..r }));
        }
        self.bound = bound;
        self.ex(E::Closure(i))
    }

    fn attributes(&mut self, all: &Sequence<'a, AttributeList<'a>>) {
        if self.outline {
            return;
        }
        for a in all.iter().flat_map(|l| l.attributes.iter()) {
            let k = self.class_key(s(a.name.value()));
            let class = self.ex(E::Class(k));
            let c = match &a.argument_list {
                Some(l) => self.partial(l),
                None => {
                    self.n.calls.push(Args::default());
                    self.n.calls.len() as u32 - 1
                }
            };
            // Nobody makes it unless it is asked for, and it need not be there.
            let _ = (class, c);
            self.refer(RefKind::Use, a.name.span(), R::Class(k, Sure::Named), None);
        }
    }

    // ── Classes ───────────────────────────────────────────────────────────

    fn anonymous(&mut self, c: &AnonymousClass<'a>) -> Ix {
        if let Some(l) = &c.argument_list {
            self.partial(l);
        }
        let ext = c.extends.iter().flat_map(|e| e.types.iter()).collect();
        let imp = c.implements.iter().flat_map(|e| e.types.iter()).collect();
        let i = self.class(None, c.span(), c.left_brace, Sort::Class, ext, imp, &c.members, &c.attribute_lists);
        let e = self.ex(E::Own(i, Own::Itself));
        self.ex(E::New(e))
    }

    fn base(&mut self, i: &Identifier<'a>, tags: &[Tag<'a>], words: &[&str]) -> Base {
        let k = self.class_key(s(i.value()));
        self.refer(RefKind::Extends, i.span(), R::Class(k, Sure::Yes), None);
        for t in tags.iter().filter(|t| words.contains(&t.name)) {
            let mut p = Parser::new(self.text, t);
            if let D::Of(w, _, args) = p.ty()
                && self.class_key(w) == k
            {
                let args: Vec<Ix> = args.iter().map(|d| self.said(d)).collect();
                return Base { key: k, args: args.into() };
            }
        }
        Base { key: k, args: [].into() }
    }

    #[allow(clippy::too_many_arguments)]
    fn class(
        &mut self,
        named: Option<(&str, Span)>,
        whole: Span,
        brace: Span,
        sort: Sort,
        extends: Vec<&Identifier<'a>>,
        implements: Vec<&Identifier<'a>>,
        members: &Sequence<'a, ClassLikeMember<'a>>,
        attributes: &Sequence<'a, AttributeList<'a>>,
    ) -> Ix {
        let tags = if named.is_some() { self.tags_before(whole.start.offset) } else { vec![] };
        let pos = named.map_or(whole.start.offset, |n| n.1.start.offset);
        let n = named.map_or("", |n| n.0);
        let kind = match sort {
            Sort::Interface => Kind::Interface,
            Sort::Enum => Kind::Enum,
            _ => Kind::Class,
        };
        let path = self.here(n);
        // One without a name goes by where it stands.
        let k = if named.is_some() {
            self.declares();
            let k = key(&path);
            if !self.outline {
                self.n.names.entry(k).or_insert_with(|| path.as_str().into());
            }
            k
        } else {
            name(&format!("{}@{pos}", self.space.path))
        };
        let def = if named.is_some() { self.def(kind, n, pos, whole, Some(brace.start.offset), None, true) } else { None };
        let line = self.line(pos);
        self.n.classes.push(super::Class { key: k, name: n.into(), def, sort, line, ..super::Class::default() });
        let c = self.n.classes.len() as u32 - 1;
        let up = (
            {
                let to = def.or(self.from);
                std::mem::replace(&mut self.from, to)
            },
            self.class.replace(c),
            std::mem::replace(&mut self.bound, false),
        );
        // What is around it is not seen in it.
        let outer = std::mem::replace(&mut self.body, Body { top: true, ..Body::default() });
        let kept = if named.is_some() { std::mem::take(&mut self.tparams) } else { vec![] };
        self.attributes(attributes);
        let tparams = self.templates(&tags);
        let extends: Vec<Base> = extends.into_iter().map(|i| self.base(i, &tags, &["extends", "template-extends"])).collect();
        let implements: Vec<Base> =
            implements.into_iter().map(|i| self.base(i, &tags, &["implements", "extends", "template-implements"])).collect();
        let open = attributes
            .iter()
            .flat_map(|l| l.attributes.iter())
            .any(|a| s(a.name.last_segment()).eq_ignore_ascii_case("AllowDynamicProperties"));
        let test_like = |b: &Base, me: &Self| {
            let n = me.n.names.get(&b.key).map_or("", |n| &**n);
            n.ends_with("Test") || n.ends_with("TestCase") || n.ends_with("TestCaseBase")
        };
        let is_test = sort == Sort::Class && (n.ends_with("Test") && self.is_test || extends.iter().any(|b| test_like(b, self)));
        {
            let me = &mut self.n.classes[c as usize];
            (me.extends, me.implements, me.tparams, me.open) = (extends, implements, tparams, open);
        }
        for t in &tags {
            self.class_tag(c, t);
        }
        for m in members.iter() {
            self.class_member(c, def, m, is_test);
        }
        self.tparams.pop();
        if named.is_some() {
            self.tparams = kept;
        }
        self.settle();
        self.body = outer;
        (self.from, self.class, self.bound) = up;
        c
    }

    /// What the comment on a class adds to it.
    fn class_tag(&mut self, c: Ix, t: &Tag<'a>) {
        match t.name {
            "property" | "property-read" | "property-write" => {
                let (ty, mut p) = self.type_of(t);
                let v = p.variable().or_else(|| {
                    // `@property $x`
                    let mut p = Parser::new(self.text, t);
                    p.variable()
                });
                match v {
                    Some(v) => {
                        let ty = self.ty(T::Said(ty));
                        let prop = Prop { name: name(v), def: None, ty: Some(ty), ex: None, seen: Seen::Public, is_static: false };
                        self.n.classes[c as usize].props.push(prop);
                    }
                    None => self.n.classes[c as usize].open = true,
                }
            }
            "method" => {
                let mut p = Parser::new(self.text, t);
                p.skip();
                // `static Foo bar(..)`, `static bar()`, `bar()`
                let start = p.at;
                let (w, _) = p.word();
                let mut is_static = w == "static";
                let after = p.at;
                p.skip();
                if self.text.as_bytes().get(after) == Some(&b'(') {
                    is_static = false;
                }
                if !is_static || self.text.as_bytes().get(p.at) == Some(&b'(') {
                    p.at = start;
                }
                let d = p.ty();
                p.skip();
                let (n, _) = p.word();
                let (n, ret) = match (n.is_empty(), &d) {
                    (false, d) => {
                        let t = self.said(d);
                        (n, if t > 0 { self.ty(T::Said(t)) } else { 0 })
                    }
                    (true, D::Fn(w, ..) | D::Word(w, _)) => (*w, 0),
                    _ => return,
                };
                let k = low(n);
                let any = Param { name: "args".into(), ty: None, optional: true, rest: true, by_ref: false };
                self.n.funs.push(Fun {
                    name: n.into(),
                    class: Some(c),
                    params: vec![any],
                    ret: (ret > 0).then_some(ret),
                    ..Fun::default()
                });
                let fun = self.n.funs.len() as u32 - 1;
                let m = super::Method { name: k, fun, seen: Seen::Public, is_static, is_abstract: false, said: true, instead: false };
                self.n.classes[c as usize].methods.push(m);
            }
            "mixin" => {
                let t = self.type_of(t).0;
                self.n.classes[c as usize].mixins.push(t);
            }
            _ => {}
        }
    }

    fn class_member(&mut self, c: Ix, owner: Option<DefIx>, m: &ClassLikeMember<'a>, is_test: bool) {
        match m {
            ClassLikeMember::TraitUse(u) => {
                let tags = self.tags_before(u.span().start.offset);
                for t in u.trait_names.iter() {
                    let b = self.base(t, &tags, &["use", "template-use"]);
                    self.n.classes[c as usize].traits.push(b);
                }
                if let TraitUseSpecification::Concrete(x) = &u.specification {
                    for a in x.adaptations.iter() {
                        let of = |me: &mut Self, r: &TraitUseAbsoluteMethodReference<'a>| {
                            let k = me.class_key(s(r.trait_name.value()));
                            me.refer(RefKind::Use, r.trait_name.span(), R::Class(k, Sure::Yes), None);
                            let e = me.ex(E::Class(k));
                            let n = low(s(r.method_name.value));
                            me.refer(RefKind::Use, r.method_name.span, R::ByName(e, n), None);
                            (k, n)
                        };
                        match a {
                            TraitUseAdaptation::Precedence(p) => {
                                let (_, n) = of(self, &p.method_reference);
                                for t in p.trait_names.iter() {
                                    let k = self.class_key(s(t.value()));
                                    self.refer(RefKind::Use, t.span(), R::Class(k, Sure::Yes), None);
                                    self.n.classes[c as usize].instead.push((k, n));
                                }
                            }
                            TraitUseAdaptation::Alias(p) => {
                                let (k, n) = match &p.method_reference {
                                    TraitUseMethodReference::Absolute(r) => of(self, r),
                                    TraitUseMethodReference::Identifier(i) => {
                                        let n = low(s(i.value));
                                        let e = self.ex(E::This(c, false));
                                        self.refer(RefKind::Use, i.span, R::ByName(e, n), None);
                                        (0, n)
                                    }
                                };
                                let new = p.alias.as_ref().map_or(n, |a| low(s(a.value)));
                                let seen = p.modifier.as_ref().map(|m| seen_by(std::iter::once(m)));
                                self.n.classes[c as usize].renames.push((k, n, new, seen));
                            }
                        }
                    }
                }
            }
            ClassLikeMember::Constant(k) => {
                self.attributes(&k.attribute_lists);
                let ty = k.hint.as_ref().map(|h| self.hint(h));
                for i in k.items.iter() {
                    let n = s(i.name.value);
                    let def = self.def(Kind::Property, n, i.name.span.start.offset, k.span(), None, owner, false);
                    let up = {
                        let to = def.or(self.from);
                        std::mem::replace(&mut self.from, to)
                    };
                    let ex = if self.outline { None } else { Some(self.expr(i.value)) };
                    self.from = up;
                    let p = Prop { name: name(n), def, ty, ex, seen: seen_by(k.modifiers.iter()), is_static: true };
                    self.n.classes[c as usize].consts.push(p);
                }
            }
            ClassLikeMember::EnumCase(k) => {
                self.attributes(&k.attribute_lists);
                let (i, v) = match &k.item {
                    EnumCaseItem::Unit(u) => (&u.name, None),
                    EnumCaseItem::Backed(b) => (&b.name, Some(b.value)),
                };
                let n = s(i.value);
                let def = self.def(Kind::Property, n, i.span.start.offset, k.span(), None, owner, false);
                if let (Some(v), false) = (v, self.outline) {
                    self.expr(v);
                }
                let ty = self.ty(T::Own(c, Own::Itself));
                let p = Prop { name: name(n), def, ty: Some(ty), ex: None, seen: Seen::Public, is_static: true };
                self.n.classes[c as usize].consts.push(p);
            }
            ClassLikeMember::Property(p) => {
                let (lists, modifiers, hint, items): (_, _, _, Vec<&PropertyItem>) = match p {
                    Property::Plain(p) => (&p.attribute_lists, &p.modifiers, &p.hint, p.items.iter().collect()),
                    Property::Hooked(p) => (&p.attribute_lists, &p.modifiers, &p.hint, vec![&p.item]),
                };
                self.attributes(lists);
                let own = hint.as_ref().map(|h| self.hint(h));
                let tags = self.tags_before(p.span().start.offset);
                let doc = tags.iter().find(|t| t.name == "var").map(|t| self.type_of(t).0).filter(|t| *t > 0);
                for i in items {
                    let (v, init) = match i {
                        PropertyItem::Abstract(a) => (&a.variable, None),
                        PropertyItem::Concrete(c) => (&c.variable, Some(c.value)),
                    };
                    let n = &s(v.name)[1..];
                    let def = self.def(Kind::Property, n, v.span.start.offset + 1, p.span(), None, owner, false);
                    let up = {
                        let to = def.or(self.from);
                        std::mem::replace(&mut self.from, to)
                    };
                    if let (Some(e), false) = (init, self.outline) {
                        self.expr(e);
                    }
                    if let Property::Hooked(h) = p {
                        self.hooks(c, &h.hook_list);
                    }
                    self.from = up;
                    let seen = seen_by(modifiers.iter());
                    let is_static = modifiers.iter().any(|m| matches!(m, Modifier::Static(_)));
                    let ty = self.better(doc, own);
                    self.n.classes[c as usize].props.push(Prop { name: name(n), def, ty, ex: None, seen, is_static });
                }
            }
            ClassLikeMember::Method(m) => self.method(c, owner, m, is_test),
        }
    }

    fn hooks(&mut self, c: Ix, all: &PropertyHookList<'a>) {
        if self.outline {
            return;
        }
        for h in all.hooks.iter() {
            let params = h.parameter_list.as_ref().map_or(vec![], |l| self.params(l, &[]));
            self.n.funs.push(Fun { class: Some(c), params, ..Fun::default() });
            let i = self.n.funs.len() as u32 - 1;
            let mut b = Body::default();
            b.given.insert(name("$value"));
            self.inside(i, b, |me| match &h.body {
                PropertyHookBody::Concrete(PropertyHookConcreteBody::Block(b)) => _ = me.block(b),
                PropertyHookBody::Concrete(PropertyHookConcreteBody::Expression(e)) => _ = me.expr(e.expression),
                _ => {}
            });
        }
    }

    fn method(&mut self, c: Ix, owner: Option<DefIx>, m: &mago_syntax::cst::Method<'a>, in_test: bool) {
        let n = s(m.name.value);
        let tags = self.tags_before(m.span().start.offset);
        let attr =
            |w: &str| m.attribute_lists.iter().flat_map(|l| l.attributes.iter()).any(|a| s(a.name.last_segment()).eq_ignore_ascii_case(w));
        let seen = seen_by(m.modifiers.iter());
        let is_static = m.modifiers.iter().any(|m| matches!(m, Modifier::Static(_)));
        let is_abstract = matches!(m.body, MethodBody::Abstract(_))
            && (matches!(self.n.classes[c as usize].sort, Sort::Interface)
                || !self.outline
                || m.modifiers.iter().any(|x| matches!(x, Modifier::Abstract(_))));
        let is_test = in_test
            && seen == Seen::Public
            && !is_static
            && (n.starts_with("test") || attr("Test") || tags.iter().any(|t| t.name == "test"));
        let body = match &m.body {
            MethodBody::Concrete(b) => Some(b.left_brace.start.offset),
            _ => None,
        };
        let kind = if is_test { Kind::Test } else { Kind::Method };
        let def = self.def(kind, n, m.name.span.start.offset, m.span(), body, owner, false);
        if in_test && matches!(n, "setUp" | "tearDown" | "setUpBeforeClass" | "tearDownAfterClass") || attr("Before") || attr("BeforeClass")
        {
            self.f.autouse.extend(def);
        }
        let k = low(n);
        if self.n.classes[c as usize].methods.iter().any(|m| m.name == k && !m.said) && !self.outline {
            let what = format!("`{}` has two methods called `{n}`", self.n.classes[c as usize].name);
            self.f.twice.push((self.line(m.name.span.start.offset), what));
        }
        let up = {
            let to = def.or(self.from);
            std::mem::replace(&mut self.from, to)
        };
        self.attributes(&m.attribute_lists);
        let tparams = self.templates(&tags);
        let mut params = self.params(&m.parameter_list, &tags);
        let ret = self.returned(m.return_type_hint.as_ref(), &tags);
        // `function __construct(private Foo $foo)` declares `$this->foo`.
        for (p, x) in m.parameter_list.parameters.iter().zip(&mut params) {
            if p.modifiers.is_empty() && p.hooks.is_none() {
                continue;
            }
            let at = p.variable.span.start.offset + 1;
            let def = self.def(Kind::Property, &x.name, at, p.span(), None, owner, false);
            // `/** @var Foo[] */` may stand before the parameter itself.
            let doc = self.tags_before(p.span().start.offset);
            let said = doc.iter().find(|t| t.name == "var").map(|t| self.type_of(t).0).filter(|t| *t > 0);
            x.ty = said.or(x.ty);
            let prop = Prop { name: name(&x.name), def, ty: x.ty, ex: None, seen: seen_by(p.modifiers.iter()), is_static: false };
            self.n.classes[c as usize].props.push(prop);
            if let Some(h) = &p.hooks {
                self.hooks(c, h);
            }
        }
        let line = self.line(m.name.span.start.offset);
        self.n.funs.push(Fun { name: n.into(), key: 0, def, class: Some(c), params, ret, tparams, line, ..Fun::default() });
        let fun = self.n.funs.len() as u32 - 1;
        let instead = attr("Override");
        self.n.classes[c as usize].methods.push(super::Method { name: k, fun, seen, is_static, is_abstract, said: false, instead });
        // A test names the function that gives its data.
        if !self.outline {
            for t in tags.iter().filter(|t| t.name == "dataProvider") {
                let mut p = Parser::new(self.text, t);
                p.skip();
                let (w, at) = p.word();
                let e = self.ex(E::This(c, false));
                self.refer_at(RefKind::Use, at, at + w.len() as u32, R::ByName(e, low(w)), None);
            }
            for a in m.attribute_lists.iter().flat_map(|l| l.attributes.iter()) {
                let arg = a.argument_list.iter().flat_map(|l| l.arguments.iter()).next().and_then(|a| a.value());
                if s(a.name.last_segment()) == "DataProvider"
                    && let Some(Expression::Literal(Literal::String(l))) = arg
                {
                    let e = self.ex(E::This(c, false));
                    let w = l.value.map_or("", s);
                    self.refer_at(RefKind::Use, l.span.start.offset + 1, l.span.end.offset - 1, R::ByName(e, low(w)), None);
                }
            }
        }
        if let (MethodBody::Concrete(b), false) = (&m.body, self.outline) {
            self.inside(fun, Body::default(), |me| _ = me.block(b));
        }
        self.tparams.pop();
        self.from = up;
    }
}

fn seen_by<'b, 'a: 'b>(mut all: impl Iterator<Item = &'b Modifier<'a>>) -> Seen {
    all.find_map(|m| match m {
        Modifier::Private(_) => Some(Seen::Private),
        Modifier::Protected(_) => Some(Seen::Protected),
        Modifier::Public(_) => Some(Seen::Public),
        _ => None,
    })
    .unwrap_or_default()
}

/// The name of the function a call calls, if it is written out.
fn called<'a>(f: &FunctionCall<'a>) -> Option<&'a str> {
    if let Expression::Identifier(i) = f.function { Some(s(i.value()).trim_start_matches('\\')) } else { None }
}

/// `./x/y.php` for `__DIR__ . '/x/y.php'` and `dirname(__FILE__) . '/x/y.php'`.
fn here_path(e: &Expression) -> Option<String> {
    fn dir(e: &Expression) -> Option<String> {
        match e {
            Expression::Parenthesized(p) => dir(p.expression),
            Expression::MagicConstant(MagicConstant::Directory(_)) => Some(".".into()),
            Expression::Call(Call::Function(f)) if called(f).is_some_and(|n| n.eq_ignore_ascii_case("dirname")) => {
                let a = &f.argument_list.arguments;
                let on = a.first()?.value();
                let ups = match a.get(1).map(|a| a.value()) {
                    None => 1,
                    Some(Expression::Literal(Literal::Integer(i))) => i.value? as usize,
                    _ => return None,
                };
                if let Expression::MagicConstant(MagicConstant::File(_)) = on {
                    return Some(format!(".{}", "/..".repeat(ups - 1)));
                }
                dir(on).map(|d| format!("{d}{}", "/..".repeat(ups)))
            }
            Expression::Binary(b) if matches!(b.operator, BinaryOperator::StringConcat(_)) => {
                let Expression::Literal(Literal::String(l)) = b.rhs else { return None };
                Some(format!("{}{}", dir(b.lhs)?, s(l.value?)))
            }
            _ => None,
        }
    }
    let p = dir(e)?;
    p.starts_with("./").then_some(p)
}
