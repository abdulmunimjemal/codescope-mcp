using System.Diagnostics;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;

/// How good is `codescope check` at finding what an edit breaks in C#?
/// Makes one deliberate edit at a time in a scratch copy of a project and compares
/// the reported lines with the new errors the C# compiler finds.
///
///   mutate GIT_PROJECT CODESCOPE COUNT SEED [project.assets.json]
static class Mutate {
    record Edit(string Kind, string Name, string File, string After, int Line, int Added);
    record Err(string Code, string Message);

    // Errors that say "this name, member, argument or required member is wrong".
    static readonly HashSet<string> Ours = [.. ("CS0103 CS0246 CS0234 CS0117 CS1061 CS0426 CS0400 CS0535 CS0534 CS0737 CS0738 CS0115 CS0122 CS0506 CS0507 CS0539 CS0540 CS0550 CS0551 "
        + "CS1501 CS7036 CS1503 CS1502 CS1739 CS1729 CS1955 CS1929 CS0123 CS0272 CS0271 CS1935 CS1593 CS1620 CS1615 CS1744 CS1746 CS8129 CS1579 CS0305 CS0308 CS0407 CS1660 CS8917 CS0104 CS0111 CS0161").Split(' ')];

    public static void Run(string[] a) {
        var s = new Solution(a[0], a.ElementAtOrDefault(4));
        var rnd = new Random(int.Parse(a[3]) * 7919);
        int threads = int.Parse(Environment.GetEnvironmentVariable("THREADS") ?? "3");
        var few = new ParallelOptions { MaxDegreeOfParallelism = threads };
        var was = Errors(s, s.All.ToList(), few);
        var built = s.Built;
        var kinds = new SortedDictionary<string, List<Edit>>(StringComparer.Ordinal);
        foreach (var f in s.Text.Keys.Where(f => built.Contains(f) && !Regex.IsMatch(f, @"(^|/)[^/]*(tests?|samples?|bench(mark)?s?|examples?|docs?|build)/", RegexOptions.IgnoreCase))) Edits(s, f, kinds);
        var picked = new List<Edit>();
        var names = kinds.Keys.ToList();
        for (int i = 0; i < int.Parse(a[2]) && names.Count > 0; i++) { var pool = kinds[names[i % names.Count]]; picked.Add(pool[rnd.Next(pool.Count)]); }

        // The compiler is asked about several edits at once, codescope about one after the other.
        var truth = new Dictionary<string, List<Err>>[picked.Count];
        Parallel.For(0, picked.Count, few, i => truth[i] = Errors(s, s.With(picked[i].File, s.Parse(picked[i].File, picked[i].After)), new() { MaxDegreeOfParallelism = 1 }));

        var score = new SortedDictionary<string, int[]>(StringComparer.Ordinal);
        var detail = new List<string>();
        var took = new List<double>();
        int skipped = 0;
        for (int i = 0; i < picked.Count; i++) {
            var e = picked[i];
            var all = new SortedDictionary<string, Err>(StringComparer.Ordinal);
            foreach (var (k, v) in truth[i]) {
                var (f, l) = Split(k);
                var before = was.GetValueOrDefault(f == e.File && l > e.Line ? $"{f}:{l - e.Added}" : k, []);
                var fresh = v.Where(m => !before.Contains(m)).ToList();
                if (fresh.Count > 0) all[k] = fresh.FirstOrDefault(m => Ours.Contains(m.Code)) ?? fresh[0];
            }
            var want = all.Where(x => Ours.Contains(x.Value.Code)).Select(x => x.Key).ToHashSet();
            string at = $"{s.Root}/{e.File}";
            byte[] old = File.ReadAllBytes(at);
            var clock = Stopwatch.StartNew();
            string json;
            try {
                File.WriteAllText(at, e.After, new UTF8Encoding(s.HasMark(e.File)));
                clock.Restart();
                json = Ask(a[1], s.Root);
                took.Add(clock.Elapsed.TotalMilliseconds);
            } finally { File.WriteAllBytes(at, old); }
            var how = new Dictionary<string, string>();
            using var said = JsonDocument.Parse(json);
            var got = Places(said, "problems", how); got.UnionWith(Places(said, "syntax_errors", how));
            var soft = Places(said, "unsure", how); soft.UnionWith(got);
            // Code of no unit is not judged, nor what stands in a file the compiler could not work out before,
            // nor the rest of a statement in which it found something else.
            foreach (var g in got.Where(k => !all.ContainsKey(k)).GroupBy(k => Split(k).File).ToList()) {
                var lines = all.Keys.Select(Split).Where(x => x.File == g.Key).Select(x => x.Line).ToHashSet();
                var tree = g.Key == e.File ? s.Parse(e.File, e.After) : built.Contains(g.Key) ? s.Tree(g.Key) : null;
                bool dark = tree == null || was.Keys.Any(k => Split(k).File == g.Key);
                foreach (var k in g.ToList()) if (dark || Hidden(tree, Split(k).Line, lines)) { got.Remove(k); skipped++; }
            }
            // edits, broke, noticed, want, hit, told, said, right, quiet, cried
            if (!score.TryGetValue(e.Kind, out var n)) score[e.Kind] = n = new int[10];
            int hit = want.Count(got.Contains);
            n[0]++; n[3] += want.Count; n[4] += hit; n[5] += want.Count(soft.Contains); n[6] += got.Count; n[7] += got.Count(all.ContainsKey);
            if (want.Count > 0) { n[1]++; if (hit > 0) n[2]++; } else if (all.Count == 0) { n[8]++; if (got.Count > 0) n[9]++; }
            string what = $"{e.Kind} {e.File}:{e.Line} {e.Name}: ";
            if (want.Count > 0 && hit == 0) detail.Add("UNNOTICED " + what + Brief(want.Order().First(), all));
            foreach (var k in want.Where(k => !soft.Contains(k)).Order()) detail.Add("MISS  " + what + Brief(k, all));
            foreach (var k in got.Where(k => !all.ContainsKey(k)).Order()) detail.Add($"FALSE {what}{k} {how[k]}");
        }
        took.Sort();
        Console.WriteLine($"{Path.GetFileName(s.Root)}  {picked.Count} edits, {(took.Count == 0 ? 0 : took[took.Count / 2]):F0} ms per check, {skipped} lines not judged");
        foreach (var (k, v) in score) Line(k, v);
        var sum = Enumerable.Range(0, 10).Select(i => score.Values.Sum(v => v[i])).ToArray();
        Line("ALL", sum);
        string[] keys = ["edits", "broke", "noticed", "want", "hit", "told", "said", "right", "quiet", "cried"];
        Console.WriteLine("JSON {" + string.Join(",", keys.Select((k, i) => $"\"{k}\":{sum[i]}")) + "}");
        detail.ForEach(Console.WriteLine);
    }

    static (string File, int Line) Split(string k) { int c = k.LastIndexOf(':'); return (k[..c], int.Parse(k[(c + 1)..])); }
    static string Brief(string k, IDictionary<string, Err> all) => $"{k} {all[k].Code} {all[k].Message.Replace('\n', ' ')}";
    static string Pc(int a, int b) => b == 0 ? "    -" : $"{100.0 * a / b,5:F1}";
    static void Line(string k, int[] v) => Console.WriteLine($"{k,-28} edits {v[0],4}  noticed {Pc(v[2], v[1])} of {v[1]}  lines {v[3],5} found {Pc(v[4], v[3])} (+unsure {Pc(v[5], v[3])})  reported {v[6],5} right {Pc(v[7], v[6])}  harmless edits {v[8]}, false alarms {v[9]}");

    static string Ask(string bin, string root) {
        using var p = Process.Start(new ProcessStartInfo(bin, ["check", "--json", "--root", root]) { RedirectStandardOutput = true, RedirectStandardError = true });
        p.ErrorDataReceived += (_, _) => { }; p.BeginErrorReadLine();
        string s = p.StandardOutput.ReadToEnd();
        p.WaitForExit();
        return s;
    }

    /// `path:line` of each entry of a list in the answer.
    static HashSet<string> Places(JsonDocument said, string key, Dictionary<string, string> how) {
        var to = new HashSet<string>();
        if (said.RootElement.TryGetProperty(key, out var list))
            foreach (var x in list.EnumerateArray()) {
                string kind = x.TryGetProperty("problem", out var p) ? p.GetString() : key;
                if (kind == "follows" || !x.TryGetProperty("file", out var f) || !x.TryGetProperty("line", out var l)) continue;
                string k = $"{f.GetString()}:{l.GetInt32()}";
                to.Add(k); how.TryAdd(k, kind);
            }
        return to;
    }

    /// What the compiler objects to, by `path:line`.
    static Dictionary<string, List<Err>> Errors(Solution s, List<CSharpCompilation> all, ParallelOptions few) {
        var to = new Dictionary<string, List<Err>>();
        Parallel.ForEach(all, few, c => {
            var list = c.GetDiagnostics().Where(d => d.Severity == DiagnosticSeverity.Error && d.Location.SourceTree is { FilePath: not "" }).ToList();
            lock (to) foreach (var d in list) {
                string k = $"{s.Rel(d.Location.SourceTree.FilePath)}:{At(d)}";
                if (!to.TryGetValue(k, out var here)) to[k] = here = [];
                var e = new Err(d.Id, d.GetMessage());
                if (!here.Contains(e)) here.Add(e);
            }
        });
        return to;
    }

    /// The line of an error. One about an argument belongs to the call, whose name may stand lines above.
    static int At(Diagnostic d) {
        var tree = d.Location.SourceTree;
        int Line(int pos) => tree.GetText().Lines.GetLinePosition(pos).Line + 1;
        if (d.Id is "CS1503" or "CS1739" or "CS1593" or "CS1660" or "CS1620" or "CS1615" or "CS1744") {
            var n = tree.GetRoot().FindNode(d.Location.SourceSpan, getInnermostNodeForTie: true).FirstAncestorOrSelf<ArgumentSyntax>()?.Parent?.Parent;
            if (n is InvocationExpressionSyntax i) return Line(i.Expression switch { MemberAccessExpressionSyntax m => m.Name.SpanStart, MemberBindingExpressionSyntax m => m.Name.SpanStart, var x => x.SpanStart });
            if (n is not null) return Line(n.SpanStart);
        }
        // What is called on something may stand lines below that.
        if (d.Id is "CS1929" && tree.GetRoot().FindNode(d.Location.SourceSpan, getInnermostNodeForTie: true) is { } on) {
            if (on.Ancestors().OfType<MemberAccessExpressionSyntax>().FirstOrDefault(m => m.Expression.Span == d.Location.SourceSpan) is { } m) return Line(m.Name.SpanStart);
        }
        // A class that lacks something is meant by its name, not by the interface it names.
        if (d.Id is "CS0535" or "CS0737" or "CS0738" && tree.GetRoot().FindNode(d.Location.SourceSpan).FirstAncestorOrSelf<BaseTypeDeclarationSyntax>() is { } t) return Line(t.Identifier.SpanStart);
        return Line(d.Location.SourceSpan.Start);
    }

    /// Is this line in a statement or member head in which the compiler stopped at another error?
    static bool Hidden(SyntaxTree tree, int line, HashSet<int> errors) {
        var text = tree.GetText();
        int Of(int pos) => text.Lines.GetLinePosition(pos).Line + 1;
        return tree.GetRoot().DescendantNodes(text.Lines[Math.Min(line, text.Lines.Count) - 1].Span)
            .Where(n => n is ExpressionStatementSyntax or ReturnStatementSyntax or LocalDeclarationStatementSyntax or ThrowStatementSyntax or YieldStatementSyntax or ArrowExpressionClauseSyntax or FieldDeclarationSyntax or EqualsValueClauseSyntax)
            .Any(n => Of(n.SpanStart) is var a && Of(n.Span.End) is var b && a <= line && line <= b && errors.Any(e => a <= e && e <= b));
    }

    static void Edits(Solution s, string f, SortedDictionary<string, List<Edit>> kinds) {
        string t = s.Text[f];
        var root = s.Tree(f).GetRoot();
        int Lines(string x) => x.Count(c => c == '\n');
        void Put(string kind, string name, int from, int to, string by) {
            if (!kinds.TryGetValue(kind, out var l)) kinds[kind] = l = [];
            l.Add(new(kind, name, f, t[..from] + by + t[to..], Lines(t[..from]) + 1, Lines(by) - Lines(t[from..to])));
        }
        void Rename(SyntaxToken id) { if (!id.IsMissing) Put("rename", id.ValueText, id.SpanStart, id.Span.End, id.Text + "Renamed"); }
        void Delete(SyntaxNode n, string name) => Put("delete member", name, n.SpanStart, n.Span.End, "");
        void Parameter(ParameterListSyntax l, string name) {
            var ps = l.Parameters;
            var last = ps.LastOrDefault(p => p.Default == null && !p.Modifiers.Any(SyntaxKind.ParamsKeyword));
            bool more = ps.Any(x => x.Default != null || x.Modifiers.Any(SyntaxKind.ParamsKeyword));
            int at = last?.Span.End ?? l.OpenParenToken.Span.End;
            Put("new parameter", name, at, at, last != null ? ", string added" : more ? "string added, " : "string added");
            if (more) return;
            Put("harmless: optional parameter", name, at, at, last != null ? ", string added = null" : "string added = null");
        }
        void Private(SyntaxTokenList mods, string name) {
            var open = mods.Where(m => m.IsKind(SyntaxKind.PublicKeyword) || m.IsKind(SyntaxKind.ProtectedKeyword) || m.IsKind(SyntaxKind.InternalKeyword)).ToList();
            if (open.Count > 0) Put("made private", name, open[0].SpanStart, open[^1].Span.End, "private");
        }
        foreach (var n in root.DescendantNodes()) {
            // The other branches of an `#if` stand in the text too: such members are left alone.
            if (n is MemberDeclarationSyntax and not BaseNamespaceDeclarationSyntax && n.ContainsDirectives) { if (n is not BaseTypeDeclarationSyntax) continue; }
            switch (n) {
                case UsingDirectiveSyntax u when u.Alias == null && !n.ContainsDirectives: Put("dropped using", u.NamespaceOrType.ToString(), u.SpanStart, u.Span.End, ""); break;
                case BaseTypeDeclarationSyntax c:
                    // The constructors go by its name too.
                    var own = new List<SyntaxToken> { c.Identifier };
                    if (c is TypeDeclarationSyntax tt) own.AddRange(tt.Members.Select(m => m switch { ConstructorDeclarationSyntax x => x.Identifier, DestructorDeclarationSyntax x => x.Identifier, _ => default }).Where(x => !x.IsKind(SyntaxKind.None)));
                    var b = new StringBuilder(t[c.Identifier.SpanStart..c.Span.End]);
                    foreach (var o in own.OrderByDescending(o => o.SpanStart)) b.Insert(o.Span.End - c.Identifier.SpanStart, "Renamed");
                    if (!c.Modifiers.Any(SyntaxKind.PartialKeyword)) Put("rename", c.Identifier.ValueText, c.Identifier.SpanStart, c.Span.End, b.ToString());
                    if (c is not TypeDeclarationSyntax d || d.CloseBraceToken.IsMissing || d.CloseBraceToken.IsKind(SyntaxKind.None)) break;
                    int end = d.CloseBraceToken.SpanStart;
                    bool face = d is InterfaceDeclarationSyntax;
                    if (face || d.Modifiers.Any(SyntaxKind.AbstractKeyword)) Put("new required member", d.Identifier.ValueText, end, end, face ? "\n  string AddedMember();\n" : "\n  public abstract string AddedMember();\n");
                    if (d is ClassDeclarationSyntax && !d.Modifiers.Any(SyntaxKind.StaticKeyword)) Put("harmless: private member", d.Identifier.ValueText, end, end, "\n  private static int AddedHelper(int x) { return x + 1; }\n");
                    foreach (var m in d.Members.OfType<MethodDeclarationSyntax>().Where(m => !m.ContainsDirectives))
                        Put("harmless: moved member", m.Identifier.ValueText, m.SpanStart, end, t[m.Span.End..end] + "\n" + t[m.SpanStart..m.Span.End] + "\n");
                    if (d is RecordDeclarationSyntax { ParameterList: { } pl }) Parameter(pl, d.Identifier.ValueText);
                    break;
                case MethodDeclarationSyntax m:
                    Rename(m.Identifier); Delete(m, m.Identifier.ValueText); Private(m.Modifiers, m.Identifier.ValueText); Parameter(m.ParameterList, m.Identifier.ValueText);
                    if (m.Body?.Statements.LastOrDefault() is ReturnStatementSyntax { Expression: { } } r) Put("lost return", m.Identifier.ValueText, r.SpanStart, r.Span.End, "");
                    Put("harmless: comment", m.Identifier.ValueText, m.SpanStart, m.SpanStart, "// A note on what comes next.\n");
                    if (m.ParameterList.Parameters.LastOrDefault() is { } p) {
                        var x = new StringBuilder(t[m.SpanStart..m.Span.End]);
                        foreach (var o in m.DescendantTokens().Where(o => o.IsKind(SyntaxKind.IdentifierToken) && o.ValueText == p.Identifier.ValueText && o.Parent is IdentifierNameSyntax { Parent: not (MemberAccessExpressionSyntax or NameColonSyntax or MemberBindingExpressionSyntax) } or IdentifierNameSyntax { Parent: MemberAccessExpressionSyntax { Expression: IdentifierNameSyntax } } or ParameterSyntax)
                            .Where(o => o.ValueText == p.Identifier.ValueText && (o.Parent.Parent is not MemberAccessExpressionSyntax ma || ma.Expression == o.Parent)).OrderByDescending(o => o.SpanStart)) x.Insert(o.Span.End - m.SpanStart, "Now");
                        Put("harmless: renamed parameter", m.Identifier.ValueText, m.SpanStart, m.Span.End, x.ToString());
                    }
                    break;
                case ConstructorDeclarationSyntax m: Delete(m, m.Identifier.ValueText); Private(m.Modifiers, m.Identifier.ValueText); Parameter(m.ParameterList, m.Identifier.ValueText); break;
                case PropertyDeclarationSyntax v: Rename(v.Identifier); Delete(v, v.Identifier.ValueText); Private(v.Modifiers, v.Identifier.ValueText); break;
                case EventDeclarationSyntax v: Rename(v.Identifier); Delete(v, v.Identifier.ValueText); break;
                case BaseFieldDeclarationSyntax v when v.Declaration.Variables.Count == 1: { var id = v.Declaration.Variables[0].Identifier; Rename(id); Delete(v, id.ValueText); Private(v.Modifiers, id.ValueText); break; }
                case EnumMemberDeclarationSyntax v: Rename(v.Identifier); break;
                case MemberAccessExpressionSyntax m when m.Name is IdentifierNameSyntax: Put("invented member", m.Name.Identifier.ValueText, m.Name.SpanStart, m.Name.Span.End, m.Name.Identifier.Text + "Invented"); break;
            }
        }
    }
}
