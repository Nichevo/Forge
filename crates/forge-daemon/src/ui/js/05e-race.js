// ---------- race a task ----------

// Race it: the same ask on one to three more workers (another model or a
// coding agent such as Claude Code), each in its own folder and branch.
// The Race card shows what each changed; compare any two, keep the best,
// and the others are thrown away.
function raceIt(t) {
  const btn = h("button", { class: "link small", title: "Give this same ask to other models or coding agents, each in its own branch, and keep the best result" }, "Race it\u2026");
  btn.onclick = async () => {
    const [models, c] = await Promise.all([modelOptions(), api("GET", `/api/tasks/${t.id}/carry-on`)]);
    const options = [...c.agents.map((a) => ["agent:" + a.name, a.label]), ...models.slice(1)];
    const picks = [0, 1, 2].map((i) => select([["", i === 0 ? "Pick who races" : "(none)"], ...options], "", { "aria-label": "Racer " + (i + 1), style: "width:auto;max-width:260px" }));
    const go = h("button", { class: "small primary", onclick: act(async () => {
      const racers = picks.map((p) => p.value).filter(Boolean).map((v) => v.startsWith("agent:") ? { agent: v.slice(6) } : { model: v });
      if (!racers.length) throw new Error("Pick at least one racer.");
      return api("POST", `/api/tasks/${t.id}/race`, { racers });
    }, (r) => "Racing " + r.racers.map((x) => x.who + " (#" + x.task + ")").join(", ")) }, "Start the race");
    btn.replaceWith(h("div", { class: "branch-edit" },
      h("div", { class: "row small", style: "gap:8px;flex-wrap:wrap" }, h("span", {}, "Race this ask against"), ...picks, go, h("button", { class: "small", onclick: () => render() }, "Cancel")),
      h("p", { class: "muted small" }, "Each racer gets your first ask in a folder and branch of its own, so their changes never touch. Racers on this PC take turns on its GPU (a coding agent is steered by a model too); one set to the 2080 PC or the cloud runs at the same time. Then compare what each did and keep one.")));
  };
  return btn;
}

const raceCache = {};
async function raceCard(t) {
  const hit = raceCache[t.id];
  let r = hit && Date.now() - hit.at < 5000 ? hit.data : null;
  if (!r) {
    r = await api("GET", `/api/tasks/${t.id}/race`).catch(() => ({ racers: [] }));
    raceCache[t.id] = { at: Date.now(), data: r };
  }
  if (!r.racers || !r.racers.length) return null;
  const root = r.root;
  const finished = (x) => !["queued", "running", "checking", "waiting"].includes(x.status);
  const keep = (win) => act(async () => {
    const others = r.racers.filter((x) => x.id !== win.id && x.branch);
    if (!confirm("Keep #" + win.id + " (" + (win.model || "?") + ")? Its changes are merged into your project, and the " + others.length + " other attempt" + (others.length === 1 ? "" : "s") + " thrown away. This can't be undone.")) throw new Error("Nothing kept.");
    const m = await api("POST", `/api/tasks/${win.id}/changes/merge`, { squash: true });
    for (const o of others) await api("POST", `/api/tasks/${o.id}/changes/discard`).catch(() => {});
    delete raceCache[t.id];
    return m;
  }, "Kept, and the others thrown away");
  const rows = r.racers.map((x) => h("tr", { class: x.id === t.id ? "on" : null },
    h("td", {}, h("a", { href: "#/tasks/" + x.id }, "#" + x.id), x.first ? h("span", { class: "muted" }, " first") : ""),
    h("td", {}, x.model || "\u2014"),
    h("td", {}, pill(x.status)),
    h("td", {}, x.files === undefined ? "\u2014" : x.files === 0 ? h("span", { class: "muted" }, "no changes") : [x.files + " file" + (x.files === 1 ? "" : "s") + " ", h("span", { class: "add-n" }, "+" + x.added), " ", h("span", { class: "del-n" }, "\u2212" + x.removed)]),
    h("td", {}, h("div", { class: "row", style: "gap:6px" },
      !x.first && h("a", { class: "button small", href: "#/compare/" + root + "-" + x.id, title: "Every file side by side with the first task's" }, "Compare"),
      finished(x) && x.files > 0 && h("button", { class: "small primary", onclick: keep(x) }, "Keep this one")))));
  return h("div", {},
    h("h2", {}, "Race"),
    h("div", { class: "card" },
      h("div", { class: "table-wrap" }, h("table", { class: "small" },
        h("tr", {}, h("th", {}, "Task"), h("th", {}, "Model"), h("th", {}, "Status"), h("th", {}, "Changed"), h("th", {})), rows)),
      h("p", { class: "muted small", style: "margin:8px 0 0" }, "Each racer worked on its own branch. Compare shows every file against the first task's; Keep this one merges it and throws the other attempts away.")));
}
