// Which calls pyright ties to each of these functions.
// usage: node refs.mjs PYRIGHT_DIR ROOT < [{file, line, col, name}] > [{..., calls: ["file:line"], other: n}]
import { spawn } from "node:child_process";
import { readFileSync, realpathSync } from "node:fs";
import { join, relative } from "node:path";
import { pathToFileURL, fileURLToPath } from "node:url";
const [dir, root0] = process.argv.slice(2), root = realpathSync(root0);
const asked = JSON.parse(readFileSync(0, "utf8"));
const p = spawn(process.execPath, ["--max-old-space-size=6000", join(dir, "langserver.index.js"), "--stdio"], { stdio: ["pipe", "pipe", "ignore"] });
let buf = Buffer.alloc(0), id = 0; const wait = new Map();
const write = (m) => { const b = Buffer.from(JSON.stringify({ jsonrpc: "2.0", ...m })); p.stdin.write(`Content-Length: ${b.length}\r\n\r\n`); p.stdin.write(b); };
const ask = (method, params) => new Promise((r) => { wait.set(++id, r); write({ id, method, params }); });
const settings = { analysis: { diagnosticMode: "openFilesOnly", typeCheckingMode: "off", indexing: false } };
p.stdout.on("data", (d) => {
  buf = Buffer.concat([buf, d]);
  for (;;) {
    const h = buf.indexOf("\r\n\r\n"); if (h < 0) return;
    const n = Number(/Content-Length: (\d+)/i.exec(buf.subarray(0, h).toString())[1]);
    if (buf.length < h + 4 + n) return;
    const m = JSON.parse(buf.subarray(h + 4, h + 4 + n)); buf = buf.subarray(h + 4 + n);
    if (m.id !== undefined && m.method) write({ id: m.id, result: m.method === "workspace/configuration" ? m.params.items.map(() => settings) : null });
    else if (wait.has(m.id)) { wait.get(m.id)(m.result ?? null); wait.delete(m.id); }
  }
});
const uri = pathToFileURL(root).href, at = (f) => pathToFileURL(join(root, f)).href;
await ask("initialize", { processId: process.pid, rootUri: uri, workspaceFolders: [{ uri, name: "x" }], capabilities: { textDocument: { definition: { linkSupport: false } }, workspace: { configuration: true, workspaceFolders: true } } });
write({ method: "initialized", params: {} });
const texts = new Map(), open = new Set();
const lines = (f) => texts.get(f) ?? (texts.set(f, readFileSync(join(root, f), "utf8").split("\n")), texts.get(f));
const show = (f) => { if (!open.has(f)) { open.add(f); write({ method: "textDocument/didOpen", params: { textDocument: { uri: at(f), languageId: "python", version: 1, text: lines(f).join("\n") } } }); } };
const out = [];
for (const q of asked) {
  show(q.file);
  const found = (await ask("textDocument/references", { textDocument: { uri: at(q.file) }, position: { line: q.line - 1, character: q.col }, context: { includeDeclaration: false } })) ?? [];
  const calls = new Set(); let other = 0;
  // Far too many is no task either.
  for (const r of found.length > 120 ? [] : found) {
    const f = relative(root, fileURLToPath(r.uri)), { line, character } = r.range.start;
    show(f);
    // An override's callers come along: only what leads to this one counts.
    const to = [await ask("textDocument/definition", { textDocument: { uri: r.uri }, position: r.range.start })].flat().filter(Boolean);
    const here = to.some((d) => d.uri === at(q.file) && d.range.start.line === q.line - 1);
    const called = /^\s*\(/.test(lines(f)[line].slice(character + q.name.length));
    if (here && called && to.length === 1) calls.add(`${f}:${line + 1}`); else other++;
  }
  // Other calls of this name: those that pyright cannot tell count neither for nor against.
  const unclear = [];
  for (const [f, line, col] of calls.size && !other ? q.named ?? [] : []) {
    if (calls.has(`${f}:${line}`)) continue;
    show(f);
    const to = [await ask("textDocument/definition", { textDocument: { uri: at(f) }, position: { line: line - 1, character: col } })].flat().filter(Boolean);
    if (!to.length || to.some((d) => d.uri === at(q.file) && d.range.start.line === q.line - 1)) unclear.push(`${f}:${line}`);
  }
  const { named, ...rest } = q;
  out.push({ ...rest, calls: [...calls].sort(), other, unclear });
}
process.stdout.write(JSON.stringify(out), () => { p.kill(); process.exit(0); });
