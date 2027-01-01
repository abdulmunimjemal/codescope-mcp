//! Words of C and C++, and the lines that start with `#`.

use crate::facts::{Name, name};

pub type K = u16;

macro_rules! kinds {
    ($($n:ident)*) => { kinds!(@ 200u16; $($n)*); };
    (@ $at:expr; $n:ident $($r:ident)*) => { pub const $n: K = $at; kinds!(@ $at + 1; $($r)*); };
    (@ $at:expr;) => {};
}

/// Single signs are their own number. These are the rest.
pub mod k {
    use super::K;
    kinds! { ID NUM STR CHR ARROW SCOPE DOTS SHL LE GE EQ NE AND OR INC DEC ASSIGN GLUE
    // Words for types, and for what else can start a declaration.
    TYPE QUAL TYPEDEF STATIC EXTERN SPEC ATTR ASM STRUCT UNION ENUM CLASS TYPENAME TYPEOF AUTO ATOMIC
    IF ELSE WHILE FOR DO SWITCH CASE DEFAULT JUMP RETURN GOTO SIZEOF ASSERT GENERIC LIT
    NAMESPACE USING TEMPLATE ACCESS OPERATOR NEW DELETE THIS THROW TRY CATCH NOEXCEPT CASTS TYPEID CO FRIEND
    CONCEPT REQUIRES EXTENSION }
    pub const EOF: K = 0;
}

fn keyword(s: &str, cpp: bool) -> K {
    match s {
        "void" | "char" | "short" | "int" | "long" | "float" | "double" | "signed" | "unsigned" | "bool" | "_Bool" | "__int128"
        | "__int64" | "_Complex" | "__signed__" | "__signed" | "_Float16" | "__complex__" => k::TYPE,
        "const" | "volatile" | "restrict" | "__restrict" | "__restrict__" | "__const" | "__volatile__" | "__volatile" | "__const__" => {
            k::QUAL
        }
        "typedef" => k::TYPEDEF,
        "static" => k::STATIC,
        "extern" => k::EXTERN,
        "inline" | "__inline" | "__inline__" | "__forceinline" | "register" | "_Thread_local" | "thread_local" | "__thread"
        | "_Noreturn" => k::SPEC,
        "__extension__" => k::EXTENSION,
        "__attribute__" | "__attribute" | "__declspec" | "_Alignas" | "alignas" => k::ATTR,
        "asm" | "__asm__" | "__asm" => k::ASM,
        "struct" => k::STRUCT,
        "union" => k::UNION,
        "enum" => k::ENUM,
        "typeof" | "__typeof__" | "__typeof" | "typeof_unqual" => k::TYPEOF,
        "_Atomic" => k::ATOMIC,
        "auto" | "__auto_type" => k::AUTO,
        "if" => k::IF,
        "else" => k::ELSE,
        "while" => k::WHILE,
        "for" => k::FOR,
        "do" => k::DO,
        "switch" => k::SWITCH,
        "case" => k::CASE,
        "default" => k::DEFAULT,
        "break" | "continue" => k::JUMP,
        "return" => k::RETURN,
        "goto" => k::GOTO,
        "sizeof" | "_Alignof" | "alignof" | "__alignof__" | "__alignof" => k::SIZEOF,
        "_Static_assert" | "static_assert" => k::ASSERT,
        "_Generic" => k::GENERIC,
        "true" | "false" | "nullptr" => k::LIT,
        _ if !cpp => k::ID,
        "wchar_t" | "char8_t" | "char16_t" | "char32_t" => k::TYPE,
        "class" => k::CLASS,
        "typename" => k::TYPENAME,
        "decltype" => k::TYPEOF,
        "constexpr" | "consteval" | "constinit" | "virtual" | "explicit" | "mutable" => k::SPEC,
        "friend" => k::FRIEND,
        "namespace" => k::NAMESPACE,
        "using" => k::USING,
        "template" => k::TEMPLATE,
        "public" | "private" | "protected" => k::ACCESS,
        "operator" => k::OPERATOR,
        "new" => k::NEW,
        "delete" => k::DELETE,
        "this" => k::THIS,
        "throw" => k::THROW,
        "try" => k::TRY,
        "catch" => k::CATCH,
        "noexcept" => k::NOEXCEPT,
        "static_cast" | "dynamic_cast" | "const_cast" | "reinterpret_cast" => k::CASTS,
        "typeid" => k::TYPEID,
        "co_await" | "co_yield" | "co_return" => k::CO,
        "concept" => k::CONCEPT,
        "requires" => k::REQUIRES,
        "and" => k::AND,
        "or" => k::OR,
        "not" => '!' as K,
        _ => k::ID,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tok {
    pub k: K,
    pub s: u32,
    pub e: u32,
    pub line: u32,
    /// Which branch of an `#if` it is in: 0 for none.
    pub cond: u32,
    /// The first on its line.
    pub nl: bool,
}

/// `#define`
pub struct Define {
    pub name: Tok,
    pub params: Option<Vec<Tok>>,
    pub rest: bool,
    /// `args...`: by a name of its own.
    pub named: bool,
    pub body: Vec<Tok>,
    /// Where the parentheses end, or the name.
    pub head: u32,
    pub start: u32,
    pub end: u32,
    pub end_line: u32,
    pub cond: u32,
}

/// A whole `#if .. #endif`: where it starts among the words, and its branches.
struct Group {
    parts: Vec<(usize, usize)>,
    /// What each branch asks: never, always, only in C++ (or only not), or something else.
    asks: Vec<Ask>,
    ids: Vec<u32>,
    /// The question as such, and whether the branch is there on a yes.
    said: Vec<(u64, bool)>,
    words: Vec<String>,
    guard: bool,
    /// `#ifndef X` and then `#define X`: it is so from here on in every build.
    given: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Ask {
    Never,
    Always,
    Cpp,
    NotCpp,
    Some,
    Else,
}

#[derive(Default)]
pub struct Lexed {
    pub toks: Vec<Tok>,
    /// What each branch asks about, with those around it and beside it, as words.
    pub about: Vec<Vec<Name>>,
    /// What is so in each branch: a question, and the answer.
    pub holds: Vec<Vec<(u64, bool)>>,
    /// The first branch of the `#if` each belongs to, and how many it has, if one of them is always there.
    pub fork: Vec<(u32, u32)>,
    /// Left out of `toks`: another branch stands there in its place.
    pub aside: Vec<Tok>,
    pub defines: Vec<Define>,
    /// `#include`: path, in quotes, line, position, branch.
    pub includes: Vec<(String, bool, u32, u32, u32)>,
    /// Names in conditions and after `#undef`.
    pub asked: Vec<Tok>,
    pub quiet: Vec<(u32, u32)>,
    /// By branch: whether it differs between builds (that of a guard around the whole file
    /// does not), and the one around it.
    pub soft: Vec<bool>,
    up: Vec<u32>,
    /// Some branches could not be read side by side.
    pub picked: bool,
    /// Text the lexer could not make sense of: `@`.
    pub strange: bool,
}

impl Lexed {
    /// The innermost branch at or around `c` that differs between builds, or 0.
    pub fn around(&self, c: u32) -> u32 {
        self.build(self.up[c as usize])
    }

    pub fn build(&self, mut c: u32) -> u32 {
        while c != 0 && !self.soft[c as usize] {
            c = self.up[c as usize];
        }
        c
    }
}

struct Lexer<'s> {
    t: &'s str,
    b: &'s [u8],
    i: usize,
    line: u32,
    nl: bool,
    cpp: bool,
    out: Lexed,
}

impl<'s> Lexer<'s> {
    fn at(&self, n: usize) -> u8 {
        self.b.get(self.i + n).copied().unwrap_or(0)
    }

    /// A line that goes on in the next.
    fn joined(&self) -> usize {
        match (self.at(0), self.at(1), self.at(2)) {
            (b'\\', b'\n', _) => 2,
            (b'\\', b'\r', b'\n') => 3,
            _ => 0,
        }
    }

    /// Skips blanks and comments. `inside`: stops before the end of the line.
    fn blanks(&mut self, inside: bool) {
        loop {
            match (self.at(0), self.at(1)) {
                (b'\n', _) => {
                    if inside {
                        return;
                    }
                    self.line += 1;
                    self.nl = true;
                    self.i += 1;
                }
                (b' ' | b'\t' | b'\r' | 0x0c | 0x0b, _) => self.i += 1,
                (b'\\', _) if self.joined() > 0 => {
                    self.i += self.joined();
                    self.line += 1;
                }
                (b'/', b'/') => {
                    let s = self.i;
                    while self.i < self.b.len() && self.at(0) != b'\n' {
                        if self.joined() > 0 {
                            self.i += self.joined();
                            self.line += 1;
                        } else {
                            self.i += 1;
                        }
                    }
                    self.out.quiet.push((s as u32, self.i as u32));
                }
                (b'/', b'*') => {
                    let s = self.i;
                    let end = self.t.as_bytes()[s + 2..].windows(2).position(|w| w == b"*/").map_or(self.b.len(), |n| s + 2 + n + 2);
                    self.line += self.b[s..end].iter().filter(|c| **c == b'\n').count() as u32;
                    self.i = end;
                    self.out.quiet.push((s as u32, end as u32));
                }
                _ => return,
            }
        }
    }

    fn word(&mut self) {
        while self.at(0).is_ascii_alphanumeric() || matches!(self.at(0), b'_' | b'$') || self.at(0) >= 0x80 {
            self.i += 1;
        }
    }

    fn quoted(&mut self, q: u8) {
        self.i += 1;
        while self.i < self.b.len() && self.at(0) != q {
            match self.at(0) {
                b'\\' => {
                    if self.joined() == 3 {
                        self.i += 1;
                    }
                    self.i += 1;
                    if self.at(0) == b'\n' {
                        self.line += 1;
                    }
                }
                // Not closed: an apostrophe in text that is not code.
                b'\n' => return,
                _ => {}
            }
            self.i += 1;
        }
        self.i += 1;
    }

    fn raw(&mut self) {
        let s = self.i + 1;
        let Some(open) = self.t[s..].find('(').map(|n| s + n) else { return self.quoted(b'"') };
        let close = format!("){}\"", &self.t[s..open]);
        let end = self.t[open..].find(&close).map_or(self.b.len(), |n| open + n + close.len());
        self.line += self.b[self.i..end].iter().filter(|c| **c == b'\n').count() as u32;
        self.i = end;
    }

    /// `"text"_s`
    fn suffix(&mut self) {
        if self.cpp && matches!(self.at(0), b'a'..=b'z' | b'_') {
            self.word();
        }
    }

    /// The next word. Blanks before it are gone already.
    fn next(&mut self, cond: u32) -> Tok {
        let (s, line, nl) = (self.i, self.line, std::mem::take(&mut self.nl));
        let c = self.at(0);
        let kind = match c {
            b'a'..=b'z' | b'A'..=b'Z' | b'_' | b'$' | 0x80.. => {
                self.word();
                let w = &self.t[s..self.i];
                match (w, self.at(0)) {
                    ("L" | "u8" | "u" | "U", b'"') => {
                        self.quoted(b'"');
                        self.suffix();
                        k::STR
                    }
                    ("L" | "u8" | "u" | "U", b'\'') => {
                        self.quoted(b'\'');
                        k::CHR
                    }
                    ("R" | "LR" | "u8R" | "uR" | "UR", b'"') if self.cpp => {
                        self.raw();
                        self.suffix();
                        k::STR
                    }
                    _ => keyword(w, self.cpp),
                }
            }
            b'0'..=b'9' => self.number(),
            b'.' if self.at(1).is_ascii_digit() => self.number(),
            b'"' => {
                self.quoted(b'"');
                self.suffix();
                k::STR
            }
            b'\'' => {
                self.quoted(b'\'');
                k::CHR
            }
            _ => {
                let (kind, n) = match (c, self.at(1), self.at(2)) {
                    (b'.', b'.', b'.') => (k::DOTS, 3),
                    (b'<', b'<', b'=') | (b'>', b'>', b'=') => (k::ASSIGN, 3),
                    // `x->*y`, `x.*y`: two values with something between them.
                    (b'-', b'>', b'*') if self.cpp => (k::SHL, 3),
                    (b'.', b'*', _) if self.cpp => (k::SHL, 2),
                    (b'<', b'=', b'>') if self.cpp => (k::EQ, 3),
                    (b'-', b'>', _) => (k::ARROW, 2),
                    (b':', b':', _) if self.cpp => (k::SCOPE, 2),
                    (b'<', b'<', _) => (k::SHL, 2),
                    (b'>', b'>', _) if !self.cpp => (k::SHL, 2),
                    (b'<', b'=', _) => (k::LE, 2),
                    (b'>', b'=', _) => (k::GE, 2),
                    (b'=', b'=', _) => (k::EQ, 2),
                    (b'!', b'=', _) => (k::NE, 2),
                    (b'&', b'&', _) => (k::AND, 2),
                    (b'|', b'|', _) => (k::OR, 2),
                    (b'+', b'+', _) => (k::INC, 2),
                    (b'-', b'-', _) => (k::DEC, 2),
                    (b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^', b'=', _) => (k::ASSIGN, 2),
                    (b'#', b'#', _) => (k::GLUE, 2),
                    (b'.', b'*', _) if self.cpp => (b'.' as K, 2),
                    (b'@' | b'`', ..) => {
                        self.out.strange = true;
                        (c as K, 1)
                    }
                    _ => (c as K, 1),
                };
                self.i += n;
                kind
            }
        };
        Tok { k: kind, s: s as u32, e: self.i.min(self.b.len()) as u32, line, cond, nl }
    }

    fn number(&mut self) -> K {
        loop {
            match (self.at(0), self.at(1)) {
                (b'e' | b'E' | b'p' | b'P', b'+' | b'-') => self.i += 2,
                (b'\'', c) if self.cpp && c.is_ascii_alphanumeric() => self.i += 2,
                (c, _) if c.is_ascii_alphanumeric() || c == b'.' || c == b'_' => self.i += 1,
                _ => return k::NUM,
            }
        }
    }

    /// The words up to the end of the line.
    fn rest(&mut self, cond: u32) -> Vec<Tok> {
        let mut out = vec![];
        loop {
            self.blanks(true);
            if self.i >= self.b.len() || self.at(0) == b'\n' {
                return out;
            }
            out.push(self.next(cond));
        }
    }
}

pub fn lex(text: &str, cpp: bool) -> Lexed {
    let mut l = Lexer {
        t: text,
        b: text.as_bytes(),
        i: 0,
        line: 1,
        nl: true,
        cpp,
        out: Lexed { soft: vec![false], up: vec![0], about: vec![vec![]], holds: vec![vec![]], fork: vec![(0, 0)], ..Lexed::default() },
    };
    if text.starts_with('\u{feff}') {
        l.i = 3;
    }
    let mut open: Vec<Group> = vec![];
    let mut done: Vec<Group> = vec![];
    let mut first = true;
    let say = |t: &Tok| &text[t.s as usize..t.e as usize];
    loop {
        l.blanks(false);
        if l.i >= l.b.len() {
            break;
        }
        let cond = open.last().map_or(0, |g| *g.ids.last().expect("a branch"));
        if l.at(0) == b'#' && l.nl {
            let start = l.i as u32;
            let line = l.line;
            l.i += 1;
            l.blanks(true);
            let s = l.i;
            l.word();
            let what = &text[s..l.i];
            let n = l.out.toks.len();
            match what {
                "include" | "include_next" | "import" => {
                    l.blanks(true);
                    let (q, close) = if l.at(0) == b'"' { (true, b'"') } else { (false, b'>') };
                    let from = l.i + 1;
                    if matches!(l.at(0), b'"' | b'<') {
                        let end =
                            l.b[from.min(l.b.len())..].iter().position(|c| *c == close || *c == b'\n').map_or(l.b.len(), |n| from + n);
                        l.out.includes.push((text[from..end].to_string(), q, line, from as u32, cond));
                        l.i = (end + 1).min(l.b.len());
                    } else {
                        // `#include FILE`: anything.
                        let r = l.rest(cond);
                        l.out.includes.push((String::new(), false, line, start, cond));
                        l.out.asked.extend(r.into_iter().filter(|t| t.k == k::ID));
                    }
                    l.rest(cond);
                }
                "define" => {
                    l.blanks(true);
                    if l.at(0) != b'\n' && l.i < l.b.len() {
                        let mut name = l.next(cond);
                        name.k = k::ID;
                        let mut d = Define {
                            name,
                            params: None,
                            rest: false,
                            named: false,
                            body: vec![],
                            head: name.e,
                            start,
                            end: 0,
                            end_line: 0,
                            cond,
                        };
                        if l.at(0) == b'(' {
                            l.i += 1;
                            let mut ps = vec![];
                            // Was a name the last there was?
                            let mut after = false;
                            loop {
                                l.blanks(true);
                                if l.i >= l.b.len() || l.at(0) == b'\n' {
                                    break;
                                }
                                let mut t = l.next(cond);
                                match t.k {
                                    41 => break,
                                    44 => after = false,
                                    k::DOTS => {
                                        d.rest = true;
                                        d.named = after;
                                    }
                                    _ => {
                                        after = true;
                                        t.k = k::ID;
                                        ps.push(t);
                                    }
                                }
                            }
                            d.params = Some(ps);
                            d.head = l.i as u32;
                        }
                        if let Some(g) = open.last_mut().filter(|g| {
                            g.parts.len() == 1
                                && g.parts[0].0 == n
                                && g.words[0].strip_prefix("! defined ").is_some_and(|w| w.trim_matches(['(', ')', ' ']) == say(&d.name))
                        }) {
                            g.given = true;
                        }
                        d.body = l.rest(cond);
                        d.end = l.i as u32;
                        d.end_line = l.line;
                        l.out.defines.push(d);
                    }
                }
                "if" | "ifdef" | "ifndef" | "elif" | "elifdef" | "elifndef" | "else" => {
                    let words = l.rest(cond);
                    let said: Vec<&str> = words.iter().map(say).collect();
                    let ask = match (what, &said[..]) {
                        ("else", _) => Ask::Else,
                        ("if" | "elif", ["0"]) => Ask::Never,
                        ("if" | "elif", ["1"]) => Ask::Always,
                        ("ifdef", ["__cplusplus"]) => Ask::Cpp,
                        ("ifndef", ["__cplusplus"]) => Ask::NotCpp,
                        // Not when all of it is put together in one file, which is made from these.
                        ("ifndef", [x]) | ("if", ["!", "defined", "(", x, ")"]) if x.contains("AMALG") => Ask::Always,
                        ("if", ["defined", "__cplusplus"] | ["defined", "(", "__cplusplus", ")"]) => Ask::Cpp,
                        ("if", ["!", "defined", "__cplusplus"] | ["!", "defined", "(", "__cplusplus", ")"]) => Ask::NotCpp,
                        _ => Ask::Some,
                    };
                    l.out.asked.extend(words.iter().filter(|t| t.k == k::ID && !matches!(say(t), "defined" | "__cplusplus")));
                    let question = question(what, &said);
                    l.out.soft.push(true);
                    let above = match what.starts_with("if") {
                        true => cond,
                        false => open.len().checked_sub(2).map_or(0, |i| *open[i].ids.last().expect("a branch")),
                    };
                    l.out.up.push(above);
                    let id = l.out.soft.len() as u32 - 1;
                    let beside = if what.starts_with("if") { None } else { open.last().and_then(|g| g.ids.last()) };
                    let mut about = l.out.about[*beside.unwrap_or(&above) as usize].clone();
                    about.extend(words.iter().filter(|t| t.k == k::ID).flat_map(|t| topics(say(t))));
                    l.out.about.push(about);
                    let mut holds = l.out.holds[above as usize].clone();
                    if let (false, Some(g)) = (what.starts_with("if"), open.last()) {
                        g.words.iter().for_each(|w| holds.extend(answers(w, false)));
                    }
                    let whole = match (what.trim_start_matches("el"), &said[..]) {
                        ("ifdef", [x]) => format!("defined {x}"),
                        ("ifndef", [x]) => format!("! defined {x}"),
                        _ => said.join(" "),
                    };
                    if what != "else" {
                        holds.extend(answers(&whole, true));
                    }
                    l.out.holds.push(holds);
                    l.out.fork.push((0, 0));
                    if what.starts_with("if") {
                        let guard = first && matches!(what, "ifndef" | "if");
                        open.push(Group {
                            parts: vec![(n, n)],
                            asks: vec![ask],
                            ids: vec![id],
                            said: vec![question],
                            words: vec![whole],
                            guard,
                            given: false,
                        });
                    } else if let Some(g) = open.last_mut() {
                        g.parts.last_mut().expect("a branch").1 = n;
                        g.parts.push((n, n));
                        // The other half of a question about C++.
                        let ask = match (ask, &g.asks[..]) {
                            (Ask::Else, [Ask::Cpp]) => Ask::NotCpp,
                            (Ask::Else, [Ask::NotCpp]) => Ask::Cpp,
                            (Ask::Else, [Ask::Never]) => Ask::Always,
                            (Ask::Else, [Ask::Always]) => Ask::Never,
                            _ => ask,
                        };
                        g.words.push(whole);
                        g.said.push(match (what, &g.said[..]) {
                            ("else", [(q, yes)]) => (*q, !yes),
                            _ => question,
                        });
                        g.asks.push(ask);
                        g.ids.push(id);
                    }
                }
                "endif" => {
                    l.rest(cond);
                    if let Some(mut g) = open.pop() {
                        g.parts.last_mut().expect("a branch").1 = n;
                        // Around the whole file, or meant for the other language: no condition at all.
                        let mut left = Lexer { t: text, b: text.as_bytes(), i: l.i, line: 0, nl: true, cpp, out: Lexed::default() };
                        left.blanks(false);
                        let blank = left.i >= text.len();
                        if (g.guard && blank || g.given) && g.parts.len() == 1 {
                            l.out.soft[g.ids[0] as usize] = false;
                        }
                        for (a, id) in g.asks.iter().zip(&g.ids) {
                            if matches!((a, cpp), (Ask::Cpp, true) | (Ask::NotCpp, false) | (Ask::Always, _)) {
                                l.out.soft[*id as usize] = false;
                            }
                        }
                        if g.asks.last() == Some(&Ask::Else)
                            || g.parts.len() == 2 && matches!(g.asks[1], Ask::Cpp | Ask::NotCpp | Ask::Always | Ask::Never)
                        {
                            g.ids.iter().for_each(|id| l.out.fork[*id as usize] = (g.ids[0], g.ids.len() as u32));
                        }
                        done.push(g);
                    }
                }
                // The other two: what a header is made from.
                "undef" | "cmakedefine" | "cmakedefine01" | "mesondefine" => {
                    let r = l.rest(cond);
                    if what != "undef" {
                        l.out.asked.extend(r.into_iter().filter(|t| t.k == k::ID));
                    }
                }
                _ => {
                    // `#error`, `#pragma`: text.
                    while l.i < l.b.len() && l.at(0) != b'\n' {
                        if l.joined() > 0 {
                            l.i += l.joined();
                            l.line += 1;
                        } else {
                            l.i += 1;
                        }
                    }
                }
            }
            first = false;
            continue;
        }
        first = false;
        let t = l.next(cond);
        l.out.toks.push(t);
    }
    let mut out = l.out;
    // `#ifndef FOO_DISABLE` around all there is in a file: who builds without it has no use for any of
    // it, and for everybody else it is no condition. One that asks for a system or a compiler is.
    for g in done.iter().filter(|g| g.parts.len() == 1 && g.parts[0].1 > g.parts[0].0 && g.words[0].starts_with('!')) {
        let system = |w: &str| w.starts_with('_') || w.contains("WIN") || w.contains("MSC") || w.contains("APPLE") || w.contains("LINUX");
        let plain = !g.words[0].split(|c: char| !(c.is_alphanumeric() || c == '_')).any(system);
        if plain && (g.parts[0].1 - g.parts[0].0) * 10 > out.toks.len() * 9 {
            out.soft[g.ids[0] as usize] = false;
        }
    }
    choose(&mut out, done, cpp);
    out
}

/// What a macro asked about in `#if` has to do with: `HAVE_FOO_H` is about foo.
fn topics(word: &str) -> impl Iterator<Item = Name> + '_ {
    const PLAIN: [&str; 16] = [
        "DEFINED", "HAVE", "HAS", "USE", "WITH", "ENABLE", "ENABLED", "CONFIG", "VERSION", "SUPPORT", "BUILD", "NOT", "DISABLE",
        "DISABLED", "WITHOUT", "MAJOR",
    ];
    let low = word.to_ascii_uppercase();
    let system = ["WIN", "MSC", "MINGW", "CYGWIN"].iter().any(|w| low.contains(w));
    let parts: Vec<Name> = low.split('_').filter(|w| w.len() > 2 && !PLAIN.contains(w)).map(name).collect();
    parts.into_iter().chain(system.then(|| name("WINDOWS")))
}

/// What a condition says about each thing it asks, if it is so, or is not.
fn answers(whole: &str, yes: bool) -> Vec<(u64, bool)> {
    let whole = whole.replace("( ", "").replace(" )", "");
    let parts = |by: &str| whole.split(by).map(|p| p.trim()).collect::<Vec<_>>();
    let one = |p: &str| {
        let (p, no) = p.strip_prefix("! ").map_or((p, false), |p| (p, true));
        let word = p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        (name(&if word { format!("defined {p}") } else { p.into() }), yes != no)
    };
    let mut out = vec![(name(&whole), yes)];
    // All of `a && b`, none of `a || b`.
    match (whole.contains("&&"), whole.contains("||")) {
        (a, o) if a && o => {}
        (true, _) if yes => out.extend(parts("&&").into_iter().map(one)),
        (_, true) if !yes => out.extend(parts("||").into_iter().map(one)),
        (false, false) => out.push(one(&whole)),
        _ => {}
    }
    out
}

/// `#ifndef X` asks what `#ifdef X` does, the other way round.
fn question(what: &str, said: &[&str]) -> (u64, bool) {
    let what = what.trim_start_matches("el");
    let (said, yes) = match (what, said) {
        ("ifdef", [x]) => (vec!["defined", *x], true),
        ("ifndef", [x]) => (vec!["defined", *x], false),
        (_, ["defined", "(", x, ")"]) => (vec!["defined", *x], true),
        (_, ["!", "defined", "(", x, ")"]) => (vec!["defined", *x], false),
        (_, ["!", x @ ..]) if x.len() < 3 => (x.to_vec(), false),
        _ => (said.to_vec(), true),
    };
    (name(&said.join(" ")), yes)
}

/// Which branches can be read one after the other, and which have to give way to another.
fn choose(out: &mut Lexed, groups: Vec<Group>, cpp: bool) {
    let mut dead = vec![false; out.toks.len()];
    // Not even looked at.
    let mut gone = vec![false; out.toks.len()];
    // What was taken to be so where only one branch could be read: the next to ask gets the same answer.
    let mut taken: rustc_hash::FxHashMap<u64, bool> = Default::default();
    for g in &groups {
        let live = |r: (usize, usize)| (r.0..r.1).filter(|i| !dead[*i]).map(|i| out.toks[i].k);
        let level = |r: (usize, usize)| {
            let mut stack = vec![];
            for t in live(r) {
                match t {
                    40 | 91 | 123 => stack.push(t),
                    41 | 93 | 125 => {
                        let want = if t == 41 { 40 } else { t - 2 };
                        if stack.pop() != Some(want) {
                            return false;
                        }
                    }
                    _ => {}
                }
            }
            stack.is_empty()
        };
        let mut drop: Vec<usize> = vec![];
        for (i, a) in g.asks.iter().enumerate() {
            let never = matches!((a, cpp), (Ask::Never, _) | (Ask::Cpp, false) | (Ask::NotCpp, true));
            if never {
                drop.push(i);
                (g.parts[i].0..g.parts[i].1).for_each(|t| gone[t] = true);
            }
        }
        let before = (0..g.parts[0].0).rev().find(|i| !dead[*i]).map_or(b';' as K, |i| out.toks[i].k);
        let left: Vec<usize> = (0..g.parts.len()).filter(|i| !drop.contains(i) && live(g.parts[*i]).next().is_some()).collect();
        let last = |i: usize| live(g.parts[i]).last().unwrap_or(0);
        let statement = matches!(before, 59 | 123 | 125 | 58 | 41) && left.iter().all(|i| matches!(last(*i), 59 | 125 | 58));
        let list = matches!(before, 44 | 123 | 40) && left.iter().all(|i| last(*i) == b',' as K);
        // `)` before it may be the end of `if (x)`: then both are its body, which does no harm.
        let clean = left.iter().all(|i| level(g.parts[*i])) && (statement || list);
        if !clean && left.len() > 1 {
            out.picked = true;
            let known = |i: &&usize| taken.get(&g.said[**i].0).is_some_and(|yes| *yes == g.said[**i].1);
            let pick = *left.iter().find(known).unwrap_or(&left[0]);
            taken.entry(g.said[pick].0).or_insert(g.said[pick].1);
            drop.extend(left.iter().filter(|i| **i != pick));
        } else if !clean && left.len() == 1 && !level(g.parts[left[0]]) {
            out.picked = true;
            let (q, yes) = g.said[left[0]];
            match taken.get(&q) {
                Some(was) if *was != yes => drop.push(left[0]),
                _ => _ = taken.insert(q, yes),
            }
        }
        for i in drop {
            (g.parts[i].0..g.parts[i].1).for_each(|t| dead[t] = true);
        }
    }
    for i in 0..out.toks.len() {
        out.toks[i].cond = out.build(out.toks[i].cond);
    }
    let toks = std::mem::take(&mut out.toks);
    for (i, t) in toks.into_iter().enumerate() {
        match (dead[i], gone[i]) {
            (_, true) => {}
            (true, _) => out.aside.push(t),
            _ => out.toks.push(t),
        }
    }
}
