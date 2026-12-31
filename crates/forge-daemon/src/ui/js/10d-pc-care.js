// ---------- This PC › Overview, Games, Hardware, Changes ----------

// PC care: is the PC set up to run at its best, how games run, how healthy
// its parts are, and what changed. Forge only looks; a fix runs when you
// press its button. See forge-core/src/pccare/ and pccare_api.rs.

const PC_AREA = { display: "Screen", power: "Power", memory: "Memory", gaming: "Gaming", windows: "Windows", apps: "Apps", graphics: "Graphics card", drives: "Drives", network: "Network", devices: "Devices" };
const PC_DOT = { fix: "var(--bad)", look: "var(--warn)", unknown: "var(--muted)", ok: "var(--ok)" };

function pcWhen(iso) {
  return new Date(iso).toLocaleString([], { weekday: "short", day: "numeric", month: "short", hour: "numeric", minute: "2-digit" });
}
function pcDay(iso) {
  return new Date(iso).toLocaleDateString([], { weekday: "short", day: "numeric", month: "short" });
}
function pcNum(v, digits) { return v === null || v === undefined ? "–" : Number(v).toFixed(digits || 0); }

// The button a finding offers.
function pcFixButton(f) {
  const fx = f.fix;
  if (!fx) return "";
  if (fx.kind === "open") return h("button", { class: "small primary", onclick: act(() => api("POST", "/api/pc/open", { key: f.key }), "Opened") }, fx.label);
  if (fx.kind === "link") return h("a", { class: "button small", href: fx.href }, fx.label);
  if (fx.kind === "run") {
    return h("button", { class: "small primary", title: fx.what + (fx.admin ? " Windows asks you to OK it." : ""), onclick: act(async () => {
      const r = await api("POST", "/api/pc/fix", { key: f.key });
      if (r.ok === false) throw new Error(r.note);
      return r;
    }, (r) => r.note) }, fx.label);
  }
  return "";
}

function pcFinding(f, ignoredView) {
  const fx = f.fix || {};
  return h("div", { class: "pc-row" },
    h("span", { class: "pc-dot", style: "background:" + PC_DOT[f.level], "aria-hidden": "true" }),
    h("div", { class: "pc-text" },
      h("b", {}, f.title),
      h("span", { class: "pill", style: "margin-left:8px" }, PC_AREA[f.area] || f.area),
      f.words ? h("div", { class: "muted small" }, f.words) : "",
      fx.kind === "run" ? h("div", { class: "muted small" }, (fx.admin ? "Runs as administrator: " : "Runs: "), h("code", {}, fx.command)) : "",
      fx.kind === "steps" ? h("details", { class: "small" }, h("summary", {}, fx.label), h("ol", {}, fx.steps.map((s) => h("li", {}, s)))) : ""),
    h("div", { class: "pc-buttons" },
      ignoredView ? "" : pcFixButton(f),
      h("button", { class: "small", onclick: act(() => api("POST", "/api/pc/ignore", { key: f.key, ignore: !ignoredView }), ignoredView ? "Back on the list" : "Ignored: it won't come back unless you bring it back") }, ignoredView ? "Bring back" : "Ignore")));
}

function pcTile(label, big, cls, small, href) {
  const body = [h("span", { class: "muted small" }, label), h("div", { class: "big " + (cls || "") }, big), h("span", { class: "muted small" }, small || "")];
  return href ? h("a", { class: "card tile clickable", href, style: "text-decoration:none;color:inherit" }, body) : h("div", { class: "card tile" }, body);
}

async function pcOverview() {
  const d = await api("GET", "/api/pc/overview");
  // Couldn't check is its own list: never fine, never a fix.
  const unknown = d.todo.filter((f) => f.level === "unknown");
  d.todo = d.todo.filter((f) => f.level !== "unknown");
  const fix = d.todo.filter((f) => f.level === "fix").length;
  const look = d.todo.length - fix;
  const checked = d.looking ? "Checking now…" : d.looked_at ? "Checked " + ago(d.looked_at) : "Not checked yet";
  const health = !d.looked_at && !d.todo.length ? pcTile("PC health", "Not checked", "", checked)
    : pcTile("PC health", fix ? fix + " to fix" : unknown.length ? "Not all checked" : "All good", fix ? "bad-text" : unknown.length ? "" : "ok-text",
      checked + (look ? " · " + plural(look, "thing") + " worth a look" : "") + (unknown.length ? " · " + unknown.length + " couldn't be checked" : ""));
  const g = d.games;
  const games = g.playing ? pcTile("Playing now", g.playing.game, "", pcNum(g.playing.fps) + " fps · 1% low " + pcNum(g.playing.low_fps), "#/games")
    : g.minutes ? pcTile("Games, last 7 days", pcNum(g.fps) + " fps", "", "1% low " + pcNum(g.low_fps) + " · " + Math.round(g.minutes / 60 * 10) / 10 + " h played", "#/games")
      : pcTile("Games, last 7 days", "None yet", "", "Counted once you play", "#/games");
  const gpu = d.gpu ? pcTile("Graphics card", (d.gpu.held_by || []).some((r) => r === "heat" || r === "power_brake") ? "Held back" : "Healthy",
    (d.gpu.held_by || []).some((r) => r === "heat" || r === "power_brake") ? "bad-text" : "ok-text",
    (d.gpu.last_reset ? "Last driver reset " + ago(d.gpu.last_reset) : "No driver resets in 90 days") + (d.gpu.temp_c != null ? " · " + d.gpu.temp_c + "°C" : ""), "#/hardware")
    : pcTile("Graphics card", "No readings", "", "NVML not available", "#/hardware");
  const dr = d.drives;
  const drives = dr.count ? pcTile("Drives", dr.worst === "fix" ? "Needs a look" : dr.worst === "look" ? "Worth a look" : "All fine", dr.worst === "fix" ? "bad-text" : dr.worst === "look" ? "warn-text" : "ok-text",
    dr.lowest_life ? "Lowest life left " + dr.lowest_life[0] + "% (" + dr.lowest_life[1] + ")" : plural(dr.count, "drive"), "#/hardware")
    : pcTile("Drives", "–", "", "Shows after the first checkup", "#/hardware");
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", { style: "margin:0" }, "This PC"),
      h("button", { class: "small", disabled: d.looking || null, onclick: act(() => api("POST", "/api/pc/look"), "Checking: it takes about half a minute") }, d.looking ? "Checking…" : "Check now")),
    h("p", { class: "muted" }, "Is your PC set up to run at its best, how your games run, and how healthy its parts are. Forge looks every six hours and changes nothing by itself: a fix runs only when you press its button, and Windows asks you to OK the ones that need administrator rights."),
    !d.windows ? h("div", { class: "card attention" }, "The checkup reads Windows settings, so it runs on Windows only. The graphics card and games still show here.") : "",
    d.failed ? h("div", { class: "card attention" }, h("b", {}, "The last checkup didn't finish. "), d.failed) : "",
    h("div", { class: "grid pc-tiles" }, health, games, gpu, drives),
    h("div", { class: "grid pc-two" },
      h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "Worth fixing"),
        d.todo.length ? d.todo.map((f) => pcFinding(f, false)) : h("p", { class: "muted", style: "margin:0" }, d.looked_at ? "Nothing to fix. Forge checks again every six hours." : "The first checkup runs a few minutes after Forge starts, or press Check now.")),
      h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "Checked and fine"),
        d.fine.length ? h("ul", { class: "pc-fine" }, d.fine.map((f) => h("li", { title: f.words || "" }, h("span", { class: "ok-text", "aria-hidden": "true" }, "✓ "), f.title))) : h("p", { class: "muted small" }, "Shows after the first checkup."),
        unknown.length ? h("div", { style: "margin-top:10px" }, h("b", {}, "Couldn't check"), h("span", { class: "muted small" }, " · not counted as fine"), unknown.map((f) => pcFinding(f, false))) : "",
        h("p", { class: "muted small" }, "Forge only looks. It changes a setting only when you press Fix and approve it, checks again first, and reads the result back afterwards: see ", h("a", { href: "#/trouble" }, "Fixes Forge ran"), "."),
        h("p", { class: "small" }, "Something not working? ", h("a", { href: "#/trouble" }, "What's wrong"), " looks into sound, printers, the network, updates, crashes and more."))),
    d.ignored.length ? h("details", { class: "card", style: "margin-top:12px" }, h("summary", {}, "Ignored ", h("span", { class: "muted" }, String(d.ignored.length))), d.ignored.map((f) => pcFinding(f, true))) : "");
}

// Home's This PC box: one line on the PC's health.
function pcHomeLine(c) {
  if (!c || !c.looked_at) return "";
  const words = c.playing ? "Playing " + c.playing : c.fix ? plural(c.fix, "thing") + " to fix" : c.look ? "All good · " + plural(c.look, "thing") + " worth a look" : "All good";
  return h("a", { class: "row spread small", href: "#/pc" }, h("span", {}, "PC health"), h("span", { class: c.fix ? "bad-text" : "muted" }, words));
}

// ---------- Games ----------

const PC_GAME_RANGES = [[7, "7 days"], [30, "30 days"], [90, "90 days"], [180, "180 days"]];
let pcGameDays = Number(readStore("forge-pc-game-days")) || 30;

// A small line of each session's frame rate and 1% low.
function pcSpark(trend) {
  const W = 120, H = 28;
  if (!trend || trend.length < 2) return h("span", { class: "muted small" }, trend && trend.length ? "one session" : "");
  const top = Math.max(...trend.map((t) => t[1]), 1);
  const pts = (k) => trend.map((t, i) => (i * W / (trend.length - 1)).toFixed(1) + "," + (H - 2 - (H - 4) * t[k] / top).toFixed(1)).join(" ");
  return svgEl("svg", { class: "pc-spark", viewBox: "0 0 " + W + " " + H, width: W, height: H, role: "img", "aria-label": "Frame rate by session" },
    svgEl("polyline", { points: pts(1), fill: "none", stroke: COLORS.b, "stroke-width": 1.5 }),
    svgEl("polyline", { points: pts(2), fill: "none", stroke: COLORS.a, "stroke-width": 1.5 }));
}

function pcGameTime(d) {
  const gt = d.game_time;
  const set = (k) => act(() => api("POST", "/api/pc/game-time", Object.assign({}, gt, { [k]: !gt[k] })), "Saved");
  const box = (k, label, note) => h("label", { class: "pc-check" }, h("input", { type: "checkbox", checked: gt[k] || null, disabled: !gt.on || null, onchange: set(k) }), " ", label, note ? h("span", { class: "muted small" }, " " + note) : "");
  return h("div", { class: "card" },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "Game time"),
      h("label", { class: "pc-check" }, h("input", { type: "checkbox", checked: gt.on || null, onchange: set("on") }), h("span", {}, gt.on ? "On while a game runs" : "Off"))),
    d.holding ? h("p", { class: "small" }, h("b", {}, "Holding off now"), " while " + (d.playing ? d.playing.game : "your game") + " runs.") : "",
    h("p", { class: "muted small", style: "margin-bottom:4px" }, "While you play, Forge always steps its own tasks aside and pauses the apps it looks after. It can also:"),
    box("unload_all", "Unload every model in Ollama", "(other apps' too; they load again when next asked)"),
    box("onedrive", "Pause OneDrive syncing", "(started again afterwards)"),
    box("containers", "Pause Docker containers that use the GPU", "(InvokeAI, ComfyUI…; not Forge's own)"),
    h("p", { class: "muted small" }, "Everything goes back a minute after the game closes. Who goes first on the GPU stays in ", h("a", { href: "#/gpu-sharing" }, "This PC › GPU sharing"), "."),
    d.log.length ? h("details", { class: "small" }, h("summary", { class: "muted" }, "What Game time did"),
      h("ul", {}, d.log.map((l) => h("li", {}, h("span", { class: "muted" }, pcWhen(l.at) + " "), l.words)))) : "");
}

async function pcGames() {
  const d = await api("GET", "/api/pc/games?days=" + pcGameDays);
  const chips = h("div", { class: "chip-row", style: "margin-top:0" },
    PC_GAME_RANGES.map(([k, label]) => h("button", { class: "small" + (k === pcGameDays ? " primary" : ""), onclick: () => { pcGameDays = k; writeStore("forge-pc-game-days", String(k)); render(); } }, label)));
  const watching = d.frames && d.frames.state === "watching";
  const drops = d.cards.filter((c) => c.change && c.change.pct < 0);
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", { style: "margin:0" }, "Games"), chips),
    h("p", { class: "muted" }, "How each game runs, from the frame times Forge reads with PresentMon. A game counts once it's in front for " + d.min_minutes + " minutes and is full screen, keeps the graphics card busy, or runs from a game library folder (Steam, Riot, Epic, Xbox, GOG, EA, Ubisoft, or any folder called Games). Frames a second is the usual rate; the 1% low is the slowest frame in a hundred, which is what you feel as stutter."),
    !watching ? h("div", { class: "card attention" }, "Forge isn't reading frame times yet, so games aren't counted. Set it up on ", h("a", { href: "#/slowdowns" }, "Slowdowns"), ": " + ((d.frames && d.frames.note) || "PresentMon isn't running.")) : "",
    d.playing ? h("div", { class: "card attention" }, h("b", {}, "Playing now: " + d.playing.game), " · " + pcNum(d.playing.fps) + " fps, 1% low " + pcNum(d.playing.low_fps) + " · since " + new Date(d.playing.started).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })) : "",
    drops.map((c) => h("div", { class: "card attention" },
      h("b", {}, c.game + ": " + c.change.words.toLowerCase().replace(/^./, (x) => x.toUpperCase())), ". ",
      c.changed_before.length ? ["What changed just before: ", c.changed_before.map((x, i) => [i ? ", " : "", h("b", {}, x.title), " (" + pcDay(x.at) + ")"]), ". ", h("a", { href: "#/changes" }, "See Changes")]
        : "Nothing Forge knows of changed on the PC in between; it may be the game's own update, or something running in the background (see Slowdowns).")),
    h("div", { class: "grid pc-two" },
      h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "Your games"),
        d.cards.length ? h("table", { class: "small pc-table" },
          h("thead", {}, h("tr", {}, h("th", {}, "Game"), h("th", {}, "Played"), h("th", {}, "FPS"), h("th", {}, "1% low"), h("th", {}, "Hitches an hour"), h("th", {}, "Sessions"), h("th", {}, "This week"))),
          h("tbody", {}, d.cards.map((c) => h("tr", {},
            h("td", {}, h("b", {}, c.game), h("div", { class: "muted" }, "last " + ago(c.last_played))),
            h("td", {}, c.minutes >= 90 ? (c.minutes / 60).toFixed(1) + " h" : Math.round(c.minutes) + " min"),
            h("td", {}, pcNum(c.fps)), h("td", {}, pcNum(c.low_fps)), h("td", {}, pcNum(c.hitches_per_hour, 1)),
            h("td", {}, pcSpark(c.trend)),
            h("td", { class: "nowrap " + (c.change ? (c.change.pct < 0 ? "bad-text" : "ok-text") : "muted"), title: c.change ? c.change.words : "" }, c.change ? (c.change.pct > 0 ? "+" : "") + Math.round(c.change.pct) + "% " + c.change.what : "same")))))
          : empty(watching ? "No games played in this range yet." : "Games show here once Forge reads frame times."),
        d.cards.length ? h("div", { class: "legend" }, h("span", {}, h("i", { style: "background:" + COLORS.b }), "Frames a second"), h("span", {}, h("i", { style: "background:" + COLORS.a }), "1% low")) : ""),
      pcGameTime(d)),
    d.sessions.length ? h("details", { class: "card", style: "margin-top:12px" }, h("summary", {}, "Each session ", h("span", { class: "muted" }, String(d.sessions.length))),
      h("table", { class: "small pc-table" },
        h("thead", {}, h("tr", {}, h("th", {}, "When"), h("th", {}, "Game"), h("th", {}, "Length"), h("th", {}, "FPS"), h("th", {}, "1% low"), h("th", {}, "Hitches"), h("th", {}, "Ping"), h("th", {}, "GPU peak"))),
        h("tbody", {}, d.sessions.map((s) => h("tr", {},
          h("td", {}, pcWhen(s.started)), h("td", {}, s.game),
          h("td", {}, Math.round((new Date(s.ended) - new Date(s.started)) / 60000) + " min"),
          h("td", {}, pcNum(s.fps)), h("td", {}, pcNum(s.low_fps)), h("td", {}, String(s.hitches)),
          h("td", {}, s.ping_ms != null ? pcNum(s.ping_ms) + " ms" + (s.loss_pct ? ", " + pcNum(s.loss_pct) + "% lost" : "") : "–"),
          h("td", {}, [s.max_temp_c != null ? s.max_temp_c + "°C" : "", s.max_power_w != null ? Math.round(s.max_power_w) + " W" : ""].filter(Boolean).join(" · ") || "–")))))) : "");
}

// ---------- Hardware ----------

function pcMeter(now, max, unit) {
  if (now == null) return "–";
  const pct = max ? Math.min(100, 100 * now / max) : 0;
  return h("div", { class: "pc-meter", title: max ? Math.round(pct) + "% of " + max + " " + unit : "" },
    h("span", {}, Math.round(now) + (max ? " / " + Math.round(max) : "") + " " + unit),
    max ? h("div", { class: "bar" }, h("div", { style: "width:" + pct.toFixed(0) + "%" })) : "");
}

function pcHeld(day, title) {
  return h("div", {}, h("h4", { style: "margin:8px 0 4px" }, title, h("span", { class: "muted small" }, " · busy " + Math.round(day.busy_minutes) + " min")),
    day.busy_minutes < 1 ? h("p", { class: "muted small", style: "margin:0" }, "The card wasn't busy.")
      : day.held.filter((r) => r.pct >= 0.5 || r.key === "power" || r.key === "heat").map((r) => h("div", { class: "pc-held", title: r.words },
        h("span", {}, r.label), h("div", { class: "bar" }, h("div", { style: "width:" + Math.min(100, r.pct).toFixed(0) + "%;background:" + (r.key === "power" ? COLORS.b : "var(--bad)") })),
        h("span", { class: "small" }, r.pct.toFixed(0) + "%"))));
}

function pcGpuCard(g, d) {
  const busy = (g.util || 0) >= 50;
  const rebar = g.bar1_mb && g.vram_mb ? g.bar1_mb * 10 >= g.vram_mb * 9 : null;
  const row = (label, v) => h("tr", {}, h("td", { class: "muted" }, label), h("td", {}, v));
  return h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, "Graphics card", h("span", { class: "muted small" }, " " + g.name)),
    h("table", { class: "small pc-kv" }, h("tbody", {},
      row("Busy", (g.util != null ? g.util + "%" : "–")),
      row("Temperature", g.temp_c != null ? g.temp_c + "°C" + (g.slowdown_c ? " (slows itself at " + g.slowdown_c + "°C)" : "") : "–"),
      row("Graphics clock", pcMeter(g.gfx_mhz, g.gfx_max_mhz, "MHz")),
      row("Memory clock", pcMeter(g.mem_mhz, g.mem_max_mhz, "MHz")),
      row("Power", pcMeter(g.power_w, g.power_limit_w, "W")),
      row("Power limit", g.power_limit_w != null ? Math.round(g.power_limit_w) + " W" + (g.power_default_w && Math.abs(g.power_default_w - g.power_limit_w) > 5 ? " (set from " + Math.round(g.power_default_w) + " W)" : " (as shipped)") : "–"),
      row("Fans", g.fans && g.fans.length ? g.fans.map((f) => f + "%").join(" · ") : "–"),
      row("PCIe link", g.pcie_gen ? "Gen " + g.pcie_gen + " x" + g.pcie_width + " now (" + (busy ? "busy" : "idle: it slows the link to save power") + "), up to Gen " + g.pcie_gen_max + " x" + g.pcie_width_max
        + (d.week.busy_gen ? "; while busy this week: Gen " + d.week.busy_gen + " x" + d.week.busy_width : "") : "–"),
      row("Resizable BAR", rebar === null ? "–" : rebar ? "On" : "Off"),
      row("Driver", g.driver || "–"),
      row("Held back now", g.held_by.length ? g.held_by.map((k) => (d.reasons.find((r) => r.key === k) || { label: k }).label).join(", ") : "No"))),
    h("h3", {}, "What held it back"),
    h("p", { class: "muted small", style: "margin-top:0" }, "The share of busy time each limit slowed the card. Power limit is normal at full load; heat or a power brake are worth fixing."),
    pcHeld(d.today, "Today"), pcHeld(d.week, "Last 7 days"),
    h("p", { class: "muted small" }, "Hottest this week " + (d.week.max_temp_c != null ? d.week.max_temp_c + "°C" : "–") + " · highest power " + (d.week.max_power_w != null ? Math.round(d.week.max_power_w) + " W" : "–")));
}

function pcDrivesCard(d) {
  const dc = d.drive_check;
  const btn = (label, body, done) => h("button", { class: "small" + (body.remove ? "" : " primary"), onclick: act(async () => {
    const r = await api("POST", "/api/pc/drive-check", body);
    if (r.ok === false) throw new Error(r.note);
    return r;
  }, (r) => r.note) }, label);
  return h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, "Drives"),
    d.drives.length ? h("table", { class: "small pc-table" },
      h("thead", {}, h("tr", {}, h("th", {}, "Drive"), h("th", {}, "Windows says"), h("th", {}, "Life left"), h("th", {}, "Temp"), h("th", {}, "Errors"), h("th", {}, "Hours on"))),
      h("tbody", {}, d.drives.map((r) => [h("tr", {},
        h("td", {}, h("span", { class: "pc-dot", style: "background:" + PC_DOT[r.level] }), " ", h("b", {}, r.name), h("div", { class: "muted" }, [r.kind, r.gb ? Math.round(r.gb) + " GB" : ""].filter(Boolean).join(" · "))),
        h("td", {}, r.health), h("td", {}, r.life_left != null ? r.life_left + "%" : "–"), h("td", {}, r.temp != null ? r.temp + "°C" : "–"),
        h("td", { class: r.errors ? "bad-text" : "" }, r.errors != null ? String(r.errors) : "–"), h("td", {}, r.hours != null ? r.hours.toLocaleString() : "–")),
        r.level !== "ok" ? h("tr", {}, h("td", { colspan: 6, class: "muted" }, r.words)) : ""])))
      : h("p", { class: "muted small" }, "Shows after the first checkup."),
    dc.on ? h("p", { class: "muted small" }, "The daily drive check last ran " + ago(dc.at) + ". ", btn("Remove drive check", { remove: true }))
      : h("div", { class: "small" }, h("p", {}, "Wear, temperature and errors need administrator rights to read. ", h("b", {}, "Allow drive checks"), " puts a small script in a folder only administrators can change (%ProgramData%\\ForgeDriveCheck) and a Windows task that runs it once a day; Forge reads what it writes. Windows asks you to OK it once."),
        dc.windows ? btn("Allow drive checks", {}) : h("span", { class: "muted" }, "Windows only.")));
}

function pcNetCard(d) {
  const n = d.network;
  const s = n.hour.count ? n.hour : n.day;
  const vals = n.recent.map((p) => p[1]);
  return h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, "Network"),
    n.ping.on ? h("div", {},
      h("p", { style: "margin-top:0" }, s.count ? ["Ping to " + n.ping.host + ": ", h("b", {}, pcNum(s.avg) + " ms"), ", jitter " + pcNum(s.jitter, 1) + " ms, " + pcNum(s.loss) + "% lost", h("span", { class: "muted small" }, n.hour.count ? " (last hour)" : " (last day)")] : "No pings yet: Forge pings every five minutes, and every ten seconds while you play."),
      vals.length > 1 ? chart([{ label: "Ping", color: COLORS.b, values: vals }], 0, (v) => Math.round(v) + " ms", { legend: "peak" }) : "") : h("p", { class: "muted small" }, "Ping is off."),
    h("details", { class: "small" }, h("summary", { class: "muted" }, "Ping settings"),
      h("div", { class: "row" },
        h("label", {}, h("input", { type: "checkbox", checked: n.ping.on || null, id: "pc-ping-on" }), " Ping"),
        h("input", { type: "text", id: "pc-ping-host", value: n.ping.host, style: "width:160px", "aria-label": "Address to ping" }),
        h("button", { class: "small", onclick: act(() => api("POST", "/api/pc/ping", { on: document.getElementById("pc-ping-on").checked, host: document.getElementById("pc-ping-host").value }), "Saved") }, "Save")),
      h("p", { class: "muted" }, "A ping is one tiny packet; Forge sends one every five minutes, and every ten seconds while you play, to time your connection. Use your game's server address for a closer match.")),
    h("h4", { style: "margin:10px 0 4px" }, "Programs holding the most connections"),
    n.holders.length ? h("table", { class: "small pc-table" }, h("thead", {}, h("tr", {}, h("th", {}, "Program"), h("th", {}, "Connections"), h("th", {}, "Closed, not let go"))),
      h("tbody", {}, n.holders.map((x) => h("tr", {}, h("td", {}, x.name), h("td", { class: x.connections >= n.many ? "bad-text" : "" }, x.connections.toLocaleString()), h("td", {}, x.waiting.toLocaleString())))))
      : h("p", { class: "muted small" }, "Shows after Forge's first look (every ten minutes, Windows only)."));
}

async function pcHardware() {
  const d = await api("GET", "/api/pc/hardware");
  return h("div", {},
    h("h1", {}, "Hardware"),
    h("p", { class: "muted" }, "Your graphics card, drives and network in depth. The graphics card is read every ten seconds; drives at each checkup."),
    h("div", { class: "grid pc-two" },
      d.gpus.length ? pcGpuCard(d.gpus[0], d) : h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "Graphics card"), h("p", { class: "muted" }, "No readings: NVML (part of NVIDIA's driver) isn't available.")),
      h("div", {}, pcDrivesCard(d),
        d.screens.length || d.ram.length ? h("div", { class: "card", style: "margin-top:12px" }, h("h3", { style: "margin-top:0" }, "Screens and memory"),
          h("ul", { class: "small", style: "margin:0;padding-left:18px" },
            d.screens.map((s) => h("li", {}, (s.primary ? "Main screen " : "Screen ") + s.name.replace(/^\\\\\.\\/, "") + ": " + s.width + "×" + s.height + " at " + s.hz + " Hz" + (s.max_hz > s.hz ? " (can do " + s.max_hz + " Hz)" : ""))),
            d.ram.map((r) => h("li", {}, "Memory " + (r.gb ? r.gb + " GB" : "") + " at " + (r.configured || "?") + " MT/s" + (r.speed && r.speed !== r.configured ? " (module says " + r.speed + ")" : "") + (r.part ? " · " + r.part : ""))))) : "")),
    h("div", { style: "margin-top:12px" }, pcNetCard(d)));
}

// ---------- Changes ----------

const PC_CHANGE_RANGES = [[30, "30 days"], [90, "90 days"], [180, "180 days"], [365, "A year"]];
let pcChangeDays = Number(readStore("forge-pc-change-days")) || 90;
const PC_KIND = { driver: ["Driver", "running"], windows_update: ["Windows update", "waiting"], installed: ["Installed", "done"], updated: ["Updated", "queued"], removed: ["Removed", "paused"], startup: ["Start-up", "waiting"], bios: ["BIOS", "failed"] };

// Values by day across the range, and the big changes as marks.
function pcByDay(points, days, k) {
  const out = new Array(days).fill(null);
  const start = new Date(); start.setHours(12, 0, 0, 0); start.setDate(start.getDate() - days + 1);
  for (const p of points) {
    const i = Math.round((new Date(p[0] + "T12:00:00") - start) / 86400000);
    if (i >= 0 && i < days) out[i] = p[k];
  }
  // Days without play join the days either side, so the line doesn't break.
  let last = -1;
  for (let i = 0; i < days; i++) {
    if (out[i] === null) continue;
    if (last >= 0) for (let j = last + 1; j < i; j++) out[j] = out[last] + (out[i] - out[last]) * (j - last) / (i - last);
    last = i;
  }
  return out;
}
function pcMarks(changes, days) {
  const start = Date.now() - days * 86400000;
  return changes.filter((c) => c.kind === "driver" || c.kind === "bios" || c.kind === "windows_update")
    .map((c) => ({ f: (new Date(c.at) - start) / (days * 86400000), color: c.kind === "driver" ? "#8e5bb5" : "#b7791f", title: pcDay(c.at) + ": " + c.title }))
    .filter((m) => m.f >= 0 && m.f <= 1);
}

async function pcChanges() {
  const d = await api("GET", "/api/pc/changes?days=" + pcChangeDays);
  const days = d.days;
  const chips = h("div", { class: "chip-row", style: "margin-top:0" },
    PC_CHANGE_RANGES.map(([k, label]) => h("button", { class: "small" + (k === pcChangeDays ? " primary" : ""), onclick: () => { pcChangeDays = k; writeStore("forge-pc-change-days", String(k)); render(); } }, label)));
  const marks = pcMarks(d.changes, days);
  const labels = [pcDay(new Date(Date.now() - (days - 1) * 86400000)), "today"];
  const byDay = new Map();
  for (const c of d.changes) {
    const k = new Date(c.at).toDateString();
    if (!byDay.has(k)) byDay.set(k, []);
    byDay.get(k).push(c);
  }
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", { style: "margin:0" }, "Changes"), chips),
    h("p", { class: "muted" }, "What changed on the PC (drivers, Windows updates, programs, start-up apps, the BIOS) lined up against how fast your games and models ran. Purple lines on the charts are graphics drivers; amber lines are Windows updates and the BIOS. Forge looks for changes at each checkup; the first one also brings in the last 90 days that Windows dated."),
    h("div", { class: "grid pc-two" },
      d.games.length ? d.games.map((g) => h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, g.game),
        chart([{ label: "FPS", color: COLORS.b, values: pcByDay(g.points, days, 1) }, { label: "1% low", color: COLORS.a, values: pcByDay(g.points, days, 2) }], 0, (v) => Math.round(v) + " fps", { marks, labels })))
        : h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "Games"), h("p", { class: "muted small" }, "Each game's frame rate shows here once you've played (This PC › Games).")),
      d.models.length ? d.models.map((m) => h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, m.model, h("span", { class: "muted small" }, " tokens a second")),
        chart([{ label: "Median", color: COLORS.c, values: pcByDay(m.points, days, 1) }], 0, (v) => Math.round(v) + " tok/s", { marks, labels }))) : ""),
    h("div", { class: "card", style: "margin-top:12px" }, h("h3", { style: "margin-top:0" }, "What changed"),
      d.changes.length ? [...byDay.entries()].map(([, list]) => h("div", { class: "pc-day" },
        h("div", { class: "muted small" }, pcDay(list[0].at)),
        list.map((c) => h("div", { class: "pc-change" }, h("span", { class: "pill " + (PC_KIND[c.kind] || ["", ""])[1] }, (PC_KIND[c.kind] || [c.kind])[0]), " ", h("b", {}, c.title),
          c.detail ? h("span", { class: "muted small" }, " · " + c.detail) : "", c.day_only ? "" : h("span", { class: "muted small" }, " · seen " + new Date(c.at).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" }))))))
        : empty("Nothing yet: changes show after the first checkup.")),
    h("div", { class: "card", style: "margin-top:12px" },
      h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "Speed over time"),
        h("button", { class: "small", disabled: d.speed_running || null, onclick: act(async () => { const r = await api("POST", "/api/pc/speed"); if (r.ok === false) throw new Error(r.note); return r; }, (r) => r.note) }, d.speed_running ? "Running…" : "Run now")),
      h("p", { class: "muted small" }, "A 15-second test of the CPU, memory and disk, about once every " + d.every_days + " days when you're away and the PC is quiet. The numbers are Forge's own: compare them with each other, not with other benchmarks. A drop with nothing changed points at heat, dust or something new running in the background."),
      d.compare.length ? h("div", { class: "row small" }, d.compare.map((c) => h("span", { class: "pill " + (c.pct <= -10 ? "failed" : c.pct >= 10 ? "done" : "") }, c.what + " " + (Math.round(c.pct) > 0 ? "+" : "") + Math.round(c.pct) + "%")), h("span", { class: "muted" }, "the latest against the ones before")) : "",
      d.tests.length ? h("table", { class: "small pc-table" },
        h("thead", {}, h("tr", {}, h("th", {}, "When"), h("th", {}, "CPU, one core"), h("th", {}, "CPU, all cores"), h("th", {}, "Memory"), h("th", {}, "Disk write"))),
        h("tbody", {}, d.tests.map((t) => h("tr", {}, h("td", {}, pcWhen(t.at) + (t.by_hand ? " (you)" : "")), h("td", {}, Math.round(t.cpu_one).toLocaleString()), h("td", {}, Math.round(t.cpu_all).toLocaleString()), h("td", {}, pcNum(t.ram_gbs, 1) + " GB/s"), h("td", {}, pcNum(t.disk_mbs) + " MB/s" + (t.disk ? " (" + t.disk + ")" : ""))))))
        : h("p", { class: "muted small" }, "No tests yet.")));
}
