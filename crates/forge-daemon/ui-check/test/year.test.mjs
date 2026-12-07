import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { yearWeeks, yearLevel } = load(["yearWeeks", "yearLevel"]);

test("the year is laid out in Monday-first weeks up to today", () => {
  // 2026-12-02 is a Wednesday: its week starts with two blank days.
  const w = yearWeeks("2026-12-02", "2026-12-08", { "2026-12-07": { runs: 4, done: 3, failed: 1, minutes: 20 } });
  assert.equal(w.length, 2);
  assert.equal(w[0][0], null);
  assert.equal(w[0][1], null);
  assert.equal(w[0][2].day, "2026-12-02");
  assert.equal(w[1][0].day, "2026-12-07");
  assert.equal(w[1][0].runs, 4);
  assert.equal(w[1].length, 2);
});

test("darker squares for busier days", () => {
  assert.deepEqual([0, 1, 2, 3, 5, 6, 10, 11, 40].map(yearLevel), [0, 1, 1, 2, 2, 3, 3, 4, 4]);
});
