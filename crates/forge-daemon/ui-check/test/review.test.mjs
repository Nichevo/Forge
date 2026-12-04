import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { wordDiff } = load(["wordDiff"]);
const changed = (parts) => Array.from(parts).filter((p) => p.changed).map((p) => p.text);
const whole = (parts) => Array.from(parts).map((p) => p.text).join("");

test("only the words that changed are marked", () => {
  const [a, b] = wordDiff("    let max = 100 * MB;", "    let max = 200 * MB;");
  assert.deepEqual(changed(a), ["100"]);
  assert.deepEqual(changed(b), ["200"]);
  assert.equal(whole(a), "    let max = 100 * MB;");
  assert.equal(whole(b), "    let max = 200 * MB;");
});

test("a run of changed words is marked as one piece", () => {
  const [, b] = wordDiff('if size > max { bail!("too big") }', "if size > max { log_skip(path); return Ok(()) }");
  assert.equal(changed(b).length, 1);
  assert.match(changed(b)[0], /log_skip\(path\); return Ok\(\(\)\)/);
});

test("lines with little in common are left whole", () => {
  assert.equal(wordDiff("import os", "def main(): pass"), null);
  assert.equal(wordDiff("", "x"), null);
});
