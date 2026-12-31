// What pyright says every name in a Python project means, in the format score.mjs reads.
// usage: node oracle.mjs <root> <out.json> [every Nth position]
import { spawn } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { join, relative } from "node:path";
import { pathToFileURL, fileURLToPath } from "node:url";
const [root0, out, everyArg] = process.argv.slice(2);
import { realpathSync } from "node:fs";
const root = realpathSync(root0), every = Number(everyArg ?? 1);
const files = execFileSync("git", ["ls-files", "*.py"], { cwd: root, encoding: "utf8", maxBuffer: 1e9 }).trim().split("\n").filter((f) => !/node_modules|site-packages/.test(f));
const p = spawn(process.execPath, ["--max-old-space-size=6000", join(import.meta.dirname, "node_modules/pyright/langserver.index.js"), "--stdio"], { stdio: ["pipe", "pipe", "ignore"] });
let buf = Buffer.alloc(0), id = 0; const wait = new Map();
const write = (m) => { const b = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...m })); p.stdin.write(`Content-Length: ${b.length}\r\n\r\n`); p.stdin.write(b); };
const ask = (method, params) => new Promise((r) => { wait.set(++id, r); write({ id, method, params }); });
p.stdout.on("data", (d) => {
  buf = Buffer.concat([buf, d]);
  for (;;) {
    const h = buf.indexOf("\r\n\r\n"); if (h < 0) return;
    const n = Number(/Content-Length: (\d+)/i.exec(buf.subarray(0, h).toString())[1]);
    if (buf.length < h + 4 + n) return;
    const m = JSON.parse(buf.subarray(h + 4, h + 4 + n)); buf = buf.subarray(h + 4 + n);
    if (m.id !== undefined && m.method) write({ id: m.id, result: m.method === "workspace/configuration" ? m.params.items.map(() => ({ analysis: { diagnosticMode: "openFilesOnly", typeCheckingMode: "off", indexing: false } })) : null });
    else if (wait.has(m.id)) { wait.get(m.id)(m.result ?? null); wait.delete(m.id); }
  }
});
const uri = pathToFileURL(root).href;
await ask("initialize", { processId: process.pid, rootUri: uri, workspaceFolders: [{ uri, name: "x" }], capabilities: { textDocument: { definition: { linkSupport: false } }, workspace: { configuration: true, workspaceFolders: true } } });
write({ method: "initialized", params: {} });
const KW = new Set("False None True and as assert async await break class continue def del elif else except finally for from global if import in is lambda nonlocal not or pass raise return try while with yield match case self cls".split(" "));
const known = new Set(files), sites = [], external = []; let asked = 0;
for (const f of files) {
  const text = readFileSync(join(root, f), "utf8"), bytes = Buffer.byteLength;
  const u = pathToFileURL(join(root, f)).href;
  write({ method: "textDocument/didOpen", params: { textDocument: { uri: u, languageId: "python", version: 1, text } } });
  // Blank out strings and comments, keeping positions (docstrings, f-strings and quoted types are left to fixtures).
  const code = text.replace(/("""|''')[\s\S]*?\1|#[^\n]*|"(?:\\.|[^"\\\n])*"|'(?:\\.|[^'\\\n])*'/g, (s) => s.replace(/[^\n]/g, " "));
  const lines = code.split("\n"); let off = 0; const jobs = [];
  lines.forEach((l, li) => {
    for (const m of l.matchAll(/[A-Za-z_]\w*/g)) {
      const before = l.slice(0, m.index), prev = before.trimEnd();
      if (KW.has(m[0]) || /(^|\s)(def|class)$/.test(prev) || /\d$/.test(before)) continue;
      if (++asked % every) continue;
      const pos = off + bytes(text.split("\n")[li]?.slice(0, m.index) ?? "");
      const after = l.slice(m.index + m[0].length);
      const imp = /^\s*(from|import)\b/.test(l);
      const kind = imp ? "import" : /^\s*=(?!=)/.test(after) && /[(,]\s*$/.test(before) ? "key" : /^\s*\(/.test(after) ? "call" : "use";
      jobs.push(ask("textDocument/definition", { textDocument: { uri: u }, position: { line: li, character: m.index } }).then((r) => {
        const all = (Array.isArray(r) ? r : r ? [r] : []);
        const to = all.map((x) => ({ f: relative(root, fileURLToPath(x.uri)), l: x.range.start.line + 1, c: x.range.start.character, e: x.range.end.character })).filter((x) => known.has(x.f));
        if (to.some((x) => x.f === f && x.l === li + 1 && x.c === m.index)) return; // itself a definition
        const s = { file: f, pos, line: li + 1, col: m.index + 1, name: m[0], kind };
        if (to.length) sites.push({ ...s, raw: to }); else external.push({ ...s, any: all.length });
      }));
    }
    off += bytes(text.split("\n")[li] ?? "") + 1;
  });
  await Promise.all(jobs);
  write({ method: "textDocument/didClose", params: { textDocument: { uri: u } } });
}
writeFileSync(out, JSON.stringify({ sites, external }));
console.log(root, files.length, "files", sites.length, "resolved", external.length, "outside or unknown");
p.kill(); process.exit(0);
