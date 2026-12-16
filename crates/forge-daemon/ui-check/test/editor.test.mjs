import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const plain = (x) => JSON.parse(JSON.stringify(x));
const { fileUri, normUris, cellAt, ruffToLsp, textChange, joinPath, baseName } =
  load(["fileUri", "normUris", "cellAt", "ruffToLsp", "textChange", "joinPath", "baseName"]);

test("file URIs use one spelling of a Windows drive, both ways", () => {
  assert.equal(fileUri("D:\\code\\my tool\\a.py"), "file:///d:/code/my%20tool/a.py");
  assert.equal(fileUri("/home/me/x.rs"), "file:///home/me/x.rs");
  assert.equal(normUris('{"uri":"file:///D%3A/code/a.py","b":"file:///d:/x"}'), '{"uri":"file:///d:/code/a.py","b":"file:///d:/x"}');
  assert.equal(normUris("file:///D:/code"), "file:///d:/code");
});

test("paths join with the folder's own separator", () => {
  assert.equal(joinPath("D:\\code\\", "src/a.py"), "D:\\code\\src\\a.py");
  assert.equal(joinPath("/home/me", "src/a.py"), "/home/me/src/a.py");
  assert.equal(baseName("D:\\code\\tool"), "tool");
});

test("a cell runs from its # %% marker to the next", () => {
  const lines = ["import os", "# %% Fetch", "a = 1", "b = 2", "# %%  Daily highs", "print(a)"];
  const c = cellAt(lines, 3);
  assert.equal(c.name, "Fetch");
  assert.equal(c.code, "# %% Fetch\na = 1\nb = 2");
  assert.equal(c.next, 5);
  const last = cellAt(lines, 6);
  assert.equal(last.name, "Daily highs");
  assert.equal(last.next, null);
  const top = cellAt(lines, 1);
  assert.equal(top.code, "import os");
  // No markers: the whole file.
  assert.equal(cellAt(["x = 1", "y = 2"], 2).code, "x = 1\ny = 2");
});

test("ruff's findings become 0-based language-server diagnostics", () => {
  const [d] = ruffToLsp([{ code: "F401", message: "`os` imported but unused", line: 1, col: 8, end_line: 1, end_col: 10 }]);
  assert.deepEqual(plain(d.range), { start: { line: 0, character: 7 }, end: { line: 0, character: 9 } });
  assert.equal(d.source, "ruff");
  assert.equal(d.severity, 2);
  assert.equal(ruffToLsp(null).length, 0);
});

test("a tidy changes only what differs", () => {
  assert.deepEqual(plain(textChange("a = 1\nb=2\n", "a = 1\nb = 2\n")), { from: 7, to: 8, insert: " = " });
  assert.deepEqual(plain(textChange("same", "same")), { from: 4, to: 4, insert: "" });
});
