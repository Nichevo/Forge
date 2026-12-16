// The Code page's helpers around the editor: asking a model about the
// selected code (Ctrl+K), handing it to a task, jumping to a file
// (Ctrl+P) and searching the folder (Ctrl+Shift+F).

// ---------- pure helpers (tested in ui-check) ----------

// How well `query` matches a file path: letters in order, a bonus for
// matches in the file name and right after a separator. -1 if not all
// letters appear in order.
function fuzzyScore(query, path) {
  const q = String(query || "").toLowerCase().replace(/\s+/g, "");
  const p = String(path || "").toLowerCase();
  if (!q) return 0;
  const nameStart = p.lastIndexOf("/") + 1;
  let score = 0, at = 0, last = -2;
  for (const ch of q) {
    const i = p.indexOf(ch, at);
    if (i < 0) return -1;
    score += 1;
    if (i === last + 1) score += 3;
    if (i >= nameStart) score += 2;
    if (i === 0 || "/_-. ".includes(p[i - 1])) score += 4;
    last = i;
    at = i + 1;
  }
  return score * 100 - p.length;
}

// The best `limit` paths for a query, best first.
function fuzzyFind(query, paths, limit) {
  const scored = [];
  for (const p of paths) { const s = fuzzyScore(query, p); if (s >= 0) scored.push([s, p]); }
  scored.sort((a, b) => b[0] - a[0] || a[1].localeCompare(b[1]));
  return scored.slice(0, limit || 50).map((x) => x[1]);
}

// The task text for "Make a task from this".
function taskSpec(path, first, last, selection, note) {
  const lines = first === last ? "line " + first : "lines " + first + "-" + last;
  const head = String(note || "").trim();
  return (head ? head + "\n\n" : "") + "In `" + path + "`, " + lines + " (from the Code page):\n\n```\n" + selection + "\n```\n\n" +
    "Work in the project's folder. Change only what this needs, and say what you changed.";
}

// Where tests for a Python file go: tests/test_<name>.py beside the
// project's tests folder.
function testFileFor(rel) {
  const base = baseName(rel).replace(/\.py$/, "");
  return "tests/test_" + base.replace(/^test_/, "") + ".py";
}

// ---------- the ask panel ----------

// A highlight on the code a model just wrote, and the old code above it,
// until you keep or undo it.
function askField(cm) {
  if (ed.askExt) return ed.askExt;
  const set = cm.StateEffect.define();
  class OldCode extends cm.WidgetType {
    constructor(text) { super(); this.text = text; }
    eq(other) { return other.text === this.text; }
    toDOM() { return h("pre", { class: "cm-ask-old", title: "What was there before" }, this.text); }
  }
  const field = cm.StateField.define({
    create: () => cm.Decoration.none,
    update(deco, tr) {
      deco = deco.map(tr.changes);
      for (const e of tr.effects) if (e.is(set)) deco = e.value;
      return deco;
    },
    provide: (f) => cm.EditorView.decorations.from(f),
  });
  ed.askExt = { set, field, OldCode };
  return ed.askExt;
}

function markAsk(f, from, to, old) {
  const cm = ed.cm, x = askField(cm);
  const deco = from === null ? cm.Decoration.none : cm.Decoration.set([
    cm.Decoration.widget({ widget: new x.OldCode(old), side: -1, block: true }).range(from),
    ...(to > from ? [cm.Decoration.mark({ class: "cm-ask-new" }).range(from, to)] : []),
  ]);
  f.view.dispatch({ effects: x.set.of(deco) });
}

// The selection to ask about: what you selected, or else the line you're on.
function askSelection(f) {
  const s = f.view.state, sel = s.selection.main;
  let from = sel.from, to = sel.to;
  if (sel.empty) { const l = s.doc.lineAt(sel.head); from = l.from; to = l.to; }
  const first = s.doc.lineAt(from).number, last = s.doc.lineAt(Math.max(from, to - (to > from && s.sliceDoc(to - 1, to) === "\n" ? 1 : 0))).number;
  return { from, to, first, last, text: s.sliceDoc(from, to) };
}

function openAsk() {
  const f = ed.files.get(ed.active);
  if (!f) return;
  if (!ed.ask || ed.ask.rel !== f.rel || !ed.ask.applied) ed.ask = { rel: f.rel, result: null, busy: false, note: "", model: (ed.ask && ed.ask.model) || "" };
  drawCodeAsk();
  setTimeout(() => { const i = document.getElementById("code-ask-note"); if (i) i.focus(); }, 0);
}

function closeAsk() {
  if (ed.ask && ed.ask.applied) keepAsk();
  ed.ask = null;
  drawCodeAsk();
  const f = ed.files.get(ed.active);
  if (f) f.view.focus();
}

async function askCode(kind, again) {
  const f = ed.files.get(ed.active);
  const a = ed.ask;
  if (!f || !a || a.busy) return;
  // "Try another model" asks again about the code from before.
  if (again && a.applied) undoAsk(true);
  const sel = again && a.asked ? a.asked : askSelection(f);
  if (!sel.text.trim()) return toast("Select some code first", true);
  if (kind === "change" && !a.note.trim()) return toast("Say what to change first", true);
  a.busy = true; a.kind = kind; a.asked = sel; a.result = null;
  drawCodeAsk();
  try {
    const r = await api("POST", "/api/editor/ask", { folder: ed.folder, path: f.rel, text: f.view.state.doc.toString(), selection: sel.text,
      first_line: sel.first, last_line: sel.last, kind, note: a.note, model: a.model });
    if (ed.ask !== a) return;
    a.result = r;
    if (r.models && r.models.length) ed.models = r.models;
    if (r.edits && typeof r.code === "string") {
      // The file may have changed while the model thought: find the code again.
      const doc = f.view.state.doc.toString();
      let from = doc.slice(sel.from, sel.to) === sel.text ? sel.from : doc.indexOf(sel.text);
      if (from < 0) { a.result.note = "The code changed while the model was answering, so its change wasn't put in. Copy it from below."; a.result.edits = false; }
      else {
        const insert = r.code + (sel.text.endsWith("\n") && !r.code.endsWith("\n") ? "\n" : "");
        f.view.dispatch({ changes: { from, to: from + sel.text.length, insert } });
        a.applied = { from, to: from + insert.length, old: sel.text };
        markAsk(f, from, from + insert.length, sel.text);
      }
    }
  } catch (e) { if (ed.ask === a) a.error = e.message; }
  if (ed.ask === a) { a.busy = false; drawCodeAsk(); }
}

function keepAsk() {
  const f = ed.ask && ed.files.get(ed.ask.rel);
  if (f && ed.ask.applied) markAsk(f, null);
  if (ed.ask && ed.ask.applied) askOutcome(ed.ask, "kept");
  if (ed.ask) { ed.ask.applied = null; ed.ask.kept = true; }
  drawCodeAsk();
}

function undoAsk(quiet) {
  const a = ed.ask, f = a && ed.files.get(a.rel);
  if (!f || !a.applied) return;
  const { from, to, old } = a.applied;
  const now = f.view.state.sliceDoc(from, to);
  markAsk(f, null);
  if (now.length === to - from) f.view.dispatch({ changes: { from, to, insert: old } });
  a.applied = null;
  if (!quiet) { askOutcome(a, "undone"); a.result = null; drawCodeAsk(); }
}

async function addTests(code) {
  const f = ed.files.get(ed.active);
  if (!f) return;
  if (f.language === "rust") {
    const end = f.view.state.doc.length;
    const insert = "\n\n" + code.trim() + "\n";
    f.view.dispatch({ changes: { from: end, insert }, selection: { anchor: end + 2 }, scrollIntoView: true });
    ed.ask.applied = { from: end, to: end + insert.length, old: "" };
    askOutcome(ed.ask, "added");
    markAsk(f, end, end + insert.length, "");
    drawCodeAsk();
    return;
  }
  const rel = testFileFor(f.rel);
  const q = "folder=" + encodeURIComponent(ed.folder) + "&path=" + encodeURIComponent(rel);
  let text = code.trim() + "\n", base;
  try {
    const old = await api("GET", "/api/editor/file?" + q);
    text = old.text.replace(/\s*$/, "") + "\n\n\n" + text;
    base = old.hash;
  } catch {
    await api("POST", "/api/editor/new", { folder: ed.folder, path: rel });
    const made = await api("GET", "/api/editor/file?" + q);
    base = made.hash;
  }
  const saved = await api("POST", "/api/editor/file", { folder: ed.folder, path: rel, text, base });
  await loadCodeDir("").catch(() => {});
  const open = ed.files.get(rel);
  if (open && saved.hash) { open.changed = { text, hash: saved.hash }; takeTheirs(rel); }
  await openCodeFile(rel);
  drawCodeTree();
  toast("Added to " + rel);
}

async function makeTask() {
  const f = ed.files.get(ed.active);
  const a = ed.ask;
  if (!f || !a || !ed.info || !ed.info.project) return;
  const sel = askSelection(f);
  if (!sel.text.trim()) return toast("Select some code first", true);
  const note = a.note.trim();
  try {
    const t = await api("POST", "/api/tasks", { project: ed.info.project, queue: true,
      title: (note || "Work on " + baseName(f.rel) + " " + (sel.first === sel.last ? "line " + sel.first : "lines " + sel.first + "-" + sel.last)).split("\n")[0].slice(0, 80),
      spec: taskSpec(f.rel, sel.first, sel.last, sel.text, note) });
    a.task = t;
    askOutcome(a, "task", t.id);
    drawCodeAsk();
  } catch (e) { toast(e.message, true); }
}

const CODE_ASK_KINDS = [["explain", "Explain"], ["fix", "Fix"], ["test", "Write tests"], ["tidy", "Tidy"]];

function drawCodeAsk() {
  const el = document.getElementById("code-ask");
  if (!el) return;
  const a = ed.ask;
  const f = ed.files.get(ed.active);
  if (!a || !f || a.rel !== f.rel) { refill(el); el.hidden = true; return; }
  el.hidden = false;
  const models = [["", "Forge picks"], ...(ed.models || []).map((m) => [m, m])];
  if (a.model && !models.some((m) => m[0] === a.model)) models.push([a.model, a.model]);
  const note = h("input", { id: "code-ask-note", type: "text", value: a.note, placeholder: "Or say what to change, then Enter (or a note for a task)", "data-keep": "code-ask-note",
    oninput: (e) => { a.note = e.target.value; },
    onkeydown: (e) => {
      if (e.key === "Enter") { e.preventDefault(); askCode("change"); }
      if (e.key === "Escape") { e.preventDefault(); closeAsk(); }
    } });
  const r = a.result;
  const result = [];
  if (a.busy) result.push(h("p", { class: "muted small" }, "Asking " + (a.model || "Forge's pick") + "… (Esc closes; the answer is dropped)"));
  if (a.error) result.push(h("p", { class: "small bad" }, a.error));
  if (r) {
    result.push(h("div", { class: "muted small" }, r.model + " · " + Math.round((r.ms || 0) / 100) / 10 + " s"));
    if (r.note) result.push(h("p", { class: "small" }, r.note));
    if (r.answer) result.push(h("div", { class: "code-ask-answer" }, markdown(r.answer)));
    if (a.kind === "test" && r.code) {
      result.push(h("pre", { class: "code-ask-code" }, r.code));
      result.push(h("div", { class: "row", style: "gap:8px" },
        !a.applied && h("button", { type: "button", class: "small primary", onclick: act(() => addTests(r.code)) },
          f.language === "rust" ? "Add to the end of this file" : "Add to " + testFileFor(f.rel)),
        h("button", { type: "button", class: "small", onclick: () => navigator.clipboard.writeText(r.code).then(() => toast("Copied")) }, "Copy")));
    } else if (!r.edits && r.code) {
      result.push(h("pre", { class: "code-ask-code" }, r.code));
    }
    if (a.applied) {
      result.push(h("div", { class: "row", style: "gap:8px;align-items:center" },
        h("button", { type: "button", class: "small primary", onclick: keepAsk }, "Keep"),
        h("button", { type: "button", class: "small", onclick: () => undoAsk(false) }, "Undo"),
        h("span", { class: "muted small" }, "New code highlighted, the old shown struck through above it.")));
      // Show the change, which the panel may have pushed down.
      const f2 = ed.files.get(a.rel);
      if (f2) setTimeout(() => f2.view.dispatch({ effects: ed.cm.EditorView.scrollIntoView(a.applied ? a.applied.from : 0, { y: "center" }) }), 0);
    }
    if (a.kind !== "change" || r) {
      result.push(h("div", { class: "row", style: "gap:6px;align-items:center" },
        h("span", { class: "muted small" }, "Try another model"),
        select(models, a.model, { class: "small code-ask-pick", "aria-label": "Model to ask", onchange: (e) => { a.model = e.target.value; } }),
        h("button", { type: "button", class: "small", disabled: a.busy, onclick: () => askCode(a.kind, true) }, "Ask again")));
    }
  }
  if (a.task) result.push(h("p", { class: "small" }, "Started ", h("a", { href: "#/tasks/" + a.task.id }, "task #" + a.task.id), ". Its changes come back for you to review."));
  refill(el,
    h("div", { class: "code-ask-head" },
      h("b", {}, "Ask about this code"),
      ...CODE_ASK_KINDS.map(([k, label]) => h("button", { type: "button", class: "small", disabled: a.busy, onclick: () => askCode(k) }, label)),
      !r && h("span", { class: "code-ask-model" }, select(models, a.model, { class: "small code-ask-pick", "aria-label": "Model to ask", onchange: (e) => { a.model = e.target.value; } })),
      ed.info && ed.info.project && h("button", { type: "button", class: "small", disabled: a.busy, title: "Start a task in " + ed.info.project + " with this code and your note", onclick: act(makeTask) }, "Make a task from this"),
      !codeReadOnly() && h("button", { type: "button", class: "small", disabled: a.busy, title: "Leave what you wrote as a note on this line: it shows under the line, and Ctrl+K and the project's tasks read it",
        onclick: async () => { const sel = askSelection(f); if (await addNote(f.rel, sel.first, a.note)) { a.note = ""; closeAsk(); } } }, "Note"),
      h("span", { style: "flex:1" }),
      h("button", { type: "button", class: "small", "aria-label": "Close", onclick: closeAsk }, "×")),
    note, result);
}

// ---------- jump to a file, search the folder ----------

async function openCodeFinder(mode) {
  if (!ed.folder) return;
  document.getElementById("code-finder")?.remove();
  const input = h("input", { type: "text", placeholder: mode === "search" ? "Search this folder's files (Enter)" : "Jump to a file by name", "aria-label": mode === "search" ? "Search the folder" : "Jump to a file" });
  const list = h("div", { class: "jump-list", role: "listbox" });
  const foot = h("div", { class: "jump-foot muted small" }, mode === "search" ? "Enter searches · ↑↓ to pick · Esc closes" : "↑↓ to pick · Enter opens · Esc closes");
  const box = h("div", { id: "code-finder", class: "jump-overlay", onclick: (e) => { if (e.target === box) box.remove(); } },
    h("div", { class: "jump-panel" }, input, list, foot));
  let rows = [], on = 0;
  const pick = async (i) => {
    const x = rows[i];
    if (!x) return;
    box.remove();
    await openCodeFile(x.path).catch((e) => toast(e.message, true));
    const f = ed.files.get(x.path);
    if (f && x.line) {
      const l = f.view.state.doc.line(Math.min(x.line, f.view.state.doc.lines));
      f.view.dispatch({ selection: { anchor: l.from }, scrollIntoView: true });
    }
    if (f) f.view.focus();
  };
  const draw = () => {
    refill(list, rows.length ? rows.map((x, i) => h("button", { type: "button", class: "jump-row" + (i === on ? " on" : ""), role: "option", onclick: () => pick(i) },
      h("span", {}, x.line ? [h("b", {}, x.path + ":" + x.line), " ", h("code", { class: "muted" }, x.text)] : x.path),
      h("span", { class: "muted small" }, x.line ? "" : baseName(x.path)))) : h("p", { class: "muted small", style: "padding:8px 16px" }, mode === "search" ? (input.value ? "Press Enter to search." : "Type what to look for.") : "No files match."));
  };
  if (mode === "files") {
    let all = [];
    input.addEventListener("input", () => { rows = fuzzyFind(input.value, all, 50).map((p) => ({ path: p })); on = 0; draw(); });
    api("GET", "/api/editor/files?folder=" + encodeURIComponent(ed.folder)).then((r) => { all = r.files; rows = fuzzyFind(input.value, all, 50).map((p) => ({ path: p })); draw(); })
      .catch((e) => toast(e.message, true));
  }
  input.addEventListener("keydown", async (e) => {
    if (e.key === "Escape") { e.preventDefault(); box.remove(); return; }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") { e.preventDefault(); on = Math.max(0, Math.min(rows.length - 1, on + (e.key === "ArrowDown" ? 1 : -1))); draw(); return; }
    if (e.key !== "Enter") return;
    e.preventDefault();
    if (mode === "files" || (rows.length && input.dataset.searched === input.value)) return pick(on);
    try {
      const r = await api("GET", "/api/editor/search?folder=" + encodeURIComponent(ed.folder) + "&q=" + encodeURIComponent(input.value));
      rows = r.hits; on = 0; input.dataset.searched = input.value;
      foot.textContent = rows.length + (r.more ? "+" : "") + " lines found · Enter opens · Esc closes";
      draw();
    } catch (x) { toast(x.message, true); }
  });
  draw();
  document.body.append(box);
  input.focus();
}

// Ctrl+P and Ctrl+Shift+F on the Code page, even when the editor isn't
// focused (Ctrl+P would otherwise print).
document.addEventListener("keydown", (e) => {
  if (!location.hash.startsWith("#/editor") || !(e.ctrlKey || e.metaKey) || e.altKey || e.defaultPrevented) return;
  const k = e.key.toLowerCase();
  if (k === "p" && !e.shiftKey) { e.preventDefault(); openCodeFinder("files"); }
  else if (k === "f" && e.shiftKey) { e.preventDefault(); openCodeFinder("search"); }
});
