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
        Repo::with(FILES)
    }

    fn with(files: &[(&str, &str)]) -> Repo {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("codescope-check-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir.canonicalize().unwrap());
        files.iter().for_each(|(p, t)| r.write(p, t));
        r.git(&["init", "-q", "-b", "main"]);
        // Git for Windows rewrites files it checks out.
        r.git(&["config", "core.autocrlf", "false"]);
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

    fn undo(&self) {
        self.git(&["checkout", "-q", "--", "."]);
        self.git(&["clean", "-fdq"]);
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
    for bad in ["BROKEN", "UNDECLARED", "NO SUCH", "DO NOT FIT", "MISSING A MEMBER"] {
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

/// Nothing is installed here, so what Node's types add is not known, only that it is little.
#[test]
fn invented_members_of_the_language() {
    let r = Repo::with(&[
        ("a.ts", "export const a = 1\n"),
        (
            "ok.ts",
            "Error.captureStackTrace({}); console.profile(); console.log(Object.groupBy([1], (x) => x), Array.fromAsync([]), Promise.try(() => 1), Promise.withResolvers(), Symbol.dispose)\nexport class E extends Error { static make() { return E.captureStackTrace(this) } }\n",
        ),
    ]);
    quiet(&r.check());
    r.edit("ok.ts", "export class E", "export const m = 1\nexport class E");
    quiet(&r.check());
    let calls = [
        "Array.isArrayy(1)",
        "Object.iss(1, 1)",
        "Promise.alll([])",
        "Number.isInt(1)",
        "Date.today()",
        "console.logg(1)",
        "String.raww",
        "Error.capture()",
    ];
    r.edit("a.ts", "export const a = 1\n", &calls.iter().map(|c| format!("export const x{} = {c}\n", c.len())).collect::<String>());
    let t = r.check();
    for (i, c) in calls.iter().enumerate() {
        assert!(t.contains(&format!("a.ts:{}: ", i + 1)), "{c}: {t}");
    }
}

/// `Server` comes from a package that is not there, so its clients may have anything.
#[test]
fn a_type_that_could_not_be_inferred() {
    let r = Repo::with(&[(
        "a.ts",
        "import type { Server } from 'gone'\ninterface Client { a: number }\ninterface Srv<C extends Client = Client> { clients: ReadonlySet<C> }\ntype Of<S extends Srv<Client>> = S['clients'] extends ReadonlySet<infer C extends Client> ? C : never\ndeclare function f<S extends Srv<Client> = Server>(o: { cb: (c: Of<S>) => void }): void\nexport const x = 1\n",
    )]);
    r.edit("a.ts", "export const x = 1", "f({ cb: (c) => c.ping() })\nf<Srv>({ cb: (c) => c.pong() })");
    let t = r.check();
    assert!(!t.contains("ping") && t.contains("pong"), "{t}");
}

#[test]
fn the_last_member_of_a_type() {
    let r = Repo::with(&[(
        "a.ts",
        "export type Props = {\n  open?: boolean\n}\nexport const panel = ({ open }: Props) => open\nexport const f = <T = {}>(x?: unknown) => x as T\nexport const g = (p: Props) => [p, f()]\n",
    )]);
    r.edit("a.ts", "  open?: boolean\n", "");
    let t = r.check();
    assert!(t.contains("a.ts:3: export const panel"), "{t}");
}

#[test]
fn renamed_and_edited_at_once() {
    let r = Repo::with(&[
        ("package.json", "{\"type\":\"module\"}"),
        (
            "a.ts",
            "export class Cart {\n  lines: { price: number; count: number }[] = []\n  total() { return this.lines.reduce((sum, l) => sum + l.price * l.count, 0) }\n  size() { return this.lines.length }\n}\n",
        ),
        ("b.ts", "import { Cart } from './a.js'\nexport const f = (c: Cart) => c.total() + c.size()\n"),
    ]);
    r.edit("a.ts", "count: number", "quantity: number");
    r.edit(
        "a.ts",
        "total() { return this.lines.reduce((sum, l) => sum + l.price * l.count",
        "sum() { return this.lines.reduce((sum, l) => sum + l.price * l.quantity",
    );
    let t = section(&r.check(), "BROKEN");
    assert!(t.contains("Cart.total (a.ts:3): removed, probably renamed to `sum`, a.ts:3"), "{t}");
    // Something else in its place is not a rename.
    r.edit(
        "a.ts",
        "sum() { return this.lines.reduce((sum, l) => sum + l.price * l.quantity, 0) }",
        "clear() { for (const l of this.lines.splice(0)) console.log(l) }",
    );
    let t = section(&r.check(), "BROKEN");
    assert!(t.contains("Cart.total (a.ts:3): removed") && !t.contains("probably"), "{t}");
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
    let t = section(&r.check(), "MISSING A MEMBER");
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

// ── Python ────────────────────────────────────────────────────────────────

const PY: &[(&str, &str)] = &[
    ("pyproject.toml", "[project]\nname = 'app'\n"),
    ("app/__init__.py", ""),
    (
        "app/store.py",
        "\"\"\"Stores.\"\"\"\nfrom dataclasses import dataclass, field\n\n@dataclass\nclass Item:\n    name: str\n    tags: list[str] = field(default_factory=list)\n\nclass Store:\n    def __init__(self, size: int, *, strict: bool = False):\n        self.size = size\n        self.strict = strict\n\n    def save(self, item: Item, limit: int = 10) -> int:\n        \"\"\"Save it.\"\"\"\n        # how much\n        if limit:\n            limit += 1\n        return limit\n\n    def load(self):\n        return helper(self.size)\n\ndef helper(n):\n    return n * 2\n",
    ),
    (
        "app/main.py",
        "from app.store import Item, Store, helper\n\ndef run():\n    store = Store(3, strict=True)\n    store.save(Item('a'), limit=2)\n    return helper(3)\n",
    ),
    (
        "tests/conftest.py",
        "import pytest\nfrom app.store import Store\n\n@pytest.fixture\ndef store():\n    return Store(1)\n\n@pytest.fixture(autouse=True)\ndef clean():\n    wipe()\n\ndef wipe():\n    pass\n",
    ),
    (
        "tests/test_store.py",
        "import pytest\nfrom app.store import Store\n\nclass TestStore:\n    def test_load(self, store):\n        assert store.load() == 2\n\n    def test_size(self, store):\n        assert store.size == 1\n\ndef test_bad():\n    with pytest.raises(TypeError):\n        Store()\n",
    ),
    ("tests/test_main.py", "from app.main import run\n\ndef test_run():\n    assert run() == 6\n"),
    ("tests/test_other.py", "def test_nothing():\n    assert 1\n"),
];

fn py() -> Repo {
    Repo::with(PY)
}

#[test]
fn python_comments_are_not_changes() {
    let r = py();
    r.edit("app/store.py", "# how much", "# how much of it\n        # really");
    r.edit("app/store.py", "\"\"\"Save it.\"\"\"", "\"\"\"Save it, now.\n\n        And well.\n        \"\"\"");
    let t = r.check();
    assert!(!t.contains("Store.save") && !t.contains("TESTS TO RUN"), "{t}");
    // Moving a line out of the `if` is one.
    r.edit("app/store.py", "            limit += 1", "            pass\n        limit += 1");
    assert!(r.check().contains("Store.save"), "{}", r.check());
}

#[test]
fn python_indentation_counts() {
    let r = py();
    r.edit("app/store.py", "            limit += 1\n        return limit", "            limit += 1\n            return limit");
    assert!(r.check().contains("Store.save"), "{}", r.check());
}

#[test]
fn python_rename_and_signature() {
    let r = py();
    r.edit("app/store.py", "def helper(n):", "def helper(n, by):");
    r.edit("app/store.py", "limit: int = 10", "most: int = 10");
    r.edit("app/store.py", "if limit:\n            limit += 1\n        return limit", "return most");
    let calls = section(&r.check(), "CALLS THAT DO NOT FIT");
    assert!(calls.contains("app/main.py:6") && calls.contains("does not pass `by`"), "{calls}");
    assert!(calls.contains("app/store.py:20") && calls.contains("app/main.py:5"), "{calls}");
    assert!(calls.contains("passes `limit`, which it does not take"), "{calls}");
    let r = py();
    r.edit("app/store.py", "def load(self)", "def read(self)");
    let t = r.check();
    assert!(section(&t, "BROKEN").contains("tests/test_store.py:6"), "{t}");
}

#[test]
fn python_calls_on_what_may_be_none_and_beside_other_ignores() {
    let file = "class Writer:\n    def stop(self):\n        pass\n\n\nclass Port:\n    writer = None\n\n    def open(self):\n        \
                self.writer = Writer()\n\n\ndef close(port: Port):\n    port.writer.stop()\n    port.writer.stop()  # ty: ignore[unresolved-attribute]\n    \
                port.writer.stop()  # type: ignore\n    port.writer.stop()  # type: ignore[call-arg]\n\n\ndef end(w: Writer | None):\n    w.stop()\n";
    let r = Repo::with(&[("port.py", file)]);
    r.edit("port.py", "def stop(self)", "def stop(self, *, now)");
    let t = section(&r.check(), "CALLS THAT DO NOT FIT");
    assert!(["port.py:14", "port.py:15", "port.py:21"].iter().all(|l| t.contains(l)), "{t}");
    assert!(!t.contains("port.py:16") && !t.contains("port.py:17"), "{t}");
}

#[test]
fn python_fakes_of_one_name_in_many_tests() {
    let base = "from abc import ABC, abstractmethod\n\n\nclass Base(ABC):\n    @abstractmethod\n    def run(self):\n        ...\n";
    let tests = "from base import Base\n\n\ndef test_whole():\n    class Fake(Base):\n        def run(self):\n            return 1\n\n    assert Fake().run() == 1\n\n\n\
                 def test_by_name():\n    class Fake(Base):\n        pass\n\n    assert Fake.__name__ == \"Fake\"\n";
    let r = Repo::with(&[("base.py", base), ("test_base.py", tests), ("other.py", "def f():\n    return 1\n")]);
    r.edit("other.py", "return 1", "return 2");
    assert!(!r.check().contains("MISSING A MEMBER"), "{}", r.check());
    r.edit(
        "base.py",
        "def run(self):\n        ...\n",
        "def run(self):\n        ...\n\n    @abstractmethod\n    def stop(self):\n        ...\n",
    );
    assert!(section(&r.check(), "MISSING A MEMBER").contains("Base.stop"), "{}", r.check());
}

#[test]
fn python_modules_that_are_built() {
    let r = Repo::with(&[
        ("p/__init__.py", ""),
        ("p/fast.pyx", "class Oob(ValueError): pass\n"),
        ("p/stub.pyi", "class Far(ValueError): ...\n"),
        ("p/slow.py", "def go(): pass\n"),
        ("p/errors.py", "from p.fast import Oob\nfrom .stub import Far\n"),
        ("a.py", "x = 1\n"),
    ]);
    r.edit("a.py", "x = 1", "from p.fast import Oob\nfrom p import stub, fast\nfrom p.errors import Far\nfrom p.stub import Far as F\nx = Oob, stub, fast, Far, F");
    assert!(!r.check().contains("BROKEN"), "{}", r.check());
    r.edit("a.py", "from p.fast import Oob\n", "from p.fats import Oob\nfrom p.slow import og\n");
    let t = section(&r.check(), "BROKEN IMPORTS");
    assert!(t.contains("a.py:1") && t.contains("a.py:2"), "{t}");
}

#[test]
fn python_constructors() {
    let r = py();
    r.edit("app/store.py", "    name: str\n", "    name: str\n    price: int\n");
    let t = r.check();
    assert!(section(&t, "CALLS THAT DO NOT FIT").contains("app/main.py:5") && t.contains("does not pass `price`"), "{t}");
    let r = py();
    r.edit("app/store.py", "size: int, *, strict: bool = False", "size: int");
    r.edit("app/store.py", "self.strict = strict", "self.strict = False");
    let calls = section(&r.check(), "CALLS THAT DO NOT FIT");
    assert!(calls.contains("app/main.py:4") && calls.contains("`strict`"), "{calls}");
    // The test that expects a TypeError was so before.
    assert!(!calls.contains("test_store.py"), "{calls}");
}

#[test]
fn python_invented_things() {
    let r = py();
    r.write(
        "app/new.py",
        "from app.store import Store, Shelf\nfrom app.nowhere import x\nimport json\n\ndef go(s: Store):\n    s.keep()\n    s.size\n    json.dumps(1)\n    print(len(undeclared_thing))\n    s.save()\n    try:\n        import ujson\n    except ImportError:\n        ujson = None\n",
    );
    let t = r.check();
    assert!(section(&t, "BROKEN IMPORTS").contains("app/new.py:1") && section(&t, "BROKEN IMPORTS").contains("app/new.py:2"), "{t}");
    assert!(section(&t, "NO SUCH MEMBER").contains("app/new.py:6"), "{t}");
    assert!(section(&t, "UNDECLARED NAMES").contains("undeclared_thing"), "{t}");
    assert!(section(&t, "CALLS THAT DO NOT FIT").contains("app/new.py:10"), "{t}");
    assert!(!t.contains("new.py:7") && !t.contains("new.py:8") && !t.contains("new.py:12"), "{t}");
}

#[test]
fn python_tests_to_run() {
    let r = py();
    r.edit("app/store.py", "return helper(self.size)", "return helper(self.size) + 0");
    let t = section(&r.check(), "TESTS TO RUN");
    assert!(t.contains("pytest tests/test_store.py::TestStore::test_load"), "{t}");
    assert!(!t.contains("test_size") && !t.contains("test_other") && !t.contains("pytest tests/test_main"), "{t}");
    // A fixture nobody names reaches every test beside it.
    let r = py();
    r.edit("tests/conftest.py", "    pass", "    return 1");
    let t = r.check();
    assert!(t.contains("tests/test_other.py") && t.contains("tests/test_main.py"), "{t}");
}

// ── Go ────────────────────────────────────────────────────────────────────

const GO: &[(&str, &str)] = &[
    ("go.mod", "module example.com/app\n\ngo 1.22\n\nrequire example.com/lib v1.0.0\n"),
    ("vendor/modules.txt", "# example.com/lib v1.0.0\n"),
    (
        "vendor/example.com/lib/lib.go",
        "package lib\n\ntype Client struct{ Host string }\n\nfunc Dial(host string, retries int) (*Client, error) { return nil, nil }\n\nfunc (c *Client) Close() error { return nil }\n",
    ),
    (
        "store/store.go",
        "package store\n\ntype Store struct{ Size int }\n\nfunc (s *Store) Save(id string) int { return s.Size + len(id) }\n\nfunc Helper(n int) int { return n * 2 }\n\nfunc Alone() {}\n",
    ),
    (
        "store/store_test.go",
        "package store\n\nimport \"testing\"\n\nfunc TestHelper(t *testing.T) { Helper(1) }\n\nfunc TestSave(t *testing.T) { (&Store{Size: 1}).Save(\"a\") }\n",
    ),
    (
        "main.go",
        "package main\n\nimport (\n\t\"example.com/app/store\"\n\t\"example.com/lib\"\n)\n\nfunc main() {\n\ts := &store.Store{Size: 1}\n\ts.Save(\"a\")\n\tc, _ := lib.Dial(\"x\", 1)\n\tc.Close()\n}\n",
    ),
];

#[test]
fn go_rename_and_signature() {
    let r = Repo::with(GO);
    r.edit("store/store.go", "Save(id string)", "Keep(id string)");
    let a = r.check();
    let b = section(&a, "BROKEN");
    assert!(b.contains("renamed to `Keep`") && b.contains("main.go:10") && b.contains("store/store_test.go:7"), "{a}");

    let r = Repo::with(GO);
    r.edit("store/store.go", "Save(id string)", "Save(id string, n int)");
    let a = r.check();
    let b = section(&a, "CALLS THAT DO NOT FIT");
    assert!(b.contains("main.go:10") && b.contains("store/store_test.go:7"), "{a}");

    let r = Repo::with(GO);
    r.edit("store/store.go", "Size int", "Count int");
    let a = r.check();
    let b = section(&a, "BROKEN");
    assert!(b.contains("main.go:9") && b.contains("store/store.go:5") && b.contains("store/store_test.go:7"), "{a}");
}

#[test]
fn go_invented_things() {
    let r = Repo::with(GO);
    let new = "\tlib.Connect(\"x\")\n\tc.Shutdown()\n\tlib.Dial(\"x\")\n\tstore.Halper(2)\n\ts.Szie = 3\n\tvar err error\n\terr.Message()\n\tundeclared()\n}\n";
    r.edit("main.go", "\tc.Close()\n}\n", &format!("\tc.Close()\n{new}"));
    let a = r.check();
    let m = section(&a, "NO SUCH MEMBER");
    for l in [13, 14, 16, 17, 19] {
        assert!(m.contains(&format!("main.go:{l}")), "line {l}\n{a}");
    }
    assert!(section(&a, "CALLS THAT DO NOT FIT").contains("main.go:15"), "{a}");
    assert!(section(&a, "UNDECLARED NAMES").contains("undeclared"), "{a}");
}

#[test]
fn go_harmless_edits() {
    let r = Repo::with(GO);
    r.edit("store/store.go", "func Alone() {}\n", "// Alone does nothing.\nfunc Alone() {}\n\nfunc other() (int, error) { return 1, nil }\n\nfunc take(n int, err error) {}\n\nfunc use() { take(other()) }\n");
    quiet(&r.check());
    // The other half of a build pair keeps the name.
    let r = Repo::with(GO);
    r.write("store/a_fast.go", "//go:build fast\n\npackage store\n\nfunc Quick() int { return 1 }\n");
    r.write("store/a_slow.go", "//go:build !fast\n\npackage store\n\nfunc Quick() int { return 2 }\n\nvar _ = Quick()\n");
    r.commit();
    r.edit("store/a_fast.go", "return 1", "return 3");
    quiet(&r.check());
    r.edit("store/a_slow.go", "func Quick()", "func Slow()");
    assert!(section(&r.check(), "BROKEN").contains("store/a_slow.go:7"), "{}", r.check());
}

#[test]
fn go_tests_to_run() {
    let r = Repo::with(GO);
    r.edit("store/store.go", "n * 2", "n * 3");
    let a = r.check();
    assert!(a.contains("go test ./store -run '^TestHelper$'") || a.contains("go test ./store -run '^(TestHelper)$'"), "{a}");
    assert!(!a.contains("TestSave"), "{a}");
}

#[test]
fn typescript_reads_installed_types() {
    let lib = "declare function make(): make.Out;\ndeclare namespace make { interface Out { size: number } function deep(a: string, b: number): Out }\nexport = make;\n";
    let r = Repo::with(&[
        ("package.json", "{}"),
        ("tsconfig.json", "{ \"compilerOptions\": { \"strict\": true } }"),
        (
            "a.ts",
            "import make from 'lib'\nimport { hop } from 'typed'\nconst o: make.Out = make()\nexport const n = o.size + hop({ far: 1 })\n",
        ),
    ]);
    r.write("node_modules/lib/package.json", "{ \"name\": \"lib\", \"main\": \"index.js\" }");
    r.write("node_modules/lib/index.js", "module.exports = () => ({ size: 1 })\n");
    r.write("node_modules/@types/lib/index.d.ts", lib);
    r.write("node_modules/typed/package.json", "{ \"name\": \"typed\", \"types\": \"t.d.ts\", \"main\": \"t.js\" }");
    r.write("node_modules/typed/t.d.ts", "export * from './more.js'\n");
    r.write("node_modules/typed/more.d.ts", "export interface Hop { far: number }\nexport declare function hop(h: Hop): number;\n");
    r.write(".gitignore", "node_modules\n");
    r.commit();
    r.edit("a.ts", "o.size +", "o.length + make.deep('a', 1).size + make.shallow() +");
    r.edit("a.ts", "{ far: 1 }", "{ near: 1 }");
    let a = r.check();
    let m = section(&a, "NO SUCH MEMBER");
    assert!(m.contains("length") && m.contains("a.ts:4"), "{a}");
    r.edit("a.ts", "{ hop }", "{ hop, skip }");
    let a = r.check();
    assert!(section(&a, "BROKEN IMPORTS").contains("skip"), "{a}");
}

#[test]
fn go_types_behind_interfaces() {
    let go = |shape: &str| {
        let r = Repo::with(&[
            ("go.mod", "module example.com/app\n\ngo 1.22\n"),
            ("shape/shape.go", shape),
            (
                "main.go",
                "package main\n\nimport \"example.com/app/shape\"\n\ntype square struct{ side int }\n\nfunc (s square) Area() int { return s.side }\n\ntype failure struct{}\n\nfunc (f *failure) Error() string { return \"\" }\n\nfunc try() error {\n\treturn &failure{}\n}\n\nfunc main() {\n\tshape.Show(square{1})\n\tshape.All(square{1}, []int{}...)\n\tvar s shape.Shape = square{2}\n\t_, _ = s.(square)\n\t_ = shape.Shape(square{3})\n\tswitch s.(type) {\n\tcase square:\n\t}\n\t_ = try()\n}\n",
            ),
        ]);
        r
    };
    let shape = "package shape\n\ntype Shape interface {\n\tArea() int\n}\n\nfunc Show(s Shape) {}\n\nfunc All(s Shape, n ...int) {}\n";
    let lines = [18, 19, 20, 21, 22, 24];

    // The interface asks for more.
    let r = go(shape);
    r.edit("shape/shape.go", "\tArea() int\n", "\tArea() int\n\tName() string\n");
    let a = r.check();
    let m = section(&a, "MISSING A MEMBER");
    assert!(m.contains("Name") && lines.iter().all(|l| m.contains(&format!("main.go:{l}"))), "{a}");

    // The type gives less, or something else.
    for (from, to) in
        [("Area() int { return", "Size() int { return"), ("Area() int { return s.side", "Area() (int, error) { return s.side, nil")]
    {
        let r = go(shape);
        r.edit("main.go", from, to);
        let a = r.check();
        let m = section(&a, "MISSING A MEMBER");
        assert!(lines.iter().all(|l| m.contains(&format!("main.go:{l}"))), "{a}");
    }

    // `error` is an interface like any other.
    let r = go(shape);
    r.edit("main.go", ") Error() string", ") Message() string");
    assert!(section(&r.check(), "MISSING A MEMBER").contains("main.go:14") || !go_is_here(), "{}", r.check());

    // More than is asked for is fine.
    let r = go(shape);
    r.edit("main.go", "func try()", "func (s square) Name() string { return \"\" }\n\nfunc try()");
    quiet(&r.check());
}

fn go_is_here() -> bool {
    std::process::Command::new("go").arg("version").output().is_ok_and(|o| o.status.success())
}

#[test]
fn typescript_classes_behind_interfaces() {
    let r = Repo::with(&[
        ("src/shape.ts", "export interface Shape {\n  area(): number;\n  note?: string;\n}\nexport function show(s: Shape) {}\n"),
        (
            "src/main.ts",
            "import { show, type Shape } from './shape';\nexport class Square implements Shape {\n  area() { return 1; }\n}\nshow(new Square());\nconst s: Shape = new Square();\nexport function make(): Shape {\n  return new Square();\n}\nshow(s);\n",
        ),
    ]);
    r.edit("src/shape.ts", "note?: string;", "note?: string;\n  toString(): string;");
    quiet(&r.check());
    r.edit("src/shape.ts", "note?: string;", "name: string;");
    let a = r.check();
    let m = section(&a, "MISSING A MEMBER");
    assert!([2, 5, 6, 8].iter().all(|l| m.contains(&format!("src/main.ts:{l}"))) && !m.contains("src/main.ts:10"), "{a}");
}

#[test]
fn python_knows_the_standard_library() {
    let r = Repo::with(&[("app.py", "from pathlib import Path\n\n\ndef load(p: Path):\n    return p.read_text()\n")]);
    r.edit(
        "app.py",
        "    return p.read_text()\n",
        "    import datetime as dt, json, os, subprocess\n    p.read_txt()\n    (p / 'a').exist()\n    (dt.datetime.now() - dt.datetime.now()).hours\n    subprocess.run(['a']).std_out\n    json.loadz('')\n    os.path.joinz('a')\n    p.read_text(encodng='x')\n    (dt.datetime.now() - dt.timedelta(days=1)).isoformat()\n    [x.name for x in p.iterdir()]\n    return p.read_text()\n",
    );
    let a = r.check();
    let m = section(&a, "NO SUCH MEMBER");
    for l in 6..=11 {
        assert!(m.contains(&format!("app.py:{l}")), "line {l}\n{a}");
    }
    assert!(section(&a, "CALLS THAT DO NOT FIT").contains("app.py:12"), "{a}");
    assert!([13, 14, 15].iter().all(|l| !a.contains(&format!("app.py:{l}"))), "{a}");
}

#[test]
fn python_reads_installed_packages() {
    let site = ".venv/lib/python3.12/site-packages";
    let r = Repo::with(&[
        (".gitignore", ".venv\n"),
        ("app.py", "from shop import Client\n\n\ndef main():\n    c = Client('x')\n    return c.order(1)\n"),
        ("compat.py", "from shop import Client, helper\n"),
        ("other.py", "from compat import helper\n"),
    ]);
    r.write(&format!("{site}/shop/__init__.py"), "from .client import Client\n\ndef helper(): pass\n");
    r.write(
        &format!("{site}/shop/client.py"),
        "class Order:\n    total = 1\n\n\nclass Client:\n    def __init__(self, host): self.host = host\n    def order(self, n) -> Order: return Order()\n",
    );
    quiet(&r.check());
    r.edit("app.py", "return c.order(1)", "c.ordr(1)\n    c.order(1).totl\n    c.order()\n    return c.host");
    r.edit("compat.py", ", helper", "");
    let a = r.check();
    let m = section(&a, "NO SUCH MEMBER");
    assert!(m.contains("app.py:6") && m.contains("app.py:7"), "{a}");
    assert!(section(&a, "CALLS THAT DO NOT FIT").contains("app.py:8"), "{a}");
    assert!(section(&a, "BROKEN IMPORTS").contains("other.py:1"), "{a}");
}

#[test]
fn python_class_families() {
    let r = Repo::with(&[(
        "app.py",
        "import enum\nfrom typing import NamedTuple\n\n\nclass Meta(type):\n    def make(cls): return cls()\n\n\ndef mark(cls):\n    return cls\n\n\n@mark\nclass Base(metaclass=Meta):\n    def run(self): return self.step()\n    def step(self): return 1\n    def alone(self): return self.gone()\n    def gone(self): return 1\n\n\nclass Child(Base):\n    def step(self): return 2\n\n\nclass Point(NamedTuple):\n    x: int\n\n\nclass Unrelated:\n    def gone(self): pass\n\n\nBase.make()\nPoint(1)._replace(x=2)\n",
    )]);
    r.edit("app.py", "    def gone(self): return 1\n", "");
    let a = r.check();
    assert!(section(&a, "BROKEN").contains("app.py:17"), "{a}");
    r.edit("app.py", "Base.make()", "Base.makes()\nPoint(1).y\nBase.make()");
    let a = r.check();
    let m = section(&a, "NO SUCH MEMBER");
    assert!(m.contains("app.py:32") && m.contains("app.py:33") && !m.contains("app.py:34") && !m.contains("app.py:35"), "{a}");
}

#[test]
fn python_knows_what_a_condition_proves() {
    let r = Repo::with(&[("app.py", "import ast\n")]);
    r.edit(
        "app.py",
        "import ast\n",
        "import ast\nimport asyncio\n\n\ndef keep(node: ast.ClassDef):\n    return [s for s in node.body if not (isinstance(s, ast.AnnAssign) and isinstance(s.target, ast.Name) and s.target.id == 'a')]\n\n\ndef walrus(node):\n    return isinstance(node, ast.Call) and isinstance(f := node.func, ast.Attribute) and f.attr == 'x' and f.nope\n\n\ndef either(node: ast.stmt):\n    if not (isinstance(node, ast.AnnAssign) or isinstance(node, ast.Assign)):\n        return node.targets\n    return node.value\n\n\ndef late(get):\n    return lambda: tuple(found) if (found := get()) else missing\n\n\nclass Shell:\n    p: asyncio.subprocess.Process\n\n    def ids(self): return self.p.pid, self.p.gone\n",
    );
    let a = r.check();
    let m = section(&a, "NO SUCH MEMBER");
    for (line, there) in [(6, false), (10, true), (15, true), (16, false), (24, false), (26, true)] {
        assert_eq!(m.contains(&format!("app.py:{line}")), there, "line {line}: {a}");
    }
    assert!(!a.contains("Process") && !a.contains("`found`") && a.contains("missing"), "{a}");
}

#[test]
fn python_package_in_several_folders() {
    let r = Repo::with(&[
        ("pyproject.toml", "[project]\nname = 'acme'\n"),
        ("src/acme/__init__.py", ""),
        ("src/acme/vendor/__init__.py", "def third(a): return a\n"),
        ("src/acme/names.py", "from acme.other import *\n"),
        ("src/acme/other.py", "__all__ = ['shown']\n\n\ndef shown(): pass\n\n\ndef kept(): pass\n"),
        ("packages/client/pyproject.toml", "[project]\nname = 'acme-client'\n"),
        ("packages/client/src/acme/client/__init__.py", "def connect(): pass\n"),
        (
            "use.py",
            "from acme.client import connect\nfrom acme.vendor import third\nfrom acme.names import shown\n\nconnect()\nthird(1)\nshown()\n",
        ),
    ]);
    r.edit("packages/client/src/acme/client/__init__.py", "def connect(): pass", "def connect(url): pass");
    r.edit("src/acme/vendor/__init__.py", "third(a)", "third(a, b)");
    r.edit("use.py", "import shown\n", "import shown, kept\n");
    let a = r.check();
    assert!(a.contains("use.py:5") && a.contains("use.py:6") && a.contains("kept") && !a.contains("use.py:7"), "{a}");
}

#[test]
fn a_syntax_error_is_one_problem_not_many() {
    let r = Repo::new();
    r.edit("src/store.ts", "return n * 2\n}", "return n * * 2\n");
    let t = r.check();
    quiet(&t);
    assert!(section(&t, "SYNTAX ERRORS").contains("src/store.ts:8"), "{t}");
    // Everything else is still checked against the version before.
    r.edit("src/app.ts", "store.save('a')", "store.explode('a')");
    let t = r.check();
    assert!(section(&t, "NO SUCH MEMBER").contains("src/app.ts:4"), "{t}");

    let r = Repo::with(&[
        ("a.py", "def f(a):\n    return a\n"),
        ("b.py", "from a import f\nf(1)\n"),
        ("go.mod", "module x\n"),
        ("c.go", "package x\n\nfunc F() {}\n"),
        ("d.go", "package x\n\nfunc G() { F() }\n"),
    ]);
    r.write("a.py", "def g(a:\n    return a\n");
    r.write("c.go", "package x\n\nfunc H( {}\n");
    let t = r.check();
    quiet(&t);
    let s = section(&t, "SYNTAX ERRORS");
    assert!(s.contains("a.py:1") && s.contains("c.go:3"), "{t}");
}

#[test]
fn typescript_knows_the_platform() {
    let r = Repo::with(&[
        ("package.json", "{}"),
        ("tsconfig.json", "{ \"compilerOptions\": { \"strict\": true } }"),
        (".gitignore", "node_modules\n"),
        (
            "a.ts",
            "import { join } from 'node:path'\nimport { Duplex } from 'stream'\nclass Pipe extends Duplex { go() { return this.pause() } }\nexport const at = () => {\n  process.exit(1)\n  const u = new URL('x')\n  return join('a', u.host) + new Pipe().go()\n}\n",
        ),
    ]);
    r.write("node_modules/typescript/package.json", "{ \"name\": \"typescript\" }");
    r.write(
        "node_modules/typescript/lib/lib.es5.d.ts",
        "interface Error { name: string; message: string }\ninterface ErrorConstructor { new (m?: string): Error }\ndeclare var Error: ErrorConstructor;\n",
    );
    r.write(
        "node_modules/typescript/lib/lib.dom.d.ts",
        "interface URL { host: string }\ndeclare var URL: { prototype: URL; new (url: string): URL };\n",
    );
    r.write("node_modules/@types/node/package.json", "{ \"name\": \"@types/node\", \"types\": \"index.d.ts\" }");
    r.write(
        "node_modules/@types/node/index.d.ts",
        "/// <reference path=\"globals.d.ts\" />\n/// <reference path=\"process.d.ts\" />\n/// <reference path=\"rest.d.ts\" />\n",
    );
    r.write(
        "node_modules/@types/node/globals.d.ts",
        "declare var process: NodeJS.Process;\ndeclare namespace NodeJS { interface CallSite { line: number } }\n",
    );
    r.write(
        "node_modules/@types/node/process.d.ts",
        "declare module \"process\" {\n  global {\n    var process: NodeJS.Process;\n    namespace NodeJS { interface Process { exit(code?: number): never; pid: number } }\n  }\n  export = process;\n}\ndeclare module \"node:process\" { import process = require(\"process\"); export = process; }\n",
    );
    r.write(
        "node_modules/@types/node/rest.d.ts",
        "declare module \"path\" {\n  namespace path { interface P { join(...parts: string[]): string } }\n  const path: path.P;\n  export = path;\n}\ndeclare module \"node:path\" { import path = require(\"path\"); export = path; }\ndeclare module \"stream\" {\n  class Readable { pause(): this }\n  class Duplex extends Readable { end(): this }\n  export { Readable, Duplex };\n}\n",
    );
    r.edit("a.ts", "process.exit(1)", "process.exitNow(1)");
    r.edit("a.ts", "u.host", "u.hosts");
    r.edit("a.ts", "this.pause()", "this.hold()");
    let t = r.check();
    let s = section(&t, "NO SUCH MEMBER");
    for (name, line) in [("hold", 3), ("exitNow", 5), ("hosts", 7)] {
        assert!(s.contains(name) && s.contains(&format!("a.ts:{line}")), "{name}:\n{t}");
    }
    r.git(&["checkout", "-q", "a.ts"]);
    r.edit("a.ts", "return join(", "process.pid\n  return join(");
    quiet(&r.check());
}

/// With no TypeScript installed the engine brings the platform's types itself.
#[test]
fn typescript_brings_its_own_platform_types() {
    let r = Repo::with(&[
        ("package.json", "{}"),
        (
            "a.ts",
            "const seen = new Map<string, Box>()\nclass Box { open(): string { return 'x' } }\nclass Held<T> { constructor(public inner: T) {} }\nexport const at = (s: string) => {\n  const parts = s.split(',').map((p) => p.trim())\n  const b = seen.get(s)!.open()\n  const f = new Intl.NumberFormat('en').format(1)\n  return b + f + new Held(new Box()).inner.open() + parts.join('')\n}\n",
        ),
    ]);
    r.edit("a.ts", "seen.get(s)", "seen.fetch(s)");
    r.edit("a.ts", "p.trim()", "p.strip()");
    r.edit("a.ts", ".inner.open()", ".inner.shut()");
    let t = r.check();
    let s = section(&t, "NO SUCH MEMBER");
    for (name, line) in [("strip", 5), ("fetch", 6), ("shut", 8)] {
        assert!(s.contains(name) && s.contains(&format!("a.ts:{line}")), "{name}:\n{t}");
    }
    assert!(!s.contains("NumberFormat"), "{t}");
}

/// Members that are there, but not where a quick look finds them.
#[test]
fn typescript_members_in_odd_places() {
    let r = Repo::with(&[
        ("package.json", "{}"),
        (
            "a.ts",
            "const KEY = Symbol('k')\nexport const box = {\n  get size() { return { wide: 1 } },\n  [KEY]: 2,\n  grow() { return this.size.wide },\n}\nexport class Bag { static [KEY] = 1; [Symbol.iterator]() { return [][Symbol.iterator]() } fill() { return 1 } }\n",
        ),
    ]);
    r.write(
        "b.ts",
        "import { box, Bag } from './a'\nexport const w = box.size.wide\nexport const made = new Proxy({} as Bag, { get: (t, k) => Reflect.get(t, k), has: () => true })\nexport const n = made.fill()\n",
    );
    quiet(&r.check());
    r.write("b.ts", "import { Bag } from './a'\nexport const n = new Bag().spill()\n");
    let t = r.check();
    assert!(section(&t, "NO SUCH MEMBER").contains("spill"), "{t}");
}

/// Code in hidden folders counts; other checkouts of the same project do not.
#[test]
fn hidden_folders_are_read_and_worktrees_are_not() {
    let r = Repo::with(&[
        ("package.json", "{}"),
        ("a.ts", "export function run(x: number) { return x }\n"),
        (".tools/b.ts", "import { run } from '../a'\nrun(1)\n"),
    ]);
    r.git(&["worktree", "add", "-q", ".trees/other"]);
    r.edit("a.ts", "run(x", "walk(x");
    let t = r.check();
    assert!(t.contains(".tools/b.ts:2") || t.contains(".tools/b.ts:1"), "{t}");
    assert!(!t.contains(".trees") && !t.contains("only types"), "{t}");
}

const REACT: &str = "export = React;\nexport as namespace React;\ndeclare namespace React {\n  type ReactNode = string | number | ReactElement | null | undefined;\n  interface ReactElement { type: any; props: any }\n  interface Attributes { key?: string | number | null }\n  interface RefObject<T> { current: T | null }\n  interface FunctionComponent<P = {}> { (props: P): ReactNode; displayName?: string }\n  type FC<P = {}> = FunctionComponent<P>;\n  interface NamedExoticComponent<P = {}> { (props: P): ReactNode; displayName?: string }\n  function memo<P extends object>(c: FunctionComponent<P>): NamedExoticComponent<P>;\n  function forwardRef<T, P = {}>(render: (props: P, ref: RefObject<T>) => ReactNode): NamedExoticComponent<P & { ref?: RefObject<T> }>;\n  interface MouseEvent<T = Element> { currentTarget: T; clientX: number }\n  interface HTMLAttributes<T> { className?: string; children?: ReactNode; onClick?: (event: MouseEvent<T>) => void }\n  interface ButtonHTMLAttributes<T> extends HTMLAttributes<T> { disabled?: boolean }\n  namespace JSX {\n    type ElementType = any;\n    interface Element extends ReactElement {}\n    interface IntrinsicAttributes extends Attributes {}\n    interface ElementChildrenAttribute { children: {} }\n    interface IntrinsicElements { button: ButtonHTMLAttributes<HTMLButtonElement>; div: HTMLAttributes<HTMLDivElement> }\n  }\n}\n";
const REACT_JSX: &str = "import * as React from './';\nexport namespace JSX {\n  type ElementType = React.JSX.ElementType;\n  interface Element extends React.JSX.Element {}\n  interface IntrinsicAttributes extends React.JSX.IntrinsicAttributes {}\n  interface ElementChildrenAttribute extends React.JSX.ElementChildrenAttribute {}\n  interface IntrinsicElements extends React.JSX.IntrinsicElements {}\n}\nexport function jsx(type: any, props: unknown, key?: string): React.ReactElement;\n";

fn react(files: &[(&str, &str)]) -> Repo {
    let mut all = vec![
        ("package.json", r#"{ "dependencies": { "react": "19" } }"#),
        (
            "tsconfig.json",
            r#"{ "compilerOptions": { "jsx": "react-jsx", "strict": true, "module": "esnext", "moduleResolution": "bundler" } }"#,
        ),
        (".gitignore", "node_modules\n"),
        (
            "node_modules/react/package.json",
            r#"{ "name": "react", "version": "19.0.0", "types": "index.d.ts", "exports": { ".": { "types": "./index.d.ts" }, "./jsx-runtime": { "types": "./jsx-runtime.d.ts" } } }"#,
        ),
        ("node_modules/react/index.d.ts", REACT),
        ("node_modules/react/jsx-runtime.d.ts", REACT_JSX),
    ];
    all.extend(files);
    Repo::with(&all)
}

const CARD: &[(&str, &str)] = &[
    (
        "src/card.tsx",
        "import { memo, forwardRef } from 'react'\nexport interface User { name: string; age: number }\nexport interface CardProps {\n  user: User\n  onPick?: (user: User) => void\n}\nexport function Card({ user, onPick }: CardProps) {\n  return <button onClick={(e) => { e.clientX; onPick?.(user) }}>{user.name}</button>\n}\nexport const Quick = memo(Card)\nexport const Held = forwardRef<HTMLButtonElement, CardProps>((props, ref) => <div>{props.user.name}</div>)\n",
    ),
    (
        "src/page.tsx",
        "import { Card, Held, Quick, type User } from './card'\nexport const Page = ({ user }: { user: User }) => (\n  <div className=\"p\">\n    <Card key=\"1\" user={user} onPick={(u) => u.age} />\n    <Quick key=\"2\" user={user} data-x=\"1\" />\n    <Held\n      user={user}\n    />\n  </div>\n)\n",
    ),
];

/// A component's attributes are its arguments, however it is wrapped.
#[test]
fn react_props_are_followed() {
    let r = react(CARD);
    quiet(&r.check());
    r.edit("src/card.tsx", "  onPick?:", "  size: number\n  onPick?:");
    let t = r.check();
    for line in [4, 5, 6] {
        assert!(t.contains(&format!("src/page.tsx:{line}")), "a new required prop, line {line}:\n{t}");
    }
    r.git(&["checkout", "-q", "src"]);
    r.edit("src/card.tsx", "  user: User\n", "  person: User\n");
    r.edit("src/card.tsx", "{ user, onPick }", "{ person: user, onPick }");
    r.edit("src/card.tsx", "props.user", "props.person");
    let t = r.check();
    for line in [4, 5] {
        assert!(t.contains(&format!("src/page.tsx:{line}")), "a renamed prop, line {line}:\n{t}");
    }
    assert!(!t.contains("`data-x`") && !t.contains("`key`"), "{t}");
}

/// What a callback is given comes from the component it is handed to.
#[test]
fn react_callbacks_know_their_arguments() {
    let r = react(CARD);
    r.edit("src/page.tsx", "u.age", "u.years");
    r.edit("src/card.tsx", "e.clientX", "e.clientQ");
    let t = r.check();
    let s = section(&t, "NO SUCH MEMBER");
    assert!(s.contains("years") && s.contains("clientQ"), "{t}");
    r.git(&["checkout", "-q", "src"]);
    r.edit("src/page.tsx", "<Card key=\"1\"", "<Card key=\"1\" colour=\"red\"");
    let t = r.check();
    assert!(t.contains("colour") && t.contains("src/page.tsx:4"), "{t}");
}

/// Types that only show once several members of one argument are read together.
#[test]
fn typescript_infers_across_members() {
    let r = Repo::with(&[
        ("package.json", "{}"),
        (
            "q.ts",
            "export interface User { name: string }\nexport interface Options<A, D = A> { fetch: () => A | Promise<A>; select?: (data: A) => D; done?: (data: D) => void }\nexport declare function query<A, D = A>(o: Options<A, D>): { data: D }\nexport async function load(): Promise<User> { return { name: 'x' } }\n",
        ),
        (
            "a.ts",
            "import { load, query, type User } from './q'\nexport const one = query({ fetch: load }).data.name\nexport const two = query({ fetch: load, select: (u) => ({ long: u.name.length }), done: (d) => d.long }).data.long\nexport const sum = [{ name: 'a' }].reduce<Record<string, User>>((all, u) => { all[u.name] = u; return all }, {})\nexport function split({ name, ...rest }: { name: string; size: number }, [first, ...more]: string[]) { return rest.size + more.length + first.length + name.length }\nexport const caught = async () => { const e = await load().catch((x: Error) => x); return 'message' in e ? e.message : e.name }\n",
        ),
    ]);
    quiet(&r.check());
    r.edit("a.ts", "fetch: load }).data.name", "fetch: load }).data.nick");
    r.edit("a.ts", "u.name.length", "u.nick.length");
    r.edit("a.ts", ".data.long", ".data.short");
    r.edit("a.ts", "rest.size", "rest.name");
    let t = r.check();
    let s = section(&t, "NO SUCH MEMBER");
    for (name, line) in [("nick", 2), ("nick", 3), ("short", 3)] {
        assert!(s.contains(name) && s.contains(&format!("a.ts:{line}")), "{name} {line}:\n{t}");
    }
}

/// Files that opt out of type checking are left alone, and a class may use one name twice.
#[test]
fn typescript_leaves_unchecked_files_alone() {
    let r = Repo::with(&[
        ("package.json", "{}"),
        ("a.ts", "export class Box { static of() { return new Box() } of(n: number) { return n } }\n"),
        ("b.ts", "import { Box } from './a'\nexport const n = Box.of().of(1)\n"),
    ]);
    r.write("c.ts", "// @ts-nocheck\nimport { Box } from './a'\nBox.of().gone()\n");
    quiet(&r.check());
    r.write("c.ts", "import { Box } from './a'\nBox.of().gone()\n");
    let t = r.check();
    assert!(section(&t, "NO SUCH MEMBER").contains("gone"), "{t}");
}

/// `atom(1)` is not `atom(read)`, however many signatures there are.
#[test]
fn typescript_picks_the_signature_a_plain_value_fits() {
    let r = Repo::with(&[
        ("package.json", "{}"),
        (
            "a.ts",
            "export type Read<V> = (get: number) => V\nexport interface Atom<V> { read: Read<V> }\nexport interface Writable<V> extends Atom<V> { write: (v: V) => void }\nexport function atom<V>(read: Read<V>): Atom<V>\nexport function atom<V>(first: V): Writable<V>\nexport function atom(x: any): any { return x }\nexport function set<V>(a: Writable<V>, v: V) { a.write(v) }\ntype Maybe<C extends ((v: number) => number) | undefined> = { name: string } & (C extends undefined ? { cb?: undefined } : { cb: C })\nexport declare function build<C extends ((v: number) => number) | undefined>(o: Maybe<C>): string\n",
        ),
        (
            "b.ts",
            "import { atom, build, set } from './a'\nconst n = atom(1)\nset(n, 2)\nn.write(3)\nexport const done = build({ name: 'x' })\n",
        ),
    ]);
    r.write("c.ts", "import { atom, build, set } from './a'\nconst n = atom(-1 * 2)\nset(n, 2)\nn.write(3)\nbuild({ name: 'y' })\n");
    quiet(&r.check());
    r.write("c.ts", "import { atom } from './a'\natom(1).written\natom((g) => g + 1).write\n");
    let t = r.check();
    let s = section(&t, "NO SUCH MEMBER");
    assert!(s.contains("c.ts:2") && s.contains("c.ts:3"), "{t}");
}

/// What a library's side file adds to its own module counts.
#[test]
fn typescript_follows_what_a_library_adds_to_itself() {
    let r = Repo::with(&[
        ("package.json", "{}"),
        (".gitignore", "node_modules\n"),
        (
            "node_modules/tst/package.json",
            r#"{ "name": "tst", "types": "./dist/index.d.ts", "exports": { ".": { "types": "./dist/index.d.ts" } } }"#,
        ),
        (
            "node_modules/tst/dist/core.d.ts",
            "interface Expect { (x: unknown): void; any(): void }\ndeclare const expect: Expect;\nexport { Expect, expect };\n",
        ),
        (
            "node_modules/tst/dist/more.d.ts",
            "import { Expect } from './core.js';\ndeclare function task(): Expect;\ndeclare module \"tst\" {\n\tinterface Expect {\n\t\tsoft(): void\n\t}\n}\nexport { task as t };\n",
        ),
        ("node_modules/tst/dist/index.d.ts", "import { t as task } from './more.js';\nexport { Expect, expect } from './core.js';\n"),
        ("a.ts", "import { expect } from 'tst'\nexpect.any()\n"),
    ]);
    r.edit("a.ts", "expect.any()", "expect.any()\nexpect.soft()\nexpect.hard()");
    let t = r.check();
    let s = section(&t, "NO SUCH MEMBER");
    assert!(s.contains("a.ts:4") && !s.contains("a.ts:3"), "{t}");
}

/// Names in a class body, in the first loop of a comprehension, and as type parameters.
#[test]
fn python_scopes() {
    let r = Repo::with(&[("app/__init__.py", ""), ("app/m.py", "X = 1\n")]);
    r.write(
        "app/n.py",
        "import enum\nfrom app import __doc__\nfrom app.m import X\n\n\nclass Box:\n    COLOURS = {'a': 1}\n    NAMES = {k: X for k in COLOURS}\n\n    class Inner:\n        pass\n\n    class More(Inner):\n        pass\n\n\nE = enum.Enum('E', 'a b')\nprint(E.a, __doc__)\n",
    );
    quiet(&r.check());
    r.write("app/n.py", "class Box:\n    COLOURS = [1]\n    BAD = [COLOURS for k in COLOURS]\n");
    let t = r.check();
    assert!(t.contains("app/n.py:3"), "{t}");
}

/// `x[-1]` and `x[1:]` of a class that says what each gives, and a package that shares its name.
#[test]
fn python_subscripts_and_shared_packages() {
    let r = Repo::with(&[
        ("pyproject.toml", "[project]\nname = 'acme'\n"),
        (
            "src/acme/tools/a.py",
            "from __future__ import annotations\nfrom typing import overload\n\n\nclass Entry:\n    line = 1\n\n\nclass Trace:\n    @overload\n    def __getitem__(self, key: int) -> Entry: ...\n    @overload\n    def __getitem__(self, key: slice) -> Trace: ...\n    def __getitem__(self, key):\n        return self\n\n    def cut(self):\n        return self\n",
        ),
        ("src/acme/json/util.py", "def load():\n    return 1\n"),
        (
            "src/acme/b.py",
            "import json\nfrom acme.tools.a import Trace\n\n\ndef run(t: Trace):\n    return json.dumps(t[-1].line), t[1:].cut()\n",
        ),
    ]);
    r.edit("src/acme/b.py", "import json\n", "import json\nfrom acme.core import thing\n");
    quiet(&r.check());
    r.edit("src/acme/b.py", "t[-1].line", "t[-1].cut");
    let t = r.check();
    assert!(section(&t, "NO SUCH MEMBER").contains("cut"), "{t}");
}

/// Named types over interfaces and structs, `new` of a value, and type parameters read off methods.
#[test]
fn go_named_types_and_methods() {
    if !go_is_here() {
        return;
    }
    let r = Repo::with(&[
        ("go.mod", "module x\n\ngo 1.24\n"),
        (
            "a.go",
            "package x\n\nimport \"io\"\n\ntype Ctx interface{ Path() string }\n\ntype App struct{}\n\nfunc (a *App) Acquire() Ctx { return nil }\n\ntype Pool[C any] interface{ Acquire() C }\n\nfunc Take[C any](p Pool[C]) C { return p.Acquire() }\n\ntype failed error\n\ntype first struct{ io.Reader }\n\ntype second first\n",
        ),
        ("b.go", "package x\n\nfunc path() string { return Take(&App{}).Path() }\n"),
    ]);
    r.write(
        "c.go",
        "package x\n\nimport \"io\"\n\ntype holder struct {\n\terr error\n\tname *string\n}\n\nfunc keep(m any, r io.Reader) (holder, io.Reader) {\n\th := holder{}\n\tother := struct{ name string }{\"n\"}\n\tswitch m := m.(type) {\n\tcase failed:\n\t\th.err = m\n\t}\n\th.name = new(other.name)\n\treturn h, second{r}\n}\n",
    );
    quiet(&r.check());
    r.edit("a.go", "Path() string", "Route() string");
    let t = r.check();
    assert!(t.contains("b.go:3"), "{t}");
}

/// What is passed by name decides between signatures too; and other things pyright accepts.
#[test]
fn python_calls_that_say_which_signature() {
    let lib = "from typing import Any, Literal, overload\n\n\nclass Flat:\n    flat = 1\n\n\nclass Deep(Flat):\n    deep = 1\n\n\n@overload\ndef add(*args: Any, kind: Literal[\"3d\"], **kw: Any) -> Deep: ...\n@overload\ndef add(n: Literal[1] = ..., *, one: Literal[True] = ..., **kw: Any) -> Flat: ...\n@overload\ndef add(n: int = ..., *, one: Literal[False], **kw: Any) -> list[Flat]: ...\n@overload\ndef add(n: int = ..., **kw: Any) -> Any: ...\ndef add(*args: Any, **kw: Any) -> Any:\n    return args\n\n\ndef fill(x: Any, kw: Any) -> None: ...\n\n\nclass Slotted:\n    __slots__ = (\"left\", \"right\")\n\n    def __init__(self, **kw: Any) -> None:\n        fill(self, kw)\n\n\nclass Message:\n    text = \"\"\n\n\nclass Socket(dict[str, int]):\n    def __aiter__(self) -> \"Socket\":\n        return self\n\n    async def __anext__(self) -> Message:\n        return Message()\n";
    let good = "from lib import Deep, Flat, Message, Slotted, Socket, add\n\nadd(111, kind=\"3d\").deep\nadd(1).flat\nadd().flat\nadd(2).whatever\nadd(2, one=False).append(Flat())\ns = Slotted(left=1)\ns.left\n\n\nasync def read(w: Socket, d: Deep):\n    async for m in w:\n        m.text\n    assert isinstance(d, Flat)\n    d.deep\n";
    let r = Repo::with(&[("lib.py", lib), ("use.py", good)]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    for line in ["add(111, kind=\"3d\").nothing", "add(1).nothing", "add(2, one=False).nothing", "s.nothing"] {
        r.write("use.py", &format!("{good}\n\n{line}\n"));
        let said = change::audit(&project::load(&r.0, None));
        assert!(said.len() == 1 && said[0].contains("nothing"), "{line}: {said:?}");
    }
}

/// `type Config = Base` and `func (*Config) Check()`: it is `Base` that has `Check`.
#[test]
fn go_methods_on_an_alias() {
    let r = Repo::with(&[
        ("go.mod", "module x\n\ngo 1.24\n"),
        ("base.go", "package x\n\ntype Base struct{ n int }\n\ntype Here = Base\n\nfunc (h *Here) Near() {}\n\ntype Config = Base\n"),
        ("more.go", "package x\n\nfunc (c *Config) Check() error { return nil }\n"),
        ("use.go", "package x\n\ntype checker interface{ Check() error }\n\nfunc run(b *Base) checker {\n\tb.Near()\n\treturn b\n}\n"),
        ("fast.go", "//go:build fast\n\npackage x\n\nfunc pick(n int) int { return n }\n"),
        ("slow.go", "//go:build !fast\n\npackage x\n\nfunc pick() int { return 0 }\n"),
        ("fast_use.go", "//go:build fast\n\npackage x\n\nvar _ = pick(1)\n"),
    ]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    r.edit("more.go", "Check()", "Verify()");
    let t = r.check();
    assert!(t.contains("use.go:7") && t.contains("Check"), "{t}");
}

/// A file for a later Go than the one in use is not part of the build.
#[test]
fn go_files_for_a_later_go() {
    let r = Repo::with(&[
        ("go.mod", "module x\n\ngo 1.24\n"),
        ("new.go", "//go:build go1.999\n\npackage x\n\nfunc pick() (int, error) { return 0, nil }\n"),
        ("old.go", "//go:build !go1.999\n\npackage x\n\nfunc pick() int { return 0 }\n"),
        ("use.go", "package x\n\nfunc one() int {\n\tn := pick()\n\treturn n\n}\n"),
        ("new_use.go", "//go:build go1.999\n\npackage x\n\nfunc two() int {\n\tn, _ := pick()\n\treturn n\n}\n"),
    ]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    r.edit("old.go", "() int { return 0 }", "() (int, int) { return 0, 0 }");
    let t = r.check();
    assert!(t.contains("DO NOT FIT: 1 place\n") && t.contains("    use.go:4"), "{t}");
}

/// A library's function with several signatures: only what is wrong under all of them is wrong.
#[test]
fn typescript_weighs_every_signature_that_may_apply() {
    let r = Repo::with(&[
        ("tsconfig.json", "{\"compilerOptions\":{\"strict\":true}}"),
        ("package.json", "{\"name\":\"x\",\"dependencies\":{\"lib\":\"1\"}}"),
        (".gitignore", "node_modules\n"),
        ("node_modules/lib/package.json", "{\"name\":\"lib\",\"version\":\"1.0.0\",\"types\":\"i.d.ts\"}"),
        (
            "node_modules/lib/i.d.ts",
            "export interface Once { body: string }\nexport interface Stream { each: number }\nexport declare class Later<T> extends Promise<T> { asText(): string }\nexport declare function send(o: { size: number; stream?: false }): Later<Once>;\nexport declare function send(o: { size: number; stream: true }): Later<Stream>;\nexport interface Ref<T> { current: T }\nexport declare function ref<T>(v: T): Ref<T>;\nexport declare function ref<T>(v: T | null): Ref<T | null>;\n",
        ),
        (
            "src/a.ts",
            "import { ref, send } from 'lib';\n\ninterface Page { size: number; title: string }\n\ninterface Options {\n  deep: boolean;\n}\n\nexport function wants(p: { page?: Page }, o: Options) {\n  return [p, o.deep];\n}\n\nexport async function run(size: number, page: Page | undefined) {\n  const r = await send({ size });\n  const seen = ref<Page>({ size, title: '' });\n  wants({ page: page && { size: page.size, title: '' } }, { deep: true });\n  return [r.body, seen.current.title, /a/.test(r.body)];\n}\n",
        ),
    ]);
    r.edit("src/a.ts", "return [r", "return [size, r");
    quiet(&r.check());
    r.edit("src/a.ts", "r.body, seen.current.title", "r.boddy, seen.current.titel");
    r.edit("src/a.ts", "/a/.test", "/a/.tset");
    r.edit("src/a.ts", "  deep: boolean;\n", "");
    let t = r.check();
    let s = section(&t, "NO SUCH MEMBER");
    for n in ["boddy", "titel", "tset", "deep"] {
        assert!(t.contains(n), "{n}: {s} {t}");
    }
}

/// Fixtures asked for by an annotated parameter, those that run for every test, decorators and defaults.
#[test]
fn python_tests_behind_fixtures_and_defaults() {
    let r = Repo::with(&[
        ("app/__init__.py", ""),
        ("app/store.py", "class Store:\n    def open(self):\n        return 1\n\n    def close(self):\n        return 2\n"),
        (
            "app/cli.py",
            "def shout(x):\n    return x\n\n\ndef quiet(x):\n    return x\n\n\ndef option(callback):\n    return lambda f: f\n\n\n@option(callback=shout)\ndef main(how=quiet):\n    return how(1)\n",
        ),
        (
            "tests/conftest.py",
            "import pytest\nfrom app.store import Store\n\n\n@pytest.fixture\ndef store() -> Store:\n    s = Store()\n    s.open()\n    return s\n\n\n@pytest.fixture(autouse=True)\ndef tidy():\n    yield\n    Store().close()\n",
        ),
        ("tests/test_a.py", "from app.store import Store\n\n\ndef test_a(store: Store) -> None:\n    assert store\n"),
        ("tests/test_b.py", "from app.cli import main\n\n\ndef test_b():\n    assert main()\n"),
    ]);
    r.edit("app/store.py", "return 1", "return 3");
    let t = r.check();
    assert!(section(&t, "TESTS TO RUN").contains("tests/test_a.py") && !section(&t, "TESTS TO RUN").contains("test_b"), "{t}");
    r.edit("app/store.py", "return 2", "return 4");
    let t = r.check();
    assert!(t.contains("tidy") && t.contains("tests/test_b.py"), "{t}");
    r.edit("app/store.py", "return 3", "return 1");
    r.edit("app/store.py", "return 4", "return 2");
    for (from, to) in
        [("def shout(x):\n    return x", "def shout(x):\n    return -x"), ("def quiet(x):\n    return x", "def quiet(x):\n    return -x")]
    {
        r.edit("app/cli.py", from, to);
        let t = r.check();
        assert!(section(&t, "TESTS TO RUN").contains("tests/test_b.py"), "{t}");
        r.edit("app/cli.py", to, from);
    }
}

/// A package of the repository that was never built is still its source.
#[test]
fn typescript_finds_the_source_behind_an_unbuilt_package() {
    let r = Repo::with(&[
        ("package.json", "{\"name\":\"root\",\"private\":true,\"workspaces\":[\"packages/*\"]}"),
        (
            "packages/kit/package.json",
            "{\"name\":\"@x/kit\",\"exports\":{\".\":{\"react-server\":\"./dist/main/server.mjs\",\"import\":{\"types\":\"./dist/main/index.d.mts\",\"default\":\"./dist/main/index.mjs\"}},\"./parts/*\":\"./dist/bits/*.js\"}}",
        ),
        ("packages/kit/src/main/index.ts", "export function open(a: string) {\n  return a;\n}\n"),
        ("packages/kit/src/main/server.ts", "export const only = 1;\n"),
        ("packages/kit/src/bits/one.ts", "export function part(a: string) {\n  return a;\n}\n"),
        ("packages/app/package.json", "{\"name\":\"@x/app\"}"),
        (
            "packages/app/src/a.ts",
            "import { open } from '@x/kit';\nimport { part } from '@x/kit/parts/one';\n\nexport const a = open(part('x'));\n",
        ),
    ]);
    r.edit("packages/kit/src/main/index.ts", "a: string", "a: string, b: string");
    r.edit("packages/kit/src/bits/one.ts", "part", "piece");
    let t = r.check();
    assert!(section(&t, "WRONG ARGUMENTS").contains("packages/app/src/a.ts") || t.matches("packages/app/src/a.ts").count() > 1, "{t}");
    assert!(t.contains("part"), "{t}");
}

/// Two things of one name, and names a Go function never uses.
#[test]
fn names_declared_twice_and_never_used() {
    let r = Repo::with(&[
        ("go.mod", "module x.org/m\n\ngo 1.22\n"),
        (
            "a.go",
            "package m\n\nimport \"fmt\"\n\ntype T struct{}\n\nfunc (t T) Show() (n int, err error) {\n\tn, m := 1, 2\n\tm += n\n\tfmt.Println(m)\n\treturn\n}\n",
        ),
        ("b_windows.go", "package m\n\nfunc onlyThere() {}\n"),
        ("b_plan9.go", "package m\n\nfunc onlyThere() {}\n"),
        (
            "a.ts",
            "export function one(a: string): void;\nexport function one(a: number): void;\nexport function one(a: unknown) {}\nexport interface I { a: 1 }\nexport interface I { b: 1 }\n",
        ),
        (
            "a.py",
            "class A:\n    @property\n    def x(self):\n        return 1\n\n    @x.setter\n    def x(self, v):\n        pass\n\n    def test_a(self):\n        pass\n",
        ),
    ]);
    r.edit("a.py", "        return 1", "        return 2");
    r.edit("a.go", "1, 2", "3, 4");
    let t = r.check();
    assert!(t.contains("Nothing broken"), "{t}");
    r.write("c.go", "package m\n\nimport \"os\"\n\nfunc (T) Show() {}\n\nfunc two() {\n\tx := 1\n\tx = 2\n}\n");
    r.edit("a.ts", "export interface I { a", "export const k = 1;\nexport class k {}\nexport interface I { a");
    r.edit("a.py", "    def test_a", "    def test_a(self):\n        assert 1\n\n    def test_a");
    let t = r.check();
    let twice = section(&t, "DECLARED TWICE");
    assert!(twice.contains("c.go:5") && twice.contains("a.go:7") && twice.contains("a.ts:5") && twice.contains("a.py:13"), "{t}");
    let unused = section(&t, "NOT USED");
    assert!(unused.contains("c.go:3") && unused.contains("c.go:8") && !unused.contains("a.go"), "{t}");
}

/// What is no mistake of the change: files git keeps although a rule ignores them,
/// methods of another system, defaults of modules that are not ES ones, `as const`,
/// an example that runs on the published package.
#[test]
fn quiet_on_what_working_projects_do() {
    let r = Repo::with(&[
        ("go.mod", "module x.org/m\n\ngo 1.22\n"),
        ("gh/a.go", "package gh\n\nfunc A() {}\n"),
        ("t.go", "package m\n\ntype P struct{}\n\nfunc (p P) run() { p.size() }\n"),
        ("z_all.go", "//go:build darwin || linux || windows\n\npackage m\n\nfunc (p P) size() {}\n"),
        ("package.json", "{\"name\":\"kit\",\"version\":\"3.0.0\",\"exports\":\"./src/kit.ts\"}"),
        ("src/kit.ts", "export const old = 1;\nexport const kept = 1;\n"),
        ("lib/plain.js", "exports.a = 1;\n"),
        ("examples/one/package.json", "{\"name\":\"one\",\"dependencies\":{\"kit\":\"^2.1.0\"}}"),
        ("examples/one/a.ts", "import { old } from 'kit';\nconsole.log(old);\n"),
    ]);
    r.write(".gitignore", "gh\n");
    r.commit();
    r.write("use.go", "package m\n\nimport \"x.org/m/gh\"\n\nfunc use() { gh.A() }\n");
    r.write("a_other.go", "//go:build wasip1 || wasip2\n\npackage m\n\nfunc (p P) size() {}\n");
    r.write("lib/b.mjs", "import plain from './plain.js';\nimport fs from 'node:fs';\nconsole.log(plain, fs);\n");
    r.write("src/c.ts", "export const c = ['x'] as const;\n");
    r.edit("src/kit.ts", "export const old = 1;\n", "");
    let t = r.check();
    assert!(t.contains("Nothing broken"), "{t}");
}

/// Both versions are read as git had them: files behind an alias, and the settings
/// that say what an import means.
#[test]
fn versions_are_not_mixed() {
    let paths = "{\"compilerOptions\":{\"strict\":true,\"paths\":{\"@/*\":[\"./src/*\"]}}}";
    let r = Repo::with(&[
        ("tsconfig.json", paths),
        ("src/lib/store.ts", "export function save(a: string) {\n  return a;\n}\n"),
        ("src/lib/other.ts", "export const other = 1;\n"),
        ("src/setup.ts", "console.log(1);\n"),
        ("node_modules/@types/node/package.json", "{\"name\":\"@types/node\",\"version\":\"1.0.0\",\"types\":\"index.d.ts\"}"),
        ("node_modules/@types/node/index.d.ts", "declare module \"node:fs\" {\n  export function read(): void;\n}\n"),
        ("src/disk.ts", "import { read } from 'node:fs';\nread();\n"),
        ("src/app.ts", "import '@/setup';\nimport { save } from '@/lib/store';\n\nexport const x = save('a');\n"),
        ("go.mod", "module x.org/m\n\ngo 1.22\n\nrequire x.org/far v1.0.0\n"),
        ("a/a.go", "package a\n\nfunc A() {}\n"),
        ("m.go", "package m\n\nimport (\n\t\"x.org/far/b\"\n\t\"x.org/m/a\"\n)\n\nfunc M() { a.A(); b.B() }\n"),
    ]);
    r.write("src/new.ts", "import { save } from '@/lib/stoer';\nimport logo from '@/logo.svg';\nimport { made } from '@/lib/made';\n\nexport const y = save(logo + made);\n");
    r.write(".gitignore", "made.ts\n");
    let t = r.check();
    let bad = section(&t, "BROKEN IMPORTS");
    assert!(bad.contains("src/new.ts:1") && !bad.contains("src/new.ts:2") && !bad.contains("src/new.ts:3"), "{t}");
    std::fs::remove_file(r.0.join("src/new.ts")).unwrap();
    std::fs::remove_file(r.0.join("src/lib/store.ts")).unwrap();
    std::fs::remove_file(r.0.join("src/setup.ts")).unwrap();
    let t = r.check();
    assert!(section(&t, "BROKEN").contains("src/app.ts:2") && section(&t, "BROKEN IMPORTS").contains("src/app.ts:1"), "{t}");
    r.git(&["checkout", "-q", "--", "."]);
    r.edit("tsconfig.json", "@/*", "~/*");
    r.edit("go.mod", "x.org/m", "x.org/n");
    let t = r.check();
    assert!(section(&t, "BROKEN").contains("src/app.ts:2"), "{t}");
    let bad = section(&t, "BROKEN IMPORTS");
    assert!(bad.contains("m.go:5") && !bad.contains("m.go:4") && !t.contains("src/disk.ts"), "{t}");
}

/// Code nested deeper than any stack is still only code.
#[test]
fn deep_nesting_is_survived() {
    let deep = |n: usize| format!("{}1{}", "(".repeat(n), ")".repeat(n));
    let r = Repo::with(&[
        ("a.ts", &format!("export const a = {};\n", deep(100_000))),
        ("b.py", &format!("b = {}\n", deep(100_000))),
        ("c.go", &format!("package c\n\nvar c = {}\n", deep(100_000))),
        ("d.ts", "export const d = 1;\n"),
        ("e.ts", "import { d } from './d';\nconsole.log(d);\n"),
    ]);
    r.edit("d.ts", "const d", "const dd");
    let t = r.check();
    assert!(section(&t, "BROKEN").contains("e.ts:1"), "{t}");
}

/// What was broken before the session is not its fault.
#[test]
fn the_hook_knows_what_was_broken_before() {
    let r = Repo::new();
    let session = format!("before-{}", std::process::id());
    let event = |name: &str, file: &str| {
        let input = serde_json::json!({ "cwd": r.0, "session_id": session, "hook_event_name": name, "tool_input": { "file_path": r.0.join(file) } });
        hook::run(&input.to_string())
    };
    r.edit("src/app.ts", "helper(3)", "helperr(3)");
    assert_eq!(event("SessionStart", ""), None);
    r.edit("src/store.ts", "n * 2", "n * 3");
    assert_eq!(event("PostToolUse", "src/store.ts"), None);
    assert_eq!(event("Stop", ""), None);
    r.edit("src/app.ts", "store.save", "store.saave");
    let said = event("PostToolUse", "src/app.ts").unwrap();
    assert!(said.contains("saave") && !said.contains("helperr is"), "{said}");
    let said = event("Stop", "").unwrap();
    assert!(said.contains("saave") && !said.contains("`helperr`"), "{said}");
    let _ = std::fs::remove_file(std::env::temp_dir().join(format!("codescope-{session}.json")));
}

/// One session of an agent, as Claude Code tells the hook of it.
struct Talk<'r>(&'r Repo, String);

impl Drop for Talk<'_> {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(std::env::temp_dir().join(format!("codescope-{}.json", self.1)));
    }
}

impl Talk<'_> {
    fn new<'r>(r: &'r Repo, name: &str) -> Talk<'r> {
        Talk(r, format!("{name}-{}", std::process::id()))
    }

    fn say(&self, mut v: serde_json::Value) -> Option<String> {
        v["session_id"] = self.1.as_str().into();
        v["cwd"] = self.0.0.to_str().unwrap().into();
        hook::run(&v.to_string())
    }

    fn start(&self, source: &str) {
        assert_eq!(self.say(serde_json::json!({ "hook_event_name": "SessionStart", "source": source })), None);
    }

    fn prompt(&self) {
        assert_eq!(self.say(serde_json::json!({ "hook_event_name": "UserPromptSubmit", "prompt": "go on" })), None);
    }

    fn shell(&self) -> Option<String> {
        self.say(serde_json::json!({ "hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": { "command": "sed" }, "tool_response": { "stdout": "" } }))
    }

    fn edited(&self, file: &str) -> Option<String> {
        let input = serde_json::json!({ "file_path": self.0.0.join(file) });
        self.say(serde_json::json!({ "hook_event_name": "PostToolUse", "tool_name": "Edit", "tool_input": input }))
    }

    fn stop(&self) -> Option<String> {
        self.say(serde_json::json!({ "hook_event_name": "Stop", "stop_hook_active": false, "background_tasks": [] }))
    }
}

#[test]
fn the_hook_sees_what_a_command_broke() {
    let r = Repo::new();
    let t = Talk::new(&r, "shell");
    t.start("startup");
    assert_eq!(t.shell(), None);
    r.edit("src/store.ts", "save(id", "store(id");
    let said = t.shell().unwrap();
    assert!(said.contains("src/app.ts:4") && said.contains("after this command"), "{said}");
    assert_eq!(t.shell(), None, "already said");
    assert!(t.stop().unwrap().contains("\"block\""));
    r.undo();
    assert_eq!(t.stop(), None);
    // A command that failed, one that ran in the background, and one that also made a commit.
    r.edit("src/store.ts", "save(id", "store(id");
    let failed = serde_json::json!({ "hook_event_name": "PostToolUseFailure", "tool_name": "Bash", "tool_input": { "command": "x" }, "error": "Exit code 1" });
    assert!(t.say(failed).unwrap().contains("\"PostToolUseFailure\""));
    r.undo();
    r.edit("src/store.ts", "save(id", "store(id");
    assert!(t.stop().unwrap().contains("src/app.ts:4"));
    r.commit();
    assert!(t.stop().unwrap().contains("src/app.ts:4"), "a commit mends nothing");
    // What it was asked after that starts from what is there.
    t.prompt();
    assert_eq!(t.stop(), None);
}

#[test]
fn the_hook_blames_nobody_for_what_others_broke() {
    let r = Repo::new();
    let t = Talk::new(&r, "resume");
    t.start("startup");
    r.edit("src/store.ts", "save(id", "store(id");
    t.start("resume");
    r.edit("src/index.ts", "export * from './store'\n", "export * from './store'\nexport const more = 1\n");
    assert_eq!(t.edited("src/index.ts"), None);
    assert_eq!(t.stop(), None);
    // Its own stays its own when the session goes on, and so does the user's.
    r.edit("src/app.ts", "helper(3)", "helperr(3)");
    assert!(t.edited("src/app.ts").unwrap().contains("helperr"));
    t.start("resume");
    let said = t.stop().unwrap();
    assert!(said.contains("helperr") && !said.contains("store.save"), "{said}");
    r.undo();
    t.prompt();
    // By hand between two turns, of which the second does nothing.
    r.edit("src/store.ts", "save(id", "store(id");
    t.prompt();
    assert_eq!(t.stop(), None);
    // While the conversation is made shorter the work goes on.
    r.undo();
    t.prompt();
    r.edit("src/store.ts", "save(id", "store(id");
    t.start("compact");
    assert!(t.stop().is_some());
}

#[test]
fn a_hook_put_in_during_the_work_starts_from_what_is_there() {
    let r = Repo::new();
    r.edit("src/store.ts", "save(id", "store(id");
    r.edit("src/index.ts", "export * from './store'\n", "export * from './store'\nexport const more = 1\n");
    let t = Talk::new(&r, "late");
    assert_eq!(t.edited("src/index.ts"), None, "somebody else's");
    assert_eq!(t.stop(), None);
    let own = Talk::new(&r, "own");
    assert!(own.edited("src/store.ts").unwrap().contains("src/app.ts:4"), "the edited file did it");
    let shell = Talk::new(&r, "late-shell");
    assert_eq!(shell.shell(), None);
    // Claude Code may say which files a command changed.
    let told = Talk::new(&r, "told");
    let diff = serde_json::json!({ "bashEditDiff": { "changedFiles": [r.0.join("src/store.ts")] } });
    let v = serde_json::json!({ "hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_input": { "command": "x" }, "tool_response": diff });
    assert!(told.say(v).is_some());
}

#[test]
fn the_hook_waits_for_agents_still_at_work() {
    let r = Repo::new();
    let t = Talk::new(&r, "busy");
    t.start("startup");
    r.edit("src/store.ts", "save(id", "store(id");
    let stop = |kind: &str| {
        let tasks = serde_json::json!([{ "id": "1", "type": kind, "status": "running" }]);
        t.say(serde_json::json!({ "hook_event_name": "Stop", "background_tasks": tasks }))
    };
    assert_eq!(stop("subagent"), None);
    assert!(stop("shell").is_some(), "a server may run for ever");
}

#[test]
fn a_file_that_was_not_read_is_named() {
    let big = format!("export function f() {{ return 1 }}\n//{}\n", "x".repeat(2_100_000));
    let r =
        Repo::with(&[("big.ts", &big), ("b.ts", "import { f } from './big'\nexport const x = f()\n"), ("dist/out.js", "exports.a = 1\n")]);
    r.edit("big.ts", "function f", "function g");
    let t = r.check();
    assert!(t.lines().next().unwrap().contains("NOT READ, though changed: big.ts (over 2 MB)"), "{t}");
    assert!(!t.contains("Nothing changed") && !t.contains("Nothing broken"), "{t}");
    r.edit("dist/out.js", "a = 1", "b = 1");
    assert!(r.check().contains("dist/out.js (in a folder for built or installed code)"), "{}", r.check());
}

#[test]
fn a_staged_version_that_differs_is_named() {
    let r = Repo::new();
    r.edit("src/store.ts", "save(id", "store(id");
    r.git(&["add", "."]);
    r.edit("src/store.ts", "store(id", "save(id");
    let t = r.check();
    assert!(t.contains("Staged with other contents than on disk: src/store.ts"), "{t}");
}

#[test]
fn certain_things_are_not_doubted_and_the_program_comes_before_its_tests() {
    let r = Repo::new();
    r.write(
        "atest/early.test.ts",
        "import { test } from 'vitest'\nimport { helper } from '../src/store'\ntest('x', () => { helper(1) })\n",
    );
    r.commit();
    r.edit("src/store.ts", "function helper", "function helped");
    r.edit("src/store.ts", "helper(this", "helped(this");
    let t = section(&r.check(), "BROKEN");
    assert!(t.find("src/app.ts").unwrap() < t.find("atest/early").unwrap(), "{t}");

    let r = Repo::with(&[
        ("a.py", "class A:\n    def save(self):\n        return 1\n"),
        ("b.py", "from a import A\n\ndef both(x):\n    return A().save() + x.save()\n\ndef one(x):\n    return x.save()\n"),
    ]);
    r.edit("a.py", "def save", "def store");
    let t = r.check();
    assert!(section(&t, "BROKEN").contains("b.py:4"), "{t}");
    let open = section(&t, "NEEDS A LOOK");
    assert!(open.contains("b.py:7") && !open.contains("b.py:4"), "{t}");
}

#[test]
fn the_likeliest_tests_are_few_and_come_with_a_command() {
    let mut files: Vec<(String, String)> = vec![
        ("package.json".into(), r#"{ "devDependencies": { "vitest": "1" } }"#.into()),
        (
            "src/core.ts".into(),
            "export function parseUrl(a: string) { return a }\nexport function other(a: string) { return parseUrl(a) }\n".into(),
        ),
        (
            "test/zz-parse-url.test.ts".into(),
            "import { test } from 'vitest'\nimport { other } from '../src/core'\ntest('one', () => { other('a') })\n".into(),
        ),
    ];
    for i in 0..20 {
        let t =
            format!("import {{ test }} from 'vitest'\nimport {{ parseUrl }} from '../src/core'\ntest('t{i}', () => {{ parseUrl('a') }})\n");
        files.push((format!("test/a{i}.test.ts"), t));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let r = Repo::with(&files);
    r.edit("src/core.ts", "{ return a }", "{ return a + a }");
    let t = section(&r.check(), "TESTS TO RUN: 21 files");
    let lines: Vec<&str> = t.lines().collect();
    assert!(lines[1].contains("zz-parse-url"), "named after what changed\n{t}");
    assert!(lines[9].starts_with("  and 13 more"), "{t}");
    assert!(
        lines.last().unwrap().starts_with("  npx vitest run test/zz-parse-url.test.ts test/a")
            && lines.last().unwrap().matches(".test.ts").count() == 8,
        "{t}"
    );
}

#[test]
fn a_python_project_without_pytest_gets_unittest() {
    let r = Repo::with(&[
        ("lib.py", "def go():\n    return 1\n"),
        ("tests/test_lib.py", "import unittest\nfrom lib import go\n\nclass T(unittest.TestCase):\n    def test_go(self):\n        go()\n"),
    ]);
    r.edit("lib.py", "return 1", "return 2");
    assert!(r.check().contains("python -m unittest tests/test_lib.py"), "{}", r.check());
    r.write("requirements-dev.txt", "pytest\n");
    assert!(r.check().contains("python -m pytest tests/test_lib.py"), "{}", r.check());
}

/// Many keep their home folder in git and ignore everything in it.
#[test]
fn ignore_rules_above_the_repository_do_not_count() {
    let r = Repo::new();
    r.write(".gitignore", "*\n");
    let inner = Repo(r.0.join("inner"));
    inner.write("a.ts", "export const a = 1\n");
    inner.git(&["init", "-q"]);
    assert_eq!(project::load(&inner.0, None).own().len(), 1);
}

#[test]
fn names_mean_what_people_mean() {
    let r = Repo::with(&[
        (
            "J.java",
            "class Service {\n  Service() {}\n  Service(int a) {}\n  Service(int a, int b) {}\n  Service(int a, int b, int c) {}\n  Service(long a, int b, int c, int d) {}\n}\nclass U {\n  Object o = new Service(1);\n}\n",
        ),
        ("lib.py", "def go():\n    return 1\n"),
        ("test_lib.py", "from lib import go\n\ndef test_goes():\n    go()\n"),
        ("res.js", "var res = module.exports = {}\nres.sendIt = function sendIt() {\n  return 1\n}\n"),
        ("sub/in.ts", "export const one = 1\n"),
    ]);
    let p = project::load(&r.0, None);
    let uses = |n: &str| answer::uses_of(&p, n, false);
    assert!(uses("Service").starts_with("J.java:1 Service (class): 1 use"), "{}", uses("Service"));
    assert!(uses("go").contains("go()  in test_goes"), "{}", uses("go"));
    assert!(uses("sendIt").contains(": 0 uses"), "{}", uses("sendIt"));
    assert!(answer::is_missing(&uses("nothing_of_that_name")) && !answer::is_missing(&uses("go")));
    let here = |w: &str| project::from_here(&r.0, &r.0.join("sub"), w);
    assert_eq!(here("../lib.py:go"), "lib.py:go");
    assert_eq!(here("in.ts:1,go"), "sub/in.ts:1,go");
    assert_eq!(here("lib.py Service.x"), "lib.py Service.x");
}

#[test]
fn a_base_that_is_not_there_says_how_to_get_it() {
    let r = Repo::new();
    r.git(&["checkout", "-qb", "feat"]);
    r.edit("src/store.ts", "n * 2", "n * 3");
    r.commit();
    // The full path as Windows says it is nothing git can clone from or to.
    let plain = |p: PathBuf| p.to_str().unwrap().trim_start_matches(r"\\?\").replace('\\', "/");
    let to = PathBuf::from(plain(r.0.join("shallow")));
    let from = format!("file://{}{}", if cfg!(windows) { "/" } else { "" }, plain(r.0.clone()));
    r.git(&["clone", "-q", "--depth", "1", "--branch", "feat", &from, to.to_str().unwrap()]);
    let r2 = Repo(to.clone());
    let why = change::check(&to, Some("origin/main"), None).err().unwrap();
    assert!(why.contains("fetch-depth: 0") && why.contains("git fetch --unshallow"), "{why}");
    // Its tip alone would show the work of others as undone.
    r2.git(&["fetch", "-q", "--depth", "1", "origin", "+main:refs/remotes/origin/main"]);
    assert!(change::check(&to, Some("origin/main"), None).is_err());
    r2.git(&["fetch", "-q", "--unshallow", "origin", "+refs/heads/main:refs/remotes/origin/main"]);
    assert!(answer::check(&change::check(&to, Some("origin/main"), None).unwrap(), false).contains("helper"));
    // A merge names what it merged, as in what GitHub makes of a pull request.
    r.git(&["checkout", "-q", "main"]);
    r.write("later.ts", "export const later = 1\n");
    r.commit();
    r.git(&["checkout", "-qb", "pr"]);
    r.git(&["merge", "-q", "--no-ff", "-m", "m", "feat"]);
    let pr = Repo(PathBuf::from(plain(r.0.join("pr"))));
    r.git(&["clone", "-q", "--depth", "1", "--branch", "pr", &from, pr.0.to_str().unwrap()]);
    pr.git(&["fetch", "-q", "--depth", "1", "origin", "+main:refs/remotes/origin/main"]);
    let t = answer::check(&change::check(&pr.0, Some("origin/main"), None).unwrap(), false);
    assert!(t.contains("helper") && !t.contains("later"), "{t}");
    let empty = Repo(std::env::temp_dir().join(format!("codescope-empty-{}", std::process::id())));
    std::fs::create_dir_all(&empty.0).unwrap();
    empty.git(&["init", "-q"]);
    assert!(change::check(&empty.0, None, None).err().unwrap().contains("no commit here yet"));
}

const PARTS: &[(&str, &str)] = &[
    ("package.json", r#"{ "devDependencies": { "vitest": "1", "vue": "3" } }"#),
    ("src/format.ts", "export function money(n: number, unit: string) {\n  return unit + n\n}\nexport function unused() {}\n"),
    (
        "src/Price.vue",
        "<script setup lang=\"ts\">\nimport { money } from '@/format'\nconst props = defineProps<{ amount: number, unit?: string }>()\nconst emit = defineEmits<{ pick: [number] }>()\nfunction pick(n: number) {\n  emit('pick', n)\n}\n</script>\n\n<template>\n  <!-- money is shown -->\n  <b :class=\"{ big: amount > 9 }\" @click=\"pick(amount)\">{{ money(amount, '$') }}</b>\n</template>\n\n<style>b { color: red }</style>\n",
    ),
    (
        "src/Cart.vue",
        "<script>\nimport Price from './Price.vue'\nexport default {\n  components: { Price },\n  props: { items: Array },\n  computed: { total() { return this.items.length } },\n  methods: {\n    clear() { this.total }\n  }\n}\n</script>\n<template>\n  <div v-for=\"i in items\">\n    <price :amount=\"i.amount\" unit=\"e\" @pick=\"clear\" />\n  </div>\n  {{ total }}\n</template>\n",
    ),
    (
        "src/lib/Row.svelte",
        "<script lang=\"ts\">\n  import { money } from '../format';\n  let { amount, onpick }: { amount: number; onpick: () => void } = $props();\n  function twice() { return amount * 2 }\n</script>\n\n<button onclick={onpick}>{money(twice(), 'x')}</button>\n",
    ),
    (
        "src/List.svelte",
        "<script>\n  import Row from '$lib/Row.svelte';\n  export let rows = [];\n</script>\n{#each rows as r (r.id)}\n  <Row amount={r.n} onpick={() => {}} />\n{/each}\n",
    ),
    (
        "src/Page.astro",
        "---\nimport { money } from './format';\nconst all = [1, 2];\nif (!all) return;\n---\n<ul>{all.map((n) => <li>it's <br>{money(n, 'a')}</li>)}</ul>\n",
    ),
    (
        "test/price.test.ts",
        "import { test } from 'vitest'\nimport { mount } from '@vue/test-utils'\nimport Price from '../src/Price.vue'\ntest('shows', () => { mount(Price, { props: { amount: 1 } }) })\n",
    ),
];

#[test]
fn components_use_what_their_markup_names() {
    let r = Repo::with(PARTS);
    let all = project::load(&r.0, None);
    let uses = |n: &str| answer::uses_of(&all, n, true);
    let money = uses("money");
    for at in ["src/Price.vue", "12: ", "src/lib/Row.svelte", "7: ", "src/Page.astro", "6: "] {
        assert!(money.contains(at), "{at}\n{money}");
    }
    assert!(uses("pick").contains("in Price"), "{}", uses("pick"));
    assert!(uses("clear").contains("14: "), "{}", uses("clear"));
    assert!(uses("total").contains("16: ") && uses("total").contains("8: "), "{}", uses("total"));
    assert!(uses("Row").contains("src/List.svelte"), "{}", uses("Row"));
    let amount = uses("amount");
    assert!(amount.contains("src/Cart.vue") && amount.contains("src/List.svelte"), "{amount}");

    // Renamed where it is written, and forgotten in the markup.
    r.write("src/format.ts", "export function cash(n: number, unit: string) {\n  return unit + n\n}\nexport function unused() {}\n");
    let t = r.check();
    for at in ["src/Price.vue:2", "src/lib/Row.svelte:2", "src/Page.astro:2", "3 more uses"] {
        assert!(t.contains(at), "{at}\n{t}");
    }
    r.undo();

    // One more thing to pass.
    r.write(
        "src/format.ts",
        "export function money(n: number, unit: string, on: Date) {\n  return unit + n + on\n}\nexport function unused() {}\n",
    );
    let t = r.check();
    assert!(t.contains("src/Price.vue:12") && t.contains("test/price.test.ts"), "{t}");
    r.undo();
}

#[test]
fn a_component_keeps_what_others_pass() {
    let r = Repo::with(PARTS);
    let price = PARTS[2].1;
    r.write("src/Price.vue", &price.replace("amount", "value"));
    let t = r.check();
    assert!(t.contains("src/Cart.vue:14"), "{t}");
    r.undo();

    r.write("src/Price.vue", &price.replace("function pick(", "function choose("));
    let t = r.check();
    assert!(t.contains("src/Price.vue:12"), "{t}");
    r.undo();

    // What only shows: nothing to test, nothing broken.
    r.write("src/Price.vue", &price.replace("red", "blue").replace("is shown", "is here"));
    let t = r.check();
    assert!(!t.contains("BROKEN") && !t.contains("price.test.ts"), "{t}");
    r.undo();

    // Names a compiler or a build tool puts there are not mistakes.
    r.write("src/New.vue", "<script setup lang=\"ts\">\nconst open = defineModel<boolean>()\ndefineExpose({ open })\n</script>\n<template><RouterLink :to=\"$route.path\">{{ $t('x') }}</RouterLink></template>\n");
    r.write(
        "src/New.svelte",
        "<script lang=\"ts\">\n  let n = $state(0);\n  $: twice = n * 2;\n  $effect(() => { n });\n</script>\n{twice}{$store}\n",
    );
    let t = r.check();
    assert!(!t.contains("BROKEN") && !t.contains("UNDECLARED") && !t.contains("SYNTAX"), "{t}");
}

#[test]
fn what_nuxt_imports_is_used() {
    let r = Repo::with(&[
        ("package.json", r#"{ "devDependencies": { "nuxt": "4" } }"#),
        ("app/composables/user.ts", "export function useUser() {\n  return { name: 'a' }\n}\n"),
        ("app/components/base/Card.vue", "<template><slot /></template>\n"),
        (
            "app/pages/index.vue",
            "<script setup lang=\"ts\">\nconst { name } = useUser()\nconst x = useFetch('/a')\n</script>\n<template><BaseCard>{{ name }}</BaseCard></template>\n",
        ),
        ("server/utils/db.ts", "export const db = () => 1\n"),
        ("server/api/a.ts", "export default defineEventHandler(() => db())\n"),
    ]);
    let all = project::load(&r.0, None);
    let uses = |n: &str| answer::uses_of(&all, n, true);
    assert!(uses("useUser").contains("app/pages/index.vue") && uses("db").contains("server/api/a.ts"));
    assert!(uses("Card").contains("app/pages/index.vue"), "{}", uses("Card"));
    r.write("app/composables/user.ts", "export function useMe() {\n  return { name: 'a' }\n}\n");
    r.write("app/pages/two.vue", "<script setup lang=\"ts\">\nconst x = await useAsyncData('/a')\nnavigateTo('/')\n</script>\n");
    let t = r.check();
    assert!(t.contains("app/pages/index.vue:2") && !t.contains("UNDECLARED"), "{t}");
}

/// Code the compiler accepts, each line of which this engine once objected to.
const ACCEPTED: &[(&str, &str)] = &[
    (
        "tsconfig.json",
        r#"{ "compilerOptions": { "strict": true, "target": "es2022", "module": "esnext", "moduleResolution": "bundler" } }"#,
    ),
    ("package.json", r#"{ "dependencies": { "plain": "1", "blocks": "1", "far": "1" } }"#),
    ("members.ts", include_str!("accepted/members.ts")),
    ("calls.ts", include_str!("accepted/calls.ts")),
    ("makers.ts", include_str!("accepted/makers.ts")),
    ("handlers.ts", include_str!("accepted/handlers.ts")),
    ("split.ts", include_str!("accepted/split.ts")),
    ("mod.ts", include_str!("accepted/mod.ts")),
    ("deep.ts", include_str!("accepted/deep.ts")),
    ("cjs.d.ts", include_str!("accepted/cjs.d.ts")),
    ("shapes.ts", include_str!("accepted/shapes.ts")),
    ("lone.ts", include_str!("accepted/lone.ts")),
    ("node_modules/whole/package.json", r#"{ "name": "whole", "version": "1.0.0", "types": "index.d.ts" }"#),
    ("node_modules/whole/index.d.ts", "declare namespace Inner { type Data = { n: number } }\nexport import Data = Inner.Data;\n"),
    (
        "node_modules/versioned/package.json",
        r#"{ "name": "versioned", "version": "1.0.0", "types": "old.d.ts", "typesVersions": { "<=4.0": { "*": ["none/*"] }, ">=4.1": { "old.d.ts": ["new.d.ts"] } } }"#,
    ),
    ("node_modules/versioned/old.d.ts", "export const Stale: number;\n"),
    ("node_modules/versioned/new.d.ts", "export const Fresh: { next: number };\n"),
    // Without a word in its package.json: `index.ts` comes first.
    ("node_modules/twofold/package.json", r#"{ "name": "twofold", "version": "1.0.0" }"#),
    ("node_modules/twofold/index.ts", "export const both = { typed: 1 };\n"),
    ("node_modules/twofold/index.d.ts", "export const other: number;\n"),
    // Without `export {}`, a declaration file exports all it declares.
    ("node_modules/plain/package.json", r#"{ "name": "plain", "version": "1.0.0", "types": "index.d.ts" }"#),
    ("node_modules/plain/index.d.ts", "type Quiet = Loud | string;\nexport class Loud { x: number }\n"),
    // One module in several blocks and files, exporting a global.
    ("node_modules/blocks/package.json", r#"{ "name": "blocks", "version": "1.0.0", "types": "index.d.ts" }"#),
    (
        "node_modules/blocks/index.d.ts",
        "/// <reference path=\"more.d.ts\" />\ndeclare module \"blocks\" {\n    export { Everywhere };\n    global {\n        interface Everywhere { n: number }\n        var Everywhere: { new(): Everywhere };\n    }\n}\ndeclare module \"blocks/sub\" {\n    export function sub(): void;\n}\ndeclare module \"blocks\" {\n    export function second(): void;\n}\n",
    ),
    ("node_modules/blocks/more.d.ts", "declare module \"blocks\" {\n    export function third(): void;\n}\n"),
    // The file only adds to the module, in a file that is one itself.
    ("node_modules/far/package.json", r#"{ "name": "far", "version": "1.0.0", "types": "index.d.ts" }"#),
    ("node_modules/far/index.d.ts", "/// <reference path=\"base.d.ts\" />\ndeclare module \"far\" {\n    interface Little {}\n}\n"),
    ("node_modules/far/base.d.ts", "import { Loud } from \"plain\";\ndeclare module \"far\" {\n    class Far extends Loud {}\n}\n"),
    (
        "imports.ts",
        "import { Loud, type Quiet } from 'plain'\nimport { Everywhere, second, third } from 'blocks'\nimport { sub } from 'blocks/sub'\nimport { Far } from 'far'\nimport raw from './deep.ts?raw'\nexport const q: Quiet = new Loud()\nnew Everywhere().n\nsecond(); third(); sub(); new Far().x; raw.length\n",
    ),
];

#[test]
fn what_the_compiler_accepts_is_not_objected_to() {
    let r = Repo::with(ACCEPTED);
    let audit = || {
        let all = change::audit(&project::load(&r.0, None));
        all.into_iter().filter(|l| !l.contains("node_modules/")).collect::<Vec<_>>()
    };
    assert_eq!(audit(), Vec::<String>::new());
    // And the same places are not blind.
    for (file, line) in [
        ("members.ts", "declare const el: NodeListOf<HTMLOptionElement>; el.nothing;"),
        ("calls.ts", "sut.nothing();"),
        ("calls.ts", "cv.nothing('x');"),
        ("makers.ts", "m3(Sync).sut.nothing();"),
        ("split.ts", "a.item(0).nothing;"),
        ("imports.ts", "import { Nope } from 'plain'"),
        ("shapes.ts", "s1.state.nothing;"),
        ("shapes.ts", "s2.state.nothing;"),
        ("shapes.ts", "use(boxed).nothing;"),
        ("shapes.ts", "page.nothing;"),
        ("shapes.ts", "page.tool.kind.nothing;"),
        ("shapes.ts", "Fresh.nothing;"),
        ("shapes.ts", "both.nothing;"),
        ("shapes.ts", "export type Not = Whole.Nothing;"),
        ("shapes.ts", "export const h = async (l: Later) => (await l).nothing;"),
        ("shapes.ts", "bytes('x').nothing;"),
        ("shapes.ts", "new Base().nothing;"),
        ("imports.ts", "import { deeper } from './deep'"),
    ] {
        let was = r.read(file);
        r.write(file, &format!("{was}\n{line}\n"));
        let said = audit();
        assert!(said.len() == 1 && said[0].contains(file), "{line}: {said:?}");
        r.write(file, &was);
    }
}

#[test]
fn a_lazy_import_is_an_import() {
    let r = Repo::with(&[
        ("tsconfig.json", "{}"),
        ("lib.ts", "export function load(a: string) {\n  return a\n}\n"),
        ("main.ts", "export async function run() {\n  const { load } = await import('./lib')\n  return load('x')\n}\n"),
    ]);
    r.write("lib.ts", "export function load(a: string, b: number) {\n  return a + b\n}\n");
    assert!(section(&r.check(), "CALLS THAT DO NOT FIT").contains("main.ts:3"), "{}", r.check());
    r.write("lib.ts", "export function fetch(a: string) {\n  return a\n}\n");
    assert!(section(&r.check(), "BROKEN").contains("main.ts:2"), "{}", r.check());
}

#[test]
fn an_export_taken_away() {
    let over = "export function f(a: string): void\nexport function f(a: number): void\nexport function f(a: unknown) {}\n";
    let r = Repo::with(&[("tsconfig.json", "{}"), ("a.ts", "export const n = 1\nexport function g() {}\n"), ("b.ts", over)]);
    r.write("a.ts", "const n = 1\nexport function g() {}\n");
    let t = r.check();
    assert!(section(&t, "CHANGED").contains("a.ts:1 n (variable): no longer exported"), "{t}");
    r.write("b.ts", &over.replacen("export ", "", 1));
    let t = r.check();
    assert!(section(&t, "EXPORTED IN PART").contains("b.ts:"), "{t}");
}

/// A name another line no longer declares is one reference more on this one.
#[test]
fn one_reference_more_on_a_line_nobody_touched() {
    let r = Repo::with(&[
        ("tsconfig.json", "{}"),
        ("a.ts", "const get = () => 1\nexport function f() {\n  const now = 2\n  return now + get()\n}\n"),
    ]);
    r.write("a.ts", "const get = () => 1\nexport function f() {\n  const then = 2\n  return now + get()\n}\n");
    let t = r.check();
    assert!(section(&t, "UNDECLARED NAMES").contains("a.ts:4") && section(&t, "BROKEN").is_empty(), "{t}");
}

/// Version 7 of TypeScript keeps its declarations in a package for each system.
#[test]
fn typescript_7_keeps_its_library_elsewhere() {
    let lib = "interface DateConstructor {\n  now(): number\n}\ndeclare var Date: DateConstructor\n";
    let r = Repo::with(&[
        ("tsconfig.json", "{}"),
        (".gitignore", "node_modules\n"),
        ("node_modules/typescript/lib/tsc.js", ""),
        ("node_modules/@typescript/typescript-linux-x64/lib/lib.es5.d.ts", lib),
        ("a.ts", "export const a = Date.now()\n"),
    ]);
    r.write("a.ts", "export const a = Date.nwo()\n");
    assert!(section(&r.check(), "NO SUCH MEMBER").contains("`nwo`"), "{}", r.check());
}

/// `export = React`: everything React has is in a namespace.
#[test]
fn members_of_a_library_namespace() {
    let types = "export = UI;\nexport as namespace UI;\ndeclare namespace UI {\n  function useState(): number;\n  interface Props {}\n}\n";
    let both = "export = make;\ndeclare function make(): void;\ndeclare namespace make {\n  function plain(): void;\n}\n";
    let main = "import * as UI from 'ui'\nimport make, { plain } from 'both'\nimport { useMore } from 'ui'\nexport const a = UI.useState()\nUI.useMore()\nplain()\nmake.plain()\nmake.call(null)\nexport const c = cast.media.play\nexport type P = UI.Props\n";
    let r = Repo::with(&[
        ("tsconfig.json", "{}"),
        (".gitignore", "node_modules\n"),
        ("node_modules/ui/package.json", r#"{"name":"ui","types":"index.d.ts"}"#),
        ("node_modules/ui/index.d.ts", types),
        ("node_modules/both/package.json", r#"{"name":"both","types":"index.d.ts"}"#),
        ("node_modules/both/index.d.ts", both),
        ("more.d.ts", "import 'ui'\ndeclare module 'ui' {\n  function useMore(): void\n}\n"),
        ("cast.d.ts", "declare namespace cast.media {\n  const play: number\n}\n"),
        ("main.ts", main),
    ]);
    let quiet = change::audit(&project::load(&r.0, None));
    assert_eq!(quiet, Vec::<String>::new());
    for (from, to, title) in [
        ("UI.useState()", "UI.useStat()", "NO SUCH MEMBER"),
        ("make.plain()", "make.plane()", "NO SUCH MEMBER"),
        ("{ useMore }", "{ useStat }", "BROKEN IMPORTS"),
        ("{ plain }", "{ plane }", "BROKEN IMPORTS"),
    ] {
        r.write("main.ts", &main.replace(from, to));
        let t = r.check();
        assert!(section(&t, title).contains(to.trim_matches(['{', '}', ' '])), "{to}: {t}");
    }
}

#[test]
fn a_cast_and_a_compared_kind_are_no_mistakes() {
    let kinds = "export interface A { kind: 'a'; name: string }\nexport interface B { kind: 'b'; name: string }\nexport type Any = A | B\nexport interface Patch { op: string }\n";
    let main = "import type { Any, Patch } from './kinds'\nexport function f(x: Any) {\n  if (x.kind === 'a' && x.name) return x.name\n}\nexport const all = [{ op: 'x' }] as Patch[]\n";
    let r = Repo::with(&[("tsconfig.json", "{}"), ("kinds.ts", kinds), ("main.ts", main)]);
    r.write("kinds.ts", &kinds.replace("'b'; name", "'b'; title").replace("{ op: string", "{ path: string; op: string"));
    let t = r.check();
    assert!(section(&t, "BROKEN").is_empty() && section(&t, "MISSING A MEMBER").is_empty(), "{t}");
}

/// Loading a plugin puts another module in place, not this one.
#[test]
fn python_file_that_loads_modules_is_still_known() {
    let load = "import sys\nfrom base import Base\n\ndef load(name, module):\n    sys.modules[name] = module\n    return Base(module)\n";
    let r = Repo::with(&[("base.py", "class Base:\n    def __init__(self, m):\n        self.m = m\n"), ("load.py", load)]);
    r.write("load.py", &load.replace("from base import Base\n", ""));
    let t = r.check();
    assert!(section(&t, "BROKEN").contains("load.py:5") || section(&t, "UNDECLARED NAMES").contains("load.py:5"), "{t}");
}

/// Types that lead back to themselves must cost an answer, not the program.
#[test]
fn types_in_a_circle_are_survived() {
    let text = "export interface A extends B { (f: (x: number) => void): void }\nexport interface B extends C {}\nexport interface C extends A {}\ndeclare const a: B\na((x) => x.toFixed())\na.nothing\ntype T<X> = X extends string ? T<T<X>> : { a: T<X[]> }\ndeclare const t: T<number>\nt.a.a.a.a\nexport const f = () => g()\nexport const g = () => f()\nf().x((y) => y.z)\n";
    let r = Repo::with(&[("tsconfig.json", "{}"), ("a.ts", text)]);
    r.write("a.ts", &format!("{text}export const done = nowhereToBeFound\n"));
    assert!(section(&r.check(), "UNDECLARED NAMES").contains("nowhereToBeFound"), "{}", r.check());
}

/// Git for Windows keeps `\n` and writes `\r\n`.
#[test]
fn line_endings_are_not_a_change() {
    let r = Repo::new();
    r.git(&["config", "core.autocrlf", "true"]);
    for (p, t) in FILES {
        r.write(p, &t.replace('\n', "\r\n"));
    }
    r.git(&["add", "-A"]);
    let c = change::check(&r.0, Some("HEAD"), None).unwrap();
    assert_eq!((c.changed.len(), c.broken.len()), (0, 0));
    r.write("src/store.ts", &FILES[1].1.replace("helper(n", "helped(n").replace('\n', "\r\n"));
    let c = change::check(&r.0, Some("HEAD"), None).unwrap();
    assert_eq!(c.changed.len(), 1, "one renamed");
    assert!(!c.broken.is_empty(), "its uses are found");
}

const JAVA: &[(&str, &str)] = &[
    ("pom.xml", "<project/>"),
    ("core/pom.xml", "<project/>"),
    (
        "core/src/main/java/shop/Store.java",
        "package shop;\n\nimport java.util.List;\n\npublic interface Store<T> {\n  T find(String id);\n  List<T> all();\n}\n",
    ),
    (
        "core/src/main/java/shop/Orders.java",
        "package shop;\n\nimport java.util.ArrayList;\nimport java.util.List;\n\npublic class Orders implements Store<Order> {\n  private final List<Order> held = new ArrayList<>();\n\n  @Override\n  public Order find(String id) {\n    return held.stream().filter(o -> o.id().equals(id)).findFirst().orElse(null);\n  }\n\n  @Override\n  public List<Order> all() {\n    return held;\n  }\n\n  public void add(Order o) {\n    held.add(o);\n  }\n}\n",
    ),
    ("core/src/main/java/shop/Paid.java", "package shop;\n\npublic class Paid extends Orders {\n}\n"),
    ("core/src/main/java/shop/Order.java", "package shop;\n\npublic record Order(String id, int cents) {\n}\n"),
    (
        "core/src/test/java/shop/OrdersTest.java",
        "package shop;\n\nimport org.junit.jupiter.api.Test;\n\nclass OrdersTest {\n  @Test\n  void finds() {\n    Orders o = new Orders();\n    o.add(new Order(\"a\", 5));\n    var first = o.find(\"a\");\n    System.out.println(first.cents());\n  }\n}\n",
    ),
];

#[test]
fn java_is_followed_through_generics_and_lambdas() {
    let r = Repo::with(JAVA);
    assert!(!r.check().contains("BROKEN"), "{}", r.check());
    r.write("core/src/main/java/shop/Order.java", &JAVA[5].1.replace("String id", "String key").replace("int cents", "int cents, int tax"));
    let t = r.check();
    assert!(section(&t, "BROKEN").contains("Orders.java:11"), "the parameter of a lambda: {t}");
    assert!(section(&t, "CALLS THAT DO NOT FIT").contains("OrdersTest.java:9"), "a record is made as it is written: {t}");
    let run = "mvn test -pl core -am -Dsurefire.failIfNoSpecifiedTests=false -Dtest='OrdersTest#finds'";
    assert!(t.contains(run), "{t}");
}

#[test]
fn java_contracts() {
    let r = Repo::with(JAVA);
    r.write("core/src/main/java/shop/Store.java", &JAVA[2].1.replace("List<T> all();", "List<T> every();"));
    let t = r.check();
    assert!(t.contains("core/src/main/java/shop/Orders.java:6"), "lacks what is asked now: {t}");
    assert!(!t.contains("Paid.java"), "said once, where the compiler says it: {t}");
    assert!(section(&t, "OVERRIDES NOTHING").contains("Orders.java:14"), "{t}");
}

#[test]
fn java_functions_for_an_interface_of_two() {
    let r = Repo::with(JAVA);
    let use_ = "package shop;\n\nclass Uses {\n  interface Rate {\n    int of(int n);\n  }\n\n  interface Half extends Rate {\n    default int of(int n) {\n      return n / 2;\n    }\n\n    int less();\n  }\n\n  static int twice(int n) {\n    return n * 2;\n  }\n\n  static int with(Rate r) {\n    return r.of(1);\n  }\n\n  int all(int a, int b) {\n    Rate one = n -> n;\n    Rate two = Uses::twice;\n    Half three = () -> 1;\n    int total = with(n -> 3);\n    return total + one.of(a) + two.of(3) +\n        three.less() + b;\n  }\n}\n";
    r.write("core/src/main/java/shop/Uses.java", use_);
    r.commit();
    let after = |from: &str, to: &str| {
        assert!(use_.contains(from));
        r.write("core/src/main/java/shop/Uses.java", &use_.replace(from, to));
        r.check()
    };
    let t = after("    int of(int n);\n", "    int of(int n);    int to(int n);\n");
    let said = section(&t, "MISSING A MEMBER");
    assert!([25, 26, 27, 28].iter().all(|l| said.contains(&format!("Uses.java:{l}:"))), "{t}");
    // One with a body asks nothing of anybody, nor does one that every object has.
    let t = after("    int of(int n);\n", "    int of(int n);    default int to(int n) { return n; }    String toString();\n");
    assert!(!t.contains("MISSING") && !t.contains("FIT"), "{t}");
    // What a local or a parameter was is missed where it was used.
    let t = after("int total = with", "int sum = with");
    assert!(section(&t, "UNDECLARED").contains("Uses.java:29:"), "{t}");
    let t = after("int all(int a, int b)", "int all(int a)");
    assert!(section(&t, "UNDECLARED").contains("Uses.java:30:"), "{t}");
}

/// A class that says nothing of what it is based on passes nothing to it.
#[test]
fn java_what_a_base_class_takes() {
    let r = Repo::with(JAVA);
    let text = "package shop;\n\nclass Base {\n  Base() {}\n\n  static class Low extends Base {}\n\n  static class Mid extends Base {\n    Mid(int a) {\n      a++;\n    }\n\n    Mid() {\n      this(1);\n    }\n\n    Mid(String s) {\n      var n = s.length();\n      super(n);\n    }\n  }\n\n  static class Lower extends Low {}\n}\n";
    r.write("core/src/main/java/shop/Base.java", text);
    r.commit();
    r.write("core/src/main/java/shop/Base.java", &text.replace("  Base() {}", "  Base(int n) {}"));
    let t = r.check();
    let said = section(&t, "CALLS THAT DO NOT FIT");
    assert!(["2 places", "Base.java:6:", "Base.java:9:", "`super()` is implied"].iter().all(|w| said.contains(w)), "{t}");
    r.write("core/src/main/java/shop/Base.java", &text.replace("  Base() {}", "  Base() {}\n\n  Base(int n) {}"));
    assert!(!r.check().contains("FIT"));
}

#[test]
fn java_functions_that_never_end() {
    let text = "package shop;\n\nimport java.util.function.Supplier;\n\nclass Tries {\n  static int of(Supplier<Integer> s) {\n    return 1;\n  }\n\n  static int of(Runnable a, int b) {\n    return 2;\n  }\n\n  int run(int i) {\n    return of(() -> {\n      switch (i) {\n        case 0:\n          throw new IllegalStateException();\n        default:\n          throw new IllegalArgumentException();\n      }\n    });\n  }\n}\n";
    let r = Repo::with(JAVA);
    r.write("core/src/main/java/shop/Tries.java", text);
    let t = r.check();
    assert!(!t.contains("DO NOT FIT"), "{t}");
}

/// `from p import identify`, where `p` takes everything from a module that makes names when asked.
#[test]
fn python_names_made_when_asked_for() {
    let made = "__all__ = [\"identify\", \"b\"]\nb = 1\n\n\ndef __getattr__(name):\n    if name in __all__:\n        return 1\n    raise AttributeError\n";
    let owner = "class Owner:\n    @property\n    def size(self) -> int:\n        return 1\n";
    let r = Repo::with(&[("p/__init__.py", "from .c import *\n"), ("p/c.py", made), ("p/q.py", owner), ("use.py", "")]);
    r.write(
        "use.py",
        "from p import identify\nfrom p.c import identify as same\nfrom p.q import Owner\nprint(Owner.size.fget, identify, same)\n",
    );
    assert!(r.check().contains("Nothing broken"), "{}", r.check());
}

#[test]
fn python_a_twin_made_by_hand() {
    let text = "class Empty:\n    pass\n\n\nclass Query:\n    def limit(self, n):\n        return n\n\n    def clone(self):\n        twin = Empty()\n        twin.__class__ = self.__class__\n        return twin\n\n    def split(self):\n        return 1\n";
    let r = Repo::with(&[("query.py", text)]);
    r.write("query.py", &text.replace("        return 1\n", "        q = self.clone()\n        return q.limit(1)\n"));
    assert!(!r.check().contains("BROKEN") && !r.check().contains("NO SUCH"), "{}", r.check());
    r.write("query.py", &text.replace("        return 1\n", "        q = self.clone()\n        return q.limits(1)\n"));
    assert!(section(&r.check(), "NO SUCH MEMBER").contains("query.py:16"), "{}", r.check());
}

#[test]
fn python_members_from_elsewhere() {
    let text = "from wsgiref.simple_server import ServerHandler\n\n\nclass Shape:\n    def draw(self):\n        return self\n\n\nclass Circle(Shape):\n    labels = []\n\n\nclass Handler(ServerHandler):\n    pass\n\n\ndef find(n) -> Shape:\n    return SHAPES[n]\n\n\ndef made(size):\n    return type('Form', (Shape,), {'size': size})\n";
    let r = Repo::with(&[("a.py", text)]);
    r.write(
        "a.py",
        &(text
            .replace("        return self\n", "        return self.size\n")
            .replace("    pass\n", "    def head(self):\n        return self.environ\n")
            + "\n\nprint(find(1).labels)\n"),
    );
    assert!(!r.check().contains("NO SUCH"), "{}", r.check());
    r.write(
        "a.py",
        &(text
            .replace("        return self\n", "        return self.sizes\n")
            .replace("    pass\n", "    def head(self):\n        return self.environs\n")
            + "\n\nprint(find(1).label)\n"),
    );
    let bad = r.check();
    for line in ["a.py:6", "a.py:15", "a.py:26"] {
        assert!(section(&bad, "NO SUCH MEMBER").contains(line), "{line} {bad}");
    }
    let old = "try:\n    from collections.abc import MutableSet\nexcept ImportError:\n    from collections import MutableSet\n";
    r.write("a.py", &format!("{old}{text}"));
    assert!(!r.check().contains("BROKEN"), "{}", r.check());
}

#[test]
fn python_mixins_and_paths_that_move() {
    let fields = "class Mixin:\n    def prep(self, v):\n        return v\n\n    def save(self, v):\n        return self.prep(v)\n\n\nclass Field:\n    def prep(self, v):\n        return int(v)\n\n\nclass Auto(Mixin, Field):\n    pass\n\n\nclass Alone:\n    def prep(self, v):\n        return v\n\n    def save(self, v):\n        return self.prep(v)\n";
    let load = "from tools import extend_sys_path\n\n\ndef load(d):\n    with extend_sys_path(d):\n        from settings import DEBUG\n    return DEBUG\n";
    let r = Repo::with(&[("fields.py", fields), ("app/load.py", load)]);
    r.write("fields.py", &fields.replacen("    def prep(self, v):\n        return v\n\n", "", 1));
    r.write("settings.py", "NAME = 1\n");
    assert!(!r.check().contains("BROKEN"), "{}", r.check());
    r.write("fields.py", &fields.replace("class Alone:\n    def prep(self, v):\n        return v\n\n", "class Alone:\n"));
    assert!(section(&r.check(), "BROKEN").contains("fields.py:19"), "{}", r.check());
}

/// What Go's compiler refuses in a file by itself: found in changes agents made.
#[test]
fn go_refuses_these_by_themselves() {
    let r = Repo::with(&[
        ("go.mod", "module x\n\ngo 1.24\n\nrequire example.com/go-yaml v1.0.0\n"),
        (
            "a.go",
            "package x\n\nimport (\n\t\"example.com/go-yaml\"\n\t\"strings\"\n)\n\ntype T struct {\n\tA int\n\tB int\n}\n\nfunc f(n int) string {\n\tif n > 0 {\n\t\treturn strings.ToUpper(\"a\")\n\t}\n\treturn \"\"\n}\n\nfunc g() { yaml.Do() }\n",
        ),
    ]);
    // Every one of these ends as it should.
    r.write(
        "ends.go",
        "package x\n\nfunc a(n int) int {\n\tswitch {\n\tcase n > 1:\n\t\tfallthrough\n\tcase n > 0:\n\t\treturn 1\n\tdefault:\n\t\tpanic(\"no\")\n\t}\n}\n\nfunc b(c chan int) int {\nouter:\n\tfor {\n\t\tselect {\n\t\tcase v := <-c:\n\t\t\tif v > 0 {\n\t\t\t\treturn v\n\t\t\t}\n\t\t\tbreak\n\t\tdefault:\n\t\t\tcontinue outer\n\t\t}\n\t}\n}\n\nfunc c(n any) (s string) {\n\tif n == nil {\n\t\treturn\n\t} else if n == 1 {\n\t\tgoto end\n\t} else {\n\t\treturn \"b\"\n\t}\nend:\n\treturn \"a\"\n}\n\nfunc d(c chan int) func() int {\n\treturn func() int {\n\t\tselect {\n\t\tcase <-c:\n\t\t\treturn 1\n\t\t}\n\t}\n}\n\nfunc e() int {\n\t{\n\t\tfor {\n\t\t}\n\t}\n}\n",
    );
    quiet(&r.check());
    r.edit("a.go", "\treturn \"\"\n", "");
    r.edit("a.go", "\tB int\n", "\tB int\n\tA string\n");
    r.edit("a.go", "\t\"strings\"\n", "\t\"strings\"\n\t\"strings\"\n");
    r.edit("a.go", "yaml.Do()", "Extract()");
    r.write(
        "c.go",
        "package x\n\nimport (\n\t\"encoding/json\"\n\tjson \"strings\"\n)\n\nfunc two() (int, error) { return 1, nil }\n\nfunc one(m map[int]int) (n int, err error) {\n\ta, b := m[1]\n\tc := two()\n\tc, d := two()\n\te, k := one\n\tif b {\n\t\treturn a\n\t}\n\tif json.Valid(nil) {\n\t\treturn two()\n\t}\n\tvar x, y, z = two()\n\t_, _, _, _, _, _, _ = c, d, e, k, x, y, z\n\treturn\n}\n",
    );
    r.write("b.go", "package x\n\nfunc h(n int) int {\nouter:\n\tfor {\n\t\tfor n < 3 {\n\t\t\tbreak outer\n\t\t}\n\t}\n}\n\nfunc i(n int) func() int {\n\treturn func() int {\n\t\tswitch n {\n\t\tcase 1:\n\t\t\treturn 2\n\t\t}\n\t}\n}\n");
    let t = r.check();
    let ends = section(&t, "WRONG NUMBER OF VALUES");
    for at in ["a.go:19", "b.go:10", "b.go:18"] {
        assert!(ends.contains(at), "{at}: {t}");
    }
    let twice = section(&t, "DECLARED TWICE");
    assert!(twice.contains("a.go:12") && twice.contains("`A`") && twice.contains("a.go:6"), "{t}");
    assert!(twice.contains("`json` is the name of two imports") && twice.contains("c.go:5"), "{t}");
    for at in ["c.go:14", "c.go:16"] {
        assert!(ends.contains(at), "{at}: {t}");
    }
    for at in ["c.go:11", "c.go:13", "c.go:19", "c.go:23"] {
        assert!(!t.contains(&format!("{at}:")), "{at}: {t}");
    }
    let calls = section(&t, "CALLS THAT DO NOT FIT");
    assert!(calls.contains("c.go:12") && calls.contains("c.go:21") && calls.contains("gives 2 values, and 1 is expected"), "{t}");
    assert!(section(&t, "UNDECLARED NAMES").contains("Extract"), "{t}");
    assert!(t.contains("\"example.com/go-yaml\" is imported and not used"), "{t}");
    assert!(!t.contains("\"strings\" is imported and not used"), "{t}");
}

/// Values that have to have the methods of an interface: by their place in a struct,
/// for an interface without a name, for a function type that has one.
#[test]
fn go_values_that_have_to_have_a_method() {
    let r = Repo::with(&[
        ("go.mod", "module x\n\ngo 1.24\n"),
        (
            "a.go",
            "package x\n\ntype Namer interface{ Name() string }\n\ntype Ready func(Namer) bool\n\ntype T struct{}\n\nfunc (*T) Name() string { return \"\" }\n",
        ),
        (
            "b.go",
            "package x\n\nvar _ interface {\n\tNamer\n} = (*T)(nil)\n\nfunc run(ready Ready) bool {\n\tt := &T{}\n\tall := []struct {\n\t\tn int\n\t\tof interface{ Namer }\n\t}{\n\t\t{1, &T{}},\n\t}\n\treturn ready(t) && len(all) > 0\n}\n",
        ),
    ]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    r.edit("a.go", "{ Name() string }", "{ Name() string; Size() int }");
    let t = r.check();
    let s = section(&t, "MISSING A MEMBER");
    for at in ["b.go:5", "b.go:13", "b.go:15"] {
        assert!(s.contains(at), "{at}: {t}");
    }
}

/// A method that can end without the value it promises: javac refuses it.
#[test]
fn java_methods_that_run_off_their_end() {
    let good = "package p;\n\nenum Kind { ONE, TWO }\n\nabstract class Good {\n    static final boolean ON = true;\n    abstract int none();\n    int a(int n) { while (true) { if (n > 1) return n; n++; } }\n    int b(int n) { while (ON) { n++; } }\n    int c(int n) { for (;;) { switch (n) { case 1: break; default: return 2; } } }\n    int d(Kind k) { return switch (k) { case ONE -> 1; case TWO -> 2; }; }\n    int e(int n) { switch (n) { case 1: return 1; case 2: default: throw new RuntimeException(); } }\n    int f(int n) { try { return n; } catch (RuntimeException e) { throw e; } finally { n++; } }\n    int g(int n) { try { n++; } finally { return n; } }\n    int h(int n) { synchronized (this) { if (n > 1) { return 1; } else return 2; } }\n    int i(int n) { do { if (n > 2) return n; n++; } while (true); }\n    int j(int n) { outer: while (true) { while (n > 1) { n--; break; } return n; } }\n    void k(int n) { n++; }\n    int l(Kind k) { switch (k) { case ONE -> { return 1; } default -> throw new RuntimeException(); } }\n    Runnable m() { return () -> { int x = 1; }; } // the end\n    int o(int n) { throw new RuntimeException(); /* the end */ }\n}\n";
    let r = Repo::with(&[("src/main/java/p/Good.java", good)]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    r.write(
        "src/main/java/p/Bad.java",
        "package p;\n\nclass Bad {\n    int a(int n) { if (n > 1) { return 1; } }\n    int b(int n) { while (n > 1) { return 1; } }\n    int c(int n) { while (true) { if (n > 1) break; } }\n    int d(Kind k) { switch (k) { case ONE -> { return 1; } case TWO -> { return 2; } } }\n    int e(int n) { try { return n; } catch (RuntimeException e) { n++; } }\n    int f(int n) { for (int x : new int[n]) { return x; } }\n    int g() { }\n    int h(int n) { switch (n) { case 1: break; default: return 2; } }\n}\n",
    );
    let t = r.check();
    let s = section(&t, "WRONG NUMBER OF VALUES");
    for line in 4..=11 {
        assert!(s.contains(&format!("Bad.java:{line}:")), "{line}: {t}");
    }
}

/// What a check says a caught error is, and what goes into a list.
#[test]
fn typescript_knows_what_a_check_found() {
    let r = Repo::with(&[
        ("tsconfig.json", "{\"compilerOptions\":{\"strict\":true}}"),
        ("errors.ts", "export class Odd extends Error {\n  get more() { return 1 }\n}\nexport interface Block { code: string }\n"),
        (
            "a.ts",
            "import { Block, Odd } from './errors'\nexport function run(s: string, x: unknown, y: any) {\n  const blocks: Block[] = []\n  blocks.push({ code: s })\n  try { s = s.slice(1) } catch (error) {\n    if (error instanceof Odd) { return error.more }\n    return s\n  }\n  Promise.resolve(1).catch((error) => error instanceof Odd && error.more)\n  if (x instanceof Odd) return x.more\n  if (!(y instanceof Odd)) return y.anything\n  return y.more\n}\n",
        ),
    ]);
    r.edit("errors.ts", "get more", "get less");
    r.edit("errors.ts", "code: string", "code: string; line: number");
    let t = r.check();
    let gone = section(&t, "BROKEN");
    for at in ["a.ts:6", "a.ts:9", "a.ts:10", "a.ts:12"] {
        assert!(gone.contains(&format!("{at}:")), "{at}: {t}");
    }
    assert!(!t.contains("a.ts:11:"), "{t}");
    assert!(section(&t, "MISSING A MEMBER").contains("a.ts:4"), "{t}");
}

/// One of several shapes, told apart by a field: what is true on each path is known, and where it is not nothing is said.
#[test]
fn typescript_tells_the_shapes_of_a_union_apart() {
    let types = "export type A = { kind: 'a'; a: number; both: number }\nexport type B = { kind: 'b'; b: number; both: number }\nexport type C = { kind: 'c'; c: number }\nexport type U = A | B | C\nexport type R = { ok: true; value: number } | { ok: false; error: string }\nexport declare function isA(u: U): u is A\nexport declare function fail(m: string): never\n";
    let uses = "import { U, R, isA, fail } from './types'\nexport function f1(u: U) { if (u.kind === 'a') {\n  return u.a }\n  return 0 }\nexport function f2(u: U) { if (u.kind !== 'a') return 0\n  return u.a }\nexport function f3(u: U) { switch (u.kind) {\n  case 'a': return u.a\n  case 'b': return u.b\n  default: return u.c } }\nexport function f4(u: U) { if (isA(u))\n  return u.a\n  return 0 }\nexport function f5(u: U) { if (u.kind !== 'a') fail('no')\n  return u.a }\nexport function f6(u: U) { return u.kind === 'a'\n  ? u.a : 0 }\nexport function f7(us: U[]) { return us.filter(u => u.kind === 'b')\n  .map(u => u.b) }\nexport function f8(r: R) { if (!r.ok) return r.error\n  return r.value }\nexport function f9(u: U) { const is = u.kind === 'a'\n  return is ? u.a : 0 }\n";
    let r = Repo::with(&[("tsconfig.json", "{\"compilerOptions\":{\"strict\":true}}"), ("types.ts", types), ("uses.ts", uses)]);
    let sure = |t: &str| -> Vec<u32> {
        let s = section(t, "BROKEN");
        (1..=30).filter(|n| s.contains(&format!("uses.ts:{n}:"))).collect()
    };
    r.edit("types.ts", " a: number;", "");
    let t = r.check();
    assert_eq!(sure(&t), [3, 6, 8, 12, 15, 17, 23], "{t}");
    r.undo();
    r.edit("types.ts", " b: number;", "");
    let t = r.check();
    assert_eq!(sure(&t), [9, 19], "{t}");
    r.undo();
    r.edit("types.ts", " value: number ", " ");
    let t = r.check();
    assert_eq!(sure(&t), [21], "{t}");
}

/// What a class is made with decides its type, also when the class says it by default or gets it from above.
#[test]
fn typescript_classes_made_without_saying_their_type() {
    let r = Repo::with(&[
        ("tsconfig.json", "{\"compilerOptions\":{\"strict\":true}}"),
        (
            "lib.ts",
            "export interface Item { name: string; size: number }\nexport class Queue<T = Item> {\n  all: T[] = []\n  constructor(readonly limit = 10) {}\n  first(): T { return this.all[0] }\n}\nexport class Named extends Queue {}\nexport interface Options { retry?: number; wait?: number }\nexport function open(o: Options) { return o }\n",
        ),
        (
            "use.ts",
            "import { Named, Queue, open } from './lib'\nconst q = new Queue()\nexport const a = q.first().size\nexport const b = new Named().first().size\nexport const c = open({ retry: 1 })\n",
        ),
    ]);
    r.edit("lib.ts", "; size: number", "");
    r.edit("lib.ts", "retry?: number; ", "");
    let t = r.check();
    for at in ["use.ts:3", "use.ts:4", "use.ts:5"] {
        assert!(t.contains(&format!("{at}:")), "{at}: {t}");
    }
}

/// A line whose error is expected stays one, whatever the error is.
#[test]
fn typescript_errors_that_are_expected() {
    let r = Repo::with(&[
        ("tsconfig.json", "{\"compilerOptions\":{\"strict\":true}}"),
        ("lib.ts", "export function make(n: number) { return n }\n"),
        (
            "use.ts",
            "import { make } from './lib'\n// @ts-expect-error only numbers\n// prettier-ignore\nexport const a = make('x')\nexport const b = make(1)\n",
        ),
    ]);
    r.edit("use.ts", "import { make } from './lib'\n", "import './lib'\n");
    let t = r.check();
    assert!(t.contains("use.ts:5:") && !t.contains("use.ts:4:"), "{t}");
}

/// Plain JavaScript: a name or a member counts as missing when nothing in the project makes it.
#[test]
fn javascript_names_and_members_nothing_makes() {
    let r = Repo::with(&[
        ("package.json", "{}"),
        (
            "cart.js",
            "class Cart {\n  constructor() { this.rows = [] }\n  total() { return this.rows.length }\n}\nfunction sum(a) { return a }\nmodule.exports = { Cart, sum }\n",
        ),
        ("late.js", "const { Cart } = require('./cart')\nCart.prototype.late = function () { return 1 }\nglobal.helper = () => 1\n"),
        (
            "use.js",
            "const { Cart, sum } = require('./cart')\nmodule.exports = (x) => {\n  const c = new Cart()\n  x.total()\n  return sum(c.total())\n}\n",
        ),
    ]);
    r.edit(
        "use.js",
        "return sum(c.total())",
        "c.late()\n  helper()\n  if (typeof extra === 'function') extra()\n  c.grandTotal()\n  summ(1)\n  return sum(c.total())",
    );
    let t = r.check();
    assert!(section(&t, "NO SUCH MEMBER").contains("use.js:8:") && section(&t, "UNDECLARED").contains("use.js:9:"), "{t}");
    assert!(["use.js:5:", "use.js:6:", "use.js:7:"].iter().all(|l| !t.contains(l)), "{t}");
    r.undo();
    r.edit("cart.js", "  total()", "  sumUp()");
    let t = r.check();
    assert!(section(&t, "NEEDS A LOOK").contains("`.total`, which was Cart.total"), "{t}");
    assert!(section(&t, "BROKEN").contains("use.js:5:"), "{t}");
}

/// CommonJS: what a module gives, said in each of the usual ways, and the types comments say.
#[test]
fn javascript_modules_and_comments() {
    let r = Repo::with(&[
        ("package.json", "{}"),
        ("list.js", "function load() {}\nfunction save() {}\nmodule.exports = { load, save }\n"),
        ("make.js", "exports = module.exports = make\nfunction make() {}\nexports.json = () => 1\n"),
        ("util.cjs", "exports.clean = (s) => s\n"),
        ("only.mjs", "export function only() {}\n"),
        ("cart.js", "/** One. */\nclass Cart {\n  total() { return 1 }\n}\nmodule.exports = { Cart }\n"),
        ("a.js", "const { load, save } = require('./list')\nconst make = require('./make')\nload(save)\nmake.json()\n"),
        ("b.mjs", "import util from './util.cjs'\nimport { only } from './only.mjs'\nonly(util.clean('x'))\n"),
        (
            "c.js",
            "const { Cart } = require('./cart')\n/**\n * @param {Cart} cart\n * @param {?Cart[]} [more]\n */\nmodule.exports = function (cart, more) {\n  cart.total()\n  return more.map((c) => c.total())\n}\nclass Box {\n  constructor() {\n    /** @type {Cart} */\n    this.cart = null\n  }\n  get() { return this.cart.total() }\n}\nnew Box().get()\n",
        ),
    ]);
    let after = |path: &str, from: &str, to: &str, lines: &[&str]| {
        r.edit(path, from, to);
        let t = r.check();
        let s = section(&t, "BROKEN");
        assert!(lines.iter().all(|l| s.contains(l)), "{path}: {t}");
        r.undo();
    };
    after("list.js", "{ load, save }", "{ load, store: save }", &["a.js:1:"]);
    after("make.js", "exports.json", "exports.text", &["a.js:4:"]);
    after("util.cjs", "exports.clean", "exports.wash", &["b.mjs:3:"]);
    after("only.mjs", "export function", "function", &["b.mjs:2:"]);
    after("cart.js", "total()", "sum()", &["c.js:7:", "c.js:8:", "c.js:15:"]);
}

/// Members that TypeScript keeps from others, and classes that must have what they are based on asks for.
#[test]
fn typescript_private_abstract_and_too_early() {
    let r = Repo::with(&[
        (
            "a.ts",
            "export abstract class Store { abstract get(): number; close() {} }\n\
             export abstract class Mid extends Store { more() {} }\n\
             export class Disk extends Store { get() { return 1 } }\n\
             export class Deep extends Mid { get() { return 1 } }\n\
             export class S { get() { return 1 } static of() { return new S() } both(o: S) { return o.get() } }\n\
             export class Sub extends S { x() { return this.get() } }\n\
             export function makeId(s: string) { return s }\n",
        ),
        (
            "b.ts",
            "import { S, makeId } from './a'\nnew S().get()\nnew S()[\"get\"]()\nconst { get } = new S()\nexport function f() { const id = makeId('a'); return id }\n",
        ),
    ]);
    let lines = |t: &str, title: &str| -> Vec<String> {
        let s = section(t, title);
        s.lines().filter_map(|l| l.trim().split_once(": ")).filter(|(at, _)| at.contains(".ts:")).map(|(at, _)| at.to_string()).collect()
    };
    let after = |from: &str, to: &str, title: &str, want: &[&str]| {
        r.edit("a.ts", from, to);
        let t = r.check();
        assert_eq!(lines(&t, title), want, "{t}");
        r.undo();
    };
    after("abstract get(): number;", "abstract get(): number; abstract put(): void;", "MISSING A MEMBER", &["a.ts:3", "a.ts:4"]);
    after("class S { get()", "class S { private get()", "NOT ALLOWED HERE", &["a.ts:6", "b.ts:2", "b.ts:4"]);
    after("class S { get()", "class S { protected get()", "NOT ALLOWED HERE", &["b.ts:2", "b.ts:4"]);
    after("class S { get()", "class S { private constructor() {} get()", "NOT ALLOWED HERE", &["b.ts:2", "b.ts:3", "b.ts:4"]);
    after("class S {", "abstract class S {", "NOT ALLOWED HERE", &["a.ts:5", "b.ts:2", "b.ts:3", "b.ts:4"]);
    r.edit("a.ts", "makeId", "id");
    r.edit("b.ts", "import { S, makeId }", "import { S, id }");
    r.edit("b.ts", "= makeId(", "= id(");
    let t = r.check();
    assert_eq!(lines(&t, "USED TOO EARLY"), ["b.ts:5"], "{t}");
}

/// Go: a call that passes too few is one line, not two.
#[test]
fn go_says_each_call_once() {
    let r = Repo::with(&[
        ("go.mod", "module x\n\ngo 1.22\n"),
        ("m/a.go", "package m\n\nfunc Throttle(n int) int { return n }\n\nfunc With() int { return Throttle(1) }\n"),
        ("b.go", "package main\n\nimport \"x/m\"\n\nfunc main() { m.Throttle(2) }\n"),
    ]);
    r.edit("m/a.go", "n int)", "k int, n int)");
    let t = r.check();
    assert!(t.contains("CALLS THAT DO NOT FIT: 2 places"), "{t}");
}

/// tRPC, Zustand and the like: a library gives back what it was handed, under the same names.
#[test]
fn keys_handed_to_a_library() {
    let r = Repo::with(&[
        ("package.json", "{\"dependencies\":{\"@trpc/server\":\"11\",\"@trpc/react-query\":\"11\"}}"),
        (
            "server/trpc.ts",
            "import { initTRPC } from '@trpc/server'\nconst t = initTRPC.create()\nexport const router = t.router\nexport const open = t.procedure\n",
        ),
        (
            "server/user.ts",
            "import { router, open } from './trpc'\nexport const userRouter = router({\n  byId: open.query(() => ({ id: 1 })),\n  list: open.query(() => []),\n})\n",
        ),
        (
            "server/app.ts",
            "import { router } from './trpc'\nimport { userRouter } from './user'\nexport const appRouter = router({ user: userRouter })\nexport type AppRouter = typeof appRouter\n",
        ),
        (
            "api.ts",
            "import { createTRPCReact } from '@trpc/react-query'\nimport type { AppRouter } from './server/app'\nexport const trpc = createTRPCReact<AppRouter>()\n",
        ),
        (
            "page.ts",
            "import { trpc } from './api'\nexport const q = trpc.user.byId.useQuery()\nexport const l = trpc.user.list.useQuery()\n",
        ),
    ]);
    r.edit("server/user.ts", "byId:", "find:");
    let t = r.check();
    let s = section(&t, "NEEDS A LOOK");
    assert!(s.contains("byId of userRouter") && s.contains("page.ts:2") && !s.contains("page.ts:3"), "{t}");
    r.undo();
    r.edit("server/app.ts", "user: userRouter", "people: userRouter");
    let t = r.check();
    assert!(section(&t, "NEEDS A LOOK").contains("page.ts:2, page.ts:3"), "{t}");
    // One that is added takes nothing away.
    r.undo();
    r.edit("server/user.ts", "  list:", "  all: open.query(() => []),\n  list:");
    assert!(!r.check().contains("NEEDS A LOOK"));
}

const SHOP: &[(&str, &str)] = &[
    ("manage.py", "import django\n"),
    ("shop/__init__.py", ""),
    (
        "shop/models.py",
        "from django.db import models\n\nclass Check(models.Model):\n    n_pings = models.IntegerField(default=0)\n    desc = models.TextField()\n\n    def get_status(self):\n        return self.desc\n\n    @property\n    def icon_path(self):\n        return 1\n\n    def ping(self):\n        self.n_pings = 1\n",
    ),
    (
        "shop/views.py",
        "from django.shortcuts import get_object_or_404\nfrom shop.models import Check\n\ndef a():\n    for c in Check.objects.filter(desc='x'):\n        print(c.get_status())\n\ndef b(code):\n    return get_object_or_404(Check, code=code).get_status()\n\ndef c():\n    return Check.objects.first().n_pings + Check.objects.filter(n_pings__gt=1).count()\n\ndef d(check):\n    check.n_pings = 2\n    return Check(desc='y')\n",
    ),
    ("shop/templates/a.html", "<p>icon_path</p>\n{% if ch.icon_path %}\n{{ ch.icon_path|safe }}\n{% endif %}\n{% url 'x.icon_path' %}\n"),
    (
        "shop/tests/test_views.py",
        "from django.test import TestCase\nfrom shop.views import a\n\nclass ViewTest(TestCase):\n    def test_a(self):\n        a()\n    def test_b(self):\n        pass\n",
    ),
];

#[test]
fn django_objects_of_a_query() {
    let r = Repo::with(SHOP);
    r.edit("shop/models.py", "def get_status", "def status_now");
    let t = r.check();
    let b = section(&t, "BROKEN");
    assert!(b.contains("BROKEN: 2 places") && b.contains("shop/views.py:6:") && b.contains("shop/views.py:9:"), "{t}");
    assert!(t.contains("  python manage.py test shop.tests.test_views.ViewTest.test_a\n"), "{t}");
    r.undo();
    // Fields a query or the class is asked for by name.
    r.edit("shop/models.py", "    desc = models", "    text = models");
    let b = section(&r.check(), "BROKEN");
    assert!(b.contains("BROKEN: 3 places") && b.contains("views.py:5:") && b.contains("views.py:16:") && b.contains("models.py:8:"), "{b}");
    r.undo();
    r.write("requirements-dev.txt", "pytest-django\n");
    r.commit();
    r.edit("shop/models.py", "def get_status", "def status_now");
    assert!(r.check().contains("  python -m pytest shop/tests/test_views.py::ViewTest::test_a\n"), "{}", r.check());
}

#[test]
fn django_field_that_a_method_still_sets() {
    let r = Repo::with(SHOP);
    r.edit("shop/models.py", "    n_pings = models", "    pings = models");
    let t = r.check();
    let b = section(&t, "BROKEN");
    assert!(b.contains("BROKEN: 1 place") && b.contains("shop/views.py:12:"), "{t}");
    r.undo();
    // Set for every object at once: nothing is lost.
    let r = Repo::with(&[
        (
            "a.py",
            "class A:\n    size = 0\n    big = 0\n    def __init__(self):\n        self.size = 1\n    def grow(self):\n        self.big = 2\n",
        ),
        ("b.py", "from a import A\nprint(A().size, A().big)\n"),
    ]);
    r.edit("a.py", "    size = 0\n", "");
    let t = r.check();
    quiet(&t);
    assert!(!t.contains("CANNOT TELL") && !t.contains("NEEDS A LOOK"), "{t}");
    r.undo();
    r.edit("a.py", "    big = 0\n", "");
    let t = r.check();
    quiet(&t);
    assert!(section(&t, "NEEDS A LOOK").contains("b.py:2:"), "{t}");
}

#[test]
fn templates_that_say_a_lost_name() {
    let r = Repo::with(SHOP);
    r.edit("shop/models.py", "def icon_path", "def icon_file");
    let t = section(&r.check(), "CANNOT TELL");
    assert!(t.contains("may be Check.icon_path: 2 lines") && t.contains("a.html:2:") && t.contains("a.html:3:"), "{t}");
}

#[test]
fn python_calls_through_a_base_that_lost_the_member() {
    let r = Repo::with(&[(
        "p.py",
        "class Fmt:\n    def body(self): return 1\n    def head(self): return self.body()\n\nclass Json(Fmt):\n    def body(self): return 2\n\ndef run(p: Fmt):\n    return p.body()\n\nmade = Fmt()\nmade.body()\n",
    )]);
    r.edit("p.py", "class Fmt:\n    def body", "class Fmt:\n    def text");
    let t = r.check();
    let b = section(&t, "BROKEN");
    assert!(b.contains("BROKEN: 1 place") && b.contains("p.py:12:"), "{t}");
    let c = section(&t, "NEEDS A LOOK");
    assert!(c.contains("p.py:3:") && c.contains("p.py:9:") && c.contains("some of those made from it"), "{t}");
}

#[test]
fn python_class_that_lacks_what_its_base_asks_for() {
    let r = Repo::with(&[
        (
            "shapes.py",
            "from abc import ABC, abstractmethod\n\n\nclass Shape(ABC):\n    @abstractmethod\n    def area(self):\n        ...\n\n    def double(self):\n        return self.area() * 2\n\n\nclass Plain(ABC):\n    def run(self):\n        ...\n",
        ),
        (
            "kinds.py",
            "from outside import Mixin\nfrom shapes import Plain, Shape\n\n\nclass Circle(Shape):\n    def area(self):\n        return 3\n\n\nclass Square(Shape):\n    def area(self):\n        return 4\n\n\nclass Round(Shape):\n    pass\n\n\nclass Oval(Round):\n    def area(self):\n        return 5\n\n    def name(self):\n        return 'oval'\n\n\nclass Mixed(Mixin, Shape):\n    def area(self):\n        return 6\n\n\nclass Base(Plain):\n    pass\n\n\nclass Job(Plain):\n    pass\n",
        ),
        ("main.py", "from kinds import Circle, Job, Mixed, Oval\n\nprint(Circle().double(), Oval().double(), Mixed(), Job())\n"),
    ]);
    assert!(!r.check().contains("MISSING A MEMBER"));

    // Python looks once: what is given to the class later does not help.
    r.edit("kinds.py", "class Circle(Shape):\n    def area", "class Circle(Shape):\n    def size");
    r.edit("main.py", "print(", "Circle.area = None\nprint(");
    let b = r.check();
    assert!(section(&b, "MISSING A MEMBER").contains("Circle has none"), "{b}");
    r.edit("kinds.py", "def size", "def area");

    r.edit("shapes.py", "    def double", "    @abstractmethod\n    def name(self):\n        ...\n\n    def double");
    r.edit("shapes.py", "    def run", "    @abstractmethod\n    def stop(self):\n        ...\n\n    def run");
    let a = r.check();
    let m = section(&a, "MISSING A MEMBER");
    // One is made, the other had all that was asked for and has no classes of its own.
    assert!(m.contains("kinds.py:5") && m.contains("Circle has none, and is made at main.py:4"), "{a}");
    assert!(m.contains("kinds.py:10") && m.contains("Square has none"), "{a}");
    assert!(m.contains("Job has none, and is made at main.py:4"), "{a}");
    r.undo();
    // It is made to be finished elsewhere now.
    r.edit("kinds.py", "        return 4\n", "        return 4\n\n    @abstractmethod\n    def side(self):\n        ...\n");
    r.edit("kinds.py", "from outside", "from abc import abstractmethod\nfrom outside");
    assert!(!r.check().contains("MISSING A MEMBER"), "{}", r.check());
    // Others finish it, have it, get it from who knows where, or never asked to be used.
    for other in ["Round", "Oval", "Mixed", "Base"] {
        assert!(!m.contains(other), "{other}: {a}");
    }
}

#[test]
fn python_objects_that_come_from_outside() {
    let r = Repo::with(&[
        ("shop.py", "class Item:\n    def variant_axes(self): ...\n    def get(self): ...\n\nclass Box:\n    def get(self): ...\n"),
        (
            "use.py",
            "import outside\nfrom outside import Thing\n\noutside.make('Item').variant_axes()\noutside.make('Item').get()\nThing.variant_axes()\noutside.variant_axes()\n",
        ),
    ]);
    r.edit("shop.py", "    def variant_axes(self): ...\n    def get(self): ...\n", "    size = 1\n");
    let a = r.check();
    // Only this project had such a name. `get` is what anything may have.
    assert!(
        section(&a, "NEEDS A LOOK")
            .contains("1 use of `.variant_axes`, which was Item.variant_axes, and nothing here has that name now: use.py:4"),
        "{a}"
    );
    assert!(!a.contains("use.py:5") && !a.contains("BROKEN"), "{a}");
}

#[test]
fn django_writes_some_methods_by_itself() {
    let r = Repo::with(&[
        (
            "shop/models.py",
            "from django.db import models\n\n\nclass Order(models.Model):\n    kind = models.CharField(max_length=9, choices=[('a', 'A')])\n\n    def get_kind_display(self):\n        return 'x'\n\n    def total(self):\n        return 1\n\n\ndef show(pk):\n    order = Order.objects.get(pk=pk)\n    order.get_kind_display()\n    order.total()\n",
        ),
        ("shop/__init__.py", ""),
    ]);
    r.edit("shop/models.py", "    def get_kind_display(self):\n        return 'x'\n\n    def total(self):\n        return 1\n\n", "");
    let a = r.check();
    let b = section(&a, "BROKEN");
    assert!(b.contains("BROKEN: 1 place") && b.contains("order.total()"), "{a}");
}

#[test]
fn python_mixin_beside_a_class_from_outside() {
    let r = Repo::with(&[("checks.py", "from outside import Case\n\n\nclass Own:\n    pass\n")]);
    let mixin = "from outside import Case\n\n\nclass Own:\n    pass\n\n\nclass Checks:\n    def look(self):\n        self.same(1, 2)\n\n\nclass Test(Checks, Case):\n    pass\n";
    r.write("checks.py", mixin);
    let a = r.check();
    assert!(!a.contains("NO SUCH MEMBER"), "{a}");
    // All of these are known.
    r.write("checks.py", &mixin.replace("(Checks, Case)", "(Checks, Own)"));
    assert!(section(&r.check(), "NO SUCH MEMBER").contains("checks.py:10"), "{}", r.check());
}

#[test]
fn django_that_is_installed() {
    let r = Repo::with(&[
        (".gitignore", ".venv\n"),
        (
            "a.py",
            "import django.core\nfrom django.db import models\n\n\nclass Order(models.Model):\n    def total(self): ...\n\n\nOrder.objects.first().total()\n",
        ),
    ]);
    r.write(".venv/pyvenv.cfg", "home = /usr/bin\n");
    for m in ["__init__", "core/__init__", "db/__init__", "db/models/__init__"] {
        r.write(&format!(".venv/lib/python3.12/site-packages/django/{m}.py"), "");
    }
    r.edit("a.py", "def total", "def sum");
    r.edit("a.py", "\nOrder.obj", "\nprint(django.db)\nOrder.obj");
    let a = r.check();
    assert!(section(&a, "BROKEN").contains("a.py:10") && !a.contains("NO SUCH MEMBER"), "{a}");
}

#[test]
fn finds_a_place_by_a_question() {
    let r = Repo::with(&[
        (
            "cart.ts",
            "/** Money back for what was returned. */\nexport function refund(n: number) { return -n }\nexport class Cart { total() { return 1 } }\n",
        ),
        ("mail.ts", "import { refund } from './cart'\nexport function sendInvoice(to: string) { return to + refund(1) }\n"),
        ("mail.test.ts", "import { sendInvoice } from './mail'\ntest('sends the invoice', () => { sendInvoice('a') })\n"),
    ]);
    let p = project::load(&r.0, None);
    let first = |q: &str| answer::find(&p, q, false).lines().nth(1).unwrap_or("").to_string();
    assert!(first("how are invoices sent?").contains("mail.ts:2 sendInvoice"), "{}", first("how are invoices sent?"));
    assert!(first("where is money given back").contains("cart.ts:2 refund"));
    assert!(first("Cart total").contains("Cart.total"));
    assert!(answer::uses_of(&p, "Cart total", false).starts_with("cart.ts:3 Cart.total"));
    assert!(answer::is_missing(&answer::find(&p, "kubernetes", false)));
}

#[test]
fn finds_a_place_that_says_it_in_other_words() {
    let r = Repo::with(&[(
        "store.ts",
        "export function addUser(u: string) { return u }\nexport function deleteUser(u: string) { return u }\nexport function useruploads(u: string) { return u }\n",
    )]);
    let p = project::load(&r.0, None);
    let first = |q: &str| answer::find(&p, q, false).lines().nth(1).unwrap_or("").to_string();
    assert!(first("remove a user").contains("deleteUser"), "{}", first("remove a user"));
    assert!(first("where are the uploads").contains("useruploads"), "{}", first("where are the uploads"));
}

#[test]
fn show_names_calls_that_leave_the_project() {
    let r = Repo::with(&[(
        "app.js",
        "const mixin = require('merge-descriptors')\nfunction make() {\n  const app = {}\n  mixin(app, {})\n  app.init()\n  return own(app)\n}\nfunction own(a) { return a }\nmodule.exports = make\n",
    )]);
    let t = answer::show(&project::load(&r.0, None), "make", false);
    assert!(t.contains("not followed: mixin, app.init\n") && t.contains("Uses 1 definition"), "{t}");
}

#[test]
fn a_call_on_one_of_two_classes_fits_both() {
    let r = Repo::with(&[
        ("tsconfig.json", r#"{ "compilerOptions": { "strict": true } }"#),
        (
            "a.ts",
            "export class Ok { isOk() { return true } both() {} }\nexport class Err { isOk() { return false } both() {} }\nexport type Result = Ok | Err\n",
        ),
        ("b.ts", "import { Result, Ok } from './a'\nexport const f = (r: Result) => r.isOk()\nexport const g = (r: Result) => r.both()\n"),
    ]);
    r.edit("a.ts", "class Ok { isOk() {", "class Ok { isOk(strict: boolean) {");
    let t = r.check();
    let s = section(&t, "CALLS THAT DO NOT FIT");
    assert!(s.contains("b.ts:2:") && !s.contains("b.ts:3:"), "{t}");
    r.undo();
    r.edit("a.ts", "class Ok { isOk() {", "class Ok { isOk(strict?: boolean) {");
    let t = r.check();
    assert!(!t.contains("DO NOT FIT"), "{t}");
}

#[test]
fn what_used_to_change_together_comes_first() {
    let r = Repo::with(&[
        ("package.json", r#"{ "devDependencies": { "vitest": "1" } }"#),
        ("src/core.ts", "export function core(n: number) {\n  return n\n}\n"),
        ("src/late.ts", "const known: Record<string, unknown> = {}\nexport const add = (n: string, f: unknown) => { known[n] = f }\n"),
        ("test/a.test.ts", "import { test } from 'vitest'\nimport { core } from '../src/core'\ntest('a', () => { core(1) })\n"),
        ("test/b.test.ts", "import { test } from 'vitest'\nimport { core } from '../src/core'\ntest('b', () => { core(1) })\n"),
        ("test/far.test.ts", "import { test } from 'vitest'\ntest('far', () => {})\n"),
    ]);
    for n in 2..5 {
        r.write("src/core.ts", &format!("export function core(n: number) {{\n  return n + {n}\n}}\n"));
        r.write(
            "test/b.test.ts",
            &format!("import {{ test }} from 'vitest'\nimport {{ core }} from '../src/core'\ntest('b', () => {{ core({n}) }})\n"),
        );
        r.write("test/far.test.ts", &format!("import {{ test }} from 'vitest'\ntest('far', () => {{ {n} }})\n"));
        r.commit();
    }
    r.write("src/core.ts", "export function core(n: number) {\n  return n * 2\n}\n");
    let t = section(&r.check(), "TESTS TO RUN");
    let at = |s: &str| t.find(s).unwrap_or(usize::MAX);
    assert!(at("test/b.test.ts") < at("test/a.test.ts"), "{t}");
    assert!(t.contains("test/far.test.ts") && t.contains("changed with this in 4 of 4 commits"), "{t}");
    // A comment needs no tests, whatever used to change with it.
    r.write("src/core.ts", "// says\nexport function core(n: number) {\n  return n + 4\n}\n");
    assert!(!r.check().contains("TESTS TO RUN"));
}
