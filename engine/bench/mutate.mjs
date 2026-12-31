// How good is `codescope check` at finding what an edit breaks?
// Makes one deliberate breaking edit at a time in a scratch copy of a project and
// compares the reported lines with the new errors the TypeScript compiler finds.
// With JS=1 the project's JavaScript is edited instead, and the compiler reads it with `checkJs`.
// usage: TS_FROM=<package.json near typescript> node mutate.mjs <git project> <codescope> [count] [seed]
import { createRequire } from "node:module";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
const ts = createRequire(process.env.TS_FROM ?? import.meta.url)("typescript");
const [root0, bin, count = "40", seed = "1"] = process.argv.slice(2);
const root = fs.realpathSync(root0);
let s = Number(seed) * 2654435761 >>> 0;
const rnd = (n) => ((s = (Math.imul(s, 1664525) + 1013904223) >>> 0) / 2 ** 32 * n) | 0;
const git = (...a) => execFileSync("git", ["-C", root, ...a], { encoding: "utf8", maxBuffer: 1 << 28 });
const js = !!process.env.JS;
const files = git("ls-files", ...(js ? ["*.js", "*.jsx", "*.mjs", "*.cjs"] : ["*.ts", "*.tsx", "*.mts"])).split("\n").filter((f) => f && !f.endsWith(".d.ts") && !/(^|\/)(node_modules|dist)\//.test(f));
const cfgPath = path.join(root, "tsconfig.json");
const cfg = fs.existsSync(cfgPath) ? ts.parseJsonConfigFileContent(ts.readConfigFile(cfgPath, ts.sys.readFile).config, ts.sys, root) : { options: {} };
const options = { ...cfg.options, noEmit: true, strict: true, skipLibCheck: true, allowJs: false, checkJs: false, noUnusedLocals: false, noUnusedParameters: false, composite: false, incremental: false, allowImportingTsExtensions: true, jsx: cfg.options.jsx ?? ts.JsxEmit.Preserve, ...(js ? { allowJs: true, checkJs: true, strict: false, maxNodeModuleJsDepth: 0 } : {}), lib: undefined, target: ts.ScriptTarget.ESNext, module: ts.ModuleKind.ESNext, moduleResolution: ts.ModuleResolutionKind.Bundler, isolatedDeclarations: false };
// Packages of the same repository are read from their source, not from a build that is not there.
for (const f of git("ls-files", "package.json", "*/package.json").split("\n").filter(Boolean)) {
  const dir = path.join(root, path.dirname(f)), { name } = JSON.parse(fs.readFileSync(path.join(root, f), "utf8"));
  const main = name && ["src", "source"].flatMap((d) => ["index.ts", "index.tsx", "index.mts", "index/index.ts"].map((m) => [d, path.join(dir, d, m)])).find(([, m]) => fs.existsSync(m));
  if (main) options.paths = { [name]: [main[1]], [`${name}/*`]: [path.join(dir, main[0], "*"), path.join(dir, main[0], "*/index.ts")], ...options.paths };
}
const text = new Map(), version = new Map();
const abs = (f) => path.join(root, f);
for (const f of files) text.set(abs(f), fs.readFileSync(abs(f), "utf8")), version.set(abs(f), 0);
const host = {
  getScriptFileNames: () => [...text.keys()],
  getScriptVersion: (f) => String(version.get(f) ?? 0),
  getScriptSnapshot: (f) => { const t = text.get(f) ?? (fs.existsSync(f) ? fs.readFileSync(f, "utf8") : undefined); return t === undefined ? undefined : ts.ScriptSnapshot.fromString(t); },
  getCurrentDirectory: () => root, getCompilationSettings: () => options, getDefaultLibFileName: (o) => ts.getDefaultLibFilePath(o),
  fileExists: ts.sys.fileExists, readFile: ts.sys.readFile, readDirectory: ts.sys.readDirectory, directoryExists: ts.sys.directoryExists, getDirectories: ts.sys.getDirectories, realpath: ts.sys.realpath,
};
const svc = ts.createLanguageService(host);
// Errors that say "this name, member, module, argument count or required member is wrong".
const ours = new Set([2304, 2552, 2503, 2305, 2614, 2724, 2613, 2459, 2460, 2307, 2306, 2339, 2551, 2694, 2353, 2561, 2554, 2555, 2741, 2739, 2740, 2345, 2383]);
const flat = (m) => typeof m === "string" ? m : ts.flattenDiagnosticMessageText(m, " ");
const errors = () => {
  const program = svc.getProgram(), out = new Map();
  for (const f of text.keys()) for (const d of [...program.getSyntacticDiagnostics(program.getSourceFile(f)), ...program.getSemanticDiagnostics(program.getSourceFile(f))]) {
    // Has to be found only when it is about a missing member; right to report either way.
    const msg = flat(d.messageText);
    const code = d.code === 2345 && !/is missing (in|the following)/.test(msg) ? 0 : d.code;
    const line = d.file.getLineAndCharacterOfPosition(d.start).line + 1;
    const k = `${path.relative(root, f)}:${line}`;
    if (!out.has(k)) out.set(k, []);
    out.get(k).push([code, msg]);
  }
  return out;
};
const base = errors();
if (process.env.DETAIL) {
  // An import the compiler cannot follow makes it accept anything, so it is no judge there.
  const lost = {};
  for (const v of base.values()) for (const [c, m] of v) if (c === 2307) { const k = /'([^']+)'/.exec(m)?.[1]; lost[k] = (lost[k] ?? 0) + 1; }
  console.log("NOT FOLLOWED " + JSON.stringify(lost));
}
// Nor is it one in a file with such an import.
const blind = new Set([...base].filter(([, v]) => v.some((e) => e[0] === 2307)).map(([k]) => k.replace(/:\d+$/, "")));
const src = files.filter((f) => !/(^|\/)(tests?|__tests__|examples?|docs|bench\w*|perf-testing)\/|\.test|\.spec|\.config\./.test(f));
const edits = [];
for (const f of src) {
  const sf = svc.getProgram().getSourceFile(abs(f)), t = sf.text;
  const put = (kind, name, at, end, by) => edits.push({ kind, name, f, at, end, by });
  const visit = (n) => {
    const id = n.name && ts.isIdentifier(n.name) ? n.name : undefined;
    const top = n.parent === sf || ts.isVariableDeclaration(n) && n.parent.parent.parent === sf;
    if (id && (top || ts.isClassElement(n) || ts.isTypeElement(n)) && !ts.isParameter(n)) {
      put("rename", id.text, id.getStart(), id.end, id.text + "Renamed");
      if (ts.isTypeElement(n) || ts.isClassElement(n)) {
        // In an object literal the comma goes too.
        const comma = ts.isObjectLiteralExpression(n.parent) && /^\s*,/.exec(t.slice(n.end));
        put("delete member", id.text, n.getStart(), n.end + (comma ? comma[0].length : 0), "");
      }
    }
    if (n.parent === sf && n.modifiers?.[0]?.kind === ts.SyntaxKind.ExportKeyword && n.modifiers[1]?.kind !== ts.SyntaxKind.DefaultKeyword)
      put("unexport", id?.text ?? n.declarationList?.declarations[0].name.getText() ?? "?", n.modifiers[0].getStart(), n.modifiers[0].end + 1, "");
    if ((ts.isFunctionDeclaration(n) || ts.isMethodDeclaration(n)) && n.body && !n.parameters.some((p) => p.questionToken || p.initializer || p.dotDotDotToken || p.name.getText() === "this")) {
      const at = n.parameters.length ? n.parameters.at(-1).end : t.indexOf("(", (n.typeParameters?.end ?? id?.end ?? n.getStart())) + 1;
      put("new parameter", id?.text ?? "?", at, at, `${n.parameters.length ? ", " : ""}added${js ? "" : ": string"}`);
    }
    // `exports.name = ...`, and `name` in `module.exports = { name }`
    if (js && ts.isBinaryExpression(n) && n.operatorToken.kind === ts.SyntaxKind.EqualsToken && /^(module\.)?exports(\.\w+)?$/.test(n.left.getText())) {
      if (ts.isPropertyAccessExpression(n.left) && n.left.name.text !== "exports") put("rename export", n.left.name.text, n.left.name.getStart(), n.left.name.end, n.left.name.text + "Renamed");
      else if (ts.isObjectLiteralExpression(n.right)) for (const p of n.right.properties)
        if (ts.isShorthandPropertyAssignment(p)) put("rename export", p.name.text, p.getStart(), p.end, `${p.name.text}Renamed: ${p.name.text}`);
        else if (ts.isPropertyAssignment(p) && ts.isIdentifier(p.name)) put("rename export", p.name.text, p.name.getStart(), p.name.end, p.name.text + "Renamed");
    }
    // `const { a, b } = require("./x")`
    if (js && ts.isBindingElement(n) && n.parent.elements.length > 1 && ts.isVariableDeclaration(n.parent.parent) && /^require\(/.test(n.parent.parent.initializer?.getText() ?? "")) {
      const i = n.parent.elements.indexOf(n), last = i === n.parent.elements.length - 1;
      put("dropped import", n.name.getText(), last ? n.parent.elements[i - 1].end : n.getStart(), last ? n.end : n.parent.elements[i + 1].getStart(), "");
    }
    if (ts.isInterfaceDeclaration(n)) put("new required member", n.name.text, n.end - 1, n.end - 1, "\n  addedMember: string\n");
    if (ts.isPropertyAccessExpression(n)) put("invented member", n.name.text, n.name.getStart(), n.name.end, n.name.text + "Invented");
    if (ts.isImportSpecifier(n) && n.parent.elements.length > 1) {
      const i = n.parent.elements.indexOf(n), last = i === n.parent.elements.length - 1;
      put("dropped import", n.name.text, last ? n.parent.elements[i - 1].end : n.getStart(), last ? n.end : n.parent.elements[i + 1].getStart(), "");
    }
    ts.forEachChild(n, visit);
  };
  ts.forEachChild(sf, visit);
}
const shares = (k, all) => {
  const [f, l] = k.split(/:(?=\d+$)/), sf = svc.getProgram().getSourceFile(abs(f)), at = sf.getLineStarts()[l - 1];
  if (at === undefined) return false;
  const pos = at + /^\s*/.exec(sf.text.slice(at))[0].length, line = (p) => sf.getLineAndCharacterOfPosition(p).line + 1;
  let best;
  const down = (n) => { if (n.pos <= pos && pos < n.end) { if (ts.isExpressionStatement(n) || ts.isVariableStatement(n) || ts.isReturnStatement(n) || ts.isIfStatement(n)) best = n; ts.forEachChild(n, down); } };
  down(sf);
  if (!best) return false;
  for (let i = line(best.getStart(sf)); i <= line(best.end); i++) if (all.has(`${f}:${i}`)) return true;
  return false;
};
const kinds = [...new Set(edits.map((e) => e.kind))].map((k) => edits.filter((e) => e.kind === k));
const score = {}, detail = [];
let ms = 0;
for (let i = 0; i < Number(count); i++) {
  const pool = kinds[i % kinds.length], e = pool[rnd(pool.length)], file = abs(e.f), before = text.get(file);
  const after = before.slice(0, e.at) + e.by + before.slice(e.end);
  text.set(file, after); version.set(file, version.get(file) + 1);
  fs.writeFileSync(file, after);
  // Lines at and after the edit keep their number unless the edit adds lines.
  const added = e.by.split("\n").length - before.slice(e.at, e.end).split("\n").length, el = before.slice(0, e.at).split("\n").length;
  const back = (k) => { const [f, l] = k.split(/:(?=\d+$)/); return f === e.f && Number(l) > el ? `${f}:${l - added}` : k; };
  // A line that was wrong before counts when something else is wrong with it now.
  const all = new Map();
  for (const [k, v] of errors()) {
    const was = new Set((base.get(back(k)) ?? []).map((e) => e[1])), now = v.filter((e) => !was.has(e[1]));
    if (now.length) all.set(k, now.find((e) => ours.has(e[0])) ?? now[0]);
  }
  const want = new Set([...all].filter(([, v]) => ours.has(v[0])).map(([k]) => k));
  const t0 = performance.now();
  const r = JSON.parse(execFileSync(bin, ["check", "--json", "--root", root], { encoding: "utf8", maxBuffer: 1 << 28 }));
  ms += performance.now() - t0;
  // The compiler does not look at JavaScript here, so it cannot judge claims there.
  const said = new Map([...r.problems, ...r.syntax_errors.map((e) => ({ ...e, problem: "syntax" }))].filter((p) => p.problem !== "follows" && text.has(abs(p.file))).map((p) => [`${p.file}:${p.line}`, p]));
  // One statement, one complaint: the compiler names the call or the first of its arguments.
  const got = new Map([...said].filter(([k]) => all.has(k) || !shares(k, all) && !blind.has(k.replace(/:\d+$/, ""))));
  const soft = new Set([...r.problems, ...r.unsure].map((p) => `${p.file}:${p.line}`));
  const st = (score[e.kind] ??= { edits: 0, broke: 0, noticed: 0, want: 0, hit: 0, told: 0, said: 0, right: 0, quiet: 0, cried: 0 });
  st.edits++; st.want += want.size; st.said += got.size;
  const hits = [...want].filter((k) => got.has(k)); st.hit += hits.length;
  st.told += [...want].filter((k) => soft.has(k)).length;
  const good = [...got.keys()].filter((k) => all.has(k)); st.right += good.length;
  if (want.size && !hits.length) { const k = [...want][0]; detail.push(`UNNOTICED ${e.kind} ${e.f} ${e.name}: ${k} ${all.get(k)[1].replace(/\s+/g, " ").slice(0, 260)}`); }
  if (want.size) { st.broke++; if (hits.length) st.noticed++; } else if (!all.size) { st.quiet++; if (got.size) st.cried++; } // no error of any kind
  for (const k of want) if (!soft.has(k)) detail.push(`MISS  ${e.kind} ${e.f} ${e.name}: ${k} TS${all.get(k)[0]} ${all.get(k)[1].slice(0, 110)}`);
  for (const k of got.keys()) if (!all.has(k)) detail.push(`FALSE ${e.kind} ${e.f} ${e.name}: ${k} ${got.get(k).problem}`);
  text.set(file, before); version.set(file, version.get(file) + 1); fs.writeFileSync(file, before);
}
const pc = (a, b) => (b ? (100 * a / b).toFixed(1) : "-").padStart(5);
console.log(`${path.basename(root)}  ${count} edits, ${(ms / count).toFixed(0)} ms per check`);
const line = (k, v) => console.log(`${k.padEnd(20)} edits ${String(v.edits).padStart(4)}  noticed ${pc(v.noticed, v.broke)}  lines ${String(v.want).padStart(5)} found ${pc(v.hit, v.want)} (+unsure ${pc(v.told, v.want)})  reported ${String(v.said).padStart(5)} right ${pc(v.right, v.said)}  harmless edits ${v.quiet}, false alarms ${v.cried}`);
const sum = {};
for (const [k, v] of Object.entries(score)) { line(k, v); for (const f in v) sum[f] = (sum[f] ?? 0) + v[f]; }
line("ALL", sum);
console.log("JSON " + JSON.stringify(sum));
if (process.env.DETAIL) console.log(detail.join("\n"));
