// codegraph's own 12 questions and its pass rule (at least half of the expected names), asked of codescope.
//
//   node bench/search/codegraph-cases.mjs BINARY TEST_CASES.js ELASTICSEARCH
//
// TEST_CASES.js is `test-cases.js` of codegraph's evaluation, ELASTICSEARCH a clone of that project.
import { createRequire } from "node:module";
import { execFileSync } from "node:child_process";
import { resolve } from "node:path";
const [binary, cases, cwd] = process.argv.slice(2);
const { testCases } = createRequire(import.meta.url)(resolve(cases));
for (const all of [false, true]) {
  let ok = 0, recall = 0;
  for (const t of testCases) {
    let out = "";
    try {
      out = execFileSync(resolve(binary), ["find", t.query, ...(all ? ["--all"] : [])], { cwd, encoding: "utf8", maxBuffer: 1e8 });
    } catch (e) {
      out = e.stdout || "";
    }
    const names = [...out.matchAll(/^\s*\S+:\d+ (\S+) \(/gm)].map((m) => m[1].split(".").pop().toLowerCase());
    const seen = names.slice(0, t.api === "searchNodes" ? 10 : 80);
    const missed = t.expectedSymbols.filter((x) => !seen.includes(x.toLowerCase()));
    const r = 1 - missed.length / t.expectedSymbols.length;
    recall += r;
    ok += r >= 0.5;
    console.log(r >= 0.5 ? "PASS" : "FAIL", t.id.padEnd(32), r.toFixed(2), "missed", missed.join(","));
  }
  console.log(all ? "up to 40 names:" : "up to 12 names:", `${ok} of 12, recall`, (recall / 12).toFixed(2));
}
