import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { wavBytes, spokenWords } = load(["wavBytes", "spokenWords"]);

test("a recording becomes a 16-bit mono WAV", () => {
  const b = wavBytes([new Float32Array([0, 1, -1]), new Float32Array([0.5])], 16000);
  const v = new DataView(b.buffer);
  assert.equal(String.fromCharCode(...b.slice(0, 4)), "RIFF");
  assert.equal(String.fromCharCode(...b.slice(8, 12)), "WAVE");
  assert.equal(v.getUint32(24, true), 16000);
  assert.equal(v.getUint32(40, true), 8);
  assert.equal(b.length, 52);
  assert.equal(v.getInt16(46, true), 32767);
  assert.equal(v.getInt16(48, true), -32768);
});

test("an answer is read without code, maths or markup", () => {
  assert.equal(spokenWords("# Result\n**Done.** See [the docs](http://x).\n```\ncode\n```\n- one"),
    "Result Done. See the docs. (code left out) one");
});
