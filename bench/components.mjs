// Vue and Svelte files as the TypeScript their own tools make of them, with the way back.
//
// `make(file, text)` gives { text, back(pos) }: the code a type checker sees and, for a
// position in it, the position in the file, or -1 where the tool wrote something of its own.
// The tools come from the project: VUE_FROM and SVELTE_FROM name a package.json near them.

import { createRequire } from "node:module";

function vue(ts, options) {
  const V = createRequire(process.env.VUE_FROM)("@vue/language-core");
  const plugin = V.createVueLanguagePlugin(ts, options, V.getDefaultCompilerOptions(), (s) => s);
  return (file, text) => {
    const snap = ts.ScriptSnapshot.fromString(text);
    const root = plugin.createVirtualCode(file, "vue", snap, { getAssociatedScript: () => undefined });
    const code = [...V.forEachEmbeddedCode(root)].find((c) => /^script_/.test(c.id));
    if (!code) return { text: "export default {} as any;", back: () => -1 };
    const spans = [];
    for (const m of code.mappings)
      m.sourceOffsets.forEach((s, i) => spans.push([m.generatedOffsets[i], (m.generatedLengths ?? m.lengths)[i], s, m.lengths[i]]));
    spans.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
    const back = (pos) => {
      let lo = 0, hi = spans.length;
      while (lo < hi) { const mid = (lo + hi) >> 1; spans[mid][0] <= pos ? (lo = mid + 1) : (hi = mid); }
      for (let i = lo - 1; i >= 0 && i > lo - 40; i--) {
        const [g, n, s, m] = spans[i];
        if (pos < g + n && n) return pos - g <= m ? s + pos - g : -1;
      }
      return -1;
    };
    return { text: code.snapshot.getText(0, code.snapshot.getLength()), back };
  };
}

function svelte() {
  const need = createRequire(process.env.SVELTE_FROM);
  const { svelte2tsx } = need("svelte2tsx");
  const { TraceMap, originalPositionFor } = createRequire(need.resolve("svelte2tsx"))("@jridgewell/trace-mapping");
  return (file, text) => {
    let r;
    try { r = svelte2tsx(text, { filename: file, isTsFile: /<script[^>]*lang=["']?ts/.test(text), mode: "ts", version: "5.0.0" }); }
    catch { return { text: "export default {} as any;", back: () => -1 }; }
    const map = new TraceMap(r.map);
    const lines = (t) => { const v = [0]; for (let i = t.indexOf("\n"); i >= 0; i = t.indexOf("\n", i + 1)) v.push(i + 1); return v; };
    const [from, to] = [lines(r.code), lines(text)];
    const back = (pos) => {
      let lo = 0, hi = from.length;
      while (lo < hi) { const mid = (lo + hi) >> 1; from[mid] <= pos ? (lo = mid + 1) : (hi = mid); }
      const o = originalPositionFor(map, { line: lo, column: pos - from[lo - 1] });
      if (o.line == null) return -1;
      const at = to[o.line - 1] + o.column;
      const word = /^[\w$]+/.exec(r.code.slice(pos, pos + 80))?.[0];
      // The map is by character: only what says the same is the same.
      return word && text.startsWith(word, at) ? at : -1;
    };
    return { text: r.code, back };
  };
}

export function components(ts, options) {
  const by = {};
  if (process.env.VUE_FROM) by.vue = vue(ts, options);
  if (process.env.SVELTE_FROM) by.svelte = svelte();
  const made = new Map();
  const of = (name) => {
    const m = /^(.*\.(vue|svelte))\.ts$/.exec(name);
    if (!m || !by[m[2]] || !ts.sys.fileExists(m[1])) return null;
    if (!made.has(m[1])) {
      const text = ts.sys.readFile(m[1]);
      made.set(m[1], { file: m[1], original: text, ...by[m[2]](m[1], text) });
    }
    return made.get(m[1]);
  };
  const extra = [];
  if (by.svelte) {
    const need = createRequire(createRequire(process.env.SVELTE_FROM).resolve("svelte2tsx"));
    extra.push(need.resolve("./svelte-shims-v4.d.ts"), need.resolve("./svelte-jsx-v4.d.ts"));
  }
  const host = ts.createCompilerHost(options, true);
  const { readFile, fileExists, getSourceFile } = host;
  host.fileExists = (f) => !!of(f) || fileExists(f);
  host.readFile = (f) => of(f)?.text ?? readFile(f);
  host.getSourceFile = (f, v, ...r) => { const c = of(f); return c ? ts.createSourceFile(f, c.text, v, true, ts.ScriptKind.TSX) : getSourceFile(f, v, ...r); };
  return { host, of, extra, exts: Object.keys(by) };
}
