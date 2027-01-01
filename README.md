# Forge

Forge is a Windows-first companion app for running local AI models. It works with [Ollama](https://ollama.com) out of the box and with any OpenAI-compatible server (llama.cpp, LM Studio, vLLM, LocalAI), on this PC, on another PC on your network, or in the cloud.
It is not another chat app: it is a job runner that keeps your GPU busy on small, checked tasks,
picks the best local model for each kind of task, and escalates to a cloud API only when local models can't cope.

The pieces:

- the Forge window (`forge-desktop`), for the Start menu: tasks, approvals, playbooks, models, memory and settings
- `forge`, the command line
- `forged` (or `forge serve`), the background service that owns the queue, schedules and approvals
- `forge top`, a dashboard in the terminal

Status: Phase 5 done. See the roadmap below.

## Install on Windows

Download `Forge-Setup-<version>.exe` from the latest release and run it. It installs for your user only, so no admin rights are needed, and you can pick any folder, such as `D:\Forge`. It adds Forge to the Start menu, and can add a desktop icon, start the background service when you sign in, and let you type `forge` in PowerShell.

Forge is not code-signed yet, so Windows or your browser may warn about the download. SmartScreen's "Windows protected your PC" needs **More info**, then **Run anyway**. If Defender reports a threat whose name ends in `!ml`, that is a machine-learning guess about new programs; please report it to Microsoft as incorrectly detected at https://www.microsoft.com/en-us/wdsi/filesubmission. Every release is built by GitHub Actions from this repository, and `SHA256SUMS` lists each file's checksum.

Open **Forge** from the Start menu. It starts the background service if needed and opens the Forge window. You need a model server such as [Ollama](https://ollama.com) running.

To keep Forge's database, memory and settings somewhere other than `%APPDATA%\Forge\data`, set the `FORGE_HOME` environment variable to that folder before the first start.

### The Forge window

The window is a page served by the background service, shown in an Edge or Chrome app window with no tabs or address bar. The sidebar has **+ New** (or press N anywhere) to ask for something, five places and Settings; the other pages are tabs inside them, and their old links still work. **Search** (Ctrl+K) opens any page or task by name or number, and the bell beside it shows how many notifications you haven't seen.

- **Home**: the ask box first. Type what you want and Forge guesses the kind of ask: **Answer now** (a quick answer, no tools), **Do it as a task**, **Research pair** (one press, never guessed), **Plan it as an epic** or **Repeat it** (Forge drafts a schedule for you to confirm); one press changes it, and Ctrl+Enter starts. **Your usual** keeps asks you run often, one press from the box, and offers asks you typed more than once lately. Below are boxes for **Needs you** (answer or allow the first two right there), **Working now**, **Results to read** (chips for All, ★ Important, Mine, Schedules and Forge's own; a starred result stays at the top until read and pings your phone), **Coming up**, **Forge noticed**, **This PC** and **Projects**; **Edit Home** moves or hides them. One status line at the top says whether Forge is running normally, holding back (on hold, quiet hours, stepping aside) or has problems; open it for the detail and the New tasks switch.
- **Inbox** (a tab on Home): a list of everything that needs you or finished for you, and a reading pane for the one you pick. The list starts with **+ New** (the same ask box), then **Needs you** (approvals, questions with answers to pick, a split to decide on, steps assigned to you), **To read** (results from the last three days that you haven't opened or filed away), **Forge noticed**, **Suggested** follow-ups, **Working** (with the step each one is on and its live output) and **Queued**. Answer, approve or reply in the pane. Keys: J and K move, A allows, D refuses, R goes to the reply box, E files a result away, O opens the task. The **Noticed** tab has everything Forge noticed.
- **Tasks**, with the tabs **List**, **Board**, **Epics** and **Activity**. **Board** lays work out by where it runs: waiting for any free place, each PC with its graphics memory, the cloud, you, and done today; drag a card that hasn't started to another column (or pick a place under it) to move it there.
- **Schedules**, with **Day** and **Week** (see [Schedules](#schedules-run-later-and-quiet-hours)).
- **Library**: **Memory**, **Docs**, **Mockups** and **Playbooks**.
- **This PC**: **Live use** (every program, what started it, End, the drives; **Ctrl+Alt+P** opens a small window with the same list), **Start-up** (what starts with Windows, each with a switch), **Models** and more.
- **Settings**: **General**, **Connections**, **Look back** and **Problems**.

What each page does:

- **Activity:** a live map of everything in motion. Each place models run (this PC, the second PC, the cloud) is a lane, with its GPU, what runs there now (the last lines it wrote and how full its context is) and what is queued for it; below are work queued for wherever has room, with why it waits, what waits for you, and what ended in the last day.
- **Tasks:** every task, with its conversation, runs, walkthroughs and what each run cost. Rate a run with 👍 or 👎. For a coding task, **Changes** lists the files it changed with their diff; **Merge into main** brings them into your copy (a merge that would conflict is undone; tick **Squash** to put them on main as one commit and delete the task's branch) and **Throw away** deletes the task's branch and folder. Click any line of the diff to comment on it; **Send to the task** sends all your comments back together and the task works on them. **Open code view** goes further: each step's changes, side by side diffs, which step and model wrote each line, undo a hunk, file or step, and compare attempts (see [The code view](#the-code-view-step-by-step-for-people-who-read-code)). For a project on GitHub, **Open a pull request** pushes the branch and opens one (with the GitHub CLI if it is signed in, else a token saved as the `github` secret, else it opens GitHub's page for you to finish).
- **Epics:** give a big goal, and follow its requirements and planned tasks to the end.
- **Playbooks:** start a chain of roles, such as a mockup or a new feature.
- **Models:** each PC's installed models (size, whether it fits that GPU, runs, what it is best at) with **Download**, **Try** and **Remove**; cost and speed for each model (tokens, tokens per second, GPU energy, what you paid and what the cloud would have charged) with charts, your Claude Code and Codex sessions with what they would cost at API prices, scores by kind of work, and the models Forge has seen.
- **Look back:** what Forge learned from past tasks, each with a fix you can apply in one press; the tools models wished they had; and replays that show whether a fix helped.
- **Containers:** Docker's state, the containers running Python for tasks with stop buttons, container profiles, and turning Python on or off.
- **Memory:** search, add, approve and forget facts. Memory is only shown on the main PC.
- **This PC:** what the PC and Forge are using right now and over the last ten minutes (CPU, RAM, VRAM, network, free disk), what each running task holds, why a queued task is waiting, and the limits. CPU, RAM and network are also always shown at the bottom of the sidebar.
- **Problems:** every failure, with its cause and what was going on at the time, and **Copy diagnostics**.
- **Settings:** notifications, check for and install updates, pair a phone or iPad, rules for every project, your electricity rate and currency, and the prompts Forge gives models.

**Quick capture.** Press **Ctrl+Alt+F** anywhere on the PC (while the tray icon runs), or **N** in the window, for a box to jot down a task: Enter starts it, **Save for later** keeps it in the project without starting.

**Tray icon and notifications.** On Windows, Forge sits in the taskbar tray. Its tooltip says what is running. It shows a Windows notification when a task finishes, fails or needs you; click it to open that task. Right-click for **Open Forge**, **Hold new tasks** (running tasks carry on, nothing new starts) and **Close this icon**. It starts with the window and at sign-in. Without the tray, the window shows notifications itself. **Hold new tasks** is also on Home.

**On a phone or iPad.** Install Tailscale on the PC and the device, signed in to the same account, and run `tailscale serve --bg 7171` once on the PC. Then in Settings → Devices, name the device and press **Pair a device**: Forge fills in the PC's Tailscale address and shows a QR code. Scan it with the device's camera, and Forge opens signed in; choose Share → **Add to Home Screen** to keep it like an app. The code holds the device's token, so it is shown once; remove the device in Settings if it is lost. `forge app` opens the window from PowerShell.

## Build from source

You need [Rust](https://rustup.rs) and a model server, such as Ollama, running locally.

```powershell
cargo build --release
$env:PATH += ";$PWD\target\release"

forge status                                   # GPU, VRAM, RAM, loaded models, the queue
forge ask "Explain KV cache in two sentences" --model qwen3:8b
forge task add "Write a haiku about VRAM" --spec "Three lines." -p demo
forge run 1 --model qwen3:8b --ctx 32768
forge runs                                     # past runs with tokens/s
```

### Tools and permissions

A task with a permission profile can use tools: read and write files, run commands, use git, search the web and open pages. Every tool call is checked in code before it runs.

```powershell
forge profiles                                 # what each profile allows
forge ask "Find three recent articles on KV cache quantisation and summarise them" --profile research -m qwen3:30b
forge project set myapp --root C:\code\myapp --check "cargo test"
forge task add "Add a --verbose flag" -p myapp --profile coder -m qwen3-coder:30b --review-with qwen3:30b
forge run 2
```

| Profile | Can do |
| --- | --- |
| `chat` (default) | No tools |
| `read-only` | Read the workspace and git history |
| `research` | Read, write notes, search the web, open pages |
| `coder` | Edit code on the task's own branch; common build and test commands run, others ask |
| `builder` | Like coder, but commands run without asking and Forge merges when the check passes |

**Using a browser.** With Chrome, Edge or Chromium installed, a task can open a page, or an HTML file it made, and use it: click buttons and links, type into fields, choose options and press keys, then read the page and take a screenshot. Opening a site counts as opening a page; clicking or typing on a site is an outward action, so it follows the profile's `act` setting and its `sites`, and asks once the task has read web content. Forge's browser has its own empty profile, signed in to nothing.

Add your own under `[[profiles]]` in `forge.toml` (see `forge backends --example`). Each capability is `off`, `ask` or `allow`, and a profile also lists extra read-only `folders`, `sites` for web actions, `commands` that run without asking, and the `secrets` it may use.

Rules that hold whatever the profile says:

- Paths stay inside the task's workspace (plus the profile's read-only folders and anything you attach).
- Destructive commands always ask: recursive deletes, hard resets, force-pushes, piping a download into a shell, and similar.
- Once a task has read web content, outward actions and network commands ask, because web text can carry instructions.
- A profile that mixes private data, web content and an unasked way to send data out is refused unless it says `accept_risky_mix = true`.
- Tool output is scanned and known secret values and key-shaped text are masked. Writing or sending a secret is refused.

**Where a task works.** If its project folder is a git repository, each task gets its own git worktree on a branch `forge/task-<id>`. The profile's `git_freedom` decides what happens at the end: `advise` (leave changes uncommitted), `branch` (commit on the branch), `merge-on-green` (merge when the project's check passes and the review accepts), or `full` (also push).

**Checks and review.** After the model finishes, Forge runs the project's check command (`forge project set ... --check`). With `--review-with <model>`, a different model then reviews the result against the task. A failed check or review hands the task back to be retried; after three hand-backs it waits for you.

### Everyday tools

Every task, even a plain chat, can tell the time in your time zone, do sums (`calculate`), work with dates (`date_math`: add days or months, days until, weekdays) and read this PC's details (`system_info`), with no permission needed. Every prompt also says the current date and time. Forge uses Windows' time zone; set `timezone = "Pacific/Auckland"` (or any name like `NZ` or `Europe/London`) in `forge.toml` to change it.

### Reading files of every kind

Tasks read more than text. `read_file` hands anything else to the reader, and `read_document` asks for it directly:

- **Office and other documents**: Word, PowerPoint (with speaker notes), Excel and OpenDocument, RTF and EPUB, kept as headings, lists and Markdown tables. Long sheets and CSVs show their first 200 rows and say how many there are, so the model knows to use pandas for the rest.
- **Email and ZIP files**: `.eml` and Outlook `.msg` with their attachments, and what is inside a ZIP, read one level deep.
- **PDFs**: page by page. A page with no text inside (a scan) is read with OCR.
- **Scans and photos**: Forge's own OCR ([ocrs](https://github.com/robertknight/ocrs)) is built in and fetches two small models (about 12 MB) the first time. A page it is unsure of goes to a local vision model, which is also better with tables and handwriting. Tesseract is used instead if you pick it and it is installed.
- **Pictures**: a model that can see gets the picture itself, including pictures you attach. For other models, `look_at` has a local vision model describe it.
- **Audio and video**: MP3, M4A, AAC, MP4, MOV, WAV, FLAC and OGG are transcribed with timestamps by [whisper.cpp](https://github.com/ggml-org/whisper.cpp) on this PC. Forge decodes the sound itself, so there is no ffmpeg to install.

Each answer shows a **Read N files** step: what each file was, how it was read, and for OCR how sure it was (the share of words that look like real words or numbers), so you know which numbers to check against the original. A model without tools gets attached documents read for it. Settings › **Reading files** picks how scans are read, which vision model helps (the task's own model when it can see, otherwise the best local one; never a cloud model), sets up speech to text with one click (whisper.cpp, the GPU build when there is an NVIDIA card, and a Whisper model from 150 MB to 1.6 GB), and has **Try a file** to see what Forge makes of one. Slow readings are kept in the data folder, so the same file is not read twice.

From a terminal, `forge read scan.pdf` prints a file's text and how it was read; `forge read --setup-ocr` and `forge read --setup-speech` set things up ahead of time.

For files the reader can't handle (JBIG2 or JPEG 2000 scans, unusual formats), the built-in `files` container profile has Tesseract, poppler, ffmpeg, pdfplumber, PyMuPDF, python-docx, python-pptx, openpyxl and extract-msg.

### Ideas to try

**Schedules › Ideas to try** has eight ready-made schedules, so the list is busy from the start and you can see Forge working: local AI news (7 AM), a check of Forge's own repository (8 AM), power against cloud prices (Mondays), a disk check (Sundays), what you asked this week with 3 automation ideas (Fridays, 4 PM), a watch on the Ollama releases page (hourly on weekday working hours), NZ tech news (6 PM) and a week wrap-up (Fridays, 5 PM). Tick the ones you want or add them all. They run on your local models with safe permissions (reading the web, or only Forge's own tools), their names start with `starter-`, and **Remove all starters** takes them away together. Two tools help them: `forge_activity` (the tasks of the last few days and what they cost) and `system_info`, which now lists each drive's free space.

### Asks that need the web

An ask that names no role or permissions gets the `chat` permissions, which have no web. When the ask has a link, names a repository (github.com/…), or asks to search or look something up, Forge gives it the `research` permissions instead (search and read the web, write notes in its own folder) and says so under the ask box and on the task. Pick a role to choose differently.

`get_repo` downloads a public git repository (latest version only) into `repos/<name>` in the task's folder, so a model can read its files. Forge makes the copy on this PC, because task containers have no internet; it needs the same permission as opening web pages.

A task that stopped because it could not reach the web, or where you replied that it should have web access, shows **Allow web and run again**: it gets the `research` permissions and carries on.

### Python in containers

Models can run Python (`run_python`) in Docker containers, so they can calculate, analyse data and make charts rather than guess. Turn it on or off on the **Containers** page. Each container:

- has no internet, a read-only system, no extra privileges, and capped CPU, memory, processes and time (2 CPUs, 4 GB and 2 minutes a run by default, under `[sandbox]` in `forge.toml`)
- sees only the task's own folder, at `/work`, and only read-only if the task may not write files

Ordinary tasks share one container per profile, kept running while it is used and stopped after 10 idle minutes (change it on the page). The steps of an epic that share a folder share one container, `forge-epic-<n>`, stopped when idle and removed when the epic is over; steps that each work in their own copy of a git repository, and tasks you choose, get a container of their own, removed when they finish. Pick a task's container on Home or on its page: shared, its own, off, and which profile.

Profiles say what is installed: `python` (the standard library), `data` (numpy, pandas, scipy, matplotlib, openpyxl) and `files` (PDF, Office, email, OCR and audio tools, with Tesseract, poppler and ffmpeg from apt) come built in; add your own on the page with PyPI packages, a different base image, or an existing image used as it is. Forge builds images itself the first time they are needed. Docker Desktop needs to be installed; Forge starts it if it is not running. Python is allowed in every built-in profile; for your own profiles set `python = "allow"` or `"ask"`.

**Code mode.** Besides `run_python`, a model can use `run_script`: one Python script that calls Forge's reading tools itself (`from forge import tools`, then `tools.read_file(path="notes.md")`, `tools.web_fetch(url=...)` and so on), so it can read twenty files or fetch five pages and print only a summary, instead of twenty separate steps that each fill the context. Scripts may call reading tools only (files, search, web pages, memory, the everyday tools), and only those the task's profile allows without asking; anything else is refused and must be a normal tool call. At most 50 calls a script. The container still has no internet: the calls come back to Forge through files in the task's folder.

### Costs and benchmarks

Forge records each run's tokens in and out, its speed, and the GPU's power while it ran. A local run costs the electricity: average GPU watts × time × your rate per kWh. Set the rate and currency in Settings (or `[costs]` in `forge.toml`); `per_usd` converts cloud list prices into your currency. Each run, each model and the total also show what the same tokens would cost on the compared cloud models (Claude Opus, Sonnet and Haiku by default), so you can see what running locally saves.

```powershell
forge costs --days 30     # per model and in total
forge costs --task 12     # each run of one task
```

Runs on another PC without a power reading count as free and are marked.

When a cloud backend is set, the page opens with this month's cloud spend against the monthly cap: a ruler with marks at 80% and 100%, an even-pace line, a dashed projection to the end of the month and the day the cap would be reached at this pace.

### Health: is Forge doing better than last week?

This PC › **Health** shows numbers only, from your own work (bench rounds left out): checked pass rate, longest queue wait, share of asks you allowed and tool errors, with arrows against last week; then this week, last week and the last three Forge versions side by side. **Tool and feature use** lists each tool's calls, errors and offers over 30 days, gives each unused tool a likely reason (not set up, never offered, offered but skipped, failing) and a suggestion, and counts the pages you open. **Copy for Claude** copies the whole report as Markdown, and the `forge_health` MCP tool returns the same text.

### Notifications

Each notification is sorted by what it is about (approvals, questions, tasks done or failed, epics, bench, scout, memory, updates). Approvals, questions, failures and epics that need you pop up; bench rounds, epic milestones and memory notices only go to the **Notifications** history in the sidebar, as do finished epic steps and scheduled tasks. The history keeps the last 2,000 across restarts. **Didn't need this** and **Unclear** (with a note) tell Forge which ones to change: after three "didn't need this" for one kind in 30 days it offers to stop that kind popping up, and you can turn it back on in the same place.

### Managing models

The Models page, and `forge models overview`, list every PC's installed models with whether each fits that PC's GPU (**fits**, **just fits**, or **too big**, meaning part runs from RAM and much slower) together with room for its context window, which a long run fills, how often it has run, and which kinds of work it is best at.

- **Download** a model by name (as Ollama lists it, such as `qwen3:30b`) and follow its progress, or `forge models pull qwen3:30b`. Use `-b office-pc` from the command line for the second PC.
- **Try** runs a model on a few of your past tasks now (`forge models try <name>`).
- **New models are tried overnight**, between 1:00 and 6:00 by default, on up to three past tasks that are safe to repeat: finished, not part of an epic, and run with a profile that cannot merge, push, act on the web or use the cloud. One model per PC at a time, it respects **Hold new tasks** and stepping aside, and you get one notification when a trial ends.
- **Remove** deletes a model after asking (`forge models remove <name>`). Forge suggests removing models that lead nothing and have not been used for 30 days, or that are too big for the GPU and beaten by others. It never suggests the default model, a role's model or one a waiting task is pinned to, and it never removes anything by itself.

```toml
[models]
trials = true          # try new models overnight
trial_hours = "1-6"    # local time; "22-5" runs over midnight
trial_tasks = 3        # past tasks per trial
new_for_days = 14      # a model counts as new for this long
unused_days = 30       # suggest removing after this long unused
context = 16384        # the least context window a local run gets, in tokens
auto_context = true    # give each run the biggest window that fits the GPU
max_context = 65536    # the most auto_context gives
```

Downloading and removing work on Ollama backends; other servers are listed but managed with their own tools.

### Scoring answers

Finishing a task is not the same as doing it well, so a review model can score each answer out of 10. It reads the task, your notes and the answer (for code, also the file changes and whether the check passed) and scores four points: **Correct**, **Complete**, **Followed instructions** and **Clear**, with a short reason. The overall score weighs them 3, 2, 2 and 1; change the points and weights under **Settings › Scoring answers**.

- **Choose the review model** in Settings, or `forge grade use claude-sonnet-5-5 --on claude --second gpt-oss:20b --second-on local`. A local model costs only power and waits until no task is running. Claude or Gemini judge local models more fairly, cost about a cent a score and count towards your `[cloud]` monthly cap; cloud scoring sends the task and answer to that service. The second choice scores answers the first one wrote (a model never scores its own) and takes over once the cloud cap is reached.
- **What is scored by itself:** model trials and bake-offs, prompt A/B tests while one runs, and Try Forge asks, from the last three days. Turn on **Every finished task** to score everything. Anything else: **Score now** on its task's page, **Score past answers** on the Models page, or `forge grade task 42` and `forge grade past --days 30`.
- **Models › Answer scores** shows each trial and bake-off ("7.6 / 10; the first runs of the same tasks scored 6.9, better on 3, the same on 1, worse on 1", with the weakest answer and why), and a table of every model's average score, time per answer, cost per answer and score per cent, with **best answers**, **best value** and **fastest** badges once a model has five scored answers. `forge grade compare --kind coding` prints the same.
- **On a task's page** the score card shows each point, the reason, and the same task done by other models. **Score with…** asks another review model; **I disagree** records your own score, which counts over the review model's.
- A score never changes a task's outcome. Prompt A/B tests show each version's average answer score too. One notification says how a trial or bake-off went once all its answers are scored.

### Lean tools: each step sees what it needs

Small models pick the wrong tool more often the more tools they are shown, and every tool's definition fills the context window on every turn. So a step sees the tools that do the work (files, commands, git, Python, asking you, handing back, its checklist), plus the ones its words, role or profile call for: a task that mentions a schedule gets the schedule tools, a researcher gets the web, a designer gets the browser and pictures, a chat task gets the everyday tools, an attached file gets its reader. Your own MCP tools and doc packs are always shown. `split_task` and `make_epic` are offered for the first three turns, and again when Forge suggests a split.

Nothing is taken away. The rest are named in a `more_tools` tool, which says what each does and turns them on; calling a hidden tool by its name also just works. A coding step sees about 12 tools instead of 27. Untick **Lean tools** under Models › Bench to show every tool, and run the bench both ways to compare.

### The bench: is Forge getting better at your work?

The bench is a fixed set of tasks, each with its own pass check, run the same way every night so you can see whether changes to Forge, its prompts or your models really help. It starts with 16 small tasks of the kinds you hand Forge (fix a bug, add a function, rename a setting across files, write tests, total a CSV, filter JSON, collect TODOs, dates, sums, a short logic puzzle, JSON-only replies, a polite rewrite, a three-point summary, a plain how-to). They need no internet and no compiler, so they work on day one.

- **Models › Bench** shows the last round's pass rate (for example 11 / 16), the trend of recent rounds, and every round with each task's result and why it failed. **Run bench now** runs a round; give a model to pin every task to it and see how that model alone does.
- **Every night** in the trial hours (`[models] trial_hours`, 1 to 6 by default), once nothing runs and you have been away for ten minutes, a round runs. Untick **Run each night** to stop that. Home shows the latest result next to Morning report. While a round or model trial runs, or a trial waits, the Inbox has one **Background** line with **Stop**, **Skip tonight** and **Nightly off**; the tray menu can stop the round or skip tonight too.
- **Add to bench** on any finished task of yours puts that ask on the bench, judged by the review model (a score of 7 or more passes). The more of your own tasks it holds, the better it measures what you need.
- Bench tasks run exactly as real work does (today's prompts, tools, router and checks), except that they never split, file follow-ups, ask for a folder or go to the cloud. A task that stops to ask you something or waits for an approval for twenty minutes counts as a fail: the bench runs while you are away. Tasks judged by a score are left out of the pass rate when no review model is set.
- **From your own work.** The page lists your recent tasks that passed their check or that you scored 8 or more, with **Add to bench**.
- **Runs per task.** A round you start, or a model trial, runs each task 3 times; the nightly round runs each once. A task passes when most of its runs pass, and the round also says how many passed every run.
- **Locked.** The bench is locked by default so rounds compare fairly: new tasks wait for **Start a new bench version**, and each round shows the version it ran on.
- **How each model is asked.** Each model's sampling (its own defaults, its family's published settings, or steady) and, for thinking models, whether its thinking goes back with its earlier turns within a task. **Try on the bench** runs one round per way of asking and keeps the one that passes most; a setting you choose by hand stays.
- Checks are text the answer must (or must not) contain, files the task must write with what they must contain, a command that must pass in the task's folder, or a review score.

### Line-up: which models Forge uses

**Models › Line-up** puts every installed model in one group. **In use**: Forge may pick it. **Specialists**: never the main model; other models hand it one job with `use_specialist`. **On trial**: the scout is trying it, so only the bench uses it. **Reserve**: kept on the PC, not used (the avoid list lands here). **Retired**: not used, and ready to remove; Forge never deletes a model unless you press Remove under Installed models. A model you haven't moved is In use.

- Click a model to move it, **Promote** it for a kind of work (it is then picked first for that work while it fits and isn't avoided), or write a note. **Let Forge decide** puts it back where Forge would.
- Each model has a **model card**: good for, not for, special skill, how to use it and its limits, filled in from its details, scores, bench rounds and your votes, with what each line is based on. Write your own lines and they win over Forge's.
- Forge suggests moves in the Inbox and never moves a model itself. A **promote card** comes when a model beat the current pick in the last two bench rounds of its own. A **move-out card** comes when a promoted model fell behind two rounds, a model went unused for 30 days, or a near twin does the same work better. Each card has **Not now** (30 days).
- Bench rounds on one model and scout results have **Promote** buttons too.
- **How often to use a model**: each row under Installed models has **Use less / Normal / Use more / Use a lot**. Use more gives the model about 1 in 7 of your everyday tasks it is reasonably good at, even when another model ranks first; Use a lot about 1 in 3; Use less hands about half of its picks to the next best. **Extra for Use more** under **Best model for each kind of work** adds to that share for one kind of work (never more than half in all). Epic steps, sub-steps, bench tasks and builder tasks always get the best pick.
- **Arena votes**: when two models answered a task (Two minds), say which answer was better. Votes show on the line-up and on each model card.

### Specialists

A model in the Specialists group does one job for other models. Its card's kind says which: **browser** (looks at a web page and clicks and types like a person, for sites the usual tools can't manage), **vision** (looks at a picture in the task's folder) or **general** (answers a question). Tasks get a `use_specialist` tool when one is on hand, and the planner is told which are.

- **MolmoWeb** (Ai2's visual web agent) is the first browser specialist. Serve it with vLLM, add that server as an `openai` backend, and put the model in Specialists. Forge opens the page in its own browser (signed in to nothing), shows the model a screenshot, does the click, typing, key or scroll it asks for, and repeats, up to 15 steps (30 at most), then returns its answer, the actions and the last page. Other vision models work too, with a prompt that explains the same actions.
- A browser specialist stays on the site it was given; going to another site stops it, so the task asks again (and is checked again) for that address. Opening a page and clicking on it ask for your OK the same way `use_browser` does.

### Model scout: new models that fill your gaps

New open models arrive in Ollama's library every week. Once a month the **model scout** reads the newest models with tools there, and picks up to two that fit your GPU and best fill the gaps on the variety map (a coding model first when coding is a gap). That night, while you are away, it downloads each one and runs the bench on it alone (a model waiting for its trial takes the night from the nightly round), so you can compare it with how your models do now. **Models › Model scout** shows what it found and why, and each result as, for example, "13 of 16 on the bench, better than your models now (11 of 16)", with **Keep** and **Remove**. Remove deletes the model from the PC again. Nothing stays unless you press Keep.

- It skips models that run only on Ollama's cloud, embedding models, families you already have, and anything it has suggested before. A download is never bigger than 24 GB (change `max_gb` with `POST /api/scout`).
- It downloads to the Ollama the variety map uses, which must be on this PC. **Look now** looks at once; the trials still wait for the night hours.
- The library has no API, so the scout reads its web page. If the page changes and can't be read, the scout says so and downloads nothing.

### How differently your models answer

Two models that make the same mistakes add little as second opinions of each other, and a review model scores look-alikes of itself too kindly. **Models › How differently your models answer** draws your installed chat models as a scatter: close dots answer alike, far dots give real second opinions.

- **What it measures.** For every pair: how often they are right or wrong on the same questions beyond what their accuracy alone would give (error consistency, which counts most), and how alike their answers read (from a small local embedding model, `nomic-embed-text`, downloaded on first use). Models of one family, or built on the same base model (DeepSeek-R1's smaller sizes are Qwen or Llama underneath), count as near twins until there is data.
- **Where the data comes from.** 24 short probe questions (half with a known answer) asked of each model while the PC is idle, one model at a time; **Map now** starts without waiting. Then every task two models answered (Two minds, trials, bake-offs, a retry on another model) adds a point, with its answer score saying right or wrong. Recent answers count more, so the map follows model updates.
- **Near twins, best pairs and gaps.** Pairs closer than 25 (change it in the map's settings) are listed and joined with a dashed line; best pairs are far apart and both score well; gaps are the kinds of work where even the best installed model averages under 6 out of 10, with what to do about it. `forge models map --kind coding` prints the same.
- **Used when Forge picks a second model.** The review model that scores answers skips a near twin of the answer's author (falling back to the best-scoring mapped model far from it), the reviewer role avoids twins of the model it checks, and the page warns when your review model or `[screen]` model is a twin of models doing the work.

### Two minds

Tick **Two minds** on the ask box (or switch it on for a task) and two different models answer, then a merge keeps the best of both. Forge picks the best model for the task, and a partner far from it on the variety map that scores within a point of it on this kind of work. Research on mixing models finds quality matters more than variety, so when no model is close enough the best model answers twice, the second time asked to try another approach. The two answers are read-only steps shown side by side on the task's page; then the task runs again, checks both, settles where they disagree, does the work and ends with a **Where it came from** list. It takes about twice as long. Pick the merge model under the map's settings. Not for an epic's planning or final check.

### Locking an epic to its models

An epic's **Setup › Models** keeps it to the models you tick, gives a role its own model, keeps it to **local models only** (no Claude or Gemini, even when stuck) and can turn on Two minds for every step. Retries move to the next ticked model rather than outside the list; a step whose own model is outside the list uses one in it. Ticked near twins are pointed out.

### The feedback loop

Forge checks work inside each task and learns from finished ones. **Settings › Feedback loop** turns each part on or off.

**Inside a task**

- **Proof before done.** A model with tools first lists what "done" means for the task as short checklist lines. As it finishes each line it gives the evidence: the command it ran and what it printed, or the file it read. Forge compares that evidence with what the run's tools actually did. A line done with no matching tool output is marked **not checked** on the task's page, beside the checklist, as "3 of 4 shown with evidence from its tools". A model that finishes with lines still open is asked once to finish them or say why not.
- **Fix it in the same run.** When the folder has a check (the project's own, or the usual one below), the model gets `run_check` to run it whenever it likes, and when it says it is done Forge runs the check at once. If it fails, the output goes straight back to the model, which still has the work in mind, to fix and finish, up to three times. A model that answers without trying again is not asked again; then the task is handed back as before.
- **Plans, reviews and scores in the shape asked for.** When a plan, a review or a score can't be read as JSON, the model is asked once more in the same conversation, held to the shape by Ollama this time. The first answer is never held to a shape: that can make small models give answers that are valid but wrong.
- **Thinking where it pays, and the model kept warm.** A model that can think is told to think on plans, checks and retries. A task's model stays loaded for 30 minutes after its last request, since the next task usually wants it too, and a side call such as a second opinion on an approval uses the size of window already loaded, so the task's model is not reloaded.
- **A check even when the project sets none.** A git project with no check command gets the usual one for its folder (`cargo test`, `npm test`, `python -m pytest` or `go test ./...`), as long as the task is allowed to run that command without asking. The check might already have been failing before the task began, so a failure hands the task back once and is only reported after that. A check Forge picked does not count against the model's scores.
- **The last try.** When a task is handed back, the next try gets a short note on what the last one did (its steps, repeats folded, errors marked, checklist lines left open) and is told to take a different approach. The router already moves a task to another model once one has failed it twice.
- **Tools models wished for.** Forge notes when a model calls a tool it doesn't have, keeps getting the same tool wrong, or digs through Forge's own files instead of using its tools. Models also get `request_tool` to say what they needed. The **Look back** page groups these, most asked-for first, each with the cheapest fix. That is turning on a Forge tool that was off for those tasks, adding an MCP server that does the job (with the command to start it), or a ready-written request to paste into Claude Code to build the tool.

**Ask Claude when it's worth it**

With a cloud backend under `[cloud]`, Forge suggests asking Claude in three cases. Before a task starts, if its kind of work is hard for your local models (the best has had 3 or more runs and finishes under half of them, or scores under your low score). After the review model scores an answer under the low score (6 by default). And when a task has been handed back twice and isn't going to the cloud on its own. The card on the task's page shows why, plus the rough cost in your currency and this month's cloud spend:

- **Ask one question:** the cloud model reads the task, the notes and the last answer and gives advice. The next local try reads that advice.
- **Hand it over:** the cloud model does the rest, within the caps.
- **Keep it local:** costs nothing.
- **Always for this kind of work:** new tasks of that kind (coding, writing…) go straight to the cloud model, within the caps. Undo it in Settings.

Local models can also call `ask_stronger_model` themselves for one hard question. It asks first unless the task's profile allows cloud models (`cloud = "allow"`), and the spend caps always apply.

**Across tasks: the look back**

Once a week, after the PC has been idle for 10 minutes and no task is running, Forge reads the last two weeks of tasks. **Look back now** on the Look back page runs it straight away. These patterns are counted, not guessed:

- a local model that is handed back on half or more of a kind of work, or scores under the low score on it (fixes: send that work to Claude, or stop using the model)
- a model that finishes without running the tests the check then fails on (fix: a rule to run them first)
- a tool that keeps failing for a model (fix: a rule on handling its errors)
- the same hand-back reason on three or more tasks
- corrections you keep making (fix: make it a rule)
- tools models wished for more than once

If the review model under Scoring answers is a local one, it then reads up to five of the lowest-scored answers. For each, it says what went wrong and suggests a rule that would have prevented it. Nothing changes until you press a fix. **Not useful** hides a finding for good.

**Replays.** **Replay good tasks**, or **Test on the replay set** on a finding, runs up to eight past tasks you rated well (a 👍, or a score of 8 or more) again, the way Forge would do them now. Today's rules, prompts and model choice all apply. Only tasks that can't merge, push, act on the web or use cloud models are replayed. Replays are scored automatically, and the table shows the old score against the new one, with how many tasks got better, stayed the same or got worse.

**Scores pick models.** The review model's scores count in each model's scorecard. The more answers it has scored, the more their average weighs against finished-or-handed-back counts when Forge picks a model.

### Talking to a task

Each task reads as a conversation: what you asked on the right, the model's answers, questions and errors on the left. While it works, what it is writing grows as its reply in the conversation, formatted, with the tools it has used above it; the page follows it unless you scroll up (then **New output** takes you back down). The model, time, tokens, cost and why that model was picked sit behind **Details** under each answer, and each run's full steps and checks are under **Runs** further down.

- **Reply** in the box under the conversation. If the task has finished, your reply runs it again and the model sees what it said before, so you can follow up ("now add tax") without starting a new task. If it is working, it reads your message at its next step. If it asked you something, your reply is the answer. Ctrl+Enter sends.
- **Pause, Close and Cancel.** A line under the title says what the task is doing and who it waits on (working, paused, waiting for you, will try again, finished, closed). **Pause** stops it for now and keeps what it has done; **Resume**, **Resume tonight** or **Resume tomorrow** carries on from there. **Close** says you are done with a conversation: it leaves the Inbox, stops waiting for you and won't try again; reply or **Reopen** to carry on. **Cancel** stops it for good.
- **Tasks → Expanded** shows the newest 40 tasks as conversations you can reply to straight from the list, with **Expand all** and **Collapse all**; long answers are cut short with **Show full answer**. Forge remembers whether you like the List or the Expanded view.

From the command line:

```powershell
forge say 3 "Use British spelling" --correction  # overrides the task text from now on
forge attach 3 C:\notes\style-guide.md           # files, folders or web links
forge answer 3 "Green"                           # answer a question the model asked
forge events 12                                  # every message, tool call and decision of run 12
forge fork 12 --at 9 --say "Don't touch the tests; fix the parser instead"
```

Every run is stored as an append-only event log. `forge fork` rewinds a run to any step and carries on from there with your correction.

**Rules.** A correction you would otherwise repeat can become a rule: **Save as rule** on a message in a task's conversation lets you reword it and choose this project or every project. Every task it covers is told to follow it. Rules are listed, added and removed in a project's settings and in Settings (for every project), or with `forge rules add "Show money in NZD" [--project myapp]`, `forge rules list` and `forge rules remove`.

**Notifications from anything.** `forge notify "Backup finished"` sends a notification the way Forge's own arrive (tray, window and phone through ntfy). `forge notify -- cargo build --release` runs the command and notifies you when it ends, with how long it took and whether it worked; the command's exit code is passed on.

### Splitting, epics and follow-ups from inside a task

A task that turns out too big can be broken down while it runs, and you choose what happens (**Settings › Tasks**):

- **Ask me first** (the default). When a model calls `split_task`, the task waits and shows its parts, with which parts each waits for and its role. **Split it**, **Edit parts** (rename, reorder what waits for what, pick a role or a model per part, add or remove parts), **Make it an epic**, or **Keep going as one** (it is not offered a split again). You can decide on Home without opening the task. Steps of an epic split on their own, since you approved the epic's plan.
- **Split on its own.** The parts start straight away.
- **Never.** Models do each task in one go; you can still split one yourself.

**A task that is really a project.** A task of its own (not a step of an epic) has a `make_epic` tool: the planner writes a plan with requirements and steps from what you asked and what you said since, which you approve on Epics before anything runs, and the task ends pointing at the epic. Under **Ask me first** it asks you first, like a split.

**Its checklist, live.** Models keep a short checklist of their plan with `update_checklist`. While a task runs, a **Working now** panel beside the conversation shows the step it is on, how many steps so far, how full its context is, and its checklist with how much is done.

**Follow-ups it noticed.** A model that spots something outside its task (a bug in another file, a clean-up) can save it with `queue_task`, at most 3 per task. It waits under **Suggested by your tasks** on Home: **Start** or **Drop**. Nothing runs until you start it.

### The code view: step by step, for people who read code

The task page stays simple. **Open code view** under a task's conversation drills into its code:

- **Steps.** Forge records the task's folder before its first step and after every run, child step and retry, with the model, role and backend that made it. Pick **All changes**, or one step to see only what it changed. **Only this task's steps** hides steps other tasks took in a shared folder (an epic's folder).
- **Files and diffs.** A tree of the files changed, and each file's diff **Inline** or **Side by side**. Diffs come one file at a time, so big tasks stay quick.
- **Who wrote this.** Each line of All changes is coloured by the step that last changed it; hover for the step and model. Hatched lines are not recorded yet (the task is still working).
- **Undo** a hunk, a file or a whole step, without touching the other steps. An undo is recorded as a step of its own, so it can be undone too. Undo is off while a task works in the folder, and never touches your copy of the project; you still merge as before.
- **Copy patch** (all, a step or a file) for `git apply`, **Open in VS Code** (the folder, or a file at its first changed line), and comment on any line as on the task page.
- **Compare with…** another attempt at the same work (a trial, a bake-off, a re-run): which files each changed, where they differ, a diff of the two copies, both side by side in VS Code, and **Take B's** to copy one file across as a step.
- **Commit log** on an epic's setup lists every step of every task in the epic, newest first, filterable by model.
- **Since your last review.** **Mark reviewed** remembers where you got to; next time the code view opens on only what changed since. Tick files as **Viewed**; a tick goes when the file changes again.
- **Bug hunt.** **Hunt for bugs** has the review model (never the model that wrote the code) read the changes for bugs only. Findings show with their file, line, severity, why and a fix, and under their line in the diff; **Ask the task to fix these** sends them to the task.
- **Whose code is still here:** per model, the lines it wrote and how many survive later steps and your edits. An epic's Commit log has the same for the whole epic, and the epic page draws its steps as a branch graph.
- Changed words inside a changed line are tinted, and a `file:line` in an answer opens the code view at that line. Mermaid diagrams in answers are drawn as pictures, locally.

It works the same for git projects, folders without git, epic folders and scratch folders. The history is a private git store per folder under `history/` in Forge's data folder: your repository, its branches and its history are never touched (squash merges stay clean), and folders without git never get a `.git`. `.gitignore`, `.forgeignore` and rebuilt folders such as `node_modules` are left out; a folder over 20,000 files or 300 MB after that is not recorded. Histories of folders that are gone are removed after 30 days. Tasks that ran before 0.42 have no history.

### Questions and assumptions

A model asks you only when the right answer depends on something it cannot work out or reasonably assume, and then asks one to three short questions at once. Otherwise it carries on and lists what it assumed under **Assumptions** at the top of its answer. Forge tells every model what it already knows about you (your country from your time zone, your currency, and answers you asked it to remember), so it does not ask those again.

- A question shows at the end of the task's conversation. Each one says why it matters and offers a few answers to click, each with what it leads to, one marked **Recommended**. Pick one per question (or **Something else…** to type your own), add a note if you like, and press **Send answers**, or press **Use the recommended answers**. Tick **Remember my answers** to save them to memory. **Carry on without answering** has the model go with its recommended answers (or assume) and say what it went with. Epic plans show their questions the same way: click an answer under each, or type your own.
- The task page lists the assumptions, each with a **Correct** button that runs the task again with your correction (and can remember it).
- Typos are read as you meant them. When it matters, the model says how it read a word under Assumptions (*I read "grammer" as "grammar"*); when a typo could mean two different things, it asks. The ask and reply boxes underline misspellings as you type.
- `forge check-asking --model <name>` sends a few vague and clear asks to a model and shows whether it asked exactly when it should.

### Try Forge

Home shows one-click test asks (the clock, exact sums, Python, a vague ask, stated assumptions, remembering something, making a schedule, web research, an approval, a change to review in a practice git repository, and a test notification), each saying what to expect. Turn them off under **Settings → Try Forge** once you are done.

Settings → Notifications has **Send test notification**. If Windows holds notifications back (Do not disturb, a full-screen game, quiet time) or refuses one, Settings says so and it is logged on the Problems page.

### Projects and priority

The **Project** switcher at the top of the sidebar shows one project at a time: Home becomes that project's home (its folder, what needs you, what runs and is queued, epics, schedules and this month's cost), and Tasks, Epics and Schedules show only its work. **All projects** shows a card for each. Quick asks go to **inbox**; a task can be moved to another project from its page.

**New project** (in the switcher) sets a name, an optional folder (a git repository gets a branch per task), a check command, a colour, a priority, and defaults for new tasks: role, which PC and Python. `forge project set <name> --priority high` sets the priority from the command line.

**Task branches** in a project's settings lists the `forge/task-N` branch of each task, merged or not, with its task. **Delete merged branches** removes the merged ones and their folders; a branch with unmerged work can be deleted on its own after you confirm. Branches of tasks that are still running, queued or waiting are kept. From the command line: `forge project branches <name>` lists them and `--clean` deletes the merged ones (`--clean --all` also deletes unmerged ones of finished tasks).

**Files tasks leave alone** in a project's settings edits its `.forgeignore`, which uses `.gitignore` patterns (`secrets/`, `*.pem`, `/private-notes.md`, `!public.pem`). Tasks cannot read, list, search or write anything it covers, the code map leaves it out, changing the list itself asks you first, and a command that names one of its paths asks before it runs. The file in your project folder counts even before it is committed. A command could still reach the files some other way, so for files that must never be seen, use a profile without commands.

**Priority** decides whose work starts when a GPU frees up: a task marked **Do this next** first, then high, normal and low projects. Projects at the same level take turns, so one busy project cannot hold the GPUs, and a task that has waited two hours moves up a level, so nothing waits forever.

### Mockup studio

When a task writes an HTML page (the designer role, or the **ui-change** playbook), each file it writes is kept as a numbered version with a screenshot. **Mockups** in the sidebar lists them, and a task's page shows its own. Open one to:

- switch between versions, or **Compare with…** an earlier one side by side;
- **Add comments**: click a spot on the page and say what to change there; the comment remembers what you clicked (for example the Save button);
- **Ask for changes**: your comments (and an overall note) go back to the task that made it, which edits the same file and makes the next version;
- **Approve this version**: in a playbook, your approval step is done for you and the build steps after it are told which mockup to build from.

Mockups run in a locked-down frame with no network and no access to Forge.

### Schedules, run later and quiet hours

You can also just ask: "every weekday at 7am, summarise …" sets up a schedule (an Allow / Refuse card asks you first), and "remember that …" saves a fact to memory. Tasks can also list Forge's schedules and change one (its time, what it asks, or pause it), so an epic step that says "replace the placeholder schedule" changes it instead of adding a second one; every change asks you first. Planning an epic never adds a schedule: a step does that. The chips above the Home ask box (**Remember**, **Schedule**, **Python**, **Search web**) start an ask like that for you.

To be reminded rather than have something done, write "When the design is done, remind me about the tests" or "Remind me to renew the domain tomorrow at 9am" on Home. Forge keeps the note and shows it under **Needs you**, with a notification, when a task or epic finishes, at a time, the next time you ask for something in that project, or at a moment in your own words. It never acts on one. Notes still waiting are under **Coming up**.

The **Schedules** page adds work Forge starts by itself, in one of five kinds:

- **Once**: one run, later ("tonight at 23:30").
- **On a timetable**: again and again at set times, in plain words: "every weekday at 7am", "daily at 18:30", "every monday and thursday at 9", "every 30 minutes", "every 2 hours", "on the 1st of every month at 9am". A failed run can retry once or twice before the next slot, and three failures in a row pause it.
- **Keep trying until it works**: retries with a growing wait (3 minutes, then 12, then 48…) until the task reports done or the limit is reached.
- **Check until something is true**: a cheap check on a timer (a command or a short task), then the real work once when it passes ("when the new Ollama is out, update and re-run the benchmarks").
- **Rounds until good enough**: work, check, improve, repeat, until the project's check passes, the review score reaches what you set, or rounds stop getting better.

Every repeating kind has stop rules (most runs, an end date, most hours, rounds with no gain), and Forge adds one if you give none. When a loop stops without finishing it shows **Needs you** with why, and **Resume** gives it a few more runs. Each firing is kept as a run with its outcome (worked, not yet, failed, skipped), shown as dots on its row and as history when you open it, along with what the next run will be told. The page opens on **Day**: the last 12 hours and the next 12 on one picture, a lane for each place work runs with every run as a bar, what schedules will start, quiet hours shaded, a line at now, what waits on you, and what the runs cost hour by hour. There is also a **Week** view, filters, and per-schedule **Run now**, **Skip next**, **Pause until** and **Edit**. Run later tasks show in the day and week too. Times are this PC's local time.

Tasks get the same choices. `create_schedule` takes the kind, when, what done looks like, a check command, what to do after a watch passes, a score to reach and stop rules; a task started by a looping schedule is told which run it is and what earlier runs found, and ends with `report_outcome` (done needs evidence); `check_back_later` lets a task stop and be picked up again later instead of waiting in a command. A short guide to these tools is added whenever a task can create schedules. **Look back › Schedule tools** tracks how well each model uses them (right kind first time, outcome reported, honest done, waited instead of checking back) week by week, and a weekly practice set of eight made-up requests asks every model the same questions while the PC is idle, with pretend tools so nothing is scheduled. **Practise now** runs it at once; misses become Look back findings with a fix.

On Home, **When** starts a task later: in an hour, tonight (9pm), tomorrow at 7am, or **When I'm away**, which waits until the keyboard and mouse have been still for 10 minutes (`[limits] away_minutes`). The task waits and says until when; **Start now** on the task skips the wait.

**Quiet hours** (on the Schedules page), such as 18-23 or 22-6 over midnight, stop anything new from starting in those hours. A running task finishes, and anything due waits until the hours end.

### The background service

```powershell
forge serve                                    # or run forged.exe
forge task add "Tidy the changelog" -p myapp --profile coder -m qwen3-coder:30b --queue
forge approvals                                # actions waiting for you
forge approve 4                                # or: forge deny 4 --note "use the staging API"
forge schedule add nightly --cron "every day at 2am" --title "Summarise yesterday's commits" -p myapp --profile read-only
forge stop 7
```

The service runs queued tasks when there is room: each backend has a slot limit (`max_parallel`, default 1), and a second task only starts on this PC's GPU if its model is already loaded or fits in free VRAM. If the PC was asleep when a schedule was due, the missed runs are caught up as one task and listed in `forge status`.

**You are a place too.** `forge task add "Sign the form" --on you` puts a task in your list; finish it with `forge done <id> "what you did"`.

**From your phone or laptop, over Tailscale.** The service listens only on this PC (or a Tailscale address), never on your whole network. To reach it from your other devices:

```powershell
forge devices pair phone        # shows a token once; keep it in Bitwarden
tailscale serve --bg 7171       # shares it on your tailnet only, with HTTPS
```

Then call `https://<this-pc>.<tailnet>.ts.net/api/...` with `Authorization: Bearer <token>`. A paired device can add tasks, read progress, answer questions and approve or refuse actions, but cannot manage devices. Set `ntfy_url` under `[daemon]` to get approvals and hand-backs as phone notifications. `forge devices revoke phone` cuts a device off.

### Keys and secrets

Keys are referred to by name, like `secret:brave`, and looked up only when a request is sent. The model never sees them. Forge looks in:

1. `FORGE_SECRET_<NAME>` environment variables
2. Windows Credential Manager (also the cache that lets scheduled jobs run while Bitwarden is locked)
3. Bitwarden, through the `bw` CLI: items named after the secret in a `Forge` folder (run `bw unlock` and set `BW_SESSION`)
4. Bitwarden Secrets Manager through `bws`, if `secrets_manager = true`

`forge secrets list` shows what is referenced and where each was found; values are never printed. Web search uses the Brave Search API with `secret:brave`. Put your key in with `forge secrets set brave`. Without a key it still works: it searches DuckDuckGo instead, in the browser on this PC (Forge's own signed-out profile) when one is found, otherwise over plain HTTP. That needs no key but finds less (Settings > Tools inside tasks says which one tasks use). Set `[search] provider = "browser"` or `"duckduckgo"` to always search without a key.

**Keys in commands.** A task whose profile grants a secret (`secrets = ["github"]`) can use it in a command as `{{secret:github}}`, for example `curl -H "Authorization: Bearer {{secret:github}}" ...`. Forge passes the value in an environment variable, so it is not in the command line, the approval card or the log, and masks it if the command prints it. A model that types a key out in full is refused.

**Undo in folders without git.** In a git project a task works on its own branch. A folder without git is changed in place, so Forge keeps a copy of each file before the task first changes it, and of the whole folder (up to 300 MB, leaving out `node_modules`, `target` and virtual environments) before its first command or script. The task's page lists what changed, and **Undo these changes** puts it all back and removes the files it added; in PowerShell, `forge undo 12`. Copies are kept for 30 days.

### Backends: where work runs

Without a settings file, Forge uses Ollama on this PC. To add more places, such as a second PC, LM Studio or a cloud API, create `forge.toml` (run `forge where` to see its path) and start from the example:

```powershell
forge backends --example > "$env:APPDATA\Forge\data\forge.toml"
```

Then pick a backend per command with `--backend office-pc`, or pin a task to one with `forge task add ... --on office-pc`. Each run records which backend did the work. A cloud backend's key is a secret reference (`api_key = "secret:cloud"`); plain keys are refused.

SGLang and vLLM servers are `openai` backends too. Forge reads the window each model runs with from the server (`max_model_len`) and folds older steps before it fills; thinking sent apart from the answer counts for speed but stays out of the answer; pictures go along with a message; and a task asked not to think tells the server's chat template so. To try such a model on the bench, type its name next to **Run bench now** and pick the backend beside it (Forge picks the backend the model is on when there is only one).

### Roles and playbooks

A task can be handed to a role: `forge task add "Compare SQLite and DuckDB" --role researcher`, or start the ask with the role's name: `@researcher Compare SQLite and DuckDB` (in the window too). Each role has a method, a permission profile and the sections its answer must contain; an answer that leaves one out is handed back. `forge roles` lists them (researcher, designer, planner, coder, tester, reviewer, writer), and you can add your own under `[[roles]]` in `forge.toml`.

A playbook chains roles, each step waiting for the one before and seeing its results:

```powershell
forge playbook list
forge playbook run new-feature "Add a dark mode" --project app
forge playbook show <batch>
```

Steps for `you` wait in your list until you run `forge done <id>`, press Mark done or Go with the defaults, or reply on them: a reply hands the step to a model, which goes with what you said and finishes it. The planner does not make steps for you to decide or sign off; it lists those as questions with the answer it assumed, shown on the epic page; reply on any step to change one. `forge mockup "A settings page with dark mode"` is a short playbook: the designer makes an HTML mockup, with a screenshot, for you to look at before anything is built.

### Choosing models

Forge keeps a list of every model it has seen, with its size and whether it can call tools, and a scorecard per model and kind of work. A run counts as good when it finished, passed its check and its review; `forge rate <run> up` or `down` adds your opinion.

```powershell
forge scores                         # how each model has done
forge route <task>                   # which model would be picked, and why
forge bakeoff --kind code-edit --models qwen3:30b,gpt-oss:20b
```

When a task names no model, the router works out **what kind of work it is** (coding, reasoning, writing, research, pictures, or anything else) from its role, or from its words when it has none. It then picks the model most likely to do that work well, from the models that fit in the GPU's memory and can use tools:

- **Before a model has results here**, it starts from a rough estimate based on how well regarded its family is for that kind of work (Qwen3 Coder and Devstral for coding, gpt-oss and DeepSeek-R1 for reasoning, Gemma 3 for writing and pictures…), scaled by its size. A model Forge doesn't know starts in the middle.
- **After a few runs, its own results decide.** A run counts as good when it finished; a failed check or review counts against it, and your 👍 and 👎 count too.
- **While it is not clear which is best**, about one run in five tries a well-regarded runner-up that has had few runs here, so Forge learns which suits your work. It only does this when nothing else is running on that PC (so the loaded model is not swapped out under another task), and nothing starts during your games anyway.
- When two models are close, it keeps the one already loaded. A model that failed the same task twice is skipped, and a reviewer never uses the author's model.

The window shows **why each run got its model** on the task's page, and the Models page shows **the best model for each kind of work** on each PC, with the runners-up. Choose a model yourself on Home or on a task's page; **Best model for the task** hands the choice back to Forge. `[router] explore` sets how often it tries a runner-up (0 to never). That happens on the bench, so your own tasks get the best model known for the work; `explore_real_work = true` lets it try runners-up on your tasks too. `enabled = false` turns the router off.

**Models to avoid.** Forge never picks, or tries, a model on the avoid list. It adds older models that newer ones of the same size outclass (Llama 2, Code Llama, the original Mistral 7B…), models too small to follow instructions, embedding models, and models with poor results on your tasks (fewer than about a third of 6 or more runs done well). Add your own, or allow one of Forge's again, on the Models page or with `forge models avoid <model> --reason "…"` and `forge models allow <model>`; a name without a tag (`llama3.1`) covers every size. A model you choose for a task yourself still runs.

### Walkthroughs

Every finished run writes a short page saying what happened: the model and why it was picked, each step, any pictures it made, the check, the review and the answer, and a **Not checked** list: changes no check ran on, an answer no second model reviewed, facts from the web, commands the answer mentions but never ran, assumptions you have not confirmed, and steps that were summarised or nudged. That is what to look at yourself. `forge walkthrough <task>` opens the latest one. Tasks with a browser can take screenshots of pages they build, and models that can see are shown them.

### Memory

Forge remembers facts across tasks: your preferences, how your projects work, decisions made. Each fact is a small Markdown file in a folder on your PC, easy to read, edit or keep in a private git repository of its own. The memory is private. It lives in Forge's data folder by default, or wherever `dir` under `[memory]` points, it is refused inside a project folder, and anything that looks like a key or password is never saved.

After a task you asked for, a model on this PC looks at it once more while the PC is quiet and suggests facts worth keeping under **Worth remembering?** on the task's page, each with the words it rests on. Press **Keep**, **Change…** or **No**; nothing is remembered until you press Keep. It never uses a cloud model. Turn it off under **Settings → Feedback loop**.

After an answer, a suggested next ask may wait in grey in the empty reply box: **Tab** puts it there for you to change or send, and typing hides it. A model that is loaded already on this PC writes it, never a cloud model, and it comes less often when you leave it. Turn it off under **Settings → Feedback loop**.

Paste a picture into the ask box, a reply or Quick capture, and press **Mark it up** to circle parts of it and write a note for each. The model gets the circles on the picture and your notes as text. Pictures can be added on the PC Forge runs on, not from a paired phone.

```powershell
forge memory add "Builds run on the 5090 PC" --type project
forge memory list                    # facts, and those waiting for approval
forge memory approve <id>
forge memory export -o memory.md     # shows the file, then writes it once you say yes (--yes skips that)
forge memory import notes.md         # bring facts back; they wait for approval
forge memory stale                   # facts that may be out of date; `forge memory confirm <id>` if still true
forge memory clashes                 # facts that disagree; `forge memory settle <clash> --keep <id>`
```

Tasks are given the facts that match them, and can save new ones. Facts from models, web pages or other tools wait for your approval. Once a week a local model tidies the memory: it writes a summary, flags facts that look out of date and proposes merges, which also wait for you. It also tidies after 50 new facts (`tidy_after_new` under `[memory]`, 0 turns it off). Run it any time with `forge memory tidy`.

**The brief a task starts with.** Before its first step, a task gets a short numbered brief: the memory facts that match it, up to three finished tasks in the same project and what they found, matching sections from its docs packs, and the last commits that touched files it names. The model cites them as [1], [2] and is told to say so when they disagree, then to go with the code and the newest source. Past tasks are only given to local models. Under each answer, a line says how much of the task the model read, which sources were in the brief and which it looked at along the way. Change it with:

```toml
[brief]
on = true
past_tasks = 3
docs = 3
git_files = 3
```

When a long task folds its older steps into a summary, their full text is kept: the model can look them up with `recall_steps`, and Forge brings a folded step back by itself when the work turns to it again.

**Keeping memory right.** The Memory page puts what needs a look at the top:

- **These facts disagree.** The tidy lists facts that can't both be true with a short question, such as "Which PC runs builds?". **This one is right** archives the others; **Both are right** keeps them. A clash you settled is not asked again.
- **May be out of date.** Facts not confirmed in 90 days, or that name a file, folder or model that is no longer there. **Still true** marks the fact confirmed today; **Archive** retires it. Nothing is archived without you.
- **Suggested rules.** When you make much the same correction on two or more tasks, such as "show prices in NZD", Forge suggests it as a rule. Edit the wording, choose the project or every project, and **Save as rule**, or **Not a rule** so it isn't suggested again.

**Export preview.** **Preview the export** on the Memory page shows the whole file before you save or copy it, with how many facts it holds and how many private ones were left out.

**Who may use a fact.** Each fact has one of three levels, set from the list on the fact or from the command line:

| Level | Used by | Command |
| --- | --- | --- |
| Shared | Any model on your PCs, other tools through the memory server, exports | `forge memory share <id>` |
| Private (facts about you, by default) | Models on your own PCs, and your other PCs that sync | `forge memory private <id>` |
| This PC only | Models on this PC only: never your second PC, other tools, sync or exports | `forge memory local <id>` |

Cloud models get no memory at all.

**History.** When git is installed, the memory folder is its own local git repository (it never gets a remote) and every change is committed: added, edited, approved, archived, merged. **History** on a fact shows each version, and **Bring back** restores one. From the command line: `forge memory history <id>` and `forge memory restore <id> <version>`.

**The gardener's merges** show the facts they would replace, struck through, above the merged fact: **Approve merge** archives the old ones. Facts it thinks are out of date are listed for you to **Archive** or **Keep**.

**Backups.** Every night at 2:30 (`[backup] cron`) Forge copies its database, `forge.toml` and the memory folder, with its history, into `backups` in the data folder, and keeps the newest 14 (`keep`). Set `dir` to another drive or a OneDrive folder to keep them off this PC. **Back up now** is in Settings; `forge backup` does the same, and `forge backup --list` lists them. To bring one back, stop Forge, copy `forge.db` and `forge.toml` into the data folder and `memory` over the memory folder, then start it again.

Other tools, such as Claude Desktop or Claude Code, can read and add to the memory through its MCP server. Add this to their MCP settings:

```json
{ "mcpServers": { "forge-memory": { "command": "forge", "args": ["memory", "serve"] } } }
```

**Memory on your other PCs.** Tools on another PC reach the memory server through the background service over your tailnet, each with its own key. On the Memory page, under **Other tools and PCs**, choose who the key is for and what it may do, then **Make a key** (or `forge memory keys add laptop-claude --access read`). The key is shown once, with how to add it:

```powershell
claude mcp add --transport http forge-memory https://<this PC>.<your tailnet>.ts.net/mcp/memory --header "Authorization: Bearer <the key>"
```

- `read`: search and read shared facts.
- `read-write`: also add facts, which wait for your approval (unless `approve_tool_writes = false`).
- `pc`: another of your PCs running Forge, to sync.

A memory key opens memory and nothing else, and a device token does not open memory. **Remove** stops a key working at once (`forge memory keys remove <name>`).

**Who read your memory.** Every search, read and write through the memory server is logged with the key's name (or, for `forge memory serve`, the tool's own name), the words searched for and the facts it got. It is on the Memory page, and `forge memory reads --by laptop-claude` lists it in PowerShell.

**Sync between your PCs.** Off until you turn it on. On the PC that should follow the other one, save the key you made with `pc` access (`forge secrets set memory-sync`), then:

```toml
[memory]
sync_from = "https://main-pc.your-tailnet.ts.net"
sync_key = "secret:memory-sync"
sync_minutes = 15
```

Every 15 minutes, or on **Sync now** (`forge memory sync`), each PC sends the shared and private facts the other lacks or has an older copy of, and the newer copy wins. Facts kept to one PC never leave it, and a fact that looks like a secret is refused. Deleting a fact's file is not synced; archive it instead.

### Docs library

Give your models reference docs to look things up in while they work, such as the Python guide for Python tasks. Open **Docs** in the window:

- **Ready-made packs** are one click: the Python standard library, the Python tutorial, the pandas user guide and the NumPy user guide. Each is fetched once and kept on this PC. The Python library is used by the coder role straight away.
- **Your own packs** come from folders, files or links: Markdown, text, reStructuredText, HTML, PDF (scans are read with OCR), Word, PowerPoint, OpenDocument, RTF and EPUB. Tick **also fetch the pages under each one** to take in a whole docs site. **Build again** after the files change.
- **Used for** says which work a pack goes with: every task, some projects, or some roles (`@coder`). The ask box has a **Docs** picker to add a pack to one task.

Forge cuts each pack into short sections under their headings and keeps a search index for it. A task with packs gets two tools: `search_docs`, which returns the best sections with a reference such as `python#120`, and `read_doc`, which reads a section in full. The model is told to look things up rather than guess, and to cite the sections it used, so the docs don't crowd its context and you can check where an answer came from. **Try a search** on the Docs page shows what a task would find.

Packs made from your own files are private: cloud models don't search them.

```powershell
forge docs get python                          # a ready-made pack
forge docs add "Our API notes" D:\Docs\api     # a folder (or files, or links; --site for a whole site)
forge docs use python --project budget-tool --role coder
forge docs search "read a csv file"
forge docs list
```

### Claude Code and other tools

**Hand Forge jobs from Claude Code.** Forge is an MCP server too. Add it once:

```powershell
claude mcp add forge -- forge mcp
```

Claude Code then has `forge_run` (start a job on the local models; it runs in the background, or pass `wait_seconds` to wait for the result), `forge_task` (how it went: status, result, the question it is waiting on, its branch), `forge_answer`, `forge_tasks`, `forge_status` and `forge_stop`. A job started from a folder that is a Forge project's folder goes to that project; otherwise to the inbox. It is good for work that doesn't need Claude watching: drafts, summaries, boilerplate, tests, long batch jobs. The background service must be running. Other MCP clients (Codex, Claude Desktop, opencode) use the same command.

**What Claude Code and Codex cost.** Forge reads the logs Claude Code (`~/.claude/projects`) and Codex (`~/.codex/sessions`) keep on this PC and shows each session on the Models page, with its folder, first ask, models, tokens and what the same tokens would cost through the API, next to what Forge's local runs cost. On a subscription you pay the subscription instead; this shows what the work would cost by the token. `forge sessions --days 7` lists them in PowerShell. If they run inside WSL, add their folders under `[sessions]` in `forge.toml`; a model whose price Forge doesn't know goes under `[cloud] prices`.

### More tools inside tasks

**Your MCP servers as task tools.** Add a server to `forge.toml` and tasks whose profile has `mcp` on see its tools, named `mcp_<server>_<tool>`:

```toml
[[mcp_servers]]
name = "notes"
command = "npx"
args = ["-y", "@modelcontextprotocol/server-filesystem", "D:\\Notes"]
read_only = ["read_file", "list_directory", "search_files"]   # run without asking
# tools = ["read_file", "list_directory"]   # offer only these
# env = { API_KEY = "{{secret:notes-key}}" }
# trusted = true    # its output is not treated like web text
# start_seconds = 120   # time to start and list its tools (30 by default)
# disabled = true

[[profiles]]
name = "notes"
read_files = "allow"
mcp = "ask"
```

With `mcp = "ask"`, tools listed in `read_only` run straight away and others ask first; once a task has read web content, every MCP tool asks. `allow` runs them all. A server starts when a task that may use it starts, and stops when it ends. Output is treated like web text unless the server is `trusted`. Settings, Tools inside tasks lists your servers, and Check starts one and shows its tools.

**Handing work to Aider or opencode.** If `aider` or `opencode` is on your PATH, tasks that may run commands get a `delegate` tool to hand a coding job to it, in the task's folder. Handing work over is a command, so it follows the profile's `shell` setting: add `commands = ["aider"]` to a profile to let it run without asking. To use other agents, or change the arguments, list them yourself:

```toml
[[delegates]]
name = "aider"
command = "aider"
args = ["--yes-always", "--no-auto-commits", "--message", "{instructions}"]
timeout_minutes = 30
```

**Commands that don't ask.** In a profile where commands ask first, safe ones still go ahead, so you are not asked about every `dir`. Under Settings, Commands that don't ask:

- *Read-only commands inside the task folder* (on to begin with): listing, reading and searching, such as `dir`, `type notes.txt`, `findstr TODO *.py` or `git status`. Asking a known program for its version or help (`python --version`, `git --help`) counts too, even when the program is named by its full path.
- *Commands that only change files in the task folder* (off to begin with): copying, moving, making folders, writing output to a file, and git commits on the task's branch. Nothing deleted, run, installed or sent.
- *Python in the task's container* (off to begin with): it has no internet and sees only the task's folder.
- *Always allowed*: kinds you added with **Always allow** on an approval card, such as `python -m pytest` or `cargo test`. The button shows for commands Forge can read that stay in the task folder and don't delete, install, use the internet or change the PC; when it can't be offered, the card says why. Pressing it also lets other waiting commands of that kind go. Remove any kind here.
- *Harmless and harmful words*: two lists you can edit. A program Forge doesn't know goes ahead when it is only asked for things on the harmless list (`poetry show`, `frob --version`, `npm list --json`), unless the program is a file in the task folder. A command using anything on the harmful list (`del`, `reg`, `format`, `taskkill`, `-EncodedCommand`, `| iex`…) always asks, is never offered Always allow, and its card says which word. A phrase with a space or `|` matches anywhere in the command.
- *Let the check model decide the rest* (on; needs `[screen] model`): a command Forge can't read that stays in the folder and uses nothing harmful goes to the check model, and runs only if it says the command fits the task.

Tasks are also told up front where they are working: the PC's system and shell, to stay in their folder, to use `run_python` for Python rather than look for it on the PC, and to run programs by name, not by full path.

The checks are strict: a command naming anything that might be outside the task folder (an absolute path, a drive letter, `..`, `~`, an environment value such as `%USERPROFILE%`, a web address), building itself from another command (`$(…)`, backticks), or that Forge can't read still asks, and destructive commands and `.forgeignore` files always ask. On top, when `[screen] model` is set, it looks at each command before it runs without asking, and one that looks risky or off-task comes back to you as an approval card. Everything that ran without asking is listed under Ran without asking, with the rule that let it through.

**Approvals that say why.** Every card for an action that needs your OK shows the command, **Why** (the model must give a one-line reason with each command and git call, and may with file writes, scripts and web actions; if it leaves one out, Forge shows what it wrote just before), **What it does** (Forge reads the command itself, without running it, and says what it does in plain words, in which folder, with tags such as Reads only, Changes files, Deletes files, Installs software or Uses the internet; a program it does not know is said so), and **Then** (what happens if you allow or refuse, and whether Undo or the task's branch covers it). Cards that delete, change the PC or run something Forge can't read have a red edge. Notifications and `forge approvals` show the same lines.

**A second opinion on approvals.** Set a local model and it reads each action that needs your OK, with the task, before the card is shown. Its view goes on the card ("⚠ Second opinion (qwen3:8b): looks risky or off-task. The task never asked to delete anything."). It never approves or refuses anything, and it only uses a model on your own PCs, since the action may hold private details. If it takes more than 45 seconds the card is shown without it.

```toml
[screen]
model = "qwen3:8b"
# backend = "main-pc"
```

### Pictures

`forge image "a cosy cabin in the snow" -n 4` makes pictures with ComfyUI on this PC (set its address under `[images]`). Templates are `concept`, `icon` and `sketch`, or your own ComfyUI API workflows with `{{prompt}}` placeholders. Forge unloads Ollama's models first so the GPU has room, and saves the settings next to each picture so `--seed` can make variations. Tasks with the designer profile can make pictures too.

**When ComfyUI isn't running**, a task can have a cloud model make the picture instead, if you turn that on. It is off by default, only works for tasks whose profile has `cloud` on, and counts against the `[cloud]` spend caps (each picture's cost is added to the month's spend and shown on the task):

```toml
[images]
cloud_fallback = true
cloud_backend = "openai"          # an openai-kind backend with an API key
cloud_model = "gpt-image-1"       # or imagen-4.0-generate-001 on Gemini's OpenAI-compatible address
cloud_usd_per_image = 0.04
```

### A second PC

On the second PC, run `forge agent token`, then `forge agent serve`. On the main PC, add `agent_url` and `agent_token` (as a secret reference) to that PC's backend in `forge.toml`. The main PC then sees its GPU in `forge status` and only sends work there when the model fits.

To have both PCs work at once, turn on automatic placement (off by default):

```toml
[placement]
auto = true
workers = ["main-pc", "office-pc"]   # in order of preference; leave out for every Ollama backend
```

A task that names no backend then goes to the first PC in `workers` that is reachable, has a model for it, and has room. Each PC counts its own tasks: `max_running` covers this PC, and another PC is limited by its backend's `max_parallel` and free VRAM. A PC that is off is skipped. The run records where it was placed and why. Tools (files, commands, Python) still run on this PC; only the model runs on the other.

### Limits: Forge never overloads your PC

Forge checks the PC every two seconds and starts a task only when it fits within `[limits]` in `forge.toml`. Otherwise the task waits, and the window says why.

- **One task at a time** by default (`max_running`), plus each backend's own `max_parallel`.
- **VRAM:** a model must fit in the GPU with 1 GB to spare. A model too big for VRAM waits instead of spilling into system RAM, which would make the whole PC crawl. Set `allow_cpu_offload = true` if you want that anyway.
- **RAM, CPU, heat, disk:** no task starts with less than 4 GB of RAM free, the CPU above 90%, the GPU above 83 °C, or less than 5 GB free on the data folder's disk.
- **Run time:** a task that works longer than 60 minutes is stopped. Time waiting for you to answer an approval does not count. Each task is also limited to 40 model steps and 3 hand-backs.
- **Downloads:** a task may download at most 200 MB with its web tools, and 5 MB per page.
- **Commands** run at below-normal priority with no window, stop after their time limit, and Forge keeps at most 2 MB of what they print.
- **Background jobs:** schedules never fire more often than every 5 minutes and do not stack up while the last one is still queued or running. The memory tidy-up only runs when nothing else is and the PC has room.
- **Growth:** the service log is started afresh past 10 MB, and finished tasks' worktree folders are removed after 7 days (their branches stay).

### Stepping aside for your games and apps

Forge also gives way to whatever you are doing. It starts nothing new, and pauses running tasks between model turns, while:

- a full-screen game or app, or a presentation, is in front
- a program on your step-aside list runs (add one on This PC with **Always step aside**, or under `step_aside_for`)
- other programs use more than 60% of the CPU, hold more than 4 GB of VRAM, or keep the GPU over 50% busy while Forge is not using it

Once every running task has paused, Forge unloads its models so their VRAM is yours, and it carries on about 30 seconds after the PC is free again. Paused time does not count towards a task's run time. Forge and the model server run at below-normal priority throughout. On a laptop running on battery, Forge also waits for mains power (`step_aside_on_battery = false` to turn that off). Set `step_aside = false` under `[limits]` to turn all of this off.

This PC shows the time Forge stood aside today and this week, and why. Press **Never** next to a program (or list it under `never_step_aside_for`) and Forge stops giving way to it.

A task waiting for your answer or approval does not hold its place in the queue: the next task starts, and the waiting one carries on when a place is free. Bench rounds, trials, replays and scout tests queue behind your own tasks. **Update when tasks finish** in Settings › Updates waits for a quiet moment to install.

### Epics: big goals in planned steps

**Budget.** On an epic's page, set a limit on GPU hours, tokens or cost (any or all). At 80% of one, the Inbox asks you to raise it, pause the epic or carry on; at 100% the epic pauses until you raise it or press **Carry on**. The page shows a ruler for each limit and the day it runs out at the pace so far.

```powershell
forge plan "A recipe app with a shopping list" --project recipes --review
forge epic approve 1
forge epic show 1
```

A planning task has a model write the goal's requirements and split it into up to 25 small tasks, each saying which requirements it covers and which role does it. The plan is checked: if a requirement is not covered or a task is vague, it goes back to the model with what is wrong.

**You approve the plan first** (untick **Let me approve the plan first**, or leave out `--review` on the command line, to skip this). The epic's page shows the planner's questions with the answer it assumed, the requirements (you can change their wording) and the steps by milestone. Change any answer that is wrong and press **Approve and start**: every step is told the answers. **Ask for a different plan** has it written again with your note. From the command line: `forge epic approve 1 --answer "…"` or `forge epic replan 1 "what to change"`.

**Where it works.** Plan an epic asks where its steps keep their files:

- **A folder of its own** (the default when the project has no folder): Forge makes `epics\epic-<n>` in its data folder, and every step shares it, so later steps see what earlier ones wrote.
- **A folder on this PC**, by its full path. A git repository gets a branch per step, in its own copy; any other folder is changed in place, with copies kept to undo.
- **The project's folder**, set under Projects.

Steps that share a folder also share one Python container, `forge-epic-<n>` (pick its profile, or turn Python off for the epic), started when a step needs it, stopped when idle, and removed when the epic is done or stopped. Every step is told what kind of folder it is in. A step left in a scratch folder (an epic made before 0.36, or a task of its own with no project folder) has an `ask_for_space` tool: when it is about to make files that later steps or you need, it asks, and you pick **Give it a folder of its own**, **Use this folder:** followed by a path, or **No, keep it in scratch**. What it already wrote is copied over and it carries on there; for an epic, every later step works there too.

**See and change what each step may do.** The epic's **Setup** card shows the folder (with **Open folder**), the container, and a row per step: its role, its **Freedom** (the permission profile, from its role unless you pick another), its branch, and what it may do with files, commands, git, the web and Python. It shows while you look over the plan, so you can pick a step's freedom before you approve; after that it can be changed until the step starts. **Change where it works** switches the folder or container for steps that have not started yet.

**Stay in the epic.** Anything its steps need from you (a question, an approval for a command, a split to OK, a request for space, a step that is yours) shows at the top of the epic's page under **Waiting for you**, to answer right there, and the Epics list marks each epic with how many wait for you.

Then it **finishes on its own**:

- **Lanes and milestones.** Steps that do not need each other run side by side; a step can wait for several others. A big goal is split into milestones, and each starts when the one before it is done. You get a notice at each milestone.
- **Retries and re-plans.** A failed step is tried once more. If it fails again, the planner re-plans what is left, keeping what is done, up to 2 times. With review on, you approve the re-plan first and see what it keeps, drops and adds.
- **A final check.** When every step is done, a model checks what the steps reported against each requirement. What is unmet is re-planned; when all are met the epic is done and you get a notice.
- **Steps that split.** A step that turns out bigger than one model can finish in one go is split into 2 to 6 smaller steps, by the model (it has a `split_task` tool) or by you (**Split into steps** on the task's page, one step per line, `Title: what to do`). The parts run in the step's folder and branch, one after another unless a part says which parts it waits for: parts that do not need each other run side by side. A part can have its own role and model. Then the step runs again with what they handed back, to put it together. A part can split once more, no deeper. Splitting does not count against a model's score. Models are told the signs of a step that is too big (several different things to make, more than about 5 files or items, well over 20 tool calls), and Forge reminds a model once when its context passes 60% while it could still split.
- **Numbered as an outline.** Steps are numbered 1.1, 1.2 under milestones (1, 2 without them), and split parts 1.2.1, 1.2.2, shown under the step they came from.
- **When it is stuck** (out of re-plans), it says why and waits for you: **Re-plan** with a note, or **Stop the epic**. Each epic's page has a log of what happened.
- **Adding to it as you go.** Type what to add or change in the box under its goal ("also export it as CSV"). The plan is built on, not replaced: done and planned steps stay, the steps still to run are told, and only new steps are planned for it, for you to approve. A planned step that no longer fits is dropped, and the approval shows which. Editing the goal works the same way. A stopped, finished or archived epic starts again for it.

### Plans as a TASKS.md

An epic's plan can be written anywhere (by you, by Claude, in your notes) as a Markdown checklist and brought into Forge:

```markdown
# A recipe app

## Requirements
- R1: Search recipes by ingredient
- R2: A shopping list

## Milestone 1: Search
- [ ] Write the search index (covers R1) @coder
  Use SQLite full-text search.
- [ ] Test search with 20 recipes (covers R1) @tester

## Milestone 2: Shopping list
- [ ] Build the list (covers R2) @coder
- [ ] Try it on my phone (covers R2) @you
```

`## Milestone` headings become milestones, `(covers R1)` says which requirement a step meets, `@role` says who does it (`@you` for your own steps), and indented lines are the step's details. Ticked steps are left out. Without a Requirements list, each step is its own requirement. The plan waits for your approval like any other.

```powershell
forge epic import TASKS.md --project recipes
forge epic export 1 --out TASKS.md
```

In the window: **Import a TASKS.md** on the Epics page, and **As a TASKS.md** on an epic's page to copy or save it, ticked as steps finish.

### Helping small models find their way

A task that can read the project's folder gets a **map of the code** in its instructions: each code file, with the functions, types and classes it declares (Rust, Python, JavaScript and TypeScript, Go, Java, Kotlin, C#, Ruby and PHP), up to about 2,000 tokens. Small models find the right file much more often when they can see where things are before opening anything. A task whose folder is still empty is told so, so it doesn't go looking for files that aren't there. Tasks are also told that Forge's schedules, memory and questions live inside Forge, not in files, so they use Forge's own tools for them, and that `list_dir`, `read_file` and `search_files` (which need no approval) are for looking at files, not commands such as `dir` or `findstr`.

### Small models that finish cleanly

Small local models tend to fail in a few familiar ways. Forge watches for them:

- **Stopping short.** A model that ends a step with nothing to show (an empty reply, only thinking, or "Next I'll check the tests." and then nothing) is asked to carry on, up to twice. After that the task comes back to you with what it had, rather than counting as done.
- **Running out of room.** Local runs get the biggest context window that still fits the model in the GPU's memory with a gigabyte to spare, up to `[models] max_context` (64k by default) and never less than `[models] context` (16k): on a 32 GB card a 30B model gets 64k, while an 8 GB card stays at 16k. Turn `auto_context` off to use `context` always. For more room, set `OLLAMA_FLASH_ATTENTION=1` and `OLLAMA_KV_CACHE_TYPE=q8_0` for Ollama, which halves the memory the context takes. The tool definitions count against the window too, and the GPU fit on the Models page counts the memory it needs, so a model that fits on paper doesn't spill into RAM halfway through a long task. When a run's context is three quarters full, Forge asks the model to summarise the older steps and carries on with the summary, keeping the task and the latest steps word for word. A gauge on Home and on the task's page shows how full the context is.
- **Struggling on.** A model can say a task is beyond it, with what it tried. Forge then passes the task to Claude or Gemini if you have set one up (within your spend cap), or brings it back to you saying why.
- **Claiming more than it did.** Every result ends with what was **not checked** (see Walkthroughs).

### Prompts

The instructions Forge gives every model (system, tools, review and planner) can be changed in Settings or with `forge prompt set <name> <file>`. Every version is kept, each run records the versions it used, and **Bring back** (or `forge prompt restore`) returns to any of them, including Forge's own. Under each prompt, **How each version has done** compares the versions by their runs (finished, checks and reviews passed, your 👍 and 👎, and which models ran them), and **What changed** shows the lines that differ between any two.

**A/B tests.** To find out whether a change helps, test it on real work instead of switching over: **Start an A/B test** under a prompt (or `forge prompt trial system 3 --share 50`) gives that share of new runs the version under test, and the rest keep the one in use. Both show in **How each version has done**, and the test says how it is going once each side has ten runs, for example "Version 3 is doing better: 82% of its runs finished and passed their checks, against 61% for version 2". **Use version 3** makes it the one for every run; **End the test** keeps the one in use. `forge prompt trial system` shows how it is going in PowerShell.

### Metrics for Prometheus and Grafana

`/metrics` gives Forge's numbers in Prometheus's format: tasks by status and project, runs by outcome and model, tokens and time per model, cloud spend, approvals waiting, memory facts and reads, and the PC's CPU, memory, network, disk and each GPU's memory, use, temperature and power. It takes a metrics key, which opens `/metrics` and nothing else: make one with `forge devices metrics-key prometheus`, save it to a file, and point Prometheus at it:

```yaml
scrape_configs:
  - job_name: forge
    static_configs: [{ targets: ["127.0.0.1:7171"] }]
    authorization: { credentials_file: "D:/Forge/prometheus.token" }
```

### Claude and Gemini in the cloud, with a spend cap

Cloud models are off until you set them up. To use Claude:

1. Add your Anthropic API key as the secret `anthropic` (for example an item named `anthropic` in the `Forge` folder in Bitwarden).
2. Add the `claude` backend from `forge backends --example`, and set `backend = "claude"` under `[cloud]`.

A task handed back twice on this PC then goes to Claude (`claude-opus-5-5` unless you set `model`), or you send one yourself with **Send to claude** on its page or `forge escalate <task>`. Every cloud turn is priced and recorded. No cloud run starts, and a running one stops, once this month's spend reaches `monthly_usd` ($20) or the task's reaches `task_usd` ($2). A model with no known price is never used; give prices for others under `[[cloud.prices]]`. `forge spend` and the This PC page show what has been spent. Memory is never sent to cloud models.

Gemini works the same way and is also off until you add it: put your Google AI Studio key in the secret `gemini` and add the `gemini` backend from `forge backends --example`. Every cloud backend gets its own **Send to** button on a task (or `forge escalate <task> --to gemini`). Gemini uses `gemini-3.5-flash` unless the task names a model, and Forge knows the list prices of the current Gemini models, so the same spend caps apply. Cost comparisons now include Gemini 3.5 Flash.

### Connections: your other tools, linked once

The **Connections** page links the other tools you use, once, and then says who may use each one: **Forge noticed**, tasks in **every project**, or only **some projects** (set per project), and whether **cloud models** may see what it returns (off by default, so only models on your PCs are told about it).

- **Calendar**: any iCal link (Google, Outlook, iCloud). Gives events for the next 14 days, daily and weekly repeats included. A private address can live in Forge's secrets: write `secret:NAME`.
- **Weather**: Open-Meteo, free and with no key. Pick the place with Find; only its position is sent.
- **News feed**: an RSS or Atom feed, or your news reader's. Feeds you let Noticed use join **News for you**.
- **Web API**: an address, the header and secret that carry the key, the paths tasks may read, and a few lines on how to use it. Ready-made for **Todoist** and **Home Assistant** (sensors, solar, plugs, and TAPO cameras through its TP-Link integration).
- **MCP server**: a `[[mcp_servers]]` entry from forge.toml. A server with no connection is offered to every task, as before; add one to choose which projects get it.

Tasks are told, in their instructions, which connections they have and what each gives (the page shows the exact words under **What a task is told**), and read them with `read_connection`. Reading never asks. A web API set to **Read + change** in a project also offers `change_connection` there, and every change asks you first with an approval card, whatever the task's profile allows. Planning steps never change anything. Every read is logged under **What it read lately**, with the task that asked, and **Test it** shows exactly what a task would get. Keys are kept in Forge's secrets (`forge secrets set NAME`) and taken out of anything a connection returns. Each night Noticed tries the connections it may use and shows a card when one stops working.

### Forge noticed: problems it could solve for you

Once a night (after 3:00 by default), when the PC has been idle for 10 minutes and no task runs, Forge looks around for things it could fix or you would want to know. It only looks; it never changes anything. What it finds waits on the **Noticed** page, with the best five in the Inbox, at most 5 new a day. Each one says where it came from and, when Forge can fix it, what a task would do and roughly how long it takes:

- **Do it** starts a task with the fix. **Edit first** lets you change what the task should do before it starts.
- **Later** brings it back in 3 days. **Got it** clears something with nothing to run.
- **Not interested** hides it and is remembered: the same thing never comes back, and after three of a kind with none started, that kind stops. Starting one makes its kind show more.

Every card shows **What it found**: the actual tasks, files, log lines, models or numbers behind it, each linked to where it lives and dated when that is known. A shaded line says, in plain words, **what pressing the button does**: what the task will do, where, what it leaves alone and what you get back (or that there is nothing to run and where Show me goes).

Cards keep themselves up to date. Each look refreshes the ones still showing with what it sees now (a count that grew, new files, a fresh date) and notes it under the card: "seen on 4 looks · updated 3 h ago (was "3 tasks failed the same way this week")". When a source runs cleanly and no longer sees the problem (checks pass again, the crashes stopped, the drive has room), the card moves to **Dealt with lately** as "no longer seen". News and suggestions from your day stay until you deal with them; a newer day summary replaces the old one. Something that comes back after it was gone shows again after two days.

**Look now** runs the look straight away. **What it looked at** under Last look lists every source, what it read and anything it could not reach.

Where it may look, each one on or off on the Noticed page:

- **Forge's own history** (on): tasks that failed the same way this week, a problem in the service that keeps coming back, tasks waiting on you for days, and things you ask on 3 or more days that could be a schedule.
- **Project folders** (on): changes left uncommitted for days, many TODO notes, and checks that failed on the project's last checked task. Fixes run on a new branch.
- **This PC** (on): a drive 90% full or more, and models nobody has used for 30 days.
- **Apps misbehaving** (on): programs that crashed or stopped responding more than once this week (from the Windows event log and the crash dump folder), and programs that kept a quarter of the CPU or 8 GB of RAM busy for hours on several days. The fix is a task that looks up causes and safe steps; it changes nothing on the PC.
- **Watched folders** (off): folders such as Downloads where files pile up. A task suggests where things belong; it moves nothing.
- **Memory** (off): facts that may be out of date, and facts that clash.
- **News for you** (off): new releases of software you use (GitHub projects, Ollama and Open WebUI to start), RSS or Atom feeds you add, and, only if you also turn on web search, a Brave search for your topics that sends nothing but the topic words. A local model can pick topics from your memory once a week; the facts never leave the PC. The same local model ranks headlines against your topics and what you started or dropped before. At most 2 news items a day.
- **Watch my day** (off, Windows): once a minute, the program in front and its window title, kept on this PC for 7 days. No screenshots and no keystrokes. Every 30 minutes a small local model reads that, the files that changed in your projects and watched folders, and your commits, writes a line about the half hour, and suggests a task only when something looks repetitive or stuck. The next night it becomes a short **Your day** note. Programs on the skip list (password managers to start) are never written down, window titles can be left out, folders can be skipped, it pauses during full-screen games, and **Pause 1 h**, **Pause today** and **Forget today** are on the Noticed page.

Everything here uses models on this PC only (the smallest one unless you pick one); only news reaches the internet.

### Morning report

Each morning at 7 (`[report] cron`), the service writes `reports/<date>.md` in the data folder: what finished and failed, what waits for you, how far each epic has got, the models used and the cloud spend. A one-line summary goes to your phone if ntfy is set. `forge report` or **Morning report** on Home shows it any time.

### When something goes wrong

Every task failure and every error inside the service goes to the failure log, with the chain of causes and what was going on: the task, model and backend, and the PC's CPU, RAM, VRAM and temperature. The same problem again within the hour is counted, not listed twice. If the service crashes, it leaves a file in `crashes/` that is added to the log, and only the task it was running fails. A service that was ended without shutting down is noted too.

See them on the Problems page or with `forge problems -v`. **Copy diagnostics** (or `forge diagnostics --out diag.md`) gathers the problems, recent runs, settings and the end of the service log into one text for an issue or a chat. Secrets, key-shaped text, your user name, home folder and email addresses are taken out; read it before you share it.

### Dashboard

`forge top` shows the GPUs on this PC and agents, the running tasks with their latest output, and what is waiting for you. Press `a` or `d` to approve or deny, `s` for scores and `q` to quit.

### Updating

From the window: when a new version is out, Home shows a note with **Update now**, and Settings → Updates has **Update now** and **Check for updates** (to look right away instead of waiting for the daily check). Update now downloads the new version, stops Forge, swaps the programs, starts Forge and the tray icon again, and the window reloads by itself on the new version. A panel shows each step; if anything goes wrong it says what, shows the end of `update.log`, and Forge carries on with the old version. Running tasks are stopped and run again afterwards (the window asks first).

From PowerShell:

```powershell
forge update --check     # is there a newer version?
forge update             # download it, check its checksum, swap it in
```

`forge update` takes the latest release from GitHub, checks the download against the release's `SHA256SUMS`, and replaces `forge.exe` and `forged.exe` where they are. If the background service is running it is stopped first and started again afterwards; while tasks are running it waits, unless you add `--now`, in which case those tasks are put back in the queue. The service also looks once a day and tells you (in `forge status`, and on your phone if ntfy is set) when a new version is out. It never installs anything by itself. Turn this off with `check = false` under `[update]`.

What changed in each version is in [CHANGELOG.md](CHANGELOG.md): a release's notes on GitHub come from its section there, and Settings › Updates shows the section for the version you have as **What's new**. Every pull request adds its lines to the section for the version it ships in (a test checks that the current version has one).

Releases are made on GitHub: Releases, Draft a new release, a new tag matching the version in `Cargo.toml` (`v0.4.0` or `0.4.0`), Publish. The downloads are built and attached a few minutes later. Pushing such a tag works too. If a release ends up without its downloads, run the Release workflow from the Actions tab with that release's tag.

Each CI run on Windows also builds `forge.exe` and `forged.exe` and attaches them to the workflow run as a download.

Settings:

| Variable | Meaning | Default |
| --- | --- | --- |
| `OLLAMA_HOST` | Ollama address when there is no `forge.toml` | `http://127.0.0.1:11434` |
| `FORGE_BACKEND` | Backend to use when a command doesn't name one | `default_backend` in `forge.toml` |
| `FORGE_CONFIG` | Path to `forge.toml` | `forge.toml` in the data folder |
| `FORGE_MODEL` | Model used when a task has none and `--model` is not given | `default_model` in `forge.toml` |
| `FORGE_HOME` | Where the database, workspaces and worktrees live | `%APPDATA%\Forge\data` on Windows |
| `FORGE_SECRET_<NAME>` | A secret's value, overriding other sources | none |

GPU readings use NVIDIA's NVML, which ships with the driver. Without it, everything else still works. Rendering JavaScript-heavy pages (`web_fetch` with `render`) uses Chrome, Edge or Chromium in headless mode with Forge's own profile, signed in to nothing.

## Roadmap

| Phase | Scope | Gate |
| --- | --- | --- |
| 0 Skeleton (done) | Cargo workspace, Ollama client, SQLite store, `forge run` on one task, GPU and RAM readout | One task runs end to end from the CLI and its run is stored |
| 1 Daemon, tools, permissions (done) | Background service and queue, tools, permission profiles, secrets, git worktree per task, checks, review, hand-backs, event log and fork, approvals, schedules with catch-up, device pairing | 10 small tasks finish unattended overnight |
| 2 Terminal UI, router, roles, memory (done) | ratatui dashboard, model registry, scorecards, bake-offs, roles and playbooks, walkthroughs, mockups, image generation, remote agent for the second PC, private memory with an MCP server, `forge update` | The router picks models from measured results |
| 3 Splitting, prompts, escalation (done) | Safe limits, the This PC page, stepping aside for games and busy programs, planner, epics with requirement coverage, versioned prompts, capped cloud escalation to Claude, morning report, failure log and diagnostics | An epic is split and completed overnight |
| 4 Desktop app (done) | The Forge window, phone page, Windows installer, everyday tools, local cost benchmarks, Python in locked-down containers, diff review, charts, tray icon and notifications | Daily use without opening a terminal |
| 5 Model management (done) | Every PC's models with GPU fit, download and remove from the window, overnight trials of new models, removal suggestions | New models are tried and judged without you |
| 6 Second PC, Gemini, scheduling (done) | Both PCs work at once with automatic placement (off by default), Gemini next to Claude, a Schedules page, run later, quiet hours, schedules and memory from plain words | A week of scheduled work runs across both PCs without you |
| 7 Projects (done) | Project switcher, All projects overview, a home per project, colours and defaults, project priority with turns and no starving, Do this next | Several projects share the PCs fairly |
| 8 Mockup studio (done) | Every mockup kept as a version with a screenshot, compare versions, comments pinned on the page, Ask for changes, Approve to let a playbook build it | See and steer a design before anything is built |
| 9 Epics that finish on their own (done) | Approve the plan and answer its questions, milestones, steps side by side, retries, re-plans with what they change, a final check against every requirement, a log and notices | A big goal runs to a checked finish without you |
| 10 Memory you can trust (done) | Private facts kept to your own PCs, every change kept with git and any version brought back, the gardener's merges shown side by side, nightly backups of the database, settings and memory | You can see, undo and recover anything Forge remembers |
| 11 Helpers for small models (done) | A map of the code in every code task, @role at the start of an ask, plans imported and exported as a TASKS.md checklist | Small local models find their way around a project, and plans move between Forge and other tools |
| 12 Picking the right model (done) | The kind of work each task needs, starting estimates per model family, learning from results, trying well-regarded runners-up when unsure, an avoid list, why each model was picked, a model picker | Each task goes to the model best suited to it, and Forge gets better at choosing |
| 13 Small models finish cleanly (done) | A nudge when a model stops short, context counted in the GPU fit, a context gauge and summaries of older steps, an honest give-up that passes the task on, a Not checked list in every result | Small local models finish what they start, and you can see what still needs a look |
| 14 Everyday polish (done) | QR pairing for a phone or iPad, `forge notify`, quick capture, rules saved from corrections, comments on lines of a change, comparing prompt versions, a browser tasks can click and type in, starting when you're away and waiting for mains power, opening a GitHub pull request | Small frictions in daily use are gone |
| 15 See the work (done) | An Activity page with a lane per PC and the cloud, epic steps numbered as an outline (1.2.1), steps that split into smaller steps by the model or by you | You can see everything in motion, and a step too big for a small model gets broken down |
| 16 Work with other tools (done) | Forge as an MCP server so Claude Code can hand it jobs, Claude Code and Codex sessions with what they would cost at API prices | Claude Code passes work to the local models, and you see every tool's cost in one place |
| 17 Safer power tools (done) | Keys in commands by placeholder, undo for folders without git, code mode scripts that call Forge's reading tools | Tasks can use keys, change plain folders and do many steps at once without new risks |
| 18 Docs library (done) | Doc packs from folders, files, links or docs sites, ready-made Python, pandas and NumPy packs, a local search index, search_docs and read_doc with references, packs used for projects, roles or one task | Local models look things up in the right docs instead of guessing |
| 19 Tasks as conversations (done) | Each task as a chat with run stats behind Details, a reply box that follows up with what the model said before, messages read while a task works, an Expanded tasks list with Expand all, typos read as meant | Following up on an answer is as easy as replying to a message |
| 20 Tidier git work (done) | Squash merge, a list of task branches with Delete merged branches, a `.forgeignore` for files tasks leave alone, edited in project settings | Old branches don't pile up, and private files stay out of tasks' reach |
| 21 Memory that keeps itself right (done) | Stale facts flagged, clashing facts caught and asked about, repeated corrections turned into suggested rules, a tidy after 50 new facts, a preview before export | Memory stays correct without you combing through it |
| 22 More tools inside tasks (done) | Your MCP servers as task tools, handing jobs to opencode or Aider, a local model's second opinion on approvals | Tasks can use the tools you already have |
| 23 Memory on your other PCs (done) | The memory server reachable from paired PCs over your tailnet, access per tool, a log of reads, opt-in sync, a local-only privacy level | Your other PCs and tools share what Forge knows, safely |
| 24 Measure and compare (done) | Prompt A/B tests, a Prometheus metrics page, cloud fallback for pictures | You can prove a change helped |
| 25 Answer scores (done) | A review model (local, Claude or Gemini) scores answers out of 10 on weighted points with a reason; trials, bake-offs, A/B tests and Try Forge scored by themselves; quality against cost and speed per model; your own score | You can tell whether a model's answers were good, not only whether it finished |
| 26 Read anything (done) | Word, PowerPoint, Excel, CSV, OpenDocument, RTF, EPUB, email and ZIP files read directly, scanned PDFs and photos read with built-in OCR and a local vision model, pictures shown or described, audio and video transcribed with Whisper, a Read N files step on each answer, Settings › Reading files, a `files` container | Tasks can work from whatever files you have, on this PC |
| Approvals that say why (0.31.0) | Every command and git call carries the model's one-line reason; the card adds what it does and where, in Forge's own words with tags such as Reads only or Deletes files, and what happens if you allow or refuse | You can answer an approval without opening the task |
| 27 Smarter splitting and live view (done) | Splits that wait for your OK with parts you can edit, parts side by side with their own role and model, a reminder to split as the context fills, tasks that become epics, a live checklist and Working now panel, follow-up tasks suggested by tasks, answering questions and splits on Home, task settings as chips | Big tasks get broken down the way you want, and you see where each one is |
| 28 Forge noticed (done) | A nightly look while the PC is idle at Forge's own history, project folders, this PC, apps that crash or hog the PC, watched folders, memory, news for you, and (if you turn it on) your day; at most 5 suggestions a day with Do it, Edit first, Later and Not interested, which it learns from | Forge finds problems it can solve before you have to ask |
| Epic space (0.36.0) | Pick where an epic works (a folder of its own, a folder on this PC, the project's folder), one container for its steps, steps told what folder they are in and able to ask for space, each step's freedom shown and picked before you approve, Open folder, and everything its steps need from you answered on the epic's page | Epic steps build on each other's files, and you can see and set what each may do |
| Commands that don't ask (0.37.0) | Read-only commands inside the task folder go ahead without asking; switches for commands that only change files in the folder and for Python in the container; Always allow on the card; the second opinion can send any of them back; a log of what ran without asking | You are asked only about commands that matter |
| Fewer silly asks (0.37.1) | `--version` and `--help` probes go ahead, even by full path; Always allow on more cards, and a note on why when it can't be; editable harmless and harmful word lists; the check model decides commands Forge can't read; tasks told their environment up front | Forge stops asking about harmless checks, and models stop poking around the PC |
| Model variety (0.40.0) | A scatter map of how differently your models answer (shared mistakes and approach) that learns from every task two models did, near twins kept apart when picking review models and reviewers, gaps where no local model is good, Two minds (two different models answer, then a merge), epics locked to chosen models or local only | Second opinions come from models that really think differently |
| Code view (0.42.0) | Every step of a task recorded in a private history, a code view with each step's changes, a file tree, inline or side by side diffs, which step and model wrote each line, undo a hunk, file or step, copy patch, open in VS Code, compare two attempts and take a file across, and an epic commit log | You can drill into the code local models write, like in a git client |
| Calmer window (0.44.0) | Inbox colours; five places and Settings in the sidebar, with the other pages as tabs; Ctrl+K to jump anywhere; Home as an inbox with a reading pane and keys; a Board of work by where it runs, with drag to move; a Day timeline on Schedules | Less to look at, and what needs you is one list |
| Better results from local models (0.45.0) | The bench: a fixed set of tasks with pass checks run each night, its pass rate on Home and Models › Bench, Add to bench; lean tools (each step sees what it needs, the rest one more_tools call away); context windows sized to the GPU (64k on a 32 GB card); shorter instructions; failing checks fixed in the same run with `run_check`; JSON asked for again in shape; thinking on plans and retries; the model kept loaded; runners-up tried on the bench, not your work; a monthly model scout that tries new Ollama models filling your gaps on the bench, kept only if you say so | Local models get room and focus, and one number says whether it helped |
| Fixes (0.45.1) | Archived and stopped epics show as stopped, and archiving stops steps still running; add to an epic in a sentence and its plan grows instead of being replaced; no tall "New output" bar on the Inbox after you answer; no more flashing console windows from step history or the VS Code button; Updates is its own tab in Settings (with a dot when one is out); pages use the whole width of a wide screen; This PC › Live use shows use over 1 hour to 30 days (a minute kept at a time: averages, peaks and when, busiest hours of the day) | Found while using 0.45 |
| Fixes (0.45.2) | No false unclean-shutdown warning after updates; the model scout says what it waits for, with Try now and Skip; web search without a Brave key (the browser on this PC, then DuckDuckGo); asks with a link or "look up" get the web, `get_repo` for public repositories, Allow web and run again; Pause, Resume tonight, Close and Reopen, with status words that say who a task waits on; the answer grows inside the conversation; one ask box in the Inbox for a task, epic or schedule; Show full answer stays open; Ideas to try on Schedules; a CHANGELOG used for release notes and What's new | Found while using 0.45.1 |
| Fixes (0.45.3) | A planning task's conversation shows its questions, requirements and steps instead of raw JSON; an epic plan waiting for your OK shows in the Inbox under Needs you, on the planning task and in the sidebar count | Found while using 0.45.2 |
| Stay in the container (0.47.0) | Epic steps and tasks given a container run every command there, Python commands of other tasks too; approval cards read uv; Ollama starting up no longer stops tasks; Keep or Remove tested models in the Inbox with a suggestion; try any model by name; the last big files split | What the container setting promises is enforced by Forge, not left to the model |
| Tidy-up (0.46.0) | Pause an epic and go back to an earlier step; tasks told what the container sees and never to install software on the PC; code in smaller files and functions (file readers in their own crate, the window's script in 15 files); a bug review (database migration race, plans with small shape slips, locks after a crash, the same-task card, unsaved cloud spend) and a speed review (an unreachable second PC no longer stalls the window, slower polling when hidden, task indexes); security updates for the file-reading libraries and SQLite; more CI checks | Easier for people and models to change, and Forge can later review its own functions |
