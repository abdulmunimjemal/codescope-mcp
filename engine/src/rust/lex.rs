//! Rust's tokens. Punctuation comes one sign at a time, so `>>` can close two brackets.

use crate::facts::{Name, name};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum K {
    Word,
    /// `r#type`: never a keyword.
    Raw,
    Life,
    Int,
    Float,
    Str,
    Char,
    Byte,
    Bytes,
    CStr,
    /// One sign.
    P(u8),
    Open(u8),
    Close(u8),
    End,
}

#[derive(Debug, Clone, Copy)]
pub struct Tok {
    pub k: K,
    pub at: u32,
    pub end: u32,
    pub line: u32,
    /// Of an opening bracket: the token that closes it.
    pub pair: u32,
    pub name: Name,
}

#[derive(Default)]
pub struct Lexed {
    pub toks: Vec<Tok>,
    /// Comments.
    pub quiet: Vec<(u32, u32)>,
    pub error: Option<(u32, &'static str)>,
}

fn wordy(c: char) -> bool {
    c == '_' || c.is_alphanumeric()
}

pub fn lex(text: &str) -> Lexed {
    let b = text.as_bytes();
    let mut out = Lexed { toks: Vec::with_capacity(b.len() / 4), ..Default::default() };
    let mut open: Vec<u32> = vec![];
    let (mut i, mut line) = (0, 1u32);
    if text.starts_with('\u{feff}') {
        i = 3;
    }
    // `#!/usr/bin/env`, and not `#![allow(..)]`.
    if text[i..].starts_with("#!") && !text[i + 2..].trim_start().starts_with('[') {
        i = text.find('\n').unwrap_or(b.len());
    }
    let fail = |out: &mut Lexed, line: u32, what: &'static str| {
        out.error.get_or_insert((line, what));
    };
    while i < b.len() {
        let c = b[i];
        let at = i;
        let l0 = line;
        let next = |n: usize| b.get(at + n).copied().unwrap_or(0);
        let k = match c {
            b'\n' => {
                line += 1;
                i += 1;
                continue;
            }
            b' ' | b'\t' | b'\r' => {
                i += 1;
                continue;
            }
            b'/' if next(1) == b'/' => {
                i = memchr(b, i, b'\n');
                out.quiet.push((at as u32, i as u32));
                continue;
            }
            b'/' if next(1) == b'*' => {
                let mut deep = 1;
                i += 2;
                while i < b.len() && deep > 0 {
                    match (b[i], b.get(i + 1)) {
                        (b'/', Some(b'*')) => {
                            deep += 1;
                            i += 1;
                        }
                        (b'*', Some(b'/')) => {
                            deep -= 1;
                            i += 1;
                        }
                        (b'\n', _) => line += 1,
                        _ => {}
                    }
                    i += 1;
                }
                if deep > 0 {
                    fail(&mut out, l0, "this comment is not closed");
                }
                out.quiet.push((at as u32, i as u32));
                continue;
            }
            b'"' => {
                i = string(b, i + 1, &mut line);
                K::Str
            }
            b'r' if next(1) == b'"' || next(1) == b'#' && raw_ahead(b, i + 1) => {
                i = raw(b, i + 1, &mut line);
                K::Str
            }
            b'b' if next(1) == b'"' => {
                i = string(b, i + 2, &mut line);
                K::Bytes
            }
            b'c' if next(1) == b'"' => {
                i = string(b, i + 2, &mut line);
                K::CStr
            }
            b'b' | b'c' if next(1) == b'r' && (next(2) == b'"' || next(2) == b'#' && raw_ahead(b, i + 2)) => {
                i = raw(b, i + 2, &mut line);
                if c == b'b' { K::Bytes } else { K::CStr }
            }
            b'b' if next(1) == b'\'' => {
                i = quoted(b, i + 2);
                K::Byte
            }
            b'\'' => {
                let rest = &text[i + 1..];
                let mut cs = rest.chars();
                let (first, second) = (cs.next().unwrap_or(' '), cs.next());
                if first != '\\' && second != Some('\'') && wordy(first) && !first.is_numeric() {
                    i += 1 + rest.find(|c| !wordy(c)).unwrap_or(rest.len());
                    // `'r#mod`
                    if first == 'r' && i == at + 2 && b.get(i) == Some(&b'#') {
                        i += 1 + text[i + 1..].find(|c| !wordy(c)).unwrap_or(0);
                    }
                    K::Life
                } else {
                    i = if first == '\\' { quoted(b, i + 1) } else { i + 1 + first.len_utf8() + 1 };
                    K::Char
                }
            }
            b'0'..=b'9' => {
                let mut k = K::Int;
                let radix = c == b'0' && matches!(next(1), b'x' | b'o' | b'b');
                i += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                    if !radix && matches!(b[i], b'e' | b'E') && matches!(b.get(i + 1), Some(b'+' | b'-')) {
                        i += 1;
                    }
                    i += 1;
                }
                let after = b.get(i + 1).copied().unwrap_or(0);
                if !radix && b.get(i) == Some(&b'.') && after != b'.' && after != b'_' && !after.is_ascii_alphabetic() && after < 128 {
                    k = K::Float;
                    i += 1;
                    while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                        if matches!(b[i], b'e' | b'E') && matches!(b.get(i + 1), Some(b'+' | b'-')) {
                            i += 1;
                        }
                        i += 1;
                    }
                } else if !radix {
                    let t = &text[at..i];
                    if t.contains("f32") || t.contains("f64") || t.contains(['e', 'E']) && !t.contains("size") {
                        k = K::Float;
                    }
                }
                k
            }
            b'(' | b'[' | b'{' => {
                i += 1;
                open.push(out.toks.len() as u32);
                K::Open(c)
            }
            b')' | b']' | b'}' => {
                i += 1;
                let want = match c {
                    b')' => b'(',
                    b']' => b'[',
                    _ => b'{',
                };
                let me = out.toks.len() as u32;
                match open.last() {
                    Some(o) if out.toks[*o as usize].k == K::Open(want) => {
                        let o = open.pop().expect("just seen");
                        out.toks[o as usize].pair = me;
                    }
                    Some(_) => {
                        fail(&mut out, l0, "this bracket closes another kind than the one that is open");
                        // The one it does close, if there is one: those inside were left open.
                        if let Some(p) = open.iter().rposition(|o| out.toks[*o as usize].k == K::Open(want)) {
                            for o in open.drain(p..) {
                                out.toks[o as usize].pair = me;
                            }
                        } else {
                            continue;
                        }
                    }
                    None => {
                        fail(&mut out, l0, "this bracket closes nothing");
                        continue;
                    }
                }
                K::Close(c)
            }
            _ if c == b'_' || c.is_ascii_alphabetic() || c >= 128 => {
                let mut s = i;
                let is_raw = c == b'r' && next(1) == b'#';
                if is_raw {
                    s += 2;
                }
                let len = text[s..].find(|c| !wordy(c)).unwrap_or(text.len() - s);
                i = s + len;
                if len == 0 {
                    let bad = text[i..].chars().next().unwrap_or(' ');
                    i += bad.len_utf8();
                    if !bad.is_whitespace() {
                        fail(&mut out, l0, "this does not parse");
                    }
                    continue;
                }
                let n = name(&text[s..i]);
                out.toks.push(Tok { k: if is_raw { K::Raw } else { K::Word }, at: s as u32, end: i as u32, line: l0, pair: 0, name: n });
                continue;
            }
            _ => {
                i += 1;
                K::P(c)
            }
        };
        i = i.min(b.len());
        // Not in the middle of a letter, whatever was cut short.
        while !text.is_char_boundary(i) {
            i += 1;
        }
        out.toks.push(Tok { k, at: at as u32, end: i as u32, line: l0, pair: 0, name: 0 });
    }
    if let Some(o) = open.first() {
        let l = out.toks[*o as usize].line;
        fail(&mut out, l, "this bracket is not closed");
    }
    let end = out.toks.len() as u32;
    for o in open {
        out.toks[o as usize].pair = end;
    }
    out.toks.push(Tok { k: K::End, at: b.len() as u32, end: b.len() as u32, line, pair: 0, name: 0 });
    out
}

fn memchr(b: &[u8], from: usize, c: u8) -> usize {
    b[from..].iter().position(|x| *x == c).map_or(b.len(), |n| from + n)
}

fn string(b: &[u8], mut i: usize, line: &mut u32) -> usize {
    while i < b.len() {
        match b[i] {
            b'"' => return i + 1,
            b'\\' => {
                i += 1;
                if b.get(i) == Some(&b'\n') {
                    *line += 1;
                }
            }
            b'\n' => *line += 1,
            _ => {}
        }
        i += 1;
    }
    i
}

/// After `'`: to behind the closing one.
fn quoted(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i] != b'\n' {
        match b[i] {
            b'\'' => return i + 1,
            b'\\' => i += 1,
            _ => {}
        }
        i += 1;
    }
    i
}

/// `#"`, `##"`, and not `#type`.
fn raw_ahead(b: &[u8], mut i: usize) -> bool {
    while b.get(i) == Some(&b'#') {
        i += 1;
    }
    b.get(i) == Some(&b'"')
}

fn raw(b: &[u8], mut i: usize, line: &mut u32) -> usize {
    let mut n = 0;
    while b.get(i) == Some(&b'#') {
        n += 1;
        i += 1;
    }
    i += 1;
    while i < b.len() {
        if b[i] == b'\n' {
            *line += 1;
        }
        if b[i] == b'"' && b[i + 1..].iter().take(n).filter(|c| **c == b'#').count() == n && b.len() > i + n {
            return i + 1 + n;
        }
        i += 1;
    }
    i
}
