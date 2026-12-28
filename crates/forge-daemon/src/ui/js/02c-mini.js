// ---------- the mini view ----------

// A small window in a corner of the screen (#/mini), shown by the tray icon
// when you minimize Forge and pick "Hide to the tray and show the mini view"
// (Settings › General › When you minimize Forge), or from the tray's menu.
// It shows the graphs you picked, what is running, what waits for you and
// the latest results, and a small ask box.
//
// Its buttons talk to the tray through the window's title: "Forge mini ·
// open:/tasks/12" brings Forge back on that page, "Forge mini · hide" closes
// the mini view and leaves Forge in the tray. The tray reads the title a few
// times a second and closes the mini view once it has acted.

// [key, label, history column, value as words, top of the scale]
const MINI_GRAPH_DEFS = {
  gpu: ["GPU busy", "gpu_util", (v) => Math.round(v) + "%", () => 100],
  vram: ["VRAM", "vram_used_mb", (v) => gb(v) + " GB", (r) => { const g = biggestGpu(r); return g ? g.vram_total_mb : 0; }],
  power: ["GPU power", "power_w", (v) => Math.round(v) + " W", () => 0],
  cpu: ["CPU", "cpu", (v) => Math.round(v) + "%", () => 100],
  ram: ["RAM", "ram_used_mb", (v) => gb(v) + " GB", (r) => r.ram_total_mb],
  net: ["Network ↓", "net_down_kbps", (v) => rate(v), () => 0],
};
const MINI_GRAPH_NAMES = { gpu: "GPU busy", vram: "VRAM", power: "GPU power", cpu: "CPU", ram: "RAM", net: "Network" };

let miniPrefs = null, miniPrefsAt = 0;
let miniRes = null, miniResAt = 0;
let miniSent = null;

// Ask the tray for something by changing the title. Without the tray (or if
// it does not answer), the mini view opens the page itself.
function miniAsk(what, page) {
  document.title = "Forge mini · " + what;
  setTimeout(() => {
    if (document.title !== "Forge mini · " + what) return;
    document.title = "Forge mini";
    if (page) { document.body.classList.remove("mini-mode"); location.hash = "#" + page; }
  }, 2500);
}
function miniLink(page, attrs, ...children) {
  return h("a", Object.assign({ href: "#" + page, onclick: (e) => { e.preventDefault(); miniAsk("open:" + page, page); } }, attrs), ...children);
}

// Each graph's line, sized by the Graph size and Width choices.
const MINI_SPARK_H = { small: 18, medium: 26, large: 56 };
const MINI_SPARK_W = { narrow: 110, normal: 132, wide: 220 };
function miniSpark(values, top, prefs) {
  const W = MINI_SPARK_W[prefs.width] || 132, H = MINI_SPARK_H[prefs.graph_size] || 26;
  const vals = values.map((v) => (v === null || v === undefined ? null : Number(v)));
  const max = Math.max(top || 0, ...vals.filter((v) => v !== null), 1);
  const n = Math.max(vals.length - 1, 1);
  const pts = vals.map((v, i) => v === null ? null : (i * W / n).toFixed(1) + "," + (H - 1 - (H - 2) * v / max).toFixed(1)).filter(Boolean);
  return svgEl("svg", { class: "mini-spark", viewBox: "0 0 " + W + " " + H, width: W, height: H, "aria-hidden": "true", preserveAspectRatio: "none" },
    pts.length > 1 && svgEl("polyline", { points: pts.join(" "), fill: "none", stroke: "currentColor", "stroke-width": "1.5" }));
}

function miniGraphs(prefs) {
  if (!prefs.graphs.length) return "";
  if (!miniRes || !miniRes.now) return h("div", { class: "muted small" }, "The first reading comes a few seconds after Forge starts.");
  const r = miniRes.now, hist = miniRes.history || [];
  const span = prefs.minutes >= 60 ? "last hour" : "last " + prefs.minutes + " minutes";
  return h("div", { class: "mini-graphs g-" + (prefs.graph_size || "medium") }, prefs.graphs.map((k) => {
    const d = MINI_GRAPH_DEFS[k];
    if (!d) return "";
    const values = hist.map((x) => x[d[1]]);
    const last = [...values].reverse().find((v) => v !== null && v !== undefined);
    return miniLink("/system", { class: "mini-graph", title: d[0] + ", " + span + ". Opens This PC." },
      h("span", { class: "mini-graph-label" }, d[0]),
      h("b", {}, last === undefined ? "–" : d[2](last)),
      miniSpark(values, d[3](r), prefs));
  }));
}

function miniSummary(prefs) {
  const s = status;
  const approvals = s.pending_approvals || [];
  const asking = new Set(approvals.map((a) => a.task_id));
  const needs = approvals.length + (s.waiting || []).filter((t) => !asking.has(t.id)).length + (s.epic_reviews || []).length + ((s.notes && s.notes.up) || []).length;
  const running = s.running || [];
  const toRead = (s.to_read || []).slice(0, prefs.results === undefined ? 2 : prefs.results);
  return h("div", { class: "mini-summary" },
    needs ? miniLink("/inbox", { class: "mini-needs" }, h("b", {}, needs === 1 ? "1 thing waits for you" : needs + " things wait for you"), h("span", { class: "muted small" }, "Open")) : "",
    running.length ? running.slice(0, 2).map((x) => miniLink("/tasks/" + x.task_id, { class: "mini-row" },
      h("span", { class: "mini-dot run" }), h("span", { class: "mini-text" }, h("b", {}, "#" + x.task_id + " " + x.title),
        h("span", { class: "muted small" }, x.paused ? "Paused while Forge steps aside" : x.step ? x.step + (x.steps ? " · step " + x.steps : "") : "Starting…", x.eta && !x.paused ? [" · ", etaLabel(x.eta)] : ""))))
      : h("div", { class: "mini-row muted small" }, h("span", { class: "mini-dot" }), s.on_hold ? "Nothing running: new tasks are on hold." : "Nothing running." + (s.queued ? " " + s.queued + " queued." : "")),
    running.length > 2 ? h("div", { class: "muted small" }, "And " + (running.length - 2) + " more running.") : "",
    toRead.map((t) => miniLink("/tasks/" + t.id, { class: "mini-row" },
      h("span", { class: "mini-dot " + (t.status === "done" ? "ok" : "bad") }),
      h("span", { class: "mini-text" }, h("b", {}, "#" + t.id + " " + t.title), h("span", { class: "muted small" }, (t.status === "done" ? "Done " : t.status === "failed" ? "Failed " : "Ended ") + ago(t.updated_at))))));
}

function miniAskBox() {
  const box = h("input", { type: "text", "data-keep": "mini-ask", placeholder: "Ask Forge… (Enter)", "aria-label": "Ask Forge" });
  const send = async () => {
    const text = box.value.trim();
    if (!text) return;
    box.disabled = true;
    try {
      const t = await api("POST", "/api/tasks", { project: currentProject || "inbox", title: text.split("\n")[0].slice(0, 80), spec: text, queue: true });
      miniSent = { id: t.id, title: t.title || text.slice(0, 60) };
      box.value = "";
      render();
    } catch (e) { handleError(e); } finally { box.disabled = false; }
  };
  box.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); send(); } });
  return h("div", { class: "mini-ask" }, box,
    miniSent ? h("div", { class: "small muted" }, "Asked: ", miniLink("/tasks/" + miniSent.id, {}, "#" + miniSent.id + " " + miniSent.title)) : "");
}

// The levers you reach for most, in the corner too: Pause everything for an
// hour (or Carry on), New tasks on or held, and every control in the window.
function miniControls() {
  const s = status;
  return h("div", { class: "mini-controls row small" },
    s.pause_all ? h("button", { type: "button", class: "small primary", title: "End Pause everything", onclick: act(() => api("POST", "/api/pause-all/end"), "Everything carries on") }, "Carry on")
      : h("button", { type: "button", class: "small", title: "Running tasks pause, nothing new starts, the apps Forge looks after wait and the graphics card is freed, for an hour", onclick: startPauseAll(60) }, "Pause 1 h"),
    ctlNewTasks(s),
    h("span", { style: "flex:1" }),
    h("button", { type: "button", class: "small", title: "Open This PC › Controls in the Forge window", onclick: () => miniAsk("open:/controls", "/controls") }, "Controls"));
}

async function mini() {
  document.body.classList.add("mini-mode");
  if (!document.title.startsWith("Forge mini")) document.title = "Forge mini";
  // Looked at again every few seconds, so a change in Settings shows soon.
  if (!miniPrefs || Date.now() - miniPrefsAt > 5000) {
    miniPrefs = (await api("GET", "/api/window/minimize")).prefs;
    miniPrefsAt = Date.now();
  }
  const prefs = miniPrefs;
  if (prefs.graphs.length && Date.now() - miniResAt > 3500) {
    miniRes = await api("GET", "/api/resources?minutes=" + (prefs.minutes || 10)).catch(() => miniRes);
    miniResAt = Date.now();
  }
  const working = (status.running || []).length;
  return h("div", { class: "mini" },
    h("div", { class: "mini-head" },
      h("img", { src: "/icon.svg", alt: "" }),
      h("span", { class: "mini-state" }, status.stepping_aside ? "Stepping aside" : working ? working + " running" : "Idle"),
      h("span", { style: "flex:1" }),
      h("button", { type: "button", class: "small", title: "Bring the Forge window back", onclick: () => miniAsk("open:/", "/") }, "Open Forge"),
      h("button", { type: "button", class: "small", title: "Close this too: Forge stays in the tray. Click the tray icon to bring it back.", onclick: () => miniAsk("hide") }, "Hide")),
    miniGraphs(prefs),
    miniControls(),
    prefs.summary ? miniSummary(prefs) : "",
    prefs.ask ? miniAskBox() : "");
}

// Settings › General: what minimizing Forge does, and what the mini view shows.
function minimizeSettings() {
  const card = h("div", { class: "card", id: "minimize-settings" }, h("div", { class: "muted small" }, "Loading…"));
  api("GET", "/api/window/minimize").then((d) => refill(card, ...minimizeSettingsBody(d))).catch((e) => refill(card, h("div", { class: "bad-text small" }, e.message)));
  return card;
}
function minimizeSettingsBody(d) {
  const p = d.prefs;
  const save = async (change) => {
    Object.assign(p, change);
    const r = await api("POST", "/api/window/minimize", p);
    Object.assign(p, r.prefs);
    miniPrefs = null;
    toast("Saved");
  };
  const mode = (value, label, sub) => h("label", { class: "row", style: "gap:8px;margin:4px 0;flex-wrap:nowrap;align-items:flex-start" },
    h("input", { type: "radio", name: "min-mode", value, checked: p.mode === value || null, style: "width:auto;flex:none", onchange: () => save({ mode: value }).then(() => refill(document.getElementById("minimize-settings"), ...minimizeSettingsBody(d))).catch(handleError) }),
    h("span", {}, label, h("div", { class: "muted small" }, sub)));
  const tick = (checked, label, onchange) => h("label", { class: "row small", style: "gap:6px;margin:0" },
    h("input", { type: "checkbox", style: "width:auto;flex:none", checked: checked || null, onchange: (e) => onchange(e.target.checked).catch(handleError) }), label);
  const graphs = d.graphs.map((k) => tick(p.graphs.includes(k), MINI_GRAPH_NAMES[k] || k, (on) => {
    const set = new Set(p.graphs);
    if (on) set.add(k); else set.delete(k);
    return save({ graphs: d.graphs.filter((g) => set.has(g)) });
  }));
  const corner = select([["bottom-right", "Bottom right"], ["bottom-left", "Bottom left"], ["top-right", "Top right"], ["top-left", "Top left"]], p.corner);
  corner.style.width = "auto";
  corner.onchange = () => save({ corner: corner.value }).catch(handleError);
  const pick = (options, value, key, num) => {
    const el = select(options, String(value));
    el.style.width = "auto";
    el.onchange = () => save({ [key]: num ? Number(el.value) : el.value }).catch(handleError);
    return el;
  };
  const labelled = (text, el) => h("label", { class: "row small", style: "gap:6px;margin:0" }, text, el);
  const show = (open) => h("button", { type: "button", class: "small", onclick: act(() => api("POST", "/api/window/mini", { open }), open ? "The tray shows it within a few seconds." : "Closing it.") }, open ? "Show the mini view now" : "Close it");
  return [
    h("h3", { style: "margin-top:0" }, "When you minimize Forge"),
    mode("taskbar", "Keep it in the taskbar", "As Windows does it: Forge's button stays on the taskbar."),
    mode("tray", "Hide it to the tray", "The window goes from the taskbar. Click the Forge icon in the tray to bring it back."),
    mode("mini", "Hide it to the tray and show the mini view", "A small window in a corner of the screen with the graphs you pick, what is running and a small ask box. Its Hide button closes it too."),
    h("div", { class: "mini-settings" + (p.mode === "mini" ? "" : " muted") },
      h("div", { class: "small", style: "margin:10px 0 4px" }, h("b", {}, "The mini view shows")),
      h("div", { class: "row", style: "gap:14px;flex-wrap:wrap" }, graphs),
      h("div", { class: "row", style: "gap:14px;flex-wrap:wrap;margin-top:6px" },
        tick(p.summary, "What's running, what waits for you, latest results", (on) => save({ summary: on })),
        tick(p.ask, "A small ask box", (on) => save({ ask: on }))),
      h("div", { class: "row", style: "gap:14px;flex-wrap:wrap;margin-top:8px;align-items:center" },
        h("label", { class: "row small", style: "gap:6px;margin:0" }, "Corner", corner),
        tick(p.on_top, "Keep it above other windows", (on) => save({ on_top: on }))),
      h("div", { class: "row", style: "gap:14px;flex-wrap:wrap;margin-top:8px;align-items:center" },
        labelled("Graph size", pick([["small", "Small"], ["medium", "Medium"], ["large", "Large"]], p.graph_size, "graph_size")),
        labelled("Width", pick([["narrow", "Narrow"], ["normal", "Normal"], ["wide", "Wide"]], p.width, "width")),
        labelled("Graphs show the", pick([["5", "last 5 minutes"], ["10", "last 10 minutes"], ["30", "last 30 minutes"], ["60", "last hour"]], p.minutes, "minutes", true)),
        labelled("Latest results", pick([["0", "None"], ["1", "1"], ["2", "2"], ["3", "3"], ["5", "5"]], p.results, "results", true))),
      h("div", { class: "row", style: "gap:10px;flex-wrap:wrap;margin-top:8px" }, show(true), show(false),
        h("span", { class: "muted small" }, "An open mini view changes size and place within a few seconds of a change here."))),
    h("div", { class: "muted small", style: "margin-top:8px" }, d.tray
      ? "The tray's menu also has Show the mini view, whatever you pick here."
      : h("span", { class: "warn-text" }, "The Forge icon in the taskbar tray is not running, and it is what hides the window and shows the mini view. Open Forge from the Start menu to start it.")),
  ];
}
