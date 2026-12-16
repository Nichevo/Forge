// Tidy and mark up (0.85): pick several tasks (Ctrl/Shift+click or the
// tick boxes), Del puts them in the bin and Ctrl+Z takes them back, Move
// to… another project; the bin keeps them 30 days. On a task: Export,
// Add to project summary, Bin, and comments on a highlighted part of an
// answer.

// ---------- pure helpers (tested in ui-check) ----------

// The ids from `anchor` to `id` in the order they are shown (Shift+click).
function pickRange(order, anchor, id) {
  const a = order.indexOf(anchor), b = order.indexOf(id);
  if (a < 0 || b < 0) return [id];
  return order.slice(Math.min(a, b), Math.max(a, b) + 1);
}

// A summary with one more line under What's been learned (made if missing).
function addLearned(body, line) {
  const item = "- " + String(line || "").trim().replace(/\s+/g, " ");
  const text = String(body || "").replace(/\s+$/, "");
  if (!text) return "## Key facts\n- \n\n## What's been learned\n" + item + "\n\n## Open questions\n- none yet\n";
  const lines = text.split("\n");
  const at = lines.findIndex((l) => /^##\s*What's been learned/i.test(l));
  if (at < 0) return text + "\n\n## What's been learned\n" + item + "\n";
  let end = at + 1;
  while (end < lines.length && !/^##\s/.test(lines[end])) end++;
  // Past the part's last line, before its blank lines; "none yet" goes.
  let ins = end;
  while (ins > at + 1 && !lines[ins - 1].trim()) ins--;
  const kept = lines.slice(at + 1, ins).filter((l) => !/^-\s*none yet\s*$/i.test(l.trim()));
  return [...lines.slice(0, at + 1), ...kept, item, ...lines.slice(ins)].join("\n") + "\n";
}

// A task's conversation as a Markdown file.
function taskMarkdown(t, conversation) {
  const who = { you: "You", model: "Answer", forge: "Forge", step: "Step" };
  const parts = ["# #" + t.id + " " + t.title, "", "Project: " + t.project + (t.model ? " · model " + t.model : ""), ""];
  for (const m of conversation || []) {
    const name = who[m.who] || m.who || "";
    const by = m.run && m.run.model ? " (" + m.run.model + ")" : "";
    parts.push("## " + name + by, "", String(m.body || "").trim(), "");
  }
  return parts.join("\n");
}

// A reply that quotes the part of the answer you commented on.
function quoteReply(quote, comment) {
  const q = String(quote || "").trim().split("\n").map((l) => "> " + l).join("\n");
  return q + "\n\n" + String(comment || "").trim();
}

// ---------- picking several on the Tasks page ----------

const tasksPick = { ids: new Set(), anchor: null, lastBinned: [] };
let tasksBin = false;

// A row's click: Ctrl picks one more, Shift picks a run, else it opens.
function rowClick(e, t, order) {
  if (e.ctrlKey || e.metaKey) {
    tasksPick.ids.has(t.id) ? tasksPick.ids.delete(t.id) : tasksPick.ids.add(t.id);
    tasksPick.anchor = t.id;
    render();
    return;
  }
  if (e.shiftKey && tasksPick.anchor != null) {
    for (const id of pickRange(order, tasksPick.anchor, t.id)) tasksPick.ids.add(id);
    window.getSelection()?.removeAllRanges();
    render();
    return;
  }
  location.hash = "#/tasks/" + t.id;
}

function taskPickBox(t) {
  return h("input", { type: "checkbox", class: "pick-box", "aria-label": "Pick #" + t.id, checked: tasksPick.ids.has(t.id),
    onclick: (e) => { e.stopPropagation(); }, onchange: (e) => { e.target.checked ? tasksPick.ids.add(t.id) : tasksPick.ids.delete(t.id); tasksPick.anchor = t.id; render(); } });
}

async function binTasks(ids) {
  if (!ids.length) return;
  const r = await api("POST", "/api/tasks/bin", { ids });
  tasksPick.lastBinned = r.binned;
  for (const id of r.binned) tasksPick.ids.delete(id);
  await loadProjects(true);
  const why = r.skipped.length ? " Kept " + r.skipped.length + ": #" + r.skipped[0].id + " " + r.skipped[0].why + (r.skipped.length > 1 ? " (and others)" : "") + "." : "";
  toast((r.binned.length ? "Put " + r.binned.length + (r.binned.length === 1 ? " task" : " tasks") + " in the bin. Ctrl+Z brings them back." : "Nothing went in the bin.") + why, !r.binned.length);
  render();
}

async function undoBin() {
  const ids = tasksPick.lastBinned;
  if (!ids.length) return toast("Nothing to bring back");
  const r = await api("POST", "/api/tasks/unbin", { ids });
  tasksPick.lastBinned = [];
  await loadProjects(true);
  toast("Brought back " + r.restored.length + (r.restored.length === 1 ? " task" : " tasks"));
  render();
}

async function movePicked(project) {
  const ids = [...tasksPick.ids];
  for (const id of ids) await api("POST", `/api/tasks/${id}/move`, { project });
  tasksPick.ids.clear();
  await loadProjects(true);
  toast("Moved " + ids.length + (ids.length === 1 ? " task" : " tasks") + " to " + project);
  render();
}

// The bar over the list while tasks are picked.
function pickBar(projects) {
  if (!tasksPick.ids.size) return h("p", { class: "muted small pick-hint" }, "Ctrl+click or tick to pick several, Shift+click for a run of them; then Del puts them in the bin.");
  const names = projects.map((p) => p.name);
  const move = select([["", "Move to…"], ...names.map((n) => [n, n === UNSORTED ? "Not sorted yet" : n])], "", { class: "small", "aria-label": "Move the picked tasks to",
    onchange: (e) => { if (e.target.value) movePicked(e.target.value).catch((x) => toast(x.message, true)); } });
  return h("div", { class: "pick-bar row" },
    h("b", {}, tasksPick.ids.size + " picked"), move,
    h("button", { type: "button", class: "small danger", title: "Into the bin for 30 days (Del); Ctrl+Z brings them back", onclick: () => binTasks([...tasksPick.ids]).catch((x) => toast(x.message, true)) }, "Bin"),
    h("button", { type: "button", class: "small", title: "Esc", onclick: () => { tasksPick.ids.clear(); render(); } }, "Clear"));
}

// Del, Ctrl+Z and Esc on the Tasks list.
document.addEventListener("keydown", (e) => {
  if (!/^#\/tasks\/?$/.test(location.hash) || e.defaultPrevented) return;
  const typing = /^(INPUT|TEXTAREA|SELECT)$/.test(e.target.tagName) && e.target.type !== "checkbox";
  if (typing) return;
  if (e.key === "Delete" && tasksPick.ids.size) { e.preventDefault(); binTasks([...tasksPick.ids]).catch((x) => toast(x.message, true)); }
  else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z" && tasksPick.lastBinned.length) { e.preventDefault(); undoBin().catch((x) => toast(x.message, true)); }
  else if (e.key === "Escape" && tasksPick.ids.size) { tasksPick.ids.clear(); render(); }
});

// ---------- the bin ----------

async function binView() {
  const r = await api("GET", "/api/bin");
  const back = (ids) => act(async () => { const x = await api("POST", "/api/tasks/unbin", { ids }); await loadProjects(true); return x; }, (x) => "Brought back " + x.restored.length);
  return h("div", {},
    h("p", { class: "muted small" }, "Tasks you put in the bin. Each is deleted for good " + r.days + " days after it went in; its files stay where they are."),
    !r.tasks.length ? empty("The bin is empty.")
      : h("div", { class: "table-wrap" }, h("table", {},
        h("tr", {}, h("th", {}, "#"), h("th", {}, "Task"), h("th", {}, "Project"), h("th", {}, "Binned"), h("th", {}, "Gone for good"), h("th", {}, "")),
        r.tasks.map((t) => h("tr", {},
          h("td", {}, t.id), h("td", {}, h("a", { href: "#/tasks/" + t.id }, t.title)), h("td", {}, projectTag(t.project)),
          h("td", { class: "muted" }, ago(t.binned_at)), h("td", { class: "muted" }, new Date(t.gone_at).toLocaleDateString()),
          h("td", {}, h("button", { type: "button", class: "small", onclick: back([t.id]) }, "Bring back")))))),
    r.tasks.length > 1 && h("button", { type: "button", class: "small", style: "margin-top:10px", onclick: back(r.tasks.map((t) => t.id)) }, "Bring them all back"));
}

// ---------- on a task ----------

function downloadText(name, text) {
  const url = URL.createObjectURL(new Blob([text], { type: "text/markdown" }));
  const a = h("a", { href: url, download: name });
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}

// One line under What's been learned in the project's summary.
async function addToSummary(project, line) {
  const enc = encodeURIComponent(project);
  const s = await api("GET", `/api/projects/${enc}/summary`);
  await api("PUT", `/api/projects/${enc}/summary`, { body: addLearned(s.note ? s.note.body : "", line) });
}

function taskToolbar(t, d) {
  const running = t.status === "running" || t.status === "checking";
  const lastAnswer = [...(d.conversation || [])].reverse().find((m) => m.who === "model");
  const gist = lastAnswer ? noteGist(String(lastAnswer.body).replace(/[#*`>]/g, ""), 200) : t.title;
  const learned = h("input", { type: "text", value: gist, "aria-label": "What to add to the project summary", style: "flex:1;min-width:240px" });
  const addRow = h("div", { class: "row add-learned", hidden: true },
    learned,
    h("button", { type: "button", class: "small primary", onclick: act(() => addToSummary(t.project, learned.value), "Added to " + t.project + "'s summary") }, "Add"),
    h("button", { type: "button", class: "small", onclick: () => { addRow.hidden = true; } }, "Cancel"));
  return h("div", {},
    h("div", { class: "task-toolbar row" },
      h("button", { type: "button", class: "small", title: "The conversation as a Markdown file", onclick: () => downloadText("task-" + t.id + ".md", taskMarkdown(t, d.conversation)) }, "Export"),
      t.project !== UNSORTED && h("button", { type: "button", class: "small", title: "One line under What's been learned in " + t.project + "'s summary, which its tasks read first", onclick: () => { addRow.hidden = false; learned.focus(); } }, "Add to project summary"),
      d.binned_at ? h("button", { type: "button", class: "small", onclick: act(() => api("POST", "/api/tasks/unbin", { ids: [t.id] }), "Out of the bin") }, "Bring back from the bin")
        : !running && !t.epic_id && !t.parent_id && h("button", { type: "button", class: "small", title: "Into the bin for 30 days; bring it back from Tasks › Bin",
          onclick: async () => { try { await binTasks([t.id]); location.hash = "#/tasks"; } catch (x) { toast(x.message, true); } } }, "Bin")),
    addRow,
    d.binned_at && h("div", { class: "banner aside", style: "margin-top:10px" }, "In the bin since " + ago(d.binned_at) + ". It is deleted for good after 30 days unless you bring it back."));
}

// ---------- comments on a highlighted part of an answer ----------

function closeMarkup() { document.getElementById("markup-pop")?.remove(); }

function openMarkup(taskId, project, quote, rect) {
  closeMarkup();
  const box = h("textarea", { rows: 3, placeholder: "Your comment on this part", "aria-label": "Comment" });
  const done = (msg) => { closeMarkup(); toast(msg); };
  const run = (fn) => async () => { if (!box.value.trim()) return toast("Write the comment first", true); try { await fn(); } catch (e) { toast(e.message, true); } };
  const pop = h("div", { id: "markup-pop", class: "markup-pop", role: "dialog", "aria-label": "Comment on this part" },
    h("blockquote", { class: "small muted" }, noteGist(quote, 160)),
    box,
    h("div", { class: "row", style: "gap:6px;margin-top:6px;flex-wrap:wrap" },
      h("button", { type: "button", class: "small primary", title: "Sends it to the task, quoting this part, and carries the task on",
        onclick: run(async () => { await api("POST", `/api/tasks/${taskId}/notes`, { kind: "message", body: quoteReply(quote, box.value), run: true }); done("Sent as your reply"); render(); }) }, "Send as reply"),
      h("button", { type: "button", class: "small", title: "Saved to Forge's memory for this project's tasks",
        onclick: run(async () => { await api("POST", "/api/memory", { body: box.value.trim() + "\n\n(About: \"" + noteGist(quote, 200) + "\")", project: project === UNSORTED ? "" : project }); done("Saved as a memory fact"); }) }, "Save as memory fact"),
      project !== UNSORTED && h("button", { type: "button", class: "small", title: "One line under What's been learned in the project's summary",
        onclick: run(async () => { await addToSummary(project, box.value); done("Added to " + project + "'s summary"); }) }, "Add to project summary"),
      h("button", { type: "button", class: "small", onclick: closeMarkup }, "Cancel")));
  pop.style.top = Math.min(window.innerHeight - 220, rect.bottom + 8) + "px";
  pop.style.left = Math.max(8, Math.min(window.innerWidth - 380, rect.left)) + "px";
  document.body.append(pop);
  box.focus();
}

// Quote the highlighted part in the task's reply box, under anything
// already typed there, and put the cursor after it.
function replyWithQuote(taskId, quote) {
  const box = document.querySelector('[data-keep="reply-' + taskId + '"]');
  if (!box) return toast("This task has no reply box right now", true);
  box.value = quoteReplyInto(box.value, quote);
  box.focus();
  box.setSelectionRange(box.value.length, box.value.length);
  box.scrollIntoView({ block: "center" });
}

// What the reply box holds after quoting: what was typed, then the quote.
function quoteReplyInto(typed, quote) {
  const before = String(typed || "").replace(/\s+$/, "");
  return (before ? before + "\n\n" : "") + quoteReply(quote, "").replace(/\s+$/, "") + "\n\n";
}

// Reply with quote and Comment, by text you highlight in an answer.
document.addEventListener("mouseup", (e) => {
  const m = location.hash.match(/^#\/tasks\/(\d+)/);
  if (!m || e.target.closest?.("#markup-pop, #markup-btn")) return;
  document.getElementById("markup-btn")?.remove();
  setTimeout(() => {
    const sel = window.getSelection();
    const text = sel ? sel.toString().trim() : "";
    if (!text || !sel.rangeCount) return;
    const node = sel.anchorNode && (sel.anchorNode.nodeType === 1 ? sel.anchorNode : sel.anchorNode.parentElement);
    if (!node || !node.closest(".msg.model .bubble")) return;
    const rect = sel.getRangeAt(0).getBoundingClientRect();
    const project = (document.querySelector("[data-task-project]") || {}).dataset?.taskProject || "";
    const btn = h("span", { id: "markup-btn", class: "markup-btn row", style: "gap:4px" },
      h("button", { type: "button", class: "small", title: "Put this part in the reply box as a quote, to answer it",
        onclick: () => { btn.remove(); replyWithQuote(m[1], text); } }, "Reply with quote"),
      h("button", { type: "button", class: "small primary", onclick: () => { btn.remove(); openMarkup(m[1], project, text, rect); } }, "Comment"));
    btn.style.top = Math.max(8, rect.top - 34) + "px";
    btn.style.left = Math.max(8, rect.right - 220) + "px";
    document.body.append(btn);
  }, 0);
});
