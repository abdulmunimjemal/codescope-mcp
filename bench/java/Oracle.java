// Ground truth for Java: which declaration every name means, by the Java compiler.
//
//   java Oracle.java ROOT OUT.json [CLASSPATH]
//
// Only declarations of the project that other code can name count: types, methods,
// constructors and fields. What the compiler cannot type is listed as such.
import com.sun.source.tree.*;
import com.sun.source.util.*;
import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.stream.*;
import javax.lang.model.element.*;
import javax.lang.model.type.TypeKind;
import javax.tools.*;

public class Oracle {
    static Trees trees;
    static JavacTask task;
    static Path root;
    static List<String> sites = new ArrayList<>(), untyped = new ArrayList<>(), local = new ArrayList<>();
    static Map<String, Set<String>> found = new LinkedHashMap<>();
    static Map<String, String> head = new HashMap<>();
    static Map<CompilationUnitTree, int[]> bytes = new HashMap<>();
    static Map<CompilationUnitTree, String> text = new HashMap<>();

    public static void main(String[] a) throws Exception {
        root = Path.of(a[0]).toRealPath();
        JavaCompiler c = ToolProvider.getSystemJavaCompiler();
        List<Path> files;
        String only = System.getenv("ONLY");
        try (Stream<Path> s = Files.walk(root)) {
            files = s.filter(p -> p.toString().endsWith(".java") && !p.endsWith("module-info.java") && !p.endsWith("package-info.java"))
                .filter(p -> !root.relativize(p).toString().matches("(^|.*/)(target|build|out|\\.git)/.*"))
                .filter(p -> only == null || root.relativize(p).toString().matches(only)).toList();
        }
        var diags = new DiagnosticCollector<JavaFileObject>();
        var fm = c.getStandardFileManager(diags, null, StandardCharsets.UTF_8);
        var opts = new ArrayList<>(List.of("-proc:none", "-Xmaxerrs", "100000", "-nowarn"));
        if (a.length > 2) opts.addAll(List.of("-classpath", a[2]));
        task = (JavacTask) c.getTask(new StringWriter(), fm, diags, opts, null, fm.getJavaFileObjectsFromPaths(files));
        trees = Trees.instance(task);
        List<CompilationUnitTree> units = new ArrayList<>();
        task.parse().forEach(units::add);
        try { task.analyze(); } catch (Throwable t) { System.err.println("analyze: " + t); }
        for (var u : units) new Scan(u).scan(u, null);
        for (var e : found.entrySet()) sites.add(head.get(e.getKey()) + ",\"to\":[" + e.getValue().stream().map(Oracle::q).collect(Collectors.joining(",")) + "]}");
        try (var w = new PrintWriter(a[1], StandardCharsets.UTF_8)) {
            w.print("{\"sites\":[" + String.join(",", sites) + "],\"keys\":[],\"untyped\":[" + String.join(",", untyped) + "],\"local\":[" + String.join(",", local) + "]}");
        }
        long errs = diags.getDiagnostics().stream().filter(d -> d.getKind() == Diagnostic.Kind.ERROR).count();
        System.out.println(root + " files " + files.size() + " sites " + sites.size() + " untyped " + untyped.size() + " errors " + errs);
        diags.getDiagnostics().stream().filter(d -> d.getKind() == Diagnostic.Kind.ERROR).map(d -> d.getMessage(Locale.ROOT).lines().findFirst().orElse("")).collect(Collectors.groupingBy(x -> x, Collectors.counting()))
            .entrySet().stream().sorted((x, y) -> Long.compare(y.getValue(), x.getValue())).limit(6).forEach(e -> System.out.println("  " + e.getValue() + " " + e.getKey()));
    }

    static String q(String s) { return "\"" + s.replace("\\", "\\\\").replace("\"", "\\\"") + "\""; }

    static String text(CompilationUnitTree u) {
        return text.computeIfAbsent(u, x -> { try { return x.getSourceFile().getCharContent(true).toString(); } catch (IOException e) { return ""; } });
    }

    static int at(CompilationUnitTree u, long pos) {
        int[] b = bytes.computeIfAbsent(u, x -> {
            String t = text(x);
            int[] o = new int[t.length() + 1];
            for (int i = 0, n = 0; i < t.length(); i++) {
                o[i] = n;
                char ch = t.charAt(i);
                n += ch < 0x80 ? 1 : ch < 0x800 ? 2 : Character.isSurrogate(ch) ? 2 : 3;
                o[i + 1] = n;
            }
            return o;
        });
        return b[(int) pos];
    }

    static String rel(CompilationUnitTree u) {
        return root.relativize(Path.of(u.getSourceFile().toUri())).toString().replace('\\', '/');
    }

    /** `path:line` of the name of a declaration in the project. */
    static String where(Element e) {
        TreePath p = trees.getPath(e);
        // What reads a part of a record, where that is not written.
        if (p == null && e.getKind() == ElementKind.METHOD && e.getEnclosingElement().getKind() == ElementKind.RECORD)
            for (Element f : e.getEnclosingElement().getEnclosedElements())
                if (f.getKind() == ElementKind.FIELD && f.getSimpleName().equals(e.getSimpleName())) p = trees.getPath(f);
        if (p == null) return null;
        Tree t = p.getLeaf();
        var u = p.getCompilationUnit();
        long s = trees.getSourcePositions().getStartPosition(u, t), end = trees.getSourcePositions().getEndPosition(u, t);
        String name = e.getKind() == ElementKind.CONSTRUCTOR ? e.getEnclosingElement().getSimpleName().toString() : e.getSimpleName().toString();
        long pos = ((com.sun.tools.javac.tree.JCTree) t).pos;
        if (t instanceof ClassTree) {
            var m = java.util.regex.Pattern.compile("(class|interface|enum|record)\\s+(" + java.util.regex.Pattern.quote(name) + ")\\b").matcher(text(u));
            if (name.isEmpty() || !m.find((int) Math.max(0, s)) || m.start() > end) return null;
            pos = m.start(2);
        }
        // Of a constant, where what is noted on it starts.
        if (e.getKind() == ElementKind.ENUM_CONSTANT && t instanceof VariableTree v) {
            long after = Math.max(pos, trees.getSourcePositions().getEndPosition(u, v.getModifiers()));
            var m = java.util.regex.Pattern.compile("\\b" + java.util.regex.Pattern.quote(name) + "\\b").matcher(text(u));
            if (after >= 0 && m.find((int) after)) pos = m.start();
        }
        if (pos < 0) return null;
        return rel(u) + ":" + u.getLineMap().getLineNumber(pos);
    }

    static class Scan extends TreePathScanner<Void, Void> {
        final CompilationUnitTree u;
        final Set<Tree> calls = Collections.newSetFromMap(new IdentityHashMap<>());
        final Set<Tree> news = Collections.newSetFromMap(new IdentityHashMap<>());

        Scan(CompilationUnitTree u) { this.u = u; }

        String head(long pos, String name, String kind) {
            return "{\"file\":" + q(rel(u)) + ",\"pos\":" + at(u, pos) + ",\"line\":" + u.getLineMap().getLineNumber(pos) + ",\"col\":" + u.getLineMap().getColumnNumber(pos) + ",\"name\":" + q(name) + ",\"kind\":" + q(kind);
        }

        void put(long pos, String name, String kind, Element e) {
            if (pos < 0 || name.isEmpty() || name.equals("<error>")) return;
            // What the compiler adds by itself, as `super()`, is not in the source.
            if (!text(u).startsWith(name, (int) pos)) return;
            String h = head(pos, name, kind);
            if (e == null || e.asType() != null && e.asType().getKind() == TypeKind.ERROR) { untyped.add(h + "}"); return; }
            switch (e.getKind()) {
                case PACKAGE, MODULE -> { return; }
                case LOCAL_VARIABLE, PARAMETER, EXCEPTION_PARAMETER, RESOURCE_VARIABLE, BINDING_VARIABLE, TYPE_PARAMETER -> { local.add(h + "}"); return; }
                default -> {}
            }
            var flags = ((com.sun.tools.javac.code.Symbol) e).flags();
            if (e.getKind() == ElementKind.CONSTRUCTOR && (flags & com.sun.tools.javac.code.Flags.GENERATEDCONSTR) != 0) return;
            String to = where(e);
            if (to == null) return;
            String k = rel(u) + ":" + at(u, pos);
            head.merge(k, h, (x, y) -> x.contains("\"new\"") ? x : y);
            found.computeIfAbsent(k, x -> new LinkedHashSet<>()).add(to);
        }

        @Override public Void visitImport(ImportTree t, Void v) {
            String s = t.getQualifiedIdentifier().toString();
            long end = trees.getSourcePositions().getEndPosition(u, t.getQualifiedIdentifier());
            String last = s.substring(s.lastIndexOf('.') + 1);
            if (!last.equals("*")) {
                Element e = t.isStatic() ? null : task.getElements().getTypeElement(s);
                put(end - last.length(), last, "import", e);
            }
            return null;
        }

        @Override public Void visitPackage(PackageTree t, Void v) { return null; }

        @Override public Void visitMethodInvocation(MethodInvocationTree t, Void v) {
            calls.add(t.getMethodSelect());
            return super.visitMethodInvocation(t, v);
        }

        @Override public Void visitNewClass(NewClassTree t, Void v) {
            Tree id = t.getIdentifier();
            while (id instanceof ParameterizedTypeTree p) id = p.getType();
            while (id instanceof AnnotatedTypeTree p) id = p.getUnderlyingType();
            news.add(id);
            String name = id instanceof MemberSelectTree m ? m.getIdentifier().toString() : id.toString();
            Element e = trees.getElement(getCurrentPath());
            long end = trees.getSourcePositions().getEndPosition(u, id);
            // `new Foo() {..}` makes a class of its own, whose constructor passes on to that of `Foo`.
            var up = getCurrentPath().getParentPath().getLeaf();
            // A constant with arguments is made by its constructor.
            if (up instanceof VariableTree c && trees.getElement(getCurrentPath().getParentPath()) instanceof Element k && k.getKind() == ElementKind.ENUM_CONSTANT) {
                String s = where(k);
                var m = java.util.regex.Pattern.compile("\\b" + java.util.regex.Pattern.quote(c.getName().toString()) + "\\b").matcher(text(u));
                long after = Math.max(((com.sun.tools.javac.tree.JCTree) up).pos, trees.getSourcePositions().getEndPosition(u, c.getModifiers()));
                if (!t.getArguments().isEmpty() && after >= 0 && m.find((int) after)) put(m.start(), c.getName().toString(), "new", t.getClassBody() == null ? e : passed(t));
            } else if (end < 0) {} else if (e != null && t.getClassBody() == null) put(end - name.length(), name, "new", e);
            else if (e != null) put(end - name.length(), name, "new", passed(t));
            return super.visitNewClass(t, v);
        }

        /** The constructor that one of an anonymous class passes on to. */
        Element passed(NewClassTree t) {
            for (Tree m : t.getClassBody().getMembers())
                if (m instanceof MethodTree c && c.getReturnType() == null && c.getBody() != null && !c.getBody().getStatements().isEmpty()
                    && c.getBody().getStatements().get(0) instanceof ExpressionStatementTree x && x.getExpression() instanceof MethodInvocationTree i)
                    return com.sun.tools.javac.tree.TreeInfo.symbol((com.sun.tools.javac.tree.JCTree) i.getMethodSelect());
            return null;
        }

        @Override public Void visitIdentifier(IdentifierTree t, Void v) {
            String n = t.getName().toString();
            Element e = trees.getElement(getCurrentPath());
            long s = trees.getSourcePositions().getStartPosition(u, t);
            if (n.equals("this") || n.equals("super")) { if (calls.contains(t)) put(s, n, "call", e); return null; }
            put(s, n, kind(t, e), e);
            return null;
        }

        String kind(Tree t, Element e) {
            return calls.contains(t) ? "call" : news.contains(t) ? "new" : e instanceof TypeElement ? "type" : "use";
        }

        @Override public Void visitMemberSelect(MemberSelectTree t, Void v) {
            String n = t.getIdentifier().toString();
            Element e = trees.getElement(getCurrentPath());
            long end = trees.getSourcePositions().getEndPosition(u, t);
            if (!n.equals("class") && !n.equals("this") && !n.equals("super")) put(end - n.length(), n, kind(t, e), e);
            return super.visitMemberSelect(t, v);
        }

        @Override public Void visitMemberReference(MemberReferenceTree t, Void v) {
            String n = t.getName().toString();
            Element e = trees.getElement(getCurrentPath());
            if (!n.equals("<init>")) put(trees.getSourcePositions().getEndPosition(u, t) - n.length(), n, "use", e);
            return super.visitMemberReference(t, v);
        }
    }
}
