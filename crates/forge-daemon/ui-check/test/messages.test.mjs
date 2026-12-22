import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { jsDir, scriptFiles } from "../bundle.mjs";

// The arguments of each act(...) call in a script: act(fn, message).
function actCalls(src) {
  const calls = [];
  for (const m of src.matchAll(/\bact\(/g)) {
    const args = [""];
    let depth = 1, quote = "";
    for (let i = m.index + m[0].length; i < src.length; i++) {
      const c = src[i];
      if (quote) {
        if (c === "\\") { args[args.length - 1] += c + src[++i]; continue; }
        if (c === quote) quote = "";
      } else if ("\"'`".includes(c)) quote = c;
      else if ("([{".includes(c)) depth++;
      else if (")]}".includes(c) && --depth === 0) break;
      else if (c === "," && depth === 1) { args.push(""); continue; }
      args[args.length - 1] += c;
    }
    calls.push({ line: src.slice(0, m.index).split("\n").length, args: args.map((a) => a.trim()) });
  }
  return calls;
}

test("what a switch says is worked out when it is used, not when it is drawn", () => {
  // `act(save, box.checked ? "On" : "Off")` reads the box while the page is
  // drawn, so ticking it said "Off". Pass a function: () => box.checked ? ...
  const early = [];
  for (const name of scriptFiles()) {
    for (const { line, args } of actCalls(readFileSync(join(jsDir, name), "utf8"))) {
      const say = args[1] || "";
      // e.target / ev.target: made inside the event, so it is the new value.
      if (/^(\(\w*\)|\w+) =>/.test(say) || /\bev?\.target\b/.test(say)) continue;
      if (/\.(checked|value)\b/.test(say)) early.push(name + ":" + line + " " + say.slice(0, 60));
    }
  }
  assert.deepEqual(early, []);
});

test("the message check finds the mistake it is for", () => {
  const [bad] = actCalls('box.onchange = act(() => api("POST", "/x, y", { on: box.checked }), box.checked ? "On" : "Off");');
  assert.equal(bad.args[1], 'box.checked ? "On" : "Off"');
});
