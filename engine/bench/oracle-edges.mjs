#!/usr/bin/env node
// Ground truth from the TypeScript compiler: for every identifier that refers to
// a definition inside the project, which declaration does it mean?
//
// Output (JSON): { files, sites: [{ file, line, col, name, kind, to: ["file:line"] }], untyped }
//   kind: call | new | jsx | use | type | import
//   untyped: member names the compiler itself could not resolve (receiver is `any`)
//
// Usage: node oracle-edges.mjs <root> <out.json>      (needs `typescript` 5 or 6)

import { realpathSync, writeFileSync, readdirSync, statSync, existsSync } from "node:fs";
import { dirname, join, relative, resolve } from "node:path";
import { createRequire } from "node:module";
import { components } from "./components.mjs";

const require = createRequire(process.env.TS_FROM ?? import.meta.url);
const ts = require("typescript");

const root = realpathSync(resolve(process.argv[2]));
const out = process.argv[3];
const NOISE = new Set(["node_modules", "dist", "build", "coverage", ".next", "out", "vendor"]);
const EXT = /\.(ts|tsx|mts|cts|js|jsx|mjs|cjs)$/;
const PART = process.env.VUE_FROM ? /\.vue$/ : process.env.SVELTE_FROM ? /\.svelte$/ : /^$/;

function walk(dir, acc = []) {
  for (const e of readdirSync(dir)) {
    if (e.startsWith(".") || NOISE.has(e)) continue;
    const p = join(dir, e);
    const st = statSync(p, { throwIfNoEntry: false });
    if (!st) continue;
    if (st.isDirectory()) walk(p, acc);
    else if (EXT.test(e)) acc.push(p);
    else if (PART.test(e)) acc.push(`${p}.ts`);
  }
  return acc;
}

const files = walk(root);
const own = new Set(files);

// Merge `paths` from the nearest tsconfig so aliases resolve as the project intends.
let extra = {};
const cfg = ts.findConfigFile(root, ts.sys.fileExists);
if (cfg && !relative(root, cfg).startsWith("..")) {
  const raw = ts.parseJsonConfigFileContent(ts.readConfigFile(cfg, ts.sys.readFile).config ?? {}, ts.sys, dirname(cfg));
  const { paths, baseUrl, jsx, customConditions } = raw.options;
  extra = { paths, baseUrl, jsx, customConditions, pathsBasePath: raw.options.pathsBasePath };
}
// Unbuilt workspace packages: point `@scope/pkg` at its source, as a build would.
const wsPaths = {};
for (const dir of new Set(files.flatMap((f) => { const a = []; for (let d = dirname(f); d.length >= root.length; d = dirname(d)) a.push(d); return a; }))) {
  const pj = join(dir, "package.json");
  if (!existsSync(pj)) continue;
  const { name } = JSON.parse(ts.sys.readFile(pj));
  if (!name || dir === root) continue;
  const idx = ["src/index.ts", "src/index.tsx", "index.ts"].map((x) => join(dir, x)).find((x) => existsSync(x));
  if (!idx) continue;
  wsPaths[name] = [idx];
  wsPaths[`${name}/*`] = [join(dir, "src/*"), join(dir, "src/*/index.ts"), join(dir, "*")];
}
extra.paths = { ...wsPaths, ...Object.fromEntries(Object.entries(extra.paths ?? {}).map(([k, v]) => [k, v.map((x) => resolve(extra.pathsBasePath ?? extra.baseUrl ?? root, x))])) };
delete extra.pathsBasePath;
delete extra.baseUrl;
const options = {
  allowJs: true,
  target: ts.ScriptTarget.ESNext,
  module: ts.ModuleKind.ESNext,
  moduleResolution: ts.ModuleResolutionKind.Bundler,
  allowImportingTsExtensions: true,
  noEmit: true,
  skipLibCheck: true,
  esModuleInterop: true,
  strict: true,
  jsx: ts.JsxEmit.Preserve,
  ...Object.fromEntries(Object.entries(extra).filter(([, v]) => v !== undefined)),
};
const made = components(ts, options);
const program = ts.createProgram([...files, ...made.extra], options, made.host);
/** Where a place in what the checker saw is in the project: file, line, column, byte. */
const place = (sf, pos) => {
  const c = made.of(sf.fileName);
  if (!c) return null;
  const p = c.back(pos);
  if (p < 0) return null;
  c.sf ??= ts.createSourceFile(c.file, c.original, 99);
  const [line, col] = at(c.sf, p);
  return { closing: c.original.slice(p - 2, p) === "</", line, col, pos: Buffer.byteLength(c.original.slice(0, p)) };
};
const nameOf = (f) => relative(root, made.of(f)?.file ?? f);
const checker = program.getTypeChecker();

const isDeclName = (n) => n.parent && n.parent.name === n && !ts.isPropertyAccessExpression(n.parent)
  && !ts.isImportSpecifier(n.parent) && !ts.isExportSpecifier(n.parent) && !ts.isImportClause(n.parent)
  && !ts.isNamespaceImport(n.parent) && !ts.isShorthandPropertyAssignment(n.parent) && !ts.isJsxAttribute(n.parent)
  && !ts.isMetaProperty(n.parent) && !ts.isBindingElement(n.parent);

function kindOf(n) {
  let e = n;
  let p = n.parent;
  if (ts.isPropertyAccessExpression(p) && p.name === n) { e = p; p = p.parent; }
  while (p && (ts.isParenthesizedExpression(p) || ts.isNonNullExpression(p))) { e = p; p = p.parent; }
  if (ts.isCallExpression(p) && p.expression === e) return "call";
  if (ts.isTaggedTemplateExpression(p) && p.tag === e) return "call";
  if (ts.isNewExpression(p) && p.expression === e) return "new";
  if ((ts.isJsxOpeningElement(p) || ts.isJsxSelfClosingElement(p)) && p.tagName === e) return "jsx";
  for (let q = n.parent; q; q = q.parent) {
    if (ts.isImportDeclaration(q) || ts.isExportDeclaration(q) || ts.isImportEqualsDeclaration(q)) return "import";
    if (ts.isTypeNode(q)) return "type";
    if (ts.isStatement(q)) break;
  }
  return "use";
}

/** Definitions the engine is expected to know about. */
function isTrackedDecl(d) {
  if (ts.isFunctionDeclaration(d) || ts.isClassLike(d) || ts.isInterfaceDeclaration(d) || ts.isTypeAliasDeclaration(d)
    || ts.isEnumDeclaration(d) || ts.isEnumMember(d) || ts.isMethodDeclaration(d) || ts.isMethodSignature(d)
    || ts.isPropertyDeclaration(d) || ts.isPropertySignature(d) || ts.isAccessor(d)) return true;
  if (ts.isParameter(d)) return ts.isParameterPropertyDeclaration(d, d.parent);
  if (ts.isVariableDeclaration(d)) {
    if (!ts.isIdentifier(d.name)) return false;
    const i = d.initializer;
    if (i && (ts.isArrowFunction(i) || ts.isFunctionExpression(i) || ts.isClassExpression(i))) return true;
    const st = d.parent?.parent;
    if (!st || !ts.isVariableStatement(st)) return false;
    // The function a tool puts around a script is not in the script.
    let up = st.parent;
    const sf = d.getSourceFile();
    if (made.of(sf.fileName)) while (!ts.isSourceFile(up) && !place(sf, up.getStart(sf))) up = up.parent;
    return ts.isSourceFile(up);
  }
  if (ts.isPropertyAssignment(d)) return ts.isArrowFunction(d.initializer) || ts.isFunctionExpression(d.initializer);
  return false;
}

const at = (sf, pos) => {
  const { line, character } = sf.getLineAndCharacterOfPosition(pos);
  return [line + 1, character + 1];
};

function targets(sym) {
  if (!sym) return null;
  if (sym.flags & ts.SymbolFlags.Alias) sym = checker.getAliasedSymbol(sym);
  const set = new Set();
  let any = false;
  // Union/mapped members expose their parts.
  const parts = sym.links?.containingType || sym.syntheticOrigin ? (checker.getRootSymbols(sym) ?? [sym]) : [sym];
  for (const s of parts.length ? parts : [sym]) {
    for (const d of s.declarations ?? []) {
      any = true;
      const sf = d.getSourceFile();
      if (!own.has(sf.fileName)) continue;
      const nameNode = d.name ?? d;
      if (made.of(sf.fileName)) {
        const p = place(sf, nameNode.getStart(sf));
        // What has no place in the file stands for all of it.
        if (!p && /^(define[A-Z]|withDefaults)/.test(d.name?.text ?? "")) continue;
        if (!p) set.add(`${nameOf(sf.fileName)}:1`);
        else if (isTrackedDecl(d)) set.add(`${nameOf(sf.fileName)}:${p.line}`);
        continue;
      }
      if (!isTrackedDecl(d)) continue;
      set.add(`${relative(root, sf.fileName)}:${at(sf, nameNode.getStart(sf))[0]}`);
    }
  }
  return { set, any };
}

const sites = [];
const untyped = [];
const keys = [];
for (const sf of program.getSourceFiles()) {
  if (!own.has(sf.fileName)) continue;
  const file = nameOf(sf.fileName);
  const part = !!made.of(sf.fileName);
  const ascii = /^[\x00-\x7f]*$/.test(sf.text);
  let lastPos = 0, lastByte = 0;
  const byteAt = (pos) => {
    if (ascii) return pos;
    if (pos < lastPos) { lastPos = 0; lastByte = 0; }
    lastByte += Buffer.byteLength(sf.text.slice(lastPos, pos));
    lastPos = pos;
    return lastByte;
  };
  const whereIs = (p) => {
    if (!part) return [...at(sf, p), byteAt(p)];
    const w = place(sf, p);
    // `</Tag>` says nothing `<Tag>` does not.
    return w && !w.closing ? [w.line, w.col, w.pos] : [-1, -1, -1];
  };
  const visit = (n) => {
    // `<div>` and closing tags say nothing an opening component tag does not.
    const tag = ts.isIdentifier(n) && (ts.isJsxOpeningLikeElement(n.parent) || ts.isJsxClosingElement(n.parent)) && n.parent.tagName === n;
    if (ts.isJsxClosingElement(n) || (tag && /^[a-z]/.test(n.text))) return;
    if ((ts.isIdentifier(n) || ts.isPrivateIdentifier(n)) && !isDeclName(n)) {
      let sym;
      if (ts.isShorthandPropertyAssignment(n.parent) && n.parent.name === n) sym = checker.getShorthandAssignmentValueSymbol(n.parent);
      else if (ts.isBindingElement(n.parent) && ts.isObjectBindingPattern(n.parent.parent) && (n.parent.propertyName ?? n.parent.name) === n) {
        const t = checker.getTypeAtLocation(n.parent.parent);
        sym = checker.getPropertyOfType(t, n.text);
      } else if (!(ts.isBindingElement(n.parent) && n.parent.name === n)) sym = checker.getSymbolAtLocation(n);
      const t = targets(sym);
      const [line, col, pos] = whereIs(n.getStart(sf));
      if (line < 0) return;
      if (t?.set.size) sites.push({ file, line, col, pos, name: n.text, kind: kindOf(n), to: [...t.set] });
      else if (!t?.any && ts.isPropertyAccessExpression(n.parent) && n.parent.name === n) untyped.push({ file, line, col, pos, name: n.text });
    }
    // Object keys and JSX props that supply a declared member.
    let supplied;
    if ((ts.isPropertyAssignment(n) || ts.isShorthandPropertyAssignment(n) || ts.isMethodDeclaration(n)) && ts.isObjectLiteralExpression(n.parent)
      && (ts.isIdentifier(n.name) || ts.isStringLiteral(n.name))) supplied = checker.getContextualType(n.parent);
    else if (ts.isJsxAttribute(n) && ts.isIdentifier(n.name)) supplied = checker.getContextualType(n.parent);
    if (supplied) {
      const t = targets(checker.getPropertyOfType(checker.getNonNullableType(supplied), n.name.text));
      const start = n.name.getStart(sf);
      const [line, col, pos] = whereIs(start);
      if (t?.set.size && line > 0) keys.push({ file, line, col, pos, name: n.name.text, kind: "key", to: [...t.set] });
    }
    ts.forEachChild(n, visit);
  };
  visit(sf);
}

const result = { root, files: files.length, sites, untyped, keys };
if (out) writeFileSync(out, JSON.stringify(result));
const by = {};
for (const s of sites) by[s.kind] = (by[s.kind] ?? 0) + 1;
console.log(`${relative(process.cwd(), root) || root}: ${files.length} files, ${sites.length} resolved sites`, by, `untyped members: ${untyped.length}`, existsSync(join(root, "node_modules")) ? "" : "(no node_modules)");
