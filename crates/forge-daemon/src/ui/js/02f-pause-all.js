// Pause everything: for a while or until you say, nothing of Forge's
// works, the apps it looks after wait and notifications stay in the bell.
// Shown on Home, at the top of Settings › GPU sharing and in the tray.

const PAUSE_ALL_FOR = [[30, "30 minutes"], [60, "1 hour"], [120, "2 hours"], [0, "Until I say"]];

function pauseAllUntil(p) {
  if (!p || !p.until) return "until you say";
  const t = new Date(p.until);
  return "until " + t.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
}

function pauseAllLeft(p) {
  if (!p || !p.until) return "";
  const m = Math.max(0, Math.round((new Date(p.until) - Date.now()) / 60000));
  return m < 1 ? "under a minute left" : m < 120 ? m + " min left" : Math.floor(m / 60) + " h " + (m % 60) + " min left";
}

function startPauseAll(minutes) {
  return act(() => api("POST", "/api/pause-all/start", { minutes: minutes || null }),
    minutes ? "Everything is paused for " + PAUSE_ALL_FOR.find((x) => x[0] === minutes)[1] : "Everything is paused until you say");
}

// The control: a row of choices, or what is paused and Carry on now.
function pauseAllCard(s, compact) {
  const p = s && s.pause_all;
  if (!p) {
    return h("div", { class: "pause-all row small" + (compact ? " compact" : "") },
      h("span", { class: "muted" }, "⏸ Pause everything for"),
      PAUSE_ALL_FOR.map(([m, label]) => h("button", { class: "small", title: "Running tasks pause, nothing new starts, the apps Forge looks after wait and the graphics card is freed. Notifications stay in the bell.", onclick: startPauseAll(m) }, label)));
  }
  return h("div", { class: "pause-all on row small" + (compact ? " compact" : "") },
    h("strong", {}, "⏸ Everything is paused " + pauseAllUntil(p)),
    p.until && h("span", { class: "muted" }, pauseAllLeft(p)),
    p.held_notices ? h("span", { class: "muted" }, plural(p.held_notices, "notification") + " waiting in the bell") : null,
    h("button", { class: "small primary", onclick: act(() => api("POST", "/api/pause-all/end"), "Everything carries on") }, "Carry on now"),
    p.until && h("button", { class: "small", title: "Push the end on by 30 minutes", onclick: act(() => api("POST", "/api/pause-all/start", { minutes: Math.max(1, Math.round((new Date(p.until) - Date.now()) / 60000)) + 30 }), "30 more minutes") }, "+30 min"),
    p.until && h("button", { class: "small", title: "Keep it paused until you press Carry on now", onclick: startPauseAll(0) }, "Until I say"));
}
