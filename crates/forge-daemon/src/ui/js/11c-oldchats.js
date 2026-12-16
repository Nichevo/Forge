// ---------- Old chats (Library › Old chats) ----------
// Chats from Open WebUI, ChatGPT and Claude brought into Forge: each is
// sorted into a project, tasks there can read it, and a local model can
// suggest facts from it for Memory.

const CHAT_SOURCES = { openwebui: "Open WebUI", chatgpt: "ChatGPT", claude: "Claude" };
function chatSourceName(s) { return CHAT_SOURCES[s] || s; }

// The chats grouped by project, Not sorted yet first, then by name.
function chatsByProject(chats) {
  const groups = new Map();
  for (const c of chats) {
    if (!groups.has(c.project)) groups.set(c.project, []);
    groups.get(c.project).push(c);
  }
  return [...groups.entries()].sort(([a], [b]) => (a === "inbox" ? -1 : b === "inbox" ? 1 : a.localeCompare(b)));
}

// What a bring-in did, in words.
function importSummary(r) {
  if (!r.found) return "No chats found in that.";
  const parts = [r.added + " brought in"];
  if (r.added) parts.push(r.sorted + " sorted into projects");
  if (r.already) parts.push(r.already + " already here");
  return r.found + " chats found: " + parts.join(", ") + ".";
}

// "3 asks · 14 Mar 2025": how much you asked, and when.
function chatMeta(c) {
  const asks = c.messages === 1 ? "1 ask" : c.messages + " asks";
  const when = c.created_at ? new Date(c.created_at).toLocaleDateString(undefined, { day: "numeric", month: "short", year: "numeric" }) : "";
  return [chatSourceName(c.source), asks, when].filter(Boolean).join(" · ");
}

function projectLabel(name) { return name === "inbox" ? "Not sorted yet" : name; }

// Send the picked file as it is; it can be hundreds of MB.
async function uploadChats(file) {
  const res = await fetch("/api/oldchats/upload", {
    method: "POST",
    headers: { Authorization: "Bearer " + token, "Content-Type": "application/octet-stream" },
    body: file,
  });
  if (res.status === 401) throw new NeedToken("This window needs its token again.");
  const data = await res.json().catch(() => ({}));
  if (!res.ok) throw new Error(data.error || res.status + " " + res.statusText);
  return data;
}

function chatMoveSelect(c, projects) {
  const names = ["inbox", ...projects.map((p) => p.name).filter((n) => n !== "inbox")];
  return select(names.map((n) => [n, projectLabel(n)]), c.project, {
    class: "small", "aria-label": "Project for " + c.title,
    onchange: async (e) => {
      try {
        await api("POST", "/api/oldchats/" + c.id + "/project", { project: e.target.value });
        toast("Moved to " + projectLabel(e.target.value));
        render();
      } catch (err) { handleError(err); }
    },
  });
}

function suggestFactsButton(c) {
  return h("button", { class: "small", title: "A local model reads the chat and suggests up to 5 facts. They wait in Memory for your OK.",
    onclick: act(() => api("POST", "/api/oldchats/" + c.id + "/facts"),
      (r) => r.waiting ? r.waiting + " facts wait in Memory for your OK" : "No facts worth keeping found") },
  c.facts_at ? "Suggest facts again" : "Suggest facts");
}

function chatRow(c, projects) {
  return h("div", { class: "oldchat-row row spread" },
    h("div", { class: "grow" },
      h("a", { href: "#/oldchats/" + c.id }, c.title || "(no title)"),
      h("div", { class: "muted small" }, chatMeta(c) + (c.facts_at ? " · facts suggested" : ""))),
    chatMoveSelect(c, projects),
    suggestFactsButton(c),
    h("button", { class: "small", title: "Take it out of Forge (your original chat is not touched)",
      onclick: act(() => api("DELETE", "/api/oldchats/" + c.id), "Taken out") }, "Remove"));
}

async function oldChatView(id) {
  const [c, p] = await Promise.all([api("GET", "/api/oldchats/" + encodeURIComponent(id)), loadProjects()]);
  return h("div", {},
    h("p", { class: "small" }, h("a", { href: "#/oldchats" }, "‹ Old chats")),
    h("h1", {}, c.title || "(no title)"),
    h("div", { class: "oldchat-row row", style: "margin-bottom:12px;border-top:0" },
      h("span", { class: "muted small grow" }, chatMeta(c)),
      chatMoveSelect(c, p.projects), suggestFactsButton(c)),
    h("div", { class: "card" }, markdown(c.body)));
}

async function oldChatsPage(arg) {
  if (arg) return oldChatView(arg);
  const [list, found, p] = await Promise.all([
    api("GET", "/api/oldchats"),
    api("GET", "/api/oldchats/find").catch(() => ({ openwebui: [] })),
    loadProjects(),
  ]);
  const file = h("input", { type: "file", accept: ".zip,.json,.db,.sqlite", style: "display:none", onchange: async () => {
    const f = file.files[0];
    if (!f) return;
    toast("Reading " + f.name + "…");
    try { toast(importSummary(await uploadChats(f))); await loadProjects(true); render(); }
    catch (e) { handleError(e); }
    file.value = "";
  } });
  const groups = chatsByProject(list.chats);
  return h("div", {},
    h("h1", {}, "Old chats"),
    h("p", { class: "muted", style: "margin-top:-8px;max-width:760px" },
      "Bring in what you asked other chat apps, so Forge knows it too. Each chat is put in the project it is about (or Not sorted yet when Forge isn't sure), ",
      "tasks in that project can read it, and a local model can suggest facts from it for Memory. Everything stays on this PC."),
    h("h2", {}, "Bring in"),
    h("div", { class: "grid" },
      h("div", { class: "card" },
        h("h3", {}, "Open WebUI on this PC"),
        found.openwebui.length
          ? found.openwebui.map((c) => h("div", { class: "row spread", style: "margin-top:6px" },
              h("span", { class: "small" }, c.name + " · " + c.state),
              h("button", { class: "primary small", title: "Copies its chat database out of the container, reads it, then deletes the copy",
                onclick: act(async () => { const r = await api("POST", "/api/oldchats/openwebui", { name: c.name }); await loadProjects(true); return r; }, importSummary) }, "Bring in its chats")))
          : h("p", { class: "muted small" }, "No Open WebUI container found. You can still pick its webui.db or a chat export below.")),
      h("div", { class: "card" },
        h("h3", {}, "A file"),
        h("p", { class: "muted small", style: "margin:4px 0 10px" },
          "ChatGPT: Settings › Data controls › Export, then pick the zip. Claude: Settings › Privacy › Export data, then pick the zip. Open WebUI: an exported chat .json or its webui.db."),
        file,
        h("button", { class: "primary small", onclick: () => file.click() }, "Pick a file…"))),
    h("h2", {}, "Brought in (" + list.chats.length + ")"),
    groups.length
      ? groups.map(([name, chats]) => h("details", { class: "card oldchat-group", open: name === "inbox" || groups.length < 4, "data-keep": "oldchats-" + name },
          h("summary", {}, h("strong", {}, projectLabel(name)), h("span", { class: "muted small" }, " · " + chats.length)),
          chats.map((c) => chatRow(c, p.projects))))
      : empty("No old chats yet."));
}
