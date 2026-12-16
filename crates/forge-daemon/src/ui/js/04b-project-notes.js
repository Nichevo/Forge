// ---------- Project summaries, groups and the project guess ----------

// Each project has a living summary (Key facts, What's been learned, Open
// questions) that a local model rewrites after work in it finishes, and
// that its tasks read first. Projects sit in groups (Coding, Research…)
// on the Tasks page. Under the ask box Forge guesses which project an ask
// belongs to; asks it can't place wait in Not sorted yet (the inbox).

const UNSORTED = "inbox";
const summaryEditing = new Set();

// The summary card at the top of a project's Home.
async function projectSummaryCard(name) {
  const enc = encodeURIComponent(name);
  let s;
  try { s = await api("GET", `/api/projects/${enc}/summary`); } catch (e) { if (e instanceof NeedToken) throw e; return ""; }
  const n = s.note;
  const editing = summaryEditing.has(name);
  const meta = n ? [
    "Updated " + ago(n.updated_at),
    n.edited_at && n.edited_at >= n.updated_at ? "by you" : n.by_model ? "by " + n.by_model : "",
    n.last_task ? h("span", {}, "after ", h("a", { href: "#/tasks/" + n.last_task }, "task #" + n.last_task)) : "",
  ].filter(Boolean) : [];
  const groupIn = h("input", { list: "project-groups", value: s.group || "", placeholder: "No group yet", "aria-label": "Group", style: "width:150px", "data-keep": "group-" + name });
  const saveGroup = act(() => api("POST", `/api/projects/${enc}/group`, { group: groupIn.value }).then((r) => { projectsCache = null; return r; }),
    (r) => r.group ? "In " + r.group : "Out of every group");
  groupIn.addEventListener("change", saveGroup);
  const groups = h("datalist", { id: "project-groups" }, (s.groups || []).map((g) => h("option", { value: g })));
  const refresh = h("button", { class: "small", disabled: s.refreshing || s.off || null,
    title: "A local model rewrites it now from the work finished since, and the project's folder and docs",
    onclick: act(() => api("POST", `/api/projects/${enc}/summary/refresh`, {}), "Summary updated") }, s.refreshing ? "Writing…" : "Update now");
  const box = h("textarea", { rows: 12, "data-keep": "summary-" + name, class: "mono small", style: "width:100%", "aria-label": "Project summary" });
  box.value = n ? n.body : "## Key facts\n- \n\n## What's been learned\n- none yet\n\n## Open questions\n- none yet";
  const body = editing
    ? h("div", {}, box,
      h("div", { class: "row", style: "gap:8px;margin-top:6px" },
        h("button", { class: "primary small", onclick: act(async () => { const r = await api("PUT", `/api/projects/${enc}/summary`, { body: box.value }); summaryEditing.delete(name); return r; }, "Saved: tasks read your version") }, "Save"),
        h("button", { class: "small", onclick: () => { summaryEditing.delete(name); render(); } }, "Cancel"),
        h("span", { class: "muted small" }, "Forge keeps your lines when it next updates the summary.")))
    : n ? markdown(n.body)
      : h("p", { class: "muted small" }, s.off ? "Summaries are off for this project (Project settings)."
        : s.due ? "Forge writes the first one when the PC is quiet (" + s.due + "), or press Update now."
          : "Forge writes it once work in this project finishes. Or press Edit and start it yourself.");
  return h("div", { class: "card psum" },
    h("div", { class: "row spread", style: "flex-wrap:wrap;gap:8px" },
      h("h3", { style: "margin:0" }, "Project summary"),
      h("span", { class: "row", style: "gap:8px;flex-wrap:wrap" },
        h("label", { class: "row small", style: "gap:6px;margin:0" }, "Group", groupIn), groups,
        !editing && h("button", { class: "small", onclick: () => { summaryEditing.add(name); render(); } }, "Edit"),
        refresh)),
    meta.length ? h("div", { class: "muted small" }, meta.flatMap((m, i) => (i ? [" · ", m] : [m]))) : "",
    body);
}

// Projects in their groups, for the side of the Tasks page.
function projectTree(projects) {
  const named = projects.filter((p) => p.name !== UNSORTED);
  const byGroup = new Map();
  for (const p of named) {
    const g = (p.group || "").trim() || "Other projects";
    if (!byGroup.has(g)) byGroup.set(g, []);
    byGroup.get(g).push(p);
  }
  const order = [...byGroup.keys()].sort((a, b) => (a === "Other projects") - (b === "Other projects") || a.localeCompare(b));
  const inbox = projects.find((p) => p.name === UNSORTED);
  const item = (p, label, extra) => h("button", { type: "button", class: "ptree-item" + (currentProject === p.name ? " on" : ""), "aria-pressed": currentProject === p.name ? "true" : "false",
    title: p.name + ": " + p.tasks + " tasks", onclick: () => { tasksBin = false; setProject(currentProject === p.name ? "" : p.name); render(); } },
    h("span", { class: "ptree-dot", style: "--pc:" + p.color }), h("span", { class: "grow" }, label || p.name),
    p.waiting ? h("span", { class: "pill q", title: "Waiting for you" }, p.waiting) : "",
    h("span", { class: "muted small" }, extra != null ? extra : p.tasks));
  return h("nav", { class: "ptree", "aria-label": "Projects by group" },
    h("button", { type: "button", class: "ptree-item" + (!currentProject && !tasksBin ? " on" : ""), onclick: () => { tasksBin = false; setProject(""); render(); } },
      h("span", { class: "grow" }, h("b", {}, "All projects")), h("span", { class: "muted small" }, projects.reduce((a, p) => a + p.tasks, 0))),
    order.map((g) => h("div", { class: "ptree-group" },
      h("div", { class: "ptree-head" }, g),
      byGroup.get(g).sort((a, b) => a.name.localeCompare(b.name)).map((p) => item(p)))),
    h("div", { class: "ptree-group" },
      h("div", { class: "ptree-head" }, "Tidy up"),
      inbox ? item(inbox, "Not sorted yet") : h("div", { class: "muted small" }, "Nothing to sort."),
      h("button", { type: "button", class: "ptree-item" + (tasksBin ? " on" : ""), title: "Tasks you threw away, kept 30 days", onclick: () => { tasksBin = true; setProject(""); render(); } },
        h("span", { class: "grow" }, "Bin"))),
    h("p", { class: "muted small" }, "Forge puts each project in a group when it first writes its summary. Change the group on the project's Home."));
}

// The tasks list grouped under each project, in tree order.
function groupedTaskRows(list, rowOf, projects) {
  const order = new Map(projects.map((p, i) => [p.name, [(p.group || "~"), i]]));
  const names = [...new Set(list.map((t) => t.project))].sort((a, b) => {
    const [ga, ia] = order.get(a) || ["~~", 1e9];
    const [gb, ib] = order.get(b) || ["~~", 1e9];
    return a === UNSORTED ? 1 : b === UNSORTED ? -1 : ga.localeCompare(gb) || ia - ib;
  });
  return names.flatMap((name) => {
    const p = projects.find((x) => x.name === name);
    const mine = list.filter((t) => t.project === name);
    return [h("tr", { class: "group-row" }, h("td", { colspan: "6" },
      projectTag(name), " ", h("span", { class: "muted small" }, (name === UNSORTED ? "Not sorted yet · " : p && p.group ? p.group + " · " : "") + mine.length + (mine.length === 1 ? " task" : " tasks")))),
    ...mine.map(rowOf)];
  });
}

// Not sorted yet: where Forge would put each task, one press to move it.
async function unsortedCard() {
  let r;
  try { r = await api("GET", "/api/projects/unsorted"); } catch (e) { if (e instanceof NeedToken) throw e; return { card: "", of: () => null }; }
  const by = new Map(r.suggestions.map((s) => [s.task, s]));
  const sure = r.suggestions.filter((s) => s.sure);
  const move = (id, project) => api("POST", `/api/tasks/${id}/move`, { project });
  const card = h("div", { class: "card", style: "margin-bottom:12px" },
    h("div", { class: "row spread", style: "flex-wrap:wrap;gap:8px" },
      h("div", {}, h("b", {}, "Not sorted yet"), h("span", { class: "muted small" }, " · " + r.unsorted + (r.unsorted === 1 ? " task" : " tasks") + " Forge couldn't place when they were asked. Moving one also helps it guess the next.")),
      sure.length ? h("button", { class: "small primary", onclick: act(async () => { for (const s of sure) await move(s.task, s.project); projectsCache = null; return sure.length; }, (n) => "Moved " + n + (n === 1 ? " task" : " tasks")) },
        "Move the " + sure.length + " Forge is sure of") : ""));
  const of = (t) => {
    const s = by.get(t.id);
    if (!s) return h("span", { class: "muted small" }, "no guess");
    return h("button", { class: "small" + (s.sure ? " primary" : ""), title: "Move it to " + s.project + (s.sure ? " (Forge is sure)" : " (a guess)"),
      onclick: (e) => { e.stopPropagation(); act(() => move(t.id, s.project).then(() => { projectsCache = null; }), "Moved to " + s.project)(e); } }, "→ " + s.project);
  };
  return { card, of };
}

// The project an ask goes to: under the ask box, Forge's guess and a
// press to change it. Your pick wins; with none, Forge's guess when it is
// sure, else Not sorted yet.
let askProjectPick = "";
const askGuess = { text: "", guesses: [], timer: null };
function askProjectLine(box, onChange) {
  const el = h("div", { class: "muted small ask-project" });
  const choose = (name) => { askProjectPick = name; draw(); onChange && onChange(); };
  const chosen = () => askProjectPick || (askGuess.guesses[0] && askGuess.guesses[0].sure ? askGuess.guesses[0].project : "") || UNSORTED;
  function draw() {
    if (currentProject || !box.value.trim()) { refill(el); return; }
    const now = chosen();
    const others = [...askGuess.guesses.map((g) => g.project), UNSORTED].filter((p, i, a) => p !== now && a.indexOf(p) === i).slice(0, 3);
    const label = (p) => (p === UNSORTED ? "Not sorted yet" : p);
    refill(el, "Project: ", h("b", {}, label(now)),
      askProjectPick ? " (you picked)" : now !== UNSORTED ? " (Forge's guess)" : "",
      others.length ? [" · or "] : "",
      others.map((p, i) => [i ? ", " : "", h("button", { type: "button", class: "link small", onclick: () => choose(p) }, label(p))]),
      " · ", h("a", { href: "#/projects/new", class: "small" }, "new project…"),
      askProjectPick && [" · ", h("button", { type: "button", class: "link small", onclick: () => choose("") }, "let Forge pick")]);
  }
  const look = () => {
    clearTimeout(askGuess.timer);
    const text = box.value.trim();
    if (currentProject || !text || text === askGuess.text) { draw(); return; }
    askGuess.timer = setTimeout(async () => {
      try {
        const r = await api("GET", "/api/projects/guess?text=" + encodeURIComponent(text.slice(0, 1500)));
        askGuess.text = text; askGuess.guesses = r.guesses || [];
      } catch (e) { askGuess.guesses = []; }
      draw();
    }, 350);
  };
  box.addEventListener("input", look);
  look();
  return { el, project: () => currentProject || chosen(), reset: () => { askProjectPick = ""; askGuess.text = ""; askGuess.guesses = []; draw(); } };
}
