using System.Text;
using Microsoft.CodeAnalysis;
using Microsoft.CodeAnalysis.CSharp;

/// The names of the types and extension methods .NET itself has, by namespace, for `std_cs.txt`.
static class Names {
    public static void Run(string[] a) {
        var c = CSharpCompilation.Create("n", [], Solution.Framework("Microsoft.NETCore.App.Ref").Concat(Solution.Framework("Microsoft.AspNetCore.App.Ref")).Select(p => MetadataReference.CreateFromFile(p)));
        var o = new StringBuilder();
        void Walk(INamespaceSymbol n) {
            var types = n.GetTypeMembers().Where(t => t.DeclaredAccessibility == Accessibility.Public).ToList();
            var added = types.SelectMany(t => t.GetMembers()).OfType<IMethodSymbol>().Where(m => m.IsExtensionMethod && m.DeclaredAccessibility == Accessibility.Public).Select(m => m.Name);
            if (types.Count > 0 && !n.IsGlobalNamespace) o.Append(n.ToDisplayString()).Append('|').AppendJoin(' ', types.Select(t => t.MetadataName).Distinct().Order(StringComparer.Ordinal)).Append('|').AppendJoin(' ', added.Distinct().Order(StringComparer.Ordinal)).Append('\n');
            foreach (var m in n.GetNamespaceMembers().OrderBy(m => m.Name, StringComparer.Ordinal)) Walk(m);
        }
        Walk(c.GlobalNamespace);
        File.WriteAllText(a[0], o.ToString());
    }
}
