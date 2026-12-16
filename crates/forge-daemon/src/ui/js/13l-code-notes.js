// Notes beside your code (0.84): notes you leave on lines, shown under
// them and found again when the file changes; Fix my notes hands them to
// one task; the project's summary and each file's Ctrl+K asks in the
// side panel. Tasks in the project and Ctrl+K asks read the notes too.

// ---------- pure helpers (tested in ui-check) ----------

// The one line a note shows when folded: first line, cut short.
function noteGist(body, max) {
  const first = String(body || "").trim().split("\n")[0];
  const n = max || 120;
  return first.length > n ? first.slice(0, n - 1) + "…" : first;
}

// The words for an ask's outcome in the history.
function askOutcomeWords(a) {
  if (a.outcome === "kept") return "kept";
  if (a.outcome === "undone") return "undone";
  if (a.outcome === "added") return "added";
  if (a.outcome === "task") return a.task_id ? "task #" + a.task_id : "made a task";
  return a.code ? "not kept" : "";
}

// Just the Key facts part of a project summary, for the side panel.
function keyFacts(body) {
  const text = String(body || "");
  const m = text.match(/##\s*Key facts\s*\n([\s\S]*?)(\n##\s|$)/i);
  return (m ? m[1] : text).trim();
}

// ---------- notes in the editor ----------

// The notes as positions in the text (moved through each edit), drawn
// as a small block under their line.
function codeNotesExt(cm) {
  if (ed.notesExt) return ed.notesExt.ext;
  const setAll = cm.StateEffect.define();
  class NoteBox extends cm.WidgetType {
    constructor(n) { super(); this.n = n; }
    eq(o) { return o.n.id === this.n.id && o.n.body === this.n.body && o.n.task_status === this.n.task_status && o.n.found === this.n.found && o.n.editing === this.n.editing; }
    toDOM() { return noteBox(this.n); }
    ignoreEvent() { return true; }
  }
  const field = cm.StateField.define({
    create: () => [],
    update(list, tr) {
      let out = list;
      if (tr.docChanged && list.length) out = list.map((n) => ({ ...n, pos: tr.state.doc.lineAt(Math.min(tr.changes.mapPos(n.pos), tr.state.doc.length)).from }));
      for (const e of tr.effects) if (e.is(setAll)) out = e.value;
      return out;
    },
    provide: (f) => cm.EditorView.decorations.from(f, (list) => {
      if (!list.length) return cm.Decoration.none;
      const ranges = [];
      for (const n of [...list].sort((a, b) => a.pos - b.pos || a.id - b.id)) {
        ranges.push(cm.Decoration.line({ class: "code-noted" }).range(n.pos));
      }
      return cm.Decoration.set(ranges, true);
    }),
  });
  // Block widgets need a field of their own that ends each line.
  const boxes = cm.StateField.define({
    create: () => cm.Decoration.none,
    update(_deco, tr) {
      const list = tr.state.field(field);
      if (!list.length) return cm.Decoration.none;
      const doc = tr.state.doc;
      return cm.Decoration.set([...list].sort((a, b) => a.pos - b.pos || a.id - b.id)
        .map((n) => cm.Decoration.widget({ widget: new NoteBox(n), side: 1, block: true }).range(doc.lineAt(n.pos).to)), true);
    },
    provide: (f) => cm.EditorView.decorations.from(f),
  });
  ed.notesExt = { setAll, field, ext: [field, boxes] };
  return ed.notesExt.ext;
}

function noteBox(n) {
  const rel = ed.active;
  const editing = n.editing;
  const box = h("textarea", { rows: 3, class: "small", "aria-label": "Note" });
  box.value = n.body;
  const task = n.task_id ? h("a", { href: "#/tasks/" + n.task_id, class: "small" }, "task #" + n.task_id + (n.task_status ? " · " + n.task_status : "")) : null;
  return h("div", { class: "code-note" + (n.task_id ? " handed" : "") },
    editing ? h("div", {}, box,
      h("div", { class: "row", style: "gap:6px;margin-top:4px" },
        h("button", { type: "button", class: "small primary", onclick: () => saveNote(rel, n.id, box.value) }, "Save"),
        h("button", { type: "button", class: "small", onclick: () => { ed.noteEditing = null; redrawNotes(rel); } }, "Cancel")))
      : h("div", { class: "code-note-body" },
        h("span", { class: "code-note-tag" }, "Note"),
        h("span", { class: "grow" }, n.body),
        !n.found && h("span", { class: "muted small", title: "The line it was on has changed: it stays near where it was" }, "line changed"),
        task,
        !codeReadOnly() && [
          h("button", { type: "button", class: "link small", onclick: () => { ed.noteEditing = n.id; redrawNotes(rel); } }, "Edit"),
          h("button", { type: "button", class: "link small", title: "Done with it: take it off", onclick: () => removeNote(rel, n.id) }, "Done")]));
}

// The notes for an open file, from the service, put into its editor.
async function loadCodeNotes(rel) {
  const f = ed.files.get(rel);
  if (!f || !ed.notesExt) return;
  try {
    const r = await api("GET", "/api/editor/notes?folder=" + encodeURIComponent(ed.folder) + "&path=" + encodeURIComponent(rel));
    if (!ed.notes) ed.notes = new Map();
    ed.notes.set(rel, r.notes);
    placeNotes(rel);
  } catch { /* the file still opens without its notes */ }
}

function placeNotes(rel) {
  const f = ed.files.get(rel);
  const list = (ed.notes && ed.notes.get(rel)) || [];
  if (!f || !ed.notesExt) return;
  const doc = f.view.state.doc;
  const at = list.map((n) => ({ ...n, pos: doc.line(Math.max(1, Math.min(n.line, doc.lines))).from }));
  f.view.dispatch({ effects: ed.notesExt.setAll.of(at) });
  if (rel === ed.active) { drawCodeHead(); drawCodeNotesSide(); }
}

function redrawNotes(rel) {
  const f = ed.files.get(rel);
  if (!f || !ed.notesExt) return;
  const now = f.view.state.field(ed.notesExt.field);
  f.view.dispatch({ effects: ed.notesExt.setAll.of(now.map((n) => ({ ...n, editing: ed.noteEditing === n.id }))) });
}

// Where each note's line is in the editor now.
function notesNow(rel) {
  const f = ed.files.get(rel);
  if (!f || !ed.notesExt) return [];
  const st = f.view.state;
  return (st.field(ed.notesExt.field, false) || []).map((n) => ({ ...n, line: st.doc.lineAt(n.pos).number, text: st.doc.lineAt(n.pos).text }));
}

// After a save, notes whose lines moved are kept where they are now.
function notesMoved(rel) {
  const moved = notesNow(rel).filter((n) => {
    const was = ((ed.notes && ed.notes.get(rel)) || []).find((x) => x.id === n.id);
    return was && was.line !== n.line;
  });
  for (const n of moved) {
    api("PUT", "/api/editor/notes/" + n.id, { line: n.line, anchor: n.text }).then((r) => {
      const list = ed.notes.get(rel) || [];
      const i = list.findIndex((x) => x.id === r.id);
      if (i >= 0) list[i] = r;
    }).catch(() => {});
  }
}

async function addNote(rel, line, body) {
  if (!String(body || "").trim()) return toast("Write the note in the box first", true);
  const f = ed.files.get(rel);
  if (f && !f.saved) await saveCodeFile(rel, false);
  try {
    await api("POST", "/api/editor/notes", { folder: ed.folder, path: rel, line, body });
    await loadCodeNotes(rel);
    toast("Note left on line " + line + ". Ctrl+K and the project's tasks read it.");
    return true;
  } catch (e) { toast(e.message, true); return false; }
}

async function saveNote(rel, id, body) {
  try {
    const n = notesNow(rel).find((x) => x.id === id);
    await api("PUT", "/api/editor/notes/" + id, { body, line: n ? n.line : undefined });
    ed.noteEditing = null;
    await loadCodeNotes(rel);
  } catch (e) { toast(e.message, true); }
}

async function removeNote(rel, id) {
  try {
    await api("DELETE", "/api/editor/notes/" + id);
    await loadCodeNotes(rel);
  } catch (e) { toast(e.message, true); }
}

// Fix my notes: one task, in the folder's project, for every note in the
// file that no task is on yet.
async function fixMyNotes(rel) {
  try {
    const f = ed.files.get(rel);
    if (f && !f.saved) await saveCodeFile(rel, false);
    notesMoved(rel);
    const q = "folder=" + encodeURIComponent(ed.folder) + "&path=" + encodeURIComponent(rel || "");
    const plan = await api("GET", "/api/editor/notes/fix?" + q);
    const t = await api("POST", "/api/tasks", { project: plan.project, title: plan.title, spec: plan.spec, queue: true });
    await api("POST", "/api/editor/notes/hand", { ids: plan.ids, task: t.id });
    if (rel) await loadCodeNotes(rel);
    toast("Started task #" + t.id + " for " + plan.ids.length + (plan.ids.length === 1 ? " note" : " notes") + ". Its changes come back for you to review.");
  } catch (e) { toast(e.message, true); }
}

// How many notes the open file has, and how many no task is on yet.
function noteCounts(rel) {
  const list = (ed.notes && ed.notes.get(rel)) || [];
  return { all: list.length, open: list.filter((n) => !n.task_id || ["done", "failed", "cancelled"].includes(n.task_status)).length };
}

// ---------- Ctrl+K: what became of each ask ----------

function askOutcome(a, outcome, task) {
  const id = a && a.result && a.result.ask_id;
  if (!id) return;
  api("POST", "/api/editor/asks/" + id, { outcome, task: task || null }).catch(() => {});
  ed.asks = null;
}

// ---------- the side panel ----------

function drawCodeNotesSide() {
  const el = document.getElementById("code-notes-side");
  if (!el) return;
  const f = ed.files.get(ed.active);
  const project = ed.info && ed.info.project;
  if (project && (!ed.summary || ed.summary.project !== project)) {
    ed.summary = { project, loading: true };
    api("GET", "/api/projects/" + encodeURIComponent(project) + "/summary")
      .then((s) => { ed.summary = { project, s }; drawCodeNotesSide(); })
      .catch(() => { ed.summary = { project, s: null }; });
  }
  if (f && (!ed.asks || ed.asks.rel !== f.rel)) {
    ed.asks = { rel: f.rel, list: null };
    api("GET", "/api/editor/asks?folder=" + encodeURIComponent(ed.folder) + "&path=" + encodeURIComponent(f.rel))
      .then((r) => { if (ed.asks && ed.asks.rel === f.rel) { ed.asks.list = r.asks; drawCodeNotesSide(); } })
      .catch(() => {});
  }
  const s = ed.summary && ed.summary.s;
  const facts = s && s.note ? keyFacts(s.note.body) : "";
  const notes = f ? notesNow(f.rel) : [];
  const counts = f ? noteCounts(f.rel) : { open: 0 };
  const goLine = (line) => () => {
    const v = f.view, l = v.state.doc.line(Math.min(line, v.state.doc.lines));
    v.dispatch({ selection: { anchor: l.from }, scrollIntoView: true });
    v.focus();
  };
  const asks = (ed.asks && ed.asks.list) || [];
  refill(el,
    project && h("section", {},
      h("h4", {}, "Project notes"),
      facts ? h("div", { class: "small code-facts" }, markdown(facts))
        : h("p", { class: "muted small" }, s && s.off ? "Summaries are off for " + project + "." : "No summary for " + project + " yet: Forge writes one once work there finishes."),
      h("a", { class: "small", href: "#/projects/" + encodeURIComponent(project) + "/summary" }, "The whole summary, to edit")),
    f && h("section", {},
      h("h4", {}, "Notes in this file", notes.length ? " (" + notes.length + ")" : ""),
      notes.length ? notes.map((n) => h("button", { type: "button", class: "code-problem", onclick: goLine(n.line) },
        h("span", { class: "muted small" }, "line " + n.line + " "), noteGist(n.body, 80), n.task_id ? h("span", { class: "muted small" }, " · task #" + n.task_id) : ""))
        : h("p", { class: "muted small" }, "Select a line, press Ctrl+K, write the note and press Note. It shows under the line."),
      counts.open > 0 && !codeReadOnly() && h("button", { type: "button", class: "small", style: "margin-top:6px", title: "One task works through every note here that no task is on yet", onclick: () => fixMyNotes(f.rel) }, "Fix my notes (" + counts.open + ")")),
    f && h("section", {},
      h("h4", {}, "Asks about this file"),
      asks.length ? asks.slice(0, 15).map((a) => h("details", { class: "code-ask-past small" },
        h("summary", {}, h("b", {}, a.kind), " lines " + a.first_line + (a.last_line !== a.first_line ? "-" + a.last_line : ""),
          a.note ? " · " + noteGist(a.note, 40) : "", h("span", { class: "muted" }, " · " + ago(a.created_at) + (askOutcomeWords(a) ? " · " + askOutcomeWords(a) : ""))),
        h("div", { class: "muted" }, a.model),
        a.answer && h("div", { class: "code-ask-answer" }, markdown(a.answer)),
        a.code && h("pre", { class: "code-ask-code" }, a.code)))
        : h("p", { class: "muted small" }, "Your Ctrl+K asks about this file stay here, with what you kept or undid.")));
}
