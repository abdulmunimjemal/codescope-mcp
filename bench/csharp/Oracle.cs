using System.Text.Json;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;

/// Ground truth for C#: which declaration every name means, by the compiler.
/// Only declarations of the project that other code can name count: types, methods,
/// constructors, properties, fields and events. What it cannot type is listed as such.
static class Oracle {
    record Site(string File, int Pos, int Line, int Col, string Name, string Kind);

    public static void Run(string[] a) {
        var s = new Solution(a[0], a.ElementAtOrDefault(2));
        var found = new Dictionary<(string, int), (Site At, SortedSet<string> To)>();
        var local = new Dictionary<(string, int), Site>(); var untyped = new Dictionary<(string, int), Site>();
        var gate = new object();
        var bytes = s.Text.ToDictionary(t => t.Key, t => Bytes(t.Value, s.HasMark(t.Key)));
        var errors = new Dictionary<string, int>();
        Parallel.ForEach(s.All, new ParallelOptions { MaxDegreeOfParallelism = 4 }, c => {
            foreach (var d in c.GetDiagnostics().Where(d => d.Severity == DiagnosticSeverity.Error)) lock (gate) { string m = d.Id + " " + d.GetMessage(); errors[m] = errors.GetValueOrDefault(m) + 1; }
            foreach (var t in c.SyntaxTrees.Where(t => t.FilePath != "")) {
                string f = s.Rel(t.FilePath);
                var model = c.GetSemanticModel(t);
                var lines = t.GetText().Lines;
                void Put(SyntaxToken at, string kind, IEnumerable<ISymbol> all) {
                    if (at.IsMissing) return;
                    var p = lines.GetLinePosition(at.SpanStart);
                    var site = new Site(f, bytes[f][at.SpanStart], p.Line + 1, p.Character + 1, at.ValueText, kind);
                    var key = (f, site.Pos);
                    var to = new List<string>(); bool none = true, mine = false;
                    foreach (var x in all.Where(x => x != null)) {
                        none &= x.Kind == SymbolKind.ErrorType;
                        mine |= x is ILocalSymbol or IParameterSymbol or ITypeParameterSymbol or IRangeVariableSymbol or ILabelSymbol or IMethodSymbol { MethodKind: MethodKind.LocalFunction or MethodKind.AnonymousFunction } or IFieldSymbol { ContainingType.IsTupleType: true };
                        to.AddRange(Where(s, x));
                    }
                    lock (gate) {
                        if (none) { untyped[key] = site; return; }
                        if (mine) { local[key] = site; return; }
                        if (to.Count == 0) return;
                        if (!found.TryGetValue(key, out var e)) e = (site, new(StringComparer.Ordinal)); else if (kind == "new") e.At = site;
                        e.To.UnionWith(to); found[key] = e;
                    }
                }
                foreach (var n in t.GetRoot().DescendantNodes()) {
                    switch (n) {
                        case SimpleNameSyntax id when id.Identifier.Text is not ("var" or "_" or "dynamic" or "nameof" or "field"): Name(model, id, Put); break;
                        case ConstructorInitializerSyntax i: if (model.GetSymbolInfo(i).Symbol is { } m) Put(i.ThisOrBaseKeyword, "call", [m]); break;
                        case ImplicitObjectCreationExpressionSyntax i: if (model.GetSymbolInfo(i).Symbol is { } o) Put(i.NewKeyword, "new", [o]); break;
                    }
                }
            }
        });
        var built = s.Built;
        // What no unit takes in has no truth.
        foreach (var (f, text) in s.Text.Where(t => !built.Contains(t.Key)))
            foreach (var t in s.Tree(f).GetRoot().DescendantTokens().Where(t => t.IsKind(SyntaxKind.IdentifierToken) || t.IsKind(SyntaxKind.NewKeyword) || t.IsKind(SyntaxKind.BaseKeyword) || t.IsKind(SyntaxKind.ThisKeyword)))
                untyped[(f, bytes[f][t.SpanStart])] = new Site(f, bytes[f][t.SpanStart], 0, 0, t.ValueText, "use");
        foreach (var k in found.Keys.Concat(local.Keys)) untyped.Remove(k);
        object Plain(Site x) => new { file = x.File, pos = x.Pos, line = x.Line, col = x.Col, name = x.Name, kind = x.Kind };
        var sites = found.Values.OrderBy(v => v.At.File, StringComparer.Ordinal).ThenBy(v => v.At.Pos).Select(v => new { file = v.At.File, pos = v.At.Pos, line = v.At.Line, col = v.At.Col, name = v.At.Name, kind = v.At.Kind, to = v.To });
        File.WriteAllText(a[1], JsonSerializer.Serialize(new { sites, keys = Array.Empty<int>(), untyped = untyped.Values.Select(Plain), local = local.Values.Select(Plain) }));
        Console.WriteLine($"{s.Root} files {s.Text.Count} in units {built.Count} sites {found.Count} untyped {untyped.Count} errors {errors.Values.Sum()}");
        foreach (var e in errors.OrderByDescending(e => e.Value).Take(12)) Console.WriteLine($"  {e.Value} {e.Key}");
    }

    static void Name(SemanticModel model, SimpleNameSyntax id, Action<SyntaxToken, string, IEnumerable<ISymbol>> put) {
        SyntaxNode whole = id;
        while (whole.Parent is QualifiedNameSyntax q && q.Right == whole || whole.Parent is AliasQualifiedNameSyntax a && a.Name == whole || whole.Parent is MemberAccessExpressionSyntax m && m.Name == whole || whole.Parent is MemberBindingExpressionSyntax b && b.Name == whole) whole = whole.Parent;
        // The name after `using X =`, `namespace A.B` and of an anonymous member mean nothing here.
        if (id.Parent is NameEqualsSyntax { Parent: UsingDirectiveSyntax or AnonymousObjectMemberDeclaratorSyntax }) return;
        if (whole.Parent is BaseNamespaceDeclarationSyntax) return;
        var info = model.GetSymbolInfo(id);
        if (info.Symbol is INamespaceSymbol || info.CandidateSymbols.Any(c => c is INamespaceSymbol)) return;
        if (whole.Parent is UsingDirectiveSyntax) { put(id.Identifier, "import", [info.Symbol]); return; }
        if (id.Ancestors().OfType<UsingDirectiveSyntax>().Any()) { put(id.Identifier, "type", [info.Symbol]); return; }
        if (whole.Parent is ObjectCreationExpressionSyntax o && o.Type == whole || whole.Parent is PrimaryConstructorBaseTypeSyntax p && p.Type == whole) {
            put(id.Identifier, "new", [info.Symbol, info.Symbol == null ? null : model.GetSymbolInfo(whole.Parent).Symbol]); return;
        }
        if (whole.Parent is AttributeSyntax) { put(id.Identifier, "new", [info.Symbol, (info.Symbol as IMethodSymbol)?.ContainingType]); return; }
        if (whole.Parent is InvocationExpressionSyntax i && i.Expression == whole) { put(id.Identifier, "call", [info.Symbol]); return; }
        // `nameof(Foo)` means all that are called so.
        if (info.Symbol == null && info.CandidateReason == CandidateReason.MemberGroup) { put(id.Identifier, "use", info.CandidateSymbols); return; }
        put(id.Identifier, info.Symbol is INamedTypeSymbol ? "type" : "use", [info.Symbol]);
    }

    /// `path:line` of the name of each part of a declaration in the project.
    static IEnumerable<string> Where(Solution s, ISymbol x) {
        if (x is IMethodSymbol m) x = m.ReducedFrom ?? m;
        x = x.OriginalDefinition;
        if (x is not (INamedTypeSymbol or IMethodSymbol or IPropertySymbol or IFieldSymbol or IEventSymbol) || x is ITypeSymbol { IsAnonymousType: true } || x.ContainingType is { IsAnonymousType: true }) return [];
        if (x is IMethodSymbol { IsImplicitlyDeclared: true } or IMethodSymbol { MethodKind: MethodKind.DelegateInvoke }) return [];
        var at = x.Locations.Where(l => l.IsInSource && l.SourceTree.FilePath != "");
        if (x is IMethodSymbol { PartialImplementationPart: { } other }) at = other.Locations;
        return at.Select(l => $"{s.Rel(l.SourceTree.FilePath)}:{l.GetLineSpan().StartLinePosition.Line + 1}");
    }

    /// The place in the file of each character; a mark at its start takes three bytes.
    static int[] Bytes(string t, bool mark) {
        var o = new int[t.Length + 1];
        for (int i = 0, n = mark ? 3 : 0; i < t.Length; i++) {
            o[i] = n;
            n += t[i] < 0x80 ? 1 : t[i] < 0x800 ? 2 : char.IsSurrogate(t[i]) ? 2 : 3;
            o[i + 1] = n;
        }
        return o;
    }
}
