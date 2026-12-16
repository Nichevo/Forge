import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { noteGist, askOutcomeWords, keyFacts } = load(["noteGist", "askOutcomeWords", "keyFacts"]);

test("a folded note shows its first line, cut short", () => {
  assert.equal(noteGist("Use a temp file\nthen rename it"), "Use a temp file");
  assert.equal(noteGist("abcdefghij", 6), "abcde…");
  assert.equal(noteGist(""), "");
});

test("each ask says what became of it", () => {
  assert.equal(askOutcomeWords({ outcome: "kept" }), "kept");
  assert.equal(askOutcomeWords({ outcome: "task", task_id: 12 }), "task #12");
  assert.equal(askOutcomeWords({ outcome: "", code: "x = 1" }), "not kept");
  assert.equal(askOutcomeWords({ outcome: "" }), "");
});

test("the side panel shows only the summary's Key facts", () => {
  const body = "## Key facts\n- Run with make serve\n\n## What's been learned\n- HEIC breaks uploads\n";
  assert.equal(keyFacts(body), "- Run with make serve");
  assert.equal(keyFacts("- just a list"), "- just a list");
});
