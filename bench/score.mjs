#!/usr/bin/env node
// Score engine edges against the compiler's, reference by reference.
// Usage: node score.mjs <oracle.json> <engine-dump.json> [--misses N]
import { readFileSync } from "node:fs";
const [o, e] = process.argv.slice(2, 4).map((p) => JSON.parse(readFileSync(p, "utf8")));
const show = Number(process.argv[process.argv.indexOf("--misses") + 1]) || 0;
const key = (f, p) => `${f}:${p}`;
const edges = new Map();
// One engine definition may span several declarations (overloads, getter and setter).
const edges1 = edges;
for (const [f, p, to] of e.proven) { const k = key(f, p); (edges1.get(k) ?? edges1.set(k, []).get(k)).push(to); }
const possible = new Set(e.possible.map(([f, p]) => key(f, p)));
const seen = new Set(e.seen.map(([f, p]) => key(f, p)));
const g = {}; const wrong = [], missed = [], part = [];
const bucket = (s) => (s.kind === "key" ? "keys" : s.kind === "call" || s.kind === "new" || s.kind === "jsx" ? "calls" : s.kind === "type" ? "types" : s.kind === "import" ? "imports" : "uses");
// Go: a file this machine's build leaves out is one the compiler says nothing about.
const built = new Set([...o.sites, ...(o.keys ?? [])].flatMap((s) => [s.file, ...s.to.map((t) => t.slice(0, t.lastIndexOf(":")))]));
const judged = (g) => g.filter((l) => !(/\.go:\d+$/.test(l) && !built.has(l.slice(0, l.lastIndexOf(":")))));
const keyEdges = new Map();
for (const [f, p, to] of e.keys ?? []) { const k = key(f, p); (keyEdges.get(k) ?? keyEdges.set(k, []).get(k)).push(to); }
for (const s of [...o.sites, ...(o.keys ?? [])]) {
  const edges = s.kind === "key" ? keyEdges : edges1;
  const b = (g[bucket(s)] ??= { n: 0, right: 0, partial: 0, wrong: 0, possible: 0, silent: 0 });
  b.n++;
  const k = key(s.file, s.pos); const all1 = edges.get(k); const some = all1?.map(judged).filter((g) => g.length); const got = some?.length ? some : all1;
  if (got) {
    const all = new Set(got.flat());
    const hit = s.to.filter((t) => all.has(t)).length;
    const good = got.filter((g) => g.some((l) => s.to.includes(l))).length;
    if (hit === s.to.length && good === got.length) b.right++;
    else if (hit) { b.partial++; part.push([s, [...got]]); }
    else { b.wrong++; wrong.push([s, [...got]]); }
  } else if (s.kind !== "key" && possible.has(k)) { b.possible++; missed.push([s, "possible"]); }
  else { b.silent++; missed.push([s, seen.has(k) ? "silent" : "no ref"]); }
}
// Claims at a place where the compiler sees no project definition at all.
const truth = new Set(o.sites.map((s) => key(s.file, s.pos))); const untyped = new Set(o.untyped.map((s) => key(s.file, s.pos)));
let extra = 0, extraUntyped = 0; const ex = [];
for (const [k, v] of edges) if (!truth.has(k) && !(/\.go:\d+$/.test(k) && !built.has(k.slice(0, k.lastIndexOf(":"))))) { if (untyped.has(k)) extraUntyped++; else { extra++; ex.push([k, [...v]]); } }
const keyTruth = new Set((o.keys ?? []).map((s) => key(s.file, s.pos)));
let keyExtra = 0; for (const [k, v] of keyEdges) if (!keyTruth.has(k)) { keyExtra++; ex.push([k + " key", [...v]]); }
const pc = (a, b) => ((100 * a) / (b || 1)).toFixed(1).padStart(5);
console.log(`${"".padEnd(9)}${"sites".padStart(7)}  right  part. wrong possible silent`);
for (const [n, b] of Object.entries(g)) console.log(`${n.padEnd(9)}${String(b.n).padStart(7)}  ${pc(b.right, b.n)}  ${pc(b.partial, b.n)} ${pc(b.wrong, b.n)}  ${pc(b.possible, b.n)}  ${pc(b.silent, b.n)}`);
console.log(`claims where the compiler sees none: ${extra} (plus ${extraUntyped} where the compiler has no type), keys: ${keyExtra}`);
if (show) {
  const pick = (a) => a.filter((_, i) => i % Math.max(1, Math.floor(a.length / show)) === 0).slice(0, show);
  console.log("\nWRONG"); for (const [s, got] of pick(wrong)) console.log(`  ${s.file}:${s.line}:${s.col} ${s.name} [${s.kind}] want ${s.to} got ${got}`);
  console.log("\nPARTIAL"); for (const [s, got] of pick(part)) console.log(`  ${s.file}:${s.line}:${s.col} ${s.name} [${s.kind}] want ${s.to} got ${got}`);
  console.log("\nMISSED"); for (const [s, w] of pick(missed)) console.log(`  ${s.file}:${s.line}:${s.col} ${s.name} [${s.kind}] ${w} want ${s.to}`);
  console.log("\nEXTRA"); for (const [k, v] of pick(ex)) console.log(`  ${k} -> ${v}`);
}
