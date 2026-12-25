// ---------- Morning report ----------

async function report() {
  const r = await api("GET", "/api/report");
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", {}, "Morning report"), h("span", { class: "muted small" }, "since " + new Date(r.since).toLocaleString())),
    h("div", { class: "banner" }, r.markdown.split("\n").find((l) => /\d+ done/.test(l)) || ""),
    h("div", { class: "card md" }, markdown(r.markdown, null)));
}

// ---------- Problems: the failure log ----------

let problemsAll = false;
async function problems() {
  const r = await api("GET", "/api/problems" + (problemsAll ? "?all=true" : ""));
  const list = r.problems;
  const copy = h("button", { class: "primary", onclick: act(async () => {
    const d = await api("GET", "/api/diagnostics");
    try {
      await navigator.clipboard.writeText(d.text);
    } catch {
      // No clipboard here: show the text to copy by hand.
      const box = h("textarea", { class: "prompt", readonly: "readonly" });
      box.value = d.text;
      refill(document.getElementById("diag"), h("div", { class: "card" },
        h("p", { class: "muted small" }, "Select all of this and copy it."), box));
      box.select();
      return null;
    }
    return d;
  }, (d) => d ? "Copied. Secrets, your user name, home folder and email addresses were taken out." : "Copy the text below") }, "Copy diagnostics");
  return h("div", {},
    h("div", { class: "row spread" },
      h("h1", {}, "Problems"),
      h("div", { class: "row" },
        h("label", { class: "row small", style: "gap:6px;margin:0" },
          h("input", { type: "checkbox", checked: problemsAll ? "checked" : null, onchange: (e) => { problemsAll = e.target.checked; render(); } }),
          "Show seen ones"),
        r.unseen > 0 && h("button", { onclick: act(() => api("POST", "/api/problems/seen", {}), "Marked as seen") }, "Mark all seen"),
        copy)),
    h("p", { class: "muted" }, "Every failure Forge hits, with what caused it and what was going on at the time. ",
      "Copy diagnostics puts these, your settings and the service log on the clipboard, with secrets and personal paths taken out, ready to paste into an issue or a chat."),
    h("div", { id: "diag" }),
    list.length === 0 ? empty(problemsAll ? "No problems recorded." : "No new problems.") :
      h("div", {}, list.map(problemCard)));
}

function problemCard(p) {
  const ctx = p.context || {};
  const pc = ctx.pc || {};
  const facts = [
    p.task_id && h("a", { href: "#/tasks/" + p.task_id }, "Task " + p.task_id + (ctx.title ? ": " + ctx.title : "")),
    ctx.model && (ctx.model + (ctx.backend ? " on " + ctx.backend : "")),
    ctx.minutes !== undefined && ctx.minutes !== null && ctx.minutes + " min in",
    pc.cpu_percent !== undefined && pc.cpu_percent !== null && "CPU " + Math.round(pc.cpu_percent) + "%",
    pc.ram_used_mb && "RAM " + gb(pc.ram_used_mb) + "/" + gb(pc.ram_total_mb) + " GB",
    pc.gpus && pc.gpus[0] && "VRAM " + gb(pc.gpus[0].vram_used_mb) + "/" + gb(pc.gpus[0].vram_total_mb) + " GB",
    pc.stepping_aside && "stepping aside",
  ].filter(Boolean);
  const hasMore = (p.detail && p.detail !== p.summary) || Object.keys(ctx).length > 0;
  return h("div", { class: "card problem " + p.level + (p.seen ? " seen" : "") },
    h("div", { class: "row spread" },
      h("div", { class: "row" }, pill(p.level), h("span", { class: "muted small" }, p.source)),
      h("span", { class: "muted small", title: new Date(p.last_at).toLocaleString() },
        ago(p.last_at) + (p.count > 1 ? " · " + p.count + " times since " + new Date(p.first_at).toLocaleString() : ""))),
    h("div", { class: "summary" }, p.summary),
    facts.length > 0 && h("div", { class: "muted small facts" }, facts.flatMap((f, i) => i ? [" · ", f] : [f])),
    hasMore && h("details", {},
      h("summary", { class: "small" }, "Cause and context"),
      p.detail && p.detail !== p.summary && h("pre", {}, p.detail),
      Object.keys(ctx).length > 0 && h("pre", {}, JSON.stringify(ctx, null, 2))));
}

// ---------- This PC: what Forge is using ----------

function moveSelect(t) {
  const names = ((projectsCache && projectsCache.projects) || []).map((p) => p.name);
  if (!names.includes(t.project)) names.push(t.project);
  const sel = select(names.map((n) => [n, n === t.project ? "In " + n : "Move to " + n]), t.project, { title: "Which project this task is in", class: "small" });
  sel.addEventListener("change", act(async () => {
    const r = await api("POST", `/api/tasks/${t.id}/move`, { project: sel.value });
    await loadProjects(true);
    return r;
  }, (r) => "Moved to " + r.project));
  return sel;
}

// One line on why nothing runs, counting the queued tasks by what holds
// them up; each task's own reason is listed under Queued.
function queuedSummary(list, here) {
  const where = here ? " in this project" : "";
  if (!list.length) return "Nothing is running" + where + ".";
  const steps = list.filter((t) => (t.why || "").startsWith("not waiting for the GPU")).length;
  const room = list.length - steps;
  const parts = [];
  if (steps) parts.push(steps + " wait for earlier steps");
  if (room) parts.push(room + " wait for room to run");
  return "Nothing is running" + where + ". " + list.length + " queued: " + parts.join(", ") + ". Why each one waits is under Queued.";
}

function waitingReason(t) {
  if (!["queued", "handed-back"].includes(t.status)) return "";
  if (t.not_before && new Date(t.not_before) > new Date()) return "";
  return (status.waiting_reasons || {})[String(t.id)] || "";
}

function mb(v) {
  if (v === null || v === undefined) return "–";
  return v >= 1024 ? gb(v) + " GB" : Math.round(v) + " MB";
}
function rate(kbps) {
  if (kbps === null || kbps === undefined) return "–";
  return kbps >= 1024 ? (kbps / 1024).toFixed(1) + " MB/s" : Math.round(kbps) + " KB/s";
}
function biggestGpu(r) {
  return (r.gpus || []).reduce((a, g) => (!a || g.vram_total_mb > a.vram_total_mb ? g : a), null);
}

// Small meters in the sidebar: CPU, RAM and network, always in view.
function drawMeters() {
  const el = document.getElementById("meters");
  const r = status.reading;
  if (!r) { el.replaceChildren(); return; }
  const meter = (name, value, pct) => h("div", { class: "gpu" },
    h("div", { class: "label" }, h("span", {}, name), h("span", {}, value)),
    pct === null ? "" : h("div", { class: "bar" }, h("div", { style: "width:" + Math.min(100, Math.max(0, pct)) + "%" })));
  refill(el, 
    meter("CPU", Math.round(r.cpu_percent) + "%", r.cpu_percent),
    meter("RAM", gb(r.ram_used_mb) + "/" + gb(r.ram_total_mb) + " GB", r.ram_total_mb ? (100 * r.ram_used_mb) / r.ram_total_mb : 0),
    meter("Network", "↓" + rate(r.net_down_kbps) + " ↑" + rate(r.net_up_kbps), null));
}

// A line chart on a canvas. `series` is [{label, color, values}]; nulls are gaps.
// opts: { legend: "peak" to show each line's highest value instead of its
// last, labels: [left, right] under the graph, marks: [{f, color, title}]
// red lines at a fraction of the way across, band: an element drawn under
// the graph }. A series with dash: true
// is drawn dashed (an average under its peak).
function chart(series, max, format, opts) {
  opts = opts || {};
  const canvas = h("canvas", { class: "chart", height: "140" });
  const legend = h("div", { class: "legend" }, series.map((s) => {
    const vals = s.values.filter((v) => v !== null && v !== undefined);
    const shown = opts.legend === "peak" ? (vals.length ? Math.max(...vals) : undefined) : [...s.values].reverse().find((v) => v !== null && v !== undefined);
    return h("span", {}, h("i", { style: "background:" + s.color + (s.dash ? ";opacity:.55" : "") }), s.label + " " + (shown === undefined ? "–" : format(shown)));
  }), opts.labels && h("span", { class: "chart-span muted" }, opts.labels[0] + " → " + opts.labels[1]));
  requestAnimationFrame(() => {
    const ratio = window.devicePixelRatio || 1;
    const w = canvas.clientWidth || 400, hgt = 140;
    canvas.width = w * ratio; canvas.height = hgt * ratio;
    const c = canvas.getContext("2d");
    c.scale(ratio, ratio);
    const css = getComputedStyle(document.documentElement);
    const top = Math.max(max || 0, ...series.flatMap((s) => s.values.filter((v) => v !== null && v !== undefined)), 1);
    c.strokeStyle = css.getPropertyValue("--line"); c.lineWidth = 1;
    c.fillStyle = css.getPropertyValue("--muted"); c.font = "11px system-ui";
    for (const f of [0, 0.5, 1]) {
      const y = 4 + (hgt - 8) * (1 - f);
      c.beginPath(); c.moveTo(0, y); c.lineTo(w, y); c.stroke();
      if (f > 0) c.fillText(format(top * f), 4, y + 12);
    }
    for (const s of series) {
      const n = s.values.length;
      c.strokeStyle = s.color; c.lineWidth = s.dash ? 1.5 : 2; c.setLineDash(s.dash ? [4, 3] : []); c.globalAlpha = s.dash ? 0.7 : 1; c.beginPath();
      let pen = false;
      s.values.forEach((v, i) => {
        if (v === null || v === undefined) { pen = false; return; }
        const x = n < 2 ? w : (w * i) / (n - 1);
        const y = 4 + (hgt - 8) * (1 - v / top);
        if (pen) c.lineTo(x, y); else c.moveTo(x, y);
        pen = true;
      });
      c.stroke();
      c.setLineDash([]); c.globalAlpha = 1;
    }
    for (const m of opts.marks || []) {
      const x = Math.max(1, Math.min(w - 1, w * m.f));
      c.strokeStyle = m.color || "#c0392b"; c.lineWidth = 2;
      c.beginPath(); c.moveTo(x, 0); c.lineTo(x, hgt); c.stroke();
    }
  });
  if ((opts.marks || []).length) canvas.title = opts.marks.map((m) => m.title).join("\n");
  return h("div", {}, canvas, opts.band || "", legend);
}

// Who was using models over a stretch of time: one thin lane per app,
// under a chart (or on its own, taller, on the AI use tab).
function whoBand(who, since, until, opts) {
  opts = opts || {};
  const t0 = new Date(since).getTime(), span = Math.max(1, new Date(until).getTime() - t0);
  const lanes = [];
  for (const r of who) {
    let lane = lanes.find((l) => l.app === r.app);
    if (!lane) { lane = { app: r.app, name: r.name, color: r.color, runs: [] }; lanes.push(lane); }
    lane.runs.push(r);
  }
  const seg = (r) => {
    const a = Math.max(0, (new Date(r.start || r.started_at).getTime() - t0) / span);
    const b = Math.min(1, (new Date(r.end || r.ended_at).getTime() - t0) / span);
    return h("b", { style: "left:" + (100 * a).toFixed(2) + "%;width:" + Math.max(0.4, 100 * (b - a)).toFixed(2) + "%;background:" + r.color,
      title: r.name + (r.model ? " · " + r.model : "") + " · " + new Date(r.start || r.started_at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) + (r.running ? " to now" : "–" + new Date(r.end || r.ended_at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })) });
  };
  const marks = (opts.marks || []).map((m) => h("span", { class: "who-mark", style: "left:" + (100 * Math.max(0, Math.min(1, (new Date(m.at).getTime() - t0) / span))).toFixed(2) + "%", title: m.words + ": " + m.summary }));
  if (opts.tall) {
    return h("div", { class: "who-lanes" }, lanes.map((l) => [
      h("span", { class: "who small" }, h("i", { style: "background:" + l.color }), l.name),
      h("div", { class: "who-lane" }, l.runs.map(seg), marks)]));
  }
  if (!lanes.length) return h("div", { class: "who-band empty-band", title: "No app used a model in this time" });
  return h("div", { class: "who-band", style: "height:" + (lanes.length * 5) + "px" },
    lanes.map((l, i) => h("div", { class: "who-row", style: "top:" + (i * 5) + "px" }, l.runs.map(seg))));
}

// The apps in a who band, as a key.
function whoKey(who) {
  const seen = new Map();
  for (const r of who) if (!seen.has(r.app)) seen.set(r.app, r);
  return [...seen.values()].map((r) => h("span", { class: "who" }, h("i", { style: "background:" + r.color }), r.name));
}

const COLORS = { a: "#d9661f", b: "#2f6fb0", c: "#2f8a4c", d: "#8e5bb5" };

// This PC over an hour to a month, from the minute Forge keeps (30 days).
const USAGE_RANGES = [["1h", "1 hour"], ["6h", "6 hours"], ["24h", "24 hours"], ["7d", "7 days"], ["30d", "30 days"]];
let usageRange = "24h";
try { usageRange = localStorage.getItem("forge-usage-range") || "24h"; } catch (e) { /* private window */ }
let usageCache = null;
async function usageOverTime(g) {
  // The page redraws every 2 s; the minutes change once a minute.
  if (!usageCache || usageCache.range !== usageRange || Date.now() - usageCache.got > 30000) {
    usageCache = { range: usageRange, got: Date.now(), data: await api("GET", "/api/resources/history?range=" + usageRange) };
  }
  const o = usageCache.data.over;
  const searches = usageCache.data.searches || [];
  const chips = h("div", { class: "chip-row" }, USAGE_RANGES.map(([k, label]) =>
    h("button", { class: "small" + (k === usageRange ? " primary" : ""), onclick: () => {
      usageRange = k; try { localStorage.setItem("forge-usage-range", k); } catch (e) { /* fine */ }
      render();
    } }, label)));
  const head = h("div", { class: "row spread" }, h("h2", {}, "Over time"), chips);
  if (!o.minutes) return h("div", {}, head, empty("Forge keeps a minute of use at a time from version 0.45.1. The first shows here a minute after it starts."));
  // One slot per step, so a time Forge was off shows as a gap.
  const since = new Date(o.since).getTime();
  const slots = Math.ceil((new Date(o.until).getTime() - since) / (o.step_s * 1000));
  const line = (k) => {
    const out = new Array(slots).fill(null);
    for (const p of o.points) {
      const i = Math.floor((new Date(p.at).getTime() - since) / (o.step_s * 1000));
      if (i >= 0 && i < slots) out[i] = p[k];
    }
    return out;
  };
  const long = usageRange === "7d" || usageRange === "30d";
  const at = (iso) => new Date(iso).toLocaleString([], long ? { weekday: "short", day: "numeric", month: "short", hour: "numeric", minute: "2-digit" } : { hour: "numeric", minute: "2-digit" });
  const labels = [at(o.since), "now"];
  const pk = o.peaks || {};
  const peakTile = (name, key, fmt, of) => pk[key] && h("div", { class: "card tile" },
    h("div", { class: "muted small" }, "Highest " + name), h("div", { class: "big" }, fmt(pk[key].value) + (of ? " / " + of : "")), h("div", { class: "muted small" }, at(pk[key].at)));
  const gpuName = g ? g.name.replace("NVIDIA GeForce ", "") : "GPU";
  const card = (title, c) => h("div", { class: "card" }, h("h3", {}, title), c);
  const pct = (v) => Math.round(v) + "%";
  // Busiest hours of the day (your time), averaged over the range.
  const hours = o.hours || [];
  const strip = (label, key, top, fmt) => {
    const has = hours.some((x) => x.minutes && x[key] !== null && x[key] !== undefined);
    if (!has) return null;
    return h("div", { class: "hour-row" }, h("span", { class: "hour-label small muted" }, label),
      hours.map((x) => {
        const v = x[key];
        const f = x.minutes && v !== null && v !== undefined ? Math.min(1, v / (top || 1)) : null;
        return h("span", { class: "hour-cell" + (f === null ? " none" : ""), style: f === null ? null : "--f:" + f.toFixed(2),
          title: x.hour + ":00 · " + (f === null ? "no readings" : fmt(v) + " on average over " + x.minutes + " min") });
      }));
  };
  return h("div", {},
    head,
    h("p", { class: "muted small" }, "Solid lines are the peaks, dashed the averages, each point " + (o.step_s >= 3600 ? Math.round(o.step_s / 360) / 10 + " h" : Math.round(o.step_s / 60) + " min") + ". Forge keeps 30 days."),
    h("div", { class: "grid tiles" },
      peakTile("CPU", "cpu", pct),
      peakTile("RAM", "ram_mb", (v) => gb(v), o.ram_total_mb && gb(o.ram_total_mb) + " GB"),
      peakTile("VRAM", "vram_mb", (v) => gb(v), o.vram_total_mb && gb(o.vram_total_mb) + " GB"),
      peakTile("GPU busy", "gpu", pct),
      peakTile("GPU power", "power_w", (v) => Math.round(v) + " W"),
      peakTile("download", "down_kbps", rate)),
    h("div", { class: "grid charts", style: "margin-top:12px" },
      card("CPU", chart([{ label: "Peak", color: COLORS.a, values: line("cpu_max") }, { label: "Average", color: COLORS.a, dash: true, values: line("cpu_avg") }], 100, pct, { legend: "peak", labels })),
      card("RAM", chart([{ label: "Peak", color: COLORS.a, values: line("ram_max_mb") }, { label: "Average", color: COLORS.a, dash: true, values: line("ram_avg_mb") },
        { label: "Models", color: COLORS.b, values: line("models_max_mb") }, { label: "Forge", color: COLORS.c, values: line("forge_max_mb") }], o.ram_total_mb, mb, { legend: "peak", labels })),
      o.vram_total_mb && card("VRAM, " + gpuName, chart([{ label: "Peak", color: COLORS.a, values: line("vram_max_mb") }, { label: "Average", color: COLORS.a, dash: true, values: line("vram_avg_mb") }], o.vram_total_mb, mb, { legend: "peak", labels })),
      pk.power_w && card("GPU power", chart([{ label: "Average", color: COLORS.a, values: line("power_avg_w") }], 0, (v) => Math.round(v) + " W", { legend: "peak", labels })),
      pk.gpu && card("GPU busy", chart([{ label: "Peak", color: COLORS.b, values: line("gpu_max") }, { label: "Average", color: COLORS.b, dash: true, values: line("gpu_avg") }], 100, pct, { legend: "peak", labels })),
      card("Network", chart([{ label: "Down", color: COLORS.b, values: line("down_max_kbps") }, { label: "Up", color: COLORS.d, values: line("up_max_kbps") }], 0, rate, { legend: "peak", labels })),
      card("Tasks running", chart([{ label: "Most at once", color: COLORS.c, values: line("tasks") }], 2, (v) => String(Math.round(v)), { legend: "peak", labels })),
      searchesCard(searches, (o.step_s >= 3600 ? Math.round(o.step_s / 360) / 10 + " h" : Math.round(o.step_s / 60) + " min"), labels)),
    h("h3", {}, "Busiest hours of the day"),
    h("p", { class: "muted small" }, "The average for each hour of the day over the " + USAGE_RANGES.find((r) => r[0] === usageRange)[1] + ", in your time. Darker is busier; point at a square for the number."),
    h("div", { class: "card hours" },
      h("div", { class: "hour-row" }, h("span", { class: "hour-label" }), hours.map((x) => h("span", { class: "hour-cell head small muted" }, x.hour % 3 === 0 ? String(x.hour) : ""))),
      strip("CPU", "cpu", 100, pct),
      strip("GPU", "gpu", 100, pct),
      strip("RAM", "ram_mb", o.ram_total_mb, (v) => gb(v) + " GB"),
      strip("VRAM", "vram_mb", o.vram_total_mb, (v) => gb(v) + " GB")));
}

// The recent charts: 10 minutes to 2 hours of the 2-second readings.
const RECENT_RANGES = [[10, "10 min"], [20, "20 min"], [30, "30 min"], [60, "1 hour"], [120, "2 hours"]];
let recentMinutes = 10;
try { recentMinutes = Number(localStorage.getItem("forge-recent-minutes")) || 10; } catch (e) { /* private window */ }
// Today's AI use for the tile, fetched every 30 s rather than every 2 s.
let aiTodayCache = null;
async function aiToday() {
  if (!aiTodayCache || Date.now() - aiTodayCache.got > 30000) {
    aiTodayCache = { got: Date.now(), data: await api("GET", "/api/ai-use?range=today").catch(() => null) };
  }
  return aiTodayCache.data;
}
function hm(secs) {
  const m = Math.round(secs / 60);
  return m < 60 ? m + " min" : Math.floor(m / 60) + " h " + (m % 60) + " min";
}
function aiMoney(v, cur) {
  if (v === null || v === undefined || v === 0) return "–";
  return v < 1 ? (v * 100).toFixed(v < 0.1 ? 1 : 0) + "c" : "$" + v.toFixed(2) + (cur ? " " + cur : "");
}

// Commands tasks started in the background (builds, test runs, servers),
// with a Stop button for each one still running.
const BG_STATE = { running: "Running", finished: "Finished", failed: "Failed", stopped: "Stopped" };
function secsText(s) { return s < 90 ? s + " s" : hm(s); }
function backgroundCard(list) {
  if (!list || !list.length) return null;
  const running = list.filter((j) => j.state === "running").length;
  return h("div", { class: "card", style: "margin-top:12px" },
    h("div", { class: "row spread" }, h("h3", { style: "margin-top:0" }, "Running commands"), running ? h("span", { class: "muted small" }, running + " running") : ""),
    h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Command"), h("th", {}, "Task"), h("th", {}, "State"), h("th", { class: "num" }, "Time"), h("th", {}, "")),
      list.map((j) => h("tr", {},
        h("td", {}, h("code", {}, "#" + j.id + " " + j.command), j.contained ? h("span", { class: "muted small" }, " in its container") : ""),
        h("td", {}, j.task_id ? h("a", { href: "#/tasks/" + j.task_id }, j.task_title || "Task " + j.task_id) : "–"),
        h("td", { title: j.stopped_why || "" }, BG_STATE[j.state] || j.state, j.ended ? h("span", { class: "muted small" }, " " + ago(j.ended)) : ""),
        h("td", { class: "num" }, secsText(j.seconds)),
        h("td", {}, j.state === "running" ? h("button", { class: "small", onclick: async () => {
          try { await api("POST", "/api/commands/background/" + j.id + "/stop"); toast("Stopped command #" + j.id); render(); } catch (e) { toast(e.message, true); }
        } }, "Stop") : ""))))),
    h("p", { class: "muted small", style: "margin-bottom:0" }, "A task starts these with run_command in the background and keeps working; the output goes back to the task when it ends. Stop ends the command and the programs it started. Commands also stop when their task's run ends, and after an hour."));
}

// When Ollama lets an idle model go, in words. Ollama keeps a model loaded
// for a while after its last ask (5 minutes unless the app asked for more),
// and a keep-alive of "forever" shows as a date centuries ahead.
function freesIn(expiresAt, nowMs) {
  if (!expiresAt) return "Loaded, idle";
  const s = (new Date(expiresAt).getTime() - (nowMs === undefined ? Date.now() : nowMs)) / 1000;
  if (Number.isNaN(s)) return "Loaded, idle";
  if (s > 86400) return "Loaded, idle — stays until freed";
  if (s < 60) return "Loaded, idle — frees in under a minute";
  if (s < 3600) return "Loaded, idle — frees in " + Math.round(s / 60) + " min";
  return "Loaded, idle — frees in " + Math.floor(s / 3600) + " h " + Math.round((s % 3600) / 60) + " min";
}

// Using the GPU right now: who is at work, apps connected but idle, models
// that only sit loaded (with a button to let them go), and VRAM other
// programs hold.
function gpuNowCard(list) {
  if (!list || !list.length) return null;
  const working = list.filter((g) => g.state === "working" || !g.state);
  const who = (g) => g.name
    ? h("span", { class: "who" }, g.color ? h("i", { style: "background:" + g.color }) : "", g.name)
    : h("span", { class: "muted" }, g.state === "unnamed" ? "Other programs" : "Nobody");
  const state = (g) => {
    if (g.state === "idle") return h("span", { class: "muted" }, "Connected, idle" + (g.last_work ? " — last work " + ago(g.last_work) : ""));
    if (g.state === "loaded") return h("span", { class: "muted" }, freesIn(g.expires_at));
    if (g.state === "program") return h("span", { class: "muted" }, "Holds VRAM");
    if (g.state === "unnamed") return h("span", { class: "muted" }, "Hold VRAM; Windows doesn't say which");
    return g.since ? "Working, since " + ago(g.since) : "Working";
  };
  const model = (g) => {
    if (g.state === "program" || g.state === "unnamed") return h("span", { class: "muted" }, "not an Ollama model");
    if (!g.model) return h("span", { class: "muted" }, g.state === "idle" ? "none loaded" : "not known");
    return [g.model, g.where ? h("span", { class: "muted small" }, " " + g.where) : ""];
  };
  const free = (g) => g.state === "loaded" && g.can_free
    ? h("button", { class: "small", title: "Unload " + g.model + " from Ollama now. The next app that asks for it loads it again.", onclick: async (ev) => {
      ev.stopPropagation();
      ev.target.disabled = true;
      try {
        await api("POST", "/api/resources/free-model", { backend: g.where, model: g.model });
        toast("Unloaded " + g.model + ".");
        render();
      } catch (e) { ev.target.disabled = false; handleError(e); }
    } }, "Free memory")
    : "";
  return h("div", { class: "card", style: "margin-top:12px" },
    h("h3", { style: "margin-top:0" }, "Using the GPU right now"),
    working.length ? "" : h("p", { class: "muted small" }, "Nothing is at work on the GPU this moment. What is below only holds memory."),
    h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Who"), h("th", {}, "Model"), h("th", {}, "State"), h("th", { class: "num" }, "VRAM"), h("th", {}, "")),
      list.map((g) => h("tr", g.task_id ? { class: "clickable", onclick: () => (location.hash = "#/tasks/" + g.task_id) } : {},
        h("td", {}, who(g), g.detail ? h("span", { class: "muted small" }, " " + g.detail) : ""),
        h("td", {}, model(g)),
        h("td", {}, state(g)),
        h("td", { class: "num" }, g.vram_mb != null ? mb(g.vram_mb) : "–"),
        h("td", {}, free(g)))))),
    h("p", { class: "muted small", style: "margin-bottom:0" }, "Every app's use is on the ", h("a", { href: "#/ai-use" }, "AI use"), " tab. An app counts as working while it asks a model for something; one that only stays connected is idle. A loaded model holds VRAM but does no work, and Ollama lets it go by itself when its time runs out."));
}

async function system() {
  const [d, spend, aside, today, bg, ws] = await Promise.all([api("GET", "/api/resources?minutes=" + recentMinutes), api("GET", "/api/spend"), api("GET", "/api/step-aside"), aiToday(),
    api("GET", "/api/commands/background").catch(() => ({ commands: [] })), api("GET", "/api/web-searches").catch(() => null)]);
  const r = d.now;
  const lim = d.limits;
  const hist = d.history || [];
  if (!r) return h("div", {}, h("h1", {}, "This PC"), empty("The first reading comes a few seconds after Forge starts."));
  const g = biggestGpu(r);
  const col = (k) => hist.map((x) => x[k]);
  const until = hist.length ? hist[hist.length - 1].at : new Date().toISOString();
  const t0 = new Date(d.since).getTime(), span = Math.max(1, new Date(until).getTime() - t0);
  const marks = (d.marks || []).map((m) => ({ f: (new Date(m.at).getTime() - t0) / span, title: m.words + ", " + new Date(m.at).toLocaleTimeString() + ": " + m.summary })).filter((m) => m.f >= 0 && m.f <= 1);
  // Each chart gets its own band: one element can't sit in two places.
  const recentOpts = { marks, labels: [new Date(d.since).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }), "now"] };
  Object.defineProperty(recentOpts, "band", { get: () => whoBand(d.who, d.since, until) });
  const tile = (name, value, sub) => h("div", { class: "card tile" },
    h("div", { class: "muted small" }, name), h("div", { class: "big" }, value), h("div", { class: "muted small" }, sub || ""));
  return h("div", {},
    h("h1", {}, "This PC"),
    h("p", { class: "muted" }, "What this PC is doing now, over the last 10 minutes to 2 hours and over up to 30 days (with its peaks and busiest hours), what Forge itself uses, and the limits Forge keeps to. A task waits rather than start when starting it would cross a limit."),
    h("div", { class: "grid tiles" },
      tile("CPU, whole PC", Math.round(r.cpu_percent) + "%", "Forge " + r.forge.cpu_percent.toFixed(1) + "% · models " + r.model_server.cpu_percent.toFixed(1) + "%"),
      tile("RAM, whole PC", gb(r.ram_used_mb) + " / " + gb(r.ram_total_mb) + " GB", "Forge " + mb(r.forge.ram_mb) + " · models " + mb(r.model_server.ram_mb)),
      g ? tile("VRAM, " + g.name.replace("NVIDIA GeForce ", ""), gb(g.vram_used_mb) + " / " + gb(g.vram_total_mb) + " GB",
        [g.util_percent !== null && g.util_percent !== undefined && "busy " + g.util_percent + "%", g.temperature_c && g.temperature_c + " °C", g.power_w && Math.round(g.power_w) + " W"].filter(Boolean).join(" · "))
        : tile("GPU", "No reading", "No NVIDIA GPU was found"),
      tile("Network, whole PC", "↓ " + rate(r.net_down_kbps), "↑ " + rate(r.net_up_kbps)),
      tile("Cloud spend this month", "$" + spend.summary.month_usd.toFixed(2) + " / $" + spend.summary.monthly_cap_usd.toFixed(0),
        spend.backend ? "today $" + spend.summary.today_usd.toFixed(2) + " · at most $" + spend.summary.task_cap_usd.toFixed(2) + " a task" : "no cloud backend set"),
      ws && h("a", { class: "card tile clickable", href: "#/health", style: "text-decoration:none;color:inherit" },
        h("div", { class: "muted small" }, "Web searches, last 24 h"),
        h("div", { class: "big" + (ws.summary.limits.per_day && ws.summary.paid_last_day >= ws.summary.limits.per_day ? " warn" : "") },
          ws.summary.paid_last_day + (ws.summary.limits.per_day ? " / " + ws.summary.limits.per_day : "")),
        h("div", { class: "muted small" }, "paid (Brave) searches · " + searchesToday(ws).cached + " answered from the cache today")),
      tile("Free disk", r.disk_free_mb === null || r.disk_free_mb === undefined ? "–" : gb(r.disk_free_mb) + " GB", "where Forge keeps its data"),
      today && h("a", { class: "card tile clickable", href: "#/ai-use", style: "text-decoration:none;color:inherit" },
        h("div", { class: "muted small" }, "AI use today, every app"), h("div", { class: "big" }, hm(today.total.seconds)),
        h("div", { class: "muted small" }, today.total.apps + (today.total.apps === 1 ? " app" : " apps") + " · " + (today.total.wh / 1000).toFixed(2) + " kWh · " + aiMoney(today.total.cost, today.currency)
          + (today.total.problems ? " · " : ""), today.total.problems ? h("span", { class: "bad-text" }, today.total.problems + (today.total.problems === 1 ? " problem" : " problems")) : ""))),
    aside.now && h("div", { class: "banner aside", style: "margin-top:12px" }, "Forge is stepping aside: " + aside.now + "."),
    gpuNowCard(d.gpu_now),
    backgroundCard(bg.commands),
    h("div", { class: "row spread", style: "margin-top:8px" }, h("h2", {}, "Recent use"),
      h("div", { class: "chip-row", style: "margin-top:0" }, RECENT_RANGES.map(([m, label]) =>
        h("button", { class: "small" + (m === recentMinutes ? " primary" : ""), onclick: () => {
          recentMinutes = m; try { localStorage.setItem("forge-recent-minutes", String(m)); } catch (e) { /* fine */ }
          render();
        } }, label)))),
    h("p", { class: "muted small" }, "The last " + RECENT_RANGES.find((x) => x[0] === recentMinutes)[1] + ", a reading every 2 seconds" + (recentMinutes > 10 ? " (the highest in each step, so peaks still show)" : "") + ". The coloured lanes under a chart are the apps using models; a red line is a problem.",
      d.who.length ? [" ", whoKey(d.who)] : ""),
    h("div", { class: "grid charts" },
      g && hist.some((x) => x.gpu_util !== null && x.gpu_util !== undefined) && h("div", { class: "card" }, h("h3", {}, "GPU busy"),
        chart([{ label: "Busy", color: COLORS.b, values: col("gpu_util") }], 100, (v) => Math.round(v) + "%", recentOpts)),
      g && hist.some((x) => x.power_w !== null && x.power_w !== undefined) && h("div", { class: "card" }, h("h3", {}, "GPU power"),
        chart([{ label: "Power", color: COLORS.a, values: col("power_w") }], 0, (v) => Math.round(v) + " W", recentOpts)),
      g && h("div", { class: "card" }, h("h3", {}, "VRAM"), chart([{ label: "Used", color: COLORS.a, values: col("vram_used_mb") }], g.vram_total_mb, mb, recentOpts)),
      h("div", { class: "card" }, h("h3", {}, "CPU"), chart([{ label: "PC", color: COLORS.a, values: col("cpu") }], 100, (v) => Math.round(v) + "%", recentOpts)),
      h("div", { class: "card" }, h("h3", {}, "RAM"), chart([
        { label: "PC", color: COLORS.a, values: col("ram_used_mb") },
        { label: "Models", color: COLORS.b, values: col("model_ram_mb") },
        { label: "Forge", color: COLORS.c, values: col("forge_ram_mb") }], r.ram_total_mb, mb)),
      h("div", { class: "card" }, h("h3", {}, "Network"), chart([
        { label: "Down", color: COLORS.b, values: col("net_down_kbps") },
        { label: "Up", color: COLORS.d, values: col("net_up_kbps") }], 0, rate)),
      h("div", { class: "card" }, h("h3", {}, "Tasks running"),
        chart([{ label: "Most at once", color: COLORS.c, values: d.tasks_going || [] }], 2, (v) => String(Math.round(v)), { labels: recentOpts.labels, legend: "peak" })),
      searchesCard(d.searches || [], "minute", recentOpts.labels)),
    await usageOverTime(g),
    h("h2", {}, "Running tasks"),
    d.running.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Task"), h("th", {}, "Model"), h("th", { class: "num" }, "VRAM"), h("th", { class: "num" }, "RAM"), h("th", { class: "num" }, "Downloaded"), h("th", {}, "Started")),
      d.running.map((t) => h("tr", { class: "clickable", onclick: () => (location.hash = "#/tasks/" + t.task_id) },
        h("td", {}, "#" + t.task_id + " " + t.title), h("td", {}, t.model, h("div", { class: "muted small" }, t.backend)),
        h("td", { class: "num" }, mb(t.vram_mb)), h("td", { class: "num" }, mb(t.ram_mb)),
        h("td", { class: "num" }, t.web_mb.toFixed(1) + " / " + lim.max_web_mb_per_task + " MB"), h("td", {}, ago(t.started_at))))))
      : empty("Nothing is running."),
    h("h2", {}, "Waiting to start"),
    d.waiting.length ? d.waiting.map((w) => h("div", { class: "card clickable attention", onclick: () => (location.hash = "#/tasks/" + w.task_id) },
      h("strong", {}, "#" + w.task_id + " " + w.title), h("div", { class: "muted" }, w.why)))
      : empty("No task is held back by a limit."),
    h("h2", {}, "Other programs"),
    h("p", { class: "muted small" }, aside.enabled
      ? "Forge steps aside, starting nothing new and pausing running tasks, while a full-screen game or app runs, while other programs keep the CPU or GPU busy, or while a program on your list is open."
      : "Stepping aside is turned off ([limits] step_aside = false)."),
    asideTime(aside),
    stepAsideTable(aside),
    h("h2", {}, "Models loaded now"),
    d.loaded_models.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Model"), h("th", {}, "Where"), h("th", { class: "num" }, "VRAM"), h("th", { class: "num" }, "RAM (spilled)")),
      d.loaded_models.map((m) => h("tr", {}, h("td", {}, m.model), h("td", {}, m.backend), h("td", { class: "num" }, mb(m.vram_mb)),
        h("td", { class: "num" + (m.ram_mb > 0 ? " warn" : "") }, mb(m.ram_mb))))))
      : empty("No model is loaded on this PC."),
    h("h2", {}, "Limits"),
    h("p", { class: "muted small" }, "Change these under [limits] in forge.toml, then restart Forge."),
    h("div", { class: "table-wrap" }, h("table", {},
      [["Tasks running at once", lim.max_running],
       ["VRAM kept free", mb(lim.vram_reserve_mb)],
       ["Let models spill into RAM", lim.allow_cpu_offload ? "yes" : "no"],
       ["RAM kept free", mb(lim.min_free_ram_mb)],
       ["Start no task above CPU", lim.max_cpu_percent + "%"],
       ["Start no task above GPU heat", lim.max_gpu_temp_c + " °C"],
       ["Disk kept free", mb(lim.min_free_disk_mb)],
       ["Longest a task may work", lim.max_task_minutes + " minutes (waiting for you does not count)"],
       ["Most a task may download", lim.max_web_mb_per_task + " MB"],
       ["Schedules fire at most every", lim.min_schedule_minutes + " minutes"],
       ["Service log started afresh at", lim.max_log_mb + " MB"],
       ["PC readings during runs kept for", lim.keep_samples_days ? lim.keep_samples_days + " days" : "good"],
       ["Finished task worktrees removed after", lim.keep_worktrees_days ? lim.keep_worktrees_days + " days" : "never"],
       ["Cloud spend each month at most", "$" + spend.summary.monthly_cap_usd.toFixed(2)],
       ["Cloud spend per task at most", "$" + spend.summary.task_cap_usd.toFixed(2)],
       ["Step aside when other programs use more CPU than", lim.max_other_cpu_percent + "%"],
       ["Step aside when the GPU is busy (not with Forge) above", lim.max_other_gpu_percent + "%"],
       ["Step aside when other programs hold more VRAM than", mb(lim.max_other_vram_mb)],
       ["Step aside on battery (laptops)", lim.step_aside_on_battery ? "yes" : "no"],
       ["\"When I'm away\" tasks start after", lim.away_minutes + " min without keyboard or mouse"],
       ["Unload models while stepping aside", lim.unload_when_stepping_aside ? "yes" : "no"],
       ["Send to the cloud after", spend.backend && spend.escalate_after_handbacks ? spend.escalate_after_handbacks + " hand-backs" : "never by itself"]]
        .map(([k, v]) => h("tr", {}, h("td", {}, k), h("td", { class: "num" }, v))))));
}

// Web searches over a chart's range: paid (Brave), free, answered from
// the cache, in slots of `per` ("minute", "15 min", "1 h").
function searchesCard(slots, per, labels) {
  const sum = (k) => slots.reduce((a, x) => a + x[k], 0);
  const total = sum("paid") + sum("free") + sum("cached") + sum("refused");
  return h("div", { class: "card" },
    h("h3", {}, "Web searches"),
    total ? chart([
      { label: "Paid (Brave)", color: COLORS.a, values: slots.map((x) => x.paid) },
      { label: "Free", color: COLORS.b, values: slots.map((x) => x.free) },
      { label: "From the cache", color: COLORS.c, values: slots.map((x) => x.cached) },
      { label: "Stopped", color: COLORS.d, values: slots.map((x) => x.refused) }], 2, (v) => Math.round(v) + " per " + per, { labels, legend: "peak" })
      : h("p", { class: "muted small" }, "No web searches in this range."),
    total ? h("div", { class: "muted small" }, sum("paid") + " paid · " + sum("free") + " free · " + sum("cached") + " from the cache"
      + (sum("refused") ? " · " + sum("refused") + " stopped by a limit" : "")) : "");
}

// ---------- Web searches ----------
// How many searches Forge made (paid Brave ones, free ones, answered from
// the cache, stopped by a budget), the questions that searched most, and
// the limits, which you can change here.
function searchesToday(ws) {
  return ws.summary.days[ws.summary.days.length - 1] || { paid: 0, free: 0, cached: 0, refused: 0 };
}

function webSearchesSection(ws) {
  const s = ws.summary, lim = s.limits, days = s.days;
  const top = Math.max(1, ...days.map((d) => d.paid + d.free + d.cached + d.refused));
  const bar = (n, color, title) => n ? h("div", { title: title + ": " + n, style: "background:" + color + ";height:" + Math.max(2, Math.round(n / top * 80)) + "px" }) : "";
  const chartEl = h("div", { class: "row", style: "align-items:flex-end;gap:4px;height:100px;margin:8px 0" },
    days.map((d) => h("div", { style: "flex:1;display:flex;flex-direction:column-reverse;min-width:14px", title: d.day },
      bar(d.paid, COLORS.a, "Paid (Brave)"), bar(d.free, COLORS.b, "Free search"), bar(d.cached, COLORS.c, "From the cache"), bar(d.refused, COLORS.d, "Stopped by a budget"))));
  const labels = h("div", { class: "row spread muted small" }, h("span", {}, days[0] ? days[0].day.slice(5) : ""), h("span", {}, "today"));
  const key = h("div", { class: "chip-row muted small" },
    [[COLORS.a, "Paid (Brave)"], [COLORS.b, "Free search"], [COLORS.c, "From the cache"], [COLORS.d, "Stopped by a budget"]].map(([c, t]) =>
      h("span", {}, h("span", { style: "display:inline-block;width:10px;height:10px;margin-right:4px;background:" + c }), t)));
  const num = (v) => h("input", { type: "number", min: "0", max: "10000", value: String(v), style: "width:80px" });
  const f = { per_task: num(lim.per_task), per_question: num(lim.per_question), per_day: num(lim.per_day), cache_hours: num(lim.cache_hours) };
  const save = h("button", { class: "primary", onclick: async () => {
    const body = {};
    for (const k of Object.keys(f)) body[k] = Math.max(0, parseInt(f[k].value, 10) || 0);
    try { await api("POST", "/api/web-searches/limits", body); toast("Web search limits saved."); render(); } catch (e) { toast(e.message, true); }
  } }, "Save");
  const reset = h("button", { onclick: () => { for (const k of Object.keys(f)) f[k].value = String(ws.defaults[k]); } }, "Defaults");
  const row = (label, input, note) => h("tr", {}, h("td", {}, label), h("td", {}, input), h("td", { class: "muted small" }, note));
  return h("div", { id: "web-searches" },
    h("h2", {}, "Web searches"),
    h("p", { class: "muted small" }, "Every web search Forge's tasks and Noticed make, over the last 14 days. "
      + (ws.provider === "brave" ? "Paid searches go to Brave with your key; " : "Searches go to " + ws.provider + "; ")
      + "the same words within the cache time are answered from the cache, and so is a near repeat inside one question."),
    chartEl, labels, key,
    s.top_last_day.length ? h("div", { class: "table-wrap", style: "margin-top:8px" }, h("table", {},
      h("tr", {}, h("th", {}, "Searched most in the last 24 h"), h("th", { class: "num" }, "Sent"), h("th", { class: "num" }, "From cache"), h("th", { class: "num" }, "Stopped")),
      s.top_last_day.map((t) => h("tr", { class: "clickable", onclick: () => (location.hash = "#/tasks/" + t.task_id) },
        h("td", {}, "#" + t.task_id + " " + (t.title || "")), h("td", { class: "num" + (lim.per_question && t.sent >= lim.per_question ? " warn" : "") }, String(t.sent)),
        h("td", { class: "num" }, String(t.cached)), h("td", { class: "num" }, String(t.refused))))))
      : empty("No task searched the web in the last 24 hours."),
    h("h3", {}, "Search limits"),
    h("div", { class: "table-wrap" }, h("table", {},
      row("Most searches in one task", f.per_task, "One research pair turn is a task. Past it, the model is told to use what it found."),
      row("Most searches in one question", f.per_question, "A task with all its steps, or a research pair with all its turns."),
      row("Most paid searches in any 24 hours", f.per_day, "Past it, searches use the free search instead (Noticed's news searches skip). Counts Noticed's news searches too."),
      row("Reuse results for the same words for", h("span", { style: "white-space:nowrap" }, f.cache_hours, " hours"), "0 turns the cache off."))),
    h("p", { class: "muted small" }, "0 means no limit."),
    h("div", { class: "row" }, save, reset));
}

// "Forge waited 6 h today: the GPU busy 4 h, a full-screen app 2 h", with
// the programs behind it and a way to stop stepping aside for one.
function hoursMins(secs) {
  const m = Math.round(secs / 60);
  if (m < 60) return m + " min";
  const hr = Math.floor(m / 60), rest = m % 60;
  return hr + " h" + (rest ? " " + rest + " min" : "");
}
function asideTime(aside) {
  const t = aside.time;
  if (!t) return null;
  const never = aside.never || [];
  const saveNever = (next, msg) => act(() => api("POST", "/api/step-aside/never", { list: next }), msg);
  const line = (label, s) => s.seconds < 60 ? h("div", { class: "muted small" }, label + ": Forge did not step aside.")
    : h("div", { class: "aside-line" },
      h("strong", {}, label + ": stepped aside " + hoursMins(s.seconds)),
      s.work_seconds >= 60 ? h("span", { class: "warn-text" }, ", " + hoursMins(s.work_seconds) + " of it with work waiting") : h("span", { class: "muted" }, ", with no work waiting"),
      h("div", { class: "aside-bar", title: "By reason" }, s.by_kind.map((k, i) => h("i", { class: "k" + (i % 5), style: "width:" + (100 * k.seconds / s.seconds).toFixed(1) + "%", title: k.label + ": " + hoursMins(k.seconds) }))),
      h("div", { class: "muted small" }, s.by_kind.map((k, i) => h("span", { class: "aside-key" }, h("i", { class: "k" + (i % 5) }), k.label + " " + hoursMins(k.seconds)))));
  const progs = t.week.programs.filter((p) => p.seconds >= 60);
  return h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, "Time spent stepping aside"),
    line("Today", t.today), line("Last 7 days", t.week),
    progs.length ? h("div", { class: "table-wrap", style: "margin-top:8px" }, h("table", { class: "small" },
      h("tr", {}, h("th", {}, "Because of"), h("th", { class: "num" }, "Last 7 days"), h("th", { class: "num" }, "Work waited"), h("th", {})),
      progs.map((p) => h("tr", {}, h("td", {}, p.name), h("td", { class: "num" }, hoursMins(p.seconds)), h("td", { class: "num" }, hoursMins(p.work_seconds)),
        h("td", {}, never.some((n) => n.toLowerCase() === p.name.toLowerCase()) ? h("span", { class: "muted" }, "not any more")
          : h("button", { class: "small", title: "Carry on working while " + p.name + " runs, even full screen", onclick: saveNever(never.concat([p.name]), "Forge no longer steps aside for " + p.name) }, "Don't step aside for this")))))) : null,
    (never.length || (aside.never_from_config || []).length) ? h("div", { style: "margin-top:8px" },
      h("span", { class: "muted small" }, "Never steps aside for: "),
      (aside.never_from_config || []).map((n) => h("span", { class: "pill chip" }, n)),
      never.map((n) => h("span", { class: "pill chip" }, n, " ", h("button", { class: "link", title: "Step aside for it again", onclick: saveNever(never.filter((x) => x !== n), "Forge steps aside for " + n + " again") }, "×")))) : null);
}

// Who uses the graphics card most, Forge and its model server included,
// from Windows' own counters (the ones Task Manager shows).
function gpuUsersLines(u) {
  if (!u) return null;
  const gpu = u.gpu.filter((a) => a.gpu_percent >= 1).slice(0, 3);
  const vram = u.vram.filter((a) => a.vram_mb >= 256).slice(0, 3);
  if (!gpu.length && !vram.length) return null;
  return h("div", { class: "muted small", style: "margin-bottom:6px" },
    gpu.length ? h("div", {}, "Using the graphics card most: " + gpu.map((a) => a.name + " " + a.gpu_percent.toFixed(0) + "%").join(" · ")) : null,
    vram.length ? h("div", {}, "Holding the most graphics memory: " + vram.map((a) => a.name + " " + mb(a.vram_mb)).join(" · ")) : null);
}

function stepAsideTable(aside) {
  const list = aside.list || [];
  const save = (next) => act(() => api("POST", "/api/step-aside", { list: next }), "Saved");
  const listed = (name) => list.concat(aside.from_config || []).some((n) => n.toLowerCase() === name.toLowerCase());
  const o = aside.others;
  const add = h("input", { "data-keep": "aside-add", placeholder: "A program's name, e.g. obs64 or Resolve" });
  return h("div", {},
    o && h("div", { class: "muted small", style: "margin-bottom:6px" },
      "All other programs: CPU " + o.cpu_percent.toFixed(0) + "% · RAM " + mb(o.ram_mb) + (o.vram_mb != null ? " · VRAM " + mb(o.vram_mb) : "") + (o.fullscreen ? " · " + o.fullscreen + " is open" : "")),
    o && gpuUsersLines(o.gpu_users),
    o && o.top.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Program"), h("th", { class: "num" }, "CPU"), h("th", { class: "num" }, "RAM"), h("th", { class: "num" }, "VRAM"), h("th", {}, "")),
      o.top.map((a) => h("tr", {},
        h("td", {}, a.name, a.processes > 1 ? h("span", { class: "muted small" }, " ×" + a.processes) : ""),
        h("td", { class: "num" }, a.cpu_percent.toFixed(1) + "%"), h("td", { class: "num" }, mb(a.ram_mb)), h("td", { class: "num" }, mb(a.vram_mb)),
        h("td", {}, listed(a.name) ? h("span", { class: "pill active" }, "steps aside") :
          h("span", { class: "row" }, h("button", { class: "small", onclick: save(list.concat([a.name])) }, "Always step aside"),
            h("button", { class: "small", title: "Carry on working while it runs, even full screen", onclick: act(() => api("POST", "/api/step-aside/never", { list: (aside.never || []).concat([a.name]) }), "Forge no longer steps aside for " + a.name) }, "Never")))))))
      : empty("No readings of other programs yet."),
    h("div", { class: "card" },
      h("h3", {}, "Always step aside for"),
      (aside.from_config || []).length ? h("div", { class: "muted small" }, "From forge.toml: " + aside.from_config.join(", ")) : "",
      list.length ? h("div", { class: "row", style: "margin:8px 0" }, list.map((n) =>
        h("span", { class: "pill chip" }, n, " ", h("button", { class: "link", title: "Remove", onclick: save(list.filter((x) => x !== n)) }, "×"))))
        : h("div", { class: "muted small", style: "margin:8px 0" }, "No programs yet. Add one here or from the table above."),
      h("div", { class: "row" }, h("div", { class: "grow" }, add),
        h("button", { onclick: act(async () => {
          if (!add.value.trim()) throw new Error("Type a program's name first.");
          const r = await api("POST", "/api/step-aside", { list: list.concat([add.value.trim()]) });
          add.value = "";
          return r;
        }, "Added") }, "Add"))));
}

// ---------- Health ----------

// A few plain numbers on how Forge is doing: this week against last week
// and release against release, which tools get used and why others don't,
// and how notifications land. "Copy for Claude" gives the same as Markdown.
const HEALTH_TOP = ["checked_pass", "wait_longest", "approvals_yes", "tool_errors"];
const REASON_WORDS = { used: "Used", not_set_up: "Not set up", never_offered: "Never offered", offered_but_skipped: "Offered, skipped", failing: "Mostly failing", some_fail: "Some fail", made_up: "Not a Forge tool" };
// The span the tool table covers: week, month or version.
let healthToolRange = "month";
const TOOL_RANGES = [["week", "Last 7 days"], ["month", "Last 30 days"], ["version", "Since this version"]];
function healthValue(n) {
  if (!n || n.value === null || n.value === undefined) return "–";
  return n.unit === "%" ? n.value + "%" : n.unit === "$" ? "$" + n.value.toFixed(2) : n.unit ? n.value + " " + n.unit : String(n.value);
}
// An arrow for a change, green when it is good news.
function healthArrow(now, before) {
  if (!now || !before || now.value == null || before.value == null || now.value === before.value) return null;
  const up = now.value > before.value;
  const good = up === now.higher_is_better;
  const diff = Math.round(Math.abs(now.value - before.value) * 10) / 10;
  return h("span", { class: "small " + (good ? "ok-text" : "bad-text"), title: "Against the 7 days before" }, (up ? " ▲ " : " ▼ ") + diff);
}
async function health() {
  const [r, ws, tu] = await Promise.all([api("GET", "/api/health-report"), api("GET", "/api/web-searches").catch(() => null),
    api("GET", "/api/tool-use?range=" + healthToolRange).catch(() => null)]);
  const rep = r.report;
  const now = rep.this_week.numbers, before = rep.last_week.numbers;
  const find = (list, k) => list.find((n) => n.key === k);
  const copy = async () => {
    try { await navigator.clipboard.writeText(r.markdown); toast("Copied. Paste it into a chat with Claude."); } catch { toast("Your browser would not copy it", true); }
  };
  const tiles = h("div", { class: "health-tiles" }, HEALTH_TOP.map((k) => {
    const n = find(now, k);
    return h("div", { class: "health-tile" }, h("span", { class: "muted small" }, n.label),
      h("b", {}, healthValue(n), healthArrow(n, find(before, k))), n.of && h("span", { class: "muted small" }, n.of));
  }));
  const cols = [rep.this_week, rep.last_week, ...rep.releases];
  const table = h("table", { class: "health-table" },
    h("thead", {}, h("tr", {}, h("th", {}, "Number"), cols.map((c, i) => h("th", {}, i > 1 ? "Forge " + c.label : c.label)))),
    h("tbody", {}, now.map((n, i) => h("tr", {}, h("td", {}, n.label),
      cols.map((c, j) => h("td", { class: "num" }, healthValue(c.numbers[i]), j === 0 ? healthArrow(c.numbers[i], before[i]) : null))))));
  const notices = rep.notices.length ? h("table", { class: "health-table" },
    h("thead", {}, h("tr", {}, h("th", {}, "Kind"), h("th", { class: "num" }, "Sent"), h("th", { class: "num" }, "Popped up"), h("th", { class: "num" }, "Didn't need"), h("th", { class: "num" }, "Unclear"))),
    h("tbody", {}, rep.notices.map((n) => h("tr", {}, h("td", {}, noticeTopicWords(n.topic)), h("td", { class: "num" }, n.sent), h("td", { class: "num" }, n.popped), h("td", { class: "num" }, n.not_needed || ""), h("td", { class: "num" }, n.unclear || "")))))
    : h("p", { class: "muted small" }, "No notifications in the last 30 days.");
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", { style: "margin:0" }, "Health"),
      h("button", { class: "primary", title: "The whole report as Markdown, to paste into a chat with Claude", onclick: copy }, "Copy for Claude")),
    h("p", { class: "muted small" }, "From Forge's own records of your tasks (bench runs left out). Forge " + rep.version + ". Claude Code can read the same report with the forge_health tool."),
    tiles,
    h("p", { class: "small" }, rep.this_week.runs + " runs in the last 7 days, " + rep.last_week.runs + " the week before." + (rep.bench ? " Last bench round: " + rep.bench[0] + " of " + rep.bench[1] + " passed." : "")),
    h("div", { class: "scroll-x deep-only" }, table),
    h("p", { class: "muted small simple-only" }, "Week by week and release by release: switch to Deep."),
    tu ? toolUseSection(tu) : h("p", { class: "muted small" }, "Tool use could not be read."),
    rep.pages.length ? h("p", { class: "small" }, h("b", {}, "Pages you opened: "), rep.pages.map(([p, n]) => p + " " + n).join(" · ")) : null,
    h("details", { class: "health-more" }, h("summary", {}, h("b", {}, "Notifications"), " · last 30 days"), notices),
    ws && webSearchesSection(ws));
}

// One line of what Forge sees for a tool: its reason, its most common
// error with a task that hit it, the last error's date and version, and
// why runs were offered it.
function toolSees(t) {
  const out = [];
  out.push(t.reason === "used" ? h("span", { class: "muted" }, "Used") : h("span", {}, h("b", {}, REASON_WORDS[t.reason] + ": "), t.why));
  if (t.top_error) {
    out.push(h("div", { class: "small" }, h("span", { class: "muted" }, "Most common error" + (t.top_error_count > 1 ? " (" + t.top_error_count + "×)" : "") + ": "),
      h("span", { class: "mono" }, t.top_error),
      t.top_error_task ? [" ", h("a", { href: "#/tasks/" + t.top_error_task }, "task #" + t.top_error_task)] : ""));
  }
  if (t.last_error_at) {
    out.push(h("div", { class: "small muted" }, "Last error " + ago(t.last_error_at) + (t.last_error_version ? " in Forge " + t.last_error_version : "")));
  }
  if (t.why_offered && t.why_offered.length && t.reason !== "used") {
    out.push(h("div", { class: "small muted" }, "Offered because: " + t.why_offered.map(([w, n]) => w + " (" + plural(n, "run") + ")").join("; ")));
  }
  if (t.repaired) out.push(h("div", { class: "small muted" }, "Forge put " + plural(t.repaired, "call") + " right"));
  return out;
}

// Auto / Always offer / Never offer for one tool.
function toolOfferPick(t, alwaysThere) {
  const opts = [["auto", "Auto"], ["always", "Always offer"]];
  if (!alwaysThere.includes(t.name)) opts.push(["never", "Never offer"]);
  const sel = select(opts, t.offer || "auto", { style: "min-width:8.5em", "aria-label": "Offer " + t.name, title: "Auto: the task's words decide. Always offer: every task sees it from the start. Never offer: tasks don't get it." });
  sel.addEventListener("change", act(() => api("POST", "/api/tool-offer", { name: t.name, offer: sel.value }), t.name + ": " + sel.options[sel.selectedIndex].text));
  return sel;
}

function toolUseSection(tu) {
  const u = tu.use;
  const forge = u.tools.filter((t) => t.reason !== "made_up");
  const madeUp = u.tools.filter((t) => t.reason === "made_up");
  const unused = forge.filter((t) => t.calls === 0).length;
  const failing = forge.filter((t) => t.reason === "failing" || t.reason === "some_fail").length;
  const range = select(TOOL_RANGES, healthToolRange, { style: "width:auto", "aria-label": "Span of the tool table" });
  range.addEventListener("change", () => { healthToolRange = range.value; render(); });
  const pct = (t) => t.error_pct ? " (" + t.error_pct + "%)" : "";
  const toolTable = (rows) => h("table", { class: "health-table" },
    h("thead", {}, h("tr", {}, h("th", {}, "Tool"), h("th", { class: "num" }, "Calls"), h("th", { class: "num", title: "The same error in one run counts once" }, "Errors"),
      h("th", { class: "num" }, "Runs offered it"), h("th", {}, "What Forge sees"), h("th", {}, "Offer"), h("th", {}, "Suggestion"))),
    h("tbody", {}, rows.map((t) => h("tr", {}, h("td", { class: "mono" }, t.name), h("td", { class: "num" }, t.calls),
      h("td", { class: "num" + (t.reason === "failing" || t.reason === "some_fail" ? " bad-text" : "") }, t.errors ? t.errors + pct(t) : ""),
      h("td", { class: "num" }, t.offered), h("td", {}, toolSees(t)), h("td", {}, toolOfferPick(t, tu.always_there || [])),
      h("td", { class: "small" }, t.suggest, t.link ? [" ", h("a", { href: t.link }, "Go there")] : "")))));
  // Tools that were used or offered first; the ones no task had wait below.
  const seen = forge.filter((t) => t.calls > 0 || t.offered > 0);
  const quiet = forge.filter((t) => t.calls === 0 && t.offered === 0);
  const table = h("div", {}, toolTable(seen),
    quiet.length ? h("details", { class: "health-more" },
      h("summary", {}, plural(quiet.length, "tool") + " no task had (" + quiet.filter((t) => t.reason === "not_set_up").length + " not set up)"),
      toolTable(quiet)) : null);
  const madeTable = madeUp.length ? h("div", {},
    h("h3", {}, "Names models made up"),
    h("p", { class: "muted small" }, "Calls to tools Forge doesn't have, often another tool kit's names (grep, glob, edit). Forge now runs the matching Forge tool and tells the model its real name."),
    h("table", { class: "health-table" },
      h("thead", {}, h("tr", {}, h("th", {}, "Name used"), h("th", { class: "num" }, "Calls"), h("th", {}, "What happened"))),
      h("tbody", {}, madeUp.map((t) => h("tr", {}, h("td", { class: "mono" }, t.name), h("td", { class: "num" }, t.calls || t.repaired), h("td", { class: "small" }, t.suggest)))))) : null;
  const wishes = u.wishes.length ? h("div", {},
    h("h3", {}, "Tools tasks wished for"),
    h("ul", { class: "small" }, u.wishes.map((w) => h("li", {}, h("b", { class: "mono" }, w.name), " · " + w.detail + " ", w.task_id ? h("a", { href: "#/tasks/" + w.task_id }, "task #" + w.task_id) : "", h("span", { class: "muted" }, " · " + ago(w.at)))))) : null;
  return h("details", { class: "health-more", "data-deep-open": "1" },
    h("summary", {}, h("b", {}, "Tools"), " · " + u.label + " · " + unused + " of " + forge.length + " unused" + (failing ? " · " + failing + " with errors" : "")),
    h("h3", {}, "Tool and feature use"),
    h("div", { class: "row small", style: "gap:8px;margin:6px 0" }, h("span", { class: "muted" }, "Show"), range),
    h("p", { class: "muted small" }, "Calls are what models used; offered is how many runs had the tool. Errors count the same error in one run once. The reason is Forge's best guess. Offer: Auto lets each task's words decide; Always offer gives it to every task; Never offer keeps it from them."),
    h("div", { class: "scroll-x" }, table),
    madeTable, wishes, toolPinsCard(tu, forge.map((t) => t.name)));
}

// Tools always offered in one project or schedule.
function toolPinsCard(tu, names) {
  const pins = tu.use.pins || {};
  const label = (key) => (tu.places.find((p) => p.key === key) || { label: key }).label;
  const place = select([["", "Pick a project or schedule"], ...tu.places.map((p) => [p.key, p.label])], "", { style: "width:auto", "data-keep": "pin-place", "aria-label": "Project or schedule" });
  const tools = h("input", { type: "text", style: "width:22em", placeholder: "web_search, web_fetch", list: "pin-tool-names", "data-keep": "pin-tools", "aria-label": "Tools to pin" });
  const save = h("button", {}, "Pin");
  save.addEventListener("click", act(() => {
    if (!place.value) throw new Error("Pick a project or schedule first");
    return api("POST", "/api/tool-pins", { place: place.value, tools: tools.value.split(/[\s,]+/).filter(Boolean) });
  }, "Pinned"));
  const rows = Object.entries(pins).map(([k, list]) => {
    const clear = h("button", { class: "small" }, "Unpin");
    clear.addEventListener("click", act(() => api("POST", "/api/tool-pins", { place: k, tools: [] }), "Unpinned"));
    return h("li", {}, h("b", {}, label(k)), ": ", h("span", { class: "mono" }, list.join(", ")), " ", clear);
  });
  return h("div", {},
    h("h3", {}, "Pin tools"),
    h("p", { class: "muted small" }, "Tools every task in one project or schedule gets from the start, such as web_search for a morning news schedule. A pin also beats Never offer there."),
    rows.length ? h("ul", { class: "small" }, rows) : null,
    h("div", { class: "row small", style: "gap:6px;flex-wrap:wrap" }, place, tools, save,
      h("datalist", { id: "pin-tool-names" }, names.map((n) => h("option", { value: n })))));
}

