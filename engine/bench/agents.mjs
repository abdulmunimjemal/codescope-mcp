// What does codescope say of patches that real coding agents wrote, and did those pass their tests?
//
//   node bench/agents.mjs run BINARY DIR OUT [PART/PARTS]     asks codescope about each patch, one line of JSON each
//   node bench/agents.mjs sum OUT...                          the answer
//
// DIR holds   tasks.jsonl   {id, repo: "owner/name", base: "<commit>", gold: "<the fix the project made>"}
//             repos/NAME.git   a bare clone of each project
//             preds/RUN/       all_preds.jsonl or preds.json, and which were right: resolved.json or results.json
// Both SWE-bench (github.com/swe-bench/experiments) and Multi-SWE-bench publish these.
// Patches are applied and read. Nothing of them is run.
import { spawnSync } from "node:child_process";
import { appendFileSync, existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";

const rows = (f) => readFileSync(f, "utf8").split("\n").filter((l) => l.trim()).map((l) => JSON.parse(l));

function runs(dir) {
  const out = [];
  for (const r of readdirSync(join(dir, "preds")).sort()) {
    const at = (f) => join(dir, "preds", r, f);
    const patches = new Map();
    if (existsSync(at("all_preds.jsonl"))) for (const j of rows(at("all_preds.jsonl"))) patches.set(j.instance_id, j.model_patch);
    else if (existsSync(at("preds.json"))) for (const [i, v] of Object.entries(JSON.parse(readFileSync(at("preds.json"), "utf8")))) patches.set(v.instance_id ?? i, v.model_patch);
    let ok = null;
    if (existsSync(at("resolved.json"))) ok = JSON.parse(readFileSync(at("resolved.json"), "utf8"));
    else if (existsSync(at("results.json"))) {
      const j = JSON.parse(readFileSync(at("results.json"), "utf8"));
      const id = (i) => i.replace("/", "__").replace(":pr-", "-");
      ok = Object.fromEntries((j.resolved_ids ?? j.completed_ids).map((i) => [id(i), true]));
      for (const i of j.unresolved_ids) ok[id(i)] = false;
    }
    // Without a single right answer the record is missing, not the skill.
    if (patches.size && ok && Object.values(ok).some(Boolean)) out.push({ r, patches, ok });
  }
  return out;
}

function run(bin, dir, out, part = "0/1") {
  const [k, of] = part.split("/").map(Number);
  const git = (at, args) => spawnSync("git", ["-c", "core.hooksPath=/dev/null", "-c", "core.autocrlf=false", "-C", at, ...args], { encoding: "utf8", maxBuffer: 1 << 29, timeout: 120_000 });
  const agents = runs(dir), file = `${out}.${k}`;
  writeFileSync(file, "");
  mkdirSync(join(dir, "work"), { recursive: true });
  rows(join(dir, "tasks.jsonl")).forEach((t, n) => {
    if (n % of !== k) return;
    const bare = join(dir, "repos", `${basename(t.repo)}.git`), at = join(dir, "work", `${basename(out)}-${t.id}`);
    if (git(bare, ["worktree", "add", "-q", "--detach", at, t.base]).status) return console.log(`cannot get ${t.id}`);
    const seen = new Map();
    for (const { r, patches, ok } of [{ r: "maintainers", patches: new Map([[t.id, t.gold]]), ok: { [t.id]: true } }, ...agents]) {
      const p = patches.get(t.id);
      if (!p?.trim() || !(t.id in ok)) continue;
      if (!seen.has(p)) {
        writeFileSync(`${file}.patch`, p.endsWith("\n") ? p : p + "\n");
        const v = { applied: git(at, ["apply", "--whitespace=nowarn", resolve(`${file}.patch`)]).status === 0 };
        if (v.applied) {
          const c = spawnSync(bin, ["check", "--json", "--root", at], { encoding: "utf8", maxBuffer: 1 << 29 });
          try {
            const j = JSON.parse(c.stdout);
            v.problems = [...j.problems.filter((q) => q.problem !== "follows"), ...j.syntax_errors.map((e) => ({ problem: "syntax", ...e }))];
          } catch {
            v.failed = (c.stderr || "no answer").slice(0, 200);
          }
        }
        git(at, ["reset", "-q", "--hard"]);
        git(at, ["clean", "-fdxq"]);
        seen.set(p, v);
      }
      appendFileSync(file, JSON.stringify({ task: t.id, run: r, ok: !!ok[t.id], ...seen.get(p) }) + "\n");
    }
    git(bare, ["worktree", "remove", "--force", at]);
  });
}

// Files an agent leaves behind to try things out: at the top, or named for it.
const scratch = (f) => !f.includes("/") || /(^|\/)(tests?|testing|__tests__|src\/test)\/|(^|\/)(test_|repro|debug|verify|check_|demo|example)[^/]*$|(_test|\.test|\.spec|Tests?)\.\w+$/.test(f);

function sum(files) {
  const all = files.flatMap(rows).filter((r) => r.applied && !r.failed), own = all.filter((r) => r.run === "maintainers"), them = all.filter((r) => r.run !== "maintainers");
  const code = (r) => r.problems.some((p) => !scratch(p.file));
  const pct = (xs) => `${xs.filter((r) => !r.ok).length} of ${xs.length} failed (${((100 * xs.filter((r) => !r.ok).length) / (xs.length || 1)).toFixed(1)}%)`;
  console.log(`${them.length} patches by ${new Set(them.map((r) => r.run)).size} agents for ${new Set(them.map((r) => r.task)).size} tasks`);
  console.log(`objects to the project's code:  ${pct(them.filter(code))}`);
  console.log(`objects only to files left behind or tests:  ${pct(them.filter((r) => r.problems.length && !code(r)))}`);
  console.log(`says nothing:  ${pct(them.filter((r) => !r.problems.length))}`);
  console.log(`the maintainers' own fixes: objects to the project's code in ${own.filter(code).length} of ${own.length}`);
}

const [what, ...args] = process.argv.slice(2);
if (what === "run") run(...args);
else if (what === "sum") sum(args);
else throw new Error("run or sum?");
