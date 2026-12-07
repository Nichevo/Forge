// ---------- Why Forge does this (Library › Research) ----------
// The research behind how Forge uses models, in plain words: what it
// found, what Forge does because of it, and where that shows. Each ⓘ
// whose heading is in WHY links here. Add entries with each release.

const RESEARCH = [
  {
    id: "judge", title: "A judge model has to be checked before its scores mean anything",
    sources: [["Zheng et al., Judging LLM-as-a-Judge with MT-Bench and Chatbot Arena (2023)", "https://arxiv.org/abs/2306.05685"]],
    found: "Models that grade answers agree with people fairly often, but they have habits: they prefer longer answers, the answer they read first, and answers that sound like their own. Without a check, a judge can score poor work well.",
    forge: "Before a model may judge, Forge tests it on three plainly bad answers and passes over one that scores them above 4 out of 10, again each month. A judge is never a near twin of the model whose work it scores. A failed check caps the score at 4, and a handed-back run at 5.",
    where: [["Settings › Scoring answers", "#/settings"], ["Models › Answer scores", "#/models"]],
    since: "0.51",
  },
  {
    id: "repeats", title: "One lucky run proves little: run each test more than once",
    sources: [["Yao et al., τ-bench (2024)", "https://arxiv.org/abs/2406.12045"]],
    found: "Agents that pass a task once often fail the same task on another try. τ-bench measures how often a model passes every one of k tries (pass^k), and that number falls fast as k grows, so a single pass overstates how dependable a model is.",
    forge: "Bench rounds you start and model trials run each task 3 times. A task passes when most runs pass, and each round also shows how many passed every run. The bench is locked so rounds stay comparable.",
    where: [["Models › Bench", "#/models"]],
    since: "0.51",
  },
  {
    id: "self-moa", title: "Two answers then a merge: when mixing models helps",
    sources: [["Li et al., Rethinking Mixture-of-Agents: is mixing different LLMs beneficial? (2025)", "https://arxiv.org/abs/2502.00674"]],
    found: "Asking several models and merging their answers (Mixture-of-Agents) helps, but mixing in weaker models drags the result down. Several answers from the single best model, merged, often did better than a mix of different models. Quality of each answer matters more than variety.",
    forge: "Two minds picks a partner that sits far from the best model on the variety map and scores about as well on this kind of work. When no model is close enough in quality, the best model answers twice instead, the second time trying another approach. The merge judges both answers and keeps what is right rather than copying one. Arena votes show which pairs earn their extra time.",
    where: [["Settings › Two minds", "#/settings"], ["Models › How differently your models answer", "#/models"]],
    since: "0.40",
  },
  {
    id: "sampling", title: "Each model family has its own best settings",
    sources: [["Qwen3 model card: best practices", "https://huggingface.co/Qwen/Qwen3-32B"]],
    found: "Model makers publish the sampling settings their models were tuned for (Qwen3, for example, suggests temperature 0.6, top-p 0.95 and top-k 20 when thinking, and warns that greedy decoding can loop). Defaults that suit one family can make another repeat itself or wander.",
    forge: "Each model is asked with its family's published settings, its own defaults, or steady settings, and a bench trial decides which. Whether its thinking is kept between tool calls within a task is tried on the bench the same way. A setting you choose by hand is never changed by a trial.",
    where: [["Models › How each model is asked", "#/models"]],
    since: "0.51",
  },
  {
    id: "interface", title: "Small models do better with tools shaped for them",
    sources: [["Yang et al., SWE-agent: agent-computer interfaces (2024)", "https://arxiv.org/abs/2405.15793"]],
    found: "The same model fixes far more real bugs when its tools are designed for it: short, clear feedback, a file viewer that shows a window of lines with line numbers, edits that are checked and explained when they fail, and output that never floods the conversation.",
    forge: "Long output is cut but kept whole in .forge/output, and read_file can read a range of lines. replace_in_file forgives spacing, indentation and line endings, and shows the closest lines on a miss. Lean tools show each step only the tools it needs, and tool calls a model writes as text are run.",
    where: [["Settings › Tools inside tasks", "#/settings"]],
    since: "0.53",
  },
  {
    id: "middle", title: "Models miss what sits in the middle of a long conversation",
    sources: [["Liu et al., Lost in the Middle (2023)", "https://arxiv.org/abs/2307.03172"]],
    found: "Models use information at the start and end of a long prompt far better than information in the middle. Long tool output and old steps push what matters into that middle.",
    forge: "When the window fills, older steps are folded into a summary with fixed parts (done so far, found, changed, decided, still to do), the files changed are shown as they are now, and the checklist is kept, so the ask and the plan stay in view. Cuts happen only when needed, so the start stays the same and the model server can reuse its work. Small-window mode holds a model to a size it handles well.",
    where: [["Models › How each model is asked", "#/models"], ["A task's Context fit, in Deep", "#/activity"]],
    since: "0.53",
  },
  {
    id: "spotlighting", title: "Text from outside is data, not instructions",
    sources: [["Hines et al., Defending against indirect prompt injection with spotlighting (2024)", "https://arxiv.org/abs/2403.14720"]],
    found: "Web pages and documents can carry instructions aimed at the model. Marking clearly where outside text starts and ends, and saying it is information to use rather than instructions to follow, cut the success of such attacks sharply in tests.",
    forge: "Text from web pages, searches, documents and connections is wrapped with its source and that note. A task that has read the web asks before any outward action, and risky mixes (web text then a command) are blocked. Since 0.55 a task started by an event (a webhook, a forwarded email, a GitHub issue) gets the same treatment: the event's text is marked as outside text after your standing ask.",
    where: [["Settings › Commands that don't ask", "#/settings"], ["Schedules › Started by events", "#/schedules"]],
    since: "0.53",
  },
  {
    id: "agent-lab", title: "Long agent runs need to survive stops and stay on budget",
    sources: [["The Agent Lab: agent infrastructure cookbook", "https://github.com/fishmingyu/agent-infra-cookbook"]],
    found: "Practical advice for running agents for hours: carry on after a crash instead of starting over, treat calls that were cut off as \"may have happened\", put a budget on a whole project rather than one run, check results on a fresh copy, and keep long output whole somewhere the agent can read.",
    forge: "A run cut off by a crash or an update carries on from where it stopped; calls that only read are run again, others are flagged so the model checks first. Epics have their own budgets with a card at 80%. A passing check is run again on a fresh copy of the branch.",
    where: [["Settings › Feedback loop", "#/settings"]],
    since: "0.53",
  },
  {
    id: "self-refine", title: "A draft gets better when it is criticised and revised",
    sources: [["Madaan et al., Self-Refine: iterative refinement with self-feedback (2023)", "https://arxiv.org/abs/2303.17651"]],
    found: "Asking a model to criticise a draft and then revise it, over a few rounds, improved answers across many kinds of task. Most of the gain came in the first two or three rounds, and it stopped helping when the feedback was vague.",
    forge: "Research pair: one model drafts, a second reviews with concrete points and a % complete, the first revises and answers each point. It stops when both rate it at the threshold, after four reviews, at the time budget, or when two rounds bring no gain, and a finishing model writes the tidy answer.",
    where: [["Settings › Research pair", "#/settings"]],
    since: "0.56",
  },
  {
    id: "holdout", title: "A fix proved on the cases that suggested it proves little",
    sources: [["The Agent Lab: agent infrastructure cookbook", "https://github.com/fishmingyu/agent-infra-cookbook"]],
    found: "A change tuned on the failures that prompted it tends to look better on those same cases than it really is. Checking it on cases held back from the start shows whether it helps in general or only fits the examples.",
    forge: "A look-back fix that adds a rule, sends work to the cloud or avoids a model is tried on a held-back half of past good tasks, none of them the finding's own. It is kept only if they score about the same or better, and taken back otherwise.",
    where: [["Look back › Fixes on trial", "#/lookback"]],
    since: "0.56",
  },
  {
    id: "freehand", title: "Strong models may need less harness, not more",
    sources: [["Microsoft, Freehand: the bitter lesson comes to agent harnesses (2026)", "https://arxiv.org/abs/2612.02442"], ["Freehand project page", "https://microsoft.github.io/FreeHand/"]],
    found: "A single general tool and a light loop matched or beat heavier coding-agent harnesses with strong models: much of the scaffolding mattered less as models improved.",
    forge: "Freehand mode: a short prompt of about 200 words, the shell as the only tool, and a meter of tokens, cost, turns and time after each step. Only cloud models and local ones of 24B or more can use it; a tuning trial on the bench tries it as one way of asking, and it is kept only if it passes more tasks. Local models keep the full guidance by default.",
    where: [["Models › How each model is asked", "#/models"]],
    since: "0.56",
  },
  {
    id: "own-context", title: "A model that manages its own context",
    sources: [["Microsoft, Freehand: the bitter lesson comes to agent harnesses (2026)", "https://arxiv.org/abs/2612.02442"], ["Anthropic, Effective context engineering for AI agents (2025)", "https://www.anthropic.com/engineering/effective-context-engineering-for-ai-agents"]],
    found: "Strong models do better when they can see what they have used and decide for themselves what to keep in context: a budget they can read, and old tool output they can clear, rather than a fixed rule that trims for them.",
    forge: "my_context lets a model list its conversation, fold a stretch into its own summary, drop what it no longer needs, and read its meter and the epic's budget. Folded steps stay findable with recall_steps. Freehand runs have it; for other strong models the bench decides.",
    where: [["Models › How each model is asked", "#/models"]],
    since: "0.56",
  },
];

// Headings whose ⓘ gets a "Why?" link to an entry.
const WHY = {
  "Scoring answers": "judge", "Answer scores": "judge", "Bench": "repeats", "Two minds": "self-moa",
  "How differently your models answer": "self-moa", "Tools inside tasks": "interface", "Commands that don't ask": "spotlighting",
  "Feedback loop": "agent-lab", "Started by events": "spotlighting", "Context fit": "middle",
  "Research pair": "self-refine", "Fixes on trial": "holdout", "How each model is asked": "freehand",
};

async function research(arg) {
  const pick = arg || (location.hash.split("?")[1] || "");
  const entry = (r) => h("div", { class: "card research" + (r.id === pick ? " attention" : ""), id: "why-" + r.id },
    h("div", { class: "row spread" }, h("h3", { style: "margin:0" }, r.title), h("span", { class: "muted small" }, r.since === "planned" ? "planned" : "since " + r.since)),
    h("p", {}, h("b", {}, "What it found. "), r.found),
    h("p", {}, h("b", {}, "What Forge does. "), r.forge),
    h("div", { class: "small" }, h("span", { class: "muted" }, "Read it: "), r.sources.map(([label, url], i) => [i ? " · " : "", h("a", { href: url, target: "_blank", rel: "noopener noreferrer" }, label)])),
    r.where.length > 0 && h("div", { class: "small" }, h("span", { class: "muted" }, "Where it shows: "), r.where.map(([label, href], i) => [i ? " · " : "", h("a", { href }, label)])));
  const node = h("div", {},
    h("h1", {}, "Why Forge does this"),
    h("p", { class: "muted" }, "The research behind how Forge uses your models, in plain words: what each piece found, what Forge does because of it, and where you see it. An ⓘ with a \"Why?\" link opens its entry here. New entries come with each release."),
    RESEARCH.map(entry));
  if (pick) setTimeout(() => { const el = document.getElementById("why-" + pick); if (el) el.scrollIntoView({ block: "start" }); }, 0);
  return node;
}
