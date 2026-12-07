// ---------- Model line-up ----------
// Where each model stands (lineup.rs): In use, Specialist, On trial,
// Reserve, Retired. Click a model to move it, promote it for a kind of
// work, or add a note. Forge only suggests moves; every move is yours.

const LINEUP_GROUPS = [["in_use", "In use"], ["specialist", "Specialists"], ["on_trial", "On trial"], ["reserve", "Reserve"], ["retired", "Retired"]];
let lineupOpen = null;

function lineupMove(model, group, extra, done) {
  return act(() => api("POST", "/api/lineup/place", Object.assign({ model, group }, extra || {})), done || (model + " moved"));
}

// A promote picker: the kinds of work, then the button.
function promotePicker(model, skills, suggest, label) {
  const pick = select(skills.map((s) => [s, SKILL_TEXT[s] || s]), suggest || "general", { "aria-label": "Kind of work", style: "width:auto" });
  return h("span", { class: "row", style: "gap:6px" }, pick,
    h("button", { class: "small primary", onclick: (ev) => lineupMove(model, "in_use", { promoted_for: [pick.value] }, model + " promoted for " + (SKILL_TEXT[pick.value] || pick.value))(ev) }, label || "Promote"));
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
      to("in_use", "In use"), promotePicker(m.model, lu.skills, m.promoted_for[0], m.promoted_for.length ? "Promote for this too" : "Promote for"),
      to("specialist", "Specialist"), to("reserve", "Reserve"), to("retired", "Retire"),
      m.by_you && h("button", { class: "small", onclick: lineupMove(m.model, null, {}, m.model + ": back to where Forge would put it") }, "Let Forge decide")),
    m.promoted_for.length > 0 && h("p", { class: "small" }, "Picked first for: " + m.promoted_for.map((s) => SKILL_TEXT[s] || s).join(", ")),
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
  return h("div", { class: "card lineup" },
    h("h2", { style: "margin:0 0 6px" }, "Line-up"),
    h("p", { class: "muted small" }, "Where each model stands. Click one to move it, promote it for a kind of work or add a note. Forge suggests moves in the Inbox; nothing moves without you."),
    h("div", { class: "lineup-cols" }, LINEUP_GROUPS.filter(([g]) => by[g].length || g !== "retired").map(([g, label]) =>
      h("div", { class: "lineup-col" }, h("h4", {}, label + " (" + by[g].length + ")"), by[g].length ? by[g].map(chip) : h("div", { class: "muted small" }, "None")))),
    open && lineupDetail(open, lu, card),
    (lu.cards || []).length > 0 && h("div", { class: "small", style: "margin-top:8px" }, "Suggested: ", lu.cards.map((c) => h("span", { class: "pill", style: "margin-right:6px" }, c.title))));
}

// A suggested move, in the Inbox.
function lineupDecideCard(c, skills) {
  const snooze = keyed(h("button", {}, "Not now"), "d");
  snooze.onclick = act(() => api("POST", "/api/lineup/snooze", { key: c.key }), "Hidden for 30 days");
  const acts = c.kind === "promote"
    ? [promotePicker(c.model, skills, c.suggest, "Promote"), h("button", { onclick: lineupMove(c.model, "in_use", {}, c.model + " stays in use") }, "Leave it as it is")]
    : [keyed(h("button", { class: "primary", onclick: lineupMove(c.model, "reserve", {}, c.model + " moved to Reserve") }, "Move to Reserve"), "a"),
      h("button", { onclick: lineupMove(c.model, "retired", {}, c.model + " retired") }, "Retire"),
      h("button", { onclick: lineupMove(c.model, "in_use", { note: "Kept in use after a move-out card" }, c.model + " stays in use") }, "Keep in use")];
  return h("div", { class: "card" },
    h("h3", {}, c.title),
    h("p", {}, c.why),
    h("p", { class: "muted small" }, c.kind === "promote"
      ? "Promoting means Forge picks it first for that kind of work, while it fits and isn't avoided. You can undo it on the Models page."
      : "Reserve keeps it on the PC but Forge stops using it. Retire also marks it as ready to remove; Forge never deletes it unless you press Remove."),
    h("div", { class: "row", style: "gap:8px;flex-wrap:wrap" }, ...acts, snooze, h("a", { href: "#/models", class: "button" }, "See the line-up")));
}
