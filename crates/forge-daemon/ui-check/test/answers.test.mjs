import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { trailSummary, livePresent, stepRow, stepTarget, thoughtOf, ringTone, readerParts, quoteReplyInto } =
  load(["trailSummary", "livePresent", "stepRow", "stepTarget", "thoughtOf", "ringTone", "readerParts", "quoteReplyInto"]);

test("the folded line says what it did in plain words, counting repeats", () => {
  assert.equal(trailSummary(["web_search", "web_fetch", "web_fetch", "run_command", "web_fetch", "run_command"]),
    "Searched the web, read 3 pages, ran 2 commands");
  assert.equal(trailSummary(["update_checklist"]), "");
  assert.equal(trailSummary(["odd_tool"]), "Used odd_tool");
  assert.match(trailSummary(["web_search", "web_fetch", "read_file", "write_file", "run_command", "git", "recall"]), / and 2 more$/);
});

test("the live line counts the same tool called in a row", () => {
  assert.equal(livePresent(["web_search", "web_fetch", "web_fetch", "web_fetch"]), "Reading 3 pages…");
  assert.equal(livePresent(["web_fetch", "web_search"]), "Searching the web…");
  assert.equal(livePresent(["mystery"]), "Working with mystery…");
  assert.equal(livePresent([]), "");
});

test("a step row reads its target from whole or cut-short arguments", () => {
  const r = stepRow({ name: "web_fetch", args: '{"url":"https://www.example.org/a/b?x=1"}' });
  assert.equal(r.verb, "Read");
  assert.equal(r.target, "example.org/a/b");
  assert.equal(r.link, "https://www.example.org/a/b?x=1");
  // Arguments are kept to 200 characters, so they may not be whole JSON.
  assert.equal(stepTarget("web_search", '{"query":"rtx 5090 power limit tokens per wa…'), "rtx 5090 power limit tokens per wa…");
  assert.equal(stepRow({ name: "run_command", args: '{"command":"nvidia-smi -q"}' }).target, "nvidia-smi -q");
  assert.equal(stepRow({ name: "run_command", args: "" }).target, "");
});

test("thinking kept in an answer is found for the Deep row", () => {
  assert.equal(thoughtOf("<think> first  check\nthe docs</think>Answer"), "first check the docs");
  assert.equal(thoughtOf("No thinking here"), "");
});

test("the ring turns amber at 60% and red at 75%", () => {
  assert.equal(ringTone(40), "ok");
  assert.equal(ringTone(60), "warn");
  assert.equal(ringTone(75), "bad");
});

test("the reader takes the question that asked for an answer, without thinking", () => {
  const conv = [
    { who: "you", kind: "ask", body: "First question" },
    { who: "model", body: "First answer" },
    { who: "you", kind: "message", body: "Follow-up?" },
    { who: "model", body: "<think>hmm</think>Second answer", run: { model: "qwen" } },
  ];
  const p = readerParts(conv, 3);
  assert.equal(p.ask, "Follow-up?");
  assert.equal(p.body, "Second answer");
  assert.equal(p.model, "qwen");
  assert.equal(readerParts(conv, 1).ask, "First question");
});

test("reply with quote goes under what was already typed", () => {
  assert.equal(quoteReplyInto("", "two\nlines"), "> two\n> lines\n\n");
  assert.equal(quoteReplyInto("Also:  ", "x"), "Also:\n\n> x\n\n");
});
