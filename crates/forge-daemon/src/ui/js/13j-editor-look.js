// Code page: how it looks (themes, text size, Focus mode), what each run
// uses (RAM, CPU, GPU), and reading code on a paired phone.
//
// Themes are classes on the page; the colours are in style.css. Focus
// (Ctrl+Shift+Enter, Esc to leave) hides everything but the code and
// the Run button. A phone sees projects', epics' and scratch files, read
// only: nothing runs, saves or starts a helper from there.

const CODE_THEMES = [
  ["", "Forge (follows light or dark)"],
  ["paper", "Paper (light, warm)"],
  ["night", "Night (dark)"],
  ["contrast", "High contrast"],
];
const CODE_SIZES = [12, 13, 14, 15, 16, 18, 20];

function codeLook() {
  const theme = readStore("forge-code-theme") || "";
  const size = Number(readStore("forge-code-size")) || 14;
  return { theme: CODE_THEMES.some(([id]) => id === theme) ? theme : "", size: CODE_SIZES.includes(size) ? size : 14 };
}

// Put the picked look on the page.
function applyCodeLook(page) {
  const el = page || document.querySelector(".code-page");
  if (!el) return;
  const look = codeLook();
  for (const [id] of CODE_THEMES) if (id) el.classList.toggle("code-theme-" + id, look.theme === id);
  el.style.setProperty("--code-font", look.size + "px");
  for (const f of ed.files.values()) if (f.view) f.view.requestMeasure();
}

function lookSection() {
  const look = codeLook();
  return h("section", {}, h("h4", {}, "Look"),
    h("label", { class: "small" }, "Theme ",
      select(CODE_THEMES, look.theme, { class: "small", "aria-label": "Editor theme", onchange: (e) => { writeStore("forge-code-theme", e.target.value); applyCodeLook(); } })),
    h("div", { class: "row small", style: "gap:6px;margin-top:6px" }, "Text size",
      h("button", { type: "button", class: "small", "aria-label": "Smaller text", onclick: () => codeSize(-1) }, "A−"),
      h("span", { id: "code-size-now" }, look.size + " px"),
      h("button", { type: "button", class: "small", "aria-label": "Bigger text", onclick: () => codeSize(1) }, "A+")),
    h("p", { class: "muted small" }, "Ctrl+Shift+Enter: Focus, only the code. Esc leaves it."));
}

function codeSize(step) {
  const i = CODE_SIZES.indexOf(codeLook().size);
  const next = CODE_SIZES[Math.max(0, Math.min(CODE_SIZES.length - 1, i + step))];
  writeStore("forge-code-size", String(next));
  const el = document.getElementById("code-size-now");
  if (el) el.textContent = next + " px";
  applyCodeLook();
}

// ---------- Focus mode ----------

function codeFocusMode(on) {
  const want = on === undefined ? !document.body.classList.contains("code-zen") : on;
  document.body.classList.toggle("code-zen", want && location.hash.startsWith("#/editor"));
  for (const f of ed.files.values()) if (f.view) f.view.requestMeasure();
  drawCodeHead();
  const f = ed.files.get(ed.active);
  if (f) setTimeout(() => f.view.focus(), 0);
}

document.addEventListener("keydown", (e) => {
  if (!document.getElementById("code-head")) return;
  if (e.key === "Enter" && e.shiftKey && (e.ctrlKey || e.metaKey)) { e.preventDefault(); codeFocusMode(); }
  else if (e.key === "Escape" && document.body.classList.contains("code-zen") && !e.defaultPrevented) codeFocusMode(false);
});
window.addEventListener("hashchange", () => { if (!location.hash.startsWith("#/editor")) document.body.classList.remove("code-zen"); });

// ---------- what a run uses ----------

function fmtMb(mb) {
  if (mb === null || mb === undefined) return "";
  return mb >= 1024 ? (mb / 1024).toFixed(1) + " GB" : Math.round(mb) + " MB";
}

function fmtSecs(s) {
  s = Math.max(0, Math.round(s || 0));
  return s < 60 ? s + " s" : s < 3600 ? Math.floor(s / 60) + " min " + (s % 60) + " s" : Math.floor(s / 3600) + " h " + Math.floor((s % 3600) / 60) + " min";
}

// One line about a run: now while it runs, the most it used at the end.
function usageWords(u) {
  if (!u || u.none) return "";
  const p = u.peak || {};
  const took = u.finished_seconds ?? u.seconds;
  const parts = [u.ended ? "Last run took " + fmtSecs(took) : "Running for " + fmtSecs(u.seconds)];
  if (u.contained) parts.push("in a container (Forge sees the GPU only)");
  else if (u.now && !u.ended) parts.push("RAM " + fmtMb(u.now.ram_mb) + (p.ram_mb > u.now.ram_mb ? " (most " + fmtMb(p.ram_mb) + ")" : ""), "CPU " + Math.round(u.now.cpu_percent) + "%");
  else if (p.ram_mb) parts.push("RAM at most " + fmtMb(p.ram_mb), p.cpu_percent >= 1 && "CPU at most " + Math.round(p.cpu_percent) + "%");
  if (p.vram_start_mb !== null && p.vram_start_mb !== undefined) {
    parts.push(p.vram_rise_mb >= 64 ? "GPU memory up to +" + fmtMb(p.vram_rise_mb) + ", load up to " + p.gpu_util_percent + "%" : "GPU barely used");
  }
  return parts.filter(Boolean).join(" · ");
}

function watchUsage() {
  clearInterval(ed.usageTimer);
  const run = ed.run;
  if (!run) return;
  const f = ed.files.get(ed.active);
  const key = f ? "forge-code-usage:" + ed.folder + "|" + f.rel : null;
  const tick = async () => {
    if (ed.run !== run) { clearInterval(ed.usageTimer); return; }
    if (document.hidden) return;
    try {
      const u = await api("GET", "/api/editor/usage?session=" + run);
      if (u.none) { clearInterval(ed.usageTimer); return; }
      ed.usage = { ...u, rel: f && f.rel };
      if (u.ended) {
        clearInterval(ed.usageTimer);
        if (key) writeStore(key, JSON.stringify({ ...u, at: Date.now() }));
      }
      drawCodeUsage();
    } catch { /* tried again next time */ }
  };
  ed.usageTimer = setInterval(tick, 2000);
  setTimeout(tick, 700);
}

function drawCodeUsage() {
  const el = document.getElementById("code-usage");
  if (!el) return;
  const f = ed.files.get(ed.active);
  let u = ed.usage && f && ed.usage.rel === f.rel ? ed.usage : null;
  if (!u && f) { try { u = JSON.parse(readStore("forge-code-usage:" + ed.folder + "|" + f.rel) || "null"); } catch { u = null; } }
  const words = usageWords(u);
  el.hidden = !words;
  refill(el, words ? h("span", { title: "Measured every 2 seconds: RAM and CPU of the run's own programs on this PC; GPU memory is the whole card's, above what it held when the run started" }, words) : null);
}

// ---------- a paired phone ----------

function codeReadOnly() { return !!(ed.places && ed.places.read_only); }
