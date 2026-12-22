// ---------- answers you can follow and read ----------
//
// The step trail under an answer (what it did, in plain words), the live
// line while it works, the context ring, the thinking level picker, and
// the reader that shows an answer as a clean page.

// Each tool as plain words: the past verb for a row, the present for the
// live line, and the phrase it adds to the folded summary (one, many).
const TOOL_WORDS = {
  web_search: ["Searched the web", "Searching the web", "searched the web", "searched the web %n times", "query"],
  web_fetch: ["Read", "Reading a page", "read a page", "read %n pages", "url", "Reading %n pages"],
  use_browser: ["Used the browser on", "Using the browser", "used the browser", "used the browser %n times", "url"],
  screenshot_page: ["Took a picture of", "Taking a picture of a page", "took a picture of a page", "took %n pictures of pages", "url"],
  http_request: ["Called", "Calling a web API", "called a web API", "called web APIs %n times", "url"],
  read_file: ["Read", "Reading a file", "read a file", "read %n files", "path", "Reading %n files"],
  read_document: ["Read", "Reading a document", "read a document", "read %n documents", "path", "Reading %n documents"],
  look_at: ["Looked at", "Looking at a picture", "looked at a picture", "looked at %n pictures", "path"],
  list_dir: ["Looked in", "Looking in a folder", "looked in a folder", "looked in %n folders", "path"],
  search_files: ["Searched the files for", "Searching the files", "searched the files", "searched the files %n times", "pattern"],
  write_file: ["Wrote", "Writing a file", "wrote a file", "wrote %n files", "path", "Writing %n files"],
  replace_in_file: ["Changed", "Changing a file", "changed a file", "made %n changes to files", "path"],
  run_command: ["Ran", "Running a command", "ran a command", "ran %n commands", "command", "Running %n commands"],
  check_command: ["Checked", "Checking a command", "checked a command", "checked %n commands", "command"],
  run_saved: ["Ran the saved command", "Running a saved command", "ran a saved command", "ran %n saved commands", "name"],
  stop_command: ["Stopped", "Stopping a command", "stopped a command", "stopped %n commands", "id"],
  run_python: ["Ran Python", "Running Python", "ran Python", "ran Python %n times", "code"],
  run_script: ["Ran a script", "Running a script", "ran a script", "ran %n scripts", "code"],
  git: ["Used git:", "Using git", "used git", "used git %n times", "args"],
  get_repo: ["Fetched the repository", "Fetching a repository", "fetched a repository", "fetched %n repositories", "url"],
  recall: ["Looked up in memory", "Looking in memory", "looked in memory", "looked in memory %n times", "query"],
  remember: ["Saved to memory", "Saving to memory", "saved to memory", "saved %n facts to memory", "fact"],
  look_into: ["Asked a helper to look into", "A helper is looking into it", "asked a helper", "asked helpers %n times", "question", "Helpers looking into %n things"],
  use_specialist: ["Asked a specialist", "Asking a specialist", "asked a specialist", "asked specialists %n times", "task"],
  delegate: ["Handed part to", "Handing work to a helper", "handed work to a helper", "handed work to helpers %n times", "tool"],
  search_docs: ["Searched the docs for", "Searching the docs", "searched the docs", "searched the docs %n times", "query"],
  read_doc: ["Read the doc", "Reading a doc", "read a doc", "read %n docs", "ref"],
  generate_image: ["Made a picture of", "Making a picture", "made a picture", "made %n pictures", "prompt"],
};

// The argument that says what a call acted on. Tool args are kept cut to
// 200 characters, so they may not be whole JSON: read what is there.
function stepTarget(name, args) {
  const want = (TOOL_WORDS[name] || [])[4];
  const obj = args && typeof args === "object" ? args : parseArgs(args);
  const keys = [want, "query", "url", "path", "command", "pattern", "name", "code"].filter(Boolean);
  for (const k of keys) {
    if (obj && obj[k] != null && obj[k] !== "") return String(Array.isArray(obj[k]) ? obj[k].join(" ") : obj[k]);
    if (!obj) {
      const m = String(args || "").match(new RegExp('"' + k + '"\\s*:\\s*"((?:[^"\\\\]|\\\\.)*)'));
      if (m) return m[1].replace(/\\n/g, " ").replace(/\\"/g, '"');
    }
  }
  return "";
}

function parseArgs(args) {
  try { return JSON.parse(String(args || "")); } catch { return null; }
}

// One step as a row: { verb, target, link }.
function stepRow(call) {
  const w = TOOL_WORDS[call.name];
  const target = shortTarget(stepTarget(call.name, call.args));
  const raw = stepTarget(call.name, call.args);
  const link = /^https?:\/\//i.test(raw) ? raw : null;
  return { verb: w ? w[0] : "Used " + call.name, target, link, name: call.name };
}

function shortTarget(s) {
  s = String(s || "").replace(/\s+/g, " ").trim();
  const u = s.match(/^https?:\/\/(?:www\.)?([^/?#]+)([^?#]*)/i);
  if (u) s = u[1] + (u[2] && u[2] !== "/" ? u[2] : "");
  return s.length > 90 ? s.slice(0, 89) + "…" : s;
}

// The folded line: what it did, most first, e.g. "Searched the web, read
// 4 pages, ran 2 commands". Repeats of one tool are counted, in the order
// they first came.
function trailSummary(names) {
  const counts = new Map();
  for (const n of names || []) if (n && n !== "update_checklist") counts.set(n, (counts.get(n) || 0) + 1);
  const parts = [...counts].map(([n, c]) => {
    const w = TOOL_WORDS[n];
    if (!w) return c === 1 ? "used " + n : "used " + n + " " + c + " times";
    return c === 1 ? w[2] : w[3].replace("%n", c);
  });
  if (!parts.length) return "";
  const shown = parts.slice(0, 5);
  let s = shown.join(", ");
  if (parts.length > shown.length) s += " and " + (parts.length - shown.length) + " more";
  return s.charAt(0).toUpperCase() + s.slice(1);
}

// The live line while it works: the last thing it is doing, counting the
// same tool called in a row ("Reading 3 pages…").
function livePresent(names) {
  const list = (names || []).filter((n) => n && n !== "update_checklist");
  if (!list.length) return "";
  const last = list[list.length - 1];
  let run = 0;
  for (let i = list.length - 1; i >= 0 && list[i] === last; i--) run++;
  const w = TOOL_WORDS[last];
  if (!w) return "Working with " + last + "…";
  return (run > 1 && w[5] ? w[5].replace("%n", run) : w[1]) + "…";
}

// What it was thinking, from an answer that kept its <think> block.
// The answer without its <think> part, which the trail shows instead.
function withoutThought(body) {
  return String(body || "").replace(/<think>[\s\S]*?(<\/think>|$)/g, "").trim();
}

function thoughtOf(body) {
  const m = String(body || "").match(/<think>([\s\S]*?)(<\/think>|$)/);
  return m ? m[1].replace(/\s+/g, " ").trim() : "";
}

// The step trail under an answer: one folded line, opening into a row per
// step. In Deep it starts open and shows what it was thinking first.
function stepTrail(tools, body) {
  const calls = (tools || []).filter((c) => c && c.name !== "update_checklist");
  const thought = thoughtOf(body);
  if (!calls.length && !thought) return null;
  const summary = trailSummary(calls.map((c) => c.name)) || "Thought it through";
  const rows = calls.map((c) => {
    const r = stepRow(c);
    return h("li", { class: "trail-step" },
      h("span", { class: "trail-verb" }, r.verb),
      r.target ? (r.link ? h("a", { href: r.link, target: "_blank", rel: "noopener noreferrer" }, r.target) : h("span", { class: "trail-target" }, r.target)) : "",
      c.helper ? helperFolded(c.helper) : "",
      c.result ? h("details", { class: "trail-result" }, h("summary", { class: "muted" }, c.helper ? "Its report" : "What came back"), h("div", { class: "trail-out small" }, shortText(String(c.result), c.helper ? 1200 : 400))) : "");
  });
  return h("details", { class: "step-trail small", "data-deep-open": "1" },
    h("summary", { class: "muted" }, summary),
    h("ol", { class: "trail-rows" },
      thought && h("li", { class: "trail-step deep-only" }, h("span", { class: "trail-verb" }, "Thought"), h("span", { class: "trail-target" }, shortText(thought, 300))),
      rows));
}

// A helper's own steps, folded under the look_into that asked it: which
// model, how long, its calls and what each found. Its tokens are counted
// in the task's.
function helperWords(hp) {
  const n = (hp.calls || []).length;
  const secs = Math.round(hp.secs || 0);
  return [hp.model + (hp.backend ? " on " + hp.backend : ""), n === 1 ? "1 tool call" : n + " tool calls",
    secs >= 60 ? Math.round(secs / 60) + " min" : secs + " s", (hp.tokens || 0).toLocaleString() + " tokens",
    hp.cut_short ? "stopped at its limit" : ""].filter(Boolean).join(" · ");
}
function helperFolded(hp) {
  const calls = hp.calls || [];
  return h("details", { class: "trail-helper" },
    h("summary", { class: "muted" }, "How the helper looked: " + helperWords(hp)),
    calls.length ? h("ol", { class: "trail-rows" }, calls.map((c) => {
      const r = stepRow(c);
      return h("li", { class: "trail-step" }, h("span", { class: "trail-verb" }, r.verb),
        r.target ? h("span", { class: "trail-target" }, r.target) : "",
        c.result ? h("div", { class: "trail-out small muted" }, shortText(String(c.result), 240)) : "");
    })) : h("div", { class: "muted small" }, "It answered without looking anything up."));
}

// ---------- context ring ----------

// How full the model's context is: grey under 60%, amber from 60%, red
// from 75% (where Forge folds older steps into a summary).
function ringTone(pct) { return pct >= 75 ? "bad" : pct >= 60 ? "warn" : "ok"; }

function contextRing(used, window, what) {
  if (!used || !window) return null;
  const pct = Math.min(100, Math.round((100 * used) / window));
  const r = 7.5, len = 2 * Math.PI * r;
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("width", "20"); svg.setAttribute("height", "20"); svg.setAttribute("viewBox", "0 0 20 20"); svg.setAttribute("aria-hidden", "true");
  for (const [cls, dash] of [["ring-track", null], ["ring-fill", (Math.max(pct, 2) / 100) * len]]) {
    const c = document.createElementNS("http://www.w3.org/2000/svg", "circle");
    c.setAttribute("cx", "10"); c.setAttribute("cy", "10"); c.setAttribute("r", String(r)); c.setAttribute("class", cls);
    if (dash != null) { c.setAttribute("stroke-dasharray", dash.toFixed(1) + " " + len.toFixed(1)); c.setAttribute("transform", "rotate(-90 10 10)"); }
    svg.append(c);
  }
  const tip = compact(used) + " of " + compact(window) + " tokens of " + (what || "the model's") + " context in use (" + pct + "%). Forge folds older steps into a summary at about 75%, so the model keeps room to think.";
  return h("span", { class: "context-ring ring-" + ringTone(pct), title: tip, tabindex: "0", role: "img", "aria-label": "Context " + pct + "% full" },
    svg, h("span", {}, pct + "% of its memory"));
}

// The ring for a task: what it holds now while running, else how full its
// last run ended.
function taskRing(d) {
  const now = d.now && d.now.context;
  if (now && now[1]) return contextRing(now[0], now[1], "this run's");
  const f = d.context_fit;
  if (f && f.window && (f.used || []).length) return contextRing(f.used[f.used.length - 1], f.window, "the last run's");
  return null;
}

// ---------- thinking level ----------

const THINK_LEVELS = [
  ["", "Thinking: Forge decides", "A thinking model thinks hard on plans, checks and retries, and as it likes otherwise."],
  ["off", "Thinking: Off", "Answers straight away. Fastest."],
  ["low", "Thinking: Low", "A quick think before each step."],
  ["medium", "Thinking: Medium", "The model's usual amount."],
  ["high", "Thinking: High", "Longest. Uses more of its memory and time."],
];

function thinkSelect(value, attrs) {
  const s = select(THINK_LEVELS.map(([v, label]) => [v, label]), value || "", Object.assign({ title: "How hard a thinking model thinks. Only models that can think use this.", "aria-label": "Thinking level" }, attrs || {}));
  return s;
}

// The chip on a task page: changes apply from its next run.
function thinkPicker(t, d) {
  if (!d.can_think || t.backend === "you") return null;
  const s = thinkSelect(d.think, { class: "chip-select" });
  s.addEventListener("change", act(() => api("POST", `/api/tasks/${t.id}/think`, { level: s.value || null }),
    () => (s.value ? THINK_LEVELS.find((x) => x[0] === s.value)[1] : "Forge decides how hard it thinks") + " from its next run"));
  return s;
}

// ---------- read an answer as a clean page ----------

const READER_THEMES = { white: "White", sepia: "Sepia", grey: "Grey", black: "Black" };
const READER_FONTS = { serif: "Serif", sans: "Sans", mono: "Mono" };
function readerStored() {
  try { return JSON.parse(localStorage.getItem("forge-reader") || "{}") || {}; } catch { return {}; }
}
function readerPrefs() {
  const dark = window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches;
  const p = readerStored();
  return { theme: (dark ? p.dark : p.light) || (dark ? "black" : "sepia"), font: p.font || "serif", size: p.size || 19, dark };
}
function saveReaderPrefs(x) {
  const p = readerStored();
  if (x.theme) p[x.dark ? "dark" : "light"] = x.theme;
  if (x.font) p.font = x.font;
  if (x.size) p.size = x.size;
  localStorage.setItem("forge-reader", JSON.stringify(p));
}

// The answer at `i` with the question that asked for it as the lede, and
// later questions and answers in the same conversation as sections.
function readerParts(conv, i) {
  let ask = "";
  for (let j = i; j >= 0; j--) if (conv[j].who === "you" && conv[j].body) { ask = conv[j].body; break; }
  const body = withoutThought(conv[i].body);
  return { ask, body, model: conv[i].run && conv[i].run.model, at: conv[i].at, sources: conv[i].run && conv[i].run.sources };
}

function closeReader() {
  document.getElementById("reader")?.remove();
  document.removeEventListener("keydown", readerKeys);
}
function readerKeys(e) { if (e.key === "Escape") closeReader(); }

function openReader(t, conv, i) {
  closeReader();
  const parts = readerParts(conv, i);
  const prefs = readerPrefs();
  const page = h("article", { class: "reader-page" });
  const overlay = h("div", { id: "reader", class: "reader", role: "dialog", "aria-label": "Reading: " + t.title });
  const summary = h("div", { class: "reader-summary" },
    h("button", { type: "button", class: "small", title: "A small local model writes two or three sentences; nothing leaves this PC unless your quick chat model is a cloud one",
      onclick: async (e) => {
        const btn = e.currentTarget;
        btn.disabled = true; btn.textContent = "Summarising…";
        try {
          const r = await api("POST", "/api/quick", { messages: [{ role: "user", content: "Summarise this answer in two or three plain sentences. Say what to do, if it says.\n\n" + parts.body.slice(0, 16000) }], think: "off" });
          refill(summary, h("div", { class: "reader-summary-head" }, h("b", {}, "Summary"), h("span", { class: "muted small" }, " written by " + r.model)), h("p", {}, r.answer));
        } catch (err) { btn.disabled = false; btn.textContent = "Summarise"; toast(err.message, true); }
      } }, "Summarise"));
  const draw = () => {
    overlay.className = "reader theme-" + prefs.theme + " font-" + prefs.font;
    page.style.fontSize = prefs.size + "px";
  };
  refill(page,
    h("h1", {}, t.title),
    parts.ask && parts.ask.trim() !== t.title.trim() ? h("p", { class: "reader-lede" }, shortText(parts.ask, 600)) : null,
    h("div", { class: "reader-meta" }, [parts.at && localTime(parts.at), parts.model, parts.sources && parts.sources.length ? parts.sources.length + " sources" : ""].filter(Boolean).join(" · ")),
    summary,
    h("div", { class: "reader-body" }, markdown(parts.body, null, t.workspace ? t.id : null, parts.sources)));
  const pick = (opts, cur, on) => h("div", { class: "row", style: "gap:6px;flex-wrap:wrap" }, Object.entries(opts).map(([k, label]) =>
    h("button", { type: "button", class: "small" + (k === cur ? " primary" : ""), "aria-pressed": k === cur ? "true" : "false", onclick: () => on(k) }, label)));
  const look = h("div", { class: "reader-look card" });
  const drawLook = () => refill(look,
    h("div", { class: "small" }, h("b", {}, "Page")), pick(READER_THEMES, prefs.theme, (k) => { prefs.theme = k; saveReaderPrefs({ theme: k, dark: prefs.dark }); draw(); drawLook(); }),
    h("div", { class: "small" }, h("b", {}, "Type")), pick(READER_FONTS, prefs.font, (k) => { prefs.font = k; saveReaderPrefs({ font: k }); draw(); drawLook(); }),
    h("div", { class: "row small", style: "gap:6px" }, h("b", {}, "Size"),
      h("button", { type: "button", class: "small", "aria-label": "Smaller", onclick: () => { prefs.size = Math.max(14, prefs.size - 1); saveReaderPrefs({ size: prefs.size }); draw(); } }, "A−"),
      h("button", { type: "button", class: "small", "aria-label": "Larger", onclick: () => { prefs.size = Math.min(28, prefs.size + 1); saveReaderPrefs({ size: prefs.size }); draw(); } }, "A+")),
    h("div", { class: "muted small" }, "Remembers one page for light mode and one for dark."));
  drawLook();
  look.hidden = true;
  const bar = h("div", { class: "reader-bar" },
    h("button", { type: "button", "aria-label": "Page and type", title: "Page and type", onclick: () => { look.hidden = !look.hidden; } }, "Aa"),
    h("button", { type: "button", onclick: () => navigator.clipboard.writeText(parts.body).then(() => toast("Copied")) }, "Copy"),
    h("button", { type: "button", "aria-label": "Close", title: "Close (Esc)", onclick: closeReader }, "✕"));
  overlay.append(h("div", { class: "reader-scroll" }, page), bar, look);
  overlay.addEventListener("click", (e) => { if (e.target === overlay || e.target.classList.contains("reader-scroll")) closeReader(); });
  draw();
  document.body.append(overlay);
  document.addEventListener("keydown", readerKeys);
  bar.querySelector("button").focus();
}
