//! C and C++: what `check` says after an edit of small projects.

use codescope::{answer, change, project};
use std::path::PathBuf;
use std::process::Command;

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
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
    for bad in ["BROKEN", "UNDECLARED", "NO SUCH", "DO NOT FIT", "MISSING A MEMBER", "NEW PROBLEMS", "DECLARED"] {
        assert!(!text.contains(bad), "should not report {bad}:\n{text}");
    }
}

/// A library in C with a program and a test of it.
fn shelf() -> Repo {
    Repo::with(&[
        (
            "CMakeLists.txt",
            "add_library(shelf src/shelf.c src/text.c)\ntarget_include_directories(shelf PUBLIC include)\nadd_executable(test_shelf test/test_shelf.c)\nadd_test(NAME test_shelf COMMAND test_shelf)\n",
        ),
        (
            "include/shelf.h",
            "#ifndef SHELF_H\n#define SHELF_H\n#include <stddef.h>\n#ifdef __cplusplus\nextern \"C\" {\n#endif\n#define SHELF_MAX 16\n#define SHELF_AT(s, i) ((s)->items[(i)])\ntypedef struct item {\n    int id;\n    size_t weight;\n} item_t;\ntypedef int (*visit_fn)(const item_t *item, void *with);\ntypedef struct shelf {\n    item_t items[SHELF_MAX];\n    size_t used;\n    visit_fn visit;\n} shelf;\nenum shelf_state { SHELF_EMPTY, SHELF_FULL };\nint shelf_add(shelf *s, item_t item);\nenum shelf_state shelf_state_of(const shelf *s);\nint shelf_each(shelf *s, visit_fn fn, void *with);\n#ifdef __cplusplus\n}\n#endif\n#endif\n",
        ),
        (
            "src/shelf.c",
            "#include \"shelf.h\"\n#include \"text.h\"\n#include <stdio.h>\n\nstatic int print_item(const item_t *item, void *with) {\n    printf(\"%s%d\", (const char *)with, item->id);\n    return text_width(\"x\");\n}\n\nint shelf_add(shelf *s, item_t item) {\n    if (s->used == SHELF_MAX)\n        return -1;\n    SHELF_AT(s, s->used) = item;\n    s->used++;\n    s->visit = print_item;\n    return 0;\n}\n\nenum shelf_state shelf_state_of(const shelf *s) {\n#ifdef SHELF_LOOSE\n    return loose_state(s);\n#else\n    return s->used == SHELF_MAX ? SHELF_FULL : SHELF_EMPTY;\n#endif\n}\n\nint shelf_each(shelf *s, visit_fn fn, void *with) {\n    for (size_t i = 0; i < s->used; i++)\n        fn(&s->items[i], with);\n    return 0;\n}\n",
        ),
        ("src/text.h", "int text_width(const char *s);\n"),
        (
            "src/text.c",
            "#include \"text.h\"\n#include <string.h>\nstatic int print_item(int a) { return a; }\nint text_width(const char *s) { return (int)strlen(s) + print_item(0); }\n",
        ),
        (
            "test/test_shelf.c",
            "#include <assert.h>\n#include \"shelf.h\"\n\nstatic int count(const item_t *item, void *with) {\n    (void)item;\n    return ++*(int *)with;\n}\n\nint main(void) {\n    shelf s = {.used = 0};\n    item_t it = {.id = 1, .weight = 2};\n    int n = 0;\n    shelf_add(&s, it);\n    shelf_each(&s, count, &n);\n    assert(n == 1);\n    return 0;\n}\n",
        ),
    ])
}

#[test]
fn c_project() {
    let r = shelf();
    quiet(&r.check());
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());

    // A field, used through an arrow, a macro and a designated value.
    r.edit("include/shelf.h", "size_t weight;", "size_t grams;");
    let t = r.check();
    assert!(section(&t, "BROKEN").contains("test/test_shelf.c:11"), "{t}");
    r.undo();
    r.edit("include/shelf.h", "item_t items[SHELF_MAX];", "item_t things[SHELF_MAX];");
    let t = r.check();
    assert!(t.contains("src/shelf.c:29"), "{t}");
    r.undo();

    // One more to pass: callers, and a declaration that says otherwise.
    r.edit("include/shelf.h", "int shelf_add(shelf *s, item_t item);", "int shelf_add(shelf *s, item_t item, int row);");
    r.edit("src/shelf.c", "int shelf_add(shelf *s, item_t item) {", "int shelf_add(shelf *s, item_t item, int row) {");
    let t = r.check();
    assert!(section(&t, "DO NOT FIT").contains("test/test_shelf.c:13") || t.contains("test/test_shelf.c:13"), "{t}");
    r.undo();
    r.edit("src/shelf.c", "int shelf_add(shelf *s, item_t item) {", "int shelf_add(shelf *s, item_t item, int row) {");
    let t = r.check();
    assert!(section(&t, "DECLARED ANOTHER WAY").contains("src/shelf.c:10"), "{t}");
    r.undo();

    // A function passed on is called with two.
    r.edit("test/test_shelf.c", "count(const item_t *item, void *with) {", "count(const item_t *item) { void *with = 0;");
    assert!(r.check().contains("test/test_shelf.c:14"), "{}", r.check());
    r.undo();

    // `static` is of one file: the other of that name is not meant.
    r.edit("src/shelf.c", "static int print_item(const", "static int show_item(const");
    let t = r.check();
    assert!(section(&t, "BROKEN").contains("src/shelf.c:15") && !t.contains("src/text.c"), "{t}");
}

#[test]
fn c_stays_quiet() {
    let r = shelf();
    // In a branch, of a header that is not there, or made by a macro.
    r.write(
        "src/more.c",
        "#include \"shelf.h\"\n#include <stdlib.h>\n#ifdef HAVE_ZSTD\n#include <zstd.h>\n#endif\n#define MAKE(name) static int name##_run(void) { return 0; }\nMAKE(first)\n#ifdef HAVE_ZSTD\nstatic int pack(void) { return ZSTD_versionNumber(); }\n#endif\n#if defined(_WIN32)\nint more(void) {\n#else\nint more(int a) {\n#endif\n    return first_run() + (int)strtol(\"1\", NULL, 10);\n}\n",
    );
    quiet(&r.check());
    // Renamed everywhere.
    for f in ["include/shelf.h", "src/shelf.c", "test/test_shelf.c"] {
        r.edit(f, "shelf_each", "shelf_visit");
    }
    quiet(&r.check());
    // And one that is nowhere.
    r.edit("src/more.c", "first_run() +", "second_run() + shelf_drop(0) +");
    let t = section(&r.check(), "UNDECLARED");
    assert!(t.contains("shelf_drop"), "{t}");
}

#[test]
fn c_include_and_tests() {
    let r = shelf();
    r.edit("src/shelf.c", "#include \"text.h\"\n", "");
    let t = r.check();
    assert!(section(&t, "BROKEN").contains("src/shelf.c:6") || t.contains("text_width"), "{t}");
    r.undo();
    r.edit("src/shelf.c", "return 0;\n}\n\nenum", "return 1;\n}\n\nenum");
    let t = r.check();
    assert!(t.contains("test/test_shelf.c") && t.contains("ctest --test-dir build -R '^(test_shelf)$'"), "{t}");
}

/// A library in C++ with a test.
fn shapes() -> Repo {
    Repo::with(&[
        ("CMakeLists.txt", "add_library(shapes src/circle.cpp)\ninclude_directories(include)\n"),
        (
            "include/shapes/shape.hpp",
            "#pragma once\n#include <memory>\n#include <string>\n#include <vector>\n\nnamespace shapes {\n\nclass Shape {\npublic:\n    virtual ~Shape() = default;\n    virtual double area() const = 0;\n    virtual std::string name(int depth) const { return \"shape\"; }\n    int id() const { return id_; }\nprotected:\n    explicit Shape(int id) : id_(id) {}\n    int id_;\n};\n\ntemplate <typename T>\nT twice(T v) { return v + v; }\n\nstd::unique_ptr<Shape> make(const std::string &kind, double size = 1.0);\n\nusing Shapes = std::vector<std::unique_ptr<Shape>>;\n\n}  // namespace shapes\n",
        ),
        (
            "include/shapes/circle.hpp",
            "#pragma once\n#include \"shapes/shape.hpp\"\n\nnamespace shapes {\n\nclass Circle : public Shape {\npublic:\n    Circle(int id, double r);\n    double area() const override;\n    std::string name(int depth) const override;\n    double radius() const { return r_; }\nprivate:\n    double r_;\n};\n\n}  // namespace shapes\n",
        ),
        (
            "src/circle.cpp",
            "#include \"shapes/circle.hpp\"\n\nnamespace shapes {\n\nCircle::Circle(int id, double r) : Shape(id), r_(r) {}\n\ndouble Circle::area() const { return 3.14 * r_ * this->r_; }\n\nstd::string Circle::name(int depth) const { return std::string(depth, ' ') + \"circle\"; }\n\nstd::unique_ptr<Shape> make(const std::string &kind, double size) {\n    auto c = std::make_unique<Circle>(1, size);\n    if (c->radius() > 3 && kind.size() > 2) return nullptr;\n    return c;\n}\n\n}  // namespace shapes\n",
        ),
        (
            "test/shapes_test.cc",
            "#include <gtest/gtest.h>\n#include \"shapes/circle.hpp\"\n\nusing namespace shapes;\n\nTEST(Shapes, Area) {\n    Circle c(1, 2.0);\n    Shapes all;\n    all.push_back(make(\"circle\"));\n    for (const auto &s : all) EXPECT_GT(s->area(), twice(1.0));\n    EXPECT_EQ(c.id(), 1);\n}\n",
        ),
    ])
}

#[test]
fn cpp_project() {
    let r = shapes();
    quiet(&r.check());
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());

    // Through a smart pointer in a container, two aliases away.
    r.edit("include/shapes/shape.hpp", "virtual double area() const = 0;", "virtual double surface() const = 0;");
    let t = r.check();
    assert!(t.contains("test/shapes_test.cc:10"), "a use through `auto`:\n{t}");
    assert!(t.contains("include/shapes/circle.hpp:9"), "`override` of nothing:\n{t}");
    r.undo();

    // A constructor with one more, and a default that is gone.
    r.edit("include/shapes/circle.hpp", "Circle(int id, double r);", "Circle(int id, double r, int colour);");
    r.edit("src/circle.cpp", "Circle::Circle(int id, double r) :", "Circle::Circle(int id, double r, int colour) :");
    let t = r.check();
    assert!(t.contains("test/shapes_test.cc:7") && t.contains("src/circle.cpp:12"), "{t}");
    r.undo();
    r.edit("include/shapes/shape.hpp", "double size = 1.0);", "double size);");
    let t = r.check();
    assert!(t.contains("test/shapes_test.cc:9"), "{t}");
    r.undo();

    // Something new that every shape must have.
    r.edit(
        "include/shapes/shape.hpp",
        "virtual double area() const = 0;",
        "virtual double area() const = 0;\n    virtual int sides() const = 0;",
    );
    let t = r.check();
    assert!(t.contains("sides") && t.contains("Circle"), "{t}");
    r.undo();

    // A member that is not there.
    r.edit("src/circle.cpp", "this->r_;", "this->rad_;");
    let t = r.check();
    assert!(t.contains("rad_"), "{t}");
}

#[test]
fn cpp_stays_quiet() {
    let r = shapes();
    r.write(
        "src/more.cpp",
        "#include \"shapes/circle.hpp\"\n#include <boost/any.hpp>\n#include <map>\n\nusing namespace std;\n\nnamespace {\n\nstruct Key { int a; bool operator<(const Key &o) const { return a < o.a; } };\n\ntemplate <class T, class U = typename T::other>\nclass Box : public T {\npublic:\n    using T::T;\n    void go() { this->start(); T::stop(); U u; u.run(); }\n};\n\nenum class Way { Up, Down };\n\n}  // namespace\n\nint more(map<Key, vector<string>> &m) {\n    boost::any x = 1;\n    auto [it, ok] = m.insert({Key{1}, {}});\n    auto f = [&](auto &v) { return v.size() + it->second.size(); };\n    Way w = Way::Up;\n    return ok ? static_cast<int>(f(m)) : (w == Way::Down);\n}\n",
    );
    quiet(&r.check());
    // Another overload takes nothing away.
    r.edit(
        "include/shapes/shape.hpp",
        "int id() const { return id_; }",
        "int id() const { return id_; }\n    void id(int to) { id_ = to; }",
    );
    quiet(&r.check());
}

#[test]
fn c_what_builds_and_macros_bring() {
    let r = shelf();
    // A header made by the build, one name in two systems, functions made by macros.
    r.write("config.h.in", "#undef HAVE_POLL\n#define VERSION_TEXT \"@VERSION@\"\n");
    r.write("os/unix/proc.h", "int proc_start(int a, int b);\n");
    r.write("os/win/proc.h", "int proc_start(int a);\n");
    r.write(
        "src/run.c",
        "#include \"config.h\"\n#include <proc.h>\n#include <stdio.h>\n#define EACH(body) do { body } while (0)\n#define UNUSED(x) x __attribute__((unused))\n#define test_case(name) void name(void)\ntest_case(first_case) {\n    puts(VERSION_TEXT);\n}\nint run(int UNUSED(level)) {\n    EACH({ char *kept = \"a\"; puts(kept); });\n    first_case();\n    return proc_start(1);\n}\n",
    );
    quiet(&r.check());
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());
}

#[test]
fn cpp_enums_and_errors() {
    let r = shapes();
    r.write(
        "src/way.cpp",
        "#include <stdexcept>\n#include <string>\n\nenum class Way { Up = 1, Down = 2, Any = Up | Down };\nusing enum Way;\nstatic const std::string QUOTE(\"'\");\n\nclass Lost : public std::runtime_error {\npublic:\n    explicit Lost(const std::string &s) : std::runtime_error(QUOTE + s + QUOTE) {}\n    const char *what() const noexcept override { return \"lost\"; }\n};\n\nint way(Way w) { return w == Up ? 1 : throw Lost(\"way\"); }\n",
    );
    r.commit();
    quiet(&r.check());
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());
    r.edit("src/way.cpp", "std::string QUOTE(", "std::string MARK(");
    let t = r.check();
    assert!(section(&t, "BROKEN").contains("src/way.cpp:10"), "a name in a class based on one of std:\n{t}");
}

#[test]
fn c_headers_of_other_systems() {
    let r = Repo::with(&[
        (
            "include/net.h",
            "#ifndef NET_H\n#define NET_H\n#ifdef _WIN32\n#include \"net/win.h\"\n#else\n#include \"net/unix.h\"\n#endif\n#include \"net/errno.h\"\n#define HANDLE_FIELDS \\\n  void *data; \\\n  HANDLE_PRIVATE_FIELDS\nstruct handle {\n  HANDLE_FIELDS\n};\nstruct stream {\n  HANDLE_FIELDS\n  STREAM_FIELDS\n};\nint net_open(struct handle *h);\n#endif\n",
        ),
        ("include/net/errno.h", "#include <errno.h>\n#define NET_EAGAIN (-EAGAIN)\n"),
        (
            "include/net/win.h",
            "#include <winsock2.h>\n#include <windows.h>\n#define HANDLE_PRIVATE_FIELDS int flags;\n#define STREAM_FIELDS int reqs;\n",
        ),
        ("include/net/unix.h", "#include <stdint.h>\n#define HANDLE_PRIVATE_FIELDS unsigned flags;\n#define STREAM_FIELDS int fd;\n"),
        (
            "src/net.c",
            "#include \"net.h\"\n#define Array(T) struct { T *items; int n; }\n\nint net_open(struct handle *h) {\n  struct stream s;\n  Array(int) a;\n  a.n = 0;\n  s.fd = 1;\n  h->flags = 0;\n  return a.n + s.fd + s.flags + NET_EAGAIN;\n}\n",
        ),
        ("src/main.c", "#include \"net.h\"\n\nint main(void) {\n  struct handle h;\n  return net_open(&h);\n}\n"),
    ]);
    quiet(&r.check());
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());

    // What the header for Windows needs is not known, but it is not for this one.
    r.edit("src/main.c", "net_open(&h)", "net_start(&h)");
    let t = r.check();
    assert!(section(&t, "UNDECLARED").contains("src/main.c:5"), "{t}");
    r.undo();
    r.edit("src/net.c", "int net_open(struct handle *h)", "int net_open(struct handle *h, int now)");
    let t = r.check();
    assert!(section(&t, "DECLARED ANOTHER WAY").contains("src/net.c:4"), "{t}");
}

#[test]
fn cpp_a_header_that_stands_on_its_own() {
    let r = Repo::with(&[
        (
            "include/kit.hpp",
            "#pragma once\n#include <string>\n#include <utility>\n\nnamespace kit {\n\ntemplate <typename T, typename C = char>\nstruct Show;\n\ntemplate <typename C>\nstruct Show<int, C> {\n  void mark(char c) { open_ = c; }\n  char open_ = '[';\n};\n\ninline int twice(int size) { return size * 2; }\n\ntemplate <typename T>\nusing shown = decltype(show_as(std::declval<const T &>()));\n\ntemplate <typename R>\nauto all(R &&range) -> std::pair<decltype(std::begin(range)), decltype(std::end(range))> {\n  return {range.begin(), range.end()};\n}\n\n}  // namespace kit\n",
        ),
        (
            "tests/kit_test.cpp",
            "#include <catch2/catch_all.hpp>\n#include \"kit.hpp\"\n\nint show_as(int v) { return v; }\n\nTEST_CASE(\"size\") {\n  struct addrinfo hints {};\n  hints.ai_family = 1;\n  REQUIRE(kit::twice(2) == 4);\n}\n",
        ),
        ("src/kit.cppm", "module;\n#include \"kit.hpp\"\nexport module kit;\nexport namespace kit { int once(int); }\n"),
        ("tests/module_test.cpp", "import kit;\n\nint main() { return kit::once(1); }\n"),
    ]);
    quiet(&r.check());
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());

    // The test library is not here, but the header never needed anything of it.
    r.edit("include/kit.hpp", "return size * 2;", "return size_of_it * 2;");
    let t = r.check();
    assert!(section(&t, "UNDECLARED").contains("include/kit.hpp:16"), "{t}");
    r.undo();
    // In one version of a template it is clear which one is meant.
    r.edit("include/kit.hpp", "{ open_ = c; }", "{ opened_ = c; }");
    let t = r.check();
    assert!(section(&t, "UNDECLARED").contains("include/kit.hpp:12"), "{t}");
    r.undo();
    // The test itself may get any name from there.
    r.edit("tests/kit_test.cpp", "REQUIRE(kit::twice(2) == 4);", "REQUIRE(kit::twice(2) == Approx(4));");
    quiet(&r.check());
}

#[test]
fn c_macros_that_declare() {
    let r = Repo::with(&[
        (
            "macro.h",
            "#pragma once\n#include <stdint.h>\n#include <stddef.h>\n#define _packed_ __attribute__((packed))\n#define _pure_ __attribute__((pure))\n#define FOREACH(i, l) for (typeof(*(l)) *(i) = (l); *(i); (i)++)\n#define ENUM_S64(id) id : int64_t\n#define FIELD(_name, _type) { .name = #_name, .type = &type_##_type }\n#define TABLE(_name, ...) const struct field table_##_name[] = { __VA_ARGS__ }\n#define PARSE_ARGS const char *file, int line, void *data\n",
        ),
        (
            "base.h",
            "#pragma once\n#include \"macro.h\"\nstruct field { const char *name; const int *type; };\nextern const int type_Stamp;\ntypedef enum ENUM_S64(mode_t2) {\n  MODE_A = 1,\n  MODE_B,\n} mode_t2;\ntypedef struct {\n  int id;\n} _packed_ BASE_PATH;\n#define HEADER_CONTENTS { int magic; int size; }\nstruct Header HEADER_CONTENTS;\ntypedef int (*parser)(PARSE_ARGS);\nstatic inline int _pure_ is_mode(int m) { return m == MODE_A || m == MODE_B; }\n",
        ),
        (
            "main.c",
            "#include \"base.h\"\n#if HAVE_HTTP\n#include <http/daemon.h>\n#endif\n\nstatic TABLE(all, FIELD(at, Stamp), FIELD(until, Stamp));\n\nunion _packed_ any { int a; char b[4]; };\n\nstruct box {\n  union _packed_ {\n    int width;\n    char raw[4];\n  };\n};\n\nint run(parser p, struct Header *h, BASE_PATH *b, struct box *x, const char *words) {\n  int n = h->magic + b->id + x->width + is_mode(3);\n  FOREACH(entry, words)\n    n += *entry;\n  if (n == HTTP_NO)\n    return HTTP_YES;\n  return p(\"a\", 1, NULL) + (int) table_all[0].type[0] + n;\n}\n",
        ),
    ]);
    quiet(&r.check());
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());
    r.edit("main.c", "x->width", "x->height");
    let t = r.check();
    assert!(section(&t, "NO SUCH MEMBER").contains("main.c:18"), "{t}");
    r.undo();
    r.edit("base.h", "  MODE_B,\n", "  MODE_C,\n");
    let t = r.check();
    assert!(t.contains("base.h:15"), "{t}");
}

#[test]
fn cpp_macros_that_declare() {
    let r = Repo::with(&[
        (
            "store.h",
            "#pragma once\n#include <string>\n#include <utility>\n#define nonnull_\n#define RESTRICT __restrict\n#define BOTH(ret, fn, ...) \\\n  ret fn(__VA_ARGS__);     \\\n  ret fn##Later(__VA_ARGS__);\n\nclass Base {\n public:\n  virtual ~Base() = 0;\n  virtual int put(int a) = 0;\n  virtual int put(int a, int b) { return a + b; }\n};\n\nclass Middle : public Base {\n public:\n  int put(int a, int b) override { return b - a; }\n};\n\nclass Store : public Middle {\n public:\n  int put(int a) override { return a; }\n  BOTH(int, get, int key, int *into);\n  int get(int key, int *into, int size, bool *found);\n  template <class T>\n  int add(T value) requires(sizeof(T) > 1)\n  {\n    return size_ + int(value);\n  }\n  int last() { return size_; }\n\n private:\n  int size_ = 0;\n};\n\ninline void fill(std::string *nonnull_ into, int n) { into->append(n, 'x'); }\nvoid later(std::string *nonnull_ into, int &&n);\nint first(const int (&key)[4], int n);\n",
        ),
        (
            "main.cc",
            "#include \"store.h\"\n\nint one() { return 1; }\n\ntemplate <class F>\nstruct Ref {\n  Ref(F *f) : f_(f) {}\n  int operator()() { return f_(); }\n  F *f_;\n};\n\nint main() {\n  Store s;\n  int out = 0;\n  int *RESTRICT p = &out;\n  Ref<int()> ref(one);\n  std::string t;\n  fill(&t, 2);\n  s.get(1, p);\n  return s.put(1) + s.add(2L) + s.last() + ref() + *p;\n}\n",
        ),
    ]);
    quiet(&r.check());
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());
    r.edit("store.h", "int last()", "int final_one()");
    let t = r.check();
    assert!(t.contains("main.cc:20"), "{t}");
}

/// What is made in other ways than most: by a macro, out of its space, for a test.
#[test]
fn cpp_said_in_other_ways() {
    let r = Repo::with(&[
        (
            "a.h",
            "#pragma once\n#include <array>\n#define API\n#define MAKE(cv) \\\n  template <class R> struct Impl<R() cv> { \\\n    template <class F> using Valid = R; \\\n  };\n\
         namespace ns {\nclass Fwd;\ntemplate <class S> struct Impl {};\nMAKE(const)\nMAKE()\n\
         template <class S, class F> using Can = typename Impl<S>::template Valid<F>;\n\
         API template <class T> class Store { public: void push(T); };\n}\n",
        ),
        (
            "a.cc",
            "#include \"a.h\"\nclass ns::Fwd { public: static int join(int a) { return a; } };\nint f() { return ns::Fwd::join(1); }\n\
         namespace ns { int g() { Store<int> s; s.push(1); return Fwd::join(2); } }\nstruct Dummy {};\nvoid one(Dummy) {}\nvoid h() {\n\
         \x20 void (*all[])(Dummy d) = { &one, };\n  int n = sizeof(all) / sizeof(all[0]);\n  all[n - 1](Dummy());\n}\n\
         bool un(const char* src, const std::array<signed char, 256>& un64) {\n  int temp;\n\
         \x20 if (!src[0] || ((temp = ((unsigned(un64[src[0]]) << 18) | (unsigned(un64[src[1]])))) & 0x8000)) return false;\n  return temp;\n}\n",
        ),
        (
            "test.cc",
            "#include <gtest/gtest.h>\n#include \"a.h\"\nnamespace testing { namespace { int mine() { return 1; } } }\n\
         testing::AssertionResult ok() { return testing::AssertionSuccess() << testing::mine(); }\n\
         TEST(A, B) { EXPECT_TRUE(ok()); ns::Store<int> s; s.push(2); }\nint main(int c, char** v) { testing::InitGoogleTest(&c, v); return RUN_ALL_TESTS(); }\n",
        ),
    ]);
    quiet(&r.check());
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());
}

/// Names that are gone, where a good part of what is around cannot be known.
#[test]
fn cpp_gone_from_hazy_places() {
    let r = Repo::with(&[
        (
            "log.h",
            "#pragma once\n#include <string>\n#ifdef OTHER_FMT\n#include <other/fmt.h>\n#endif\n#define LOG_BEGIN namespace log { inline namespace v1 {\n#define LOG_END } }\nLOG_BEGIN\nnamespace detail {\n\
             inline int allocate(int n) { return n; }\n}\n\
             template <class T> class buffer {\n public:\n  int size() const { return 0; }\n};\n\
             template <class T> class memory : public buffer<T> {\n  int count_ = 0;\n public:\n  int grow(int by) { int next = by + 1; count_ = next; return detail::allocate(next); }\n};\nLOG_END\n",
        ),
        (
            "test.cc",
            "#include <catch2/catch_all.hpp>\n#include \"log.h\"\nstatic int pad(int n) { return n; }\nTEST_CASE(\"grow\") { log::memory<int> m; REQUIRE(m.grow(pad(1)) == 2); }\n",
        ),
    ]);
    quiet(&r.check());
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());
    r.edit("log.h", "inline int allocate(", "inline int take(");
    assert!(r.check().contains("log.h:19"), "gone from a space a macro opens:\n{}", r.check());
    r.undo();
    r.edit("log.h", "int next = by", "int then = by");
    assert!(r.check().contains("log.h:19"), "in a class with a base that waits:\n{}", r.check());
    r.undo();
    r.edit("test.cc", "int pad(", "int fill(");
    assert!(r.check().contains("test.cc:4"), "beside a test library:\n{}", r.check());
}

/// A copy of a part of a library, and the rest of it is somewhere else.
#[test]
fn cpp_part_of_a_library() {
    let r = Repo::with(&[
        ("own.h", "#pragma once\nnamespace own { inline int one() { return 1; } }\n"),
        ("shim.h", "#pragma once\nnamespace folly { struct Unit {}; }\n"),
        (
            "a.cc",
            "#include \"own.h\"\n#include \"shim.h\"\n#ifdef USE_FOLLY\n#include \"folly/Executor.h\"\n#endif\nint a() { return own::one(); }\n",
        ),
    ]);
    r.edit(
        "a.cc",
        "int a() {",
        "#ifdef USE_FOLLY\nstatic folly::Executor* run = nullptr;\nvoid go() { folly::start(run); }\n#endif\nint a() {",
    );
    quiet(&r.check());
    r.undo();
    r.edit("own.h", "int one()", "int first()");
    assert!(r.check().contains("a.cc:6"), "{}", r.check());
}

/// A header that is not here could declare it, so it is no more than worth a look.
#[test]
fn names_that_may_be_of_a_header_that_is_not_here() {
    let r = Repo::with(&[
        ("a.h", "#include <acme/ssl.h>\nint my_one(int a);\n"),
        ("a.c", "#include \"a.h\"\nint my_one(int a) { return a; }\nint go(void *s) { ACME_new(s); return my_one(1); }\n"),
    ]);
    r.edit("a.c", "return my_one(1)", "return my_two(1)");
    let out = r.check();
    assert!(out.contains("Nothing is broken for certain") && out.contains("nothing here declares `my_two`"), "{out}");
    r.undo();
    r.edit("a.c", "ACME_new(s);", "ACME_new(s); ACME_free(s);");
    quiet(&r.check());
}

/// Renames that only show once spaces, class macros and templates are followed.
#[test]
fn cpp_renames_far_from_their_uses() {
    let r = Repo::with(&[
        ("ns.h", "#pragma once\n#define SPACE lib\n#define LIB_BEGIN namespace SPACE {\n#define LIB_END }\n"),
        (
            "lib.h",
            "#pragma once\n#include \"ns.h\"\n#define ERROR_DEF(name) \\\n  explicit name(int code) : code_(code) {} \\\n  int code_;\nLIB_BEGIN\n\
             void drop(int id);\nclass [[deprecated(\"old\")]] Old {\n public:\n  int one() const { return 1; }\n};\n\
             class Failure {\n  ERROR_DEF(Failure)\n public:\n  static Failure Lost() { return Failure(1); }\n};\nLIB_END\n\
             template <class T, class E = void> struct kind { static const int value = 0; };\ntemplate <class E> struct kind<int, E> { static const int value = 1; };\n",
        ),
        ("late.h", "#pragma once\n#include \"lib.h\"\ninline int early(int a) { return a; }\n"),
        ("lib.cc", "#include \"lib.h\"\nLIB_BEGIN\nvoid drop(int id) { (void)id; }\nLIB_END\n"),
        (
            "use.cc",
            "#include \"late.h\"\nstruct Box { void drop() {} };\nint main() {\n  lib::drop(1);\n  Box().drop();\n  lib::Old old;\n\
             \x20 if (old.one()) throw lib::Failure::Lost();\n  return early(kind<int>::value);\n}\n",
        ),
    ]);
    quiet(&r.check());
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());
    r.edit("lib.h", "void drop(", "void leave(");
    r.edit("lib.cc", "void drop(", "void leave(");
    let t = r.check();
    assert!(section(&t, "BROKEN").contains("use.cc:4") && !t.contains("use.cc:5"), "a macro names the space another opens:\n{t}");
    r.undo();
    r.edit("lib.h", "static Failure Lost()", "static Failure Gone()");
    assert!(section(&r.check(), "BROKEN").contains("use.cc:7"), "of a class that a macro fills:\n{}", r.check());
    r.undo();
    r.edit("lib.h", "class E = void> struct kind", "class E = void> struct sort");
    let t = r.check();
    assert!(section(&t, "UNDECLARED").contains("lib.h:19"), "only a version of it is left:\n{t}");
    r.undo();
    r.edit("lib.h", "void drop(int id);", "void drop(int id);\ninline int two() { return early(2); }");
    let t = r.check();
    assert!(section(&t, "UNDECLARED").contains("lib.h:8"), "of a header that includes this one first:\n{t}");
}

/// A name that no header can have: those of Windows and of OpenSSL are not here, but what is in them is known.
#[test]
fn cpp_knows_what_headers_that_are_not_here_have() {
    let r = Repo::with(&[
        (
            "net.h",
            "#pragma once\n#ifdef _WIN32\n#include <winsock2.h>\n#include <windows.h>\n#endif\n#ifdef NET_TLS\n#include <openssl/ssl.h>\n#endif\n\
             #ifdef NET_ODD\n#ifdef NET_ODDER\n#include <odd/one.h>\n#else\n#include <odd/two.h>\n#endif\n#endif\n#include <chrono>\n\
             using namespace std::chrono;\ninline int net_wait(int ms) { return ms; }\ninline int net_open(int fd) { return net_wait(fd); }\n",
        ),
        ("main.cc", "#include \"net.h\"\nint main() {\n  return net_open(1) + net_wait(2);\n}\n"),
    ]);
    quiet(&r.check());
    r.edit("net.h", "return net_wait(fd)", "return net_wait_for(fd)");
    let t = r.check();
    assert!(section(&t, "UNDECLARED").contains("net.h:19"), "no header has it:\n{t}");
    r.undo();
    for known in ["WSAGetLastError", "SSL_library_init", "X509_free", "duration_cast", "memset"] {
        r.edit("net.h", "return net_wait(fd)", &format!("return {known}(fd)"));
        quiet(&r.check());
        r.undo();
    }
}

#[test]
fn c_struct_and_variable_of_one_name() {
    let r = Repo::with(&[(
        "a.c",
        "int f(void) {\n  struct cpu { int idle; };\n  unsigned cpu = 1;\n  struct cpu t;\n  t.idle = 2;\n  return t.idle + cpu;\n}\n",
    )]);
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());
}

#[test]
fn cpp_definitions_and_calls_that_do_not_fit() {
    let r = Repo::with(&[
        (
            "api.h",
            "#pragma once\n#define API __attribute__((visibility(\"default\")))\n#define OLD(why) __attribute__((deprecated(why)))\n#define NOTE(x) do_note(x)\nvoid do_note(int);\n",
        ),
        (
            "reader.h",
            "#pragma once\n#include <string>\n#include \"api.h\"\nstruct Node { int id; };\nclass API Reader {\n public:\n  OLD(\"use the other\")\n  Reader();\n\
             \x20 bool read(int a);\n  bool add(Node* n, std::string* err, int at);\n  Node* add(const std::string& name, std::string* err);\n};\n",
        ),
        (
            "reader.cc",
            "#include \"reader.h\"\nReader::Reader() {}\nbool Reader::read(int a) { NOTE(a); return a > 0; }\n\
             bool Reader::add(Node* n, std::string* err, int at) { return n && err && at; }\n\
             Node* Reader::add(const std::string& name, std::string* err) { Node* n = nullptr; add(n, err, 1); return n; }\n",
        ),
        ("other.cc", "static int helper(int a) { return a; }\nint other() { return helper(1); }\n"),
        (
            "main.cc",
            "#include \"reader.h\"\nstatic int helper(int a, int b) { return a + b; }\nint main() { Reader r; return r.read(helper(1, 2)); }\n",
        ),
    ]);
    quiet(&r.check());
    r.edit("reader.cc", "Reader::read(int a)", "Reader::read(int a, int b)");
    let t = r.check();
    assert!(t.contains("DECLARED ANOTHER WAY") && t.contains("reader.cc:3"), "its class says otherwise:\n{t}");
    r.undo();
    r.edit("reader.cc", "add(n, err, 1)", "add(n, err)");
    let t = r.check();
    assert!(section(&t, "CALLS THAT DO NOT FIT").contains("reader.cc:5"), "a `Node*` is no string:\n{t}");
    r.undo();
    r.edit("main.cc", "helper(1, 2)", "helper(1)");
    let t = r.check();
    assert!(section(&t, "CALLS THAT DO NOT FIT").contains("main.cc:3"), "that of another source cannot be meant:\n{t}");
    r.undo();
    r.edit("api.h", "#define NOTE(x) do_note(x)\n", "#undef NOTE\n");
    let t = r.check();
    assert!(t.contains("reader.cc:3"), "`#undef` is no promise that it is defined:\n{t}");
}

/// What a file made by the build is made from is included under its later name.
#[test]
fn c_an_edit_of_what_a_header_is_made_from() {
    let r = Repo::with(&[
        ("t/all.h.in", "#include <stdlib.h>\n#include \"made/@name@.h\"\n"),
        ("t/bench.h", "static inline void bench(void *p) { free_sized(p, 0); }\n"),
        ("t/one.c", "#include \"all.h\"\n#include \"bench.h\"\nint main(void) { bench(0); return 0; }\n"),
        ("other.c", "int other(void) { return 1; }\n"),
    ]);
    r.edit("t/all.h.in", "#include <stdlib.h>\n", "#include <stdio.h>\n#include <stdlib.h>\n");
    r.edit("other.c", "return 1", "return 2");
    quiet(&r.check());
}

#[test]
fn cpp_a_header_of_std_that_is_needed() {
    let r = Repo::with(&[
        (
            "a.cc",
            "#include <regex>\n#include <string>\nbool fits(const std::string& s) { return std::regex_match(s, std::regex(\"a+\")); }\n",
        ),
        ("b.cc", "#include <iostream>\n#include <vector>\nvoid f(const std::vector<int>& v) { for (int i : v) std::cout << i; }\n"),
    ]);
    quiet(&r.check());
    r.edit("a.cc", "#include <regex>\n", "");
    let t = r.check();
    assert!(section(&t, "UNDECLARED").contains("a.cc:2"), "nothing brings std::regex:\n{t}");
    r.undo();
    // `<string>` comes with `<regex>` in every library.
    r.edit("a.cc", "#include <string>\n", "");
    quiet(&r.check());
}

/// `#ifndef NO_X` around a whole file says nothing about what is in it.
#[test]
fn cpp_a_file_in_one_big_condition() {
    let r = Repo::with(&[
        (
            "log.h",
            "#pragma once\n#ifndef LOG_DISABLED\n#include <string>\nnamespace log {\nstruct Sink { int level; void put(const std::string& s); };\n\
             inline int level_of(const Sink& s) { return s.level; }\n}\n#endif\n",
        ),
        ("main.cc", "#include \"log.h\"\nint main() { log::Sink s{}; return log::level_of(s); }\n"),
    ]);
    quiet(&r.check());
    r.edit("log.h", "int level_of(const Sink& s) { return s.level; }", "int level_of(const Sink& s) { return lvel(s); }");
    let t = r.check();
    assert!(t.contains("log.h:6"), "there is no `lvel`:\n{t}");
}

#[test]
fn cpp_functions_of_a_namespace_are_declared_as_they_are() {
    let r = Repo::with(&[
        ("net.h", "#pragma once\n#include <string>\nnamespace net {\nvoid open(const std::string& host, int port);\nint count();\n}\n"),
        (
            "net.cc",
            "#include \"net.h\"\nvoid net::open(const std::string& host, int port) { (void)host; (void)port; count(); }\nint net::count() { return 1; }\n",
        ),
    ]);
    quiet(&r.check());
    r.edit(
        "net.cc",
        "net::open(const std::string& host, int port) { (void)host; (void)port;",
        "net::open(const std::string& host) { (void)host;",
    );
    let t = r.check();
    assert!(t.contains("net.cc:2"), "the namespace declares none that takes this:\n{t}");
    r.undo();
    r.edit("net.cc", "count(); }\n", "coutn(); }\n");
    let t = r.check();
    assert!(t.contains("net.cc:2"), "there is no `coutn`:\n{t}");
}

#[test]
fn cpp_an_exported_alias_is_a_name() {
    let r = Repo::with(&[
        (
            "api.h",
            "#pragma once\n#define LIB_EXPORT __attribute__((visibility(\"default\")))\nnamespace lib {\nstruct Text { int size; };\nLIB_EXPORT using Name = Text;\n}\n",
        ),
        ("main.cc", "#include \"api.h\"\nint main() { lib::Name n{}; return n.size; }\n"),
    ]);
    quiet(&r.check());
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    r.edit("api.h", "Name = Text", "Label = Text");
    let t = r.check();
    assert!(t.contains("main.cc:2"), "`lib::Name` is gone:\n{t}");
}

/// A type named in a function, a word that outside headers know as well.
#[test]
fn cpp_a_name_of_a_function_s_own_that_is_gone() {
    let r = Repo::with(&[
        (
            "wait.h",
            "#pragma once\n#include <windows.h>\ntemplate <typename T>\nint one(T t) {\n  using underlying = typename T::rep;\n  return static_cast<int>(static_cast<underlying>(t));\n}\n\
             template <typename T>\nint two(T t) {\n  using underlying = typename T::rep;\n  return static_cast<int>(static_cast<underlying>(t));\n}\n",
        ),
        ("main.cc", "#include \"wait.h\"\nint main() { return 0; }\n"),
    ]);
    quiet(&r.check());
    r.edit("wait.h", "int one(T t) {\n  using underlying =", "int one(T t) {\n  using other =");
    let t = r.check();
    assert!(section(&t, "UNDECLARED").contains("wait.h:6") && !t.contains("wait.h:11"), "only the first lost it:\n{t}");
}
