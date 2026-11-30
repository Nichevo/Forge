// The Forge window. Plain JavaScript, no build step. Everything shown is
// built with DOM calls and textContent, never innerHTML, because task
// output comes from models and web pages.
"use strict";

const TOKEN_KEY = "forge-token";
let token = "";
let status = null;
let refreshTimer = null;
let view = { name: "home", arg: null };

// ---------- helpers ----------

function h(tag, attrs, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (v === null || v === undefined || v === false) continue;
    if (k === "class") el.className = v;
    else if (k === "style") el.style.cssText = v; // CSSOM, allowed by the page's CSP
    else if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "value") el.value = v;
    else el.setAttribute(k, v === true ? "" : v);
  }
  for (const c of children.flat(Infinity)) {
    if (c === null || c === undefined || c === false) continue;
    el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return el;
}

function readStore(key) {
  try { return localStorage.getItem(key) || ""; } catch { return ""; }
}
function writeStore(key, value) {
  try { value ? localStorage.setItem(key, value) : localStorage.removeItem(key); } catch {}
}

function toast(msg, isError) {
  const t = document.getElementById("toast");
  t.textContent = msg;
  t.className = isError ? "error" : "";
  t.hidden = false;
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => { t.hidden = true; }, isError ? 7000 : 3000);
}

class NeedToken extends Error {}

async function api(method, path, body) {
  const res = await fetch(path, {
    method,
    headers: Object.assign(
      { Authorization: "Bearer " + token },
      body === undefined ? {} : { "Content-Type": "application/json" }
    ),
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (res.status === 401) throw new NeedToken("This window needs its token again.");
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || res.status + " " + res.statusText);
  return data;
}

// Run an action from a button: disable it, show errors, refresh after.
function act(fn, done) {
  return async (ev) => {
    const btn = ev && ev.currentTarget;
    if (btn) btn.disabled = true;
    try {
      const r = await fn();
      if (done) toast(typeof done === "function" ? done(r) : done);
      await refreshStatus();
      render();
    } catch (e) {
      handleError(e);
    } finally {
      if (btn) btn.disabled = false;
    }
  };
}

function handleError(e) {
  if (e instanceof NeedToken) { token = ""; writeStore(TOKEN_KEY, ""); showConnect(e.message); return; }
  toast(e.message || String(e), true);
}

function ago(iso) {
  if (!iso) return "";
  const s = (Date.now() - new Date(iso).getTime()) / 1000;
  if (s < 60) return "just now";
  if (s < 3600) return Math.floor(s / 60) + " min ago";
  if (s < 86400) return Math.floor(s / 3600) + " h ago";
  return Math.floor(s / 86400) + " d ago";
}

function pill(s) { return h("span", { class: "pill " + s }, String(s).replace("-", " ")); }
function gb(mb) { return (mb / 1024).toFixed(1); }
function empty(text) { return h("div", { class: "empty" }, text); }

function field(labelText, input) { return h("div", {}, h("label", {}, labelText), input); }
function select(options, value, attrs) {
  return h("select", attrs || {}, options.map(([v, t]) => h("option", { value: v, selected: v === value }, t)));
}

// ---------- token and start ----------

function takeTokenFromUrl() {
  const m = location.hash.match(/token=([A-Za-z0-9_]+)/);
  if (m) {
    writeStore(TOKEN_KEY, m[1]);
    history.replaceState(null, "", location.pathname + "#/");
  }
  token = readStore(TOKEN_KEY);
}

function showConnect(message) {
  clearInterval(refreshTimer);
  const input = h("input", { placeholder: "forge_...", autocomplete: "off" });
  const main = document.getElementById("main");
  main.replaceChildren(
    h("div", { class: "token-box card" },
      h("h1", {}, "Connect to Forge"),
      h("p", { class: "muted" }, message ||
        "On the main PC, open Forge from the Start menu and this is done for you. On another device, pair it in Settings on the main PC and paste the token here."),
      field("Device token", input),
      h("div", { class: "row", style: "margin-top:12px" },
        h("button", { class: "primary", onclick: () => {
          token = input.value.trim();
          writeStore(TOKEN_KEY, token);
          start();
        } }, "Connect"))
    )
  );
}

async function start() {
  if (!token) return showConnect();
  try {
    await refreshStatus();
  } catch (e) {
    return handleError(e);
  }
  route();
  clearInterval(refreshTimer);
  refreshTimer = setInterval(async () => {
    try {
      await refreshStatus();
      if (view.name === "home" || view.name === "system" || (view.name === "task" && isLive(view.arg))) render();
    } catch (e) {
      if (e instanceof NeedToken) handleError(e);
    }
  }, 2000);
}

function isLive(id) {
  return status && status.running.some((r) => String(r.task_id) === String(id));
}

async function refreshStatus() {
  status = await api("GET", "/api/status");
  drawSidebar();
}

// ---------- sidebar ----------

function drawSidebar() {
  const gpus = [];
  for (const g of status.gpus || []) gpus.push(["This PC", g]);
  for (const a of status.agents || []) {
    for (const g of (a.report && a.report.gpus) || []) gpus.push([a.backend, g]);
  }
  document.getElementById("gpus").replaceChildren(
    ...(gpus.length ? gpus.map(([place, g]) => {
      const pct = g.vram_total_mb ? Math.round((100 * g.vram_used_mb) / g.vram_total_mb) : 0;
      return h("div", { class: "gpu", title: g.name },
        h("div", { class: "label" }, h("span", {}, place + " · " + g.name.replace("NVIDIA GeForce ", "")),
          h("span", {}, gb(g.vram_used_mb) + "/" + gb(g.vram_total_mb) + " GB")),
        h("div", { class: "bar" }, h("div", { style: "width:" + pct + "%" })));
    }) : [h("div", { class: "gpu" }, h("div", { class: "label" }, "No GPU readings"))])
  );
  drawMeters();
  const v = document.getElementById("version");
  v.replaceChildren("Forge " + status.version,
    status.update_available ? h("div", {}, h("a", { href: "#/settings" }, "Update to " + status.update_available.version)) : "");
  const waiting = (status.pending_approvals || []).length + (status.waiting || []).length;
  const home = document.querySelector('#nav a[data-view="home"]');
  home.replaceChildren("Home", waiting ? h("span", { class: "count" }, waiting) : "");
  document.title = waiting ? `(${waiting}) Forge` : "Forge";
}

// ---------- routing ----------

function route() {
  const parts = location.hash.replace(/^#\/?/, "").split("/");
  const name = parts[0] || "home";
  view = { name: name === "tasks" && parts[1] ? "task" : name, arg: parts[1] || null };
  for (const a of document.querySelectorAll("#nav a")) {
    a.classList.toggle("active", a.dataset.view === (view.name === "task" ? "tasks" : view.name));
  }
  render(true);
}

let renderSeq = 0;
async function render(fresh) {
  if (!status) return;
  const seq = ++renderSeq;
  const views = { home, tasks, task, playbooks, models, memory, system, settings };
  const fn = views[view.name] || home;
  try {
    const node = await fn(view.arg, fresh);
    if (seq !== renderSeq || !node) return;
    const main = document.getElementById("main");
    // Keep what the person is typing when the page refreshes itself.
    const keep = [...main.querySelectorAll("[data-keep]")].map((el) => [el.dataset.keep, el.value]);
    const focused = document.activeElement && document.activeElement.dataset.keep;
    main.replaceChildren(node);
    for (const [k, v] of keep) {
      const el = main.querySelector(`[data-keep="${k}"]`);
      if (el && v) el.value = v;
    }
    if (focused) { const el = main.querySelector(`[data-keep="${focused}"]`); if (el) el.focus(); }
  } catch (e) {
    handleError(e);
  }
}

// ---------- Home ----------

let rolesCache = null;
async function roleOptions() {
  if (!rolesCache) rolesCache = await api("GET", "/api/roles");
  return [["", "Any (chat)"], ...rolesCache.map((r) => [r.name, r.name + " · " + r.description])];
}

async function home() {
  const s = status;
  const approvals = s.pending_approvals || [];
  const waiting = s.waiting || [];
  const prompt = h("textarea", { "data-keep": "new-prompt", placeholder: "What do you want done? e.g. Compare SQLite and DuckDB for a small app" });
  const role = select(await roleOptions(), "", { "data-keep": "new-role" });
  return h("div", {},
    h("h1", {}, "Home"),
    s.update_available && h("div", { class: "banner row spread" },
      h("span", {}, "Forge " + s.update_available.version + " is out."),
      h("a", { href: "#/settings" }, "Update")),
    h("div", { class: "card" },
      prompt,
      h("div", { class: "row", style: "margin-top:8px" },
        h("div", { class: "grow" }, role),
        h("button", { class: "primary", onclick: act(async () => {
          const text = prompt.value.trim();
          if (!text) throw new Error("Say what you want done first.");
          const firstLine = text.split("\n")[0].slice(0, 80);
          const t = await api("POST", "/api/tasks", {
            project: "inbox", title: firstLine, spec: text, role: role.value || null, queue: true,
          });
          prompt.value = "";
          location.hash = "#/tasks/" + t.id;
        }, "Started") }, "Start"))),
    h("h2", {}, "Waiting for you"),
    approvals.length || waiting.length ? h("div", {},
      approvals.map(approvalCard),
      waiting.map((t) => h("div", { class: "card attention clickable", onclick: () => (location.hash = "#/tasks/" + t.id) },
        h("div", { class: "row spread" }, h("h3", {}, "#" + t.id + " " + t.title), pill(t.status)),
        h("div", { class: "muted small" }, t.backend === "you" ? "Assigned to you" : "Has a question for you")))
    ) : empty("Nothing needs you right now."),
    h("h2", {}, "Running"),
    s.running.length ? s.running.map((r) => h("div", { class: "card clickable", onclick: () => (location.hash = "#/tasks/" + r.task_id) },
      h("div", { class: "row spread" }, h("h3", {}, "#" + r.task_id + " " + r.title), h("span", { class: "muted small" }, r.model + " on " + r.backend + " · " + ago(r.started_at))),
      r.live ? h("pre", { class: "live" }, r.live) : h("div", { class: "muted small" }, "Starting...")))
      : empty(s.queued ? s.queued + " queued, waiting for room on a GPU." : "Nothing is running."),
    (s.missed_schedules || []).length ? h("div", {},
      h("h2", {}, "Caught up"),
      s.missed_schedules.map((m) => h("div", { class: "card small" },
        `Schedule "${m.schedule}" missed ${m.missed} time(s) while the PC was off; ran once as task #${m.caught_up_as_task}.`))) : ""
  );
}

function approvalCard(a) {
  return h("div", { class: "card attention" },
    h("div", { class: "row spread" },
      h("h3", {}, "Task #" + a.task_id + " wants to " + a.action),
      h("span", { class: "muted small" }, ago(a.created_at))),
    a.reason && h("div", { class: "muted" }, a.reason),
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/approvals/" + a.id, { allow: true }), "Allowed") }, "Allow"),
      h("button", { class: "danger", onclick: act(() => api("POST", "/api/approvals/" + a.id, { allow: false }), "Refused") }, "Refuse"),
      h("a", { href: "#/tasks/" + a.task_id, class: "small" }, "Open task")));
}

// ---------- Tasks ----------

let taskFilter = "";
async function tasks() {
  const list = await api("GET", "/api/tasks" + (taskFilter ? "?status=" + taskFilter : ""));
  list.sort((a, b) => b.id - a.id);
  const filters = [["", "All"], ["running", "Running"], ["queued", "Queued"], ["waiting", "Waiting for you"], ["done", "Done"], ["failed", "Failed"], ["handed-back", "Handed back"]];
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", {}, "Tasks"), h("button", { class: "primary", onclick: () => (location.hash = "#/") }, "New task")),
    h("div", { class: "tabs" }, filters.map(([v, t]) =>
      h("button", { class: taskFilter === v ? "on" : "", onclick: () => { taskFilter = v; render(); } }, t))),
    list.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "#"), h("th", {}, "Task"), h("th", {}, "Status"), h("th", {}, "Project"), h("th", {}, "Role"), h("th", {}, "Updated")),
      list.slice(0, 300).map((t) => h("tr", { class: "clickable", onclick: () => (location.hash = "#/tasks/" + t.id) },
        h("td", {}, t.id), h("td", {}, t.title), h("td", {}, pill(t.status)),
        h("td", {}, t.project), h("td", {}, t.role || ""), h("td", { class: "muted" }, ago(t.updated_at))))))
      : empty("No tasks here yet.")
  );
}

let openRun = null;
async function task(id, fresh) {
  if (fresh) openRun = null;
  const d = await api("GET", "/api/tasks/" + id);
  const t = d.task;
  const runs = (d.runs || []).slice().sort((a, b) => b.id - a.id);
  const latest = runs[0];
  const running = t.status === "running" || t.status === "checking";
  const message = h("textarea", { "data-keep": "task-msg-" + id, placeholder: t.status === "waiting" ? "Your answer" : "A message or correction for the task" });
  const actions = h("div", { class: "row" },
    !running && t.status !== "queued" && h("button", { class: "primary", onclick: act(() => api("POST", `/api/tasks/${id}/queue`), "Queued") }, t.status === "done" ? "Run again" : "Run"),
    running && h("button", { class: "danger", onclick: act(() => api("POST", `/api/tasks/${id}/stop`), "Stopped") }, "Stop"),
    t.backend === "you" && t.status !== "done" && h("button", { onclick: act(() => api("POST", `/api/tasks/${id}/done`, { result: message.value }), "Marked done") }, "Mark done"));
  return h("div", {},
    h("div", { class: "row spread" },
      h("h1", {}, "#" + t.id + " " + t.title),
      pill(t.status)),
    h("div", { class: "muted small", style: "margin:-8px 0 14px" },
      [t.project, t.role && "role " + t.role, t.model && "model " + t.model, t.backend && "on " + t.backend, t.batch && "playbook " + t.batch]
        .filter(Boolean).join(" · ")),
    actions,
    waitingReason(t) && h("div", { class: "banner", style: "margin-top:14px" },
      h("strong", {}, "Waiting to start: "), waitingReason(t), " ",
      h("a", { href: "#/system" }, "See this PC")),
    t.spec && t.spec !== t.title && h("div", { class: "card", style: "margin-top:14px" }, h("pre", {}, t.spec)),
    d.live && h("div", {}, h("h2", {}, "Live"), h("pre", { class: "live" }, d.live)),
    h("h2", {}, "Conversation"),
    (d.notes || []).length ? h("div", { class: "card" }, d.notes.map((n) => h("div", { class: "events" },
      h("div", { class: "event" }, h("span", { class: "muted small" }, n.author + " · " + n.kind + " · " + ago(n.at)), h("div", {}, n.body)))))
      : empty("No messages yet."),
    h("div", { class: "card" }, message,
      h("div", { class: "row", style: "margin-top:8px" },
        h("button", { onclick: act(async () => {
          if (!message.value.trim()) throw new Error("Write something first.");
          const r = await api("POST", `/api/tasks/${id}/notes`, { kind: t.status === "waiting" ? "answer" : "message", body: message.value });
          message.value = "";
          return r;
        }, (r) => (r.requeued ? "Sent; the task carries on" : "Sent")) }, "Send"))),
    h("h2", {}, "Runs"),
    runs.length ? runs.map((r) => runCard(r, r === latest)) : empty("Not run yet.")
  );
}

function runCard(r, isLatest) {
  const open = openRun === r.id || (openRun === null && isLatest);
  const body = h("div", {});
  const card = h("div", { class: "card" },
    h("div", { class: "row spread" },
      h("div", { class: "row" },
        h("strong", {}, "Run " + r.id), pill(r.outcome || r.status),
        h("span", { class: "muted small" }, r.model + (r.backend ? " on " + r.backend : "") + " · " + ago(r.started_at))),
      h("div", { class: "row" },
        h("button", { title: "Good result", onclick: act(() => api("POST", `/api/runs/${r.id}/rate`, { up: true }), "Thanks, noted") }, "👍"),
        h("button", { title: "Bad result", onclick: act(() => api("POST", `/api/runs/${r.id}/rate`, { up: false }), "Noted") }, "👎"),
        h("button", { onclick: () => { openRun = open ? -1 : r.id; render(); } }, open ? "Hide" : "Show"))),
    body);
  if (open) loadWalkthrough(r, body);
  return card;
}

async function loadWalkthrough(r, into) {
  try {
    const w = await api("GET", `/api/runs/${r.id}/walkthrough`);
    into.replaceChildren(markdown(w.markdown, r.id));
  } catch (e) {
    if (e instanceof NeedToken) return handleError(e);
    into.replaceChildren(r.output ? h("pre", {}, r.output) : h("div", { class: "muted" }, r.error || e.message));
  }
}

// A small Markdown reader for walkthroughs: headings, lists, code blocks,
// pictures, **bold** and `code`.
function markdown(text, runId) {
  const out = h("div", { class: "md" });
  const lines = text.split("\n");
  let list = null;
  let para = [];
  const flush = () => {
    if (para.length) {
      // Two spaces at the end of a line keep the line break.
      out.append(h("p", {}, para.map((l, i) => [i ? h("br") : "", inline(l)])));
    }
    para = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.startsWith("```")) {
      flush(); list = null;
      const code = [];
      while (++i < lines.length && !lines[i].startsWith("```")) code.push(lines[i]);
      out.append(h("pre", {}, code.join("\n")));
      continue;
    }
    const heading = line.match(/^(#{1,4})\s+(.*)/);
    const img = line.match(/^!\[([^\]]*)\]\(([^)\s]+)\)\s*$/);
    const item = line.match(/^\s*[-*]\s+(.*)/);
    if (heading) {
      flush(); list = null;
      // The page's own title repeats the task's name, shown above already.
      if (heading[1].length > 1) out.append(h("h3", {}, inline(heading[2])));
    }
    else if (img) { flush(); list = null; out.append(picture(runId, img[2], img[1])); }
    else if (item) {
      flush();
      if (!list) { list = h("ul", {}); out.append(list); }
      list.append(h("li", {}, inline(item[1])));
    } else if (!line.trim()) { flush(); list = null; }
    else { list = null; para.push(line.trim()); }
  }
  flush();
  return out;
}

function inline(text) {
  const parts = [];
  const re = /(\*\*[^*]+\*\*|`[^`]+`)/g;
  let last = 0, m;
  while ((m = re.exec(text))) {
    if (m.index > last) parts.push(text.slice(last, m.index));
    const tok = m[0];
    parts.push(tok.startsWith("**") ? h("strong", {}, tok.slice(2, -2)) : h("code", {}, tok.slice(1, -1)));
    last = m.index + tok.length;
  }
  if (last < text.length) parts.push(text.slice(last));
  return parts;
}

function picture(runId, name, alt) {
  const img = h("img", { alt: alt || "" });
  if (/^[\w.-]+$/.test(name)) {
    fetch(`/api/runs/${runId}/files/${encodeURIComponent(name)}`, { headers: { Authorization: "Bearer " + token } })
      .then((r) => (r.ok ? r.blob() : null))
      .then((b) => { if (b) img.src = URL.createObjectURL(b); });
  }
  return img;
}

// ---------- Playbooks ----------

async function playbooks() {
  const list = await api("GET", "/api/playbooks");
  return h("div", {},
    h("h1", {}, "Playbooks"),
    h("p", { class: "muted" }, "A playbook hands work from one role to the next. Steps for you wait on the Home page until you mark them done."),
    h("div", { class: "grid" }, list.map((pb) => {
      const goal = h("input", { "data-keep": "pb-" + pb.name, placeholder: pb.name === "mockup" ? "e.g. A settings page with dark mode" : "What it is for" });
      return h("div", { class: "card" },
        h("h3", {}, pb.name),
        h("div", { class: "muted small" }, pb.description),
        h("div", { class: "steps" }, pb.steps.map((s, i) => [i ? h("span", { class: "arrow" }, "→") : "", pill(s.role)])),
        goal,
        h("div", { class: "row", style: "margin-top:8px" },
          h("button", { class: "primary", onclick: act(async () => {
            const r = await api("POST", `/api/playbooks/${encodeURIComponent(pb.name)}/run`, { goal: goal.value });
            goal.value = "";
            location.hash = "#/tasks/" + r.tasks[0].id;
            return r;
          }, "Started") }, "Start")));
    })));
}

// ---------- Models ----------

async function models() {
  const [scores, list] = await Promise.all([api("GET", "/api/scores"), api("GET", "/api/models")]);
  scores.sort((a, b) => a.key.localeCompare(b.key) || b.score - a.score);
  return h("div", {},
    h("h1", {}, "Models"),
    h("h2", {}, "How each model has done"),
    h("p", { class: "muted small" }, "A run counts as good when it finished, passed its check and its review. Your 👍 and 👎 count too. When a task names no model, Forge picks the best one that fits."),
    scores.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Kind of work"), h("th", {}, "Model"), h("th", { class: "num" }, "Score"), h("th", { class: "num" }, "Runs"),
        h("th", { class: "num" }, "Done"), h("th", { class: "num" }, "Handed back"), h("th", { class: "num" }, "👍/👎"), h("th", { class: "num" }, "Tokens/s")),
      scores.map((s) => h("tr", {},
        h("td", {}, s.key), h("td", {}, s.model, h("div", { class: "muted small" }, s.backend)),
        h("td", { class: "num" }, (100 * s.score).toFixed(0)), h("td", { class: "num" }, s.runs), h("td", { class: "num" }, s.done),
        h("td", { class: "num" }, s.handed_back), h("td", { class: "num" }, s.thumbs_up + "/" + s.thumbs_down),
        h("td", { class: "num" }, s.tokens_per_second ? s.tokens_per_second.toFixed(1) : "")))))
      : empty("No finished runs yet. Scores appear as tasks finish."),
    h("h2", {}, "Models Forge has seen"),
    list.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Model"), h("th", {}, "Where"), h("th", { class: "num" }, "Size"), h("th", {}, "Can")),
      list.map((m) => h("tr", {},
        h("td", {}, m.name, h("div", { class: "muted small" }, [m.parameter_size, m.quantization].filter(Boolean).join(" · "))),
        h("td", {}, m.backend), h("td", { class: "num" }, m.size_mb ? gb(m.size_mb) + " GB" : ""),
        h("td", {}, (m.capabilities || []).join(", "))))))
      : empty("None yet. Forge lists models the first time it chooses one."));
}

// ---------- This PC: what Forge is using ----------

function waitingReason(t) {
  if (!["queued", "handed-back"].includes(t.status)) return "";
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
  el.replaceChildren(
    meter("CPU", Math.round(r.cpu_percent) + "%", r.cpu_percent),
    meter("RAM", gb(r.ram_used_mb) + "/" + gb(r.ram_total_mb) + " GB", r.ram_total_mb ? (100 * r.ram_used_mb) / r.ram_total_mb : 0),
    meter("Network", "↓" + rate(r.net_down_kbps) + " ↑" + rate(r.net_up_kbps), null));
}

// A line chart on a canvas. `series` is [{label, color, values}]; nulls are gaps.
function chart(series, max, format) {
  const canvas = h("canvas", { class: "chart", height: "140" });
  const legend = h("div", { class: "legend" }, series.map((s) => {
    const last = [...s.values].reverse().find((v) => v !== null && v !== undefined);
    return h("span", {}, h("i", { style: "background:" + s.color }), s.label + " " + (last === undefined ? "–" : format(last)));
  }));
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
      c.strokeStyle = s.color; c.lineWidth = 2; c.beginPath();
      let pen = false;
      s.values.forEach((v, i) => {
        if (v === null || v === undefined) { pen = false; return; }
        const x = n < 2 ? w : (w * i) / (n - 1);
        const y = 4 + (hgt - 8) * (1 - v / top);
        if (pen) c.lineTo(x, y); else c.moveTo(x, y);
        pen = true;
      });
      c.stroke();
    }
  });
  return h("div", {}, canvas, legend);
}

const COLORS = { a: "#d9661f", b: "#2f6fb0", c: "#2f8a4c", d: "#8e5bb5" };

async function system() {
  const d = await api("GET", "/api/resources");
  const r = d.now;
  const lim = d.limits;
  const hist = d.history || [];
  if (!r) return h("div", {}, h("h1", {}, "This PC"), empty("The first reading comes a few seconds after Forge starts."));
  const g = biggestGpu(r);
  const col = (k) => hist.map((x) => x[k]);
  const tile = (name, value, sub) => h("div", { class: "card tile" },
    h("div", { class: "muted small" }, name), h("div", { class: "big" }, value), h("div", { class: "muted small" }, sub || ""));
  return h("div", {},
    h("h1", {}, "This PC"),
    h("p", { class: "muted" }, "What this PC is doing now and over the last ten minutes, what Forge itself uses, and the limits Forge keeps to. A task waits rather than start when starting it would cross a limit."),
    h("div", { class: "grid tiles" },
      tile("CPU, whole PC", Math.round(r.cpu_percent) + "%", "Forge " + r.forge.cpu_percent.toFixed(1) + "% · models " + r.model_server.cpu_percent.toFixed(1) + "%"),
      tile("RAM, whole PC", gb(r.ram_used_mb) + " / " + gb(r.ram_total_mb) + " GB", "Forge " + mb(r.forge.ram_mb) + " · models " + mb(r.model_server.ram_mb)),
      g ? tile("VRAM, " + g.name.replace("NVIDIA GeForce ", ""), gb(g.vram_used_mb) + " / " + gb(g.vram_total_mb) + " GB",
        [g.util_percent !== null && g.util_percent !== undefined && "busy " + g.util_percent + "%", g.temperature_c && g.temperature_c + " °C", g.power_w && Math.round(g.power_w) + " W"].filter(Boolean).join(" · "))
        : tile("GPU", "No reading", "No NVIDIA GPU was found"),
      tile("Network, whole PC", "↓ " + rate(r.net_down_kbps), "↑ " + rate(r.net_up_kbps)),
      tile("Free disk", r.disk_free_mb === null || r.disk_free_mb === undefined ? "–" : gb(r.disk_free_mb) + " GB", "where Forge keeps its data")),
    h("h2", {}, "Last ten minutes"),
    h("div", { class: "grid charts" },
      h("div", { class: "card" }, h("h3", {}, "CPU"), chart([{ label: "PC", color: COLORS.a, values: col("cpu") }], 100, (v) => Math.round(v) + "%")),
      h("div", { class: "card" }, h("h3", {}, "RAM"), chart([
        { label: "PC", color: COLORS.a, values: col("ram_used_mb") },
        { label: "Models", color: COLORS.b, values: col("model_ram_mb") },
        { label: "Forge", color: COLORS.c, values: col("forge_ram_mb") }], r.ram_total_mb, mb)),
      g && h("div", { class: "card" }, h("h3", {}, "VRAM"), chart([{ label: "Used", color: COLORS.a, values: col("vram_used_mb") }], g.vram_total_mb, mb)),
      h("div", { class: "card" }, h("h3", {}, "Network"), chart([
        { label: "Down", color: COLORS.b, values: col("net_down_kbps") },
        { label: "Up", color: COLORS.d, values: col("net_up_kbps") }], 0, rate))),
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
       ["Finished task worktrees removed after", lim.keep_worktrees_days ? lim.keep_worktrees_days + " days" : "never"]]
        .map(([k, v]) => h("tr", {}, h("td", {}, k), h("td", { class: "num" }, v))))));
}

// ---------- Memory ----------

let memoryQuery = "";
async function memory() {
  const d = await api("GET", "/api/memory" + (memoryQuery ? "?q=" + encodeURIComponent(memoryQuery) : ""));
  const pending = d.facts.filter((f) => f.status === "pending");
  const active = d.facts.filter((f) => f.status !== "pending");
  const search = h("input", { value: memoryQuery, placeholder: "Search memory", "data-keep": "mem-q" });
  search.addEventListener("keydown", (e) => { if (e.key === "Enter") { memoryQuery = search.value.trim(); render(); } });
  const body = h("textarea", { "data-keep": "mem-new", placeholder: "Something Forge should remember, e.g. Builds run on the 5090 PC" });
  const kind = select([["fact", "Fact"], ["preference", "Preference"], ["user", "About you"], ["project", "Project"], ["reference", "Reference"]], "fact");
  const factCard = (f) => h("div", { class: "card" + (f.status === "pending" ? " attention" : "") },
    h("div", {}, f.body),
    h("div", { class: "row spread", style: "margin-top:6px" },
      h("span", { class: "muted small" }, [f.type, "from " + f.source, f.date, ...(f.tags || [])].join(" · ")),
      h("div", { class: "row" },
        f.status === "pending" && h("button", { class: "primary", onclick: act(() => api("POST", `/api/memory/${f.id}/approve`), "Approved") }, "Approve"),
        h("button", { onclick: act(() => api("POST", `/api/memory/${f.id}/archive`), "Archived") }, f.status === "pending" ? "Reject" : "Forget"))));
  return h("div", {},
    h("h1", {}, "Memory"),
    h("p", { class: "muted small" }, "Private to this PC, kept in ", h("code", {}, d.folder), ". To give it to Claude, run ", h("code", {}, "forge memory export"), "."),
    h("div", { class: "row" }, h("div", { class: "grow" }, search),
      h("button", { onclick: () => { memoryQuery = search.value.trim(); render(); } }, "Search")),
    pending.length ? h("div", {}, h("h2", {}, "Waiting for your approval"), pending.map(factCard)) : "",
    h("h2", {}, memoryQuery ? "Found" : "Remembered"),
    active.length ? active.map(factCard) : empty(memoryQuery ? "Nothing matches." : "Nothing yet."),
    h("h2", {}, "Add"),
    h("div", { class: "card" }, body,
      h("div", { class: "row", style: "margin-top:8px" }, h("div", {}, kind),
        h("button", { class: "primary", onclick: act(async () => {
          const r = await api("POST", "/api/memory", { body: body.value, kind: kind.value });
          body.value = "";
          return r;
        }, "Remembered") }, "Remember"))));
}

// ---------- Settings ----------

let pairedToken = null;
async function settings() {
  const s = status;
  let devices = [];
  try { devices = (await api("GET", "/api/devices")).filter((d) => !d.revoked); } catch (e) { if (e instanceof NeedToken) throw e; }
  const name = h("input", { placeholder: "phone", "data-keep": "dev-name" });
  const u = s.update_available;
  return h("div", {},
    h("h1", {}, "Settings"),
    h("h2", {}, "Updates"),
    h("div", { class: "card" },
      u ? h("div", {},
        h("h3", {}, "Forge " + u.version + " is available"),
        u.notes && h("pre", {}, u.notes.slice(0, 2000)),
        h("div", { class: "row" },
          h("button", { class: "primary", onclick: act(async () => {
            const busy = (status.running || []).length;
            if (busy && !confirm(busy + " task(s) are running. Update now? They run again afterwards.")) return;
            await api("POST", "/api/update/install", { now: busy > 0 });
            toast("Updating. This window reconnects in a minute.");
          }) }, "Install update"),
          h("a", { href: u.page, target: "_blank", rel: "noopener" }, "What's new")))
      : h("div", {}, "Forge " + s.version + " is up to date. It checks once a day.")),
    h("h2", {}, "Devices"),
    h("p", { class: "muted small" }, "Paired devices can open this page through Tailscale: run ", h("code", {}, "tailscale serve 7171"), " on this PC."),
    devices.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Device"), h("th", {}, "Kind"), h("th", {}, "Paired"), h("th", {}, "")),
      devices.map((d) => h("tr", {}, h("td", {}, d.name), h("td", {}, d.role), h("td", { class: "muted" }, ago(d.created_at)),
        h("td", {}, d.role !== "local" && h("button", { class: "danger", onclick: act(() => api("DELETE", "/api/devices/" + encodeURIComponent(d.name)), "Removed") }, "Remove"))))))
      : empty("Only this PC."),
    h("div", { class: "card" },
      h("div", { class: "row" }, h("div", { class: "grow" }, name),
        h("button", { onclick: act(async () => {
          const r = await api("POST", "/api/devices", { name: name.value });
          pairedToken = r;
          name.value = "";
        }, "Paired") }, "Pair a device")),
      pairedToken && h("div", { style: "margin-top:10px" },
        h("div", { class: "small muted" }, `Token for ${pairedToken.name}, shown once. Paste it on that device:`),
        h("div", { class: "secret" }, pairedToken.token))),
    h("h2", {}, "This window"),
    h("div", { class: "card row spread" },
      h("span", { class: "muted" }, "Signed in with a device token."),
      h("button", { onclick: () => { writeStore(TOKEN_KEY, ""); token = ""; showConnect("Signed out."); } }, "Sign out")));
}

// ---------- go ----------

window.addEventListener("hashchange", () => { if (token) route(); });
takeTokenFromUrl();
start();
