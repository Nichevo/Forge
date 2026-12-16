// ---------- Sharpen my ask, Teach me the terms, Show it with a clip ----------
// Two helpers under the ask box. Sharpen has a local model swap vague words
// for the trade's own terms and lists each one it brought in, with what it
// means; Use this puts it in the box. Teach me the terms lists the words
// people in that field use, to keep for the project so its tasks use them.
// A clip (a screen recording or phone video) goes with the task: the model
// sees still frames from it with what you said and when.

// The result of the last Sharpen, shown under the box until used or closed.
let sharpenShown = null;
// The word list shown under the box: { subject, terms, saved }.
let termsShown = null;
// The clip waiting to go with the next task: { path, name, bytes, ffmpeg }.
let askClip = null;

function termRow(t) {
  return h("li", {}, h("b", {}, t.term), t.meaning ? ": " + t.meaning : "",
    t.replaces ? h("span", { class: "muted" }, " (for “" + t.replaces + "”)") : "");
}

// The Sharpen button and the panel it fills, for an ask box.
function sharpenTools(box, project, onChange) {
  const panel = h("div", { class: "sharpen-panel" });
  const btn = h("button", { type: "button", class: "small", title: "A local model rewrites your ask in the words people in that field use, and lists each one with what it means. You pick whether to use it." }, "✨ Sharpen");
  const draw = () => {
    const parts = [];
    if (sharpenShown) {
      const s = sharpenShown;
      parts.push(h("div", { class: "card sharpen-card" },
        h("div", { class: "row spread" }, h("span", { class: "row", style: "gap:6px" }, h("strong", {}, s.unchanged ? "Your ask is already clear" : "Sharper words"),
          infoTip("sharpen", "What Sharpen does",
            helpParagraph("A local model rewrote your ask with the words people in that field use, so the model doing the work can't misread it. It keeps your meaning and details and adds no new requirements. Each word it brought in is listed with what it means and which of your words it stands for."),
            helpParagraph("**Use this** puts it in the box (edit it before you start), **Keep mine** leaves yours. **Teach me the terms** lists the ten or so words that matter most for the subject; **Keep for this project** saves them as a project fact in Memory, so later Sharpens and every task in the project use them."))),
          h("span", { class: "muted small" }, "by " + s.model + (s.known ? " · used " + s.known + " words you kept" : ""))),
        s.unchanged ? h("p", { class: "muted small" }, "Nothing worth changing.")
          : [h("div", { class: "sharpened" }, s.ask),
            s.terms.length > 0 && h("details", { class: "small", open: true }, h("summary", {}, "Words it brought in (" + s.terms.length + ")"),
              h("ul", { class: "term-list" }, s.terms.map(termRow)))],
        h("div", { class: "row small", style: "gap:8px;margin-top:6px;flex-wrap:wrap" },
          !s.unchanged && h("button", { type: "button", class: "small primary", onclick: () => {
            box.value = s.ask; sharpenShown = null; draw(); onChange(); box.focus();
          } }, "Use this"),
          h("button", { type: "button", class: "small", onclick: () => { sharpenShown = null; draw(); } }, s.unchanged ? "Close" : "Keep mine"),
          s.subject && h("button", { type: "button", class: "link small", title: "The ten or so words professionals use for this, to keep for the project",
            onclick: act(() => teach(s.subject, box.value), "Here are the words") }, "Teach me the terms for " + s.subject))));
    }
    if (termsShown) {
      const t = termsShown;
      parts.push(h("div", { class: "card sharpen-card" },
        h("div", { class: "row spread" }, h("strong", {}, "Words for " + t.subject), t.model && h("span", { class: "muted small" }, "by " + t.model)),
        h("ul", { class: "term-list small" }, t.terms.map(termRow)),
        h("div", { class: "row small", style: "gap:8px;margin-top:6px" },
          t.saved ? h("span", { class: "ok-text" }, "Kept for " + (project() === "inbox" ? "every project" : project()) + ": its asks and tasks use these words")
            : h("button", { type: "button", class: "small primary", title: "Kept as a project fact in Memory: later Sharpens and every task in the project use them",
              onclick: act(async () => {
                const r = await api("POST", "/api/ask/terms", { subject: t.subject, terms: t.terms, project: project(), save: true });
                termsShown = Object.assign({}, t, { saved: r.saved });
                draw();
              }, "Kept") }, "Keep for this project"),
          h("button", { type: "button", class: "small", onclick: () => { termsShown = null; draw(); } }, "Close"))));
    }
    refill(panel, ...parts);
  };
  const teach = async (subject, ask) => {
    const r = await api("POST", "/api/ask/terms", { subject, ask, project: project() });
    termsShown = { subject: r.subject, terms: r.terms, model: r.model, saved: null };
    draw();
  };
  btn.onclick = act(async () => {
    const ask = box.value.trim();
    if (!ask) throw new Error("Type your ask first, then press Sharpen.");
    btn.disabled = true; btn.textContent = "Sharpening…";
    try {
      sharpenShown = await api("POST", "/api/ask/sharpen", { ask, project: project() });
      draw();
      return sharpenShown;
    } finally { btn.disabled = false; btn.textContent = "✨ Sharpen"; }
  }, (r) => (r && r.unchanged ? "Already clear" : "Sharper words below"));
  // "Teach me the terms" with no Sharpen first: ask what the subject is.
  const teachBtn = h("button", { type: "button", class: "link small", title: "Learn the words professionals use for a subject, so your asks can be exact" }, "Teach me the terms…");
  teachBtn.onclick = () => {
    const subject = h("input", { placeholder: "The subject, e.g. game lighting, survey statistics, kitchen design", style: "flex:1" });
    const go = h("button", { type: "button", class: "small primary", onclick: act(() => teach(subject.value.trim() || "", box.value), "Here are the words") }, "Teach me");
    subject.addEventListener("keydown", (e) => { if (e.key === "Enter") { e.preventDefault(); go.click(); } });
    refill(panel, h("div", { class: "card sharpen-card row", style: "gap:8px" }, subject, go,
      h("button", { type: "button", class: "small", onclick: () => draw() }, "Cancel")));
    subject.focus();
  };
  draw();
  return { btn, teachBtn, panel };
}

// Send a video to Forge and keep it for the next task.
async function uploadClip(file) {
  if (!file) return null;
  if (file.size > 500 * 1048576) throw new Error("That clip is over 500 MB. Trim it to the part that shows the problem.");
  const res = await fetch("/api/clips", { method: "POST", headers: { Authorization: "Bearer " + token, "Content-Type": file.type || "application/octet-stream" }, body: file });
  const r = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(r.error || "Could not keep the clip");
  return { path: r.path, name: file.name, bytes: r.bytes, ffmpeg: r.ffmpeg };
}

// The Add a clip button and the chip that shows the clip waiting.
function clipTools(onChange) {
  const input = h("input", { type: "file", accept: "video/*,.mp4,.mov,.mkv,.webm,.avi,.wmv", style: "display:none" });
  const btn = h("button", { type: "button", class: "small", title: "Show it instead of describing it: a screen recording (Win+Shift+R) or a phone video. The model sees still frames from it, with what you said and when." }, "🎬 Clip");
  btn.onclick = () => input.click();
  input.onchange = act(async () => {
    btn.disabled = true; btn.textContent = "Sending…";
    try {
      askClip = await uploadClip(input.files[0]);
      onChange();
      return askClip;
    } finally { btn.disabled = false; btn.textContent = "🎬 Clip"; input.value = ""; }
  }, "Clip added: it goes with the task");
  const chip = () => askClip && h("div", { class: "clip-chip small" },
    h("span", {}, "🎬 " + askClip.name + " · " + sizeText(askClip.bytes)),
    h("span", { class: "muted" }, askClip.ffmpeg ? " · goes with the task as still frames and what you said"
      : " · frames need ffmpeg: "), !askClip.ffmpeg && h("a", { href: "#/settings" }, "Settings › Reading files › Clips"),
    h("button", { type: "button", class: "link small", onclick: () => { askClip = null; onChange(); } }, "Remove"));
  return { btn, input, chip };
}

// Attach the waiting clip to a task, then start it if asked.
async function attachAskClip(taskId, queue) {
  if (!askClip) return;
  await api("POST", `/api/tasks/${taskId}/notes`, { kind: "attachment", body: askClip.path });
  askClip = null;
  if (queue) await api("POST", `/api/tasks/${taskId}/queue`);
}
