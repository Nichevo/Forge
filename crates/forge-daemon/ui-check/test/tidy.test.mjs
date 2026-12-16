import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { pickRange, addLearned, taskMarkdown, quoteReply } = load(["pickRange", "addLearned", "taskMarkdown", "quoteReply"]);

test("Shift+click picks the run between two rows, either way", () => {
  const r = (...a) => JSON.stringify(pickRange(...a));
  assert.equal(r([9, 8, 7, 6], 8, 6), "[8,7,6]");
  assert.equal(r([9, 8, 7, 6], 6, 9), "[9,8,7,6]");
  assert.equal(r([9, 8], 3, 8), "[8]");
});

test("a learned line goes at the end of What's been learned", () => {
  const body = "## Key facts\n- a\n\n## What's been learned\n- none yet\n\n## Open questions\n- b\n";
  assert.equal(addLearned(body, "HEIC  breaks uploads"), "## Key facts\n- a\n\n## What's been learned\n- HEIC breaks uploads\n\n## Open questions\n- b\n");
  const two = addLearned(addLearned(body, "one"), "two");
  assert.match(two, /- one\n- two\n\n## Open questions/);
  assert.match(addLearned("", "x"), /## What's been learned\n- x/);
  assert.equal(addLearned("## Key facts\n- a", "y"), "## Key facts\n- a\n\n## What's been learned\n- y\n");
});

test("a task exports as Markdown with who said what", () => {
  const md = taskMarkdown({ id: 4, title: "Slow search", project: "app" },
    [{ who: "you", body: "Why is search slow?" }, { who: "model", body: "It reads every file.", run: { model: "qwen" } }]);
  assert.match(md, /^# #4 Slow search/);
  assert.match(md, /## You\n\nWhy is search slow\?/);
  assert.match(md, /## Answer \(qwen\)\n\nIt reads every file\./);
});

test("a comment quotes the part it is about", () => {
  assert.equal(quoteReply("line one\nline two", "Why?"), "> line one\n> line two\n\nWhy?");
});
