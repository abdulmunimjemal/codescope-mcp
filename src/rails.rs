//! Rails: what `config/routes.rb` says, read the way Rails runs it.
//!
//! A scope holds what stands before an address, the module of the controllers and the resource it
//! is in. Ruby code around it (`if`, `each`) is passed through: every branch counts.

use crate::graph::Graph;
use crate::link::Gid;
use crate::project::Project;
use crate::routes::Route;
use rustc_hash::FxHashMap;
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Word(String),
    /// `only:`
    Key(String),
    /// A text or a symbol, which mean the same here.
    Text(String),
    /// `%w[a b]`
    Many(Vec<String>),
    Mark(char),
    /// `=>`
    To,
    /// `->`
    Lambda,
    End,
}

struct T {
    k: Tok,
    line: u32,
}

fn tokens(t: &str) -> Vec<T> {
    let c: Vec<char> = t.chars().collect();
    let (mut out, mut i, mut line): (Vec<T>, usize, u32) = (vec![], 0, 1);
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    while i < c.len() {
        let (x, from) = (c[i], line);
        let put = |out: &mut Vec<T>, k: Tok| out.push(T { k, line: from });
        if x == '\n' {
            put(&mut out, Tok::End);
            line += 1;
            i += 1;
            if t.contains("=begin") && c[i..].starts_with(&['=', 'b', 'e', 'g', 'i', 'n']) {
                while i < c.len() && !c[i..].starts_with(&['=', 'e', 'n', 'd']) {
                    line += u32::from(c[i] == '\n');
                    i += 1;
                }
                i += 4;
            }
        } else if x == '\\' && at(i + 1) == '\n' {
            line += 1;
            i += 2;
        } else if x == '#' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
        } else if x.is_whitespace() {
            i += 1;
        } else if matches!(x, '"' | '\'') || x == ':' && matches!(at(i + 1), '"' | '\'') {
            let q = if x == ':' { at(i + 1) } else { x };
            i += if x == ':' { 2 } else { 1 };
            let mut s = String::new();
            while i < c.len() && c[i] != q {
                if q == '"' && c[i] == '#' && at(i + 1) == '{' {
                    let mut deep = 0;
                    while i < c.len() {
                        deep += i32::from(c[i] == '{') - i32::from(c[i] == '}');
                        line += u32::from(c[i] == '\n');
                        i += 1;
                        if deep == 0 && c[i - 1] == '}' {
                            break;
                        }
                    }
                    s.push_str(":_");
                    continue;
                }
                i += usize::from(c[i] == '\\' && i + 1 < c.len());
                line += u32::from(c[i] == '\n');
                s.push(c[i]);
                i += 1;
            }
            i += 1;
            let key = x != ':' && at(i) == ':' && at(i + 1) != ':';
            i += usize::from(key);
            put(&mut out, if key { Tok::Key(s) } else { Tok::Text(s) });
        } else if x == '%' && matches!(at(i + 1), 'w' | 'i' | 'W' | 'I') && !is_word(at(i + 2)) {
            let shut = match at(i + 2) {
                '[' => ']',
                '(' => ')',
                '{' => '}',
                '<' => '>',
                o => o,
            };
            i += 3;
            let mut s = String::new();
            while i < c.len() && c[i] != shut {
                line += u32::from(c[i] == '\n');
                s.push(c[i]);
                i += 1;
            }
            i += 1;
            put(&mut out, Tok::Many(s.split_whitespace().map(str::to_string).collect()));
        } else if x == '%' && at(i + 1) == 'r' && !is_word(at(i + 2)) {
            let (open, mut deep) = (at(i + 2), 1);
            let shut = match open {
                '{' => '}',
                '[' => ']',
                '(' => ')',
                o => o,
            };
            i += 3;
            while i < c.len() && deep > 0 {
                i += usize::from(c[i] == '\\');
                let y = at(i);
                deep += if y == shut { -1 } else { i32::from(y == open) };
                line += u32::from(y == '\n');
                i += 1;
            }
            put(&mut out, Tok::Mark('/'));
        } else if is_word(x) || x == '@' || x == ':' && is_word(at(i + 1)) && at(i.wrapping_sub(1)) != ':' {
            let symbol = x == ':';
            i += usize::from(symbol);
            let s = i;
            i += 1;
            while is_word(at(i)) {
                i += 1;
            }
            if matches!(at(i), '?' | '!') && at(i + 1) != '=' {
                i += 1;
            }
            let w: String = c[s..i].iter().collect();
            let key = !symbol && at(i) == ':' && at(i + 1) != ':';
            i += usize::from(key);
            put(
                &mut out,
                if symbol {
                    Tok::Text(w)
                } else if key {
                    Tok::Key(w)
                } else {
                    Tok::Word(w)
                },
            );
        } else if x == '=' && at(i + 1) == '>' {
            put(&mut out, Tok::To);
            i += 2;
        } else if x == '-' && at(i + 1) == '>' {
            put(&mut out, Tok::Lambda);
            i += 2;
        } else if x == '/' && !matches!(out.last().map(|t| &t.k), Some(Tok::Word(_) | Tok::Text(_) | Tok::Mark(')' | ']'))) {
            i += 1;
            let mut set = false;
            while i < c.len() && (c[i] != '/' || set) && c[i] != '\n' {
                set = c[i] == '[' || set && c[i] != ']';
                i += 1 + usize::from(c[i] == '\\');
            }
            i += 1;
            out.push(T { k: Tok::Mark('/'), line: from });
        } else {
            put(&mut out, Tok::Mark(x));
            i += 1;
        }
    }
    out.push(T { k: Tok::End, line });
    out
}

/// One line of it, and what is written in its block.
#[derive(Debug, Default)]
struct Step {
    head: String,
    line: u32,
    args: Vec<Vec<Tok>>,
    given: Vec<(String, Vec<Tok>)>,
    block: Option<Rc<Vec<Step>>>,
}

fn texts(v: &[Tok]) -> Vec<String> {
    v.iter()
        .flat_map(|t| match t {
            Tok::Text(s) => vec![s.clone()],
            Tok::Many(m) => m.clone(),
            _ => vec![],
        })
        .collect()
}

impl Step {
    fn given(&self, w: &str) -> Option<&[Tok]> {
        self.given.iter().find(|g| g.0 == w).map(|g| &g.1[..])
    }

    fn text(&self, w: &str) -> Option<String> {
        let v = self.given(w)?;
        // `only: index`, `to: redirect("/x")` are no texts.
        matches!(v.first(), Some(Tok::Text(_))).then(|| texts(v).swap_remove(0))
    }
}

/// Words that take a block which says more of addresses.
const HOLDS: [&str; 22] = [
    "namespace",
    "scope",
    "resources",
    "resource",
    "member",
    "collection",
    "constraints",
    "controller",
    "defaults",
    "concern",
    "authenticate",
    "authenticated",
    "unauthenticated",
    "with_options",
    "shallow",
    "new",
    "nested",
    "draw",
    "append",
    "prepend",
    "devise_scope",
    "as",
];

fn steps(t: &[T], i: &mut usize, until: char) -> Vec<Step> {
    let mut out = vec![];
    while *i < t.len() {
        let line = t[*i].line;
        match &t[*i].k {
            Tok::End | Tok::Mark(';') => *i += 1,
            Tok::Mark('}') if until == '}' => {
                *i += 1;
                return out;
            }
            Tok::Word(w) if w == "end" => {
                *i += 1;
                if until == 'e' {
                    return out;
                }
            }
            Tok::Word(w) if matches!(w.as_str(), "else" | "begin" | "ensure") => {
                let nested = w == "begin";
                *i += 1;
                if nested {
                    out.extend(steps(t, i, 'e'));
                }
            }
            Tok::Word(w) if matches!(w.as_str(), "elsif" | "when" | "rescue" | "in") => {
                while *i < t.len() && t[*i].k != Tok::End && t[*i].k != Tok::Word("then".into()) {
                    *i += 1;
                }
                *i += 1;
            }
            Tok::Word(w) if matches!(w.as_str(), "if" | "unless" | "case" | "while" | "until" | "for" | "def" | "class" | "module") => {
                while *i < t.len() && t[*i].k != Tok::End && t[*i].k != Tok::Word("then".into()) {
                    *i += 1;
                }
                let body = steps(t, i, 'e');
                if w != "def" {
                    out.extend(body);
                }
            }
            _ => {
                let was = *i;
                out.push(step(t, i, line));
                *i += usize::from(*i == was);
            }
        }
    }
    out
}

fn step(t: &[T], i: &mut usize, line: u32) -> Step {
    let mut s = Step { line, ..Default::default() };
    // `Rails.application.routes.draw`, `api.resources`: the last word before what it is given.
    while let Tok::Word(w) = &t[*i].k {
        s.head = w.clone();
        *i += 1;
        let more = match t[*i].k {
            Tok::Mark('.') => 1,
            Tok::Mark(':') if t.get(*i + 1).is_some_and(|x| x.k == Tok::Mark(':')) => 2,
            _ => 0,
        };
        // `x = if a`
        if t[*i].k == Tok::Mark('=') {
            s.head.clear();
            *i += 1;
            let holds = ["if", "unless", "case", "begin"].iter().any(|k| t[*i].k == Tok::Word((*k).into()));
            if holds {
                return s;
            }
            break;
        }
        if more == 0 {
            break;
        }
        *i += more;
    }
    let holds = HOLDS.contains(&s.head.as_str());
    let (mut deep, mut now, mut all): (usize, Vec<Tok>, Vec<Vec<Tok>>) = (0, vec![], vec![]);
    let whole = t[*i].k == Tok::Mark('(');
    *i += usize::from(whole);
    let mut inside = whole;
    let mut off = false;
    while *i < t.len() {
        let k = &t[*i].k;
        let before = i.checked_sub(1).map(|x| &t[x].k);
        match k {
            Tok::End if deep == 0 && !inside => {
                // A line that ends in a comma goes on, and so does one before `.x`.
                let next = t[*i..].iter().find(|x| x.k != Tok::End).map(|x| &x.k);
                if !matches!(before, Some(Tok::Mark(',' | '|' | '&' | '+') | Tok::To | Tok::Key(_))) && next != Some(&Tok::Mark('.')) {
                    break;
                }
            }
            Tok::End => {}
            Tok::Mark(';') if deep == 0 => break,
            Tok::Word(w) if deep == 0 && !inside && matches!(w.as_str(), "if" | "unless") => off = true,
            Tok::Word(w) if deep == 0 && !inside && w == "do" => {
                *i += 1;
                passed(t, i);
                let b = steps(t, i, 'e');
                // `constraints: lambda do .. end do`
                s.block = Some(Rc::new(b));
                continue;
            }
            Tok::Word(w) if w == "do" => {
                *i += 1;
                steps(t, i, 'e');
                continue;
            }
            Tok::Word(w) if w == "end" && deep == 0 && !inside => break,
            Tok::Mark('}') if deep == 0 => break,
            Tok::Mark('{')
                if deep == 0 && !inside && holds && !matches!(before, Some(Tok::Mark(',') | Tok::To | Tok::Key(_) | Tok::Lambda)) =>
            {
                let lambda = now.iter().any(|x| *x == Tok::Lambda || *x == Tok::Word("lambda".into()) || *x == Tok::Word("proc".into()));
                if lambda {
                    deep += 1;
                } else {
                    *i += 1;
                    passed(t, i);
                    s.block = Some(Rc::new(steps(t, i, '}')));
                    continue;
                }
            }
            Tok::Mark('(' | '[' | '{') => {
                deep += 1;
                if !off {
                    now.push(k.clone());
                }
            }
            Tok::Mark(')') if inside && deep == 0 => inside = false,
            Tok::Mark(')' | ']' | '}') => {
                deep = deep.saturating_sub(1);
                if !off {
                    now.push(k.clone());
                }
            }
            Tok::Mark(',') if deep == 0 => all.push(std::mem::take(&mut now)),
            _ if off => {}
            k => now.push(k.clone()),
        }
        *i += 1;
    }
    all.push(now);
    for mut a in all.into_iter().filter(|a| !a.is_empty()) {
        // `{ only: :index }` and `**{..}` in brackets of their own
        if a.len() > 2 && a[0] == Tok::Mark('{') && a.last() == Some(&Tok::Mark('}')) {
            a.pop();
            a.remove(0);
        }
        match (&a[0], a.get(1)) {
            (Tok::Key(k), _) => s.given.push((k.clone(), a[1..].to_vec())),
            // `:only => [..]`, `"x" => "c#a"`
            (Tok::Text(k), Some(Tok::To)) => s.given.push((format!("{}{k}", if all_options(k) { "" } else { "\u{1}" }), a[2..].to_vec())),
            (_, _) if a.iter().any(|x| *x == Tok::To) => {
                let n = a.iter().position(|x| *x == Tok::To).unwrap();
                let name = a[..n].iter().filter_map(|x| if let Tok::Word(w) = x { Some(w.as_str()) } else { None });
                s.given.push((format!("\u{2}{}", name.collect::<Vec<_>>().join("::")), a[n + 1..].to_vec()));
            }
            _ => s.args.push(a),
        }
    }
    s
}

fn all_options(k: &str) -> bool {
    matches!(
        k,
        "to" | "only"
            | "except"
            | "via"
            | "as"
            | "path"
            | "module"
            | "controller"
            | "action"
            | "on"
            | "param"
            | "at"
            | "shallow"
            | "constraints"
            | "defaults"
            | "format"
            | "controllers"
            | "concerns"
            | "path_names"
            | "shallow_path"
            | "namespace"
            | "anchor"
    )
}

/// Over `|a, b|` of a block.
fn passed(t: &[T], i: &mut usize) {
    if t[*i].k == Tok::Mark('|') {
        *i += 1;
        while *i < t.len() && t[*i].k != Tok::Mark('|') {
            *i += 1;
        }
        *i += 1;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
enum Level {
    #[default]
    Free,
    Resource,
    Member,
    Collection,
    Nested,
}

#[derive(Debug, Clone, Default)]
struct Resource {
    path: String,
    /// `:id`, or nothing for the one thing of `resource`.
    one: String,
    nested: String,
}

#[derive(Debug, Clone, Default)]
struct Scope {
    prefix: String,
    /// What stands before the outermost resource, for `shallow`.
    outer: String,
    module: String,
    controller: String,
    resource: Option<Resource>,
    level: Level,
    depth: u8,
    shallow: bool,
    only: Option<Vec<String>>,
    except: Vec<String>,
}

fn join(a: &str, b: &str) -> String {
    let b = plain(b);
    let b = b.trim_matches('/');
    if b.is_empty() { a.to_string() } else { format!("{a}/{b}") }
}

/// Without the parts that may be left out: `(.:format)`.
fn plain(p: &str) -> String {
    let mut deep = 0;
    p.chars()
        .filter(|c| {
            deep += i32::from(*c == '(');
            let keep = deep == 0;
            deep -= i32::from(*c == ')');
            keep
        })
        .collect()
}

fn under(module: &str, name: &str) -> String {
    match name.strip_prefix('/') {
        Some(n) => n.to_string(),
        None if module.is_empty() => name.to_string(),
        None => format!("{module}/{name}"),
    }
}

impl Scope {
    fn at(&self, level: Level) -> Scope {
        let r = self.resource.clone().unwrap_or_default();
        let base = match level {
            Level::Member if self.shallow && self.depth > 1 => &self.outer,
            Level::Nested if self.shallow && self.depth > 1 => &self.outer,
            _ => &self.prefix,
        };
        let add = match level {
            Level::Member => format!("{}{}", r.path, r.one),
            Level::Nested => format!("{}{}", r.path, r.nested),
            _ => r.path,
        };
        Scope { prefix: join(base, &add), level, ..self.clone() }
    }

    /// Where what is said without `member` or `collection` belongs.
    fn inner(&self) -> Scope {
        if self.level != Level::Resource {
            return self.clone();
        }
        let one = self.resource.as_ref().is_some_and(|r| r.nested.is_empty());
        self.at(if one { Level::Member } else { Level::Nested })
    }
}

struct Draw<'a> {
    file: u32,
    /// Files of `config/routes/`, by name.
    others: &'a FxHashMap<String, (u32, Rc<Vec<Step>>)>,
    drawn: Vec<u32>,
    concerns: FxHashMap<String, Rc<Vec<Step>>>,
    /// Address, verb, controller and action, file and line.
    out: Vec<Said>,
    mounts: Vec<(String, String)>,
    deep: u8,
}

struct Said {
    verb: String,
    path: String,
    to: Option<(String, String)>,
    file: u32,
    line: u32,
    /// Rails makes it whether or not somebody wrote an answer.
    form: bool,
}

const ALL: [&str; 7] = ["index", "create", "new", "edit", "show", "update", "destroy"];

fn plural(w: &str) -> String {
    let odd = [("person", "people"), ("status", "statuses"), ("child", "children"), ("datum", "data"), ("medium", "media")];
    if let Some((a, b)) = odd.iter().find(|(a, _)| w.ends_with(a)) {
        return format!("{}{b}", &w[..w.len() - a.len()]);
    }
    let same = ["series", "news", "media", "data", "information", "equipment"];
    if w.ends_with('s') && !w.ends_with("ss") && !w.ends_with("us") || same.iter().any(|x| w.ends_with(x)) {
        return w.to_string();
    }
    if let Some(r) = w.strip_suffix('y').filter(|r| !r.ends_with(['a', 'e', 'i', 'o', 'u'])) {
        return format!("{r}ies");
    }
    let es = ["s", "x", "z", "ch", "sh"].iter().any(|e| w.ends_with(e));
    format!("{w}{}", if es { "es" } else { "s" })
}

fn singular(w: &str) -> String {
    for (a, b) in [
        ("people", "person"),
        ("children", "child"),
        ("statuses", "status"),
        ("ies", "y"),
        ("sses", "ss"),
        ("xes", "x"),
        ("ches", "ch"),
        ("shes", "sh"),
    ] {
        if let Some(r) = w.strip_suffix(a) {
            return format!("{r}{b}");
        }
    }
    w.strip_suffix('s').filter(|r| !r.ends_with('s')).unwrap_or(w).to_string()
}

impl Draw<'_> {
    fn run(&mut self, steps: &[Step], at: &Scope) {
        if self.deep > 40 {
            return;
        }
        self.deep += 1;
        for s in steps {
            self.one(s, at);
        }
        self.deep -= 1;
    }

    fn block(&mut self, s: &Step, at: &Scope) {
        if let Some(b) = s.block.clone() {
            self.run(&b, at);
        }
        let named = s.given("concerns").map(texts).unwrap_or_default();
        named.iter().for_each(|c| self.concern(c, at));
    }

    fn concern(&mut self, name: &str, at: &Scope) {
        if let Some(b) = self.concerns.get(name).cloned() {
            self.run(&b, at);
        }
    }

    fn add(&mut self, s: &Step, verb: &str, path: &str, to: Option<(String, String)>, form: bool) {
        let path = plain(path);
        let path = if path.is_empty() { "/".into() } else { path };
        self.out.push(Said { verb: verb.into(), path, to, file: self.file, line: s.line, form });
    }

    fn one(&mut self, s: &Step, at: &Scope) {
        let args: Vec<String> = s.args.iter().flat_map(|a| texts(a)).collect();
        match s.head.as_str() {
            "namespace" => {
                let Some(n) = args.first() else { return self.block(s, at) };
                let mut to = at.inner();
                to.prefix = join(&to.prefix, &s.text("path").unwrap_or(n.clone()));
                let module = s.text("module").or(s.given("module").is_none().then(|| n.clone()));
                to.module = module.map_or(to.module.clone(), |m| under(&to.module, &m));
                to.outer = to.prefix.clone();
                (to.controller, to.resource, to.level, to.depth) = (String::new(), None, Level::Free, 0);
                self.block(s, &to);
            }
            "scope" => {
                let mut to = at.clone();
                let path = s.text("path").or((!args.is_empty()).then(|| args.join("/"))).unwrap_or_default();
                to.prefix = join(&to.prefix, &path);
                if to.level == Level::Free {
                    to.outer = to.prefix.clone();
                }
                if let Some(m) = s.text("module") {
                    to.module = under(&to.module, &m);
                }
                if let Some(c) = s.text("controller") {
                    to.controller = under(&to.module, &c);
                }
                to.shallow |= s.given("shallow").is_some_and(|v| v.first() == Some(&Tok::Word("true".into())));
                self.limits(s, &mut to);
                self.block(s, &to);
            }
            "controller" => {
                let c = args.first().map_or(at.controller.clone(), |c| under(&at.module, c));
                self.block(s, &Scope { controller: c, ..at.clone() });
            }
            "shallow" => self.block(s, &Scope { shallow: true, ..at.clone() }),
            "resources" | "resource" => args.iter().for_each(|n| self.resource(s, n, at)),
            "member" => self.block(s, &at.at(Level::Member)),
            "collection" => self.block(s, &at.at(Level::Collection)),
            "new" if at.resource.is_some() && s.block.is_some() => {
                let mut to = at.at(Level::Collection);
                to.prefix += "/new";
                self.block(s, &to);
            }
            "nested" => self.block(s, &at.at(Level::Nested)),
            "concern" => {
                if let (Some(n), Some(b)) = (args.first(), &s.block) {
                    self.concerns.insert(n.clone(), b.clone());
                }
            }
            "concerns" => args.iter().for_each(|c| self.concern(c, at)),
            "draw" if s.block.is_none() => {
                if let Some((f, b)) = args.first().and_then(|n| self.others.get(n)).cloned() {
                    self.drawn.push(f);
                    let was = std::mem::replace(&mut self.file, f);
                    self.run(&b, at);
                    self.file = was;
                }
            }
            "root" => {
                let to = s.text("to").or(args.first().cloned()).or(s
                    .given
                    .iter()
                    .find(|g| g.0.starts_with('\u{1}'))
                    .and_then(|g| texts(&g.1).pop()));
                let to = to.and_then(|t| t.split_once('#').map(|(c, a)| (under(&at.module, c), a.to_string())));
                self.add(s, "GET", &at.inner().prefix, to, false);
            }
            "mount" => {
                let path = s.text("at");
                let of = |t: &[Tok]| {
                    t.iter().filter_map(|x| if let Tok::Word(w) = x { Some(w.as_str()) } else { None }).collect::<Vec<_>>().join("::")
                };
                let by_arrow = s.given.iter().find_map(|g| Some((g.0.strip_prefix('\u{2}')?.to_string(), texts(&g.1).pop()?)));
                let hit = by_arrow.or(s.args.first().map(|a| (of(a), path.unwrap_or_default())));
                if let Some((n, p)) = hit {
                    self.mounts.push((n, join(&at.inner().prefix, &p)));
                }
            }
            "devise_for" => args.iter().for_each(|n| self.devise(s, n, at)),
            "get" | "post" | "put" | "patch" | "delete" | "match" | "options" | "head" => self.matched(s, &args, at),
            _ => self.block(s, at),
        }
    }

    fn limits(&self, s: &Step, to: &mut Scope) {
        if let Some(o) = s.given("only") {
            to.only = Some(texts(o));
            to.except.clear();
        } else if let Some(e) = s.given("except") {
            to.except = texts(e);
            to.only = None;
        }
    }

    fn resource(&mut self, s: &Step, n: &str, at: &Scope) {
        let many = s.head == "resources";
        let mut to = at.inner();
        let path = s.text("path").unwrap_or(n.to_string());
        let name = n.rsplit('/').next().unwrap_or(n);
        let param = s.text("param").unwrap_or("id".into());
        let (one, nested) = if many { (format!("/:{param}"), format!("/:{}_{param}", singular(name))) } else { Default::default() };
        if to.resource.is_none() {
            to.outer = to.prefix.clone();
        }
        if let Some(m) = s.text("module") {
            to.module = under(&to.module, &m);
        }
        to.resource = Some(Resource { path, one, nested });
        to.controller = under(&to.module, &s.text("controller").unwrap_or(if many { n.to_string() } else { plural(n) }));
        to.level = Level::Resource;
        to.depth += 1;
        to.shallow |= s.given("shallow").is_some_and(|v| v.first() == Some(&Tok::Word("true".into())));
        self.limits(s, &mut to);
        let has = |a: &str| to.only.as_ref().map_or(!to.except.iter().any(|e| e == a), |o| o.iter().any(|e| e == a));
        let (all, member) = (to.at(Level::Collection).prefix, to.at(Level::Member).prefix);
        let ctl = to.controller.clone();
        for a in ALL.iter().filter(|a| has(a) && (many || **a != "index")) {
            let (verb, path) = match *a {
                "index" => ("GET", all.clone()),
                "create" => ("POST", all.clone()),
                "new" => ("GET", format!("{all}/new")),
                "edit" => ("GET", format!("{member}/edit")),
                "show" => ("GET", member.clone()),
                "update" => ("PATCH|PUT", member.clone()),
                _ => ("DELETE", member.clone()),
            };
            self.add(s, verb, &path, Some((ctl.clone(), a.to_string())), matches!(*a, "new" | "edit"));
        }
        (to.only, to.except) = (None, vec![]);
        self.block(s, &to);
    }

    fn matched(&mut self, s: &Step, args: &[String], at: &Scope) {
        let on = s.text("on").unwrap_or_default();
        let to = match on.as_str() {
            "member" => at.at(Level::Member),
            "collection" => at.at(Level::Collection),
            _ => at.inner(),
        };
        let verb = if s.head == "match" {
            let v: Vec<String> = s.given("via").map(texts).unwrap_or_default().iter().map(|v| v.to_uppercase()).collect();
            if v.is_empty() || v.iter().any(|v| v == "ALL") { "ANY".to_string() } else { v.join("|") }
        } else {
            s.head.to_uppercase()
        };
        // `get "x" => "c#a"`
        let arrow = s.given.iter().filter_map(|g| Some((g.0.strip_prefix('\u{1}')?.to_string(), texts(&g.1).pop())));
        let all: Vec<(String, Option<String>)> = args.iter().map(|a| (a.clone(), None)).chain(arrow).collect();
        for (path, arrow) in all {
            let bare = matches!(to.level, Level::Member | Level::Collection) && ALL.contains(&path.as_str()) && path != "edit";
            let full = if bare { to.prefix.clone() } else { join(&to.prefix, &path) };
            let other = s.given("to").is_some() && s.text("to").is_none();
            let said = arrow.or(s.text("to"));
            let ctl = s.text("controller").map_or(to.controller.clone(), |c| under(&to.module, &c));
            let words = plain(&path);
            let words = words.trim_matches('/');
            let handler = match said {
                Some(t) => match t.split_once('#') {
                    Some((c, a)) => Some((if c.is_empty() { ctl } else { under(&to.module, c) }, a.to_string())),
                    None => Some((ctl, t)),
                },
                None if other || s.block.is_some() => None,
                None => match (s.text("action"), ctl.is_empty(), words.rsplit_once('/')) {
                    (Some(a), ..) => Some((ctl, a)),
                    (None, true, Some((c, a))) => Some((under(&to.module, c), a.replace('-', "_"))),
                    _ => Some((ctl, words.rsplit('/').next().unwrap_or("").replace('-', "_"))),
                },
            };
            let handler = handler.filter(|h| !h.0.is_empty() && !h.1.is_empty());
            self.add(s, &verb, &full, handler, false);
        }
    }

    /// What Devise adds for a kind of user.
    fn devise(&mut self, s: &Step, n: &str, at: &Scope) {
        let to = at.inner();
        let base = join(&to.prefix, &s.text("path").unwrap_or(n.to_string()));
        let (only, skip) = (s.given("only").map(texts), s.given("skip").map(texts).unwrap_or_default());
        let own = s.given("controllers").unwrap_or(&[]);
        let own = |k: &str| {
            let i = own.iter().position(|t| matches!(t, Tok::Key(x) | Tok::Text(x) if x == k))?;
            own[i + 1..].iter().find_map(|t| if let Tok::Text(c) = t { Some(c.clone()) } else { None })
        };
        for (kind, verb, path, action) in [
            ("sessions", "GET", "sign_in", "new"),
            ("sessions", "POST", "sign_in", "create"),
            ("sessions", "DELETE", "sign_out", "destroy"),
            ("passwords", "GET", "password/new", "new"),
            ("passwords", "GET", "password/edit", "edit"),
            ("passwords", "PATCH|PUT", "password", "update"),
            ("passwords", "POST", "password", "create"),
            ("registrations", "GET", "sign_up", "new"),
            ("registrations", "GET", "edit", "edit"),
            ("registrations", "GET", "cancel", "cancel"),
            ("registrations", "PATCH|PUT", "", "update"),
            ("registrations", "DELETE", "", "destroy"),
            ("registrations", "POST", "", "create"),
        ] {
            if only.as_ref().is_some_and(|o| !o.iter().any(|x| x == kind)) || skip.iter().any(|x| x == kind || x == "all") {
                continue;
            }
            // Which of them there are is up to the model: say those the project answers itself.
            if let Some(c) = own(kind) {
                self.add(s, verb, &join(&base, path), Some((under(&to.module, &c), action.into())), false);
            }
        }
    }
}

/// Is this one of the files Rails reads addresses from?
pub fn is_table(path: &str) -> bool {
    path.ends_with(".rb")
        && (path == "config/routes.rb"
            || path.ends_with("/config/routes.rb")
            || path.starts_with("config/routes/")
            || path.contains("/config/routes/"))
}

/// The routes of every `config/routes.rb`.
pub fn routes(p: &Project, g: &Graph, text: &dyn Fn(&str) -> String) -> Vec<Route> {
    let own = p.own();
    let tables: Vec<u32> = (0..own.len() as u32).filter(|f| is_table(&own[*f as usize].path) && !g.is_test(*f)).collect();
    if tables.is_empty() {
        return vec![];
    }
    // `admin/users` and the files that say what it does.
    let mut controllers: FxHashMap<&str, Vec<u32>> = FxHashMap::default();
    for (f, x) in own.iter().enumerate().filter(|(_, x)| x.path.ends_with("_controller.rb")) {
        if let Some((_, c)) = x.path.split_once("controllers/") {
            controllers.entry(c.trim_end_matches("_controller.rb")).or_default().push(f as u32);
        }
    }
    let root = |f: u32| own[f as usize].path.split_once("config/routes").map_or("", |x| x.0).to_string();
    let read: Vec<(u32, String, Rc<Vec<Step>>)> = tables
        .iter()
        .map(|f| {
            let t = text(&own[*f as usize].path);
            let s = steps(&tokens(&t), &mut 0, ' ');
            (*f, t, Rc::new(s))
        })
        .collect();
    let mut out: Vec<Said> = vec![];
    let mut mounts: Vec<(String, String)> = vec![];
    let mut drawn: Vec<u32> = vec![];
    let engine = |t: &str| -> Option<String> {
        let l = t.lines().find(|l| l.contains(".routes.draw") || l.contains(".add_routes"))?;
        let n = l.trim().split(".routes.draw").next()?.split(".add_routes").next()?;
        (n.ends_with("Engine")).then(|| n.to_string())
    };
    let mut todo: Vec<&(u32, String, Rc<Vec<Step>>)> = read.iter().collect();
    // The program first, then what it puts in place, then files nobody asked for.
    todo.sort_by_key(|(f, t, _)| (!own[*f as usize].path.ends_with("config/routes.rb"), engine(t).is_some(), *f));
    for (f, t, s) in todo {
        if drawn.contains(f) {
            continue;
        }
        let mine = root(*f);
        let others = read.iter().filter(|x| x.0 != *f && root(x.0) == mine).filter_map(|x| {
            let n = own[x.0 as usize].path.split_once("config/routes/")?.1.trim_end_matches(".rb");
            Some((n.to_string(), (x.0, x.2.clone())))
        });
        let others = others.collect();
        let prefix = engine(t).and_then(|n| {
            let two = |x: &str| x.trim_end_matches("::Engine").rsplit("::").next().unwrap_or("").to_string();
            mounts
                .iter()
                .find(|m| m.0 == n)
                .or_else(|| mounts.iter().find(|m| m.0.ends_with("Engine") && two(&m.0) == two(&n)))
                .map(|m| m.1.clone())
        });
        // `isolate_namespace` of an engine: its controllers are in a folder of its name.
        let module = engine(t).map_or(String::new(), |n| {
            let m = snake(n.trim_end_matches("::Engine"));
            if controllers.keys().any(|c| c.starts_with(&format!("{m}/"))) { m } else { String::new() }
        });
        let prefix = prefix.unwrap_or_default();
        let at = Scope { outer: prefix.clone(), prefix, module, ..Default::default() };
        let mut d = Draw { file: *f, others: &others, drawn: vec![], concerns: Default::default(), out: vec![], mounts: vec![], deep: 0 };
        d.run(s, &at);
        out.extend(d.out);
        mounts.extend(d.mounts);
        drawn.extend(d.drawn);
    }
    let handler = |c: &str, a: &str, from: u32| -> Option<(Gid, bool)> {
        let files = controllers.get(c)?;
        let mine = root(from);
        let mut files: Vec<u32> = files.clone();
        files.sort_by_key(|f| !own[*f as usize].path.starts_with(&format!("{mine}app/")));
        let find = |f: &u32| g.facts(*f).defs.iter().position(|d| &*d.name == a).map(|d| Gid { file: *f, def: d as u32 });
        if let Some(d) = files.iter().find_map(find) {
            return Some((d, true));
        }
        // What it is based on has it: the class is the nearest thing.
        let f = files[0];
        let class = g.facts(f).defs.iter().position(|d| d.name.ends_with("Controller"));
        class.map(|d| (Gid { file: f, def: d as u32 }, false))
    };
    out.into_iter()
        .filter_map(|r| {
            let to = r.to.as_ref().and_then(|(c, a)| handler(c, a, r.file));
            (!r.form || to.is_none_or(|t| t.1)).then(|| Route {
                verb: r.verb,
                path: r.path,
                file: r.file,
                line: r.line,
                by: to.map(|t| t.0),
                calls: vec![],
            })
        })
        .collect()
}

fn snake(n: &str) -> String {
    let mut out = String::new();
    for part in n.split("::") {
        if !out.is_empty() {
            out.push('/');
        }
        let c: Vec<char> = part.chars().collect();
        for (i, x) in c.iter().enumerate() {
            let begins = x.is_uppercase() && i > 0 && (c[i - 1].is_lowercase() || c.get(i + 1).is_some_and(|n| n.is_lowercase()));
            if begins {
                out.push('_');
            }
            out.extend(x.to_lowercase());
        }
    }
    out
}
