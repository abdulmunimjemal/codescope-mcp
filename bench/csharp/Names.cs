using System.Text;
using System.Text.RegularExpressions;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;
using Microsoft.CodeAnalysis.CSharp.Syntax;

/// What .NET itself has, by name: the types and extension methods of each namespace for
/// `std_cs.txt`, and the members of each type of `std.cs` for `std_members.txt`. Last,
/// what `std.cs` says that is not so.
///
///   names FOLDER_OF_STD_CS
static class Names {
    public static void Run(string[] a) {
        var refs = Solution.Framework("Microsoft.NETCore.App.Ref").Concat(Solution.Framework("Microsoft.AspNetCore.App.Ref")).Select(p => MetadataReference.CreateFromFile(p)).ToList();
        var c = CSharpCompilation.Create("n", [], refs);
        var o = new StringBuilder();
        void Walk(INamespaceSymbol n) {
            var types = n.GetTypeMembers().Where(t => t.DeclaredAccessibility == Accessibility.Public).ToList();
            var added = types.SelectMany(t => t.GetMembers()).OfType<IMethodSymbol>().Where(m => m.IsExtensionMethod && m.DeclaredAccessibility == Accessibility.Public).Select(m => m.Name);
            if (types.Count > 0 && !n.IsGlobalNamespace) o.Append(n.ToDisplayString()).Append('|').AppendJoin(' ', types.Select(t => t.MetadataName).Distinct().Order(StringComparer.Ordinal)).Append('|').AppendJoin(' ', added.Distinct().Order(StringComparer.Ordinal)).Append('\n');
            foreach (var m in n.GetNamespaceMembers().OrderBy(m => m.Name, StringComparer.Ordinal)) Walk(m);
        }
        Walk(c.GlobalNamespace);
        File.WriteAllText(a[0] + "/std_cs.txt", o.ToString());

        // One tree for each namespace, as the compiler wants no more in a file.
        var trees = Regex.Split(File.ReadAllText(a[0] + "/std.cs"), "^(?=namespace )", RegexOptions.Multiline).Select(t => CSharpSyntaxTree.ParseText(t, new CSharpParseOptions(LanguageVersion.Preview))).ToList();
        var mine = CSharpCompilation.Create("m", trees, refs, new CSharpCompilationOptions(OutputKind.DynamicallyLinkedLibrary));
        var lines = new SortedSet<string>(StringComparer.Ordinal);
        foreach (var t in trees.SelectMany(t => t.GetRoot().DescendantNodes()).Where(n => n is BaseTypeDeclarationSyntax or DelegateDeclarationSyntax)) {
            var says = (INamedTypeSymbol)mine.GetSemanticModel(t.SyntaxTree).GetDeclaredSymbol(t);
            string full = Full(says);
            if (c.GetTypeByMetadataName(full) is not { } real) { if (!full.StartsWith("System.BuiltIn")) Console.WriteLine("no type  " + full); continue; }
            if (real.TypeKind != TypeKind.Delegate) lines.Add($"{full.Replace('+', '.')}|{string.Join(' ', Besides(says, real).Order(StringComparer.Ordinal))}");
            Check(says, real);
        }
        File.WriteAllLines(a[0] + "/std_members.txt", lines);
        // What a type is based on has to be written there too, and to be seen from it.
        foreach (var d in mine.GetDiagnostics().Where(d => d.Id is "CS0246" or "CS0234" or "CS0305")) Console.WriteLine($"not seen {d.GetMessage()}");
        foreach (var b in trees.SelectMany(t => t.GetRoot().DescendantNodes()).OfType<BaseTypeSyntax>())
            if (mine.GetSemanticModel(b.SyntaxTree).GetTypeInfo(b.Type).Type is { TypeKind: not TypeKind.Error } t && !SymbolEqualityComparer.Default.Equals(t.ContainingAssembly, mine.Assembly) && t.SpecialType == SpecialType.None) Console.WriteLine($"not there {t}");
    }

    static string Full(INamedTypeSymbol t) => t.ContainingType != null ? $"{Full(t.ContainingType)}+{t.MetadataName}" : t.ContainingNamespace.IsGlobalNamespace ? t.MetadataName : $"{t.ContainingNamespace.ToDisplayString()}.{t.MetadataName}";

    static bool Seen(ISymbol m) => m.DeclaredAccessibility is Accessibility.Public or Accessibility.Protected or Accessibility.ProtectedOrInternal;

    static IEnumerable<ISymbol> All(INamedTypeSymbol t) {
        var up = new List<INamedTypeSymbol>();
        for (var b = t; b != null; b = b.BaseType) up.Add(b);
        if (t.TypeKind == TypeKind.Interface) up.AddRange(t.AllInterfaces);
        return up.SelectMany(b => b.GetMembers()).Where(Seen).Where(m => m is not IMethodSymbol { MethodKind: not (MethodKind.Ordinary or MethodKind.Destructor) } and not IPropertySymbol { IsIndexer: true });
    }

    /// The names of what it has that is not said, or not in all its ways.
    static HashSet<string> Besides(INamedTypeSymbol says, INamedTypeSymbol real) {
        var said = All(says).Select(Shape).ToHashSet();
        var kinds = says.AllInterfaces.Concat(Bases(says)).Select(b => b.MetadataName).ToHashSet();
        return [.. All(real).Where(m => !said.Contains(Shape(m))).Select(m => m.Name), .. real.AllInterfaces.Concat(Bases(real)).Select(b => b.MetadataName).Where(b => !kinds.Contains(b))];
    }

    /// A member by its name and types.
    static string Shape(ISymbol m) {
        return m switch {
            IMethodSymbol f => $"{(f.MethodKind == MethodKind.Constructor ? "new" : f.Name)}`{f.TypeParameters.Length}({string.Join(", ", f.Parameters.Select(p => (p.RefKind == RefKind.None || p.RefKind.ToString().StartsWith("In") || p.RefKind.ToString().StartsWith("RefReadOnly") ? "" : p.RefKind + " ") + Type(p.Type)))}){(f.IsStatic ? " static" : "")} {(f.MethodKind == MethodKind.Constructor ? "" : Type(f.ReturnType))}",
            IPropertySymbol p => $"{p.Name}({string.Join(", ", p.Parameters.Select(q => Type(q.Type)))}){(p.IsStatic ? " static" : "")} {Type(p.Type)}",
            IFieldSymbol f => $"{f.Name}{(f.IsStatic ? " static" : "")} {Type(f.Type)}",
            _ => m.Name,
        };
        string Type(ITypeSymbol t) => t switch {
            ITypeParameterSymbol p => (p.TypeParameterKind == TypeParameterKind.Method ? "!!" : "!") + p.Ordinal,
            IArrayTypeSymbol x => Type(x.ElementType) + "[]",
            IPointerTypeSymbol x => Type(x.PointedAtType) + "*",
            INamedTypeSymbol { TypeArguments.Length: > 0 } n => $"{n.Name}<{string.Join(",", n.TypeArguments.Select(Type))}>",
            _ => t.SpecialType == SpecialType.System_Object || t.TypeKind == TypeKind.Dynamic ? "Object" : t.Name,
        };
    }

    /// What is said of a type that it does not have.
    static void Check(INamedTypeSymbol says, INamedTypeSymbol real) {
        // Whoever is based on it has to have these.
        var asked = real.GetMembers().Where(m => m.IsAbstract).Select(Shape).ToHashSet();
        foreach (var m in says.GetMembers().Where(m => m.IsAbstract && m is not (IMethodSymbol { AssociatedSymbol: not null } or INamedTypeSymbol) && Seen(m) && !asked.Contains(Shape(m)))) Console.WriteLine($"not asked {Full(says)} {Shape(m)}");
        if (says.IsAbstract) foreach (var m in real.GetMembers().Where(m => m.IsAbstract && m is not (IMethodSymbol { AssociatedSymbol: not null } or INamedTypeSymbol) && !says.GetMembers().Where(s => s.IsAbstract).Select(Shape).Contains(Shape(m)))) Console.WriteLine($"asked too {Full(says)} {Shape(m)}");
        var there = real.GetMembers().Concat(All(real)).Where(Seen).Select(Shape).ToHashSet();
        foreach (var m in says.GetMembers().Where(m => !m.IsImplicitlyDeclared && m is not (IMethodSymbol { AssociatedSymbol: not null } or INamedTypeSymbol) && Seen(m)))
            if (!there.Contains(Shape(m))) Console.WriteLine($"not so   {Full(says)} {Shape(m)}");
        foreach (var m in says.GetMembers().OfType<IMethodSymbol>().Where(m => m.Parameters.Any(p => p.IsParams)))
            if (!real.GetMembers(m.Name).OfType<IMethodSymbol>().Any(r => r.Parameters.Any(p => p.IsParams))) Console.WriteLine($"not many {Full(says)} {Shape(m)}");
        bool whole = says.GetAttributes().Any(x => x.AttributeClass.Name.StartsWith("Whole"));
        if (whole || says.TypeKind == TypeKind.Enum) {
            var have = says.GetMembers().Select(Shape).ToHashSet();
            foreach (var m in real.GetMembers().Where(m => Seen(m) && !m.IsImplicitlyDeclared && m is not (IMethodSymbol { MethodKind: not (MethodKind.Ordinary or MethodKind.Constructor) } or INamedTypeSymbol)))
                if (!have.Contains(Shape(m))) Console.WriteLine($"not whole {Full(says)} {Shape(m)}");
        }
        foreach (var b in real.AllInterfaces.Concat(real.BaseType is { } bt ? [bt] : [])) if (b.DeclaredAccessibility == Accessibility.Public && !says.AllInterfaces.Concat(Bases(says)).Any(x => x.Name == b.Name && x.Arity == b.Arity)) Console.WriteLine($"no base  {Full(says)} {b.ToDisplayString()}");
    }

    static IEnumerable<INamedTypeSymbol> Bases(INamedTypeSymbol t) { for (var b = t.BaseType; b != null; b = b.BaseType) yield return b; }
}
