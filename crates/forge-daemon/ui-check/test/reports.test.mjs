import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { linkName, urlPieces } = load(["linkName", "urlPieces"]);

test("web links get a short name", () => {
  assert.equal(linkName("https://github.com/ggml-org/llama.cpp/releases/tag/b13104"), "github.com · tag/b13104");
  assert.equal(linkName("https://www.benchlm.ai/"), "benchlm.ai");
  assert.equal(linkName("not a url"), "not a url");
});

test("bare web addresses are found, without the full stop after them", () => {
  const parts = JSON.parse(JSON.stringify(urlPieces("See https://github.com/ollama/ollama/releases. Then (https://benchlm.ai/model-updates) too")));
  assert.deepEqual(parts, [
    "See ",
    { url: "https://github.com/ollama/ollama/releases" },
    ". Then (",
    { url: "https://benchlm.ai/model-updates" },
    ") too",
  ]);
  assert.deepEqual(JSON.parse(JSON.stringify(urlPieces("no links here"))), ["no links here"]);
});
