import { test } from "node:test";
import assert from "node:assert/strict";
import { load } from "./load.mjs";

const { caretOf, putCaret } = load(["caretOf", "putCaret"]);

// A stand-in text box: setting the value puts the caret at the end, as a browser does.
function box(value) {
  return {
    value, selectionStart: value.length, selectionEnd: value.length, selectionDirection: "none", scrollTop: 0, scrollLeft: 0,
    setSelectionRange(s, e, d) { this.selectionStart = s; this.selectionEnd = e; this.selectionDirection = d; },
  };
}

test("a redraw puts the caret back where you were typing, not at the end", () => {
  const old = box("Ex nd The biggest chain");
  old.setSelectionRange(4, 4, "none");
  old.scrollTop = 30;
  const c = caretOf(old);
  const fresh = box(old.value);
  putCaret(fresh, c);
  assert.equal(fresh.selectionStart, 4);
  assert.equal(fresh.selectionEnd, 4);
  assert.equal(fresh.scrollTop, 30);
});

test("a selection survives, and a shorter text keeps the caret inside it", () => {
  const old = box("hello world");
  old.setSelectionRange(2, 9, "backward");
  const fresh = box("hello");
  putCaret(fresh, caretOf(old));
  assert.equal(fresh.selectionStart, 2);
  assert.equal(fresh.selectionEnd, 5);
  assert.equal(fresh.selectionDirection, "backward");
});

test("a box with no caret is left alone", () => {
  assert.equal(caretOf({ value: "x" }), null);
  putCaret({ value: "x" }, null);
});

test("typing holds the redraw for a few seconds, and while a word is being composed", () => {
  const { typingHolds } = load(["typingHolds"]);
  const ask = { tagName: "TEXTAREA", type: "textarea", dataset: { keep: "home-ask" }, value: "hi" };
  const main = { contains: () => true, querySelectorAll: () => [] };
  assert.equal(typingHolds(main, ask, 10000, 9000, false), true);
  assert.equal(typingHolds(main, ask, 20000, 9000, false), false);
  assert.equal(typingHolds(main, ask, 20000, 9000, true), true);
  const check = { tagName: "INPUT", type: "checkbox", dataset: {} };
  assert.equal(typingHolds(main, check, 10000, 9000, false), false);
});

test("an unkept box with unsent text holds the redraw until it is empty or gone", () => {
  const { typingHolds } = load(["typingHolds"]);
  const edit = { tagName: "TEXTAREA", dataset: { typed: "1" }, value: "make it blue" };
  const main = { contains: () => true, querySelectorAll: () => [edit] };
  assert.equal(typingHolds(main, null, 99999, 0, false), true);
  edit.value = "  ";
  assert.equal(typingHolds(main, null, 99999, 0, false), false);
});

test("a tick waiting for its Save button holds the redraw, ticked or not", () => {
  const { typingHolds } = load(["typingHolds"]);
  const box = { tagName: "INPUT", type: "checkbox", dataset: { typed: "1" }, value: "on", checked: false };
  const pick = { tagName: "SELECT", type: "select-one", dataset: { typed: "1" }, value: "" };
  for (const el of [box, pick]) {
    const main = { contains: () => true, querySelectorAll: () => [el] };
    assert.equal(typingHolds(main, null, 99999, 0, false), true);
  }
});
