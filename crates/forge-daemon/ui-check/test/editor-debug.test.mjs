import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const plain = (x) => JSON.parse(JSON.stringify(x));
const { parseEnvLines, envLines, relInFolder, cleanLines, stopWords, lineStarts } =
  load(["parseEnvLines", "envLines", "relInFolder", "cleanLines", "stopWords", "lineStarts"]);

test("environment lines become pairs and back", () => {
  const pairs = parseEnvLines("DEBUG=1\n# a note\n\nCITY = Auckland\nbad line\n=x\nURL=a=b");
  assert.deepEqual(plain(pairs), [["DEBUG", "1"], ["CITY", "Auckland"], ["URL", "a=b"]]);
  assert.equal(envLines(pairs), "DEBUG=1\nCITY=Auckland\nURL=a=b");
});

test("debugger paths map into the open folder, Windows ones too", () => {
  assert.equal(relInFolder("/w/proj", "/w/proj/src/a.py"), "src/a.py");
  assert.equal(relInFolder("/w/proj", "/usr/lib/python3/json/__init__.py"), null);
  assert.equal(relInFolder("/w/proj", "/w/project/a.py"), null);
  assert.equal(relInFolder("D:\\Code\\Weather", "d:\\code\\weather\\fetch.py"), "fetch.py");
});

test("breakpoint lines are tidied and line starts found", () => {
  assert.deepEqual(plain(cleanLines([7, "3", 7, 0, -2, 1.5])), [3, 7]);
  assert.deepEqual(plain(lineStarts("ab\ncd\n")), [0, 3, 6]);
});

test("stops are said in words", () => {
  assert.equal(stopWords({ seq: 1, line: 4, why: "breakpoint" }), "Stopped at a breakpoint, line 4");
  assert.equal(stopWords({ seq: 2, line: 5, why: "step" }), "Stopped at line 5");
  assert.match(stopWords({ seq: 3, line: 9, why: "error: ZeroDivisionError: division by zero" }), /error at line 9: ZeroDivisionError/);
  assert.match(stopWords({ done: true }), /Finished/);
});
