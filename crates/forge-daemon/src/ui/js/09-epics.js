// ---------- Epics ----------

let epicsArchived = false;
async function epics() {
  const list = (await api("GET", "/api/epics" + (epicsArchived ? "?archived=true" : ""))).filter((e) => inProject(e.project));
  const goal = h("textarea", { "data-keep": "epic-goal", placeholder: "A big goal, e.g. A recipe app with search and a shopping list" });
  const notes = h("textarea", { "data-keep": "epic-notes", placeholder: "Notes (optional): constraints, what done looks like" });
  const project = h("input", { "data-keep": "epic-project", placeholder: "Project", value: currentProject || "inbox" });
  const review = h("input", { type: "checkbox", checked: "checked" });
  const where = await spaceChooser("own");
  return h("div", {},
    h("h1", {}, "Epics"),
    h("p", { class: "muted" }, "Forge plans a big goal as requirements and small tasks that together meet every one. Once you approve the plan it runs on its own: steps that do not need each other run side by side, a failed step is tried again and then re-planned, and at the end the results are checked against every requirement."),
    h("div", { class: "card" },
      goal, h("div", { style: "margin-top:8px" }, notes),
      where.el,
      h("div", { class: "row", style: "margin-top:8px;flex-wrap:wrap" },
        h("div", { class: "grow" }, project),
        h("label", { class: "row small", style: "gap:6px;margin:0" }, review, "Let me approve the plan first"),
        h("button", { class: "primary", onclick: act(async () => {
          if (!goal.value.trim()) throw new Error("Say what the goal is first.");
          const r = await api("POST", "/api/epics", Object.assign({ goal: goal.value, spec: notes.value, project: project.value.trim() || "inbox", review: review.checked }, where.value()));
          goal.value = ""; notes.value = "";
          location.hash = "#/epics/" + r.epic.id;
          return r;
        }, "Planning") }, "Plan it"))),
    importTasksCard(),
    h("div", { class: "row spread" },
      h("h2", {}, (epicsArchived ? "Archived epics" : "Epics") + (currentProject ? " in " + currentProject : "")),
      h("label", { class: "row small", style: "gap:6px;margin:0" },
        h("input", { type: "checkbox", checked: epicsArchived ? "checked" : null, onchange: (e) => { epicsArchived = e.target.checked; render(); } }), "Show archived")),
    list.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Goal"), h("th", {}, "Status"), h("th", { class: "num" }, "Tasks done"), h("th", { class: "num" }, "Requirements met"), h("th", {}, "Started")),
      list.map((e) => h("tr", { class: "clickable", onclick: () => (location.hash = "#/epics/" + e.id) },
        h("td", {}, "#" + e.id + " " + e.goal, h("div", { class: "muted small" }, e.project)),
        h("td", {}, pill(e.status), waitsIn(e.id) ? h("span", { class: "pill attention", style: "margin-left:6px" }, waitsIn(e.id) + " for you") : ""),
        h("td", { class: "num" }, e.done + " / " + e.total),
        h("td", { class: "num" }, e.requirements_met + " / " + e.requirements),
        h("td", { class: "muted" }, ago(e.created_at))))))
      : empty(epicsArchived ? "Nothing archived." : "No epics yet."));
}

// Where an epic works: a folder of its own that every step shares, a
// folder on this PC, or its project's folder; and the Python container its
// steps share. value() gives { space, python } for the API.
async function spaceChooser(now, folderNow, pythonNow, projectFolder) {
  const name = "space-" + Math.random().toString(36).slice(2);
  const folder = h("input", { placeholder: "Full path, e.g. D:\\Code\\recipes", value: folderNow || "" });
  const opt = (value, title, sub, extra) => {
    const r = h("input", { type: "radio", name, value, checked: value === now ? "checked" : null, style: "width:auto;margin-top:4px" });
    return { r, el: h("label", { class: "space-opt" }, r, h("span", {}, h("strong", {}, title), h("br"), h("span", { class: "muted small" }, sub), extra || "")) };
  };
  const own = opt("own", "A folder of its own", "Forge makes one in its data folder. Every step shares it, so later steps see what earlier ones wrote.");
  const pick = opt("folder", "A folder on this PC", "A git repository gets a branch per step; any other folder is changed in place, with copies kept to undo.", h("div", { style: "margin-top:6px" }, folder));
  const proj = opt("project", "The project's folder", projectFolder ? projectFolder : "Set under Projects. With none, each step gets a scratch folder only it sees.");
  folder.addEventListener("focus", () => { pick.r.checked = true; });
  let profiles = [];
  try {
    if (!sandboxCache) sandboxCache = await api("GET", "/api/sandbox");
    profiles = sandboxCache.profiles.map((p) => p.name);
  } catch (e) { if (e instanceof NeedToken) throw e; }
  const usePy = h("input", { type: "checkbox", checked: pythonNow === "off" ? null : "checked", style: "width:auto" });
  const pyProfile = h("select", { style: "width:auto" }, h("option", { value: "" }, "default profile"),
    profiles.map((p) => h("option", { value: p, selected: p === pythonNow ? "selected" : null }, p + " profile")));
  const el = h("div", { class: "space-choose", "data-hold": "" },
    h("h3", {}, "Where it works"),
    own.el, pick.el, proj.el,
    h("div", { class: "row small", style: "margin-top:8px;flex-wrap:wrap" },
      h("label", { class: "row", style: "gap:6px;margin:0" }, usePy, "One Python container for the whole epic"),
      pyProfile));
  const value = () => {
    const chosen = [own, pick, proj].find((o) => o.r.checked);
    const v = chosen ? chosen.r.value : "own";
    if (v === "folder" && !folder.value.trim()) throw new Error("Type the folder's full path, or pick another choice.");
    return { space: v === "folder" ? folder.value.trim() : v, python: usePy.checked ? pyProfile.value : "off" };
  };
  return { el, value };
}

// How many of an epic's steps wait for your answer or OK.
function waitsIn(epicId) {
  if (!status) return 0;
  const steps = new Set((status.waiting || []).filter((t) => t.epic_id === epicId).map((t) => t.id));
  const tp = status.task_epics || {};
  const asks = (status.pending_approvals || []).filter((a) => steps.has(a.task_id) || tp[String(a.task_id)] === epicId).length;
  return steps.size + asks;
}

// Bring in a plan written elsewhere (by you, Claude or another tool) as a
// TASKS.md checklist. It waits for approval like any other plan.
function importTasksCard() {
  const text = h("textarea", { "data-keep": "epic-import", rows: 8, placeholder: "# A recipe app\n\n## Requirements\n- R1: Search recipes by ingredient\n\n## Milestone 1: Search\n- [ ] Write the search index (covers R1) @coder\n- [ ] Test search with 20 recipes (covers R1) @tester" });
  const project = h("input", { "data-keep": "epic-import-project", placeholder: "Project", value: currentProject || "inbox" });
  const file = h("input", { type: "file", accept: ".md,.markdown,.txt", style: "display:none", onchange: async () => {
    const f = file.files[0];
    if (f) text.value = await f.text();
  } });
  return h("details", { class: "card" },
    h("summary", {}, "Import a TASKS.md"),
    h("p", { class: "muted small" }, "A plan as a Markdown checklist: a # title, an optional Requirements list, ## milestones, and - [ ] steps. Add (covers R1) to say which requirement a step meets, @role to say who does it, and @you for a step that is yours. Ticked steps are left out. It waits for you to approve it, like any plan."),
    text,
    h("div", { class: "row", style: "margin-top:8px;flex-wrap:wrap" },
      h("div", { class: "grow" }, project),
      file,
      h("button", { onclick: () => file.click() }, "Open a file"),
      h("button", { class: "primary", onclick: act(async () => {
        if (!text.value.trim()) throw new Error("Paste a TASKS.md or open one first.");
        const r = await api("POST", "/api/epics/import", { markdown: text.value, project: project.value.trim() || "inbox" });
        text.value = "";
        location.hash = "#/epics/" + r.epic.id;
        return r;
      }, "Imported; look it over and approve it") }, "Import")));
}

// The epic as a TASKS.md, to read, copy or keep.
function tasksMdCard(id) {
  const pre = h("pre", { class: "small", style: "max-height:420px;overflow:auto" }, "Loading…");
  let md = "";
  const load = async () => {
    if (!md) md = (await api("GET", "/api/epics/" + id + "/markdown")).markdown;
    pre.textContent = md;
    return md;
  };
  const box = h("details", { class: "card", ontoggle: () => {
    if (box.open) load().catch((e) => { pre.textContent = String(e.message || e); });
  } },
    h("summary", {}, "As a TASKS.md"),
    h("p", { class: "muted small" }, "The plan as a checklist, ticked as steps finish. Keep it in the project's folder, or hand it to Claude to look over."),
    h("div", { class: "row", style: "margin-bottom:8px" },
      // Not act(): that redraws the page and would close this box.
      h("button", { class: "small", onclick: () => load().then((t) => navigator.clipboard.writeText(t)).then(() => toast("Copied"), handleError) }, "Copy"),
      h("button", { class: "small", onclick: () => load().then((t) => {
        h("a", { href: URL.createObjectURL(new Blob([t], { type: "text/markdown" })), download: "TASKS.md" }).click();
      }, handleError) }, "Save as a file")),
    pre);
  return box;
}

const EPIC_STATUS = {
  planning: "The plan is being written.",
  review: "The plan is ready. Look it over, answer any questions, and approve it to start.",
  running: "Running on its own.",
  waiting: "A step is waiting for you.",
  checking: "Every step is done. A model is checking the results against each requirement.",
  done: "Done. Every requirement was checked and met.",
  stuck: "Stuck: it needs you.",
  stopped: "Stopped. Nothing more of it starts.",
  paused: "Paused by you. Nothing starts until you resume it; steps keep what they did.",
  failed: "The plan could not be written.",
};

async function epic(id) {
  const c = await api("GET", "/api/epics/" + id);
  const e = c.epic;
  const byId = Object.fromEntries(c.tasks.map((t) => [t.id, t]));
  const pct = c.total ? Math.round((100 * c.done) / c.total) : 0;
  const lastStuck = [...c.log].reverse().find((l) => l.kind === "stuck");
  const live = !["done", "stopped"].includes(e.stage);
  // The freedom picked for each planned step, read when you approve.
  const picks = [];
  // Its steps' questions, approvals and splits, answered right here.
  const mine = new Set(c.tasks.map((t) => t.id));
  const te = (status && status.task_epics) || {};
  const approvals = ((status && status.pending_approvals) || []).filter((a) => mine.has(a.task_id) || te[String(a.task_id)] === e.id);
  const waiting = ((status && status.waiting) || []).filter((t) => t.epic_id === e.id || mine.has(t.id));
  const splitOpts = waiting.some((t) => t.proposal) ? { roles: await roleOptions(), models: await modelOptions() } : null;
  const note = h("textarea", { "data-keep": "epic-note-" + id, placeholder: "What to change (optional)" });
  const replanBox = h("div", { class: "card" },
    h("h3", {}, "Re-plan the rest"),
    h("p", { class: "muted small" }, "The planner keeps what is done and plans what is left. It re-plans on its own up to " + c.max_rounds + " times; this one is yours."),
    note,
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/epics/" + id + "/replan", { note: note.value }), "Re-planning") }, "Re-plan"),
      h("button", { onclick: act(() => api("POST", "/api/epics/" + id + "/stop", {}), "Stopped") }, "Stop the epic")));
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", {}, "Epic #" + e.id + " " + e.goal), h("span", {}, e.archived && h("span", { class: "pill", style: "margin-right:6px" }, "archived"), pill(c.status))),
    h("div", { class: "banner" + (c.status === "stuck" ? " warn" : "") },
      e.proposal && e.proposal.kind === "replan" ? (e.proposal.goal_change ? "You changed or added to the goal, so the plan was built on: what is there stays, with new steps for the change. Approve it to go on; until then the steps carry on as they were." : "A step could not be done, so the rest was re-planned. Approve the new steps to go on.") : c.status === "paused" && c.budget && c.budget.budget.paused ? "Paused: it used its whole " + c.budget.by + " budget. Raise the budget below, or carry on past it from the Inbox." : EPIC_STATUS[c.status] || c.status,
      c.status === "stuck" && lastStuck ? " " + lastStuck.text : "",
      live && c.left && h("span", { class: "eta-epic", title: "A guess from " + c.left.from + "." }, " · " + c.left.text.replace(" left", "") + " to go" + (c.left.steps ? " for the " + plural(c.left.steps, "step") + " not started yet and the running ones" : " for the running steps"))),
    approvals.length + waiting.length > 0 && h("div", { class: "epic-waiting" },
      h("h2", {}, "Waiting for you", h("span", { class: "h2-note" }, "answer here, or open the step")),
      approvals.map(approvalCard),
      waiting.map((t) => homeWaiting(t, splitOpts))),
    epicWorkingNow(e, mine),
    goalCard(c),
    live && remindHere("epic", e.id, e.project),
    epicControls(c),
    epicBudgetCard(c),
    c.setup && e.proposal && e.proposal.kind !== "replan" && await epicSetup(c, byId, picks),
    e.proposal && (e.proposal.kind === "replan" ? replanReview(c) : planReview(c, picks)),
    c.status === "stuck" && replanBox,
    c.total > 0 && h("div", { class: "card" },
      h("div", { class: "row spread small" }, h("span", {}, c.done + " of " + c.total + " steps done"),
        h("span", {}, c.requirements.filter((r) => r.met).length + " of " + c.requirements.length + " requirements met")),
      h("div", { class: "bar light" }, h("div", { style: "width:" + pct + "%" }))),
    e.assumptions.length > 0 && !e.proposal && h("div", { class: "card" },
      h("h3", {}, "Decided for this epic"),
      h("ul", { class: "small" }, e.assumptions.map((q) => h("li", {}, q.q + " ", h("strong", {}, q.answer || q.assume), q.answer ? "" : h("span", { class: "muted" }, " (assumed)"))))),
    c.setup && !(e.proposal && e.proposal.kind !== "replan") && (c.total > 0 || c.status === "planning") && await epicSetup(c, byId, picks),
    c.setup && !(e.proposal && e.proposal.kind !== "replan") && (c.total > 0 || c.status === "planning") && await guardrailsCard({ epic: e.id }),
    !e.proposal && h("h2", {}, "Requirements"),
    !e.proposal && (c.requirements.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, ""), h("th", {}, "Requirement"), h("th", {}, "Covered by")),
      c.requirements.map((r) => h("tr", {},
        h("td", {}, r.met ? h("span", { class: "pill done" }, "met") : h("span", { class: "pill" }, "open")),
        h("td", {}, h("strong", {}, r.id + " "), r.text),
        h("td", {}, r.tasks.map((t) => h("a", { href: "#/tasks/" + t, style: "margin-right:8px" }, "#" + t + (byId[t] && byId[t].status === "done" ? " ✓" : "")))))))
      ) : empty(c.status === "planning" ? "The plan is being written. Requirements appear once it covers every part of the goal." : "No requirements.")),
    c.total > 0 && !e.proposal && workTrail(epicTrail(c)),
    c.total > 0 && !e.proposal && epicGraphCard(id),
    h("h2", {}, "Steps"),
    epicSteps(c, byId),
    c.log.length > 0 && h("h2", {}, "What happened"),
    c.log.length > 0 && h("div", { class: "card epic-log" }, [...c.log].reverse().map((l) =>
      h("div", { class: "row small" }, h("span", { class: "muted", style: "min-width:90px" }, ago(l.at)), h("span", { class: "pill " + logPill(l.kind) }, l.kind), h("span", { class: "grow" }, l.text)))),
    live && c.status !== "stuck" && !e.proposal && c.total > 0 && h("details", { class: "card" },
      h("summary", {}, "Re-plan or stop"), replanBox),
    c.status !== "planning" && tasksMdCard(id),
    epicRemoveCard(c));
}

// Pause or resume the epic, and go back to an earlier step.
function epicControls(c) {
  const e = c.epic;
  const id = e.id;
  if (["done", "stopped"].includes(e.stage) && !c.total) return "";
  const paused = e.stage === "paused";
  const steps = c.tasks.filter((t) => !["plan", "replan", "verify", "replaced"].includes(t.kind) && t.status !== "cancelled");
  const started = steps.filter((t) => !["queued", "paused"].includes(t.status));
  const running = steps.filter((t) => t.status === "running" || t.status === "checking").length;
  const pick = h("select", { "data-keep": "epic-back-" + id }, started.map((t) => h("option", { value: t.id }, "#" + t.id + " " + t.title + " (" + (STATUS_WORDS[t.status] || t.status) + ")")));
  const why = h("input", { "data-keep": "epic-back-why-" + id, placeholder: "What to do differently (optional), e.g. \"use the D: drive too\"" });
  const undo = h("input", { type: "checkbox", style: "width:auto" });
  const hasFolder = c.setup && c.setup.folder;
  return h("div", { class: "card", "data-hold": "" },
    h("div", { class: "row spread" },
      h("h3", { style: "margin:0" }, paused ? "Paused" : "Pause or go back"),
      paused
        ? h("button", { class: "primary", onclick: act(() => api("POST", "/api/epics/" + id + "/resume", {}), (r) => "Resumed; " + r.resumed + " step(s) carry on") }, "Resume the epic")
        : !["done", "stopped"].includes(e.stage) && h("button", { onclick: act(() => api("POST", "/api/epics/" + id + "/pause", {}), "Paused") }, "Pause the epic")),
    h("p", { class: "muted small" }, paused
      ? "Nothing starts until you resume. Answer questions, change the goal or go back a step meanwhile."
      : "Pause holds every step that has not started" + (running ? " and pauses the " + running + " running now where " + (running === 1 ? "it is" : "they are") : "") + ". Nothing is lost; Resume carries on."),
    started.length > 0 && h("div", {},
      h("h4", {}, "Go back to a step"),
      h("p", { class: "muted small" }, "That step and every step after it run again, in order, each told what you write here." + (running && !paused ? " Pause the epic first: steps are running." : "")),
      h("div", { class: "row", style: "gap:8px;flex-wrap:wrap" }, pick, why),
      hasFolder && h("label", { class: "row small", style: "gap:6px;margin:6px 0" }, undo, "Also put the folder back as it was before that step (undoes the files those steps changed; you can undo this in the code view)"),
      h("button", { onclick: act(() => api("POST", "/api/epics/" + id + "/back", { step: Number(pick.value), why: why.value, undo_files: undo.checked }), (r) => r.again.length + " step(s) will run again" + (r.files ? "; the folder is back as it was" : "")) }, "Go back")));
}

// One budget per epic: GPU time, tokens and money, with a ruler for each.
function budgetRows(st) {
  const b = st.budget, sp = st.spent, cur = status.currency || "";
  const rows = [];
  if (b.gpu_hours) rows.push(["GPU time", sp.gpu_hours / b.gpu_hours, sp.gpu_hours.toFixed(1) + " of " + b.gpu_hours + " h"]);
  if (b.tokens) rows.push(["Tokens", sp.tokens / b.tokens, count(sp.tokens) + " of " + count(b.tokens)]);
  if (b.cost) rows.push(["Cost", sp.cost / b.cost, money(sp.cost, cur) + " of " + money(b.cost, cur)]);
  return rows;
}

// A ruler: the share used, with marks at 80% (the card) and 100% (the pause).
function budgetRuler(label, share, words) {
  const pct = Math.min(share, 1.2) / 1.2 * 100;
  const state = share >= 1 ? "over" : share >= 0.8 ? "near" : "ok";
  return h("div", { class: "ruler-row" },
    h("span", { class: "ruler-label small" }, label),
    h("div", { class: "ruler", role: "img", "aria-label": label + ": " + Math.round(share * 100) + "% used" },
      h("div", { class: "ruler-fill " + state, style: "width:" + pct.toFixed(1) + "%" }),
      h("span", { class: "ruler-mark", style: "left:" + (80 / 1.2).toFixed(1) + "%", title: "80%: Forge asks you" }),
      h("span", { class: "ruler-mark end", style: "left:" + (100 / 1.2).toFixed(1) + "%", title: "100%: the epic pauses" })),
    h("span", { class: "small " + (state === "ok" ? "muted" : "warn-text") }, Math.round(share * 100) + "% · " + words));
}

function budgetPace(st) {
  if (st.runs_out) return "At this pace it runs out about " + new Date(st.runs_out).toLocaleString([], { weekday: "short", day: "numeric", month: "short", hour: "numeric" }) + ".";
  return st.share >= 1 ? "Used up." : "";
}

function epicBudgetCard(c) {
  const e = c.epic, st = c.budget;
  if (!st || (["done", "stopped"].includes(e.stage) && !st.budget.gpu_hours && !st.budget.tokens && !st.budget.cost)) return "";
  const b = st.budget, sp = st.spent, cur = status.currency || "";
  const num = (v, key, ph) => h("input", { type: "number", min: "0", step: "any", value: v || "", placeholder: ph, "data-keep": "budget-" + key + "-" + e.id, style: "width:120px" });
  const hours = num(b.gpu_hours, "h", "none"), tokens = num(b.tokens, "t", "none"), cost = num(b.cost, "c", "none");
  const rows = budgetRows(st);
  const save = act(() => api("POST", "/api/epics/" + e.id + "/budget", {
    gpu_hours: Number(hours.value) || null, tokens: Math.round(Number(tokens.value)) || null, cost: Number(cost.value) || null,
  }), (r) => r.resumed ? "Budget saved; the epic carries on" : "Budget saved");
  return h("details", { class: "card", open: rows.length ? "" : null, "data-keep": "budget-open-" + e.id },
    h("summary", {}, h("b", {}, "Budget"), " ", h("span", { class: "muted small" }, rows.length
      ? Math.round((st.share || 0) * 100) + "% used (" + st.by + ")" + (b.carry_on ? " · carrying on past it" : "")
      : "none set · used so far " + sp.gpu_hours.toFixed(1) + " h, " + count(sp.tokens) + " tokens, " + money(sp.cost, cur))),
    rows.map(([l, x, w]) => budgetRuler(l, x, w)),
    rows.length > 0 && h("p", { class: "muted small" }, budgetPace(st)),
    h("p", { class: "muted small" }, "Any limit you set counts: at 80% of one, Forge asks you in the Inbox; at 100% the epic pauses until you raise it or carry on. Leave a box empty for no limit on it."),
    h("div", { class: "row", style: "gap:10px;flex-wrap:wrap;align-items:end" },
      h("label", { class: "small" }, "GPU hours", h("br"), hours),
      h("label", { class: "small" }, "Tokens", h("br"), tokens),
      h("label", { class: "small" }, "Cost" + (cur ? " (" + cur + ")" : ""), h("br"), cost),
      h("button", { class: "primary", onclick: save }, "Save budget"),
      b.warned && !b.carry_on && h("button", { onclick: act(() => api("POST", "/api/epics/" + e.id + "/budget/carry-on", {}), "Carrying on past the budget") }, "Carry on past it")));
}

// The Inbox card for an epic near or past its budget.
function budgetDecideCard(d) {
  const st = d.standing, id = d.epic;
  const raise = act(() => {
    const b = st.budget, f = 1.5;
    return api("POST", "/api/epics/" + id + "/budget", {
      gpu_hours: b.gpu_hours ? +(b.gpu_hours * f).toFixed(1) : null, tokens: b.tokens ? Math.round(b.tokens * f) : null, cost: b.cost ? +(b.cost * f).toFixed(2) : null,
    });
  }, (r) => "Budget raised by half" + (r.resumed ? "; the epic carries on" : ""));
  return h("div", { class: "card" },
    h("h3", {}, "Epic #" + id + " " + d.goal),
    h("p", {}, d.paused ? "It used its whole " + st.by + " budget, so it is paused." : "It has used " + Math.round(st.share * 100) + "% of its " + st.by + " budget."),
    budgetRows(st).map(([l, x, w]) => budgetRuler(l, x, w)),
    h("p", { class: "muted small" }, budgetPace(st)),
    h("div", { class: "row" },
      h("button", { class: "primary", onclick: raise }, "Raise by half"),
      !d.paused && h("button", { onclick: act(() => api("POST", "/api/epics/" + id + "/pause", {}), "Paused") }, "Pause the epic"),
      h("button", { onclick: act(() => api("POST", "/api/epics/" + id + "/budget/carry-on", {}), "Carrying on past the budget") }, "Carry on"),
      h("a", { href: "#/epics/" + id, class: "button" }, "Open the epic")));
}

// Archive (stop it and hide it from the list) or delete it for good.
function epicRemoveCard(c) {
  const e = c.epic;
  const id = e.id;
  const steps = c.tasks.length;
  const running = c.tasks.filter((t) => t.status === "running" || t.status === "checking").length;
  const files = h("input", { type: "checkbox" });
  const own = c.setup && c.setup.kind === "own";
  const confirmBox = h("input", { "data-keep": "epic-del-" + id, placeholder: "Type delete to confirm", style: "max-width:220px" });
  return h("details", { class: "card" },
    h("summary", {}, e.archived ? "Archived · bring back or delete" : "Archive or delete"),
    h("div", { class: "row", style: "margin-top:8px;flex-wrap:wrap;gap:10px;align-items:flex-start" },
      h("div", { class: "grow" },
        h("h3", { style: "margin-top:0" }, e.archived ? "Bring it back" : "Archive"),
        h("p", { class: "muted small" }, e.archived ? "It shows in the epics list again. It stays stopped; re-plan it to carry on."
          : "Stops it if it is still going (steps not started are cancelled" + (running ? ", and the " + running + " running now " + (running === 1 ? "is" : "are") + " stopped" : "") + ") and hides it from the list. Nothing is deleted; Show archived finds it."),
        h("button", { onclick: act(() => api("POST", "/api/epics/" + id + "/archive", { on: !e.archived }), e.archived ? "Back in the list" : "Archived") }, e.archived ? "Unarchive" : "Archive")),
      h("div", { class: "grow" },
        h("h3", { style: "margin-top:0" }, "Delete"),
        h("p", { class: "muted small" }, "Deletes the epic and its " + steps + " task" + (steps === 1 ? "" : "s") + " with their conversations and approvals, for good. "
          + (running ? "The " + running + " running now " + (running === 1 ? "is" : "are") + " stopped. " : "") + "Its containers are removed. Cost records stay."),
        h("label", { class: "row small", style: "gap:6px;margin:0 0 8px" }, files,
          own ? "Also delete its folder and the steps' scratch folders (" + (c.setup.folder || "") + ")" : "Also delete the steps' scratch folders"),
        !own && c.setup && c.setup.folder && h("p", { class: "muted small" }, "Its folder (" + c.setup.folder + ") is yours or the project's, so it is never deleted."),
        h("div", { class: "row", style: "gap:8px" }, confirmBox,
          h("button", { class: "danger", onclick: act(async () => {
            if (confirmBox.value.trim().toLowerCase() !== "delete") throw new Error("Type delete in the box first.");
            const r = await api("POST", "/api/epics/" + id + "/delete", { remove_files: files.checked });
            location.hash = "#/epics";
            return r;
          }, (r) => "Deleted epic #" + r.epic + " and " + r.tasks + " tasks" + (r.kept.length ? "; kept " + r.kept.join(", ") : "")) }, "Delete epic")))));
}

// The epic's goal and notes, with Edit: a change is passed to the steps
// still to finish, and the rest is re-planned for you to approve.
const epicEditing = new Set();
function goalCard(c) {
  const e = c.epic;
  const editing = epicEditing.has(e.id);
  if (!editing) {
    // The quick way to change things: one sentence, and the plan grows.
    const firstPlan = e.proposal && e.proposal.kind === "plan";
    const more = h("textarea", { rows: 2, "data-keep": "epic-add-" + e.id, placeholder: "Add or change something, e.g. \"also export it as CSV\" or \"use euros, not dollars\"" });
    const revive = e.archived ? " It comes back from the archive." : e.stage === "stopped" || e.stage === "done" ? " The epic starts again for it." : "";
    return h("div", { class: "card" },
      h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "Goal"),
        h("button", { class: "small", onclick: () => { epicEditing.add(e.id); render(); } }, "Edit goal and notes")),
      h("p", { style: "margin:6px 0 0" }, e.goal),
      e.spec && h("pre", { style: "margin-top:8px" }, e.spec),
      h("div", { class: "epic-add", style: "margin-top:12px" },
        more,
        h("div", { class: "row", style: "margin-top:6px;gap:8px;align-items:center" },
          h("button", { class: "primary small", onclick: act(async () => {
            const r = await api("POST", "/api/epics/" + e.id + "/add", { text: more.value });
            more.value = "";
            return r;
          }, (r) => r.change.then === "told" ? "Added; the planner still writing was told" : "Added; planning the new steps") }, firstPlan ? "Add to the plan" : "Add to the epic"),
          h("span", { class: "muted small grow" }, "Nothing is thrown away: done and planned steps stay, the steps still to run are told, and only new steps are planned for it. You approve them first." + revive))));
  }
  const goal = h("textarea", { rows: 3, "data-keep": "epic-goal-" + e.id, "aria-label": "Goal" });
  goal.value = e.goal;
  const spec = h("textarea", { rows: 5, "data-keep": "epic-spec-" + e.id, "aria-label": "Notes", placeholder: "Notes and instructions for every step (optional)" });
  spec.value = e.spec || "";
  const doneSteps = c.tasks.filter((t) => t.status === "done" && !["plan", "replan", "verify", "replaced"].includes(t.kind)).length;
  return h("div", { class: "card review-plan" },
    h("h3", { style: "margin-top:0" }, "Change the goal"),
    field("Goal", goal),
    h("div", { style: "margin-top:8px" }, field("Notes and instructions", spec)),
    h("p", { class: "muted small" },
      "Update plan tells the steps still to finish about the change (running ones read it at their next step), then has the planner re-plan the rest for the new goal",
      doneSteps ? ", keeping the " + doneSteps + " done step" + (doneSteps === 1 ? "" : "s") : "",
      ". You see what it would change and approve it before any step is added or dropped."),
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary", onclick: act(async () => {
        const r = await api("POST", "/api/epics/" + e.id + "/goal", { goal: goal.value, spec: spec.value });
        epicEditing.delete(e.id);
        return r;
      }, (r) => r.change.then === "told" ? "Saved; the planner still writing the plan was told" : "Saved; re-planning for the new goal") }, "Update plan"),
      h("button", { onclick: () => { epicEditing.delete(e.id); render(); } }, "Cancel")));
}

function logPill(kind) {
  return { done: "done", stuck: "failed", stopped: "cancelled", retry: "waiting", review: "attention", approved: "done", milestone: "done", paused: "paused", resumed: "done", back: "waiting" }[kind] || "";
}

// One of the planner's questions: why it matters, the answer it planned on
// in a box you can change, and its likely answers as chips to click, each
// saying what it leads to.
function planQuestion(q, input) {
  const opts = (q.options || []).slice();
  if (q.assume && !opts.some((o) => o.answer.trim() === q.assume.trim())) opts.unshift({ answer: q.assume, leads_to: "" });
  const leads = h("div", { class: "muted small", style: "margin-top:4px" });
  const chips = h("div", { class: "q-chips" });
  const draw = () => {
    chips.textContent = "";
    const now = input.value.trim();
    for (const o of opts) {
      chips.append(h("button", { type: "button", class: o.answer.trim() === now ? "chosen" : null,
        onclick: () => { input.value = o.answer; draw(); } }, o.answer + (o.answer.trim() === q.assume.trim() ? " · planned on" : "")));
    }
    const match = opts.find((o) => o.answer.trim() === now);
    leads.textContent = match && match.leads_to ? "Leads to: " + match.leads_to : "";
  };
  input.addEventListener("input", draw);
  draw();
  return h("div", { class: "q-row" }, h("label", { style: "font-weight:600" }, q.q),
    q.why && h("div", { class: "muted small", style: "margin:-2px 0 4px" }, "Why it matters: " + q.why),
    input, opts.length > 1 && chips, leads);
}

// The plan waiting for approval: questions, requirements, steps.
function planReview(c, picks) {
  const p = c.epic.proposal.plan;
  const answers = p.questions.map((q, i) => h("input", { value: q.answer || q.assume, "aria-label": q.q, "data-keep": "plan-ans-" + c.epic.id + "-" + i }));
  const reqs = p.requirements.map((r) => h("input", { value: r.text, "aria-label": r.id, "data-keep": "plan-req-" + c.epic.id + "-" + r.id }));
  const note = h("textarea", { placeholder: "What should be different?" });
  return h("div", { class: "card review-plan" },
    h("h2", { style: "margin-top:0" }, "Approve the plan"),
    p.questions.length > 0 && h("div", {},
      h("h3", {}, "Questions"),
      h("p", { class: "muted small" }, "The planner assumed an answer to each. Change any that are wrong; every step is told the answers."),
      p.questions.map((q, i) => planQuestion(q, answers[i]))),
    h("h3", {}, "Requirements"),
    h("p", { class: "muted small" }, "What must be true when it is done. You can change the wording."),
    p.requirements.map((r, i) => h("div", { class: "row q-row" }, h("strong", { style: "min-width:32px" }, r.id), h("div", { class: "grow" }, reqs[i]))),
    h("h3", {}, "Steps"),
    plannedSteps(p),
    h("div", { class: "row", style: "margin-top:12px;flex-wrap:wrap" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/epics/" + c.epic.id + "/approve", {
        answers: answers.map((a) => a.value),
        requirements: p.requirements.map((r, i) => ({ id: r.id, text: reqs[i].value })),
        profiles: p.tasks.map((_, i) => (picks && picks[i] && picks[i].value) || null),
      }), "Approved; the steps are queued") }, "Approve and start")),
    h("details", { style: "margin-top:10px" }, h("summary", {}, "Ask for a different plan"),
      note,
      h("div", { class: "row", style: "margin-top:8px" },
        h("button", { onclick: act(() => api("POST", "/api/epics/" + c.epic.id + "/replan", { note: note.value }), "Asked for a new plan") }, "Write it again"))));
}

// A re-plan waiting for approval: why, and what it changes.
function replanReview(c) {
  const p = c.epic.proposal;
  const d = c.diff || { kept: [], dropped: [], added: [] };
  const list = (items, cls, label) => items.length > 0 && h("div", {},
    h("h3", {}, label), h("ul", { class: "diff-list" }, items.map((x) => h("li", { class: cls }, x))));
  return h("div", { class: "card review-plan" },
    h("h2", { style: "margin-top:0" }, d.goal_change ? "Approve the changes to the plan" : "Approve the re-plan"),
    p.reason && h("p", {}, "Why: " + p.reason),
    d.goal_change && (d.reqs_added.length + d.reqs_changed.length + d.reqs_dropped.length === 0
      ? h("p", { class: "muted small" }, "The requirements stay as they were.")
      : h("div", {},
        list(d.reqs_added, "added", "New requirements"),
        list(d.reqs_changed, "kept", "Reworded requirements"),
        list(d.reqs_dropped, "dropped", "Requirements dropped"))),
    list(d.kept, "kept", d.goal_change ? "Kept (done or still to do)" : "Kept (done)"),
    list(d.dropped, "dropped", "Dropped"),
    (d.stops || []).length > 0 && h("p", { class: "bad-text small" }, "Approving stops " + d.stops.join(", ") + ", which is still running."),
    list(d.added, "added", "New steps"),
    h("div", { class: "row", style: "margin-top:12px" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/epics/" + c.epic.id + "/approve", {}), "Approved; the new steps are queued") }, "Approve the re-plan"),
      h("button", { onclick: act(() => api("POST", "/api/epics/" + c.epic.id + "/stop", {}), "Stopped") }, "Stop the epic")));
}

// Planned steps (not made yet), by milestone, with what each waits for.
function plannedSteps(p) {
  const rows = p.tasks.map((t, i) => {
    const after = t.after === null || t.after === undefined ? (i ? [i] : []) : t.after;
    // A step that needs nothing in its own milestone waits for the one before.
    const m = t.milestone;
    const prevM = m ? Math.max(0, ...p.tasks.slice(0, i).map((x) => x.milestone || 0).filter((x) => x < m)) : 0;
    const inSame = after.some((n) => p.tasks[n - 1] && p.tasks[n - 1].milestone === m);
    const lane = m && prevM && !inSame ? "when milestone " + prevM + " is done"
      : after.length === 0 ? (i ? "starts with the others" : "first")
      : "after " + after.join(" and ");
    return h("div", { class: "step-row" },
      h("span", { class: "step-n" }, i + 1),
      h("div", { class: "grow" }, h("div", {}, t.title), h("div", { class: "muted small" }, [t.role && (t.role === "you" ? "for you" : "role " + t.role), "covers " + t.covers.join(", "), lane].filter(Boolean).join(" · "))));
  });
  if (!p.milestones.length) return h("div", {}, rows);
  return h("div", {}, p.milestones.map((m, mi) => h("div", { class: "milestone" },
    h("div", { class: "milestone-head" }, "Milestone " + (mi + 1) + ": " + m),
    rows.filter((_, i) => p.tasks[i].milestone === mi + 1))));
}

// The epic's tasks, by milestone, with lanes and helpers marked.
function epicSteps(c, byId) {
  const ms = c.epic.milestones;
  const helper = { plan: "writes the plan", replan: "re-plans the rest", verify: "checks the results", replaced: "replaced by a re-plan" };
  const outline = c.outline || {};
  // Child steps sit under the step they were split from, numbered 1.2.1.
  const kids = {};
  for (const t of c.tasks) if (t.parent_id && byId[t.parent_id]) (kids[t.parent_id] = kids[t.parent_id] || []).push(t);
  for (const k of Object.values(kids)) k.sort((a, b) => a.id - b.id);
  const card = (t) => {
    const children = kids[t.id] || [];
    const waits = [t.after_task, ...(t.wait_for || [])].filter((x) => x && byId[x] && !["plan", "replan"].includes(byId[x].kind) && byId[x].parent_id !== t.id);
    const num = outline[t.id];
    const childDone = children.filter((k) => k.status === "done").length;
    return h("div", { class: "step-node" },
      h("div", { class: "card clickable" + (t.kind === "replaced" ? " faded" : ""), onclick: () => (location.hash = "#/tasks/" + t.id) },
        h("div", { class: "row spread" }, h("h3", {}, num && h("span", { class: "outline-num" }, num), "#" + t.id + " " + t.title), pill(t.kind === "replaced" ? "replaced" : t.status)),
        h("div", { class: "muted small" }, [helper[t.kind] || (t.role && "role " + t.role), t.backend === "you" && "for you", t.covers.length && "covers " + t.covers.join(", "),
          children.length && "split into " + children.length + " steps, " + childDone + " done; finishes up after them",
          waits.length > 1 ? "waits for " + waits.map((x) => "#" + x).join(", ") : "", t.retries ? "tried again" : ""].filter(Boolean).join(" · "))),
      children.length ? h("div", { class: "step-kids" }, children.map(card)) : "");
  };
  const top = c.tasks.filter((t) => !t.parent_id || !byId[t.parent_id]);
  if (!ms.length) return h("div", {}, top.map(card));
  const inM = (m) => top.filter((t) => t.milestone === m);
  const others = top.filter((t) => t.milestone === null || t.milestone === undefined || t.milestone < 0 || t.milestone >= ms.length);
  return h("div", {},
    others.filter((t) => t.kind === "plan").map(card),
    ms.map((name, m) => {
      const steps = inM(m);
      const live = c.tasks.filter((t) => t.milestone === m && t.kind !== "replaced" && !(kids[t.id] || []).length);
      const done = live.length > 0 && live.every((t) => t.status === "done");
      return h("div", { class: "milestone" },
        h("div", { class: "milestone-head row spread" }, h("span", {}, "Milestone " + (m + 1) + ": " + name), done ? pill("done") : h("span", { class: "muted small" }, live.filter((t) => t.status === "done").length + " of " + live.length + " done")),
        steps.map(card));
    }),
    others.filter((t) => t.kind !== "plan").map(card));
}

// Where an epic's tasks work and what each one may do: shown while you
// look over the plan too, with a Freedom pick per step.
async function epicSetup(c, byId, picks) {
  const s = c.setup;
  const id = c.epic.id;
  const KIND = {
    own: "a folder of its own, shared by every step",
    folder: "a folder on this PC, shared by every step",
    project: "the project's folder",
    scratch: "",
  };
  const folder = s.folder
    ? [h("code", {}, s.folder), " ", s.git ? h("span", { class: "pill done" }, "git repo") : h("span", { class: "pill" }, KIND[s.kind] || "folder"),
      " ", h("button", { class: "small", onclick: act(() => api("POST", "/api/epics/" + id + "/open", {}), (r) => "Opened " + r.folder) }, "Open folder"), " ", h("button", { class: "small", title: "Edit the epic's files on the Code page; its steps see what you have open", onclick: () => openInCode(s.folder) }, "Open in Code"), " ", h("button", { class: "small", onclick: () => (location.hash = "#/codelog/" + id) }, "Commit log")]
    : [h("button", { class: "small", style: "margin-right:8px", onclick: () => (location.hash = "#/codelog/" + id) }, "Commit log"), h("span", { class: "muted" }, "No folder: each step works in a scratch folder only it sees, so later steps can't open earlier files. Steps can ask you for space, or pick a folder below.")];
  const note = s.git ? "Each step works on its own branch, in its own copy of the repo." : s.folder ? "Steps change files in this folder directly; later steps see what earlier ones wrote." : "";
  // Turn a plain folder into a git repo: later steps then get a branch each.
  const makeRepo = s.folder && !s.git && s.kind !== "scratch" && h("button", {
    class: "small",
    title: "Runs git init here and commits the folder as it is now. Nothing is changed or uploaded. From then on each step that starts works on its own branch, you see its changes as a diff, and you merge what you want to keep.",
    onclick: act(() => api("POST", "/api/epics/" + id + "/git", {}), (r) => "Made it a git repo (first commit " + r.commit + ")"),
  }, "Make this folder a git repo");
  const python = s.python === "off" ? "off for this epic"
    : s.container ? s.container + (s.python ? " (" + s.python + " profile)" : "") + ", started when a step needs it and stopped when idle"
    : s.git ? "a container per step, each on its own copy" : "a container per step";
  // Change where it works (steps that already started keep their folder).
  const change = h("details", { class: "space-change" }, h("summary", {}, "Change where it works"));
  change.addEventListener("toggle", async () => {
    if (!change.open || change.dataset.ready) return;
    change.dataset.ready = "1";
    const now = s.kind === "scratch" ? "project" : s.kind;
    const ch = await spaceChooser(now, s.kind === "folder" ? s.folder : "", s.python, s.project_folder);
    change.append(ch.el, h("p", { class: "muted small" }, "Steps that already started keep the folder they have."),
      h("button", { class: "primary small", onclick: act(() => api("POST", "/api/epics/" + id + "/space", ch.value()), "Saved where it works") }, "Save"));
  });
  const profileSelect = (now, onchange) => h("select", { class: "small", onchange },
    s.profiles.map((p) => h("option", { value: p, selected: p === now ? "selected" : null }, p)));
  const t = (r) => r.tools || {};
  const toolCells = (tools) => ["files", "commands", "git", "web", "python"].map((k) => h("td", { class: tools[k] === "off" ? "muted" : "" }, tools[k] || "?"));
  const head = (first) => h("tr", {}, [first, "Role", "Freedom", "Branch", "Files", "Commands", "Git", "Web", "Python"].map((x) => h("th", {}, x)));
  let table;
  if (c.epic.proposal && c.epic.proposal.kind !== "replan" && s.planned.length) {
    // The plan waiting for approval: pick each step's freedom first.
    table = h("table", { class: "small" }, head("Step"),
      s.planned.map((r, i) => {
        const tools = r.tools || {};
        let pick = "";
        if (!r.you) {
          const sel = profileSelect(tools.profile, null);
          picks[i] = { get value() { return sel.value === tools.profile ? null : sel.value; } };
          pick = sel;
        }
        return h("tr", {},
          h("td", {}, i + 1),
          h("td", {}, r.you ? "you" : (r.role || "none")),
          h("td", {}, pick || h("span", { class: "muted" }, "you")),
          h("td", {}, s.git ? h("span", { class: "muted" }, "its own, when it starts") : h("span", { class: "muted" }, "none")),
          r.you ? ["", "", "", "", ""].map(() => h("td", { class: "muted" }, "")) : toolCells(tools));
      }));
  } else {
    const rows = s.tasks.filter((r) => byId[r.task] && !["plan", "replan", "verify", "replaced"].includes(byId[r.task].kind));
    table = rows.length ? h("table", { class: "small" }, head("Task"),
      rows.map((r) => {
        const you = byId[r.task].backend === "you";
        const freedom = you ? h("span", { class: "muted" }, "you")
          : r.can_change ? profileSelect(t(r).profile, (ev) => act(() => api("POST", "/api/tasks/" + r.task + "/profile", { profile: ev.target.value }), "Saved; it uses " + ev.target.value + " when it starts")(ev))
          : h("span", {}, t(r).profile || "?");
        return h("tr", {},
          h("td", {}, h("a", { href: "#/tasks/" + r.task }, "#" + r.task)),
          h("td", {}, you ? "you" : (r.role || "none")),
          h("td", {}, freedom),
          h("td", {}, r.branch ? h("code", {}, r.branch) : h("span", { class: "muted" }, "none"), r.branch_planned && h("div", { class: "muted" }, "when it starts")),
          toolCells(t(r)));
      })) : null;
  }
  return h("div", { class: "card setup", "data-hold": "" },
    h("div", { class: "row spread" }, h("h3", {}, "Setup"), h("span", { class: "muted small" }, "Project " + (s.project || "?"))),
    h("div", { class: "row small", style: "gap:6px;flex-wrap:wrap" }, h("span", {}, "Folder:"), ...folder),
    note && h("p", { class: "muted small" }, note, makeRepo ? " " : "", makeRepo || ""),
    h("div", { class: "row small", style: "gap:6px;flex-wrap:wrap;margin-top:4px" }, h("span", {}, "Runs in:"),
      runsInBadge(s.python === "off" ? "off" : "", true, s.containment),
      h("span", {}, s.python === "off" ? "every step's commands run on this PC, in its folder, with your approvals" : python + ". Every command of every step runs there, not on this PC.")),
    s.containment && whereItRuns(s.containment, "its steps"),
    s.python !== "off" && epicCommandsSwitch(id, s),
    s.python !== "off" && epicReads(id, s.reads || [], s.reads_skipped || []),
    change,
    await epicModels(c),
    h("p", { class: "muted small" }, "Freedom is what a step may do: its permission profile, from its role unless you pick another. It can be changed until the step starts."),
    table ? h("div", { class: "table-wrap" }, table) : h("p", { class: "muted small" }, "Steps appear here once the plan is written."));
}

// Whether the commands its steps run in its container go ahead without
// asking. On to begin with: the container has no internet and sees only
// the epic's folder, and your check model still looks at each one.
function epicCommandsSwitch(id, s) {
  const box = h("input", { type: "checkbox", checked: s.commands_free || null });
  box.onchange = act(() => api("POST", "/api/epics/" + id + "/commands", { ask: !box.checked }),
    () => box.checked ? "Its container commands go ahead without asking" : "Its commands ask first again");
  return h("label", { class: "row small", style: "gap:6px;margin:6px 0 0", title: "Deletes Forge recognises and words on your dangerous list still ask. Every command that goes ahead is logged under Settings › Commands that don't ask." },
    box, h("span", {}, "Commands in its container go ahead without asking",
      h("span", { class: "muted" }, s.commands_free ? " (your check model still looks at each one; deletes still ask)" : s.commands_free_all ? " (off for this epic: each one asks)" : " (off for every epic in Settings; ticking turns it on for this one)")));
}

// The models an epic may use: any, or only the ones you tick, a model per
// role, local only, and Two minds on its steps.
async function epicModels(c) {
  const id = c.epic.id;
  const lock = c.epic.models || { only: [], roles: {}, local_only: false, minds: false };
  const names = (await modelOptions()).slice(1).map(([v]) => v);
  let twins = {};
  try { twins = (await api("GET", "/api/variety/twins")).twins || {}; } catch (e) { if (e instanceof NeedToken) throw e; }
  const locked = h("input", { type: "checkbox", checked: lock.only.length > 0 || Object.keys(lock.roles).length > 0 });
  const ticks = names.map((n) => ({ n, box: h("input", { type: "checkbox", checked: lock.only.includes(n) }) }));
  const roles = [...new Set((c.setup.planned || []).concat(c.setup.tasks || []).map((r) => r.role).filter(Boolean))];
  const rolePicks = roles.map((r) => ({ r, sel: select([["", "any of the ticked models"], ...names.map((n) => [n, n])], lock.roles[r] || "", { class: "small", style: "width:auto" }) }));
  const local = h("input", { type: "checkbox", checked: lock.local_only });
  const minds = h("input", { type: "checkbox", checked: lock.minds });
  const warn = h("div", { class: "muted small" });
  const check = () => {
    const on = ticks.filter((t) => t.box.checked).map((t) => t.n);
    const pairs = [];
    on.forEach((a, i) => on.slice(i + 1).forEach((b) => { if ((twins[a] || []).includes(b)) pairs.push(a + " and " + b); }));
    warn.textContent = pairs.length ? "Near twins on the variety map: " + pairs.join("; ") + ". They tend to make the same mistakes, so Two minds and reviews gain little from both." : "";
  };
  ticks.forEach((t) => t.box.addEventListener("change", check));
  check();
  const describe = () => {
    const bits = [];
    if (lock.only.length) bits.push("only " + lock.only.join(", "));
    Object.entries(lock.roles).forEach(([r, m]) => bits.push(r + " uses " + m));
    if (lock.local_only) bits.push("local models only");
    if (lock.minds) bits.push("Two minds on its steps");
    return bits.length ? bits.join("; ") : "any model (Forge picks the best for each step)";
  };
  return h("details", { class: "space-change" },
    h("summary", {}, "Models: " + describe()),
    h("label", { class: "row small" }, locked, "Only use the models I tick"),
    h("div", { class: "row small", style: "flex-wrap:wrap;gap:4px 14px;margin:4px 0 8px 22px" },
      ticks.map((t) => h("label", { class: "row", style: "gap:4px;margin:0" }, t.box, t.n))),
    warn,
    rolePicks.length > 0 && h("div", { class: "small" }, h("div", { class: "muted" }, "A model for a role:"),
      rolePicks.map((p) => h("div", { class: "row", style: "gap:8px;margin:2px 0" }, h("span", { style: "min-width:90px" }, p.r), p.sel))),
    h("label", { class: "row small" }, local, "Local models only: never Claude or Gemini, even when a step is stuck"),
    h("label", { class: "row small" }, minds, "Two minds on its steps: two different models answer each step, then a merge"),
    h("p", { class: "muted small" }, "Retries move to the next ticked model, not outside the list. A step whose model is outside the list uses one in it. Steps already running keep their model."),
    h("button", { class: "primary small", onclick: act(() => api("POST", "/api/epics/" + id + "/models", {
      only: locked.checked ? ticks.filter((t) => t.box.checked).map((t) => t.n) : [],
      roles: locked.checked ? Object.fromEntries(rolePicks.filter((p) => p.sel.value).map((p) => [p.r, p.sel.value])) : {},
      local_only: local.checked, minds: minds.checked,
    }), "Saved the epic's models") }, "Save"));
}

// Folders and drives of this PC the epic's container may read, but never
// change: for work that has to look beyond its own folder.
function epicReads(id, reads, skipped) {
  const box = h("textarea", { rows: 2, style: "width:100%", placeholder: "C:\\\nD:\\Media" }, reads.join("\n"));
  const save = act(() => api("POST", "/api/epics/" + id + "/space", { reads: box.value.split("\n").map((x) => x.trim()).filter(Boolean) }),
    (r) => (r.reads && r.reads.length ? "Its container can read " + r.reads.join(", ") : "Its container reads only its own folder") + "; running steps get it from their next command");
  return h("details", { class: "space-change", open: reads.length ? "open" : null },
    h("summary", {}, reads.length ? "Can also read: " + reads.join(", ") : "Let it read other folders or drives"),
    skipped.length > 0 && h("p", { class: "warn-text small" }, "Left out last time: " + skipped.join(", ") +
      ". Docker can't see " + (skipped.length > 1 ? "them" : "it") + " (a drive Docker Desktop doesn't share, or a cloud or network drive), so steps ran without " +
      (skipped.length > 1 ? "them" : "it") + ". Remove " + (skipped.length > 1 ? "them" : "it") + " here, or restart Docker Desktop and run a step again."),
    h("p", { class: "muted small" }, "One folder or drive per line, like C:\\ or D:\\Media. They appear read-only inside the container under /read (C:\\ is /read/C), and steps are told where. Nothing there can be changed or deleted."),
    box, h("button", { class: "small primary", onclick: save }, "Save"));
}

// ---------- Branch graph ----------

// Each step's branch drawn off the epic's base branch over time: merged
// branches join back, working ones run on to now, and runs that failed or
// were handed back are marked red.
function epicGraphCard(id) {
  const box = h("div", { class: "card graph-card" }, h("div", { class: "muted small" }, "Drawing the branches…"));
  api("GET", "/api/epics/" + id + "/graph").then((g) => refill(box, epicGraph(g))).catch((e) => refill(box, h("div", { class: "bad small" }, e.message)));
  return box;
}

function epicGraph(g) {
  const started = g.steps.filter((s) => s.start);
  const waiting = g.steps.length - started.length;
  const head = h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "Branches"),
    h("span", { class: "muted small" }, (g.git ? "off " + (g.base || "the base branch") : "steps over time (the folder has no git)") + (waiting ? " · " + waiting + " not started yet" : "")));
  if (!started.length) return h("div", {}, head, empty("No step has started yet."));
  const now = Date.now();
  const t0 = Math.min(...started.map((s) => Date.parse(s.start)));
  // Lanes: a step takes the first lane free when it starts.
  const lanes = [];
  const rows = started.slice().sort((a, b) => Date.parse(a.start) - Date.parse(b.start)).map((s) => {
    const a = Date.parse(s.start), b = s.end ? Date.parse(s.end) : now;
    let lane = lanes.findIndex((end) => end < a);
    if (lane < 0) { lane = lanes.length; lanes.push(b); } else lanes[lane] = b;
    return { s, a, b, lane };
  });
  const W = 760, L = 70, R = 76, laneH = 30;
  const above = Math.ceil(lanes.length / 2), below = Math.floor(lanes.length / 2);
  const mainY = 22 + above * laneH + 14, H = mainY + below * laneH + 40;
  // Order, not clock time: each start or end gets its own place along the
  // line, so short steps don't vanish and labels don't pile up. Steps
  // still going end at "now".
  const events = rows.flatMap((r) => [{ r, end: false, t: r.a }, ...(r.s.end ? [{ r, end: true, t: r.b }] : [])])
    .sort((x, y) => x.t - y.t || (x.r === y.r ? x.end - y.end : 0));
  const slot = (W - L - R) / (events.length + 1);
  const pos = new Map();
  events.forEach((e, i) => pos.set(e.r.s.id + (e.end ? "e" : "s"), L + i * slot));
  const X = (r, end) => (end && !r.s.end ? W - R : pos.get(r.s.id + (end ? "e" : "s")));
  const laneY = (lane) => (lane % 2 === 0 ? mainY - (Math.floor(lane / 2) + 1) * laneH : mainY + (Math.floor(lane / 2) + 1) * laneH);
  const kids = [svgEl("line", { x1: L, x2: W - R, y1: mainY, y2: mainY, class: "g-main" }),
    svgEl("text", { x: 8, y: mainY + 4, class: "g-k" }, (g.base || "base").slice(0, 10))];
  rows.forEach(({ s, lane }, i) => {
    const colour = STEP_COLOURS[i % STEP_COLOURS.length];
    const y = laneY(lane), xa = X(rows[i], false), xb = Math.max(X(rows[i], true), xa + 40);
    const joins = s.merged === true || (!g.git && s.status === "done");
    const open = !s.end;
    const d = `M${xa},${mainY} C${xa + 10},${mainY} ${xa + 4},${y} ${xa + 14},${y} L${joins ? xb - 14 : xb},${y}` + (joins ? ` C${xb - 4},${y} ${xb - 10},${mainY} ${xb},${mainY}` : "");
    const link = svgEl("a", { href: "#/tasks/" + s.id },
      svgEl("title", {}, "#" + s.id + " " + s.title + " · " + (STATUS_WORDS[s.status] || s.status) + (s.merged === false ? " · not merged" + (s.ahead ? " (" + s.ahead + " commits)" : "") : s.merged ? " · merged" : "") + (s.troubles ? " · " + s.troubles + " run(s) went wrong" : "")),
      svgEl("path", { d, class: "g-branch" + (open ? " open" : ""), stroke: colour }),
      svgEl("circle", { cx: xa + 14, cy: y, r: 4, fill: "var(--panel)", stroke: colour, "stroke-width": 2.5 }),
      joins ? svgEl("circle", { cx: xb, cy: mainY, r: 5, fill: colour })
        : svgEl("circle", { cx: xb, cy: y, r: 4.5, fill: s.status === "failed" ? "var(--bad)" : "var(--panel)", stroke: s.status === "failed" ? "var(--bad)" : colour, "stroke-width": 2.5 }),
      s.troubles ? svgEl("circle", { cx: (xa + xb) / 2, cy: y, r: 5, fill: "var(--bad)" }) : null,
      svgEl("text", { x: xa + 22, y: y < mainY ? y - 8 : y + 16, class: "g-label" }, ("#" + s.id + " " + s.title).slice(0, 38)),
      open && !joins ? svgEl("text", { x: xb + 8, y: y + 4, class: "g-k" }, s.status === "running" || s.status === "checking" ? "working" : (STATUS_WORDS[s.status] || s.status)) : null);
    kids.push(link);
  });
  const day = (t) => new Date(t).toLocaleString([], { day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" });
  kids.push(svgEl("text", { x: L, y: H - 8, class: "g-k" }, day(t0)), svgEl("text", { x: W - R, y: H - 8, class: "g-k", "text-anchor": "end" }, "now"),
    svgEl("text", { x: (L + W - R) / 2, y: H - 8, "text-anchor": "middle" }, "in order, not to scale"));
  return h("div", {}, head,
    h("div", { class: "graph-wrap" }, svgEl("svg", { viewBox: `0 0 ${W} ${H}`, class: "epic-graph", role: "img", "aria-label": "Branch graph of the epic's steps" }, kids)),
    h("div", { class: "muted small" }, "A branch that joins back is merged. Red marks a run that failed or was handed back. Click a branch to open its step."));
}

// ---------- Work trail ----------

// One piece of work from your ask to its follow-ups, each part clickable.
function workTrail(nodes) {
  if (!nodes || nodes.length < 2) return null;
  return h("div", { class: "trail", role: "list" }, nodes.map((n, i) => [
    i ? h("span", { class: "trail-arrow", "aria-hidden": "true" }, "→") : null,
    h(n.href ? "a" : "span", { class: "trail-node " + (n.kind || ""), href: n.href || null, role: "listitem", title: n.tip || null },
      n.label, n.sub && h("small", {}, n.sub))]));
}

function shortText(s, n) { s = String(s || "").replace(/\s+/g, " ").trim(); return s.length > n ? s.slice(0, n - 1) + "…" : s; }

function epicTrail(c) {
  const e = c.epic;
  const steps = c.tasks.filter((t) => !["plan", "replan", "replaced"].includes(t.kind) && t.status !== "cancelled" && !t.parent_id);
  const nodes = [{ label: "Your ask", sub: "“" + shortText(e.goal, 40) + "”", kind: "ask" },
    { label: "Plan", sub: steps.length + " step" + (steps.length === 1 ? "" : "s") + (c.epic.milestones.length ? ", " + c.epic.milestones.length + " milestones" : "") }];
  const shown = steps.slice(0, 8);
  for (const t of shown) {
    const bad = t.status === "failed" || t.retries > 0;
    nodes.push({ label: (c.outline && c.outline[t.id] ? c.outline[t.id] + " " : "") + shortText(t.title, 26), sub: (STATUS_WORDS[t.status] || t.status) + (t.retries ? ", tried again" : ""),
      kind: t.status === "done" && !t.retries ? "ok" : bad ? "bad" : t.status === "running" ? "now" : "", href: "#/tasks/" + t.id, tip: "#" + t.id + " " + t.title });
  }
  if (steps.length > shown.length) nodes.push({ label: "+" + (steps.length - shown.length) + " more", sub: "below" });
  for (const l of c.log.filter((l) => l.kind === "goal" || l.kind === "you").slice(-2)) nodes.push({ label: "Follow-up", sub: "“" + shortText(l.text, 34) + "”", kind: "ask" });
  if (e.stage === "done") nodes.push({ label: "Done", sub: c.done + " of " + c.total + " steps", kind: "ok" });
  return nodes;
}

// The epic's steps working now, each with its command's last line, and a
// way into the Terminal panel for this epic.
function epicWorkingNow(e, mine) {
  const te = (status && status.task_epics) || {};
  const now = ((status && status.running) || []).filter((r) => mine.has(r.task_id) || te[String(r.task_id)] === e.id);
  if (!now.length) return null;
  return h("div", { class: "card epic-now" },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "Working now"),
      h("button", { type: "button", class: "small", title: "Shows this epic's commands, and a shell inside its container", onclick: () => setTermOpen(true) }, "Open the terminal")),
    now.map((r) => h("div", { class: "epic-now-row" },
      h("a", { href: "#/tasks/" + r.task_id }, "#" + r.task_id + " " + r.title),
      r.live ? h("button", { type: "button", class: "link", title: "Show it in the Terminal panel", onclick: () => openTerminal(r.live.id) }, liveLine(r)) : h("span", { class: "muted small" }, r.step || "Starting…"),
      r.eta && h("span", { class: "small" }, etaLabel(r.eta)))));
}
