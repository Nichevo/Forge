// ---------- This PC › Programs: programs that come back ----------

// The program being added or changed (a copy), and which one it is.
const progs = { draft: null, editing: null, timer: null };

function progDraft(p) {
  return { name: "", kind: "program", watch: "", start: "", folder: "", after_crash: true, after_reboot: true, on: true, ...(p || {}) };
}

async function saveProgs(list) {
  await api("PUT", "/api/programs", { programs: list });
}

function progState(r) {
  const p = r.program;
  const w = r.watch || {};
  if (!p.on) return h("span", { class: "muted small" }, "Off");
  if (w.gave_up) return h("span", { class: "prog-state bad" }, "Gave up after " + (w.starts || []).length + " tries");
  if (r.running === true) return h("span", { class: "prog-state ok" }, "Running");
  if (r.running === false) return h("span", { class: "prog-state off" }, w.pending ? "Starting…" : "Not running");
  return h("span", { class: "muted small" }, p.kind === "container" ? "Docker isn't answering" : "Looking…");
}

function progWhen(p) {
  if (p.after_crash && p.after_reboot) return "After a crash or a reboot";
  if (p.after_crash) return "After a crash";
  if (p.after_reboot) return "After a reboot";
  return "Never";
}

function progForm(d, list) {
  const isNew = progs.editing === null;
  const input = (key, attrs) => h("input", { type: "text", value: d[key], oninput: (e) => { d[key] = e.target.value; }, ...attrs });
  const tick = (key, label) => h("label", { class: "row", style: "gap:6px" },
    h("input", { type: "checkbox", checked: d[key] || null, onchange: (e) => { d[key] = e.target.checked; } }), label);
  const save = act(async () => {
    const next = list.map((r) => r.program);
    if (isNew) next.push(d); else next[progs.editing] = d;
    await saveProgs(next);
    progs.draft = null; progs.editing = null;
  }, "Saved");
  return h("div", { class: "card", style: "margin-bottom:12px;max-width:760px" },
    h("h3", { style: "margin-top:0" }, isNew ? "Add a program" : "Change " + (list[progs.editing] ? list[progs.editing].program.name : "")),
    h("div", { class: "row", style: "gap:12px;flex-wrap:wrap;align-items:flex-end" },
      field("Name", input("name", { placeholder: "Ollama", "aria-label": "Name" })),
      field("It is", select([["program", "A program on this PC"], ["container", "A Docker container"]], d.kind, { onchange: (e) => { d.kind = e.target.value; render(); } }))),
    field(d.kind === "container" ? "Container name" : "Process name (as in Task Manager's Details tab)", input("watch", { placeholder: d.kind === "container" ? "open-webui" : "ollama", style: "width:100%" })),
    d.kind === "program" && field("Start it with", input("start", { placeholder: "ollama serve", style: "width:100%;font-family:var(--mono, monospace)" })),
    d.kind === "program" && field("In the folder (empty: your user folder)", input("folder", { placeholder: "D:\\code\\newsletter", style: "width:100%" })),
    h("div", { class: "row", style: "gap:16px;margin:10px 0" },
      tick("after_crash", "Start it again when it stops"),
      tick("after_reboot", "Start it when Forge starts, if it isn't running")),
    h("p", { class: "muted small", style: "max-width:680px" },
      "Forge looks every 20 seconds. If you close it yourself, Forge starts it again too: switch it off here first. ",
      "It never starts one while it is stepping aside for a game or a render."),
    h("div", { class: "row", style: "gap:8px" },
      h("button", { type: "button", class: "primary", onclick: save }, isNew ? "Add" : "Save"),
      h("button", { type: "button", onclick: () => { progs.draft = null; progs.editing = null; render(); } }, "Cancel")));
}

async function programsPage() {
  const d = await api("GET", "/api/programs");
  const list = d.programs || [];
  clearTimeout(progs.timer);
  progs.timer = setTimeout(() => { if (view.name === "programs" && !progs.draft) render(); }, 10000);
  const change = (i, f) => act(async () => {
    const next = list.map((r) => r.program);
    f(next[i]);
    await saveProgs(next);
  }, "Saved");
  const rows = list.map((r, i) => {
    const p = r.program;
    const w = r.watch || {};
    return [h("tr", {},
      h("td", { class: "nowrap" }, h("label", { class: "row", style: "gap:6px;flex-wrap:nowrap" },
        h("input", { type: "checkbox", checked: p.on || null, "aria-label": "Bring back " + p.name, onchange: change(i, (x) => { x.on = !x.on; }) }),
        h("strong", {}, p.name))),
      h("td", { class: "small" }, p.kind === "container"
        ? h("span", {}, "Container ", h("code", {}, p.watch))
        : h("code", { title: p.folder ? "In " + p.folder : "" }, p.start)),
      h("td", { class: "small" }, progWhen(p)),
      h("td", {}, progState(r)),
      h("td", { class: "small muted" }, w.note ? w.note + (w.at ? " · " + ago(w.at) : "") : ""),
      h("td", { class: "nowrap" },
        (w.gave_up || (r.running === false && !w.pending)) && p.on ? h("button", { type: "button", class: "small primary", onclick: act(() => api("POST", "/api/programs/" + encodeURIComponent(p.name) + "/start"), "Starting " + p.name) }, w.gave_up ? "Try again" : "Start now") : "",
        h("button", { type: "button", class: "small", onclick: () => { progs.editing = i; progs.draft = progDraft(p); render(); } }, "Change"),
        h("button", { type: "button", class: "small danger", onclick: act(async () => { await saveProgs(list.filter((_, j) => j !== i).map((x) => x.program)); }, "Removed " + p.name) }, "Remove"))),
    w.gave_up ? h("tr", {}, h("td", { colspan: 6 }, h("div", { class: "card", style: "margin:0;border-color:var(--warn)" },
      h("strong", {}, p.name + " keeps stopping"),
      h("p", { class: "small", style: "margin:4px 0" }, "It stopped " + d.max_tries + " times in " + d.try_window_min + " minutes, so Forge stopped trying. Press Try again once it's fixed."),
      w.last_output ? h("pre", { class: "small", style: "max-height:180px;overflow:auto;margin:0" }, w.last_output) : "",
      w.last_output ? h("button", { type: "button", class: "small", style: "margin-top:6px", onclick: () => askAbout(p, w) }, "Ask a model why") : ""))) : ""];
  });
  return h("div", {},
    h("h1", {}, "Programs"),
    h("p", { class: "muted", style: "margin-top:-8px;max-width:780px" },
      "Programs Forge starts again after a crash or a reboot: Ollama, Open WebUI, a helper script. ",
      "Forge itself starts with Windows, so after a reboot these come back with it."),
    progs.draft ? progForm(progs.draft, list) : h("div", { class: "row", style: "gap:8px;margin-bottom:12px;flex-wrap:wrap" },
      h("button", { type: "button", class: "primary", onclick: () => { progs.editing = null; progs.draft = progDraft(); render(); } }, "Add a program"),
      (d.suggestions || []).map((s) => h("button", { type: "button", class: "small", title: s.kind === "container" ? "The " + s.watch + " container" : s.start,
        onclick: () => { progs.editing = null; progs.draft = progDraft(s); render(); } }, "+ " + s.name))),
    list.length
      ? h("div", { class: "table-wrap" }, h("table", {},
        h("tr", {}, h("th", {}, "Program"), h("th", {}, "Start it again with"), h("th", {}, "When"), h("th", {}, "Now"), h("th", {}, "Last time"), h("th", {}, "")),
        rows.flat()))
      : h("p", { class: "muted" }, "Nothing on the list yet. Add one, or pick a ready-made one above."));
}

// A task that reads the program's last lines and says why it won't stay up.
function askAbout(p, w) {
  const text = "The program \"" + p.name + "\" (started with `" + (p.start || "docker start " + p.watch) + "`) keeps stopping. Its last output was:\n\n```\n" + w.last_output + "\n```\n\nWhy does it stop, and how do I fix it?";
  act(async () => {
    const t = await api("POST", "/api/tasks", { project: currentProject || "inbox", title: "Why does " + p.name + " keep stopping?", spec: text, queue: true });
    location.hash = "#/tasks/" + t.id;
  }, "Asked a model")();
}
