//! `find`: which definitions a question in plain words is about. It goes by the words in
//! names, comments and code, weighed by how rare they are; nothing is kept between runs.

use crate::facts::*;
use crate::graph::Graph;
use crate::link::Gid;
use rayon::prelude::*;
use rustc_hash::FxHashMap;

/// Words that say how something is asked, not what about.
const ASKING: &str = "a an and any are as at be been by can code codebase could did do does doing done each file files find for from \
function functions get gets give given had has have how i if in into is it its like located look make me method my of on or our out \
place please project show so some something tell than that the their them then there these they this those through to up us use used \
uses using via was we were what when where which who why will with work working works would you your";

/// `requests`, `requesting` and `requested` are one word.
fn stem(w: &str) -> String {
    let mut s = w.to_lowercase();
    if !s.is_ascii() {
        return s;
    }
    for (end, to) in [
        ("izations", "iz"),
        ("ization", "iz"),
        ("ations", ""),
        ("ation", ""),
        ("ators", ""),
        ("ator", ""),
        ("ating", ""),
        ("ated", ""),
        ("ates", ""),
        ("ate", ""),
        ("ions", ""),
        ("ion", ""),
        ("ings", ""),
        ("ing", ""),
        ("ies", "y"),
        ("ied", "y"),
        ("ers", ""),
        ("er", ""),
        ("ors", ""),
        ("or", ""),
        ("ed", ""),
        ("es", ""),
        ("s", ""),
        ("e", ""),
    ] {
        if s.len() >= end.len() + 3 && s.ends_with(end) && !(end == "s" && s.ends_with("ss")) {
            s.truncate(s.len() - end.len());
            s += to;
            break;
        }
    }
    // `mapping` -> `mapp` -> `map`
    let b = s.as_bytes();
    if b.len() > 3 && b[b.len() - 1] == b[b.len() - 2] && !matches!(b[b.len() - 1], b's' | b'l') {
        s.pop();
    }
    s
}

/// The words of `HTTPServerError2`, `snake_case` and plain text, each with where it starts.
fn words(text: &str) -> impl Iterator<Item = (usize, &str)> {
    let b = text.as_bytes();
    let mut at = 0;
    std::iter::from_fn(move || {
        let is = |c: u8| c.is_ascii_alphabetic() || c >= 0x80;
        while at < b.len() && !is(b[at]) {
            at += 1;
        }
        if at >= b.len() {
            return None;
        }
        let from = at;
        at += 1;
        while at < b.len() && is(b[at]) {
            let up = b[at].is_ascii_uppercase();
            let after_low = !b[at - 1].is_ascii_uppercase();
            let before_low = at + 1 < b.len() && b[at + 1].is_ascii_lowercase();
            if up && (after_low || before_low) {
                break;
            }
            at += 1;
        }
        Some((from, text.get(from..at).unwrap_or("")))
    })
}

/// How much each thing counts for. Set on questions from celery, click, flask, rich, scrapy and sqlalchemy.
#[derive(Clone, Copy)]
pub struct Weights {
    pub name: f32,
    /// In the name of its class, or in the path.
    pub around: f32,
    pub place: f32,
    pub above: f32,
    pub body: f32,
    /// How soon more of the same word adds nothing.
    pub enough: f32,
    pub met: f32,
    pub apt: f32,
    pub few: f32,
    pub used: f32,
    /// Length of a body, in bytes, that halves what a word in it says.
    pub long: f32,
    pub class: f32,
    pub value: f32,
    /// `req` where `request` was asked for.
    pub short: f32,
    /// `nullsordering` where `ordering` was asked for.
    pub inside: f32,
    /// `delete` where `remove` was asked for.
    pub like: f32,
}

pub const WEIGHTS: Weights = Weights {
    name: 5.0,
    around: 4.0,
    place: 0.5,
    above: 1.2,
    body: 0.6,
    enough: 2.5,
    met: 0.2,
    apt: 0.5,
    few: 0.4,
    used: 0.06,
    long: 720.0,
    class: 1.15,
    value: 0.5,
    short: 0.4,
    inside: 1.1,
    like: 5.0,
};

/// Words of names that stand for a word of a question, as `bench/search/learn.py` learned them.
const LIKE: &str = include_str!("words.txt");

/// By word of a name: which word asked for it stands for, and how surely.
fn alike(asked: &[String]) -> FxHashMap<&'static str, Vec<(usize, f32)>> {
    let mut out: FxHashMap<&str, Vec<(usize, f32)>> = FxHashMap::default();
    for l in LIKE.lines() {
        let mut parts = l.split(' ');
        let Some(i) = parts.next().and_then(|w| asked.iter().position(|a| a == w)) else { continue };
        for p in parts {
            if let Some((w, v)) = p.split_once(':') {
                if !asked.iter().any(|a| a == w) {
                    out.entry(w).or_default().push((i, v.parse::<f32>().unwrap_or(0.0).sqrt()));
                }
            }
        }
    }
    out
}

struct Hit {
    def: Gid,
    /// By word asked for: how often in the name, around it, in the comment above, in the body.
    of: Vec<[f32; 5]>,
}

/// The likeliest definitions, best first, with how many of the words each one has.
pub fn find(g: &Graph, question: &str, limit: usize, by: &Weights) -> (Vec<(Gid, usize)>, usize) {
    let mut asked: Vec<String> = vec![];
    let plain: Vec<&str> = words(question).map(|w| w.1).filter(|w| w.len() > 1).collect();
    let telling: Vec<&str> = plain.iter().copied().filter(|w| !ASKING.split(' ').any(|a| a.eq_ignore_ascii_case(w))).collect();
    for w in if telling.is_empty() { &plain } else { &telling } {
        let s = stem(w);
        if !asked.contains(&s) {
            asked.push(s);
        }
    }
    if asked.is_empty() {
        return (vec![], 0);
    }
    let on_tests = asked.iter().any(|w| w == "test");
    let files: Vec<u32> = (0..g.p.own().len() as u32).filter(|f| on_tests || !g.is_test(*f)).collect();
    let like = alike(&asked);
    let hits: Vec<Hit> = files.par_iter().flat_map_iter(|f| in_file(g, *f, &asked, &like, by)).collect();

    let all = files.iter().map(|f| g.facts(*f).defs.len()).sum::<usize>() as f32;
    // A word that is in few definitions says more.
    let rare: Vec<f32> = (0..asked.len())
        .map(|w| {
            let n = hits.iter().filter(|h| h.of[w][..4].iter().any(|x| *x > 0.0)).count() as f32;
            (1.0 + (all - n + 0.5).max(0.5) / (n + 0.5)).ln()
        })
        .collect();
    let total: f32 = rare.iter().sum();
    // `Flask wsgi`: a word that is a name as it stands means what has that name.
    let names: Vec<&str> = question.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$'))).filter(|w| w.len() > 1).collect();
    let exact = |d: &Def| match names.iter().find(|n| n.eq_ignore_ascii_case(&d.name)) {
        Some(n) if **n == *d.name && n.contains(|c: char| c.is_uppercase() || c == '_') => 2.0,
        Some(_) => 1.2,
        None => 1.0,
    };
    let mut scored: Vec<(f32, Gid, usize)> = hits
        .par_iter()
        .map(|h| {
            let (mut score, mut met, mut n) = (0.0, 0.0, 0);
            for (of, rare) in h.of.iter().zip(&rare) {
                let tf = by.name * of[0]
                    + by.around * of[1]
                    + by.above * of[2]
                    + by.body * of[3]
                    + if of[0] == 0.0 { by.like * of[4] } else { 0.0 };
                if tf > 0.0 {
                    score += rare * tf / (tf + by.enough);
                    // What only stands for the word is less sure.
                    met += if of[..4].iter().any(|x| *x > 0.0) { *rare } else { 0.0 };
                    n += 1;
                }
            }
            let d = g.def(h.def);
            // A name that says nothing but what was asked for.
            let own: Vec<String> = words(&d.name).map(|w| stem(w.1)).collect();
            let said = own.iter().filter(|w| asked.contains(w)).count();
            let apt = said as f32 / own.len().max(1) as f32;
            let kind = match d.kind {
                Kind::Class | Kind::Interface | Kind::Component => by.class,
                Kind::Function | Kind::Method => 1.0,
                Kind::Type | Kind::Enum | Kind::Namespace => 0.8,
                _ => by.value,
            };
            let side = |p: &str| {
                matches!(
                    p,
                    "bench" | "benches" | "benchmark" | "benchmarks" | "example" | "examples" | "docs" | "fixtures" | "demo" | "scripts"
                )
            };
            let apart = if g.path(h.def.file).split('/').any(side) { 0.6 } else { 1.0 };
            let used = (1.0 + g.uses(h.def).take(200).count() as f32).ln();
            let several = if said > 1 { by.apt * apt } else { by.few * by.apt * apt };
            (score * exact(d) * (1.0 - by.met + by.met * met / total) * (1.0 + several) * kind * apart * (1.0 + by.used * used), h.def, n)
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let mut out: Vec<(Gid, usize)> = vec![];
    // `Cart total` is `Cart.total`, if there is one.
    if (2..=3).contains(&names.len()) {
        out.extend(g.find(&names.join(".")).into_iter().take(3).map(|d| (d, asked.len())));
        scored.retain(|s| !out.iter().any(|o| o.0 == s.1));
    }
    // One name does not fill the list.
    let mut named: FxHashMap<&str, usize> = FxHashMap::default();
    for (_, d, n) in scored {
        let same = named.entry(&g.def(d).name).or_default();
        if *same < 4 {
            *same += 1;
            out.push((d, n));
            if out.len() == limit {
                break;
            }
        }
    }
    (out, asked.len())
}

fn in_file(g: &Graph, f: u32, asked: &[String], like: &FxHashMap<&str, Vec<(usize, f32)>>, by: &Weights) -> Vec<Hit> {
    let facts = g.facts(f);
    let path = g.path(f);
    let Ok(text) = std::fs::read_to_string(g.p.root.join(path.split('#').next().unwrap_or(path))) else { return vec![] };
    let mut stems: FxHashMap<String, Option<usize>> = FxHashMap::default();
    let mut which = |w: &str| -> Option<usize> {
        if let Some(i) = stems.get(w) {
            return *i;
        }
        let s = stem(w);
        let i = asked.iter().position(|a| *a == s);
        stems.insert(w.into(), i);
        i
    };
    // Members say which class they are in, and do not count once more for the class.
    let is_local =
        |d: &Def| d.owner.is_none() && d.parent.is_some_and(|p| !matches!(facts.defs[p as usize].kind, Kind::Class | Kind::Namespace));
    let mut defs: Vec<(u32, &Def)> = facts.defs.iter().enumerate().map(|(i, d)| (i as u32, d)).collect();
    defs.retain(|(_, d)| d.end > d.start && !is_local(d));
    defs.sort_by_key(|(_, d)| (d.start, std::cmp::Reverse(d.end)));
    if defs.is_empty() {
        return vec![];
    }
    let none = || vec![[0.0f32; 5]; asked.len()];
    let mut of: Vec<Vec<[f32; 5]>> = defs.iter().map(|_| none()).collect();
    let place: Vec<usize> = words(path).filter_map(|w| which(w.1)).collect();
    // Which definition stands around a place, and which one starts next.
    let (mut open, mut next): (Vec<usize>, usize) = (vec![], 0);
    let mut line_from = 0;
    let mut above: Vec<(usize, usize)> = vec![];
    for line in text.split_inclusive('\n') {
        let (from, to) = (line_from, line_from + line.len());
        line_from = to;
        let bare = line.trim_start();
        let comment = bare.starts_with("//") || bare.starts_with('*') || bare.starts_with("/*") || bare.starts_with('#');
        if bare.is_empty() {
            above.clear();
        }
        let mut started = false;
        for (at, w) in words(line) {
            let at = from + at;
            while next < defs.len() && (defs[next].1.start as usize) <= at {
                for (i, n) in above.drain(..) {
                    of[next][i][2] += n as f32;
                }
                open.push(next);
                next += 1;
                started = true;
            }
            while open.last().is_some_and(|d| defs[*d].1.end as usize <= at) {
                open.pop();
            }
            let Some(i) = which(w) else { continue };
            // A comment is about what comes after it, when something does.
            if comment && !started && next < defs.len() {
                above.push((i, 1));
            }
            if let Some(&d) = open.last() {
                of[d][i][3] += 1.0;
            }
        }
    }
    let mut out = vec![];
    for (k, (i, d)) in defs.iter().enumerate() {
        let mut of = std::mem::take(&mut of[k]);
        let long = 1.0 + (d.end - d.start) as f32 / by.long;
        of.iter_mut().for_each(|o| (o[2], o[3]) = (o[2].min(4.0) / 1.5, o[3] / long));
        // `req` and `config` in a name stand for `request` and `configuration`.
        let short = |w: &str| {
            let w = w.to_ascii_lowercase();
            let like = |a: &String| {
                w.len() > 2 && a.len() > w.len() && a.starts_with(&w) || a.len() > 3 && w.len() > a.len() + 2 && w.starts_with(&**a)
            };
            asked.iter().position(like)
        };
        let mut said = |name: &str, at: usize| {
            for (_, w) in words(name) {
                match which(w) {
                    Some(i) => of[i][at] = 1.0,
                    None => match short(w) {
                        Some(i) => of[i][at] = of[i][at].max(by.short),
                        // `nullsordering`
                        None if by.inside > 0.0 && w.len() > 5 => {
                            let w = w.to_ascii_lowercase();
                            for (i, a) in asked.iter().enumerate() {
                                if a.len() > 2 && (w.ends_with(&**a) || w.starts_with(&**a) || a.len() > 3 && w.contains(&**a)) {
                                    of[i][at] = of[i][at].max(by.inside);
                                }
                            }
                        }
                        None => {}
                    },
                }
            }
        };
        said(&d.name, 0);
        if let Some(o) = d.owner {
            said(&facts.defs[o as usize].name, 1);
        }
        if !like.is_empty() {
            for (_, w) in words(&d.name) {
                for (i, v) in like.get(&*stem(w)).into_iter().flatten() {
                    of[*i][4] = of[*i][4].max(*v);
                }
            }
        }
        place.iter().for_each(|i| of[*i][1] = of[*i][1].max(by.place));
        // A place alone is no answer.
        if of.iter().any(|o| o[0] + o[2] + o[3] + o[4] > 0.0) {
            out.push(Hit { def: Gid { file: f, def: *i }, of });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_stems() {
        let w = |s: &str| words(s).map(|w| w.1.to_string()).collect::<Vec<_>>();
        assert_eq!(w("HTTPServerError2 snake_case aB, x"), ["HTTP", "Server", "Error", "snake", "case", "a", "B", "x"]);
        for (a, b) in
            [("requests", "requesting"), ("mapping", "maps"), ("index", "indexing"), ("executor", "execute"), ("class", "classes")]
        {
            assert_eq!(stem(a), stem(b));
        }
    }
}
