import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { fuzzyScore, fuzzyFind, taskSpec, testFileFor } = load(["fuzzyScore", "fuzzyFind", "taskSpec", "testFileFor"]);

test("jumping to a file matches letters in order, file names first", () => {
  assert.equal(fuzzyScore("xyz", "src/app.py"), -1);
  assert.ok(fuzzyScore("app", "src/app.py") > fuzzyScore("app", "src/apply/other.py"));
  const files = ["src/fetch.py", "tests/test_fetch.py", "README.md", "src/feature_flags.py"];
  assert.equal(fuzzyFind("fetch", files, 5)[0], "src/fetch.py");
  assert.equal(fuzzyFind("tfe", files, 5)[0], "tests/test_fetch.py");
  assert.equal(fuzzyFind("", files, 2).length, 2);
});

test("a task from the Code page carries the file, lines, code and note", () => {
  const s = taskSpec("src/a.py", 3, 5, "x = 1", "make it faster");
  assert.ok(s.startsWith("make it faster\n\nIn `src/a.py`, lines 3-5"));
  assert.ok(s.includes("```\nx = 1\n```"));
  assert.ok(taskSpec("a.py", 2, 2, "y", "").startsWith("In `a.py`, line 2 "));
});

test("tests for a Python file go in tests/test_<name>.py", () => {
  assert.equal(testFileFor("src/fetch.py"), "tests/test_fetch.py");
  assert.equal(testFileFor("test_x.py"), "tests/test_x.py");
});
