//! How a project runs single test files: by what the files import, and by what the
//! project's own settings say.

use crate::change::TestHit;
use crate::facts::Kind;
use crate::graph::Graph;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

/// The runner a test file names itself.
fn by_import(g: &Graph, f: u32) -> Option<&'static str> {
    let p = g.path(f);
    if p.contains(".cy.") {
        return Some("npx cypress run --spec");
    }
    g.facts(f).specs.iter().find_map(|s| {
        Some(match &**s {
            "vitest" => "npx vitest run",
            "@jest/globals" => "npx jest",
            "bun:test" => "bun test",
            "node:test" => "node --test",
            "@playwright/test" => "npx playwright test",
            "ava" => "npx ava",
            s if s.starts_with("@std/") || s.starts_with("jsr:@std/") || s.starts_with("https://deno.land/std") => "deno test",
            _ => return None,
        })
    })
}

/// The commands of a line of shell, each as words.
fn commands(script: &str) -> impl Iterator<Item = Vec<&str>> {
    script
        .split(['&', '|', ';'])
        .map(|c| c.split_whitespace().skip_while(|w| w.contains('=') || *w == "npx" || *w == "cross-env").collect())
}

/// Options that load something first, without which the tests do not start.
fn setup(words: &[&str]) -> String {
    let mut out = String::new();
    let mut it = words.iter();
    while let Some(w) = it.next() {
        let name = w.split('=').next().unwrap_or(w);
        if ["-r", "--require", "--import", "--loader", "--ui", "-u"].contains(&name) {
            out += &format!(" {w}");
            if let Some(v) = it.next().filter(|_| !w.contains('=')) {
                out += &format!(" {v}");
            }
        }
    }
    out
}

/// What the scripts of a `package.json` start `file` with.
fn by_package(dir: &Path, v: &Value, ts: bool, says: Option<&str>) -> Option<String> {
    let has = |n: &str| ["dependencies", "devDependencies"].iter().any(|k| v[*k].get(n).is_some());
    let scripts: Vec<&str> = v["scripts"].as_object().into_iter().flatten().filter_map(|(_, s)| s.as_str()).collect();
    let run = |n: &str| scripts.iter().flat_map(|s| commands(s)).find(|w| w.first() == Some(&n));
    let node = || {
        let flag = |w: &Vec<&str>| matches!(w.first(), Some(&("node" | "tsx"))) && w.contains(&"--test");
        match scripts.iter().flat_map(|s| commands(s)).find(flag) {
            Some(w) => Some(format!("{}{}{} --test", if w[0] == "tsx" { "npx " } else { "" }, w[0], setup(&w))),
            None if says.is_some() => Some(if ts && has("tsx") { "npx tsx --test" } else { "node --test" }.into()),
            None => None,
        }
    };
    let mocha =
        || (has("mocha") || run("mocha").is_some()).then(|| format!("npx mocha{}", run("mocha").map_or(String::new(), |w| setup(&w))));
    let file = |n: &str| ["ts", "js", "mts", "mjs", "cjs", "json"].iter().any(|e| dir.join(format!("{n}.{e}")).exists());
    match says {
        Some("node --test") => return node(),
        Some(s) => return Some(s.into()),
        None => {}
    }
    match () {
        _ if has("vitest") || file("vitest.config") || run("vitest").is_some() => Some("npx vitest run".into()),
        _ if has("react-scripts") => Some("npx react-scripts test --watchAll=false".into()),
        _ if has("jest") || file("jest.config") || run("jest").is_some() => Some("npx jest".into()),
        _ if has("mocha") || run("mocha").is_some() => mocha(),
        _ if has("ava") => Some("npx ava".into()),
        _ if scripts.iter().flat_map(|s| commands(s)).any(|w| w.starts_with(&["bun", "test"])) => Some("bun test".into()),
        _ => node(),
    }
}

/// One command for each package and runner.
pub fn javascript(g: &Graph, tests: &[&TestHit]) -> Vec<String> {
    let root = &g.p.root;
    let mut by: BTreeMap<(String, String), Vec<&str>> = BTreeMap::new();
    let mut order = vec![];
    for h in tests {
        let p = g.path(h.file);
        let says = by_import(g, h.file);
        let ts = [".ts", ".tsx", ".mts", ".cts"].iter().any(|e| p.ends_with(e));
        let mut nearest = None;
        let found = Path::new(p).ancestors().skip(1).find_map(|d| {
            let v = serde_json::from_slice::<Value>(&std::fs::read(root.join(d).join("package.json")).ok()?).ok()?;
            nearest = nearest.or(Some(d));
            // A runner the file names is started where its package is.
            Some((d, by_package(&root.join(d), &v, ts, says)?))
        });
        let (dir, run) = match (found, says) {
            (Some(x), _) => x,
            (None, Some(s)) => (nearest.unwrap_or(Path::new("")), s.to_string()),
            _ => continue,
        };
        let dir = crate::disk::slashed(dir).into_owned();
        let file = p.strip_prefix(dir.as_str()).unwrap_or(p).trim_start_matches('/');
        let key = (dir, run);
        if !order.contains(&key) {
            order.push(key.clone());
        }
        by.entry(key).or_default().push(file);
    }
    let line = |k: &(String, String)| {
        let cd = if k.0.is_empty() { String::new() } else { format!("cd {} && ", quoted(&k.0)) };
        let sep = if k.1.starts_with("npx cypress") { "," } else { " " };
        format!("{cd}{} {}", k.1, by[k].iter().map(|f| quoted(f)).collect::<Vec<_>>().join(sep))
    };
    order.iter().map(line).collect()
}

/// `app/[id]/page.test.ts` and `(shop)/a.test.ts` mean something to a shell.
fn quoted(p: &str) -> String {
    let plain = p.chars().all(|c| c.is_alphanumeric() || "/._-@+,:=".contains(c));
    if plain { p.into() } else { format!("'{}'", p.replace('\'', "'\\''")) }
}

/// Does this Python project use the runner of the standard library, and nothing hint at pytest?
pub fn is_unittest(g: &Graph, tests: &[&TestHit]) -> bool {
    let says = |n: &str| std::fs::read_to_string(g.p.root.join(n)).is_ok_and(|t| t.contains("pytest"));
    let imports = |f: u32, m: &str| g.facts(f).specs.iter().any(|s| **s == *m);
    let settings = ["pyproject.toml", "setup.cfg", "tox.ini", "pytest.ini", "setup.py", "noxfile.py", "Pipfile", "Makefile"];
    let listed = || {
        let all = std::fs::read_dir(&g.p.root).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
        all.filter(|n| n.contains("requirements") && n.ends_with(".txt")).any(|n| says(&n))
    };
    let own = || 0..g.p.own().len() as u32;
    let in_class = |f: u32| g.facts(f).defs.iter().filter(|d| d.kind == Kind::Test).all(|d| d.owner.is_some());
    tests.iter().all(|h| in_class(h.file))
        && own().any(|f| imports(f, "unittest"))
        && !settings.iter().any(|n| says(n))
        && !listed()
        && !own().any(|f| imports(f, "pytest") || g.path(f).ends_with("conftest.py"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_package_says_how_its_tests_start() {
        let none = Path::new("/nowhere");
        let of = |v: Value| by_package(none, &v, true, None);
        assert_eq!(of(json!({"devDependencies": {"vitest": "1"}})).unwrap(), "npx vitest run");
        assert_eq!(of(json!({"scripts": {"test": "NODE_ENV=test jest --coverage"}})).unwrap(), "npx jest");
        let mocha =
            json!({"devDependencies": {"mocha": "1"}, "scripts": {"test": "mocha --require test/support/env --reporter spec test/"}});
        assert_eq!(of(mocha).unwrap(), "npx mocha --require test/support/env");
        assert_eq!(
            of(json!({"scripts": {"test": "npm run lint && node --import tsx --test 'test/**/*.ts'"}})).unwrap(),
            "node --import tsx --test"
        );
        assert_eq!(of(json!({"scripts": {"test": "tsx --test src/*.test.ts"}})).unwrap(), "npx tsx --test");
        assert_eq!(of(json!({"scripts": {"test": "bun test"}})).unwrap(), "bun test");
        assert_eq!(of(json!({"scripts": {"test": "echo none"}})), None);
        assert_eq!(by_package(none, &json!({"devDependencies": {"tsx": "4"}}), true, Some("node --test")).unwrap(), "npx tsx --test");
        assert_eq!(quoted("app/[id]/a.test.ts"), "'app/[id]/a.test.ts'");
    }
}
