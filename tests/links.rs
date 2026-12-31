//! What each reference means, on small projects. A fixture holds several files,
//! each after an `@@ path` line. A comment at the end of a line says what a name
//! on that line must mean:
//!
//! ```text
//! pic.save()        //> save=Img.save
//! save()            //> save=a.ts:save       (which file)
//! thing.save()      //> save=?               (could be anything called `save`)
//! [1].slice(1)      //> slice=-              (nothing in this project)
//! ```

use codescope::graph::{Graph, ref_name};
use codescope::{facts, project};
use std::path::{Path, PathBuf};

pub fn unpack(text: &str, dir: &Path) {
    for part in text.split("\n@@ ").map(|p| p.trim_start_matches("@@ ")) {
        let (path, body) = part.split_once('\n').unwrap_or((part, ""));
        let path = dir.join(path.trim());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
}

pub fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("codescope-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

/// Problems found in one fixture.
fn run(file: &Path) -> Vec<String> {
    let stem = file.file_stem().unwrap().to_string_lossy();
    let dir = scratch(&stem);
    unpack(&std::fs::read_to_string(file).unwrap(), &dir);
    let p = project::load(&dir, None);
    let g = Graph::new(&p);
    let mut bad = vec![];
    let mut checked = 0;
    for f in 0..p.own().len() as u32 {
        let text = std::fs::read_to_string(dir.join(g.path(f))).unwrap();
        for (i, line) in text.lines().enumerate() {
            let Some((_, wants)) = line.split_once("//> ").or_else(|| line.split_once("#> ")) else {
                continue;
            };
            for want in wants.split_whitespace() {
                checked += 1;
                let (n, to) = want.split_once('=').expect("name=target");
                let refs: Vec<u32> = (0..g.facts(f).refs.len() as u32)
                    .filter(|r| {
                        let rf = g.rf((f, *r));
                        rf.line as usize == i + 1 && ref_name(g.facts(f), rf) == Some(facts::name(n))
                    })
                    .collect();
                let mut got: Vec<String> = refs
                    .iter()
                    .flat_map(|r| g.targets(f, *r))
                    .map(|d| if to.contains(':') { format!("{}:{}", g.path(d.file), g.title(d)) } else { g.title(d) })
                    .collect();
                if refs.iter().any(|r| g.is_possible(f, *r)) {
                    got.push("?".into());
                }
                got.sort();
                got.dedup();
                let mut to: Vec<&str> = to.split(',').filter(|t| *t != "-").collect();
                to.sort();
                if got != to {
                    bad.push(format!(
                        "{stem} {}:{} `{n}` should be {to:?}, is {got:?}{}",
                        g.path(f),
                        i + 1,
                        if refs.is_empty() { " (no such reference seen)" } else { "" }
                    ));
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(checked > 0, "{stem} checks nothing");
    bad
}

#[test]
fn fixtures() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/links");
    let mut files: Vec<_> =
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "txt")).collect();
    files.sort();
    let bad: Vec<String> = files.iter().flat_map(|f| run(f)).collect();
    assert!(bad.is_empty(), "{} wrong:\n{}", bad.len(), bad.join("\n"));
}
