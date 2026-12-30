//! What `check` says after an edit, on small git repositories.

use codescope::{answer, change, hook, project};
use std::path::{Path, PathBuf};
use std::process::Command;

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const FILES: &[(&str, &str)] = &[
    ("package.json", r#"{ "devDependencies": { "vitest": "1" } }"#),
    (
        "src/store.ts",
        "export interface Options { size: number; label?: string }\nexport class Store {\n  constructor(private o: Options) {}\n  save(id: string) { return this.o.size + id.length }\n  load() { return helper(this.o.size) }\n}\nexport function helper(n: number) {\n  return n * 2\n}\nexport function alone() {}\n",
    ),
    (
        "src/app.ts",
        "import { Store, helper } from './store'\nconst store = new Store({ size: 1 })\nexport function run() {\n  store.save('a')\n  return helper(3)\n}\n",
    ),
    ("src/index.ts", "export { run } from './app'\nexport * from './store'\n"),
    (
        "test/app.test.ts",
        "import { test, expect } from 'vitest'\nimport { run } from '../src'\ntest('runs', () => { expect(run()).toBe(6) })\n",
    ),
    (
        "test/store.test.ts",
        "import { test } from 'vitest'\nimport { Store } from '../src/store'\ntest('loads', () => { new Store({ size: 2 }).load() })\n",
    ),
];

impl Repo {
    fn new() -> Repo {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("codescope-check-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir.canonicalize().unwrap());
        FILES.iter().for_each(|(p, t)| r.write(p, t));
        r.git(&["init", "-q", "-b", "main"]);
        r.commit();
        r
    }

    fn git(&self, args: &[&str]) {
        let set = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"];
        let ok = Command::new("git").arg("-C").arg(&self.0).args(set).args(args).status().unwrap().success();
        assert!(ok, "git {args:?}");
    }

    fn commit(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "x"]);
    }

    fn write(&self, path: &str, text: &str) {
        let p = self.0.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.0.join(path)).unwrap()
    }

    fn edit(&self, path: &str, from: &str, to: &str) {
        let t = self.read(path);
        assert!(t.contains(from), "{path} has no {from:?}");
        self.write(path, &t.replace(from, to));
    }

    fn check(&self) -> String {
        answer::check(&change::check(&self.0, None, None).unwrap(), false)
    }
}

/// The lines of one section of an answer.
fn section(text: &str, title: &str) -> String {
    let mut out = String::new();
    let mut on = false;
    for l in text.lines() {
        if !l.starts_with(' ') {
            on = l.starts_with(title);
        }
        if on {
            out += l;
            out.push('\n');
        }
    }
    out
}

fn quiet(text: &str) {
    for bad in ["BROKEN", "UNDECLARED", "NO SUCH", "WRONG NUMBER", "MISSING A MEMBER"] {
        assert!(!text.contains(bad), "should not report {bad}:\n{text}");
    }
}

#[test]
fn nothing_changed() {
    let r = Repo::new();
    quiet(&r.check());
    r.edit("src/store.ts", "export function alone", "// a comment\nexport function alone");
    let t = r.check();
    quiet(&t);
    assert!(section(&t, "TESTS").lines().count() <= 1, "a comment needs no tests:\n{t}");
}

#[test]
fn renamed_method() {
    let r = Repo::new();
    r.edit("src/store.ts", "save(id", "store(id");
    let t = section(&r.check(), "BROKEN");
    assert!(t.contains("src/app.ts:4"), "{t}");
    assert!(t.contains("renamed to `store`"), "{t}");
    r.edit("src/app.ts", "store.save", "store.store");
    quiet(&r.check());
}

#[test]
fn no_longer_exported() {
    let r = Repo::new();
    r.edit("src/store.ts", "export function helper", "function helper");
    let t = r.check();
    assert!(section(&t, "BROKEN").contains("src/app.ts:1"), "{t}");
}

#[test]
fn removed_but_unused() {
    let r = Repo::new();
    r.edit("src/store.ts", "export function alone() {}\n", "");
    quiet(&r.check());
}

#[test]
fn moved_to_another_file() {
    let r = Repo::new();
    let helper = "export function helper(n: number) {\n  return n * 2\n}\n";
    r.edit("src/store.ts", helper, "");
    r.write("src/helper.ts", helper);
    let t = r.check();
    let b = section(&t, "BROKEN");
    assert!(b.contains("src/app.ts:1") && b.contains("src/store.ts"), "{t}");
    r.edit("src/app.ts", "import { Store, helper } from './store'", "import { Store } from './store'\nimport { helper } from './helper'");
    r.edit("src/store.ts", "export interface", "import { helper } from './helper'\nexport interface");
    quiet(&r.check());
}

#[test]
fn renamed_file() {
    let r = Repo::new();
    let t = r.read("src/store.ts");
    std::fs::remove_file(r.0.join("src/store.ts")).unwrap();
    r.write("src/shop.ts", &t);
    let t = r.check();
    assert!(t.contains("src/app.ts:1") && t.contains("test/store.test.ts:2") && t.contains("src/index.ts:2"), "{t}");
    for f in ["src/app.ts", "src/index.ts", "test/store.test.ts"] {
        r.edit(f, "/store'", "/shop'");
    }
    quiet(&r.check());
}

#[test]
fn new_required_parameter() {
    let r = Repo::new();
    r.edit("src/store.ts", "save(id: string)", "save(id: string, when: Date)");
    let t = r.check();
    assert!(t.contains("src/app.ts:4"), "{t}");
    r.edit("src/store.ts", "when: Date", "when?: Date");
    let t = r.check();
    quiet(&t);
}

#[test]
fn new_required_member() {
    let r = Repo::new();
    r.edit("src/store.ts", "size: number;", "size: number; colour: string;");
    let t = section(&r.check(), "OBJECTS");
    assert!(t.contains("src/app.ts:2") && t.contains("test/store.test.ts:3") && t.contains("colour"), "{t}");
}

#[test]
fn invented_things_in_new_code() {
    let r = Repo::new();
    r.write(
        "src/extra.ts",
        "import { Store, missing } from './store'\nexport const f = (s: Store) => s.explode()\nexport const g = () => undeclaredThing()\n",
    );
    let t = r.check();
    assert!(section(&t, "NO SUCH").contains("src/extra.ts:2"), "{t}");
    assert!(section(&t, "UNDECLARED").contains("src/extra.ts:3"), "{t}");
    assert!(section(&t, "BROKEN IMPORTS").contains("src/extra.ts:1"), "{t}");
}

#[test]
fn picks_the_tests_that_matter() {
    let r = Repo::new();
    r.edit("src/store.ts", "helper(this.o.size)", "helper(this.o.size + 1)");
    let t = section(&r.check(), "TESTS");
    assert!(t.contains("test/store.test.ts") && !t.lines().any(|l| l.contains("test/app.test.ts") && l.contains("through")), "{t}");
    let r = Repo::new();
    r.edit("src/store.ts", "n * 2", "n * 3");
    let t = section(&r.check(), "TESTS");
    assert!(t.contains("test/store.test.ts") && t.contains("test/app.test.ts"), "{t}");
}

#[test]
fn compares_a_branch_with_where_it_started() {
    let r = Repo::new();
    r.git(&["checkout", "-qb", "work"]);
    r.edit("src/store.ts", "save(id", "store(id");
    r.commit();
    r.git(&["checkout", "-q", "main"]);
    r.edit("src/store.ts", "export function alone() {}", "");
    r.commit();
    r.git(&["checkout", "-q", "work"]);
    let c = change::check(&r.0, Some("main"), None).unwrap();
    let t = answer::check(&c, false);
    assert!(section(&t, "BROKEN").contains("src/app.ts:4"), "{t}");
    assert!(!t.contains("alone"), "what main did since is not this branch's doing:\n{t}");
}

#[test]
fn the_hook_speaks_once_and_only_when_needed() {
    let r = Repo::new();
    let session = format!("test-{}", std::process::id());
    let event = |name: &str, file: &str| {
        hook::run(
            &serde_json::json!({ "session_id": session, "cwd": r.0, "hook_event_name": name, "tool_input": { "file_path": file } })
                .to_string(),
        )
    };
    assert_eq!(event("Stop", ""), None, "no edit was seen yet");
    r.edit("src/store.ts", "save(id", "store(id");
    let said = event("PostToolUse", "src/store.ts").unwrap();
    assert!(said.contains("src/app.ts:4"), "{said}");
    assert_eq!(event("PostToolUse", "src/store.ts"), None, "already said");
    assert_eq!(event("PostToolUse", "README.md"), None);
    assert!(event("Stop", "").unwrap().contains("\"block\""));
    r.edit("src/app.ts", "store.save", "store.store");
    assert_eq!(event("PostToolUse", "src/app.ts"), None);
    assert_eq!(event("Stop", ""), None);
    let _ = std::fs::remove_file(std::env::temp_dir().join(format!("codescope-{session}.json")));
}

/// Everything the engine knows about a project, for comparing two readings.
fn everything(root: &Path, cache: Option<&project::Cache>) -> String {
    let p = project::load(root, cache);
    let paths: Vec<_> = p.files.iter().map(|f| &f.path).collect();
    let edges: Vec<_> = p.links.edges.iter().map(|e| (e.file, e.rf, e.to)).collect();
    format!("{paths:?} {edges:?} {:?} {:?}", p.links.possible, p.links.absent)
}

/// Reading only what changed must give what reading everything gives.
#[test]
fn cached_equals_fresh() {
    let r = Repo::new();
    let cache = project::Cache::default();
    let edits: &[(&str, &str, &str)] = &[
        ("src/store.ts", "save(id", "store(id"),
        ("src/app.ts", "store.save", "store.store"),
        ("src/app.ts", "helper(3)", "store.load()"),
        ("src/index.ts", "export * from './store'\n", ""),
        ("src/store.ts", "n * 2", "alone()"),
    ];
    assert_eq!(everything(&r.0, Some(&cache)), everything(&r.0, None));
    for (f, a, b) in edits {
        r.edit(f, a, b);
        assert_eq!(everything(&r.0, Some(&cache)), everything(&r.0, None), "after editing {f}");
    }
    std::fs::remove_file(r.0.join("src/app.ts")).unwrap();
    assert_eq!(everything(&r.0, Some(&cache)), everything(&r.0, None), "after deleting a file");
}
