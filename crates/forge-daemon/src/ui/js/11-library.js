// ---------- Memory ----------

let memoryQuery = "";
// ---------- Docs library ----------

// Packs ready to search, for the ask box.
async function readyDocs() {
  try { return (await api("GET", "/api/docs")).packs.filter((p) => p.state === "ready"); }
  catch (e) { if (e instanceof NeedToken) throw e; return []; }
}

let docsTimer = null;
let docsSearch = { q: "", hits: null };
async function docsPage() {
  const d = await api("GET", "/api/docs");
  clearTimeout(docsTimer);
  if (d.packs.some((p) => p.state === "building")) docsTimer = setTimeout(() => view.name === "docs" && render(), 1500);
  const name = h("input", { "data-keep": "doc-name", placeholder: "Name, e.g. Our API notes" });
  const sources = h("textarea", { "data-keep": "doc-sources", rows: 3, placeholder: "Folders, files or links, one per line\ne.g. D:\\Docs\\python-notes or https://docs.example.com/guide/" });
  const site = h("input", { type: "checkbox", id: "doc-site" });
  const q = h("input", { "data-keep": "doc-q", placeholder: "Try a search, e.g. read a csv file", value: docsSearch.q });
  const runSearch = act(async () => {
    if (!q.value.trim()) throw new Error("Type what to look for.");
    const r = await api("GET", "/api/docs/search?q=" + encodeURIComponent(q.value));
    docsSearch = { q: q.value, hits: r.hits, how: r.how };
  });
  q.addEventListener("keydown", (e) => { if (e.key === "Enter") runSearch(e); });
  const notAdded = d.catalog.filter((c) => !c.added);
  return h("div", {},
    h("h1", {}, "Docs library"),
    h("p", { class: "muted", style: "margin-top:-8px;max-width:760px" },
      "Reference docs your models can look things up in while they work, such as the Python guide for Python tasks. ",
      "Each pack is indexed on this PC; a task searches it with search_docs and cites the section it used, instead of having the docs pasted in. ",
      "Packs made from your own files stay private: cloud models don't search them."),
    d.packs.length ? d.packs.map((p) => docPackCard(p, d)) : empty("No doc packs yet. Add a ready-made one below, or your own folder."),
    notAdded.length ? h("div", {}, h("h2", {}, "Ready-made"),
      h("div", { class: "grid" }, notAdded.map((c) => h("div", { class: "card" },
        h("h3", {}, c.name),
        h("p", { class: "muted small", style: "margin:4px 0 10px" }, c.description),
        h("div", { class: "row spread" },
          h("span", { class: "muted small" }, "Fetched once from " + new URL(c.url).host + (c.roles.length ? " · used by the " + c.roles.join(", ") + " role" : "")),
          h("button", { class: "primary small", onclick: act(() => api("POST", "/api/docs/catalog/" + c.slug), "Fetching " + c.name) }, "Add")))))) : null,
    docsSearchSettings(d.search),
    h("h2", {}, "Add your own"),
    h("div", { class: "card" },
      h("div", { class: "row" }, h("div", { class: "grow" }, field("Name", name))),
      h("div", { style: "margin-top:8px" }, field("From", sources)),
      h("div", { class: "row spread", style: "margin-top:8px" },
        h("label", { class: "row small", for: "doc-site", style: "gap:6px" }, site, "For links: also fetch the pages under each one (a whole docs site)"),
        h("button", { class: "primary", onclick: act(async () => {
          const list = sources.value.split("\n").map((x) => x.trim()).filter(Boolean);
          if (!name.value.trim() || !list.length) throw new Error("Give it a name and at least one folder, file or link.");
          const r = await api("POST", "/api/docs", { name: name.value, sources: list, whole_site: site.checked });
          name.value = ""; sources.value = "";
          return r;
        }, (r) => "Building " + r.name) }, "Add and build")),
      h("p", { class: "muted small", style: "margin-bottom:0" }, "Reads Markdown, text, reStructuredText, HTML and PDF files (each PDF page is kept, so a citation can open it at the right page). Build again after the files change.")),
    d.packs.some((p) => p.state === "ready") && h("div", {},
      h("h2", {}, "Try a search"),
      h("div", { class: "card" },
        h("div", { class: "row" }, h("div", { class: "grow" }, q), h("button", { onclick: runSearch }, "Search")),
        docsSearch.how && h("p", { class: "muted small" }, searchHowWords(docsSearch.how)),
        docsSearch.hits && (docsSearch.hits.length ? h("div", { class: "doc-hits" }, docsSearch.hits.map((x) => h("div", { class: "doc-hit" },
          h("div", { class: "row spread" }, h("strong", {}, x.place), h("span", {}, h("code", { class: "small" }, x.ref), " ",
            h("button", { class: "small", onclick: () => openCitation(x.ref) }, "Open"))),
          h("div", { class: "muted small path" }, x.where || x.location),
          h("div", { class: "small doc-text" }, x.text.length > 500 ? x.text.slice(0, 500) + "…" : x.text))))
          : h("p", { class: "muted" }, "Nothing matched. Try a module or function name.")))));
}

// How a search found its passages, in a line.
function searchHowWords(how) {
  const bits = [];
  bits.push(how.by_meaning && how.by_meaning.length ? "Found by words and by meaning" : "Found by words");
  if (how.reranked) bits.push("re-ranked" + (how.dropped ? ", " + how.dropped + " weak " + (how.dropped === 1 ? "passage" : "passages") + " left out" : ""));
  return bits.join(", ") + ".";
}

// Library › Docs: search by meaning (which embedding model) and re-ranking.
function docsSearchSettings(sr) {
  if (!sr) return null;
  const st = sr.settings || {};
  const meaning = h("input", { type: "checkbox", checked: st.meaning ? true : null, id: "docs-meaning" });
  const embed = h("input", { "data-keep": "docs-embed", value: st.embed_model || "", placeholder: "found by itself, e.g. nomic-embed-text", style: "width:18em" });
  const rerank = h("input", { "data-keep": "docs-rerank", value: st.rerank_model || "", placeholder: "none, e.g. qwen3:4b", style: "width:14em" });
  const status = !st.meaning ? "Searching by words only."
    : sr.embed_model ? "Searching by meaning with " + sr.embed_model + " on this PC, as well as by words."
      : "No embedding model is installed, so searches go by words only. Download one on Models (nomic-embed-text or embeddinggemma are small), then save here.";
  return h("div", {},
    h("h2", {}, "How searching works"),
    h("div", { class: "card form" },
      h("p", { class: "small", style: "margin-top:0" }, status, sr.rerank_model ? " " + sr.rerank_model + " re-ranks what is found." : ""),
      h("label", { class: "row small", for: "docs-meaning", style: "gap:6px" }, meaning, "Search by meaning as well as by words"),
      h("div", { class: "row", style: "gap:16px;flex-wrap:wrap;margin-top:8px" },
        field("Embedding model", embed), field("Re-rank model (optional)", rerank)),
      h("p", { class: "muted small" }, "Search by meaning finds a section that says the same thing in other words. Each pack's sections get a vector once, in the background; a pack marked \"by meaning\" is ready. A re-rank model reads the best passages for each search, scores them for the question and leaves weak ones out, so a task reads less that doesn't help. It costs one short model call a search."),
      h("button", { class: "primary small", onclick: act(() => api("POST", "/api/docs/search-settings", { meaning: meaning.checked, embed_model: embed.value.trim(), rerank_model: rerank.value.trim() }), "Saved; packs get their vectors in the background") }, "Save")));
}

function docPackCard(p, d) {
  const used = p.used_for;
  const state = p.state === "building" ? h("span", { class: "pill running" }, "building") : p.state === "ready" ? pill("ready") : p.state === "failed" ? pill("failed") : h("span", { class: "pill" }, "not built");
  const toggle = (label, on, change) => h("button", { class: "small chip-toggle" + (on ? " on" : ""), onclick: act(change) }, label);
  const save = (all, projects, roles) => api("POST", "/api/docs/" + p.slug + "/links", { all, projects, roles });
  const flip = (list, x) => list.includes(x) ? list.filter((y) => y !== x) : [...list, x];
  return h("div", { class: "card doc-pack" },
    h("div", { class: "row spread" },
      h("div", {}, h("h3", { style: "display:inline" }, p.name), " ", h("code", { class: "small muted" }, p.slug), p.private ? h("span", { class: "pill private", style: "margin-left:8px" }, "private") : null,
        p.by_meaning ? h("span", { class: "pill", style: "margin-left:8px", title: "Its sections have vectors: it is searched by meaning as well as by words" }, "by meaning") : null),
      state),
    p.description && h("div", { class: "muted small" }, p.description),
    h("div", { class: "small", style: "margin-top:6px" },
      p.state === "building" ? h("span", { class: "muted" }, (p.progress || "starting") + "…")
      : p.state === "failed" ? h("span", { class: "bad" }, p.error || "The build failed.")
      : p.sections ? h("span", { class: "muted" }, p.documents + " document" + (p.documents === 1 ? "" : "s") + " · " + p.sections + " sections · built " + ago(p.built_at) + (p.skipped.length ? " · " + p.skipped.length + " skipped" : "")) : null),
    h("div", { class: "muted small path" }, p.sources.map((x) => (x.kind === "site" ? "site: " : "") + x.location).join(" · ")),
    h("div", { class: "used-for" },
      h("span", { class: "muted small" }, "Used for"),
      toggle("Every task", used.all, () => save(!used.all, used.projects, used.roles)),
      d.projects.map((pr) => toggle("Project " + pr, used.projects.includes(pr), () => save(used.all, flip(used.projects, pr), used.roles))),
      d.roles.map((r) => toggle("@" + r, used.roles.includes(r), () => save(used.all, used.projects, flip(used.roles, r)))),
      !used.all && !used.projects.length && !used.roles.length && h("span", { class: "muted small" }, "Only tasks that pick it on the ask box.")),
    p.state !== "building" && h("div", { class: "row", style: "margin-top:10px" },
      h("button", { class: "small", onclick: act(() => api("POST", "/api/docs/" + p.slug + "/build"), "Building " + p.name) }, p.state === "ready" ? "Build again" : "Build"),
      h("button", { class: "small danger", onclick: act(async () => {
        if (!confirm("Remove " + p.name + " and its index? Your own files are not touched.")) throw new Error("Kept.");
        return api("DELETE", "/api/docs/" + p.slug);
      }, "Removed") }, "Remove")));
}

async function memory() {
  const d = await api("GET", "/api/memory" + (memoryQuery ? "?q=" + encodeURIComponent(memoryQuery) : ""));
  const pending = d.facts.filter((f) => f.status === "pending");
  const suggested = d.facts.filter((f) => f.status !== "pending" && (f.tags || []).includes("suggest-archive"));
  const active = d.facts.filter((f) => f.status !== "pending" && !(f.tags || []).includes("suggest-archive"));
  const search = h("input", { value: memoryQuery, placeholder: "Search memory", "data-keep": "mem-q" });
  search.addEventListener("keydown", (e) => { if (e.key === "Enter") { memoryQuery = search.value.trim(); render(); } });
  const body = h("textarea", { "data-keep": "mem-new", placeholder: "Something Forge should remember, e.g. Builds run on the 5090 PC" });
  const kind = select([["fact", "Fact"], ["preference", "Preference"], ["user", "About you"], ["project", "Project"], ["reference", "Reference"]], "fact");
  const priv = select(PRIVACY, "", { "aria-label": "Who may use it", style: "width:auto" });
  const projectNames = (d.projects || []).map((p) => p.name);
  const forProject = select([["", "Every task"], ...projectNames.map((n) => [n, "Only project " + n])], "", { "aria-label": "Which tasks get it", style: "width:auto" });
  // Which tasks are given a fact: every task, or one project's.
  const projectPicker = (f) => select([["", "Every task"], ...projectNames.map((n) => [n, "Only " + n])], f.project || "",
    { "aria-label": "Which tasks get it", style: "width:auto", title: "Which tasks are given this fact", onchange: act((e) => api("POST", `/api/memory/${f.id}/project`, { project: e.target.value }), "Saved") });
  const factCard = (f) => {
    // One Forge noticed in a task: the same card as on the task's page.
    if (f.status === "pending" && (f.tags || []).includes("noticed")) {
      const from = (String(f.source).match(/^task:(\d+)$/) || [])[1];
      return h("div", { class: "card attention" }, factSuggestion(f, from && [" · ", h("a", { href: "#/tasks/" + from }, "task #" + from)]));
    }
    const hist = h("div", { class: "fact-history" });
    const showHistory = async () => {
      if (hist.childNodes.length) { hist.replaceChildren(); return; }
      const r = await api("GET", `/api/memory/${f.id}/history`);
      refill(hist, r.versions.length
        ? h("div", {}, r.versions.map((v, i) => h("div", { class: "version-row" },
          h("div", { class: "grow" },
            h("div", { class: "muted small" }, ago(v.date) + " · " + v.message),
            v.body && h("div", { class: i === 0 || v.body === f.body ? "" : "old-text" }, v.body)),
          i > 0 && v.body && h("button", { onclick: act(() => api("POST", `/api/memory/${f.id}/restore`, { commit: v.commit }), "Brought back") }, "Bring back"))))
        : h("p", { class: "muted small" }, r.history ? "No saved versions yet." : "No history: install git and Forge keeps every change from then on."));
    };
    return h("div", { class: "card" + (f.status === "pending" ? " attention" : "") },
      f.replaces && f.replaces.length > 0 && h("div", { class: "merge" },
        h("div", { class: "muted small" }, "The gardener would merge these:"),
        f.replaces.map((o) => h("div", { class: "old-text" }, o.body)),
        h("div", { class: "muted small", style: "margin-top:6px" }, "into:")),
      h("div", {}, f.body),
      h("div", { class: "row spread", style: "margin-top:6px;flex-wrap:wrap" },
        h("span", { class: "muted small" },
          privacyPill(f.privacy), " ",
          f.project ? h("span", { class: "pill", title: "Only tasks in this project are given it" }, "only " + f.project) : null, f.project ? " " : null,
          [f.type, "from " + f.source, f.date, ...(f.tags || []).filter((t) => t !== "suggest-archive")].join(" · ")),
        h("div", { class: "row" },
          f.status === "pending" && h("button", { class: "primary", onclick: act(() => api("POST", `/api/memory/${f.id}/approve`), f.replaces ? "Merged; the old facts are archived" : "Approved") }, f.replaces ? "Approve merge" : "Approve"),
          f.status !== "pending" && (f.tags || []).includes("suggest-archive") && h("button", { onclick: act(() => api("POST", `/api/memory/${f.id}/keep`), "Kept") }, "Keep"),
          f.status !== "pending" && privacyPicker(f),
          f.status !== "pending" && projectNames.length > 0 && projectPicker(f),
          d.history && h("button", { onclick: showHistory }, "History"),
          h("button", { onclick: act(() => api("POST", `/api/memory/${f.id}/archive`), "Archived") }, f.status === "pending" ? "Reject" : (f.tags || []).includes("suggest-archive") ? "Archive" : "Forget"))),
      hist);
  };
  return h("div", {},
    h("h1", {}, "Memory"),
    h("p", { class: "muted small" }, "Kept on this PC in ", h("code", {}, d.folder), ". Facts marked ", privacyPill("private"),
      " (facts about you, and any you choose) are used only by models on your own PCs and your other PCs that sync: never by other tools, and never in an export. ",
      privacyPill("local"), " facts never leave this PC at all. Cloud models never get memory. A fact kept to one project (",
      h("span", { class: "pill" }, "only shop"), ") is given only to that project's tasks; a project can also keep to its own facts alone, in its settings."),
    h("div", { class: "row" }, h("div", { class: "grow" }, search),
      h("button", { onclick: () => { memoryQuery = search.value.trim(); render(); } }, "Search")),
    pending.length ? h("div", {}, h("h2", {}, "Waiting for your approval"), pending.map(factCard)) : "",
    suggested.length ? h("div", {}, h("h2", {}, "The gardener suggests archiving"), h("p", { class: "muted small" }, "A newer fact seems to replace these."), suggested.map(factCard)) : "",
    d.conflicts.length ? h("div", {}, h("h2", {}, "These facts disagree"),
      h("p", { class: "muted small" }, "The gardener found facts that can't both be true. Say which is right and the other is archived."),
      d.conflicts.map(conflictCard)) : "",
    d.stale.length ? h("div", {}, h("h2", {}, "May be out of date"),
      h("p", { class: "muted small" }, `Facts not confirmed in ${d.stale_days} days, or that name a file, folder or model that is gone. Nothing is archived unless you say so.`),
      d.stale.map(staleCard)) : "",
    d.suggested_rules.length ? h("div", {}, h("h2", {}, "Suggested rules"),
      h("p", { class: "muted small" }, "You made much the same correction, or review comment on a diff, on more than one task. As a rule, every task is told it from the start."),
      d.suggested_rules.map(ruleSuggestionCard)) : "",
    h("h2", {}, memoryQuery ? "Found" : "Remembered"),
    active.length ? active.map(factCard) : empty(memoryQuery ? "Nothing matches." : "Nothing yet."),
    h("h2", {}, "Add"),
    h("div", { class: "card" }, body,
      h("div", { class: "row", style: "margin-top:8px;flex-wrap:wrap" }, h("div", {}, kind),
        h("div", {}, priv),
        projectNames.length > 0 && h("div", {}, forProject),
        h("button", { class: "primary", onclick: act(async () => {
          const r = await api("POST", "/api/memory", { body: body.value, kind: kind.value, privacy: priv.value || undefined, project: forProject.value || "" });
          body.value = "";
          return r;
        }, "Remembered") }, "Remember"))),
    h("h2", {}, "Export for Claude or another assistant"),
    exportCard(),
    h("h2", {}, "Other tools and PCs"),
    h("p", { class: "muted small" }, "Give a tool on another PC, or your other PC running Forge, its own key. Tools see shared facts only. Your other PCs sync shared and private facts, never facts kept to this PC. Remove a key and it stops working."),
    await memoryKeysCard(),
    h("h2", {}, "Who read your memory"),
    await memoryReadsCard(),
    h("h2", {}, "Recent changes"),
    d.history
      ? (d.changes.length ? h("div", { class: "card epic-log" }, d.changes.map((c) => h("div", { class: "row small" }, h("span", { class: "muted", style: "min-width:90px" }, ago(c.date)), h("span", { class: "grow" }, c.message)))) : empty("No changes yet."))
      : h("p", { class: "muted small" }, "Install git (git-scm.com) and Forge keeps every change to memory, so any fact can be brought back as it was."));
}

// Two or more facts that disagree: keep one, or say they are all right.
function conflictCard(c) {
  const settle = (keep) => act(() => api("POST", "/api/memory/settle", { conflict: c.id, keep }), keep ? "Kept; the other is archived" : "Kept both");
  return h("div", { class: "card attention" },
    h("strong", {}, c.question),
    c.facts.map((f) => h("div", { class: "row spread clash" },
      h("div", { class: "grow" }, f.body, h("div", { class: "muted small" }, [f.type, "from " + f.source, f.date].join(" · "))),
      h("button", { class: "small", onclick: settle(f.id) }, "This one is right"))),
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "small", onclick: settle(null) }, "Both are right")));
}

// A fact that may be out of date, with why.
function staleCard(s) {
  const f = s.fact;
  return h("div", { class: "card" },
    h("div", {}, f.body),
    h("div", { class: "muted small", style: "margin-top:4px" }, "⚠ " + s.why.join("; ") + " · " + [f.type, "from " + f.source, "written " + f.date, f.confirmed && "confirmed " + f.confirmed].filter(Boolean).join(" · ")),
    h("div", { class: "row", style: "margin-top:8px" },
      h("button", { class: "small primary", title: "It is still true; don't ask again for " + 90 + " days", onclick: act(() => api("POST", `/api/memory/${f.id}/confirm`), "Confirmed") }, "Still true"),
      h("button", { class: "small", onclick: act(() => api("POST", `/api/memory/${f.id}/archive`), "Archived") }, "Archive")));
}

// A rule suggested from repeated corrections.
function ruleSuggestionCard(r) {
  const box = h("input", { value: r.text });
  const where = select([...(r.project ? [[r.project, "Tasks in " + r.project]] : []), ["", "Tasks in every project"]], r.project || "");
  return h("div", { class: "card" },
    h("div", { class: "muted small" }, "You said on " + r.tasks.map((t) => "task " + t).join(", ") + ":"),
    r.said.slice(0, 3).map((x) => h("div", { class: "said small" }, "“" + x + "”")),
    h("div", { style: "margin-top:8px" }, box),
    h("div", { class: "row", style: "margin-top:8px;flex-wrap:wrap" }, where,
      h("button", { class: "small primary", onclick: act(() => api("POST", "/api/rules", { text: box.value, project: where.value || null }), "Saved as a rule") }, "Save as rule"),
      h("button", { class: "small", onclick: act(() => api("POST", "/api/rules/suggestions/dismiss", { text: r.text }), "Won't suggest it again") }, "Not a rule")));
}

// See the export before saving it. No re-render here, so the preview stays.
const PRIVACY = [["", "Usual privacy"], ["shared", "Shared"], ["private", "Private"], ["local", "This PC only"]];

function privacyPill(p) {
  if (p === "private") return h("span", { class: "pill private", title: "Only models on your own PCs and your other PCs that sync; never other tools or exports" }, "private");
  if (p === "local") return h("span", { class: "pill private", title: "Only models on this PC: never synced, served or exported" }, "this PC only");
  return null;
}

function privacyPicker(f) {
  const sel = select(PRIVACY.slice(1), f.privacy, { "aria-label": "Who may use this fact", class: "small", style: "width:auto" });
  sel.addEventListener("change", act(() => api("POST", `/api/memory/${f.id}/privacy`, { privacy: sel.value }), "Saved"));
  return sel;
}

// A key made a moment ago, shown once.
let newMemoryKey = null;

async function memoryKeysCard() {
  let d;
  try { d = await api("GET", "/api/memory/keys"); } catch (e) { if (e instanceof NeedToken) throw e; return empty(e.message); }
  const name = h("input", { placeholder: "laptop-claude", "data-keep": "memkey-name" });
  const access = select([["read", "A tool: read shared facts"], ["read-write", "A tool: read, and add facts you approve"], ["pc", "My other PC running Forge: sync"]], "read", { "aria-label": "Access" });
  const where = location.origin.startsWith("http://127.") || location.origin.startsWith("http://localhost") ? "https://<this PC>.<your tailnet>.ts.net" : location.origin;
  const k = newMemoryKey;
  const s = d.last_sync;
  return h("div", { class: "card" },
    d.keys.length ? d.keys.map((x) => h("div", { class: "row spread tool-row" },
      h("div", {}, h("strong", {}, x.name), " ", h("span", { class: "pill" }, { read: "reads", "read-write": "reads and adds", pc: "syncs", metrics: "metrics only" }[x.access] || x.access),
        h("div", { class: "muted small" }, "Made " + ago(x.created_at) + " · " + (x.last_used_at ? "last used " + ago(x.last_used_at) : "not used yet"))),
      h("button", { class: "danger small", onclick: act(() => api("DELETE", "/api/memory/keys/" + encodeURIComponent(x.name)), "Removed; that key no longer works") }, "Remove")))
      : h("p", { class: "muted small" }, "No keys yet."),
    h("div", { class: "row", style: "margin-top:10px;flex-wrap:wrap" },
      h("div", { class: "grow" }, field("Who it is for", name)), h("div", { class: "grow" }, field("Access", access)),
      h("button", { style: "align-self:flex-end", onclick: act(async () => {
        newMemoryKey = await api("POST", "/api/memory/keys", { name: name.value, access: access.value });
        name.value = "";
      }, "Key made") }, "Make a key")),
    k && h("div", { style: "margin-top:10px" },
      h("div", { class: "small muted" }, `Key for ${k.name}, shown once. Copy it now:`),
      h("div", { class: "secret" }, k.key),
      k.access === "pc"
        ? h("div", { class: "small", style: "margin-top:6px" }, "On that PC, run ", h("code", {}, "forge secrets set memory-sync"), " and paste the key, then add to its forge.toml:",
          h("pre", {}, `[memory]\nsync_from = "${where}"\nsync_key = "secret:memory-sync"`))
        : h("div", { class: "small", style: "margin-top:6px" }, "Add this MCP server to the tool, with the key as a bearer token. For Claude Code:",
          h("pre", {}, `claude mcp add --transport http forge-memory ${where}/mcp/memory \\\n  --header "Authorization: Bearer <the key>"`))),
    h("h3", { style: "margin-top:14px" }, "Sync"),
    d.sync_from
      ? h("div", { class: "row spread" },
        h("div", { class: "small" }, "Syncs with ", h("code", {}, d.sync_from), ` every ${d.sync_minutes} minutes. `,
          s ? (s.ok ? h("span", { class: "muted" }, `Last sync ${ago(s.at)}: ${s.received} received, ${s.sent} sent.`) : h("span", { class: "bad" }, `Last sync ${ago(s.at)} failed: ${s.error}`)) : h("span", { class: "muted" }, "Not synced yet.")),
        h("button", { onclick: act(() => api("POST", "/api/memory/sync"), (r) => `Synced: ${r.received} received, ${r.sent} sent`) }, "Sync now"))
      : h("p", { class: "muted small" }, "Off. To keep this PC's memory in step with another PC, make a key there with sync access and set sync_from and sync_key under [memory] here."));
}

async function memoryReadsCard() {
  let reads;
  try { reads = await api("GET", "/api/memory/reads?limit=30"); } catch (e) { if (e instanceof NeedToken) throw e; return empty(e.message); }
  if (!reads.length) return empty("No other tool or PC has read memory yet.");
  const what = (r) => ({
    search: `searched “${r.detail}” and got ${r.facts.length} fact${r.facts.length === 1 ? "" : "s"}`,
    read: `read ${r.detail}`,
    write: `added ${r.detail}`,
    sync: r.detail,
  }[r.action] || r.action + " " + r.detail);
  return h("div", { class: "card epic-log" }, reads.map((r) => h("div", { class: "row small" },
    h("span", { class: "muted", style: "min-width:90px" }, ago(r.at)),
    h("strong", { style: "min-width:120px" }, r.reader),
    h("span", { class: "grow" }, what(r), r.facts.length > 0 && r.action !== "sync" && h("span", { class: "muted" }, " · " + r.facts.join(", "))))));
}

function exportCard() {
  const out = h("div", {});
  const quiet = (fn) => async () => { try { await fn(); } catch (e) { handleError(e); } };
  return h("div", { class: "card" },
    h("p", { class: "small muted", style: "margin-top:0" }, "One Markdown file of what Forge remembers, to paste into a Claude project or attach to a chat. Private facts are left out."),
    h("button", { onclick: quiet(async () => {
      const r = await api("GET", "/api/memory/export");
      refill(out, 
        h("div", { class: "muted small", style: "margin:8px 0" }, r.facts + " fact" + (r.facts === 1 ? "" : "s") + (r.private_left_out ? ", " + r.private_left_out + " private left out" : "") + ". This is the whole file:"),
        h("pre", { class: "export-preview" }, r.text),
        h("div", { class: "row", style: "margin-top:8px" },
          h("button", { class: "primary small", onclick: quiet(() => {
            const url = URL.createObjectURL(new Blob([r.text], { type: "text/markdown" }));
            const a = h("a", { href: url, download: "forge-memory.md" });
            document.body.append(a); a.click(); a.remove();
            setTimeout(() => URL.revokeObjectURL(url), 2000);
            toast("Saved forge-memory.md");
          }) }, "Save as file"),
          h("button", { class: "small", onclick: quiet(async () => { await navigator.clipboard.writeText(r.text); toast("Copied"); }) }, "Copy"),
          h("button", { class: "small", onclick: () => out.replaceChildren() }, "Close")));
    }) }, "Preview the export"),
    out);
}

async function backupSettings() {
  const b = await api("GET", "/api/backups");
  const mb = (n) => (n / 1e6).toFixed(1) + " MB";
  return h("div", { class: "card" },
    h("div", { class: "row spread" },
      h("div", {}, "Every night (", h("code", {}, b.cron || "off"), ") Forge copies its database, settings and memory to ", h("code", {}, b.dir), " and keeps the newest " + b.keep + "."),
      h("button", { class: "primary", onclick: act(() => api("POST", "/api/backups", {}), (r) => "Backed up (" + mb(r.bytes) + ")") }, "Back up now")),
    h("p", { class: "muted small" }, "To keep copies off this PC, set ", h("code", {}, "dir"), " under ", h("code", {}, "[backup]"), " in forge.toml to another drive or a OneDrive folder."),
    b.backups.length ? h("div", { class: "table-wrap" }, h("table", { class: "small" },
      h("tr", {}, h("th", {}, "Made"), h("th", { class: "num" }, "Size")),
      b.backups.slice(0, 7).map((x) => h("tr", {}, h("td", {}, x.made), h("td", { class: "num" }, mb(x.bytes))))))
      : h("p", { class: "muted small" }, "No backups yet."));
}
