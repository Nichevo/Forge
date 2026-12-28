// ---------- Settings › Other AI tools ----------

// Your other AI tools and Forge: one press adds Forge to Claude Code,
// Claude Desktop, Gemini CLI, Codex or Cursor (their settings file is
// backed up first); house rules every one of them gets when a session
// starts; and what each tool last said it was doing.

function aiToolState(t) {
  if (t.problem) return h("span", { class: "pill failed", title: t.problem }, "Can't read its settings");
  if (t.connected) return h("span", { class: "pill done" }, t.reports_in ? "Connected · reports in" : "Connected");
  if (!t.found) return h("span", { class: "pill" }, "Not found on this PC");
  return h("span", { class: "pill queued" }, "Not connected");
}

function aiToolCard(t) {
  const hooks = t.hooks ? h("input", { type: "checkbox", checked: "checked", style: "width:auto", "aria-label": "Also tell Forge when it is working, waiting or done" }) : null;
  const done = (r) => (r.done || []).join(". ") + (r.restart ? ". " + r.restart : "");
  return h("div", { class: "card ai-tool" },
    h("div", { class: "row spread" }, h("h3", {}, t.name), aiToolState(t)),
    h("div", { class: "muted small", style: "overflow-wrap:anywhere" }, "Settings: " + t.path),
    t.problem ? h("div", { class: "small bad" }, t.problem) : "",
    hooks && !t.connected ? h("label", { class: "row small", style: "gap:6px;margin:6px 0 0" }, hooks, "Also tell Forge when it is working, waiting for you or done (shows on Home)") : "",
    h("div", { class: "row", style: "gap:8px;margin-top:8px" },
      !t.connected || (t.hooks && (!t.reports_in || t.hooks_old))
        ? h("button", { class: "primary", disabled: !t.found && !t.connected ? "disabled" : null,
            title: t.hooks_old ? "Backs up its settings file, then swaps Forge's hooks for ones that also say each step it takes, how many helpers it has at work, and when you close it" : t.found ? "Backs up its settings file, then adds Forge as an MCP server" : "Install " + t.name + " first",
            onclick: act(() => api("POST", "/api/connect", { id: t.id, hooks: hooks ? hooks.checked : t.hooks }), done) }, t.hooks_old ? "Update reporting in" : t.connected ? "Add reporting in" : "Connect")
        : "",
      t.connected ? h("button", { title: "Takes out only what Forge added; the rest of its settings stay", onclick: act(() => api("POST", "/api/connect/remove", { id: t.id }), done) }, "Disconnect") : ""));
}

function outsideRow(x, withDismiss) {
  const when = x.state === "done" ? "done " + ago(x.at) : x.state === "waiting" ? "waiting since " + ago(x.since)
    : x.quiet_minutes ? "no word for " + x.quiet_minutes + " min" : x.detailed ? "working since " + ago(x.since).replace(" ago", "") : "working, last word " + ago(x.at);
  const doing = x.state !== "done" && [x.doing, x.helpers ? plural(x.helpers, "helper") + " at work" : ""].filter(Boolean).join(" · ");
  const folder = (x.folder || "").split(/[\\/]/).filter(Boolean).pop();
  return h("div", { class: "row spread outside-row" },
    h("span", { style: "min-width:0" }, h("span", { class: "ib-tag " + (x.state === "waiting" ? "q" : x.state === "done" ? "ok" : "") }, x.state === "waiting" ? "Waiting" : x.state === "done" ? "Done" : "Working"),
      " ", h("b", {}, x.tool), folder ? h("span", { class: "muted" }, " in " + folder) : "",
      x.note ? h("div", { class: "muted small" }, x.note) : "",
      doing ? h("div", { class: "small outside-doing" }, doing) : "",
      x.quiet_minutes ? h("div", { class: "small warn-text" }, "It may have been closed without saying so. Clear takes it off.") : ""),
    h("span", { class: "row", style: "gap:8px;flex:none" }, h("span", { class: "muted small" }, when),
      withDismiss || x.quiet_minutes ? h("button", { class: "link small", title: "Take it off the list: you dealt with it", onclick: act(() => api("POST", "/api/outside/dismiss", { key: x.key }), "Taken off") }, "Clear") : ""));
}

async function aiToolsPage() {
  const [c, hr] = await Promise.all([api("GET", "/api/connect"), api("GET", "/api/house-rules")]);
  const sw = hr.switches || { on: true, about: true };
  const setSw = (k) => (e) => act(() => api("POST", "/api/house-rules", Object.assign({}, sw, { [k]: e.target.checked })), "Saved")();
  const board = (status && status.outside) || [];
  return h("div", {},
    h("h1", {}, "Other AI tools"),
    h("p", { class: "muted", style: "margin-top:-6px" }, "Connect your other AI tools to Forge once: they can then hand Forge jobs for your local models, run your saved tools, follow your house rules, and tell Forge when they need you."),
    h("div", { class: "task-grid" },
      h("div", {},
        h("div", { class: "label-caps" }, "Connect"),
        (c.tools || []).map(aiToolCard),
        h("div", { class: "muted small" }, "Each tool starts Forge as ", h("code", {}, c.command + " mcp"), ". Restart a tool after connecting it. Old settings files are kept in Forge's data folder under connect-backups.")),
      h("div", { class: "noticed-aside" },
        h("div", { class: "card" },
          h("div", { class: "row spread" }, h("div", { class: "label-caps" }, "House rules"),
            infoTip("house-rules", "What house rules are",
              h("p", {}, "Your rules (the ones every Forge task follows, under Settings › General or a project's settings) and the facts in Memory about how you like to work go to every connected tool when it starts a session, so Claude Code, Gemini and the rest work your way too."),
              h("p", {}, "Only facts marked shared go. Facts about you are private until you mark one shared, and private or this-PC-only facts never leave Forge."))),
          h("label", { class: "row small", style: "gap:6px;margin:6px 0 0" }, h("input", { type: "checkbox", style: "width:auto", checked: sw.on ? "checked" : null, onchange: setSw("on") }), "Give connected tools my house rules"),
          h("label", { class: "row small", style: "gap:6px;margin:4px 0 0" }, h("input", { type: "checkbox", style: "width:auto", checked: sw.about ? "checked" : null, disabled: sw.on ? null : "disabled", onchange: setSw("about") }), "With what I shared about how I like to work"),
          h("div", { class: "muted small", style: "margin-top:8px" }, "What a tool gets for a folder outside any project:"),
          h("pre", { class: "request", style: "margin-top:4px;max-height:320px" }, hr.text || (sw.on ? "Nothing yet: add rules, or mark facts about how you work as shared." : "Off: tools get Forge's own instructions only."))),
        h("div", { class: "card" },
          h("div", { class: "label-caps" }, "What they said lately"),
          board.length ? board.map((x) => outsideRow(x, true)) : h("div", { class: "muted small" }, "Nothing yet. A connected Claude Code reports in by itself; a script can with forge outside working --tool \"My script\".")))));
}
