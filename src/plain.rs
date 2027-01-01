//! Languages read without knowing their types: what is declared where, by the words that
//! declare things and by how lines are indented, and where a name stands again. Whatever is said
//! about them is by name only, and answers say so.

use crate::facts::*;

/// How texts and comments look.
struct Look {
    line: &'static [&'static str],
    block: &'static [(&'static str, &'static str)],
    /// Quotes of texts that end with their line, and of those that may go on.
    short: &'static [&'static str],
    long: &'static [&'static str],
    /// What puts code into a text in double quotes: `#{`, `${`, `\(`.
    code: &'static str,
}

struct Lang {
    name: &'static str,
    ends: &'static [&'static str],
    /// Languages of one family can use what the others declare.
    family: u8,
    look: &'static Look,
    /// Words that declare the name after them.
    says: &'static [(&'static str, Kind)],
    /// What is declared without such a word.
    also: Also,
}

#[derive(Clone, Copy, PartialEq)]
enum Also {
    Nothing,
    /// `Type name(..) {`
    Typed,
    /// `- (Type)name:(Type)a`, and what C has.
    ObjC,
    /// `name() {`
    Shell,
    /// `name <- function(`, `M.name = function(`
    Given,
    /// `name :: Type` at the start of a line.
    Signed,
    /// `name(..) ->` at the start of a line.
    Clause,
    /// `f(x) = ..` at the start of a line.
    Short,
    /// `resource "type" "name" {`
    Quoted,
    /// `create table name`
    Create,
}
use Kind::{Class, Enum, Function, Interface, Macro, Namespace, Property, Type};

const C: Look = Look { line: &["//"], block: &[("/*", "*/")], short: &["\"", "'"], long: &["\"\"\""], code: "${" };
const DART: Look = Look { long: &["\"\"\"", "'''"], ..C };
const SWIFT: Look = Look { short: &["\""], code: "\\(", ..C };
const PLAIN_C: Look = Look { long: &[], code: "", ..C };
const RUBY: Look = Look { line: &["#"], block: &[("\n=begin", "\n=end")], short: &["\"", "'", "`"], long: &[], code: "#{" };
const PERL: Look = Look { line: &["#"], block: &[("\n=", "\n=cut")], short: &["\"", "'"], long: &[], code: "" };
const ELIXIR: Look = Look { line: &["#"], block: &[], short: &["'", "\""], long: &["\"\"\"", "'''"], code: "#{" };
const SHELL: Look = Look { line: &["#"], block: &[], short: &[], long: &["\"", "'"], code: "$" };
const HASH: Look = Look { line: &["#"], block: &[], short: &["'", "\""], long: &[], code: "" };
const JULIA: Look = Look { line: &["#"], block: &[("#=", "=#")], short: &["'", "\""], long: &["\"\"\""], code: "$(" };
const LUA: Look = Look { line: &["--"], block: &[("--[[", "]]"), ("--[==[", "]==]")], short: &["\"", "'"], long: &[], code: "" };
const ZIG: Look = Look { line: &["//", "\\\\"], block: &[], short: &["\"", "'"], long: &[], code: "" };
const HASKELL: Look = Look { line: &["--"], block: &[("{-", "-}")], short: &["\"", "'"], long: &[], code: "" };
const OCAML: Look = Look { line: &[], block: &[("(*", "*)")], short: &["'"], long: &["\""], code: "" };
const ERLANG: Look = Look { line: &["%"], block: &[], short: &["\""], long: &[], code: "" };
const SQL: Look = Look { line: &["--"], block: &[("/*", "*/")], short: &[], long: &["'"], code: "" };
const HCL: Look = Look { line: &["#", "//"], block: &[("/*", "*/")], short: &["\""], long: &[], code: "${" };
const CYTHON: Look = Look { line: &["#"], block: &[], short: &["\"", "'"], long: &["\"\"\"", "'''"], code: "" };
const GRAPHQL: Look = Look { line: &["#"], block: &[], short: &["\""], long: &["\"\"\""], code: "" };

const LANGS: &[Lang] = &[
    Lang {
        name: "Ruby",
        ends: &["rb", "rake", "gemspec"],
        family: 1,
        look: &RUBY,
        says: &[
            ("def", Function),
            ("class", Class),
            ("module", Namespace),
            ("attr_accessor", Property),
            ("attr_reader", Property),
            ("attr_writer", Property),
        ],
        also: Also::Nothing,
    },
    Lang {
        name: "Kotlin",
        ends: &["kt", "kts"],
        family: 2,
        look: &C,
        says: &[
            ("fun", Function),
            ("class", Class),
            ("interface", Interface),
            ("object", Class),
            ("typealias", Type),
            ("val", Property),
            ("var", Property),
        ],
        also: Also::Nothing,
    },
    Lang {
        name: "Scala",
        ends: &["scala", "sc"],
        family: 2,
        look: &C,
        says: &[
            ("def", Function),
            ("class", Class),
            ("trait", Interface),
            ("object", Class),
            ("enum", Enum),
            ("type", Type),
            ("val", Property),
            ("var", Property),
        ],
        also: Also::Nothing,
    },
    Lang {
        name: "Groovy",
        ends: &["groovy", "gradle"],
        family: 2,
        look: &DART,
        says: &[("class", Class), ("interface", Interface), ("trait", Interface), ("enum", Enum)],
        also: Also::Typed,
    },
    Lang {
        name: "Swift",
        ends: &["swift"],
        family: 3,
        look: &SWIFT,
        says: &[
            ("func", Function),
            ("class", Class),
            ("struct", Class),
            ("actor", Class),
            ("extension", Class),
            ("protocol", Interface),
            ("enum", Enum),
            ("typealias", Type),
            ("associatedtype", Type),
            ("let", Property),
            ("var", Property),
            ("case", Property),
            ("init", Function),
        ],
        also: Also::Nothing,
    },
    Lang {
        name: "Objective-C",
        ends: &["m", "mm"],
        family: 3,
        look: &PLAIN_C,
        says: &[("@interface", Class), ("@implementation", Class), ("@protocol", Interface), ("#define", Macro)],
        also: Also::ObjC,
    },
    Lang {
        name: "Dart",
        ends: &["dart"],
        family: 4,
        look: &DART,
        says: &[
            ("class", Class),
            ("mixin", Class),
            ("extension", Class),
            ("enum", Enum),
            ("typedef", Type),
            ("get", Property),
            ("set", Property),
        ],
        also: Also::Typed,
    },
    Lang { name: "Lua", ends: &["lua", "luau"], family: 5, look: &LUA, says: &[("function", Function)], also: Also::Given },
    Lang {
        name: "Elixir",
        ends: &["ex", "exs"],
        family: 6,
        look: &ELIXIR,
        says: &[
            ("def", Function),
            ("defp", Function),
            ("defmacro", Macro),
            ("defmacrop", Macro),
            ("defguard", Macro),
            ("defdelegate", Function),
            ("defmodule", Namespace),
            ("defprotocol", Interface),
        ],
        also: Also::Nothing,
    },
    Lang {
        name: "Erlang",
        ends: &["erl", "hrl"],
        family: 6,
        look: &ERLANG,
        says: &[("-module", Namespace), ("-record", Class), ("-define", Macro), ("-type", Type), ("-opaque", Type)],
        also: Also::Clause,
    },
    Lang {
        name: "Zig",
        ends: &["zig"],
        family: 7,
        look: &ZIG,
        says: &[("fn", Function), ("const", Property), ("var", Property)],
        also: Also::Nothing,
    },
    Lang {
        name: "Shell",
        ends: &["sh", "bash", "zsh", "bats"],
        family: 8,
        look: &SHELL,
        says: &[("function", Function)],
        also: Also::Shell,
    },
    Lang { name: "R", ends: &["r", "R"], family: 9, look: &HASH, says: &[], also: Also::Given },
    Lang {
        name: "Julia",
        ends: &["jl"],
        family: 10,
        look: &JULIA,
        says: &[("function", Function), ("struct", Class), ("module", Namespace), ("macro", Macro), ("type", Type), ("const", Property)],
        also: Also::Short,
    },
    Lang {
        name: "Haskell",
        ends: &["hs"],
        family: 11,
        look: &HASKELL,
        says: &[("data", Class), ("newtype", Class), ("type", Type), ("class", Interface), ("module", Namespace)],
        also: Also::Signed,
    },
    Lang {
        name: "OCaml",
        ends: &["ml", "mli"],
        family: 12,
        look: &OCAML,
        says: &[
            ("let", Function),
            ("and", Function),
            ("val", Function),
            ("external", Function),
            ("type", Type),
            ("module", Namespace),
            ("exception", Type),
        ],
        also: Also::Nothing,
    },
    Lang {
        name: "Perl",
        ends: &["pl", "pm"],
        family: 13,
        look: &PERL,
        says: &[("sub", Function), ("package", Namespace)],
        also: Also::Nothing,
    },
    Lang {
        name: "Solidity",
        ends: &["sol"],
        family: 14,
        look: &PLAIN_C,
        says: &[
            ("contract", Class),
            ("library", Class),
            ("interface", Interface),
            ("function", Function),
            ("modifier", Function),
            ("event", Type),
            ("error", Type),
            ("struct", Class),
            ("enum", Enum),
        ],
        also: Also::Nothing,
    },
    Lang { name: "SQL", ends: &["sql"], family: 15, look: &SQL, says: &[], also: Also::Create },
    Lang { name: "Terraform", ends: &["tf"], family: 16, look: &HCL, says: &[], also: Also::Quoted },
    Lang {
        name: "Protobuf",
        ends: &["proto"],
        family: 17,
        look: &PLAIN_C,
        says: &[("message", Class), ("service", Interface), ("rpc", Function), ("enum", Enum)],
        also: Also::Nothing,
    },
    Lang {
        name: "GraphQL",
        ends: &["graphql", "gql", "graphqls"],
        family: 18,
        look: &GRAPHQL,
        says: &[
            ("type", Class),
            ("input", Class),
            ("interface", Interface),
            ("enum", Enum),
            ("union", Type),
            ("scalar", Type),
            ("fragment", Function),
            ("query", Function),
            ("mutation", Function),
            ("subscription", Function),
        ],
        also: Also::Nothing,
    },
    Lang {
        name: "Cython",
        ends: &["pyx", "pxd"],
        family: 19,
        look: &CYTHON,
        says: &[("def", Function), ("cdef", Function), ("cpdef", Function), ("class", Class), ("struct", Class), ("enum", Enum)],
        also: Also::Nothing,
    },
];

fn lang(ext: &str) -> Option<&'static Lang> {
    LANGS.iter().find(|l| l.ends.contains(&ext))
}

/// The language of files with this ending, if it is one read here.
pub fn language(ext: &str) -> Option<&'static str> {
    lang(ext).map(|l| l.name)
}

pub fn is_plain(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, x)| lang(x).is_some())
}

/// Does the name of the file, or of a folder it is in, say that these are tests?
pub fn is_test(file: &str, dirs: &str) -> bool {
    let stem = file.rsplit_once('.').map_or(file, |s| s.0);
    file.ends_with(".bats")
        || ["_test", "_spec", "Test", "Tests", "Spec"].iter().any(|e| stem.ends_with(e))
        || dirs.split('/').any(|d| d.ends_with("Tests") || matches!(d, "androidTest" | "testthat"))
}

/// Words that may stand before the one that declares.
const BEFORE: &str = "public private protected internal open final abstract override static class sealed data inline suspend operator infix \
external tailrec lateinit const companion enum case implicit lazy export pub extern local mutating nonmutating fileprivate indirect convenience \
required weak unowned dynamic nonisolated async inner value annotation expect actual package mutable abstract base interface mixin late covariant \
factory rec nonrec inline cdef cpdef noinline crossinline vararg threadlocal comptime extend repeated optional distributed prefix postfix fun primitive opaque transparent";

/// What is followed by `(` and is no function, or by a name and is no type.
const CONTROL: &str = "if for while switch catch return assert super else do try new throw await in is yield when guard case and or not \
rethrow import part library typedef defer using where with sizeof typeof import export show hide on";

fn is_in(all: &str, w: &str) -> bool {
    all.split_ascii_whitespace().any(|x| x == w)
}

const fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

/// The code alone: comments and texts are blanks, of the same length. Code inside a text stays.
struct Mask<'t> {
    text: &'t [u8],
    out: Vec<u8>,
    look: &'static Look,
    ruby: bool,
    shell: bool,
    notes: Vec<(u32, u32)>,
}

impl Mask<'_> {
    fn has(&self, i: usize, s: &str) -> bool {
        self.text[i.min(self.text.len())..].starts_with(s.as_bytes())
    }

    fn blank(&mut self, a: usize, b: usize) {
        let b = b.min(self.text.len());
        self.out[a..b].iter_mut().filter(|c| **c != b'\n').for_each(|c| *c = b' ');
    }

    /// Goes through code from `i` to its end, or to the `end` that closes what is open.
    fn code(&mut self, mut i: usize, end: Option<(u8, u8)>, deep: u8) -> usize {
        let (mut open, look) = (0, self.look);
        // Ruby and shells: texts that start on the next line.
        let mut here: Vec<(String, bool)> = vec![];
        while i < self.text.len() {
            let c = self.text[i];
            if let Some((o, e)) = end {
                if c == e && open == 0 {
                    return i + 1;
                }
                open += usize::from(c == o);
                open -= usize::from(c == e);
            }
            if c == b'\n' && !here.is_empty() && end.is_none() {
                i += 1;
                for (word, _) in std::mem::take(&mut here) {
                    let from = i;
                    while i < self.text.len() {
                        let to = self.text[i..].iter().position(|c| *c == b'\n').map_or(self.text.len(), |n| i + n + 1);
                        let line = self.text[i..to].trim_ascii();
                        i = to;
                        if line == word.as_bytes() {
                            break;
                        }
                    }
                    self.blank(from, i);
                }
                i -= usize::from(i > 0 && i <= self.text.len() && self.text[i - 1] == b'\n');
                // The newline that ended it is no start of another.
                i += 1;
                continue;
            }
            if let Some((o, e)) = look.block.iter().find(|b| self.has(i, b.0) || i == 0 && b.0.starts_with('\n') && self.has(0, &b.0[1..]))
            {
                let rest = &self.text[(i + o.len()).min(self.text.len())..];
                let to = find(rest, e.as_bytes()).map_or(self.text.len(), |n| i + o.len() + n + e.len());
                self.blank(i, to);
                self.notes.push((i as u32, to as u32));
                i = to;
                continue;
            }
            // `$#` and `${#x}` of a shell, `#include`, `#selector`: no comments.
            let free = i == 0 || !self.shell || matches!(self.text[i - 1], b' ' | b'\t' | b'\n' | b';');
            if free && look.line.iter().any(|l| self.has(i, l)) {
                let to = self.text[i..].iter().position(|c| *c == b'\n').map_or(self.text.len(), |n| i + n);
                self.blank(i, to);
                self.notes.push((i as u32, to as u32));
                i = to;
                continue;
            }
            if (self.ruby || self.shell) && self.has(i, "<<") && !self.has(i, "<<<") {
                let mut j = i + 2;
                j += usize::from(self.text.get(j).is_some_and(|c| matches!(c, b'~' | b'-')));
                let dashed = j > i + 2;
                while self.shell && self.text.get(j) == Some(&b' ') {
                    j += 1;
                }
                let quote = self.text.get(j).copied().filter(|c| matches!(c, b'\'' | b'"'));
                j += usize::from(quote.is_some());
                let from = j;
                while self.text.get(j).is_some_and(|c| is_word(*c)) {
                    j += 1;
                }
                let word = String::from_utf8_lossy(&self.text[from..j]).into_owned();
                if !word.is_empty() && (self.shell || dashed || quote.is_some() || word.chars().all(|c| c.is_ascii_uppercase() || c == '_'))
                {
                    here.push((word, true));
                    self.blank(i, j + usize::from(quote.is_some()));
                    i = j + usize::from(quote.is_some());
                    continue;
                }
            }
            if self.ruby && c == b'/' {
                // A pattern, where a value is expected.
                let was = self.out[..i].iter().rev().find(|c| **c != b' ').copied().unwrap_or(b'\n');
                let spaced = i > 0 && self.text[i - 1] == b' ' && self.text.get(i + 1).is_some_and(|c| *c != b' ' && *c != b'=');
                if matches!(was, b'(' | b',' | b'=' | b'~' | b'[' | b'{' | b'|' | b'&' | b'!' | b'\n') || spaced && is_word(was) {
                    let mut j = i + 1;
                    while j < self.text.len() && !matches!(self.text[j], b'/' | b'\n') {
                        j += 1 + usize::from(self.text[j] == b'\\');
                    }
                    if self.text.get(j) == Some(&b'/') {
                        self.blank(i, j + 1);
                        i = j + 1;
                        continue;
                    }
                }
            }
            let long = look.long.iter().find(|q| self.has(i, q)).map(|q| (q, true));
            if let Some((q, long)) = long.or_else(|| look.short.iter().find(|q| self.has(i, q)).map(|q| (q, false))) {
                // `x'` of a language where that is a name, `'a` where it is a type.
                if **q == *"'" && !self.is_char(i) {
                    i += 1;
                    continue;
                }
                i = self.quoted(i, q, long, deep);
                continue;
            }
            i += 1 + usize::from(c == b'\\' && !self.has(i, "\\\\"));
        }
        self.text.len()
    }

    /// Does the `'` here start something that is quoted?
    fn is_char(&self, i: usize) -> bool {
        let odd = std::ptr::eq(self.look, &HASKELL) || std::ptr::eq(self.look, &OCAML) || std::ptr::eq(self.look, &JULIA);
        if odd {
            return self.text.get(i + 1) == Some(&b'\\') || self.text.get(i + 2) == Some(&b'\'') && (i == 0 || !is_word(self.text[i - 1]));
        }
        true
    }

    fn quoted(&mut self, i: usize, q: &str, long: bool, deep: u8) -> usize {
        let (from, mut j) = (i, i + q.len());
        // Nothing is meant inside single quotes, except where the language has only those.
        let code = if q.starts_with('\'') && !std::ptr::eq(self.look, &DART) { "" } else { self.look.code };
        let mut blank_from = from;
        while j < self.text.len() {
            if self.has(j, q) {
                j += q.len();
                break;
            }
            if self.text[j] == b'\n' && !long {
                break;
            }
            if !code.is_empty() && deep < 20 && self.has(j, code) {
                let next = self.text.get(j + code.len()).copied().unwrap_or(b' ');
                let word = |k: usize| self.text[k..].iter().position(|c| !is_word(*c)).map_or(self.text.len(), |n| k + n);
                if code == "$" {
                    if next == b'(' {
                        self.blank(blank_from, j + 2);
                        j = self.code(j + 2, Some((b'(', b')')), deep + 1);
                        blank_from = j - 1;
                        continue;
                    }
                    // `$name`, `${name}`
                    let k = j + 1 + usize::from(next == b'{');
                    let to = word(k);
                    if to > k {
                        self.blank(blank_from, k);
                        (j, blank_from) = (to, to);
                        continue;
                    }
                } else {
                    let (o, e) = if code.ends_with('(') { (b'(', b')') } else { (b'{', b'}') };
                    self.blank(blank_from, j + code.len());
                    j = self.code(j + code.len(), Some((o, e)), deep + 1);
                    blank_from = (j - 1).max(blank_from);
                    continue;
                }
            }
            // `$name` of Kotlin, Dart, Scala and Groovy.
            if code == "${" && self.text[j] == b'$' && self.text.get(j + 1).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') {
                self.blank(blank_from, j + 1);
                j += 1;
                while j < self.text.len() && is_word(self.text[j]) {
                    j += 1;
                }
                blank_from = j;
                continue;
            }
            j += 1 + usize::from(self.text[j] == b'\\' && !(self.shell && q == "'"));
        }
        let to = j.min(self.text.len());
        self.blank(blank_from.min(to), to);
        to
    }
}

fn find(text: &[u8], what: &[u8]) -> Option<usize> {
    text.windows(what.len()).position(|w| w == what)
}

/// A line that is not blank once comments and texts are gone.
struct Line {
    /// Where it starts, where its code starts and where it ends.
    from: usize,
    first: usize,
    to: usize,
    no: u32,
}

/// A declaration found on a line: name, kind, and whether another line may add to it.
struct Found {
    at: usize,
    len: usize,
    kind: Kind,
}

struct Reader<'t> {
    text: &'t str,
    code: &'t [u8],
    lang: &'static Lang,
}

impl<'t> Reader<'t> {
    fn word(&self, at: usize) -> &'t str {
        let dollar = matches!(self.lang.name, "Dart" | "Groovy");
        let n = self.code[at..].iter().position(|c| !(is_word(*c) || dollar && *c == b'$')).unwrap_or(self.code.len() - at);
        self.text.get(at..at + n).unwrap_or("")
    }

    fn blanks(&self, mut at: usize, to: usize) -> usize {
        while at < to && matches!(self.code[at], b' ' | b'\t') {
            at += 1;
        }
        at
    }

    /// Past the bracket that closes the one at `at`.
    fn closed(&self, at: usize) -> usize {
        let (o, e) = match self.code[at] {
            b'(' => (b'(', b')'),
            b'[' => (b'[', b']'),
            b'{' => (b'{', b'}'),
            _ => (b'<', b'>'),
        };
        let mut n = 0;
        for (i, c) in self.code[at..].iter().enumerate() {
            n += i32::from(*c == o) - i32::from(*c == e);
            if n == 0 {
                return at + i + 1;
            }
        }
        self.code.len()
    }

    /// `a.b`, `A::B`, `<T> List<T>.name`: the last of the chain at `at`.
    fn last(&self, mut at: usize, to: usize, operators: bool) -> Option<(usize, usize)> {
        at = self.blanks(at, to);
        while at < to && self.lang.name == "Kotlin" && matches!(self.code[at], b'<' | b'(') {
            at = self.blanks(self.closed(at), to);
            at += usize::from(self.code.get(at) == Some(&b'.'));
        }
        // `name with spaces` in backticks.
        if self.text.as_bytes().get(at) == Some(&b'`') {
            let n = self.text[at + 1..].find('`')?;
            return Some((at + 1, n));
        }
        loop {
            let w = self.word(at);
            if w.is_empty() && operators {
                let n = self.code[at..to].iter().take_while(|c| b"+-*/%<>=!&|^~[]@:?".contains(c)).count();
                return (n > 0).then_some((at, n));
            }
            if w.is_empty() || w.as_bytes()[0].is_ascii_digit() {
                return None;
            }
            let mut end = at + w.len();
            let mut next = end;
            while next < to && self.code[next] == b'?' && self.lang.name == "Kotlin" {
                next += 1;
            }
            if next < to && self.code[next] == b'<' && matches!(self.lang.name, "Kotlin") {
                let after = self.closed(next);
                next = if matches!(self.code.get(after), Some(b'.' | b'?')) { after } else { next };
                next += usize::from(self.code.get(next) == Some(&b'?'));
            }
            let step = match self.code.get(next) {
                Some(b'.') if next < to && self.lang.name != "Swift" => 1,
                Some(b':') if next + 1 < to && self.code[next + 1] == b':' && self.lang.name != "Haskell" => 2,
                Some(b':') if self.lang.name == "Lua" => 1,
                _ => 0,
            };
            // `class Outer.Inner`, `extension Array.Index`
            let step = if step == 0 && self.lang.name == "Swift" && self.code.get(next) == Some(&b'.') { 1 } else { step };
            if step == 0 || !self.code.get(next + step).is_some_and(|c| is_word(*c)) {
                let more = match self.code.get(end) {
                    Some(b'?' | b'!') if matches!(self.lang.name, "Ruby" | "Elixir") => 1,
                    Some(b'!') if self.lang.name == "Julia" => 1,
                    Some(b'=') if self.lang.name == "Ruby" && self.code.get(end + 1) == Some(&b'(') => 1,
                    Some(b'\'') if matches!(self.lang.name, "Haskell" | "OCaml") => 1,
                    _ => 0,
                };
                end += more;
                while self.lang.also == Also::Shell && end < to && (is_word(self.code[end]) || matches!(self.code[end], b'-' | b':' | b'.'))
                {
                    end += 1;
                }
                return Some((at, end - at));
            }
            at = next + step;
        }
    }

    /// Where the code of a declaration's head goes on to: past brackets, to `{`, `;`, `=>` or the end of its line.
    fn head_end(&self, mut at: usize) -> usize {
        while at < self.code.len() {
            match self.code[at] {
                b'(' | b'[' => at = self.closed(at),
                b'{' | b'\n' | b';' => return at,
                b'=' if !matches!(self.lang.name, "Ruby" | "Zig") => return at,
                _ => at += 1,
            }
        }
        at
    }

    /// What a line declares. `inside`: the kind of what is around it.
    fn declared(&self, l: &Line, inside: Option<Kind>, owner: &str, out: &mut Vec<Found>) {
        let within = matches!(inside, Some(Function | Property | Macro));
        let lang = self.lang.name;
        let mut at = l.first;
        // `@Test fun x()`, `[Attribute]`, `private(set) var`, `template<..>`
        let mut mods = 0;
        loop {
            at = self.blanks(at, l.to);
            if at >= l.to {
                return;
            }
            let c = self.code[at];
            if c == b'@' && !self.is_said(at, "@property") && !self.lang.says.iter().any(|s| self.is_said(at, s.0)) {
                at += 1;
                while at < l.to && (is_word(self.code[at]) || matches!(self.code[at], b'.' | b':')) {
                    at += 1;
                }
                if at < l.to && self.code[at] == b'(' {
                    at = self.closed(at);
                }
                if at >= l.to {
                    return;
                }
                continue;
            }
            if lang == "Julia"
                && let Some(n) = self.text[at..l.to].find(" struct ").filter(|n| self.text[at..at + n].contains('@'))
            {
                at += n + 1;
            }
            // The word that declares, unless it is one that goes before another: `class func`, `enum class`.
            let said = self.lang.says.iter().find(|s| self.is_said(at, s.0));
            let w = self.word(at);
            let next = self.blanks(at + said.map_or(w.len(), |s| s.0.len()), l.to);
            if let Some((word, kind)) = said {
                let after = self.word(next);
                let goes_on = is_in(BEFORE, w) && self.lang.says.iter().any(|s| s.0 == after) && !matches!(after, "get" | "set")
                    || w == "case" && lang == "Scala";
                if !goes_on {
                    self.said(l, word, *kind, next, within, inside, out);
                    if !out.is_empty() || !matches!(word, &"get" | &"set") {
                        return;
                    }
                }
                at = next.max(at + 1);
                mods += 1;
                continue;
            }
            if !w.is_empty()
                && is_in(BEFORE, w)
                && mods < 8
                && !matches!(self.lang.also, Also::Quoted | Also::Create | Also::Shell | Also::Signed | Also::Clause)
                && !(self.lang.also == Also::Typed && self.code.get(next) == Some(&b'('))
            {
                at = next;
                if at < l.to
                    && (self.code[at] == b'(' && !matches!(self.lang.also, Also::Typed) || self.code[at] == b'[' && lang == "Scala")
                {
                    at = self.closed(at);
                }
                mods += 1;
                continue;
            }
            break;
        }
        self.also(l, at, within, inside, owner, mods > 0, out);
    }

    fn is_said(&self, at: usize, word: &str) -> bool {
        let b = word.as_bytes();
        self.code[at..].starts_with(b) && !self.code.get(at + b.len()).is_some_and(|c| is_word(*c) || *c == b'\'')
    }

    #[allow(clippy::too_many_arguments)]
    fn said(&self, l: &Line, word: &str, kind: Kind, at: usize, within: bool, inside: Option<Kind>, out: &mut Vec<Found>) {
        let lang = self.lang.name;
        match (lang, word) {
            // What is inside a function is its own affair.
            (_, "val" | "var" | "let" | "const" | "case" | "get" | "set" | "and") if within => return,
            ("Swift", "init") => {
                if matches!(self.code.get(at), Some(b'(' | b'<' | b'?' | b'!')) && inside.is_some() {
                    out.push(Found { at: at - 4, len: 4, kind });
                }
                return;
            }
            ("Swift", "case") if inside != Some(Enum) => return,
            ("Ruby", w) if w.starts_with("attr_") => {
                let mut at = at;
                while at < l.to {
                    let w = self.word(at);
                    if !w.is_empty() && self.code[at.max(1) - 1] == b':' {
                        out.push(Found { at, len: w.len(), kind });
                    }
                    at += w.len().max(1);
                }
                return;
            }
            // `class << self`, `object : Listener`
            ("Ruby", "class") if self.code.get(at) == Some(&b'<') => return,
            ("Kotlin", "object") if self.code.get(at) == Some(&b':') => return,
            ("Erlang", _) => {
                let at = self.blanks(at + usize::from(self.code.get(at) == Some(&b'(')), l.to);
                let w = self.word(at);
                if !w.is_empty() {
                    out.push(Found { at, len: w.len(), kind });
                }
                return;
            }
            ("Haskell", _) if l.first > l.from => return,
            ("Haskell", "type" | "data") if matches!(self.word(at), "instance") => return,
            ("Haskell", "class") => {
                // `class (Eq a) => Ord a where`
                let line = &self.text[at..l.to];
                let at = at + line.find("=>").map_or(0, |n| n + 2);
                let at = self.blanks(at, l.to);
                let w = self.word(at);
                if !w.is_empty() {
                    out.push(Found { at, len: w.len(), kind });
                }
                return;
            }
            // In something that has no name.
            ("OCaml", "let" | "and") if l.first > l.from && inside.is_none() => return,
            ("OCaml", _) => {
                let mut at = at;
                // `type 'a t`, `type ('a, 'b) t`, `let rec f`, `module type S`
                loop {
                    at = self.blanks(at, l.to);
                    match self.code.get(at) {
                        Some(b'(') if word == "type" => at = self.closed(at),
                        Some(b'\'' | b'+' | b'-') => at += 1 + self.word(at + 1).len(),
                        Some(b'%') => at += 1 + self.word(at + 1).len(),
                        _ if matches!(self.word(at), "rec" | "nonrec" | "type") => at += self.word(at).len(),
                        _ => break,
                    }
                }
                let w = self.word(at);
                if w.is_empty() || w == "_" {
                    return;
                }
                let end = at + w.len() + usize::from(self.code.get(at + w.len()) == Some(&b'\''));
                // `let x = 1` is a value, `let f x = 1` a function; `in` makes either local.
                let next = self.blanks(end, l.to);
                let value = word == "let" && matches!(self.code.get(next), Some(b'=' | b':')) && !self.text[next..l.to].contains("fun");
                out.push(Found { at, len: end - at, kind: if value { Property } else { kind } });
                return;
            }
            ("Cython", "cdef" | "cpdef") => {
                let head = &self.text[at..l.to];
                let Some(p) = head.find('(').filter(|p| !head[..*p].contains('=')) else { return };
                let name = head[..p].trim_end().rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or("");
                if !name.is_empty() && !within {
                    let from = at + head[..p].trim_end().len() - name.len();
                    out.push(Found { at: from, len: name.len(), kind });
                }
                return;
            }
            ("Dart", "extension" | "class" | "enum" | "mixin") if self.word(at) == "on" => return,
            ("Dart", "extension") if self.word(at) == "type" => {
                let at = self.blanks(at + 4, l.to);
                let w = self.word(at);
                if !w.is_empty() {
                    out.push(Found { at, len: w.len(), kind });
                }
                return;
            }
            ("GraphQL", "query" | "mutation" | "subscription" | "fragment") if inside.is_some() => return,
            ("Dart", "typedef") => {
                let head = &self.text[at..l.to];
                let end = head.find(['=', '(', '<', ';']).unwrap_or(head.len());
                let name = head[..end].trim_end().rsplit(' ').next().unwrap_or("");
                if !name.is_empty() {
                    out.push(Found { at: at + head[..end].trim_end().len() - name.len(), len: name.len(), kind });
                }
                return;
            }
            ("Dart", "get" | "set") if within || !self.code.get(at).is_some_and(|c| is_word(*c)) => return,
            _ => {}
        }
        // `const Point = struct {` of Zig is a type; `var (a, b) = ..` is several.
        // `protocol: url`, `case is X:`
        if matches!(self.code.get(at), Some(b':' | b'=' | b'.' | b',')) && (kind != Function || lang == "Ruby") {
            return;
        }
        let Some((from, len)) = self.last(at, l.to, kind == Function && matches!(lang, "Ruby" | "Scala" | "Swift")) else { return };
        let name = &self.text[from..from + len];
        if name == "self" {
            return;
        }
        let mut kind = kind;
        if lang == "Zig" && kind == Property {
            let rest = self.text[from + len..l.to].trim_start().trim_start_matches('=').trim_start();
            let made = |w: &str| {
                rest.starts_with(w) || rest.strip_prefix("extern ").or(rest.strip_prefix("packed ")).is_some_and(|r| r.starts_with(w))
            };
            kind = if made("struct") || made("union") || made("opaque") {
                Class
            } else if made("enum") {
                Enum
            } else {
                kind
            };
        }
        if lang == "Lua" && self.word(at) == "" {
            return;
        }
        out.push(Found { at: from, len, kind });
        // `case a, b(Int), c`
        if lang == "Swift" && word == "case" {
            let mut i = from + len;
            while i < l.to {
                match self.code[i] {
                    b'(' => i = self.closed(i),
                    b',' => {
                        i = self.blanks(i + 1, l.to);
                        let w = self.word(i);
                        if !w.is_empty() {
                            out.push(Found { at: i, len: w.len(), kind });
                        }
                        i += w.len().max(1);
                    }
                    _ => i += 1,
                }
            }
        }
    }

    /// What is declared without a word for it.
    #[allow(clippy::too_many_arguments)]
    fn also(&self, l: &Line, at: usize, within: bool, inside: Option<Kind>, owner: &str, modified: bool, out: &mut Vec<Found>) {
        let line = &self.text[at.min(l.to)..l.to];
        let code = |a: usize| self.code.get(a).copied().unwrap_or(b'\n');
        match self.lang.also {
            Also::Nothing => {}
            Also::Shell => {
                // Names of functions may have `-`, `:` and `.` in them.
                let n = line.bytes().position(|c| !(is_word(c) || matches!(c, b'-' | b':' | b'.'))).unwrap_or(line.len());
                let p = self.blanks(at + n, l.to);
                if n > 0 && code(p) == b'(' && code(self.blanks(p + 1, l.to)) == b')' {
                    out.push(Found { at, len: n, kind: Function });
                }
            }
            Also::Given => {
                // `M.name = function(`, `name <- function(`
                if let Some((name, rest)) = line.strip_prefix('`').and_then(|l| l.split_once('`')) {
                    if rest.trim_start().strip_prefix("<-").is_some_and(|r| r.trim_start().starts_with("function")) {
                        out.push(Found { at: at + 1, len: name.len(), kind: Function });
                    }
                    return;
                }
                let n = line.bytes().position(|c| !(is_word(c) || matches!(c, b'.' | b':'))).unwrap_or(line.len());
                let rest = line[n..].trim_start();
                let Some(value) = rest.strip_prefix("<-").or_else(|| rest.strip_prefix('=').filter(|r| !r.starts_with('='))) else {
                    return;
                };
                let made = value.trim_start();
                let function =
                    ["function(", "function ("].iter().any(|f| made.starts_with(f)) || made.starts_with("\\(") && self.lang.name == "R";
                if n == 0 || !function {
                    return;
                }
                let name = if self.lang.name == "R" { &line[..n] } else { line[..n].rsplit(['.', ':']).next().unwrap_or("") };
                if !name.is_empty() {
                    out.push(Found { at: at + n - name.len(), len: name.len(), kind: Function });
                }
            }
            Also::Signed => {
                if l.first > l.from {
                    return;
                }
                // `a, b :: Int`, `(<+>) :: ..`, `name` with `:: ..` below
                let (mut i, mut names) = (at, vec![]);
                loop {
                    let w = self.word(i);
                    let len = match code(i) {
                        b'(' => self.closed(i) - i,
                        _ if w.is_empty() => 0,
                        _ => w.len() + self.code[i + w.len()..l.to].iter().take_while(|c| **c == b'\'').count(),
                    };
                    if len == 0 {
                        return;
                    }
                    names.push(if code(i) == b'(' { (i + 1, len.max(3) - 2) } else { (i, len) });
                    i = self.blanks(i + len, l.to);
                    if code(i) != b',' {
                        break;
                    }
                    i = self.blanks(i + 1, l.to);
                }
                if self.text.get(i..(i + 200).min(self.text.len())).unwrap_or("").trim_start().starts_with("::") {
                    out.extend(names.into_iter().map(|(at, len)| Found { at, len, kind: Function }));
                }
            }
            Also::Clause => {
                let w = self.word(at);
                if l.first == l.from && !w.is_empty() && code(at + w.len()) == b'(' && w.as_bytes()[0].is_ascii_lowercase() {
                    let end = self.closed(at + w.len());
                    let rest = self.text.get(end..(end + 200).min(self.text.len())).unwrap_or("");
                    if rest.trim_start().starts_with("->") || rest.trim_start().starts_with("when") {
                        out.push(Found { at, len: w.len(), kind: Function });
                    }
                }
            }
            Also::Short => {
                let Some((from, len)) = self.last(at, l.to, false) else { return };
                if code(from + len) == b'(' && !within {
                    let end = self.closed(from + len);
                    let rest = self.text.get(end..l.to).unwrap_or("").trim_start();
                    if rest.starts_with('=') && !rest.starts_with("==") || rest.starts_with("::") || rest.starts_with("where") {
                        out.push(Found { at: from, len, kind: Function });
                    }
                }
            }
            Also::Create => {
                let mut words = line.split_ascii_whitespace().map(str::to_ascii_lowercase);
                if words.next().as_deref() != Some("create") {
                    return;
                }
                let mut kind = None;
                let mut i = at;
                while i < l.to {
                    let w = self.word(i);
                    let low = w.to_ascii_lowercase();
                    match (&*low, kind) {
                        ("table" | "view", _) => kind = Some(Class),
                        ("function" | "procedure" | "trigger", _) => kind = Some(Function),
                        ("type" | "domain", _) => kind = Some(Type),
                        ("index" | "sequence" | "extension" | "schema" | "database" | "role" | "user" | "policy", None) => return,
                        (
                            "" | "create" | "or" | "replace" | "if" | "not" | "exists" | "temp" | "temporary" | "materialized" | "unique"
                            | "unlogged",
                            _,
                        ) => {}
                        (_, Some(kind)) => {
                            // `schema.name`, `"name"`
                            let (mut from, mut len) = (i, w.len());
                            while matches!(code(from + len), b'.' | b'"' | b'`') {
                                let skip =
                                    from + len + self.text[from + len..].bytes().take_while(|c| matches!(c, b'.' | b'"' | b'`')).count();
                                let w = self.word(skip);
                                if w.is_empty() {
                                    break;
                                }
                                (from, len) = (skip, w.len());
                            }
                            out.push(Found { at: from, len, kind });
                            return;
                        }
                        _ => {}
                    }
                    i += w.len().max(1);
                }
            }
            Also::Quoted => {
                let kind = match self.word(at) {
                    "resource" | "data" => Class,
                    "module" => Namespace,
                    "variable" | "output" | "provider" => Property,
                    _ => return,
                };
                let mut last = None;
                let mut rest = line;
                let mut i = at;
                while let Some(a) = rest.find('"') {
                    let Some(n) = rest[a + 1..].find('"') else { break };
                    last = Some((i + a + 1, n));
                    i += a + n + 2;
                    rest = &rest[a + n + 2..];
                }
                if let Some((at, len)) = last.filter(|_| inside.is_none()) {
                    out.push(Found { at, len, kind });
                }
            }
            Also::ObjC if matches!(line.as_bytes().first(), Some(b'-' | b'+')) => {
                let mut i = self.blanks(at + 1, l.to);
                if code(i) == b'(' {
                    i = self.blanks(self.closed(i), l.to);
                }
                let w = self.word(i);
                if !w.is_empty() && inside.is_some() {
                    out.push(Found { at: i, len: w.len(), kind: Function });
                }
            }
            Also::ObjC if line.starts_with("@property") => {
                let end = line.find(';').unwrap_or(line.len());
                let name = line[..end].trim_end().rsplit(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap_or("");
                if !name.is_empty() {
                    out.push(Found { at: at + line[..end].trim_end().len() - name.len(), len: name.len(), kind: Property });
                }
            }
            Also::Typed | Also::ObjC => {
                if within || line.starts_with(['}', ')', '#', '@']) {
                    return;
                }
                // `Type name(..) {`, `Type name = ..;`, `Name(..)`, `Name.other(..)`
                let mut i = at;
                let mut words: Vec<(usize, usize)> = vec![];
                let mut gap = true;
                while i < self.code.len() {
                    match self.code[i] {
                        b'<' | b'[' => {
                            i = self.closed(i);
                            gap = true;
                            continue;
                        }
                        c if is_word(c) || c == b'$' => {
                            let n = self.word(i).len().max(1);
                            if is_in(CONTROL, self.word(i)) {
                                return;
                            }
                            words.push((i, n));
                            i += n;
                            gap = false;
                            continue;
                        }
                        b'.' if !gap => {}
                        b' ' | b'\t' | b'*' | b'?' | b'&' | b',' => gap = true,
                        b'\n' if words.len() < 2 && i < l.to + 1 && !line.trim_end().ends_with([';', '{', '}']) => gap = true,
                        _ => break,
                    }
                    i += 1;
                }
                let (Some(&(from, len)), end) = (words.last(), code(i)) else { return };
                let name = &self.text[from..from + len];
                let typed = words.len() > 1 && from > 0 && self.code[from - 1] != b'.' || modified;
                if name.as_bytes()[0].is_ascii_digit() {
                    return;
                }
                let made = name == owner
                    || words.len() > 1 && self.code[from - 1] == b'.' && {
                        let (a, n) = words[words.len() - 2];
                        self.text[a..a + n] == *owner
                    };
                if end == b'(' {
                    let after = self.closed(i);
                    let rest = self.text.get(after..).unwrap_or("").trim_start();
                    let body = ["{", "=>", "async", "sync*", "throws", "__attribute__"].iter().any(|s| rest.starts_with(s))
                        || rest.starts_with(':') && made;
                    if body && (typed || made || inside.is_some()) || rest.starts_with(';') && (typed || made) && inside.is_some() {
                        out.push(Found { at: from, len, kind: Function });
                    }
                } else if self.lang.name == "Dart" && matches!(end, b'=' | b';') && typed && (inside.is_some() || words.len() > 1) {
                    out.push(Found { at: from, len, kind: Property });
                }
            }
        }
    }
}

/// What a file declares, and every place a name stands in its code.
pub fn read(path: &str, text: &str) -> FileFacts {
    let ext = path.rsplit_once('.').map_or("", |p| p.1);
    let Some(lang) = lang(ext) else { return FileFacts::default() };
    let mut facts = FileFacts { plain: Some(lang.name), ..Default::default() };
    // The same ending is used by MATLAB.
    if lang.also == Also::ObjC && !["@interface", "@implementation", "@protocol", "#import", "#include"].iter().any(|w| text.contains(w)) {
        return facts;
    }
    let mut m = Mask {
        text: text.as_bytes(),
        out: text.as_bytes().to_vec(),
        look: lang.look,
        ruby: lang.name == "Ruby",
        shell: lang.also == Also::Shell,
        notes: vec![],
    };
    m.code(0, None, 0);
    let Mask { out: code, notes, .. } = m;
    facts.quiet = notes;
    let r = Reader { text, code: &code, lang };

    let mut lines: Vec<Line> = vec![];
    let (mut from, mut no) = (0, 0);
    for l in code.split_inclusive(|c| *c == b'\n') {
        no += 1;
        let bare = l.trim_ascii_start();
        if !bare.is_empty() {
            let to = from + l.trim_ascii_end().len();
            lines.push(Line { from, first: from + l.len() - bare.len(), to, no });
        }
        from += l.len();
    }
    let indent = |l: &Line| code[l.from..l.first].iter().map(|c| if *c == b'\t' { 4 } else { 1 }).sum::<usize>();
    // What is open: definition, and how far it is indented.
    let mut open: Vec<(DefIx, usize)> = vec![];
    let mut skip_to = 0;
    for (i, l) in lines.iter().enumerate() {
        let deep = indent(l);
        let c = code[l.first];
        // `) {`, `{` on its own line, `} else {` still belong to what is open.
        let closes = matches!(c, b'}' | b')' | b']' | b'{') || r.is_said(l.first, "end") || r.is_said(l.first, "@end");
        // What is in these is not indented.
        let wide_of = |facts: &FileFacts, o: Option<&(DefIx, usize)>| {
            o.is_some_and(|o| {
                let k = facts.defs[o.0 as usize].kind;
                lang.also == Also::ObjC && matches!(k, Class | Interface) && !r.is_said(l.first, "@end")
                // The last `end` is its own, and what is left open ends with the file.
                || lang.name == "Julia" && k == Namespace
            })
        };
        // `as $$ .. $$ language sql;`
        if lang.also == Also::Create
            && let Some(&(d, _)) = open.last()
            && facts.defs[d as usize].kind == Function
            && text[facts.defs[d as usize].start as usize..l.first].matches("$$").count() % 2 == 1
        {
            if text[l.first..l.to].contains("$$") {
                close(&mut facts, d, &lines[..=i], text);
                open.pop();
            }
            continue;
        }
        // It ends what holds the last method, not that.
        while r.is_said(l.first, "@end") && open.last().is_some_and(|o| !matches!(facts.defs[o.0 as usize].kind, Class | Interface)) {
            let (d, _) = open.pop().expect("some");
            close(&mut facts, d, &lines[..i], text);
        }
        let mut wide = wide_of(&facts, open.last());
        let goes_on_with = ["rescue", "ensure", "else", "elsif", "elseif", "catch", "finally", "after", "then", "where"];
        if !wide && open.last().is_some_and(|o| o.1 == deep) && goes_on_with.iter().any(|w| r.is_said(l.first, w)) {
            continue;
        }
        while let Some(&(d, at)) = open.last() {
            let ends = !wide && (deep < at || deep == at && !closes);
            // A second clause of the same function goes on with it.
            if !ends {
                break;
            }
            close(&mut facts, d, &lines[..i], text);
            open.pop();
            wide = wide_of(&facts, open.last());
        }
        if !wide && closes && deep == open.last().map_or(usize::MAX, |o| o.1) {
            let goes_on = matches!(code[l.to - 1], b'{' | b'=' | b'(' | b':' | b',')
                || c == b'{' && code[l.to - 1] != b'}'
                || matches!(c, b')' | b']') && !text[..l.to].ends_with([')', ';', '}']);
            if !goes_on && let Some((d, _)) = open.pop() {
                close(&mut facts, d, &lines[..=i], text);
            }
            continue;
        }
        if l.first < skip_to {
            continue;
        }
        let around = open.last().map(|o| (o.0, facts.defs[o.0 as usize].kind));
        let own: Str = around.map_or("".into(), |a| facts.defs[a.0 as usize].name.clone());
        let kind = around.map(|a| if a.1 == Kind::Method { Function } else { a.1 });
        let mut found = vec![];
        r.declared(l, kind, &own, &mut found);
        let several = found.len() > 1;
        for f in found {
            let name = &text[f.at..f.at + f.len];
            // Clauses of one function, one after the other: Elixir, Erlang, Haskell, Julia.
            if let Some(d) = facts.defs.last_mut()
                && *d.name == *name
                && d.kind == f.kind
                && matches!(lang.name, "Elixir" | "Erlang")
                && d.parent == around.map(|a| a.0)
            {
                d.more_lines.push(l.no);
                let d = facts.defs.len() as DefIx - 1;
                open.push((d, deep));
                continue;
            }
            let owner = around.filter(|a| matches!(a.1, Class | Interface | Enum | Namespace | Type)).map(|a| a.0);
            let is_member = owner.is_some_and(|o| facts.defs[o as usize].kind != Namespace) || owner.is_some() && lang.name == "Ruby";
            let head = r.head_end(f.at + f.len);
            skip_to = skip_to.max(if f.kind == Function { head } else { 0 });
            facts.defs.push(Def {
                name: name.into(),
                kind: if f.kind == Function && is_member { Kind::Method } else { f.kind },
                line: text[l.from..f.at].bytes().filter(|c| *c == b'\n').count() as u32 + l.no,
                end_line: l.no,
                name_pos: f.at as u32,
                start: l.first as u32,
                end: l.to as u32,
                body: Some(head as u32).filter(|_| matches!(f.kind, Function | Macro | Class | Interface | Enum | Namespace)),
                owner,
                parent: around.map(|a| a.0),
                sym: None,
                exported: true,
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
            // Adds to a type that is elsewhere.
            if matches!(lang.name, "Swift" | "Dart") && r.text[l.first..f.at].split(' ').any(|w| w == "extension") {
                let d = facts.defs.len() as DefIx - 1;
                facts.parts.push((self::name(name), d));
            }
            if !several {
                open.push((facts.defs.len() as DefIx - 1, deep));
            }
        }
    }
    while let Some((d, _)) = open.pop() {
        close(&mut facts, d, &lines, text);
    }
    refs(&r, &lines, &mut facts);
    facts
}

fn close(facts: &mut FileFacts, d: DefIx, lines: &[Line], text: &str) {
    if let Some(l) = lines.last() {
        let d = &mut facts.defs[d as usize];
        d.end = d.end.max(l.to as u32).min(text.len() as u32);
        d.end_line = d.end_line.max(l.no);
    }
}

fn refs(r: &Reader, lines: &[Line], facts: &mut FileFacts) {
    let names: rustc_hash::FxHashSet<u32> = facts.defs.iter().map(|d| d.name_pos).collect();
    // By start; what is inside comes later.
    let mut order: Vec<u32> = (0..facts.defs.len() as u32).collect();
    order.sort_by_key(|d| facts.defs[*d as usize].start);
    let (mut next, mut open): (usize, Vec<u32>) = (0, vec![]);
    let asks = matches!(r.lang.name, "Ruby" | "Elixir");
    let dash = r.lang.also == Also::Shell;
    for l in lines {
        let mut at = l.first;
        while at < l.to {
            if !is_word(r.code[at]) {
                at += 1;
                continue;
            }
            let mut end = at;
            while end < l.to && (is_word(r.code[end]) || dash && r.code[end] == b'-') {
                end += 1;
            }
            if asks && end < l.to && matches!(r.code[end], b'?' | b'!') && r.code.get(end + 1) != Some(&b'=') {
                end += 1;
            }
            while next < order.len() && facts.defs[order[next] as usize].start as usize <= at {
                open.push(order[next]);
                next += 1;
            }
            while open.last().is_some_and(|d| facts.defs[*d as usize].end as usize <= at) {
                open.pop();
            }
            let w = r.text.get(at..end).unwrap_or("");
            if w.len() > 1 && !w.as_bytes()[0].is_ascii_digit() && !names.contains(&(at as u32)) {
                let heir = open.last().is_some_and(|d| is_above(r, &facts.defs[*d as usize], at, end));
                let call = r.code.get(end) == Some(&b'(') || asks && at > 0 && r.code[at - 1] == b'.' || dash && at == l.first;
                facts.before.push(if at > 0 { r.code[at - 1] } else { b' ' });
                facts.refs.push(Ref {
                    target: Target::Nom(0, name(w)),
                    kind: match () {
                        _ if heir => RefKind::Extends,
                        _ if call => RefKind::Call,
                        _ => RefKind::Use,
                    },
                    pos: at as u32,
                    line: l.no,
                    argc: None,
                    from: open.last().copied(),
                });
            }
            at = end;
        }
    }
}

/// Is the name from `at` to `end` one of the types that `d` says it is a kind of?
fn is_above(r: &Reader, d: &Def, at: usize, end: usize) -> bool {
    let from = d.name_pos as usize + d.name.len();
    if !matches!(d.kind, Class | Interface | Enum) || at < from || d.body.is_none_or(|b| end > b as usize) {
        return false;
    }
    // `Shop::Base`: the last word is the type.
    if matches!(r.code.get(end), Some(b'.' | b':')) && r.code.get(end + 1).is_some_and(|c| is_word(*c) || *c == b':') {
        return false;
    }
    let before = &r.text[from..at];
    let says = |all: &[&str]| before.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| all.contains(&w));
    let mut deep = 0;
    let mut colon = false;
    for c in before.bytes() {
        deep += i32::from(matches!(c, b'(' | b'<' | b'[')) - i32::from(matches!(c, b')' | b'>' | b']'));
        colon |= c == b':' && deep == 0;
    }
    match r.lang.name {
        "Ruby" => before.trim_start().starts_with('<'),
        "Kotlin" | "Swift" => deep == 0 && colon && !says(&["where"]),
        "Objective-C" => colon || deep == 1,
        "Scala" | "Groovy" | "Dart" => deep == 0 && says(&["extends", "with", "implements", "on"]),
        "Solidity" => deep == 0 && says(&["is"]),
        "Cython" => deep == 1,
        "GraphQL" => says(&["implements"]),
        _ => false,
    }
}

/// Which languages can use what the others of them declare.
pub fn family(lang: &str) -> u8 {
    LANGS.iter().find(|l| l.name == lang).map_or(0, |l| l.family)
}

/// Must what is called have `(` after it?
fn needs_paren(lang: &str) -> bool {
    matches!(lang, "Kotlin" | "Groovy" | "Swift" | "Dart" | "Lua" | "Erlang" | "Zig" | "R" | "Julia" | "Solidity" | "Cython")
}

/// What the names may mean. One declaration of a name: that one. Several: that is left open.
pub fn link(files: &[crate::link::File], own: usize, out: &mut crate::link::Links) {
    use crate::link::{Edge, Gid};
    use rustc_hash::FxHashMap;
    let mut named: FxHashMap<(u8, Name), Vec<Gid>> = FxHashMap::default();
    let own_plain = || files[..own].iter().enumerate().filter_map(|(i, f)| Some((i as u32, &f.facts, f.facts.plain?)));
    for (f, facts, lang) in own_plain() {
        for (i, d) in facts.defs.iter().enumerate() {
            // Reopened and extended types are one.
            named.entry((family(lang), name(&d.name))).or_default().push(Gid { file: f, def: i as DefIx });
        }
    }
    let is_type = |k: Kind| matches!(k, Class | Interface | Enum | Type | Namespace);
    for (f, facts, lang) in own_plain() {
        for (i, r) in facts.refs.iter().enumerate() {
            let Target::Nom(_, n) = r.target else { continue };
            let Some(all) = named.get(&(family(lang), n)) else { continue };
            let before = facts.before.get(i).copied().unwrap_or(b' ');
            let def = |g: Gid| &files[g.file as usize].facts.defs[g.def as usize];
            let on_other = before == b'.';
            let suits = |g: &Gid| {
                let d = def(*g);
                let called = r.kind == RefKind::Call || before == b':';
                match d.kind {
                    k if is_type(k) || k == Macro => !on_other || d.owner.is_some() || matches!(lang, "Swift" | "Elixir"),
                    Property => on_other || g.file == f,
                    // Some call without `(`: there a word alone may be a local as well.
                    _ if needs_paren(lang) => called || on_other && lang != "Lua" || g.file == f && r.from != Some(g.def),
                    _ => called || on_other || g.file == f || !matches!(lang, "Ruby" | "Perl" | "Scala"),
                }
            };
            let fits: Vec<Gid> = all.iter().copied().filter(suits).collect();
            let here: Vec<Gid> = fits.iter().copied().filter(|g| g.file == f).collect();
            let it = if !here.is_empty() && (!on_other || fits.len() == here.len()) { &here } else { &fits };
            // Types may be declared in parts: Swift's extensions, Ruby's classes, a header and its code.
            let whole = |a: &[Gid]| a.len() > 1 && a.iter().all(|g| is_type(def(*g).kind));
            match &it[..] {
                [] => {}
                [g] => out.edges.push(Edge { file: f, rf: i as u32, to: *g }),
                v if whole(v) && v.len() < 9 => {
                    let main = v.iter().min_by_key(|g| (part(files, **g), g.file, g.def)).expect("some");
                    out.edges.push(Edge { file: f, rf: i as u32, to: *main });
                }
                // What an interface asks for and those that do it, the ways to call one function.
                v if v.len() <= 3 && !matches!(def(v[0]).kind, Property) => {
                    out.edges.extend(v.iter().map(|to| Edge { file: f, rf: i as u32, to: *to }));
                }
                _ => out.possible.push((f, i as u32)),
            }
        }
    }
}

/// Is this declaration an addition to one that is elsewhere?
fn part(files: &[crate::link::File], g: crate::link::Gid) -> bool {
    let f = &files[g.file as usize].facts;
    f.parts.iter().any(|p| p.1 == g.def)
}
