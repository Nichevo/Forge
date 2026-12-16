// More of the Code page: the outline and Back, the git panel, charts from
// the Python prompt, a task's changes to your open file, and completions
// from a small model as you type.

// ---------- pure helpers (tested in ui-check) ----------

// Functions, classes and the like in a file, by indentation: enough to
// find your way, without a language server.
function outlineOf(text, language) {
  const out = [];
  const lines = String(text || "").split("\n");
  const py = /^(\s*)(?:async\s+)?(def|class)\s+([A-Za-z_][A-Za-z0-9_]*)/;
  const rs = /^(\s*)(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?(?:unsafe\s+)?(fn|struct|enum|trait|impl|mod|type|const|static)\b\s*(?:<[^>]*>\s*)?([A-Za-z_][A-Za-z0-9_]*(?:\s+for\s+[A-Za-z_][A-Za-z0-9_:<>]*)?)/;
  const js = /^(\s*)(?:export\s+)?(?:default\s+)?(?:async\s+)?(function\*?|class)\s+([A-Za-z_$][A-Za-z0-9_$]*)/;
  const re = language === "python" ? py : language === "rust" ? rs : /^(javascript|typescript)/.test(language || "") ? js : null;
  if (!re) return out;
  lines.forEach((l, i) => {
    const m = re.exec(l);
    if (!m) return;
    const indent = m[1].replace(/\t/g, "    ").length;
    out.push({ name: m[3].replace(/\s+/g, " "), kind: m[2], line: i + 1, depth: Math.min(4, Math.floor(indent / 4)) });
  });
  return out.slice(0, 400);
}

// A unified diff's lines, each with its kind for colouring.
function codeDiffLines(diff) {
  return String(diff || "").split("\n").map((l) => ({
    text: l,
    kind: l.startsWith("@@") ? "hunk" : l.startsWith("+++") || l.startsWith("---") || l.startsWith("diff ") || l.startsWith("index ") || l.startsWith("new file") ? "meta"
      : l.startsWith("+") ? "add" : l.startsWith("-") ? "del" : "same",
  }));
}

// Whether the cursor is somewhere a completion makes sense: at the end of
// the line, or only closing brackets and quotes after it.
function completeHere(lineText, column) {
  const after = String(lineText || "").slice(column);
  const before = String(lineText || "").slice(0, column);
  return /^[\s)\]}"'`,;:]*$/.test(after) && before.trim().length > 0;
}

// A change widened to whole lines, so it reads as lines replaced.
function wholeLines(a, b, c) {
  const from = a.lastIndexOf("\n", c.from - 1) + 1;
  let to = a.indexOf("\n", c.to);
  if (to < 0) to = a.length;
  // Lines after the change are the same in both: find where they start in b.
  const tail = a.length - to;
  return { from, to, insert: b.slice(from, b.length - tail) };
}

// ---------- outline and Back ----------

function drawCodeOutline() {
  const el = document.getElementById("code-outline");
  const f = ed.files.get(ed.active);
  if (!el || !f) return;
  const items = outlineOf(f.view.state.doc.toString(), f.language);
  refill(el, h("h4", {}, "Outline", items.length ? " (" + items.length + ")" : ""),
    !items.length ? h("p", { class: "muted small" }, f.language === "python" || f.language === "rust" || /script/.test(f.language) ? "No functions or classes yet." : "Shows functions and classes in Python, Rust and JavaScript files.")
      : h("div", { class: "code-outline-list" }, items.map((x) => h("button", { type: "button", class: "code-outline-item", style: "--d:" + x.depth,
        onclick: () => { const l = f.view.state.doc.line(Math.min(x.line, f.view.state.doc.lines)); pushBack(f.rel, f.view.state.selection.main.head); f.view.dispatch({ selection: { anchor: l.from }, scrollIntoView: true }); f.view.focus(); } },
      h("span", { class: "muted small" }, x.kind + " "), x.name))));
}

function outlineSoon() {
  clearTimeout(ed.outlineTimer);
  ed.outlineTimer = setTimeout(drawCodeOutline, 800);
}

// Where you were before a jump (go to definition, the outline, another
// file), for Alt+Left.
function pushBack(rel, pos) {
  if (!rel) return;
  ed.back = ed.back || [];
  const top = ed.back[ed.back.length - 1];
  if (top && top.rel === rel && top.pos === pos) return;
  ed.back.push({ rel, pos });
  if (ed.back.length > 50) ed.back.shift();
}

function noteJump(rel, from, state) {
  const to = state.selection.main.head;
  if (Math.abs(state.doc.lineAt(Math.min(from, state.doc.length)).number - state.doc.lineAt(to).number) > 8) pushBack(rel, from);
}

async function codeBack() {
  const b = ed.back && ed.back.pop();
  if (!b) return toast("Nowhere to go back to");
  const cur = ed.active;
  await openCodeFile(b.rel).catch(() => {});
  const f = ed.files.get(b.rel);
  if (!f) return;
  // Opening the file pushed where we were: drop that, it's not "back".
  if (cur !== b.rel && ed.back.length && ed.back[ed.back.length - 1].rel === cur) ed.back.pop();
  f.view.dispatch({ selection: { anchor: Math.min(b.pos, f.view.state.doc.length) }, scrollIntoView: true });
  f.view.focus();
}

// ---------- git ----------

async function loadCodeGit() {
  if (!ed.folder) return;
  try { ed.git = await api("GET", "/api/editor/git?folder=" + encodeURIComponent(ed.folder)); } catch (e) { ed.git = { error: e.message }; }
  drawCodeGit();
}

function drawCodeGit() {
  const el = document.getElementById("code-git");
  if (!el) return;
  if (ed.git === null || ed.git === undefined) { ed.git = "loading"; loadCodeGit(); }
  const g = ed.git;
  if (g === "loading") return refill(el, h("h4", {}, "Git"), h("p", { class: "muted small" }, "Looking…"));
  if (g.error) return refill(el, h("h4", {}, "Git"), h("p", { class: "small bad" }, g.error));
  if (!g.repo) return refill(el, h("h4", {}, "Git"), h("p", { class: "muted small" }, "This folder isn't in a git repository."));
  ed.gitPick = ed.gitPick || new Set();
  const picked = g.changed.filter((c) => ed.gitPick.has(c.path));
  const msg = h("input", { type: "text", placeholder: "What this commit does", "aria-label": "Commit message", "data-keep": "code-commit", value: ed.gitMsg || "", oninput: (e) => { ed.gitMsg = e.target.value; } });
  refill(el,
    h("h4", {}, "Git ", h("span", { class: "muted small" }, g.branch ? "on " + g.branch : ""), " ",
      h("button", { type: "button", class: "small", title: "Look again", "aria-label": "Refresh git", onclick: () => { ed.git = null; drawCodeGit(); } }, "↻")),
    !g.changed.length ? h("p", { class: "muted small" }, "Nothing changed since the last commit.") : [
      h("div", { class: "code-git-list" }, g.changed.map((c) => h("div", { class: "code-git-row" },
        h("input", { type: "checkbox", checked: ed.gitPick.has(c.path), "aria-label": "Commit " + c.path, onchange: (e) => { if (e.target.checked) ed.gitPick.add(c.path); else ed.gitPick.delete(c.path); drawCodeGit(); } }),
        h("button", { type: "button", class: "linkish small", title: "See the change", onclick: () => showGitDiff(c.path) }, c.path),
        h("span", { class: "muted small" }, c.kind)))),
      g.more && h("p", { class: "muted small" }, "Only the first 300 changed files show."),
      h("div", { class: "row", style: "gap:6px;align-items:center;flex-wrap:wrap" },
        h("button", { type: "button", class: "small", onclick: () => { g.changed.forEach((c) => ed.gitPick.add(c.path)); drawCodeGit(); } }, "Pick all"),
        msg,
        h("button", { type: "button", class: "small primary", disabled: !picked.length, onclick: act(async () => {
          const r = await api("POST", "/api/editor/git/commit", { folder: ed.folder, paths: picked.map((c) => c.path), message: ed.gitMsg || "" });
          ed.gitMsg = ""; ed.gitPick.clear(); ed.git = null; drawCodeGit();
          toast("Committed " + r.commit);
        }) }, picked.length ? "Commit " + picked.length : "Commit"))]);
}

async function showGitDiff(rel) {
  document.getElementById("code-diff")?.remove();
  let r;
  try { r = await api("GET", "/api/editor/git/file?folder=" + encodeURIComponent(ed.folder) + "&path=" + encodeURIComponent(rel)); } catch (e) { return toast(e.message, true); }
  const box = h("div", { id: "code-diff", class: "code-overlay", onclick: (e) => { if (e.target === box) box.remove(); } },
    h("div", { class: "code-diff-panel" },
      h("div", { class: "row", style: "justify-content:space-between;align-items:center" }, h("b", {}, rel),
        h("span", {}, h("button", { type: "button", class: "small", onclick: () => { box.remove(); openCodeFile(rel).catch((e) => toast(e.message, true)); } }, "Open"), " ",
          h("button", { type: "button", class: "small", "aria-label": "Close", onclick: () => box.remove() }, "×"))),
      h("pre", { class: "code-diff" }, r.diff.trim() ? codeDiffLines(r.diff).map((l) => h("div", { class: "d-" + l.kind }, l.text || " ")) : h("span", { class: "muted" }, "No change since the last commit.")),
      r.history.length ? h("div", {}, h("h4", {}, "This file's history"),
        r.history.map((c) => h("div", { class: "small" }, h("code", {}, c.hash), " ", c.subject, h("span", { class: "muted" }, " · " + c.author + ", " + c.when)))) : ""));
  box.addEventListener("keydown", (e) => { if (e.key === "Escape") box.remove(); });
  document.body.append(box);
  box.tabIndex = -1;
  box.focus();
}

// ---------- charts from the Python prompt ----------

function drawCodePlots(el, plots) {
  ed.plotUrls = ed.plotUrls || new Map();
  const r = ed.repl;
  const names = (plots || []).slice(-4).reverse();
  if (!names.length || !r) return null;
  return h("div", { class: "code-plots" }, h("h4", {}, "Charts ", h("span", { class: "muted small" }, "(plt.show())")),
    names.map((n) => {
      const key = r.id + "/" + n;
      const img = h("img", { alt: "Chart " + n, class: "code-plot", title: "Click to see it bigger", onclick: () => showPlot(img.src) });
      if (ed.plotUrls.has(key)) img.src = ed.plotUrls.get(key);
      else {
        fetch("/api/editor/plot?session=" + r.id + "&name=" + encodeURIComponent(n), { headers: { Authorization: "Bearer " + token } })
          .then((x) => (x.ok ? x.blob() : null))
          .then((b) => { if (b) { const u = URL.createObjectURL(b); ed.plotUrls.set(key, u); img.src = u; } });
      }
      return img;
    }));
}

function showPlot(src) {
  if (!src) return;
  const box = h("div", { class: "code-overlay", onclick: () => box.remove() }, h("img", { src, alt: "Chart", class: "code-plot-big" }));
  document.body.append(box);
}

// ---------- a task's changes to your open file ----------

// While a task works in this folder, look at the open file every few
// seconds; a change it made shows in place, highlighted, to accept or
// reject. With unsaved edits of your own, Forge asks which copy to keep.
function watchDisk() {
  if (ed.diskTimer) return;
  ed.diskTimer = setInterval(async () => {
    if (!location.hash.startsWith("#/editor") || document.hidden) return;
    const f = ed.files.get(ed.active);
    if (!f || f.saving || f.incoming || f.changed) return;
    const busy = ((ed.info && ed.info.busy) || []).some((b) => b.same_files);
    ed.diskTick = (ed.diskTick || 0) + 1;
    if (!busy && ed.diskTick % 5) return;
    try {
      const q = "folder=" + encodeURIComponent(ed.folder) + "&path=" + encodeURIComponent(f.rel);
      const s = await api("GET", "/api/editor/stat?" + q);
      if (!s.hash || s.hash === f.hash || f.saving) return;
      const r = await api("GET", "/api/editor/file?" + q);
      if (r.hash === f.hash) return;
      if (!f.saved) { f.changed = { text: r.text, hash: r.hash }; drawCodeBanner(); return; }
      showIncoming(f, r);
    } catch { /* looked again next time */ }
  }, 3000);
}

function showIncoming(f, r) {
  const now = f.view.state.doc.toString();
  const change = wholeLines(now, r.text, textChange(now, r.text));
  const old = now.slice(change.from, change.to);
  f.hash = r.hash;
  f.quietChange = true;
  f.view.dispatch({ changes: change });
  const end = change.from + change.insert.length;
  f.incoming = { from: change.from, to: end, old, text: r.text };
  markAsk(f, change.from, end, old);
  f.view.dispatch({ effects: ed.cm.EditorView.scrollIntoView(change.from, { y: "center" }) });
  const who = ((ed.info && ed.info.busy) || []).find((b) => b.same_files);
  f.incoming.who = who ? "Task #" + who.task_id + " " + who.title : "Another program";
  drawCodeBanner();
}

function acceptIncoming(f) {
  markAsk(f, null);
  f.incoming = null;
  drawCodeBanner();
}

// Put your text back and save it over the task's.
function rejectIncoming(f) {
  const x = f.incoming;
  if (!x) return;
  markAsk(f, null);
  f.incoming = null;
  if (f.view.state.sliceDoc(x.from, x.to).length === x.to - x.from) f.view.dispatch({ changes: { from: x.from, to: x.to, insert: x.old } });
  saveCodeFile(f.rel, false);
  drawCodeBanner();
}

function incomingBanner(f) {
  if (!f || !f.incoming) return null;
  return h("div", { class: "banner aside" },
    h("b", {}, f.incoming.who), " changed this file. Its change is highlighted, with what was there struck through.",
    h("div", { class: "row", style: "margin-top:6px;gap:8px" },
      h("button", { type: "button", class: "small primary", onclick: () => acceptIncoming(f) }, "Accept"),
      h("button", { type: "button", class: "small", onclick: () => rejectIncoming(f) }, "Reject (put mine back)")));
}

// ---------- completions as you type ----------

function ghostField(cm) {
  if (!ed.ghostExt) {
    const set = cm.StateEffect.define();
    class Ghost extends cm.WidgetType {
      constructor(text) { super(); this.text = text; }
      eq(o) { return o.text === this.text; }
      toDOM() { return h("span", { class: "cm-ghost", "aria-hidden": "true" }, this.text); }
    }
    const field = cm.StateField.define({
      create: () => null,
      update(g, tr) {
        for (const e of tr.effects) if (e.is(set)) return e.value;
        return tr.docChanged || tr.selection ? null : g;
      },
      provide: (f) => cm.EditorView.decorations.from(f, (g) => (g ? cm.Decoration.set([cm.Decoration.widget({ widget: new Ghost(g.text), side: 1 }).range(g.pos)]) : cm.Decoration.none)),
    });
    const keys = cm.Prec.highest(cm.keymap.of([
      { key: "Tab", run: (view) => {
        const g = view.state.field(field, false);
        if (!g) return false;
        view.dispatch({ changes: { from: g.pos, insert: g.text }, selection: { anchor: g.pos + g.text.length } });
        return true;
      } },
      { key: "Escape", run: (view) => { if (!view.state.field(field, false)) return false; view.dispatch({ effects: set.of(null) }); return true; } },
    ]));
    ed.ghostExt = { set, ext: [field, keys] };
  }
  return ed.ghostExt.ext;
}

function completeModel() { return readStore("forge-code-complete") || ""; }

function completeSetting() {
  const models = [["", "Off"], ...(ed.models || []).map((m) => [m, m])];
  const cur = completeModel();
  if (cur && !models.some((m) => m[0] === cur)) models.push([cur, cur]);
  if (!ed.modelsAsked) {
    ed.modelsAsked = true;
    api("GET", "/api/editor/models").then((r) => { ed.models = r.models; drawCodeSide(); }).catch(() => {});
  }
  return [h("label", { class: "small row", style: "gap:6px;align-items:center" }, "Model",
    select(models, cur, { class: "small code-ask-pick", "aria-label": "Model for completions", onchange: (e) => writeStore("forge-code-complete", e.target.value) })),
  h("p", { class: "muted small" }, "A small, fast model is best (Tab takes the grey text, Esc drops it). It runs on this PC.")];
}

function codeTyped(rel, u) {
  if (!completeModel() || !u.transactions.some((t) => t.isUserEvent("input"))) return;
  clearTimeout(ed.ghostTimer);
  ed.ghostTimer = setTimeout(() => askGhost(rel), 650);
}

async function askGhost(rel) {
  const f = ed.files.get(rel);
  const model = completeModel();
  if (!f || !model || ed.active !== rel) return;
  const s = f.view.state, sel = s.selection.main;
  if (!sel.empty) return;
  const line = s.doc.lineAt(sel.head);
  if (!completeHere(line.text, sel.head - line.from)) return;
  const doc = s.doc;
  const ask = ++ed.ghostAsk;
  try {
    const r = await api("POST", "/api/editor/complete", { path: f.rel, before: doc.sliceString(Math.max(0, sel.head - 4000), sel.head), after: doc.sliceString(sel.head, Math.min(doc.length, sel.head + 1000)), model });
    // Only if nothing moved while the model thought.
    if (ask !== ed.ghostAsk || f.view.state.doc !== doc || f.view.state.selection.main.head !== sel.head || !r.text) return;
    f.view.dispatch({ effects: ed.ghostExt.set.of({ pos: sel.head, text: r.text }) });
  } catch { /* no grey text this time */ }
}
ed.ghostAsk = 0;
