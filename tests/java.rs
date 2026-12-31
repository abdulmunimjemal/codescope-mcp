//! What is read of the Java library and of jars, and what `check` makes of it.

mod made;

use codescope::facts::name;
use codescope::nom::class::{Asker, read};
use codescope::nom::store::{Jar, Jdk};
use made::*;
use std::path::PathBuf;
use std::process::Command;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Dir {
    fn new(files: &[(&str, &[u8])]) -> Dir {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("codescope-java-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let d = Dir(dir.canonicalize().unwrap());
        files.iter().for_each(|(p, b)| d.write(p, b));
        d
    }

    fn write(&self, path: &str, b: &[u8]) {
        let p = self.0.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let set = ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null"];
        assert!(Command::new("git").arg("-C").arg(&self.0).args(set).args(args).status().unwrap().success(), "git {args:?}");
    }

    /// What `check` says of `new` in the place of `A.java`, with this folder as home.
    fn check(&self, old: &str, new: &str) -> String {
        self.write("p/src/main/java/a/A.java", old.as_bytes());
        self.git(&["init", "-q", "-b", "main"]);
        self.git(&["add", "-A", "p"]);
        self.git(&["commit", "-qm", "x"]);
        self.write("p/src/main/java/a/A.java", new.as_bytes());
        let mut c = Command::new(env!("CARGO_BIN_EXE_codescope"));
        c.arg("check").current_dir(self.0.join("p"));
        c.env("HOME", &self.0).env("USERPROFILE", &self.0).env("CODESCOPE_JDK", self.0.join("jdk"));
        c.env_remove("CODESCOPE_JARS").env_remove("GRADLE_USER_HOME");
        let out = c.output().unwrap();
        assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    }
}

const OPEN: u16 = PUBLIC | ABSTRACT;
const OBJECT: Class = Class {
    flags: PUBLIC,
    name: "java/lang/Object",
    up: "",
    bases: &[],
    signature: "",
    fields: &[],
    methods: &[(PUBLIC, "<init>", "()V", ""), (PUBLIC, "toString", "()Ljava/lang/String;", "")],
    inner: &[],
};
const PLAIN: Class = Class { name: "", up: "java/lang/Object", methods: &[], ..OBJECT };
const FACE: Class = Class { flags: OPEN | INTERFACE, ..PLAIN };

/// As much of Java as the tests use.
const JAVA: &[Class] = &[
    OBJECT,
    Class {
        name: "java/lang/String",
        methods: &[(PUBLIC, "length", "()I", ""), (PUBLIC, "charAt", "(I)C", ""), (PUBLIC, "trim", "()Ljava/lang/String;", "")],
        ..PLAIN
    },
    Class {
        name: "java/lang/Integer",
        methods: &[(PUBLIC | STATIC, "parseInt", "(Ljava/lang/String;)I", "")],
        fields: &[(PUBLIC | STATIC, "MAX_VALUE", "I", "")],
        ..PLAIN
    },
    Class { name: "java/util/Iterator", signature: "<E:Ljava/lang/Object;>Ljava/lang/Object;", ..FACE },
    Class {
        name: "java/util/List",
        signature: "<E:Ljava/lang/Object;>Ljava/lang/Object;",
        methods: &[
            (OPEN, "get", "(I)Ljava/lang/Object;", "(I)TE;"),
            (OPEN, "iterator", "()Ljava/util/Iterator;", "()Ljava/util/Iterator<TE;>;"),
            (PUBLIC | STATIC, "of", "(Ljava/lang/Object;)Ljava/util/List;", "<E:Ljava/lang/Object;>(TE;)Ljava/util/List<TE;>;"),
        ],
        ..FACE
    },
    Class { name: "java/util/Set", signature: "<E:Ljava/lang/Object;>Ljava/lang/Object;", ..FACE },
    Class {
        name: "java/util/Map",
        signature: "<K:Ljava/lang/Object;V:Ljava/lang/Object;>Ljava/lang/Object;",
        inner: &[(OPEN | STATIC | INTERFACE, "java/util/Map$Entry", "Entry")],
        ..FACE
    },
    Class {
        name: "java/util/Map$Entry",
        signature: "<K:Ljava/lang/Object;V:Ljava/lang/Object;>Ljava/lang/Object;",
        methods: &[(OPEN, "getKey", "()Ljava/lang/Object;", "()TK;")],
        inner: &[(OPEN | STATIC | INTERFACE, "java/util/Map$Entry", "Entry")],
        ..FACE
    },
];

fn home(more: &[(&str, &[u8])]) -> Dir {
    let d = Dir::new(&[("jdk/lib/modules", &image(JAVA)), ("jdk/release", b"JAVA_VERSION=\"21.0.1\"\n")]);
    more.iter().for_each(|(p, b)| d.write(p, b));
    d
}

const OLD: &str = "package a;\n\nclass A {\n}\n";

fn with(imports: &str, body: &str) -> String {
    format!("package a;\n\n{imports}\nclass A {{\n{body}\n}}\n")
}

#[test]
fn members_the_library_does_not_have() {
    let new = with(
        "import java.util.*;",
        "    int good(String s, List<String> l, Map.Entry<String, A> e, char[] c) {
        l.get(0).trim().charAt(1);
        return e.getKey().length() + c.length + (Integer.MAX_VALUE) + 1;
    }
    void bad(String s, List<String> l, Map.Entry<String, A> e, char[] c) {
        s.size();
        l.get(0).trimmed();
        e.getKey().chars1();
        c.size1();
        Integer.toInt(s);
        Map.Entri x;
    }",
    );
    let says = home(&[]).check(OLD, &new);
    for word in ["size", "trimmed", "chars1", "size1", "toInt", "Entri"] {
        assert!(says.contains(&format!("`{word}`")), "{word}: {says}");
    }
    assert!(!says.contains("A.java:6:") && !says.contains("A.java:7:"), "{says}");
}

/// `import a.A.Own.*` brings what is inside `Own`, which is no reason to be unsure about `Set`.
#[test]
fn an_import_dropped_next_to_one_of_nested_types() {
    let file = |more: &str| {
        with(&format!("import a.A.Own.*;\n{more}"), "    static class Own { static class Inner {} }\n    Inner in;\n    Set<Inner> all;")
    };
    let says = home(&[]).check(&file("import java.util.Set;\n"), &file(""));
    assert!(says.contains("`Set` is not declared") && !says.contains("`Inner`"), "{says}");
}

#[test]
fn calls_the_library_does_not_take() {
    let body = |call: &str| {
        with("import java.util.*;", &format!("    void go(String s, Set<String> t, List<String> l) {{\n        {call}\n    }}"))
    };
    let d = home(&[]);
    for (good, bad, why) in [
        ("s.charAt(0);", "s.charAt(s);", "passes `String`, not `int`"),
        ("Integer.parseInt(s);", "Integer.parseInt();", "takes 1, passes 0"),
        ("take(l.iterator());", "take(t);", "passes `Set`, not `Iterator`"),
    ] {
        let more = "\n    void take(Iterator<String> i) {}\n}\n";
        let end = |t: String| t.trim_end().trim_end_matches('}').to_string() + more;
        let says = d.check(&end(body(good)), &end(body(bad)));
        assert!(says.contains(why), "{bad}: {says}");
    }
}

#[test]
fn java_8_keeps_its_classes_in_a_jar() {
    let d = Dir::new(&[("jdk/jre/lib/rt.jar", &jar(JAVA)), ("jdk/release", b"JAVA_VERSION=\"1.8.0_402\"\n")]);
    let says = d.check(OLD, &with("", "    int a(String s) { return s.length(); }\n    int b(String s) { return s.size(); }"));
    assert!(says.contains("`size`") && !says.contains("`length`"), "{says}");
}

/// Without a JDK only what is written down of the library is known, and nothing is said to be missing.
#[test]
fn no_jdk() {
    let d = Dir::new(&[("jdk/readme", b"")]);
    let says = d.check(OLD, &with("import java.util.List;", "    void a(String s, List<String> l) { s.size1(); l.get(0).size2(); }"));
    assert!(!says.contains("NO SUCH"), "{says}");
}

const POM: &str = "<project><modelVersion>4.0.0</modelVersion>
<parent><groupId>org.up</groupId><artifactId>up</artifactId><version>1</version></parent>
<artifactId>p</artifactId>
<dependencies><dependency><groupId>org.lib</groupId><artifactId>lib</artifactId></dependency></dependencies></project>";
const UP: &str = "<project><groupId>org.up</groupId><artifactId>up</artifactId><version>1</version>
<properties><lib.version>2.0</lib.version></properties>
<dependencyManagement><dependencies><dependency><groupId>org.lib</groupId><artifactId>lib</artifactId>
<version>${lib.version}</version></dependency></dependencies></dependencyManagement></project>";
const LIB: &str = "<project><groupId>org.lib</groupId><artifactId>lib</artifactId><version>2.0</version>
<dependencies><dependency><groupId>org.deep</groupId><artifactId>deep</artifactId><version>1.0</version></dependency></dependencies></project>";

fn tool(more: &'static [Part<'static>]) -> Class<'static> {
    Class { name: "org/lib/Tool", methods: more, ..PLAIN }
}

const RUN: Part = (PUBLIC, "run", "(I)Lorg/deep/Deep;", "");
const STOP: Part = (PUBLIC, "stop", "()V", "");

#[test]
fn a_jar_maven_downloaded() {
    let deep = Class { name: "org/deep/Deep", methods: &[(PUBLIC, "down", "()V", "")], ..PLAIN };
    let d = home(&[
        ("p/pom.xml", POM.as_bytes()),
        (".m2/repository/org/up/up/1/up-1.pom", UP.as_bytes()),
        (".m2/repository/org/lib/lib/2.0/lib-2.0.pom", LIB.as_bytes()),
        // The one that is meant has no `stop`, whatever a later one has.
        (".m2/repository/org/lib/lib/2.0/lib-2.0.jar", &jar(&[tool(&[RUN])])),
        (".m2/repository/org/lib/lib/3.0/lib-3.0.jar", &jar(&[tool(&[RUN, STOP])])),
        (".m2/repository/org/deep/deep/1.0/deep-1.0.jar", &jar(&[deep])),
    ]);
    let body = "    void a(Tool t) {\n        t.run(1).down();\n    }\n    void b(Tool t) {\n        t.stop();\n        t.run(1).up();\n        t.run(\"\");\n    }";
    let says = d.check(OLD, &with("import org.lib.Tool;", body));
    assert!(says.contains("`stop`") && says.contains("`up`") && !says.contains("`down`"), "{says}");
}

/// Two versions and no word on which: what one of them lacks the other may have.
#[test]
fn a_version_nobody_is_sure_of() {
    let gradle = "dependencies { implementation(\"org.lib:lib:$someVersion\") }\n";
    let at = |v: &str| format!(".gradle/caches/modules-2/files-2.1/org.lib/lib/{v}/0a1b/lib-{v}.jar");
    let d = home(&[("p/build.gradle.kts", gradle.as_bytes()), (&at("2.0"), &jar(&[tool(&[RUN])])), (&at("3.0"), &jar(&[tool(&[RUN])]))]);
    let says = d.check(OLD, &with("import org.lib.*;", "    void b(Tool t, Other o) {\n        t.stop();\n        o.stop();\n    }"));
    assert!(!says.contains("NO SUCH"), "{says}");
}

#[test]
fn a_version_gradle_names() {
    let toml = "[versions]\nlib = \"2.0\"\n[libraries]\nlib = { module = \"org.lib:lib\", version.ref = \"lib\" }\n";
    let d = home(&[
        ("p/build.gradle", b"dependencies { implementation libs.lib }\n"),
        ("p/gradle/libs.versions.toml", toml.as_bytes()),
        (".gradle/caches/modules-2/files-2.1/org.lib/lib/2.0/0a1b/lib-2.0.jar", &jar(&[tool(&[RUN])])),
        (".gradle/caches/modules-2/files-2.1/org.lib/lib/3.0/0a1b/lib-3.0.jar", &jar(&[tool(&[RUN, STOP])])),
    ]);
    let says = d.check(OLD, &with("import org.lib.Tool;", "    void b(Tool t) {\n        t.run(1);\n        t.stop();\n    }"));
    assert!(says.contains("`stop`") && !says.contains("`run`"), "{says}");
}

/// Members that are only there once the project is built.
#[test]
fn lombok_stays_quiet() {
    let new = "package a;\n\nimport lombok.Data;\n\n@Data\nclass A {\n    String s;\n    void a(A o) {\n        o.getS().length();\n        o.setS(\"\");\n    }\n}\n";
    let says = home(&[]).check(OLD, new);
    assert!(!says.contains("NO SUCH") && !says.contains("DO NOT FIT"), "{says}");
}

/// A class file that is based on itself, and one that is no class file.
#[test]
fn odd_jars_do_no_harm() {
    let odd = [
        Class { name: "org/lib/One", up: "org/lib/Two", ..PLAIN },
        Class { name: "org/lib/Two", up: "org/lib/One", bases: &["org/lib/Two"], ..PLAIN },
    ];
    let mut files: Vec<(String, Vec<u8>)> = odd.iter().map(|c| (format!("{}.class", c.name), c.bytes())).collect();
    files.push(("org/lib/Three.class".into(), b"\xca\xfe\xba\xbe and no more".to_vec()));
    let at = ".gradle/caches/modules-2/files-2.1/org.lib/lib/2.0/0a1b/lib-2.0.jar";
    let d = home(&[("p/build.gradle", b"dependencies { implementation 'org.lib:lib:2.0' }\n"), (at, &zip(&files))]);
    let body = "    void a(One a, Two b, Three c) {\n        c.none();\n        b.toString();\n        take(a, b);\n    }\n    void take(Two b, One a) {}";
    let says = d.check(OLD, &with("import org.lib.*;", body));
    assert!(!says.contains("`none`") && !says.contains("`toString`"), "{says}");
}

/// Every cut and many wrong bytes: nothing may stop the program or keep it busy for ever.
#[test]
fn broken_files_do_no_harm() {
    let names = ["getKey", "get", "of", "iterator", "List", "parseInt", "Entry"].iter().map(|n| name(n)).collect();
    let who = Asker { names: &names, near: true, open: false, whole: true };
    let mut n = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        n ^= n << 13;
        n ^= n >> 7;
        n ^= n << 17;
        n as usize
    };
    for c in JAVA {
        let b = c.bytes();
        assert!(read(c.name, &b, &who).is_some(), "{}", c.name);
        (0..b.len()).for_each(|i| _ = read(c.name, &b[..i], &who));
        for _ in 0..20_000 {
            let mut b = b.clone();
            (0..1 + next() % 3).for_each(|_| b[next() % c.bytes().len()] = [0, 1, 0xff, b'<', b'[', next() as u8][next() % 6]);
            read(c.name, &b, &who);
        }
    }
    let d = Dir::new(&[]);
    let mut opened = 0;
    for (b, at) in [(image(JAVA), "lib/modules"), (jar(JAVA), "lib/rt.jar")] {
        for i in 0..1500 {
            let mut b = b.clone();
            match i {
                0 => {}
                _ if i % 3 == 0 => b.truncate(next() % b.len()),
                // The end of a jar and the start of the other are what the rest is found by.
                _ => (0..4).for_each(|_| {
                    let (from, len) = if i % 2 == 0 { (0, b.len().min(400)) } else { (b.len() - 400, 400) };
                    b[from + next() % len] = [0, 1, 0x7f, 0xff][next() % 4];
                }),
            }
            let home = format!("{at}{i}/");
            d.write(&format!("{home}{at}"), &b);
            let Some(j) = Jdk::open(&d.0.join(&home)) else { continue };
            opened += 1;
            for c in JAVA {
                let there = j.has(c.name).then(|| j.read(c.name)).flatten();
                let there = there.and_then(|b| read(c.name, &b, &who));
                assert!(i > 0 || there.is_some(), "{} of {at}", c.name);
            }
        }
    }
    assert!(opened > 500, "{opened}");
    assert!(Jar::open(&d.0.join("none.jar")).is_none());
}

/// Against a real one, where there is one.
#[test]
fn what_javac_writes() {
    let Some(home) = std::env::var_os("JAVA_HOME").map(PathBuf::from).filter(|h| h.join("bin/javac").exists()) else { return };
    let source = "package a; public abstract class B<T extends Comparable<T>> implements Runnable {
        protected class In { public In(int n) {} public T out() { return null; } }
        public static <X, Y extends Exception> X go(java.util.Map<? super X, T_[]> m, long[]... n) throws Y { return null; }
        interface T_ {} private void no() {} }";
    let d = Dir::new(&[("a/B.java", source.as_bytes())]);
    assert!(Command::new(home.join("bin/javac")).args(["-d", "."]).arg("a/B.java").current_dir(&d.0).status().unwrap().success());
    let names = ["go", "no", "out", "In"].iter().map(|n| name(n)).collect();
    let who = Asker { names: &names, near: false, open: false, whole: false };
    let b = read("a/B", &std::fs::read(d.0.join("a/B.class")).unwrap(), &who).unwrap();
    let n = b.facts.nom.as_ref().unwrap();
    let go = n.funs.iter().find(|f| f.name == name("go")).unwrap();
    assert!(go.rest && go.required == 1 && go.tparams.len() == 2);
    assert!(n.funs.iter().all(|f| f.name != name("no")) && b.inner.iter().any(|i| i.0 == name("In")));
    let i = read("a/B$In", &std::fs::read(d.0.join("a/B$In.class")).unwrap(), &who).unwrap();
    let new = i.facts.nom.as_ref().unwrap().funs.iter().find(|f| f.is_new).unwrap();
    // The object around it is no parameter of the code.
    assert_eq!((new.name, new.required), (name("In"), 1));
}
