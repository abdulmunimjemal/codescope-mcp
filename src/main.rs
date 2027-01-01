use codescope::change;
use codescope::graph::Graph;
use codescope::project::Project;
use codescope::{answer, explore, facts, git, hook, install, link, project, rename, routes, serve, survey};
use std::path::{Path, PathBuf};

#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

const HELP: &str = "\
codescope: what does a change to this code really affect?

After an edit
  codescope check [--base BRANCH]   what your edits broke, what they affect, which tests to run
  codescope tests [NAME]            the tests that reach NAME, or that can notice your edits

Before one
  codescope uses NAME               everything that uses a function, type, field or constant
  codescope callers NAME            who calls it, who calls those, and so on
  codescope calls NAME              what it calls, and what those call
  codescope family NAME             the types above and below a type, or the same method on them
  codescope history NAME|FILE       who changed it and why, and which files change along with it
  codescope rename NAME NEW         a new name everywhere it is meant, proven before `--write` writes it

To find your way
  codescope map                     languages, folders, where it starts, what most stands on, import cycles
  codescope find WORDS ...          where something is, when you do not know its name
  codescope explore WORDS ...       how something works: the likeliest code, and how it hangs together
  codescope show NAME|FILE ...      source, what it uses, who uses it; or a file's outline
  codescope path NAME NAME          how the one leads to the other
  codescope routes [ADDRESS]        web addresses, what answers them and who asks for them
  codescope unused [FOLDER]         what nothing uses

Agents
  codescope install AGENT           set up claude, codex, cursor or vscode in this project
  codescope uninstall AGENT         take that back
  codescope serve                   MCP server on stdin and stdout (what agents start)
  codescope hook                    for agent hooks: speaks only when an edit broke something

NAME can be `name`, `Owner.name`, `file:name` or `file:line`.
  --all        never shorten a list
  --write      with rename: do it (without: only show it)
  --json       with check: the same answer for programs
  --exit-code  with check: end with 1 if something is broken, for CI
               (uses, show and tests end with 1 if there is nothing of that name)
  --root DIR   project to read (default: the git repository around the current directory)
";

struct Args {
    words: Vec<String>,
    root: Option<PathBuf>,
    base: Option<String>,
    all: bool,
    json: bool,
    exit_code: bool,
    write: bool,
}

fn args() -> Result<Args, String> {
    let mut a = Args { words: vec![], root: None, base: None, all: false, json: false, exit_code: false, write: false };
    let mut it = std::env::args().skip(1);
    while let Some(mut x) = it.next() {
        // `--base=main` and `--base main`
        let mut given = None;
        if let Some((k, v)) = x.split_once('=').filter(|(k, _)| matches!(*k, "--root" | "--base")) {
            given = Some(v.to_string());
            x = k.to_string();
        }
        let mut value = |n: &str| given.take().or_else(|| it.next()).filter(|v| !v.is_empty()).ok_or(format!("{n} needs a value"));
        match x.as_str() {
            "--root" => a.root = Some(value("--root")?.into()),
            "--base" => a.base = Some(value("--base")?),
            "--all" => a.all = true,
            "--json" => a.json = true,
            "--write" => a.write = true,
            "--exit-code" => a.exit_code = true,
            "--help" | "-h" => a.words.insert(0, "help".into()),
            "--version" | "-V" => a.words.insert(0, "version".into()),
            _ if x.starts_with("--") && a.words.first().is_none_or(|w| w != "debug") => {
                return Err(format!("unknown option {x}"));
            }
            _ => a.words.push(x),
        }
    }
    Ok(a)
}

fn root(given: &Option<PathBuf>) -> PathBuf {
    let dir = given.clone().unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into()));
    if given.is_some() { dir } else { git::toplevel(&dir).unwrap_or(dir) }
}

/// Is there a `codescope` on the PATH that is this version of this program?
fn on_path(dirs: &[PathBuf]) -> bool {
    // npx puts its own there, for as long as it runs.
    let mut dirs = dirs.iter().filter(|d| !d.components().any(|c| c.as_os_str() == "_npx"));
    let Some(p) = dirs.find_map(|d| ["codescope", "codescope.exe", "codescope.cmd"].map(|n| d.join(n)).into_iter().find(|p| p.is_file()))
    else {
        return false;
    };
    let said = std::process::Command::new(p).arg("--version").stdin(std::process::Stdio::null()).output();
    said.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == concat!("codescope ", env!("CARGO_PKG_VERSION")))
}

/// What to print, and what to end with.
fn run() -> Result<(String, i32), String> {
    let a = args()?;
    let root = root(&a.root);
    let here = a.root.clone().or_else(|| std::env::current_dir().ok()).unwrap_or_else(|| ".".into());
    let rest = project::from_here(&root, &here, &a.words.get(1..).unwrap_or(&[]).join(" "));
    let need = |s: &str| {
        if rest.is_empty() { Err(format!("{s} what? Try `codescope {s} NAME`")) } else { Ok(()) }
    };
    let said: Result<String, String> = match a.words.first().map_or("help", |s| s.as_str()) {
        "check" => {
            let c = change::check(&root, a.base.as_deref(), None)?;
            let bad = a.exit_code && !answer::problem_keys(&c).is_empty();
            return Ok((if a.json { answer::check_json(&c) } else { answer::check(&c, a.all) }, bad.into()));
        }
        "tests" if !rest.is_empty() => Ok(answer::tests_of(&project::load(&root, None), &rest, a.all)),
        // `mcp DIR` is what versions before 1.0 wrote into agents' settings.
        "serve" | "mcp" => {
            let dir = a.root.clone().or_else(|| a.words.get(1).map(PathBuf::from));
            serve::serve(dir.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| ".".into())));
            Ok(String::new())
        }
        "hook" => {
            let mut s = String::new();
            let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut s);
            Ok(std::panic::catch_unwind(|| hook::run(&s)).ok().flatten().unwrap_or_default())
        }
        w @ ("install" | "uninstall") => {
            if rest.is_empty() {
                return Err(format!("{w} for which agent? {}", install::AGENTS.join(", ")));
            }
            let me = std::env::current_exe().map_err(|e| e.to_string())?;
            let launcher = std::env::var_os("CODESCOPE_LAUNCHER").map(PathBuf::from);
            let dirs: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()).collect();
            let mut command = install::command(&me, launcher.as_deref(), &dirs);
            if command != ["codescope"] && w == "install" && on_path(&dirs) {
                command = vec!["codescope".into()];
            }
            let (mut out, mut undone) = (String::new(), false);
            for agent in &a.words[1..] {
                for l in install::set(&root, agent, &command, w == "install")? {
                    undone |= l.is_err();
                    out += &format!("{}\n", l.unwrap_or_else(|e| format!("NOT DONE: {e}")));
                }
            }
            if w == "install" && Path::new(&command[0]).is_absolute() {
                out += &format!(
                    "These settings name {}, which is only on this computer. To share them, put `codescope` on the PATH and install again.\n",
                    command[0]
                );
            }
            return Ok((out, undone.into()));
        }
        "tests" => {
            let c = change::check(&root, a.base.as_deref(), None)?;
            let t = answer::tests(&c, &Graph::new(&c.now), a.all);
            Ok(if t.is_empty() { "Nothing changed, so there is nothing to test.\n".into() } else { t.trim_start().into() })
        }
        "uses" => need("uses").map(|_| answer::uses_of(&project::load(&root, None), &rest, a.all)),
        "find" => need("find").map(|_| answer::find(&project::load(&root, None), &rest, a.all)),
        "show" => need("show").map(|_| answer::show(&project::load(&root, None), &rest, a.all)),
        "explore" => need("explore").map(|_| explore::explore(&project::load(&root, None), &rest, a.all)),
        "path" => need("path").map(|_| explore::path(&project::load(&root, None), &rest)),
        "callers" => need("callers").map(|_| explore::tree(&project::load(&root, None), &rest, false, a.all)),
        "calls" => need("calls").map(|_| explore::tree(&project::load(&root, None), &rest, true, a.all)),
        "family" => need("family").map(|_| explore::family(&project::load(&root, None), &rest, a.all)),
        "rename" => {
            let [_, what, new] = &a.words[..] else { return Err("rename what to what? `codescope rename NAME NEW`".into()) };
            rename::rename(&root, &project::from_here(&root, &here, what), new, a.write, a.all, None)
        }
        "history" => need("history").map(|_| explore::history(&project::load(&root, None), &rest, a.all)),
        "routes" => Ok(routes::routes(&project::load(&root, None), &rest, a.all)),
        "map" => Ok(survey::map(&project::load(&root, None), a.all)),
        "unused" => Ok(survey::unused(&project::load(&root, None), &rest, a.all)),
        "version" => Ok(format!("codescope {}\n", env!("CARGO_PKG_VERSION"))),
        "help" => Ok(HELP.into()),
        "debug" => debug(&a.words[1..]),
        w => Err(format!("unknown command `{w}`\n\n{HELP}")),
    };
    // As grep does: 1 when there is nothing of that name.
    said.map(|s| {
        let code = answer::is_missing(&s).into();
        (s, code)
    })
}

fn main() {
    match run() {
        Ok((s, code)) => {
            use std::io::Write;
            // A closed pipe (`| head`) is not an error.
            let _ = std::io::stdout().write_all(s.as_bytes());
            std::process::exit(code);
        }
        Err(e) => {
            eprintln!("{}", e.trim_end());
            std::process::exit(2);
        }
    }
}

/// `debug ROOT`, `debug ROOT --dump FILE`, `debug ROOT --explain FILE:LINE`
/// Where in the list the right answer stands, over many questions: `[{"q", "file", "name"}]`.
fn find_debug(p: &Project, file: &str, set: &[String]) -> Result<String, String> {
    let all: Vec<serde_json::Value> =
        serde_json::from_str(&std::fs::read_to_string(file).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let (g, mut by) = (Graph::new(p), codescope::find::WEIGHTS);
    for s in set {
        let (k, v) = s.split_once('=').ok_or("NAME=NUMBER")?;
        let v: f32 = v.parse().map_err(|_| "NAME=NUMBER")?;
        *match k {
            "name" => &mut by.name,
            "around" => &mut by.around,
            "above" => &mut by.above,
            "body" => &mut by.body,
            "enough" => &mut by.enough,
            "met" => &mut by.met,
            "apt" => &mut by.apt,
            "used" => &mut by.used,
            "long" => &mut by.long,
            "class" => &mut by.class,
            "value" => &mut by.value,
            "short" => &mut by.short,
            "like" => &mut by.like,
            "place" => &mut by.place,
            "inside" => &mut by.inside,
            "few" => &mut by.few,
            _ => return Err(format!("no weight `{k}`")),
        } = v;
    }
    let (mut sum, mut one, mut ten) = (0.0, 0, 0);
    for q in &all {
        let (found, _) = codescope::find::find(&g, q["q"].as_str().unwrap_or(""), 10, &by);
        let at = found.iter().position(|(d, _)| Some(&*g.def(*d).name) == q["name"].as_str() && Some(g.path(d.file)) == q["file"].as_str());
        if let Some(at) = at {
            sum += 1.0 / (at + 1) as f64;
            one += usize::from(at == 0);
            ten += 1;
        }
    }
    let n = all.len() as f64;
    Ok(format!("{} mrr {:.3} first {:.1}% in ten {:.1}%\n", all.len(), sum / n, 100.0 * one as f64 / n, 100.0 * ten as f64 / n))
}

fn debug(a: &[String]) -> Result<String, String> {
    let root = a.first().ok_or("debug what?")?;
    if a.get(1).is_some_and(|w| w == "--parses") {
        let dir = PathBuf::from(root);
        let work = std::thread::Builder::new().stack_size(1 << 30).spawn(move || parses(&dir)).map_err(|e| e.to_string())?;
        return work.join().map_err(|_| "the reader broke down".into());
    }
    if a.get(1).is_some_and(|w| w == "--outline") {
        return Ok(codescope::rust::outline::outline(Path::new(root), &a[2..]));
    }
    let p = project::load(Path::new(root), None);
    match (a.get(1).map(|s| s.as_str()), a.get(2)) {
        (Some("--explain"), Some(at)) => {
            let (path, line) = at.rsplit_once(':').ok_or("FILE:LINE")?;
            return Ok(link::explain(&p.files, p.own, p.complete, path, line.parse().map_err(|_| "FILE:LINE")?));
        }
        (Some("--audit"), _) => {
            return Ok(change::audit(&p).iter().map(|l| format!("{l}\n")).collect());
        }
        (Some("--find"), Some(file)) => return find_debug(&p, file, &a[3..]),
        (Some("--units"), _) => {
            // What each C# unit is compiled with, and what is not known of that.
            let all = p.files.iter().filter_map(|f| Some((&f.path, f.facts.nom.as_ref()?.unit.as_ref()?)));
            let line = |(path, u): (&String, &codescope::nom::Unit)| {
                format!(
                    "{path} known={} old={} loose={} libs={} blind={} sees: {} lost: {} adds: {}\n",
                    u.known,
                    u.old,
                    u.loose,
                    u.libs.len(),
                    u.blind,
                    u.sees.as_ref().map_or("?".into(), |s| s.join(" ")),
                    u.lost.join(" "),
                    u.adds.join(" ")
                )
            };
            return Ok(all.map(line).collect());
        }
        (Some("--known"), _) => {
            let all = codescope::rust::link::known(&p.files, p.own);
            let sum = all.iter().fold((0, 0), |s, f| (s.0 + f.1, s.1 + f.2));
            let each: String = all.iter().filter(|f| f.1 < f.2).map(|f| format!("{}/{} {}\n", f.1, f.2, f.0)).collect();
            return Ok(format!("{each}{}/{} of the owners of members are known\n", sum.0, sum.1));
        }
        (Some("--reach"), _) => return Ok(reach(&p)),
        (Some("--dump"), Some(file)) => std::fs::write(file, dump(&p)).map_err(|e| e.to_string())?,
        _ => {}
    }
    let t = p.times;
    let defs: usize = p.own().iter().map(|f| f.facts.defs.len()).sum();
    let refs: usize = p.own().iter().map(|f| f.facts.refs.len()).sum();
    Ok(format!(
        "files={} defs={defs} refs={refs} proven={} possible={} limited={} | walk {:?} parse {:?} resolve {:?} link {:?}\n",
        p.own().len(),
        p.links.edges.len(),
        p.links.possible.len(),
        p.links.limited,
        t.walk,
        t.parse,
        t.resolve,
        t.link
    ))
}

/// The Rust files below `dir` that the reader stumbles over, and how fast it is.
fn parses(dir: &Path) -> String {
    let mut out = String::new();
    let (mut n, mut bytes, mut spent) = (0, 0, std::time::Duration::ZERO);
    for e in ignore::WalkBuilder::new(dir).standard_filters(false).build().flatten() {
        if e.path().extension().is_none_or(|x| x != "rs") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
        let t = std::time::Instant::now();
        let f = codescope::rust::parse::read(&text, false);
        spent += t.elapsed();
        (n, bytes) = (n + 1, bytes + text.len());
        if let Some((l, what)) = f.first_error {
            out += &format!("{}:{l} {what}: {}\n", e.path().display(), text.lines().nth(l as usize - 1).unwrap_or("").trim());
        }
    }
    out + &format!("{n} files, {} MB, {spent:?}\n", bytes / 1_000_000)
}

/// Which tests each function outside the tests would be answered with, a line of JSON each.
fn reach(p: &Project) -> String {
    use rayon::prelude::*;
    let g = Graph::new(p);
    let all: Vec<link::Gid> = (0..p.own().len() as u32)
        .filter(|f| !g.is_test(*f))
        .flat_map(|file| (0..g.facts(file).defs.len() as u32).map(move |def| link::Gid { file, def }))
        .filter(|d| g.def(*d).body.is_some() || !g.def(*d).funcs.is_empty())
        .collect();
    let one = |d: &link::Gid| {
        let (hits, loading) = change::tests_reaching(&g, &[*d], &[]);
        let order: Vec<_> = hits.iter().map(|h| g.path(h.file)).collect();
        let run: std::collections::BTreeMap<_, _> = hits.iter().map(|h| (g.path(h.file), &h.names)).collect();
        let loading: Vec<_> = loading.iter().map(|f| g.path(*f)).collect();
        let x = g.def(*d);
        serde_json::json!({"file": g.path(d.file), "line": x.line, "end": x.end_line, "name": g.title(*d), "run": run, "order": order, "loading": loading})
            .to_string()
            + "\n"
    };
    all.par_iter().map(one).collect()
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
                {
                    let r = &f.facts.refs[e.rf as usize];
                    serde_json::json!([f.path, r.pos, to, r.kind.is_call()])
                }
            })
            .collect()
    };
    let possible: Vec<_> = p.links.possible.iter().map(|&(f, r)| pos(f, r)).collect();
    let seen: Vec<_> = (0..p.own().len() as u32)
        .flat_map(|f| (0..p.files[f as usize].facts.refs.len() as u32).map(move |r| (f, r)))
        .map(|(f, r)| pos(f, r))
        .collect();
    let named: Vec<_> = p
        .own()
        .iter()
        .filter_map(|f| Some((f, f.facts.plain?)))
        .flat_map(|(f, l)| {
            f.facts.defs.iter().map(move |d| serde_json::json!([f.path, d.line, d.end_line, d.name, d.kind.label(), l, d.more_lines]))
        })
        .collect();
    serde_json::json!({"named": named, "proven": list(false), "possible": possible, "seen": seen, "keys": list(true)}).to_string()
}
