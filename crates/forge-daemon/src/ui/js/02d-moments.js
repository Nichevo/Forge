// ---------- Notes that wait for a moment ----------

// "When the design is done, remind me about the tests." Forge keeps the
// note and shows it when its moment comes; it never acts on one. A note
// that is up is a card in Needs you, the rest wait in Coming up.

// Asking to be reminded, not asking to be told ("remind me what a monad is").
const REMIND_WORDS = /\b(remind\s+me|don['’]?t\s+let\s+me\s+forget)\b(?!\s+(what|how|why|who|which|whether|where)\b)/i;
// Moments one press away; the words go to Forge as they are.
const MOMENTS = [["in 1 hour", "In an hour"], ["tomorrow at 9am", "Tomorrow at 9am"], ["next week", "Next week"], ["next time", "Next time I ask for something here"]];

function notesUp(s) { return ((s.notes && s.notes.up) || []).filter((n) => inProject(n.project)); }
function notesWaiting(s) { return ((s.notes && s.notes.waiting) || []).filter((n) => inProject(n.project)); }
// Where the note says it waits, as the end of a sentence.
function momentWords(n) { return n.when_words || "later"; }

// When to bring a note up: your own words, or one of the usual moments.
function momentPicker(key, placeholder) {
  const words = h("input", { type: "text", "data-keep": key, placeholder, "aria-label": "When to remind you" });
  const el = h("div", { class: "moment-pick" }, words,
    h("div", { class: "row", style: "gap:6px;flex-wrap:wrap" }, MOMENTS.map(([w, name]) =>
      h("button", { type: "button", class: "chip", onclick: () => { words.value = w; } }, name))));
  return { el, value: () => words.value.trim(), clear: () => { words.value = ""; } };
}

// The note the ask box was filled from: starting the ask ticks it off.
let askNote = 0;
function askAboutNote(n) {
  askNote = n.id;
  if (!currentProject && n.project !== UNSORTED) askProjectPick = n.project;
  homeKind = "";
  askFill = n.text;
  goNewAsk();
}
// Words waiting to go into the ask box when Home is next drawn.
let askFill = "";
function noteAsked() {
  const id = askNote;
  askNote = 0;
  if (id) api("POST", "/api/moments/" + id, { act: "done" }).catch(() => {});
}

// A note whose moment has come.
let laterOpen = 0;
function noteCard(n) {
  const later = momentPicker("note-later-" + n.id, "e.g. tomorrow at 9am, or when the tests are done");
  const change = (body, said) => act(async () => {
    const r = await api("POST", "/api/moments/" + n.id, body());
    laterOpen = 0;
    return r;
  }, said);
  const why = n.up_task
    ? [n.up_why.split("#" + n.up_task)[0], h("a", { href: "#/tasks/" + n.up_task }, "#" + n.up_task), n.up_why.split("#" + n.up_task).slice(1).join("#" + n.up_task)]
    : n.up_why;
  return h("div", { class: "card attention note-card" },
    h("div", { class: "row spread" },
      h("h3", {}, !currentProject && n.project !== UNSORTED && projectTag(n.project), n.text),
      h("span", { class: "pill" }, "reminder")),
    h("div", { class: "muted small" }, "You asked to be reminded: ", why, "."),
    h("div", { class: "row", style: "margin-top:8px;gap:8px;flex-wrap:wrap" },
      h("button", { class: "small primary", title: "Put it in the ask box; it is ticked off when you start", onclick: () => askAboutNote(n) }, "Ask Forge about it"),
      h("button", { class: "small", onclick: change(() => ({ act: "done" }), "Done") }, "Done"),
      h("button", { class: "small", "aria-expanded": laterOpen === n.id ? "true" : "false", onclick: () => { laterOpen = laterOpen === n.id ? 0 : n.id; render(true); } }, "Later…"),
      n.when.on === "words" && h("button", { class: "small", title: "This wasn't the moment: keep waiting for \"" + n.when.text + "\"", onclick: change(() => ({ act: "wait" }), "Still waiting") }, "Not yet")),
    laterOpen === n.id && h("div", { style: "margin-top:8px" }, later.el,
      h("button", { class: "small primary", style: "margin-top:8px", onclick: change(() => ({ act: "later", when: later.value() || null }), (r) => "Reminds you " + momentWords(r)) }, "Remind me then")));
}

// The notes still waiting, one line each.
function waitingNotes(list, most) {
  const line = (n) => h("div", { class: "row spread small note-line" },
    h("span", {}, h("b", {}, n.text), " ", h("span", { class: "muted" }, momentWords(n))),
    h("button", { type: "button", class: "link small", "aria-label": "Drop the reminder: " + n.text, title: "Drop this reminder", onclick: act(() => api("POST", "/api/moments/" + n.id, { act: "done" }), "Dropped") }, "×"));
  return [list.slice(0, most).map(line),
    list.length > most && h("details", { "data-keep": "notes-more" }, h("summary", { class: "small muted" }, "And " + (list.length - most) + " more"), list.slice(most).map(line))];
}

// "Remind me when this finishes", on a task's or an epic's page.
function remindHere(kind, id, project) {
  const mine = notesWaiting(status).filter((n) => n.when.on === kind && n.when.id === id);
  const text = h("input", { type: "text", "data-keep": "remind-" + kind + "-" + id, placeholder: "What to remind you about, e.g. check the tests", "aria-label": "What to remind you about" });
  const save = act(async () => {
    if (!text.value.trim()) throw new Error("Say what to remind you about.");
    const r = await api("POST", "/api/moments", { text: text.value, project, [kind]: id });
    text.value = "";
    return r;
  }, "Kept: Home shows it when this finishes");
  text.addEventListener("keydown", (e) => { if (e.key === "Enter") save(e); });
  return h("details", { class: "remind-here", "data-keep": "remind-open-" + kind + "-" + id, open: mine.length > 0 || null },
    h("summary", { class: "small" }, "Remind me when this finishes", mine.length > 0 && h("span", { class: "muted" }, " · " + mine.length + " waiting")),
    mine.map((n) => h("div", { class: "row spread small note-line" }, h("b", {}, n.text),
      h("button", { type: "button", class: "link small", "aria-label": "Drop the reminder: " + n.text, title: "Drop this reminder", onclick: act(() => api("POST", "/api/moments/" + n.id, { act: "done" }), "Dropped") }, "×"))),
    h("div", { class: "row", style: "margin-top:6px;gap:8px" }, h("div", { class: "grow" }, text), h("button", { class: "small", onclick: save }, "Remind me")));
}

// ---------- Worth remembering? ----------

// Facts a model on this PC noticed in a finished task. Nothing is
// remembered until you press Keep.
let factEdit = "";
const FACT_KINDS = { preference: "how you like things", user: "about you", project: "about this project", reference: "where something is", fact: "a fact" };
function factSuggestion(f, more) {
  const editing = factEdit === f.id;
  const box = h("textarea", { rows: 2, "data-keep": "fact-" + f.id, "aria-label": "The fact in your words" });
  box.value = f.body;
  const keep = act(async () => {
    const words = editing ? box.value.trim() : "";
    if (editing && !words) throw new Error("Write the fact first.");
    if (words && words !== f.body) await api("POST", `/api/memory/${f.id}/reword`, { body: words });
    factEdit = "";
    return api("POST", `/api/memory/${f.id}/approve`);
  }, (f.replaces || []).length ? "Remembered; the old one is archived" : "Remembered");
  return h("div", { class: "fact-suggest" },
    (f.replaces || []).map((o) => h("div", { class: "old-text small" }, typeof o === "string" ? o : o.body)),
    editing ? box : h("div", {}, f.body),
    h("div", { class: "muted small" }, [FACT_KINDS[f.type] || f.type, f.project && "only for " + f.project].filter(Boolean).join(" · "), f.said && [" · from “", f.said, "”"], more),
    h("div", { class: "row", style: "margin-top:6px;gap:8px" },
      h("button", { class: "small primary", onclick: keep }, "Keep"),
      h("button", { class: "small", onclick: () => { factEdit = editing ? "" : f.id; render(true); } }, editing ? "Leave as it was" : "Change…"),
      h("button", { class: "small", title: "Forge won't suggest it again", onclick: act(() => api("POST", `/api/memory/${f.id}/archive`), "Not kept, and not suggested again") }, "No")));
}
function factsCard(facts) {
  return h("div", { class: "card facts-card" }, h("h3", { style: "margin-top:0" }, "Worth remembering?"), facts.map((f) => factSuggestion(f)));
}
