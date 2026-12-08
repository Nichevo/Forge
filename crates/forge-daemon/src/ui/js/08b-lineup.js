// ---------- Model line-up ----------
// Where each model stands (lineup.rs): In use, Specialist, On trial,
// Reserve, Retired. Click a model to move it, promote it for a kind of
// work, or add a note. Forge only suggests moves; every move is yours.

const LINEUP_GROUPS = [["in_use", "In use"], ["specialist", "Specialists"], ["on_trial", "On trial"], ["reserve", "Reserve"], ["retired", "Retired"]];
let lineupOpen = null;

function lineupMove(model, group, extra, done) {
  return act(() => api("POST", "/api/lineup/place", Object.assign({ model, group }, extra || {})), done || (model + " moved"));
}

// A promote picker: the kinds of work, then the button. `has` is what it
// is promoted for already, kept.
function promotePicker(model, skills, suggest, label, has) {
  const pick = select(skills.map((s) => [s, SKILL_TEXT[s] || s]), suggest || "general", { "aria-label": "Kind of work", style: "width:auto" });
  return h("span", { class: "row", style: "gap:6px" }, pick,
    h("button", { class: "small primary", onclick: (ev) => promoteFor(model, pick.value, has)(ev) }, label || "Promote"));
}

// A model's card: Forge's lines, with yours on top, and the evidence.
const CARD_LINES = [["good_for", "Good for"], ["not_for", "Not for"], ["special", "Special skill"], ["how_to_use", "How to use it"], ["limits", "Limits"]];
function modelCardView(c, kinds) {
  const boxes = {};
  const rows = CARD_LINES.map(([k, label]) => {
    boxes[k] = h("input", { type: "text", "data-keep": "card-" + k + "-" + c.model, value: c[k].yours ? c[k].text : "", placeholder: c[k].yours ? "" : c[k].text || "Forge has nothing yet" });
    return h("tr", {}, h("th", {}, label), h("td", {}, c[k].text || h("span", { class: "muted" }, "—"), c[k].yours && h("span", { class: "pill", style: "margin-left:6px" }, "yours")));
  });
  const kind = select(kinds.map((k) => [k, k]), c.kind, { style: "width:auto", "aria-label": "Specialist kind" });
  return h("div", { class: "model-card" },
    h("h3", { style: "margin:0 0 6px;font-size:1em" }, "Model card"),
    h("table", { class: "kv" }, ...rows, h("tr", {}, h("th", {}, "As a specialist"), h("td", {}, c.kind, c.kind_yours && h("span", { class: "pill", style: "margin-left:6px" }, "yours")))),
    c.evidence.length > 0 && h("details", { "data-deep-open": "1" }, h("summary", { class: "small" }, "Based on (" + c.evidence.length + ")"), h("ul", { class: "small" }, c.evidence.map((e) => h("li", {}, e)))),
    h("details", {}, h("summary", { class: "small" }, "Write your own lines"),
      h("p", { class: "muted small" }, "Your words win over Forge's. Leave a box empty to keep Forge's line."),
      ...CARD_LINES.map(([k, label]) => h("label", { class: "row small", style: "gap:6px" }, h("span", { style: "min-width:110px" }, label), boxes[k])),
      h("label", { class: "row small", style: "gap:6px" }, h("span", { style: "min-width:110px" }, "As a specialist"), kind),
      h("button", { class: "small", onclick: act(() => api("POST", "/api/lineup/card", { model: c.model, edits: Object.assign(Object.fromEntries(CARD_LINES.map(([k]) => [k, boxes[k].value])), { kind: kind.value === c.kind && !c.kind_yours ? "" : kind.value }) }), "Card saved") }, "Save card")));
}

function lineupDetail(m, lu, card) {
  const note = h("textarea", { rows: 2, placeholder: "Your note: why it's here, when to use it…", "data-keep": "lineup-note-" + m.model }, m.note || "");
  const to = (g, label, cls) => h("button", { class: "small " + (cls || ""), disabled: m.group === g && !(g === "in_use" && m.promoted_for.length) ? "" : null,
    onclick: lineupMove(m.model, g, { note: note.value }, m.model + " → " + label) }, label);
  return h("div", { class: "card lineup-detail" },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, m.model), h("span", { class: "pill" }, LINEUP_GROUPS.find((g) => g[0] === m.group)[1])),
    h("p", { class: "small muted" }, m.why),
    h("div", { class: "row", style: "gap:8px;flex-wrap:wrap" },
      to("in_use", "In use"), promotePicker(m.model, lu.skills, m.promoted_for[0], m.promoted_for.length ? "Promote for this too" : "Promote for", m.promoted_for),
      to("specialist", "Specialist"), to("reserve", "Reserve"), to("retired", "Retire"),
      m.by_you && h("button", { class: "small", onclick: lineupMove(m.model, null, {}, m.model + ": back to where Forge would put it") }, "Let Forge decide")),
    m.promoted_for.length > 0 && h("p", { class: "small row", style: "gap:6px;flex-wrap:wrap" }, "Picked first for:", ...m.promoted_for.map((s) =>
      h("span", { class: "pill chip" }, SKILL_TEXT[s] || s, h("button", { class: "small", "aria-label": "Undo the promotion for " + (SKILL_TEXT[s] || s), title: "Undo", onclick: unpromote(m.model, s) }, "×")))),
    card && modelCardView(card.card, card.kinds),
    note,
    h("div", { class: "row", style: "gap:8px" },
      h("button", { class: "small", onclick: (ev) => lineupMove(m.model, m.group, { promoted_for: m.promoted_for, note: note.value }, "Note saved")(ev) }, "Save note"),
      m.group === "retired" && h("span", { class: "muted small" }, "Remove it from the PC under Installed models when you're sure; Forge never deletes it on its own.")));
}

async function lineupSection() {
  const lu = await api("GET", "/api/lineup");
  const by = Object.fromEntries(LINEUP_GROUPS.map(([g]) => [g, []]));
  for (const m of lu.models) by[m.group].push(m);
  const chip = (m) => h("button", { class: "lineup-chip" + (lineupOpen === m.model ? " sel" : ""), onclick: () => { lineupOpen = lineupOpen === m.model ? null : m.model; render(); } },
    h("b", {}, m.model),
    votes[m.model] && h("span", { class: "small", title: "Your votes on Two minds answers: better / worse / same" }, "Votes " + votes[m.model].wins + "/" + votes[m.model].losses + "/" + votes[m.model].ties),
    h("span", { class: "muted small" }, m.promoted_for.length ? "Promoted: " + m.promoted_for.map((s) => SKILL_TEXT[s] || s).join(", ") : m.note || (m.by_you ? "" : m.group === "in_use" ? "" : m.why)));
  const open = lu.models.find((m) => m.model === lineupOpen);
  const card = open ? await api("GET", "/api/lineup/card?model=" + encodeURIComponent(open.model)).catch(() => null) : null;
  const votes = lu.votes || {};
  return [h("div", { class: "card lineup" },
    h("h2", { style: "margin:0 0 6px" }, "Line-up"),
    h("p", { class: "muted small" }, "Where each model stands. Click one to move it, promote it for a kind of work or add a note. Forge suggests moves in the Inbox; nothing moves without you."),
    h("div", { class: "lineup-cols" }, LINEUP_GROUPS.filter(([g]) => by[g].length || g !== "retired").map(([g, label]) =>
      h("div", { class: "lineup-col" }, h("h4", {}, label + " (" + by[g].length + ")"), by[g].length ? by[g].map(chip) : h("div", { class: "muted small" }, "None")))),
    open && lineupDetail(open, lu, card),
    (lu.cards || []).length > 0 && h("div", { class: "small", style: "margin-top:8px" }, "Suggested: ", lu.cards.map((c) => h("span", { class: "pill", style: "margin-right:6px" }, c.title)))),
  promotionsSection(lu)];
}

// A suggested move, in the Inbox: the bench said Yes, or a promoted model
// fell behind at its check-up, or a model looks unused.
function lineupDecideCard(c, skills) {
  const snooze = keyed(h("button", {}, "Not now"), "d");
  snooze.onclick = snoozeCard(c.key, "Hidden for 30 days");
  let acts, note;
  if (c.kind === "promote") {
    acts = [keyed(h("button", { class: "primary", onclick: promoteFor(c.model, c.suggest) }, "Promote for " + skillText(c.suggest)), "a"),
      h("span", { class: "muted small" }, "or for "), promotePicker(c.model, skills, c.suggest, "Promote")];
    note = "Promoting means Forge picks it first for that kind of work, while it fits and isn't avoided. Only one model is promoted for each kind of work. You can undo it on the Models page.";
  } else if (c.suggest === "unpromote") {
    acts = [keyed(h("button", { class: "primary", onclick: unpromote(c.model) }, "Undo promotion"), "a"),
      h("button", { onclick: snoozeCard(c.key, "Kept promoted; asked again in 30 days") }, "Keep it promoted")];
    note = "Undoing keeps it in use; Forge just stops picking it first.";
  } else {
    acts = [keyed(h("button", { class: "primary", onclick: lineupMove(c.model, "reserve", {}, c.model + " moved to Reserve") }, "Move to Reserve"), "a"),
      h("button", { onclick: lineupMove(c.model, "retired", {}, c.model + " retired") }, "Retire"),
      h("button", { onclick: lineupMove(c.model, "in_use", { note: "Kept in use after a move-out card" }, c.model + " stays in use") }, "Keep in use")];
    note = "Reserve keeps it on the PC but Forge stops using it. Retire also marks it as ready to remove; Forge never deletes it unless you press Remove.";
  }
  return h("div", { class: "card" },
    h("h3", {}, c.title),
    h("p", {}, c.why),
    h("p", { class: "muted small" }, note),
    h("div", { class: "row", style: "gap:8px;flex-wrap:wrap" }, ...acts, snooze, h("a", { href: "#/models", class: "button" }, "See the bench")));
}

// ---------- The bench's answers ----------
// One plain answer per model the bench tried (verdict.rs): Yes, No, Not
// sure, Keep promoted or Undo?, the same as the Inbox and the scout use.

const ANSWER_PILL = { yes: ["Yes", "done"], no: ["No", "failed"], not_sure: ["Not sure", "waiting"], keep_promoted: ["Keep promoted", "running"], undo: ["Undo?", "failed"] };
function answerPill(a) {
  const [text, cls] = ANSWER_PILL[a] || [a, ""];
  return h("span", { class: "pill answer " + cls }, text);
}
function skillText(s) { return SKILL_TEXT[s] || s; }

// Promote `model` for `skill`, keeping what it is promoted for already.
function promoteFor(model, skill, has) {
  return act(() => api("POST", "/api/lineup/place", { model, group: "in_use", promoted_for: [...new Set([...(has || []), skill])] }),
    (r) => model + " promoted for " + skillText(skill) + ((r.replaced || []).length ? ": it replaces " + r.replaced.map((x) => x.model).join(", ") : ""));
}
function unpromote(model, skill) {
  return act(() => api("POST", "/api/lineup/unpromote", { model, skill: skill || "" }), model + " is no longer promoted" + (skill ? " for " + skillText(skill) : "") + "; it stays in use");
}
function snoozeCard(key, done) {
  return act(() => api("POST", "/api/lineup/snooze", { key }), done);
}

// What you can do about one answer.
function verdictActions(v, b) {
  const btn = (text, onclick, cls) => h("button", { class: "small " + (cls || ""), onclick }, text);
  const runNow = (label) => btn(label, act(() => api("POST", "/api/bench/run", { model: v.model }), "Bench round on " + v.model + " started"));
  const scout = (keep) => act(() => api("POST", "/api/scout/decide", { model: v.model, keep }), keep ? v.model + " kept" : v.model + " removed from the PC");
  switch (v.answer) {
    case "yes": return [
      btn("Promote for " + skillText(v.skill), promoteFor(v.model, v.skill, v.promoted_for), "primary"),
      v.trial_undecided ? btn("Keep, don't promote", scout(true)) : btn("Leave it as it is", snoozeCard("promote:" + v.model, "Left as it is; asked again in 30 days")),
      v.replaces && h("div", { class: "small warn-text" }, "Replaces " + v.replaces + " for " + skillText(v.skill))];
    case "no": return v.trial_undecided
      ? [btn("Remove from PC", scout(false), "danger"), btn("Keep anyway", scout(true))]
      : [btn("Move to Reserve", lineupMove(v.model, "reserve", {}, v.model + " moved to Reserve"))];
    case "not_sure":
      if (b.mode === "off") return [h("span", { class: "muted small" }, "The bench is off")];
      if (v.older_bench) return [runNow("Re-run on this bench")];
      if (v.another_round && b.mode === "on") return [h("span", { class: "muted small" }, "Another round runs by itself tonight"), runNow("Run it now")];
      return [runNow("Run another round")];
    case "keep_promoted": return [btn("Undo promotion", unpromote(v.model))];
    case "undo": return [btn("Undo promotion", unpromote(v.model), "primary"), btn("Keep it promoted", snoozeCard("out:" + v.model, "Kept promoted; asked again in 30 days"))];
  }
  return [];
}

function verdictSection(b) {
  const vs = b.verdicts || [];
  const usual = vs.find((v) => v.usual);
  const rounds = (v) => v.rounds.length ? v.rounds.map((r) => r[0] + "/" + r[1]).join(", ") : v.older_bench ? "older bench only" : "none yet";
  return h("div", { class: "card verdicts" },
    h("h2", { style: "margin:0 0 6px" }, "Should you use it?"),
    h("p", { class: "muted small" }, usual
      ? "Each model the bench tried, against your usual line-up's latest round on this bench (" + usual.usual[0] + " of " + usual.usual[1] + " passed, bench version " + b.version + "). Rounds on an older bench version aren't compared."
      : "Each model the bench tried, against your usual line-up. There is no round of your usual line-up on this bench version yet, so every answer is Not sure until the next nightly round."),
    vs.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Model"), h("th", {}, "Its rounds"), h("th", {}, "Answer"), h("th", {}, "Why"), h("th", {}, "")),
      vs.map((v) => h("tr", {},
        h("td", {}, h("b", {}, v.model), h("div", { class: "muted small" },
          v.trial_undecided ? "scout trial, waiting for you" : v.promoted_for.length ? "promoted for " + v.promoted_for.map(skillText).join(", ") : (LINEUP_GROUPS.find((g) => g[0] === v.group) || [0, v.group])[1].toLowerCase())),
        h("td", { class: "num" }, rounds(v), v.rounds.length > 0 && h("div", { class: "muted small" }, v.repeats + (v.repeats === 1 ? " run" : " runs") + " of each task"),
          v.last_round && h("div", { class: "muted small" }, ago(v.last_round))),
        h("td", {}, answerPill(v.answer)),
        h("td", { class: "small" }, v.why),
        h("td", {}, h("div", { class: "row", style: "gap:6px;flex-wrap:wrap" }, ...verdictActions(v, b)))))))
      : empty("No model has a bench round of its own yet. Type a model next to Run bench now, or let the scout try one."));
}

// Which model is picked first for each kind of work.
function promotionsSection(lu) {
  const p = lu.promotions || {};
  return h("div", { class: "card promotions" },
    h("h2", { style: "margin:0 0 6px" }, "Picked first for each kind of work"),
    h("p", { class: "muted small" }, "One promoted model per kind of work: promoting another replaces it. Forge picks it first for that work while it fits the PC and isn't avoided. Each week the bench gives it a check-up round while the bench is On."),
    h("div", { class: "promo-grid" }, lu.skills.map((s) => {
      const x = p[s];
      if (!x) return h("div", { class: "promo" }, h("b", {}, skillText(s)), h("div", { class: "muted small" }, "None: Forge picks the best fit"));
      return h("div", { class: "promo on" },
        h("div", { class: "row spread" }, h("b", {}, skillText(s)), x.answer && answerPill(x.answer)),
        h("div", {}, x.model),
        h("div", { class: "muted small" }, "Promoted " + ago(x.since) + (x.last_round ? " · last bench round " + ago(x.last_round) : " · no bench round of its own yet")),
        x.why && h("div", { class: "small" }, x.why),
        h("div", {}, h("button", { class: "small", onclick: unpromote(x.model, s) }, "Undo")));
    })));
}
