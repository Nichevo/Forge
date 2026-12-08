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
