use codescope::change;
use codescope::graph::Graph;
use codescope::project::Project;
use codescope::{answer, facts, git, link, project};
use std::path::{Path, PathBuf};

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

const HELP: &str = "\
codescope: what does a change to this code really affect?

  codescope check [--base BRANCH]   what your edits broke, what they affect, which tests to run
  codescope uses NAME               everything that uses a function, type, field or constant
  codescope show NAME|FILE ...      source, what it uses, who uses it; or a file's outline
  codescope tests [--base BRANCH]   only the tests that can notice your edits

NAME can be `name`, `Owner.name`, `file:name` or `file:line`.
  --all        never shorten a list
  --json       with check: the same answer for programs
  --root DIR   project to read (default: the git repository around the current directory)
";

struct Args {
    words: Vec<String>,
    root: Option<PathBuf>,
    base: Option<String>,
    all: bool,
    json: bool,
}

fn args() -> Result<Args, String> {
    let mut a = Args { words: vec![], root: None, base: None, all: false, json: false };
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        let mut value = |n: &str| it.next().ok_or(format!("{n} needs a value"));
        match x.as_str() {
            "--root" => a.root = Some(value("--root")?.into()),
            "--base" => a.base = Some(value("--base")?),
            "--all" => a.all = true,
            "--json" => a.json = true,
            "--help" | "-h" => a.words.insert(0, "help".into()),
            "--version" | "-V" => a.words.insert(0, "version".into()),
            _ if x.starts_with("--") && a.words.first().is_none_or(|w| w != "debug") => return Err(format!("unknown option {x}")),
            _ => a.words.push(x),
        }
    }
    Ok(a)
}

fn root(given: &Option<PathBuf>) -> PathBuf {
    let dir = given.clone().unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()));
    if given.is_some() { dir } else { git::toplevel(&dir).unwrap_or(dir) }
}

fn run() -> Result<String, String> {
    let a = args()?;
    let root = root(&a.root);
    let rest = a.words.get(1..).unwrap_or(&[]).join(" ");
    let need = |s: &str| if rest.is_empty() { Err(format!("{s} what? Try `codescope {s} NAME`")) } else { Ok(()) };
    match a.words.first().map_or("help", |s| s.as_str()) {
        "check" if a.json => Ok(answer::check_json(&change::check(&root, a.base.as_deref(), None)?)),
        "check" => Ok(answer::check(&change::check(&root, a.base.as_deref(), None)?, a.all)),
        "tests" => {
            let c = change::check(&root, a.base.as_deref(), None)?;
            let t = answer::tests(&c, &Graph::new(&c.now), a.all);
            Ok(if t.is_empty() { "Nothing changed, so there is nothing to test.\n".into() } else { t.trim_start().into() })
        }
        "uses" => need("uses").map(|_| answer::uses_of(&project::load(&root, None), &rest, a.all)),
        "show" => need("show").map(|_| answer::show(&project::load(&root, None), &rest, a.all)),
        "version" => Ok(format!("codescope {}\n", env!("CARGO_PKG_VERSION"))),
        "help" => Ok(HELP.into()),
        "debug" => debug(&a.words[1..]),
        w => Err(format!("unknown command `{w}`\n\n{HELP}")),
    }
}

fn main() {
    match run() {
        Ok(s) => {
            use std::io::Write;
            // A closed pipe (`| head`) is not an error.
            let _ = std::io::stdout().write_all(s.as_bytes());
        }
        Err(e) => {
            eprintln!("{}", e.trim_end());
            std::process::exit(2);
        }
    }
}

/// `debug ROOT`, `debug ROOT --dump FILE`, `debug ROOT --explain FILE:LINE`
fn debug(a: &[String]) -> Result<String, String> {
    let root = a.first().ok_or("debug what?")?;
    let p = project::load(Path::new(root), None);
    match (a.get(1).map(|s| s.as_str()), a.get(2)) {
        (Some("--explain"), Some(at)) => {
            let (path, line) = at.rsplit_once(':').ok_or("FILE:LINE")?;
            return Ok(link::explain(&p.files, path, line.parse().map_err(|_| "FILE:LINE")?));
        }
        (Some("--absent"), _) => {
            let line = |f: &link::File, l: u32| {
                let t = std::fs::read_to_string(p.root.join(&f.path)).unwrap_or_default();
                t.lines().nth(l as usize - 1).unwrap_or("").trim().chars().take(140).collect::<String>()
            };
            return Ok(p
                .links
                .absent
                .iter()
                .filter(|(f, r)| {
                    let f = &p.files[*f as usize];
                    !link::is_script(&f.path) && !f.facts.excused.contains(&f.facts.refs[*r as usize].line)
                })
                .map(|(f, r)| {
                    let (f, r) = (&p.files[*f as usize], &p.files[*f as usize].facts.refs[*r as usize]);
                    let text = std::fs::read_to_string(p.root.join(&f.path)).unwrap_or_default();
                    let n = change::word_at(&text, r.pos);
                    format!("{}:{}: .{n} | {}\n", f.path, r.line, line(f, r.line))
                })
                .collect());
        }
        (Some("--dump"), Some(file)) => std::fs::write(file, dump(&p)).map_err(|e| e.to_string())?,
        _ => {}
    }
    let t = p.times;
    let defs: usize = p.files.iter().map(|f| f.facts.defs.len()).sum();
    let refs: usize = p.files.iter().map(|f| f.facts.refs.len()).sum();
    Ok(format!(
        "files={} defs={defs} refs={refs} proven={} possible={} limited={} | walk {:?} parse {:?} resolve {:?} link {:?}\n",
        p.files.len(), p.links.edges.len(), p.links.possible.len(), p.links.limited, t.walk, t.parse, t.resolve, t.link
    ))
}

fn dump(p: &Project) -> String {
    let pos = |f: u32, r: u32| serde_json::json!([p.files[f as usize].path, p.files[f as usize].facts.refs[r as usize].pos]);
    let list = |keys: bool| -> Vec<_> {
        p.links
            .edges
            .iter()
            .filter(|e| (p.files[e.file as usize].facts.refs[e.rf as usize].kind == facts::RefKind::Key) == keys)
            .map(|e| {
                let (f, d) = (&p.files[e.file as usize], &p.files[e.to.file as usize]);
                let def = &d.facts.defs[e.to.def as usize];
                let mut to = vec![format!("{}:{}", d.path, def.line)];
                to.extend(def.more_lines.iter().map(|l| format!("{}:{l}", d.path)));
                serde_json::json!([f.path, f.facts.refs[e.rf as usize].pos, to])
            })
            .collect()
    };
    let possible: Vec<_> = p.links.possible.iter().map(|&(f, r)| pos(f, r)).collect();
    let seen: Vec<_> = (0..p.files.len() as u32)
        .flat_map(|f| (0..p.files[f as usize].facts.refs.len() as u32).map(move |r| (f, r)))
        .map(|(f, r)| pos(f, r))
        .collect();
    serde_json::json!({"proven": list(false), "possible": possible, "seen": seen, "keys": list(true)}).to_string()
}
