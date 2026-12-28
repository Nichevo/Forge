// ---------- project views ----------

function projectHeader(p, cur) {
  return h("div", { class: "phead", style: "--pc:" + p.color },
    h("div", { class: "row spread" },
      h("h1", {}, p.name),
      h("span", { class: "row" },
        h("span", { class: "pill prio-" + p.priority, title: "Which project's work starts first" }, p.priority + " priority"),
        p.root && h("button", { type: "button", class: "small", title: "Edit the project's files on the Code page, alongside its agents", onclick: () => openInCode(p.root) }, "Open in Code"),
        h("a", { class: "button small", href: "#/projects/" + encodeURIComponent(p.name) }, "Project settings"))),
    h("div", { class: "muted small mono" },
      (p.root || "No folder: tasks work in their own scratch folder") + (p.check ? " · check: " + p.check : "")),
    h("div", { class: "muted small" },
      [p.done + " done", monthCost(p.cost_month, cur), p.defaults.role && "role " + p.defaults.role, p.defaults.backend && "on " + p.defaults.backend].filter(Boolean).join(" · ")));
}

// Runs a day over the last 30 days, as a small bar sparkline (V8).
function sparkline(days) {
  if (!days || !days.some((n) => n > 0)) return h("div", { class: "muted small" }, "No runs in 30 days");
  const max = Math.max(...days), W = 120, H = 22, bw = W / days.length;
  const total = days.reduce((a, b) => a + b, 0);
  return h("div", { class: "row small muted", style: "gap:6px" },
    svgEl("svg", { class: "spark", viewBox: "0 0 " + W + " " + H, width: W, height: H, role: "img", "aria-label": total + (total === 1 ? " run" : " runs") + " in the last 30 days" },
      days.map((n, i) => n > 0 && svgEl("rect", { x: (i * bw + 0.5).toFixed(1), width: Math.max(bw - 1, 1).toFixed(1), y: (H - Math.max(2, H * n / max)).toFixed(1), height: Math.max(2, H * n / max).toFixed(1) }))),
    total + (total === 1 ? " run" : " runs") + " in 30 days");
}

function projectExtras(p) {
  return h("div", { class: "row", style: "gap:16px;flex-wrap:wrap;margin-top:8px" },
    h("a", { href: "#/tasks" }, p.tasks + " task" + (p.tasks === 1 ? "" : "s")),
    h("a", { href: "#/epics" }, p.epics + " epic" + (p.epics === 1 ? "" : "s")),
    h("a", { href: "#/schedules" }, p.next_schedule ? "Next schedule: " + p.next_schedule.title + ", " + p.next_schedule.local : p.schedules + " schedule" + (p.schedules === 1 ? "" : "s")),
    h("a", { href: "#/memory" }, "Memory"));
}

// Add a project, or change its folder, colour, priority and defaults.
async function projectSettings(name) {
  const isNew = name === "new";
  const data = await loadProjects(true);
  const p = isNew ? { name: "", root: "", check: "", color: "#2f6fb0", priority: "normal", defaults: {} } : data.projects.find((x) => x.name === name);
  if (!p) return empty("No project named " + name + ".");
  const nameIn = h("input", { value: p.name, placeholder: "e.g. Recipe app", disabled: !isNew });
  const root = h("input", { value: p.root || "", placeholder: "D:\\code\\recipe-app (optional)" });
  const check = h("input", { value: p.check || "", placeholder: "e.g. cargo test (optional)" });
  const setup = h("input", { value: p.defaults.setup || "", placeholder: "e.g. npm ci && copy ..\\.env .env (optional)" });
  const color = h("input", { type: "color", value: p.color });
  const prio = select([["high", "High: its work starts first"], ["normal", "Normal"], ["low", "Low: when nothing else is waiting"]], p.priority);
  const role = select(await roleOptions(), p.defaults.role || "");
  const backend = select([["", "Wherever there is room"], ...(status.backends || []).map((b) => [b.name, b.name + (b.cloud ? " (cloud)" : "")])], p.defaults.backend || "");
  const python = select(await pythonOptions(), p.defaults.python || "");
  const ownFacts = h("input", { type: "checkbox", style: "width:auto", checked: p.defaults.memory_only_own ? "checked" : null });
  const keepSummary = h("input", { type: "checkbox", style: "width:auto", checked: p.defaults.summary_off ? null : "checked" });
  const group = h("input", { list: "project-groups-set", value: p.group || "", placeholder: "e.g. Coding (optional: Forge picks one)" });
  const groupList = h("datalist", { id: "project-groups-set" }, [...new Set(data.projects.map((x) => x.group).filter(Boolean))].map((g) => h("option", { value: g })));
  return h("div", {},
    h("h1", {}, isNew ? "New project" : "Project settings"),
    h("div", { class: "card form" },
      field("Name", nameIn),
      field("Folder its tasks work in. A git repository gets a branch per task.", root),
      field("Check command, run when a task finishes", check),
      field("Setup script, run in each task's new folder before the model starts", setup),
      h("p", { class: "muted small", style: "margin:-4px 0 8px" }, "For a git project each task gets a fresh copy, so put what that copy needs here: install packages, copy a .env, set its port. It runs on this PC in the new folder and gets FORGE_TASK_ID, FORGE_TASK_PATH, FORGE_REPO_PATH, FORGE_BRANCH and FORGE_PORT (a port just for that task). If it fails the task still runs and is told what went wrong."),
      h("div", { class: "row", style: "gap:16px;flex-wrap:wrap" },
        field("Colour", color),
        h("div", { class: "grow" }, field("Priority", prio)),
        h("div", { class: "grow" }, field("Group on the Tasks page", group), groupList)),
      h("h3", {}, "Defaults for new tasks"),
      !isNew && h("label", { class: "row small", style: "gap:6px;margin:0 0 8px" },
        h("input", { type: "checkbox", style: "width:auto", checked: (await importantNames()).projects.includes(p.name) || null,
          onchange: (e) => setImportantName("project", p.name, e.target.checked)() }),
        "Results are important by default: they stay at the top of To read until read, and ping your phone"),
      h("div", { class: "row", style: "gap:12px;flex-wrap:wrap" },
        h("div", { class: "grow" }, field("Role", role)),
        h("div", { class: "grow" }, field("Where it runs", backend)),
        h("div", { class: "grow" }, field("Python", python))),
      h("label", { class: "row small", style: "gap:6px;margin:8px 0 0" }, ownFacts,
        "Memory: give its tasks only facts kept to this project, not the facts for every task"),
      h("label", { class: "row small", style: "gap:6px;margin:8px 0 0" }, keepSummary,
        "Keep its summary up to date: a local model rewrites it after work finishes, when the PC is quiet"),
      h("div", { class: "row", style: "margin-top:12px" },
        h("button", { class: "primary", onclick: act(async () => {
          const r = await api("POST", "/api/projects", {
            name: nameIn.value, root: root.value, check: check.value, color: color.value, priority: prio.value,
            defaults: { role: role.value || null, backend: backend.value || null, python: python.value || null, profile: p.defaults.profile || null, memory_only_own: ownFacts.checked, summary_off: !keepSummary.checked, setup: setup.value.trim() || null },
          });
          if (group.value.trim() !== (p.group || "")) await api("POST", "/api/projects/" + encodeURIComponent(r.name) + "/group", { group: group.value });
          await loadProjects(true);
          setProject(r.name);
          location.hash = "#/";
          return r;
        }, isNew ? "Project added" : "Saved") }, isNew ? "Add project" : "Save"),
        h("a", { href: "#/", class: "small" }, "Cancel"))),
    !isNew && p.root && await guardrailsCard({ project: p.name }),
    h("p", { class: "muted small" }, "Priority: when a GPU frees up, the next task comes from the highest-priority project with work waiting. Projects at the same level take turns, and a task that has waited two hours moves up a level, so nothing waits forever. Use Do this next on a task to start it ahead of the queue."),
    !isNew && h("h2", {}, "Rules"),
    !isNew && h("p", { class: "muted small" }, "Every task in this project is told to follow these."),
    !isNew && await rulesCard(p.name),
    !isNew && p.root && h("p", {}, h("button", { type: "button", onclick: () => openInCode(p.root) }, "Open in Code"), h("span", { class: "muted small" }, " Edit its files yourself; its tasks see what you have open.")),
    !isNew && p.root && h("h2", {}, "Saved commands"),
    !isNew && p.root && await savedCommandsCard(p.name, true),
    !isNew && p.root && h("h2", {}, "Files tasks leave alone"),
    !isNew && p.root && await ignoreCard(p.name),
    !isNew && p.root && h("h2", {}, "Task branches"),
    !isNew && p.root && branchesCard(p.name));
}

// Saved commands: the commands you run again and again for a project,
// run with a click in its folder, in the background with a time limit.
// {ask:Name} asks for a value each time. Tasks in the project are told
// about them. Editable on the project's settings; run from its Inbox too.
const commandValues = {};
async function savedCommandsCard(project, editable) {
  const enc = encodeURIComponent(project);
  const r = await api("GET", `/api/projects/${enc}/commands`);
  if (!editable && !r.commands.length) return "";
  const runRow = (c, i) => {
    const asks = r.asks[i] || [];
    const inputs = asks.map((a) => {
      const k = project + ":" + c.name + ":" + a;
      const el = h("input", { placeholder: a, "data-keep": "cmdv-" + k, style: "width:140px" });
      el.addEventListener("input", () => { commandValues[k] = el.value; });
      if (commandValues[k]) el.value = commandValues[k];
      return [a, el];
    });
    return h("div", { class: "row", style: "gap:8px;margin:4px 0" },
      h("button", { class: "small primary", title: c.command, onclick: act(() => api("POST", `/api/projects/${enc}/commands/run`, {
        name: c.name, values: Object.fromEntries(inputs.map(([a, el]) => [a, el.value])) }), "Running " + c.name) }, "▶ " + c.name),
      inputs.map(([, el]) => el),
      h("code", { class: "small muted" }, shortText(c.command, 70)),
      c.note && h("span", { class: "muted small" }, c.note));
  };
  const runs = r.runs.length ? h("div", { style: "margin-top:8px" }, r.runs.slice(0, 5).map((x) =>
    h("details", { class: "small cmd-run", "data-keep": "cmdrun-" + x.id },
      h("summary", {}, pill(x.state === "passed" ? "done" : x.state === "running" ? "running" : "failed"), " ", x.name, " · ", ago(x.started),
        x.finished ? " · " + secs(new Date(x.finished) - new Date(x.started)) : "", x.state === "timed out" ? " · stopped at its time limit" : ""),
      h("div", { class: "muted mono" }, x.command),
      h("pre", { class: "small" }, x.output || (x.state === "running" ? "Running…" : "(no output)"))))) : null;
  if (!editable) {
    return h("div", { class: "card", style: "margin-top:10px" },
      h("div", { class: "row spread" }, h("strong", {}, "Saved commands"), h("a", { class: "small", href: "#/projects/" + enc }, "Change")),
      r.commands.map(runRow), runs);
  }
  // Editing: one row per command, and an empty row to add one.
  const rows = [...r.commands, { name: "", command: "", minutes: 10, note: "" }].map((c) => ({
    name: h("input", { value: c.name, placeholder: "Test" }),
    command: h("input", { value: c.command, placeholder: "cargo test {ask:Which test}", class: "mono grow" }),
    minutes: h("input", { type: "number", min: "1", max: "120", value: String(c.minutes || 10), style: "width:70px", title: "Minutes before it is stopped" }),
    note: h("input", { value: c.note || "", placeholder: "note (optional)" }),
  }));
  const save = act(async () => {
    const list = rows.filter((x) => x.name.value.trim() || x.command.value.trim())
      .map((x) => ({ name: x.name.value, command: x.command.value, minutes: Number(x.minutes.value) || 10, note: x.note.value }));
    const out = await api("POST", `/api/projects/${enc}/commands`, { commands: list });
    render();
    return out;
  }, "Saved");
  return h("div", { class: "card" },
    h("p", { class: "small muted", style: "margin-top:0" }, "Run in " + (r.folder || "the project's folder") + " on this PC, in the background, stopped after its minutes. Write {ask:Name} where a value goes; it is asked for each time (values can't hold shell characters). Tasks in this project are told these too, so they use the same commands."),
    h("table", { class: "small" }, h("tr", {}, h("th", {}, "Name"), h("th", {}, "Command"), h("th", {}, "Minutes"), h("th", {}, "Note")),
      rows.map((x) => h("tr", {}, h("td", {}, x.name), h("td", { style: "width:50%" }, x.command), h("td", {}, x.minutes), h("td", {}, x.note)))),
    h("div", { class: "row", style: "margin-top:8px" }, h("button", { class: "primary small", onclick: save }, "Save commands")),
    r.commands.length > 0 && h("div", { style: "margin-top:10px" }, h("strong", { class: "small" }, "Run now"), r.commands.map(runRow)),
    runs);
}

// The project's .forgeignore, edited in the window.
async function ignoreCard(project) {
  const r = await api("GET", `/api/projects/${encodeURIComponent(project)}/ignore`);
  if (!r.available) return "";
  const box = h("textarea", { rows: 5, class: "mono", "data-keep": "ignore-" + project, placeholder: "secrets/\n*.pem\n/private-notes.md" });
  box.value = r.text;
  return h("div", { class: "card" },
    h("p", { class: "small muted", style: "margin-top:0" },
      "One pattern per line, as in .gitignore: a folder ends with /, * matches any name, a leading / means only at the top, and ! makes an exception. Tasks cannot read, list, search or change what is listed, the code map leaves it out, and a command that names one of these paths asks you first. Saved as " + r.path + "."),
    box,
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary small", onclick: act(() => api("POST", `/api/projects/${encodeURIComponent(project)}/ignore`, { text: box.value }),
        (x) => x.patterns.length ? "Saved: " + x.patterns.length + " pattern" + (x.patterns.length === 1 ? "" : "s") : "Saved: nothing is left out") }, "Save")));
}

// Forge's branches for this project's tasks, to tidy up old ones.
function branchesCard(project) {
  const box = h("div", { class: "card" }, h("div", { class: "muted small" }, "Loading branches…"));
  const url = `/api/projects/${encodeURIComponent(project)}/branches`;
  api("GET", url).then((r) => {
    if (!r.available) return refill(box, h("div", { class: "muted small" }, r.why));
    const list = r.branches;
    if (!list.length) return refill(box, h("div", { class: "muted small" }, "No task branches. Each task in a git project works on its own forge/task-N branch, and they show here until you delete them."));
    const merged = list.filter((b) => b.merged && !b.in_use);
    refill(box, 
      h("div", { class: "row spread" },
        h("div", { class: "small" }, list.length + " task branch" + (list.length === 1 ? "" : "es") + ", " + merged.length + " already merged"),
        merged.length ? h("button", { class: "small primary", title: "Delete every merged branch whose task is finished, with its folder", onclick: act(() => api("POST", url, {}),
          (x) => "Deleted " + x.deleted.length + " branch" + (x.deleted.length === 1 ? "" : "es") + (x.kept.length ? ", kept " + x.kept.length : "")) }, "Delete merged branches") : ""),
      h("div", { class: "branch-list" }, list.map((b) => h("div", { class: "row spread branch-row" },
        h("div", { class: "grow" },
          h("span", { class: "mono" }, b.name), " ",
          b.merged ? h("span", { class: "pill done" }, "merged") : h("span", { class: "pill" }, b.ahead + " commit" + (b.ahead === 1 ? "" : "s") + " not merged"),
          b.in_use && h("span", { class: "pill attention" }, "in use"),
          h("div", { class: "muted small" },
            (b.task ? h("a", { href: "#/tasks/" + b.task.id }, "Task " + b.task.id + ": " + b.task.title) : "No task") ,
            " · last commit " + ago(new Date(b.last_commit * 1000).toISOString()) + (b.worktree ? " · has a folder" : ""))),
        !b.in_use && h("button", { class: "small" + (b.merged ? "" : " danger"), onclick: act(async () => {
          if (!b.merged && !confirm(`${b.name} has ${b.ahead} commit(s) that are not merged. Delete it anyway? This cannot be undone.`)) throw new Error("Kept.");
          return api("POST", url, { branches: [b.name] });
        }, (x) => x.deleted.length ? "Deleted" : "Kept: " + (x.kept[0] || {}).why) }, "Delete")))));
  }).catch((e) => refill(box, h("div", { class: "bad small" }, e.message)));
  return box;
}

// ---------- rules ----------

// Turn a correction into a rule: edit the wording, choose where it applies.
function ruleEditor(button, text, project) {
  const row = button.closest(".event");
  if (row.querySelector(".rule-editor")) return;
  const box = h("input", { value: text.replace(/^The assumption ".*" is wrong: /, "").split("\n")[0].slice(0, 400) });
  const where = select([[project, "Tasks in " + project], ["", "Tasks in every project"]], project);
  const ed = h("div", { class: "rule-editor" },
    h("div", { class: "small muted" }, "Say it as a rule every task should follow, such as \"Show prices in NZD\"."),
    box,
    h("div", { class: "row", style: "margin-top:6px" }, where,
      h("button", { class: "primary small", onclick: act(async () => {
        await api("POST", "/api/rules", { text: box.value, project: where.value || null });
        ed.remove();
      }, "Saved as a rule") }, "Save rule"),
      h("button", { class: "small", onclick: () => ed.remove() }, "Cancel")));
  row.append(ed);
  box.focus();
}

// The rules for one project ("" for every project), with add and remove.
async function rulesCard(project) {
  const all = await api("GET", "/api/rules");
  const list = project ? (all.projects[project] || []) : all.all;
  const box = h("input", { "data-keep": "rule-new-" + project, placeholder: project ? "e.g. Run cargo fmt before finishing" : "e.g. Show money in NZD" });
  return h("div", { class: "card" },
    list.length ? h("ul", { class: "rules" }, list.map((r) => h("li", { class: "row spread" }, h("span", {}, r),
      h("button", { class: "small danger", onclick: act(() => api("POST", "/api/rules", { text: r, project: project || null, remove: true }), "Removed") }, "Remove"))))
      : h("p", { class: "muted small" }, "No rules yet. Add one here, or use Save as rule on a correction in a task's conversation."),
    h("div", { class: "row", style: "margin-top:8px" }, h("div", { class: "grow" }, box),
      h("button", { onclick: act(async () => { await api("POST", "/api/rules", { text: box.value, project: project || null }); box.value = ""; }, "Rule added") }, "Add rule")),
    project && all.all.length ? h("p", { class: "muted small" }, "Tasks here also follow the " + all.all.length + " rule" + (all.all.length === 1 ? "" : "s") + " for every project, in Settings.") : "");
}

// ---------- mockup studio ----------

// A thumbnail: the screenshot if there is one.
function mockupThumb(m) {
  const img = h("img", { alt: "", class: "thumb" });
  if (m.shot) {
    fetch(`/api/mockups/${m.id}/shot`, { headers: { Authorization: "Bearer " + token } })
      .then((r) => (r.ok ? r.blob() : null))
      .then((b) => { if (b) img.src = URL.createObjectURL(b); });
  }
  return h("div", { class: "thumbbox" }, m.shot ? img : h("span", { class: "muted small" }, "No picture"));
}
function mockupCard(m) {
  return h("a", { class: "mcard", href: "#/mockups/" + m.id },
    mockupThumb(m),
    h("div", { class: "row spread" }, h("strong", {}, m.name.split("/").pop()), pill(m.status)),
    h("div", { class: "muted small" }, (m.project && !currentProject ? m.project + " · " : "") + "#" + m.task_id + " " + (m.task_title || "") + " · v" + m.version));
}
async function taskMockups(id) {
  const list = await api("GET", "/api/mockups?task=" + id);
  if (!list.length) return "";
  return h("div", {}, h("h2", {}, "Mockups"), h("div", { class: "mcards" }, list.map(mockupCard)));
}
async function mockups() {
  const list = (await api("GET", "/api/mockups")).filter((m) => inProject(m.project));
  return h("div", {},
    h("h1", {}, currentProject ? "Mockups in " + currentProject : "Mockups"),
    h("p", { class: "muted" }, "Every HTML mockup a task writes is kept here as a version you can look at, comment on and approve before anything is built. Ask for one with the mockup playbook, or the designer role."),
    list.length ? h("div", { class: "mcards" }, list.map(mockupCard))
      : empty("No mockups yet. Try Playbooks, then mockup."));
}

// The mockup in a sandboxed frame, through a short-lived link: it has no
// network and no access to Forge. A small script in it reports its height
// and, in comment mode, where you clicked.
function mockupFrame(id, onPin) {
  const frame = h("iframe", { sandbox: "allow-scripts", class: "mframe", title: "Mockup preview" });
  const pins = h("div", { class: "pins" });
  const box = h("div", { class: "mbox" }, frame, pins);
  api("POST", `/api/mockups/${id}/ticket`).then((r) => { frame.src = r.url; }).catch(handleError);
  const listener = (e) => {
    if (!document.body.contains(frame)) { removeEventListener("message", listener); return; }
    if (e.source !== frame.contentWindow || !e.data) return;
    if (e.data.forge === "size") frame.style.height = Math.min(Math.max(e.data.h, 300), 5000) + "px";
    if (e.data.forge === "pin" && onPin) onPin(e.data);
  };
  addEventListener("message", listener);
  return { box, frame, pins, mode: (on) => frame.contentWindow && frame.contentWindow.postMessage({ forge: "mode", on }, "*") };
}

let studioState = { commenting: false, compare: "" };
async function studio(id, fresh) {
  if (fresh) studioState = { commenting: false, compare: "" };
  const d = await api("GET", "/api/mockups/" + id);
  const m = d.mockup;
  const open = d.comments.filter((c) => !c.sent);
  const draft = h("textarea", { "data-keep": "pin-" + id, placeholder: "Your comment on the place you clicked" });
  const overall = h("textarea", { "data-keep": "changes-" + id, placeholder: "Overall changes (optional), e.g. Make it feel calmer, fewer colours" });
  let pending = null;
  const pinForm = h("div", { class: "card pinform", hidden: true },
    h("div", { class: "small muted pinwhere" }),
    draft,
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary", onclick: act(async () => {
        if (!pending) throw new Error("Click on the mockup first.");
        await api("POST", `/api/mockups/${id}/comments`, { ...pending, body: draft.value });
        draft.value = ""; pending = null;
        return true;
      }, () => { render(); return "Comment added"; }) }, "Add comment"),
      h("button", { onclick: () => { pending = null; pinForm.hidden = true; } }, "Cancel")));
  const main = mockupFrame(id, (p) => {
    pending = { x: p.x, y: p.y, target: p.target };
    pinForm.hidden = false;
    pinForm.querySelector(".pinwhere").textContent = "On " + p.target;
    draft.focus();
  });
  const drawPins = () => refill(main.pins, ...d.comments.map((c, i) =>
    h("span", { class: "pin" + (c.sent ? " sent" : ""), style: `left:${c.x * 100}%;top:${c.y * 100}%`, title: c.body }, String(i + 1))));
  drawPins();
  main.frame.addEventListener("load", () => main.mode(studioState.commenting));
  const other = studioState.compare && d.versions.find((v) => String(v.id) === studioState.compare);
  const compareSel = select([["", "Compare with…"], ...d.versions.filter((v) => v.id !== m.id).map((v) => [String(v.id), "Version " + v.version])], studioState.compare);
  compareSel.addEventListener("change", () => { studioState.compare = compareSel.value; render(); });
  return h("div", {},
    h("div", { class: "row spread" },
      h("h1", {}, m.name.split("/").pop() + " · v" + m.version),
      h("span", { class: "row" }, pill(m.status), h("a", { href: "#/tasks/" + m.task_id, class: "small" }, "Task #" + m.task_id))),
    h("div", { class: "muted small", style: "margin:-8px 0 12px" }, (d.task ? d.task.project + " · " + d.task.title + " · " : "") + m.name + " · " + ago(m.created_at)),
    h("div", { class: "row studio-bar", style: "flex-wrap:wrap;gap:8px;margin-bottom:10px" },
      d.versions.map((v) => h("a", { class: "button small" + (v.id === m.id ? " on" : ""), href: "#/mockups/" + v.id }, "v" + v.version + (v.status === "approved" ? " ✓" : ""))),
      compareSel,
      h("button", { class: "small" + (studioState.commenting ? " primary" : ""), title: "Click a place on the mockup to pin a comment there", onclick: () => { studioState.commenting = !studioState.commenting; main.mode(studioState.commenting); render(); } },
        studioState.commenting ? "Commenting: click the mockup" : "Add comments")),
    h("div", { class: "studio" + (other ? " split" : "") },
      other ? h("div", {}, h("div", { class: "small muted" }, "Version " + m.version + " (this one)"), main.box) : main.box,
      other ? h("div", {}, h("div", { class: "small muted" }, "Version " + other.version), mockupFrame(other.id).box) : ""),
    pinForm,
    h("h2", {}, "Comments"),
    d.comments.length ? h("ol", { class: "comments" }, d.comments.map((c) => h("li", {},
      h("span", {}, c.target ? h("span", { class: "muted small" }, c.target + ": ") : "", c.body),
      c.sent ? h("span", { class: "muted small" }, " (sent)") :
        h("button", { class: "small", onclick: act(() => api("DELETE", "/api/mockups/comments/" + c.id), "Removed") }, "Remove"))))
      : empty("No comments yet. Press Add comments, then click on the mockup."),
    h("div", { class: "card" },
      overall,
      h("div", { class: "row spread", style: "margin-top:8px" },
        h("button", { onclick: act(async () => {
          const r = await api("POST", `/api/mockups/${id}/changes`, { note: overall.value });
          overall.value = "";
          return r;
        }, () => "Sent back to the task; a new version will appear here") }, "Ask for changes" + (open.length ? " (" + open.length + ")" : "")),
        m.status === "approved" ? h("span", { class: "pill done" }, "Approved") :
          h("button", { class: "primary", onclick: act(() => api("POST", `/api/mockups/${id}/approve`, { note: overall.value }),
            (r) => r.told.length ? "Approved: the build step can start" : "Approved") }, "Approve this version"))));
}

// One-click test asks, each saying what you should see. Turned off under
// Settings once you are done testing.
let tryOpen = null;
function tryForge(examples) {
  const card = h("div", { class: "card try" });
  const draw = () => {
    const ex = examples.find((e) => e.key === tryOpen);
    refill(card, 
      h("div", { class: "row spread" }, h("h3", {}, "Try Forge"),
        h("a", { href: "#/settings", class: "small" }, "Turn off in Settings")),
      h("div", { class: "row", style: "flex-wrap:wrap;gap:6px;margin-top:6px" },
        examples.map((e) => h("button", { class: "small" + (e.key === tryOpen ? " primary" : ""), onclick: () => { tryOpen = tryOpen === e.key ? null : e.key; draw(); } }, e.name)),
        h("button", { class: "small", onclick: act(() => api("POST", "/api/notify/test", {}), (r) => r.tray ? "Sent: a Windows notification should pop up within 5 seconds" : "Sent: it shows here in the window") }, "Test notification")),
      !ex ? "" : h("div", { class: "try-detail" },
        h("div", { class: "small muted" }, "Asks:"),
        h("div", {}, ex.ask),
        h("div", { class: "small muted", style: "margin-top:6px" }, "What to expect:"),
        h("div", { class: "small" }, ex.expect),
        h("button", { class: "primary", style: "margin-top:8px", onclick: act(async () => {
          const r = await api("POST", "/api/try/" + ex.key, {});
          tryOpen = null;
          triesCache.at = 0;
          location.hash = "#/tasks/" + r.task.id;
        }, "Started") }, "Run this")));
  };
  draw();
  return card;
}

// Why the model wants an action, what it does and where, and what happens
// next: the body of an approval card. Older approvals have no details and
// show only why Forge asks.
function approvalExplained(d, reason) {
  if (!d) return reason ? h("div", { class: "muted" }, reason) : "";
  const row = (label, ...body) => [h("dt", {}, label), h("dd", {}, ...body)];
  const lines = d.command ? d.command.split("\n") : [];
  const advice = d.advice && d.advice.text;
  return h("div", { class: "explain" },
    advice && h("div", { class: "advice " + (d.advice.level || "look") }, h("b", {}, "Forge's view: "), d.advice.text),
    d.command && (lines.length > 12
      ? h("details", { class: "cmd-fold" }, h("summary", { class: "small" }, h("code", {}, lines[0].slice(0, 120)), " … the whole command, " + lines.length + " lines"), h("pre", { class: "cmd" }, d.command))
      : h("pre", { class: "cmd" }, d.command)),
    h("dl", {},
      row("Why", d.why
        ? [d.why, d.why_by && h("span", { class: "muted small" }, " said " + d.why_by)]
        : h("span", { class: "muted" }, "It did not say why. Refuse with a note if you want it to explain first.")),
      d.what && row("What it does", d.what,
        h("div", { class: "tags" },
          (d.tags || []).map((t) => h("span", { class: "tag fx-" + t.kind }, t.label)),
          d.folder && h("span", { class: "tag" }, "In " + d.folder))),
      d.script && row("The code", d.script),
      d.then && row("Then", d.then)),
    d.opinion && h("div", { class: "opinion small" }, d.opinion),
    reason && h("div", { class: "muted small", style: "margin-top:6px" }, "Asking because " + reason + "."));
}

// Deleting, changing the PC or something Forge can't read gets a red edge.
function approvalRisky(d) {
  return !!d && (d.tags || []).some((t) => ["deletes", "system", "unknown"].includes(t.kind));
}

function approvalCard(a) {
  const d = a.details;
  return h("div", { class: "card attention" + (approvalRisky(d) ? " risky" : "") },
    h("div", { class: "row spread" },
      h("h3", {}, "Task #" + a.task_id + " wants to " + (d && d.headline ? d.headline : a.action)),
      h("span", { class: "muted small" }, ago(a.created_at))),
    approvalExplained(d, a.reason),
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/approvals/" + a.id, { allow: true }), "Allowed") }, "Allow"),
      h("button", { class: "danger", onclick: act(() => api("POST", "/api/approvals/" + a.id, { allow: false }), "Refused") }, "Refuse"),
      alwaysButton(a.id, d),
      h("a", { href: "#/tasks/" + a.task_id, class: "small" }, "Open task")));
}

// "Always allow dir": offered for commands Forge can read that stay in the
// task folder and don't delete or change the PC; otherwise it says why not.
function alwaysButton(id, d) {
  const kinds = (d && d.always) || [];
  if (!kinds.length) return d && d.always_why_not ? h("span", { class: "muted small" }, d.always_why_not) : "";
  return h("button", {
    title: "Allow this now, and from now on run " + kinds.join(", ") + " without asking, as long as it stays in the task folder. Remove it any time under Settings, Commands that don't ask.",
    onclick: act(() => api("POST", "/api/approvals/" + id, { allow: true, always: true }),
      (r) => (r.also_allowed || []).length ? "Allowed, and " + r.also_allowed.length + " more like it" : "Allowed, and always from now on"),
  }, "Always allow ", h("code", {}, kinds.join(", ")));
}

// ---------- newest pictures ----------

// The newest pictures in a task's or a project's folder: screenshots,
// renders, charts, mockups. The newest shows large; ‹ and › leaf through
// the last twelve, and pressing it opens it full size. Nothing shows when
// the folder has none.
const pictureCache = new Map(); // "<url>|<modified>" -> object URL
const pictureAt = new Map(); // card key -> index leafed to
async function pictureBlobUrl(url) {
  if (pictureCache.has(url)) return pictureCache.get(url);
  const res = await fetch(url, { headers: { Authorization: "Bearer " + token } });
  if (!res.ok) throw new Error("Couldn't load the picture (" + res.status + ").");
  const u = URL.createObjectURL(await res.blob());
  if (pictureCache.size > 60) {
    const [k, v] = pictureCache.entries().next().value;
    URL.revokeObjectURL(v);
    pictureCache.delete(k);
  }
  pictureCache.set(url, u);
  return u;
}

async function newestPicturesCard(base, key) {
  let d;
  try { d = await api("GET", base + "/pictures"); } catch { return null; }
  const list = d.pictures || [];
  if (!list.length) return null;
  const at = Math.min(pictureAt.get(key) || 0, list.length - 1);
  const p = list[at];
  const url = base + "/pictures/file?rel=" + encodeURIComponent(p.rel) + "&v=" + encodeURIComponent(p.modified);
  const img = h("img", { class: "newest-pic", alt: p.name, title: "Open " + p.rel + " full size" });
  pictureBlobUrl(url).then((u) => { img.src = u; }).catch(() => { img.alt = "Couldn't load " + p.name; });
  const open = () => pictureBlobUrl(url).then((u) => window.open(u, "_blank", "noopener")).catch((e) => toast(e.message, true));
  const leaf = (by) => () => { pictureAt.set(key, Math.max(0, Math.min(list.length - 1, at + by))); render(); };
  return h("div", { class: "card newest-pics" },
    h("div", { class: "row spread" },
      h("h3", { style: "margin:0" }, "Newest pictures"),
      h("span", { class: "row small", style: "gap:6px" },
        list.length > 1 && h("button", { type: "button", class: "small", disabled: at >= list.length - 1 ? "disabled" : null, title: "Older", "aria-label": "Older picture", onclick: leaf(1) }, "‹"),
        h("span", { class: "muted" }, (at + 1) + " of " + list.length),
        list.length > 1 && h("button", { type: "button", class: "small", disabled: at === 0 ? "disabled" : null, title: "Newer", "aria-label": "Newer picture", onclick: leaf(-1) }, "›"))),
    h("button", { type: "button", class: "newest-pic-btn", onclick: open }, img),
    h("div", { class: "muted small row spread", style: "margin-top:4px" },
      h("span", { class: "mono", style: "overflow-wrap:anywhere" }, p.rel),
      h("span", {}, ago(p.modified) + " · " + (p.bytes >= 1048576 ? (p.bytes / 1048576).toFixed(1) + " MB" : Math.max(1, Math.round(p.bytes / 1024)) + " KB"))),
    d.found && d.found.cut_short && h("div", { class: "muted small" }, "The folder is very big, so Forge looked at its first " + d.found.looked_at.toLocaleString() + " files."));
}
