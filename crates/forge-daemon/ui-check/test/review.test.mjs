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

test("file:line places are found in answers", () => {
  const { fileLinePieces } = load(["fileLinePieces"]);
  const places = (t) => Array.from(fileLinePieces(t)).filter((p) => typeof p !== "string").map((p) => `${p.file}@${p.line}`);
  assert.deepEqual(places("See src/importer.py:42 and (app.rs:10:5)."), ["src/importer.py@42", "app.rs@10"]);
  assert.deepEqual(places("At .\\src\\main.rs:7, it fails"), ["src/main.rs@7"]);
  assert.deepEqual(places("At 10:30 we met; version 1.2:3 and http://x.io:80"), []);
  assert.equal(Array.from(fileLinePieces("plain")).join(""), "plain");
});
