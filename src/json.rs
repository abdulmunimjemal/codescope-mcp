//! Changes the text of a JSON file and leaves everything else in it as it was
//! written: people format their settings as they like.

use serde::Serialize;
use serde_json::{Map, Value};

struct Node {
    start: usize,
    end: usize,
    parts: Parts,
}

enum Parts {
    None,
    /// Where each begins, counting its key, its key, and its value.
    Some(Vec<(usize, Option<String>, Node)>),
}

fn space(t: &[u8], mut i: usize) -> usize {
    while t.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    i
}

fn string(t: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    while t[i] != b'"' {
        i += if t[i] == b'\\' { 2 } else { 1 };
    }
    i + 1
}

/// The value at `i`. The text has been read as JSON before, so it is right.
fn node(t: &str, i: usize) -> Node {
    let b = t.as_bytes();
    let start = space(b, i);
    let close = match b[start] {
        b'"' => return Node { start, end: string(b, start), parts: Parts::None },
        b'{' => b'}',
        b'[' => b']',
        _ => {
            let len = b[start..].iter().position(|c| matches!(c, b',' | b'}' | b']') || c.is_ascii_whitespace());
            return Node { start, end: len.map_or(b.len(), |n| start + n), parts: Parts::None };
        }
    };
    let mut parts = vec![];
    let mut i = space(b, start + 1);
    while b[i] != close {
        let first = i;
        let mut key = None;
        if close == b'}' {
            let end = string(b, i);
            key = serde_json::from_str(&t[i..end]).ok();
            i = space(b, end) + 1;
        }
        let value = node(t, i);
        i = space(b, value.end);
        parts.push((first, key, value));
        if b[i] == b',' {
            i = space(b, i + 1);
        }
    }
    Node { start, end: i + 1, parts: Parts::Some(parts) }
}

struct Text<'a> {
    t: &'a str,
    /// What one step of indentation is, and how lines end.
    step: String,
    line_end: &'static str,
    /// From, to, and what goes there.
    edits: Vec<(usize, usize, String)>,
}

impl Text<'_> {
    /// The white space the line of `at` begins with.
    fn margin(&self, at: usize) -> &str {
        let from = self.t[..at].rfind('\n').map_or(0, |n| n + 1);
        let l = &self.t[from..];
        &l[..l.len() - l.trim_start_matches([' ', '\t']).len()]
    }

    fn pretty(&self, v: &Value, margin: &str) -> String {
        let mut out = vec![];
        let mut ser = serde_json::Serializer::with_formatter(&mut out, serde_json::ser::PrettyFormatter::with_indent(self.step.as_bytes()));
        let _ = v.serialize(&mut ser);
        String::from_utf8_lossy(&out).replace('\n', &format!("{}{margin}", self.line_end))
    }

    fn change(&mut self, n: &Node, new: &Value) {
        let old: Value = serde_json::from_str(&self.t[n.start..n.end]).unwrap_or_default();
        if old == *new {
            return;
        }
        // Which of the parts stay, each with what it becomes, and what comes after which.
        let mut stay: Vec<Option<&Value>> = vec![];
        let mut add: Vec<(usize, Option<&str>, &Value)> = vec![];
        let parts = match (&n.parts, new) {
            (Parts::Some(p), Value::Object(m)) if old.is_object() => {
                let has = |k: &str| p.iter().any(|x| x.1.as_deref() == Some(k));
                stay.extend(p.iter().map(|x| m.get(x.1.as_deref()?)));
                add.extend(m.iter().filter(|(k, _)| !has(k)).map(|(k, v)| (p.len(), Some(k.as_str()), v)));
                p
            }
            (Parts::Some(p), Value::Array(a)) if old.is_array() => {
                let was = old.as_array().expect("just looked");
                let same = was.iter().zip(a).take_while(|(x, y)| x == y).count();
                let left = was.len().min(a.len()) - same;
                let last = was.iter().rev().zip(a.iter().rev()).take(left).take_while(|(x, y)| x == y).count();
                let (o, w) = (was.len() - last, a.len() - last);
                stay.extend((0..o).map(|i| if i < w { a.get(i) } else { None }));
                stay.extend(a[w..].iter().map(Some));
                add.extend((o..w).map(|i| (o, None, &a[i])));
                p
            }
            _ => {
                let text = self.pretty(new, self.margin(n.start));
                return self.edits.push((n.start, n.end, text));
            }
        };
        if stay.iter().all(Option::is_none) {
            let text = self.pretty(new, self.margin(n.start));
            return self.edits.push((n.start, n.end, text));
        }
        for (i, (part, to)) in parts.iter().zip(&stay).enumerate() {
            match to {
                Some(v) => self.change(&part.2, v),
                // With the comma before it, or the one after if it was the first.
                None if stay[..i].iter().any(Option::is_some) => self.edits.push((parts[i - 1].2.end, part.2.end, String::new())),
                None => self.edits.push((part.0, parts[i + 1].0, String::new())),
            }
        }
        let gap = &self.t[n.start + 1..parts[0].0];
        for (after, key, v) in add {
            let at = if after == 0 { parts[0].0 } else { parts[after - 1].2.end };
            let (sep, margin) = match gap.rfind('\n') {
                Some(l) => (format!("{}{}", self.line_end, &gap[l + 1..]), gap[l + 1..].to_string()),
                None => (" ".into(), self.margin(n.start).to_string()),
            };
            let key = key.map(|k| format!("{}: ", Value::from(k))).unwrap_or_default();
            let item = format!("{key}{}", self.pretty(v, &margin));
            self.edits.push((at, at, if after == 0 { format!("{item},{sep}") } else { format!(",{sep}{item}") }));
        }
    }
}

/// `text`, which holds an object, so changed that it holds `new`.
pub fn rewrite(text: &str, new: &Map<String, Value>) -> String {
    let step = text.lines().find(|l| l.starts_with([' ', '\t']) && !l.trim().is_empty());
    let step = step.map_or("  ".into(), |l| l[..l.len() - l.trim_start().len()].to_string());
    let line_end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut t = Text { t: text, step, line_end, edits: vec![] };
    let new = Value::Object(new.clone());
    if text.trim().is_empty() {
        return t.pretty(&new, "") + "\n";
    }
    let n = node(text, 0);
    t.change(&n, &new);
    // Where one is put in and another taken out, the later one goes first.
    let mut edits: Vec<_> = t.edits.into_iter().enumerate().collect();
    edits.sort_by_key(|(i, e)| (e.0, e.1, *i));
    let mut out = text.to_string();
    for (_, (a, b, s)) in edits.into_iter().rev() {
        out.replace_range(a..b, &s);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn to(text: &str, new: Value) -> String {
        let out = rewrite(text, new.as_object().unwrap());
        assert_eq!(serde_json::from_str::<Value>(&out).unwrap(), new, "{out}");
        out
    }

    #[test]
    fn only_what_changes_is_written_again() {
        let odd = "{\n   \"a\" : [1,2, 3],\n\n   \"b\":{\"c\":true, \"d\": \"x\\\"},\"}\n}";
        let more = to(odd, json!({"a": [1, 2, 3, {"e": []}], "b": {"c": true, "d": "x\"},", "f": 1}, "g": {"h": 1}}));
        assert!(more.starts_with("{\n   \"a\" : [1,2, 3, {"), "{more}");
        assert_eq!(to(&more, json!({"a": [1, 2, 3], "b": {"c": true, "d": "x\"},"}})), odd);
        assert_eq!(to("{\"a\":1,\"b\":[1,2,3]}", json!({"b": [1, 3]})), "{\"b\":[1,3]}");
        assert_eq!(to("{\"b\":[1,2,3]}", json!({"b": [3]})), "{\"b\":[3]}");
        assert_eq!(to("{\"b\":[1,2]}", json!({"b": []})), "{\"b\":[]}");
        assert_eq!(to("{\"b\":[1,2]}", json!({"b": [7, 1, 2]})), "{\"b\":[7, 1,2]}");
        assert_eq!(to("{\"b\":[1,2]}", json!({"b": [9, 8, 7]})), "{\"b\":[9,8, 7]}");
        assert_eq!(
            to("{\r\n\t\"b\": 1\r\n}\r\n", json!({"b": 1, "c": {"d": 1}})),
            "{\r\n\t\"b\": 1,\r\n\t\"c\": {\r\n\t\t\"d\": 1\r\n\t}\r\n}\r\n"
        );
        assert_eq!(to("", json!({"b": 1})), "{\n  \"b\": 1\n}\n");
    }
}
