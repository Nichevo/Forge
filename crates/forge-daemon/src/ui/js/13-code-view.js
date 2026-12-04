// ---------- Code view ----------

// A drill-down for people who read code: every step a task (and its child
// steps) took in its folder, the files each changed, inline or side by
// side diffs, which step wrote each line, undo a hunk, file or step, copy
// a patch, open in VS Code, and compare with another attempt. The task
// page stays simple; this opens from "Open code view".

const STEP_COLOURS = ["#2f8fb0", "#c4892f", "#7b61c4", "#2f8a4c", "#c0392b", "#b0407a", "#5a7d1e", "#d9661f"];
const codeState = { task: null, sel: "all", file: null, mode: readStore("forge-code-mode") || "inline", blame: readStore("forge-code-blame") !== "0", onlyMine: false, pick: null };

function shortSha(s) { return s ? s.slice(0, 7) : ""; }
function stepWhen(at) { return at ? ago(new Date(at * 1000).toISOString()) : ""; }
function stepWho(s) { return [s.model, s.role].filter(Boolean).join(" · ") || (s.kind === "outside" ? "outside Forge" : ""); }

// Where to compare from and to for the step picked in the rail.
function codeRange(d) {
  if (codeState.sel === "all") return { from: "start", to: "now", label: "all changes" };
  if (codeState.sel === "review") {
    if (d.reviewed) return { from: d.reviewed.sha, to: "now", label: "changes since your last review" };
    codeState.sel = "all";
    return codeRange(d);
  }
  const s = d.steps.find((x) => x.step.sha === codeState.sel);
  if (!s) { codeState.sel = "all"; return codeRange(d); }
  return { from: s.step.parent || s.step.sha, to: s.step.sha, label: "step “" + s.step.title + "”", step: s.step };
}

function codeLink(t, running) {
  return h("div", { class: "row code-link" },
    h("button", { class: "small", onclick: () => (location.hash = "#/code/" + t.id) }, "Open code view ›"),
    h("span", { class: "muted small" }, running ? "Watch its changes so far, step by step." : "Every step's changes, who wrote each line, undo a hunk or step, compare attempts."));
}

async function codeView(id) {
  const fresh = codeState.task !== id;
  if (fresh) Object.assign(codeState, { task: id, sel: codeState.pick || "all", file: codeState.pickFile || null, line: codeState.pickLine || null, onlyMine: false });
  if (fresh && codeState.line) codeState.scrollOnce = true;
  codeState.pick = null; codeState.pickFile = null; codeState.pickLine = null;
  const [d, huntReply] = await Promise.all([api("GET", `/api/tasks/${id}/code`), api("GET", `/api/tasks/${id}/bughunt`)]);
  // The bug hunt, loaded first so its findings show on their lines.
  const hunt = huntReply.hunt;
  codeState.hunt = hunt && hunt.state === "done" ? hunt : null;
  // Back after a review: start with what changed since.
  if (fresh && codeState.sel === "all" && !codeState.file && d.reviewed && d.reviewed.files) codeState.sel = "review";
  const back = h("a", { href: "#/tasks/" + id }, "‹ Back to the task");
  if (!d.available) return h("div", {}, back, h("h1", {}, "Code view"), h("div", { class: "card muted" }, d.why));
  const colour = {};
  d.steps.forEach((s, i) => { colour[s.step.sha] = s.step.kind === "start" ? "var(--line)" : s.step.kind === "revert" || s.step.kind === "take" || s.step.kind === "outside" ? "var(--muted)" : STEP_COLOURS[i % STEP_COLOURS.length]; });
  const byS = Object.fromEntries(d.steps.map((s) => [s.step.sha, s]));
  const r = codeRange(d);
  const canChange = d.folder_exists && !d.busy;
  const others = d.steps.some((s) => !s.mine && s.step.kind === "step");

  // The rail of steps.
  const shown = d.steps.filter((s) => !codeState.onlyMine || s.mine || s.step.kind === "start");
  const stepItem = (s) => {
    const st = s.step;
    const sel = codeState.sel === st.sha;
    const sub = st.kind === "start" ? "" : [stepWho(st), s.task_title && st.task_id !== d.task.id ? "task " + st.task_id + " " + s.task_title : ""].filter(Boolean).join(" · ");
    return h("div", { class: "cstep" + (sel ? " sel" : "") + (st.kind === "start" ? " start" : ""), title: st.kind === "start" ? "The folder before the task" : "Show only this step's changes",
      onclick: st.kind === "start" ? null : () => { codeState.sel = st.sha; codeState.file = null; render(); } },
      h("span", { class: "cdot", style: "background:" + colour[st.sha] }),
      h("div", { class: "grow" },
        h("div", { class: "ct" }, st.title || st.kind),
        sub && h("div", { class: "muted small" }, sub),
        st.kind !== "start" && h("div", { class: "muted small" }, h("span", { class: "mono" }, shortSha(st.sha)), " · ", stepWhen(st.at), " · ",
          h("span", { class: "add-n" }, "+" + st.added), " ", h("span", { class: "del-n" }, "−" + st.removed),
          st.outcome ? " · " + st.outcome : ""),
        sel && h("div", { class: "row", style: "margin-top:6px" },
          h("button", { class: "small", onclick: (e) => { e.stopPropagation(); copyPatch(id, r); } }, "Copy patch"),
          canChange && h("button", { class: "small danger", onclick: act(async () => {
            if (!confirm(`Undo everything “${st.title}” changed? Forge records the undo as a step, so you can undo it too.`)) throw new Error("Kept.");
            return api("POST", `/api/tasks/${id}/code/revert`, { from: st.parent, to: st.sha, label: "step " + shortSha(st.sha) });
          }, (x) => x.message) }, "Undo this step"))));
  };
  const rv = d.reviewed;
  const rail = h("div", { class: "crail" },
    rv && h("div", { class: "cstep since-review" + (codeState.sel === "review" ? " sel" : ""), title: "Only what changed after you marked it reviewed",
      onclick: rv.files ? () => { codeState.sel = "review"; codeState.file = null; render(); } : null },
      h("span", { class: "cdot", style: "background:var(--accent)" }),
      h("div", { class: "grow" }, h("div", { class: "ct" }, rv.files ? "Since your last review" : "Nothing new since your review"),
        h("div", { class: "muted small" }, (rv.files ? rv.files + " file" + (rv.files === 1 ? "" : "s") + " changed · " : "") + "reviewed " + ago(rv.at), " ",
          rv.files ? [h("span", { class: "add-n" }, "+" + rv.added), " ", h("span", { class: "del-n" }, "−" + rv.removed)] : ""))),
    h("div", { class: "cstep" + (codeState.sel === "all" ? " sel" : ""), onclick: () => { codeState.sel = "all"; codeState.file = null; render(); } },
      h("span", { class: "cdot", style: "background:var(--text)" }),
      h("div", { class: "grow" }, h("div", { class: "ct" }, "All changes"), h("div", { class: "muted small" }, d.pending ? "since the start, including work not recorded yet" : "since the start"))),
    others && h("label", { class: "small row", style: "margin:6px 4px" }, h("input", { type: "checkbox", checked: codeState.onlyMine, onchange: (e) => { codeState.onlyMine = e.target.checked; render(); } }), "Only this task's steps"),
    shown.slice().reverse().map(stepItem));

  // Files in the range, as a tree by folder.
  const fl = await api("GET", `/api/tasks/${id}/code/files?from=${encodeURIComponent(r.from)}&to=${encodeURIComponent(r.to)}`);
  // A file:line link from an answer: match the file by the end of its path.
  let missing = null;
  if (codeState.file && !fl.files.some((f) => f.path === codeState.file)) {
    const want = codeState.file;
    const hit = fl.files.find((f) => f.path.endsWith("/" + want) || want.endsWith("/" + f.path));
    if (hit) codeState.file = hit.path;
    else { missing = { file: want, line: codeState.line }; codeState.line = null; }
  }
  if (!codeState.file || !fl.files.some((f) => f.path === codeState.file)) codeState.file = fl.files.length ? fl.files[0].path : null;
  let lastDir = null;
  const nViewed = fl.files.filter((f) => f.viewed).length;
  const tick = (f) => {
    const box = h("input", { type: "checkbox", class: "vtick", checked: f.viewed, title: f.viewed ? "Viewed. Untick to look again" : "Tick when you have looked at it; it unticks itself if the file changes again",
      onclick: (e) => e.stopPropagation() });
    box.addEventListener("change", act(() => api("POST", `/api/tasks/${id}/code/viewed`, { file: f.path, on: box.checked })));
    return box;
  };
  const tree = h("div", { class: "ctree" }, h("div", { class: "muted small", style: "margin:0 4px 6px" }, fl.files.length + " file" + (fl.files.length === 1 ? "" : "s") + " changed" + (fl.files.length ? " · " + nViewed + " viewed" : "")),
    fl.files.map((f) => {
      const cut = f.path.lastIndexOf("/");
      const dir = cut < 0 ? "" : f.path.slice(0, cut + 1);
      const out = [];
      if (dir !== lastDir) { lastDir = dir; if (dir) out.push(h("div", { class: "cdir mono" }, dir)); }
      out.push(h("div", { class: "cfile" + (f.path === codeState.file ? " sel" : "") + (f.viewed ? " viewed" : ""), title: f.from ? "Renamed from " + f.from : f.path, onclick: () => { codeState.file = f.path; codeState.line = null; render(); } },
        tick(f),
        h("span", { class: "pill " + f.status }, f.status === "changed" ? "M" : f.status),
        h("span", { class: "mono grow cname" }, f.path.slice(cut + 1)),
        h("span", { class: "add-n" }, "+" + f.added), h("span", { class: "del-n" }, "−" + f.removed)));
      return out;
    }),
    !fl.files.length && empty("No file changes here."));

  // The picked file's diff.
  let pane = h("div", { class: "cdiff" }, empty("Pick a file."));
  if (codeState.file) {
    const file = codeState.file;
    const q = `from=${encodeURIComponent(r.from)}&to=${encodeURIComponent(r.to)}&file=${encodeURIComponent(file)}`;
    const df = await api("GET", `/api/tasks/${id}/code/diff?${q}`);
    const who = {};
    if (codeState.blame) for (const b of df.blame || []) who[b.line] = b.sha;
    const lines = df.diff.split("\n").filter((l, i, a) => i < a.length - 1 || l);
    const firstLine = (() => { const m = df.diff.match(/^@@ -\d+(?:,\d+)? \+(\d+)/m); return m ? +m[1] : 1; })();
    const undoHunk = (n) => canChange && h("button", { class: "small danger", onclick: act(async () => {
      if (!confirm(`Undo hunk ${n + 1} of ${file} (${r.label})?`)) throw new Error("Kept.");
      return api("POST", `/api/tasks/${id}/code/revert`, { from: r.from === "start" ? "start" : r.from, to: r.to, file, hunk: n, label: r.label });
    }, (x) => x.message) }, "Undo hunk");
    const body = codeState.mode === "split" ? splitDiffTable(lines, who, byS, colour, undoHunk) : inlineDiffTable(lines, who, byS, colour, undoHunk, id, file);
    pane = h("div", { class: "cdiff" },
      h("div", { class: "row cfhead" },
        h("span", { class: "mono grow cname" }, file),
        h("button", { class: "small", onclick: () => copyPatch(id, r, file) }, "Copy file patch"),
        d.folder_exists && h("button", { class: "small", onclick: act(() => api("POST", `/api/tasks/${id}/code/open`, { file, line: codeState.line || firstLine }), "Opened in VS Code") }, "Open at line " + (codeState.line || firstLine)),
        canChange && h("button", { class: "small danger", onclick: act(async () => {
          if (!confirm(`Undo every change to ${file} in ${r.label}?`)) throw new Error("Kept.");
          return api("POST", `/api/tasks/${id}/code/revert`, { from: r.from, to: r.to, file, label: r.label });
        }, (x) => x.message) }, "Undo file")),
      df.truncated && h("div", { class: "banner" }, "This file's diff is very long, so only the start is shown. Copy the patch or open it in VS Code for all of it."),
      h("div", { class: "ccode" }, df.diff.trim() ? body : empty("No text changes (a binary file, or only its mode changed).")),
      codeState.blame && r.to === "now" && h("div", { class: "clegend" },
        d.steps.filter((s) => s.step.kind === "step" && Object.values(who).includes(s.step.sha)).map((s) =>
          h("span", {}, h("i", { style: "background:" + colour[s.step.sha] }), s.step.title + (s.step.model ? " · " + s.step.model : ""))),
        Object.values(who).includes(null) && h("span", {}, h("i", { class: "pending" }), "not recorded yet")));
  }

  // The bug hunt: its findings above the files.
  if (hunt && hunt.state === "running" && !codeState.huntPoll) {
    codeState.huntPoll = setTimeout(() => { codeState.huntPoll = null; if (view.name === "codeView" && String(view.arg) === String(id)) render(); }, 5000);
  }

  // Compare with another attempt: same title (trials, bake-offs, re-runs).
  const compare = h("select", { class: "small", onchange: (e) => { if (e.target.value) location.hash = "#/compare/" + id + "-" + e.target.value; } },
    h("option", { value: "" }, "Compare with…"));
  api("GET", "/api/tasks?project=" + encodeURIComponent(d.task.project || currentProject || "")).then((list) => {
    const base = (s) => String(s || "").replace(/^\[(trial|bake-off)\]\s*/i, "").trim().toLowerCase();
    const mine = base(d.task.title);
    const near = list.filter((t) => t.id !== id && t.workspace && base(t.title) === mine);
    const rest = list.filter((t) => t.id !== id && t.workspace && base(t.title) !== mine).slice(0, 30);
    for (const t of near) compare.append(h("option", { value: t.id }, `Task ${t.id} · ${t.model || "model"} · ${t.status}`));
    if (rest.length) compare.append(h("optgroup", { label: "Other tasks" }, rest.map((t) => h("option", { value: t.id }, `Task ${t.id} · ${t.title.slice(0, 50)}`))));
  }).catch(() => {});

  // Opened from a file:line link: bring the line into view, once.
  if (codeState.scrollOnce) {
    codeState.scrollOnce = false;
    setTimeout(() => { const t = document.querySelector(".dt tr.target"); if (t) t.scrollIntoView({ block: "center" }); }, 60);
  }
  return h("div", {},
    back,
    h("h1", {}, "Code view"),
    h("div", { class: "muted small" }, d.task.title, " · ", d.task.branch ? h("span", { class: "mono" }, d.task.branch) : "no git", " · ", h("code", {}, d.folder)),
    d.busy && h("div", { class: "banner", style: "margin-top:10px" }, "A task is working in this folder now, so undo is off until it stops. ", h("button", { class: "small", onclick: () => render() }, "Refresh")),
    !d.folder_exists && h("div", { class: "banner", style: "margin-top:10px" }, "The task's folder is gone (merged or cleaned up), so this shows its recorded steps only."),
    h("div", { class: "row ctool" },
      h("span", { class: "seg" },
        h("button", { "aria-pressed": codeState.mode === "inline" ? "true" : "false", onclick: () => { codeState.mode = "inline"; writeStore("forge-code-mode", "inline"); render(); } }, "Inline"),
        h("button", { "aria-pressed": codeState.mode === "split" ? "true" : "false", onclick: () => { codeState.mode = "split"; writeStore("forge-code-mode", "split"); render(); } }, "Side by side")),
      h("label", { class: "small row", title: r.to === "now" ? "Colour each line by the step that last changed it" : "Shown for All changes" },
        h("input", { type: "checkbox", checked: codeState.blame, onchange: (e) => { codeState.blame = e.target.checked; writeStore("forge-code-blame", e.target.checked ? "1" : "0"); render(); } }), "Who wrote this"),
      h("span", { class: "grow" }),
      h("button", { class: "small primary", title: "Next time, start from what changed after now. Clears the Viewed ticks.",
        onclick: act(() => api("POST", `/api/tasks/${id}/code/reviewed`, { on: true }), "Marked reviewed: next time you see only what changed after now") }, rv ? "Mark reviewed again" : "Mark reviewed"),
      h("button", { class: "small", title: "A second model reads all the changes looking only for bugs", disabled: !!(hunt && hunt.state === "running"),
        onclick: act(() => api("POST", `/api/tasks/${id}/bughunt`, {}), (x) => "Hunting for bugs with " + x.hunt.model) }, hunt && hunt.state !== "running" ? "Hunt again" : "Hunt for bugs"),
      h("button", { class: "small", onclick: () => copyPatch(id, r) }, "Copy patch"),
      d.folder_exists && h("button", { class: "small", onclick: act(() => api("POST", `/api/tasks/${id}/code/open`, {}), "Opened in VS Code") }, "Open in VS Code"),
      compare,
      h("button", { class: "small", onclick: () => render() }, "Refresh")),
    huntPanel(id, hunt, fl.files, d.task.title),
    d.steps.some((s) => s.step.kind === "step" && s.step.model) && survivalCard(`/api/tasks/${id}/code/survival`),
    missing && h("div", { class: "banner row spread", style: "margin-top:10px" },
      h("span", {}, h("code", {}, missing.file + (missing.line ? ":" + missing.line : "")), " was not changed in " + r.label + "."),
      d.folder_exists && h("button", { class: "small", onclick: act(() => api("POST", `/api/tasks/${id}/code/open`, { file: missing.file, line: missing.line || 1 }), "Opened in VS Code") }, "Open it in VS Code")),
    h("div", { id: "comment-bar-" + id }),
    h("div", { class: "card cview" }, rail, tree, pane));
}

// ---------- Whose code survived ----------

// Per model: the lines its steps wrote (light) and how many are still
// there now (solid), after later steps and your own edits.
function survivalBars(d, note) {
  const rows = (d && d.models) || [];
  if (!rows.length) return null;
  const top = Math.max(...rows.map((r) => r.written));
  return h("div", { class: "survival" },
    rows.map((r) => h("div", { class: "surv-row", title: r.steps + " step" + (r.steps === 1 ? "" : "s") + " by " + r.model },
      h("span", { class: "mono small surv-name" }, r.model),
      h("span", { class: "surv-bar" }, h("i", { style: "width:" + (100 * r.written / top).toFixed(1) + "%" }), h("b", { style: "width:" + (100 * r.kept / top).toFixed(1) + "%" })),
      h("span", { class: "small" }, h("strong", {}, r.share + "%"), " of " + r.written.toLocaleString() + " lines"))),
    h("div", { class: "muted small" }, "Bar length is lines written; the solid part is what is still there.", note ? " " + note : ""));
}
function survivalCard(url, title) {
  const box = h("details", { class: "card", style: "margin-top:10px" },
    h("summary", {}, h("strong", {}, title || "Whose code is still here"), h("span", { class: "muted small" }, " · per model, the lines it wrote and how many survive")));
  box.addEventListener("toggle", () => {
    if (!box.open || box.dataset.loaded) return;
    box.dataset.loaded = "1";
    const wait = h("div", { class: "muted small" }, "Counting…");
    box.append(wait);
    api("GET", url).then((d) => wait.replaceWith(survivalBars(d, "Lines a model wrote that a later step or you changed again no longer count as its own.") || empty("No model has written lines here yet.")))
      .catch((e) => wait.replaceWith(h("div", { class: "bad small" }, e.message)));
  });
  return box;
}

// ---------- Bug hunt ----------

// Findings for a file's line, from the last bug hunt.
function huntPath(hunt, file) {
  return (f) => f.file === file || file.endsWith("/" + f.file) || f.file.endsWith("/" + file);
}
function bugsAt(file, line) {
  const hunt = codeState.hunt;
  if (!hunt || !file) return [];
  return hunt.findings.filter((f) => f.line === line && huntPath(hunt, file)(f));
}
function bugNote(b) {
  return h("div", { class: "bug-note bug-" + b.severity },
    h("span", { class: "pill bug-pill" }, b.severity), " ", h("strong", {}, b.what),
    b.why && h("div", { class: "small" }, b.why),
    b.fix && h("div", { class: "small muted" }, "Fix: " + b.fix));
}

function huntPanel(id, hunt, files, title) {
  if (!hunt) return null;
  if (hunt.state === "running") return h("div", { class: "banner", style: "margin-top:10px" },
    "Hunting for bugs with " + hunt.model + " (started " + ago(hunt.at) + "). The findings show here and on their lines.");
  if (hunt.state === "failed") return h("div", { class: "banner bad", style: "margin-top:10px" }, "The bug hunt with " + hunt.model + " did not finish: " + hunt.error);
  const where = (f) => {
    const hit = files.find((x) => huntPath(hunt, x.path)(f));
    return h("a", { href: "#/code/" + id, class: "mono", onclick: (e) => {
      e.preventDefault();
      if (hit) { codeState.sel = "all"; codeState.file = hit.path; codeState.line = f.line || null; codeState.scrollOnce = true; render(); }
      else toast(f.file + " is not among the changed files");
    } }, f.file + (f.line ? ":" + f.line : ""));
  };
  const count = (sev) => hunt.findings.filter((f) => f.severity === sev).length;
  return h("details", { class: "card hunt", open: hunt.findings.length > 0, style: "margin-top:10px" },
    h("summary", {}, h("strong", {}, hunt.findings.length ? "Bug hunt: " + hunt.findings.length + " to look at" : "Bug hunt: nothing found"),
      h("span", { class: "muted small" }, " · " + hunt.model + " · " + ago(hunt.at) + (hunt.usd ? " · $" + hunt.usd.toFixed(3) : "") +
        (hunt.findings.length ? " · " + ["high", "medium", "low"].map((s) => count(s) + " " + s).join(", ") : ""))),
    hunt.summary && h("p", { class: "small" }, hunt.summary),
    hunt.cut && h("div", { class: "muted small" }, "The changes were long, so the model read the start and the end."),
    hunt.findings.map((f) => h("div", { class: "hunt-item" }, where(f), bugNote(f))),
    hunt.findings.length > 0 && h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "small primary", title: "Send these to the task as a correction, and run it again", onclick: act(async () => {
        const body = "A bug hunt over your changes found these; check each one and fix the real ones:\n" + // rules::BUGHUNT_LEAD

          hunt.findings.map((f) => `- ${f.file}${f.line ? ":" + f.line : ""} (${f.severity}): ${f.what}${f.why ? " " + f.why : ""}${f.fix ? " Fix: " + f.fix : ""}`).join("\n");
        const r = await api("POST", `/api/tasks/${id}/notes`, { kind: "correction", body });
        if (!r.requeued) await api("POST", `/api/tasks/${id}/queue`, {});
      }, "Sent; the task works on the findings") }, "Ask the task to fix these"),
      h("span", { class: "muted small" }, "Findings can be wrong: each one says why, so you can check it.")));
}

async function copyPatch(id, r, file) {
  try {
    const p = await api("GET", `/api/tasks/${id}/code/patch?from=${encodeURIComponent(r.from)}&to=${encodeURIComponent(r.to)}` + (file ? "&file=" + encodeURIComponent(file) : ""));
    await navigator.clipboard.writeText(p.patch);
    toast(p.truncated ? "Copied the start of the patch (it is very long)" : "Copied the patch: apply it with git apply");
  } catch (e) { handleError(e); }
}

// Who wrote a line: the step's colour in the gutter and its name on hover.
function whoCell(sha, byS, colour) {
  if (sha === undefined) return h("td", { class: "cwho" });
  if (sha === null) return h("td", { class: "cwho pending", title: "Not recorded yet: the task is still working" });
  const s = byS[sha];
  if (!s || s.step.kind === "start") return h("td", { class: "cwho" });
  return h("td", { class: "cwho", style: "background:" + colour[sha], title: s.step.title + (s.step.model ? " · " + s.step.model : "") + " · " + shortSha(sha) });
}

function inlineDiffTable(lines, who, byS, colour, undoHunk, taskId, file) {
  let o = 0, n = 0, hunk = -1;
  const rows = [];
  const words = wordHighlights(lines);
  for (const [k, l] of lines.entries()) {
    if (/^(diff --git|index |new file|deleted file|similarity|rename |old mode|new mode|--- |\+\+\+ |Binary)/.test(l)) continue;
    const m = l.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)/);
    if (m) {
      o = +m[1]; n = +m[2]; hunk++;
      rows.push(h("tr", { class: "hunk" }, h("td", { class: "cwho" }), h("td", { colspan: 3 }, h("div", { class: "row spread" }, h("span", {}, l), undoHunk(hunk)))));
      continue;
    }
    if (l.startsWith("\\")) continue;
    const kind = l[0] === "+" ? "add" : l[0] === "-" ? "del" : "";
    const oldN = kind === "add" ? "" : o++;
    const newN = kind === "del" ? "" : n++;
    const where = kind === "del" ? "old line " + oldN : "line " + newN;
    const row = h("tr", { class: kind + (taskId && codeState.line && kind !== "del" && newN === codeState.line && file === codeState.file ? " target" : ""), title: "Comment on " + where },
      kind === "del" ? h("td", { class: "cwho" }) : whoCell(who[newN], byS, colour),
      h("td", { class: "ln" }, String(oldN)), h("td", { class: "ln" }, String(newN)),
      h("td", { class: "c" }, lineText(l, words[k], true)));
    row.addEventListener("click", () => lineCommentRow(row, taskId, file, where, l));
    rows.push(row);
    for (const b of kind === "del" ? [] : bugsAt(file, newN)) {
      row.classList.add("bug-" + b.severity);
      rows.push(h("tr", { class: "bug-row" }, h("td", { colspan: 4 }, bugNote(b))));
    }
    for (const c of (lineComments[taskId] || []).filter((c) => c.file === file && c.where === where)) rows.push(h("tr", {}, h("td", { colspan: 4 }, commentNote(taskId, c))));
  }
  return h("table", { class: "dt" }, rows);
}

// Line comments in the code view go into the same list as on the task
// page, and are sent back together.
function lineCommentRow(row, taskId, file, where, code) {
  if (row.nextSibling && row.nextSibling.classList && row.nextSibling.classList.contains("line-edit-row")) return;
  const box = h("input", { placeholder: "What should change here?" });
  const tr = h("tr", { class: "line-edit-row" }, h("td", { colspan: 4 }));
  const save = () => {
    const text = box.value.trim();
    if (!text) return tr.remove();
    const c = { file, where, code: code.slice(0, 160), text };
    (lineComments[taskId] = lineComments[taskId] || []).push(c);
    tr.firstChild.replaceChildren(commentNote(taskId, c));
    drawCommentBar(taskId);
  };
  tr.firstChild.append(h("div", { class: "line-edit" }, box,
    h("button", { class: "small primary", onclick: save }, "Add"),
    h("button", { class: "small", onclick: () => tr.remove() }, "Cancel")));
  box.addEventListener("keydown", (e) => { if (e.key === "Enter") save(); if (e.key === "Escape") tr.remove(); });
  row.after(tr);
  box.focus();
}

function splitDiffTable(lines, who, byS, colour, undoHunk) {
  let o = 0, n = 0, hunk = -1, i = 0;
  const rows = [];
  const body = lines.filter((l) => !/^(diff --git|index |new file|deleted file|similarity|rename |old mode|new mode|--- |\+\+\+ |Binary|\\)/.test(l));
  while (i < body.length) {
    const l = body[i];
    const m = l.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)/);
    if (m) {
      o = +m[1]; n = +m[2]; hunk++; i++;
      rows.push(h("tr", { class: "hunk" }, h("td", { class: "cwho" }), h("td", { colspan: 4 }, h("div", { class: "row spread" }, h("span", {}, l), undoHunk(hunk)))));
      continue;
    }
    if (l[0] !== "+" && l[0] !== "-") {
      rows.push(h("tr", {}, whoCell(who[n], byS, colour), h("td", { class: "ln" }, String(o++)), h("td", { class: "c" }, l.slice(1) || " "), h("td", { class: "ln" }, String(n++)), h("td", { class: "c" }, l.slice(1) || " ")));
      i++;
      continue;
    }
    const dels = [], adds = [];
    while (i < body.length && body[i][0] === "-") dels.push(body[i++]);
    while (i < body.length && body[i][0] === "+") adds.push(body[i++]);
    for (let j = 0; j < Math.max(dels.length, adds.length); j++) {
      const dl = dels[j], ad = adds[j];
      const w = dl !== undefined && ad !== undefined ? wordDiff(dl.slice(1), ad.slice(1)) : null;
      const nn = ad !== undefined ? n : null;
      rows.push(h("tr", {},
        nn !== null ? whoCell(who[nn], byS, colour) : h("td", { class: "cwho" }),
        h("td", { class: "ln" }, dl !== undefined ? String(o++) : ""), h("td", { class: "c " + (dl !== undefined ? "sdel" : "sempty") }, dl !== undefined ? lineText(dl, w && wordNodes(w[0], "wdel"), false) : ""),
        h("td", { class: "ln" }, ad !== undefined ? String(n++) : ""), h("td", { class: "c " + (ad !== undefined ? "sadd" : "sempty") }, ad !== undefined ? lineText(ad, w && wordNodes(w[1], "wadd"), false) : "")));
    }
  }
  return h("table", { class: "dt split" },
    h("colgroup", {}, h("col", { style: "width:6px" }), h("col", { style: "width:44px" }), h("col", {}), h("col", { style: "width:44px" }), h("col", {})),
    rows);
}

// Two attempts at the same work, file by file.
async function compareView(arg) {
  const [a, b] = String(arg || "").split("-").map(Number);
  const d = await api("GET", `/api/tasks/${a}/code/compare/${b}`);
  const side = (s, name) => h("div", { class: "card" },
    h("h3", { style: "margin-top:0" }, name + " · task " + s.id + (s.model ? " · " + s.model : "")),
    h("div", { class: "small" }, s.title), h("div", { class: "muted small" }, s.status + " · " + s.files + " file" + (s.files === 1 ? "" : "s") + " ",
      h("span", { class: "add-n" }, "+" + s.added), " ", h("span", { class: "del-n" }, "−" + s.removed)));
  const open = h("div", {});
  const showDiff = async (file) => {
    try {
      const df = await api("GET", `/api/tasks/${a}/code/compare/${b}/diff?file=${encodeURIComponent(file)}`);
      const lines = df.diff.split("\n");
      open.replaceChildren(h("h2", {}, file, h("span", { class: "muted small" }, "  − is task " + a + ", + is task " + b)),
        h("div", { class: "card ccode" }, df.diff.trim() ? inlineDiffTable(lines, {}, {}, {}, () => null, a, file) : empty("The same in both.")));
    } catch (e) { handleError(e); }
  };
  return h("div", {},
    h("a", { href: "#/code/" + a }, "‹ Back to the code view"),
    h("h1", {}, "Compare attempts"),
    h("div", { class: "grid2" }, side(d.a, "A"), side(d.b, "B")),
    h("div", { class: "card", style: "margin-top:14px" }, h("div", { class: "table-wrap" }, h("table", { class: "small" },
      h("tr", {}, h("th", {}, "File"), h("th", {}, "A changed"), h("th", {}, "B changed"), h("th", {}, "A against B"), h("th", {})),
      d.files.map((f) => h("tr", {},
        h("td", {}, h("code", {}, f.path)),
        h("td", {}, f.a ? "+" + f.a.added + " −" + f.a.removed : "—"),
        h("td", {}, f.b ? "+" + f.b.added + " −" + f.b.removed : "—"),
        h("td", {}, f.same ? h("span", { class: "muted" }, "same") : f.lines_different + " lines differ"),
        h("td", {}, h("div", { class: "row" },
          !f.same && h("button", { class: "small", onclick: () => showDiff(f.path) }, "Diff"),
          !f.same && h("button", { class: "small", title: "Open both copies side by side in VS Code", onclick: act(() => api("POST", `/api/tasks/${a}/code/open`, { file: f.path, other: b }), "Opened in VS Code") }, "VS Code"),
          !f.same && h("button", { class: "small", title: "Copy B's version of this file into A's folder, as a step you can undo", onclick: act(async () => {
            if (!confirm(`Replace ${f.path} in task ${a} with task ${b}'s version?`)) throw new Error("Kept.");
            return api("POST", `/api/tasks/${a}/code/take`, { other: b, file: f.path });
          }, (x) => x.message) }, "Take B's"))))))),
      !d.files.length && empty("Neither attempt changed any files.")),
    h("p", { class: "muted small" }, "Take B's copies that file into A's folder as a step of its own, so you can mix the best of both and still merge one branch. Undo it from A's code view."),
    open);
}

// Every step of an epic, newest first, across the folders its tasks used.
async function codeLog(id) {
  const d = await api("GET", `/api/epics/${id}/code`);
  const models = [...new Set(d.steps.map((r) => r.step.model).filter(Boolean))];
  const pickModel = h("select", { class: "small", onchange: () => draw() }, h("option", { value: "" }, "All models"), models.map((m) => h("option", { value: m }, m)));
  const list = h("div", {});
  const draw = () => list.replaceChildren(...d.steps.filter((r) => !pickModel.value || r.step.model === pickModel.value).map((r) => {
    const s = r.step;
    return h("div", { class: "clog clickable", onclick: () => { codeState.task = null; codeState.pick = s.kind === "start" ? null : s.sha; location.hash = "#/code/" + r.view_task; } },
      h("span", { class: "mono muted" }, shortSha(s.sha)),
      h("span", { class: "cdot", style: "background:" + (s.kind === "step" ? STEP_COLOURS[(s.task_id || 0) % STEP_COLOURS.length] : "var(--muted)") }),
      h("div", { class: "grow" }, h("div", {}, s.title),
        h("div", { class: "muted small" }, [r.task_title && "task " + s.task_id + " " + r.task_title, stepWho(s), stepWhen(s.at)].filter(Boolean).join(" · "), " ",
          s.kind !== "start" && [h("span", { class: "add-n" }, "+" + s.added), " ", h("span", { class: "del-n" }, "−" + s.removed)])));
  }));
  draw();
  return h("div", {},
    h("a", { href: "#/epics/" + id }, "‹ Back to the epic"),
    h("h1", {}, "Commit log"),
    h("p", { class: "muted small" }, "Every step the epic's tasks took, newest first" + (d.folders > 1 ? `, across ${d.folders} folders` : "") + ". Click one to see its changes."),
    survivalCard(`/api/epics/${id}/code/survival`, "Whose code survived in this epic"),
    h("div", { class: "row", style: "margin:10px 0" }, pickModel),
    d.steps.length ? h("div", { class: "card" }, list) : empty("No steps recorded yet. Steps are recorded from Forge 0.42 on."));
}
