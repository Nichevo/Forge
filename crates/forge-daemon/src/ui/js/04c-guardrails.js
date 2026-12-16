// ---------- Guardrails ----------
// A linter, a type check and tests set up in a project's or an epic's
// folder, so tools catch mistakes before a step counts as done. The kit is
// one file, .forge/guardrails.py, which checks whatever code is there.

const GUARD_KEYS = { lint: "Lint", types: "Type check", tests: "Tests" };

// The Guardrails card. `which` is { project } or { epic }.
async function guardrailsCard(which) {
  const q = which.epic ? "epic=" + which.epic : "project=" + encodeURIComponent(which.project);
  let r;
  try { r = await api("GET", "/api/guardrails?" + q); } catch (e) {
    if (e instanceof NeedToken) throw e;
    return h("div", { class: "card" }, h("h3", { style: "margin-top:0" }, "Guardrails"), h("p", { class: "muted small" }, e.message));
  }
  const s = r.status;
  const set = (useAsCheck) => act(() => api("POST", "/api/guardrails", Object.assign({}, which, { use_as_check: !!useAsCheck })),
    (x) => "Guardrails set up" + (x.applied.committed ? " and committed" : "") + (x.applied.commit_problem ? " (not committed: " + x.applied.commit_problem + ")" : "") + (x.note ? ". " + x.note : ""));
  const where = which.epic ? "its steps" : "this project's tasks";
  const rows = s.pieces.length ? h("div", { class: "table-wrap" }, h("table", { class: "small" },
    h("tr", {}, h("th", {}, "Check"), h("th", {}, "Tool"), h("th", {}, "What it catches"), h("th", {}, "On this PC")),
    s.pieces.map((p) => h("tr", {},
      h("td", {}, GUARD_KEYS[p.key] || p.key), h("td", {}, h("code", {}, p.tool)), h("td", {}, p.label),
      h("td", {}, p.on_pc ? h("span", { class: "ok-text" }, "found") : h("span", { class: "muted", title: "Skipped (not failed) where it isn't installed. A task's container may still have it." }, "not found: skipped"))))))
    : h("p", { class: "muted small" }, "No code here yet. Once there is Python, Rust or JavaScript, the kit checks it with no change from you.");
  const state = s.installed
    ? (r.used ? h("span", { class: "ok-text" }, s.outdated ? "Set up (an older kit: Set up again to update it)" : "Set up: " + where + " are done only when it passes")
      : h("span", {}, "Set up, but the project's own check runs instead: ", h("code", {}, r.project_check || "")))
    : h("span", { class: "muted" }, "Not set up");
  return h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, "Guardrails"),
    h("div", { class: "small" }, state),
    h("div", { class: "muted small", style: "margin:4px 0 8px" }, "Folder: ", h("code", {}, s.folder), " · check: ", h("code", {}, s.command)),
    rows,
    h("div", { class: "row small", style: "gap:8px;margin-top:8px;flex-wrap:wrap" },
      (!s.installed || s.outdated) && h("button", { class: "small primary", onclick: set(false) }, s.installed ? "Set up again" : "Set up guardrails"),
      which.project && r.project_check && r.project_check !== s.command && h("button", { class: "small", onclick: set(true),
        title: "Replace the project's check command with the kit" }, "Use the kit as its check")));
}

HELP["Guardrails"] = [
  "A linter, a type check and tests in the folder, so tools catch mistakes instead of you arguing with a model in chat. Forge writes one file, `.forge/guardrails.py`, and runs it as the folder's check: a step is done only when it passes, and a failure goes back to the model to fix while it still has the work in mind.",
  "It looks at what is there each time: Python with **ruff**, **ty** and **pytest** (a compile of every file while there are no tests), Rust with **cargo clippy** and **cargo test**, JavaScript and TypeScript with **tsc** and the project's own lint and test scripts. A tool that isn't installed where the check runs is skipped and said so, never failed. In a git repository the file is committed, because tasks work on branches made from commits. A project's own check command, if it has one, runs instead until you press **Use the kit as its check**. Run it yourself any time: `python .forge/guardrails.py`.",
];
