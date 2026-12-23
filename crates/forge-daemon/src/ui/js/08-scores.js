// ---------- Answer scores ----------
// A review model scores answers out of 10 (see grading.rs), so trials,
// bake-offs and A/B tests say how good the answers were.

let qualityDays = 30;
let qualitySkill = "all";

function scoreTone(s) { return s >= 7.5 ? "ok" : s >= 5 ? "warn" : "bad"; }
function bigScore(s) {
  return h("span", { class: "big-score " + scoreTone(s) }, s.toFixed(1), h("span", { class: "muted out-of" }, " / 10"));
}
function scoreBar(s) {
  const pct = Math.max(0, Math.min(100, s * 10));
  return h("div", { class: "score-bar" },
    h("div", { class: "track" }, h("div", { class: "fill " + scoreTone(s), style: `width:${Math.max(pct, 2)}%` })),
    h("strong", {}, s.toFixed(1)));
}
function usd(v) { return v ? " · $" + v.toFixed(v >= 0.1 ? 2 : 4) : ""; }

function testCard(t) {
  const trial = t.batch.startsWith("trial-");
  const title = trial ? "Trial of " + t.models.join(", ") : "Bake-off: " + t.models.join(" vs ");
  return h("div", { class: "card" },
    h("div", { class: "row spread" },
      h("strong", {}, title, h("span", { class: "muted small" }, " · " + t.tasks + " past task" + (t.tasks === 1 ? "" : "s"))),
      t.judges.length > 0 && h("span", { class: "muted small" }, "Scored by " + t.judges.join(", ") + usd(t.usd))),
    t.avg_score === null || t.avg_score === undefined
      ? h("div", { class: "muted small", style: "margin-top:6px" }, "Not scored yet: answers are scored as they finish.")
      : h("div", { style: "margin-top:6px" },
        trial || t.per_model.length < 2
          ? h("div", { class: "row" }, bigScore(t.avg_score), h("span", { class: "muted" }, "average over " + t.scored + " answer" + (t.scored === 1 ? "" : "s")),
            t.before !== null && t.before !== undefined && h("span", {}, "The first runs of the same tasks scored ", h("strong", {}, t.before.toFixed(1)),
              `. Better on ${t.better}, the same on ${t.same}, worse on ${t.worse}.`))
          : h("div", { class: "table-wrap" }, h("table", {},
            h("tr", {}, h("th", {}, "Model"), h("th", {}, "Score"), h("th", { class: "num" }, "Answers")),
            t.per_model.map((m) => h("tr", {}, h("td", {}, m.model), h("td", {}, scoreBar(m.avg_score)), h("td", { class: "num" }, m.scored))))),
        t.weakest && t.scored > 1 && h("div", { class: "small", style: "margin-top:6px" },
          h("strong", {}, "Weakest: "), t.weakest.score.toFixed(1) + " on ",
          h("a", { href: "#/tasks/" + t.weakest.task_id }, t.weakest.title), t.weakest.reason ? ". " + t.weakest.reason : "")));
}

async function qualitySection() {
  const q = await api("GET", `/api/grading/quality?days=${qualityDays}&skill=${encodeURIComponent(qualitySkill)}`);
  const cur = q.currency;
  const days = select([["7", "Last 7 days"], ["30", "Last 30 days"], ["90", "Last 90 days"], ["365", "Last year"]], String(qualityDays), { "aria-label": "Period", style: "width:auto" });
  days.addEventListener("change", () => { qualityDays = Number(days.value); render(); });
  const skills = [["all", "All work"], ...q.skills.map((k) => [k, SKILL_TEXT[k] || k])];
  if (!skills.some(([k]) => k === qualitySkill)) skills.push([qualitySkill, SKILL_TEXT[qualitySkill] || qualitySkill]);
  const skill = select(skills, qualitySkill, { "aria-label": "Kind of work", style: "width:auto" });
  skill.addEventListener("change", () => { qualitySkill = skill.value; render(); });
  const tests = q.tests.slice(0, 4);
  return h("div", {},
    h("h2", {}, "Answer scores"),
    h("p", { class: "muted small" }, "A review model reads each task and its answer and scores it out of 10 for being correct, complete, following the instructions and clear. Trials, bake-offs, A/B tests and Try Forge asks are scored as they finish; anything else from its task's page. A model never scores its own answers, and a score never changes a task's outcome."),
    !q.settings.model && h("div", { class: "banner attention" },
      h("strong", {}, "No review model chosen yet. "), "Pick one under ", h("a", { href: "#/settings" }, "Settings › Scoring answers"),
      ": a local model costs only power; Claude or Gemini give fairer scores of local models within your cloud spend cap."),
    q.failed > 0 && h("div", { class: "banner attention small" },
      h("strong", {}, q.failed + " answer" + (q.failed === 1 ? "" : "s") + " could not be scored. "), q.last_error || "",
      " ", h("a", { href: "#/problems" }, "See problems")),
    tests.map(testCard),
    h("div", { class: "card" },
      h("div", { class: "row spread" },
        h("strong", {}, "Quality, cost and speed"),
        h("div", { class: "row" }, days, skill,
          q.settings.model && h("button", { class: "small", title: "Score finished answers from the last 30 days that have no score yet, a few at a time in the background", onclick: act(() => api("POST", "/api/grading/past", { days: 30, limit: 100 }), (r) => r.queued ? "Scoring " + r.queued + " past answers in the background" : "Every answer from the last 30 days is already scored") }, "Score past answers"))),
      q.waiting > 0 && h("div", { class: "muted small", style: "margin-top:4px" }, q.waiting + " answer" + (q.waiting === 1 ? " is" : "s are") + " waiting to be scored. A local review model waits until no task is running."),
      q.models.length ? h("div", { class: "table-wrap", style: "margin-top:8px" }, h("table", {},
        h("tr", {}, h("th", {}, "Model"), h("th", {}, "Where"), h("th", {}, "Score"), h("th", { class: "num" }, "Scored"),
          h("th", { class: "num" }, "Time per answer"), h("th", { class: "num" }, "Cost per answer"),
          h("th", { class: "num", title: "Average score for each hundredth of your currency an answer cost" }, "Score per " + cur + " cent")),
        q.models.map((m) => h("tr", {},
          h("td", {}, h("strong", {}, m.model), m.badges.map((b) => h("span", { class: "pill badge", style: "margin-left:6px" }, b))),
          h("td", { class: "muted small" }, (m.backend || "") + (m.cloud ? " (cloud)" : "")),
          h("td", {}, scoreBar(m.avg_score)),
          h("td", { class: "num" }, m.scored),
          h("td", { class: "num" }, m.seconds ? secs(m.seconds * 1000) : "–"),
          h("td", { class: "num" }, money(m.cost, cur)),
          h("td", { class: "num" }, m.per_cent ? (m.per_cent >= 10 ? m.per_cent.toFixed(0) : m.per_cent.toFixed(1)) : "–")))))
        : h("div", { class: "muted small", style: "margin-top:8px" }, "No scored answers in this period yet."),
      q.models.length > 0 && h("div", { class: "muted small" }, "Scores by " + (q.judges.join(", ") || "–") + ". Local costs are electricity at your rate; cloud costs are the bill. A model needs " + 5 + " scored answers before it can get a badge.")));
}

// The score card on a task's page.
async function scoreSection(t, runs) {
  const answered = runs.filter((r) => r.status === "succeeded" && r.outcome === "done" && (r.output || "").trim());
  if (!answered.length) return null;
  let d;
  try { d = await api("GET", `/api/tasks/${t.id}/scores`); } catch (e) { if (e instanceof NeedToken) throw e; return null; }
  const run = answered[0];
  const mine = d.grades.filter((g) => g.run_id === run.id);
  const g = mine[mine.length - 1];
  const scoring = d.scoring.includes(run.id);
  const picker = h("div", {});
  const yours = h("div", {});
  const scoreNow = (body) => act(() => api("POST", `/api/runs/${run.id}/score`, body), (r) => "Scored " + r.grade.score.toFixed(1) + " / 10 by " + r.grade.judge);
  const openPicker = async () => {
    const r = await api("GET", "/api/grading");
    const b = select([["", "Default backend"], ...r.backends.map((x) => [x.name, x.name + (x.cloud ? " (cloud)" : "")])], "", { "aria-label": "Backend", style: "width:auto" });
    const listId = "score-models-" + t.id;
    const m = h("input", { list: listId, placeholder: "review model, e.g. claude-sonnet-5-5", "aria-label": "Review model", style: "width:260px" });
    refill(picker, h("div", { class: "row", style: "margin-top:8px" }, b, m,
      h("datalist", { id: listId }, [...new Set([...r.models.map((x) => x.name), ...r.backends.map((x) => x.default_model).filter(Boolean)])].map((n) => h("option", { value: n }))),
      h("button", { class: "small primary", onclick: (ev) => { if (!m.value.trim()) { toast("Write the review model's name first.", true); return; } scoreNow({ backend: b.value || null, model: m.value.trim() })(ev); } }, "Score")));
  };
  const openYours = () => {
    const n = h("input", { type: "number", min: "0", max: "10", step: "0.5", "aria-label": "Your score out of 10", style: "width:80px", value: g && g.score !== null ? String(g.score) : "" });
    const why = h("input", { placeholder: "why (optional)", "aria-label": "Why", style: "min-width:220px" });
    refill(yours, h("div", { class: "row", style: "margin-top:8px" }, h("span", { class: "small" }, "Your score"), n, h("span", { class: "small muted" }, "/ 10"), h("div", { class: "grow" }, why),
      h("button", { class: "small primary", onclick: act(() => {
        const v = Number(n.value);
        if (n.value === "" || !(v >= 0 && v <= 10)) throw new Error("A score is from 0 to 10.");
        return api("POST", `/api/runs/${run.id}/your-score`, { score: v, reason: why.value });
      }, "Your score is saved; it counts over the review model's") }, "Save")));
  };
  const judge = g && (g.judge === "you" ? "your score" : "by " + g.judge + (g.judge_backend ? " on " + g.judge_backend : "") + usd(g.usd));
  const card = h("div", { class: "card" },
    h("div", { class: "row spread" }, h("strong", {}, "Answer score", h("span", { class: "muted small" }, " · run " + run.id + ", " + run.model)),
      g && h("span", { class: "muted small" }, judge + " · " + ago(g.at))),
    g && g.score !== null
      ? h("div", {},
        h("div", { style: "margin:6px 0" }, bigScore(g.score)),
        g.parts.map((p) => h("div", { class: "score-part" }, h("span", {}, p.name), scoreBar(p.score))),
        g.reason && h("div", { class: "score-why small" }, h("strong", {}, "Why: "), g.reason))
      : g && g.error
        ? h("div", { class: "banner attention small", style: "margin:8px 0 0" }, h("strong", {}, "Could not score it: "), g.error)
        : h("div", { class: "muted small", style: "margin-top:6px" }, scoring ? "Scoring now…" : d.on ? "Not scored yet." : "Not scored. Pick a review model under Settings › Scoring answers, or score it with one here."),
    h("div", { class: "row", style: "margin-top:10px" },
      !scoring && d.on && h("button", { class: "small", onclick: scoreNow({}) }, g ? "Score again" : "Score now"),
      !scoring && h("button", { class: "small", onclick: openPicker }, "Score with…"),
      h("button", { class: "small", onclick: openYours }, g && g.judge !== "you" ? "I disagree" : "Your score")),
    picker, yours,
    mine.length > 1 && h("details", { class: "small", style: "margin-top:8px" }, h("summary", {}, "Earlier scores of this answer"),
      mine.slice(0, -1).reverse().map((x) => h("div", { class: "muted" }, (x.score !== null ? x.score.toFixed(1) + " / 10" : "failed") + " · " + x.judge + " · " + ago(x.at) + (x.reason ? " · " + x.reason : x.error ? " · " + x.error : "")))));
  const sib = d.siblings || [];
  return h("div", {},
    h("h2", {}, "Score"),
    sib.length > 1 ? h("div", { class: "score-grid" }, card,
      h("div", { class: "card" },
        h("strong", {}, "Same task, other models"),
        sib.map((s) => h("a", { class: "sibling" + (s.task_id === t.id ? " this" : ""), href: "#/tasks/" + s.task_id },
          h("span", {}, s.model || "–", h("span", { class: "muted small" }, " " + s.note)),
          h("strong", {}, s.score !== null && s.score !== undefined ? s.score.toFixed(1) : h("span", { class: "muted small" }, s.status === "done" ? "not scored" : s.status)))),
        h("div", { class: "muted small", style: "margin-top:6px" }, "Trials and bake-offs re-run a past task, so the answers can be compared.")))
      : card);
}

// How each review model did on plainly bad answers: one that scores them
// above the line is too kind, and Forge passes over it.
function judgeTests(r) {
  const t = r.judge_tests || [];
  return h("div", { class: "small", style: "margin:6px 0 10px" },
    t.length ? t.map((c) => h("div", { class: c.too_kind ? "warn-text" : "" },
      c.model + ": scored plainly bad answers " + c.bad_avg.toFixed(1) + " out of 10 " + ago(c.at) + " · " +
      (c.too_kind ? "too kind, so it is not used to score" : "honest enough") + (c.fresh ? "" : " (tested again before its next score)")))
      : h("div", { class: "muted" }, "Each review model is first tested on three plainly bad answers; one that scores them above " + r.too_kind_above + " out of 10 is too kind and is not used. Models on the avoid list never score."),
    h("button", { class: "small", style: "margin-top:4px", onclick: act(() => api("POST", "/api/grading/test", {}), (x) => x.tests.map((c) => c.model + ": " + c.bad_avg.toFixed(1) + (c.too_kind ? " (too kind)" : " (honest)")).join(" · ")) }, "Test the review models now"));
}

// Settings › Scoring answers.
async function gradingSettings() {
  const r = await api("GET", "/api/grading");
  const s = r.settings;
  const backendOpts = [["", "Default backend"], ...r.backends.map((b) => [b.name, b.name + (b.cloud ? " (cloud)" : "")])];
  const names = [...new Set([...r.models.map((m) => m.name), ...r.backends.map((b) => b.default_model).filter(Boolean)])];
  const b1 = select(backendOpts, s.backend || "", { "aria-label": "Where the review model runs", style: "width:auto" });
  const m1 = h("input", { list: "grading-models", value: s.model || "", placeholder: "e.g. claude-sonnet-5-5 or qwen3:32b", "aria-label": "Review model", style: "width:260px" });
  const b2 = select(backendOpts, s.second_backend || "", { "aria-label": "Where the second choice runs", style: "width:auto" });
  const m2 = h("input", { list: "grading-models", value: s.second_model || "", placeholder: "optional, e.g. gpt-oss:20b", "aria-label": "Second choice", style: "width:260px" });
  const box = (label, on, tip) => { const c = h("input", { type: "checkbox", checked: on }); return [c, h("label", { class: "row small", style: "gap:8px", title: tip || null }, c, label)]; };
  const [trials, trialsL] = box("Model trials and bake-offs (past tasks run again on other models)", s.trials);
  const [ab, abL] = box("Prompt A/B tests, while one runs", s.ab_tests);
  const [tryF, tryL] = box("Try Forge test asks", s.try_forge);
  const [all, allL] = box("Every finished task", s.everything, "With a cloud review model this adds a little to every task's cost");
  let crit = s.criteria.map((c) => ({ ...c }));
  const critBox = h("div", {});
  const drawCrit = () => refill(critBox, 
    ...crit.map((c, i) => h("div", { class: "row crit-row" },
      h("input", { value: c.name, "aria-label": "Point", style: "width:180px", oninput: (e) => { c.name = e.target.value; } }),
      h("div", { class: "grow" }, h("input", { value: c.about, "aria-label": "What it means", placeholder: "What it means, for the review model", oninput: (e) => { c.about = e.target.value; } })),
      h("label", { class: "small muted row", style: "gap:4px" }, "Weight", h("input", { type: "number", min: "0.5", max: "10", step: "0.5", value: String(c.weight), "aria-label": "Weight of " + c.name, style: "width:64px", oninput: (e) => { c.weight = Number(e.target.value); } })),
      h("button", { class: "small", "aria-label": "Remove " + c.name, onclick: () => { crit.splice(i, 1); drawCrit(); } }, "Remove"))),
    h("div", { class: "row", style: "margin-top:6px" },
      crit.length < 8 && h("button", { class: "small", onclick: () => { crit.push({ name: "", about: "", weight: 1 }); drawCrit(); } }, "Add a point"),
      h("button", { class: "small", onclick: () => { crit = r.defaults.map((c) => ({ ...c })); drawCrit(); } }, "Back to Forge's points")));
  drawCrit();
  const sp = r.spend;
  return h("div", { class: "card" },
    h("datalist", { id: "grading-models" }, names.map((n) => h("option", { value: n }))),
    h("h3", { style: "margin-top:0" }, "Review model"),
    h("div", { class: "row" }, b1, m1),
    h("p", { class: "muted small" }, "A local model costs only power and waits until no task is running. Claude or Gemini judge local models more fairly; each score costs about a cent and counts towards your cloud cap (" +
      "$" + sp.month_usd.toFixed(2) + " of $" + sp.monthly_cap_usd.toFixed(2) + " this month). Cloud scoring sends the task and its answer to that service."),
    judgeTests(r),
    h("div", { class: "small" }, "Second choice, for answers the first one wrote, or once the cloud cap is reached"),
    h("div", { class: "row", style: "margin-top:4px" }, b2, m2),
    h("h3", { style: "margin-top:18px" }, "Score automatically"),
    trialsL, abL, tryL, allL,
    h("p", { class: "muted small" }, "Anything else can be scored from its task's page, or with Score past answers on the Models page."),
    h("h3", { style: "margin-top:18px" }, "What a good answer means"),
    h("p", { class: "muted small" }, "Each point is scored 0 to 10; the overall score weighs them by their weight. For code, the review model also sees the file changes and whether the check passed. The scoring prompt itself is under Prompts below."),
    critBox,
    h("div", { class: "row", style: "margin-top:12px" },
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/grading", {
        backend: b1.value || null, model: m1.value.trim() || null,
        second_backend: b2.value || null, second_model: m2.value.trim() || null,
        trials: trials.checked, ab_tests: ab.checked, try_forge: tryF.checked, everything: all.checked,
        criteria: crit.filter((c) => c.name.trim()),
      }), "Saved") }, "Save")));
}

let readingTry = null;

// Settings › Reading files.
async function readingSettings() {
  const r = await api("GET", "/api/reading");
  const s = r.settings;
  const st = r.setup || {};
  if (st.running) setTimeout(() => { if (view.name === "settings") render(); }, 2000);
  const ocr = select([
    ["auto", "Forge's OCR, then the vision model for pages it is unsure of"],
    ["builtin", "Forge's OCR only"],
    ["vision", "The vision model only (slower; best with tables and handwriting)"],
    ["tesseract", "Tesseract" + (r.tesseract ? "" : " (not installed)")],
    ["off", "Off: pictures are passed on as they are"],
  ], s.ocr, { "data-keep": "rd-ocr", "aria-label": "Read text in scans and photos" });
  const auto = r.auto_vision ? "Automatic: the task's own model if it can see, else " + r.auto_vision.name : "Automatic (no vision model installed yet)";
  const vis = select([["", auto], ...r.vision_models.map((m) => [m.backend + "\u0001" + m.name, m.name + " on " + m.backend])],
    s.vision_model ? (s.vision_backend || r.vision_models.find((m) => m.name === s.vision_model)?.backend || "") + "\u0001" + s.vision_model : "",
    { "data-keep": "rd-vision", "aria-label": "Vision model" });
  const speechOn = h("input", { type: "checkbox", checked: s.speech });
  const wm = select(r.speech.models.map((m) => [m.name, m.name + " (" + (m.mb >= 1000 ? (m.mb / 1024).toFixed(1) + " GB" : m.mb + " MB") + (m.ready ? ", downloaded" : "") + ")"]),
    s.whisper_model, { "data-keep": "rd-wm", "aria-label": "Whisper model", style: "width:auto" });
  const prog = h("input", { value: s.whisper_program || "", placeholder: "Leave empty to use the one Forge sets up", "data-keep": "rd-prog" });
  const keep = h("input", { type: "checkbox", checked: s.keep });
  const chosen = r.speech.models.find((m) => m.name === s.whisper_model) || {};
  const speechReady = !!r.speech.program && chosen.ready;
  const setupName = { ocr: "OCR", speech: "speech to text", clips: "frames from clips (ffmpeg)" }[st.what] || st.what;
  const progress = st.what && (st.running || st.error || st.step === "ready") && h("div", { class: "small", style: "margin-top:6px" },
    st.running ? "Setting up " + setupName + ": " + st.step + (st.total_mb ? " · " + st.done_mb + " of " + st.total_mb + " MB" : "") + "…"
      : st.error ? h("span", { class: "bad-text" }, "Setting up " + setupName + " failed: " + st.error)
      : h("span", { class: "ok-text" }, setupName.charAt(0).toUpperCase() + setupName.slice(1) + " is ready."));
  const clips = r.clips || {};
  const setupBtn = (what, label) => h("button", { class: "small", disabled: !!st.running, onclick: act(() => api("POST", "/api/reading/setup", { what }), "Started") }, label);
  const row = (label, control, note, extra) => h("div", { class: "set-row" },
    h("div", { class: "grow" }, h("div", {}, h("strong", {}, label)), note && h("div", { class: "muted small" }, note), extra || null), control);
  const path = h("input", { placeholder: "A file on this PC, e.g. D:\\Scans\\receipt.pdf", "data-keep": "rd-try", style: "flex:1" });
  const tried = readingTry && h("div", { style: "margin-top:10px" },
    h("div", { class: "small" }, h("b", {}, readingTry.reading.file), " (" + readingTry.reading.kind + "). " + readingTry.reading.how + " Took " + readingTry.reading.seconds + " s."),
    (readingTry.reading.problems || []).map((p) => h("div", { class: "small bad-text" }, "Not read: " + p)),
    h("pre", { class: "read-try" }, readingTry.text || "(no text)"));
  return h("div", { class: "card" },
    row("Read text in scans and photos", ocr,
      r.ocr_ready ? "Forge's OCR is set up." : "Forge's OCR fetches two small models (about 12 MB) the first time it is needed.",
      !r.ocr_ready && h("div", { style: "margin-top:4px" }, setupBtn("ocr", "Fetch them now"))),
    row("Vision model", vis, "Reads pages OCR is unsure of, and describes pictures to models that can't see. Only models on your own PCs are used, so your files never go to the cloud."),
    row("Speech to text", h("label", { class: "row small", style: "gap:8px" }, speechOn, "Transcribe audio and video"),
      speechReady ? "Whisper is set up: " + r.speech.program
        : r.speech.windows ? "Set up downloads whisper.cpp (the GPU build when there is an NVIDIA card) and the model below, once."
        : "Install whisper.cpp and put whisper-cli on the PATH, or give its path below.",
      h("div", { class: "row", style: "margin-top:6px; gap:8px; flex-wrap:wrap" }, wm,
        (!speechReady && (r.speech.windows || r.speech.program)) ? setupBtn("speech", "Set up speech to text") : null)),
    row("Clips", h("span", { class: clips.ffmpeg ? "ok-text small" : "muted small" }, clips.ffmpeg ? "Ready" : "Not set up"),
      clips.ffmpeg ? "Frames are taken from clips with ffmpeg: " + clips.ffmpeg
        : "A clip you attach (a screen recording or phone video) is shown to the model as still frames with what you said. That needs ffmpeg" + (clips.windows ? ": Set up downloads it once (about 200 MB)." : ": install it with your system's package manager."),
      !clips.ffmpeg && clips.windows && h("div", { style: "margin-top:4px" }, setupBtn("clips", "Set up frames from clips"))),
    h("details", { class: "small", style: "margin:8px 0" }, h("summary", {}, "whisper.cpp program"),
      h("div", { style: "margin-top:6px" }, prog)),
    row("Keep what was read", h("label", { class: "row small", style: "gap:8px" }, keep, "Keep"),
      "Saves OCR and transcripts in Forge's data folder, so the same file is not read twice."),
    progress,
    h("div", { class: "row", style: "margin-top:12px" },
      h("button", { class: "primary", onclick: act(() => {
        const [vb, vm] = vis.value ? vis.value.split("\u0001") : [null, null];
        return api("POST", "/api/reading", { ocr: ocr.value, vision_backend: vb, vision_model: vm, speech: speechOn.checked,
          whisper_model: wm.value, whisper_program: prog.value.trim() || null, keep: keep.checked });
      }, "Saved") }, "Save")),
    h("h3", { style: "margin-top:18px" }, "Try a file"),
    h("p", { class: "muted small" }, "Read a file the way a task would, to see what Forge makes of it. Save your changes first."),
    h("div", { class: "row" }, path, h("button", { onclick: act(async () => {
      readingTry = await api("POST", "/api/reading/try", { path: path.value });
    }) }, "Read it")),
    tried);
}

const SKILL_TEXT = { coding: "Coding", reasoning: "Planning and reasoning", writing: "Writing", research: "Research", vision: "Pictures", general: "Everything else" };

// What Forge picks for each kind of work, and the runners-up.
function bestFor(r, lu) {
  const pcs = Object.entries(r.choice || {});
  const turns = (lu && lu.turns) || {};
  const turnBox = (skill) => {
    const now = turns[skill] || 0;
    const opts = [0, 0.1, 0.2, 0.3, 0.5].map((v) => [String(v), v ? "+" + Math.round(v * 100) + "%" : "None"]);
    const pick = select(opts, String(now), { "aria-label": "Extra share of " + skill + " work for models set to Use more", style: "width:auto" });
    pick.addEventListener("change", act(() => api("POST", "/api/lineup/turn", { skill, share: Number(pick.value) }),
      () => Number(pick.value) ? "Up to " + Math.round(Number(pick.value) * 100) + "% more of this work goes to models set to Use more" : "No extra turns for this kind of work"));
    return pick;
  };
  if (!pcs.length) return null;
  return h("div", {},
    h("h2", {}, "Best model for each kind of work"),
    h("p", { class: "muted small" }, "When a task names no model, Forge works out what kind of work it is and picks the model most likely to do it well. Before a model has run here, that is a rough starting estimate from how well regarded its family is, scaled by its size. After a few runs its own results decide: finished, passed its check and review, and your 👍 and 👎. While it is not clear which is best, Forge now and then tries a well-regarded runner-up, but only when nothing else is running on that PC and never during your games. Pick a model yourself on Home or a task's page."),
    pcs.map(([pc, picks]) => h("div", { class: "card" },
      pcs.length > 1 && h("h3", { style: "margin-top:0" }, pc),
      h("div", { class: "table-wrap" }, h("table", {},
        h("tr", {}, h("th", {}, "Kind of work"), h("th", {}, "Forge picks"), h("th", {}, "Why"), h("th", {}, "Next best"),
          h("th", { title: "Extra share of your everyday tasks of this kind for the models you set to Use more or Use a lot under Installed models (never epic steps)" }, "Extra for Use more")),
        picks.map((p) => h("tr", {},
          h("td", {}, SKILL_TEXT[p.skill] || p.skill),
          h("td", {}, p.model ? h("strong", {}, p.model) : h("span", { class: "muted" }, "none")),
          h("td", { class: "small" }, p.why),
          h("td", { class: "small muted" }, p.ranking.filter((c) => c.model !== p.model).slice(0, 2)
            .map((c) => c.model + " " + Math.round(100 * c.value) + "%").join(", ")),
          h("td", {}, turnBox(p.skill)))))))));
}

const AVOID_BY = { you: "you added it", reputation: "Forge: known weak", results: "Forge: poor results here" };

// Models the router never picks: yours, and ones Forge avoids on its own.
function avoidCard(r) {
  const av = r.avoid || { models: [], allowed: [] };
  const name = h("input", { placeholder: "model, e.g. llama3.1:8b", title: "A name without a tag, like llama3.1, covers every size", "data-keep": "avoid-name", style: "width:300px" });
  const why = h("input", { placeholder: "why (optional)", "data-keep": "avoid-why" });
  return h("div", {},
    h("h2", {}, "Models to avoid"),
    h("p", { class: "muted small" }, "Forge never picks these, and never tries them. It adds older and weaker models, ones too small to follow instructions, and ones with poor results on your tasks; you can allow any of those again. A model you choose yourself for a task still runs."),
    h("div", { class: "card" },
      av.models.length ? h("div", { class: "table-wrap" }, h("table", {},
        h("tr", {}, h("th", {}, "Model"), h("th", {}, "Why"), h("th", {}, "Added by"), h("th", {}, "")),
        av.models.map((a) => h("tr", {},
          h("td", {}, h("strong", {}, a.model)), h("td", { class: "small" }, a.reason),
          h("td", { class: "small muted" }, AVOID_BY[a.by] || a.by),
          h("td", {}, h("button", { class: "small", onclick: act(() => api("POST", "/api/models/avoid", { model: a.model, avoid: false }), "Forge may pick " + a.model + " again") }, a.by === "you" ? "Remove" : "Allow"))))))
        : h("div", { class: "muted small" }, "Nothing is avoided."),
      av.allowed.length > 0 && h("div", { class: "muted small", style: "margin-top:8px" }, "Allowed by you: ", av.allowed.map((m) =>
        h("span", { style: "margin-right:10px" }, m, " ", h("a", { href: "#", onclick: (e) => { e.preventDefault(); act(() => api("POST", "/api/models/avoid", { model: m, avoid: true, reason: "" }), "Avoided again")(); } }, "avoid again")))),
      h("div", { class: "row", style: "margin-top:10px;flex-wrap:wrap" }, name, h("div", { class: "grow" }, why),
        h("button", { onclick: act(async () => {
          if (!name.value.trim()) throw new Error("Write the model's name first.");
          const r = await api("POST", "/api/models/avoid", { model: name.value.trim(), avoid: true, reason: why.value });
          name.value = ""; why.value = "";
          return r;
        }, (r) => "Forge won't pick " + r.model) }, "Avoid"))));
}

const FIT_TEXT = { fits: "fits", tight: "just fits", spills: "uses RAM too", "too-big": "too big", unknown: "size unknown" };
// How full a running task's context window is. Forge folds older steps into
// a summary at three quarters, so the bar warns a little before that.
function contextGauge(ctx) {
  if (!ctx || !ctx[1]) return null;
  const [used, window] = ctx;
  const pct = Math.min(100, Math.round((100 * used) / window));
  const tone = pct >= 75 ? "bad" : pct >= 60 ? "warn" : "ok";
  return h("div", { class: "ctx-gauge small muted", title: "Forge summarises older steps when the context is three quarters full, so a small model keeps room to think." },
    h("div", { class: "row spread" }, h("span", {}, "Context"), h("span", {}, compact(used) + " of " + compact(window) + " tokens (" + pct + "%)")),
    h("div", { class: "track ctx-" + tone }, h("div", { style: `width:${Math.max(pct, 2)}%` })));
}

const FIT_TIP = {
  fits: "Fits in this GPU's memory with room to work.",
  tight: "Fits, just: long prompts may push part of it into RAM, which is slower.",
  spills: "Bigger than this GPU, but the GPU and RAM together hold it: part runs from RAM, so it is slower. A mixture-of-experts model (like 35b-a3b) only uses a few billion parameters per word, so it slows down much less.",
  "too-big": "More than this GPU and RAM together: it can't run on this PC.",
  unknown: "Forge does not know this GPU's size or the model's.",
};

// How often Forge uses a model (lineup.rs Usage).
const USAGE_OPTS = [["less", "Use less"], ["normal", "Normal"], ["more", "Use more"], ["lots", "Use a lot"]];
const USAGE_HINT = {
  less: "Passed to the next best about half the time",
  normal: "Picked when it is the best fit",
  more: "Also gets about 1 in 7 everyday tasks it is good at",
  lots: "Also gets about 1 in 3 everyday tasks it is good at",
};
const USAGE_SAID = {
  less: "Forge picks the next best model about half the time it would have picked this one",
  normal: "Forge picks it when it is the best fit",
  more: "it now also gets about 1 in 7 of your everyday tasks it is good at",
  lots: "it now also gets about 1 in 3 of your everyday tasks it is good at",
};

// Each PC's installed models, loaded after the rest of the page because it
// asks every model server.
function installedSection() {
  const box = h("div", {}, h("h2", {}, "Installed models"), h("div", { class: "muted small" }, "Asking each PC what it has…"));
  Promise.all([api("GET", "/api/models/installed"), api("GET", "/api/lineup").catch(() => null)]).then(([r, lu]) => {
    refill(box, h("h2", {}, "Installed models"),
      h("p", { class: "muted small" }, "What each PC has, whether it fits that PC's GPU, and how it has done. ",
        r.settings.trials ? `New models are tried on a few of your past tasks between ${r.settings.trial_hours.replace("-", ":00 and ")}:00, when the PC is free. ` : "Overnight trials are off. ",
        "Nothing is removed unless you press Remove."),
      ...r.backends.map((b) => backendModels(b, r.pulls.filter((p) => p.backend === b.backend), lu)),
      bestFor(r, lu), avoidCard(r));
    if (r.pulls.some((p) => !p.done)) setTimeout(() => { if (view.name === "models") render(); }, 2000);
  }).catch((e) => { if (e instanceof NeedToken) throw e; refill(box, h("h2", {}, "Installed models"), h("div", { class: "card bad small" }, e.message)); });
  return box;
}

function backendModels(b, pulls, lu) {
  const usageOf = new Map(((lu && lu.models) || []).map((m) => [m.model, m.usage || "normal"]));
  const usageBox = (model) => {
    const now = usageOf.get(model) || "normal";
    const pick = select(USAGE_OPTS.map(([v, t]) => [v, t]), now,
      { "aria-label": "How often Forge uses " + model, class: "usage usage-" + now, style: "width:auto" });
    pick.addEventListener("change", act(async () => {
      const r = await api("POST", "/api/lineup/turn", { model, usage: pick.value });
      pick.className = "usage usage-" + pick.value;
      return r;
    }, () => model + ": " + USAGE_SAID[pick.value]));
    return h("div", {}, pick, h("div", { class: "muted small", style: "margin-top:2px" }, USAGE_HINT[now]));
  };
  const name = h("input", { placeholder: "model name, e.g. qwen3:30b", "data-keep": "pull-" + b.backend, style: "width:240px" });
  const ref = (m) => ({ backend: b.backend, model: m });
  return h("div", { class: "card" },
    h("div", { class: "row spread" },
      h("div", {}, h("h3", { style: "margin:0" }, b.backend + (b.note ? " · " + b.note : "")),
        h("div", { class: "muted small" }, b.vram_mb ? gb(b.vram_mb) + " GB of GPU memory" : "GPU size unknown; set vram_gb for this backend in forge.toml")),
      b.manages && b.reachable && h("div", { class: "row" }, name,
        h("button", { class: "primary", onclick: act(async () => {
          if (!name.value.trim()) throw new Error("Write a model's name first, as Ollama lists it.");
          const r = await api("POST", "/api/models/pull", ref(name.value.trim()));
          name.value = "";
          return r;
        }, (r) => "Downloading " + r.downloading) }, "Download"))),
    !b.reachable && h("div", { class: "banner", style: "margin-top:10px" }, "Not reachable: " + (b.problem || "no answer")),
    pulls.map((p) => h("div", { class: "pull" },
      h("div", { class: "row spread small" }, h("span", {}, h("strong", {}, p.model), " · " + (p.error || p.status)),
        h("span", { class: "muted" }, p.total ? gb(p.completed / 1048576) + " of " + gb(p.total / 1048576) + " GB" : "")),
      !p.done && h("div", { class: "track" }, h("div", { style: `width:${p.total ? (100 * p.completed) / p.total : 3}%` })))),
    b.reachable && (b.models.length ? h("div", { class: "table-wrap", style: "margin-top:10px" }, h("table", {},
      h("tr", {}, h("th", {}, "Model"), h("th", { class: "num" }, "Size"), h("th", {}, "Fits the GPU?"), h("th", { class: "num" }, "Runs"), h("th", {}, "Best at"), h("th", { class: "num" }, "Speed"),
        b.manages && h("th", { title: "How often Forge picks this model when a task names none" }, "How often to use it"), h("th", {}, "")),
      b.models.map((m) => h("tr", { class: m.remove ? "suggest" : "" },
        h("td", {}, h("strong", {}, m.name), m.loaded && h("span", { class: "pill running", style: "margin-left:6px" }, "loaded"),
          h("div", { class: "muted small" }, [m.parameter_size, m.quantization, m.context_length && compact(m.context_length) + " context"].filter(Boolean).join(" · ")),
          m.trial && h("div", { class: "small" }, m.trial.waiting ? `Trial running: ${m.trial.done + m.trial.failed} of ${m.trial.tasks} tasks` : `Tried on ${m.trial.tasks} past tasks: ${m.trial.done} done`),
          m.remove && h("div", { class: "small warn-text" }, "Could remove: " + m.remove)),
        h("td", { class: "num" }, m.size_mb ? gb(m.size_mb) + " GB" : "–"),
        h("td", {}, h("span", { class: "pill fit-" + m.fit, title: FIT_TIP[m.fit] }, FIT_TEXT[m.fit]),
          m.needs_mb && h("div", { class: "muted small", title: "The model plus room for the context window Forge gives it on this PC." }, "needs " + gb(m.needs_mb) + " GB at " + compact(m.fit_ctx) + " context"),
          m.fit === "spills" && m.moe && h("div", { class: "small ok-text" }, "MoE: runs well from RAM")),
        h("td", { class: "num", title: "Finished runs on this PC, and when it last ran" }, m.runs + (m.runs === 1 ? " run" : " runs"),
          h("div", { class: "muted small" }, m.last_used ? "last " + ago(m.last_used) : "never used")),
        h("td", { class: "small", title: "Kinds of work where it is Forge's first pick" }, m.leads.join(", ") || h("span", { class: "muted" }, "not first pick yet")),
        h("td", { class: "num", title: "How fast it writes on this PC, in tokens (about ¾ of a word) per second" }, m.tokens_per_second ? m.tokens_per_second.toFixed(1) + " tokens/s" : h("span", { class: "muted small" }, "not measured"),
          m.cpu && h("div", { class: "muted small", title: "Runs made while Ollama couldn't use the graphics card. They are kept out of this model's speed and scores, and shown here as a CPU benchmark." },
            "on the CPU: " + (m.cpu.tokens_per_second ? m.cpu.tokens_per_second.toFixed(1) + " tokens/s" : "no speed") + " (" + m.cpu.runs + (m.cpu.runs === 1 ? " run" : " runs") + ", " + m.cpu.done + " done)")),
        b.manages && h("td", {}, usageBox(m.name)),
        h("td", {}, b.manages && h("div", { class: "row", style: "justify-content:flex-end" },
          h("button", { class: "small", title: "Run a few of your past tasks with this model now", onclick: act(() => api("POST", "/api/models/trial", ref(m.name)), (r) => "Queued " + r.queued + " past tasks") }, "Try"),
          h("button", { class: "small danger", disabled: m.loaded ? "" : null, title: m.in_use ? "The default, a role's model, or pinned to a waiting task" : "Delete it from " + b.backend, onclick: act(async () => {
            const warn = m.in_use ? " It is the default, a role's model, or pinned to a waiting task." : "";
            if (!confirm(`Remove ${m.name} from ${b.backend}? It frees ${m.size_mb ? gb(m.size_mb) + " GB" : "its space"}; you can download it again later.` + warn)) throw new Error("Kept.");
            return api("POST", "/api/models/remove", ref(m.name));
          }, "Removed") }, "Remove")))))))
      : empty("No models installed here yet.")),
    b.reclaimable_mb > 0 && h("p", { class: "muted small", style: "margin-bottom:0" }, "Removing the suggested models frees " + gb(b.reclaimable_mb) + " GB."));
}
