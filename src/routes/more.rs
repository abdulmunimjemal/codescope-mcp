//! Ways to say an address that only some frameworks have.

use super::*;

/// The bracket that shuts each open one.
fn shuts(s: &Src) -> FxHashMap<usize, usize> {
    let (mut out, mut open) = (FxHashMap::default(), vec![]);
    for (i, t) in s.t.iter().enumerate() {
        match t.k {
            Tok::Mark(b'(' | b'[' | b'{') => open.push(i),
            Tok::Mark(b')' | b']' | b'}') => {
                if let Some(o) = open.pop() {
                    out.insert(o, i);
                }
            }
            _ => {}
        }
    }
    out
}

fn local(verb: &str, path: &str, recv: &str, pos: u32, by: Option<(u32, u32)>) -> Local {
    let (verb, path, recv) = (verb.to_string(), path.to_string(), recv.to_string());
    Local { verb, path, recv, pos, by, method: None, marks: false, put: None, resource: false, view: None, form: false, inline: false }
}

/// `NewGetRoute`, `addPostHandler`: a verb with words around it that say what it makes.
fn wrapped(w: &str) -> Option<&'static str> {
    let from = ["new", "New", "add", "Add", "register", "Register", "with", "With"];
    let to = ["Route", "Handler", "Endpoint", "HandlerFunc"];
    let a = from.iter().find_map(|f| w.strip_prefix(f)).unwrap_or(w);
    let b = to.iter().find_map(|t| a.strip_suffix(t))?;
    verb(b).filter(|v| *v != "ANY")
}

fn is_function(text: &str) -> bool {
    let t = text.trim_start();
    ["function", "async", "func(", "func (", "lambda", "fn(", "fn ("].iter().any(|x| t.starts_with(x))
        || text.contains("=>")
        || text.contains("->")
}

pub(super) fn read(path: &str, s: &Src, out: &mut Said) {
    let span = |(a, b): (usize, usize)| (s.t[a].s, s.t[b - 1].e);
    let text = |(a, b): (usize, usize)| &s.text[s.t[a].s as usize..s.t[b - 1].e as usize];
    let known: FxHashSet<u32> = out.routes.iter().map(|r| r.pos).collect();
    let new = |c: &Call| !known.contains(&s.pos(c));
    for c in s.calls.iter().filter(|c| !c.marks && c.args.len() > 1 && new(c)) {
        let (w, recv) = (s.last(c), s.recv(c));
        // `eu.route(router, "get", "/x", handler)`, `r.addRoute('GET', '/x', h)`, `on("GET", "/x", h)`
        let says = |i: usize| -> Option<Vec<&'static str>> {
            let (a, b) = c.args[i];
            let one = |x: usize| {
                s.quoted(x)
                    .or(s.word(x).filter(|w| w.len() > 2 && !w.contains(|c: char| c.is_ascii_lowercase()) || w.starts_with("Method")))
            };
            let one = |x: usize| one(x).and_then(|w| verb(w.trim_start_matches("Method")));
            if s.is(a, b'[') {
                let v: Vec<&'static str> = (a + 1..b - 1).filter_map(one).collect();
                return (!v.is_empty() && !text((a, b)).contains('/')).then_some(v);
            }
            (b - a < 4).then(|| one(b - 1).map(|v| vec![v])).flatten()
        };
        let lower = w.to_ascii_lowercase();
        let makes = ["route", "handle", "add", "endpoint", "register", "map", "method"].iter().any(|x| lower.contains(x)) || w == "on";
        let asking = ["request", "fetch", "test", "call", "send", "match"].iter().any(|x| lower.contains(x)) || asks(recv);
        if c.args.len() > 2 && makes && !asking {
            let hit = (0..c.args.len() - 1).find_map(|i| {
                let p = s.text_arg(c, i + 1).filter(|p| p.starts_with('/') && !p.contains(' '))?;
                Some((says(i)?, p, i + 2))
            });
            if let Some((v, p, h)) = hit.filter(|x| x.2 < c.args.len()) {
                // The last one, unless the function comes before what else is said.
                let fit = |a: &&(usize, usize)| is_function(text(**a));
                let h = c.args[h..].iter().rev().find(fit).unwrap_or(&c.args[c.args.len() - 1]);
                let first = c.args.first().filter(|a| a.1 == a.0 + 1).and_then(|a| s.word(a.0)).filter(|w| answers(w));
                if !s.is(h.0, b'{') {
                    out.routes.push(local(&v.join("|"), p, first.unwrap_or(recv), s.pos(c), Some(span(*h))));
                    continue;
                }
            }
        }
        if let (Some(v), Some(p)) = (wrapped(w), s.text_arg(c, 0).filter(|p| p.starts_with('/'))) {
            let h = c.args[1];
            if s.quoted(h.0).is_none() && !s.is(h.0, b'{') {
                out.routes.push(local(v, p, recv, s.pos(c), Some(span(h))));
            }
        }
    }
    match s.l {
        Lang::Js => js(s, out),
        Lang::Py => py(s, out),
        Lang::Java => java(path, s, out),
        Lang::Php => php(s, out),
        Lang::Cs if s.text.contains("FastEndpoints") => {
            for c in s.calls.iter().filter(|c| !c.marks && c.words.len() == 1 && c.on.is_none()) {
                if let (Some(v), Some(p)) = (verb(s.last(c)), s.text_arg(c, 0)) {
                    let mut r = local(v, &format!("/{}", p.trim_start_matches('/')), "", s.pos(c), None);
                    r.by = None;
                    out.routes.push(r);
                }
            }
        }
        Lang::Rust => {
            // poem: `#[oai(path = "/x", method = "get")]`
            for c in s.calls.iter().filter(|c| c.marks && matches!(s.last(c), "oai" | "endpoint")) {
                if let (Some(p), Some(v)) = (s.given(c, "path"), s.verbs(c, "method").first()) {
                    let mut r = local(v, p, "", s.pos(c), None);
                    r.marks = true;
                    out.routes.push(r);
                }
            }
        }
        _ => {}
    }
}

fn js(s: &Src, out: &mut Said) {
    let span = |(a, b): (usize, usize)| (s.t[a].s, s.t[b - 1].e);
    let text = |(a, b): (usize, usize)| &s.text[s.t[a].s as usize..s.t[b - 1].e as usize];
    for c in &s.calls {
        let (w, pos) = (s.last(c), s.pos(c));
        if c.marks {
            // tsoa and routing-controllers
            if matches!(w, "Route" | "JsonController") && !c.args.is_empty() {
                out.classes.push((pos, s.first_or(c).unwrap_or_default()));
            }
            continue;
        }
        // `app.openapi(createRoute({ method, path }), h)`, `app.openapi(list, h)`, `api({ method, path }, h)`
        let Some(last) = c.args.last().filter(|_| c.args.len() > 1) else { continue };
        let (a, b) = c.args[0];
        let told = if s.is(a, b'{') && is_function(text(*last)) {
            Some(c)
        } else if w == "openapi" {
            let made = |x: &&Call| s.last(x) == "createRoute";
            let inside = s.calls.iter().filter(made).find(|x| x.words[0] == a && x.close < b);
            inside.or_else(|| s.calls.iter().filter(made).find(|x| b == a + 1 && s.assigned(&s.calls, x) == s.word(a)))
        } else {
            None
        };
        if let Some(t) = told
            && let Some(p) = s.given(t, "path").filter(|p| p.starts_with('/'))
            && let Some(v) = s.verbs(t, "method").first()
            && !asks(s.recv(c))
        {
            let recv = if s.recv(c).is_empty() { c.on.map_or("", |o| root_of(s, o)) } else { s.recv(c) };
            let recv = if recv.is_empty() { s.assigned(&s.calls, c).unwrap_or("") } else { recv };
            out.routes.push(local(v, p, recv, pos, Some(span(*last))));
            continue;
        }
        // koa: `router.get("user", "/users/:id", h)`
        if let (Some(v), Some(n), Some(p)) = (verb(w), s.text_arg(c, 0), s.text_arg(c, 1))
            && c.args.len() > 2
            && !n.contains('/')
            && p.starts_with('/')
            && answers(s.recv(c))
        {
            out.routes.push(local(v, p, s.recv(c), pos, Some(span(*last))));
        }
    }
    // `server.route([{ method: "GET", path: "/x", handler }])`, and lists of such things.
    let shut = shuts(s);
    let mut open: Vec<usize> = vec![];
    for i in 0..s.t.len().saturating_sub(2) {
        match s.t[i].k {
            Tok::Mark(b'{' | b'(' | b'[') => open.push(i),
            Tok::Mark(b'}' | b')' | b']') => {
                open.pop();
            }
            _ => {}
        }
        let Some(v) = (s.s(i) == "method" && s.is(i + 1, b':')).then(|| s.quoted(i + 2).and_then(verb)).flatten() else { continue };
        let Some((o, e)) = open.last().filter(|o| s.is(**o, b'{')).and_then(|o| Some((*o, *shut.get(o)?))) else { continue };
        // Words of this thing itself, and where what they say begins.
        let (mut at, mut keys) = (o + 1, vec![]);
        while at < e {
            if s.is(at + 1, b':') && at > o && matches!(s.t[at - 1].k, Tok::Mark(b'{' | b',')) {
                keys.push((s.s(at), at + 2));
            } else if s.word(at).is_some()
                && matches!(s.t[at - 1].k, Tok::Mark(b'{' | b','))
                && matches!(s.t[at + 1].k, Tok::Mark(b',' | b'}' | b'('))
            {
                keys.push((s.s(at), at));
            }
            at = shut.get(&at).copied().unwrap_or(at) + 1;
        }
        let key = |names: &[&str]| keys.iter().find(|k| names.contains(&k.0)).map(|k| k.1);
        let p = key(&["path", "url", "route"]).and_then(|x| s.quoted(x)).filter(|p| p.starts_with('/'));
        let (pos, h) = (s.t[o].s, key(&["handler", "handle", "controller", "action"]));
        // `export const getUser = { method: "get", path: "/users/:id", responseSchema, .. }`: a contract.
        let contract = ["paramsSchema", "bodySchema", "querySchema", "responseSchema", "responses", "operationId", "summary"];
        let named = o > 2 && s.is(o - 1, b'=') && s.word(o - 2).is_some();
        if let (Some(p), None, true) = (p, h, named && keys.iter().any(|k| contract.contains(&k.0))) {
            let at = key(&["path", "url", "route"]).map_or(pos, |x| s.t[x].s);
            out.routes.push(local(v, p, "", at, Some((s.t[o - 2].s, s.t[o - 2].e))));
            continue;
        }
        let (Some(p), Some(h)) = (p, h) else { continue };
        let has = |r: &Local| r.path == p && r.pos <= pos && s.line(pos) - s.line(r.pos) < 3;
        if !out.routes.iter().any(has) {
            let mut end = h;
            while end < e && !s.is(end, b',') {
                end = shut.get(&end).copied().unwrap_or(end) + 1;
            }
            out.routes.push(local(v, p, "", pos, Some(span((h, end.max(h + 1))))));
        }
    }
}

fn py(s: &Src, out: &mut Said) {
    let span = |(a, b): (usize, usize)| (s.t[a].s, s.t[b - 1].e);
    let django = s.text.contains("urlpatterns");
    // Litestar: `path = "/users"` in a class
    if s.text.contains("litestar") {
        for i in 1..s.t.len().saturating_sub(2) {
            let own = s.word(i) == Some("path") && s.is(i + 1, b'=') && !s.is(i - 1, b',') && !s.is(i - 1, b'(') && !s.is(i - 1, b'.');
            if let Some(p) = s.quoted(i + 2).filter(|_| own) {
                out.bases.push((s.t[i].s, p.into()));
            }
        }
    }
    for c in &s.calls {
        let (w, recv, pos) = (s.last(c), s.recv(c), s.pos(c));
        let first = s.text_arg(c, 0);
        if c.marks {
            // Litestar and Bottle: `@get("/x")`
            let litestar = s.text.contains("litestar");
            let p = first.or((litestar && c.args.iter().all(|a| s.is(a.0 + 1, b'='))).then_some(""));
            if let (Some(v), Some(p), true) = (verb(w), p, c.words.len() == 1)
                && (litestar || s.text.contains("bottle"))
            {
                let p = p.trim_start_matches('/');
                let mut r = local(v, &if p.is_empty() { String::new() } else { format!("/{p}") }, "", pos, None);
                r.marks = true;
                out.routes.push(r);
            }
            continue;
        }
        // `rest_path("x/<id>", GET=one, DELETE=(gone, {..}))`
        if let Some(p) = first {
            for (a, b) in c.args.iter().skip(1) {
                let v = s.word(*a).filter(|w| w.len() > 2 && w.chars().all(|c| c.is_ascii_uppercase())).and_then(verb);
                if let Some(v) = v.filter(|_| s.is(a + 1, b'=') && b - a > 2) {
                    let p = if django { format!("/{}", p.trim_start_matches('/')) } else { p.to_string() };
                    // `(function, {"what": "else"})`: its first word.
                    let from = a + 2 + usize::from(s.is(a + 2, b'('));
                    let to = (from..*b).find(|x| s.is(*x, b',')).unwrap_or(*b);
                    out.routes.push(local(v, &p, if django { "urlpatterns" } else { recv }, pos, Some(span((from, to)))));
                }
            }
        }
        // django-ninja: `api.add_router("/events/", "events.api.router")`
        if w == "add_router" && c.args.len() > 1 {
            let (a, b) = c.args[1];
            let target = match s.quoted(a) {
                Some(m) => Onto::Module(m.rsplit_once('.').map_or(m, |x| x.0).to_string()),
                None => Onto::Said(span((a, b)).0, span((a, b)).1),
            };
            out.mounts.push(Mount { prefix: first.unwrap_or("").into(), recv: recv.into(), pos, target });
        }
        // Sanic: `app.blueprint(users, url_prefix="/users")`
        if w == "blueprint" && !c.args.is_empty() {
            let (a, b) = span(c.args[0]);
            out.mounts.push(Mount {
                prefix: s.given_or(c, "url_prefix").unwrap_or_default(),
                recv: recv.into(),
                pos,
                target: Onto::Said(a, b),
            });
        }
    }
    let falcon = s.text.contains("falcon");
    for r in &mut out.routes {
        let by = r.by.map_or("", |(a, b)| &s.text[a as usize..b as usize]);
        r.resource |= by.contains(".as_view(") && !django || falcon && by.ends_with(')');
    }
    // Tornado: `(r"/users/(\d+)", UserHandler)`
    if s.text.contains("tornado") {
        let shut = shuts(s);
        for (o, e) in shut.iter().filter(|(o, _)| s.is(**o, b'(') && (**o == 0 || s.word(**o - 1).is_none())) {
            let at = o + 1 + usize::from(s.word(o + 1).is_some_and(|w| w.len() < 3));
            if let Some(p) = s.quoted(at).filter(|p| p.starts_with('/'))
                && s.is(at + 1, b',')
                && s.word(at + 2).is_some()
            {
                let to = (at + 2..*e).find(|x| s.is(*x, b',')).unwrap_or(*e);
                let mut r = local("ANY", &plain(p), "", s.t[*o].s, Some(span((at + 2, to))));
                r.resource = true;
                out.routes.push(r);
            }
        }
    }
}

fn java(path: &str, s: &Src, out: &mut Said) {
    let span = |(a, b): (usize, usize)| (s.t[a].s, s.t[b - 1].e);
    let text = |(a, b): (usize, usize)| &s.text[s.t[a].s as usize..s.t[b - 1].e as usize];
    let fluent = s.text.contains("web.reactive.function") || s.text.contains("web.servlet.function") || s.text.contains("RouterFunction");
    let plain_ = ["io.javalin", "spark.", "io.vertx"].iter().any(|x| s.text.contains(x));
    for c in &s.calls {
        let (w, pos) = (s.last(c), s.pos(c));
        if c.marks {
            // Micronaut: `@Controller("/x")`, `@Get("/{id}")`
            if s.text.contains("io.micronaut") {
                let p = || s.given_or(c, "value").or(s.given_or(c, "uri")).or(s.first_or(c)).unwrap_or_default();
                if w == "Controller" {
                    out.classes.push((pos, p()));
                } else if let Some(v) = verb(w).filter(|_| w.contains(|c: char| c.is_ascii_lowercase()) && w != "Any") {
                    let mut r = local(v, &p(), "", pos, None);
                    r.marks = true;
                    out.routes.push(r);
                }
            }
            continue;
        }
        let first = c.args.first().and_then(|_| {
            s.text_arg(c, 0)
                .map(str::to_string)
                .filter(|_| c.args[0].1 == c.args[0].0 + 1)
                .or_else(|| s.constant(c.args[0].0, c.args[0].1).filter(|m| m.ends_with(&format!("-{}\u{1}", s.t[c.args[0].1 - 1].e))))
        });
        let held = |a: &(usize, usize)| {
            let t = text(*a);
            let head = t.split('(').next().unwrap_or("").trim();
            !["accept", "contentType", "queryParam", "headers", "all"].contains(&head.rsplit('.').next().unwrap_or(""))
        };
        if fluent
            && w.len() > 2
            && w.chars().all(|c| c.is_ascii_uppercase())
            && let Some(v) = verb(w)
        {
            // `.GET("/x", accept(JSON), this::list)`, and `.GET(this::list)` inside of a `nest`
            let refers = |a: &(usize, usize)| text(*a).contains("::") || text(*a).contains("->");
            let bare = c.args.first().is_some_and(refers);
            let args = &c.args[usize::from(!bare).min(c.args.len())..];
            if let Some(h) = args.iter().find(|a| held(a)) {
                let p = if bare { String::new() } else { first.clone().unwrap_or_default() };
                if bare || first.is_some() {
                    out.routes.push(local(v, &format!("/{}", p.trim_start_matches('/')), "", pos, Some(span(*h))));
                }
            } else if let Some(p) = &first {
                // `route(GET("/x"), handler::list)`, `GET("/x").and(accept(JSON))`
                let around = s.calls.iter().find(|x| {
                    matches!(s.last(x), "route" | "andRoute") && x.args.len() > 1 && x.args[0].0 <= c.words[0] && c.close < x.args[0].1
                });
                if let Some(x) = around {
                    out.routes.push(local(v, p, "", pos, Some(span(x.args[1]))));
                }
            }
        }
        if fluent && matches!(w, "nest" | "andNest" | "path") && c.args.len() > 1 {
            let inner = s.calls.iter().find(|x| s.last(x) == "path" && x.words[0] >= c.args[0].0 && x.close < c.args[0].1);
            let p = if w == "path" { first.clone() } else { inner.and_then(|x| s.first_or(x)) };
            if let (Some(p), Some(a)) = (p, c.args.last()) {
                let (a, b) = span(*a);
                for target in [Onto::Within(a, b), Onto::Said(a, b)] {
                    out.mounts.push(Mount { prefix: p.clone(), recv: String::new(), pos, target });
                }
            }
        }
        if plain_ {
            // Javalin and Spark: `app.get("/x", ctx -> ..)`, `path("/x", () -> { .. })`
            let p = first.as_ref().filter(|p| c.args.len() > 1 && p.starts_with(['/', '\u{1}']));
            let h = c.args.last().filter(|a| text(**a).contains("->") || text(**a).contains("::") || s.s(a.0) == "new");
            if let (Some(p), Some(h)) = (p, h) {
                if let Some(v) = verb(w).filter(|_| !asks(s.recv(c))) {
                    out.routes.push(local(v, p, "", pos, Some(span(*h))));
                } else if matches!(w, "path" | "mount" | "group") {
                    let (a, b) = span(*h);
                    for target in [Onto::Within(a, b), Onto::Said(a, b)] {
                        out.mounts.push(Mount { prefix: p.clone(), recv: String::new(), pos, target });
                    }
                }
            }
            // Vert.x: `router.get("/x").handler(this::list)`, `router.route(HttpMethod.GET, "/x")`
            if w == "handler"
                && let Some(o) = c.on.map(|o| &s.calls[first_of(s, o)])
                && let Some(h) = c.args.last()
                && !s.calls.iter().any(|x| x.on.is_some_and(|o| std::ptr::eq(&s.calls[o], c)) && s.last(x) == "handler")
            {
                let two = || Some((verb(s.s(o.args.first()?.1 - 1))?, s.text_arg(o, 1)?));
                let hit = verb(s.last(o)).and_then(|v| Some((v, s.text_arg(o, 0)?))).or_else(two);
                if let Some((v, p)) = hit.filter(|x| x.1.starts_with('/')) {
                    out.routes.push(local(v, p, s.recv(o), s.pos(o), Some(span(*h))));
                }
            }
        }
    }
    if !path.ends_with(".java") && (s.text.contains("io.ktor") || fluent) {
        ktor(s, out);
    }
}

/// Kotlin: `route("/x") { get("/{id}") { .. } }`, and `"/x".nest { GET("/{id}", h) }`
fn ktor(s: &Src, out: &mut Said) {
    let shut = shuts(s);
    for i in 0..s.t.len() {
        let Some(w) = s.word(i) else { continue };
        let on = i > 0 && s.is(i - 1, b'.');
        let (pos, mut at, mut p) = (s.t[i].s, i + 1, String::new());
        if on && w == "nest" && s.is(at, b'{') {
            let Some(t) = i.checked_sub(2).and_then(|x| s.quoted(x)) else { continue };
            let (a, b) = (s.t[at].s, s.t[shut.get(&at).copied().unwrap_or(at)].e);
            for target in [Onto::Within(a, b), Onto::Said(a, b)] {
                out.mounts.push(Mount { prefix: t.into(), recv: String::new(), pos: pos.saturating_sub(1), target });
            }
            continue;
        }
        if on || !(w == "route" || verb(w).is_some() && w.chars().all(|c| c.is_ascii_lowercase())) {
            continue;
        }
        if s.is(at, b'(') {
            let e = shut.get(&at).copied().unwrap_or(at);
            match (s.quoted(at + 1), s.constant(at + 1, e)) {
                (Some(t), _) => p = t.into(),
                (None, Some(m)) if e > at + 1 => p = m,
                _ => continue,
            }
            at = e + 1;
        } else if w == "route" {
            continue;
        }
        let Some(e) = shut.get(&at).copied().filter(|_| s.is(at, b'{')) else { continue };
        let (a, b) = (s.t[at].s, s.t[e].e);
        if w == "route" {
            for target in [Onto::Within(a, b), Onto::Said(a, b)] {
                out.mounts.push(Mount { prefix: p.clone(), recv: String::new(), pos, target });
            }
        } else if let Some(v) = verb(w) {
            out.routes.push(Local { inline: true, ..local(v, &p, "", pos, Some((a, b))) });
        }
    }
}

fn php(s: &Src, out: &mut Said) {
    let span = |(a, b): (usize, usize)| (s.t[a].s, s.t[b - 1].e);
    let text = |(a, b): (usize, usize)| &s.text[s.t[a].s as usize..s.t[b - 1].e as usize];
    // `$this->namespace . '/x'`, with what this file says it is.
    let sum = |(a, b): (usize, usize)| -> String {
        let mut o = String::new();
        for x in a..b {
            if let Some(t) = s.quoted(x) {
                o += t;
            } else if let Some(w) = s.word(x).filter(|w| *w != "$this" && !matches!(*w, "self" | "static")) {
                let w = w.trim_start_matches('$');
                let said = (0..s.t.len().saturating_sub(2))
                    .find(|i| s.s(*i).trim_start_matches('$') == w && s.is(i + 1, b'=') && s.quoted(i + 2).is_some());
                match said {
                    Some(i) => o += s.s(i + 2),
                    None => o += &format!("\u{1}{}-{}\u{1}", s.t[x].s, s.t[x].e),
                }
            }
        }
        o
    };
    for (ix, c) in s.calls.iter().enumerate() {
        let (w, recv, pos) = (s.last(c), s.recv(c), s.pos(c));
        // WordPress
        if w == "register_rest_route" && c.args.len() > 2 {
            let p = format!("/wp-json/{}/{}", sum(c.args[0]).trim_matches('/'), super::plain(&sum(c.args[1])).trim_start_matches('/'));
            let (a, b) = c.args[2];
            let keys: Vec<usize> = (a..b).filter(|x| s.quoted(*x) == Some("methods")).collect();
            for (n, k) in keys.iter().enumerate() {
                // Up to the next one, or from the one before: `callback` may stand first.
                let to = keys.get(n + 1).copied().unwrap_or(b);
                let said = (k + 1..to).take_while(|x| !(s.is(*x, b',') && s.quoted(x + 1).is_some_and(|q| verb(q).is_none())));
                let v: Vec<&str> = said
                    .filter_map(|x| s.quoted(x).or(s.word(x)))
                    .flat_map(|w| w.split([',', ' ', '|']).map(str::trim).collect::<Vec<_>>())
                    .filter_map(|w| match w {
                        "READABLE" => Some("GET"),
                        "CREATABLE" => Some("POST"),
                        "EDITABLE" => Some("POST|PUT|PATCH"),
                        "DELETABLE" => Some("DELETE"),
                        "ALLMETHODS" => Some("ANY"),
                        w => verb(w),
                    })
                    .collect();
                let from = if n == 0 { a } else { keys[n - 1] };
                let called = |x: &usize| s.quoted(*x) == Some("callback");
                let Some(h) = (*k..to).find(called).or_else(|| (from..*k).rev().find(called)) else { continue };
                // `array( $this, 'items' )`, `'items'`, `function () {..}`
                let e = (h + 3..b)
                    .find(|x| s.is(*x, b',') && s.quoted(x + 1).is_some_and(|_| s.is(x + 2, b'=')) || s.is(*x, b')') && !s.is(x + 1, b','))
                    .unwrap_or(b);
                let m = (h + 1..e).rev().find_map(|x| s.quoted(x)).map(str::to_string);
                let mut r = local(&v.join("|"), &p, "", pos, Some(span((h + 3.min(b - h - 1), e.max(h + 4).min(b)))));
                r.method = m;
                if !v.is_empty() {
                    out.routes.push(r);
                }
            }
            continue;
        }
        let laravel = s.s(c.words[0]) == "Route" || c.on.is_some_and(|o| s.s(s.calls[first_of(s, o)].words[0]) == "Route");
        if laravel {
            let rest = s.text_arg(c, 0).is_none();
            match w {
                "resources" | "apiResources" => {
                    for x in c.open..c.close {
                        if let Some(n) = s.quoted(x).filter(|_| s.is(x + 1, b'=') && s.is(x + 2, b'>')) {
                            let to = (x + 3..c.close).find(|y| s.is(*y, b',') || s.is(*y, b']')).unwrap_or(c.close);
                            crud(out, n, pos, span((x + 3, to)), w == "resources", &[], &[]);
                        }
                    }
                }
                // `Route::prefix('v1')->group(base_path('routes/v1.php'))`
                "group" if rest && !text(c.args[0]).contains("function") => {
                    let file = (c.args[0].0..c.args[0].1).rev().find_map(|x| s.quoted(x)).filter(|t| t.ends_with(".php"));
                    let was = out.mounts.iter().find(|m| m.pos == pos && matches!(m.target, Onto::Within(..))).map(|m| m.prefix.clone());
                    if let (Some(f), Some(prefix)) = (file, was) {
                        let target = Onto::Module(f.trim_start_matches(['/', '.']).to_string());
                        out.mounts.push(Mount { prefix, recv: "Route".into(), pos, target });
                    }
                }
                // `Route::controller(X::class)->group(function () { Route::get('/x', 'show'); })`
                "group" => {
                    let mut on = c.on;
                    while let Some(o) = on {
                        let x = &s.calls[o];
                        if let ("controller", Some(a)) = (s.last(x), x.args.first()) {
                            let (from, to) = span(c.args[0]);
                            for r in out.routes.iter_mut().filter(|r| (from..to).contains(&r.pos) && r.method.is_some()) {
                                let bare = r.by.is_some_and(|(a, b)| !s.text[a as usize..b as usize].contains(['@', ':', '[']));
                                r.by = if bare { Some(span(*a)) } else { r.by };
                            }
                        }
                        on = x.on;
                    }
                }
                _ => {}
            }
            continue;
        }
        // Slim: `$group->get('/x', X::class)`. CodeIgniter: `$routes->get('x', 'Users::show')`
        let Some(h) = c.args.last().filter(|_| c.args.len() > 1 && !recv.is_empty() && !asks(recv)) else { continue };
        let t = text(*h);
        let good = t.contains("::") || t.contains("function") || t.contains("fn") || t.starts_with('[') || t.contains(':');
        let own = ["Slim", "->group(", "FastRoute", "CodeIgniter", "RouteCollector"].iter().any(|x| s.text.contains(x));
        let p = s.text_arg(c, 0).filter(|p| p.starts_with('/') || p.is_empty() || matches!(recv, "routes" | "group" | "app" | "router"));
        let Some(p) = p.filter(|_| own && good) else { continue };
        let p = format!("/{}", super::plain(p).trim_start_matches('/'));
        if w == "group" {
            let (a, b) = span(*h);
            out.mounts.push(Mount { prefix: p, recv: recv.into(), pos, target: Onto::Within(a, b) });
        } else if let Some(v) = verb(w).filter(|_| !out.routes.iter().any(|r| r.pos == pos)) {
            let mut r = local(v, &p, recv, pos, Some(span(*h)));
            r.method = (h.0..h.1)
                .rev()
                .find_map(|x| s.quoted(x))
                .map(|m| m.rsplit([':', '@']).next().unwrap_or(m).split('/').next().unwrap_or("").to_string());
            out.routes.push(r);
        }
        let _ = ix;
    }
}

/// What Laravel makes of `resource('photos.comments', X::class)`.
pub(super) fn crud(out: &mut Said, name: &str, pos: u32, by: (u32, u32), forms: bool, only: &[&str], except: &[&str]) {
    let parts: Vec<&str> = name.trim_matches('/').split('.').collect();
    let mut all = String::new();
    for (i, x) in parts.iter().enumerate() {
        all += &format!("/{x}");
        if i + 1 < parts.len() {
            all += "/{id}";
        }
    }
    let one = format!("{all}/{{id}}");
    for (v, p, m) in [
        ("GET", all.clone(), "index"),
        ("POST", all.clone(), "store"),
        ("GET", format!("{all}/create"), "create"),
        ("GET", format!("{one}/edit"), "edit"),
        ("GET", one.clone(), "show"),
        ("PUT|PATCH", one.clone(), "update"),
        ("DELETE", one, "destroy"),
    ] {
        let form = matches!(m, "create" | "edit");
        if form && !forms || !only.is_empty() && !only.contains(&m) || except.contains(&m) {
            continue;
        }
        let mut r = local(v, &p, "Route", pos, Some(by));
        (r.method, r.form) = (Some(m.into()), form);
        out.routes.push(r);
    }
}
