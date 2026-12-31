//! C#: what `check` says after an edit of small .NET solutions.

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
    for bad in ["BROKEN", "UNDECLARED", "NO SUCH", "DO NOT FIT", "MISSING A MEMBER"] {
        assert!(!text.contains(bad), "should not report {bad}:\n{text}");
    }
}

/// Three units of a .NET solution: a library, one that uses it, and its tests.
fn dotnet() -> Repo {
    let project = |more: &str| {
        format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\">\n  <PropertyGroup><TargetFramework>net10.0</TargetFramework><ImplicitUsings>enable</ImplicitUsings></PropertyGroup>\n  <ItemGroup>{more}</ItemGroup>\n</Project>\n"
        )
    };
    Repo::with(&[
        ("src/Shop/Shop.csproj", &project("")),
        (
            "src/Shop/Store.cs",
            "namespace Shop;\n\npublic interface IStore\n{\n    int Save(string id, int size = 1);\n    Task<Item> LoadAsync(string id);\n}\n\npublic record Item(string Id, int Size);\n\npublic partial class Store : IStore\n{\n    private readonly Dictionary<string, Item> items = new();\n    public int Save(string id, int size = 1)\n    {\n        items[id] = new Item(id, size);\n        return items.Values.Select(i => i.Size).Sum();\n    }\n    public async Task<Item> LoadAsync(string id) { await Task.Delay(1); return items[id]; }\n}\n",
        ),
        (
            "src/Shop/Store.More.cs",
            "namespace Shop;\n\npublic partial class Store\n{\n    public int Count => items.Count;\n    protected virtual void Grow() { }\n}\n",
        ),
        (
            "src/Shop/Text/Words.cs",
            "namespace Shop.Text;\n\npublic static class Words\n{\n    public static string Shorten(this string s, int to) => s.Length > to ? s.Substring(0, to) : s;\n}\n",
        ),
        ("src/App/App.csproj", &project("<ProjectReference Include=\"..\\Shop\\Shop.csproj\" />")),
        (
            "src/App/Program.cs",
            "using Shop;\nusing Shop.Text;\n\nvar store = new Store();\nstore.Save(\"a\", size: 2);\nvar item = await store.LoadAsync(\"a\");\nConsole.WriteLine(item.Id.Shorten(3) + item.Size + store.Count);\nvar big = item with { Size = 9 };\nif (big is { Size: > 3 } b) Console.WriteLine(b.Id);\n",
        ),
        (
            "src/App/Big.cs",
            "using Shop;\n\nnamespace App;\n\npublic class Big : Store\n{\n    protected override void Grow() => base.Grow();\n}\n",
        ),
        (
            "test/Shop.Tests/Shop.Tests.csproj",
            &project("<ProjectReference Include=\"../../src/Shop/Shop.csproj\" /><PackageReference Include=\"xunit\" Version=\"2.9.0\" />"),
        ),
        (
            "test/Shop.Tests/StoreTests.cs",
            "using Xunit;\n\nnamespace Shop.Tests;\n\npublic class StoreTests\n{\n    [Fact]\n    public void Saves() => Assert.Equal(1, new Store().Save(\"a\"));\n}\n",
        ),
    ])
}

#[test]
fn across_units() {
    let r = dotnet();
    quiet(&r.check());
    let p = project::load(&r.0, None);
    assert_eq!(change::audit(&p), Vec::<String>::new());

    // A member two files and an awaited value away.
    r.edit("src/Shop/Store.cs", "record Item(string Id, int Size)", "record Item(string Id, int Weight)");
    let t = r.check();
    for at in ["Store.cs:17", "Program.cs:7", "Program.cs:8", "Program.cs:9"] {
        assert!(section(&t, "BROKEN").contains(at), "{at}:\n{t}");
    }
    r.undo();

    // A new parameter, seen by the call that names its arguments and by the test.
    r.edit("src/Shop/Store.cs", "Save(string id, int size = 1)", "Save(string id, bool safe, int size = 1)");
    let t = r.check();
    let calls = section(&t, "CALLS THAT DO NOT FIT");
    assert!(calls.contains("Program.cs:5") && calls.contains("StoreTests.cs:8"), "{t}");
    assert!(t.contains("dotnet test test/Shop.Tests/Shop.Tests.csproj --filter \"FullyQualifiedName~StoreTests.Saves\""), "{t}");
    r.undo();

    // A required member, which both parts of the class lack.
    r.edit("src/Shop/Store.cs", "    Task<Item> LoadAsync(string id);\n", "    Task<Item> LoadAsync(string id);\n    void Clear();\n");
    let t = r.check();
    assert!(section(&t, "MISSING A MEMBER").contains("Clear"), "{t}");
    r.undo();

    // An override of what is not there any more.
    r.edit("src/Shop/Store.More.cs", "Grow()", "Swell()");
    let t = r.check();
    assert!(t.contains("Big.cs:7"), "{t}");
    r.undo();

    r.edit("src/Shop/Store.More.cs", "public int Count", "private int Count");
    assert!(r.check().contains("Program.cs:7"), "{}", r.check());
    r.undo();

    // Added functions go with their `using`.
    r.edit("src/App/Program.cs", "using Shop.Text;\n", "");
    let t = r.check();
    assert!(t.contains("Shorten"), "{t}");
}

#[test]
fn names_of_the_library() {
    let r = Repo::with(&[
        (
            "A.csproj",
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net8.0</TargetFramework></PropertyGroup></Project>",
        ),
        (
            "A.cs",
            "using System;\nusing System.Collections.Generic;\nusing System.Linq;\nusing System.Text;\n\nnamespace A\n{\n    public class Names\n    {\n        public string All(IEnumerable<string> names)\n        {\n            var b = new StringBuilder();\n            foreach (var n in names.Where(n => n.Length > 1).OrderBy(n => n)) b.Append(n).AppendLine();\n            return b.ToString().Trim();\n        }\n    }\n}\n",
        ),
        ("Old/Old.csproj", "<Project><PropertyGroup><TargetFrameworkVersion>v4.8</TargetFrameworkVersion></PropertyGroup></Project>"),
        ("Old/B.cs", "using System;\nclass B { }\n"),
    ]);
    // Whoever drops a `using` misses what it brought, on lines nobody touched.
    for (gone, line) in
        [("using System.Linq;\n", "A.cs:12"), ("using System.Text;\n", "A.cs:11"), ("using System.Collections.Generic;\n", "A.cs:9")]
    {
        r.edit("A.cs", gone, "");
        let t = r.check();
        assert!(t.contains(line), "{gone}:\n{t}");
        r.undo();
    }
    r.edit("A.cs", "using System;\n", "");
    quiet(&r.check());
    r.undo();
    for (from, to) in [("n.Length", "n.Size"), (".Append(n)", ".Add(n)"), (".Trim()", ".Strip()"), ("OrderBy", "SortBy")] {
        r.edit("A.cs", from, to);
        let t = r.check();
        assert!(section(&t, "NO SUCH").contains("A.cs:1"), "{to}:\n{t}");
        r.undo();
    }
    // The old .NET Framework had more than what is written down.
    r.edit("Old/B.cs", "class B { }", "class B { object C() => AppDomain.CurrentDomain.DefineSomething(); }");
    quiet(&r.check());
}

#[test]
fn leaves_generated_parts_alone() {
    let r = Repo::with(&[
        (
            "A.csproj",
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework><ImplicitUsings>enable</ImplicitUsings></PropertyGroup></Project>",
        ),
        (
            "A.cs",
            "namespace A;\n\npublic partial class Model\n{\n    [ObservableProperty] private string name = \"\";\n    public int Size => 1;\n}\n",
        ),
        ("B.cs", "namespace A;\n\npublic class B\n{\n    public int Of(Model m) => m.Size;\n}\n"),
    ]);
    quiet(&r.check());
    r.edit("B.cs", "m.Size", "m.Name.Length");
    quiet(&r.check());
    r.undo();
    r.edit("A.cs", "Size => 1", "Weight => 1");
    assert!(r.check().contains("B.cs:5"), "{}", r.check());
}
