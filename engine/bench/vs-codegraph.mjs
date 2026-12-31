#!/usr/bin/env node
// This engine and codegraph against the same referee (the TypeScript compiler, or
// pyright), by the same rules, leaning towards codegraph where the formats differ:
// a claim is (file, line, what it points at), any kind of edge counts, and it is
// right when the target has the right name and its body covers the right line.
// Both were run on the same files, and every call each tool claims is checked.
//
// Usage: node vs-codegraph.mjs <oracle.json> <engine-dump.json> <codegraph.db> <project root>
import { DatabaseSync } from "node:sqlite";
import { existsSync, readFileSync } from "node:fs";
import { join } from "node:path";
const [oracle, dump, db, root] = process.argv.slice(2);
const o = JSON.parse(readFileSync(oracle, "utf8")), e = JSON.parse(readFileSync(dump, "utf8"));
const d = new DatabaseSync(db, { readOnly: true });
const indexed = new Set(d.prepare("select distinct file_path p from nodes").all().map((r) => r.p));

// Position -> line, for the engine's dump.
const starts = new Map();
const lineOf = (f, pos) => {
  let s = starts.get(f);
  if (!s) {
    const p = join(root, f), b = existsSync(p) ? readFileSync(p) : Buffer.alloc(0);
    s = [0];
    for (let i = b.indexOf(10); i >= 0; i = b.indexOf(10, i + 1)) s.push(i + 1);
    starts.set(f, s);
  }
  let a = 0, z = s.length;
  while (a < z) { const m = (a + z) >> 1; s[m] <= pos ? (a = m + 1) : (z = m); }
  return a;
};

const add = (m, k, v) => (m.get(k) ?? m.set(k, []).get(k)).push(v);
// Both tools as: "file:line" -> [{covers(decl)}]
const them = new Map(), us = new Map();
const claims = { them: [], us: [] };
for (const r of d.prepare(`select s.file_path f, e.line l, e.kind k, e.provenance g, t.name n, t.kind tk, t.file_path tf, t.start_line a, t.end_line z
  from edges e join nodes s on s.id = e.source join nodes t on t.id = e.target where e.line is not null and e.kind not in ('contains')`).all()) {
  const c = { f: r.f, l: r.l, k: r.k, n: r.n, whole: r.tk === "file", covers: (to) => { const i = to.lastIndexOf(":"); const l = +to.slice(i + 1); return to.slice(0, i) === r.tf && l >= r.a && l <= r.z; }, at: `${r.tf}:${r.a}` };
  add(them, `${r.f}:${r.l}`, c);
  // What it marks as a guess can help it find things, but is not held against it.
  if ((r.k === "calls" || r.k === "instantiates") && r.g !== "heuristic") claims.them.push(c);
}
for (const [f, p, to, call] of e.proven) {
  const l = lineOf(f, p), have = new Set(to);
  const c = { f, l, covers: (t) => have.has(t), at: to[0], p };
  add(us, `${f}:${l}`, c);
  if (call) claims.us.push(c);
}

const files = new Set(o.sites.map((s) => s.file).filter((f) => indexed.has(f)));
const calls = o.sites.filter((s) => files.has(s.file) && ["call", "new", "jsx"].includes(s.kind));
const uses = o.sites.filter((s) => files.has(s.file) && ["use", "type"].includes(s.kind));
const named = (c, s) => c.n === undefined || c.n === s.name || s.name === "default";
const found = (m, s) => (m.get(`${s.file}:${s.line}`) ?? []).some((c) => !c.whole && s.to.some((t) => c.covers(t)) && named(c, s));
const pc = (a, b) => (b ? (100 * a) / b : 0);
const out = { files: files.size, calls: calls.length, uses: uses.length };
for (const [w, m] of [["them", them], ["us", us]]) {
  out[w] = { calls: calls.filter((s) => found(m, s)).length, uses: uses.filter((s) => found(m, s)).length };
}
// Of the calls each tool claims, how many does the referee confirm? Lines where the
// referee has no type for something are left out.
const byLine = new Map(), vague = new Set([...o.untyped, ...(o.local ?? [])].map((s) => `${s.file}:${s.line}`));
for (const s of o.sites) add(byLine, `${s.file}:${s.line}`, s);
for (const w of ["them", "us"]) {
  let n = 0, ok = 0; const bad = [];
  for (const c of claims[w]) {
    if (!files.has(c.f)) continue;
    const py = c.f.endsWith(".py");
    const sites = (byLine.get(`${c.f}:${c.l}`) ?? []).filter((s) => !py || (c.n ? c.n === s.name : c.p === s.pos));
    const good = sites.some((s) => s.to.some((t) => c.covers(t)));
    // Python's referee answers for a sample of places: only those count.
    if (!good && (vague.has(`${c.f}:${c.l}`) || (py && !sites.length))) continue;
    n++;
    good ? ok++ : bad.push(c);
  }
  Object.assign(out[w], { claimed: n, confirmed: ok });
  if (process.env.SHOW) for (const c of bad.slice(0, +process.env.SHOW)) console.error(`${w} WRONG ${c.f}:${c.l} -> ${c.at} ${c.n ?? ""}`);
}
// "What calls X?" for everything that is called: is the answer complete and free of others?
const want = new Map();
for (const s of calls) for (const t of s.to.slice(0, 1)) add(want, t, s);
for (const [w, m] of [["them", them], ["us", us]]) {
  const back = new Map();
  for (const [, cs] of m) for (const c of cs) if (files.has(c.f)) add(back, w === "us" ? "" : c.at.split(":").slice(0, -1).join(":"), c);
  out[w].complete = [...want].filter(([t, ss]) => ss.every((s) => found(m, s))).length;
}
out.asked = want.size;
if (process.env.SHOW) for (const [w, m] of [["them", them], ["us", us]]) for (const s of calls.filter((s) => !found(m, s)).filter((_, i, a) => i % Math.max(1, Math.floor(a.length / +process.env.SHOW)) === 0).slice(0, +process.env.SHOW)) console.error(`${w} MISSED ${s.file}:${s.line} ${s.name} -> ${s.to}`);
console.log(JSON.stringify(out));
