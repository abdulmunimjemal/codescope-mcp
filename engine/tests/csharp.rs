//! C#: what `check` says after an edit of small .NET solutions.

use codescope::{answer, change, project};
use std::path::PathBuf;
use std::process::Command;

/// The packages are in the project itself.
const NUGET: &str = r#"<configuration><config><add key="globalPackagesFolder" value=".packages" /></config></configuration>"#;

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
        // What is installed on this machine has no part in it.
        if !files.iter().any(|f| f.0 == "global.json") {
            r.write("global.json", r#"{ "sdk": { "paths": [".none"] } }"#);
            r.write("nuget.config", NUGET);
        }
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

    // Of two by one name, the one that has two type parameters goes.
    r.edit(
        "src/Shop/Store.cs",
        "    public async Task",
        "    public int Of<A, B>() => 2;\n    public int Of<A>() => 1;\n    public async Task",
    );
    r.edit("src/App/Program.cs", "var big", "var of = store.Of<int, string>() + store.Of<int>();\nvar big");
    r.commit();
    r.edit("src/Shop/Store.cs", "    public int Of<A, B>() => 2;\n", "");
    let t = r.check();
    assert!(section(&t, "CALLS THAT DO NOT FIT").contains("none by that name has 2 type parameters"), "{t}");
    assert!(section(&t, "SAME CODE").is_empty(), "{t}");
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
    r.undo();

    // Not of a member that what is not known any more has too.
    r.edit("src/Shop/Store.cs", "namespace Shop;\n", "using System.Text;\n\nnamespace Shop;\n\nclass Row { string Of(StringBuilder b) { b.Append(1); return b.ToString(); }\n string By(dynamic d) => d.ToString(); }\n");
    r.commit();
    r.edit("src/Shop/Store.cs", "using System.Text;\n", "");
    let t = section(&r.check(), "UNDECLARED");
    assert!(t.contains("StringBuilder") && !t.contains("`ToString`") && !t.contains("`Append`"), "{t}");
}

#[test]
fn what_every_file_imports() {
    let made = "namespace A;\n\nclass Made\n{\n    public string All()\n    {\n        var b = new StringBuilder();\n        return b.Append(1).ToString();\n    }\n}\n";
    let r = one("", &[("Usings.cs", "global using System.Text;\nglobal using System.IO;\n"), ("Made.cs", made)]);
    // It is missed in files that did not change.
    r.edit("Usings.cs", "global using System.Text;\n", "");
    let t = r.check();
    assert!(section(&t, "UNDECLARED").contains("Made.cs:7:"), "{t}");
    // Said elsewhere it is there as before.
    r.write("More.cs", "global using System.Text;\n");
    quiet(&r.check());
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

/// One modern project of these files.
fn one(packages: &str, files: &[(&str, &str)]) -> Repo {
    let p = format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework><ImplicitUsings>enable</ImplicitUsings></PropertyGroup><ItemGroup>{packages}</ItemGroup></Project>"
    );
    Repo::with(&[&[("A.csproj", &*p)], files].concat())
}

#[test]
fn what_a_class_has_to_have() {
    let r = one(
        "",
        &[
            (
                "Shape.cs",
                "namespace A;\n\npublic interface IShape\n{\n    double Area();\n    string Name { get; }\n}\n\npublic interface IBox<T>\n{\n    void Put(T item);\n}\n\npublic abstract class Shape : IShape, IDisposable\n{\n    public abstract double Area();\n    public string Name => \"shape\";\n    public virtual void Dispose() { }\n}\n",
            ),
            (
                "Round.cs",
                "namespace A;\n\npublic partial class Round\n{\n    public override double Area() => 3;\n}\n\npublic class Crate : IBox<int>, IBox<string>\n{\n    void IBox<int>.Put(int item) { }\n    public void Put(string item) { }\n}\n",
            ),
            ("Round.Base.cs", "namespace A;\n\npublic partial class Round : Shape\n{\n}\n"),
            (
                "Use.cs",
                "namespace A;\n\npublic static class Use\n{\n    public static int Of(int k)\n    {\n        switch (k)\n        {\n            case 1:\n                var n = 2;\n                return n;\n            default:\n                n = 3;\n                return n;\n        }\n    }\n}\n",
            ),
        ],
    );
    quiet(&r.check());
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());

    // Said where the part is that says what the class is based on.
    r.edit("Shape.cs", "public abstract double Area();", "public abstract double Area();\n    public abstract void Turn();");
    let t = r.check();
    assert!(section(&t, "MISSING A MEMBER").contains("Round.Base.cs:3"), "{t}");
    r.undo();

    // What is private is not what the interface asks for.
    for (from, to) in [("public string Name", "string Name"), ("public virtual void Dispose()", "void Dispose()")] {
        r.edit("Shape.cs", from, to);
        let t = r.check();
        assert!(section(&t, "MISSING A MEMBER").contains("Shape.cs:14"), "{to}:\n{t}");
        r.undo();
    }

    // The same interface twice, each time of something else.
    r.edit("Round.cs", "void IBox<int>.Put(int item) { }", "void IBox<int>.Take(int item) { }");
    let t = r.check();
    assert!(t.contains("Round.cs:8") || t.contains("Round.cs:10"), "{t}");
    r.undo();

    r.edit("Shape.cs", "void Put(T item);", "void Put(T item);\n    int Count => 0;");
    quiet(&r.check());
}

#[test]
fn what_is_not_known_is_not_said() {
    let files: &[(&str, &str)] = &[(
        "A.cs",
        "using Acme.Tools;\n\nnamespace A;\n\npublic class Plain { public List<int> Sizes = new(); }\n\npublic class Widget : Acme.Tools.Part\n{\n    public int Size => 1;\n}\n\npublic static class Use\n{\n    public static int Of(Widget w, Plain p) => w.Size + p.Sizes.Count + Math.Abs(1);\n}\n",
    )];
    let r = one("<PackageReference Include=\"Acme.Tools\" Version=\"1.0.0\" />", files);
    quiet(&r.check());
    // Which project it goes with is said from outside.
    let r2 = Repo::with(&[
        (
            "src/Lib/Lib.csproj",
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>",
        ),
        (
            "src/Lib/Ext.cs",
            "namespace Lib;\n\npublic static class Ext { public static int Twice(this int n) => n * 2; }\npublic record Pair(int A, int B) { public string A { get; } = \"\"; }\n",
        ),
        (
            "docs/Directory.Build.targets",
            "<Project><ItemGroup Condition=\"'$(Which)' != ''\"><ProjectReference Include=\"$(Which)\" /></ItemGroup></Project>",
        ),
        (
            "docs/Docs.csproj",
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup></Project>",
        ),
        ("docs/Show.cs", "using Lib;\n\nnamespace Docs;\n\nclass Show { int Of(Pair p) => 4.Twice() + p.A.Length; }\n"),
    ]);
    assert_eq!(change::audit(&project::load(&r2.0, None)), Vec::<String>::new());
    // A base, an added function and a type that may all be the package's.
    for (from, to) in [
        ("w.Size +", "w.Weight +"),
        ("p.Sizes.Count", "p.Sizes.Heaviest()"),
        ("Math.Abs(1)", "Gears.Turn(1)"),
        ("public int Size => 1;", "public int Size => 1;\n    protected override void OnTurn() { }"),
    ] {
        r.edit("A.cs", from, to);
        quiet(&r.check());
        r.undo();
    }
    // Nothing is added to a class itself, and what is read on is no function.
    for (from, to) in [("Math.Abs(1)", "Math.Absolute(1)"), ("p.Sizes.Count", "p.Lengths.Count")] {
        r.edit("A.cs", from, to);
        let t = r.check();
        assert!(section(&t, "NO SUCH").contains("A.cs:14"), "{to}:\n{t}");
        r.undo();
    }
}

#[test]
fn what_other_overloads_take() {
    let r = one(
        "",
        &[(
            "A.cs",
            r#"using System.Numerics;
using System.Globalization;
using System.Reflection;

namespace A;

public class Wide { public int Width => 1; }
public class Tall { public int Height => 1; }
public readonly struct Mark { public static implicit operator Mark(uint n) => new(); public static implicit operator string(Mark m) => ""; }

public static class Use
{
    static void On(Action<Tall> f) { }
    static void On(Action<Wide> f) { }
    static int Parse(this string s) => 1;
    static T Num<T>(string s, NumberStyles n, IFormatProvider p) where T : INumberBase<T> => T.Parse(s, n, p);
    static int Len(string s) => s.Length;
    static int Row(IQueryable<(int Index, string Item)> q) => 1;
    static int Sum(ReadOnlySpan<int> s) => 1;
    static void Put(Mark m) { }
    static void Made(Func<string, int> f) { }
    static void Seen(Type t)
    {
        foreach (var a in t.GetCustomAttributes<ObsoleteAttribute>(false)) Len(a.Message!.Replace("a", "b"));
    }
    public static void All(string name, int open, IQueryable<string> q, ArraySegment<int> part, Mark? mark)
    {
        On(w => Console.WriteLine(w.Width));
        On(t => Console.WriteLine(t.Height));
        var head = open < 0 ? name : name[..open];
        Len(head[(open + 1)..^1]);
        Row(q.Index());
        Sum(part);
        Put(0);
        if (mark is not null) Len(mark);
        Made(s => { if (s == "") throw new Exception(); else throw new IOException(); });
        ThreadPool.UnsafeQueueUserWorkItem(static w => Console.WriteLine(w.Width), new Wide(), preferLocal: false);
    }
}
"#,
        )],
    );
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    r.edit("A.cs", "static int Len(string s) => s.Length;", "static int Len(string s, int k) => s.Length;");
    assert!(section(&r.check(), "CALLS THAT DO NOT FIT").contains("A.cs:31"), "{}", r.check());
}

#[test]
fn one_name_in_two_units() {
    let project = |refs: &str| {
        format!(
            "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup><ItemGroup>{refs}</ItemGroup></Project>"
        )
    };
    let guard = |what: &str| format!("namespace Shop;\n\ninternal static class Guard\n{{\n    public static int {what}(int n) => n;\n}}\n");
    let r = Repo::with(&[
        ("src/Core/Core.csproj", &project("")),
        ("src/Core/Guard.cs", &guard("Positive")),
        ("src/Web/Web.csproj", &project("<ProjectReference Include=\"../Core/Core.csproj\" />")),
        ("src/Web/Guard.cs", &guard("Negative")),
        ("src/Web/Use.cs", "namespace Shop;\n\nclass Use { int Of() => Guard.Negative(1); }\n"),
        ("test/Web.Tests/Web.Tests.csproj", &project("<ProjectReference Include=\"../../src/Web/Web.csproj\" />")),
        ("test/Web.Tests/T.cs", "namespace Shop.Tests;\n\nclass T { int Of() => Guard.Negative(1); }\n"),
    ]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    r.edit("src/Web/Guard.cs", "Negative", "Below");
    let t = r.check();
    assert!(t.contains("Use.cs:3") && t.contains("T.cs:3"), "{t}");
    r.undo();
    r.edit("src/Core/Guard.cs", "Positive", "Above");
    quiet(&r.check());
}

#[test]
fn what_gets_to_its_end() {
    let fine = r#"namespace A;

public class Ways
{
    const bool Always = true;
    const bool always = true;
    bool _open;
    bool Open => _open;
    public int Size { get { if (_open) { return 1; } else { throw new Exception(); } } }
    public IEnumerable<int> Row(int n) { while (n-- > 0) yield return n; }
    public async Task Wait() { await Task.Delay(1); }
    public async Task<int> Late() { using (var c = new CancellationTokenSource()) { await Task.Delay(1); return 1; } }
    public int For() { for (;;) { if (_open) return 1; } }
    public int While(int n) { while (true) { switch (n) { case 1: break; default: return 2; } } }
    public int Named(int n) { while (Always) { n++; if (n > 3) return n; } }
    public int Sure() { if (Always) return 1; }
    public int Small(int n) { do { n++; if (n > 3) return n; } while (always); }
    public int Local(int n) { return Of(n); int Of(int k) { return k; } }
    public int Switch(int n) { switch (n) { case 1: return 1; case 2: goto default; default: throw new Exception(); } }
    public int All(bool b) { switch (b) { case true: return 1; case false: return 2; } }
    public int Any(object o) { switch (o) { case string s: return s.Length; case var x: return x.GetHashCode(); } }
    public int Tried() { try { return 1; } catch (IOException) { throw; } finally { _open = true; } }
    public int Last() { try { _open = true; } finally { throw new Exception(); } }
    public int Again(int n) { again: n++; if (n > 3) return n; goto again; }
    public int Dead(int n) { return n; n++; }
    public int Held() { lock (this) { return 1; } }
    public int Thrown() => throw new Exception();
}
"#;
    let r = one("", &[("Ways.cs", fine)]);
    quiet(&r.check());
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());

    for (from, to, who) in [
        ("else { throw new Exception(); } } }", "} }", "Size.get"),
        ("await Task.Delay(1); return 1; }", "await Task.Delay(1); }", "Late"),
        ("for (;;) { if (_open) return 1; }", "for (;;) { if (_open) break; }", "For"),
        ("case 1: break; default: return 2; } }", "case 1: break; default: return 2; } if (_open) break; }", "While"),
        ("int Of(int k) { return k; }", "int Of(int k) { k++; }", "Of"),
        ("default: throw new Exception();", "default: break;", "Switch"),
        (
            "switch (n) { case 1: return 1; case 2: goto default; default: throw new Exception(); }",
            "switch (n) { case 1: return 1; }",
            "Switch",
        ),
        ("catch (IOException) { throw; }", "catch (IOException) { }", "Tried"),
        ("lock (this) { return 1; }", "lock (this) { if (Open) return 1; }", "Held"),
    ] {
        r.edit("Ways.cs", from, to);
        let t = r.check();
        assert!(section(&t, "WRONG NUMBER OF VALUES").contains(&format!("`{who}` gives a value")), "{to}:\n{t}");
        r.undo();
    }
}

/// A unit that uses the package made of `tests/dotnet/Parts.cs`, asked for as `asks` says.
fn packaged(asks: &str, more: &[(&str, &str)]) -> Repo {
    let project = format!(
        "<Project Sdk=\"Microsoft.NET.Sdk\"><PropertyGroup><TargetFramework>net10.0</TargetFramework></PropertyGroup><ItemGroup>{asks}</ItemGroup></Project>"
    );
    let mut files = vec![
        ("global.json", r#"{ "sdk": { "paths": [".dotnet"] } }"#),
        ("nuget.config", NUGET),
        (".gitignore", ".dotnet\n.packages\nobj\n"),
        ("App.csproj", &project),
        ("App.cs", APP),
        (
            ".packages/whole/2.0.0/whole.nuspec",
            r#"<package><metadata><id>Whole</id><dependencies><group targetFramework="net8.0"><dependency id="Parts" version="1.2.0" /></group></dependencies></metadata></package>"#,
        ),
        (".packages/parts/1.2.0/parts.nuspec", "<package><metadata><id>Parts</id></metadata></package>"),
    ];
    files.extend(more);
    let r = Repo::with(&files);
    let from = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/dotnet");
    for (name, to) in [
        ("System.Runtime.dll", ".dotnet/packs/Microsoft.NETCore.App.Ref/10.0.0/ref/net10.0"),
        ("Parts.dll", ".packages/parts/1.2.0/lib/netstandard2.0"),
    ] {
        std::fs::create_dir_all(r.0.join(to)).unwrap();
        std::fs::copy(from.join(name), r.0.join(to).join(name)).unwrap();
    }
    r
}

const APP: &str = r#"using System;
using System.Collections.Generic;
using System.Linq;
using Parts;
using Parts.More;

namespace App;

public class Mill : Machine, IShelf<Gear>
{
    protected override void OnTurn(int by) { }
    protected override string Say() => Name.Trim();
    public Gear Take(string name) => new Gear(3);
    public void Put(string name, Gear it) { }

    public int Run(Gear gear, Box<Gear> box, List<Gear> all)
    {
        Turn(1);
        gear.Turn(2, true);
        gear.Load("a", 1, 2, 3);
        gear.Stopped += s => Console.WriteLine(s.Trim());
        if (gear.TryFind("b", out var found)) found.Oiled().Turn(found);
        var first = all.Sorted(g => g.Teeth).First();
        var limit = new Machine.Options { Limit = Machine.Most }.Limit;
        Console.WriteLine(gear.Size().Label.Trim());
        Console.WriteLine(gear[0].Name);
        return box.Take("c").Teeth + box.All.Count + first.Speed + limit + Tools.Rank(g => g.Teeth) + (int)Kind.Small + Get<Gear>().Teeth;
    }
}
"#;

const PARTS: &str = r#"<PackageReference Include="Parts" Version="1.2.0" />"#;

#[test]
fn a_package_that_imports_for_every_file() {
    let r = packaged(PARTS, &[]);
    // What `Parts` had may now be somewhere else.
    r.edit("App.cs", "using Parts.More;\n", "");
    r.edit("App.csproj", r#"Version="1.2.0" />"#, r#"Version="1.2.0" /><PackageReference Include="Parts.Everywhere" Version="1.0.0" />"#);
    quiet(&r.check());
    r.undo();
    r.edit("App.cs", "using Parts.More;\n", "");
    let t = r.check();
    assert!(t.contains("BROKEN") || t.contains("UNDECLARED") || t.contains("NO SUCH"), "{t}");
}

#[test]
fn what_packages_have() {
    let r = packaged(PARTS, &[]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    let mut missed = vec![];
    for (from, to, title, line) in [
        ("Name.Trim()", "Title.Trim()", "UNDECLARED", 12),
        ("box.Take(\"c\")", "box.Fetch(\"c\")", "NO SUCH", 27),
        ("box.Take(\"c\").Teeth", "box.Take(\"c\").Tooth", "NO SUCH", 27),
        ("found.Oiled().Turn", "found.Oiled().Spin", "NO SUCH", 22),
        ("found.Oiled()", "found.Cleaned()", "NO SUCH", 22),
        ("s => Console.WriteLine(s.Trim())", "s => Console.WriteLine(s.Trimmed())", "NO SUCH", 21),
        ("gear.Size().Label", "gear.Size().Title", "NO SUCH", 25),
        ("Machine.Most", "Machine.Least", "NO SUCH", 24),
        ("Kind.Small", "Kind.Tiny", "NO SUCH", 27),
        ("first.Speed", "first.Pace", "NO SUCH", 27),
        ("g => g.Teeth).First", "g => g.Tooth).First", "NO SUCH", 23),
        ("gear[0].Name", "gear[0].Title", "NO SUCH", 26),
        ("new Machine.Options", "new Machine.Settings", "UNDECLARED", 24),
        ("gear.Turn(2, true)", "gear.Hidden()", "NO SUCH", 19),
        ("new Gear(3)", "new Gear(3, 4)", "CALLS THAT DO NOT FIT", 13),
        ("gear.Turn(2, true)", "gear.Turn(\"2\", true)", "CALLS THAT DO NOT FIT", 19),
        ("gear.Load(\"a\", 1, 2, 3)", "gear.Load()", "CALLS THAT DO NOT FIT", 20),
        ("using Parts.More;", "using Parts.Most;", "UNDECLARED", 5),
        ("protected override void OnTurn(int by) { }", "", "MISSING A MEMBER", 9),
        ("public void Put(string name, Gear it) { }", "", "MISSING A MEMBER", 9),
    ] {
        r.edit("App.cs", from, to);
        let t = r.check();
        if !section(&t, title).contains(&format!("App.cs:{line}")) {
            missed.push(format!("{to}:\n{t}"));
        }
        r.undo();
    }
    assert!(missed.is_empty(), "{}", missed.join("\n"));
}

#[test]
fn where_packages_are_found() {
    let wrong = |r: &Repo| {
        assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
        r.edit("App.cs", "gear.Turn(2, true)", "gear.Spin(2, true)");
        section(&r.check(), "NO SUCH").contains("App.cs:19")
    };
    // By way of another, by the version all units share, and by what a restore made of a range.
    assert!(wrong(&packaged(r#"<PackageReference Include="Whole" Version="2.0.0" />"#, &[])));
    let all = r#"<Project><ItemGroup><PackageVersion Include="Parts" Version="1.2.0" /></ItemGroup></Project>"#;
    assert!(wrong(&packaged(r#"<PackageReference Include="Parts" />"#, &[("Directory.Packages.props", all)])));
    let range = r#"<PackageReference Include="Parts" Version="1.*-*" />"#;
    let assets = r#"{ "version": 3, "targets": { "net10.0": { "Parts/1.2.0": { "type": "package" } } } }"#;
    assert!(wrong(&packaged(range, &[("obj/project.assets.json", assets)])));
    let lock = r#"{ "version": 1, "dependencies": { "net10.0": { "Parts": { "type": "Direct", "resolved": "1.2.0" } } } }"#;
    assert!(wrong(&packaged(range, &[("packages.lock.json", lock)])));
    // Another version may have what this one has not, and of one that is not there nothing is known.
    assert!(!wrong(&packaged(r#"<PackageReference Include="Parts" Version="1.3.0" />"#, &[])));
}

#[test]
fn what_compiles_is_not_doubted() {
    let own = "namespace Own\n{\n    public class Span { public int Name; }\n    public class Pick { public T One<T>(T[] all) => all[0]; public int Of(Span[] all) => One(all).Name; }\n}\n";
    let r = packaged(
        PARTS,
        &[
            // An editor's mark comes before the `#`.
            ("Old.cs", "\u{feff}#if NET4X\nclass Old { void A(Parts.Gear g) { g.Gone(); } }\n#endif\n"),
            ("Static.cs", "using static Parts.More.GearExtensions;\nclass Static { Parts.Gear A(Parts.Gear g) => g.Oiled(); }\n"),
            ("Self.cs", "class Self { const string Me = nameof(Me); }\n"),
            ("Span.cs", own),
            // A type of a unit that is not seen does not hide the one that is meant.
            ("Far/Far.csproj", "<Project Sdk=\"Microsoft.NET.Sdk\" />"),
            ("Far/Gear.cs", "namespace App.Far { class Gear { } }\nclass Gear { }\n"),
            ("Made.cs", MADE),
        ],
    );
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    // What an older one asks for, a newer one may not; and what is not there may have what one of ours is called like.
    let old = r#"<PackageReference Include="Parts" Version="3.0.0" /><PackageReference Include="Mongo.Driver" Version="3.0.0" />"#;
    let more = "using Mongo.Bson;\nnamespace Mongo.Driver { class Ours { ObjectId id; } }\nclass Shelf : Parts.IShelf<int> { }\n";
    let r = packaged(old, &[("More.cs", more)]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    let ways = r#"using System;
using System.Threading.Tasks;
class Ways
{
    static int Do(Func<Task> f) => 1;
    static T Do<T>(Func<Task<T>> f) => default;
    static async Task<int> All() { await Task.Delay(1); return Do(async () => { await Task.Delay(1); }) + Do(async () => { await Task.Delay(1); return "a"; }).Length; }
}
"#;
    let r = one("", &[("Ways.cs", ways)]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
}

const MADE: &str = r#"using Parts;
using Parts.More;
class Loki : ILabelled { public string Label => ""; }
class Numbers : Reader<int> { public override int Read(string from) => 1; }
interface IHolds { object Data { get; } }
interface IHolds<T> : IHolds { new T Data { get; } }
record Held<T>(T Data) : IHolds<T> { object IHolds.Data => Data; }
class Weight
{
    public static implicit operator int(Weight w) => 1;
    // What it could be made into is not what is added to.
    void Do(Weight w) => w.Weighed().Turn(1);
}
record Page { public void Deconstruct(out int number, out int size) { number = size = 1; } }
record Asked(string Name, Gear Of, int Limit) : Page
{
    static void Do(Asked a) { var (name, of, limit) = a; of.Turn(1); }
}
"#;

#[test]
fn units_a_pattern_names() {
    let all = r#"<Project>
  <PropertyGroup><Inner>$(MSBuildThisFileDirectory)Inner\*.csproj</Inner></PropertyGroup>
  <ItemGroup Condition="$(MSBuildProjectName.EndsWith('Api'))"><ProjectReference Include="..\Parts\**\Use\*.csproj" /></ItemGroup>
  <ItemGroup Condition="$(MSBuildProjectFullPath.Contains('Parts$([System.IO.Path]::DirectorySeparatorChar)')) and !$(MSBuildProjectName.EndsWith('Api'))"><ProjectReference Include="$(Inner)" /></ItemGroup>
</Project>"#;
    let unit = r#"<Project Sdk="Microsoft.NET.Sdk" />"#;
    let r = Repo::with(&[
        ("Directory.Build.targets", all),
        ("Api/Api.csproj", unit),
        ("Api/Start.cs", "using One;\nclass Start { void Do(string s) { s.Begin(); } }\n"),
        ("Parts/One/Use/One.csproj", unit),
        (
            "Parts/One/Use/Uses.cs",
            "namespace One;\npublic static class Uses { public static void Begin(this string s) { Inner.Core.Go(); } }\n",
        ),
        ("Inner/Inner.csproj", unit),
        ("Inner/Core.cs", "namespace Inner;\npublic static class Core { public static void Go() { } }\n"),
    ]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    r.edit("Inner/Core.cs", "Go()", "Went()");
    assert!(section(&r.check(), "BROKEN").contains("Uses.cs:2"), "{}", r.check());
}

#[test]
fn what_is_missed_on_lines_nobody_touched() {
    let a = r#"namespace A;

public delegate int Rate(int n);

public class Table
{
    public bool ShowHeaders { get; set; } = true;

    public int Of(int a, int b)
    {
        var total = a + 1;
        return total +
            b;
    }
}

public static class TableExtensions
{
    public static Table ShowHeaders(this Table table)
    {
        table.ShowHeaders = true;
        return table;
    }

    public static bool Shown(Table table) => table.ShowHeaders;

    public static int Most(this Table table, Rate by)
    {
        if (table.ShowHeaders) return by(1);
        return table.ShowHeaders ? 1 : 2;
    }

    public static int All(Table table) => table.ShowHeaders().Most(n => n + 1);
}
"#;
    let r = one("", &[("Table.cs", a)]);
    assert_eq!(change::audit(&project::load(&r.0, None)), Vec::<String>::new());
    for (from, to, title, lines) in [
        ("var total", "var sum", "UNDECLARED", &[12][..]),
        ("int a, int b", "int a", "UNDECLARED", &[13]),
        // The function of that name is no value.
        ("bool ShowHeaders {", "bool HeadersShown {", "CALLS THAT DO NOT FIT", &[21, 25, 29, 30]),
        ("Rate(int n)", "Rate(int n, int m)", "CALLS THAT DO NOT FIT", &[33]),
    ] {
        r.edit("Table.cs", from, to);
        let t = r.check();
        let said = section(&t, title);
        assert!(lines.iter().all(|l| said.contains(&format!("Table.cs:{l}:"))), "{to}:\n{t}");
        r.undo();
    }
}

/// A class that says nothing of what it is based on passes nothing to it.
#[test]
fn what_a_base_class_takes() {
    let a = r#"namespace A;
public class Base { public Base() { } }
public class Low : Base { }
public class Mid : Base
{
    public Mid(int a) { }
    public Mid() : this(1) { }
    public Mid(string s) : base() { }
    static Mid() { }
}
public class Head(int a) : Base { public int A => a; }
public class Lower : Low { }
"#;
    let r = one("", &[("Base.cs", a)]);
    r.edit("Base.cs", "public Base() { }", "public Base(int n) { }");
    let t = r.check();
    let said = section(&t, "CALLS THAT DO NOT FIT");
    assert!(
        ["4 places", "Base.cs:3:", "Base.cs:6:", "Base.cs:8:", "Base.cs:11:", "`base()` is implied"].iter().all(|w| said.contains(w)),
        "{t}"
    );
    r.undo();
    r.edit("Base.cs", "public Base() { }", "public Base(int n = 1) { }");
    assert!(!r.check().contains("FIT"));
}

/// What little is known of a package does not hide what was sure before the edit.
#[test]
fn what_was_ours_before() {
    let own = r#"using System;
using Parts;
namespace App;
static class Adds
{
    public static Gear Mine(this Gear g) => g;
    static void Do(Gear g) => g.Mine();
}
"#;
    // One is not there at all: it may add a `Mine` too, but until now it was this one.
    let asks = format!(r#"{PARTS}<PackageReference Include="Maker" Version="1.0.0" />"#);
    let r = packaged(&asks, &[("Adds.cs", own)]);
    r.edit("Adds.cs", "this Gear g)", "this Gear g, int by)");
    assert!(section(&r.check(), "CALLS THAT DO NOT FIT").contains("Adds.cs:7"), "{}", r.check());

    // And of one that was read in another version, the spaces it has are known.
    let more = "using System;\nclass Outer\n{\n    object Do() => new Inner();\n    class Inner { }\n}\n";
    let asks = r#"<PackageReference Include="System.Parts" Version="1.3.0" />"#;
    let spec = "<package><metadata><id>System.Parts</id></metadata></package>";
    let r = packaged(asks, &[("App.cs", ""), ("Outer.cs", more), (".packages/system.parts/1.2.0/system.parts.nuspec", spec)]);
    let to = r.0.join(".packages/system.parts/1.2.0/lib/netstandard2.0");
    std::fs::create_dir_all(&to).unwrap();
    std::fs::copy(r.0.join(".packages/parts/1.2.0/lib/netstandard2.0/Parts.dll"), to.join("System.Parts.dll")).unwrap();
    r.edit("Outer.cs", "class Inner", "class Within");
    let t = r.check();
    assert!(t.contains("BROKEN: 1 place") && t.contains("Outer.cs:4"), "{t}");
}
