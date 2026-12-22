// ---------- Code: a calm editor for your own code ----------

// Open a folder (a project's, an epic's, one you opened before, any folder
// on this PC, or Forge's scratch folder), edit its files, and run them
// where they belong: Python on this PC, the folder's .venv, a conda
// environment, a container, or cargo for Rust. Runs show in the Terminal
// panel, which stays a Python prompt with the file's variables after a
// Python run, so a cell (`# %%`) runs into the same prompt.
//
// Python gets ty (types, hover, go to definition, rename) and ruff (tidy
// on Ctrl+S, lint); Rust gets rust-analyzer. They run on this PC; the
// editor (CodeMirror, vendored at /codemirror.js) talks to them through
// the service. Without them it is a plain, quiet editor.
//
// Tasks in the folder's project are told which file you have open and
// what you selected, so "this function" means something to them.

const ed = {
  cm: null, cmLoading: null,
  folder: readStore("forge-code-folder") || "",
  files: new Map(), active: null, order: [], opening: new Map(),
  tree: new Map(), open: new Set([""]),
  info: null, places: null, host: null, banner: null,
  clients: new Map(), run: null, repl: null,
  focusTimer: null, saveTimers: new Map(), versions: null,
};
const MAX_OPEN_FILES = 10;
const AUTOSAVE_MS = 1200;

// The CodeMirror bundle, loaded the first time the page opens.
function loadCodeMirror() {
  if (ed.cm) return Promise.resolve(ed.cm);
  if (!ed.cmLoading) {
    ed.cmLoading = new Promise((resolve, reject) => {
      const s = document.createElement("script");
      s.src = "/codemirror.js";
      s.onload = () => { ed.cm = window.ForgeCM; resolve(ed.cm); };
      s.onerror = () => { ed.cmLoading = null; reject(new Error("The editor didn't load: restart Forge and try again.")); };
      document.head.append(s);
    });
  }
  return ed.cmLoading;
}

// ---------- pure helpers (tested in ui-check) ----------

// A file:// URI for a path on this PC, in the form Forge uses both ways:
// lower-case drive letter, forward slashes, each part encoded.
function fileUri(path) {
  let p = String(path).replace(/\\/g, "/");
  const drive = p.match(/^([A-Za-z]):\//);
  if (drive) p = drive[1].toLowerCase() + ":" + p.slice(2);
  const parts = p.split("/").map((seg, i) => (i === 0 && /^[a-z]:$/.test(seg) ? seg : encodeURIComponent(seg)));
  const joined = parts.join("/");
  return "file://" + (joined.startsWith("/") ? "" : "/") + joined;
}
// Server messages name files in their own spelling of a Windows drive
// (D:, d%3A); bring them to Forge's.
function normUris(text) {
  return text.replace(/file:\/\/\/([A-Za-z])(?::|%3A|%3a)\//g, (_, d) => "file:///" + d.toLowerCase() + ":/");
}
function joinPath(folder, rel) {
  const sep = folder.includes("\\") ? "\\" : "/";
  return folder.replace(/[\\/]+$/, "") + sep + rel.split("/").join(sep);
}
function baseName(p) { return String(p).split(/[\\/]/).filter(Boolean).pop() || p; }

// The `# %%` cell around a line (1-based), from the file's lines: its code
// and name. With no markers, the whole file is one cell.
function cellAt(lines, line) {
  const marker = (l) => /^\s*#\s*%%/.test(l);
  let start = 0;
  for (let i = Math.min(line, lines.length) - 1; i >= 0; i--) if (marker(lines[i])) { start = i; break; }
  let end = lines.length;
  for (let i = start + 1; i < lines.length; i++) if (marker(lines[i])) { end = i; break; }
  const head = marker(lines[start]) ? lines[start] : "";
  const name = head.replace(/^\s*#\s*%%\s*/, "").trim();
  const code = lines.slice(start, end).join("\n");
  return { from: start + 1, to: end, name, code, next: end < lines.length ? end + 1 : null };
}

// ruff's findings as language-server diagnostics.
function ruffToLsp(list) {
  return (list || []).map((d) => ({
    range: { start: { line: Math.max(0, (d.line || 1) - 1), character: Math.max(0, (d.col || 1) - 1) },
      end: { line: Math.max(0, (d.end_line || d.line || 1) - 1), character: Math.max(0, (d.end_col || d.col || 1) - 1) } },
    severity: 2, source: "ruff", code: d.code || undefined, message: d.message || "",
  }));
}

// The smallest change that turns `a` into `b`: one replaced range.
function textChange(a, b) {
  let s = 0;
  while (s < a.length && s < b.length && a[s] === b[s]) s++;
  let ea = a.length, eb = b.length;
  while (ea > s && eb > s && a[ea - 1] === b[eb - 1]) { ea--; eb--; }
  return { from: s, to: ea, insert: b.slice(s, eb) };
}

// Hover and signature docs come from the language server as HTML made
// from its Markdown: keep only plain formatting tags, no attributes but
// class, no links.
const SAFE_TAGS = new Set(["P", "DIV", "SPAN", "CODE", "PRE", "EM", "STRONG", "B", "I", "UL", "OL", "LI", "BR", "HR", "H1", "H2", "H3", "H4", "H5", "H6", "BLOCKQUOTE", "TABLE", "THEAD", "TBODY", "TR", "TH", "TD"]);
function cleanHtml(html) {
  const doc = new DOMParser().parseFromString("<div>" + html + "</div>", "text/html");
  const walk = (node) => {
    for (const child of [...node.childNodes]) {
      if (child.nodeType === 1) {
        if (!SAFE_TAGS.has(child.tagName)) { child.replaceWith(document.createTextNode(child.textContent)); continue; }
        for (const a of [...child.attributes]) if (a.name !== "class") child.removeAttribute(a.name);
        walk(child);
      } else if (child.nodeType !== 3) child.remove();
    }
  };
  const root = doc.body.firstChild;
  walk(root);
  return root.innerHTML;
}

// ---------- the language servers ----------

// A transport for CodeMirror's LSP client: messages go to the service in
// order, answers come back by long polling.
function lspTransport(id, onEnded) {
  const handlers = [];
  const queue = [];
  let sending = false;
  let alive = true;
  const flush = async () => {
    if (sending || !queue.length) return;
    sending = true;
    try {
      while (queue.length && alive) {
        const messages = queue.splice(0, 50);
        await api("POST", "/api/editor/lsp/" + id + "/send", { messages });
      }
    } catch (e) { alive = false; onEnded(e.message); } finally { sending = false; }
  };
  const t = {
    extra: [],
    send(m) { queue.push(m); Promise.resolve().then(flush); },
    subscribe(h) { handlers.push(h); },
    unsubscribe(h) { const i = handlers.indexOf(h); if (i >= 0) handlers.splice(i, 1); },
    deliver(text) { for (const h of handlers.slice()) { try { h(text); } catch (e) { console.warn(e); } } },
    stop() { alive = false; },
  };
  (async () => {
    let after = 0;
    while (alive) {
      try {
        const r = await api("GET", "/api/editor/lsp/" + id + "?after=" + after + "&wait=20");
        for (const [n, body] of r.messages) { after = n; t.deliver(normUris(body)); }
        if (r.ended) { alive = false; onEnded(r.ended); }
      } catch (e) {
        alive = false;
        if (!(e instanceof NeedToken)) onEnded(e.message);
      }
    }
  })();
  return t;
}

// ty's own diagnostics and ruff's, shown together.
function publishMerged(entry, uri) {
  const f = [...ed.files.values()].find((x) => x.uri === uri);
  const ty = (entry.ty.get(uri) || []);
  const ruff = f ? f.ruff : [];
  entry.transport.deliver(JSON.stringify({ jsonrpc: "2.0", method: "textDocument/publishDiagnostics", params: { uri, diagnostics: ty.concat(ruff) } }));
}

// The client for a folder and language, started once.
async function lspClient(language) {
  if (language !== "python" && language !== "rust") return null;
  const key = ed.folder + "|" + language + "|" + codeTarget();
  if (ed.clients.has(key)) return ed.clients.get(key);
  const pending = (async () => {
    const r = await api("POST", "/api/editor/lsp", { folder: ed.folder, language, target: codeTarget() });
    if (!r.id) return { missing: r.missing, install: r.install };
    const cm = await loadCodeMirror();
    const entry = { id: r.id, program: r.program, ty: new Map(), ended: null };
    entry.transport = lspTransport(r.id, (why) => { entry.ended = why; ed.clients.delete(key); drawCodeSide(); });
    // Keep ty's diagnostics per file, and pass them on joined with ruff's.
    const inner = entry.transport.deliver;
    entry.transport.deliver = (text) => {
      if (text.includes("\"textDocument/publishDiagnostics\"")) {
        try {
          const m = JSON.parse(text);
          if (m.method === "textDocument/publishDiagnostics") {
            entry.ty.set(m.params.uri, m.params.diagnostics || []);
            const f = [...ed.files.values()].find((x) => x.uri === m.params.uri);
            if (f && f.ruff.length) { m.params.diagnostics = m.params.diagnostics.concat(f.ruff); text = JSON.stringify(m); }
          }
        } catch { /* passed on as it came */ }
      }
      inner(text);
    };
    entry.client = new cm.LSPClient({ rootUri: fileUri(ed.folder), timeout: 10000, sanitizeHTML: cleanHtml, extensions: cm.languageServerExtensions() }).connect(entry.transport);
    // Go to a definition in another file: open it here.
    entry.client.workspace.displayFile = async (uri) => {
      const prefix = fileUri(ed.folder) + "/";
      if (!uri.startsWith(prefix)) { toast("That's outside the open folder: " + decodeURIComponent(uri.replace(/^file:\/\/\//, ""))); return null; }
      const rel = uri.slice(prefix.length).split("/").map(decodeURIComponent).join("/");
      await openCodeFile(rel);
      const f = ed.files.get(rel);
      return f ? f.view : null;
    };
    return entry;
  })();
  ed.clients.set(key, pending);
  try {
    const entry = await pending;
    if (!entry.client) ed.clients.delete(key);
    return entry;
  } catch (e) {
    ed.clients.delete(key);
    return { error: e.message };
  }
}

// ---------- files ----------

// The place picked for this folder, if it fits the open file (a conda env
// picked for Python doesn't apply to a Rust file).
function codeTarget() {
  const t = readStore("forge-code-target:" + ed.folder) || "pc";
  const known = ed.info && ed.info.targets;
  return !known || known.some((k) => k.id === t) ? t : "pc";
}

async function openCodeFolder(folder) {
  if (!folder || !(await saveOpenFiles())) return;
  for (const f of ed.files.values()) if (f.view) f.view.destroy();
  ed.files.clear(); ed.order = []; ed.active = null;
  ed.tree.clear(); ed.open = new Set([""]);
  ed.info = null; ed.versions = null;
  ed.folder = folder;
  writeStore("forge-code-folder", folder);
  await loadCodeDir("");
  await loadCodeInfo();
  const last = readStore("forge-code-file:" + folder);
  if (last) await openCodeFile(last).catch(() => {});
  await pickUpRuns().catch(() => {});
  render(true);
}

// Runs and Python prompts this page started keep going when Forge
// restarts (or the window opens again): pick the newest one back up, so
// cells go to the same prompt and Variables shows what it holds.
async function pickUpRuns() {
  if (ed.run || codeReadOnly()) return;
  const r = await api("GET", "/api/editor/running?folder=" + encodeURIComponent(ed.folder));
  const live = (r.runs || []).filter((x) => !x.ended && x.mode !== "pip-add" && x.mode !== "pip-remove");
  const run = live.sort((a, b) => b.session - a.session)[0];
  if (!run) return;
  ed.run = run.session;
  if (run.vars) {
    ed.repl = { id: run.session, folder: ed.folder, target: run.target || codeTarget(), vars: true };
    watchVars();
  }
  if (run.reconnected) toast((run.vars ? "Your Python prompt" : "Your run of " + run.path) + " kept running while Forge restarted");
}

async function loadCodeDir(rel) {
  const r = await api("GET", "/api/editor/list?folder=" + encodeURIComponent(ed.folder) + "&path=" + encodeURIComponent(rel));
  ed.tree.set(rel, r);
  return r;
}

async function loadCodeInfo() {
  if (!ed.folder) return;
  // A phone reads only: no places to run, no helpers.
  if (codeReadOnly()) { ed.info = { targets: [], helpers: [], busy: [], read_only: true }; return; }
  const path = ed.active || "";
  ed.info = await api("GET", "/api/editor/info?folder=" + encodeURIComponent(ed.folder) + "&path=" + encodeURIComponent(path) + "&target=" + encodeURIComponent(codeTarget()));
  if (ed.info.targets && !ed.info.targets.some((t) => t.id === codeTarget())) writeStore("forge-code-target:" + ed.folder, "");
}

// The editor's look: Forge's colours, syntax by class (style.css has the
// light and dark colours).
function codeTheme(cm) {
  const hl = cm.HighlightStyle.define([
    { tag: [cm.tags.keyword, cm.tags.controlKeyword, cm.tags.operatorKeyword, cm.tags.modifier], class: "cm-k" },
    { tag: [cm.tags.string, cm.tags.special(cm.tags.string), cm.tags.regexp], class: "cm-s" },
    { tag: [cm.tags.function(cm.tags.variableName), cm.tags.function(cm.tags.propertyName), cm.tags.macroName], class: "cm-f" },
    { tag: [cm.tags.comment, cm.tags.lineComment, cm.tags.blockComment], class: "cm-c" },
    { tag: [cm.tags.number, cm.tags.bool, cm.tags.null, cm.tags.atom], class: "cm-n" },
    { tag: [cm.tags.typeName, cm.tags.className, cm.tags.namespace], class: "cm-t" },
    { tag: [cm.tags.definition(cm.tags.variableName), cm.tags.self], class: "cm-d" },
    { tag: [cm.tags.heading], class: "cm-h" },
    { tag: [cm.tags.invalid], class: "cm-bad" },
  ]);
  return [cm.syntaxHighlighting(hl), cm.EditorView.theme({
    "&": { height: "100%", fontSize: "var(--code-font, 14px)" },
    ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "1.55" },
    ".cm-gutters": { border: "none" },
  })];
}

function codeKeys(cm, rel) {
  return cm.Prec.high(cm.keymap.of([
    { key: "Mod-s", preventDefault: true, run: () => { saveCodeFile(rel, true); return true; } },
    { key: "F5", preventDefault: true, run: () => { runCode("file"); return true; } },
    { key: "Mod-Enter", preventDefault: true, run: () => { runCell(false); return true; } },
    { key: "Shift-Enter", run: () => { if (ed.files.get(rel).language !== "python") return false; runCell(true); return true; } },
    { key: "Mod-/", run: cm.toggleComment },
    { key: "Mod-k", preventDefault: true, run: () => { openAsk(); return true; } },
    { key: "Alt-ArrowLeft", preventDefault: true, run: () => { codeBack(); return true; } },
  ]));
}

// The page's style nonce (see index_page in ui.rs), so CodeMirror's own
// <style> tags pass the window's content security policy.
function cspNonce() {
  const m = document.querySelector('meta[name="csp-nonce"]');
  return m ? m.getAttribute("content") || "" : "";
}

async function openCodeFile(rel) {
  if (ed.files.has(rel)) { showCodeFile(rel); return; }
  // Opening waits for the file and its language server, so a second click
  // meanwhile waits for the first rather than opening it twice.
  const key = ed.folder + "|" + rel;
  if (!ed.opening.has(key)) ed.opening.set(key, loadCodeFile(rel).finally(() => ed.opening.delete(key)));
  await ed.opening.get(key);
}

async function loadCodeFile(rel) {
  const folder = ed.folder;
  const cm = await loadCodeMirror();
  const r = await api("GET", "/api/editor/file?folder=" + encodeURIComponent(ed.folder) + "&path=" + encodeURIComponent(rel));
  const lang = cm.languageFor(rel);
  const uri = fileUri(joinPath(ed.folder, rel));
  const f = { rel, folder, uri, hash: r.hash, crlf: r.crlf, language: r.language, saved: true, saving: false, changed: null, ruff: [], lsp: null, view: null };
  const exts = [
    cm.lineNumbers(), cm.highlightActiveLineGutter(), cm.highlightSpecialChars(), cm.history(), cm.foldGutter(),
    cm.drawSelection(), cm.dropCursor(), cm.EditorState.allowMultipleSelections.of(true), cm.indentOnInput(),
    cm.bracketMatching(), cm.closeBrackets(), cm.autocompletion(), cm.rectangularSelection(), cm.crosshairCursor(),
    cm.highlightActiveLine(), cm.highlightSelectionMatches(), cm.lintGutter(),
    cm.indentUnit.of(r.language === "python" || r.language === "rust" ? "    " : "  "),
    codeKeys(cm, rel),
    cm.keymap.of([...cm.closeBracketsKeymap, ...cm.defaultKeymap, ...cm.searchKeymap, ...cm.historyKeymap, ...cm.foldKeymap, ...cm.completionKeymap, ...cm.lintKeymap, cm.indentWithTab]),
    lang.ext, codeTheme(cm),
    r.language === "python" ? [breakpointsFor(cm, rel, r.text), cellGutter(cm)] : [],
    askField(cm).field,
    codeNotesExt(cm),
    cm.EditorView.cspNonce.of(cspNonce()),
    cm.EditorView.updateListener.of((u) => {
      const me = ed.files.get(rel);
      if (u.docChanged) {
        // A change a task made on disk, shown here: nothing to save.
        if (me && me.quietChange) me.quietChange = false;
        else codeChanged(rel);
        codeTyped(rel, u);
        outlineSoon();
      }
      if (u.selectionSet || u.docChanged) codeFocusSoon();
      if (u.selectionSet && !u.docChanged) noteJump(rel, u.startState.selection.main.head, u.state);
    }),
    ghostField(cm),
  ];
  if (r.read_only || codeReadOnly()) exts.push(cm.EditorState.readOnly.of(true));
  const entry = codeReadOnly() ? null : await lspClient(r.language);
  if (ed.folder !== folder) return; // another folder was opened meanwhile
  if (entry && entry.client) { exts.push(entry.client.plugin(uri, lang.id)); f.lsp = entry; }
  f.view = new cm.EditorView({ doc: r.text, extensions: exts });
  ed.files.set(rel, f);
  ed.order.push(rel);
  // Ten files at most: the oldest saved one closes.
  while (ed.order.length > MAX_OPEN_FILES) {
    const old = ed.order.find((p) => p !== rel && ed.files.get(p).saved);
    if (!old) break;
    closeCodeFile(old, true);
  }
  showCodeFile(rel);
  loadCodeNotes(rel);
  if (r.language === "python" && !codeReadOnly()) lintCode(rel);
}

function showCodeFile(rel) {
  const prev = ed.files.get(ed.active);
  if (prev && ed.active !== rel && prev.view) pushBack(ed.active, prev.view.state.selection.main.head);
  ed.active = rel;
  writeStore("forge-code-file:" + ed.folder, rel);
  ed.versions = null;
  drawCodeEditor();
  drawCodeAsk();
  ed.git = null;
  loadCodeInfo().then(() => { drawCodeSide(); drawCodeHead(); }).catch(() => {});
  drawCodeUsage();
  codeFocusSoon();
}

async function closeCodeFile(rel, quiet) {
  const f = ed.files.get(rel);
  if (!f) return;
  if (!f.saved && !quiet && (!(await savedOrLeft(f)) || ed.files.get(rel) !== f)) return;
  clearTimeout(ed.saveTimers.get(rel));
  f.view.destroy();
  ed.files.delete(rel);
  ed.order = ed.order.filter((p) => p !== rel);
  if (ed.active === rel) ed.active = ed.order[ed.order.length - 1] || null;
  if (!quiet) { drawCodeEditor(); drawCodeHead(); }
}
// Save a file that is about to close. When it can't be saved (it changed on
// disk, say), closing would lose what you typed, so you decide.
async function savedOrLeft(f) {
  await saveCodeFile(f.rel, false);
  return f.saved || confirm(baseName(f.rel) + " couldn't be saved. Close it anyway and lose your last changes?");
}
async function saveOpenFiles() {
  for (const f of [...ed.files.values()]) if (!f.saved && !(await savedOrLeft(f))) return false;
  return true;
}

function codeChanged(rel) {
  const f = ed.files.get(rel);
  if (!f) return;
  f.saved = false;
  drawCodeTabs();
  clearTimeout(ed.saveTimers.get(rel));
  ed.saveTimers.set(rel, setTimeout(() => saveCodeFile(rel, false), AUTOSAVE_MS));
}

// Save: as you type (after a pause), or Ctrl+S, which tidies Python with
// ruff first when it's on.
// One save at a time: one asked for while another is on its way follows it,
// so what you typed meanwhile is saved too.
async function saveCodeFile(rel, tidy, force) {
  const f = ed.files.get(rel);
  if (!f) return;
  clearTimeout(ed.saveTimers.get(rel));
  const before = f.wants || {};
  f.wants = { tidy: tidy || before.tidy, force: force || before.force };
  if (!f.saving) f.saving = saveAsked(f);
  await f.saving;
}
async function saveAsked(f) {
  while (f.wants) {
    const { tidy, force } = f.wants;
    f.wants = null;
    await writeCodeFile(f, tidy, force);
  }
  f.saving = null;
  drawCodeTabs();
  drawCodeBanner();
}

async function writeCodeFile(f, tidy, force) {
  const rel = f.rel;
  try {
    if (tidy && f.language === "python" && readStore("forge-code-tidy") !== "off") await tidyCode(rel, true);
    const text = f.view.state.doc.toString();
    const r = await api("POST", "/api/editor/file", { folder: f.folder, path: rel, text, base: force ? "" : f.hash, crlf: f.crlf });
    if (r.result === "changed") {
      f.changed = { text: r.text, hash: r.hash };
    } else {
      f.hash = r.hash;
      f.changed = null;
      f.saved = f.view.state.doc.toString() === text;
      notesMoved(rel);
      if (f.language === "python" && ed.files.get(rel) === f) lintCode(rel);
      if (tidy) toast("Saved");
    }
  } catch (e) {
    toast(e.message, true);
  }
}

// A change made on disk (a task, another program) while you edited.
function takeTheirs(rel) {
  const f = ed.files.get(rel);
  if (!f || !f.changed) return;
  const now = f.view.state.doc.toString();
  f.view.dispatch({ changes: textChange(now, f.changed.text) });
  f.hash = f.changed.hash;
  f.changed = null;
  f.saved = true;
  clearTimeout(ed.saveTimers.get(rel));
  drawCodeTabs();
  drawCodeBanner();
  toast("Loaded the copy on disk. Ctrl+Z brings yours back.");
}

async function tidyCode(rel, quiet) {
  const f = ed.files.get(rel);
  const text = f.view.state.doc.toString();
  const r = await api("POST", "/api/editor/ruff", { folder: f.folder, path: rel, text, target: codeTarget(), action: "format" });
  if (r.missing) { if (!quiet) toast("ruff isn't installed: see Python help on the right", true); return; }
  if (r.error) { if (!quiet) toast("ruff couldn't tidy it: " + r.error, true); return; }
  if (typeof r.text === "string" && r.text !== text && f.view.state.doc.toString() === text) f.view.dispatch({ changes: textChange(text, r.text) });
}

async function lintCode(rel) {
  const f = ed.files.get(rel);
  if (!f || f.language !== "python") return;
  try {
    const r = await api("POST", "/api/editor/ruff", { folder: f.folder, path: rel, text: f.view.state.doc.toString(), target: codeTarget(), action: "check" });
    f.ruff = r.diagnostics ? ruffToLsp(r.diagnostics) : [];
  } catch { f.ruff = []; }
  if (f.lsp && f.lsp.transport && !f.lsp.ended) publishMerged(f.lsp, f.uri);
  else showOwnDiagnostics(f);
  drawCodeSide();
}

// Without a language server, ruff's findings go straight on the editor.
function showOwnDiagnostics(f) {
  const cm = ed.cm;
  const doc = f.view.state.doc;
  const pos = (p) => { const line = doc.line(Math.min(doc.lines, p.line + 1)); return Math.min(line.to, line.from + p.character); };
  const list = f.ruff.map((d) => ({ from: pos(d.range.start), to: Math.max(pos(d.range.start), pos(d.range.end)), severity: "warning", source: "ruff", message: (d.code ? d.code + " " : "") + d.message }));
  f.view.dispatch(cm.setDiagnostics(f.view.state, list));
}

// What you have open, for tasks in the same project.
function codeFocusSoon() {
  clearTimeout(ed.focusTimer);
  if (codeReadOnly()) return;
  ed.focusTimer = setTimeout(() => {
    const f = ed.files.get(ed.active);
    if (!f) return;
    const s = f.view.state;
    const sel = s.selection.main;
    const body = { folder: ed.folder, file: f.rel, from_line: 0, to_line: 0, excerpt: "" };
    if (!sel.empty) {
      body.from_line = s.doc.lineAt(sel.from).number;
      body.to_line = s.doc.lineAt(sel.to).number;
      body.excerpt = s.sliceDoc(sel.from, sel.to);
    }
    api("POST", "/api/editor/focus", body).catch(() => {});
  }, 1000);
}

// ---------- running ----------

async function runCode(mode) {
  const f = ed.files.get(ed.active);
  if (!f) return toast("Open a file to run first", true);
  if (!f.saved) await saveCodeFile(f.rel, false);
  try {
    const setup = mode === "file" ? runSetup(f.rel) : { args: "", env: [] };
    const r = await api("POST", "/api/editor/run", { folder: ed.folder, path: f.rel, target: codeTarget(), mode, replace: ed.run, args: setup.args, env: setup.env });
    ed.run = r.session;
    ed.repl = f.language === "python" && (mode === "file" || mode === "repl") ? { id: r.session, folder: ed.folder, target: codeTarget(), vars: !!r.vars } : null;
    ed.vars = null;
    openTerminal(r.session);
    watchVars();
    watchUsage();
  } catch (e) { toast(e.message, true); }
}

// Ctrl+Enter: the cell around the cursor (or what you selected) into the
// Python prompt, opening one if there is none. Shift+Enter moves on to
// the next cell.
async function runCell(advance, atLine) {
  const f = ed.files.get(ed.active);
  if (!f) return;
  if (f.language !== "python") return runCode("file");
  const s = f.view.state;
  const sel = s.selection.main;
  let code, name, line, next = null;
  if (!sel.empty && !atLine) { code = s.sliceDoc(sel.from, sel.to); name = "selection"; line = s.doc.lineAt(sel.from).number; }
  else {
    const c = cellAt(s.doc.toString().split("\n"), atLine || s.doc.lineAt(sel.head).number);
    code = c.code; name = c.name || "cell"; next = c.next; line = c.from;
  }
  const same = ed.repl && ed.repl.folder === ed.folder && ed.repl.target === codeTarget();
  try {
    const r = await api("POST", "/api/editor/run", { folder: ed.folder, path: f.rel, target: codeTarget(), mode: "cell", code, cell_name: name, line, session: same ? ed.repl.id : null, replace: same ? null : ed.run });
    if (!same || ed.repl.id !== r.session) ed.vars = null;
    ed.repl = { id: r.session, folder: ed.folder, target: codeTarget(), vars: !!r.vars };
    ed.run = r.session;
    openTerminal(r.session);
    watchVars();
    watchUsage();
  } catch (e) { toast(e.message, true); }
  if (advance && next) {
    const line = f.view.state.doc.line(Math.min(next + 1, f.view.state.doc.lines));
    f.view.dispatch({ selection: { anchor: line.from }, scrollIntoView: true });
  }
  f.view.focus();
}

// The Variables panel follows the Python prompt while the Code page is
// open and the window is in front.
function watchVars() {
  if (ed.varsTimer) return;
  ed.varsTimer = setInterval(async () => {
    const r = ed.repl;
    if (!r || !r.vars || !document.getElementById("code-vars")) {
      if (!r || !r.vars) { clearInterval(ed.varsTimer); ed.varsTimer = null; }
      return;
    }
    if (document.hidden) return;
    try {
      const v = await api("GET", "/api/editor/vars?session=" + r.id);
      if (JSON.stringify(v) !== JSON.stringify(ed.vars)) { ed.vars = v; drawCodeVars(); }
      if (v.ended || v.none) { clearInterval(ed.varsTimer); ed.varsTimer = null; }
    } catch { /* tried again next time */ }
  }, 1500);
}

function drawCodeVars() {
  const el = document.getElementById("code-vars");
  if (!el) return;
  const v = ed.vars;
  const rows = v && v.vars ? v.vars : [];
  refill(el, h("h4", {}, "Variables", rows.length ? " (" + rows.length + ")" : ""),
    !ed.repl || !ed.repl.vars ? h("p", { class: "muted small" }, "Run a Python file or cell on this PC and its variables show here.")
      : v && v.ended ? h("p", { class: "muted small" }, "The Python prompt has ended. Run again to start a new one.")
        : !rows.length ? h("p", { class: "muted small" }, "None yet.")
          : h("table", { class: "code-vars small" },
            h("thead", {}, h("tr", {}, h("th", {}, "Name"), h("th", {}, "Type"), h("th", {}, "Size"), h("th", {}, "Value"))),
            h("tbody", {}, rows.map((r) => h("tr", {},
              h("td", {}, h("code", {}, r.name)), h("td", { class: "muted" }, r.kind), h("td", { class: "muted" }, r.size || ""),
              h("td", { title: r.value }, h("code", {}, r.value)))))),
    v && v.more && h("p", { class: "muted small" }, "Only the first 300 names show."),
    v && drawCodePlots(el, v.plots));
}

// A ▶ beside each `# %%` line: runs that cell in the Python prompt.
function cellGutter(cm) {
  class RunMarker extends cm.GutterMarker {
    toDOM() { return h("span", { class: "code-cell-run", title: "Run this cell (Ctrl+Enter)" }, "▶"); }
  }
  const marker = new RunMarker();
  return cm.gutter({
    class: "code-cell-gutter",
    lineMarker(view, line) { return /^\s*#\s*%%/.test(view.state.doc.sliceString(line.from, line.to)) ? marker : null; },
    domEventHandlers: {
      mousedown(view, line) {
        if (!/^\s*#\s*%%/.test(view.state.doc.sliceString(line.from, line.to))) return false;
        runCell(false, view.state.doc.lineAt(line.from).number);
        return true;
      },
    },
  });
}

// ---------- drawing ----------

function codeTreeRows(rel, depth) {
  const r = ed.tree.get(rel);
  if (!r) return [];
  const rows = [];
  for (const e of r.entries) {
    if (e.dir) {
      const open = ed.open.has(e.path);
      rows.push(h("button", { type: "button", class: "code-node dir", style: "--d:" + depth, "aria-expanded": open ? "true" : "false",
        onclick: async () => {
          if (open) ed.open.delete(e.path);
          else { ed.open.add(e.path); if (!ed.tree.has(e.path)) await loadCodeDir(e.path).catch((x) => toast(x.message, true)); }
          drawCodeTree();
        } }, (open ? "▾ " : "▸ ") + e.name));
      if (open) rows.push(...codeTreeRows(e.path, depth + 1));
    } else {
      rows.push(h("button", { type: "button", class: "code-node" + (e.path === ed.active ? " on" : ""), style: "--d:" + depth, title: e.path,
        onclick: () => openCodeFile(e.path).catch((x) => toast(x.message, true)) }, e.name));
    }
  }
  if (r.more) rows.push(h("div", { class: "muted small", style: "padding-left:12px" }, "…more files than the list shows"));
  return rows;
}

function drawCodeTree() {
  const el = document.getElementById("code-tree");
  if (!el) return;
  const newThing = (dir) => act(async () => {
    const said = prompt(dir ? "New folder (a path inside this folder):" : "New file (a path inside this folder, e.g. notes.py):");
    const name = (said || "").trim().replace(/\\/g, "/");
    if (!name) return;
    await api("POST", "/api/editor/new", { folder: ed.folder, path: name, dir });
    toast(dir ? "Folder made" : "File made");
    const parent = name.includes("/") ? name.slice(0, name.lastIndexOf("/")) : "";
    await loadCodeDir(parent).catch(() => {});
    if (parent) ed.open.add(parent);
    drawCodeTree();
    if (!dir) await openCodeFile(name);
  });
  refill(el,
    h("div", { class: "code-tree-head" },
      h("b", { title: ed.folder }, baseName(ed.folder)),
      h("span", { class: "row", style: "gap:4px" },
        !codeReadOnly() && h("button", { type: "button", class: "small", title: "New file", onclick: newThing(false) }, "+ File"),
        !codeReadOnly() && h("button", { type: "button", class: "small", title: "New folder", onclick: newThing(true) }, "+ Folder"),
        h("button", { type: "button", class: "small", title: "Read the folder again", "aria-label": "Refresh the file list",
          onclick: act(async () => { for (const k of [...ed.tree.keys()]) await loadCodeDir(k).catch(() => ed.tree.delete(k)); drawCodeTree(); }) }, "↻"))),
    h("div", { class: "code-nodes" }, codeTreeRows("", 0)),
    h("button", { type: "button", class: "link small", style: "margin-top:10px", onclick: () => { ed.folder = ""; writeStore("forge-code-folder", ""); render(true); } }, "Open another folder…"));
}

function drawCodeTabs() {
  const el = document.getElementById("code-tabs");
  if (!el) return;
  refill(el, ed.order.map((rel) => {
    const f = ed.files.get(rel);
    return h("span", { class: "code-tab" + (rel === ed.active ? " on" : "") },
      h("button", { type: "button", class: "code-tab-name", title: rel, onclick: () => showCodeFile(rel) }, baseName(rel), !f.saved ? h("span", { class: "code-dot", title: "Not saved yet" }, " •") : ""),
      h("button", { type: "button", class: "code-tab-x", "aria-label": "Close " + rel, onclick: () => closeCodeFile(rel) }, "×"));
  }));
}

function drawCodeEditor() {
  if (!ed.host) return;
  const f = ed.files.get(ed.active);
  if (!f) {
    refill(ed.host, h("div", { class: "code-empty muted" },
      h("p", {}, "Pick a file on the left, or make one with + File."),
      h("p", { class: "small" }, "F5 runs the file · Ctrl+Enter runs the # %% cell you're in · Ctrl+S tidies and saves · F12 goes to a definition · F2 renames")));
  } else if (ed.host.firstChild !== f.view.dom) {
    refill(ed.host, f.view.dom);
    f.view.requestMeasure();
    setTimeout(() => f.view.focus(), 0);
  }
  drawCodeTabs();
  drawCodeBanner();
  drawCodeTree();
}

// Above the editor: tasks working in this folder, and a change on disk.
function drawCodeBanner() {
  const el = document.getElementById("code-banner");
  if (!el) return;
  const f = ed.files.get(ed.active);
  const parts = [debugBanner(), incomingBanner(f)];
  if (f && f.changed) {
    parts.push(h("div", { class: "banner warn" },
      h("b", {}, baseName(f.rel) + " changed on disk since you opened it"), " (a task or another program). Your edits aren't saved over it yet.",
      h("div", { class: "row", style: "margin-top:6px;gap:8px" },
        h("button", { class: "small primary", onclick: () => takeTheirs(f.rel) }, "Load the copy on disk"),
        h("button", { class: "small", onclick: () => saveCodeFile(f.rel, false, true) }, "Keep mine and save"))));
  }
  for (const b of (ed.info && ed.info.busy) || []) {
    parts.push(h("div", { class: "banner aside" },
      h("a", { href: "#/tasks/" + b.task_id }, "Task #" + b.task_id + " " + b.title), b.same_files
        ? " is changing files in this folder right now. Save often; if it changes a file you have open, Forge asks which copy to keep."
        : " is working on a copy of this project. Its changes come back for you to review, so your edits here are safe."));
  }
  refill(el, parts);
}

function codeTargetPicker() {
  const targets = (ed.info && ed.info.targets) || [{ id: "pc", label: "This PC" }];
  return h("label", { class: "code-runs-in" }, h("span", { class: "muted small" }, "Runs in"),
    select(targets.map((t) => [t.id, t.label]), codeTarget(), { class: "small", onchange: async (e) => {
      writeStore("forge-code-target:" + ed.folder, e.target.value);
      ed.repl = null;
      await loadCodeInfo().catch(() => {});
      drawCodeSide();
    } }));
}

function drawCodeHead() {
  const el = document.getElementById("code-head");
  if (!el) return;
  const f = ed.files.get(ed.active);
  const lang = f ? f.language : "";
  const check = ed.info && ed.info.check;
  if (codeReadOnly()) {
    refill(el, h("div", { class: "code-where" }, h("span", { class: "muted", title: ed.folder }, baseName(ed.folder)), f ? [" / ", h("b", {}, f.rel)] : ""),
      h("span", { style: "flex:1" }), h("span", { class: "chip small" }, "Read only on this device"));
    return;
  }
  refill(el,
    h("div", { class: "code-where" }, ed.info && ed.info.project ? projectTag(ed.info.project) : "", " ", h("span", { class: "muted", title: ed.folder }, baseName(ed.folder)), f ? [" / ", h("b", {}, f.rel)] : ""),
    h("span", { style: "flex:1" }),
    codeTargetPicker(),
    h("button", { type: "button", class: "primary small code-zen-keep", disabled: !f, title: lang === "python" ? "Run the file, then a Python prompt with its variables (F5)" : "Run it (F5)", onclick: () => runCode("file") }, "▶ Run F5"),
    f && h("button", { type: "button", class: "small" + (hasSetup(f.rel) ? " on" : ""), title: hasSetup(f.rel) ? "This file's run setup: " + [runSetup(f.rel).args, ...runSetup(f.rel).env.map((e) => e[0] + "=" + e[1])].filter(Boolean).join(" ") : "Arguments and environment variables for Run", onclick: () => { ed.setupOpen = !ed.setupOpen; setupPanel(); } }, "⚙"),
    lang === "python" && h("button", { type: "button", class: "small", title: "Run under the debugger: stops at the breakpoints you set in the margin (F9 on a line)", onclick: () => debugCode() }, "Debug"),
    lang === "python" && h("button", { type: "button", class: "small", title: "Run the # %% cell you're in, or what you selected, in the Python prompt (Ctrl+Enter)", onclick: () => runCell(false) }, "Run cell"),
    (lang === "python" || lang === "rust") && h("button", { type: "button", class: "small", title: lang === "rust" ? "cargo test" : "pytest", onclick: () => runCode("test") }, "Tests"),
    (check || lang === "python" || lang === "rust") && h("button", { type: "button", class: "small", title: check ? "The project's check: " + check : lang === "rust" ? "cargo clippy" : "ruff check", onclick: () => runCode("check") }, "Check"),
    lang === "python" && h("button", { type: "button", class: "small deep-only", title: "A Python prompt in the place picked", onclick: () => runCode("repl") }, "Python prompt"),
    f && noteCounts(f.rel).open > 0 && h("button", { type: "button", class: "small", title: "One task works through this file's notes that no task is on yet", onclick: () => fixMyNotes(f.rel) }, "Fix my notes (" + noteCounts(f.rel).open + ")"),
    h("button", { type: "button", class: "small code-zen-keep", title: "Only the code, nothing else (Ctrl+Shift+Enter; Esc leaves)", onclick: () => codeFocusMode() }, document.body.classList.contains("code-zen") ? "Leave focus" : "Focus"));
}

// The side panel (Deep): language help, problems, earlier versions.
function drawCodeSide() {
  const el = document.getElementById("code-side");
  if (!el || !ed.info) return;
  const f = ed.files.get(ed.active);
  const help = (ed.info.helpers || []).map((x) => h("div", { class: "code-helper" },
    h("b", {}, x.name), " ",
    x.found ? h("span", { class: "ok small", title: x.found }, "found") : [h("span", { class: "muted small" }, "not installed "),
      x.install && h("button", { type: "button", class: "small", title: x.install, onclick: act(async () => {
        const r = await api("POST", "/api/editor/install", { program: x.name, folder: ed.folder, target: codeTarget() });
        openTerminal(r.session);
        ed.clients.clear();
      }, "Installing in the Terminal panel") }, "Install")]));
  const entry = f && f.lsp;
  const server = entry && (entry.ended ? h("p", { class: "small bad" }, (entry.program || "The language server") + " stopped: " + entry.ended) : h("p", { class: "muted small" }, (entry.program || "Language server") + " is helping with this file."));
  const problems = [];
  if (f) {
    const doc = f.view.state.doc;
    const seen = new Set();
    // The same finding can arrive twice while an edit is being checked again.
    if (ed.cm) ed.cm.forEachDiagnostic(f.view.state, (d) => { const k = d.from + "|" + d.message; if (!seen.has(k)) { seen.add(k); problems.push(d); } });
    problems.sort((a, b) => a.from - b.from);
    problems.splice(40);
    problems.forEach((d, i) => { problems[i] = h("button", { type: "button", class: "code-problem " + d.severity, onclick: () => { f.view.dispatch({ selection: { anchor: d.from }, scrollIntoView: true }); f.view.focus(); } },
      h("span", { class: "muted small" }, "line " + doc.lineAt(d.from).number + " "), (d.source ? d.source + ": " : "") + d.message); });
  }
  const tidy = readStore("forge-code-tidy") !== "off";
  refill(el,
    h("div", { id: "code-notes-side" }),
    f && (f.language === "python" || f.language === "rust") && h("section", {},
      h("h4", {}, f.language === "python" ? "Python help" : "Rust help"),
      help, server,
      f.language === "python" && h("label", { class: "small row", style: "gap:6px" }, h("input", { type: "checkbox", checked: tidy, onchange: (e) => writeStore("forge-code-tidy", e.target.checked ? "" : "off") }), "Tidy with ruff on Ctrl+S")),
    f && h("section", {}, h("h4", {}, "Problems", problems.length ? " (" + problems.length + ")" : ""), problems.length ? problems : h("p", { class: "muted small" }, "None found.")),
    f && h("section", { id: "code-outline" }),
    f && f.language === "python" && h("section", { id: "code-vars" }),
    f && f.language === "python" && h("section", { id: "code-packages" }),
    h("section", { id: "code-git" }),
    f && !codeReadOnly() && h("section", {}, h("h4", {}, "Complete as I type"), completeSetting()),
    lookSection(),
    f && h("section", {}, h("h4", {}, "Earlier versions"), codeVersions(f)),
    ed.info.project && h("p", { class: "muted small" }, "Tasks in ", h("b", {}, ed.info.project), " are told which file you have open here and what you selected."));
  drawCodeVars();
  drawCodePackages();
  drawCodeOutline();
  drawCodeGit();
  drawCodeNotesSide();
}

function codeVersions(f) {
  if (ed.versions === null) {
    ed.versions = "loading";
    api("GET", "/api/editor/versions?folder=" + encodeURIComponent(ed.folder) + "&path=" + encodeURIComponent(f.rel))
      .then((r) => { ed.versions = r.versions; drawCodeSide(); }).catch(() => { ed.versions = []; });
    return h("p", { class: "muted small" }, "Looking…");
  }
  if (ed.versions === "loading") return h("p", { class: "muted small" }, "Looking…");
  if (!ed.versions.length) return h("p", { class: "muted small" }, "Each save keeps the one before it here, for 30 days.");
  return ed.versions.slice(0, 15).map((v) => h("div", { class: "row spread small" },
    h("span", {}, ago(v.at), h("span", { class: "muted" }, " · " + v.lines + " lines")),
    h("button", { type: "button", class: "link small", title: "Put this version in the editor (Ctrl+Z undoes it)", onclick: act(async () => {
      const r = await api("GET", "/api/editor/version?folder=" + encodeURIComponent(ed.folder) + "&path=" + encodeURIComponent(f.rel) + "&id=" + v.id);
      f.view.dispatch({ changes: textChange(f.view.state.doc.toString(), r.text) });
    }, "Earlier version back in the editor") }, "Bring back")));
}

// Where to start: projects, epics, folders you opened, scratch, or a
// folder you type.
async function codeChooser() {
  ed.places = await api("GET", "/api/editor/places");
  const p = ed.places;
  const pick = (folder) => () => openCodeFolder(folder).catch((e) => toast(e.message, true));
  const typed = h("input", { type: "text", placeholder: p.windows ? "D:\\code\\my-tool" : "/home/me/code/my-tool", "aria-label": "A folder on this PC", "data-keep": "code-folder" });
  const go = act(async () => {
    const r = await api("POST", "/api/editor/folder", { folder: typed.value });
    await openCodeFolder(r.folder);
  });
  const list = (items) => h("div", { class: "code-places" }, items);
  return h("div", { class: "code-chooser" },
    h("div", { class: "card" },
      h("h2", { style: "margin-top:0" }, "Code"),
      h("p", { class: "muted" }, "A quiet editor for your own code. Open a folder, edit, and run it where it belongs. Your project's agents see what you have open."),
      p.projects.length > 0 && [h("h4", {}, "Projects"), list(p.projects.map((x) => h("button", { type: "button", class: "code-place", onclick: pick(x.folder) }, projectTag(x.name), h("span", { class: "muted small" }, x.folder))))],
      p.epics.length > 0 && [h("h4", {}, "Epics' folders"), list(p.epics.map((x) => h("button", { type: "button", class: "code-place", onclick: pick(x.folder) }, h("b", {}, "#" + x.id + " " + x.goal.split("\n")[0].slice(0, 60)), h("span", { class: "muted small" }, x.folder))))],
      p.recent.length > 0 && [h("h4", {}, "Opened lately"), list(p.recent.map((f) => h("button", { type: "button", class: "code-place", onclick: pick(f) }, h("b", {}, baseName(f)), h("span", { class: "muted small" }, f))))],
      !p.read_only && [h("h4", {}, "Somewhere else"),
        h("div", { class: "row", style: "gap:8px" }, typed, h("button", { type: "button", onclick: go }, "Open folder"))],
      p.read_only && h("p", { class: "muted small" }, "On this device you can read projects', epics' and scratch files. Editing and running stay on the main PC."),
      h("p", {}, h("button", { type: "button", class: "link", onclick: pick(p.scratch) }, "Scratch files"), h("span", { class: "muted small" }, " · a folder Forge keeps for quick tries"))));
}

async function codePage(arg) {
  await loadCodeMirror().catch((e) => toast(e.message, true));
  if (!ed.places) ed.places = await api("GET", "/api/editor/places").catch(() => null);
  if (!ed.folder) return codeChooser();
  if (!ed.tree.has("")) {
    try { await loadCodeDir(""); await loadCodeInfo(); } catch (e) {
      ed.folder = ""; writeStore("forge-code-folder", "");
      toast(e.message, true);
      return codeChooser();
    }
    const last = readStore("forge-code-file:" + ed.folder);
    if (last && !ed.files.size) await openCodeFile(last).catch(() => {});
  }
  if (!ed.host) ed.host = h("div", { class: "code-host" });
  watchDisk();
  const page = h("div", { class: "code-page" },
    h("div", { id: "code-head", class: "code-head" }),
    h("div", { id: "code-setup" }),
    h("div", { class: "code-body" },
      h("aside", { id: "code-tree", class: "code-tree", "aria-label": "Files" }),
      h("div", { class: "code-main" },
        h("div", { id: "code-tabs", class: "code-tabs", role: "tablist" }),
        h("div", { id: "code-banner" }),
        h("div", { id: "code-ask", class: "code-ask", hidden: true }),
        ed.host,
        h("div", { id: "code-usage", class: "code-usage small muted", hidden: true })),
      h("aside", { id: "code-side", class: "code-side deep-only", "aria-label": "About this file" })));
  applyCodeLook(page);
  setTimeout(() => { drawCodeHead(); setupPanel(); drawCodeEditor(); drawCodeSide(); drawCodeAsk(); drawCodeUsage(); }, 0);
  return page;
}

// Open a folder on the Code page from elsewhere (a project's Open in Code).
function openInCode(folder) {
  location.hash = "#/editor";
  openCodeFolder(folder).catch((e) => toast(e.message, true));
}
