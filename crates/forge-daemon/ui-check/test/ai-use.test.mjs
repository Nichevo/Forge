import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { aiMoney, hm, kwh } = load(["aiMoney", "hm", "kwh"]);

test("AI use costs show cents under a dollar", () => {
  assert.equal(aiMoney(0.68, "NZD"), "68c");
  assert.equal(aiMoney(0.012, "NZD"), "1.2c");
  assert.equal(aiMoney(4.1, "NZD"), "$4.10 NZD");
  assert.equal(aiMoney(null), "–");
});

test("AI time and power read plainly", () => {
  assert.equal(hm(40 * 60), "40 min");
  assert.equal(hm(5 * 3600 + 12 * 60), "5 h 12 min");
  assert.equal(kwh(2290), "2.29 kWh");
  assert.equal(kwh(42.4), "42 Wh");
  assert.equal(kwh(0), "–");
});

test("an idle loaded model says when Ollama lets it go", () => {
  const { freesIn } = load(["freesIn"]);
  const now = Date.parse("2026-12-08T08:00:00Z");
  assert.equal(freesIn("2026-12-08T08:04:00Z", now), "Loaded, idle — frees in 4 min");
  assert.equal(freesIn("2026-12-08T08:00:30Z", now), "Loaded, idle — frees in under a minute");
  assert.equal(freesIn("2026-12-08T09:30:00Z", now), "Loaded, idle — frees in 1 h 30 min");
  assert.equal(freesIn("2318-01-01T00:00:00Z", now), "Loaded, idle — stays until freed");
  assert.equal(freesIn(null, now), "Loaded, idle");
});
