import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const plain = (x) => JSON.parse(JSON.stringify(x));
const { outlineOf, codeDiffLines, completeHere } = load(["outlineOf", "codeDiffLines", "completeHere"]);

test("the outline finds Python functions and classes by indentation", () => {
  const py = "import os\nclass Shop:\n    def add(self):\n        pass\n\nasync def fetch(url):\n    return 1\n";
  assert.deepEqual(plain(outlineOf(py, "python")), [
    { name: "Shop", kind: "class", line: 2, depth: 0 },
    { name: "add", kind: "def", line: 3, depth: 1 },
    { name: "fetch", kind: "def", line: 6, depth: 0 },
  ]);
});

test("the outline finds Rust items, impls included", () => {
  const rs = "pub struct A;\nimpl Display for A {\n    pub fn fmt(&self) {}\n}\npub(crate) async fn run() {}\n";
  const names = outlineOf(rs, "rust").map((x) => x.kind + " " + x.name);
  assert.deepEqual(plain(names), ["struct A", "impl Display for A", "fn fmt", "fn run"]);
  assert.equal(outlineOf("x = 1", "markdown").length, 0);
});

test("diff lines get their kind", () => {
  const kinds = codeDiffLines("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+new\n same").map((l) => l.kind);
  assert.deepEqual(plain(kinds), ["meta", "meta", "meta", "hunk", "del", "add", "same"]);
});

test("completions only at the end of a line or before closing brackets", () => {
  assert.equal(completeHere("    total = ", 12), true);
  assert.equal(completeHere("print()", 6), true);
  assert.equal(completeHere("print(x)", 3), false);
  assert.equal(completeHere("   ", 3), false);
});

test("a change on disk is shown as whole lines replaced", () => {
  const { wholeLines, textChange } = load(["wholeLines", "textChange"]);
  const a = "a\nprint(highs)\nz\n", b = "a\nprint(f\"{highs}\")\nz\n";
  const c = wholeLines(a, b, textChange(a, b));
  assert.equal(a.slice(c.from, c.to), "print(highs)");
  assert.equal(c.insert, "print(f\"{highs}\")");
  assert.equal(a.slice(0, c.from) + c.insert + a.slice(c.to), b);
});
