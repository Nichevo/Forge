// ---------- Research pair: how fast they agreed ----------
// The chart on a pair's task page, and the comparison on Models
// (pair_stats.rs): how far apart the drafter's and the reviewer's % were,
// round by round, and how soon both reached Agree at.

const PAIR_AGREE_AT = [60, 65, 70, 75, 80, 85, 90, 95, 100];
const PAIR_SERIES = ["#257de0", "#f47230", "#00b894", "#f2a600", "#ee7fac", "#008a17"];
const PAIR_SEQ = ["#cce3fd", "#9dc8f7", "#6aabf1", "#338ced", "#2370cd", "#1757ac", "#0e3d7e"];

// A turn in words, as the debate shows it.
function pairTurnLabel(who, round) {
  if (who === "A") return round <= 1 ? "Draft" : "Revision " + (round - 1);
  return "Review " + round;
}

// The chart's points: each turn in order, with its % (null while it is
// being written or when it gave none).
function pairPoints(turns) {
  return turns.map((x, i) => ({
    i, who: x.who, round: x.round, label: pairTurnLabel(x.who, x.round), task_id: x.task_id,
    percent: x.status === "done" && x.percent !== null && x.percent !== undefined ? x.percent : null,
    going: x.status !== "done" && x.status !== "failed" && x.status !== "cancelled",
  }));
}

// The four numbers above the chart.
function pairTiles(a, finished) {
  const tile = (big, small) => h("div", { class: "pa-tile" }, h("b", {}, big), h("span", { class: "small muted" }, small));
  const rounds = a.rounds_to_agree;
  return h("div", { class: "pa-tiles" },
    a.agreed ? tile(a.turns_to_agree + " turns", "to agree (" + rounds + (rounds === 1 ? " round" : " rounds") + " of draft and review)")
      : tile(finished ? "Not agreed" : "Not yet", finished ? "stopped before both reached " + a.threshold + "%" : "both must reach " + a.threshold + "%"),
    tile(a.gaps.length ? a.gaps[0] + " points" : "–", "apart after the first review"),
    tile(a.closed_per_round === null || a.closed_per_round === undefined ? "–" : (a.closed_per_round >= 0 ? "−" : "+") + Math.abs(a.closed_per_round).toFixed(a.closed_per_round % 1 ? 1 : 0) + " a round",
      a.closed_per_round === null || a.closed_per_round === undefined ? "how fast the gap closed (needs two reviews)" : a.closed_per_round >= 0 ? "how fast the gap closed" : "the gap grew"),
    tile(Math.round(a.minutes) + " min", "of model time, finish not counted"));
}

function pairLegendItem(cls, text, dashed) {
  return h("span", { class: "pa-key" }, svgEl("svg", { width: 22, height: 10, "aria-hidden": "true" },
    svgEl("line", { x1: 0, x2: 22, y1: 5, y2: 5, class: cls, "stroke-dasharray": dashed ? "5 4" : null }),
    dashed ? null : svgEl("circle", { cx: 11, cy: 5, r: 4, class: cls + " dot" })), text);
}

// Open the debate and bring one turn into view.
function showTurn(taskId) {
  const d = document.querySelector("details.pair-debate");
  if (!d) return;
  d.open = true;
  const el = d.querySelector('[data-turn="' + taskId + '"]');
  if (!el) return;
  const sub = el.closest("details.pair-sub");
  if (sub) sub.open = true;
  el.scrollIntoView({ behavior: "smooth", block: "start" });
}

// A sub-question in words, for the chart and the table.
function pairSubState(x) {
  if (!x.finished) return "being settled now";
  if (!x.answer) return "could not be settled";
  return x.agreed ? "settled, both agreed" : "not fully agreed, used as provisional";
}

// Where each sub-question's side debate sits on the chart: just after the
// turn that raised it.
function pairSubMarks(p, pts) {
  return (p.subs || []).filter((x) => x.n > 0).map((x) => {
    const i = pts.findIndex((y) => y.task_id === x.raised_turn);
    return i < 0 ? null : { x, at: i + 0.5 };
  }).filter(Boolean);
}

function pairChart(p) {
  const a = p.agreement, pts = pairPoints(p.turns);
  const W = 760, H = 250, L = 44, R = 50, T = 18, B = 46;
  const n = Math.max(pts.length, 2);
  const lo = Math.max(0, Math.min(40, ...pts.filter((x) => x.percent !== null).map((x) => Math.floor(x.percent / 20) * 20)));
  const X = (i) => L + i * (W - L - R) / (n - 1), Y = (v) => T + (100 - v) * (H - T - B) / (100 - lo);
  const svg = svgEl("svg", { viewBox: `0 0 ${W} ${H}`, class: "pa-chart", role: "img",
    "aria-label": "Drafter and reviewer % complete, turn by turn. " + pts.filter((x) => x.percent !== null).map((x) => x.label + " " + x.percent + "%").join(", ") });
  for (let v = lo; v <= 100; v += 20) {
    svg.append(svgEl("line", { x1: L, x2: W - R, y1: Y(v), y2: Y(v), class: "pa-grid" }),
      svgEl("text", { x: L - 8, y: Y(v) + 4, "text-anchor": "end", class: "pa-axis" }, v + "%"));
  }
  svg.append(svgEl("line", { x1: L, x2: W - R, y1: Y(a.threshold), y2: Y(a.threshold), class: "pa-th", "stroke-dasharray": "5 4" }),
    svgEl("text", { x: X(Math.min(0.55, n - 1)), y: Y(a.threshold) - 6, "text-anchor": "middle", class: "pa-th-text" }, "Agree at " + a.threshold + "%"));
  // The gap at each review, from the draft it reviewed.
  for (const b of pts.filter((x) => x.who === "B" && x.percent !== null)) {
    const d = pts.find((x) => x.who === "A" && x.round === b.round && x.percent !== null);
    if (!d) continue;
    const gap = Math.abs(d.percent - b.percent);
    svg.append(svgEl("line", { x1: X(b.i), x2: X(b.i), y1: Y(d.percent), y2: Y(b.percent), class: "pa-gap", "stroke-dasharray": "2 3" }));
    if (gap > 3) svg.append(svgEl("text", { x: X(b.i) + 8, y: (Y(d.percent) + Y(b.percent)) / 2 + 4, class: "pa-axis" }, gap + " apart"));
  }
  for (const [who, cls, name] of [["A", "pa-a", "Drafter"], ["B", "pa-b", "Reviewer"]]) {
    const mine = pts.filter((x) => x.who === who && x.percent !== null);
    if (mine.length > 1) svg.append(svgEl("path", { class: cls + " line", d: mine.map((x, k) => (k ? "L" : "M") + X(x.i).toFixed(1) + "," + Y(x.percent).toFixed(1)).join(" ") }));
    for (const x of mine) {
      const dot = svgEl("circle", { cx: X(x.i), cy: Y(x.percent), r: 5, class: cls + " dot pa-click", tabindex: 0 },
        svgEl("title", {}, name + " · " + x.label + ": " + x.percent + "% complete. Click to read it."));
      dot.addEventListener("click", () => showTurn(x.task_id));
      dot.addEventListener("keydown", (e) => { if (e.key === "Enter") showTurn(x.task_id); });
      svg.append(dot, svgEl("text", { x: X(x.i), y: Y(x.percent) - 10, "text-anchor": "middle", class: "pa-value" }, x.percent + "%"));
    }
  }
  pts.forEach((x) => {
    svg.append(svgEl("text", { x: X(x.i), y: H - B + 18, "text-anchor": "middle", class: "pa-axis" }, x.label + (x.going ? " (now)" : "")));
    if (x.going) svg.append(svgEl("circle", { cx: X(x.i), cy: Y(lo) - 8, r: 5, class: (x.who === "A" ? "pa-a" : "pa-b") + " hollow" }, svgEl("title", {}, x.label + " is being written")));
  });
  if (a.agreed) svg.append(svgEl("text", { x: X(a.turns_to_agree - 1), y: H - B + 34, "text-anchor": "middle", class: "pa-agreed" }, "Agreed"));
  // Sub-questions settled first: a band after the turn that raised each,
  // with the side debate's last % in its tooltip. They are not rounds.
  for (const { x, at } of pairSubMarks(p, pts)) {
    const cx = Math.min(X(at), W - R + 20), last = x.turns.filter((t) => t.percent !== null && t.percent !== undefined);
    const tip = "Sub-question " + x.n + ": " + x.question + " · " + pairSubState(x) + " · " + x.turns.length + (x.turns.length === 1 ? " turn" : " turns") +
      (last.length ? ", last " + last.map((t) => (t.who === "A" ? "drafter " : "reviewer ") + t.percent + "%").slice(-2).join(", ") : "") + ". Click to read it.";
    const g = svgEl("g", { class: "pa-click pa-sub" + (x.finished ? "" : " going"), tabindex: 0 },
      svgEl("title", {}, tip),
      svgEl("line", { x1: cx, x2: cx, y1: T, y2: H - B, class: "pa-sub-line", "stroke-dasharray": "1 4" }),
      svgEl("rect", { x: cx - 13, y: T - 2, width: 26, height: 16, rx: 4, class: "pa-sub-tag" }),
      svgEl("text", { x: cx, y: T + 10, "text-anchor": "middle", class: "pa-sub-text" }, "S" + x.n));
    const open = () => { if (x.turns.length) showTurn(x.turns[0].task_id); };
    g.addEventListener("click", open);
    g.addEventListener("keydown", (e) => { if (e.key === "Enter") open(); });
    svg.append(g);
  }
  return svg;
}

function pairTable(p) {
  const pts = pairPoints(p.turns);
  return h("details", { class: "small", style: "margin-top:6px" }, h("summary", {}, "Show as a table"),
    h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Turn"), h("th", {}, "Who"), h("th", {}, "Model"), h("th", { class: "num" }, "% complete"), h("th", { class: "num" }, "Gap"), h("th", { class: "num" }, "Minutes"), h("th", {}, "Went by")),
      p.turns.map((x, i) => {
        const d = x.who === "B" && pts.find((y) => y.who === "A" && y.round === x.round && y.percent !== null);
        return h("tr", {},
          h("td", {}, h("a", { href: "#/tasks/" + x.task_id }, pts[i].label)),
          h("td", {}, x.who === "A" ? "Drafter" : "Reviewer"),
          h("td", { class: "muted" }, x.model || ""),
          h("td", { class: "num" }, pts[i].percent === null ? "–" : pts[i].percent + "%"),
          h("td", { class: "num" }, d && pts[i].percent !== null ? Math.abs(d.percent - pts[i].percent) : ""),
          h("td", { class: "num" }, x.minutes),
          h("td", { class: "muted" }, x.used ? "Agree at " + x.used.threshold + "%, at most " + x.used.max_rounds + " · " + PAIR_CREATIVITY[x.used.creativity - 1] + " / " + PAIR_TOUGHNESS[x.used.toughness - 1] : ""));
      }))),
    (p.subs || []).length > 0 && h("div", { class: "table-wrap", style: "margin-top:8px" }, h("table", {},
      h("tr", {}, h("th", {}, "Sub-question"), h("th", {}, "Raised in"), h("th", {}, "How it went"), h("th", { class: "num" }, "Turns"), h("th", { class: "num" }, "Last %")),
      p.subs.map((x) => {
        const last = x.turns.filter((t) => t.percent !== null && t.percent !== undefined).slice(-2).map((t) => t.percent + "%").join(" / ");
        return h("tr", { class: x.n ? null : "muted" },
          h("td", {}, (x.n ? "S" + x.n + ": " : "") + x.question),
          h("td", {}, x.raised_by),
          h("td", {}, x.n ? pairSubState(x) : "Not split off: " + x.skipped),
          h("td", { class: "num" }, x.turns.length || "–"),
          h("td", { class: "num" }, last || "–"));
      }))));
}

// The part of the Research pair card under the meters.
function pairAgreement(t, p) {
  const a = p.agreement;
  if (!a || !p.turns.some((x) => x.percent !== null && x.percent !== undefined)) return null;
  const finished = !!(p.pair && p.pair.finished);
  const drafter = p.pair ? p.pair.drafter : "", reviewer = p.pair ? p.pair.reviewer : "";
  return h("div", { class: "pa-box" },
    h("h3", {}, "How fast they agreed"),
    pairTiles(a, finished),
    h("div", { class: "pa-legend small" },
      pairLegendItem("pa-a", "Drafter says" + (drafter ? " (" + drafter + ")" : "")),
      pairLegendItem("pa-b", "Reviewer says" + (reviewer ? " (" + reviewer + ")" : "")),
      pairLegendItem("pa-th", "Agree at", true),
      pairSubMarks(p, pairPoints(p.turns)).length > 0 && h("span", { class: "pa-key" }, h("span", { class: "pa-sub-key" }, "S1"), "Sub-question settled first (not a round)")),
    pairChart(p),
    h("div", { class: "row spread small", style: "flex-wrap:wrap;gap:8px" },
      h("span", { class: "muted" }, "Each dot is one turn: hover for it, click to read it in the debate below."),
      h("a", { href: "#/models" }, "Compare pairs on Models")),
    pairTable(p));
}

// Agree at, Most rounds, Drafter and Reviewer for this task, and Go more
// rounds once it has finished.
function pairControls(t, p) {
  const s = p.effective || p.settings;
  const words = (list) => list.map((w, i) => [String(i + 1), w]);
  const atList = PAIR_AGREE_AT.includes(s.threshold) ? PAIR_AGREE_AT : [...PAIR_AGREE_AT, s.threshold].sort((x, y) => x - y);
  const at = select(atList.map((v) => [String(v), v + "%"]), String(s.threshold), { class: "small", "aria-label": "Agree at", title: "The % complete both must give before the final answer is written" });
  const most = p.most_rounds || 20;
  const rounds = select(Array.from({ length: most }, (_, i) => [String(i + 1), String(i + 1)]), String(s.max_rounds), { class: "small", "aria-label": "Most rounds", title: "The most reviews before the final answer is written from what there is" });
  const creative = select(words(p.creativity_words || PAIR_CREATIVITY), String(p.creativity || 3), { class: "small", "aria-label": "Drafter", title: PAIR_STYLE_HELP.creativity });
  const tough = select(words(p.toughness_words || PAIR_TOUGHNESS), String(p.toughness || 3), { class: "small", "aria-label": "Reviewer", title: PAIR_STYLE_HELP.toughness });
  const subs = h("input", { type: "checkbox", checked: s.subquestions !== false || null, "aria-label": "Sub-questions", title: PAIR_SUB_HELP });
  const save = () => api("POST", `/api/tasks/${t.id}/pair-style`, { creativity: Number(creative.value), toughness: Number(tough.value), threshold: Number(at.value), max_rounds: Number(rounds.value), subquestions: subs.checked });
  subs.addEventListener("change", act(save, () => subs.checked ? "Sub-questions allowed for this pair" : "No sub-questions for this pair"));
  at.addEventListener("change", act(save, () => "Saved: from the next review, both must reach " + at.value + "%"));
  rounds.addEventListener("change", act(save, "Saved for this task"));
  creative.addEventListener("change", act(save, "The drafter's next turns follow it"));
  tough.addEventListener("change", act(save, "The reviewer's next turns follow it"));
  // Which models draft and review: before it starts, the ones it starts
  // with; after, the ones its next turns use.
  const picks = p.picks || {};
  const cur = { drafter: (p.pair && p.pair.drafter) || picks.drafter || "", reviewer: (p.pair && p.pair.reviewer) || picks.reviewer || "" };
  if (!modelsCache) modelOptions().catch(() => {});
  const names = [...new Set([...(modelsCache || []).map((m) => m.name), cur.drafter, cur.reviewer].filter(Boolean))].sort();
  const modelPick = (who, label) => select([...(p.pair ? [] : [["", "Forge picks"]]), ...names.map((n) => [n, n])], cur[who], { class: "small", "aria-label": label + " model", title: label === "Drafter" ? "The model that researches and writes each draft" : "The model that reviews each draft and gives it a % complete" });
  const dModel = modelPick("drafter", "Drafter"), rModel = modelPick("reviewer", "Reviewer");
  const saveModels = () => api("POST", `/api/tasks/${t.id}/pair-models`, { drafter: dModel.value || null, reviewer: rModel.value || null });
  dModel.addEventListener("change", act(saveModels, p.pair ? "The next drafts use it" : "The pair starts with it"));
  rModel.addEventListener("change", act(saveModels, p.pair ? "The next reviews use it" : "The pair starts with it"));
  const finished = p.pair && p.pair.finished;
  const reviews = p.turns.filter((x) => x.who === "B" && !x.redone).length;
  const extra = select([1, 2, 3, 4, 5].map((v) => [String(v), "+" + v]), "2", { class: "small", "aria-label": "How many more rounds" });
  const canMore = finished && t.status !== "running" && reviews < most;
  return h("div", {},
    h("div", { class: "pa-controls" },
      h("label", {}, "Agree at ", at), h("label", {}, "Most rounds ", rounds),
      h("span", { class: "pa-sep" }),
      h("label", {}, "Drafter ", creative), h("label", {}, "Reviewer ", tough),
      h("span", { class: "pa-sep" }),
      h("label", { title: PAIR_SUB_HELP }, subs, "Sub-questions first"),
      h("span", { class: "pa-sep" }),
      h("label", {}, "Drafter model ", dModel), h("label", {}, "Reviewer model ", rModel),
      canMore && h("span", { class: "row", style: "gap:6px;margin-left:auto" }, extra,
        h("button", { class: "small", onclick: act(async () => { await save(); await saveModels(); return api("POST", `/api/tasks/${t.id}/pair-more`, { extra: Number(extra.value) }); },
          (r) => "Going on, up to " + r.max_rounds + " reviews, then a new final answer") }, "Go more rounds"))),
    h("div", { class: "small muted" }, "For this task only, from its next turn. Defaults for new pairs are in ", h("a", { href: "#/settings" }, "Settings › Research pair"), "." +
      (canMore ? " Go more rounds carries it on with these settings and models (raise Agree at first for a stricter bar, or swap in a different model), then writes the final answer again." : "")));
}

// A tiny line of the reviewer's % for the folded debate's summary.
function pairSpark(values, threshold, w = 90, hgt = 22) {
  if (values.length < 2) return null;
  const lo = 40, Y = (v) => 3 + (100 - Math.max(lo, v)) * (hgt - 6) / (100 - lo);
  const X = (i) => 4 + i * (w - 8) / (values.length - 1);
  return svgEl("svg", { viewBox: `0 0 ${w} ${hgt}`, width: w, height: hgt, class: "pa-spark", "aria-hidden": "true" },
    threshold ? svgEl("line", { x1: 0, x2: w, y1: Y(threshold), y2: Y(threshold), class: "pa-th", "stroke-dasharray": "3 3" }) : null,
    svgEl("path", { class: "pa-b line", d: values.map((v, i) => (i ? "L" : "M") + X(i).toFixed(1) + "," + Y(v).toFixed(1)).join(" ") }),
    svgEl("circle", { cx: X(values.length - 1), cy: Y(values[values.length - 1]), r: 3, class: "pa-b dot" }));
}

// ---------- Models › Research pairs ----------

const pairFilter = { kind: "", days: "90", threshold: "", creativity: "", toughness: "" };

function pairsGapChart(rows) {
  const W = 520, H = 250, L = 40, R = 34, T = 14, B = 40;
  const len = Math.max(2, ...rows.map((r) => r.gap_curve.length));
  const top = Math.max(10, Math.ceil(Math.max(...rows.flatMap((r) => r.gap_curve)) / 10) * 10);
  const X = (i) => L + i * (W - L - R) / (len - 1), Y = (g) => T + (top - g) * (H - T - B) / top;
  const svg = svgEl("svg", { viewBox: `0 0 ${W} ${H}`, class: "pa-chart", role: "img", "aria-label": "Points apart, round by round, for each model pair" });
  for (let g = 0; g <= top; g += top / 4) svg.append(svgEl("line", { x1: L, x2: W - R, y1: Y(g), y2: Y(g), class: "pa-grid" }), svgEl("text", { x: L - 8, y: Y(g) + 4, "text-anchor": "end", class: "pa-axis" }, Math.round(g)));
  for (let i = 0; i < len; i++) svg.append(svgEl("text", { x: X(i), y: H - B + 18, "text-anchor": "middle", class: "pa-axis" }, "Round " + (i + 1)));
  rows.forEach((r, k) => {
    const c = PAIR_SERIES[k];
    if (r.gap_curve.length > 1) svg.append(svgEl("path", { d: r.gap_curve.map((g, i) => (i ? "L" : "M") + X(i).toFixed(1) + "," + Y(g).toFixed(1)).join(" "), fill: "none", stroke: c, "stroke-width": 2 }));
    r.gap_curve.forEach((g, i) => svg.append(svgEl("circle", { cx: X(i), cy: Y(g), r: 4.5, fill: c, class: "pa-ring" },
      svgEl("title", {}, r.drafter + " → " + r.reviewer + ", round " + (i + 1) + ": " + g + " points apart"))));
  });
  return svg;
}

function pairsGrid(sum, cw, tw) {
  const cell = (c, t) => sum.grid.find((x) => x.creativity === c && x.toughness === t);
  const rounds = sum.grid.map((x) => x.rounds_to_agree).filter((x) => x !== null);
  const lo = Math.min(...rounds), hi = Math.max(...rounds);
  const shade = (v) => PAIR_SEQ[hi > lo ? Math.round((v - lo) / (hi - lo) * (PAIR_SEQ.length - 1)) : 2];
  return h("div", {},
    h("div", { class: "pa-grid5" }, h("div", {}), tw.map((w) => h("div", { class: "muted small pa-gh" }, w)),
      cw.map((cn, ci) => [h("div", { class: "muted small pa-gr" }, cn), tw.map((tn, ti) => {
        const x = cell(ci + 1, ti + 1);
        if (!x) return h("div", { class: "pa-cell none", title: "Drafter " + cn + ", reviewer " + tn + ": no runs yet" }, "–");
        if (x.rounds_to_agree === null) return h("div", { class: "pa-cell never", title: "Drafter " + cn + ", reviewer " + tn + ": none of " + x.runs + " agreed" }, h("b", {}, "none agreed"), h("span", {}, x.runs + (x.runs === 1 ? " run" : " runs")));
        const bg = shade(x.rounds_to_agree), dark = PAIR_SEQ.indexOf(bg) >= 3;
        return h("div", { class: "pa-cell", style: `background:${bg};color:${dark ? "#fff" : "#16181d"}`,
          title: "Drafter " + cn + ", reviewer " + tn + ": " + x.rounds_to_agree + " rounds to agree; " + x.agreed + " of " + x.runs + " agreed" },
        h("b", {}, x.rounds_to_agree), h("span", {}, x.agreed + "/" + x.runs + " agreed"));
      })])),
    h("div", { class: "row small muted", style: "gap:8px;margin-top:8px" }, "Fewer rounds",
      h("span", { class: "row", style: "gap:0" }, PAIR_SEQ.map((c) => h("span", { style: `width:22px;height:10px;background:${c}` }))), "More rounds · – no runs yet"));
}

function pairsScatter(rows, twinBelow) {
  const pts = rows.filter((r) => r.distance !== null && r.rounds_to_agree !== null);
  if (!pts.length) return h("p", { class: "muted small" }, "Shows once a pair that agreed has been measured on the variety map above.");
  const W = 640, H = 300, L = 48, R = 28, T = 16, B = 46;
  const top = Math.max(4, Math.ceil(Math.max(...pts.map((p) => p.rounds_to_agree))));
  const X = (d) => L + d * (W - L - R) / 100, Y = (r) => T + (top + 0.5 - r) * (H - T - B) / top;
  const svg = svgEl("svg", { viewBox: `0 0 ${W} ${H}`, class: "pa-chart", role: "img", "aria-label": "How differently two models think against rounds to agree" });
  svg.append(svgEl("rect", { x: L, y: T, width: X(twinBelow) - L, height: H - T - B, class: "pa-twins" }),
    svgEl("text", { x: L + 6, y: T + 14, class: "pa-twins-text" }, "Near twins"));
  for (let r = 1; r <= top; r++) svg.append(svgEl("line", { x1: L, x2: W - R, y1: Y(r), y2: Y(r), class: "pa-grid" }), svgEl("text", { x: L - 8, y: Y(r) + 4, "text-anchor": "end", class: "pa-axis" }, r));
  for (const d of [0, 25, 50, 75, 100]) svg.append(svgEl("text", { x: X(d), y: H - B + 18, "text-anchor": "middle", class: "pa-axis" }, d));
  svg.append(svgEl("text", { x: L + (W - L - R) / 2, y: H - 6, "text-anchor": "middle", class: "pa-axis" }, "How differently they think (from the variety map) →"),
    svgEl("text", { x: 14, y: T + (H - T - B) / 2, transform: `rotate(-90 14 ${T + (H - T - B) / 2})`, "text-anchor": "middle", class: "pa-axis" }, "Rounds to agree"));
  for (const p of pts) {
    const right = p.distance > 65, name = shortModel(p.drafter) + " / " + shortModel(p.reviewer);
    svg.append(svgEl("circle", { cx: X(p.distance), cy: Y(p.rounds_to_agree), r: 6, class: "pa-a dot" },
      svgEl("title", {}, p.drafter + " → " + p.reviewer + ": " + p.rounds_to_agree + " rounds, " + p.distance + " apart on the map" + (p.score !== null ? ", answer score " + p.score : ""))),
    svgEl("text", { x: X(p.distance) + (right ? -10 : 10), y: Y(p.rounds_to_agree) + 4, "text-anchor": right ? "end" : "start", class: "pa-value" }, name));
  }
  return svg;
}

// Plain-words notes from the table: the quickest, the least agreeing, and
// near twins that agree fast but score lower.
function pairsNotes(rows, twinBelow) {
  const notes = [];
  const agreed = rows.filter((r) => r.rounds_to_agree !== null && r.runs >= 2);
  if (agreed.length > 1) {
    const fast = [...agreed].sort((a, b) => a.rounds_to_agree - b.rounds_to_agree)[0];
    notes.push(fast.drafter + " → " + fast.reviewer + " agrees quickest, in " + fast.rounds_to_agree + " rounds" + (fast.score !== null ? ", answer score " + fast.score : "") + ".");
  }
  for (const r of rows.filter((r) => r.runs >= 3 && r.agreed / r.runs < 0.5)) notes.push(r.drafter + " → " + r.reviewer + " agreed only " + r.agreed + " of " + r.runs + " times: try a gentler reviewer, a lower Agree at, or more rounds.");
  const best = Math.max(...rows.map((r) => r.score ?? 0));
  for (const r of rows.filter((r) => r.distance !== null && r.distance < twinBelow && r.score !== null && r.score < best - 0.5)) notes.push(r.drafter + " and " + r.reviewer + " are near twins: they agree fast but score lower, as they tend to miss the same things.");
  return notes;
}

async function pairsSection() {
  const q = Object.entries(pairFilter).filter(([, v]) => v).map(([k, v]) => k + "=" + encodeURIComponent(v)).join("&");
  const r = await api("GET", "/api/pairs/agreement" + (q ? "?" + q : ""));
  const sum = r.summary, cw = r.creativity_words, tw = r.toughness_words;
  const twinBelow = r.twin_below || 25;
  const pick = (key, opts, label) => {
    const s = select(opts, pairFilter[key], { class: "small", "aria-label": label, style: "width:auto" });
    s.addEventListener("change", () => { pairFilter[key] = s.value; render(); });
    return h("label", { class: "row small", style: "gap:6px" }, label, s);
  };
  const filters = h("div", { class: "row", style: "gap:10px;flex-wrap:wrap;margin-bottom:10px" },
    pick("kind", [["", "All kinds"], ...["research", "writing", "reasoning", "coding", "general"].map((k) => [k, SKILL_TEXT[k] || k])], "Kind of work"),
    pick("days", [["30", "Last 30 days"], ["90", "Last 90 days"], ["365", "Last year"], ["", "All time"]], "Since"),
    pick("threshold", [["", "Any"], ...sum.thresholds.map((t) => [String(t), t + "%" + (t === r.settings.threshold ? " (Settings)" : "")])], "Agree at"),
    pick("creativity", [["", "Any setting"], ...cw.map((w, i) => [String(i + 1), w])], "Drafter"),
    pick("toughness", [["", "Any setting"], ...tw.map((w, i) => [String(i + 1), w])], "Reviewer"),
    h("span", { class: "small muted" }, sum.runs + " finished pair run" + (sum.runs === 1 ? "" : "s")));
  const head = [h("h2", {}, "Research pairs: how fast they agree"),
    h("p", { class: "muted small" }, "Every finished research pair, by model pair and by Drafter and Reviewer setting: how often both reached Agree at, how many rounds it took, and how far apart they started. It shows how close two models are in practice."),
    filters];
  if (!sum.runs) return h("div", {}, head, empty("No finished research pairs match. Pick Research pair under Options on the ask box, or on a task's page, and they show here."));
  const top = sum.pairs.slice(0, PAIR_SERIES.length);
  const notes = pairsNotes(sum.pairs, twinBelow);
  return h("div", {}, head,
    h("div", { class: "card" },
      h("div", { class: "table-wrap" }, h("table", {},
        h("tr", {}, h("th", {}, "Drafter → reviewer"), h("th", { class: "num" }, "Runs"), h("th", { class: "num" }, "Agreed"), h("th", { class: "num" }, "Rounds to agree"),
          h("th", { class: "num" }, "Apart at first"), h("th", { class: "num" }, "Answer score"), h("th", { class: "num" }, "Variety"), h("th", {}, "Typical run")),
        sum.pairs.map((p, k) => h("tr", { class: p.runs < 3 ? "muted" : null },
          h("td", {}, k < PAIR_SERIES.length && h("span", { class: "pa-swatch", style: `background:${PAIR_SERIES[k]}` }), p.drafter + " → " + p.reviewer,
            h("div", { class: "small muted" }, p.tasks.slice(0, 4).map((id, i) => [i ? ", " : "", h("a", { href: "#/tasks/" + id }, "#" + id)]), p.tasks.length > 4 ? " …" : "")),
          h("td", { class: "num" }, p.runs),
          h("td", { class: "num" }, p.agreed + " of " + p.runs),
          h("td", { class: "num" }, p.rounds_to_agree ?? "–"),
          h("td", { class: "num" }, p.first_gap === null ? "–" : p.first_gap + " pts"),
          h("td", { class: "num" }, p.score ?? "–"),
          h("td", { class: "num" }, p.distance ?? "–"),
          h("td", {}, pairSpark(p.reviewer_curve, pairFilter.threshold ? Number(pairFilter.threshold) : r.settings.threshold)))))),
      h("p", { class: "muted small", style: "margin:6px 0 0" }, "Greyed rows have fewer than 3 runs, so take them lightly. Typical run: the reviewer's % round by round, against Agree at. Variety: how far apart the two are on the map above (0 = alike).")),
    h("div", { class: "pa-two" },
      h("div", { class: "card pa-card" }, h("h3", {}, "How far apart, round by round"),
        h("p", { class: "muted small" }, "Points between the drafter's % and the reviewer's, averaged over each pair's runs. Lines that drop fast agree fast."),
        h("div", { class: "pa-legend small" }, top.map((p, k) => h("span", { class: "pa-key" }, h("span", { class: "pa-swatch", style: `background:${PAIR_SERIES[k]}` }), shortModel(p.drafter) + " → " + shortModel(p.reviewer)))),
        pairsGapChart(top)),
      h("div", { class: "card pa-card" }, h("h3", {}, "Settings: rounds to agree"),
        h("p", { class: "muted small" }, "Every pair. Rows: Drafter setting. Columns: Reviewer setting."),
        pairsGrid(sum, cw, tw))),
    h("div", { class: "card pa-card" }, h("h3", {}, "How alike they are vs how fast they agree"),
      h("p", { class: "muted small" }, "One dot per model pair that agreed. Near twins agree quickly but tend to miss the same things; pairs far apart argue longer. Hover a dot for its answer score."),
      h("div", { class: "pa-scatter" }, h("div", { class: "grow", style: "min-width:0" }, pairsScatter(sum.pairs, twinBelow)),
        notes.length > 0 && h("div", { class: "small pa-notes" }, h("b", {}, "What this says"), h("ul", {}, notes.map((n) => h("li", {}, n)))))));
}
