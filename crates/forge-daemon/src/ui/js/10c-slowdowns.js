// ---------- This PC › Slowdowns: stutters and strain you felt ----------

// Moments the PC didn't run well for you: stutters and freezes in the
// program in front (frame times from PresentMon) and strain (CPU flat out,
// RAM or VRAM full, a hot GPU). Each says what was busy and what Forge did.
// See forge-core/src/slowdown/ and worker/slowdowns.rs.
const SLOW_RANGES = [[1, "Today"], [7, "7 days"], [30, "30 days"], [90, "90 days"]];
let slowDays = Number(readStore("forge-slow-days")) || 7;
const SLOW_KIND = { stutter: "Stutter", freeze: "Freeze", cpu: "CPU flat out", ram: "RAM nearly full", vram: "GPU memory full", heat: "GPU hot" };
const SLOW_MODES = [["act", "Step aside and pause my apps", "When Forge's own work or an app it looks after was busy, Forge steps aside and pauses those apps for a while, then checks the hitches stopped."],
  ["tell", "Only tell me", "Forge keeps it here and in the notification history, and changes nothing."],
  ["quiet", "Just keep a record", "Kept on this page only."]];

function slowWhen(iso) {
  return new Date(iso).toLocaleString([], { weekday: "short", day: "numeric", month: "short", hour: "numeric", minute: "2-digit" });
}

// The setup card: what PresentMon needs, with the one button that does it.
function slowSetup(d) {
  const f = d.frames || {};
  const btn = (label, path, done) => h("button", { class: "small primary", onclick: act(async () => {
    const r = await api("POST", path);
    if (r.ok === false) throw new Error(r.note);
    return r;
  }, done) }, label);
  const steps = {
    missing: btn("Get PresentMon", "/api/slowdowns/presentmon", (r) => "PresentMon " + (r.version || "") + " downloaded"),
    needs_permission: btn("Allow", "/api/slowdowns/allow", (r) => r.note),
  };
  const good = f.state === "watching";
  const cls = good ? "card" : ["failed", "needs_permission", "missing", "sign_in_again"].includes(f.state) ? "card attention" : "card";
  return h("div", { class: cls },
    h("h3", { style: "margin-top:0" }, "Watching frames"),
    h("p", { style: "margin:0 0 6px" }, h("b", {}, good ? "On. " : ""), f.note || "Starting…"),
    steps[f.state] || "",
    h("p", { class: "muted small" }, "Frame times come from PresentMon, Intel's free, open-source frame timer (",
      h("a", { href: d.presentmon_home, target: "_blank", rel: "noopener" }, "GitHub"),
      "). It runs at low priority and only while you're at the PC" + (f.version ? "; version " + f.version : "") + ". Without it, Forge still watches for strain: CPU, RAM, GPU memory and heat."),
    h("label", { class: "small" }, h("input", { type: "checkbox", checked: d.frames_on, onchange: act((ev) => api("POST", "/api/slowdowns/settings", { frames: !d.frames_on }), d.frames_on ? "Stopped watching frames" : "Watching frames") }), " Watch frames for stutters"));
}

function slowMode(d) {
  return h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, "What Forge does about a slowdown"),
    SLOW_MODES.map(([k, label, words]) => h("div", { style: "margin:6px 0" },
      h("label", {}, h("input", { type: "radio", name: "slow-mode", checked: d.mode === k, onchange: act(() => api("POST", "/api/slowdowns/settings", { mode: k }), label) }), " ", h("b", {}, label)),
      h("div", { class: "muted small", style: "margin-left:22px" }, words))),
    h("p", { class: "muted small" }, "Forge steps aside for " + d.react_minutes + " minutes after the last slowdown it was part of; apps it paused carry on 5 minutes after that. Notifications pop up only when Forge did something; the rest wait in the bell's history."));
}

// Right now: the slowdown going on, Forge stepping aside, programs drawing.
function slowNow(d) {
  const bits = [];
  if (d.now) bits.push(h("div", { class: "card attention" }, h("b", {}, "Going on now: "), d.now.words + ". ", d.now.blame && d.now.blame.summary ? d.now.blame.summary : ""));
  if (d.aside_until || d.pause_until) {
    bits.push(h("div", { class: "card attention row spread" },
      h("div", {}, d.aside_until ? h("div", {}, h("b", {}, "Forge is stepping aside: "), d.aside_until.why + ", until " + new Date(d.aside_until.until).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }) + ".") : "",
        d.pause_until ? h("div", {}, h("b", {}, "Your apps are paused: "), d.pause_until.why + ".") : ""),
      h("button", { class: "small", onclick: act(() => api("POST", "/api/slowdowns/carry-on"), "Carrying on") }, "Carry on now")));
  }
  const live = d.live || [];
  bits.push(h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, "How each program draws now"),
    live.length ? h("table", { class: "small" },
      h("thead", {}, h("tr", {}, h("th", {}, "Program"), h("th", {}, "Frames a second"), h("th", {}, "1% low"), h("th", {}, "Hitches, last minute"))),
      h("tbody", {}, live.map((a) => h("tr", {},
        h("td", {}, a.app.replace(/\.exe$/i, ""), a.front ? h("span", { class: "pill done", style: "margin-left:6px" }, "in front") : ""),
        h("td", {}, a.fps.toFixed(0)),
        h("td", {}, a.low_fps.toFixed(0)),
        h("td", { class: a.hitches_last_minute ? "bad-text" : "" }, String(a.hitches_last_minute))))))
      : h("p", { class: "muted small", style: "margin:0" }, d.frames && d.frames.state === "watching" ? "Nothing is drawing smoothly right now (a still desktop draws few frames, and that's fine)." : "Shows once Forge watches frames.")));
  return bits;
}

// Slowdowns a day: stutters and freezes, then strain.
function slowChart(daily) {
  const W = 720, H = 120, padB = 18, n = daily.length;
  if (!n) return "";
  const rows = daily.slice().reverse();
  const max = Math.max(1, ...rows.map(([, a, b]) => a + b));
  const bw = W / n;
  const bars = [];
  rows.forEach(([day, a, b], i) => {
    const ha = (H - padB - 6) * a / max, hb = (H - padB - 6) * b / max;
    const x = (i * bw + 0.5).toFixed(1), w = Math.max(1, bw - 2).toFixed(1);
    const label = winDay(day) + ": " + a + " stutters, " + b + " strain";
    if (a) bars.push(svgEl("rect", { x, y: (H - padB - ha).toFixed(1), width: w, height: ha.toFixed(1), fill: "#c0392b" }, svgEl("title", {}, label)));
    if (b) bars.push(svgEl("rect", { x, y: (H - padB - ha - hb).toFixed(1), width: w, height: hb.toFixed(1), fill: "#d9822b" }, svgEl("title", {}, label)));
  });
  const every = Math.max(1, Math.ceil(n / 8));
  const labels = rows.map(([day], i) => i % every === 0 ? svgEl("text", { x: (i * bw + bw / 2).toFixed(1), y: H - 4, "text-anchor": "middle", class: "win-axis" }, winDay(day)) : null);
  return h("div", {},
    svgEl("svg", { class: "win-chart", viewBox: "0 0 " + W + " " + H, role: "img", "aria-label": "Slowdowns a day" },
      svgEl("line", { x1: 0, x2: W, y1: H - padB, y2: H - padB, class: "win-base" }), bars, labels),
    h("div", { class: "legend" }, h("span", { class: "who" }, h("i", { style: "background:#c0392b" }), "Stutters and freezes"), h("span", { class: "who" }, h("i", { style: "background:#d9822b" }), "Strain")));
}

function slowCard(s) {
  const b = s.blame || {};
  const helped = s.helped === true ? h("span", { class: "pill done" }, "helped") : s.helped === false ? h("span", { class: "pill failed" }, "still stuttered") : "";
  const secs = Math.max(1, Math.round((new Date(s.ended) - new Date(s.at)) / 1000));
  return h("div", { class: "card" },
    h("div", { class: "row spread" },
      h("div", {}, h("span", { class: "pill " + (s.kind === "freeze" || s.kind === "stutter" ? "failed" : "waiting") }, SLOW_KIND[s.kind] || s.kind), " ", h("b", {}, s.app ? s.app.replace(/\.exe$/i, "") : "")),
      h("span", { class: "muted small" }, slowWhen(s.at) + " · " + (secs < 90 ? secs + " s" : Math.round(secs / 60) + " min"))),
    h("div", { style: "margin-top:4px" }, s.words + "."),
    h("div", { class: "small", style: "margin-top:4px" }, b.summary || ""),
    s.reaction ? h("div", { class: "small", style: "margin-top:4px" }, h("b", {}, "Forge: "), s.reaction + ". ", helped,
      s.hitches_after != null && (s.kind === "stutter" || s.kind === "freeze") ? h("span", { class: "muted" }, " " + (s.hitches_after === 1 ? "1 hitch" : s.hitches_after + " hitches") + " after that") : "") : "");
}

async function slowdownsPage() {
  const d = await api("GET", "/api/slowdowns?days=" + slowDays);
  const s = d.summary;
  const chips = h("div", { class: "chip-row", style: "margin-top:0" },
    SLOW_RANGES.map(([k, label]) => h("button", { class: "small" + (k === slowDays ? " primary" : ""), onclick: () => { slowDays = k; writeStore("forge-slow-days", String(k)); render(); } }, label)));
  const verdict = !s.total ? "No slowdowns while you were at the PC in this range."
    : plural(s.total, "slowdown") + ": " + s.stutters + " stutters or freezes, " + s.strain + " times the PC was strained. "
      + (s.with_forge ? "Forge's own work was part of " + s.with_forge + (s.reacted ? "; Forge reacted " + plural(s.reacted, "time") + (s.helped ? " and the hitches stopped " + plural(s.helped, "time") : "") : "") + "." : "Forge's own work wasn't part of any.");
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", { style: "margin:0" }, "Slowdowns"), chips),
    h("p", { class: "muted" }, "Moments your PC didn't run well for you: stutters and freezes in the program in front, and strain that makes everything slow (the CPU flat out, RAM or the GPU's memory full, a hot GPU). Each one says what was busy at the time, and what Forge did about it. Only counted while you're at the PC."),
    !d.windows ? h("div", { class: "card attention" }, "Frame times are read on Windows only. Strain is still watched here.") : "",
    slowNow(d),
    h("div", { class: "card", style: "margin-top:12px" }, h("h3", { style: "margin-top:0" }, "Slowdowns lately"), h("p", { style: "margin-top:0" }, verdict), slowChart(s.daily)),
    s.suggest_step_aside.length ? h("div", { class: "card attention" },
      h("b", {}, "Worth stepping aside for: "), "these programs slowed down more than once while Forge was working. Forge can always step aside while they run.",
      h("div", { class: "chip-row" }, s.suggest_step_aside.map((n) => h("button", { class: "small primary", onclick: act(() => api("POST", "/api/slowdowns/step-aside", { app: n }), "Forge steps aside for " + n + " from now on") }, "Always step aside for " + n)))) : "",
    s.by_app.length || s.causes.length ? h("div", { class: "grid ai-two", style: "margin-top:12px" },
      h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "Programs that slowed down"),
        s.by_app.length ? h("ul", { class: "small", style: "margin:0;padding-left:18px" }, s.by_app.map(([n, c, f]) => h("li", {}, h("b", {}, n), ": " + c + (f ? " (" + f + " with Forge at work)" : "")))) : h("p", { class: "muted small" }, "Only strain, no program in front.")),
      h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "What was busy most often"),
        s.causes.length ? h("ul", { class: "small", style: "margin:0;padding-left:18px" }, s.causes.map(([n, c]) => h("li", {}, h("b", {}, n), ": " + plural(c, "time")))) : h("p", { class: "muted small" }, "Nothing stood out."))) : "",
    h("h2", {}, "Each slowdown", h("span", { class: "muted" }, " " + d.list.length)),
    d.list.length ? d.list.map(slowCard) : empty("None in this range."),
    h("div", { class: "grid ai-two", style: "margin-top:12px" }, slowSetup(d), slowMode(d)));
}
