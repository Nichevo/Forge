import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { guessKind, splitGoal, moveBox, matchesSearch } = load(["guessKind", "splitGoal", "moveBox", "matchesSearch"]);
const kind = (t) => guessKind(t).kind;

test("a short question with nothing to reach is answered now", () => {
  assert.equal(kind("What does HTTP 409 mean?"), "quick");
  assert.equal(kind("why do pandas merges drop rows"), "quick");
  assert.equal(kind("Explain the difference between a mutex and a semaphore"), "quick");
});

test("a question about your files, the PC or the web is a task", () => {
  assert.equal(kind("Why is my D: drive nearly full?"), "task");
  assert.equal(kind("What's in D:\\Expenses\\receipts.pdf?"), "task");
  assert.equal(kind("What is the latest Ollama release?"), "task");
  assert.equal(kind("Tidy old branches in budget-tool"), "task");
});

test("saying when it repeats makes a schedule", () => {
  assert.equal(kind("every weekday at 7am get me the Ollama news"), "schedule");
  assert.equal(kind("Check disk space each morning and tell me if it's over 90%"), "schedule");
  assert.equal(kind("Daily: summarise my inbox"), "schedule");
});

test("asking to be reminded keeps a note, unless it repeats or is a question", () => {
  assert.equal(kind("When the design is done, remind me about the tests"), "remind");
  assert.equal(kind("Remind me to renew the domain tomorrow at 9am"), "remind");
  assert.equal(kind("don’t let me forget the backups next time"), "remind");
  assert.equal(kind("Remind me every Monday to water the plants"), "schedule");
  assert.equal(kind("Remind me what a monad is"), "task");
  assert.equal(kind("Remind me how git rebase works?"), "quick");
});

test("a big build or a long list of parts is an epic", () => {
  assert.equal(kind("Build me a recipe app with search and a shopping list"), "epic");
  assert.equal(kind("Do these:\n- one\n- two\n- three\n- four"), "epic");
  assert.equal(kind("x".repeat(700)), "epic");
});

test("an empty box has no guess to explain", () => {
  assert.deepEqual({ ...guessKind("  ") }, { kind: "task", why: "" });
});

test("an epic's goal is the first line and the rest its notes", () => {
  assert.deepEqual({ ...splitGoal("A recipe app\nWith search\nAnd a list") }, { goal: "A recipe app", notes: "With search\nAnd a list" });
  const long = splitGoal("word ".repeat(60));
  assert.ok(long.goal.length <= 141 && long.goal.endsWith("…"));
  assert.equal(long.notes, "word ".repeat(60).trim());
});

test("boxes move one place, and not past either end", () => {
  assert.deepEqual([...moveBox(["a", "b", "c"], "b", -1)], ["b", "a", "c"]);
  assert.deepEqual([...moveBox(["a", "b", "c"], "c", 1)], ["a", "b", "c"]);
  assert.deepEqual([...moveBox(["a", "b", "c"], "x", 1)], ["a", "b", "c"]);
});

test("task search matches every word in the title, id, project or role", () => {
  const t = { id: 42, title: "Add CSV export", project: "shop-site", role: "coder" };
  assert.ok(matchesSearch(t, ""));
  assert.ok(matchesSearch(t, "#42"));
  assert.ok(matchesSearch(t, "csv shop"));
  assert.ok(!matchesSearch(t, "csv importer"));
});
