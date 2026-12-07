import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { taskDetails, hasDeepParts, isDeep, writeStore, DEEP_PARTS } = load(["taskDetails", "hasDeepParts", "isDeep", "writeStore", "DEEP_PARTS"]);

const queued = {
  id: 154, kind: "task", status: "queued", project: "inbox", title: "What is the likely next OCR change",
  spec: "What is the likely next OCR change for New Zealand?", model: "qwen3.8:27b", sandbox: "shared",
  created_at: "2026-12-07T05:00:00Z", updated_at: "2026-12-07T05:01:00Z", covers: [], wait_for: [],
  minds: 0, handbacks: 0, retries: 0, away: false, bump: false,
};

test("a queued task that has not run still has details to show in Deep", () => {
  const rows = Object.fromEntries(taskDetails(queued, { skill: "research" }));
  assert.equal(rows.Task, "#154 · task · queued");
  assert.equal(rows.Model, "qwen3.8:27b");
  assert.equal(rows["Work kind"], "research");
  assert.match(rows.Python, /shared/);
  assert.match(rows.Created, /2026-12-07T05:00:00Z/);
  // Nothing empty or false is listed.
  for (const k of ["Branch", "Epic", "Waits for", "Starts next", "Handed back", "How it answers"]) assert.equal(rows[k], undefined, k);
});

test("what a task waits for and how it answers are spelled out", () => {
  const rows = Object.fromEntries(taskDetails({ ...queued, after_task: 3, wait_for: [5, 6], minds: 3, bump: true, epic_id: 2, milestone: 0 }, {}));
  assert.equal(rows["Waits for"], "#3, #5, #6");
  assert.equal(rows["How it answers"], "research pair");
  assert.equal(rows["Starts next"], "yes");
  assert.equal(rows.Epic, "#2, milestone 1");
});

test("the switch shows only on a page with something Deep changes", () => {
  const page = (found) => ({ querySelector: (sel) => (assert.equal(sel, DEEP_PARTS), found ? {} : null) });
  assert.equal(hasDeepParts(page(true)), true);
  assert.equal(hasDeepParts(page(false)), false);
  assert.equal(hasDeepParts(null), false);
});

test("a page's own switch wins over the default", () => {
  writeStore("forge-detail-default", "deep");
  assert.equal(isDeep("tasks"), true);
  writeStore("forge-detail:tasks", "simple");
  assert.equal(isDeep("task"), false, "a task page shares the Tasks switch");
  assert.equal(isDeep("models"), true);
});
