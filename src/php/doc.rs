//! What `/** .. */` comments say of types.

/// A type as a comment writes it. Words come with where they stand.
#[derive(Debug, Clone, PartialEq)]
pub enum D<'a> {
    Unknown,
    Word(&'a str, u32),
    Array(Box<D<'a>>),
    /// `A<B, C>`
    Of(&'a str, u32, Vec<D<'a>>),
    Union(Vec<D<'a>>),
    Both(Vec<D<'a>>),
    /// `callable(A): B`
    Fn(&'a str, u32, Option<Box<D<'a>>>),
}

/// `@name` and what follows it.
#[derive(Debug, Clone, Copy)]
pub struct Tag<'a> {
    pub name: &'a str,
    /// Where the rest of the line starts, and where the tag ends.
    pub at: usize,
    pub end: usize,
}

/// The tags of the comment at `from..to`. One written for a tool goes before a plain one.
pub fn tags(text: &str, from: usize, to: usize) -> Vec<Tag<'_>> {
    let mut out: Vec<(bool, Tag)> = vec![];
    let b = text.as_bytes();
    let mut i = from;
    while let Some(j) = text[i..to].find('@').map(|j| i + j) {
        i = j + 1;
        // It starts its line.
        let before = text[from..j].rfind('\n').map_or(from, |n| from + n + 1);
        if !text[before..j].bytes().all(|c| matches!(c, b' ' | b'\t' | b'*' | b'/')) {
            continue;
        }
        let mut e = i;
        while e < to && (b[e].is_ascii_alphanumeric() || b[e] == b'-') {
            e += 1;
        }
        let whole = &text[i..e];
        let name = whole.strip_prefix("phpstan-").or(whole.strip_prefix("psalm-")).unwrap_or(whole);
        out.push((name.len() == whole.len(), Tag { name, at: e, end: to.saturating_sub(2).max(e) }));
        i = e;
    }
    for k in 0..out.len() {
        let next = out.get(k + 1).map_or(out[k].1.end, |t| t.1.at - t.1.name.len() - 1);
        out[k].1.end = out[k].1.end.min(next.max(out[k].1.at));
    }
    out.sort_by_key(|t| t.0);
    out.into_iter().map(|t| t.1).collect()
}

pub struct Parser<'a> {
    text: &'a str,
    pub at: usize,
    end: usize,
}

impl<'a> Parser<'a> {
    pub fn new(text: &'a str, t: &Tag) -> Self {
        Parser { text, at: t.at, end: t.end }
    }

    fn peek(&self) -> u8 {
        if self.at < self.end { self.text.as_bytes()[self.at] } else { 0 }
    }

    /// Past blanks, and past the `*` a line starts with.
    pub fn skip(&mut self) {
        loop {
            match self.peek() {
                b' ' | b'\t' | b'\r' => self.at += 1,
                b'\n' => {
                    self.at += 1;
                    while matches!(self.peek(), b' ' | b'\t') {
                        self.at += 1;
                    }
                    if self.peek() == b'*' {
                        self.at += 1;
                    }
                }
                _ => return,
            }
        }
    }

    /// The rest of this line holds nothing but blanks?
    pub fn is_over(&self) -> bool {
        self.text[self.at.min(self.end)..self.end].lines().next().is_none_or(|l| l.trim_matches([' ', '\t', '*', '/', '\r']).is_empty())
    }

    pub fn word(&mut self) -> (&'a str, u32) {
        let from = self.at;
        let ok = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'\\' | b'-') || c >= 0x80;
        while ok(self.peek()) {
            self.at += 1;
        }
        (&self.text[from..self.at], from as u32)
    }

    /// `$name`, without the `$`.
    pub fn variable(&mut self) -> Option<&'a str> {
        self.skip();
        while matches!(self.peek(), b'.' | b'&') {
            self.at += 1;
        }
        if self.peek() != b'$' {
            return None;
        }
        self.at += 1;
        Some(self.word().0).filter(|w| !w.is_empty())
    }

    /// To after the bracket that closes the one at hand.
    fn past(&mut self) {
        let mut deep = 0i32;
        while self.at < self.end {
            match self.peek() {
                b'(' | b'{' | b'<' | b'[' => deep += 1,
                b')' | b'}' | b'>' | b']' => deep -= 1,
                q @ (b'\'' | b'"') => {
                    self.at += 1;
                    while self.at < self.end && self.peek() != q {
                        self.at += 1;
                    }
                }
                _ => {}
            }
            self.at += 1;
            if deep <= 0 {
                return;
            }
        }
    }

    /// A type, and with it all that is joined by `|` and `&`.
    pub fn ty(&mut self) -> D<'a> {
        self.union(0)
    }

    fn union(&mut self, deep: u32) -> D<'a> {
        if deep > 20 {
            self.at = self.end;
            return D::Unknown;
        }
        let mut all = vec![self.both(deep)];
        loop {
            // `Foo | Bar` may be spaced out; a new line ends it unless it starts with `|`.
            let was = self.at;
            self.skip();
            if self.peek() == b'|' {
                self.at += 1;
                self.skip();
                all.push(self.both(deep));
            } else {
                self.at = was;
                break;
            }
        }
        if all.len() == 1 { all.pop().expect("one") } else { D::Union(all) }
    }

    fn both(&mut self, deep: u32) -> D<'a> {
        let mut all = vec![self.one(deep)];
        loop {
            let was = self.at;
            self.skip();
            // `Foo &$x` is a parameter by reference.
            if self.peek() == b'&' && !matches!(self.text.as_bytes().get(self.at + 1), Some(b'$' | b'.')) {
                self.at += 1;
                self.skip();
                all.push(self.one(deep));
            } else {
                self.at = was;
                break;
            }
        }
        if all.len() == 1 { all.pop().expect("one") } else { D::Both(all) }
    }

    fn one(&mut self, deep: u32) -> D<'a> {
        self.skip();
        let mut out = match self.peek() {
            b'?' => {
                self.at += 1;
                self.one(deep + 1)
            }
            b'(' => {
                let from = self.at;
                self.at += 1;
                let t = self.union(deep + 1);
                self.skip();
                if self.peek() == b')' {
                    self.at += 1;
                    t
                } else {
                    // `($x is A ? B : C)`
                    self.at = from;
                    self.past();
                    D::Unknown
                }
            }
            b'\'' | b'"' => {
                self.past();
                D::Word("string", 0)
            }
            b'$' => {
                self.at += 1;
                match self.word().0 {
                    "this" => D::Word("$this", 0),
                    _ => D::Unknown,
                }
            }
            c if c.is_ascii_digit() || c == b'-' || c == b'+' => {
                self.at += 1;
                while matches!(self.peek(), b'0'..=b'9' | b'.' | b'_' | b'a'..=b'f' | b'A'..=b'F' | b'x') {
                    self.at += 1;
                }
                D::Word("int", 0)
            }
            _ => self.named(deep),
        };
        // `T[]`, and `T['key']`, which is another type.
        while self.peek() == b'[' {
            if self.text.as_bytes().get(self.at + 1) == Some(&b']') {
                self.at += 2;
                out = D::Array(Box::new(out));
            } else {
                self.past();
                out = D::Unknown;
            }
        }
        out
    }

    fn named(&mut self, deep: u32) -> D<'a> {
        let (w, pos) = self.word();
        if w.is_empty() {
            return D::Unknown;
        }
        match self.peek() {
            b'<' => {
                self.at += 1;
                let mut args = vec![];
                loop {
                    self.skip();
                    // `Foo<covariant Bar>`, `Foo<*>`
                    if matches!(self.peek(), b'*') {
                        self.at += 1;
                        args.push(D::Unknown);
                    } else {
                        let was = self.at;
                        let (v, _) = self.word();
                        if !(matches!(v, "covariant" | "contravariant") && self.peek() == b' ') {
                            self.at = was;
                        }
                        args.push(self.union(deep + 1));
                    }
                    self.skip();
                    match self.peek() {
                        b',' => self.at += 1,
                        b'>' => {
                            self.at += 1;
                            break;
                        }
                        _ => {
                            // Not understood: to the end, as nothing after it can be told.
                            self.at = self.end;
                            return D::Unknown;
                        }
                    }
                }
                D::Of(w, pos, args)
            }
            b'{' => {
                self.past();
                D::Word(if w.eq_ignore_ascii_case("object") { "mixed" } else { "array" }, 0)
            }
            b'(' => {
                self.past();
                let was = self.at;
                self.skip();
                let ret = if self.peek() == b':' {
                    self.at += 1;
                    self.skip();
                    Some(Box::new(self.both(deep + 1)))
                } else {
                    self.at = was;
                    None
                };
                D::Fn(w, pos, ret)
            }
            // `Foo::BAR`, `Foo::BAR_*`
            b':' if self.text[self.at..self.end].starts_with("::") => {
                self.at += 2;
                while matches!(self.peek(), b'*' | b'_') || self.peek().is_ascii_alphanumeric() {
                    self.at += 1;
                }
                D::Unknown
            }
            _ => D::Word(w, pos),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ty(s: &str) -> (D<'_>, &str) {
        let mut p = Parser::new(s, &Tag { name: "", at: 0, end: s.len() });
        let t = p.ty();
        (t, &s[p.at..])
    }

    #[test]
    fn types() {
        assert_eq!(ty("Foo|null $x").0, D::Union(vec![D::Word("Foo", 0), D::Word("null", 4)]));
        assert_eq!(ty("Foo[] $x").0, D::Array(Box::new(D::Word("Foo", 0))));
        assert_eq!(ty("Foo[] $x").1, " $x");
        assert_eq!(ty("array<int, \\A\\B> ok").0, D::Of("array", 0, vec![D::Word("int", 6), D::Word("\\A\\B", 11)]));
        assert_eq!(ty("array{a: Foo, b?: int}|A x").1, " x");
        assert_eq!(ty("callable(Foo, int): Bar $f").0, D::Fn("callable", 0, Some(Box::new(D::Word("Bar", 20)))));
        assert_eq!(ty("($x is Foo ? A : B)[] rest").0, D::Array(Box::new(D::Unknown)));
        assert_eq!(ty("Foo &$x").1, " &$x");
        assert_eq!(ty("Foo&Bar $x").0, D::Both(vec![D::Word("Foo", 0), D::Word("Bar", 4)]));
        assert_eq!(ty("Foo::BAR_* $x").1, " $x");
    }

    #[test]
    fn tags_of_a_comment() {
        let s = "/**\n * Says a@b.c\n * @param Foo $x\n * @phpstan-return A<\n *   B>\n */";
        let t = tags(s, 0, s.len());
        assert_eq!(t.iter().map(|t| t.name).collect::<Vec<_>>(), ["return", "param"]);
        let mut p = Parser::new(s, &t[0]);
        assert!(matches!(p.ty(), D::Of("A", _, a) if a.len() == 1));
    }
}
