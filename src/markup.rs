//! Vue, Svelte and Astro: scripts and markup in one file.
//!
//! Everything that is not code is blanked out in place, so that what is left parses
//! as one TypeScript file in which every name stands where it stands in the original:
//! `<b @click="save(x)">{{ n }}</b>` becomes `            ;(save(x)) ;( n );    `.

use crate::facts::{Name, name};
use oxc_allocator::Allocator;
use oxc_ast::ast::{BindingPattern, Expression, Statement};
use oxc_parser::{ParseOptions, Parser};
use oxc_span::{GetSpan, SourceType};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Vue,
    Svelte,
    Astro,
}

pub fn dialect(path: &str) -> Option<Dialect> {
    Some(match path.rsplit_once('.')?.1 {
        "vue" => Dialect::Vue,
        "svelte" => Dialect::Svelte,
        "astro" => Dialect::Astro,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy)]
pub struct Script {
    pub start: u32,
    pub end: u32,
    /// Runs once when the file loads, not once for each component made.
    pub once: bool,
}

#[derive(Debug)]
pub struct Markup {
    pub dialect: Dialect,
    /// As long as the file, with everything else blanked out.
    pub code: String,
    pub kind: SourceType,
    pub typed: bool,
    pub scripts: Vec<Script>,
    /// Names the markup itself declares (`v-for="x in xs"`), and from where to where.
    pub locals: Vec<(Name, u32, u32)>,
    /// Where a tag names a component.
    pub tags: Vec<(u32, u32)>,
    pub attrs: Vec<Attr>,
    /// Astro: `{href}` inside a tag inside code, which reads as an attribute.
    pub short: Vec<(u32, u32)>,
    /// Comments and styles: changing these changes nothing that runs.
    pub quiet: Vec<(u32, u32)>,
}

impl Markup {
    pub fn is_local(&self, n: Name, pos: u32) -> bool {
        self.locals.iter().any(|l| l.0 == n && l.1 <= pos && pos < l.2)
    }

    pub fn script_at(&self, pos: u32) -> Option<&Script> {
        self.scripts.iter().find(|s| s.start <= pos && pos < s.end)
    }
}

pub fn read(path: &str, text: &str) -> Option<Markup> {
    let dialect = dialect(path)?;
    let mut r = Reader {
        t: text.as_bytes(),
        text,
        out: text.bytes().map(|b| if matches!(b, b'\n' | b'\r') { b } else { b' ' }).collect(),
        dialect,
        arena: Allocator::default(),
        kind: if dialect == Dialect::Astro { SourceType::tsx() } else { SourceType::mjs() },
        last: 0,
        open: vec![],
        short: vec![],
        attrs: vec![],
        on: None,
        m: (vec![], vec![], vec![], vec![]),
    };
    r.file();
    let typed = r.kind.is_typescript();
    let (short, attrs) = (r.short, r.attrs);
    let (scripts, locals, tags, quiet) = r.m;
    // Only ever whole pieces of the text and spaces: still UTF-8.
    let code = String::from_utf8(r.out).ok()?;
    Some(Markup { dialect, code, kind: r.kind, typed, scripts, locals, tags, attrs, short, quiet })
}

/// `kind` in `<Button :kind="x">`.
#[derive(Debug)]
pub struct Attr {
    pub tag: (u32, u32),
    pub name: String,
    pub pos: u32,
}

/// Something that ends later, with the first of `locals` that is its own.
struct Open<'a> {
    tag: &'a str,
    locals: usize,
}

struct Reader<'a> {
    t: &'a [u8],
    text: &'a str,
    out: Vec<u8>,
    dialect: Dialect,
    arena: Allocator,
    kind: SourceType,
    /// End of the last code written.
    last: usize,
    open: Vec<Open<'a>>,
    short: Vec<(u32, u32)>,
    attrs: Vec<Attr>,
    /// The component whose tag this is.
    on: Option<(u32, u32)>,
    #[allow(clippy::type_complexity)]
    m: (Vec<Script>, Vec<(Name, u32, u32)>, Vec<(u32, u32)>, Vec<(u32, u32)>),
}

const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr", "!doctype", "!DOCTYPE",
];

/// Tags that are elements even where the script has something of the same name.
const HTML: &str = " a abbr address article aside audio b bdi bdo blockquote body button canvas caption cite code colgroup data datalist dd del \
details dfn dialog div dl dt em fieldset figcaption figure footer form h1 h2 h3 h4 h5 h6 head header hgroup html i iframe ins kbd label \
legend li main map mark math menu meter nav noscript object ol optgroup option output p picture pre progress q rp rt ruby s samp script \
search section select slot small span strong style sub summary sup table tbody td template textarea tfoot th thead time title tr u ul var \
video svg animate circle defs desc ellipse filter g image line marker mask path pattern polygon polyline rect set stop switch symbol text \
tspan use view component transition ";

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$') || b >= 0x80
}

impl<'a> Reader<'a> {
    fn file(&mut self) {
        let mut i = 0;
        if self.dialect == Dialect::Astro {
            i = self.frontmatter();
        }
        // The language decides how the markup reads, and may be said below it.
        if self.dialect != Dialect::Astro {
            let mut at = 0;
            while let Some(p) = self.find(at, "<script") {
                let end = self.tag_end(p);
                let lang = self.attribute(p, end, "lang");
                if let Some(k) = match lang {
                    Some("ts" | "typescript") => Some(SourceType::ts()),
                    Some("tsx") => Some(SourceType::tsx()),
                    Some("jsx") if !self.kind.is_typescript() => Some(SourceType::jsx()),
                    _ => None,
                } {
                    self.kind = k;
                }
                at = self.find(end, "</script").unwrap_or(self.t.len());
            }
        }
        self.markup(i, self.t.len());
        i = self.t.len();
        self.close_all(i);
    }

    /// `---`, code, `---` at the top.
    fn frontmatter(&mut self) -> usize {
        let start = self.t.iter().position(|b| !b.is_ascii_whitespace()).unwrap_or(0);
        if !self.text[start..].starts_with("---") {
            return 0;
        }
        let from = start + 3;
        let mut at = from;
        while let Some(p) = self.find(at, "---") {
            let line = self.text[..p].rfind('\n').map_or(0, |n| n + 1);
            if self.text[line..p].trim().is_empty() {
                self.script(from, p, false);
                self.out[p] = b';';
                return p + 3;
            }
            at = p + 3;
        }
        0
    }

    fn script(&mut self, a: usize, b: usize, once: bool) {
        self.out[a..b].copy_from_slice(&self.t[a..b]);
        if a > 0 && self.out[a - 1] == b' ' {
            self.out[a - 1] = b';';
        }
        self.last = b;
        self.m.0.push(Script { start: a as u32, end: b as u32, once });
    }

    fn find(&self, from: usize, what: &str) -> Option<usize> {
        memmem(&self.t[from.min(self.t.len())..], what.as_bytes()).map(|p| p + from)
    }

    /// Of the tag that starts at `p`: just past its `>`.
    fn tag_end(&self, p: usize) -> usize {
        let mut i = p + 1;
        while i < self.t.len() {
            match self.t[i] {
                b'>' => return i + 1,
                q @ (b'"' | b'\'') if self.t[i - 1] == b'=' || self.t[i - 1].is_ascii_whitespace() => {
                    i = self.t[i + 1..].iter().position(|b| *b == q).map_or(self.t.len(), |n| i + n + 2);
                }
                b'{' if self.dialect != Dialect::Vue => i = self.closing(i, self.t.len()).map_or(i + 1, |e| e + 1),
                _ => i += 1,
            }
        }
        self.t.len()
    }

    /// The plain value of an attribute; an empty one for `<script setup>`.
    fn attribute(&self, from: usize, to: usize, what: &str) -> Option<&'a str> {
        let tag = &self.text[from..to];
        let mut at = 0;
        while let Some(p) = tag[at..].find(what).map(|p| p + at) {
            at = p + what.len();
            let after = tag[at..].chars().next().unwrap_or('>');
            if !tag[..p].ends_with(|c: char| c.is_whitespace()) || is_word(after as u8) || matches!(after, '-' | ':') {
                continue;
            }
            let rest = tag[at..].trim_start();
            return Some(match rest.strip_prefix('=').map(str::trim_start) {
                Some(v) if v.starts_with(['"', '\'']) => v[1..].split(&v[..1]).next().unwrap_or(""),
                Some(v) => v.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or(""),
                None => "",
            });
        }
        None
    }

    /// Text and tags from `i` to `end`.
    fn markup(&mut self, mut i: usize, end: usize) {
        while i < end {
            match self.t[i] {
                b'<' if self.text[i..].starts_with("<!--") => {
                    let to = self.find(i, "-->").map_or(end, |e| e + 3).min(end);
                    self.m.3.push((i as u32, to as u32));
                    i = to;
                }
                b'<' if self.t.get(i + 1) == Some(&b'/') => {
                    let to = self.find(i, ">").map_or(end, |e| e + 1).min(end);
                    let tag = self.word(i + 2);
                    self.close(tag, i);
                    i = to;
                }
                b'<' if self.t.get(i + 1).is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'!' | b'_' | b'$')) => {
                    i = self.tag(i, end)
                }
                b'{' if self.dialect == Dialect::Vue => {
                    if self.t.get(i + 1) == Some(&b'{')
                        && let Some(e) = self.find(i + 2, "}}").filter(|e| *e <= end)
                    {
                        self.value(i + 2, e);
                        i = e + 2;
                    } else {
                        i += 1;
                    }
                }
                b'{' => i = self.brace(i, end),
                _ => i += 1,
            }
        }
    }

    /// The name of a tag, with what dots and dashes hold together.
    fn word(&self, at: usize) -> &'a str {
        let n = self.t[at..].iter().take_while(|b| is_word(**b) || matches!(b, b'-' | b'.' | b':' | b'!')).count();
        &self.text[at..at + n]
    }

    fn tag(&mut self, p: usize, end: usize) -> usize {
        let tag = self.word(p + 1);
        let to = self.tag_end(p).min(end);
        let empty = self.text[..to].ends_with("/>") || VOID.contains(&tag);
        let top = self.open.is_empty();
        match tag {
            "script" | "style" => {
                let close = self.find(to, if tag == "script" { "</script" } else { "</style" }).unwrap_or(end).min(end);
                if empty {
                    return to;
                }
                if tag == "style" {
                    self.m.3.push((to as u32, close as u32));
                } else if top && self.dialect != Dialect::Astro {
                    let has = |what: &str| self.attribute(p, to, what);
                    let once = match self.dialect {
                        Dialect::Vue => has("setup").is_none(),
                        _ => has("module").is_some() || has("context") == Some("module"),
                    };
                    self.script(to, close, once);
                }
                return self.tag_end(close).min(end);
            }
            _ => {}
        }
        // Another language, or other data: `<i18n>`, `<docs>`.
        if self.dialect == Dialect::Vue && top && (tag != "template" || self.attribute(p, to, "lang").is_some_and(|l| l != "html")) {
            return self.find(to, &format!("</{tag}")).map_or(end, |c| self.tag_end(c)).min(end);
        }
        let before = self.m.2.len();
        self.component(p + 1, tag);
        self.on = self.m.2.get(before).copied();
        self.open.push(Open { tag, locals: self.m.1.len() });
        self.attributes(p + 1 + tag.len(), to);
        self.on = None;
        if empty {
            self.close(tag, to);
        }
        to
    }

    /// Ends the element `tag`, and those inside it that nothing ended.
    fn close(&mut self, tag: &str, at: usize) {
        let Some(n) = self.open.iter().rposition(|o| o.tag == tag) else { return };
        let from = self.open[n].locals;
        self.open.truncate(n);
        self.end_locals(from, at);
    }

    fn close_all(&mut self, at: usize) {
        self.open.clear();
        self.end_locals(0, at);
    }

    fn end_locals(&mut self, from: usize, at: usize) {
        self.m.1[from..].iter_mut().filter(|l| l.2 == u32::MAX).for_each(|l| l.2 = at as u32);
    }

    /// `<MyButton`, `<my-button`, `<Menu.Item`: a use of what the script calls that.
    fn component(&mut self, at: usize, tag: &str) {
        let same = !tag.contains(['-', ':']);
        if tag.starts_with('!') || tag.contains(':') || same && HTML.split(' ').any(|h| h == tag) || VOID.contains(&tag) {
            return;
        }
        if same {
            // `<price>` is `Price`, if that is what the script calls it.
            let upper = pascal(tag);
            if self.dialect == Dialect::Vue && upper != tag && !tag.contains('.') && self.has_word(&upper) {
                return self.name(at, &upper);
            }
            // `a.b`, not `a.`
            if tag.split('.').all(|p| p.starts_with(|c: char| c.is_alphabetic() || matches!(c, '_' | '$'))) {
                self.name(at, tag);
            }
        } else if self.dialect == Dialect::Vue && !tag.contains('.') {
            self.name(at, &pascal(tag));
        }
    }

    fn has_word(&self, w: &str) -> bool {
        let part = |b: Option<&u8>| b.is_some_and(|b| is_word(*b));
        self.text.match_indices(w).any(|(p, _)| !part(p.checked_sub(1).and_then(|p| self.t.get(p))) && !part(self.t.get(p + w.len())))
    }

    /// Writes a name as a statement of its own.
    fn name(&mut self, at: usize, word: &str) {
        let to = at + word.len();
        self.out[at - 1] = b';';
        self.out[at..to].copy_from_slice(word.as_bytes());
        self.semicolon(to);
        self.last = to;
        self.m.2.push((at as u32, to as u32));
    }

    fn semicolon(&mut self, at: usize) {
        if self.out.get(at) == Some(&b' ') {
            self.out[at] = b';';
        }
    }

    fn attributes(&mut self, mut i: usize, to: usize) {
        while i < to {
            let b = self.t[i];
            if b.is_ascii_whitespace() || matches!(b, b'/' | b'>') {
                i += 1;
                continue;
            }
            if b == b'{' && self.dialect != Dialect::Vue {
                let word = self.text[i + 1..to].trim_start();
                let n = word.bytes().take_while(|b| is_word(*b)).count();
                if word[n..].trim_start().starts_with('}') {
                    self.passed(to - word.len(), &word[..n]);
                }
                i = self.brace(i, to);
                continue;
            }
            let from = i;
            // `:[key]="x"`, `@update:model-value.lazy="y"`
            while i < to
                && !self.t[i].is_ascii_whitespace()
                && !matches!(self.t[i], b'=' | b'>')
                && !(self.t[i] == b'/' && self.t[i + 1] == b'>')
            {
                i += 1;
            }
            if i == from {
                i += 1;
                continue;
            }
            let key = &self.text[from..i];
            let mut v = i;
            while v < to && self.t[v].is_ascii_whitespace() {
                v += 1;
            }
            if self.t.get(v) != Some(&b'=') || v >= to {
                self.attribute_read(from, key, None);
                continue;
            }
            v += 1;
            while v < to && self.t[v].is_ascii_whitespace() {
                v += 1;
            }
            let (a, b) = match self.t.get(v) {
                Some(q @ (b'"' | b'\'')) => {
                    let e = self.t[v + 1..to].iter().position(|c| c == q).map_or(to, |n| v + 1 + n);
                    i = (e + 1).min(to);
                    (v + 1, e)
                }
                Some(b'{') if self.dialect != Dialect::Vue => {
                    self.attribute_read(from, key, Some((v, v)));
                    i = self.brace(v, to);
                    continue;
                }
                _ => {
                    let e = self.t[v..to].iter().position(|c| c.is_ascii_whitespace() || *c == b'>').map_or(to, |n| v + n);
                    i = e;
                    (v, e)
                }
            };
            self.attribute_read(from, key, Some((a, b)));
        }
    }

    /// The tag being read is given `name`.
    fn passed(&mut self, at: usize, name: &str) {
        let plain = !name.is_empty() && name.bytes().all(|b| is_word(b) || b == b'-');
        if let Some(tag) = self.on.filter(|_| plain && !name.starts_with("data-") && !name.starts_with("aria-")) {
            let p = pascal(name);
            let name = if name.contains('-') { format!("{}{}", &name[..1], &p[1..]) } else { name.to_string() };
            self.attrs.push(Attr { tag, name, pos: at as u32 });
        }
    }

    fn attribute_read(&mut self, at: usize, key: &'a str, value: Option<(usize, usize)>) {
        match self.dialect {
            Dialect::Vue => {
                let start = ["v-bind:", "v-model:", ":", "."].iter().find(|p| key.starts_with(**p)).map_or(0, |p| p.len());
                let arg = key[start..].split('.').next().unwrap_or("");
                if arg == "v-model" {
                    self.passed(at, "modelValue");
                } else if start > 0 || !key.starts_with(['@', '#']) && !key.starts_with("v-") {
                    self.passed(at + start, arg);
                }
            }
            _ => {
                let start = if key.starts_with("bind:") { 5 } else { 0 };
                self.passed(at + start, &key[start..]);
            }
        }
        match self.dialect {
            Dialect::Astro => {}
            Dialect::Svelte => {
                // `class="a {b}"`
                if let Some((a, b)) = value {
                    self.markup(a, b);
                }
                let Some((what, arg)) = key.split_once(':') else { return };
                let arg = arg.split('|').next().unwrap_or("");
                let from = at + what.len() + 1;
                let plain = !arg.is_empty() && arg.bytes().all(|b| is_word(b) || b == b'.');
                match what {
                    "use" | "transition" | "in" | "out" | "animate" if plain => self.used(from, arg),
                    "bind" | "class" | "style" if plain && value.is_none() => self.used(from, arg),
                    "let" if plain && value.is_none() => self.local(arg, at),
                    "let" => {
                        if let Some((a, _)) = value
                            && let Some(e) = self.closing(a, self.t.len())
                        {
                            self.pattern(a + 1, e, at);
                        }
                    }
                    _ => {}
                }
            }
            Dialect::Vue => {
                let bound = key.starts_with([':', '.', '@', '#']) || key.starts_with("v-");
                if !bound {
                    return;
                }
                let word = key.split([':', '.']).next().unwrap_or("");
                let Some((a, b)) = value else {
                    // `:title` alone is `:title="title"`.
                    let arg = key.strip_prefix(':').or_else(|| key.strip_prefix("v-bind:")).unwrap_or("");
                    if !arg.is_empty() && arg.bytes().all(is_word) {
                        self.used(at + key.len() - arg.len(), arg);
                    } else if key.starts_with("v-") {
                        self.directive(at, word);
                    }
                    return;
                };
                match word {
                    "v-for" => self.each(a, b, at),
                    "v-slot" | "slot-scope" => self.pattern(a, b, at),
                    _ if key.starts_with('#') => self.pattern(a, b, at),
                    _ if key.starts_with('@') || word == "v-on" => {
                        if !self.value(a, b) {
                            self.statements(a, b);
                        }
                    }
                    _ => {
                        self.value(a, b);
                        if key.starts_with("v-") {
                            self.directive(at, word);
                        }
                    }
                }
            }
        }
    }

    /// `v-focus` is `vFocus` in the script.
    fn directive(&mut self, at: usize, word: &str) {
        const OWN: &[&str] = &[
            "v-if",
            "v-else-if",
            "v-else",
            "v-show",
            "v-model",
            "v-bind",
            "v-on",
            "v-html",
            "v-text",
            "v-memo",
            "v-once",
            "v-pre",
            "v-cloak",
            "v-is",
        ];
        if !OWN.contains(&word) && at > self.last {
            let n = pascal(word);
            let n = format!("v{}", &n[1..]);
            self.name(at, &n);
            self.m.2.pop();
        }
    }

    /// Writes a name that is used as it stands.
    fn used(&mut self, at: usize, word: &str) {
        self.name(at, word);
        self.m.2.pop();
    }

    fn local(&mut self, word: &str, from: usize) {
        self.m.1.push((name(word), from as u32, u32::MAX));
    }

    /// `(x, i) in xs`
    fn each(&mut self, a: usize, b: usize, at: usize) {
        let s = &self.text[a..b];
        let split = [" in ", " of ", "\nin ", " in\n", " of\n"].iter().filter_map(|w| s.find(w)).min();
        let Some(p) = split else {
            self.value(a, b);
            return;
        };
        self.value(a + p + 4, b);
        let left = s[..p].trim();
        let inner = left.strip_prefix('(').and_then(|l| l.strip_suffix(')')).unwrap_or(left);
        self.names_of(inner, at);
    }

    /// Declares the names a pattern binds, in the element that starts before `at`.
    fn pattern(&mut self, a: usize, b: usize, at: usize) {
        let s = self.text.get(a..b).unwrap_or("");
        self.names_of(s, at);
    }

    fn names_of(&mut self, s: &str, at: usize) {
        if s.trim().is_empty() {
            return;
        }
        if s.bytes().all(is_word) {
            return self.local(s, at);
        }
        let code = format!("({s})=>0");
        let mut out = vec![];
        {
            let ret = Parser::new(&self.arena, self.arena.alloc_str(&code), SourceType::ts()).parse();
            if ret.diagnostics.is_empty()
                && let Some(Statement::ExpressionStatement(e)) = ret.program.body.first()
                && let Expression::ArrowFunctionExpression(f) = &e.expression
            {
                f.params.items.iter().for_each(|p| bound(&p.pattern, &mut out));
                f.params.rest.iter().for_each(|r| bound(&r.rest.argument, &mut out));
            }
        }
        self.arena.reset();
        self.m.1.extend(out.into_iter().map(|n| (n, at as u32, u32::MAX)));
    }

    /// Keeps the expression from `a` to `b`, if it is one.
    fn value(&mut self, a: usize, b: usize) -> bool {
        let s = &self.text[a..b];
        if s.trim().is_empty() || !self.parses(&format!("({s})"), true) {
            return false;
        }
        self.write(a, b, b'(', b')');
        true
    }

    fn statements(&mut self, a: usize, b: usize) {
        let s = &self.text[a..b];
        if !s.trim().is_empty() && self.parses(&format!("{{{s}}}"), false) {
            self.write(a, b, b'{', b'}');
        }
    }

    fn write(&mut self, a: usize, b: usize, open: u8, close: u8) {
        self.out[a..b].copy_from_slice(&self.t[a..b]);
        let plain =
            !matches!(self.text[a..b].trim_start().as_bytes().first(), Some(b'{')) && !self.text[a..b].trim_start().starts_with("function");
        if a >= self.last + 2 && self.out[a - 2] == b' ' || !plain {
            if a >= 2 && matches!(self.out[a - 2], b' ') {
                self.out[a - 2] = b';';
            }
            self.out[a - 1] = open;
            self.out[b] = close;
        } else {
            // `{a}{b}` leaves no room for more.
            self.out[a - 1] = b';';
            self.out[b] = b';';
        }
        self.last = b + 1;
    }

    fn parses(&mut self, code: &str, one: bool) -> bool {
        // Nothing to learn from `"text"` or `12`, and most are a name.
        let ok = {
            let opts = ParseOptions { preserve_parens: false, ..ParseOptions::default() };
            let ret = Parser::new(&self.arena, self.arena.alloc_str(code), self.kind).with_options(opts).parse();
            ret.diagnostics.is_empty()
                && ret.program.directives.is_empty()
                && ret.program.body.len() == 1
                && match &ret.program.body[0] {
                    Statement::ExpressionStatement(s) => one && s.span().end as usize == code.len(),
                    Statement::BlockStatement(s) => !one && s.span().end as usize == code.len(),
                    _ => false,
                }
        };
        self.arena.reset();
        ok
    }

    /// Where the bracket at `i` closes, minding strings and comments.
    fn closing(&self, i: usize, end: usize) -> Option<usize> {
        let mut depth = 0;
        let mut i = i;
        // Brackets of `${..}` inside a template string.
        let mut quoted: Vec<i32> = vec![];
        while i < end {
            match self.t[i] {
                b'{' | b'(' | b'[' => depth += 1,
                b'}' | b')' | b']' => {
                    depth -= 1;
                    if quoted.last() == Some(&depth) {
                        quoted.pop();
                        i = self.quoted(i + 1, end);
                        if i < end && self.t[i] == b'{' {
                            quoted.push(depth);
                            depth += 1;
                        }
                    }
                    if depth == 0 {
                        return Some(i);
                    }
                }
                b'`' => {
                    i = self.quoted(i + 1, end);
                    if i < end && self.t[i] == b'{' {
                        quoted.push(depth);
                        depth += 1;
                    }
                }
                // The one in `don't` starts nothing.
                q @ (b'"' | b'\'') if i == 0 || !is_word(self.t[i - 1]) => {
                    let mut j = i + 1;
                    while j < end && self.t[j] != q && self.t[j] != b'\n' {
                        j += 1 + usize::from(self.t[j] == b'\\');
                    }
                    if j < end && self.t[j] == q {
                        i = j;
                    }
                }
                b'/' if self.t.get(i + 1) == Some(&b'*') => i = self.find(i + 2, "*/").map_or(end, |e| e + 1),
                b'/' if self.t.get(i + 1) == Some(&b'/') && self.t[i - 1].is_ascii_whitespace() => {
                    i = self.find(i, "\n").unwrap_or(end);
                }
                _ => {}
            }
            i += 1;
        }
        None
    }

    /// From inside a template string: its end, or the `{` of the next `${`.
    fn quoted(&self, mut i: usize, end: usize) -> usize {
        while i < end {
            match self.t[i] {
                b'\\' => i += 1,
                b'`' => return i,
                b'$' if self.t.get(i + 1) == Some(&b'{') => return i + 1,
                _ => {}
            }
            i += 1;
        }
        end
    }

    /// `{..}` in Svelte and Astro; gives where to go on.
    fn brace(&mut self, i: usize, end: usize) -> usize {
        let Some(e) = self.closing(i, end) else { return i + 1 };
        let (mut a, b) = (i + 1, e);
        if self.dialect == Dialect::Astro {
            self.jsx(a, b);
            return e + 1;
        }
        let s = &self.text[a..b];
        a += s.len() - s.trim_start().len();
        let s = &self.text[a..b];
        let word = s.split(|c: char| c.is_whitespace() || c == '(').next().unwrap_or("");
        let rest = a + word.len();
        match word {
            _ if s.starts_with("...") => {
                self.value(a + 3, b);
            }
            "#if" | "#key" | "@html" | "@render" | "@attach" | "@debug" => {
                self.value(rest, b);
                if s.starts_with('#') {
                    self.open.push(Open { tag: &word[1..], locals: self.m.1.len() });
                }
            }
            "#await" | "#each" => {
                self.open.push(Open { tag: &word[1..], locals: self.m.1.len() });
                let inner = &self.text[rest..b];
                let seps: &[&str] = if word == "#each" { &[" as "] } else { &[" then ", " catch ", " then", " catch"] };
                // The last that leaves an expression before it and a pattern after it.
                let at = seps.iter().flat_map(|w| inner.rmatch_indices(w).map(|(p, w)| (p, w.len()))).collect::<Vec<_>>();
                let whole = |p: usize, n: usize| rest + p + n == b || self.t[rest + p + n - 1] == b' ';
                let hit = at.into_iter().filter(|(p, n)| whole(*p, *n)).find(|(p, _)| self.value(rest, rest + p));
                match hit {
                    Some((p, n)) => self.each_as(rest + p + n, b, i, word == "#each"),
                    None => {
                        self.value(rest, b);
                    }
                }
            }
            ":then" | ":catch" => self.pattern(rest, b, i),
            ":else" => {
                if let Some(c) = self.text[rest..b].trim_start().strip_prefix("if ") {
                    self.value(b - c.len(), b);
                }
            }
            "#snippet" => {
                let inner = self.text[rest..b].trim();
                let (n, params) = inner.split_once('(').unwrap_or((inner, ")"));
                self.local(n.split('<').next().unwrap_or(n).trim(), 0);
                self.open.push(Open { tag: "snippet", locals: self.m.1.len() });
                self.names_of(params.rsplit_once(')').map_or("", |p| p.0), i);
            }
            "@const" | "const" | "let" => {
                if let Some((p, _)) = self.text[rest..b].match_indices('=').find(|(p, _)| {
                    let after = self.text[rest + p + 1..b].as_bytes().first();
                    !matches!(after, Some(b'=' | b'>'))
                }) {
                    self.value(rest + p + 1, b);
                    let from = self.open.last().map_or(0, |_| i);
                    self.pattern(rest, rest + p, from);
                }
            }
            _ if s.starts_with('/') && !s.starts_with("/*") && !s.starts_with("//") => self.close(word[1..].trim(), i),
            _ => {
                self.value(a, b);
            }
        }
        e + 1
    }

    /// `item, i (item.id)` after `as`.
    fn each_as(&mut self, a: usize, b: usize, at: usize, key: bool) {
        let s = &self.text[a..b];
        let t = s.trim_end();
        if key
            && t.ends_with(')')
            && let Some(p) = t.rfind(" (").filter(|p| self.closing(a + p + 1, b) == Some(a + t.len() - 1))
        {
            self.names_of(&s[..p], at);
            self.value(a + p + 2, a + t.len() - 1);
            return;
        }
        self.names_of(s, at);
    }

    /// `{items.map((i) => <li>{i}</li>)}`: JSX, but for what HTML allows.
    fn jsx(&mut self, a: usize, b: usize) {
        let s = &self.text[a..b];
        if s.trim().is_empty() {
            return;
        }
        if let Some(rest) = s.trim_start().strip_prefix("...") {
            self.value(b - rest.len(), b);
            return;
        }
        let mut code = s.as_bytes().to_vec();
        let mut short = vec![];
        if s.contains('<') {
            let mut i = 0;
            while let Some(p) = s[i..].find('<').map(|p| p + i) {
                i = p + 1;
                let blank = |code: &mut Vec<u8>, from: usize, to: usize| {
                    code[from..to].iter_mut().filter(|c| **c != b'\n').for_each(|c| *c = b' ');
                };
                if s[p..].starts_with("<!--") {
                    let to = s[p..].find("-->").map_or(s.len(), |e| p + e + 3);
                    blank(&mut code, p, to);
                    i = to;
                    continue;
                }
                let tag = self.word(a + p + 1);
                if tag.is_empty() {
                    continue;
                }
                let to = self.tag_end(a + p) - a;
                // `<a {href}>`: an attribute without a value will do.
                for (q, _) in s.get(p..to).unwrap_or("").match_indices(" {").map(|(q, w)| (q + p, w)) {
                    let n = s[q + 2..].bytes().take_while(|b| is_word(*b)).count();
                    if n > 0 && s[q + 2 + n..].starts_with('}') {
                        code[q + 1] = b' ';
                        code[q + 2 + n] = b' ';
                        short.push(((a + q + 2) as u32, (a + q + 2 + n) as u32));
                    }
                }
                if matches!(tag, "script" | "style") && to <= s.len() && !s[..to].ends_with("/>") {
                    let end = s[to..].find("</").map_or(s.len(), |e| to + e);
                    blank(&mut code, to, end);
                    i = end;
                }
                if VOID.contains(&tag) {
                    if to <= s.len() && !s[..to].ends_with("/>") {
                        // What is left reads as text with `{..}` in it.
                        blank(&mut code, p, p + 1 + tag.len());
                        blank(&mut code, to - 1, to);
                    }
                }
            }
        }
        let Ok(text) = String::from_utf8(code) else { return };
        if self.parses(&format!("({text})"), true) {
            self.out[a..b].copy_from_slice(text.as_bytes());
            if a >= 2 && self.out[a - 2] == b' ' && a >= self.last + 2 {
                self.out[a - 2] = b';';
                self.out[a - 1] = b'(';
                self.out[b] = b')';
            } else {
                self.out[a - 1] = b';';
                self.out[b] = b';';
            }
            self.last = b + 1;
            self.short.extend(short);
        } else {
            // At least what stands in braces inside it.
            self.markup(a, b);
        }
    }
}

fn bound(p: &BindingPattern, out: &mut Vec<Name>) {
    match p {
        BindingPattern::BindingIdentifier(b) => out.push(name(&b.name)),
        BindingPattern::AssignmentPattern(a) => bound(&a.left, out),
        BindingPattern::ObjectPattern(o) => {
            o.properties.iter().for_each(|p| bound(&p.value, out));
            o.rest.iter().for_each(|r| bound(&r.argument, out));
        }
        BindingPattern::ArrayPattern(a) => {
            a.elements.iter().filter_map(|e| e.as_binding_pattern()).for_each(|p| bound(p, out));
            a.rest.iter().for_each(|r| bound(&r.argument, out));
        }
    }
}

/// `MyButton` for `my-button`.
fn pascal(tag: &str) -> String {
    tag.split('-')
        .map(|p| {
            let mut c = p.chars();
            c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
        })
        .collect()
}

fn memmem(hay: &[u8], needle: &[u8]) -> Option<usize> {
    let first = *needle.first()?;
    let mut at = 0;
    while let Some(p) = hay[at..].iter().position(|b| *b == first) {
        if hay[at + p..].starts_with(needle) {
            return Some(at + p);
        }
        at += p + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(path: &str, text: &str) -> Markup {
        let m = read(path, text).unwrap();
        assert_eq!(m.code.len(), text.len());
        let a = Allocator::default();
        let ret = Parser::new(&a, &m.code, m.kind).parse();
        assert!(ret.diagnostics.is_empty(), "{:?}\n{}", ret.diagnostics, m.code);
        m
    }

    /// Every one of these stands in the code where it stands in the text.
    fn kept(m: &Markup, text: &str, words: &[&str]) {
        for w in words {
            let at = text.match_indices(w).any(|(p, _)| m.code[p..].starts_with(w));
            assert!(at, "{w}\n{}", m.code);
        }
    }

    #[test]
    fn vue() {
        let t = "<template>\n  <!-- it's {{ gone }} -->\n  <my-card v-for=\"(u, i) in users\" :key=\"u.id\" :title @click=\"pick(u)\" @x=\"a = 1; go()\">\n    {{ label(u) }}{{ i + 1 }} it's\n    <Menu.Item v-slot=\"{ open: o }\" v-focus v-if=\"o && ready\"/>\n  </my-card>\n  <input v-model=\"text\">\n  <p>{{ u }}</p>\n</template>\n\n<script setup lang=\"ts\">\nimport MyCard from './MyCard.vue'\nconst users: string[] = []\n</script>\n<style>a { b: c }</style>\n";
        let m = code("a.vue", t);
        kept(&m, t, &["users\"", "label(u)", "pick(u)", "go()", "i + 1", "Menu.Item", "ready", "text"].map(|w| w.trim_end_matches('"')));
        assert!(m.typed && !m.code.contains("gone") && !m.code.contains("b: c") && m.code.contains("MyCard ") && m.code.contains("vFocus"));
        let at = |w: &str| t.find(w).unwrap() as u32;
        assert!(m.is_local(name("u"), at("label(u)")) && m.is_local(name("i"), at("i + 1")) && m.is_local(name("o"), at("o && ready")));
        assert!(!m.is_local(name("u"), at("{{ u }}")) && !m.scripts[0].once);
    }

    #[test]
    fn svelte() {
        let t = "<script context=\"module\">export const x = 1</script>\n<script lang=\"ts\">\n  let { a }: { a: number } = $props();\n</script>\n\n{#each rows.filter((r) => r.ok) as row, n (row.id)}\n  <Row {row} {...rest} on:click={() => open(row)} class=\"x {tone(n)}\" use:tip bind:value transition:fly|local={{ y: 1 }} />{a}{b}\n{:else}\n  <p>don't {@html body}</p>\n{/each}\n{#await load() then { data }}{data}{:catch e}{e.message}{/await}\n{#snippet cell(v: string)}{v}{/snippet}\n{@render cell(a)}\n{row}\n";
        let m = code("a.svelte", t);
        kept(&m, t, &["rows.filter", "open(row)", "tone(n)", "tip", "fly", "body", "load()", "Row", "rest", "{ y: 1 }"]);
        let at = |w: &str| t.find(w).unwrap() as u32;
        assert!(
            m.is_local(name("row"), at("open(row)")) && m.is_local(name("n"), at("tone(n)")) && !m.is_local(name("row"), at("{row}\n"))
        );
        assert!(m.is_local(name("e"), at("e.message")) && m.is_local(name("v"), at("{v}")) && m.is_local(name("cell"), at("cell(a)")));
        assert!(m.scripts[0].once && !m.scripts[1].once);
    }

    #[test]
    fn astro() {
        let t = "---\nimport Card from './Card.astro';\nif (!Astro.props.x) return Astro.redirect('/');\nconst posts = await all();\n---\n<!doctype html>\n<Layout title={title}>\n  {posts.map((p) => <li>it's <br> {p.name} <img src={p.src}><Card {...p} /></li>)}\n  {a && <A /><B on={b} />}\n</Layout>\n<style>a{b:c}</style>\n<script>let z = 1</script>\n";
        let m = read("a.astro", t).unwrap();
        let a = Allocator::default();
        let opts = ParseOptions { allow_return_outside_function: true, ..ParseOptions::default() };
        let ret = Parser::new(&a, &m.code, m.kind).with_options(opts).parse();
        assert!(ret.diagnostics.is_empty(), "{:?}\n{}", ret.diagnostics, m.code);
        kept(
            &m,
            t,
            &["Layout", "title}", "p.name", "p.src", "<Card", "B on", "b}"].map(|w| w.trim_end_matches(['}', ' ']).trim_end_matches(" on")),
        );
        assert!(!m.code.contains("b:c") && !m.code.contains("let z"));
    }
}
