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
      h("p", { class: "muted small" }, "Forge only reads these, and nothing leaves this PC. Change them under [ai_use] in forge.toml: invokeai_url, ollama_log, event_log, docker, or off = true to stop looking at other apps."),
      h("div", { class: "table-wrap" }, h("table", { class: "small" },
        d.sources.map((s) => h("tr", {}, h("td", {}, h("span", { class: "dot " + (s.ok ? "ok" : "off") }), AI_SOURCE_WORDS[s.name] || s.name), h("td", {}, s.note)))))));
}

const AI_SOURCE_WORDS = {
  forge: "Forge's own runs", ollama: "Ollama", connections: "Apps connected to Ollama", ollama_log: "Ollama's log",
  invokeai: "InvokeAI", docker: "Docker", event_log: "Windows event log", off: "Turned off",
};
