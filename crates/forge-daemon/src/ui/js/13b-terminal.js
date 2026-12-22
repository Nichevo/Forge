// ---------- Terminal panel ----------

// Every command a task runs shows here as it prints, with your own shells
// alongside. The panel sits at the bottom of every page and hides to a
// thin bar. By itself it opens only on the page of the task whose command
// waits for an answer (elsewhere the bar lights up, and Home lists it under
// Needs you), and closes back to the bar when that ends. Every page starts
// with it hidden; what you pick is remembered per page. Ctrl+` shows or
// hides it.
//
// The screen is xterm.js in a sandboxed frame (/terminal-frame) with no
// network and no access to this window: output is posted in, keys and
// sizes come back.
const term = {
  list: [], waiting: 0, running: 0, shells: 0, wait: 20, windows: false,
  tab: null, shown: null, from: {}, ended: {},
  frame: null, ready: false, queue: [],
  el: null, head: null, body: null, foot: null,
  auto: new Set(), autoOpened: null, temp: null,
  polling: false, typed: "", typeTimer: null, sizeFor: null,
};

// On a phone the panel would cover half the screen, so there it only lights
// the bar unless you choose otherwise. On a computer it opens on the task's
// own page ("task"), or on any page if you pick "open".
function termAutoMode() { return readStore("forge-term-auto") || (window.matchMedia && window.matchMedia("(max-width: 760px)").matches ? "light" : "task"); }
function termKey() { return "forge-term:" + (view.name === "task" || view.name === "epic" ? view.name : detailPage(view.name)); }
function termOpen() {
  if (view.name === "terminal") return true;
  if (term.temp !== null) return term.temp;
  const own = readStore(termKey());
  return own === "open";
}
function setTermOpen(open) {
  term.temp = null;
  term.autoOpened = null;
  writeStore(termKey(), open ? "open" : "hidden");
  if (open) loadTerminal().then(drawTerminal).catch(() => {});
  drawTerminal();
}

// The sessions this page cares about: an epic's own on its page, a task's
// own on its page, every one elsewhere.
function termScope(list) {
  if (view.name === "epic") return list.filter((s) => String(s.epic_id) === String(view.arg));
  if (view.name === "task") return list.filter((s) => String(s.task_id) === String(view.arg));
  return list;
}

async function loadTerminal() {
  const r = await api("GET", "/api/terminal");
  term.list = r.sessions || [];
  term.waiting = r.waiting || 0;
  term.shells = r.shells || 0;
  term.wait = r.answer_wait_seconds || 20;
  term.windows = !!r.windows;
  term.running = term.list.filter((s) => !s.ended).length;
  return r;
}

// On every status refresh: counts for the bar, the list when open, and
// opening by itself when a command waits for you.
async function terminalTick() {
  const t = (status && status.terminal) || { running: 0, waiting: 0 };
  term.running = t.running;
  term.waiting = t.waiting;
  const want = termOpen() || t.waiting > 0 || t.running > 0 || term.autoOpened !== null;
  if (want) await loadTerminal();
  const mode = termAutoMode();
  // Home already lists a waiting command under Needs you.
  if ((mode === "open" && view.name !== "home") || (mode === "task" && (view.name === "task" || view.name === "epic"))) {
    const ask = termScope(term.list).find((s) => !s.ended && s.waiting && !term.auto.has(s.id));
    if (ask) {
      term.auto.add(ask.id);
      if (!termOpen()) { term.temp = true; term.autoOpened = ask.id; }
      termSelect(ask.id);
    }
  }
  // Opened by itself for a command that has ended: back to the bar.
  if (term.autoOpened !== null) {
    const s = term.list.find((x) => x.id === term.autoOpened);
    if (!s || s.ended) { term.autoOpened = null; term.temp = null; }
  }
  drawTerminal();
}

// The panel, made once; its parts are redrawn, its screen never moved.
function terminalEl() {
  if (term.el) return term.el;
  term.head = h("div", { class: "term-head" });
  term.frame = h("iframe", { src: "/terminal-frame", sandbox: "allow-scripts", class: "term-frame", title: "Terminal output" });
  term.body = h("div", { class: "term-body" }, term.frame);
  term.foot = h("div", { class: "term-foot" });
  term.el = h("section", { id: "terminal", class: "terminal", "aria-label": "Terminal" }, term.head, term.body, term.foot);
  document.body.append(term.el);
  window.addEventListener("message", (e) => {
    if (!term.frame || e.source !== term.frame.contentWindow) return;
    const m = e.data || {};
    if (m.type === "ready") { term.ready = true; for (const q of term.queue.splice(0)) term.frame.contentWindow.postMessage(q, "*"); }
    else if (m.type === "input" && typeof m.data === "string") termType(m.data);
    else if (m.type === "size") termResize(m.cols, m.rows);
  });
  return term.el;
}
function toFrame(msg) {
  if (term.ready) term.frame.contentWindow.postMessage(msg, "*");
  else term.queue.push(msg);
}

// Keys from the screen go to a shell, a few at a time.
function termType(data) {
  term.typed += data;
  clearTimeout(term.typeTimer);
  term.typeTimer = setTimeout(() => {
    const text = term.typed;
    term.typed = "";
    if (term.shown !== null && text) api("POST", "/api/terminal/" + term.shown + "/input", { text }).catch((e) => toast(e.message, true));
  }, 25);
}
function termResize(cols, rows) {
  const s = term.list.find((x) => x.id === term.shown);
  if (!s || !s.terminal || s.ended) return;
  const key = s.id + ":" + cols + "x" + rows;
  if (term.sizeFor === key) return;
  term.sizeFor = key;
  api("POST", "/api/terminal/" + s.id + "/resize", { cols, rows }).catch(() => {});
}

// Show a session on the screen, from its start.
function termSelect(id) {
  term.tab = id;
  term.from[id] = 0;
  term.shown = null;
  pollTerminal();
}
function openTerminal(id) {
  if (!termOpen()) { term.temp = true; }
  loadTerminal().then(() => { termSelect(id); drawTerminal(); }).catch((e) => toast(e.message, true));
}
async function openShell(body) {
  const r = await api("POST", "/api/terminal/shell", body);
  openTerminal(r.id);
  return r;
}

// While the panel is open: read what the shown session printed since last
// time, about three times a second.
async function pollTerminal() {
  if (term.polling) return;
  term.polling = true;
  try {
    while (termOpen() && term.tab !== null) {
      const id = term.tab;
      const s = term.list.find((x) => x.id === id);
      if (term.shown !== id) {
        terminalEl();
        toFrame({ type: "reset", keys: !!(s && s.terminal && !s.ended), eol: !(s && s.terminal) });
        term.shown = id;
        term.sizeFor = null;
      }
      let c = null;
      try { c = await api("GET", "/api/terminal/" + id + "?from=" + (term.from[id] || 0)); } catch (e) { if (e instanceof NeedToken) throw e; }
      if (term.tab !== id) continue;
      if (!c) break;
      if (c.skipped && (term.from[id] || 0) > 0) toFrame({ type: "write", data: "\r\n[earlier output no longer kept]\r\n" });
      if (c.data) toFrame({ type: "write", data: c.data });
      term.from[id] = c.next;
      const wasEnded = !!term.ended[id];
      term.ended[id] = !!c.info.ended;
      const i = term.list.findIndex((x) => x.id === id);
      if (i >= 0) term.list[i] = Object.assign({}, term.list[i], c.info);
      if (c.info.ended && !wasEnded) drawTerminal();
      if (c.info.ended && !c.data) break;
      await new Promise((r) => setTimeout(r, c.data ? 150 : 350));
    }
  } finally {
    term.polling = false;
  }
}

function termTitle(s) {
  const what = s.kind === "shell" ? s.title : (s.task_id ? "#" + s.task_id + " " : "") + s.title.split("\n")[0];
  return what.length > 44 ? what.slice(0, 43) + "…" : what;
}
function termState(s) {
  if (s.ended) return s.exit_code === null || s.exit_code === undefined ? "ended" : s.exit_code === 0 ? "done" : "exit " + s.exit_code;
  if (s.waiting) return s.waiting.wants === "secret" ? "asks for a password" : "waiting for you";
  return s.kind === "shell" ? "open" : "running";
}

function drawTerminal() {
  if (!status) return;
  const el = terminalEl();
  const open = termOpen();
  const scope = termScope(term.list);
  const running = scope.filter((s) => !s.ended);
  const waiting = running.filter((s) => s.waiting);
  // Nothing to show and hidden: not even the bar.
  const quiet = !open && !running.length && !term.waiting;
  el.hidden = quiet;
  el.classList.toggle("open", open);
  el.classList.toggle("full", view.name === "terminal");
  el.classList.toggle("attention", !open && (waiting.length > 0 || term.waiting > 0));
  document.body.classList.toggle("term-open", !quiet && open);
  document.body.classList.toggle("term-bar", !quiet && !open);
  if (quiet) return;
  if (!open) {
    const ask = waiting[0];
    const last = running[0];
    refill(term.head,
      h("b", {}, "Terminal"),
      h("span", { class: "muted small" }, running.length ? running.length + " running" : "Nothing running"),
      waiting.length > 0 && h("span", { class: "term-ask" }, waiting.length === 1 ? "1 waiting for an answer" : waiting.length + " waiting for an answer"),
      h("span", { class: "term-line" }, ask ? "▸ " + termTitle(ask) + " · " + ask.waiting.prompt : last ? "▸ " + termTitle(last) + (last.last_line ? " · " + last.last_line : "") : ""),
      h("button", { type: "button", class: "small", title: "Show the Terminal panel (Ctrl+`)", onclick: () => { if (ask) term.tab = ask.id; setTermOpen(true); } }, "Show ▴"));
    term.body.hidden = true;
    term.foot.hidden = true;
    return;
  }
  term.body.hidden = false;
  term.foot.hidden = false;
  // The tab shown: the one picked, else one waiting, else the newest.
  if (term.tab === null || !term.list.some((s) => s.id === term.tab)) {
    const pick = waiting[0] || running[0] || scope[0];
    if (pick) termSelect(pick.id);
    else term.tab = null;
  } else if (!term.polling) pollTerminal();
  // The one shown stays a tab, even when it is from elsewhere.
  const shownTabs = scope.slice(0, 10);
  const picked = term.list.find((s) => s.id === term.tab);
  if (picked && !shownTabs.includes(picked)) shownTabs.unshift(picked);
  const tabs = shownTabs.map((s) => h("button", { type: "button", role: "tab", "aria-selected": s.id === term.tab ? "true" : "false",
    class: "term-tab" + (s.id === term.tab ? " on" : "") + (s.waiting ? " ask" : "") + (s.ended ? " ended" : ""),
    title: s.title + " · " + s.place, onclick: () => { termSelect(s.id); drawTerminal(); } },
    termTitle(s), h("span", { class: "term-state" }, " · " + termState(s) + (s.reconnected && !s.ended ? " · kept" : ""))));
  refill(term.head,
    h("b", {}, "Terminal"),
    h("div", { class: "term-tabs", role: "tablist" }, tabs.length ? tabs : h("span", { class: "muted small" }, view.name === "epic" ? "This epic has run no commands in the last hour." : "No commands in the last hour.")),
    newShellPicker(),
    select([["task", "Opens on the task's own page"], ["open", "Opens on any page when something needs you"], ["light", "Only lights up the bar"], ["never", "Never opens by itself"]], termAutoMode(),
      { class: "small term-auto", "aria-label": "When the panel opens by itself", onchange: (e) => { writeStore("forge-term-auto", e.target.value); } }),
    view.name !== "terminal" && h("button", { type: "button", class: "small", title: "Open the Terminal in a window of its own, for a second screen", onclick: () => window.open(location.pathname + "#/terminal", "forge-terminal", "width=1000,height=640") }, "Pop out"),
    view.name !== "terminal" && h("button", { type: "button", class: "small", title: "Hide the panel to a bar (Ctrl+`)", "aria-label": "Hide the Terminal panel", onclick: () => setTermOpen(false) }, "Hide ▾"));
  refill(term.foot, termFoot(term.list.find((s) => s.id === term.tab)));
}

// New shell: this PC's shells, and on an epic's page a shell inside its
// container. Only on this PC: the service refuses others.
function newShellPicker() {
  const opts = [["", "New shell…"]];
  if (term.windows) opts.push(["powershell", "PowerShell"], ["cmd", "Command Prompt"], ["wsl", "WSL"]);
  else opts.push(["sh", "Shell"]);
  if (view.name === "epic") opts.push(["container", "Shell in this epic's container"]);
  // Your conda environments, once Forge has looked (it looks the first
  // time the panel opens).
  if (condaCache.names) for (const n of condaCache.names) opts.push(["conda:" + n, "conda: " + n]);
  else condaNames().catch(() => {});
  return select(opts, "", { class: "small", "aria-label": "Open a new shell", onchange: (e) => {
    const shell = e.target.value;
    e.target.value = "";
    if (!shell) return;
    const body = shell.startsWith("conda:") ? { conda_env: shell.slice(6), source: "conda " + shell.slice(6) } : { shell };
    if (view.name === "epic") body.epic = Number(view.arg);
    if (view.name === "task") body.task = Number(view.arg);
    if (currentProject) body.project = currentProject;
    act(() => openShell(body), "Shell open")();
  } });
}

// Under the screen: what you can do with the session shown.
function termFoot(s) {
  if (!s) return h("span", { class: "muted small" }, "Commands tasks run show here as they print. Open a shell with New shell.");
  const where = h("span", { class: "muted small term-where", title: s.place }, s.contained ? "In its container " + s.place : s.place);
  const stop = !s.ended && h("button", { type: "button", class: "small danger", onclick: act(() => api("POST", "/api/terminal/" + s.id + "/stop"), s.kind === "shell" ? "Closed" : "Stopped") }, s.kind === "shell" ? "Close" : "Stop");
  if (s.ended) {
    const away = s.reconnected && new Date(s.ended) <= new Date(s.reconnected);
    return h("div", { class: "row" }, where, h("span", { class: "muted small" }, (away ? "Ended while Forge was stopped, " : "Ended ") + ago(s.ended) + (s.exit_code !== null && s.exit_code !== undefined ? " · exit code " + s.exit_code : "") + (away ? " · its last output is above" : "")),
      s.command ? h("button", { type: "button", class: "small", title: "Run it again in a shell, where it ran", onclick: act(() => rerun({ command: s.command, source: s.source, contained: s.contained, place: s.place }), "Running again") }, "Run again") : "",
      s.command ? h("a", { href: "#/history", class: "small" }, "History") : "");
  }
  if (s.terminal) return h("div", { class: "row" }, where, termKeptNote(s), h("span", { class: "muted small" }, "Keys go straight to it. Forge doesn't keep what you type."), stop);
  if (!s.accepts_input) return h("div", { class: "row" }, where, h("span", { class: "muted small" }, s.contained ? "Shown live; commands in a container take no typing." : "Its input is closed: it gets no more answers."), stop);
  const send = (text) => act(() => api("POST", "/api/terminal/" + s.id + "/input", { text }), "Sent");
  const line = h("input", { type: "text", class: "term-input", "data-keep": "term-input-" + s.id, placeholder: "Type into it: goes to the command, not the model", "aria-label": "Type into the command",
    onkeydown: (e) => { if (e.key === "Enter") { send(e.target.value + "\n")(); e.target.value = ""; } } });
  const w = s.waiting;
  const left = w ? Math.max(0, term.wait - Math.round((Date.now() - new Date(w.since).getTime()) / 1000)) : 0;
  return h("div", { class: "term-answer" },
    w && h("div", { class: "term-wait" + (w.wants === "secret" ? " secret" : "") },
      w.wants === "secret"
        ? "It asks for a password or a code. Forge never types those: type it below yourself, or stop it and the task will hand it to you."
        : "It's waiting for an answer: “" + w.prompt + "”. " + (left > 0 ? "If nobody answers, it gets its default in about " + left + " s." : "It gets its default answer next."),
      w.wants === "yes_no" && h("span", { class: "row", style: "gap:6px" },
        h("button", { type: "button", class: "small primary", onclick: send("y\n") }, "Answer y"),
        h("button", { type: "button", class: "small", onclick: send("n\n") }, "Answer n"),
        h("button", { type: "button", class: "small", title: "Close its input now: it takes its default", onclick: act(() => api("POST", "/api/terminal/" + s.id + "/close-input"), "It gets its default") }, "Use its default"))),
    h("div", { class: "row" }, where, line,
      h("button", { type: "button", class: "small", onclick: () => { send(line.value + "\n")(); line.value = ""; } }, "Send"), stop));
}

// A shell under a keeper carries on when Forge restarts: say so, and say
// when it was picked up again.
function termKeptNote(s) {
  if (!s.kept) return "";
  if (s.reconnected) return h("span", { class: "term-kept back", title: "It kept running while Forge was stopped; what it printed meanwhile is above." }, "Kept running while Forge restarted · picked up " + ago(s.reconnected));
  return h("span", { class: "term-kept", title: "It runs under a keeper of its own, so an update or a restart of Forge doesn't stop it." }, "Keeps running if Forge restarts");
}

// This PC › Terminal: every session, with the panel open full height.
async function terminalPage() {
  await loadTerminal();
  setTimeout(drawTerminal, 0);
  const rows = term.list.map((s) => h("tr", {},
    h("td", {}, h("code", {}, termTitle(s))),
    h("td", {}, s.task_id ? h("a", { href: "#/tasks/" + s.task_id }, s.task_title || "Task " + s.task_id) : s.kind === "shell" ? "You" : "–"),
    h("td", { class: "muted small" }, s.contained ? "container" : "this PC"),
    h("td", {}, termState(s)),
    h("td", {}, h("button", { type: "button", class: "small", onclick: () => openTerminal(s.id) }, "Show"))));
  return h("div", {},
    h("div", { class: "card" },
      h("h3", { style: "margin-top:0" }, "Terminal"),
      h("p", { class: "muted small" }, "Every command tasks run, as it prints, and your own shells. The panel below is the same one every page has; here it fills the window, so you can pop it out to a second screen."),
      rows.length ? h("div", { class: "table-wrap" }, h("table", {}, h("tr", {}, h("th", {}, "Command"), h("th", {}, "Task"), h("th", {}, "Where"), h("th", {}, "State"), h("th", {}, "")), rows))
        : empty("Nothing has run in the last hour.")));
}

document.addEventListener("keydown", (e) => {
  if (e.ctrlKey && (e.key === "`" || e.code === "Backquote")) {
    e.preventDefault();
    if (view.name !== "terminal") setTermOpen(!termOpen());
  }
});

// ---------- a step only you can do ----------

// A task's hand_to_you: the command, why only you can run it, and ways to
// run it: copy it, open it in a terminal window of its own, or run it in
// the Terminal panel. Then say it's done (with what it printed, if you
// like) or skip it.
function handoffCard(t, m, open) {
  const hd = m.asked.handoff;
  const q = (m.asked.questions || [])[0] || {};
  const out = h("textarea", { rows: 3, "data-keep": "handoff-" + t.id, spellcheck: "false", placeholder: "What it printed (optional). Don't paste passwords or keys." });
  const answer = (text) => act(async () => {
    let body = text;
    if (out.value.trim() && text !== "Skip this step") body += "\nWhat it printed:\n" + out.value.trim().slice(0, 8000);
    const r = await api("POST", `/api/tasks/${t.id}/notes`, { kind: "answer", body });
    out.value = "";
    return r;
  }, text === "Skip this step" ? "Skipped; the task carries on" : "Thanks; the task checks and carries on");
  const copy = () => navigator.clipboard.writeText(hd.command).then(() => toast("Copied"), () => toast("Copy didn't work: select the command and copy it", true));
  return h("div", { class: "qcard handoff" + (open ? " open" : "") },
    h("p", { class: "q-intro" }, m.asked.intro),
    q.why && h("div", { class: "q-why" }, "Why only you: " + q.why),
    h("div", { class: "handoff-cmd" }, h("code", {}, hd.command), h("button", { type: "button", class: "small", onclick: copy }, "Copy")),
    h("div", { class: "muted small" }, "In " + hd.folder + (hd.check ? " · then it checks: " + hd.check : "")),
    open && h("div", { class: "row", style: "gap:8px;flex-wrap:wrap;margin-top:8px" },
      h("button", { type: "button", class: "primary", title: "Opens Windows Terminal in the task's folder with the command run; it stays open", onclick: act(() => api("POST", "/api/terminal/outside", { task: t.id, command: hd.command }), "Opened a terminal window") }, "Open a terminal here"),
      h("button", { type: "button", title: "Runs it in a shell in the Terminal panel at the bottom", onclick: act(() => openShell({ task: t.id, command: hd.command }), "Running in the Terminal panel") }, "Run it in the Terminal panel")),
    open && h("div", { class: "q-foot" }, out,
      h("div", { class: "row", style: "margin-top:8px;gap:10px;flex-wrap:wrap" },
        h("button", { class: "primary", onclick: answer("I've done it") }, "I've done it, carry on"),
        h("button", { onclick: answer("Skip this step") }, "Skip this step"))));
}

// A running task's command, one line, for its card.
function liveLine(r) {
  if (!r || !r.live) return null;
  const w = r.live.waiting;
  return h("span", { class: "live-line" + (w ? " ask" : ""), title: "Its command, as it prints" }, "▸ " + (w ? r.live.line.split(" · ")[0] + " · " + w.prompt : r.live.line));
}
