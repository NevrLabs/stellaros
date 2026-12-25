// Checks every Mermaid diagram in the given files. Needs: npm i mermaid jsdom
import { JSDOM } from "jsdom"; import fs from "node:fs";
const w = new JSDOM("").window; globalThis.window = w; globalThis.document = w.document;
const mermaid = (await import("mermaid")).default;
for (const f of process.argv.slice(2)) { let i = 0;
  for (const m of fs.readFileSync(f, "utf8").matchAll(/```mermaid\n([\s\S]*?)```/g)) { i++;
    try { const r = await mermaid.parse(m[1]); console.log(f, i, r.diagramType, "ok"); }
    catch (e) { console.log(f, i, "BAD", String(e).slice(0, 400)); } } }
