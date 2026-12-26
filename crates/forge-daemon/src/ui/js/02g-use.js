// What you use, kept on this PC for later reviews of the window's layout:
// the cards that come into view, the buttons and switches you press, rough
// time on each page and Ctrl+K picks and misses, each with where it came
// from (the window, the quick panel, the mini view, Ctrl+K or the tray).
// Page opens are counted in route(). Sent in batches; shown in
// Settings › Forge health › What you use.

let useQueue = [];
let useSeenNow = new Set();
let usePage = null;
let usePageSince = Date.now();
let useLastInput = Date.now();
// Time stops counting this long after your last key, click or scroll.
const USE_IDLE_MS = 2 * 60 * 1000;

// A page's name as its tab shows it (Live use for "system").
function useLabel(name) {
  const special = { home: "Home", task: "Task page", epic: "Epic page", mini: "Mini view", controls: "Controls", report: "Morning report", projectSettings: "Project settings", studio: "Mockup studio", codeView: "Code view", compareView: "Compare", codeLog: "Code log", capture: "Quick capture" };
  if (special[name]) return special[name];
  for (const g of PAGE_GROUPS) for (const t of g.tabs) if (t[0] === name) return t[2];
  return name ? name.charAt(0).toUpperCase() + name.slice(1) : "";
}

// Where a use came from: the panel, the mini view or the window.
function useSourceOf(el) {
  if (el && el.closest && el.closest("#pc-panel")) return "panel";
  if (view && view.name === "mini") return "mini";
  if (el && el.closest && el.closest(".home")) return "home";
  return "window";
}

function useNote(kind, name, source, secs) {
  if (!token || !name) return;
  if (!useTimer) useTimer = setInterval(() => useFlush(false), 30000);
  const src = source || "window";
  const k = kind + "|" + name + "|" + src;
  const hit = useQueue.find((u) => u.k === k);
  const count = kind === "time" ? 0 : 1;
  if (hit) { hit.count += count; hit.secs += secs || 0; }
  else useQueue.push({ k, kind, name, source: src, count, secs: secs || 0 });
}

// The visible text of a heading, without its ⓘ button.
function useHeadingText(el) {
  if (!el) return "";
  let t = "";
  for (const n of el.childNodes) if (n.nodeType === 3 || (n.nodeType === 1 && !n.matches("button, .help, .count, .pill"))) t += n.textContent;
  t = t.replace(/\s+/g, " ").trim();
  return t.length > 60 ? "" : t;
}

// What a button or switch is called: its words, or its label's, with the
// card it sits in before it.
function useControlName(el) {
  let words = el.getAttribute("aria-label") || "";
  if (!words) {
    const lab = el.matches("input") ? el.closest("label") : null;
    words = (lab || el).textContent || el.title || "";
  }
  words = words.replace(/\s+/g, " ").trim();
  if (!words || words.length > 48) words = (el.title || "").trim();
  if (!words || words.length > 48) return "";
  const card = el.closest("section, .card, details, .hbox");
  const head = card && card.querySelector("h2, h3, summary b, .hb-head h3");
  const ht = useHeadingText(head);
  return ht && ht !== words ? ht + " › " + words : words;
}

// Time on the page so far, stopping two minutes after the last input.
function usePageTime() {
  const now = Date.now();
  const end = Math.min(now, useLastInput + USE_IDLE_MS);
  if (usePage && !document.hidden && end > usePageSince) {
    const secs = Math.round((end - usePageSince) / 1000);
    if (secs >= 1) useNote("time", useLabel(usePage), usePage === "mini" ? "mini" : "window", secs);
  }
  usePageSince = now;
}

function useOnRoute(name) {
  usePageTime();
  usePage = name;
  useSeenNow = new Set();
}

function useFlush(leaving) {
  usePageTime();
  if (!useQueue.length || !token) return;
  const uses = useQueue.map((u) => ({ kind: u.kind, name: u.name, source: u.source, count: u.count, secs: u.secs }));
  useQueue = [];
  fetch("/api/use", { method: "POST", keepalive: !!leaving, headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" }, body: JSON.stringify({ uses }) }).catch(() => {});
}

// Cards that came into view: each heading once per visit to a page.
const useSeer = typeof IntersectionObserver === "function" ? new IntersectionObserver((entries) => {
  for (const e of entries) {
    if (!e.isIntersecting) continue;
    useSeer.unobserve(e.target);
    const panel = e.target.closest("#pc-panel");
    const page = panel ? "Quick panel" : useLabel(view && view.name);
    const t = useHeadingText(e.target);
    if (!t) continue;
    const name = page + " › " + t;
    if (useSeenNow.has(name)) continue;
    useSeenNow.add(name);
    useNote("seen", name, panel ? "panel" : useSourceOf(e.target));
  }
}, { threshold: 0.6 }) : null;

function useWatchCards(root) {
  if (!useSeer || !root) return;
  for (const el of root.querySelectorAll("h2, h3")) useSeer.observe(el);
}

document.addEventListener("click", (ev) => {
  const el = ev.target.closest && ev.target.closest("button, [role=switch], input[type=checkbox], input[type=radio], #pc-panel a");
  if (!el || el.closest("#jump-box")) return;
  const name = useControlName(el);
  if (!name) return;
  const panel = el.closest("#pc-panel");
  useNote("pressed", (panel ? "Quick panel" : useLabel(view && view.name)) + " › " + name, useSourceOf(el));
}, true);
for (const k of ["keydown", "pointerdown", "wheel"]) document.addEventListener(k, () => { useLastInput = Date.now(); }, { passive: true, capture: true });
document.addEventListener("visibilitychange", () => { if (document.hidden) useFlush(true); else { usePageSince = Date.now(); useLastInput = Date.now(); } });
window.addEventListener("pagehide", () => useFlush(true));
// Sent every 30 seconds, started by the first use counted.
let useTimer = null;

// ---------- Settings › Forge health › What you use ----------

let useDays = Number(readStore("forge-use-days")) || 30;
const USE_SOURCE_WORDS = { window: "window", panel: "quick panel", mini: "mini view", ctrlk: "Ctrl+K", tray: "tray", home: "Home" };

function useMinutes(secs) {
  if (!secs) return "";
  const m = Math.round(secs / 60);
  return m < 1 ? "under a minute" : m < 60 ? m + " min" : Math.floor(m / 60) + " h " + (m % 60) + " min";
}

// Uses of one kind, joined across sources, most first.
function useByName(uses, kind) {
  const by = new Map();
  for (const u of uses.filter((x) => x.kind === kind)) {
    const r = by.get(u.name) || { name: u.name, count: 0, secs: 0, days: 0, from: {} };
    r.count += u.count; r.secs += u.secs; r.days = Math.max(r.days, u.days);
    r.from[u.source] = (r.from[u.source] || 0) + (u.count || u.secs);
    by.set(u.name, r);
  }
  return [...by.values()].sort((a, b) => b.count - a.count || b.secs - a.secs);
}

function useFromWords(from) {
  const list = Object.entries(from).sort((a, b) => b[1] - a[1]);
  return list.map(([s]) => USE_SOURCE_WORDS[s] || s).join(", ");
}

// The plain text "Copy for a review" puts on the clipboard.
function useReviewText(d) {
  const time = new Map(useByName(d.uses, "time").map((t) => [t.name, t.secs]));
  const lines = ["What I use in Forge, last " + d.days + " days (counting since " + (d.first_day || "today") + ")", "", "Pages opened:"];
  for (const p of d.pages) lines.push("- " + useLabel(p.page) + ": " + p.count + " times on " + p.days + " days" + (time.get(useLabel(p.page)) ? ", " + useMinutes(time.get(useLabel(p.page))) : ""));
  const block = (title, rows, fmt) => { if (!rows.length) return; lines.push("", title + ":"); for (const r of rows) lines.push("- " + fmt(r)); };
  block("Buttons and switches pressed", useByName(d.uses, "pressed").slice(0, 40), (r) => r.name + ": " + r.count + " (" + useFromWords(r.from) + ")");
  block("Cards scrolled to", useByName(d.uses, "seen").slice(0, 40), (r) => r.name + ": " + r.count);
  block("Ctrl+K picks", useByName(d.uses, "jump").slice(0, 20), (r) => r.name + ": " + r.count);
  block("Ctrl+K searches that found nothing", useByName(d.uses, "missed").slice(0, 20), (r) => r.name + ": " + r.count);
  return lines.join("\n");
}

function useTable(head, rows) {
  return rows.length ? h("div", { class: "table-wrap" }, h("table", { class: "small" },
    h("tr", {}, head.map((t, i) => h("th", { class: i ? "num" : null }, t))),
    rows.map((r) => h("tr", {}, r.map((c, i) => h("td", { class: i ? "num" : null }, c))))))
    : h("p", { class: "muted small" }, "Nothing counted yet.");
}

async function useSection() {
  const d = await api("GET", "/api/use?days=" + useDays).catch(() => null);
  if (!d) return h("p", { class: "muted small" }, "What you use could not be read.");
  const time = new Map(useByName(d.uses, "time").map((t) => [t.name, t.secs]));
  const pressed = useByName(d.uses, "pressed"), seen = useByName(d.uses, "seen"), jumps = useByName(d.uses, "jump"), missed = useByName(d.uses, "missed");
  const copy = async () => {
    try { await navigator.clipboard.writeText(useReviewText(d)); toast("Copied. Paste it into a chat when the layout is next reviewed."); } catch { toast("Your browser would not copy it", true); }
  };
  const chips = h("div", { class: "chip-row", style: "margin-top:0" }, [[7, "7 days"], [30, "30 days"], [90, "90 days"]].map(([n, label]) =>
    h("button", { class: "small" + (n === useDays ? " primary" : ""), onclick: () => { useDays = n; writeStore("forge-use-days", String(n)); render(); } }, label)));
  return h("section", { class: "use-section" },
    h("div", { class: "row spread" }, h("h2", {}, "What you use"), h("div", { class: "row small", style: "gap:8px" }, chips,
      h("button", { class: "small", title: "A plain-text summary to paste into a chat, so the next layout review goes on what you actually use", onclick: copy }, "Copy for a review"))),
    h("p", { class: "muted small" }, "Counted on this PC only, since " + (d.first_day || "today") + ". Pages since 7 Dec 2026; cards, buttons, time and Ctrl+K since Forge 1.8. Task numbers and other long numbers in names are left out."),
    h("div", { class: "grid ai-two" },
      h("div", {}, h("h3", {}, "Pages"), useTable(["Page", "Opened", "Days", "Time"], d.pages.slice(0, 25).map((p) => [useLabel(p.page), p.count, p.days, useMinutes(time.get(useLabel(p.page)))]))),
      h("div", {}, h("h3", {}, "Buttons and switches"), useTable(["Pressed", "Times", "From"], pressed.slice(0, 25).map((r) => [r.name, r.count, useFromWords(r.from)])))),
    h("details", { class: "health-more" }, h("summary", {}, h("b", {}, "Cards you scrolled to"), " · " + seen.length),
      useTable(["Card", "Times", "Days"], seen.slice(0, 60).map((r) => [r.name, r.count, r.days]))),
    h("details", { class: "health-more" }, h("summary", {}, h("b", {}, "Ctrl+K"), " · " + jumps.length + " picked, " + missed.length + " not found"),
      h("div", { class: "grid ai-two" }, useTable(["Picked", "Times"], jumps.slice(0, 20).map((r) => [r.name, r.count])),
        useTable(["Searched, nothing found", "Times"], missed.slice(0, 20).map((r) => [r.name, r.count])))));
}
