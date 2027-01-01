//! From words to the model in `c.rs`. It never gives up on a file: what does not read as
//! C or C++ is most likely a macro, and only counts as the words in it.

use super::lex::{Define, K, Lexed, Tok, k, lex};
use super::*;
use rustc_hash::FxHashSet;

const OPEN: K = b'(' as K;
const CLOSE: K = b')' as K;
const CURL: K = b'{' as K;
const UNCURL: K = b'}' as K;
const SQUARE: K = b'[' as K;
const SEMI: K = b';' as K;
const COMMA: K = b',' as K;
const STAR: K = b'*' as K;
const AMP: K = b'&' as K;
const COLON: K = b':' as K;
const IS: K = b'=' as K;
const LT: K = b'<' as K;
const GT: K = b'>' as K;
const TILDE: K = b'~' as K;
const DOT: K = b'.' as K;

#[derive(Debug, Clone, Copy, PartialEq)]
enum At {
    File,
    Rec(Ix),
    Block,
}

#[derive(Default, Clone)]
struct Specs {
    ty: Ix,
    /// Some type was given.
    typed: bool,
    typedef: bool,
    is_static: bool,
    is_extern: bool,
    friend: bool,
    is_virtual: bool,
    auto: bool,
    /// The struct or enum defined in it.
    rec: Option<Ix>,
}

#[derive(Default)]
struct Named {
    /// Where the name is among the words, and how many words it has.
    name: Option<usize>,
    len: usize,
    /// `Foo::` before it.
    of: Option<Ix>,
    ty: Ix,
    fun: Option<Ix>,
    /// Where what it takes starts.
    special: bool,
}

struct Px<'s> {
    text: &'s str,
    cpp: bool,
    t: Vec<Tok>,
    mate: Vec<u32>,
    /// How often the branch changed up to here.
    turns: Vec<u32>,
    i: usize,
    stop: usize,
    f: FileFacts,
    c: C,
    blocks: Vec<Vec<(Name, Ix)>>,
    /// Parameters of the function read last, for its body.
    shown: Vec<(Name, Ix)>,
    from: Option<DefIx>,
    owner: Option<DefIx>,
    scope: Ix,
    within: Ix,
    nth: u32,
    macs: FxHashSet<Name>,
    soft: bool,
    /// Inside `<..>`, where `>` ends it.
    angled: bool,
    /// What stands for any number of arguments in the macro at hand.
    many: Name,
    generic: u32,
    suite: Option<usize>,
    /// Stand-ins for the classes that functions are said to be in.
    parts: Vec<(Name, DefIx)>,
}

/// Is a header C++? Asked of the text, as facts depend on nothing else.
fn is_cpp(path: &str, text: &str) -> bool {
    match ending(path) {
        "c" => false,
        "h" | "inl" => {
            let l = lex(text, true);
            let w = |i: usize| l.toks.get(i).map_or("", |t: &Tok| &text[t.s as usize..t.e as usize]);
            let kind = |i: usize| l.toks.get(i).map_or(0, |t| t.k);
            // `#ifdef __cplusplus namespace foo { #endif` around what is C for the rest.
            let apart = (name("defined __cplusplus"), true);
            let only = |i: usize| l.holds[l.toks[i].cond as usize].contains(&apart);
            // In a function of C it only says what C++ does otherwise there.
            let (mut deep, mut body) = (0u32, 0);
            let more = (0..l.toks.len()).any(|i| match (only(i), kind(i)) {
                (false, CURL) => {
                    body = if body == 0 && i > 0 && kind(i - 1) == CLOSE { deep + 1 } else { body };
                    deep += 1;
                    false
                }
                (false, UNCURL) => {
                    body = if body == deep { 0 } else { body };
                    deep = deep.saturating_sub(1);
                    false
                }
                (true, x) => body == 0 && matches!(x, k::CLASS | k::STRUCT | k::TEMPLATE | k::OPERATOR | OPEN),
                _ => false,
            });
            // `#define FOO_BEGIN namespace foo {`, in a header with nothing else.
            let opens = |b: &[Tok]| b.first().is_some_and(|t| t.k == k::NAMESPACE) && b.get(1).is_some_and(|t| t.k == k::ID);
            if l.toks.is_empty() && l.defines.iter().any(|d| opens(&d.body)) {
                return true;
            }
            (0..l.toks.len()).any(|i| {
                (more || !only(i))
                    && match kind(i) {
                        k::NAMESPACE => matches!(kind(i + 1), k::ID | CURL),
                        k::TEMPLATE => kind(i + 1) == LT,
                        k::CLASS => kind(i + 1) == k::ID && matches!(kind(i + 2), CURL | COLON | SEMI | k::ID),
                        k::SCOPE => kind(i + 1) == k::ID,
                        k::ACCESS => kind(i + 1) == COLON,
                        k::OPERATOR => matches!(kind(i + 1), k::EQ | IS | OPEN | k::NE | SQUARE | LT | k::SHL),
                        k::USING => kind(i + 1) == k::ID && kind(i + 2) == IS,
                        k::SPEC => matches!(w(i), "constexpr" | "virtual") && kind(i + 1) != SEMI,
                        _ => false,
                    }
            })
        }
        // `config.h.in`
        _ => !path.contains(".h."),
    }
}

pub fn read(path: &str, text: &str) -> FileFacts {
    let cpp = is_cpp(path, text);
    let l = lex(text, cpp);
    let mut p = Px {
        text,
        cpp,
        t: vec![],
        mate: vec![],
        turns: vec![],
        i: 0,
        stop: 0,
        f: FileFacts::default(),
        c: C {
            cpp,
            exs: vec![E::Unknown],
            tys: vec![T::Unknown],
            scopes: vec![Scope { up: None, around: Around::File, usings: vec![] }],
            strange: l.strange,
            ..C::default()
        },
        blocks: vec![],
        shown: vec![],
        from: None,
        owner: None,
        scope: 0,
        within: 0,
        nth: 0,
        macs: l.defines.iter().filter(|d| d.params.is_none()).map(|d| name(&text[d.name.s as usize..d.name.e as usize])).collect(),
        soft: l.strange,
        angled: false,
        many: 0,
        generic: 0,
        suite: None,
        parts: vec![],
    };
    p.file(l);
    let (mut f, c) = (p.f, p.c);
    f.c = Some(Box::new(c));
    f.parts = p.parts;
    f
}

impl<'s> Px<'s> {
    fn file(&mut self, mut l: Lexed) {
        for i in 0..l.toks.len() {
            // `float complex`, a macro of the library.
            let by = |j: usize| l.toks.get(j).is_some_and(|t| t.k == k::TYPE);
            if !self.cpp && l.toks[i].k == k::ID && self.said(&l.toks[i]) == "complex" && (by(i + 1) || by(i.wrapping_sub(1))) {
                l.toks[i].k = k::TYPE;
            }
        }
        let includes = std::mem::take(&mut l.includes);
        for (path, quoted, line, pos, cond) in includes {
            // Something else may be there in other builds; one that is only there in some says nothing of the rest.
            let soft = l.build(cond) != 0;
            if !path.is_empty() {
                let spec: Str = format!("{}{path}", if quoted { '"' } else { '<' }).into();
                self.f.refs.push(Ref {
                    target: Target::Spec(self.f.spec_refs.len() as u32),
                    kind: RefKind::Import,
                    pos,
                    line,
                    argc: None,
                    from: None,
                });
                self.c.refs.push(Place { r: R::Local, within: 0, nth: 0, soft, cond: 0 });
                self.f.spec_refs.push((spec.clone(), WHOLE));
                if !self.f.specs.contains(&spec) {
                    self.f.specs.push(spec);
                }
            }
            self.c.includes.push(Include { path: path.into(), quoted, line, cond: l.build(cond) });
        }
        self.f.quiet = std::mem::take(&mut l.quiet);
        self.c.about = std::mem::take(&mut l.about);
        self.c.within = (0..l.holds.len()).map(|i| (l.around(i as u32), l.fork[i])).collect();
        self.c.holds = std::mem::take(&mut l.holds);
        for t in std::mem::take(&mut l.asked) {
            let n = name(self.said(&t));
            self.push(RefKind::Use, t, R::Cond(n), n);
        }
        for d in std::mem::take(&mut l.defines) {
            let soft = l.build(d.cond) != 0;
            self.define(d, soft);
        }
        self.t = std::mem::take(&mut l.toks);
        let bad = self.pair();
        if let Some((line, what)) = bad {
            self.f.parse_errors = 1;
            if !l.picked && !l.strange {
                self.f.first_error = Some((line, what.into()));
            }
        }
        self.i = 0;
        self.stop = self.t.len();
        while self.i < self.stop {
            self.item(At::File);
        }
        let soft = std::mem::replace(&mut self.soft, true);
        self.from = None;
        self.t = std::mem::take(&mut l.aside);
        self.stop = self.t.len();
        self.soup(0, self.stop);
        // What stands in a function there is part of it.
        self.soft = soft;
        let n = self.f.refs.len();
        if self.stop > 0 {
            let spans: Vec<(u32, u32, DefIx)> = self
                .f
                .defs
                .iter()
                .enumerate()
                .filter(|(_, d)| matches!(d.kind, Kind::Function | Kind::Method | Kind::Test) && d.body.is_some())
                .map(|(i, d)| (d.start, d.end, i as u32))
                .collect();
            for r in &mut self.f.refs[n.saturating_sub(self.stop)..] {
                if r.from.is_none() {
                    r.from = spans.iter().find(|s| s.0 <= r.pos && r.pos < s.1).map(|s| s.2);
                }
            }
        }
    }

    /// Finds the bracket that belongs to each. The first that has none, if any.
    fn pair(&mut self) -> Option<(u32, String)> {
        let n = self.t.len();
        self.mate = (0..n as u32).collect();
        self.turns = Vec::with_capacity(n + 1);
        let (mut turns, mut cond) = (0, 0);
        let mut open: Vec<usize> = vec![];
        let mut bad = None;
        let end = n.saturating_sub(1) as u32;
        for i in 0..n {
            if self.t[i].cond != cond {
                cond = self.t[i].cond;
                turns += 1;
            }
            self.turns.push(turns);
            match self.t[i].k {
                OPEN | SQUARE | CURL => open.push(i),
                c @ (CLOSE | 93 | UNCURL) => {
                    let want = if c == CLOSE { OPEN } else { c - 2 };
                    let at = open.iter().rposition(|o| self.t[*o].k == want);
                    // A `)` does not reach out of the braces it is in.
                    let at = at.filter(|a| c == UNCURL || !open[*a..].iter().any(|o| self.t[*o].k == CURL));
                    let Some(at) = at else {
                        bad.get_or_insert_with(|| (self.t[i].line, format!("`{}` has nothing it closes", c as u8 as char)));
                        continue;
                    };
                    if at + 1 != open.len() {
                        let o = self.t[open[open.len() - 1]];
                        bad.get_or_insert_with(|| (o.line, format!("`{}` is not closed", o.k as u8 as char)));
                        // It ends where what is around it does.
                        for o in &open[at + 1..] {
                            self.mate[*o] = i as u32;
                        }
                    }
                    self.mate[open[at]] = i as u32;
                    self.mate[i] = open[at] as u32;
                    open.truncate(at);
                }
                _ => {}
            }
        }
        for o in open {
            bad.get_or_insert_with(|| (self.t[o].line, format!("`{}` is not closed", self.t[o].k as u8 as char)));
            self.mate[o] = end;
        }
        self.turns.push(turns);
        bad
    }

    // ── Words ─────────────────────────────────────────────────────────────

    fn said(&self, t: &Tok) -> &'s str {
        self.text.get(t.s as usize..t.e as usize).unwrap_or("")
    }

    fn say(&self, i: usize) -> &'s str {
        self.t.get(i).map_or("", |t| self.said(t))
    }

    fn at(&self, i: usize) -> K {
        if i < self.stop { self.t[i].k } else { k::EOF }
    }

    fn k(&self, n: usize) -> K {
        self.at(self.i + n)
    }

    fn eat(&mut self, k: K) -> bool {
        let yes = self.k(0) == k;
        self.i += yes as usize;
        yes
    }

    /// Does word `i` start a line?
    fn nl(&self, i: usize) -> bool {
        self.t.get(i).is_none_or(|t| t.nl)
    }

    fn end_of(&self, i: usize) -> usize {
        self.mate.get(i).map_or(self.stop, |m| (*m as usize).min(self.stop))
    }

    /// Do words `a` to `b` stand in the same branch of every `#if`?
    fn steady(&self, a: usize, b: usize) -> bool {
        self.turns.get(a) == self.turns.get(b.min(self.turns.len().saturating_sub(1)))
    }

    /// Written the way macros are, or known to be one.
    fn loud(&self, i: usize) -> bool {
        let s = self.say(i);
        s.len() > 1 && s.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            || s.len() > 4 && s.starts_with('_') && s.ends_with('_') && !s.starts_with("__")
            || self.macs.contains(&name(s))
    }

    fn ex(&mut self, e: E) -> Ix {
        if let E::Unknown = e {
            return 0;
        }
        self.c.exs.push(e);
        self.c.exs.len() as u32 - 1
    }

    fn ty(&mut self, t: T) -> Ix {
        if let T::Unknown = t {
            return 0;
        }
        self.c.tys.push(t);
        self.c.tys.len() as u32 - 1
    }

    fn push(&mut self, kind: RefKind, t: Tok, r: R, n: Name) -> usize {
        let text = self.said(&t);
        if !matches!(r, R::Local) {
            self.c.words.entry(n).or_insert_with(|| text.into());
        }
        self.f.refs.push(Ref { target: Target::Nom(u32::MAX, n), kind, pos: t.s, line: t.line, argc: None, from: self.from });
        self.c.refs.push(Place {
            r,
            within: self.within,
            nth: self.nth,
            soft: self.soft || t.cond != 0,
            cond: if self.soft { 0 } else { t.cond },
        });
        self.f.refs.len() - 1
    }

    fn refer(&mut self, kind: RefKind, i: usize, r: R) -> usize {
        self.push(kind, self.t[i], r, name(self.say(i)))
    }

    fn local(&self, n: Name) -> Option<Ix> {
        self.blocks.iter().rev().flat_map(|b| b.iter().rev()).find(|v| v.0 == n).map(|v| v.1)
    }

    fn local_type(&self, n: Name) -> Option<Ix> {
        self.local(n).filter(|d| matches!(self.c.decls[*d as usize].sort, Sort::Type | Sort::Tag | Sort::TParam | Sort::Alias))
    }

    /// After `struct`, where a variable by that name is not in the way.
    fn local_tag(&self, n: Name) -> Option<Ix> {
        let is_type = |d: Ix| matches!(self.c.decls[d as usize].sort, Sort::Type | Sort::Tag);
        self.blocks.iter().rev().flat_map(|b| b.iter().rev()).find(|v| v.0 == n && is_type(v.1)).map(|v| v.1)
    }

    /// The words from `a` to `b`, not understood.
    fn soup(&mut self, a: usize, b: usize) {
        for i in a..b.min(self.t.len()) {
            if self.t[i].k != k::ID {
                continue;
            }
            let n = name(self.say(i));
            let dot = i > a && matches!(self.t[i - 1].k, DOT | k::ARROW);
            let call = self.t.get(i + 1).is_some_and(|t| t.k == OPEN);
            let r = if !dot && self.local(n).is_some() { R::Local } else { R::Word(n, dot) };
            let soft = std::mem::replace(&mut self.soft, true);
            self.refer(if call { RefKind::Call } else { RefKind::Use }, i, r);
            self.soft = soft;
        }
    }

    /// Goes to word `to`, over words that are not understood.
    fn skip(&mut self, to: usize) {
        self.soup(self.i, to);
        self.i = to.max(self.i);
    }

    // ── Declarations ──────────────────────────────────────────────────────

    #[allow(clippy::too_many_arguments)]
    fn def(&mut self, kind: Kind, name: &str, at: Tok, start: usize, end: usize, body: Option<u32>, owner: Option<DefIx>) -> DefIx {
        let (s, e) = (self.t.get(start).map_or(at, |t| *t), self.t.get(end.min(self.t.len().saturating_sub(1))).map_or(at, |t| *t));
        self.f.defs.push(Def {
            name: name.into(),
            kind,
            line: at.line,
            end_line: e.line.max(at.line),
            name_pos: at.s,
            start: s.s,
            end: e.e.max(at.e),
            body,
            owner,
            parent: self.from.or(owner),
            sym: None,
            exported: false,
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

    fn blank(&self, n: Name, sort: Sort, line: u32) -> Decl {
        Decl {
            name: n,
            sort,
            def: None,
            ty: 0,
            init: 0,
            fun: None,
            rec: None,
            mac: None,
            scope: self.scope,
            of: None,
            is_static: false,
            is_extern: false,
            body: false,
            cond: self.soft,
            line,
        }
    }

    fn put(&mut self, d: Decl, at: At) -> Ix {
        let (n, i) = (d.name, self.c.decls.len() as u32);
        self.c.decls.push(d);
        match at {
            At::File => self.c.top.push(i),
            At::Rec(r) => self.c.recs[r as usize].fields.push(i),
            At::Block => match self.blocks.last_mut() {
                Some(b) => b.push((n, i)),
                None => self.c.top.push(i),
            },
        }
        i
    }

    fn define(&mut self, d: Define, soft: bool) {
        let text = self.said(&d.name);
        let params: Vec<Name> = d.params.iter().flatten().map(|t| name(self.said(t))).collect();
        let def = self.f.defs.len() as u32;
        self.f.defs.push(Def {
            name: text.into(),
            kind: Kind::Macro,
            line: d.name.line,
            end_line: d.end_line,
            name_pos: d.name.s,
            start: d.start,
            end: d.end,
            body: Some(d.head),
            owner: None,
            parent: None,
            sym: None,
            exported: false,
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
        let b = &d.body;
        let kind = |i: usize| b.get(i).map_or(0, |t| t.k);
        let word = |i: usize| b.get(i).map_or("", |t| self.said(t));
        let param = |i: usize| params.contains(&name(word(i)));
        let mut m = Macro { name: name(text), params: d.params.as_ref().map(|p| p.len() as u32), rest: d.rest, ..Macro::default() };
        m.empty = b.is_empty();
        m.roles = params.iter().map(|p| if b.iter().any(|t| name(self.said(t)) == *p) { Role::Value } else { Role::Other }).collect();
        let mut deep = 0;
        for t in b {
            deep += matches!(t.k, OPEN | CURL | SQUARE) as i32 - matches!(t.k, CLOSE | UNCURL | 93) as i32;
            m.several |= t.k == COMMA && deep == 0;
        }
        for i in 0..b.len() {
            let before = if i == 0 { 0 } else { kind(i - 1) };
            if let Some(p) = params.iter().position(|p| b[i].k == k::ID && *p == name(word(i))) {
                let role = match (before, kind(i + 1)) {
                    (DOT | k::ARROW, n) if n != k::GLUE => Role::Member,
                    (35 | k::GLUE, _) | (_, k::GLUE) => Role::Other,
                    // Given on to what may be a macro itself, or in the place of a type.
                    (_, k::ID) | (k::STRUCT | k::UNION | k::ENUM | k::ID | k::TYPE | k::GOTO, _) => Role::Other,
                    // `typeof(x) *(p) = ..`, `const char *p = ..`: declared there.
                    (OPEN, CLOSE) if i > 1 && kind(i - 2) == STAR && kind(i + 2) == IS => Role::Other,
                    (STAR, IS | COMMA | SEMI) if i > 1 && matches!(kind(i - 2), k::TYPE | k::ID | k::QUAL | CLOSE | STAR) => Role::Other,
                    (OPEN | COMMA, CLOSE | COMMA) => {
                        let mut depth = 0;
                        let open = (0..i).rev().find(|j| {
                            depth += match kind(*j) {
                                CLOSE => 1,
                                OPEN => -1,
                                _ => 0,
                            };
                            depth < 0
                        });
                        if open.is_some_and(|o| o > 0 && kind(o - 1) == k::ID) { Role::Other } else { Role::Value }
                    }
                    _ => Role::Value,
                };
                if role != Role::Value && m.roles[p] != Role::Other {
                    m.roles[p] = role;
                }
            }
            if b[i].k == k::GLUE && i > 0 && kind(i.wrapping_sub(2)) != k::GLUE {
                let mut last = i + 1;
                while kind(last + 1) == k::GLUE {
                    last += 2;
                }
                let start = if param(i - 1) { "" } else { word(i - 1) };
                let end = if param(last) { "" } else { word(last) };
                m.glues.push((start.into(), end.into()));
            }
            let named = b[i].k == k::ID
                && matches!(before, k::ID | k::TYPE | STAR | COMMA | UNCURL)
                && matches!(kind(i + 1), SEMI | IS | OPEN | SQUARE | COMMA | 0)
                // `using foo = ..`, `struct foo {`
                || b[i].k == k::ID && before == k::USING && kind(i + 1) == IS
                || b[i].k == k::ID && matches!(before, k::STRUCT | k::CLASS | k::UNION | k::ENUM) && kind(i + 1) == CURL;
            let last = b[i].k == k::ID
                && kind(i + 1) == CLOSE
                && (matches!(before, k::ID | k::TYPE) || before == STAR && i > 1 && matches!(kind(i - 2), OPEN | k::ID | k::TYPE));
            if (named || last) && !param(i) {
                m.makes.push(name(word(i)));
            }
            if b[i].k == k::NAMESPACE && kind(i + 1) == k::ID {
                m.opens.push(name(word(i + 1)));
            }
            m.odd |= matches!(b[i].k, CURL | SEMI | k::TYPE if b[i].k != k::TYPE || i == 0)
                || matches!(b[i].k, k::IF | k::FOR | k::WHILE | k::DO | k::RETURN | k::CASE | k::ELSE | k::GOTO | k::JUMP | k::SWITCH);
        }
        // Its body, with its parameters as names of its own.
        let keep = (std::mem::take(&mut self.t), std::mem::take(&mut self.mate), std::mem::take(&mut self.turns), self.i, self.stop);
        self.t = d.body;
        self.t.iter_mut().for_each(|t| t.cond = 0);
        let whole = self.pair().is_none();
        (self.i, self.stop) = (0, self.t.len());
        let was = std::mem::replace(&mut self.soft, true);
        self.many = match (d.rest, d.named) {
            (true, true) => params.last().copied().unwrap_or(0),
            _ => name("__VA_ARGS__"),
        };
        self.from = Some(def);
        self.blocks.push(vec![]);
        for p in &params {
            let v = self.blank(*p, Sort::Var, d.name.line);
            self.put(v, At::Block);
        }
        if whole && !self.t.iter().any(|t| matches!(t.k, 35 | k::GLUE)) && self.stop > 0 {
            if !m.odd {
                m.value = self.comma();
                m.odd = self.i < self.stop;
            } else if matches!(self.k(0), k::DO | CURL | k::IF | k::FOR | k::WHILE | OPEN | k::ID | k::TYPE) {
                while self.i < self.stop {
                    let i = self.i;
                    self.statement();
                    if self.i == i {
                        self.skip(i + 1);
                    }
                }
            }
        }
        self.skip(self.stop);
        self.many = 0;
        self.blocks.pop();
        self.from = None;
        self.soft = was;
        (self.t, self.mate, self.turns, self.i, self.stop) = keep;
        self.c.macros.push(m);
        let mut v = self.blank(name(text), Sort::Macro, d.name.line);
        v.def = Some(def);
        v.mac = Some(self.c.macros.len() as u32 - 1);
        v.cond = soft;
        self.put(v, At::File);
    }

    /// Something at the level of a file, a namespace or a class.
    fn item(&mut self, at: At) {
        let start = self.i;
        match self.k(0) {
            SEMI | UNCURL | k::EXTENSION => self.i += 1,
            k::EXTERN if self.k(1) == k::STR => {
                self.i += 2;
                if self.k(0) == CURL {
                    self.inside(at);
                }
            }
            k::NAMESPACE => self.namespace(),
            // `inline namespace v1`
            k::SPEC if self.k(1) == k::NAMESPACE => {
                self.i += 1;
                self.namespace();
            }
            k::USING => self.using(at),
            // `TEST_LIST = { {"one", test_one}, .. };`: the macro says what it is.
            k::ID if self.k(1) == IS && self.k(2) == CURL && self.loud(self.i) => {
                self.word_ref();
                self.i += 1;
                self.init_list(0);
                self.to_semi(at);
            }
            k::TEMPLATE => self.template(at),
            k::CONCEPT | k::REQUIRES => self.to_semi(at),
            k::EXTERN if self.k(1) == k::TEMPLATE => {
                self.i += 1;
                self.to_semi(at);
            }
            k::ASSERT => {
                self.i += 1;
                if self.k(0) == OPEN {
                    let end = self.end_of(self.i);
                    self.i += 1;
                    self.comma();
                    self.skip(end + 1);
                }
                self.eat(SEMI);
            }
            k::ASM => self.to_semi(at),
            k::ACCESS => {
                self.i += 1;
                self.eat(COLON);
            }
            // `public slots:`
            k::ID if self.k(1) == COLON && at != At::File && self.loud(self.i) => self.i += 2,
            k::ID if self.k(1) == OPEN && self.maker(at) => {}
            // `static DEFINE_THING(foo, OTHER(bar));`
            k::STATIC
                if self.k(1) == k::ID
                    && self.k(2) == OPEN
                    && self.loud(self.i + 1)
                    && self.at(self.end_of(self.i + 2) + 1) == SEMI
                    && at == At::File =>
            {
                self.i += 1;
                if !self.maker(at) {
                    self.i -= 1;
                    self.decl(at);
                }
            }
            // `API_ DEFINE_MUTEX_(lock);`
            k::ID
                if at == At::File
                    && self.k(1) == k::ID
                    && self.k(2) == OPEN
                    && self.loud(self.i)
                    && self.loud(self.i + 1)
                    && !self.nl(self.i + 1)
                    && self.at(self.end_of(self.i + 2) + 1) == SEMI
                    && self.end_of(self.i + 2) == self.i + 4 =>
            {
                self.word_ref();
                if !self.maker(at) {
                    self.decl(at);
                }
            }
            // `HANDLE_FIELDS`, which stands for members.
            k::ID
                if matches!(at, At::Rec(_))
                    && self.loud(self.i)
                    && self.nl(self.i)
                    && (self.k(1) == UNCURL || self.nl(self.i + 1) && (self.k(1) == k::ID || is_start(self.k(1)))) =>
            {
                let n = name(self.say(self.i));
                if let At::Rec(r) = at {
                    self.c.recs[r as usize].macros.push(n);
                }
                self.word_ref();
            }
            // `export module fmt;`, `import fmt;`: what comes with it cannot be told.
            k::ID if self.cpp && at == At::File && self.nl(self.i) && matches!(self.say(self.i), "module" | "import" | "export") => {
                let word = self.say(self.i).to_string();
                let next = self.say(self.i + 1).to_string();
                match (word.as_str(), self.k(1)) {
                    ("module", SEMI | COLON | k::ID) | ("import", k::ID | COLON | k::STR | LT) => self.unit(),
                    ("export", k::ID) if matches!(&*next, "module" | "import") => self.unit(),
                    ("export", CURL) => {
                        self.i += 1;
                        self.inside(at);
                    }
                    ("export", k::ID | k::NAMESPACE | k::TEMPLATE | k::USING) => self.i += 1,
                    ("export", t) if is_start(t) => self.i += 1,
                    _ => self.decl(at),
                }
            }
            // A macro on a line of its own.
            k::ID
                if self.nl(self.i + 1)
                    && self.loud(self.i)
                    && (self.k(1) == k::EXTERN && self.k(2) == k::STR || matches!(self.k(1), k::NAMESPACE | k::TEMPLATE | k::USING)) =>
            {
                self.word_ref()
            }
            // `API_EXPORT template <typename T> class foo {`, `API_EXPORT using foo = bar;`
            k::ID if matches!(self.k(1), k::TEMPLATE | k::USING) && self.loud(self.i) => self.word_ref(),
            // `END_TEST` and then `START_TEST(b) {`, or two lines of what is said of the next one.
            k::ID
                if self.k(1) == k::ID
                    && self.k(2) == OPEN
                    && self.nl(self.i)
                    && self.nl(self.i + 1)
                    && self.loud(self.i)
                    && self.loud(self.i + 1) =>
            {
                let end = self.end_of(self.i + 2);
                if self.at(end + 1) == CURL {
                    self.word_ref();
                } else if self.nl(end + 1) && matches!(self.at(end + 1), k::SPEC | k::TYPE | k::QUAL | k::ID | k::STRUCT | k::CLASS) {
                    self.word_ref();
                    self.word_ref();
                    self.soup(self.i + 1, end);
                    self.i = end + 1;
                } else {
                    self.decl(at);
                }
            }
            _ => self.decl(at),
        }
        if self.i == start {
            self.skip(start + 1);
        }
    }

    /// `Array(int) a;`
    fn is_made_type(&self) -> bool {
        let end = self.end_of(self.i + 1);
        self.at(end + 1) == k::ID && !self.nl(end + 1) && matches!(self.at(end + 2), SEMI | IS | COMMA | SQUARE)
    }

    /// A line about a module of C++20.
    fn unit(&mut self) {
        let line = self.t[self.i].line;
        while self.i < self.stop && self.k(0) != SEMI {
            self.i += 1;
        }
        self.eat(SEMI);
        self.c.includes.push(Include { path: "".into(), quoted: false, line, cond: 0 });
    }

    /// What is in the braces here.
    fn inside(&mut self, at: At) {
        let end = self.end_of(self.i);
        self.i += 1;
        while self.i < end {
            self.item(at);
        }
        self.i = end + 1;
    }

    fn to_semi(&mut self, _: At) {
        let mut i = self.i;
        while i < self.stop && self.at(i) != SEMI {
            i = if matches!(self.at(i), OPEN | CURL | SQUARE) { self.end_of(i) + 1 } else { i + 1 };
        }
        self.skip(i.min(self.stop));
        self.eat(SEMI);
    }

    /// `FOO(a, b)` in the place of a declaration: a macro that makes one, or the start of a function.
    fn maker(&mut self, at: At) -> bool {
        let end = self.end_of(self.i + 1);
        let word = self.say(self.i);
        if let At::Rec(r) = at
            && self.c.recs[r as usize].name == name(word)
        {
            return false;
        }
        let after = self.at(end + 1);
        if after == CURL || after == k::QUAL && self.at(end + 2) == CURL {
            return self.made(at, end);
        }
        // `JSON_PUBLIC(char *)` above the function it belongs to.
        let typed =
            matches!(self.k(2), k::TYPE | k::STRUCT | k::QUAL | k::ENUM | k::UNION) || self.k(2) == k::ID && self.at(self.i + 3) == STAR;
        // And not the same one again.
        let mut next = end + 1;
        while self.at(next) == k::ID
            && self.loud(next)
            && (self.at(next + 1) == k::ID || self.at(next + 1) == OPEN && self.at(self.end_of(next + 1) + 1) == k::ID)
        {
            next = if self.at(next + 1) == OPEN { self.end_of(next + 1) + 1 } else { next + 1 };
        }
        let named = after == k::ID && self.at(next + 1) == OPEN && self.say(end + 1) != word;
        // `GTEST_DECLARE_bool_(name);` on the next line: another macro, and no function that takes a `name`.
        let other = self.nl(next)
            && self.at(next + 2) == k::ID
            && self.at(next + 3) == CLOSE
            && self.say(next).split('_').take(2).filter(|w| w.len() > 2 && w.bytes().all(|b| b.is_ascii_uppercase())).count() == 2;
        let whole = || matches!(self.at(self.end_of(next + 1) + 1), SEMI | CURL) && !self.loud(next) && !other;
        let goes_on = named && (typed || whole());
        // `BENCHMARK(foo)->Arg(1);`, `FIXTURE(Foo, bar)(int x) {`
        if self.cpp && matches!(after, k::ARROW | DOT) {
            self.c.makers.push((name(word), vec![]));
            let soft = std::mem::replace(&mut self.soft, true);
            self.to_semi(at);
            self.soft = soft;
            return true;
        }
        // `TAILQ_HEAD(foo, bar) (name);`
        if !self.cpp
            && after == OPEN
            && self.at(end + 2) == k::ID
            && self.at(end + 3) == CLOSE
            && self.at(end + 4) == SEMI
            && self.loud(self.i)
        {
            self.word_ref();
            self.soup(self.i + 1, end);
            let d =
                self.blank(name(self.say(end + 2)), if matches!(at, At::Rec(_)) { Sort::Field } else { Sort::Var }, self.t[end + 2].line);
            self.put(d, at);
            self.i = end + 5;
            return true;
        }
        if self.cpp && after == OPEN && self.at(self.end_of(end + 1) + 1) == CURL && self.loud(self.i) && at == At::File {
            return self.made(at, end);
        }
        let done = matches!(after, SEMI | k::EOF | UNCURL) || self.nl(end + 1) && !matches!(after, COMMA | IS | COLON) && !goes_on;
        if !done || after == COLON {
            return false;
        }
        if word.contains("TEST_SUITE") {
            // `BOOST_FIXTURE_TEST_SUITE(name, Class)`: every test up to its end is of that class.
            // And in a namespace of that name.
            let up = self.c.scopes[self.scope as usize].up;
            if self.k(2) == k::ID {
                let key = step(self.key(), name(self.say(self.i + 2)));
                self.scope = self.scope_in(Around::Space(key));
            } else if let (true, Some(up)) = (word.ends_with("_END"), up) {
                self.scope = up;
            }
            self.suite = (self.i + 2..end).rev().find(|_| word.contains("FIXTURE")).filter(|i| self.t[*i].k == k::ID);
        }
        let words: Vec<Str> = (self.i + 2..end).filter(|i| self.t[*i].k == k::ID).map(|i| self.say(i).into()).collect();
        if let At::Rec(r) = at {
            // `DEPRECATED("use the other one")` makes nothing of its own but what is in the macro.
            match words.is_empty() || self.cpp {
                true => self.c.recs[r as usize].macros.push(name(word)),
                false => self.c.recs[r as usize].open = true,
            }
        }
        self.c.makers.push((name(word), words));
        let soft = std::mem::replace(&mut self.soft, true);
        self.postfix();
        self.soft = soft;
        self.skip(end + 1);
        self.eat(SEMI);
        true
    }

    /// `TEST(a, b) {`, `main() {`
    fn made(&mut self, at: At, end: usize) -> bool {
        let (at_name, start) = (self.i, self.i);
        let word = self.say(at_name);
        let upper = word.to_ascii_uppercase();
        let test = word == upper && (upper.contains("TEST") || upper.contains("SCENARIO")) || word == "TEST" || word == "BENCHMARK";
        // In C a function that says no type gives an `int`; in C++ it is a constructor, or a macro.
        let plain = !self.loud(at_name) && !test && !self.cpp && matches!(at, At::File);
        if plain {
            return false;
        }
        let args: Vec<usize> = (at_name + 2..end).filter(|i| matches!(self.t[*i].k, k::ID | k::STR)).collect();
        let title: String = match (test, args.first().map(|i| self.t[*i].k)) {
            (true, Some(k::STR)) => self.say(args[0]).trim_matches('"').into(),
            (true, Some(_)) => args.iter().take(2).map(|i| self.say(*i)).collect::<Vec<_>>().join("."),
            _ => self.text[self.t[at_name].s as usize..self.t[end].e as usize].split_whitespace().collect::<Vec<_>>().join(" "),
        };
        let sure = matches!(word, "TEST_F" | "TEST_P" | "TYPED_TEST" | "TYPED_TEST_P");
        // Which of them is a class, if any, is seen later.
        let fixtures: Vec<usize> = self
            .suite
            .iter()
            .chain(args.iter().take(if sure { 1 } else { 2 }))
            .copied()
            .filter(|i| self.cpp && self.t[*i].k == k::ID)
            .collect();
        let words = args.iter().filter(|i| self.t[**i].k == k::ID).map(|i| self.say(*i).into()).collect();
        self.c.makers.push((name(word), words));
        let soft = std::mem::replace(&mut self.soft, true);
        let made = self.f.refs.len();
        self.refer(RefKind::Call, at_name, R::Word(name(word), false));
        self.f.refs[made].kind = RefKind::Use;
        self.i = end + 1;
        while self.k(0) == k::QUAL {
            self.i += 1;
        }
        self.shown.clear();
        if self.k(0) == OPEN {
            self.params();
        }
        let shown = std::mem::take(&mut self.shown);
        let open = self.i;
        let close = self.end_of(open);
        let kind = if test { Kind::Test } else { Kind::Function };
        let body = Some(self.t[open.min(self.t.len() - 1)].s);
        let def = self.def(kind, &title, self.t[at_name], start, close, body, self.owner);
        let (from, scope) = (self.from.replace(def), self.scope);
        for i in fixtures {
            let of = self.path_of(i);
            if sure {
                self.refer(RefKind::Type, i, R::Ty(of, 1));
            }
            self.scope = self.scope_in(if sure { Around::Out(of) } else { Around::Made(of) });
        }
        // A macro may name things for the body; a test is given nothing.
        self.soft = soft || !test;
        if let At::Rec(r) = at {
            self.c.recs[r as usize].open = true;
        }
        self.shown = shown;
        self.body();
        self.soft = soft;
        (self.from, self.scope) = (from, scope);
        true
    }

    /// The type that word `i` names.
    fn path_of(&mut self, i: usize) -> Ix {
        let segs = [name(self.say(i))].into();
        self.ty(T::Path { segs, args: [].into(), scope: self.scope, tag: false, global: false })
    }

    fn scope_in(&mut self, around: Around) -> Ix {
        self.c.scopes.push(Scope { up: Some(self.scope), around, usings: vec![] });
        self.c.scopes.len() as u32 - 1
    }

    fn key(&self) -> u64 {
        let mut s = Some(self.scope);
        while let Some(i) = s {
            if let Around::Space(k) = self.c.scopes[i as usize].around {
                return k;
            }
            s = self.c.scopes[i as usize].up;
        }
        0
    }

    fn namespace(&mut self) {
        self.i += 1;
        while matches!(self.k(0), k::ATTR | SQUARE) {
            self.attributes();
        }
        let inline = self.i >= 2 && self.say(self.i - 2) == "inline";
        if self.k(0) == k::ID && self.k(1) == IS {
            // `namespace fs = std::filesystem;`
            let (n, line) = (name(self.say(self.i)), self.t[self.i].line);
            self.i += 2;
            let ty = self.type_path(false);
            let mut d = self.blank(n, Sort::Alias, line);
            d.ty = ty;
            self.put(d, At::File);
            return self.to_semi(At::File);
        }
        let scope = self.scope;
        while matches!(self.k(0), k::ID | k::SCOPE | k::SPEC) {
            if self.k(0) == k::ID {
                self.c.spaces.push(name(self.say(self.i)));
            }
            // What stands before the name is an attribute.
            if self.k(0) == k::ID && !(matches!(self.k(1), k::ID) && self.loud(self.i)) && !(inline && self.k(1) != k::SCOPE) {
                let (up, n) = (self.key(), name(self.say(self.i)));
                let key = step(up, n);
                if !self.c.paths.iter().any(|p| p.0 == key) {
                    let mut path = self.c.paths.iter().find(|p| p.0 == up).map_or(vec![], |p| p.1.clone());
                    path.push(n);
                    self.c.paths.push((key, path));
                }
                self.scope = self.scope_in(Around::Space(key));
            } else if self.k(0) == k::ID && inline {
                // Its names are those of the one around it as well.
                let up = self.key();
                self.c.inlines.push((step(up, name(self.say(self.i))), up));
                self.scope = self.scope_in(Around::Space(self.key()));
            }
            self.i += 1;
        }
        while matches!(self.k(0), k::ATTR | SQUARE) {
            self.attributes();
        }
        if self.k(0) == CURL {
            self.inside(At::File);
        }
        self.scope = scope;
    }

    fn using(&mut self, at: At) {
        self.i += 1;
        if self.eat(k::NAMESPACE) {
            let i = self.i;
            let ty = self.type_path(false);
            if self.i > i {
                // Those of the refs just made ask for a space.
                let scope = self.scope;
                self.c.scopes[scope as usize].usings.push(ty);
            }
            return self.to_semi(at);
        }
        if self.eat(k::ENUM) {
            // `using enum Color;`: its names as if they were declared here.
            let i = self.i;
            let ty = self.type_path(false);
            let n = if self.i > i { name(self.say(self.i - 1)) } else { 0 };
            match self.c.recs.iter().rposition(|r| r.scoped && r.name == n) {
                Some(r) => {
                    for f in self.c.recs[r].fields.clone() {
                        match at {
                            At::Rec(r) => self.c.recs[r as usize].fields.push(f),
                            At::File => self.c.top.push(f),
                            _ => {
                                let n = self.c.decls[f as usize].name;
                                self.blocks.last_mut().into_iter().for_each(|b| b.push((n, f)));
                            }
                        }
                    }
                }
                None => self.c.scopes[self.scope as usize].usings.push(ty),
            }
            return self.to_semi(at);
        }
        if self.k(0) == k::ID && (self.k(1) == IS || matches!(self.k(1), k::ATTR | SQUARE)) {
            let i = self.i;
            self.i += 1;
            while matches!(self.k(0), k::ATTR | SQUARE) {
                self.attributes();
            }
            self.i += 1;
            let ty = self.type_name();
            let end = self.i;
            let def = matches!(at, At::File | At::Rec(_)).then(|| {
                let body = self.t.get(i + 1).map(|t| t.s);
                self.def(Kind::Type, self.say(i), self.t[i], i - 1, end, body, self.owner)
            });
            let mut d = self.blank(name(self.say(i)), Sort::Type, self.t[i].line);
            (d.ty, d.def, d.cond) = (ty, def, self.soft || self.t[i].cond != 0);
            self.put(d, at);
            return self.to_semi(at);
        }
        self.eat(k::TYPENAME);
        // `using a::b;`
        let i = self.i;
        let ty = self.type_path(false);
        if self.i > i {
            let last = self.i - 1;
            if self.t[last].k == k::ID {
                let mut d = self.blank(name(self.say(last)), Sort::Alias, self.t[last].line);
                d.ty = ty;
                self.put(d, at);
            }
            if let At::Rec(r) = at {
                self.c.recs[r as usize].open |= self.t[last].k != k::ID;
            }
        }
        self.to_semi(at);
    }

    fn template(&mut self, at: At) {
        self.i += 1;
        self.blocks.push(vec![]);
        self.generic += 1;
        if self.k(0) == LT {
            self.tparams();
            while self.k(0) == k::TEMPLATE {
                self.i += 1;
                if self.k(0) == LT {
                    self.tparams();
                }
            }
            if self.k(0) == k::REQUIRES {
                self.i += 1;
                self.requires();
            }
            if self.k(0) == k::CONCEPT {
                let i = self.i + 1;
                if self.at(i) == k::ID {
                    let def = self.def(Kind::Type, self.say(i), self.t[i], self.i, i, None, None);
                    let mut d = self.blank(name(self.say(i)), Sort::Type, self.t[i].line);
                    d.def = Some(def);
                    self.put(d, at);
                }
                self.i = i + 1;
                self.to_semi(at);
            } else if self.k(0) == k::USING {
                self.using(at);
            } else {
                // A macro on its own says something of what comes next.
                for _ in 0..4 {
                    let i = self.i;
                    self.item(at);
                    if self.i == i || self.i >= self.stop || !matches!(self.at(self.i - 1), k::ID | CLOSE) {
                        break;
                    }
                }
            }
        } else {
            // `template class Foo<int>;`
            self.to_semi(at);
        }
        self.generic -= 1;
        self.blocks.pop();
    }

    /// The condition of a `requires`, as far as it goes.
    fn requires(&mut self) {
        // `requires requires (T t) { t.foo(); } {`: only the first braces are part of it.
        let mut inner = false;
        loop {
            match self.k(0) {
                OPEN | CURL => self.skip(self.end_of(self.i) + 1),
                k::ID | k::SCOPE => {
                    self.type_path(false);
                    if self.k(0) == OPEN {
                        self.skip(self.end_of(self.i) + 1);
                    }
                }
                k::REQUIRES | k::LIT | 33 => {
                    inner |= self.k(0) == k::REQUIRES;
                    self.i += 1;
                    continue;
                }
                _ => return,
            }
            if !(matches!(self.k(0), k::AND | k::OR) || self.k(0) == CURL && inner) {
                return;
            }
            inner &= self.k(0) == CURL;
            self.i += (self.k(0) != CURL) as usize;
        }
    }

    /// `<class T, int N = 3>`
    fn tparams(&mut self) {
        let Some(end) = self.angle(self.i) else {
            self.i += 1;
            return;
        };
        self.i += 1;
        while self.i < end {
            let start = self.i;
            let next = self.comma_at(self.i, end);
            // `template <int> class T`
            let after = if self.at(start) == k::TEMPLATE { self.angle(start + 1).unwrap_or(start) } else { start };
            // `enable_if_t<is<T>::value, int> = 0` has no name.
            let is = self.is_at(after, next);
            let own = (is > after + 1 && self.at(is - 1) == k::ID && self.at(is - 2) != k::SCOPE).then(|| is - 1);
            // `int (*F)(int)`
            let pointer = (after..next)
                .find(|i| {
                    self.at(*i) == OPEN && self.at(self.path_end(i + 1)) == k::SCOPE && self.at(self.path_end(i + 1) + 1) == STAR
                        || self.at(*i) == OPEN && self.at(i + 1) == STAR
                })
                .and_then(|i| (i..next).find(|j| self.at(*j) == STAR))
                .map(|i| i + 1)
                .filter(|i| self.at(*i) == k::ID);
            if let Some(i) = pointer.or(own) {
                self.soup(start, i);
                let mut d = self.blank(name(self.say(i)), Sort::TParam, self.t[i].line);
                // `int N` is a value, and what `T` is nobody knows.
                d.ty = 0;
                self.put(d, At::Block);
                self.given(start, i + 1, next);
            } else {
                self.soup(start, is);
                self.given(start, is, next);
            }
            self.i = next + 1;
        }
        self.i = end + 1;
    }

    /// `= detail::foo` for the parameter of a template that starts at `start`.
    fn given(&mut self, start: usize, is: usize, end: usize) {
        if self.at(is) != IS || self.path_end(is + 1) != end || !matches!(self.at(is + 1), k::ID | k::SCOPE) {
            return self.soup(is, end);
        }
        self.i = is + 1;
        match self.at(start) {
            k::CLASS | k::TYPENAME => _ = self.type_path(false),
            _ => _ = self.postfix(),
        }
    }

    /// Where the `=` after `i` is at this level, or `end`.
    fn is_at(&self, mut i: usize, end: usize) -> usize {
        while i < end && self.at(i) != IS {
            i = match self.at(i) {
                OPEN | SQUARE | CURL => self.end_of(i),
                LT => self.angle(i).filter(|e| *e < end).unwrap_or(i),
                _ => i,
            } + 1;
        }
        i.min(end)
    }

    /// Where the comma after `i` is at this level, or `end`.
    fn comma_at(&self, mut i: usize, end: usize) -> usize {
        while i < end {
            match self.at(i) {
                COMMA => return i,
                OPEN | SQUARE | CURL => i = self.end_of(i),
                LT if self.cpp => i = self.angle(i).filter(|e| *e < end).unwrap_or(i),
                _ => {}
            }
            i += 1;
        }
        end
    }

    /// Where the `>` for the `<` at `i` is, if that can be one.
    fn angle(&self, i: usize) -> Option<usize> {
        let (mut j, mut depth) = (i, 0);
        while j < self.stop && j < i + 4000 {
            match self.at(j) {
                LT => depth += 1,
                GT => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(j);
                    }
                }
                OPEN | SQUARE | CURL => {
                    let e = self.end_of(j);
                    if e <= j {
                        return None;
                    }
                    j = e;
                }
                // `is<A || B>::value`, and not `a < b || c > d`.
                k::OR
                    if depth == 1
                        && !(j..(j + 60).min(self.stop)).find(|x| self.at(*x) == GT).is_some_and(|x| {
                            matches!(self.at(x + 1), k::SCOPE | COMMA | GT | CURL | SEMI | AMP | k::DOTS | k::EOF | OPEN)
                        }) =>
                {
                    return None;
                }
                SEMI | UNCURL | CLOSE | 93 | k::ASSIGN | k::EOF => return None,
                _ => {}
            }
            j += 1;
        }
        None
    }

    fn attributes(&mut self) {
        let square = self.k(0) == SQUARE;
        if !square {
            self.i += 1;
        }
        if matches!(self.k(0), OPEN | SQUARE) {
            let end = self.end_of(self.i);
            self.skip(end + 1);
        }
    }

    /// The end of the name that starts at `i`: `a::b<c>::d`.
    /// `(Foo::*name)`.
    fn is_to_member(&self, i: usize) -> bool {
        let end = self.path_end(i);
        self.at(i) == k::ID
            && (self.at(end) == k::SCOPE && self.at(end + 1) == STAR || self.at(end) == STAR && self.at(end - 1) == k::SCOPE)
    }

    fn path_end(&self, mut i: usize) -> usize {
        if !self.cpp {
            return i + 1;
        }
        if self.at(i) == k::SCOPE {
            i += 1;
        }
        loop {
            if self.at(i) == k::TEMPLATE {
                i += 1;
            }
            if self.at(i) != k::ID {
                return i;
            }
            i += 1;
            if self.at(i) == LT
                && let Some(e) = self.angle(i)
            {
                i = e + 1;
            }
            if self.at(i) != k::SCOPE || !matches!(self.at(i + 1), k::ID | k::TEMPLATE) {
                return i;
            }
            i += 1;
        }
    }

    /// The type named here.
    fn type_path(&mut self, tag: bool) -> Ix {
        let n = name(self.say(self.i));
        if self.k(0) == k::ID
            && self.path_end(self.i) == self.i + 1
            && let Some(d) = if tag { self.local_tag(n) } else { self.local_type(n) }
        {
            // One written out in a function has a definition to point at.
            let r = if self.c.decls[d as usize].def.is_some() { R::Ex(self.ex(E::Local(d))) } else { R::Local };
            self.refer(RefKind::Type, self.i, r);
            self.i += 1;
            return self.ty(T::Local(d));
        }
        // `ratio<1, pow10(digits)>` looks like a type that takes one.
        if self.cpp && self.angled && !tag && self.k(0) == k::ID && self.path_end(self.i) == self.i + 1 && self.local(n).is_some() {
            self.refer(RefKind::Use, self.i, R::Local);
            self.i += 1;
            return 0;
        }
        let global = self.cpp && self.eat(k::SCOPE);
        let end = self.path_end(self.i);
        let (mut segs, mut args, mut at) = (vec![], vec![], vec![]);
        while self.i < end {
            match self.k(0) {
                k::ID => {
                    segs.push(name(self.say(self.i)));
                    at.push(self.i);
                    self.i += 1;
                }
                LT if self.cpp => args = self.targs(),
                _ => self.i += 1,
            }
        }
        if segs.is_empty() {
            return 0;
        }
        // `T::value_type`
        let first = (!tag && !global).then(|| self.local_type(segs[0])).flatten();
        let alias = first.map(|d| &self.c.decls[d as usize]).filter(|d| d.sort == Sort::Alias);
        if let Some(T::Path { segs: on, .. }) = alias.map(|d| &self.c.tys[d.ty as usize]) {
            // `using a::b;` before `b::c`
            let all: Vec<Name> = on.iter().chain(&segs[1..]).copied().collect();
            let skipped = all.len() - segs.len();
            let ty = self.ty(T::Path { segs: all.into(), args: args.into(), scope: self.scope, tag, global });
            for (n, i) in at.into_iter().enumerate() {
                self.refer(RefKind::Type, i, R::Ty(ty, (n + skipped) as u32 + 1));
            }
            return ty;
        }
        if first.is_some() {
            at.iter().for_each(|i| _ = self.refer(RefKind::Type, *i, R::Local));
            return 0;
        }
        let ty = self.ty(T::Path { segs: segs.into(), args: args.into(), scope: self.scope, tag, global });
        for (n, i) in at.into_iter().enumerate() {
            self.refer(RefKind::Type, i, R::Ty(ty, n as u32 + 1));
        }
        ty
    }

    /// `<int, Foo>`
    fn targs(&mut self) -> Vec<Ix> {
        let Some(end) = self.angle(self.i) else {
            self.i += 1;
            return vec![];
        };
        self.i += 1;
        let mut out = vec![];
        let angled = std::mem::replace(&mut self.angled, true);
        while self.i < end {
            let next = self.comma_at(self.i, end);
            let ty = if self.is_type(self.i, next) {
                self.type_name()
            } else {
                self.assign();
                0
            };
            out.push(ty);
            if self.i < next {
                self.skip(next);
            }
            self.i = next + 1;
        }
        self.angled = angled;
        self.i = end + 1;
        out
    }

    /// Do the words from `i` to `end` read as a type and nothing else?
    fn is_type(&self, mut i: usize, end: usize) -> bool {
        let (mut any, mut built) = (false, false);
        while i < end {
            match self.at(i) {
                k::TYPE | k::STRUCT | k::UNION | k::ENUM | k::CLASS | k::TYPENAME | k::AUTO | k::ATOMIC => {
                    any = true;
                    built = true;
                    i += 1;
                }
                k::QUAL | k::EXTENSION => i += 1,
                k::TYPEOF => {
                    any = true;
                    i = if self.at(i + 1) == OPEN { self.end_of(i + 1) + 1 } else { i + 1 };
                }
                k::ID | k::SCOPE => {
                    if any && self.at(i - 1) == k::ID {
                        return false;
                    }
                    if self.at(i) == k::ID
                        && self.path_end(i) == i + 1
                        && self
                            .local(name(self.say(i)))
                            .is_some_and(|d| !matches!(self.c.decls[d as usize].sort, Sort::Type | Sort::Tag | Sort::TParam))
                    {
                        return false;
                    }
                    any = true;
                    i = self.path_end(i).max(i + 1);
                }
                _ => break,
            }
        }
        if !any {
            return false;
        }
        while i < end {
            match self.at(i) {
                STAR | AMP | k::AND | k::QUAL | k::DOTS | 94 | k::SPEC => i += 1,
                // `foo (*)(int)`; `foo(x)` is a call.
                OPEN if !built && !self.angled && !matches!(self.at(i + 1), STAR | 94) => return false,
                // `(unsigned(x))` makes a value.
                OPEN if self.cpp && !self.angled && self.at(i - 1) == k::TYPE && self.at(i + 1) == k::ID => return false,
                OPEN if matches!(self.at(i + 1), STAR | 94) => {
                    // `(*)`, `(**)[3]`, `(*name)(int)`; `(*(p + 1))` is a value.
                    let close = self.end_of(i);
                    let mut j = i + 1;
                    while matches!(self.at(j), STAR | 94 | k::QUAL) {
                        j += 1;
                    }
                    let named =
                        self.at(j) == k::ID && (j + 1 == close && matches!(self.at(close + 1), OPEN | SQUARE) || self.at(j + 1) == SQUARE);
                    if !(j == close || named || self.at(j) == SQUARE || self.at(j) == OPEN && matches!(self.at(j + 1), STAR | 94)) {
                        return false;
                    }
                    built = true;
                    i = close + 1;
                }
                OPEN => {
                    built = true;
                    i = self.end_of(i) + 1;
                }
                k::NOEXCEPT if built => i += 1,
                SQUARE => i = self.end_of(i) + 1,
                k::ID if self.at(i - 1) == STAR && self.at(i + 1) == k::SCOPE => return true,
                _ => return false,
            }
        }
        i >= end
    }

    /// A type and a name, and nothing else?
    fn is_named(&self, i: usize, end: usize) -> bool {
        end > i + 1
            && self.at(end - 1) == k::ID
            && matches!(self.at(end - 2), STAR | AMP | k::ID | k::TYPE | k::QUAL)
            && self.is_type(i, end - 1)
    }

    /// A type with no name after it: `const foo *`, `int (*)(void)`.
    fn type_name(&mut self) -> Ix {
        let s = self.specs(true);
        self.declarator(s.ty, true).ty
    }

    /// Everything before the name: `static const struct foo`.
    fn specs(&mut self, param: bool) -> Specs {
        let mut s = Specs::default();
        let mut prim: Option<P> = None;
        loop {
            match self.k(0) {
                k::TYPEDEF => s.typedef = true,
                k::STATIC => s.is_static = true,
                k::EXTERN => {
                    s.is_extern = true;
                    self.i += (self.k(1) == k::STR) as usize;
                }
                k::FRIEND => s.friend = true,
                k::SPEC => {
                    s.is_virtual |= self.say(self.i) == "virtual";
                    if self.say(self.i) == "explicit" && self.k(1) == OPEN {
                        self.i += 1;
                        self.skip(self.end_of(self.i) + 1);
                        continue;
                    }
                }
                k::QUAL | k::EXTENSION | k::TYPENAME => {}
                k::ATTR => {
                    self.attributes();
                    continue;
                }
                SQUARE if self.k(1) == SQUARE => {
                    self.attributes();
                    continue;
                }
                k::TYPE => {
                    let p = match self.say(self.i) {
                        "void" => P::Void,
                        "bool" | "_Bool" => P::Bool,
                        "char" => P::Char,
                        "float" | "double" | "_Float16" => P::Float,
                        _ => P::Int,
                    };
                    prim = Some(match (prim, p) {
                        (Some(P::Char | P::Float), P::Int) => prim.unwrap_or(p),
                        (_, p) => p,
                    });
                }
                k::AUTO => {
                    s.auto = true;
                    s.typed |= self.cpp || self.say(self.i) == "__auto_type" || self.k(1) == k::ID && matches!(self.k(2), IS);
                }
                k::ATOMIC if self.k(1) == OPEN => {
                    let end = self.end_of(self.i + 1);
                    self.i += 2;
                    s.ty = self.type_name();
                    s.typed = true;
                    self.skip(end + 1);
                    continue;
                }
                k::ATOMIC => {}
                k::TYPEOF => {
                    let value = self.say(self.i) == "decltype";
                    self.i += 1;
                    s.typed = true;
                    if self.k(0) == OPEN {
                        let end = self.end_of(self.i);
                        self.i += 1;
                        s.ty = if !value && self.is_type(self.i, end) {
                            self.type_name()
                        } else {
                            let e = self.comma();
                            self.ty(T::Of(e))
                        };
                        self.skip(end + 1);
                    }
                    continue;
                }
                k::STRUCT | k::UNION | k::CLASS if !s.typed && prim.is_none() => {
                    (s.ty, s.rec) = self.record();
                    s.typed = true;
                    continue;
                }
                k::ENUM if !s.typed && prim.is_none() => {
                    (s.ty, s.rec) = self.enumeration();
                    s.typed = true;
                    continue;
                }
                k::ID | k::SCOPE if s.typed || prim.is_some() => {
                    // `void WINAPI foo(`
                    // `} _packed_ FOO;`
                    let last = self.i > 0 && self.at(self.i - 1) == 125 && self.k(1) == k::ID && self.k(2) == SEMI;
                    if last && self.k(0) == k::ID && !self.say(self.i + 1).starts_with('_') && (s.typedef || !self.loud(self.i + 1)) {
                        self.word_ref();
                        continue;
                    }
                    // `bool _pure_ foo(`
                    if self.k(0) == k::ID
                        && self.k(1) == k::ID
                        && (self.loud(self.i) && !self.loud(self.i + 1) || self.k(2) == OPEN && self.is_plain(self.i + 1))
                    {
                        self.word_ref();
                        continue;
                    }
                    if self.k(0) == k::ID && (matches!(self.k(1), k::TYPE | k::QUAL) && self.loud(self.i) && !param || self.k(1) == STAR) {
                        self.word_ref();
                        continue;
                    }
                    break;
                }
                k::ID | k::SCOPE => match self.lead(param) {
                    Lead::Type => {
                        s.ty = self.type_path(false);
                        s.typed = true;
                        continue;
                    }
                    Lead::Word => {
                        // `Foo nonnull x`: which of the two is the macro, nobody can tell.
                        let soft = self.soft;
                        self.soft |= !self.loud(self.i);
                        self.word_ref();
                        self.soft = soft;
                        continue;
                    }
                    Lead::Inside(end) => {
                        let loud = self.loud(self.i);
                        self.word_ref();
                        self.i += 1;
                        // `ElfW(Phdr)` is `Elf64_Phdr`.
                        let soft = std::mem::replace(&mut self.soft, true);
                        s.ty = self.type_name();
                        self.soft = soft;
                        s.typed = true;
                        self.skip(end + 1);
                        // `API(char *) foo(void)` is a `char *`, but `array_of(char *) foo` is anything.
                        if !loud || self.k(0) != k::ID || self.k(1) != OPEN && self.k(1) != k::ID {
                            s.ty = 0;
                        }
                        continue;
                    }
                    Lead::Call(end) => {
                        self.word_ref();
                        self.skip(end + 1);
                        continue;
                    }
                    Lead::Name => break,
                },
                _ => break,
            }
            self.i += 1;
        }
        if let (Some(p), false) = (prim, s.typed) {
            s.ty = self.ty(T::Prim(p));
            s.typed = true;
        }
        s
    }

    /// Can this be a name that is declared? `UNUSED`, `__aligned` and `_unused_` seldom are.
    fn is_plain(&self, i: usize) -> bool {
        !self.loud(i) && !self.say(i).starts_with('_')
    }

    /// A word that is most likely a macro.
    fn word_ref(&mut self) {
        let n = name(self.say(self.i));
        self.refer(RefKind::Use, self.i, R::Word(n, false));
        self.i += 1;
    }

    /// What is the name that a declaration starts with?
    fn lead(&self, param: bool) -> Lead {
        let i = self.i;
        let end = self.path_end(i);
        let single = end == i + 1 && self.at(i) == k::ID;
        // One that this very block declares.
        if single && self.cpp && self.local_type(name(self.say(i))).is_some() && self.at(end) != OPEN {
            return Lead::Type;
        }
        let starts = |x: K| {
            matches!(
                x,
                k::TYPE
                    | k::STRUCT
                    | k::UNION
                    | k::ENUM
                    | k::CLASS
                    | k::STATIC
                    | k::EXTERN
                    | k::SPEC
                    | k::TYPEDEF
                    | k::ATTR
                    | k::AUTO
                    | k::TYPEOF
                    | k::ATOMIC
                    | k::TYPENAME
                    | k::FRIEND
            )
        };
        let after = self.at(end);
        if self.cpp && after == k::SCOPE {
            // `Foo::~Foo`, `Foo::operator bool`; `int Foo::*p` is a type.
            return if self.at(end + 1) == STAR { Lead::Type } else { Lead::Name };
        }
        match after {
            k::ID | k::SCOPE if single => {
                let next = self.path_end(end);
                let m = self.at(next);
                let (me, other) = (self.loud(i), self.at(end) == k::ID && self.loud(end));
                match m {
                    k::ID if self.loud(next) && !me && !matches!(self.at(next + 1), k::ID | STAR) => Lead::Type,
                    // `foo_t FAR x;`, and not `static_ INLINE int f(`.
                    k::ID if other && !me && !matches!(self.at(next + 1), k::ID | STAR) => Lead::Type,
                    // `FOO_T foo ALIGNED(8);`
                    k::ID
                        if self.loud(next)
                            && !other
                            && !self.macs.contains(&name(self.say(i)))
                            && matches!(self.at(next + 1), OPEN | SEMI | IS)
                            && !self.say(end).ends_with("_t") =>
                    {
                        Lead::Type
                    }
                    k::ID | k::OPERATOR => Lead::Word,
                    // `int32_t x alignas(16)`
                    k::ATTR if !me => Lead::Type,
                    x if starts(x) => Lead::Word,
                    k::QUAL => Lead::Word,
                    STAR | AMP if me || !other => Lead::Word,
                    // `API size_t (*foo)(int);`
                    OPEN if me
                        && self.at(end) == k::ID
                        && !other
                        && self.at(next + 1) == STAR
                        && self.at(next + 2) == k::ID
                        && self.at(next + 3) == CLOSE
                        && self.at(next + 4) == OPEN =>
                    {
                        Lead::Word
                    }
                    OPEN if self.at(end) == k::ID => {
                        let z = self.at(self.end_of(next) + 1);
                        if (starts(z) || z == k::QUAL && me && other) && !self.nl(self.end_of(next) + 1)
                            || z == k::ID && me && !self.nl(self.end_of(next) + 1) && !self.loud(self.end_of(next) + 1)
                        {
                            Lead::Word
                        } else {
                            Lead::Type
                        }
                    }
                    _ => Lead::Type,
                }
            }
            // `NO_WARNING` and `[[deprecated]]` on the next line.
            SQUARE if single && self.at(end + 1) == SQUARE && self.nl(end) => Lead::Word,
            k::ID => Lead::Type,
            k::QUAL if single => {
                let mut j = end;
                while matches!(self.at(j), k::QUAL) {
                    j += 1;
                }
                let more = self.at(j);
                // `local const uch order[]`
                let four = || self.at(self.path_end(j)) == k::ID && !self.loud(self.path_end(j));
                if starts(more) || more == k::ID && (self.loud(i) && matches!(self.at(self.path_end(j)), k::ID | STAR | AMP) || four()) {
                    Lead::Word
                } else {
                    Lead::Type
                }
            }
            x if starts(x) && single => Lead::Word,
            // `Foo(Foo &&) NOEXCEPT`
            OPEN if self.cpp
                && single
                && !self.is_to_member(end + 1)
                && self.at(end + 1) != STAR
                && self.owner_rec().is_some_and(|r| self.c.recs[r as usize].name == name(self.say(i))) =>
            {
                Lead::Name
            }
            OPEN if single => {
                let m = self.end_of(end);
                let next = self.at(m + 1);
                let part = self.path_end(end + 1);
                let member = self.cpp && part > end + 1 && self.at(part) == k::SCOPE && self.at(part + 1) == STAR;
                if member
                    || matches!(self.at(end + 1), STAR | 94)
                    || self.at(end + 1) == k::ID && self.at(end + 2) == STAR && self.at(m + 1) == OPEN
                {
                    return Lead::Type;
                }
                let on = starts(next) || next == SQUARE && self.at(m + 2) == SQUARE || matches!(next, k::ID | k::QUAL | STAR | k::SCOPE);
                if !on || self.nl(m + 1) && !self.is_type(end + 1, m) || self.cpp && param {
                    return if param { Lead::Type } else { Lead::Name };
                }
                let named = next == STAR || next == k::ID && !matches!(self.at(self.path_end(m + 1)), k::ID | STAR);
                if named && self.is_type(end + 1, m) { Lead::Inside(m) } else { Lead::Call(m) }
            }
            // `Foo::Foo(`
            OPEN if self.cpp => {
                let last = self.say(end - 1);
                let twice = end >= i + 3 && self.at(end - 2) == k::SCOPE && (self.say(end - 3) == last || self.at(end - 3) == GT);
                if twice { Lead::Name } else { Lead::Type }
            }
            _ => Lead::Type,
        }
    }

    /// `struct foo`, with what is in it if that is said here.
    fn record(&mut self) -> (Ix, Option<Ix>) {
        let start = self.i;
        let union = self.k(0) == k::UNION;
        self.i += 1;
        while matches!(self.k(0), k::ATTR) || self.k(0) == SQUARE && self.k(1) == SQUARE {
            self.attributes();
        }
        // `class EXPORT Foo`
        // In a function, `struct addrinfo hints {}` is a variable.
        let inside = self.blocks.len() > self.generic as usize;
        // `class EXPORT [[deprecated]] Foo`
        if self.k(0) == k::ID && self.k(1) == SQUARE && self.k(2) == SQUARE && self.cpp {
            self.word_ref();
            while self.k(0) == SQUARE && self.k(1) == SQUARE {
                self.attributes();
            }
        }
        while self.k(0) == k::ID
            && matches!(self.k(1), k::ID | k::ATTR)
            && (self.cpp && !inside || self.loud(self.i) || !self.cpp && self.k(1) == k::ID && self.k(2) == CURL)
            && self.say(self.i + 1) != "final"
        {
            let end = self.path_end(self.i + 1);
            // `struct FOO foo;` is of type `FOO`.
            let class = self.at(self.i - 1) == k::CLASS || self.cpp && self.macs.contains(&name(self.say(self.i)));
            if matches!(self.at(end), CURL | COLON | k::ID) || self.loud(self.i) && class {
                self.word_ref();
            } else {
                break;
            }
        }
        if self.k(0) == k::ID && self.k(1) == OPEN && self.loud(self.i) && matches!(self.at(self.end_of(self.i + 1) + 1), k::ID) {
            let end = self.end_of(self.i + 1);
            self.skip(end + 1);
        }
        // `union _packed_ {`
        if self.k(0) == k::ID && self.k(1) == CURL && self.say(self.i).starts_with('_') && self.say(self.i).ends_with('_') {
            self.word_ref();
        }
        let mut named = (self.k(0) == k::ID).then_some(self.i);
        let end = if named.is_some() || self.k(0) == k::SCOPE { self.path_end(self.i) } else { self.i };
        let special = named.is_some() && end > self.i + 1;
        let mut open = end;
        if self.say(open) == "final" {
            open += 1;
        }
        while self.at(open) == k::ATTR {
            open = if self.at(open + 1) == OPEN { self.end_of(open + 1) + 1 } else { open + 1 };
        }
        let based = self.cpp && self.at(open) == COLON && named.is_some();
        if self.at(open) != CURL && !based {
            // Only named.
            if self.i == end {
                return (0, None);
            }
            let i = self.i;
            if let (Some(i), SEMI, false) = (named, self.at(end), special) {
                // `struct foo;`
                let mut d = self.blank(name(self.say(i)), Sort::Tag, self.t[i].line);
                let rec = self.rec(name(self.say(i)));
                self.c.recs[rec as usize].union = union;
                self.c.recs[rec as usize].open = self.generic > 0;
                (d.rec, d.ty, d.cond) = (Some(rec), 0, self.soft || self.t[i].cond != 0);
                let at = if self.cpp && !self.blocks.is_empty() && self.generic == 0 { At::Block } else { At::File };
                // One in a class belongs to the class, and nothing is lost if it is not known there.
                let ty = self.type_path(true);
                match self.owner_rec().filter(|_| self.cpp) {
                    Some(r) if start == 0 || self.at(start - 1) != k::FRIEND => _ = self.put(d, At::Rec(r)),
                    None if self.owner.is_none() || !self.cpp => _ = self.put(d, at),
                    _ => {}
                }
                return (ty, None);
            }
            let ty = self.type_path(true);
            // Named here for the first time, maybe.
            let mut d = self.blank(name(self.say(i)), Sort::Tag, self.t[i].line);
            d.cond = self.t[i].cond != 0;
            // `struct foo FOO_CONTENTS;`, where a macro has all that is between the braces.
            if !special && self.blocks.is_empty() && self.k(0) == k::ID && self.macs.contains(&name(self.say(self.i))) {
                let rec = self.rec(d.name);
                (self.c.recs[rec as usize].open, self.c.recs[rec as usize].body) = (true, true);
                (d.rec, d.body, d.cond) = (Some(rec), true, self.soft);
                self.c.decls.push(d);
                self.c.top.push(self.c.decls.len() as u32 - 1);
                return (ty, None);
            }
            if !special && self.k(0) != CURL {
                let rec = self.rec(d.name);
                (d.rec, d.cond) = (Some(rec), self.soft || d.cond);
                // Only named, and for some builds: of a header of theirs.
                self.c.recs[rec as usize].open = d.cond;
                self.c.decls.push(d);
                self.c.top.push(self.c.decls.len() as u32 - 1);
            }
            return (ty, None);
        }
        // `Foo<int>` and `Foo::Bar<int>` are both called by what stands before the `<`.
        let called = if self.at(end - 1) == GT && special {
            (self.i..end).rev().find(|j| self.at(*j) == LT && self.angle(*j) == Some(end - 1)).map_or(self.i, |j| j - 1)
        } else {
            end - 1
        };
        let rec = self.rec(named.map_or(0, |i| name(self.say(if special { called } else { i }))));
        self.c.recs[rec as usize].union = union;
        self.c.recs[rec as usize].body = true;
        let (mut of, mut whose) = (None, None);
        if special {
            // `struct Foo<int> {`: another version of it. `struct Foo::Bar {`: said to be in there.
            if self.at(end - 1) == GT {
                whose = Some(self.type_path(true));
            } else {
                of = Some(self.type_path(true));
                named = Some(end - 1);
            }
        }
        // `typedef struct { } foo;`: called that all the same.
        let brace = (open..self.stop).find(|i| self.at(*i) == CURL).unwrap_or(self.stop);
        let close = if brace < self.stop { self.end_of(brace) } else { self.stop };
        let late = named.or_else(|| {
            let mut j = close + 1;
            while matches!(self.at(j), k::ATTR | STAR) {
                j = if self.at(j + 1) == OPEN { self.end_of(j + 1) + 1 } else { j + 1 };
            }
            (self.at(j) == k::ID && start > 0 && self.at(start - 1) == k::TYPEDEF).then_some(j)
        });
        let def = late.map(|i| {
            let body = self.t.get(brace).map(|t| t.s);
            self.def(Kind::Class, self.say(i), self.t[i], start, close, body, self.owner)
        });
        let line = self.t[start].line;
        let n = self.c.recs[rec as usize].name;
        let mut d = self.blank(n, Sort::Tag, line);
        (d.rec, d.def, d.body, d.cond, d.of) = (Some(rec), def, true, self.soft || self.t[start].cond != 0, of);
        let ty = self.ty(T::Rec(rec));
        let decl = self.c.decls.len() as u32;
        self.c.decls.push(d);
        self.c.recs[rec as usize].decl = Some(decl);
        if n != 0 {
            // In C the tag is known outside the struct it is written in.
            match (self.cpp, self.owner_rec(), self.blocks.len() > self.generic as usize) {
                (true, Some(r), _) => self.c.recs[r as usize].fields.push(decl),
                (_, _, true) => self.blocks.last_mut().expect("a block").push((n, decl)),
                _ => self.c.top.push(decl),
            }
        }
        let (scope, owner, from) = (self.scope, self.owner, self.from);
        if let Some(T::Path { segs, .. }) =
            of.or(whose).map(|t| &self.c.tys[t as usize]).filter(|t| matches!(t, T::Path { segs, .. } if segs.len() > 1))
        {
            // `struct Foo::Bar {` is in `Foo`.
            let segs = segs[..segs.len() - 1].into();
            let up = self.ty(T::Path { segs, args: [].into(), scope: self.scope, tag: false, global: false });
            self.scope = self.scope_in(Around::Out(up));
        }
        self.scope = self.scope_in(Around::Rec(rec));
        self.c.recs[rec as usize].scope = self.scope;
        self.owner = def.or(owner);
        self.i = end;
        if based {
            self.i = open + 1;
            self.from = def.or(from);
            while self.i < brace {
                match self.k(0) {
                    k::ID | k::SCOPE => {
                        let at = self.f.refs.len();
                        let ty = self.type_path(false);
                        self.c.recs[rec as usize].bases.push(ty);
                        self.f.refs[at..].iter_mut().filter(|r| r.kind == RefKind::Type).for_each(|r| r.kind = RefKind::Extends);
                    }
                    k::DOTS | k::TYPEOF => {
                        self.c.recs[rec as usize].open = true;
                        self.i += 1;
                    }
                    _ => self.i += 1,
                }
            }
            self.from = from;
        }
        self.i = brace;
        if self.k(0) == CURL {
            // Not seen from inside a function: what is declared there is not for its members.
            self.from = if from.is_some() { from } else { def };
            self.i += 1;
            while self.i < close {
                self.item(At::Rec(rec));
            }
            self.i = close + 1;
        }
        (self.scope, self.owner, self.from) = (scope, owner, from);
        if whose.is_some() {
            let me = &mut self.c.recs[rec as usize];
            (me.version, me.open) = (!me.open, true);
        }
        while matches!(self.k(0), k::ATTR) {
            self.attributes();
        }
        (ty, Some(rec))
    }

    /// The class whose scope this is.
    fn owner_rec(&self) -> Option<Ix> {
        match self.c.scopes[self.scope as usize].around {
            Around::Rec(r) => Some(r),
            _ => None,
        }
    }

    fn rec(&mut self, name: Name) -> Ix {
        self.c.recs.push(Rec { name, scope: self.scope, ..Rec::default() });
        self.c.recs.len() as u32 - 1
    }

    fn enumeration(&mut self) -> (Ix, Option<Ix>) {
        let start = self.i;
        self.i += 1;
        let scoped = matches!(self.k(0), k::CLASS | k::STRUCT);
        self.i += scoped as usize;
        while matches!(self.k(0), k::ATTR) || self.k(0) == SQUARE && self.k(1) == SQUARE {
            self.attributes();
        }
        while self.k(0) == k::ID && self.k(1) == k::ID && self.loud(self.i) && matches!(self.at(self.path_end(self.i + 1)), CURL | COLON) {
            self.word_ref();
        }
        // `enum ENUM_S64(foo) {`
        let made = self.k(0) == k::ID && self.k(1) == OPEN && self.k(2) == k::ID && self.k(3) == CLOSE && self.k(4) == CURL;
        if made {
            self.word_ref();
            self.i += 1;
        }
        let named = (self.k(0) == k::ID).then_some(self.i);
        let end = if named.is_some() || self.k(0) == k::SCOPE { self.path_end(self.i) } else { self.i };
        // `enum foo : uint8_t {`
        let mut open = end + made as usize;
        if self.at(open) == COLON {
            while !matches!(self.at(open), CURL | SEMI | k::EOF | COMMA | CLOSE | IS) {
                open += 1;
            }
        }
        while self.at(open) == k::ATTR {
            open = if self.at(open + 1) == OPEN { self.end_of(open + 1) + 1 } else { open + 1 };
        }
        if self.at(open) != CURL {
            let ty = if end > self.i { self.type_path(true) } else { 0 };
            if let (Some(i), false) = (named, self.cpp) {
                let mut d = self.blank(name(self.say(i)), Sort::Tag, self.t[i].line);
                let rec = self.rec(d.name);
                self.c.recs[rec as usize].enumeration = true;
                (d.rec, d.cond) = (Some(rec), self.soft);
                self.c.decls.push(d);
                self.c.top.push(self.c.decls.len() as u32 - 1);
            }
            if self.at(open) == SEMI {
                // `enum class Foo : int;`
                if let Some(i) = named {
                    let mut d = self.blank(name(self.say(i)), Sort::Tag, self.t[i].line);
                    let rec = self.rec(d.name);
                    self.c.recs[rec as usize].enumeration = true;
                    d.rec = Some(rec);
                    let at = self.owner_rec().filter(|_| self.cpp).map_or(At::File, At::Rec);
                    self.put(d, at);
                }
                if open > self.i {
                    self.soup(self.i, open);
                    self.i = open;
                }
            }
            return (ty, None);
        }
        let last = if end > start + 2 { end - 1 } else { named.unwrap_or(0) };
        let close = self.end_of(open);
        let late = named
            .map(|i| if end > i + 1 { last } else { i })
            .or_else(|| (self.at(close + 1) == k::ID && start > 0 && self.at(start - 1) == k::TYPEDEF).then_some(close + 1));
        let def = late.map(|i| self.def(Kind::Enum, self.say(i), self.t[i], start, close, Some(self.t[open].s), self.owner));
        let rec = self.rec(named.map_or(0, |_| name(self.say(late.unwrap_or(0)))));
        let r = &mut self.c.recs[rec as usize];
        (r.enumeration, r.scoped, r.body) = (true, scoped, true);
        let n = r.name;
        let mut d = self.blank(n, Sort::Tag, self.t[start].line);
        (d.rec, d.def, d.body, d.cond) = (Some(rec), def, true, self.soft || self.t[start].cond != 0);
        let ty = self.ty(T::Rec(rec));
        let decl = self.c.decls.len() as u32;
        self.c.decls.push(d);
        self.c.recs[rec as usize].decl = Some(decl);
        let here = match (self.cpp, self.owner_rec(), self.blocks.len() > self.generic as usize) {
            (true, Some(r), _) => At::Rec(r),
            (_, _, true) => At::Block,
            _ => At::File,
        };
        let place = |p: &mut Self, n: Name, i: Ix| match here {
            At::Rec(r) => p.c.recs[r as usize].fields.push(i),
            At::Block => p.blocks.last_mut().expect("a block").push((n, i)),
            At::File => p.c.top.push(i),
        };
        if n != 0 {
            place(self, n, decl);
        }
        if open > end && !made {
            self.i = end + 1;
            self.type_name();
        }
        self.i = open + 1;
        let (owner, from) = (self.owner, self.from);
        self.from = def.or(from);
        if scoped {
            // `all = one | two`: its own names are known in it, and only there.
            self.blocks.push(vec![]);
        }
        while self.i < close {
            if self.k(0) != k::ID {
                self.i += 1;
                continue;
            }
            let i = self.i;
            let next = self.comma_at(i, close);
            if self.k(1) == OPEN {
                // `X(a, b)`: made by a macro.
                let end = self.end_of(i + 1);
                let words = (i + 2..end).filter(|j| self.t[*j].k == k::ID).map(|j| self.say(j).into()).collect();
                self.c.makers.push((name(self.say(i)), words));
                self.c.recs[rec as usize].open = true;
                self.skip(end + 1);
                self.eat(COMMA);
                continue;
            }
            if self.k(1) == k::ID && self.loud(i) && self.nl(i + 1) {
                // A macro on a line of its own.
                self.c.recs[rec as usize].open = true;
                self.word_ref();
                continue;
            }
            let cdef = self.def(Kind::Property, self.say(i), self.t[i], i, next.saturating_sub(1).max(i), Some(self.t[i].e), def);
            let mut d = self.blank(name(self.say(i)), Sort::Const, self.t[i].line);
            (d.def, d.ty, d.cond) = (Some(cdef), ty, self.soft || self.t[i].cond != 0);
            let c = self.c.decls.len() as u32;
            let cn = d.name;
            self.c.decls.push(d);
            self.c.recs[rec as usize].fields.push(c);
            match scoped {
                true => self.blocks.last_mut().expect("its own").push((cn, c)),
                false => place(self, cn, c),
            }
            self.i += 1;
            while matches!(self.k(0), k::ATTR) || self.k(0) == SQUARE {
                self.attributes();
            }
            if self.eat(IS) {
                let within = self.from.replace(cdef);
                self.assign();
                self.from = within;
            }
            if self.i < next {
                self.skip(next);
            }
            self.i = self.i.max(next + 1);
        }
        if scoped {
            self.blocks.pop();
        }
        (self.owner, self.from) = (owner, from);
        self.i = close + 1;
        while matches!(self.k(0), k::ATTR) {
            self.attributes();
        }
        (ty, Some(rec))
    }

    /// One declaration, with every name it has.
    fn decl(&mut self, at: At) {
        let start = self.i;
        let soft = self.soft || self.t[start].cond != 0;
        let s = self.specs(false);
        if self.k(0) == SEMI {
            // `CommonHeader;`: a macro that stands for members.
            if let At::Rec(r) = at
                && s.rec.is_none()
                && matches!(self.c.tys[s.ty as usize], T::Path { tag: false, .. })
                && !s.friend
            {
                match &self.c.tys[s.ty as usize] {
                    T::Path { segs, .. } if segs.len() == 1 && !self.cpp => {
                        let n = segs[0];
                        self.c.recs[r as usize].macros.push(n);
                    }
                    _ => self.c.recs[r as usize].open = true,
                }
            }
            // A struct without a name in another: its members are those of the one around it.
            if let (At::Rec(r), Some(inner), false) = (at, s.rec, s.typedef)
                && self.c.recs[inner as usize].name == 0
            {
                match self.c.recs[inner as usize].enumeration {
                    true => {}
                    false => {
                        let mut d = self.blank(0, Sort::Field, self.t[start].line);
                        d.ty = s.ty;
                        self.c.decls.push(d);
                        let i = self.c.decls.len() as u32 - 1;
                        self.c.recs[r as usize].fields.push(i);
                    }
                }
            }
            self.i += 1;
            return;
        }
        if let At::Rec(r) = at
            && !s.typed
            && !matches!(self.k(0), k::ID | k::SCOPE | TILDE | k::OPERATOR)
        {
            self.c.recs[r as usize].open = true;
        }
        if self.cpp && s.auto && (self.k(0) == SQUARE || matches!(self.k(0), AMP | k::AND) && self.k(1) == SQUARE) {
            return self.parts_of(at);
        }
        let mut n = 0;
        loop {
            let scope = self.scope;
            let from = self.from;
            // What a function takes is part of it: its definition is made first, and filled in later.
            let ahead = self.ahead(at, &s, start);
            if let Some(d) = ahead {
                self.from = Some(d);
            }
            let refs = self.f.refs.len();
            let d = self.declarator(s.ty, false);
            let Some(ni) = d.name else {
                (self.scope, self.from) = (scope, from);
                if let Some(x) = ahead
                    && x as usize == self.f.defs.len() - 1
                {
                    self.f.defs.pop();
                    self.f.refs[refs..].iter_mut().for_each(|r| r.from = from);
                }
                // `int : 3;`, or nothing that can be read.
                if self.eat(COLON) {
                    self.assign();
                }
                if let At::Rec(r) = at
                    && self.k(0) != SEMI
                {
                    self.c.recs[r as usize].open = true;
                }
                self.resync(at);
                return;
            };
            // `int foo UNUSED = 3;`
            while self.k(0) == k::ID && (self.loud(self.i) || matches!(self.say(self.i), "override" | "final"))
                || matches!(self.k(0), k::ATTR | k::ASM)
                || self.k(0) == k::REQUIRES && d.fun.is_some()
            {
                if self.eat(k::REQUIRES) {
                    self.requires();
                } else if self.k(0) == k::ID {
                    self.word_ref();
                    if self.k(0) == OPEN {
                        self.skip(self.end_of(self.i) + 1);
                    }
                } else {
                    self.attributes();
                }
            }
            let line = self.t[ni].line;
            let text = if d.special { &self.text[self.t[ni].s as usize..self.t[ni + d.len - 1].e as usize] } else { self.say(ni) };
            let id = name(text);
            let sort = match (s.typedef, d.fun, at) {
                (true, ..) => Sort::Type,
                (_, Some(_), _) => Sort::Fun,
                (_, _, At::Rec(_)) if !s.is_static => Sort::Field,
                _ => Sort::Var,
            };
            if self.eat(COLON) {
                if sort == Sort::Fun {
                    self.i -= 1;
                } else {
                    // A field of some bits.
                    self.assign();
                }
            }
            let mut v = self.blank(id, sort, line);
            (v.ty, v.fun, v.of, v.cond) = (d.ty, d.fun, d.of, soft);
            (v.is_static, v.is_extern) = (s.is_static, s.is_extern);
            // `int foo(a, b) int a; char *b; {`
            let shut = self.i.wrapping_sub(1);
            let old = sort == Sort::Fun && !self.cpp && !matches!(self.k(0), SEMI | COMMA | CURL | IS | k::EOF) && self.old_style();
            // `CASE(foo) {`, where a macro makes the function.
            let made = sort == Sort::Fun && !self.cpp && s.ty == 0 && self.k(0) == CURL;
            if made && self.at(shut) == CLOSE {
                let words = (self.mate[shut] as usize + 1..shut).filter(|i| self.t[*i].k == k::ID).map(|i| self.say(i).into()).collect();
                self.c.makers.push((id, words));
            }
            let old = old || made;
            if let (true, Some(f)) = (old, d.fun) {
                self.c.funs[f as usize].vague = true;
                // The names between the parentheses are of no types.
                if self.at(shut) == CLOSE {
                    let (a, b) = (self.t[self.mate[shut] as usize].s, self.t[shut].s);
                    for (r, p) in self.f.refs.iter().zip(&mut self.c.refs).filter(|(r, _)| a < r.pos && r.pos < b) {
                        if r.kind == RefKind::Type {
                            p.r = R::Local;
                        }
                    }
                }
            }
            let body = sort == Sort::Fun && matches!(self.k(0), CURL | COLON | k::TRY);
            v.body = body;
            if let Some(f) = d.fun.filter(|_| s.is_virtual) {
                self.c.funs[f as usize].is_virtual = true;
            }
            if self.generic > 0
                && let Some(f) = d.fun
            {
                self.c.funs[f as usize].generic = true;
            }
            // `union { .. } DUMMYUNIONNAME;`, which may stand for nothing.
            if let (At::Rec(r), Some(x)) = (at, s.rec)
                && self.loud(ni)
                && self.c.recs[x as usize].name == 0
            {
                self.c.recs[r as usize].open = true;
            }
            let global = !(at == At::Block && sort != Sort::Fun && !s.is_extern);
            let mut def = None;
            if global && !(s.friend && !body) && at != At::Block {
                let kind = match (sort, at, v.of) {
                    (Sort::Fun, At::Rec(_), _) | (Sort::Fun, _, Some(_)) => Kind::Method,
                    (Sort::Fun, ..) => Kind::Function,
                    (Sort::Type, ..) => Kind::Type,
                    (Sort::Field, ..) => Kind::Property,
                    (Sort::Var, At::Rec(_), _) => Kind::Property,
                    _ => Kind::Variable,
                };
                let owner = match (at, v.of) {
                    (At::Rec(_), _) => self.owner,
                    (_, Some(of)) => self.stand_in(of, ni),
                    _ => None,
                };
                let was = self.from;
                self.from = from;
                let x = match ahead {
                    Some(x) => {
                        let y = self.def(kind, text, self.t[ni], start, self.i.saturating_sub(1).max(ni), None, owner);
                        let y = self.f.defs.remove(y as usize);
                        self.f.defs[x as usize] = y;
                        x
                    }
                    None => self.def(kind, text, self.t[ni], start, self.i.saturating_sub(1).max(ni), None, owner),
                };
                self.from = was;
                def = Some(x);
            } else if let Some(x) = ahead {
                // A name in a block has no definition of its own.
                debug_assert!(at != At::Block, "{x}");
            }
            v.def = def;
            if text == "main" && body {
                self.c.main = true;
            }
            let place = if global && at == At::Block { At::File } else { at };
            let me = if s.friend {
                // Found by what a call passes to it.
                (v.def, v.scope) = (None, 0);
                self.c.decls.push(v);
                None
            } else {
                Some(self.put(v, place))
            };
            if let (Some(x), Some(me)) = (def, me)
                && self.c.decls[me as usize].of.is_some()
                && self.at(ni) != k::OPERATOR
            {
                let from = self.from.replace(x);
                self.refer(RefKind::Use, ni, R::Out(me));
                self.from = from;
            }
            if body {
                if let Some(x) = def {
                    self.from = Some(x);
                    self.f.defs[x as usize].body = Some(self.t[self.i].s);
                }
                self.initialisers();
                let generic = self.generic;
                self.body();
                self.generic = generic;
                if let Some(x) = def {
                    let e = self.t[(self.i - 1).min(self.t.len() - 1)];
                    let y = &mut self.f.defs[x as usize];
                    (y.end, y.end_line) = (e.e, e.line);
                }
                (self.scope, self.from) = (scope, from);
                self.eat(SEMI);
                return;
            }
            // Its first value.
            let value = self.i;
            if def.is_some() {
                self.from = def;
            }
            let init = match self.k(0) {
                IS => {
                    self.i += 1;
                    self.first_value(d.ty)
                }
                CURL if self.cpp => self.init_list(d.ty),
                OPEN if self.cpp => {
                    let c = self.call_here(0, None);
                    let e = self.ex(E::New(d.ty, c));
                    if !s.auto && matches!(sort, Sort::Var) {
                        self.f.refs.push(Ref {
                            target: Target::Nom(u32::MAX, id),
                            kind: RefKind::New,
                            pos: self.t[ni].s,
                            line,
                            argc: None,
                            from: self.from,
                        });
                        self.c.refs.push(Place { r: R::Ex(e), within: self.within, nth: self.nth, soft: true, cond: 0 });
                    }
                    e
                }
                _ => 0,
            };
            if let Some(me) = me {
                self.c.decls[me as usize].init = init;
                if s.auto && self.c.decls[me as usize].fun.is_none() {
                    // What it is, its value says.
                    self.c.decls[me as usize].ty = self.auto_type(d.ty, init);
                }
            }
            if let Some(x) = def {
                let e = self.t[self.i.saturating_sub(1).max(ni).min(self.t.len() - 1)];
                let y = &mut self.f.defs[x as usize];
                (y.end, y.end_line) = (e.e, e.line);
                if self.i > value && sort != Sort::Fun {
                    y.body = Some(self.t[value].s);
                }
            }
            (self.scope, self.from) = (scope, from);
            n += 1;
            if n > 4000 || !self.eat(COMMA) {
                break;
            }
        }
        self.resync(at);
    }

    /// `auto [a, b] = x;`
    fn parts_of(&mut self, at: At) {
        self.i += (self.k(0) != SQUARE) as usize;
        let end = self.end_of(self.i);
        let names: Vec<usize> = (self.i..end).filter(|i| self.t[*i].k == k::ID).collect();
        self.i = end + 1;
        let e = match self.k(0) {
            IS => {
                self.i += 1;
                self.assign()
            }
            OPEN | CURL => {
                let end = self.end_of(self.i);
                self.i += 1;
                let e = self.assign();
                self.skip(end + 1);
                e
            }
            _ => 0,
        };
        for (n, i) in names.into_iter().enumerate() {
            let mut v = self.blank(name(self.say(i)), Sort::Var, self.t[i].line);
            let p = self.ex(E::Part(e, n as u32));
            v.ty = self.ty(T::Of(p));
            self.put(v, if at == At::Block { At::Block } else { At::File });
        }
        self.resync(at);
    }

    /// `auto *x = y`: the value itself, whatever stands before the name.
    fn auto_type(&mut self, _: Ix, init: Ix) -> Ix {
        self.ty(T::Of(init))
    }

    /// Room for the definition of what is declared next, so that its parts can point at it.
    fn ahead(&mut self, at: At, s: &Specs, start: usize) -> Option<DefIx> {
        if at == At::Block || s.friend || self.t.is_empty() {
            return None;
        }
        let t = self.t[start.min(self.t.len() - 1)];
        self.from = self.from.or(self.owner);
        Some(self.def(Kind::Variable, "", t, start, start, None, None))
    }

    /// A definition that stands for class `of`, which another file has.
    fn stand_in(&mut self, of: Ix, at: usize) -> Option<DefIx> {
        let T::Path { segs, .. } = &self.c.tys[of as usize] else { return None };
        let n = *segs.last()?;
        // In this very file it is the class itself.
        let here = self.c.recs.iter().find(|r| r.body && r.name == n).and_then(|r| self.c.decls[r.decl? as usize].def);
        if here.is_some() {
            return here;
        }
        if let Some(p) = self.parts.iter().find(|p| p.0 == n) {
            return Some(p.1);
        }
        let text = self.c.words.get(&n)?.clone();
        let from = self.from.take();
        let d = self.def(Kind::Class, &text, self.t[at], at, at, None, None);
        self.from = from;
        self.parts.push((n, d));
        Some(d)
    }

    /// Goes on after the end of a declaration.
    fn resync(&mut self, at: At) {
        if self.eat(SEMI) || self.i >= self.stop {
            return;
        }
        if matches!(self.k(0), UNCURL) || at == At::Block && self.nl(self.i) {
            return;
        }
        // A macro that has no `;` after it.
        if self.nl(self.i) && self.i > 0 && matches!(self.at(self.i - 1), CLOSE | k::ID | UNCURL) {
            return;
        }
        if let At::Rec(r) = at {
            self.c.recs[r as usize].open = true;
        }
        while self.i < self.stop && !matches!(self.k(0), SEMI | UNCURL) {
            let to = if matches!(self.k(0), OPEN | SQUARE | CURL) { self.end_of(self.i) + 1 } else { self.i + 1 };
            let ended = self.k(0) == CURL;
            self.skip(to);
            if ended && self.k(0) != SEMI {
                return;
            }
        }
        self.eat(SEMI);
    }

    /// Declarations of parameters between `)` and `{`.
    fn old_style(&mut self) -> bool {
        let start = self.i;
        let mut i = self.i;
        while i < self.stop && self.at(i) != CURL {
            if matches!(self.at(i), k::EOF | UNCURL | IS) || i > start + 400 {
                return false;
            }
            i = if self.at(i) == OPEN { self.end_of(i) + 1 } else { i + 1 };
        }
        if i >= self.stop || self.at(i - 1) != SEMI {
            return false;
        }
        self.blocks.push(vec![]);
        while self.i < i {
            let was = self.i;
            self.decl(At::Block);
            if self.i == was {
                self.i += 1;
            }
        }
        let own = self.blocks.pop().unwrap_or_default();
        self.shown.retain(|p| !own.iter().any(|o| o.0 == p.0));
        self.shown.extend(own);
        self.i = i;
        true
    }

    fn declarator(&mut self, mut base: Ix, bare: bool) -> Named {
        let start = self.i;
        loop {
            match self.k(0) {
                STAR | 94 => {
                    base = self.ty(T::Ptr(base));
                    self.i += 1;
                }
                AMP | k::AND if self.cpp => {
                    base = self.ty(T::Ref(base));
                    self.i += 1;
                }
                k::QUAL | k::EXTENSION | k::ATOMIC | k::SPEC => self.i += 1,
                k::ATTR => self.attributes(),
                k::ID
                    if matches!(self.k(1), k::ID | STAR)
                        && self.loud(self.i)
                        && (!self.loud(self.i + 1) || self.k(2) == OPEN && self.at(self.end_of(self.i + 2) + 1) == k::ID) =>
                {
                    self.word_ref()
                }
                // `char *nonnull foo`, `char *nonnull *foo`
                k::ID
                    if self.i > start
                        && (self.k(1) == k::ID
                            && self.is_plain(self.i + 1)
                            && matches!(self.k(2), COMMA | CLOSE | IS | SEMI | OPEN | SQUARE | COLON | k::EOF)
                            || matches!(self.k(1), STAR | k::QUAL)
                            || self.cpp && matches!(self.k(1), AMP)) =>
                {
                    self.word_ref()
                }
                // `void PRINTF_LIKE(1, 2) foo(const char *, ...)`
                k::ID if self.k(1) == OPEN && self.loud(self.i) && self.at(self.end_of(self.i + 1) + 1) == k::ID => {
                    let end = self.end_of(self.i + 1);
                    if !matches!(self.at(end + 2), OPEN | k::ID) {
                        break;
                    }
                    self.word_ref();
                    self.i = end + 1;
                }
                k::ID if self.cpp && self.at(self.path_end(self.i)) == k::SCOPE && self.at(self.path_end(self.i) + 1) == STAR => {
                    // `int Foo::*p`
                    self.type_path(false);
                    self.i += 1;
                    base = 0;
                }
                _ => break,
            }
        }
        let mut d = Named { ty: base, ..Named::default() };
        match self.k(0) {
            OPEN if self.grouped(bare) => {
                let open = self.i;
                self.i = self.end_of(open) + 1;
                let (ty, fun) = self.suffix(base, false);
                let shown = std::mem::take(&mut self.shown);
                let (end, stop) = (self.i, self.stop);
                self.i = open + 1;
                self.stop = self.end_of(open);
                d = self.declarator(ty, bare);
                if self.i < self.stop {
                    self.skip(self.stop);
                }
                (self.i, self.stop) = (end, stop);
                // `int (foo)(int)` is a function, `int (*foo)(int)` is not.
                if d.fun.is_none() && d.ty == ty {
                    d.fun = fun;
                }
                if d.fun == fun {
                    self.shown = shown;
                }
                return d;
            }
            k::ID | k::SCOPE | k::OPERATOR | TILDE => {
                if bare
                    && self.k(0) == k::ID
                    && !matches!(self.k(1), COMMA | CLOSE | SQUARE | OPEN | IS | k::EOF | COLON | GT | CURL | k::ID | k::ATTR | SEMI)
                {
                    return d;
                }
                if bare
                    && self.k(0) == k::ID
                    && self.loud(self.i)
                    && self.k(1) == OPEN
                    && self.k(2) == k::ID
                    && self.k(3) == CLOSE
                    && matches!(self.k(4), COMMA | CLOSE | k::EOF)
                {
                    // `void foo(int UNUSED(x))`
                    self.word_ref();
                    (d.ty, d.name) = (base, Some(self.i + 1));
                    self.i += 3;
                    return d;
                }
                self.names(&mut d);
                // `int x alignas(16) [4]`
                while self.k(0) == k::ATTR && self.k(1) == OPEN && self.at(self.end_of(self.i + 1) + 1) == SQUARE {
                    self.attributes();
                }
            }
            _ if bare => {}
            _ => return d,
        }
        if self.cpp && d.name.is_some() && !bare && self.k(0) == OPEN && !d.special && d.of.is_none() && self.is_args(self.i) {
            return d;
        }
        (d.ty, d.fun) = self.suffix(base, true);
        d
    }

    /// The name itself: `foo`, `Foo::bar`, `operator+`, `~Foo`.
    fn names(&mut self, d: &mut Named) {
        // `static int IN_RAM(foo)(int x)`
        let wrapped = self.k(0) == k::ID && self.k(1) == OPEN && self.k(2) == k::ID && self.k(3) == CLOSE;
        if wrapped
            && (self.k(4) == OPEN && !self.cpp
                || self.loud(self.i) && (matches!(self.k(4), OPEN | SQUARE | IS) || matches!(self.k(4), SEMI | COLON) && !self.cpp))
        {
            self.word_ref();
            d.name = Some(self.i + 1);
            self.i += 3;
            return;
        }
        // `foo *MALLOC(x);`, `foo *MALLOC_N(3, x);`
        if self.k(0) == k::ID
            && self.k(1) == OPEN
            && self.loud(self.i)
            && self.i > 0
            && self.at(self.i - 1) == STAR
            && self.blocks.len() > self.generic as usize
        {
            let end = self.end_of(self.i + 1);
            if self.at(end + 1) == SEMI && self.at(end - 1) == k::ID && matches!(self.at(end - 2), OPEN | COMMA) {
                self.word_ref();
                self.soup(self.i + 1, end - 1);
                d.name = Some(end - 1);
                self.i = end + 1;
                return;
            }
        }
        let mut name_at = self.i;
        if self.cpp && matches!(self.k(0), k::ID | k::SCOPE) {
            let end = self.path_end(self.i);
            let odd = self.at(end) == k::SCOPE && matches!(self.at(end + 1), k::OPERATOR | TILDE);
            // The last part, if there are several.
            let mut last = end;
            if !odd {
                last = end - 1;
                if self.at(last) == GT {
                    last = (self.i..end).rev().find(|j| self.at(*j) == LT && self.angle(*j) == Some(end - 1)).map_or(self.i, |j| j - 1);
                }
            }
            if last > self.i && (odd || self.at(last - 1) == k::SCOPE) {
                let stop = self.stop;
                self.stop = if odd { last } else { last - 1 };
                if self.i < self.stop {
                    let of = self.type_path(false);
                    d.of = Some(of);
                    self.scope = self.scope_in(Around::Out(of));
                }
                self.stop = stop;
                name_at = if odd { end + 1 } else { last };
            }
            self.i = name_at;
            if self.k(0) == k::ID {
                self.i += 1;
                if self.k(0) == LT && self.angle(self.i).is_some() {
                    // `foo<int>`: another version.
                    self.targs();
                    d.special = true;
                    d.len = 1;
                }
                d.name = Some(name_at);
                return;
            }
        }
        match self.k(0) {
            k::ID => {
                d.name = Some(self.i);
                self.i += 1;
            }
            TILDE => {
                self.i += 1;
                if matches!(self.k(0), k::ID) {
                    (d.name, d.len, d.special) = (Some(self.i - 1), 2, true);
                    self.i += 1;
                    if self.k(0) == LT && self.angle(self.i).is_some() {
                        self.targs();
                    }
                }
            }
            k::OPERATOR => {
                let start = self.i;
                self.i += 1;
                if self.k(0) == OPEN && self.k(1) == CLOSE || self.k(0) == SQUARE && self.k(1) == 93 {
                    self.i += 2;
                } else {
                    while self.i < self.stop && self.k(0) != OPEN {
                        match self.k(0) {
                            k::ID | k::SCOPE => {
                                self.type_path(false);
                            }
                            _ => self.i += 1,
                        }
                    }
                }
                (d.name, d.len, d.special) = (Some(start), self.i - start, true);
            }
            _ => {}
        }
    }

    /// Is `(` here around a name, and not around what a function takes?
    fn grouped(&self, bare: bool) -> bool {
        let (a, end) = (self.i + 1, self.end_of(self.i));
        match self.at(a) {
            STAR | 94 => true,
            AMP | k::AND => self.cpp,
            k::ID => {
                let loud = self.loud(a) && self.at(a + 1) == STAR;
                let member = self.cpp && self.at(self.path_end(a)) == k::SCOPE && self.at(self.path_end(a) + 1) == STAR;
                loud || member
                    || bare && self.at(a + 1) == OPEN && self.end_of(a + 1) + 1 == end
                    || self.at(a + 1) == CLOSE && self.at(end + 1) == OPEN
                    || bare && loud
            }
            OPEN => !bare && self.at(end + 1) == OPEN,
            k::ATTR => self.at(self.end_of(a + 1) + 1) == STAR,
            _ => false,
        }
    }

    /// C++: `Foo x(1, y);`, and not a function that takes something.
    fn is_args(&self, i: usize) -> bool {
        let end = self.end_of(i);
        // In a class there are only functions.
        if end <= i + 1 || self.blocks.len() <= self.generic as usize && self.owner_rec().is_some() {
            return false;
        }
        // A function goes on differently after it.
        if matches!(self.at(end + 1), CURL | k::QUAL | k::NOEXCEPT | k::ARROW | COLON) || self.at(end + 1) == IS {
            return false;
        }
        let mut a = i + 1;
        while a < end {
            let next = self.comma_at(a, end);
            // `int x UNUSED`
            let b = if next > a + 2 && self.at(next - 1) == k::ID && self.loud(next - 1) && self.at(next - 2) == k::ID {
                next - 1
            } else {
                next
            };
            // Each part of it a type, perhaps with a name.
            let named =
                b > a + 1 && self.at(b - 1) == k::ID && matches!(self.at(b - 2), k::ID | k::TYPE | STAR | AMP | GT | k::QUAL | k::AND);
            let split = (a..b).find(|j| self.at(*j) == IS).unwrap_or(b);
            // `foo *nonnull x`, `foo (&x)[3]`
            let worded =
                b > a + 3 && self.at(b - 1) == k::ID && self.at(b - 2) == k::ID && self.at(b - 3) == STAR && self.is_type(a, b - 2);
            let array = (a + 1..b).find(|j| self.at(*j) == OPEN).is_some_and(|j| {
                self.at(j + 1) == AMP
                    && self.at(j + 2) == k::ID
                    && self.at(j + 3) == CLOSE
                    && self.at(j + 4) == SQUARE
                    && self.is_type(a, j)
            });
            let ok = self.at(a) == k::DOTS
                || worded
                || array
                || self.is_type(a, split)
                || named && self.is_type(a, b - 1) && self.local(name(self.say(a))).is_none()
                || split > a + 1 && self.is_type(a, split - 1)
                || matches!(self.at(a), k::TYPE | k::QUAL | k::STRUCT | k::CLASS | k::TYPENAME | k::ENUM | k::UNION);
            if !ok {
                return true;
            }
            a = next + 1;
        }
        // `Foo x(y);`: in a function `y` is far more often a value.
        let lone = end == i + 2 && self.at(i + 1) == k::ID;
        lone && (self.local(name(self.say(i + 1))).is_some_and(|d| self.c.decls[d as usize].sort == Sort::Var))
    }

    /// What comes after a name: `[3]`, `(int x)`.
    fn suffix(&mut self, base: Ix, first: bool) -> (Ix, Option<Ix>) {
        match self.k(0) {
            SQUARE if self.k(1) == SQUARE => {
                self.attributes();
                self.suffix(base, first)
            }
            SQUARE => {
                let end = self.end_of(self.i);
                self.i += 1;
                while matches!(self.k(0), k::STATIC | k::QUAL) {
                    self.i += 1;
                }
                if self.i < end {
                    self.comma();
                    self.skip(end);
                }
                self.i = end + 1;
                let shown = std::mem::take(&mut self.shown);
                let (inner, _) = self.suffix(base, false);
                self.shown = shown;
                (self.ty(T::Array(inner)), None)
            }
            OPEN => {
                let start = self.i;
                let mut f = self.params();
                f.ret = base;
                f.vague |= !self.steady(start, self.i.saturating_sub(1));
                if self.cpp {
                    self.after_params(&mut f);
                }
                self.c.funs.push(f);
                let i = self.c.funs.len() as u32 - 1;
                if self.k(0) == OPEN || self.k(0) == SQUARE && self.k(1) != SQUARE {
                    let shown = std::mem::take(&mut self.shown);
                    let (ret, _) = self.suffix(base, false);
                    self.shown = shown;
                    self.c.funs[i as usize].ret = ret;
                }
                (self.ty(T::Fn(i)), Some(i))
            }
            _ => {
                let _ = first;
                (base, None)
            }
        }
    }

    /// `const noexcept override -> int`, `= 0`
    fn after_params(&mut self, f: &mut Fun) {
        loop {
            match self.k(0) {
                k::QUAL => {
                    f.is_const |= self.say(self.i) == "const";
                    self.i += 1;
                }
                AMP | k::AND => self.i += 1,
                k::NOEXCEPT | k::THROW => {
                    self.i += 1;
                    if self.k(0) == OPEN {
                        self.skip(self.end_of(self.i) + 1);
                    }
                }
                k::ATTR => self.attributes(),
                SQUARE if self.k(1) == SQUARE => self.attributes(),
                k::REQUIRES => {
                    self.i += 1;
                    self.requires();
                }
                k::ARROW => {
                    self.i += 1;
                    // `-> decltype(x.foo())`
                    let shown = std::mem::take(&mut self.shown);
                    self.blocks.push(shown);
                    let ty = self.type_name();
                    self.shown = self.blocks.pop().unwrap_or_default();
                    f.ret = ty;
                }
                k::ID => match self.say(self.i) {
                    "override" => {
                        f.instead = self.t[self.i].line;
                        self.i += 1;
                    }
                    "final" => self.i += 1,
                    _ if self.loud(self.i) && !self.nl(self.i) => {
                        self.word_ref();
                        if self.k(0) == OPEN {
                            self.skip(self.end_of(self.i) + 1);
                        }
                    }
                    _ => return,
                },
                IS if self.k(1) == k::NUM && self.say(self.i + 1) == "0" => {
                    f.pure = true;
                    self.i += 2;
                }
                IS if matches!(self.k(1), k::DEFAULT | k::DELETE) => {
                    f.deleted = self.k(1) == k::DELETE;
                    self.i += 2;
                }
                _ => return,
            }
        }
    }

    /// What a function takes, from `(` to after `)`.
    fn params(&mut self) -> Fun {
        let mut f = Fun::default();
        let end = self.end_of(self.i);
        self.i += 1;
        self.shown.clear();
        let mut shown = vec![];
        if self.i >= end {
            f.vague = !self.cpp;
            self.i = end + 1;
            return f;
        }
        if self.i + 1 == end && self.say(self.i) == "void" {
            self.i = end + 1;
            return f;
        }
        // `foo(a, b)`: only the names, as it was done long ago.
        let stop = std::mem::replace(&mut self.stop, end);
        let soft = self.soft;
        let mut inner = false;
        while self.i < end {
            let next = self.comma_at(self.i, end);
            if self.k(0) == k::DOTS {
                f.rest = true;
                self.i = next + 1;
                continue;
            }
            let start = self.i;
            // `UNUSED(int x)`
            if self.k(0) == k::ID && self.k(1) == OPEN && self.end_of(self.i + 1) + 1 == next && self.is_named(self.i + 2, next - 1) {
                self.word_ref();
                self.i += 1;
                (inner, self.stop) = (true, next - 1);
            }
            let s = self.specs(true);
            let d = self.declarator(s.ty, true);
            if std::mem::take(&mut inner) {
                self.stop = end;
                self.i = next;
            }
            if !s.typed && d.name.is_none() {
                f.vague = true;
            }
            f.rest |= self.k(0) == k::DOTS;
            f.generic |= self.k(0) == k::DOTS;
            let mut pack = self.eat(k::DOTS);
            let mut name_at = d.name;
            if pack && name_at.is_none() && self.k(0) == k::ID {
                name_at = Some(self.i);
                self.i += 1;
            }
            pack |= (start..next).any(|i| self.at(i) == k::DOTS);
            f.rest |= pack;
            while self.k(0) == k::ID && self.i < next && (self.loud(self.i) || self.k(1) == OPEN)
                || self.k(0) == k::ATTR
                || self.k(0) == SQUARE
            {
                if self.k(0) == k::ID {
                    self.word_ref();
                    if self.k(0) == OPEN {
                        self.skip(self.end_of(self.i) + 1);
                    }
                } else {
                    self.attributes();
                }
            }
            let mut init = false;
            if self.k(0) == IS {
                init = true;
                self.i += 1;
                if self.k(0) == CURL {
                    self.init_list(d.ty)
                } else {
                    self.assign()
                };
            }
            if self.i < next {
                f.vague = true;
                self.skip(next);
            }
            if let Some(i) = name_at {
                let mut v = self.blank(name(self.say(i)), Sort::Var, self.t[i].line);
                // A function or an array there is a pointer to one.
                v.ty = if pack { 0 } else { d.ty };
                self.c.decls.push(v);
                shown.push((name(self.say(i)), self.c.decls.len() as u32 - 1));
            }
            f.params.push(d.ty);
            if !init && !pack {
                f.required = f.params.len() as u32;
            }
            self.i = next + 1;
        }
        self.soft = soft;
        self.stop = stop;
        self.shown = shown;
        self.i = end + 1;
        f
    }

    /// `: a(1), b{2}` of a constructor.
    fn initialisers(&mut self) {
        self.eat(k::TRY);
        if !self.eat(COLON) {
            return;
        }
        let shown = self.shown.clone();
        self.blocks.push(shown.clone());
        while self.i < self.stop {
            match self.k(0) {
                k::ID | k::SCOPE => {
                    let end = self.path_end(self.i);
                    let i = self.i;
                    let e = if end == i + 1 {
                        let me = self.ex(E::This(self.scope));
                        let e = self.ex(E::Arrow(me, name(self.say(i))));
                        self.i += 1;
                        Some(e)
                    } else {
                        self.type_path(false);
                        None
                    };
                    let mut rf = None;
                    let field = e.map(|e| {
                        rf = Some((e, self.refer(RefKind::Use, i, R::Init(e, u32::MAX))));
                        self.ty(T::Of(e))
                    });
                    match self.k(0) {
                        OPEN => {
                            let c = self.call_here(0, None);
                            if let Some((e, r)) = rf {
                                self.c.refs[r].r = R::Init(e, c);
                            }
                        }
                        CURL => {
                            self.init_list(field.unwrap_or(0));
                        }
                        _ => {}
                    }
                    self.eat(k::DOTS);
                }
                COMMA => self.i += 1,
                _ => break,
            }
        }
        self.blocks.pop();
        self.shown = shown;
    }

    /// The base or a member: which, only the linker can say.
    fn soft_ref(&mut self, i: usize, r: R) {
        let soft = std::mem::replace(&mut self.soft, true);
        self.refer(RefKind::Use, i, r);
        self.soft = soft;
    }

    /// A function's body, which sees what was shown last.
    fn body(&mut self) {
        let shown = std::mem::take(&mut self.shown);
        let (within, nth) = (std::mem::take(&mut self.within), std::mem::take(&mut self.nth));
        let angled = std::mem::take(&mut self.angled);
        self.blocks.push(shown);
        self.block();
        // `try { } catch (..) { }` as a whole body.
        while self.k(0) == k::CATCH {
            self.statement();
        }
        self.blocks.pop();
        (self.within, self.nth, self.angled) = (within, nth, angled);
    }

    fn block(&mut self) {
        if self.k(0) != CURL {
            return;
        }
        let end = self.end_of(self.i);
        self.i += 1;
        self.blocks.push(vec![]);
        let scope = self.scope;
        let stop = std::mem::replace(&mut self.stop, end);
        while self.i < end {
            let i = self.i;
            self.statement();
            if self.i == i {
                self.skip(i + 1);
            }
        }
        self.stop = stop;
        self.scope = scope;
        self.blocks.pop();
        self.i = end + 1;
    }

    // ── Statements ────────────────────────────────────────────────────────

    fn statement(&mut self) {
        match self.k(0) {
            CURL => self.block(),
            SEMI | UNCURL | k::ELSE | k::JUMP | k::EXTENSION | k::TRY => self.i += 1,
            k::DO => {
                self.i += 1;
                self.statement();
                if self.eat(k::WHILE) && self.k(0) == OPEN {
                    self.head();
                }
            }
            k::IF | k::WHILE | k::SWITCH => {
                self.i += 1;
                // `if constexpr`
                self.eat(k::SPEC);
                self.blocks.push(vec![]);
                if self.k(0) == OPEN {
                    self.head();
                }
                self.statement();
                if self.k(0) == k::ELSE {
                    self.i += 1;
                    self.statement();
                }
                self.blocks.pop();
            }
            k::FOR => {
                self.i += 1;
                self.blocks.push(vec![]);
                if self.k(0) == OPEN {
                    self.head();
                }
                self.statement();
                self.blocks.pop();
            }
            k::CATCH => {
                self.i += 1;
                if self.k(0) == OPEN {
                    self.params();
                }
                let shown = std::mem::take(&mut self.shown);
                self.blocks.push(shown);
                self.block();
                self.blocks.pop();
            }
            k::RETURN => {
                self.i += 1;
                match self.k(0) {
                    SEMI => {}
                    CURL => {
                        self.init_list(0);
                    }
                    _ => {
                        self.comma();
                    }
                }
                self.eat(SEMI);
            }
            k::CO => {
                self.i += 1;
                self.comma();
                self.eat(SEMI);
            }
            k::GOTO => {
                self.i += 1;
                if self.k(0) == k::ID {
                    self.i += 1;
                } else {
                    self.comma();
                }
                self.eat(SEMI);
            }
            k::CASE => {
                self.i += 1;
                self.ternary();
                if self.eat(k::DOTS) {
                    self.ternary();
                }
                self.eat(COLON);
            }
            k::DEFAULT => {
                self.i += 1;
                self.eat(COLON);
            }
            k::ASM => self.assembly(),
            k::ASSERT => self.item(At::Block),
            k::USING => {
                // Seen by the rest of the block.
                self.scope = self.scope_in(self.c.scopes[self.scope as usize].around);
                self.using(At::Block);
            }
            k::NAMESPACE => self.namespace(),
            k::ID if self.k(1) == COLON && self.k(2) != COLON => self.i += 2,
            // `BENCHMARK_ADVANCED("x")(Meter m) {`
            k::ID
                if self.cpp && self.k(1) == OPEN && self.loud(self.i) && {
                    let end = self.end_of(self.i + 1);
                    self.at(end + 1) == OPEN && self.at(self.end_of(end + 1) + 1) == CURL
                } =>
            {
                let end = self.end_of(self.i + 1);
                self.word_ref();
                self.soup(self.i + 1, end);
                self.i = end + 1;
                self.params();
                let shown = std::mem::take(&mut self.shown);
                self.blocks.push(shown);
                self.block();
                self.blocks.pop();
            }
            // `Array(int) a;`: a macro says the type.
            k::ID if self.k(1) == OPEN && self.is_made_type() => {
                let end = self.end_of(self.i + 1);
                self.word_ref();
                self.soup(self.i + 1, end);
                self.i = end + 1;
                while self.k(0) == k::ID {
                    let v = self.blank(name(self.say(self.i)), Sort::Var, self.t[self.i].line);
                    self.put(v, At::Block);
                    self.i += 1;
                    if self.eat(IS) {
                        self.assign();
                    }
                    if !self.eat(COMMA) {
                        break;
                    }
                }
                self.to_semi(At::Block);
            }
            _ if self.is_decl() => self.decl(At::Block),
            _ => {
                self.comma();
                self.eat(SEMI);
            }
        }
    }

    /// What is in the parentheses after `if`, `while`, `for`.
    fn head(&mut self) {
        let end = self.end_of(self.i);
        self.i += 1;
        let begin = self.i;
        let stop = std::mem::replace(&mut self.stop, end);
        while self.i < end {
            let i = self.i;
            if self.eat(SEMI) {
                continue;
            }
            // `for (auto &x : xs)`
            let colon = (self.i..end).find(|j| self.at(*j) == COLON && !(self.i..*j).any(|q| self.at(q) == 63 || self.at(q) == SEMI));
            if let (true, Some(c)) = (self.cpp, colon) {
                self.each(c, end);
                continue;
            }
            // `if (a & b(c))`: what is declared here has a value.
            let first = (i..end).find(|j| matches!(self.at(*j), SEMI | IS));
            let valued = || first.is_some_and(|j| self.at(j) == IS || i == begin);
            if self.is_decl() && (!matches!(self.k(0), k::ID | k::SCOPE) || valued()) {
                self.decl(At::Block);
            } else {
                self.comma();
            }
            if self.i == i {
                self.skip(i + 1);
            }
        }
        self.stop = stop;
        self.i = end + 1;
    }

    fn each(&mut self, colon: usize, end: usize) {
        let start = self.i;
        let stop = std::mem::replace(&mut self.stop, colon);
        let s = self.specs(false);
        while matches!(self.k(0), AMP | k::AND) {
            self.i += 1;
        }
        let mut names = vec![];
        let mut ty = s.ty;
        if self.k(0) == SQUARE {
            names = (self.i..self.end_of(self.i)).filter(|i| self.t[*i].k == k::ID).collect();
        } else {
            let d = self.declarator(s.ty, false);
            ty = d.ty;
            names.extend(d.name);
        }
        self.stop = stop.min(end);
        self.i = colon + 1;
        let e = if self.k(0) == CURL { self.init_list(0) } else { self.comma() };
        let one = self.ex(E::Each(e));
        let several = names.len() > 1 || self.at(start) == SQUARE;
        for (n, i) in names.into_iter().enumerate() {
            let mut v = self.blank(name(self.say(i)), Sort::Var, self.t[i].line);
            v.ty = match (several, s.auto) {
                (true, _) => {
                    let p = self.ex(E::Part(one, n as u32));
                    self.ty(T::Of(p))
                }
                (_, true) => self.ty(T::Of(one)),
                _ => ty,
            };
            self.put(v, At::Block);
        }
        if self.i < end {
            self.skip(end);
        }
    }

    fn assembly(&mut self) {
        while matches!(self.k(0), k::ASM | k::QUAL | k::GOTO | k::SPEC) {
            self.i += 1;
        }
        if self.k(0) == OPEN {
            let end = self.end_of(self.i);
            // `"r" (x)`: values; everything else in it is text.
            self.i += 1;
            while self.i < end {
                if self.k(0) == OPEN {
                    let e = self.end_of(self.i);
                    self.i += 1;
                    self.comma();
                    self.skip(e + 1);
                } else {
                    self.i += 1;
                }
            }
            self.i = end + 1;
        } else if self.k(0) == CURL {
            self.i = self.end_of(self.i) + 1;
        }
        self.eat(SEMI);
    }

    /// Does a statement here declare something?
    fn is_decl(&self) -> bool {
        match self.k(0) {
            // `void (Foo::*bar)(int)`
            k::TYPE => {
                !(self.cpp && matches!(self.k(1), OPEN | CURL))
                    || self.k(1) == OPEN
                        && self.at(self.end_of(self.i + 1) + 1) == OPEN
                        && (matches!(self.at(self.end_of(self.i + 1) - 2), STAR)
                            // `void (*foo[])(int) = {`
                            || self.k(2) == STAR && self.k(3) == k::ID && self.k(4) == SQUARE)
            }
            k::QUAL
            | k::TYPEDEF
            | k::STATIC
            | k::EXTERN
            | k::SPEC
            | k::ATTR
            | k::STRUCT
            | k::UNION
            | k::ENUM
            | k::CLASS
            | k::AUTO
            | k::ATOMIC
            | k::TEMPLATE => true,
            k::TYPENAME => true,
            k::TYPEOF => true,
            SQUARE if self.k(1) == SQUARE => true,
            k::ID | k::SCOPE => {
                let n = name(self.say(self.i));
                let end = self.path_end(self.i);
                let known = self.local(n);
                if known.is_some() && end == self.i + 1 && self.local_type(n).is_none() {
                    // `node *x = ..` where a `node` is about: nobody gives a product a value.
                    return self.at(end) == STAR && self.at(end + 1) == k::ID && self.at(end + 2) == IS;
                }
                let sure = self.local_type(n).is_some() || end > self.i + 1;
                let mut j = end;
                while self.at(j) == k::QUAL {
                    j += 1;
                }
                let stars = j;
                while matches!(self.at(j), STAR | k::QUAL) || self.cpp && matches!(self.at(j), AMP | k::AND) {
                    j += 1;
                }
                match self.at(j) {
                    k::ID if j == end => {
                        // `FOO` on a line of its own, or `foo bar`.
                        let alone = self.nl(j) && self.loud(self.i) && self.nl(self.i);
                        !alone && !matches!(self.at(j + 1), DOT | k::ARROW | k::INC | k::DEC | k::ASSIGN)
                    }
                    k::ID => {
                        let next = self.at(self.path_end(j));
                        let value = self.local(name(self.say(j))).is_some() && !sure;
                        matches!(next, SEMI | IS | COMMA | SQUARE) && !(value && next != IS && self.at(stars) != STAR)
                            || next == COLON
                            || next == CURL && self.cpp
                            || next == OPEN && self.cpp
                            || next == k::ATTR
                            || next == k::ID && self.loud(j + 1)
                            // `foo *RESTRICT x = y;`
                            || next == k::ID && self.at(j - 1) == STAR && matches!(self.at(j + 2), IS | SEMI)
                    }
                    // `foo (*bar)(int)`
                    OPEN if self.at(j + 1) == STAR
                        && (self.at(j + 2) == k::ID && j == end || self.at(j + 2) == k::QUAL && self.at(j + 3) == k::ID) =>
                    {
                        let (e, n) = (self.end_of(j), if self.at(j + 2) == k::QUAL { j + 3 } else { j + 2 });
                        matches!(self.at(n + 1), CLOSE | SQUARE | OPEN)
                            && self.at(e + 1) == OPEN
                            && matches!(self.at(self.end_of(e + 1) + 1), SEMI | IS)
                    }
                    SQUARE if self.cpp && j == end && self.at(j + 1) == k::ID => false,
                    _ => false,
                }
            }
            _ => false,
        }
    }

    // ── Values ────────────────────────────────────────────────────────────

    fn comma(&mut self) -> Ix {
        let mut e = self.assign();
        while self.k(0) == COMMA {
            self.i += 1;
            e = self.assign();
        }
        e
    }

    /// A value where a `want` goes.
    fn first_value(&mut self, want: Ix) -> Ix {
        if self.k(0) == CURL {
            return self.init_list(want);
        }
        let line = self.t.get(self.i).map_or(0, |t| t.line);
        let e = self.assign();
        self.give(e, want, line);
        e
    }

    fn give(&mut self, e: Ix, want: Ix, line: u32) {
        let mut on = e;
        if let E::Addr(x) = self.c.exs[on as usize] {
            on = x;
        }
        if want != 0 && !self.soft && matches!(self.c.exs[on as usize], E::Name(..) | E::Path(_)) {
            self.c.given.push((on, want, line));
        }
    }

    fn assign(&mut self) -> Ix {
        let l = self.ternary();
        if matches!(self.k(0), IS | k::ASSIGN) {
            let plain = self.k(0) == IS;
            self.i += 1;
            let want = if plain { self.ty(T::Of(l)) } else { 0 };
            self.first_value(want);
        }
        l
    }

    fn ternary(&mut self) -> Ix {
        let c = self.binary();
        if self.k(0) != 63 {
            return c;
        }
        self.i += 1;
        let a = if self.k(0) == COLON { c } else { self.comma() };
        if !self.eat(COLON) {
            return a;
        }
        let b = self.assign();
        self.ex(E::Or(a, b))
    }

    fn binary(&mut self) -> Ix {
        let mut l = self.unary();
        let mut truth = false;
        loop {
            match self.k(0) {
                43 | 45 | STAR | 47 | 37 | AMP | 124 | 94 | k::SHL => {
                    self.i += 1;
                    let r = self.unary();
                    l = self.ex(E::Sum(l, r));
                }
                GT if self.angled => break,
                GT if self.k(1) == GT && self.cpp && self.t[self.i].e == self.t[self.i + 1].s => {
                    self.i += 2;
                    self.unary();
                }
                LT | GT | k::LE | k::GE | k::EQ | k::NE | k::AND | k::OR => {
                    truth = true;
                    self.i += 1;
                    l = self.unary();
                }
                // `(args + ...)`
                k::DOTS if self.cpp && self.k(1) != CLOSE && self.k(1) != COMMA => self.i += 1,
                _ => break,
            }
        }
        if truth { self.ex(E::Prim(P::Bool)) } else { l }
    }

    fn unary(&mut self) -> Ix {
        match self.k(0) {
            STAR => {
                self.i += 1;
                let e = self.unary();
                self.ex(E::Deref(e))
            }
            AMP => {
                self.i += 1;
                let e = self.unary();
                self.ex(E::Addr(e))
            }
            43 | 45 | TILDE | k::INC | k::DEC | k::EXTENSION => {
                self.i += 1;
                self.unary()
            }
            33 => {
                self.i += 1;
                self.unary();
                self.ex(E::Prim(P::Bool))
            }
            // `&&label`
            k::AND if self.k(1) == k::ID => {
                self.i += 2;
                0
            }
            k::SIZEOF => {
                self.i += 1;
                self.eat(k::DOTS);
                if self.k(0) == OPEN && self.is_type(self.i + 1, self.end_of(self.i)) {
                    let end = self.end_of(self.i);
                    self.i += 1;
                    self.type_name();
                    self.skip(end + 1);
                } else {
                    self.unary();
                }
                self.ex(E::Prim(P::Int))
            }
            k::NEW => self.new_value(),
            k::DELETE => {
                self.i += 1;
                if self.k(0) == SQUARE {
                    self.i = self.end_of(self.i) + 1;
                }
                self.unary();
                self.ex(E::Prim(P::Void))
            }
            k::THROW | k::CO => {
                self.i += 1;
                if !matches!(self.k(0), SEMI | CLOSE | COLON) {
                    self.assign();
                }
                0
            }
            OPEN if self.is_cast() => {
                let end = self.end_of(self.i);
                self.i += 1;
                let ty = self.type_name();
                self.skip(end + 1);
                if self.k(0) == CURL {
                    self.init_list(ty);
                    let e = self.ex(E::Cast(ty));
                    return self.tail(e, None);
                }
                self.unary();
                self.ex(E::Cast(ty))
            }
            _ => self.postfix(),
        }
    }

    fn is_cast(&self) -> bool {
        let end = self.end_of(self.i);
        let next = self.at(end + 1);
        if !self.is_type(self.i + 1, end) {
            return false;
        }
        let i = self.i + 1;
        let lone = self.path_end(i) == end && matches!(self.at(i), k::ID | k::SCOPE);
        if !lone {
            // `(foo)`, `(foo *)`, `(int)`; `(a * )` is nothing else.
            return true;
        }
        let known = self.local_type(name(self.say(i))).is_some();
        let s = self.say(end - 1);
        match next {
            k::ID | k::NUM | k::STR | k::CHR | k::SIZEOF | k::LIT | 33 | TILDE | k::THIS | k::CASTS | k::NEW => true,
            CURL => !self.cpp,
            OPEN | 45 | 43 | STAR | AMP | k::INC | k::DEC => {
                known
                    || s.ends_with("_t")
                    || self.c.top.iter().any(|d| {
                        let d = &self.c.decls[*d as usize];
                        d.sort == Sort::Type && d.name == name(s)
                    })
            }
            _ => false,
        }
    }

    fn new_value(&mut self) -> Ix {
        self.i += 1;
        // `new (place) T`
        if self.k(0) == OPEN && !self.is_type(self.i + 1, self.end_of(self.i)) {
            self.call_here(0, None);
        }
        let grouped = self.k(0) == OPEN;
        let end = self.end_of(self.i);
        self.i += grouped as usize;
        let refs = self.f.refs.len();
        let s = self.specs(true);
        let mut ty = s.ty;
        while self.k(0) == STAR {
            ty = self.ty(T::Ptr(ty));
            self.i += 1;
        }
        if grouped {
            self.skip(end + 1);
        }
        let mut array = false;
        while self.k(0) == SQUARE {
            let end = self.end_of(self.i);
            self.i += 1;
            self.comma();
            self.skip(end + 1);
            array = true;
        }
        // The class, which is also what makes one of it.
        let class = self.f.refs[refs..].iter().rposition(|r| r.kind == RefKind::Type).filter(|_| ty == s.ty && !array);
        let call = match self.k(0) {
            OPEN => self.call_here(0, None),
            CURL => {
                self.init_list(ty);
                return {
                    let e = self.ex(E::Cast(ty));
                    self.ex(E::Addr(e))
                };
            }
            _ => self.no_call(),
        };
        let e = self.ex(E::New(ty, call));
        if let Some(r) = class {
            self.f.refs[refs + r].kind = RefKind::New;
            self.c.refs[refs + r].r = R::Ex(e);
        }
        self.ex(E::Addr(e))
    }

    fn no_call(&mut self) -> Ix {
        let line = self.t.get(self.i).map_or(0, |t| t.line);
        self.c.calls.push(Call { callee: 0, args: [].into(), argc: Some(0), within: self.within, nth: self.nth, line });
        self.c.calls.len() as u32 - 1
    }

    /// The arguments from `(` to after `)`, given to `callee`, whose reference is `rf`.
    fn call_here(&mut self, callee: Ix, rf: Option<usize>) -> Ix {
        let (start, end) = (self.i, self.end_of(self.i));
        let line = self.t[start].line;
        self.c.calls.push(Call { callee, args: [].into(), argc: None, within: self.within, nth: self.nth, line });
        let me = self.c.calls.len() as u32 - 1;
        if let Some(r) = rf {
            self.f.refs[r].kind = RefKind::Call;
            self.c.refs[r].r = R::Call(me);
        }
        let keep = (self.within, self.nth, self.stop, self.angled);
        (self.within, self.nth, self.stop, self.angled) = (me + 1, 0, end, false);
        self.i += 1;
        let mut args = vec![];
        let mut many = false;
        while self.i < end {
            let next = self.comma_at(self.i, end);
            let from = self.i;
            if next == from + 1 && self.k(0) == k::ID && self.local(name(self.say(from))).is_none() {
                self.c.handed.push((self.from, name(self.say(from)), me));
            }
            let value = match self.k(0) {
                COMMA => 0,
                // `REPEAT({ int x = 1; foo(x); })`: only a macro takes that.
                CURL if (from..self.end_of(from)).any(|i| self.at(i) == SEMI) => {
                    let soft = std::mem::replace(&mut self.soft, true);
                    self.block();
                    self.soft = soft;
                    0
                }
                CURL => self.init_list(0),
                k::STRUCT | k::UNION | k::ENUM | k::TYPEOF | k::QUAL | k::TYPENAME => self.type_arg(next),
                k::TYPE if !self.cpp || !matches!(self.k(1), OPEN | CURL) => self.type_arg(next),
                // `int(x)` is a value.
                _ if next > from + 1 && !(self.cpp && self.k(0) == k::TYPE) && self.is_type(from, next) => self.type_arg(next),
                _ => self.assign(),
            };
            many |= (from..next).any(|i| self.at(i) == k::DOTS) || self.many != 0 && next == from + 1 && name(self.say(from)) == self.many;
            if self.i < next {
                // `foo x`: a type and a name for a macro.
                if self.k(0) == k::ID && self.i + 1 == next {
                    self.c.handed.push((self.from, name(self.say(self.i)), me));
                }
                self.skip(next);
                many |= next < end && self.at(next) != COMMA;
            }
            args.push(value);
            self.nth += 1;
            self.i = next + 1;
            // `foo(a, )`
            if next < end && next + 1 == end {
                args.push(0);
            }
        }
        (self.within, self.nth, self.stop, self.angled) = keep;
        let c = &mut self.c.calls[me as usize];
        c.argc = (!many && self.turns.get(start) == self.turns.get(end)).then_some(args.len() as u32);
        c.args = args.into();
        if let Some(r) = rf {
            self.f.refs[r].argc = c.argc.map(|n| n.min(255) as u8);
        }
        self.i = end + 1;
        me
    }

    fn type_arg(&mut self, next: usize) -> Ix {
        let ty = self.type_name();
        // `int x`: a macro that declares it.
        if self.i < next && self.k(0) == k::ID {
            let n = name(self.say(self.i));
            let mut v = self.blank(n, Sort::Var, self.t[self.i].line);
            v.ty = ty;
            self.put(v, At::Block);
            self.i += 1;
        }
        self.ex(E::Cast(ty))
    }

    fn postfix(&mut self) -> Ix {
        let (e, rf) = self.primary();
        self.tail(e, rf)
    }

    fn tail(&mut self, mut e: Ix, mut rf: Option<usize>) -> Ix {
        loop {
            match self.k(0) {
                OPEN => {
                    let c = self.call_here(e, rf.take());
                    e = self.ex(E::Call(c));
                }
                SQUARE => {
                    let end = self.end_of(self.i);
                    self.i += 1;
                    if self.i < end {
                        let angled = std::mem::take(&mut self.angled);
                        self.comma();
                        self.angled = angled;
                        self.skip(end);
                    }
                    self.i = end + 1;
                    e = self.ex(E::At(e));
                    rf = None;
                }
                DOT | k::ARROW => {
                    let arrow = self.k(0) == k::ARROW;
                    self.i += 1;
                    self.eat(k::TEMPLATE);
                    match self.k(0) {
                        k::ID => {
                            let (i, n) = (self.i, name(self.say(self.i)));
                            // `x.Base::foo()`
                            if self.cpp && self.path_end(i) > i + 1 && self.at(i + 1) == k::SCOPE {
                                let end = self.path_end(i);
                                self.skip(end);
                                (e, rf) = (0, None);
                                continue;
                            }
                            e = self.ex(if arrow { E::Arrow(e, n) } else { E::Member(e, n) });
                            rf = Some(self.refer(RefKind::Use, i, R::Ex(e)));
                            self.i += 1;
                            if self.k(0) == LT && self.cpp && self.is_targs(self.i) {
                                self.targs();
                            }
                        }
                        k::OPERATOR => {
                            let mut d = Named::default();
                            self.names(&mut d);
                            (e, rf) = (0, None);
                        }
                        // `p->~Foo()`, `x.*y`
                        _ => {
                            self.eat(TILDE);
                            if matches!(self.k(0), k::ID | STAR) {
                                self.i += 1;
                            }
                            (e, rf) = (0, None);
                        }
                    }
                }
                k::INC | k::DEC => {
                    self.i += 1;
                    rf = None;
                }
                // `foo(..) bar` where strings are joined: `"%" PRIu64`
                CURL if self.cpp && rf.is_some_and(|r| self.braced(r)) => {
                    let r = rf.take().expect("a name");
                    let R::Ex(on) = self.c.refs[r].r else { return e };
                    let ty = self.as_type(on);
                    self.init_list(ty);
                    e = self.ex(E::Cast(ty));
                }
                _ => return e,
            }
        }
    }

    /// The type that a name on its own stands for.
    fn as_type(&mut self, e: Ix) -> Ix {
        match self.c.exs[e as usize] {
            E::Name(n, scope) => self.ty(T::Path { segs: [n].into(), args: [].into(), scope, tag: false, global: false }),
            E::Path(t) => t,
            _ => 0,
        }
    }

    /// `Foo{1, 2}`, and not `if (foo) {`: there the brace is outside what is being read.
    fn braced(&self, r: usize) -> bool {
        let named = matches!(self.c.refs[r].r, R::Ex(e) if matches!(self.c.exs[e as usize], E::Name(..) | E::Path(_)));
        named && !self.nl(self.i) && self.i > 0 && !matches!(self.at(self.i - 1), CLOSE) && !self.loud(self.i - 1)
    }

    /// `foo<int>(..)`: are these arguments of a template?
    fn is_targs(&self, i: usize) -> bool {
        let Some(e) = self.angle(i) else { return false };
        if self.at(i - 1) == k::ID && self.local(name(self.say(i - 1))).is_some_and(|d| self.c.decls[d as usize].sort == Sort::Var) {
            return false;
        }
        let mut j = i;
        while j < e {
            if self.at(j) == k::AND && !matches!(self.at(j + 1), GT | COMMA | k::DOTS) {
                return false;
            }
            j = if matches!(self.at(j), OPEN | CURL | SQUARE) { self.end_of(j) + 1 } else { j + 1 };
        }
        matches!(self.at(e + 1), OPEN | CURL | k::SCOPE | CLOSE | COMMA | SEMI | GT | k::DOTS | 63 | k::EOF | k::AND | k::OR)
            || self.at(e + 1) == UNCURL
    }

    fn primary(&mut self) -> (Ix, Option<usize>) {
        let i = self.i;
        let e = match self.k(0) {
            k::NUM => {
                self.i += 1;
                let s = self.say(i);
                let real = !s.starts_with("0x") && !s.starts_with("0X") && s.contains(['.', 'e', 'E', 'f']);
                // `64 KB`
                while self.k(0) == k::ID && self.loud(self.i) && !self.nl(self.i) && self.k(1) != OPEN {
                    self.word_ref();
                }
                E::Prim(if real { P::Float } else { P::Int })
            }
            k::CHR => {
                self.i += 1;
                E::Prim(P::Char)
            }
            k::LIT => {
                self.i += 1;
                E::Prim(if self.say(i) == "nullptr" { P::Nil } else { P::Bool })
            }
            k::STR => {
                // `"%" PRIu64 "\n"`
                while self.k(0) == k::STR
                    || self.k(0) == k::ID && !self.is_local(self.i) && !self.nl(self.i)
                    || self.k(0) == k::ID && self.k(1) == k::STR
                {
                    if self.k(0) == k::ID {
                        self.word_ref();
                        if self.k(0) == OPEN {
                            self.call_here(0, None);
                        }
                    } else {
                        self.i += 1;
                    }
                }
                E::Str
            }
            OPEN => {
                let end = self.end_of(i);
                self.i += 1;
                if self.k(0) == CURL {
                    // `({ .. })`: what its last statement is.
                    self.block();
                    self.skip(end + 1);
                    return (0, None);
                }
                let (stop, angled) = (std::mem::replace(&mut self.stop, end), std::mem::take(&mut self.angled));
                let lone = self.k(0) == k::ID && i + 2 == end;
                let refs = self.f.refs.len();
                let e = self.comma();
                self.skip(end);
                (self.stop, self.angled) = (stop, angled);
                self.i = end + 1;
                let rf = (lone && self.f.refs.len() == refs + 1).then_some(refs);
                if let (Some(r), OPEN) = (rf, self.k(0))
                    && self.local(name(self.say(i + 1))).is_none()
                {
                    // `(foo)(x)`: a type and a value, or a call of `foo`.
                    let ty = self.as_type(e);
                    let c = self.call_here(e, None);
                    self.c.refs[r].soft = true;
                    let call = self.ex(E::Call(c));
                    return (self.ex(E::Either(ty, call)), None);
                }
                return (e, None);
            }
            // `operator[](x)`, `::operator new(n)`
            k::OPERATOR | k::SCOPE if self.k(0) == k::OPERATOR || self.k(1) == k::OPERATOR => {
                self.i += (self.k(0) == k::SCOPE) as usize;
                let at = self.i;
                let mut d = Named::default();
                self.names(&mut d);
                if self.i == at {
                    self.i += 1;
                }
                let word = &self.text[self.t[at].s as usize..self.t[self.i - 1].e as usize];
                let e = self.ex(E::Name(name(word), self.scope));
                return (e, None);
            }
            SQUARE if self.cpp => return (self.lambda(), None),
            CURL => return (self.init_list(0), None),
            k::ID | k::SCOPE => return self.named(),
            k::THIS => {
                self.i += 1;
                E::This(self.scope)
            }
            k::GENERIC => {
                self.i += 1;
                if self.k(0) == OPEN {
                    let end = self.end_of(self.i);
                    self.skip(end + 1);
                }
                E::Unknown
            }
            k::CASTS => {
                self.i += 1;
                let ty = if self.k(0) == LT { self.targs().first().copied().unwrap_or(0) } else { 0 };
                if self.k(0) == OPEN {
                    self.call_here(0, None);
                }
                E::Cast(ty)
            }
            k::TYPEID | k::NOEXCEPT => {
                self.i += 1;
                if self.k(0) == OPEN {
                    let end = self.end_of(self.i);
                    if self.is_type(self.i + 1, end) {
                        self.i += 1;
                        self.type_name();
                    }
                    self.skip(end + 1);
                }
                E::Unknown
            }
            k::REQUIRES => {
                self.i += 1;
                self.requires();
                E::Unknown
            }
            k::TYPE | k::TYPENAME | k::TYPEOF | k::STRUCT | k::UNION | k::ENUM | k::QUAL | k::AUTO => {
                // `int(x)`, `typename T::foo{}`
                let s = self.specs(true);
                match self.k(0) {
                    OPEN => {
                        self.call_here(0, None);
                    }
                    CURL => {
                        self.init_list(s.ty);
                    }
                    _ => {}
                }
                E::Cast(s.ty)
            }
            _ => return (0, None),
        };
        (self.ex(e), None)
    }

    fn is_local(&self, i: usize) -> bool {
        self.local(name(self.say(i))).is_some()
    }

    /// A name, alone or in a space.
    fn named(&mut self) -> (Ix, Option<usize>) {
        let i = self.i;
        let end = self.path_end(i);
        let n = name(self.say(i));
        let targs = self.cpp && self.at(i + 1) == LT && end > i + 1 && !self.is_targs(i + 1);
        if self.k(0) == k::ID && (end == i + 1 || targs) {
            self.i += 1;
            if let Some(d) = self.local(n) {
                let e = self.ex(E::Local(d));
                return (e, Some(self.refer(RefKind::Use, i, R::Local)));
            }
            // `offsetof(foo, bar.baz)`
            if self.k(0) == OPEN && matches!(self.say(i), "offsetof" | "__builtin_offsetof" | "container_of") {
                return (self.offset(i), None);
            }
            let e = self.ex(E::Name(n, self.scope));
            return (e, Some(self.refer(RefKind::Use, i, R::Ex(e))));
        }
        let refs = self.f.refs.len();
        let ty = self.type_path(false);
        // `Foo::~Foo`, `Foo::operator()`
        if self.cpp && self.k(0) == k::SCOPE {
            self.i += 1;
            let mut d = Named::default();
            self.names(&mut d);
            return (0, None);
        }
        let e = self.ex(E::Path(ty));
        let last = self.f.refs.len() - 1;
        if self.f.refs.len() == refs || ty == 0 {
            return (0, None);
        }
        // The last part is a value more often than a type.
        let last = (refs..=last).rev().find(|r| matches!(self.c.refs[*r].r, R::Ty(t, _) if t == ty));
        if let Some(r) = last {
            self.f.refs[r].kind = RefKind::Use;
            self.c.refs[r].r = R::Ex(e);
        }
        (e, last)
    }

    fn offset(&mut self, i: usize) -> Ix {
        let end = self.end_of(self.i);
        let of = self.say(i) == "container_of";
        let e = self.ex(E::Name(name(self.say(i)), self.scope));
        self.soft_ref(i, R::Ex(e));
        self.i += 1;
        if of {
            let next = self.comma_at(self.i, end);
            self.assign();
            self.skip(next + 1);
        }
        let next = self.comma_at(self.i, end);
        let ty = self.type_name();
        self.skip(next + 1);
        let mut at = ty;
        while self.i < end {
            match self.k(0) {
                k::ID => {
                    let n = name(self.say(self.i));
                    self.refer(RefKind::Use, self.i, R::Key(at, n));
                    at = self.ty(T::Field(at, n));
                    self.i += 1;
                }
                SQUARE => {
                    self.i += 1;
                    self.comma();
                    self.eat(93);
                    at = self.ty(T::Nth(at, 0));
                }
                DOT => self.i += 1,
                _ => break,
            }
        }
        self.skip(end + 1);
        if !of {
            return self.ex(E::Prim(P::Int));
        }
        let p = self.ty(T::Ptr(ty));
        self.ex(E::Cast(p))
    }

    /// `{ .a = 1, [2] = b, c }`, written for a `want`.
    fn init_list(&mut self, want: Ix) -> Ix {
        let end = self.end_of(self.i);
        let stop = std::mem::replace(&mut self.stop, end);
        let angled = std::mem::take(&mut self.angled);
        self.i += 1;
        let mut nth = 0;
        let mut several = false;
        while self.i < end {
            let next = self.comma_at(self.i, end);
            let start = self.i;
            let mut ty = 0;
            let mut said = false;
            // A macro may stand for several.
            if next == start + 1 && self.k(0) == k::ID && self.loud(start) || self.k(0) == k::ID && self.k(1) == OPEN && self.loud(start) {
                several = true;
            }
            // `name: value` is how GNU C once had it.
            if self.k(0) == k::ID && self.k(1) == COLON && !self.cpp {
                let n = name(self.say(self.i));
                self.refer(RefKind::Key, self.i, R::Key(want, n));
                ty = self.ty(T::Field(want, n));
                self.i += 2;
                said = true;
            }
            while !said || matches!(self.k(0), DOT | SQUARE) {
                let on = if said { ty } else { want };
                match (self.k(0), self.k(1)) {
                    (DOT, k::ID) => {
                        let n = name(self.say(self.i + 1));
                        self.refer(RefKind::Key, self.i + 1, R::Key(on, n));
                        ty = self.ty(T::Field(on, n));
                        self.i += 2;
                    }
                    (SQUARE, _) if !self.cpp => {
                        let e = self.end_of(self.i);
                        self.i += 1;
                        self.ternary();
                        if self.eat(k::DOTS) {
                            self.ternary();
                        }
                        self.skip(e + 1);
                        ty = self.ty(T::Nth(on, 0));
                    }
                    _ => break,
                }
                said = true;
            }
            if said {
                self.eat(IS);
            } else if want != 0 {
                ty = self.ty(T::Nth(want, if self.steady(self.i, end) && !several { nth } else { u32::MAX }));
            }
            if self.i < next {
                self.first_value(ty);
            }
            if self.i < next {
                self.skip(next);
            }
            self.i = next.max(start) + 1;
            nth += 1;
        }
        (self.stop, self.angled) = (stop, angled);
        self.i = end + 1;
        0
    }

    fn lambda(&mut self) -> Ix {
        let end = self.end_of(self.i);
        self.blocks.push(vec![]);
        self.i += 1;
        while self.i < end {
            let next = self.comma_at(self.i, end);
            while matches!(self.k(0), AMP | STAR | IS | k::DOTS) {
                self.i += 1;
            }
            if self.k(0) == k::ID && matches!(self.k(1), IS | OPEN | CURL) {
                // `[x = foo()]`
                let i = self.i;
                self.i += 1;
                self.eat(IS);
                let e = self.assign();
                let mut v = self.blank(name(self.say(i)), Sort::Var, self.t[i].line);
                v.ty = self.ty(T::Of(e));
                self.put(v, At::Block);
            } else if self.i < next {
                self.assign();
            }
            self.skip(next + 1);
        }
        self.i = end + 1;
        if self.k(0) == LT {
            self.tparams();
        }
        let mut f = Fun::default();
        if self.k(0) == OPEN {
            f = self.params();
        } else {
            self.shown.clear();
        }
        while matches!(self.k(0), k::SPEC | k::QUAL | k::NOEXCEPT | k::ARROW | k::ATTR) || self.k(0) == SQUARE {
            let i = self.i;
            self.after_params(&mut f);
            if self.i == i {
                self.i += 1;
            }
        }
        self.c.funs.push(f);
        let fun = self.c.funs.len() as u32 - 1;
        self.body();
        self.blocks.pop();
        self.ex(E::Lambda(fun))
    }
}

enum Lead {
    Type,
    /// A macro before it.
    Word,
    /// `PUBLIC(int) foo`: the type is in the parentheses, which end here.
    Inside(usize),
    Call(usize),
    /// No type: this is the name itself.
    Name,
}

/// Does this word start a declaration?
fn is_start(k: K) -> bool {
    matches!(
        k,
        k::TYPE
            | k::STRUCT
            | k::UNION
            | k::ENUM
            | k::CLASS
            | k::QUAL
            | k::SPEC
            | k::EXTERN
            | k::TYPENAME
            | k::TYPEOF
            | k::AUTO
            | k::USING
            | k::TYPEDEF
    )
}
