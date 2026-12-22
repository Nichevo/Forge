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
  const [r, sp] = await Promise.all([api("GET", "/api/costs?days=" + costDays), api("GET", "/api/spend")]);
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
    sp.backend ? spendPace(sp) : "",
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

// Cloud spend this month against its cap: a ruler (V3) and a pace chart
// (V4) with the even-pace line, a dashed projection and the run-out day.
function spendPace(sp) {
  const cap = sp.summary.monthly_cap_usd, spent = sp.summary.month_usd;
  if (!cap) return "";
  const start = new Date(sp.month_start).getTime(), end = new Date(sp.month_end).getTime(), now = Date.now();
  const span = end - start, elapsed = Math.max(now - start, 3600e3);
  const projected = spent * span / elapsed;
  const runsOut = spent > 0 && projected > cap ? new Date(start + elapsed * cap / spent) : null;
  const W = 600, H = 150, P = 6;
  const x = (t) => P + (W - 2 * P) * (t - start) / span;
  const top = Math.max(cap, projected) * 1.1;
  const y = (v) => H - P - (H - 2 * P) * v / top;
  let acc = 0;
  const pts = [[start, 0]];
  for (const [day, usd] of sp.days || []) {
    acc += usd;
    pts.push([Math.min(new Date(day + "T23:59:59Z").getTime(), now), acc]);
  }
  pts.push([now, spent]);
  const line = pts.map(([t, v]) => x(t).toFixed(1) + "," + y(v).toFixed(1)).join(" ");
  const label = (words) => h("span", { class: "small muted" }, words);
  return h("div", { class: "card" },
    h("h3", {}, "Cloud spend this month"),
    budgetRuler("Cap", spent / cap, "$" + spent.toFixed(2) + " of $" + cap.toFixed(0)),
    svgEl("svg", { class: "pace", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Cloud spend this month against an even pace to the cap" },
      svgEl("line", { x1: x(start), y1: y(cap), x2: x(end), y2: y(cap), class: "pace-cap" }),
      svgEl("line", { x1: x(start), y1: y(0), x2: x(end), y2: y(cap), class: "pace-even" }),
      svgEl("polyline", { points: line, class: "pace-used" }),
      svgEl("line", { x1: x(now), y1: y(spent), x2: x(end), y2: y(projected), class: "pace-proj" }),
      runsOut && svgEl("circle", { cx: x(runsOut.getTime()), cy: y(cap), r: 4, class: "pace-out" })),
    h("div", { class: "row", style: "gap:14px;flex-wrap:wrap" },
      label("Solid: spent so far"), label("Thin: an even pace to the cap"), label("Dashed: where this pace ends the month ($" + projected.toFixed(2) + ")"),
      h("span", { class: "small " + (runsOut ? "warn-text" : "muted") }, runsOut
        ? "At this pace the cap is reached about " + runsOut.toLocaleDateString([], { weekday: "short", day: "numeric", month: "short" }) + ", and cloud help stops until next month."
        : "At this pace the month ends under the cap.")));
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
    refill(into, markdown(w.markdown, r.id));
  } catch (e) {
    if (e instanceof NeedToken) return handleError(e);
    refill(into, r.output ? h("pre", {}, r.output) : h("div", { class: "muted" }, r.error || e.message));
  }
}

// A small Markdown reader for walkthroughs: headings, lists, code blocks,
// pictures, **bold** and `code`.
// `taskId`: a file:line in the text (such as src/importer.py:42) opens
// that task's code view at the line.
// `sources`: the run's numbered sources, so a [2] in the answer opens what
// it cites. A docs reference such as [python#120] always does.
let mdSources = null;
function markdown(text, runId, taskId, sources) {
  const prev = mdSources;
  mdSources = sources || null;
  try { return markdownInner(text, runId, taskId); } finally { mdSources = prev; }
}
function markdownInner(text, runId, taskId) {
  const out = h("div", { class: "md" });
  const lines = text.split("\n");
  let list = null;
  let para = [];
  const flush = () => {
    if (para.length) {
      // Two spaces at the end of a line keep the line break.
      out.append(h("p", {}, para.map((l, i) => [i ? h("br") : "", inline(l, taskId)])));
    }
    para = [];
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (line.startsWith("```")) {
      flush(); list = null;
      const lang = line.slice(3).trim().toLowerCase();
      const code = [];
      while (++i < lines.length && !lines[i].startsWith("```")) code.push(lines[i]);
      out.append(lang === "mermaid" ? diagram(code.join("\n")) : ["math", "latex", "tex"].includes(lang) ? maths(code.join("\n"), true) : h("pre", {}, code.join("\n")));
      continue;
    }
    // A maths block: $$ … $$ or \[ … \], on one line or several.
    const open = line.trim().match(/^(\$\$|\\\[)/);
    if (open) {
      const close = open[1] === "$$" ? "$$" : "\\]";
      const rest = line.trim().slice(2);
      const tex = [];
      if (rest.endsWith(close) && rest.length >= 2) tex.push(rest.slice(0, -2));
      else {
        tex.push(rest);
        let j = i;
        while (++j < lines.length && !lines[j].trim().endsWith(close)) tex.push(lines[j]);
        if (j >= lines.length) { para.push(line.trim()); continue; }
        tex.push(lines[j].trim().slice(0, -2));
        i = j;
      }
      flush(); list = null;
      out.append(maths(tex.join("\n"), true));
      continue;
    }
    const heading = line.match(/^(#{1,4})\s+(.*)/);
    const img = line.match(/^!\[([^\]]*)\]\(([^)\s]+)\)\s*$/);
    const item = line.match(/^\s*[-*•]\s+(.*)/);
    const numbered = !item && line.match(/^\s*(\d{1,3})[.)]\s+(.*)/);
    if (heading) {
      flush(); list = null;
      // The page's own title repeats the task's name, shown above already.
      if (heading[1].length > 1) out.append(h("h3", {}, inline(heading[2], taskId)));
    }
    else if (img) { flush(); list = null; out.append(picture(runId, img[2], img[1])); }
    else if (item || numbered) {
      flush();
      const tag = item ? "UL" : "OL";
      if (!list || list.tagName !== tag) {
        list = h(tag.toLowerCase(), numbered && numbered[1] !== "1" ? { start: numbered[1] } : {});
        out.append(list);
      }
      list.append(h("li", {}, inline(item ? item[1] : numbered[2], taskId)));
    } else if (!line.trim()) { flush(); list = null; }
    else { list = null; para.push(line.trim()); }
  }
  flush();
  return out;
}

// A path with a line number, e.g. src/importer.py:42 or app.rs:10:5.
const FILE_LINE = /(?:^|(?<=[\s([,"']))((?:[\w.-]+[/\\])*[\w-][\w.-]*\.[A-Za-z][A-Za-z0-9]{0,7}):(\d{1,6})(?::\d+)?(?=$|[\s).,;:\]"'])/g;

// Split text into plain text and file:line places.
function fileLinePieces(text) {
  const out = [];
  let last = 0, m;
  FILE_LINE.lastIndex = 0;
  while ((m = FILE_LINE.exec(text))) {
    if (m.index > last) out.push(text.slice(last, m.index));
    out.push({ file: m[1].replace(/\\/g, "/").replace(/^\.\//, ""), line: +m[2], text: m[0] });
    last = m.index + m[0].length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

// A link that opens the task's code view at a file and line.
function fileLineLink(taskId, p, asCode) {
  const label = asCode ? h("code", {}, p.text) : p.text;
  return h("a", { href: "#/code/" + taskId, class: "file-line", title: "Open " + p.file + " at line " + p.line + " in the code view",
    onclick: () => { codeState.task = null; codeState.pickFile = p.file; codeState.pickLine = p.line; } }, label);
}

function inline(text, taskId) {
  const parts = [];
  // Bold, code, and maths: \( … \), or $ … $ with no space inside its
  // ends and no figure after it (so "$5 and $10" stays money).
  const re = /(\[[^\]\n]+\]\(https?:\/\/[^)\s]+\)|\*\*[^*]+\*\*|`[^`]+`|\\\(.+?\\\)|\$(?=[^\s\d$])[^$\n]*?[^\s$\\]\$(?!\d)|\$[a-zA-Z]\$)/g;
  const plain = (t) => {
    for (const c of urlPieces(t)) {
      if (typeof c !== "string") { parts.push(webLink(c.url, linkName(c.url))); continue; }
      cited(c);
    }
  };
  const cited = (t) => {
    for (const c of citePieces(t, mdSources)) {
      if (typeof c !== "string") { parts.push(citeChip(c)); continue; }
      if (!taskId) { parts.push(c); continue; }
      for (const p of fileLinePieces(c)) parts.push(typeof p === "string" ? p : fileLineLink(taskId, p, false));
    }
  };
  let last = 0, m;
  while ((m = re.exec(text))) {
    if (m.index > last) plain(text.slice(last, m.index));
    const tok = m[0];
    if (tok.startsWith("[")) {
      const close = tok.indexOf("](");
      const url = tok.slice(close + 2, -1);
      const label = tok.slice(1, close);
      parts.push(webLink(url, /^https?:\/\//.test(label) ? linkName(url) : label));
    } else if (tok.startsWith("**")) parts.push(...boldPieces(tok.slice(2, -2)));
    else if (tok.startsWith("\\(")) parts.push(maths(tok.slice(2, -2), false));
    else if (tok.startsWith("$")) parts.push(maths(tok.slice(1, -1), false));
    else {
      const code = tok.slice(1, -1);
      const one = taskId && fileLinePieces(code);
      parts.push(one && one.length === 1 && typeof one[0] !== "string" ? fileLineLink(taskId, one[0], true) : h("code", {}, code));
    }
    last = m.index + tok.length;
  }
  if (last < text.length) plain(text.slice(last));
  return parts;
}

// A web link from an answer: opens outside Forge.
function webLink(url, label) {
  return h("a", { href: url, target: "_blank", rel: "noopener noreferrer", class: "web-link", title: url }, label);
}
// Bold text that holds a link: **[name](url)**.
function boldPieces(text) {
  const m = text.match(/^\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)$/);
  return [h("strong", {}, m ? webLink(m[2], m[1]) : text)];
}
// Bare web addresses in text, with the full stop or bracket after one
// left as text.
function urlPieces(text) {
  const out = [];
  const re = /https?:\/\/[^\s<>()"']+[^\s<>()"'.,;:!?]/g;
  let last = 0, m;
  while ((m = re.exec(text))) {
    if (m.index > last) out.push(text.slice(last, m.index));
    out.push({ url: m[0] });
    last = m.index + m[0].length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}
// A short name for a web address: "github.com · releases/tag/b13104".
function linkName(url) {
  const m = String(url).match(/^https?:\/\/([^/?#]+)([^?#]*)/);
  if (!m) return url;
  const host = m[1].replace(/^www\./, "");
  const tail = m[2].split("/").filter(Boolean).slice(-2).join("/");
  return tail ? host + " · " + tail : host;
}

// ---------- Citations ----------

// A docs reference ([python#120]) or a numbered source ([2]) the run was
// given. A number with no source of that number stays text.
const CITE = /\[([a-z0-9][a-z0-9._-]*#\d+)\]|\[(\d{1,2})\]/g;
function citePieces(text, sources) {
  const out = [];
  let last = 0, m;
  CITE.lastIndex = 0;
  while ((m = CITE.exec(text))) {
    let c = null;
    if (m[1]) c = { ref: m[1], text: m[0] };
    else if (sources) {
      const src = sources.find((x) => x.n === +m[2]);
      if (src) c = { n: +m[2], src, ref: src.cite || null, text: m[0] };
    }
    if (!c) continue;
    if (m.index > last) out.push(text.slice(last, m.index));
    out.push(c);
    last = m.index + m[0].length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

function citeChip(c) {
  const label = c.n ? String(c.n) : c.ref;
  const tip = c.src ? [SOURCE_KIND[c.src.kind] || c.src.kind, c.src.label].filter(Boolean).join(": ") : "Open the passage this cites";
  return h("button", { class: "cite-chip", title: tip, onclick: (e) => { e.preventDefault(); openCitation(c.ref, c.src); } }, label);
}

// The passage a citation points to, in a panel beside the answer: its
// text, where it is from, and a button to open the file (a PDF at its page)
// or the web page.
async function openCitation(ref, src) {
  const old = document.getElementById("cite-panel");
  if (old) old.remove();
  const close = () => { panel.remove(); document.removeEventListener("keydown", esc); };
  const esc = (e) => { if (e.key === "Escape") close(); };
  const body = h("div", { class: "cite-body" }, h("p", { class: "muted small" }, "Loading…"));
  const panel = h("div", { id: "cite-panel", class: "card cite-panel", role: "dialog", "aria-label": "Cited passage" },
    h("div", { class: "row spread" }, h("strong", {}, "Cited passage"), h("button", { class: "small", onclick: close, "aria-label": "Close" }, "✕")), body);
  document.body.append(panel);
  document.addEventListener("keydown", esc);
  if (!ref) {
    const link = src && typeof src.link === "string" && /^(#\/|https?:\/\/)/.test(src.link) ? src.link : null;
    refill(body,
      h("div", {}, h("b", {}, SOURCE_KIND[src.kind] || src.kind), " " + (src.label || "")),
      src.date ? h("div", { class: "muted small" }, src.date) : null,
      src.detail ? h("div", { class: "small doc-text cite-text" }, src.detail) : null,
      src.flag ? h("div", { class: "small warn-text" }, "Careful: " + src.flag) : null,
      link ? h("a", { href: link, target: link.startsWith("http") ? "_blank" : null, rel: "noopener" }, "Open") : null);
    return;
  }
  try {
    const d = await api("GET", "/api/docs/section?ref=" + encodeURIComponent(ref));
    refill(body,
      h("div", {}, h("b", {}, d.place), " ", h("code", { class: "small muted" }, d.ref)),
      h("div", { class: "muted small path" }, d.where),
      h("div", { class: "small doc-text cite-text" }, d.text),
      h("div", { class: "row", style: "margin-top:8px" },
        d.web ? h("a", { href: d.location, target: "_blank", rel: "noopener" }, "Open the page")
          : d.can_open ? h("button", { class: "small", onclick: act(() => openDocSource(d.ref, d.page), d.page ? "Opened at page " + d.page : "Opened") }, d.page ? "Open the PDF at page " + d.page : "Open the file")
            : h("span", { class: "muted small" }, "The file is not on this PC any more.")));
  } catch (e) {
    refill(body, h("p", { class: "bad small" }, e.message));
  }
}

// Open a pack's source file in a new tab, a PDF at its page.
async function openDocSource(ref, page) {
  const res = await fetch("/api/docs/source?ref=" + encodeURIComponent(ref), { headers: { Authorization: "Bearer " + token } });
  if (!res.ok) throw new Error((await res.text()) || "Could not open the file");
  const url = URL.createObjectURL(await res.blob());
  window.open(url + (page ? "#page=" + page : ""), "_blank", "noopener");
  return null;
}

// ---------- Maths ----------

// Maths in an answer, drawn by KaTeX (served by Forge itself, loaded the
// first time an answer has some). Until it has loaded, and if it can't
// draw something, the TeX shows as code.
const mathsState = { loading: null, waiting: [] };
function loadMaths() {
  if (window.katex) return Promise.resolve();
  if (!mathsState.loading) {
    mathsState.loading = new Promise((ok, fail) => {
      document.head.append(h("link", { rel: "stylesheet", href: "/katex/katex.min.css" }));
      const s = h("script", { src: "/katex/katex.min.js" });
      s.onload = ok; s.onerror = fail;
      document.head.append(s);
    });
  }
  return mathsState.loading;
}
function drawMaths(el, tex, display) {
  try {
    window.katex.render(tex, el, { displayMode: display, throwOnError: false, trust: false, maxExpand: 200 });
  } catch (e) { refill(el, h("code", {}, tex)); }
}
function maths(tex, display) {
  const el = h(display ? "div" : "span", { class: "maths" + (display ? " block" : ""), title: tex });
  if (window.katex) { drawMaths(el, tex, display); return el; }
  el.append(h("code", {}, tex));
  loadMaths().then(() => drawMaths(el, tex, display), () => {});
  return el;
}

// ---------- Diagrams ----------

// A Mermaid diagram in an answer, drawn as a picture. Mermaid runs in a
// hidden sandboxed frame (/diagram) that cannot reach the window or its
// token; it hands back SVG text, shown here as an image so nothing in it
// runs. Pictures are kept by their text, so a redraw of the page is
// instant. The source is one click away.
const diagrams = { frame: null, ready: false, queue: [], waiting: {}, done: {}, n: 0 };
function diagramFrame() {
  if (diagrams.frame) return;
  const f = h("iframe", { src: "/diagram", sandbox: "allow-scripts", class: "diagram-frame", title: "Draws diagrams", "aria-hidden": "true", tabindex: "-1" });
  diagrams.frame = f;
  window.addEventListener("message", (e) => {
    if (!f.contentWindow || e.source !== f.contentWindow) return;
    const m = e.data || {};
    if (m.ready) {
      diagrams.ready = true;
      for (const q of diagrams.queue.splice(0)) f.contentWindow.postMessage(q, "*");
      return;
    }
    const w = diagrams.waiting[m.id];
    if (!w) return;
    delete diagrams.waiting[m.id];
    diagrams.done[w.key] = m.svg ? { svg: m.svg } : { error: m.error || "it could not be drawn" };
    for (const cb of w.then) cb(diagrams.done[w.key]);
  });
  document.body.append(f);
}
function drawDiagram(text, dark, then) {
  const key = (dark ? "d:" : "l:") + text;
  if (diagrams.done[key]) return then(diagrams.done[key]);
  const same = Object.values(diagrams.waiting).find((w) => w.key === key);
  if (same) return same.then.push(then);
  diagramFrame();
  const id = ++diagrams.n;
  diagrams.waiting[id] = { key, then: [then] };
  const msg = { id, text, dark };
  if (diagrams.ready) diagrams.frame.contentWindow.postMessage(msg, "*");
  else diagrams.queue.push(msg);
}
function diagram(text) {
  const dark = window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches;
  const box = h("div", { class: "diagram" }, h("div", { class: "muted small" }, "Drawing the diagram…"));
  const source = h("details", { class: "diagram-source" }, h("summary", { class: "small muted" }, "Diagram source"), h("pre", {}, text));
  drawDiagram(text, !!dark, (r) => {
    if (r.svg) refill(box, h("img", { alt: "Diagram", src: "data:image/svg+xml;charset=utf-8," + encodeURIComponent(r.svg) }));
    else { refill(box, h("div", { class: "muted small" }, "This diagram could not be drawn (" + r.error + "). Its source is below.")); source.open = true; }
  });
  return h("div", {}, box, source);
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
    await lineupSection(),
    await benchSection(),
    await tuningSection(),
    await scoutSection(),
    await varietySection(),
    await pairsSection(),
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
  // Which server runs it: an SGLang or vLLM backend, say. Shown when there is more than one.
  if (!modelsCache) modelsCache = await api("GET", "/api/models");
  const backends = [...new Set(modelsCache.map((m) => m.backend).filter(Boolean))].sort();
  const backendBox = backends.length > 1 ? select([["", "where it's installed"], ...backends.map((n) => [n, "on " + n])], "", { "data-keep": "bench-backend", style: "width:auto", "aria-label": "Backend" }) : null;
  const lean = h("input", { type: "checkbox", checked: b.lean.on });
  lean.addEventListener("change", act(() => api("POST", "/api/bench/lean", { on: lean.checked }), () => lean.checked ? "Lean tools on" : "Lean tools off: every step sees every tool"));
  const verdictOf = Object.fromEntries((b.verdicts || []).map((v) => [v.model, v]));
  // The newest round of each model gets its answer.
  const newest = {};
  for (const r of rounds) if (r.round.model && !r.round.tuning && r.done && !newest[r.round.model]) newest[r.round.model] = r.round.batch;
  const roundRow = (r) => {
    const o = r.round;
    const key = o.batch;
    const open = benchOpen === key;
    return [h("tr", { class: "clickable", onclick: () => { benchOpen = open ? null : key; render(); } },
      h("td", {}, new Date(o.started_at).toLocaleString([], { weekday: "short", day: "numeric", month: "short", hour: "2-digit", minute: "2-digit" })),
      h("td", {}, (ROUND_LABEL[o.label] || o.label) + (o.model ? " · " + o.model : "")),
      h("td", { class: "num" }, r.done ? r.passed + " / " + r.judged + (r.repeats > 1 ? " (all " + r.repeats + " runs: " + r.passed_every + ")" : "") : "running " + r.round.outcomes.filter((x) => x.settled).length + " / " + r.total),
      h("td", { class: "muted small" }, "Forge " + o.version + (r.version ? " · bench " + r.version + (r.version !== b.version ? " (older bench)" : "") : ""),
        // A model's newest round: the bench's answer for it (actions are
        // under Should you use it?).
        newest[o.model] === key && verdictOf[o.model] && h("span", { style: "margin-left:8px", title: verdictOf[o.model].why }, answerPill(verdictOf[o.model].answer)))),
      open && h("tr", {}, h("td", { colspan: 4 }, h("div", { class: "table-wrap" }, h("table", { class: "small" },
        o.outcomes.map((x) => {
          const t = b.tasks.find((y) => y.task.key === x.key);
          return h("tr", {},
            h("td", {}, x.passed === true ? "✓" : x.passed === false ? "✗" : x.settled ? "–" : "…"),
            h("td", {}, h("a", { href: "#/tasks/" + x.task_id }, (t ? t.task.title : x.key) + (o.repeats > 1 ? " · run " + (x.attempt + 1) : ""))),
            h("td", { class: "muted" }, x.model || ""),
            h("td", { class: "num" }, x.seconds ? Math.round(x.seconds) + " s" : ""),
            h("td", { class: "muted" }, x.detail));
        })))))];
  };
  return [h("div", { class: "card bench" },
    h("div", { class: "row spread", style: "flex-wrap:wrap;gap:8px" },
      h("h2", { style: "margin:0" }, "Bench"),
      benchSwitch(b.mode)),
    h("div", { class: "bench-next " + b.mode }, h("b", {}, BENCH_MODES.find((m) => m[0] === b.mode)[2] + " "), b.next),
    h("p", { class: "muted small" }, "Your fixed test set: " + active + " tasks, each with its own pass check. Bench tasks never ask you, split or use the cloud, so a task that stops to ask counts as a fail. A task counts as passed when it passes in most of its runs."),
    benchControls(b),
    benchCandidates(b),
    h("div", { class: "bench-top" },
      h("div", {},
        last ? [h("div", { class: "bench-big" }, last.passed + " / " + last.judged + " passed"),
          h("div", { class: "muted small" }, (prev ? "Before that: " + prev.passed + " / " + prev.judged + " · " : "") + "last round " + ago(last.round.started_at))]
          : h("div", { class: "muted" }, running ? "The first round is running." : "No round yet. Run it now, or it runs tonight."),
        h("div", { class: "row", style: "margin-top:10px" },
          running
            ? h("button", { class: "danger small", onclick: act(() => api("POST", "/api/bench/stop", { batch: running.round.batch }), "Round stopped") }, "Stop this round")
            : b.mode === "off" ? h("span", { class: "muted small" }, "The bench is off: switch it on to run a round.")
            : [h("button", { class: "primary", onclick: act(() => api("POST", "/api/bench/run", { model: modelBox.value, backend: backendBox ? backendBox.value : "" }), (r) => "Bench round started: " + r.round.outcomes.length + " tasks queued") }, "Run bench now"), modelBox, backendBox])),
      benchBars(b.trend || [])),
    h("label", { class: "row small", style: "gap:6px;margin-bottom:8px", title: "Each step sees the tools that do the work plus the ones its words, role or profile call for; the rest stay one more_tools call away. Turn it off and run the bench to compare." }, lean, "Lean tools: show each step only the tools it needs"),
    rounds.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "When"), h("th", {}, "Why"), h("th", { class: "num" }, "Passed"), h("th", {}, "")),
      rounds.map(roundRow))) : "",
    h("details", {}, h("summary", {}, "Bench tasks (" + active + " of " + b.tasks.length + " on)"),
      h("div", { class: "table-wrap" }, h("table", { class: "small" },
        b.tasks.map((t) => {
          const on = h("input", { type: "checkbox", checked: t.task.active, disabled: b.settings.locked || null, "aria-label": "On the bench" });
          on.addEventListener("change", act(() => api("POST", "/api/bench/tasks/" + encodeURIComponent(t.task.key), { active: on.checked })));
          return h("tr", {},
            h("td", {}, on),
            h("td", {}, h("b", {}, t.task.title), t.task.joining && h("span", { class: "pill" }, "joins next version"), h("div", { class: "muted" }, t.task.spec.length > 160 ? t.task.spec.slice(0, 160) + "…" : t.task.spec)),
            h("td", {}, t.task.skill),
            h("td", { class: "muted" }, t.checks.join("; ")),
            h("td", {}, !t.task.built_in && !b.settings.locked && h("button", { class: "small", onclick: act(() => api("DELETE", "/api/bench/tasks/" + encodeURIComponent(t.task.key)), "Removed from the bench") }, "Remove")));
        }))))),
  verdictSection(b)];
}

// The bench's one switch: what may run it.
const BENCH_MODES = [
  ["on", "On", "On.", "The bench runs by itself: tonight's round, model and tuning trials, second looks and check-ups"],
  ["manual", "Only when I press Run", "Only when you press Run.", "Nothing runs by itself; Run bench now still works"],
  ["off", "Off", "Off.", "The bench never runs"],
];
const ROUND_LABEL = { nightly: "nightly", manual: "you ran it", model: "you tried a model", scout: "scout trial", "second-look": "second look", "check-up": "check-up" };
function benchSwitch(mode) {
  return h("div", { class: "switch3", role: "group", "aria-label": "Bench on or off" }, BENCH_MODES.map(([m, label, , title]) =>
    h("button", { class: m === mode ? "sel" : "", "aria-pressed": m === mode ? "true" : "false", title,
      onclick: act(() => api("POST", "/api/bench", { mode: m }), "Bench: " + label) }, label)));
}

// The lock, the bench version and how often each task runs.
function benchControls(b) {
  const st = b.settings;
  const num = (v, key, label) => {
    const box = h("input", { type: "number", min: "1", max: "5", value: String(v), style: "width:56px", "aria-label": label });
    box.addEventListener("change", act(() => api("POST", "/api/bench", { [key]: Number(box.value) }), "Saved"));
    return box;
  };
  return h("div", { class: "row small", style: "gap:14px;flex-wrap:wrap;margin:6px 0 10px" },
    h("span", {}, "Bench version " + b.version + " · ",
      st.locked ? "locked, so rounds stay comparable " : "unlocked: changes make a new version ",
      h("button", { class: "small", onclick: act(() => api("POST", "/api/bench/lock", { locked: !st.locked }), st.locked ? "Unlocked: change the tasks, then lock it again" : "Locked") }, st.locked ? "Unlock" : "Lock")),
    b.joining > 0 && h("span", {}, b.joining + " task" + (b.joining === 1 ? "" : "s") + " from your work waiting to join ",
      h("button", { class: "small primary", onclick: act(() => api("POST", "/api/bench/new-version", {}), (r) => r.joined + " joined: bench version " + r.version) }, "Start a new bench version")),
    h("label", { class: "row", style: "gap:6px" }, "Runs of each task:", num(st.repeats, "repeats", "Runs of each task"), "(model trials and rounds you start)"),
    h("label", { class: "row", style: "gap:6px" }, "each night:", num(st.nightly_repeats, "nightly_repeats", "Runs of each task each night")));
}

// ---------- Tuning ----------
// How each model is asked: its sampling and whether its thinking is kept
// within a task, decided per model by a trial on the bench (tuning.rs).

const SAMPLING_WORDS = { own: "Its own defaults", family: "Its family's settings", steady: "Steady (temperature 0.2)" };
function profileText(p) {
  if (!p) return "";
  // f32 values arrive as 0.15000000596…: show two places at most.
  const n = (x) => String(Number(x.toFixed(2)));
  return [p.temperature != null && "temperature " + n(p.temperature), p.top_p != null && "top_p " + n(p.top_p), p.top_k != null && "top_k " + p.top_k, p.min_p != null && "min_p " + n(p.min_p)].filter(Boolean).join(", ");
}
const P = (...x) => h("p", {}, ...x);
function samplingInfo() {
  return infoTip("sampling", "What the sampling settings mean",
    P(h("b", {}, "Sampling"), " is how adventurous the model is when it picks each next word. The same model can be careful or creative depending on it."),
    P(h("b", {}, "Its own defaults:"), " Forge sends nothing, so the values built into the model's Ollama file apply. Usually sensible, but not always what its makers recommend for agent work."),
    P(h("b", {}, "Its family's settings:"), " the values the model's makers publish (Qwen, Gemma, Mistral and so on), shown under each model's name. Only offered for families Forge knows."),
    P(h("b", {}, "Steady (temperature 0.2):"), " plays it safe. Fewer odd choices and more repeatable answers, but less inventive and sometimes more likely to get stuck repeating itself."),
    P(h("b", {}, "The numbers:"), " ", h("b", {}, "temperature"), " is how much randomness (0 always takes the likeliest word, 1 is lively). ", h("b", {}, "top_p"), " and ", h("b", {}, "top_k"), " limit the choice to the likeliest words (the top share, or the top so many). ", h("b", {}, "min_p"), " drops words far less likely than the best one."));
}
function thinkingInfo() {
  return infoTip("thinking", "What keeping thinking means",
    P("Models that think (like Qwen 3 or DeepSeek R1) write private reasoning before each answer or tool call."),
    P(h("b", {}, "Off (the usual):"), " that reasoning is thrown away after each step, so on the next step the model only sees what it did, not why. Saves room in its context window."),
    P(h("b", {}, "Keep:"), " the reasoning is sent back with its earlier steps within the same task, so it can build on its own plan between tool calls. It uses more of the window, and some models do better with it, some worse."),
    P("Models that don't think show \"doesn't think\"."));
}
function windowInfo() {
  return infoTip("small-window", "What Window means",
    P(h("b", {}, "Forge sizes it"), " gives the model the biggest window that fits your GPU (with auto_context on)."),
    P("A smaller window (", h("b", {}, "small-window mode"), ") takes less GPU memory, so a bigger model can fit the 5090, or a model can fit a smaller card such as the 2080. Long tasks fold their older steps into a summary sooner, and the model gets them back with recall_steps when it needs them. Try it on the bench before relying on it."));
}
function tuningInfo() {
  return infoTip("tuning", "How this card works",
    P("Each row says how Forge asks that model for every task: its ", h("b", {}, "sampling"), " and, for thinking models, whether its ", h("b", {}, "thinking"), " is kept between steps. The ⓘ on each column explains the choices."),
    P(h("b", {}, "Try on the bench"), " runs the whole bench once for each way of asking, with only that model, and keeps the way that passes the most tasks. A tie keeps what it has. It runs at night while you're away, or as soon as the PC is free if you tick ", h("b", {}, "now"), ". A thinking model gets about 4 rounds, so it takes a while."),
    P(h("b", {}, "Changing a setting yourself"), " marks it ", h("b", {}, "Set by you"), ": trials then only report what won and never change it. ", h("b", {}, "Let the bench decide"), " hands it back."),
    P(h("b", {}, "Why"), " says where the current setting came from: not tried yet, a trial's result with each option's score, or you."));
}
function freehandInfo() {
  return infoTip("freehand", "What freehand means",
    P(h("b", {}, "Full guidance (the usual):"), " the model gets Forge's long instructions, a map of the code, the brief, and the full set of tools. Small local models need this."),
    P(h("b", {}, "Freehand:"), " a short prompt of about 200 words, the shell (run_command) as its only tool, and a meter of tokens, cost, turns and time after every step. Strong models often do as well or better with less in the way."),
    P("Only cloud models and local ones of 24B or more can go freehand. ", h("b", {}, "Try on the bench"), " tries it as one of the ways of asking, so the bench decides; you can also tick it yourself. Plans, checks and merges always keep their own prompts."));
}
function ownContextInfo() {
  return infoTip("own-context", "What own context means",
    P("The model gets a tool, my_context, to look after its own conversation: ", h("b", {}, "view"), " lists every message with its size, ", h("b", {}, "fold"), " swaps a stretch for a summary it writes, ", h("b", {}, "drop"), " removes a stretch it no longer needs, and ", h("b", {}, "budget"), " shows tokens, context, cost, turns, time and the epic's budget."),
    P("Nothing is lost: folded and dropped steps can be found again with recall_steps. The task itself and the step it is on can't be folded."),
    P("Strong models only (cloud, or 24B and up). Freehand runs always have it; for others the bench tries it as one way of asking."));
}
function freehandCloud(f) {
  const on = h("input", { type: "checkbox", checked: f.cloud || null });
  on.addEventListener("change", act(() => api("POST", "/api/tuning/freehand", { cloud: on.checked }), () => on.checked ? "Cloud models run freehand" : "Cloud models get full guidance"));
  return h("label", { class: "row small", style: "gap:6px;margin:6px 0" }, on, "Cloud models (Claude, Gemini) run freehand: short prompt, shell only, meter");
}
async function tuningSection() {
  const r = await api("GET", "/api/tuning");
  const open = (r.trials || []).find((t) => !t.finished_at);
  const last = (r.trials || []).filter((t) => t.finished_at).slice(0, 3);
  const row = (m) => {
    const t = m.tuning;
    const pick = select(Object.entries(SAMPLING_WORDS).filter(([k]) => k !== "family" || m.family_profile), t.sampling, { "aria-label": "Sampling for " + m.model, style: "width:auto" });
    const keep = h("input", { type: "checkbox", checked: t.keep_thinking, disabled: !m.thinks || null, "aria-label": "Keep thinking for " + m.model });
    const free = h("input", { type: "checkbox", checked: t.freehand, disabled: !(m.strong || t.freehand) || null, "aria-label": "Freehand for " + m.model });
    const own = h("input", { type: "checkbox", checked: t.own_context || t.freehand, disabled: !(m.strong || t.own_context) || t.freehand || null, "aria-label": "Manages its own context: " + m.model });
    const save = () => api("POST", "/api/tuning/set", { model: m.model, sampling: pick.value, keep_thinking: keep.checked, freehand: free.checked, own_context: own.checked });
    own.addEventListener("change", act(save, () => own.checked ? "It gets my_context: sees and folds its own history" : "No my_context"));
    pick.addEventListener("change", act(save, "Saved: trials will leave it as you set it"));
    keep.addEventListener("change", act(save, "Saved: trials will leave it as you set it"));
    free.addEventListener("change", act(save, () => free.checked ? "Runs freehand: short prompt, shell only, meter" : "Full guidance again"));
    const now = h("input", { type: "checkbox", "aria-label": "Start now" });
    // Small-window mode: hold the model to a smaller window so it fits.
    const win = select([["", "Forge sizes it"], ...r.small_windows.filter((w) => !m.context_length || w < m.context_length).map((w) => [String(w), Math.round(w / 1024) + "k"])], m.small_window ? String(m.small_window) : "", { "aria-label": "Window for " + m.model, style: "width:auto" });
    win.addEventListener("change", act(() => api("POST", "/api/tuning/window", { model: m.model, window: win.value ? Number(win.value) : null }), () => win.value ? "Held to a smaller window: older steps fold sooner" : "Forge sizes its window again"));
    return h("tr", {},
      h("td", {}, h("b", {}, m.model), h("div", { class: "muted" }, m.family + (m.family_profile ? " · family settings: " + profileText(m.family_profile) : ""))),
      h("td", {}, pick),
      h("td", {}, m.thinks ? h("label", { class: "row", style: "gap:6px" }, keep, "keep") : h("span", { class: "muted" }, "doesn't think")),
      h("td", {}, win),
      h("td", {}, m.strong || t.freehand ? h("label", { class: "row", style: "gap:6px" }, free, "freehand") : h("span", { class: "muted", title: "Only cloud models and local ones of 24B or more" }, "full guidance")),
      h("td", {}, m.strong || t.own_context ? h("label", { class: "row", style: "gap:6px", title: t.freehand ? "Freehand runs always have it" : null }, own, "my_context") : h("span", { class: "muted" }, "–")),
      h("td", { class: "muted" }, t.by_hand ? "Set by you " : t.why || "Not tried yet", t.by_hand && h("button", { class: "small", onclick: act(() => api("POST", "/api/tuning/set", { model: m.model }), "Back to the usual: trials may change it again") }, "Let the bench decide")),
      h("td", {}, !open && [h("button", { class: "small", onclick: act(() => api("POST", "/api/tuning/trial", { model: m.model, now: now.checked }), (x) => "Trial queued: " + x.trial.variants.length + " bench rounds" + (now.checked ? ", starting when the PC is free" : ", tonight")) }, "Try on the bench"),
        h("label", { class: "row muted", style: "gap:4px" }, now, "now")]));
  };
  return h("div", { class: "card tuning" },
    h("h2", { style: "margin:0" }, "How each model is asked", tuningInfo()),
    h("p", { class: "muted small" }, "Sampling settings, and for models that think, whether their thinking goes back with their earlier turns within a task. A trial runs the bench once per way of asking (" + r.active + " tasks × " + r.repeats + " runs each), and the way that passes the most tasks wins. A tie keeps what it has; a setting you choose here is never changed by a trial."),
    open && h("div", { class: "row small", style: "gap:10px;margin-bottom:8px" },
      h("span", {}, "Trial for " + open.model + ": " + open.variants.filter((v) => v.batch).length + " of " + open.variants.length + " rounds started" + (open.now ? "" : " (they run at night)") + " · " + open.variants.map((v) => v.tuning.sampling + (v.tuning.keep_thinking ? "+thinking" : "") + (v.tuning.freehand ? "+freehand" : "") + (v.tuning.own_context ? "+own context" : "")).join(", ")),
      h("button", { class: "small danger", onclick: act(() => api("POST", "/api/tuning/stop", {}), "Trial stopped") }, "Stop trial")),
    last.map((t) => h("div", { class: "muted small" }, t.result + " (" + ago(t.finished_at) + ")")),
    freehandCloud(r.freehand || {}),
    r.models.length ? h("details", { "data-keep": "tuning-models" }, h("summary", {}, r.models.length + " models"),
      h("div", { class: "table-wrap" }, h("table", { class: "small" },
        h("tr", {}, h("th", {}, "Model"), h("th", {}, "Sampling", samplingInfo()), h("th", {}, "Thinking", thinkingInfo()), h("th", {}, "Window", windowInfo()), h("th", {}, "Freehand", freehandInfo()), h("th", {}, "Own context", ownContextInfo()), h("th", {}, "Why"), h("th", {}, "")),
        r.models.map(row)))) : empty("No models yet."));
}

// Your own finished work that would make good bench tasks.
function benchCandidates(b) {
  const c = b.candidates || [];
  if (!c.length) return "";
  return h("details", { "data-keep": "bench-candidates" },
    h("summary", {}, c.length + " of your recent tasks would make good bench tasks"),
    h("p", { class: "muted small" }, "Each one goes on the bench as the same ask, scored by your review model (7 or more passes)." + (b.settings.locked ? " The bench is locked, so they wait to join its next version." : "")),
    h("div", { class: "table-wrap" }, h("table", { class: "small" },
      c.map((x) => h("tr", {},
        h("td", {}, h("a", { href: "#/tasks/" + x.task_id }, "#" + x.task_id + " " + x.title)),
        h("td", { class: "muted" }, x.why + " · " + ago(x.finished_at)),
        h("td", {}, h("button", { class: "small", onclick: act(() => api("POST", "/api/tasks/" + x.task_id + "/bench", {}), "Added to the bench") }, "Add to bench")))))));
}

// ---------- Model scout ----------
// Once a month: new models from Ollama's library that fill the gaps, tried
// on the bench overnight, kept only if you say so (see scout.rs).

const SCOUT_STATE = { waiting: "waiting for tonight", downloading: "downloading", "on the bench": "on the bench", tried: "tried", failed: "failed", kept: "kept", removed: "removed", skipped: "skipped" };
async function scoutSection() {
  const r = await api("GET", "/api/scout");
  const s = r.scout;
  const on = h("input", { type: "checkbox", checked: s.on });
  on.addEventListener("change", act(() => api("POST", "/api/scout", { on: on.checked }), () => on.checked ? "The model scout looks once a month" : "Model scout off"));
  const when = (t) => new Date(t).toLocaleDateString([], { day: "numeric", month: "short", year: "numeric" });
  const busy = s.trials.some((t) => ["waiting", "downloading", "on the bench"].includes(t.state));
  return h("div", { class: "card scout" },
    h("div", { class: "row spread" },
      h("h2", { style: "margin:0" }, "Model scout"),
      h("label", { class: "row small", style: "gap:6px" }, on, "Look every " + s.every_days + " days")),
    h("p", { class: "muted small" }, "Once a month the scout reads the newest models with tools in Ollama's library, picks up to " + s.try_at_most + " that fit your GPU (" + s.max_gb + " GB at most) and fill the gaps on the variety map, then downloads each and runs the bench on it between your trial hours while you are away. When a test ends it asks you in the Inbox, under Needs you, whether to Keep or Remove the model, with its score and a suggestion. A model stays on the PC until you answer."),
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
        h("td", {}, SCOUT_STATE[t.state] || t.state,
          t.state === "waiting" && (r.installed || []).includes(t.model) ? h("div", { class: "muted" }, "Already on your PC: no download, only the bench") : "",
          t.state === "downloading" && t.progress !== undefined && t.progress !== null
          ? h("div", { class: "bar light", style: "margin-top:4px;min-width:80px" }, h("div", { style: "width:" + t.progress + "%" })) : ""),
        h("td", {}, r.verdicts[i] || "", r.advice && r.advice[i] ? h("div", { class: "muted" }, r.advice[i]) : ""),
        h("td", {}, t.state === "waiting" && h("span", { class: "row", style: "gap:6px" },
          h("button", { class: "small primary", onclick: act(() => api("POST", "/api/scout/try", { model: t.model }), (r.installed || []).includes(t.model) ? t.model + " is on the PC already: the bench starts now" : "Downloading " + t.model + " now; the bench runs when it is in") }, (r.installed || []).includes(t.model) ? "Bench now" : "Try now"),
          h("button", { class: "small", onclick: act(() => api("POST", "/api/scout/skip", { model: t.model }), t.model + " skipped") }, "Skip")),
          (t.state === "tried" || t.state === "failed") && h("span", { class: "row", style: "gap:6px" },
          h("button", { class: "small primary", onclick: act(() => api("POST", "/api/scout/decide", { model: t.model, keep: true }), t.model + " kept") }, "Keep"),
          h("button", { class: "small danger", onclick: act(() => api("POST", "/api/scout/decide", { model: t.model, keep: false }), t.model + " removed from the PC") }, "Remove"))))))) : "",
    scoutAddBox(s),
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

// Try a model you name: from Ollama's library or a GGUF on Hugging Face.
function scoutAddBox(s) {
  const name = h("input", { type: "text", placeholder: "qwen3:8b or hf.co/unsloth/Some-Model-GGUF:UD-Q4_K_XL", style: "flex:1;min-width:220px", "aria-label": "Model to try" });
  const add = act(async () => {
    const r = await api("POST", "/api/scout/add", { model: name.value });
    name.value = "";
    return r;
  }, (r) => r.trial.model + " added: it is tested with the scout's next night run, or press Try now");
  name.addEventListener("keydown", (e) => { if (e.key === "Enter") add(); });
  return h("div", { style: "margin-top:10px" },
    h("div", { class: "row", style: "gap:6px" }, name, h("button", { onclick: add }, "Try this model")),
    h("div", { class: "muted small", style: "margin-top:4px" },
      "Type the name as ollama pull takes it. For a Hugging Face GGUF, copy the repo and pick a file size: the scout's own picks stay under " + s.max_gb +
      " GB, but a model you name is tried at any size, so pick one that fits your GPU's memory with room left for the conversation."));
}
