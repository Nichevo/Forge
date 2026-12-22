import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

// The editor with one open file and a stand-in for the service: each save
// waits until the test lets it through.
function open(text) {
  const w = load(["ed", "saveCodeFile", "closeCodeFile", "saveOpenFiles", "stand"], `
    var sent = [], left = 0, answer = { result: "saved" };
    var stand = { sent, asked: () => left, says: (a) => { answer = a; } };
    api = (method, path, body) => path === "/api/editor/file" && method === "POST"
      ? new Promise((ok) => sent.push({ body, ok: () => ok({ hash: "h" + sent.length, ...answer }) }))
      : Promise.resolve({});
    drawCodeTabs = drawCodeBanner = drawCodeEditor = drawCodeHead = notesMoved = toast = () => {};
    confirm = () => { left++; return false; };`);
  const f = { rel: "a.txt", folder: "/one", hash: "h0", language: "", saved: false, saving: null, ruff: [], text };
  f.view = { state: { doc: { toString: () => f.text } }, destroy() { f.gone = true; } };
  w.ed.folder = "/one";
  w.ed.files.set("a.txt", f);
  w.ed.order = ["a.txt"];
  return { ...w, f };
}
const soon = () => new Promise((r) => setTimeout(r, 0));

test("text typed while a save is on its way is saved after it", async () => {
  const { f, stand, saveCodeFile } = open("one");
  const first = saveCodeFile("a.txt", false);
  f.text = "one two";
  const second = saveCodeFile("a.txt", false);
  stand.sent[0].ok();
  await soon();
  assert.equal(stand.sent.length, 2);
  assert.equal(stand.sent[1].body.text, "one two");
  assert.equal(stand.sent[1].body.base, "h1", "on top of the first save");
  stand.sent[1].ok();
  await Promise.all([first, second]);
  assert.equal(f.saved, true);
  assert.equal(f.saving, null);
});

test("a file goes to the folder it was opened from", async () => {
  const { ed, f, stand, saveOpenFiles } = open("text");
  ed.folder = ""; // Open another folder… was pressed right after typing
  const done = saveOpenFiles();
  assert.equal(stand.sent[0].body.folder, "/one");
  stand.sent[0].ok();
  assert.equal(await done, true);
  assert.equal(f.saved, true);
});

test("a file that can't be saved stays open unless you say so", async () => {
  const { ed, f, stand, closeCodeFile } = open("mine");
  stand.says({ result: "changed", text: "theirs" });
  const closing = closeCodeFile("a.txt");
  stand.sent[0].ok();
  await closing;
  assert.equal(stand.asked(), 1);
  assert.ok(ed.files.has("a.txt") && !f.gone);
  assert.equal(f.changed.text, "theirs");
});
