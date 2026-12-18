// ---------- Reviewing a task's changes ----------

// Split a unified diff into one piece per file, keyed by its path.
function splitDiff(diff) {
  const files = {};
  let current = null;
  for (const line of diff.split("\n")) {
    const m = line.match(/^diff --git a\/(.*) b\/(.*)$/);
    if (m) { current = m[2]; files[current] = []; continue; }
    if (current !== null) files[current].push(line);
  }
  return files;
}

// ---------- Word-level changes ----------

// The words that changed between a removed line and the added line that
// replaced it, tinted, so a one-word change is easy to see. Lines too long
// or too different are left whole.
function diffTokens(s) { return s.match(/\w+|\s+|[^\w\s]/g) || []; }
function wordDiff(a, b) {
  const x = diffTokens(a), y = diffTokens(b);
  if (!x.length || !y.length || x.length * y.length > 160000) return null;
  // Longest common subsequence of the tokens.
  const n = x.length, m = y.length;
  const t = Array.from({ length: n + 1 }, () => new Uint16Array(m + 1));
  for (let i = n - 1; i >= 0; i--) for (let j = m - 1; j >= 0; j--)
    t[i][j] = x[i] === y[j] ? t[i + 1][j + 1] + 1 : Math.max(t[i + 1][j], t[i][j + 1]);
  const same = (arr) => arr.filter((w) => /\S/.test(w)).length;
  const common = [];
  let i = 0, j = 0;
  const keepA = new Array(n).fill(false), keepB = new Array(m).fill(false);
  while (i < n && j < m) {
    if (x[i] === y[j]) { keepA[i] = keepB[j] = true; common.push(x[i]); i++; j++; }
    else if (t[i + 1][j] >= t[i][j + 1]) i++; else j++;
  }
  // Too little in common: the whole line changed.
  if (same(common) < 0.3 * Math.max(same(x), same(y))) return null;
  const parts = (toks, keep) => {
    const out = [];
    toks.forEach((w, k) => {
      // Spaces between two changed words belong to the change.
      const c = !keep[k] || (/^\s+$/.test(w) && k > 0 && k < toks.length - 1 && !keep[k - 1] && !keep[k + 1]);
      const last = out[out.length - 1];
      if (last && last.changed === c) last.text += w; else out.push({ text: w, changed: c });
    });
    // A bracket or two kept between two changes reads as part of them.
    for (let k = 1; k < out.length - 1; k++) {
      if (!out[k].changed && out[k - 1].changed && out[k + 1].changed && out[k].text.length <= 3 && !/\w/.test(out[k].text)) {
        out[k - 1].text += out[k].text + out[k + 1].text;
        out.splice(k, 2);
        k--;
      }
    }
    return out;
  };
  return [parts(x, keepA), parts(y, keepB)];
}

// The changed words as nodes: tinted spans and plain text.
function wordNodes(parts, cls) {
  return parts.map((p) => (p.changed ? h("span", { class: cls }, p.text) : document.createTextNode(p.text)));
}

// For a list of unified diff lines: which line pairs with which, as
// { index: nodes } for the text after the +/- mark.
function wordHighlights(lines) {
  const out = {};
  let k = 0;
  while (k < lines.length) {
    if (!lines[k] || lines[k][0] !== "-" || lines[k].startsWith("---")) { k++; continue; }
    const dels = [], adds = [];
    while (k < lines.length && lines[k] && lines[k][0] === "-" && !lines[k].startsWith("---")) dels.push(k++);
    while (k < lines.length && lines[k] && lines[k][0] === "+" && !lines[k].startsWith("+++")) adds.push(k++);
    for (let p = 0; p < Math.min(dels.length, adds.length); p++) {
      const w = wordDiff(lines[dels[p]].slice(1), lines[adds[p]].slice(1));
      if (w) { out[dels[p]] = wordNodes(w[0], "wdel"); out[adds[p]] = wordNodes(w[1], "wadd"); }
    }
  }
  return out;
}

// A diff line's text, with its changed words tinted when it has a pair.
function lineText(l, nodes, keepMark) {
  if (!nodes) return keepMark ? (l || " ") : (l.slice(1) || " ");
  return keepMark ? [l[0], ...nodes] : nodes;
}

// A file's diff. With a task, click a line to comment on it; the comments
// go back to the task together as one correction.
function diffLines(lines, file, taskId) {
  let oldN = 0, newN = 0;
  const pre = h("pre", { class: "diff" + (taskId ? " commentable" : "") });
  const words = wordHighlights(lines);
  for (const [k, l] of lines.entries()) {
    if (/^(index |new file|deleted file|similarity|rename |--- |\+\+\+ )/.test(l)) continue;
    const m = l.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)/);
    let where = null;
    if (m) { oldN = +m[1]; newN = +m[2]; }
    else if (l.startsWith("+")) where = "line " + newN++;
    else if (l.startsWith("-")) where = "old line " + oldN++;
    else if (l.startsWith("\\")) where = null;
    else { where = "line " + newN++; oldN++; }
    const row = h("div", { class: l.startsWith("@@") ? "hunk" : l.startsWith("+") ? "add" : l.startsWith("-") ? "del" : "" }, lineText(l, words[k], true));
    pre.append(row);
    if (taskId && where) {
      row.title = "Comment on " + where;
      row.addEventListener("click", () => lineComment(row, taskId, file, where, l));
    }
    for (const c of (lineComments[taskId] || []).filter((c) => c.file === file && c.where === where)) row.after(commentNote(taskId, c));
  }
  return pre;
}

// Comments waiting to be sent, by task.
const lineComments = {};
function commentNote(taskId, c) {
  return h("div", { class: "line-comment" }, h("span", {}, "💬 " + c.text),
    h("button", { class: "small", onclick: (e) => {
      lineComments[taskId] = lineComments[taskId].filter((x) => x !== c);
      e.target.closest(".line-comment").remove();
      drawCommentBar(taskId);
    } }, "Remove"));
}
function lineComment(row, taskId, file, where, code) {
  if (row.nextSibling && row.nextSibling.classList && row.nextSibling.classList.contains("line-edit")) return;
  const box = h("input", { placeholder: "What should change here?" });
  const save = () => {
    const text = box.value.trim();
    if (!text) return ed.remove();
    const c = { file, where, code: code.slice(0, 160), text };
    (lineComments[taskId] = lineComments[taskId] || []).push(c);
    ed.replaceWith(commentNote(taskId, c));
    drawCommentBar(taskId);
  };
  const ed = h("div", { class: "line-edit" }, box,
    h("button", { class: "small primary", onclick: save }, "Add"),
    h("button", { class: "small", onclick: () => ed.remove() }, "Cancel"));
  box.addEventListener("keydown", (e) => { if (e.key === "Enter") save(); if (e.key === "Escape") ed.remove(); });
  row.after(ed);
  box.focus();
}
// The "send comments" bar above the files.
function drawCommentBar(taskId) {
  const bar = document.getElementById("comment-bar-" + taskId);
  if (!bar) return;
  const list = lineComments[taskId] || [];
  refill(bar, ...(list.length ? [h("div", { class: "banner row spread" },
    h("span", {}, list.length + " comment" + (list.length === 1 ? "" : "s") + " on the changes, not sent yet."),
    h("button", { class: "primary small", onclick: act(async () => {
      const body = "Comments on your changes; fix each one:\n" +
        list.map((c) => `- ${c.file}, ${c.where} (\`${c.code.replace(/`/g, "'")}\`): ${c.text}`).join("\n");
      const r = await api("POST", `/api/tasks/${taskId}/notes`, { kind: "correction", body });
      if (!r.requeued) await api("POST", `/api/tasks/${taskId}/queue`, {});
      lineComments[taskId] = [];
    }, "Sent; the task works on your comments") }, "Send to the task"))] : []));
}

function changesSection(t) {
  const box = h("div", {}, h("h2", {}, "Changes"), h("div", { class: "muted small" }, "Loading the changes…"));
  api("GET", `/api/tasks/${t.id}/changes`).then((r) => {
    refill(box, h("h2", {}, "Changes"));
    if (!r.available) {
      box.append(h("div", { class: "card muted small" }, r.why, r.folder ? " Folder: " + r.folder : ""));
      return;
    }
    const c = r.changes;
    if (c.merged && !c.files.length) {
      box.append(h("div", { class: "card muted small" }, `Everything from ${c.branch} is in ${c.base}.`));
      if (r.github) box.append(prCard(t));
      return;
    }
    const pieces = splitDiff(c.diff);
    const added = c.files.reduce((n, f) => n + f.added, 0);
    const removed = c.files.reduce((n, f) => n + f.removed, 0);
    box.append(h("div", { class: "card" },
      h("div", { class: "row spread" },
        h("div", {},
          h("strong", {}, `${c.files.length} file${c.files.length === 1 ? "" : "s"} changed `),
          h("span", { class: "add-n" }, "+" + added), " ", h("span", { class: "del-n" }, "−" + removed),
          h("div", { class: "muted small" },
            `On ${c.branch}` + (c.ahead ? `, ${c.ahead} commit${c.ahead === 1 ? "" : "s"} ahead of ${c.base}` : "") +
            (c.uncommitted ? `, ${c.uncommitted} not committed yet` : ""))),
        h("div", { class: "row" },
          h("label", { class: "small row", title: "Put the task's work on " + c.base + " as one commit, then delete its branch" },
            h("input", { type: "checkbox", checked: squashPref(), onchange: (e) => squashPref(e.target.checked) }), "Squash"),
          h("button", { class: "primary", title: `Merge into ${c.base}`, onclick: act(() => api("POST", `/api/tasks/${t.id}/changes/merge`, { squash: squashPref() }), (r) => r.message) }, "Merge into " + c.base),
          r.github && h("button", { title: "Push the branch to GitHub and open a pull request into " + c.base, onclick: act(async () => {
            const pr = await api("POST", `/api/tasks/${t.id}/changes/pr`);
            window.open(pr.url, "_blank", "noopener");
            return pr;
          }, (pr) => pr.how === "link" ? "Pushed. Finish the pull request on GitHub" + (pr.note ? " (" + pr.note + ")" : "") : "Pull request opened") }, "Open a pull request"),
          h("button", { class: "danger", title: "Delete the task's branch and folder", onclick: act(async () => {
            if (!confirm(`Throw away everything on ${c.branch}? This cannot be undone.`)) throw new Error("Kept.");
            return api("POST", `/api/tasks/${t.id}/changes/discard`);
          }, "Thrown away") }, "Throw away"))),
      c.truncated && h("div", { class: "banner", style: "margin-top:10px" }, "The diff is very long, so only the start is shown."),
      h("div", { class: "muted small", style: "margin-top:8px" }, "Click a line to comment on it. Your comments go back to the task together."),
      h("div", { id: "comment-bar-" + t.id }),
      h("div", { class: "files" }, c.files.map((f) => {
        const d = h("details", { class: "file" },
          h("summary", {},
            h("span", { class: "pill " + f.status }, f.status),
            h("span", { class: "mono grow" }, f.path),
            h("span", { class: "add-n" }, "+" + f.added), h("span", { class: "del-n" }, "−" + f.removed)));
        if (openFiles.has(t.id + ":" + f.path)) d.open = true;
        d.addEventListener("toggle", () => {
          const key = t.id + ":" + f.path;
          if (d.open) {
            openFiles.add(key);
            if (d.children.length === 1) d.append(diffLines(pieces[f.path] || ["(no text to show)"], f.path, t.id));
          } else openFiles.delete(key);
        });
        if (d.open) d.append(diffLines(pieces[f.path] || ["(no text to show)"], f.path, t.id));
        return d;
      }))));
    if (r.github) box.append(prCard(t));
    drawCommentBar(t.id);
  }).catch((e) => refill(box, h("h2", {}, "Changes"), h("div", { class: "card bad small" }, e.message)));
  return box;
}

const openFiles = new Set();

// Whether Merge squashes the task's commits into one; remembered.
function squashPref(set) {
  try {
    if (set !== undefined) localStorage.setItem("forge-squash", set ? "1" : "0");
    return localStorage.getItem("forge-squash") === "1";
  } catch { return false; }
}

// ---------- Containers: Python in Docker ----------

let sandboxCache = null;
// The choices for a task's Python. A step of an epic defaults to the
// epic's container, shared by the steps that share its folder.
async function pythonOptions(inEpic) {
  const first = inEpic ? "Python: the epic's container" : "Python: shared";
  try {
    if (!sandboxCache) sandboxCache = await api("GET", "/api/sandbox");
  } catch (e) { if (e instanceof NeedToken) throw e; return [["", first]]; }
  const opts = [["", first]];
  if (inEpic) opts.push(["shared", "Python: shared"]);
  for (const p of sandboxCache.profiles) {
    if (p.name !== sandboxCache.default_profile) opts.push(["shared:" + p.name, "Python: shared " + p.name]);
  }
  for (const p of sandboxCache.profiles) opts.push(["own:" + p.name, "Python: own " + p.name + " container"]);
  opts.push(["off", "No Python"]);
  return opts;
}
function pythonChoice(v) {
  if (!v) return {};
  const [mode, profile] = v.split(":");
  return { python: mode, python_profile: profile || null };
}
// A task's Python choice, changed from its page.
// The model for a task's next run: one you choose, or Forge's pick.
function modelPicker(id, current, options) {
  if (current && !options.some((o) => o[0] === current)) options = [...options, [current, current]];
  const sel = select(options, current || "", { title: "Which model the next run uses. Automatic picks the best one for this kind of work." });
  sel.addEventListener("change", act(() => api("POST", `/api/tasks/${id}/model`, { model: sel.value || null }),
    () => (sel.value ? "The next run uses " + sel.value : "Forge picks the model for the next run")));
  return sel;
}

function pythonPicker(id, current, options, inEpic) {
  let value = current || "";
  if (!inEpic && (value === "shared" || value === "shared:" + (sandboxCache && sandboxCache.default_profile))) value = "";
  if (value === "epic") value = "";
  if (value === "own" && sandboxCache) value = "own:" + sandboxCache.default_profile;
  const sel = select(options, value, { title: "Where this task's Python runs, from its next run" });
  sel.addEventListener("change", act(() => {
    const c = pythonChoice(sel.value);
    return api("POST", `/api/tasks/${id}/sandbox`, { mode: c.python || "", profile: c.python_profile || null });
  }, "Saved for the next run"));
  return sel;
}
function describeSandbox(choice, inEpic) {
  if (choice === "off") return "no Python";
  const [mode, profile] = (choice || "").split(":");
  const m = mode || (inEpic ? "epic" : "shared");
  return ({ own: "own container", epic: "the epic's container", shared: "shared container" }[m] || m + " container") + (profile ? " (" + profile + ")" : "");
}

// Where a task's commands run, as Forge decides it (not the model): an
// epic's step or a task given a container runs every command there; other
// tasks send only python, pip and uv there; without Python, the PC.
function runsIn(choice, inEpic) {
  if (choice === "off") return { where: "pc", text: "Runs on this PC", tip: "No container: commands run on this PC, in the task's folder, with your approvals." };
  const mode = (choice || "").split(":")[0] || (inEpic ? "epic" : "shared");
  if (mode === "shared") return { where: "mixed", text: "Python in container", tip: "python, pip and uv commands run in the shared container (Linux, no internet, only the task's folder). Other commands run on this PC in the task's folder, with your approvals." };
  return { where: "container", text: "Runs in container", tip: "Every command runs in " + describeSandbox(choice, inEpic) + ": Linux, no internet, only the task's folder and any folders the epic may read. Nothing runs on this PC. If Docker isn't running, commands fail rather than run on the PC." };
}
// With what the server worked out (`c`), the badge says what will really
// happen, e.g. on this PC because Python is off in its freedom.
function runsInBadge(choice, inEpic, c) {
  const r = runsIn(choice, inEpic);
  if (c) {
    const where = { container: "container", python: "mixed", pc: "pc" }[c.commands] || r.where;
    const text = { container: "Runs in container", mixed: "Python in container", pc: "Runs on this PC" }[where];
    return h("span", { class: "pill runs-" + where, title: c.summary }, text);
  }
  return h("span", { class: "pill runs-" + r.where, title: r.tip }, r.text);
}

// "Where it runs": commands, the folder it may change, what else it may
// read, the internet, and what happens if Docker is off. One line each.
function whereItRuns(c, who) {
  if (!c) return null;
  const line = (label, ...value) => h("div", { class: "where-row" }, h("span", { class: "muted" }, label), h("span", {}, ...value));
  const commands = c.commands === "container"
    ? ["In the container ", h("code", {}, c.container), ". Nothing runs on this PC."]
    : c.commands === "python"
      ? ["Python in ", h("code", {}, c.container), c.shell ? "; other commands on this PC, asking you first where its freedom says." : ". Its freedom gives it no other commands."]
      : c.shell ? ["On this PC" + (c.why_pc ? ", because " + c.why_pc : "") + ", asking you first where its freedom says."]
        : ["None: its freedom gives it no commands" + (c.why_pc ? ", and " + c.why_pc : "") + "."];
  return h("div", { class: "card where-runs", style: "margin-top:14px" },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, "Where " + (who || "it") + " runs"), runsInBadge(null, false, c)),
    line("Commands", ...commands),
    line("Files it can change", c.folder ? h("code", {}, c.folder) : "a folder of its own, made when it starts"),
    c.commands !== "pc" && line("Can also read", c.reads.length ? c.reads.map((r, i) => [i ? ", " : "", h("code", {}, r)]) : "nothing else (an epic can add folders or drives in its Setup)"),
    line("Internet", (c.web_tools ? "its web tools can search and open pages" : "no web tools") + "; " +
      (c.commands === "container" ? "commands have no internet" : c.commands === "python" ? (c.shell ? "Python has no internet, other commands do" : "Python has no internet") : c.shell ? "commands can reach the internet" : "no commands")),
    line("If Docker is off", c.commands === "container" ? "commands stop with an error. They never fall back to this PC."
      : c.commands === "python" ? "Python commands stop with an error; the rest still run on this PC."
        : "not needed"));
}

// The container check's badge: passed (commands go ahead by your rules),
// failed (they ask, with what failed) or not checked yet.
function checkBadge(c) {
  const k = c.check || {};
  const last = k.quick && !k.quick.passed ? k.quick : k.full;
  const badge = (cls, word) => h("span", { class: "pill " + cls }, word);
  if (!last) return h("span", {}, badge("queued", "not checked"), h("span", { class: "muted small" }, " asks until checked"));
  const when = last.at ? " " + ago(last.at) : "";
  if (k.trusted) {
    return h("span", { title: last.items.map((i) => "✓ " + i.name).join("\n") }, badge("done", "passed"), h("span", { class: "muted small" }, when));
  }
  const failed = last.items.filter((i) => !i.ok);
  return h("div", {},
    badge(failed.length ? "failed" : "queued", failed.length ? "failed" : "due again"), h("span", { class: "muted small" }, failed.length ? when + " · asks first" : " " + (k.why_not || "not trusted yet")),
    failed.length ? h("ul", { class: "small", style: "margin:4px 0 0 16px;padding:0" },
      failed.map((i) => h("li", {}, i.name + (i.detail ? ": " + i.detail : "")))) : null);
}

async function containers() {
  const r = await api("GET", "/api/sandbox");
  sandboxCache = r;
  const d = r.docker;
  const shared = r.containers.filter((c) => c.kind === "shared");
  const idle = h("input", { type: "number", min: "1", max: "1440", value: String(r.idle_minutes), style: "width:80px" });
  const onSwitch = h("input", { type: "checkbox", checked: r.enabled ? "checked" : null });
  onSwitch.addEventListener("change", act(() => api("POST", "/api/sandbox/enabled", { enabled: onSwitch.checked }),
    (x) => x.enabled ? "Python is on" : "Python is off for every task"));
  const name = h("input", { placeholder: "name, e.g. web-scraping", "data-keep": "sb-name" });
  const pkgs = h("input", { placeholder: "packages, e.g. requests, beautifulsoup4", "data-keep": "sb-pkgs" });
  const base = h("input", { placeholder: "python:3.12-slim", "data-keep": "sb-base" });
  const image = h("input", { placeholder: "or an existing image to use as it is", "data-keep": "sb-image" });
  return h("div", {},
    h("h1", {}, "Containers"),
    h("p", { class: "muted" }, "Models can run Python in Docker containers: no internet, only the task's own folder, and capped CPU, memory and time. ",
      "Ordinary tasks share one container that starts when needed and stops when idle. Epic tasks, and tasks you choose, get a container of their own that is removed when they finish."),
    h("div", { class: "card " + (d.running ? "" : "attention") },
      h("div", { class: "row spread" },
        h("div", {}, h("strong", {}, d.running ? "Docker " + d.version + " is running" : d.installed ? "Docker is not running" : "Docker is not installed"),
          d.problem && h("div", { class: "muted small" }, d.problem)),
        h("label", { class: "row small", style: "gap:6px;margin:0" }, onSwitch, "Let tasks run Python")),
      h("div", { class: "row small", style: "margin-top:10px" },
        h("span", { class: "muted" }, "Stop the shared container after"), idle, h("span", { class: "muted" }, "minutes unused"),
        h("button", { class: "small", onclick: act(() => api("POST", "/api/sandbox/enabled", { enabled: r.enabled, idle_minutes: Number(idle.value) }), "Saved") }, "Save"))),
    d.running ? await allContainersSection() : "",
    h("h2", {}, "Forge's own containers"),
    r.containers.length ? h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Container"), h("th", {}, "For"), h("th", {}, "State"), h("th", {}, "Check"), h("th", { class: "num" }, "CPU"), h("th", {}, "Memory"), h("th", {}, "")),
      r.containers.map((c) => h("tr", {},
        h("td", {}, c.name, h("div", { class: "muted small" }, c.profile)),
        h("td", {}, c.kind === "shared" ? "Every ordinary task" : h("a", { href: "#/tasks/" + c.task_id }, "Task #" + c.task_id)),
        h("td", {}, pill(c.running ? "running" : "stopped"), h("div", { class: "muted small" }, c.status + (c.idle_minutes !== null && c.idle_minutes !== undefined ? " · used " + c.idle_minutes + " min ago" : ""))),
        h("td", {}, checkBadge(c)),
        h("td", { class: "num" }, c.cpu_percent !== null && c.cpu_percent !== undefined ? c.cpu_percent.toFixed(1) + "%" : "–"),
        h("td", { class: "small" }, c.memory || "–"),
        h("td", {}, c.running && h("div", { class: "row" },
          h("button", { class: "small", onclick: act(() => api("POST", "/api/sandbox/containers/" + encodeURIComponent(c.name) + "/check", {}),
            (x) => x.check && x.check.trusted ? "Check passed" : "Check failed: see the row") }, "Check now"),
          h("button", { class: "small", onclick: act(() => api("POST", "/api/sandbox/containers/" + encodeURIComponent(c.name) + "/stop", {}), "Stopped") }, c.kind === "shared" ? "Stop" : "Remove")))))))
      : empty(d.running ? "None. The shared container starts when a task first runs Python." : "None."),
    h("h2", {}, "Container profiles"),
    h("p", { class: "muted small" }, "What a container has installed. Pick one for a task on Home or on the task's page. Forge builds each image the first time it is used, or when you press Build."),
    h("div", { class: "table-wrap" }, h("table", {},
      h("tr", {}, h("th", {}, "Profile"), h("th", {}, "Packages"), h("th", {}, "Limits"), h("th", {}, "Image"), h("th", {}, "")),
      r.profiles.map((p) => h("tr", {},
        h("td", {}, h("strong", {}, p.name), p.name === r.default_profile && h("span", { class: "muted small" }, " (default)"), h("div", { class: "muted small" }, p.description)),
        h("td", { class: "small" }, p.custom_image ? "your image" : (p.packages.length ? p.packages.join(", ") : "standard library") , h("div", { class: "muted small" }, p.custom_image ? p.image : p.base)),
        h("td", { class: "small" }, p.cpus + " CPUs, " + gb(p.memory_mb) + " GB"),
        h("td", {}, pill(p.building ? "running" : p.built ? "done" : "queued"), h("span", { class: "muted small" }, p.building ? " building" : p.built ? " ready" : " not built yet")),
        h("td", {}, h("div", { class: "row" },
          d.running && !p.building && h("button", { class: "small", onclick: act(() => api("POST", "/api/sandbox/profiles/" + p.name + "/build", {}), "Building; this can take a few minutes") }, p.built ? "Rebuild" : "Build"),
          d.running && !shared.some((c) => c.profile === p.name && c.running) && h("button", { class: "small", onclick: act(() => api("POST", "/api/sandbox/shared", { profile: p.name }), "Started") }, "Start shared"),
          p.from_window && h("button", { class: "small danger", onclick: act(() => api("DELETE", "/api/sandbox/profiles/" + p.name), "Removed") }, "Remove"))))))),
    h("div", { class: "card" },
      h("h3", {}, "Add a profile"),
      h("div", { class: "grid2" }, field("Name", name), field("Packages", pkgs), field("Base image", base), field("Use an image as it is", image)),
      h("div", { class: "row", style: "margin-top:10px" },
        h("button", { class: "primary", onclick: act(async () => {
          const r2 = await api("POST", "/api/sandbox/profiles", {
            name: name.value, base: base.value || null, image: image.value || null,
            packages: pkgs.value.split(",").map((x) => x.trim()).filter(Boolean),
          });
          name.value = ""; pkgs.value = ""; base.value = ""; image.value = "";
          sandboxCache = null;
          return r2;
        }, (x) => "Added " + x.profile.name) }, "Add"),
        h("span", { class: "muted small" }, "Packages are installed from PyPI when the image is built; the container itself never has the internet."))));
}

// The task's pull request on GitHub: each check with a tick, a cross or
// "running", and Merge on GitHub once they pass. It looks again every 30
// seconds while checks run and the card is on screen.
const CHECK_MARK = { success: "\u2713", neutral: "\u2713", skipped: "\u2013", failure: "\u2717", timed_out: "\u2717", cancelled: "\u2717", action_required: "!" };
function prCard(t) {
  const card = h("div", { class: "card pr-card", "data-pr": String(t.id) });
  const load = async () => {
    const r = await api("GET", `/api/tasks/${t.id}/changes/pr/status`);
    if (!r.pr) { card.remove(); return; }
    const p = r.pr;
    if (r.error) {
      refill(card, h("h3", {}, "Pull request"), h("p", { class: "small" }, h("a", { href: p.url, target: "_blank", rel: "noopener" }, p.url)),
        h("p", { class: "warn-text small" }, "Couldn't read its checks: " + r.error));
      return;
    }
    const words = p.merged ? "Merged on GitHub" : p.state === "closed" ? "Closed without merging" :
      { passing: "All checks passed", failing: "A check failed", running: "Checks are running", none: "No checks on it" }[p.overall];
    const tone = p.merged || p.overall === "passing" ? "ok-text" : p.overall === "failing" ? "warn-text" : "muted";
    refill(card,
      h("div", { class: "row spread" },
        h("div", {}, h("h3", { style: "margin:0" }, "Pull request"),
          h("a", { class: "small", href: p.url, target: "_blank", rel: "noopener" }, p.title || p.url),
          h("div", { class: "small " + tone }, words + (p.draft ? " · still a draft" : ""))),
        h("div", { class: "row" },
          h("button", { class: "small", onclick: act(load, "Looked again") }, "Refresh"),
          !p.merged && p.state === "open" && h("button", { class: "primary", disabled: !p.can_merge || null,
            title: p.can_merge ? "Squash-merge it on GitHub" : "Waits for the checks to pass and for GitHub to see no conflict",
            onclick: act(async () => {
              if (!confirm("Squash-merge this pull request on GitHub?")) throw new Error("Not merged.");
              const m = await api("POST", `/api/tasks/${t.id}/changes/pr/merge`);
              await load();
              return m;
            }, (m) => m.message || "Merged") }, "Merge on GitHub"))),
      p.checks.length ? h("ul", { class: "pr-checks small" }, p.checks.map((c) =>
        h("li", {}, h("span", { class: "pr-mark " + (c.conclusion || "running") }, c.status === "completed" ? (CHECK_MARK[c.conclusion] || "?") : "\u25CB"), " ",
          c.url ? h("a", { href: c.url, target: "_blank", rel: "noopener" }, c.name) : c.name,
          c.status !== "completed" ? h("span", { class: "muted" }, " running") : ""))) : null,
      p.overall === "failing" ? h("p", { class: "small muted" }, "Open the failed check to read why, or reply to the task with what failed so it can fix it on the same branch and push again.") : null);
    if (p.overall === "running" && !p.merged) setTimeout(() => { if (card.isConnected) load().catch(() => {}); }, 30000);
  };
  refill(card, h("h3", {}, "Pull request"), h("p", { class: "muted small" }, "Reading its checks on GitHub\u2026"));
  load().catch((e) => refill(card, h("h3", {}, "Pull request"), h("p", { class: "warn-text small" }, String(e.message || e))));
  return card;
}
