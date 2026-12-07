import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { pairTurnLabel, pairPoints, pairsNotes } = load(["pairTurnLabel", "pairPoints", "pairsNotes"]);

test("a research pair's turns are named as the debate names them", () => {
  assert.equal(pairTurnLabel("A", 1), "Draft");
  assert.equal(pairTurnLabel("A", 3), "Revision 2");
  assert.equal(pairTurnLabel("B", 2), "Review 2");
});

test("the chart plots only finished turns' %, and marks the one being written", () => {
  const pts = pairPoints([
    { who: "A", round: 1, status: "done", percent: 78, task_id: 5 },
    { who: "B", round: 1, status: "done", percent: null, task_id: 6 },
    { who: "A", round: 2, status: "running", percent: null, task_id: 7 },
  ]);
  assert.deepEqual(pts.map((p) => p.percent), [78, null, null]);
  assert.deepEqual(pts.map((p) => p.going), [false, false, true]);
  assert.equal(pts[2].label, "Revision 1");
});

test("the notes name the quickest pair, ones that rarely agree, and near twins that score lower", () => {
  const rows = [
    { drafter: "q", reviewer: "g", runs: 5, agreed: 5, rounds_to_agree: 2.5, score: 8.1, distance: 46 },
    { drafter: "q", reviewer: "q-a3b", runs: 4, agreed: 4, rounds_to_agree: 1.3, score: 7.2, distance: 12 },
    { drafter: "m", reviewer: "d", runs: 6, agreed: 2, rounds_to_agree: 3.5, score: 7.9, distance: 80 },
  ];
  const notes = pairsNotes(rows, 25);
  assert.match(notes[0], /q → q-a3b agrees quickest, in 1.3 rounds/);
  assert.ok(notes.some((n) => /m → d agreed only 2 of 6/.test(n)));
  assert.ok(notes.some((n) => /q and q-a3b are near twins/.test(n)));
});
