//! Types that plain JavaScript says in comments: `@param {Cart} cart`, `@type`,
//! `@returns`, `@typedef`. What is not understood is `Unknown`, never a guess.

#[derive(Debug, Clone, PartialEq)]
pub enum Doc<'t> {
    Unknown,
    Prim,
    Str,
    Name(&'t str, Vec<Doc<'t>>),
    /// `import("./cart").Cart`
    Import(&'t str, Option<&'t str>),
    List(Box<Doc<'t>>),
    Any(Vec<Doc<'t>>),
}

struct P<'t> {
    s: &'t str,
}

/// The type in `text`, all of it or nothing.
pub fn parse(text: &str) -> Doc<'_> {
    let text = text.trim();
    let text = text.strip_suffix('=').unwrap_or(text);
    // `...Cart` stands for several of them.
    if text.starts_with("...") || text.contains('\n') {
        return Doc::Unknown;
    }
    let mut p = P { s: text };
    let t = p.union(0);
    p.space();
    t.filter(|_| p.s.is_empty()).unwrap_or(Doc::Unknown)
}

fn part(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$')
}

impl<'t> P<'t> {
    fn space(&mut self) {
        self.s = self.s.trim_start();
    }

    fn eat(&mut self, what: &str) -> bool {
        self.space();
        self.s.strip_prefix(what).map(|r| self.s = r).is_some()
    }

    fn union(&mut self, depth: u32) -> Option<Doc<'t>> {
        if depth > 8 {
            return None;
        }
        self.eat("|");
        let mut all = vec![self.post(depth)?];
        while self.eat("|") {
            all.push(self.post(depth)?);
        }
        Some(if all.len() == 1 { all.remove(0) } else { Doc::Any(all) })
    }

    fn post(&mut self, depth: u32) -> Option<Doc<'t>> {
        // `?Cart` may be null as well, `!Cart` never is.
        let mut t = if self.eat("?") {
            Doc::Any(vec![self.one(depth)?, Doc::Prim])
        } else {
            self.eat("!");
            self.one(depth)?
        };
        while self.eat("[]") {
            t = Doc::List(Box::new(t));
        }
        Some(t)
    }

    fn one(&mut self, depth: u32) -> Option<Doc<'t>> {
        self.space();
        if self.eat("(") {
            let t = self.union(depth + 1)?;
            return self.eat(")").then_some(t);
        }
        if let Some(q) = self.s.chars().next().filter(|c| matches!(c, '"' | '\'')) {
            self.text(q)?;
            return Some(Doc::Str);
        }
        if self.s.starts_with(|c: char| c.is_ascii_digit() || c == '-') {
            self.s = self.s.trim_start_matches(|c: char| c.is_ascii_digit() || matches!(c, '-' | '.'));
            return Some(Doc::Prim);
        }
        let word = self.word()?;
        if word == "import" && self.eat("(") {
            self.space();
            let q = self.s.chars().next()?;
            let from = self.text(q)?;
            if !self.eat(")") {
                return None;
            }
            let name = if self.eat(".") { Some(self.word()?) } else { None };
            return (!self.s.starts_with(['.', '<', '['])).then_some(Doc::Import(from, name));
        }
        if self.s.starts_with('.') && !self.s.starts_with(".<") {
            return None;
        }
        let mut args = vec![];
        if self.eat(".<") || self.eat("<") {
            loop {
                args.push(self.union(depth + 1)?);
                if !self.eat(",") {
                    break;
                }
            }
            if !self.eat(">") {
                return None;
            }
        }
        Some(match (word, args.len()) {
            ("string" | "String", _) => Doc::Str,
            (
                "number" | "Number" | "boolean" | "Boolean" | "bool" | "null" | "undefined" | "void" | "bigint" | "symbol" | "true"
                | "false" | "never",
                _,
            ) => Doc::Prim,
            ("any" | "unknown" | "object" | "Object" | "function" | "Function" | "typeof" | "keyof" | "this" | "readonly", _) => {
                return None;
            }
            ("Array", 1) => Doc::List(Box::new(args.remove(0))),
            ("Array", _) => return None,
            _ => Doc::Name(word, args),
        })
    }

    fn word(&mut self) -> Option<&'t str> {
        self.space();
        let end = self.s.find(|c| !part(c)).unwrap_or(self.s.len());
        let (w, rest) = self.s.split_at(end);
        self.s = rest;
        (!w.is_empty()).then_some(w)
    }

    fn text(&mut self, quote: char) -> Option<&'t str> {
        let rest = self.s.strip_prefix(quote)?;
        let end = rest.find(quote)?;
        self.s = &rest[end + 1..];
        Some(&rest[..end])
    }
}

/// The braces after `tag`, and what follows them: `@param {Cart} cart` is `("Cart", " cart")`.
pub fn tagged<'t>(comment: &'t str, tag: &'t str) -> impl Iterator<Item = (&'t str, &'t str)> {
    comment.match_indices(tag).filter_map(move |(at, _)| {
        let rest = comment[at + tag.len()..].trim_start_matches([' ', '\t']).strip_prefix('{')?;
        let mut open = 1;
        let end = rest.char_indices().find(|(_, c)| {
            open += (*c == '{') as i32 - (*c == '}') as i32;
            open == 0
        })?;
        Some((&rest[..end.0], &rest[end.0 + 1..]))
    })
}

/// The name a `@param` or `@typedef` speaks of. `None`: it is a part of another, `opts.size`.
pub fn named(rest: &str) -> Option<&str> {
    let rest = rest.trim_start_matches([' ', '\t']);
    let rest = rest.strip_prefix('[').unwrap_or(rest);
    let end = rest.find(|c| !part(c)).unwrap_or(rest.len());
    (end > 0 && !rest[end..].starts_with(['.', '['])).then_some(&rest[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_people_write() {
        let cart = || Doc::Name("Cart", vec![]);
        assert_eq!(parse("Cart"), cart());
        assert_eq!(parse("?Cart"), Doc::Any(vec![cart(), Doc::Prim]));
        assert_eq!(parse("Array.<Cart>"), Doc::List(Box::new(cart())));
        assert_eq!(parse("(Cart | string)[]="), Doc::List(Box::new(Doc::Any(vec![cart(), Doc::Str]))));
        assert_eq!(parse("Map<string, Cart>"), Doc::Name("Map", vec![Doc::Str, cart()]));
        assert_eq!(parse("import('./cart').Cart"), Doc::Import("./cart", Some("Cart")));
        for odd in ["function(Cart): string", "{ a: Cart }", "...Cart", "Cart<", "a.b.C", "*", "", "(a: Cart) => void", "Cart & Item"] {
            assert_eq!(parse(odd), Doc::Unknown, "{odd}");
        }
        let c = "/** @param {{a: {b: 1}}} x\n * @param {Cart} [cart=1] it\n * @param {Cart} opts.cart */";
        let all: Vec<_> = tagged(c, "@param").map(|(t, r)| (t, named(r))).collect();
        assert_eq!(all, [("{a: {b: 1}}", Some("x")), ("Cart", Some("cart")), ("Cart", None)]);
    }
}
