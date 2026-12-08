// ---------- Activity ----------

// A live map of everything in motion: one lane per place models run (this
// PC, the other PC, the cloud), with what runs there now and what waits
// for it; then work queued for wherever has room, what waits for you, and
// what ended in the last day. Refreshes every two seconds.
async function activity() {
  const a = await api("GET", "/api/activity");
  const mine = (t) => !currentProject || t.project === currentProject;
  const gpuFor = (lane) => {
    if (lane.local) return (status.gpus || [])[0];
    const ag = (status.agents || []).find((x) => x.backend === lane.name);
    return ag && ag.report && (ag.report.gpus || [])[0];
  };
  const where = (lane) => lane.cloud ? "Cloud" : lane.local ? "This PC" : "Other PC";
  const lastLines = (text, n) => text.split("\n").filter((l) => l.trim()).slice(-n).join("\n");
  const taskLink = (t, extra) => h("div", { class: "act-item clickable", onclick: () => (location.hash = "#/tasks/" + t.id) },
    h("div", { class: "row spread" },
      h("span", {}, !currentProject && projectTag(t.project), "#" + t.id + " " + t.title),
      extra && extra[0]),
    extra && extra[1] && h("div", { class: "muted small" }, extra[1]));
  const lanes = a.lanes.filter((l) => l.running.length || l.queued.length || !l.cloud || l.name === status.cloud_backend);
  const lane = (l) => {
    const g = gpuFor(l);
    const pct = g && g.vram_total_mb ? Math.round((100 * g.vram_used_mb) / g.vram_total_mb) : null;
    const running = l.running.filter((r) => mine(r));
    const queued = l.queued.filter(mine);
    return h("div", { class: "card lane" + (running.length ? " busy" : "") },
      h("div", { class: "row spread" }, h("h3", {}, l.name), h("span", { class: "muted small" }, where(l))),
      pct !== null && h("div", { class: "gpu", title: g.name },
        h("div", { class: "label" }, h("span", {}, g.name.replace("NVIDIA GeForce ", "")), h("span", {}, gb(g.vram_used_mb) + "/" + gb(g.vram_total_mb) + " GB")),
        h("div", { class: "bar" }, h("div", { style: "width:" + pct + "%" }))),
      running.length ? running.map((r) => h("div", { class: "act-run clickable", onclick: () => (location.hash = "#/tasks/" + r.task_id) },
        h("div", { class: "row spread" }, h("strong", {}, !currentProject && r.project && projectTag(r.project), "#" + r.task_id + " " + r.title), h("span", { class: "muted small" }, ago(r.started_at))),
        h("div", { class: "muted small" }, r.model),
        r.step && !r.paused ? h("div", { class: "small" }, "Now: " + r.step + (r.steps ? " · step " + r.steps : "")) : null,
      r.paused ? h("div", { class: "muted small" }, "Paused while Forge steps aside.") :
          r.live ? h("pre", { class: "live act-live" }, lastLines(r.live, 4)) : h("div", { class: "muted small" }, "Starting..."),
        contextGauge(r.context))) : h("div", { class: "muted small act-idle" }, "Idle"),
      queued.length ? h("div", { class: "act-queue" }, h("div", { class: "muted small" }, queued.length + " queued for " + l.name),
        queued.slice(0, 6).map((t) => taskLink(t, [null, t.why || "next when there is room"]))) : "");
  };
  const queued = a.queued.filter(mine);
  const waiting = a.waiting.filter(mine);
  const ended = a.ended.filter(mine);
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", {}, "Activity"),
      h("span", { class: "muted small" }, status.on_hold ? "On hold: nothing new starts" : status.stepping_aside ? "Stepping aside: " + status.stepping_aside : "Updates every 2 seconds")),
    h("div", { class: "lanes" }, lanes.map(lane)),
    h("div", { class: "grid act-cols" },
      h("div", { class: "card" }, h("h3", {}, "Queued for any free place"),
        queued.length ? queued.slice(0, 15).map((t) => taskLink(t, [t.status === "handed-back" ? pill(t.status) : null,
          t.away ? "starts when you're away" : t.not_before && new Date(t.not_before) > new Date() ? "starts " + localTime(t.not_before) : t.why || "next when there is room"]))
          : h("div", { class: "muted small" }, "Nothing queued.")),
      h("div", { class: "card" + (waiting.length || a.approvals ? " attention" : "") }, h("h3", {}, "Waiting for you"),
        a.approvals ? h("div", { class: "act-item clickable", onclick: () => (location.hash = "#/") }, a.approvals + " approval" + (a.approvals === 1 ? "" : "s") + " to answer on Home") : "",
        waiting.length ? waiting.map((t) => taskLink(t, [null, t.why ? t.why.why : "Waiting for you"]))
          : !a.approvals && h("div", { class: "muted small" }, "Nothing needs you.")),
      h("div", { class: "card" }, h("h3", {}, "Ended today"),
        ended.length ? ended.map((t) => taskLink(t, [pill(t.status), ago(t.updated_at)]))
          : h("div", { class: "muted small" }, "Nothing has finished in the last day."))),
    h("h2", {}, "Your year"),
    await yearCard());
}

// The year calendar: one square a day for the last 53 weeks, darker for
// more runs. Fetched at most every five minutes, as the page redraws often.
const yearCache = { key: null, at: 0, data: null };
const YEAR_LEVELS = [0, 1, 3, 6, 11];
function yearLevel(runs) {
  let l = 0;
  for (let i = 0; i < YEAR_LEVELS.length; i++) if (runs >= YEAR_LEVELS[i]) l = i;
  return l;
}
// Columns of weeks (Monday first) from the first day to today.
function yearWeeks(first, today, byDay) {
  const day = (s) => new Date(s + "T12:00:00");
  const iso = (d) => d.getFullYear() + "-" + String(d.getMonth() + 1).padStart(2, "0") + "-" + String(d.getDate()).padStart(2, "0");
  const start = day(first);
  start.setDate(start.getDate() - ((start.getDay() + 6) % 7));
  const end = day(today);
  const weeks = [];
  for (const d = start; d <= end; d.setDate(d.getDate() + 1)) {
    if (!weeks.length || weeks[weeks.length - 1].length === 7) weeks.push([]);
    const key = iso(d);
    weeks[weeks.length - 1].push(key < first ? null : { day: key, ...(byDay[key] || { runs: 0, done: 0, failed: 0, minutes: 0 }) });
  }
  return weeks;
}
async function yearCard() {
  const key = currentProject || "";
  if (yearCache.key !== key || Date.now() - yearCache.at > 300000) {
    yearCache.data = await api("GET", "/api/activity/year?project=" + encodeURIComponent(key)).catch(() => null);
    yearCache.key = key; yearCache.at = Date.now();
  }
  const y = yearCache.data;
  if (!y) return h("div", { class: "card muted small" }, "Couldn't load the year.");
  const byDay = Object.fromEntries(y.days.map((d) => [d.day, d]));
  const weeks = yearWeeks(y.first, y.today, byDay);
  const fmt = (s) => new Date(s + "T12:00:00").toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short", year: "numeric" });
  const tip = (d) => fmt(d.day) + ": " + (d.runs ? d.runs + (d.runs === 1 ? " run" : " runs") + ", " + d.done + " done" + (d.failed ? ", " + d.failed + " failed" : "") + ", " + Math.round(d.minutes) + " min" : "nothing ran");
  let lastMonth = -1;
  const months = weeks.map((w) => {
    const first = w.find(Boolean);
    const m = first ? new Date(first.day + "T12:00:00").getMonth() : lastMonth;
    const label = m !== lastMonth ? new Date(2000, m, 1).toLocaleDateString(undefined, { month: "short" }) : "";
    lastMonth = m;
    return h("span", {}, label);
  });
  return h("div", { class: "card" },
    h("p", { class: "small", style: "margin-top:0" },
      y.runs ? [y.runs + " runs on " + y.active_days + " days, " + y.done + " done, " + y.hours + " hours of model time. ",
        y.streak > 1 ? "Busy " + y.streak + " days in a row now; " : "", "longest run of days: " + y.longest_streak + "."] : "Nothing has run yet this year."),
    h("div", { class: "year-wrap" },
      h("div", { class: "year-months" }, months),
      h("div", { class: "year-grid" }, weeks.map((w) => h("div", { class: "year-week" },
        w.map((d) => d ? h("span", { class: "year-day l" + yearLevel(d.runs) + (d.failed && !d.done ? " bad" : ""), title: tip(d), "aria-label": tip(d) }) : h("span", { class: "year-day none" })))))),
    h("div", { class: "row small muted", style: "gap:4px;margin-top:6px" }, "Less", YEAR_LEVELS.map((_, i) => h("span", { class: "year-day l" + i })), "More",
      h("span", { class: "year-day l2 bad", style: "margin-left:12px" }), "only failures that day"));
}

// ---------- Board ----------

// Work laid out by where it runs: waiting for any free place, each PC and
// cloud place, you, and done today. Drag a card that has not started to
// another column to move it there.
let boardDrag = null;
async function board() {
  const a = await api("GET", "/api/activity");
  const mine = (t) => !currentProject || t.project === currentProject;
  const tp = status.task_projects || {};
  const titles = status.task_titles || {};
  const approvals = (status.pending_approvals || []).filter((x) => inProject(tp[String(x.task_id)]));
  const asking = new Set(approvals.map((x) => x.task_id));
  const gpuFor = (lane) => {
    if (lane.local) return (status.gpus || [])[0];
    const ag = (status.agents || []).find((x) => x.backend === lane.name);
    return ag && ag.report && (ag.report.gpus || [])[0];
  };
  const lanes = a.lanes.filter((l) => l.running.length || l.queued.length || !l.cloud || l.name === status.cloud_backend);
  const placeNames = lanes.map((l) => l.name);
  const move = (id, backend) => act(() => api("POST", `/api/tasks/${id}/place`, { backend }),
    backend ? "Moved to " + backend : "It runs wherever there is room")();
  const toInbox = (key) => () => { inboxSel = key; location.hash = "#/"; };
  const card = (t, meta, right, opts) => {
    opts = opts || {};
    const el = h("div", { class: "bd-card" + (opts.live ? " live-card" : ""), role: "button", tabindex: "0", draggable: opts.drag ? "true" : null,
      onclick: (e) => { if (e.target.closest("select")) return; opts.go ? opts.go() : (location.hash = "#/tasks/" + t.id); },
      onkeydown: (e) => { if (e.key === "Enter") e.currentTarget.click(); } },
      h("div", { class: "bd-title" }, !currentProject && t.project && projectTag(t.project), "#" + t.id + " " + t.title),
      h("div", { class: "bd-meta" }, h("span", {}, meta), right ? h("span", {}, right) : ""),
      opts.drag ? select([["", "Run on: any free place"], ...placeNames.map((n) => [n, "Run on: " + n])], opts.here || "", {
        class: "bd-move", "aria-label": "Where #" + t.id + " runs", onchange: (e) => move(t.id, e.target.value || null) }) : null);
    if (opts.drag) {
      el.addEventListener("dragstart", (e) => { boardDrag = t.id; e.dataTransfer.setData("text/plain", String(t.id)); e.dataTransfer.effectAllowed = "move"; el.classList.add("dragging"); });
      el.addEventListener("dragend", () => { boardDrag = null; el.classList.remove("dragging"); for (const c of document.querySelectorAll(".bd-col.over")) c.classList.remove("over"); });
    }
    return el;
  };
  const column = (name, sub, extra, cards, drop) => {
    const col = h("section", { class: "bd-col" + (drop === "you" ? " you" : ""), "aria-label": name },
      h("div", { class: "bd-head" }, h("div", { class: "row spread" }, h("b", {}, name), h("span", { class: "muted small" }, cards.length || "")), extra || "", h("div", { class: "muted small" }, sub)),
      cards.length ? cards : h("div", { class: "bd-empty muted small" }, drop === "you" ? "Nothing needs you." : drop !== undefined && drop !== "you" ? "Drop a waiting card here" : "Nothing here."));
    if (drop !== undefined && drop !== "you") {
      col.addEventListener("dragover", (e) => { if (boardDrag) { e.preventDefault(); col.classList.add("over"); } });
      col.addEventListener("dragleave", (e) => { if (!col.contains(e.relatedTarget)) col.classList.remove("over"); });
      col.addEventListener("drop", (e) => {
        e.preventDefault(); col.classList.remove("over");
        const id = Number(e.dataTransfer.getData("text/plain") || boardDrag);
        boardDrag = null;
        if (id) move(id, drop || null);
      });
    }
    return col;
  };
  const queuedWhy = (t) => t.away ? "when you're away" : t.not_before && new Date(t.not_before) > new Date() ? "starts " + localTime(t.not_before) : t.why || "next when there is room";
  const cols = [
    column("Any free place", "Starts wherever there is room first", null,
      a.queued.filter(mine).map((t) => card(t, queuedWhy(t), t.status === "handed-back" ? "handed back" : "", { drag: true })), ""),
    ...lanes.map((l) => {
      const g = gpuFor(l);
      const pct = g && g.vram_total_mb ? Math.round((100 * g.vram_used_mb) / g.vram_total_mb) : null;
      const running = l.running.filter(mine);
      const extra = pct !== null ? h("div", { class: "gpu", title: g.name },
        h("div", { class: "label" }, h("span", {}, g.name.replace("NVIDIA GeForce ", "")), h("span", {}, gb(g.vram_used_mb) + "/" + gb(g.vram_total_mb) + " GB")),
        h("div", { class: "bar" }, h("div", { style: "width:" + pct + "%" }))) : null;
      const sub = l.cloud ? "Cloud, within your spend caps" : l.local ? "This PC" : "Other PC";
      return column(l.name, running.length ? sub + " · busy" : sub, extra, [
        ...running.map((r) => card({ id: r.task_id, title: r.title, project: r.project }, r.paused ? "paused" : r.step ? r.step + (r.steps ? " · " + r.steps : "") : "starting", r.model, { live: true })),
        ...l.queued.filter(mine).map((t) => card(t, queuedWhy(t), "", { drag: true, here: l.name })),
      ], l.name);
    }),
    column("You", "Questions, approvals and your steps", null, [
      ...approvals.map((x) => card({ id: x.task_id, title: titles[String(x.task_id)] || "Task", project: tp[String(x.task_id)] }, "wants your OK", ago(x.created_at), { go: toInbox("a:" + x.id) })),
      ...a.waiting.filter((t) => mine(t) && !asking.has(t.id)).map((t) => card(t, t.why ? t.why.kind === "question" ? "has a question" : t.why.kind === "approval" ? "wants your OK" : "waiting for you" : "waiting for you", ago(t.updated_at), { go: toInbox("w:" + t.id) })),
    ], "you"),
    column("Done today", "Finished in the last day", null,
      a.ended.filter(mine).map((t) => card(t, t.status.replace("-", " "), ago(t.updated_at)))),
  ];
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", {}, currentProject ? "Board for " + currentProject : "Board"),
      h("span", { class: "muted small" }, "Drag a card that hasn't started to another place, or pick one under it. Updates every 2 seconds.")),
    h("div", { class: "board", style: "--cols:" + cols.length }, cols));
}

// ---------- Home ----------

let rolesCache = null;
async function roleOptions() {
  if (!rolesCache) rolesCache = await api("GET", "/api/roles");
  return [["", "Forge decides (chat, or the web for links and look-ups)"], ...rolesCache.map((r) => [r.name, r.name + " · " + r.description])];
}

let modelsCache = null;
// Installed models to choose from, with "automatic" first.
async function modelOptions(autoLabel) {
  if (!modelsCache) modelsCache = await api("GET", "/api/models");
  const names = [...new Set(modelsCache.map((m) => m.name))].sort();
  return [["", autoLabel || "Best model for the task"], ...names.map((n) => [n, n])];
}

// ---------- Inbox (Home) ----------

// Home is an inbox: a list of everything that needs you or finished for
// you, and a reading pane for the one you picked. Keys: J and K move, A
// allows, D refuses, R goes to the reply box, E files a result away, O
// opens the task.
let inboxSel = "";
// Whether the Inbox's "Done" group is open; it starts folded.
let doneShown = readStore("forge-inbox-done") === "1";
function doneTag(st) {
  return st === "done" ? ["Done", "ok"] : st === "failed" ? ["Failed", "risky"] : st === "cancelled" ? ["Cancelled", "plain"] : ["Check", "risky"];
}
let inboxIdx = 0;
const inboxTask = new Map();
async function home() {
  const s = status;
  const tp = s.task_projects || {};
  const titles = s.task_titles || {};
  const approvals = (s.pending_approvals || []).filter((a) => inProject(tp[String(a.task_id)]));
  // A task waiting on an approval shows once, as the approval.
  const asking = new Set(approvals.map((a) => a.task_id));
  const waiting = (s.waiting || []).filter((t) => inProject(t.project) && !asking.has(t.id));
  const suggested = (s.suggested || []).filter((t) => inProject(t.project));
  const running = (s.running || []).filter((r) => inProject(tp[String(r.task_id)]));
  const toRead = (s.to_read || []).filter((t) => inProject(t.project));
  const noticed = !currentProject && s.noticed ? s.noticed.top || [] : [];
  const projects = await loadProjects();
  const here = currentProject ? projectInfo(currentProject) : null;
  const queuedHere = (s.queued_tasks || []).filter((t) => !here || t.project === currentProject).sort((a, b) => (b.bump - a.bump) || (a.id - b.id));
  // Work that has ended, epic steps included, folded away until you open it.
  const unread = new Set(toRead.map((t) => t.id));
  const earlierRows = (s.earlier || []).filter((t) => inProject(t.project) && !unread.has(t.id)).slice(0, currentProject ? 40 : 15)
    .map((t) => ({ key: "d:" + t.id, tag: doneTag(t.status), title: "#" + t.id + " " + t.title,
      sub: (t.epic ? "Epic #" + t.epic.id + " step · " : "") + "ended " + ago(t.updated_at), at: t.updated_at, project: t.project, t, done: true }));

  // Every row of the list, in order, with what the pane shows for it.
  const groups = [
    ["Needs you", [
      ...approvals.map((a) => ({ key: "a:" + a.id, tag: ["Approve", "risky"], title: "#" + a.task_id + " " + (titles[String(a.task_id)] || "Task"), sub: "Wants to " + (a.details && a.details.headline ? a.details.headline : a.action), at: a.created_at, project: tp[String(a.task_id)], a })),
      ...waiting.map((t) => ({ key: "w:" + t.id, tag: t.proposal ? ["Split", "q"] : t.waiting && t.waiting.kind === "question" ? ["Question", "q"] : t.backend === "you" ? ["Your step", "q"] : ["Waiting", "q"],
        title: "#" + t.id + " " + t.title, sub: t.proposal ? "Wants to split into steps" : t.waiting ? t.waiting.why.replace(/^It asked you: /, "") : "Waiting for you", at: t.updated_at, project: t.project, t })),
      ...(s.epic_reviews || []).filter((e) => inProject(e.project)).map((e) => ({ key: "e:" + e.id, tag: ["Plan", "q"], title: "Epic #" + e.id + " " + e.goal,
        sub: planWaitWords(e), project: e.project, epicReview: e })),
      ...(currentProject ? [] : s.scout_decide || []).map((m) => ({ key: "m:" + m.model, tag: [m.verdict && m.verdict.answer === "yes" ? "Promote?" : "Keep?", "q"], title: m.model,
        sub: "Tested: " + m.advice, at: m.tried_at, scoutModel: m })),
      ...(currentProject ? [] : s.lineup_decide || []).map((c) => ({ key: "l:" + c.key, tag: [c.kind === "promote" ? "Promote?" : c.suggest === "unpromote" ? "Undo?" : "Move out?", "q"], title: c.model,
        sub: c.why, lineupCard: c })),
      ...(currentProject ? [] : s.budget_decide || []).map((d) => ({ key: "b:" + d.epic, tag: ["Budget", "risky"], title: "Epic #" + d.epic + " " + d.goal,
        sub: d.paused ? "Paused: its " + d.standing.by + " budget is used up" : Math.round(d.standing.share * 100) + "% of its " + d.standing.by + " budget used", budget: d })),
    ], "Nothing needs you right now."],
    ["To read", toRead.map((t) => ({ key: "r:" + t.id, tag: [t.status === "done" ? "Done" : t.status === "failed" ? "Failed" : "Check", t.status === "done" ? "ok" : "risky"], title: "#" + t.id + " " + t.title, sub: "Finished " + ago(t.updated_at), at: t.updated_at, project: t.project, t }))],
    ["Forge noticed", noticed.map((f) => ({ key: "n:" + f.id, tag: ["Noticed", "plain"], title: f.title, sub: f.detail || f.fix || "", at: f.found_at, f }))],
    ["Suggested", suggested.map((t) => ({ key: "s:" + t.id, tag: ["Suggested", "plain"], title: "#" + t.id + " " + t.title, sub: t.why || "", project: t.project, t }))],
    ["Working", [...running.map((r) => ({ key: "run:" + r.task_id, tag: [r.backend, "work"], title: "#" + r.task_id + " " + r.title, sub: r.paused ? "Paused while Forge steps aside" : r.step ? r.step + (r.steps ? " · step " + r.steps : "") : "Starting…", at: r.started_at, project: tp[String(r.task_id)], r })),
      ...(s.paused || []).filter((t) => inProject(t.project)).map((t) => ({ key: "p:" + t.id, tag: ["Paused", "plain"], title: "#" + t.id + " " + t.title, sub: "Paused by you", at: t.updated_at, project: t.project, paused: t }))],
      queuedSummary(queuedHere, here)],
    ["Queued", queuedHere.slice(0, 8).map((t) => ({ key: "q:" + t.id, tag: ["Queued", "plain"], title: "#" + t.id + " " + t.title, sub: t.bump ? "starts next" : t.why || waitingReason(t) || "waiting for room", project: t.project, t }))],
    ["Done", doneShown ? earlierRows : [], null, earlierRows.length],
  ];
  const items = [{ key: "new" }, ...groups.flatMap((g) => g[1])];
  let at = items.findIndex((i) => i.key === inboxSel);
  if (at < 0) {
    // What you had picked is gone (answered, say): take the row that moved
    // into its place, or the first thing that needs you.
    const firstNeed = items.findIndex((i) => /^(a|w|m):/.test(i.key));
    at = inboxSel && inboxIdx < items.length ? inboxIdx : firstNeed > 0 ? firstNeed : 0;
    inboxSel = items[at].key;
  }
  inboxIdx = at;
  const sel = items[at];
  const pick = (key) => () => { inboxSel = key; render(); };
  const row = (it) => h("button", { type: "button", class: "ib-row" + (it.key === inboxSel ? " on" : ""), onclick: pick(it.key), "aria-current": it.key === inboxSel ? "true" : null },
    h("span", { class: "ib-r1" }, h("b", {}, it.title), it.at ? h("small", {}, ago(it.at)) : ""),
    h("span", { class: "ib-r2" }, h("span", { class: "ib-tag " + it.tag[1] }, it.tag[0]), !currentProject && it.project ? projectTag(it.project) : "", it.sub));
  const list = h("div", { class: "ib-list", role: "list" },
    h("button", { type: "button", class: "ib-new" + (inboxSel === "new" ? " on" : ""), onclick: pick("new") }, h("span", {}, "+ New"), h("span", { class: "muted small" }, "Task, epic or schedule")),
    groups.map(([name, rows, none, folded]) => folded !== undefined ? (folded ? h("div", { class: "ib-group" },
      h("button", { type: "button", class: "ib-head ib-fold", "aria-expanded": doneShown ? "true" : "false", title: doneShown ? "Fold away" : "Show work that ended in the last two weeks",
        onclick: () => { doneShown = !doneShown; writeStore("forge-inbox-done", doneShown ? "1" : ""); render(); } },
        h("span", {}, (doneShown ? "▾ " : "▸ ") + name), h("span", {}, folded)),
      rows.map(row)) : "") : rows.length || none ? h("div", { class: "ib-group" },
      h("div", { class: "ib-head" }, h("span", {}, name), name === "Forge noticed" && s.noticed.count > rows.length ? h("a", { href: "#/noticed" }, "all " + s.noticed.count) : h("span", {}, rows.length || "")),
      rows.length ? rows.map(row) : h("div", { class: "ib-none" }, none)) : ""));
  return h("div", {},
    h("div", { class: "row spread", style: "margin-bottom:10px" },
      here ? projectHeader(here, projects.currency) : h("h1", { style: "margin:0" }, "Inbox"),
      h("span", { class: "row small" },
        h("label", { class: "switch small", title: "Off holds new tasks: running ones carry on, nothing new starts until you turn it back on" },
          h("input", { type: "checkbox", role: "switch", checked: !s.on_hold || null, onchange: (e) => act(() => api("POST", "/api/hold", { on_hold: !e.target.checked }), e.target.checked ? "New tasks start again" : "New tasks are on hold")() }),
          h("span", {}, s.on_hold ? "New tasks: held" : "New tasks: on")),
        s.bench && s.bench.judged ? h("a", { href: "#/models", title: "Last bench round: your fixed set of test tasks, run while you were away" },
          "Bench " + s.bench.passed + "/" + s.bench.judged + (s.bench.before ? benchArrow(s.bench.passed / s.bench.judged, s.bench.before[0] / Math.max(1, s.bench.before[1])) : "")) : "",
        h("a", { href: "#/report" }, "Morning report"))),
    homeBanners(s),
    h("div", { class: "inbox" }, list, h("div", { class: "ib-pane", id: "inbox-pane" }, await inboxPane(sel, { projects, here, queuedHere }))),
    h("div", { class: "ib-keys muted small" }, "Keys: ", h("kbd", {}, "J"), " ", h("kbd", {}, "K"), " move · ", h("kbd", {}, "A"), " allow · ", h("kbd", {}, "D"), " refuse · ", h("kbd", {}, "R"), " reply · ", h("kbd", {}, "E"), " file away · ", h("kbd", {}, "O"), " open · ", h("kbd", {}, "N"), " quick capture · ", h("kbd", {}, "Ctrl K"), " jump"));
}

// One Background line: the bench round or model trial running at night,
// what a waiting trial waits for, and a quick way to stop or skip it.
function backgroundLine(b) {
  if (!b) return null;
  const r = b.round;
  const what = r ? (r.label === "scout" ? "Trying " + (r.model || "a new model") + " on the bench"
    : r.label === "check-up" ? "Bench check-up of " + r.model + ", promoted"
    : r.label === "second-look" ? "Second bench round of " + r.model + ", to settle a close call"
    : "Bench round" + (r.model ? " on " + r.model : "")) + ": " + r.done + " of " + r.total + " done."
    : b.downloading ? "Downloading " + b.downloading.model + " for its trial" + (b.downloading.progress != null ? " (" + b.downloading.progress + "%)" : "") + "."
    : b.trials_waiting && b.trials_waiting.length ? "Waiting to try " + b.trials_waiting.join(" and ") + ". " + (b.waiting_for || "")
    : b.skip_until ? "Bench and model trials skipped tonight."
    : null;
  if (!what) return null;
  return h("div", { class: "banner aside row spread" },
    h("span", {}, h("b", {}, "Background: "), what),
    h("div", { class: "row" },
      r && h("button", { class: "small", title: "Stop this round now; what has finished is kept", onclick: act(() => api("POST", "/api/bench/stop", { batch: r.batch }), "Bench round stopped") }, "Stop"),
      b.skip_until ? h("button", { class: "small", onclick: act(() => api("POST", "/api/bench/skip", { on: false }), "Tonight's bench is back on") }, "Don't skip")
        : h("button", { class: "small", title: "No bench round or model trial for the next 20 hours", onclick: act(() => api("POST", "/api/bench/skip", { on: true }), "Skipping tonight's bench") }, "Skip tonight"),
      b.mode === "on" && h("button", { class: "small", title: "Nothing runs the bench by itself any more (no nightly round, trials or check-ups); you can still run it yourself in Models › Bench",
        onclick: act(() => api("POST", "/api/bench", { mode: "manual" }), "The bench now runs only when you press Run. Switch it back On in Models › Bench") }, "Only when I press Run"),
      h("a", { href: "#/models" }, "Bench")));
}

function homeBanners(s) {
  return [
    backgroundLine(s.background),
    s.on_hold && h("div", { class: "banner aside row spread" },
      h("span", {}, "New tasks are on hold. Running tasks carry on; queued ones wait until you resume."),
      h("button", { class: "small primary", onclick: act(() => api("POST", "/api/hold", { on_hold: false }), "Resumed") }, "Resume")),
    s.quiet_hours && inQuietHours(s.quiet_hours) && h("div", { class: "banner aside row spread" },
      h("span", {}, "Quiet hours (" + quietWords(s.quiet_hours) + "): nothing new starts until they end."),
      h("a", { href: "#/schedules" }, "Change")),
    s.stepping_aside && h("div", { class: "banner aside row spread" },
      h("span", {}, "Forge is stepping aside" + (s.stepping_aside_since ? " (since " + ago(s.stepping_aside_since) + ")" : "") + ": " + s.stepping_aside + ". Nothing new starts, and running tasks pause, until it is over."),
      h("a", { href: "#/system" }, "This PC")),
    s.problems_unseen > 0 && h("div", { class: "banner problems row spread" },
      h("span", {}, s.problems_unseen === 1 ? "1 new problem was logged." : s.problems_unseen + " new problems were logged."),
      h("a", { href: "#/problems" }, "Problems")),
    s.update_available && !updateWatch && h("div", { class: "banner row spread" },
      h("span", {}, s.update_when_quiet ? "Forge " + s.update_available.version + " installs when the running tasks finish. Nothing new starts until then."
        : "Forge " + s.update_available.version + " is out."),
      h("div", { class: "row" },
        h("a", { href: s.update_available.page, target: "_blank", rel: "noopener" }, "What's new"),
        s.update_when_quiet ? h("a", { href: "#/updates" }, "Change")
          : working(s) ? h("button", { class: "small primary", title: "Nothing new starts; Forge updates as soon as no task is working",
            onclick: act(() => api("POST", "/api/update/install", { when_quiet: true }), "Forge updates when the running tasks finish") }, "Update when tasks finish")
            : h("button", { class: "small primary", onclick: act(() => startUpdate(false)) }, "Update now"))),
  ];
}

// Mark results read, so they leave To read.
const readSent = new Set();
function markRead(ids) {
  const fresh = ids.filter((id) => (status.to_read || []).some((t) => t.id === id) && !readSent.has(id + "@" + status.to_read.find((t) => t.id === id).updated_at));
  if (!fresh.length) return Promise.resolve();
  for (const id of fresh) readSent.add(id + "@" + status.to_read.find((t) => t.id === id).updated_at);
  return api("POST", "/api/inbox/read", { ids: fresh });
}
function keyed(el, key) { if (el) el.dataset.key = key; return el; }

// What the reading pane shows for the row you picked.
async function inboxPane(it, ctx) {
  const open = (id) => keyed(h("a", { href: "#/tasks/" + id, class: "button" }, "Open task"), "o");
  if (it.key === "new") return newTaskCard(ctx);
  if (it.a) {
    const card = approvalCard(it.a);
    keyed(card.querySelector("button.primary"), "a");
    keyed(card.querySelector("button.danger"), "d");
    keyed(card.querySelector('a[href^="#/tasks/"]'), "o");
    return card;
  }
  if (it.key.startsWith("w:")) {
    const splitOpts = it.t.proposal ? { roles: await roleOptions(), models: await modelOptions() } : null;
    const card = homeWaiting(it.t, splitOpts);
    return h("div", {}, card, it.t.web_offer && allowWebBanner(it.t), h("div", { class: "row" }, open(it.t.id)));
  }
  if (it.f) return noticedCard(it.f);
  if (it.scoutModel) return scoutDecideCard(it.scoutModel);
  if (it.budget) return budgetDecideCard(it.budget);
  if (it.lineupCard) return lineupDecideCard(it.lineupCard, (await api("GET", "/api/lineup")).skills);
  if (it.key.startsWith("s:")) return suggestedCards([it.t])[0];
  if (it.r) {
    const r = it.r;
    return h("div", { class: "card" },
      h("div", { class: "row spread" }, h("h3", {}, "#" + r.task_id + " " + r.title), h("span", { class: "muted small" }, r.model + " on " + r.backend + " · " + ago(r.started_at))),
      r.step && !r.paused ? h("div", { class: "small" }, "Now: " + r.step + (r.steps ? " · step " + r.steps : "")) : null,
      r.paused ? h("div", { class: "muted small" }, "Paused while Forge steps aside.") :
      r.live ? h("div", { class: "live live-reply" }, liveReply(r.live)) : h("div", { class: "muted small" }, "Starting..."),
      contextGauge(r.context),
      h("div", { class: "row", style: "margin-top:8px" }, open(r.task_id),
        h("button", { title: "Stop for now and keep what it has done", onclick: act(() => api("POST", `/api/tasks/${r.task_id}/pause`), "Paused") }, "Pause"),
        h("button", { class: "danger", onclick: act(() => api("POST", `/api/tasks/${r.task_id}/stop`), "Cancelled") }, "Cancel")));
  }
  if (it.epicReview) {
    const e = it.epicReview;
    return h("div", { class: "card" },
      h("h3", {}, "Epic #" + e.id + " " + e.goal),
      h("p", {}, "Its plan is ready and nothing runs until you say so. " + planWaitWords(e) + "."),
      h("p", { class: "muted small" }, "On the epic's page you can answer the questions (or go with the assumptions it made), change any step, then Approve."),
      h("div", { class: "row" },
        keyed(h("a", { class: "button primary", href: "#/epics/" + e.id }, e.questions ? "Answer and approve" : "Review and approve"), "o"),
        e.planner_task && h("a", { class: "button", href: "#/tasks/" + e.planner_task }, "See how it planned")));
  }
  if (it.paused) {
    const t = it.paused;
    return h("div", { class: "card" },
      h("h3", {}, "#" + t.id + " " + t.title),
      h("div", { class: "muted small" }, "Paused by you " + ago(t.updated_at) + ". It carries on from where it stopped."),
      h("div", { class: "row", style: "margin-top:10px" }, resumeButtons(t.id), open(t.id)));
  }
  if (it.key.startsWith("q:")) {
    const t = it.t;
    return h("div", { class: "card" },
      h("h3", {}, "#" + t.id + " " + t.title),
      h("div", { class: "muted small" }, t.bump ? "Starts next." : (t.why || waitingReason(t) || "Waiting for room") + "."),
      h("div", { class: "row", style: "margin-top:10px" }, open(t.id),
        !t.bump && h("button", { onclick: act(() => api("POST", `/api/tasks/${t.id}/bump`, { on: true }), "It starts next") }, "Do this next")));
  }
  // A result to read: the end of its conversation, with a reply box.
  const t = it.t;
  let d = inboxTask.get(t.id);
  if (!d || d.at !== t.updated_at) {
    d = { at: t.updated_at, data: await api("GET", "/api/tasks/" + t.id) };
    inboxTask.set(t.id, d);
  }
  const conv = (d.data.conversation || []).slice(-3);
  return h("div", { class: "card" },
    h("div", { class: "row spread" }, h("h3", {}, "#" + t.id + " " + t.title), pill(t.status)),
    h("div", { class: "muted small", style: "margin-bottom:8px" }, [t.project, "finished " + ago(t.updated_at)].join(" · ")),
    t.epic && h("div", { class: "small", style: "margin-bottom:8px" }, "A step of ", h("a", { href: "#/epics/" + t.epic.id }, "epic #" + t.epic.id + (t.epic.goal ? " " + t.epic.goal : ""))),
    chatView(d.data.task, conv, true),
    d.data.web_offer && allowWebBanner(t),
    it.done ? h("div", { class: "row", style: "margin-top:10px" }, open(t.id), t.epic && h("a", { class: "button", href: "#/epics/" + t.epic.id }, "Open epic")) : h("div", { class: "row", style: "margin-top:10px" },
      keyed(h("button", { onclick: act(() => markRead([t.id]), "Filed away") }, "File away"), "e"),
      h("button", { title: "Finished with it: it stops waiting for you and won't try again. Reply on its page to carry on.", onclick: act(() => api("POST", `/api/tasks/${t.id}/close`), "Closed") }, "Close"),
      open(t.id)));
}

// The ask box, with what else used to sit on Home.
// The ask box at the top of the Inbox: one box, for a task, an epic or a
// schedule. A task's options fold under one plain line.
let askMode = readStore("forge-ask-mode") || "task";
let askOptionsOpen = false;
async function newTaskCard(ctx) {
  const s = status;
  const { projects, here } = ctx;
  const setMode = (m) => () => { askMode = m; writeStore("forge-ask-mode", m); render(); };
  const modes = h("div", { class: "seg ask-modes", role: "tablist", "aria-label": "What to start" },
    [["quick", "Quick", "A quick question, answered now: no tools, no queue"], ["task", "Task", "One thing, done now or later"], ["epic", "Epic", "A big goal, planned into steps"], ["schedule", "Schedule", "Work that repeats or waits for something"]].map(([m, name, say]) =>
      h("button", { type: "button", role: "tab", "aria-selected": askMode === m ? "true" : "false", class: askMode === m ? "on" : "", title: say, onclick: setMode(m) }, name)));
  let tries = null;
  try { tries = await api("GET", "/api/try"); } catch (e) { if (e instanceof NeedToken) throw e; }
  const body = askMode === "quick" ? await askQuick() : askMode === "epic" ? await askEpic() : askMode === "schedule" ? h("div", { class: "ask-sched" }, newScheduleForm(true)) : await askTask(here);
  return h("div", {},
    h("div", { class: "card ask-card" }, modes, body),
    !currentProject && projectCards(projects),
    tries && tries.enabled && !currentProject && tryCard(tries.examples),
    here && projectExtras(here),
    here && here.root && await savedCommandsCard(here.name, false),
    (s.missed_schedules || []).length ? h("div", {},
      h("h2", {}, "Caught up"),
      s.missed_schedules.map((m) => h("div", { class: "card small" },
        `Schedule "${m.schedule}" missed ${m.missed} time(s) while the PC was off; ran once as task #${m.caught_up_as_task}.`))) : "");
}

// Try Forge, folded away once you have asked for a few things yourself.
function tryCard(examples) {
  const used = (status.to_read || []).length + (status.waiting || []).length + (status.running || []).length > 2;
  if (!used) return tryForge(examples);
  return h("details", { class: "card try-folded" }, h("summary", { class: "small muted" }, "Try Forge: ready-made examples"), tryForge(examples));
}

async function askTask(here) {
  const prompt = h("textarea", { "data-keep": "new-prompt", spellcheck: "true", placeholder: "What do you want done? e.g. Compare SQLite and DuckDB for a small app. Start with @coder, @researcher or another role to pick who does it." });
  const role = select(here ? [["", "Project default" + (here.defaults.role ? " (" + here.defaults.role + ")" : "")], ...(await roleOptions()).slice(1)] : await roleOptions(), "", { "data-keep": "new-role" });
  const python = select(await pythonOptions(), "", { "data-keep": "new-python", title: "Where this task's Python runs" });
  const model = select(await modelOptions(), "", { "data-keep": "new-model", title: "Which model does it. Forge picks the best one for this kind of work unless you choose." });
  const when = select(WHEN_OPTIONS, "", { "data-keep": "new-when", title: "When it starts. For a repeating task, use Schedule above." });
  // One model, Two minds (two answers merged once) or a research pair
  // (a drafter and a reviewer going back and forth).
  const minds = select([["", "One model"], ["minds", "Two minds"], ["pair", "Research pair"]], "", { "data-keep": "new-minds",
    title: "Two minds: two models answer separately, then a merge keeps the best of both. Research pair: one model drafts, another reviews with a % complete, and they go back and forth until both rate it complete enough. Both take longer." });
  // A research pair's own bar: the % both must reach, and the most reviews.
  const pairAt = select([["", "Agree at: as Settings"], ...PAIR_AGREE_AT.map((p) => [String(p), "Agree at " + p + "%"])], "", { "data-keep": "new-pair-at", style: "width:auto",
    title: "The % complete both the drafter and the reviewer must give before the final answer is written. Higher: more rounds and a stricter bar." });
  const pairRounds = select([["", "Most rounds: as Settings"], ...[1, 2, 3, 4, 5, 6, 8, 10].map((r) => [String(r), "At most " + r + (r === 1 ? " round" : " rounds")])], "", { "data-keep": "new-pair-rounds", style: "width:auto",
    title: "The most reviews before Forge writes the final answer from what there is." });
  const pairBox = h("div", { class: "row", style: "gap:8px" }, pairAt, pairRounds);
  const showPair = () => { pairBox.style.display = minds.value === "pair" ? "" : "none"; };
  minds.addEventListener("change", showPair);
  showPair();
  const docPacks = await readyDocs();
  const docsPick = docPacks.length ? select([["", "Docs: as set up"], ...docPacks.map((p) => [p.slug, "Docs: + " + p.name])], "", { "data-keep": "new-docs", title: "Reference docs it can search, on top of the ones its project and role use (see Docs)" }) : null;
  keyed(prompt, "r");
  const webNote = webHint(prompt, role);
  // The options in one line of plain words; click to change them.
  const summary = h("span", {});
  const say = () => {
    const pickText = (sel) => sel.options[sel.selectedIndex] ? sel.options[sel.selectedIndex].textContent : "";
    const parts = [
      role.value ? "as " + role.value : "Forge picks who",
      model.value ? "with " + model.value : "and the best model",
      when.value ? pickText(when).toLowerCase() : "starts now",
      python.value ? "Python: " + pickText(python) : "",
      docsPick && docsPick.value ? pickText(docsPick) : "",
      minds.value === "minds" ? "two minds" : minds.value === "pair" ? "research pair" + (pairAt.value ? " at " + pairAt.value + "%" : "") + (pairRounds.value ? ", at most " + pairRounds.value + " rounds" : "") : "",
    ].filter(Boolean);
    summary.textContent = parts.join(" · ");
  };
  for (const el of [role, model, when, python, docsPick, minds, pairAt, pairRounds]) if (el) el.addEventListener("change", say);
  say();
  const options = h("details", { class: "ask-options", open: askOptionsOpen || null, ontoggle: (e) => { askOptionsOpen = e.currentTarget.open; } },
    h("summary", { class: "small" }, h("span", { class: "muted" }, "Options: "), summary),
    h("div", { class: "row", style: "margin-top:8px" },
      h("div", { class: "grow", style: "min-width:200px" }, role),
      h("div", {}, model), h("div", {}, python), docsPick && h("div", {}, docsPick), h("div", {}, when),
      h("div", {}, minds), pairBox),
    askChips(prompt, role, python));
  return h("div", {},
    prompt,
    webNote,
    h("div", { class: "row spread ask-foot" }, options,
      h("span", { class: "row", style: "gap:8px" }, micButton(prompt), h("button", { class: "primary", onclick: act(async () => {
        const text = prompt.value.trim();
        if (!text) throw new Error("Say what you want done first.");
        const firstLine = text.split("\n")[0].slice(0, 80);
        const t = await api("POST", "/api/tasks", {
          project: currentProject || "inbox", title: firstLine, spec: text, role: role.value || null, queue: true,
          model: model.value || null, at: when.value || null, ...pythonChoice(python.value),
          docs: docsPick && docsPick.value ? [docsPick.value] : [],
          minds: minds.value === "minds", pair: minds.value === "pair",
          pair_threshold: minds.value === "pair" && pairAt.value ? Number(pairAt.value) : null,
          pair_rounds: minds.value === "pair" && pairRounds.value ? Number(pairRounds.value) : null,
        });
        prompt.value = "";
        minds.value = "";
        location.hash = "#/tasks/" + t.id;
        return t;
      }, (t) => (t.away ? "Starts when you're away from the PC" : t.not_before ? "Starts " + localTime(t.not_before) : "Started") + (t.web_why ? "; it may read the web because " + t.web_why : "")) }, "Start"))));
}

// Quick chat: a question answered now by a model, with no tools, no
// queue and no task. The conversation stays in this window until you
// start a new one; "Make it a task" carries it over when work is needed.
const quick = { turns: JSON.parse(sessionStorage.getItem("forge-quick") || "[]"), busy: false, model: "" };
function keepQuick() { sessionStorage.setItem("forge-quick", JSON.stringify(quick.turns.slice(-40))); }
async function askQuick() {
  const box = h("textarea", { "data-keep": "quick-prompt", rows: 2, spellcheck: "true", placeholder: "A quick question, e.g. What does HTTP 409 mean? Answered straight away; nothing runs." });
  const model = select(await modelOptions("Forge picks (a model already loaded if there is one)"), quick.model, { title: "Which model answers" });
  model.addEventListener("change", () => { quick.model = model.value; });
  keyed(box, "r");
  const send = act(async () => {
    const text = box.value.trim();
    if (!text) throw new Error("Ask something first.");
    if (quick.busy) throw new Error("Still answering the last one.");
    quick.turns.push({ role: "user", content: text });
    box.value = "";
    quick.busy = true; keepQuick(); render();
    try {
      const r = await api("POST", "/api/quick", { messages: quick.turns.map(({ role, content }) => ({ role, content })), model: quick.model || null });
      quick.turns.push({ role: "assistant", content: r.answer, model: r.model, ms: r.ms });
      return r;
    } catch (e) {
      quick.turns.push({ role: "error", content: e.message || String(e) });
      throw e;
    } finally { quick.busy = false; keepQuick(); render(); }
  }, (r) => "Answered by " + r.model);
  box.addEventListener("keydown", (e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); send(e); } });
  const asTask = act(async () => {
    const said = quick.turns.filter((t) => t.role !== "error").map((t) => (t.role === "user" ? "Me: " : "Quick answer: ") + t.content).join("\n\n");
    const first = (quick.turns.find((t) => t.role === "user") || {}).content || "From quick chat";
    const t = await api("POST", "/api/tasks", { project: currentProject || "inbox", title: first.split("\n")[0].slice(0, 80), spec: "From a quick chat; carry on from here with the tools you need.\n\n" + said, queue: true });
    quick.turns = []; keepQuick();
    location.hash = "#/tasks/" + t.id;
    return t;
  }, "Started as a task");
  const chat = h("div", { class: "chat quick-chat" }, quick.turns.map((t) => t.role === "user"
    ? h("div", { class: "event msg you" }, h("div", { class: "bubble" }, t.content))
    : t.role === "error" ? h("div", { class: "event msg error" }, h("div", { class: "who" }, "Couldn't answer"), h("div", { class: "bubble" }, t.content))
    : h("div", { class: "event msg model" }, h("div", { class: "who" }, (t.model || "Forge") + (t.ms ? " · " + secs(t.ms) : "")), h("div", { class: "bubble" }, markdown(t.content)), readAloud(t.content))),
    quick.busy && h("div", { class: "event msg model working" }, h("div", { class: "bubble muted" }, "Thinking…")));
  return h("div", {},
    quick.turns.length > 0 && chat,
    box,
    h("div", { class: "row spread ask-foot" },
      h("div", { class: "row small", style: "gap:10px" }, model,
        quick.turns.length > 0 && h("button", { class: "link small", onclick: () => { quick.turns = []; keepQuick(); render(); } }, "New chat"),
        quick.turns.some((t) => t.role === "assistant") && h("button", { class: "link small", title: "Start a task with this conversation, so a model can use tools to do the work", onclick: asTask }, "Make it a task")),
      h("span", { class: "row", style: "gap:8px" }, micButton(box),
        h("button", { class: "primary", disabled: quick.busy || null, onclick: send }, quick.busy ? "Answering…" : "Ask"))));
}

// An epic from the Inbox: the goal, notes, where it works, and whether you
// see the plan before it starts.
async function askEpic() {
  const goal = h("textarea", { "data-keep": "epic-goal", spellcheck: "true", placeholder: "A big goal, e.g. A recipe app with search and a shopping list" });
  const notes = h("textarea", { "data-keep": "epic-notes", rows: 2, spellcheck: "true", placeholder: "Notes (optional): constraints, what done looks like" });
  const review = h("input", { type: "checkbox", checked: "checked" });
  const where = await spaceChooser("own");
  return h("div", {},
    h("p", { class: "muted small", style: "margin:0 0 6px" }, "Forge plans it as requirements and small steps, then runs them. You can add to or change it later from its page."),
    goal, h("div", { style: "margin-top:6px" }, notes),
    h("details", { class: "ask-options" }, h("summary", { class: "small" }, h("span", { class: "muted" }, "Where it works: "), "its own folder and container (change)"), where.el),
    h("div", { class: "row spread ask-foot" },
      h("label", { class: "row small", style: "gap:6px;margin:0" }, review, "Let me review the plan first"),
      h("button", { class: "primary", onclick: act(async () => {
        if (!goal.value.trim()) throw new Error("Say what the goal is first.");
        const r = await api("POST", "/api/epics", Object.assign({ goal: goal.value, spec: notes.value, project: currentProject || "inbox", review: review.checked }, where.value()));
        goal.value = ""; notes.value = "";
        location.hash = "#/epics/" + r.epic.id;
        return r;
      }, "Planning") }, "Start planning")));
}

// Inbox keys, unless you are typing somewhere.
document.addEventListener("keydown", (e) => {
  if (view.name !== "home" || e.ctrlKey || e.metaKey || e.altKey || document.getElementById("jump-box")) return;
  const t = e.target;
  if (t && (t.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(t.tagName))) return;
  const k = e.key.toLowerCase();
  const rows = [...document.querySelectorAll(".ib-new, .ib-row")];
  const now = rows.findIndex((r) => r.classList.contains("on"));
  if (k === "j" || k === "k") {
    const next = rows[Math.max(0, Math.min(rows.length - 1, now + (k === "j" ? 1 : -1)))];
    if (next) { e.preventDefault(); next.click(); next.scrollIntoView({ block: "nearest" }); }
    return;
  }
  const target = document.querySelector(`#inbox-pane [data-key="${k}"]`) ||
    (k === "r" ? document.querySelector("#inbox-pane textarea, #inbox-pane input[type=text]") : null);
  if (!target) return;
  e.preventDefault();
  if (k === "r") target.focus(); else target.click();
});

// Chips above the ask box that start the ask for a tool, in plain words.
const ASK_CHIPS = [
  { name: "Remember", text: "Remember that ", role: "", hint: "Saved to memory for later tasks. See it on the Memory page." },
  { name: "Schedule", text: "Every weekday at 7am, ", role: "", hint: "Say when and what. You confirm the schedule before it is added; see the Schedules page." },
  { name: "Python", text: "Use Python to ", role: "", python: "", hint: "Runs in a locked-down container with no internet." },
  { name: "Search web", text: "Search the web and ", role: "researcher", hint: "Searches and reads pages, then answers with links." },
];
// Under the ask box: an ask with a link, a repository or "look up" gets
// the research permissions (read the web) unless you picked a role.
// Mirrors permissions::web_reason.
function webReason(text) {
  const t = text.toLowerCase();
  if (/https?:\/\/|www\./.test(t)) return "it has a link";
  if (/(github\.com|gitlab\.com|codeberg\.org|bitbucket\.org)\//.test(t)) return "it names a repository";
  if (/search the web|search online|search for|look up|look online|google|latest news|latest version|latest release|on the web|on the internet|find online|research /.test(t)) return "it asks to look something up";
  return null;
}
function webHint(prompt, role) {
  const el = h("div", { class: "muted small web-hint", style: "margin-top:4px" });
  const show = () => {
    const why = !role.value && !/^\s*@/.test(prompt.value) && webReason(prompt.value);
    el.replaceChildren(why ? h("span", {}, "🌐 It may read the web, because " + why + ". Pick a role to change that.") : "");
  };
  prompt.addEventListener("input", show);
  role.addEventListener("change", show);
  show();
  return el;
}

// "Allow web and run again", for a task that can't reach the web but needs it.
function allowWebBanner(t) {
  return h("div", { class: "banner attention row spread", style: "margin-top:14px" },
    h("span", {}, h("strong", {}, "It needs the web. "), "This task's permissions don't include the web. Allow it to search, open pages and download public repositories, then it runs again from where it stopped."),
    h("button", { class: "small primary", onclick: act(() => api("POST", `/api/tasks/${t.id}/allow-web`), "Allowed; running again") }, "Allow web and run again"));
}

function askChips(prompt, role, python) {
  const hint = h("span", { class: "small muted" });
  return h("div", { class: "row chips", style: "flex-wrap:wrap;gap:6px;margin-bottom:8px" },
    ASK_CHIPS.map((c) => h("button", { class: "small chip", title: c.hint, onclick: () => {
      const rest = prompt.value.trim();
      const known = ASK_CHIPS.find((o) => rest.startsWith(o.text.trim()));
      const body = known ? rest.slice(known.text.trim().length).trim() : rest;
      prompt.value = c.text + body;
      if ([...role.options].some((o) => o.value === c.role)) role.value = c.role;
      if (c.python !== undefined) python.value = c.python;
      hint.textContent = c.hint;
      prompt.focus();
      prompt.setSelectionRange(prompt.value.length, prompt.value.length);
    } }, c.name)),
    hint);
}

const WHEN_OPTIONS = [["", "Now"], ["away", "When I'm away"], ["in 1 hour", "In 1 hour"], ["tonight", "Tonight (9pm)"], ["tomorrow morning", "Tomorrow 7am"]];
function localTime(iso) {
  return new Date(iso).toLocaleString(undefined, { weekday: "short", hour: "2-digit", minute: "2-digit" });
}
function quietWords(spec) {
  const [a, b] = spec.split("-").map((x) => String(parseInt(x, 10)).padStart(2, "0") + ":00");
  return a + " to " + b;
}
function inQuietHours(spec) {
  const [a, b] = spec.split("-").map((x) => parseInt(x, 10));
  const hr = new Date().getHours();
  return a < b ? hr >= a && hr < b : hr >= a || hr < b;
}

// A model the scout tried, waiting for your Keep or Remove.
function scoutDecideCard(m) {
  const decide = (keep) => act(() => api("POST", "/api/scout/decide", { model: m.model, keep }), keep ? m.model + " kept" : m.model + " removed from the PC");
  const keepBtn = keyed(h("button", { class: m.keep ? "primary" : "" }, "Keep"), "a");
  keepBtn.onclick = decide(true);
  const removeBtn = keyed(h("button", { class: m.keep ? "danger" : "danger primary" }, "Remove"), "d");
  removeBtn.onclick = decide(false);
  // Keep it, and say where it goes in the line-up.
  const keepAs = (group, extra, done) => act(async () => {
    await api("POST", "/api/scout/decide", { model: m.model, keep: true });
    return api("POST", "/api/lineup/place", Object.assign({ model: m.model, group }, extra));
  }, done);
  const reserveBtn = h("button", { title: "Keep it on the PC, but Forge doesn't use it" }, "Reserve");
  reserveBtn.onclick = keepAs("reserve", {}, m.model + " kept in reserve");
  const yes = m.verdict && m.verdict.answer === "yes";
  const skill = select(Object.entries(SKILL_TEXT), yes && m.verdict.skill || "general", { "aria-label": "Kind of work", style: "width:auto" });
  const promoteBtn = h("button", { class: yes ? "primary" : "", title: "Keep it and have Forge pick it first for this kind of work" }, "Promote for");
  if (yes) keepBtn.classList.remove("primary");
  promoteBtn.onclick = (ev) => keepAs("in_use", { promoted_for: [skill.value] }, m.model + " promoted for " + (SKILL_TEXT[skill.value] || skill.value))(ev);
  return h("div", { class: "card" },
    h("div", { class: "row spread" }, h("h3", {}, m.model), m.gb ? h("span", { class: "muted small" }, m.gb + " GB on the disk") : ""),
    h("p", { class: "small muted" }, m.by_you ? "You asked Forge to try this model." : "The model scout picked it: " + m.why + "."),
    h("p", {}, h("b", {}, "Result: "), m.result),
    h("p", {}, m.verdict && answerPill(m.verdict.answer), " ", h("b", {}, "Forge suggests: "), m.advice),
    yes && m.verdict.replaces && h("p", { class: "small warn-text" }, "Promoting it for " + skillText(m.verdict.skill) + " replaces " + m.verdict.replaces + "."),
    h("p", { class: "muted small" }, "Keep leaves it in your model list for tasks to use. Promote also has Forge pick it first for one kind of work. Reserve keeps it on the PC but unused. Remove deletes it from the PC. Nothing happens until you choose."),
    h("div", { class: "row", style: "flex-wrap:wrap" }, keepBtn, h("span", { class: "row", style: "gap:4px" }, skill, promoteBtn), reserveBtn, removeBtn, h("a", { href: "#/models", class: "button" }, "See the bench")));
}
