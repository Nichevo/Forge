// Code page: the debugger, run setups and the package panel.
//
// Breakpoints are dots in the margin (click it, or F9), kept per file in
// this window and moved along as you edit. "Debug" runs a Python file
// on this PC under Forge's helper: it stops at a breakpoint, shows the
// line, its local variables and the call stack, and F8 / F10 / F11 /
// Shift+F11 continue, step over, step into and step out. When it ends,
// the Python prompt stays open with the file's variables.
//
// A file's run setup (arguments, environment variables) is kept here
// too and used by Run and Debug. The package panel lists what's
// installed in the place picked under "Runs in", and adds or removes
// packages in the Terminal panel, so you see pip at work.

// ---------- pure helpers ----------

// "KEY=value" lines into pairs; blank lines and # comments skipped.
function parseEnvLines(text) {
  const out = [];
  for (const raw of String(text || "").split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const eq = line.indexOf("=");
    if (eq <= 0) continue;
    out.push([line.slice(0, eq).trim(), line.slice(eq + 1).trim()]);
  }
  return out;
}

function envLines(pairs) { return (pairs || []).map(([k, v]) => k + "=" + v).join("\n"); }

// A debugger path (whole, either slash) as a path in the open folder, or
// null when it's somewhere else (a library).
function relInFolder(folder, file) {
  const norm = (p) => String(p || "").replace(/\\/g, "/").replace(/\/+$/, "");
  const f = norm(folder), p = norm(file);
  const win = /^[a-z]:\//i.test(f);
  const a = win ? f.toLowerCase() : f, b = win ? p.toLowerCase() : p;
  if (!a || !b.startsWith(a + "/")) return null;
  return p.slice(f.length + 1);
}

// Sorted, distinct, positive line numbers.
function cleanLines(lines) {
  return [...new Set((lines || []).map(Number).filter((n) => Number.isInteger(n) && n > 0))].sort((a, b) => a - b);
}

// What a debug stop says in words.
function stopWords(s) {
  if (!s) return "";
  if (s.done) return "Finished. The Python prompt keeps its variables.";
  if (s.running) return "Running…";
  const why = String(s.why || "");
  if (why.startsWith("error")) return "Stopped by an error at line " + s.line + ": " + why.replace(/^error:\s*/, "");
  return (why === "breakpoint" ? "Stopped at a breakpoint, line " : "Stopped at line ") + s.line;
}

// ---------- breakpoints ----------

function breaksKey(rel) { return "forge-code-breaks:" + ed.folder + "|" + rel; }

function storedBreaks(rel) {
  try { return cleanLines(JSON.parse(readStore(breaksKey(rel)) || "[]")); } catch { return []; }
}

// The breakpoint dots and the debugger's current line, as editor
// extensions (made once: every file uses the same ones).
function debugFields(cm) {
  if (ed.debugExt) return ed.debugExt;
  const toggle = cm.StateEffect.define();
  const setAll = cm.StateEffect.define();
  const setLine = cm.StateEffect.define();
  // Breakpoints are kept as the positions where their lines start, moved
  // through each edit.
  const breaks = cm.StateField.define({
    create: () => [],
    update(list, tr) {
      let out = tr.docChanged ? list.map((p) => tr.state.doc.lineAt(Math.min(tr.changes.mapPos(p), tr.state.doc.length)).from) : list;
      for (const e of tr.effects) {
        if (e.is(setAll)) out = e.value;
        if (e.is(toggle)) out = out.includes(e.value) ? out.filter((p) => p !== e.value) : [...out, e.value];
      }
      return out === list ? list : [...new Set(out)].sort((a, b) => a - b);
    },
  });
  const current = cm.StateField.define({
    create: () => null,
    update(line, tr) {
      for (const e of tr.effects) if (e.is(setLine)) return e.value;
      return line;
    },
    provide: (f) => cm.EditorView.decorations.from(f, (line) => (line ? cm.Decoration.set([cm.Decoration.line({ class: "code-debug-line" }).range(line)]) : cm.Decoration.none)),
  });
  class Dot extends cm.GutterMarker {
    toDOM() { return h("span", { class: "code-break-dot", title: "Breakpoint: click to take it off" }, "●"); }
  }
  const dot = new Dot();
  const margin = cm.gutter({
    class: "code-break-gutter",
    lineMarker: (view, line) => (view.state.field(breaks).includes(line.from) ? dot : null),
    lineMarkerChange: (u) => u.startState.field(breaks) !== u.state.field(breaks),
    initialSpacer: () => dot,
    domEventHandlers: { mousedown(view, line) { view.dispatch({ effects: toggle.of(line.from) }); return true; } },
  });
  const keep = cm.EditorView.updateListener.of((u) => {
    if (u.startState.field(breaks) === u.state.field(breaks)) return;
    for (const [rel, f] of ed.files) if (f.view === u.view) breaksChanged(rel);
  });
  ed.debugExt = { toggle, setAll, setLine, breaks, current, ext: [breaks, current, margin, keep] };
  return ed.debugExt;
}

// The extensions for a file, with its kept breakpoints put back.
function breakpointsFor(cm, rel, text) {
  const d = debugFields(cm);
  const starts = lineStarts(text);
  const at = storedBreaks(rel).filter((n) => n <= starts.length).map((n) => starts[n - 1]);
  return [d.breaks.init(() => at), ...d.ext.slice(1), debugKeys(cm)];
}

// Where each line of a text starts (line 1 first).
function lineStarts(text) {
  const out = [0];
  const t = String(text || "");
  for (let i = 0; i < t.length; i++) if (t[i] === "\n") out.push(i + 1);
  return out;
}

function breakLines(f) {
  if (!f || !ed.debugExt) return [];
  const st = f.view.state;
  return cleanLines(st.field(ed.debugExt.breaks, false)?.map((p) => st.doc.lineAt(p).number));
}

function toggleBreak(f) {
  if (!f || !ed.debugExt) return;
  const st = f.view.state;
  f.view.dispatch({ effects: ed.debugExt.toggle.of(st.doc.lineAt(st.selection.main.head).from) });
}

function breaksChanged(rel) {
  const f = ed.files.get(rel);
  const lines = breakLines(f);
  if (lines.length) writeStore(breaksKey(rel), JSON.stringify(lines));
  else localStorage.removeItem(breaksKey(rel));
  // A debug run going now picks them up the next time it stops.
  const d = ed.debug;
  if (d && !d.over && d.folder === ed.folder) {
    api("POST", "/api/editor/debug/breaks", { session: d.id, folder: ed.folder, path: rel, lines }).catch(() => {});
  }
}

// ---------- debugging ----------

async function debugCode() {
  const f = ed.files.get(ed.active);
  if (!f) return toast("Open a Python file to debug first", true);
  if (f.language !== "python") return toast("The debugger is for Python files", true);
  if (!f.saved) await saveCodeFile(f.rel, false);
  const setup = runSetup(f.rel);
  try {
    const r = await api("POST", "/api/editor/run", { folder: ed.folder, path: f.rel, target: codeTarget(), mode: "debug", breaks: breakLines(f), args: setup.args, env: setup.env, replace: ed.run });
    ed.run = r.session;
    ed.repl = { id: r.session, folder: ed.folder, target: codeTarget(), vars: !!r.vars };
    ed.vars = null;
    ed.debug = { id: r.session, folder: ed.folder, rel: f.rel, state: { running: true }, over: false };
    if (!breakLines(f).length) toast("No breakpoints in this file: it runs to the end unless an error stops it. Click the margin to add one.");
    openTerminal(r.session);
    drawCodeVars();
    // Keys (F8, F10…) belong to the editor, not the terminal.
    setTimeout(() => f.view.focus(), 300);
    watchDebug();
  } catch (e) { toast(e.message, true); }
}

function watchDebug() {
  clearInterval(ed.debugTimer);
  ed.debugTimer = setInterval(async () => {
    const d = ed.debug;
    if (!d || d.over) { clearInterval(ed.debugTimer); ed.debugTimer = null; return; }
    if (document.hidden) return;
    try {
      const s = await api("GET", "/api/editor/debug?session=" + d.id);
      const ended = s.none || s.ended || s.done;
      if (JSON.stringify(s) !== JSON.stringify(d.state)) {
        d.state = s;
        await showStop(s);
      }
      if (ended) {
        d.over = true;
        d.state = s.none || (s.ended && !s.done) ? { done: true, ended: true } : s;
        markLine(null);
        drawCodeBanner();
        watchVars();
      }
    } catch { /* tried again next time */ }
  }, 400);
}

// Show where the debugger stopped: open the file, mark the line.
async function showStop(s) {
  if (s.file && s.line) {
    const rel = relInFolder(ed.folder, s.file);
    if (rel && ed.debug.folder === ed.folder) {
      if (!ed.files.has(rel)) await openCodeFile(rel).catch(() => {});
      else if (ed.active !== rel) showCodeFile(rel);
      const f = ed.files.get(rel);
      if (f && s.line <= f.view.state.doc.lines) {
        const at = f.view.state.doc.line(s.line).from;
        markLine(rel, at);
        f.view.dispatch({ selection: { anchor: at }, scrollIntoView: true });
      }
    }
  } else {
    markLine(null);
  }
  drawCodeBanner();
}

function markLine(rel, at) {
  if (!ed.debugExt) return;
  for (const [r, f] of ed.files) {
    const want = r === rel ? at : null;
    if (f.view.state.field(ed.debugExt.current, false) !== want) f.view.dispatch({ effects: ed.debugExt.setLine.of(want) });
  }
}

function stopped() {
  const d = ed.debug;
  return d && !d.over && d.state && d.state.seq && !d.state.running ? d : null;
}

async function debugStep(cmd) {
  const d = stopped();
  if (!d) return false;
  try {
    await api("POST", "/api/editor/debug", { session: d.id, seq: d.state.seq, cmd });
    d.state = { running: true, seq: d.state.seq };
    markLine(null);
    drawCodeBanner();
  } catch (e) { toast(e.message, true); }
  return true;
}

// The bar above the editor while a debug run is going (or just ended).
function debugBanner() {
  const d = ed.debug;
  if (!d || d.folder !== ed.folder) return null;
  const s = d.state || {};
  const live = stopped();
  const btn = (label, cmd, key, tip) => h("button", { type: "button", class: "small" + (cmd === "continue" ? " primary" : ""), disabled: !live, title: tip + " (" + key + ")", onclick: () => debugStep(cmd) }, label);
  const stack = (s.stack || []).slice().reverse();
  const locals = s.locals || [];
  return h("div", { class: "banner aside code-debug" },
    h("div", {}, h("b", {}, "Debugging " + baseName(d.rel) + ": "), h("span", { class: s.why && String(s.why).startsWith("error") ? "bad" : "" }, stopWords(s))),
    h("div", { class: "row code-debug-buttons" },
      d.over ? h("button", { type: "button", class: "small", onclick: () => { ed.debug = null; drawCodeBanner(); } }, "Close")
        : String(s.why || "").startsWith("error") ? [btn("End the run", "continue", "F8", "Finish: the Python prompt keeps the variables")]
        : [btn("Continue", "continue", "F8", "Run on to the next breakpoint"), btn("Step over", "next", "F10", "Run this line"),
          btn("Step into", "step", "F11", "Go into the function this line calls"), btn("Step out", "out", "Shift+F11", "Run to the end of this function"),
          h("button", { type: "button", class: "small", title: "Stop the program here; the Python prompt keeps what it has", onclick: () => (live ? debugStep("stop") : stopRun(d.id)) }, "Stop")]),
    live && h("div", { class: "code-debug-detail" },
      h("div", {}, h("h4", {}, "Local variables"),
        !locals.length ? h("p", { class: "muted small" }, "None here.")
          : h("table", { class: "code-vars small" }, h("tbody", {}, locals.slice(0, 60).map((r) => h("tr", {},
            h("td", {}, h("code", {}, r.name)), h("td", { class: "muted" }, r.kind), h("td", { title: r.value }, h("code", {}, r.value))))))),
      h("div", {}, h("h4", {}, "Call stack"),
        stack.map((fr, i) => {
          const rel = relInFolder(ed.folder, fr.file);
          return h("div", { class: "small" + (i === stack.length - 1 ? " code-debug-top" : "") },
            h("code", {}, fr.name === "<module>" ? "(the file)" : fr.name + "()"), " ",
            rel ? h("a", { href: "#", onclick: (e) => { e.preventDefault(); jumpTo(rel, fr.line); } }, rel + ":" + fr.line)
              : h("span", { class: "muted" }, baseName(fr.file) + ":" + fr.line));
        }))));
}

async function jumpTo(rel, line) {
  if (!ed.files.has(rel)) await openCodeFile(rel);
  else showCodeFile(rel);
  const f = ed.files.get(rel);
  if (!f) return;
  const at = f.view.state.doc.line(Math.min(line, f.view.state.doc.lines)).from;
  f.view.dispatch({ selection: { anchor: at }, scrollIntoView: true });
  f.view.focus();
}

function stopRun(id) {
  api("POST", "/api/terminal/" + id + "/stop", {}).catch(() => {});
}

function debugKeys(cm) {
  const step = (cmd) => () => (stopped() ? (debugStep(cmd), true) : false);
  return cm.Prec.high(cm.keymap.of([
    { key: "F9", preventDefault: true, run: () => { toggleBreak(ed.files.get(ed.active)); return true; } },
    { key: "F8", run: step("continue") },
    { key: "F10", run: step("next") },
    { key: "F11", run: step("step") },
    { key: "Shift-F11", run: step("out") },
  ]));
}

// ---------- run setups ----------

function setupKey(rel) { return "forge-code-setup:" + ed.folder + "|" + rel; }

function runSetup(rel) {
  try {
    const s = JSON.parse(readStore(setupKey(rel)) || "{}");
    return { args: String(s.args || ""), env: Array.isArray(s.env) ? s.env : [] };
  } catch { return { args: "", env: [] }; }
}

function hasSetup(rel) { const s = runSetup(rel); return !!(s.args || s.env.length); }

function setupPanel() {
  const el = document.getElementById("code-setup");
  if (!el) return;
  const f = ed.files.get(ed.active);
  if (!f || !ed.setupOpen) { refill(el); return; }
  const s = runSetup(f.rel);
  const args = h("input", { type: "text", value: s.args, placeholder: f.language === "rust" ? "after cargo run --" : "like --days 3 data.csv" });
  const env = h("textarea", { rows: 2, placeholder: "One per line, like\nDEBUG=1\nCITY=Auckland" });
  env.value = envLines(s.env);
  const save = () => {
    const next = { args: args.value.trim(), env: parseEnvLines(env.value) };
    if (next.args || next.env.length) writeStore(setupKey(f.rel), JSON.stringify(next));
    else localStorage.removeItem(setupKey(f.rel));
    ed.setupOpen = false;
    setupPanel();
    drawCodeHead();
    toast("Run setup saved for " + baseName(f.rel));
  };
  refill(el, h("div", { class: "card code-setup" },
    h("h4", {}, "Run setup for " + baseName(f.rel)),
    h("p", { class: "muted small" }, "Used by Run (F5) and Debug. Kept in this window, for this file."),
    h("div", { class: "code-setup-grid" },
      h("label", { class: "small" }, "Arguments", args),
      h("label", { class: "small" }, "Environment variables", env)),
    h("p", { class: "muted small" }, "Values can't hold quotes, %, $ or `. Use a {{secret:NAME}} key in a saved command for passwords."),
    h("div", { class: "row", style: "gap:8px" },
      h("button", { type: "button", class: "small primary", onclick: save }, "Save"),
      h("button", { type: "button", class: "small", onclick: () => { args.value = ""; env.value = ""; save(); } }, "Clear"),
      h("button", { type: "button", class: "small", onclick: () => { ed.setupOpen = false; setupPanel(); } }, "Cancel"))));
}

// ---------- packages ----------

function packagesKey() { return ed.folder + "|" + codeTarget(); }

function drawCodePackages() {
  const el = document.getElementById("code-packages");
  if (!el) return;
  const p = ed.packages && ed.packages.key === packagesKey() ? ed.packages : null;
  const load = async () => {
    ed.packages = { key: packagesKey(), loading: true };
    drawCodePackages();
    try {
      const r = await api("GET", "/api/editor/packages?folder=" + encodeURIComponent(ed.folder) + "&target=" + encodeURIComponent(codeTarget()));
      ed.packages = { key: packagesKey(), ...r };
    } catch (e) { ed.packages = { key: packagesKey(), error: e.message }; }
    drawCodePackages();
  };
  const change = async (name, remove) => {
    const f = ed.files.get(ed.active);
    if (!f || !name.trim()) return;
    try {
      const r = await api("POST", "/api/editor/run", { folder: ed.folder, path: f.rel, target: codeTarget(), mode: remove ? "pip-remove" : "pip-add", package: name.trim() });
      openTerminal(r.session);
      toast((remove ? "Removing " : "Adding ") + name.trim() + " in the Terminal panel. Press Refresh when it's done.");
    } catch (e) { toast(e.message, true); }
  };
  const add = h("input", { type: "text", class: "small", placeholder: "Add a package, like requests", onkeydown: (e) => { if (e.key === "Enter") change(add.value, false); } });
  const filter = h("input", { type: "search", class: "small", placeholder: "Filter", value: ed.packagesFilter || "", oninput: (e) => { ed.packagesFilter = e.target.value; drawList(); } });
  const list = h("div", { class: "code-packages-list" });
  const drawList = () => {
    const q = (ed.packagesFilter || "").toLowerCase();
    const rows = ((p && p.packages) || []).filter((x) => !q || String(x.name).toLowerCase().includes(q));
    refill(list, rows.slice(0, 200).map((x) => h("div", { class: "row spread small" },
      h("span", {}, h("code", {}, x.name), " ", h("span", { class: "muted" }, x.version)),
      h("button", { type: "button", class: "small link", title: "Remove " + x.name, onclick: () => change(x.name, true) }, "✕"))),
    rows.length > 200 && h("p", { class: "muted small" }, "Filter to see the rest."));
  };
  drawList();
  refill(el, h("h4", {}, "Packages", p && p.packages ? " (" + p.packages.length + ")" : ""),
    !p ? h("button", { type: "button", class: "small", onclick: load }, "Show what's installed")
      : p.loading ? h("p", { class: "muted small" }, "Asking pip…")
        : p.unsupported ? h("p", { class: "muted small" }, p.unsupported)
          : p.error ? [h("p", { class: "small bad" }, p.error), h("button", { type: "button", class: "small", onclick: load }, "Try again")]
            : [h("p", { class: "muted small", title: p.python }, "In ", h("b", {}, codeTargetLabel()), " (by " + p.via + ")."),
              h("div", { class: "row", style: "gap:6px" }, add, h("button", { type: "button", class: "small", onclick: () => change(add.value, false) }, "Add"), h("button", { type: "button", class: "small", onclick: load }, "Refresh")),
              filter, list]);
}

function codeTargetLabel() {
  const t = ((ed.info && ed.info.targets) || []).find((x) => x.id === codeTarget());
  return t ? t.label : "This PC";
}

// F8 / F10 / F11 also work when the focus is elsewhere on the Code page.
document.addEventListener("keydown", (e) => {
  if (e.defaultPrevented || !stopped() || !document.getElementById("code-head")) return;
  const cmd = { F8: "continue", F10: "next", F11: e.shiftKey ? "out" : "step" }[e.key];
  if (!cmd) return;
  e.preventDefault();
  debugStep(cmd);
});
