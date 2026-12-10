// The Terminal panel's screen. Runs in a sandboxed frame: the window posts
// { type: "reset", keys, eol } to start a session's screen, { type:
// "write", data } with its output, and gets { type: "input", data } (only
// when keys go to it) and { type: "size", cols, rows } back.
/* global Terminal, FitAddon */
"use strict";
let term = null;
let fit = null;
let keys = false;
const THEME = { background: "#14161b", foreground: "#d7dbe2", cursor: "#d7dbe2", selectionBackground: "#3a3f4a" };
function size() {
  if (!fit) return;
  try { fit.fit(); } catch { return; }
  window.parent.postMessage({ type: "size", cols: term.cols, rows: term.rows }, "*");
}
function reset(m) {
  if (term) term.dispose();
  keys = !!m.keys;
  // Output piped from a command ends lines with \n alone; a real terminal
  // sends \r\n itself.
  term = new Terminal({ convertEol: !!m.eol, cursorBlink: keys, disableStdin: !keys, scrollback: 5000,
    fontFamily: "ui-monospace, 'Cascadia Mono', Consolas, monospace", fontSize: 13, theme: THEME });
  fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  term.open(document.getElementById("term"));
  term.onData((data) => { if (keys) window.parent.postMessage({ type: "input", data }, "*"); });
  size();
  if (keys) term.focus();
}
window.addEventListener("message", (e) => {
  if (e.source !== window.parent) return;
  const m = e.data || {};
  if (m.type === "reset") reset(m);
  else if (m.type === "write" && term && typeof m.data === "string") term.write(m.data);
  else if (m.type === "focus" && term) term.focus();
});
window.addEventListener("resize", size);
window.parent.postMessage({ type: "ready" }, "*");
