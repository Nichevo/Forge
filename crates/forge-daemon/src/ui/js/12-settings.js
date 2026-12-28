// ---------- Updates ----------

// Settings › Updates: its own tab, so it is easy to find.
async function updatesPage() {
  let mine = null;
  try { mine = await api("GET", "/api/changelog"); } catch (e) { if (e instanceof NeedToken) throw e; }
  const earlier = (mine && mine.earlier) || [];
  return h("div", {}, h("h1", {}, "Updates"), updateCard(status),
    mine && mine.notes && h("div", {},
      h("h2", {}, "What's new in " + mine.version, mine.date && h("span", { class: "muted changelog-date" }, releaseDay(mine.date))),
      h("div", { class: "card changelog" }, markdown(mine.notes))),
    earlier.length > 0 && h("div", {},
      h("h2", {}, "Earlier updates"),
      h("p", { class: "muted small" }, earlier.length + " earlier versions, newest first. Open one to read what it changed."),
      h("div", { id: "earlier-updates" }, earlierUpdates(earlier, 15))));
}

// "Sat 19 Dec 2026" from "2026-12-19" (noon, so no time zone moves the day).
function releaseDay(d) {
  return new Date(d + "T12:00:00").toLocaleDateString(undefined, { weekday: "short", day: "numeric", month: "short", year: "numeric" });
}

// Each earlier version folded to its date and headlines (the bold start of
// each line), so a long history can be skimmed and opened where it matters.
function earlierUpdates(list, shown) {
  const rows = list.slice(0, shown).map((e) => {
    const heads = [...e.notes.matchAll(/^- \*\*(.+?)\*\*/gm)].map((m) => m[1].replace(/[.:]$/, ""));
    return h("details", { class: "card changelog-old", "data-keep": "update-" + e.version },
      h("summary", {},
        h("b", {}, e.version), " ",
        h("span", { class: "muted" }, e.date ? releaseDay(e.date) : ""),
        heads.length > 0 && h("div", { class: "small changelog-heads" }, heads.join(" · "))),
      h("div", { class: "changelog" }, markdown(e.notes)));
  });
  const more = list.length - shown;
  return [...rows, more > 0 && h("button", { onclick: () => refill(document.getElementById("earlier-updates"), ...earlierUpdates(list, list.length)) },
    "Show " + more + " older versions")];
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
      h("p", { class: "muted small" }, "You have " + s.version + ". Update now downloads it, restarts Forge and the tray icon, and this window reconnects by itself. If a task is working, Update when tasks finish waits for it; tasks waiting for your answer ask again afterwards."),
      u.notes && h("div", { class: "changelog" }, markdown(u.notes.slice(0, 4000))),
      s.update_when_quiet ? h("div", { class: "banner row spread" },
        h("span", {}, "Updating when the running tasks finish (asked " + ago(s.update_when_quiet) + "). Nothing new starts until then."),
        h("span", { class: "row" },
          h("button", { class: "small", onclick: act(() => startUpdate(true), "Updating now") }, "Update now anyway"),
          h("button", { class: "small", onclick: act(() => api("POST", "/api/update/install", { cancel: true }), "Not updating; tasks start again") }, "Cancel")))
      : h("div", { class: "row" },
        working(s) ? h("button", { class: "primary", disabled: !!updateWatch, title: "Nothing new starts; Forge updates as soon as no task is working",
          onclick: act(() => api("POST", "/api/update/install", { when_quiet: true }), "Forge updates when the running tasks finish") }, "Update when tasks finish")
          : h("button", { class: "primary", disabled: !!updateWatch, onclick: act(() => startUpdate(false)) }, "Update now"),
        working(s) > 0 && h("button", { disabled: !!updateWatch, onclick: act(() => startUpdate(true)) }, "Stop them and update now"),
        checkBtn,
        h("a", { href: u.page, target: "_blank", rel: "noopener" }, "What's new")))
    : h("div", { class: "row spread" },
      h("span", {}, "Forge " + s.version + " is up to date. It checks once a day."),
      checkBtn),
    checked);
}

// Tasks working now (not counting ones waiting for your answer).
function working(s) { return (s.running || []).filter((t) => !t.waiting).length; }

async function startUpdate(force) {
  const busy = working(status);
  if (force && busy && !confirm(busy + " task(s) are working. Stop them and update now? They run again after the update.")) throw new Error("Not updating.");
  const r = await api("POST", "/api/update/install", { now: true });
  updateWatch = { from: status.version, to: r.to, stage: "starting", message: "Starting the update", started: Date.now() };
  drawUpdatePanel();
  setTimeout(followUpdate, 1000);
}

async function followUpdate() {
  const w = updateWatch;
  if (!w) return;
  let r;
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
  try { value ? sessionStorage.setItem(key, value) : sessionStorage.removeItem(key); } catch { /* private window: not kept */ }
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
  refill(panel, ...[
    h("h3", {}, title),
    h("div", { class: "small" }, w.message || ""),
    !ended && w.stage !== "done" && h("div", { class: "bar busy" }, h("div", {})),
    w.stage === "failed" && h("p", { class: "small muted" }, "Forge is still on " + w.from + " and nothing was changed. Try again, or run forge update in PowerShell to see every step."),
    w.log && h("pre", { class: "small" }, w.log),
    ended && h("div", { class: "row", style: "margin-top:8px" },
      w.stage === "failed" && h("button", { class: "small primary", onclick: act(async () => { updateWatch = null; drawUpdatePanel(); await startUpdate(true); }) }, "Try again"),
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
// Settings › Research pair: when the drafter and reviewer stop.
async function pairSettings() {
  const s = (await api("GET", "/api/pair")).settings;
  const num = (v, min, max) => h("input", { type: "number", min: String(min), max: String(max), value: String(v), style: "width:5em" });
  const th = num(s.threshold, 50, 100), rounds = num(s.max_rounds, 1, 10), mins = num(s.max_minutes, 5, 600);
  const finish = select(await modelOptions("The drafter"), s.finish_model || "", { style: "width:auto" });
  const creative = select(PAIR_CREATIVITY.map((w, i) => [String(i + 1), w]), String(s.creativity || 3), { style: "width:auto", title: PAIR_STYLE_HELP.creativity });
  const tough = select(PAIR_TOUGHNESS.map((w, i) => [String(i + 1), w]), String(s.toughness || 3), { style: "width:auto", title: PAIR_STYLE_HELP.toughness });
  const subs = h("input", { type: "checkbox", checked: s.subquestions !== false || null });
  const subRounds = num(s.sub_rounds || 2, 1, 4);
  return h("div", { class: "card" },
    h("div", { class: "row" }, "Stop when both rate it at least ", th, "% complete, or after ", rounds, " reviews or ", mins, " minutes."),
    h("div", { class: "row", style: "margin-top:6px" }, "The final answer is written by ", finish),
    h("div", { class: "row", style: "margin-top:6px" }, "Drafter: ", creative, " Reviewer: ", tough),
    h("p", { class: "muted small" }, PAIR_STYLE_HELP.creativity + " " + PAIR_STYLE_HELP.toughness + " Each task's page can change them for that task."),
    h("p", { class: "muted small" }, "It also stops when two rounds go by without the reviewer's % rising. Pick Research pair under Options on the ask box, or on a task's page."),
    h("h3", {}, "Sub-questions settled first"),
    h("label", { class: "row", style: "gap:6px" }, subs, "Allow the pair to split off a sub-question and settle it first, in a side debate of at most ", subRounds, " reviews"),
    h("p", { class: "muted small" }, PAIR_SUB_HELP),
    h("button", { class: "small", onclick: act(() => api("POST", "/api/pair", { threshold: Number(th.value), max_rounds: Number(rounds.value), max_minutes: Number(mins.value), finish_model: finish.value || null, creativity: Number(creative.value), toughness: Number(tough.value), subquestions: subs.checked, sub_rounds: Number(subRounds.value) }), "Saved") }, "Save"));
}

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

// Settings › Window Dock: a switch for each view Forge offers the side
// dock's card, all on at first.
function dockViewSettings() {
  const card = h("div", { class: "card", id: "dock-views" }, h("div", { class: "muted small" }, "Loading…"));
  const draw = (d) => refill(card,
    d.there ? "" : h("p", { class: "muted small", style: "margin-top:0" }, "Window Dock isn't on this PC, so Forge writes nothing for it. These switches are kept for when it is."),
    h("p", { class: "muted small", style: d.there ? "margin-top:0" : null }, "The views Forge offers the dock's card. Pick one on the dock; switch off any you don't use, so the dock offers only the rest."),
    d.views.map((v) => h("label", { class: "row small", style: "gap:8px;align-items:flex-start;margin:6px 0;flex-wrap:nowrap;color:var(--text)" },
      h("input", { type: "checkbox", style: "width:auto;flex:none", checked: v.on || null, onchange: (e) => api("POST", "/api/dock/views", { id: v.id, on: e.target.checked }).then((r) => { draw(r); toast(e.target.checked ? v.name + " is on" : v.name + " is off"); }).catch(handleError) }),
      h("span", {}, h("b", {}, v.name), h("span", { class: "muted" }, " · " + v.about)))));
  api("GET", "/api/dock/views").then(draw).catch((e) => refill(card, h("div", { class: "bad-text small" }, e.message)));
  return card;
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
  const rank = ["weak-model", "no-tests", "lesson", "tool-errors", "tool-use", "correction", "hand-back", "tool", "playbook"];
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
    (r.trials || []).length ? [h("h2", {}, "Fixes on trial"), trialsTable(r)] : null,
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

// Fixes run against the held-back half of past good tasks.
function trialsTable(r) {
  const title = (id) => (r.findings.find((f) => f.id === id) || {}).title || "Finding #" + id;
  return h("div", { class: "table-wrap" }, h("table", {},
    h("tr", {}, h("th", {}, "Fix"), h("th", {}, "Held back"), h("th", {}, "Started"), h("th", {}, "Result")),
    r.trials.slice().reverse().map((t) => h("tr", {},
      h("td", {}, title(t.finding)),
      h("td", {}, t.pairs.map(([orig], i) => [i ? ", " : "", h("a", { href: "#/tasks/" + orig }, "#" + orig)])),
      h("td", {}, ago(t.started)),
      h("td", {}, t.kept == null ? pill("on trial") : h("span", { class: t.kept ? "ok-text" : "bad-text" }, t.verdict || (t.kept ? "Kept" : "Taken back")))))));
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
    opts.some((o) => o.kind === "playbook") && h("ol", { class: "small", style: "margin:6px 0" },
      opts.find((o) => o.kind === "playbook").playbook.steps.map((st) => h("li", {}, h("b", {}, "@" + st.role), " " + st.title))),
    f.status === "on trial" && h("div", { class: "muted small", style: "margin-top:6px" }, "On trial: held-back past tasks are running again with this fix. It stays only if they don't score worse."),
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

// Checks that failed once and then passed every time they ran on their own.
function flakyList(list) {
  if (!list.length) return null;
  return h("div", { class: "flaky-list", style: "margin:10px 0 4px" },
    h("h3", { style: "margin:14px 0 4px;font-size:1em" }, "Flaky checks"),
    h("p", { class: "muted small", style: "margin:0 0 6px" }, "These failed, then passed 3 times in a row when Forge ran them again on their own, so the work counted as done. A test that does this often is worth fixing."),
    list.map((f) => h("div", { class: "row spread small", style: "gap:10px;padding:4px 0;border-top:1px solid var(--line)" },
      h("div", { class: "grow" },
        h("div", {}, h("strong", {}, f.project), " ", h("code", {}, f.command)),
        h("div", { class: "muted" }, (f.times === 1 ? "Once" : f.times + " times") + ", first " + f.first + (f.last !== f.first ? ", last " + f.last : "")),
        f.sample && h("details", {}, h("summary", { class: "muted" }, "The failure"), h("pre", { class: "mono small" }, f.sample))),
      h("button", { class: "small", title: "Take it off the list once the test is fixed", onclick: act(() => api("POST", "/api/feedback/flaky/clear", { project: f.project, command: f.command }), "Taken off the list") }, "Fixed"))));
}

// Settings › Feedback loop.
async function feedbackSettings() {
  const r = await api("GET", "/api/feedback");
  const s = r.settings;
  const box = (label, on, tip) => { const c = h("input", { type: "checkbox", checked: on }); return [c, h("label", { class: "row small", style: "gap:8px", title: tip || null }, c, label)]; };
  const [proof, proofL] = box("Proof before done: models write what \"done\" means first and give evidence for each line", s.proof);
  const [guess, guessL] = box("Run the usual check (cargo test, npm test, pytest, go test) when a project sets none, where the task may run it", s.guess_check);
  const [fresh, freshL] = box("When a check passes, run it again on a fresh copy of the task's branch (git projects), so leftovers can't make it pass", s.fresh_check !== false);
  const [kept, keptL] = box("When a step changes its tests or the check, run the check with those files as they were too, and count the tests", s.kept_checks !== false, "Fewer tests, or old tests that fail on the new code, hand the work back once; after that the task tells you to look");
  const [rerun, rerunL] = box("When a check fails, run it again on its own up to 3 times, to tell a busy PC or a flaky test from a real failure", s.rerun_red !== false, "Not for checks that took over 5 minutes, or failures such as code that doesn't build");
  const [points, pointsL] = box("Number the reviewer's points and have the next try answer each one: fixed, rejected with a reason, or later", s.answer_points !== false);
  const [cites, citesL] = box("Look for an answer's quotations and links in what the task read, and send back any that aren't there", s.check_sources !== false);
  const [pages, pagesL] = box("Open a web page the task built or changed, on a phone's and a desktop's width, light and dark, before it counts as done", s.check_pages !== false);
  const [docs, docsL] = box("Read a document the task wrote back from its file and compare it with what you asked", s.read_back !== false, "The comparing model sees only your request and the file, never what the working model said about it");
  const [facts, factsL] = box("After a task you asked for, have a model on this PC suggest facts worth keeping; nothing is remembered until you press Keep", s.keep_facts !== false, "It runs while the PC is quiet, reads only your own words and what the tools on this PC showed, and never uses a cloud model");
  const [next, nextL] = box("After an answer, suggest what to ask next, in grey in the empty reply box; Tab takes it and nothing is sent by itself", s.next_ask !== false, "A model on this PC that is loaded already writes it, never a cloud model. Left unused a few times in a row, it comes less often");
  const [last, lastL] = box("After a hand-back, tell the next try what the last one did", s.last_try);
  const [gaps, gapsL] = box("Note tools models reach for and don't have (adds request_tool to tasks)", s.tool_gaps);
  const [lb, lbL] = box("Look back over past tasks once a week, while the PC is idle", s.lookback);
  const [lessons, lessonsL] = box("In the look back, let the local review model read the lowest-scored answers for lessons", s.lessons, "Uses the review model from Scoring answers, only when it is a local model");
  const [ask, askL] = box("Suggest asking Claude when work is hard for the local models, scores low, or gets stuck (adds ask_stronger_model to tasks)", s.ask_claude, r.cloud ? null : "Needs a cloud backend under [cloud] in forge.toml");
  const low = h("input", { type: "number", min: "1", max: "10", step: "0.5", value: String(s.low_score), style: "width:70px", "aria-label": "Low score" });
  const always = r.skills.map((k) => { const c = h("input", { type: "checkbox", checked: s.always.includes(k) }); c.dataset.skill = k; return c; });
  return h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, "Inside a task"),
    proofL, guessL, freshL, keptL, rerunL, pointsL, citesL, pagesL, docsL, nextL, lastL, gapsL,
    flakyList(r.flaky || []),
    h("h3", { style: "margin-top:18px" }, "Across tasks"),
    lbL, lessonsL, factsL,
    h("h3", { style: "margin-top:18px" }, "Asking Claude"),
    askL,
    !r.cloud && h("p", { class: "muted small" }, "No cloud backend is set under [cloud] in forge.toml, so nothing is suggested yet."),
    h("div", { class: "row small", style: "gap:8px" }, "Suggest it when an answer scores under", low, "out of 10"),
    h("div", { class: "small", style: "margin-top:8px" }, "Always send this kind of work to Claude, within the caps:"),
    h("div", { class: "row small", style: "gap:14px;flex-wrap:wrap" }, always.map((c) => h("label", { class: "row", style: "gap:6px" }, c, c.dataset.skill))),
    h("div", { class: "row", style: "margin-top:12px" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/feedback/settings", {
        proof: proof.checked, guess_check: guess.checked, fresh_check: fresh.checked, kept_checks: kept.checked, rerun_red: rerun.checked, answer_points: points.checked, check_sources: cites.checked, check_pages: pages.checked, read_back: docs.checked, keep_facts: facts.checked, next_ask: next.checked, last_try: last.checked, tool_gaps: gaps.checked,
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
    box.onchange = act(() => api("POST", "/api/command-rules", { [key]: box.checked }), () => box.checked ? "On" : "Off");
    return h("label", { class: "rule-toggle" }, box, h("span", {}, h("strong", {}, label), h("br"), h("span", { class: "muted small" }, hint)));
  };
  return h("div", { class: "card" },
    toggle("read_only", "Read-only commands inside the task folder", "Listing, reading and searching files, such as dir, type, findstr or git status. On to begin with."),
    toggle("in_folder", "Commands that only change files in the task folder", "Copying, moving, making folders, writing output to a file, git commits on the task's branch. Nothing deleted, run, installed or sent. Undo and the task's branch can put things back."),
    toggle("in_container", "Python in the task's container", "The container has no internet and sees only the task's folder."),
    toggle("epic_container", "Commands in an epic's own container", "An epic's steps run every command in its container, which has no internet and sees only the epic's folder, so testing its own code doesn't ask each time. Deletes and your harmful words still ask. Each epic can turn it off on its page. On to begin with."),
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
      ? ["Each command let through is also shown to ", h("strong", {}, c.screen_model), " first. If it looks risky or off-task, it comes back to you as an approval card instead. It sees your own words and the command, never the working model's reasons, so nothing the model read on the web can talk it round. If it gives no answer, commands that change files or run Python ask you."]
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

// What pages start as: Simple or Deep. Kept in this window (each
// browser or the app keeps its own); each page's own switch wins.
function detailSettings() {
  const pick = select([["simple", "Simple: what to decide or know"], ["deep", "Deep: also tool calls, raw numbers and evidence"]], readStore("forge-detail-default") || "simple");
  const clear = h("button", { class: "small", onclick: () => {
    for (const k of Object.keys(localStorage)) if (k.startsWith("forge-detail:")) localStorage.removeItem(k);
    toast("Every page now starts as you set above");
  } }, "Forget each page's own choice");
  pick.addEventListener("change", () => { writeStore("forge-detail-default", pick.value); toast(pick.value === "deep" ? "Pages open in Deep" : "Pages open in Simple"); render(); });
  return h("div", { class: "card row" }, h("span", { class: "muted small" }, "Pages open in"), pick, clear);
}

// Speaking asks (Whisper on this PC) and reading answers aloud.
async function voiceSettings() {
  const st = await voiceReady();
  voice.ready = null; // look again next time
  const s = window.speechSynthesis;
  const voices = s ? s.getVoices() : [];
  // The browser loads its voices after the page: draw again once it has.
  if (s && !voices.length && !s.onvoiceschanged) s.onvoiceschanged = () => render();
  const pick = select([["", "This PC's default voice"], ...voices.map((v) => [v.name, v.name + " (" + v.lang + ")"])], readStore("forge-voice") || "", { style: "width:auto;max-width:380px" });
  pick.addEventListener("change", () => { writeStore("forge-voice", pick.value); toast("Voice saved"); });
  const hear = h("button", { class: "small", onclick: () => { if (!s) return; s.cancel(); const u = new SpeechSynthesisUtterance("This is how Forge reads an answer aloud."); const v = voices.find((x) => x.name === pick.value); if (v) u.voice = v; s.speak(u); } }, "Hear it");
  return h("div", { class: "card" },
    h("div", { class: "row" }, h("span", { class: "small" }, "Speaking an ask: "),
      st.ready ? h("span", { class: "small" }, "Ready. Press 🎤 Speak beside a box; Whisper writes it down on this PC.")
        : h("span", { class: "small muted" }, st.why)),
    h("div", { class: "row", style: "margin-top:8px;flex-wrap:nowrap" }, h("span", { class: "small" }, "Reading answers aloud: "),
      s ? [pick, hear] : h("span", { class: "small muted" }, "This window has no voices to read with.")));
}

async function settings() {
  let devices = [];
  try { devices = (await api("GET", "/api/devices")).filter((d) => !d.revoked); } catch (e) { if (e instanceof NeedToken) throw e; }
  const name = h("input", { placeholder: "ipad", "data-keep": "dev-name" });
  if (!tailscaleInfo) tailscaleInfo = await api("GET", "/api/devices/address").catch(() => ({ installed: false }));
  const ts = tailscaleInfo;
  const address = h("input", { placeholder: "https://your-pc.your-tailnet.ts.net", "data-keep": "dev-address", value: ts.address || "" });
  return settingsSections(h("div", {},
    h("h1", {}, "Settings"),
    h("h2", {}, "How much detail"),
    detailSettings(),
    h("h2", {}, "Voice"),
    await voiceSettings(),
    h("h2", {}, "Tasks"),
    await splitSettings(),
    h("h2", {}, "Helpers"),
    await helperSettings(),
    h("h2", {}, "Research pair"),
    await pairSettings(),
    h("h2", {}, "Commands that don't ask"),
    h("p", { class: "muted small" }, "Profiles where commands ask first still let these through, so you are not asked about every safe one. Anything naming a place outside the task's folder, anything that deletes or changes the PC, and anything using a word on your harmful list always asks."),
    await commandRulesCard(),
    h("h2", {}, "Notifications"),
    notificationSettings(),
    h("h2", {}, "Window"),
    minimizeSettings(),
    h("h2", {}, "Window Dock"),
    dockViewSettings(),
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
      h("button", { onclick: () => { writeStore(TOKEN_KEY, ""); token = ""; showConnect("Signed out."); } }, "Sign out"))));
}

// Settings in sections, with a list of them down the side and a filter
// box: typing hides every section without those words.
let settingsFilter = "";
function settingsSections(page) {
  const kids = [...page.children];
  const title = kids.shift();
  const sections = [];
  for (const el of kids) {
    if (el.tagName === "H2" || !sections.length) sections.push(h("section", { class: "set-sec", id: "set-" + sections.length }));
    sections[sections.length - 1].append(el);
  }
  const names = sections.map((sec) => { const h2 = sec.querySelector("h2"); return h2 ? h2.firstChild.textContent.trim() : ""; });
  const links = sections.map((sec, i) => h("a", { href: "#/settings", onclick: (e) => { e.preventDefault(); sec.scrollIntoView({ behavior: "smooth", block: "start" }); } }, names[i]));
  const none = h("div", { class: "muted small", hidden: true }, "No setting has those words.");
  const filter = h("input", { type: "search", "data-keep": "settings-filter", placeholder: "Filter settings…", "aria-label": "Filter settings", value: settingsFilter });
  const apply = () => {
    settingsFilter = filter.value;
    const q = filter.value.trim().toLowerCase();
    let any = false;
    sections.forEach((sec, i) => {
      const hit = !q || sec.textContent.toLowerCase().includes(q) || [...sec.querySelectorAll("input, textarea")].some((x) => (x.value || x.placeholder || "").toLowerCase().includes(q));
      sec.hidden = !hit; links[i].hidden = !hit; any = any || hit;
    });
    none.hidden = any;
  };
  filter.addEventListener("input", apply);
  apply();
  return h("div", {}, title,
    h("div", { class: "set-layout" },
      h("nav", { class: "set-index", "aria-label": "Settings sections" }, filter, links, none),
      h("div", { class: "set-body" }, sections)));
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
          refill(out, h("span", { class: "muted" }, "Starting it…"));
          try {
            const r = await api("POST", "/api/task-tools/mcp/" + encodeURIComponent(s.name) + "/check");
            refill(out, r.tools.length
              ? h("ul", {}, r.tools.map((x) => h("li", {}, h("code", {}, x.name), x.read_only ? " (read-only)" : "", x.about ? " · " + x.about.replace(/^\[[^\]]*\]\s*/, "").slice(0, 120) : "")))
              : h("span", { class: "muted" }, "It started but offers no tools."));
          } catch (e) { refill(out, h("span", { class: "bad" }, e.message)); }
          ev.target.disabled = false;
        } }, "Check")),
      s.read_only.length > 0 && h("div", { class: "muted small" }, "Read-only, run without asking: " + s.read_only.join(", ")),
      s.tools.length > 0 && h("div", { class: "muted small" }, "Only these tools: " + s.tools.join(", ")),
      out);
  });
  const profiles = t.mcp_profiles.map((p) => p.name + " (" + p.mode + ")").join(", ");
  const ws = t.web_search || {};
  const choices = ws.choices || [];
  const why = h("p", { class: "small" });
  const explain = (p) => refill(why, p === "browser"
    ? "Tasks search in the browser on this PC (Forge's own signed-out profile), with DuckDuckGo. Free, no key, finds a little less than Brave."
    : p === "duckduckgo" || p === "keyless"
      ? "Tasks search DuckDuckGo directly. Free, no key, fastest, finds the least."
      : ws.key
        ? "Tasks search with Brave, using your key (secret 'brave'). Past the daily paid limit on Settings › Forge health › Web searches, they search free in the browser instead."
        : ["Forge can't find a Brave key, so tasks search with DuckDuckGo instead, in the browser on this PC when there is one. To use Brave, run ",
           h("code", {}, "forge secrets set brave"), " on this PC and paste your key (or add an item named brave to the Forge folder in Bitwarden). No key yet? Get one at ",
           h("a", { href: "https://brave.com/search/api/", target: "_blank", rel: "noopener" }, "brave.com/search/api"), "."]);
  explain(ws.provider);
  const pick = select(choices.map((c) => [c.name, c.label]), ws.provider, {
    "data-keep": "search-provider",
    onchange: (ev) => {
      const v = ev.target.value;
      const label = (choices.find((c) => c.name === v) || {}).label || v;
      explain(v);
      return act(() => api("POST", "/api/web-searches/provider", { provider: v }), "Web searches now go to " + label + ".")();
    },
  });
  return h("div", { class: "card" },
    h("h3", {}, "Web search"),
    h("div", { class: "row" }, h("label", {}, "Search with "), pick),
    why,
    h("p", { class: "muted small" }, "Whether a task may search at all is set by its permissions: the research profile can, chat can't. Each schedule has a Web switch on the Schedules page."),
    h("h3", {}, "MCP servers"),
    servers.length ? servers : h("p", { class: "muted small" }, "None yet. Add [[mcp_servers]] to forge.toml."),
    h("p", { class: "muted small" }, profiles ? "Permission profiles that may use them: " + profiles + "." : "No permission profile has mcp turned on yet, so tasks don't see them."),
    h("h3", {}, "Coding agents"),
    t.delegates.length
      ? h("ul", { class: "small" }, t.delegates.map((d) => h("li", {}, h("strong", {}, d.label || d.name), " ", h("span", { class: "muted mono" }, d.command), d.found && h("span", { class: "muted" }, " · found on this PC"))))
      : h("p", { class: "muted small" }, "None found. Install Claude Code, Codex, Gemini CLI, aider or opencode (Forge finds them on the PATH), or add [[delegates]] to forge.toml. Tasks that may run commands can hand work to them, and Continue with another on a task page can give a whole task to one. They use your own sign-in and plan for that tool."),
    h("h3", {}, "Second opinion on approvals"),
    h("p", { class: "small" }, t.screen_model
      ? ["A local model, ", h("strong", {}, t.screen_model), ", reads each action that needs your OK and says on the card whether it looks like what you asked for. It sees your own words and the action, never the working model's reasons. You still decide."]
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
  const show = () => refill(out, textDiff(textOf(Number(a.value)), textOf(Number(b.value))));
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

// Which model look_into helpers use, per kind of work. A small, fast
// model (or one on your other PC) leaves the task's own model loaded and
// its window clear.
async function helperSettings() {
  const r = await api("GET", "/api/helper-models");
  const set = Object.assign({}, r.set || {});
  const opts = [["", "The task's own model"], ...(r.choices || []).map((c) => [c.value, c.label])];
  const save = act(() => api("POST", "/api/helper-models", set), "Saved");
  return h("div", { class: "card" },
    h("p", { class: "muted small", style: "margin-top:0" }, "A task can hand a look-up to a helper with a fresh window (look_into): the helper reads and searches, then gives back a short report, so the task's own window stays clear. Pick the model helpers use; a model on your other PC runs beside the task instead of taking turns with it."),
    (r.kinds || []).map((k) => h("div", { class: "row spread small", style: "gap:10px;margin:4px 0" },
      h("span", {}, k.label),
      select(k.key === "default" ? opts : [["", "Same as every kind of work"], ...opts.slice(1)], set[k.key] || "",
        { "aria-label": "Helper model for " + k.label, onchange: (e) => { if (e.target.value) set[k.key] = e.target.value; else delete set[k.key]; save(); } }))));
}
