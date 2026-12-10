// ---------- Reports ----------

// Schedules set to Report show each run as a dated issue that reads like
// news: a one-line "In short", what is new with its links, what hasn't
// changed, and what the model assumed. How it was made (model, tokens,
// the task) is folded at the bottom. One switch per schedule decides
// Report or Task; see forge_core::reports.

const reportsCache = { at: 0, unread: -1, data: null };
// The list of reports, read at most once a minute or when a new issue
// arrives.
async function reportsList(fresh) {
  const unread = (status.reports && status.reports.unread) || 0;
  if (fresh || !reportsCache.data || unread !== reportsCache.unread || Date.now() - reportsCache.at > 60000) {
    reportsCache.data = await api("GET", "/api/reports");
    reportsCache.at = Date.now();
    reportsCache.unread = unread;
  }
  return reportsCache.data;
}
// Issues already marked read from here, so each is sent once.
const reportRead = new Set();

// "Thursday 10 December" stays; a time reads as 7:02 am.
function shortTime(at) {
  return at ? new Date(at).toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" }) : "";
}

// The Report / Task switch for one schedule, with why it is set so.
function showAsSwitch(name, c, after) {
  const set = (to, msg) => act(async () => {
    await api("POST", "/api/schedules/" + encodeURIComponent(name) + "/show-as", { as: to });
    reportsCache.data = null;
    if (after) after();
  }, msg);
  if (c.never) return h("div", { class: "show-as small muted" }, c.never);
  return h("div", { class: "show-as" },
    h("div", { class: "seg", role: "group", "aria-label": "Show results as" },
      h("button", { type: "button", class: c.report ? "on" : "", "aria-pressed": c.report ? "true" : "false",
        title: "Each run is a dated issue in Reports, easy to read like news", onclick: c.report ? null : set("report", "Its results now show in Reports") }, "Report"),
      h("button", { type: "button", class: c.report ? "" : "on", "aria-pressed": c.report ? "false" : "true",
        title: "Each run is a normal task page, for work you check, reply to or carry on", onclick: c.report ? set("task", "Its results now show as tasks") : null }, "Task")),
    h("span", { class: "small muted" }, c.why),
    c.suggest && h("span", { class: "small" }, " Forge thinks it reads like news: " + c.suggest),
    c.picked && h("button", { class: "link small", title: "Forget your pick: starter news schedules are Reports, the rest Tasks", onclick: set("auto", "Back to Forge's default") }, "Use the default"));
}

// One item of an issue: its title, words and links.
function reportItem(it) {
  return h("div", { class: "rp-item" },
    it.title && h("h3", {}, it.title),
    it.body && h("p", {}, it.body),
    it.links.length ? h("div", { class: "rp-links" }, it.links.map((l) => h("a", { href: l.url, target: "_blank", rel: "noopener noreferrer", title: l.url }, l.text + " ↗"))) : "");
}

// The issue itself, read as news.
function reportIssue(rep, is) {
  const r = is.read;
  const failed = !["done", "needs-review"].includes(is.status);
  const news = r.items.filter((i) => i.kind === "new");
  const same = r.items.filter((i) => i.kind === "same");
  const notes = r.items.filter((i) => i.kind === "note");
  const idx = rep.issues.findIndex((x) => x.task === is.task);
  const older = rep.issues.slice(idx + 1).find((x) => ["done", "needs-review"].includes(x.status));
  const newer = rep.issues.slice(0, Math.max(0, idx)).reverse().find((x) => ["done", "needs-review"].includes(x.status));
  const go = (x) => () => { location.hash = "#/reports/" + encodeURIComponent(rep.name) + "/" + x.task; };
  const body = [];
  if (failed && !is.text) {
    body.push(h("div", { class: "card attention" }, h("b", {}, is.status === "failed" ? "This issue didn't come out." : "This issue isn't finished: " + is.status.replace("-", " ") + "."),
      is.error && h("div", { class: "small muted" }, is.error),
      h("div", {}, h("a", { href: "#/tasks/" + is.task }, "Open the task to see why ›"))));
  } else if (r.plain) {
    body.push(h("div", { class: "rp-plain" }, markdown(is.text)));
  } else {
    if (r.short) body.push(h("div", { class: "rp-short" }, h("b", {}, r.nothing_new ? "Nothing new: " : "In short: "), r.short));
    if (news.length) body.push(h("div", { class: "rp-news" }, h("div", { class: "rp-kicker ok-text" }, news.length === 1 ? "NEW" : news.length + " NEW"), news.map(reportItem)));
    if (notes.length) body.push(h("div", { class: "rp-news" }, notes.map(reportItem)));
    if (same.length) body.push(h("div", { class: "rp-same" }, h("div", { class: "rp-kicker muted" }, "NO CHANGE"),
      h("div", { class: "rp-same-grid" }, same.map((it) => h("div", { class: "rp-same-card" },
        h("b", {}, it.title || "—"), it.body && h("div", { class: "small muted" }, it.body),
        it.links.slice(0, 2).map((l) => h("a", { class: "small", href: l.url, target: "_blank", rel: "noopener noreferrer", title: l.url }, l.text + " ↗")))))));
  }
  if (r.assumed) body.push(h("div", { class: "rp-assumed small" }, h("b", {}, "Assumed: "), r.assumed, " ",
    h("a", { href: "#/schedules/" + encodeURIComponent(rep.name) }, "Change what it's asked")));
  const meta = [is.model && "Written " + shortTime(is.at) + " by " + is.model, is.since && "new since " + is.since, rep.next_run && "next issue " + localTime(rep.next_run)].filter(Boolean).join(" · ");
  return h("article", { class: "rp-issue" },
    h("div", { class: "row spread rp-head" },
      h("div", {},
        h("div", { class: "rp-kicker muted" }, rep.title.toUpperCase() + " · ISSUE " + is.n),
        h("h1", {}, is.day),
        h("div", { class: "small muted" }, meta)),
      h("div", { class: "row", style: "gap:6px" },
        h("button", { class: "small", disabled: !older, onclick: older ? go(older) : null, title: "The issue before this one" }, "‹ Older"),
        h("button", { class: "small", disabled: !newer, onclick: newer ? go(newer) : null, title: "The issue after this one" }, "Newer ›"),
        is.text && window.speechSynthesis ? readAloud(is.text) : "")),
    body,
    h("div", { class: "rp-foot" },
      h("div", { class: "row small", style: "gap:8px;flex-wrap:wrap" },
        h("a", { class: "button small", href: "#/tasks/" + is.task, title: "Reply to it, ask a follow-up or run it again on the task page" }, "Ask about this issue"),
        h("a", { class: "button small", href: "#/schedules/" + encodeURIComponent(rep.name), title: "Change what it looks for, when it runs, or pause it" }, "Change the schedule")),
      h("details", { class: "small rp-made", "data-deep-open": "1" },
        h("summary", { class: "link" }, "How this issue was made"),
        h("div", { class: "muted" }, [is.model, is.ms ? secs(is.ms) + " of model time" : "", is.tokens ? Math.round(is.tokens / 1000) + "k tokens" : "", is.runs > 1 ? is.runs + " runs" : ""].filter(Boolean).join(" · ")),
        h("div", {}, h("a", { href: "#/tasks/" + is.task }, "Open task #" + is.task), " for its score, steps, checklist and sources."),
        h("div", { class: "deep-only" }, h("pre", { class: "brief" }, is.text)))));
}

// The list down the side: your reports, then this one's earlier issues.
function reportsSide(list, rep, cur, hideQuiet) {
  const issues = rep ? rep.issues.filter((x) => !(hideQuiet && x.nothing_new)) : [];
  return h("aside", { class: "rp-side" },
    h("div", { class: "rp-kicker muted" }, "YOUR REPORTS"),
    list.reports.map((x) => h("a", { class: "rp-rep" + (rep && x.name === rep.name ? " on" : ""), href: "#/reports/" + encodeURIComponent(x.name) },
      h("b", {}, x.title), x.unread ? h("span", { class: "count" }, x.unread) : "",
      h("div", { class: "small muted" }, x.when + (x.enabled ? "" : " · paused")))),
    rep && h("div", { class: "row spread", style: "margin-top:16px" }, h("div", { class: "rp-kicker muted" }, "ISSUES"),
      h("label", { class: "small muted row", style: "gap:4px" },
        h("input", { type: "checkbox", checked: hideQuiet, onchange: (e) => { writeStore("forge-reports-hide-quiet", e.target.checked ? "1" : ""); render(); } }), "Hide \"Nothing new\"")),
    issues.map((x) => h("a", { class: "rp-iss" + (cur && x.task === cur.task ? " on" : "") + (x.nothing_new ? " quiet" : ""), href: "#/reports/" + encodeURIComponent(rep.name) + "/" + x.task, title: x.headline },
      h("span", {}, x.short_day),
      h("span", { class: "small " + (x.unread ? "" : "muted") }, x.unread ? "NEW" : x.status === "failed" ? "failed" : !["done", "needs-review"].includes(x.status) ? x.status.replace("-", " ") : x.nothing_new ? "nothing new" : x.news ? x.news + " new" : ""))),
    rep && !issues.length && h("div", { class: "small muted" }, "No issues yet."));
}

// Forge's suggestions: schedules that read like news but show as tasks.
function reportSuggestions(list) {
  if (!list.suggested.length) return "";
  return h("div", { class: "card rp-suggest" },
    h("h3", { style: "margin-top:0" }, "Read these as reports?"),
    list.suggested.map((s) => h("div", { class: "row spread", style: "gap:12px" },
      h("div", {}, h("b", {}, s.title), h("div", { class: "small muted" }, s.why)),
      h("div", { class: "row", style: "gap:6px" },
        h("button", { class: "small primary", onclick: act(async () => { await api("POST", "/api/schedules/" + encodeURIComponent(s.name) + "/show-as", { as: "report" }); reportsCache.data = null; }, "Its results now show in Reports") }, "Yes, make it a report"),
        h("button", { class: "small", onclick: act(async () => { await api("POST", "/api/schedules/" + encodeURIComponent(s.name) + "/show-as", { as: "task" }); reportsCache.data = null; }, "Kept as a task") }, "Keep as task")))));
}

async function reportsPage(arg, fresh) {
  const list = await reportsList(fresh);
  const parts = location.hash.replace(/^#\/?/, "").split("/");
  const name = arg || (list.reports.find((r) => r.unread) || list.reports[0] || {}).name;
  if (!name) {
    return h("div", { class: "reports" },
      h("h1", {}, "Reports"),
      h("p", { class: "muted" }, "A schedule set to Report shows each run here as a dated issue that reads like news. None is set to Report yet."),
      reportSuggestions(list),
      h("p", {}, "To make one, open a schedule and set ", h("b", {}, "Show results as"), " to Report. ", h("a", { href: "#/schedules" }, "Schedules ›")));
  }
  const task = parts[2] ? Number(parts[2]) : null;
  const rep = await api("GET", "/api/reports/" + encodeURIComponent(name) + (task ? "?task=" + task : ""));
  const is = rep.issue;
  if (is && rep.issues.some((x) => x.task === is.task && x.unread) && !reportRead.has(is.task)) {
    reportRead.add(is.task);
    api("POST", "/api/inbox/read", { ids: [is.task] }).catch(() => {});
  }
  const hideQuiet = !!readStore("forge-reports-hide-quiet");
  return h("div", { class: "reports" },
    h("div", { class: "rp-layout" },
      reportsSide(list, rep, is, hideQuiet),
      h("div", { class: "rp-main" },
        is ? reportIssue(rep, is) : h("div", {}, h("h1", {}, rep.title), h("p", { class: "muted" }, "No issue yet. The first comes " + (rep.next_run ? localTime(rep.next_run) : "when it next runs") + ".")),
        h("div", { class: "rp-why small" }, h("b", {}, "Shown here because: "), showAsSwitch(rep.name, rep.show_as, () => render(true))),
        reportSuggestions(list))));
}

// Home's box: each report's newest headline.
function reportsBoxBody(list) {
  const latest = list.reports.filter((r) => r.latest).slice(0, 4);
  return h("div", { class: "hb-body" },
    latest.length ? latest.map((r) => h("a", { class: "hb-run rp-home", href: "#/reports/" + encodeURIComponent(r.name) },
      h("span", { class: "small muted" }, r.latest.unread ? h("span", { class: "rp-dot", "aria-label": "new" }, "● ") : "", r.title + " · " + r.latest.day),
      h("b", { class: "rp-headline" }, r.latest.headline || "—")))
      : h("div", { class: "muted small" }, list.reports.length ? "No issues yet." : "No schedule is set to Report."),
    list.suggested.length ? h("a", { class: "small", href: "#/reports" }, list.suggested.length === 1 ? "1 schedule reads like news: make it a report?" : list.suggested.length + " schedules read like news: make them reports?") : "");
}

// The strip on a task page that is an issue of a report.
function reportStrip(t) {
  const name = (t.batch || "").startsWith("schedule:") ? t.batch.slice(9) : null;
  if (!name || !status.reports || !(status.reports.names || []).includes(name)) return null;
  return h("div", { class: "rp-strip row spread" },
    h("span", {}, h("b", {}, "An issue of a report. "), "This schedule is set to Report, so its results read best in Reports."),
    h("span", { class: "row", style: "gap:8px" },
      h("a", { class: "button small primary", href: "#/reports/" + encodeURIComponent(name) + "/" + t.id }, "Open in Reports"),
      h("button", { class: "link small", onclick: act(async () => { await api("POST", "/api/schedules/" + encodeURIComponent(name) + "/show-as", { as: "task" }); reportsCache.data = null; }, "Its results now show as tasks") }, "Show as task instead")));
}
