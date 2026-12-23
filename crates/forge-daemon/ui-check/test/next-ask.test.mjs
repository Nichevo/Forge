import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { lastRunOf } = load(["lastRunOf"]);

test("a suggestion follows the last answer, not a pair's turn or a note", () => {
  const conv = [
    { who: "you", body: "ask" },
    { who: "model", run: { run_id: 4 } },
    { who: "you", body: "and?" },
    { who: "model", run: { run_id: 7 } },
    { who: "pair", run: { run_id: 9 } },
    { who: "forge", body: "Worth remembering?" },
  ];
  assert.equal(lastRunOf(conv), 7);
  assert.equal(lastRunOf(conv.slice(0, 1)), null);
  assert.equal(lastRunOf([]), null);
});
