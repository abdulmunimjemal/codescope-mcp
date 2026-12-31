// How good is `codescope check` at finding what an edit breaks in Java?
// Makes one deliberate breaking edit at a time in a scratch copy of a project and
// compares the reported lines with the new errors the Java compiler finds.
//
//   java Mutate GIT_PROJECT CODESCOPE COUNT SEED [CLASSPATH]
import com.sun.source.tree.*;
import com.sun.source.util.*;
import com.sun.tools.javac.tree.JCTree;
import java.io.*;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.regex.*;
import java.util.stream.*;
import javax.lang.model.element.Modifier;
import javax.tools.*;

public class Mutate {
    record Edit(String kind, String name, String file, int from, int to, String by) {
        String after() { String t = text.get(file); return t.substring(0, from) + by + t.substring(to); }
        int line() { return lines(text.get(file).substring(0, from)) + 1; }
        int added() { return lines(by) - lines(text.get(file).substring(from, to)); }
    }
    record Err(String code, String message) {}
    interface Put { void at(String kind, String name, int from, int to, String by); }

    // Edits to what calls pass, of the project's functions and of a library's, only when asked for: -Dkinds=".* argument"
    static final String KINDS = System.getProperty("kinds", "(?!.* argument).*");
    static Path root;
    static String cp = "";
    static final Map<String, String> text = new TreeMap<>();
    static final JavaCompiler javac = ToolProvider.getSystemJavaCompiler();
    // Errors that say "this name, member, argument or required member is wrong".
    static final Set<String> OURS = Set.of("cant.resolve", "cant.resolve.args", "cant.resolve.args.params", "cant.resolve.location", "cant.resolve.location.args",
        "cant.resolve.location.args.params", "cant.apply.symbol", "cant.apply.symbols", "cant.apply.diamond.1", "does.not.override.abstract", "doesnt.exist",
        "method.does.not.override.superclass", "static.methods.cannot.be.annotated.with.override", "report.access", "not.def.public.cant.access", "invalid.mref",
        "anonymous.diamond.method.does.not.override.superclass");

    static class Src extends SimpleJavaFileObject {
        final String text;
        Src(String path, String text) { super(URI.create("mem:///" + path.replace(" ", "%20")), Kind.SOURCE); this.text = text; }
        @Override public CharSequence getCharContent(boolean b) { return text; }
    }

    static JavacTask task(String file, String changed, DiagnosticCollector<JavaFileObject> diags) {
        var opts = List.of("-proc:none", "-Xmaxerrs", "100000", "-nowarn", "-XDshould-stop.ifError=FLOW", "-classpath", cp);
        List<Src> all = text.entrySet().stream().map(e -> new Src(e.getKey(), e.getKey().equals(file) ? changed : e.getValue())).toList();
        return (JavacTask) javac.getTask(new StringWriter(), null, diags, opts, null, all);
    }

    /** What the compiler objects to, by `path:line`. */
    static Map<String, List<Err>> errors(String file, String changed) {
        var diags = new DiagnosticCollector<JavaFileObject>();
        try { task(file, changed, diags).analyze(); } catch (Throwable t) { return null; }
        Map<String, List<Err>> out = new HashMap<>();
        for (var d : diags.getDiagnostics()) {
            if (d.getKind() != Diagnostic.Kind.ERROR || d.getSource() == null) continue;
            String p = d.getSource().toUri().getPath().substring(1);
            out.computeIfAbsent(p + ":" + d.getLineNumber(), k -> new ArrayList<>()).add(new Err(d.getCode().replace("compiler.err.", ""), d.getMessage(Locale.ROOT)));
        }
        return out;
    }

    /** Of `lines` in this text: those in a statement or field where the compiler stopped at another error. */
    static Set<Integer> hidden(String path, String text, Set<Integer> lines, Set<Integer> errors) throws IOException {
        var opts = List.of("-proc:none", "-nowarn");
        var t = (JavacTask) javac.getTask(new StringWriter(), null, new DiagnosticCollector<>(), opts, null, List.of(new Src(path, text)));
        var pos = Trees.instance(t).getSourcePositions();
        Set<Integer> out = new HashSet<>();
        for (var u : t.parse()) new TreeScanner<Void, Void>() {
            @Override public Void scan(Tree n, Void v) {
                if (n instanceof ExpressionStatementTree || n instanceof ReturnTree || n instanceof VariableTree || n instanceof ThrowTree) {
                    long from = u.getLineMap().getLineNumber(pos.getStartPosition(u, n)), to = u.getLineMap().getLineNumber(Math.max(0, pos.getEndPosition(u, n)));
                    if (errors.stream().anyMatch(e -> e >= from && e <= to)) lines.stream().filter(l -> l >= from && l <= to).forEach(out::add);
                }
                return super.scan(n, v);
            }
        }.scan(u, null);
        return out;
    }

    static int lines(String s) { return (int) s.chars().filter(c -> c == '\n').count(); }

    static String brief(Err e) { return e.message.lines().limit(4).map(String::strip).collect(Collectors.joining(" / ")); }

    public static void main(String[] a) throws Exception {
        root = Path.of(a[0]).toRealPath();
        String bin = a[1];
        int count = Integer.parseInt(a[2]);
        var rnd = new Random(Long.parseLong(a[3]) * 7919);
        if (a.length > 4) cp = a[4];
        try (Stream<Path> s = Files.walk(root)) {
            for (Path p : s.filter(p -> p.toString().endsWith(".java") && !p.endsWith("module-info.java") && !p.endsWith("package-info.java")).toList())
                if (!root.relativize(p).toString().matches("(^|.*/)(target|build|out|\\.git)/.*")) text.put(root.relativize(p).toString(), Files.readString(p));
        }
        var base = errors(null, null);
        Map<String, List<Edit>> kinds = new TreeMap<>();
        var t0 = task(null, null, new DiagnosticCollector<>());
        var pos = Trees.instance(t0).getSourcePositions();
        for (var u : t0.parse()) {
            String f = u.getSourceFile().toUri().getPath().substring(1);
            if (f.matches("(^|.*/)(tests?|testFixtures|jmh|examples?|bench\\w*|\\w+Test|site)/.*")) continue;
            edits(u, f, pos, kinds);
        }
        List<Edit> picked = new ArrayList<>();
        var names = new ArrayList<>(kinds.keySet());
        for (int i = 0; i < count && !names.isEmpty(); i++) {
            var pool = kinds.get(names.get(i % names.size()));
            picked.add(pool.get(rnd.nextInt(pool.size())));
        }
        // The compiler is asked about several edits at once, codescope about one after the other.
        var pool = Executors.newFixedThreadPool(Integer.getInteger("threads", 3));
        List<Future<Map<String, List<Err>>>> truth = picked.stream().map(e -> pool.submit(() -> errors(e.file, e.after()))).toList();
        Map<String, int[]> score = new TreeMap<>();
        List<String> detail = new ArrayList<>();
        double ms = 0;
        for (int i = 0; i < picked.size(); i++) {
            Edit e = picked.get(i);
            var now = truth.get(i).get();
            if (now == null) continue;
            Map<String, Err> all = new TreeMap<>();
            for (var x : now.entrySet()) {
                int c = x.getKey().lastIndexOf(':');
                String f = x.getKey().substring(0, c);
                int l = Integer.parseInt(x.getKey().substring(c + 1));
                String was = f.equals(e.file) && l > e.line() ? f + ":" + (l - e.added()) : x.getKey();
                Set<String> before = base.getOrDefault(was, List.of()).stream().map(Err::message).collect(Collectors.toSet());
                var fresh = x.getValue().stream().filter(m -> !before.contains(m.message)).toList();
                if (!fresh.isEmpty()) all.put(x.getKey(), fresh.stream().filter(m -> OURS.contains(m.code)).findFirst().orElse(fresh.get(0)));
            }
            Set<String> want = new TreeSet<>();
            all.forEach((k, v) -> { if (OURS.contains(v.code)) want.add(k); });
            Path at = root.resolve(e.file);
            Files.writeString(at, e.after());
            long n0 = System.nanoTime();
            var p = new ProcessBuilder(bin, "check", "--json", "--root", root.toString()).redirectError(ProcessBuilder.Redirect.DISCARD).start();
            String json = new String(p.getInputStream().readAllBytes(), StandardCharsets.UTF_8);
            p.waitFor();
            ms += (System.nanoTime() - n0) / 1e6;
            Files.writeString(at, text.get(e.file));
            Set<String> got = new TreeSet<>(), soft = new TreeSet<>();
            Map<String, String> how = new HashMap<>();
            places(json, "problems", got, how);
            places(json, "syntax_errors", got, how);
            soft.addAll(got);
            places(json, "unsure", soft, how);
            // The compiler gives up on a file it cannot read whole, and on the rest of a statement.
            Map<String, Set<Integer>> alone = new HashMap<>();
            for (String k : got) if (!all.containsKey(k)) alone.computeIfAbsent(k.substring(0, k.lastIndexOf(':')), x -> new TreeSet<>()).add(Integer.parseInt(k.substring(k.lastIndexOf(':') + 1)));
            Set<String> unjudged = new HashSet<>();
            for (var x : alone.entrySet()) {
                String f = x.getKey() + ":";
                if (base.keySet().stream().anyMatch(b -> b.startsWith(f))) { x.getValue().forEach(l -> unjudged.add(f + l)); continue; }
                String src = x.getKey().equals(e.file) ? e.after() : text.get(x.getKey());
                if (src == null) continue;
                var errs = all.keySet().stream().filter(k -> k.startsWith(f)).map(k -> Integer.parseInt(k.substring(f.length()))).collect(Collectors.toSet());
                hidden(x.getKey(), src, x.getValue(), errs).forEach(l -> unjudged.add(f + l));
            }
            got.removeAll(unjudged);
            // edits, broke, noticed, want, hit, told, said, right, quiet, cried
            int[] s = score.computeIfAbsent(e.kind, k -> new int[10]);
            s[0]++;
            var hits = want.stream().filter(got::contains).toList();
            s[3] += want.size(); s[4] += hits.size(); s[5] += (int) want.stream().filter(soft::contains).count();
            s[6] += got.size(); s[7] += (int) got.stream().filter(all::containsKey).count();
            if (!want.isEmpty()) { s[1]++; if (!hits.isEmpty()) s[2]++; } else if (all.isEmpty()) { s[8]++; if (!got.isEmpty()) s[9]++; }
            String what = e.kind + " " + e.file + ":" + e.line() + " " + e.name + ": ";
            if (!want.isEmpty() && hits.isEmpty()) { String k = want.iterator().next(); detail.add("UNNOTICED " + what + k + " " + brief(all.get(k))); }
            for (String k : want) if (!soft.contains(k)) detail.add("MISS  " + what + k + " " + brief(all.get(k)));
            for (String k : got) if (!all.containsKey(k)) detail.add("FALSE " + what + k + " " + how.get(k));
        }
        pool.shutdownNow();
        System.out.printf("%s  %d edits, %.0f ms per check%n", root.getFileName(), picked.size(), ms / Math.max(1, picked.size()));
        int[] sum = new int[10];
        for (var e : score.entrySet()) { line(e.getKey(), e.getValue()); for (int i = 0; i < 10; i++) sum[i] += e.getValue()[i]; }
        line("ALL", sum);
        String[] keys = {"edits", "broke", "noticed", "want", "hit", "told", "said", "right", "quiet", "cried"};
        System.out.println("JSON {" + IntStream.range(0, 10).mapToObj(i -> "\"" + keys[i] + "\":" + sum[i]).collect(Collectors.joining(",")) + "}");
        detail.forEach(System.out::println);
        System.exit(0);
    }

    static String pc(int a, int b) { return b == 0 ? "    -" : String.format("%5.1f", 100.0 * a / b); }

    static void line(String k, int[] v) {
        System.out.printf("%-20s edits %4d  noticed %s of %d  lines %5d found %s (+unsure %s)  reported %5d right %s  harmless edits %d, false alarms %d%n",
            k, v[0], pc(v[2], v[1]), v[1], v[3], pc(v[4], v[3]), pc(v[5], v[3]), v[6], pc(v[7], v[6]), v[8], v[9]);
    }

    /** `path:line` of each entry of a list in the answer. */
    static void places(String json, String key, Set<String> out, Map<String, String> how) {
        int at = json.indexOf("\"" + key + "\"");
        if (at < 0) return;
        int from = json.indexOf('[', at), depth = 0, i = from;
        boolean in = false;
        for (; i < json.length(); i++) {
            char c = json.charAt(i);
            if (in) { if (c == '\\') i++; else if (c == '"') in = false; continue; }
            if (c == '"') in = true;
            else if (c == '[' || c == '{') depth++;
            else if ((c == ']' || c == '}') && --depth == 0) break;
        }
        for (String o : json.substring(from, i).split("(?<=\\})\\s*,\\s*(?=\\{)")) {
            Matcher f = Pattern.compile("\"file\"\\s*:\\s*\"([^\"]+)\"").matcher(o), l = Pattern.compile("\"line\"\\s*:\\s*(\\d+)").matcher(o), p = Pattern.compile("\"problem\"\\s*:\\s*\"([^\"]+)\"").matcher(o);
            String kind = p.find() ? p.group(1) : key;
            if (f.find() && l.find() && !kind.equals("follows")) { out.add(f.group(1) + ":" + l.group(1)); how.put(f.group(1) + ":" + l.group(1), kind); }
        }
    }

    static void edits(CompilationUnitTree u, String f, SourcePositions pos, Map<String, List<Edit>> kinds) {
        String t = text.get(f);
        Put put = (kind, name, from, to, by) -> {
            if (from < 0 || to < from || !kind.matches(KINDS)) return;
            kinds.computeIfAbsent(kind, k -> new ArrayList<>()).add(new Edit(kind, name, f, from, to, by));
        };
        for (var i : u.getImports()) {
            String s = i.getQualifiedIdentifier().toString();
            if (!s.endsWith("*")) put.at("dropped import", s, (int) pos.getStartPosition(u, i), (int) pos.getEndPosition(u, i), "");
        }
        new TreeScanner<Void, ClassTree>() {
            int start(Tree x) { return (int) pos.getStartPosition(u, x); }
            int end(Tree x) { return (int) pos.getEndPosition(u, x); }
            void modifiers(ModifiersTree m, String name) {
                if (start(m) < 0) return;
                Matcher p = Pattern.compile("\\b(public|protected)\\b").matcher(t.substring(start(m), Math.max(start(m), end(m))));
                if (p.find()) put.at("made private", name, start(m) + p.start(), start(m) + p.end(), "private");
            }
            @Override public Void visitClass(ClassTree c, ClassTree up) {
                String n = c.getSimpleName().toString();
                if (!n.isEmpty()) {
                    Matcher m = Pattern.compile("(class|interface|enum|record)\\s+(" + Pattern.quote(n) + ")\\b").matcher(t);
                    if (m.find(start(c))) {
                        // The constructors go by its name too.
                        String body = t.substring(m.start(2), end(c)).replaceAll("(?<=[;{}]\\s{0,40}(public |protected |private )?)" + Pattern.quote(n) + "(?=\\s*\\([^)]*\\)\\s*(throws [\\w., ]+)?\\{)", Matcher.quoteReplacement(n + "Renamed"));
                        put.at("rename", n, m.start(2), end(c), n + "Renamed" + body.substring(n.length()));
                    }
                    boolean face = c.getKind() == Tree.Kind.INTERFACE;
                    if (face || c.getModifiers().getFlags().contains(Modifier.ABSTRACT))
                        put.at("new required member", n, end(c) - 1, end(c) - 1, face ? "\n  String addedMember();\n" : "\n  abstract String addedMember();\n");
                }
                return super.visitClass(c, c);
            }
            @Override public Void visitMethod(MethodTree m, ClassTree up) {
                String n = m.getName().toString();
                int at = ((JCTree) m).pos;
                boolean made = n.equals("<init>");
                if (start(m) >= 0 && t.startsWith(made ? up.getSimpleName().toString() : n, at)) {
                    if (!made) put.at("rename", n, at, at + n.length(), n + "Renamed");
                    put.at("delete member", n, start(m), end(m), "");
                    var ps = m.getParameters();
                    if (!ps.isEmpty() && end(ps.get(ps.size() - 1)) < 0) return super.visitMethod(m, up);
                    boolean rest = !ps.isEmpty() && t.substring(start(ps.get(ps.size() - 1)), end(ps.get(ps.size() - 1))).contains("...");
                    if (!rest) {
                        int p = ps.isEmpty() ? t.indexOf('(', at) + 1 : end(ps.get(ps.size() - 1));
                        put.at("new parameter", n, p, p, ps.isEmpty() ? "String added" : ", String added");
                    }
                    if (!made) modifiers(m.getModifiers(), n);
                }
                return super.visitMethod(m, up);
            }
            @Override public Void visitVariable(VariableTree v, ClassTree up) {
                String n = v.getName().toString();
                int at = ((JCTree) v).pos;
                if (up != null && up.getMembers().contains(v) && t.startsWith(n, at) && up.getKind() != Tree.Kind.ENUM) {
                    put.at("rename", n, at, at + n.length(), n + "Renamed");
                    if (up.getKind() != Tree.Kind.RECORD) put.at("delete member", n, start(v), end(v), "");
                    modifiers(v.getModifiers(), n);
                }
                return super.visitVariable(v, up);
            }
            void args(String n, List<? extends ExpressionTree> as, int close) {
                if (close < 0 || !t.startsWith(")", close)) return;
                put.at("added argument", n, close, close, as.isEmpty() ? "null" : ", null");
                if (as.isEmpty()) return;
                var last = as.get(as.size() - 1);
                put.at("dropped argument", n, as.size() == 1 ? start(last) : end(as.get(as.size() - 2)), end(last), "");
                put.at("other argument", n, start(last), end(last), "new StringBuilder()");
            }
            @Override public Void visitMethodInvocation(MethodInvocationTree c, ClassTree up) {
                String n = c.getMethodSelect().toString();
                args(n.substring(n.lastIndexOf('.') + 1), c.getArguments(), end(c) - 1);
                return super.visitMethodInvocation(c, up);
            }
            @Override public Void visitNewClass(NewClassTree c, ClassTree up) {
                if (c.getClassBody() == null) args(c.getIdentifier().toString(), c.getArguments(), end(c) - 1);
                return super.visitNewClass(c, up);
            }
            @Override public Void visitMemberSelect(MemberSelectTree s, ClassTree up) {
                String n = s.getIdentifier().toString();
                if (up != null && !n.equals("class") && !n.equals("this") && !n.equals("super")) put.at("invented member", n, end(s) - n.length(), end(s), n + "Invented");
                return super.visitMemberSelect(s, up);
            }
        }.scan(u, null);
    }
}
