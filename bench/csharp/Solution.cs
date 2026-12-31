using System.Collections.Concurrent;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using System.Xml.Linq;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.Text;

/// What one `.csproj` says, read without running anything of it.
class Unit {
    public string Path, Dir, Name;
    public List<string> Files = [], Sees = [], Friends = [];
    public List<(string What, string Alias, bool Static)> Usings = [];
    public bool Unsafe, Exe;
    readonly Dictionary<string, string> props = new(StringComparer.OrdinalIgnoreCase);

    static readonly string[] Common = ["System", "System.IO", "System.Linq", "System.Collections.Generic", "System.Threading", "System.Threading.Tasks", "System.Net.Http"];
    static readonly string[] Host = ["Microsoft.Extensions.Configuration", "Microsoft.Extensions.DependencyInjection", "Microsoft.Extensions.Hosting", "Microsoft.Extensions.Logging"];
    static readonly string[] Web = [.. Host, "System.Net.Http.Json", "Microsoft.AspNetCore.Builder", "Microsoft.AspNetCore.Hosting", "Microsoft.AspNetCore.Http", "Microsoft.AspNetCore.Routing"];

    public Unit(string root, string path) {
        Path = path; Dir = System.IO.Path.GetDirectoryName(path); Name = System.IO.Path.GetFileNameWithoutExtension(path);
        props["TargetFramework"] = "net10.0"; props["MSBuildProjectDirectory"] = Dir; props["MSBuildProjectName"] = Name; props["MSBuildProjectFullPath"] = path; props["Configuration"] = "Debug";
        var parts = new List<(XElement, string)>();
        Load(Above(root, "Directory.Build.props"), parts); Load(path, parts); Load(Above(root, "Directory.Build.targets"), parts);
        Name = props.GetValueOrDefault("AssemblyName") is { Length: > 0 } n && !n.Contains('$') ? n : Name;
        Unsafe = On("AllowUnsafeBlocks"); Exe = props.GetValueOrDefault("OutputType")?.EndsWith("exe", StringComparison.OrdinalIgnoreCase) ?? false;
        string sdk = parts.Select(p => p.Item1).FirstOrDefault(p => p.Attribute("Sdk") != null)?.Attribute("Sdk").Value ?? "";
        if (sdk.EndsWith(".Web") || sdk.EndsWith(".Worker")) Exe = true;
        if (On("ImplicitUsings") || props.GetValueOrDefault("ImplicitUsings") == "enable")
            foreach (var u in Common.Concat(sdk.EndsWith(".Web") ? Web : sdk.EndsWith(".Worker") ? Host : [])) Usings.Add((u, null, false));
        var files = new HashSet<string>();
        if (props.GetValueOrDefault("EnableDefaultCompileItems") != "false") files.UnionWith(Glob("**/*.cs").Where(f => !Under(f, "bin") && !Under(f, "obj")));
        foreach (var (top, at) in parts) {
            props["MSBuildThisFileDirectory"] = System.IO.Path.GetDirectoryName(at) + "/";
            foreach (var g in top.Elements().Where(e => e.Name.LocalName == "ItemGroup" && Holds(e)))
                foreach (var i in g.Elements().Where(Holds)) Item(i, files);
        }
        Files = [.. files.Where(File.Exists).Order(StringComparer.Ordinal)];
    }

    void Item(XElement i, HashSet<string> files) {
        string Of(string a) => Fill(i.Attribute(a)?.Value ?? i.Elements().FirstOrDefault(e => e.Name.LocalName == a)?.Value ?? "");
        IEnumerable<string> All(string a) => Of(a).Split(';', StringSplitOptions.TrimEntries | StringSplitOptions.RemoveEmptyEntries);
        switch (i.Name.LocalName) {
            case "Using":
                foreach (var r in All("Remove")) Usings.RemoveAll(u => u.What == r);
                foreach (var u in All("Include")) Usings.Add((u, Of("Alias") is { Length: > 0 } a ? a : null, Of("Static").Equals("true", StringComparison.OrdinalIgnoreCase)));
                break;
            case "Compile":
                foreach (var r in All("Remove")) files.ExceptWith(Glob(r));
                var not = All("Exclude").SelectMany(Glob).ToHashSet();
                foreach (var f in All("Include")) files.UnionWith(Glob(f).Where(f => !not.Contains(f)));
                break;
            case "ProjectReference": Sees.AddRange(All("Include").SelectMany(Glob)); break;
            // It may be a unit of this very project.
            case "PackageReference": Sees.AddRange(All("Include")); break;
            case "AssemblyAttribute" when i.Value.Length > 0: Friends.Add(i.Elements().First().Value.Trim().Split(',')[0]); break;
            case "InternalsVisibleTo" or "InternalsVisibleToProject": Friends.AddRange(All("Include").Select(f => f.Split(',')[0])); break;
        }
    }

    bool On(string p) => props.GetValueOrDefault(p)?.Trim().Equals("true", StringComparison.OrdinalIgnoreCase) ?? false;
    bool Under(string f, string d) => System.IO.Path.GetRelativePath(Dir, f).Split('/').SkipLast(1).Contains(d);
    string Full(string p) => System.IO.Path.GetFullPath(p.Replace('\\', '/'), Dir);

    IEnumerable<string> Glob(string p) {
        p = Full(p);
        if (!p.Contains('*')) return [p];
        string dir = p[..p.IndexOf('*')]; dir = dir[..dir.LastIndexOf('/')];
        if (!Directory.Exists(dir)) return [];
        var r = new Regex("^" + Regex.Escape(p).Replace("\\*\\*/", "(.*/)?").Replace("\\*\\*", ".*").Replace("\\*", "[^/]*") + "$");
        return Directory.EnumerateFiles(dir, "*" + System.IO.Path.GetExtension(p), SearchOption.AllDirectories).Where(f => r.IsMatch(f));
    }

    string Above(string root, string name) {
        for (string d = Dir; d.Length >= root.Length; d = System.IO.Path.GetDirectoryName(d))
            if (File.Exists($"{d}/{name}")) return $"{d}/{name}";
        return null;
    }

    /// Notes the properties of a file and of those it takes in, in order.
    void Load(string path, List<(XElement, string)> parts, int depth = 0) {
        if (path == null || depth > 8 || !File.Exists(path)) return;
        XElement top;
        try { top = XDocument.Load(path).Root; } catch (Exception e) when (e is System.Xml.XmlException) { return; }
        parts.Add((top, path));
        foreach (var e in top.Elements()) {
            props["MSBuildThisFileDirectory"] = System.IO.Path.GetDirectoryName(path) + "/";
            if (!Holds(e)) continue;
            if (e.Name.LocalName == "PropertyGroup") { foreach (var p in e.Elements().Where(Holds)) props[p.Name.LocalName] = Fill(p.Value.Trim()); }
            else if (e.Name.LocalName == "Import" && e.Attribute("Project") is { } a) {
                string to = a.Value.Contains("GetPathOfFileAbove") ? AboveOf(path) : Fill(a.Value).Replace('\\', '/');
                if (to != null && !to.Contains('$')) Load(System.IO.Path.GetFullPath(to, System.IO.Path.GetDirectoryName(path)), parts, depth + 1);
            }
        }
    }

    static string AboveOf(string path) {
        for (string d = System.IO.Path.GetDirectoryName(System.IO.Path.GetDirectoryName(path)); d is { Length: > 1 }; d = System.IO.Path.GetDirectoryName(d))
            if (File.Exists($"{d}/{System.IO.Path.GetFileName(path)}")) return $"{d}/{System.IO.Path.GetFileName(path)}";
        return null;
    }

    string Fill(string s) {
        s = s.Replace("$([System.IO.Path]::DirectorySeparatorChar)", "/");
        // `$(MSBuildProjectName.EndsWith('Tests'))`
        s = Regex.Replace(s, @"\$\((\w+)\.(EndsWith|StartsWith|Contains)\((['`""])([^'`""]*)\3\)\)", m => {
            string v = props.GetValueOrDefault(m.Groups[1].Value, ""), w = m.Groups[4].Value;
            return (m.Groups[2].Value switch { "EndsWith" => v.EndsWith(w, StringComparison.Ordinal), "StartsWith" => v.StartsWith(w, StringComparison.Ordinal), _ => v.Contains(w) }).ToString();
        });
        return Regex.Replace(s, @"\$\((\w+)\)", m => props.GetValueOrDefault(m.Groups[1].Value, ""));
    }

    bool Holds(XElement e) => e.Attribute("Condition") is not { } c || new Cond(Fill(c.Value), Dir).Is();

    /// A condition of MSBuild, for the newest .NET. What it cannot tell is taken as met.
    class Cond(string text, string dir) {
        readonly List<string> words = [.. Regex.Matches(text, @"'[^']*'|\$\((?>[^()]+|\((?<d>)|\)(?<-d>))*\)|==|!=|>=|<=|[()!<>]|[\w.]+").Select(m => m.Value)];
        int at;
        string Peek => at < words.Count ? words[at] : "";
        public bool Is() => words.Count == 0 || Or();
        bool Or() { bool b = And(); while (Peek.Equals("or", StringComparison.OrdinalIgnoreCase)) { at++; b |= And(); } return b; }
        bool And() { bool b = One(); while (Peek.Equals("and", StringComparison.OrdinalIgnoreCase)) { at++; b &= One(); } return b; }
        bool One() {
            string w = Peek; at++;
            if (w == "!") return !One();
            if (w == "(") { bool b = Or(); at++; return b; }
            if (w.Equals("Exists", StringComparison.OrdinalIgnoreCase)) { at++; string p = Peek.Trim('\''); at += 2; return System.IO.Path.Exists(System.IO.Path.GetFullPath(p.Replace('\\', '/') is "" ? "?" : p.Replace('\\', '/'), dir)); }
            if (Peek is "==" or "!=") { bool eq = Peek == "=="; at++; string v = Peek; at++; return w.Trim('\'').Equals(v.Trim('\''), StringComparison.OrdinalIgnoreCase) == eq; }
            if (Peek is ">=" or "<=" or "<" or ">") { at += 2; return true; }
            if (Regex.Match(w, @"IsTargetFrameworkCompatible\(\s*'?[\w.]*'?\s*,\s*'?([\w.]+)") is { Success: true } m) return Regex.IsMatch(m.Groups[1].Value, @"^net(\d+\.0|standard.*|coreapp.*)$") && m.Groups[1].Value != "net11.0";
            return !w.Trim('\'').Equals("false", StringComparison.OrdinalIgnoreCase);
        }
    }
}

/// A project as the compiler sees it: one compilation for each `.csproj`.
class Solution {
    public readonly string Root;
    public readonly SortedDictionary<string, string> Text = new(StringComparer.Ordinal);
    readonly List<Unit> units = [];
    readonly Dictionary<string, CSharpCompilation> made = [];
    readonly MetadataReference[] refs;
    readonly CSharpParseOptions parse;
    /// Of each file, the tree that stands for it in every unit it is part of.
    readonly Dictionary<string, SyntaxTree> trees = [];

    static readonly string Packs = Path.Combine(Path.GetDirectoryName(typeof(object).Assembly.Location), "../../../packs");

    public static IEnumerable<string> Framework(string pack) =>
        Directory.EnumerateFiles(Directory.EnumerateDirectories(Directory.EnumerateDirectories($"{Packs}/{pack}").Order().Last() + "/ref").First(), "*.dll");

    static readonly string[] Others = ["NETFRAMEWORK", "NETSTANDARD", "NETFX", "NET1", "NET2", "NET3", "NET4", "UNITY", "MONO", "SILVERLIGHT", "WINDOWS_PHONE", "PORTABLE",
        "XAMARIN", "__", "UAP", "WINDOWS_UWP", "DNXCORE", "ASPNET50", "DNX", "WINDOWS_APP", "WP", "PocketPC", "NETCF", "NO_", "false", "true"];
    /// The same choice as in `csharp.rs`: the newest .NET, with everything a project may turn on.
    static bool IsSet(string s) => !Others.Any(s.StartsWith) || s.StartsWith("NET10");

    public Solution(string root, string packages) {
        Root = Path.GetFullPath(root);
        foreach (var f in Directory.EnumerateFiles(Root, "*.cs", SearchOption.AllDirectories)) {
            string r = Rel(f);
            if (!Regex.IsMatch(r, @"(^|/)(bin|obj|\.git)/")) Text[r] = File.ReadAllText(f);
        }
        var symbols = Text.Values.SelectMany(t => Regex.Matches(t, @"^\s*#\s*(?:if|elif)\b(.*)$", RegexOptions.Multiline)).SelectMany(m => Regex.Matches(m.Groups[1].Value.Split("//")[0], @"\w+")).Select(m => m.Value).Distinct().Where(IsSet);
        parse = new CSharpParseOptions(LanguageVersion.Preview, DocumentationMode.None, SourceCodeKind.Regular, symbols);
        var dlls = Framework("Microsoft.NETCore.App.Ref").Concat(Framework("Microsoft.AspNetCore.App.Ref")).ToDictionary(p => Path.GetFileName(p));
        foreach (var p in Packages(packages)) dlls.TryAdd(Path.GetFileName(p), p);
        foreach (var p in Directory.EnumerateFiles(Root, "*.csproj", SearchOption.AllDirectories).Where(p => !Regex.IsMatch(Rel(p), @"(^|/)(bin|obj)/")).Order(StringComparer.Ordinal)) units.Add(new Unit(Root, p));
        // The project's own code counts, not its package.
        foreach (var u in units) dlls.Remove(u.Name + ".dll");
        dlls.Remove("System.Runtime.Serialization.Formatters.dll");
        refs = [.. dlls.Values.Where(File.Exists).Select(p => MetadataReference.CreateFromFile(p))];
        Parallel.ForEach(Text, new ParallelOptions { MaxDegreeOfParallelism = 4 }, t => { var tree = Parse(t.Key, t.Value); lock (trees) trees[t.Key] = tree; });
        foreach (var u in units) made[u.Path] = null;
        foreach (var u in units) Make(u);
    }

    static IEnumerable<string> Packages(string assets) {
        if (assets == null) yield break;
        using var j = JsonDocument.Parse(File.ReadAllText(assets));
        string home = j.RootElement.GetProperty("packageFolders").EnumerateObject().First().Name;
        foreach (var lib in j.RootElement.GetProperty("targets").EnumerateObject().First().Value.EnumerateObject())
            if (lib.Value.TryGetProperty("compile", out var c) && j.RootElement.GetProperty("libraries").GetProperty(lib.Name).TryGetProperty("path", out var at))
                foreach (var f in c.EnumerateObject()) if (f.Name.EndsWith(".dll")) yield return $"{home}/{at.GetString()}/{f.Name}";
    }

    public bool HasMark(string f) { using var r = File.OpenRead($"{Root}/{f}"); return r.ReadByte() == 0xEF && r.ReadByte() == 0xBB; }
    public string Rel(string p) => Path.GetRelativePath(Root, p).Replace('\\', '/');
    public SyntaxTree Parse(string file, string text) => CSharpSyntaxTree.ParseText(SourceText.From(text, Encoding.UTF8), parse, $"{Root}/{file}");

    CSharpCompilation Make(Unit u) {
        if (made[u.Path] is { } done) return done;
        made[u.Path] = CSharpCompilation.Create(u.Name);
        var see = Seen(u).Where(s => s != u).ToList();
        foreach (var s in see) Make(s);
        var own = u.Files.Select(f => trees.GetValueOrDefault(Rel(f))).Where(t => t != null).ToList();
        var more = new StringBuilder();
        foreach (var (what, alias, st) in u.Usings) more.AppendLine($"global using {(st ? "static " : "")}{(alias == null ? "" : alias + " = ")}{what};");
        foreach (var f in u.Friends) more.AppendLine($"[assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"{f}\")]");
        // Friends are named with a key, but nothing is signed here.
        foreach (var t in own) foreach (Match m in Regex.Matches(t.ToString(), "InternalsVisibleTo\\(\"([^\",]+)\\s*,")) more.AppendLine($"[assembly: System.Runtime.CompilerServices.InternalsVisibleTo(\"{m.Groups[1].Value}\")]");
        own.Add(CSharpSyntaxTree.ParseText(more.ToString(), parse));
        var o = new CSharpCompilationOptions(u.Exe ? OutputKind.ConsoleApplication : OutputKind.DynamicallyLinkedLibrary, allowUnsafe: true, concurrentBuild: false, nullableContextOptions: NullableContextOptions.Disable);
        return made[u.Path] = CSharpCompilation.Create(u.Name, own, refs.Concat(see.Select(s => made[s.Path].ToMetadataReference())), o);
    }

    HashSet<Unit> Seen(Unit u, HashSet<Unit> all = null) {
        all ??= [];
        if (all.Add(u)) foreach (var s in u.Sees) if (units.FirstOrDefault(x => x.Path == s || x.Name == s) is { } to) Seen(to, all);
        return all;
    }

    public IEnumerable<CSharpCompilation> All => units.Select(u => made[u.Path]);
    public HashSet<string> Built => [.. units.SelectMany(u => u.Files).Select(Rel)];
    public SyntaxTree Tree(string f) => trees[f];

    /// The compilations that an edit of one file touches.
    public List<CSharpCompilation> With(string file, SyntaxTree now) {
        var old = trees[file];
        var fresh = new Dictionary<string, CSharpCompilation>();
        CSharpCompilation Of(Unit u) {
            if (fresh.TryGetValue(u.Path, out var c)) return c;
            fresh[u.Path] = null;
            c = made[u.Path];
            bool other = false;
            foreach (var s in Seen(u).Where(s => s != u)) if (Of(s) is { } n) { var was = c.References.OfType<CompilationReference>().FirstOrDefault(r => r.Compilation == made[s.Path]); if (was != null) { c = c.ReplaceReference(was, n.ToMetadataReference()); other = true; } }
            if (c.ContainsSyntaxTree(old)) { c = c.ReplaceSyntaxTree(old, now); other = true; }
            return fresh[u.Path] = other ? c : null;
        }
        return [.. units.Select(Of).Where(c => c != null)];
    }
}
