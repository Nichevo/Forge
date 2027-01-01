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
  el.append(...childList(children));
  return el;
}

// What h() and refill() put in an element: nested lists flattened, and
// null, undefined and false left out, so `cond && h(...)` and lists of rows
// can be passed as they are. Anything else that isn't an element becomes text.
function childList(children) {
  return children.flat(Infinity)
    .filter((c) => c !== null && c !== undefined && c !== false)
    .map((c) => (typeof c === "object" && typeof c.nodeType === "number" ? c : String(c)));
}

// Replaces an element's contents, taking children the way h() does. The
// DOM's own replaceChildren() turns null into "null" and a list of rows into
// "[object HTMLDivElement],…", so use this instead.
function refill(el, ...children) {
  el.replaceChildren(...childList(children));
  return el;
}

function readStore(key) {
  try { return localStorage.getItem(key) || ""; } catch { return ""; }
}
function writeStore(key, value) {
  try { value ? localStorage.setItem(key, value) : localStorage.removeItem(key); } catch { /* private window: not kept */ }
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

// "1 run", "3 runs".
function plural(n, word) { return n + " " + word + (n === 1 ? "" : "s"); }
function ago(iso) {
  if (!iso) return "";
  const s = (Date.now() - new Date(iso).getTime()) / 1000;
  if (s < 60) return "just now";
  if (s < 3600) return Math.floor(s / 60) + " min ago";
  if (s < 86400) return Math.floor(s / 3600) + " h ago";
  return Math.floor(s / 86400) + " d ago";
}

// A running task's time-left guess as a small label: "about 12 min left",
// amber once it runs past the guess. Nothing when Forge has nothing to go on.
function etaLabel(eta) {
  if (!eta || !eta.text) return "";
  return h("span", { class: "eta" + (eta.over ? " over" : ""), title: "A guess from " + (eta.from || "past tasks") + "." }, eta.text);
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
// An ⓘ button that opens a short explanation beside it. A <details>, so it
// stays open when the page refreshes.
function infoTip(key, label, ...body) {
  return h("details", { class: "info", "data-keep": "info-" + key },
    h("summary", { "aria-label": label, title: label }, "i"),
    h("div", { class: "info-panel", role: "note" }, ...body));
}
function select(options, value, attrs) {
  return h("select", attrs || {}, options.map(([v, t]) => h("option", { value: v, selected: v === value }, t)));
}

// ---------- token and start ----------

function takeTokenFromUrl() {
  const m = location.hash.match(/token=([A-Za-z0-9_]+)/);
  if (m) {
    writeStore(TOKEN_KEY, m[1]);
    // The tray icon can open the window on a page, e.g. &go=/tasks/12.
    const go = location.hash.match(/[&]go=(\/[A-Za-z0-9_/-]*)/);
    history.replaceState(null, "", location.pathname + "#" + (go ? go[1] : "/"));
  }
  token = readStore(TOKEN_KEY);
}

function showConnect(message) {
  clearInterval(refreshTimer);
  const input = h("input", { placeholder: "forge_...", autocomplete: "off" });
  const main = document.getElementById("main");
  refill(main, 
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
  refreshTimer = setInterval(tick, 2000);
}

// Every 2 seconds while you can see the window; every 15 while it is
// hidden or minimised, which still brings notifications in good time.
const HIDDEN_POLL_MS = 15000;
let lastPoll = 0;
async function tick() {
  if (document.hidden && Date.now() - lastPoll < HIDDEN_POLL_MS) return;
  lastPoll = Date.now();
  try {
    await refreshStatus();
    const want = view.name === "mini" || view.name === "home" || view.name === "activity" || view.name === "board" || view.name === "system" || (view.name === "ai-use" && ++aiTicks % 10 === 0) || (view.name === "gpu-sharing" && ++gpuTicks % 5 === 0) || (view.name === "controls" && ++gpuTicks % 5 === 0) || (view.name === "task" && (isLive(view.arg) || pairWatch === String(view.arg)))
      || (view.name === "noticed" && noticedLooking) || (view.name === "epic" && (status.running || []).length > 0);
    if (!want) { pausedSign(false); return; }
    if (busyOnPage()) { pausedSign(heldByUnsent()); return; }
    pausedSign(false);
    render();
  } catch (e) {
    if (e instanceof NeedToken) handleError(e);
  }
}
// Back in view: catch up at once rather than at the next slow tick.
document.addEventListener("visibilitychange", () => { if (!document.hidden && token && refreshTimer) tick(); });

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
  refill(el, 
    h("label", { for: "project-select" }, "Project"),
    h("div", { class: "pswitch", style: "--pc:" + (currentProject ? projectColor(currentProject) : "#9aa1ad") }, sel));
}

async function refreshStatus() {
  status = await api("GET", "/api/status");
  announceUpdate();
  try { await loadProjects(); } catch (e) { if (e instanceof NeedToken) throw e; }
  drawSidebar();
  drawProjectSwitch();
  terminalTick().catch(() => {});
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
  if (r.notices.some((n) => CHIME_KINDS[n.kind]) && chimeOn()) chime(r.notices.some((n) => CHIME_KINDS[n.kind] === "you") ? "you" : "done");
  for (const n of r.notices) {
    if (!document.hidden) toast(n.title + (n.body ? ": " + n.body.split("\n")[0] : ""), n.kind === "failed");
    else if (!status.tray && notificationsOn() && "Notification" in window && Notification.permission === "granted") {
      const note = new Notification(n.title, { body: n.body, icon: "/icon.svg", tag: "forge-" + n.id });
      note.onclick = () => { window.focus(); location.hash = n.link; note.close(); };
    }
  }
}

// A short chime when a task finishes or needs you: two notes going up
// when something waits for you, one soft note when work is done. Off by
// default while the tray's Windows notifications make their own sound.
const CHIME_KINDS = { approval: "you", "task-waiting": "you", "your-step": "you", "epic-review": "you", "epic-stuck": "you",
  "task-done": "done", "task-important": "done", "task-failed": "done", "epic-done": "done" };
function chimeOn() {
  const v = readStore("forge-chime");
  if (v) return v === "on";
  return !(status.tray && status.tray_notify !== false);
}
let chimeCtx = null;
function chime(kind) {
  try {
    chimeCtx = chimeCtx || new (window.AudioContext || window.webkitAudioContext)();
    const notes = kind === "you" ? [660, 880] : [523];
    notes.forEach((f, i) => {
      const o = chimeCtx.createOscillator(), g = chimeCtx.createGain();
      const t0 = chimeCtx.currentTime + i * 0.16;
      o.type = "sine"; o.frequency.value = f;
      g.gain.setValueAtTime(0.0001, t0);
      g.gain.exponentialRampToValueAtTime(0.18, t0 + 0.02);
      g.gain.exponentialRampToValueAtTime(0.0001, t0 + 0.35);
      o.connect(g).connect(chimeCtx.destination);
      o.start(t0); o.stop(t0 + 0.4);
    });
  } catch (e) { /* no sound on this PC */ }
}

// The sort of notification in plain words (the service says the same).
const NOTICE_TOPICS = { approval: "Approvals", reminder: "Reminders you asked for", "task-waiting": "Tasks waiting for you", "task-done": "Tasks done", "task-important": "Important results", "task-failed": "Tasks that failed", "your-step": "Steps for you",
  "epic-done": "Epics done", "epic-stuck": "Epics stuck", "epic-review": "Epic plans to approve", "epic-milestone": "Epic milestones", "epic-budget": "Epic budgets", bench: "Bench rounds", scout: "Model scout",
  "model-trial": "Model trials", "windows-events": "Windows events that need you", slowdowns: "Slowdowns (stutters, strain)", "pc-care": "PC checkup (things to fix)", report: "Morning report", memory: "Memory tidying", update: "Forge updates" };
function noticeTopicWords(t) { return NOTICE_TOPICS[t] || t; }

// A bell drawn as a line icon, for the notification history button.
function BELL_ICON() {
  return svgEl("svg", { width: "16", height: "16", viewBox: "0 0 24 24", fill: "none", stroke: "currentColor", "stroke-width": "2", "stroke-linecap": "round", "aria-hidden": "true" },
    svgEl("path", { d: "M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9" }), svgEl("path", { d: "M10.3 21a1.94 1.94 0 0 0 3.4 0" }));
}

// The bell: every notification Forge sent, newest first, so one that
// vanished can be found again, each with "Didn't need this" and "Unclear"
// so Forge learns which ones help.
async function openBell() {
  if (document.getElementById("bell-box")) return;
  writeStore("forge-bell-seen", String(status.latest_notice || 0));
  drawSidebar();
  const box = h("div", { id: "bell-box", role: "dialog", "aria-label": "Notification history" });
  const close = () => { box.remove(); document.removeEventListener("keydown", esc); };
  const esc = (e) => { if (e.key === "Escape") close(); };
  document.addEventListener("keydown", esc);
  const draw = async () => {
    const r = await api("GET", "/api/notices/history?limit=150");
    const say = (n, feedback, note) => act(async () => {
      const x = await api("POST", "/api/notices/" + n.id + "/feedback", { feedback, note });
      await draw();
      return x;
    }, feedback === "not_needed" ? "Noted: not needed" : feedback === "unclear" ? "Noted: unclear" : "Taken back")();
    const offer = r.offer && h("div", { class: "banner aside" },
      h("p", { style: "margin:0 0 6px" }, "You marked " + r.offer.count + " \u201c" + r.offer.words + "\u201d notifications as not needed. Stop popping these up? They stay here in the history."),
      h("div", { class: "row" },
        h("button", { class: "small primary", onclick: act(async () => { await api("POST", "/api/notices/quiet", { topic: r.offer.topic, quiet: true }); await draw(); }, r.offer.words + " no longer pop up") }, "Stop popping them up"),
        h("button", { class: "small", onclick: act(async () => { await api("POST", "/api/notices/quiet", { topic: r.offer.topic, quiet: false, dismiss: true }); await draw(); }, "Kept as they are") }, "Keep them")));
    const quiet = r.quiet.length ? h("p", { class: "muted small" }, "Not popping up: ", r.quiet.map((q, i) => [i ? ", " : "", q.words, " (",
      h("button", { class: "link small", onclick: act(async () => { await api("POST", "/api/notices/quiet", { topic: q.topic, quiet: false }); await draw(); }, q.words + " pop up again") }, "pop up again"), ")"])) : null;
    const rows = r.notices.map((n) => {
      const unclearNote = h("input", { type: "text", class: "small", placeholder: "What was unclear? (optional)", hidden: true });
      const mark = n.feedback === "not_needed" ? "Didn't need this" : n.feedback === "unclear" ? "Unclear" + (n.feedback_note ? ": " + n.feedback_note : "") : null;
      return h("div", { class: "bell-row" + (n.popped ? "" : " quiet") },
        h("div", { class: "row spread" }, h("b", {}, n.link ? h("a", { href: n.link, onclick: close }, n.title) : n.title), h("span", { class: "muted small" }, ago(n.at))),
        n.body && h("div", { class: "small bell-body" }, n.body),
        h("div", { class: "row small muted" }, n.topic_words, n.popped ? "" : " · history only",
          mark ? [" · ", h("b", {}, mark), " ", h("button", { class: "link small", onclick: () => say(n, null) }, "Undo")]
            : [h("button", { class: "link small", title: "Forge learns from it; after three of one sort it offers to stop popping that sort up", onclick: () => say(n, "not_needed") }, "Didn't need this"),
              h("button", { class: "link small", title: "Say what was unclear, so it can be worded better", onclick: (e) => {
                if (unclearNote.hidden) { unclearNote.hidden = false; unclearNote.focus(); e.currentTarget.textContent = "Send"; } else say(n, "unclear", unclearNote.value);
              } }, "Unclear"), unclearNote]));
    });
    refill(box, 
      h("div", { class: "row spread" }, h("h2", { style: "margin:0" }, "Notifications"), h("button", { class: "small", onclick: close }, "Close")),
      h("p", { class: "muted small" }, "Everything Forge told you, newest first. Tell it which ones you didn't need or found unclear: it uses that to pop up less and word them better."),
      offer, quiet,
      rows.length ? rows : h("p", { class: "muted" }, "No notifications yet."));
  };
  document.body.append(box);
  await draw().catch(handleError);
}
document.addEventListener("click", (e) => {
  if (e.target.closest && e.target.closest("#bell")) openBell();
});

async function trySettings() {
  const r = await api("GET", "/api/try");
  const on = h("input", { type: "checkbox", checked: r.enabled ? "checked" : null });
  on.onchange = act(() => { triesCache.at = 0; return api("POST", "/api/try/enabled", { on: on.checked }); }, () => on.checked ? "Test asks are back on Home" : "Test asks hidden from Home");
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
  const ding = h("input", { type: "checkbox", style: "width:auto;flex:none", checked: chimeOn() || null, onchange: (e) => { writeStore("forge-chime", e.target.checked ? "on" : "off"); if (e.target.checked) chime("you"); } });
  return h("div", { class: "card" },
    h("div", { class: "row spread" },
      h("label", { class: "row", style: "gap:8px;margin:0" }, on, "Tell me when a task finishes, fails or needs me"),
      test),
    h("label", { class: "row small", style: "gap:8px;margin:8px 0 0;flex-wrap:nowrap;align-items:flex-start" }, ding, h("span", {},
      "Play a chime in this window: two rising notes when something waits for you, one when work is done. The tray icon gets an orange dot while anything waits for you.")),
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
  refill(document.getElementById("gpus"), 
    ...(gpus.length ? gpus.map(([place, g]) => {
      const pct = g.vram_total_mb ? Math.round((100 * g.vram_used_mb) / g.vram_total_mb) : 0;
      return h("div", { class: "gpu", title: g.name },
        h("div", { class: "label" }, h("span", {}, place + " · " + g.name.replace("NVIDIA GeForce ", "")),
          h("span", {}, gb(g.vram_used_mb) + "/" + gb(g.vram_total_mb) + " GB")),
        h("div", { class: "bar" }, h("div", { style: "width:" + pct + "%" })));
    }) : [h("div", { class: "gpu" }, h("div", { class: "label" }, "No GPU readings"))])
  );
  drawMeters();
  drawPcPanel();
  const v = document.getElementById("version");
  refill(v, "Forge " + status.version,
    status.update_available && !updateWatch ? h("div", {}, h("a", { href: "#/updates" }, "Update to " + status.update_available.version)) : "");
  const approvals = status.pending_approvals || [];
  const asking = new Set(approvals.map((a) => a.task_id));
  const waiting = approvals.length + (status.waiting || []).filter((t) => !asking.has(t.id)).length + (status.epic_reviews || []).length + ((status.notes && status.notes.up) || []).length;
  const badge = (sel, label, n, title) => {
    const a = document.querySelector(sel);
    if (a) refill(a, label, n ? h("span", { class: "count", title }, n) : "");
  };
  badge('#nav a[data-view="home"]', "Home", waiting, "Waiting for you");
  badge('#nav a[data-view="settings"]', "Settings", status.problems_unseen || 0, "New problems: Settings › Problems");
  const care = status.pc_care || {};
  badge('#nav a[data-view="system"]', "This PC", care.fix || 0, "To fix: This PC › Overview");
  const rep = status.reports || {};
  badge('#nav a[data-view="reports"]', "Reports", rep.unread || 0, "New issues to read");
  const repLink = document.querySelector('#nav a[data-view="reports"]');
  if (repLink) repLink.hidden = !rep.count && view.name !== "reports";
  const working = (status.running || []).length;
  const tasksLink = document.querySelector('#nav a[data-view="tasks"]');
  if (tasksLink) refill(tasksLink, "Tasks", working ? h("span", { class: "count quiet", title: working + " running" }, working + " running") : "");
  // The mini view keeps its own title: the tray finds it by that.
  if (view.name !== "mini") document.title = waiting ? `(${waiting}) Forge` : "Forge";
  const bell = document.getElementById("bell");
  if (bell) {
    const seen = Number(readStore("forge-bell-seen") || 0);
    const unseen = (status.notice_recent || []).filter((id) => id > seen).length;
    bell.setAttribute("aria-label", "Notifications" + (unseen ? ", " + unseen + " new" : ""));
    refill(bell, BELL_ICON(), unseen ? h("span", { class: "count", title: "New since you last looked" }, unseen > 98 ? "99+" : String(unseen)) : "");
  }
}

// ---------- pages and their tabs ----------

// The sidebar has six places plus Settings (Code is the sixth). Pages that used to have their
// own sidebar link are tabs inside one of them; their old links still work.
const PAGE_GROUPS = [
  { nav: "home", tabs: [["home", "#/", "Home"], ["inbox", "#/inbox", "Inbox"], ["noticed", "#/noticed", "Noticed"]] },
  { nav: "tasks", tabs: [["tasks", "#/tasks", "List"], ["board", "#/board", "Board"], ["epics", "#/epics", "Epics"], ["activity", "#/activity", "Activity"]] },
  { nav: "editor", tabs: [["editor", "#/editor", "Code"], ["preview", "#/preview", "Preview"], ["terminal", "#/terminal", "Terminal"], ["history", "#/history", "History"], ["containers", "#/containers", "Containers"], ["environments", "#/environments", "Environments"], ["programs", "#/programs", "Programs"]] },
  { nav: "schedules", tabs: [] },
  // Shown in the sidebar only once a schedule is set to Report.
  { nav: "reports", tabs: [] },
  { nav: "library", tabs: [["memory", "#/memory", "Memory"], ["docs", "#/docs", "Docs"], ["mockups", "#/mockups", "Mockups"], ["playbooks", "#/playbooks", "Playbooks"], ["tools", "#/tools", "Tools"], ["runbooks", "#/runbooks", "Runbooks"], ["oldchats", "#/oldchats", "Old chats"], ["research", "#/research", "Why Forge does this"]] },
  // This PC is your PC's health, speed and games, and the controls for it
  // (Controls, GPU sharing); the coding tools are under Code and Forge's
  // own health under Settings.
  { nav: "system", tabs: [["pc", "#/pc", "Overview"], ["trouble", "#/trouble", "What's wrong"], ["system", "#/system", "Live use"], ["startup", "#/startup", "Start-up"], ["controls", "#/controls", "Controls"], ["gpu-sharing", "#/gpu-sharing", "GPU sharing"], ["games", "#/games", "Games"], ["slowdowns", "#/slowdowns", "Slowdowns"], ["hardware", "#/hardware", "Hardware"], ["changes", "#/changes", "Changes"], ["events", "#/events", "Windows events"], ["ai-use", "#/ai-use", "AI use"], ["models", "#/models", "Models"]] },
  { nav: "settings", tabs: [["settings", "#/settings", "General"], ["updates", "#/updates", "Updates"], ["connections", "#/connections", "Connections"], ["ai-tools", "#/ai-tools", "Other AI tools"], ["lookback", "#/lookback", "Look back"], ["problems", "#/problems", "Problems"], ["health", "#/health", "Forge health"]] },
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
  ["Home", "#/", "Ask, what needs you, what's running, what to read"], ["Inbox", "#/inbox", "Every item in one list, with a reading pane and keys"], ["Noticed", "#/noticed", "Home"], ["New ask", "#/", "Press N"],
  ["Tasks", "#/tasks", "Tasks"], ["Board", "#/board", "Tasks: where work runs"], ["Epics", "#/epics", "Tasks"], ["Activity", "#/activity", "Tasks"],
  ["Code", "#/editor", "Edit and run your own code: Python, Rust and more"], ["Preview", "#/preview", "Code: your dev server's page; click a part to change it"],
  ["Schedules", "#/schedules", "Day, week and list"], ["Quiet hours", "#/schedules", "Schedules"], ["Reports", "#/reports", "Schedules set to Report, read like news"],
  ["Memory", "#/memory", "Library"], ["Docs", "#/docs", "Library"], ["Mockups", "#/mockups", "Library"], ["Playbooks", "#/playbooks", "Library"], ["Tools", "#/tools", "Library: ready-made commands for Docker, Git, Ollama, uv, WSL, the GPU and conda, and My tools"], ["Runbooks", "#/runbooks", "Library: jobs done in steps, saved to do again"], ["Old chats", "#/oldchats", "Library: chats brought in from Open WebUI, ChatGPT and Claude"], ["Why Forge does this", "#/research", "Library: the research behind Forge's choices"],
  ["This PC", "#/pc", "Overview: your PC's health, what's worth fixing"], ["Controls", "#/controls", "This PC: every lever for the PC on one page"], ["PC controls", "#/controls", "This PC › Controls: pause, new tasks, Game time, who goes first, limits, checks"],
  ["GPU sharing", "#/gpu-sharing", "This PC: who may use the graphics card, and why"], ["Pause apps for games", "#/gpu-sharing", "This PC › GPU sharing"], ["Who goes first", "#/gpu-sharing", "This PC › GPU sharing"], ["PC checkup", "#/pc", "This PC › Overview: settings that hold your PC back"], ["What's wrong", "#/trouble", "This PC: say what's wrong (no sound, printer offline), Forge checks and fixes"], ["Troubleshoot", "#/trouble", "This PC › What's wrong"], ["Explain an error code", "#/trouble", "This PC › What's wrong: 0x80070005, Code 43, 1603"], ["Fixes Forge ran", "#/trouble", "This PC › What's wrong: the fix log"], ["PC report", "#/trouble", "This PC › What's wrong: copy or save a report"], ["Live use", "#/system", "This PC: every program, CPU, RAM, GPU, drives and network right now"], ["Task manager", "#/system", "This PC › Live use: every program, what started it, End"], ["Start-up", "#/startup", "This PC: what starts with Windows, each with a switch"], ["Games", "#/games", "This PC: how each game runs, Game time while you play"], ["Game time", "#/games", "This PC › Games: what Forge holds off while you play"], ["Hardware", "#/hardware", "This PC: graphics card, drives and network health"], ["Drive health", "#/hardware", "This PC › Hardware"], ["Network", "#/hardware", "This PC › Hardware: ping and connections"], ["Changes", "#/changes", "This PC: drivers, updates and new programs, and speed over time"], ["Speed test", "#/changes", "This PC › Changes: speed over time"], ["AI use", "#/ai-use", "This PC: every app's model use, driver resets and crashes"], ["Windows events", "#/events", "This PC: the Windows event logs in plain words, with trends"], ["Event log", "#/events", "This PC: Windows events"], ["Slowdowns", "#/slowdowns", "This PC: stutters, freezes and strain you felt, what was busy, what Forge did"], ["Stutters", "#/slowdowns", "This PC: Slowdowns"], ["Models", "#/models", "This PC"], ["Forge health", "#/health", "Settings: how Forge is doing, tool use"], ["Containers", "#/containers", "Code"], ["Programs", "#/programs", "Code: programs Forge starts again after a crash or a reboot"], ["Terminal", "#/terminal", "Code: every command as it runs, and your own shells (Ctrl+`)"], ["Command history", "#/history", "Code: every command run, 90 days: rerun or save as a tool"], ["Environments", "#/environments", "Code: your conda environments"],
  ["Settings", "#/settings", "General"], ["Updates", "#/updates", "Settings"], ["Check for updates", "#/updates", "Settings"], ["Connections", "#/connections", "Settings"], ["Other AI tools", "#/ai-tools", "Settings: connect Claude Code, Gemini, Codex, Cursor; house rules"], ["Connect Claude Code", "#/ai-tools", "Settings"], ["House rules", "#/ai-tools", "Settings: rules every connected tool gets"], ["Look back", "#/lookback", "Settings"], ["Problems", "#/problems", "Settings"],
  ["Morning report", "#/report", "Home"], ["New project", "#/projects/new", "Projects"], ["Quick capture", "#/capture", "Press N"],
];
let jumpTasks = null;
// Things Ctrl+K can do, not only open: shown once you type. Each is
// [words, what it does, a few more words to match].
function jumpActions() {
  const s = status || {};
  const pause = (m, label) => ["Pause everything " + label, () => startPauseAll(m)(), "Action: tasks pause, apps wait, the graphics card is freed · pause stop focus"];
  const list = [["Open the quick panel", () => openPcPanel(), "Action: live numbers, who has the GPU, pause, new tasks · pc controls"]];
  if (s.pause_all) list.push(["Carry on now", () => act(() => api("POST", "/api/pause-all/end"), "Everything carries on")(), "Action: end Pause everything · resume unpause"]);
  else list.push(pause(30, "for 30 minutes"), pause(60, "for 1 hour"), pause(120, "for 2 hours"), pause(0, "until I say"));
  list.push(s.on_hold ? ["Start new tasks again", () => act(() => api("POST", "/api/hold", { on_hold: false }), "New tasks start again")(), "Action: new tasks on · hold resume"]
    : ["Hold new tasks", () => act(() => api("POST", "/api/hold", { on_hold: true }), "New tasks are on hold")(), "Action: running tasks carry on, nothing new starts · hold pause"]);
  list.push(["Run a PC checkup", () => act(() => api("POST", "/api/pc/look"), "Checking: it takes about half a minute")(), "Action: settings that hold your PC back · check health"],
    ["Run a speed test", () => act(async () => { const r = await api("POST", "/api/pc/speed"); if (r.ok === false) throw new Error(r.note); return r; }, (r) => r.note || "Speed test started")(), "Action: This PC › Changes · speed"]);
  // What's wrong: look into a problem straight from Ctrl+K.
  for (const [id, title, words] of TR_JUMP) list.push(["Check: " + title, () => { location.hash = "#/trouble/" + id; }, "Action: This PC › What's wrong · troubleshoot fix " + words]);
  return list;
}
function openJump() {
  if (!token || document.getElementById("jump-box")) return;
  const input = h("input", { type: "text", placeholder: "Go to a page or task, or do something (pause, hold)…", "aria-label": "Search pages and tasks", autocomplete: "off" });
  const list = h("div", { class: "jump-list", role: "listbox" });
  let rows = [], sel = 0, lastQ = "", picked = false;
  const close = () => {
    // A search that found nothing, for What you use.
    if (!picked && lastQ.length >= 3 && !rows.length) useNote("missed", lastQ.slice(0, 40), "ctrlk");
    box.remove();
  };
  const go = (href, name) => {
    picked = true;
    useNote("jump", name && name.startsWith("#") ? "A task" : name, "ctrlk");
    close();
    if (typeof href === "function") { href(); return; }
    if (location.hash === href) render(true); else location.hash = href;
  };
  const draw = () => {
    const q = input.value.trim().toLowerCase();
    lastQ = q;
    const words = q.split(/\s+/).filter(Boolean);
    const matches = (n, w) => words.every((x) => n.toLowerCase().includes(x) || w.toLowerCase().includes(x));
    const actions = q ? jumpActions().filter(([n, , w]) => matches(n, w)).map(([n, fn]) => [n, fn, "Action"]) : [];
    const pages = JUMP_PAGES.filter(([n, , w]) => !q || n.toLowerCase().includes(q) || w.toLowerCase().includes(q)).map(([n, href, w]) => [n, href, w]);
    const tasks = (jumpTasks || []).filter((t) => q && (String(t.id) === q.replace("#", "") || t.title.toLowerCase().includes(q))).slice(0, 8)
      .map((t) => ["#" + t.id + " " + t.title, "#/tasks/" + t.id, t.status]);
    rows = actions.slice(0, 4).concat(pages, tasks).slice(0, 14);
    sel = Math.min(sel, Math.max(0, rows.length - 1));
    refill(list, ...(rows.length ? rows.map(([n, href, w], i) => h("button", { type: "button", class: "jump-row" + (i === sel ? " on" : ""), role: "option", "aria-selected": i === sel ? "true" : "false",
      onclick: () => go(href, n) }, h("span", {}, n), h("span", { class: "muted small" }, w)))
      : [h("div", { class: "muted small", style: "padding:10px 14px" }, "Nothing matches.")]));
  };
  input.addEventListener("input", () => { sel = 0; draw(); });
  input.addEventListener("keydown", (e) => {
    if (e.key === "ArrowDown") { sel = Math.min(rows.length - 1, sel + 1); draw(); e.preventDefault(); }
    else if (e.key === "ArrowUp") { sel = Math.max(0, sel - 1); draw(); e.preventDefault(); }
    else if (e.key === "Enter" && rows[sel]) { go(rows[sel][1], rows[sel][0]); e.preventDefault(); }
    else if (e.key === "Escape") { close(); e.preventDefault(); }
  });
  const box = h("div", { id: "jump-box", onclick: (e) => { if (e.target === box) close(); } },
    h("div", { class: "jump-panel", role: "dialog", "aria-label": "Jump to" }, input, list,
      h("div", { class: "jump-foot muted small" }, "↑ ↓ to pick · Enter to open or do · Esc to close")));
  document.body.append(box);
  draw();
  input.focus();
  if (!jumpTasks) api("GET", "/api/tasks").then((l) => { jumpTasks = l.sort((a, b) => b.id - a.id); draw(); }).catch(() => {});
}
document.addEventListener("keydown", (e) => {
  // The Code page's editor uses Ctrl+K for "Ask about this code".
  if (e.defaultPrevented) return;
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
  // A project's summary lives on its Home.
  if (name === "projects" && parts[1] && parts[2] === "summary") {
    setProject(decodeURIComponent(parts[1]));
    location.hash = "#/";
    return;
  }
  const detail = { research: "research", tasks: "task", epics: "epic", projects: "projectSettings", mockups: "studio", code: "codeView", compare: "compareView", codelog: "codeLog" };
  view = { name: parts[1] && detail[name] ? detail[name] : name, arg: parts[1] || null };
  if (view.arg) view.arg = decodeURIComponent(view.arg);
  document.body.classList.toggle("mini-mode", view.name === "mini");
  if (view.name === "task" && status) markRead([Number(view.arg)]).catch(() => {});
  // Which pages get opened, and for how long, for Health › What you use.
  useOnRoute(view.name);
  if (token) api("POST", "/api/use", { page: view.name }).catch(() => {});
  if (pcPanelOpen) closePcPanel();
  const section = pageGroup(view.name).nav;
  for (const a of document.querySelectorAll("#nav a[data-view]")) {
    a.classList.toggle("active", a.dataset.view === section);
  }
  render(true);
  drawTerminal();
}

let renderSeq = 0;
async function render(fresh) {
  if (!status) return;
  const seq = ++renderSeq;
  const views = { mini, research, oldchats: oldChatsPage, home, inbox, activity, board, noticed: noticedPage, connections: connectionsPage, tasks, task, epics, epic, report, reports: reportsPage, playbooks, models, memory, docs: docsPage, containers, terminal: terminalPage, tools: toolsPage, runbooks: runbooksPage, history: historyPage, environments: environmentsPage, programs: programsPage, health, system, "ai-use": aiUsePage, events: winlogPage, slowdowns: slowdownsPage, pc: pcOverview, trouble: troublePage, startup: startupPage, games: pcGames, hardware: pcHardware, changes: pcChanges, problems, settings, updates: updatesPage, "gpu-sharing": gpuSharingPage, controls: controlsPage, "ai-tools": aiToolsPage, schedules, editor: codePage, preview: previewPage, lookback, projectSettings, mockups, studio, capture, codeView, compareView, codeLog };
  const fn = views[view.name] || home;
  try {
    let node = await fn(view.arg, fresh);
    if (seq !== renderSeq || !node) return;
    const tabs = pageTabs(view.name);
    const deep = isDeep(view.name);
    // The switch shows only where Deep changes something on the page.
    const sw = hasDeepParts(node) ? detailSwitch(view.name) : null;
    if (tabs) { if (sw) tabs.append(sw); node = h("div", {}, tabs, node); }
    else if (sw) node = h("div", {}, h("div", { class: "page-head" }, sw), node);
    const main = document.getElementById("main");
    main.classList.toggle("deep", deep);
    // Keep what the person is typing when the page refreshes itself.
    const keep = [...main.querySelectorAll("[data-keep]")].map((el) => [el.dataset.keep, el.type === "checkbox" ? el.checked : el.value]);
    const focused = document.activeElement && document.activeElement.dataset.keep;
    // Where the caret was in the box you are typing in, so the redraw puts it
    // back there and not at the end of the text.
    const caret = focused ? caretOf(document.activeElement) : null;
    addHelp(node);
    const before = keepPlace(main);
    refill(main, node);
    for (const [k, v] of keep) {
      const el = main.querySelector(`[data-keep="${k}"]`);
      if (el && el.type === "checkbox") el.checked = v;
      else if (el && v) el.value = v;
    }
    putPlace(main, before);
    useWatchCards(main);
    // Deep opens its sections when the page or the switch changes; after
    // that, what you open or close stays as you left it.
    const deepKey = view.name + "/" + view.arg + "/" + deep;
    if (deep && deepKey !== lastDeepKey) for (const d of main.querySelectorAll("details[data-deep-open]")) d.open = true;
    lastDeepKey = deepKey;
    if (focused) { const el = main.querySelector(`[data-keep="${focused}"]`); if (el) { el.focus({ preventScroll: true }); putCaret(el, caret); } }
  } catch (e) {
    handleError(e);
  }
}

// The caret, selection and scroll of a text box, kept across a redraw.
function caretOf(el) {
  try {
    if (typeof el.selectionStart !== "number") return null;
    return { start: el.selectionStart, end: el.selectionEnd, dir: el.selectionDirection || "none", top: el.scrollTop, left: el.scrollLeft };
  } catch (_) { return null; }
}
function putCaret(el, c) {
  if (!c) return;
  try {
    const n = el.value.length;
    el.setSelectionRange(Math.min(c.start, n), Math.min(c.end, n), c.dir);
    el.scrollTop = c.top; el.scrollLeft = c.left;
  } catch (_) { /* a select or checkbox has no caret */ }
}

// ---------- Simple / Deep ----------

// Each page opens Simple (what you need to decide or know) or Deep (the
// working underneath: tool calls, raw numbers, evidence). The switch is
// per page and remembered; Settings sets what pages start as. Parts of a
// page marked .deep-only show only in Deep; <details data-deep-open> open
// by themselves in Deep.
let lastDeepKey = "";
const DEEP_PARTS = ".deep-only, .simple-only, details[data-deep-open]";
function hasDeepParts(node) { return !!(node && node.querySelector && node.querySelector(DEEP_PARTS)); }
function detailPage(name) { return PAGE_OF[name] || name; }
function isDeep(name) {
  const own = readStore("forge-detail:" + detailPage(name));
  return (own || readStore("forge-detail-default") || "simple") === "deep";
}
function detailSwitch(name) {
  const deep = isDeep(name);
  const set = (m) => () => { writeStore("forge-detail:" + detailPage(name), m); render(); };
  return h("div", { class: "seg detail-switch", role: "group", "aria-label": "How much detail" },
    h("button", { type: "button", class: deep ? "" : "on", "aria-pressed": deep ? "false" : "true", title: "What you need to decide or know", onclick: set("simple") }, "Simple"),
    h("button", { type: "button", class: deep ? "on" : "", "aria-pressed": deep ? "true" : "false", title: "Also the working underneath: tool calls, raw numbers, evidence", onclick: set("deep") }, "Deep"));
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
  // Only a task's page gets the page-wide "New output" button.
  if (view.name !== "task") hidePageNew();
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
function hidePageNew() { pageNew = false; const b = document.getElementById("page-new"); if (b) b.hidden = true; }
window.addEventListener("hashchange", hidePageNew);
window.addEventListener("hashchange", () => pausedSign(false));

// While you are using the page (a list is open, you are typing, picking,
// or selecting text), the 2-second redraw waits so nothing closes or moves
// under you.
let pointerHeld = false;
document.addEventListener("pointerdown", () => { pointerHeld = true; }, true);
document.addEventListener("pointerup", () => { pointerHeld = false; }, true);
document.addEventListener("pointercancel", () => { pointerHeld = false; }, true);
// Typing: a box you typed in within the last few seconds, or one where an
// input method (e.g. emoji or accented letters) is still composing, holds the
// redraw, so Ctrl+Z keeps working while you write and nothing interrupts a
// word half made. A box Forge doesn't keep (an inline editor opened with a
// button, such as Edit and branch) holds it for as long as it has text you
// typed and haven't sent, so clicking elsewhere doesn't wipe it.
const TYPING_HOLD_MS = 8000;
let lastTyped = 0;
let composing = false;
const NOT_TEXT = new Set(["checkbox", "radio", "file", "hidden", "range", "color", "button", "submit"]);
const isTextBox = (el) => !!el && (el.tagName === "TEXTAREA" || (el.tagName === "INPUT" && !NOT_TEXT.has(el.type)));
document.addEventListener("input", (e) => {
  if (!isTextBox(e.target)) return;
  lastTyped = Date.now();
  if (!e.target.dataset.keep) e.target.dataset.typed = "1";
}, true);
// Ticks and picks that wait for a Save or Start button (inside a part marked
// data-hold) are unsent too, until the page is drawn again.
document.addEventListener("change", (e) => {
  const el = e.target;
  if (el.dataset && !isTextBox(el) && !el.dataset.keep && el.closest("[data-hold]")) el.dataset.typed = "1";
}, true);
const isUnsent = (el) => !el.dataset.keep && (!isTextBox(el) || !!el.value.trim());
document.addEventListener("compositionstart", () => { composing = true; }, true);
document.addEventListener("compositionend", () => { composing = false; lastTyped = Date.now(); }, true);
function typingHolds(main, active, now, typed = lastTyped, comp = composing) {
  if (active && main.contains(active) && isTextBox(active) && (comp || now - typed < TYPING_HOLD_MS)) return true;
  for (const el of main.querySelectorAll("[data-typed]")) if (isUnsent(el)) return true;
  return false;
}
// Unsent text or a pick Forge doesn't keep holds the redraw for as long as
// it is there, so say so: a small sign at the bottom, with a way to update
// anyway. Brief holds (a click, a few seconds of typing) show nothing.
const PAUSED_SIGN_MS = 6000;
let heldSince = 0;
function heldByUnsent() {
  const main = document.getElementById("main");
  if (!main) return false;
  return [...main.querySelectorAll("[data-typed]")].some(isUnsent);
}
function pausedSign(held, now = Date.now()) {
  let el = document.getElementById("paused-sign");
  if (!held) { heldSince = 0; if (el) el.hidden = true; return; }
  if (!heldSince) heldSince = now;
  if (now - heldSince < PAUSED_SIGN_MS) return;
  if (!el) {
    el = h("div", { id: "paused-sign", class: "paused-sign", role: "status" },
      h("span", {}, "Updates to this page are paused while something you typed or picked here isn't sent."),
      h("button", { type: "button", class: "small", title: "Redraw the page now; what you typed or picked and haven't sent is lost", onclick: () => { document.querySelectorAll("#main [data-typed]").forEach((b) => { delete b.dataset.typed; }); pausedSign(false); render(); } }, "Update anyway"));
    document.body.append(el);
  }
  el.hidden = false;
}

function busyOnPage() {
  const main = document.getElementById("main");
  if (!main) return false;
  if (pointerHeld || boardDrag) return true;
  const a = document.activeElement;
  if (a && main.contains(a) && (a.tagName === "SELECT" || (isTextBox(a) && !a.dataset.keep))) return true;
  if (typingHolds(main, a, Date.now())) return true;
  const sel = window.getSelection && window.getSelection();
  return !!(sel && !sel.isCollapsed && main.contains(sel.anchorNode));
}
