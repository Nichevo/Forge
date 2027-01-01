// ---------- This PC › Live use: every program, the drives, and Start-up ----------

// Every program grouped by app, with its last ten minutes, its usual range
// and what stands out; End; a past moment's busiest programs; a card per
// drive; and what starts with Windows. The small native window that does
// the same when the PC struggles is tray/quick.rs. The service's side is
// task_manager_api.rs over forge-core's programs/, drives_now and startup.

// [column, heading, its value, that value in words]
const TM_COLS = [
  ["cpu", "CPU", (a) => a.cpu_percent, (v) => v.toFixed(v < 10 ? 1 : 0) + "%"],
  ["ram_mb", "RAM", (a) => a.ram_mb, (v) => mb(v)],
  ["disk_kb_s", "Disk", (a) => a.disk_kb_s, (v) => (v < 1 ? "0" : rate(v))],
  ["gpu", "GPU", (a) => a.gpu_percent, (v) => v.toFixed(0) + "%"],
  ["vram", "VRAM", (a) => a.vram_mb, (v) => mb(v)],
  ["net", "Network today", (a) => a.net_today, (v) => bytesText(v)],
];
const TM_FIRST = 25;
let tmSort = readStore("forge-tm-sort") || "busy";
let tmUp = false;
let tmAll = false;
let tmSearch = "";
let tmOpen = null;
let tmEnding = null;
let tmOrder = [];
let tmMoment = null;

function bytesText(b) {
  if (b === null || b === undefined) return "–";
  const m = b / 1048576;
  return m >= 1024 ? (m / 1024).toFixed(1) + " GB" : m >= 1 ? Math.round(m) + " MB" : b > 0 ? "under 1 MB" : "0";
}

function appTitle(a) { return a.title || a.name; }

// The programs to show: those matching the search, in the chosen order.
// `held` is the order to keep (the pointer is over the list, and a row that
// moved away under it would be the wrong one to press End on).
function programsShown(apps, search, sort, up, held) {
  const q = search.trim().toLowerCase();
  let list = apps.filter((a) => !q || [a.name, a.title || "", a.started_by || ""].some((t) => t.toLowerCase().includes(q)));
  if (held && held.length) {
    const at = new Map(held.map((k, i) => [k, i]));
    return list.map((a, i) => [a, at.has(a.key) ? at.get(a.key) : held.length + i]).sort((x, y) => x[1] - y[1]).map((x) => x[0]);
  }
  const col = TM_COLS.find((c) => c[0] === sort);
  if (sort === "name") list = [...list].sort((a, b) => appTitle(a).localeCompare(appTitle(b)));
  else if (col) list = [...list].sort((a, b) => (col[2](b) || 0) - (col[2](a) || 0));
  return up ? [...list].reverse() : list;
}

// "Usually 0.2 to 4%", for the columns with a range.
function usualText(a, col) {
  const u = a.usual;
  if (!u || u.high[col[0]] === undefined || (!u.high[col[0]] && !col[2](a))) return "";
  const lo = col[3](u.low[col[0]]), hi = col[3](u.high[col[0]]);
  return lo === hi ? "usually " + hi : "usually " + lo + " to " + hi;
}

// A small line of the last ten minutes, its usual range shaded behind.
function spark(values, opts) {
  opts = opts || {};
  const w = opts.w || 110, hgt = opts.h || 26;
  const vals = (values || []).filter((v) => v !== null && v !== undefined);
  const top = Math.max(opts.max || 0, ...vals, opts.usual ? opts.usual.high : 0, opts.least || 1e-6) * 1.05;
  const y = (v) => (hgt - 1.5 - (hgt - 3) * (v / top)).toFixed(1);
  const n = Math.max(2, opts.points || (values || []).length);
  const from = n - (values || []).length;
  let d = "", pen = false;
  (values || []).forEach((v, i) => {
    if (v === null || v === undefined) { pen = false; return; }
    d += (pen ? "L" : "M") + ((w * (from + i)) / (n - 1)).toFixed(1) + " " + y(v);
    pen = true;
  });
  const band = opts.usual ? [Number(y(opts.usual.high)), Number(y(opts.usual.low))] : null;
  return svgEl("svg", { viewBox: "0 0 " + w + " " + hgt, class: "spark", width: w, height: hgt, preserveAspectRatio: "none", role: "img", "aria-label": opts.label || "Last 10 minutes" },
    band && svgEl("rect", { x: 0, y: band[0], width: w, height: Math.max(1, band[1] - band[0]), class: "spark-usual" }),
    d && svgEl("path", { d, class: "spark-line", stroke: opts.color || COLORS.a }));
}

function tmMarks(marks) {
  return (marks || []).map((m) => h("span", { class: "pill tm-" + m.kind, title: m.words }, m.short));
}

function endResult(r) {
  tmEnding = r.asked && !r.gone ? Object.assign({}, tmEnding, { said: r.words, force: true }) : null;
  return r.words;
}

// What pressing End asks before anything closes.
function endBox(a, kids) {
  const e = tmEnding;
  const go = (extra) => act(() => api("POST", "/api/pc/programs/end", Object.assign({ app: a.key, process: e.process || null }, extra)), endResult);
  const what = e.process ? "process " + e.process[0] + " of " + appTitle(a) : appTitle(a);
  return h("div", { class: "tm-end" },
    h("b", {}, e.said || "End " + what + "?"),
    h("div", { class: "muted small" }, e.said ? "It may be asking whether to save. Look for its window before you force it: what isn't saved is lost."
      : "Its windows are asked to close first, so you can save your work. A program without a window is stopped at once."),
    h("div", { class: "row", style: "margin-top:6px" },
      e.force ? h("button", { class: "small danger", onclick: go({ force: true, tree: !!e.tree }) }, "Force it to end")
        : h("button", { class: "small danger", onclick: go({}) }, "End it"),
      !e.force && kids !== false ? h("button", { class: "small", title: "Also ends the programs it started", onclick: () => { e.tree = true; go({ tree: true })(); } }, "End it and everything it started") : "",
      !e.force ? h("button", { class: "small", title: "Stops it at once without asking. What isn't saved is lost.", onclick: () => { e.force = true; e.said = "Force " + what + " to end?"; render(); } }, "Force…") : "",
      h("button", { class: "small", onclick: () => { tmEnding = null; render(); } }, "Cancel")));
}

// One program opened up: what started it, its processes, its day.
function programDetail(a, d, aside) {
  if (!d) return h("div", { class: "muted small" }, "Looking…");
  const u = d.usual;
  const hour = (k, fmt, label, max) => {
    const values = d.hours.map((x) => (x ? x.max[k] : null));
    const seen = values.filter((v) => v !== null);
    if (!seen.length) return null;
    return h("div", { class: "tm-day" }, h("div", { class: "muted small" }, label + ", last 24 hours"),
      spark(values, { w: 220, h: 44, max, points: 24, usual: d.usual_known ? { low: u.low[k], high: u.high[k] } : null, label: label + " by the hour" }),
      h("div", { class: "small" }, "Highest " + fmt(Math.max(...seen)) + (d.usual_known ? " · usually up to " + fmt(u.high[k]) : "")));
  };
  const pct = (v) => v.toFixed(v < 10 ? 1 : 0) + "%";
  const listed = (aside.list || []).concat(aside.from_config || []).some((n) => n.toLowerCase() === a.name.toLowerCase());
  const never = (aside.never || []).some((n) => n.toLowerCase() === a.name.toLowerCase());
  const net = d.net_today || d.net_month;
  return h("div", { class: "tm-detail" },
    h("div", {}, h("b", {}, "Started by: "), a.started_by || "not known"),
    (a.marks || []).map((m) => h("div", { class: "tm-why tm-" + m.kind }, m.words)),
    h("div", { class: "tm-days" }, hour("cpu", pct, "CPU", 5), hour("ram_mb", mb, "RAM", 100), a.gpu_percent !== null && hour("gpu", pct, "GPU", 5), hour("disk_kb_s", rate, "Disk", 1024)),
    !d.usual_known ? h("div", { class: "muted small" }, "Its usual range shows once Forge has seen it for 20 hours on 4 different days" + (u && u.hours ? " (so far " + plural(u.hours, "hour") + " on " + plural(u.days, "day") + ")." : ".")) : null,
    net ? h("div", { class: "small" }, h("b", {}, "Network: "), "today ↓ " + bytesText(d.net_today ? d.net_today.down : 0) + " ↑ " + bytesText(d.net_today ? d.net_today.up : 0)
      + " · last 30 days ↓ " + bytesText(d.net_month ? d.net_month.down : 0) + " ↑ " + bytesText(d.net_month ? d.net_month.up : 0)) : null,
    h("div", { class: "table-wrap" }, h("table", { class: "small" },
      h("tr", {}, h("th", {}, "Process"), h("th", { class: "num" }, "CPU"), h("th", { class: "num" }, "RAM"), h("th", { class: "num" }, "Disk"), h("th", {}, "Started"), h("th", {}, "")),
      d.processes.map((p) => h("tr", {},
        h("td", { title: p.path }, p.name + " ", h("span", { class: "muted" }, String(p.pid)),
          p.parents.length ? h("div", { class: "muted" }, "from " + p.parents.map((x) => x.name + " " + x.pid).join(" ← ")) : ""),
        h("td", { class: "num" }, pct(p.cpu_percent)), h("td", { class: "num" }, mb(p.ram_mb)), h("td", { class: "num" }, TM_COLS[2][3](p.disk_kb_s)),
        h("td", {}, ago(p.started_at)),
        h("td", {}, a.keep || d.processes.length < 2 ? "" : h("button", { class: "small", onclick: () => { tmEnding = { key: a.key, process: [p.pid, p.started] }; render(); } }, "End")))))),
    d.more_processes ? h("div", { class: "muted small" }, "and " + plural(d.more_processes, "quieter process").replace("processs", "processes") + " more") : null,
    a.owner === "other" ? h("div", { class: "row small" },
      h("span", { class: "muted" }, "When it runs, Forge's own work:"),
      listed ? h("span", { class: "pill active" }, "always steps aside") : never ? h("span", { class: "pill" }, "never steps aside")
        : [h("button", { class: "small", onclick: act(() => api("POST", "/api/step-aside", { list: (aside.list || []).concat([a.name]) }), "Forge steps aside for " + a.name) }, "Always step aside"),
          h("button", { class: "small", title: "Carry on working while it runs, even full screen", onclick: act(() => api("POST", "/api/step-aside/never", { list: (aside.never || []).concat([a.name]) }), "Forge no longer steps aside for " + a.name) }, "Never step aside")]) : null);
}

// What stands out now, in words, above the list.
function standsOut(apps) {
  const out = apps.flatMap((a) => (a.marks || []).filter((m) => m.kind !== "new").map((m) => [a, m]));
  if (!out.length) return null;
  return h("div", { class: "card attention tm-out" }, h("h3", { style: "margin-top:0" }, "Worth a look now"),
    out.slice(0, 6).map(([a, m]) => h("div", {}, h("button", { class: "link", onclick: () => { tmOpen = a.key; tmSearch = ""; render(); } }, appTitle(a)), " ", m.words)));
}

function tmHead(key, label, num) {
  const on = tmSort === key;
  return h("th", { class: num ? "num" : "", "aria-sort": on ? (tmUp ? "ascending" : "descending") : null },
    h("button", { class: "link th-sort" + (on ? " on" : ""), onclick: () => {
      if (on) tmUp = !tmUp; else { tmSort = key; tmUp = false; }
      writeStore("forge-tm-sort", tmSort);
      tmOrder = [];
      render(true);
    } }, label + (on ? (tmUp ? " ▲" : " ▼") : "")));
}

async function programsSection(aside) {
  let d;
  try { d = await api("GET", "/api/pc/programs"); } catch (e) { return [h("h2", {}, "Every program"), empty("The program list could not be read: " + e.message)]; }
  const head = h("div", { class: "row spread", id: "every-program" }, h("h2", {}, "Every program"),
    h("input", { type: "search", "data-keep": "tm-search", value: tmSearch, placeholder: "Find a program", "aria-label": "Find a program", oninput: (ev) => { tmSearch = ev.target.value; tmOrder = []; render(); } }));
  if (!d.at) return [head, empty("The first list comes a few seconds after Forge starts.")];
  const open = tmOpen && d.apps.some((a) => a.key === tmOpen) ? await api("GET", "/api/pc/programs/detail?app=" + encodeURIComponent(tmOpen)).catch(() => null) : null;
  const hovered = document.querySelector("#tm-list:hover");
  const list = programsShown(d.apps, tmSearch, tmSort, tmUp, hovered || tmEnding ? tmOrder : null);
  tmOrder = list.map((a) => a.key);
  const shown = tmAll || tmSearch.trim() ? list : list.slice(0, TM_FIRST);
  // The graph follows the column sorted by; CPU otherwise.
  const g = TM_COLS.slice(0, 4).find((c) => c[0] === tmSort) || TM_COLS[0];
  const row = (a) => {
    const openRow = tmOpen === a.key;
    const cell = (c) => {
      const v = c[2](a);
      return h("td", { class: "num" }, v === null || v === undefined ? "–" : c[3](v), c[0] === g[0] && a.usual ? h("div", { class: "muted tm-usual" }, usualText(a, c)) : "");
    };
    const u = a.usual;
    return [
      h("tr", { class: "tm-row" + (openRow ? " open" : "") },
        h("td", {}, h("button", { class: "link tm-name", "aria-expanded": String(openRow), title: a.name + ": what started it, its processes and its day", onclick: () => { tmOpen = openRow ? null : a.key; render(); } },
          (openRow ? "▾ " : "▸ ") + appTitle(a)), a.processes > 1 ? h("span", { class: "muted small" }, " ×" + a.processes) : "", " ", tmMarks(a.marks),
          h("div", { class: "muted small tm-from" }, a.started_by ? "from " + a.started_by : "")),
        h("td", { title: g[1] + ", last 10 minutes" }, spark(a.graph[g[0]], { points: 60, max: g[0] === "cpu" ? 5 : g[0] === "gpu" ? 10 : g[0] === "disk_kb_s" ? 1024 : 100, usual: u ? { low: u.low[g[0]], high: u.high[g[0]] } : null, color: (a.marks || []).some((m) => m.kind !== "new") ? "var(--bad)" : null, label: g[1] + ", last 10 minutes" })),
        TM_COLS.map(cell),
        h("td", {}, a.keep ? h("span", { class: "muted small", title: a.keep }, "kept") : h("button", { class: "small", onclick: () => { tmEnding = { key: a.key }; render(); } }, "End"))),
      tmEnding && tmEnding.key === a.key ? h("tr", { class: "tm-under" }, h("td", { colspan: "9" }, endBox(a))) : null,
      openRow ? h("tr", { class: "tm-under" }, h("td", { colspan: "9" }, programDetail(a, open, aside))) : null];
  };
  const left = d.min_days - d.days_watched;
  return [standsOut(d.apps), head,
    h("p", { class: "muted small" }, d.apps.length + " programs, " + d.processes + " processes. Click a name for what started it and its day. The order holds still while your pointer is over the list."
      + (left > 0 && !d.apps.some((a) => a.usual) ? " Forge is still learning what is usual here: " + plural(left, "more day") + " before it can call anything unusual." : "")),
    h("div", { class: "chip-row" }, [["busy", "Busiest"], ["cpu", "CPU"], ["ram_mb", "RAM"], ["disk_kb_s", "Disk"], ["gpu", "GPU"], ["net", "Network"]].map(([k, label]) =>
      h("button", { class: "small" + (tmSort === k ? " primary" : ""), onclick: () => { tmSort = k; tmUp = false; tmOrder = []; writeStore("forge-tm-sort", k); render(true); } }, label))),
    shown.length ? h("div", { class: "table-wrap", id: "tm-list" }, h("table", { class: "tm" },
      h("tr", {}, tmHead("name", "Program"), h("th", {}, g[1] + ", 10 min"), TM_COLS.map((c) => tmHead(c[0], c[1], true)), h("th", {}, "")),
      shown.map(row))) : empty("No program running now matches \"" + tmSearch.trim() + "\"."),
    list.length > shown.length ? h("button", { class: "small", onclick: () => { tmAll = true; render(); } }, "Show all " + list.length)
      : tmAll && list.length > TM_FIRST && !tmSearch.trim() ? h("button", { class: "small", onclick: () => { tmAll = false; render(); } }, "Show the busiest " + TM_FIRST) : null,
    h("p", { class: "muted small" }, d.net_error ? "Network use per program could not be read: " + d.net_error
      : d.net_at ? "Network is from Windows' own records, read " + ago(d.net_at) + ": totals, not a live speed." : "Network use per program is read from Windows' own records a minute after Forge starts.",
      " Disk counts everything a program reads and writes; which drive it goes to isn't shown, because Windows only tells an administrator.")];
}

// A card for each drive: space, speed and how busy it is.
let drivesCache = null;
async function drivesSection() {
  if (!drivesCache || Date.now() - drivesCache.got > 4000) {
    drivesCache = { got: Date.now(), d: await api("GET", "/api/pc/drives").catch((e) => ({ drives: [], error: e.message })) };
  }
  const { drives, error } = drivesCache.d;
  if (!drives.length) return error ? [h("h2", {}, "Drives now"), empty(error)] : null;
  return [h("h2", {}, "Drives now"), h("div", { class: "grid tiles" }, drives.map((v) => {
    const used = v.total_mb ? 100 * (1 - v.free_mb / v.total_mb) : 0;
    const low = v.total_mb && v.free_mb < v.total_mb / 10 && !v.removable;
    return h("div", { class: "card tile" },
      h("div", { class: "muted small" }, [v.letter, v.label, v.kind].filter(Boolean).join(" · ")),
      h("div", { class: "big" + (low ? " warn" : "") }, gb(v.free_mb) + " GB free"),
      h("div", { class: "bar" + (low ? " low" : ""), title: Math.round(used) + "% full" }, h("div", { style: "width:" + used.toFixed(1) + "%" })),
      h("div", { class: "muted small" }, "of " + gb(v.total_mb) + " GB" + (low ? " · nearly full" : "")),
      v.read_kb_s === null ? "" : h("div", { class: "small" }, "Read " + rate(v.read_kb_s) + " · write " + rate(v.write_kb_s) + (v.busy_percent === null ? "" : " · busy " + Math.round(v.busy_percent) + "%")));
  }))];
}

// A moment picked on a chart: what was busiest then.
function pickMoment(when, within) {
  return act(async () => {
    const r = await api("GET", "/api/pc/programs/at?at=" + encodeURIComponent(new Date(when).toISOString()) + "&within=" + Math.max(2, Math.ceil(within)));
    tmMoment = Object.assign({ asked: when }, r);
  })();
}
function momentCard() {
  const m = tmMoment;
  if (!m) return null;
  const at = (t) => new Date(t).toLocaleString([], { weekday: "short", day: "numeric", month: "short", hour: "numeric", minute: "2-digit" });
  const amounts = (b) => [b.cpu >= 0.5 && "CPU " + Math.round(b.cpu) + "%", b.ram_mb && "RAM " + mb(b.ram_mb), b.gpu >= 1 && "GPU " + Math.round(b.gpu) + "%", b.vram_mb >= 100 && "VRAM " + mb(b.vram_mb), b.disk_kb_s >= 512 && "disk " + rate(b.disk_kb_s)].filter(Boolean).join(" · ");
  return h("div", { class: "card attention" },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "What was busy"), h("button", { class: "small", onclick: () => { tmMoment = null; render(); } }, "Close")),
    h("p", { class: "muted small" }, m.at ? "In the minute of " + at(m.at) + ", busiest first." : "Forge kept no programs around " + at(m.asked) + ". It keeps the busiest each minute for 30 days, from version 1.13."),
    m.top.length ? h("table", {}, m.top.map((b) => h("tr", {}, h("td", {}, b.name), h("td", {}, amounts(b))))) : "");
}

// ---------- This PC › Start-up ----------
const START_WHERE = { user_run: "For you", user_folder: "Your Startup folder", pc_run: "For everyone", pc_run32: "For everyone", pc_folder: "Startup folder, everyone", store: "Store app" };
async function startupPage() {
  const d = await api("GET", "/api/pc/startup");
  const on = d.items.filter((i) => i.on).length;
  const flip = (i) => act(() => api("POST", "/api/pc/startup", { place: i.place, id: i.id, on: !i.on }),
    i.name + (i.on ? " no longer starts with Windows" : " starts with Windows again"));
  return h("div", {},
    h("h1", {}, "Start-up"),
    h("p", { class: "muted" }, "What opens by itself when you sign in to Windows. Switching one off doesn't close or remove it, and you can switch it back on any time. It's the same switch Task Manager has, so the two always agree."),
    h("h2", {}, "Starts with Windows"),
    d.note ? empty(d.note) : !d.items.length ? empty("Nothing starts by itself on this PC.") : [
      h("p", { class: "muted small" }, on + " of " + d.items.length + " are on."),
      h("div", { class: "table-wrap" }, h("table", {},
        h("tr", {}, h("th", {}, "On"), h("th", {}, "Program"), h("th", {}, "Starts"), h("th", { class: "num" }, "RAM it holds"), h("th", {}, "Now")),
        d.items.map((i) => h("tr", {},
          h("td", {}, h("input", { type: "checkbox", checked: i.on, "aria-label": i.name + " starts with Windows", onclick: (ev) => { ev.preventDefault(); flip(i)(ev); } })),
          h("td", {}, h("b", {}, i.name), h("div", { class: "muted small tm-cmd", title: i.command }, i.command)),
          h("td", {}, START_WHERE[i.place] || "", i.for_everyone ? h("div", { class: "muted small" }, "Windows asks for an administrator's OK") : ""),
          h("td", { class: "num" }, i.now ? mb(i.now.ram_mb) : i.usual_ram_mb ? "up to " + mb(i.usual_ram_mb) : "–"),
          h("td", {}, i.now ? "running" : h("span", { class: "muted" }, "not running"))))))],
    h("p", { class: "muted small" }, "Windows services and scheduled tasks can start programs too. They aren't listed here: many belong to Windows itself."));
}
