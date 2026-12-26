// This PC › Controls: every lever for the PC on one page, and the quick
// panel that opens from the sidebar's meters, the tray's PC controls item
// and Ctrl+K, with live numbers, who has the graphics card and the
// switches you reach for most.

// ---------- shared pieces ----------

function ctlSwitch(on, label, onchange, title) {
  return h("label", { class: "switch small", title: title || null },
    h("input", { type: "checkbox", role: "switch", checked: on || null, onchange }),
    h("span", {}, label));
}

// New tasks start (on) or are held (off).
function ctlNewTasks(s) {
  return ctlSwitch(!s.on_hold, s.on_hold ? "Held" : "On",
    (e) => act(() => api("POST", "/api/hold", { on_hold: !e.target.checked }), e.target.checked ? "New tasks start again" : "New tasks are on hold")(),
    "Off holds new tasks: running ones carry on, nothing new starts until you turn it back on");
}

function ctlGameTime(gt) {
  if (!gt) return h("span", { class: "muted small" }, "–");
  return ctlSwitch(gt.on, gt.on ? "On while a game runs" : "Off",
    (e) => act(() => api("POST", "/api/pc/game-time", Object.assign({}, gt, { on: e.target.checked })), e.target.checked ? "Game time is on" : "Game time is off")());
}

// One line per app that shares the graphics card, and Forge's own tasks.
function ctlGpuLines(d) {
  if (!d || !d.now) return [h("div", { class: "muted small" }, "No reading of the graphics card yet.")];
  const f = d.now.forge;
  const fs = !f.on ? ["never steps aside", "paused"] : f.stepping_aside ? ["stepping aside", "waiting"] : f.generating ? ["working", "running"] : f.wants ? ["has work", "running"] : ["nothing to do", "paused"];
  const row = (name, state, tone) => h("div", { class: "row spread small ctl-who" }, h("span", {}, name), h("span", { class: "pill " + tone }, state));
  return [row("Forge's tasks", fs[0], fs[1])].concat((d.apps || []).map((a) => { const [st, tone] = gpuAppState(a); return row(a.name, st, tone); }));
}

// ---------- the quick panel ----------

let pcPanelOpen = false;
let pcPanelGpu = null;
let pcPanelCtl = null;
let pcPanelTimer = null;

async function pcPanelFetch() {
  const [g, c] = await Promise.all([api("GET", "/api/gpu-sharing?range=24h").catch(() => null), api("GET", "/api/controls").catch(() => null)]);
  pcPanelGpu = g; pcPanelCtl = c;
  drawPcPanel();
}

function openPcPanel() {
  if (!token || view.name === "mini") return;
  pcPanelOpen = true;
  drawPcPanel();
  pcPanelFetch();
  clearInterval(pcPanelTimer);
  pcPanelTimer = setInterval(() => { if (pcPanelOpen && !document.hidden) pcPanelFetch(); }, 10000);
}

function closePcPanel() {
  pcPanelOpen = false;
  clearInterval(pcPanelTimer);
  const el = document.getElementById("pc-panel");
  if (el) el.remove();
}

function togglePcPanel(ev) {
  if (ev) ev.preventDefault();
  if (pcPanelOpen) closePcPanel(); else openPcPanel();
}

function pcPanelTile(k, v, s) {
  return h("div", { class: "ctl-tile" }, h("div", { class: "muted small" }, k), h("b", {}, v), h("div", { class: "muted small" }, s || ""));
}

function drawPcPanel() {
  if (!pcPanelOpen || !status) return;
  let el = document.getElementById("pc-panel");
  if (!el) {
    el = h("div", { id: "pc-panel", role: "dialog", "aria-label": "PC quick panel" });
    document.body.append(el);
  }
  const r = status.reading;
  const g = r ? biggestGpu(r) : null;
  const c = pcPanelCtl;
  const go = (href) => (e) => { e.preventDefault(); closePcPanel(); location.hash = href; };
  const link = (href, words) => h("a", { href, onclick: go(href) }, words);
  refill(el,
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "This PC right now"),
      h("span", { class: "row small", style: "gap:10px" }, link("#/system", "Live use ›"),
        h("button", { class: "link", "aria-label": "Close the quick panel", onclick: closePcPanel }, "✕"))),
    r ? h("div", { class: "ctl-tiles" },
      g ? pcPanelTile("GPU", g.util_percent == null ? "–" : g.util_percent + "%", g.power_w ? Math.round(g.power_w) + " W" : "") : pcPanelTile("GPU", "–", "no reading"),
      g ? pcPanelTile("VRAM", gb(g.vram_used_mb), "of " + gb(g.vram_total_mb) + " GB") : "",
      pcPanelTile("CPU", Math.round(r.cpu_percent) + "%", g && g.temperature_c ? "GPU " + g.temperature_c + " °C" : ""),
      pcPanelTile("RAM", gb(r.ram_used_mb), "of " + gb(r.ram_total_mb) + " GB"))
      : h("div", { class: "muted small" }, "The first reading comes a few seconds after Forge starts."),
    h("h3", {}, "Who has the graphics card"),
    h("div", {}, pcPanelGpu ? ctlGpuLines(pcPanelGpu) : h("div", { class: "muted small" }, "Looking…")),
    h("div", { class: "ctl-sep" }, pauseAllCard(status, true)),
    h("div", { class: "row spread small" }, h("span", {}, h("b", {}, "New tasks"), h("div", { class: "muted" }, "Off holds new work; running tasks carry on")), ctlNewTasks(status)),
    h("div", { class: "row spread small" }, h("span", {}, h("b", {}, "Game time"), h("div", { class: "muted" }, c && c.holding ? "Holding off now while " + (c.playing || "your game") + " runs" : "Holds Forge and its apps while you play")), ctlGameTime(c && c.game_time)),
    h("div", { class: "row small ctl-links" },
      link("#/controls", "All controls"), link("#/gpu-sharing", "GPU sharing"), link("#/slowdowns", "Slowdowns"), link("#/ai-use", "AI use"),
      status.pc_care && status.pc_care.looked_at ? link("#/pc", "PC health") : ""),
    h("div", { class: "muted small" }, "Also in the tray menu (PC controls) and Ctrl+K: type “pause” or “hold”."));
  useWatchCards(el);
}

document.addEventListener("keydown", (e) => { if (e.key === "Escape" && pcPanelOpen) closePcPanel(); });
document.addEventListener("pointerdown", (e) => {
  if (!pcPanelOpen) return;
  if (e.target.closest("#pc-panel, #meters, #gpus")) return;
  closePcPanel();
});
// The sidebar's meters open the panel; called once at start-up.
function setupPcPanel() {
  for (const id of ["meters", "gpus"]) {
    const el = document.getElementById(id);
    if (!el) continue;
    el.addEventListener("click", togglePcPanel);
    el.setAttribute("title", "Quick panel: live numbers, who has the graphics card, Pause everything and New tasks");
    if (id === "gpus") {
      el.setAttribute("role", "button");
      el.setAttribute("tabindex", "0");
      el.addEventListener("keydown", (e) => { if (e.key === "Enter" || e.key === " ") togglePcPanel(e); });
    }
  }
}

// ---------- This PC › Controls ----------

function ctlRow(name, words, control, also) {
  return h("div", { class: "ctl-row" },
    h("div", { class: "grow" }, h("b", {}, name), h("div", { class: "muted small" }, words), also ? h("div", { class: "muted small ctl-also" }, "Also on ", also) : ""),
    h("div", { class: "ctl-do" }, control));
}

function ctlGroup(title, rows) {
  return h("section", { class: "card ctl-group" }, h("h2", {}, title), rows);
}

function ctlWhen(iso) {
  return ago(iso);
}

async function controlsPage() {
  const [c, g, aside] = await Promise.all([api("GET", "/api/controls"), api("GET", "/api/gpu-sharing?range=24h").catch(() => null), api("GET", "/api/step-aside").catch(() => null)]);
  const s = status;
  const lim = c.limits || {};
  const order = g ? (g.order || []).map((o) => (typeof o === "string" ? o : o.name)).filter(Boolean) : [];
  const steps = (aside && (aside.list || []).concat(aside.from_config || [])) || [];
  const pause = c.pause;
  const pausing = pause ? pause.apps.filter((a) => a.on !== false).map((a) => a.name) : [];
  const runCheck = act(() => api("POST", "/api/pc/look"), "Checking: it takes about half a minute");
  const runSpeed = act(async () => { const r = await api("POST", "/api/pc/speed"); if (r.ok === false) throw new Error(r.note); return r; }, (r) => r.note || "Speed test started");
  const quiet = c.quiet_hours ? c.quiet_hours[0] + ":00 to " + c.quiet_hours[1] + ":00: nothing new starts" : "None set";
  return h("div", {},
    h("h1", {}, "Controls"),
    h("p", { class: "muted" }, "Every lever for your PC on one page. Each one also stays where it was, and the grey line says where. The quick panel (click the meters at the bottom of the sidebar) has the ones you reach for most."),
    h("div", { class: "grid ctl-grid" },
      ctlGroup("Hold Forge back", [
        ctlRow("Pause everything", "Running tasks pause, nothing new starts, the apps Forge looks after wait and the graphics card is freed.", pauseAllCard(s, true), [h("a", { href: "#/" }, "Home"), ", the tray and GPU sharing"]),
        ctlRow("New tasks", s.on_hold ? "Held: nothing new starts. Running tasks carry on." : "On: new work starts when there is room.", ctlNewTasks(s), [h("a", { href: "#/" }, "Home"), " (status line, Details) and the tray"]),
        ctlRow("Quiet hours", quiet, h("a", { class: "button small", href: "#/schedules" }, "Change"), h("a", { href: "#/schedules" }, "Schedules")),
      ]),
      ctlGroup("Sharing the graphics card", [
        h("div", {}, h("div", { class: "muted small", style: "margin-bottom:4px" }, "Right now"), g ? ctlGpuLines(g) : h("div", { class: "muted small" }, "Could not read GPU sharing.")),
        ctlRow("Who goes first", order.length ? order.join(", ") : "Your order, with You at the top.", h("a", { class: "button small", href: "#/gpu-sharing" }, "Edit order"), h("a", { href: "#/gpu-sharing" }, "This PC › GPU sharing")),
        ctlRow("Always step aside for", steps.length ? steps.slice(0, 4).join(", ") + (steps.length > 4 ? " and " + (steps.length - 4) + " more" : "") : "No programs yet.", h("a", { class: "button small", href: "#/system" }, "Edit list"), h("a", { href: "#/system" }, "Live use, last cards")),
        ctlRow("Pause apps while the GPU is busy", pausing.length ? "On for " + pausing.join(", ") : "No apps added yet.", h("a", { class: "button small", href: "#/ai-use" }, "Change"), h("a", { href: "#/ai-use" }, "AI use, last card")),
      ]),
      ctlGroup("Games and limits", [
        ctlRow("Game time", c.holding ? "Holding off now while " + (c.playing || "your game") + " runs." : "Holds Forge and the apps it looks after while you play.", ctlGameTime(c.game_time), h("a", { href: "#/games" }, "This PC › Games")),
        ctlRow("Forge's limits", [lim.max_running && plural(lim.max_running, "task") + " at once", lim.vram_reserve_mb != null && "VRAM kept free " + mb(lim.vram_reserve_mb), lim.min_free_ram_mb != null && "RAM kept free " + mb(lim.min_free_ram_mb), lim.max_cpu_percent && "no new task above CPU " + lim.max_cpu_percent + "%", lim.max_gpu_temp_c && "or GPU " + lim.max_gpu_temp_c + " °C"].filter(Boolean).join(" · "),
          h("a", { class: "button small", href: "#/system" }, "All limits"), [h("a", { href: "#/system" }, "Live use"), ", near the bottom; change them in forge.toml"]),
      ]),
      ctlGroup("Checks you can run", [
        ctlRow("PC checkup", c.checkup.looking ? "Checking now…" : (!c.checkup.looked_at ? "Not run yet since Forge started; it runs by itself every 6 hours." : "Last run " + ctlWhen(c.checkup.looked_at) + (c.checkup.to_look ? ": " + plural(c.checkup.to_look, "thing") + " worth a look" : ": all good")),
          h("button", { class: "small", disabled: c.checkup.looking || null, onclick: runCheck }, c.checkup.looking ? "Checking…" : "Run now"), h("a", { href: "#/pc" }, "This PC › Overview")),
        ctlRow("Speed test", c.speed.running ? "Running now…" : (c.speed.last ? "Last run " + ctlWhen(c.speed.last) : "Not run yet") + "; it runs by itself every " + c.speed.every_days + " days.",
          h("button", { class: "small", disabled: c.speed.running || null, onclick: runSpeed }, c.speed.running ? "Running…" : "Run now"), h("a", { href: "#/changes" }, "This PC › Changes")),
        ctlRow("Drive checks", c.drive_check.on ? "Allowed: wear and temperature are read daily." : c.drive_check.windows ? "Not allowed yet: wear, temperature and errors need administrator rights." : "Windows only.",
          h("a", { class: "button small", href: "#/hardware" }, c.drive_check.on ? "See drives" : "Allow"), h("a", { href: "#/hardware" }, "This PC › Hardware")),
      ])));
}
