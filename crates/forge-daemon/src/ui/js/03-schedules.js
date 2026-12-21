// ---------- Schedules ----------

const SCHED_KINDS = [
  { kind: "once", glyph: "1", name: "Once", say: "Run one time, later.", eg: "“tonight at 23:30”" },
  { kind: "timetable", glyph: "◷", name: "On a timetable", say: "Again and again at set times.", eg: "“weekdays at 7am”" },
  { kind: "retry", glyph: "↻", name: "Keep trying until it works", say: "Retries, waiting longer each time.", eg: "“download that model”" },
  { kind: "watch", glyph: "◎", name: "Check until something is true", say: "A cheap check on a timer, then the real work once.", eg: "“when Ollama 0.7 is out…”" },
  { kind: "rounds", glyph: "⇄", name: "Rounds until good enough", say: "Work, check, improve, repeat.", eg: "“fix it until tests pass”" },
];
const SCHED_FILTERS = [
  ["all", "All", () => true],
  ["needs-you", "Needs you", (s) => s.status.key === "needs-you"],
  ["looping", "Looping", (s) => ["retry", "watch", "rounds"].includes(s.kind) && !s.state.finished],
  ["timetable", "On a timetable", (s) => s.kind === "timetable"],
  ["paused", "Paused", (s) => !s.enabled && s.status.key !== "needs-you"],
  ["finished", "Finished", (s) => !!s.state.finished],
];
const OUTCOME_CLASS = { done: "ok", not_yet: "warn", failed: "bad", stuck: "bad", skipped: "none", running: "info" };
let schedForm = false;
let schedKind = "timetable";
let schedFilter = "all";

function schedGlyph(kind) {
  return h("span", { class: "sched-icon k-" + kind, "aria-hidden": "true" }, (SCHED_KINDS.find((k) => k.kind === kind) || SCHED_KINDS[1]).glyph);
}
function schedDots(recent) {
  return h("span", { class: "sched-dots", title: "Last runs, oldest first" },
    recent.length ? recent.map((r) => h("span", { class: "dot " + (OUTCOME_CLASS[r.outcome] || "none"), title: (r.stage || "run") + " " + r.n + ": " + r.outcome.replace("_", " ") + (r.note ? " · " + r.note : "") })) : h("span", { class: "muted small" }, "no runs yet"));
}
const schedPath = (name, more) => `/api/schedules/${encodeURIComponent(name)}${more || ""}`;

function schedActions(sc) {
  const key = sc.status.key;
  const open = (sc.recent || []).slice().reverse().find((r) => r.outcome === "running");
  const btns = [];
  if (key === "needs-you") {
    btns.push(h("a", { class: "button small primary", href: "#/schedules/" + encodeURIComponent(sc.name) }, "See why"));
    btns.push(h("button", { class: "small", onclick: act(() => api("POST", schedPath(sc.name, "/enabled"), { on: true }), "Resumed with fresh limits") }, "Resume"));
  } else if (open && open.task) {
    btns.push(h("a", { class: "button small", href: "#/tasks/" + open.task }, "Open task #" + open.task));
  } else if (!sc.enabled) {
    btns.push(h("button", { class: "small", onclick: act(() => api("POST", schedPath(sc.name, "/enabled"), { on: true }), "Resumed") }, "Resume"));
  } else {
    btns.push(h("button", { class: "small", title: "Start its next run now. A timetable keeps its regular time.", onclick: act(() => api("POST", schedPath(sc.name, "/run"), {}), (r) => "Started task #" + r.task) },
      sc.kind === "watch" ? "Check now" : sc.state.finished ? "Run again" : "Run now"));
  }
  if (["timetable", "watch"].includes(sc.kind) && sc.enabled && !sc.state.finished) {
    btns.push(sc.state.skip_next
      ? h("button", { class: "small", onclick: act(() => api("POST", schedPath(sc.name, "/skip"), { skip: false }), "It will run as usual") }, "Don't skip")
      : h("button", { class: "small", onclick: act(() => api("POST", schedPath(sc.name, "/skip"), { skip: true }), "Its next run will be skipped") }, "Skip next"));
  }
  const until = h("input", { placeholder: "tomorrow at 7am", style: "width:11em" });
  btns.push(h("details", { class: "more-menu" },
    h("summary", { class: "button small", "aria-label": "More actions" }, "···"),
    h("div", { class: "menu" },
      h("a", { href: "#/schedules/" + encodeURIComponent(sc.name) }, "History and details"),
      (importantCache.data && importantCache.data.schedules.includes(sc.name))
        ? h("button", { title: "Its results go back to the normal To read", onclick: setImportantName("schedule", sc.name, false) }, "★ Results are important: undo")
        : h("button", { title: "Each result stays at the top of To read until you read it, and your phone gets a ping", onclick: setImportantName("schedule", sc.name, true) }, "☆ Make its results important"),
      sc.enabled && h("button", { onclick: act(() => api("POST", schedPath(sc.name, "/enabled"), { on: false }), "Paused") }, "Pause until I resume"),
      sc.enabled && h("button", { onclick: act(() => api("POST", schedPath(sc.name, "/enabled"), { on: false, until: "tomorrow at " + new Date().toTimeString().slice(0, 5) }), (r) => "Paused until " + r.until) }, "Pause for a day"),
      sc.enabled && h("div", { class: "row" }, until, h("button", { class: "small", onclick: act(() => api("POST", schedPath(sc.name, "/enabled"), { on: false, until: until.value }), (r) => "Paused until " + r.until) }, "Pause until")),
      h("button", { class: "danger", onclick: act(() => api("DELETE", schedPath(sc.name)), "Deleted") }, "Delete"))));
  return h("div", { class: "row sched-actions" }, btns);
}

// Report or Task: a Report badge opens its issues; a schedule Forge
// thinks reads like news gets a "report?" badge that opens the switch.
function showAsBadge(sc) {
  const c = sc.show_as;
  if (!c) return "";
  if (c.report) return h("a", { class: "pill show-report", href: "#/reports/" + encodeURIComponent(sc.name), title: c.why + " Open its issues." }, "Report");
  if (c.suggest) return h("a", { class: "pill show-maybe", href: "#/schedules/" + encodeURIComponent(sc.name), title: "Shown as a task. " + c.suggest + " Open it to switch to Report." }, "Task · report?");
  return "";
}

// The Web switch: whether the schedule's runs may search and read the web.
function webSwitch(name, w, after) {
  const set = (on, msg) => act(async () => {
    await api("POST", schedPath(name, "/web"), { on });
    if (after) after();
  }, msg);
  return h("div", { class: "show-as" },
    h("div", { class: "seg", role: "group", "aria-label": "Web for this schedule" },
      h("button", { type: "button", class: w.on ? "on" : "", "aria-pressed": w.on ? "true" : "false",
        title: "Runs may search and read web pages (research permissions)", onclick: w.on ? null : set(true, "Its runs can use the web now") }, "On"),
      h("button", { type: "button", class: w.on ? "" : "on", "aria-pressed": w.on ? "false" : "true",
        title: "Runs answer without the web (chat permissions)", onclick: w.on ? set(false, "Its runs no longer use the web") : null }, "Off")),
    h("span", { class: "small muted" }, (w.on ? "Runs can search and read the web" : "Runs have no web") + " · " + w.why + "."));
}

// Where the schedule's runs work and whether they may run commands, with
// the folder kept on it to change.
function worksCard(name, w, after) {
  const id = "sched-folder-" + name;
  const save = (folder, msg) => act(async () => {
    await api("POST", schedPath(name, "/folder"), { folder });
    if (after) after();
  }, msg);
  const cmd = { allow: "Runs can run commands without asking", ask: "Runs can run commands; each new kind asks you first (Always allow keeps it)", off: "Runs can't run commands" }[w.commands] || "";
  return h("div", {},
    h("div", {}, w.folder ? h("span", {}, "Works in ", h("code", {}, w.folder), " · " + w.from + ".") : h("span", {}, "Works in " + w.from + ".")),
    w.folder && w.there === false ? h("div", { class: "small warn-text" }, "That folder isn't there now, so runs get a folder of their own.") : null,
    h("div", { class: "small muted", style: "margin-top:4px" }, cmd + " · permissions: " + w.profile + (w.role ? " (role " + w.role + ")" : "") + "."),
    h("div", { class: "row", style: "margin-top:8px;gap:6px" },
      h("input", { id, "data-keep": id, type: "text", placeholder: "A folder on this PC, e.g. D:\\Work\\reports", value: w.own || "", style: "flex:1" }),
      h("button", { class: "small", onclick: (ev) => save(document.getElementById(id).value, "Its runs work there from the next one")(ev) }, "Use this folder"),
      w.own ? h("button", { class: "small", onclick: save("", "Its runs use the project's folder again") }, "Clear") : null));
}

function schedRow(sc) {
  return h("div", { class: "card sched-row" + (sc.status.key === "needs-you" ? " attention" : "") + (sc.enabled || sc.status.key === "needs-you" ? "" : " off") },
    schedGlyph(sc.kind),
    h("div", { class: "grow sched-main" },
      h("div", { class: "row" },
        h("a", { class: "sched-title", href: "#/schedules/" + encodeURIComponent(sc.name) }, sc.template.title),
        h("span", { class: "pill sched-" + sc.status.key }, sc.status.label),
        showAsBadge(sc),
        sc.web && sc.web.on && h("span", { class: "pill", title: "Its runs can search and read the web. Change it on the schedule's page." }, "🌐 Web")),
      h("div", { class: "small" }, h("strong", {}, sc.kind_label), " · ", sc.summary),
      h("div", { class: "small muted" }, sc.now_line),
      sc.probe_line && h("div", { class: "tiny muted" }, "👁 " + sc.probe_line),
      sc.quiet_note && h("div", { class: "small warn-text" }, sc.quiet_note)),
    h("div", { class: "sched-next" },
      h("div", { class: "muted tiny" }, "NEXT"),
      h("div", {}, sc.state.skip_next ? "Skipping next" : sc.next_local || (sc.state.finished ? "Finished" : sc.enabled ? (sc.status.key === "running" ? "After this run" : "–") : "Paused")),
      schedDots(sc.recent || [])),
    schedActions(sc));
}

// The day on one picture: a lane for each place work runs, plus you. The
// last 12 hours show each run as a bar; the next 12 show what schedules
// will start, with quiet hours shaded and a line at now. Under it, what
// the runs cost hour by hour.
let dayObserver = null;
function dayTimeline(day, up) {
  const from = new Date(day.from).getTime(), until = new Date(day.until).getTime(), now = new Date(day.now).getTime();
  const cur = day.currency || status.currency || "";
  const mine = (p) => !p || inProject(p);
  const laneNames = day.lanes.map((l) => l.name);
  const runs = day.runs.filter((r) => mine(r.project));
  for (const r of runs) if (r.backend && !laneNames.includes(r.backend)) laneNames.push(r.backend);
  if (runs.some((r) => !r.backend)) laneNames.push("Elsewhere");
  const coming = up.items.filter((it) => new Date(it.at).getTime() <= until);
  const tp = status.task_projects || {};
  const approvals = (status.pending_approvals || []).filter((a) => inProject(tp[String(a.task_id)]));
  const asking = new Set(approvals.map((a) => a.task_id));
  const yours = [
    ...approvals.map((a) => ({ at: a.created_at, label: "#" + a.task_id + " wants your OK", key: "a:" + a.id })),
    ...(status.waiting || []).filter((t) => inProject(t.project) && !asking.has(t.id)).map((t) => ({ at: t.updated_at, label: "#" + t.id + " " + t.title, key: "w:" + t.id })),
  ];
  const lanes = [["Scheduled", "plan"], ...laneNames.map((n) => [n, "place"]), ["You", "you"]];
  const box = h("div", { class: "day-fig", role: "img", "aria-label": runs.length + " runs in the last 12 hours, " + coming.length + " starts in the next 12, " + yours.length + " waiting on you" });
  const draw = () => {
    const W = Math.max(box.clientWidth, 480), L = 96, R = 14, T = 26, LH = 42, H = T + lanes.length * LH + 6;
    const x = (t) => L + ((t - from) / (until - from)) * (W - L - R);
    const kids = [];
    // Quiet hours, shaded.
    if (up.quiet_hours) {
      const [a, b] = up.quiet_hours;
      for (let d = -1; d <= 1; d++) {
        const s0 = new Date(from); s0.setHours(a, 0, 0, 0); s0.setDate(s0.getDate() + d);
        const e0 = new Date(s0); e0.setHours(b, 0, 0, 0); if (b <= a) e0.setDate(e0.getDate() + 1);
        const l = Math.max(x(s0.getTime()), L), r = Math.min(x(e0.getTime()), W - R);
        if (r > l) kids.push(svgEl("rect", { x: l, y: T - 6, width: r - l, height: H - T + 6, class: "d-quiet" }, svgEl("title", {}, "Quiet hours: nothing new starts")));
      }
    }
    // Hour lines and times.
    const first = new Date(from); first.setMinutes(0, 0, 0); first.setHours(first.getHours() + 1);
    for (let t = first.getTime(); t < until; t += 3600000) {
      const d = new Date(t);
      if (d.getHours() % 3) continue;
      kids.push(svgEl("line", { x1: x(t), x2: x(t), y1: T - 6, y2: H, class: "d-grid" }),
        svgEl("text", { x: x(t), y: T - 12, class: "d-tick", "text-anchor": "middle" }, d.getHours() === 0 ? "midnight" : d.getHours() === 12 ? "noon" : d.toTimeString().slice(0, 5)));
    }
    lanes.forEach(([name, kind], i) => {
      const y = T + i * LH;
      if (i) kids.push(svgEl("line", { x1: 0, x2: W - R, y1: y, y2: y, class: "d-lane" }));
      kids.push(svgEl("text", { x: 0, y: y + LH / 2 + 4, class: "d-name" + (kind === "you" ? " you" : "") }, name.length > 13 ? name.slice(0, 12) + "…" : name));
    });
    const bar = (lane, t0, t1, cls, label, tip, href, onclick) => {
      const y = T + lane * LH + 19, x0 = Math.max(L, x(t0)), w = Math.max(4, Math.min(W - R, x(t1)) - x0);
      const g = svgEl("g", { class: "d-item" + (href || onclick ? " go" : ""), tabindex: href || onclick ? "0" : null, role: href || onclick ? "link" : null },
        svgEl("title", {}, tip), svgEl("rect", { x: x0, y, width: w, height: 16, rx: 4, class: cls }));
      if (label) g.append(svgEl("text", { x: x0, y: y - 4, class: "d-label" }, label));
      const go = onclick || (() => (location.hash = href));
      if (href || onclick) { g.addEventListener("click", go); g.addEventListener("keydown", (e) => { if (e.key === "Enter") go(); }); }
      kids.push(g);
    };
    // Labels only where they fit; every bar keeps its tooltip.
    const lastEnd = {};
    const fits = (lane, x0, text) => { const end = x0 + text.length * 6.2; if (x0 < (lastEnd[lane] || 0) + 6) return false; lastEnd[lane] = end; return true; };
    for (const r of runs.sort((a, b) => a.started_at.localeCompare(b.started_at))) {
      const lane = 1 + laneNames.indexOf(r.backend || "Elsewhere");
      const t0 = new Date(r.started_at).getTime(), t1 = r.finished_at ? new Date(r.finished_at).getTime() : now;
      const live = !r.finished_at;
      const text = "#" + r.task_id + " " + r.title;
      const label = fits(lane, Math.max(L, x(t0)), text.slice(0, 28)) ? text.slice(0, 28) : "";
      bar(lane, t0, t1, live ? "d-run live" : r.status === "failed" ? "d-run failed" : "d-run",
        label, text + " · " + r.model + " · " + localTime(r.started_at) + (r.finished_at ? "–" + localTime(r.finished_at) : ", still running") + (r.cost !== null && r.cost !== undefined ? " · " + money(r.cost, cur) : ""),
        "#/tasks/" + r.task_id);
    }
    for (const it of coming) {
      const t0 = new Date(it.at).getTime();
      const label = fits(0, x(t0), it.title.slice(0, 24)) ? it.title.slice(0, 24) : "";
      bar(0, t0, t0 + (it.minutes || 10) * 60000, "d-plan" + (it.skipped ? " skipped" : ""), label,
        it.at_local + " · " + it.title + (it.quiet ? " (in quiet hours: waits until they end)" : "") + (it.skipped ? " (skipped)" : ""),
        it.name ? "#/schedules/" + encodeURIComponent(it.name) : "#/tasks/" + it.task);
    }
    const youY = T + (lanes.length - 1) * LH + LH / 2 + 2;
    for (const w of yours) {
      const t = Math.max(from, new Date(w.at).getTime());
      const g = svgEl("g", { class: "d-item go", tabindex: "0", role: "link" }, svgEl("title", {}, w.label + " · open it in the Inbox"),
        svgEl("circle", { cx: x(t), cy: youY, r: 8, class: "d-you" }), svgEl("circle", { cx: x(t), cy: youY, r: 3, class: "d-you-dot" }));
      const go = () => { inboxSel = w.key; location.hash = "#/inbox"; };
      g.addEventListener("click", go); g.addEventListener("keydown", (e) => { if (e.key === "Enter") go(); });
      kids.push(g);
    }
    if (yours.length) kids.push(svgEl("text", { x: x(now) + 8, y: youY + 4, class: "d-label strong" }, yours.length + " waiting on you"));
    kids.push(svgEl("line", { x1: x(now), x2: x(now), y1: T - 8, y2: H, class: "d-now" }), svgEl("text", { x: x(now) + 4, y: T - 12, class: "d-now-t" }, "now"));
    refill(box, svgEl("svg", { width: W, height: H, viewBox: `0 0 ${W} ${H}` }, kids));
  };
  if (dayObserver) dayObserver.disconnect();
  dayObserver = new ResizeObserver(() => draw());
  dayObserver.observe(box);
  const peak = Math.max(...day.hours, 0);
  const costRow = h("div", { class: "day-cost" },
    h("div", { class: "day-cost-name" }, h("b", {}, "Cost"), h("span", { class: "muted small" }, day.total ? money(day.total, cur) : "nothing recorded")),
    h("div", { class: "day-cost-bars" }, day.hours.map((v, i) => {
      const at = new Date(from + i * 3600000);
      return h("div", { class: "day-cost-col", title: at.toTimeString().slice(0, 5) + ": " + money(v, cur) },
        h("div", { style: "height:" + (peak ? Math.max(v ? 4 : 0, (100 * v) / peak) : 0) + "%" }));
    }), h("div", { class: "day-cost-later muted small" }, "next 12 hours")));
  return h("div", { class: "card day" },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "Last 12 hours and the next 12"),
      h("span", { class: "small muted row", style: "gap:10px" }, h("span", {}, h("i", { class: "d-key run" }), " ran"), h("span", {}, h("i", { class: "d-key live" }), " running"),
        h("span", {}, h("i", { class: "d-key plan" }), " will start"), up.quiet_hours ? h("span", {}, h("i", { class: "d-key quiet" }), " quiet hours") : "")),
    box, costRow,
    !runs.length && !coming.length ? h("div", { class: "small muted" }, "Nothing ran in the last 12 hours and nothing is due in the next 12.") : null);
}

function weekView(up) {
  const start = new Date(up.from); start.setHours(0, 0, 0, 0);
  const days = [...Array(7)].map((_, i) => { const d = new Date(start); d.setDate(d.getDate() + i); return d; });
  const H = 24;
  const quiet = up.quiet_hours;
  const qband = [];
  if (quiet) {
    const [a, b] = quiet;
    if (a < b) qband.push([a, b]); else { qband.push([0, b]); qband.push([a, 24]); }
  }
  // Blocks that overlap on a day sit side by side.
  const cols = days.map((d) => {
    const items = up.items.filter((it) => new Date(it.at).toDateString() === d.toDateString());
    const lanes = [];
    const blocks = items.map((it) => {
      const t = new Date(it.at);
      const top = t.getHours() + t.getMinutes() / 60;
      const len = Math.max(0.6, (it.minutes || 10) / 60);
      let lane = lanes.findIndex((end) => end <= top);
      if (lane < 0) { lane = lanes.length; lanes.push(0); }
      lanes[lane] = top + len;
      return { it, top, len, lane };
    });
    const n = Math.max(1, lanes.length);
    return h("div", { class: "week-col" },
      h("div", { class: "week-head" + (d.toDateString() === new Date().toDateString() ? " today" : "") }, d.toLocaleDateString(undefined, { weekday: "short", day: "numeric" })),
      h("div", { class: "week-body", style: `height:${H * 22}px` },
        qband.map(([a, b]) => h("div", { class: "week-quiet", style: `top:${a * 22}px;height:${(b - a) * 22}px` })),
        blocks.map((b) => h("a", { class: "week-block k-" + b.it.kind + (b.it.skipped ? " skipped" : ""),
          href: b.it.name ? "#/schedules/" + encodeURIComponent(b.it.name) : "#/tasks/" + b.it.task,
          style: `top:${b.top * 22}px;height:${Math.max(16, b.len * 22)}px;left:${(b.lane / n) * 100}%;width:${100 / n}%`,
          title: b.it.at_local + " · " + b.it.title + " · about " + b.it.minutes + " min" + (b.it.quiet ? " · in quiet hours" : "") },
          b.it.at_local.slice(-5) + " " + b.it.title))));
  });
  const hours = h("div", { class: "week-hours" }, h("div", { class: "week-head" }), h("div", { class: "week-body", style: `height:${H * 22}px` },
    [0, 4, 8, 12, 16, 20].map((hr) => h("span", { style: `top:${hr * 22}px` }, String(hr).padStart(2, "0") + ":00"))));
  // Starts that clash: two runs within 10 minutes of each other.
  const clashes = [];
  const sorted = up.items.slice().sort((a, b) => new Date(a.at) - new Date(b.at));
  for (let i = 1; i < sorted.length; i++) {
    if (new Date(sorted[i].at) - new Date(sorted[i - 1].at) < 10 * 60000 && sorted[i].name !== sorted[i - 1].name) clashes.push([sorted[i - 1], sorted[i]]);
  }
  return h("div", {},
    h("div", { class: "card week-wrap" }, h("div", { class: "week" }, hours, cols)),
    h("div", { class: "row small muted", style: "margin-top:6px" },
      SCHED_KINDS.map((k) => h("span", {}, h("span", { class: "week-key k-" + k.kind }), " " + k.name)),
      h("span", {}, h("span", { class: "week-key k-later" }), " Run later")),
    clashes.slice(0, 3).map(([a, b]) => h("div", { class: "card attention small" },
      h("strong", {}, a.at_local + " is busy: "), "“" + a.title + "” and “" + b.title + "” start within a few minutes of each other. Forge runs them one after the other.")));
}

// Forge's own check before each run: a web page, a command's output or a
// file, so the model only runs when it changed. Only for timetables and
// watches; only you set one, never a model.
function probeFields(existing, onInput) {
  const ex = existing || {};
  const kind = h("select", { "data-keep": "sched-probe-kind", "aria-label": "What Forge looks at" },
    [["url", "A web page"], ["command", "A command's output"], ["file", "A file or folder"]].map(([v, t]) => h("option", { value: v, selected: v === (ex.kind || "url") || null }, t)));
  const target = h("input", { "data-keep": "sched-probe-target", value: ex.target || "", placeholder: "https://github.com/ollama/ollama/releases", style: "width:24em" });
  const pattern = h("input", { "data-keep": "sched-probe-pattern", value: ex.pattern || "", placeholder: "optional, e.g. v\\d+\\.\\d+\\.\\d+", style: "width:14em" });
  const hint = h("span", { class: "tiny muted" });
  const say = () => {
    target.placeholder = { url: "https://github.com/ollama/ollama/releases", command: "git ls-remote --tags origin", file: "D:\\Reports\\latest.csv" }[kind.value];
    hint.textContent = { url: "Forge reads the page's text itself (no model).", command: "Runs in the project's folder on this PC, for a minute at most.", file: "A file's contents, or a folder's names, sizes and times." }[kind.value];
  };
  say();
  for (const el of [kind, target, pattern]) el.addEventListener("input", () => { say(); if (onInput) onInput(); });
  kind.addEventListener("change", () => { say(); if (onInput) onInput(); });
  const box = h("details", { class: "small probe-box", open: ex.target ? true : null },
    h("summary", {}, "Look first, run the model only on a change"),
    h("p", { class: "tiny muted" }, "Before each run Forge looks at this itself. When it looks the same as last time, the run is skipped and no model starts; when it changed, the run starts and is told what changed. Leave it empty to run the model every time."),
    h("div", { class: "sched-fields" },
      h("label", { class: "sched-field" }, h("span", {}, "Look at"), kind, hint),
      h("label", { class: "sched-field" }, h("span", {}, "Where"), target),
      h("label", { class: "sched-field" }, h("span", {}, "Only the parts matching"), pattern, h("span", { class: "tiny muted" }, "a pattern (regular expression), so a changed advert or clock on the page doesn't count"))));
  return { box, value: () => (target.value.trim() ? { kind: kind.value, target: target.value.trim(), pattern: pattern.value.trim() } : null) };
}

function newScheduleForm(inline) {
  const ask = h("textarea", { "data-keep": "sched-ask", placeholder: "What should Forge do? e.g. Fix the failing tests on the ui branch" });
  const f = (key, ph, w) => h("input", { "data-keep": "sched-" + key, placeholder: ph, style: w ? "width:" + w : null });
  const when = f("when", { once: "tonight at 23:30", timetable: "every weekday at 7am", retry: "now", watch: "every 6 hours", rounds: "now" }[schedKind]);
  const doneWhen = f("done", schedKind === "watch" ? "a release newer than 0.6.4 is listed on GitHub" : "cargo test passes");
  const then = f("then", "update Ollama and run the benchmark again");
  const check = f("check", "cargo test");
  const minScore = f("score", "8", "5em");
  const retries = f("retries", schedKind === "once" ? "2" : "1", "5em");
  const maxRuns = f("max", { retry: "5", rounds: "6" }[schedKind] || "no limit", "7em");
  const ends = f("ends", schedKind === "watch" ? "in 30 days" : "never", "9em");
  const maxHours = f("hours", "24", "5em");
  const noGain = f("nogain", "2", "5em");
  const preview = h("div", { class: "sched-preview" }, "Fill in what and when to see it in plain words.");
  const probe = ["timetable", "watch"].includes(schedKind) ? probeFields(null) : null;
  const body = () => {
    const b = { kind: schedKind, ask: ask.value, when: when.value, project: currentProject || "inbox", stop: {} };
    if (doneWhen.value) b.done_when = doneWhen.value;
    if (then.value) b.then = then.value;
    if (check.value) b.check = check.value;
    if (minScore.value) b.min_score = Number(minScore.value);
    if (retries.value) b.retries = Number(retries.value);
    if (/^\d+$/.test(maxRuns.value.trim())) b.stop.max_runs = Number(maxRuns.value);
    if (ends.value && ends.value.trim() !== "never") b.stop.ends = ends.value;
    if (/^\d+$/.test(maxHours.value.trim())) b.stop.max_hours = Number(maxHours.value);
    if (/^\d+$/.test(noGain.value.trim())) b.stop.no_gain = Number(noGain.value);
    if (probe && probe.value()) b.probe = probe.value();
    return b;
  };
  let timer = null;
  const update = () => {
    clearTimeout(timer);
    timer = setTimeout(async () => {
      try {
        const p = await api("POST", "/api/schedules/preview", body());
        refill(preview, h("div", { class: "tiny muted" }, "IN PLAIN WORDS"), h("div", {}, p.summary), p.next_local ? h("div", { class: "small muted" }, "First run " + p.next_local + ".") : null);
        preview.classList.remove("error");
      } catch (e) {
        refill(preview, e.message);
        preview.classList.add("error");
      }
    }, 300);
  };
  for (const el of [ask, when, doneWhen, then, check, minScore, retries, maxRuns, ends, maxHours, noGain]) el.addEventListener("input", update);
  requestAnimationFrame(update);
  const lab = (t, el, hint) => h("label", { class: "sched-field" }, h("span", {}, t), el, hint ? h("span", { class: "tiny muted" }, hint) : null);
  const fields = {
    once: [lab("When", when), lab("Tries again if it fails", retries, "times; waits 15 min, then 1 h")],
    timetable: [lab("When", when, "every weekday at 7am, daily at 18:30, every 6 hours, every 30 minutes"), lab("If a run fails, try again", retries, "times; 0 waits for the next time")],
    retry: [lab("Start", when, "now, in 1 hour, tonight"), lab("It worked when (optional)", doneWhen), lab("Give up after", maxRuns, "tries"), lab("or after", maxHours, "hours")],
    watch: [lab("Check how often", when), lab("True when", doneWhen), lab("Then do (optional)", then, "run once, when it is true"), lab("Stop watching", ends)],
    rounds: [lab("Start", when), lab("Good enough when", doneWhen), lab("Check command (optional)", check), lab("and review score at least", minScore),
      lab("Stop after", maxRuns, "rounds"), lab("or after", noGain, "rounds in a row with no gain")],
  }[schedKind];
  return h("div", { class: inline ? "sched-new inline" : "card sched-new" },
    !inline && h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "New schedule"), h("button", { class: "small", onclick: () => { schedForm = false; render(); } }, "Close")),
    h("label", {}, "What should Forge do?"), ask,
    h("div", { class: "kind-cards", role: "group", "aria-label": "How it runs" },
      SCHED_KINDS.map((k) => h("button", { class: "kind-card" + (k.kind === schedKind ? " on" : ""), "aria-pressed": k.kind === schedKind ? "true" : "false",
        onclick: () => { schedKind = k.kind; render(); } },
        h("span", { class: "kind-glyph", "aria-hidden": "true" }, k.glyph), h("strong", {}, k.name), h("span", { class: "small muted" }, k.say), h("span", { class: "tiny muted" }, k.eg)))),
    h("div", { class: "sched-fields" }, fields),
    probe && probe.box,
    schedKind !== "once" && h("details", { class: "small" }, h("summary", {}, "More limits"),
      h("div", { class: "sched-fields" }, ["timetable", "watch"].includes(schedKind) && lab("Run at most", maxRuns, "times"), schedKind !== "watch" && lab("End on", ends))),
    h("div", { class: "row spread", style: "margin-top:10px;align-items:flex-end" }, preview,
      h("button", { class: "primary", onclick: act(async () => {
        const r = await api("POST", "/api/schedules", body());
        for (const el of document.querySelectorAll("[data-keep^=sched-]")) el.value = "";
        schedForm = false;
        return r;
      }, (r) => "Added: " + r.summary) }, "Add schedule")));
}

// Ready-made schedules to see Forge at work: tick the ones you want, or add
// them all. They run on your local models, read-only or reading the web, and
// can all be removed in one go.
let ideasOpen = null;
const ideaPicks = new Set();
function ideasToTry(r) {
  const left = r.starters.filter((x) => !x.added);
  if (ideasOpen === null) ideasOpen = r.added === 0;
  const pickAll = left.length > 0 && left.every((x) => ideaPicks.has(x.name));
  return h("details", { class: "card ideas", open: ideasOpen || null, ontoggle: (e) => { ideasOpen = e.currentTarget.open; } },
    h("summary", {}, h("strong", {}, "Ideas to try"), " ",
      h("span", { class: "muted small" }, r.added ? r.added + " of " + (r.added + left.length) + " added" : left.length + " ready-made schedules, to see Forge working")),
    h("p", { class: "muted small" }, "Each runs on your local models with safe permissions: reading the web (🌐) or nothing but Forge's own tools. Their tasks show in the Inbox like any other. Change or pause one from its row above."),
    h("div", { class: "idea-list" }, r.starters.map((x) => h("label", { class: "idea" + (x.added ? " added" : "") },
      x.added ? h("span", { class: "pill done" }, "added")
        : h("input", { type: "checkbox", checked: ideaPicks.has(x.name) || null, onchange: (e) => { if (e.target.checked) ideaPicks.add(x.name); else ideaPicks.delete(x.name); render(); } }),
      h("span", { class: "idea-body" },
        h("b", {}, x.title), " ", h("span", { class: "muted small" }, x.when + (x.web ? " · 🌐" : "")),
        h("span", { class: "idea-ask small muted" }, x.ask))))),
    h("div", { class: "row", style: "margin-top:10px" },
      left.length > 0 && h("button", { class: "primary", onclick: act(async () => {
        const names = ideaPicks.size ? [...ideaPicks] : [];
        const res = await api("POST", "/api/schedules/starters", { names });
        ideaPicks.clear();
        return res;
      }, (res) => res.added.length === 1 ? "Added 1 schedule" : "Added " + res.added.length + " schedules") }, ideaPicks.size ? "Add " + ideaPicks.size + " picked" : "Add starter pack (" + left.length + ")"),
      left.length > 1 && !pickAll && ideaPicks.size > 0 && h("button", { class: "small", onclick: () => { left.forEach((x) => ideaPicks.add(x.name)); render(); } }, "Pick all"),
      r.added > 0 && h("button", { class: "small danger", title: "Removes every schedule added from here. Their past tasks stay.", onclick: act(() => api("POST", "/api/schedules/starters/remove"), (res) => "Removed " + res.removed.length) }, "Remove all starters")));
}

async function schedules(arg) {
  if (arg) return scheduleDetail(arg);
  await importantNames();
  const view = readStore("forge-sched-view") === "week" ? "week" : "day";
  const [all, up, day, ideas] = await Promise.all([api("GET", "/api/schedules"), api("GET", "/api/schedules/upcoming?days=" + (view === "week" ? 7 : 1)),
    view === "day" ? api("GET", "/api/schedules/day") : null, currentProject ? null : api("GET", "/api/schedules/starters").catch(() => null)]);
  const list = all.filter((sc) => inProject(sc.template.project));
  up.items = up.items.filter((it) => inProject(it.project));
  const filt = SCHED_FILTERS.find((f) => f[0] === schedFilter) || SCHED_FILTERS[0];
  const shown = list.filter(filt[2]);
  const order = { "needs-you": 0, running: 1, retrying: 2, failing: 3, watching: 4, waiting: 5, ok: 6, paused: 7, finished: 8 };
  shown.sort((a, b) => (order[a.status.key] - order[b.status.key]) || (a.next || "z").localeCompare(b.next || "z"));
  const quiet = h("input", { value: status.quiet_hours || "", placeholder: "18-23", style: "width:7em" });
  const setView = (v) => () => { writeStore("forge-sched-view", v); render(); };
  return h("div", {},
    h("div", { class: "row spread" },
      h("div", {}, h("h1", { style: "margin-bottom:2px" }, currentProject ? "Schedules in " + currentProject : "Schedules"),
        h("p", { class: "muted small", style: "margin:0" }, "Work Forge starts by itself: once, on a timetable, retrying until it works, checking until something is true, or in rounds until it's good enough. Times are this PC's local time.")),
      h("div", { class: "row" },
        h("span", { class: "seg", role: "group", "aria-label": "View" },
          h("button", { class: "small" + (view === "day" ? " on" : ""), onclick: setView("day") }, "Day"),
          h("button", { class: "small" + (view === "week" ? " on" : ""), onclick: setView("week") }, "Week")),
        h("button", { class: "primary", onclick: () => { schedForm = !schedForm; render(); } }, schedForm ? "Close" : "New schedule"))),
    schedForm && newScheduleForm(),
    view === "week" ? weekView(up) : dayTimeline(day, up),
    h("div", { class: "row", style: "margin:12px 0 8px" },
      SCHED_FILTERS.map(([key, label, test]) => {
        const n = list.filter(test).length;
        if (key !== "all" && !n) return null;
        return h("button", { class: "small chip-toggle" + (schedFilter === key ? " on" : ""), onclick: () => { schedFilter = key; render(); } }, label + " " + n);
      }),
      h("span", { class: "grow" }),
      h("span", { class: "small muted" }, "Last runs: ", h("span", { class: "dot ok" }), " worked ", h("span", { class: "dot warn" }), " not yet ", h("span", { class: "dot bad" }), " failed ", h("span", { class: "dot none" }), " skipped")),
    shown.length ? shown.map(schedRow) : empty(list.length ? "Nothing here with this filter." : "No schedules yet. Press New schedule, or ask: “every weekday at 7am, summarise …”."),
    ideas && ideasToTry(ideas),
    h("h2", {}, "Tools and runbooks on a timetable"),
    timetableCard(),
    h("h2", {}, "Started by events"),
    eventsCard(),
    h("h2", {}, "Quiet hours"),
    h("div", { class: "card" },
      h("p", { class: "small muted", style: "margin-top:0" }, "Nothing new starts during these hours; a running task finishes. Give two hours, such as 18-23, or 22-6 over midnight. Schedules that fall in them wait until the hours end, and say so on their row."),
      h("div", { class: "row" }, quiet,
        h("button", { onclick: act(() => api("POST", "/api/quiet-hours", { hours: quiet.value }), (r) => r.quiet_hours ? "Quiet hours set" : "Quiet hours off") }, "Save"),
        status.quiet_hours && h("button", { class: "small", onclick: act(() => api("POST", "/api/quiet-hours", { hours: "" }), "Quiet hours off") }, "Turn off"))));
}

// My tools, saved commands and runbooks that run by themselves. Loaded on
// its own so a slow list never holds the page.
function timetableCard() {
  const box = h("div", { class: "card" }, h("div", { class: "muted small" }, "Loading…"));
  api("GET", "/api/timetable").then((r) => {
    const list = r.entries.filter((e) => inProject(e.project));
    const words = { done: "worked", failed: "failed", started: "started a run", skipped: "skipped: the last run hadn't finished", running: "running now", waiting: "not run yet" };
    refill(box,
      h("p", { class: "small muted", style: "margin-top:0" }, "Commands and runbooks that run by themselves: set Runs by itself on a tool in Library › Tools or on a runbook in Library › Runbooks. They show in the Terminal panel and This PC › History; you get a notification when one fails."),
      list.length ? h("div", { class: "table-wrap" }, h("table", {},
        h("tr", {}, h("th", {}, "What"), h("th", {}, "When"), h("th", {}, "Next"), h("th", {}, "Last time")),
        list.map((e) => h("tr", {},
          h("td", {}, h("a", { href: e.kind === "runbook" ? "#/runbooks" : "#/tools" }, e.name),
            h("div", { class: "muted small" }, (e.kind === "runbook" ? "Runbook" : e.project ? "Saved in " + e.project : "My tools"))),
          h("td", { class: "small" }, e.when),
          h("td", { class: "small" }, e.next ? new Date(e.next).toLocaleString() : "–"),
          h("td", { class: "small" }, e.last && e.last.at && e.last.result !== "waiting" ? [h("span", { class: "dot " + (e.last.result === "failed" ? "bad" : e.last.result === "skipped" ? "none" : "ok") }), " " + (words[e.last.result] || e.last.result) + " " + ago(e.last.at), e.last.note ? h("div", { class: "muted" }, shortText(e.last.note, 120)) : ""] : "Not yet")))))
        : empty("Nothing yet."));
  }).catch((e) => refill(box, h("p", { class: "muted small" }, e.message)));
  return box;
}

// Event triggers: a webhook call, a forwarded email or a GitHub label
// starts a task. Loaded on its own so a slow list never holds the page.
let eventForm = null;
function eventsCard() {
  const box = h("div", { class: "card" }, h("div", { class: "muted small" }, "Loading triggers…"));
  Promise.all([api("GET", "/api/events"), loadProjects()]).then(([r, pr]) => {
    const list = r.triggers.filter((t) => inProject(t.project));
    const kindWords = { webhook: "Webhook", email: "Email", github_label: "GitHub label" };
    const hookUrl = (t) => location.origin + "/hook/" + t.id;
    const copy = (text) => async () => { try { await navigator.clipboard.writeText(text); toast("Copied"); } catch { toast("Your browser would not copy it", true); } };
    const row = (t) => h("div", { class: "row", style: "gap:8px;margin:6px 0;align-items:flex-start" },
      h("span", { class: "pill " + (t.enabled ? "done" : "paused") }, t.enabled ? "on" : "off"),
      h("div", { class: "grow" },
        h("div", {}, h("strong", {}, t.name), " ", h("span", { class: "muted small" }, kindWords[t.kind] + " → " + t.project + (t.kind === "github_label" ? " · " + t.repo + " label " + t.label : ""))),
        h("div", { class: "small" }, shortText(t.ask, 120)),
        h("div", { class: "muted small" }, (t.last || "Nothing yet") + " · " + t.this_hour + " of " + t.per_hour + " this hour"),
        t.kind !== "github_label" && h("details", { class: "small", "data-keep": "ev-" + t.id, "data-deep-open": "1" },
          h("summary", {}, "Address and key"),
          h("div", { class: "mono" }, hookUrl(t)),
          h("div", { class: "row", style: "gap:6px;margin-top:4px" },
            h("button", { class: "small", onclick: copy(hookUrl(t)) }, "Copy address"),
            h("button", { class: "small", onclick: copy(t.key) }, "Copy key"),
            h("button", { class: "small", onclick: copy(`curl -X POST ${hookUrl(t)} -H "X-Forge-Key: ${t.key}" -H "Content-Type: application/json" -d "{\\"title\\": \\"Build failed\\", \\"text\\": \\"...\\"}"`) }, "Copy example curl"),
            h("button", { class: "small", onclick: act(() => api("POST", "/api/events", { ...t, new_key: true }), "New key made: the old one no longer works") }, "New key")),
          h("p", { class: "muted", style: "margin:4px 0 0" }, t.kind === "email"
            ? "Point an email forwarding service (for example a mail-to-webhook rule) at this address, sending JSON with from, subject and text."
            : "POST any JSON or text here. A title, subject or summary field becomes the task's title."))),
      h("div", { class: "row", style: "gap:4px" },
        h("button", { class: "small", onclick: () => { eventForm = { ...t }; render(); } }, "Change"),
        h("button", { class: "small", onclick: act(() => api("POST", "/api/events", { ...t, enabled: !t.enabled }), t.enabled ? "Switched off" : "Switched on") }, t.enabled ? "Switch off" : "Switch on"),
        h("button", { class: "small", onclick: act(() => api("DELETE", "/api/events/" + encodeURIComponent(t.id)), "Trigger removed") }, "Remove")));
    const f = eventForm;
    let form = null;
    if (f) {
      const names = pr.projects.map((p) => p.name);
      const kind = h("select", {}, Object.entries(kindWords).map(([k, w]) => h("option", { value: k, selected: f.kind === k }, w)));
      const name = h("input", { value: f.name || "", placeholder: "Build broke" });
      const project = h("select", {}, names.map((n) => h("option", { value: n, selected: (f.project || currentProject) === n }, n)));
      const ask = h("textarea", { rows: 2, placeholder: "Find out why the build broke and fix it" });
      ask.value = f.ask || "";
      const repo = h("input", { value: f.repo || "", placeholder: "owner/name" });
      const label = h("input", { value: f.label || "", placeholder: "forge" });
      const perHour = h("input", { type: "number", min: "1", max: "60", value: String(f.per_hour || 6), style: "width:70px" });
      const cell = (label, input, grow) => h("div", { style: "flex:" + (grow || 1) + ";min-width:140px" }, field(label, input));
      const ghRow = h("div", { style: "margin-top:6px" }, h("div", { class: "row", style: "gap:12px" }, cell("Repository (owner/name)", repo, 2), cell("Label to watch", label)),
        !r.github_key && h("p", { class: "small muted", style: "margin:4px 0 0" }, "No GitHub key is set, so only public repositories can be watched (and GitHub allows fewer looks). Add a Bitwarden item called github, or FORGE_SECRET_GITHUB."),
        h("p", { class: "small muted", style: "margin:4px 0 0" }, "Issues and pull requests that already have the label when you save are left alone; ones labelled from now on each start a task."));
      const showGh = () => { ghRow.style.display = kind.value === "github_label" ? "" : "none"; };
      kind.addEventListener("change", showGh);
      showGh();
      form = h("div", { class: "card", style: "margin:10px 0" },
        h("div", { class: "row", style: "gap:12px" }, cell("When this happens", kind), cell("Call it", name, 2), cell("Start a task in", project)),
        h("div", { style: "margin-top:6px" }, field("What to do with each event", ask)),
        ghRow,
        h("div", { class: "row", style: "gap:8px;margin-top:8px" }, h("span", { class: "small" }, "At most"), perHour, h("span", { class: "small" }, "tasks an hour"),
          h("span", { class: "grow" }),
          h("button", { class: "small", onclick: () => { eventForm = null; render(); } }, "Cancel"),
          h("button", { class: "primary small", onclick: act(async () => {
            const out = await api("POST", "/api/events", { ...f, id: f.id || "", kind: kind.value, name: name.value, project: project.value, ask: ask.value,
              repo: repo.value, label: label.value, per_hour: Number(perHour.value) || 6, enabled: f.enabled !== false, profile: f.profile || "" });
            eventForm = null;
            return out;
          }, "Trigger saved") }, "Save")));
    }
    refill(box, h("div", {},
      h("div", { class: "row spread", style: "align-items:flex-start;gap:12px" },
        h("p", { class: "small muted", style: "margin:0;flex:1" }, "Tasks that start when something happens: a script or service calls Forge's web address, an email is forwarded to it, or a GitHub issue gets a label (checked every five minutes). The event's text goes into the task as outside text, so the task asks you before anything that reaches outside."),
        !f && h("button", { class: "small", onclick: () => { eventForm = { kind: "webhook", per_hour: 6, enabled: true }; render(); } }, "New trigger")),
      form,
      list.length ? list.map(row) : !f && h("div", { class: "muted small", style: "margin-top:6px" }, "No triggers yet."),
      list.some((t) => t.kind !== "github_label") && h("p", { class: "muted small" }, "The address works from this PC. To reach it from outside, share Forge through Tailscale (Settings › Devices); keep the key secret, as anyone with it can start the task.")));
  }).catch((e) => refill(box, h("div", { class: "muted small" }, "Couldn't load triggers: " + e.message)));
  return box;
}

async function scheduleDetail(name) {
  const sc = await api("GET", schedPath(name, "/runs"));
  const p = sc.plan, st = sc.state;
  const meter = (label, val, max) => h("div", { class: "meter" },
    h("div", { class: "row spread small" }, h("span", {}, label), h("span", { class: "muted" }, max ? val + " of " + max : String(val))),
    max ? h("div", { class: "bar light" }, h("div", { style: `width:${Math.min(100, (val / max) * 100)}%` })) : null);
  const meters = [];
  if (p.max_runs) meters.push(meter({ rounds: "Rounds", retry: "Tries", watch: "Checks" }[sc.kind] || "Runs", st.runs || 0, p.max_runs));
  else meters.push(meter("Runs so far", st.runs || 0));
  if (sc.kind === "rounds") meters.push(meter("Rounds in a row with no gain", st.no_gain || 0, p.no_gain || 2));
  if (sc.kind === "retry" && p.max_hours && st.started_at) meters.push(meter("Hours trying", Math.round((Date.now() - new Date(st.started_at)) / 36e5), p.max_hours));
  meters.push(meter("Failed in a row (pauses at " + (p.fail_streak || 3) + ")", st.fail_streak || 0, p.fail_streak || 3));
  if (p.ends) meters.push(h("div", { class: "small" }, "Stops on " + new Date(p.ends).toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short" })));
  const scored = sc.runs.filter((r) => r.score != null).reverse();
  const askEl = h("textarea", { "data-keep": "sched-edit-ask" }, sc.template.spec);
  const whenEl = h("input", { "data-keep": "sched-edit-when", value: sc.cron || "", placeholder: sc.kind === "timetable" || sc.kind === "watch" ? "every weekday at 7am" : "tonight at 23:30" });
  const probeEdit = ["timetable", "watch"].includes(sc.kind) ? probeFields(p.probe) : null;
  return h("div", {},
    h("a", { class: "small", href: "#/schedules" }, "← Schedules"),
    h("div", { class: "row spread" },
      h("div", {}, h("div", { class: "row" }, schedGlyph(sc.kind), h("h1", { style: "margin:0" }, sc.template.title), h("span", { class: "pill sched-" + sc.status.key }, sc.status.label)),
        h("div", { class: "muted small" }, sc.kind_label + " · project " + sc.template.project + (p.made_by_task ? " · suggested by task #" + p.made_by_task + (p.made_by_model ? " (" + p.made_by_model + ")" : "") : ""))),
      schedActions(sc)),
    h("div", { class: "card" }, h("div", {}, sc.summary), h("div", { class: "small muted", style: "margin-top:4px" }, sc.now_line), sc.quiet_note && h("div", { class: "small warn-text" }, sc.quiet_note),
      sc.probe_line && h("div", { class: "small", style: "margin-top:4px" }, "👁 " + sc.probe_line),
      p.why ? h("div", { class: "small", style: "margin-top:4px" }, "Why: " + p.why) : null),
    sc.show_as && h("div", { class: "card show-as-card" },
      h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "Show results as"),
        sc.show_as.report && h("a", { class: "small", href: "#/reports/" + encodeURIComponent(name) }, "Read its issues ›")),
      showAsSwitch(name, sc.show_as, () => render(true))),
    sc.works && h("div", { class: "card show-as-card" },
      h("h3", { style: "margin:0 0 6px" }, "Where it works"),
      worksCard(name, sc.works, () => render(true))),
    sc.web && h("div", { class: "card show-as-card" },
      h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "Can it use the web?"),
        h("a", { class: "small", href: "#/settings" }, "Search engine: Settings › Tools inside tasks ›")),
      webSwitch(name, sc.web, () => render(true))),
    h("div", { class: "grid tiles", style: "margin-top:12px" },
      h("div", { class: "card tile" }, h("h3", { style: "margin-top:0" }, "Stop rules"), meters),
      h("div", { class: "card tile" }, h("h3", { style: "margin-top:0" }, "Next"), h("div", { class: "big" }, sc.next_local || (st.finished ? "Finished" : sc.runs.length && sc.runs[0].outcome === "running" ? "After this run" : sc.enabled ? "–" : "Paused")),
        st.skip_next ? h("div", { class: "small" }, "Its next run will be skipped.") : null, schedDots(sc.recent || [])),
      scored.length ? h("div", { class: "card tile" }, h("h3", { style: "margin-top:0" }, "Review score by run"),
        h("div", { class: "run-scores" }, scored.slice(-12).map((r) => h("div", { class: "run-score", title: r.stage + " " + r.n + ": " + r.score.toFixed(1) },
          h("span", { class: "tiny" }, r.score.toFixed(1)), h("div", { style: `height:${r.score * 7}px`, class: p.min_score && r.score >= p.min_score ? "good" : "" }), h("span", { class: "tiny muted" }, String(r.n))))),
        p.min_score ? h("div", { class: "tiny muted" }, "Good enough at " + p.min_score) : null) : null),
    h("h2", {}, "History"),
    sc.runs.length ? h("div", { class: "card sched-history" }, sc.runs.map((r) => h("div", { class: "hist-row" },
      h("span", { class: "dot " + (OUTCOME_CLASS[r.outcome] || "none") }),
      h("strong", {}, r.stage + " " + r.n),
      h("span", { class: "grow" }, r.outcome_words + (r.note && r.note !== "finished" ? ": " + r.note : "")),
      r.score != null && h("span", { class: "pill" }, "score " + r.score.toFixed(1)),
      r.model && h("span", { class: "small muted" }, r.model),
      h("span", { class: "small muted" }, r.started_local + (r.minutes != null ? " · " + r.minutes + " min" : "")),
      r.task && h("a", { class: "small", href: "#/tasks/" + r.task }, "task #" + r.task))))
      : empty("No runs yet."),
    h("details", { style: "margin-top:12px" }, h("summary", {}, "What its next run will be told"),
      sc.next_brief ? h("pre", { class: "brief" }, sc.next_brief) : h("p", { class: "small muted" }, "Only what it asks: a plain run of a timetable or a one-off gets no extra note.")),
    h("details", {}, h("summary", {}, "Edit"),
      h("div", { class: "card form" },
        field("What it asks", askEl),
        field(sc.kind === "timetable" || sc.kind === "watch" ? "When (plain words or a cron time)" : "Start", whenEl),
        probeEdit && probeEdit.box,
        h("button", { class: "primary", onclick: act(() => api("POST", schedPath(name, "/edit"), Object.assign({}, p, { probe: probeEdit ? probeEdit.value() : null, ask: askEl.value, when: whenEl.value, stop: { max_runs: p.max_runs, max_hours: p.max_hours, no_gain: p.no_gain, fail_streak: p.fail_streak, ends: p.ends ? new Date(p.ends).toISOString().slice(0, 10) : undefined } })), "Saved") }, "Save"))),
    h("details", {}, h("summary", {}, "Raw settings (for coders)"),
      h("pre", { class: "brief" }, JSON.stringify({ name: sc.name, cron: sc.cron, plan: p, state: st }, null, 2))));
}
