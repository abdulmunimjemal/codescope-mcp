//! Writes down what a crate offers: every declaration others can see, without what is
//! inside functions. `core.txt`, `alloc.txt` and `std.txt` were made with it from the sources
//! that come with Rust (see `bench/rust/std.sh`).

use super::lex::{K, Tok, lex};
use std::fmt::Write;
use std::path::Path;

#[derive(Clone, Copy, PartialEq)]
enum In {
    Mod,
    /// `impl X`
    Own,
    Trait,
    /// `impl T for X`
    Impl,
}

/// Traits that say nothing a caller could see.
pub(super) const QUIET: &[&str] = &[
    "Send",
    "Sync",
    "Unpin",
    "UnwindSafe",
    "RefUnwindSafe",
    "StructuralPartialEq",
    "TrivialClone",
    "UseCloned",
    "Freeze",
    "CoerceUnsized",
    "DispatchFromDyn",
    "PinCoerceUnsized",
    "TrustedLen",
    "TrustedStep",
    "SourceIter",
    "InPlaceIterable",
    "TrustedRandomAccess",
    "TrustedRandomAccessNoCoerce",
    "ConstParamTy_",
    "UnsizedConstParamTy",
    "DerefPure",
    "LegacyReceiver",
    "TrustedFused",
    "BytewiseEq",
    "CloneFromCell",
    "UnsafeUnpin",
    "AsyncDrop",
    "Drop",
    "Allocator",
    "AsyncIterator",
    "Step",
    "NonDrop",
    "CloneToUninit",
    "StepByImpl",
    "ZipImpl",
    "FloatToInt",
    "ZeroablePrimitive",
    "Carryless",
];

pub fn outline(root: &Path, skip: &[String]) -> String {
    let mut out = String::new();
    file(root, root.parent().unwrap_or(root), skip, &mut out);
    out
}

fn file(path: &Path, dir: &Path, skip: &[String], out: &mut String) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let toks = lex(&text).toks;
    let w = Walk { text: &text, toks: &toks, dir, skip };
    w.all(0, toks.len() - 1, In::Mod, out);
}

struct Walk<'a> {
    text: &'a str,
    toks: &'a [Tok],
    dir: &'a Path,
    skip: &'a [String],
}

impl Walk<'_> {
    fn say(&self, i: usize) -> &str {
        self.toks.get(i).map_or("", |t| &self.text[t.at as usize..t.end as usize])
    }

    fn past(&self, i: usize) -> usize {
        if let K::Open(_) = self.toks[i].k { self.toks[i].pair as usize + 1 } else { i + 1 }
    }

    /// These tokens, with only the spaces they need.
    fn put(&self, from: usize, to: usize, out: &mut String) {
        let mut i = from;
        while i < to {
            // `[const] Trait`
            if self.toks[i].k == K::Open(b'[') && self.say(i + 1) == "const" && self.toks[i].pair as usize == i + 2 {
                i += 3;
                continue;
            }
            if self.say(i) == "#" && self.toks[i + 1].k == K::Open(b'[') {
                i = self.past(i + 1);
                continue;
            }
            self.one(i, out);
            i += 1;
        }
    }

    fn one(&self, i: usize, out: &mut String) {
        let s = self.say(i);
        let wordy = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '\'');
        let last = out.chars().next_back();
        let gap = i > 0 && self.toks[i - 1].end != self.toks[i].at;
        let both = matches!(self.toks[i].k, K::P(_)) && last.is_some_and(|c| c.is_ascii_punctuation() && !"(){}[];,".contains(c));
        if wordy(last) && wordy(s.chars().next()) || gap && both {
            out.push(' ');
        }
        if self.toks[i].k == K::Raw {
            out.push_str("r#");
        }
        out.push_str(s);
    }

    fn all(&self, mut i: usize, end: usize, place: In, out: &mut String) {
        while i < end {
            i = self.item(i, end, place, out);
        }
    }

    /// Writes one item and says where the next starts.
    fn item(&self, mut i: usize, end: usize, place: In, out: &mut String) -> usize {
        let (mut test, mut path) = (false, None);
        while self.say(i) == "#" {
            let at = if self.say(i + 1) == "!" { i + 2 } else { i + 1 };
            let close = self.toks[at].pair as usize;
            let all = &self.text[self.toks[at].at as usize..self.toks[close].end as usize];
            test |= all == "[cfg(test)]" || all.starts_with("[cfg(doc") || all.contains("cfg(all(test");
            if self.say(at + 1) == "path" {
                path = Some(self.say(at + 3).trim_matches('"').to_string());
            }
            i = close + 1;
        }
        if i >= end {
            return end;
        }
        let mut shown = false;
        if self.say(i) == "pub" {
            i += 1;
            shown = true;
            if self.toks[i].k == K::Open(b'(') && matches!(self.say(i + 1), "crate" | "super" | "self" | "in") {
                shown = false;
                i = self.past(i);
            }
            if self.say(i) == "impl" && self.toks[i + 1].k == K::Open(b'(') {
                i = self.past(i + 1);
            }
        }
        let head = i;
        while matches!(self.say(i), "unsafe" | "const" | "async" | "default" | "auto" | "extern" | "safe" | "final")
            || self.toks[i].k == K::Str
        {
            // `const X: T`, `extern crate`, `extern {`
            if self.say(i) == "const"
                && self.say(i + 1) != "impl"
                && (matches!(self.toks[i + 1].k, K::Raw) || matches!(self.say(i + 2), ":"))
                || self.say(i + 1) == "crate"
            {
                break;
            }
            i += 1;
        }
        let kind = self.say(i);
        let ends_at_semi = matches!(kind, "use" | "const" | "static" | "type" | "extern");
        let mut stop = i;
        // `where A: B<C, { D }>`
        let mut inside = 0;
        while stop < end && self.say(stop) != ";" && (ends_at_semi || inside > 0 || self.toks[stop].k != K::Open(b'{')) {
            inside += (self.say(stop) == "<") as i32 - (self.say(stop) == ">" && !matches!(self.say(stop - 1), "-" | "=")) as i32;
            stop = self.past(stop);
        }
        let next = if stop >= end { end } else { self.past(stop) };
        let braces = stop < end && self.toks[stop].k == K::Open(b'{');
        // `cfg_select! { unix => { pub mod unix; } _ => {} }`
        if !test && kind == "cfg_select" && place == In::Mod && braces {
            for j in stop + 1..next - 1 {
                if self.say(j) == ">" && self.say(j - 1) == "=" && self.toks[j + 1].k == K::Open(b'{') {
                    self.all(j + 2, self.toks[j + 1].pair as usize, place, out);
                }
            }
            return next;
        }
        // `alias_core_ffi! { c_char c_int }` of `std::os::raw`
        if kind == "alias_core_ffi" && braces {
            for j in stop + 1..next - 1 {
                out.push_str(&format!("pub use core::ffi::{};\n", self.say(j)));
            }
            return next;
        }
        if test || kind == "macro_rules" || kind == "macro" || self.say(i + 1) == "!" && kind != "impl" {
            return next;
        }
        let name = self.say(i + 1).to_string();
        let vis = if shown { "pub " } else { "" };
        match kind {
            "use" => {
                if name != "std" || shown {
                    out.push_str(vis);
                    self.put(head, next, out);
                    out.push('\n');
                }
            }
            "mod" => {
                if name == "arch" {
                    // Too much, and another for each machine.
                    out.push_str("pub mod arch {\ninclude!();\n}\n");
                    return next;
                }
                if self.skip.iter().any(|s| *s == name) || matches!(&*name, "tests" | "test") {
                    return next;
                }
                let mut inner = String::new();
                if braces {
                    let w = Walk { dir: &self.dir.join(&name), ..*self };
                    w.all(stop + 1, next - 1, In::Mod, &mut inner);
                } else {
                    let (a, b) = (self.dir.join(format!("{name}.rs")), self.dir.join(&name).join("mod.rs"));
                    let to = path.map(|p| self.dir.join(p)).unwrap_or(if a.exists() { a } else { b });
                    file(&to, &self.dir.join(&name), self.skip, &mut inner);
                }
                let _ = writeln!(out, "{vis}mod {name} {{\n{inner}}}");
            }
            "fn" => {
                if place == In::Impl || place != In::Trait && !shown {
                    return next;
                }
                out.push_str(vis);
                self.put(i, stop, out);
                out.push_str(if place == In::Trait && braces { "{}\n" } else { ";\n" });
            }
            "const" | "static" => {
                if place != In::Trait && place != In::Impl && !shown || name == "_" {
                    return next;
                }
                let eq = (i..stop).find(|j| self.say(*j) == "=" && !matches!(self.say(*j - 1), "<" | ">" | "=")).unwrap_or(stop);
                out.push_str(vis);
                self.put(i, eq, out);
                // Without a value it would have to be given.
                out.push_str(if place == In::Trait && eq < stop { "=0;\n" } else { ";\n" });
            }
            "type" => {
                out.push_str(vis);
                self.put(i, next, out);
                out.push('\n');
            }
            "enum" | "union" | "struct" => {
                out.push_str(vis);
                self.put(i, stop, out);
                if !braces {
                    out.push_str(";\n");
                } else if kind == "enum" {
                    self.put(stop, next, out);
                    out.push('\n');
                } else {
                    out.push('{');
                    let mut j = stop + 1;
                    while j < next - 1 {
                        let mut k = j;
                        while self.say(k) == "#" {
                            k = self.past(k + 1);
                        }
                        let mut e = k;
                        let mut deep = 0;
                        while e < next - 1 && (self.say(e) != "," || deep > 0) {
                            deep += (self.say(e) == "<") as i32 - (self.say(e) == ">" && self.say(e - 1) != "-") as i32;
                            e = self.past(e);
                        }
                        if self.say(k) == "pub" && self.toks[k + 1].k != K::Open(b'(') {
                            self.put(k, e, out);
                            out.push(',');
                        }
                        j = e + 1;
                    }
                    out.push_str("}\n");
                }
            }
            "trait" => {
                out.push_str(vis);
                self.put(i, stop, out);
                if braces {
                    out.push_str("{\n");
                    self.all(stop + 1, next - 1, In::Trait, out);
                    out.push_str("}\n");
                } else {
                    out.push_str(";\n");
                }
            }
            "impl" if braces => {
                // `impl<..> X<..> for`, outside every bracket.
                let mut deep = 0;
                let mut of = None;
                let mut j = i + 1;
                while j < stop {
                    match self.say(j) {
                        "<" => deep += 1,
                        ">" if self.say(j - 1) != "-" => deep -= 1,
                        "for" if deep == 0 && self.say(j + 1) != "<" => of = Some(j),
                        "where" if deep == 0 => break,
                        _ => {}
                    }
                    j = self.past(j);
                }
                if let Some(f) = of {
                    // The last word of the trait's path before its arguments.
                    let mut deep = 0;
                    let mut last = "";
                    for j in i + 1..f {
                        match self.say(j) {
                            "<" => deep += 1,
                            ">" if self.say(j - 1) != "-" => deep -= 1,
                            s if deep == 0 && self.toks[j].k == K::Word => last = s,
                            _ => {}
                        }
                    }
                    if QUIET.contains(&last) || last.starts_with("Spec") || last.contains("Spec") && last.ends_with("Impl") {
                        return next;
                    }
                }
                let mut inner = String::new();
                self.all(stop + 1, next - 1, if of.is_some() { In::Impl } else { In::Own }, &mut inner);
                if of.is_none() && inner.is_empty() {
                    return next;
                }
                self.put(i, stop, out);
                let _ = writeln!(out, "{{{}{inner}}}", if inner.is_empty() { "" } else { "\n" });
            }
            "extern" if name == "crate" => {}
            _ => {}
        }
        next
    }
}
