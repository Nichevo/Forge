// ---------- This PC › Windows events: the event logs in plain words ----------

// What Windows logged, summed up: a verdict, each part of the PC with its
// trend, a chart of problems a day, then each kind of event with what it
// means and what to do, newest problems first. Routine noise is hidden.
// See forge-core/src/winlog/.
const WIN_RANGES = [[7, "7 days"], [30, "30 days"], [90, "90 days"], [365, "1 year"]];
let winDays = Number(readStore("forge-win-days")) || 7;
// Kinds whose events are open, by key: null while loading, then the list.
const winOpen = {};
const WIN_AREA_COLORS = { restarts: "#c0392b", graphics: "#7a5cd6", disks: "#d9822b", hardware: "#8d6e63", apps: "#2f6fb0",
  services: "#1aa3b8", updates: "#18794e", security: "#c2185b", network: "#c9a400", startup: "#8a8f98", other: "#b0a69c" };
const WIN_SEVERITY = { act: ["Needs you", "failed"], look: ["Worth a look", "waiting"], fyi: ["Good to know", "paused"], routine: ["Routine", "paused"] };
const WIN_TREND = { new: "New", rising: "Rising ↑", falling: "Falling ↓", steady: "Steady", quiet: "Quiet" };

function winWhen(iso) {
  return new Date(iso).toLocaleString([], { weekday: "short", day: "numeric", month: "short", hour: "numeric", minute: "2-digit" });
}
function winDay(date) {
  return new Date(date + "T12:00:00").toLocaleDateString([], { day: "numeric", month: "short" });
}
function winTimes(n) { return n === 1 ? "once" : n === 2 ? "twice" : n.toLocaleString() + " times"; }

// Problems a day, stacked by part of the PC.
function winChart(s) {
  const W = 720, H = 150, padL = 26, padB = 20, n = s.dates.length;
  const areas = s.areas.filter((a) => a.incidents > 0);
  const totals = s.dates.map((_, i) => areas.reduce((t, a) => t + a.daily[i], 0));
  const max = Math.max(1, ...totals);
  const bw = (W - padL) / n;
  const bars = [];
  s.dates.forEach((d, i) => {
    let y = H - padB;
    for (const a of areas) {
      const v = a.daily[i];
      if (!v) continue;
      const hgt = (H - padB - 8) * v / max;
      y -= hgt;
      bars.push(svgEl("rect", { x: (padL + i * bw + 0.5).toFixed(1), y: y.toFixed(1), width: Math.max(1, bw - 1.5).toFixed(1), height: Math.max(1, hgt).toFixed(1), fill: WIN_AREA_COLORS[a.area] },
        svgEl("title", {}, winDay(d) + ": " + a.label + " " + v)));
    }
  });
  const every = Math.max(1, Math.ceil(n / 8));
  const lastToo = (n - 1) % every >= every / 2;
  const labels = s.dates.map((d, i) => i % every === 0 || (i === n - 1 && lastToo) ? svgEl("text", { x: (padL + i * bw + bw / 2).toFixed(1), y: H - 5, "text-anchor": "middle", class: "win-axis" }, winDay(d)) : null);
  return h("div", {},
    svgEl("svg", { class: "win-chart", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Problems a day, by part of the PC" },
      svgEl("line", { x1: padL, x2: W, y1: H - padB, y2: H - padB, class: "win-base" }),
      svgEl("text", { x: 2, y: 14, class: "win-axis" }, String(max)),
      bars, labels),
    areas.length ? h("div", { class: "legend" }, areas.map((a) => h("span", { class: "who" }, h("i", { style: "background:" + WIN_AREA_COLORS[a.area] }), a.label + " " + a.incidents)))
      : h("p", { class: "muted small" }, "No problems in this range."));
}

// A small bar line of one kind's incidents a day.
function winSpark(daily, color) {
  if (!daily.some((n) => n > 0)) return "";
  const max = Math.max(...daily), W = 140, H = 22, bw = W / daily.length;
  const svg = svgEl("svg", { class: "spark", viewBox: "0 0 " + W + " " + H, width: W, height: H, "aria-hidden": "true" },
    daily.map((n, i) => n > 0 && svgEl("rect", { x: (i * bw).toFixed(1), width: Math.max(bw - 0.5, 1).toFixed(1), y: (H - Math.max(2, H * n / max)).toFixed(1), height: Math.max(2, H * n / max).toFixed(1) })));
  // Through the CSS variable .spark reads, as the page allows no style attributes.
  svg.style.setProperty("--pc", color);
  return svg;
}

function winTrendPill(i) {
  const cls = { new: "failed", rising: "failed", falling: "done", steady: "paused" }[i.trend] || "paused";
  const was = i.trend === "new" ? "none in the " + winDays + " days before" : i.prev_incidents + " in the " + winDays + " days before";
  return h("span", { class: "pill " + cls, title: was }, WIN_TREND[i.trend] || i.trend);
}

async function winAsk(i) {
  const spec = "Explain this Windows event log finding from my PC in plain words, say whether it matters and what I should do about it. Search the web for the event ID and message if it helps.\n\n"
    + "What Forge calls it: " + i.title + "\n"
    + "How often: " + winTimes(i.incidents) + " in the last " + winDays + " days (" + i.events.toLocaleString() + " log lines), " + (i.prev_incidents ? i.prev_incidents + " in the " + winDays + " days before" : "none before that") + "\n"
    + "First and last: " + winWhen(i.first) + " to " + winWhen(i.last) + "\n"
    + "Where Windows logged it: " + i.sources.join("; ") + "\n\n"
    + "The newest message:\n" + (i.sample || "(no message text)").slice(0, 1500);
  const t = await api("POST", "/api/tasks", { project: currentProject || "inbox", title: "Windows event: " + i.title.slice(0, 60), spec, queue: true });
  location.hash = "#/tasks/" + t.id;
  return "Asked: task " + t.id;
}

// Events in a row with the same message show once, with how many and
// from when to when.
function winSameRows(list) {
  const rows = [];
  for (const e of list) {
    const last = rows[rows.length - 1];
    if (last && last.message === e.message && last.provider === e.provider && last.id === e.id) {
      last.n += 1 + (e.repeats || 0);
      last.from = e.at;
    } else rows.push(Object.assign({}, e, { n: 1 + (e.repeats || 0), from: e.at }));
  }
  return rows;
}

function winEventsList(key) {
  const list = winOpen[key];
  if (list === null) return h("p", { class: "muted small" }, "Loading…");
  if (!list || !list.length) return h("p", { class: "muted small" }, "No events kept.");
  const rows = winSameRows(list);
  return h("div", { class: "table-wrap" }, h("table", { class: "small win-events" },
    h("tr", {}, h("th", {}, "When"), h("th", {}, "Where"), h("th", {}, "Message")),
    rows.slice(0, 30).map((e) => h("tr", {},
      h("td", { class: "muted", style: "white-space:nowrap" }, winWhen(e.at),
        e.n > 1 ? h("div", {}, "×" + e.n.toLocaleString() + ", back to " + winWhen(e.from)) : ""),
      h("td", { class: "mono", style: "white-space:nowrap" }, e.log, h("div", { class: "muted" }, e.provider + " " + e.id)),
      h("td", {}, h("div", { class: "win-msg" }, e.message || "(no message text)"))))),
    list.length >= 500 ? h("p", { class: "muted small" }, "The newest 500 kept events.") : "");
}

function winInsightCard(i) {
  const [sevWords, sevCls] = WIN_SEVERITY[i.severity];
  const open = Object.prototype.hasOwnProperty.call(winOpen, i.key);
  const toggle = h("button", { class: "small", onclick: async () => {
    if (open) { delete winOpen[i.key]; render(); return; }
    winOpen[i.key] = null; render();
    try { winOpen[i.key] = (await api("GET", "/api/winlog/kind?key=" + encodeURIComponent(i.key))).events; } catch (e) { delete winOpen[i.key]; handleError(e); }
    render();
  } }, open ? "Hide events" : "Show events");
  const hide = h("button", { class: "small", title: "Move it to Hidden as routine", onclick: act(async () => {
    await api("POST", "/api/winlog/hide", { key: i.key, hidden: true });
    return "Hidden: " + i.title;
  }, (r) => r) }, "Hide this kind");
  const lines = i.events > i.incidents ? " (" + i.events.toLocaleString() + " log lines)" : "";
  return h("div", { class: "card win-card sev-" + i.severity },
    h("div", { class: "row spread" },
      h("div", { class: "row" }, h("span", { class: "pill " + sevCls }, sevWords), h("b", {}, i.title), winTrendPill(i),
        i.flood ? h("span", { class: "pill failed", title: "So many a day that it buries everything else in the log" }, "Flood: " + i.busiest_day.toLocaleString() + " in a day") : ""),
      h("span", { class: "muted small", title: new Date(i.last).toLocaleString() }, "last " + ago(i.last))),
    h("div", { class: "row spread", style: "margin-top:4px" },
      h("span", { class: "small" }, (i.flood ? i.events.toLocaleString() + " log lines from " + winWhen(i.first) + " to " + winWhen(i.last) : winTimes(i.incidents) + lines + " in " + winDays + " days") + (i.prev_incidents ? " · " + i.prev_incidents + " the " + winDays + " days before" : "")),
      winSpark(i.daily, WIN_AREA_COLORS[i.area])),
    h("p", { class: "small", style: "margin:6px 0" }, i.meaning),
    h("p", { class: "small", style: "margin:6px 0" }, h("b", {}, "What to do: "), i.todo),
    h("details", { class: "deep-only", "data-deep-open": "" },
      h("summary", { class: "small" }, "Where it came from"),
      h("div", { class: "muted small mono" }, i.sources.join(" · ")),
      i.sample ? h("pre", { class: "win-sample" }, i.sample) : ""),
    h("div", { class: "row", style: "margin-top:6px" }, toggle,
      h("button", { class: "small", onclick: act(() => winAsk(i), (r) => r) }, "Ask about this"), hide),
    open ? winEventsList(i.key) : "");
}

function winAreaTile(a) {
  const diff = a.incidents - a.prev_incidents;
  const trend = a.prev_incidents === 0 ? (a.incidents ? "new" : "")
    : diff === 0 ? "same as before" : (diff > 0 ? "↑ " + diff : "↓ " + -diff) + " on the " + winDays + " days before";
  const worst = a.worst ? WIN_SEVERITY[a.worst][0] : "";
  return h("div", { class: "card tile win-tile" + (a.worst === "act" ? " act" : "") },
    h("div", { class: "muted small" }, h("span", { class: "who" }, h("i", { style: "background:" + WIN_AREA_COLORS[a.area] }), a.label)),
    h("div", { class: "big " + (a.worst === "act" ? "bad-text" : "") }, String(a.incidents)),
    h("div", { class: "muted small" }, [worst, trend].filter(Boolean).join(" · ") || "nothing"),
    winSpark(a.daily, WIN_AREA_COLORS[a.area]));
}

function winBoots(s) {
  if (!s.boots.length) return h("p", { class: "muted small" }, "No start-up times in this range. Windows writes them to a log only administrators can read on some PCs.");
  const W = 360, H = 70, max = Math.max(...s.boots.map((b) => b[1]), 1), bw = W / Math.max(s.boots.length, 1);
  const avg = s.boot_avg != null ? Math.round(s.boot_avg) + " s on average" : "";
  const was = s.prev_boot_avg != null ? " (" + Math.round(s.prev_boot_avg) + " s before)" : "";
  return h("div", {},
    h("p", { class: "small", style: "margin:0 0 4px" }, avg + was),
    svgEl("svg", { class: "win-chart", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Start-up times" },
      s.boots.map((b, i) => svgEl("rect", { x: (i * bw + 1).toFixed(1), width: Math.max(bw - 2, 2).toFixed(1), y: (H - H * b[1] / max).toFixed(1), height: (H * b[1] / max).toFixed(1), fill: WIN_AREA_COLORS.startup },
        svgEl("title", {}, winWhen(b[0]) + ": " + Math.round(b[1]) + " s")))));
}

function winLogsTable(logs) {
  const words = { ok: ["read", "ok"], reading: ["reading now", "ok"], waiting: ["waiting its turn", "off"], no_access: ["needs admin", "off"], off: ["switched off", "off"], missing: ["not on this PC", "off"], error: ["couldn't read", "off"] };
  return h("div", { class: "table-wrap" }, h("table", { class: "small" },
    h("tr", {}, h("th", {}, "Log"), h("th", {}, "State"), h("th", {}, "Goes back to"), h("th", {}, "Size"), h("th", {}, "Note")),
    logs.map((l) => {
      const [w, dot] = words[l.status] || [l.status, "off"];
      return h("tr", {},
        h("td", {}, l.label, h("div", { class: "muted mono" }, l.log)),
        h("td", {}, h("span", { class: "dot " + dot }), w, l.new_events ? h("div", { class: "muted" }, l.new_events + " new last look") : ""),
        h("td", {}, l.oldest ? new Date(l.oldest).toLocaleDateString([], { day: "numeric", month: "short", year: "numeric" }) : "–"),
        h("td", { class: "num" }, l.max_mb ? l.size_mb.toFixed(1) + " of " + l.max_mb.toFixed(0) + " MB" : "–"),
        h("td", { class: l.full ? "bad-text" : "" }, l.note || ""));
    })));
}

async function winlogPage() {
  const d = await api("GET", "/api/winlog?days=" + winDays);
  const s = d.summary;
  const chips = h("div", { class: "chip-row", style: "margin-top:0" },
    WIN_RANGES.map(([k, label]) => h("button", { class: "small" + (k === winDays ? " primary" : ""), onclick: () => { winDays = k; writeStore("forge-win-days", String(k)); render(); } }, label)),
    d.windows ? h("button", { class: "small", onclick: act(async () => {
      const r = await api("POST", "/api/winlog/look");
      return r.note || (r.new ? plural(r.new, "new event") : "Nothing new");
    }, (r) => r) }, "Look now") : "");
  const groups = [["act", "Needs your attention"], ["look", "Keep an eye on"], ["fyi", "Good to know"]];
  const facts = [
    s.up_since && "Windows up since " + winWhen(s.up_since),
    s.last_act ? "Last thing that needed you: " + ago(s.last_act) : "Nothing has needed you since Forge started reading",
    d.kept && "Forge keeps " + d.kept.toLocaleString() + " events" + (d.oldest_kept ? ", back to " + new Date(d.oldest_kept).toLocaleDateString([], { day: "numeric", month: "short" }) : ""),
  ].filter(Boolean);
  const active = s.areas.filter((a) => a.incidents > 0 || a.prev_incidents > 0);
  const calm = s.areas.filter((a) => a.incidents === 0 && a.prev_incidents === 0 && a.area !== "other").map((a) => a.label);
  const fullLog = (d.logs || []).find((l) => l.full);
  const logs = d.logs || [];
  const readOk = logs.filter((l) => l.status === "ok");
  const reading = logs.find((l) => l.status === "reading" || l.status === "waiting");
  const failed = logs.filter((l) => l.status === "error");
  // Say plainly when nothing could be read, instead of "All calm".
  const blocked = d.windows && d.on && !d.kept && (logs.length === 0 || reading || readOk.length === 0);
  const blockedCard = !blocked ? "" : logs.length === 0
    ? h("div", { class: "card attention", style: "margin-top:12px" }, h("b", {}, "Forge hasn't read the event logs yet. "), "The first look starts two minutes after Forge starts. Press Look now to read them straight away.")
    : reading
      ? h("div", { class: "card attention", style: "margin-top:12px" }, h("b", {}, "Reading the event logs now. "), "The first look reads 90 days back and can take a few minutes. " + (reading.label + ": " + reading.note))
      : h("div", { class: "card problem", style: "margin-top:12px" }, h("b", {}, "Forge couldn't read the event logs. "),
        failed.length ? "Windows said: " + failed[0].note : "Every log is switched off or needs admin.", " Details are under Where Forge reads, below.");
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", { style: "margin:0" }, "Windows events"), chips),
    h("p", { class: "muted" }, "What Windows wrote in its event logs, in plain words: crashes, driver resets, disk and hardware warnings, updates, security and more. Repeats count once, routine noise is hidden, and Forge keeps its own copy so trends reach back further than Windows does."),
    !d.windows ? h("div", { class: "card attention" }, "The Windows event log is only on Windows. This page fills in on the Forge that runs on your Windows PC.") : "",
    d.windows && !d.on ? h("div", { class: "card attention" }, "Reading the event logs is off. Turn it on under Where Forge reads, below.") : "",
    blocked ? blockedCard : h("div", { class: "card win-verdict v-" + s.verdict },
      h("div", { class: "win-headline" }, s.headline),
      h("div", {}, s.compared),
      h("div", { class: "muted small" }, facts.join(" · "))),
    !blocked && failed.length ? h("p", { class: "small bad-text" }, "⚠ Couldn't read " + failed.map((l) => l.label).join(", ") + ": " + failed[0].note) : "",
    fullLog ? h("p", { class: "small muted" }, "⚠ " + fullLog.label + " log: " + fullLog.note) : "",
    active.length ? h("div", { class: "grid tiles win-tiles", style: "margin-top:12px" }, active.map(winAreaTile)) : "",
    calm.length ? h("p", { class: "muted small" }, "Quiet in this range and the one before: " + calm.join(", ") + ".") : "",
    h("div", { class: "card", style: "margin-top:12px" },
      h("h3", { style: "margin-top:0" }, "Trend"),
      winChart(s)),
    groups.map(([sev, label]) => {
      const list = s.insights.filter((i) => i.severity === sev);
      if (!list.length) return "";
      return h("div", {}, h("h2", {}, label, h("span", { class: "muted" }, " " + list.length)), list.map(winInsightCard));
    }),
    !s.insights.length ? empty("Nothing logged in this range except routine messages.") : "",
    s.gone_quiet.length ? h("div", {}, h("h2", {}, "Gone quiet"),
      h("div", { class: "card" }, h("ul", { class: "small", style: "margin:0" }, s.gone_quiet.map((i) =>
        h("li", {}, h("b", {}, i.title), ": " + winTimes(i.prev_incidents) + " in the " + winDays + " days before, none since " + winWhen(i.last) + "."))))) : "",
    h("div", { class: "grid ai-two", style: "margin-top:12px" },
      h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "Restarts"),
        s.restarts.length ? h("ul", { class: "small", style: "margin:0;padding-left:18px" }, s.restarts.slice(0, 15).map((r) =>
          h("li", { class: r.how === "asked" ? "" : "bad-text" }, winWhen(r.at) + ": " + r.words)))
          : h("p", { class: "muted small" }, "No restarts in this range.")),
      h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "Start-up time"), winBoots(s))),
    h("details", { class: "health-more", style: "margin-top:16px" },
      h("summary", {}, h("b", {}, "Hidden as routine"), " · " + s.routine_events.toLocaleString() + " log lines"),
      h("p", { class: "muted small" }, "Messages Windows logs all the time that don't mean anything is wrong, and kinds you hid."),
      s.routine.length ? h("div", { class: "table-wrap" }, h("table", { class: "small" },
        s.routine.map((i) => h("tr", {}, h("td", {}, i.title, h("div", { class: "muted mono" }, i.sources.slice(0, 2).join(" · "))), h("td", { class: "num" }, i.events.toLocaleString()),
          h("td", {}, i.hidden ? h("button", { class: "small", onclick: act(async () => { await api("POST", "/api/winlog/hide", { key: i.key, hidden: false }); return "Showing " + i.title + " again"; }, (r) => r) }, "Show again") : h("span", { class: "muted" }, "routine"))))))
        : h("p", { class: "muted small" }, "None.")),
    h("details", { class: "health-more", style: "margin-top:8px", open: blocked && logs.length ? "" : null },
      h("summary", {}, h("b", {}, "Where Forge reads"), " · " + (d.logs || []).filter((l) => l.status === "ok").length + " of " + (d.logs || []).length + " logs"),
      h("p", { class: "muted small" }, "Forge reads these every five minutes with wevtutil and keeps a year of events in its own store. Nothing leaves this PC. Logs that need admin are skipped, as Forge runs as you."),
      d.logs && d.logs.length ? winLogsTable(d.logs) : h("p", { class: "muted small" }, "Not read yet: the first look is two minutes after Forge starts."),
      d.windows ? h("label", { class: "row small", style: "margin-top:8px" },
        h("input", { type: "checkbox", checked: d.on ? "" : null, onchange: (ev) => { const on = ev.target.checked; act(async () => { await api("POST", "/api/winlog/on", { on }); return on ? "Reading the event logs" : "Stopped reading the event logs"; }, (r) => r)(); } }),
        "Read the Windows event logs") : ""));
}
