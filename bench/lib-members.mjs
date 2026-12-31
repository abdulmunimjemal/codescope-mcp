// Writes src/lib_members.txt: what the built-in types and globals offer, per the TypeScript library.
import { createRequire } from "node:module";
import fs from "node:fs";
const ts = createRequire(process.env.TS_FROM ?? import.meta.url)("typescript");
const f = "/virtual.ts";
const inst = { Array: "any[]", Tuple: "any[]", Str: "string", Map: "Map<any, any>", Set: "Set<any>", Promise: "Promise<any>" };
const stat = ["Object", "Math", "JSON", "Array", "Promise", "Number", "String", "Reflect", "Symbol", "Date", "Boolean", "RegExp", "Map", "Set", "Error", "BigInt", "Atomics", "Intl", "ArrayBuffer", "Uint8Array", "URL", "Proxy"];
const text = Object.entries(inst).map(([k, t]) => `declare const i_${k}: ${t};`).join("\n") + "\n" + stat.map((s) => `const s_${s} = ${s};`).join("\n");
const o = { target: ts.ScriptTarget.ESNext, lib: ["lib.esnext.full.d.ts"], strict: true, types: ["node"] };
const h = ts.createCompilerHost(o), get = h.getSourceFile.bind(h);
h.getSourceFile = (n, ...a) => (n === f ? ts.createSourceFile(n, text, ts.ScriptTarget.ESNext, true) : get(n, ...a));
const p = ts.createProgram([f], o, h), c = p.getTypeChecker(), out = [];
for (const s of p.getSourceFile(f).statements) {
  const d = s.declarationList.declarations[0];
  const names = c.getPropertiesOfType(c.getApparentType(c.getTypeAtLocation(d.name))).map((x) => x.name).filter((n) => /^[A-Za-z_$][\w$]*$/.test(n));
  if (names.length) out.push([d.name.text, ...new Set(names)].join(" "));
}
fs.writeFileSync(new URL("../src/lib_members.txt", import.meta.url), out.join("\n") + "\n");
console.log(out.map((l) => l.split(" ").length - 1 + " " + l.split(" ")[0]).join(", "));
