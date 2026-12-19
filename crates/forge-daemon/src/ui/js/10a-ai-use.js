// ---------- This PC › AI use: every app's model use ----------

// Every AI model run on this PC, whichever app ran it, with time, power
// and cost; the problems that came with them (driver resets, out of
// memory, crashes) and what to try; and the apps Forge has found.
const AI_RANGES = [["today", "Today"], ["7d", "7 days"], ["30d", "30 days"]];
let aiRange = "today";
try { aiRange = localStorage.getItem("forge-ai-range") || "today"; } catch (e) { /* private window */ }
let aiShowAllRuns = false;
// The page redraws every 20 s, not every 2 s like Live use.
let aiTicks = 0;
let aiShowAllEvents = false;

function aiOutcome(o) {
  const cls = { done: "done", failed: "failed", running: "running", canceled: "paused" }[o] || "paused";
  return h("span", { class: "pill " + cls }, o === "canceled" ? "cancelled" : o);
}
function kwh(wh) {
  return wh >= 1000 ? (wh / 1000).toFixed(2) + " kWh" : wh >= 10 ? Math.round(wh) + " Wh" : wh > 0 ? wh.toFixed(1) + " Wh" : "–";
}

function aiEventCard(e) {
  const c = e.context || {};
  const facts = [
    c.vram_used_mb != null && c.vram_total_mb && "VRAM " + gb(c.vram_used_mb) + " / " + gb(c.vram_total_mb) + " GB",
    c.gpu_temp_c != null && "GPU " + c.gpu_temp_c + " °C",
    c.power_w != null && Math.round(c.power_w) + " W",
    c.ram_used_mb != null && c.ram_total_mb && "RAM " + gb(c.ram_used_mb) + " / " + gb(c.ram_total_mb) + " GB",
  ].filter(Boolean);
  return h("div", { class: "card problem" + (e.serious ? "" : " warning") },
    h("div", { class: "row spread" },
      h("div", { class: "row" }, h("span", { class: "pill " + (e.serious ? "failed" : "waiting") }, e.words), h("span", { class: "muted small" }, e.source)),
      h("span", { class: "muted small", title: new Date(e.at).toLocaleString() }, new Date(e.at).toLocaleString([], { weekday: "short", day: "numeric", month: "short", hour: "numeric", minute: "2-digit" }))),
    h("div", { class: "summary" }, e.summary),
    h("div", { class: "muted small facts" },
      e.running_then.length ? "Running then: " + e.running_then.join(" · ") : "Nothing Forge knows of was running then.",
      facts.length ? " · " + facts.join(" · ") : ""),
    h("details", {},
      h("summary", { class: "small" }, "What to try"),
      h("ul", { class: "small" }, e.tips.map((t) => h("li", {}, t))),
      e.detail && h("pre", {}, e.detail)));
}

function aiFoundRow(f) {
  const input = h("input", { "data-keep": "ai-name-" + f.key, placeholder: "Your name for it", value: f.own_name || "" });
  return h("tr", {},
    h("td", {}, h("span", { class: "who" }, h("i", { style: "background:" + f.color }), f.name),
      h("div", { class: "muted small mono", style: "overflow-wrap:anywhere" }, f.hint || f.key)),
    h("td", {}, f.models.length ? f.models.join(", ") : h("span", { class: "muted" }, "–")),
    h("td", { class: "small" }, f.usual || (f.runs_30d ? f.runs_30d + (f.runs_30d === 1 ? " run" : " runs") + " in 30 days" : "seen")),
    h("td", { class: "small" }, ago(f.last_seen)),
    h("td", {}, h("div", { class: "row", style: "flex-wrap:nowrap" }, input,
      h("button", { class: "small", onclick: act(() => api("POST", "/api/ai-use/name", { key: f.key, name: input.value }), "Saved") }, "Name it"))));
}

async function aiUsePage() {
  const d = await api("GET", "/api/ai-use?range=" + aiRange);
  const t = d.total;
  const chips = h("div", { class: "chip-row", style: "margin-top:0" }, AI_RANGES.map(([k, label]) =>
    h("button", { class: "small" + (k === aiRange ? " primary" : ""), onclick: () => {
      aiRange = k; try { localStorage.setItem("forge-ai-range", k); } catch (e) { /* fine */ }
      render();
    } }, label)));
  const rangeWords = { today: "today", "7d": "in the last 7 days", "30d": "in the last 30 days" }[aiRange];
  const tile = (name, big, sub, cls) => h("div", { class: "card tile" }, h("div", { class: "muted small" }, name), h("div", { class: "big " + (cls || "") }, big), h("div", { class: "muted small" }, sub || ""));
  const kinds = Object.entries(t.problem_kinds || {}).map(([k, n]) => n + " " + k).join(" · ");
  const csv = h("button", { class: "small", onclick: act(async () => {
    const res = await fetch("/api/ai-use/runs.csv?range=" + aiRange, { headers: { Authorization: "Bearer " + token } });
    if (!res.ok) throw new Error("Could not make the CSV");
    const a = h("a", { href: URL.createObjectURL(await res.blob()), download: "ai-use-" + aiRange + ".csv" });
    document.body.append(a); a.click(); a.remove();
    return null;
  }, "Saved the CSV") }, "Export CSV");
  const share = d.apps.filter((a) => a.seconds > 0);
  const shareTotal = share.reduce((s, a) => s + a.seconds, 0) || 1;
  const runs = aiShowAllRuns ? d.runs : d.runs.slice(0, 40);
  const events = aiShowAllEvents ? d.events : d.events.slice(0, 8);
  const foundKeys = new Set(d.found.map((f) => f.key));
  const containers = d.containers.filter((c) => !foundKeys.has("docker:" + c.name));
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", { style: "margin:0" }, "AI use on this PC"), chips),
    h("p", { class: "muted" }, "Every AI model run on this PC, by any app: Forge, apps that use Ollama (like Open WebUI, or a script that runs each day), InvokeAI, and GPU work no app owned up to. Power is the GPU's, over each run, shared when apps overlap; cost is at your rate of " + (d.rate * 100).toFixed(2) + "c a kWh."),
    h("div", { class: "grid tiles" },
      tile("AI time " + rangeWords, hm(t.seconds), t.runs + (t.runs === 1 ? " run" : " runs") + " by " + t.apps + (t.apps === 1 ? " app" : " apps")),
      tile("GPU power", (t.wh / 1000).toFixed(2) + " kWh", "only the GPU, so a floor"),
      tile("Cost", aiMoney(t.cost, d.currency), "at " + (d.rate * 100).toFixed(2) + "c a kWh"),
      tile("Problems", String(t.problems), kinds || "none " + rangeWords, t.problems ? "bad-text" : "")),
    share.length ? h("div", { class: "card", style: "margin-top:12px" },
      h("h3", { style: "margin-top:0" }, "Share of AI time"),
      h("div", { class: "ai-split" }, share.map((a) => h("i", { style: "width:" + (100 * a.seconds / shareTotal).toFixed(1) + "%;background:" + a.color, title: a.name + " " + hm(a.seconds) }))),
      h("div", { class: "legend" }, share.map((a) => h("span", { class: "who" }, h("i", { style: "background:" + a.color }), a.name + " " + Math.round(100 * a.seconds / shareTotal) + "%"))),
      h("h3", {}, "When"),
      whoBand(d.runs, d.since, d.until, { tall: true, marks: d.events }),
      h("div", { class: "ai-axis muted small" }, h("span", {}, new Date(d.since).toLocaleString([], aiRange === "today" ? { hour: "numeric", minute: "2-digit" } : { weekday: "short", day: "numeric", month: "short" })), h("span", {}, "now")),
      h("p", { class: "muted small", style: "margin-bottom:0" }, "Red marks are problems. Point at a stretch for the app, model and time."))
      : empty("No AI model use " + rangeWords + " yet."),
    h("div", { class: "grid ai-two", style: "margin-top:12px" },
      h("div", {}, h("h2", { style: "margin-top:0" }, "By app"),
        h("div", { class: "table-wrap" }, h("table", {},
          h("tr", {}, h("th", {}, "App"), h("th", { class: "num" }, "Time"), h("th", { class: "num" }, "Runs"), h("th", { class: "num" }, "Power"), h("th", { class: "num" }, "Cost")),
          d.apps.map((a) => h("tr", {}, h("td", {}, h("span", { class: "who" }, h("i", { style: "background:" + a.color }), a.name), a.failed ? h("span", { class: "bad-text small" }, " " + a.failed + " failed") : ""),
            h("td", { class: "num" }, hm(a.seconds)), h("td", { class: "num" }, String(a.runs), a.requests > a.runs ? h("div", { class: "muted small" }, a.requests + " requests") : ""),
            h("td", { class: "num" }, kwh(a.wh)), h("td", { class: "num" }, aiMoney(a.cost))))))),
      h("div", {}, h("h2", { style: "margin-top:0" }, "By model"),
        h("div", { class: "table-wrap" }, h("table", {},
          h("tr", {}, h("th", {}, "Model"), h("th", {}, "Used by"), h("th", { class: "num" }, "Time"), h("th", { class: "num" }, "Power"), h("th", { class: "num" }, "Cost")),
          d.models.slice(0, 15).map((m) => h("tr", {}, h("td", {}, m.model), h("td", { class: "small" }, m.used_by.map(([n, s]) => n + (m.used_by.length > 1 ? " " + hm(s) : "")).join(", ")),
            h("td", { class: "num" }, hm(m.seconds)), h("td", { class: "num" }, kwh(m.wh)), h("td", { class: "num" }, aiMoney(m.cost)))))))),
    aiLogsSection(d),
    d.pause ? pauseAppsSection(d.pause) : "",
    h("h2", {}, "Problems with model runs"),
    h("p", { class: "muted small" }, "Driver resets, running out of VRAM or memory, model and app crashes, and containers that stop, from the Windows event log, Ollama's log, InvokeAI and Docker, with what was running at the time. New ones also go to the ", h("a", { href: "#/problems" }, "Problems"), " page."),
    d.patterns.length ? h("div", { class: "card ai-patterns" }, h("h3", { style: "margin-top:0" }, "What they had in common"), h("ul", {}, d.patterns.map((p) => h("li", {}, p)))) : "",
    events.length ? h("div", {}, events.map(aiEventCard)) : empty("No problems with model runs " + rangeWords + "."),
    d.events.length > events.length ? h("button", { class: "small", onclick: () => { aiShowAllEvents = true; render(); } }, "Show all " + d.events.length) : "",
    h("div", { class: "row spread" }, h("h2", {}, "Every run"), h("div", { class: "row" }, h("span", { class: "muted small" }, "Showing " + runs.length + " of " + d.runs.length), csv)),
    d.runs.length ? h("div", { class: "table-wrap" }, h("table", { class: "ai-runs" },
      h("tr", {}, h("th", {}, "Started"), h("th", {}, "App"), h("th", {}, "Model"), h("th", {}, "What"), h("th", { class: "num" }, "Took"), h("th", { class: "num" }, "Power"), h("th", { class: "num" }, "Cost"), h("th", {})),
      runs.map((r) => h("tr", r.task_id ? { class: "clickable", onclick: () => (location.hash = "#/tasks/" + r.task_id) } : {},
        h("td", { class: "muted small" }, new Date(r.started_at).toLocaleString([], aiRange === "today" ? { hour: "numeric", minute: "2-digit" } : { day: "numeric", month: "short", hour: "numeric", minute: "2-digit" })),
        h("td", {}, h("span", { class: "who" }, h("i", { style: "background:" + r.color }), r.name)),
        h("td", {}, r.model || h("span", { class: "muted" }, "–"), r.source ? h("div", { class: "muted small" }, r.source) : ""),
        h("td", { class: "small" }, r.what || (r.requests ? r.requests + (r.requests === 1 ? " request" : " requests") : "")),
        h("td", { class: "num" }, r.seconds < 60 ? r.seconds + " s" : hm(r.seconds)), h("td", { class: "num" }, kwh(r.wh)), h("td", { class: "num" }, aiMoney(r.cost)),
        h("td", {}, aiOutcome(r.outcome))))))
      : empty("No runs " + rangeWords + "."),
    d.runs.length > runs.length ? h("button", { class: "small", style: "margin-top:8px", onclick: () => { aiShowAllRuns = true; render(); } }, "Show all " + d.runs.length) : "",
    h("h2", {}, "Found on this PC"),
    h("p", { class: "muted small" }, "Apps Forge has seen use a model, programs and containers with AI work. Give one a name you'll know (\"Newsletter\" for python main.py, say) and it shows by that name everywhere."),
    d.found.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "App"), h("th", {}, "Models"), h("th", {}, "When"), h("th", {}, "Last seen"), h("th", {}, "Name")),
      d.found.map(aiFoundRow)))
      : empty("No other app has used a model since Forge started looking."),
    containers.length ? h("div", { class: "card", style: "margin-top:12px" }, h("h3", { style: "margin-top:0" }, "Containers with AI work"),
      h("div", { class: "table-wrap" }, h("table", { class: "small" },
        h("tr", {}, h("th", {}, "Container"), h("th", {}, "Image"), h("th", {}, "State"), h("th", {}, "Uses")),
        containers.map((c) => h("tr", {}, h("td", {}, c.name), h("td", { class: "mono" }, c.image), h("td", {}, c.status),
          h("td", {}, [c.uses_gpu && "the GPU", c.calls_ollama && "Ollama", c.ports.length && "port " + c.ports.join(", ")].filter(Boolean).join(" · "))))))) : "",
    d.vram_programs.length ? h("p", { class: "small" }, h("b", {}, "Holding VRAM now: "), d.vram_programs.map((p) => p.name + " " + mb(p.vram_mb)).join(" · ")) : "",
    h("details", { class: "health-more", style: "margin-top:16px" },
      h("summary", {}, h("b", {}, "Where Forge looks"), " · " + d.sources.filter((s) => s.ok).length + " of " + d.sources.length + " found"),
      h("p", { class: "muted small" }, "Forge only reads these, and nothing leaves this PC. Change them under [ai_use] in forge.toml: invokeai_url, ollama_log, event_log, docker, app_logs, or off = true to stop looking at other apps."),
      h("div", { class: "table-wrap" }, h("table", { class: "small" },
        d.sources.map((s) => h("tr", {}, h("td", {}, h("span", { class: "dot " + (s.ok ? "ok" : "off") }), AI_SOURCE_WORDS[s.name] || (s.name.startsWith("applog:") ? s.name.slice(7) + "'s AI log" : s.name)), h("td", {}, s.note)))))));
}

const AI_SOURCE_WORDS = {
  forge: "Forge's own runs", ollama: "Ollama", connections: "Apps connected to Ollama", ollama_log: "Ollama's log",
  invokeai: "InvokeAI", docker: "Docker", event_log: "Windows event log", off: "Turned off",
};

// Seconds as "4.2 s", "3 min" or "1 h 20 min".
function aiSecs(s) {
  return s < 60 ? (Math.round(s * 10) / 10) + " s" : hm(Math.round(s));
}

// The table of one log's groups: kind of job, model, failure or source.
function aiLogTable(first, rows, extra) {
  return h("div", { class: "table-wrap" }, h("table", { class: "small" },
    h("tr", {}, h("th", {}, first), h("th", { class: "num" }, "Calls"), h("th", { class: "num" }, "Time"), h("th", { class: "num" }, "Each"), extra ? h("th", { class: "num" }, extra[0]) : ""),
    rows.map((g) => h("tr", {},
      h("td", {}, g.name, g.model && first === "Error" ? h("div", { class: "muted" }, g.model) : "", g.failed && first !== "Error" ? h("span", { class: "bad-text" }, " " + g.failed + " failed") : ""),
      h("td", { class: "num" }, String(g.calls)), h("td", { class: "num" }, aiSecs(g.seconds)),
      h("td", { class: "num" }, aiSecs(g.seconds / Math.max(1, g.calls))),
      extra ? h("td", { class: "num" }, extra[1](g)) : ""))));
}

// One app's own AI activity log: what its calls add up to.
function aiLogCard(l, rangeWords) {
  const s = l.summary;
  const state = l.ok == null ? h("span", { class: "pill paused" }, "not read yet")
    : l.ok ? h("span", { class: "pill " + (l.busy ? "running" : "done") }, l.busy ? "at work now" : "reading")
      : h("span", { class: "pill waiting" }, "not found");
  const remove = l.from_window ? h("button", { class: "small", onclick: act(async () => {
    await api("POST", "/api/ai-use/logs/remove", { name: l.name });
    return "Stopped reading " + l.name + "'s log";
  }) }, "Stop reading") : "";
  const facts = [
    s.calls + (s.calls === 1 ? " call" : " calls") + " " + rangeWords,
    s.calls && aiSecs(s.seconds) + " of model time",
    s.items > s.calls && s.items + " items",
    s.wh > 0 && kwh(s.wh) + " GPU, " + aiMoney(l.cost),
    s.failed && s.failed + " failed",
  ].filter(Boolean);
  return h("div", { class: "card", style: "margin-top:12px" },
    h("div", { class: "row spread" },
      h("div", { class: "row" }, h("span", { class: "who" }, h("i", { style: "background:" + l.color }), h("b", {}, l.name)), state,
        l.step_aside ? h("span", { class: "muted small" }, "Forge steps aside while it works") : h("span", { class: "muted small" }, "Forge doesn't step aside for it")),
      remove),
    h("div", { class: "muted small mono", style: "overflow-wrap:anywhere" }, l.note || l.path),
    l.linked.length ? h("div", { class: "muted small" }, "The same app as " + l.linked.join(", ") + " connected to Ollama: those runs show here once, from the log.") : "",
    h("p", {}, facts.join(" · ")),
    s.calls ? h("div", { class: "grid ai-two" },
      h("div", {}, h("h3", { style: "margin-top:0" }, "By job"), aiLogTable("Job", s.by_kind)),
      h("div", {}, h("h3", { style: "margin-top:0" }, "By model"), aiLogTable("Model", s.by_model, ["Speed", (g) => g.tokens_per_s ? Math.round(g.tokens_per_s) + " tok/s" : "–"]))) : "",
    s.failures.length ? h("div", {}, h("h3", {}, "Why calls failed"), aiLogTable("Error", s.failures.slice(0, 10), ["Last", (g) => ago(g.last)])) : "",
    s.sources.length ? h("details", {}, h("summary", { class: "small" }, "What took the most model time"), aiLogTable("Source", s.sources)) : "");
}

// Apps' own AI activity logs, and the form to add one.
function aiLogsSection(d) {
  const rangeWords = { today: "today", "7d": "in the last 7 days", "30d": "in the last 30 days" }[aiRange];
  const name = h("input", { "data-keep": "ai-log-name", placeholder: "App name" });
  const folder = h("input", { "data-keep": "ai-log-folder", placeholder: "Folder of its .jsonl files, e.g. %LOCALAPPDATA%\\App\\logs", style: "flex:1;min-width:280px" });
  const aside = h("input", { type: "checkbox", checked: true });
  const add = h("details", { class: "health-more", open: !d.app_logs.length },
    h("summary", {}, h("b", {}, "Add an app's AI log")),
    h("p", { class: "muted small" }, "For an app that writes one JSON line for every model call it makes (when it finished, model, seconds, whether it worked; job, tokens and GPU watts if it has them), in .jsonl files in a folder. Forge reads new lines every 10 seconds; %LOCALAPPDATA% and other variables are filled in."),
    h("div", { class: "row" }, name, folder),
    h("label", { class: "row small" }, aside, "Step aside while it works (pause Forge's tasks and free the VRAM it holds)"),
    h("button", { class: "small primary", onclick: act(async () => {
      const r = await api("POST", "/api/ai-use/logs", { name: name.value, folder: folder.value, step_aside: aside.checked });
      name.value = ""; folder.value = "";
      return r.note;
    }) }, "Read this log"));
  return h("div", {},
    h("h2", {}, "Apps' own AI logs"),
    h("p", { class: "muted small" }, "Apps that keep a log of their own model calls show exactly what they did: each job, model, time, speed and error. Forge watching Ollama can only guess."),
    d.app_logs.map((l) => aiLogCard(l, rangeWords)),
    add);
}

// A time today as "3:12 pm", or with the day when it isn't today.
function pauseWhen(iso) {
  const t = new Date(iso);
  const same = t.toDateString() === new Date().toDateString();
  return (same ? "" : t.toLocaleDateString([], { day: "numeric", month: "short" }) + " ") + t.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

// One app Forge may pause: how it is now, and its switch.
function pauseAppCard(a) {
  let state;
  if (!a.found) state = h("span", { class: "pill waiting" }, "folder not found");
  else if (!a.knows_pausing) state = h("span", { class: "pill waiting" }, "can't be paused yet");
  else if (a.paused_by_forge) state = h("span", { class: "pill paused" }, "paused by Forge");
  else if (a.paused_by) state = h("span", { class: "pill paused" }, "paused by " + a.paused_by);
  else if (!a.running) state = h("span", { class: "pill closed" }, "not running");
  else if (a.busy) state = h("span", { class: "pill running" }, "at work" + (a.model ? " with " + a.model : ""));
  else state = h("span", { class: "pill done" }, "idle");
  const flip = a.from_window ? h("button", { class: "small", onclick: act(async () => {
    const r = await api("POST", "/api/ai-use/pause-apps", { name: a.name, folder: a.folder, on: !a.on });
    return r.note;
  }) }, a.on ? "Never pause it" : "Pause it when the GPU is busy") : "";
  const remove = a.from_window ? h("button", { class: "small", onclick: act(async () => {
    await api("POST", "/api/ai-use/pause-apps/remove", { name: a.name });
    return "Forge won't pause " + a.name + " any more";
  }) }, "Remove") : "";
  const why = !a.found ? "Forge keeps looking for the folder."
    : !a.knows_pausing ? "There is no gpu-state.json in its folder yet, so this version of the app can't be asked to pause. Forge starts once one appears."
      : !a.on ? "Forge shows how it is but never pauses it."
        : a.paused_by_forge && a.until ? "If Forge stopped, the app would carry on by itself at " + pauseWhen(a.until) + "."
          : a.last_seen ? "Last heard from " + ago(a.last_seen) + (a.version ? ", version " + a.version : "") + "." : "";
  return h("div", { class: "card", style: "margin-top:12px" },
    h("div", { class: "row spread" },
      h("div", { class: "row" }, h("b", {}, a.name), state, a.on ? "" : h("span", { class: "muted small" }, "Forge never pauses it")),
      h("div", { class: "row" }, flip, remove)),
    h("div", { class: "muted small mono", style: "overflow-wrap:anywhere" }, a.path),
    why ? h("div", { class: "muted small" }, why) : "");
}

// Apps Forge pauses while a game or other heavy work keeps the GPU busy.
function pauseAppsSection(p) {
  const r = p.rules;
  const name = h("input", { "data-keep": "pause-app-name", placeholder: "App name" });
  const folder = h("input", { "data-keep": "pause-app-folder", placeholder: "Folder with its gpu-state.json, e.g. %LOCALAPPDATA%\\App", style: "flex:1;min-width:280px" });
  const add = h("details", { class: "health-more", open: !p.apps.length },
    h("summary", {}, h("b", {}, "Add an app Forge may pause")),
    h("p", { class: "muted small" }, "For an app that runs models by itself and can be asked to wait: it looks for a gpu-pause.json file in its folder and writes a gpu-state.json there. %LOCALAPPDATA% and other variables are filled in."),
    h("div", { class: "row" }, name, folder),
    h("button", { class: "small primary", onclick: act(async () => {
      const res = await api("POST", "/api/ai-use/pause-apps", { name: name.value, folder: folder.value, on: true });
      name.value = ""; folder.value = "";
      return res.note;
    }) }, "Pause this app when the GPU is busy"));
  let now;
  if (p.paused) {
    now = h("div", { class: "card", style: "border-left:4px solid var(--warn, #c80)" },
      h("b", {}, "Paused " + (p.paused.apps.length ? p.paused.apps.join(", ") : "") + " since " + pauseWhen(p.paused.since)),
      h("div", {}, "Because " + p.paused.why + "."),
      h("div", { class: "muted small" }, p.heavy ? "Still going on. Forge lets it carry on " + Math.round(r.resume_after_secs / 60) + " minutes after it stops." : "It has stopped: the app carries on if it stays stopped for " + Math.round(r.resume_after_secs / 60) + " minutes."));
  } else if (p.heavy) {
    now = h("div", { class: "card" }, h("b", {}, "Heavy GPU use: " + p.heavy),
      h("div", { class: "muted small" }, "If it keeps up for " + Math.round(r.after_secs / 60) + " minutes" + (p.heavy_since ? " (seen since " + pauseWhen(p.heavy_since) + ")" : "") + ", Forge pauses the apps below."));
  } else {
    now = h("p", { class: "muted small" }, "Nothing heavy on the GPU right now.");
  }
  const week = p.week.pauses ? "Paused " + plural(p.week.pauses, "time") + " in the last 7 days, " + hm(p.week.seconds) + " in all." : "No pauses in the last 7 days.";
  return h("div", {},
    h("h2", {}, "Pause apps while the GPU is busy"),
    h("p", { class: "small" }, h("a", { href: "#/gpu-sharing" }, "Settings › GPU sharing"), " shows every decision, who goes first and the limits."),
    h("p", { class: "muted small" }, "When a game, a render or a program on your step-aside list keeps the GPU busy for " + Math.round(r.after_secs / 60) + " minutes, Forge asks these apps to hold their AI work and free their VRAM. It lets them carry on " + Math.round(r.resume_after_secs / 60) + " minutes after that stops. Short spikes, videos and model work (theirs, Forge's or Open WebUI's) never pause them."),
    p.apps.length ? now : "",
    p.apps.map(pauseAppCard),
    p.apps.length ? h("p", { class: "muted small" }, week) : "",
    p.history.length ? h("details", {}, h("summary", { class: "small" }, "Last pauses"),
      h("div", { class: "table-wrap" }, h("table", { class: "small" },
        h("tr", {}, h("th", {}, "From"), h("th", { class: "num" }, "For"), h("th", {}, "Apps"), h("th", {}, "Why")),
        p.history.map((s) => h("tr", {}, h("td", {}, pauseWhen(s.from)), h("td", { class: "num" }, hm(Math.round((new Date(s.to) - new Date(s.from)) / 1000))), h("td", {}, s.apps.join(", ")), h("td", {}, s.why)))))) : "",
    add);
}
