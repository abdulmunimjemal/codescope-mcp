//! Web addresses: which one runs which function, and which code asks for it, in whatever language.
//!
//! Frameworks say this with calls, decorators and file names, so it is read from the words of the
//! source. What a word means is then asked of the graph.

use crate::answer::{Texts, blind_spots, describe, plural};
use crate::facts::{Kind, Name, RefKind, name};
use crate::graph::Graph;
use crate::link::Gid;
use crate::project::Project;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::fmt::Write;
use std::sync::Mutex;

mod more;
mod tables;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Tok {
    Word,
    Text,
    /// Text with holes in it: `` `/users/${id}` ``, `f"/users/{id}"`.
    Holes,
    Mark(u8),
}

#[derive(Debug, Clone, Copy)]
struct T {
    k: Tok,
    s: u32,
    e: u32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Lang {
    Js,
    Py,
    Java,
    Cs,
    Go,
    Php,
    Rust,
    Rb,
    No,
}

fn lang(path: &str) -> Lang {
    match path.rsplit('.').next().unwrap_or("") {
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" | "vue" | "svelte" | "astro" => Lang::Js,
        "py" => Lang::Py,
        "java" | "kt" => Lang::Java,
        "cs" => Lang::Cs,
        "go" => Lang::Go,
        "php" => Lang::Php,
        "rs" => Lang::Rust,
        "rb" => Lang::Rb,
        _ => Lang::No,
    }
}

/// The words, texts and marks of a source file, without its comments.
fn tokens(t: &str, l: Lang) -> Vec<T> {
    let b = t.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len() / 5), 0);
    let hash = matches!(l, Lang::Py | Lang::Php | Lang::Rb);
    let has = |i: usize, w: &[u8]| b[i..].starts_with(w);
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80 {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$' || b[i] >= 0x80) {
                i += 1;
            }
            // `$"/users/{id}"` in C#
            if !(l == Lang::Cs && i == s + 1 && c == b'$') {
                out.push(T { k: Tok::Word, s: s as u32, e: i as u32 });
            }
        } else if has(i, b"//") && !matches!(l, Lang::Py | Lang::Rb) || hash && c == b'#' && !(l == Lang::Php && has(i, b"#[")) {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if has(i, b"/*") && !matches!(l, Lang::Py | Lang::Rb) {
            i += 2;
            while i < b.len() && !has(i, b"*/") {
                i += 1;
            }
            i = (i + 2).min(b.len());
        } else if matches!(c, b'"' | b'\'' | b'`') {
            let three = l == Lang::Py && has(i, &[c, c, c]);
            let s = i + if three { 3 } else { 1 };
            let long = three || c == b'`';
            // `'a` in Rust is no text.
            if l == Lang::Rust && c == b'\'' {
                i += if b.get(i + 2) == Some(&b'\'') { 3 } else { 1 };
                continue;
            }
            let raw = l == Lang::Go && c == b'`';
            let mut e = s;
            while e < b.len() && (long || b[e] != b'\n') && !(if three { has(e, &[c, c, c]) } else { b[e] == c }) {
                e += if b[e] == b'\\' && !raw { 2 } else { 1 };
            }
            let e = e.min(b.len());
            let e = (e..=b.len()).find(|x| t.is_char_boundary(*x)).unwrap_or(b.len());
            let before = i.checked_sub(1).map_or(b' ', |x| b[x]);
            let mut holes = c == b'`' && l == Lang::Js && t[s..e].contains("${")
                || l == Lang::Cs && before == b'$'
                || l == Lang::Rb && c == b'"' && t[s..e].contains("#{");
            if l == Lang::Py
                && let Some(p) = out.last().filter(|p: &&T| p.k == Tok::Word && p.e as usize == i && p.e - p.s < 3)
            {
                holes = t[p.s as usize..p.e as usize].contains(['f', 'F']);
                out.pop();
            }
            holes |= l == Lang::Php && c == b'"' && t[s..e].contains('$') || l == Lang::Rust && t[s..e].contains("{}");
            holes |= ["%s", "%d", "%v"].iter().any(|h| t[s..e].contains(h));
            out.push(T { k: if holes { Tok::Holes } else { Tok::Text }, s: s as u32, e: e as u32 });
            i = if e < b.len() && b[e] == c { e + if three { 3 } else { 1 } } else { e };
        } else {
            if !c.is_ascii_whitespace() {
                out.push(T { k: Tok::Mark(c), s: i as u32, e: i as u32 + 1 });
            }
            i += 1;
        }
    }
    out
}

/// `recv.word(args)`, or `@word(args)`, or `@word`.
#[derive(Debug, Clone)]
struct Call {
    /// The whole of `a.b.c`, as tokens.
    words: Vec<usize>,
    /// What it is called on is what this call gives.
    on: Option<usize>,
    /// Tokens of each argument, from and to.
    args: Vec<(usize, usize)>,
    /// Its brackets, or the last word twice.
    open: usize,
    close: usize,
    /// It is a decorator, annotation or attribute.
    marks: bool,
}

/// One source file, as far as addresses are concerned.
struct Src {
    text: String,
    l: Lang,
    t: Vec<T>,
    calls: Vec<Call>,
    lines: Vec<u32>,
}

impl Src {
    fn new(path: &str, text: String) -> Src {
        let l = lang(path);
        let t = tokens(&text, l);
        let lines = std::iter::once(0).chain(text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i as u32 + 1)).collect();
        let mut s = Src { text, l, t, calls: vec![], lines };
        s.calls = s.find_calls();
        s
    }

    fn line(&self, pos: u32) -> u32 {
        self.lines.partition_point(|l| *l <= pos) as u32
    }

    fn is(&self, i: usize, c: u8) -> bool {
        self.t.get(i).is_some_and(|t| t.k == Tok::Mark(c))
    }

    fn s(&self, i: usize) -> &str {
        self.t.get(i).map_or("", |t| &self.text[t.s as usize..t.e as usize])
    }

    fn word(&self, i: usize) -> Option<&str> {
        (self.t.get(i)?.k == Tok::Word).then(|| self.s(i))
    }

    fn quoted(&self, i: usize) -> Option<&str> {
        matches!(self.t.get(i)?.k, Tok::Text | Tok::Holes).then(|| self.s(i))
    }

    fn find_calls(&self) -> Vec<Call> {
        let t = &self.t;
        let mut shut: FxHashMap<usize, usize> = FxHashMap::default();
        let mut open: Vec<usize> = vec![];
        for (i, x) in t.iter().enumerate() {
            match x.k {
                Tok::Mark(b'(' | b'[' | b'{') => open.push(i),
                Tok::Mark(b')' | b']' | b'}') => {
                    if let Some(o) = open.pop() {
                        shut.insert(o, i);
                    }
                }
                _ => {}
            }
        }
        let mut out: Vec<Call> = vec![];
        let mut ends: FxHashMap<usize, usize> = FxHashMap::default();
        for i in 0..t.len() {
            if t[i].k != Tok::Word {
                continue;
            }
            // Past `<T>`, which only types have.
            let mut o = i + 1;
            if self.is(o, b'<') && matches!(self.l, Lang::Js | Lang::Cs | Lang::Java) {
                let end = (o..(o + 200).min(t.len())).scan(0, |d, x| {
                    *d += i32::from(self.is(x, b'<')) - i32::from(self.is(x, b'>'));
                    Some((x, *d))
                });
                if let Some((x, _)) = end.into_iter().find(|(_, d)| *d == 0) {
                    o = x + 1;
                }
            }
            let called = self.is(o, b'(') && shut.contains_key(&o);
            // Back over `a.b::c->d`.
            let (mut words, mut at, mut on) = (vec![i], i, None);
            loop {
                let step = if at > 0 && self.is(at - 1, b'.') {
                    if at > 1 && self.is(at - 2, b'?') { 2 } else { 1 }
                } else if at > 1 && (self.is(at - 1, b':') && self.is(at - 2, b':') || self.is(at - 1, b'>') && self.is(at - 2, b'-')) {
                    2
                } else {
                    break;
                };
                let Some(p) = at.checked_sub(step + 1) else { break };
                if t[p].k == Tok::Word {
                    words.push(p);
                    at = p;
                } else {
                    on = ends.get(&p).copied();
                    break;
                }
            }
            words.reverse();
            let mark = |c: u8| at > 0 && self.is(at - 1, c);
            let marks = match self.l {
                Lang::Js | Lang::Py | Lang::Java => mark(b'@'),
                Lang::Cs => mark(b'[') && !(at > 1 && matches!(t[at - 2].k, Tok::Word)) || mark(b',') && self.in_marks(at),
                Lang::Rust | Lang::Php => mark(b'[') && at > 1 && self.is(at - 2, b'#'),
                _ => false,
            };
            if !called && !marks {
                continue;
            }
            let (mut args, close) = (vec![], if called { shut[&o] } else { i });
            if called {
                let (mut from, mut x) = (o + 1, o + 1);
                while x < close {
                    if let Some(e) = shut.get(&x) {
                        x = *e;
                    } else if self.is(x, b',') {
                        args.push((from, x));
                        from = x + 1;
                    }
                    x += 1;
                }
                if from < close {
                    args.push((from, close));
                }
            }
            ends.insert(close, out.len());
            out.push(Call { words, on, args, open: if called { o } else { i }, close, marks });
        }
        // `a(x).b()`: a call that ends later was met later, so ask again for those not known then.
        out
    }

    /// `[HttpGet, Route("x")]`
    fn in_marks(&self, mut at: usize) -> bool {
        let mut deep = 0;
        while at > 0 {
            at -= 1;
            match self.t[at].k {
                Tok::Mark(b')') => deep += 1,
                Tok::Mark(b'(') if deep > 0 => deep -= 1,
                Tok::Mark(b'[') if deep == 0 => return !(at > 0 && matches!(self.t[at - 1].k, Tok::Word | Tok::Mark(b')' | b']'))),
                Tok::Mark(b'(' | b';' | b'{' | b'}') if deep == 0 => return false,
                _ => {}
            }
        }
        false
    }

    fn last(&self, c: &Call) -> &str {
        self.s(*c.words.last().unwrap())
    }

    /// What it is called on: `app` of `this.app.get()`.
    fn recv(&self, c: &Call) -> &str {
        c.words.len().checked_sub(2).map_or("", |i| self.s(c.words[i])).trim_start_matches('$')
    }

    fn pos(&self, c: &Call) -> u32 {
        self.t[c.words[0]].s
    }

    /// The text that is argument `i`, if it is one.
    fn text_arg(&self, c: &Call, i: usize) -> Option<&str> {
        let (a, b) = *c.args.get(i)?;
        // `value = "/x"`, `path: "/x"`, `{"/x"}` and `r"/x"` come through too.
        let at = (a..b).find(|x| matches!(self.t[*x].k, Tok::Text | Tok::Holes))?;
        let named = at == a + 2 && (self.is(a + 1, b'=') || self.is(a + 1, b':'));
        let raw = at == a + 1 && self.word(a).is_some();
        (b - at == 1 && (at == a || named || raw) || self.l == Lang::Java).then(|| self.s(at))
    }

    /// `prefix="/x"`, `{ prefix: "/x" }`, `'prefix' => '/x'`: the first text after that word.
    fn given(&self, c: &Call, word: &str) -> Option<&str> {
        let i = self.given_at(c, word)?;
        self.quoted(i)
    }

    /// The same, or a mark for the constant that stands there, see [`Find::told`].
    fn given_or(&self, c: &Call, word: &str) -> Option<String> {
        let mut i = self.given_at(c, word)?;
        // `value = ["/x"]` of Kotlin, `value = {"/x"}` of Java
        i += usize::from(self.l == Lang::Java && matches!(self.t[i].k, Tok::Mark(b'[' | b'{')));
        match self.quoted(i) {
            Some(t) => Some(t.to_string()),
            None => self.constant(i, c.close),
        }
    }

    /// `fmt.Sprintf("/{%s}", request.UserID)`
    fn filled(&self, (a, b): (usize, usize)) -> Option<String> {
        let c = self.calls.iter().find(|x| x.words[0] == a && x.close + 1 == b && self.last(x) == "Sprintf")?;
        let said = self.quoted(c.args.first()?.0)?;
        let mut out = String::new();
        for (i, part) in said.split('%').enumerate() {
            if i == 0 {
                out += part;
                continue;
            }
            let name = c.args.get(i).and_then(|x| self.word(x.1 - 1)).unwrap_or("");
            out += &if out.ends_with(['{', ':']) { name.to_string() } else { format!("{{{name}}}") };
            out += part.get(1..).unwrap_or("");
        }
        Some(out)
    }

    fn first_or(&self, c: &Call) -> Option<String> {
        if self.l == Lang::Go
            && let Some(t) = c.args.first().and_then(|a| self.filled(*a))
        {
            return Some(t);
        }
        self.text_arg(c, 0).map(str::to_string).or_else(|| self.sum(*c.args.first()?))
    }

    /// `PREFIX + "/users"`. What is not known is left out at the beginning, where it is mostly
    /// how a program is set up, and stays a hole further on.
    fn sum(&self, (a, b): (usize, usize)) -> Option<String> {
        let (mut parts, mut from, mut deep) = (vec![], a, 0);
        for i in a..b {
            match self.t[i].k {
                Tok::Mark(b'(' | b'[' | b'{') => deep += 1,
                Tok::Mark(b')' | b']' | b'}') => deep -= 1,
                Tok::Mark(b'+') if deep == 0 => {
                    parts.push((from, i));
                    from = i + 1;
                }
                _ => {}
            }
        }
        parts.push((from, b));
        let many = parts.len() > 1;
        let mut out = String::new();
        for (a, b) in parts {
            let whole = |m: &String| m.ends_with(&format!("-{}\u{1}", self.t[b - 1].e));
            if b <= a {
                return None;
            } else if let Some(t) = self.quoted(a).filter(|_| b == a + 1) {
                out += t;
            } else if let Some(m) = self.constant(a, b).filter(whole) {
                out += &m;
            } else if !many {
                return None;
            } else if !out.is_empty() {
                out += "{}";
            }
        }
        Some(out).filter(|o| !o.is_empty())
    }

    /// What a chain says before this call: `g.Group("/users").Use(x)` of `.POST("")`
    fn chained(&self, c: &Call) -> String {
        let (mut out, mut on) = (String::new(), c.on);
        while let Some(o) = on.map(|o| &self.calls[o]) {
            if matches!(self.last(o), "Group" | "PathPrefix" | "MapGroup")
                && let Some(p) = self.first_or(o)
            {
                out = join(&p, &out);
            }
            on = o.on;
        }
        out
    }

    /// `settings.API_PREFIX`: where it is said.
    fn constant(&self, i: usize, end: usize) -> Option<String> {
        self.word(i).filter(|w| !matches!(*w, "async" | "function" | "new" | "None" | "null"))?;
        let mut e = i;
        while e + 2 < end && self.is(e + 1, b'.') && self.word(e + 2).is_some() {
            e += 2;
        }
        Some(format!("\u{1}{}-{}\u{1}", self.t[i].s, self.t[e].e))
    }

    fn given_at(&self, c: &Call, word: &str) -> Option<usize> {
        let i = (c.open + 1..c.close).find(|i| self.s(*i) == word && matches!(self.t[i + 1].k, Tok::Mark(b'=' | b':')))?;
        (i + 1..c.close).find(|x| !matches!(self.t[*x].k, Tok::Mark(b'=' | b':' | b'>')))
    }

    /// `["/a", "/b"]` as the first argument, or after one of these words.
    fn listed(&self, c: &Call, words: &[&str]) -> Vec<String> {
        let at = words.iter().find_map(|w| self.given_at(c, w)).or(c.args.first().map(|a| a.0));
        let Some(at) = at.filter(|a| matches!(self.t[*a].k, Tok::Mark(b'[' | b'{'))) else { return vec![] };
        (at + 1..c.close)
            .take_while(|x| !matches!(self.t[*x].k, Tok::Mark(b']' | b'}')))
            .filter_map(|x| self.quoted(x))
            .map(str::to_string)
            .collect()
    }

    /// `methods=["GET", "POST"]`
    fn verbs(&self, c: &Call, word: &str) -> Vec<String> {
        let Some(i) = self.given_at(c, word) else { return vec![] };
        let list = (i..c.close).take_while(|x| *x == i || !matches!(self.t[*x].k, Tok::Mark(b']' | b')' | b'}')));
        let mut out: Vec<String> = list.filter_map(|x| self.quoted(x).or(self.word(x))).filter_map(verb).map(str::to_string).collect();
        if self.quoted(i).is_some() || self.word(i).is_some_and(|w| verb(w).is_some()) {
            out.truncate(1);
        }
        out
    }

    /// `name = call(..)`, `const name = new call(..)`, `name := a.b(..)`
    fn assigned(&self, all: &[Call], c: &Call) -> Option<&str> {
        let mut c = c;
        while let Some(on) = c.on {
            c = &all[on];
        }
        let mut i = c.words[0];
        while i > 0 && matches!(self.word(i - 1), Some("new" | "await")) {
            i -= 1;
        }
        if i < 2 || !self.is(i - 1, b'=') {
            return None;
        }
        let mut i = i - 2;
        if self.is(i, b':') {
            i = i.checked_sub(1)?;
        }
        // `const app: Express = `
        if i > 1 && self.word(i).is_some() && self.is(i - 1, b':') {
            i -= 2;
        }
        self.word(i).map(|w| w.trim_start_matches('$'))
    }
}

fn verb(w: &str) -> Option<&'static str> {
    Some(match w {
        "get" | "Get" | "GET" => "GET",
        "post" | "Post" | "POST" => "POST",
        "put" | "Put" | "PUT" => "PUT",
        "patch" | "Patch" | "PATCH" => "PATCH",
        "delete" | "Delete" | "DELETE" | "del" => "DELETE",
        "head" | "Head" | "HEAD" => "HEAD",
        "options" | "Options" | "OPTIONS" => "OPTIONS",
        "all" | "All" | "any" | "Any" | "ANY" | "api_route" => "ANY",
        "websocket" => "WS",
        _ => return None,
    })
}

/// A route as one file says it, without what other places put before it.
#[derive(Debug, Clone)]
struct Local {
    verb: String,
    path: String,
    recv: String,
    pos: u32,
    /// Where its handler is said, or `None` for the next definition.
    by: Option<(u32, u32)>,
    /// Name of a method of the class that `by` names.
    method: Option<String>,
    /// Said by a decorator: what stands on the class goes before it.
    marks: bool,
    /// Where it is put on `recv`, when that is another place.
    put: Option<u32>,
    /// A class whose methods `get`, `post`.. answer: Flask-RESTful, and `add_resource`.
    resource: bool,
    /// Django: it is all of a view set, or one of its things.
    view: Option<bool>,
    /// It is there only if its handler is: pages with forms, which not every controller has.
    form: bool,
    /// What `by` says is the function itself.
    inline: bool,
}

/// What puts something before the routes of something else.
#[derive(Debug, Clone)]
struct Mount {
    prefix: String,
    recv: String,
    pos: u32,
    target: Onto,
}

#[derive(Debug, Clone)]
enum Onto {
    /// Whatever is named here.
    Said(u32, u32),
    /// Routes written between here and there.
    Within(u32, u32),
    /// Routes on this name in the same file.
    Var(String),
    /// Go: routes in `add := func(m *Router) { .. }`, wherever that is called.
    Closure(u32, u32),
    /// Django: `include("shop.urls")`
    Module(String),
    /// Whatever is called here gets it as this argument.
    Arg(u32, u32, usize),
}

#[derive(Debug, Default, Clone)]
struct Said {
    routes: Vec<Local>,
    mounts: Vec<Mount>,
    /// Annotations on classes: where, and the address.
    classes: Vec<(u32, String)>,
    /// The same, said inside of the class.
    bases: Vec<(u32, String)>,
    /// Nest: `app.setGlobalPrefix("api")`
    all: Option<String>,
    /// Nest: `app.enableVersioning({ defaultVersion: "1" })`: what stands before a version, and it.
    versions: Option<(String, Option<String>)>,
    /// Nest: `NestFactory.create(..)` is here.
    program: bool,
    /// Nest: `@Version("2")` and `@Controller({ version: "2" })`: where, and which. None is none.
    version: Vec<(u32, Option<String>)>,
    /// Django: `@action(detail=True, methods=["POST"], url_path="x")`: where, how, on one or on all.
    actions: Vec<(u32, String, bool, Option<String>)>,
    /// C#: attributes this file knows nothing of: where, name, and what they are given.
    own: Vec<(u32, String, Vec<String>)>,
}

impl Said {
    /// What of it others can see, to compare two versions of a file.
    fn key(&self) -> Vec<String> {
        let mut v: Vec<String> = self.routes.iter().map(|r| format!("{} {} {}", r.verb, r.path, r.recv)).collect();
        v.extend(self.mounts.iter().map(|m| format!("{} {}", m.prefix, m.recv)));
        v.extend(self.classes.iter().map(|c| c.1.clone()));
        v.extend(self.all.clone());
        v.extend(self.bases.iter().map(|c| c.1.clone()));
        v.extend(self.actions.iter().map(|a| format!("{} {} {:?}", a.1, a.2, a.3)));
        v.extend(self.versions.iter().map(|x| format!("{x:?}")));
        v.extend(self.version.iter().filter_map(|x| x.1.clone()));
        v.sort_unstable();
        v
    }
}

/// Is this the name of something that asks, and does not answer?
fn asks(w: &str) -> bool {
    let w = w.to_ascii_lowercase();
    ["axios", "http", "client", "request", "fetch", "ky", "got", "superagent", "agent", "session", "requests", "httpx"]
        .iter()
        .any(|x| w == *x || w.ends_with(x))
}

fn answers(w: &str) -> bool {
    let w = w.to_ascii_lowercase();
    ["app", "router", "route", "routes", "server", "fastify", "hono", "koa", "express", "blueprint", "bp", "mux"]
        .iter()
        .any(|x| w == *x || w.ends_with(x))
}

/// What a file says of addresses.
fn read(path: &str, src: &Src) -> Said {
    let mut out = Said::default();
    let s = src;
    let is_path = |p: &str| p.starts_with('/') || p.is_empty() || p == "*";
    let span = |(a, b): (usize, usize)| (s.t[a].s, s.t[b - 1].e);
    let django = s.l == Lang::Py && s.text.contains("urlpatterns");
    let axum = s.l == Lang::Rust;
    let feign = s.l == Lang::Java && s.text.contains("@FeignClient");
    let made: FxHashSet<String> = s
        .calls
        .iter()
        .filter(|c| {
            matches!(
                s.last(c),
                "express" | "Router" | "fastify" | "Fastify" | "Hono" | "Koa" | "Elysia" | "OpenAPIHono" | "polka" | "restify"
            )
        })
        .filter_map(|c| s.assigned(&s.calls, c).map(str::to_string))
        .collect();
    for (ix, c) in s.calls.iter().enumerate() {
        let (w, recv, pos) = (s.last(c), s.recv(c), s.pos(c));
        let first = s.text_arg(c, 0);
        let mut route = |verb: &str, path: &str, recv: &str, by: Option<(u32, u32)>, method: Option<String>| {
            let (verb, path, recv) = (verb.to_string(), path.to_string(), recv.to_string());
            out.routes.push(Local {
                verb,
                path,
                recv,
                pos,
                by,
                method,
                marks: c.marks,
                put: None,
                resource: false,
                view: None,
                form: false,
                inline: false,
            });
        };
        let handler = c.args.last().filter(|_| c.args.len() > 1).map(|a| span(*a));
        match s.l {
            Lang::Js => {
                if c.marks {
                    if matches!(w, "Controller" | "Version")
                        && let Some(i) = s.given_at(c, "version").or(c.args.first().map(|a| a.0).filter(|_| w == "Version"))
                    {
                        out.version.push((pos, s.quoted(i).map(str::to_string)));
                    }
                    if w == "Controller" {
                        out.classes
                            .push((pos, s.given_or(c, "path").or(s.first_or(c).filter(|_| !s.is(c.open + 1, b'{'))).unwrap_or_default()));
                    } else if let Some(v) = verb(w).filter(|_| w.starts_with(|c: char| c.is_ascii_uppercase()) && c.words.len() == 1) {
                        let many = s.listed(c, &["path"]);
                        if many.is_empty() {
                            route(v, &s.first_or(c).unwrap_or_default(), "", None, None);
                        } else {
                            many.iter().for_each(|p| route(v, p, "", None, None));
                        }
                    }
                    continue;
                }
                if let Some(v) = verb(w).filter(|_| !w.eq_ignore_ascii_case("any") && (c.words.len() > 1 || c.on.is_some())) {
                    // `router.route("/x").get(a).post(b)`
                    let mut on = c.on;
                    while let Some(o) = on.filter(|o| verb(s.last(&s.calls[*o])).is_some()) {
                        on = s.calls[o].on;
                    }
                    if let Some(o) = on.map(|o| &s.calls[o]).filter(|o| s.last(o) == "route")
                        && let (Some(p), Some(h)) = (s.text_arg(o, 0), c.args.last())
                    {
                        route(v, p, s.recv(o), Some(span(*h)), None);
                    } else if let (Some(p), Some(h)) = (
                        first
                            .map(str::to_string)
                            .filter(|p| is_path(p))
                            .or_else(|| s.first_or(c).filter(|_| first.is_none() && (made.contains(recv) || answers(recv)))),
                        handler,
                    ) {
                        let head = s.text[h.0 as usize..h.1 as usize].trim_start();
                        let inline =
                            head.starts_with("function") || head.starts_with("async") || s.text[h.0 as usize..h.1 as usize].contains("=>");
                        let recv = if recv.is_empty() { c.on.map_or("", |o| root_of(s, o)) } else { recv };
                        // `const app = new Hono().use(x).get("/", h)`
                        let recv = if recv.is_empty() { s.assigned(&s.calls, c).unwrap_or("") } else { recv };
                        let named = || {
                            let w = s.word(c.args.last().unwrap().1 - 1).unwrap_or("");
                            c.args.len() > 2
                                || !w.is_empty()
                                    && [format!("function {w}("), format!("{w} = ("), format!("{w} = async")]
                                        .iter()
                                        .any(|x| s.text.contains(x))
                        };
                        if (made.contains(recv) || answers(recv) || (inline || named()) && !asks(recv))
                            && !head.starts_with('{')
                            && !head.starts_with(['"', '\''])
                        {
                            route(v, &p, recv, Some(h), None);
                        }
                    }
                } else if w == "route" && c.args.len() == 1 && s.is(c.args[0].0, b'{') {
                    if let Some(p) = s.given(c, "url").or(s.given(c, "path")) {
                        let by = s.given_at(c, "handler").map(|i| {
                            let e = c.args[0].1 - 1;
                            (s.t[i].s, if s.word(i).is_some() && !matches!(s.s(i), "async" | "function") { s.t[i].e } else { s.t[e].s })
                        });
                        for v in s.verbs(c, "method") {
                            route(&v, p, recv, by.or(Some((s.t[c.close].s, s.t[c.close].s))), None);
                        }
                    }
                } else if w == "use" || matches!(w, "route" | "mount") && c.args.len() > 1 {
                    let p = first.map(str::to_string).filter(|p| p.starts_with('/')).or_else(|| s.first_or(c).filter(|_| c.args.len() > 1));
                    // `const api = Router().use(users)`
                    let on = if recv.is_empty() { s.assigned(&s.calls, c).unwrap_or("") } else { recv };
                    for a in c.args.iter().skip(usize::from(p.is_some())) {
                        let (a, b) = span(*a);
                        out.mounts.push(Mount { prefix: p.clone().unwrap_or_default(), recv: on.into(), pos, target: Onto::Said(a, b) });
                    }
                } else if w == "prefix" && c.args.len() == 1 && !recv.is_empty() {
                    if let Some(p) = s.first_or(c) {
                        out.mounts.push(Mount { prefix: p, recv: String::new(), pos, target: Onto::Var(recv.into()) });
                    }
                } else if w == "register" && !c.args.is_empty() {
                    let (a, b) = span(c.args[0]);
                    if let Some(p) = s.given_or(c, "prefix") {
                        out.mounts.push(Mount { prefix: p.clone(), recv: recv.into(), pos, target: Onto::Said(a, b) });
                        out.mounts.push(Mount { prefix: p, recv: recv.into(), pos, target: Onto::Within(a, b) });
                    }
                } else if matches!(w, "Router" | "basePath" | "Hono" | "Elysia")
                    && let Some(p) = s.given(c, "prefix").or(first.filter(|_| w == "basePath"))
                    && let Some(v) = s.assigned(&s.calls, c)
                {
                    out.mounts.push(Mount { prefix: p.into(), recv: String::new(), pos, target: Onto::Var(v.into()) });
                } else if w == "setGlobalPrefix" {
                    out.all = first.map(str::to_string);
                } else if recv == "NestFactory" {
                    out.program = true;
                } else if w == "enableVersioning" {
                    let by_address = s.given_at(c, "type").is_none_or(|i| (i..i + 3).any(|x| s.s(x) == "URI"));
                    if by_address {
                        let v = s.given(c, "defaultVersion").map(str::to_string);
                        out.versions = Some((s.given(c, "prefix").unwrap_or("v").to_string(), v));
                    }
                }
            }
            Lang::Py => {
                if c.marks && matches!(w, "action" | "detail_route" | "list_route") && c.words.len() == 1 {
                    let v = s.verbs(c, "methods");
                    let v = if v.is_empty() { "GET".into() } else { v.join("|") };
                    let one = s.given_at(c, "detail").map_or(w == "detail_route", |i| s.s(i) == "True");
                    out.actions.push((pos, v, one, s.given(c, "url_path").map(plain)));
                    continue;
                }
                // Flask-RESTful: `api.add_resource(User, "/users/<id>", ..)`
                if w == "add_resource" && c.args.len() > 1 {
                    for i in 1..c.args.len() {
                        if let Some(p) = s.text_arg(c, i).filter(|p| p.starts_with('/') && c.args[i].1 == c.args[i].0 + 1) {
                            let (verb, path, recv, by) = ("ANY".into(), p.into(), recv.into(), Some(span(c.args[0])));
                            out.routes.push(Local {
                                verb,
                                path,
                                recv,
                                pos,
                                by,
                                method: None,
                                marks: false,
                                put: None,
                                resource: true,
                                view: None,
                                form: false,
                                inline: false,
                            });
                        }
                    }
                    continue;
                }
                // Flask-AppBuilder: `@expose("/<id>", methods=("GET",))`
                if c.marks && w == "expose" && first.is_some() {
                    let v = s.verbs(c, "methods");
                    route(&if v.is_empty() { "GET".into() } else { v.join("|") }, first.unwrap_or(""), "", None, None);
                    continue;
                }
                if c.marks && !recv.is_empty() {
                    let sum = || s.first_or(c).filter(|p| first.is_none() && p.contains('\u{1}'));
                    let said = first.filter(|p| is_path(p)).or(s.given(c, "path").or(s.given(c, "rule")));
                    if let Some(p) = said.map(str::to_string).or_else(sum) {
                        let p = p.as_str();
                        if let Some(v) = verb(w) {
                            route(v, p, recv, None, None);
                        } else if w == "route" {
                            let v = s.verbs(c, "methods");
                            route(&if v.is_empty() { "GET".into() } else { v.join("|") }, p, recv, None, None);
                        }
                    }
                } else if django && matches!(w, "path" | "re_path" | "url") && c.args.len() > 1 {
                    let Some(_) = s.quoted(c.args[0].0).or(first) else { continue };
                    // Texts that follow each other are one.
                    let p: String = (c.args[0].0..c.args[0].1).filter_map(|x| s.quoted(x)).collect();
                    let p = p.as_str();
                    let inner = s.calls.iter().find(|x| x.words[0] >= c.args[1].0 && x.close < c.args[1].1 && s.last(x) == "include");
                    let p = if w == "path" { p.to_string() } else { plain(p) };
                    match inner {
                        Some(i) => {
                            let target = match s.text_arg(i, 0) {
                                Some(m) => Onto::Module(m.into()),
                                None if i.args.is_empty() => continue,
                                None => {
                                    let (a, b) = i.args[0];
                                    // `include(router.urls)`
                                    match (s.word(a), s.is(a + 1, b'.') && s.s(a + 2) == "urls" && b == a + 3) {
                                        (Some(v), true) => Onto::Var(v.into()),
                                        _ => Onto::Said(s.t[a].s, s.t[b - 1].e),
                                    }
                                }
                            };
                            out.mounts.push(Mount { prefix: format!("/{p}"), recv: "urlpatterns".into(), pos, target });
                        }
                        // django-ninja: `path("api/", api.urls)`, here or from another file
                        None if c.args[1].1 == c.args[1].0 + 3 && s.is(c.args[1].0 + 1, b'.') && s.s(c.args[1].0 + 2) == "urls" => {
                            let a = c.args[1].0;
                            let (prefix, recv) = (format!("/{p}"), String::from("urlpatterns"));
                            for target in [Onto::Var(s.s(a).into()), Onto::Said(s.t[a].s, s.t[a].e)] {
                                out.mounts.push(Mount { prefix: prefix.clone(), recv: recv.clone(), pos, target });
                            }
                        }
                        None => route("ANY", &format!("/{p}"), "urlpatterns", Some(span(c.args[1])), None),
                    }
                } else if w == "register" && django && c.args.len() > 1 {
                    let Some(p) = first else { continue };
                    let p = format!("/{}/", plain(p).trim_matches('/')).replace("//", "/");
                    for (path, one) in [(p.clone(), false), (format!("{p}{{pk}}/"), true)] {
                        let (recv, by) = (recv.to_string(), Some(span(c.args[1])));
                        let verb = "ANY".to_string();
                        out.routes.push(Local {
                            verb,
                            path,
                            recv,
                            pos,
                            by,
                            method: None,
                            marks: false,
                            put: None,
                            resource: false,
                            view: Some(one),
                            form: false,
                            inline: false,
                        });
                    }
                } else if matches!(w, "include_router" | "register_blueprint") && !c.args.is_empty() {
                    let (a, b) = span(c.args[0]);
                    // What Flask is told here stands instead of what the blueprint says.
                    let instead = s.given_or(c, "url_prefix").map(|p| format!("\u{2}{p}"));
                    let p = instead.or(s.given_or(c, "prefix")).unwrap_or_default();
                    out.mounts.push(Mount { prefix: p, recv: recv.into(), pos, target: Onto::Said(a, b) });
                } else if django
                    && w.ends_with("Router")
                    && c.args.len() > 1
                    && let (Some(p), Some(v)) = (s.text_arg(c, 1), s.assigned(&s.calls, c))
                {
                    // `NestedSimpleRouter(router, "users", lookup="user")`
                    let of = s.given(c, "lookup").unwrap_or("nested");
                    let p = format!("/{}/{{{of}_pk}}", plain(p).trim_matches('/')).replace("//", "/");
                    let recv = format!("{}\u{3}", s.word(c.args[0].0).unwrap_or(""));
                    out.mounts.push(Mount { prefix: p, recv, pos, target: Onto::Var(format!("{v}\u{3}")) });
                } else if (w.ends_with("Router") || w.ends_with("Blueprint"))
                    && let Some(p) = s.given_or(c, "prefix").or(s.given_or(c, "url_prefix"))
                    && let Some(v) = s.assigned(&s.calls, c)
                {
                    out.mounts.push(Mount { prefix: p, recv: String::new(), pos, target: Onto::Var(v.into()) });
                } else if let (Some(p), true) = (first.filter(|p| p.starts_with('/')), c.args.len() > 1) {
                    let at = |k: &str| s.given_at(c, k).map(|i| (s.t[i].s, s.t[c.close - 1].e));
                    let more = || {
                        let v = s.verbs(c, "methods");
                        if v.is_empty() { "GET".to_string() } else { v.join("|") }
                    };
                    match w {
                        "add_url_rule" => route(&more(), p, recv, at("view_func").or(handler), None),
                        "add_api_route" | "add_route" | "Route" => route(&more(), p, recv, at("endpoint").or(Some(span(c.args[1]))), None),
                        "mount" => {
                            let (a, b) = span(c.args[1]);
                            out.mounts.push(Mount { prefix: p.into(), recv: recv.into(), pos, target: Onto::Said(a, b) });
                        }
                        _ => {
                            let v = w.strip_prefix("add_").or((recv == "web").then_some(w)).and_then(verb);
                            if let Some(v) = v {
                                route(v, p, "", handler, None);
                            }
                        }
                    }
                }
            }
            Lang::Java if feign => {}
            Lang::Java => {
                if !c.marks {
                    continue;
                }
                let named = (c.open..c.close).any(|i| s.is(i, b'='));
                let p = s
                    .given_or(c, "value")
                    .or(s.given_or(c, "path"))
                    .or(s.first_or(c).filter(|_| !named || c.args[0].1 == c.args[0].0 + 1))
                    .unwrap_or_default();
                let p = p.as_str();
                // `@GetMapping("/a", "/b")`, `value = ["/a", "/b"]`
                let more: Vec<String> = s.listed(c, &["value", "path"]).into_iter().skip(1).collect();
                match w {
                    "RequestMapping" => {
                        let v = s.verbs(c, "method");
                        let v = if v.is_empty() {
                            // `method = RequestMethod.POST`
                            (c.open..c.close)
                                .filter(|i| s.s(*i) == "RequestMethod")
                                .filter_map(|i| verb(s.s(i + 2)))
                                .collect::<Vec<_>>()
                                .join("|")
                        } else {
                            v.join("|")
                        };
                        out.classes.push((pos, p.into()));
                        route(if v.is_empty() { "ANY" } else { &v }, p, "", None, None);
                    }
                    "Path" => {
                        out.classes.push((pos, p.into()));
                        // `@GET @Path("/x")`, in either order, on one method.
                        let near =
                            |x: &&Call| x.marks && s.t[x.open].s.abs_diff(pos) < 400 && verb(s.last(x)).is_some() && s.last(x).len() > 2;
                        let line = s.line(pos);
                        let v = s
                            .calls
                            .iter()
                            .filter(near)
                            .min_by_key(|x| s.line(s.pos(x)).abs_diff(line))
                            .filter(|x| s.line(s.pos(x)).abs_diff(line) < 5);
                        if let Some(v) = v.and_then(|x| verb(s.last(x))) {
                            route(v, p, "", None, None);
                        }
                    }
                    _ => {
                        if let Some(v) = w.strip_suffix("Mapping").and_then(verb) {
                            route(v, p, "", None, None);
                            more.iter().for_each(|p| route(v, p, "", None, None));
                        }
                    }
                }
            }
            Lang::Cs => {
                if c.marks {
                    if matches!(w, "ApiVersion" | "MapToApiVersion") {
                        out.version.push((pos, first.map(|v| v.trim_end_matches(".0").to_string())));
                    } else if w == "Route" || w == "RoutePrefix" {
                        out.classes.push((pos, s.first_or(c).unwrap_or_default()));
                    } else if let Some(v) = w.strip_prefix("Http").and_then(verb) {
                        route(v, &s.first_or(c).unwrap_or_default(), "", None, None);
                    } else if !matches!(
                        w,
                        "ApiController" | "Authorize" | "Fact" | "Theory" | "InlineData" | "FromBody" | "FromQuery" | "FromRoute"
                    ) {
                        let given = c.args.iter().map(|a| {
                            let whole = &s.text[s.t[a.0].s as usize..s.t[a.1 - 1].e as usize];
                            if a.1 > a.0 + 1 && whole.contains('"') || s.t[a.0].k == Tok::Holes {
                                // `$"{Constants.Item}/x"`, see [`Attributes::worth`]
                                let text = s.text.get((s.t[a.0].s as usize).saturating_sub(2)..).filter(|t| t.starts_with("$\""));
                                return text.map_or(whole.to_string(), |t| format!("{}\"", &t[..whole.len() + 2]));
                            }
                            let said = whole.trim_matches('"');
                            let named = said.contains('.') && s.word(a.0).is_some_and(|w| w.starts_with(char::is_uppercase));
                            s.constant(a.0, a.1).filter(|_| named).unwrap_or(said.to_string())
                        });
                        out.own.push((pos, w.trim_end_matches("Attribute").to_string(), given.collect()));
                    }
                } else if let (Some(v), Some(p), Some(h)) = (w.strip_prefix("Map").and_then(verb), first, handler) {
                    route(
                        v,
                        &join(&s.chained(c), p),
                        if recv.is_empty() { c.on.map_or("", |o| root_of(s, o)) } else { recv },
                        Some(h),
                        None,
                    );
                } else if w == "MapGroup"
                    && let (Some(p), Some(v)) = (first, s.assigned(&s.calls, c))
                {
                    out.mounts.push(Mount { prefix: p.into(), recv: recv.into(), pos, target: Onto::Var(v.into()) });
                }
            }
            Lang::Go => {
                // `r.Match([]string{"GET", "HEAD"}, "/health", h)`
                if w == "Match" && c.args.len() > 2 {
                    let v: Vec<&str> = (c.args[0].0..c.args[0].1).filter_map(|i| s.quoted(i)).filter_map(verb).collect();
                    if let (Some(p), false) = (s.text_arg(c, 1), v.is_empty()) {
                        route(&v.join("|"), &join(&s.chained(c), p), recv, handler, None);
                    }
                    continue;
                }
                // `r.Method("GET", "/x", h)`, `r.Methods("GET, HEAD", "/x", h)`
                if matches!(w, "Method" | "Methods" | "MethodFunc" | "Handle" | "HandleFunc" | "Add")
                    && c.args.len() > 2
                    && let Some(p) = s.text_arg(c, 1).filter(|p| p.starts_with('/')).map(str::to_string).or(s.filled(c.args[1]))
                {
                    let said = s.quoted(c.args[0].0).unwrap_or(s.s(c.args[0].1 - 1).trim_start_matches("Method"));
                    let v: Vec<&str> = said.split([',', ' ']).filter_map(verb).collect();
                    if !v.is_empty() {
                        route(&v.join("|"), &join(&s.chained(c), &p), recv, handler, None);
                        continue;
                    }
                }
                // Beego: `web.Router("/api/login", &controllers.Api{}, "GET,POST:Login")`
                if w == "Router" && c.args.len() > 1 && first.is_some_and(|p| p.starts_with('/')) {
                    let (p, by) = (first.unwrap_or(""), Some(span(c.args[1])));
                    let said: Vec<&str> = s.text_arg(c, 2).map_or(vec![], |t| t.split(';').collect());
                    for one in &said {
                        let Some((v, m)) = one.split_once(':') else { continue };
                        let v: Vec<&str> = v.split(',').filter_map(|v| if v == "*" { Some("ANY") } else { verb(v.trim()) }).collect();
                        route(&v.join("|"), p, recv, by, Some(m.trim().to_string()));
                    }
                    if said.is_empty() {
                        route("ANY", p, recv, by, None);
                    }
                    continue;
                }
                // `r.Combo("/x").Get(a).Post(b)`, `r.Methods("GET").Path("/x").Handler(h)`
                if let Some(on) = c.on.filter(|_| !c.args.is_empty()) {
                    let mut chain = vec![];
                    let mut at = Some(on);
                    while let Some(o) = at {
                        chain.push(&s.calls[o]);
                        at = s.calls[o].on;
                    }
                    let of = |w: &str| chain.iter().find(|x| s.last(x) == w);
                    let last = c.args.last().map(|a| span(*a));
                    let on = chain.last().map_or("", |x| s.recv(x));
                    if let (Some(v), Some(p)) = (verb(w), of("Combo").and_then(|x| s.first_or(x))) {
                        route(v, &p, on, last, None);
                        continue;
                    }
                    if matches!(w, "Handler" | "HandlerFunc")
                        && let Some(p) = of("Path").and_then(|x| s.first_or(x))
                    {
                        let v = of("Methods").map_or(vec![], |m| m.args.clone());
                        let v: Vec<&str> = v.iter().filter_map(|a| verb(s.s(a.1 - 1).trim_start_matches("Method"))).collect();
                        let v = if v.is_empty() { "ANY".to_string() } else { v.join("|") };
                        if p.starts_with('/') {
                            route(&v, &join(&s.chained(c), &p), on, last, None);
                            continue;
                        }
                    }
                }
                let Some(p) = s.first_or(c) else { continue };
                // `cache.Delete(key)` is no address.
                // `r.GET(ClientsPath, h.list)`
                let loud = verb(w).is_some() && w.len() > 2 && w.chars().all(|c| c.is_ascii_uppercase()) && c.args.len() > 1;
                if first.is_none() && !p.contains(['/', '{']) && !answers(recv) && !loud || recv.is_empty() && c.on.is_none() {
                    continue;
                }
                let p = p.as_str();
                // `mux.HandleFunc("GET /users/{id}", h)`
                let (said, p) = match p.split_once(' ') {
                    Some((v, p)) => (verb(v), p),
                    None => (None, p),
                };
                // Gin takes `"version"` as well.
                let bare = verb(w).is_some() && w.len() > 2 && w.chars().all(|c| c.is_ascii_uppercase()) && !p.contains([' ', ':']);
                if !is_path(p) && !p.starts_with('\u{1}') && !bare {
                    continue;
                }
                let p = &join(&s.chained(c), p);
                let on = if recv.is_empty() { c.on.map_or("", |o| root_of(s, o)) } else { recv };
                match w {
                    "HandleFunc" | "Handle" | "Handler" | "HandlerFunc" if handler.is_some() => {
                        let next = s.calls.iter().find(|x| x.on == Some(ix) && s.last(x) == "Methods");
                        let v: Vec<&str> =
                            next.iter().flat_map(|m| m.args.iter().filter_map(|a| verb(s.s(a.1 - 1).trim_matches('"')))).collect();
                        let v = if v.is_empty() { said.unwrap_or("ANY").to_string() } else { v.join("|") };
                        route(&v, p, on, handler, None);
                    }
                    "Group" | "PathPrefix" | "Route" | "Mount" => {
                        let mut push = |target| out.mounts.push(Mount { prefix: p.into(), recv: on.into(), pos, target });
                        if let Some(v) = s.assigned(&s.calls, c) {
                            push(Onto::Var(v.into()));
                        }
                        if let Some((a, b)) = handler {
                            // `m.Group("/x", func() { .. }, middleware)`
                            push(Onto::Within(span(c.args[1]).0, b));
                            if let Some(inside) = s.word(c.args[1].0).filter(|w| *w != "func").and_then(|w| closure(s, w)) {
                                push(inside);
                            }
                            push(Onto::Said(a, b));
                        }
                        // `users.Register(v1.Group("/users"))`
                        let around = s.calls.iter().find_map(|x| {
                            let i = x.args.iter().position(|a| a.0 == c.words[0] && a.1 == c.close + 1)?;
                            Some((x, i))
                        });
                        if let Some((x, i)) = around {
                            let l = *x.words.last().unwrap();
                            push(Onto::Arg(s.t[l].s, s.t[l].e, i));
                        }
                    }
                    _ => {
                        if let (Some(v), Some(h)) = (verb(w), handler)
                            && !matches!(on, "http" | "resty")
                        {
                            route(v, p, on, Some(h), None);
                        }
                    }
                }
            }
            Lang::Php => {
                if c.marks && w == "Route" {
                    let p = s.given(c, "path").or(first).unwrap_or("");
                    let v = s.verbs(c, "methods");
                    out.classes.push((pos, p.into()));
                    route(&if v.is_empty() { "ANY".into() } else { v.join("|") }, p, "", None, None);
                    continue;
                }
                let laravel = s.s(c.words[0]) == "Route" || c.on.is_some_and(|o| s.s(s.calls[first_of(s, o)].words[0]) == "Route");
                if laravel {
                    let to = |i: usize| -> (Option<(u32, u32)>, Option<String>) {
                        let Some(a) = c.args.get(i) else { return (None, None) };
                        let last = s.quoted(a.1 - 1).or(s.quoted(a.1.saturating_sub(2)));
                        (Some(span(*a)), last.map(|m| m.rsplit('@').next().unwrap_or(m).to_string()))
                    };
                    let path = |p: &str| format!("/{}", p.trim_matches('/'));
                    match (w, first) {
                        ("match", _) if c.args.len() > 2 => {
                            let v: Vec<&str> = (c.args[0].0..c.args[0].1).filter_map(|i| s.quoted(i)).filter_map(verb).collect();
                            if let Some(p) = s.text_arg(c, 1) {
                                let (by, m) = to(2);
                                route(&v.join("|"), &path(p), "Route", by, m);
                            }
                        }
                        ("resource" | "apiResource", Some(p)) => {
                            // `->only(['index', 'show'])` after it
                            let then = |w: &str| -> Vec<&str> {
                                let mut at = ix;
                                while let Some(x) = s.calls.iter().position(|x| x.on == Some(at)) {
                                    if s.last(&s.calls[x]) == w {
                                        return (s.calls[x].open..s.calls[x].close).filter_map(|i| s.quoted(i)).collect();
                                    }
                                    at = x;
                                }
                                vec![]
                            };
                            if let Some(by) = to(1).0 {
                                more::crud(&mut out, p, pos, by, w == "resource", &then("only"), &then("except"));
                            }
                        }
                        ("group", _) => {
                            // What was said before it: `Route::middleware(..)->prefix("x")->group(..)`
                            let mut p = s.given(c, "prefix").map(path).unwrap_or_default();
                            let mut on = c.on;
                            while let Some(o) = on {
                                if s.last(&s.calls[o]) == "prefix"
                                    && let Some(x) = s.text_arg(&s.calls[o], 0)
                                {
                                    p = path(x) + &p;
                                }
                                on = s.calls[o].on;
                            }
                            if let Some(a) = c.args.last().map(|a| span(*a)) {
                                out.mounts.push(Mount { prefix: p, recv: "Route".into(), pos, target: Onto::Within(a.0, a.1) });
                            }
                        }
                        (_, Some(p)) if c.args.len() > 1 => {
                            if let Some(v) = verb(w) {
                                let (by, m) = to(1);
                                route(v, &path(p), "Route", by, m);
                            }
                        }
                        _ => {}
                    }
                } else if let (Some(v), Some(p), Some(h)) = (verb(w), first.filter(|p| p.starts_with('/')), handler)
                    && answers(recv)
                {
                    route(v, p, recv, Some(h), None);
                }
            }
            Lang::Rust if axum => {
                if c.marks && w == "path" && c.words.len() > 1 {
                    // `#[utoipa::path(get, path = "/users")]`, and then `routes!(users)`
                    if let (Some(v), Some(p)) = (c.args.first().and_then(|a| verb(s.s(a.0))), s.given(c, "path")) {
                        route(v, p, "\u{4}", None, None);
                    }
                    continue;
                }
                if c.marks {
                    if let (Some(v), Some(p)) = (verb(w), first) {
                        route(v, p, "", None, None);
                    }
                    continue;
                }
                let Some(p) = first else { continue };
                // `web::scope("/x").route("/y", ..)`: what the chain began with.
                let on = if recv.is_empty() { c.on.map_or("", |o| root_of(s, o)) } else { recv };
                match w {
                    "route" if c.args.len() > 1 => {
                        let (a, b) = c.args[1];
                        for x in s.calls.iter().filter(|x| x.words[0] >= a && x.close < b) {
                            let to = s.calls.iter().find(|y| y.on.is_some_and(|o| std::ptr::eq(&s.calls[o], x)) && s.last(y) == "to");
                            let deep = s.t[a..x.words[0]].iter().fold(0, |d, t| {
                                d + i32::from(matches!(t.k, Tok::Mark(b'(' | b'{'))) - i32::from(matches!(t.k, Tok::Mark(b')' | b'}')))
                            });
                            if let (Some(v), 0) = (verb(s.last(x)), deep)
                                && let Some(h) = x.args.first().or(to.and_then(|t| t.args.first()))
                            {
                                route(v, p, on, Some(span(*h)), None);
                            }
                        }
                    }
                    "nest" | "mount" | "nest_service" if c.args.len() > 1 => {
                        let (a, b) = span(c.args[1]);
                        for target in [Onto::Within(a, b), Onto::Said(a, b)] {
                            out.mounts.push(Mount { prefix: p.into(), recv: on.into(), pos, target });
                        }
                    }
                    "scope" => {
                        // Everything the chain goes on with, up to the end of the argument it is.
                        let mut end = c.close;
                        while let Some(x) = s.calls.iter().position(|x| x.on.is_some_and(|o| s.calls[o].close == end)) {
                            end = s.calls[x].close;
                        }
                        let (a, b) = (s.t[c.close].e, s.t[end].e);
                        for target in [Onto::Within(a, b), Onto::Said(a, b)] {
                            out.mounts.push(Mount { prefix: p.into(), recv: String::new(), pos, target });
                        }
                    }
                    "resource" => {
                        let chain: Vec<&Call> = s.calls.iter().filter(|x| x.on == Some(ix) && s.last(x) == "route").collect();
                        for x in chain {
                            let inner = s.calls.iter().filter(|y| y.words[0] > x.open && y.close < x.close);
                            let v = inner.clone().find_map(|y| verb(s.last(y))).unwrap_or("ANY");
                            if let Some(h) = inner.clone().find(|y| s.last(y) == "to").and_then(|y| y.args.first()) {
                                route(v, p, "", Some(span(*h)), None);
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    // Flask-AppBuilder: `resource_name = "chart"`, `route_base = "/x"` in a class.
    if s.l == Lang::Py && s.text.contains("@expose") {
        for i in 1..s.t.len().saturating_sub(2) {
            if !s.is(i + 1, b'=') {
                continue;
            }
            match (s.s(i), s.quoted(i + 2)) {
                ("resource_name", Some(n)) => out.bases.push((s.t[i].s, format!("/api/v1/{n}"))),
                ("route_base", Some(n)) => out.bases.push((s.t[i].s, n.to_string())),
                _ => {}
            }
        }
    }
    if s.l == Lang::Go {
        // `c.Get(base+"/labels?scope=g", &labels)` asks, and so does all else on `c` here.
        let asking = |c: &&Call| {
            let Some(&(a, b)) = c.args.first() else { return false };
            let query = (a..b).filter_map(|i| s.quoted(i)).any(|t| t.split_once('?').is_some_and(|x| x.1.contains('=')));
            let fills = c.args.len() > 1 && c.args.last().is_some_and(|&(a, b)| b == a + 2 && s.is(a, b'&'));
            verb(s.last(c)).is_some() && (query || fills)
        };
        let clients: FxHashSet<&str> = s.calls.iter().filter(asking).map(|c| s.recv(c)).filter(|r| !r.is_empty()).collect();
        out.routes.retain(|r| !clients.contains(r.recv.as_str()));
        out.routes.extend(tables(s));
    }
    more::read(path, s, &mut out);
    // Laravel puts `/api` before what is in this file.
    if s.l == Lang::Php && path.ends_with("routes/api.php") {
        out.mounts.push(Mount { prefix: "/api".into(), recv: String::new(), pos: 0, target: Onto::Var("Route".into()) });
    }
    out
}

/// Go: `for _, r := range routes { api.Handle(r.Path, r.Handler) }`, and what is in `routes`.
fn tables(s: &Src) -> Vec<Local> {
    let mut out = vec![];
    let loops = (3..s.t.len()).filter(|i| s.s(*i) == "range" && s.is(i - 1, b'=') && s.word(i + 1).is_some());
    for i in loops {
        let (Some(each), Some(open)) = (s.word(i - 3), (i..(i + 12).min(s.t.len())).find(|x| s.is(*x, b'{'))) else { continue };
        let list = s.s(open - 1);
        // It is put on a router: `api.X(each.Path)`
        let puts = s.calls.iter().find(|c| {
            c.words[0] > open
                && c.words[0] < open + 60
                && c.args.iter().any(|a| s.s(a.0) == each && s.is(a.0 + 1, b'.'))
                && matches!(s.last(c), "Path" | "Handle" | "HandleFunc" | "Method" | "MethodFunc" | "Add" | "Match")
        });
        let Some(c) = puts else { continue };
        let root = c.on.map_or(s.recv(c), |o| s.recv(&s.calls[first_of(s, o)]));
        // The last `routes := ..{` before it, else any.
        let begins = |x: &usize| s.s(*x) == list && (s.is(x + 1, b':') && s.is(x + 2, b'=') || s.is(x + 1, b'='));
        let Some(from) = (0..i).rev().find(begins).or((i..s.t.len()).find(begins)) else { continue };
        let Some(from) = (from..s.t.len()).find(|x| s.is(*x, b'{') && !matches!(s.s(x - 1), "struct" | "interface")) else { continue };
        let (mut deep, mut at, mut one) = (0, from, None);
        while at < s.t.len() {
            match s.t[at].k {
                Tok::Mark(b'{') => {
                    deep += 1;
                    if deep == 2 {
                        one = Some(at);
                    }
                }
                Tok::Mark(b'}') => {
                    deep -= 1;
                    if deep == 1
                        && let Some(o) = one.take()
                        && let Some(p) = (o..at).filter_map(|x| s.quoted(x)).find(|t| t.starts_with('/'))
                    {
                        let v = (o..at).find_map(|x| {
                            let w = s.quoted(x).or(s.word(x).filter(|w| w.starts_with("Method") && w.len() > 6))?;
                            verb(w.trim_start_matches("Method"))
                        });
                        // The last thing in it, past its name.
                        let mut d = 0;
                        let comma = (o + 1..at - 1).rev().find(|x| {
                            match s.t[*x].k {
                                Tok::Mark(b')' | b'}' | b']') => d += 1,
                                Tok::Mark(b'(' | b'{' | b'[') => d -= 1,
                                Tok::Mark(b',') => return d == 0,
                                _ => {}
                            }
                            false
                        });
                        let a = comma.map_or(o + 1, |x| x + 1);
                        out.push(Local {
                            verb: v.unwrap_or("ANY").into(),
                            path: p.into(),
                            recv: root.into(),
                            pos: s.t[o].s,
                            by: Some((s.t[a.min(at - 1)].s, s.t[at - 1].e)),
                            method: None,
                            marks: false,
                            put: Some(s.pos(c)),
                            resource: false,
                            view: None,
                            form: false,
                            inline: false,
                        });
                    }
                    if deep == 0 {
                        break;
                    }
                }
                _ => {}
            }
            at += 1;
        }
    }
    out
}

/// Go: from where to where `name := func(..) { .. }` goes.
fn closure(s: &Src, name: &str) -> Option<Onto> {
    let i = (3..s.t.len())
        .find(|i| s.s(*i) == "func" && s.is(i - 1, b'=') && s.s(i - if s.is(i - 2, b':') { 3 } else { 2 }) == name && s.is(i + 1, b'('))?;
    let mut deep = 0;
    let end = (i..s.t.len()).find(|x| {
        match s.t[*x].k {
            Tok::Mark(b'{') => deep += 1,
            Tok::Mark(b'}') => {
                deep -= 1;
                return deep == 0;
            }
            _ => {}
        }
        false
    })?;
    Some(Onto::Closure(s.t[i].s, s.t[end].e))
}

/// `v1 := r.Group("/v1")`, and then `users.Register(v1)`
fn handed_on(s: &Src, names: &FxHashSet<&str>) -> Vec<Mount> {
    let mut out = vec![];
    for c in s.calls.iter().filter(|c| !c.marks && !names.is_empty()) {
        for (i, a) in c.args.iter().enumerate().filter(|(_, a)| a.1 == a.0 + 1) {
            if let Some(v) = s.word(a.0).map(|w| w.trim_start_matches('$')).filter(|w| names.contains(w)) {
                let l = s.t[*c.words.last().unwrap()];
                let inside = Some(s.last(c)).filter(|_| s.l == Lang::Go && c.words.len() == 1).and_then(|w| closure(s, w));
                let target = inside.unwrap_or(Onto::Arg(l.s, l.e, i));
                out.push(Mount { prefix: String::new(), recv: v.into(), pos: s.pos(c), target });
            }
        }
    }
    out
}

fn first_of(s: &Src, mut o: usize) -> usize {
    while let Some(x) = s.calls[o].on {
        o = x;
    }
    o
}

/// `app` of `app.get(..).get(..)`
fn root_of(s: &Src, o: usize) -> &str {
    let c = &s.calls[first_of(s, o)];
    if c.words.len() > 1 { s.recv(c) } else { "" }
}

/// `^users/(?P<id>[^/]+)/$` as `users/{id}/`
fn plain(p: &str) -> String {
    let (mut out, mut deep, mut group) = (String::new(), 0, String::new());
    let mut esc = false;
    for c in p.chars() {
        match c {
            '\\' if !esc => {
                esc = true;
                continue;
            }
            '(' if !esc => {
                deep += 1;
                if deep == 1 {
                    group.clear();
                    continue;
                }
            }
            ')' if !esc => {
                deep -= 1;
                if deep == 0 {
                    let n = group.split_once('<').and_then(|x| x.1.split_once('>')).map_or("", |x| x.0);
                    let _ = write!(out, "{{{n}}}");
                    continue;
                }
            }
            '^' | '$' if deep == 0 && !esc => continue,
            _ => {}
        }
        esc = false;
        if deep > 0 { group.push(c) } else { out.push(c) }
    }
    out.replace("/?", "/")
}

#[derive(Debug, Clone)]
pub struct Route {
    /// `GET`, `GET|POST` or `ANY`.
    pub verb: String,
    pub path: String,
    pub file: u32,
    pub line: u32,
    pub by: Option<Gid>,
    /// A handler written in place: what it calls.
    pub calls: Vec<Gid>,
}

/// Code that names an address.
#[derive(Debug, Clone)]
pub struct Asked {
    pub path: String,
    pub verb: Option<&'static str>,
    pub file: u32,
    pub line: u32,
    /// It is what a call is given that fetches, and not only a text.
    pub sent: bool,
    /// Something not known stands before it: `` `${BASE}/users` ``, or what `api.get()` adds.
    loose: bool,
}

pub struct Web {
    pub routes: Vec<Route>,
    pub asked: Vec<Asked>,
}

fn segments(p: &str) -> Vec<&str> {
    p.split('/').filter(|s| !s.is_empty()).collect()
}

fn is_hole(s: &str) -> bool {
    s.starts_with(':') || s.contains(['{', '<', '[', '(', '$', '%']) || s == "*"
}

fn takes_rest(s: &str) -> bool {
    s.contains("...") || s.contains('*') || s.contains("path:") || s.starts_with("{proxy+")
}

/// How well does a route answer to an address: `None`, or how many words of it agree.
fn fits(route: &str, asked: &str) -> Option<usize> {
    let (r, a) = (segments(route), segments(asked));
    let mut n = 0;
    for (i, s) in r.iter().enumerate() {
        if takes_rest(s) {
            return (a.len() >= i).then_some(n);
        }
        let x = a.get(i)?;
        if is_hole(s) {
            continue;
        }
        if is_hole(x) || s != x {
            return None;
        }
        n += 1;
    }
    (r.len() == a.len()).then_some(n)
}

/// `/users/` and `/users/{id}` with every name of a hole left out.
fn shape(p: &str) -> String {
    segments(p).iter().map(|s| if is_hole(s) { "/{}" } else { "/" }.to_string() + if is_hole(s) { "" } else { s }).collect()
}

fn verbs_meet(route: &str, asked: Option<&str>) -> bool {
    asked.is_none_or(|a| route == "ANY" || route == "WS" || route.split('|').any(|v| v == a || v == "GET" && a == "HEAD"))
}

impl Web {
    /// The routes that answer to it: the most telling ones.
    pub fn answer(&self, a: &Asked) -> Vec<usize> {
        let ends = |r: &str| {
            let (r, x) = (segments(r), segments(&a.path));
            (a.loose && a.sent && r.len() > x.len() && r.len() - x.len() < 4)
                .then(|| fits(&r[r.len() - x.len()..].join("/"), &a.path).filter(|n| *n > 0))
                .flatten()
        };
        let mut all: Vec<(usize, usize)> = vec![];
        for exact in [true, false] {
            for (i, r) in self.routes.iter().enumerate().filter(|(_, r)| verbs_meet(&r.verb, a.verb)) {
                let n =
                    if exact { fits(&r.path, &a.path).filter(|n| *n > 0 || a.sent && segments(&a.path).is_empty()) } else { ends(&r.path) };
                all.extend(n.map(|n| (n, i)));
            }
            if !all.is_empty() {
                break;
            }
        }
        let most = all.iter().map(|x| x.0).max().unwrap_or(0);
        all.retain(|x| x.0 == most);
        // In a collection of programs, `/` is everybody's.
        if all.len() > 4 && most == 0 {
            all.clear();
        }
        all.into_iter().map(|x| x.1).collect()
    }
}

/// Every address of the project. `text` gives a file's text where it is not the one on disk.
pub fn web(p: &Project, g: &Graph, text: &(dyn Fn(&str) -> Option<String> + Sync)) -> Web {
    let read_one = |path: &str| {
        text(path).unwrap_or_else(|| String::from_utf8_lossy(&std::fs::read(p.root.join(path)).unwrap_or_default()).into_owned())
    };
    let mut all: Vec<(Src, Said)> = p
        .own()
        .par_iter()
        .map(|f| {
            let t = read_one(&f.path);
            // Without a slash after a quote or a mark of a framework there is nothing to find.
            let hints = [
                "\"/",
                "'/",
                "`",
                "://",
                "urlpatterns",
                "Mapping",
                "Controller",
                "Route",
                "Get(",
                "include_router",
                "Handle",
                "setGlobalPrefix",
                "register",
                "@action",
                "@expose",
                "utoipa",
                "enableVersioning",
                "ApiVersion",
                "@Path",
                "@GET",
                "@POST",
                ".use(",
                ".prefix(",
            ];
            let t = if hints.iter().any(|h| t.contains(h)) { t } else { String::new() };
            let s = Src::new(&f.path, t);
            let said = read(&f.path, &s);
            (s, said)
        })
        .collect();
    let made = Attributes::of(p, g, &all);
    if !made.0.is_empty() {
        let own: Vec<_> = all.iter_mut().map(|(_, said)| std::mem::take(&mut said.own)).collect();
        for (f, own) in own.into_iter().enumerate() {
            for (pos, name, given) in own {
                let given: Vec<String> =
                    given.into_iter().map(|t| if t.contains('"') { made.worth(g, &all, &t, &|_| None) } else { t }).collect();
                let says = made.says(g, &all, &name, &given, 0);
                let said = &mut all[f].1;
                match says {
                    Some((Some(verb), path)) => {
                        said.routes.push(Local {
                            verb,
                            path,
                            recv: String::new(),
                            pos,
                            by: None,
                            method: None,
                            marks: true,
                            put: None,
                            resource: false,
                            view: None,
                            form: false,
                            inline: false,
                        });
                    }
                    Some((None, path)) => said.classes.push((pos, path)),
                    None => {}
                }
            }
        }
    }
    // Names of routers, those of a whole package in Go.
    let var = |m: &Mount| match &m.target {
        Onto::Var(v) => Some(v.clone()),
        Onto::Within(..) if !m.recv.is_empty() => Some(m.recv.clone()),
        _ => None,
    };
    let place = |f: usize| -> (&str, usize) {
        let path = p.files[f].path.as_str();
        if path.ends_with(".go") { (path.rsplit_once('/').map_or("", |x| x.0), 0) } else { (path, 1) }
    };
    let mut names: FxHashMap<(&str, usize), Vec<String>> = FxHashMap::default();
    for (f, (_, said)) in all.iter().enumerate() {
        let v: Vec<String> = said.mounts.iter().filter_map(var).collect();
        if !v.is_empty() {
            names.entry(place(f)).or_default().extend(v);
        }
    }
    all.par_iter_mut().enumerate().for_each(|(f, (s, said))| {
        if let Some(v) = names.get(&place(f)) {
            said.mounts.extend(handed_on(s, &v.iter().map(String::as_str).collect()));
        }
    });
    let find = Find::new(p, g, &all);
    let routes: Vec<Route> = (0..all.len() as u32).into_par_iter().flat_map_iter(|f| find.routes(f)).collect();
    let (told, mut routes): (Vec<Route>, Vec<Route>) = routes.into_iter().partition(|r| r.path.starts_with('\u{4}'));
    let put: FxHashSet<Gid> = routes.iter().filter_map(|r| r.by).collect();
    let told = told.into_iter().filter(|r| r.by.is_some_and(|d| !put.contains(&d)));
    routes.extend(told.map(|r| Route { path: r.path.trim_start_matches('\u{4}').to_string(), ..r }));
    routes.extend(by_place(p, g, &read_one));
    routes.extend(crate::rails::routes(p, g, &read_one));
    routes.extend(tables::routes(p, g, &read_one));
    routes.sort_by(|a, b| (segments(&a.path), &a.verb, a.file, a.line).cmp(&(segments(&b.path), &b.verb, b.file, b.line)));
    // Two programs of one project may say the same.
    let same = |a: &Route, b: &Route| if a.by.is_some() { a.by == b.by } else { a.file == b.file && a.line == b.line };
    routes.dedup_by(|a, b| segments(&a.path) == segments(&b.path) && a.verb == b.verb && same(a, b));
    let mut asked: Vec<Asked> = if routes.is_empty() {
        vec![]
    } else {
        all.par_iter().enumerate().flat_map_iter(|(f, (s, said))| asked_in(f as u32, s, said)).collect()
    };
    // A contract says its own address.
    let said: FxHashSet<(u32, u32)> = routes.iter().filter(|r| r.by.is_none_or(|d| d.file == r.file)).map(|r| (r.file, r.line)).collect();
    asked.retain(|a| a.sent || !said.contains(&(a.file, a.line)));
    asked.sort_by_key(|a| (a.file, a.line));
    Web { routes, asked }
}

/// C#: `class RestDeleteByIdAttribute : HttpDeleteAttribute { .. : base("{id}") }`, and those that
/// say their `Template` themselves.
struct Attributes(FxHashMap<String, Attribute>);

/// What is in the brackets this begins with, and what comes after.
fn bracket(t: &str) -> Option<(&str, &str)> {
    let mut deep = 0;
    for (i, c) in t.char_indices() {
        match c {
            '(' => deep += 1,
            ')' => deep -= 1,
            _ => {}
        }
        if deep == 0 {
            return t.starts_with('(').then(|| (&t[1..i], &t[i + 1..]));
        }
    }
    None
}

/// `a, f(b, c), "d,e"` in its three parts.
fn parted(t: &str, by: char) -> Vec<String> {
    let (mut out, mut deep, mut text) = (vec![String::new()], 0, false);
    for c in t.chars() {
        match c {
            '"' => text = !text,
            '(' | '[' if !text => deep += 1,
            ')' | ']' if !text => deep -= 1,
            _ => {}
        }
        if c == by && deep == 0 && !text { out.push(String::new()) } else { out.last_mut().unwrap().push(c) }
    }
    out.into_iter().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

struct Attribute {
    base: String,
    /// Names and defaults of what it takes.
    takes: Vec<(String, Option<String>)>,
    /// What it hands to the one it is based on.
    hands: Vec<String>,
    template: Option<String>,
    verb: Option<String>,
    constants: Vec<(String, String)>,
}

impl Attributes {
    fn of(p: &Project, g: &Graph, all: &[(Src, Said)]) -> Attributes {
        let mut out = FxHashMap::default();
        for (f, _) in p.own().iter().enumerate().filter(|(_, f)| f.path.ends_with(".cs")) {
            for d in g.facts(f as u32).defs.iter().filter(|d| d.kind == Kind::Class) {
                let Some(name) = d.name.strip_suffix("Attribute") else { continue };
                let read;
                let text = match all[f].0.text.as_str() {
                    "" => {
                        read = std::fs::read_to_string(p.root.join(&p.files[f].path)).unwrap_or_default();
                        &read
                    }
                    t => t,
                };
                let Some(text) = text.get(d.name_pos as usize..d.end as usize) else { continue };
                let (head, body) = text.split_once('{').unwrap_or((text, ""));
                let Some(base) = head.split_once(':').map(|h| h.1.split([',', '<', '(']).next().unwrap_or("").trim()) else { continue };
                let quoted = |t: &str| -> Option<String> { t.split('"').nth(1).map(str::to_string) };
                // `public Name(int a, string b = "x") : base(3, b)`
                let made = body.find(&format!("{}(", d.name)).and_then(|n| bracket(&body[n + d.name.len()..]));
                let takes = made.map_or(vec![], |m| parted(m.0, ',')).into_iter().map(|t| {
                    let (t, or) = t.split_once('=').map_or((t.as_str(), None), |(t, d)| (t.trim(), Some(d.trim().to_string())));
                    (t.rsplit(' ').next().unwrap_or("").to_string(), or)
                });
                let hands = made.and_then(|m| bracket(m.1.trim_start().strip_prefix(':')?.trim_start().strip_prefix("base")?));
                let template = body.match_indices("Template").find_map(|(at, w)| {
                    let rest = body[at + w.len()..].trim_start();
                    let rest = rest.strip_prefix("=>").or_else(|| rest.strip_prefix('='))?;
                    quoted(rest.split(';').next()?)
                });
                let verb = body.split_once("HttpMethods").and_then(|m| quoted(m.1)).and_then(|v| verb(&v).map(str::to_string));
                let constants = body.match_indices("const string ").filter_map(|(at, w)| {
                    let (name, value) = body[at + w.len()..].split(';').next()?.split_once('=')?;
                    Some((name.trim().to_string(), quoted(value)?))
                });
                let one = Attribute {
                    base: base.trim_end_matches("Attribute").to_string(),
                    takes: takes.collect(),
                    hands: hands.map_or(vec![], |h| parted(h.0, ',')),
                    template,
                    verb,
                    constants: constants.collect(),
                };
                out.insert(name.to_string(), one);
            }
        }
        Attributes(out)
    }

    /// `$"{Constants.Api}v{{version}}/" + template.TrimStart('/')`, with what is known filled in.
    fn worth(&self, g: &Graph, texts: &[(Src, Said)], said: &str, value: &dyn Fn(&str) -> Option<String>) -> String {
        let mut out = String::new();
        for part in parted(said, '+') {
            if let Some(t) = part.strip_prefix("$\"").and_then(|t| t.strip_suffix('"')) {
                let mut rest = t;
                while let Some(c) = rest.chars().next() {
                    if let Some(r) = rest.strip_prefix("{{") {
                        out.push('{');
                        rest = r;
                    } else if let Some(r) = rest.strip_prefix("}}") {
                        out.push('}');
                        rest = r;
                    } else if let Some((inner, r)) = rest.strip_prefix('{').and_then(|r| r.split_once('}')) {
                        out += &self.worth(g, texts, inner, value);
                        rest = r;
                    } else {
                        out.push(c);
                        rest = &rest[c.len_utf8()..];
                    }
                }
            } else if part.starts_with('"') {
                out += part.trim_matches('"');
            } else {
                let word = part.split('(').next().unwrap_or("");
                let (of, call) = if part.contains('(') { word.rsplit_once('.').unwrap_or((word, "")) } else { (word, "") };
                let constant = || {
                    let two = of.rmatch_indices('.').nth(1).map_or(of, |x| &of[x.0 + 1..]);
                    let d = *g.find(two).iter().find(|d| matches!(g.def(**d).kind, Kind::Variable | Kind::Property))?;
                    let (def, text) = (g.def(d), &texts[d.file as usize].0.text);
                    let read;
                    let text = if text.is_empty() {
                        read = std::fs::read_to_string(g.p().root.join(g.path(d.file))).unwrap_or_default();
                        &read
                    } else {
                        text
                    };
                    text.get(def.name_pos as usize..)?.split(';').next()?.split('"').nth(1).map(str::to_string)
                };
                let v = value(of).or_else(constant).unwrap_or_default();
                out += if call.starts_with("Trim") { v.trim_start_matches('/') } else { &v };
            }
        }
        out
    }

    /// The method, if it says one, and the address.
    fn says(&self, g: &Graph, texts: &[(Src, Said)], name: &str, given: &[String], deep: u8) -> Option<(Option<String>, String)> {
        if deep > 5 {
            return None;
        }
        let Some(a) = self.0.get(name) else {
            let path = given.first().cloned().unwrap_or_default();
            return match name.strip_prefix("Http").and_then(verb) {
                Some(v) if deep > 0 => Some((Some(v.to_string()), path)),
                _ => (name == "Route" && deep > 0).then_some((None, path)),
            };
        };
        let value = |w: &str| -> String {
            let at = a.takes.iter().position(|t| t.0.eq_ignore_ascii_case(w));
            let v = at.and_then(|i| given.get(i).cloned().or(a.takes[i].1.clone())).unwrap_or(w.to_string());
            let said = a.constants.iter().find(|c| c.0 == v).map(|c| c.1.clone());
            said.unwrap_or(v).trim_matches('"').to_string()
        };
        if let Some(t) = &a.template {
            let mut out = String::new();
            let mut rest = t.as_str();
            while let Some((before, after)) = rest.split_once('{') {
                let (word, more) = after.split_once('}').unwrap_or((after, ""));
                let known = a.takes.iter().any(|t| t.0.eq_ignore_ascii_case(word));
                out += before;
                out += &if known { value(word) } else { format!("{{{word}}}") };
                rest = more;
            }
            return Some((a.verb.clone(), out + rest));
        }
        let known = |w: &str| {
            let is = a.takes.iter().any(|t| t.0.eq_ignore_ascii_case(w)) || a.constants.iter().any(|c| c.0 == w);
            is.then(|| value(w))
        };
        let hands: Vec<String> =
            a.hands.iter().map(|h| if h.contains(['"', '.', '+']) { self.worth(g, texts, h, &known) } else { value(h) }).collect();
        self.says(g, texts, &a.base, &hands, deep + 1)
    }
}

struct Find<'a, 'p> {
    p: &'p Project,
    g: &'a Graph<'p>,
    all: &'a [(Src, Said)],
    /// Mounts by what they are put on: a definition, or a whole file.
    on_def: FxHashMap<u32, Vec<(Gid, (u32, usize))>>,
    on_file: FxHashMap<u32, Vec<(u32, usize)>>,
    /// Function and number of its parameter.
    on_arg: FxHashMap<u32, Vec<(Gid, (u32, usize), usize)>>,
    /// Nest: files that say what stands before everything, and what.
    everywhere: Vec<(u32, String)>,
    versions: Vec<(u32, (String, Option<String>))>,
    programs: Vec<u32>,
    /// Go: routers that a package keeps, by folder and name.
    kept: FxHashMap<(&'p str, Name), (u32, usize)>,
    /// What a class is based on, and what is based on it.
    above: FxHashMap<Gid, Vec<Gid>>,
    below: FxHashMap<Gid, Vec<Gid>>,
    /// What stands before what is on a name, for each place it was asked for.
    known: Mutex<FxHashMap<Asking, Vec<String>>>,
}

/// A file, what it is written in, the name of the router, and the handler.
type Asking = (u32, (u32, u32, bool), Name, Option<Gid>);

impl<'a, 'p> Find<'a, 'p> {
    fn new(p: &'p Project, g: &'a Graph<'p>, all: &'a [(Src, Said)]) -> Self {
        let said = |f: &usize| !g.is_test(*f as u32);
        let everywhere = (0..all.len()).filter(said).filter_map(|f| Some((f as u32, all[f].1.all.clone()?))).collect();
        let programs = (0..all.len()).filter(said).filter(|f| all[*f].1.program).map(|f| f as u32).collect();
        let versions = (0..all.len()).filter(said).filter_map(|f| Some((f as u32, all[f].1.versions.clone()?))).collect();
        let mut f = Find {
            p,
            g,
            all,
            on_def: Default::default(),
            on_file: Default::default(),
            on_arg: Default::default(),
            everywhere,
            versions,
            programs,
            known: Default::default(),
            kept: Default::default(),
            above: Default::default(),
            below: Default::default(),
        };
        let told =
            |s: &Said| !s.classes.is_empty() || !s.actions.is_empty() || s.routes.iter().any(|r| r.marks || r.resource || r.view.is_some());
        let kinds: Vec<Lang> = all.iter().filter(|(_, s)| told(s)).map(|(s, _)| s.l).collect();
        let of_kind = |f: &u32| kinds.contains(&all[*f as usize].0.l);
        for file in (0..all.len() as u32).filter(|_| !kinds.is_empty()).filter(of_kind) {
            let facts = g.facts(file);
            for (_, r, to) in g.targets_of(file) {
                let r = &facts.refs[*r as usize];
                if r.kind != RefKind::Extends || g.def(*to).kind != Kind::Class {
                    continue;
                }
                let on = facts.defs.iter().enumerate().filter(|(_, d)| d.kind == Kind::Class && d.start <= r.pos && r.pos < d.end);
                if let Some((i, _)) = on.max_by_key(|(_, d)| d.start) {
                    let d = Gid { file, def: i as u32 };
                    f.above.entry(d).or_default().push(*to);
                    f.below.entry(*to).or_default().push(d);
                }
            }
        }
        for (file, (_, said)) in all.iter().enumerate().filter(|(f, _)| p.files[*f].path.ends_with(".go")) {
            let folder = p.files[file].path.rsplit_once('/').map_or("", |x| x.0);
            for (i, m) in said.mounts.iter().enumerate() {
                if let Onto::Var(v) = &m.target {
                    f.kept.entry((folder, name(v))).or_insert((file as u32, i));
                }
            }
        }
        for (file, (s, said)) in all.iter().enumerate() {
            for (i, m) in said.mounts.iter().enumerate() {
                let here = (file as u32, i);
                match &m.target {
                    Onto::Said(a, b) => {
                        // What is named in a mount inside of this one is that one's.
                        let mut to = vec![];
                        for (pos, d) in f.named_at(file as u32, *a, *b) {
                            let nearer = |x: &Mount| matches!(x.target, Onto::Said(c, e) if (c..e).contains(&pos) && c >= *a && e <= *b && (c, e) != (*a, *b));
                            if !matches!(s.l, Lang::Rust | Lang::Java) || !said.mounts.iter().any(nearer) {
                                to.push(d);
                            }
                        }
                        for d in &to {
                            f.on_def.entry(d.file).or_default().push((*d, here));
                        }
                        if to.is_empty() {
                            f.on_file.add_file(file as u32, *a, *b, here, p, s);
                        }
                    }
                    Onto::Arg(a, b, n) => {
                        for d in f.named(file as u32, *a, *b) {
                            f.on_arg.entry(d.file).or_default().push((d, here, *n));
                        }
                    }
                    Onto::Module(m) => {
                        let end = m.replace('.', "/");
                        let hit = p.own().iter().position(|x| {
                            if m.ends_with(".php") {
                                return x.path == *m || x.path.ends_with(&format!("/{m}"));
                            }
                            let x = x.path.trim_end_matches(".py").trim_end_matches("/__init__");
                            x == end || x.strip_suffix(end.as_str()).is_some_and(|r| r.ends_with('/'))
                        });
                        if let Some(x) = hit {
                            f.on_file.entry(x as u32).or_default().push(here);
                        }
                    }
                    Onto::Within(..) | Onto::Var(_) | Onto::Closure(..) => {}
                }
            }
        }
        f.pass_on();
        f
    }

    /// Rust: `fn service() -> Router { users::service().layer(x) }` has the routes of the other one.
    fn pass_on(&mut self) {
        let mut todo: Vec<(Gid, (u32, usize))> =
            self.on_def.values().flatten().filter(|x| self.all[x.0.file as usize].0.l == Lang::Rust).copied().collect();
        for _ in 0..4 {
            let mut next = vec![];
            for (d, m) in todo {
                let def = self.g.def(d);
                if !matches!(def.kind, Kind::Function | Kind::Method) {
                    continue;
                }
                let mounts = &self.all[d.file as usize].1.mounts;
                for (pos, x) in self.named_at(d.file, def.body.unwrap_or(def.start), def.end) {
                    let put = mounts.iter().any(|m| matches!(m.target, Onto::Said(a, b) if (a..b).contains(&pos)));
                    let to = self.g.def(x);
                    let head = &self.all[x.file as usize].0.text;
                    let gives = matches!(to.kind, Kind::Function | Kind::Method)
                        && head
                            .get(to.start as usize..to.body.unwrap_or(to.start) as usize)
                            .is_some_and(|h| h.split("->").nth(1).is_some_and(|r| r.contains("Router") || r.contains("Scope")));
                    let has = self.on_def.get(&x.file).is_some_and(|v| v.contains(&(x, m)));
                    if x != d && !put && gives && !has {
                        self.on_def.entry(x.file).or_default().push((x, m));
                        next.push((x, m));
                    }
                }
            }
            todo = next;
        }
    }

    /// Definitions of the project named between here and there.
    fn named(&self, f: u32, a: u32, b: u32) -> Vec<Gid> {
        self.named_at(f, a, b).into_iter().map(|x| x.1).collect()
    }

    fn named_at(&self, f: u32, a: u32, b: u32) -> Vec<(u32, Gid)> {
        let facts = self.g.facts(f);
        let mut v: Vec<(u32, Gid)> = self
            .g
            .targets_of(f)
            .iter()
            .map(|(_, r, d)| (facts.refs[*r as usize].pos, *d))
            .filter(|(pos, _)| (a..b).contains(pos))
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    /// What is said there, with constants as what they are. One that is not known stays a hole.
    fn told(&self, f: u32, p: &str) -> String {
        let mut out = String::new();
        for (i, part) in p.split('\u{1}').enumerate() {
            if i % 2 == 0 {
                out += part;
                continue;
            }
            let Some((a, b)) = part.split_once('-').and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))) else {
                continue;
            };
            let word = &self.all[f as usize].0.text[a as usize..b as usize];
            let said = |d: &Gid| {
                let (def, s) = (self.g.def(*d), &self.all[d.file as usize].0);
                let v =
                    matches!(def.kind, Kind::Variable | Kind::Property | Kind::Enum) && !(s.l == Lang::Go && def.kind == Kind::Property);
                if !v {
                    return None;
                }
                // Files with nothing of addresses were not kept.
                let read = if s.text.is_empty() {
                    std::fs::read_to_string(self.p.root.join(&self.p.files[d.file as usize].path)).unwrap_or_default()
                } else {
                    String::new()
                };
                let text = if s.text.is_empty() { &read } else { &s.text };
                let text = text.get(def.name_pos as usize..def.end.max(def.name_pos + 1) as usize)?;
                let near = tokens(text, s.l).into_iter().find(|t| t.s > 0 && t.k == Tok::Text)?;
                Some(text[near.s as usize..near.e as usize].to_string())
            };
            let named = self.named(f, a, b).iter().rev().find_map(said);
            let by_name = || {
                let two = word.rmatch_indices('.').nth(1).map_or(word, |x| &word[x.0 + 1..]);
                [two, word.rsplit('.').next().unwrap_or(word)].iter().find_map(|w| {
                    let all: Vec<String> = self.g.find(w).iter().filter_map(said).collect();
                    all.first().filter(|x| all.iter().all(|y| y == *x)).cloned()
                })
            };
            // Before everything else it is mostly how a program is set up.
            let setup = matches!(out.as_str(), "" | "/") && p.rsplit('\u{1}').next().is_some_and(|rest| rest.contains('/'));
            out += &named.or_else(by_name).unwrap_or_else(|| if setup { String::new() } else { format!("/{{{word}}}") });
        }
        out
    }

    /// Is it a parameter of the function around it?
    fn is_param(&self, f: u32, pos: u32, word: &str) -> bool {
        let defs = self.g.facts(f).defs.iter().filter(|d| d.start <= pos && pos < d.end && d.body.is_some());
        let text = &self.all[f as usize].0.text;
        defs.filter_map(|d| text.get(d.name_pos as usize..d.body? as usize))
            .any(|h| h.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == word))
    }

    fn within(&self, d: Gid, f: u32, pos: u32) -> bool {
        let def = self.g.def(d);
        d.file == f && def.start <= pos && pos < def.end
    }

    /// What stands before a route that is on `recv`, at this place.
    fn before(&self, f: u32, pos: u32, recv: &str, by: Option<Gid>, way: &mut Vec<(u32, usize)>) -> Vec<String> {
        // Routes that follow each other are mostly on the same thing in the same function.
        let around = self.g.facts(f).defs.iter().filter(|d| d.start <= pos && pos < d.end).map(|d| d.start).max().unwrap_or(0);
        let mounts = &self.all[f as usize].1.mounts;
        // Inside of which of them, and after which one of that name.
        let holds = |m: &&Mount| match &m.target {
            Onto::Within(a, b) => (*a..*b).contains(&pos) && m.pos != pos,
            Onto::Var(v) => m.pos < pos && v == recv,
            _ => false,
        };
        let closure = |m: &Mount| if let Onto::Closure(a, b) = m.target { (a..b).contains(&pos).then_some(a + 1) } else { None };
        let since = mounts.iter().filter(holds).map(|m| m.pos + 1).chain(mounts.iter().filter_map(closure)).max().unwrap_or(0);
        let key = (f, (around, since, mounts.iter().any(|m| m.pos == pos)), name(recv), by);
        if let Some(k) = self.known.lock().unwrap().get(&key) {
            return k.clone();
        }
        let mut out = self.worked_out(f, pos, recv, by, way);
        out.truncate(8);
        self.known.lock().unwrap().insert(key, out.clone());
        out
    }

    fn worked_out(&self, f: u32, pos: u32, recv: &str, by: Option<Gid>, way: &mut Vec<(u32, usize)>) -> Vec<String> {
        let (src, said) = &self.all[f as usize];
        let mut up = |(file, i): (u32, usize)| -> Vec<String> {
            // Files that include each other.
            if way.contains(&(file, i)) || way.len() > 12 {
                return vec![];
            }
            way.push((file, i));
            let m = &self.all[file as usize].1.mounts[i];
            let all = self.before(file, m.pos, &m.recv, None, way);
            way.pop();
            all.into_iter().map(|b| join(&b, &self.told(file, &m.prefix))).collect()
        };
        // The nearest thing it is written in.
        let inside = |m: &Mount| matches!(m.target, Onto::Within(a, b) if (a..b).contains(&pos) && m.pos != pos);
        let nearest = said.mounts.iter().enumerate().filter(|(_, m)| inside(m)).max_by_key(|(_, m)| m.pos);
        let closure = |m: &Mount| if let Onto::Closure(a, b) = m.target { (a..b).contains(&pos).then_some(a) } else { None };
        let closed = said.mounts.iter().filter_map(closure).max();
        if let Some((i, _)) = nearest.filter(|(_, m)| closed.is_none_or(|c| m.pos > c)) {
            return up((f, i));
        }
        // What the name was made with. The one before it in the file is meant.
        let on_name = |m: &Mount| matches!(&m.target, Onto::Var(v) if v == recv && !recv.is_empty()) && m.pos != pos;
        let made = said.mounts.iter().enumerate().filter(|(_, m)| on_name(m));
        let (own, others): (Vec<_>, Vec<_>) = made.partition(|(_, m)| m.recv.is_empty() || m.recv != "urlpatterns" && m.pos < pos);
        let mut own_prefix = String::new();
        if let Some((i, m)) = own.into_iter().max_by_key(|(_, m)| m.pos) {
            if !m.recv.is_empty() {
                return up((f, i));
            }
            own_prefix = self.told(f, &m.prefix);
        }
        let mut at = format!("{recv}\u{3}");
        while let Some(m) = said.mounts.iter().find(|m| matches!(&m.target, Onto::Var(v) if *v == at)).filter(|_| own_prefix.len() < 500) {
            own_prefix = join(&m.prefix, &own_prefix);
            at = m.recv.clone();
        }
        let here = |v: &str| said.mounts.iter().any(|m| matches!(&m.target, Onto::Var(x) if x == v));
        let folder = self.p.files[f as usize].path.rsplit_once('/').map_or("", |x| x.0);
        let kept = self.kept.get(&(folder, name(recv))).filter(|_| src.l == Lang::Go && !here(recv));
        if let Some(k) = kept.filter(|_| !self.is_param(f, pos, recv)) {
            return up(*k);
        }
        let mut mounts: Vec<(u32, usize)> = others.into_iter().map(|(i, _)| (f, i)).collect();
        mounts.extend(said.mounts.iter().enumerate().filter(|(_, m)| closed.is_some() && closure(m) == closed).map(|(i, _)| (f, i)));
        // What others put before it.
        for (d, m) in self.on_def.get(&f).into_iter().flatten() {
            let def = self.g.def(*d);
            let named = def.name.trim_start_matches('$') == recv && !recv.is_empty();
            let body = matches!(def.kind, Kind::Function | Kind::Method | Kind::Variable) && self.within(*d, f, pos);
            if named || body || Some(*d) == by {
                mounts.push(*m);
            }
        }
        if let Some(by) = by.filter(|d| d.file != f) {
            mounts.extend(self.on_def.get(&by.file).into_iter().flatten().filter(|x| x.0 == by).map(|x| x.1));
        }
        for (d, m, n) in self.on_arg.get(&f).into_iter().flatten().filter(|x| self.within(x.0, f, pos)) {
            let def = self.g.def(*d);
            let head = &src.text[def.name_pos as usize..def.body.unwrap_or(def.end) as usize];
            let param = head.split_once('(').and_then(|x| x.1.split(',').nth(*n));
            if param.is_some_and(|p| p.trim_start().split(|c: char| !(c.is_alphanumeric() || c == '_')).next() == Some(recv)) {
                mounts.push(*m);
            }
        }
        mounts.extend(self.on_file.get(&f).into_iter().flatten());
        mounts.retain(|m| m.0 != f || said.mounts[m.1].pos != pos);
        mounts.sort_unstable();
        mounts.dedup();
        // How a test puts it together says nothing of the program.
        if mounts.iter().any(|m| !self.g.is_test(m.0)) {
            mounts.retain(|m| !self.g.is_test(m.0));
        }
        let mut out: Vec<String> = mounts.into_iter().flat_map(&mut up).collect();
        if out.is_empty() {
            out.push(String::new());
        }
        out.sort_unstable();
        out.dedup();
        let whole = |o: String| {
            if o.contains('\u{2}') { o.replace("/\u{2}", "/").replace('\u{2}', "").replace("//", "/") } else { join(&o, &own_prefix) }
        };
        out.into_iter().map(whole).collect()
    }

    /// `get`, `post` and so on of a class and what it is based on.
    fn methods(&self, c: Gid) -> Vec<(&'static str, Gid)> {
        let mut out: Vec<(&'static str, Gid)> = vec![];
        let mut at = Some(c);
        for _ in 0..6 {
            let Some(c) = at else { break };
            for (i, d) in self.g.facts(c.file).defs.iter().enumerate().filter(|(_, d)| d.owner == Some(c.def)) {
                let v = verb(d.name.trim_start_matches("on_"))
                    .filter(|_| d.name.chars().all(|c| c.is_ascii_lowercase() || c == '_') && !matches!(&*d.name, "all" | "any" | "del"));
                if let Some(v) = v.filter(|v| !out.iter().any(|o| o.0 == *v)) {
                    out.push((v, Gid { file: c.file, def: i as u32 }));
                }
            }
            at = self.above(c).first().copied();
        }
        out
    }

    fn above(&self, d: Gid) -> &[Gid] {
        self.above.get(&d).map_or(&[], |v| v)
    }

    /// ASP.NET: `v{version:apiVersion}` with what `[ApiVersion("2.0")]` says.
    fn versioned(&self, path: String, d: Gid, class: Option<Gid>) -> String {
        let Some((a, b)) = path.split_once(":apiVersion}") else { return path };
        let mut at = vec![d];
        at.extend(class);
        while let Some(b) = at.last().filter(|_| at.len() < 9).and_then(|c| self.above(*c).first()) {
            at.push(*b);
        }
        let said =
            |d: &Gid| self.all[d.file as usize].1.version.iter().find(|v| self.next(d.file, v.0) == Some(*d)).and_then(|v| v.1.clone());
        match at.iter().find_map(said) {
            Some(v) => format!("{}{v}{b}", a.rsplit_once('{').map_or(a, |x| x.0)),
            None => path,
        }
    }

    /// Nest: what the program this file belongs to puts before everything, and the version.
    fn first(&self, f: u32, class: Option<Gid>, d: Gid) -> String {
        let near = |x: u32, f: u32| {
            let (a, b) = (&self.p.files[x as usize].path, &self.p.files[f as usize].path);
            a.split('/').zip(b.split('/')).take_while(|(a, b)| a == b).count()
        };
        // Of several programs, the one this file is nearest to.
        let program = |f: u32| self.programs.iter().max_by_key(|x| (near(**x, f), std::cmp::Reverse(**x)));
        let mine = |x: &u32| program(*x) == program(f);
        let bare = |p: &str| p.split_once("${").and_then(|x| x.1.split_once('}')).map_or(p, |x| x.1).to_string();
        let mut out = self.everywhere.iter().filter(|x| mine(&x.0)).max_by_key(|x| near(x.0, f)).map_or(String::new(), |x| bare(&x.1));
        if let Some((_, (before, or))) = self.versions.iter().filter(|x| mine(&x.0)).max_by_key(|x| near(x.0, f)) {
            let said = |d: Gid| self.all[d.file as usize].1.version.iter().find(|v| self.next(d.file, v.0) == Some(d)).map(|v| v.1.clone());
            let v = said(d).or_else(|| said(class?)).unwrap_or(or.clone());
            if let Some(v) = v {
                out = join(&out, &format!("{}{v}", bare(before)));
            }
        }
        out
    }

    /// The definition that a decorator at `pos` stands on.
    fn next(&self, f: u32, pos: u32) -> Option<Gid> {
        let defs = self.g.facts(f).defs.iter().enumerate();
        let on = defs.filter(|(_, d)| {
            d.name_pos > pos && matches!(d.kind, Kind::Function | Kind::Method | Kind::Class | Kind::Interface | Kind::Variable)
        });
        on.min_by_key(|(_, d)| d.name_pos).map(|(i, _)| Gid { file: f, def: i as u32 })
    }

    fn routes(&self, f: u32) -> Vec<Route> {
        let (src, said) = &self.all[f as usize];
        let g = self.g;
        // On the class, or on the nearest one it is based on.
        let class_path = |d: Gid| -> Option<String> {
            let mut at = Gid { file: f, def: g.def(d).owner? };
            for _ in 0..8 {
                let said = &self.all[at.file as usize].1;
                let def = g.def(at);
                if let Some(c) = said.bases.iter().find(|c| def.start <= c.0 && c.0 < def.end) {
                    return Some(c.1.clone());
                }
                if let Some(c) = said.classes.iter().find(|c| self.next(at.file, c.0) == Some(at)) {
                    return Some(self.told(at.file, &c.1));
                }
                at = *self.above(at).first()?;
            }
            None
        };
        // Those that are a kind of it and say where they are, when it does not say so itself.
        let heirs = |d: Gid| -> Vec<(String, Gid)> {
            let Some(o) = g.def(d).owner else { return vec![] };
            let (mut todo, mut out) = (vec![Gid { file: f, def: o }], vec![]);
            while let Some(c) = todo.pop().filter(|_| out.len() < 200) {
                for h in self.below.get(&c).into_iter().flatten() {
                    let said = &self.all[h.file as usize].1;
                    match said.classes.iter().find(|c| self.next(h.file, c.0) == Some(*h)) {
                        Some(c) => out.push((self.told(h.file, &c.1), *h)),
                        None => todo.push(*h),
                    }
                }
            }
            out
        };
        let mut out = vec![];
        for r in &said.routes {
            let line = src.line(r.pos);
            let (mut by, mut calls) = (None, vec![]);
            match r.by {
                None => by = self.next(f, r.pos),
                Some((a, b)) => {
                    let text = &src.text[a as usize..b as usize];
                    let inline = r.inline
                        || text.contains("=>") && src.l != Lang::Php
                        || src.l == Lang::Java && text.contains("->")
                        || text.contains("function")
                        || text.contains("func(")
                        || text.contains("lambda")
                        || text.contains("fn (")
                        || text.contains("fn(")
                        || text.trim_start().starts_with('|');
                    let mut named = self.named(f, a, b);
                    named.retain(|d| {
                        !matches!(g.def(*d).kind, Kind::Type | Kind::Interface | Kind::Namespace) && &*g.def(*d).name != "as_view"
                    });
                    if inline {
                        named.retain(|d| matches!(g.def(*d).kind, Kind::Function | Kind::Method));
                        calls = named;
                    } else {
                        by = named.last().copied();
                        // `'UserController@show'`, or the class by its name
                        if by.is_none()
                            && let Some(m) = &r.method
                        {
                            let text = text.trim_matches(['\'', '"', '[', ']', ' ']);
                            let class = text.split(['@', ':']).next().unwrap_or("").rsplit('\\').next().unwrap_or("");
                            by = g.find(class).into_iter().find(|d| g.def(*d).kind == Kind::Class && !class.is_empty());
                            if text.contains('@') || class == m {
                                by = by.filter(|d| {
                                    g.facts(d.file).defs.iter().any(|x| x.owner == Some(d.def) && *x.name == **m) || class == m
                                });
                            }
                        }
                        // Beego: a method of a type, wherever the package has it.
                        if let (Some(c), Some(m), Lang::Go) = (by, &r.method, src.l) {
                            let all = g.find(&format!("{}.{m}", g.def(c).name));
                            let folder = |f: u32| self.p.files[f as usize].path.rsplit_once('/').map_or("", |x| x.0);
                            by = all.iter().find(|d| folder(d.file) == folder(c.file)).or(all.first()).copied().or(by);
                        }
                        // `[UserController::class, 'show']`
                        if let (Some(c), Some(m)) = (by, &r.method) {
                            let defs = &g.facts(c.file).defs;
                            let hit = defs.iter().position(|d| d.owner == Some(c.def) && *d.name == **m);
                            by = hit.map(|def| Gid { file: c.file, def: def as u32 }).or(by);
                        }
                    }
                }
            }
            // `const getUser = { method, path, .. }`: this itself.
            if let (true, Some((a, _)), Lang::Js) = (by.is_none() && calls.is_empty(), r.by, src.l) {
                by = g.facts(f).defs.iter().position(|d| d.name_pos == a).map(|d| Gid { file: f, def: d as u32 });
            }
            // WordPress: `'callback' => array( $this, 'items' )`
            if let (true, Lang::Php, Some(m)) = (by.is_none() && calls.is_empty(), src.l, &r.method) {
                let here = g.facts(f).defs.iter().position(|d| *d.name == **m).map(|d| Gid { file: f, def: d as u32 });
                by = here.or_else(|| Some(g.find(m)).filter(|v| v.len() == 1).map(|v| v[0]));
            }
            if r.form && !by.is_some_and(|d| Some(&*g.def(d).name) == r.method.as_deref()) {
                continue;
            }
            let mut path = self.told(f, &r.path);
            if path.contains([' ', '"', '`', '\n']) {
                continue;
            }
            let mut before = vec![String::new()];
            if r.recv == "\u{4}" {
                path = format!("\u{4}{}", join("", &path));
            } else if r.marks && r.recv.is_empty() {
                let Some(d) = by else { continue };
                // What stands on a class is said for its methods.
                if matches!(g.def(d).kind, Kind::Class | Kind::Interface) {
                    continue;
                }
                let class = class_path(d);
                let heirs = if class.is_none() { heirs(d) } else { vec![] };
                if !heirs.is_empty() {
                    for (class, heir) in heirs {
                        let name = &g.def(heir).name;
                        let path = self
                            .versioned(join(&class, &path), d, Some(heir))
                            .replace("[controller]", &name.trim_end_matches("Controller").to_lowercase())
                            .replace("[action]", &g.def(d).name);
                        let first = if src.l == Lang::Js { self.first(f, None, d) } else { String::new() };
                        out.push(Route { verb: r.verb.clone(), path: join(&first, &path), file: f, line, by, calls: vec![] });
                    }
                    continue;
                }
                if src.l == Lang::Js && class.is_none() {
                    continue;
                }
                let class = &class.unwrap_or_default();
                if src.l == Lang::Cs {
                    let abs = path.starts_with(['/', '~']);
                    // `[HttpGet] [Route("x")]` on one method
                    if path.is_empty() {
                        path = said.classes.iter().find(|c| self.next(f, c.0) == Some(d)).map_or(String::new(), |c| self.told(f, &c.1));
                    }
                    let owner = g.def(d).owner.map_or("", |o| &*g.facts(f).defs[o as usize].name);
                    let full = if abs { path.trim_start_matches('~').to_string() } else { join(class, &path) };
                    path = full
                        .replace("[controller]", &owner.trim_end_matches("Controller").to_lowercase())
                        .replace("[action]", &g.def(d).name);
                } else {
                    path = join(class, &path);
                }
                path = self.versioned(path, d, g.def(d).owner.map(|def| Gid { file: f, def }));
                if src.l == Lang::Js {
                    before = vec![self.first(f, g.def(d).owner.map(|def| Gid { file: f, def }), d)];
                }
                if src.l == Lang::Rust {
                    before = self.before(f, r.pos, "", by, &mut vec![]);
                }
            } else {
                before = self.before(f, r.put.unwrap_or(r.pos), &r.recv, by, &mut vec![]);
            }
            // What a view set can do besides.
            if let (Some(one), Some(view)) = (r.view, by) {
                let (mut kinds, mut i) = (vec![view], 0);
                while i < kinds.len() && i < 20 {
                    kinds.extend(self.above(kinds[i]).iter().filter(|b| !kinds.contains(b)).copied().collect::<Vec<_>>());
                    i += 1;
                }
                for k in kinds {
                    for (pos, verb, _, url) in self.all[k.file as usize].1.actions.iter().filter(|a| a.2 == one) {
                        let Some(d) = self.next(k.file, *pos).filter(|d| g.def(*d).owner == Some(k.def)) else { continue };
                        let path = format!("{}/{}/", path.trim_end_matches('/'), url.as_deref().unwrap_or(&g.def(d).name));
                        let line = self.all[k.file as usize].0.line(*pos);
                        for b in &before {
                            out.push(Route { verb: verb.clone(), path: join(b, &path), file: k.file, line, by: Some(d), calls: vec![] });
                        }
                    }
                }
            }
            for b in before {
                if r.recv == "\u{4}" {
                    out.push(Route { verb: r.verb.clone(), path: path.clone(), file: f, line, by, calls: vec![] });
                    continue;
                }
                // Its `get`, `post`..: each is one.
                let class = by.filter(|d| (r.resource || r.marks && src.l == Lang::Py) && g.def(*d).kind == Kind::Class);
                let methods = class.map_or(vec![], |c| self.methods(c));
                for (verb, d) in &methods {
                    let line = g.def(*d).line;
                    out.push(Route { verb: verb.to_string(), path: join(&b, &path), file: d.file, line, by: Some(*d), calls: vec![] });
                }
                if methods.is_empty() {
                    out.push(Route { verb: r.verb.clone(), path: join(&b, &path), file: f, line, by, calls: calls.clone() });
                }
            }
        }
        // `@GET` alone under `@Path` on the class
        if src.l == Lang::Java {
            for c in src.calls.iter().filter(|c| c.marks && c.open == *c.words.last().unwrap()) {
                let w = src.last(c);
                let Some(v) = verb(w).filter(|_| w.len() > 2 && w.chars().all(|c| c.is_ascii_uppercase())) else { continue };
                let Some(d) = self.next(f, src.pos(c)) else { continue };
                if out.iter().any(|r| r.by == Some(d)) {
                    continue;
                }
                let on = class_path(d).map_or_else(|| heirs(d).into_iter().map(|h| h.0).collect(), |c| vec![c]);
                for class in on {
                    out.push(Route {
                        verb: v.into(),
                        path: join(&class, ""),
                        file: f,
                        line: src.line(src.pos(c)),
                        by: Some(d),
                        calls: vec![],
                    });
                }
            }
        }
        let _ = self.p;
        out
    }
}

trait OnFile {
    fn add_file(&mut self, f: u32, a: u32, b: u32, here: (u32, usize), p: &Project, s: &Src);
}

impl OnFile for FxHashMap<u32, Vec<(u32, usize)>> {
    /// `app.use("/x", require("./x"))`, or a name imported from a file that says no more of it.
    fn add_file(&mut self, f: u32, a: u32, b: u32, here: (u32, usize), p: &Project, s: &Src) {
        let text = &s.text[a as usize..b as usize];
        let word = text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).find(|w| !w.is_empty()).unwrap_or("");
        let file = &p.files[f as usize];
        for (spec, to) in &file.dests {
            let crate::link::Dest::File(to) = to else { continue };
            let said = |q: char| text.contains(&format!("{q}{spec}{q}"));
            // `import users from "./users"`, on the line that says so.
            let from = || {
                s.text
                    .lines()
                    .any(|l| l.contains(&**spec) && l.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$')).any(|w| w == word))
            };
            if (*to as usize) < p.own && (said('"') || said('\'') || !word.is_empty() && word != "require" && from()) {
                self.entry(*to).or_default().push(here);
            }
        }
    }
}

fn join(a: &str, b: &str) -> String {
    let (a, b) = (a.trim_end_matches('/'), b.trim_start_matches('/'));
    let a = if a.is_empty() || a.starts_with('/') { a.to_string() } else { format!("/{a}") };
    if b.is_empty() && !a.is_empty() { a } else { format!("{a}/{b}") }
}

/// Next.js and SvelteKit: a file's place is its address.
fn by_place(p: &Project, g: &Graph, read_one: &dyn Fn(&str) -> String) -> Vec<Route> {
    let mut out = vec![];
    let mut asks: FxHashMap<String, Vec<&'static str>> = FxHashMap::default();
    let mut uses = |dir: &str| {
        asks.entry(dir.to_string())
            .or_insert_with(|| {
                let t = std::fs::read_to_string(p.root.join(dir).join("package.json")).unwrap_or_default();
                ["next\"", "@medusajs", "astro\"", "nuxt", "nitro"]
                    .into_iter()
                    .filter(|w| t.contains(&format!("\"{w}")))
                    .collect::<Vec<_>>()
            })
            .clone()
    };
    for (f, file) in p.own().iter().enumerate() {
        let f = f as u32;
        let path = file.path.as_str();
        let (stem, name_) = path.rsplit_once('/').unwrap_or(("", path));
        let base = name_.split('.').next().unwrap_or("");
        if lang(path) != Lang::Js || g.is_test(f) || path.ends_with(".d.ts") {
            continue;
        }
        let split = |dir: &str| -> Option<(String, String)> {
            let at = if let Some(r) = path.strip_prefix(&format!("{dir}/")) {
                (String::new(), r)
            } else {
                let i = path.find(&format!("/{dir}/"))?;
                (path[..i].to_string(), &path[i + dir.len() + 2..])
            };
            Some((at.0.trim_end_matches("/src").trim_end_matches("src").to_string(), at.1.to_string()))
        };
        let url = |rest: &str| -> String {
            let keep = rest.split('/').filter(|s| !s.is_empty() && !s.starts_with(['(', '@']));
            let one = |s: &str| match s.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                Some(s) => format!("/:{}", s.trim_matches(['[', ']'])),
                None => format!("/{s}"),
            };
            let u: String = keep.map(one).collect();
            if u.is_empty() { "/".into() } else { u }
        };
        let handlers = |only_verbs: bool| -> Vec<(String, Gid)> {
            let defs = file.facts.defs.iter().enumerate().filter(|(_, d)| d.exported && d.owner.is_none());
            defs.filter(|(_, d)| {
                !only_verbs || d.name.len() > 2 && d.name.chars().all(|c| c.is_ascii_uppercase()) && verb(&d.name).is_some()
            })
            .map(|(i, d)| (d.name.to_string(), Gid { file: f, def: i as u32 }))
            .collect()
        };
        // `export { GET, POST };` of what was imported, `export { GET } from "./other"`
        let handed = || -> Vec<(String, Option<Gid>)> {
            let t = read_one(path);
            let mut out = vec![];
            for (i, _) in t.match_indices("export {").chain(t.match_indices("export{")) {
                let Some(e) = t[i..].find('}') else { continue };
                let open = i + t[i..].find('{').unwrap_or(0) + 1;
                for w in t[open..i + e].split(',') {
                    let name = w.split(" as ").last().unwrap_or("").trim();
                    let Some(v) = (name.len() > 2 && name.chars().all(|c| c.is_ascii_uppercase())).then(|| verb(name)).flatten() else {
                        continue;
                    };
                    let from = file.dests.values().filter_map(|d| match d {
                        crate::link::Dest::File(x) => p.own().get(*x as usize).map(|y| (*x, y)),
                        _ => None,
                    });
                    let own = w.split(" as ").next().unwrap_or("").trim();
                    let by = from
                        .filter_map(|(x, y)| {
                            y.facts.defs.iter().position(|d| d.exported && *d.name == *own).map(|d| Gid { file: x, def: d as u32 })
                        })
                        .next();
                    out.push((v.to_string(), by));
                }
            }
            out
        };
        let mut push = |verb: &str, path: String, by: Option<Gid>| {
            let line = by.map_or(1, |d| g.def(d).line);
            out.push(Route { verb: verb.into(), path, file: f, line, by, calls: vec![] });
        };
        let main = || {
            let d = file
                .facts
                .defs
                .iter()
                .position(|d| d.exported && matches!(d.kind, Kind::Function | Kind::Component | Kind::Class | Kind::Variable));
            d.map(|d| Gid { file: f, def: d as u32 })
        };
        if (base == "route" || base == "page")
            && let Some((dir, rest)) = split("app").filter(|x| uses(&x.0).contains(&"next\""))
        {
            let at = url(rest.rsplit_once('/').map_or("", |x| x.0));
            if base == "route" {
                let own = handlers(true);
                let more = handed().into_iter().filter(|x| !own.iter().any(|o| o.0 == x.0)).collect::<Vec<_>>();
                own.iter().for_each(|(v, d)| push(v, at.clone(), Some(*d)));
                more.into_iter().for_each(|(v, d)| push(&v, at.clone(), d));
            } else {
                push("PAGE", at, main());
            }
            let _ = dir;
        } else if let Some((_, rest)) = split("pages").filter(|x| uses(&x.0).contains(&"next\"") && !base.starts_with('_')) {
            let rest = rest.rsplit_once('.').map_or("", |x| x.0);
            let at = url(rest.strip_suffix("index").unwrap_or(rest));
            push(if rest.starts_with("api/") { "ANY" } else { "PAGE" }, at, main());
        } else if matches!(base, "+server" | "+page")
            && let Some((_, rest)) = split("routes")
        {
            let at = url(rest.rsplit_once('/').map_or("", |x| x.0));
            if base == "+server" {
                handlers(true).into_iter().for_each(|(v, d)| push(&v, at.clone(), Some(d)));
            } else if name_ == "+page.svelte" {
                push("PAGE", at, main());
            }
        }
        let _ = stem;
        if base == "route"
            && let Some((_, rest)) = split("src/api").or_else(|| split("api")).filter(|x| uses(&x.0).contains(&"@medusajs"))
        {
            let at = url(rest.rsplit_once('/').map_or("", |x| x.0));
            handlers(true).into_iter().for_each(|(v, d)| push(&v, at.clone(), Some(d)));
        } else if let Some((_, rest)) = split("src/pages").filter(|x| uses(&x.0).contains(&"astro\"")) {
            let bare = rest.rsplit_once('/').map_or(base.to_string(), |x| format!("{}/{base}", x.0));
            let at = url(bare.strip_suffix("index").unwrap_or(&bare));
            if path.ends_with(".astro") {
                push("PAGE", at, None);
            } else {
                // `/feed.xml` of `feed.xml.ts`
                let at = if rest.matches('.').count() > 1 { url(rest.rsplit_once('.').map_or("", |x| x.0)) } else { at };
                handlers(true).into_iter().for_each(|(v, d)| push(&v, at.clone(), Some(d)));
            }
        } else if let Some((top, (dir, rest))) = ["server/api", "server/routes"].iter().find_map(|d| Some((*d, split(d)?)))
            && uses(&dir).iter().any(|w| matches!(*w, "nuxt" | "nitro"))
        {
            // Nitro: `server/api/users/[id].get.ts`
            let rest = rest.rsplit_once('.').map_or("", |x| x.0);
            let (rest, v) = rest.rsplit_once('.').and_then(|(r, v)| Some((r, verb(v)?))).unwrap_or((rest, "ANY"));
            let at = url(rest.strip_suffix("index").unwrap_or(rest));
            push(v, if top == "server/api" { join("/api", &at) } else { at }, main());
        }
    }
    out
}

/// Texts that are addresses, apart from those that say what a route is.
fn asked_in(f: u32, s: &Src, said: &Said) -> Vec<Asked> {
    let mut own: FxHashSet<u32> = FxHashSet::default();
    let marked = said.routes.iter().map(|r| r.pos).chain(said.mounts.iter().map(|m| m.pos)).chain(said.classes.iter().map(|c| c.0));
    let marked: FxHashSet<u32> = marked.collect();
    for c in s.calls.iter().filter(|c| marked.contains(&s.pos(c))) {
        // `router.route("/x").get(..)` begins where both do.
        let to = c.args.iter().take(2).map(|a| s.t[a.1 - 1].e).max().unwrap_or(0);
        own.extend(s.t[c.open..=c.close].iter().filter(|t| matches!(t.k, Tok::Text | Tok::Holes) && t.e <= to).map(|t| t.s));
    }
    let mut out = vec![];
    let mut opens: Vec<&Call> = s.calls.iter().filter(|c| c.close > c.open).collect();
    opens.sort_unstable_by_key(|c| c.open);
    let (mut opens, mut open) = (opens.into_iter().peekable(), Vec::<&Call>::new());
    for (i, t) in s.t.iter().enumerate() {
        while open.last().is_some_and(|c| c.close <= i) {
            open.pop();
        }
        open.extend(opens.next_if(|c| c.open == i));
        if !matches!(t.k, Tok::Text | Tok::Holes) || own.contains(&t.s) || t.e - t.s > 300 {
            continue;
        }
        let said = if s.l == Lang::Rb { s.s(i).replace("#{", "${") } else { s.s(i).to_string() };
        let Some((path, loose)) = address(&said, t.k == Tok::Holes) else { continue };
        // `https://api.stripe.com/v1/refunds` is somebody else's, most likely.
        let host = s.s(i).split_once("://").map_or("", |x| x.1.split(['/', ':']).next().unwrap_or(""));
        let abroad = host.contains('.') && !is_hole(host) && !host.starts_with("127.") && host != "0.0.0.0";
        // `"/users/" + id + "/pay"`
        let mut path = path;
        let plus = |x: usize| s.is(x, b'+') || s.is(x, b'.') && s.l == Lang::Php;
        let mut at = i + 1;
        while plus(at) {
            let from = at + 1;
            let mut deep = 0;
            at = from;
            while at < s.t.len()
                && (deep > 0 || !plus(at) || at == from)
                && !(deep == 0 && matches!(s.t[at].k, Tok::Mark(b',' | b';' | b')' | b'}' | b']')))
            {
                deep += i32::from(matches!(s.t[at].k, Tok::Mark(b'(' | b'[' | b'{')))
                    - i32::from(matches!(s.t[at].k, Tok::Mark(b')' | b']' | b'}')));
                at += 1;
            }
            match s.quoted(from).filter(|_| at == from + 1) {
                Some(t) => {
                    own.insert(s.t[from].s);
                    path += t.split(['?', '#']).next().unwrap_or("");
                }
                None => path.push_str("{}"),
            }
        }
        let loose = loose || i > 0 && plus(i - 1);
        let around = open.last().copied();
        let (mut verb_, mut sent) = (None, false);
        if let Some(c) = around.filter(|c| c.args.first().is_some_and(|a| a.0 <= i && i < a.1) || c.args.len() < 4) {
            let w = s.last(c);
            let lower = w.to_ascii_lowercase();
            let rest = |v: &str| {
                let kinds = ["Json", "Async", "AsJson", "For", "FromJson", "Raw", "Form"];
                w.get(v.len()..).is_some_and(|r| kinds.iter().any(|x| r.starts_with(x)))
            };
            // `GetAsync`, `postForObject`, `deleteJson`
            verb_ = verb(&lower).filter(|v| *v != "ANY").or_else(|| {
                ["get", "post", "put", "patch", "delete"].iter().find(|v| lower.starts_with(*v) && rest(v)).and_then(|v| verb(v))
            });
            sent = verb_.is_some()
                || lower.contains("fetch")
                || lower.contains("request")
                || lower == "axios"
                || lower == "ajax"
                || lower == "open"
                || lower == "$fetch";
            if verb_.is_none() && sent {
                verb_ = s
                    .verbs(c, "method")
                    .first()
                    .and_then(|v| verb(v))
                    .or_else(|| (c.open + 1..c.close).find_map(|x| s.quoted(x).filter(|q| q.len() < 8).and_then(verb)));
                if verb_.is_none() && lower == "fetch" {
                    verb_ = Some("GET");
                }
            }
            if verb_.is_some() && c.words.len() == 1 && c.on.is_none() && c.marks {
                continue;
            }
        }
        // `get "/users/#{id}"` of a Ruby test
        if s.l == Lang::Rb
            && let Some(v) = i.checked_sub(1).and_then(|x| s.word(x)).filter(|w| !w.eq_ignore_ascii_case("all")).and_then(verb)
        {
            (verb_, sent) = (Some(v), true);
        }
        sent &= !abroad;
        out.push(Asked { path, verb: verb_, file: f, line: s.line(t.s), sent, loose: (loose || sent) && !abroad });
    }
    out
}

/// The address in a text, and whether something not known stands before it.
fn address(t: &str, holes: bool) -> Option<(String, bool)> {
    if t.contains([' ', '\n', '\\']) && !holes || t.contains('\n') {
        return None;
    }
    let mut loose = false;
    let mut t = t;
    if let Some((_, r)) = t.split_once("://") {
        t = r.find('/').map(|i| &r[i..])?;
    } else if holes && !t.starts_with('/') {
        // `${BASE}/users`, `%s/users`
        let i = t.find('/')?;
        if !is_hole(&t[..i]) || t[..i].contains([' ', '"']) {
            return None;
        }
        (t, loose) = (&t[i..], true);
    }
    if !t.starts_with('/') || t.starts_with("//") {
        return None;
    }
    let t = t.split(['?', '#']).next()?;
    // A hole may have anything in it, a slash too.
    let mut out = String::new();
    let mut deep = 0;
    for c in t.chars() {
        match c {
            '{' => {
                deep += 1;
                if deep == 1 {
                    if out.ends_with('$') {
                        out.pop();
                    }
                    out.push('{');
                }
            }
            '}' => {
                deep -= 1;
                if deep == 0 {
                    out.push('}');
                }
            }
            _ if deep == 0 => out.push(c),
            _ => {}
        }
    }
    let good = out.chars().all(|c| c.is_alphanumeric() || "/-_.~{}:%$*@+,".contains(c));
    good.then_some((out, loose))
}

/// Every address, or those that have to do with `what`: a piece of one, or the name of a function.
pub fn routes(p: &Project, what: &str, all: bool) -> String {
    let g = Graph::new(p);
    let w = web(p, &g, &|_| None);
    if w.routes.is_empty() {
        return "No web routes were found here: none that a framework's calls, decorators or file names say.\n".to_string()
            + &blind_spots(p, &[]);
    }
    let mut asked: FxHashMap<usize, Vec<&Asked>> = FxHashMap::default();
    let mut lost: Vec<&Asked> = vec![];
    for a in &w.asked {
        let to = w.answer(a);
        if to.is_empty() && a.sent && missing(&w, a) && !g.is_test(a.file) {
            lost.push(a);
        }
        to.into_iter().for_each(|i| asked.entry(i).or_default().push(a));
    }
    let (say, path) = match what.split_once(' ') {
        Some((v, p)) if verb(v).is_some() => (verb(v), p.trim()),
        _ => (None, what.trim()),
    };
    let named: FxHashSet<Gid> =
        if path.is_empty() || path.contains('/') { FxHashSet::default() } else { g.find(path).into_iter().collect() };
    let shown = (0..w.routes.len())
        .filter(|i| {
            let r = &w.routes[*i];
            let test = g.is_test(r.file) && path.is_empty() && !all;
            verbs_meet(&r.verb, say)
                && !test
                && (path.is_empty()
                    || r.path.contains(path)
                    || fits(&r.path, path).is_some_and(|n| n > 0)
                    || r.by.is_some_and(|d| named.contains(&d))
                    || r.calls.iter().any(|d| named.contains(d)))
        })
        .collect::<Vec<usize>>();
    // What a test sets up for itself is no answer of the program, unless it is all there is.
    let ours = shown.iter().filter(|i| !g.is_test(w.routes[**i].file)).copied().collect::<Vec<_>>();
    let shown = if ours.is_empty() || all { shown } else { ours };
    let mut out = String::new();
    if shown.is_empty() {
        let near = nearest(&w, path, say);
        let _ = writeln!(out, "No route for `{what}`.{}", near.map(|r| format!(" Nearest: {} {}", r.verb, r.path)).unwrap_or_default());
        return out;
    }
    let few = !path.is_empty() && shown.len() <= 12;
    let t = Texts::new(p);
    let head = if path.is_empty() { "" } else { " that fit" };
    let _ = writeln!(out, "{}{head}", plural(shown.len(), "route"));
    let most = if all { usize::MAX } else { 80 };
    for i in shown.iter().take(most) {
        let r = &w.routes[*i];
        let to = match r.by {
            Some(d) => format!("{} {}", g.at(d), g.title(d)),
            None => {
                let calls: Vec<String> = r.calls.iter().take(3).map(|d| g.title(*d)).collect();
                let calls = if calls.is_empty() { String::new() } else { format!(", calls {}", calls.join(", ")) };
                format!("{}:{} written there{calls}", g.path(r.file), r.line)
            }
        };
        let by = asked.get(i).map_or(&[][..], |v| v);
        let (tests, code): (Vec<&Asked>, Vec<&Asked>) = by.iter().partition(|a| g.is_test(a.file));
        let mut count = vec![];
        if !code.is_empty() {
            count.push(format!("asked for in {}", plural(code.len(), "place")));
        }
        if !tests.is_empty() {
            count.push(plural(tests.len(), "test line"));
        }
        let count = if count.is_empty() || few { String::new() } else { format!("   ({})", count.join(", ")) };
        let _ = writeln!(out, "  {} {}  -> {to}{count}", r.verb, r.path);
        if few {
            if r.by.is_some_and(|d| d.file != r.file) {
                let _ = writeln!(out, "    said at {}:{}: {}", g.path(r.file), r.line, t.line(r.file, r.line, 110));
            }
            for a in code.iter().chain(&tests).take(if all { usize::MAX } else { 8 }) {
                let _ = writeln!(out, "    asked for at {}:{}: {}", g.path(a.file), a.line, t.line(a.file, a.line, 110));
            }
            if by.len() > 8 && !all {
                let _ = writeln!(out, "    … {} more", by.len() - 8);
            }
        }
    }
    if shown.len() > most {
        let _ = writeln!(out, "  … {} more", shown.len() - most);
    }
    if path.is_empty() && !lost.is_empty() {
        let _ = writeln!(out, "\nASKED FOR, AND NO ROUTE HERE ANSWERS IT (another program may)");
        for a in lost.iter().take(if all { usize::MAX } else { 10 }) {
            let _ = writeln!(out, "  {}:{}: {}", g.path(a.file), a.line, t.line(a.file, a.line, 110));
        }
        if lost.len() > 10 && !all {
            let _ = writeln!(out, "  … {} more", lost.len() - 10);
        }
    }
    if few && shown.len() == 1 && w.routes[shown[0]].by.is_some() {
        let d = w.routes[shown[0]].by.unwrap();
        let _ = writeln!(out, "`codescope calls {}` says what it goes on to run: {}", g.title(d), describe(&g, d));
    }
    out + &blind_spots(p, &[])
}

/// Does the project answer to addresses that begin like this one, and not to it?
fn missing(w: &Web, a: &Asked) -> bool {
    let first = |p: &str| segments(p).first().map(|s| s.to_string());
    let Some(f) = first(&a.path).filter(|f| !is_hole(f)) else { return false };
    segments(&a.path).len() > 1 && w.routes.iter().any(|r| first(&r.path).as_ref() == Some(&f))
}

fn nearest<'w>(w: &'w Web, path: &str, verb: Option<&str>) -> Option<&'w Route> {
    let far = |r: &&Route| {
        let steps = segments(&r.path).len().abs_diff(segments(path).len());
        strsim(&shape(&r.path), &shape(path)) + 4 * steps + 2 * usize::from(!verbs_meet(&r.verb, verb))
    };
    w.routes.iter().filter(|r| far(r) * 2 <= path.len().max(6)).min_by_key(|r| far(r))
}

/// How many letters differ.
fn strsim(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut last = row[0];
        row[0] = i + 1;
        for (j, y) in b.iter().enumerate() {
            let cost = (last + usize::from(x != *y)).min(row[j] + 1).min(row[j + 1] + 1);
            last = std::mem::replace(&mut row[j + 1], cost);
        }
    }
    row[b.len()]
}

/// Do two versions of a file say different things of addresses?
pub fn differs(path: &str, old: &str, new: &str) -> bool {
    if crate::rails::is_table(path) || tables::is_table(path) {
        return old != new;
    }
    if lang(path) == Lang::No {
        return false;
    }
    let one = |t: &str| {
        let s = Src::new(path, t.to_string());
        let mut k = read(path, &s).key();
        let said = read(path, &s);
        k.extend(asked_in(0, &s, &said).iter().filter(|a| a.sent).map(|a| format!("{:?} {}", a.verb, a.path)));
        k.sort_unstable();
        k
    };
    old != new && one(old) != one(new)
}

/// Is this file's place its address?
pub fn by_its_place(path: &str) -> bool {
    let file = path.rsplit('/').next().unwrap_or("");
    ["app/", "pages/", "routes/"].iter().any(|d| path.starts_with(d) || path.contains(&format!("/{d}"))) && file.contains('.')
}

/// Something about an address that an edit left wrong: where, and what.
#[derive(Debug, Clone)]
pub struct Astray {
    pub file: u32,
    pub line: u32,
    pub what: String,
}

/// What asks for an address that is gone, and what an edit newly asks for that nothing answers.
pub fn astray(old: (&Project, &Graph), now: (&Project, &Graph), texts: &FxHashMap<&str, String>) -> Vec<Astray> {
    let was = web(old.0, old.1, &|p| texts.get(p).cloned());
    let is = web(now.0, now.1, &|_| None);
    if was.routes.is_empty() {
        return vec![];
    }
    let known: FxHashSet<Name> = was.asked.iter().map(|a| name(&format!("{} {:?} {}", old.1.path(a.file), a.verb, a.path))).collect();
    let mut out = vec![];
    for a in &is.asked {
        if !is.answer(a).is_empty() {
            continue;
        }
        let (path, verb) = (&a.path, a.verb.map(|v| format!("{v} ")).unwrap_or_default());
        let other = || {
            let any = Asked { verb: None, ..a.clone() };
            is.answer(&any).first().map(|i| format!("; there is {} {}", is.routes[*i].verb, is.routes[*i].path))
        };
        let near = || nearest(&is, path, a.verb).map(|r| format!("; nearest is {} {}", r.verb, r.path));
        let hint = || other().or_else(near).unwrap_or_default();
        let before = was.answer(a);
        if let Some(r) = before.first().map(|i| &was.routes[*i]) {
            let what = format!("asks for {verb}{path}, and `{} {}` is gone{}", r.verb, r.path, hint());
            out.push(Astray { file: a.file, line: a.line, what });
        } else if a.sent
            && !now.1.is_test(a.file)
            && missing(&is, a)
            && !known.contains(&name(&format!("{} {:?} {}", now.1.path(a.file), a.verb, a.path)))
        {
            out.push(Astray { file: a.file, line: a.line, what: format!("asks for {verb}{path}, which no route here answers{}", hint()) });
        }
    }
    out
}
