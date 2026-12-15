// Bundles entry.js into the window's vendored CodeMirror, with the
// licences of everything in it.
import { build } from "esbuild";
import { readFileSync, writeFileSync, mkdirSync, readdirSync, existsSync } from "node:fs";
import { join } from "node:path";

const out = new URL("../../src/ui/vendor/codemirror/", import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const result = await build({
  entryPoints: ["entry.js"], bundle: true, minify: true, format: "iife", target: "es2020",
  outfile: join(out, "codemirror.js"), legalComments: "none", metafile: true,
});
// One licence file listing every package in the bundle.
const pkgs = new Set();
for (const input of Object.keys(result.metafile.inputs)) {
  const m = input.match(/node_modules\/((?:@[^/]+\/)?[^/]+)/);
  if (m) pkgs.add(m[1]);
}
let text = "Licences of the packages bundled into codemirror.js (built by ui-vendor/codemirror).\n";
for (const p of [...pkgs].sort()) {
  const dir = join("node_modules", p);
  const meta = JSON.parse(readFileSync(join(dir, "package.json"), "utf8"));
  const lic = readdirSync(dir).find((f) => /^licen[cs]e/i.test(f));
  text += `\n==== ${p} ${meta.version} (${meta.license}) ====\n`;
  if (lic && existsSync(join(dir, lic))) text += readFileSync(join(dir, lic), "utf8").trim() + "\n";
}
writeFileSync(join(out, "LICENSES.txt"), text);
console.log("built", [...pkgs].length, "packages");
