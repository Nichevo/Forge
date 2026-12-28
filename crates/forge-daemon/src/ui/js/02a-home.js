// ---------- Home ----------

// The first page: one ask box that is always there, your usual asks one
// press away, and small boxes for what needs you, what is working, what
// to read and what comes next. The full Inbox is the tab beside it.

// What an ask sounds like, from plain word rules: a quick question, work
// to do now, a big goal to plan, or something to repeat. Forge shows its
// guess under the box and one press changes it.
const ASK_KINDS = [
  ["quick", "Answer now", "A quick answer straight away: no tools, no queue"],
  ["task", "Do it as a task", "A model does the work with tools, now or later"],
  ["pair", "Research pair", "Two models go back and forth: one drafts, one reviews, until both rate it complete enough"],
  ["epic", "Plan it as an epic", "A big goal, planned into small steps first"],
  ["schedule", "Repeat it", "Work that repeats: Forge drafts a schedule and you confirm it"],
  ["remind", "Remind me", "Forge keeps the note and shows it to you when its moment comes; it does nothing else"],
];
const REPEAT_WORDS = /^\s*(every|each|daily|weekly|monthly|hourly|nightly)\b|\bevery\s+(day|weekday|weekend|morning|evening|night|week|month|hour|monday|tuesday|wednesday|thursday|friday|saturday|sunday|\d+\s*(minutes?|hours?|days?|weeks?))\b|\beach\s+(morning|evening|night|day|week)\b/i;
const EPIC_WORDS = /\b(build|create|make|develop|design|write)\b.{0,40}\b(app|application|website|web site|site|game|program|tool|library|service|system|dashboard|api|extension|plugin|bot)\b/i;
// Things only a task can reach: files, folders, links, this PC, the web now.
const CONCRETE_WORDS = /\b[a-z]:(\\|\s+drive\b)|(^|\s)[~.]?\/[\w.-]+\/|https?:\/\/|www\.|\.(py|js|ts|rs|csv|xlsx?|docx?|pdf|json|md|txt|log)\b|\bmy\s+(files?|folders?|repo|repository|drive|disk|code|project|pc|computer|downloads|desktop|documents|emails?|calendar)\b|\b(this|the)\s+(folder|file|repo|repository|drive|disk|pc)\b|\b(search the web|look up|look online|latest|today|this week|news|current price|weather)\b/i;
const QUESTION_START = /^\s*(what|what's|whats|why|how|when|who|which|where|is|are|can|could|does|do|did|should|would|will|explain|define|tell me|what's the difference)\b/i;
const DO_WORDS = /\b(run|install|fix|refactor|download|edit|rename|delete|move|write|create|make|build|test|tidy|clean|summari[sz]e|compare|research|find|check|update|add|remove|draft|convert)\b/i;
function guessKind(text) {
  const t = String(text || "").trim();
  if (!t) return { kind: "task", why: "" };
  if (REPEAT_WORDS.test(t)) return { kind: "schedule", why: "it says when to repeat" };
  if (REMIND_WORDS.test(t) && t.length <= 300) return { kind: "remind", why: "it asks to be reminded" };
  const bullets = (t.match(/^\s*([-*•]|\d+[.)])\s/gm) || []).length;
  if (t.length > 600 || bullets >= 4 || (EPIC_WORDS.test(t) && t.length > 40)) return { kind: "epic", why: "it sounds big, with several parts" };
  const asks = t.endsWith("?") || QUESTION_START.test(t);
  if (t.length <= 240 && asks && !CONCRETE_WORDS.test(t)) return { kind: "quick", why: "it sounds like a quick question" };
  if (CONCRETE_WORDS.test(t)) return { kind: "task", why: "it needs your files, this PC or the web" };
  return { kind: "task", why: DO_WORDS.test(t) ? "it asks for work to be done" : "" };
}
// An epic's goal is the first line; the rest of a long ask is its notes.
function splitGoal(text) {
  const t = String(text || "").trim();
  const [first, ...rest] = t.split("\n");
  if (first.length <= 140) return { goal: first.trim(), notes: rest.join("\n").trim() };
  const cut = first.slice(0, 140).replace(/\s+\S*$/, "");
  return { goal: cut + "…", notes: t };
}

// The kind you picked by hand; empty means Forge's guess.
let homeKind = "";
let askImportant = false;
let focusAskNext = false;
// Go to the ask box from anywhere: + New, N, or Tasks › New task.
function goNewAsk() {
  if (view.name === "home") { const b = document.getElementById("home-ask"); if (b) { b.focus(); b.scrollIntoView({ block: "nearest" }); return; } }
  focusAskNext = true;
  if (location.hash === "#/" || location.hash === "") render(true); else location.hash = "#/";
}
document.addEventListener("click", (e) => {
  if (e.target.closest && e.target.closest("#new-ask")) { e.preventDefault(); goNewAsk(); }
});

// Your usual asks and asks you typed more than once, read at most once a
// minute since Home redraws every few seconds.
const usualCache = { at: 0, data: null };
async function homeUsuals(fresh) {
  if (fresh || !usualCache.data || Date.now() - usualCache.at > 60000) {
    usualCache.data = await api("GET", "/api/home").catch(() => usualCache.data || { usuals: [], repeated: [] });
    usualCache.at = Date.now();
  }
  return usualCache.data;
}
async function saveUsuals(list) {
  const r = await api("POST", "/api/home", { usuals: list });
  usualCache.at = 0;
  return r;
}

// A task's options folded under one line of plain words.
async function taskOptions(here, prompt) {
  const role = select(here ? [["", "Project default" + (here.defaults.role ? " (" + here.defaults.role + ")" : "")], ...(await roleOptions()).slice(1)] : await roleOptions(), "", { "data-keep": "new-role", "aria-label": "Who does it" });
  const python = select(await pythonOptions(), "", { "data-keep": "new-python", title: "Where this task's Python runs", "aria-label": "Where Python runs" });
  const model = select(await modelOptions(), "", { "data-keep": "new-model", title: "Which model does it. Forge picks the best one for this kind of work unless you choose.", "aria-label": "Model" });
  const when = select(WHEN_OPTIONS, "", { "data-keep": "new-when", title: "When it starts", "aria-label": "When it starts" });
  // One model, Two minds (two answers merged once) or a research pair
  // (a drafter and a reviewer going back and forth).
  const minds = select([["", "One model"], ["minds", "Two minds"], ["pair", "Research pair"]], "", { "data-keep": "new-minds", "aria-label": "How many models",
    title: "Two minds: two models answer separately, then a merge keeps the best of both. Research pair: one model drafts, another reviews with a % complete, and they go back and forth until both rate it complete enough. Both take longer." });
  // The empty choice follows Settings › Research pair: name what that is.
  const pd = (await api("GET", "/api/pair").catch(() => null) || {}).settings || { threshold: 85, max_rounds: 4, creativity: 3, toughness: 3 };
  const pairAt = select([["", "Agree at " + pd.threshold + "% (default)"], ...PAIR_AGREE_AT.map((p) => [String(p), "Agree at " + p + "%"])], "", { "data-keep": "new-pair-at", style: "width:auto", "aria-label": "Agree at",
    title: "The % complete both the drafter and the reviewer must give before the final answer is written. Higher: more rounds and a stricter bar. The default is set in Settings › Research pair." });
  const pairRounds = select([["", "At most " + pd.max_rounds + (pd.max_rounds === 1 ? " round" : " rounds") + " (default)"], ...[1, 2, 3, 4, 5, 6, 8, 10].map((r) => [String(r), "At most " + r + (r === 1 ? " round" : " rounds")])], "", { "data-keep": "new-pair-rounds", style: "width:auto", "aria-label": "Most rounds",
    title: "The most reviews before Forge writes the final answer from what there is." });
  // How bold the drafter is and how tough the reviewer is, for this pair only.
  const pairCreative = select([["", "Drafter: " + (PAIR_CREATIVITY[pd.creativity - 1] || "Balanced") + " (default)"], ...PAIR_CREATIVITY.map((w, i) => [String(i + 1), "Drafter: " + w])], "", { "data-keep": "new-pair-creativity", style: "width:auto", "aria-label": "Drafter", title: PAIR_STYLE_HELP.creativity });
  const pairTough = select([["", "Reviewer: " + (PAIR_TOUGHNESS[pd.toughness - 1] || "Expert") + " (default)"], ...PAIR_TOUGHNESS.map((w, i) => [String(i + 1), "Reviewer: " + w])], "", { "data-keep": "new-pair-toughness", style: "width:auto", "aria-label": "Reviewer", title: PAIR_STYLE_HELP.toughness });
  // Which models draft and review; Forge picks two that differ unless you choose.
  const names = (await modelOptions()).slice(1);
  const pairDrafter = select([["", "Drafter model: Forge picks the best for the task"], ...names.map(([v, n]) => [v, "Drafter model: " + n])], "", { "data-keep": "new-pair-drafter", style: "width:auto", "aria-label": "Drafter model",
    title: "The model that researches and writes each draft. Forge picks: the best model for this kind of work." });
  const pairReviewer = select([["", "Reviewer model: Forge picks a different one"], ...names.map(([v, n]) => [v, "Reviewer model: " + n])], "", { "data-keep": "new-pair-reviewer", style: "width:auto", "aria-label": "Reviewer model",
    title: "The model that reviews each draft and gives it a % complete. Forge picks: a capable model that differs from the drafter, so it catches more." });
  const pairSubs = select([["", "Sub-questions: as Settings"], ["1", "Sub-questions: allowed"], ["0", "Sub-questions: not allowed"]], "", { "data-keep": "new-pair-subs", style: "width:auto", "aria-label": "Sub-questions", title: PAIR_SUB_HELP });
  const pairBox = h("div", { class: "row", style: "gap:8px;flex-wrap:wrap" }, pairAt, pairRounds, pairCreative, pairTough, pairDrafter, pairReviewer, pairSubs);
  const showPair = () => { pairBox.style.display = minds.value === "pair" ? "" : "none"; };
  minds.addEventListener("change", showPair);
  showPair();
  const docPacks = await readyDocs();
  const docsPick = docPacks.length ? select([["", "Docs: as set up"], ...docPacks.map((p) => [p.slug, "Docs: + " + p.name])], "", { "data-keep": "new-docs", "aria-label": "Docs", title: "Reference docs it can search, on top of the ones its project and role use (see Docs)" }) : null;
  const summary = h("span", {});
  const pickText = (sel) => sel.options[sel.selectedIndex] ? sel.options[sel.selectedIndex].textContent : "";
  const say = () => {
    summary.textContent = [
      role.value ? "as " + role.value : "Forge picks who",
      model.value ? "with " + model.value : "and the best model",
      when.value ? pickText(when).toLowerCase() : "starts now",
      python.value ? "Python: " + pickText(python) : "",
      docsPick && docsPick.value ? pickText(docsPick) : "",
      minds.value === "minds" ? "two minds" : minds.value === "pair" ? "research pair" + (pairAt.value ? " at " + pairAt.value + "%" : "") + (pairRounds.value ? ", at most " + pairRounds.value + " rounds" : "") +
        (pairDrafter.value ? ", " + pairDrafter.value + " drafts" : "") + (pairReviewer.value ? ", " + pairReviewer.value + " reviews" : "") +
        (pairCreative.value ? ", " + PAIR_CREATIVITY[pairCreative.value - 1].toLowerCase() + " drafter" : "") + (pairTough.value ? ", " + PAIR_TOUGHNESS[pairTough.value - 1].toLowerCase() + " reviewer" : "") + (pairSubs.value ? (pairSubs.value === "1" ? ", sub-questions allowed" : ", no sub-questions") : "") : "",
    ].filter(Boolean).join(" · ");
  };
  for (const el of [role, model, when, python, docsPick, minds, pairAt, pairRounds, pairCreative, pairTough, pairDrafter, pairReviewer, pairSubs]) if (el) {
    // Start from what was picked before a redraw, so the summary line says it.
    const was = document.querySelector(`#main [data-keep="${el.dataset.keep}"]`);
    if (was && was.value && [...el.options].some((o) => o.value === was.value)) el.value = was.value;
    el.addEventListener("change", say);
  }
  showPair();
  say();
  const el = h("details", { class: "ask-options", open: askOptionsOpen || null, ontoggle: (e) => { askOptionsOpen = e.currentTarget.open; } },
    h("summary", { class: "small" }, h("span", { class: "muted" }, "Options: "), summary),
    h("div", { class: "row", style: "margin-top:8px" },
      h("div", { class: "grow", style: "min-width:200px" }, role),
      h("div", {}, model), h("div", {}, python), docsPick && h("div", {}, docsPick), h("div", {}, when),
      h("div", {}, minds), pairBox),
    askChips(prompt, role, python));
  return {
    el,
    values: () => ({
      role: role.value || null, model: model.value || null, at: when.value || null, ...pythonChoice(python.value),
      docs: docsPick && docsPick.value ? [docsPick.value] : [],
      minds: minds.value === "minds", pair: minds.value === "pair",
      pair_threshold: minds.value === "pair" && pairAt.value ? Number(pairAt.value) : null,
      pair_rounds: minds.value === "pair" && pairRounds.value ? Number(pairRounds.value) : null,
      pair_creativity: minds.value === "pair" && pairCreative.value ? Number(pairCreative.value) : null,
      pair_toughness: minds.value === "pair" && pairTough.value ? Number(pairTough.value) : null,
      pair_drafter: minds.value === "pair" && pairDrafter.value ? pairDrafter.value : null,
      pair_reviewer: minds.value === "pair" && pairReviewer.value ? pairReviewer.value : null,
      pair_subquestions: minds.value === "pair" && pairSubs.value ? pairSubs.value === "1" : null,
    }),
    reset: () => { minds.value = ""; showPair(); say(); },
    // The Research pair chip sets the pair here; picking it here lights the chip.
    setPair: (on) => { if (on) minds.value = "pair"; else if (minds.value === "pair") minds.value = ""; showPair(); say(); },
    onMinds: (fn) => minds.addEventListener("change", () => fn(minds.value)),
    role,
  };
}
let askOptionsOpen = false;
// The thinking level picked on the ask box for the next task.
let askThink = "";

// The ask box: one box for every kind of ask. Ctrl+Enter starts it.
async function homeAskCard(here) {
  const box = h("textarea", { id: "home-ask", "data-keep": "home-ask", rows: 3, spellcheck: "true", "aria-label": "What do you want?",
    placeholder: "Ask a question, or say what to get done. e.g. Compare SQLite and DuckDB for a small app. Start with @coder, @researcher or another role to pick who does it." });
  // What you were typing, so the guess under the box survives a redraw.
  const was = document.querySelector('#main [data-keep="home-ask"]');
  if (was) box.value = was.value;
  if (askFill) { box.value = askFill; askFill = ""; }
  const task = await taskOptions(here, box);
  const quickModel = select(await modelOptions("Forge picks (a model already loaded if there is one)"), quick.model, { title: "Which model answers", "aria-label": "Which model answers" });
  quickModel.addEventListener("change", () => { quick.model = quickModel.value; });
  const quickThink = thinkSelect(quick.think, { class: "chip-select" });
  quickThink.addEventListener("change", () => { quick.think = quickThink.value; });
  const taskThink = thinkSelect(askThink, { class: "chip-select" });
  taskThink.addEventListener("change", () => { askThink = taskThink.value; });
  const review = h("input", { type: "checkbox", checked: "checked", "data-keep": "epic-review", style: "width:auto" });
  const guard = h("input", { type: "checkbox", checked: "checked", "data-keep": "epic-guardrails", style: "width:auto" });
  const where = await spaceChooser("own");
  const webNote = webHint(box, task.role);
  const askProject = askProjectLine(box);
  const remindWhen = momentPicker("remind-when", "When: as you said it above, or say it here, e.g. when the design is done");
  const panels = {
    quick: h("div", { class: "row small", style: "gap:10px" }, quickModel, quickThink),
    task: h("div", {}, task.el, h("div", { class: "row small", style: "gap:10px;margin-top:6px" }, taskThink)),
    pair: null,
    epic: h("div", {},
      h("label", { class: "row small", style: "gap:6px;margin:0" }, review, "Let me review the plan first"),
      h("label", { class: "row small", style: "gap:6px;margin:4px 0 0", title: "Writes .forge/guardrails.py into its folder: each step is then checked with a linter, a type check and tests for whatever code is there, and is only done when they pass. A folder that is a git repository is left alone: set them up from the epic's page." },
        guard, "Set up guardrails for code: lint, type check and tests on every step"),
      h("details", { class: "ask-options" }, h("summary", { class: "small" }, h("span", { class: "muted" }, "Where it works: "), "its own folder and container (change)"), where.el)),
    schedule: h("div", { class: "muted small" }, "Say when in your own words, e.g. every weekday at 7am. Forge drafts the schedule and you confirm it before it is added. Or use the ",
      h("a", { href: "#/schedules" }, "schedule form"), "."),
    remind: h("div", {}, remindWhen.el,
      h("div", { class: "muted small", style: "margin-top:6px" }, "Forge shows you the note then, under Needs you. It never starts anything because of one.")),
  };
  const why = h("span", { class: "muted small ask-why" });
  const chips = ASK_KINDS.map(([k, name, say]) => h("button", { type: "button", class: "chip ask-kind", "data-kind": k, title: say, "aria-pressed": "false",
    onclick: () => { homeKind = homeKind === k ? "" : k; update(); } }, name));
  const startBtn = h("button", { class: "primary ask-start" }, "Start");
  const star = h("button", { type: "button", class: "chip star-chip", "aria-pressed": askImportant ? "true" : "false",
    title: "Important: its result stays at the top of To read until you read it, and your phone gets a ping when it finishes",
    onclick: () => { askImportant = !askImportant; star.classList.toggle("on", askImportant); star.setAttribute("aria-pressed", askImportant ? "true" : "false"); star.textContent = askImportant ? "★ Important" : "☆ Important"; } },
    askImportant ? "★ Important" : "☆ Important");
  if (askImportant) star.classList.add("on");
  const laterBtn = h("button", { class: "ask-later", title: "Keep it in the project without starting it; start it from Tasks when you are ready" }, "Save for later");
  // A clip or a picture goes with a task, so an ask with one is never a quick answer.
  const kindNow = () => {
    const k = homeKind || guessKind(box.value).kind;
    return (askClip || picturesFor("ask").length) && k === "quick" ? "task" : k;
  };
  const sharpen = sharpenTools(box, () => askProject.project(), () => update());
  const clipBox = h("div", {});
  const clip = clipTools(() => { refill(clipBox, clip.chip() || ""); update(); });
  refill(clipBox, clip.chip() || "");
  const pics = pictureTools("ask", box);
  function update() {
    const k = kindNow();
    for (const c of chips) { const on = c.dataset.kind === k; c.classList.toggle("on", on); c.setAttribute("aria-pressed", on ? "true" : "false"); }
    // A research pair is a task with the pair picked, so it shows the task's options.
    const shown = k === "pair" ? "task" : k;
    for (const [name, el] of Object.entries(panels)) if (el) el.style.display = name === shown ? "" : "none";
    task.setPair(k === "pair");
    webNote.style.display = shown === "task" || k === "schedule" ? "" : "none";
    laterBtn.style.display = shown === "task" ? "" : "none";
    clip.btn.style.display = shown === "task" ? "" : "none";
    clipBox.style.display = shown === "task" ? "" : "none";
    if (pics.btn) pics.btn.style.display = shown === "task" ? "" : "none";
    if (pics.row) pics.row.style.display = shown === "task" ? "" : "none";
    star.style.display = shown === "task" || k === "schedule" ? "" : "none";
    // Offered only when that is what you wrote, or you picked it.
    for (const c of chips) if (c.dataset.kind === "remind") c.style.display = k === "remind" || guessKind(box.value).kind === "remind" ? "" : "none";
    startBtn.textContent = { remind: "Keep it", quick: "Ask", task: "Start", pair: "Start the pair", epic: "Start planning", schedule: "Set it up" }[k];
    const g = guessKind(box.value);
    refill(why, homeKind
      ? h("span", {}, "You picked this. ", h("button", { type: "button", class: "link small", onclick: () => { homeKind = ""; update(); } }, "Let Forge pick"))
      : box.value.trim() && g.why ? "Forge's guess: " + g.why + "." : "");
  }
  box.addEventListener("input", () => { if (!box.value.trim()) askNote = 0; update(); });
  task.onMinds((v) => { if (v === "pair") homeKind = "pair"; else if (kindNow() === "pair") homeKind = "task"; update(); });
  const start = (queue) => act(async () => {
    const k = kindNow();
    const seen = k === "task" || k === "pair" ? picturesFor("ask") : [];
    const text = box.value.trim() || (seen.length ? pictureWords(seen) : "");
    if (!text) throw new Error(k === "quick" ? "Ask something first." : "Say what you want done first.");
    const title = text.split("\n")[0].slice(0, 80);
    let r;
    if (k === "remind") {
      r = await api("POST", "/api/moments", { text, when: remindWhen.value() || null, project: askProject.project() });
      box.value = ""; homeKind = ""; remindWhen.clear(); askProject.reset();
      render();
      return { said: "Kept: " + r.text + ", " + momentWords(r) };
    }
    noteAsked();
    // Suggestions picked into the box go with this ask.
    if (k !== "quick") takeSuggestions("ask");
    if (k === "quick") {
      box.value = ""; homeKind = "";
      return sendQuick(text);
    } else if (k === "epic") {
      const g = splitGoal(text);
      r = await api("POST", "/api/epics", Object.assign({ goal: g.goal, spec: g.notes, project: askProject.project(), review: review.checked, guardrails: guard.checked }, where.value()));
      box.value = ""; homeKind = ""; askProject.reset();
      location.hash = "#/epics/" + r.epic.id;
      return { said: "Planning" };
    } else {
      // With a clip or pictures: add them before the task starts, so its first run sees them.
      const withClip = !!askClip || seen.length > 0;
      r = await api("POST", "/api/tasks", Object.assign({ project: askProject.project(), title, spec: text, queue: queue && !withClip, important: askImportant, think: askThink || null }, k === "task" || k === "pair" ? task.values() : {}));
      if (withClip) {
        await attachPictures("ask", r.id);
        await attachAskClip(r.id);
        if (queue) await api("POST", `/api/tasks/${r.id}/queue`);
      }
      sharpenShown = null; termsShown = null;
      box.value = ""; homeKind = ""; task.reset(); askImportant = false; askThink = ""; askProject.reset();
      if (queue) location.hash = "#/tasks/" + r.id;
      else render();
      return Object.assign(r, { said: !queue ? "Saved #" + r.id + " for later" : (r.away ? "Starts when you're away from the PC" : r.not_before ? "Starts " + localTime(r.not_before) : "Started") + (r.web_why ? "; it may read the web because " + r.web_why : "") });
    }
  }, (r) => (r && r.said) || "Answered");
  startBtn.addEventListener("click", start(true));
  laterBtn.addEventListener("click", start(false));
  box.addEventListener("keydown", (e) => { if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); startBtn.click(); } });
  const saveUsual = act(async () => {
    const text = box.value.trim();
    if (!text) throw new Error("Type the ask first, then save it as a usual.");
    const u = await homeUsuals();
    return saveUsuals([...u.usuals, text]);
  }, "Saved: it's under Your usual now");
  // The everyday controls stay in sight (the kind, speak, Start); the rest
  // wait under More, which stays open once you open it, and opens by
  // itself when something in it is on.
  const more = h("div", { class: "row ask-more", style: "gap:8px;flex-wrap:wrap" }, star, sharpen.btn, pics.btn, pics.input, clip.btn, clip.input, laterBtn, sharpen.teachBtn);
  const moreBtn = h("button", { type: "button", class: "chip ask-more-btn", title: "Important, Sharpen my ask, add a picture or a clip, Save for later, Teach me the terms" });
  const showMore = (on) => { more.hidden = !on; moreBtn.textContent = on ? "Less ▴" : "More ▾"; moreBtn.setAttribute("aria-expanded", on ? "true" : "false"); };
  moreBtn.addEventListener("click", () => { const on = more.hidden; writeStore("forge-ask-more", on ? "open" : ""); showMore(on); });
  showMore(readStore("forge-ask-more") === "open" || askImportant || !!askClip);
  const card = h("div", { class: "card ask-card home-ask" },
    h("div", { class: "row", style: "gap:8px;align-items:center" }, h("label", { for: "home-ask", class: "ask-label" }, "What do you want?"),
      infoTip("home-ask", "What the ask box does",
        h("p", {}, "One box for everything. Type what you want and Forge guesses the kind of ask; press another under the box to change it."),
        h("p", {}, h("b", {}, "Answer now"), ": a quick answer with no tools. ", h("b", {}, "Do it as a task"), ": a model does the work with tools, now or later. ",
          h("b", {}, "Research pair"), ": two models go back and forth, one drafting and one reviewing, until both rate it complete enough (under Options: Agree at, Most rounds, how bold the drafter and how tough the reviewer are, and which models draft and review). Forge never picks this by itself. ", h("b", {}, "Plan it as an epic"), ": a big goal planned into steps first. ", h("b", {}, "Repeat it"), ": Forge drafts a schedule and you confirm it."),
        h("p", {}, "Write ", h("b", {}, "remind me…"), " and Forge keeps a note instead: \"When the design is done, remind me about the tests\", \"Remind me to renew the domain tomorrow at 9am\". It is shown to you at that moment and nothing else happens."),
        h("p", {}, "Paste a picture into the box, or add one under More, and press ", h("b", {}, "Mark it up"), " to circle parts of it and write a note for each."),
        h("p", {}, h("b", {}, "Your usual"), " keeps asks you run often: press one to put it in the box. Asks you typed more than once lately are offered with a +. Ctrl+Enter starts; N or + New brings you here from any page."))),
    box, webNote,
    h("div", { class: "row spread ask-kinds" },
      h("div", { class: "row", style: "gap:6px;flex-wrap:wrap" }, h("span", { class: "muted small" }, "Forge will:"), chips, why),
      h("span", { class: "row", style: "gap:8px" }, moreBtn, micButton(box), startBtn)),
    more,
    sharpen.panel, pics.row, clipBox,
    askProject.el,
    Object.values(panels),
    await usualsRow(box, update, saveUsual));
  update();
  if (focusAskNext) { focusAskNext = false; setTimeout(() => box.focus(), 0); }
  return card;
}

// Your usual asks under the box: press one to put it in the box.
async function usualsRow(box, update, saveUsual) {
  const u = await homeUsuals();
  const fill = (text) => () => { box.value = text; update(); box.focus(); };
  const short = (t) => (t.length > 48 ? t.slice(0, 46) + "…" : t).split("\n")[0];
  return h("div", { class: "row usuals", style: "gap:6px;flex-wrap:wrap" },
    h("span", { class: "muted small" }, "Your usual:"),
    u.usuals.map((t, i) => h("span", { class: "usual" },
      h("button", { type: "button", class: "chip", title: t, onclick: fill(t) }, short(t)),
      homeEdit && h("button", { type: "button", class: "link small", "aria-label": "Remove " + short(t) + " from your usual asks",
        onclick: act(() => saveUsuals(u.usuals.filter((_, j) => j !== i)), "Removed") }, "×"))),
    u.repeated.map((r) => h("button", { type: "button", class: "chip suggest", title: "You asked this " + r.times + " times lately. Press to keep it as a usual.",
      onclick: act(() => saveUsuals([...u.usuals, r.text]), "Kept as a usual") }, "+ " + short(r.text))),
    h("button", { type: "button", class: "chip suggest", title: "Keep what is in the box as one of your usual asks", onclick: saveUsual }, "+ Save this ask as a usual"),
    !u.usuals.length && !u.repeated.length && h("span", { class: "muted small" }, "Asks you run often show here."));
}

// Quick chat: a question answered now by a model, with no tools, no
// queue and no task. The conversation stays in this window until you
// start a new one; "Make it a task" carries it over when work is needed.
const quick = { turns: JSON.parse(sessionStorage.getItem("forge-quick") || "[]"), busy: false, model: "", think: "" };
// How full the last quick answer's window got.
function quickRing() {
  const last = [...quick.turns].reverse().find((t) => t.role === "assistant" && t.window);
  return last ? contextRing(last.used, last.window, "the quick chat's") : null;
}
function keepQuick() { sessionStorage.setItem("forge-quick", JSON.stringify(quick.turns.slice(-40))); }
async function sendQuick(text) {
  if (quick.busy) throw new Error("Still answering the last one.");
  quick.turns.push({ role: "user", content: text });
  quick.busy = true; keepQuick(); render();
  try {
    const r = await api("POST", "/api/quick", { messages: quick.turns.filter((t) => t.role !== "error").map(({ role, content }) => ({ role, content })), model: quick.model || null, think: quick.think || null });
    quick.turns.push({ role: "assistant", content: r.answer, model: r.model, ms: r.ms, used: r.used, window: r.window });
    return { said: "Answered by " + r.model };
  } catch (e) {
    quick.turns.push({ role: "error", content: e.message || String(e) });
    throw e;
  } finally { quick.busy = false; keepQuick(); render(); }
}
function quickChat() {
  if (!quick.turns.length && !quick.busy) return "";
  const asTask = act(async () => {
    const said = quick.turns.filter((t) => t.role !== "error").map((t) => (t.role === "user" ? "Me: " : "Quick answer: ") + t.content).join("\n\n");
    const first = (quick.turns.find((t) => t.role === "user") || {}).content || "From quick chat";
    const t = await api("POST", "/api/tasks", { project: currentProject || "inbox", title: first.split("\n")[0].slice(0, 80), spec: "From a quick chat; carry on from here with the tools you need.\n\n" + said, queue: true });
    quick.turns = []; keepQuick();
    location.hash = "#/tasks/" + t.id;
    return t;
  }, "Started as a task");
  return h("div", { class: "card quick-card" },
    h("div", { class: "row spread" }, h("h3", {}, "Quick answers"),
      h("span", { class: "row small", style: "gap:10px" },
        quickRing(),
        quick.turns.some((t) => t.role === "assistant") && h("button", { class: "link small", title: "Start a task with this conversation, so a model can use tools to do the work", onclick: asTask }, "Make it a task"),
        h("button", { class: "link small", title: "Clear this conversation", onclick: () => { quick.turns = []; keepQuick(); render(); } }, "New chat"))),
    h("div", { class: "chat quick-chat" }, quick.turns.map((t) => t.role === "user"
      ? h("div", { class: "event msg you" }, h("div", { class: "bubble" }, t.content))
      : t.role === "error" ? h("div", { class: "event msg error" }, h("div", { class: "who" }, "Couldn't answer"), h("div", { class: "bubble" }, t.content))
      : h("div", { class: "event msg model" }, h("div", { class: "who" }, (t.model || "Forge") + (t.ms ? " · " + secs(t.ms) : "")), h("div", { class: "bubble" }, markdown(t.content)), readAloud(t.content))),
      quick.busy && h("div", { class: "event msg model working" }, h("div", { class: "bubble muted" }, "Thinking…"))),
    h("div", { class: "muted small" }, "Ask a follow-up in the box above; it carries on this chat while Answer now is picked."));
}

// One status line in place of the banners: green when all is well, amber
// when Forge is holding back, red for problems. Open it for the detail.
function statusLevel(s) {
  if (s.problems_unseen > 0) return ["bad", s.problems_unseen === 1 ? "1 new problem was logged" : s.problems_unseen + " new problems were logged"];
  if (s.pause_all) return ["hold", "Everything is paused " + pauseAllUntil(s.pause_all)];
  if (s.on_hold) return ["hold", "New tasks are on hold"];
  if (s.stepping_aside) return ["hold", "Paused: " + s.stepping_aside];
  if (s.quiet_hours && inQuietHours(s.quiet_hours)) return ["hold", "Quiet hours (" + quietWords(s.quiet_hours) + "): nothing new starts"];
  return ["ok", "Running normally"];
}
function statusPill(s) {
  const [level, words] = statusLevel(s);
  const running = (s.running || []).length;
  const counts = [running ? running + " working" : "nothing working", s.queued ? s.queued + " queued" : ""].filter(Boolean).join(" · ");
  const more = homeBanners(s).filter(Boolean);
  return h("details", { class: "status-pill " + level, "data-keep": "status-pill" },
    h("summary", {}, h("span", { class: "dot", "aria-hidden": "true" }), h("span", { class: "words" }, words), h("span", { class: "muted" }, counts),
      h("span", { class: "muted small" }, more.length ? "Details ▾" : "")),
    h("div", { class: "status-more" },
      more.length ? more : h("div", { class: "muted small" }, "Nothing is holding Forge back."),
      h("div", { class: "row small", style: "margin-top:8px;gap:14px" },
        h("label", { class: "switch small", title: "Off holds new tasks: running ones carry on, nothing new starts until you turn it back on" },
          h("input", { type: "checkbox", role: "switch", checked: !s.on_hold || null, onchange: (e) => act(() => api("POST", "/api/hold", { on_hold: !e.target.checked }), e.target.checked ? "New tasks start again" : "New tasks are on hold")() }),
          h("span", {}, s.on_hold ? "New tasks: held" : "New tasks: on")),
        h("a", { href: "#/report" }, "Morning report"),
        h("a", { href: "#/pc" }, "This PC"))));
}

// The boxes on Home, in your order; Edit Home shows, hides and moves them.
const HOME_BOXES = [["needs", "Needs you", 2], ["working", "Working now", 1], ["read", "Results to read", 2], ["reports", "Today's reports", 1], ["coming", "Coming up", 1], ["noticed", "Forge noticed", 1], ["pc", "This PC", 1], ["projects", "Projects", 1]];
let homeEdit = false;
function homeLayout() {
  let saved;
  try { saved = JSON.parse(readStore("forge-home-boxes") || "{}") || {}; } catch (e) { saved = {}; }
  const known = HOME_BOXES.map((b) => b[0]);
  const order = (saved.order || []).filter((k) => known.includes(k));
  for (const k of known) if (!order.includes(k)) order.push(k);
  return { order, hidden: (saved.hidden || []).filter((k) => known.includes(k)) };
}
function saveHomeLayout(l) { writeStore("forge-home-boxes", JSON.stringify(l)); render(); }
function moveBox(order, key, by) {
  const out = order.slice();
  const i = out.indexOf(key), j = i + by;
  if (i < 0 || j < 0 || j >= out.length) return out;
  [out[i], out[j]] = [out[j], out[i]];
  return out;
}

const upcomingCache = { at: 0, data: null };
async function homeUpcoming() {
  if (!upcomingCache.data || Date.now() - upcomingCache.at > 60000) {
    upcomingCache.data = await api("GET", "/api/schedules/upcoming?days=2").catch(() => upcomingCache.data);
    upcomingCache.at = Date.now();
  }
  return upcomingCache.data;
}

// The Try Forge asks, read at most once a minute like the boxes above.
const triesCache = { at: 0, data: null };
async function homeTries() {
  if (!triesCache.data || Date.now() - triesCache.at > 60000) {
    try { triesCache.data = await api("GET", "/api/try"); } catch (e) { if (e instanceof NeedToken) throw e; }
    triesCache.at = Date.now();
  }
  return triesCache.data;
}

async function home() {
  const s = status;
  const tp = s.task_projects || {};
  const titles = s.task_titles || {};
  const projects = await loadProjects();
  const here = currentProject ? projectInfo(currentProject) : null;
  const toInbox = (key) => () => { inboxSel = key; location.hash = "#/inbox"; };
  const approvals = (s.pending_approvals || []).filter((a) => inProject(tp[String(a.task_id)]));
  const asking = new Set(approvals.map((a) => a.task_id));
  const waiting = (s.waiting || []).filter((t) => inProject(t.project) && !asking.has(t.id));
  const others = [
    ...(s.epic_reviews || []).filter((e) => inProject(e.project)).map((e) => ({ key: "e:" + e.id, tag: "Plan", title: "Epic #" + e.id + " " + e.goal, sub: planWaitWords(e) })),
    ...(currentProject ? [] : s.scout_decide || []).map((m) => ({ key: "m:" + m.model, tag: "Keep?", title: m.model, sub: "Tested: " + m.advice })),
    ...(currentProject ? [] : s.lineup_decide || []).map((c) => ({ key: "l:" + c.key, tag: c.kind === "promote" ? "Promote?" : "Move out?", title: c.model, sub: c.why })),
    ...(currentProject ? [] : s.budget_decide || []).map((d) => ({ key: "b:" + d.epic, tag: "Budget", title: "Epic #" + d.epic + " " + d.goal, sub: Math.round(d.standing.share * 100) + "% of its " + d.standing.by + " budget used" })),
    // Outside tools (Claude Code, your scripts) that said they need you.
    ...(currentProject ? [] : s.outside || []).filter((x) => x.state === "waiting").map((x) => ({ key: "o:" + x.key, href: "#/ai-tools", tag: "Waiting", title: x.tool, sub: x.note || "Wants you" + ((x.folder || "").split(/[\\/]/).filter(Boolean).length ? " in " + x.folder.split(/[\\/]/).filter(Boolean).pop() : "") })),
  ];
  const notes = notesUp(s);
  const needCount = approvals.length + waiting.length + others.length + notes.length;
  // The first two get their buttons right here; the rest open in the Inbox.
  const full = [...approvals.map((a) => ({ a })), ...waiting.filter((t) => !t.proposal).map((t) => ({ t }))].slice(0, 2);
  const shownFull = new Set(full.map((x) => (x.a ? "a:" + x.a.id : "w:" + x.t.id)));
  const rest = [
    ...approvals.filter((a) => !shownFull.has("a:" + a.id)).map((a) => ({ key: "a:" + a.id, tag: "Approve", title: "#" + a.task_id + " " + (titles[String(a.task_id)] || "Task"), sub: "Wants to " + (a.details && a.details.headline ? a.details.headline : a.action) })),
    ...waiting.filter((t) => !shownFull.has("w:" + t.id)).map((t) => ({ key: "w:" + t.id, tag: t.proposal ? "Split" : "Waiting", title: "#" + t.id + " " + t.title, sub: t.proposal ? "Wants to split into steps" : t.waiting ? t.waiting.why : "Waiting for you" })),
    ...others,
  ];
  const line = (it) => h("button", { type: "button", class: "hb-row", onclick: it.href ? () => { location.hash = it.href; } : toInbox(it.key) },
    h("span", { class: "ib-tag q" }, it.tag), h("b", {}, it.title), h("span", { class: "muted small" }, it.sub));
  const running = (s.running || []).filter((r) => inProject(tp[String(r.task_id)]));
  const outsideWorking = currentProject ? [] : (s.outside || []).filter((x) => x.state !== "waiting");
  const queued = (s.queued_tasks || []).filter((t) => inProject(t.project)).sort((a, b) => (b.bump - a.bump) || (a.id - b.id));
  const toRead = (s.to_read || []).filter((t) => inProject(t.project));
  const readList = readFiltered(toRead);
  const up = await homeUpcoming();
  const coming = ((up && up.items) || []).filter((i) => inProject(i.project) && !i.skipped).slice(0, 5);
  const later = notesWaiting(s);
  const noticed = !currentProject && s.noticed ? s.noticed.top || [] : [];
  const g = (s.gpus || [])[0];
  const r = s.reading;
  const bar = (pct) => h("div", { class: "bar" }, h("div", { style: "width:" + Math.max(0, Math.min(100, pct)) + "%" }));
  const link = (href, text) => h("a", { href, class: "small" }, text);
  // Reports: only when a schedule is set to Report or one reads like news.
  const hasReports = !currentProject && s.reports && s.reports.count > 0;
  const reportList = hasReports ? await reportsList().catch(() => null) : null;
  const tag = (st) => h("span", { class: "ib-tag " + (st === "done" ? "ok" : "risky") }, st === "done" ? "Done" : st === "failed" ? "Failed" : "Check");

  const boxes = {
    needs: () => [h("h3", {}, "Needs you"), needCount ? h("span", { class: "count" }, needCount) : "", link("#/inbox", "All in Inbox"),
      h("div", { class: "hb-body" },
        !needCount ? h("div", { class: "muted small" }, "Nothing needs you right now.") : "",
        full.map((x) => x.a ? approvalCard(x.a) : homeWaiting(x.t)),
        notes.map(noteCard),
        rest.map(line))],
    working: () => [h("h3", {}, "Working now"), link("#/board", "Board"),
      h("div", { class: "hb-body" },
        running.length ? running.map((x) => h("a", { class: "hb-run", href: "#/tasks/" + x.task_id },
          h("span", { class: "row spread" }, h("b", {}, "#" + x.task_id + " " + x.title), h("span", { class: "muted small" }, x.eta ? etaLabel(x.eta) : ago(x.started_at))),
          h("span", { class: "muted small" }, x.paused ? "Paused while Forge steps aside" : [x.step ? x.step + (x.steps ? " · step " + x.steps : "") : "Starting…", x.model].filter(Boolean).join(" · ")),
          liveLine(x)))
          : h("div", { class: "muted small" }, s.on_hold ? "Nothing is running: new tasks are on hold." : "Nothing is running."),
        outsideWorking.length ? h("div", { class: "hb-next" }, h("div", { class: "muted small" }, "Other tools"), outsideWorking.slice(0, 4).map((x) => outsideRow(x, false))) : "",
        queued.length ? h("div", { class: "hb-next" }, h("div", { class: "muted small" }, "Next up (" + queued.length + " queued)"),
          queued.slice(0, 3).map((t) => h("a", { class: "row spread small", href: "#/tasks/" + t.id }, h("span", {}, "#" + t.id + " " + t.title),
            h("span", { class: "muted" }, t.bump ? "starts next" : t.away ? "when you're away" : t.not_before && new Date(t.not_before) > new Date() ? localTime(t.not_before) : "waiting for room")))) : "")],
    read: () => [h("h3", {}, "Results to read"), toRead.length ? h("span", { class: "count quiet" }, toRead.length) : "", link("#/inbox", "All in Inbox"),
      h("div", { class: "hb-body" },
        toRead.length > 1 && readChips(toRead),
        readList.length ? readList.slice(0, 8).map((t) => h("div", { class: "hb-read" + (t.important ? " important" : "") },
          h("span", { class: "row", style: "gap:4px;min-width:0" }, starButton(t.id, t.important),
            h("a", { href: "#/tasks/" + t.id }, tag(t.status), !currentProject && t.project ? projectTag(t.project) : "", h("b", {}, "#" + t.id + " " + t.title))),
          h("span", { class: "row", style: "gap:8px" }, h("span", { class: "muted small" }, ago(t.updated_at)),
            h("button", { class: "link small", title: "Read it: take it off this list", onclick: act(() => markRead([t.id]), "Filed away") }, "File away"))))
          : h("div", { class: "muted small" }, toRead.length ? "Nothing here with this filter." : "Nothing new to read. Finished work shows here until you open it."),
        readList.length > 8 && h("div", { class: "muted small" }, "And " + (readList.length - 8) + " more in the Inbox."))],
    reports: () => [h("h3", {}, "Today's reports"), s.reports && s.reports.unread ? h("span", { class: "count quiet" }, s.reports.unread) : "", link("#/reports", "All reports"),
      reportsBoxBody(reportList)],
    coming: () => [h("h3", {}, "Coming up"), link("#/schedules", "Schedules"),
      h("div", { class: "hb-body" },
        coming.length ? coming.map((i) => h("div", { class: "row spread small" },
          h("span", {}, h("b", {}, new Date(i.at).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" })), " ", i.title),
          h("span", { class: "muted" }, i.quiet ? "after quiet hours" : new Date(i.at).toDateString() === new Date().toDateString() ? "today" : new Date(i.at).toLocaleDateString(undefined, { weekday: "short" }))))
          : h("div", { class: "muted small" }, "Nothing scheduled in the next two days."),
        later.length ? h("div", { class: "hb-next" }, h("div", { class: "muted small" }, "Will remind you"), waitingNotes(later, 4)) : "",
        backgroundLine(s.background))],
    noticed: () => [h("h3", {}, "Forge noticed"), s.noticed && s.noticed.count ? h("span", { class: "count quiet" }, s.noticed.count) : "", link("#/noticed", "All"),
      h("div", { class: "hb-body" },
        noticed.length ? noticed.slice(0, 2).map((f) => h("a", { class: "hb-run", href: "#/noticed" }, h("b", {}, f.title), h("span", { class: "muted small" }, f.detail || f.fix || "")))
          : h("div", { class: "muted small" }, currentProject ? "Noticed shows on Home for all projects." : "Nothing noticed lately."))],
    pc: () => [h("h3", {}, "This PC"), link("#/system", "Live use"),
      h("div", { class: "hb-body" },
        pcHomeLine(s.pc_care),
        g && g.vram_total_mb ? h("div", { class: "gpu" }, h("div", { class: "label" }, h("span", {}, g.name.replace("NVIDIA GeForce ", "") + " memory"), h("span", {}, gb(g.vram_used_mb) + " / " + gb(g.vram_total_mb) + " GB")), bar((100 * g.vram_used_mb) / g.vram_total_mb)) : h("div", { class: "muted small" }, "No GPU readings."),
        r && h("div", { class: "row spread small" }, h("span", {}, "CPU · RAM"), h("span", { class: "muted" }, Math.round(r.cpu_percent) + "% · " + gb(r.ram_used_mb) + " / " + gb(r.ram_total_mb) + " GB")),
        (s.agents || []).map((a) => h("div", { class: "row spread small" }, h("span", {}, a.backend), h("span", { class: "muted" }, a.report ? "connected" : "not reachable"))),
        s.bench && s.bench.judged ? h("div", { class: "row spread small" }, h("span", {}, "Last bench round"), h("a", { href: "#/models" }, s.bench.passed + " / " + s.bench.judged + " passed")) : "")],
    projects: () => [h("h3", {}, "Projects"), link("#/projects/new", "New project"),
      h("div", { class: "hb-body" },
        projects.projects.filter((p) => p.name !== "inbox" || p.root).slice(0, 6).map((p) => h("button", { type: "button", class: "hb-proj", onclick: () => { setProject(p.name); render(true); } },
          h("span", { class: "row spread" }, h("span", {}, h("span", { class: "sw", style: "background:" + p.color }), p.name),
            h("span", { class: "muted small" }, p.waiting ? p.waiting + " need" + (p.waiting === 1 ? "s" : "") + " you" : p.running || p.queued ? [p.running && p.running + " working", p.queued && p.queued + " queued"].filter(Boolean).join(" · ") : p.last_active ? "active " + ago(p.last_active) : "no work yet")),
          sparkline(p.runs_30d))),
        !projects.projects.some((p) => p.name !== "inbox") && h("div", { class: "muted small" }, "Projects group work with its own folder, check and defaults."))],
  };
  const layout = homeLayout();
  const wide = Object.fromEntries(HOME_BOXES.map(([k, , w]) => [k, w]));
  const names = Object.fromEntries(HOME_BOXES.map(([k, n]) => [k, n]));
  const shown = layout.order.filter((k) => !layout.hidden.includes(k) && !(k === "noticed" && currentProject) && !(k === "projects" && currentProject) && !(k === "reports" && !reportList));
  const boxEl = (k) => {
    const parts = boxes[k]();
    const head = parts.slice(0, -1), body = parts[parts.length - 1];
    return h("section", { class: "card hbox" + (wide[k] === 2 ? " wide" : "") + (k === "needs" && needCount ? " attention" : ""), "aria-label": names[k] },
      h("div", { class: "hb-head" }, ...head),
      homeEdit && h("div", { class: "hb-edit row small" },
        h("button", { class: "small", "aria-label": "Move " + names[k] + " earlier", onclick: () => saveHomeLayout({ ...layout, order: moveBox(layout.order, k, -1) }) }, "↑ Earlier"),
        h("button", { class: "small", "aria-label": "Move " + names[k] + " later", onclick: () => saveHomeLayout({ ...layout, order: moveBox(layout.order, k, 1) }) }, "↓ Later"),
        h("button", { class: "small", onclick: () => saveHomeLayout({ ...layout, hidden: [...layout.hidden, k] }) }, "Hide")),
      body);
  };
  const tries = currentProject ? null : await homeTries();
  return h("div", { class: "home" },
    h("div", { class: "row spread home-top" },
      here ? projectHeader(here, projects.currency) : h("h1", { style: "margin:0" }, "Home"),
      statusPill(s)),
    !currentProject && pauseAllCard(s),
    updateBanner(s),
    await homeAskCard(here),
    quickChat(),
    here && projectExtras(here),
    here && await projectSummaryCard(here.name),
    here && here.root && await savedCommandsCard(here.name, false),
    here && here.root && await newestPicturesCard("/api/projects/" + encodeURIComponent(here.name), "project-" + here.name),
    h("div", { class: "home-grid" }, shown.map(boxEl)),
    homeEdit && layout.hidden.length ? h("div", { class: "row small", style: "gap:8px;flex-wrap:wrap" }, h("span", { class: "muted" }, "Hidden:"),
      layout.hidden.map((k) => h("button", { class: "small", onclick: () => saveHomeLayout({ ...layout, hidden: layout.hidden.filter((x) => x !== k) }) }, "Show " + names[k]))) : "",
    h("div", { class: "row spread home-foot" },
      h("span", { class: "row", style: "gap:8px" },
        h("button", { class: homeEdit ? "primary small" : "small", "aria-pressed": homeEdit ? "true" : "false", onclick: () => { homeEdit = !homeEdit; render(); } }, homeEdit ? "Done editing" : "Edit Home"),
        infoTip("home-edit", "What Edit Home does", h("p", {}, "Move each box earlier or later, or hide the ones you don't use. Hidden boxes are listed at the bottom with Show. Your usual asks get an × to remove them. The layout is kept on this PC.")),
        homeEdit && h("button", { class: "small", onclick: () => { writeStore("forge-home-boxes", ""); render(); } }, "Put boxes back as they were")),
      h("span", { class: "muted small" }, "The full list with a reading pane and keys is the ", h("a", { href: "#/inbox" }, "Inbox"), " tab.")),
    tries && tries.enabled && tryCard(tries.examples),
    (s.missed_schedules || []).length ? h("div", {},
      h("h2", {}, "Caught up"),
      s.missed_schedules.map((m) => h("div", { class: "card small" },
        `Schedule "${m.schedule}" missed ${m.missed} time(s) while the PC was off; ran once as task #${m.caught_up_as_task}.`))) : "");
}

// Put a result back in To read.
function markUnread(id) {
  for (const k of [...readSent]) if (k.startsWith(id + "@")) readSent.delete(k);
  return api("POST", "/api/inbox/read", { ids: [id], unread: true });
}

// ---------- important results ----------

// ★ Important: a result kept at the top of To read, however old and
// however many, until you read or file it away; it pings your phone when
// it finishes. Star it before it runs, after, or make a schedule's or a
// project's results important.
const READ_FILTERS = [["all", "All", () => true], ["important", "★ Important", (t) => t.important], ["mine", "Mine", (t) => t.source === "mine"],
  ["schedule", "Schedules", (t) => t.source === "schedule"], ["forge", "Forge's own", (t) => t.source === "forge"]];
let readFilter = readStore("forge-read-filter") || "all";
function readFiltered(list) {
  const f = READ_FILTERS.find((x) => x[0] === readFilter) || READ_FILTERS[0];
  return list.filter(f[2]);
}
function readChips(list) {
  return h("div", { class: "row read-chips", role: "group", "aria-label": "Show results" },
    READ_FILTERS.map(([k, name, test]) => {
      const n = list.filter(test).length;
      return (k === "all" || n || readFilter === k) && h("button", { type: "button", class: "chip" + (readFilter === k ? " on" : ""), "aria-pressed": readFilter === k ? "true" : "false",
        onclick: () => { readFilter = k; writeStore("forge-read-filter", k); render(); } }, name + (k === "all" ? "" : " " + n));
    }));
}
function starButton(id, on) {
  return h("button", { type: "button", class: "star" + (on ? " on" : ""), "aria-pressed": on ? "true" : "false",
    title: on ? "Important: kept at the top of To read until you read it. Press to take the star away." : "Mark important: kept at the top of To read until you read it, and your phone gets a ping when it finishes",
    "aria-label": on ? "Important; press to take the star away" : "Mark important",
    onclick: (e) => { e.preventDefault(); e.stopPropagation(); act(() => api("POST", "/api/tasks/" + id + "/important", { on: !on }), on ? "Not important" : "Marked important")(); } }, on ? "★" : "☆");
}
const importantCache = { data: null };
async function importantNames() {
  if (!importantCache.data) importantCache.data = await api("GET", "/api/important").catch(() => ({ schedules: [], projects: [] }));
  return importantCache.data;
}
function setImportantName(kind, name, on) {
  return act(async () => {
    importantCache.data = await api("POST", "/api/important", { [kind]: name, on });
    return importantCache.data;
  }, on ? "Its results are important from now on" : "Its results are no longer important");
}
