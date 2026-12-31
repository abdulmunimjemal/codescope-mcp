//! From Rust's text to the tree in [`super::Rs`].
//!
//! Written by hand, for two reasons. What is given to a macro is only tokens: here it is
//! read in place, as expressions, with its true positions, where a parser of files needs a
//! second text for that. And a file goes straight to what the linker needs, with no tree of
//! all its spaces and commas between, so that a large workspace is read in a blink. It is C-free
//! and builds wherever Rust does. It is held to every file of the standard library and of
//! the crates at hand (`codescope debug --parses DIR`), which it has to read without an error.

use super::lex::{K, Tok, lex};
use super::*;

/// Did it parse? The place of trouble is noted already.
type Ok_<T> = Result<T, ()>;

struct P<'s> {
    text: &'s str,
    toks: Vec<Tok>,
    i: usize,
    f: FileFacts,
    r: Rs,
    scope: Ix,
    around: Ix,
    from: Option<DefIx>,
    /// Only what others can use is wanted.
    outside: bool,
    /// Reading what may turn out to be something else: errors are no news.
    trial: bool,
    /// How far in brackets.
    deep: u32,
    /// Methods of an `impl`, and the name of what it is for.
    homeless: Vec<(Name, Str, DefIx, u32, u32, u32)>,
}

#[derive(Default, Clone)]
struct Attrs {
    dim: bool,
    /// When `dim`: the condition.
    cond: Option<Cond>,
    test: bool,
    open: bool,
    grown: bool,
    derives: Vec<Name>,
    path: Option<Str>,
    exported: bool,
    given: Vec<Name>,
    start: u32,
    line: u32,
}

/// Lengths of all that grows, to go back to.
struct Mark([usize; 18], usize, Option<DefIx>, Ix, Ix);

macro_rules! kw {
    ($($n:ident = $s:literal),* $(,)?) => { $(const $n: Name = name($s);)* };
}
kw! {
    AS = "as", ASYNC = "async", AWAIT = "await", BREAK = "break", CONST = "const", CONTINUE = "continue", CRATE = "crate", DYN = "dyn",
    ELSE = "else", ENUM = "enum", EXTERN = "extern", FALSE = "false", FN = "fn", FOR = "for", IF = "if", IMPL = "impl", IN = "in",
    LET = "let", LOOP = "loop", MATCH = "match", MOD = "mod", MOVE = "move", MUT = "mut", PUB = "pub", REF = "ref", RETURN = "return",
    SELF = "self", SELF_TY = "Self", STATIC = "static", STRUCT = "struct", SUPER = "super", TRAIT = "trait", TRUE = "true",
    TYPE = "type", UNSAFE = "unsafe", USE = "use", WHERE = "where", WHILE = "while", UNION = "union", AUTO = "auto", DEFAULT = "default",
    MACRO_RULES = "macro_rules", UNDERSCORE = "_", SAFE = "safe", RAW = "raw", MACRO = "macro", TRY = "try", BOX = "box", GEN = "gen",
    BUILTIN = "builtin", YIELD = "yield",
}

fn is_keyword(n: Name) -> bool {
    matches!(
        n,
        AS | ASYNC
            | AWAIT
            | BREAK
            | CONST
            | CONTINUE
            | CRATE
            | DYN
            | ELSE
            | ENUM
            | EXTERN
            | FALSE
            | FN
            | FOR
            | IF
            | IMPL
            | IN
            | LET
            | LOOP
            | MATCH
            | MOD
            | MOVE
            | MUT
            | PUB
            | REF
            | RETURN
            | SELF
            | SELF_TY
            | STATIC
            | STRUCT
            | SUPER
            | TRAIT
            | TRUE
            | TYPE
            | UNSAFE
            | USE
            | WHERE
            | WHILE
            | UNDERSCORE
    )
}

pub fn read(text: &str, outside: bool) -> FileFacts {
    let lexed = lex(text);
    let mut p = P {
        text,
        toks: lexed.toks,
        i: 0,
        f: FileFacts::default(),
        r: Rs::default(),
        scope: 0,
        around: 0,
        from: None,
        outside,
        trial: false,
        deep: 0,
        homeless: vec![],
    };
    p.f.quiet = lexed.quiet;
    p.r.scopes.push(Scope { module: true, ..Default::default() });
    p.r.gens.push(Generics::default());
    p.r.around.push(Around { up: None, gens: 0, me: Me::None });
    p.r.tys.push(T::Unknown);
    p.r.exs.push(E::Unknown);
    p.r.pats.push(Pa::Unknown);
    if let Some((l, what)) = lexed.error {
        p.f.first_error = Some((l, what.into()));
        p.f.parse_errors = 1;
    }
    p.inner_attrs();
    p.items(None);
    p.settle();
    p.f.rust = Some(Box::new(p.r));
    p.f
}

impl<'s> P<'s> {
    fn t(&self) -> Tok {
        self.toks[self.i]
    }

    fn ahead(&self, n: usize) -> Tok {
        self.toks[(self.i + n).min(self.toks.len() - 1)]
    }

    fn say(&self, t: Tok) -> &'s str {
        &self.text[t.at as usize..t.end as usize]
    }

    fn fail<X>(&mut self) -> Ok_<X> {
        if !self.trial {
            self.f.parse_errors += 1;
            let t = self.t();
            if self.f.first_error.is_none() {
                self.f.first_error = Some((t.line, "this does not parse".into()));
            }
        }
        Err(())
    }

    /// At this keyword?
    fn at(&self, w: Name) -> bool {
        let t = self.t();
        t.k == K::Word && t.name == w
    }

    fn at_n(&self, n: usize, w: Name) -> bool {
        let t = self.ahead(n);
        t.k == K::Word && t.name == w
    }

    fn eat(&mut self, w: Name) -> bool {
        let yes = self.at(w);
        self.i += yes as usize;
        yes
    }

    /// At these signs, with nothing between them?
    fn sign(&self, s: &str) -> bool {
        self.sign_n(0, s)
    }

    fn sign_n(&self, n: usize, s: &str) -> bool {
        let b = s.as_bytes();
        (0..b.len()).all(|j| {
            let t = self.ahead(n + j);
            t.k == K::P(b[j]) && (j == 0 || self.ahead(n + j - 1).end == t.at)
        })
    }

    fn eat_sign(&mut self, s: &str) -> bool {
        let yes = self.sign(s);
        if yes {
            self.i += s.len();
        }
        yes
    }

    fn want_sign(&mut self, s: &str) -> Ok_<()> {
        if self.eat_sign(s) { Ok(()) } else { self.fail() }
    }

    /// `:` and not `::`
    fn colon(&self) -> bool {
        self.sign(":") && !self.sign("::")
    }

    fn open(&self, c: u8) -> bool {
        self.t().k == K::Open(c)
    }

    fn want_open(&mut self, c: u8) -> Ok_<usize> {
        if self.open(c) {
            let end = self.t().pair as usize;
            self.i += 1;
            Ok(end)
        } else {
            self.fail()
        }
    }

    /// Everything up to `end` has to be read by now; goes past it.
    fn close(&mut self, end: usize) -> Ok_<()> {
        if self.i != end {
            let r = self.fail();
            self.i = (end + 1).min(self.toks.len() - 1);
            return r;
        }
        self.i = (end + 1).min(self.toks.len() - 1);
        Ok(())
    }

    fn word(&mut self) -> Ok_<Tok> {
        let t = self.t();
        if t.k == K::Raw || t.k == K::Word && !is_keyword(t.name) {
            self.i += 1;
            Ok(t)
        } else {
            self.fail()
        }
    }

    fn is_word(&self, n: usize) -> bool {
        let t = self.ahead(n);
        t.k == K::Raw || t.k == K::Word && !is_keyword(t.name)
    }

    fn ex(&mut self, e: E) -> Ix {
        self.r.exs.push(e);
        self.r.exs.len() as Ix - 1
    }

    fn ty(&mut self, t: T) -> Ix {
        if let T::Unknown = t {
            return 0;
        }
        self.r.tys.push(t);
        self.r.tys.len() as Ix - 1
    }

    fn pa(&mut self, p: Pa) -> Ix {
        self.r.pats.push(p);
        self.r.pats.len() as Ix - 1
    }

    fn refer(&mut self, t: Tok, kind: RefKind) -> Ix {
        if self.outside {
            return NO;
        }
        self.f.refs.push(Ref { target: Target::Nom(0, t.name), kind, pos: t.at, line: t.line, argc: None, from: self.from });
        self.f.refs.len() as Ix - 1
    }

    fn mention(&mut self, t: Tok, kind: RefKind) -> Mention {
        Mention { name: t.name, rf: self.refer(t, kind) }
    }

    /// The last name of a path is used this way.
    fn used(&mut self, path: Ix, kind: RefKind, argc: Option<usize>) {
        if let Some(s) = self.r.paths[path as usize].segs.last()
            && s.rf != NO
        {
            let r = &mut self.f.refs[s.rf as usize];
            r.kind = kind;
            r.argc = argc.map(|n| n.min(255) as u8);
        }
    }

    fn mark(&self) -> Mark {
        let (r, f) = (&self.r, &self.f);
        let all = [
            r.scopes.len(),
            r.items.len(),
            r.impls.len(),
            r.uses.len(),
            r.makers.len(),
            r.gens.len(),
            r.around.len(),
            r.paths.len(),
            r.args.len(),
            r.tys.len(),
            r.exs.len(),
            r.pats.len(),
            r.soup.len(),
            r.loose.len(),
            f.refs.len(),
            f.defs.len(),
            r.extra.len(),
            r.dim.len(),
        ];
        Mark(all, self.i, self.from, self.scope, self.around)
    }

    fn back(&mut self, m: Mark) {
        let (r, f, n) = (&mut self.r, &mut self.f, m.0);
        r.scopes.truncate(n[0]);
        r.items.truncate(n[1]);
        r.impls.truncate(n[2]);
        r.uses.truncate(n[3]);
        r.makers.truncate(n[4]);
        r.gens.truncate(n[5]);
        r.around.truncate(n[6]);
        r.paths.truncate(n[7]);
        r.args.truncate(n[8]);
        r.tys.truncate(n[9]);
        r.exs.truncate(n[10]);
        r.pats.truncate(n[11]);
        r.soup.truncate(n[12]);
        r.loose.truncate(n[13]);
        f.refs.truncate(n[14]);
        f.defs.truncate(n[15]);
        r.extra.truncate(n[16]);
        r.dim.truncate(n[17]);
        for s in &mut r.scopes {
            s.items.retain(|i| (*i as usize) < n[1]);
            s.uses.retain(|i| (*i as usize) < n[3]);
            s.makers.retain(|i| (*i as usize) < n[4]);
        }
        self.homeless.retain(|h| (h.2 as usize) < n[15]);
        (self.i, self.from, self.scope, self.around) = (m.1, m.2, m.3, m.4);
    }

    /// Reads with `f`, or leaves everything as it was.
    fn attempt<X>(&mut self, f: impl FnOnce(&mut Self) -> Ok_<X>) -> Option<X> {
        let (mark, was) = (self.mark(), self.trial);
        self.trial = true;
        let got = f(self);
        self.trial = was;
        match got {
            Ok(x) => Some(x),
            Err(()) => {
                self.back(mark);
                None
            }
        }
    }

    // ── attributes ──────────────────────────────────────────────────────────

    fn inner_attrs(&mut self) {
        while self.sign("#") && self.ahead(1).k == K::P(b'!') && self.ahead(2).k == K::Open(b'[') {
            let end = self.ahead(2).pair as usize;
            if matches!(self.say(self.ahead(3)), "no_std" | "no_implicit_prelude" | "no_core") {
                self.r.bare = true;
            }
            // `#![cfg(feature = "x")]`
            if self.say(self.ahead(3)) == "cfg" && self.ahead(4).k == K::Open(b'(') {
                let c = self.cond(self.i + 5);
                if !c.is_plain() {
                    let from = if self.scope == 0 { 0 } else { self.t().line };
                    self.r.dim.push((from, u32::MAX, c));
                }
            }
            self.i = (end + 1).min(self.toks.len() - 1);
        }
    }

    fn attrs(&mut self) -> Attrs {
        let mut a = Attrs { start: self.t().at, line: self.t().line, ..Default::default() };
        loop {
            if self.sign("#") && self.ahead(1).k == K::Open(b'[') {
                let end = self.ahead(1).pair as usize;
                self.i += 2;
                self.attr(&mut a, end);
                self.i = (end + 1).min(self.toks.len() - 1);
            } else if self.sign("#") && self.ahead(1).k == K::P(b'!') && self.ahead(2).k == K::Open(b'[') {
                self.inner_attrs();
            } else {
                return a;
            }
        }
    }

    fn attr(&mut self, a: &mut Attrs, end: usize) {
        if self.at(UNSAFE) {
            self.i += 2;
        }
        let from = self.i;
        let mut last = self.t();
        while self.i < end && (self.t().k == K::Word || self.t().k == K::Raw || self.sign(":")) {
            if !self.sign(":") {
                last = self.t();
            }
            self.i += 1;
        }
        let whole = &self.text[self.toks[from].at as usize..last.end as usize];
        let (first, word) = (whole.split("::").next().unwrap_or(""), self.say(last));
        match whole {
            "cfg" if self.open(b'(') => {
                let c = self.cond(self.i + 1);
                a.dim |= !c.is_plain();
                a.cond = Some(a.cond.take().unwrap_or(Cond::Yes).and(c));
            }
            "cfg_attr" if self.open(b'(') => {
                // What is after the condition may be there or not.
                let mut j = self.i + 1;
                while j < end && self.toks[j].k != K::P(b',') {
                    j = if let K::Open(_) = self.toks[j].k { self.toks[j].pair as usize + 1 } else { j + 1 };
                }
                while j < end.saturating_sub(1) {
                    self.i = j + 1;
                    let mut stop = self.i;
                    while stop < end - 1 && self.toks[stop].k != K::P(b',') {
                        stop = if let K::Open(_) = self.toks[stop].k { self.toks[stop].pair as usize + 1 } else { stop + 1 };
                    }
                    let mut b = Attrs::default();
                    if self.i < stop {
                        self.attr(&mut b, stop);
                    }
                    a.open |= b.open;
                    a.grown |= b.grown;
                    a.given.extend(b.given);
                    a.test |= b.test;
                    a.derives.extend(b.derives);
                    a.exported |= b.exported;
                    j = stop;
                }
            }
            "derive" => {
                let mut j = self.i + 1;
                while j < end {
                    let t = self.toks[j];
                    if t.k == K::Word && !matches!(self.toks[j + 1].k, K::P(b':')) {
                        a.derives.push(t.name);
                        a.grown |= !is_plain_derive(self.say(t));
                    }
                    j += 1;
                }
            }
            "path" if self.sign("=") && self.ahead(1).k == K::Str => {
                let s = self.say(self.ahead(1));
                a.path = Some(s.trim_start_matches('r').trim_matches(['#', '"']).into());
            }
            "macro_export" => a.exported = true,
            _ if word == "test" || word == "bench" || matches!(word, "rstest" | "test_case" | "quickcheck" | "test_log" | "proptest") => {
                a.test = true;
                a.open |= !matches!(whole, "test" | "bench" | "tokio::test" | "async_std::test" | "actix_rt::test" | "actix_web::test");
            }
            _ if is_plain_attr(first, whole) || word == "async_trait" => {}
            _ => {
                a.open = true;
                a.given.extend(self.words(self.i, end));
            }
        }
    }

    /// The condition that starts at `i`. Code for tests counts as there.
    fn cond(&self, i: usize) -> Cond {
        let t = self.toks[i];
        let word = self.say(t);
        let parts = || {
            let (mut out, mut j) = (vec![], i + 2);
            let end = self.toks[(i + 1).min(self.toks.len() - 1)].pair as usize;
            while j < end && j < self.toks.len() {
                out.push(self.cond(j));
                while j < end && self.toks[j].k != K::P(b',') {
                    j = if let K::Open(_) = self.toks[j].k { self.toks[j].pair as usize + 1 } else { j + 1 };
                }
                j += 1;
            }
            out
        };
        let next = self.toks.get(i + 1).map_or(K::End, |t| t.k);
        if next == K::Open(b'(') {
            return match word {
                "any" => Cond::Any(parts()),
                "all" => Cond::All(parts()),
                "not" => match parts().pop() {
                    // What is left out of tests is there all the same.
                    Some(Cond::Yes) if self.say(self.toks[i + 2]) == "test" => Cond::Yes,
                    Some(c) => Cond::Not(Box::new(c)),
                    None => Cond::Unknown,
                },
                _ => Cond::Unknown,
            };
        }
        let of = |yes: bool| if yes { Cond::Yes } else { Cond::No };
        if next == K::P(b'=') {
            let v = self.toks.get(i + 2).map_or("", |t| self.say(*t)).trim_matches('"');
            use std::env::consts::{ARCH, FAMILY, OS};
            return match word {
                "feature" => Cond::Feature(name(v)),
                "target_os" => of(v == OS),
                "target_family" => of(v == FAMILY),
                "target_arch" => of(v == ARCH),
                "target_vendor" => of(v == "apple" && OS == "macos" || v == "pc" && OS == "windows" || v == "unknown" && OS == "linux"),
                "target_pointer_width" => of(v.parse() == Ok(usize::BITS)),
                "target_endian" => of((v == "little") == cfg!(target_endian = "little")),
                "target_env" if OS == "macos" => of(v.is_empty()),
                "target_has_atomic" => of(true),
                "panic" => of(v == "unwind"),
                _ => Cond::Unknown,
            };
        }
        match word {
            "test" | "debug_assertions" | "true" | "panic" => Cond::Yes,
            "unix" => of(cfg!(unix)),
            "windows" => of(cfg!(windows)),
            "miri" | "loom" | "docsrs" | "doc" | "doctest" | "false" | "tokio_unstable" | "fuzzing" | "coverage" | "coverage_nightly" => {
                Cond::No
            }
            _ => Cond::Unknown,
        }
    }

    fn items(&mut self, end: Option<usize>) {
        let end = end.unwrap_or(self.toks.len() - 1);
        while self.i < end {
            let from = self.i;
            if self.eat_sign(";") {
                continue;
            }
            if self.item(Owner::None).is_err() {
                self.recover(from, end);
            }
        }
    }

    /// After something that did not parse: to what looks like the next item.
    fn recover(&mut self, from: usize, end: usize) {
        self.i = self.i.max(from + 1);
        // Into no bracket that began before.
        let mut j = from;
        while j < end {
            match self.toks[j].k {
                K::Open(c) => {
                    j = self.toks[j].pair as usize;
                    if c == b'{' {
                        j += 1;
                        break;
                    }
                }
                K::P(b';') => {
                    j += 1;
                    break;
                }
                _ => {}
            }
            j += 1;
        }
        self.i = j.max(from + 1).min(end);
    }

    fn vis(&mut self) -> Vis {
        if self.at(CRATE) && !self.sign_n(1, "::") {
            self.i += 1;
            return Vis::Crate;
        }
        if !self.eat(PUB) {
            return Vis::Own;
        }
        if self.open(b'(') {
            let (t, end) = (self.ahead(1), self.t().pair as usize);
            let v = match t.name {
                CRATE => Vis::Crate,
                SUPER => Vis::Super,
                SELF => Vis::Own,
                IN => Vis::Crate,
                // `struct A(pub (u8, u8));`
                _ => return Vis::All,
            };
            if t.name != IN && end != self.i + 2 {
                return Vis::All;
            }
            self.i = end + 1;
            return v;
        }
        Vis::All
    }

    /// Does an item start here, in a block?
    fn item_ahead(&self) -> bool {
        let t = self.t();
        if t.k != K::Word {
            return false;
        }
        let (n1, n2) = (self.ahead(1), self.ahead(2));
        let w = |t: Tok, n: Name| t.k == K::Word && t.name == n;
        match t.name {
            FN | STRUCT | ENUM | TRAIT | MOD | TYPE | IMPL | USE | PUB => true,
            STATIC => self.is_word(1) || w(n1, MUT),
            CONST => {
                (self.is_word(1) || w(n1, UNDERSCORE))
                    || [FN, UNSAFE, EXTERN, IMPL, TRAIT].iter().any(|x| w(n1, *x))
                    || w(n1, ASYNC) && w(n2, FN)
            }
            UNSAFE => [FN, IMPL, TRAIT, EXTERN, MOD].iter().any(|x| w(n1, *x)),
            ASYNC => w(n1, FN) || w(n1, UNSAFE) && w(n2, FN),
            EXTERN => w(n1, CRATE) || w(n1, FN) || n1.k == K::Str || n1.k == K::Open(b'{'),
            UNION => self.is_word(1) && matches!(n2.k, K::Open(b'{') | K::P(b'<')) || self.is_word(1) && w(n2, WHERE),
            AUTO => w(n1, TRAIT),
            MACRO_RULES => n1.k == K::P(b'!') && self.is_word(2),
            MACRO => self.is_word(1),
            _ => false,
        }
    }

    /// Room for something declared.
    fn add(&mut self, t: Tok, kind: Kind, a: &Attrs, vis: Vis, what: What, own: Owner) -> Ix {
        let def = self.def(t, kind, a.start, vis != Vis::Own);
        self.r.items.push(Item {
            name: t.name,
            def: Some(def),
            scope: self.scope,
            vis,
            gens: 0,
            around: self.around,
            line: t.line,
            owner: own,
            dim: a.dim,
            open: a.open,
            grown: a.grown,
            derives: a.derives.clone(),
            what,
        });
        let i = self.r.items.len() as Ix - 1;
        if own == Owner::None {
            self.r.scopes[self.scope as usize].given.extend(&a.given);
            self.r.scopes[self.scope as usize].items.push(i);
        }
        i
    }

    fn def(&mut self, t: Tok, kind: Kind, start: u32, exported: bool) -> DefIx {
        self.f.defs.push(Def {
            name: self.say(t).into(),
            kind,
            line: t.line,
            end_line: t.line,
            name_pos: t.at,
            start,
            end: t.end,
            body: None,
            owner: None,
            parent: self.from,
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
        self.f.defs.len() as u32 - 1
    }

    /// The definition ends with the token before this one.
    fn ends(&mut self, d: DefIx) {
        let t = self.toks[self.i.max(1) - 1];
        let d = &mut self.f.defs[d as usize];
        (d.end, d.end_line) =
            (t.end, if t.k == K::Str { t.line + self.text[t.at as usize..t.end as usize].matches('\n').count() as u32 } else { t.line });
    }

    fn body_at(&mut self, d: DefIx) {
        self.f.defs[d as usize].body = Some(self.t().at);
    }

    fn note_dim(&mut self, a: &Attrs) {
        if a.dim {
            let to = self.toks[self.i.max(1) - 1].line;
            self.r.dim.push((a.line, to, a.cond.clone().unwrap_or_default()));
        }
    }

    fn item(&mut self, own: Owner) -> Ok_<()> {
        let a = self.attrs();
        if let K::End | K::Close(_) = self.t().k {
            return Ok(());
        }
        let done = self.item_with(&a, own);
        self.note_dim(&a);
        done
    }

    fn item_with(&mut self, a: &Attrs, own: Owner) -> Ok_<()> {
        let vis = self.vis();
        // `pub impl(crate) trait X`: who may implement it.
        if vis != Vis::Own && self.at(IMPL) && self.ahead(1).k == K::Open(b'(') {
            self.i = self.ahead(1).pair as usize + 1;
        }
        if (self.at(DEFAULT) || self.at(name("final")) && self.at_n(1, FN)) && self.ahead(1).k == K::Word && self.ahead(1).k != K::P(b'!') {
            self.i += 1;
        }
        let t = self.t();
        if t.k != K::Word && t.k != K::Raw && !self.sign("::") {
            return self.fail();
        }
        match t.name {
            USE if t.k == K::Word => {
                self.i += 1;
                self.use_tree(vis, a)?;
                return self.want_sign(";");
            }
            MOD => return self.module(a, vis),
            STRUCT => return self.structure(a, vis, false),
            UNION if self.is_word(1) => return self.structure(a, vis, true),
            ENUM => return self.enumeration(a, vis),
            IMPL => return self.implementation(a),
            UNSAFE if self.at_n(1, IMPL) => {
                self.i += 1;
                return self.implementation(a);
            }
            TRAIT => return self.interface(a, vis),
            UNSAFE | AUTO | CONST if self.at_n(1, TRAIT) || self.at_n(2, TRAIT) && self.at_n(1, UNSAFE) => {
                while !self.at(TRAIT) {
                    self.i += 1;
                }
                return self.interface(a, vis);
            }
            UNSAFE if self.at_n(1, AUTO) => {
                self.i += 2;
                return self.interface(a, vis);
            }
            TYPE => return self.alias(a, vis, own),
            MACRO_RULES if self.ahead(1).k == K::P(b'!') && self.ahead(2).k != K::Open(b'{') => {
                self.i += 2;
                let name = self.word()?;
                return self.macro_def(a, name, if a.exported { Vis::All } else { Vis::Crate });
            }
            MACRO if self.is_word(1) => {
                self.i += 1;
                let name = self.word()?;
                if self.open(b'(') && self.toks[(self.t().pair as usize + 1).min(self.toks.len() - 1)].k == K::Open(b'{') {
                    self.i = self.t().pair as usize + 1;
                }
                return self.macro_def(a, name, vis);
            }
            EXTERN if self.at_n(1, CRATE) => {
                self.i += 2;
                let t = self.t();
                self.i += 1;
                let mut called = t;
                if self.eat(AS) {
                    called = self.t();
                    self.i += 1;
                }
                let i = self.add(called, Kind::Namespace, a, vis, What::Crate { name: t.name }, Owner::None);
                self.f.defs[self.r.items[i as usize].def.expect("just added") as usize].start = a.start;
                return self.want_sign(";");
            }
            EXTERN | UNSAFE
                if self.ahead(if t.name == UNSAFE { 1 } else { 0 }).name == EXTERN
                    && (self.ahead(1).k == K::Open(b'{') || self.ahead(2).k == K::Open(b'{') || self.ahead(3).k == K::Open(b'{')) =>
            {
                while !self.open(b'{') {
                    self.i += 1;
                }
                let end = self.want_open(b'{')?;
                while self.i < end {
                    self.item(Owner::None)?;
                }
                return self.close(end);
            }
            CONST | STATIC if !(t.name == CONST && [FN, UNSAFE, EXTERN, ASYNC].iter().any(|k| self.at_n(1, *k))) => {
                if self.at_n(1, FN) || self.at_n(1, IMPL) {
                    self.i += 1;
                    return self.item_with(a, own);
                }
                return self.constant(a, vis, own);
            }
            SAFE | UNSAFE if self.at_n(1, STATIC) => {
                self.i += 1;
                return self.constant(a, vis, own);
            }
            _ => {}
        }
        let mut j = 0;
        let mut is_async = false;
        while [CONST, ASYNC, UNSAFE, EXTERN, SAFE, GEN].iter().any(|k| self.at_n(j, *k)) || j > 0 && self.ahead(j).k == K::Str {
            is_async |= self.at_n(j, ASYNC);
            j += 1;
        }
        if self.at_n(j, FN) {
            self.i += j + 1;
            return self.function(a, vis, own, is_async);
        }
        if self.at_n(j, IMPL) {
            self.i += j;
            return self.implementation(a);
        }
        // `foo! { .. }`
        self.item_macro(a, own)
    }

    fn use_tree(&mut self, vis: Vis, a: &Attrs) -> Ok_<()> {
        let start = if self.eat_sign("::") { Start::Global } else { Start::Plain };
        let kind = if vis == Vis::Own { RefKind::Import } else { RefKind::Export };
        self.use_part(start, &mut vec![], vis, a, kind)
    }

    fn use_part(&mut self, start: Start, before: &mut Vec<Seg>, vis: Vis, a: &Attrs, kind: RefKind) -> Ok_<()> {
        let depth = before.len();
        let mut only_type = false;
        loop {
            if self.eat_sign("*") {
                let path = self.path_of(start, before);
                self.add_use(path, None, false, vis, a);
                break;
            }
            if self.open(b'{') {
                let end = self.want_open(b'{')?;
                while self.i < end {
                    // `{::a, b}` of the 2015 edition.
                    self.eat_sign("::");
                    self.use_part(start, before, vis, a, kind)?;
                    if self.i < end {
                        self.want_sign(",")?;
                    }
                }
                self.close(end)?;
                break;
            }
            let t = self.t();
            if t.k != K::Word && t.k != K::Raw || is_keyword(t.name) && ![CRATE, SELF, SUPER].contains(&t.name) && t.k == K::Word {
                if self.sign("$") {
                    // `$crate` in what a macro was given.
                    self.i += 2;
                    before.push(Seg { name: 0, rf: NO, args: NO });
                    self.eat_sign("::");
                    continue;
                }
                return self.fail();
            }
            self.i += 1;
            let is_self = t.name == SELF && t.k == K::Word;
            if is_self && !before.is_empty() {
                only_type = true;
            } else {
                let rf = if t.k == K::Word && is_keyword(t.name) { NO } else { self.refer(t, kind) };
                before.push(Seg { name: t.name, rf, args: NO });
            }
            if self.eat_sign("::") {
                continue;
            }
            let mut called = before.last().map(|s| s.name);
            if self.eat(AS) {
                called = Some(self.t().name);
                self.i += 1;
            }
            let path = self.path_of(start, before);
            self.add_use(path, called.or(Some(0)), only_type, vis, a);
            break;
        }
        before.truncate(depth);
        Ok(())
    }

    fn path_of(&mut self, start: Start, segs: &[Seg]) -> Ix {
        self.r.paths.push(Path { scope: self.scope, around: self.around, start, segs: segs.into() });
        self.r.paths.len() as Ix - 1
    }

    fn add_use(&mut self, path: Ix, name: Option<Name>, only_type: bool, vis: Vis, a: &Attrs) {
        self.r.uses.push(Use { scope: self.scope, path, name, only_type, vis, dim: a.dim });
        self.r.scopes[self.scope as usize].uses.push(self.r.uses.len() as Ix - 1);
    }

    fn new_scope(&mut self, module: bool) -> Ix {
        self.r.scopes.push(Scope { up: Some(self.scope), module, ..Default::default() });
        self.r.scopes.len() as Ix - 1
    }

    /// What `Self` and the parameters are from here on, till the old value is put back.
    fn enter(&mut self, gens: Ix, me: Me, inside: bool) -> Ix {
        let up = inside.then_some(self.around);
        self.r.around.push(Around { up, gens, me });
        std::mem::replace(&mut self.around, self.r.around.len() as Ix - 1)
    }

    fn module(&mut self, a: &Attrs, vis: Vis) -> Ok_<()> {
        self.i += 1;
        let t = self.word()?;
        let i = self.add(t, Kind::Namespace, a, vis, What::Mod { inner: None, path: a.path.clone() }, Owner::None);
        let d = self.r.items[i as usize].def.expect("just added");
        if self.eat_sign(";") {
            self.ends(d);
            return Ok(());
        }
        self.body_at(d);
        let end = self.want_open(b'{')?;
        let mut dirs = self.r.scopes[self.scope as usize].dirs.clone();
        dirs.push(a.path.clone().unwrap_or_else(|| self.say(t).into()));
        let s = self.new_scope(true);
        self.r.scopes[s as usize].dirs = dirs;
        let (was, from, around) = (self.scope, self.from.replace(d), std::mem::replace(&mut self.around, 0));
        self.scope = s;
        self.inner_attrs();
        self.items(Some(end));
        (self.scope, self.from, self.around) = (was, from, around);
        self.r.items[i as usize].what = What::Mod { inner: Some(s), path: None };
        let r = self.close(end);
        self.ends(d);
        r
    }

    /// `<'a, T: X, const N: usize>`
    fn params(&mut self) -> Ok_<Ix> {
        self.r.gens.push(Generics::default());
        let g = self.r.gens.len() as Ix - 1;
        if self.eat_sign("<") {
            while !self.sign(">") {
                self.attrs();
                if self.t().k == K::Life {
                    self.i += 1;
                    if self.eat_sign(":") {
                        self.bounds()?;
                    }
                } else if self.eat(CONST) {
                    let t = self.word()?;
                    self.want_sign(":")?;
                    self.typ()?;
                    let mut default = None;
                    if self.eat_sign("=") {
                        self.const_arg()?;
                        default = Some(self.ty(T::Unknown));
                    }
                    self.r.gens[g as usize].params.push(GParam { name: t.name, is_const: true, bounds: [].into(), default });
                } else {
                    let t = self.word()?;
                    // Its own bounds may name it.
                    self.r.gens[g as usize].params.push(GParam { name: t.name, is_const: false, bounds: [].into(), default: None });
                    let at = self.r.gens[g as usize].params.len() - 1;
                    let was = self.enter(g, Me::None, true);
                    let bounds = if self.eat_sign(":") { self.bounds() } else { Ok(vec![]) };
                    let default = if bounds.is_ok() && self.eat_sign("=") { self.typ().map(Some) } else { Ok(None) };
                    self.around = was;
                    let p = &mut self.r.gens[g as usize].params[at];
                    (p.bounds, p.default) = (bounds?.into(), default?);
                }
                if !self.eat_sign(",") {
                    break;
                }
            }
            self.want_sign(">")?;
        }
        Ok(g)
    }

    fn wheres(&mut self, g: Ix) -> Ok_<()> {
        if !self.eat(WHERE) {
            return Ok(());
        }
        loop {
            if self.t().k == K::Life {
                self.i += 1;
                self.want_sign(":")?;
                self.bounds()?;
            } else if matches!(self.t().k, K::Open(b'{') | K::End) || self.sign(";") || self.sign("=") {
                break;
            } else {
                self.for_lives()?;
                let t = self.typ()?;
                self.want_sign(":")?;
                let b = self.bounds()?;
                self.r.gens[g as usize].wheres.push((t, b.into()));
            }
            if !self.eat_sign(",") {
                break;
            }
        }
        Ok(())
    }

    /// `for<'a>`
    fn for_lives(&mut self) -> Ok_<()> {
        if self.at(FOR) && self.ahead(1).k == K::P(b'<') {
            self.i += 1;
            self.params()?;
        }
        Ok(())
    }

    fn bounds(&mut self) -> Ok_<Vec<Bound>> {
        let mut out = vec![];
        loop {
            match self.t().k {
                K::Life => self.i += 1,
                K::Open(b'(') => {
                    let end = self.want_open(b'(')?;
                    out.extend(self.bounds()?);
                    self.close(end)?;
                }
                K::Word | K::Raw | K::P(b'?' | b':' | b'~' | b'<' | b'$') | K::Open(b'[') => {
                    let mut maybe = false;
                    // `use<'a, T>`, `[const] Trait`, `~const Trait`, `const Trait`, `async Fn()`
                    if self.at(USE) {
                        self.i += 1;
                        self.angles()?;
                    } else {
                        if self.open(b'[') {
                            self.i = self.t().pair as usize + 1;
                        }
                        maybe |= self.eat_sign("?");
                        self.eat_sign("~");
                        self.eat(CONST);
                        self.eat(ASYNC);
                        self.for_lives()?;
                        if self.open(b'[') {
                            self.i = self.t().pair as usize + 1;
                        }
                        maybe |= self.eat_sign("?");
                        if self.open(b'(') {
                            continue;
                        }
                        let path = self.path(Way::Type)?;
                        out.push(Bound { path, maybe });
                    }
                }
                _ => break,
            }
            if !self.sign("+") || self.sign("+=") {
                break;
            }
            self.i += 1;
        }
        Ok(out)
    }

    fn structure(&mut self, a: &Attrs, vis: Vis, union: bool) -> Ok_<()> {
        self.i += 1;
        let t = self.word()?;
        let none = Fields { form: Form::Unit, list: vec![] };
        let i = self.add(t, Kind::Class, a, vis, What::Struct(none), Owner::None);
        let d = self.r.items[i as usize].def.expect("just added");
        let from = self.from.replace(d);
        let g = self.params()?;
        let was = self.enter(g, Me::Item(i), false);
        self.wheres(g)?;
        self.body_at(d);
        let fields = self.fields(d)?;
        if fields.form == Form::Tuple {
            self.wheres(g)?;
        }
        if fields.form != Form::Named {
            self.want_sign(";")?;
        }
        (self.around, self.from) = (was, from);
        self.ends(d);
        let it = &mut self.r.items[i as usize];
        (it.gens, it.what) = (g, if union { What::Union(fields) } else { What::Struct(fields) });
        Ok(())
    }

    /// `{ a: A }`, `(A, B)` or nothing.
    fn fields(&mut self, owner: DefIx) -> Ok_<Fields> {
        let mut list = vec![];
        if self.open(b'{') {
            let end = self.want_open(b'{')?;
            while self.i < end {
                let a = self.attrs();
                let vis = self.vis();
                let t = self.word()?;
                self.want_sign(":")?;
                let def = self.def(t, Kind::Property, a.start, vis != Vis::Own);
                self.f.defs[def as usize].owner = Some(owner);
                self.f.defs[def as usize].parent = Some(owner);
                let from = self.from.replace(def);
                let ty = self.typ()?;
                if self.eat_sign("=") {
                    let e = self.expr()?;
                    self.keep(e);
                }
                self.from = from;
                self.ends(def);
                self.note_dim(&a);
                list.push(Field { name: t.name, ty, vis, def: Some(def), dim: a.dim });
                if !self.eat_sign(",") {
                    break;
                }
            }
            self.close(end)?;
            return Ok(Fields { form: Form::Named, list });
        }
        if self.open(b'(') {
            let end = self.want_open(b'(')?;
            while self.i < end {
                let a = self.attrs();
                let vis = self.vis();
                let ty = self.typ()?;
                if self.eat_sign("=") {
                    let e = self.expr()?;
                    self.keep(e);
                }
                list.push(Field { name: name(&list.len().to_string()), ty, vis, def: None, dim: a.dim });
                if !self.eat_sign(",") {
                    break;
                }
            }
            self.close(end)?;
            return Ok(Fields { form: Form::Tuple, list });
        }
        Ok(Fields { form: Form::Unit, list })
    }

    fn enumeration(&mut self, a: &Attrs, vis: Vis) -> Ok_<()> {
        self.i += 1;
        let t = self.word()?;
        let i = self.add(t, Kind::Enum, a, vis, What::Enum(vec![]), Owner::None);
        let d = self.r.items[i as usize].def.expect("just added");
        let from = self.from.replace(d);
        let g = self.params()?;
        let was = self.enter(g, Me::Item(i), false);
        self.wheres(g)?;
        self.body_at(d);
        let end = self.want_open(b'{')?;
        let mut all = vec![];
        while self.i < end {
            let a = self.attrs();
            self.vis();
            if self.ahead(1).k == K::P(b'!') {
                // A macro among the variants.
                self.i += 2;
                self.i = self.t().pair as usize + 1;
                self.r.items[i as usize].open = true;
                self.eat_sign(",");
                continue;
            }
            let t = self.word()?;
            let def = self.def(t, Kind::Property, a.start, true);
            self.f.defs[def as usize].owner = Some(d);
            self.from = Some(def);
            let fields = self.fields(def)?;
            if self.eat_sign("=") {
                let e = self.expr()?;
                self.keep(e);
            }
            self.from = Some(d);
            self.ends(def);
            self.note_dim(&a);
            all.push(Variant { name: t.name, def: Some(def), fields, dim: a.dim });
            if !self.eat_sign(",") {
                break;
            }
        }
        self.close(end)?;
        (self.around, self.from) = (was, from);
        self.ends(d);
        let it = &mut self.r.items[i as usize];
        (it.gens, it.what) = (g, What::Enum(all));
        Ok(())
    }

    fn interface(&mut self, a: &Attrs, vis: Vis) -> Ok_<()> {
        self.i += 1;
        let t = self.word()?;
        let i = self.add(t, Kind::Interface, a, vis, What::Trait { supers: [].into(), items: vec![] }, Owner::None);
        let d = self.r.items[i as usize].def.expect("just added");
        let from = self.from.replace(d);
        let g = self.params()?;
        let was = self.enter(g, Me::Item(i), false);
        let mut supers = if self.eat_sign(":") { self.bounds()? } else { vec![] };
        if self.eat_sign("=") {
            // `trait A = B + C;`
            supers.extend(self.bounds()?);
            self.wheres(g)?;
            self.want_sign(";")?;
        } else {
            self.wheres(g)?;
            self.body_at(d);
            let end = self.want_open(b'{')?;
            self.inner_attrs();
            let first = self.r.items.len();
            while self.i < end {
                let at = self.i;
                if self.item(Owner::Trait(i)).is_err() {
                    self.recover(at, end);
                }
            }
            self.close(end)?;
            let mine = |(n, it): (usize, &Item)| (it.owner == Owner::Trait(i)).then_some((first + n) as Ix);
            let items: Vec<Ix> = self.r.items[first..].iter().enumerate().filter_map(mine).collect();
            for x in &items {
                if let Some(x) = self.r.items[*x as usize].def {
                    self.f.defs[x as usize].owner = Some(d);
                    self.f.defs[x as usize].parent = Some(d);
                }
            }
            self.r.items[i as usize].what = What::Trait { supers: [].into(), items };
        }
        (self.around, self.from) = (was, from);
        self.ends(d);
        let it = &mut self.r.items[i as usize];
        it.gens = g;
        if let What::Trait { supers: s, .. } = &mut it.what {
            *s = supers.into();
        }
        Ok(())
    }

    fn implementation(&mut self, a: &Attrs) -> Ok_<()> {
        let line = self.t().line;
        self.i += 1;
        // `impl <T as X>::Y {` does not exist; `impl<` always starts parameters.
        let g = self.params()?;
        let me = self.r.impls.len() as Ix;
        self.r.scopes[self.scope as usize].given.extend(&a.given);
        self.r.impls.push(Impl {
            scope: self.scope,
            gens: g,
            around: 0,
            of: None,
            not: false,
            ty: 0,
            items: vec![],
            dim: a.dim,
            open: a.open,
            line,
            makers: vec![],
        });
        let was = self.enter(g, Me::Impl(me), false);
        self.eat(CONST);
        let not = self.eat_sign("!");
        let start = self.t();
        let mut ty = self.typ()?;
        let mut of = None;
        let mut target = start;
        if self.eat(FOR) {
            of = match self.r.tys[ty as usize] {
                T::Path(p) => Some(p),
                _ => return self.fail(),
            };
            target = self.t();
            ty = self.typ()?;
        }
        self.wheres(g)?;
        let named = match &self.r.tys[ty as usize] {
            T::Path(p) => self.r.paths[*p as usize].segs.last().map(|s| s.name),
            _ => None,
        };
        let end = self.want_open(b'{')?;
        self.inner_attrs();
        let first = self.r.items.len();
        while self.i < end {
            let at = self.i;
            if self.item(Owner::Impl(me)).is_err() {
                self.recover(at, end);
            }
        }
        self.close(end)?;
        let last = self.toks[self.i - 1];
        let mine = |(n, it): (usize, &Item)| (it.owner == Owner::Impl(me)).then_some((first + n) as Ix);
        let items: Vec<Ix> = self.r.items[first..].iter().enumerate().filter_map(mine).collect();
        let shown: Str = match named {
            // The word it is named by, not all of its path.
            Some(n) => {
                let from = self.toks.partition_point(|t| t.at < target.at);
                let w = self.toks[from..].iter().find(|t| t.name == n && t.k != K::Life);
                w.map_or("", |t| self.say(*t)).into()
            }
            None => self.text[target.at as usize..self.toks[self.i - 1].at.min(target.end) as usize].into(),
        };
        for x in &items {
            if let Some(d) = self.r.items[*x as usize].def {
                self.homeless.push((named.unwrap_or(0), shown.clone(), d, a.start, last.end, last.line));
            }
        }
        let i = &mut self.r.impls[me as usize];
        (i.around, i.of, i.not, i.ty, i.items) = (self.around, of, not, ty, items);
        self.around = was;
        Ok(())
    }

    /// Gives the methods of each `impl` their type, or something that stands for it.
    fn settle(&mut self) {
        let all = std::mem::take(&mut self.homeless);
        let mut home: Vec<(Name, DefIx)> = vec![];
        for (i, d) in self.f.defs.iter().enumerate() {
            if matches!(d.kind, Kind::Class | Kind::Enum | Kind::Interface) {
                home.push((name(&d.name), i as u32));
            }
        }
        for (n, shown, d, start, end, last) in all {
            let line = self.f.defs[d as usize].line;
            let owner = match home.iter().find(|h| h.0 == n && n != 0) {
                Some(h) => h.1,
                None => {
                    self.f.defs.push(Def {
                        name: shown.clone(),
                        kind: Kind::Class,
                        line,
                        end_line: last,
                        name_pos: start,
                        start,
                        end,
                        body: Some(start),
                        owner: None,
                        parent: None,
                        ..self.f.defs[d as usize].clone()
                    });
                    let i = self.f.defs.len() as u32 - 1;
                    self.f.parts.push((n, i));
                    let n = if n == 0 { name(&shown) } else { n };
                    home.push((n, i));
                    i
                }
            };
            let d = &mut self.f.defs[d as usize];
            d.owner = Some(owner);
            if d.kind != Kind::Test {
                d.parent = Some(owner);
            }
        }
    }

    fn alias(&mut self, a: &Attrs, vis: Vis, own: Owner) -> Ok_<()> {
        self.i += 1;
        let t = self.word()?;
        let i = self.add(t, Kind::Type, a, vis, What::Alias { ty: None, bounds: [].into() }, own);
        let d = self.r.items[i as usize].def.expect("just added");
        let from = self.from.replace(d);
        let g = self.params()?;
        let was = self.enter(g, Me::None, own != Owner::None);
        let bounds = if self.eat_sign(":") { self.bounds()? } else { vec![] };
        self.wheres(g)?;
        let ty = if self.eat_sign("=") { Some(self.typ()?) } else { None };
        self.wheres(g)?;
        (self.around, self.from) = (was, from);
        self.want_sign(";")?;
        self.ends(d);
        let it = &mut self.r.items[i as usize];
        (it.gens, it.what) = (g, What::Alias { ty, bounds: bounds.into() });
        Ok(())
    }

    fn constant(&mut self, a: &Attrs, vis: Vis, own: Owner) -> Ok_<()> {
        let is_static = self.at(STATIC);
        self.i += 1;
        self.eat(MUT);
        let t = self.t();
        if !self.eat(UNDERSCORE) {
            self.word()?;
        }
        let i = self.add(t, Kind::Variable, a, vis, What::Const { ty: 0, ex: None, is_static }, own);
        let d = self.r.items[i as usize].def.expect("just added");
        let from = self.from.replace(d);
        let g = self.params()?;
        let ty = if self.eat_sign(":") { self.typ()? } else { 0 };
        let mut ex = None;
        if self.eat_sign("=") {
            if own == Owner::None {
                self.body_at(d);
            }
            if self.outside {
                self.skip_to_semi();
            } else {
                ex = Some(self.expr()?);
            }
        }
        self.wheres(g)?;
        self.want_sign(";")?;
        self.from = from;
        self.ends(d);
        let it = &mut self.r.items[i as usize];
        (it.gens, it.what) = (g, What::Const { ty, ex, is_static });
        Ok(())
    }

    fn skip_to_semi(&mut self) {
        while !self.sign(";") && self.t().k != K::End && !matches!(self.t().k, K::Close(_)) {
            self.i = if let K::Open(_) = self.t().k { self.t().pair as usize + 1 } else { self.i + 1 };
            self.i = self.i.min(self.toks.len() - 1);
        }
    }

    /// Do all forms of a macro, from here to `end`, take values only?
    /// Whether it is, and whether it takes names too.
    fn is_plain_macro(&self, mut i: usize, end: usize) -> (bool, bool) {
        let (mut forms, mut idents) = (0, false);
        while i < end {
            let K::Open(_) = self.toks[i].k else { return (false, false) };
            let close = self.toks[i].pair as usize;
            let mut j = i + 1;
            while j < close {
                match self.toks[j].k {
                    // `$x:expr`, `$(`
                    K::P(b'$') if matches!(self.toks[j + 1].k, K::Open(_)) => j += 2,
                    K::P(b'$') if j + 3 < close + 1 && self.toks[j + 2].k == K::P(b':') => {
                        match self.say(self.toks[j + 3]) {
                            "expr" | "expr_2021" | "literal" | "block" => {}
                            "ident" | "ty" | "path" => idents = true,
                            _ => return (false, false),
                        }
                        j += 4
                    }
                    K::P(b',' | b';' | b'?' | b'*' | b'+') | K::Close(_) => j += 1,
                    _ => return (false, false),
                }
            }
            forms += 1;
            i = close + 3;
            if i >= end || !matches!(self.toks[i].k, K::Open(_)) {
                return (false, false);
            }
            i = self.toks[i].pair as usize + 1;
            if i < end && self.toks[i].k == K::P(b';') {
                i += 1;
            }
        }
        (forms > 0, idents)
    }

    fn macro_def(&mut self, a: &Attrs, t: Tok, vis: Vis) -> Ok_<()> {
        let K::Open(c) = self.t().k else { return self.fail() };
        let end = self.t().pair as usize;
        let mut words = self.loud(self.i, end);
        // `[<foo_ $x>]`
        self.r.pastes |= self.toks[self.i..end.min(self.toks.len())].windows(2).any(|w| w[0].k == K::Open(b'[') && w[1].k == K::P(b'<'))
            && words.iter().any(|w| matches!(*w, n if n == name("paste") || n == name("paste_item")));
        words.sort_unstable();
        words.dedup();
        let calls = self.toks[self.i..end.min(self.toks.len())].windows(3);
        let calls = calls.filter(|w| w[0].name != 0 && w[1].k == K::P(b'!') && matches!(w[2].k, K::Open(_))).map(|w| w[0].name).collect();
        let (plain, idents) = self.is_plain_macro(self.i + 1, end);
        let all = &self.toks[self.i..end.min(self.toks.len())];
        let globs =
            words.contains(&name("use")) && all.windows(3).any(|w| (w[0].k, w[1].k, w[2].k) == (K::P(b':'), K::P(b'*'), K::P(b';')));
        let i = self.add(t, Kind::Function, a, vis, What::Macro { words, calls, exported: a.exported, plain, idents, globs }, Owner::None);
        let d = self.r.items[i as usize].def.expect("just added");
        self.body_at(d);
        // Its words are used, though what for depends on who calls it.
        if !self.outside {
            let from = self.from.replace(d);
            for j in self.i..end.min(self.toks.len()) {
                let t = self.toks[j];
                let hole = j > 0 && self.toks[j - 1].k == K::P(b'$');
                if t.k == K::Word && !is_keyword(t.name) && !hole {
                    let r = self.refer(t, RefKind::Use);
                    self.r.soup.push(r);
                }
            }
            self.from = from;
        }
        self.i = (end + 1).min(self.toks.len() - 1);
        if c != b'{' {
            self.eat_sign(";");
        }
        self.ends(d);
        Ok(())
    }

    fn function(&mut self, a: &Attrs, vis: Vis, own: Owner, is_async: bool) -> Ok_<()> {
        let t = self.word()?;
        let test = a.test && own == Owner::None;
        let kind = if test {
            Kind::Test
        } else if own == Owner::None {
            Kind::Function
        } else {
            Kind::Method
        };
        let empty = Fun { take: Take::Not, params: vec![], ret: None, body: None, has_body: false, is_async, rest: false, ref_: NO };
        let i = self.add(t, kind, a, vis, What::Fn(Box::new(empty.clone())), own);
        let d = self.r.items[i as usize].def.expect("just added");
        let from = self.from.replace(d);
        let mut f = empty;
        if own != Owner::None {
            f.ref_ = self.refer(t, RefKind::Key);
            // It is no use of what it declares.
            if f.ref_ != NO {
                self.f.refs[f.ref_ as usize].from = from;
            }
        }
        let g = self.params()?;
        let was = self.enter(g, Me::None, own != Owner::None);
        self.r.items[i as usize].around = self.around;
        let r = self.function_rest(g, d, &mut f);
        (self.around, self.from) = (was, from);
        self.ends(d);
        let it = &mut self.r.items[i as usize];
        (it.gens, it.what) = (g, What::Fn(Box::new(f)));
        r
    }

    fn function_rest(&mut self, g: Ix, d: DefIx, f: &mut Fun) -> Ok_<()> {
        // Where the parameters are looked up from.
        let end = self.want_open(b'(')?;
        let mut first = true;
        while self.i < end {
            let a = self.attrs();
            f.rest |= a.dim || a.cond.is_some();
            if first && self.takes_self(f)? {
                first = false;
                if !self.eat_sign(",") {
                    break;
                }
                continue;
            }
            first = false;
            if self.eat_sign("...") {
                f.rest = true;
                self.eat_sign(",");
                break;
            }
            // `fn f(u8)` in a trait of the 2015 edition.
            let named = self.attempt(|p| {
                let pat = p.pattern()?;
                if !p.colon() {
                    return Err(());
                }
                Ok(pat)
            });
            let pat = match named {
                Some(p) => {
                    self.i += 1;
                    p
                }
                None if f.has_body || !self.pattern_ahead() => self.pa(Pa::Wild),
                None => 0,
            };
            if self.eat_sign("...") {
                f.rest = true;
                self.eat_sign(",");
                break;
            }
            let ty = self.typ()?;
            f.params.push((pat, ty));
            if !self.eat_sign(",") {
                break;
            }
        }
        self.close(end)?;
        if self.eat_sign("->") {
            f.ret = Some(self.typ()?);
        }
        self.wheres(g)?;
        if self.eat_sign(";") {
            return Ok(());
        }
        self.body_at(d);
        f.has_body = true;
        if self.outside {
            let end = self.want_open(b'{')?;
            self.i = (end + 1).min(self.toks.len() - 1);
            return Ok(());
        }
        f.body = Some(self.block(BlockKind::Plain)?);
        Ok(())
    }

    fn pattern_ahead(&self) -> bool {
        false
    }

    fn takes_self(&mut self, f: &mut Fun) -> Ok_<bool> {
        let mut j = 0;
        let mut by = Take::Own;
        if self.ahead(j).k == K::P(b'&') {
            j += 1;
            by = Take::Ref;
            if self.ahead(j).k == K::Life {
                j += 1;
            }
        }
        if self.at_n(j, MUT) {
            j += 1;
            if by == Take::Ref {
                by = Take::Mut;
            }
        }
        // `&pin mut self`
        if !self.at_n(j, SELF) || self.sign_n(j + 1, "::") {
            return Ok(false);
        }
        self.i += j + 1;
        f.take = by;
        if self.eat_sign(":") {
            let ty = self.typ()?;
            f.take = Take::Typed;
            let pat = self.pa(Pa::Bind(SELF, NO, false, None));
            f.params.push((pat, ty));
        }
        Ok(true)
    }

    fn item_macro(&mut self, a: &Attrs, own: Owner) -> Ok_<()> {
        let path = self.path(Way::Plain)?;
        self.want_sign("!")?;
        self.used(path, RefKind::Call, None);
        let last = self.r.paths[path as usize].segs.last().map_or(0, |s| s.name);
        let K::Open(c) = self.t().k else { return self.fail() };
        let end = self.t().pair as usize;
        let start = self.i;
        let mut listed = false;
        let known = match last {
            n if n == name("thread_local") || n == name("lazy_static") => self.attempt(|p| p.statics(a, end)).is_some(),
            n if n == name("bitflags") => self.attempt(|p| p.bitflags(a, end)).is_some(),
            // `cfg_if! { if #[cfg(unix)] { mod a; } else { mod b; } }`
            n if n == name("cfg_if") => self.attempt(|p| p.either(own, end)).is_some(),
            _ => {
                // `cfg_net! { mod tcp; }`: if it reads as items, most likely they are, with something done to them.
                if c == b'{' && !matches!(own, Owner::Trait(_)) {
                    listed = self.attempt(|p| p.handed_on(own, end)).is_some();
                }
                false
            }
        };
        if !known {
            self.i = start;
            let all = |p: &Self, from: usize, to: usize| -> Vec<Name> {
                p.toks[from..to.min(p.toks.len())].iter().filter(|t| t.name != 0).map(|t| t.name).collect()
            };
            // `check!(name, |a: A| { .. });`: what is done in there declares nothing out here.
            let block =
                (start..end.min(self.toks.len())).find(|i| self.toks[*i].k == K::P(b'|') || self.toks[*i].k == K::Open(b'{') && *i > start);
            let calls = if listed {
                None
            } else {
                block.and_then(|b| {
                    Some((
                        b,
                        self.attempt(|p| {
                            p.i = start + 1;
                            let all = p.macro_args(end, None)?;
                            all.iter().any(|e| matches!(p.r.exs[*e as usize], E::Closure(..) | E::Block(..))).then_some(all).ok_or(())
                        })?,
                    ))
                })
            };
            self.i = start;
            let words: Vec<Name> = match &calls {
                Some((b, _)) => all(self, start, *b),
                None if listed => self.loud(start, end),
                None => all(self, start, end),
            };
            if let Some((_, all)) = calls {
                listed = true;
                self.r.dim.push((self.toks[start].line, self.toks[end.min(self.toks.len() - 1)].line, Cond::Macro(last)));
                let e = self.ex(E::Soft(all.into(), path, [].into(), false));
                self.r.extra.push((e, self.scope, self.around));
            }
            self.r.makers.push(Maker { path, words });
            let m = self.r.makers.len() as Ix - 1;
            match own {
                Owner::Impl(i) => self.r.impls[i as usize].makers.push(m),
                Owner::Trait(i) => self.r.items[i as usize].open = true,
                Owner::None => self.r.scopes[self.scope as usize].makers.push(m),
            }
            if !listed {
                self.words_in(start + 1, end);
            }
        } else {
            self.r.loose.push(path);
        }
        self.i = (end + 1).min(self.toks.len() - 1);
        if c != b'{' {
            self.eat_sign(";");
        }
        Ok(())
    }

    /// The words between two tokens that may be what is declared there, and not only mentioned: no `B` of `a: &B`.
    fn loud(&self, from: usize, end: usize) -> Vec<Name> {
        let all = &self.toks[from..end.min(self.toks.len())];
        let mut out = vec![];
        // `use a::B;`, or what is given to another macro.
        let mut until = 0;
        for (i, t) in all.iter().enumerate().filter(|(_, t)| t.name != 0) {
            let next = |n: usize| all.get(i + n).map(|t| t.k);
            if t.name == name("use") {
                until = i + all[i..].iter().position(|t| t.k == K::P(b';')).unwrap_or(all.len());
            }
            let call = next(1) == Some(K::P(b'!'));
            if call && let Some(open) = all.get(i + 2).filter(|t| matches!(t.k, K::Open(_))) {
                until = until.max((open.pair as usize).saturating_sub(from));
            }
            let (one, two) = (i.checked_sub(1).map(|i| all[i].k), i.checked_sub(2).map(|i| all[i].k));
            let part = match one {
                Some(K::P(b'.' | b'&' | b':' | b'<' | b'+' | b'?')) | Some(K::Life) => true,
                Some(K::P(b'>')) => two == Some(K::P(b'-')),
                Some(K::Word) => [name("dyn"), name("mut"), name("in"), name("as")].contains(&all[i - 1].name),
                _ => false,
            };
            if i < until || call || !part {
                out.push(t.name);
            }
        }
        out
    }

    fn words(&self, from: usize, end: usize) -> Box<[Name]> {
        self.toks[from..end.min(self.toks.len())].iter().filter(|t| t.k == K::Word && !is_keyword(t.name)).map(|t| t.name).collect()
    }

    /// Notes the words between two tokens as possible uses.
    fn words_in(&mut self, from: usize, end: usize) {
        if self.outside {
            return;
        }
        for j in from..end.min(self.toks.len()) {
            let t = self.toks[j];
            if t.k == K::Word && !is_keyword(t.name) || t.k == K::Raw {
                let r = self.refer(t, RefKind::Use);
                self.r.soup.push(r);
            }
        }
    }

    /// `static A: T = x;` and `static ref A: T = x;`, whose type is another.
    fn statics(&mut self, a: &Attrs, end: usize) -> Ok_<()> {
        self.i += 1;
        while self.i < end {
            let mut b = self.attrs();
            b.dim |= a.dim;
            b.cond = b.cond.or(a.cond.clone());
            let vis = self.vis();
            if !self.eat(STATIC) {
                return Err(());
            }
            self.eat(REF);
            let t = self.word()?;
            let i = self.add(t, Kind::Variable, &b, vis, What::Const { ty: 0, ex: None, is_static: true }, Owner::None);
            let d = self.r.items[i as usize].def.expect("just added");
            let from = self.from.replace(d);
            self.want_sign(":")?;
            self.typ()?;
            self.want_sign("=")?;
            self.body_at(d);
            let e = if self.at(CONST) && self.ahead(1).k == K::Open(b'{') {
                self.i += 1;
                self.block(BlockKind::Plain)?
            } else {
                self.expr()?
            };
            self.from = from;
            self.ends(d);
            if let What::Const { ex, .. } = &mut self.r.items[i as usize].what {
                *ex = Some(e);
            }
            if !self.eat_sign(";") {
                break;
            }
        }
        if self.i == end { Ok(()) } else { Err(()) }
    }

    /// Of `bitflags!`: the struct. What it has besides the constants comes from the macro.
    fn bitflags(&mut self, a: &Attrs, end: usize) -> Ok_<()> {
        self.i += 1;
        while self.i < end {
            let mut b = self.attrs();
            b.open = true;
            b.dim |= a.dim;
            b.cond = b.cond.or(a.cond.clone());
            let vis = self.vis();
            if self.at(IMPL) {
                return Err(());
            }
            if !self.eat(STRUCT) {
                return Err(());
            }
            let t = self.word()?;
            let i = self.add(t, Kind::Class, &b, vis, What::Struct(Fields { form: Form::Named, list: vec![] }), Owner::None);
            let d = self.r.items[i as usize].def.expect("just added");
            self.want_sign(":")?;
            self.typ()?;
            self.body_at(d);
            let close = self.want_open(b'{')?;
            let me = self.r.impls.len() as Ix;
            let seg = Seg { name: t.name, rf: NO, args: NO };
            let path = self.path_of(Start::Plain, &[seg]);
            let ty = self.ty(T::Path(path));
            let around = self.enter(0, Me::Impl(me), false);
            self.r.impls.push(Impl {
                scope: self.scope,
                gens: 0,
                around: self.around,
                of: None,
                not: false,
                ty,
                items: vec![],
                dim: b.dim,
                open: true,
                line: t.line,
                makers: vec![],
            });
            let from = self.from.replace(d);
            while self.i < close {
                let c = self.attrs();
                if !self.eat(CONST) {
                    return Err(());
                }
                let n = self.t();
                self.i += 1;
                if n.name != UNDERSCORE {
                    let k = self.add(n, Kind::Property, &c, Vis::All, What::Const { ty, ex: None, is_static: false }, Owner::Impl(me));
                    let kd = self.r.items[k as usize].def.expect("just added");
                    (self.f.defs[kd as usize].owner, self.f.defs[kd as usize].parent) = (Some(d), Some(d));
                    self.r.impls[me as usize].items.push(k);
                }
                self.want_sign("=")?;
                let e = self.expr()?;
                self.keep(e);
                if !self.eat_sign(";") {
                    break;
                }
            }
            self.from = from;
            self.around = around;
            self.close(close)?;
            self.ends(d);
        }
        if self.i == end { Ok(()) } else { Err(()) }
    }

    /// Items given to a macro nobody here knows.
    fn handed_on(&mut self, own: Owner, end: usize) -> Ok_<()> {
        let first = self.t().line;
        self.i += 1;
        let (n, u, m) = (self.r.items.len(), self.r.uses.len(), self.r.impls.len());
        while self.i < end {
            self.item(own)?;
        }
        if self.r.items.len() + self.r.uses.len() + self.r.impls.len() == n + u + m {
            return Err(());
        }
        self.r.items[n..].iter_mut().for_each(|i| (i.dim, i.open) = (true, true));
        self.r.uses[u..].iter_mut().for_each(|i| i.dim = true);
        self.r.impls[m..].iter_mut().for_each(|i| (i.dim, i.open) = (true, true));
        self.r.dim.push((first, self.toks[end].line, Cond::Unknown));
        Ok(())
    }

    /// Both sides of `cfg_if!`, each only for some builds.
    fn either(&mut self, own: Owner, end: usize) -> Ok_<()> {
        self.i += 1;
        // That none of those before did.
        let mut left = Cond::Yes;
        let mut now;
        while self.i < end {
            let first = self.t().line;
            if self.eat(IF) {
                if !self.sign("#") || self.i + 5 >= self.toks.len() {
                    return Err(());
                }
                // `#`, `[`, `cfg`, `(`
                now = self.cond(self.i + 4);
                self.i = self.ahead(1).pair as usize + 1;
            } else if !self.eat(ELSE) {
                return Err(());
            } else if self.at(IF) {
                continue;
            } else {
                now = Cond::Yes;
            }
            let close = self.want_open(b'{')?;
            let (n, u, m) = (self.r.items.len(), self.r.uses.len(), self.r.impls.len());
            while self.i < close {
                self.item(own)?;
            }
            self.close(close)?;
            let c = left.clone().and(now.clone());
            left = left.and(Cond::Not(Box::new(now.clone())));
            if !c.is_plain() {
                self.r.items[n..].iter_mut().for_each(|i| i.dim = true);
                self.r.uses[u..].iter_mut().for_each(|i| i.dim = true);
                self.r.impls[m..].iter_mut().for_each(|i| i.dim = true);
                self.r.dim.push((first, self.toks[self.i - 1].line, c));
            }
        }
        Ok(())
    }

    /// An expression that stands where no function is: how long an array is.
    fn keep(&mut self, e: Ix) {
        if !matches!(self.r.exs[e as usize], E::Lit(_) | E::Unknown) {
            self.r.extra.push((e, self.scope, self.around));
        }
    }
}

/// How a path is written: `a::<b>` among values, `a<b>` among types.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Value,
    Type,
    /// No arguments: of a macro, or `pub(in a::b)`.
    Plain,
}

impl<'s> P<'s> {
    // ── paths and types ─────────────────────────────────────────────────────

    fn path(&mut self, way: Way) -> Ok_<Ix> {
        let mut start = Start::Plain;
        let mut segs: Vec<Seg> = vec![];
        if self.sign("<") {
            self.i += 1;
            let t = self.typ()?;
            let mut of = 0;
            if self.eat(AS) {
                let p = self.path(Way::Type)?;
                let p = self.r.paths[p as usize].clone();
                if p.start == Start::Global {
                    segs.push(Seg { name: 0, rf: NO, args: NO });
                }
                segs.extend(p.segs.iter());
                of = segs.len() as u32;
            }
            self.want_sign(">")?;
            self.want_sign("::")?;
            start = Start::Of(t, of);
        } else if self.eat_sign("::") {
            start = Start::Global;
        } else if self.sign("$") {
            self.i += 2;
            self.want_sign("::")?;
            start = Start::Odd;
        }
        loop {
            let t = self.t();
            let first = segs.is_empty() || matches!(start, Start::Of(_, n) if n as usize == segs.len());
            let special = t.k == K::Word && matches!(t.name, CRATE | SELF | SUPER | SELF_TY) && (first || t.name == SUPER);
            if t.k != K::Raw && (t.k != K::Word || is_keyword(t.name) && !special) {
                return self.fail();
            }
            self.i += 1;
            let kind = if way == Way::Type { RefKind::Type } else { RefKind::Use };
            let rf = if special && t.name != SELF_TY { NO } else { self.refer(t, kind) };
            let mut args = NO;
            if way == Way::Type {
                if self.sign("<") && !self.sign("<=") && !self.sign("<<") || self.sign("::<") {
                    self.eat_sign("::");
                    args = self.angles()?;
                } else if self.sign("<<") {
                    // `Vec<<T as X>::Y>`
                    args = self.angles()?;
                } else if self.open(b'(') {
                    args = self.call_args()?;
                }
            } else if way == Way::Value && self.sign("::") && self.ahead(2).k == K::P(b'<') {
                self.i += 2;
                args = self.angles()?;
            }
            segs.push(Seg { name: t.name, rf, args });
            if !self.sign("::") || self.ahead(2).k == K::Open(b'{') || self.ahead(2).k == K::P(b'*') {
                break;
            }
            self.i += 2;
        }
        // What leads up to a name is a type or module, not used for itself.
        for s in &segs[..segs.len() - 1] {
            if s.rf != NO {
                self.f.refs[s.rf as usize].kind = RefKind::Type;
            }
        }
        Ok(self.path_of(start, &segs))
    }

    /// `(A, B) -> C` after `Fn`.
    fn call_args(&mut self) -> Ok_<Ix> {
        let end = self.want_open(b'(')?;
        let mut tys = vec![];
        // `T: Trait<method(..): Send>`
        if self.eat_sign("..") {
            self.close(end)?;
            return Ok(NO);
        }
        while self.i < end {
            tys.push(self.typ()?);
            if !self.eat_sign(",") {
                break;
            }
        }
        self.close(end)?;
        let ret = if self.eat_sign("->") { Some(self.type_without_plus()?) } else { None };
        self.r.args.push(Args { call: Some((tys.into(), ret)), ..Default::default() });
        Ok(self.r.args.len() as Ix - 1)
    }

    fn angles(&mut self) -> Ok_<Ix> {
        self.want_sign("<")?;
        let mut a = Args::default();
        while !self.sign(">") {
            let t = self.t();
            match t.k {
                K::Life => self.i += 1,
                K::Int | K::Float | K::Str | K::Char | K::Byte | K::Open(b'{') | K::P(b'-') => {
                    self.const_arg()?;
                    a.tys.push(0);
                }
                K::Word if matches!(t.name, TRUE | FALSE) => {
                    self.i += 1;
                    a.tys.push(0);
                }
                K::Word | K::Raw if self.sign_n(1, "=") || self.sign_n(1, ":") && !self.sign_n(1, "::") => {
                    let rf = self.refer(t, RefKind::Type);
                    a.refs.push((t.name, rf));
                    self.i += 1;
                    if self.eat_sign("=") {
                        let ty = if matches!(self.t().k, K::Int | K::Open(b'{')) {
                            self.const_arg()?;
                            0
                        } else {
                            self.typ()?
                        };
                        a.named.push((t.name, ty));
                    } else {
                        self.i += 1;
                        // `Iter: Foo`: some type, and nobody says which.
                        self.bounds()?;
                        a.named.push((t.name, 0));
                    }
                }
                _ => {
                    let ty = self.typ()?;
                    if self.sign("=") || self.colon() {
                        // `Item<'a> = T`
                        let by_bounds = self.colon();
                        self.i += 1;
                        let ty = if by_bounds {
                            self.bounds()?;
                            0
                        } else {
                            self.typ()?
                        };
                        a.named.push((t.name, ty));
                    } else {
                        a.tys.push(ty);
                    }
                }
            }
            if !self.eat_sign(",") {
                break;
            }
        }
        self.want_sign(">")?;
        self.r.args.push(a);
        Ok(self.r.args.len() as Ix - 1)
    }

    fn const_arg(&mut self) -> Ok_<()> {
        if self.open(b'{') {
            let e = self.block(BlockKind::Odd)?;
            self.keep(e);
            return Ok(());
        }
        self.eat_sign("-");
        self.i += 1;
        Ok(())
    }

    fn typ(&mut self) -> Ok_<Ix> {
        let first = self.type_without_plus()?;
        // `Box<Trait + Send>` of the 2015 edition.
        if self.sign("+") && !self.sign("+=") {
            let T::Path(p) = self.r.tys[first as usize] else { return Ok(first) };
            self.i += 1;
            let mut all = vec![Bound { path: p, maybe: false }];
            all.extend(self.bounds()?);
            return Ok(self.ty(T::Dyn(all.into())));
        }
        Ok(first)
    }

    fn type_without_plus(&mut self) -> Ok_<Ix> {
        self.deep += 1;
        let r = if self.deep > 400 { self.fail() } else { self.type_inner() };
        self.deep -= 1;
        r
    }

    fn type_inner(&mut self) -> Ok_<Ix> {
        let t = self.t();
        let ty = match t.k {
            K::P(b'!') => {
                self.i += 1;
                T::Never
            }
            K::P(b'&') => {
                self.i += 1;
                if self.t().k == K::Life {
                    self.i += 1;
                }
                // `&pin mut T`
                if self.t().name == name("pin") && (self.at_n(1, MUT) || self.at_n(1, CONST)) {
                    self.i += 2;
                }
                let m = self.eat(MUT);
                T::Ref(m, self.type_without_plus()?)
            }
            K::P(b'*') => {
                self.i += 1;
                if !self.eat(CONST) && !self.eat(MUT) {
                    return self.fail();
                }
                T::Ptr(self.type_without_plus()?)
            }
            K::Open(b'[') => {
                let end = self.want_open(b'[')?;
                let of = self.typ()?;
                let sized = self.eat_sign(";");
                if sized {
                    let e = self.expr()?;
                    self.keep(e);
                }
                self.close(end)?;
                if sized { T::Array(of) } else { T::Slice(of) }
            }
            K::Open(b'(') => {
                let end = self.want_open(b'(')?;
                let mut all = vec![];
                let mut comma = false;
                while self.i < end {
                    all.push(self.typ()?);
                    comma = self.eat_sign(",");
                    if !comma {
                        break;
                    }
                }
                self.close(end)?;
                if all.len() == 1 && !comma {
                    return Ok(all[0]);
                }
                T::Tuple(all.into())
            }
            K::P(b'<' | b':' | b'$') => T::Path(self.path(Way::Type)?),
            K::P(b'?') => {
                let b = self.bounds()?;
                T::Dyn(b.into())
            }
            K::Life => {
                // `Box<'a + Trait>`
                let b = self.bounds()?;
                T::Dyn(b.into())
            }
            K::Word if t.name == UNDERSCORE => {
                self.i += 1;
                T::Infer
            }
            K::Word if t.name == IMPL => {
                self.i += 1;
                T::Impl(self.bounds()?.into())
            }
            K::Word if t.name == DYN && !self.sign_n(1, "::") && !matches!(self.ahead(1).k, K::P(b',' | b'>' | b';')) => {
                self.i += 1;
                T::Dyn(self.bounds()?.into())
            }
            K::Word if t.name == FOR => {
                self.for_lives()?;
                if self.is_word(0) || self.sign("<") || self.sign("::") {
                    let b = self.bounds()?;
                    return Ok(self.ty(T::Dyn(b.into())));
                }
                return self.type_without_plus();
            }
            K::Word if matches!(t.name, FN | UNSAFE | EXTERN) => {
                while self.at(UNSAFE) || self.at(EXTERN) || self.t().k == K::Str {
                    self.i += 1;
                }
                if !self.eat(FN) {
                    return self.fail();
                }
                let end = self.want_open(b'(')?;
                let mut all = vec![];
                while self.i < end {
                    self.attrs();
                    if self.eat_sign("...") {
                        self.eat_sign(",");
                        break;
                    }
                    if matches!(self.t().k, K::Word | K::Raw) && self.sign_n(1, ":") && !self.sign_n(1, "::") {
                        self.i += 2;
                    } else if self.at(MUT) && self.sign_n(2, ":") {
                        self.i += 3;
                    }
                    if self.eat_sign("...") {
                        self.eat_sign(",");
                        break;
                    }
                    all.push(self.typ()?);
                    if !self.eat_sign(",") {
                        break;
                    }
                }
                self.close(end)?;
                let ret = if self.eat_sign("->") { Some(self.type_without_plus()?) } else { None };
                T::Fn(all.into(), ret)
            }
            _ => {
                let p = self.path(Way::Type)?;
                if self.sign("!") && matches!(self.ahead(1).k, K::Open(_)) {
                    self.i += 1;
                    let end = self.t().pair as usize;
                    self.words_in(self.i, end);
                    self.i = end + 1;
                    self.r.loose.push(p);
                    return Ok(0);
                }
                T::Path(p)
            }
        };
        Ok(self.ty(ty))
    }

    // ── patterns ────────────────────────────────────────────────────────────

    fn pattern(&mut self) -> Ok_<Ix> {
        self.eat_sign("|");
        let first = self.pattern_one()?;
        if !self.sign("|") || self.sign("||") {
            return Ok(first);
        }
        let mut all = vec![first];
        while self.sign("|") && !self.sign("||") && !self.sign("|=") {
            self.i += 1;
            all.push(self.pattern_one()?);
        }
        Ok(self.pa(Pa::Or(all.into())))
    }

    fn patterns(&mut self, end: usize) -> Ok_<(Vec<Ix>, bool)> {
        let mut all = vec![];
        let mut comma = false;
        while self.i < end {
            self.attrs();
            all.push(self.pattern()?);
            comma = self.eat_sign(",");
            if !comma {
                break;
            }
        }
        Ok((all, comma))
    }

    fn pattern_one(&mut self) -> Ok_<Ix> {
        self.deep += 1;
        let r = if self.deep > 400 { self.fail() } else { self.pattern_inner() };
        self.deep -= 1;
        r
    }

    fn pattern_inner(&mut self) -> Ok_<Ix> {
        let t = self.t();
        let p = match t.k {
            K::P(b'&') => {
                self.i += 1;
                self.eat(MUT);
                Pa::Ref(self.pattern_one()?)
            }
            K::P(b'.') if self.sign("..") => {
                self.i += 2;
                let to = !self.sign("=>") && self.eat_sign("=") || !matches!(self.t().k, K::P(_) | K::Close(_));
                if to {
                    let e = self.pattern_end()?;
                    return Ok(self.pa(Pa::Ex(e)));
                }
                Pa::Rest
            }
            K::Open(b'(') => {
                let end = self.want_open(b'(')?;
                let (all, comma) = self.patterns(end)?;
                self.close(end)?;
                if all.len() == 1 && !comma && !matches!(self.r.pats[all[0] as usize], Pa::Rest) {
                    return Ok(all[0]);
                }
                Pa::Tuple(all.into())
            }
            K::Open(b'[') => {
                let end = self.want_open(b'[')?;
                let (all, _) = self.patterns(end)?;
                self.close(end)?;
                Pa::Slice(all.into())
            }
            K::Word if t.name == UNDERSCORE => {
                self.i += 1;
                Pa::Wild
            }
            K::Word if t.name == REF || t.name == MUT => {
                let by_ref = self.eat(REF);
                self.eat(MUT);
                let n = self.word()?;
                let sub = if self.eat_sign("@") { Some(self.pattern_one()?) } else { None };
                Pa::Bind(n.name, NO, by_ref, sub)
            }
            K::Word if t.name == BOX && self.is_word(1) => {
                self.i += 1;
                self.pattern_one()?;
                Pa::Unknown
            }
            K::Word if t.name == CONST => {
                self.i += 1;
                Pa::Ex(self.block(BlockKind::Odd)?)
            }
            K::Word | K::Raw | K::P(b'<' | b':' | b'$') if !(t.k == K::Word && matches!(t.name, TRUE | FALSE)) => {
                let plain =
                    self.is_word(0) && !self.sign_n(1, "::") && !matches!(self.ahead(1).k, K::Open(b'(' | b'{')) && !self.sign_n(1, "!");
                if plain && !(self.sign_n(1, "..") && !self.sign_n(1, "...") || self.sign_n(1, "..=")) {
                    self.i += 1;
                    if self.eat_sign("@") {
                        let sub = self.pattern_one()?;
                        Pa::Bind(t.name, NO, false, Some(sub))
                    } else {
                        let r = self.refer(t, RefKind::Use);
                        Pa::Bind(t.name, r, false, None)
                    }
                } else {
                    let path = self.path(Way::Value)?;
                    if self.sign("!") && matches!(self.ahead(1).k, K::Open(_)) {
                        self.i += 1;
                        let end = self.t().pair as usize;
                        self.words_in(self.i, end);
                        self.i = end + 1;
                        self.r.loose.push(path);
                        Pa::Unknown
                    } else if self.open(b'(') {
                        let end = self.want_open(b'(')?;
                        let (all, _) = self.patterns(end)?;
                        self.close(end)?;
                        Pa::Of(path, all.into())
                    } else if self.open(b'{') {
                        let end = self.want_open(b'{')?;
                        let mut all = vec![];
                        let mut rest = false;
                        while self.i < end {
                            let a = self.attrs();
                            if self.eat_sign("..") {
                                rest = true;
                                break;
                            }
                            rest |= a.dim;
                            let short = |p: &Self| !(p.sign_n(1, ":") && !p.sign_n(1, "::"));
                            if short(self) {
                                self.eat(BOX);
                                let by_ref = self.eat(REF);
                                self.eat(MUT);
                                let n = self.word()?;
                                let m = self.mention(n, RefKind::Key);
                                let p = self.pa(Pa::Bind(n.name, NO, by_ref, None));
                                all.push((m, p));
                            } else {
                                let n = self.t();
                                self.i += 2;
                                let n = if n.k == K::Int { Tok { name: name(self.say(n)), ..n } } else { n };
                                let m = self.mention(n, RefKind::Key);
                                all.push((m, self.pattern()?));
                            }
                            if !self.eat_sign(",") {
                                break;
                            }
                        }
                        self.close(end)?;
                        Pa::Struct(path, all.into(), rest)
                    } else if self.sign("..") {
                        let e = self.ex(E::Path(path));
                        self.range_end(e)?
                    } else {
                        Pa::Path(path)
                    }
                }
            }
            _ => {
                let e = self.pattern_end()?;
                if self.sign("..") { self.range_end(e)? } else { Pa::Ex(e) }
            }
        };
        Ok(self.pa(p))
    }

    /// `..=9` and `..` after `a`.
    fn range_end(&mut self, from: Ix) -> Ok_<Pa> {
        self.i += 2;
        let told = !self.sign("=>") && self.eat_sign("=") || self.eat_sign(".");
        let mut all = vec![from];
        let ends = matches!(self.t().k, K::P(b',' | b'|' | b'=') | K::Close(_)) || self.at(IF);
        if told || !ends {
            all.push(self.pattern_end()?);
        }
        Ok(Pa::Ex(self.ex(E::Some(all.into()))))
    }

    /// `-1`, `'a'`, `X::Y`
    fn pattern_end(&mut self) -> Ok_<Ix> {
        self.eat_sign("-");
        if self.at(CONST) {
            self.i += 1;
            return self.block(BlockKind::Odd);
        }
        if let Some(l) = self.literal() {
            return Ok(self.ex(E::Lit(l)));
        }
        let p = self.path(Way::Value)?;
        Ok(self.ex(E::Path(p)))
    }

    // ── expressions ─────────────────────────────────────────────────────────

    fn literal(&mut self) -> Option<Lit> {
        let t = self.t();
        let s = self.say(t);
        let ending = |all: &[&str]| all.iter().find(|e| s.ends_with(**e)).map_or(0, |e| name(e));
        const WHOLE_NUMBERS: [&str; 12] = ["i8", "u8", "i16", "u16", "i32", "u32", "i64", "u64", "i128", "u128", "isize", "usize"];
        let l = match t.k {
            K::Int => Lit::Int(ending(&WHOLE_NUMBERS)),
            K::Float => Lit::Float(ending(&["f32", "f64"])),
            K::Str => Lit::Str,
            K::Char => Lit::Char,
            K::Byte => Lit::Byte,
            K::Bytes => Lit::Bytes,
            K::CStr => Lit::CStr,
            K::Word if matches!(t.name, TRUE | FALSE) => Lit::Bool,
            _ => return None,
        };
        self.i += 1;
        Some(l)
    }

    fn expr(&mut self) -> Ok_<Ix> {
        self.binary(0, false)
    }

    /// Where `{` starts a block and no struct.
    fn condition(&mut self) -> Ok_<Ix> {
        self.binary(0, true)
    }

    /// The operator here: what it is, how many signs, how strongly it binds.
    fn operator(&self) -> Option<(Bin, usize, u8)> {
        let K::P(c) = self.t().k else {
            return self.at(AS).then_some((Bin::As, 1, 12));
        };
        let glued = |n: usize| {
            let (a, b) = (self.ahead(n - 1), self.ahead(n));
            match b.k {
                K::P(c) if a.end == b.at => c,
                _ => 0,
            }
        };
        let (n1, n2) = (glued(1), glued(2));
        let op = |o: Op, p: u8| if n1 == b'=' { (Bin::OpAssign, 2, 1) } else { (Bin::Op(o), 1, p) };
        Some(match (c, n1) {
            (b'=', b'=') => (Bin::Op(Op::Test), 2, 5),
            (b'=', b'>') => return None,
            (b'=', _) => (Bin::Assign, 1, 1),
            (b'!', b'=') => (Bin::Op(Op::Test), 2, 5),
            (b'<', b'<') if n2 == b'=' => (Bin::OpAssign, 3, 1),
            (b'>', b'>') if n2 == b'=' => (Bin::OpAssign, 3, 1),
            (b'<', b'<') => (Bin::Op(Op::Shl), 2, 9),
            (b'>', b'>') => (Bin::Op(Op::Shr), 2, 9),
            (b'<' | b'>', b'=') => (Bin::Op(Op::Test), 2, 5),
            (b'<' | b'>', _) => (Bin::Op(Op::Test), 1, 5),
            (b'&', b'&') => (Bin::Op(Op::Both), 2, 4),
            (b'|', b'|') => (Bin::Op(Op::Both), 2, 3),
            (b'.', b'.') => (Bin::Range, if n2 == b'=' || n2 == b'.' { 3 } else { 2 }, 2),
            (b'+', _) => op(Op::Add, 10),
            (b'-', b'>') => return None,
            (b'-', _) => op(Op::Sub, 10),
            (b'*', _) => op(Op::Mul, 11),
            (b'/', _) => op(Op::Div, 11),
            (b'%', _) => op(Op::Rem, 11),
            (b'&', _) => op(Op::And, 8),
            (b'^', _) => op(Op::Xor, 7),
            (b'|', _) => op(Op::Or, 6),
            _ => return None,
        })
    }

    fn binary(&mut self, min: u8, bare: bool) -> Ok_<Ix> {
        self.deep += 1;
        let r = if self.deep > 400 { self.fail() } else { self.binary_inner(min, bare) };
        self.deep -= 1;
        r
    }

    fn binary_inner(&mut self, min: u8, bare: bool) -> Ok_<Ix> {
        let left = self.unary(bare)?;
        self.operators(left, min, bare)
    }

    fn operators(&mut self, mut left: Ix, min: u8, bare: bool) -> Ok_<Ix> {
        while let Some((op, n, p)) = self.operator() {
            if p < min || p == 0 {
                break;
            }
            self.i += n;
            left = match op {
                Bin::As => {
                    let t = self.type_without_plus()?;
                    self.ex(E::Cast(left, t))
                }
                Bin::Assign => {
                    let r = self.binary(1, bare)?;
                    self.ex(E::Assign(left, r))
                }
                Bin::OpAssign => {
                    let r = self.binary(1, bare)?;
                    let both = self.ex(E::Some([left, r].into()));
                    let unit = self.ex(E::Tuple([].into()));
                    self.ex(E::Block([Stmt::Ex(both, true), Stmt::Ex(unit, false)].into(), BlockKind::Plain, NO))
                }
                Bin::Range => {
                    let to = if self.value_ahead(bare) { Some(self.binary(3, bare)?) } else { None };
                    self.ex(E::Range(Some(left), to, n == 3))
                }
                Bin::Op(o) => {
                    let r = self.binary(p + 1, bare)?;
                    self.ex(E::Bin(o, left, r))
                }
            };
        }
        Ok(left)
    }

    /// Can a value start here?
    fn value_ahead(&self, bare: bool) -> bool {
        match self.t().k {
            K::Close(_) | K::End => false,
            K::Open(b'{') => !bare,
            K::P(c) => matches!(c, b'-' | b'*' | b'!' | b'&' | b'|' | b'<' | b':' | b'$' | b'#') && !self.sign("=>"),
            K::Word => !matches!(self.t().name, ELSE | AS | IN),
            _ => true,
        }
    }

    fn unary(&mut self, bare: bool) -> Ok_<Ix> {
        let t = self.t();
        match t.k {
            // `..5`, and `&..`
            K::P(b'.') if self.sign("..") => {
                self.i += 2;
                let closed = self.eat_sign("=");
                let to = if self.value_ahead(bare) { Some(self.binary(3, bare)?) } else { None };
                Ok(self.ex(E::Range(None, to, closed)))
            }
            K::P(b'-') => {
                self.i += 1;
                let e = self.nested(bare)?;
                Ok(self.ex(E::Neg(e)))
            }
            K::P(b'!') => {
                self.i += 1;
                let e = self.nested(bare)?;
                Ok(self.ex(E::Not(e)))
            }
            K::P(b'*') => {
                self.i += 1;
                let e = self.nested(bare)?;
                Ok(self.ex(E::Deref(e)))
            }
            K::P(b'&') => {
                self.i += 1;
                if self.at(RAW) && (self.at_n(1, CONST) || self.at_n(1, MUT)) && !self.sign_n(1, ".") {
                    self.i += 2;
                    let e = self.nested(bare)?;
                    return Ok(self.ex(E::Some([e].into())));
                }
                if self.t().name == name("pin") && (self.at_n(1, MUT) || self.at_n(1, CONST)) {
                    self.i += 2;
                }
                let m = self.eat(MUT);
                let e = self.nested(bare)?;
                Ok(self.ex(E::Ref(m, e)))
            }
            K::P(b'#') if self.ahead(1).k == K::Open(b'[') => {
                let a = self.attrs();
                let e = self.nested(bare)?;
                self.note_dim(&a);
                Ok(e)
            }
            _ => {
                let e = self.primary(bare)?;
                self.after(e, bare)
            }
        }
    }

    fn nested(&mut self, bare: bool) -> Ok_<Ix> {
        self.deep += 1;
        let r = if self.deep > 400 { self.fail() } else { self.unary(bare) };
        self.deep -= 1;
        r
    }

    /// `.a`, `.b()`, `(..)`, `[..]` and `?` after a value.
    fn after(&mut self, mut e: Ix, bare: bool) -> Ok_<Ix> {
        let _ = bare;
        loop {
            match self.t().k {
                K::P(b'?') => {
                    self.i += 1;
                    e = self.ex(E::Try(e));
                }
                K::P(b'.') if !self.sign("..") => {
                    let t = self.ahead(1);
                    match t.k {
                        K::Int => {
                            self.i += 2;
                            let m = Mention { name: name(self.say(t)), rf: NO };
                            e = self.ex(E::Field(e, m));
                        }
                        K::Float => {
                            // `x.0.1`
                            self.i += 2;
                            for p in self.say(t).split('.').filter(|p| !p.is_empty()) {
                                e = self.ex(E::Field(e, Mention { name: name(p), rf: NO }));
                            }
                        }
                        K::Word if t.name == AWAIT => {
                            self.i += 2;
                            e = self.ex(E::Await(e));
                        }
                        K::Word if t.name == MATCH => {
                            self.i += 1;
                            return self.fail();
                        }
                        K::Word | K::Raw => {
                            self.i += 1;
                            self.word()?;
                            let mut args = NO;
                            if self.sign("::") {
                                self.i += 2;
                                args = self.angles()?;
                            }
                            if self.open(b'(') {
                                let m = self.mention(t, RefKind::Call);
                                let given = self.given()?;
                                if m.rf != NO {
                                    self.f.refs[m.rf as usize].argc = Some(given.len().min(255) as u8);
                                }
                                e = self.ex(E::Method(e, m, args, given.into()));
                            } else {
                                let m = self.mention(t, RefKind::Use);
                                e = self.ex(E::Field(e, m));
                            }
                        }
                        _ => {
                            self.i += 1;
                            return self.fail();
                        }
                    }
                }
                K::Open(b'(') => {
                    let given = self.given()?;
                    if let E::Path(p) = self.r.exs[e as usize] {
                        self.used(p, RefKind::Call, Some(given.len()));
                    }
                    e = self.ex(E::Call(e, given.into()));
                }
                K::Open(b'[') => {
                    let end = self.want_open(b'[')?;
                    let i = self.expr()?;
                    self.close(end)?;
                    e = self.ex(E::Index(e, i));
                }
                _ => return Ok(e),
            }
        }
    }

    /// `(a, b)`
    fn given(&mut self) -> Ok_<Vec<Ix>> {
        let line = self.t().line;
        let end = self.want_open(b'(')?;
        let mut all = vec![];
        while self.i < end {
            let a = self.attrs();
            all.push(self.expr()?);
            self.note_dim(&a);
            if a.dim || a.cond.is_some() {
                // How many there are depends.
                self.r.dim.push((line, self.toks[end].line, Cond::Unknown));
            }
            if !self.eat_sign(",") {
                break;
            }
        }
        self.close(end)?;
        Ok(all)
    }

    fn primary(&mut self, bare: bool) -> Ok_<Ix> {
        if let Some(l) = self.literal() {
            return Ok(self.ex(E::Lit(l)));
        }
        let t = self.t();
        match t.k {
            K::Open(b'(') => {
                let end = self.want_open(b'(')?;
                self.inner_attrs();
                let mut all = vec![];
                let mut comma = false;
                while self.i < end {
                    self.attrs();
                    all.push(self.expr()?);
                    comma = self.eat_sign(",");
                    if !comma {
                        break;
                    }
                }
                self.close(end)?;
                if all.len() == 1 && !comma {
                    return Ok(all[0]);
                }
                Ok(self.ex(E::Tuple(all.into())))
            }
            K::Open(b'[') => {
                let end = self.want_open(b'[')?;
                let (all, n) = self.elements(end)?;
                self.close(end)?;
                Ok(match n {
                    Some(n) => self.ex(E::Repeat(all[0], n)),
                    None => self.ex(E::Array(all.into())),
                })
            }
            K::Open(b'{') => self.block(BlockKind::Plain),
            K::P(b'|') => self.closure(false),
            K::Life => {
                self.i += 1;
                self.want_sign(":")?;
                if self.open(b'{') {
                    return self.block(BlockKind::Odd);
                }
                self.primary(bare)
            }
            K::P(b'<' | b':' | b'$') => self.path_value(bare),
            K::Raw => self.path_value(bare),
            K::Word => self.keyword(t, bare),
            _ => self.fail(),
        }
    }

    /// `a, b, c` or `a; n`
    fn elements(&mut self, end: usize) -> Ok_<(Vec<Ix>, Option<Ix>)> {
        self.inner_attrs();
        let mut all = vec![];
        while self.i < end {
            self.attrs();
            all.push(self.expr()?);
            if all.len() == 1 && self.eat_sign(";") {
                return Ok((all, Some(self.expr()?)));
            }
            if !self.eat_sign(",") {
                break;
            }
        }
        Ok((all, None))
    }

    fn keyword(&mut self, t: Tok, bare: bool) -> Ok_<Ix> {
        match t.name {
            IF => {
                self.i += 1;
                self.if_rest()
            }
            LET => {
                self.i += 1;
                let p = self.pattern()?;
                self.want_sign("=")?;
                // `a && let x = y && z`
                let e = self.binary(5, bare)?;
                Ok(self.ex(E::Let(p, e)))
            }
            MATCH => {
                self.i += 1;
                let on = self.condition()?;
                let line = t.line;
                let end = self.want_open(b'{')?;
                self.inner_attrs();
                let mut arms = vec![];
                while self.i < end {
                    let a = self.attrs();
                    let pat = self.pattern()?;
                    let guard = if self.eat(IF) { Some(self.expr()?) } else { None };
                    self.want_sign("=>")?;
                    let block = self.block_ahead();
                    let body = if block {
                        let b = self.primary(false)?;
                        // `{ .. }.foo(),`
                        if self.sign(",") || self.i >= end || !(self.sign(".") && !self.sign("..") || self.sign("?")) {
                            b
                        } else {
                            let b = self.after(b, false)?;
                            self.operators(b, 0, false)?
                        }
                    } else {
                        self.expr()?
                    };
                    self.note_dim(&a);
                    arms.push(Arm { pat, guard, body });
                    if !self.eat_sign(",") && self.i < end && self.toks[self.i - 1].k != K::Close(b'}') {
                        return self.fail();
                    }
                }
                self.close(end)?;
                Ok(self.ex(E::Match(on, arms.into(), line)))
            }
            WHILE => {
                self.i += 1;
                let c = self.condition()?;
                let b = self.block(BlockKind::Plain)?;
                Ok(self.ex(E::While(c, b)))
            }
            LOOP => {
                self.i += 1;
                let b = self.block(BlockKind::Plain)?;
                Ok(self.ex(E::Loop(b)))
            }
            FOR if self.ahead(1).k != K::P(b'<') => {
                self.i += 1;
                let p = self.pattern()?;
                if !self.eat(IN) {
                    return self.fail();
                }
                let e = self.condition()?;
                let b = self.block(BlockKind::Plain)?;
                Ok(self.ex(E::For(p, e, b)))
            }
            FOR => {
                self.for_lives()?;
                self.closure(false)
            }
            UNSAFE if self.ahead(1).k == K::Open(b'{') => {
                self.i += 1;
                self.block(BlockKind::Plain)
            }
            CONST if self.ahead(1).k == K::Open(b'{') => {
                self.i += 1;
                self.block(BlockKind::Odd)
            }
            TRY if self.ahead(1).k == K::Open(b'{') => {
                self.i += 1;
                self.block(BlockKind::Odd)
            }
            ASYNC | MOVE | STATIC | CONST | GEN if t.name != GEN || self.ahead(1).k == K::Open(b'{') || self.at_n(1, MOVE) => {
                let late = t.name == ASYNC || t.name == GEN;
                while [ASYNC, MOVE, STATIC, CONST, GEN].iter().any(|k| self.at(*k)) {
                    self.i += 1;
                }
                if self.open(b'{') {
                    return self.block(if late { BlockKind::Async } else { BlockKind::Odd });
                }
                self.closure(late)
            }
            RETURN => {
                self.i += 1;
                let e = if self.value_ahead(bare) { Some(self.binary(0, bare)?) } else { None };
                Ok(self.ex(E::Return(e)))
            }
            YIELD if self.value_ahead(bare) && !self.sign_n(1, ".") => {
                self.i += 1;
                let e = if self.value_ahead(bare) { vec![self.binary(0, bare)?] } else { vec![] };
                Ok(self.ex(E::Some(e.into())))
            }
            BREAK => {
                self.i += 1;
                let named = self.t().k == K::Life;
                self.i += named as usize;
                let e = if self.value_ahead(bare) { Some(self.binary(0, bare)?) } else { None };
                Ok(self.ex(E::Break(e, named)))
            }
            CONTINUE => {
                self.i += 1;
                self.i += (self.t().k == K::Life) as usize;
                Ok(self.ex(E::Continue))
            }
            UNDERSCORE => {
                self.i += 1;
                Ok(self.ex(E::Unknown))
            }
            BUILTIN if self.ahead(1).k == K::P(b'#') => {
                self.i += 3;
                let given = self.toks[self.i].pair as usize;
                self.i = given + 1;
                Ok(self.ex(E::Unknown))
            }
            _ => self.path_value(bare),
        }
    }

    fn if_rest(&mut self) -> Ok_<Ix> {
        let c = self.condition()?;
        let then = self.block(BlockKind::Plain)?;
        let mut other = None;
        if self.eat(ELSE) {
            other = Some(if self.eat(IF) { self.if_rest()? } else { self.block(BlockKind::Plain)? });
        }
        Ok(self.ex(E::If(c, then, other)))
    }

    fn closure(&mut self, late: bool) -> Ok_<Ix> {
        let mut params = vec![];
        self.want_sign("|")?;
        while !self.sign("|") {
            self.attrs();
            let p = self.pattern_one()?;
            let t = if self.eat_sign(":") { Some(self.typ()?) } else { None };
            params.push((p, t));
            if !self.eat_sign(",") {
                break;
            }
        }
        self.want_sign("|")?;
        let (ret, body) = if self.eat_sign("->") {
            let t = self.type_without_plus()?;
            (Some(t), self.block(BlockKind::Plain)?)
        } else {
            (None, self.expr()?)
        };
        Ok(self.ex(E::Closure(params.into(), ret, body, late)))
    }

    fn path_value(&mut self, bare: bool) -> Ok_<Ix> {
        let start = self.i;
        let path = self.path(Way::Value)?;
        if self.sign("!") && !self.sign("!=") && matches!(self.ahead(1).k, K::Open(_)) {
            self.i += 1;
            return self.macro_call(path, start);
        }
        if self.open(b'{') && !bare && self.struct_ahead() {
            let end = self.want_open(b'{')?;
            let mut all = vec![];
            let (mut base, mut loose) = (None, false);
            while self.i < end {
                let a = self.attrs();
                if self.eat_sign("..") {
                    if self.i < end {
                        base = Some(self.expr()?);
                    } else {
                        loose = true;
                    }
                    break;
                }
                let n = self.t();
                let n = if n.k == K::Int { Tok { name: name(self.say(n)), ..n } } else { n };
                if n.k != K::Int && !self.is_word(0) {
                    return self.fail();
                }
                self.i += 1;
                let m = self.mention(n, RefKind::Key);
                let v = if self.eat_sign(":") {
                    self.expr()?
                } else {
                    let seg = Seg { name: n.name, rf: self.refer(n, RefKind::Use), args: NO };
                    let p = self.path_of(Start::Plain, &[seg]);
                    self.ex(E::Path(p))
                };
                self.note_dim(&a);
                all.push((m, v));
                if !self.eat_sign(",") {
                    break;
                }
            }
            self.close(end)?;
            self.used(path, RefKind::New, None);
            return Ok(self.ex(E::Struct(path, all.into(), base, loose)));
        }
        Ok(self.ex(E::Path(path)))
    }

    /// `X { a: ..`, `X { a, ..`, `X {}`: in a macro's input a block may follow instead.
    fn struct_ahead(&self) -> bool {
        if !self.trial {
            return true;
        }
        let (n1, n2) = (self.ahead(1), self.ahead(2));
        matches!(n1.k, K::Close(_) | K::P(b'.' | b'#'))
            || matches!(n1.k, K::Word | K::Raw | K::Int) && matches!(n2.k, K::P(b':' | b',') | K::Close(_)) && !self.sign_n(2, "::")
    }

    // ── macros among values ─────────────────────────────────────────────────

    fn macro_call(&mut self, path: Ix, start: usize) -> Ok_<Ix> {
        self.used(path, RefKind::Call, None);
        let p = &self.r.paths[path as usize];
        let last = self.say(self.toks[self.i - 2]);
        let root = self.say(self.toks[start]);
        let std = p.segs.len() == 1 || matches!(root, "std" | "core" | "alloc" | "log" | "tracing" | "anyhow");
        let end = self.t().pair as usize;
        self.i += 1;
        let from = self.i;
        let go_on = |p: &mut Self, e: E| {
            p.i = (end + 1).min(p.toks.len() - 1);
            Ok(p.ex(e))
        };
        if std {
            // How many arguments come before the text.
            let text = |k: Mac| Some((k, Some(0)));
            let after = |k: Mac, n: usize| Some((k, Some(n)));
            let how = match last {
                "println" | "print" | "eprintln" | "eprint" => text(Mac::Unit),
                "assert" | "debug_assert" => after(Mac::Unit, 1),
                "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" => after(Mac::Unit, 2),
                "info" | "warn" | "error" | "debug" | "trace" => text(Mac::Unit),
                "panic" | "todo" | "unimplemented" | "unreachable" => text(Mac::Never),
                "format" => text(Mac::String),
                "write" | "writeln" => after(Mac::Write, 1),
                "format_args" | "anyhow" | "bail" | "eyre" => text(Mac::Odd),
                "ensure" => after(Mac::Odd, 1),
                "dbg" => Some((Mac::Same, None)),
                "concat" | "stringify" | "env" | "file" | "module_path" | "include_str" => Some((Mac::Str, None)),
                "line" | "column" => Some((Mac::Num, None)),
                "cfg" => Some((Mac::Bool, None)),
                _ => None,
            };
            if matches!(last, "stringify" | "cfg" | "concat" | "env" | "include_str") {
                return go_on(self, E::Mac(how.expect("listed above").0, [].into(), path));
            }
            if let Some((k, texts)) = how
                && let Some(all) = self.attempt(|p| p.macro_args(end, texts))
            {
                return go_on(self, E::Mac(k, all.into(), path));
            }
            // `tri!(x)`, `try!(x)`: what `x?` is.
            if matches!(last, "tri" | "try" | "r#try")
                && let Some(e) = self.attempt(|p| {
                    let e = p.expr()?;
                    p.eat_sign(",");
                    if p.i == end { Ok(e) } else { Err(()) }
                })
            {
                self.r.loose.push(path);
                return go_on(self, E::Try(e));
            }
            if last == "vec"
                && let Some((all, n)) = self.attempt(|p| {
                    let r = p.elements(end)?;
                    if p.i == end { Ok(r) } else { Err(()) }
                })
            {
                self.r.loose.push(path);
                let many = n.is_none();
                let all: Vec<Ix> = all.into_iter().chain(n).collect();
                return go_on(self, E::Vec(all.into(), many));
            }
            if (last == "matches" || last == "assert_matches")
                && let Some((e, pat, guard)) = self.attempt(|p| {
                    let e = p.expr()?;
                    p.want_sign(",")?;
                    let pat = p.pattern()?;
                    let guard = if p.eat(IF) { Some(p.expr()?) } else { None };
                    p.eat_sign(",");
                    if p.i == end { Ok((e, pat, guard)) } else { Err(()) }
                })
            {
                self.r.loose.push(path);
                let yes = self.ex(E::Lit(Lit::Bool));
                return go_on(self, E::Match(e, [Arm { pat, guard, body: yes }].into(), 0));
            }
        }
        // Nothing is wrong in here as far as anybody can tell.
        let named = self.r.paths[path as usize].segs.last().map_or(0, |s| s.name);
        self.r.dim.push((self.toks[start].line, self.toks[end.min(self.toks.len() - 1)].line, Cond::Macro(named)));
        // It may read as expressions, and then most likely they are.
        if let Some(all) = self.attempt(|p| p.macro_args(end, None)) {
            self.i = (end + 1).min(self.toks.len() - 1);
            let words = self.words(from, end);
            let values = last.starts_with("assert_")
                || last.starts_with("debug_assert_")
                || last.starts_with("prop_assert")
                || matches!(last, "join" | "try_join" | "ready" | "pin" | "check" | "require");
            return Ok(self.ex(E::Soft(all.into(), path, words, values)));
        }
        self.words_in(from, end);
        let words = self.words(from, end);
        go_on(self, E::Soft([].into(), path, words, false))
    }

    /// `"{} {x}", a, b = c`: the values, and those named inside the text.
    fn macro_args(&mut self, end: usize, text: Option<usize>) -> Ok_<Vec<Ix>> {
        let (mut all, mut named, mut said) = (vec![], vec![], None);
        let mut n = 0;
        while self.i < end {
            // `target: "x"`, `?err`, `%err`, `x = y`, `a.b = c`
            let called = self.is_word(0)
                && (self.sign_n(1, "=") && !self.sign_n(1, "==") || text.is_some() && self.sign_n(1, ":") && !self.sign_n(1, "::"));
            if called {
                named.push(self.t().name);
                self.i += 2;
            }
            if text.is_some() && (self.sign("?") || self.sign("%")) {
                self.i += 1;
            }
            // `assert_snapshot!(x, @"..")`
            if self.sign("@") && self.ahead(1).k == K::Str {
                self.i += 1;
            }
            let t = self.t();
            let e = self.expr()?;
            if said.is_none()
                && !called
                && t.k == K::Str
                && text.is_some_and(|x| n >= x)
                && matches!(self.r.exs[e as usize], E::Lit(Lit::Str))
            {
                said = Some(t);
            }
            n += 1;
            all.push(e);
            if !self.eat_sign(",") && !self.eat_sign(";") {
                break;
            }
        }
        if self.i != end {
            return Err(());
        }
        if let Some(t) = said {
            self.names_in(t, &named, &mut all);
        }
        Ok(all)
    }

    /// `{x}`, `{x:?}`, `{:w$}` inside a text.
    fn names_in(&mut self, t: Tok, named: &[Name], all: &mut Vec<Ix>) {
        let s = self.say(t);
        let b = s.as_bytes();
        let mut i = 0;
        let mut line = t.line;
        while i < b.len() {
            if b[i] == b'\n' {
                line += 1;
            }
            // `\u{FEFF}`
            if b[i] == b'\\' && !s.starts_with('r') {
                i += if b.get(i + 1) == Some(&b'u') { s[i..].find('}').unwrap_or(1) + 1 } else { 2 };
                continue;
            }
            if b[i] != b'{' {
                i += 1;
                continue;
            }
            if b.get(i + 1) == Some(&b'{') {
                i += 2;
                continue;
            }
            let Some(n) = s[i..].find('}') else { return };
            let hole = &s[i + 1..i + n];
            let word =
                |w: &str| w.starts_with(|c: char| c.is_alphabetic() || c == '_') && w.chars().all(|c| c.is_alphanumeric() || c == '_');
            let (name_, spec) = hole.split_once(':').unwrap_or((hole, ""));
            let mut found = vec![];
            if word(name_.trim_end()) {
                found.push((i + 1, name_.trim_end()));
            }
            let mut at = i + 1 + name_.len() + 1;
            for part in spec.split_inclusive('$') {
                if let Some(p) = part.strip_suffix('$') {
                    let from = p.rfind(|c: char| !(c.is_alphanumeric() || c == '_')).map_or(0, |x| x + 1);
                    if word(&p[from..]) {
                        found.push((at + from, &p[from..]));
                    }
                }
                at += part.len();
            }
            for (at, w) in found.into_iter().filter(|f| !named.contains(&name(f.1))) {
                let tok = Tok { k: K::Word, at: t.at + at as u32, end: t.at + (at + w.len()) as u32, line, pair: 0, name: name(w) };
                let seg = Seg { name: tok.name, rf: self.refer(tok, RefKind::Use), args: NO };
                let p = self.path_of(Start::Plain, &[seg]);
                let e = self.ex(E::Path(p));
                all.push(e);
            }
            i += n + 1;
        }
    }

    // ── blocks ──────────────────────────────────────────────────────────────

    /// Are there items or imports in the block that starts here?
    fn has_items(&self, end: usize) -> bool {
        let mut j = self.i;
        let mut fresh = true;
        while j < end.min(self.toks.len()) {
            let t = self.toks[j];
            if fresh
                && t.k == K::Word
                && (matches!(
                    t.name,
                    USE | FN
                        | STRUCT
                        | ENUM
                        | TRAIT
                        | IMPL
                        | STATIC
                        | CONST
                        | TYPE
                        | MOD
                        | PUB
                        | EXTERN
                        | UNSAFE
                        | ASYNC
                        | UNION
                        | MACRO_RULES
                ))
            {
                let probe = P2 { p: self, i: j };
                if probe.item_ahead() {
                    return true;
                }
            }
            match t.k {
                K::Open(c) => {
                    j = t.pair as usize;
                    fresh = c == b'{' || c == b'[';
                }
                _ => fresh = t.k == K::P(b';'),
            }
            j += 1;
        }
        false
    }

    fn block(&mut self, kind: BlockKind) -> Ok_<Ix> {
        let end = self.want_open(b'{')?;
        self.inner_attrs();
        let was = self.scope;
        let mut scope = NO;
        if self.has_items(end) {
            scope = self.new_scope(false);
            self.scope = scope;
        }
        let mut all: Vec<Stmt> = vec![];
        while self.i < end {
            let at = self.i;
            if self.eat_sign(";") {
                continue;
            }
            if let Err(()) = self.statement(end, &mut all) {
                if self.trial {
                    self.scope = was;
                    return Err(());
                }
                // On to the next statement; the file is known to be broken.
                self.recover(at, end);
            }
        }
        self.scope = was;
        self.close(end)?;
        Ok(self.ex(E::Block(all.into(), kind, scope)))
    }

    /// Does something start here that ends with its `}`?
    fn block_ahead(&self) -> bool {
        let t = self.t();
        matches!(t.k, K::Open(b'{') | K::Life)
            || t.k == K::Word
                && (matches!(t.name, IF | MATCH | WHILE | LOOP | FOR)
                    || matches!(t.name, UNSAFE | CONST | ASYNC) && self.ahead(1).k == K::Open(b'{'))
    }

    fn statement(&mut self, end: usize, all: &mut Vec<Stmt>) -> Ok_<()> {
        let a = self.attrs();
        if self.i >= end {
            return Ok(());
        }
        let first = self.t().line;
        if self.at(LET) || self.at(SUPER) && self.at_n(1, LET) {
            self.i += 1 + self.at(SUPER) as usize;
            let pat = self.pattern()?;
            let ty = if self.eat_sign(":") { Some(self.typ()?) } else { None };
            let init = if self.eat_sign("=") { Some(self.expr()?) } else { None };
            let or = if self.eat(ELSE) { Some(self.block(BlockKind::Plain)?) } else { None };
            self.note_dim(&a);
            all.extend(a.dim.then_some(Stmt::If(first)));
            all.push(Stmt::Let { pat, ty, init, or });
            return self.want_sign(";");
        }
        if self.item_ahead() {
            let r = self.item_with(&a, Owner::None);
            self.note_dim(&a);
            return r;
        }
        let block_like = self.block_ahead();
        let mut e = if block_like { self.primary(false)? } else { 0 };
        if block_like {
            // `match x {}.foo()` goes on, `if a {} *b = 1` does not.
            if self.sign(".") && !self.sign("..") || self.sign("?") {
                e = self.after(e, false)?;
                e = self.operators(e, 0, false)?;
            } else if self.at(AS) {
                e = self.operators(e, 0, false)?;
            }
        } else {
            let from = self.i;
            e = if self.sign("..") { self.expr()? } else { self.unary(false)? };
            // `foo! {}` ends here without a `;`.
            let braces = matches!(self.r.exs[e as usize], E::Mac(..) | E::Soft(..) | E::Vec(..) | E::Match(..))
                && self.toks[self.i - 1].k == K::Close(b'}')
                && self.toks[from..self.i].iter().any(|t| t.k == K::P(b'!'));
            if !(braces && !self.sign(";") && !self.sign("=") && self.i < end) {
                e = self.operators(e, 0, false)?;
            }
        }
        self.note_dim(&a);
        let semi = self.eat_sign(";");
        if !semi && self.i < end && self.toks[self.i - 1].k != K::Close(b'}') {
            return self.fail();
        }
        all.extend(a.dim.then_some(Stmt::If(first)));
        all.push(Stmt::Ex(e, semi || self.i < end));
        Ok(())
    }
}

/// The parser at another place, to look only.
struct P2<'a, 's> {
    p: &'a P<'s>,
    i: usize,
}

impl P2<'_, '_> {
    fn item_ahead(&self) -> bool {
        let t = |n: usize| self.p.toks[(self.i + n).min(self.p.toks.len() - 1)];
        let is = |n: usize, w: Name| t(n).k == K::Word && t(n).name == w;
        match t(0).name {
            CONST => t(1).k != K::Open(b'{') && !is(1, MOVE) && t(1).k != K::P(b'|'),
            UNSAFE | ASYNC => is(1, FN) || is(1, IMPL) || is(1, TRAIT) || is(1, EXTERN) || is(1, UNSAFE),
            STATIC => t(1).k == K::Word && !is(1, MOVE),
            UNION | MACRO_RULES => t(1).k == K::Word || t(1).k == K::P(b'!'),
            _ => true,
        }
    }
}

#[derive(Clone, Copy)]
enum Bin {
    Op(Op),
    As,
    Assign,
    OpAssign,
    Range,
}

/// Derives that give a type a trait and nothing else.
fn is_plain_derive(n: &str) -> bool {
    matches!(
        n,
        "Clone"
            | "Copy"
            | "Debug"
            | "Default"
            | "PartialEq"
            | "Eq"
            | "Hash"
            | "PartialOrd"
            | "Ord"
            | "Serialize"
            | "Deserialize"
            | "Error"
            | "Diagnostic"
            | "JsonSchema"
            | "Arbitrary"
            | "Zeroize"
            | "ZeroizeOnDrop"
            | "Pod"
            | "Zeroable"
    )
}

/// Attributes that leave alone what they stand on, as far as those who use it can tell.
fn is_plain_attr(first: &str, whole: &str) -> bool {
    matches!(
        first,
        "allow"
            | "warn"
            | "deny"
            | "forbid"
            | "expect"
            | "doc"
            | "inline"
            | "cold"
            | "must_use"
            | "deprecated"
            | "repr"
            | "ignore"
            | "should_panic"
            | "no_mangle"
            | "link"
            | "link_name"
            | "link_section"
            | "export_name"
            | "target_feature"
            | "track_caller"
            | "non_exhaustive"
            | "automatically_derived"
            | "macro_use"
            | "global_allocator"
            | "panic_handler"
            | "proc_macro"
            | "proc_macro_derive"
            | "proc_macro_attribute"
            | "rustfmt"
            | "clippy"
            | "diagnostic"
            | "no_link"
            | "used"
            | "recursion_limit"
            | "type_length_limit"
            | "feature"
            | "stable"
            | "unstable"
            | "lang"
            | "fundamental"
            | "const_trait"
            | "marker"
            | "may_dangle"
            | "optimize"
            | "coverage"
            | "instrument"
            | "serde"
            | "async_trait"
            | "debugger_visualizer"
            | "naked"
            | "no_coverage"
            | "collapse_debuginfo"
            | "unsafe"
            | "crate_type"
            | "crate_name"
            | "miri"
            | "default"
            | "error"
            | "source"
            | "from"
            | "backtrace"
            | "cfg_eval"
            | "rustc_const_unstable"
            | "rustc_const_stable"
            | "allow_internal_unstable"
            | "alloc_error_handler"
            | "reexport_test_harness_main"
            | "test_runner"
    ) || whole.starts_with("rustc_")
        || matches!(whole, "tokio::main" | "tracing::instrument" | "async_std::main")
}
