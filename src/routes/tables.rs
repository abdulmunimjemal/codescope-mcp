//! Addresses in files of their own: gRPC gateways (`.proto`) and Nextcloud apps (`appinfo/routes.php`).

use super::{Gid, Route, join, verb};
use crate::facts::Kind;
use crate::graph::Graph;
use crate::project::Project;

/// Is the whole of this file about addresses?
pub(super) fn is_table(path: &str) -> bool {
    path.ends_with(".proto") || path.ends_with("appinfo/routes.php")
}

pub(super) fn routes(p: &Project, g: &Graph, text: &dyn Fn(&str) -> String) -> Vec<Route> {
    let mut out = vec![];
    let cloud = p.own().iter().any(|f| f.path.contains("appinfo/"));
    for (f, file) in p.own().iter().enumerate() {
        let (f, path) = (f as u32, file.path.as_str());
        if g.is_test(f) {
            continue;
        }
        if path.ends_with(".proto") {
            gateway(g, f, path, &text(path), &mut out);
        } else if cloud && path.ends_with("appinfo/routes.php") {
            cloud_table(p, g, f, path, &text(path), &mut out);
        } else if cloud && path.ends_with(".php") && path.contains("Controller") {
            let t = text(path);
            if t.contains("ApiRoute(") || t.contains("FrontpageRoute(") {
                cloud_marks(p, g, f, path, &t, &mut out);
            }
        }
    }
    out
}

#[derive(PartialEq, Clone, Copy, Debug)]
enum T<'a> {
    Word(&'a str),
    Text(&'a str),
    Mark(u8),
}

/// Words, texts and marks with the line they are on. Comments are left out.
fn tokens(t: &str) -> Vec<(T<'_>, u32)> {
    let (b, mut i, mut line, mut out) = (t.as_bytes(), 0, 1, vec![]);
    while i < b.len() {
        let c = b[i];
        let from = i;
        if c == b'\n' {
            line += 1;
            i += 1;
        } else if b[i..].starts_with(b"//") || c == b'#' && b.get(i + 1) != Some(&b'[') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if b[i..].starts_with(b"/*") {
            let end = t[i..].find("*/").map_or(b.len(), |e| i + e + 2);
            line += t[i..end].matches('\n').count() as u32;
            i = end;
        } else if c == b'"' || c == b'\'' {
            i += 1;
            while i < b.len() && b[i] != c {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            let end = i.min(b.len());
            if let Some(s) = t.get(from + 1..end) {
                out.push((T::Text(s), line));
                line += s.matches('\n').count() as u32;
            }
            i += 1;
        } else if c.is_ascii_alphanumeric() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push((T::Word(&t[from..i]), line));
        } else {
            if c.is_ascii_punctuation() {
                out.push((T::Mark(c), line));
            }
            i += 1;
        }
    }
    out
}

/// How many folders two paths have in common at their beginning.
fn near(a: &str, b: &str) -> usize {
    a.split('/').zip(b.split('/')).take_while(|(a, b)| a == b).count()
}

/// `rpc List(Query) returns (All) { option (google.api.http).get = "/v1/all"; }`
fn gateway(g: &Graph, f: u32, path: &str, text: &str, out: &mut Vec<Route>) {
    if !text.contains("google.api.http") {
        return;
    }
    let t = tokens(text);
    let word = |i: usize| match t.get(i) {
        Some((T::Word(w), _)) => *w,
        _ => "",
    };
    let (mut service, mut rpc, mut by) = ("", "", None);
    for i in 0..t.len() {
        if word(i) == "service" && t.get(i + 2).is_some_and(|x| x.0 == T::Mark(b'{')) {
            service = word(i + 1);
        } else if word(i) == "rpc" && !word(i + 1).is_empty() {
            rpc = word(i + 1);
            by = answers(g, path, service, rpc);
        } else if let (Some(v), false) = (verb(word(i)).filter(|v| *v != "ANY"), rpc.is_empty()) {
            // `.get = "/x"` and `get: "/x"`
            let said = matches!(t.get(i + 1), Some((T::Mark(b'=' | b':'), _)));
            if let (true, Some((T::Text(p), line))) = (said, t.get(i + 2))
                && p.starts_with('/')
            {
                out.push(Route { verb: v.into(), path: p.to_string(), file: f, line: *line, by, calls: vec![] });
            }
        }
    }
}

/// The method that does what an `rpc` says: the nearest one of that name which nobody generated.
fn answers(g: &Graph, path: &str, service: &str, rpc: &str) -> Option<Gid> {
    let small = format!("{}{}", rpc[..1].to_lowercase(), &rpc[1..]);
    let core = service.trim_end_matches("Service").trim_end_matches("API").to_lowercase();
    let mut all: Vec<(usize, bool, Gid)> = vec![];
    for d in [rpc, small.as_str()].iter().flat_map(|n| g.find(n)) {
        let at = g.path(d.file);
        let made = at.ends_with(".proto") || [".pb.", "_grpc", "_pb2", "generated", "mock", "/gen/"].iter().any(|x| at.contains(x));
        let title = g.title(d);
        let Some((owner, _)) = title.rsplit_once('.').filter(|_| !made && !g.is_test(d.file)) else { continue };
        let owner = owner.to_lowercase();
        if ["client", "proxy", "forwarder"].iter().any(|x| owner.contains(x)) {
            continue;
        }
        all.push((near(at, path), !core.is_empty() && (owner.contains(&core) || at.to_lowercase().contains(&core)), d));
    }
    all.sort_by_key(|x| std::cmp::Reverse((x.1, x.0, x.2)));
    all.dedup();
    match all[..] {
        [one] => Some(one.2),
        [a, b, ..] if (a.0, a.1) != (b.0, b.1) => Some(a.2),
        _ => None,
    }
}

/// The name of the app, and its folder.
fn app(path: &str) -> Option<(&str, &str)> {
    let root =
        path.split_once("appinfo/").or(path.split_once("lib/Controller/")).or(path.split_once("Controller/"))?.0.trim_end_matches('/');
    Some((root.rsplit('/').next().unwrap_or(""), root))
}

fn place(app: &str, ocs: bool, root: Option<&str>, url: &str) -> String {
    let own = if app == "core" || app.is_empty() { String::new() } else { format!("/apps/{app}") };
    let root = root.map_or(own, |r| r.trim_end_matches('/').to_string());
    let first = if ocs { "/ocs/v2.php" } else { "/index.php" };
    join(&format!("{first}{root}"), url)
}

fn cloud_table(p: &Project, g: &Graph, f: u32, path: &str, text: &str, out: &mut Vec<Route>) {
    let Some((app, root)) = app(path) else { return };
    let t = tokens(text);
    // `Share#showShare`, `page#do_echo`
    let by = |name: &str| -> Option<Gid> {
        let (class, method) = name.split_once('#')?;
        let camel = |s: &str| -> String {
            let mut parts = s.split('_');
            let first = parts.next().unwrap_or("").to_string();
            parts.fold(first, |o, x| o + &x[..x.len().min(1)].to_uppercase() + x.get(1..).unwrap_or(""))
        };
        let class = camel(&class.rsplit(['\\', '.']).next().unwrap_or(class).replace('-', "_"));
        let class = format!("{}{}Controller", class[..class.len().min(1)].to_uppercase(), class.get(1..).unwrap_or(""));
        let own = |d: &Gid| p.own().get(d.file as usize).is_some_and(|x| x.path.starts_with(root));
        g.find(&format!("{class}.{}", camel(method))).into_iter().find(own)
    };
    let text_at = |i: usize| match t.get(i) {
        Some((T::Text(s), _)) => Some(*s),
        _ => None,
    };
    let (mut ocs, mut resource, mut i) = (false, false, 0);
    while i < t.len() {
        let arrow = |i: usize| t.get(i + 1).is_some_and(|x| x.0 == T::Mark(b'=')) && t.get(i + 2).is_some_and(|x| x.0 == T::Mark(b'>'));
        if let Some(k) = text_at(i).filter(|_| arrow(i)) {
            match k {
                "routes" => (ocs, resource) = (false, false),
                "ocs" => (ocs, resource) = (true, false),
                "resources" => (ocs, resource) = (false, true),
                "ocs-resources" => (ocs, resource) = (true, true),
                _ => {}
            }
            if resource && let Some(url) = (i + 3..i + 9).find(|x| text_at(*x) == Some("url") && arrow(*x)).and_then(|x| text_at(x + 3)) {
                for (v, m, one) in [
                    ("GET", "index", false),
                    ("GET", "show", true),
                    ("POST", "create", false),
                    ("PUT", "update", true),
                    ("DELETE", "destroy", true),
                ] {
                    let url = if one { format!("{url}/{{id}}") } else { url.to_string() };
                    let path = place(app, ocs, None, &url);
                    out.push(Route { verb: v.into(), path, file: f, line: t[i].1, by: by(&format!("{k}#{m}")), calls: vec![] });
                }
            }
            if k == "name" && !resource {
                // The brackets this is in.
                let (mut from, mut deep) = (i, 0i32);
                while from > 0 && deep >= 0 {
                    from -= 1;
                    match t[from].0 {
                        T::Mark(b']' | b')') => deep += 1,
                        T::Mark(b'[' | b'(') => deep -= 1,
                        _ => {}
                    }
                }
                let (mut deep, mut e) = (0i32, i);
                while e < t.len() && deep >= 0 {
                    match t[e].0 {
                        T::Mark(b'[' | b'(') => deep += 1,
                        T::Mark(b']' | b')') => deep -= 1,
                        _ => {}
                    }
                    e += 1;
                }
                let said = |w: &str| (from..e).find(|x| text_at(*x) == Some(w) && arrow(*x)).and_then(|x| text_at(x + 3));
                if let (Some(name), Some(url)) = (text_at(i + 3), said("url")) {
                    let path = place(app, ocs, said("root"), url);
                    out.push(Route {
                        verb: said("verb").unwrap_or("GET").to_uppercase(),
                        path,
                        file: f,
                        line: t[i].1,
                        by: by(name),
                        calls: vec![],
                    });
                }
                i = e;
                continue;
            }
        }
        i += 1;
    }
}

/// `#[ApiRoute(verb: 'GET', url: '/api/v1/all')]` on a method.
fn cloud_marks(p: &Project, g: &Graph, f: u32, path: &str, text: &str, out: &mut Vec<Route>) {
    let Some((folder, _)) = app(path) else { return };
    let t = tokens(text);
    for i in 0..t.len() {
        let (T::Word(w), line) = t[i] else { continue };
        if !matches!(w, "ApiRoute" | "FrontpageRoute") || t.get(i + 1).is_none_or(|x| x.0 != T::Mark(b'(')) {
            continue;
        }
        let e = (i..t.len()).find(|x| t[*x].0 == T::Mark(b')')).unwrap_or(t.len());
        let said = |w: &str| {
            let at = (i..e).find(|x| t[*x].0 == T::Word(w) && t[x + 1].0 == T::Mark(b':'))?;
            match t.get(at + 2)?.0 {
                T::Text(s) => Some(s),
                _ => None,
            }
        };
        let Some(url) = said("url") else { continue };
        let defs = p.own()[f as usize].facts.defs.iter().enumerate();
        let on = defs.filter(|(_, d)| d.kind == Kind::Method && g.def(Gid { file: f, def: 0 }).line <= d.line && d.line >= line);
        let by = on.min_by_key(|(_, d)| d.line).map(|(d, _)| Gid { file: f, def: d as u32 });
        let path = place(folder, w == "ApiRoute", said("root"), url);
        out.push(Route { verb: said("verb").unwrap_or("GET").to_uppercase(), path, file: f, line, by, calls: vec![] });
    }
}
