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
