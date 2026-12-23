// ---------- A suggested next ask ----------

// After an answer, a model on this PC may suggest what to ask next. It
// waits in grey in the empty reply box: Tab (or the right arrow, or Use it)
// puts it in the box to change or send, typing hides it, and nothing is
// ever sent by itself.

// What each answer has for a suggestion, by "task:run".
const nextAsks = new Map();
// Draws the suggestion under the box that is on the page now.
let nextAskShow = null;
const NEXT_ASK_AGAIN_MS = 60000;
const NEXT_ASK_TRIES = 5;

async function lookForNextAsk(taskId, key) {
  const had = nextAsks.get(key);
  const tries = had ? had.tries + 1 : 1;
  nextAsks.set(key, { text: "", tries, later: false });
  let r;
  // One that can't be had is not worth a message.
  try { r = await api("POST", `/api/tasks/${taskId}/next-ask`, {}); } catch (_) { return; }
  nextAsks.set(key, { text: r.text || "", model: r.model, tries, later: !!r.later });
  if (nextAskShow) nextAskShow();
  // Work was going on, or no model was loaded: try again while you are here.
  if (r.later && tries < NEXT_ASK_TRIES) setTimeout(() => {
    if (view.name === "task" && String(view.arg) === String(taskId) && !document.hidden) lookForNextAsk(taskId, key);
  }, NEXT_ASK_AGAIN_MS);
}

// The line under a finished task's reply box, and the grey words in it.
// `run` is the answer it would follow; none, and there is no suggestion.
function nextAskLine(t, run, box) {
  const el = h("div", { class: "next-ask muted small" });
  if (!run || t.status !== "done") return el;
  const key = t.id + ":" + run;
  const usual = box.placeholder;
  const has = () => { const s = nextAsks.get(key); return s && s.text ? s : null; };
  const take = () => {
    const s = has();
    if (!s || box.value) return false;
    box.value = s.text;
    box.dispatchEvent(new Event("input", { bubbles: true }));
    box.focus();
    putCaret(box, { start: s.text.length, end: s.text.length, dir: "none", top: 0, left: 0 });
    if (!s.taken) { s.taken = true; api("POST", `/api/tasks/${t.id}/next-ask`, { act: "taken" }).catch(() => {}); }
    return true;
  };
  const hide = () => {
    nextAsks.set(key, { text: "", tries: NEXT_ASK_TRIES });
    api("POST", `/api/tasks/${t.id}/next-ask`, { act: "hide" }).catch(() => {});
    show();
    box.focus();
  };
  const show = () => {
    const s = has();
    box.placeholder = s ? s.text : usual;
    // Tall enough for the grey words, where the browser can't fit it itself.
    if (s) box.rows = s.text.length > 110 ? 4 : 3;
    box.classList.toggle("suggested", !!s);
    refill(el, s ? h("div", { class: "row", style: "gap:8px;flex-wrap:wrap" },
      h("span", {}, "Suggested next ask, by " + (s.model || "a model") + " on this PC"),
      h("button", { type: "button", class: "link small", title: "Put it in the box, to change or send. Tab does the same.", onclick: take }, "Use it", h("span", { class: "key-hint" }, " (Tab)")),
      h("button", { type: "button", class: "link small", title: "Not for this answer", onclick: hide }, "Hide"),
      infoTip("next-ask", "Where this suggestion comes from",
        h("p", {}, "After an answer, a model on this PC that is loaded already reads the conversation, and what Forge could not check in it, and writes the one message it thinks is most worth sending next."),
        h("p", {}, "It is only a suggestion: ", h("b", {}, "Tab"), " puts it in the box for you to change or send, typing hides it, and nothing is sent by itself. Forge drops one that has a number nobody mentioned, or that you asked before."),
        h("p", {}, "Leave five in a row and it comes after every third answer only, until you use one. It never goes to a cloud model. Turn it off in ", h("a", { href: "#/settings" }, "Settings › Feedback loop"), "."))) : "");
  };
  box.addEventListener("keydown", (e) => {
    if (e.shiftKey || e.ctrlKey || e.metaKey || e.altKey) return;
    if ((e.key === "Tab" || e.key === "ArrowRight") && take()) e.preventDefault();
  });
  nextAskShow = show;
  show();
  if (!nextAsks.has(key)) lookForNextAsk(t.id, key);
  return el;
}
