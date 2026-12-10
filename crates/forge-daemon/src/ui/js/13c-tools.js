// ---------- Library › Tools, This PC › History and Environments ----------

// Ready-made commands for the programs on this PC, My tools and every
// project's saved commands: pick one, fill in what it needs, and it runs in
// the Terminal panel, where you can answer it or type more.

const RISK_WORDS = { safe: "Safe", asks_first: "Asks first", changes: "Changes things" };
const RISK_HELP = {
  safe: "Only looks: lists, logs, versions.",
  asks_first: "Starts or opens something, or could take a while.",
  changes: "Changes or removes something: you see the exact command and say yes first.",
};
const tools = { q: "", data: null, open: null, values: {}, picks: {}, preview: {}, sure: null, editing: null, timer: null };

function riskBadge(risk) {
  return h("span", { class: "risk risk-" + risk, title: RISK_HELP[risk] || "" }, RISK_WORDS[risk] || risk);
}

async function copyText(text) {
  try { await navigator.clipboard.writeText(text); toast("Copied"); }
  catch { toast("Your browser would not copy it: select the command and copy it by hand", true); }
}

// A tool's key: built-ins by id, saved ones by where they live and name.
function toolKey(t) { return t.id ? "b:" + t.id : (t.project ? "p:" + t.project + ":" + t.name : "m:" + t.name); }

async function loadTools() {
  tools.data = await api("GET", "/api/tools?q=" + encodeURIComponent(tools.q));
}

async function toolsPage() {
  await loadTools();
  const list = h("div", { id: "tools-list" });
  const search = h("input", { type: "search", class: "tools-search", value: tools.q, placeholder: "What do you want to do? e.g. why did my container stop, free up space, clone an environment",
    "aria-label": "Search the tools", oninput: (e) => {
      tools.q = e.target.value;
      clearTimeout(tools.timer);
      tools.timer = setTimeout(async () => { try { await loadTools(); refill(list, ...toolsList()); } catch (err) { handleError(err); } }, 250);
    } });
  refill(list, ...toolsList());
  return h("div", {},
    h("h1", {}, "Tools"),
    h("p", { class: "muted", style: "margin-top:-8px;max-width:780px" },
      "Ready-made commands for the programs on this PC, your own (My tools) and your projects' saved commands, so you don't have to remember them. ",
      "Pick one, fill in what it needs, and it runs in the Terminal panel, where you can answer it or type more. ",
      "Tasks can run your saved commands and My tools by name too, and ", h("code", {}, "forge tool"), " finds them from a terminal."),
    search,
    h("div", { class: "row small muted", style: "margin:6px 0 14px;gap:14px" },
      ...Object.keys(RISK_WORDS).map((k) => h("span", {}, riskBadge(k), " " + RISK_HELP[k]))),
    list);
}

function toolsList() {
  const d = tools.data;
  if (!d) return [];
  const out = [];
  const mine = d.mine.map((t) => Object.assign({ risk: "asks_first", group: t.group || "My tools", what: t.note }, t));
  const saved = d.saved.map((t) => Object.assign({ risk: "asks_first", group: t.project, what: t.note }, t));
  out.push(h("div", { class: "card" },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "My tools"),
      h("button", { type: "button", class: "small", onclick: () => { tools.editing = { name: "", command: "", note: "", group: "", conda_env: "", minutes: 10 }; tools.open = null; refill(document.getElementById("tools-list"), ...toolsList()); } }, "+ Add a tool")),
    tools.editing && !tools.editing.from ? myToolForm(tools.editing) : "",
    mine.length ? mine.map((t) => toolRow(t, true)) : h("p", { class: "muted small" }, tools.q ? "None of yours match." : "Commands you use anywhere on this PC. Add one here, or press Save as tool in History or on a built-in tool."),
    h("p", { class: "muted small", style: "margin:8px 0 0" }, "Tools can also be .toml files in ", h("code", {}, d.tools_dir || "the tools folder"),
      ", or in a project's .forge/tools folder (they travel with its git repository). Each file needs a command; name, note, group, conda_env, minutes and every are optional."),
    (d.file_problems || []).map((p) => h("p", { class: "warn small", style: "margin:4px 0 0" }, "Couldn't read " + p))));
  if (saved.length) {
    out.push(h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "Saved in your projects"),
      h("p", { class: "muted small" }, "Each project's saved commands run in its folder. Edit them on the project's page."),
      saved.map((t) => toolRow(t, false))));
  }
  const groups = [];
  for (const t of d.tools) {
    let g = groups.find((x) => x.name === t.group);
    if (!g) groups.push(g = { name: t.group, tools: [] });
    g.tools.push(t);
  }
  if (tools.q.trim() && d.tools.length) {
    out.push(h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "Best matches"), d.tools.slice(0, 12).map((t) => toolRow(t, false))));
  } else {
    for (const g of groups) out.push(h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, g.name), g.tools.map((t) => toolRow(t, false))));
  }
  if (tools.q.trim() && !d.tools.length && !mine.length && !saved.length) out.push(empty("Nothing matches. Try other words, such as logs, restart, space or environment."));
  return out;
}

function toolRow(t, mine) {
  const key = toolKey(t);
  const open = tools.open === key;
  const missing = t.have === false;
  const head = h("button", { type: "button", class: "tool-row" + (open ? " on" : ""), "aria-expanded": open ? "true" : "false",
    onclick: () => { tools.open = open ? null : key; tools.sure = null; tools.editing = null; refill(document.getElementById("tools-list"), ...toolsList()); } },
    h("span", { class: "tool-name" }, t.name),
    h("span", { class: "muted small tool-what" }, missing ? (t.needs + " isn't on this PC") : (t.what || t.command)),
    t.conda_env ? h("span", { class: "chip small" }, "conda: " + t.conda_env) : "",
    t.every_words ? h("span", { class: "chip small", title: "Runs by itself; see Schedules" }, "⏱ " + t.every_words) : "",
    t.file ? h("span", { class: "chip small", title: t.file }, "file") : "",
    riskBadge(t.risk));
  return h("div", { class: "tool" + (missing ? " missing" : "") }, head,
    open ? (tools.editing && tools.editing.from === key ? myToolForm(tools.editing) : toolForm(t, mine)) : "");
}

// The values a tool needs, the exact command, and Run / Copy / Save.
function toolForm(t, mine) {
  const key = toolKey(t);
  const vals = tools.values[key] = tools.values[key] || {};
  const pre = h("pre", { class: "tool-line" }, tools.preview[key] || t.command);
  const missingNote = h("div", { class: "muted small" });
  const update = async () => {
    try {
      const r = await api("POST", "/api/tools/preview", { command: t.command, values: vals, conda_env: t.conda_env || "" });
      tools.preview[key] = r.line || "";
      pre.textContent = r.line || t.command;
      missingNote.textContent = r.line ? "" : (r.missing || "");
    } catch (e) { handleError(e); }
  };
  const inputs = (t.slots || []).map((s) => {
    if (!(s.label in vals) && s.default) vals[s.label] = s.default;
    if (s.pick) return h("div", {}, h("label", {}, s.label), pickBox(s, vals, update));
    return field(s.label, h("input", { type: "text", value: vals[s.label] || "", placeholder: s.default || "", oninput: (e) => { vals[s.label] = e.target.value; update(); } }));
  });
  const folder = h("input", { type: "text", "data-keep": "tool-folder", placeholder: t.pc ? "Its home folder on " + t.pc + " (or a folder there)" : t.project ? "The project's folder" : "Forge's data folder (or a folder on this PC)" });
  update();
  const run = async () => {
    const r = await api("POST", "/api/tools/run", { command: t.command, values: vals, conda_env: t.conda_env || "", name: t.name, folder: folder.value, project: t.project || currentProject || null });
    openTerminal(r.id);
    tools.sure = null;
    return r;
  };
  const sure = tools.sure === key;
  const runBtn = t.have === false ? h("button", { type: "button", disabled: true }, "Not on this PC")
    : t.risk === "changes" && !sure
      ? h("button", { type: "button", class: "primary", onclick: () => { tools.sure = key; refill(document.getElementById("tools-list"), ...toolsList()); } }, "Run in Terminal…")
      : h("button", { type: "button", class: t.risk === "changes" ? "danger" : "primary", onclick: act(run, "Running in the Terminal panel") }, t.risk === "changes" ? "Yes, run it" : "Run in Terminal");
  const actions = [runBtn,
    h("button", { type: "button", onclick: () => copyText(pre.textContent) }, "Copy"),
    mine && t.file ? h("span", { class: "muted small" }, "Kept in " + t.file + ": change it there.")
      : mine ? h("button", { type: "button", onclick: () => { tools.editing = Object.assign({ from: key }, t); refill(document.getElementById("tools-list"), ...toolsList()); } }, "Edit")
      : h("button", { type: "button", onclick: () => { tools.editing = { from: key, name: t.name, command: t.command, note: t.what || "", group: t.group || "", conda_env: t.conda_env || "", minutes: 10, add: true }; refill(document.getElementById("tools-list"), ...toolsList()); } }, "Save to My tools…")];
  if (mine && !t.file) actions.push(h("button", { type: "button", title: "Move it to a .toml file in Forge's tools folder, to keep in git, share, or edit by hand",
    onclick: act(async () => api("POST", "/api/tools/mine/to-file", { name: t.name }), (r) => "Now kept in " + r.file) }, "Keep as a file"));
  if (mine && !t.file) actions.push(h("button", { type: "button", class: "danger", onclick: act(async () => {
    const left = tools.data.mine.filter((x) => x.name !== t.name);
    await api("POST", "/api/tools/mine", { tools: left });
    tools.open = null;
  }, "Removed from My tools") }, "Remove"));
  return h("div", { class: "tool-form" },
    t.what && t.what !== t.command ? h("p", { class: "small", style: "margin:0 0 8px" }, t.what) : "",
    inputs.length ? h("div", { class: "grid tool-values" }, inputs) : "",
    field("Runs in", folder),
    h("label", {}, "The exact command"), pre, missingNote,
    sure ? h("p", { class: "warn small" }, "This changes things on this PC. Check the command above, then press Yes, run it.") : "",
    h("div", { class: "row" }, ...actions));
}

// A list to pick from, filled from this PC (containers, environments, models).
function pickBox(s, vals, update) {
  const box = h("select", { onchange: (e) => { vals[s.label] = e.target.value; update(); } }, h("option", { value: "" }, "Loading…"));
  const fill = (list, err) => {
    refill(box, h("option", { value: "" }, err ? "Couldn't list them: type below" : list.length ? "Pick one…" : "None on this PC"),
      ...list.map((v) => h("option", { value: v, selected: vals[s.label] === v }, v)));
    if (err) box.after(h("input", { type: "text", value: vals[s.label] || "", placeholder: s.label, oninput: (e) => { vals[s.label] = e.target.value; update(); } }), h("div", { class: "muted small" }, err));
  };
  const cached = tools.picks[s.pick];
  if (cached && Date.now() - cached.at < 30000) setTimeout(() => fill(cached.values, cached.error), 0);
  else {
    api("GET", "/api/tools/pick/" + encodeURIComponent(s.pick)).then((r) => {
      tools.picks[s.pick] = { at: Date.now(), values: r.values || [], error: r.error };
      fill(r.values || [], r.error);
    }).catch((e) => fill([], e.message));
  }
  return box;
}

// Add or change one of My tools.
function myToolForm(e) {
  const name = h("input", { type: "text", value: e.name || "", placeholder: "e.g. Open WebUI logs" });
  const command = h("textarea", { rows: 2, spellcheck: "false", placeholder: "e.g. docker logs -f --tail 100 {pick:containers}" }, e.command || "");
  const note = h("input", { type: "text", value: e.note || "", placeholder: "What it does, in a few words" });
  const group = h("input", { type: "text", value: e.group || "", placeholder: "e.g. Docker" });
  const env = h("select", {}, h("option", { value: "" }, "None"), ...(condaCache.names || []).map((n) => h("option", { value: n, selected: n === e.conda_env }, n)));
  if (!condaCache.names) condaNames().then((names) => refill(env, h("option", { value: "" }, "None"), ...names.map((n) => h("option", { value: n, selected: n === e.conda_env }, n))));
  const minutes = h("input", { type: "number", min: 1, max: 120, value: e.minutes || 10 });
  const every = h("input", { type: "text", value: e.every || "", title: e.every_words || "", placeholder: "Only when I run it, or e.g. every sunday at 9am" });
  const save = act(async () => {
    const tool = { name: name.value, command: command.value, note: note.value, group: group.value, conda_env: env.value, minutes: Number(minutes.value) || 10, every: every.value };
    if (e.add || !e.from) {
      await api("POST", "/api/tools/mine/add", tool);
    } else {
      const list = tools.data.mine.map((x) => (x.name === e.name ? tool : x));
      await api("POST", "/api/tools/mine", { tools: list });
    }
    tools.editing = null;
    tools.open = "m:" + tool.name;
  }, "Saved to My tools");
  return h("div", { class: "tool-form" },
    h("div", { class: "grid tool-values" }, field("Name", name), field("Group", group), field("Runs in conda environment", env), field("Time limit (minutes)", minutes),
      field("Runs by itself", every)),
    field("Command", command),
    h("p", { class: "muted small", style: "margin:2px 0 8px" }, "Use {ask:Name} for a value to type each time ({ask:Lines|200} gives a default), or {pick:Name=list} to pick from ",
      (tools.data ? tools.data.picks : []).map((p) => p.kind).join(", "), "."),
    field("Note", note),
    h("div", { class: "row" }, h("button", { type: "button", class: "primary", onclick: save }, "Save"),
      h("button", { type: "button", onclick: () => { tools.editing = null; refill(document.getElementById("tools-list"), ...toolsList()); } }, "Cancel")));
}

// ---------- the command history ----------

const hist = { q: "", who: "", rows: null, more: false, saving: null, timer: null };

async function loadHistory(older) {
  const before = older && hist.rows && hist.rows.length ? "&before=" + hist.rows[hist.rows.length - 1].id : "";
  const r = await api("GET", "/api/history?q=" + encodeURIComponent(hist.q) + "&who=" + hist.who + before);
  hist.rows = older ? hist.rows.concat(r.commands) : r.commands;
  hist.more = r.more;
}

// Run a command from the history again, where it ran: its folder, or its
// container if that still runs.
function rerun(c) {
  const body = { command: c.command, source: c.source || "" };
  if (c.contained) { body.shell = "container"; body.container = c.place; }
  else body.folder = c.place;
  return openShell(body);
}

function saveAsTool(c) {
  const name = h("input", { type: "text", "data-keep": "hist-save-name", value: c.source || "", placeholder: "A name, e.g. Rebuild the index" });
  const where = h("select", {}, h("option", { value: "" }, "My tools"), ...((projectsCache && projectsCache.projects) || []).map((p) => h("option", { value: p.name }, "Project " + p.name)));
  return h("div", { class: "row tool-save" }, name, where,
    h("button", { type: "button", class: "primary small", onclick: act(async () => {
      if (!name.value.trim()) throw new Error("Give it a name first.");
      await api("POST", "/api/tools/mine/add", { name: name.value, command: c.command, note: "", minutes: 10, project: where.value || null });
      hist.saving = null;
    }, () => "Saved: find it in Library › Tools") }, "Save"),
    h("button", { type: "button", class: "small", onclick: () => { hist.saving = null; render(); } }, "Cancel"));
}

function resultOf(c) {
  if (!c.ended_at) return h("span", { class: "pill running" }, "running");
  if (c.exit_code === 0) return h("span", { class: "pill done" }, "worked");
  if (c.exit_code === null || c.exit_code === undefined) return h("span", { class: "muted small" }, "ended");
  return h("span", { class: "pill failed" }, "exit " + c.exit_code);
}

async function historyPage() {
  await loadHistory(false);
  const q = h("input", { type: "search", "data-keep": "hist-q", value: hist.q, style: "max-width:420px", placeholder: "Find a command, e.g. docker, pytest, a folder", "aria-label": "Search the history",
    oninput: (e) => { hist.q = e.target.value; clearTimeout(hist.timer); hist.timer = setTimeout(() => render(), 300); } });
  const who = select([["", "Everyone"], ["tasks", "Tasks"], ["you", "You"]], hist.who, { "aria-label": "Who ran it", style: "width:auto", onchange: (e) => { hist.who = e.target.value; render(); } });
  const rows = hist.rows.map((c) => h("tr", {},
    h("td", { class: "small nowrap", title: new Date(c.started_at).toLocaleString() }, ago(c.started_at)),
    h("td", { class: "small" }, c.task_id ? h("a", { href: "#/tasks/" + c.task_id }, c.task_title || "Task " + c.task_id) : "You", c.source ? h("div", { class: "muted small" }, c.source) : ""),
    h("td", {}, h("code", { class: "hist-cmd", title: c.command }, c.command),
      c.tail ? h("details", { class: "small" }, h("summary", {}, c.last_line || "What it printed"), h("pre", { class: "hist-tail" }, c.tail)) : (c.last_line ? h("div", { class: "muted small" }, c.last_line) : "")),
    h("td", { class: "muted small", title: c.place }, c.contained ? "container " + c.place : c.place),
    h("td", {}, resultOf(c)),
    h("td", { class: "nowrap" },
      h("button", { type: "button", class: "small", title: "Run it again in the Terminal panel, where it ran", onclick: act(() => rerun(c), "Running again in the Terminal panel") }, "Rerun"),
      h("button", { type: "button", class: "small", onclick: () => copyText(c.command) }, "Copy"),
      h("button", { type: "button", class: "small", onclick: () => { hist.saving = c.id; render(); } }, "Save as tool"),
      hist.saving === c.id ? saveAsTool(c) : "")));
  return h("div", {},
    h("h1", {}, "Command history"),
    h("p", { class: "muted", style: "margin-top:-8px;max-width:780px" },
      "Every command a task ran, every tool and saved command you ran, and what your shells ran first, kept 90 days. ",
      "Rerun opens it in the Terminal panel where it ran; Save as tool keeps it in Library › Tools, or with a project."),
    h("div", { class: "row", style: "margin-bottom:10px" }, q, who),
    rows.length ? h("div", { class: "table-wrap" }, h("table", { class: "hist" },
      h("tr", {}, h("th", {}, "When"), h("th", {}, "Who"), h("th", {}, "Command"), h("th", {}, "Where"), h("th", {}, "Result"), h("th", {}, "")), rows))
      : empty(hist.q || hist.who ? "Nothing matches." : "No commands yet. They show here as tasks and you run them."),
    hist.more ? h("button", { type: "button", onclick: act(() => loadHistory(true).then(() => {})) }, "Older") : "");
}

// ---------- conda environments ----------

const condaCache = { names: null, at: 0, loading: null };
async function condaNames() {
  if (condaCache.names && Date.now() - condaCache.at < 60000) return condaCache.names;
  if (!condaCache.loading) {
    condaCache.loading = api("GET", "/api/conda").then((r) => {
      condaCache.names = (r.envs || []).map((e) => e.name);
      condaCache.at = Date.now();
      return condaCache.names;
    }).catch(() => (condaCache.names = [])).finally(() => { condaCache.loading = null; });
  }
  return condaCache.loading;
}

function sizeText(n) {
  if (n === null || n === undefined) return null;
  if (n >= 1e9) return (n / 1e9).toFixed(1) + " GB";
  if (n >= 1e6) return Math.round(n / 1e6) + " MB";
  return Math.max(1, Math.round(n / 1e3)) + " KB";
}

const envs = { packages: {}, sure: null, exported: {}, timer: null, tries: 0, where: false };

// Tell Forge where conda is installed (kept for next time); empty looks again.
function condaWhereForm(chosen) {
  const folder = h("input", { type: "text", value: chosen || "", placeholder: "e.g. D:\\miniconda3", style: "min-width:320px" });
  return h("div", { class: "row", style: "margin-top:6px" }, folder,
    h("button", { type: "button", class: "small primary", onclick: act(async () => {
      const r = await api("POST", "/api/conda/where", { folder: folder.value });
      envs.where = false;
      condaCache.names = null;
      return r;
    }, (r) => r.root ? "Using conda in " + r.root : "Forge will look for conda itself") }, "Use this folder"),
    chosen ? h("button", { type: "button", class: "small", onclick: act(async () => {
      const r = await api("POST", "/api/conda/where", { folder: "" });
      envs.where = false;
      return r;
    }, "Forge will look for conda itself") }, "Let Forge look") : "");
}

async function environmentsPage() {
  const d = await api("GET", "/api/conda");
  clearTimeout(envs.timer);
  if (d.sizes_pending && envs.tries++ < 15) envs.timer = setTimeout(() => view.name === "environments" && render(), 2000);
  if (!d.sizes_pending) envs.tries = 0;
  if (!d.found) {
    return h("div", {}, h("h1", {}, "Environments"),
      h("div", { class: "card" }, h("p", {}, "Forge can't find conda on this PC."),
        h("p", { class: "muted small" }, "It looks on PATH, in conda's own list of environments, in the registry, and for miniconda3, anaconda3 and miniforge3 in your user folder on every drive. ",
          "If conda is somewhere else, tell Forge where: run ", h("code", {}, "conda env list"), " and paste the folder shown for base."),
        condaWhereForm(d.chosen)));
  }
  condaCache.names = d.envs.map((e) => e.name);
  condaCache.at = Date.now();
  const rows = d.envs.map((e) => {
    const sure = envs.sure === e.name;
    const pk = envs.packages[e.name];
    const used = e.used_by.length ? e.used_by.join(", ") : h("span", { class: "muted" }, "nothing saved");
    return [h("tr", {},
      h("td", {}, h("strong", {}, e.name), e.base ? h("span", { class: "chip small", style: "margin-left:6px" }, "base") : "", h("div", { class: "muted small", title: e.path }, e.path)),
      h("td", {}, e.python || h("span", { class: "muted" }, "none")),
      h("td", {}, String(e.packages)),
      h("td", { class: "nowrap" }, sizeText(e.size) || h("span", { class: "muted small" }, "working out…")),
      h("td", { class: "small" }, used),
      h("td", { class: "nowrap" },
        h("button", { type: "button", class: "small primary", title: "A shell inside this environment, in the Terminal panel", onclick: act(() => openShell({ conda_env: e.name, source: "conda " + e.name }), "Shell open") }, "Terminal"),
        h("button", { type: "button", class: "small", onclick: act(async () => {
          envs.packages[e.name] = pk ? null : (await api("GET", "/api/conda/" + encodeURIComponent(e.name) + "/packages")).packages;
        }) }, pk ? "Hide packages" : "Packages"),
        h("button", { type: "button", class: "small", title: "Keep its .yml in Forge's data folder, to make it again", onclick: act(async () => {
          const r = await api("POST", "/api/conda/" + encodeURIComponent(e.name) + "/export");
          envs.exported[e.name] = r.file;
          return r;
        }, (r) => "Exported to " + r.file) }, "Export"),
        e.base ? "" : sure
          ? h("button", { type: "button", class: "small danger", onclick: act(async () => { const r = await api("POST", "/api/conda/" + encodeURIComponent(e.name) + "/remove"); envs.sure = null; return r; }, (r) => "Removed " + r.removed + "; its .yml is kept at " + r.exported) }, "Yes, remove " + e.name)
          : h("button", { type: "button", class: "small danger", onclick: () => { envs.sure = e.name; render(); } }, "Remove…"))),
    sure ? h("tr", {}, h("td", { colspan: 6 }, h("p", { class: "warn small", style: "margin:0" },
      "Remove " + e.name + "? Forge keeps its .yml in " + d.exports + " first, so you can make it again with conda env create -f. ",
      e.used_by.length ? "These run in it and will stop working: " + e.used_by.join(", ") + "." : ""))) : "",
    envs.exported[e.name] ? h("tr", {}, h("td", { colspan: 6, class: "muted small" }, "Exported to " + envs.exported[e.name])) : "",
    pk ? h("tr", {}, h("td", { colspan: 6 }, h("div", { class: "env-packages" }, pk.map((p) => h("span", { class: "chip small", title: p.channel }, p.name + " " + p.version))))) : ""];
  });
  return h("div", {},
    h("h1", {}, "Environments"),
    h("p", { class: "muted", style: "margin-top:-8px;max-width:780px" },
      "Your conda environments on this PC, outside Docker. Open a shell inside one, see what's installed, keep its .yml, or remove it (never base, and its .yml is kept first). ",
      "Saved commands and My tools can run in one: pick it when you save them."),
    h("div", { class: "row", style: "margin-bottom:10px" },
      h("span", { class: "muted small" }, d.envs.length + " environments · " + (sizeText(d.total_size) || "0 KB") + (d.sizes_pending ? " so far" : "") + " · conda in " + d.root),
      h("button", { type: "button", class: "small", title: "Point Forge at a different conda install", onclick: () => { envs.where = !envs.where; render(); } }, "Change"),
      h("a", { href: "#/tools", class: "button small", onclick: () => { tools.q = "conda"; } }, "Make, copy or update one"),
      h("button", { type: "button", class: "small", onclick: act(async () => {
        const r = await api("POST", "/api/tools/run", { command: "conda clean --all -y", values: {}, name: "Clean conda's cache" });
        openTerminal(r.id);
      }, "Cleaning conda's cache in the Terminal panel") }, "Clean conda's cache")),
    envs.where ? h("div", { class: "card", style: "margin-bottom:10px" }, condaWhereForm(d.chosen)) : "",
    h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Environment"), h("th", {}, "Python"), h("th", {}, "Packages"), h("th", {}, "Size"), h("th", {}, "Used by"), h("th", {}, "")),
      rows.flat())));
}
