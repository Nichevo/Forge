import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { strokeFrom, strokeBox, thinStroke, badgeAt, drawSize, pastedPictures, pictureWords } =
  load(["strokeFrom", "strokeBox", "thinStroke", "badgeAt", "drawSize", "pastedPictures", "pictureWords"]);
const near = (a, b, by = 1e-9) => assert.ok(Math.abs(a - b) <= by, `${a} is not ${b}`);

test("a press without a drag draws a round ring there, inside the picture", () => {
  // Twice as wide as tall: half as much across as down is a circle.
  const ring = strokeFrom([{ x: 0.5, y: 0.5 }, { x: 0.501, y: 0.5 }], 2);
  const b = strokeBox(ring);
  near(b.w * 2, b.h, 0.01);
  near(b.x + b.w / 2, 0.5, 0.005);
  near(b.y + b.h / 2, 0.5, 0.005);
  const corner = strokeBox(strokeFrom([{ x: 0, y: 1 }], 1));
  assert.ok(corner.x >= 0 && corner.y + corner.h <= 1);
});

test("a drawn stroke stays as drawn, with fewer points when it is long", () => {
  const line = Array.from({ length: 1000 }, (_, i) => ({ x: i / 999, y: 0.3 }));
  const kept = strokeFrom(line, 1);
  assert.equal(kept.length, 160);
  assert.deepEqual({ ...kept[0] }, { x: 0, y: 0.3 });
  assert.deepEqual({ ...kept[159] }, { x: 1, y: 0.3 });
  const short = line.slice(0, 40);
  assert.equal(thinStroke(short), short);
});

test("a number sits at the upper left of its mark and never off the picture", () => {
  const at = badgeAt([{ x: 0.5, y: 0.8 }, { x: 0.2, y: 0.3 }, { x: 0.9, y: 0.9 }], 10, 1000, 500);
  assert.deepEqual({ ...at }, { x: 200, y: 150 });
  assert.deepEqual({ ...badgeAt([{ x: 0, y: 0 }, { x: 1, y: 1 }], 10, 1000, 500) }, { x: 12, y: 12 });
  assert.deepEqual({ ...badgeAt([{ x: 1, y: 1 }], 10, 1000, 500) }, { x: 988, y: 488 });
});

test("a small picture is drawn larger and a huge one smaller, in proportion", () => {
  assert.deepEqual({ ...drawSize(300, 200) }, { width: 1000, height: 667 });
  assert.deepEqual({ ...drawSize(1600, 900) }, { width: 1600, height: 900 });
  assert.deepEqual({ ...drawSize(5120, 2880) }, { width: 2560, height: 1440 });
});

test("cells copied from a spreadsheet are pasted as text, not as a picture", () => {
  const paste = (text) => ({ clipboardData: {
    getData: () => text,
    items: [{ kind: "file", type: "image/png", getAsFile: () => "picture" }, { kind: "string", type: "text/html" }],
  } });
  assert.deepEqual([...pastedPictures(paste(""))], ["picture"]);
  assert.deepEqual([...pastedPictures(paste("a\tb"))], []);
  assert.deepEqual([...pastedPictures({})], []);
});

test("a picture with no words asks for what it shows, or for each mark", () => {
  assert.match(pictureWords([{ name: "snip-1" }]), /^What does this picture show/);
  assert.match(pictureWords([{ name: "snip-1" }, { name: "snip-2", marks: [{ note: "?" }] }]), /numbered marks/);
});
