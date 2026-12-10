// ---------- Library › Runbooks ----------

// A job done in steps, saved to do again: commands Forge runs, things only
// you can do, and asks for a model. A run waits for you as long as it takes,
// can be paused and picked up later, and stops on a failed step for you to
// retry, skip or stop.

const books = { data: null, editing: null, draft: null, notes: {} };
const STEP_KINDS = { command: "Command", you: "You", model: "Model" };
const STEP_HELP = {
  command: "Forge runs it in the Terminal panel, in the runbook's folder.",
  you: "Something only you can do. The run waits until you say it's done.",
  model: "An ask for a model. It becomes a task; the run waits for its answer.",
};
const RUN_PILLS = { running: ["running", "running"], paused: ["paused", "paused"], needs_you: ["waiting", "needs you"], failed: ["failed", "failed"], done: ["done", "done"], stopped: ["stopped", "stopped"] };
const STEP_PILLS = { waiting: ["queued", "next"], running: ["running", "running"], needs_you: ["waiting", "needs you"], done: ["done", "done"], failed: ["failed", "failed"], skipped: ["stopped", "skipped"] };

function statePill(map, s) {
  const [cls, word] = map[s] || ["queued", s];
  return h("span", { class: "pill " + cls }, word);
}

async function runbooksPage() {
  const [r] = await Promise.all([api("GET", "/api/runbooks"), loadProjects()]);
  books.data = r;
  const active = r.runs.filter((x) => !["done", "stopped"].includes(x.state));
  const ended = r.runs.filter((x) => ["done", "stopped"].includes(x.state)).slice(0, 10);
  return h("div", {},
    h("div", { class: "row spread" }, h("h1", {}, "Runbooks"),
      books.editing === null && h("button", { type: "button", class: "primary", onclick: () => { books.editing = ""; books.draft = newBook(); render(); } }, "New runbook")),
    h("p", { class: "muted" }, "A job done in steps, saved to do again: setting up a project, updating your AI apps, a monthly clean-up. ",
      "Commands run in the Terminal panel, steps only you can do wait for you (for days if need be), and asks for a model become tasks. Pause a run and pick it up later; a failed step waits for you to retry, skip or stop."),
    books.editing !== null ? bookForm() : "",
    active.length ? h("div", {}, h("h2", {}, "Runs going now"), ...active.map((x) => runbookRunCard(x, r.live))) : "",
    h("h2", {}, "Your runbooks"),
    r.books.length ? h("div", {}, ...r.books.map((b) => bookRow(b, active)))
      : empty("None yet. Press New runbook, or start from a project's saved commands."),
    ended.length ? h("div", {}, h("h2", {}, "Earlier runs"), ...ended.map((x) => runbookRunCard(x, r.live))) : "");
}

function newBook() {
  return { name: "", note: "", project: currentProject || "", folder: "", steps: [{ kind: "command", text: "", conda_env: "", minutes: 10 }] };
}

function bookRow(b, active) {
  const going = active.find((x) => x.name === b.name);
  return h("div", { class: "card" },
    h("div", { class: "row spread" },
      h("div", {}, h("strong", {}, b.name), b.project ? h("span", { class: "chip small", style: "margin-left:6px" }, b.project) : "",
        b.note ? h("div", { class: "muted small" }, b.note) : "",
        b.every_words ? h("div", { class: "muted small" }, "⏱ Starts by itself " + b.every_words.toLowerCase() + " (see Schedules)") : ""),
      h("div", { class: "row" },
        going ? h("span", { class: "muted small" }, "Running now")
          : h("button", { type: "button", class: "small primary", onclick: act(() => api("POST", "/api/runbooks/start", { name: b.name }), "Started " + b.name) }, "Start"),
        h("button", { type: "button", class: "small", onclick: () => { books.editing = b.name; books.draft = JSON.parse(JSON.stringify(b)); render(); } }, "Edit"))),
    h("ol", { class: "rb-steps small" }, b.steps.map((s) => h("li", {},
      h("span", { class: "rb-kind rb-" + s.kind }, STEP_KINDS[s.kind]), " ",
      s.kind === "command" ? h("code", {}, s.text) : s.text,
      s.conda_env ? h("span", { class: "muted" }, " · in " + s.conda_env) : "",
      s.pc ? h("span", { class: "muted" }, " · on " + s.pc) : ""))));
}

function bookForm() {
  const d = books.draft;
  const projects = (projectsCache && projectsCache.projects) || [];
  const name = h("input", { type: "text", value: d.name, placeholder: "e.g. Update my AI apps", oninput: (e) => { d.name = e.target.value; } });
  const note = h("input", { type: "text", value: d.note, placeholder: "What it's for, in a few words", oninput: (e) => { d.note = e.target.value; } });
  const project = h("select", { onchange: (e) => { d.project = e.target.value; } }, h("option", { value: "" }, "None"),
    ...projects.map((p) => h("option", { value: p.name, selected: p.name === d.project }, p.name)));
  const folder = h("input", { type: "text", value: d.folder, placeholder: "else the project's folder, else Forge's data folder", oninput: (e) => { d.folder = e.target.value; } });
  const every = h("input", { type: "text", value: d.every || "", placeholder: "Only when I press Start, or e.g. on the 1st of every month at 9am", oninput: (e) => { d.every = e.target.value; } });
  const pcs = books.data.pcs || [];
  if (!condaCache.names) condaNames().then(() => render()).catch(() => {});
  const stepRow = (s, i) => {
    const kind = h("select", { onchange: (e) => { s.kind = e.target.value; render(); } },
      ...Object.keys(STEP_KINDS).map((k) => h("option", { value: k, selected: k === s.kind }, STEP_KINDS[k])));
    const text = h("textarea", { rows: s.kind === "command" ? 1 : 2, spellcheck: s.kind === "command" ? "false" : "true",
      placeholder: s.kind === "command" ? "e.g. docker compose pull" : s.kind === "you" ? "e.g. Sign in to Hugging Face in the browser" : "e.g. Read the logs above and say what failed",
      oninput: (e) => { s.text = e.target.value; } }, s.text);
    const env = h("select", { onchange: (e) => { s.conda_env = e.target.value; } }, h("option", { value: "" }, "No conda environment"),
      ...(condaCache.names || []).map((n) => h("option", { value: n, selected: n === s.conda_env }, n)));
    const minutes = h("input", { type: "number", min: 1, max: 120, value: s.minutes || 10, style: "width:70px", title: "Most minutes it may run", oninput: (e) => { s.minutes = Number(e.target.value) || 10; } });
    const pc = pcs.length ? h("select", { title: "Where it runs", onchange: (e) => { s.pc = e.target.value; } }, h("option", { value: "" }, "This PC"),
      ...pcs.map((n) => h("option", { value: n, selected: n === s.pc }, "On " + n))) : "";
    const move = (by) => () => { const j = i + by; if (j < 0 || j >= d.steps.length) return; [d.steps[i], d.steps[j]] = [d.steps[j], d.steps[i]]; render(); };
    return h("div", { class: "rb-edit-step" },
      h("span", { class: "muted small" }, String(i + 1)), kind, text,
      s.kind === "command" ? h("div", { class: "row small" }, pc, env, minutes, h("span", { class: "muted" }, "min")) : h("span", { class: "muted small" }, STEP_HELP[s.kind]),
      h("div", { class: "row" },
        h("button", { type: "button", class: "small", title: "Move up", onclick: move(-1) }, "↑"),
        h("button", { type: "button", class: "small", title: "Move down", onclick: move(1) }, "↓"),
        h("button", { type: "button", class: "small", title: "Remove this step", onclick: () => { d.steps.splice(i, 1); render(); } }, "✕")));
  };
  const saveAll = (list) => api("POST", "/api/runbooks", { books: list });
  const save = act(async () => {
    const others = books.data.books.filter((b) => b.name !== books.editing);
    await saveAll(others.concat([d]));
    books.editing = null;
    books.draft = null;
  }, "Runbook saved");
  const remove = act(async () => {
    await saveAll(books.data.books.filter((b) => b.name !== books.editing));
    books.editing = null;
    books.draft = null;
  }, "Runbook removed");
  return h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, books.editing ? "Edit " + books.editing : "New runbook"),
    h("div", { class: "grid tool-values" }, field("Name", name), field("Project", project), field("Folder", folder), field("Starts by itself", every)),
    field("Note", note),
    h("label", { style: "margin-top:8px" }, "Steps"),
    ...d.steps.map(stepRow),
    h("div", { class: "row", style: "margin:6px 0 10px" },
      ...Object.keys(STEP_KINDS).map((k) => h("button", { type: "button", class: "small", title: STEP_HELP[k],
        onclick: () => { d.steps.push({ kind: k, text: "", conda_env: "", minutes: 10 }); render(); } }, "+ " + STEP_KINDS[k] + " step"))),
    h("p", { class: "muted small" }, "Commands use your usual approvals rules only when a model runs them; here you are the one starting them. Model steps belong to the project you pick."),
    h("div", { class: "row" },
      h("button", { type: "button", class: "primary", onclick: save }, "Save"),
      h("button", { type: "button", onclick: () => { books.editing = null; books.draft = null; render(); } }, "Cancel"),
      books.editing ? h("button", { type: "button", class: "danger", onclick: remove }, "Remove runbook") : ""));
}

function runbookRunCard(run, live) {
  const doIt = (what, done, body) => act(() => api("POST", "/api/runbooks/runs/" + run.id + "/" + what, body ? body() : {}), done);
  const step = run.results[run.at] || {};
  const ended = ["done", "stopped"].includes(run.state);
  const noteKey = String(run.id);
  const note = h("input", { type: "text", placeholder: "A note for the run, if you like", value: books.notes[noteKey] || "",
    oninput: (e) => { books.notes[noteKey] = e.target.value; } });
  const said = () => { const n = books.notes[noteKey] || ""; delete books.notes[noteKey]; return { note: n }; };
  return h("div", { class: "card rb-run " + (run.state === "needs_you" || run.state === "failed" ? "attention" : "") },
    h("div", { class: "row spread" },
      h("div", {}, h("strong", {}, run.name), " ", statePill(RUN_PILLS, run.state),
        h("span", { class: "muted small" }, " started " + ago(run.started) + (run.updated !== run.started ? " · last change " + ago(run.updated) : ""))),
      !ended ? h("div", { class: "row" },
        run.state === "paused" ? h("button", { type: "button", class: "small primary", onclick: doIt("resume", "Picked up again") }, "Resume")
          : ["running", "needs_you"].includes(run.state) ? h("button", { type: "button", class: "small", onclick: doIt("pause", "Paused: it waits until you press Resume") }, "Pause") : "",
        h("button", { type: "button", class: "small danger", onclick: doIt("stop", "Stopped") }, "Stop")) : ""),
    h("ol", { class: "rb-steps" }, run.steps.map((s, i) => {
      const res = run.results[i] || {};
      const session = (live || []).find((l) => l.run === run.id && l.step === i);
      return h("li", { class: i === run.at && !ended ? "rb-at" : "" },
        h("div", { class: "row", style: "gap:6px;flex-wrap:wrap" },
          statePill(STEP_PILLS, res.state), h("span", { class: "rb-kind rb-" + s.kind }, STEP_KINDS[s.kind]),
          s.kind === "command" ? h("code", { class: "hist-cmd" }, s.text) : h("span", {}, s.text),
          res.exit_code !== null && res.exit_code !== undefined ? h("span", { class: "muted small" }, "exit " + res.exit_code) : "",
          res.task_id ? h("a", { class: "small", href: "#/tasks/" + res.task_id }, "Task #" + res.task_id) : "",
          session ? h("button", { type: "button", class: "small", onclick: () => openTerminal(session.session) }, "Watch") : ""),
        res.output ? h("details", { open: i === run.at && res.state !== "done" }, h("summary", { class: "small muted" }, s.kind === "model" ? "Its answer" : s.kind === "you" ? "Your note" : "What it printed"),
          h("pre", { class: "hist-tail" }, res.output)) : "");
    })),
    !ended && (step.state === "needs_you" || run.state === "failed") ? h("div", { class: "rb-turn" },
      step.state === "needs_you" ? h("p", { style: "margin:0 0 6px" }, h("strong", {}, "Your turn: "), run.steps[run.at].text)
        : h("p", { style: "margin:0 0 6px" }, h("strong", {}, "Step " + (run.at + 1) + " failed. "), "Retry it, skip it and go on, or stop the run."),
      note,
      h("div", { class: "row", style: "margin-top:6px" },
        step.state === "needs_you" ? h("button", { type: "button", class: "small primary", onclick: doIt("done", "Going on", said) }, "I've done it") : "",
        run.state === "failed" ? h("button", { type: "button", class: "small primary", onclick: doIt("retry", "Trying it again") }, "Retry") : "",
        h("button", { type: "button", class: "small", onclick: doIt("skip", "Skipped", said) }, "Skip this step"))) : "");
}
