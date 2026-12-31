// ---------- This PC › What's wrong ----------

// Say what's wrong or click a part of the PC: Forge runs its read-only
// checks for that problem, names the likely cause with the evidence, and
// offers a fix where it has one. A fix checks again first, runs once, and
// reads the result back from Windows. See trouble_api.rs and
// forge-core/src/pccare/trouble/.

const TR_STATE = { problem: ["Problem", "var(--bad)", "failed"], look: ["Worth a look", "var(--warn)", "waiting"], unknown: ["Couldn't check", "var(--muted)", "paused"], ok: ["Fine", "var(--ok)", "done"] };
const TR_OUTCOME = { fixed: "done", no_change: "waiting", failed: "failed", stopped: "paused", unsure: "failed", pending: "running", locked: "paused" };
// Ctrl+K's "Check: …" actions: [problem, title, words to match].
const TR_JUMP = [["no_sound", "No sound", "sound audio speakers headphones"], ["mic", "Microphone not working", "mic microphone"], ["camera", "Camera not working", "camera webcam"],
  ["no_internet", "No internet", "internet network offline dns"], ["wifi", "Wi-Fi drops or is slow", "wifi wi-fi wireless signal"], ["printer", "Printer offline or not printing", "printer print"],
  ["slow_pc", "PC is slow", "slow lag freezing"], ["disk_full", "Drive is full", "disk space storage full"], ["update", "Windows Update fails", "windows update"],
  ["crashes", "A program keeps crashing", "crash crashing"], ["gpu", "Black screen or driver crashes", "black screen gpu driver blue screen"], ["usb", "USB device not working", "usb keyboard mouse controller"],
  ["bluetooth", "Bluetooth not working", "bluetooth earbuds pair"], ["devices", "A device has a problem", "device manager code"], ["game_stutter", "Games stutter", "stutter fps games"], ["slow_start", "PC is slow to start", "startup boot"]];
let trBusy = null;     // the problem being looked into now
let trArmed = null;    // a fix that needs a second press
let trAuto = null;     // the route's problem, looked into once
let trCodes = null;    // the last codes explained

function trDot(state) {
  return h("span", { class: "pc-dot", style: "background:" + (TR_STATE[state] || TR_STATE.unknown)[1], "aria-hidden": "true" });
}
function trPill(state) {
  const s = TR_STATE[state] || TR_STATE.unknown;
  return h("span", { class: "pill " + s[2] }, s[0]);
}

// Look into a problem by id or by words, then show it.
async function trRun(body) {
  trBusy = body.problem || body.text || "…";
  trArmed = null;
  render();
  try {
    const r = await api("POST", "/api/pc/trouble/run", body);
    if (!r.matched) toast(r.note, true);
    else if (r.others && r.others.length) trOthers = r.others;
    else trOthers = [];
  } catch (e) { handleError(e); }
  trBusy = null;
  render();
}
let trOthers = [];

function trAsk() {
  const input = h("input", { type: "text", "data-keep": "trouble-q", placeholder: "What's wrong? e.g. no sound, printer offline, Wi-Fi keeps dropping", "aria-label": "What's wrong", style: "flex:1;min-width:240px",
    onkeydown: (e) => { if (e.key === "Enter" && input.value.trim()) { e.preventDefault(); trRun({ text: input.value.trim(), by: "words" }); } } });
  return h("div", { class: "row", style: "gap:8px;flex-wrap:wrap" }, input,
    h("button", { class: "primary", disabled: trBusy ? true : null, onclick: () => { if (input.value.trim()) trRun({ text: input.value.trim(), by: "words" }); } }, trBusy ? "Checking…" : "Look into it"));
}

// The PC picture: each part checks its problem; its dot is the last result.
function trPicture(parts) {
  const by = Object.fromEntries(parts.map((p) => [p.part, p]));
  const dot = (part, x, y) => {
    const l = by[part] && by[part].last;
    return svgEl("circle", { cx: x, cy: y, r: 6, fill: l ? (TR_STATE[l.state] || TR_STATE.unknown)[1] : "var(--track)", stroke: "var(--panel)", "stroke-width": 2 });
  };
  const shape = (tag, attrs) => svgEl(tag, Object.assign({ class: "pc-shape", fill: "var(--panel-2)", stroke: "var(--muted)", "stroke-width": 2 }, attrs));
  const part = (name, x, y, dx, dy, ...shapes) => {
    const p = by[name];
    if (!p) return "";
    const label = p.label + (p.last ? ": " + (TR_STATE[p.last.state] || TR_STATE.unknown)[0].toLowerCase() + ", " + ago(p.last.at) : ": not checked yet");
    const g = svgEl("g", { class: "pc-part", tabindex: 0, role: "button", "aria-label": "Check " + label },
      svgEl("title", {}, "Check " + label), shapes, dot(name, dx, dy),
      svgEl("text", { x, y, "text-anchor": "middle", class: "pc-label" }, p.label));
    const go = () => { useNote("press", "PC picture: " + name, "page"); trRun({ problem: p.problem, by: "picture" }); };
    g.addEventListener("click", go);
    g.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); go(); } });
    return g;
  };
  return svgEl("svg", { viewBox: "0 0 720 300", class: "pc-pic", role: "group", "aria-label": "Your PC: click a part to check it" },
    part("network", 55, 128, 92, 40,
      shape("rect", { x: 20, y: 70, width: 70, height: 36, rx: 6 }),
      shape("line", { x1: 34, y1: 70, x2: 28, y2: 46 }), shape("line", { x1: 76, y1: 70, x2: 82, y2: 46 }),
      svgEl("path", { d: "M40 92 h30", stroke: "var(--muted)", "stroke-width": 3, "stroke-linecap": "round" })),
    part("speakers", 130, 232, 152, 78,
      shape("rect", { x: 108, y: 84, width: 44, height: 124, rx: 8 }),
      shape("circle", { cx: 130, cy: 112, r: 11 }), shape("circle", { cx: 130, cy: 168, r: 18 })),
    part("mic", 55, 262, 74, 176,
      shape("rect", { x: 46, y: 176, width: 18, height: 34, rx: 9 }),
      svgEl("path", { class: "pc-shape", d: "M40 200 a15 15 0 0 0 30 0 M55 215 v18 M44 236 h22", fill: "none", stroke: "var(--muted)", "stroke-width": 2 })),
    part("screen", 300, 205, 412, 24,
      shape("rect", { x: 186, y: 24, width: 228, height: 146, rx: 8 }),
      shape("rect", { x: 284, y: 170, width: 32, height: 16 }), shape("rect", { x: 258, y: 186, width: 84, height: 0.5 })),
    part("camera", 300, 15, 312, 6, shape("circle", { cx: 300, cy: 31, r: 4.5 })),
    part("windows", 240, 112, 270, 46,
      shape("rect", { x: 218, y: 50, width: 21, height: 21 }), shape("rect", { x: 242, y: 50, width: 21, height: 21 }),
      shape("rect", { x: 218, y: 74, width: 21, height: 21 }), shape("rect", { x: 242, y: 74, width: 21, height: 21 })),
    part("apps", 342, 132, 392, 46,
      shape("rect", { x: 296, y: 50, width: 96, height: 62, rx: 4 }), shape("line", { x1: 296, y1: 62, x2: 392, y2: 62 })),
    part("usb", 290, 286, 400, 218,
      shape("rect", { x: 190, y: 222, width: 200, height: 44, rx: 6 }),
      svgEl("path", { d: "M204 236 h172 M204 250 h172", stroke: "var(--muted)", "stroke-width": 1, "stroke-dasharray": "6 4" }),
      shape("ellipse", { cx: 418, cy: 246, rx: 14, ry: 20 })),
    part("tower", 505, 270, 562, 30,
      shape("rect", { x: 450, y: 30, width: 110, height: 226, rx: 8 }),
      shape("circle", { cx: 505, cy: 58, r: 7 })),
    part("drive", 505, 228, 548, 180, shape("rect", { x: 468, y: 184, width: 74, height: 26, rx: 3 })),
    part("bluetooth", 625, 92, 646, 30,
      svgEl("path", { class: "pc-shape", d: "M616 44 l18 16 -9 8 v-36 l9 8 -18 16", fill: "none", stroke: "var(--muted)", "stroke-width": 2.5, "stroke-linejoin": "round" }),
      shape("circle", { cx: 625, cy: 56, r: 22, fill: "none" })),
    part("printer", 640, 286, 690, 168,
      shape("rect", { x: 596, y: 196, width: 92, height: 50, rx: 6 }), shape("rect", { x: 612, y: 172, width: 60, height: 24 }),
      shape("rect", { x: 612, y: 238, width: 60, height: 22 })));
}

// One piece of evidence, with its fix or link.
function trEvidence(e, couldFix) {
  const r = e.repair && trRepairs[e.repair];
  const armed = trArmed === e.key;
  const fixBtn = r && couldFix && e.state !== "ok" ? h("button", {
    class: "small primary", title: r.what + (r.admin ? " Windows asks you to OK it." : ""),
    onclick: act(async () => {
      if (r.disruptive && !armed) { trArmed = e.key; return null; }
      trArmed = null;
      const res = await api("POST", "/api/pc/trouble/fix", { key: e.key });
      return res;
    }, (res) => res ? res.words + ": " + res.note : "Press again to run it") }, armed ? "Press again: " + r.label : r.label) : "";
  const link = e.link ? (e.link.href.startsWith("#") ? h("a", { class: "button small", href: e.link.href }, e.link.label)
    : h("button", { class: "small", onclick: act(() => api("POST", "/api/pc/trouble/open", { href: e.link.href }), "Opened") }, e.link.label)) : "";
  return h("div", { class: "pc-row" }, trDot(e.state),
    h("div", { class: "pc-text" },
      h("b", {}, e.title),
      e.words ? h("div", { class: "muted small" }, e.words) : "",
      (e.codes || []).length ? h("div", { class: "small" }, e.codes.map((c) => h("span", { class: "pill", style: "margin:4px 6px 0 0", title: c.meaning + (c.try_this ? " Try: " + c.try_this : "") }, c.code + (c.name ? " " + c.name : "")))) : "",
      (e.lines || []).length ? h("details", { class: "small" }, h("summary", { class: "muted" }, plural(e.lines.length, "name")), h("ul", {}, e.lines.map((l) => h("li", {}, l)))) : "",
      r && e.state !== "ok" ? h("div", { class: "muted small" }, r.what + (r.admin ? " Windows asks you to OK it." : "") + (r.disruptive ? " " + r.disruptive : "")) : ""),
    h("div", { class: "pc-buttons" }, fixBtn, link));
}
let trRepairs = {};

function trDiagnosis(d) {
  const when = d.at ? "Checked " + ago(d.at) : "";
  const fresh = d.at && Date.now() - new Date(d.at).getTime() < 30 * 60 * 1000;
  return h("div", { class: "card", style: "margin-top:12px" },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, d.title), h("span", {}, trPill(d.checks.reduce((w, c) => (["problem", "look", "unknown", "ok"].indexOf(c.state) < ["problem", "look", "unknown", "ok"].indexOf(w) ? c.state : w), "ok")))),
    h("p", { class: "muted small", style: "margin:4px 0 8px" }, when + (d.picked_by ? " · picked by " + d.picked_by : "") + (d.asked ? " · you said \u201c" + d.asked + "\u201d" : "")),
    d.cause ? h("div", { class: "card attention", style: "margin:0 0 10px" }, h("b", {}, "Likely cause: "), d.cause)
      : h("div", { class: "card", style: "margin:0 0 10px" }, h("b", {}, "No cause found. "), "Every check that ran reads fine" + (d.unknown.length ? ", but Forge couldn't check everything (below)." : ".")),
    trOthers.length ? h("p", { class: "small" }, "Or did you mean: ", trOthers.map((o) => h("button", { class: "small", style: "margin-right:6px", onclick: () => trRun({ problem: o.id, by: "chip" }) }, o.title))) : "",
    !fresh ? h("p", { class: "muted small" }, "This was a while ago: look into it again before fixing anything. Fixes check again first anyway.") : "",
    d.checks.map((c) => h("div", { style: "margin-top:12px" },
      h("div", { class: "row spread" }, h("b", {}, c.title), h("span", { class: "muted small" }, trPill(c.state), " " + (c.ms / 1000).toFixed(1) + " s")),
      h("div", { class: "muted small" }, c.reads),
      c.couldnt ? h("div", { class: "pc-row" }, trDot("unknown"), h("div", { class: "pc-text" }, h("b", {}, "Couldn't check"), h("div", { class: "muted small" }, c.couldnt + " Forge doesn't count this as fine."))) : "",
      c.evidence.map((e) => trEvidence(e, true)),
      c.raw ? h("details", { class: "small", "data-deep-open": "" }, h("summary", { class: "muted" }, "Raw output"), h("pre", { class: "small", style: "white-space:pre-wrap;max-height:240px;overflow:auto" }, c.raw)) : "")),
    d.more.length ? h("div", { style: "margin-top:12px" }, h("b", {}, "Also worth trying"), h("ul", { class: "small" }, d.more.map((m) => h("li", {}, m)))) : "",
    h("div", { class: "row", style: "gap:8px;margin-top:12px" },
      h("button", { class: "small", onclick: () => trRun({ problem: d.problem, by: "chip" }) }, "Check again"),
      h("button", { class: "small", onclick: act(async () => { const r = await api("GET", "/api/pc/trouble/report"); await copyText(r.markdown); return r; }) }, "Copy report"),
      h("button", { class: "small", onclick: act(() => api("POST", "/api/pc/trouble/report"), (r) => "Saved as " + r.path) }, "Save report")));
}

function trCodeBox() {
  const input = h("input", { type: "text", "data-keep": "trouble-code", placeholder: "0x80070005, -1073741819, 1603, Code 43, stop 0x116…", "aria-label": "Error code", style: "flex:1;min-width:200px" });
  const go = async () => {
    if (!input.value.trim()) return;
    try { trCodes = (await api("GET", "/api/pc/code?q=" + encodeURIComponent(input.value.trim()))).codes; } catch (e) { handleError(e); }
    render();
  };
  input.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); go(); } });
  return h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "Explain a code"),
    h("p", { class: "muted small" }, "Paste an error code, or a whole message with codes in it. Forge explains the common ones from its own list, and asks Windows' own message table on this PC for the rest. Nothing leaves the PC."),
    h("div", { class: "row", style: "gap:8px" }, input, h("button", { class: "small", onclick: go }, "Explain")),
    trCodes ? (trCodes.length ? trCodes.map((c) => h("div", { class: "pc-row" }, h("div", { class: "pc-text" },
      h("b", {}, c.code + (c.name ? " · " + c.name : "")), h("div", { class: "small" }, c.meaning),
      c.try_this ? h("div", { class: "muted small" }, "Try: " + c.try_this) : "",
      c.source === "windows" ? h("div", { class: "muted small" }, "Windows' own message on this PC.") : "")))
      : h("p", { class: "muted small" }, "No code found in that.")) : "");
}

function trFixLog(fixes) {
  return h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "Fixes Forge ran"),
    h("p", { class: "muted small" }, "Every fix you pressed, here and on Overview. Forge checks again just before (and doesn't run it if things changed), runs it once, then reads the result back from Windows. A fix that ended Not sure waits until you press Clear."),
    fixes.length ? h("table", { class: "small pc-table" },
      h("thead", {}, h("tr", {}, h("th", {}, "When"), h("th", {}, "Fix"), h("th", {}, "Result"), h("th", {}, ""))),
      h("tbody", {}, fixes.map((f) => h("tr", {},
        h("td", {}, pcWhen(f.at)),
        h("td", {}, h("b", {}, f.label), h("div", { class: "muted" }, f.before + (f.source === "checkup" ? " (Overview)" : "")),
          f.command ? h("details", {}, h("summary", { class: "muted" }, f.admin ? "Ran as administrator" : "Ran as you"), h("code", { style: "white-space:pre-wrap" }, f.command)) : ""),
        h("td", {}, h("span", { class: "pill " + (TR_OUTCOME[f.outcome] || "") }, f.words), f.note ? h("div", { class: "muted" }, f.note) : "", f.after ? h("div", { class: "muted" }, "After: " + f.after) : ""),
        h("td", {}, f.locks ? h("button", { class: "small", title: "You looked, and the fix may run again", onclick: act(() => api("POST", "/api/pc/trouble/clear", { id: f.id }), "Cleared") }, "Clear") : "")))))
      : h("p", { class: "muted small" }, "None yet."));
}

function trKiller(k) {
  if (!k) return "";
  const state = k.added ? "Added to forge.toml: tasks get KillerBench's checks after Forge restarts (if it hasn't since)."
    : k.mcp ? "KillerMCP is on this PC but not one of Forge's MCP servers yet."
      : "KillerMCP isn't on this PC.";
  return h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "KillerBench's checks for tasks"),
    h("p", { class: "muted small" }, "KillerBench is a free, open-source Windows repair workbench with 49 read-only check areas. Its KillerMCP gives them to tasks as tools. Its repairs stay off unless you turn them on inside KillerBench, and Forge asks you before each call."),
    h("p", { class: "small" }, state, k.mcp && !k.bench ? " KillerMCP needs KillerBench itself too." : ""),
    k.added ? "" : k.mcp ? h("button", { class: "small primary", onclick: act(() => api("POST", "/api/pc/trouble/killer"), (r) => r.note) }, "Add to Forge")
      : h("p", { class: "small" }, "Install it with ", h("code", {}, "winget install killermcp"), " and KillerBench from ", h("a", { href: k.site, target: "_blank", rel: "noopener" }, "killerbench.net"), ", then come back here."));
}

async function troublePage(arg) {
  const d = await api("GET", "/api/pc/trouble");
  trRepairs = Object.fromEntries(d.repairs.map((r) => [r.id, r]));
  // A link to #/trouble/<problem> looks into it once.
  if (!arg) trAuto = null;
  if (arg && trAuto !== arg && !trBusy && d.problems.some((p) => p.id === arg)) {
    trAuto = arg;
    const recent = d.last && d.last.problem === arg && Date.now() - new Date(d.last.at).getTime() < 10 * 60 * 1000;
    if (!recent) setTimeout(() => trRun({ problem: arg, by: "chip" }), 0);
  }
  return h("div", {},
    h("h1", { style: "margin-top:0" }, "What's wrong?"),
    h("p", { class: "muted" }, "Say what's wrong, or click the part of the PC that's playing up. Forge runs read-only checks for it, names the likely cause with the evidence, and offers a fix where it has one. A fix runs only when you press it: Forge checks again first, runs it once, and reads the result back from Windows. Anything Forge couldn't check says so, and never counts as fine. Tasks can run the same checks (pc_check)."),
    !d.windows ? h("div", { class: "card attention" }, "The checks read Windows, so most run on Windows only. How busy the PC is works everywhere.") : "",
    h("div", { class: "card" }, trAsk(),
      h("div", { class: "chip-row" }, d.problems.map((p) => h("button", { class: "small", disabled: trBusy ? true : null, onclick: () => trRun({ problem: p.id, by: "chip" }) },
        p.last ? trDot(p.last.state) : "", " " + p.title))),
      h("div", { class: "pc-pic-box" }, trPicture(d.parts)),
      trBusy ? h("p", { class: "muted" }, "Checking… each check has a time limit, so this takes under a minute.") : ""),
    d.last ? trDiagnosis(d.last) : "",
    h("div", { class: "grid pc-two", style: "margin-top:12px" }, trCodeBox(), trKiller(d.killer)),
    h("div", { style: "margin-top:12px" }, trFixLog(d.fixes)),
    h("details", { class: "card", style: "margin-top:12px" }, h("summary", {}, "Every check Forge can run ", h("span", { class: "muted" }, String(d.checks.length))),
      h("table", { class: "small pc-table" }, h("tbody", {}, d.checks.map((c) => h("tr", {}, h("td", {}, h("b", {}, c.title)), h("td", { class: "muted" }, c.reads + (c.network ? " (contacts the internet)" : ""))))))));
}
