// ---------- Tasks ----------

let taskFilter = "";
let taskSearch = "";
let taskSearchTimer = null;
// Tasks whose title, #id, project or role has every word typed.
function matchesSearch(t, q) {
  const words = String(q || "").toLowerCase().replace(/#/g, " ").split(/\s+/).filter(Boolean);
  if (!words.length) return true;
  const hay = [t.id, t.title, t.project, t.role].join(" ").toLowerCase();
  return words.every((w) => hay.includes(w));
}
let tasksView = (() => { try { return localStorage.getItem("forge-tasks-view") || "list"; } catch (e) { return "list"; } })();
let tasksClosed = new Set();
// By time: newest first. By project: under each project, in group order.
let tasksBy = (() => { try { return localStorage.getItem("forge-tasks-by") || "time"; } catch (e) { return "time"; } })();
async function tasks() {
  const expanded = tasksView === "expanded";
  const q = [taskFilter && "status=" + taskFilter, currentProject && "project=" + encodeURIComponent(currentProject), expanded && "expand=true"].filter(Boolean).join("&");
  const list = (await api("GET", "/api/tasks" + (q ? "?" + q : ""))).filter((t) => matchesSearch(t, taskSearch));
  list.sort((a, b) => b.id - a.id);
  const filters = [["", "All"], ["running", "Running"], ["queued", "Queued"], ["waiting", "Waiting for you"], ["done", "Done"], ["failed", "Failed"], ["handed-back", "Handed back"]];
  const setView = (v) => { tasksView = v; try { localStorage.setItem("forge-tasks-view", v); } catch (e) { /* kept for this window only */ } render(); };
  const shown = list.slice(0, expanded ? 40 : 300);
  const setBy = (v) => { tasksBy = v; try { localStorage.setItem("forge-tasks-by", v); } catch (e) { /* kept for this window only */ } render(); };
  const projects = (await loadProjects()).projects;
  const sorting = currentProject === UNSORTED ? await unsortedCard() : null;
  const order = shown.map((t) => t.id);
  const rowOf = (t) => h("tr", { class: "clickable" + (tasksPick.ids.has(t.id) ? " picked" : ""), onclick: (e) => rowClick(e, t, order) },
    h("td", { class: "nowrap" }, taskPickBox(t), " ", t.id), h("td", {}, t.title, pairNowLine(t)), h("td", {}, pill(pairStatus(t))),
    h("td", {}, sorting ? sorting.of(t) : projectTag(t.project)), h("td", {}, t.role || ""), h("td", { class: "muted" }, ago(t.updated_at)));
  const byProject = tasksBy === "project" && !currentProject;
  const page = h("div", { class: "tasks-main" },
    h("div", { class: "row spread" }, h("h1", {}, currentProject ? "Tasks in " + currentProject : "Tasks"),
      h("div", { class: "row" },
        h("div", { class: "seg", role: "group", "aria-label": "View" },
          h("button", { class: expanded ? "" : "on", onclick: () => setView("list") }, "List"),
          h("button", { class: expanded ? "on" : "", title: "Each task as a conversation you can reply to", onclick: () => setView("expanded") }, "Expanded")),
        !expanded && !currentProject && h("div", { class: "seg", role: "group", "aria-label": "Order" },
          h("button", { class: byProject ? "" : "on", onclick: () => setBy("time") }, "By time"),
          h("button", { class: byProject ? "on" : "", title: "Under each project, in its group", onclick: () => setBy("project") }, "By project")),
        h("button", { class: "primary", onclick: goNewAsk }, "New task"))),
    h("div", { class: "row spread" },
      h("div", { class: "row", style: "gap:10px;flex-wrap:wrap" },
        h("input", { type: "search", class: "task-search", "data-keep": "task-search", value: taskSearch, placeholder: "Search titles, #ids, projects…", "aria-label": "Search tasks",
          oninput: (e) => { taskSearch = e.target.value; clearTimeout(taskSearchTimer); taskSearchTimer = setTimeout(() => render(), 250); } }),
        h("div", { class: "tabs" }, filters.map(([v, t]) =>
          h("button", { class: taskFilter === v ? "on" : "", onclick: () => { taskFilter = v; render(); } }, t)))),
      expanded && list.length ? h("div", { class: "row", style: "margin-bottom:14px" },
        h("button", { class: "small", onclick: () => { tasksClosed.clear(); render(); } }, "Expand all"),
        h("button", { class: "small", onclick: () => { shown.forEach((t) => tasksClosed.add(t.id)); render(); } }, "Collapse all")) : null),
    sorting && sorting.card,
    !expanded && list.length > 0 && pickBar(projects),
    !list.length ? empty(taskSearch.trim() ? "No task matches \u201c" + taskSearch.trim() + "\u201d." : "No tasks here yet.")
    : expanded ? h("div", { class: "task-list" }, shown.map(taskCard),
        list.length > shown.length && h("p", { class: "muted small" }, "Showing the newest " + shown.length + ". Switch to List to see all " + list.length + "."))
    : h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "#"), h("th", {}, "Task"), h("th", {}, "Status"), h("th", {}, sorting ? "Suggested home" : "Project"), h("th", {}, "Role"), h("th", {}, "Updated")),
      byProject ? groupedTaskRows(shown, rowOf, projects) : shown.map(rowOf)))
  );
  if (tasksBin) {
    return h("div", { class: "tasks-layout" }, projectTree(projects),
      h("div", { class: "tasks-main" }, h("h1", {}, "Bin"), await binView()));
  }
  return h("div", { class: "tasks-layout" }, projectTree(projects), page);
}

// A research pair in the list: one row, with the turn it is on. Its
// turns are not listed on their own.
function pairNowLine(t) {
  const p = t.pair_now;
  if (!p) return t.minds === 3 ? h("div", { class: "muted small" }, "Research pair") : "";
  const doing = p.status === "running" ? " · writing now" : p.status === "queued" ? " · next up" : "";
  return h("div", { class: "muted small" }, "Research pair · " + p.turn + (p.model ? " by " + p.model : "") + doing +
    (p.reviews ? " · " + p.reviews + (p.reviews === 1 ? " review" : " reviews") + " so far" : ""));
}
// While a pair's turn runs, the pair is working, though its own run
// (the final answer) has not started.
function pairStatus(t) {
  return t.pair_now && t.pair_now.status === "running" && t.status === "queued" ? "running" : t.status;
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
      pill(pairStatus(t))),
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
    used.length > 0 && h("div", { class: "live-tools muted small" }, trailSummary(tools)),
    now ? h("div", { class: "live-text" }, markdown(now))
      : h("div", { class: "muted live-now" }, thinking ? "Thinking…" : tools.length ? livePresent(tools) : "On it…"));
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
  const raw = h("pre", { class: "mono small plan-json" }, p.json);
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
    h("details", { class: "msg-more small" }, h("summary", { class: "link" }, "Show the JSON"), raw));
}

function chatView(t, conv, clamp, live) {
  const cur = status.currency || "";
  // The question the task waits on: the last one, with no reply after it.
  const lastAsk = conv.map((m) => m.who).lastIndexOf("ask");
  const openAsk = t.status === "waiting" && lastAsk >= 0 && !conv.slice(lastAsk + 1).some((m) => m.who === "you") ? lastAsk : -1;
  const openCard = openAsk >= 0 && hasChoices(conv[openAsk].asked);
  const lastAnswer = conv.map((m) => m.who === "model" || m.who === "error").lastIndexOf(true);
  // A research pair's turns: one folded "debate" where the first one was,
  // so the conversation reads as your ask and the final answer.
  const turns = conv.filter((m) => m.who === "pair");
  const firstTurn = conv.findIndex((m) => m.who === "pair");
  const items = conv.map((m, i) => {
    if (m.who === "pair") return i === firstTurn ? pairDebate(t, turns) : null;
    if (m.who === "ask" && hasChoices(m.asked) && !clamp)
      return h("div", { class: "event msg ask" }, h("div", { class: "who" }, "Forge asks you" + (m.at ? " · " + ago(m.at) : "")), askContext(t, m.asked), questionCard(t, m, i === openAsk));
    if (m.who === "forge") return h("div", { class: "msg-note muted small" }, m.body);
    if (m.who === "step") return stepNote(t, m);
    if (m.who === "you" && m.kind === "ask" && longAsk(t, m.body)) return askOneLine(t, m);
    if (m.who === "working") {
      const r = ((status && status.running) || []).find((x) => String(x.task_id) === String(t.id));
      return h("div", { class: "msg model working" }, h("div", { class: "who" }, "Writing now" + (m.run ? " · " + m.run.model : "")), h("div", { class: "bubble" }, live !== undefined ? liveReply(live) : h("span", { class: "muted" }, "On it…"),
        r && r.live && h("button", { type: "button", class: "link small", title: "Show it in the Terminal panel", onclick: () => openTerminal(r.live.id) }, liveLine(r))));
    }
    const stepped = conv.some((x) => x.who === "step");
    const who = { you: "You", model: stepped ? "Result" : "Forge", ask: "Forge asks you", error: "What went wrong" }[m.who] || m.author || "Forge";
    const fullKey = t.id + ":" + i;
    const long = clamp && m.who === "model" && m.body.length > 420;
    const folded = long && !shownInFull.has(fullKey);
    const asPlan = m.who === "model" && ["plan", "replan"].includes(t.kind) ? planFromText(m.body) : null;
    const bubble = h("div", { class: "bubble" }, asPlan ? planView(asPlan, t.epic_id) : m.who === "model" ? markdown(withoutThought(m.body), null, t.workspace ? t.id : null, m.run && m.run.sources) : m.pictures && m.pictures.length ? attachedPictures(m) : m.body);
    const el = h("div", { class: "event msg " + m.who + (folded ? " clamp" : "") },
      h("div", { class: "who" }, who + (m.at ? " · " + ago(m.at) : "")),
      m.who === "ask" && !clamp ? askContext(t, m.asked) : null,
      m.run && m.run.read && m.run.read.length ? h("div", { class: "deep-only" }, readStep(m.run.read)) : null, bubble,
      m.who === "model" && m.run ? h("div", { class: "deep-only" }, seenLine(m.run)) : null,
      (m.tools || (m.who === "model" && thoughtOf(m.body))) && stepTrail(m.tools, m.body),
      m.who === "model" && stepped && t.workspace ? h("button", { class: "link small", onclick: () => (location.hash = "#/code/" + t.id) }, "See the changes in the code view ›") : null);
    const links = h("div", { class: "msg-links" });
    if (m.who === "model" && m.body && !asPlan) links.append(h("button", { class: "link", title: "Read this answer as a clean page, without the steps and buttons", onclick: () => openReader(t, conv, i) }, "Read"));
    if (long) links.append(h("button", { class: "link", onclick: (e) => {
      const on = el.classList.toggle("clamp");
      if (on) shownInFull.delete(fullKey); else shownInFull.add(fullKey);
      e.currentTarget.textContent = on ? "Show full answer" : "Show less";
    } }, folded ? "Show full answer" : "Show less"));
    if (m.run) {
      const r = m.run;
      const stats = h("div", { class: "msg-stats" },
        h("div", {}, h("b", {}, r.model), r.backend ? " on " + r.backend : "", r.total_ms ? " · took " + secs(r.total_ms) : "", r.tokens_per_second ? " · " + r.tokens_per_second.toFixed(0) + " tokens/s" : ""),
        r.cost ? costLine(r.cost, cur) : null,
        r.why && h("div", {}, h("b", {}, "Why this model: "), r.why),
        h("a", { href: "#/tasks/" + t.id, class: "small" }, "Run " + r.run_id + " in full"));
      // A real <details>, so it stays open when the page redraws.
      el.append(links, h("details", { class: "msg-more", "data-deep-open": "1" }, h("summary", { class: "link" }, "Details"), stats));
    } else if (links.childNodes.length) el.append(links);
    // The last answer of a finished task: ask again, of the same model or
    // another one. Your ask: edit it and branch a new task to compare.
    const finished = !["running", "checking", "queued", "waiting"].includes(t.status);
    if (finished && ["model", "error"].includes(m.who) && i === lastAnswer) el.append(againLinks(t, m));
    if (m.who === "model" && m.body && window.speechSynthesis && !(finished && i === lastAnswer)) el.append(h("div", { class: "row small again" }, readAloud(m.body)));
    if (finished && m.who === "you" && m.kind === "ask" && !t.epic_id) el.append(editAndBranch(t, m.body));
    if (m.who === "you" && ["correction", "message", "answer"].includes(m.kind))
      el.append(h("button", { class: "link small", title: "Every task in this project, or in all projects, follows it from now on", onclick: (e) => ruleEditor(e.target, m.body, t.project) }, "Save as rule"));
    return el;
  });
  return h("div", { class: "chat" }, items, openCard && !clamp ? null : replyBox(t, clamp ? null : lastRunOf(conv)));
}

// Pictures Forge keeps, shown with their notes; other files by their path.
function attachedPictures(m) {
  const kept = new Set(m.pictures.map((p) => p.name));
  const rest = (m.files || []).filter((f) => !kept.has(f.split(/[\\/]/).pop().replace(/\.\w+$/, "")));
  return h("div", { class: "pic-row" },
    m.pictures.map((p) => h("div", { class: "pic-chip" }, snipPicture(p.name, p.marks), p.marks.length ? noteList(p.marks) : null)),
    rest.length ? h("div", {}, "Attached: " + rest.join(", ")) : null);
}

function lastRunOf(conv) {
  const last = conv.filter((m) => m.run && m.who !== "pair").pop();
  return last ? last.run.run_id : null;
}

// The research pair's back-and-forth, folded by default: the summary says
// where it is (or how it went), and opening it shows every draft and
// review in full, with the tools each used.
const PAIR_CREATIVITY = ["Careful", "Steady", "Balanced", "Bold", "Wild"];
const PAIR_TOUGHNESS = ["Gentle", "Fair", "Expert", "Demanding", "Harsh"];
const PAIR_STYLE_HELP = {
  creativity: "Drafter: Careful sticks to well-sourced facts at a low temperature; Bold and Wild look for unusual angles and original ideas at a higher one, labelling speculation. Balanced leaves the model as tuned.",
  toughness: "Reviewer: Gentle raises only what matters and rates generously; Demanding and Harsh challenge every claim, hunt for counter-evidence and rate strictly. Expert is a fair expert check.",
};
const PAIR_SUB_HELP = "When the answer hinges on something the two must agree on first (how to judge \"best\", what a key term means, which years or places count), either may raise it with a reason. " +
  "Forge splits it off only in the first two rounds, at most two per pair, and turns down a fact to look up, the main question reworded or a repeat. The side debate does not count toward Most rounds.";
function pairDebate(t, turns) {
  const going = turns.find((m) => m.working);
  const next = turns.find((m) => m.pending);
  // The main debate's turns: side debates on sub-questions are folded
  // inside it and counted apart.
  const done = turns.filter((m) => !m.working && !m.pending && !m.sub && m.kind === "turn");
  const subs = [...new Map(turns.filter((m) => m.sub && m.sub.n > 0).map((m) => [m.sub.n, m.sub])).values()];
  const reviews = done.filter((m) => m.pair_who === "B" && !m.redone).length;
  const lastPct = (who) => { const x = [...done].reverse().find((m) => m.pair_who === who && m.percent != null); return x ? x.percent + "%" : null; };
  const where = going ? going.label + " by " + (going.model || "the " + going.role) + " is being written now"
    : next ? next.label + " is next"
    : "";
  const tally = [reviews ? reviews + (reviews === 1 ? " review" : " reviews") : "", lastPct("A") && "drafter " + lastPct("A"), lastPct("B") && "reviewer " + lastPct("B"),
    subs.length ? subs.length + (subs.length === 1 ? " sub-question" : " sub-questions") + " settled first" : ""].filter(Boolean).join(" · ");
  const summary = "See the debate" + (done.length ? " (" + done.length + (done.length === 1 ? " turn" : " turns") + ")" : "") +
    (tally ? " · " + tally : "") + (where ? " · " + where : "");
  const sparkValues = done.filter((m) => m.pair_who === "B" && m.percent != null).map((m) => m.percent);
  return h("details", { class: "pair-debate", "data-keep": "debate-" + t.id },
    h("summary", { class: "link" }, summary, pairSpark(sparkValues, null)),
    h("div", { class: "pair-turns" }, pairGroups(turns)));
}

// The debate's items in order, with each sub-question's side debate
// folded into one box where it happened.
function pairGroups(turns) {
  const out = [];
  for (let i = 0; i < turns.length; i++) {
    const m = turns[i];
    if (m.kind === "sub-skipped") {
      out.push(h("div", { class: "msg-note muted small pair-sub-skipped" },
        "Sub-question not split off: “" + m.sub.question + "” (raised in " + m.sub.raised_by + "). Why not: " + m.sub.skipped + "."));
      continue;
    }
    if (!m.sub) { out.push(pairTurnEl(m)); continue; }
    const n = m.sub.n, group = [];
    while (i < turns.length && turns[i].sub && turns[i].sub.n === n && turns[i].kind === "turn") group.push(turns[i++]);
    i--;
    out.push(pairSubBox(group[group.length - 1].sub, group));
  }
  return out;
}

// One sub-question's side debate: folded, with how it was settled.
function pairSubBox(sub, group) {
  const state = !sub.finished ? "being settled now"
    : !sub.answer ? "could not be settled"
    : sub.agreed ? "settled, both agreed" + (sub.percents ? " (" + sub.percents[0] + "% / " + sub.percents[1] + "%)" : "")
    : "not fully agreed, used as provisional";
  return h("details", { class: "pair-sub", "data-keep": "sub-" + group[0].task_id, open: !sub.finished || null },
    h("summary", { class: "link" }, h("b", {}, "Sub-question " + sub.n + ": "), sub.question, h("span", { class: "muted" }, " · " + state + " · " + group.length + (group.length === 1 ? " turn" : " turns"))),
    h("div", { class: "small muted", style: "margin:4px 0 8px" }, "Raised in " + sub.raised_by + ". Why first: " + (sub.why_first || "not given").replace(/\.+$/, "") +
      ". Settled in a short side debate before the main one went on; it does not count toward Most rounds."),
    group.map(pairTurnEl),
    sub.answer && h("div", { class: "small", style: "margin-top:6px" }, h("b", {}, "The main debate went on with the last answer above.")));
}

function pairTurnEl(m) {
  const head = (m.pair_who === "A" ? "Drafter" : "Reviewer") + " · " + m.label + (m.model ? " · " + m.model : "") +
    (m.percent != null ? " · " + m.percent + "% complete" : "") + (m.at && !m.pending ? " · " + ago(m.at) : "");
  const body = m.pending ? h("span", { class: "muted" }, "Waiting for its turn.")
    : m.working ? liveReply(m.live || "")
    : m.failed ? h("span", {}, h("b", {}, "This turn did not finish: "), m.body || "no answer")
    : markdown(m.body);
  // A turn that finished but was no use: tried once more, not counted.
  const why = m.broken && h("div", { class: "small muted", style: "margin-top:6px" },
    "Not counted as a round: " + m.broken + (m.redone ? ". Forge asked for it again." : "."));
  return h("div", { class: "event msg model pair-" + (m.pair_who === "A" ? "a" : "b"), "data-turn": m.task_id },
    h("div", { class: "who" }, head),
    h("div", { class: "bubble" }, body, why),
    m.tools && toolsFolded(m.tools),
    m.run && h("div", { class: "pair-stats small muted" },
      [m.run.model + (m.run.backend ? " on " + m.run.backend : ""), m.run.total_ms ? "took " + secs(m.run.total_ms) : "",
        m.run.cost && m.run.cost.cost ? money(m.run.cost.cost, status.currency || "") : ""].filter(Boolean).join(" · ") + " · ",
      h("a", { href: "#/tasks/" + m.task_id }, "this turn on its own")));
}

// A long ask (an epic step's requirements, say) as one line, with the
// rest a click away, so the conversation starts with what happened.
function longAsk(t, body) {
  return body.length > 280 || (t.epic_id && body.split("\n").length > 3);
}
function askOneLine(t, m) {
  const finished = !["running", "checking", "queued", "waiting"].includes(t.status);
  const first = m.body.split("\n").map((l) => l.replace(/^[#>*\-\s]+/, "").trim()).find(Boolean) || t.title;
  return h("div", { class: "event msg you ask-line" },
    h("div", { class: "who" }, "You asked" + (m.at ? " · " + ago(m.at) : "")),
    h("div", { class: "bubble" }, h("b", {}, shortText(first, 160)),
      h("details", { class: "msg-more small", "data-keep": "ask-" + t.id }, h("summary", { class: "link" }, "Show the whole ask (" + m.body.length + " characters)"),
        markdown(m.body))),
    finished && !t.epic_id ? editAndBranch(t, m.body) : null);
}

// Start over clean: throw this attempt away (its changes too) and run the
// first ask again, fresh, with what you didn't like. No nursing a bad
// attempt along; the binned one can come back from the bin for 30 days.
function startOverClean(t) {
  const btn = h("button", { class: "link small", title: "Throw this attempt and its changes away, put it in the bin, and run your first ask again from scratch" }, "Start over clean");
  btn.onclick = () => {
    const box = h("textarea", { rows: 2, spellcheck: "true", placeholder: "What didn't you like? (optional) e.g. too slow, wrong library, the layout feels cramped" });
    const go = h("button", { class: "small danger", onclick: act(async () => {
      const r = await api("POST", `/api/tasks/${t.id}/start-over`, { disliked: box.value });
      location.hash = "#/tasks/" + r.task;
      return r;
    }, (r) => "Started over as #" + r.task + (r.thrown && r.thrown.length ? "; " + r.thrown.join(", ") : "")) }, "Throw it away and start over");
    btn.replaceWith(h("div", { class: "branch-edit" }, box,
      h("div", { class: "row small", style: "margin-top:6px;gap:8px;flex-wrap:wrap" }, go,
        h("button", { class: "small", onclick: () => render() }, "Cancel"),
        h("span", { class: "muted" }, t.branch ? "Its branch is deleted. " : "Files it changed are put back where Forge kept a copy. ",
          "The fresh task gets your first ask, its pictures and clips, and what you write here. This one goes in the bin for 30 days."))));
    box.focus();
  };
  return btn;
}

// Continue with another: hand this task to a different model or a coding
// agent (Claude Code, Codex, Gemini CLI…) as a new task in the same folder
// and branch, told where the work got to. For when one gets stuck.
function continueWith(t) {
  const btn = h("button", { class: "link small", title: "Hand this task to another model or coding agent; it carries on in the same folder with what was done so far" }, "Continue with another\u2026");
  btn.onclick = async () => {
    const [models, c] = await Promise.all([modelOptions(), api("GET", `/api/tasks/${t.id}/carry-on`)]);
    const pick = h("select", { "aria-label": "Who carries on", style: "width:auto;max-width:280px" },
      c.agents.length ? h("optgroup", { label: "Coding agents on this PC" }, c.agents.map((a) => h("option", { value: "agent:" + a.name }, a.label))) : null,
      h("optgroup", { label: "Models" }, models.slice(1).map(([v, label]) => h("option", { value: v }, label))));
    const why = h("input", { type: "text", placeholder: "Why hand it over? (optional) e.g. it went round in circles", style: "width:auto;flex:1;min-width:240px" });
    const go = h("button", { class: "small primary", onclick: act(async () => {
      const v = pick.value;
      const r = await api("POST", `/api/tasks/${t.id}/carry-on`, v.startsWith("agent:") ? { agent: v.slice(6), note: why.value } : { model: v, note: why.value });
      location.hash = "#/tasks/" + r.task;
      return r;
    }, (r) => "Handed to " + r.who + " as #" + r.task) }, "Hand it over");
    btn.replaceWith(h("div", { class: "branch-edit" },
      h("div", { class: "row small", style: "gap:8px;flex-wrap:wrap" }, pick, why, go, h("button", { class: "small", onclick: () => render() }, "Cancel")),
      h("p", { class: "muted small" }, (t.branch ? "The new task works on this task's branch, " : "The new task works in this task's folder, "),
        "with your first ask, where this one got to and your replies. ",
        c.agents.length ? "A coding agent uses your own sign-in and plan for it; the task's model hands it the work and checks it." : "No coding agents found on this PC: install Claude Code, Codex or Gemini CLI to see them here.")));
  };
  return btn;
}

const AGAIN_NOTE = "Try again: answer my ask afresh. Don't lean on your last answer; check things again where it matters.";
function againLinks(t, m) {
  const row = h("div", { class: "row small again" });
  const again = (model) => act(async () => {
    if (model !== undefined) await api("POST", `/api/tasks/${t.id}/model`, { model });
    return api("POST", `/api/tasks/${t.id}/notes`, { kind: "message", body: AGAIN_NOTE + (model ? " (now on " + model + ")" : ""), run: true });
  }, model ? "Asking " + model : "Asking again");
  const other = h("button", { class: "link small", title: "Pick a model and ask again; the answers stay side by side in the conversation" }, "Try another model…");
  other.onclick = async () => {
    const pick = h("select", {}, (await modelOptions("Forge picks")).map(([v, label]) => h("option", { value: v, selected: v === (m.run && m.run.model) || null }, label)));
    const go = h("button", { class: "small primary" }, "Ask");
    go.onclick = (e) => again(pick.value)(e);
    other.replaceWith(h("span", { class: "row", style: "gap:6px" }, pick, go));
  };
  row.append(h("button", { class: "link small", title: "Run it again on " + ((m.run && m.run.model) || "the same model"), onclick: again(undefined) }, "Try again"), other,
    !t.epic_id ? continueWith(t) : "",
    !t.epic_id && t.branch && !String(t.batch || "").startsWith("race-") ? raceIt(t) : "",
    !t.epic_id ? startOverClean(t) : "",
    m.who === "model" && m.body ? readAloud(m.body) : "");
  return row;
}

// Edit your ask and run it as a new task beside this one, so both
// answers stay to compare.
function editAndBranch(t, body) {
  const btn = h("button", { class: "link small", title: "Change the ask and run it as a new task; this one stays as it is" }, "Edit and branch");
  btn.onclick = () => {
    const box = h("textarea", { rows: Math.min(12, Math.max(3, body.split("\n").length + 1)), spellcheck: "true" });
    box.value = body;
    const go = h("button", { class: "small primary", onclick: act(async () => {
      const r = await api("POST", `/api/tasks/${t.id}/branch`, { ask: box.value });
      location.hash = "#/tasks/" + r.task;
      return r;
    }, "Branched") }, "Run as a new task");
    btn.replaceWith(h("div", { class: "branch-edit" }, box, h("div", { class: "row small", style: "margin-top:6px" }, go,
      h("span", { class: "muted" }, "Same project, permissions and model. This task stays as it is."))));
    box.focus();
  };
  return btn;
}

// Forge's note on how a step goes: Progress, Found, Decided (which you
// can correct), Stuck. The tool calls that led to it are folded under it.
const STEP_WORDS = { progress: "Progress", found: "Found", decided: "Decided", stuck: "Stuck" };
function stepNote(t, m) {
  const kind = STEP_WORDS[m.note] ? m.note : "progress";
  const correct = kind === "decided" && h("button", { class: "link small", title: "Tell it what to do instead; it reads this at its next step",
    onclick: () => {
      const box = document.querySelector('[data-keep="reply-' + t.id + '"]');
      if (!box) return;
      box.value = "About “" + shortText(m.text || "", 80) + "”: ";
      box.focus();
    } }, "Correct me");
  return h("div", { class: "step-note " + kind },
    h("div", { class: "row", style: "gap:8px;align-items:baseline" },
      h("span", { class: "step-kind" }, STEP_WORDS[kind]),
      h("span", {}, inline(m.text || "", t.workspace ? t.id : null)),
      m.at && h("span", { class: "muted small" }, ago(m.at)),
      correct),
    m.evidence && h("div", { class: "muted small step-evidence" }, m.evidence),
    m.tools && toolsFolded(m.tools));
}
function toolsFolded(tools) {
  const names = [];
  for (const c of tools) if (names[names.length - 1] !== c.name) names.push(c.name);
  return h("details", { class: "msg-more small step-tools", "data-deep-open": "1" },
    h("summary", { class: "muted" }, tools.length === 1 ? "1 tool call: " + names[0] : tools.length + " tool calls: " + shortText(names.join(", "), 90)),
    h("ol", { class: "small" }, tools.map((c) => h("li", {},
      h("code", {}, c.name), c.args ? h("span", { class: "muted" }, " " + shortText(String(c.args), 140)) : "",
      c.result ? h("div", { class: "muted mono step-result" }, shortText(String(c.result), 240)) : ""))));
}

// What the model wrote with its question, and the files it refers to (a
// report it wants you to judge, say), so you can answer without digging.
function askContext(t, a) {
  if (!a || (!a.said && !(a.shown || []).length)) return null;
  return h("div", { class: "ask-context" },
    a.said && h("details", { class: "ask-said", open: a.said.length < 600 ? "open" : null },
      h("summary", {}, "What it wrote with the question"), markdown(a.said, null, t.workspace ? t.id : null)),
    (a.shown || []).map((f) => h("details", { class: "ask-file", open: (a.shown.length === 1) || null },
      h("summary", {}, f.path + (f.size ? " · " + (f.size < 1024 ? f.size + " bytes" : Math.round(f.size / 1024) + " KB") : "")),
      f.preview ? (/\.(md|markdown)$/i.test(f.path) ? markdown(f.preview) : h("pre", { class: "small" }, f.preview)) : h("p", { class: "muted small" }, "Not text, so no preview."),
      f.more && h("p", { class: "muted small" }, "That's the start of it."),
      t.workspace && fileLineLink(t.id, { file: f.path, line: 1, text: "Open in the code view" }))));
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
  if (m.asked.handoff) return handoffCard(t, m, open);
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
// What the model saw for an answer: how much of the task it read on its
// last turn, earlier steps brought back, and the sources it was given or
// used. Labels come from models and files, so they are only ever text.
const SOURCE_KIND = { summary: "Project summary", notes: "Notes on the code", chat: "Old chat", memory: "Memory", task: "Past task", docs: "Docs", git: "Git", file: "File", web: "Web", search: "Search", step: "Earlier step", connection: "Connection", tool: "Tool" };
function seenLine(r) {
  const s = r.seen, src = r.sources || [];
  if (!s && !src.length) return null;
  const brief = src.filter((x) => x.from === "brief"), used = src.filter((x) => x.from !== "brief");
  const bits = [];
  if (s && s.total) {
    const pct = Math.max(1, Math.min(100, Math.round((100 * (s.read || 0)) / s.total)));
    bits.push(h("span", {}, "Read ", h("b", {}, compact(s.read || 0)), " of " + compact(s.total) + " tokens"));
    if (s.folded) bits.push(h("span", { class: "seen-meter", title: pct + "% of the task was in view on its last turn" }, h("i", { style: "width:" + pct + "%" })));
  }
  if (s && s.recalled) bits.push(h("span", {}, "Pulled back " + s.recalled + (s.recalled === 1 ? " earlier step" : " earlier steps")));
  if (brief.length) bits.push(h("span", {}, "Brief: " + brief.length + (brief.length === 1 ? " source" : " sources")));
  if (used.length) bits.push(h("span", {}, "Looked at " + used.length + " more"));
  const chip = (x) => {
    const kind = SOURCE_KIND[x.kind] || x.kind;
    const tip = [x.date, x.detail, x.flag && "Careful: " + x.flag].filter(Boolean).join("\n");
    const safe = typeof x.link === "string" && (x.link.startsWith("#/") || x.link.startsWith("https://") || x.link.startsWith("http://"));
    const body = [x.n ? h("span", { class: "muted" }, "[" + x.n + "] ") : null, h("b", {}, kind), " " + (x.label || "")];
    if (x.cite) return h("button", { class: "source-chip", title: tip || null, onclick: () => openCitation(x.cite, x) }, body);
    return safe ? h("a", { class: "source-chip" + (x.flag ? " flagged" : ""), href: x.link, title: tip || null }, body)
      : h("span", { class: "source-chip" + (x.flag ? " flagged" : ""), title: tip || null }, body);
  };
  const all = brief.concat(used);
  const first = all.slice(0, 8).map(chip);
  const rest = all.slice(8).map(chip);
  // In a <details>, so "more" stays open when the page redraws.
  return h("div", { class: "seen" },
    bits.length ? h("div", { class: "seen-line muted small" }, bits) : null,
    all.length ? h("div", { class: "source-chips" }, first,
      rest.length ? h("details", { class: "chips-more" }, h("summary", { class: "link small" }, "+" + rest.length + " more"), rest) : null) : null);
}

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
function replyBox(t, run) {
  const running = t.status === "running" || t.status === "checking";
  const asks = t.status === "waiting";
  const forYou = t.backend === "you";
  const box = h("textarea", { "data-keep": "reply-" + t.id, rows: 2, spellcheck: "true",
    placeholder: asks && forYou ? "Your decision, changes to the defaults, or a question. A model picks it up from here." : asks ? "Your answer" : running ? "A message for it; it reads this at its next step" : t.status === "queued" ? "A note for when it starts" : forYou ? "Notes on what you did" : t.status === "failed" ? "Reply to carry on, e.g. \"allow web access\" or \"try a smaller file\"" : "Follow up on this answer" });
  const keep = h("input", { type: "checkbox" });
  const key = "reply-" + t.id;
  const pics = pictureTools(key, box);
  const send = act(async () => {
    const seen = picturesFor(key);
    if (!box.value.trim() && !seen.length) throw new Error("Write something first.");
    const body = box.value.trim() ? box.value : pictureWords(seen);
    await attachPictures(key, t.id);
    const follow = !asks && !running && t.status !== "queued" && !forYou;
    const r = await api("POST", `/api/tasks/${t.id}/notes`, { kind: asks ? "answer" : "message", body, run: follow, remember: asks && keep.checked });
    box.value = "";
    await takeSuggestions(key);
    return r;
  }, (r) => r.remembered && r.remembered.error ? "Sent, but not remembered: " + r.remembered.error : r.remembered && r.remembered.id ? "Sent and remembered" : r.handed_to_model ? "Sent; a model takes it from here" : r.requeued ? "Sent; the task carries on" : "Sent");
  box.addEventListener("keydown", (e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) send(e); });
  return h("div", { class: "reply" },
    pics.row,
    h("div", { class: "reply-row" }, box, pics.btn, pics.input, micButton(box), h("button", { class: "primary", onclick: send }, asks ? "Answer" : "Send")),
    nextAskLine(t, run, box),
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
// A research pair whose rounds are still going: its page follows them,
// though the task itself is not running yet.
let pairWatch = null;
async function task(id, fresh) {
  if (fresh) openRun = null;
  const d = await api("GET", "/api/tasks/" + id);
  const t = d.task;
  pairWatch = d.pair && !(d.pair.pair && d.pair.pair.finished) && !["cancelled", "paused", "done", "failed"].includes(t.status) ? String(id) : null;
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
    ["done", "failed"].includes(t.status) && !(status.to_read || []).some((x) => x.id === t.id) &&
      h("button", { class: "link small", title: "Put it back in Results to read on Home, so you come back to it", onclick: act(() => markUnread(t.id), "Back in Results to read") }, "Mark unread"),
    t.backend === "you" && t.status !== "done" && h("button", { title: "Go ahead with the defaults written in this step", onclick: act(() => api("POST", `/api/tasks/${id}/done`, { result: "Go ahead with the defaults written in this step." }), "Going with the defaults") }, "Go with the defaults"),
    t.backend === "you" && t.status !== "done" && h("button", { title: "You did it yourself; what is in the reply box is kept as what you did", onclick: act(() => api("POST", `/api/tasks/${id}/done`, { result: message.value }), "Marked done") }, "Mark done"));
  return h("div", { "data-task-project": t.project },
    reportStrip(t),
    h("div", { class: "row spread" },
      h("h1", {}, "#" + t.id + " " + t.title),
      h("span", { class: "row", style: "gap:6px" }, !t.epic_id && !t.parent_id && starButton(t.id, d.important), runsInBadge(t.sandbox, !!t.epic_id, d.containment), pill(t.status, d.closed))),
    statusLine(t, d, running),
    (() => {
      const think = thinkPicker(t, d), ring = taskRing(d);
      return think || ring ? h("div", { class: "chip-row task-now", style: "margin:-4px 0 12px" }, think, ring) : "";
    })(),
    h("div", { class: "muted small", style: "margin:-8px 0 14px" },
      [t.project, d.skill && d.skill !== "general" && d.skill + " work", t.role && "role " + t.role, d.docs && d.docs.packs && d.docs.packs.length && "docs: " + d.docs.packs.map((p) => p.slug).join(", "), t.model && "model " + t.model, t.backend && "on " + t.backend, t.batch && "playbook " + t.batch, "Python: " + describeSandbox(t.sandbox, !!t.epic_id)]
        .filter(Boolean).join(" · ")),
    actions,
    !["done", "failed", "cancelled"].includes(t.status) && remindHere("task", t.id, t.project),
    taskToolbar(t, d),
    // Where it runs, its project, Python and model: folded under Setup in
    // Simple, so the answer comes first; open by itself in Deep.
    h("details", { class: "task-setup", "data-deep-open": "" },
      h("summary", { class: "small" }, h("b", {}, "Setup"), h("span", { class: "muted" }, " · where it runs, its project, Python and model" + (running ? "" : "; changes apply from its next run"))),
      whereItRuns(d.containment, "this task"),
      // Where it works, its Python and its model, as small chips that open a
      // list; changes apply from its next run.
      !running && h("div", { class: "chip-row", role: "group", "aria-label": "Task settings" },
        moveSelect(t),
        pythonPicker(id, t.sandbox, await pythonOptions(!!t.epic_id), !!t.epic_id),
        t.backend !== "you" && modelPicker(id, t.model, await modelOptions("Model: best for the task")),
        t.backend !== "you" && [0, 1, 3].includes(t.minds) && !["plan", "replan", "verify"].includes(t.kind) && !(d.children || []).length && !t.parent_id && mindsPicker(t))),
    !running && taskTotals(d.costs) ? h("div", { class: "chip-row" }, taskTotals(d.costs)) : "",
    searchChips(d.searches),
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
    d.pair ? pairCard(t, d.pair) : (d.minds || []).length ? mindsCard(t, d.minds) : (d.children || []).length ? childSteps(d.children) : "",
    t.minds === 2 && d.parent && h("div", { class: "muted small", style: "margin-top:10px" }, "One of two answers for ", h("a", { href: "#/tasks/" + d.parent.id }, "#" + d.parent.id), "; it may read but not change anything."),
    !running && d.may_split && !d.proposal && !["done", "cancelled"].includes(t.status) && splitBox(t),
    !running && latest && assumptionsCard(t, latest),
    !running && d.feedback && d.feedback.ask_claude && askClaudeCard(t, d.feedback.ask_claude),
    !running && await scoreSection(t, runs),
    !running && d.feedback && d.feedback.shown && shownCard(d.feedback.shown),
    !running && d.feedback && checkedCard(d.feedback),
    !running && d.feedback && (d.feedback.facts || []).length > 0 && factsCard(d.feedback.facts),
    (() => {
      // The conversation, with what it is doing now and its checklist
      // beside it (under it on a narrow window).
      const panel = workingNow(t, d);
      // What it is writing now is its reply in the conversation, not a
      // box of its own; the page follows it as it grows.
      const main = h("div", { class: "task-main" },
        h("h2", {}, "Conversation"),
        workTrail(taskTrail(t, d.conversation || [], runs)),
        h("div", { class: "card chat-card" }, chatView(t, d.conversation || [], false, d.live === null ? undefined : d.live)),
        !running && t.status !== "waiting" && (d.suggestions || []).length ? suggestionPicker(d.suggestions, "reply-" + t.id) : null);
      return panel ? h("div", { class: "task-grid" }, main, h("div", { class: "task-side" }, panel)) : main;
    })(),
    t.workspace && codeLink(t, running),
    t.workspace && await newestPicturesCard("/api/tasks/" + id, "task-" + id),
    (t.branch || String(t.batch || "").startsWith("race-")) ? await raceCard(t) : null,
    t.branch && !running && changesSection(t),
    !t.branch && t.workspace && await snapshotSection(t, running),
    await taskMockups(t.id),
    taskDetailsCard(t, d),
    d.context_fit && h("div", { class: "deep-only" }, h("h2", {}, "Context fit"), contextFitCard(d.context_fit)),
    runs.length ? h("details", { class: "runs", open: runsOpen || null, "data-deep-open": "1", ontoggle: (e) => { runsOpen = e.currentTarget.open; } },
      h("summary", {}, h("h2", { style: "display:inline" }, "Runs"), h("span", { class: "muted small" }, " " + runs.length + " · each run's steps, costs and checks")),
      runs.map((r) => runCard(r, r === latest, (d.costs || []).find((c) => c.run_id === r.id), (d.why_model || {})[r.id])))
      : null
  );
}

// Deep: everything Forge holds about the task, so even a task that has
// not run yet has its working to show (its full ask, how it will run,
// what it waits for).
function taskDetails(t, d) {
  const when = (iso) => iso ? new Date(iso).toLocaleString() + " (" + iso + ")" : "";
  const list = (xs) => (xs || []).length ? xs.join(", ") : "";
  const rows = [
    ["Task", "#" + t.id + " · " + (t.kind || "task") + " · " + t.status],
    ["Project", t.project],
    ["Created", when(t.created_at)],
    ["Last changed", when(t.updated_at)],
    ["Model", t.model || "picked when it starts"],
    ["Work kind", d && d.skill],
    ["Backend", t.backend || "any"],
    ["Freedom", t.profile || "the default"],
    ["Reviewer", t.reviewer],
    ["Role", t.role],
    ["Python", describeSandbox(t.sandbox, !!t.epic_id) + (t.sandbox ? " (" + t.sandbox + ")" : "")],
    ["Folder", t.workspace],
    ["Branch", t.branch],
    ["Epic", t.epic_id && "#" + t.epic_id + (t.milestone != null ? ", milestone " + (t.milestone + 1) : "")],
    ["Covers", list(t.covers)],
    ["Part of", t.parent_id && "#" + t.parent_id],
    ["Waits for", list([t.after_task, ...(t.wait_for || [])].filter(Boolean).map((n) => "#" + n))],
    ["Playbook or batch", t.batch],
    ["Not before", when(t.not_before)],
    ["Starts when you are away", t.away ? "yes" : ""],
    ["Starts next", t.bump ? "yes" : ""],
    ["How it answers", ({ 1: "two models, answers merged", 2: "one of two answers", 3: "research pair" })[t.minds] || (t.minds ? "minds " + t.minds : "")],
    ["Handed back", t.handbacks ? String(t.handbacks) : ""],
    ["Tried again", t.retries ? String(t.retries) : ""],
    ["Carries on from run", t.resume_run && "#" + t.resume_run],
  ];
  return rows.filter(([, v]) => v !== undefined && v !== null && v !== "" && v !== false);
}
function taskDetailsCard(t, d) {
  return h("div", { class: "deep-only" },
    h("h2", {}, "Task details"),
    h("div", { class: "card" },
      h("table", { class: "small kv" }, taskDetails(t, d).map(([k, v]) => h("tr", {}, h("th", {}, k), h("td", {}, String(v))))),
      t.spec && h("details", { "data-deep-open": "1", style: "margin-top:8px" },
        h("summary", { class: "small" }, "The full ask, as the model gets it"),
        h("pre", { class: "step-result" }, t.spec))));
}

// How full the model's context window got at each step of the latest run,
// with the line where Forge folds older steps and the steps it did.
function contextFitWords(f) {
  const pct = Math.round((100 * f.peak) / f.window);
  const folds = f.folds.length;
  return "At its fullest " + compact(f.peak) + " of " + compact(f.window) + " tokens (" + pct + "%) over " + f.used.length + (f.used.length === 1 ? " step" : " steps") +
    (folds ? "; older steps were folded into a summary " + (folds === 1 ? "once" : folds + " times") + ", after step " + f.folds.join(", ") + "."
      : pct >= 75 ? "; it reached the fold line, so older steps were about to be summarised." : "; it never needed to fold older steps.");
}
function contextFitCard(f) {
  const fold = Math.round(f.window * 0.75);
  return h("div", { class: "card" },
    h("p", { class: "small", style: "margin-top:0" }, f.model ? f.model + ": " : "", contextFitWords(f)),
    chart([
      { label: "Used", color: COLORS.a, values: f.used },
      { label: "Fold line", color: COLORS.b, dash: true, values: f.used.map(() => fold) },
    ], f.window, compact, { legend: "peak", labels: ["step 1", "step " + f.used.length] }),
    h("p", { class: "muted small" }, "If this often runs near the top, give the model a bigger window (Models › its window) or split the task; if it stays low, a smaller window leaves more of the GPU for the model."));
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
        h("code", {}, r.folder),
        t.epic_id && !running && [" ", h("button", { class: "small", title: "Runs git init in the epic's folder and commits it as it is now. Steps that start after that each work on their own branch.",
          onclick: act(() => api("POST", "/api/epics/" + t.epic_id + "/git", {}), (x) => "Made it a git repo (first commit " + x.commit + ")") }, "Make this folder a git repo")]),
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
      now.eta && h("div", { class: "wn-eta" }, etaLabel(now.eta), h("div", { class: "wn-bar" + (now.eta.over ? " over" : "") }, h("div", { style: `width:${Math.max(2, Math.round(100 * (now.eta.share || 0)))}%` }))),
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

// What Forge looked at itself when the model said it was done: quotations
// and links, the page it built, the documents it wrote.
function shownCard({ run, report: r }) {
  const s = r.sources || {};
  const quotes = s.quotes || [], links = s.links || [];
  const mark = (ok) => h("span", { class: "shown-mark " + (ok ? "ok" : "bad"), "aria-label": ok ? "Fine" : "Look at this" }, ok ? "✓" : "!");
  const row = (ok, title, ...more) => h("div", { class: "shown-row" }, mark(ok), h("div", { class: "grow" }, h("div", {}, title), more));
  const list = (items) => items.length > 0 && h("ul", { class: "small shown-list" }, items.map((i) => h("li", {}, i)));
  const rows = [];
  if (quotes.length) {
    const lost = quotes.filter((q) => !q.found);
    rows.push(row(!lost.length, `${quotes.length - lost.length} of ${quotes.length} ${quotes.length === 1 ? "quotation" : "quotations"} found in what it read`,
      list(lost.map((q) => ["Not found: “", q.text, "”"]))));
  }
  if (links.length) {
    const at = (k) => links.filter((l) => l.standing === k);
    const unopened = [...at("unknown"), ...at("seen")];
    const say = { unknown: "from the model's memory, may not exist", seen: "came up, but it was never opened" };
    const own = at("given").length;
    rows.push(row(!at("unknown").length, `${at("opened").length} of ${links.length} ${links.length === 1 ? "link" : "links"} opened` + (own ? `, ${own} from your ask` : ""),
      list(unopened.map((l) => [h("a", { href: l.url, target: "_blank", rel: "noopener noreferrer" }, l.url), " (" + say[l.standing] + ")"]))));
  }
  for (const p of r.pages || []) {
    const faults = [p.failed && "It did not open: " + p.failed, ...(p.broken || []), ...(p.looks || [])].filter(Boolean);
    rows.push(row(!faults.length, faults.length ? "Opened " + p.name + " and found something wrong" : "Opened " + p.name + ": nothing wrong",
      list(faults),
      (p.shots || []).length > 0 && h("div", { class: "shown-shots" }, p.shots.map((name) => {
        const size = (name.match(/page-\d+-(.+)\.jpg$/) || [])[1] || "";
        const label = size.replace("-dark", ", dark").replace(/^./, (c) => c.toUpperCase());
        const img = picture(run, name, p.name + ", " + label);
        return h("button", { class: "shown-shot " + size.split("-")[0], title: "Open the picture", onclick: () => { if (img.src) window.open(img.src, "_blank", "noopener"); } }, img, h("span", { class: "muted small" }, label));
      }))));
  }
  if ((r.pages_unseen || []).length) rows.push(row(false, r.pages_unseen.join(", ") + " only works through its own server, which wasn't running, so Forge couldn't look at it"));
  for (const d of r.docs || []) {
    const ok = !d.failed && !(d.missing || []).length;
    rows.push(row(ok, d.failed ? d.file + ": " + d.failed : `Read ${d.file} back (${d.words.toLocaleString()} words)` + (d.compared ? ok ? ": nothing you asked for is missing" : ": something you asked for may be missing" : ""),
      list(d.missing || [])));
  }
  return rows.length ? h("div", { class: "card shown-card" }, h("h3", { style: "margin-top:0" }, "What Forge looked at itself"), rows) : null;
}

// The check run again on its own, what the step did to its tests, and
// the reviewer's numbered points with their answers.
function checkedCard(f) {
  const c = f.checked, points = f.points || [];
  if (!c && !points.length) return null;
  const mark = (ok) => h("span", { class: "shown-mark " + (ok ? "ok" : "bad"), "aria-label": ok ? "Fine" : "Look at this" }, ok ? "✓" : "!");
  const row = (ok, title, ...more) => h("div", { class: "shown-row" }, mark(ok), h("div", { class: "grow" }, h("div", {}, title), more));
  const rows = [];
  if (c && c.rerun) {
    const r = c.rerun, flaky = r.runs === 3 && r.passes === 3;
    rows.push(row(flaky, flaky
      ? "The check failed once, then passed 3 times in a row on its own: it looks flaky or upset by a busy PC, so it counted as passed"
      : r.passes ? `The check failed, passed ${r.passes} of ${r.runs} times on its own, then failed again: it counts as failed`
        : "The check failed, and failed again on its own: a real failure"));
  }
  if (c && c.kept) {
    const k = c.kept;
    const files = [...(k.test_files || []), ...(k.check_files || []), ...(k.kit_changed ? [".forge/guardrails.py"] : [])];
    const count = k.tests_before || k.tests_after ? ` (${k.tests_before} tests before, ${k.tests_after} after)` : "";
    rows.push(c.loosened
      ? row(false, "This step changed its tests or check, and they look loosened" + count,
        h("ul", { class: "small shown-list" }, (c.kept_words || []).map((w) => {
          const [first, ...rest] = w.split("\n");
          return h("li", {}, first, rest.length > 0 && h("pre", { class: "mono small", style: "white-space:pre-wrap;margin:4px 0 0" }, rest.join("\n")));
        })),
        files.length > 0 && h("div", { class: "muted small" }, "Changed: " + files.join(", ")))
      : row(true, k.old_check ? "This step changed its tests or check; the check still passes with them as they were" + count
        : "This step changed its tests" + count + "; none are gone",
        files.length > 0 && h("div", { class: "muted small" }, "Changed: " + files.join(", ")),
        k.old_check_error && h("div", { class: "muted small" }, "The old check couldn't run: " + k.old_check_error)));
  }
  if (points.length) {
    const said = { fixed: "Fixed", rejected: "Rejected", later: "Later", none: "Not answered" };
    const open = points.filter((p) => !p.answer || p.answer.counts === "open").length;
    rows.push(row(!open, open ? `The reviewer's points: ${open} of ${points.length} still open` : `The reviewer's points: all ${points.length} answered`,
      h("ol", { class: "small shown-list points-list" }, points.map((p) => h("li", { value: String(p.n) },
        h("div", {}, p.text),
        h("div", { class: "muted" }, !p.answer ? "Waiting for the next try's answer"
          : said[p.answer.said] + (p.answer.reason ? ": " + p.answer.reason : "") + (p.answer.why && p.answer.counts === "open" && p.answer.said !== "none" ? " (counted as open: " + p.answer.why + ")" : "")))))));
  }
  return rows.length ? h("div", { class: "card shown-card" }, h("h3", { style: "margin-top:0" }, "Checks and the reviewer's points"), rows) : null;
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

// Suggestions ticked into a box, waiting for it to be sent: the reply box
// of a task ("reply-<id>") or the ask box ("ask"). Sending drops them, as
// their work now goes with your message.
const suggestionsTaken = new Map();

// What ticked suggestions say in a box.
function suggestionsAsk(list) {
  const line = (t) => t.title + (t.spec && t.spec.trim() !== t.title.trim() ? ": " + shortText(t.spec.replace(/\s+/g, " "), 240) : "");
  return list.length === 1 ? "Please carry out this suggestion: " + line(list[0])
    : "Please carry out these suggestions:\n" + list.map((t) => "- " + line(t)).join("\n");
}

// Tick several suggested follow-ups, then put them in one box to read and
// send yourself: the task's reply box (it carries on with them) or the
// ask box (one new task for all of them). Nothing is sent by itself.
function suggestionPicker(list, where) {
  if (!list.length) return null;
  const ticks = list.map((t) => ({ t, box: h("input", { type: "checkbox", style: "width:auto", "aria-label": "Pick #" + t.id + " " + t.title }) }));
  const toReply = where.startsWith("reply-");
  const put = () => {
    const picked = ticks.filter((x) => x.box.checked).map((x) => x.t);
    if (!picked.length) { toast("Tick one or more first.", true); return; }
    const text = suggestionsAsk(picked);
    suggestionsTaken.set(where, [...new Set([...(suggestionsTaken.get(where) || []), ...picked.map((t) => t.id)])]);
    if (toReply) {
      const box = document.querySelector('[data-keep="' + where + '"]');
      if (!box) { toast("The reply box isn't on this page.", true); return; }
      box.value = box.value.trim() ? box.value.trimEnd() + "\n\n" + text : text;
      box.focus();
      box.scrollIntoView({ block: "nearest" });
      toast("In the reply box: read it, change it if you like, then send");
    } else {
      if (!currentProject && picked[0].project) askProjectPick = picked[0].project;
      homeKind = "";
      askFill = text;
      goNewAsk();
    }
  };
  return h("div", { class: "card suggestion-picker" },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, toReply ? "Its suggestions" : "Pick several suggestions"), h("span", { class: "muted small" }, plural(list.length, "waiting"))),
    h("p", { class: "muted small", style: "margin:4px 0 8px" }, toReply
      ? "Follow-ups this task suggested. Tick the ones you want and put them in the reply box: it carries on with them, in the same folder and with what it already knows."
      : "Tick the ones you want and put them in the ask box as one task. You read it and start it yourself."),
    ticks.map(({ t, box }) => h("label", { class: "row suggestion-pick", style: "gap:8px;align-items:flex-start;margin:4px 0" }, box,
      h("span", { class: "grow" }, h("b", {}, "#" + t.id + " " + t.title), t.why ? h("div", { class: "muted small" }, t.why.replace(/^Suggested by task #\d+ "[^"]*":? ?/, "")) : ""))),
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary", onclick: put }, toReply ? "Put the ticked ones in the reply box" : "Put the ticked ones in the ask box"),
      h("span", { class: "muted small" }, "Once you send it, the ones you picked leave the suggestions.")));
}

// Drop the suggestions that went out with this box's message.
function takeSuggestions(where) {
  const ids = suggestionsTaken.get(where) || [];
  suggestionsTaken.delete(where);
  return Promise.all(ids.map((id) => api("POST", `/api/tasks/${id}/drop`).catch(() => null)));
}

// A waiting task on Home, answered right there: its question with answers
// to pick, a reply box, or its split proposal.
function homeWaiting(t, opts) {
  const head = h("div", { class: "row spread" },
    h("h3", {}, !currentProject && projectTag(t.project), h("a", { href: "#/tasks/" + t.id }, "#" + t.id + " " + t.title)),
    pill(t.proposal ? "split" : t.status));
  if (t.proposal) return h("div", { class: "card attention" }, head, proposalCard(t, t.proposal, opts));
  if (t.waiting && t.waiting.kind === "question") {
    if (hasChoices(t.asked)) return h("div", { class: "card attention" }, head, askContext(t, t.asked), questionCard(t, { asked: t.asked, at: "home" }, true));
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
      askContext(t, t.asked),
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
        m.answer ? h("pre", { class: "mind-answer" }, m.answer) : h("div", { class: "muted small" }, m.status === "done" ? "No answer recorded." : "Not answered yet.")))),
      arenaVote(t, minds)));
}

// One model, Two minds or a research pair, for a task that hasn't started them.
function mindsPicker(t) {
  const now = t.minds === 1 ? "minds" : t.minds === 3 ? "pair" : "";
  const pick = select([["", "One model"], ["minds", "Two minds"], ["pair", "Research pair"]], now,
    { class: "small chip-toggle" + (now ? " on" : ""), title: "Two minds: two models answer separately, then a merge keeps the best of both. Research pair: one drafts, another reviews with a % complete, back and forth until both rate it complete enough. Applies from its next run." });
  pick.addEventListener("change", act(() => api("POST", `/api/tasks/${t.id}/minds`, { on: !!pick.value, pair: pick.value === "pair" }),
    () => pick.value === "pair" ? "A research pair from its next run" : pick.value ? "Two minds from its next run" : "One model from now on"));
  return pick;
}

// Research pair: where the rounds are, the two meters, this task's own
// settings, and how fast they agreed (05b-pairs.js). The final answer is
// this task's own answer.
function pairCard(t, p) {
  const s = p.effective || p.settings, turns = p.turns;
  const last = (who) => [...turns].reverse().find((x) => x.who === who && x.percent !== null && x.percent !== undefined);
  const a = last("A"), b = last("B");
  const reviews = turns.filter((x) => x.who === "B").length;
  const head = p.pair && p.pair.finished ? "The rounds stopped because " + p.pair.finished + ". The final answer is this task's own answer below, with a \"What changed through review\" list."
    : !turns.length ? "Picking the drafter and the reviewer."
    : "Round " + Math.max(1, reviews) + " of at most " + s.max_rounds + ". They go on until both rate it at least " + s.threshold + "% complete, two rounds bring no gain, or " + s.max_minutes + " minutes are used.";
  const meter = (label, x) => h("div", { class: "meter" },
    h("div", { class: "row spread small" }, h("span", {}, label), h("span", { class: "muted" }, x ? x.percent + "%" : "–")),
    h("div", { class: "bar light" }, h("div", { style: `width:${x ? x.percent : 0}%` }), h("i", { class: "pair-line", style: `left:${s.threshold}%` })));
  return h("div", {}, h("h2", {}, "Research pair"),
    h("div", { class: "card" },
      h("div", { class: "muted small" }, head),
      p.pair && h("div", { class: "small", style: "margin:6px 0" }, h("b", {}, p.pair.drafter), " drafts · ", h("b", {}, p.pair.reviewer), " reviews"),
      pairControls(t, p),
      h("div", { class: "row", style: "gap:16px;margin:8px 0" }, h("div", { class: "grow" }, meter("Drafter says", a)), h("div", { class: "grow" }, meter("Reviewer says", b))),
      pairAgreement(t, p),
      h("div", { class: "muted small", style: "margin-top:6px" }, turns.length
        ? "Every draft and review is in the conversation below, folded under See the debate."
        : "")));
}

// Arena vote: which of the two answers was better. It counts on the
// models' cards and in promote suggestions.
function arenaVote(t, minds) {
  const [a, b] = minds;
  if (minds.length !== 2 || a.status !== "done" || b.status !== "done" || !a.model || !b.model || a.model === b.model) return "";
  const vote = (better, label) => h("button", { class: "small", onclick: act(() => api("POST", "/api/lineup/vote", { task_id: t.id, a: a.model, b: b.model, better }), "Vote saved: it counts on the models' cards") }, label);
  return h("div", { class: "row", style: "gap:8px;margin-top:10px;flex-wrap:wrap" },
    h("span", { class: "small" }, "Which answer was better?"), vote("a", "Mind 1"), vote("b", "Mind 2"), vote("same", "About the same"));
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
      const show = () => refill(row, 
        h("div", { class: "row spread" }, h("span", {}, a),
          h("button", { class: "small", onclick: () => edit() }, "Correct")));
      const edit = () => {
        const box = h("input", { "data-keep": `assume-${t.id}-${i}`, placeholder: "What is actually true" });
        const keep = h("input", { type: "checkbox", checked: "checked" });
        refill(row, 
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

// The task's trail: your ask, each run with its model and how it ended,
// and your replies between them. Shown once there are two runs or more.
function taskTrail(t, conv, runs) {
  const replies = conv.filter((m) => m.who === "model" && m.run);
  if (replies.length < 2) return null;
  const nodes = [{ label: "Your ask", sub: "“" + shortText(t.title, 40) + "”", kind: "ask" }];
  let n = 0;
  for (const m of conv) {
    if (m.who === "model" && m.run) {
      n += 1;
      const r = (runs || []).find((x) => x.id === m.run.run_id) || {};
      const end = r.status && r.status !== "succeeded" ? r.status : r.outcome || "";
      nodes.push({ label: "Run " + n, sub: shortText(m.run.model || "", 22) + (end ? " · " + end.replace("-", " ") : ""),
        kind: end === "done" ? "ok" : ["failed", "handed-back"].includes(end) ? "bad" : "", tip: m.run.model || null });
    } else if (m.who === "you" && n > 0) {
      nodes.push({ label: "You", sub: "“" + shortText(m.body, 30) + "”", kind: "ask" });
    }
  }
  return nodes.slice(0, 14);
}

// Web searches this task made, and its question's with all its steps and
// turns, against their limits (Settings > Forge health > Web searches).
function searchChips(s) {
  if (!s) return "";
  const one = (label, c) => {
    if (!c || !(c.sent + c.cached + c.refused)) return "";
    const over = c.per_task && c.sent >= c.per_task;
    return h("span", { class: "pill clickable" + (over ? " warn" : ""), onclick: () => (location.hash = "#/health"), title: "Web searches sent, against the limit; answered from the cache; stopped by the limit. Change the limits on Settings > Forge health > Web searches." },
      label + " " + c.sent + (c.per_task ? " / " + c.per_task : "")
      + (c.cached ? " · " + c.cached + " from cache" : "") + (c.refused ? " · " + c.refused + " stopped" : ""));
  };
  const a = one("Web searches", s.task), b = one("Whole question", s.question);
  return a || b ? h("div", { class: "chip-row" }, a, b) : "";
}
