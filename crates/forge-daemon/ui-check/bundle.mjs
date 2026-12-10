// Joins src/ui/js/*.js in name order into build/app.js, the same text the
// service serves as /app.js, so the linter sees one script as the browser does.
import { readdirSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { join, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
export const jsDir = join(here, "..", "src", "ui", "js");

export function scriptFiles() {
  return readdirSync(jsDir).filter((n) => n.endsWith(".js")).sort();
}

export function bundle(files = scriptFiles()) {
  return files.map((n) => readFileSync(join(jsDir, n), "utf8")).join("");
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  mkdirSync(join(here, "build"), { recursive: true });
  writeFileSync(join(here, "build", "app.js"), bundle());
  // The diagram frame's own script, linted on its own.
  writeFileSync(join(here, "build", "diagram.js"), readFileSync(join(jsDir, "..", "diagram.js"), "utf8"));
  // And the Terminal panel's screen.
  writeFileSync(join(here, "build", "terminal-frame.js"), readFileSync(join(jsDir, "..", "terminal-frame.js"), "utf8"));
}
