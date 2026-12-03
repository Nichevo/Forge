import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { planFromText, planWaitWords, money, ago, shortModel, STATUS_WORDS } =
  load(["planFromText", "planWaitWords", "money", "ago", "shortModel", "STATUS_WORDS"]);

test("a plan is read out of a fenced JSON answer, keeping the words around it", () => {
  const text = 'Here is the plan.\n```json\n{"tasks":[{"title":"Write it"}],"questions":[]}\n```\nShout if it looks wrong.';
  const p = planFromText(text);
  assert.equal(p.before, "Here is the plan.");
  assert.equal(p.after, "Shout if it looks wrong.");
  assert.equal(p.plan.tasks[0].title, "Write it");
});

test("text that is not a plan is left alone", () => {
  assert.equal(planFromText("No braces here"), null);
  assert.equal(planFromText('{"answer": 42}'), null);
  assert.equal(planFromText("{ not json }"), null);
});

test("an epic plan's wait says what is asked of you", () => {
  assert.equal(planWaitWords({ steps: 1, questions: 0 }), "Approve 1 step");
  assert.equal(planWaitWords({ steps: 4, questions: 2 }), "2 questions to answer, then approve 4 steps");
});

test("money shows more digits for small amounts", () => {
  assert.equal(money(12.5, "NZD"), "NZD 12.50");
  assert.equal(money(0.042, ""), "0.042");
  assert.equal(money(0.00042, "NZD"), "NZD 0.00042");
  assert.equal(money(null, "NZD"), "–");
});

test("times read as how long ago", () => {
  const before = (s) => new Date(Date.now() - s * 1000).toISOString();
  assert.equal(ago(before(5)), "just now");
  assert.equal(ago(before(300)), "5 min ago");
  assert.equal(ago(before(7300)), "2 h ago");
  assert.equal(ago(before(3 * 86400 + 5)), "3 d ago");
  assert.equal(ago(""), "");
});

test("model names are shortened for small spaces", () => {
  assert.equal(shortModel("claude-sonnet-4-5"), "sonnet 4.5");
  assert.equal(shortModel("qwen3:32b"), "qwen3:32b");
});

test("statuses read as who the task waits on", () => {
  assert.equal(STATUS_WORDS.waiting, "waiting for you");
  assert.equal(STATUS_WORDS["handed-back"], "will try again");
});
