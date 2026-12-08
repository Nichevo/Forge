import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { load } from "./load.mjs";
import { jsDir, scriptFiles } from "../bundle.mjs";

const { childList, refill } = load(["childList", "refill"]);

// A stand-in element: anything with a nodeType counts as one.
const el = (name) => ({ nodeType: 1, name });

test("lists of rows are flattened and empty parts are left out", () => {
  const a = el("a"), b = el("b"), c = el("c");
  assert.deepEqual(childList([null, null, [a, [b]], undefined, false, c]), [a, b, c]);
});

test("numbers, zero and words become text, elements stay elements", () => {
  const a = el("a");
  assert.deepEqual(childList(["Run ", 0, a, 12, true]), ["Run ", "0", a, "12", "true"]);
});

test("refill gives the element the cleaned list, not \"null\" or \"[object HTMLDivElement]\"", () => {
  // The notification history passed (offer, quiet, rows) where offer and
  // quiet were null and rows a list: the page showed nullnull[object HTMLDivElement],...
  let got = null;
  const box = { replaceChildren: (...xs) => { got = xs; } };
  const rows = [el("row1"), el("row2")];
  assert.equal(refill(box, el("head"), null, null, rows), box);
  assert.deepEqual(got.map((x) => x.name ?? x), ["head", "row1", "row2"]);
  assert.ok(!got.some((x) => typeof x === "string"), "nothing turned into text");
});

test("the window's pages use refill(), never replaceChildren() with children", () => {
  for (const name of scriptFiles()) {
    const lines = readFileSync(join(jsDir, name), "utf8").split("\n");
    lines.forEach((line, i) => {
      if (line.trim().startsWith("//")) return;
      if (/\.replaceChildren\((?!\))/.test(line) && !/replaceChildren\(\.\.\.childList\(/.test(line))
        assert.fail(`${name}:${i + 1} calls replaceChildren() with children; use refill(el, ...) so null and lists of rows show properly`);
    });
  }
});
