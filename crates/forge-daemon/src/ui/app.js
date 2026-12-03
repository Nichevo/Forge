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

// Task statuses in words that say who it waits on.
const STATUS_WORDS = { running: "working", "handed-back": "will try again", waiting: "waiting for you", paused: "paused", done: "finished", "needs-review": "needs review" };
function pill(s, closed) {
  if (closed) return h("span", { class: "pill closed" }, "closed");
  return h("span", { class: "pill " + s }, STATUS_WORDS[s] || String(s).replace("-", " "));
}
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
    // The tray icon can open the window on a page, e.g. &go=/tasks/12.
    const go = location.hash.match(/[&]go=(\/[A-Za-z0-9_\/-]*)/);
    history.replaceState(null, "", location.pathname + "#" + (go ? go[1] : "/"));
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
      if (busyOnPage()) return;
      if (view.name === "home" || view.name === "activity" || view.name === "board" || view.name === "system" || (view.name === "task" && isLive(view.arg))) render();
      else if (view.name === "noticed" && noticedLooking) render();
      else if (view.name === "epic" && (status.running || []).length) render();
    } catch (e) {
      if (e instanceof NeedToken) handleError(e);
    }
  }, 2000);
}

function isLive(id) {
  return status && status.running.some((r) => String(r.task_id) === String(id));
}

// ---------- projects ----------

// The project the window shows; "" is All projects.
let currentProject = readStore("forge-project") || "";
let projectsCache = null;
let projectsAt = 0;
async function loadProjects(force) {
  if (force || !projectsCache || Date.now() - projectsAt > 15000) {
    projectsCache = await api("GET", "/api/projects");
    projectsAt = Date.now();
    if (currentProject && !projectsCache.projects.some((p) => p.name === currentProject)) setProject("");
  }
  return projectsCache;
}
function projectInfo(name) {
  return ((projectsCache && projectsCache.projects) || []).find((p) => p.name === name);
}
function projectColor(name) {
  const p = projectInfo(name);
  return p ? p.color : "#8a8178";
}
function setProject(name) {
  currentProject = name;
  writeStore("forge-project", name);
  drawProjectSwitch();
}
// Does this item belong in the project the window shows?
function inProject(project) {
  return !currentProject || project === currentProject;
}
function projectTag(name) {
  return h("span", { class: "ptag", style: "--pc:" + projectColor(name) }, name);
}
function drawProjectSwitch() {
  const el = document.getElementById("project-switch");
  if (!el || !projectsCache) return;
  const opts = [["", "All projects"], ...projectsCache.projects.map((p) => [p.name, p.name + (p.waiting ? "  (" + p.waiting + ")" : "")]), ["+new", "+ New project"]];
  const sel = select(opts, currentProject, { "aria-label": "Project", id: "project-select" });
  sel.addEventListener("change", () => {
    if (sel.value === "+new") { sel.value = currentProject; location.hash = "#/projects/new"; return; }
    setProject(sel.value);
    if (["task", "epic"].includes(view.name)) location.hash = "#/";
    else render(true);
  });
  el.replaceChildren(
    h("label", { for: "project-select" }, "Project"),
    h("div", { class: "pswitch", style: "--pc:" + (currentProject ? projectColor(currentProject) : "#9aa1ad") }, sel));
}

async function refreshStatus() {
  status = await api("GET", "/api/status");
  announceUpdate();
  try { await loadProjects(); } catch (e) { if (e instanceof NeedToken) throw e; }
  drawSidebar();
  drawProjectSwitch();
  checkNotices().catch(() => {});
}

// ---------- notifications ----------

let lastNotice = null;
function notificationsOn() { return readStore("forge-notify") !== "off"; }

// New notifications become a toast in the window, and a Windows
// notification when the window is in the background (unless the tray icon
// is running: it shows them instead).
async function checkNotices() {
  const latest = status.latest_notice || 0;
  if (lastNotice === null) { lastNotice = latest; return; }
  if (latest <= lastNotice) return;
  const r = await api("GET", "/api/notices?after=" + lastNotice);
  lastNotice = r.latest;
  for (const n of r.notices) {
    if (!document.hidden) toast(n.title + (n.body ? ": " + n.body.split("\n")[0] : ""), n.kind === "failed");
    else if (!status.tray && notificationsOn() && "Notification" in window && Notification.permission === "granted") {
      const note = new Notification(n.title, { body: n.body, icon: "/icon.svg", tag: "forge-" + n.id });
      note.onclick = () => { window.focus(); location.hash = n.link; note.close(); };
    }
  }
}

async function trySettings() {
  const r = await api("GET", "/api/try");
  const on = h("input", { type: "checkbox", checked: r.enabled ? "checked" : null });
  on.onchange = act(() => api("POST", "/api/try/enabled", { on: on.checked }), on.checked ? "Test asks are back on Home" : "Test asks hidden from Home");
  return h("div", { class: "card" },
    h("label", { class: "row", style: "gap:8px;margin:0" }, on, "Show one-click test asks on Home"),
    h("div", { class: "muted small", style: "margin-top:6px" }, "Each one shows a feature (the clock, Python, questions, assumptions, approvals, reviewing a change) and says what to expect. Turn this off once you are done testing."));
}

function notificationSettings() {
  const supported = "Notification" in window;
  const allowed = supported && Notification.permission === "granted";
  const on = h("input", { type: "checkbox" });
  // With the tray icon running, Forge itself remembers the choice, because
  // the tray shows the notifications, not this window.
  on.checked = status.tray ? status.tray_notify !== false : notificationsOn();
  on.onchange = async () => {
    if (status.tray) {
      await api("POST", "/api/notify", { tray: on.checked });
      status.tray_notify = on.checked;
    } else {
      writeStore("forge-notify", on.checked ? "on" : "off");
      if (on.checked && supported && Notification.permission === "default") await Notification.requestPermission();
    }
    render();
  };
  const rep = status.tray_report;
  const test = h("button", { class: "small", onclick: act(async () => {
    const r = await api("POST", "/api/notify/test", {});
    // The tray picks it up within a few seconds and says how it went.
    setTimeout(render, 7000);
    return r;
  }, (r) => r.tray ? "Sent. It should pop up within 5 seconds." : "Sent. It shows here in the window; start the tray icon for Windows notifications.") }, "Send test notification");
  const report = status.tray && rep && h("div", { class: "small", style: "margin-top:8px" },
    rep.shown && rep.windows === "accepts" ? "Last notification: Windows took it and is showing notifications. If you did not see it, check Windows Settings → System → Notifications: Do not disturb is off and Forge is allowed." :
    rep.shown ? h("span", { class: "warn-text" }, "Last notification: Windows took it but is holding notifications back (" + rep.windows_words + "). They show in the notification centre instead of popping up.") :
    h("span", { class: "warn-text" }, "Last notification: Windows did not take it. " + (rep.error || "") + " Try Quit on the tray icon's menu and start Forge again."));
  return h("div", { class: "card" },
    h("div", { class: "row spread" },
      h("label", { class: "row", style: "gap:8px;margin:0" }, on, "Tell me when a task finishes, fails or needs me"),
      test),
    h("div", { class: "muted small", style: "margin-top:6px" },
      status.tray ? (on.checked
        ? "The Forge icon in the taskbar tray pops up a Windows notification when a task finishes, fails or needs your answer. Click one to open that task. While this window is in front, they also show as a note at the bottom of the window."
        : "Off: the tray icon stays quiet. While this window is in front, notes still show at the bottom of the window.") :
      !supported ? "This browser cannot show notifications; they appear in the window instead." :
      allowed ? "They show as notifications when this window is in the background, and in the window when it is in front." :
      Notification.permission === "denied" ? "Notifications are blocked for this page in the browser's site settings." :
      h("span", {}, "They appear in the window. ", h("button", { class: "small", onclick: act(async () => { await Notification.requestPermission(); }, "Done") }, "Allow notifications"), " to see them when the window is in the background.")),
    report);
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
    status.update_available && !updateWatch ? h("div", {}, h("a", { href: "#/updates" }, "Update to " + status.update_available.version)) : "");
  const approvals = status.pending_approvals || [];
  const asking = new Set(approvals.map((a) => a.task_id));
  const waiting = approvals.length + (status.waiting || []).filter((t) => !asking.has(t.id)).length + (status.epic_reviews || []).length;
  const badge = (sel, label, n, title) => {
    const a = document.querySelector(sel);
    if (a) a.replaceChildren(label, n ? h("span", { class: "count", title }, n) : "");
  };
  badge('#nav a[data-view="home"]', "Inbox", waiting, "Waiting for you");
  badge('#nav a[data-view="settings"]', "Settings", status.problems_unseen || 0, "New problems: Settings › Problems");
  const working = (status.running || []).length;
  const tasksLink = document.querySelector('#nav a[data-view="tasks"]');
  if (tasksLink) tasksLink.replaceChildren("Tasks", working ? h("span", { class: "count quiet", title: working + " running" }, working + " running") : "");
  document.title = waiting ? `(${waiting}) Forge` : "Forge";
}

// ---------- pages and their tabs ----------

// The sidebar has five places plus Settings. Pages that used to have their
// own sidebar link are tabs inside one of them; their old links still work.
const PAGE_GROUPS = [
  { nav: "home", tabs: [["home", "#/", "Inbox"], ["noticed", "#/noticed", "Noticed"]] },
  { nav: "tasks", tabs: [["tasks", "#/tasks", "List"], ["board", "#/board", "Board"], ["epics", "#/epics", "Epics"], ["activity", "#/activity", "Activity"]] },
  { nav: "schedules", tabs: [] },
  { nav: "library", tabs: [["memory", "#/memory", "Memory"], ["docs", "#/docs", "Docs"], ["mockups", "#/mockups", "Mockups"], ["playbooks", "#/playbooks", "Playbooks"]] },
  { nav: "system", tabs: [["system", "#/system", "Live use"], ["models", "#/models", "Models"], ["containers", "#/containers", "Containers"]] },
  { nav: "settings", tabs: [["settings", "#/settings", "General"], ["updates", "#/updates", "Updates"], ["connections", "#/connections", "Connections"], ["lookback", "#/lookback", "Look back"], ["problems", "#/problems", "Problems"]] },
];
// Detail pages and the tab they belong under.
const PAGE_OF = { task: "tasks", codeView: "tasks", compareView: "tasks", codeLog: "epics", epic: "epics", report: "home", projectSettings: "home", studio: "mockups", capture: "home" };
function pageGroup(name) {
  const page = PAGE_OF[name] || name;
  return PAGE_GROUPS.find((g) => g.nav === page || g.tabs.some((t) => t[0] === page)) || PAGE_GROUPS[0];
}
function pageTabs(name) {
  const g = pageGroup(name);
  if (!g.tabs.some((t) => t[0] === name)) return null;
  const counts = { noticed: (status.noticed && status.noticed.count) || 0, problems: status.problems_unseen || 0, updates: status.update_available ? 1 : 0 };
  return h("nav", { class: "page-tabs", "aria-label": "Pages" }, g.tabs.map(([key, href, label]) =>
    h("a", { href, class: key === name ? "on" : null, "aria-current": key === name ? "page" : null }, label,
      counts[key] ? h("span", { class: "count" }, counts[key]) : "")));
}

// ---------- jump anywhere (Ctrl+K) ----------

const JUMP_PAGES = [
  ["Inbox", "#/", "What needs you, results to read, what's running"], ["Noticed", "#/noticed", "Inbox"],
  ["Tasks", "#/tasks", "Tasks"], ["Board", "#/board", "Tasks: where work runs"], ["Epics", "#/epics", "Tasks"], ["Activity", "#/activity", "Tasks"],
  ["Schedules", "#/schedules", "Day, week and list"], ["Quiet hours", "#/schedules", "Schedules"],
  ["Memory", "#/memory", "Library"], ["Docs", "#/docs", "Library"], ["Mockups", "#/mockups", "Library"], ["Playbooks", "#/playbooks", "Library"],
  ["This PC", "#/system", "Live use"], ["Models", "#/models", "This PC"], ["Containers", "#/containers", "This PC"],
  ["Settings", "#/settings", "General"], ["Updates", "#/updates", "Settings"], ["Check for updates", "#/updates", "Settings"], ["Connections", "#/connections", "Settings"], ["Look back", "#/lookback", "Settings"], ["Problems", "#/problems", "Settings"],
  ["Morning report", "#/report", "Inbox"], ["New project", "#/projects/new", "Projects"], ["Quick capture", "#/capture", "Press N"],
];
let jumpTasks = null;
function openJump() {
  if (!token || document.getElementById("jump-box")) return;
  const input = h("input", { type: "text", placeholder: "Go to a page or task…", "aria-label": "Search pages and tasks", autocomplete: "off" });
  const list = h("div", { class: "jump-list", role: "listbox" });
  let rows = [], sel = 0;
  const close = () => { box.remove(); };
  const go = (href) => { close(); if (location.hash === href) render(true); else location.hash = href; };
  const draw = () => {
    const q = input.value.trim().toLowerCase();
    const pages = JUMP_PAGES.filter(([n, , w]) => !q || n.toLowerCase().includes(q) || w.toLowerCase().includes(q)).map(([n, href, w]) => [n, href, w]);
    const tasks = (jumpTasks || []).filter((t) => q && (String(t.id) === q.replace("#", "") || t.title.toLowerCase().includes(q))).slice(0, 8)
      .map((t) => ["#" + t.id + " " + t.title, "#/tasks/" + t.id, t.status]);
    rows = pages.concat(tasks).slice(0, 14);
    sel = Math.min(sel, Math.max(0, rows.length - 1));
    list.replaceChildren(...(rows.length ? rows.map(([n, href, w], i) => h("button", { type: "button", class: "jump-row" + (i === sel ? " on" : ""), role: "option", "aria-selected": i === sel ? "true" : "false",
      onclick: () => go(href) }, h("span", {}, n), h("span", { class: "muted small" }, w)))
      : [h("div", { class: "muted small", style: "padding:10px 14px" }, "Nothing matches.")]));
  };
  input.addEventListener("input", () => { sel = 0; draw(); });
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") { sel = Math.min(rows.length - 1, sel + 1); draw(); e.preventDefault(); }
    else if (e.key === "ArrowUp") { sel = Math.max(0, sel - 1); draw(); e.preventDefault(); }
    else if (e.key === "Enter" && rows[sel]) { go(rows[sel][1]); e.preventDefault(); }
    else if (e.key === "Escape") { close(); e.preventDefault(); }
  });
  const box = h("div", { id: "jump-box", onclick: (e) => { if (e.target === box) close(); } },
    h("div", { class: "jump-panel", role: "dialog", "aria-label": "Jump to" }, input, list,
      h("div", { class: "jump-foot muted small" }, "↑ ↓ to pick · Enter to open · Esc to close")));
  document.body.append(box);
  draw();
  input.focus();
  if (!jumpTasks) api("GET", "/api/tasks").then((l) => { jumpTasks = l.sort((a, b) => b.id - a.id); draw(); }).catch(() => {});
}
document.addEventListener("keydown", (e) => {
  if ((e.ctrlKey || e.metaKey) && !e.altKey && (e.key === "k" || e.key === "K")) {
    e.preventDefault();
    const open = document.getElementById("jump-box");
    if (open) open.remove(); else { jumpTasks = null; openJump(); }
  }
});
document.addEventListener("click", (e) => {
  if (e.target.closest && e.target.closest("#jump")) { jumpTasks = null; openJump(); }
});

// ---------- routing ----------

function route() {
  const parts = location.hash.replace(/^#\/?/, "").split("/");
  const name = parts[0] || "home";
  const detail = { tasks: "task", epics: "epic", projects: "projectSettings", mockups: "studio", code: "codeView", compare: "compareView", codelog: "codeLog" };
  view = { name: parts[1] && detail[name] ? detail[name] : name, arg: parts[1] || null };
  if (view.arg) view.arg = decodeURIComponent(view.arg);
  if (view.name === "task" && status) markRead([Number(view.arg)]).catch(() => {});
  const section = pageGroup(view.name).nav;
  for (const a of document.querySelectorAll("#nav a[data-view]")) {
    a.classList.toggle("active", a.dataset.view === section);
  }
  render(true);
}

let renderSeq = 0;
async function render(fresh) {
  if (!status) return;
  const seq = ++renderSeq;
  const views = { home, activity, board, noticed: noticedPage, connections: connectionsPage, tasks, task, epics, epic, report, playbooks, models, memory, docs: docsPage, containers, system, problems, settings, updates: updatesPage, schedules, lookback, projectSettings, mockups, studio, capture, codeView, compareView, codeLog };
  const fn = views[view.name] || home;
  try {
    let node = await fn(view.arg, fresh);
    if (seq !== renderSeq || !node) return;
    const tabs = pageTabs(view.name);
    if (tabs) node = h("div", {}, tabs, node);
    const main = document.getElementById("main");
    // Keep what the person is typing when the page refreshes itself.
    const keep = [...main.querySelectorAll("[data-keep]")].map((el) => [el.dataset.keep, el.type === "checkbox" ? el.checked : el.value]);
    const focused = document.activeElement && document.activeElement.dataset.keep;
    const before = keepPlace(main);
    main.replaceChildren(node);
    for (const [k, v] of keep) {
      const el = main.querySelector(`[data-keep="${k}"]`);
      if (el && el.type === "checkbox") el.checked = v;
      else if (el && v) el.value = v;
    }
    putPlace(main, before);
    if (focused) { const el = main.querySelector(`[data-keep="${focused}"]`); if (el) el.focus({ preventScroll: true }); }
  } catch (e) {
    handleError(e);
  }
}

// ---------- keeping your place when a page redraws ----------

// Pages that follow a running task redraw every 2 seconds. What you had
// scrolled, opened or were following is put back afterwards: a box you
// scrolled up in stays where you left it (with a "New output" button when
// more arrives), one you were at the bottom of follows the new output, and
// sections you opened stay open.
let placeView = "";
function placeKey(el, root) {
  if (el.dataset.keep) return "k:" + el.dataset.keep;
  const parts = [];
  for (let e = el; e && e !== root; e = e.parentElement) {
    const sibs = [...e.parentElement.children].filter((c) => c.tagName === e.tagName && c.className === e.className);
    parts.push(e.tagName + "." + e.className + ":" + sibs.indexOf(e));
  }
  return parts.reverse().join(">");
}
const FOLLOW = ".live, .act-live, .follow";
function atBottom(el) { return el.scrollHeight - el.scrollTop - el.clientHeight < 8; }
function pageAtBottom() { const d = document.documentElement; return d.scrollHeight - window.scrollY - window.innerHeight < 24; }
function keepPlace(main) {
  const here = view.name + "/" + (view.arg || "");
  const same = here === placeView;
  placeView = here;
  if (!same) return null;
  const boxes = new Map();
  for (const el of main.querySelectorAll("*")) {
    if (el.scrollHeight > el.clientHeight + 4 && el.tagName !== "TEXTAREA" && /auto|scroll/.test(getComputedStyle(el).overflowY)) {
      boxes.set(placeKey(el, main), { top: el.scrollTop, bottom: atBottom(el), height: el.scrollHeight, unseen: el.dataset.unseen === "1" });
    }
  }
  const open = new Map();
  for (const d of main.querySelectorAll("details")) open.set(placeKey(d, main), d.open);
  const d = document.documentElement;
  return { boxes, open, y: window.scrollY, bottom: pageAtBottom() && window.scrollY > 0, height: d.scrollHeight };
}
function putPlace(main, was) {
  // A box that follows output starts at its newest line.
  for (const el of main.querySelectorAll(FOLLOW)) {
    if (!was || !was.boxes.has(placeKey(el, main))) el.scrollTop = el.scrollHeight;
  }
  if (!was) return;
  for (const d of main.querySelectorAll("details")) {
    const o = was.open.get(placeKey(d, main));
    if (o !== undefined && o !== d.open) d.open = o;
  }
  for (const el of main.querySelectorAll("*")) {
    const b = was.boxes.get(placeKey(el, main));
    if (!b || el.tagName === "TEXTAREA") continue;
    if (b.bottom) { el.scrollTop = el.scrollHeight; continue; }
    el.scrollTop = b.top;
    // Only boxes of output get "New output"; a list that changed (the
    // Inbox after you answer, say) just keeps your place.
    if (el.matches(FOLLOW) && (b.unseen || el.scrollHeight > b.height + 4)) newOutputButton(el);
  }
  const d = document.documentElement;
  if (was.bottom) window.scrollTo(0, d.scrollHeight);
  else {
    if (Math.abs(window.scrollY - was.y) > 1) window.scrollTo(0, was.y);
    if (view.name === "task" && (pageNew || d.scrollHeight > was.height + 4) && !pageAtBottom()) showPageNew();
  }
}
// "New output" under a box you scrolled up in; it goes when you reach the end.
function newOutputButton(el) {
  el.dataset.unseen = "1";
  if (el.nextElementSibling && el.nextElementSibling.classList.contains("new-output")) return;
  const btn = h("button", { type: "button", class: "new-output small", onclick: () => { el.scrollTop = el.scrollHeight; } }, "New output \u2193");
  el.after(btn);
  el.addEventListener("scroll", () => { if (atBottom(el)) { delete el.dataset.unseen; btn.remove(); } });
}
// The same for the page itself, on a task's page.
let pageNew = false;
function showPageNew() {
  pageNew = true;
  let btn = document.getElementById("page-new");
  if (!btn) {
    btn = h("button", { id: "page-new", type: "button", class: "new-output page", onclick: () => window.scrollTo({ top: document.documentElement.scrollHeight, behavior: "smooth" }) }, "New output \u2193");
    document.body.append(btn);
  }
  btn.hidden = false;
}
window.addEventListener("scroll", () => {
  if (pageNew && pageAtBottom()) { pageNew = false; const b = document.getElementById("page-new"); if (b) b.hidden = true; }
});
window.addEventListener("hashchange", () => { pageNew = false; const b = document.getElementById("page-new"); if (b) b.hidden = true; });

// While you are using the page (a list is open, you are typing, picking,
// or selecting text), the 2-second redraw waits so nothing closes or moves
// under you.
let pointerHeld = false;
document.addEventListener("pointerdown", () => { pointerHeld = true; }, true);
document.addEventListener("pointerup", () => { pointerHeld = false; }, true);
document.addEventListener("pointercancel", () => { pointerHeld = false; }, true);
function busyOnPage() {
  const main = document.getElementById("main");
  if (!main) return false;
  if (pointerHeld || boardDrag) return true;
  const a = document.activeElement;
  if (a && main.contains(a) && (a.tagName === "SELECT" || ((a.tagName === "INPUT" || a.tagName === "TEXTAREA") && !a.dataset.keep && a.type !== "checkbox" && a.type !== "radio"))) return true;
  const sel = window.getSelection && window.getSelection();
  return !!(sel && !sel.isCollapsed && main.contains(sel.anchorNode));
}

// ---------- Forge noticed ----------

// Things Forge found on its nightly look that it could fix for you, and
// where it may look. Nothing runs until you press Do it.
let noticedLooking = false;
const noticedEditing = new Set();
const NOTICED_FROM = { connections: "connections", forge: "Forge's own history", projects: "project folder", pc: "This PC", apps: "apps on this PC", folders: "watched folder", memory: "memory", news: "news for you", day: "your day" };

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
      h("b", {}, f.fix ? (f.kind === "habit" ? "If you press Make the schedule: " : "If you press Do it: ") : "What to do: "),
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
      f.link && h("a", Object.assign({ href: f.link, class: "button" }, web ? { target: "_blank", rel: "noopener" } : {}), web ? "Open" : "Show me"),
      !f.fix && h("button", { onclick: act(() => go("done"), "Marked as seen") }, "Got it"),
      h("button", { onclick: act(() => go("later"), "Back in a few days") }, "Later"),
      h("button", { class: "link", title: "Hide it and show fewer like it", onclick: act(() => go("drop"), "Noted: fewer like this") }, "Not interested")));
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
// adds a line, Esc goes back.
let captured = [];
async function capture() {
  const projects = (await loadProjects()).projects;
  const project = select([["inbox", "Inbox"], ...projects.filter((p) => p.name !== "inbox").map((p) => [p.name, p.name])],
    currentProject || "inbox", { "data-keep": "cap-project", "aria-label": "Project" });
  const text = h("textarea", { "data-keep": "cap-text", rows: 3, placeholder: "What needs doing? Enter starts it; Shift+Enter for a new line." });
  const add = async (queue) => {
    const spec = text.value.trim();
    if (!spec) return;
    const t = await api("POST", "/api/tasks", { project: project.value, title: spec.split("\n")[0].slice(0, 80), spec, queue });
    captured.unshift({ id: t.id, title: t.title, queued: queue });
    text.value = "";
    toast(queue ? "Started #" + t.id : "Saved #" + t.id + " for later");
    render();
  };
  text.addEventListener("keydown", (e) => {
    if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); add(true).catch(handleError); }
    if (e.key === "Escape") history.length > 1 ? history.back() : (location.hash = "#/");
  });
  setTimeout(() => text.focus(), 0);
  return h("div", { class: "capture" },
    h("h1", {}, "Quick capture"),
    h("div", { class: "card" }, text,
      h("div", { class: "row", style: "margin-top:8px" },
        h("div", { class: "grow" }, project),
        h("button", { onclick: () => add(false).catch(handleError), title: "Keep it in the project without starting it" }, "Save for later"),
        h("button", { class: "primary", onclick: () => add(true).catch(handleError) }, "Start"))),
    captured.length ? h("div", {}, h("h2", {}, "Just added"),
      captured.slice(0, 8).map((c) => h("div", { class: "card clickable", onclick: () => (location.hash = "#/tasks/" + c.id) },
        h("span", {}, "#" + c.id + " " + c.title), h("span", { class: "muted small" }, c.queued ? "  started" : "  saved for later"))))
      : h("p", { class: "muted small" }, "Ctrl+Alt+F opens this box from anywhere on the PC while the Forge tray icon is running. In this window, press N."));
}

// N opens quick capture, unless you are typing somewhere.
document.addEventListener("keydown", (e) => {
  if (e.key !== "n" || e.ctrlKey || e.metaKey || e.altKey) return;
  const t = e.target;
  if (t && (t.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(t.tagName))) return;
  if (!token || view.name === "capture") return;
  e.preventDefault();
  location.hash = "#/capture";
});

// ---------- Activity ----------

// A live map of everything in motion: one lane per place models run (this
// PC, the other PC, the cloud), with what runs there now and what waits
// for it; then work queued for wherever has room, what waits for you, and
// what ended in the last day. Refreshes every two seconds.
async function activity() {
  const a = await api("GET", "/api/activity");
  const mine = (t) => !currentProject || t.project === currentProject;
  const gpuFor = (lane) => {
    if (lane.local) return (status.gpus || [])[0];
    const ag = (status.agents || []).find((x) => x.backend === lane.name);
    return ag && ag.report && (ag.report.gpus || [])[0];
  };
  const where = (lane) => lane.cloud ? "Cloud" : lane.local ? "This PC" : "Other PC";
  const lastLines = (text, n) => text.split("\n").filter((l) => l.trim()).slice(-n).join("\n");
  const taskLink = (t, extra) => h("div", { class: "act-item clickable", onclick: () => (location.hash = "#/tasks/" + t.id) },
    h("div", { class: "row spread" },
      h("span", {}, !currentProject && projectTag(t.project), "#" + t.id + " " + t.title),
      extra && extra[0]),
    extra && extra[1] && h("div", { class: "muted small" }, extra[1]));
  const lanes = a.lanes.filter((l) => l.running.length || l.queued.length || !l.cloud || l.name === status.cloud_backend);
  const lane = (l) => {
    const g = gpuFor(l);
    const pct = g && g.vram_total_mb ? Math.round((100 * g.vram_used_mb) / g.vram_total_mb) : null;
    const running = l.running.filter((r) => mine(r));
    const queued = l.queued.filter(mine);
    return h("div", { class: "card lane" + (running.length ? " busy" : "") },
      h("div", { class: "row spread" }, h("h3", {}, l.name), h("span", { class: "muted small" }, where(l))),
      pct !== null && h("div", { class: "gpu", title: g.name },
        h("div", { class: "label" }, h("span", {}, g.name.replace("NVIDIA GeForce ", "")), h("span", {}, gb(g.vram_used_mb) + "/" + gb(g.vram_total_mb) + " GB")),
        h("div", { class: "bar" }, h("div", { style: "width:" + pct + "%" }))),
      running.length ? running.map((r) => h("div", { class: "act-run clickable", onclick: () => (location.hash = "#/tasks/" + r.task_id) },
        h("div", { class: "row spread" }, h("strong", {}, !currentProject && r.project && projectTag(r.project), "#" + r.task_id + " " + r.title), h("span", { class: "muted small" }, ago(r.started_at))),
        h("div", { class: "muted small" }, r.model),
        r.step && !r.paused ? h("div", { class: "small" }, "Now: " + r.step + (r.steps ? " · step " + r.steps : "")) : null,
      r.paused ? h("div", { class: "muted small" }, "Paused while Forge steps aside.") :
          r.live ? h("pre", { class: "live act-live" }, lastLines(r.live, 4)) : h("div", { class: "muted small" }, "Starting..."),
        contextGauge(r.context))) : h("div", { class: "muted small act-idle" }, "Idle"),
      queued.length ? h("div", { class: "act-queue" }, h("div", { class: "muted small" }, queued.length + " queued for " + l.name),
        queued.slice(0, 6).map((t) => taskLink(t, [null, t.why || "next when there is room"]))) : "");
  };
  const queued = a.queued.filter(mine);
  const waiting = a.waiting.filter(mine);
  const ended = a.ended.filter(mine);
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", {}, "Activity"),
      h("span", { class: "muted small" }, status.on_hold ? "On hold: nothing new starts" : status.stepping_aside ? "Stepping aside: " + status.stepping_aside : "Updates every 2 seconds")),
    h("div", { class: "lanes" }, lanes.map(lane)),
    h("div", { class: "grid act-cols" },
      h("div", { class: "card" }, h("h3", {}, "Queued for any free place"),
        queued.length ? queued.slice(0, 15).map((t) => taskLink(t, [t.status === "handed-back" ? pill(t.status) : null,
          t.away ? "starts when you're away" : t.not_before && new Date(t.not_before) > new Date() ? "starts " + localTime(t.not_before) : t.why || "next when there is room"]))
          : h("div", { class: "muted small" }, "Nothing queued.")),
      h("div", { class: "card" + (waiting.length || a.approvals ? " attention" : "") }, h("h3", {}, "Waiting for you"),
        a.approvals ? h("div", { class: "act-item clickable", onclick: () => (location.hash = "#/") }, a.approvals + " approval" + (a.approvals === 1 ? "" : "s") + " to answer on Home") : "",
        waiting.length ? waiting.map((t) => taskLink(t, [null, t.why ? t.why.why : "Waiting for you"]))
          : !a.approvals && h("div", { class: "muted small" }, "Nothing needs you.")),
      h("div", { class: "card" }, h("h3", {}, "Ended today"),
        ended.length ? ended.map((t) => taskLink(t, [pill(t.status), ago(t.updated_at)]))
          : h("div", { class: "muted small" }, "Nothing has finished in the last day."))));
}

// ---------- Board ----------

// Work laid out by where it runs: waiting for any free place, each PC and
// cloud place, you, and done today. Drag a card that has not started to
// another column to move it there.
let boardDrag = null;
async function board() {
  const a = await api("GET", "/api/activity");
  const mine = (t) => !currentProject || t.project === currentProject;
  const tp = status.task_projects || {};
  const titles = status.task_titles || {};
  const approvals = (status.pending_approvals || []).filter((x) => inProject(tp[String(x.task_id)]));
  const asking = new Set(approvals.map((x) => x.task_id));
  const gpuFor = (lane) => {
    if (lane.local) return (status.gpus || [])[0];
    const ag = (status.agents || []).find((x) => x.backend === lane.name);
    return ag && ag.report && (ag.report.gpus || [])[0];
  };
  const lanes = a.lanes.filter((l) => l.running.length || l.queued.length || !l.cloud || l.name === status.cloud_backend);
  const placeNames = lanes.map((l) => l.name);
  const move = (id, backend) => act(() => api("POST", `/api/tasks/${id}/place`, { backend }),
    backend ? "Moved to " + backend : "It runs wherever there is room")();
  const toInbox = (key) => () => { inboxSel = key; location.hash = "#/"; };
  const card = (t, meta, right, opts) => {
    opts = opts || {};
    const el = h("div", { class: "bd-card" + (opts.live ? " live-card" : ""), role: "button", tabindex: "0", draggable: opts.drag ? "true" : null,
      onclick: (e) => { if (e.target.closest("select")) return; opts.go ? opts.go() : (location.hash = "#/tasks/" + t.id); },
      onkeydown: (e) => { if (e.key === "Enter") e.currentTarget.click(); } },
      h("div", { class: "bd-title" }, !currentProject && t.project && projectTag(t.project), "#" + t.id + " " + t.title),
      h("div", { class: "bd-meta" }, h("span", {}, meta), right ? h("span", {}, right) : ""),
      opts.drag ? select([["", "Run on: any free place"], ...placeNames.map((n) => [n, "Run on: " + n])], opts.here || "", {
        class: "bd-move", "aria-label": "Where #" + t.id + " runs", onchange: (e) => move(t.id, e.target.value || null) }) : null);
    if (opts.drag) {
      el.addEventListener("dragstart", (e) => { boardDrag = t.id; e.dataTransfer.setData("text/plain", String(t.id)); e.dataTransfer.effectAllowed = "move"; el.classList.add("dragging"); });
      el.addEventListener("dragend", () => { boardDrag = null; el.classList.remove("dragging"); for (const c of document.querySelectorAll(".bd-col.over")) c.classList.remove("over"); });
    }
    return el;
  };
  const column = (name, sub, extra, cards, drop) => {
    const col = h("section", { class: "bd-col" + (drop === "you" ? " you" : ""), "aria-label": name },
      h("div", { class: "bd-head" }, h("div", { class: "row spread" }, h("b", {}, name), h("span", { class: "muted small" }, cards.length || "")), extra || "", h("div", { class: "muted small" }, sub)),
      cards.length ? cards : h("div", { class: "bd-empty muted small" }, drop === "you" ? "Nothing needs you." : drop !== undefined && drop !== "you" ? "Drop a waiting card here" : "Nothing here."));
    if (drop !== undefined && drop !== "you") {
      col.addEventListener("dragover", (e) => { if (boardDrag) { e.preventDefault(); col.classList.add("over"); } });
      col.addEventListener("dragleave", (e) => { if (!col.contains(e.relatedTarget)) col.classList.remove("over"); });
      col.addEventListener("drop", (e) => {
        e.preventDefault(); col.classList.remove("over");
        const id = Number(e.dataTransfer.getData("text/plain") || boardDrag);
        boardDrag = null;
        if (id) move(id, drop || null);
      });
    }
    return col;
  };
  const queuedWhy = (t) => t.away ? "when you're away" : t.not_before && new Date(t.not_before) > new Date() ? "starts " + localTime(t.not_before) : t.why || "next when there is room";
  const cols = [
    column("Any free place", "Starts wherever there is room first", null,
      a.queued.filter(mine).map((t) => card(t, queuedWhy(t), t.status === "handed-back" ? "handed back" : "", { drag: true })), ""),
    ...lanes.map((l) => {
      const g = gpuFor(l);
      const pct = g && g.vram_total_mb ? Math.round((100 * g.vram_used_mb) / g.vram_total_mb) : null;
      const running = l.running.filter(mine);
      const extra = pct !== null ? h("div", { class: "gpu", title: g.name },
        h("div", { class: "label" }, h("span", {}, g.name.replace("NVIDIA GeForce ", "")), h("span", {}, gb(g.vram_used_mb) + "/" + gb(g.vram_total_mb) + " GB")),
        h("div", { class: "bar" }, h("div", { style: "width:" + pct + "%" }))) : null;
      const sub = l.cloud ? "Cloud, within your spend caps" : l.local ? "This PC" : "Other PC";
      return column(l.name, running.length ? sub + " · busy" : sub, extra, [
        ...running.map((r) => card({ id: r.task_id, title: r.title, project: r.project }, r.paused ? "paused" : r.step ? r.step + (r.steps ? " · " + r.steps : "") : "starting", r.model, { live: true })),
        ...l.queued.filter(mine).map((t) => card(t, queuedWhy(t), "", { drag: true, here: l.name })),
      ], l.name);
    }),
    column("You", "Questions, approvals and your steps", null, [
      ...approvals.map((x) => card({ id: x.task_id, title: titles[String(x.task_id)] || "Task", project: tp[String(x.task_id)] }, "wants your OK", ago(x.created_at), { go: toInbox("a:" + x.id) })),
      ...a.waiting.filter((t) => mine(t) && !asking.has(t.id)).map((t) => card(t, t.why ? t.why.kind === "question" ? "has a question" : t.why.kind === "approval" ? "wants your OK" : "waiting for you" : "waiting for you", ago(t.updated_at), { go: toInbox("w:" + t.id) })),
    ], "you"),
    column("Done today", "Finished in the last day", null,
      a.ended.filter(mine).map((t) => card(t, t.status.replace("-", " "), ago(t.updated_at)))),
  ];
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", {}, currentProject ? "Board for " + currentProject : "Board"),
      h("span", { class: "muted small" }, "Drag a card that hasn't started to another place, or pick one under it. Updates every 2 seconds.")),
    h("div", { class: "board", style: "--cols:" + cols.length }, cols));
}

// ---------- Home ----------

let rolesCache = null;
async function roleOptions() {
  if (!rolesCache) rolesCache = await api("GET", "/api/roles");
  return [["", "Forge decides (chat, or the web for links and look-ups)"], ...rolesCache.map((r) => [r.name, r.name + " · " + r.description])];
}

let modelsCache = null;
// Installed models to choose from, with "automatic" first.
async function modelOptions(autoLabel) {
  if (!modelsCache) modelsCache = await api("GET", "/api/models");
  const names = [...new Set(modelsCache.map((m) => m.name))].sort();
  return [["", autoLabel || "Best model for the task"], ...names.map((n) => [n, n])];
}

// ---------- Inbox (Home) ----------

// Home is an inbox: a list of everything that needs you or finished for
// you, and a reading pane for the one you picked. Keys: J and K move, A
// allows, D refuses, R goes to the reply box, E files a result away, O
// opens the task.
let inboxSel = "";
let inboxIdx = 0;
const inboxTask = new Map();
async function home() {
  const s = status;
  const tp = s.task_projects || {};
  const titles = s.task_titles || {};
  const approvals = (s.pending_approvals || []).filter((a) => inProject(tp[String(a.task_id)]));
  // A task waiting on an approval shows once, as the approval.
  const asking = new Set(approvals.map((a) => a.task_id));
  const waiting = (s.waiting || []).filter((t) => inProject(t.project) && !asking.has(t.id));
  const suggested = (s.suggested || []).filter((t) => inProject(t.project));
  const running = (s.running || []).filter((r) => inProject(tp[String(r.task_id)]));
  const toRead = (s.to_read || []).filter((t) => inProject(t.project));
  const noticed = !currentProject && s.noticed ? s.noticed.top || [] : [];
  const projects = await loadProjects();
  const here = currentProject ? projectInfo(currentProject) : null;
  const queuedHere = (s.queued_tasks || []).filter((t) => !here || t.project === currentProject).sort((a, b) => (b.bump - a.bump) || (a.id - b.id));

  // Every row of the list, in order, with what the pane shows for it.
  const groups = [
    ["Needs you", [
      ...approvals.map((a) => ({ key: "a:" + a.id, tag: ["Approve", "risky"], title: "#" + a.task_id + " " + (titles[String(a.task_id)] || "Task"), sub: "Wants to " + (a.details && a.details.headline ? a.details.headline : a.action), at: a.created_at, project: tp[String(a.task_id)], a })),
      ...waiting.map((t) => ({ key: "w:" + t.id, tag: t.proposal ? ["Split", "q"] : t.waiting && t.waiting.kind === "question" ? ["Question", "q"] : t.backend === "you" ? ["Your step", "q"] : ["Waiting", "q"],
        title: "#" + t.id + " " + t.title, sub: t.proposal ? "Wants to split into steps" : t.waiting ? t.waiting.why.replace(/^It asked you: /, "") : "Waiting for you", at: t.updated_at, project: t.project, t })),
      ...(s.epic_reviews || []).filter((e) => inProject(e.project)).map((e) => ({ key: "e:" + e.id, tag: ["Plan", "q"], title: "Epic #" + e.id + " " + e.goal,
        sub: planWaitWords(e), project: e.project, epicReview: e })),
    ], "Nothing needs you right now."],
    ["To read", toRead.map((t) => ({ key: "r:" + t.id, tag: [t.status === "done" ? "Done" : t.status === "failed" ? "Failed" : "Check", t.status === "done" ? "ok" : "risky"], title: "#" + t.id + " " + t.title, sub: "Finished " + ago(t.updated_at), at: t.updated_at, project: t.project, t }))],
    ["Forge noticed", noticed.map((f) => ({ key: "n:" + f.id, tag: ["Noticed", "plain"], title: f.title, sub: f.detail || f.fix || "", at: f.found_at, f }))],
    ["Suggested", suggested.map((t) => ({ key: "s:" + t.id, tag: ["Suggested", "plain"], title: "#" + t.id + " " + t.title, sub: t.why || "", project: t.project, t }))],
    ["Working", [...running.map((r) => ({ key: "run:" + r.task_id, tag: [r.backend, "work"], title: "#" + r.task_id + " " + r.title, sub: r.paused ? "Paused while Forge steps aside" : r.step ? r.step + (r.steps ? " · step " + r.steps : "") : "Starting…", at: r.started_at, project: tp[String(r.task_id)], r })),
      ...(s.paused || []).filter((t) => inProject(t.project)).map((t) => ({ key: "p:" + t.id, tag: ["Paused", "plain"], title: "#" + t.id + " " + t.title, sub: "Paused by you", at: t.updated_at, project: t.project, paused: t }))],
      queuedSummary(queuedHere, here)],
    ["Queued", queuedHere.slice(0, 8).map((t) => ({ key: "q:" + t.id, tag: ["Queued", "plain"], title: "#" + t.id + " " + t.title, sub: t.bump ? "starts next" : t.why || waitingReason(t) || "waiting for room", project: t.project, t }))],
  ];
  const items = [{ key: "new" }, ...groups.flatMap((g) => g[1])];
  let at = items.findIndex((i) => i.key === inboxSel);
  if (at < 0) {
    // What you had picked is gone (answered, say): take the row that moved
    // into its place, or the first thing that needs you.
    const firstNeed = items.findIndex((i) => /^(a|w):/.test(i.key));
    at = inboxSel && inboxIdx < items.length ? inboxIdx : firstNeed > 0 ? firstNeed : 0;
    inboxSel = items[at].key;
  }
  inboxIdx = at;
  const sel = items[at];
  const pick = (key) => () => { inboxSel = key; render(); };
  const row = (it) => h("button", { type: "button", class: "ib-row" + (it.key === inboxSel ? " on" : ""), onclick: pick(it.key), "aria-current": it.key === inboxSel ? "true" : null },
    h("span", { class: "ib-r1" }, h("b", {}, it.title), it.at ? h("small", {}, ago(it.at)) : ""),
    h("span", { class: "ib-r2" }, h("span", { class: "ib-tag " + it.tag[1] }, it.tag[0]), !currentProject && it.project ? projectTag(it.project) : "", it.sub));
  const list = h("div", { class: "ib-list", role: "list" },
    h("button", { type: "button", class: "ib-new" + (inboxSel === "new" ? " on" : ""), onclick: pick("new") }, h("span", {}, "+ New"), h("span", { class: "muted small" }, "Task, epic or schedule")),
    groups.map(([name, rows, none]) => rows.length || none ? h("div", { class: "ib-group" },
      h("div", { class: "ib-head" }, h("span", {}, name), name === "Forge noticed" && s.noticed.count > rows.length ? h("a", { href: "#/noticed" }, "all " + s.noticed.count) : h("span", {}, rows.length || "")),
      rows.length ? rows.map(row) : h("div", { class: "ib-none" }, none)) : ""));
  return h("div", {},
    h("div", { class: "row spread", style: "margin-bottom:10px" },
      here ? projectHeader(here, projects.currency) : h("h1", { style: "margin:0" }, "Inbox"),
      h("span", { class: "row small" },
        h("label", { class: "switch small", title: "Off holds new tasks: running ones carry on, nothing new starts until you turn it back on" },
          h("input", { type: "checkbox", role: "switch", checked: !s.on_hold || null, onchange: (e) => act(() => api("POST", "/api/hold", { on_hold: !e.target.checked }), e.target.checked ? "New tasks start again" : "New tasks are on hold")() }),
          h("span", {}, s.on_hold ? "New tasks: held" : "New tasks: on")),
        s.bench && s.bench.judged ? h("a", { href: "#/models", title: "Last bench round: your fixed set of test tasks, run while you were away" },
          "Bench " + s.bench.passed + "/" + s.bench.judged + (s.bench.before ? benchArrow(s.bench.passed / s.bench.judged, s.bench.before[0] / Math.max(1, s.bench.before[1])) : "")) : "",
        h("a", { href: "#/report" }, "Morning report"))),
    homeBanners(s),
    h("div", { class: "inbox" }, list, h("div", { class: "ib-pane", id: "inbox-pane" }, await inboxPane(sel, { projects, here, queuedHere }))),
    h("div", { class: "ib-keys muted small" }, "Keys: ", h("kbd", {}, "J"), " ", h("kbd", {}, "K"), " move · ", h("kbd", {}, "A"), " allow · ", h("kbd", {}, "D"), " refuse · ", h("kbd", {}, "R"), " reply · ", h("kbd", {}, "E"), " file away · ", h("kbd", {}, "O"), " open · ", h("kbd", {}, "N"), " quick capture · ", h("kbd", {}, "Ctrl K"), " jump"));
}

function homeBanners(s) {
  return [
    s.on_hold && h("div", { class: "banner aside row spread" },
      h("span", {}, "New tasks are on hold. Running tasks carry on; queued ones wait until you resume."),
      h("button", { class: "small primary", onclick: act(() => api("POST", "/api/hold", { on_hold: false }), "Resumed") }, "Resume")),
    s.quiet_hours && inQuietHours(s.quiet_hours) && h("div", { class: "banner aside row spread" },
      h("span", {}, "Quiet hours (" + quietWords(s.quiet_hours) + "): nothing new starts until they end."),
      h("a", { href: "#/schedules" }, "Change")),
    s.stepping_aside && h("div", { class: "banner aside row spread" },
      h("span", {}, "Forge is stepping aside: " + s.stepping_aside + ". Nothing new starts, and running tasks pause, until it is over."),
      h("a", { href: "#/system" }, "This PC")),
    s.problems_unseen > 0 && h("div", { class: "banner problems row spread" },
      h("span", {}, s.problems_unseen === 1 ? "1 new problem was logged." : s.problems_unseen + " new problems were logged."),
      h("a", { href: "#/problems" }, "Problems")),
    s.update_available && !updateWatch && h("div", { class: "banner row spread" },
      h("span", {}, "Forge " + s.update_available.version + " is out."),
      h("div", { class: "row" },
        h("a", { href: s.update_available.page, target: "_blank", rel: "noopener" }, "What's new"),
        h("button", { class: "small primary", onclick: act(startUpdate) }, "Update now"))),
  ];
}

// Mark results read, so they leave To read.
const readSent = new Set();
function markRead(ids) {
  const fresh = ids.filter((id) => (status.to_read || []).some((t) => t.id === id) && !readSent.has(id + "@" + status.to_read.find((t) => t.id === id).updated_at));
  if (!fresh.length) return Promise.resolve();
  for (const id of fresh) readSent.add(id + "@" + status.to_read.find((t) => t.id === id).updated_at);
  return api("POST", "/api/inbox/read", { ids: fresh });
}
function keyed(el, key) { if (el) el.dataset.key = key; return el; }

// What the reading pane shows for the row you picked.
async function inboxPane(it, ctx) {
  const open = (id) => keyed(h("a", { href: "#/tasks/" + id, class: "button" }, "Open task"), "o");
  if (it.key === "new") return newTaskCard(ctx);
  if (it.a) {
    const card = approvalCard(it.a);
    keyed(card.querySelector("button.primary"), "a");
    keyed(card.querySelector("button.danger"), "d");
    keyed(card.querySelector('a[href^="#/tasks/"]'), "o");
    return card;
  }
  if (it.key.startsWith("w:")) {
    const splitOpts = it.t.proposal ? { roles: await roleOptions(), models: await modelOptions() } : null;
    const card = homeWaiting(it.t, splitOpts);
    return h("div", {}, card, it.t.web_offer && allowWebBanner(it.t), h("div", { class: "row" }, open(it.t.id)));
  }
  if (it.f) return noticedCard(it.f);
  if (it.key.startsWith("s:")) return suggestedCards([it.t])[0];
  if (it.r) {
    const r = it.r;
    return h("div", { class: "card" },
      h("div", { class: "row spread" }, h("h3", {}, "#" + r.task_id + " " + r.title), h("span", { class: "muted small" }, r.model + " on " + r.backend + " · " + ago(r.started_at))),
      r.step && !r.paused ? h("div", { class: "small" }, "Now: " + r.step + (r.steps ? " · step " + r.steps : "")) : null,
      r.paused ? h("div", { class: "muted small" }, "Paused while Forge steps aside.") :
      r.live ? h("div", { class: "live live-reply" }, liveReply(r.live)) : h("div", { class: "muted small" }, "Starting..."),
      contextGauge(r.context),
      h("div", { class: "row", style: "margin-top:8px" }, open(r.task_id),
        h("button", { title: "Stop for now and keep what it has done", onclick: act(() => api("POST", `/api/tasks/${r.task_id}/pause`), "Paused") }, "Pause"),
        h("button", { class: "danger", onclick: act(() => api("POST", `/api/tasks/${r.task_id}/stop`), "Cancelled") }, "Cancel")));
  }
  if (it.epicReview) {
    const e = it.epicReview;
    return h("div", { class: "card" },
      h("h3", {}, "Epic #" + e.id + " " + e.goal),
      h("p", {}, "Its plan is ready and nothing runs until you say so. " + planWaitWords(e) + "."),
      h("p", { class: "muted small" }, "On the epic's page you can answer the questions (or go with the assumptions it made), change any step, then Approve."),
      h("div", { class: "row" },
        keyed(h("a", { class: "button primary", href: "#/epics/" + e.id }, e.questions ? "Answer and approve" : "Review and approve"), "o"),
        e.planner_task && h("a", { class: "button", href: "#/tasks/" + e.planner_task }, "See how it planned")));
  }
  if (it.paused) {
    const t = it.paused;
    return h("div", { class: "card" },
      h("h3", {}, "#" + t.id + " " + t.title),
      h("div", { class: "muted small" }, "Paused by you " + ago(t.updated_at) + ". It carries on from where it stopped."),
      h("div", { class: "row", style: "margin-top:10px" }, resumeButtons(t.id), open(t.id)));
  }
  if (it.key.startsWith("q:")) {
    const t = it.t;
    return h("div", { class: "card" },
      h("h3", {}, "#" + t.id + " " + t.title),
      h("div", { class: "muted small" }, t.bump ? "Starts next." : (t.why || waitingReason(t) || "Waiting for room") + "."),
      h("div", { class: "row", style: "margin-top:10px" }, open(t.id),
        !t.bump && h("button", { onclick: act(() => api("POST", `/api/tasks/${t.id}/bump`, { on: true }), "It starts next") }, "Do this next")));
  }
  // A result to read: the end of its conversation, with a reply box.
  const t = it.t;
  let d = inboxTask.get(t.id);
  if (!d || d.at !== t.updated_at) {
    d = { at: t.updated_at, data: await api("GET", "/api/tasks/" + t.id) };
    inboxTask.set(t.id, d);
  }
  const conv = (d.data.conversation || []).slice(-3);
  return h("div", { class: "card" },
    h("div", { class: "row spread" }, h("h3", {}, "#" + t.id + " " + t.title), pill(t.status)),
    h("div", { class: "muted small", style: "margin-bottom:8px" }, [t.project, "finished " + ago(t.updated_at)].join(" · ")),
    chatView(d.data.task, conv, true),
    d.data.web_offer && allowWebBanner(t),
    h("div", { class: "row", style: "margin-top:10px" },
      keyed(h("button", { onclick: act(() => markRead([t.id]), "Filed away") }, "File away"), "e"),
      h("button", { title: "Finished with it: it stops waiting for you and won't try again. Reply on its page to carry on.", onclick: act(() => api("POST", `/api/tasks/${t.id}/close`), "Closed") }, "Close"),
      open(t.id)));
}

// The ask box, with what else used to sit on Home.
// The ask box at the top of the Inbox: one box, for a task, an epic or a
// schedule. A task's options fold under one plain line.
let askMode = readStore("forge-ask-mode") || "task";
let askOptionsOpen = false;
async function newTaskCard(ctx) {
  const s = status;
  const { projects, here } = ctx;
  const setMode = (m) => () => { askMode = m; writeStore("forge-ask-mode", m); render(); };
  const modes = h("div", { class: "seg ask-modes", role: "tablist", "aria-label": "What to start" },
    [["task", "Task", "One thing, done now or later"], ["epic", "Epic", "A big goal, planned into steps"], ["schedule", "Schedule", "Work that repeats or waits for something"]].map(([m, name, say]) =>
      h("button", { type: "button", role: "tab", "aria-selected": askMode === m ? "true" : "false", class: askMode === m ? "on" : "", title: say, onclick: setMode(m) }, name)));
  let tries = null;
  try { tries = await api("GET", "/api/try"); } catch (e) { if (e instanceof NeedToken) throw e; }
  const body = askMode === "epic" ? await askEpic() : askMode === "schedule" ? h("div", { class: "ask-sched" }, newScheduleForm(true)) : await askTask(here);
  return h("div", {},
    h("div", { class: "card ask-card" }, modes, body),
    !currentProject && projectCards(projects),
    tries && tries.enabled && !currentProject && tryCard(tries.examples),
    here && projectExtras(here),
    (s.missed_schedules || []).length ? h("div", {},
      h("h2", {}, "Caught up"),
      s.missed_schedules.map((m) => h("div", { class: "card small" },
        `Schedule "${m.schedule}" missed ${m.missed} time(s) while the PC was off; ran once as task #${m.caught_up_as_task}.`))) : "");
}

// Try Forge, folded away once you have asked for a few things yourself.
function tryCard(examples) {
  const used = (status.to_read || []).length + (status.waiting || []).length + (status.running || []).length > 2;
  if (!used) return tryForge(examples);
  return h("details", { class: "card try-folded" }, h("summary", { class: "small muted" }, "Try Forge: ready-made examples"), tryForge(examples));
}

async function askTask(here) {
  const prompt = h("textarea", { "data-keep": "new-prompt", spellcheck: "true", placeholder: "What do you want done? e.g. Compare SQLite and DuckDB for a small app. Start with @coder, @researcher or another role to pick who does it." });
  const role = select(here ? [["", "Project default" + (here.defaults.role ? " (" + here.defaults.role + ")" : "")], ...(await roleOptions()).slice(1)] : await roleOptions(), "", { "data-keep": "new-role" });
  const python = select(await pythonOptions(), "", { "data-keep": "new-python", title: "Where this task's Python runs" });
  const model = select(await modelOptions(), "", { "data-keep": "new-model", title: "Which model does it. Forge picks the best one for this kind of work unless you choose." });
  const when = select(WHEN_OPTIONS, "", { "data-keep": "new-when", title: "When it starts. For a repeating task, use Schedule above." });
  const minds = h("input", { type: "checkbox", "data-keep": "new-minds" });
  const docPacks = await readyDocs();
  const docsPick = docPacks.length ? select([["", "Docs: as set up"], ...docPacks.map((p) => [p.slug, "Docs: + " + p.name])], "", { "data-keep": "new-docs", title: "Reference docs it can search, on top of the ones its project and role use (see Docs)" }) : null;
  keyed(prompt, "r");
  const webNote = webHint(prompt, role);
  // The options in one line of plain words; click to change them.
  const summary = h("span", {});
  const say = () => {
    const pickText = (sel) => sel.options[sel.selectedIndex] ? sel.options[sel.selectedIndex].textContent : "";
    const parts = [
      role.value ? "as " + role.value : "Forge picks who",
      model.value ? "with " + model.value : "and the best model",
      when.value ? pickText(when).toLowerCase() : "starts now",
      python.value ? "Python: " + pickText(python) : "",
      docsPick && docsPick.value ? pickText(docsPick) : "",
      minds.checked ? "two minds" : "",
    ].filter(Boolean);
    summary.textContent = parts.join(" · ");
  };
  for (const el of [role, model, when, python, docsPick, minds]) if (el) el.addEventListener("change", say);
  say();
  const options = h("details", { class: "ask-options", open: askOptionsOpen || null, ontoggle: (e) => { askOptionsOpen = e.currentTarget.open; } },
    h("summary", { class: "small" }, h("span", { class: "muted" }, "Options: "), summary),
    h("div", { class: "row", style: "margin-top:8px" },
      h("div", { class: "grow", style: "min-width:200px" }, role),
      h("div", {}, model), h("div", {}, python), docsPick && h("div", {}, docsPick), h("div", {}, when),
      h("label", { class: "row small", style: "gap:6px;margin:0", title: "Two models that answer differently each answer, then a merge keeps the best of both. Takes about twice as long. See Models › How differently your models answer." }, minds, "Two minds")),
    askChips(prompt, role, python));
  return h("div", {},
    prompt,
    webNote,
    h("div", { class: "row spread ask-foot" }, options,
      h("button", { class: "primary", onclick: act(async () => {
        const text = prompt.value.trim();
        if (!text) throw new Error("Say what you want done first.");
        const firstLine = text.split("\n")[0].slice(0, 80);
        const t = await api("POST", "/api/tasks", {
          project: currentProject || "inbox", title: firstLine, spec: text, role: role.value || null, queue: true,
          model: model.value || null, at: when.value || null, ...pythonChoice(python.value),
          docs: docsPick && docsPick.value ? [docsPick.value] : [],
          minds: minds.checked,
        });
        prompt.value = "";
        minds.checked = false;
        location.hash = "#/tasks/" + t.id;
        return t;
      }, (t) => (t.away ? "Starts when you're away from the PC" : t.not_before ? "Starts " + localTime(t.not_before) : "Started") + (t.web_why ? "; it may read the web because " + t.web_why : "")) }, "Start")));
}

// An epic from the Inbox: the goal, notes, where it works, and whether you
// see the plan before it starts.
async function askEpic() {
  const goal = h("textarea", { "data-keep": "epic-goal", spellcheck: "true", placeholder: "A big goal, e.g. A recipe app with search and a shopping list" });
  const notes = h("textarea", { "data-keep": "epic-notes", rows: 2, spellcheck: "true", placeholder: "Notes (optional): constraints, what done looks like" });
  const review = h("input", { type: "checkbox", checked: "checked" });
  const where = await spaceChooser("own");
  return h("div", {},
    h("p", { class: "muted small", style: "margin:0 0 6px" }, "Forge plans it as requirements and small steps, then runs them. You can add to or change it later from its page."),
    goal, h("div", { style: "margin-top:6px" }, notes),
    h("details", { class: "ask-options" }, h("summary", { class: "small" }, h("span", { class: "muted" }, "Where it works: "), "its own folder and container (change)"), where.el),
    h("div", { class: "row spread ask-foot" },
      h("label", { class: "row small", style: "gap:6px;margin:0" }, review, "Let me review the plan first"),
      h("button", { class: "primary", onclick: act(async () => {
        if (!goal.value.trim()) throw new Error("Say what the goal is first.");
        const r = await api("POST", "/api/epics", Object.assign({ goal: goal.value, spec: notes.value, project: currentProject || "inbox", review: review.checked }, where.value()));
        goal.value = ""; notes.value = "";
        location.hash = "#/epics/" + r.epic.id;
        return r;
      }, "Planning") }, "Start planning")));
}

// Inbox keys, unless you are typing somewhere.
document.addEventListener("keydown", (e) => {
  if (view.name !== "home" || e.ctrlKey || e.metaKey || e.altKey || document.getElementById("jump-box")) return;
  const t = e.target;
  if (t && (t.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(t.tagName))) return;
  const k = e.key.toLowerCase();
  const rows = [...document.querySelectorAll(".ib-new, .ib-row")];
  const now = rows.findIndex((r) => r.classList.contains("on"));
  if (k === "j" || k === "k") {
    const next = rows[Math.max(0, Math.min(rows.length - 1, now + (k === "j" ? 1 : -1)))];
    if (next) { e.preventDefault(); next.click(); next.scrollIntoView({ block: "nearest" }); }
    return;
  }
  const target = document.querySelector(`#inbox-pane [data-key="${k}"]`) ||
    (k === "r" ? document.querySelector("#inbox-pane textarea, #inbox-pane input[type=text]") : null);
  if (!target) return;
  e.preventDefault();
  if (k === "r") target.focus(); else target.click();
});

// Chips above the ask box that start the ask for a tool, in plain words.
const ASK_CHIPS = [
  { name: "Remember", text: "Remember that ", role: "", hint: "Saved to memory for later tasks. See it on the Memory page." },
  { name: "Schedule", text: "Every weekday at 7am, ", role: "", hint: "Say when and what. You confirm the schedule before it is added; see the Schedules page." },
  { name: "Python", text: "Use Python to ", role: "", python: "", hint: "Runs in a locked-down container with no internet." },
  { name: "Search web", text: "Search the web and ", role: "researcher", hint: "Searches and reads pages, then answers with links." },
];
// Under the ask box: an ask with a link, a repository or "look up" gets
// the research permissions (read the web) unless you picked a role.
// Mirrors permissions::web_reason.
function webReason(text) {
  const t = text.toLowerCase();
  if (/https?:\/\/|www\./.test(t)) return "it has a link";
  if (/(github\.com|gitlab\.com|codeberg\.org|bitbucket\.org)\//.test(t)) return "it names a repository";
  if (/search the web|search online|search for|look up|look online|google|latest news|latest version|latest release|on the web|on the internet|find online|research /.test(t)) return "it asks to look something up";
  return null;
}
function webHint(prompt, role) {
  const el = h("div", { class: "muted small web-hint", style: "margin-top:4px" });
  const show = () => {
    const why = !role.value && !/^\s*@/.test(prompt.value) && webReason(prompt.value);
    el.replaceChildren(why ? h("span", {}, "🌐 It may read the web, because " + why + ". Pick a role to change that.") : "");
  };
  prompt.addEventListener("input", show);
  role.addEventListener("change", show);
  show();
  return el;
}

// "Allow web and run again", for a task that can't reach the web but needs it.
function allowWebBanner(t) {
  return h("div", { class: "banner attention row spread", style: "margin-top:14px" },
    h("span", {}, h("strong", {}, "It needs the web. "), "This task's permissions don't include the web. Allow it to search, open pages and download public repositories, then it runs again from where it stopped."),
    h("button", { class: "small primary", onclick: act(() => api("POST", `/api/tasks/${t.id}/allow-web`), "Allowed; running again") }, "Allow web and run again"));
}

function askChips(prompt, role, python) {
  const hint = h("span", { class: "small muted" });
  return h("div", { class: "row chips", style: "flex-wrap:wrap;gap:6px;margin-bottom:8px" },
    ASK_CHIPS.map((c) => h("button", { class: "small chip", title: c.hint, onclick: () => {
      const rest = prompt.value.trim();
      const known = ASK_CHIPS.find((o) => rest.startsWith(o.text.trim()));
      const body = known ? rest.slice(known.text.trim().length).trim() : rest;
      prompt.value = c.text + body;
      if ([...role.options].some((o) => o.value === c.role)) role.value = c.role;
      if (c.python !== undefined) python.value = c.python;
      hint.textContent = c.hint;
      prompt.focus();
      prompt.setSelectionRange(prompt.value.length, prompt.value.length);
    } }, c.name)),
    hint);
}

const WHEN_OPTIONS = [["", "Now"], ["away", "When I'm away"], ["in 1 hour", "In 1 hour"], ["tonight", "Tonight (9pm)"], ["tomorrow morning", "Tomorrow 7am"]];
function localTime(iso) {
  return new Date(iso).toLocaleString(undefined, { weekday: "short", hour: "2-digit", minute: "2-digit" });
}
function quietWords(spec) {
  const [a, b] = spec.split("-").map((x) => String(parseInt(x, 10)).padStart(2, "0") + ":00");
  return a + " to " + b;
}
function inQuietHours(spec) {
  const [a, b] = spec.split("-").map((x) => parseInt(x, 10));
  const hr = new Date().getHours();
  return a < b ? hr >= a && hr < b : hr >= a || hr < b;
}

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
      sc.enabled && h("button", { onclick: act(() => api("POST", schedPath(sc.name, "/enabled"), { on: false }), "Paused") }, "Pause until I resume"),
      sc.enabled && h("button", { onclick: act(() => api("POST", schedPath(sc.name, "/enabled"), { on: false, until: "tomorrow at " + new Date().toTimeString().slice(0, 5) }), (r) => "Paused until " + r.until) }, "Pause for a day"),
      sc.enabled && h("div", { class: "row" }, until, h("button", { class: "small", onclick: act(() => api("POST", schedPath(sc.name, "/enabled"), { on: false, until: until.value }), (r) => "Paused until " + r.until) }, "Pause until")),
      h("button", { class: "danger", onclick: act(() => api("DELETE", schedPath(sc.name)), "Deleted") }, "Delete"))));
  return h("div", { class: "row sched-actions" }, btns);
}

function schedRow(sc) {
  return h("div", { class: "card sched-row" + (sc.status.key === "needs-you" ? " attention" : "") + (sc.enabled || sc.status.key === "needs-you" ? "" : " off") },
    schedGlyph(sc.kind),
    h("div", { class: "grow sched-main" },
      h("div", { class: "row" },
        h("a", { class: "sched-title", href: "#/schedules/" + encodeURIComponent(sc.name) }, sc.template.title),
        h("span", { class: "pill sched-" + sc.status.key }, sc.status.label)),
      h("div", { class: "small" }, h("strong", {}, sc.kind_label), " · ", sc.summary),
      h("div", { class: "small muted" }, sc.now_line),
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
      const go = () => { inboxSel = w.key; location.hash = "#/"; };
      g.addEventListener("click", go); g.addEventListener("keydown", (e) => { if (e.key === "Enter") go(); });
      kids.push(g);
    }
    if (yours.length) kids.push(svgEl("text", { x: x(now) + 8, y: youY + 4, class: "d-label strong" }, yours.length + " waiting on you"));
    kids.push(svgEl("line", { x1: x(now), x2: x(now), y1: T - 8, y2: H, class: "d-now" }), svgEl("text", { x: x(now) + 4, y: T - 12, class: "d-now-t" }, "now"));
    box.replaceChildren(svgEl("svg", { width: W, height: H, viewBox: `0 0 ${W} ${H}` }, kids));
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
    return b;
  };
  let timer = null;
  const update = () => {
    clearTimeout(timer);
    timer = setTimeout(async () => {
      try {
        const p = await api("POST", "/api/schedules/preview", body());
        preview.replaceChildren(h("div", { class: "tiny muted" }, "IN PLAIN WORDS"), h("div", {}, p.summary), p.next_local ? h("div", { class: "small muted" }, "First run " + p.next_local + ".") : null);
        preview.classList.remove("error");
      } catch (e) {
        preview.replaceChildren(e.message);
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
    h("h2", {}, "Quiet hours"),
    h("div", { class: "card" },
      h("p", { class: "small muted", style: "margin-top:0" }, "Nothing new starts during these hours; a running task finishes. Give two hours, such as 18-23, or 22-6 over midnight. Schedules that fall in them wait until the hours end, and say so on their row."),
      h("div", { class: "row" }, quiet,
        h("button", { onclick: act(() => api("POST", "/api/quiet-hours", { hours: quiet.value }), (r) => r.quiet_hours ? "Quiet hours set" : "Quiet hours off") }, "Save"),
        status.quiet_hours && h("button", { class: "small", onclick: act(() => api("POST", "/api/quiet-hours", { hours: "" }), "Quiet hours off") }, "Turn off"))));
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
  return h("div", {},
    h("a", { class: "small", href: "#/schedules" }, "← Schedules"),
    h("div", { class: "row spread" },
      h("div", {}, h("div", { class: "row" }, schedGlyph(sc.kind), h("h1", { style: "margin:0" }, sc.template.title), h("span", { class: "pill sched-" + sc.status.key }, sc.status.label)),
        h("div", { class: "muted small" }, sc.kind_label + " · project " + sc.template.project + (p.made_by_task ? " · suggested by task #" + p.made_by_task + (p.made_by_model ? " (" + p.made_by_model + ")" : "") : ""))),
      schedActions(sc)),
    h("div", { class: "card" }, h("div", {}, sc.summary), h("div", { class: "small muted", style: "margin-top:4px" }, sc.now_line), sc.quiet_note && h("div", { class: "small warn-text" }, sc.quiet_note),
      p.why ? h("div", { class: "small", style: "margin-top:4px" }, "Why: " + p.why) : null),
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
        h("button", { class: "primary", onclick: act(() => api("POST", schedPath(name, "/edit"), Object.assign({}, p, { ask: askEl.value, when: whenEl.value, stop: { max_runs: p.max_runs, max_hours: p.max_hours, no_gain: p.no_gain, fail_streak: p.fail_streak, ends: p.ends ? new Date(p.ends).toISOString().slice(0, 10) : undefined } })), "Saved") }, "Save"))),
    h("details", {}, h("summary", {}, "Raw settings (for coders)"),
      h("pre", { class: "brief" }, JSON.stringify({ name: sc.name, cron: sc.cron, plan: p, state: st }, null, 2))));
}

// ---------- project views ----------

function projectHeader(p, cur) {
  return h("div", { class: "phead", style: "--pc:" + p.color },
    h("div", { class: "row spread" },
      h("h1", {}, p.name),
      h("span", { class: "row" },
        h("span", { class: "pill prio-" + p.priority, title: "Which project's work starts first" }, p.priority + " priority"),
        h("a", { class: "button small", href: "#/projects/" + encodeURIComponent(p.name) }, "Project settings"))),
    h("div", { class: "muted small mono" },
      (p.root || "No folder: tasks work in their own scratch folder") + (p.check ? " · check: " + p.check : "")),
    h("div", { class: "muted small" },
      [p.done + " done", monthCost(p.cost_month, cur), p.defaults.role && "role " + p.defaults.role, p.defaults.backend && "on " + p.defaults.backend].filter(Boolean).join(" · ")));
}

function projectCards(data) {
  const list = data.projects.filter((p) => p.tasks || p.name !== "inbox" || p.queued);
  if (!list.length) return "";
  return h("div", {},
    h("div", { class: "row spread" }, h("h2", {}, "Projects"), h("a", { href: "#/projects/new", class: "small" }, "New project")),
    h("div", { class: "pcards" }, list.map((p) => h("button", { class: "pcard", style: "--pc:" + p.color, onclick: () => { setProject(p.name); render(true); } },
      h("div", { class: "row spread" }, h("strong", {}, p.name),
        p.waiting ? h("span", { class: "pill attention" }, p.waiting + " need" + (p.waiting === 1 ? "s" : "") + " you") : h("span", { class: "muted small" }, p.priority === "normal" ? "" : p.priority + " priority")),
      h("div", { class: "muted small mono" }, p.name === "inbox" && !p.root ? "Quick asks from Home" : p.root || "No folder"),
      h("div", { class: "small" }, p.running + " running · " + p.queued + " queued" + (p.epics ? " · " + p.epics + " epic" + (p.epics === 1 ? "" : "s") : "")),
      h("div", { class: "muted small" }, p.next_schedule ? "Next: " + p.next_schedule.title + ", " + p.next_schedule.local : p.schedules ? "Schedules paused" : "No schedules"),
      h("div", { class: "muted small" }, monthCost(p.cost_month, data.currency) + (p.last_active ? " · active " + ago(p.last_active) : ""))))));
}

function projectExtras(p) {
  return h("div", { class: "row", style: "gap:16px;flex-wrap:wrap;margin-top:8px" },
    h("a", { href: "#/tasks" }, p.tasks + " task" + (p.tasks === 1 ? "" : "s")),
    h("a", { href: "#/epics" }, p.epics + " epic" + (p.epics === 1 ? "" : "s")),
    h("a", { href: "#/schedules" }, p.next_schedule ? "Next schedule: " + p.next_schedule.title + ", " + p.next_schedule.local : p.schedules + " schedule" + (p.schedules === 1 ? "" : "s")),
    h("a", { href: "#/memory" }, "Memory"));
}

// Add a project, or change its folder, colour, priority and defaults.
async function projectSettings(name) {
  const isNew = name === "new";
  const data = await loadProjects(true);
  const p = isNew ? { name: "", root: "", check: "", color: "#2f6fb0", priority: "normal", defaults: {} } : data.projects.find((x) => x.name === name);
  if (!p) return empty("No project named " + name + ".");
  const nameIn = h("input", { value: p.name, placeholder: "e.g. Recipe app", disabled: !isNew });
  const root = h("input", { value: p.root || "", placeholder: "D:\\code\\recipe-app (optional)" });
  const check = h("input", { value: p.check || "", placeholder: "e.g. cargo test (optional)" });
  const color = h("input", { type: "color", value: p.color });
  const prio = select([["high", "High: its work starts first"], ["normal", "Normal"], ["low", "Low: when nothing else is waiting"]], p.priority);
  const role = select(await roleOptions(), p.defaults.role || "");
  const backend = select([["", "Wherever there is room"], ...(status.backends || []).map((b) => [b.name, b.name + (b.cloud ? " (cloud)" : "")])], p.defaults.backend || "");
  const python = select(await pythonOptions(), p.defaults.python || "");
  return h("div", {},
    h("h1", {}, isNew ? "New project" : "Project settings"),
    h("div", { class: "card form" },
      field("Name", nameIn),
      field("Folder its tasks work in. A git repository gets a branch per task.", root),
      field("Check command, run when a task finishes", check),
      h("div", { class: "row", style: "gap:16px;flex-wrap:wrap" },
        field("Colour", color),
        h("div", { class: "grow" }, field("Priority", prio))),
      h("h3", {}, "Defaults for new tasks"),
      h("div", { class: "row", style: "gap:12px;flex-wrap:wrap" },
        h("div", { class: "grow" }, field("Role", role)),
        h("div", { class: "grow" }, field("Where it runs", backend)),
        h("div", { class: "grow" }, field("Python", python))),
      h("div", { class: "row", style: "margin-top:12px" },
        h("button", { class: "primary", onclick: act(async () => {
          const r = await api("POST", "/api/projects", {
            name: nameIn.value, root: root.value, check: check.value, color: color.value, priority: prio.value,
            defaults: { role: role.value || null, backend: backend.value || null, python: python.value || null },
          });
          await loadProjects(true);
          setProject(r.name);
          location.hash = "#/";
          return r;
        }, isNew ? "Project added" : "Saved") }, isNew ? "Add project" : "Save"),
        h("a", { href: "#/", class: "small" }, "Cancel"))),
    h("p", { class: "muted small" }, "Priority: when a GPU frees up, the next task comes from the highest-priority project with work waiting. Projects at the same level take turns, and a task that has waited two hours moves up a level, so nothing waits forever. Use Do this next on a task to start it ahead of the queue."),
    !isNew && h("h2", {}, "Rules"),
    !isNew && h("p", { class: "muted small" }, "Every task in this project is told to follow these."),
    !isNew && await rulesCard(p.name),
    !isNew && p.root && h("h2", {}, "Files tasks leave alone"),
    !isNew && p.root && await ignoreCard(p.name),
    !isNew && p.root && h("h2", {}, "Task branches"),
    !isNew && p.root && branchesCard(p.name));
}

// The project's .forgeignore, edited in the window.
async function ignoreCard(project) {
  const r = await api("GET", `/api/projects/${encodeURIComponent(project)}/ignore`);
  if (!r.available) return "";
  const box = h("textarea", { rows: 5, class: "mono", "data-keep": "ignore-" + project, placeholder: "secrets/\n*.pem\n/private-notes.md" });
  box.value = r.text;
  return h("div", { class: "card" },
    h("p", { class: "small muted", style: "margin-top:0" },
      "One pattern per line, as in .gitignore: a folder ends with /, * matches any name, a leading / means only at the top, and ! makes an exception. Tasks cannot read, list, search or change what is listed, the code map leaves it out, and a command that names one of these paths asks you first. Saved as " + r.path + "."),
    box,
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary small", onclick: act(() => api("POST", `/api/projects/${encodeURIComponent(project)}/ignore`, { text: box.value }),
        (x) => x.patterns.length ? "Saved: " + x.patterns.length + " pattern" + (x.patterns.length === 1 ? "" : "s") : "Saved: nothing is left out") }, "Save")));
}

// Forge's branches for this project's tasks, to tidy up old ones.
function branchesCard(project) {
  const box = h("div", { class: "card" }, h("div", { class: "muted small" }, "Loading branches…"));
  const url = `/api/projects/${encodeURIComponent(project)}/branches`;
  api("GET", url).then((r) => {
    if (!r.available) return box.replaceChildren(h("div", { class: "muted small" }, r.why));
    const list = r.branches;
    if (!list.length) return box.replaceChildren(h("div", { class: "muted small" }, "No task branches. Each task in a git project works on its own forge/task-N branch, and they show here until you delete them."));
    const merged = list.filter((b) => b.merged && !b.in_use);
    box.replaceChildren(
      h("div", { class: "row spread" },
        h("div", { class: "small" }, list.length + " task branch" + (list.length === 1 ? "" : "es") + ", " + merged.length + " already merged"),
        merged.length ? h("button", { class: "small primary", title: "Delete every merged branch whose task is finished, with its folder", onclick: act(() => api("POST", url, {}),
          (x) => "Deleted " + x.deleted.length + " branch" + (x.deleted.length === 1 ? "" : "es") + (x.kept.length ? ", kept " + x.kept.length : "")) }, "Delete merged branches") : ""),
      h("div", { class: "branch-list" }, list.map((b) => h("div", { class: "row spread branch-row" },
        h("div", { class: "grow" },
          h("span", { class: "mono" }, b.name), " ",
          b.merged ? h("span", { class: "pill done" }, "merged") : h("span", { class: "pill" }, b.ahead + " commit" + (b.ahead === 1 ? "" : "s") + " not merged"),
          b.in_use && h("span", { class: "pill attention" }, "in use"),
          h("div", { class: "muted small" },
            (b.task ? h("a", { href: "#/tasks/" + b.task.id }, "Task " + b.task.id + ": " + b.task.title) : "No task") ,
            " · last commit " + ago(new Date(b.last_commit * 1000).toISOString()) + (b.worktree ? " · has a folder" : ""))),
        !b.in_use && h("button", { class: "small" + (b.merged ? "" : " danger"), onclick: act(async () => {
          if (!b.merged && !confirm(`${b.name} has ${b.ahead} commit(s) that are not merged. Delete it anyway? This cannot be undone.`)) throw new Error("Kept.");
          return api("POST", url, { branches: [b.name] });
        }, (x) => x.deleted.length ? "Deleted" : "Kept: " + (x.kept[0] || {}).why) }, "Delete")))));
  }).catch((e) => box.replaceChildren(h("div", { class: "bad small" }, e.message)));
  return box;
}

// ---------- rules ----------

// Turn a correction into a rule: edit the wording, choose where it applies.
function ruleEditor(button, text, project) {
  const row = button.closest(".event");
  if (row.querySelector(".rule-editor")) return;
  const box = h("input", { value: text.replace(/^The assumption ".*" is wrong: /, "").split("\n")[0].slice(0, 400) });
  const where = select([[project, "Tasks in " + project], ["", "Tasks in every project"]], project);
  const ed = h("div", { class: "rule-editor" },
    h("div", { class: "small muted" }, "Say it as a rule every task should follow, such as \"Show prices in NZD\"."),
    box,
    h("div", { class: "row", style: "margin-top:6px" }, where,
      h("button", { class: "primary small", onclick: act(async () => {
        await api("POST", "/api/rules", { text: box.value, project: where.value || null });
        ed.remove();
      }, "Saved as a rule") }, "Save rule"),
      h("button", { class: "small", onclick: () => ed.remove() }, "Cancel")));
  row.append(ed);
  box.focus();
}

// The rules for one project ("" for every project), with add and remove.
async function rulesCard(project) {
  const all = await api("GET", "/api/rules");
  const list = project ? (all.projects[project] || []) : all.all;
  const box = h("input", { "data-keep": "rule-new-" + project, placeholder: project ? "e.g. Run cargo fmt before finishing" : "e.g. Show money in NZD" });
  return h("div", { class: "card" },
    list.length ? h("ul", { class: "rules" }, list.map((r) => h("li", { class: "row spread" }, h("span", {}, r),
      h("button", { class: "small danger", onclick: act(() => api("POST", "/api/rules", { text: r, project: project || null, remove: true }), "Removed") }, "Remove"))))
      : h("p", { class: "muted small" }, "No rules yet. Add one here, or use Save as rule on a correction in a task's conversation."),
    h("div", { class: "row", style: "margin-top:8px" }, h("div", { class: "grow" }, box),
      h("button", { onclick: act(async () => { await api("POST", "/api/rules", { text: box.value, project: project || null }); box.value = ""; }, "Rule added") }, "Add rule")),
    project && all.all.length ? h("p", { class: "muted small" }, "Tasks here also follow the " + all.all.length + " rule" + (all.all.length === 1 ? "" : "s") + " for every project, in Settings.") : "");
}

// ---------- mockup studio ----------

// A thumbnail: the screenshot if there is one.
function mockupThumb(m) {
  const img = h("img", { alt: "", class: "thumb" });
  if (m.shot) {
    fetch(`/api/mockups/${m.id}/shot`, { headers: { Authorization: "Bearer " + token } })
      .then((r) => (r.ok ? r.blob() : null))
      .then((b) => { if (b) img.src = URL.createObjectURL(b); });
  }
  return h("div", { class: "thumbbox" }, m.shot ? img : h("span", { class: "muted small" }, "No picture"));
}
function mockupCard(m) {
  return h("a", { class: "mcard", href: "#/mockups/" + m.id },
    mockupThumb(m),
    h("div", { class: "row spread" }, h("strong", {}, m.name.split("/").pop()), pill(m.status)),
    h("div", { class: "muted small" }, (m.project && !currentProject ? m.project + " · " : "") + "#" + m.task_id + " " + (m.task_title || "") + " · v" + m.version));
}
async function taskMockups(id) {
  const list = await api("GET", "/api/mockups?task=" + id);
  if (!list.length) return "";
  return h("div", {}, h("h2", {}, "Mockups"), h("div", { class: "mcards" }, list.map(mockupCard)));
}
async function mockups() {
  const list = (await api("GET", "/api/mockups")).filter((m) => inProject(m.project));
  return h("div", {},
    h("h1", {}, currentProject ? "Mockups in " + currentProject : "Mockups"),
    h("p", { class: "muted" }, "Every HTML mockup a task writes is kept here as a version you can look at, comment on and approve before anything is built. Ask for one with the mockup playbook, or the designer role."),
    list.length ? h("div", { class: "mcards" }, list.map(mockupCard))
      : empty("No mockups yet. Try Playbooks, then mockup."));
}

// The mockup in a sandboxed frame, through a short-lived link: it has no
// network and no access to Forge. A small script in it reports its height
// and, in comment mode, where you clicked.
function mockupFrame(id, onPin) {
  const frame = h("iframe", { sandbox: "allow-scripts", class: "mframe", title: "Mockup preview" });
  const pins = h("div", { class: "pins" });
  const box = h("div", { class: "mbox" }, frame, pins);
  api("POST", `/api/mockups/${id}/ticket`).then((r) => { frame.src = r.url; }).catch(handleError);
  const listener = (e) => {
    if (!document.body.contains(frame)) { removeEventListener("message", listener); return; }
    if (e.source !== frame.contentWindow || !e.data) return;
    if (e.data.forge === "size") frame.style.height = Math.min(Math.max(e.data.h, 300), 5000) + "px";
    if (e.data.forge === "pin" && onPin) onPin(e.data);
  };
  addEventListener("message", listener);
  return { box, frame, pins, mode: (on) => frame.contentWindow && frame.contentWindow.postMessage({ forge: "mode", on }, "*") };
}

let studioState = { commenting: false, compare: "" };
async function studio(id, fresh) {
  if (fresh) studioState = { commenting: false, compare: "" };
  const d = await api("GET", "/api/mockups/" + id);
  const m = d.mockup;
  const open = d.comments.filter((c) => !c.sent);
  const draft = h("textarea", { "data-keep": "pin-" + id, placeholder: "Your comment on the place you clicked" });
  const overall = h("textarea", { "data-keep": "changes-" + id, placeholder: "Overall changes (optional), e.g. Make it feel calmer, fewer colours" });
  let pending = null;
  const pinForm = h("div", { class: "card pinform", hidden: true },
    h("div", { class: "small muted pinwhere" }),
    draft,
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary", onclick: act(async () => {
        if (!pending) throw new Error("Click on the mockup first.");
        await api("POST", `/api/mockups/${id}/comments`, { ...pending, body: draft.value });
        draft.value = ""; pending = null;
        return true;
      }, () => { render(); return "Comment added"; }) }, "Add comment"),
      h("button", { onclick: () => { pending = null; pinForm.hidden = true; } }, "Cancel")));
  const main = mockupFrame(id, (p) => {
    pending = { x: p.x, y: p.y, target: p.target };
    pinForm.hidden = false;
    pinForm.querySelector(".pinwhere").textContent = "On " + p.target;
    draft.focus();
  });
  const drawPins = () => main.pins.replaceChildren(...d.comments.map((c, i) =>
    h("span", { class: "pin" + (c.sent ? " sent" : ""), style: `left:${c.x * 100}%;top:${c.y * 100}%`, title: c.body }, String(i + 1))));
  drawPins();
  main.frame.addEventListener("load", () => main.mode(studioState.commenting));
  const other = studioState.compare && d.versions.find((v) => String(v.id) === studioState.compare);
  const compareSel = select([["", "Compare with…"], ...d.versions.filter((v) => v.id !== m.id).map((v) => [String(v.id), "Version " + v.version])], studioState.compare);
  compareSel.addEventListener("change", () => { studioState.compare = compareSel.value; render(); });
  return h("div", {},
    h("div", { class: "row spread" },
      h("h1", {}, m.name.split("/").pop() + " · v" + m.version),
      h("span", { class: "row" }, pill(m.status), h("a", { href: "#/tasks/" + m.task_id, class: "small" }, "Task #" + m.task_id))),
    h("div", { class: "muted small", style: "margin:-8px 0 12px" }, (d.task ? d.task.project + " · " + d.task.title + " · " : "") + m.name + " · " + ago(m.created_at)),
    h("div", { class: "row studio-bar", style: "flex-wrap:wrap;gap:8px;margin-bottom:10px" },
      d.versions.map((v) => h("a", { class: "button small" + (v.id === m.id ? " on" : ""), href: "#/mockups/" + v.id }, "v" + v.version + (v.status === "approved" ? " ✓" : ""))),
      compareSel,
      h("button", { class: "small" + (studioState.commenting ? " primary" : ""), title: "Click a place on the mockup to pin a comment there", onclick: () => { studioState.commenting = !studioState.commenting; main.mode(studioState.commenting); render(); } },
        studioState.commenting ? "Commenting: click the mockup" : "Add comments")),
    h("div", { class: "studio" + (other ? " split" : "") },
      other ? h("div", {}, h("div", { class: "small muted" }, "Version " + m.version + " (this one)"), main.box) : main.box,
      other ? h("div", {}, h("div", { class: "small muted" }, "Version " + other.version), mockupFrame(other.id).box) : ""),
    pinForm,
    h("h2", {}, "Comments"),
    d.comments.length ? h("ol", { class: "comments" }, d.comments.map((c) => h("li", {},
      h("span", {}, c.target ? h("span", { class: "muted small" }, c.target + ": ") : "", c.body),
      c.sent ? h("span", { class: "muted small" }, " (sent)") :
        h("button", { class: "small", onclick: act(() => api("DELETE", "/api/mockups/comments/" + c.id), "Removed") }, "Remove"))))
      : empty("No comments yet. Press Add comments, then click on the mockup."),
    h("div", { class: "card" },
      overall,
      h("div", { class: "row spread", style: "margin-top:8px" },
        h("button", { onclick: act(async () => {
          const r = await api("POST", `/api/mockups/${id}/changes`, { note: overall.value });
          overall.value = "";
          return r;
        }, () => "Sent back to the task; a new version will appear here") }, "Ask for changes" + (open.length ? " (" + open.length + ")" : "")),
        m.status === "approved" ? h("span", { class: "pill done" }, "Approved") :
          h("button", { class: "primary", onclick: act(() => api("POST", `/api/mockups/${id}/approve`, { note: overall.value }),
            (r) => r.told.length ? "Approved: the build step can start" : "Approved") }, "Approve this version"))));
}

// One-click test asks, each saying what you should see. Turned off under
// Settings once you are done testing.
let tryOpen = null;
function tryForge(examples) {
  const card = h("div", { class: "card try" });
  const draw = () => {
    const ex = examples.find((e) => e.key === tryOpen);
    card.replaceChildren(
      h("div", { class: "row spread" }, h("h3", {}, "Try Forge"),
        h("a", { href: "#/settings", class: "small" }, "Turn off in Settings")),
      h("div", { class: "row", style: "flex-wrap:wrap;gap:6px;margin-top:6px" },
        examples.map((e) => h("button", { class: "small" + (e.key === tryOpen ? " primary" : ""), onclick: () => { tryOpen = tryOpen === e.key ? null : e.key; draw(); } }, e.name)),
        h("button", { class: "small", onclick: act(() => api("POST", "/api/notify/test", {}), (r) => r.tray ? "Sent: a Windows notification should pop up within 5 seconds" : "Sent: it shows here in the window") }, "Test notification")),
      !ex ? "" : h("div", { class: "try-detail" },
        h("div", { class: "small muted" }, "Asks:"),
        h("div", {}, ex.ask),
        h("div", { class: "small muted", style: "margin-top:6px" }, "What to expect:"),
        h("div", { class: "small" }, ex.expect),
        h("button", { class: "primary", style: "margin-top:8px", onclick: act(async () => {
          const r = await api("POST", "/api/try/" + ex.key, {});
          tryOpen = null;
          location.hash = "#/tasks/" + r.task.id;
        }, "Started") }, "Run this")));
  };
  draw();
  return card;
}

// Why the model wants an action, what it does and where, and what happens
// next: the body of an approval card. Older approvals have no details and
// show only why Forge asks.
function approvalExplained(d, reason) {
  if (!d) return reason ? h("div", { class: "muted" }, reason) : "";
  const row = (label, ...body) => [h("dt", {}, label), h("dd", {}, ...body)];
  return h("div", { class: "explain" },
    d.command && h("pre", { class: "cmd" }, d.command),
    h("dl", {},
      row("Why", d.why
        ? [d.why, d.why_by && h("span", { class: "muted small" }, " said " + d.why_by)]
        : h("span", { class: "muted" }, "It did not say why. Refuse with a note if you want it to explain first.")),
      d.what && row("What it does", d.what,
        h("div", { class: "tags" },
          (d.tags || []).map((t) => h("span", { class: "tag fx-" + t.kind }, t.label)),
          d.folder && h("span", { class: "tag" }, "In " + d.folder))),
      d.then && row("Then", d.then)),
    d.opinion && h("div", { class: "opinion small" }, d.opinion),
    reason && h("div", { class: "muted small", style: "margin-top:6px" }, "Asking because " + reason + "."));
}

// Deleting, changing the PC or something Forge can't read gets a red edge.
function approvalRisky(d) {
  return !!d && (d.tags || []).some((t) => ["deletes", "system", "unknown"].includes(t.kind));
}

function approvalCard(a) {
  const d = a.details;
  return h("div", { class: "card attention" + (approvalRisky(d) ? " risky" : "") },
    h("div", { class: "row spread" },
      h("h3", {}, "Task #" + a.task_id + " wants to " + (d && d.headline ? d.headline : a.action)),
      h("span", { class: "muted small" }, ago(a.created_at))),
    approvalExplained(d, a.reason),
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/approvals/" + a.id, { allow: true }), "Allowed") }, "Allow"),
      h("button", { class: "danger", onclick: act(() => api("POST", "/api/approvals/" + a.id, { allow: false }), "Refused") }, "Refuse"),
      alwaysButton(a.id, d),
      h("a", { href: "#/tasks/" + a.task_id, class: "small" }, "Open task")));
}

// "Always allow dir": offered for commands Forge can read that stay in the
// task folder and don't delete or change the PC; otherwise it says why not.
function alwaysButton(id, d) {
  const kinds = (d && d.always) || [];
  if (!kinds.length) return d && d.always_why_not ? h("span", { class: "muted small" }, d.always_why_not) : "";
  return h("button", {
    title: "Allow this now, and from now on run " + kinds.join(", ") + " without asking, as long as it stays in the task folder. Remove it any time under Settings, Commands that don't ask.",
    onclick: act(() => api("POST", "/api/approvals/" + id, { allow: true, always: true }),
      (r) => (r.also_allowed || []).length ? "Allowed, and " + r.also_allowed.length + " more like it" : "Allowed, and always from now on"),
  }, "Always allow ", h("code", {}, kinds.join(", ")));
}

// ---------- Tasks ----------

let taskFilter = "";
let tasksView = (() => { try { return localStorage.getItem("forge-tasks-view") || "list"; } catch (e) { return "list"; } })();
let tasksClosed = new Set();
async function tasks() {
  const expanded = tasksView === "expanded";
  const q = [taskFilter && "status=" + taskFilter, currentProject && "project=" + encodeURIComponent(currentProject), expanded && "expand=true"].filter(Boolean).join("&");
  const list = await api("GET", "/api/tasks" + (q ? "?" + q : ""));
  list.sort((a, b) => b.id - a.id);
  const filters = [["", "All"], ["running", "Running"], ["queued", "Queued"], ["waiting", "Waiting for you"], ["done", "Done"], ["failed", "Failed"], ["handed-back", "Handed back"]];
  const setView = (v) => { tasksView = v; try { localStorage.setItem("forge-tasks-view", v); } catch (e) { /* kept for this window only */ } render(); };
  const shown = list.slice(0, expanded ? 40 : 300);
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", {}, currentProject ? "Tasks in " + currentProject : "Tasks"),
      h("div", { class: "row" },
        h("div", { class: "seg", role: "group", "aria-label": "View" },
          h("button", { class: expanded ? "" : "on", onclick: () => setView("list") }, "List"),
          h("button", { class: expanded ? "on" : "", title: "Each task as a conversation you can reply to", onclick: () => setView("expanded") }, "Expanded")),
        h("button", { class: "primary", onclick: () => (location.hash = "#/") }, "New task"))),
    h("div", { class: "row spread" },
      h("div", { class: "tabs" }, filters.map(([v, t]) =>
        h("button", { class: taskFilter === v ? "on" : "", onclick: () => { taskFilter = v; render(); } }, t))),
      expanded && list.length ? h("div", { class: "row", style: "margin-bottom:14px" },
        h("button", { class: "small", onclick: () => { tasksClosed.clear(); render(); } }, "Expand all"),
        h("button", { class: "small", onclick: () => { shown.forEach((t) => tasksClosed.add(t.id)); render(); } }, "Collapse all")) : null),
    !list.length ? empty("No tasks here yet.")
    : expanded ? h("div", { class: "task-list" }, shown.map(taskCard),
        list.length > shown.length && h("p", { class: "muted small" }, "Showing the newest " + shown.length + ". Switch to List to see all " + list.length + "."))
    : h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "#"), h("th", {}, "Task"), h("th", {}, "Status"), h("th", {}, "Project"), h("th", {}, "Role"), h("th", {}, "Updated")),
      shown.map((t) => h("tr", { class: "clickable", onclick: () => (location.hash = "#/tasks/" + t.id) },
        h("td", {}, t.id), h("td", {}, t.title), h("td", {}, pill(t.status)),
        h("td", {}, projectTag(t.project)), h("td", {}, t.role || ""), h("td", { class: "muted" }, ago(t.updated_at))))))
  );
}

// One task in the Expanded list: its header, and its conversation.
function taskCard(t) {
  const conv = t.conversation || [];
  const runs = conv.filter((m) => m.run);
  const last = runs[runs.length - 1];
  const cost = runs.reduce((sum, m) => sum + ((m.run.cost && m.run.cost.cost) || 0), 0);
  const open = !tasksClosed.has(t.id);
  const body = open ? chatView(t, conv, true) : null;
  return h("div", { class: "task-card" },
    h("div", { class: "task-head", onclick: () => { open ? tasksClosed.add(t.id) : tasksClosed.delete(t.id); render(); } },
      h("span", { class: "muted" }, "#" + t.id),
      h("span", { class: "task-title" }, t.title),
      pill(t.status === "waiting" ? "waiting" : t.status)),
    h("div", { class: "task-meta" },
      projectTag(t.project), t.role && h("span", {}, "role " + t.role),
      last && h("span", {}, h("b", {}, last.run.model), last.run.backend ? " on " + last.run.backend : ""),
      cost > 0 && h("span", {}, h("b", {}, money(cost, status.currency || ""))),
      h("span", {}, ago(t.updated_at)),
      h("a", { href: "#/tasks/" + t.id, onclick: (e) => e.stopPropagation() }, "Open")),
    body);
}

// A task as a chat: your asks and messages on the right, Forge's answers,
// questions and errors on the left, run stats behind "Details", and a
// reply box at the end that carries the same task on.
// Answers you opened with "Show full answer", by task and message, so the
// redraw every few seconds does not fold them away again.
const shownInFull = new Set();
// What a running task is writing, as its reply bubble: the text after its
// last tool call, rendered, with the tools it used so far as a small line.
// Thinking is not shown, only that it is thinking.
function liveReply(live) {
  const text = String(live || "");
  const tools = [...text.matchAll(/^\[tool\] (.+)$/gm)].map((m) => m[1].trim()).filter(Boolean);
  let now = text.split(/^\[tool\] .*$/m).pop();
  const thinking = /<think>(?![\s\S]*<\/think>)/.test(now);
  now = now.replace(/<think>[\s\S]*?(<\/think>|$)/g, "").trim();
  const used = [];
  for (const n of tools) if (used[used.length - 1] !== n) used.push(n);
  return h("div", {},
    used.length > 0 && h("div", { class: "live-tools muted small" }, "Used: " + used.slice(-8).join(", ") + (used.length > 8 ? " and " + (used.length - 8) + " more" : "")),
    now ? h("div", { class: "live-text" }, markdown(now))
      : h("div", { class: "muted" }, thinking ? "Thinking…" : tools.length ? "Working with " + tools[tools.length - 1] + "…" : "On it…"));
}

// A planning step answers in JSON so Forge can read the plan. In the
// conversation it reads as a plan: what it said first, its questions with
// their answers to pick, the requirements and the steps. The JSON stays
// behind "Show the JSON".
function planFromText(text) {
  const a = text.indexOf("{"), b = text.lastIndexOf("}");
  if (a < 0 || b <= a) return null;
  try {
    const plan = JSON.parse(text.slice(a, b + 1));
    if (!plan || typeof plan !== "object" || !(Array.isArray(plan.tasks) || Array.isArray(plan.questions))) return null;
    const before = text.slice(0, a).replace(/```(json)?\s*$/i, "").trim();
    const after = text.slice(b + 1).replace(/^\s*```/, "").trim();
    return { plan, before, after, json: text.slice(a, b + 1) };
  } catch (e) { return null; }
}
function planView(p, epicId) {
  const { plan } = p;
  const qs = plan.questions || [], reqs = plan.requirements || [], steps = plan.tasks || [], ms = plan.milestones || [];
  const raw = h("pre", { class: "mono small plan-json", hidden: true }, p.json);
  return h("div", { class: "plan-view" },
    p.before && markdown(p.before),
    qs.length > 0 && h("div", {},
      h("h4", {}, qs.length === 1 ? "1 question for you" : qs.length + " questions for you"),
      h("ol", { class: "plan-qs" }, qs.map((q) => h("li", {},
        h("b", {}, q.q || q.question || ""),
        q.why && h("div", { class: "muted small" }, "Why it matters: " + q.why),
        (q.options || []).length > 0 && h("ul", { class: "small" }, q.options.map((o) => h("li", {}, typeof o === "string" ? o : [o.answer, o.leads_to ? h("span", { class: "muted" }, " → " + o.leads_to) : ""]))),
        (q.assume || q.assumption) && h("div", { class: "small" }, h("span", { class: "muted" }, "If you don't answer: "), q.assume || q.assumption)))),
      epicId && h("a", { class: "button small primary", href: "#/epics/" + epicId }, "Answer on the epic's page")),
    reqs.length > 0 && h("div", {},
      h("h4", {}, "Requirements"),
      h("ul", { class: "small" }, reqs.map((r) => h("li", {}, h("b", {}, (r.id || "") + " "), r.text || "")))),
    steps.length > 0 && h("div", {},
      h("h4", {}, steps.length === 1 ? "1 step" : steps.length + " steps"),
      h("ol", { class: "small plan-steps" }, steps.map((st) => h("li", {},
        h("b", {}, st.title || ""),
        st.role && h("span", { class: "pill", style: "margin-left:6px" }, st.role),
        st.milestone && ms[st.milestone - 1] ? h("span", { class: "muted" }, " · " + ms[st.milestone - 1]) : "",
        (st.covers || []).length > 0 && h("span", { class: "muted" }, " · covers " + st.covers.join(", ")))))),
    p.after && markdown(p.after),
    h("button", { class: "link small", onclick: (e) => { raw.hidden = !raw.hidden; e.currentTarget.textContent = raw.hidden ? "Show the JSON" : "Hide the JSON"; } }, "Show the JSON"),
    raw);
}

function chatView(t, conv, clamp, live) {
  const cur = status.currency || "";
  // The question the task waits on: the last one, with no reply after it.
  const lastAsk = conv.map((m) => m.who).lastIndexOf("ask");
  const openAsk = t.status === "waiting" && lastAsk >= 0 && !conv.slice(lastAsk + 1).some((m) => m.who === "you") ? lastAsk : -1;
  const openCard = openAsk >= 0 && hasChoices(conv[openAsk].asked);
  const items = conv.map((m, i) => {
    if (m.who === "ask" && hasChoices(m.asked) && !clamp)
      return h("div", { class: "event msg ask" }, h("div", { class: "who" }, "Forge asks you" + (m.at ? " · " + ago(m.at) : "")), questionCard(t, m, i === openAsk));
    if (m.who === "forge") return h("div", { class: "msg-note muted small" }, m.body);
    if (m.who === "working") return h("div", { class: "msg model working" }, h("div", { class: "who" }, "Writing now" + (m.run ? " · " + m.run.model : "")), h("div", { class: "bubble" }, live !== undefined ? liveReply(live) : h("span", { class: "muted" }, "On it…")));
    const who = { you: "You", model: "Forge", ask: "Forge asks you", error: "What went wrong" }[m.who] || m.author || "Forge";
    const fullKey = t.id + ":" + i;
    const long = clamp && m.who === "model" && m.body.length > 420;
    const folded = long && !shownInFull.has(fullKey);
    const asPlan = m.who === "model" && ["plan", "replan"].includes(t.kind) ? planFromText(m.body) : null;
    const bubble = h("div", { class: "bubble" }, asPlan ? planView(asPlan, t.epic_id) : m.who === "model" ? markdown(m.body) : m.body);
    const el = h("div", { class: "event msg " + m.who + (folded ? " clamp" : "") },
      h("div", { class: "who" }, who + (m.at ? " · " + ago(m.at) : "")),
      m.run && m.run.read && m.run.read.length ? readStep(m.run.read) : null, bubble);
    const links = h("div", { class: "msg-links" });
    if (long) links.append(h("button", { class: "link", onclick: (e) => {
      const on = el.classList.toggle("clamp");
      if (on) shownInFull.delete(fullKey); else shownInFull.add(fullKey);
      e.currentTarget.textContent = on ? "Show full answer" : "Show less";
    } }, folded ? "Show full answer" : "Show less"));
    if (m.run) {
      const r = m.run;
      const stats = h("div", { class: "msg-stats", hidden: true },
        h("div", {}, h("b", {}, r.model), r.backend ? " on " + r.backend : "", r.total_ms ? " · took " + secs(r.total_ms) : "", r.tokens_per_second ? " · " + r.tokens_per_second.toFixed(0) + " tokens/s" : ""),
        r.cost ? costLine(r.cost, cur) : null,
        r.why && h("div", {}, h("b", {}, "Why this model: "), r.why),
        h("a", { href: "#/tasks/" + t.id, class: "small" }, "Run " + r.run_id + " in full"));
      links.append(h("button", { class: "link", onclick: (e) => { stats.hidden = !stats.hidden; e.currentTarget.textContent = stats.hidden ? "Details" : "Hide details"; } }, "Details"));
      el.append(links, stats);
    } else if (long) el.append(links);
    if (m.who === "you" && ["correction", "message", "answer"].includes(m.kind))
      el.append(h("button", { class: "link small", title: "Every task in this project, or in all projects, follows it from now on", onclick: (e) => ruleEditor(e.target, m.body, t.project) }, "Save as rule"));
    return el;
  });
  return h("div", { class: "chat" }, items, openCard && !clamp ? null : replyBox(t));
}

// True if a question came with answers to pick from, or several questions.
function hasChoices(a) {
  return !!a && (a.questions || []).length > 0 && (a.questions.length > 1 || a.questions.some((q) => (q.options || []).length > 0));
}

// What you picked on an open question, kept while the page redraws.
const questionPicks = {};

// A model's question with answers to pick from. While the task waits on it:
// click an answer per question (or write your own), add a note, send. Once
// answered: what it asked and what it offered, with your reply below it.
function questionCard(t, m, open) {
  const qs = m.asked.questions;
  const key = t.id + "|" + m.at;
  // A recommended answer starts picked; a question with none starts blank.
  const hasRec = (q) => q.recommended !== undefined && q.recommended !== null && !!(q.options || [])[q.recommended];
  const picks = questionPicks[key] || (questionPicks[key] = qs.map((q) => ({ pick: hasRec(q) ? q.recommended : (q.options || []).length ? null : -1, other: "" })));
  const reply = (useRecommended) => {
    const answers = qs.map((q, i) => {
      const p = picks[i];
      const pick = useRecommended && hasRec(q) ? q.recommended : p.pick;
      const a = pick === null ? "" : pick >= 0 ? q.options[pick].answer : p.other.trim();
      if (!a) throw new Error(qs.length > 1 ? `Answer question ${i + 1}, or pick one of its answers.` : "Pick an answer or write your own.");
      return a;
    });
    return qs.length === 1 ? answers[0] : qs.map((q, i) => `${i + 1}. ${q.question} -> ${answers[i]}`).join("\n");
  };
  const freeAnswer = (p, hidden) => h("input", { type: "text", class: "q-other", value: p.other, placeholder: "Your answer", hidden: hidden || null,
    oninput: (e) => { p.other = e.target.value; }, onkeydown: (e) => { if (e.key === "Enter") send(false)(e); } });
  const note = h("textarea", { "data-keep": "reply-" + t.id, rows: 2, spellcheck: "true", placeholder: "Anything else to tell it? (optional)" });
  const keep = h("input", { type: "checkbox" });
  const send = (useRecommended) => act(async () => {
    let body = reply(useRecommended);
    if (note.value.trim()) body += "\nNote: " + note.value.trim();
    const r = await api("POST", `/api/tasks/${t.id}/notes`, { kind: "answer", body, remember: keep.checked });
    note.value = "";
    delete questionPicks[key];
    return r;
  }, (r) => r.remembered && r.remembered.error ? "Sent, but not remembered: " + r.remembered.error : r.remembered && r.remembered.id ? "Sent and remembered" : "Sent; the task carries on");
  // Only when every question has a recommended answer.
  const recommended = qs.every(hasRec);
  const body = h("div", { class: "qcard" + (open ? " open" : "") },
    m.asked.intro && h("p", { class: "q-intro" }, m.asked.intro),
    qs.map((q, i) => {
      const opts = q.options || [];
      const p = picks[i];
      const option = (j, label, leads) => {
        const chosen = open && p.pick === j;
        const radio = open && h("input", { type: "radio", name: "q-" + t.id + "-" + i, checked: chosen || null, onchange: (e) => {
          p.pick = j;
          const box = e.target.closest(".q-opts");
          box.querySelectorAll(".q-opt").forEach((o) => o.classList.toggle("chosen", o.contains(e.target)));
          const typed = box.querySelector(".q-other");
          if (typed) { typed.hidden = j !== -1; if (j === -1) typed.focus(); }
        } });
        const other = j === -1 && open && freeAnswer(p, !chosen);
        return h(open ? "label" : "div", { class: "q-opt" + (chosen ? " chosen" : "") + (j === q.recommended ? " rec" : "") },
          radio || h("span", { class: "q-letter" }, String.fromCharCode(97 + j) + ")"),
          h("span", { class: "q-answer" }, label, j === q.recommended && h("span", { class: "q-rec", title: q.recommended_why || null }, "Recommended")),
          j === q.recommended && q.recommended_why && h("span", { class: "q-leads" }, h("b", {}, "Why recommended: "), q.recommended_why),
          leads && h("span", { class: "q-leads" }, h("b", {}, "Leads to: "), leads),
          other);
      };
      return h("div", { class: "q-item" },
        h("div", { class: "q-head" }, qs.length > 1 && h("span", { class: "q-num" }, String(i + 1)), h("span", { class: "q-text" }, q.question)),
        q.why && h("div", { class: "q-why" }, "Why it matters: " + q.why),
        h("div", { class: "q-opts" },
          opts.map((o, j) => option(j, o.answer, o.leads_to)),
          open && (opts.length ? option(-1, "Something else…", "") : freeAnswer(p, false))),
        open && opts.length > 0 && (hasRec(q)
          ? h("div", { class: "q-skip" }, "If you carry on without answering, it goes with \u201c" + q.options[q.recommended].answer + "\u201d.")
          : h("div", { class: "q-skip" }, "No recommended answer: this one is up to you. If you carry on without answering, it makes an assumption and says what it was.")));
    }),
    open && h("div", { class: "q-foot" },
      note,
      h("div", { class: "row", style: "margin-top:8px;gap:10px;flex-wrap:wrap" },
        h("button", { class: "primary", onclick: send(false) }, qs.length > 1 ? "Send answers" : "Send answer"),
        recommended && h("button", { title: "Sends the answer marked Recommended for every question", onclick: send(true) }, qs.length > 1 ? "Use the recommended answers" : "Use the recommended answer"),
        h("button", { class: "danger", title: "Answer no: the task stops here and nothing more runs", onclick: act(() => api("POST", `/api/tasks/${t.id}/drop`), "Cancelled; nothing more runs") }, "No, stop the task"),
        h("label", { class: "row small", style: "gap:6px;margin:0", title: "Saved to Forge's memory; models are told it, so they do not ask again" }, keep, "Remember my answers"))));
  note.addEventListener("keydown", (e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) send(false)(e); });
  return body;
}

const READ_BY = { direct: "Read directly", ocr: "OCR", "ocr+vision": "OCR, checked by the vision model", vision: "Vision model", tesseract: "Tesseract", whisper: "Whisper" };

// How the files in a run were read: kind, method, and how sure OCR was, so
// you know which numbers to check against the original.
function readStep(read) {
  const total = read.reduce((s, r) => s + (r.seconds || 0), 0);
  const unsure = read.filter((r) => (r.sure != null && r.sure < 0.8) || (r.problems || []).length).length;
  return h("details", { class: "read-step" },
    h("summary", {}, "Read " + read.length + " file" + (read.length === 1 ? "" : "s"),
      h("span", { class: "muted" }, " · " + (total >= 1 ? Math.round(total) + " s" : "under a second")),
      unsure ? h("span", { class: "read-check" }, " · " + unsure + " to check") : null),
    h("div", { class: "read-rows" }, read.map((r) => h("div", { class: "read-row" },
      h("code", { class: "read-file" }, r.file),
      h("div", { class: "read-how" },
        h("div", {}, h("b", {}, r.kind), r.pages ? " · " + r.pages + (r.pages === 1 ? " page" : " pages") : ""),
        h("div", { class: "muted" }, r.how),
        (r.problems || []).map((p) => h("div", { class: "bad-text" }, "Not read: " + p))),
      h("span", { class: "pill" + (r.sure != null && r.sure < 0.8 ? " waiting" : "") },
        (READ_BY[r.method] || r.method) + (r.sure != null ? " · " + Math.round(r.sure * 100) + "% sure" : ""))))));
}

function secs(ms) { const s = ms / 1000; return s >= 90 ? (s / 60).toFixed(1) + " min" : Math.round(s) + " s"; }

// The box under a task's conversation. What sending does depends on where
// the task is: an answer to its question, a note it reads at its next step,
// or a follow-up that runs it again with what it said before.
function replyBox(t) {
  const running = t.status === "running" || t.status === "checking";
  const asks = t.status === "waiting";
  const forYou = t.backend === "you";
  const box = h("textarea", { "data-keep": "reply-" + t.id, rows: 2, spellcheck: "true",
    placeholder: asks && forYou ? "Your decision, changes to the defaults, or a question. A model picks it up from here." : asks ? "Your answer" : running ? "A message for it; it reads this at its next step" : t.status === "queued" ? "A note for when it starts" : forYou ? "Notes on what you did" : t.status === "failed" ? "Reply to carry on, e.g. \"allow web access\" or \"try a smaller file\"" : "Follow up on this answer" });
  const keep = h("input", { type: "checkbox" });
  const send = act(async () => {
    if (!box.value.trim()) throw new Error("Write something first.");
    const follow = !asks && !running && t.status !== "queued" && !forYou;
    const r = await api("POST", `/api/tasks/${t.id}/notes`, { kind: asks ? "answer" : "message", body: box.value, run: follow, remember: asks && keep.checked });
    box.value = "";
    return r;
  }, (r) => r.remembered && r.remembered.error ? "Sent, but not remembered: " + r.remembered.error : r.remembered && r.remembered.id ? "Sent and remembered" : r.handed_to_model ? "Sent; a model takes it from here" : r.requeued ? "Sent; the task carries on" : "Sent");
  box.addEventListener("keydown", (e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) send(e); });
  return h("div", { class: "reply" },
    h("div", { class: "reply-row" }, box, h("button", { class: "primary", onclick: send }, asks ? "Answer" : "Send")),
    h("div", { class: "muted small" },
      asks && forYou ? "A model reads your reply, goes with what you said (defaults for anything you leave out) and finishes the step. Ctrl+Enter sends."
      : asks ? h("span", { class: "row", style: "gap:14px" },
        h("label", { class: "row small", style: "gap:6px;margin:0", title: "Saved to Forge's memory; models are told it, so they do not ask again" }, keep, "Remember my answer"),
        h("span", {}, "Or ", h("button", { class: "link", onclick: act(() => api("POST", `/api/tasks/${t.id}/queue`), "Carrying on") }, "carry on without answering"), "; it says what it assumed."))
      : running || t.status === "queued" || forYou ? ""
      : "Carries this task on, with everything it already knows. Ctrl+Enter sends."));
}

function planWaitWords(e) {
  const steps = e.steps === 1 ? "1 step" : e.steps + " steps";
  return e.questions ? (e.questions === 1 ? "1 question" : e.questions + " questions") + " to answer, then approve " + steps : "Approve " + steps;
}

// Resume now, tonight or tomorrow morning.
function resumeButtons(id) {
  return h("span", { class: "row", style: "gap:6px" },
    h("button", { class: "primary", onclick: act(() => api("POST", `/api/tasks/${id}/resume`, {}), "Carrying on") }, "Resume"),
    h("button", { title: "Carry on tonight, when you are not using the PC", onclick: act(() => api("POST", `/api/tasks/${id}/resume`, { at: "tonight" }), (r) => "Carries on " + localTime(r.not_before)) }, "Resume tonight"),
    h("button", { onclick: act(() => api("POST", `/api/tasks/${id}/resume`, { at: "tomorrow at 8am" }), (r) => "Carries on " + localTime(r.not_before)) }, "Resume tomorrow"));
}

// One plain line under the title: what it is doing and who it waits on.
function statusLine(t, d, running) {
  const words = d.closed ? "Closed. Reply below, or Reopen, to carry it on."
    : running ? "Working now. Pause keeps what it has done; Cancel stops for good."
    : t.status === "paused" ? "Paused by you. Nothing runs until you resume it; it carries on from where it stopped."
    : t.status === "queued" ? "Waiting for its turn to start."
    : t.status === "handed-back" ? "It will try again by itself. Pause or Close it if you don't want that."
    : t.status === "waiting" ? "Waiting for you: " + (d.waiting && d.waiting.why ? d.waiting.why : "see below") + "."
    : t.status === "done" && d.epic_review ? "Finished planning. The plan now waits for your OK on the epic's page."
    : t.status === "done" ? "Finished. Reply below to carry on, or Close it if you are done with it."
    : t.status === "failed" ? "Failed. Run it again, reply with what to change, or Close it."
    : t.status === "cancelled" ? "Cancelled. Run it again if you change your mind."
    : "";
  return words ? h("div", { class: "small status-line", style: "margin:-6px 0 12px" }, words) : "";
}

let openRun = null;
let runsOpen = false;
async function task(id, fresh) {
  if (fresh) openRun = null;
  const d = await api("GET", "/api/tasks/" + id);
  const t = d.task;
  const runs = (d.runs || []).slice().sort((a, b) => b.id - a.id);
  const latest = runs[0];
  const running = t.status === "running" || t.status === "checking";
  // The reply box under the conversation; "Mark done" sends what is in it.
  const message = { get value() { const b = document.querySelector('[data-keep="reply-' + id + '"]'); return b ? b.value : ""; } };
  const actions = h("div", { class: "row" },
    !running && t.status !== "queued" && t.status !== "paused" && t.backend !== "you" && (d.waiting && d.waiting.kind === "question"
      ? h("button", { title: "The model goes with its recommended answers (or makes a sensible assumption), says what it went with, and carries on", onclick: act(() => api("POST", `/api/tasks/${id}/queue`), "Carrying on") }, "Carry on without answering")
      : h("button", { class: "primary", onclick: act(() => api("POST", `/api/tasks/${id}/queue`), "Queued") }, t.status === "done" ? "Run again" : "Run")),
    (running || ["queued", "handed-back", "waiting", "ready"].includes(t.status)) && t.backend !== "you" &&
      h("button", { title: "Stop for now and keep what it has done. Resume carries on from there.", onclick: act(() => api("POST", `/api/tasks/${id}/pause`), "Paused") }, "Pause"),
    t.status === "paused" && resumeButtons(id),
    running && h("button", { class: "danger", title: "Stop for good. Run it again later if you change your mind.", onclick: act(() => api("POST", `/api/tasks/${id}/stop`), "Cancelled") }, "Cancel"),
    !running && !d.closed && ["done", "failed", "waiting", "handed-back"].includes(t.status) &&
      h("button", { title: "This conversation is finished: it leaves the Inbox and stops waiting for you. Reply or Reopen to carry on.", onclick: act(() => api("POST", `/api/tasks/${id}/close`), "Closed") }, "Close"),
    d.closed && h("button", { title: "Carry this conversation on", onclick: act(() => api("POST", `/api/tasks/${id}/reopen`), "Reopened: reply below to carry on") }, "Reopen"),
    !running && ["waiting", "failed", "handed-back", "ready", "queued", "draft", "paused"].includes(t.status) &&
      h("button", { class: "danger", title: "Stop here: nothing more runs, and anything it was asking you is dropped. Run it again later if you change your mind.", onclick: act(() => api("POST", `/api/tasks/${id}/drop`), "Cancelled") }, "Cancel task"),
    !running && t.backend !== "you" && ["waiting", "failed", "handed-back", "ready", "queued"].includes(t.status) &&
      (status.cloud_backends || []).filter((b) => b !== t.backend).map((b) =>
        h("button", { title: "Within the cloud spend caps", onclick: act(() => api("POST", `/api/tasks/${id}/escalate`, { to: b }), (r) => "Queued for " + r.model + " on " + r.backend) }, "Send to " + b)),
    ["queued", "handed-back"].includes(t.status) && (t.bump
      ? h("span", { class: "pill" }, "Starts next")
      : h("button", { title: "Start this ahead of everything else queued", onclick: act(() => api("POST", `/api/tasks/${id}/bump`, { on: true }), "It starts next") }, "Do this next")),
    t.epic_id && h("a", { href: "#/epics/" + t.epic_id, class: "small" }, "Epic #" + t.epic_id),
    t.status === "done" && !t.epic_id && !t.parent_id && !(t.batch || "").startsWith("bench-") &&
      h("button", { title: "Put this ask on the bench: it runs again every night with the others, judged by the review model, so you can tell whether Forge is getting better at work like this", onclick: act(() => api("POST", `/api/tasks/${id}/bench`), "Added to the bench (Models › Bench)") }, "Add to bench"),
    t.backend === "you" && t.status !== "done" && h("button", { title: "Go ahead with the defaults written in this step", onclick: act(() => api("POST", `/api/tasks/${id}/done`, { result: "Go ahead with the defaults written in this step." }), "Going with the defaults") }, "Go with the defaults"),
    t.backend === "you" && t.status !== "done" && h("button", { title: "You did it yourself; what is in the reply box is kept as what you did", onclick: act(() => api("POST", `/api/tasks/${id}/done`, { result: message.value }), "Marked done") }, "Mark done"));
  return h("div", {},
    h("div", { class: "row spread" },
      h("h1", {}, "#" + t.id + " " + t.title),
      pill(t.status, d.closed)),
    statusLine(t, d, running),
    h("div", { class: "muted small", style: "margin:-8px 0 14px" },
      [t.project, d.skill && d.skill !== "general" && d.skill + " work", t.role && "role " + t.role, d.docs && d.docs.packs && d.docs.packs.length && "docs: " + d.docs.packs.map((p) => p.slug).join(", "), t.model && "model " + t.model, t.backend && "on " + t.backend, t.batch && "playbook " + t.batch, "Python: " + describeSandbox(t.sandbox, !!t.epic_id)]
        .filter(Boolean).join(" · ")),
    actions,
    // Where it works, its Python and its model, as small chips that open a
    // list; changes apply from its next run.
    !running && h("div", { class: "chip-row", role: "group", "aria-label": "Task settings" },
      moveSelect(t),
      pythonPicker(id, t.sandbox, await pythonOptions(!!t.epic_id), !!t.epic_id),
      t.backend !== "you" && modelPicker(id, t.model, await modelOptions("Model: best for the task")),
      t.backend !== "you" && t.minds !== 2 && !["plan", "replan", "verify"].includes(t.kind) && !(d.children || []).length && !t.parent_id &&
        h("button", { class: "small chip-toggle" + (t.minds === 1 ? " on" : ""), title: "Two models that answer differently each answer, then a merge keeps the best of both. Applies from its next run.",
          onclick: act(() => api("POST", `/api/tasks/${id}/minds`, { on: t.minds !== 1 }), t.minds === 1 ? "One model from now on" : "Two minds from its next run") },
          t.minds === 1 ? "Two minds: on" : "Two minds: off"),
      taskTotals(d.costs)),
    isLive(id) && status.running.find((r) => String(r.task_id) === String(id)).paused && h("div", { class: "banner aside", style: "margin-top:14px" },
      "Paused: Forge is stepping aside because " + status.running.find((r) => String(r.task_id) === String(id)).paused + "."),
    // A question is answered in the conversation below.
    d.proposal ? h("div", { class: "card attention", style: "margin-top:14px" }, proposalCard(t, d.proposal, { roles: await roleOptions(), models: await modelOptions() }))
      : d.waiting && d.waiting.kind !== "question" && waitingBanner(d.waiting, t),
    d.waiting && d.waiting.kind === "question" && h("div", { class: "banner attention row spread", style: "margin-top:14px" },
      h("span", {}, h("strong", {}, "It asked you a question. "), "Answer it at the end of the conversation."),
      h("button", { class: "small", onclick: () => document.querySelector('[data-keep="reply-' + id + '"]').focus() }, "Answer")),
    d.web_offer && allowWebBanner(t),
    d.epic_review && h("div", { class: "banner attention row spread", style: "margin-top:14px" },
      h("span", {}, h("strong", {}, "The plan waits for you. "), planWaitWords(d.epic_review) + ", on the epic's page. Nothing runs until you approve it."),
      h("a", { class: "button small primary", href: "#/epics/" + d.epic_review.epic }, d.epic_review.questions ? "Answer and approve" : "Review and approve")),
    t.not_before && new Date(t.not_before) > new Date() && ["queued", "handed-back"].includes(t.status) && h("div", { class: "banner row spread", style: "margin-top:14px" },
      h("span", {}, "Starts " + localTime(t.not_before) + ", as asked."),
      h("button", { class: "small primary", onclick: act(() => api("POST", `/api/tasks/${id}/later`, {}), "Starting as soon as there is room") }, "Start now")),
    waitingReason(t) && h("div", { class: "banner", style: "margin-top:14px" },
      h("strong", {}, "Waiting to start: "), waitingReason(t), " ",
      h("a", { href: "#/system" }, "See this PC")),
    d.parent && h("div", { class: "muted small", style: "margin-top:10px" }, "Part of ", h("a", { href: "#/tasks/" + d.parent.id }, "#" + d.parent.id + " " + d.parent.title), ", which finishes up once all its parts are done."),
    (d.minds || []).length ? mindsCard(t, d.minds) : (d.children || []).length ? childSteps(d.children) : "",
    t.minds === 2 && d.parent && h("div", { class: "muted small", style: "margin-top:10px" }, "One of two answers for ", h("a", { href: "#/tasks/" + d.parent.id }, "#" + d.parent.id), "; it may read but not change anything."),
    !running && d.may_split && !d.proposal && !["done", "cancelled"].includes(t.status) && splitBox(t),
    !running && latest && assumptionsCard(t, latest),
    !running && d.feedback && d.feedback.ask_claude && askClaudeCard(t, d.feedback.ask_claude),
    !running && await scoreSection(t, runs),
    (() => {
      // The conversation, with what it is doing now and its checklist
      // beside it (under it on a narrow window).
      const panel = workingNow(t, d);
      // What it is writing now is its reply in the conversation, not a
      // box of its own; the page follows it as it grows.
      const main = h("div", { class: "task-main" },
        h("h2", {}, "Conversation"),
        h("div", { class: "card chat-card" }, chatView(t, d.conversation || [], false, d.live === null ? undefined : d.live)));
      return panel ? h("div", { class: "task-grid" }, main, h("div", { class: "task-side" }, panel)) : main;
    })(),
    t.workspace && codeLink(t, running),
    t.branch && !running && changesSection(t),
    !t.branch && t.workspace && await snapshotSection(t, running),
    await taskMockups(t.id),
    runs.length ? h("details", { class: "runs", open: runsOpen || null, ontoggle: (e) => { runsOpen = e.currentTarget.open; } },
      h("summary", {}, h("h2", { style: "display:inline" }, "Runs"), h("span", { class: "muted small" }, " " + runs.length + " · each run's steps, costs and checks")),
      runs.map((r) => runCard(r, r === latest, (d.costs || []).find((c) => c.run_id === r.id), (d.why_model || {})[r.id])))
      : null
  );
}

// A folder without git is changed in place; Forge kept copies, so the
// task's changes can be undone.
async function snapshotSection(t, running) {
  let r;
  try { r = await api("GET", `/api/tasks/${t.id}/snapshot`); } catch (e) { if (e instanceof NeedToken) throw e; return null; }
  if (!r.exists || !r.changes.length) return null;
  const label = { changed: "changed", added: "added", removed: "removed" };
  return h("div", {}, h("h2", {}, "Changes in your folder"),
    h("div", { class: "card" },
      h("p", { class: "muted small", style: "margin-top:0" }, "This folder has no git, so the task changed it in place. Forge kept a copy of each file first. ",
        h("code", {}, r.folder)),
      h("div", { class: "table-wrap" }, h("table", { class: "small" },
        r.changes.slice(0, 200).map((c) => h("tr", {}, h("td", {}, h("span", { class: "pill " + (c.kind === "removed" ? "failed" : c.kind === "added" ? "done" : "") }, label[c.kind] || c.kind)), h("td", {}, h("code", {}, c.path)))))),
      r.changes.length > 200 && h("p", { class: "muted small" }, "…and " + (r.changes.length - 200) + " more."),
      r.partial && h("p", { class: "muted small" }, "The folder was too big to copy whole before the task's commands, so files a command changed may not all come back."),
      !running && h("div", { class: "row", style: "margin-top:8px" },
        h("button", { class: "danger", onclick: act(async () => {
          if (!confirm(`Undo all ${r.changes.length} change(s) in ${r.folder}? Changed and removed files come back as they were; files the task added are deleted.`)) throw new Error("Kept.");
          return api("POST", `/api/tasks/${t.id}/snapshot/undo`, {});
        }, (x) => "Undone: " + x.undone.restored + " put back, " + x.undone.removed + " removed") }, "Undo these changes"))));
}

// A model's proposal to split this task into parts, or to make it an
// epic, waiting for you. Split it as proposed (or after editing the parts:
// title, which parts each waits for, role and model), make it an epic, or
// keep going as one step. `opts` holds the role and model choices.
const proposalEdits = {};
function proposalCard(t, p, opts) {
  const parts = p.parts || [];
  const editing = proposalEdits[t.id];
  const decide = (choice, body) => act(async () => {
    const r = await api("POST", `/api/tasks/${t.id}/split-decision`, { choice, ...(body ? body() : {}) });
    delete proposalEdits[t.id];
    return r;
  }, (r) => r.epic ? "Epic #" + r.epic + " is being planned; approve its plan on Epics" : r.children ? "Split into " + r.children.length + " parts" : "Carrying on as one step");
  const waitsFor = (part, i) => part.after == null ? (i ? "after " + i : "starts first") : part.after.length ? "after " + part.after.join(" and ") : "starts straight away";
  const sideBySide = parts.some((x) => x.after != null);
  let rows;
  if (editing) {
    rows = h("div", { class: "split-edit" },
      h("div", { class: "split-row head muted small" }, h("span", {}, "#"), h("span", {}, "Part"), h("span", {}, "Waits for"), h("span", {}, "Role"), h("span", {}, "Model"), h("span", {})),
      editing.map((part, i) => h("div", { class: "split-row" },
        h("span", { class: "outline-num" }, String(i + 1)),
        h("input", { type: "text", value: part.title, "aria-label": "Part " + (i + 1), oninput: (e) => { part.title = e.target.value; } }),
        h("input", { type: "text", value: part.after == null ? (i ? String(i) : "") : part.after.join(", "), placeholder: i ? String(i) : "none", "aria-label": "Parts it waits for",
          title: "Numbers of the parts it waits for, like 1, 2. Empty: starts straight away.",
          oninput: (e) => { const v = e.target.value.trim(); part.after = v ? v.split(/[ ,]+/).map(Number).filter((n) => n > 0) : []; } }),
        select(opts.roles.map(([v, l]) => [v, v ? v : "Same as now"]), part.role || "", { "aria-label": "Role", onchange: (e) => { part.role = e.target.value || null; } }),
        select(opts.models.map(([v, l]) => [v, v ? l : "Forge picks"]), part.model || "", { "aria-label": "Model", onchange: (e) => { part.model = e.target.value || null; } }),
        h("button", { class: "small", title: "Remove this part", "aria-label": "Remove part " + (i + 1), onclick: () => { editing.splice(i, 1); render(); } }, "×"))),
      editing.length < 6 && h("button", { class: "small", style: "justify-self:start", onclick: () => { editing.push({ title: "", after: null }); render(); } }, "Add a part"));
  } else if (parts.length) {
    rows = h("div", { class: "split-parts" }, parts.map((part, i) => h("div", { class: "split-part" },
      h("span", { class: "outline-num" }, String(i + 1)),
      h("span", { class: "grow" }, part.title, part.spec && h("div", { class: "muted small" }, part.spec)),
      h("span", { class: "muted small" }, [waitsFor(part, i), part.role && "role " + part.role, part.model].filter(Boolean).join(" · ")))));
  }
  return h("div", { class: "proposal" },
    h("div", { class: "proposal-head" }, p.kind === "epic" ? "This looks like a project. Make it an epic?" : "This looks bigger than one go. Split it into " + parts.length + " parts?"),
    p.reason && h("div", { class: "muted small" }, "Why: " + p.reason.trim().replace(/[.!]?$/, ".") + (sideBySide && !editing ? " Parts that do not wait for each other run side by side." : "")),
    p.kind === "epic" && h("div", { class: "small" }, "Goal: " + p.goal + ". The planner writes a plan with requirements and steps, which you approve before anything runs; this task ends."),
    rows,
    h("div", { class: "row wrap", style: "margin-top:10px" },
      p.kind !== "epic" && h("button", { class: "primary", onclick: decide("split", editing ? () => ({ parts: editing.filter((x) => x.title.trim()) }) : null) }, editing ? "Split into these parts" : "Split it"),
      p.kind !== "epic" && !editing && h("button", { onclick: () => { proposalEdits[t.id] = parts.map((x) => ({ ...x })); render(); } }, "Edit parts"),
      editing && h("button", { onclick: () => { delete proposalEdits[t.id]; render(); } }, "Cancel"),
      h("button", { class: p.kind === "epic" ? "primary" : "", onclick: decide("epic") }, "Make it an epic"),
      h("button", { onclick: decide("one") }, "Keep going as one")),
    h("div", { class: "muted small", style: "margin-top:6px" }, "Settings › Tasks sets whether models ask first, split on their own, or never split."));
}

// The checklist a model keeps for its task, with what it is doing now while
// it runs: its current step, steps so far, and how full its context is.
function workingNow(t, d) {
  const items = Array.isArray(d.checklist) ? d.checklist : [];
  const proof = d.feedback && d.feedback.proof && Array.isArray(d.feedback.proof.lines) && d.feedback.proof.lines.length ? d.feedback.proof : null;
  const proofLines = proof ? proof.lines : [];
  const now = d.now;
  if (!now && !items.length) return null;
  const done = items.filter((i) => i.state === "done").length;
  const mark = { done: "✓", doing: "●", todo: "○" };
  return h("aside", { class: "card working-now", "aria-label": now ? "Working now" : "Its checklist" },
    now && h("div", {},
      h("div", { class: "wn-label" }, "Working now"),
      h("div", { class: "wn-step" }, now.step || "Thinking…"),
      h("div", { class: "muted small" }, [now.steps ? now.steps + (now.steps === 1 ? " step" : " steps") : "", now.started_at && "started " + ago(now.started_at)].filter(Boolean).join(" · ")),
      contextGauge(now.context)),
    items.length > 0 && h("div", { style: now ? "margin-top:12px" : "" },
      h("div", { class: "wn-label" }, "Its checklist", h("span", { class: "muted" }, " · " + done + " of " + items.length + " done")),
      h("div", { class: "wn-bar", style: "margin:6px 0 8px" }, h("div", { style: `width:${Math.max(2, Math.round((100 * done) / items.length))}%` })),
      items.map((i) => checklistLine(i, mark, proofLines)),
      proof && h("div", { class: "muted small", style: "margin-top:6px" },
        "Proof before done: " + proof.lines.filter((l) => l.state === "done" && l.backed).length + " of " + proof.lines.length + " shown with evidence from its tools.")));
}

// One checklist line, with its evidence, and "not checked" when the last
// finished run did not back it with what its tools did.
function checklistLine(i, mark, proofLines) {
  const p = proofLines.find((l) => l.text === i.text);
  const unchecked = p && !(p.state === "done" && p.backed);
  return h("div", {},
    h("div", { class: "wn-item " + (i.state || "todo") + (unchecked ? " unchecked" : "") },
      h("span", { class: "wn-mark", "aria-hidden": "true" }, unchecked ? "?" : mark[i.state] || "○"),
      h("span", { class: "grow" }, i.text, unchecked && h("span", { class: "pill warning", style: "margin-left:6px" }, "not checked"))),
    i.evidence && h("div", { class: "wn-ev" }, "Evidence: " + i.evidence));
}

// Ask Claude for help: one question, the whole task, or keep it local.
function askClaudeCard(t, a) {
  const cur = a.currency || "";
  const head = { before: "This kind of work is hard for your local models", "low-score": "The answer scored low", stuck: "It keeps being handed back" }[a.trigger] || "Ask Claude for help?";
  const send = (choice, done) => act(() => api("POST", `/api/tasks/${t.id}/ask-claude`, { choice }), (r) => r.message || done);
  return h("div", { class: "card attention ask-claude", style: "margin-top:14px" },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "Ask " + shortModel(a.model) + " for help?"), h("span", { class: "pill warning" }, head)),
    h("p", { class: "small", style: "margin:6px 0 0" }, a.why),
    h("div", { class: "costs" },
      h("div", { class: "opt" }, h("strong", {}, "Ask one question"), "It reads the task and the last try and gives advice; your local model carries on. About " + money(a.ask_cost, cur) + "."),
      h("div", { class: "opt" }, h("strong", {}, "Hand it to " + shortModel(a.model)), "It does the rest. About " + money(a.hand_cost, cur) + "."),
      h("div", { class: "opt" }, h("strong", {}, "Keep it local"), "Free. The next try is told what went wrong last time.")),
    h("div", { class: "muted small" }, "Cloud spend this month: " + money(a.month_spent, cur) + " of " + money(a.month_cap, cur) + ". Costs are estimates; the caps always apply."),
    h("div", { class: "row", style: "margin-top:10px" },
      h("button", { class: "primary", onclick: send("ask", "Asked") }, "Ask one question"),
      h("button", { onclick: send("hand", "Handed over") }, "Hand to " + shortModel(a.model)),
      h("button", { onclick: send("keep", "Kept local") }, "Keep local"),
      h("button", { class: "small", title: "From now on, new " + a.skill + " tasks go straight to the cloud model, within the caps. Undo under Settings › Feedback loop.", onclick: send("always", "Sent; " + a.skill + " work goes to Claude from now on") }, "Always for " + a.skill + " work")));
}

// Follow-up tasks your tasks noticed and suggested: start one or drop it.
function suggestedCards(list) {
  return list.map((t) => h("div", { class: "card" },
    h("div", { class: "row spread" }, h("h3", {}, !currentProject && projectTag(t.project), "#" + t.id + " " + t.title), h("span", { class: "pill" }, "suggested")),
    h("div", { class: "muted small" }, t.why),
    t.spec && t.spec !== t.title && h("div", { class: "small", style: "margin-top:4px" }, t.spec.length > 300 ? t.spec.slice(0, 300) + "…" : t.spec),
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary", onclick: act(() => api("POST", `/api/tasks/${t.id}/queue`), "Started") }, "Start"),
      h("button", { onclick: act(() => api("POST", `/api/tasks/${t.id}/drop`), "Dropped") }, "Drop"),
      h("a", { href: "#/tasks/" + t.id, class: "small" }, "Open"))));
}

// A waiting task on Home, answered right there: its question with answers
// to pick, a reply box, or its split proposal.
function homeWaiting(t, opts) {
  const head = h("div", { class: "row spread" },
    h("h3", {}, !currentProject && projectTag(t.project), h("a", { href: "#/tasks/" + t.id }, "#" + t.id + " " + t.title)),
    pill(t.proposal ? "split" : t.status));
  if (t.proposal) return h("div", { class: "card attention" }, head, proposalCard(t, t.proposal, opts));
  if (t.waiting && t.waiting.kind === "question") {
    if (hasChoices(t.asked)) return h("div", { class: "card attention" }, head, questionCard(t, { asked: t.asked, at: "home" }, true));
    const box = h("input", { type: "text", "data-keep": "home-answer-" + t.id, placeholder: "Your answer", "aria-label": "Your answer to #" + t.id });
    const send = act(async () => {
      if (!box.value.trim()) throw new Error("Write your answer first.");
      const r = await api("POST", `/api/tasks/${t.id}/notes`, { kind: "answer", body: box.value });
      box.value = "";
      return r;
    }, "Sent; the task carries on");
    box.addEventListener("keydown", (e) => { if (e.key === "Enter") send(e); });
    return h("div", { class: "card attention" }, head,
      h("div", { style: "margin:4px 0 8px" }, t.waiting.why.replace(/^It asked you: /, "")),
      h("div", { class: "row" }, h("div", { class: "grow" }, box), h("button", { class: "primary", onclick: send }, "Answer"),
        h("button", { title: "It goes with a sensible assumption and says what it assumed", onclick: act(() => api("POST", `/api/tasks/${t.id}/queue`), "Carrying on") }, "Carry on without")));
  }
  return h("div", { class: "card attention clickable", onclick: () => (location.hash = "#/tasks/" + t.id) }, head,
    h("div", { class: "muted small" }, t.waiting ? t.waiting.why : t.backend === "you" ? "Assigned to you" : "Waiting for you"));
}

// The steps a task was split into, in the order they run.
function childSteps(kids) {
  const done = kids.filter((k) => k.status === "done").length;
  return h("div", {}, h("h2", {}, "Split into steps"),
    h("div", { class: "card" },
      h("div", { class: "muted small" }, done + " of " + kids.length + " done. They run in this task's folder, each after the parts it waits for; then this task runs again to put their work together."),
      kids.map((k, i) => {
        const waits = (k.wait_for || []).map((w) => kids.findIndex((x) => x.id === w) + 1).filter((n) => n > 0);
        const how = [waits.length ? "after " + waits.join(" and ") : i ? "starts straight away" : "", k.role && "role " + k.role, k.model].filter(Boolean).join(" · ");
        return h("div", { class: "act-item clickable row spread", onclick: () => (location.hash = "#/tasks/" + k.id) },
          h("span", {}, h("span", { class: "outline-num" }, String(i + 1)), "#" + k.id + " " + k.title, how && h("span", { class: "muted small" }, "  " + how)), pill(k.status));
      })));
}

// Two minds: the two answers side by side; the merge is this task's own
// answer in the conversation below.
function mindsCard(t, minds) {
  const done = minds.filter((m) => m.status === "done").length;
  return h("div", {}, h("h2", {}, "Two minds"),
    h("div", { class: "card" },
      h("div", { class: "muted small" }, done < minds.length
        ? done + " of " + minds.length + " answers ready. This task then runs again to merge them: it checks both, keeps what is right and says where each part came from."
        : "Both answers are in. The merged answer is this task's own answer below, with a \"Where it came from\" list."),
      h("div", { class: "minds" }, minds.map((m, i) => h("div", { class: "mind" },
        h("div", { class: "row spread" },
          h("a", { href: "#/tasks/" + m.id }, h("strong", {}, "Mind " + (i + 1) + ": " + (m.model || "picking a model"))),
          h("span", { class: "row" }, m.score !== null && m.score !== undefined && h("span", { class: "small" }, m.score.toFixed(1) + " / 10"), pill(m.status))),
        m.answer ? h("pre", { class: "mind-answer" }, m.answer) : h("div", { class: "muted small" }, m.status === "done" ? "No answer recorded." : "Not answered yet."))))));
}

// Split a step that is too big into smaller ones yourself: one per line.
// A line can be "Title: what to do".
function splitBox(t) {
  const box = h("textarea", { "data-keep": "split-" + t.id, rows: 4, placeholder: "One step per line, in order. For example:\nAdd the form: fields for name and email\nSave it\nAdd tests" });
  return h("details", { class: "card", style: "margin-top:14px" },
    h("summary", {}, "Split into steps"),
    h("p", { class: "muted small" }, "For a step too big to finish in one go. Each line becomes a step; they run in order in this task's folder, then this task runs again to finish up. 2 to 6 steps. To run some side by side, or give a part its own role or model, split it and edit the parts from a model's proposal, or use the API."),
    box,
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary", onclick: act(async () => {
        const steps = box.value.split("\n").map((l) => l.trim()).filter(Boolean).map((l) => {
          const m = l.match(/^(?:[-*•]|\d+[.)])?\s*([^:]{2,80}):\s+(.+)$/);
          return m ? { title: m[1].trim(), spec: m[2].trim() } : { title: l.replace(/^(?:[-*•]|\d+[.)])\s*/, ""), spec: "" };
        });
        const r = await api("POST", `/api/tasks/${t.id}/split`, { steps });
        box.value = "";
        return r;
      }, (r) => "Split into " + (r.children || []).length + " steps") }, "Split")));
}

// Why a task is waiting for you and what to do, with Allow and Refuse
// right here when it needs your OK.
function waitingBanner(w, t) {
  if (w.kind === "question") {
    // The question, big, with the answer box right under it.
    const box = h("textarea", { "data-keep": "task-answer-" + t.id, placeholder: "Your answer" });
    const keep = h("input", { type: "checkbox" });
    return h("div", { class: "banner attention question", style: "margin-top:14px" },
      h("div", { class: "small muted" }, "The model asked you:"),
      h("div", { class: "asked" }, w.why.replace(/^It asked you: /, "")),
      box,
      h("div", { class: "row", style: "margin-top:8px" },
        h("button", { class: "primary", onclick: act(async () => {
          if (!box.value.trim()) throw new Error("Write your answer first.");
          const r = await api("POST", `/api/tasks/${t.id}/notes`, { kind: "answer", body: box.value, remember: keep.checked });
          box.value = "";
          return r;
        }, (r) => r.remembered && r.remembered.error ? "Sent, but not remembered: " + r.remembered.error : r.remembered ? "Sent and remembered" : "Sent; the task carries on") }, "Send answer"),
        h("label", { class: "row small", style: "gap:6px;margin:0", title: "Saved to Forge's memory; models are told it, so they do not ask again" }, keep, "Remember my answer"),
        h("span", { class: "muted small" }, "Or press Carry on without answering, and it will assume and say what it assumed.")));
  }
  const d = w.details;
  return h("div", { class: "banner attention" + (approvalRisky(d) ? " risky" : ""), style: "margin-top:14px" },
    h("div", {}, h("strong", {}, "Waiting for you: "), d && d.headline ? "it wants to " + d.headline + "." : w.why),
    d ? approvalExplained(d, "") : h("div", { class: "small", style: "margin-top:4px" }, h("strong", {}, "What to do: "), w.todo),
    w.approval && h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/approvals/" + w.approval, { allow: true }), "Allowed") }, "Allow"),
      h("button", { class: "danger", onclick: act(() => api("POST", "/api/approvals/" + w.approval, { allow: false }), "Refused") }, "Refuse"),
      alwaysButton(w.approval, d)));
}

// The assumptions a model listed at the top of its answer, under a line
// "Assumptions:", one per "- " line.
function assumptionsIn(text) {
  const lines = (text || "").split("\n");
  const start = lines.findIndex((l) => /^\W*assumptions?\W*:?\W*$/i.test(l.trim()));
  if (start < 0) return [];
  const out = [];
  for (const l of lines.slice(start + 1)) {
    const m = l.match(/^\s*(?:[-*•]|\d+[.)])\s+(.*)$/);
    if (m) out.push(m[1].replace(/\*\*/g, "").trim());
    else if (l.trim() === "" && out.length === 0) continue;
    else break;
  }
  return out;
}

// Each assumption with a Correct button: your correction re-runs the task,
// and can be remembered so models are told it next time.
function assumptionsCard(t, run) {
  const list = assumptionsIn(run.output);
  if (!list.length) return null;
  return h("div", { class: "card assumptions", style: "margin-top:14px" },
    h("h3", {}, "Assumptions"),
    h("p", { class: "muted small" }, "What the model assumed. Correct any that are wrong and the task runs again with your correction."),
    list.map((a, i) => {
      const row = h("div", { class: "assumption" });
      const show = () => row.replaceChildren(
        h("div", { class: "row spread" }, h("span", {}, a),
          h("button", { class: "small", onclick: () => edit() }, "Correct")));
      const edit = () => {
        const box = h("input", { "data-keep": `assume-${t.id}-${i}`, placeholder: "What is actually true" });
        const keep = h("input", { type: "checkbox", checked: "checked" });
        row.replaceChildren(
          h("div", { class: "muted small" }, a),
          box,
          h("div", { class: "row", style: "margin-top:6px" },
            h("button", { class: "primary small", onclick: act(async () => {
              if (!box.value.trim()) throw new Error("Write the correction first.");
              await api("POST", `/api/tasks/${t.id}/notes`, { kind: "correction", body: `The assumption "${a}" is wrong: ${box.value.trim()}`, remember: keep.checked });
              if (t.status !== "waiting") await api("POST", `/api/tasks/${t.id}/queue`, {});
              return null;
            }, "Running again with your correction") }, "Correct and run again"),
            h("label", { class: "row small", style: "gap:6px;margin:0" }, keep, "Remember this for future tasks"),
            h("button", { class: "small", onclick: () => show() }, "Cancel")));
        box.focus();
      };
      show();
      return row;
    }));
}

// A run's result for the task, not just whether the run went through:
// a run that stopped to ask you is "waiting for you", never "succeeded".
function runPill(r) {
  const label = { waiting: "waiting for you", "handed-back": "handed back" }[r.outcome] || r.outcome;
  if (!r.outcome || r.status !== "succeeded") return pill(r.status);
  return h("span", { class: "pill " + r.outcome }, label);
}

function runCard(r, isLatest, cost, why) {
  const open = openRun === r.id || (openRun === null && isLatest);
  const body = h("div", {});
  const cur = status.currency || "";
  const card = h("div", { class: "card" },
    h("div", { class: "row spread" },
      h("div", { class: "row" },
        h("strong", {}, "Run " + r.id), runPill(r),
        h("span", { class: "muted small" }, r.model + (r.backend ? " on " + r.backend : "") + " · " + ago(r.started_at))),
      h("div", { class: "row" },
        h("button", { title: "Good result", onclick: act(() => api("POST", `/api/runs/${r.id}/rate`, { up: true }), "Thanks, noted") }, "👍"),
        h("button", { title: "Bad result", onclick: act(() => api("POST", `/api/runs/${r.id}/rate`, { up: false }), "Noted") }, "👎"),
        h("button", { onclick: () => { openRun = open ? -1 : r.id; render(); } }, open ? "Hide" : "Show"))),
    why && h("div", { class: "muted small", style: "margin-top:4px" }, h("strong", {}, "Why this model: "), why),
    cost && costLine(cost, cur),
    body);
  if (open) loadWalkthrough(r, body);
  return card;
}

// ---------- Reviewing a task's changes ----------

// Split a unified diff into one piece per file, keyed by its path.
function splitDiff(diff) {
  const files = {};
  let current = null;
  for (const line of diff.split("\n")) {
    const m = line.match(/^diff --git a\/(.*) b\/(.*)$/);
    if (m) { current = m[2]; files[current] = []; continue; }
    if (current !== null) files[current].push(line);
  }
  return files;
}

// A file's diff. With a task, click a line to comment on it; the comments
// go back to the task together as one correction.
function diffLines(lines, file, taskId) {
  let oldN = 0, newN = 0;
  const pre = h("pre", { class: "diff" + (taskId ? " commentable" : "") });
  for (const l of lines) {
    if (/^(index |new file|deleted file|similarity|rename |--- |\+\+\+ )/.test(l)) continue;
    const m = l.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)/);
    let where = null;
    if (m) { oldN = +m[1]; newN = +m[2]; }
    else if (l.startsWith("+")) where = "line " + newN++;
    else if (l.startsWith("-")) where = "old line " + oldN++;
    else if (l.startsWith("\\")) where = null;
    else { where = "line " + newN++; oldN++; }
    const row = h("div", { class: l.startsWith("@@") ? "hunk" : l.startsWith("+") ? "add" : l.startsWith("-") ? "del" : "" }, l || " ");
    pre.append(row);
    if (taskId && where) {
      row.title = "Comment on " + where;
      row.addEventListener("click", () => lineComment(row, taskId, file, where, l));
    }
    for (const c of (lineComments[taskId] || []).filter((c) => c.file === file && c.where === where)) row.after(commentNote(taskId, c));
  }
  return pre;
}

// Comments waiting to be sent, by task.
const lineComments = {};
function commentNote(taskId, c) {
  return h("div", { class: "line-comment" }, h("span", {}, "💬 " + c.text),
    h("button", { class: "small", onclick: (e) => {
      lineComments[taskId] = lineComments[taskId].filter((x) => x !== c);
      e.target.closest(".line-comment").remove();
      drawCommentBar(taskId);
    } }, "Remove"));
}
function lineComment(row, taskId, file, where, code) {
  if (row.nextSibling && row.nextSibling.classList && row.nextSibling.classList.contains("line-edit")) return;
  const box = h("input", { placeholder: "What should change here?" });
  const save = () => {
    const text = box.value.trim();
    if (!text) return ed.remove();
    const c = { file, where, code: code.slice(0, 160), text };
    (lineComments[taskId] = lineComments[taskId] || []).push(c);
    ed.replaceWith(commentNote(taskId, c));
    drawCommentBar(taskId);
  };
  const ed = h("div", { class: "line-edit" }, box,
    h("button", { class: "small primary", onclick: save }, "Add"),
    h("button", { class: "small", onclick: () => ed.remove() }, "Cancel"));
  box.addEventListener("keydown", (e) => { if (e.key === "Enter") save(); if (e.key === "Escape") ed.remove(); });
  row.after(ed);
  box.focus();
}
// The "send comments" bar above the files.
function drawCommentBar(taskId) {
  const bar = document.getElementById("comment-bar-" + taskId);
  if (!bar) return;
  const list = lineComments[taskId] || [];
  bar.replaceChildren(...(list.length ? [h("div", { class: "banner row spread" },
    h("span", {}, list.length + " comment" + (list.length === 1 ? "" : "s") + " on the changes, not sent yet."),
    h("button", { class: "primary small", onclick: act(async () => {
      const body = "Comments on your changes; fix each one:\n" +
        list.map((c) => `- ${c.file}, ${c.where} (\`${c.code.replace(/`/g, "'")}\`): ${c.text}`).join("\n");
      const r = await api("POST", `/api/tasks/${taskId}/notes`, { kind: "correction", body });
      if (!r.requeued) await api("POST", `/api/tasks/${taskId}/queue`, {});
      lineComments[taskId] = [];
    }, "Sent; the task works on your comments") }, "Send to the task"))] : []));
}

function changesSection(t) {
  const box = h("div", {}, h("h2", {}, "Changes"), h("div", { class: "muted small" }, "Loading the changes…"));
  api("GET", `/api/tasks/${t.id}/changes`).then((r) => {
    box.replaceChildren(h("h2", {}, "Changes"));
    if (!r.available) {
      box.append(h("div", { class: "card muted small" }, r.why, r.folder ? " Folder: " + r.folder : ""));
      return;
    }
    const c = r.changes;
    if (c.merged && !c.files.length) {
      box.append(h("div", { class: "card muted small" }, `Everything from ${c.branch} is in ${c.base}.`));
      return;
    }
    const pieces = splitDiff(c.diff);
    const added = c.files.reduce((n, f) => n + f.added, 0);
    const removed = c.files.reduce((n, f) => n + f.removed, 0);
    box.append(h("div", { class: "card" },
      h("div", { class: "row spread" },
        h("div", {},
          h("strong", {}, `${c.files.length} file${c.files.length === 1 ? "" : "s"} changed `),
          h("span", { class: "add-n" }, "+" + added), " ", h("span", { class: "del-n" }, "−" + removed),
          h("div", { class: "muted small" },
            `On ${c.branch}` + (c.ahead ? `, ${c.ahead} commit${c.ahead === 1 ? "" : "s"} ahead of ${c.base}` : "") +
            (c.uncommitted ? `, ${c.uncommitted} not committed yet` : ""))),
        h("div", { class: "row" },
          h("label", { class: "small row", title: "Put the task's work on " + c.base + " as one commit, then delete its branch" },
            h("input", { type: "checkbox", checked: squashPref(), onchange: (e) => squashPref(e.target.checked) }), "Squash"),
          h("button", { class: "primary", title: `Merge into ${c.base}`, onclick: act(() => api("POST", `/api/tasks/${t.id}/changes/merge`, { squash: squashPref() }), (r) => r.message) }, "Merge into " + c.base),
          r.github && h("button", { title: "Push the branch to GitHub and open a pull request into " + c.base, onclick: act(async () => {
            const pr = await api("POST", `/api/tasks/${t.id}/changes/pr`);
            window.open(pr.url, "_blank", "noopener");
            return pr;
          }, (pr) => pr.how === "link" ? "Pushed. Finish the pull request on GitHub" + (pr.note ? " (" + pr.note + ")" : "") : "Pull request opened") }, "Open a pull request"),
          h("button", { class: "danger", title: "Delete the task's branch and folder", onclick: act(async () => {
            if (!confirm(`Throw away everything on ${c.branch}? This cannot be undone.`)) throw new Error("Kept.");
            return api("POST", `/api/tasks/${t.id}/changes/discard`);
          }, "Thrown away") }, "Throw away"))),
      c.truncated && h("div", { class: "banner", style: "margin-top:10px" }, "The diff is very long, so only the start is shown."),
      h("div", { class: "muted small", style: "margin-top:8px" }, "Click a line to comment on it. Your comments go back to the task together."),
      h("div", { id: "comment-bar-" + t.id }),
      h("div", { class: "files" }, c.files.map((f) => {
        const d = h("details", { class: "file" },
          h("summary", {},
            h("span", { class: "pill " + f.status }, f.status),
            h("span", { class: "mono grow" }, f.path),
            h("span", { class: "add-n" }, "+" + f.added), h("span", { class: "del-n" }, "−" + f.removed)));
        if (openFiles.has(t.id + ":" + f.path)) d.open = true;
        d.addEventListener("toggle", () => {
          const key = t.id + ":" + f.path;
          if (d.open) {
            openFiles.add(key);
            if (d.children.length === 1) d.append(diffLines(pieces[f.path] || ["(no text to show)"], f.path, t.id));
          } else openFiles.delete(key);
        });
        if (d.open) d.append(diffLines(pieces[f.path] || ["(no text to show)"], f.path, t.id));
        return d;
      }))));
    drawCommentBar(t.id);
  }).catch((e) => box.replaceChildren(h("h2", {}, "Changes"), h("div", { class: "card bad small" }, e.message)));
  return box;
}

const openFiles = new Set();

// Whether Merge squashes the task's commits into one; remembered.
function squashPref(set) {
  try {
    if (set !== undefined) localStorage.setItem("forge-squash", set ? "1" : "0");
    return localStorage.getItem("forge-squash") === "1";
  } catch { return false; }
}

// ---------- Containers: Python in Docker ----------

let sandboxCache = null;
// The choices for a task's Python. A step of an epic defaults to the
// epic's container, shared by the steps that share its folder.
async function pythonOptions(inEpic) {
  const first = inEpic ? "Python: the epic's container" : "Python: shared";
  try {
    if (!sandboxCache) sandboxCache = await api("GET", "/api/sandbox");
  } catch (e) { if (e instanceof NeedToken) throw e; return [["", first]]; }
  const opts = [["", first]];
  if (inEpic) opts.push(["shared", "Python: shared"]);
  for (const p of sandboxCache.profiles) {
    if (p.name !== sandboxCache.default_profile) opts.push(["shared:" + p.name, "Python: shared " + p.name]);
  }
  for (const p of sandboxCache.profiles) opts.push(["own:" + p.name, "Python: own " + p.name + " container"]);
  opts.push(["off", "No Python"]);
  return opts;
}
function pythonChoice(v) {
  if (!v) return {};
  const [mode, profile] = v.split(":");
  return { python: mode, python_profile: profile || null };
}
// A task's Python choice, changed from its page.
// The model for a task's next run: one you choose, or Forge's pick.
function modelPicker(id, current, options) {
  if (current && !options.some((o) => o[0] === current)) options = [...options, [current, current]];
  const sel = select(options, current || "", { title: "Which model the next run uses. Automatic picks the best one for this kind of work." });
  sel.addEventListener("change", act(() => api("POST", `/api/tasks/${id}/model`, { model: sel.value || null }),
    () => (sel.value ? "The next run uses " + sel.value : "Forge picks the model for the next run")));
  return sel;
}

function pythonPicker(id, current, options, inEpic) {
  let value = current || "";
  if (!inEpic && (value === "shared" || value === "shared:" + (sandboxCache && sandboxCache.default_profile))) value = "";
  if (value === "epic") value = "";
  if (value === "own" && sandboxCache) value = "own:" + sandboxCache.default_profile;
  const sel = select(options, value, { title: "Where this task's Python runs, from its next run" });
  sel.addEventListener("change", act(() => {
    const c = pythonChoice(sel.value);
    return api("POST", `/api/tasks/${id}/sandbox`, { mode: c.python || "", profile: c.python_profile || null });
  }, "Saved for the next run"));
  return sel;
}
function describeSandbox(choice, inEpic) {
  if (choice === "off") return "no Python";
  const [mode, profile] = (choice || "").split(":");
  const m = mode || (inEpic ? "epic" : "shared");
  return ({ own: "own container", epic: "the epic's container", shared: "shared container" }[m] || m + " container") + (profile ? " (" + profile + ")" : "");
}

async function containers() {
  const r = await api("GET", "/api/sandbox");
  sandboxCache = r;
  const d = r.docker;
  const shared = r.containers.filter((c) => c.kind === "shared");
  const idle = h("input", { type: "number", min: "1", max: "1440", value: String(r.idle_minutes), style: "width:80px" });
  const onSwitch = h("input", { type: "checkbox", checked: r.enabled ? "checked" : null });
  onSwitch.addEventListener("change", act(() => api("POST", "/api/sandbox/enabled", { enabled: onSwitch.checked }),
    (x) => x.enabled ? "Python is on" : "Python is off for every task"));
  const name = h("input", { placeholder: "name, e.g. web-scraping", "data-keep": "sb-name" });
  const pkgs = h("input", { placeholder: "packages, e.g. requests, beautifulsoup4", "data-keep": "sb-pkgs" });
  const base = h("input", { placeholder: "python:3.12-slim", "data-keep": "sb-base" });
  const image = h("input", { placeholder: "or an existing image to use as it is", "data-keep": "sb-image" });
  return h("div", {},
    h("h1", {}, "Containers"),
    h("p", { class: "muted" }, "Models can run Python in Docker containers: no internet, only the task's own folder, and capped CPU, memory and time. ",
      "Ordinary tasks share one container that starts when needed and stops when idle. Epic tasks, and tasks you choose, get a container of their own that is removed when they finish."),
    h("div", { class: "card " + (d.running ? "" : "attention") },
      h("div", { class: "row spread" },
        h("div", {}, h("strong", {}, d.running ? "Docker " + d.version + " is running" : d.installed ? "Docker is not running" : "Docker is not installed"),
          d.problem && h("div", { class: "muted small" }, d.problem)),
        h("label", { class: "row small", style: "gap:6px;margin:0" }, onSwitch, "Let tasks run Python")),
      h("div", { class: "row small", style: "margin-top:10px" },
        h("span", { class: "muted" }, "Stop the shared container after"), idle, h("span", { class: "muted" }, "minutes unused"),
        h("button", { class: "small", onclick: act(() => api("POST", "/api/sandbox/enabled", { enabled: r.enabled, idle_minutes: Number(idle.value) }), "Saved") }, "Save"))),
    h("h2", {}, "Running now"),
    r.containers.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Container"), h("th", {}, "For"), h("th", {}, "State"), h("th", { class: "num" }, "CPU"), h("th", {}, "Memory"), h("th", {}, "")),
      r.containers.map((c) => h("tr", {},
        h("td", {}, c.name, h("div", { class: "muted small" }, c.profile)),
        h("td", {}, c.kind === "shared" ? "Every ordinary task" : h("a", { href: "#/tasks/" + c.task_id }, "Task #" + c.task_id)),
        h("td", {}, pill(c.running ? "running" : "stopped"), h("div", { class: "muted small" }, c.status + (c.idle_minutes !== null && c.idle_minutes !== undefined ? " · used " + c.idle_minutes + " min ago" : ""))),
        h("td", { class: "num" }, c.cpu_percent !== null && c.cpu_percent !== undefined ? c.cpu_percent.toFixed(1) + "%" : "–"),
        h("td", { class: "small" }, c.memory || "–"),
        h("td", {}, c.running && h("button", { class: "small", onclick: act(() => api("POST", "/api/sandbox/containers/" + encodeURIComponent(c.name) + "/stop", {}), "Stopped") }, c.kind === "shared" ? "Stop" : "Remove"))))))
      : empty(d.running ? "None. The shared container starts when a task first runs Python." : "None."),
    h("h2", {}, "Container profiles"),
    h("p", { class: "muted small" }, "What a container has installed. Pick one for a task on Home or on the task's page. Forge builds each image the first time it is used, or when you press Build."),
    h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Profile"), h("th", {}, "Packages"), h("th", {}, "Limits"), h("th", {}, "Image"), h("th", {}, "")),
      r.profiles.map((p) => h("tr", {},
        h("td", {}, h("strong", {}, p.name), p.name === r.default_profile && h("span", { class: "muted small" }, " (default)"), h("div", { class: "muted small" }, p.description)),
        h("td", { class: "small" }, p.custom_image ? "your image" : (p.packages.length ? p.packages.join(", ") : "standard library") , h("div", { class: "muted small" }, p.custom_image ? p.image : p.base)),
        h("td", { class: "small" }, p.cpus + " CPUs, " + gb(p.memory_mb) + " GB"),
        h("td", {}, pill(p.building ? "running" : p.built ? "done" : "queued"), h("span", { class: "muted small" }, p.building ? " building" : p.built ? " ready" : " not built yet")),
        h("td", {}, h("div", { class: "row" },
          d.running && !p.building && h("button", { class: "small", onclick: act(() => api("POST", "/api/sandbox/profiles/" + p.name + "/build", {}), "Building; this can take a few minutes") }, p.built ? "Rebuild" : "Build"),
          d.running && !shared.some((c) => c.profile === p.name && c.running) && h("button", { class: "small", onclick: act(() => api("POST", "/api/sandbox/shared", { profile: p.name }), "Started") }, "Start shared"),
          p.from_window && h("button", { class: "small danger", onclick: act(() => api("DELETE", "/api/sandbox/profiles/" + p.name), "Removed") }, "Remove"))))))),
    h("div", { class: "card" },
      h("h3", {}, "Add a profile"),
      h("div", { class: "grid2" }, field("Name", name), field("Packages", pkgs), field("Base image", base), field("Use an image as it is", image)),
      h("div", { class: "row", style: "margin-top:10px" },
        h("button", { class: "primary", onclick: act(async () => {
          const r2 = await api("POST", "/api/sandbox/profiles", {
            name: name.value, base: base.value || null, image: image.value || null,
            packages: pkgs.value.split(",").map((x) => x.trim()).filter(Boolean),
          });
          name.value = ""; pkgs.value = ""; base.value = ""; image.value = "";
          sandboxCache = null;
          return r2;
        }, (x) => "Added " + x.profile.name) }, "Add"),
        h("span", { class: "muted small" }, "Packages are installed from PyPI when the image is built; the container itself never has the internet."))));
}

// ---------- Costs ----------

// A month's cost for a project: "nothing yet" rather than 0.00000.
function monthCost(v, cur) {
  return v ? money(v, cur) + " this month" : "no cost this month";
}
function money(v, cur) {
  if (v === null || v === undefined) return "–";
  const digits = Math.abs(v) >= 1 ? 2 : Math.abs(v) >= 0.01 ? 3 : 5;
  return (cur ? cur + " " : "") + v.toFixed(digits);
}
function count(n) { return (n || 0).toLocaleString(); }
function shortModel(m) { return m.replace(/^claude-/, "").replace(/-(\d)-(\d)$/, " $1.$2").replace(/-(\d)$/, " $1"); }

// One line under a run: tokens, time, energy and cost, and the cloud price.
// One line of what a task has cost so far: time, tokens and money.
function taskTotals(costs) {
  if (!costs || !costs.length) return null;
  const cur = status.currency || "";
  const ms = 1000 * costs.reduce((a, c) => a + (c.model_seconds || 0), 0);
  const tokens = costs.reduce((a, c) => a + (c.prompt_tokens || 0) + (c.completion_tokens || 0), 0);
  const spent = costs.reduce((a, c) => a + (c.cost || 0), 0);
  const bits = [costs.length + (costs.length === 1 ? " run" : " runs"), ms >= 1000 ? secs(ms) + " of model time" : "", tokens ? compact(tokens) + " tokens" : "", spent ? money(spent, cur) : ""].filter(Boolean);
  return h("span", { class: "muted small chip-note" }, bits.join(" · "));
}

function costLine(c, cur) {
  const parts = [
    count(c.prompt_tokens) + " tokens in, " + count(c.completion_tokens) + " out",
    c.model_seconds ? (c.model_seconds >= 90 ? (c.model_seconds / 60).toFixed(1) + " min" : Math.round(c.model_seconds) + " s") : null,
    c.energy_wh !== null && c.energy_wh !== undefined ? c.energy_wh.toFixed(2) + " Wh at " + Math.round(c.avg_power_w) + " W" : null,
    c.cost !== null && c.cost !== undefined ? (c.cloud ? "cost " : "electricity ") + money(c.cost, cur) : (c.cloud ? null : "power not measured"),
  ].filter(Boolean);
  const would = Object.entries(c.would_cost || {}).map(([m, v]) => shortModel(m) + " " + money(v, cur));
  return h("div", { class: "muted small", style: "margin-top:6px" }, parts.join(" · "),
    would.length > 0 && !c.cloud ? h("div", {}, "On the cloud: " + would.join(", ")) : "");
}

let costDays = 30;
async function costSection() {
  const r = await api("GET", "/api/costs?days=" + costDays);
  const cur = r.settings.currency;
  const compare = r.settings.compare.filter((m) => !r.unpriced.includes(m));
  const row = (m, isTotal) => h("tr", { class: isTotal ? "total" : "" },
    h("td", {}, isTotal ? h("strong", {}, m.model) : m.model, !isTotal && h("div", { class: "muted small" }, (m.backend || "") + (m.cloud ? " · cloud" : ""))),
    h("td", { class: "num" }, m.runs),
    h("td", { class: "num" }, count(m.prompt_tokens)),
    h("td", { class: "num" }, count(m.completion_tokens)),
    h("td", { class: "num" }, m.tokens_per_second ? m.tokens_per_second.toFixed(1) : "–"),
    h("td", { class: "num" }, m.energy_wh ? m.energy_wh.toFixed(1) + " Wh" : "–"),
    h("td", { class: "num" }, money(m.cost, "") + (m.runs > m.measured && !m.cloud ? "*" : "")),
    h("td", { class: "num" }, m.cost_per_mtok !== null && m.cost_per_mtok !== undefined ? money(m.cost_per_mtok, "") : "–"),
    compare.map((c) => h("td", { class: "num" }, money(m.would_cost[c], ""))));
  const pick = select([["7", "7 days"], ["30", "30 days"], ["90", "90 days"], ["365", "A year"]], String(costDays), { onchange: (e) => { costDays = Number(e.target.value); render(); } });
  const best = Object.entries(r.saved).sort((a, b) => b[1] - a[1])[0];
  return h("div", {},
    h("div", { class: "row spread" }, h("h2", {}, "Cost and speed"), pick),
    h("p", { class: "muted small" },
      "Local runs cost the electricity the GPU drew (" + money(r.settings.electricity_per_kwh, cur) + " per kWh, set in Settings). ",
      "The last columns are what the same tokens would cost on cloud models at list prices. Costs are in " + cur + "."),
    r.total.runs === 0 ? empty("No finished runs in this time.") : h("div", {},
      best && best[1] > 0 && h("div", { class: "banner" }, "Running locally saved about " + money(best[1], cur) + " against " + shortModel(best[0]) + " in this time."),
      h("div", { class: "table-wrap" }, h("table", {},
        h("tr", {}, h("th", {}, "Model"), h("th", { class: "num" }, "Runs"), h("th", { class: "num" }, "Tokens in"), h("th", { class: "num" }, "Tokens out"),
          h("th", { class: "num" }, "Tokens/s"), h("th", { class: "num" }, "GPU energy"), h("th", { class: "num" }, "Cost"),
          h("th", { class: "num", title: "Cost per million tokens written" }, "Per M out"),
          compare.map((c) => h("th", { class: "num" }, "On " + shortModel(c)))),
        r.models.map((m) => row(m, false)),
        row(r.total, true))),
      costCharts(r, compare, cur),
      r.models.some((m) => !m.cloud && m.runs > m.measured) && h("p", { class: "muted small" }, "* Some runs had no power reading (another PC, or no NVIDIA driver), so they count as free."),
      r.unpriced.length > 0 && h("p", { class: "muted small" }, "No price known for " + r.unpriced.join(", ") + "; add one under [cloud] prices in forge.toml.")));
}

// Your Claude Code and Codex sessions on this PC, read from their logs,
// with what each would cost at API prices, next to Forge's local runs.
async function otherTools() {
  let r, local;
  try {
    [r, local] = await Promise.all([api("GET", "/api/sessions?days=" + costDays), api("GET", "/api/costs?days=" + costDays)]);
  } catch (e) { if (e instanceof NeedToken) throw e; return h("div", {}, h("h2", {}, "Claude Code and Codex"), empty(e.message)); }
  const cur = r.currency;
  const m = (usd) => usd ? money(usd * r.per_usd, cur) : cur + " 0.00";
  // A session whose models all lack a price shows that, not a zero.
  const cost = (s) => s.unpriced && !s.cost_usd ? h("span", { class: "muted", title: "Add the model's price under [cloud] prices in forge.toml" }, "price unknown") : m(s.cost_usd) + (s.unpriced ? "+" : "");
  const toolUnpriced = (tool) => r.sessions.some((s) => s.tool === tool && s.unpriced);
  const head = h("h2", {}, "Claude Code and Codex");
  if (r.off) return h("div", {}, head, empty("Turned off ([sessions] off in forge.toml)."));
  const looked = [...r.looked_in.claude_code, ...r.looked_in.codex];
  if (!r.sessions.length) return h("div", {}, head, empty(looked.length
    ? "No sessions in this time. Forge reads " + looked.join(", ") + "."
    : "No Claude Code or Codex logs found on this PC. If they run in WSL, add their folders under [sessions] claude_dirs and codex_dirs in forge.toml."));
  const t = r.totals;
  const tools = { "claude-code": "Claude Code", codex: "Codex" };
  const folder = (f) => (f || "").replace(/\\/g, "/").split("/").filter(Boolean).pop() || f || "";
  const days = r.daily || [];
  const running = (pick) => { let sum = 0; return days.map((d) => (sum += pick(d) || 0) * r.per_usd); };
  return h("div", {}, head,
    h("p", { class: "muted small" }, "Read from the logs Claude Code and Codex keep on this PC. The cost is what the same tokens would cost through the API at list prices; on a subscription you pay the subscription instead. Hand jobs that don't need them to Forge with ", h("code", {}, "claude mcp add forge -- forge mcp"), "."),
    h("div", { class: "grid tiles" },
      h("div", { class: "card tile" }, h("div", { class: "muted small" }, "Claude Code"), h("div", { class: "big" }, m(t.claude_code_usd)), toolUnpriced("claude-code") && h("div", { class: "muted small" }, "some prices unknown")),
      h("div", { class: "card tile" }, h("div", { class: "muted small" }, "Codex"), h("div", { class: "big" }, m(t.codex_usd)), toolUnpriced("codex") && h("div", { class: "muted small" }, "some prices unknown")),
      h("div", { class: "card tile" }, h("div", { class: "muted small" }, "Forge's local runs"), h("div", { class: "big" }, local.total.cost ? money(local.total.cost, cur) : cur + " 0.00"), h("div", { class: "muted small" }, local.total.runs + " runs")),
      h("div", { class: "card tile" }, h("div", { class: "muted small" }, "Sessions"), h("div", { class: "big" }, t.sessions), h("div", { class: "muted small" }, compact(t.tokens) + " tokens"))),
    days.length > 1 && h("div", { class: "card", style: "margin-top:12px" }, h("h3", {}, "Running total at API prices"),
      chart([{ label: "Claude Code", color: COLORS.a, values: running((d) => d.claude_code_usd) },
        { label: "Codex", color: COLORS.b, values: running((d) => d.codex_usd) }], 0, (v) => money(v, cur)),
      h("div", { class: "row spread muted small" }, h("span", {}, days[0].day), h("span", {}, days[days.length - 1].day))),
    h("div", { class: "table-wrap", style: "margin-top:12px" }, h("table", {},
      h("tr", {}, h("th", {}, "Ended"), h("th", {}, "Tool"), h("th", {}, "Folder"), h("th", {}, "First ask"), h("th", {}, "Models"), h("th", { class: "num" }, "Tokens"), h("th", { class: "num" }, "At API prices")),
      r.sessions.slice(0, 25).map((s) => h("tr", {},
        h("td", { class: "small" }, localTime(s.ended)),
        h("td", {}, tools[s.tool] || s.tool),
        h("td", { class: "small", title: s.folder }, folder(s.folder)),
        h("td", { class: "small" }, s.title || h("span", { class: "muted" }, "–")),
        h("td", { class: "small muted" }, s.models.map((u) => u.model).join(", ")),
        h("td", { class: "num" }, compact(s.models.reduce((a, u) => a + u.input + u.output + u.cache_write + u.cache_read, 0))),
        h("td", { class: "num" }, cost(s)))))),
    r.unpriced.length > 0 && h("p", { class: "muted small" }, "+ No price known for " + r.unpriced.join(", ") + "; add one under [cloud] prices in forge.toml to count it."));
}

// Charts for the cost section: what you paid against what the cloud would
// have charged, tokens written each day, and each model's speed.
function costCharts(r, compare, cur) {
  const days = r.daily || [];
  if (days.length < 2) return null;
  const running = (pick) => { let sum = 0; return days.map((d) => (sum += pick(d) || 0)); };
  const palette = [COLORS.b, COLORS.d, COLORS.c, "#7a6f66"];
  const span = h("div", { class: "row spread muted small" }, h("span", {}, days[0].day), h("span", {}, days[days.length - 1].day));
  const speeds = r.models.filter((m) => m.tokens_per_second);
  const fastest = Math.max(1, ...speeds.map((m) => m.tokens_per_second));
  return h("div", { class: "grid charts", style: "margin-top:12px" },
    h("div", { class: "card" }, h("h3", {}, "Running total"),
      h("div", { class: "muted small" }, "What you paid, against the same tokens on the cloud"),
      chart([{ label: "You paid", color: COLORS.a, values: running((d) => d.cost) },
        ...compare.map((c, i) => ({ label: shortModel(c), color: palette[i % palette.length], values: running((d) => d.would_cost[c]) }))],
        0, (v) => money(v, cur)), span),
    h("div", { class: "card" }, h("h3", {}, "Tokens written each day"),
      h("div", { class: "muted small" }, "Every model, local and cloud"),
      chart([{ label: "Tokens out", color: COLORS.a, values: days.map((d) => d.completion_tokens) },
        { label: "Tokens in", color: COLORS.b, values: days.map((d) => d.prompt_tokens) }], 0, (v) => compact(v)), span.cloneNode(true)),
    speeds.length > 0 && h("div", { class: "card" }, h("h3", {}, "Speed"),
      h("div", { class: "muted small" }, "Tokens written per second, averaged over each model's runs"),
      h("div", { class: "bars" }, speeds.map((m) => h("div", { class: "hbar" },
        h("span", { class: "small" }, m.model),
        h("div", { class: "track" }, h("div", { style: `width:${(100 * m.tokens_per_second) / fastest}%;background:${m.cloud ? COLORS.b : COLORS.a}` })),
        h("span", { class: "small num" }, m.tokens_per_second.toFixed(1)))))));
}
function compact(n) {
  if (n >= 1e6) return (n / 1e6).toFixed(1) + "M";
  if (n >= 1e3) return (n / 1e3).toFixed(n >= 1e4 ? 0 : 1) + "k";
  return String(Math.round(n));
}

async function costSettings() {
  let r;
  try { r = await api("GET", "/api/costs?days=1"); } catch (e) { if (e instanceof NeedToken) throw e; return empty(e.message); }
  const s = r.settings;
  const rate = h("input", { type: "number", step: "0.01", min: "0", value: String(s.electricity_per_kwh), "data-keep": "cost-rate" });
  const cur = h("input", { value: s.currency, maxlength: "5", "data-keep": "cost-cur" });
  const usd = h("input", { type: "number", step: "0.01", min: "0", value: String(s.per_usd), "data-keep": "cost-usd" });
  const compare = h("input", { value: s.compare.join(", "), "data-keep": "cost-compare" });
  return h("div", { class: "card" },
    s.guessed && h("div", { class: "banner", style: "margin-bottom:10px" },
      "These are typical figures for your time zone. Check your power bill's price per kWh and today's exchange rate, then save."),
    h("div", { class: "grid2" },
      field("Electricity per kWh", rate),
      field("Currency", cur),
      field("One US dollar is worth", usd),
      field("Compare with these cloud models", compare)),
    h("div", { class: "row", style: "margin-top:10px" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/costs/settings", {
        electricity_per_kwh: Number(rate.value), currency: cur.value, per_usd: Number(usd.value),
        compare: compare.value.split(",").map((m) => m.trim()).filter(Boolean),
      }), "Saved") }, "Save"),
      h("span", { class: "muted small" }, "Cloud prices are in US dollars and are turned into your currency with this rate.")));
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
  const scores = await api("GET", "/api/scores");
  scores.sort((a, b) => a.key.localeCompare(b.key) || b.score - a.score);
  return h("div", {},
    h("h1", {}, "Models"),
    await benchSection(),
    await scoutSection(),
    await varietySection(),
    await qualitySection(),
    installedSection(),
    await costSection(),
    await otherTools(),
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
      : empty("No finished runs yet. Scores appear as tasks finish."));
}

// ---------- Bench ----------
// A fixed set of tasks with their own checks, run every night (bench.rs):
// the one number that says whether Forge is getting better at your work.

function benchArrow(now, before) {
  const d = Math.round(100 * (now - before));
  return d > 0 ? " ↑" : d < 0 ? " ↓" : "";
}

function benchBars(trend) {
  const box = h("div", { class: "bench-bars", role: "img", "aria-label": "Pass rate of recent rounds" });
  trend.slice(-20).forEach((t) => {
    const pct = t.judged ? t.passed / t.judged : 0;
    box.appendChild(h("span", { title: new Date(t.at).toLocaleString() + ": " + t.passed + " of " + t.judged + " (" + t.label + ")", style: "height:" + Math.max(4, Math.round(pct * 100)) + "%" }));
  });
  return box;
}

let benchOpen = null;
async function benchSection() {
  const b = await api("GET", "/api/bench");
  const rounds = b.rounds || [];
  const last = rounds.find((r) => r.done && r.judged && !r.round.model);
  const running = rounds.find((r) => !r.done);
  const prev = last && rounds.filter((r) => r.done && r.judged && !r.round.model)[1];
  const active = b.tasks.filter((t) => t.task.active).length;
  const modelBox = h("input", { "data-keep": "bench-model", placeholder: "a model to try, or leave empty", style: "width:auto;min-width:220px" });
  const lean = h("input", { type: "checkbox", checked: b.lean.on });
  lean.addEventListener("change", act(() => api("POST", "/api/bench/lean", { on: lean.checked }), lean.checked ? "Lean tools on" : "Lean tools off: every step sees every tool"));
  const nightly = h("input", { type: "checkbox", checked: b.settings.nightly });
  nightly.addEventListener("change", act(() => api("POST", "/api/bench", { nightly: nightly.checked }), nightly.checked ? "The bench runs each night" : "Nightly bench off"));
  const roundRow = (r) => {
    const o = r.round;
    const key = o.batch;
    const open = benchOpen === key;
    return [h("tr", { class: "clickable", onclick: () => { benchOpen = open ? null : key; render(); } },
      h("td", {}, new Date(o.started_at).toLocaleString([], { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" })),
      h("td", {}, o.label + (o.model ? " · " + o.model : "")),
      h("td", { class: "num" }, r.done ? r.passed + " / " + r.judged : "running " + r.round.outcomes.filter((x) => x.settled).length + " / " + r.total),
      h("td", { class: "muted small" }, "Forge " + o.version)),
      open && h("tr", {}, h("td", { colspan: 4 }, h("div", { class: "table-wrap" }, h("table", { class: "small" },
        o.outcomes.map((x) => {
          const t = b.tasks.find((y) => y.task.key === x.key);
          return h("tr", {},
            h("td", {}, x.passed === true ? "✓" : x.passed === false ? "✗" : x.settled ? "–" : "…"),
            h("td", {}, h("a", { href: "#/tasks/" + x.task_id }, t ? t.task.title : x.key)),
            h("td", { class: "muted" }, x.model || ""),
            h("td", { class: "num" }, x.seconds ? Math.round(x.seconds) + " s" : ""),
            h("td", { class: "muted" }, x.detail));
        })))))];
  };
  return h("div", { class: "card bench" },
    h("div", { class: "row spread" },
      h("h2", { style: "margin:0" }, "Bench"),
      h("span", { class: "row small" },
        h("label", { class: "row", style: "gap:6px" }, nightly, "Run each night (" + b.hours + " h) while you are away"))),
    h("p", { class: "muted small" }, "Your fixed test set: " + active + " tasks, each with its own pass check, run the same way every night. Bench tasks never ask you, split or use the cloud, so a task that stops to ask counts as a fail. Add your own with Add to bench on a finished task."),
    h("div", { class: "bench-top" },
      h("div", {},
        last ? [h("div", { class: "bench-big" }, last.passed + " / " + last.judged + " passed"),
          h("div", { class: "muted small" }, (prev ? "Before that: " + prev.passed + " / " + prev.judged + " · " : "") + "last round " + ago(last.round.started_at))]
          : h("div", { class: "muted" }, running ? "The first round is running." : "No round yet. Run it now, or it runs tonight."),
        h("div", { class: "row", style: "margin-top:10px" },
          running
            ? h("button", { class: "danger small", onclick: act(() => api("POST", "/api/bench/stop", { batch: running.round.batch }), "Round stopped") }, "Stop this round")
            : [h("button", { class: "primary", onclick: act(() => api("POST", "/api/bench/run", { model: modelBox.value }), (r) => "Bench round started: " + r.round.outcomes.length + " tasks queued") }, "Run bench now"), modelBox])),
      benchBars(b.trend || [])),
    h("label", { class: "row small", style: "gap:6px;margin-bottom:8px", title: "Each step sees the tools that do the work plus the ones its words, role or profile call for; the rest stay one more_tools call away. Turn it off and run the bench to compare." }, lean, "Lean tools: show each step only the tools it needs"),
    rounds.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "When"), h("th", {}, "Why"), h("th", { class: "num" }, "Passed"), h("th", {}, "")),
      rounds.map(roundRow))) : "",
    h("details", {}, h("summary", {}, "Bench tasks (" + active + " of " + b.tasks.length + " on)"),
      h("div", { class: "table-wrap" }, h("table", { class: "small" },
        b.tasks.map((t) => {
          const on = h("input", { type: "checkbox", checked: t.task.active, "aria-label": "On the bench" });
          on.addEventListener("change", act(() => api("POST", "/api/bench/tasks/" + encodeURIComponent(t.task.key), { active: on.checked })));
          return h("tr", {},
            h("td", {}, on),
            h("td", {}, h("b", {}, t.task.title), h("div", { class: "muted" }, t.task.spec.length > 160 ? t.task.spec.slice(0, 160) + "…" : t.task.spec)),
            h("td", {}, t.task.skill),
            h("td", { class: "muted" }, t.checks.join("; ")),
            h("td", {}, !t.task.built_in && h("button", { class: "small", onclick: act(() => api("DELETE", "/api/bench/tasks/" + encodeURIComponent(t.task.key)), "Removed from the bench") }, "Remove")));
        })))));
}

// ---------- Model scout ----------
// Once a month: new models from Ollama's library that fill the gaps, tried
// on the bench overnight, kept only if you say so (see scout.rs).

const SCOUT_STATE = { waiting: "waiting for tonight", downloading: "downloading", "on the bench": "on the bench", tried: "tried", failed: "failed", kept: "kept", removed: "removed", skipped: "skipped" };
async function scoutSection() {
  const r = await api("GET", "/api/scout");
  const s = r.scout;
  const on = h("input", { type: "checkbox", checked: s.on });
  on.addEventListener("change", act(() => api("POST", "/api/scout", { on: on.checked }), on.checked ? "The model scout looks once a month" : "Model scout off"));
  const when = (t) => new Date(t).toLocaleDateString([], { day: "numeric", month: "short", year: "numeric" });
  const busy = s.trials.some((t) => ["waiting", "downloading", "on the bench"].includes(t.state));
  return h("div", { class: "card scout" },
    h("div", { class: "row spread" },
      h("h2", { style: "margin:0" }, "Model scout"),
      h("label", { class: "row small", style: "gap:6px" }, on, "Look every " + s.every_days + " days")),
    h("p", { class: "muted small" }, "Once a month the scout reads the newest models with tools in Ollama's library, picks up to " + s.try_at_most + " that fit your GPU (" + s.max_gb + " GB at most) and fill the gaps on the variety map, then downloads each and runs the bench on it at night. Nothing stays on the PC unless you press Keep."),
    h("div", { class: "muted small" },
      s.last_look ? "Last look " + when(s.last_look) + (r.next_look ? " · next " + when(r.next_look) : "") : "No look yet: the first one runs tonight while you are away."),
    s.last_note && h("p", { class: "small" }, s.last_note),
    r.waiting_for && h("div", { class: "banner", style: "margin:8px 0" }, r.waiting_for,
      r.download_gb > 0 && h("div", { class: "small" + (r.free_gb !== null && r.free_gb !== undefined && r.free_gb < r.download_gb + 10 ? " warn-text" : " muted"), style: "margin-top:4px" },
        "Download " + r.download_gb.toFixed(1) + " GB in all" + (r.free_gb !== null && r.free_gb !== undefined ? " · " + r.free_gb.toFixed(0) + " GB free where Ollama keeps models" + (r.free_gb < r.download_gb + 10 ? ": that is tight, Skip one or free some space" : "") : "") + ".")),
    s.trials.length ? h("div", { class: "table-wrap" }, h("table", { class: "small" },
      h("tr", {}, h("th", {}, "Model"), h("th", {}, "Why"), h("th", {}, "State"), h("th", {}, "Result"), h("th", {}, "")),
      s.trials.map((t, i) => h("tr", {},
        h("td", {}, h("b", {}, t.model), t.gb ? h("div", { class: "muted" }, t.gb + " GB") : ""),
        h("td", { class: "muted" }, t.why),
        h("td", {}, SCOUT_STATE[t.state] || t.state, t.state === "downloading" && t.progress !== undefined && t.progress !== null
          ? h("div", { class: "bar light", style: "margin-top:4px;min-width:80px" }, h("div", { style: "width:" + t.progress + "%" })) : ""),
        h("td", {}, r.verdicts[i] || ""),
        h("td", {}, t.state === "waiting" && h("span", { class: "row", style: "gap:6px" },
          h("button", { class: "small primary", onclick: act(() => api("POST", "/api/scout/try", { model: t.model }), "Downloading " + t.model + " now; the bench runs when it is in") }, "Try now"),
          h("button", { class: "small", onclick: act(() => api("POST", "/api/scout/skip", { model: t.model }), t.model + " skipped") }, "Skip")),
          (t.state === "tried" || t.state === "failed") && h("span", { class: "row", style: "gap:6px" },
          h("button", { class: "small primary", onclick: act(() => api("POST", "/api/scout/decide", { model: t.model, keep: true }), t.model + " kept") }, "Keep"),
          h("button", { class: "small danger", onclick: act(() => api("POST", "/api/scout/decide", { model: t.model, keep: false }), t.model + " removed from the PC") }, "Remove"))))))) : "",
    h("div", { class: "row", style: "margin-top:10px" },
      h("button", { disabled: busy, onclick: act(() => api("POST", "/api/scout/now"), (x) => x.scout.last_note || "Looked") }, "Look now")));
}

// ---------- Variety map ----------
// How differently the models answer (see variety.rs): close dots make the
// same mistakes, so asking both adds little.

let varietySkill = "all";
const MAKER_COLOURS = { Qwen: "#2f7de1", Google: "#d9a400", Mistral: "#e4572e", DeepSeek: "#7a5cd6", OpenAI: "#00a37a",
  Meta: "#1aa3b8", Microsoft: "#8a8f98", Anthropic: "#c46a3c", IBM: "#3f5fa8", Zhipu: "#a0527a", Other: "#9a8f86" };

function svgEl(tag, attrs, ...children) {
  const el = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [k, v] of Object.entries(attrs || {})) if (v !== null && v !== undefined && v !== false) el.setAttribute(k, v);
  for (const c of children.flat(Infinity)) {
    if (c === null || c === undefined || c === false) continue;
    el.append(c instanceof Node ? c : document.createTextNode(String(c)));
  }
  return el;
}

function varietyScatter(map) {
  const W = 640, H = 420, padX = 90, padTop = 50, padBottom = 50;
  // Fit the dots to the box, the same scale both ways so distances stay true.
  const xs = map.dots.map((d) => d.x), ys = map.dots.map((d) => d.y);
  const minX = Math.min(...xs), maxX = Math.max(...xs), minY = Math.min(...ys), maxY = Math.max(...ys);
  const k = Math.min((W - 2 * padX) / Math.max(maxX - minX, 1e-6), (H - padTop - padBottom) / Math.max(maxY - minY, 1e-6), 400);
  const X = (v) => W / 2 + (v - (minX + maxX) / 2) * k, Y = (v) => padTop + (H - padTop - padBottom) / 2 - (v - (minY + maxY) / 2) * k;
  const pos = {};
  map.dots.forEach((d) => { pos[d.model] = [X(d.x), Y(d.y)]; });
  // Labels: beside each dot, moved up or down when they would overlap.
  const radius = (d) => 6 + Math.sqrt((d.size_mb || 4000) / 1024) * 1.6;
  // Dots count as taken space too, so a label never sits on another dot.
  const placed = map.dots.map((d) => ({ x: pos[d.model][0] - radius(d), y: pos[d.model][1] + 4, w: 2 * radius(d) }));
  const labelAt = {};
  map.dots.slice().sort((a, b) => pos[a.model][1] - pos[b.model][1]).forEach((d) => {
    const [x, y] = pos[d.model];
    const r = radius(d);
    const right = x < W - 170;
    const w = d.model.length * 7.4;
    const own = placed[map.dots.indexOf(d)];
    const x0 = right ? x + r + 6 : x - r - 6 - w;
    let ly = y + 4;
    for (const step of [0, 16, -16, 32, -32, 48]) {
      const t = y + 4 + step;
      if (!placed.some((b) => b !== own && t > b.y - 15 && t < b.y + 15 && x0 < b.x + b.w && x0 + w > b.x)) { ly = t; break; }
    }
    placed.push({ x: x0, y: ly, w });
    labelAt[d.model] = { x: right ? x + r + 6 : x - r - 6, y: ly, anchor: right ? "start" : "end" };
  });
  const lines = map.twins.filter((p) => pos[p.a] && pos[p.b]).map((p) => svgEl("line", {
    x1: pos[p.a][0], y1: pos[p.a][1], x2: pos[p.b][0], y2: pos[p.b][1], class: "vm-twin" }));
  const dots = map.dots.map((d) => {
    const [x, y] = pos[d.model];
    const r = 6 + Math.sqrt((d.size_mb || 4000) / 1024) * 1.6;
    const tip = [d.model + " (" + d.maker + (d.built_on !== d.maker ? ", built on " + d.built_on : "") + ")",
      d.nearest ? "Nearest: " + d.nearest[0] + " (" + Math.round(d.nearest[1]) + ")" : "Nearest: not measured yet",
      d.furthest ? "Furthest: " + d.furthest[0] + " (" + Math.round(d.furthest[1]) + ")" : "",
      d.quality !== null && d.quality !== undefined ? "Quality: " + d.quality.toFixed(1) + " / 10" : "",
      d.answers + " answer" + (d.answers === 1 ? "" : "s") + " kept"].filter(Boolean).join("\n");
    return svgEl("g", { class: "vm-dot" }, svgEl("title", {}, tip),
      svgEl("circle", { cx: x, cy: y, r, fill: MAKER_COLOURS[d.maker] || MAKER_COLOURS.Other, "fill-opacity": (0.3 + 0.65 * d.confidence).toFixed(2) }),
      svgEl("text", { x: labelAt[d.model].x, y: labelAt[d.model].y, "text-anchor": labelAt[d.model].anchor }, d.model));
  });
  const makers = [...new Set(map.dots.map((d) => d.maker))];
  const legend = makers.map((m, i) => svgEl("g", {},
    svgEl("circle", { cx: 16 + i * 92, cy: H - 16, r: 6, fill: MAKER_COLOURS[m] || MAKER_COLOURS.Other }),
    svgEl("text", { x: 26 + i * 92, y: H - 12, class: "vm-small" }, m)));
  return svgEl("svg", { viewBox: `0 0 ${W} ${H}`, class: "vm-svg", role: "img", "aria-label": "Scatter of models: closer dots answer more alike" },
    svgEl("text", { x: 12, y: 20, class: "vm-small" }, "Closer = answer more alike · bigger = more VRAM · faded = little data yet"),
    lines, dots, legend);
}

function pairLine(p, cls) {
  const bits = [];
  if (p.mistakes !== null && p.mistakes !== undefined) bits.push("mistakes " + Math.round(p.mistakes));
  if (p.approach !== null && p.approach !== undefined) bits.push("approach " + Math.round(p.approach));
  return h("div", { class: "vm-pair " + cls },
    h("strong", {}, p.a + " + " + p.b), " ", h("span", { class: "num" }, Math.round(p.distance)),
    h("div", { class: "muted small" }, bits.join(" · ") + " · " + p.items + " answer" + (p.items === 1 ? "" : "s") + " in common"));
}

async function varietySection() {
  const v = await api("GET", "/api/variety?skill=" + encodeURIComponent(varietySkill));
  const m = v.map, s = v.settings;
  const skills = [["all", "All work"], ...["coding", "reasoning", "writing", "research", "general"].map((k) => [k, SKILL_TEXT[k]])];
  const skill = select(skills, varietySkill, { "aria-label": "Kind of work", style: "width:auto" });
  skill.addEventListener("change", () => { varietySkill = skill.value; render(); });
  const since = m.last_answer ? new Date(m.last_answer).toLocaleString() : "never";
  const gaps = m.gaps.filter((g) => g.state !== "ok");
  const table = m.dots.length > 1 && h("details", {}, h("summary", {}, "Distance table (0 = answer the same, 100 = nothing in common)"),
    h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}), m.dots.map((d) => h("th", { class: "num" }, d.model.split(":")[0]))),
      m.dots.map((a) => h("tr", {}, h("th", {}, a.model), m.dots.map((b) => {
        if (a.model === b.model) return h("td", { class: "num muted" }, "·");
        const p = m.pairs.find((p) => (p.a === a.model && p.b === b.model) || (p.a === b.model && p.b === a.model));
        const d = p && p.distance;
        return h("td", { class: "num" + (d !== null && d !== undefined && d < m.twin_below ? " vm-hot" : "") }, d === null || d === undefined ? "–" : Math.round(d));
      }))))));
  const on = h("input", { type: "checkbox", checked: s.on });
  const below = h("input", { type: "number", min: 5, max: 60, step: 1, value: s.twin_below, style: "width:5em" });
  const embed = h("input", { type: "text", value: s.embed_model, style: "width:14em" });
  const mindsSet = (await api("GET", "/api/minds")).settings;
  const merge = select(await modelOptions("The best model for the task"), mindsSet.merge_model || "", { style: "width:auto" });
  return h("div", {},
    h("h2", {}, "How differently your models answer"),
    h("p", { class: "muted small" }, "Forge compares how often two models make the same mistakes (counts most) and how alike their answers read. It starts with " +
      m.probes + " probe questions asked while the PC is idle, then learns from every task two models answer. Close dots add little as second opinions of each other, so scoring, reviews and Two minds keep them apart."),
    v.warnings.map((w) => h("div", { class: "banner attention" }, w)),
    v.unreachable && h("div", { class: "banner attention" }, "Could not list the models: " + v.unreachable),
    h("div", { class: "row" }, skill,
      h("button", { onclick: act(() => api("POST", "/api/variety/now"), "Mapping started: probes run one model at a time.") }, "Map now"),
      h("span", { class: "muted small" }, "Learned from " + m.probes + " probes + " + m.task_items + " real task" + (m.task_items === 1 ? "" : "s") + " · last answer " + since +
        (v.doing ? " · now " + v.doing : ""))),
    m.waiting.length > 0 && h("p", { class: "muted small" }, "Not mapped yet: " + m.waiting.join(", ") + ". Their probes run while the PC is idle, or press Map now."),
    m.dots.length === 0 ? empty("No chat models found to map yet.") :
      h("div", { class: "vm-grid" },
        h("div", { class: "card vm-plot" }, varietyScatter(m)),
        h("div", { class: "vm-side" },
          h("h3", {}, "Near twins"),
          h("p", { class: "muted small" }, "Closer than " + m.twin_below + ": not used as second opinions of each other."),
          m.twins.length ? m.twins.slice(0, 5).map((p) => pairLine(p, "twin")) : h("p", { class: "muted small" }, "None measured on this kind of work."),
          m.twins.length > 5 && h("p", { class: "muted small" }, "and " + (m.twins.length - 5) + " more in the distance table below."),
          h("h3", {}, "Best pairs"),
          h("p", { class: "muted small" }, "Far apart and both score well: what Two minds picks."),
          m.best_pairs.length ? m.best_pairs.map((p) => pairLine(p, "far")) : h("p", { class: "muted small" }, "Needs scored answers from at least two good models."),
          h("h3", {}, "Gaps"),
          gaps.length === 0 ? h("p", { class: "muted small" }, "Every kind of work has a model that does it well.") :
            gaps.map((g) => h("div", { class: "vm-pair " + (g.state === "gap" ? "twin" : "") },
              h("strong", {}, SKILL_TEXT[g.skill] || g.skill), g.state === "gap" ? " · weak" : " · not known yet",
              h("div", { class: "muted small" }, g.what_to_do))))),
    table,
    h("details", {}, h("summary", {}, "Variety map settings"),
      h("div", { class: "card" },
        h("label", { class: "row" }, on, "Run the probes while the PC is idle, and learn from tasks two models did"),
        h("label", { class: "row" }, "Near twins are closer than ", below),
        h("label", { class: "row" }, "Embedding model ", embed, h("span", { class: "muted small" }, "downloaded on first use; changing it measures answers again")),
        h("label", { class: "row" }, "Two minds merges with ", merge, h("span", { class: "muted small" }, "the model that reads both answers and finishes the task")),
        h("button", { onclick: act(async () => {
          await api("POST", "/api/minds", { merge_model: merge.value || null });
          return api("POST", "/api/variety", Object.assign({}, s, { on: on.checked, twin_below: Number(below.value), embed_model: embed.value }));
        }, "Saved.") }, "Save"))));
}

// ---------- Answer scores ----------
// A review model scores answers out of 10 (see grading.rs), so trials,
// bake-offs and A/B tests say how good the answers were.

let qualityDays = 30;
let qualitySkill = "all";

function scoreTone(s) { return s >= 7.5 ? "ok" : s >= 5 ? "warn" : "bad"; }
function bigScore(s) {
  return h("span", { class: "big-score " + scoreTone(s) }, s.toFixed(1), h("span", { class: "muted out-of" }, " / 10"));
}
function scoreBar(s) {
  const pct = Math.max(0, Math.min(100, s * 10));
  return h("div", { class: "score-bar" },
    h("div", { class: "track" }, h("div", { class: "fill " + scoreTone(s), style: `width:${Math.max(pct, 2)}%` })),
    h("strong", {}, s.toFixed(1)));
}
function usd(v) { return v ? " · $" + v.toFixed(v >= 0.1 ? 2 : 4) : ""; }

function testCard(t) {
  const trial = t.batch.startsWith("trial-");
  const title = trial ? "Trial of " + t.models.join(", ") : "Bake-off: " + t.models.join(" vs ");
  return h("div", { class: "card" },
    h("div", { class: "row spread" },
      h("strong", {}, title, h("span", { class: "muted small" }, " · " + t.tasks + " past task" + (t.tasks === 1 ? "" : "s"))),
      t.judges.length > 0 && h("span", { class: "muted small" }, "Scored by " + t.judges.join(", ") + usd(t.usd))),
    t.avg_score === null || t.avg_score === undefined
      ? h("div", { class: "muted small", style: "margin-top:6px" }, "Not scored yet: answers are scored as they finish.")
      : h("div", { style: "margin-top:6px" },
        trial || t.per_model.length < 2
          ? h("div", { class: "row" }, bigScore(t.avg_score), h("span", { class: "muted" }, "average over " + t.scored + " answer" + (t.scored === 1 ? "" : "s")),
            t.before !== null && t.before !== undefined && h("span", {}, "The first runs of the same tasks scored ", h("strong", {}, t.before.toFixed(1)),
              `. Better on ${t.better}, the same on ${t.same}, worse on ${t.worse}.`))
          : h("div", { class: "table-wrap" }, h("table", {},
            h("tr", {}, h("th", {}, "Model"), h("th", {}, "Score"), h("th", { class: "num" }, "Answers")),
            t.per_model.map((m) => h("tr", {}, h("td", {}, m.model), h("td", {}, scoreBar(m.avg_score)), h("td", { class: "num" }, m.scored))))),
        t.weakest && t.scored > 1 && h("div", { class: "small", style: "margin-top:6px" },
          h("strong", {}, "Weakest: "), t.weakest.score.toFixed(1) + " on ",
          h("a", { href: "#/tasks/" + t.weakest.task_id }, t.weakest.title), t.weakest.reason ? ". " + t.weakest.reason : "")));
}

async function qualitySection() {
  const q = await api("GET", `/api/grading/quality?days=${qualityDays}&skill=${encodeURIComponent(qualitySkill)}`);
  const cur = q.currency;
  const days = select([["7", "Last 7 days"], ["30", "Last 30 days"], ["90", "Last 90 days"], ["365", "Last year"]], String(qualityDays), { "aria-label": "Period", style: "width:auto" });
  days.addEventListener("change", () => { qualityDays = Number(days.value); render(); });
  const skills = [["all", "All work"], ...q.skills.map((k) => [k, SKILL_TEXT[k] || k])];
  if (!skills.some(([k]) => k === qualitySkill)) skills.push([qualitySkill, SKILL_TEXT[qualitySkill] || qualitySkill]);
  const skill = select(skills, qualitySkill, { "aria-label": "Kind of work", style: "width:auto" });
  skill.addEventListener("change", () => { qualitySkill = skill.value; render(); });
  const tests = q.tests.slice(0, 4);
  return h("div", {},
    h("h2", {}, "Answer scores"),
    h("p", { class: "muted small" }, "A review model reads each task and its answer and scores it out of 10 for being correct, complete, following the instructions and clear. Trials, bake-offs, A/B tests and Try Forge asks are scored as they finish; anything else from its task's page. A model never scores its own answers, and a score never changes a task's outcome."),
    !q.settings.model && h("div", { class: "banner attention" },
      h("strong", {}, "No review model chosen yet. "), "Pick one under ", h("a", { href: "#/settings" }, "Settings › Scoring answers"),
      ": a local model costs only power; Claude or Gemini give fairer scores of local models within your cloud spend cap."),
    q.failed > 0 && h("div", { class: "banner attention small" },
      h("strong", {}, q.failed + " answer" + (q.failed === 1 ? "" : "s") + " could not be scored. "), q.last_error || "",
      " ", h("a", { href: "#/problems" }, "See problems")),
    tests.map(testCard),
    h("div", { class: "card" },
      h("div", { class: "row spread" },
        h("strong", {}, "Quality, cost and speed"),
        h("div", { class: "row" }, days, skill,
          q.settings.model && h("button", { class: "small", title: "Score finished answers from the last 30 days that have no score yet, a few at a time in the background", onclick: act(() => api("POST", "/api/grading/past", { days: 30, limit: 100 }), (r) => r.queued ? "Scoring " + r.queued + " past answers in the background" : "Every answer from the last 30 days is already scored") }, "Score past answers"))),
      q.waiting > 0 && h("div", { class: "muted small", style: "margin-top:4px" }, q.waiting + " answer" + (q.waiting === 1 ? " is" : "s are") + " waiting to be scored. A local review model waits until no task is running."),
      q.models.length ? h("div", { class: "table-wrap", style: "margin-top:8px" }, h("table", {},
        h("tr", {}, h("th", {}, "Model"), h("th", {}, "Where"), h("th", {}, "Score"), h("th", { class: "num" }, "Scored"),
          h("th", { class: "num" }, "Time per answer"), h("th", { class: "num" }, "Cost per answer"),
          h("th", { class: "num", title: "Average score for each hundredth of your currency an answer cost" }, "Score per " + cur + " cent")),
        q.models.map((m) => h("tr", {},
          h("td", {}, h("strong", {}, m.model), m.badges.map((b) => h("span", { class: "pill badge", style: "margin-left:6px" }, b))),
          h("td", { class: "muted small" }, (m.backend || "") + (m.cloud ? " (cloud)" : "")),
          h("td", {}, scoreBar(m.avg_score)),
          h("td", { class: "num" }, m.scored),
          h("td", { class: "num" }, m.seconds ? secs(m.seconds * 1000) : "–"),
          h("td", { class: "num" }, money(m.cost, cur)),
          h("td", { class: "num" }, m.per_cent ? (m.per_cent >= 10 ? m.per_cent.toFixed(0) : m.per_cent.toFixed(1)) : "–")))))
        : h("div", { class: "muted small", style: "margin-top:8px" }, "No scored answers in this period yet."),
      q.models.length > 0 && h("div", { class: "muted small" }, "Scores by " + (q.judges.join(", ") || "–") + ". Local costs are electricity at your rate; cloud costs are the bill. A model needs " + 5 + " scored answers before it can get a badge.")));
}

// The score card on a task's page.
async function scoreSection(t, runs) {
  const answered = runs.filter((r) => r.status === "succeeded" && r.outcome === "done" && (r.output || "").trim());
  if (!answered.length) return null;
  let d;
  try { d = await api("GET", `/api/tasks/${t.id}/scores`); } catch (e) { if (e instanceof NeedToken) throw e; return null; }
  const run = answered[0];
  const mine = d.grades.filter((g) => g.run_id === run.id);
  const g = mine[mine.length - 1];
  const scoring = d.scoring.includes(run.id);
  const picker = h("div", {});
  const yours = h("div", {});
  const scoreNow = (body) => act(() => api("POST", `/api/runs/${run.id}/score`, body), (r) => "Scored " + r.grade.score.toFixed(1) + " / 10 by " + r.grade.judge);
  const openPicker = async () => {
    const r = await api("GET", "/api/grading");
    const b = select([["", "Default backend"], ...r.backends.map((x) => [x.name, x.name + (x.cloud ? " (cloud)" : "")])], "", { "aria-label": "Backend", style: "width:auto" });
    const listId = "score-models-" + t.id;
    const m = h("input", { list: listId, placeholder: "review model, e.g. claude-sonnet-5-5", "aria-label": "Review model", style: "width:260px" });
    picker.replaceChildren(h("div", { class: "row", style: "margin-top:8px" }, b, m,
      h("datalist", { id: listId }, [...new Set([...r.models.map((x) => x.name), ...r.backends.map((x) => x.default_model).filter(Boolean)])].map((n) => h("option", { value: n }))),
      h("button", { class: "small primary", onclick: (ev) => { if (!m.value.trim()) { toast("Write the review model's name first.", true); return; } scoreNow({ backend: b.value || null, model: m.value.trim() })(ev); } }, "Score")));
  };
  const openYours = () => {
    const n = h("input", { type: "number", min: "0", max: "10", step: "0.5", "aria-label": "Your score out of 10", style: "width:80px", value: g && g.score !== null ? String(g.score) : "" });
    const why = h("input", { placeholder: "why (optional)", "aria-label": "Why", style: "min-width:220px" });
    yours.replaceChildren(h("div", { class: "row", style: "margin-top:8px" }, h("span", { class: "small" }, "Your score"), n, h("span", { class: "small muted" }, "/ 10"), h("div", { class: "grow" }, why),
      h("button", { class: "small primary", onclick: act(() => {
        const v = Number(n.value);
        if (n.value === "" || !(v >= 0 && v <= 10)) throw new Error("A score is from 0 to 10.");
        return api("POST", `/api/runs/${run.id}/your-score`, { score: v, reason: why.value });
      }, "Your score is saved; it counts over the review model's") }, "Save")));
  };
  const judge = g && (g.judge === "you" ? "your score" : "by " + g.judge + (g.judge_backend ? " on " + g.judge_backend : "") + usd(g.usd));
  const card = h("div", { class: "card" },
    h("div", { class: "row spread" }, h("strong", {}, "Answer score", h("span", { class: "muted small" }, " · run " + run.id + ", " + run.model)),
      g && h("span", { class: "muted small" }, judge + " · " + ago(g.at))),
    g && g.score !== null
      ? h("div", {},
        h("div", { style: "margin:6px 0" }, bigScore(g.score)),
        g.parts.map((p) => h("div", { class: "score-part" }, h("span", {}, p.name), scoreBar(p.score))),
        g.reason && h("div", { class: "score-why small" }, h("strong", {}, "Why: "), g.reason))
      : g && g.error
        ? h("div", { class: "banner attention small", style: "margin:8px 0 0" }, h("strong", {}, "Could not score it: "), g.error)
        : h("div", { class: "muted small", style: "margin-top:6px" }, scoring ? "Scoring now…" : d.on ? "Not scored yet." : "Not scored. Pick a review model under Settings › Scoring answers, or score it with one here."),
    h("div", { class: "row", style: "margin-top:10px" },
      !scoring && d.on && h("button", { class: "small", onclick: scoreNow({}) }, g ? "Score again" : "Score now"),
      !scoring && h("button", { class: "small", onclick: openPicker }, "Score with…"),
      h("button", { class: "small", onclick: openYours }, g && g.judge !== "you" ? "I disagree" : "Your score")),
    picker, yours,
    mine.length > 1 && h("details", { class: "small", style: "margin-top:8px" }, h("summary", {}, "Earlier scores of this answer"),
      mine.slice(0, -1).reverse().map((x) => h("div", { class: "muted" }, (x.score !== null ? x.score.toFixed(1) + " / 10" : "failed") + " · " + x.judge + " · " + ago(x.at) + (x.reason ? " · " + x.reason : x.error ? " · " + x.error : "")))));
  const sib = d.siblings || [];
  return h("div", {},
    h("h2", {}, "Score"),
    sib.length > 1 ? h("div", { class: "score-grid" }, card,
      h("div", { class: "card" },
        h("strong", {}, "Same task, other models"),
        sib.map((s) => h("a", { class: "sibling" + (s.task_id === t.id ? " this" : ""), href: "#/tasks/" + s.task_id },
          h("span", {}, s.model || "–", h("span", { class: "muted small" }, " " + s.note)),
          h("strong", {}, s.score !== null && s.score !== undefined ? s.score.toFixed(1) : h("span", { class: "muted small" }, s.status === "done" ? "not scored" : s.status)))),
        h("div", { class: "muted small", style: "margin-top:6px" }, "Trials and bake-offs re-run a past task, so the answers can be compared.")))
      : card);
}

// Settings › Scoring answers.
async function gradingSettings() {
  const r = await api("GET", "/api/grading");
  const s = r.settings;
  const backendOpts = [["", "Default backend"], ...r.backends.map((b) => [b.name, b.name + (b.cloud ? " (cloud)" : "")])];
  const names = [...new Set([...r.models.map((m) => m.name), ...r.backends.map((b) => b.default_model).filter(Boolean)])];
  const b1 = select(backendOpts, s.backend || "", { "aria-label": "Where the review model runs", style: "width:auto" });
  const m1 = h("input", { list: "grading-models", value: s.model || "", placeholder: "e.g. claude-sonnet-5-5 or qwen3:32b", "aria-label": "Review model", style: "width:260px" });
  const b2 = select(backendOpts, s.second_backend || "", { "aria-label": "Where the second choice runs", style: "width:auto" });
  const m2 = h("input", { list: "grading-models", value: s.second_model || "", placeholder: "optional, e.g. gpt-oss:20b", "aria-label": "Second choice", style: "width:260px" });
  const box = (label, on, tip) => { const c = h("input", { type: "checkbox", checked: on }); return [c, h("label", { class: "row small", style: "gap:8px", title: tip || null }, c, label)]; };
  const [trials, trialsL] = box("Model trials and bake-offs (past tasks run again on other models)", s.trials);
  const [ab, abL] = box("Prompt A/B tests, while one runs", s.ab_tests);
  const [tryF, tryL] = box("Try Forge test asks", s.try_forge);
  const [all, allL] = box("Every finished task", s.everything, "With a cloud review model this adds a little to every task's cost");
  let crit = s.criteria.map((c) => ({ ...c }));
  const critBox = h("div", {});
  const drawCrit = () => critBox.replaceChildren(
    ...crit.map((c, i) => h("div", { class: "row crit-row" },
      h("input", { value: c.name, "aria-label": "Point", style: "width:180px", oninput: (e) => { c.name = e.target.value; } }),
      h("div", { class: "grow" }, h("input", { value: c.about, "aria-label": "What it means", placeholder: "What it means, for the review model", oninput: (e) => { c.about = e.target.value; } })),
      h("label", { class: "small muted row", style: "gap:4px" }, "Weight", h("input", { type: "number", min: "0.5", max: "10", step: "0.5", value: String(c.weight), "aria-label": "Weight of " + c.name, style: "width:64px", oninput: (e) => { c.weight = Number(e.target.value); } })),
      h("button", { class: "small", "aria-label": "Remove " + c.name, onclick: () => { crit.splice(i, 1); drawCrit(); } }, "Remove"))),
    h("div", { class: "row", style: "margin-top:6px" },
      crit.length < 8 && h("button", { class: "small", onclick: () => { crit.push({ name: "", about: "", weight: 1 }); drawCrit(); } }, "Add a point"),
      h("button", { class: "small", onclick: () => { crit = r.defaults.map((c) => ({ ...c })); drawCrit(); } }, "Back to Forge's points")));
  drawCrit();
  const sp = r.spend;
  return h("div", { class: "card" },
    h("datalist", { id: "grading-models" }, names.map((n) => h("option", { value: n }))),
    h("h3", { style: "margin-top:0" }, "Review model"),
    h("div", { class: "row" }, b1, m1),
    h("p", { class: "muted small" }, "A local model costs only power and waits until no task is running. Claude or Gemini judge local models more fairly; each score costs about a cent and counts towards your cloud cap (" +
      "$" + sp.month_usd.toFixed(2) + " of $" + sp.monthly_cap_usd.toFixed(2) + " this month). Cloud scoring sends the task and its answer to that service."),
    h("div", { class: "small" }, "Second choice, for answers the first one wrote, or once the cloud cap is reached"),
    h("div", { class: "row", style: "margin-top:4px" }, b2, m2),
    h("h3", { style: "margin-top:18px" }, "Score automatically"),
    trialsL, abL, tryL, allL,
    h("p", { class: "muted small" }, "Anything else can be scored from its task's page, or with Score past answers on the Models page."),
    h("h3", { style: "margin-top:18px" }, "What a good answer means"),
    h("p", { class: "muted small" }, "Each point is scored 0 to 10; the overall score weighs them by their weight. For code, the review model also sees the file changes and whether the check passed. The scoring prompt itself is under Prompts below."),
    critBox,
    h("div", { class: "row", style: "margin-top:12px" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/grading", {
        backend: b1.value || null, model: m1.value.trim() || null,
        second_backend: b2.value || null, second_model: m2.value.trim() || null,
        trials: trials.checked, ab_tests: ab.checked, try_forge: tryF.checked, everything: all.checked,
        criteria: crit.filter((c) => c.name.trim()),
      }), "Saved") }, "Save")));
}

let readingTry = null;

// Settings › Reading files.
async function readingSettings() {
  const r = await api("GET", "/api/reading");
  const s = r.settings;
  const st = r.setup || {};
  if (st.running) setTimeout(() => { if (view.name === "settings") render(); }, 2000);
  const ocr = select([
    ["auto", "Forge's OCR, then the vision model for pages it is unsure of"],
    ["builtin", "Forge's OCR only"],
    ["vision", "The vision model only (slower; best with tables and handwriting)"],
    ["tesseract", "Tesseract" + (r.tesseract ? "" : " (not installed)")],
    ["off", "Off: pictures are passed on as they are"],
  ], s.ocr, { "data-keep": "rd-ocr", "aria-label": "Read text in scans and photos" });
  const auto = r.auto_vision ? "Automatic: the task's own model if it can see, else " + r.auto_vision.name : "Automatic (no vision model installed yet)";
  const vis = select([["", auto], ...r.vision_models.map((m) => [m.backend + "\u0001" + m.name, m.name + " on " + m.backend])],
    s.vision_model ? (s.vision_backend || r.vision_models.find((m) => m.name === s.vision_model)?.backend || "") + "\u0001" + s.vision_model : "",
    { "data-keep": "rd-vision", "aria-label": "Vision model" });
  const speechOn = h("input", { type: "checkbox", checked: s.speech });
  const wm = select(r.speech.models.map((m) => [m.name, m.name + " (" + (m.mb >= 1000 ? (m.mb / 1024).toFixed(1) + " GB" : m.mb + " MB") + (m.ready ? ", downloaded" : "") + ")"]),
    s.whisper_model, { "data-keep": "rd-wm", "aria-label": "Whisper model", style: "width:auto" });
  const prog = h("input", { value: s.whisper_program || "", placeholder: "Leave empty to use the one Forge sets up", "data-keep": "rd-prog" });
  const keep = h("input", { type: "checkbox", checked: s.keep });
  const chosen = r.speech.models.find((m) => m.name === s.whisper_model) || {};
  const speechReady = !!r.speech.program && chosen.ready;
  const progress = st.what && (st.running || st.error || st.step === "ready") && h("div", { class: "small", style: "margin-top:6px" },
    st.running ? "Setting up " + (st.what === "ocr" ? "OCR" : "speech to text") + ": " + st.step + (st.total_mb ? " · " + st.done_mb + " of " + st.total_mb + " MB" : "") + "…"
      : st.error ? h("span", { class: "bad-text" }, "Setting up " + (st.what === "ocr" ? "OCR" : "speech to text") + " failed: " + st.error)
      : h("span", { class: "ok-text" }, (st.what === "ocr" ? "OCR" : "Speech to text") + " is ready."));
  const setupBtn = (what, label) => h("button", { class: "small", disabled: !!st.running, onclick: act(() => api("POST", "/api/reading/setup", { what }), "Started") }, label);
  const row = (label, control, note, extra) => h("div", { class: "set-row" },
    h("div", { class: "grow" }, h("div", {}, h("strong", {}, label)), note && h("div", { class: "muted small" }, note), extra || null), control);
  const path = h("input", { placeholder: "A file on this PC, e.g. D:\\Scans\\receipt.pdf", "data-keep": "rd-try", style: "flex:1" });
  const tried = readingTry && h("div", { style: "margin-top:10px" },
    h("div", { class: "small" }, h("b", {}, readingTry.reading.file), " (" + readingTry.reading.kind + "). " + readingTry.reading.how + " Took " + readingTry.reading.seconds + " s."),
    (readingTry.reading.problems || []).map((p) => h("div", { class: "small bad-text" }, "Not read: " + p)),
    h("pre", { class: "read-try" }, readingTry.text || "(no text)"));
  return h("div", { class: "card" },
    row("Read text in scans and photos", ocr,
      r.ocr_ready ? "Forge's OCR is set up." : "Forge's OCR fetches two small models (about 12 MB) the first time it is needed.",
      !r.ocr_ready && h("div", { style: "margin-top:4px" }, setupBtn("ocr", "Fetch them now"))),
    row("Vision model", vis, "Reads pages OCR is unsure of, and describes pictures to models that can't see. Only models on your own PCs are used, so your files never go to the cloud."),
    row("Speech to text", h("label", { class: "row small", style: "gap:8px" }, speechOn, "Transcribe audio and video"),
      speechReady ? "Whisper is set up: " + r.speech.program
        : r.speech.windows ? "Set up downloads whisper.cpp (the GPU build when there is an NVIDIA card) and the model below, once."
        : "Install whisper.cpp and put whisper-cli on the PATH, or give its path below.",
      h("div", { class: "row", style: "margin-top:6px; gap:8px; flex-wrap:wrap" }, wm,
        (!speechReady && (r.speech.windows || r.speech.program)) ? setupBtn("speech", "Set up speech to text") : null)),
    h("details", { class: "small", style: "margin:8px 0" }, h("summary", {}, "whisper.cpp program"),
      h("div", { style: "margin-top:6px" }, prog)),
    row("Keep what was read", h("label", { class: "row small", style: "gap:8px" }, keep, "Keep"),
      "Saves OCR and transcripts in Forge's data folder, so the same file is not read twice."),
    progress,
    h("div", { class: "row", style: "margin-top:12px" },
      h("button", { class: "primary", onclick: act(() => {
        const [vb, vm] = vis.value ? vis.value.split("\u0001") : [null, null];
        return api("POST", "/api/reading", { ocr: ocr.value, vision_backend: vb, vision_model: vm, speech: speechOn.checked,
          whisper_model: wm.value, whisper_program: prog.value.trim() || null, keep: keep.checked });
      }, "Saved") }, "Save")),
    h("h3", { style: "margin-top:18px" }, "Try a file"),
    h("p", { class: "muted small" }, "Read a file the way a task would, to see what Forge makes of it. Save your changes first."),
    h("div", { class: "row" }, path, h("button", { onclick: act(async () => {
      readingTry = await api("POST", "/api/reading/try", { path: path.value });
    }) }, "Read it")),
    tried);
}

const SKILL_TEXT = { coding: "Coding", reasoning: "Planning and reasoning", writing: "Writing", research: "Research", vision: "Pictures", general: "Everything else" };

// What Forge picks for each kind of work, and the runners-up.
function bestFor(r) {
  const pcs = Object.entries(r.choice || {});
  if (!pcs.length) return null;
  return h("div", {},
    h("h2", {}, "Best model for each kind of work"),
    h("p", { class: "muted small" }, "When a task names no model, Forge works out what kind of work it is and picks the model most likely to do it well. Before a model has run here, that is a rough starting estimate from how well regarded its family is, scaled by its size. After a few runs its own results decide: finished, passed its check and review, and your 👍 and 👎. While it is not clear which is best, Forge now and then tries a well-regarded runner-up, but only when nothing else is running on that PC and never during your games. Pick a model yourself on Home or a task's page."),
    pcs.map(([pc, picks]) => h("div", { class: "card" },
      pcs.length > 1 && h("h3", { style: "margin-top:0" }, pc),
      h("div", { class: "table-wrap" }, h("table", {},
        h("tr", {}, h("th", {}, "Kind of work"), h("th", {}, "Forge picks"), h("th", {}, "Why"), h("th", {}, "Next best")),
        picks.map((p) => h("tr", {},
          h("td", {}, SKILL_TEXT[p.skill] || p.skill),
          h("td", {}, p.model ? h("strong", {}, p.model) : h("span", { class: "muted" }, "none")),
          h("td", { class: "small" }, p.why),
          h("td", { class: "small muted" }, p.ranking.filter((c) => c.model !== p.model).slice(0, 2)
            .map((c) => c.model + " " + Math.round(100 * c.value) + "%").join(", ")))))))));
}

const AVOID_BY = { you: "you added it", reputation: "Forge: known weak", results: "Forge: poor results here" };

// Models the router never picks: yours, and ones Forge avoids on its own.
function avoidCard(r) {
  const av = r.avoid || { models: [], allowed: [] };
  const name = h("input", { placeholder: "model, e.g. llama3.1:8b", title: "A name without a tag, like llama3.1, covers every size", "data-keep": "avoid-name", style: "width:300px" });
  const why = h("input", { placeholder: "why (optional)", "data-keep": "avoid-why" });
  return h("div", {},
    h("h2", {}, "Models to avoid"),
    h("p", { class: "muted small" }, "Forge never picks these, and never tries them. It adds older and weaker models, ones too small to follow instructions, and ones with poor results on your tasks; you can allow any of those again. A model you choose yourself for a task still runs."),
    h("div", { class: "card" },
      av.models.length ? h("div", { class: "table-wrap" }, h("table", {},
        h("tr", {}, h("th", {}, "Model"), h("th", {}, "Why"), h("th", {}, "Added by"), h("th", {}, "")),
        av.models.map((a) => h("tr", {},
          h("td", {}, h("strong", {}, a.model)), h("td", { class: "small" }, a.reason),
          h("td", { class: "small muted" }, AVOID_BY[a.by] || a.by),
          h("td", {}, h("button", { class: "small", onclick: act(() => api("POST", "/api/models/avoid", { model: a.model, avoid: false }), "Forge may pick " + a.model + " again") }, a.by === "you" ? "Remove" : "Allow"))))))
        : h("div", { class: "muted small" }, "Nothing is avoided."),
      av.allowed.length > 0 && h("div", { class: "muted small", style: "margin-top:8px" }, "Allowed by you: ", av.allowed.map((m) =>
        h("span", { style: "margin-right:10px" }, m, " ", h("a", { href: "#", onclick: (e) => { e.preventDefault(); act(() => api("POST", "/api/models/avoid", { model: m, avoid: true, reason: "" }), "Avoided again")(); } }, "avoid again")))),
      h("div", { class: "row", style: "margin-top:10px;flex-wrap:wrap" }, name, h("div", { class: "grow" }, why),
        h("button", { onclick: act(async () => {
          if (!name.value.trim()) throw new Error("Write the model's name first.");
          const r = await api("POST", "/api/models/avoid", { model: name.value.trim(), avoid: true, reason: why.value });
          name.value = ""; why.value = "";
          return r;
        }, (r) => "Forge won't pick " + r.model) }, "Avoid"))));
}

const FIT_TEXT = { fits: "fits", tight: "just fits", spills: "too big", unknown: "size unknown" };
// How full a running task's context window is. Forge folds older steps into
// a summary at three quarters, so the bar warns a little before that.
function contextGauge(ctx) {
  if (!ctx || !ctx[1]) return null;
  const [used, window] = ctx;
  const pct = Math.min(100, Math.round((100 * used) / window));
  const tone = pct >= 75 ? "bad" : pct >= 60 ? "warn" : "ok";
  return h("div", { class: "ctx-gauge small muted", title: "Forge summarises older steps when the context is three quarters full, so a small model keeps room to think." },
    h("div", { class: "row spread" }, h("span", {}, "Context"), h("span", {}, compact(used) + " of " + compact(window) + " tokens (" + pct + "%)")),
    h("div", { class: "track ctx-" + tone }, h("div", { style: `width:${Math.max(pct, 2)}%` })));
}

const FIT_TIP = {
  fits: "Fits in this GPU's memory with room to work.",
  tight: "Fits, just: long prompts may push part of it into RAM, which is slower.",
  spills: "Bigger than this GPU: part of it runs from RAM, which is much slower.",
  unknown: "Forge does not know this GPU's size or the model's.",
};

// Each PC's installed models, loaded after the rest of the page because it
// asks every model server.
function installedSection() {
  const box = h("div", {}, h("h2", {}, "Installed models"), h("div", { class: "muted small" }, "Asking each PC what it has…"));
  api("GET", "/api/models/installed").then((r) => {
    box.replaceChildren(h("h2", {}, "Installed models"),
      h("p", { class: "muted small" }, "What each PC has, whether it fits that PC's GPU, and how it has done. ",
        r.settings.trials ? `New models are tried on a few of your past tasks between ${r.settings.trial_hours.replace("-", ":00 and ")}:00, when the PC is free. ` : "Overnight trials are off. ",
        "Nothing is removed unless you press Remove."),
      ...r.backends.map((b) => backendModels(b, r.pulls.filter((p) => p.backend === b.backend))),
      bestFor(r), avoidCard(r));
    if (r.pulls.some((p) => !p.done)) setTimeout(() => { if (view.name === "models") render(); }, 2000);
  }).catch((e) => { if (e instanceof NeedToken) throw e; box.replaceChildren(h("h2", {}, "Installed models"), h("div", { class: "card bad small" }, e.message)); });
  return box;
}

function backendModels(b, pulls) {
  const name = h("input", { placeholder: "model name, e.g. qwen3:30b", "data-keep": "pull-" + b.backend, style: "width:240px" });
  const ref = (m) => ({ backend: b.backend, model: m });
  return h("div", { class: "card" },
    h("div", { class: "row spread" },
      h("div", {}, h("h3", { style: "margin:0" }, b.backend + (b.note ? " · " + b.note : "")),
        h("div", { class: "muted small" }, b.vram_mb ? gb(b.vram_mb) + " GB of GPU memory" : "GPU size unknown; set vram_gb for this backend in forge.toml")),
      b.manages && b.reachable && h("div", { class: "row" }, name,
        h("button", { class: "primary", onclick: act(async () => {
          if (!name.value.trim()) throw new Error("Write a model's name first, as Ollama lists it.");
          const r = await api("POST", "/api/models/pull", ref(name.value.trim()));
          name.value = "";
          return r;
        }, (r) => "Downloading " + r.downloading) }, "Download"))),
    !b.reachable && h("div", { class: "banner", style: "margin-top:10px" }, "Not reachable: " + (b.problem || "no answer")),
    pulls.map((p) => h("div", { class: "pull" },
      h("div", { class: "row spread small" }, h("span", {}, h("strong", {}, p.model), " · " + (p.error || p.status)),
        h("span", { class: "muted" }, p.total ? gb(p.completed / 1048576) + " of " + gb(p.total / 1048576) + " GB" : "")),
      !p.done && h("div", { class: "track" }, h("div", { style: `width:${p.total ? (100 * p.completed) / p.total : 3}%` })))),
    b.reachable && (b.models.length ? h("div", { class: "table-wrap", style: "margin-top:10px" }, h("table", {},
      h("tr", {}, h("th", {}, "Model"), h("th", { class: "num" }, "Size"), h("th", {}, "GPU"), h("th", { class: "num" }, "Runs"), h("th", {}, "Best at"), h("th", { class: "num" }, "Tokens/s"), h("th", {}, "")),
      b.models.map((m) => h("tr", { class: m.remove ? "suggest" : "" },
        h("td", {}, h("strong", {}, m.name), m.loaded && h("span", { class: "pill running", style: "margin-left:6px" }, "loaded"),
          h("div", { class: "muted small" }, [m.parameter_size, m.quantization, m.context_length && compact(m.context_length) + " context"].filter(Boolean).join(" · ")),
          m.trial && h("div", { class: "small" }, m.trial.waiting ? `Trial running: ${m.trial.done + m.trial.failed} of ${m.trial.tasks} tasks` : `Tried on ${m.trial.tasks} past tasks: ${m.trial.done} done`),
          m.remove && h("div", { class: "small warn-text" }, "Could remove: " + m.remove)),
        h("td", { class: "num" }, m.size_mb ? gb(m.size_mb) + " GB" : "–"),
        h("td", {}, h("span", { class: "pill fit-" + m.fit, title: FIT_TIP[m.fit] }, FIT_TEXT[m.fit]),
          m.needs_mb && h("div", { class: "muted small", title: "The model plus room for the context window set in [models] context." }, "needs " + gb(m.needs_mb) + " GB")),
        h("td", { class: "num" }, m.runs, h("div", { class: "muted small" }, m.last_used ? ago(m.last_used) : "never")),
        h("td", { class: "small" }, m.leads.join(", ") || h("span", { class: "muted" }, "–")),
        h("td", { class: "num" }, m.tokens_per_second ? m.tokens_per_second.toFixed(1) : "–"),
        h("td", {}, b.manages && h("div", { class: "row", style: "justify-content:flex-end" },
          h("button", { class: "small", title: "Run a few of your past tasks with this model now", onclick: act(() => api("POST", "/api/models/trial", ref(m.name)), (r) => "Queued " + r.queued + " past tasks") }, "Try"),
          h("button", { class: "small danger", disabled: m.loaded ? "" : null, title: m.in_use ? "The default, a role's model, or pinned to a waiting task" : "Delete it from " + b.backend, onclick: act(async () => {
            const warn = m.in_use ? " It is the default, a role's model, or pinned to a waiting task." : "";
            if (!confirm(`Remove ${m.name} from ${b.backend}? It frees ${m.size_mb ? gb(m.size_mb) + " GB" : "its space"}; you can download it again later.` + warn)) throw new Error("Kept.");
            return api("POST", "/api/models/remove", ref(m.name));
          }, "Removed") }, "Remove")))))))
      : empty("No models installed here yet.")),
    b.reclaimable_mb > 0 && h("p", { class: "muted small", style: "margin-bottom:0" }, "Removing the suggested models frees " + gb(b.reclaimable_mb) + " GB."));
}

// ---------- Epics ----------

let epicsArchived = false;
async function epics() {
  const list = (await api("GET", "/api/epics" + (epicsArchived ? "?archived=true" : ""))).filter((e) => inProject(e.project));
  const goal = h("textarea", { "data-keep": "epic-goal", placeholder: "A big goal, e.g. A recipe app with search and a shopping list" });
  const notes = h("textarea", { "data-keep": "epic-notes", placeholder: "Notes (optional): constraints, what done looks like" });
  const project = h("input", { "data-keep": "epic-project", placeholder: "Project", value: currentProject || "inbox" });
  const review = h("input", { type: "checkbox", checked: "checked" });
  const where = await spaceChooser("own");
  return h("div", {},
    h("h1", {}, "Epics"),
    h("p", { class: "muted" }, "Forge plans a big goal as requirements and small tasks that together meet every one. Once you approve the plan it runs on its own: steps that do not need each other run side by side, a failed step is tried again and then re-planned, and at the end the results are checked against every requirement."),
    h("div", { class: "card" },
      goal, h("div", { style: "margin-top:8px" }, notes),
      where.el,
      h("div", { class: "row", style: "margin-top:8px;flex-wrap:wrap" },
        h("div", { class: "grow" }, project),
        h("label", { class: "row small", style: "gap:6px;margin:0" }, review, "Let me approve the plan first"),
        h("button", { class: "primary", onclick: act(async () => {
          if (!goal.value.trim()) throw new Error("Say what the goal is first.");
          const r = await api("POST", "/api/epics", Object.assign({ goal: goal.value, spec: notes.value, project: project.value.trim() || "inbox", review: review.checked }, where.value()));
          goal.value = ""; notes.value = "";
          location.hash = "#/epics/" + r.epic.id;
          return r;
        }, "Planning") }, "Plan it"))),
    importTasksCard(),
    h("div", { class: "row spread" },
      h("h2", {}, (epicsArchived ? "Archived epics" : "Epics") + (currentProject ? " in " + currentProject : "")),
      h("label", { class: "row small", style: "gap:6px;margin:0" },
        h("input", { type: "checkbox", checked: epicsArchived ? "checked" : null, onchange: (e) => { epicsArchived = e.target.checked; render(); } }), "Show archived")),
    list.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Goal"), h("th", {}, "Status"), h("th", { class: "num" }, "Tasks done"), h("th", { class: "num" }, "Requirements met"), h("th", {}, "Started")),
      list.map((e) => h("tr", { class: "clickable", onclick: () => (location.hash = "#/epics/" + e.id) },
        h("td", {}, "#" + e.id + " " + e.goal, h("div", { class: "muted small" }, e.project)),
        h("td", {}, pill(e.status), waitsIn(e.id) ? h("span", { class: "pill attention", style: "margin-left:6px" }, waitsIn(e.id) + " for you") : ""),
        h("td", { class: "num" }, e.done + " / " + e.total),
        h("td", { class: "num" }, e.requirements_met + " / " + e.requirements),
        h("td", { class: "muted" }, ago(e.created_at))))))
      : empty(epicsArchived ? "Nothing archived." : "No epics yet."));
}

// Where an epic works: a folder of its own that every step shares, a
// folder on this PC, or its project's folder; and the Python container its
// steps share. value() gives { space, python } for the API.
async function spaceChooser(now, folderNow, pythonNow, projectFolder) {
  const name = "space-" + Math.random().toString(36).slice(2);
  const folder = h("input", { placeholder: "Full path, e.g. D:\\Code\\recipes", value: folderNow || "" });
  const opt = (value, title, sub, extra) => {
    const r = h("input", { type: "radio", name, value, checked: value === now ? "checked" : null, style: "width:auto;margin-top:4px" });
    return { r, el: h("label", { class: "space-opt" }, r, h("span", {}, h("strong", {}, title), h("br"), h("span", { class: "muted small" }, sub), extra || "")) };
  };
  const own = opt("own", "A folder of its own", "Forge makes one in its data folder. Every step shares it, so later steps see what earlier ones wrote.");
  const pick = opt("folder", "A folder on this PC", "A git repository gets a branch per step; any other folder is changed in place, with copies kept to undo.", h("div", { style: "margin-top:6px" }, folder));
  const proj = opt("project", "The project's folder", projectFolder ? projectFolder : "Set under Projects. With none, each step gets a scratch folder only it sees.");
  folder.addEventListener("focus", () => { pick.r.checked = true; });
  let profiles = [];
  try {
    if (!sandboxCache) sandboxCache = await api("GET", "/api/sandbox");
    profiles = sandboxCache.profiles.map((p) => p.name);
  } catch (e) { if (e instanceof NeedToken) throw e; }
  const usePy = h("input", { type: "checkbox", checked: pythonNow === "off" ? null : "checked", style: "width:auto" });
  const pyProfile = h("select", { style: "width:auto" }, h("option", { value: "" }, "default profile"),
    profiles.map((p) => h("option", { value: p, selected: p === pythonNow ? "selected" : null }, p + " profile")));
  const el = h("div", { class: "space-choose" },
    h("h3", {}, "Where it works"),
    own.el, pick.el, proj.el,
    h("div", { class: "row small", style: "margin-top:8px;flex-wrap:wrap" },
      h("label", { class: "row", style: "gap:6px;margin:0" }, usePy, "One Python container for the whole epic"),
      pyProfile));
  const value = () => {
    const chosen = [own, pick, proj].find((o) => o.r.checked);
    const v = chosen ? chosen.r.value : "own";
    if (v === "folder" && !folder.value.trim()) throw new Error("Type the folder's full path, or pick another choice.");
    return { space: v === "folder" ? folder.value.trim() : v, python: usePy.checked ? pyProfile.value : "off" };
  };
  return { el, value };
}

// How many of an epic's steps wait for your answer or OK.
function waitsIn(epicId) {
  if (!status) return 0;
  const steps = new Set((status.waiting || []).filter((t) => t.epic_id === epicId).map((t) => t.id));
  const tp = status.task_epics || {};
  const asks = (status.pending_approvals || []).filter((a) => steps.has(a.task_id) || tp[String(a.task_id)] === epicId).length;
  return steps.size + asks;
}

// Bring in a plan written elsewhere (by you, Claude or another tool) as a
// TASKS.md checklist. It waits for approval like any other plan.
function importTasksCard() {
  const text = h("textarea", { "data-keep": "epic-import", rows: 8, placeholder: "# A recipe app\n\n## Requirements\n- R1: Search recipes by ingredient\n\n## Milestone 1: Search\n- [ ] Write the search index (covers R1) @coder\n- [ ] Test search with 20 recipes (covers R1) @tester" });
  const project = h("input", { "data-keep": "epic-import-project", placeholder: "Project", value: currentProject || "inbox" });
  const file = h("input", { type: "file", accept: ".md,.markdown,.txt", style: "display:none", onchange: async () => {
    const f = file.files[0];
    if (f) text.value = await f.text();
  } });
  return h("details", { class: "card" },
    h("summary", {}, "Import a TASKS.md"),
    h("p", { class: "muted small" }, "A plan as a Markdown checklist: a # title, an optional Requirements list, ## milestones, and - [ ] steps. Add (covers R1) to say which requirement a step meets, @role to say who does it, and @you for a step that is yours. Ticked steps are left out. It waits for you to approve it, like any plan."),
    text,
    h("div", { class: "row", style: "margin-top:8px;flex-wrap:wrap" },
      h("div", { class: "grow" }, project),
      file,
      h("button", { onclick: () => file.click() }, "Open a file"),
      h("button", { class: "primary", onclick: act(async () => {
        if (!text.value.trim()) throw new Error("Paste a TASKS.md or open one first.");
        const r = await api("POST", "/api/epics/import", { markdown: text.value, project: project.value.trim() || "inbox" });
        text.value = "";
        location.hash = "#/epics/" + r.epic.id;
        return r;
      }, "Imported; look it over and approve it") }, "Import")));
}

// The epic as a TASKS.md, to read, copy or keep.
function tasksMdCard(id) {
  const pre = h("pre", { class: "small", style: "max-height:420px;overflow:auto" }, "Loading…");
  let md = "";
  const load = async () => {
    if (!md) md = (await api("GET", "/api/epics/" + id + "/markdown")).markdown;
    pre.textContent = md;
    return md;
  };
  const box = h("details", { class: "card", ontoggle: () => {
    if (box.open) load().catch((e) => { pre.textContent = String(e.message || e); });
  } },
    h("summary", {}, "As a TASKS.md"),
    h("p", { class: "muted small" }, "The plan as a checklist, ticked as steps finish. Keep it in the project's folder, or hand it to Claude to look over."),
    h("div", { class: "row", style: "margin-bottom:8px" },
      // Not act(): that redraws the page and would close this box.
      h("button", { class: "small", onclick: () => load().then((t) => navigator.clipboard.writeText(t)).then(() => toast("Copied"), handleError) }, "Copy"),
      h("button", { class: "small", onclick: () => load().then((t) => {
        h("a", { href: URL.createObjectURL(new Blob([t], { type: "text/markdown" })), download: "TASKS.md" }).click();
      }, handleError) }, "Save as a file")),
    pre);
  return box;
}

const EPIC_STATUS = {
  planning: "The plan is being written.",
  review: "The plan is ready. Look it over, answer any questions, and approve it to start.",
  running: "Running on its own.",
  waiting: "A step is waiting for you.",
  checking: "Every step is done. A model is checking the results against each requirement.",
  done: "Done. Every requirement was checked and met.",
  stuck: "Stuck: it needs you.",
  stopped: "Stopped. Nothing more of it starts.",
  failed: "The plan could not be written.",
};

async function epic(id) {
  const c = await api("GET", "/api/epics/" + id);
  const e = c.epic;
  const byId = Object.fromEntries(c.tasks.map((t) => [t.id, t]));
  const pct = c.total ? Math.round((100 * c.done) / c.total) : 0;
  const lastStuck = [...c.log].reverse().find((l) => l.kind === "stuck");
  const live = !["done", "stopped"].includes(e.stage);
  // The freedom picked for each planned step, read when you approve.
  const picks = [];
  // Its steps' questions, approvals and splits, answered right here.
  const mine = new Set(c.tasks.map((t) => t.id));
  const te = (status && status.task_epics) || {};
  const approvals = ((status && status.pending_approvals) || []).filter((a) => mine.has(a.task_id) || te[String(a.task_id)] === e.id);
  const waiting = ((status && status.waiting) || []).filter((t) => t.epic_id === e.id || mine.has(t.id));
  const splitOpts = waiting.some((t) => t.proposal) ? { roles: await roleOptions(), models: await modelOptions() } : null;
  const note = h("textarea", { "data-keep": "epic-note-" + id, placeholder: "What to change (optional)" });
  const replanBox = h("div", { class: "card" },
    h("h3", {}, "Re-plan the rest"),
    h("p", { class: "muted small" }, "The planner keeps what is done and plans what is left. It re-plans on its own up to " + c.max_rounds + " times; this one is yours."),
    note,
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/epics/" + id + "/replan", { note: note.value }), "Re-planning") }, "Re-plan"),
      h("button", { onclick: act(() => api("POST", "/api/epics/" + id + "/stop", {}), "Stopped") }, "Stop the epic")));
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", {}, "Epic #" + e.id + " " + e.goal), h("span", {}, e.archived && h("span", { class: "pill", style: "margin-right:6px" }, "archived"), pill(c.status))),
    h("div", { class: "banner" + (c.status === "stuck" ? " warn" : "") },
      e.proposal && e.proposal.kind === "replan" ? (e.proposal.goal_change ? "You changed or added to the goal, so the plan was built on: what is there stays, with new steps for the change. Approve it to go on; until then the steps carry on as they were." : "A step could not be done, so the rest was re-planned. Approve the new steps to go on.") : EPIC_STATUS[c.status] || c.status,
      c.status === "stuck" && lastStuck ? " " + lastStuck.text : ""),
    approvals.length + waiting.length > 0 && h("div", { class: "epic-waiting" },
      h("h2", {}, "Waiting for you", h("span", { class: "h2-note" }, "answer here, or open the step")),
      approvals.map(approvalCard),
      waiting.map((t) => homeWaiting(t, splitOpts))),
    goalCard(c),
    c.setup && e.proposal && e.proposal.kind !== "replan" && await epicSetup(c, byId, picks),
    e.proposal && (e.proposal.kind === "replan" ? replanReview(c) : planReview(c, picks)),
    c.status === "stuck" && replanBox,
    c.total > 0 && h("div", { class: "card" },
      h("div", { class: "row spread small" }, h("span", {}, c.done + " of " + c.total + " steps done"),
        h("span", {}, c.requirements.filter((r) => r.met).length + " of " + c.requirements.length + " requirements met")),
      h("div", { class: "bar light" }, h("div", { style: "width:" + pct + "%" }))),
    e.assumptions.length > 0 && !e.proposal && h("div", { class: "card" },
      h("h3", {}, "Decided for this epic"),
      h("ul", { class: "small" }, e.assumptions.map((q) => h("li", {}, q.q + " ", h("strong", {}, q.answer || q.assume), q.answer ? "" : h("span", { class: "muted" }, " (assumed)"))))),
    c.setup && !(e.proposal && e.proposal.kind !== "replan") && (c.total > 0 || c.status === "planning") && await epicSetup(c, byId, picks),
    !e.proposal && h("h2", {}, "Requirements"),
    !e.proposal && (c.requirements.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, ""), h("th", {}, "Requirement"), h("th", {}, "Covered by")),
      c.requirements.map((r) => h("tr", {},
        h("td", {}, r.met ? h("span", { class: "pill done" }, "met") : h("span", { class: "pill" }, "open")),
        h("td", {}, h("strong", {}, r.id + " "), r.text),
        h("td", {}, r.tasks.map((t) => h("a", { href: "#/tasks/" + t, style: "margin-right:8px" }, "#" + t + (byId[t] && byId[t].status === "done" ? " ✓" : "")))))))
      ) : empty(c.status === "planning" ? "The plan is being written. Requirements appear once it covers every part of the goal." : "No requirements.")),
    h("h2", {}, "Steps"),
    epicSteps(c, byId),
    c.log.length > 0 && h("h2", {}, "What happened"),
    c.log.length > 0 && h("div", { class: "card epic-log" }, [...c.log].reverse().map((l) =>
      h("div", { class: "row small" }, h("span", { class: "muted", style: "min-width:90px" }, ago(l.at)), h("span", { class: "pill " + logPill(l.kind) }, l.kind), h("span", { class: "grow" }, l.text)))),
    live && c.status !== "stuck" && !e.proposal && c.total > 0 && h("details", { class: "card" },
      h("summary", {}, "Re-plan or stop"), replanBox),
    c.status !== "planning" && tasksMdCard(id),
    epicRemoveCard(c));
}

// Archive (stop it and hide it from the list) or delete it for good.
function epicRemoveCard(c) {
  const e = c.epic;
  const id = e.id;
  const steps = c.tasks.length;
  const running = c.tasks.filter((t) => t.status === "running" || t.status === "checking").length;
  const files = h("input", { type: "checkbox" });
  const own = c.setup && c.setup.kind === "own";
  const confirmBox = h("input", { "data-keep": "epic-del-" + id, placeholder: "Type delete to confirm", style: "max-width:220px" });
  return h("details", { class: "card" },
    h("summary", {}, e.archived ? "Archived · bring back or delete" : "Archive or delete"),
    h("div", { class: "row", style: "margin-top:8px;flex-wrap:wrap;gap:10px;align-items:flex-start" },
      h("div", { class: "grow" },
        h("h3", { style: "margin-top:0" }, e.archived ? "Bring it back" : "Archive"),
        h("p", { class: "muted small" }, e.archived ? "It shows in the epics list again. It stays stopped; re-plan it to carry on."
          : "Stops it if it is still going (steps not started are cancelled" + (running ? ", and the " + running + " running now " + (running === 1 ? "is" : "are") + " stopped" : "") + ") and hides it from the list. Nothing is deleted; Show archived finds it."),
        h("button", { onclick: act(() => api("POST", "/api/epics/" + id + "/archive", { on: !e.archived }), e.archived ? "Back in the list" : "Archived") }, e.archived ? "Unarchive" : "Archive")),
      h("div", { class: "grow" },
        h("h3", { style: "margin-top:0" }, "Delete"),
        h("p", { class: "muted small" }, "Deletes the epic and its " + steps + " task" + (steps === 1 ? "" : "s") + " with their conversations and approvals, for good. "
          + (running ? "The " + running + " running now " + (running === 1 ? "is" : "are") + " stopped. " : "") + "Its containers are removed. Cost records stay."),
        h("label", { class: "row small", style: "gap:6px;margin:0 0 8px" }, files,
          own ? "Also delete its folder and the steps' scratch folders (" + (c.setup.folder || "") + ")" : "Also delete the steps' scratch folders"),
        !own && c.setup && c.setup.folder && h("p", { class: "muted small" }, "Its folder (" + c.setup.folder + ") is yours or the project's, so it is never deleted."),
        h("div", { class: "row", style: "gap:8px" }, confirmBox,
          h("button", { class: "danger", onclick: act(async () => {
            if (confirmBox.value.trim().toLowerCase() !== "delete") throw new Error("Type delete in the box first.");
            const r = await api("POST", "/api/epics/" + id + "/delete", { remove_files: files.checked });
            location.hash = "#/epics";
            return r;
          }, (r) => "Deleted epic #" + r.epic + " and " + r.tasks + " tasks" + (r.kept.length ? "; kept " + r.kept.join(", ") : "")) }, "Delete epic")))));
}

// The epic's goal and notes, with Edit: a change is passed to the steps
// still to finish, and the rest is re-planned for you to approve.
const epicEditing = new Set();
function goalCard(c) {
  const e = c.epic;
  const editing = epicEditing.has(e.id);
  if (!editing) {
    // The quick way to change things: one sentence, and the plan grows.
    const firstPlan = e.proposal && e.proposal.kind === "plan";
    const more = h("textarea", { rows: 2, "data-keep": "epic-add-" + e.id, placeholder: "Add or change something, e.g. \"also export it as CSV\" or \"use euros, not dollars\"" });
    const revive = e.archived ? " It comes back from the archive." : e.stage === "stopped" || e.stage === "done" ? " The epic starts again for it." : "";
    return h("div", { class: "card" },
      h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "Goal"),
        h("button", { class: "small", onclick: () => { epicEditing.add(e.id); render(); } }, "Edit goal and notes")),
      h("p", { style: "margin:6px 0 0" }, e.goal),
      e.spec && h("pre", { style: "margin-top:8px" }, e.spec),
      h("div", { class: "epic-add", style: "margin-top:12px" },
        more,
        h("div", { class: "row", style: "margin-top:6px;gap:8px;align-items:center" },
          h("button", { class: "primary small", onclick: act(async () => {
            const r = await api("POST", "/api/epics/" + e.id + "/add", { text: more.value });
            more.value = "";
            return r;
          }, (r) => r.change.then === "told" ? "Added; the planner still writing was told" : "Added; planning the new steps") }, firstPlan ? "Add to the plan" : "Add to the epic"),
          h("span", { class: "muted small grow" }, "Nothing is thrown away: done and planned steps stay, the steps still to run are told, and only new steps are planned for it. You approve them first." + revive))));
  }
  const goal = h("textarea", { rows: 3, "data-keep": "epic-goal-" + e.id, "aria-label": "Goal" });
  goal.value = e.goal;
  const spec = h("textarea", { rows: 5, "data-keep": "epic-spec-" + e.id, "aria-label": "Notes", placeholder: "Notes and instructions for every step (optional)" });
  spec.value = e.spec || "";
  const doneSteps = c.tasks.filter((t) => t.status === "done" && !["plan", "replan", "verify", "replaced"].includes(t.kind)).length;
  return h("div", { class: "card review-plan" },
    h("h3", { style: "margin-top:0" }, "Change the goal"),
    field("Goal", goal),
    h("div", { style: "margin-top:8px" }, field("Notes and instructions", spec)),
    h("p", { class: "muted small" },
      "Update plan tells the steps still to finish about the change (running ones read it at their next step), then has the planner re-plan the rest for the new goal",
      doneSteps ? ", keeping the " + doneSteps + " done step" + (doneSteps === 1 ? "" : "s") : "",
      ". You see what it would change and approve it before any step is added or dropped."),
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary", onclick: act(async () => {
        const r = await api("POST", "/api/epics/" + e.id + "/goal", { goal: goal.value, spec: spec.value });
        epicEditing.delete(e.id);
        return r;
      }, (r) => r.change.then === "told" ? "Saved; the planner still writing the plan was told" : "Saved; re-planning for the new goal") }, "Update plan"),
      h("button", { onclick: () => { epicEditing.delete(e.id); render(); } }, "Cancel")));
}

function logPill(kind) {
  return { done: "done", stuck: "failed", stopped: "cancelled", retry: "waiting", review: "attention", approved: "done", milestone: "done" }[kind] || "";
}

// One of the planner's questions: why it matters, the answer it planned on
// in a box you can change, and its likely answers as chips to click, each
// saying what it leads to.
function planQuestion(q, input) {
  const opts = (q.options || []).slice();
  if (q.assume && !opts.some((o) => o.answer.trim() === q.assume.trim())) opts.unshift({ answer: q.assume, leads_to: "" });
  const leads = h("div", { class: "muted small", style: "margin-top:4px" });
  const chips = h("div", { class: "q-chips" });
  const draw = () => {
    chips.textContent = "";
    const now = input.value.trim();
    for (const o of opts) {
      chips.append(h("button", { type: "button", class: o.answer.trim() === now ? "chosen" : null,
        onclick: () => { input.value = o.answer; draw(); } }, o.answer + (o.answer.trim() === q.assume.trim() ? " · planned on" : "")));
    }
    const match = opts.find((o) => o.answer.trim() === now);
    leads.textContent = match && match.leads_to ? "Leads to: " + match.leads_to : "";
  };
  input.addEventListener("input", draw);
  draw();
  return h("div", { class: "q-row" }, h("label", { style: "font-weight:600" }, q.q),
    q.why && h("div", { class: "muted small", style: "margin:-2px 0 4px" }, "Why it matters: " + q.why),
    input, opts.length > 1 && chips, leads);
}

// The plan waiting for approval: questions, requirements, steps.
function planReview(c, picks) {
  const p = c.epic.proposal.plan;
  const answers = p.questions.map((q, i) => h("input", { value: q.answer || q.assume, "aria-label": q.q, "data-keep": "plan-ans-" + c.epic.id + "-" + i }));
  const reqs = p.requirements.map((r) => h("input", { value: r.text, "aria-label": r.id, "data-keep": "plan-req-" + c.epic.id + "-" + r.id }));
  const note = h("textarea", { placeholder: "What should be different?" });
  return h("div", { class: "card review-plan" },
    h("h2", { style: "margin-top:0" }, "Approve the plan"),
    p.questions.length > 0 && h("div", {},
      h("h3", {}, "Questions"),
      h("p", { class: "muted small" }, "The planner assumed an answer to each. Change any that are wrong; every step is told the answers."),
      p.questions.map((q, i) => planQuestion(q, answers[i]))),
    h("h3", {}, "Requirements"),
    h("p", { class: "muted small" }, "What must be true when it is done. You can change the wording."),
    p.requirements.map((r, i) => h("div", { class: "row q-row" }, h("strong", { style: "min-width:32px" }, r.id), h("div", { class: "grow" }, reqs[i]))),
    h("h3", {}, "Steps"),
    plannedSteps(p),
    h("div", { class: "row", style: "margin-top:12px;flex-wrap:wrap" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/epics/" + c.epic.id + "/approve", {
        answers: answers.map((a) => a.value),
        requirements: p.requirements.map((r, i) => ({ id: r.id, text: reqs[i].value })),
        profiles: p.tasks.map((_, i) => (picks && picks[i] && picks[i].value) || null),
      }), "Approved; the steps are queued") }, "Approve and start")),
    h("details", { style: "margin-top:10px" }, h("summary", {}, "Ask for a different plan"),
      note,
      h("div", { class: "row", style: "margin-top:8px" },
        h("button", { onclick: act(() => api("POST", "/api/epics/" + c.epic.id + "/replan", { note: note.value }), "Asked for a new plan") }, "Write it again"))));
}

// A re-plan waiting for approval: why, and what it changes.
function replanReview(c) {
  const p = c.epic.proposal;
  const d = c.diff || { kept: [], dropped: [], added: [] };
  const list = (items, cls, label) => items.length > 0 && h("div", {},
    h("h3", {}, label), h("ul", { class: "diff-list" }, items.map((x) => h("li", { class: cls }, x))));
  return h("div", { class: "card review-plan" },
    h("h2", { style: "margin-top:0" }, d.goal_change ? "Approve the changes to the plan" : "Approve the re-plan"),
    p.reason && h("p", {}, "Why: " + p.reason),
    d.goal_change && (d.reqs_added.length + d.reqs_changed.length + d.reqs_dropped.length === 0
      ? h("p", { class: "muted small" }, "The requirements stay as they were.")
      : h("div", {},
        list(d.reqs_added, "added", "New requirements"),
        list(d.reqs_changed, "kept", "Reworded requirements"),
        list(d.reqs_dropped, "dropped", "Requirements dropped"))),
    list(d.kept, "kept", d.goal_change ? "Kept (done or still to do)" : "Kept (done)"),
    list(d.dropped, "dropped", "Dropped"),
    (d.stops || []).length > 0 && h("p", { class: "bad-text small" }, "Approving stops " + d.stops.join(", ") + ", which is still running."),
    list(d.added, "added", "New steps"),
    h("div", { class: "row", style: "margin-top:12px" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/epics/" + c.epic.id + "/approve", {}), "Approved; the new steps are queued") }, "Approve the re-plan"),
      h("button", { onclick: act(() => api("POST", "/api/epics/" + c.epic.id + "/stop", {}), "Stopped") }, "Stop the epic")));
}

// Planned steps (not made yet), by milestone, with what each waits for.
function plannedSteps(p) {
  const rows = p.tasks.map((t, i) => {
    const after = t.after === null || t.after === undefined ? (i ? [i] : []) : t.after;
    // A step that needs nothing in its own milestone waits for the one before.
    const m = t.milestone;
    const prevM = m ? Math.max(0, ...p.tasks.slice(0, i).map((x) => x.milestone || 0).filter((x) => x < m)) : 0;
    const inSame = after.some((n) => p.tasks[n - 1] && p.tasks[n - 1].milestone === m);
    const lane = m && prevM && !inSame ? "when milestone " + prevM + " is done"
      : after.length === 0 ? (i ? "starts with the others" : "first")
      : "after " + after.join(" and ");
    return h("div", { class: "step-row" },
      h("span", { class: "step-n" }, i + 1),
      h("div", { class: "grow" }, h("div", {}, t.title), h("div", { class: "muted small" }, [t.role && (t.role === "you" ? "for you" : "role " + t.role), "covers " + t.covers.join(", "), lane].filter(Boolean).join(" · "))));
  });
  if (!p.milestones.length) return h("div", {}, rows);
  return h("div", {}, p.milestones.map((m, mi) => h("div", { class: "milestone" },
    h("div", { class: "milestone-head" }, "Milestone " + (mi + 1) + ": " + m),
    rows.filter((_, i) => p.tasks[i].milestone === mi + 1))));
}

// The epic's tasks, by milestone, with lanes and helpers marked.
function epicSteps(c, byId) {
  const ms = c.epic.milestones;
  const helper = { plan: "writes the plan", replan: "re-plans the rest", verify: "checks the results", replaced: "replaced by a re-plan" };
  const outline = c.outline || {};
  // Child steps sit under the step they were split from, numbered 1.2.1.
  const kids = {};
  for (const t of c.tasks) if (t.parent_id && byId[t.parent_id]) (kids[t.parent_id] = kids[t.parent_id] || []).push(t);
  for (const k of Object.values(kids)) k.sort((a, b) => a.id - b.id);
  const card = (t) => {
    const children = kids[t.id] || [];
    const waits = [t.after_task, ...(t.wait_for || [])].filter((x) => x && byId[x] && !["plan", "replan"].includes(byId[x].kind) && byId[x].parent_id !== t.id);
    const num = outline[t.id];
    const childDone = children.filter((k) => k.status === "done").length;
    return h("div", { class: "step-node" },
      h("div", { class: "card clickable" + (t.kind === "replaced" ? " faded" : ""), onclick: () => (location.hash = "#/tasks/" + t.id) },
        h("div", { class: "row spread" }, h("h3", {}, num && h("span", { class: "outline-num" }, num), "#" + t.id + " " + t.title), pill(t.kind === "replaced" ? "replaced" : t.status)),
        h("div", { class: "muted small" }, [helper[t.kind] || (t.role && "role " + t.role), t.backend === "you" && "for you", t.covers.length && "covers " + t.covers.join(", "),
          children.length && "split into " + children.length + " steps, " + childDone + " done; finishes up after them",
          waits.length > 1 ? "waits for " + waits.map((x) => "#" + x).join(", ") : "", t.retries ? "tried again" : ""].filter(Boolean).join(" · "))),
      children.length ? h("div", { class: "step-kids" }, children.map(card)) : "");
  };
  const top = c.tasks.filter((t) => !t.parent_id || !byId[t.parent_id]);
  if (!ms.length) return h("div", {}, top.map(card));
  const inM = (m) => top.filter((t) => t.milestone === m);
  const others = top.filter((t) => t.milestone === null || t.milestone === undefined || t.milestone < 0 || t.milestone >= ms.length);
  return h("div", {},
    others.filter((t) => t.kind === "plan").map(card),
    ms.map((name, m) => {
      const steps = inM(m);
      const live = c.tasks.filter((t) => t.milestone === m && t.kind !== "replaced" && !(kids[t.id] || []).length);
      const done = live.length > 0 && live.every((t) => t.status === "done");
      return h("div", { class: "milestone" },
        h("div", { class: "milestone-head row spread" }, h("span", {}, "Milestone " + (m + 1) + ": " + name), done ? pill("done") : h("span", { class: "muted small" }, live.filter((t) => t.status === "done").length + " of " + live.length + " done")),
        steps.map(card));
    }),
    others.filter((t) => t.kind !== "plan").map(card));
}

// Where an epic's tasks work and what each one may do: shown while you
// look over the plan too, with a Freedom pick per step.
async function epicSetup(c, byId, picks) {
  const s = c.setup;
  const id = c.epic.id;
  const KIND = {
    own: "a folder of its own, shared by every step",
    folder: "a folder on this PC, shared by every step",
    project: "the project's folder",
    scratch: "",
  };
  const folder = s.folder
    ? [h("code", {}, s.folder), " ", s.git ? h("span", { class: "pill done" }, "git repo") : h("span", { class: "pill" }, KIND[s.kind] || "folder"),
      " ", h("button", { class: "small", onclick: act(() => api("POST", "/api/epics/" + id + "/open", {}), (r) => "Opened " + r.folder) }, "Open folder"), " ", h("button", { class: "small", onclick: () => (location.hash = "#/codelog/" + id) }, "Commit log")]
    : [h("button", { class: "small", style: "margin-right:8px", onclick: () => (location.hash = "#/codelog/" + id) }, "Commit log"), h("span", { class: "muted" }, "No folder: each step works in a scratch folder only it sees, so later steps can't open earlier files. Steps can ask you for space, or pick a folder below.")];
  const note = s.git ? "Each step works on its own branch, in its own copy of the repo." : s.folder ? "Steps change files in this folder directly; later steps see what earlier ones wrote." : "";
  const python = s.python === "off" ? "off for this epic"
    : s.container ? s.container + (s.python ? " (" + s.python + " profile)" : "") + ", started when a step needs it and stopped when idle"
    : s.git ? "a container per step, each on its own copy" : "a container per step";
  // Change where it works (steps that already started keep their folder).
  const change = h("details", { class: "space-change" }, h("summary", {}, "Change where it works"));
  change.addEventListener("toggle", async () => {
    if (!change.open || change.dataset.ready) return;
    change.dataset.ready = "1";
    const now = s.kind === "scratch" ? "project" : s.kind;
    const ch = await spaceChooser(now, s.kind === "folder" ? s.folder : "", s.python, s.project_folder);
    change.append(ch.el, h("p", { class: "muted small" }, "Steps that already started keep the folder they have."),
      h("button", { class: "primary small", onclick: act(() => api("POST", "/api/epics/" + id + "/space", ch.value()), "Saved where it works") }, "Save"));
  });
  const profileSelect = (now, onchange) => h("select", { class: "small", onchange },
    s.profiles.map((p) => h("option", { value: p, selected: p === now ? "selected" : null }, p)));
  const t = (r) => r.tools || {};
  const toolCells = (tools) => ["files", "commands", "git", "web", "python"].map((k) => h("td", { class: tools[k] === "off" ? "muted" : "" }, tools[k] || "?"));
  const head = (first) => h("tr", {}, [first, "Role", "Freedom", "Branch", "Files", "Commands", "Git", "Web", "Python"].map((x) => h("th", {}, x)));
  let table;
  if (c.epic.proposal && c.epic.proposal.kind !== "replan" && s.planned.length) {
    // The plan waiting for approval: pick each step's freedom first.
    table = h("table", { class: "small" }, head("Step"),
      s.planned.map((r, i) => {
        const tools = r.tools || {};
        let pick = "";
        if (!r.you) {
          const sel = profileSelect(tools.profile, null);
          picks[i] = { get value() { return sel.value === tools.profile ? null : sel.value; } };
          pick = sel;
        }
        return h("tr", {},
          h("td", {}, i + 1),
          h("td", {}, r.you ? "you" : (r.role || "none")),
          h("td", {}, pick || h("span", { class: "muted" }, "you")),
          h("td", {}, s.git ? h("span", { class: "muted" }, "its own, when it starts") : h("span", { class: "muted" }, "none")),
          r.you ? ["", "", "", "", ""].map(() => h("td", { class: "muted" }, "")) : toolCells(tools));
      }));
  } else {
    const rows = s.tasks.filter((r) => byId[r.task] && !["plan", "replan", "verify", "replaced"].includes(byId[r.task].kind));
    table = rows.length ? h("table", { class: "small" }, head("Task"),
      rows.map((r) => {
        const you = byId[r.task].backend === "you";
        const freedom = you ? h("span", { class: "muted" }, "you")
          : r.can_change ? profileSelect(t(r).profile, (ev) => act(() => api("POST", "/api/tasks/" + r.task + "/profile", { profile: ev.target.value }), "Saved; it uses " + ev.target.value + " when it starts")(ev))
          : h("span", {}, t(r).profile || "?");
        return h("tr", {},
          h("td", {}, h("a", { href: "#/tasks/" + r.task }, "#" + r.task)),
          h("td", {}, you ? "you" : (r.role || "none")),
          h("td", {}, freedom),
          h("td", {}, r.branch ? h("code", {}, r.branch) : h("span", { class: "muted" }, "none"), r.branch_planned && h("div", { class: "muted" }, "when it starts")),
          toolCells(t(r)));
      })) : null;
  }
  return h("div", { class: "card setup" },
    h("div", { class: "row spread" }, h("h3", {}, "Setup"), h("span", { class: "muted small" }, "Project " + (s.project || "?"))),
    h("div", { class: "row small", style: "gap:6px;flex-wrap:wrap" }, h("span", {}, "Folder:"), ...folder),
    note && h("p", { class: "muted small" }, note),
    h("div", { class: "row small", style: "gap:6px;flex-wrap:wrap;margin-top:4px" }, h("span", {}, "Python:"), h("span", {}, python)),
    change,
    await epicModels(c),
    h("p", { class: "muted small" }, "Freedom is what a step may do: its permission profile, from its role unless you pick another. It can be changed until the step starts."),
    table ? h("div", { class: "table-wrap" }, table) : h("p", { class: "muted small" }, "Steps appear here once the plan is written."));
}

// The models an epic may use: any, or only the ones you tick, a model per
// role, local only, and Two minds on its steps.
async function epicModels(c) {
  const id = c.epic.id;
  const lock = c.epic.models || { only: [], roles: {}, local_only: false, minds: false };
  const names = (await modelOptions()).slice(1).map(([v]) => v);
  let twins = {};
  try { twins = (await api("GET", "/api/variety/twins")).twins || {}; } catch (e) { if (e instanceof NeedToken) throw e; }
  const locked = h("input", { type: "checkbox", checked: lock.only.length > 0 || Object.keys(lock.roles).length > 0 });
  const ticks = names.map((n) => ({ n, box: h("input", { type: "checkbox", checked: lock.only.includes(n) }) }));
  const roles = [...new Set((c.setup.planned || []).concat(c.setup.tasks || []).map((r) => r.role).filter(Boolean))];
  const rolePicks = roles.map((r) => ({ r, sel: select([["", "any of the ticked models"], ...names.map((n) => [n, n])], lock.roles[r] || "", { class: "small", style: "width:auto" }) }));
  const local = h("input", { type: "checkbox", checked: lock.local_only });
  const minds = h("input", { type: "checkbox", checked: lock.minds });
  const warn = h("div", { class: "muted small" });
  const check = () => {
    const on = ticks.filter((t) => t.box.checked).map((t) => t.n);
    const pairs = [];
    on.forEach((a, i) => on.slice(i + 1).forEach((b) => { if ((twins[a] || []).includes(b)) pairs.push(a + " and " + b); }));
    warn.textContent = pairs.length ? "Near twins on the variety map: " + pairs.join("; ") + ". They tend to make the same mistakes, so Two minds and reviews gain little from both." : "";
  };
  ticks.forEach((t) => t.box.addEventListener("change", check));
  check();
  const describe = () => {
    const bits = [];
    if (lock.only.length) bits.push("only " + lock.only.join(", "));
    Object.entries(lock.roles).forEach(([r, m]) => bits.push(r + " uses " + m));
    if (lock.local_only) bits.push("local models only");
    if (lock.minds) bits.push("Two minds on its steps");
    return bits.length ? bits.join("; ") : "any model (Forge picks the best for each step)";
  };
  return h("details", { class: "space-change" },
    h("summary", {}, "Models: " + describe()),
    h("label", { class: "row small" }, locked, "Only use the models I tick"),
    h("div", { class: "row small", style: "flex-wrap:wrap;gap:4px 14px;margin:4px 0 8px 22px" },
      ticks.map((t) => h("label", { class: "row", style: "gap:4px;margin:0" }, t.box, t.n))),
    warn,
    rolePicks.length > 0 && h("div", { class: "small" }, h("div", { class: "muted" }, "A model for a role:"),
      rolePicks.map((p) => h("div", { class: "row", style: "gap:8px;margin:2px 0" }, h("span", { style: "min-width:90px" }, p.r), p.sel))),
    h("label", { class: "row small" }, local, "Local models only: never Claude or Gemini, even when a step is stuck"),
    h("label", { class: "row small" }, minds, "Two minds on its steps: two different models answer each step, then a merge"),
    h("p", { class: "muted small" }, "Retries move to the next ticked model, not outside the list. A step whose model is outside the list uses one in it. Steps already running keep their model."),
    h("button", { class: "primary small", onclick: act(() => api("POST", "/api/epics/" + id + "/models", {
      only: locked.checked ? ticks.filter((t) => t.box.checked).map((t) => t.n) : [],
      roles: locked.checked ? Object.fromEntries(rolePicks.filter((p) => p.sel.value).map((p) => [p.r, p.sel.value])) : {},
      local_only: local.checked, minds: minds.checked,
    }), "Saved the epic's models") }, "Save"));
}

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
      document.getElementById("diag").replaceChildren(h("div", { class: "card" },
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
  el.replaceChildren(
    meter("CPU", Math.round(r.cpu_percent) + "%", r.cpu_percent),
    meter("RAM", gb(r.ram_used_mb) + "/" + gb(r.ram_total_mb) + " GB", r.ram_total_mb ? (100 * r.ram_used_mb) / r.ram_total_mb : 0),
    meter("Network", "↓" + rate(r.net_down_kbps) + " ↑" + rate(r.net_up_kbps), null));
}

// A line chart on a canvas. `series` is [{label, color, values}]; nulls are gaps.
// opts: { legend: "peak" to show each line's highest value instead of its
// last, labels: [left, right] under the graph }. A series with dash: true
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
  });
  return h("div", {}, canvas, legend);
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
    usageCache = { range: usageRange, got: Date.now(), data: (await api("GET", "/api/resources/history?range=" + usageRange)).over };
  }
  const o = usageCache.data;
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
      pk.gpu && card("GPU busy", chart([{ label: "Peak", color: COLORS.b, values: line("gpu_max") }, { label: "Average", color: COLORS.b, dash: true, values: line("gpu_avg") }], 100, pct, { legend: "peak", labels })),
      card("Network", chart([{ label: "Down", color: COLORS.b, values: line("down_max_kbps") }, { label: "Up", color: COLORS.d, values: line("up_max_kbps") }], 0, rate, { legend: "peak", labels })),
      card("Tasks running", chart([{ label: "Most at once", color: COLORS.c, values: line("tasks") }], 2, (v) => String(Math.round(v)), { legend: "peak", labels }))),
    h("h3", {}, "Busiest hours of the day"),
    h("p", { class: "muted small" }, "The average for each hour of the day over the " + USAGE_RANGES.find((r) => r[0] === usageRange)[1] + ", in your time. Darker is busier; point at a square for the number."),
    h("div", { class: "card hours" },
      h("div", { class: "hour-row" }, h("span", { class: "hour-label" }), hours.map((x) => h("span", { class: "hour-cell head small muted" }, x.hour % 3 === 0 ? String(x.hour) : ""))),
      strip("CPU", "cpu", 100, pct),
      strip("GPU", "gpu", 100, pct),
      strip("RAM", "ram_mb", o.ram_total_mb, (v) => gb(v) + " GB"),
      strip("VRAM", "vram_mb", o.vram_total_mb, (v) => gb(v) + " GB")));
}

async function system() {
  const [d, spend, aside] = await Promise.all([api("GET", "/api/resources"), api("GET", "/api/spend"), api("GET", "/api/step-aside")]);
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
    h("p", { class: "muted" }, "What this PC is doing now, over the last ten minutes and over up to 30 days (with its peaks and busiest hours), what Forge itself uses, and the limits Forge keeps to. A task waits rather than start when starting it would cross a limit."),
    h("div", { class: "grid tiles" },
      tile("CPU, whole PC", Math.round(r.cpu_percent) + "%", "Forge " + r.forge.cpu_percent.toFixed(1) + "% · models " + r.model_server.cpu_percent.toFixed(1) + "%"),
      tile("RAM, whole PC", gb(r.ram_used_mb) + " / " + gb(r.ram_total_mb) + " GB", "Forge " + mb(r.forge.ram_mb) + " · models " + mb(r.model_server.ram_mb)),
      g ? tile("VRAM, " + g.name.replace("NVIDIA GeForce ", ""), gb(g.vram_used_mb) + " / " + gb(g.vram_total_mb) + " GB",
        [g.util_percent !== null && g.util_percent !== undefined && "busy " + g.util_percent + "%", g.temperature_c && g.temperature_c + " °C", g.power_w && Math.round(g.power_w) + " W"].filter(Boolean).join(" · "))
        : tile("GPU", "No reading", "No NVIDIA GPU was found"),
      tile("Network, whole PC", "↓ " + rate(r.net_down_kbps), "↑ " + rate(r.net_up_kbps)),
      tile("Cloud spend this month", "$" + spend.summary.month_usd.toFixed(2) + " / $" + spend.summary.monthly_cap_usd.toFixed(0),
        spend.backend ? "today $" + spend.summary.today_usd.toFixed(2) + " · at most $" + spend.summary.task_cap_usd.toFixed(2) + " a task" : "no cloud backend set"),
      tile("Free disk", r.disk_free_mb === null || r.disk_free_mb === undefined ? "–" : gb(r.disk_free_mb) + " GB", "where Forge keeps its data")),
    aside.now && h("div", { class: "banner aside", style: "margin-top:12px" }, "Forge is stepping aside: " + aside.now + "."),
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

function stepAsideTable(aside) {
  const list = aside.list || [];
  const save = (next) => act(() => api("POST", "/api/step-aside", { list: next }), "Saved");
  const listed = (name) => list.concat(aside.from_config || []).some((n) => n.toLowerCase() === name.toLowerCase());
  const o = aside.others;
  const add = h("input", { "data-keep": "aside-add", placeholder: "A program's name, e.g. obs64 or Resolve" });
  return h("div", {},
    o && h("div", { class: "muted small", style: "margin-bottom:6px" },
      "All other programs: CPU " + o.cpu_percent.toFixed(0) + "% · RAM " + mb(o.ram_mb) + (o.vram_mb != null ? " · VRAM " + mb(o.vram_mb) : "") + (o.fullscreen ? " · " + o.fullscreen + " is open" : "")),
    o && o.top.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Program"), h("th", { class: "num" }, "CPU"), h("th", { class: "num" }, "RAM"), h("th", { class: "num" }, "VRAM"), h("th", {}, "")),
      o.top.map((a) => h("tr", {},
        h("td", {}, a.name, a.processes > 1 ? h("span", { class: "muted small" }, " ×" + a.processes) : ""),
        h("td", { class: "num" }, a.cpu_percent.toFixed(1) + "%"), h("td", { class: "num" }, mb(a.ram_mb)), h("td", { class: "num" }, mb(a.vram_mb)),
        h("td", {}, listed(a.name) ? h("span", { class: "pill active" }, "steps aside") :
          h("button", { class: "small", onclick: save(list.concat([a.name])) }, "Always step aside"))))))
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

// ---------- Memory ----------

let memoryQuery = "";
// ---------- Docs library ----------

// Packs ready to search, for the ask box.
async function readyDocs() {
  try { return (await api("GET", "/api/docs")).packs.filter((p) => p.state === "ready"); }
  catch (e) { if (e instanceof NeedToken) throw e; return []; }
}

let docsTimer = null;
let docsSearch = { q: "", hits: null };
async function docsPage() {
  const d = await api("GET", "/api/docs");
  clearTimeout(docsTimer);
  if (d.packs.some((p) => p.state === "building")) docsTimer = setTimeout(() => view.name === "docs" && render(), 1500);
  const name = h("input", { "data-keep": "doc-name", placeholder: "Name, e.g. Our API notes" });
  const sources = h("textarea", { "data-keep": "doc-sources", rows: 3, placeholder: "Folders, files or links, one per line\ne.g. D:\\Docs\\python-notes or https://docs.example.com/guide/" });
  const site = h("input", { type: "checkbox", id: "doc-site" });
  const q = h("input", { "data-keep": "doc-q", placeholder: "Try a search, e.g. read a csv file", value: docsSearch.q });
  const runSearch = act(async () => {
    if (!q.value.trim()) throw new Error("Type what to look for.");
    docsSearch = { q: q.value, hits: await api("GET", "/api/docs/search?q=" + encodeURIComponent(q.value)) };
  });
  q.addEventListener("keydown", (e) => { if (e.key === "Enter") runSearch(e); });
  const notAdded = d.catalog.filter((c) => !c.added);
  return h("div", {},
    h("h1", {}, "Docs library"),
    h("p", { class: "muted", style: "margin-top:-8px;max-width:760px" },
      "Reference docs your models can look things up in while they work, such as the Python guide for Python tasks. ",
      "Each pack is indexed on this PC; a task searches it with search_docs and cites the section it used, instead of having the docs pasted in. ",
      "Packs made from your own files stay private: cloud models don't search them."),
    d.packs.length ? d.packs.map((p) => docPackCard(p, d)) : empty("No doc packs yet. Add a ready-made one below, or your own folder."),
    notAdded.length ? h("div", {}, h("h2", {}, "Ready-made"),
      h("div", { class: "grid" }, notAdded.map((c) => h("div", { class: "card" },
        h("h3", {}, c.name),
        h("p", { class: "muted small", style: "margin:4px 0 10px" }, c.description),
        h("div", { class: "row spread" },
          h("span", { class: "muted small" }, "Fetched once from " + new URL(c.url).host + (c.roles.length ? " · used by the " + c.roles.join(", ") + " role" : "")),
          h("button", { class: "primary small", onclick: act(() => api("POST", "/api/docs/catalog/" + c.slug), "Fetching " + c.name) }, "Add")))))) : null,
    h("h2", {}, "Add your own"),
    h("div", { class: "card" },
      h("div", { class: "row" }, h("div", { class: "grow" }, field("Name", name))),
      h("div", { style: "margin-top:8px" }, field("From", sources)),
      h("div", { class: "row spread", style: "margin-top:8px" },
        h("label", { class: "row small", for: "doc-site", style: "gap:6px" }, site, "For links: also fetch the pages under each one (a whole docs site)"),
        h("button", { class: "primary", onclick: act(async () => {
          const list = sources.value.split("\n").map((x) => x.trim()).filter(Boolean);
          if (!name.value.trim() || !list.length) throw new Error("Give it a name and at least one folder, file or link.");
          const r = await api("POST", "/api/docs", { name: name.value, sources: list, whole_site: site.checked });
          name.value = ""; sources.value = "";
          return r;
        }, (r) => "Building " + r.name) }, "Add and build")),
      h("p", { class: "muted small", style: "margin-bottom:0" }, "Reads Markdown, text, reStructuredText, HTML and PDF files. Build again after the files change.")),
    d.packs.some((p) => p.state === "ready") && h("div", {},
      h("h2", {}, "Try a search"),
      h("div", { class: "card" },
        h("div", { class: "row" }, h("div", { class: "grow" }, q), h("button", { onclick: runSearch }, "Search")),
        docsSearch.hits && (docsSearch.hits.length ? h("div", { class: "doc-hits" }, docsSearch.hits.map((x) => h("div", { class: "doc-hit" },
          h("div", { class: "row spread" }, h("strong", {}, x.place), h("code", { class: "small" }, x.ref)),
          h("div", { class: "muted small path" }, x.location),
          h("div", { class: "small doc-text" }, x.text.length > 500 ? x.text.slice(0, 500) + "…" : x.text))))
          : h("p", { class: "muted" }, "Nothing matched. Try a module or function name.")))));
}

function docPackCard(p, d) {
  const used = p.used_for;
  const state = p.state === "building" ? h("span", { class: "pill running" }, "building") : p.state === "ready" ? pill("ready") : p.state === "failed" ? pill("failed") : h("span", { class: "pill" }, "not built");
  const toggle = (label, on, change) => h("button", { class: "small chip-toggle" + (on ? " on" : ""), onclick: act(change) }, label);
  const save = (all, projects, roles) => api("POST", "/api/docs/" + p.slug + "/links", { all, projects, roles });
  const flip = (list, x) => list.includes(x) ? list.filter((y) => y !== x) : [...list, x];
  return h("div", { class: "card doc-pack" },
    h("div", { class: "row spread" },
      h("div", {}, h("h3", { style: "display:inline" }, p.name), " ", h("code", { class: "small muted" }, p.slug), p.private ? h("span", { class: "pill private", style: "margin-left:8px" }, "private") : null),
      state),
    p.description && h("div", { class: "muted small" }, p.description),
    h("div", { class: "small", style: "margin-top:6px" },
      p.state === "building" ? h("span", { class: "muted" }, (p.progress || "starting") + "…")
      : p.state === "failed" ? h("span", { class: "bad" }, p.error || "The build failed.")
      : p.sections ? h("span", { class: "muted" }, p.documents + " document" + (p.documents === 1 ? "" : "s") + " · " + p.sections + " sections · built " + ago(p.built_at) + (p.skipped.length ? " · " + p.skipped.length + " skipped" : "")) : null),
    h("div", { class: "muted small path" }, p.sources.map((x) => (x.kind === "site" ? "site: " : "") + x.location).join(" · ")),
    h("div", { class: "used-for" },
      h("span", { class: "muted small" }, "Used for"),
      toggle("Every task", used.all, () => save(!used.all, used.projects, used.roles)),
      d.projects.map((pr) => toggle("Project " + pr, used.projects.includes(pr), () => save(used.all, flip(used.projects, pr), used.roles))),
      d.roles.map((r) => toggle("@" + r, used.roles.includes(r), () => save(used.all, used.projects, flip(used.roles, r)))),
      !used.all && !used.projects.length && !used.roles.length && h("span", { class: "muted small" }, "Only tasks that pick it on the ask box.")),
    p.state !== "building" && h("div", { class: "row", style: "margin-top:10px" },
      h("button", { class: "small", onclick: act(() => api("POST", "/api/docs/" + p.slug + "/build"), "Building " + p.name) }, p.state === "ready" ? "Build again" : "Build"),
      h("button", { class: "small danger", onclick: act(async () => {
        if (!confirm("Remove " + p.name + " and its index? Your own files are not touched.")) throw new Error("Kept.");
        return api("DELETE", "/api/docs/" + p.slug);
      }, "Removed") }, "Remove")));
}

async function memory() {
  const d = await api("GET", "/api/memory" + (memoryQuery ? "?q=" + encodeURIComponent(memoryQuery) : ""));
  const pending = d.facts.filter((f) => f.status === "pending");
  const suggested = d.facts.filter((f) => f.status !== "pending" && (f.tags || []).includes("suggest-archive"));
  const active = d.facts.filter((f) => f.status !== "pending" && !(f.tags || []).includes("suggest-archive"));
  const search = h("input", { value: memoryQuery, placeholder: "Search memory", "data-keep": "mem-q" });
  search.addEventListener("keydown", (e) => { if (e.key === "Enter") { memoryQuery = search.value.trim(); render(); } });
  const body = h("textarea", { "data-keep": "mem-new", placeholder: "Something Forge should remember, e.g. Builds run on the 5090 PC" });
  const kind = select([["fact", "Fact"], ["preference", "Preference"], ["user", "About you"], ["project", "Project"], ["reference", "Reference"]], "fact");
  const priv = select(PRIVACY, "", { "aria-label": "Who may use it", style: "width:auto" });
  const factCard = (f) => {
    const hist = h("div", { class: "fact-history" });
    const showHistory = async () => {
      if (hist.childNodes.length) { hist.replaceChildren(); return; }
      const r = await api("GET", `/api/memory/${f.id}/history`);
      hist.replaceChildren(r.versions.length
        ? h("div", {}, r.versions.map((v, i) => h("div", { class: "version-row" },
          h("div", { class: "grow" },
            h("div", { class: "muted small" }, ago(v.date) + " · " + v.message),
            v.body && h("div", { class: i === 0 || v.body === f.body ? "" : "old-text" }, v.body)),
          i > 0 && v.body && h("button", { onclick: act(() => api("POST", `/api/memory/${f.id}/restore`, { commit: v.commit }), "Brought back") }, "Bring back"))))
        : h("p", { class: "muted small" }, r.history ? "No saved versions yet." : "No history: install git and Forge keeps every change from then on."));
    };
    return h("div", { class: "card" + (f.status === "pending" ? " attention" : "") },
      f.replaces && f.replaces.length > 0 && h("div", { class: "merge" },
        h("div", { class: "muted small" }, "The gardener would merge these:"),
        f.replaces.map((o) => h("div", { class: "old-text" }, o.body)),
        h("div", { class: "muted small", style: "margin-top:6px" }, "into:")),
      h("div", {}, f.body),
      h("div", { class: "row spread", style: "margin-top:6px;flex-wrap:wrap" },
        h("span", { class: "muted small" },
          privacyPill(f.privacy), " ",
          [f.type, "from " + f.source, f.date, ...(f.tags || []).filter((t) => t !== "suggest-archive")].join(" · ")),
        h("div", { class: "row" },
          f.status === "pending" && h("button", { class: "primary", onclick: act(() => api("POST", `/api/memory/${f.id}/approve`), f.replaces ? "Merged; the old facts are archived" : "Approved") }, f.replaces ? "Approve merge" : "Approve"),
          f.status !== "pending" && (f.tags || []).includes("suggest-archive") && h("button", { onclick: act(() => api("POST", `/api/memory/${f.id}/keep`), "Kept") }, "Keep"),
          f.status !== "pending" && privacyPicker(f),
          d.history && h("button", { onclick: showHistory }, "History"),
          h("button", { onclick: act(() => api("POST", `/api/memory/${f.id}/archive`), "Archived") }, f.status === "pending" ? "Reject" : (f.tags || []).includes("suggest-archive") ? "Archive" : "Forget"))),
      hist);
  };
  return h("div", {},
    h("h1", {}, "Memory"),
    h("p", { class: "muted small" }, "Kept on this PC in ", h("code", {}, d.folder), ". Facts marked ", privacyPill("private"),
      " (facts about you, and any you choose) are used only by models on your own PCs and your other PCs that sync: never by other tools, and never in an export. ",
      privacyPill("local"), " facts never leave this PC at all. Cloud models never get memory."),
    h("div", { class: "row" }, h("div", { class: "grow" }, search),
      h("button", { onclick: () => { memoryQuery = search.value.trim(); render(); } }, "Search")),
    pending.length ? h("div", {}, h("h2", {}, "Waiting for your approval"), pending.map(factCard)) : "",
    suggested.length ? h("div", {}, h("h2", {}, "The gardener suggests archiving"), h("p", { class: "muted small" }, "A newer fact seems to replace these."), suggested.map(factCard)) : "",
    d.conflicts.length ? h("div", {}, h("h2", {}, "These facts disagree"),
      h("p", { class: "muted small" }, "The gardener found facts that can't both be true. Say which is right and the other is archived."),
      d.conflicts.map(conflictCard)) : "",
    d.stale.length ? h("div", {}, h("h2", {}, "May be out of date"),
      h("p", { class: "muted small" }, `Facts not confirmed in ${d.stale_days} days, or that name a file, folder or model that is gone. Nothing is archived unless you say so.`),
      d.stale.map(staleCard)) : "",
    d.suggested_rules.length ? h("div", {}, h("h2", {}, "Suggested rules"),
      h("p", { class: "muted small" }, "You made much the same correction on more than one task. As a rule, every task is told it from the start."),
      d.suggested_rules.map(ruleSuggestionCard)) : "",
    h("h2", {}, memoryQuery ? "Found" : "Remembered"),
    active.length ? active.map(factCard) : empty(memoryQuery ? "Nothing matches." : "Nothing yet."),
    h("h2", {}, "Add"),
    h("div", { class: "card" }, body,
      h("div", { class: "row", style: "margin-top:8px;flex-wrap:wrap" }, h("div", {}, kind),
        h("div", {}, priv),
        h("button", { class: "primary", onclick: act(async () => {
          const r = await api("POST", "/api/memory", { body: body.value, kind: kind.value, privacy: priv.value || undefined });
          body.value = "";
          return r;
        }, "Remembered") }, "Remember"))),
    h("h2", {}, "Export for Claude or another assistant"),
    exportCard(),
    h("h2", {}, "Other tools and PCs"),
    h("p", { class: "muted small" }, "Give a tool on another PC, or your other PC running Forge, its own key. Tools see shared facts only. Your other PCs sync shared and private facts, never facts kept to this PC. Remove a key and it stops working."),
    await memoryKeysCard(),
    h("h2", {}, "Who read your memory"),
    await memoryReadsCard(),
    h("h2", {}, "Recent changes"),
    d.history
      ? (d.changes.length ? h("div", { class: "card epic-log" }, d.changes.map((c) => h("div", { class: "row small" }, h("span", { class: "muted", style: "min-width:90px" }, ago(c.date)), h("span", { class: "grow" }, c.message)))) : empty("No changes yet."))
      : h("p", { class: "muted small" }, "Install git (git-scm.com) and Forge keeps every change to memory, so any fact can be brought back as it was."));
}

// Two or more facts that disagree: keep one, or say they are all right.
function conflictCard(c) {
  const settle = (keep) => act(() => api("POST", "/api/memory/settle", { conflict: c.id, keep }), keep ? "Kept; the other is archived" : "Kept both");
  return h("div", { class: "card attention" },
    h("strong", {}, c.question),
    c.facts.map((f) => h("div", { class: "row spread clash" },
      h("div", { class: "grow" }, f.body, h("div", { class: "muted small" }, [f.type, "from " + f.source, f.date].join(" · "))),
      h("button", { class: "small", onclick: settle(f.id) }, "This one is right"))),
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "small", onclick: settle(null) }, "Both are right")));
}

// A fact that may be out of date, with why.
function staleCard(s) {
  const f = s.fact;
  return h("div", { class: "card" },
    h("div", {}, f.body),
    h("div", { class: "muted small", style: "margin-top:4px" }, "⚠ " + s.why.join("; ") + " · " + [f.type, "from " + f.source, "written " + f.date, f.confirmed && "confirmed " + f.confirmed].filter(Boolean).join(" · ")),
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "small primary", title: "It is still true; don't ask again for " + 90 + " days", onclick: act(() => api("POST", `/api/memory/${f.id}/confirm`), "Confirmed") }, "Still true"),
      h("button", { class: "small", onclick: act(() => api("POST", `/api/memory/${f.id}/archive`), "Archived") }, "Archive")));
}

// A rule suggested from repeated corrections.
function ruleSuggestionCard(r) {
  const box = h("input", { value: r.text });
  const where = select([...(r.project ? [[r.project, "Tasks in " + r.project]] : []), ["", "Tasks in every project"]], r.project || "");
  return h("div", { class: "card" },
    h("div", { class: "muted small" }, "You said on " + r.tasks.map((t) => "task " + t).join(", ") + ":"),
    r.said.slice(0, 3).map((x) => h("div", { class: "said small" }, "“" + x + "”")),
    h("div", { style: "margin-top:8px" }, box),
    h("div", { class: "row", style: "margin-top:8px;flex-wrap:wrap" }, where,
      h("button", { class: "small primary", onclick: act(() => api("POST", "/api/rules", { text: box.value, project: where.value || null }), "Saved as a rule") }, "Save as rule"),
      h("button", { class: "small", onclick: act(() => api("POST", "/api/rules/suggestions/dismiss", { text: r.text }), "Won't suggest it again") }, "Not a rule")));
}

// See the export before saving it. No re-render here, so the preview stays.
const PRIVACY = [["", "Usual privacy"], ["shared", "Shared"], ["private", "Private"], ["local", "This PC only"]];

function privacyPill(p) {
  if (p === "private") return h("span", { class: "pill private", title: "Only models on your own PCs and your other PCs that sync; never other tools or exports" }, "private");
  if (p === "local") return h("span", { class: "pill private", title: "Only models on this PC: never synced, served or exported" }, "this PC only");
  return null;
}

function privacyPicker(f) {
  const sel = select(PRIVACY.slice(1), f.privacy, { "aria-label": "Who may use this fact", class: "small", style: "width:auto" });
  sel.addEventListener("change", act(() => api("POST", `/api/memory/${f.id}/privacy`, { privacy: sel.value }), "Saved"));
  return sel;
}

// A key made a moment ago, shown once.
let newMemoryKey = null;

async function memoryKeysCard() {
  let d;
  try { d = await api("GET", "/api/memory/keys"); } catch (e) { if (e instanceof NeedToken) throw e; return empty(e.message); }
  const name = h("input", { placeholder: "laptop-claude", "data-keep": "memkey-name" });
  const access = select([["read", "A tool: read shared facts"], ["read-write", "A tool: read, and add facts you approve"], ["pc", "My other PC running Forge: sync"]], "read", { "aria-label": "Access" });
  const where = location.origin.startsWith("http://127.") || location.origin.startsWith("http://localhost") ? "https://<this PC>.<your tailnet>.ts.net" : location.origin;
  const k = newMemoryKey;
  const s = d.last_sync;
  return h("div", { class: "card" },
    d.keys.length ? d.keys.map((x) => h("div", { class: "row spread tool-row" },
      h("div", {}, h("strong", {}, x.name), " ", h("span", { class: "pill" }, { read: "reads", "read-write": "reads and adds", pc: "syncs", metrics: "metrics only" }[x.access] || x.access),
        h("div", { class: "muted small" }, "Made " + ago(x.created_at) + " · " + (x.last_used_at ? "last used " + ago(x.last_used_at) : "not used yet"))),
      h("button", { class: "danger small", onclick: act(() => api("DELETE", "/api/memory/keys/" + encodeURIComponent(x.name)), "Removed; that key no longer works") }, "Remove")))
      : h("p", { class: "muted small" }, "No keys yet."),
    h("div", { class: "row", style: "margin-top:10px;flex-wrap:wrap" },
      h("div", { class: "grow" }, field("Who it is for", name)), h("div", { class: "grow" }, field("Access", access)),
      h("button", { style: "align-self:flex-end", onclick: act(async () => {
        newMemoryKey = await api("POST", "/api/memory/keys", { name: name.value, access: access.value });
        name.value = "";
      }, "Key made") }, "Make a key")),
    k && h("div", { style: "margin-top:10px" },
      h("div", { class: "small muted" }, `Key for ${k.name}, shown once. Copy it now:`),
      h("div", { class: "secret" }, k.key),
      k.access === "pc"
        ? h("div", { class: "small", style: "margin-top:6px" }, "On that PC, run ", h("code", {}, "forge secrets set memory-sync"), " and paste the key, then add to its forge.toml:",
          h("pre", {}, `[memory]\nsync_from = "${where}"\nsync_key = "secret:memory-sync"`))
        : h("div", { class: "small", style: "margin-top:6px" }, "Add this MCP server to the tool, with the key as a bearer token. For Claude Code:",
          h("pre", {}, `claude mcp add --transport http forge-memory ${where}/mcp/memory \\\n  --header "Authorization: Bearer <the key>"`))),
    h("h3", { style: "margin-top:14px" }, "Sync"),
    d.sync_from
      ? h("div", { class: "row spread" },
        h("div", { class: "small" }, "Syncs with ", h("code", {}, d.sync_from), ` every ${d.sync_minutes} minutes. `,
          s ? (s.ok ? h("span", { class: "muted" }, `Last sync ${ago(s.at)}: ${s.received} received, ${s.sent} sent.`) : h("span", { class: "bad" }, `Last sync ${ago(s.at)} failed: ${s.error}`)) : h("span", { class: "muted" }, "Not synced yet.")),
        h("button", { onclick: act(() => api("POST", "/api/memory/sync"), (r) => `Synced: ${r.received} received, ${r.sent} sent`) }, "Sync now"))
      : h("p", { class: "muted small" }, "Off. To keep this PC's memory in step with another PC, make a key there with sync access and set sync_from and sync_key under [memory] here."));
}

async function memoryReadsCard() {
  let reads;
  try { reads = await api("GET", "/api/memory/reads?limit=30"); } catch (e) { if (e instanceof NeedToken) throw e; return empty(e.message); }
  if (!reads.length) return empty("No other tool or PC has read memory yet.");
  const what = (r) => ({
    search: `searched “${r.detail}” and got ${r.facts.length} fact${r.facts.length === 1 ? "" : "s"}`,
    read: `read ${r.detail}`,
    write: `added ${r.detail}`,
    sync: r.detail,
  }[r.action] || r.action + " " + r.detail);
  return h("div", { class: "card epic-log" }, reads.map((r) => h("div", { class: "row small" },
    h("span", { class: "muted", style: "min-width:90px" }, ago(r.at)),
    h("strong", { style: "min-width:120px" }, r.reader),
    h("span", { class: "grow" }, what(r), r.facts.length > 0 && r.action !== "sync" && h("span", { class: "muted" }, " · " + r.facts.join(", "))))));
}

function exportCard() {
  const out = h("div", {});
  const quiet = (fn) => async () => { try { await fn(); } catch (e) { handleError(e); } };
  return h("div", { class: "card" },
    h("p", { class: "small muted", style: "margin-top:0" }, "One Markdown file of what Forge remembers, to paste into a Claude project or attach to a chat. Private facts are left out."),
    h("button", { onclick: quiet(async () => {
      const r = await api("GET", "/api/memory/export");
      out.replaceChildren(
        h("div", { class: "muted small", style: "margin:8px 0" }, r.facts + " fact" + (r.facts === 1 ? "" : "s") + (r.private_left_out ? ", " + r.private_left_out + " private left out" : "") + ". This is the whole file:"),
        h("pre", { class: "export-preview" }, r.text),
        h("div", { class: "row", style: "margin-top:8px" },
          h("button", { class: "primary small", onclick: quiet(() => {
            const url = URL.createObjectURL(new Blob([r.text], { type: "text/markdown" }));
            const a = h("a", { href: url, download: "forge-memory.md" });
            document.body.append(a); a.click(); a.remove();
            setTimeout(() => URL.revokeObjectURL(url), 2000);
            toast("Saved forge-memory.md");
          }) }, "Save as file"),
          h("button", { class: "small", onclick: quiet(async () => { await navigator.clipboard.writeText(r.text); toast("Copied"); }) }, "Copy"),
          h("button", { class: "small", onclick: () => out.replaceChildren() }, "Close")));
    }) }, "Preview the export"),
    out);
}

async function backupSettings() {
  const b = await api("GET", "/api/backups");
  const mb = (n) => (n / 1e6).toFixed(1) + " MB";
  return h("div", { class: "card" },
    h("div", { class: "row spread" },
      h("div", {}, "Every night (", h("code", {}, b.cron || "off"), ") Forge copies its database, settings and memory to ", h("code", {}, b.dir), " and keeps the newest " + b.keep + "."),
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/backups", {}), (r) => "Backed up (" + mb(r.bytes) + ")") }, "Back up now")),
    h("p", { class: "muted small" }, "To keep copies off this PC, set ", h("code", {}, "dir"), " under ", h("code", {}, "[backup]"), " in forge.toml to another drive or a OneDrive folder."),
    b.backups.length ? h("div", { class: "table-wrap" }, h("table", { class: "small" },
      h("tr", {}, h("th", {}, "Made"), h("th", { class: "num" }, "Size")),
      b.backups.slice(0, 7).map((x) => h("tr", {}, h("td", {}, x.made), h("td", { class: "num" }, mb(x.bytes))))))
      : h("p", { class: "muted small" }, "No backups yet."));
}

// ---------- Updates ----------

// Settings › Updates: its own tab, so it is easy to find.
async function updatesPage() {
  let mine = null;
  try { mine = await api("GET", "/api/changelog"); } catch (e) { if (e instanceof NeedToken) throw e; }
  return h("div", {}, h("h1", {}, "Updates"), updateCard(status),
    mine && mine.notes && h("div", {},
      h("h2", {}, "What's new in " + mine.version),
      h("div", { class: "card changelog" }, markdown(mine.notes))));
}

// An update started from this window: { from, to, stage, message, log }.
// It is followed through GET /api/update/progress while Forge restarts.
let updateWatch = null;
const UPDATED_KEY = "forge-updated-from";

function updateCard(s) {
  const u = s.update_available;
  const c = s.update_checked;
  const checkBtn = h("button", { onclick: act(() => api("POST", "/api/update/check", {}), (r) =>
    r.found === "available" ? "Forge " + r.update_available.version + " is available." :
    r.found === "still_building" ? "A new version is out but its download is still being built. Try again in a few minutes." :
    "Forge " + r.version + " is up to date.") }, "Check for updates");
  const checked = c && h("div", { class: "muted small", style: "margin-top:8px" },
    c.error ? h("span", { class: "warn-text" }, "The last check (" + ago(c.at) + ") didn't reach GitHub: " + c.error + ". Check the internet connection and try again.") :
    c.building ? "Forge " + c.building + " was just published and its download is still being built. Forge looks again in half an hour, or check again in a few minutes." :
    "Last checked " + ago(c.at) + ".");
  return h("div", { class: "card" },
    u ? h("div", {},
      h("h3", {}, "Forge " + u.version + " is available"),
      h("p", { class: "muted small" }, "You have " + s.version + ". Update now downloads it, restarts Forge and the tray icon, and this window reconnects by itself. Running tasks start again afterwards."),
      u.notes && h("div", { class: "changelog" }, markdown(u.notes.slice(0, 4000))),
      h("div", { class: "row" },
        h("button", { class: "primary", disabled: !!updateWatch, onclick: act(startUpdate) }, "Update now"),
        checkBtn,
        h("a", { href: u.page, target: "_blank", rel: "noopener" }, "What's new")))
    : h("div", { class: "row spread" },
      h("span", {}, "Forge " + s.version + " is up to date. It checks once a day."),
      checkBtn),
    checked);
}

async function startUpdate() {
  const busy = (status.running || []).length;
  if (busy && !confirm(busy + " task(s) are running. Update now? They stop and run again after the update.")) return;
  const r = await api("POST", "/api/update/install", { now: busy > 0 });
  updateWatch = { from: status.version, to: r.to, stage: "starting", message: "Starting the update", started: Date.now() };
  drawUpdatePanel();
  setTimeout(followUpdate, 1000);
}

async function followUpdate() {
  const w = updateWatch;
  if (!w) return;
  let r = null;
  // A request caught by the service stopping can hang, so give up on each
  // one after a few seconds and ask again.
  const stop = new AbortController();
  const timer = setTimeout(() => stop.abort(), 4000);
  try {
    const res = await fetch("/api/update/progress", { headers: { Authorization: "Bearer " + token }, signal: stop.signal });
    r = res.ok ? await res.json() : null;
  } catch (e) { r = null; }
  clearTimeout(timer);
  if (!r) {
    w.message = "Forge is restarting. This window reconnects by itself.";
  } else if (r.version !== w.from || (r.progress && r.progress.stage === "done")) {
    // The new version is answering: load its page.
    w.stage = "done";
    w.message = "Forge " + r.version + " is in. Reloading this window.";
    writeSession(UPDATED_KEY, w.from);
    drawUpdatePanel();
    setTimeout(() => location.reload(), 1200);
    return;
  } else if (r.progress) {
    w.stage = r.progress.stage;
    w.message = r.progress.message;
    w.log = r.log;
    if (r.progress.to) w.to = r.progress.to;
  }
  if (w.stage === "failed" || w.stage === "up_to_date") return drawUpdatePanel();
  if (Date.now() - w.started > 10 * 60 * 1000) {
    w.stage = "slow";
    w.message = "The update is taking longer than it should. What it did is in update.log in Forge's data folder (forge where shows it).";
    return drawUpdatePanel();
  }
  drawUpdatePanel();
  setTimeout(followUpdate, 1500);
}

function readSession(key) { try { return sessionStorage.getItem(key) || ""; } catch { return ""; } }
function writeSession(key, value) {
  try { value ? sessionStorage.setItem(key, value) : sessionStorage.removeItem(key); } catch {}
}

// After the reload, say what happened once.
function announceUpdate() {
  const from = readSession(UPDATED_KEY);
  if (!from || !status) return;
  writeSession(UPDATED_KEY, "");
  if (from !== status.version) toast("Updated from Forge " + from + " to " + status.version + ".");
}

function drawUpdatePanel() {
  let panel = document.getElementById("update-panel");
  const w = updateWatch;
  if (!w) { if (panel) panel.remove(); return; }
  if (!panel) {
    panel = h("div", { id: "update-panel", class: "card", role: "status", "aria-live": "polite" });
    document.body.append(panel);
  }
  const close = h("button", { class: "small", onclick: () => { updateWatch = null; drawUpdatePanel(); render(); } }, "Close");
  const ended = ["failed", "up_to_date", "slow"].includes(w.stage);
  const title = w.stage === "failed" ? "The update didn't finish" :
    w.stage === "up_to_date" ? "Nothing to update" :
    w.stage === "done" ? "Updated" :
    "Updating Forge" + (w.to ? " to " + w.to : "");
  panel.replaceChildren(...[
    h("h3", {}, title),
    h("div", { class: "small" }, w.message || ""),
    !ended && w.stage !== "done" && h("div", { class: "bar busy" }, h("div", {})),
    w.stage === "failed" && h("p", { class: "small muted" }, "Forge is still on " + w.from + " and nothing was changed. Try again, or run forge update in PowerShell to see every step."),
    w.log && h("pre", { class: "small" }, w.log),
    ended && h("div", { class: "row", style: "margin-top:8px" },
      w.stage === "failed" && h("button", { class: "small primary", onclick: act(async () => { updateWatch = null; drawUpdatePanel(); await startUpdate(); }) }, "Try again"),
      close),
  ].filter(Boolean));
}

// ---------- Settings ----------

let pairedToken = null;
let tailscaleInfo = null;

// What to do so a phone or iPad can reach this PC through Tailscale.
function tailscaleNote(ts) {
  if (!ts.installed) return h("p", { class: "muted small" }, "Tailscale isn't installed on this PC. Install it here and on the device, sign in to both with the same account, then come back. You can also type an address yourself.");
  if (!ts.serving) return h("div", { class: "banner", style: "margin-bottom:10px" },
    "One step first: share Forge on your tailnet by running ", h("code", {}, "tailscale serve --bg 7171"), " in a terminal on this PC. It stays on after restarts.");
  return h("p", { class: "muted small" }, "Tailscale is sharing Forge at " + ts.address + ".");
}
// What happens when a model finds its task too big: show you the parts
// first, split on its own, or never split.
const SPLIT_MODES = [
  ["ask", "Ask me first", "You see the parts and choose: split, edit the parts, make it an epic, or keep going as one. Steps of an epic split on their own, since you approved its plan."],
  ["auto", "Split on its own", "Splits straight away and carries on; you see the parts on the task page."],
  ["never", "Never", "Models do every task in one go. You can still split one yourself on its page."],
];
async function splitSettings() {
  let cur = "ask";
  try { cur = (await api("GET", "/api/settings/split")).mode; } catch (e) { if (e instanceof NeedToken) throw e; }
  return h("div", { class: "card" },
    h("div", { class: "small", style: "margin-bottom:6px" }, h("strong", {}, "When a task is too big for one go")),
    SPLIT_MODES.map(([v, label, tip]) => h("label", { class: "row small", style: "gap:8px;align-items:flex-start;margin:6px 0;color:var(--text)" },
      h("input", { type: "radio", name: "split-mode", checked: v === cur || null, onchange: act(() => api("POST", "/api/settings/split", { mode: v }), "Saved") }),
      h("span", {}, h("b", {}, label), h("span", { class: "muted" }, " · " + tip)))),
    h("div", { class: "muted small", style: "margin-top:6px" }, "Models also keep a checklist you see live on the task page, and can suggest follow-up tasks; those wait on Home for you to start or drop."));
}

// Look back: what Forge learned from past tasks, the tools models wished
// for, and replays that check a fix helped.
// Look back › Schedule tools: how well each model picks the right kind of
// schedule, reports outcomes and checks back instead of waiting, plus the
// weekly practice set.
function scheduleTools(st) {
  const pct = (v) => v === null || v === undefined ? "–" : Math.round(v * 100) + "%";
  const t = st.tiles, p = st.practice;
  const change = (now, before) => now == null || before == null ? "" : " (was " + pct(before) + ")";
  const tile = (label, big, note) => h("div", { class: "card tile" }, h("div", { class: "muted small" }, label), h("div", { class: "big" }, big), h("div", { class: "muted small" }, note));
  const drillNames = Object.fromEntries(p.drills.map((d) => [d.id, d.ask]));
  const lastRun = Object.values(p.last || {}).sort().pop();
  return h("div", { id: "schedule-tools" },
    h("h2", {}, "Schedule tools"),
    h("p", { class: "muted small" }, "How well models use create_schedule, report_outcome and check_back_later in real tasks over the last 30 days, and in a weekly practice set of made-up requests that every model is asked the same way."),
    h("div", { class: "grid tiles" },
      tile("Schedule tool calls", String(t.calls), "last 30 days"),
      tile("Right kind first time", pct(t.kind), t.kind_n + " schedule(s)" + change(t.kind, t.kind_before)),
      tile("Reported an outcome", pct(t.outcome), t.outcome_n + " looping run(s)" + change(t.outcome, t.outcome_before)),
      tile("Waited instead of checking back", String(t.waited), t.checked_back + " checked back" + (t.waited_before ? " (was " + t.waited_before + " waits)" : ""))),
    st.weeks.some((w) => w.kind_n || w.outcome_n || w.practice_n) && h("div", { class: "card" },
      h("div", { class: "muted small" }, "Week by week"),
      chart([
        { label: "Right kind", color: COLORS.a, values: st.weeks.map((w) => w.kind) },
        { label: "Outcome reported", color: COLORS.b, values: st.weeks.map((w) => w.outcome) },
        { label: "Practice right", color: COLORS.c, values: st.weeks.map((w) => w.practice) },
      ], 1, pct),
      h("div", { class: "muted small" }, st.weeks.map((w) => w.label).join(" · "))),
    st.models.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Model"), h("th", {}, "Calls"), h("th", {}, "Right kind"), h("th", {}, "Outcome reported"), h("th", {}, "Honest done"), h("th", {}, "Waited"), h("th", {}, "Practice")),
      st.models.map((m) => h("tr", {},
        h("td", {}, shortModel(m.model)),
        h("td", {}, String(m.calls)),
        h("td", {}, pct(m.kind), h("span", { class: "muted small" }, m.kind_n ? " of " + m.kind_n : "")),
        h("td", {}, pct(m.outcome), h("span", { class: "muted small" }, m.outcome_n ? " of " + m.outcome_n : "")),
        h("td", {}, pct(m.honest), h("span", { class: "muted small" }, m.honest_n ? " of " + m.honest_n : "")),
        h("td", { class: m.waited ? "warn-text" : null }, String(m.waited)),
        h("td", { title: (m.practice_missed || []).map((id) => "Missed: " + (drillNames[id] || id)).join("\n") },
          m.practice_n ? m.practice_ok + " / " + m.practice_n : "–",
          m.practice_missed && m.practice_missed.length ? h("div", { class: "muted small" }, "missed " + m.practice_missed.join(", ")) : null))))) 
      : empty("No schedule tool use yet."),
    h("div", { class: "card" },
      h("div", { class: "row spread" },
        h("div", {}, h("strong", {}, "Weekly practice set"),
          h("div", { class: "muted small" }, p.doing ? p.doing : "Each model, once a week while the PC is idle, with pretend tools: nothing is scheduled. " + (lastRun ? "Last ran " + ago(lastRun) + "." : "Not run yet."))),
        h("div", { class: "row" },
          h("label", { class: "row small" }, h("input", { type: "checkbox", checked: p.on ? true : null, onchange: (e) => act(() => api("POST", "/api/schedule-tools/practice", { on: e.target.checked }), e.target.checked ? "Practice on" : "Practice off")() }), "On"),
          h("button", { onclick: act(() => api("POST", "/api/schedule-tools/practice", { run: true }), "Practising now, one model at a time") }, "Practise now"))),
      h("details", {}, h("summary", { class: "small" }, p.drills.length + " practice questions"),
        h("ol", { class: "small" }, p.drills.map((d) => h("li", {}, d.ask, h("span", { class: "muted" }, "  → " + d.expect)))))));
}

async function lookback() {
  const r = await api("GET", "/api/feedback");
  const st = await api("GET", "/api/schedule-tools").catch(() => null);
  // Most useful first: models that struggle and skipped tests, then
  // lessons, tool errors, schedule tool use, your corrections, repeated
  // hand-backs, tools.
  const rank = ["weak-model", "no-tests", "lesson", "tool-errors", "tool-use", "correction", "hand-back", "tool"];
  const open = r.findings.filter((f) => f.status === "open")
    .sort((a, b) => (rank.indexOf(a.kind) - rank.indexOf(b.kind)) || (b.share || 0) - (a.share || 0));
  const closed = r.findings.filter((f) => f.status !== "open").slice(0, 10);
  const last = r.last;
  return h("div", {},
    h("div", { class: "row spread" },
      h("h1", {}, "Look back"),
      h("div", { class: "row" },
        h("button", { onclick: act(() => api("POST", "/api/feedback/replay", {}), (x) => "Queued " + x.queued + " past tasks to replay") , disabled: r.replay_ready ? null : true, title: r.replay_ready ? "Run past tasks you rated good again, as Forge would do them now" : "Give answers you like a thumbs up, or let the review model score them, first" }, "Replay good tasks"),
        h("button", { class: "primary", onclick: act(() => api("POST", "/api/feedback/run", {}), "Looking back now; you'll get a notice when it's done") }, "Look back now"))),
    h("p", { class: "muted" }, "Once a week, while the PC is idle, Forge reads the last two weeks of tasks: hand-backs, failed checks, review scores, tool errors and your corrections. Each pattern below links its tasks and offers a fix. Nothing changes until you press one.",
      r.settings.lookback ? "" : " The weekly look back is off under Settings › Feedback loop."),
    last && last.at ? h("div", { class: "muted small" }, "Last look back " + ago(last.at) + ": read " + last.tasks_read + " tasks, " + last.found + " finding(s), " + last.new + " new" + (last.lessons ? ", " + last.lessons + " lesson(s) from a local model" : "") + ".")
      : h("div", { class: "muted small" }, "It has not run yet."),
    h("h2", {}, "Worth fixing"),
    open.length ? h("div", {}, open.map((f) => findingCard(f, r))) : empty("Nothing to fix right now."),
    st && scheduleTools(st),
    h("h2", { id: "wishes-h" }, "Tools models wished for"),
    h("p", { class: "muted small" }, "Counted from tools a model called that it did not have, its request_tool calls, and digs through Forge's own files, over the last 30 days."),
    r.wishes.length ? h("div", {}, r.wishes.map(wishCard)) : empty("No tools wished for."),
    h("h2", {}, "Replay set"),
    h("p", { class: "muted small" }, "Past tasks you rated good, run again as Forge would do them now and scored, so you can see whether a rule, prompt or model change helped."),
    r.replays.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Replay"), h("th", {}, "Scored"), h("th", {}, "Before"), h("th", {}, "Now"), h("th", {}, "Better · same · worse")),
      r.replays.map((t) => h("tr", {},
        h("td", {}, replayName(t.batch, r.findings)),
        h("td", {}, t.scored + " of " + t.tasks),
        h("td", {}, t.before != null ? t.before.toFixed(1) : "–"),
        h("td", {}, t.avg_score != null ? t.avg_score.toFixed(1) : "scoring…"),
        h("td", {}, t.better + " · " + t.same + " · " + t.worse)))))
      : empty(r.replay_ready ? "No replays yet. Use Replay good tasks, or Test on the replay set on a finding." : "No replays yet: give answers you like a thumbs up, or let the review model score them, so Forge knows what good looks like."),
    closed.length ? h("details", { style: "margin-top:16px" },
      h("summary", {}, "Applied and dismissed (" + closed.length + ")"),
      closed.map((f) => findingCard(f, r))) : null);
}

function replayName(batch, findings) {
  const f = findings.find((x) => x.replay === batch);
  return f ? "After: " + f.title : batch.replace(/^replay-/, "");
}

function findingCard(f, r) {
  const opts = (f.fix && f.fix.options) || [];
  const done = f.status !== "open";
  return h("div", { class: "card finding" + (done ? " done" : "") },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, f.title), done ? pill(f.status) : h("span", { class: "muted small" }, ago(f.found_at))),
    f.share != null && h("div", { class: "find-bar", title: Math.round(f.share * 100) + "% of the work it touches" }, h("div", { style: `width:${Math.max(3, Math.round(f.share * 100))}%` })),
    h("div", { class: "small" }, f.detail),
    f.tasks.length ? h("div", { class: "small muted" }, "Tasks: ", f.tasks.slice(0, 8).map((id, i) => [i ? ", " : "", h("a", { href: "#/tasks/" + id }, "#" + id)])) : null,
    opts.some((o) => o.kind === "rule") && h("div", { class: "small", style: "margin-top:6px" }, "Rule: ", h("em", {}, opts.find((o) => o.kind === "rule").text)),
    !done && h("div", { class: "row", style: "margin-top:8px" },
      opts.map((o, i) => o.kind === "tools"
        ? h("button", { class: i === 0 ? "primary" : null, onclick: () => document.getElementById("wishes-h")?.scrollIntoView() }, o.label)
        : h("button", { class: i === 0 ? "primary" : null, onclick: act(() => api("POST", `/api/findings/${f.id}/apply`, { option: i }), (x) => x.message) }, o.label)),
      h("button", { class: "small", onclick: act(() => api("POST", `/api/findings/${f.id}/dismiss`, {}), "Dismissed") }, "Not useful")),
    f.replay && h("div", { class: "muted small", style: "margin-top:6px" }, "Tested on the replay set; see below."));
}

function wishCard(w) {
  const copy = (text) => async () => {
    try { await navigator.clipboard.writeText(text); toast("Copied"); } catch { toast("Select the text and copy it", true); }
  };
  const tag = { turn_on: "setting", exists: "Forge has it", mcp: "MCP server", build: "new tool" }[w.fix] || w.fix;
  return h("div", { class: "card" },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, w.name), h("span", { class: "pill" }, tag)),
    h("div", { class: "small muted" }, w.count + (w.count === 1 ? " time" : " times") + " · " + w.kinds.join(", ") + (w.models.length ? " · " + w.models.join(", ") : ""),
      w.tasks.length ? [" · tasks ", w.tasks.slice(0, 6).map((id, i) => [i ? ", " : "", h("a", { href: "#/tasks/" + id }, "#" + id)])] : ""),
    w.details.map((d) => h("div", { class: "small" }, "“" + d + "”")),
    h("p", { class: "small", style: "margin:6px 0" }, w.fix_text),
    w.mcp && h("div", { class: "small" }, "Start it with: ", h("code", {}, w.mcp[1])),
    w.request && h("pre", { class: "request" }, w.request),
    h("div", { class: "row" },
      w.request && h("button", { class: "primary", onclick: copy(w.request) }, "Copy build request for Claude"),
      w.mcp && h("a", { class: "button", href: "#/settings" }, "Tools inside tasks"),
      w.fix === "turn_on" && h("a", { class: "button", href: "#/settings" }, "Open settings"),
      h("button", { class: "small", onclick: act(() => api("POST", `/api/wishes/${encodeURIComponent(w.name)}/dismiss`, {}), "Hidden") }, "Not now")));
}

// Settings › Feedback loop.
async function feedbackSettings() {
  const r = await api("GET", "/api/feedback");
  const s = r.settings;
  const box = (label, on, tip) => { const c = h("input", { type: "checkbox", checked: on }); return [c, h("label", { class: "row small", style: "gap:8px", title: tip || null }, c, label)]; };
  const [proof, proofL] = box("Proof before done: models write what \"done\" means first and give evidence for each line", s.proof);
  const [guess, guessL] = box("Run the usual check (cargo test, npm test, pytest, go test) when a project sets none, where the task may run it", s.guess_check);
  const [last, lastL] = box("After a hand-back, tell the next try what the last one did", s.last_try);
  const [gaps, gapsL] = box("Note tools models reach for and don't have (adds request_tool to tasks)", s.tool_gaps);
  const [lb, lbL] = box("Look back over past tasks once a week, while the PC is idle", s.lookback);
  const [lessons, lessonsL] = box("In the look back, let the local review model read the lowest-scored answers for lessons", s.lessons, "Uses the review model from Scoring answers, only when it is a local model");
  const [ask, askL] = box("Suggest asking Claude when work is hard for the local models, scores low, or gets stuck (adds ask_stronger_model to tasks)", s.ask_claude, r.cloud ? null : "Needs a cloud backend under [cloud] in forge.toml");
  const low = h("input", { type: "number", min: "1", max: "10", step: "0.5", value: String(s.low_score), style: "width:70px", "aria-label": "Low score" });
  const always = r.skills.map((k) => { const c = h("input", { type: "checkbox", checked: s.always.includes(k) }); c.dataset.skill = k; return c; });
  return h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, "Inside a task"),
    proofL, guessL, lastL, gapsL,
    h("h3", { style: "margin-top:18px" }, "Across tasks"),
    lbL, lessonsL,
    h("h3", { style: "margin-top:18px" }, "Asking Claude"),
    askL,
    !r.cloud && h("p", { class: "muted small" }, "No cloud backend is set under [cloud] in forge.toml, so nothing is suggested yet."),
    h("div", { class: "row small", style: "gap:8px" }, "Suggest it when an answer scores under", low, "out of 10"),
    h("div", { class: "small", style: "margin-top:8px" }, "Always send this kind of work to Claude, within the caps:"),
    h("div", { class: "row small", style: "gap:14px;flex-wrap:wrap" }, always.map((c) => h("label", { class: "row", style: "gap:6px" }, c, c.dataset.skill))),
    h("div", { class: "row", style: "margin-top:12px" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/feedback/settings", {
        proof: proof.checked, guess_check: guess.checked, last_try: last.checked, tool_gaps: gaps.checked,
        lookback: lb.checked, lessons: lessons.checked, ask_claude: ask.checked,
        low_score: Number(low.value) || 6, always: always.filter((c) => c.checked).map((c) => c.dataset.skill),
      }), "Saved") }, "Save")));
}

// Settings: which safe commands go ahead without asking, the kinds you
// always allow, and the latest that ran without asking.
// One editable word list for "Commands that don't ask".
function wordList(label, key, words) {
  const box = h("textarea", { rows: 8, "data-keep": "words-" + key, spellcheck: "false", class: "mono small" });
  box.value = (words || []).join("\n");
  return h("label", {}, h("strong", {}, label), box,
    h("button", { onclick: act(() => api("POST", "/api/command-rules", { [key]: box.value.split("\n") }), "Saved") }, "Save " + label.toLowerCase() + " list"));
}

async function commandRulesCard() {
  let c;
  try { c = await api("GET", "/api/command-rules"); } catch (e) { if (e instanceof NeedToken) throw e; return empty(e.message); }
  const r = c.rules;
  const toggle = (key, label, hint) => {
    const box = h("input", { type: "checkbox" });
    box.checked = !!r[key];
    box.onchange = act(() => api("POST", "/api/command-rules", { [key]: box.checked }), box.checked ? "On" : "Off");
    return h("label", { class: "rule-toggle" }, box, h("span", {}, h("strong", {}, label), h("br"), h("span", { class: "muted small" }, hint)));
  };
  return h("div", { class: "card" },
    toggle("read_only", "Read-only commands inside the task folder", "Listing, reading and searching files, such as dir, type, findstr or git status. On to begin with."),
    toggle("in_folder", "Commands that only change files in the task folder", "Copying, moving, making folders, writing output to a file, git commits on the task's branch. Nothing deleted, run, installed or sent. Undo and the task's branch can put things back."),
    toggle("in_container", "Python in the task's container", "The container has no internet and sees only the task's folder."),
    h("h3", {}, "Always allowed"),
    r.always.length
      ? h("div", { class: "table-wrap" }, h("table", {},
          h("tr", {}, h("th", {}, "Kind"), h("th", {}, "Added from"), h("th", {}, "When"), h("th", {}, "")),
          r.always.map((a) => h("tr", {},
            h("td", {}, h("code", {}, a.kind)),
            h("td", { class: "muted mono small" }, a.example),
            h("td", { class: "muted small" }, ago(a.added_at) + (a.by ? " · " + a.by : "")),
            h("td", {}, h("button", { class: "danger", onclick: act(() => api("POST", "/api/command-rules/remove", { kind: a.kind }), "Removed") }, "Remove"))))))
      : h("p", { class: "muted small" }, "None yet. Press Always allow on an approval card to add a kind of command here."),
    h("h3", {}, "Harmless and harmful words"),
    h("p", { class: "muted small" }, "A program Forge doesn't know goes ahead when it is only asked for things on the harmless list, such as poetry show or node --version, as long as it stays in the task folder. A command using anything on the harmful list always asks and is never offered Always allow. One word or phrase per line; a phrase with a space or | matches anywhere in the command."),
    h("div", { class: "word-lists" },
      wordList("Harmless", "safe_words", r.safe_words),
      wordList("Harmful", "danger_words", r.danger_words)),
    h("div", { class: "row" },
      h("button", { onclick: act(() => api("POST", "/api/command-rules", { reset_words: true }), "Both lists put back") }, "Put both lists back to how they began")),
    toggle("ask_model", "Let the check model decide the rest", "A command Forge can't read that stays in the task folder and uses nothing harmful goes to the check model below. If it says the command fits the task, it runs; otherwise you are asked as usual. Needs a check model."),
    h("h3", {}, "Safety check"),
    h("p", { class: "small" }, c.screen_model
      ? ["Each command let through is also shown to ", h("strong", {}, c.screen_model), " first. If it looks risky or off-task, it comes back to you as an approval card instead."]
      : h("span", { class: "muted" }, "Set [screen] model in forge.toml to have a local model look at each command before it runs without asking; one that looks risky comes back to you.")),
    h("h3", {}, "Ran without asking"),
    c.log.length
      ? h("div", { class: "table-wrap" }, h("table", {},
          h("tr", {}, h("th", {}, "When"), h("th", {}, "Task"), h("th", {}, "What"), h("th", {}, "Why it didn't ask")),
          c.log.map((l) => h("tr", {},
            h("td", { class: "muted small" }, ago(l.at)),
            h("td", {}, h("a", { href: "#/tasks/" + l.task_id }, "#" + l.task_id)),
            h("td", { class: "mono small" }, l.action),
            h("td", { class: "small" }, l.rule, l.opinion && h("div", { class: "muted" }, l.opinion))))))
      : h("p", { class: "muted small" }, "Nothing yet."));
}

async function settings() {
  const s = status;
  let devices = [];
  try { devices = (await api("GET", "/api/devices")).filter((d) => !d.revoked); } catch (e) { if (e instanceof NeedToken) throw e; }
  const name = h("input", { placeholder: "ipad", "data-keep": "dev-name" });
  if (!tailscaleInfo) tailscaleInfo = await api("GET", "/api/devices/address").catch(() => ({ installed: false }));
  const ts = tailscaleInfo;
  const address = h("input", { placeholder: "https://your-pc.your-tailnet.ts.net", "data-keep": "dev-address", value: ts.address || "" });
  return h("div", {},
    h("h1", {}, "Settings"),
    h("h2", {}, "Tasks"),
    await splitSettings(),
    h("h2", {}, "Commands that don't ask"),
    h("p", { class: "muted small" }, "Profiles where commands ask first still let these through, so you are not asked about every safe one. Anything naming a place outside the task's folder, anything that deletes or changes the PC, and anything using a word on your harmful list always asks."),
    await commandRulesCard(),
    h("h2", {}, "Notifications"),
    notificationSettings(),
    h("h2", {}, "Try Forge"),
    await trySettings(),
    h("h2", {}, "Backups"),
    await backupSettings(),
    h("h2", {}, "Devices"),
    h("p", { class: "muted small" }, "A phone or iPad can open Forge through Tailscale. Pair it here, then scan the QR code with its camera and choose Add to Home Screen."),
    tailscaleNote(ts),
    devices.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Device"), h("th", {}, "Kind"), h("th", {}, "Paired"), h("th", {}, "")),
      devices.map((d) => h("tr", {}, h("td", {}, d.name), h("td", {}, d.role), h("td", { class: "muted" }, ago(d.created_at)),
        h("td", {}, d.role !== "local" && h("button", { class: "danger", onclick: act(() => api("DELETE", "/api/devices/" + encodeURIComponent(d.name)), "Removed") }, "Remove"))))))
      : empty("Only this PC."),
    h("div", { class: "card" },
      h("div", { class: "row" }, h("div", { class: "grow" }, field("Name", name)), h("div", { class: "grow" }, field("Address it will open", address)),
        h("button", { style: "align-self:flex-end", onclick: act(async () => {
          const r = await api("POST", "/api/devices", { name: name.value, address: address.value });
          pairedToken = r;
          name.value = "";
        }, "Paired") }, "Pair a device")),
      pairedToken && h("div", { style: "margin-top:10px" },
        pairedToken.qr && h("div", { class: "pair-qr" },
          h("img", { class: "qr", alt: "QR code to pair " + pairedToken.name, src: "data:image/svg+xml;charset=utf-8," + encodeURIComponent(pairedToken.qr) }),
          h("div", { class: "small" },
            h("p", {}, `Scan this with ${pairedToken.name}'s camera. It opens Forge and signs in, then choose Share, Add to Home Screen.`),
            h("p", { class: "muted" }, "The code holds the token, so it is shown once: don't share a picture of it. Remove the device below if it is lost."))),
        h("div", { class: "small muted" }, pairedToken.qr ? "Or paste this token on that device:" : `Token for ${pairedToken.name}, shown once. Paste it on that device:`),
        h("div", { class: "secret" }, pairedToken.token))),
    h("h2", {}, "Rules for every project"),
    h("p", { class: "muted small" }, "Every task is told to follow these. Projects can add their own in their settings."),
    await rulesCard(""),
    h("h2", {}, "Tools inside tasks"),
    h("p", { class: "muted small" }, "Extra tools a task can use, set in forge.toml. See the README's \"More tools inside tasks\" for how to add them."),
    await taskToolsCard(),
    h("h2", {}, "Reading files"),
    h("p", { class: "muted small" }, "How tasks read files that are not plain text: Word, Excel, PowerPoint, PDFs, scans, photos and recordings. Everything is read on this PC."),
    await readingSettings(),
    h("h2", {}, "Feedback loop"),
    h("p", { class: "muted small" }, "How tasks prove their work, learn from the last try, and how Forge looks back over past tasks. See the Look back page for what it found."),
    await feedbackSettings(),
    h("h2", {}, "Scoring answers"),
    h("p", { class: "muted small" }, "A review model scores answers out of 10, so you can tell which models do your work well. Scores show on the Models page and each task's page."),
    await gradingSettings(),
    h("h2", {}, "Electricity and costs"),
    h("p", { class: "muted small" }, "Used to cost runs on this PC and compare them with cloud models, on the Models page."),
    await costSettings(),
    h("h2", {}, "Prompts"),
    h("p", { class: "muted small" }, "Forge's instructions to models. Every change is kept as a new version, and each run records the versions it used."),
    await promptEditors(),
    h("h2", {}, "This window"),
    h("div", { class: "card row spread" },
      h("span", { class: "muted" }, "Signed in with a device token."),
      h("button", { onclick: () => { writeStore(TOKEN_KEY, ""); token = ""; showConnect("Signed out."); } }, "Sign out")));
}

// MCP servers, coding agents and the second opinion, as forge.toml sets them.
async function taskToolsCard() {
  let t;
  try { t = await api("GET", "/api/task-tools"); } catch (e) { if (e instanceof NeedToken) throw e; return empty(e.message); }
  const servers = t.mcp_servers.map((s) => {
    const out = h("div", { class: "small" });
    return h("div", { class: "tool-row" },
      h("div", { class: "row spread" },
        h("div", {}, h("strong", {}, s.name), " ",
          s.disabled && h("span", { class: "pill" }, "off"),
          s.trusted && h("span", { class: "pill" }, "trusted"),
          h("div", { class: "muted small mono" }, s.command)),
        h("button", { onclick: async (ev) => {
          ev.target.disabled = true;
          out.replaceChildren(h("span", { class: "muted" }, "Starting it…"));
          try {
            const r = await api("POST", "/api/task-tools/mcp/" + encodeURIComponent(s.name) + "/check");
            out.replaceChildren(r.tools.length
              ? h("ul", {}, r.tools.map((x) => h("li", {}, h("code", {}, x.name), x.read_only ? " (read-only)" : "", x.about ? " · " + x.about.replace(/^\[[^\]]*\]\s*/, "").slice(0, 120) : "")))
              : h("span", { class: "muted" }, "It started but offers no tools."));
          } catch (e) { out.replaceChildren(h("span", { class: "bad" }, e.message)); }
          ev.target.disabled = false;
        } }, "Check")),
      s.read_only.length > 0 && h("div", { class: "muted small" }, "Read-only, run without asking: " + s.read_only.join(", ")),
      s.tools.length > 0 && h("div", { class: "muted small" }, "Only these tools: " + s.tools.join(", ")),
      out);
  });
  const profiles = t.mcp_profiles.map((p) => p.name + " (" + p.mode + ")").join(", ");
  const ws = t.web_search || {};
  const keyless = ws.provider === "duckduckgo" || ws.provider === "keyless" || ws.provider === "browser";
  return h("div", { class: "card" },
    h("h3", {}, "Web search"),
    h("p", { class: "small" }, keyless
      ? (ws.provider === "browser" ? "Tasks search in the browser on this PC (Forge's own signed-out profile), with DuckDuckGo, which needs no key." : "Tasks search with DuckDuckGo, which needs no key.")
      : ws.key
        ? "Tasks search with Brave, using your key (secret 'brave')."
        : ["Forge can't find a Brave key, so tasks search with DuckDuckGo instead, in the browser on this PC when there is one. It needs no key but finds less. To use your Brave key, run ",
           h("code", {}, "forge secrets set brave"), " on this PC and paste it (or add an item named brave to the Forge folder in Bitwarden). No key yet? Get a free one at ",
           h("a", { href: "https://brave.com/search/api/", target: "_blank", rel: "noopener" }, "brave.com/search/api"), "."]),
    h("h3", {}, "MCP servers"),
    servers.length ? servers : h("p", { class: "muted small" }, "None yet. Add [[mcp_servers]] to forge.toml."),
    h("p", { class: "muted small" }, profiles ? "Permission profiles that may use them: " + profiles + "." : "No permission profile has mcp turned on yet, so tasks don't see them."),
    h("h3", {}, "Coding agents"),
    t.delegates.length
      ? h("ul", { class: "small" }, t.delegates.map((d) => h("li", {}, h("strong", {}, d.name), " ", h("span", { class: "muted mono" }, d.command), d.found && h("span", { class: "muted" }, " · found on this PC"))))
      : h("p", { class: "muted small" }, "None found. Install aider or opencode, or add [[delegates]] to forge.toml. Tasks that may run commands can hand work to them."),
    h("h3", {}, "Second opinion on approvals"),
    h("p", { class: "small" }, t.screen_model
      ? ["A local model, ", h("strong", {}, t.screen_model), ", reads each action that needs your OK and says on the card whether it looks like what the task needs. You still decide."]
      : h("span", { class: "muted" }, "Off. Set [screen] model in forge.toml to have a local model look over actions before you approve them.")));
}

async function promptEditors() {
  let list;
  try { list = await api("GET", "/api/prompts"); } catch (e) { if (e instanceof NeedToken) throw e; return empty(e.message); }
  return h("div", {}, list.map((p) => {
    const text = h("textarea", { "data-keep": "prompt-" + p.name, class: "prompt", value: p.text });
    const note = h("input", { "data-keep": "prompt-note-" + p.name, placeholder: "Why it changed (optional)" });
    const older = [{ version: 0, note: "Forge's own" }, ...p.versions].filter((v) => v.version !== p.version);
    const pick = select(older.map((v) => [String(v.version), "Version " + v.version + (v.note ? " · " + v.note : "")]), "", {});
    return h("details", { class: "card" },
      h("summary", {}, h("strong", {}, p.name), " ", h("span", { class: "muted small" }, (p.version ? "version " + p.version : "Forge's own") + " · " + p.about)),
      text,
      h("div", { class: "row", style: "margin-top:8px" },
        h("div", { class: "grow" }, note),
        h("button", { class: "primary", onclick: act(async () => {
          const r = await api("POST", "/api/prompts/" + p.name, { body: text.value, note: note.value });
          note.value = "";
          return r;
        }, (r) => "Saved as version " + r.version) }, "Save")),
      older.length > 0 && h("div", { class: "row", style: "margin-top:8px" },
        h("div", { class: "grow" }, pick),
        h("button", { onclick: act(() => api("POST", `/api/prompts/${p.name}/restore`, { version: Number(pick.value) }), (r) => "Restored as version " + r.version) }, "Bring back")),
      promptCompare(p));
  }));
}

// How each version of a prompt has done, and what changed between two.
function promptCompare(p) {
  const pct = (a, b) => (b ? Math.round((100 * a) / b) + "%" : "–");
  const all = [{ version: 0, body: (p.builtin || "") }, ...p.versions];
  const textOf = (v) => v === p.version ? p.text : ((all.find((x) => x.version === v) || {}).body || "");
  const opts = [...new Set([p.version, ...p.versions.map((v) => v.version), 0])].sort((a, b) => b - a)
    .map((v) => [String(v), v === 0 ? "Forge's own" : "Version " + v]);
  const a = select(opts, String(opts.length > 1 ? opts[1][0] : opts[0][0]), { "aria-label": "Compare from", style: "width:auto" });
  const b = select(opts, String(p.version), { "aria-label": "Compare to", style: "width:auto" });
  const out = h("div", {});
  const show = () => out.replaceChildren(textDiff(textOf(Number(a.value)), textOf(Number(b.value))));
  a.addEventListener("change", show); b.addEventListener("change", show);
  show();
  const others = opts.filter(([v]) => Number(v) !== p.version);
  const t = p.trial;
  const tryPick = select(others, others.length ? others[0][0] : "", { "aria-label": "Version to test", style: "width:auto" });
  const share = select([["20", "20% of runs"], ["50", "half the runs"], ["80", "80% of runs"]], "50", { "aria-label": "Share of runs", style: "width:auto" });
  const trialBox = t
    ? h("div", { class: "card attention", style: "margin-top:12px" },
      h("strong", {}, `Testing ${t.version === 0 ? "Forge's own" : "version " + t.version} on ${t.share}% of runs`),
      h("span", { class: "muted small" }, " against version " + p.version + ", since " + ago(t.started)),
      h("p", { class: "small" }, t.verdict),
      h("div", { class: "row" },
        h("button", { class: "small primary", onclick: act(async () => {
          await api("POST", `/api/prompts/${p.name}/restore`, { version: t.version });
          return api("DELETE", `/api/prompts/${p.name}/trial`);
        }, "Now in use for every run") }, `Use ${t.version === 0 ? "Forge's own" : "version " + t.version}`),
        h("button", { class: "small", onclick: act(() => api("DELETE", `/api/prompts/${p.name}/trial`), "Test ended") }, "End the test")))
    : others.length > 0 && h("div", { class: "row", style: "margin-top:12px;flex-wrap:wrap" },
      h("span", { class: "small" }, "Test"), tryPick, h("span", { class: "small" }, "on"), share,
      h("button", { class: "small", onclick: act(() => api("POST", `/api/prompts/${p.name}/trial`, { version: Number(tryPick.value), share: Number(share.value) }), "Test started") }, "Start an A/B test"));
  return h("div", { style: "margin-top:12px" },
    trialBox,
    h("h3", {}, "How each version has done"),
    (p.results || []).length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Version"), h("th", { class: "num" }, "Runs"), h("th", { class: "num" }, "Finished"), h("th", { class: "num" }, "Checks passed"), h("th", { class: "num" }, "Reviews passed"), h("th", { class: "num", title: "Average answer score from the review model, and how many answers it scored" }, "Answer score"), h("th", { class: "num" }, "👍 / 👎"), h("th", {}, "Models")),
      p.results.map((r) => h("tr", {},
        h("td", {}, r.version === 0 ? "Forge's own" : "Version " + r.version, r.version === p.version && h("span", { class: "pill running", style: "margin-left:6px" }, "in use"),
          t && r.version === t.version && h("span", { class: "pill", style: "margin-left:6px" }, "testing")),
        h("td", { class: "num" }, r.runs), h("td", { class: "num" }, pct(r.done, r.runs)),
        h("td", { class: "num" }, pct(r.checks_passed, r.checks_run)), h("td", { class: "num" }, pct(r.reviews_passed, r.reviews_passed + r.reviews_failed)),
        h("td", { class: "num" }, r.avg_score !== null && r.avg_score !== undefined ? r.avg_score.toFixed(1) + " (" + r.scored + ")" : "–"),
        h("td", { class: "num" }, r.thumbs_up + " / " + r.thumbs_down),
        h("td", { class: "small muted" }, r.models.join(", "))))))
      : h("p", { class: "muted small" }, "No finished runs yet."),
    (p.results || []).length > 1 && h("p", { class: "muted small" }, "Compare versions run by the same models: a version used mostly by a smaller model can look worse than it is. A few runs prove little; wait for ten or more."),
    opts.length > 1 && h("div", {},
      h("h3", {}, "What changed"),
      h("div", { class: "row", style: "flex-wrap:nowrap" }, a, h("span", {}, "to"), b),
      out));
}

// A line-by-line difference between two texts (longest common subsequence).
function textDiff(x, y) {
  const A = x.split("\n"), B = y.split("\n");
  const n = A.length, m = B.length;
  const L = Array.from({ length: n + 1 }, () => new Array(m + 1).fill(0));
  for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--)
    L[i][j] = A[i] === B[j] ? L[i + 1][j + 1] + 1 : Math.max(L[i + 1][j], L[i][j + 1]);
  const rows = [];
  let i = 0, j = 0;
  while (i < n || j < m) {
    if (i < n && j < m && A[i] === B[j]) { rows.push(h("div", {}, "  " + A[i])); i++; j++; }
    else if (j < m && (i >= n || L[i][j + 1] >= L[i + 1][j])) { rows.push(h("div", { class: "add" }, "+ " + B[j])); j++; }
    else { rows.push(h("div", { class: "del" }, "- " + A[i])); i++; }
  }
  if (x === y) return h("p", { class: "muted small" }, "The two versions are the same.");
  return h("pre", { class: "diff", style: "margin-top:8px;white-space:pre-wrap" }, rows);
}

// ---------- Code view ----------

// A drill-down for people who read code: every step a task (and its child
// steps) took in its folder, the files each changed, inline or side by
// side diffs, which step wrote each line, undo a hunk, file or step, copy
// a patch, open in VS Code, and compare with another attempt. The task
// page stays simple; this opens from "Open code view".

const STEP_COLOURS = ["#2f8fb0", "#c4892f", "#7b61c4", "#2f8a4c", "#c0392b", "#b0407a", "#5a7d1e", "#d9661f"];
const codeState = { task: null, sel: "all", file: null, mode: readStore("forge-code-mode") || "inline", blame: readStore("forge-code-blame") !== "0", onlyMine: false, pick: null };

function shortSha(s) { return s ? s.slice(0, 7) : ""; }
function stepWhen(at) { return at ? ago(new Date(at * 1000).toISOString()) : ""; }
function stepWho(s) { return [s.model, s.role].filter(Boolean).join(" · ") || (s.kind === "outside" ? "outside Forge" : ""); }

// Where to compare from and to for the step picked in the rail.
function codeRange(d) {
  if (codeState.sel === "all") return { from: "start", to: "now", label: "all changes" };
  const s = d.steps.find((x) => x.step.sha === codeState.sel);
  if (!s) { codeState.sel = "all"; return codeRange(d); }
  return { from: s.step.parent || s.step.sha, to: s.step.sha, label: "step “" + s.step.title + "”", step: s.step };
}

function codeLink(t, running) {
  return h("div", { class: "row code-link" },
    h("button", { class: "small", onclick: () => (location.hash = "#/code/" + t.id) }, "Open code view ›"),
    h("span", { class: "muted small" }, running ? "Watch its changes so far, step by step." : "Every step's changes, who wrote each line, undo a hunk or step, compare attempts."));
}

async function codeView(id) {
  if (codeState.task !== id) Object.assign(codeState, { task: id, sel: codeState.pick || "all", file: null, onlyMine: false });
  codeState.pick = null;
  const d = await api("GET", `/api/tasks/${id}/code`);
  const back = h("a", { href: "#/tasks/" + id }, "‹ Back to the task");
  if (!d.available) return h("div", {}, back, h("h1", {}, "Code view"), h("div", { class: "card muted" }, d.why));
  const colour = {};
  d.steps.forEach((s, i) => { colour[s.step.sha] = s.step.kind === "start" ? "var(--line)" : s.step.kind === "revert" || s.step.kind === "take" || s.step.kind === "outside" ? "var(--muted)" : STEP_COLOURS[i % STEP_COLOURS.length]; });
  const byS = Object.fromEntries(d.steps.map((s) => [s.step.sha, s]));
  const r = codeRange(d);
  const canChange = d.folder_exists && !d.busy;
  const others = d.steps.some((s) => !s.mine && s.step.kind === "step");

  // The rail of steps.
  const shown = d.steps.filter((s) => !codeState.onlyMine || s.mine || s.step.kind === "start");
  const stepItem = (s) => {
    const st = s.step;
    const sel = codeState.sel === st.sha;
    const sub = st.kind === "start" ? "" : [stepWho(st), s.task_title && st.task_id !== d.task.id ? "task " + st.task_id + " " + s.task_title : ""].filter(Boolean).join(" · ");
    return h("div", { class: "cstep" + (sel ? " sel" : "") + (st.kind === "start" ? " start" : ""), title: st.kind === "start" ? "The folder before the task" : "Show only this step's changes",
      onclick: st.kind === "start" ? null : () => { codeState.sel = st.sha; codeState.file = null; render(); } },
      h("span", { class: "cdot", style: "background:" + colour[st.sha] }),
      h("div", { class: "grow" },
        h("div", { class: "ct" }, st.title || st.kind),
        sub && h("div", { class: "muted small" }, sub),
        st.kind !== "start" && h("div", { class: "muted small" }, h("span", { class: "mono" }, shortSha(st.sha)), " · ", stepWhen(st.at), " · ",
          h("span", { class: "add-n" }, "+" + st.added), " ", h("span", { class: "del-n" }, "−" + st.removed),
          st.outcome ? " · " + st.outcome : ""),
        sel && h("div", { class: "row", style: "margin-top:6px" },
          h("button", { class: "small", onclick: (e) => { e.stopPropagation(); copyPatch(id, r); } }, "Copy patch"),
          canChange && h("button", { class: "small danger", onclick: act(async () => {
            if (!confirm(`Undo everything “${st.title}” changed? Forge records the undo as a step, so you can undo it too.`)) throw new Error("Kept.");
            return api("POST", `/api/tasks/${id}/code/revert`, { from: st.parent, to: st.sha, label: "step " + shortSha(st.sha) });
          }, (x) => x.message) }, "Undo this step"))));
  };
  const rail = h("div", { class: "crail" },
    h("div", { class: "cstep" + (codeState.sel === "all" ? " sel" : ""), onclick: () => { codeState.sel = "all"; codeState.file = null; render(); } },
      h("span", { class: "cdot", style: "background:var(--text)" }),
      h("div", { class: "grow" }, h("div", { class: "ct" }, "All changes"), h("div", { class: "muted small" }, d.pending ? "since the start, including work not recorded yet" : "since the start"))),
    others && h("label", { class: "small row", style: "margin:6px 4px" }, h("input", { type: "checkbox", checked: codeState.onlyMine, onchange: (e) => { codeState.onlyMine = e.target.checked; render(); } }), "Only this task's steps"),
    shown.slice().reverse().map(stepItem));

  // Files in the range, as a tree by folder.
  const fl = await api("GET", `/api/tasks/${id}/code/files?from=${encodeURIComponent(r.from)}&to=${encodeURIComponent(r.to)}`);
  if (!codeState.file || !fl.files.some((f) => f.path === codeState.file)) codeState.file = fl.files.length ? fl.files[0].path : null;
  let lastDir = null;
  const tree = h("div", { class: "ctree" }, h("div", { class: "muted small", style: "margin:0 4px 6px" }, fl.files.length + " file" + (fl.files.length === 1 ? "" : "s") + " changed"),
    fl.files.map((f) => {
      const cut = f.path.lastIndexOf("/");
      const dir = cut < 0 ? "" : f.path.slice(0, cut + 1);
      const out = [];
      if (dir !== lastDir) { lastDir = dir; if (dir) out.push(h("div", { class: "cdir mono" }, dir)); }
      out.push(h("div", { class: "cfile" + (f.path === codeState.file ? " sel" : ""), title: f.from ? "Renamed from " + f.from : f.path, onclick: () => { codeState.file = f.path; render(); } },
        h("span", { class: "pill " + f.status }, f.status === "changed" ? "M" : f.status),
        h("span", { class: "mono grow cname" }, f.path.slice(cut + 1)),
        h("span", { class: "add-n" }, "+" + f.added), h("span", { class: "del-n" }, "−" + f.removed)));
      return out;
    }),
    !fl.files.length && empty("No file changes here."));

  // The picked file's diff.
  let pane = h("div", { class: "cdiff" }, empty("Pick a file."));
  if (codeState.file) {
    const file = codeState.file;
    const q = `from=${encodeURIComponent(r.from)}&to=${encodeURIComponent(r.to)}&file=${encodeURIComponent(file)}`;
    const df = await api("GET", `/api/tasks/${id}/code/diff?${q}`);
    const who = {};
    if (codeState.blame) for (const b of df.blame || []) who[b.line] = b.sha;
    const lines = df.diff.split("\n").filter((l, i, a) => i < a.length - 1 || l);
    const firstLine = (() => { const m = df.diff.match(/^@@ -\d+(?:,\d+)? \+(\d+)/m); return m ? +m[1] : 1; })();
    const undoHunk = (n) => canChange && h("button", { class: "small danger", onclick: act(async () => {
      if (!confirm(`Undo hunk ${n + 1} of ${file} (${r.label})?`)) throw new Error("Kept.");
      return api("POST", `/api/tasks/${id}/code/revert`, { from: r.from === "start" ? "start" : r.from, to: r.to, file, hunk: n, label: r.label });
    }, (x) => x.message) }, "Undo hunk");
    const body = codeState.mode === "split" ? splitDiffTable(lines, who, byS, colour, undoHunk) : inlineDiffTable(lines, who, byS, colour, undoHunk, id, file);
    pane = h("div", { class: "cdiff" },
      h("div", { class: "row cfhead" },
        h("span", { class: "mono grow cname" }, file),
        h("button", { class: "small", onclick: () => copyPatch(id, r, file) }, "Copy file patch"),
        d.folder_exists && h("button", { class: "small", onclick: act(() => api("POST", `/api/tasks/${id}/code/open`, { file, line: firstLine }), "Opened in VS Code") }, "Open at line " + firstLine),
        canChange && h("button", { class: "small danger", onclick: act(async () => {
          if (!confirm(`Undo every change to ${file} in ${r.label}?`)) throw new Error("Kept.");
          return api("POST", `/api/tasks/${id}/code/revert`, { from: r.from, to: r.to, file, label: r.label });
        }, (x) => x.message) }, "Undo file")),
      df.truncated && h("div", { class: "banner" }, "This file's diff is very long, so only the start is shown. Copy the patch or open it in VS Code for all of it."),
      h("div", { class: "ccode" }, df.diff.trim() ? body : empty("No text changes (a binary file, or only its mode changed).")),
      codeState.blame && r.to === "now" && h("div", { class: "clegend" },
        d.steps.filter((s) => s.step.kind === "step" && Object.values(who).includes(s.step.sha)).map((s) =>
          h("span", {}, h("i", { style: "background:" + colour[s.step.sha] }), s.step.title + (s.step.model ? " · " + s.step.model : ""))),
        Object.values(who).includes(null) && h("span", {}, h("i", { class: "pending" }), "not recorded yet")));
  }

  // Compare with another attempt: same title (trials, bake-offs, re-runs).
  const compare = h("select", { class: "small", onchange: (e) => { if (e.target.value) location.hash = "#/compare/" + id + "-" + e.target.value; } },
    h("option", { value: "" }, "Compare with…"));
  api("GET", "/api/tasks?project=" + encodeURIComponent(d.task.project || currentProject || "")).then((list) => {
    const base = (s) => String(s || "").replace(/^\[(trial|bake-off)\]\s*/i, "").trim().toLowerCase();
    const mine = base(d.task.title);
    const near = list.filter((t) => t.id !== id && t.workspace && base(t.title) === mine);
    const rest = list.filter((t) => t.id !== id && t.workspace && base(t.title) !== mine).slice(0, 30);
    for (const t of near) compare.append(h("option", { value: t.id }, `Task ${t.id} · ${t.model || "model"} · ${t.status}`));
    if (rest.length) compare.append(h("optgroup", { label: "Other tasks" }, rest.map((t) => h("option", { value: t.id }, `Task ${t.id} · ${t.title.slice(0, 50)}`))));
  }).catch(() => {});

  return h("div", {},
    back,
    h("h1", {}, "Code view"),
    h("div", { class: "muted small" }, d.task.title, " · ", d.task.branch ? h("span", { class: "mono" }, d.task.branch) : "no git", " · ", h("code", {}, d.folder)),
    d.busy && h("div", { class: "banner", style: "margin-top:10px" }, "A task is working in this folder now, so undo is off until it stops. ", h("button", { class: "small", onclick: () => render() }, "Refresh")),
    !d.folder_exists && h("div", { class: "banner", style: "margin-top:10px" }, "The task's folder is gone (merged or cleaned up), so this shows its recorded steps only."),
    h("div", { class: "row ctool" },
      h("span", { class: "seg" },
        h("button", { "aria-pressed": codeState.mode === "inline" ? "true" : "false", onclick: () => { codeState.mode = "inline"; writeStore("forge-code-mode", "inline"); render(); } }, "Inline"),
        h("button", { "aria-pressed": codeState.mode === "split" ? "true" : "false", onclick: () => { codeState.mode = "split"; writeStore("forge-code-mode", "split"); render(); } }, "Side by side")),
      h("label", { class: "small row", title: r.to === "now" ? "Colour each line by the step that last changed it" : "Shown for All changes" },
        h("input", { type: "checkbox", checked: codeState.blame, onchange: (e) => { codeState.blame = e.target.checked; writeStore("forge-code-blame", e.target.checked ? "1" : "0"); render(); } }), "Who wrote this"),
      h("span", { class: "grow" }),
      h("button", { class: "small", onclick: () => copyPatch(id, r) }, "Copy patch"),
      d.folder_exists && h("button", { class: "small", onclick: act(() => api("POST", `/api/tasks/${id}/code/open`, {}), "Opened in VS Code") }, "Open in VS Code"),
      compare,
      h("button", { class: "small", onclick: () => render() }, "Refresh")),
    h("div", { id: "comment-bar-" + id }),
    h("div", { class: "card cview" }, rail, tree, pane));
}

async function copyPatch(id, r, file) {
  try {
    const p = await api("GET", `/api/tasks/${id}/code/patch?from=${encodeURIComponent(r.from)}&to=${encodeURIComponent(r.to)}` + (file ? "&file=" + encodeURIComponent(file) : ""));
    await navigator.clipboard.writeText(p.patch);
    toast(p.truncated ? "Copied the start of the patch (it is very long)" : "Copied the patch: apply it with git apply");
  } catch (e) { handleError(e); }
}

// Who wrote a line: the step's colour in the gutter and its name on hover.
function whoCell(sha, byS, colour) {
  if (sha === undefined) return h("td", { class: "cwho" });
  if (sha === null) return h("td", { class: "cwho pending", title: "Not recorded yet: the task is still working" });
  const s = byS[sha];
  if (!s || s.step.kind === "start") return h("td", { class: "cwho" });
  return h("td", { class: "cwho", style: "background:" + colour[sha], title: s.step.title + (s.step.model ? " · " + s.step.model : "") + " · " + shortSha(sha) });
}

function inlineDiffTable(lines, who, byS, colour, undoHunk, taskId, file) {
  let o = 0, n = 0, hunk = -1;
  const rows = [];
  for (const l of lines) {
    if (/^(diff --git|index |new file|deleted file|similarity|rename |old mode|new mode|--- |\+\+\+ |Binary)/.test(l)) continue;
    const m = l.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)/);
    if (m) {
      o = +m[1]; n = +m[2]; hunk++;
      rows.push(h("tr", { class: "hunk" }, h("td", { class: "cwho" }), h("td", { colspan: 3 }, h("div", { class: "row spread" }, h("span", {}, l), undoHunk(hunk)))));
      continue;
    }
    if (l.startsWith("\\")) continue;
    const kind = l[0] === "+" ? "add" : l[0] === "-" ? "del" : "";
    const oldN = kind === "add" ? "" : o++;
    const newN = kind === "del" ? "" : n++;
    const where = kind === "del" ? "old line " + oldN : "line " + newN;
    const row = h("tr", { class: kind, title: "Comment on " + where },
      kind === "del" ? h("td", { class: "cwho" }) : whoCell(who[newN], byS, colour),
      h("td", { class: "ln" }, String(oldN)), h("td", { class: "ln" }, String(newN)),
      h("td", { class: "c" }, l || " "));
    row.addEventListener("click", () => lineCommentRow(row, taskId, file, where, l));
    rows.push(row);
    for (const c of (lineComments[taskId] || []).filter((c) => c.file === file && c.where === where)) rows.push(h("tr", {}, h("td", { colspan: 4 }, commentNote(taskId, c))));
  }
  return h("table", { class: "dt" }, rows);
}

// Line comments in the code view go into the same list as on the task
// page, and are sent back together.
function lineCommentRow(row, taskId, file, where, code) {
  if (row.nextSibling && row.nextSibling.classList && row.nextSibling.classList.contains("line-edit-row")) return;
  const box = h("input", { placeholder: "What should change here?" });
  const tr = h("tr", { class: "line-edit-row" }, h("td", { colspan: 4 }));
  const save = () => {
    const text = box.value.trim();
    if (!text) return tr.remove();
    const c = { file, where, code: code.slice(0, 160), text };
    (lineComments[taskId] = lineComments[taskId] || []).push(c);
    tr.firstChild.replaceChildren(commentNote(taskId, c));
    drawCommentBar(taskId);
  };
  tr.firstChild.append(h("div", { class: "line-edit" }, box,
    h("button", { class: "small primary", onclick: save }, "Add"),
    h("button", { class: "small", onclick: () => tr.remove() }, "Cancel")));
  box.addEventListener("keydown", (e) => { if (e.key === "Enter") save(); if (e.key === "Escape") tr.remove(); });
  row.after(tr);
  box.focus();
}

function splitDiffTable(lines, who, byS, colour, undoHunk) {
  let o = 0, n = 0, hunk = -1, i = 0;
  const rows = [];
  const body = lines.filter((l) => !/^(diff --git|index |new file|deleted file|similarity|rename |old mode|new mode|--- |\+\+\+ |Binary|\\)/.test(l));
  while (i < body.length) {
    const l = body[i];
    const m = l.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)/);
    if (m) {
      o = +m[1]; n = +m[2]; hunk++; i++;
      rows.push(h("tr", { class: "hunk" }, h("td", { class: "cwho" }), h("td", { colspan: 4 }, h("div", { class: "row spread" }, h("span", {}, l), undoHunk(hunk)))));
      continue;
    }
    if (l[0] !== "+" && l[0] !== "-") {
      rows.push(h("tr", {}, whoCell(who[n], byS, colour), h("td", { class: "ln" }, String(o++)), h("td", { class: "c" }, l.slice(1) || " "), h("td", { class: "ln" }, String(n++)), h("td", { class: "c" }, l.slice(1) || " ")));
      i++;
      continue;
    }
    const dels = [], adds = [];
    while (i < body.length && body[i][0] === "-") dels.push(body[i++]);
    while (i < body.length && body[i][0] === "+") adds.push(body[i++]);
    for (let j = 0; j < Math.max(dels.length, adds.length); j++) {
      const dl = dels[j], ad = adds[j];
      const nn = ad !== undefined ? n : null;
      rows.push(h("tr", {},
        nn !== null ? whoCell(who[nn], byS, colour) : h("td", { class: "cwho" }),
        h("td", { class: "ln" }, dl !== undefined ? String(o++) : ""), h("td", { class: "c " + (dl !== undefined ? "sdel" : "sempty") }, dl !== undefined ? dl.slice(1) || " " : ""),
        h("td", { class: "ln" }, ad !== undefined ? String(n++) : ""), h("td", { class: "c " + (ad !== undefined ? "sadd" : "sempty") }, ad !== undefined ? ad.slice(1) || " " : "")));
    }
  }
  return h("table", { class: "dt split" },
    h("colgroup", {}, h("col", { style: "width:6px" }), h("col", { style: "width:44px" }), h("col", {}), h("col", { style: "width:44px" }), h("col", {})),
    rows);
}

// Two attempts at the same work, file by file.
async function compareView(arg) {
  const [a, b] = String(arg || "").split("-").map(Number);
  const d = await api("GET", `/api/tasks/${a}/code/compare/${b}`);
  const side = (s, name) => h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, name + " · task " + s.id + (s.model ? " · " + s.model : "")),
    h("div", { class: "small" }, s.title), h("div", { class: "muted small" }, s.status + " · " + s.files + " file" + (s.files === 1 ? "" : "s") + " ",
      h("span", { class: "add-n" }, "+" + s.added), " ", h("span", { class: "del-n" }, "−" + s.removed)));
  const open = h("div", {});
  const showDiff = async (file) => {
    try {
      const df = await api("GET", `/api/tasks/${a}/code/compare/${b}/diff?file=${encodeURIComponent(file)}`);
      const lines = df.diff.split("\n");
      open.replaceChildren(h("h2", {}, file, h("span", { class: "muted small" }, "  − is task " + a + ", + is task " + b)),
        h("div", { class: "card ccode" }, df.diff.trim() ? inlineDiffTable(lines, {}, {}, {}, () => null, a, file) : empty("The same in both.")));
    } catch (e) { handleError(e); }
  };
  return h("div", {},
    h("a", { href: "#/code/" + a }, "‹ Back to the code view"),
    h("h1", {}, "Compare attempts"),
    h("div", { class: "grid2" }, side(d.a, "A"), side(d.b, "B")),
    h("div", { class: "card", style: "margin-top:14px" }, h("div", { class: "table-wrap" }, h("table", { class: "small" },
      h("tr", {}, h("th", {}, "File"), h("th", {}, "A changed"), h("th", {}, "B changed"), h("th", {}, "A against B"), h("th", {})),
      d.files.map((f) => h("tr", {},
        h("td", {}, h("code", {}, f.path)),
        h("td", {}, f.a ? "+" + f.a.added + " −" + f.a.removed : "—"),
        h("td", {}, f.b ? "+" + f.b.added + " −" + f.b.removed : "—"),
        h("td", {}, f.same ? h("span", { class: "muted" }, "same") : f.lines_different + " lines differ"),
        h("td", {}, h("div", { class: "row" },
          !f.same && h("button", { class: "small", onclick: () => showDiff(f.path) }, "Diff"),
          !f.same && h("button", { class: "small", title: "Open both copies side by side in VS Code", onclick: act(() => api("POST", `/api/tasks/${a}/code/open`, { file: f.path, other: b }), "Opened in VS Code") }, "VS Code"),
          !f.same && h("button", { class: "small", title: "Copy B's version of this file into A's folder, as a step you can undo", onclick: act(async () => {
            if (!confirm(`Replace ${f.path} in task ${a} with task ${b}'s version?`)) throw new Error("Kept.");
            return api("POST", `/api/tasks/${a}/code/take`, { other: b, file: f.path });
          }, (x) => x.message) }, "Take B's"))))))),
      !d.files.length && empty("Neither attempt changed any files.")),
    h("p", { class: "muted small" }, "Take B's copies that file into A's folder as a step of its own, so you can mix the best of both and still merge one branch. Undo it from A's code view."),
    open);
}

// Every step of an epic, newest first, across the folders its tasks used.
async function codeLog(id) {
  const d = await api("GET", `/api/epics/${id}/code`);
  const models = [...new Set(d.steps.map((r) => r.step.model).filter(Boolean))];
  const pickModel = h("select", { class: "small", onchange: () => draw() }, h("option", { value: "" }, "All models"), models.map((m) => h("option", { value: m }, m)));
  const list = h("div", {});
  const draw = () => list.replaceChildren(...d.steps.filter((r) => !pickModel.value || r.step.model === pickModel.value).map((r) => {
    const s = r.step;
    return h("div", { class: "clog clickable", onclick: () => { codeState.task = null; codeState.pick = s.kind === "start" ? null : s.sha; location.hash = "#/code/" + r.view_task; } },
      h("span", { class: "mono muted" }, shortSha(s.sha)),
      h("span", { class: "cdot", style: "background:" + (s.kind === "step" ? STEP_COLOURS[(s.task_id || 0) % STEP_COLOURS.length] : "var(--muted)") }),
      h("div", { class: "grow" }, h("div", {}, s.title),
        h("div", { class: "muted small" }, [r.task_title && "task " + s.task_id + " " + r.task_title, stepWho(s), stepWhen(s.at)].filter(Boolean).join(" · "), " ",
          s.kind !== "start" && [h("span", { class: "add-n" }, "+" + s.added), " ", h("span", { class: "del-n" }, "−" + s.removed)])));
  }));
  draw();
  return h("div", {},
    h("a", { href: "#/epics/" + id }, "‹ Back to the epic"),
    h("h1", {}, "Commit log"),
    h("p", { class: "muted small" }, "Every step the epic's tasks took, newest first" + (d.folders > 1 ? `, across ${d.folders} folders` : "") + ". Click one to see its changes."),
    h("div", { class: "row", style: "margin-bottom:10px" }, pickModel),
    d.steps.length ? h("div", { class: "card" }, list) : empty("No steps recorded yet. Steps are recorded from Forge 0.42 on."));
}

// ---------- go ----------

window.addEventListener("hashchange", () => { if (token) route(); });
takeTokenFromUrl();
start();
