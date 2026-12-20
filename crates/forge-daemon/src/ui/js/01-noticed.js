// ---------- Forge noticed ----------

// Things Forge found on its nightly look that it could fix for you, and
// where it may look. Nothing runs until you press Do it.
let noticedLooking = false;
const noticedEditing = new Set();
const NOTICED_FROM = { connections: "connections", forge: "Forge's own history", projects: "project folder", pc: "This PC", apps: "apps on this PC", folders: "watched folder", memory: "memory", news: "news for you", day: "your day", openwebui: "Open WebUI" };
const OWUI_KIND = "openwebui-authoring";

// What the main button on a finding does, for when the look did not say.
function noticedOutcome(f) {
  if (f.outcome) return f.outcome;
  if (f.fix) return "Starts a task" + (f.project ? " in " + f.project : "") + " with the instructions under Edit first. Nothing runs until you press it.";
  return f.link ? "Nothing to run. Show me opens where you can deal with it." : "Nothing to run; it is here for you to know.";
}

// Found when, seen on how many looks, and what changed since.
function noticedSeen(f) {
  const parts = ["Found " + localTime(f.found_at)];
  if (f.looks > 1) parts.push("seen on " + f.looks + " looks");
  if (f.updated_at && f.status !== "gone") parts.push("updated " + ago(f.updated_at) + (f.was ? " (was \u201c" + f.was + "\u201d)" : ""));
  return parts.join(" \u00b7 ");
}

// The tasks, files, log lines or numbers behind a finding.
function noticedEvidence(list, open) {
  if (!list || !list.length) return "";
  const line = (e) => h("li", {},
    e.link ? h("a", Object.assign({ href: e.link }, /^https?:/.test(e.link) ? { target: "_blank", rel: "noopener" } : {}), e.text) : e.text,
    e.at ? h("span", { class: "muted" }, " \u00b7 " + localTime(e.at)) : "");
  const first = list.slice(0, 4), rest = list.slice(4);
  const body = h("ul", { class: "evidence" }, first.map(line),
    rest.length ? h("li", { class: "more" }, h("details", {}, h("summary", { class: "muted" }, rest.length + " more"), h("ul", { class: "evidence" }, rest.map(line)))) : "");
  return h("details", Object.assign({ class: "noticed-found" }, open ? { open: true } : {}),
    h("summary", {}, "What it found (" + list.length + ")"), body);
}

function noticedCard(f, opts) {
  opts = opts || {};
  const editing = noticedEditing.has(f.id);
  const fix = h("textarea", { rows: 5, "data-keep": "noticed-fix-" + f.id, "aria-label": "What the task should do" });
  fix.value = f.fix;
  const go = (action, extra) => api("POST", "/api/noticed/" + f.id, Object.assign({ action }, extra || {}));
  const web = f.link && /^https?:/.test(f.link);
  const from = NOTICED_FROM[f.source] || f.source;
  return h("div", { class: "card noticed" },
    h("div", { class: "row spread" },
      h("h3", {}, f.title),
      h("span", { class: "muted small" }, "from: " + (f.project && f.source === "projects" ? f.project : from))),
    f.detail && h("div", { class: "small noticed-detail" }, f.detail),
    noticedEvidence(f.evidence, !opts.compact),
    h("div", { class: "noticed-outcome small" },
      h("b", {}, f.kind === OWUI_KIND ? "If you press Turn off: " : f.fix ? (f.kind === "habit" ? "If you press Make the schedule: " : "If you press Do it: ") : "What to do: "),
      noticedOutcome(f),
      f.estimate ? h("span", { class: "muted" }, " (" + f.estimate + ")") : ""),
    h("div", { class: "muted small" }, noticedSeen(f)),
    editing && h("div", { style: "margin-top:8px" }, h("label", { class: "small" }, "The task will do this. Change it as you like."), fix),
    h("div", { class: "row", style: "margin-top:8px;flex-wrap:wrap;gap:8px" },
      f.fix && h("button", { class: "primary", onclick: act(async () => {
        const r = await go("do", editing ? { fix: fix.value } : {});
        noticedEditing.delete(f.id);
        return r;
      }, (r) => "Started task #" + r.task_id) }, editing ? "Start" : (f.kind === "habit" ? "Make the schedule" : "Do it")),
      f.fix && !editing && !opts.compact && h("button", { onclick: () => { noticedEditing.add(f.id); render(); } }, "Edit first"),
      editing && h("button", { onclick: () => { noticedEditing.delete(f.id); render(); } }, "Cancel"),
      f.kind === OWUI_KIND && h("button", { class: "primary", title: "Saves a copy of every model's settings under Forge's data folder first",
        onclick: act(() => api("POST", "/api/noticed/openwebui/off"), (r) => "Turned off on " + r.models + " model" + (r.models === 1 ? "" : "s") + ". Undo is on the Noticed page.") }, "Turn off"),
      f.link && h("a", Object.assign({ href: f.link, class: "button" }, web ? { target: "_blank", rel: "noopener" } : {}), web ? "Open" : "Show me"),
      !f.fix && f.kind !== OWUI_KIND && h("button", { onclick: act(() => go("done"), "Marked as seen") }, "Got it"),
      f.kind === OWUI_KIND && h("button", { onclick: act(() => go("done"), "Left as they are") }, "Keep them on"),
      h("button", { onclick: act(() => go("later"), "Back in a few days") }, "Later"),
      h("button", { class: "link", title: "Hide it and show fewer like it", onclick: act(() => go("drop"), "Noted: fewer like this") }, "Not interested")));
}

// Where Open WebUI answers, and Undo for the last Turn off.
function openWebuiCard(s, save) {
  const url = h("input", { type: "url", "data-keep": "noticed-owui-url", "aria-label": "Open WebUI address", placeholder: "http://localhost:3000" });
  url.value = s.openwebui_url || "";
  return h("div", { class: "card" },
    h("div", { class: "label-caps" }, "Open WebUI"),
    h("div", { class: "muted small" }, "Checks each night whether models may write tools that run on the server. Needs an admin's API key from Open WebUI (Settings › Account), saved with ",
      h("code", {}, "forge secrets set openwebui"), "."),
    h("label", { class: "small" }, "Address"), url,
    h("div", { class: "row", style: "gap:6px;flex-wrap:wrap;margin-top:6px" },
      h("button", { class: "small", onclick: save((x) => { x.openwebui_url = url.value.trim(); }) }, "Save address"),
      h("button", { class: "small", title: "Turns back on what Forge's last Turn off turned off",
        onclick: act(() => api("POST", "/api/noticed/openwebui/undo"), (r) => "Turned back on for " + r.models + " model" + (r.models === 1 ? "" : "s")) }, "Undo the last Turn off")));
}

async function noticedPage() {
  const n = await api("GET", "/api/noticed");
  noticedLooking = n.looking;
  const s = n.settings;
  const save = (change, done) => act(async () => {
    const next = JSON.parse(JSON.stringify(s));
    change(next);
    return api("POST", "/api/noticed/settings", next);
  }, done || "Saved");
  const last = n.last || {};
  const lines = (list) => (list || []).join("\n");
  const unlines = (text) => text.split("\n").map((x) => x.trim()).filter(Boolean);
  const listBox = (key, value, placeholder) => {
    const box = h("textarea", { rows: 3, "data-keep": "noticed-" + key, placeholder });
    box.value = lines(value);
    return box;
  };
  const folders = listBox("folders", s.watched_folders, "D:\\Inbox\nC:\\Users\\you\\Downloads");
  const topics = listBox("topics", s.news.topics, "local LLMs\nRust\nhome solar");
  const feeds = listBox("feeds", s.news.feeds, "https://example.com/feed.xml");
  const releases = listBox("releases", s.news.releases, "ollama/ollama");
  const skipApps = listBox("skip-apps", s.day.skip_apps, "KeePass.exe");
  const skipFolders = listBox("skip-folders", s.day.skip_folders, "D:\\Private");
  const models = [["", "Smallest on this PC"], ...n.models.map((m) => [m, m])];
  const check = (label, on, change, hint) => h("label", { class: "row small", style: "gap:8px;align-items:flex-start;flex-wrap:nowrap;margin:5px 0;color:var(--text)" },
    h("input", { type: "checkbox", style: "flex:none;margin-top:3px", checked: on || null, onchange: save(change) }),
    h("span", {}, label, hint ? h("span", { class: "muted" }, " · " + hint) : ""));
  const d = n.day || {};
  const learnedKinds = Object.entries(n.learned || {}).filter(([, t]) => t.dropped >= 3 && t.done === 0).map(([k]) => k);

  const aside = h("div", { class: "noticed-aside" },
    h("div", { class: "card" },
      h("div", { class: "label-caps" }, "What it may look at"),
      n.sources.map(([key, label]) => check(label, s.sources[key], (x) => { x.sources[key] = !s.sources[key]; },
        key === "news" ? "the only one that uses the internet" : key === "day" ? (n.windows ? "off until you turn it on" : "Windows only") : ""))),
    s.sources.openwebui && openWebuiCard(s, save),
    s.sources.folders && h("div", { class: "card" },
      h("div", { class: "label-caps" }, "Watched folders"),
      folders,
      h("button", { class: "small", style: "margin-top:6px", onclick: save((x) => { x.watched_folders = unlines(folders.value); }) }, "Save folders")),
    s.sources.news && h("div", { class: "card" },
      h("div", { class: "label-caps" }, "News for you"),
      h("label", { class: "small" }, "Your topics, one a line"), topics,
      check("Also pick topics from my memory", s.news.topics_from_memory, (x) => { x.news.topics_from_memory = !s.news.topics_from_memory; }, "a local model reads it; facts never leave this PC"),
      (s.news.memory_topics || []).length ? h("div", { class: "muted small" }, "Picked from memory: " + s.news.memory_topics.join(", ")) : "",
      h("label", { class: "small" }, "Releases of software you use (owner/name on GitHub)"), releases,
      h("label", { class: "small" }, "Feeds (RSS or Atom)"), feeds,
      check("Search the web for my topics", s.news.search, (x) => { x.news.search = !s.news.search; },
        n.search_key ? "sends only the topic words to Brave" : "needs a Brave key (secret 'brave')"),
      h("button", { class: "small", style: "margin-top:6px", onclick: save((x) => {
        x.news.topics = unlines(topics.value); x.news.feeds = unlines(feeds.value); x.news.releases = unlines(releases.value);
      }) }, "Save news settings")),
    s.sources.day && h("div", { class: "card" },
      h("div", { class: "label-caps" }, "Watch my day"),
      !d.supported && h("div", { class: "muted small" }, "Works on Windows; nothing is recorded on this system."),
      h("div", { class: "small" }, d.paused_until ? "Paused until " + localTime(d.paused_until) + "." : (d.samples ? d.samples + " minutes noted today." : "Nothing noted yet today.")),
      (d.apps || []).length ? h("div", { class: "muted small" }, d.apps.map((a) => a.app.replace(/\.exe$/i, "") + " " + a.minutes + " min").join(" · ")) : "",
      (d.notes || []).filter((x) => x.note).slice(0, 3).map((x) => h("div", { class: "small", style: "margin-top:4px" }, localTime(x.at) + ": " + x.note)),
      h("div", { class: "row", style: "gap:6px;flex-wrap:wrap;margin-top:8px" },
        d.paused_until ? h("button", { class: "small", onclick: act(() => api("POST", "/api/noticed/day/pause", { minutes: 0 }), "Watching again") }, "Resume")
          : [h("button", { class: "small", onclick: act(() => api("POST", "/api/noticed/day/pause", { minutes: 60 }), "Paused for an hour") }, "Pause 1 h"),
             h("button", { class: "small", onclick: act(() => api("POST", "/api/noticed/day/pause", { minutes: 60 * 24 }), "Paused for a day") }, "Pause today")],
        h("button", { class: "small", onclick: act(() => api("POST", "/api/noticed/day/forget"), "Today's log is gone") }, "Forget today")),
      check("Keep window titles", s.day.titles, (x) => { x.day.titles = !s.day.titles; }, "off: only the program's name"),
      h("label", { class: "small" }, "Never note these programs"), skipApps,
      h("label", { class: "small" }, "Never look in these folders"), skipFolders,
      field("Sum up every", select([["15", "15 minutes"], ["30", "30 minutes"], ["60", "hour"]], String(s.day.every_minutes), { id: "noticed-every" })),
      field("Small model for it", select(models, s.day.model || "", { id: "noticed-day-model" })),
      h("button", { class: "small", style: "margin-top:6px", onclick: save((x) => {
        x.day.skip_apps = unlines(skipApps.value); x.day.skip_folders = unlines(skipFolders.value);
        x.day.every_minutes = Number(document.getElementById("noticed-every").value);
        x.day.model = document.getElementById("noticed-day-model").value || null;
      }) }, "Save"),
      h("div", { class: "muted small", style: "margin-top:6px" }, "Once a minute: the program in front and its title. No screenshots, no keystrokes. Kept on this PC for " + s.day.keep_days + " days. Pauses for full-screen games.")),
    h("div", { class: "card" },
      h("div", { class: "label-caps" }, "Limits"),
      check("Look every night", s.enabled, (x) => { x.enabled = !s.enabled; }),
      field("After", select([...Array(24).keys()].map((i) => [String(i), String(i).padStart(2, "0") + ":00"]), String(s.hour), { onchange: (e) => save((x) => { x.hour = Number(e.target.value); })() })),
      field("At most a day", select([["3", "3 suggestions"], ["5", "5 suggestions"], ["8", "8 suggestions"]], String(s.max_per_day), { onchange: (e) => save((x) => { x.max_per_day = Number(e.target.value); })() })),
      field("Model for news", select(models, s.model || "", { onchange: (e) => save((x) => { x.model = e.target.value || null; })() })),
      h("ul", { class: "small muted", style: "margin:8px 0 0 16px;padding:0" },
        h("li", {}, "Only when the PC has been idle " + s.idle_minutes + " minutes and no task runs"),
        h("li", {}, "Looks only, never changes anything"),
        h("li", {}, "Local models only; only news uses the internet"),
        h("li", {}, "Each look updates what is showing and puts away what it no longer sees"),
        h("li", {}, "\u201cNot interested\u201d teaches it to stop")),
      learnedKinds.length ? h("div", { class: "muted small", style: "margin-top:6px" }, "No longer shown: " + learnedKinds.join(", ")) : ""),
    h("div", { class: "card small" },
      h("div", { class: "label-caps" }, "Last look"),
      last.at ? h("div", {}, (last.by_hand ? "By hand " : "") + localTime(last.at) + " · " + last.checked.length + " sources in " + Math.max(1, Math.round(last.seconds / 60)) + " min · " + last.found + " findings, kept " + last.kept + " new"
        + (last.refreshed && last.refreshed.updated ? ", updated " + last.refreshed.updated : "")
        + (last.refreshed && last.refreshed.gone ? ", " + last.refreshed.gone + " no longer seen" : ""))
        : h("div", { class: "muted" }, "Not yet. The first look is tonight, or press Look now."),
      last.at && h("details", { style: "margin-top:6px" }, h("summary", {}, "What it looked at"),
        last.checked.map((c) => h("div", { style: "margin-top:6px" },
          h("b", {}, NOTICED_FROM[c.source] || c.source), ": " + c.found + " found",
          c.looked_at.map((l) => h("div", { class: "muted" }, "\u2022 " + l)),
          c.note && h("div", { class: "muted" }, "Note: " + c.note))))));

  return h("div", {},
    h("div", { class: "row spread" },
      h("h1", {}, "Forge noticed"),
      h("button", { disabled: n.looking || null, onclick: act(async () => { noticedLooking = true; return api("POST", "/api/noticed/look"); }, "Looking now; this takes a minute or two") }, n.looking ? "Looking\u2026" : "Look now")),
    h("p", { class: "muted", style: "margin-top:-6px" }, "Things it found that it thinks it can fix or you would want to know. Nothing runs until you say so."),
    h("div", { class: "task-grid" },
      h("div", {},
        n.findings.length ? n.findings.map((f) => noticedCard(f)) : empty(s.enabled ? "Nothing new. It looks again tonight while the PC is idle." : "The nightly look is off. Turn it on under Limits."),
        n.recent.length ? h("details", { style: "margin-top:16px" }, h("summary", { class: "small muted" }, "Dealt with lately (" + n.recent.length + ")"),
          n.recent.map((f) => h("div", { class: "small row spread", style: "margin:4px 0" },
            h("span", {}, f.title),
            h("span", { class: "muted" }, f.status === "dropped" ? "not interested" : f.status === "gone" ? "no longer seen " + ago(f.updated_at) : f.task_id ? h("a", { href: "#/tasks/" + f.task_id }, "task #" + f.task_id) : f.status)))) : ""),
      aside));
}

// ---------- Connections ----------

// Tools linked once (a calendar, the weather, feeds, web APIs such as a
// task manager, MCP servers), then given to Noticed, every task or some
// projects. The draft being added or edited lives here, so the page's own
// refreshes never lose what you typed.
let connDraft = null;      // { connection, isNew, places }
let connPicked = null;     // name of the connection shown on the right
let connTest = {};         // name -> { ok, text | error }
let connBriefProject = "";
const CONN_LEVELS = [["none", "Not used"], ["read", "Read"], ["change", "Read + change (asks)"]];
const CONN_KIND = { calendar: "iCal link", weather: "Open-Meteo", feed: "RSS / Atom", web_api: "web API", mcp: "MCP server" };

function connStatus(c) {
  if (c.disabled) return h("span", { class: "pill" }, "off");
  if (c.last_error) return h("span", { class: "pill failed", title: c.last_error }, "not working");
  if (c.last_read) return h("span", { class: "pill done" }, "working \u00b7 read " + ago(c.last_read));
  return h("span", { class: "pill" }, "not read yet");
}

function connUsedBy(c) {
  const a = c.access || {};
  const chips = [];
  if (a.noticed) chips.push("Noticed");
  if (a.tasks && a.tasks !== "none") chips.push("every project \u00b7 " + (a.tasks === "change" ? "read and change" : "read"));
  for (const [p, l] of Object.entries(a.projects || {})) chips.push(p + " \u00b7 " + (l === "none" ? "not used" : l === "change" ? "read and change" : "read"));
  if (a.cloud) chips.push("cloud models too");
  return h("div", { class: "row", style: "gap:6px;flex-wrap:wrap;margin-top:8px" },
    h("span", { class: "muted small" }, "Used by"),
    chips.length ? chips.map((t) => h("span", { class: "conn-chip" }, t)) : h("span", { class: "muted small" }, "nobody yet"));
}

function connEditor(n) {
  const d = connDraft, c = d.connection;
  c.access = c.access || { noticed: false, tasks: "none", projects: {}, cloud: false };
  const a = c.access;
  const set = (k) => (e) => { c[k] = e.target.value; };
  const input = (label, key, attrs) => field(label, h("input", Object.assign({ value: c[key] == null ? "" : String(c[key]), "data-keep": "conn-" + key, oninput: set(key) }, attrs || {})));
  const kindFields = [];
  if (c.kind === "calendar" || c.kind === "feed") {
    kindFields.push(input(c.kind === "calendar" ? "iCal address (or secret:NAME if it is private)" : "Feed address", "url", { placeholder: "https://\u2026" }));
  } else if (c.kind === "weather") {
    const q = h("input", { value: c.place || "", "data-keep": "conn-place", placeholder: "Auckland", oninput: set("place") });
    kindFields.push(field("Place", h("div", { class: "row", style: "gap:8px;flex-wrap:nowrap" }, q,
      h("button", { onclick: act(async () => {
        const r = await api("GET", "/api/connections/places?q=" + encodeURIComponent(q.value));
        d.places = r.places; render();
        return r;
      }, (r) => r.places.length ? "Pick the right one" : "No place by that name") }, "Find"))));
    if (d.places && d.places.length) kindFields.push(h("div", { class: "row", style: "gap:6px;flex-wrap:wrap" },
      d.places.map((p) => h("button", { class: "small", onclick: () => { c.place = p.name; c.latitude = p.latitude; c.longitude = p.longitude; d.places = null; render(); } }, p.name))));
    if (c.latitude || c.longitude) kindFields.push(h("div", { class: "muted small" }, "At " + Number(c.latitude).toFixed(3) + ", " + Number(c.longitude).toFixed(3) + ". Only this position is sent to Open-Meteo."));
  } else if (c.kind === "web_api") {
    kindFields.push(input("API address", "base_url", { placeholder: "https://api.example.com/v1" }));
    kindFields.push(h("div", { class: "row", style: "gap:8px;align-items:flex-end" },
      input("Key header", "auth_header", { placeholder: "Authorization" }),
      input("Before the key", "auth_prefix", { placeholder: "Bearer " }),
      input("Key (in Forge's secrets)", "secret", { placeholder: "secret:todoist" })));
    const paths = h("textarea", { rows: 2, "data-keep": "conn-paths", oninput: (e) => { c.read_paths = e.target.value.split("\n").map((x) => x.trim()).filter(Boolean); } });
    paths.value = (c.read_paths || []).join("\n");
    kindFields.push(field("Paths tasks may read, one a line (empty: any)", paths));
    const guide = h("textarea", { rows: 3, "data-keep": "conn-guide", oninput: set("guide") });
    guide.value = c.guide || "";
    kindFields.push(field("How to use it, for the model (what each path gives, how to add or change)", guide));
  } else if (c.kind === "mcp") {
    kindFields.push(field("MCP server (from forge.toml)", select((n.mcp_servers || []).map((m) => [m, m]), c.server || "", { onchange: set("server") })));
  }
  const levelSel = (value, onchange, extra) => select((extra || []).concat(c.kind === "web_api" ? CONN_LEVELS : CONN_LEVELS.slice(0, 2)), value, { onchange });
  const rows = (n.projects || []).map((p) => h("tr", {},
    h("td", {}, p),
    h("td", {}, levelSel(a.projects[p] || "", (e) => { if (e.target.value) a.projects[p] = e.target.value; else delete a.projects[p]; }, [["", "Same as every project"]]))));
  const check = (label, key) => h("label", { class: "row small", style: "gap:8px;flex-wrap:nowrap" },
    h("input", { type: "checkbox", checked: a[key] || null, onchange: (e) => { a[key] = e.target.checked; } }), label);
  return h("div", { class: "card" },
    h("div", { class: "label-caps" }, d.isNew ? "Add " + (CONN_KIND[c.kind] || c.kind) : "Change " + (c.title || c.name)),
    d.help ? h("div", { class: "muted small", style: "margin-bottom:8px" }, d.help) : "",
    h("div", { class: "row", style: "gap:8px;align-items:flex-end" },
      input("Name the model uses", "name", { placeholder: "calendar", disabled: d.isNew ? null : true }),
      input("Title", "title", { placeholder: "Family calendar" })),
    input("What it gives, in a line (shown to models)", "about", { placeholder: "Events for the next two weeks" }),
    kindFields,
    h("div", { class: "label-caps", style: "margin-top:14px" }, "Who may use it"),
    check("Forge noticed, on its nightly look", "noticed"),
    h("table", { class: "conn-access" },
      h("thead", {}, h("tr", {}, h("th", {}, "Tasks in"), h("th", {}, "May"))),
      h("tbody", {},
        h("tr", {}, h("td", {}, h("b", {}, "Every project")), h("td", {}, levelSel(a.tasks || "none", (e) => { a.tasks = e.target.value; }))),
        rows)),
    check("Cloud models may see what it returns (off: only models on your PCs)", "cloud"),
    h("div", { class: "row", style: "gap:8px;margin-top:12px" },
      h("button", { class: "primary", onclick: act(async () => {
        const r = await api("POST", "/api/connections", c);
        connPicked = r.connection.name; connDraft = null;
        return r;
      }, "Saved. Tasks starting from now see it.") }, "Save"),
      h("button", { onclick: () => { connDraft = null; render(); } }, "Cancel")));
}

function connDetail(c, n) {
  const t = connTest[c.name];
  const reads = (n.reads || []).filter((r) => r.connection === c.name).slice(0, 8);
  return h("div", { class: "card" },
    h("div", { class: "row spread" }, h("h3", {}, c.title || c.name), connStatus(c)),
    h("div", { class: "muted small" }, "Name for models: " + c.name + " \u00b7 " + (CONN_KIND[c.kind] || c.kind)),
    c.last_error ? h("div", { class: "small", style: "color:var(--bad);margin-top:6px" }, c.last_error) : "",
    h("div", { class: "row", style: "gap:8px;margin-top:10px;flex-wrap:wrap" },
      c.kind !== "mcp" && h("button", { onclick: act(async () => { connTest[c.name] = await api("POST", "/api/connections/" + c.name + "/test", {}); return connTest[c.name]; }, (r) => r.ok ? "It works" : "It did not work") }, "Test it"),
      h("button", { onclick: () => { connDraft = { connection: JSON.parse(JSON.stringify(c)), isNew: false }; render(); } }, "Change"),
      h("button", { onclick: act(async () => { const r = await api("POST", "/api/connections", Object.assign({}, c, { disabled: !c.disabled })); return r; }, c.disabled ? "Turned on" : "Turned off") }, c.disabled ? "Turn on" : "Turn off"),
      h("button", { class: "link", style: "color:var(--bad)", onclick: act(async () => { const r = await api("DELETE", "/api/connections/" + c.name); connPicked = null; return r; }, "Removed") }, "Remove")),
    t ? h("details", { open: true, style: "margin-top:10px" }, h("summary", { class: "small" }, t.ok ? "What a task gets when it reads it" : "What went wrong"),
      h("pre", { class: "request" }, t.ok ? t.text : t.error)) : "",
    h("div", { class: "label-caps", style: "margin-top:14px" }, "What it read lately"),
    reads.length ? h("ul", { class: "evidence" }, reads.map((r) => h("li", {},
      (r.who.startsWith("task #") ? h("a", { href: "#/tasks/" + r.who.slice(6) }, r.who) : r.who),
      (r.what ? ": " + r.what : ""), " \u00b7 ", r.ok ? r.chars + " characters" : h("span", { style: "color:var(--bad)" }, r.note || "failed"),
      h("span", { class: "muted" }, " \u00b7 " + ago(r.at))))) : h("div", { class: "muted small" }, "Nothing yet."));
}

async function connectionsPage() {
  const n = await api("GET", "/api/connections");
  const list = n.connections || [];
  if (connPicked && !list.some((c) => c.name === connPicked)) connPicked = null;
  if (!connPicked && list.length) connPicked = list[0].name;
  const picked = list.find((c) => c.name === connPicked);
  const project = connBriefProject || (n.projects || [])[0] || "inbox";
  const brief = await api("GET", "/api/connections/brief?project=" + encodeURIComponent(project));
  const limited = new Set(list.filter((c) => c.kind === "mcp").map((c) => c.server));
  const openServers = (n.mcp_servers || []).filter((m) => !limited.has(m));
  const start = (t) => () => {
    const c = JSON.parse(JSON.stringify(t.connection));
    let name = c.name, i = 2;
    while (list.some((x) => x.name === name)) name = c.name + "-" + i++;
    c.name = name;
    c.access = { noticed: t.id !== "web-api", tasks: "read", projects: {}, cloud: t.id === "weather" };
    connDraft = { connection: c, isNew: true, help: t.help };
    render();
  };

  const left = h("div", {},
    h("div", { class: "label-caps" }, "Linked (" + list.length + ")"),
    list.length ? list.map((c) => h("div", { class: "card conn" + (c.name === connPicked ? " picked" : ""), onclick: () => { connPicked = c.name; connDraft = null; render(); } },
      h("div", { class: "row spread" },
        h("div", { class: "row", style: "gap:8px" }, h("h3", {}, c.title || c.name), h("span", { class: "conn-chip" }, CONN_KIND[c.kind] || c.kind)),
        connStatus(c)),
      c.about ? h("div", { class: "small", style: "margin-top:4px" }, c.about) : "",
      connUsedBy(c))) : empty("Nothing linked yet. Pick something below to add it."),
    h("div", { class: "label-caps", style: "margin-top:18px" }, "Add"),
    h("div", { class: "conn-add" },
      (n.templates || []).map((t) => h("div", { class: "card" },
        h("h3", {}, t.title), h("div", { class: "muted small" }, t.about),
        h("button", { style: "margin-top:8px", onclick: start(t) }, "Add"))),
      h("div", { class: "card" }, h("h3", {}, "MCP server"),
        h("div", { class: "muted small" }, openServers.length ? "Servers in forge.toml are open to every task until you add one here: " + openServers.join(", ") + "." : "Add servers to forge.toml as [[mcp_servers]]; then choose here which projects get them."),
        openServers.length ? h("button", { style: "margin-top:8px", onclick: start({ id: "mcp", connection: { name: openServers[0], title: openServers[0], kind: "mcp", server: openServers[0] } }) }, "Choose who gets it") : ""),
      h("div", { class: "card" }, h("h3", {}, "TAPO cameras"),
        h("div", { class: "muted small" }, "Through Home Assistant's TP-Link integration, once it is set up: motion and person events as sensors. Direct support may come later."))));

  const right = h("div", { class: "noticed-aside" },
    connDraft ? connEditor(n) : picked ? connDetail(picked, n) : "",
    h("div", { class: "card" },
      h("div", { class: "label-caps" }, "What a task is told"),
      h("div", { class: "row small", style: "gap:8px" }, "A task in", select((n.projects || ["inbox"]).map((p) => [p, p]), project, { onchange: (e) => { connBriefProject = e.target.value; render(); } })),
      h("pre", { class: "request", style: "margin-top:8px;max-height:none" }, brief.text || "No connections for this project. Tasks here are not told about any."),
      brief.mcp_servers && brief.mcp_servers.length ? h("div", { class: "muted small" }, "MCP servers it gets: " + brief.mcp_servers.join(", ")) : ""),
    h("div", { class: "card small" },
      h("div", { class: "label-caps" }, "How it fits together"),
      h("ul", { style: "margin:0 0 0 16px;padding:0" },
        h("li", {}, "Link a tool once. Keys go in Forge's secrets (forge secrets set NAME), never in memory or here."),
        h("li", {}, "Choose who may use it. A task only sees the connections its project has, and is told about them in its instructions."),
        h("li", {}, "Reading never asks. A change (adding a to-do) asks you every time."),
        h("li", {}, "Every read is logged under What it read lately."))));

  return h("div", {},
    h("h1", {}, "Connections"),
    h("p", { class: "muted", style: "margin-top:-6px" }, "Link your calendar, task manager, news and more once, then choose who may use each: Noticed, every task, or only some projects."),
    h("div", { class: "task-grid" }, left, right));
}

// ---------- Quick capture ----------

// A box to jot a task down fast: Ctrl+Alt+F anywhere on the PC (with the
// tray icon running), or N in this window. Enter starts it, Shift+Enter
// adds a line, Esc goes back. Ctrl+Alt+S snips part of the screen and
// opens it here with the picture; pasting a picture adds it too.
let captured = [];
// The picture waiting to go with the next task: { name, path }.
let captureSnip = null;

async function snipPreview(name) {
  const img = h("img", { alt: "The picture that goes with the task", class: "snip-img" });
  fetch("/api/snips/" + encodeURIComponent(name), { headers: { Authorization: "Bearer " + token } })
    .then((r) => (r.ok ? r.blob() : null))
    .then((b) => { if (b) img.src = URL.createObjectURL(b); });
  return img;
}

// A picture pasted into the box: kept as a snip.
async function pasteSnip(e) {
  const item = [...((e.clipboardData && e.clipboardData.items) || [])].find((i) => i.kind === "file" && /^image\//.test(i.type));
  if (!item) return;
  e.preventDefault();
  const file = item.getAsFile();
  const res = await fetch("/api/snips", { method: "POST", headers: { Authorization: "Bearer " + token, "Content-Type": file.type }, body: file });
  const r = await res.json().catch(() => ({}));
  if (!res.ok) return toast(r.error || "Could not keep the picture", true);
  captureSnip = { name: r.name, path: r.path };
  toast("Picture added");
  render();
}

async function capture() {
  // Opened by the tray after a snip: #/capture/snip-…
  if (view.arg && view.arg !== (captureSnip && captureSnip.name)) {
    try { captureSnip = await api("GET", "/api/snips/" + encodeURIComponent(view.arg) + "/path"); } catch (e) { toast(e.message, true); }
  }
  const projects = (await loadProjects()).projects;
  const project = select([["inbox", "Inbox"], ...projects.filter((p) => p.name !== "inbox").map((p) => [p.name, p.name])],
    currentProject || "inbox", { "data-keep": "cap-project", "aria-label": "Project" });
  const text = h("textarea", { "data-keep": "cap-text", rows: 3, placeholder: captureSnip ? "What do you want to know about the picture? e.g. Why does this fail, and what's the fix?" : "What needs doing? Enter starts it; Shift+Enter for a new line. Paste a picture to add it." });
  const think = thinkSelect(askThink, { class: "chip-select" });
  think.addEventListener("change", () => { askThink = think.value; });
  const add = async (queue) => {
    const spec = text.value.trim() || (captureSnip ? "What does this picture show, and is anything wrong in it? If something failed, say why and how to fix it." : "");
    if (!spec) return;
    const snip = captureSnip;
    // With a picture: add it before the task starts, so its first run sees it.
    const t = await api("POST", "/api/tasks", { project: project.value, title: spec.split("\n")[0].slice(0, 80), spec, queue: queue && !snip, think: askThink || null });
    if (snip) {
      await api("POST", `/api/tasks/${t.id}/notes`, { kind: "attachment", body: snip.path });
      if (queue) await api("POST", `/api/tasks/${t.id}/queue`);
    }
    captured.unshift({ id: t.id, title: t.title, queued: queue, snip: !!snip });
    text.value = ""; captureSnip = null; askThink = "";
    if (view.arg) { location.hash = "#/capture"; }
    toast(queue ? "Started #" + t.id : "Saved #" + t.id + " for later");
    render();
  };
  text.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); add(true).catch(handleError); }
    if (e.key === "Escape") history.length > 1 ? history.back() : (location.hash = "#/");
  });
  text.addEventListener("paste", (e) => { pasteSnip(e).catch(handleError); });
  setTimeout(() => text.focus(), 0);
  return h("div", { class: "capture" },
    h("h1", {}, captureSnip ? "Snip and ask" : "Quick capture"),
    h("div", { class: "card" },
      captureSnip && h("div", { class: "snip-box" }, await snipPreview(captureSnip.name),
        h("div", { class: "muted small" }, "Goes with the task as a picture. A model that can see reads it; for others Forge reads the text in it first.",
          " ", h("button", { type: "button", class: "link small", onclick: () => { captureSnip = null; if (view.arg) location.hash = "#/capture"; else render(); } }, "Remove picture"))),
      text,
      h("div", { class: "row", style: "margin-top:8px" },
        h("div", { class: "grow" }, project),
        think,
        h("button", { onclick: () => add(false).catch(handleError), title: "Keep it in the project without starting it" }, "Save for later"),
        h("button", { class: "primary", onclick: () => add(true).catch(handleError) }, captureSnip ? "Ask" : "Start"))),
    captured.length ? h("div", {}, h("h2", {}, "Just added"),
      captured.slice(0, 8).map((c) => h("div", { class: "card clickable", onclick: () => (location.hash = "#/tasks/" + c.id) },
        h("span", {}, "#" + c.id + " " + c.title), h("span", { class: "muted small" }, (c.queued ? "  started" : "  saved for later") + (c.snip ? ", with its picture" : "")))))
      : h("p", { class: "muted small" }, "Ctrl+Alt+F opens this box from anywhere on the PC while the Forge tray icon is running, and Ctrl+Alt+S snips part of the screen to ask about it. In this window, press N."));
}

// N opens quick capture, unless you are typing somewhere.
document.addEventListener("keydown", (e) => {
  if (e.key !== "n" || e.ctrlKey || e.metaKey || e.altKey) return;
  const t = e.target;
  if (t && (t.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(t.tagName))) return;
  if (!token || view.name === "capture" || view.name === "mini") return;
  e.preventDefault();
  goNewAsk();
});
