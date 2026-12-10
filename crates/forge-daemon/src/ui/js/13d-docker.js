// ---------- This PC › Containers: every container on this PC ----------

// Not only Forge's: Open WebUI, InvokeAI and the rest, with their use, logs,
// a shell, start / stop / restart, why one stopped, updating its image,
// watching it, and freeing Docker's disk space.

const dock = { why: {}, sure: null, space: null, showForge: false };

function dockerShare(e) {
  if (!e || !e.memory_bytes) return "";
  const pc = status && status.reading && status.reading.ram_total_mb;
  const g = (e.memory_bytes / 1e9).toFixed(1);
  let text = "Docker " + (e.version || "") + " may use " + g + " GB of memory and " + e.cpus + " CPUs";
  if (pc) text += " of this PC's " + gb(pc) + " GB";
  text += ". " + e.running + " running, " + e.stopped + " stopped, " + e.images + " images.";
  const tip = pc && e.memory_bytes / 1e6 > pc * 0.6
    ? " Docker Desktop's limit is more than half this PC's memory: lower memory= in .wslconfig (or Docker Desktop › Settings › Resources) if models and Docker squeeze each other."
    : "";
  return h("p", { class: "muted small", style: "margin:0 0 8px" }, text + tip);
}

function whyBox(name) {
  const w = dock.why[name];
  if (!w) return "";
  if (w.loading) return h("div", { class: "muted small" }, "Looking…");
  if (w.error) return h("div", { class: "muted small" }, w.error);
  return h("div", { class: "why-box" },
    h("p", { style: "margin:0 0 4px" }, h("strong", {}, w.said)),
    h("p", { class: "small", style: "margin:0 0 6px" }, w.next),
    h("div", { class: "muted small" },
      [w.exit_code !== null && w.exit_code !== undefined ? "Exit code " + w.exit_code : "",
        w.out_of_memory ? "out of memory" : "",
        w.finished && !w.finished.startsWith("0001") ? "stopped " + ago(w.finished) : "",
        w.restarts ? "restarted " + w.restarts + " times" : "",
        w.restart_policy ? "restart policy: " + w.restart_policy : "restart policy: none",
        w.health ? "health: " + w.health : ""].filter(Boolean).join(" · ")),
    w.last_lines ? h("details", { open: true }, h("summary", { class: "small" }, "Its last lines"), h("pre", { class: "hist-tail" }, w.last_lines)) : "");
}

async function loadWhy(name) {
  dock.why[name] = { loading: true };
  render();
  try { dock.why[name] = await api("GET", "/api/docker/" + encodeURIComponent(name) + "/why"); }
  catch (e) { dock.why[name] = { error: e.message }; }
  render();
}

function containerRow(c, d) {
  const enc = encodeURIComponent(c.name);
  const running = c.state === "running";
  const watched = d.watched.includes(c.name);
  const updating = d.updating.includes(c.name);
  const doIt = (what, done) => act(() => api("POST", "/api/docker/" + enc + "/do/" + what), done);
  const sure = dock.sure === c.name;
  const watch = h("input", { type: "checkbox", checked: watched ? "checked" : null, title: "Tell me when it stops, restarts or comes back",
    onchange: act((ev) => api("POST", "/api/docker/" + enc + "/watch", { on: !watched }), watched ? "No longer watching" : "Watching: you'll hear when it stops") });
  return [h("tr", {},
    h("td", {}, h("strong", {}, c.name), c.forge ? h("span", { class: "chip small", style: "margin-left:6px" }, "Forge") : "",
      h("div", { class: "muted small", title: c.image }, c.image), c.project ? h("div", { class: "muted small" }, "compose " + c.project + " › " + c.service) : ""),
    h("td", {}, pill(running ? "running" : c.state === "restarting" ? "waiting" : "stopped"), h("div", { class: "muted small" }, c.status)),
    h("td", { class: "small" }, c.ports || "–"),
    h("td", { class: "small nowrap" }, c.cpu || "–"),
    h("td", { class: "small nowrap" }, c.memory || "–"),
    h("td", {}, h("label", { class: "row small", style: "gap:4px;margin:0" }, watch, "Watch")),
    h("td", { class: "nowrap" },
      h("button", { type: "button", class: "small", title: "Its output as it prints, in the Terminal panel", onclick: act(async () => {
        const r = await api("POST", "/api/tools/run", { command: "docker logs -f --tail 200 {pick:Container=containers}", values: { Container: c.name }, name: "Logs of " + c.name });
        openTerminal(r.id);
      }) }, "Logs"),
      running ? h("button", { type: "button", class: "small", onclick: act(() => openShell({ shell: "container", container: c.name, source: "Shell in " + c.name }), "Shell open") }, "Shell") : "",
      running ? h("button", { type: "button", class: "small", onclick: doIt("restart", "Restarted " + c.name) }, "Restart")
        : h("button", { type: "button", class: "small primary", onclick: doIt("start", "Started " + c.name) }, "Start"),
      running ? h("button", { type: "button", class: "small", onclick: doIt("stop", "Stopped " + c.name) }, "Stop") : "",
      h("button", { type: "button", class: "small", onclick: () => (dock.why[c.name] && !dock.why[c.name].loading ? (delete dock.why[c.name], render()) : loadWhy(c.name)) }, running ? "Look inside" : "Why did it stop?"),
      updating ? h("span", { class: "muted small" }, " Updating…")
        : sure ? h("button", { type: "button", class: "small danger", onclick: act(async () => { const r = await api("POST", "/api/docker/" + enc + "/update"); dock.sure = null; return r; }, "Updating " + c.name + ": you'll get a notification when it's done") }, "Yes, update")
          : h("button", { type: "button", class: "small", onclick: () => { dock.sure = c.name; render(); } }, "Update image…"))),
    sure ? h("tr", {}, h("td", { colspan: 7 }, h("p", { class: "warn small", style: "margin:0" },
      c.project ? "Forge pulls the newest " + c.image + " and starts " + c.service + " again with it, the compose way (its data in volumes stays)."
        : "Forge pulls the newest " + c.image + ". " + c.name + " was made with docker run, so it keeps the old image until you make it again with the same command."))) : "",
    dock.why[c.name] ? h("tr", {}, h("td", { colspan: 7 }, whyBox(c.name))) : ""];
}

function spaceCard() {
  const s = dock.space;
  const free = (what, label) => act(async () => { const r = await api("POST", "/api/docker/free", { what }); dock.space = null; return r; }, (r) => label + ": " + r.said);
  return h("div", { class: "card" },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "Free up space"),
      h("button", { type: "button", class: "small", onclick: act(async () => { dock.space = (await api("GET", "/api/docker/space")).space; }) }, s ? "Look again" : "See what Docker uses")),
    s ? h("div", {},
      h("div", { class: "table-wrap" }, h("table", {}, h("tr", {}, h("th", {}, "What"), h("th", {}, "How many"), h("th", {}, "In use"), h("th", {}, "Size"), h("th", {}, "Could go")),
        s.map((x) => h("tr", {}, h("td", {}, x.kind), h("td", {}, x.count), h("td", {}, x.active), h("td", {}, x.size), h("td", {}, x.reclaimable))))),
      h("div", { class: "row", style: "margin-top:8px" },
        h("button", { type: "button", class: "small", title: "docker builder prune", onclick: free("build_cache", "Build cache cleared") }, "Clear the build cache"),
        h("button", { type: "button", class: "small", title: "docker image prune: images no tag points to", onclick: free("images", "Unused image layers removed") }, "Remove dangling images"),
        h("button", { type: "button", class: "small danger", title: "docker container prune", onclick: free("containers", "Stopped containers removed") }, "Remove stopped containers")),
      h("p", { class: "muted small" }, "Running containers, tagged images and volumes (where containers keep their data) are never touched here."))
      : h("p", { class: "muted small", style: "margin:6px 0 0" }, "Images, containers, volumes and the build cache: how much each takes and how much could go."));
}

// The section at the top of This PC › Containers.
async function allContainersSection() {
  let d;
  try { d = await api("GET", "/api/docker"); }
  catch (e) { if (e instanceof NeedToken) throw e; return h("div", { class: "card" }, h("p", { class: "muted" }, e.message)); }
  if (d.error) return h("div", { class: "card" }, h("h2", { style: "margin-top:0" }, "Every container on this PC"), h("p", { class: "muted" }, d.error));
  const shown = d.containers.filter((c) => dock.showForge || !c.forge);
  const forgeCount = d.containers.length - d.containers.filter((c) => !c.forge).length;
  const toggle = h("input", { type: "checkbox", checked: dock.showForge ? "checked" : null, onchange: () => { dock.showForge = !dock.showForge; render(); } });
  return h("div", {},
    h("h2", {}, "Every container on this PC"),
    dockerShare(d.engine),
    h("div", { class: "row small muted", style: "margin-bottom:6px" },
      h("label", { class: "row", style: "gap:4px;margin:0" }, toggle, "Show Forge's own (" + forgeCount + ")"),
      h("span", {}, "Watch tells you when one stops without you, restarts, or comes back.")),
    shown.length ? h("div", { class: "table-wrap" }, h("table", { class: "hist" },
      h("tr", {}, h("th", {}, "Container"), h("th", {}, "State"), h("th", {}, "Ports"), h("th", {}, "CPU"), h("th", {}, "Memory"), h("th", {}, ""), h("th", {}, "")),
      shown.map((c) => containerRow(c, d)).flat()))
      : empty("No containers yet, apart from Forge's own."),
    spaceCard());
}
