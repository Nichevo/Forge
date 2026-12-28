// ---------- This PC › GPU sharing ----------

// Every decision about who may use the GPU, in one place: right now, with
// each check as the reading against its limit; who goes first; a timeline
// and list of the decisions, near misses too; what a week of them says;
// and the limits, changeable here.
let gpuRange = "24h";
let gpuTicks = 0;
let gpuFilter = "all";
let gpuShowAll = false;

const GPU_TONES = {
  you: ["#8e5bd6", "You: a game, full-screen app or your list"],
  app: ["#d98a2b", "Another app's model work"],
  busy: ["#8a8f98", "A busy GPU, VRAM or CPU"],
  forge: ["#2f6fb0", "Forge's tasks working"],
  paused: ["#c0392b", "App paused for you"],
  held: ["#1d9a8a", "App waiting its turn"],
  miss: ["#b7791f", "Heavy use, too short to pause"],
  blocked: ["#5b4fc7", "Your block-out times"],
};

// act() that shows what the action says it did.
function gact(fn) { return act(fn, (r) => r || "Done"); }

function gpuWhen(iso) {
  const d = new Date(iso);
  const today = new Date().toDateString() === d.toDateString();
  return d.toLocaleString([], today ? { hour: "numeric", minute: "2-digit" } : { weekday: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
}
function gpuLong(secs) {
  if (secs < 60) return secs + " s";
  if (secs >= 3600 && secs % 3600 === 0) return plural(secs / 3600, "hour");
  return hm(secs);
}

// One party's card on Right now.
function gpuWho(title, state, tone, lines) {
  return h("div", { class: "card gpu-who" },
    h("div", { class: "row spread" }, h("b", {}, title), h("span", { class: "pill " + tone }, state)),
    lines.filter(Boolean).map((l) => h("div", { class: "muted small" }, l)));
}

function gpuAppState(a) {
  if (!a.found) return ["folder not found", "paused", ["Forge keeps looking in " + a.path + "."]];
  if (!a.knows_pausing) return ["can't be paused yet", "waiting", ["There is no gpu-state.json in its folder yet."]];
  const models = a.models && a.models.length ? a.models : a.model ? [a.model] : [];
  const calls = a.calls > 1 ? " (" + a.calls + " calls at once)" : "";
  const work = a.busy ? "Busy now" + (models.length ? " with " + models.join(" and ") : "") + calls + "." : a.running ? "Idle." : "Not running (no word from it for over 2 minutes).";
  if (a.pause_ignored) return ["ignores pauses", "waiting", ["Its own setting to let other programs pause it is off, so Forge can't pause it. Forge's tasks step aside for it instead.", work]];
  if (a.blocked) return ["blocked out", "failed", ["Since " + gpuWhen(a.blocked.since) + ": " + a.blocked.why.replace(/ \(your block-out times under GPU sharing\)$/, "") + ".", work]];
  if (a.held) return ["waiting for " + (a.held.behind || "Forge"), "running", ["Since " + gpuWhen(a.held.since) + ": " + a.held.why + ".", "It finished the step it was on first.", work]];
  if (a.paused_by_forge) return ["paused for you", "failed", ["Paused by Forge" + (a.until ? ", ends by itself at " + gpuWhen(a.until) + " if Forge stops" : "") + ".", work]];
  if (a.paused_by) return ["paused by " + a.paused_by, "paused", [work]];
  if (!a.on) return ["never paused", "paused", [work]];
  if (a.turn_until) return ["its turn", "done", ["Free to use the GPU until " + gpuWhen(a.turn_until) + "; Forge steps aside while it works.", work]];
  return ["free to run", "done", [work]];
}

function gpuChecks(title, checks, foot) {
  return h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, title),
    h("div", { class: "table-wrap" }, h("table", { class: "gpu-checks" },
      h("tr", {}, h("th", {}, "Check"), h("th", {}, "Now"), h("th", {}, "Limit"), h("th", {}, "")),
      checks.map((c) => h("tr", { class: c.met ? "met" : "" },
        h("td", {}, c.what), h("td", { class: "mono small" }, c.now), h("td", { class: "small" }, c.limit),
        h("td", {}, c.met ? h("span", { class: "pill waiting" }, "yes") : h("span", { class: "muted small" }, "no")))))),
    h("p", { class: "muted small", style: "margin-bottom:0" }, foot));
}

function gpuRightNow(d) {
  const n = d.now;
  if (!n) return empty("No reading of this PC yet. Forge takes one every 2 seconds.");
  const f = n.forge;
  const forgeState = d.forge_blocked ? ["blocked out", "failed"] : !f.on ? ["never steps aside", "paused"] : f.stepping_aside ? ["stepping aside", "waiting"] : f.generating ? ["working", "running"] : f.wants ? ["has work", "running"] : ["nothing to do", "paused"];
  const forgeLines = [
    f.stepping_aside && "Because " + f.stepping_aside + ".",
    f.paused_tasks ? plural(f.paused_tasks, "task") + " paused until it can carry on." : "",
    f.wants && !f.stepping_aside && "Running " + f.wants + ".",
  ];
  const you = n.fullscreen ? (n.here ? n.fullscreen + " is open, and you are at the PC." : n.fullscreen + " is open; you are away.") : n.here ? "At the PC, nothing full screen." : "Away from the PC.";
  return h("div", {},
    h("div", { class: "grid gpu-who-grid" },
      gpuWho("You", n.fullscreen && n.here ? "in front" : n.here ? "at the PC" : "away", n.fullscreen && n.here ? "waiting" : "paused", [
        you,
        "GPU " + (n.gpu_percent == null ? "not known" : n.gpu_percent + "% busy") + (n.vram_used ? " · VRAM " + n.vram_used + " of " + n.vram_total : ""),
        "Held by models in Ollama: " + (n.models_vram || "none") + " · by other programs: " + (n.others_vram || "not known"),
      ]),
      gpuWho("Forge's tasks", forgeState[0], forgeState[1], forgeLines),
      d.apps.map((a) => { const [s, tone, lines] = gpuAppState(a); return gpuWho(a.name, s, tone, lines); })),
    d.apps.length || d.found.length ? "" : h("p", { class: "muted small" }, "No apps that can be paused yet. Add one under Who goes first."),
    h("details", { "data-keep": "gpu-checks" },
      h("summary", {}, "Why: every check, against its limit"),
      h("div", { class: "grid ai-two" },
        gpuChecks("Forge's tasks step aside when any is met", f.checks,
          "A game, a full-screen app or your list counts after 4 seconds; the others must keep up for " + f.after_secs + " seconds, so a moment's spike is ignored. Forge carries on 30 seconds after none is met. A busy GPU doesn't count while Forge itself is using it."),
        gpuChecks("Apps are paused when any is met", n.apps_checks,
          (d.heavy ? "Met now: " + d.heavy + (d.heavy_since ? " (since " + gpuWhen(d.heavy_since) + ")" : "") + ". " : "") +
          "It must keep up for " + Math.round(d.rules.after_secs / 60) + " minutes before Forge pauses the apps that are on, and be gone for " + Math.round(d.rules.resume_after_secs / 60) + " minutes before they carry on. Model work (theirs, Forge's, Open WebUI's) is never a reason."))));
}

// Who goes first: one order you set, You at the top. Apps above Forge's
// tasks make them step aside; apps below wait for them. Between two apps
// at work at once, the lower one finishes its step and waits.
function gpuOrder(d) {
  const r = d.rules;
  const keys = d.order.map((o) => o.key);
  const byKey = {};
  for (const a of d.apps) byKey[a.name.trim().toLowerCase()] = a;
  const forgeAt = keys.indexOf("forge");
  const move = (i, by) => gact(async () => {
    const next = keys.slice();
    const j = i + by;
    if (j < 0 || j >= next.length) return "Already there";
    [next[i], next[j]] = [next[j], next[i]];
    return (await api("POST", "/api/gpu-sharing/order", { order: next })).note;
  });
  const arrows = (i, name) => h("span", { class: "row", style: "flex-wrap:nowrap;gap:4px" },
    h("button", { class: "small", title: "Move " + name + " up", "aria-label": "Move " + name + " up", disabled: i === 0, onclick: move(i, -1) }, "↑"),
    h("button", { class: "small", title: "Move " + name + " down", "aria-label": "Move " + name + " down", disabled: i === keys.length - 1, onclick: move(i, 1) }, "↓"));
  const lower = (i) => keys.slice(i + 1).filter((k) => k !== "forge" && byKey[k]).map((k) => byKey[k].name);
  const words = (a, i) => {
    if (!a.on) return "Forge never pauses it, not even for a game or for another app. Forge's tasks step aside while it works.";
    const below = lower(i);
    const ahead = below.length ? " If " + below.join(" or ") + " works at the same time, it finishes the step it is on and waits." : "";
    if (i < forgeAt) return "Forge's tasks step aside while it works." + ahead + " Paused for games, renders and your list.";
    return "While Forge's tasks run, it finishes the step it is on, then waits and frees its VRAM; it carries on a minute after they finish." + ahead + " Paused for games too.";
  };
  const onOff = (a) => {
    const sel = h("select", { "aria-label": "Pausing " + a.name },
      [["on", "Can be asked to wait"], ["never", "Never pause it"]].map(([v, label]) => h("option", { value: v, selected: (a.on ? "on" : "never") === v }, label)));
    sel.addEventListener("change", gact(async () => (await api("POST", "/api/ai-use/pause-apps", { name: a.name, folder: a.folder, on: sel.value === "on" })).note || "Saved"));
    return sel;
  };
  const row = (o, i) => {
    if (o.forge) {
      return h("li", { class: "gpu-rank gpu-forge-rank" }, h("div", { class: "row spread" },
        h("div", {}, h("b", {}, "Forge's tasks"), h("div", { class: "muted small" },
          lower(i).length ? "Ahead of " + lower(i).join(", ") + ". Steps aside for everything above." : "Steps aside for everything above. Apps that can't be asked to wait (Open WebUI, a script using Ollama) also go first.")),
        arrows(i, "Forge's tasks")));
    }
    const a = byKey[o.key];
    if (!a) return "";
    return h("li", { class: "gpu-rank" + (a.on ? "" : " off") }, h("div", { class: "row spread" },
      h("div", {}, h("b", {}, a.name), h("div", { class: "muted small" }, words(a, i))),
      h("div", { class: "row", style: "flex-wrap:nowrap" },
        a.held ? h("button", { class: "small", onclick: gact(async () => (await api("POST", "/api/gpu-sharing/turn", { name: a.name })).note) }, "Let it run now") : "",
        arrows(i, a.name),
        a.from_window ? onOff(a) : h("span", { class: "muted small" }, "on/off in forge.toml"),
        a.from_window ? h("button", { class: "small danger", title: "Stop managing " + a.name, onclick: gact(async () => {
          await api("POST", "/api/ai-use/pause-apps/remove", { name: a.name });
          return "Forge won't pause " + a.name + " any more";
        }) }, "Remove") : "")));
  };
  const name = h("input", { "data-keep": "gpu-add-name", placeholder: "App name" });
  const folder = h("input", { "data-keep": "gpu-add-folder", placeholder: "Folder with its gpu-state.json, e.g. %LOCALAPPDATA%\\App", style: "flex:1;min-width:260px" });
  return h("div", {},
    h("ol", { class: "card gpu-order" },
      h("li", { class: "gpu-rank" }, h("b", {}, "You"), h("div", { class: "muted small" }, "Always first. Games, full-screen apps, renders, InvokeAI making images and programs on your step-aside list: Forge's tasks step aside, and every app that can be asked to wait is paused.")),
      d.order.map(row)),
    h("p", { class: "muted small" }, "Move a row up or down to change who goes first. Nobody waits more than " + gpuLong(r.forge_first_max_minutes * 60) + " in one go: then it gets " + r.turn_minutes + " minutes with nobody holding it. Two apps must both be at work for " + r.clash_secs + " seconds before the lower one is asked to wait."),
    d.found.length ? h("div", { class: "card" },
      h("h3", { style: "margin-top:0" }, "Found on this PC"),
      h("p", { class: "muted small" }, "These keep a gpu-state.json, so Forge can ask them to wait."),
      d.found.map((f) => h("div", { class: "row spread" }, h("span", {}, h("b", {}, f.name), " ", h("span", { class: "muted small mono" }, f.folder)),
        h("button", { class: "small primary", onclick: gact(async () => (await api("POST", "/api/ai-use/pause-apps", { name: f.name, folder: f.folder, on: true })).note) }, "Add " + f.name)))) : "",
    h("details", { class: "card" },
      h("summary", {}, h("b", {}, "Add an app by its folder")),
      h("p", { class: "muted small" }, "For an app that runs models by itself and follows the gpu-pause.json / gpu-state.json pattern. %LOCALAPPDATA% and other variables are filled in."),
      h("div", { class: "row" }, name, folder, h("button", { onclick: gact(async () => {
        const res = await api("POST", "/api/ai-use/pause-apps", { name: name.value, folder: folder.value, on: true });
        name.value = ""; folder.value = "";
        return res.note;
      }) }, "Add"))));
}

// A fair go: over the week, each one's GPU time against its waiting.
function gpuFair(d) {
  if (!d.fair || !d.fair.length) return empty("Nothing to compare yet.");
  const most = Math.max(1, ...d.fair.map((f) => f.gpu_seconds + f.waited_seconds + f.for_you_seconds));
  const bar = (f) => h("div", { class: "gpu-fair-bar", title: hm(f.gpu_seconds) + " on the GPU, " + hm(f.waited_seconds) + " waiting" },
    h("span", { class: "use", style: "width:" + (f.gpu_seconds / most * 100) + "%" }),
    h("span", { class: "wait", style: "width:" + (f.waited_seconds / most * 100) + "%" }),
    h("span", { class: "you", style: "width:" + (f.for_you_seconds / most * 100) + "%" }));
  return h("div", { class: "card" },
    h("div", { class: "table-wrap" }, h("table", { class: "gpu-fair" },
      h("tr", {}, h("th", {}, "#"), h("th", {}, "Who"), h("th", {}, "On the GPU"), h("th", {}, "Waited for others"), h("th", {}, "Longest wait"), h("th", {}, "Paused for you"), h("th", {}, "")),
      d.fair.map((f, i) => h("tr", {},
        h("td", { class: "muted small" }, String(i + 1)),
        h("td", {}, h("b", {}, f.name)),
        h("td", {}, hm(f.gpu_seconds)),
        h("td", {}, f.waits ? hm(f.waited_seconds) + " (" + plural(f.waits, "time") + ")" : h("span", { class: "muted small" }, "never")),
        h("td", {}, f.longest_seconds ? hm(f.longest_seconds) : "—"),
        h("td", {}, f.forge ? h("span", { class: "muted small" }, "in Waited") : f.for_you_seconds ? hm(f.for_you_seconds) : "—"),
        h("td", { style: "width:30%" }, bar(f)))))),
    h("p", { class: "muted small", style: "margin-bottom:0" }, "Last 7 days, in your order. Blue is time on the GPU, teal time spent waiting for Forge or an app higher up (for Forge's tasks: stepping aside), purple time paused for you. Apps that run models inside themselves count from their gpu-state.json."));
}

// The timeline: a lane for Forge, one for stepping aside, one per app.
function gpuTimeline(d) {
  const t0 = new Date(d.range.from).getTime(), span = Math.max(1, new Date(d.range.to).getTime() - t0);
  const seg = (s) => {
    const a = Math.max(0, (new Date(s.from).getTime() - t0) / span);
    const b = Math.min(1, (new Date(s.to).getTime() - t0) / span);
    const tone = GPU_TONES[s.tone] || GPU_TONES.busy;
    return h("b", { class: "gpu-seg tone-" + s.tone, style: "left:" + (100 * a).toFixed(2) + "%;width:" + Math.max(0.3, 100 * (b - a)).toFixed(2) + "%;background:" + tone[0],
      title: tone[1] + " · " + gpuWhen(s.from) + "–" + new Date(s.to).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) + (s.label ? " · " + s.label : "") });
  };
  const misses = d.decisions.filter((x) => x.tone === "miss").map((m) => h("span", { class: "who-mark gpu-miss", style: "left:" + (100 * Math.max(0, Math.min(1, (new Date(m.at).getTime() - t0) / span))).toFixed(2) + "%", title: "Not paused: " + m.why + " (" + gpuLong(m.seconds) + ")" }));
  const used = new Set(d.lanes.flatMap((l) => l.spans.map((s) => s.tone)));
  if (misses.length) used.add("miss");
  return h("div", { class: "card" },
    h("div", { class: "who-lanes" }, d.lanes.map((l) => [
      h("span", { class: "who small" }, l.name),
      h("div", { class: "who-lane" }, l.spans.map(seg), l.kind === "aside" ? misses : "")])),
    h("div", { class: "ai-axis muted small" }, h("span", {}, gpuWhen(d.range.from)), h("span", {}, "now")),
    h("div", { class: "legend" }, Object.entries(GPU_TONES).filter(([k]) => used.has(k)).map(([, [c, label]]) => h("span", { class: "who" }, h("i", { style: "background:" + c }), label))));
}

function gpuDecisions(d) {
  const kinds = [["all", "All"], ["stepped aside", "Forge stepped aside"], ["paused", "Apps paused"], ["waited for Forge", "Waited for Forge"], ["not paused", "Not paused"]];
  const list = d.decisions.filter((x) => gpuFilter === "all" || x.did === gpuFilter);
  const shown = gpuShowAll ? list : list.slice(0, 40);
  return h("div", {},
    h("div", { class: "chip-row" }, kinds.map(([k, label]) => {
      const n = k === "all" ? d.decisions.length : d.decisions.filter((x) => x.did === k).length;
      return h("button", { class: "small" + (k === gpuFilter ? " primary" : ""), onclick: () => { gpuFilter = k; render(); } }, label + " " + n);
    })),
    list.length ? h("div", { class: "table-wrap" }, h("table", { class: "gpu-decisions" },
      h("tr", {}, h("th", {}, "When"), h("th", {}, "Who"), h("th", {}, "Decision"), h("th", {}, "Why"), h("th", { class: "num" }, "How long")),
      shown.map((x) => h("tr", {},
        h("td", { class: "small", style: "white-space:nowrap" }, gpuWhen(x.at)),
        h("td", {}, x.who),
        h("td", {}, h("span", { class: "who" }, h("i", { style: "background:" + (GPU_TONES[x.tone] || GPU_TONES.busy)[0] }), x.did)),
        h("td", { class: "small" }, x.why, x.note ? h("div", { class: "muted" }, x.note) : ""),
        h("td", { class: "num small" }, gpuLong(x.seconds))))))
      : empty("No decisions of this kind in this time."),
    list.length > 40 ? h("button", { class: "small", onclick: () => { gpuShowAll = !gpuShowAll; render(); } }, gpuShowAll ? "Show fewer" : "Show all " + list.length) : "");
}

function gpuFindings(d) {
  if (!d.findings.length) return h("div", { class: "card" }, h("span", { class: "pill done" }, "fine"), " Nothing looks off in the last 7 days.");
  return d.findings.map((f) => h("div", { class: "card problem warning" },
    h("b", {}, f.title),
    h("div", { class: "small", style: "margin-top:4px" }, f.detail),
    f.fix ? h("div", { class: "row", style: "margin-top:8px" }, h("button", { class: "small primary", onclick: gact(async () => {
      const x = f.fix;
      if (x.rule) {
        const isLimit = x.rule in d.limits;
        await api("POST", "/api/gpu-sharing/rules", isLimit ? { limits: { [x.rule]: x.value } } : { rules: { [x.rule]: x.value } });
        return "Changed";
      }
      if (x.first) {
        const a = d.apps.find((p) => p.name === x.first);
        return (await api("POST", "/api/ai-use/pause-apps", { name: x.first, folder: a ? a.folder : "", on: true, first: "forge" })).note;
      }
      if (x.add) return (await api("POST", "/api/ai-use/pause-apps", { name: x.add[0], folder: x.add[1], on: true })).note;
      return null;
    }) }, f.fix_label)) : ""));
}

// The limits, with forge.toml's value beside any changed here.
function gpuRules(d) {
  const r = d.rules, l = d.limits, rd = d.rules_default, ld = d.limits_default;
  const inputs = {};
  const num = (group, key, value, unit, scale, def) => {
    const v = Math.round(value / scale * 10) / 10;
    const input = h("input", { type: "number", min: "0", step: "any", "data-keep": "gpu-rule-" + key, value: String(v), style: "width:90px" });
    inputs[key] = { group, input, scale, before: v };
    const changed = def != null && Math.round(def / scale * 10) / 10 !== v;
    return h("span", { class: "row", style: "flex-wrap:nowrap;gap:6px" }, input, h("span", { class: "muted small" }, unit),
      changed ? h("span", { class: "muted small" }, "(forge.toml: " + Math.round(def / scale * 10) / 10 + ")") : "");
  };
  const line = (label, control) => h("div", { class: "row spread gpu-rule" }, h("span", {}, label), control);
  const tick = (key, value, label) => {
    const input = h("input", { type: "checkbox", checked: value });
    inputs[key] = { group: "rules", input, bool: true, before: value };
    return h("label", { class: "row small" }, input, label);
  };
  const save = gact(async () => {
    const body = { rules: {}, limits: {} };
    for (const [key, x] of Object.entries(inputs)) {
      const v = x.bool ? x.input.checked : Number(x.input.value);
      if (!x.bool && (!Number.isFinite(v) || v < 0)) throw new Error("Give a number of 0 or more for every limit");
      if (v === x.before) continue;
      body[x.group][key] = x.bool ? v : Math.round(v * x.scale);
    }
    if (!Object.keys(body.rules).length && !Object.keys(body.limits).length) return "Nothing changed";
    await api("POST", "/api/gpu-sharing/rules", body);
    return "Saved: Forge uses these from the next reading";
  });
  return h("div", {},
    h("div", { class: "grid ai-two" },
      h("div", { class: "card" },
        h("h3", { style: "margin-top:0" }, "Forge's tasks step aside when"),
        line("Other programs hold more VRAM than", num("limits", "max_other_vram_mb", l.max_other_vram_mb, "GB", 1024, ld.max_other_vram_mb)),
        line("The GPU is busier than (not counting Forge)", num("limits", "max_other_gpu_percent", l.max_other_gpu_percent, "%", 1, ld.max_other_gpu_percent)),
        line("Other programs use more CPU than", num("limits", "max_other_cpu_percent", l.max_other_cpu_percent, "%", 1, ld.max_other_cpu_percent)),
        line("For at least", num("limits", "aside_after_secs", l.aside_after_secs, "seconds", 1, ld.aside_after_secs)),
        h("p", { class: "muted small", style: "margin-bottom:0" }, "Games, full-screen apps and your step-aside list always count at once. The list is on This PC.")),
      h("div", { class: "card" },
        h("h3", { style: "margin-top:0" }, "Apps are paused when"),
        line("Heavy use keeps up for", num("rules", "after_secs", r.after_secs, "minutes", 60, rd.after_secs)),
        line("A full-screen app holds at least", num("rules", "min_fullscreen_vram_mb", r.min_fullscreen_vram_mb, "GB", 1024, rd.min_fullscreen_vram_mb)),
        line("Or, with no model at work, the GPU is busier than", num("rules", "min_gpu_percent", r.min_gpu_percent, "%", 1, rd.min_gpu_percent)),
        line("and other programs hold at least", num("rules", "min_other_vram_mb", r.min_other_vram_mb, "GB", 1024, rd.min_other_vram_mb)),
        line("They carry on once it has gone for", num("rules", "resume_after_secs", r.resume_after_secs, "minutes", 60, rd.resume_after_secs)),
        tick("stop_now", r.stop_now, "Stop the model call they are on (off: let it finish first)"),
        tick("unload", r.unload, "Ask them to unload their models so the VRAM is free"),
        h("h3", {}, "Apps waiting their turn"),
        line("Ask the lower app to wait once two are at work for", num("rules", "clash_secs", r.clash_secs, "seconds", 1, rd.clash_secs)),
        line("Wait at most, in one go", num("rules", "forge_first_max_minutes", r.forge_first_max_minutes, "minutes", 1, rd.forge_first_max_minutes)),
        line("Then get a turn of", num("rules", "turn_minutes", r.turn_minutes, "minutes", 1, rd.turn_minutes)))),
    h("div", { class: "row" }, h("button", { class: "primary", onclick: save }, "Save the limits"),
      h("button", { onclick: gact(async () => { await api("POST", "/api/gpu-sharing/rules", { reset: true }); return "Back to forge.toml's values"; }) }, "Back to forge.toml's values")));
}

// Block-out times: windows of the week when the apps you pick, Forge's
// tasks, or both keep off the GPU. Times are this PC's own.
const GPU_DAYS = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
let gpuBlockEdit = null;

function gpuBlockWhen(local) {
  // "YYYY-MM-DDTHH:MM" in this PC's time.
  const d = new Date(local);
  return gpuWhen(d.toISOString());
}

function gpuBlockWho(b, d) {
  const apps = b.apps.includes("*") ? ["every app Forge looks after"] : b.apps.map((k) => (d.order.find((o) => o.key === k) || { name: k }).name);
  const who = [b.forge ? "Forge's tasks" : "", apps.length ? apps.join(", ") : ""].filter(Boolean);
  return who.join(" and ");
}

function gpuBlockForm(d, b) {
  // Kept through the page's refresh every few seconds.
  const k = "gpu-bo-" + (b.id || "new") + "-";
  const name = h("input", { "data-keep": k + "name", value: b.name || "", placeholder: "Name (optional), e.g. Evenings", maxlength: "60", style: "max-width:360px" });
  const from = h("input", { type: "time", "data-keep": k + "from", value: b.from, "aria-label": "From", style: "width:140px;flex:none" });
  const to = h("input", { type: "time", "data-keep": k + "to", value: b.to, "aria-label": "To", style: "width:140px;flex:none" });
  const days = GPU_DAYS.map((n, i) => {
    const c = h("input", { type: "checkbox", "data-keep": k + "day" + i, checked: b.days.includes(i) });
    return [c, h("label", { class: "row small", style: "gap:4px" }, c, n)];
  });
  const setDays = (list) => days.forEach(([c], i) => { c.checked = list.includes(i); });
  const forge = h("input", { type: "checkbox", "data-keep": k + "forge", checked: b.forge });
  const all = h("input", { type: "checkbox", "data-keep": k + "all", checked: b.apps.includes("*") });
  // Every app in your order, looked at by the sampler or not yet.
  const apps = d.order.filter((o) => !o.forge).map((a) => {
    const key = a.key;
    const c = h("input", { type: "checkbox", "data-keep": k + "app-" + key, checked: b.apps.includes("*") || b.apps.includes(key), disabled: b.apps.includes("*") });
    return [key, c, h("label", { class: "row small" }, c, a.name)];
  });
  all.addEventListener("change", () => apps.forEach(([, c]) => { c.disabled = all.checked; if (all.checked) c.checked = true; }));
  // A refresh puts back the ticks after this runs: keep the app boxes in step.
  setTimeout(() => apps.forEach(([, c]) => { c.disabled = all.checked; }), 0);
  const save = gact(async () => {
    const picked = all.checked ? ["*"] : apps.filter(([, c]) => c.checked).map(([k]) => k);
    const body = { id: b.id || 0, name: name.value, on: b.on !== false, from: from.value, to: to.value, forge: forge.checked, apps: picked,
      days: days.map(([c], i) => (c.checked ? i : -1)).filter((i) => i >= 0) };
    const r = await api("POST", "/api/gpu-sharing/blockouts", { blockout: body });
    gpuBlockEdit = null;
    return r.note;
  });
  return h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, b.id ? "Change block-out" : "New block-out"),
    h("div", { class: "row" }, name),
    h("div", { class: "row", style: "flex-wrap:nowrap;align-items:center" }, h("span", {}, "From"), from, h("span", {}, "to"), to),
    h("p", { class: "muted small", style: "margin-top:4px" }, "This PC's clock. An end before the start runs past midnight; the same time is the whole day."),
    h("div", { class: "row" }, days.map(([, l]) => l),
      h("button", { class: "small", onclick: () => setDays([0, 1, 2, 3, 4]) }, "Weekdays"),
      h("button", { class: "small", onclick: () => setDays([5, 6]) }, "Weekends"),
      h("button", { class: "small", onclick: () => setDays([0, 1, 2, 3, 4, 5, 6]) }, "Every day")),
    h("div", { class: "muted small", style: "margin-top:8px" }, "What keeps off the GPU:"),
    h("div", { class: "row" }, h("label", { class: "row small" }, forge, "Forge's tasks"), h("label", { class: "row small" }, all, "Every app Forge looks after"), apps.map(([, , l]) => l)),
    h("p", { class: "muted small" }, "Apps are paused as for a game: the call they are on stops and their models are unloaded, even ones set to Never pause. Forge's tasks finish the step they are on, then wait, and none start on this PC; work for your other PC or the cloud goes on."),
    h("div", { class: "row" }, h("button", { class: "primary", onclick: save }, b.id ? "Save" : "Add block-out"),
      h("button", { onclick: () => { gpuBlockEdit = null; render(); } }, "Cancel")));
}

function gpuBlockouts(d) {
  const list = d.blockouts || [];
  const fresh = { id: 0, name: "", on: true, days: [0, 1, 2, 3, 4], from: "18:00", to: "22:00", forge: false, apps: ["*"] };
  const row = (b) => {
    const state = !b.on ? ["off", "paused"] : b.active ? ["on now", "failed"] : ["waiting", "done"];
    const when = b.active ? "Until " + gpuBlockWhen(b.ends) + "." : b.on && b.next ? "Next from " + gpuBlockWhen(b.next) + "." : "";
    return h("div", { class: "card gpu-rank" + (b.on ? "" : " off") }, h("div", { class: "row spread" },
      h("div", {}, h("b", {}, b.label), " ", h("span", { class: "pill " + state[1] }, state[0]),
        h("div", { class: "muted small" }, (b.name ? b.words + ". " : "") + "Keeps " + gpuBlockWho(b, d) + " off the GPU. " + when)),
      h("div", { class: "row", style: "flex-wrap:nowrap" },
        h("button", { class: "small", onclick: gact(async () => (await api("POST", "/api/gpu-sharing/blockouts", { blockout: Object.assign({}, b, { on: !b.on }) })).note) }, b.on ? "Turn off" : "Turn on"),
        h("button", { class: "small", onclick: () => { gpuBlockEdit = b; render(); } }, "Change"),
        h("button", { class: "small danger", onclick: gact(async () => (await api("POST", "/api/gpu-sharing/blockouts/remove", { id: b.id })).note) }, "Remove"))));
  };
  return h("div", {},
    list.length ? list.map(row) : h("p", { class: "muted small" }, "None yet. Add one to keep apps, Forge's tasks or both off the graphics card at set times, such as weekday evenings."),
    gpuBlockEdit ? gpuBlockForm(d, gpuBlockEdit) : h("button", { onclick: () => { gpuBlockEdit = fresh; render(); } }, "Add a block-out time"));
}

async function gpuSharingPage() {
  const d = await api("GET", "/api/gpu-sharing?range=" + gpuRange);
  const w = d.week;
  const tile = (name, big, sub) => h("div", { class: "card tile" }, h("div", { class: "muted small" }, name), h("div", { class: "big" }, big), h("div", { class: "muted small" }, sub || ""));
  const chips = h("div", { class: "chip-row", style: "margin-top:0" }, [["24h", "24 hours"], ["7d", "7 days"]].map(([k, label]) =>
    h("button", { class: "small" + (k === gpuRange ? " primary" : ""), onclick: () => { gpuRange = k; render(); } }, label)));
  return h("div", {},
    h("h1", {}, "GPU sharing"),
    h("p", { class: "muted" }, "Who may use the graphics card, and why. Forge looks every 2 seconds: it steps its own tasks aside, and asks apps that can wait to pause, by the order and limits below. Every decision is kept here so you can check it was the right one."),
    pauseAllCard(status),
    h("h2", {}, "Right now"),
    gpuRightNow(d),
    h("h2", {}, "Who goes first"),
    gpuOrder(d),
    h("h2", {}, "Block-out times"),
    gpuBlockouts(d),
    h("h2", {}, "Fair go"),
    gpuFair(d),
    h("div", { class: "row spread" }, h("h2", {}, "Decisions"), chips),
    h("div", { class: "grid tiles" },
      tile("Forge stood aside, 7 days", hm(w.aside_seconds), plural(w.aside_times, "time") + (w.aside_waited ? ", " + w.aside_waited + " with a task waiting" : ", no task waiting")),
      tile("Apps paused for you", hm(w.paused_seconds), "games, renders, your list"),
      tile("Apps waited for Forge", hm(w.held_seconds), "apps set to Forge goes first"),
      w.blockout_seconds ? tile("Apps blocked out", hm(w.blockout_seconds), "your block-out times") : "",
      tile("Not paused", String(w.near_misses), "heavy use too short to act on")),
    gpuTimeline(d),
    gpuDecisions(d),
    h("h2", {}, "Worth a look"),
    gpuFindings(d),
    h("h2", {}, "Sharing limits"),
    gpuRules(d));
}
