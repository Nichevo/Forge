// ---------- Code › Preview: click to change ----------

// A page served on this PC (your dev server) in Forge's own browser. Use
// clicks it like a mouse; Pick a part turns a click into "this bit": its
// details and a picture of it outlined go to a new task with what you want
// changed. Its state lives here so the page's redraws keep it.
const preview = { shot: "", mode: "use", picked: null, outline: "", ports: null, portsAt: 0, busy: false, url: "", title: "" };

async function previewPng(path, body) {
  const res = await fetch(path, { method: "POST", headers: { Authorization: "Bearer " + token, "Content-Type": "application/json" }, body: JSON.stringify(body || {}) });
  if (res.status === 401) throw new NeedToken("This window needs its token again.");
  if (!res.ok) { const d = await res.json().catch(() => ({})); throw new Error(d.error || res.status + " " + res.statusText); }
  return URL.createObjectURL(await res.blob());
}

// Do something on the page and show the new picture.
async function previewAct(body) {
  preview.busy = true;
  render();
  try {
    const url = await previewPng("/api/preview/act", body);
    if (preview.shot) URL.revokeObjectURL(preview.shot);
    preview.shot = url;
    const p = await api("GET", "/api/preview/place");
    preview.url = p.url || ""; preview.title = p.title || "";
  } finally {
    preview.busy = false;
    render();
  }
}

async function previewPick(x, y) {
  preview.picked = await api("POST", "/api/preview/pick", { x, y });
  if (preview.outline) URL.revokeObjectURL(preview.outline);
  preview.outline = await previewPng("/api/preview/outline", preview.picked);
  render();
}

async function previewPage() {
  if (!preview.ports || Date.now() - preview.portsAt > 10000) {
    preview.ports = await api("GET", "/api/preview/ports").catch(() => ({ ports: [], open: false }));
    preview.portsAt = Date.now();
  }
  const addr = h("input", { type: "text", "data-keep": "preview-url", placeholder: "A port or address on this PC, e.g. 5173 or localhost:3000/menu", style: "flex:1;min-width:260px" });
  const open = (u) => act(() => { preview.picked = null; return previewAct({ open: u }); }, "Opened");
  const ports = preview.ports.ports || [];
  const img = preview.shot ? h("img", { src: preview.shot, class: "preview-shot" + (preview.mode === "pick" ? " picking" : ""), alt: "The page " + (preview.title || preview.url) }) : null;
  if (img) {
    img.onclick = async (e) => {
      const r = img.getBoundingClientRect();
      const x = Math.round((e.clientX - r.left) * 1280 / r.width), y = Math.round((e.clientY - r.top) * 800 / r.height);
      try {
        if (preview.mode === "pick") await previewPick(x, y);
        else await previewAct({ click: [x, y] });
      } catch (err) { toast(String(err.message || err), true); }
    };
  }
  const modeBtn = (m, label, tip) => h("button", { class: "small" + (preview.mode === m ? " primary" : ""), title: tip, onclick: () => { preview.mode = m; render(); } }, label);
  return h("div", {},
    h("h1", {}, "Preview"),
    h("p", { class: "muted small" }, "Shows a page served on this PC, such as your project's dev server, in Forge's own browser. Use it like the real page, or press Pick a part and click the bit you want changed: Forge starts a task with that part's details and a picture of it outlined. Each task's dev server can use its own port (FORGE_PORT, set by the project's setup script)."),
    h("div", { class: "card" },
      h("div", { class: "row", style: "gap:8px;flex-wrap:wrap" }, addr,
        h("button", { class: "primary", onclick: (e) => { if (!addr.value.trim()) { toast("Type a port or address first", true); return; } open(addr.value)(e); } }, "Open")),
      h("div", { class: "row small", style: "gap:6px;flex-wrap:wrap;margin-top:8px" },
        ports.length ? [h("span", { class: "muted" }, "Running now:"), ...ports.map((p) => h("button", { class: "small", title: p.task || "Something listens on port " + p.port, onclick: open(p.url) }, "localhost:" + p.port + (p.task ? " \u00b7 " + shortText(p.task, 40) : "")))]
          : h("span", { class: "muted" }, "Nothing is listening on the usual dev ports (3000, 5173, 8000, 8080\u2026) or a recent task's port. Start your dev server, then type its address."))),
    preview.shot ? h("div", { class: "card" },
      h("div", { class: "row spread", style: "flex-wrap:wrap;gap:8px" },
        h("div", { class: "small" }, h("strong", {}, preview.title || "(no title)"), " ", h("span", { class: "muted mono" }, preview.url)),
        h("div", { class: "row", style: "gap:6px" },
          modeBtn("use", "Use", "Clicks go to the page, like a mouse"),
          modeBtn("pick", "Pick a part", "Click the part of the page you want changed"),
          h("button", { class: "small", title: "Scroll up", onclick: act(() => previewAct({ scroll: 500 })) }, "\u2191"),
          h("button", { class: "small", title: "Scroll down", onclick: act(() => previewAct({ scroll: -500 })) }, "\u2193"),
          h("button", { class: "small", onclick: act(() => previewAct({ back: true })) }, "Back"),
          h("button", { class: "small", onclick: act(() => previewAct({ reload: true })) }, "Reload"))),
      preview.busy ? h("div", { class: "muted small" }, "Working\u2026") : null,
      h("div", { class: "preview-wrap" }, img),
      preview.mode === "pick" && !preview.picked ? h("p", { class: "muted small" }, "Click the part of the page you want changed.") : null)
      : null,
    preview.picked ? previewChangeCard() : null);
}

function previewChangeCard() {
  const p = preview.picked;
  const change = h("textarea", { rows: 3, "data-keep": "preview-change", placeholder: "What should change? e.g. make this button bigger and green, and say \u201cAdd to list\u201d" });
  const projects = ((projectsCache && projectsCache.projects) || []).map((x) => [x.name, x.name]);
  const proj = select([["", "inbox (no folder)"], ...projects], currentProject, { "aria-label": "Project", style: "width:auto" });
  const styles = Object.entries(p.styles || {}).filter(([, v]) => v).slice(0, 6).map(([k, v]) => k + ": " + v).join("; ");
  return h("div", { class: "card" },
    h("h3", {}, "Change this part"),
    h("div", { class: "row", style: "gap:16px;align-items:flex-start;flex-wrap:wrap" },
      preview.outline ? h("img", { src: preview.outline, class: "preview-outline", alt: "The page with the part outlined" }) : null,
      h("div", { class: "grow small" },
        h("div", {}, h("strong", {}, "<" + p.tag + ">"), " ", h("span", { class: "mono muted" }, p.selector)),
        p.text ? h("div", { style: "margin-top:4px" }, "\u201c" + shortText(p.text, 140) + "\u201d") : null,
        styles ? h("div", { class: "muted", style: "margin-top:4px" }, styles) : null,
        h("details", { style: "margin-top:6px" }, h("summary", { class: "link" }, "Its HTML"), h("pre", { class: "mono small" }, p.html)))),
    change,
    h("div", { class: "row", style: "gap:8px;margin-top:8px;flex-wrap:wrap" },
      h("label", { class: "small" }, "Project "), proj,
      h("button", { class: "primary", onclick: act(async () => {
        const r = await api("POST", "/api/preview/change", { picked: p, change: change.value, project: proj.value });
        preview.picked = null;
        location.hash = "#/tasks/" + r.task;
        return r;
      }, (r) => "Task #" + r.task + " started") }, "Start a task"),
      h("button", { class: "small", onclick: () => { preview.picked = null; render(); } }, "Pick another")),
    h("p", { class: "muted small" }, "The task gets your words, where this part is in the page (its selector, text, size and styles), its HTML and the picture, then checks the page again when it is done."));
}
